//! What a process read of the directory's own files when it started, so that a turn restarts it only for a change.
//!
//! The harness reads its instruction files, the project's settings, its rules, commands, skills and agents when a
//! process starts, and keeps what it read. A process resumed at an idle turn boundary reads them again, so a change
//! made between two turns (a `CLAUDE.md` written through Files, a rule the agent itself added) holds from the next
//! turn on. Restarting at every boundary gave that, and put a start and a resume of the whole conversation before
//! every turn: about a second (0.8 to 1.1 s measured, on threads of fifteen and of eighty turns alike), and a
//! first request of each turn made before the servers the program connects at its start were there. This module
//! takes a stamp of those files before a process starts; at the next boundary the stamp is taken again, and the
//! process is restarted only where the two differ. Where a stamp cannot be taken whole, there is none, and the
//! process is restarted as before.
//!
//! What is stamped is what a starting process of this build reads and nothing restarts it for otherwise: the
//! instruction files and the project settings of each directory from the workspace root to where the session works,
//! the configuration directories beside them, the same in the harness's home with the sign-in file, the servers a
//! person configured in the harness's own user file, the thread's own skills, the notes' index where the harness
//! keeps the notes, and every file the process itself reported loading (an import of a `CLAUDE.md`, a nested one).
//! What a turn states (model, effort, approval and sandbox mode) and what the session is opened with (instructions,
//! tools, servers of Orch) restart the process by themselves in [`crate::conversation`], as does a credential that
//! Orch changes.
//!
//! A stamp looks at a file and reads none (the user file apart, for the servers in it), so it cannot tell two
//! writes of one length that fall into one step of the file system's clock. A stamp that holds a file written
//! within [`SETTLE`] before it was taken says so, and the process it belongs to is restarted at the next boundary
//! whatever the files look like then: one start more after a change, never a change that goes unread. A file whose
//! time lies ahead of this machine's clock (another machine's file system, a clock that was set back) stays
//! unsettled until the clock has passed it, and the session is started before every turn until then.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use orch_agent_contract::discovery::McpSearch;
use orch_agent_contract::session::{NoteKeeper, SessionSpec, directory_chain};

use crate::sessions::{HarnessSetup, through_executor};

/// The files of a directory on the way from the workspace root to where the session works that a starting process
/// reads by name: the instruction files, the project's settings and its own list of MCP servers.
const DIRECTORY_FILES: [&str; 8] = [
    "CLAUDE.md",
    ".claude/CLAUDE.md",
    "CLAUDE.local.md",
    "AGENTS.md",
    ".claude/AGENTS.md",
    ".claude/settings.json",
    ".claude/settings.local.json",
    ".mcp.json",
];
/// The configuration directories of a project and of the harness's home whose files a starting process reads.
const CONFIGURATION_DIRECTORIES: [&str; 5] =
    ["rules", "commands", "skills", "agents", "output-styles"];
/// The files of the harness's home that a starting process reads by name: its instruction file, its settings and
/// the sign-in it runs on. A sign-in written again by anyone (the person, another process of the program that
/// renewed it) is read by the process the next turn starts, as it was when every turn started one.
const HOME_FILES: [&str; 3] = ["CLAUDE.md", "settings.json", crate::provider::LOGIN_FILE];
/// How long before a stamp a file must have been written for the stamp to tell a later write of it: two seconds,
/// the coarsest step in which a file system in use keeps the time of a write (FAT; older Unix file systems keep
/// whole seconds, current ones the kernel's tick of some milliseconds).
const SETTLE: Duration = Duration::from_secs(2);

/// What a file or a directory entry looked like: enough to notice a write, a replacement or a removal without
/// reading a byte of it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stamp {
    directory: bool,
    length: u64,
    modified: Option<SystemTime>,
    /// On Unix, where the entry is (device and inode) and when its inode last changed: a file rewritten with its
    /// length and time kept, or replaced by another, still differs.
    identity: Option<(u64, u64, i64, i64)>,
    /// Where a link points, as written.
    link: Option<PathBuf>,
}

impl Stamp {
    /// Whether the entry was written less than [`SETTLE`] before `taken`, or after it by the file system's own
    /// clock: a write after the stamp could then leave it looking the same.
    fn fresh(&self, taken: SystemTime) -> bool {
        let settled = |at: SystemTime| taken.duration_since(at).is_ok_and(|since| since >= SETTLE);
        let changed = self.identity.map(|(_, _, seconds, nanoseconds)| {
            SystemTime::UNIX_EPOCH
                + Duration::new(
                    u64::try_from(seconds).unwrap_or_default(),
                    u32::try_from(nanoseconds).unwrap_or_default(),
                )
        });
        !self.modified.is_some_and(settled) || !changed.is_none_or(settled)
    }
}

fn stamp(path: &Path) -> Option<Stamp> {
    let own = std::fs::symlink_metadata(path).ok()?;
    let link = own
        .file_type()
        .is_symlink()
        .then(|| std::fs::read_link(path).ok())
        .flatten();
    // A link is followed to what it names: a `CLAUDE.md` that is a link to `AGENTS.md` changes when that file does.
    let meta = if link.is_some() {
        std::fs::metadata(path).unwrap_or(own)
    } else {
        own
    };
    #[cfg(unix)]
    let identity = {
        use std::os::unix::fs::MetadataExt;
        Some((meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()))
    };
    #[cfg(not(unix))]
    let identity = None;
    Some(Stamp {
        directory: meta.is_dir(),
        length: if meta.is_dir() { 0 } else { meta.len() },
        modified: meta.modified().ok(),
        identity,
        link,
    })
}

/// The stamps of the files a process of this session reads when it starts.
#[derive(Debug, Clone)]
pub struct DirectoryFiles {
    entries: BTreeMap<PathBuf, Option<Stamp>>,
    /// The servers a person configured in the harness's own user file, for themselves and for a directory of the
    /// chain, each by its name, where it holds and the digest of its definition. The file itself is no entry: the
    /// program writes what it remembers into it (and so does every other session of the program on the machine),
    /// and none of that is read by a process in a way a restart would change.
    servers: Vec<String>,
    /// A file was written so shortly before it was stamped that a write after the stamp could leave it looking the
    /// same: this stamp cannot say that nothing changed.
    unsettled: bool,
}

impl DirectoryFiles {
    /// The stamp as the files stand now, or none where it cannot be taken whole: the session's tools run somewhere
    /// else (its files are not here to look at), the working directory is not under the workspace root, or the
    /// configuration directories hold more than the profile lets a stamp hold (`stamp_entries`,
    /// [`crate::config::DEFAULT_STAMP_ENTRIES`]). `reported` are the files the process said it loaded.
    #[must_use]
    pub fn now(
        setup: &HarnessSetup,
        spec: &SessionSpec,
        reported: &BTreeSet<PathBuf>,
    ) -> Option<Self> {
        Self::at(setup, spec, reported, SystemTime::now())
    }

    /// [`DirectoryFiles::now`], taken at `taken`.
    fn at(
        setup: &HarnessSetup,
        spec: &SessionSpec,
        reported: &BTreeSet<PathBuf>,
        taken: SystemTime,
    ) -> Option<Self> {
        if through_executor(spec) {
            return None;
        }
        let mut seen = BTreeMap::new();
        // The count is the only bound of the walks: a skill keeps its parts as deep as it likes (the skills the
        // program syncs into its home lie six directories down), and a link is never followed into, so no walk goes
        // round. A profile that sets it to nothing takes no stamp.
        let mut left = usize::try_from(setup.config.stamp_entries)
            .ok()
            .filter(|entries| *entries > 0)?;
        let chain = directory_chain(&spec.settings.workspace_root, &spec.settings.cwd)?;
        for directory in &chain {
            for name in DIRECTORY_FILES {
                let path = directory.join(name);
                let stamp = stamp(&path);
                seen.insert(path, stamp);
            }
            for name in CONFIGURATION_DIRECTORIES {
                walk(&directory.join(".claude").join(name), &mut left, &mut seen)?;
            }
        }
        if let Some(home) = setup.files_home() {
            for name in HOME_FILES {
                let path = home.join(name);
                let stamp = stamp(&path);
                seen.insert(path, stamp);
            }
            for name in CONFIGURATION_DIRECTORIES {
                walk(&home.join(name), &mut left, &mut seen)?;
            }
        }
        // The thread's own skills, which the process takes as a plugin: the connector lays them out again when the
        // thread is given others, in the same directory.
        if let Some(skills) = spec
            .skills
            .as_ref()
            .filter(|_| !crate::confinement::no_tools(spec))
        {
            walk(Path::new(&skills.dir), &mut left, &mut seen)?;
        }
        if let Some(memory) = spec
            .settings
            .memory
            .as_ref()
            .filter(|memory| memory.kept_by == NoteKeeper::Harness)
        {
            let path =
                Path::new(&memory.directory).join(orch_agent_contract::session::MEMORY_INDEX_FILE);
            let stamp = stamp(&path);
            seen.insert(path, stamp);
        }
        for path in reported {
            if !seen.contains_key(path) {
                seen.insert(path.clone(), stamp(path));
            }
        }
        let user_file =
            crate::discovery::user_configuration(setup.home.as_deref(), &setup.inherited);
        let servers = crate::discovery::native_servers(
            user_file.as_deref(),
            &McpSearch {
                directories: chain
                    .iter()
                    .map(|directory| directory.display().to_string())
                    .collect(),
            },
            false,
        )
        .into_iter()
        .map(|(found, _)| {
            format!(
                "{:?} {} {} {}",
                found.scope,
                found.directory.unwrap_or_default(),
                found.name,
                found.digest
            )
        })
        .collect();
        // The user file is read, so what it holds is compared and not how it looks: it settles nothing.
        let unsettled = seen.values().flatten().any(|stamp| stamp.fresh(taken));
        Some(Self {
            entries: seen,
            servers,
            unsettled,
        })
    }

    /// Whether a file this stamp holds may have changed by the time `now` was taken: one differs, or this stamp
    /// could not tell.
    #[must_use]
    pub fn changed_by(&self, now: &Self) -> bool {
        self.unsettled || self.entries != now.entries || self.servers != now.servers
    }

    /// The process said it loaded `path` just now: unless it is stamped already, it is as it stands.
    pub fn loaded(&mut self, path: &Path) {
        if !self.entries.contains_key(path) {
            let stamp = stamp(path);
            self.unsettled |= stamp
                .as_ref()
                .is_some_and(|stamp| stamp.fresh(SystemTime::now()));
            self.entries.insert(path.to_path_buf(), stamp);
        }
    }
}

/// Stamps `directory` and what is under it, links not followed into. None when the entries run out.
fn walk(
    directory: &Path,
    left: &mut usize,
    seen: &mut BTreeMap<PathBuf, Option<Stamp>>,
) -> Option<()> {
    if seen.contains_key(directory) {
        // Walked already: where a person's home is the workspace root, its configuration directories are the
        // project's too, and their entries count once.
        return Some(());
    }
    let own = stamp(directory);
    let enter = own
        .as_ref()
        .is_some_and(|own| own.directory && own.link.is_none());
    seen.insert(directory.to_path_buf(), own);
    if !enter {
        return Some(());
    }
    let Ok(entries) = std::fs::read_dir(directory) else {
        // A directory that cannot be listed is stamped by itself: its own time changes when its entries do.
        return Some(());
    };
    for entry in entries.flatten() {
        *left = left.checked_sub(1)?;
        let path = entry.path();
        let is_directory = entry
            .file_type()
            .is_ok_and(|kind| kind.is_dir() && !kind.is_symlink());
        if is_directory {
            walk(&path, left, seen)?;
        } else {
            let stamp = stamp(&path);
            seen.insert(path, stamp);
        }
    }
    Some(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test fails by panicking")]
mod tests {
    use super::*;
    use serde_json::json;

    fn spec(root: &Path, cwd: &Path, executor: bool) -> SessionSpec {
        serde_json::from_value(json!({"opening_id":orch_types::new_id(),"agent_id":orch_types::new_id(),"thread_id":orch_types::new_id(),"segment_id":orch_types::new_id(),"mode":"new","native_session_ref":null,"upto_turn_ordinal":null,"workspace_root":root,"instruction_root_marker":false,"directory":root,"cwd":cwd,"mounts":[],"model":"claude-opus-5","effort":null,"params":{},"approval_mode":"on_request","sandbox_mode":"workspace","instructions":"","memory":null,"arrangement":"together","orch_tools":[],"output_capture_bytes":67108864, "web_action_wait_secs":120,"raw_events":false,"session_key":"abc","archive":null,"history":null,"provider":{"path":"native","provider_id":orch_types::new_id()},"exec":{"executor": if executor { json!("orch-exec") } else { json!(null) },"environment_id":orch_types::new_id(),"generation":1},"mcp":[]})).unwrap()
    }

    fn setup(home: &Path) -> HarnessSetup {
        HarnessSetup {
            program: "claude".into(),
            home: Some(home.to_path_buf()),
            managed_home: true,
            loopback: orch_agent_contract::loopback::Loopback::new(
                41231,
                orch_plugin_contract::Secret::new("t".repeat(64)),
            ),
            profile_env: BTreeMap::new(),
            config: crate::config::ProfileConfig::default(),
            inherited: BTreeMap::from([("PATH".to_owned(), "/usr/bin".to_owned())]),
            as_root: false,
            sandbox: Default::default(),
        }
    }

    /// The stamp as it is taken once everything written so far has settled: a while from now.
    fn settled(
        setup: &HarnessSetup,
        spec: &SessionSpec,
        reported: &BTreeSet<PathBuf>,
    ) -> Option<DirectoryFiles> {
        DirectoryFiles::at(setup, spec, reported, SystemTime::now() + 2 * SETTLE)
    }

    /// Writes `path` as a write a while after the one before: its time is moved on by hand, since two writes of
    /// one length that fall into one step of the file system's clock look the same, which is what an unsettled
    /// stamp is for and no part of what these cases show.
    fn write_later(path: &Path, content: &str, writes: &mut u64) {
        std::fs::write(path, content).unwrap();
        *writes += 1;
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(3_600 - *writes * 10))
            .unwrap();
    }

    #[test]
    fn a_stamp_stays_the_same_until_a_file_a_starting_process_reads_is_written_made_or_removed() {
        let workspace = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let root = workspace.path();
        std::fs::create_dir_all(root.join("api/.claude/rules")).unwrap();
        std::fs::write(root.join("CLAUDE.md"), "root").unwrap();
        std::fs::write(root.join("api/.claude/rules/style.md"), "style").unwrap();
        std::fs::write(root.join("api/notes.txt"), "work").unwrap();
        let setup = setup(home.path());
        let spec = spec(root, &root.join("api"), false);
        let none = BTreeSet::new();
        let at_start = settled(&setup, &spec, &none).unwrap();
        // The work of a turn changes the workspace and none of these files.
        std::fs::write(root.join("api/notes.txt"), "more work").unwrap();
        std::fs::create_dir_all(root.join("api/src")).unwrap();
        std::fs::write(root.join("api/src/main.rs"), "fn main() {}").unwrap();
        assert!(!at_start.changed_by(&settled(&setup, &spec, &none).unwrap()));
        // A new instruction file, a rule written again, a new command, the home's own files, a removal: each differs.
        let mut last = at_start;
        let mut differs = |what: &str| {
            let now = settled(&setup, &spec, &none).unwrap();
            assert!(last.changed_by(&now), "{what}");
            assert!(
                !now.changed_by(&settled(&setup, &spec, &none).unwrap()),
                "{what}, once"
            );
            last = now;
        };
        let mut writes = 0;
        std::fs::write(root.join("api/CLAUDE.md"), "api").unwrap();
        differs("a new instruction file where the session works");
        write_later(
            &root.join("api/.claude/rules/style.md"),
            "other",
            &mut writes,
        );
        differs("a rule written again, with the same length");
        std::fs::create_dir_all(root.join(".claude/commands")).unwrap();
        std::fs::write(root.join(".claude/commands/ship.md"), "ship").unwrap();
        differs("a new command of the project");
        std::fs::write(home.path().join("CLAUDE.md"), "mine").unwrap();
        differs("the instruction file of the harness's home");
        std::fs::write(home.path().join(crate::provider::LOGIN_FILE), "{}").unwrap();
        differs("the sign-in the program runs on");
        std::fs::write(root.join(".mcp.json"), "{}").unwrap();
        differs("the project's own list of servers");
        std::fs::remove_file(root.join("CLAUDE.md")).unwrap();
        differs("an instruction file removed");
    }

    #[test]
    fn a_stamp_that_holds_a_file_written_a_moment_before_it_cannot_say_that_nothing_changed() {
        let workspace = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let root = workspace.path();
        std::fs::write(root.join("CLAUDE.md"), "one").unwrap();
        let setup = setup(home.path());
        let spec = spec(root, root, false);
        let none = BTreeSet::new();
        // Taken as a process starts right after the write: a second write of the same length within the same
        // step of the clock would look like the first.
        let at_once = DirectoryFiles::now(&setup, &spec, &none).unwrap();
        std::fs::write(root.join("CLAUDE.md"), "two").unwrap();
        assert!(at_once.changed_by(&DirectoryFiles::now(&setup, &spec, &none).unwrap()));
        // The same files, stamped once they have settled, are told apart from themselves no more.
        let later = settled(&setup, &spec, &none).unwrap();
        assert!(!later.changed_by(&settled(&setup, &spec, &none).unwrap()));
        // A file the process reports loading a moment after it was written unsettles the stamp it joins.
        let mut joined = settled(&setup, &spec, &none).unwrap();
        std::fs::write(root.join("imported.md"), "rule").unwrap();
        joined.loaded(&root.join("imported.md"));
        let reported: BTreeSet<PathBuf> = [root.join("imported.md")].into();
        assert!(joined.changed_by(&settled(&setup, &spec, &reported).unwrap()));
    }

    #[test]
    fn a_file_the_process_reported_loading_is_stamped_and_a_session_whose_files_are_elsewhere_has_no_stamp()
     {
        let workspace = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let root = workspace.path();
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(root.join("CLAUDE.md"), "@docs/rule.md").unwrap();
        std::fs::write(root.join("docs/rule.md"), "one").unwrap();
        let setup = setup(home.path());
        let local = spec(root, root, false);
        let reported: BTreeSet<PathBuf> = [root.join("docs/rule.md")].into();
        let at_start = settled(&setup, &local, &reported).unwrap();
        let unreported = settled(&setup, &local, &BTreeSet::new()).unwrap();
        write_later(&root.join("docs/rule.md"), "two", &mut 0);
        assert!(
            at_start.changed_by(&settled(&setup, &local, &reported).unwrap()),
            "an imported file changed"
        );
        // Without the report the import is no file a stamp knows of.
        assert!(!unreported.changed_by(&settled(&setup, &local, &BTreeSet::new()).unwrap()));
        assert!(DirectoryFiles::now(&setup, &spec(root, root, true), &reported).is_none());
        // A working directory that is not under the workspace root has no chain to stamp.
        assert!(DirectoryFiles::now(&setup, &spec(root, home.path(), false), &reported).is_none());
    }

    #[test]
    fn a_skill_whose_parts_lie_many_directories_down_is_stamped_whole() {
        let workspace = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let root = workspace.path();
        // As the program lays out the skills it syncs into its home: synced/<bucket>/<skill>/scripts/office/part.
        let deep = home
            .path()
            .join("skills/synced/bucket/docx/scripts/office/helpers");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("part.py"), "one").unwrap();
        let setup = setup(home.path());
        let spec = spec(root, root, false);
        let none = BTreeSet::new();
        let at_start = settled(&setup, &spec, &none).unwrap();
        assert!(!at_start.changed_by(&settled(&setup, &spec, &none).unwrap()));
        write_later(&deep.join("part.py"), "two", &mut 0);
        assert!(at_start.changed_by(&settled(&setup, &spec, &none).unwrap()));
    }

    #[test]
    fn the_skills_a_thread_is_given_and_the_servers_of_the_programs_own_file_are_part_of_the_stamp()
    {
        let workspace = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let given = tempfile::tempdir().unwrap();
        let root = workspace.path();
        std::fs::create_dir_all(given.path().join("skills/review")).unwrap();
        std::fs::write(given.path().join("skills/review/SKILL.md"), "review").unwrap();
        let user_file = home.path().join(".claude.json");
        let own = |servers: orch_types::Json, remembered: u64| {
            json!({"numStartups": remembered, "mcpServers": servers,
                "projects": {(root.display().to_string()): {"lastCost": remembered}}})
            .to_string()
        };
        std::fs::write(
            &user_file,
            own(json!({"docs":{"command":"docs-server"}}), 1),
        )
        .unwrap();
        let setup = setup(home.path());
        let mut spec = spec(root, root, false);
        spec.skills = Some(orch_agent_contract::session::SessionSkills {
            dir: given.path().display().to_string(),
            names: vec!["review".into()],
        });
        let none = BTreeSet::new();
        let mut last = settled(&setup, &spec, &none).unwrap();
        // What the program remembers in its own file changes with every session of it on the machine: no restart.
        let mut writes = 0;
        write_later(
            &user_file,
            &own(json!({"docs":{"command":"docs-server"}}), 2),
            &mut writes,
        );
        assert!(!last.changed_by(&settled(&setup, &spec, &none).unwrap()));
        let mut differs = |what: &str| {
            let now = settled(&setup, &spec, &none).unwrap();
            assert!(last.changed_by(&now), "{what}");
            last = now;
        };
        write_later(
            &user_file,
            &own(
                json!({"docs":{"command":"docs-server","args":["--all"]}}),
                3,
            ),
            &mut writes,
        );
        differs("a server of the person's own changed");
        write_later(
            &user_file,
            &own(
                json!({"docs":{"command":"docs-server","args":["--all"]},"search":{"type":"http","url":"https://search.example/mcp"}}),
                4,
            ),
            &mut writes,
        );
        differs("a server added to the person's own");
        std::fs::create_dir_all(given.path().join("skills/ship")).unwrap();
        std::fs::write(given.path().join("skills/ship/SKILL.md"), "ship").unwrap();
        differs("a skill given to the thread");
        write_later(
            &given.path().join("skills/review/SKILL.md"),
            "REVIEW",
            &mut writes,
        );
        differs("a skill of the thread written again");
    }

    #[test]
    fn the_configuration_directories_of_a_home_that_is_the_workspace_root_count_once() {
        // A person works in their home: `<home>/.claude` is the harness's home and the project's own directory.
        let person = tempfile::tempdir().unwrap();
        let root = person.path();
        let skills = root.join(".claude/skills/review");
        std::fs::create_dir_all(&skills).unwrap();
        for number in 0..6 {
            std::fs::write(skills.join(format!("part-{number}.md")), "x").unwrap();
        }
        let mut setup = setup(&root.join(".claude"));
        let spec = spec(root, root, false);
        // The skill's directory and its six parts are seven entries; counted for the project and again for the home
        // they would be fourteen.
        setup.config.stamp_entries = 10;
        assert!(DirectoryFiles::now(&setup, &spec, &BTreeSet::new()).is_some());
    }

    #[test]
    fn configuration_directories_with_more_entries_than_a_stamp_holds_have_no_stamp() {
        let workspace = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let root = workspace.path();
        let skills = root.join(".claude/skills/many");
        std::fs::create_dir_all(&skills).unwrap();
        for number in 0..=8 {
            std::fs::write(skills.join(format!("part-{number}.md")), "x").unwrap();
        }
        let spec = spec(root, root, false);
        let mut setup = setup(home.path());
        // Nine parts and the directory they lie in are more than a stamp of eight entries holds.
        setup.config.stamp_entries = 8;
        assert!(DirectoryFiles::now(&setup, &spec, &BTreeSet::new()).is_none());
        setup.config.stamp_entries = 64;
        assert!(DirectoryFiles::now(&setup, &spec, &BTreeSet::new()).is_some());
        // A profile that lets a stamp hold nothing has none: its sessions start a process before every turn.
        setup.config.stamp_entries = 0;
        assert!(DirectoryFiles::now(&setup, &spec, &BTreeSet::new()).is_none());
    }
}
