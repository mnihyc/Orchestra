//! Discovery of local harness programs, without treating discovery as permission to run them.

use std::collections::{BTreeMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, OnceLock, PoisonError, RwLock};
use std::time::Duration;

use crate::harnesses::SignInSource;
use futures::future::join_all;
use orch_agent_programs::manifest::{InterfaceProbe, Printed};
use orch_api_contract::admin::HarnessBuildStatus;
use orch_api_contract::machine_programs::InstalledProgramCheck;
use orch_link_contract::commands::ToolInterface;
use orch_link_contract::session::{HarnessSignIn, SignInState};
use orch_types::Clock as _;
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

/// A probe should finish quickly enough for an interactive machine refresh.
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
/// The file in the connector's data directory that keeps its programs' own checks across starts.
pub(crate) const PROGRAM_CHECKS_FILE: &str = "program-checks.json";
/// A version or npm prefix is one short line; bound output from an unexpected program.
const OUTPUT_LIMIT: u64 = 4096;
/// A program's own answer about its sign-in is local and quick; one that takes longer than this is "cannot tell"
/// rather than holding up the machine's first report of what it found.
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(10);
/// How often the files a program's sign-in depends on are looked at. A look is a `stat` of two files, and a changed
/// one is read at most once per look, so a program renewing its login many times a minute is asked once in a few seconds.
const SIGN_IN_WATCH_EVERY: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq, Eq)]
struct Found {
    kind: String,
    path: PathBuf,
    version: String,
}

#[derive(Debug, Default)]
struct Snapshot {
    observed: bool,
    kinds: Vec<String>,
    configured: BTreeMap<String, String>,
    found: Vec<Found>,
    fingerprints: BTreeMap<PathBuf, Arc<OnceLock<Fingerprint>>>,
    /// What each found program that can say told of its sign-in, by the path of the program.
    sign_ins: BTreeMap<PathBuf, HarnessSignIn>,
}

/// The time and size of a watched file, or `None` where there is none.
type Stamp = Option<(std::time::SystemTime, u64)>;

fn stamp(path: &Path) -> Stamp {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// The file identity at observation time. A replacement invalidates the digest until the next refresh.
#[derive(Debug)]
struct Fingerprint {
    metadata: std::fs::Metadata,
    sha256: String,
}

impl Fingerprint {
    fn read(path: &Path) -> Option<Self> {
        use sha2::{Digest, Sha256};
        use std::io::BufRead;
        let file = std::fs::File::open(path).ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() {
            return None;
        }
        let mut digest = Sha256::new();
        let mut reader = std::io::BufReader::new(file);
        loop {
            let chunk = reader.fill_buf().ok()?;
            if chunk.is_empty() {
                break;
            }
            digest.update(chunk);
            let count = chunk.len();
            reader.consume(count);
        }
        let result = Self {
            metadata: meta,
            sha256: hex::encode(digest.finalize()),
        };
        result.matches(path).then_some(result)
    }

    fn matches(&self, path: &Path) -> bool {
        let Ok(meta) = path.metadata() else {
            return false;
        };
        let Ok(modified) = self.metadata.modified() else {
            return false;
        };
        if meta.len() != self.metadata.len() || meta.modified().ok() != Some(modified) {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            meta.dev() == self.metadata.dev()
                && meta.ino() == self.metadata.ino()
                && meta.ctime() == self.metadata.ctime()
                && meta.ctime_nsec() == self.metadata.ctime_nsec()
        }
        #[cfg(not(unix))]
        {
            meta.created().ok() == self.metadata.created().ok()
        }
    }
}

/// The latest local observations, kept separate from the local authorization policy.
#[derive(Debug)]
pub(crate) struct Discovery {
    programs: BTreeMap<String, Vec<String>>,
    /// What each adapter that needs a program asks of its interface, from the program's manifest, by kind.
    interfaces: BTreeMap<String, Option<InterfaceProbe>>,
    /// The kinds whose adapter is part of the connector and needs no program beside it.
    builtin: Vec<String>,
    /// The last own check of each kind's program, and the file that keeps them across starts.
    checks: RwLock<BTreeMap<String, InstalledProgramCheck>>,
    checks_file: Option<PathBuf>,
    snapshot: RwLock<Snapshot>,
    /// How the adapters that can say whether their program is signed in ask it, by kind.
    sign_in_sources: BTreeMap<String, SignInSource>,
    /// The watched files as they were when the sign-ins were last read.
    watched: RwLock<BTreeMap<PathBuf, Stamp>>,
    refresh: tokio::sync::Mutex<()>,
    changes: tokio::sync::watch::Sender<()>,
    #[cfg(test)]
    test_search: Option<(Vec<PathBuf>, Option<OsString>)>,
}

impl Discovery {
    /// Creates a cache for the adapter registry on this connector.
    pub(crate) fn new(registry: Arc<crate::harnesses::AdapterRegistry>) -> Self {
        let adapters = registry.facts();
        let shipped = orch_agent_programs::Programs::builtin();
        Self {
            interfaces: adapters
                .iter()
                .filter(|adapter| adapter.needs_binary != Some(false))
                .map(|adapter| {
                    let manifest = adapter
                        .manifest
                        .as_ref()
                        .or_else(|| shipped.program(&adapter.kind));
                    (
                        adapter.kind.clone(),
                        manifest.and_then(|manifest| manifest.checks.interface.clone()),
                    )
                })
                .collect(),
            builtin: adapters
                .iter()
                .filter(|adapter| adapter.builtin && adapter.needs_binary == Some(false))
                .map(|adapter| adapter.kind.clone())
                .collect(),
            checks: RwLock::new(BTreeMap::new()),
            checks_file: None,
            programs: registry
                .kinds_with_a_program()
                .into_iter()
                .map(|kind| {
                    (
                        kind.to_owned(),
                        searched_names(kind, registry.programs_of(kind)),
                    )
                })
                .collect(),
            snapshot: RwLock::new(Snapshot::default()),
            sign_in_sources: registry
                .kinds_with_a_program()
                .into_iter()
                .filter_map(|kind| Some((kind.to_owned(), registry.sign_in_of(kind)?)))
                .collect(),
            watched: RwLock::new(BTreeMap::new()),
            refresh: tokio::sync::Mutex::new(()),
            changes: tokio::sync::watch::channel(()).0,
            #[cfg(test)]
            test_search: None,
        }
    }

    #[cfg(all(test, unix))]
    pub(crate) fn with_test_search(
        registry: Arc<crate::harnesses::AdapterRegistry>,
        directory: PathBuf,
    ) -> Self {
        let mut discovery = Self::new(registry);
        discovery.test_search = Some((vec![directory.clone()], Some(directory.into_os_string())));
        discovery
    }

    pub(crate) fn supports(&self, kind: &str) -> bool {
        self.programs.contains_key(kind)
    }

    /// Keeps the programs' own checks in `file`, and takes up those an earlier start kept there.
    #[must_use]
    pub(crate) fn with_checks_file(mut self, file: PathBuf) -> Self {
        if let Ok(bytes) = std::fs::read(&file)
            && let Ok(kept) =
                serde_json::from_slice::<BTreeMap<String, InstalledProgramCheck>>(&bytes)
        {
            *self
                .checks
                .get_mut()
                .unwrap_or_else(PoisonError::into_inner) = kept;
        }
        self.checks_file = Some(file);
        self
    }

    /// Runs the own check of the program selected for `kind`, at `path`: the version it prints, then the interface
    /// its adapter needs, as a host checks a catalogue build. An adapter built into the connector has no program of
    /// its own, and is checked with the connector. What it found is kept and reported with the machine's facts.
    pub(crate) async fn check(
        &self,
        kind: &str,
        path: &str,
        at: orch_types::Time,
        timeout: Duration,
    ) -> InstalledProgramCheck {
        let check = if self.builtin.iter().any(|builtin| builtin == kind) {
            InstalledProgramCheck {
                kind: kind.to_owned(),
                path: path.to_owned(),
                sha256: None,
                builtin: true,
                at,
                status: HarnessBuildStatus::Checked,
                version: None,
                missing: Vec::new(),
                off: Vec::new(),
                error: None,
            }
        } else if let Some(interface) = self.interfaces.get(kind) {
            let scratch = self
                .checks_file
                .as_deref()
                .and_then(Path::parent)
                .map_or_else(std::env::temp_dir, Path::to_path_buf);
            let search = self.search_inputs();
            own_check(
                kind,
                Path::new(path),
                interface.as_ref(),
                at,
                timeout,
                &scratch,
                search.path.as_deref(),
            )
            .await
        } else {
            InstalledProgramCheck {
                kind: kind.to_owned(),
                path: path.to_owned(),
                sha256: None,
                builtin: false,
                at,
                status: HarnessBuildStatus::Untested,
                version: None,
                missing: Vec::new(),
                off: Vec::new(),
                error: Some(
                    "This connector started without an adapter for this program; restart it to check it."
                        .to_owned(),
                ),
            }
        };
        self.keep(check.clone());
        check
    }

    fn keep(&self, check: InstalledProgramCheck) {
        let mut checks = self.checks.write().unwrap_or_else(PoisonError::into_inner);
        checks.insert(check.kind.clone(), check);
        let Some(file) = &self.checks_file else {
            return;
        };
        let kept = serde_json::to_vec(&*checks)
            .map_err(std::io::Error::other)
            .and_then(|bytes| crate::policy::write_atomically(file, &bytes));
        if let Err(error) = kept {
            tracing::warn!(%error, "a program's own check could not be kept for the next start");
        }
    }

    /// The kinds of the found programs that say they are signed in. A program whose adapter cannot say, and one
    /// whose login has lapsed, is not among them.
    pub(crate) fn signed_in_kinds(&self) -> std::collections::BTreeSet<String> {
        let snapshot = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
        snapshot
            .found
            .iter()
            .filter(|found| {
                sign_in_now(&snapshot, &found.path)
                    .is_some_and(|sign_in| sign_in.state == SignInState::SignedIn)
            })
            .map(|found| found.kind.clone())
            .collect()
    }

    /// A completed refresh may change the version at a selected path without changing policy.
    pub(crate) fn changes(&self) -> tokio::sync::watch::Receiver<()> {
        self.changes.subscribe()
    }

    fn search_inputs(&self) -> Search {
        let search = Search::current();
        #[cfg(test)]
        if let Some((_, path)) = &self.test_search {
            return Search {
                path: path.clone(),
                ..search
            };
        }
        search
    }

    pub(crate) fn matches_selected_path(&self, selected: &str, reported: &str) -> bool {
        selected == reported
            || resolve_named(selected, self.search_inputs().path.as_deref())
                .is_some_and(|resolved| resolved == Path::new(reported))
    }

    /// Repeats the local observations under the machine's current selections.
    pub(crate) async fn refresh(&self, policy: &crate::policy::PolicyStore) {
        let _refresh = self.refresh.lock().await;
        let Some(policy) = policy.policy() else {
            return;
        };
        // Search only the adapters this physical connector started with.
        let configured: BTreeMap<String, String> = self
            .programs
            .keys()
            .filter_map(|kind| {
                policy
                    .harness(kind)
                    .map(|harness| (kind.clone(), harness.path.clone()))
            })
            .collect();
        let mut snapshot = self.observe(configured).await;
        snapshot.sign_ins = self.read_sign_ins(&snapshot.found).await;
        *self
            .snapshot
            .write()
            .unwrap_or_else(PoisonError::into_inner) = snapshot;
        self.changes.send_replace(());
    }

    /// Searches this computer for the program of every adapter this connector started with; a kind that is in
    /// `configured` is looked for at its path alone.
    async fn observe(&self, configured: BTreeMap<String, String>) -> Snapshot {
        let kinds: Vec<String> = self.programs.keys().cloned().collect();
        let search = self.search_inputs();
        let path = search.path.as_deref();
        #[cfg(test)]
        let directories = if let Some((directories, _)) = &self.test_search {
            directories.clone()
        } else {
            search_directories(&search, configured.len() < kinds.len()).await
        };
        #[cfg(not(test))]
        let directories = search_directories(&search, configured.len() < kinds.len()).await;
        let found: Vec<Found> = join_all(kinds.iter().map(|kind| {
            let names = self.programs[kind].iter().map(String::as_str).collect();
            discover_in(
                kind,
                configured.get(kind).map(String::as_str),
                names,
                &directories,
                path,
                search.windows,
                PROBE_TIMEOUT,
            )
        }))
        .await
        .into_iter()
        .flatten()
        .collect();
        let fingerprints = found
            .iter()
            .filter(|f| configured.contains_key(&f.kind))
            .map(|f| {
                let path = f.path.clone();
                let slot = Arc::new(OnceLock::new());
                let pending = Arc::clone(&slot);
                let changes = self.changes.clone();
                tokio::task::spawn_blocking(move || {
                    if let Some(fingerprint) = Fingerprint::read(&path) {
                        let _ = pending.set(fingerprint);
                        changes.send_replace(());
                    }
                });
                (f.path.clone(), slot)
            })
            .collect();
        Snapshot {
            observed: true,
            kinds,
            configured,
            found,
            fingerprints,
            sign_ins: BTreeMap::new(),
        }
    }

    /// Asks every found program whose adapter can say whether it is signed in. The files the answers depend on
    /// are looked at before the programs are asked, so that a change while they answer is seen at the next look.
    async fn read_sign_ins(&self, found: &[Found]) -> BTreeMap<PathBuf, HarnessSignIn> {
        let asked: Vec<(&Found, &SignInSource)> = found
            .iter()
            .filter_map(|program| Some((program, self.sign_in_sources.get(&program.kind)?)))
            .collect();
        {
            let mut watched = self.watched.write().unwrap_or_else(PoisonError::into_inner);
            watched.clear();
            for (_, source) in &asked {
                for file in (source.watch)() {
                    let seen = stamp(&file);
                    watched.insert(file, seen);
                }
            }
        }
        join_all(asked.into_iter().map(|(program, source)| async move {
            let reading =
                tokio::time::timeout(SIGN_IN_TIMEOUT, (source.read)(program.path.clone()))
                    .await
                    .ok();
            let read_at = orch_types::SystemClock.time();
            let sign_in = match reading {
                Some(reading) => HarnessSignIn {
                    state: match reading.signed_in {
                        Some(true) => SignInState::SignedIn,
                        Some(false) => SignInState::NotSignedIn,
                        None => SignInState::CannotTell,
                    },
                    read_at,
                    lapses_at: reading.lapses_at,
                },
                None => HarnessSignIn {
                    state: SignInState::CannotTell,
                    read_at,
                    lapses_at: None,
                },
            };
            (program.path.clone(), sign_in)
        }))
        .await
        .into_iter()
        .collect()
    }

    /// Looks at the files the found programs' sign-ins depend on, and asks the programs again when one has changed
    /// in time or size: a program renews its own login in the background, and what the machine reports follows it.
    /// It only reads; no sign-in is started and no token is renewed.
    pub(crate) async fn watch_sign_ins(&self, stop: CancellationToken) {
        if self.sign_in_sources.is_empty() {
            return;
        }
        loop {
            tokio::select! {
                () = stop.cancelled() => return,
                () = tokio::time::sleep(SIGN_IN_WATCH_EVERY) => {}
            }
            self.look_at_sign_in_files().await;
        }
    }

    /// One look at the watched files: the programs are asked again when one has changed in time or size.
    pub(crate) async fn look_at_sign_in_files(&self) -> bool {
        let changed = self
            .watched
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|(file, before)| stamp(file) != *before);
        if changed {
            self.read_sign_ins_again().await;
        }
        changed
    }

    /// Asks the programs found at the last refresh about their sign-ins again, and tells what the machine reports.
    pub(crate) async fn read_sign_ins_again(&self) {
        let _refresh = self.refresh.lock().await;
        let found = self
            .snapshot
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .found
            .clone();
        let sign_ins = self.read_sign_ins(&found).await;
        let mut snapshot = self
            .snapshot
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let told = |all: &BTreeMap<PathBuf, HarnessSignIn>| {
            all.iter()
                .map(|(path, sign_in)| (path.clone(), (sign_in.state, sign_in.lapses_at)))
                .collect::<BTreeMap<_, _>>()
        };
        let moved = told(&snapshot.sign_ins) != told(&sign_ins);
        snapshot.sign_ins = sign_ins;
        drop(snapshot);
        if moved {
            self.changes.send_replace(());
        }
    }

    /// Adds observations without turning an unconfirmed result into an authorized harness.
    pub(crate) fn apply(&self, facts: &mut orch_link_contract::session::MachineFacts) {
        let Some(policy) = facts.policy.as_ref() else {
            return;
        };
        facts.program_checks = self
            .checks
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .filter(|check| policy.harness(&check.kind).is_some())
            .cloned()
            .collect();
        let snapshot = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
        if !snapshot.observed {
            return;
        }
        facts.searched_harness_kinds = Some(snapshot.kinds.clone());
        facts
            .harnesses
            .retain(|harness| !snapshot.kinds.contains(&harness.kind));
        let mut discovered = Vec::new();
        for kind in &snapshot.kinds {
            let configured = policy.harness(kind).map(|harness| harness.path.as_str());
            let observed = snapshot.configured.get(kind).map(String::as_str);
            if let Some(path) = configured {
                let selected = if observed == configured {
                    snapshot
                        .found
                        .iter()
                        .find(|found| found.kind == *kind && found.path.is_file())
                } else {
                    None
                };
                let actual = selected
                    .map(|found| found.path.clone())
                    .or_else(|| resolve_named(path, std::env::var_os("PATH").as_deref()));
                if let Some(actual) = actual {
                    facts
                        .harnesses
                        .push(orch_link_contract::session::MachineFactsHarness {
                            kind: kind.clone(),
                            path: actual.to_string_lossy().into_owned(),
                            version: selected
                                .map_or("unknown", |found| found.version.as_str())
                                .into(),
                            sha256: selected.and_then(|found| {
                                let fingerprint = snapshot.fingerprints.get(&found.path)?.get()?;
                                fingerprint
                                    .matches(&found.path)
                                    .then(|| fingerprint.sha256.clone())
                            }),
                            daemon: false,
                            sign_in: selected.and_then(|found| sign_in_now(&snapshot, &found.path)),
                        });
                }
            } else if observed.is_none() {
                discovered.extend(
                    snapshot
                        .found
                        .iter()
                        .filter(|found| found.kind == *kind && found.path.is_file())
                        .map(|found| orch_link_contract::session::MachineFactsHarness {
                            kind: kind.clone(),
                            path: found.path.to_string_lossy().into_owned(),
                            version: found.version.clone(),
                            sha256: None,
                            daemon: false,
                            sign_in: sign_in_now(&snapshot, &found.path),
                        }),
                );
            }
        }
        facts.discovered_harnesses = Some(discovered);
    }
}

/// What the program at `path` last said of its sign-in; a login that has lapsed since is not a sign-in any more.
fn sign_in_now(snapshot: &Snapshot, path: &Path) -> Option<HarnessSignIn> {
    let mut sign_in = *snapshot.sign_ins.get(path)?;
    if sign_in.state == SignInState::SignedIn
        && sign_in
            .lapses_at
            .is_some_and(|at| at.get() <= orch_types::SystemClock.time().get())
    {
        sign_in.state = SignInState::NotSignedIn;
    }
    Some(sign_in)
}

/// A program of an adapter this connector carries, found on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalProgram {
    /// The harness kind the program is for.
    pub kind: String,
    /// Where the program is, as an absolute path.
    pub path: String,
    /// What it printed for `--version`, or `unknown`.
    pub version: String,
}

/// What the connector's own discovery finds on this computer for every adapter in `registry` that needs a program,
/// searched where the running connector searches (the shell's `PATH`, the person's own bin directories, the npm
/// prefix): the same search, whatever the machine's limits list. Finding a program permits nothing.
pub async fn find_local_programs(
    registry: Arc<crate::harnesses::AdapterRegistry>,
) -> Vec<LocalProgram> {
    Discovery::new(registry)
        .observe(BTreeMap::new())
        .await
        .found
        .into_iter()
        .map(|found| LocalProgram {
            kind: found.kind,
            path: found.path.to_string_lossy().into_owned(),
            version: found.version,
        })
        .collect()
}

fn searched_names(kind: &str, declared: Vec<&str>) -> Vec<String> {
    // Discovery uses the shipped program's canonical executable; configured launch aliases remain intact.
    if let Some(program) = orch_agent_programs::Programs::builtin().program(kind)
        && let Some(name) = program.launch.programs.first()
    {
        return vec![name.clone()];
    }
    declared.into_iter().map(str::to_owned).collect()
}

fn command_environment(command: &mut Command, path: Option<&OsStr>, extra: &[(&str, &OsStr)]) {
    command.env_clear();
    if let Some(path) = path {
        command.env("PATH", path);
    }
    // Windows command shims and system DLL loading need these OS bootstrap values.
    // They come from the connector, never from an environment's variables or secrets.
    #[cfg(windows)]
    for name in ["SystemRoot", "WINDIR", "COMSPEC", "PATHEXT"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command.envs(extra.iter().copied());
}

async fn output(
    program: &Path,
    args: &[&str],
    path: Option<&OsStr>,
    timeout: Duration,
    extra: &[(&str, &OsStr)],
) -> Option<String> {
    let mut command = Command::new(program);
    command_environment(&mut command, path, extra);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = command.spawn().ok()?;
    let stdout = child.stdout.take()?;
    let result = tokio::time::timeout(timeout, async {
        let mut bytes = Vec::new();
        stdout
            .take(OUTPUT_LIMIT + 1)
            .read_to_end(&mut bytes)
            .await
            .ok()?;
        let status = child.wait().await.ok()?;
        if status.success() && bytes.len() <= OUTPUT_LIMIT as usize {
            String::from_utf8(bytes).ok()
        } else {
            None
        }
    })
    .await;
    match result {
        Ok(value) => value,
        Err(_) => {
            let _ = child.kill().await;
            None
        }
    }
}

/// The own check of one program: its file's checksum, the version it prints and the names of `interface` it lacks.
/// A program its adapter can use is checked; one that lacks what the adapter needs as a whole failed; one that could
/// not be read or run is untested, with the reason.
async fn own_check(
    kind: &str,
    program: &Path,
    interface: Option<&InterfaceProbe>,
    at: orch_types::Time,
    timeout: Duration,
    scratch: &Path,
    path: Option<&OsStr>,
) -> InstalledProgramCheck {
    let mut check = InstalledProgramCheck {
        kind: kind.to_owned(),
        path: program.display().to_string(),
        sha256: None,
        builtin: false,
        at,
        status: HarnessBuildStatus::Untested,
        version: None,
        missing: Vec::new(),
        off: Vec::new(),
        error: None,
    };
    let file = program.to_path_buf();
    let fingerprint = tokio::task::spawn_blocking(move || Fingerprint::read(&file))
        .await
        .ok()
        .flatten();
    let Some(fingerprint) = fingerprint else {
        check.error = Some(format!(
            "{} could not be read as a program file.",
            program.display()
        ));
        return check;
    };
    check.sha256 = Some(fingerprint.sha256);
    check.version = output(program, &["--version"], path, PROBE_TIMEOUT, &[])
        .await
        .as_deref()
        .and_then(version);
    let Some(interface) = interface else {
        // Its manifest names no interface to look at: that it runs and says its version is what can be known.
        if check.version.is_some() {
            check.status = HarnessBuildStatus::Checked;
        } else {
            check.error = Some("The program did not print its version when asked.".to_owned());
        }
        return check;
    };
    let names: Vec<String> = interface
        .needs
        .iter()
        .map(|need| need.name.clone())
        .collect();
    let probe = crate::interface_probe::Probe {
        args: &interface.args,
        printed: match interface.printed {
            Printed::Text => ToolInterface::Text,
            Printed::Schema => ToolInterface::Schema,
        },
        names: &names,
        timeout,
    };
    match crate::interface_probe::missing(program, &probe, scratch, &CancellationToken::new()).await
    {
        Ok(missing) => {
            let (usable, off) = interface.verdict(&missing);
            check.status = if usable {
                HarnessBuildStatus::Checked
            } else {
                HarnessBuildStatus::Failed
            };
            check.missing = missing;
            check.off = off;
        }
        Err(error) => {
            check.error = Some(format!(
                "The program could not be asked for its interface: {error}."
            ));
        }
    }
    check
}

fn version(text: &str) -> Option<String> {
    text.split_whitespace().find_map(|word| {
        semver::Version::parse(word.strip_prefix('v').unwrap_or(word))
            .ok()
            .map(|v| v.to_string())
    })
}

/// Resolve a locally configured bare program through the connector's PATH before passing it on.
pub(crate) fn resolve_named(name: &str, path: Option<&OsStr>) -> Option<PathBuf> {
    resolve_named_for(name, path, cfg!(windows))
}

fn resolve_named_for(name: &str, path: Option<&OsStr>, windows: bool) -> Option<PathBuf> {
    let program = Path::new(name);
    if program.components().count() == 1 && !program.is_absolute() {
        let names = if windows && program.extension().is_none() {
            vec![format!("{name}.exe"), format!("{name}.cmd")]
        } else {
            vec![name.to_owned()]
        };
        return std::env::split_paths(path?)
            .flat_map(|directory| names.iter().map(move |name| directory.join(name)))
            .find(|candidate| candidate.is_file())
            .and_then(absolute);
    }
    program
        .is_file()
        .then(|| program.to_path_buf())
        .and_then(absolute)
}

fn absolute(path: PathBuf) -> Option<PathBuf> {
    if path.is_absolute() {
        Some(path)
    } else {
        Some(std::env::current_dir().ok()?.join(path))
    }
}

fn candidate_files(directories: &[PathBuf], names: &[&str], windows: bool) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let names: Vec<String> = names
        .iter()
        .filter(|name| {
            !name.is_empty()
                && Path::new(name)
                    .components()
                    .all(|part| matches!(part, Component::Normal(_)))
        })
        .flat_map(|name| {
            if windows && !name.ends_with(".exe") && !name.ends_with(".cmd") {
                vec![format!("{name}.exe"), format!("{name}.cmd")]
            } else {
                vec![(*name).to_owned()]
            }
        })
        .collect();
    directories
        .iter()
        .flat_map(|directory| names.iter().map(move |name| directory.join(name)))
        .filter(|path| path.is_file())
        .filter_map(absolute)
        .filter(|path| seen.insert(std::fs::canonicalize(path).unwrap_or_else(|_| path.clone())))
        .collect()
}

async fn discover_in(
    kind: &str,
    configured: Option<&str>,
    names: Vec<&str>,
    directories: &[PathBuf],
    path: Option<&OsStr>,
    windows: bool,
    timeout: Duration,
) -> Vec<Found> {
    let programs = match configured {
        Some(program) => resolve_named(program, path).into_iter().collect(),
        None => candidate_files(directories, &names, windows),
    };
    join_all(programs.into_iter().map(|program| async move {
        let version = output(&program, &["--version"], path, timeout, &[])
            .await
            .as_deref()
            .and_then(version)
            .unwrap_or_else(|| "unknown".to_owned());
        Found {
            kind: kind.to_owned(),
            path: program,
            version,
        }
    }))
    .await
}

/// Connector-owned search inputs; tests supply private directories without changing process globals.
struct Search {
    path: Option<OsString>,
    home: Option<OsString>,
    appdata: Option<OsString>,
    prefix: Option<OsString>,
    user_config: Option<OsString>,
    windows: bool,
}

impl Search {
    fn current() -> Self {
        Self {
            path: std::env::var_os("PATH"),
            home: std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }),
            appdata: std::env::var_os("APPDATA"),
            prefix: std::env::var_os("npm_config_prefix")
                .or_else(|| std::env::var_os("NPM_CONFIG_PREFIX")),
            user_config: std::env::var_os("NPM_CONFIG_USERCONFIG"),
            windows: cfg!(windows),
        }
    }
}

async fn search_directories(search: &Search, discover: bool) -> Vec<PathBuf> {
    let path = search.path.as_deref();
    let mut dirs: Vec<PathBuf> =
        path.map_or_else(Vec::new, |path| std::env::split_paths(path).collect());
    if !discover {
        return dirs;
    }
    if let Some(home) = &search.home {
        let home = PathBuf::from(home);
        dirs.push(home.join(".local/bin"));
        dirs.push(home.join(".npm-global/bin"));
    }
    if search.windows {
        if let Some(appdata) = &search.appdata {
            dirs.push(PathBuf::from(appdata).join("npm"));
        }
    } else {
        dirs.extend([
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
        ]);
    }
    let prefix = if let Some(prefix) = &search.prefix {
        Some(PathBuf::from(prefix))
    } else {
        let npm = if search.windows { "npm.cmd" } else { "npm" };
        let npm = path.and_then(|path| {
            std::env::split_paths(path)
                .map(|dir| dir.join(npm))
                .find(|file| file.is_file())
        });
        let mut extra = Vec::new();
        if let Some(home) = search.home.as_deref() {
            extra.push((
                if search.windows {
                    "USERPROFILE"
                } else {
                    "HOME"
                },
                home,
            ));
        }
        if search.windows
            && let Some(appdata) = search.appdata.as_deref()
        {
            extra.push(("APPDATA", appdata));
        }
        if let Some(config) = search.user_config.as_deref() {
            extra.push(("NPM_CONFIG_USERCONFIG", config));
        }
        match npm {
            Some(npm) => output(
                &npm,
                &["config", "get", "prefix"],
                path,
                PROBE_TIMEOUT,
                &extra,
            )
            .await
            .filter(|prefix| !prefix.trim().is_empty())
            .map(|prefix| PathBuf::from(prefix.trim())),
            None => None,
        }
    };
    if let Some(prefix) = prefix {
        dirs.push(if search.windows {
            prefix
        } else {
            prefix.join("bin")
        });
    }
    dirs
}

#[cfg(test)]
mod parsing_tests {
    use super::{searched_names, version};

    #[test]
    fn discovery_names_do_not_expand_to_harness_launch_aliases() {
        assert_eq!(searched_names("codex", vec!["other-codex"]), ["codex"]);
        assert_eq!(
            searched_names("claude-code", vec!["claude", "claude-code"]),
            ["claude"]
        );
        assert_eq!(
            searched_names("custom", vec!["custom-agent"]),
            ["custom-agent"]
        );
    }

    #[test]
    fn the_first_semantic_word_loses_only_one_leading_v() {
        assert_eq!(version("codex 12 v1.2.3 9.8.7"), Some("1.2.3".into()));
        assert_eq!(version("release vv1.2.3"), None);
        assert_eq!(version("version unknown"), None);
    }
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn program(directory: &Path, name: &str, text: &str) -> PathBuf {
        std::fs::create_dir_all(directory).expect("directory");
        let path = directory.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{text}\n")).expect("program");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("executable");
        path
    }

    #[test]
    fn replacing_a_selected_program_invalidates_its_check_even_when_size_and_modification_time_match()
     {
        use std::fs::{File, FileTimes};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("selected");
        let replacement = dir.path().join("replacement");
        std::fs::write(&path, b"abc").unwrap();
        let first = Fingerprint::read(&path).unwrap();
        assert_eq!(
            first.sha256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        std::fs::write(&replacement, b"xyz").unwrap();
        let modified = path.metadata().unwrap().modified().unwrap();
        File::open(&replacement)
            .unwrap()
            .set_times(FileTimes::new().set_modified(modified))
            .unwrap();
        std::fs::rename(replacement, &path).unwrap();
        assert!(!first.matches(&path));
    }

    fn quoted(path: &Path) -> String {
        format!("'{}'", path.display().to_string().replace('\'', "'\\''"))
    }

    fn search_in(root: &Path) -> Search {
        Search {
            path: Some(root.join("bin").into_os_string()),
            home: Some(root.join("home").into_os_string()),
            appdata: Some(root.join("appdata").into_os_string()),
            prefix: None,
            user_config: None,
            windows: false,
        }
    }

    #[tokio::test]
    async fn search_locations_keep_path_home_platform_and_prefix_order() {
        let dir = tempfile::tempdir().unwrap();
        let mut search = search_in(dir.path());
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        search.path = Some(std::env::join_paths([&first, &second]).unwrap());
        let prefix = dir.path().join("prefix");
        search.prefix = Some(prefix.clone().into_os_string());
        let home = dir.path().join("home");
        assert_eq!(
            search_directories(&search, true).await,
            [
                first.clone(),
                second.clone(),
                home.join(".local/bin"),
                home.join(".npm-global/bin"),
                PathBuf::from("/opt/homebrew/bin"),
                PathBuf::from("/usr/local/bin"),
                prefix.join("bin")
            ]
        );
        search.windows = true;
        assert_eq!(
            search_directories(&search, true).await,
            [
                first.clone(),
                second.clone(),
                home.join(".local/bin"),
                home.join(".npm-global/bin"),
                dir.path().join("appdata/npm"),
                prefix
            ]
        );
        assert_eq!(search_directories(&search, false).await, [first, second]);
    }

    #[tokio::test]
    async fn an_environment_prefix_does_not_run_npm() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("npm-called");
        program(
            &dir.path().join("bin"),
            "npm",
            &format!("printf called > {}; printf '/unexpected'", quoted(&marker)),
        );
        let mut search = search_in(dir.path());
        let prefix = dir.path().join("chosen-prefix");
        search.prefix = Some(prefix.clone().into_os_string());
        let directories = search_directories(&search, true).await;
        assert_eq!(directories.last(), Some(&prefix.join("bin")));
        assert!(!marker.exists());
    }

    #[tokio::test]
    async fn npm_is_asked_config_get_prefix_only_when_no_environment_prefix_exists() {
        let dir = tempfile::tempdir().unwrap();
        let args = dir.path().join("npm-args");
        let prefix = dir.path().join("configured-prefix");
        program(
            &dir.path().join("bin"),
            "npm",
            &format!(
                "printf '%s\\n' \"$@\" > {}; printf '%s\\n' {}",
                quoted(&args),
                quoted(&prefix)
            ),
        );
        let search = search_in(dir.path());
        let directories = search_directories(&search, true).await;
        assert_eq!(
            std::fs::read_to_string(args).unwrap(),
            "config\nget\nprefix\n"
        );
        assert_eq!(directories.last(), Some(&prefix.join("bin")));
    }

    #[test]
    fn version_probes_clear_everything_except_the_connector_path() {
        let mut command = Command::new("controlled-version-probe");
        command
            .env("ENVIRONMENT_SECRET", "synthetic")
            .env("HOME", "/environment-home");
        command_environment(&mut command, Some(OsStr::new("/connector/bin")), &[]);
        let values = command
            .as_std()
            .get_envs()
            .map(|(key, value)| (key.to_owned(), value.map(OsStr::to_owned)))
            .collect::<Vec<_>>();
        assert_eq!(
            values,
            [(
                OsString::from("PATH"),
                Some(OsString::from("/connector/bin"))
            )]
        );
    }

    #[test]
    fn canonical_aliases_are_reported_once_at_their_first_search_location() {
        let dir = tempfile::tempdir().unwrap();
        let real = program(&dir.path().join("real"), "codex", "exit 0");
        let aliases = dir.path().join("aliases");
        std::fs::create_dir_all(&aliases).unwrap();
        let alias = aliases.join("codex");
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        assert_eq!(
            candidate_files(&[aliases, dir.path().join("real")], &["codex"], false),
            [alias]
        );
    }

    #[tokio::test]
    async fn missing_or_oversized_version_output_still_reports_the_existing_file_as_unknown() {
        let dir = tempfile::tempdir().unwrap();
        for text in [
            "printf 'no version was reported'",
            "i=0; while [ $i -lt 4097 ]; do printf x; i=$((i+1)); done",
        ] {
            let path = program(dir.path(), "codex", text);
            let found = discover_in(
                "codex",
                None,
                vec!["codex"],
                &[dir.path().into()],
                None,
                false,
                PROBE_TIMEOUT,
            )
            .await;
            assert_eq!(
                found,
                [Found {
                    kind: "codex".into(),
                    path,
                    version: "unknown".into()
                }]
            );
        }
        assert_eq!(
            version("codex v0.165.0 next 0.166.0"),
            Some("0.165.0".into())
        );
    }

    #[tokio::test]
    async fn discovery_reports_each_program_and_the_version_it_answers() {
        let dir = tempfile::tempdir().expect("directory");
        let first = program(
            &dir.path().join("one"),
            "codex",
            "printf 'codex-cli 0.164.0\\n'",
        );
        let second = program(
            &dir.path().join("two"),
            "codex",
            "printf 'codex-cli 0.165.0\\n'",
        );
        let dirs = vec![dir.path().join("one"), dir.path().join("two")];
        let found = discover_in(
            "codex",
            None,
            vec!["codex"],
            &dirs,
            None,
            false,
            PROBE_TIMEOUT,
        )
        .await;
        assert_eq!(
            found,
            vec![
                Found {
                    kind: "codex".into(),
                    path: first,
                    version: "0.164.0".into()
                },
                Found {
                    kind: "codex".into(),
                    path: second,
                    version: "0.165.0".into()
                }
            ]
        );
    }

    #[tokio::test]
    async fn the_adapters_program_names_discover_claude_independently_of_codex() {
        let dir = tempfile::tempdir().expect("directory");
        let claude = program(dir.path(), "claude", "printf '2.1.309 (Claude Code)\\n'");
        let found = discover_in(
            "claude-code",
            None,
            vec!["claude", "claude-code"],
            &[dir.path().into()],
            None,
            false,
            PROBE_TIMEOUT,
        )
        .await;
        assert_eq!(
            found,
            vec![Found {
                kind: "claude-code".into(),
                path: claude,
                version: "2.1.309".into()
            }]
        );
    }

    #[tokio::test]
    async fn a_program_that_does_not_answer_is_found_with_an_unknown_version() {
        let dir = tempfile::tempdir().expect("directory");
        let path = program(dir.path(), "codex", "exec /bin/sleep 5");
        let found = discover_in(
            "codex",
            None,
            vec!["codex"],
            &[dir.path().into()],
            None,
            false,
            PROBE_TIMEOUT,
        )
        .await;
        assert_eq!(
            found,
            vec![Found {
                kind: "codex".into(),
                path,
                version: "unknown".into()
            }]
        );
    }

    #[tokio::test]
    async fn an_empty_search_reports_no_program() {
        let dir = tempfile::tempdir().expect("directory");
        assert!(
            discover_in(
                "codex",
                None,
                vec!["codex"],
                &[dir.path().into()],
                None,
                false,
                PROBE_TIMEOUT
            )
            .await
            .is_empty()
        );
    }

    #[tokio::test]
    async fn a_configured_program_takes_precedence_over_other_discoveries() {
        let dir = tempfile::tempdir().expect("directory");
        let configured = program(
            &dir.path().join("selected"),
            "codex",
            "printf 'codex-cli 0.164.0\\n'",
        );
        program(
            &dir.path().join("search"),
            "codex",
            "printf 'codex-cli 0.165.0\\n'",
        );
        let found = discover_in(
            "codex",
            configured.to_str(),
            vec!["codex"],
            &[dir.path().join("search")],
            None,
            false,
            PROBE_TIMEOUT,
        )
        .await;
        assert_eq!(
            found,
            vec![Found {
                kind: "codex".into(),
                path: configured,
                version: "0.164.0".into()
            }]
        );
    }

    #[tokio::test]
    async fn a_configured_path_keeps_its_launch_alias_without_expanding_discovery() {
        let dir = tempfile::tempdir().unwrap();
        let selected = program(dir.path(), "claude-code", "printf '2.1.312\\n'");
        let found = discover_in(
            "claude-code",
            selected.to_str(),
            vec!["claude"],
            &[],
            None,
            false,
            PROBE_TIMEOUT,
        )
        .await;
        assert_eq!(
            found,
            [Found {
                kind: "claude-code".into(),
                path: selected,
                version: "2.1.312".into()
            }]
        );
    }

    #[test]
    fn windows_candidates_include_both_executable_and_command_files() {
        let dir = tempfile::tempdir().expect("directory");
        let exe = program(dir.path(), "claude.exe", "exit 0");
        let cmd = program(dir.path(), "claude.cmd", "exit 0");
        assert_eq!(
            candidate_files(&[dir.path().into()], &["claude"], true),
            [exe.clone(), cmd]
        );
        assert_eq!(
            resolve_named_for("claude", Some(dir.path().as_os_str()), true),
            Some(exe)
        );
    }

    #[test]
    fn found_programs_are_not_reported_as_confirmed_and_removal_withdraws_authorization() {
        let dir = tempfile::tempdir().unwrap();
        let codex = program(dir.path(), "codex", "exit 0");
        let claude = program(dir.path(), "claude", "exit 0");
        let discovery = Discovery::new(Arc::new(crate::harnesses::AdapterRegistry::new()));
        let selected = codex.display().to_string();
        *discovery.snapshot.write().unwrap() = Snapshot {
            observed: true,
            fingerprints: BTreeMap::from([(
                codex.clone(),
                Arc::new(OnceLock::from(Fingerprint::read(&codex).unwrap())),
            )]),
            kinds: vec!["codex".into(), "claude-code".into()],
            configured: BTreeMap::from([("codex".into(), selected.clone())]),
            found: vec![
                Found {
                    kind: "codex".into(),
                    path: codex,
                    version: "0.164.0".into(),
                },
                Found {
                    kind: "claude-code".into(),
                    path: claude,
                    version: "2.1.309".into(),
                },
            ],
            sign_ins: BTreeMap::new(),
        };
        let mut policy = orch_link_contract::policy::LocalPolicy::default();
        policy
            .agent_harnesses
            .push(orch_link_contract::policy::PolicyHarness {
                kind: "codex".into(),
                path: selected,
                confirmation: None,
            });
        let machine = |policy| {
            crate::facts::machine_facts(
                &crate::facts::Host {
                    hostname: "test".into(),
                    os_version: "test".into(),
                    cpus: 1,
                    memory_bytes: 1,
                },
                crate::facts::FactsDraft::default(),
                Some(policy),
                orch_link_contract::session::MachineFactsRates::default(),
                0,
            )
        };
        let mut facts = machine(policy.clone());
        discovery.apply(&mut facts);
        assert!(facts.harnesses[0].sha256.is_some());
        assert!(
            facts.discovered_harnesses.as_ref().unwrap()[0]
                .sha256
                .is_none()
        );
        assert_eq!(
            facts
                .harnesses
                .iter()
                .map(|row| row.kind.as_str())
                .collect::<Vec<_>>(),
            ["codex"]
        );
        assert_eq!(
            facts
                .discovered_harnesses
                .as_ref()
                .unwrap()
                .iter()
                .map(|row| row.kind.as_str())
                .collect::<Vec<_>>(),
            ["claude-code"]
        );
        policy.agent_harnesses.clear();
        let mut after_removal = machine(policy);
        discovery.apply(&mut after_removal);
        assert!(after_removal.harnesses.is_empty());
        assert_eq!(after_removal.discovered_harnesses.unwrap().len(), 1);
    }

    /// A registry whose Claude Code adapter says whatever `said` holds, and watches `watched`.
    fn registry_that_says(
        said: Arc<RwLock<crate::harnesses::SignInReading>>,
        watched: PathBuf,
    ) -> Arc<crate::harnesses::AdapterRegistry> {
        use crate::harnesses::{AdapterRegistration, AdapterRegistry, HomeRule, SignInSource};
        let mut registry = AdapterRegistry::new();
        registry
            .register(AdapterRegistration {
                kind: "claude-code",
                adapter_version: 1,
                builtin: true,
                needs_binary: true,
                home_rule: HomeRule::Connector,
                factory: Arc::new(|_| panic!("program discovery never starts a harness adapter")),
            })
            .unwrap();
        registry.program_names("claude-code", &["claude"]);
        registry.set_sign_in(
            "claude-code",
            SignInSource {
                read: Arc::new(move |_| {
                    let said = Arc::clone(&said);
                    Box::pin(async move { *said.read().unwrap() })
                }),
                watch: Arc::new(move || vec![watched.clone()]),
            },
        );
        Arc::new(registry)
    }

    async fn observed_with_sign_in(discovery: &Discovery) {
        let mut snapshot = discovery.observe(BTreeMap::new()).await;
        snapshot.sign_ins = discovery.read_sign_ins(&snapshot.found).await;
        *discovery.snapshot.write().unwrap() = snapshot;
    }

    fn reported(discovery: &Discovery) -> orch_link_contract::session::MachineFactsHarness {
        let mut facts = crate::facts::machine_facts(
            &crate::facts::Host {
                hostname: "test".into(),
                os_version: "test".into(),
                cpus: 1,
                memory_bytes: 1,
            },
            crate::facts::FactsDraft::default(),
            Some(orch_link_contract::policy::LocalPolicy::default()),
            orch_link_contract::session::MachineFactsRates::default(),
            0,
        );
        discovery.apply(&mut facts);
        facts.discovered_harnesses.unwrap().remove(0)
    }

    #[tokio::test]
    async fn only_a_program_that_says_it_is_signed_in_is_told_to_the_system_as_a_sign_in() {
        use crate::harnesses::SignInReading;
        let dir = tempfile::tempdir().unwrap();
        program(dir.path(), "claude", "printf '2.1.309 (Claude Code)\\n'");
        let said = Arc::new(RwLock::new(SignInReading {
            signed_in: Some(true),
            lapses_at: None,
        }));
        let discovery = Discovery::with_test_search(
            registry_that_says(Arc::clone(&said), dir.path().join("credentials")),
            dir.path().to_owned(),
        );
        observed_with_sign_in(&discovery).await;
        assert_eq!(
            discovery.signed_in_kinds().into_iter().collect::<Vec<_>>(),
            ["claude-code"]
        );
        for not_now in [
            // Its adapter cannot say: the person's press stays.
            SignInReading {
                signed_in: None,
                lapses_at: None,
            },
            SignInReading {
                signed_in: Some(false),
                lapses_at: None,
            },
        ] {
            *said.write().unwrap() = not_now;
            observed_with_sign_in(&discovery).await;
            assert!(discovery.signed_in_kinds().is_empty());
        }
    }

    #[tokio::test]
    async fn a_found_program_reports_what_it_says_of_its_sign_in_and_follows_its_renewal() {
        use crate::harnesses::SignInReading;
        let dir = tempfile::tempdir().unwrap();
        program(dir.path(), "claude", "printf '2.1.309 (Claude Code)\\n'");
        let login = dir.path().join("credentials");
        let said = Arc::new(RwLock::new(SignInReading {
            signed_in: Some(false),
            lapses_at: None,
        }));
        let discovery = Discovery::with_test_search(
            registry_that_says(Arc::clone(&said), login.clone()),
            dir.path().to_owned(),
        );
        observed_with_sign_in(&discovery).await;
        assert_eq!(
            reported(&discovery).sign_in.map(|said| said.state),
            Some(SignInState::NotSignedIn)
        );
        // Nothing changed in the files that are watched: the program is not asked again.
        *said.write().unwrap() = SignInReading {
            signed_in: Some(true),
            lapses_at: None,
        };
        let mut changes = discovery.changes();
        changes.borrow_and_update();
        assert!(!discovery.look_at_sign_in_files().await);
        assert_eq!(
            reported(&discovery).sign_in.map(|said| said.state),
            Some(SignInState::NotSignedIn)
        );
        // The program renews its login: the file changes, the program is asked, and the machine reports it.
        std::fs::write(&login, "a renewed login").unwrap();
        assert!(discovery.look_at_sign_in_files().await);
        assert!(
            changes.has_changed().unwrap(),
            "the machine's facts are reported again"
        );
        assert_eq!(
            reported(&discovery).sign_in.map(|said| said.state),
            Some(SignInState::SignedIn)
        );
        // The same file again asks nothing more.
        assert!(!discovery.look_at_sign_in_files().await);
    }

    #[tokio::test]
    async fn a_lapsed_login_is_not_reported_as_a_sign_in_and_a_program_that_cannot_say_is_not_told()
    {
        use crate::harnesses::SignInReading;
        let dir = tempfile::tempdir().unwrap();
        program(dir.path(), "claude", "printf '2.1.309 (Claude Code)\\n'");
        let lapsed = orch_types::Time::new(chrono::Utc::now() - chrono::Duration::minutes(5));
        let said = Arc::new(RwLock::new(SignInReading {
            signed_in: Some(true),
            lapses_at: Some(lapsed),
        }));
        let discovery = Discovery::with_test_search(
            registry_that_says(Arc::clone(&said), dir.path().join("credentials")),
            dir.path().to_owned(),
        );
        observed_with_sign_in(&discovery).await;
        let told = reported(&discovery).sign_in.unwrap();
        assert_eq!(told.state, SignInState::NotSignedIn);
        assert_eq!(told.lapses_at, Some(lapsed));
        *said.write().unwrap() = SignInReading {
            signed_in: None,
            lapses_at: None,
        };
        observed_with_sign_in(&discovery).await;
        assert_eq!(
            reported(&discovery).sign_in.map(|said| said.state),
            Some(SignInState::CannotTell)
        );
    }
}
