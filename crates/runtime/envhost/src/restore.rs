//! Complete namespace restore plans and durable guarded file restoration.
//!
//! Plans read actual files only on an explicit restore request. Their fingerprint covers every
//! included name, type, content or raw link and executable bit, while a private version record
//! also catches an identical-looking path recreated after the plan. Project Git metadata and
//! ignored data stay outside coverage. Confirmation must recheck the same generation, directory,
//! namespace and ignores, then keep a complete undo state before the first workspace write.

use std::collections::BTreeMap;

use orch_api_contract::source::{ExpectedAbsent, RestoreAction, RestoreExpected, RestorePath};
use orch_link_contract::source::{FsRestorePlan, FsRestorePlanResult};
use orch_types::{Hash, Id, Time};
use serde::{Deserialize, Serialize};

use crate::error::{HostError, Result};
use crate::file_states::{FileStates, GitRules};
use crate::files::Files;
use crate::index::IndexEntry;
use crate::manifest::{EntryKind, ManifestEntry};
use crate::paths::{Locate, RelPath};
use crate::platform;
use crate::state_store::{EXECUTABLE_BITS, RecordPolicy, atomic_write, read_bounded};
use crate::walk::{Flow, walk};
mod touched;
use touched::{scan_selected, touched_plan};

/// Ordinary file creation bits, before the process's umask, matching workspace writes.
const NEW_FILE_BITS: u32 = 0o666;
/// Ordinary directory creation bits, before the process's umask, matching workspace mkdir.
const NEW_DIRECTORY_BITS: u32 = 0o777;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum JournalPhase {
    Prepared,
    Applying,
    RollingBack,
    Complete,
    RolledBack,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    path: String,
    before: Option<ManifestEntry>,
    after: Option<ManifestEntry>,
}

struct Temporary {
    directory: platform::Dir,
    name: std::ffi::OsString,
    owned: bool,
}

impl Drop for Temporary {
    fn drop(&mut self) {
        if self.owned {
            let _ = self.directory.unlink(&self.name);
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    job_id: Id,
    plan_blob: Hash,
    snapshot_id: Id,
    undo_snapshot_id: Id,
    generation: i64,
    directory: String,
    phase: JournalPhase,
    next: usize,
    rollback_next: usize,
    /// The steps of the plan this journal names, in the order they are taken. They follow from the
    /// plan alone ([`steps`]), which is read before any journal is, so they are not written with every
    /// step taken: a journal that held them was written whole once a step, which for a restore of
    /// thousands of files is thousands of times all of them.
    #[serde(skip)]
    steps: Vec<Step>,
    result: Option<orch_link_contract::source::FsRestoreResult>,
}

/// How often a running restore keeps its place. Each keeping is two flushes to disk; a restart looks again
/// at no more than the steps of this long.
const KEEP_PLACE_EVERY: std::time::Duration = std::time::Duration::from_millis(250);

fn journal_path(states: &FileStates, job: Id) -> std::path::PathBuf {
    states
        .store()
        .root()
        .join("journals")
        .join(format!("{job}.json"))
}

fn keep_journal(states: &FileStates, journal: &Journal) -> Result<()> {
    let bytes =
        serde_json::to_vec(journal).map_err(|error| HostError::Internal(error.to_string()))?;
    atomic_write(&journal_path(states, journal.job_id), &bytes)
}

/// A failed effect is still held until this journal has completed or returned every applied path.
pub fn recovery_required(states: &FileStates, job: Id) -> Result<bool> {
    let path = journal_path(states, job);
    match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(HostError::io("reading restore recovery ownership", error)),
        Ok(_) => {
            let journal: Journal = serde_json::from_slice(&read_bounded(
                &path,
                crate::manifest::MANIFEST_MAX_EXPANDED_BYTES,
            )?)
            .map_err(|_| {
                HostError::Unsupported("the restore recovery journal is unreadable".to_owned())
            })?;
            Ok(matches!(
                journal.phase,
                JournalPhase::Applying | JournalPhase::RollingBack
            ))
        }
    }
}

fn steps(plan: &StoredPlan) -> Vec<Step> {
    let current: BTreeMap<&str, &ManifestEntry> = plan
        .current
        .iter()
        .map(|entry| (entry.p.as_str(), entry))
        .collect();
    let target: BTreeMap<&str, &ManifestEntry> = plan
        .target
        .iter()
        .map(|entry| (entry.p.as_str(), entry))
        .collect();
    let mut removals: Vec<Step> = current
        .iter()
        .filter(|(path, old)| target.get(**path).is_none_or(|new| old.t != new.t))
        .map(|(path, old)| Step {
            path: (*path).to_owned(),
            before: Some((*old).clone()),
            after: None,
        })
        .collect();
    removals.sort_by_key(|step| std::cmp::Reverse(step.path.split('/').count()));
    let mut puts: Vec<Step> = target
        .iter()
        .filter(|(path, new)| {
            current
                .get(**path)
                .is_none_or(|old| semantic(old) != semantic(new))
        })
        .map(|(path, new)| Step {
            path: (*path).to_owned(),
            before: current
                .get(*path)
                .filter(|old| old.t == new.t)
                .map(|old| (*old).clone()),
            after: Some((*new).clone()),
        })
        .collect();
    puts.sort_by_key(|step| step.path.split('/').count());
    removals.extend(puts);
    removals
}

fn at_path(files: &Files, directory: &RelPath, path: &str) -> Result<Option<ManifestEntry>> {
    let relative = files.parse(path)?;
    let full = crate::file_states::join(directory, &relative, files)?;
    let located = match files.root().locate(&full, Locate::ENTRY) {
        Ok(located) => located,
        Err(HostError::NotFound(_)) => return Ok(None),
        Err(error) => return Err(error),
    };
    let Some(meta) = located.meta else {
        return Ok(None);
    };
    files.check_visible(&full, &located, meta.is_dir())?;
    let (hash, link) = if meta.is_file() {
        let file = located
            .parent
            .open_read(located.name()?)
            .map_err(|error| HostError::io("checking a restore effect", error))?;
        (
            Some(
                crate::blobs::hash_file(&file)
                    .map_err(|error| HostError::io("hashing a restore effect", error))?,
            ),
            None,
        )
    } else if meta.is_symlink() {
        (
            None,
            Some(
                located
                    .parent
                    .read_link(located.name()?)
                    .map_err(|error| HostError::io("checking restored link text", error))?
                    .into_string()
                    .map_err(|_| {
                        HostError::Unsupported("restored link text is not UTF-8".to_owned())
                    })?,
            ),
        )
    } else {
        (None, None)
    };
    Ok(Some(ManifestEntry {
        p: path.to_owned(),
        t: meta.kind.into(),
        s: if meta.is_file() { meta.size as i64 } else { 0 },
        m: meta.mtime_ns,
        x: meta.mode,
        h: hash,
        l: link,
    }))
}

fn same(left: Option<&ManifestEntry>, right: Option<&ManifestEntry>) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(left), Some(right)) => semantic(left) == semantic(right),
        _ => false,
    }
}

fn apply_step(
    files: &Files,
    states: &FileStates,
    directory: &RelPath,
    step: &Step,
    root: &crate::state_store::StateRoot,
    job: Id,
    position: usize,
) -> Result<()> {
    let current = at_path(files, directory, &step.path)?;
    if same(current.as_ref(), step.after.as_ref()) {
        return Ok(());
    }
    if !same(current.as_ref(), step.before.as_ref()) {
        return Err(HostError::Changed(
            "a restore effect encountered a later writer; recovery holds the directory".to_owned(),
        ));
    }
    let full = crate::file_states::join(directory, &files.parse(&step.path)?, files)?;
    let located = files.root().locate(&full, Locate::ENTRY)?;
    let name = located.name()?;
    match &step.after {
        None => {
            if located.meta.is_some_and(|meta| meta.is_dir()) {
                located.parent.rmdir(name)
            } else {
                located.parent.unlink(name)
            }
            .map_err(|error| HostError::io("removing an included restore path", error))?;
        }
        Some(entry) if entry.t == EntryKind::Dir => {
            if located.meta.is_none() {
                located
                    .parent
                    .mkdir(name, NEW_DIRECTORY_BITS)
                    .map_err(|error| HostError::io("making a restored directory", error))?;
            }
            let existing = located
                .parent
                .lstat(name)
                .map_err(|error| HostError::io("checking restored directory permissions", error))?;
            located
                .parent
                .set_mode(
                    name,
                    (existing.mode & !EXECUTABLE_BITS) | (entry.x & EXECUTABLE_BITS),
                )
                .map_err(|error| HostError::io("restoring directory executable bits", error))?;
        }
        Some(entry) => {
            let temporary = std::ffi::OsString::from(format!(
                ".orch-tmp-restore-{job}-{position}-{}",
                orch_types::new_id()
            ));
            let mut cleanup = Temporary {
                directory: located.parent.try_clone().map_err(|error| {
                    HostError::io("holding the restore's temporary directory", error)
                })?,
                name: temporary.clone(),
                owned: false,
            };
            match entry.t {
                EntryKind::File => {
                    let verified = states.store().read_entry(root, entry)?;
                    let mut source = std::fs::File::open(verified.path())
                        .map_err(|error| HostError::io("opening verified restore bytes", error))?;
                    let mut target = located
                        .parent
                        .create_new(&temporary, NEW_FILE_BITS)
                        .map_err(|error| HostError::io("staging restored bytes", error))?;
                    cleanup.owned = true;
                    crate::snapshot::copy_counted(&mut source, &mut target)?;
                    let base = located
                        .meta
                        .map_or_else(
                            || platform::file_meta(&target).map(|meta| meta.mode),
                            |meta| Ok(meta.mode),
                        )
                        .map_err(|error| {
                            HostError::io("checking restored file permissions", error)
                        })?;
                    platform::set_file_mode(
                        &target,
                        (base & !EXECUTABLE_BITS) | (entry.x & EXECUTABLE_BITS),
                    )
                    .map_err(|error| HostError::io("restoring file executable bits", error))?;
                    target
                        .sync_all()
                        .map_err(|error| HostError::io("syncing restored bytes", error))?;
                }
                EntryKind::Link => {
                    // Verification precedes creating the raw link. No read follows its target.
                    states.store().read_entry(root, entry)?;
                    let target = entry.l.as_deref().ok_or_else(|| {
                        HostError::Unsupported("recorded link text is missing".to_owned())
                    })?;
                    located
                        .parent
                        .symlink(std::ffi::OsStr::new(target), &temporary)
                        .map_err(|error| HostError::io("staging restored link text", error))?;
                    cleanup.owned = true;
                }
                _ => {
                    return Err(HostError::Unsupported(
                        "unsupported restore entry".to_owned(),
                    ));
                }
            }
            located
                .parent
                .rename_to(&temporary, &located.parent, name, located.meta.is_some())
                .map_err(|error| HostError::io("publishing restored bytes", error))?;
            cleanup.owned = false;
        }
    }
    located
        .parent
        .sync()
        .map_err(|error| HostError::io("syncing a restore effect", error))
}

/// Executes or resumes one journaled restore; changed plans write no workspace file.
pub fn apply(
    files: &Files,
    states: &FileStates,
    request: &orch_link_contract::source::FsRestore,
    generation: i64,
    now: Time,
) -> Result<orch_link_contract::source::FsRestoreResult> {
    let _change = states.change_gate();
    apply_with_checkpoints(files, states, request, generation, now, &mut |_, _| Ok(()))
}

fn apply_with_checkpoints(
    files: &Files,
    states: &FileStates,
    request: &orch_link_contract::source::FsRestore,
    generation: i64,
    now: Time,
    checkpoint: &mut dyn FnMut(&str, usize) -> Result<()>,
) -> Result<orch_link_contract::source::FsRestoreResult> {
    files.gates().require_remote_write()?;
    let plan = read_plan(states, request.plan_blob)?;
    if plan.snapshot_id != request.snapshot_id
        || generation != request.generation
        || generation != plan.generation
    {
        return Err(HostError::Changed(
            "the restore identity or generation no longer matches the plan".to_owned(),
        ));
    }
    let path = journal_path(states, request.job_id);
    // A journal that is found was made by an earlier call, which a restart or a failure ended.
    let resumed = path.exists();
    let mut journal = if resumed {
        let bytes = read_bounded(&path, crate::manifest::MANIFEST_MAX_EXPANDED_BYTES)?;
        let mut journal: Journal = serde_json::from_slice(&bytes)
            .map_err(|_| HostError::Unsupported("the restore journal needs recovery".to_owned()))?;
        journal.steps = steps(&plan);
        if journal.next > journal.steps.len() || journal.rollback_next > journal.steps.len() {
            return Err(HostError::Unsupported(
                "the restore journal needs recovery".to_owned(),
            ));
        }
        if journal.job_id != request.job_id
            || journal.plan_blob != request.plan_blob
            || journal.snapshot_id != request.snapshot_id
            || journal.undo_snapshot_id != request.undo_snapshot_id
        {
            return Err(HostError::Changed(
                "the restore job was reused with another plan".to_owned(),
            ));
        }
        journal
    } else {
        if request.recovery_only == Some(true) {
            return Err(HostError::NotFound(
                "the original restore journal is unavailable".to_owned(),
            ));
        }
        // The undo is captured from the very reading that was held against the plan.
        let mut observed = recheck_seen(files, states, &plan, generation, now)?;
        let as_planned =
            |seen: &[ManifestEntry]| Ok(namespace_fingerprint(seen)? == plan.namespace_fingerprint);
        let mut undo = states.capture_scanned(
            files,
            &observed.indexed,
            observed
                .rules
                .take()
                .map(|rules| (rules, &as_planned as crate::file_states::AsRead<'_>)),
            &orch_link_contract::source::FsRecord {
                access: orch_link_contract::commands::FsAccess::roots(),
                environment_id: request.environment_id,
                snapshot_id: request.undo_snapshot_id,
                directory: plan.directory.clone(),
                wait_for_indexing: true,
                kind: orch_link_contract::source::RecordKind::Restore,
                record_days: plan.record_policy.record_days,
                max_bytes: plan.record_policy.max_bytes,
            },
            generation,
            now,
        )?;
        // Keep the same explicit coverage with the undo root, including paths absent now.
        undo.selected_paths = plan.touched_paths.clone();
        states.store().keep_root_metadata(&undo)?;
        let undo_entries = states.store().load(undo.snapshot_id, now)?.1.entries;
        if namespace_fingerprint(&undo_entries)? != plan.namespace_fingerprint {
            return Err(HostError::Changed(
                "the current files changed while complete undo was recorded".to_owned(),
            ));
        }
        recheck(files, states, &plan, generation, now)?;
        let journal = Journal {
            job_id: request.job_id,
            plan_blob: request.plan_blob,
            snapshot_id: request.snapshot_id,
            undo_snapshot_id: request.undo_snapshot_id,
            generation,
            directory: plan.directory.clone(),
            phase: JournalPhase::Prepared,
            next: 0,
            rollback_next: 0,
            steps: steps(&plan),
            result: None,
        };
        keep_journal(states, &journal)?;
        checkpoint("prepared", 0)?;
        journal
    };
    if let Some(result) = journal.result {
        return Ok(result);
    }
    let directory = files.parse(&journal.directory)?;
    let (target, target_entries) = states
        .store()
        .load_for_recovery(plan.target_root.unwrap_or(journal.snapshot_id))?;
    let undo = states
        .store()
        .load_for_recovery(journal.undo_snapshot_id)?
        .0;
    if target.manifest_blob != plan.target_manifest || target_entries.entries != plan.target {
        return Err(HostError::Changed(
            "the held recorded target changed during recovery".to_owned(),
        ));
    }
    let until = Time::new(
        now.get()
            .checked_add_signed(chrono::Duration::seconds(i64::from(
                orch_link_contract::commands::CommandKind::FsRestore.deadline_secs(),
            )))
            .ok_or_else(|| {
                HostError::Unsupported("the restore operation deadline is invalid".to_owned())
            })?,
    );
    let _target_pin = states
        .store()
        .pin(target.snapshot_id, request.job_id, until)?;
    let _undo_pin = states
        .store()
        .pin(undo.snapshot_id, request.job_id, until)?;
    if journal.phase == JournalPhase::Prepared {
        // This journal already held both roots while they were unexpired. A restart may cross
        // their retention deadline, but must still finish or return this same operation safely.
        // A journal this very call made was held against the directory a moment ago, after its
        // undo was captured; one that an earlier call left is held against it here. Each step
        // refuses a path that is neither as the plan read it nor as the step puts it.
        if resumed {
            recheck_namespace(files, &plan, generation)?;
        }
        // Verify, before the first workspace effect, every byte this job can write: what each step
        // puts (from the target) and what taking that step back would put (from the undo), not
        // halfway through applying a state whose objects became unreadable since preflight. A file
        // that is as it was recorded is in no step and is not written, so its object is not read.
        let raw = |entry: &&ManifestEntry| matches!(entry.t, EntryKind::File | EntryKind::Link);
        for step in &journal.steps {
            if let Some(after) = step.after.as_ref().filter(raw) {
                states.store().read_entry(&target, after)?;
            }
            if let Some(before) = step.before.as_ref().filter(raw) {
                states.store().read_entry(&undo, before)?;
            }
        }
        journal.phase = JournalPhase::Applying;
        keep_journal(states, &journal)?;
        checkpoint("applying", 0)?;
    }
    let reporting = crate::snapshot::current_progress();
    let mut last_report = std::time::Instant::now();
    let mut files_done = journal
        .steps
        .iter()
        .take(journal.next)
        .filter(|step| {
            step.after
                .as_ref()
                .is_some_and(|entry| entry.t == EntryKind::File)
        })
        .count() as i64;
    let files_total = journal
        .steps
        .iter()
        .filter(|step| {
            step.after
                .as_ref()
                .is_some_and(|entry| entry.t == EntryKind::File)
        })
        .count() as i64;
    let bytes_total = journal
        .steps
        .iter()
        .filter_map(|step| step.after.as_ref())
        .filter(|entry| entry.t == EntryKind::File)
        .fold(0i64, |bytes, entry| bytes.saturating_add(entry.s));
    let phase = request
        .work
        .as_ref()
        .map_or("apply", |work| work.phase.as_str());
    let mut report = |done: i64, force: bool| {
        if (force || last_report.elapsed() >= crate::snapshot::PROGRESS_INTERVAL)
            && let Some(progress) = &reporting
        {
            progress.report(&orch_api_contract::workspace::JobProgress {
                phase: phase.to_owned(),
                phases: vec![orch_api_contract::workspace::JobPhase {
                    name: phase.to_owned(),
                    weight: 100,
                    state: orch_api_contract::workspace::PhaseState::Running,
                }],
                percent: if files_total > 0 {
                    ((done as i128 * 100 / files_total as i128).clamp(0, 100)) as u32
                } else {
                    0
                },
                files_done: done,
                files_total: Some(files_total),
                bytes_done: 0,
                bytes_total: Some(bytes_total),
                rate_bps: None,
                eta_seconds: None,
                message: None,
                activity: None,
            });
            last_report = std::time::Instant::now();
        }
    };
    report(files_done, true);
    if journal.phase == JournalPhase::Applying {
        let mut place_kept = std::time::Instant::now();
        while journal.next < journal.steps.len() {
            let step = &journal.steps[journal.next];
            checkpoint("before_effect", journal.next)?;
            if let Err(error) = apply_step(
                files,
                states,
                &directory,
                step,
                &target,
                request.job_id,
                journal.next,
            ) {
                journal.phase = JournalPhase::RollingBack;
                journal.rollback_next = (journal.next + 1).min(journal.steps.len());
                keep_journal(states, &journal)?;
                if matches!(error, HostError::Changed(_)) {
                    return Err(error);
                }
                break;
            }
            if step
                .after
                .as_ref()
                .is_some_and(|entry| entry.t == EntryKind::File)
            {
                files_done = files_done.saturating_add(1);
            }
            report(files_done, false);
            checkpoint("after_effect", journal.next)?;
            journal.next += 1;
            // The place is kept a few times a second and at the last step, not after each of thousands of
            // files: a step taken and not yet kept is found done when the job is taken up again (a path that
            // is already as its step puts it is left as it is).
            if journal.next == journal.steps.len() || place_kept.elapsed() >= KEEP_PLACE_EVERY {
                keep_journal(states, &journal)?;
                place_kept = std::time::Instant::now();
            }
            checkpoint("after_advance", journal.next)?;
        }
    }
    report(files_done, true);
    if journal.phase == JournalPhase::RollingBack {
        while journal.rollback_next > 0 {
            let position = journal.rollback_next - 1;
            let original = &journal.steps[position];
            let inverse = Step {
                path: original.path.clone(),
                before: original.after.clone(),
                after: original.before.clone(),
            };
            apply_step(
                files,
                states,
                &directory,
                &inverse,
                &undo,
                request.job_id,
                position,
            )?;
            checkpoint("after_rollback_effect", position)?;
            journal.rollback_next = position;
            keep_journal(states, &journal)?;
        }
        journal.phase = JournalPhase::RolledBack;
    } else {
        let target_bytes = plan
            .target
            .iter()
            .map(|entry| entry.s + entry.l.as_ref().map_or(0, |link| link.len() as i64))
            .sum::<i64>();
        let verify = RecordPolicy {
            max_bytes: plan.record_policy.max_bytes.max(target_bytes),
            ..plan.record_policy
        };
        let verified = observe_plan(files, &plan, verify).and_then(|applied| {
            if namespace_fingerprint(&plan.target)? == applied.fingerprint {
                Ok(())
            } else {
                Err(HostError::Changed(
                    "the restored namespace changed before verification".to_owned(),
                ))
            }
        });
        if verified.is_err() {
            journal.phase = JournalPhase::RollingBack;
            journal.rollback_next = journal.next;
            keep_journal(states, &journal)?;
            return Err(HostError::Changed(
                "the restored namespace changed before verification; the same job must recover"
                    .to_owned(),
            ));
        }
        journal.phase = JournalPhase::Complete;
    }
    let files_written = journal
        .steps
        .iter()
        .filter(|step| {
            step.after
                .as_ref()
                .is_some_and(|entry| entry.t == EntryKind::File)
        })
        .count() as i64;
    let result = orch_link_contract::source::FsRestoreResult {
        files: files_written,
        undo_snapshot_id: journal.undo_snapshot_id,
        undone: journal.phase == JournalPhase::RolledBack,
    };
    journal.result = Some(result);
    keep_journal(states, &journal)?;
    checkpoint("complete", journal.next)?;
    Ok(result)
}

/// A private identity check alongside the public content namespace fingerprint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathVersion {
    /// The device on which the path was observed.
    pub device: u64,
    /// Its filesystem identity, where the platform has one.
    pub inode: crate::platform::FileNumber,
    /// The last metadata/content change time, where the platform has one.
    pub changed_at: i64,
}

impl PathVersion {
    fn of(meta: &platform::Meta) -> Self {
        Self {
            device: meta.dev,
            inode: meta.ino,
            changed_at: meta.ctime_ns,
        }
    }
}

/// The full private plan uploaded under one content hash and frozen by the control plane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredPlan {
    #[serde(default)]
    pub overwrite: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_root: Option<Id>,
    #[serde(default)]
    pub form: orch_api_contract::source::RestoreForm,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub touched_paths: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub touched_fingerprint: Option<Hash>,
    #[serde(default)]
    pub blockers: Vec<String>,
    /// The recorded target, never a selection of newer live files.
    pub snapshot_id: Id,
    /// Its original immutable manifest commitment.
    pub target_manifest: Hash,
    /// The same workspace-relative directory.
    pub directory: String,
    /// The runtime generation confirmed by this plan.
    pub generation: i64,
    /// Every included current name, type, executable bit, content and link.
    pub namespace_fingerprint: Hash,
    /// The ignore coverage observed while planning.
    pub ignore_fingerprint: Hash,
    /// The current directory's identity, preventing an alias or recreated root.
    pub directory_version: PathVersion,
    /// Actual identities distinguish recreation even when bytes are identical.
    pub versions: BTreeMap<String, PathVersion>,
    /// All current entries in the common snapshot encoding.
    pub current: Vec<ManifestEntry>,
    /// All target entries in the common snapshot encoding.
    pub target: Vec<ManifestEntry>,
    /// The exact path effects presented to the person.
    pub paths: Vec<RestorePath>,
    /// Recording settings frozen by the trusted preparation command.
    pub record_policy: RecordPolicy,
}

struct Observed {
    entries: Vec<ManifestEntry>,
    indexed: Vec<(RelPath, IndexEntry)>,
    versions: BTreeMap<String, PathVersion>,
    directory_version: PathVersion,
    fingerprint: Hash,
    ignore_fingerprint: Hash,
    /// The rules of the walk that found the entries, for the capture of a complete undo; a touched-files scan has none.
    rules: Option<GitRules>,
}

fn semantic(entry: &ManifestEntry) -> serde_json::Value {
    serde_json::json!({ "p": entry.p, "t": entry.t, "s": entry.s, "x": entry.x & EXECUTABLE_BITS, "h": entry.h, "l": entry.l })
}

/// Canonical complete namespace digest, independent of index stat-cache refreshes and scan time.
pub fn namespace_fingerprint(entries: &[ManifestEntry]) -> Result<Hash> {
    let mut entries: Vec<serde_json::Value> = entries.iter().map(semantic).collect();
    entries.sort_by(|left, right| left["p"].as_str().cmp(&right["p"].as_str()));
    let bytes =
        serde_json::to_vec(&entries).map_err(|error| HostError::Internal(error.to_string()))?;
    Ok(Hash::of(&bytes))
}

fn scan(files: &Files, directory: &RelPath, policy: RecordPolicy) -> Result<Observed> {
    let located = files.root().locate(directory, Locate::ENTRY)?;
    let meta = located
        .meta
        .ok_or_else(|| HostError::NotFound("the recorded directory is absent".to_owned()))?;
    if !meta.is_dir() || located.real != *directory {
        return Err(HostError::Changed(
            "the recorded directory became another place".to_owned(),
        ));
    }
    files.check_visible(directory, &located, true)?;
    // One walk, which does not enter what the rules leave out and reads each included file through
    // the directory the walk holds it in: a plan costs what the files a recording includes cost, not
    // what the whole tree holds, and no path is found again from the root.
    let mut rules = GitRules::begin(files, directory)?;
    let left_out = !directory.is_root() && rules.ignored(directory, true);
    let mut indexed = Vec::new();
    let mut entries = Vec::new();
    let mut versions = BTreeMap::new();
    let mut bytes = 0i64;
    let mut failure: Option<HostError> = None;
    let outcome = walk(files.root(), files.ignore(), directory, &mut |entry| {
        if left_out || rules.ignored_below_kept(&entry.path, entry.meta.is_dir()) {
            return Flow::SkipDir;
        }
        match observe(files, directory, &mut rules, entry, policy, &mut bytes) {
            Ok(Some(observed)) => {
                indexed.push((
                    entry.path.clone(),
                    IndexEntry {
                        kind: entry.meta.kind,
                        size: if entry.meta.is_file() {
                            entry.meta.size
                        } else {
                            0
                        },
                        mtime_ns: entry.meta.mtime_ns,
                        mode: entry.meta.mode,
                        link_target: entry.link_target.clone(),
                    },
                ));
                versions.insert(observed.p.clone(), PathVersion::of(&entry.meta));
                entries.push(observed);
                Flow::Continue
            }
            Ok(None) => Flow::Continue,
            Err(error) => {
                failure = Some(error);
                Flow::Stop
            }
        }
    })?;
    if let Some(error) = failure {
        return Err(error);
    }
    if !outcome.unreadable.is_empty() || outcome.stopped {
        return Err(HostError::Unsupported(
            "the current directory cannot supply complete undo coverage".to_owned(),
        ));
    }
    let mut ancestor = Some(directory.clone());
    while let Some(path) = ancestor {
        indexed.push((
            path.clone(),
            IndexEntry {
                kind: platform::Kind::Dir,
                size: 0,
                mtime_ns: 0,
                mode: 0,
                link_target: None,
            },
        ));
        ancestor = path.parent();
    }
    let rules = rules.seal(files)?;
    entries.sort_by(|left, right| left.p.cmp(&right.p));
    entries.dedup_by(|left, right| left.p == right.p);
    Ok(Observed {
        fingerprint: namespace_fingerprint(&entries)?,
        entries,
        indexed,
        versions,
        directory_version: PathVersion::of(&meta),
        ignore_fingerprint: rules.fingerprint,
        rules: Some(rules),
    })
}

/// One included entry of the directory as a plan compares it. A file is read and hashed where the walk
/// found it; a directory gives its ignore files to the rules before the walk enters it.
fn observe(
    files: &Files,
    directory: &RelPath,
    rules: &mut GitRules,
    entry: &crate::walk::Entry<'_>,
    policy: RecordPolicy,
    bytes: &mut i64,
) -> Result<Option<ManifestEntry>> {
    let Some(relative) = entry
        .path
        .strip_prefix(directory)
        .filter(|path| !path.is_root())
    else {
        return Ok(None);
    };
    let meta = entry.meta;
    let within = |bytes: &mut i64, more: i64| -> Result<()> {
        *bytes = bytes
            .checked_add(more)
            .ok_or_else(|| HostError::Unsupported("undo byte count overflowed".to_owned()))?;
        if *bytes > policy.max_bytes {
            return Err(HostError::TooLarge {
                what: "complete undo".to_owned(),
                size: *bytes,
                limit: policy.max_bytes,
            });
        }
        Ok(())
    };
    let (hash, link, size) = match meta.kind {
        platform::Kind::File => {
            let size = i64::try_from(meta.size)
                .map_err(|_| HostError::Unsupported("complete undo is too large".to_owned()))?;
            within(bytes, size)?;
            let file = entry
                .parent
                .open_read(entry.name)
                .map_err(|error| HostError::io("opening current restore bytes", error))?;
            let before = platform::file_meta(&file)
                .map_err(|error| HostError::io("checking current restore bytes", error))?;
            let hash = crate::blobs::hash_file(&file)
                .map_err(|error| HostError::io("hashing current restore bytes", error))?;
            let after = platform::file_meta(&file)
                .map_err(|error| HostError::io("rechecking current restore bytes", error))?;
            if before.identity() != after.identity()
                || before.mode != after.mode
                || before.identity() != meta.identity()
            {
                return Err(HostError::Changed(
                    "current restore bytes changed during the scan".to_owned(),
                ));
            }
            (Some(hash), None, size)
        }
        platform::Kind::Symlink => {
            let link = entry
                .parent
                .read_link(entry.name)
                .map_err(|error| HostError::io("reading current restore link text", error))?
                .into_string()
                .map_err(|_| HostError::Unsupported("current link text is not UTF-8".to_owned()))?;
            within(bytes, link.len() as i64)?;
            (None, Some(link), 0)
        }
        platform::Kind::Dir => {
            // Opened as the walk opens it a moment later: by its name in the directory that holds it.
            let dir = entry
                .parent
                .open_child(entry.name)
                .map_err(|error| HostError::io(format!("opening {}", entry.path), error))?;
            rules.add_directory_in(files, &entry.path, &dir)?;
            (None, None, 0)
        }
        platform::Kind::Other => {
            return Err(HostError::Unsupported(
                "a special file prevents complete undo".to_owned(),
            ));
        }
    };
    Ok(Some(ManifestEntry {
        p: relative.to_string(),
        t: meta.kind.into(),
        s: size,
        m: meta.mtime_ns,
        x: meta.mode,
        h: hash,
        l: link,
    }))
}

fn effects(current: &[ManifestEntry], target: &[ManifestEntry]) -> Result<Vec<RestorePath>> {
    let current: BTreeMap<&str, &ManifestEntry> = current
        .iter()
        .map(|entry| (entry.p.as_str(), entry))
        .collect();
    let target: BTreeMap<&str, &ManifestEntry> = target
        .iter()
        .map(|entry| (entry.p.as_str(), entry))
        .collect();
    let paths: std::collections::BTreeSet<&str> =
        current.keys().chain(target.keys()).copied().collect();
    let mut changes = Vec::new();
    for path in paths {
        let action = match (current.get(path), target.get(path)) {
            (None, Some(_)) => RestoreAction::Add,
            (Some(_), None) => RestoreAction::Remove,
            (Some(left), Some(right)) if semantic(left) != semantic(right) => RestoreAction::Change,
            _ => continue,
        };
        let expected = match current.get(path) {
            None => RestoreExpected::Absent(ExpectedAbsent::None),
            Some(entry) if entry.t == EntryKind::File => {
                RestoreExpected::Hash(entry.h.ok_or_else(|| {
                    HostError::Unsupported("current file hash is missing".to_owned())
                })?)
            }
            Some(entry) => RestoreExpected::Hash(Hash::of(
                &serde_json::to_vec(&semantic(entry))
                    .map_err(|error| HostError::Internal(error.to_string()))?,
            )),
        };
        changes.push(RestorePath {
            path: path.to_owned(),
            action,
            expected,
            later_change: None,
            later_writers: Vec::new(),
        });
    }
    Ok(changes)
}

/// Makes the complete plan without altering the workspace or any project's Git state.
pub fn plan(
    files: &Files,
    states: &FileStates,
    request: &FsRestorePlan,
    generation: i64,
    now: Time,
) -> Result<(StoredPlan, FsRestorePlanResult)> {
    files.gates().require_remote_write()?;
    let directory = files.parse(&request.directory)?;
    if let Some(touched) = &request.touched {
        return touched_plan(files, states, request, touched, generation, now);
    }
    let read = states.read_recorded(
        files,
        &crate::index::Index::new(orch_link_contract::commands::IndexMode::Live, 0),
        &orch_link_contract::source::FsRecordRead {
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: request.environment_id,
            snapshot_id: request.snapshot_id,
            path: None,
            export: false,
        },
        orch_types::new_id(),
        now,
    )?;
    if read.root.directory != request.directory {
        return Err(HostError::Changed(
            "a recorded state is restored only into its own directory".to_owned(),
        ));
    }
    let configured = match (request.record_days, request.max_bytes) {
        (Some(record_days), Some(max_bytes)) => Some(RecordPolicy {
            record_days,
            max_bytes,
        }),
        (None, None) => states.store().policy(&directory)?,
        _ => {
            return Err(HostError::Unsupported(
                "a restore needs both frozen recording limits".to_owned(),
            ));
        }
    };
    let selected = read.root.selected_paths.clone();
    let policy = if selected.is_some() {
        RecordPolicy {
            record_days: configured
                .filter(|policy| policy.record_days > 0)
                .map_or(crate::file_states::DEFAULT_RECORD_DAYS, |policy| {
                    policy.record_days
                }),
            max_bytes: i64::MAX,
        }
    } else {
        configured
            .filter(|policy| policy.record_days > 0 && policy.max_bytes > 0)
            .ok_or_else(|| {
                HostError::Unsupported(
                    "complete undo recording is disabled or not configured".into(),
                )
            })?
    };
    let current = match &selected {
        Some(paths) => scan_selected(files, &directory, paths)?,
        None => scan(files, &directory, policy)?,
    };
    let form = match &selected {
        Some(paths) => orch_api_contract::source::RestoreForm::TouchedFiles {
            count: paths.len() as u64,
            whole_unavailable: "touched_restore".into(),
        },
        None => orch_api_contract::source::RestoreForm::WholeDirectory,
    };
    let paths = effects(&current.entries, &read.entries)?;
    // Validate, before the plan is presented, every object the restore would write: the files it adds
    // or changes. A recorded file that is as it was recorded is not touched, so its object is not read.
    let written: std::collections::BTreeSet<&str> = paths
        .iter()
        .filter(|path| matches!(path.action, RestoreAction::Add | RestoreAction::Change))
        .map(|path| path.path.as_str())
        .collect();
    for entry in read.entries.iter().filter(|entry| {
        matches!(entry.t, EntryKind::File | EntryKind::Link) && written.contains(entry.p.as_str())
    }) {
        states.store().read_entry(&read.root, entry)?;
    }
    let plan = StoredPlan {
        overwrite: Vec::new(),
        target_root: None,
        form: form.clone(),
        touched_paths: selected,
        touched_fingerprint: None,
        blockers: Vec::new(),
        snapshot_id: request.snapshot_id,
        target_manifest: read.root.manifest_blob,
        directory: request.directory.clone(),
        generation,
        namespace_fingerprint: current.fingerprint,
        ignore_fingerprint: current.ignore_fingerprint,
        directory_version: current.directory_version,
        versions: current.versions,
        current: current.entries,
        target: read.entries,
        paths: paths.clone(),
        record_policy: policy,
    };
    let bytes =
        serde_json::to_vec(&plan).map_err(|error| HostError::Internal(error.to_string()))?;
    let hash = Hash::of(&bytes);
    atomic_write(
        &states.store().root().join("plans").join(hash.to_string()),
        &bytes,
    )?;
    Ok((
        plan,
        FsRestorePlanResult {
            form,
            blockers: Vec::new(),
            plan_blob: hash,
            paths,
            writers_active: false,
            undo_available: true,
        },
    ))
}

/// Reads the exact content-addressed plan; a changed blob never becomes a different restore.
pub fn read_plan(states: &FileStates, hash: Hash) -> Result<StoredPlan> {
    let bytes = read_bounded(
        &states.store().root().join("plans").join(hash.to_string()),
        crate::manifest::MANIFEST_MAX_EXPANDED_BYTES,
    )?;
    if Hash::of(&bytes) != hash {
        return Err(HostError::Changed(
            "the stored restore plan changed".to_owned(),
        ));
    }
    let plan: StoredPlan = serde_json::from_slice(&bytes)
        .map_err(|_| HostError::Unsupported("the stored restore plan is invalid".to_owned()))?;
    let mut actual = plan.paths.clone();
    for path in &mut actual {
        path.later_change = None;
        path.later_writers.clear();
    }
    let outside = plan.touched_paths.as_ref().is_some_and(|paths| {
        plan.current.iter().chain(&plan.target).any(|entry| {
            !paths.contains(&entry.p)
                && !(entry.t == EntryKind::Dir
                    && paths
                        .iter()
                        .any(|path| path.starts_with(&format!("{}/", entry.p))))
        }) || plan.overwrite.iter().any(|path| !paths.contains(path))
    });
    if outside
        || namespace_fingerprint(&plan.current)? != plan.namespace_fingerprint
        || effects(&plan.current, &plan.target)? != actual
    {
        return Err(HostError::Changed(
            "the stored restore plan's namespace or effects do not match".into(),
        ));
    }
    Ok(plan)
}

/// Stores the exact trusted control-plane plan after the download hash has been checked.
pub fn keep_plan(states: &FileStates, hash: Hash, bytes: &[u8]) -> Result<()> {
    if Hash::of(bytes) != hash {
        return Err(HostError::Changed(
            "the downloaded restore plan changed".to_owned(),
        ));
    }
    let _: StoredPlan = serde_json::from_slice(bytes)
        .map_err(|_| HostError::Unsupported("the downloaded restore plan is invalid".to_owned()))?;
    atomic_write(
        &states.store().root().join("plans").join(hash.to_string()),
        bytes,
    )?;
    read_plan(states, hash).map(|_| ())
}

/// Refuses all workspace effects if any expected name, version, generation or ignore rule changed.
pub fn recheck(
    files: &Files,
    states: &FileStates,
    plan: &StoredPlan,
    generation: i64,
    now: Time,
) -> Result<()> {
    recheck_seen(files, states, plan, generation, now).map(|_| ())
}

/// As [`recheck`], handing back the directory as it was seen to match the plan.
fn recheck_seen(
    files: &Files,
    states: &FileStates,
    plan: &StoredPlan,
    generation: i64,
    now: Time,
) -> Result<Observed> {
    files.gates().require_remote_write()?;
    if !plan.blockers.is_empty() {
        return Err(HostError::Unsupported(
            "the touched pre-images are incomplete".into(),
        ));
    }
    if plan.touched_fingerprint.is_some()
        && plan
            .paths
            .iter()
            .any(|path| path.later_change != Some(false) && !plan.overwrite.contains(&path.path))
    {
        return Err(HostError::Changed(
            "a touched file changed since the agent wrote it; choose overwrite explicitly".into(),
        ));
    }
    let target = states
        .store()
        .load(plan.target_root.unwrap_or(plan.snapshot_id), now)?;
    if target.0.manifest_blob != plan.target_manifest || target.1.entries != plan.target {
        return Err(HostError::Changed(
            "the recorded target changed after this plan".to_owned(),
        ));
    }
    namespace_as_planned(files, plan, generation)
}

fn observe_plan(files: &Files, plan: &StoredPlan, policy: RecordPolicy) -> Result<Observed> {
    let directory = files.parse(&plan.directory)?;
    match &plan.touched_paths {
        Some(paths) => scan_selected(files, &directory, paths),
        None => scan(files, &directory, policy),
    }
}

fn recheck_namespace(files: &Files, plan: &StoredPlan, generation: i64) -> Result<()> {
    namespace_as_planned(files, plan, generation).map(|_| ())
}

/// Reads the directory again and refuses it where it is not what the plan was made from.
fn namespace_as_planned(files: &Files, plan: &StoredPlan, generation: i64) -> Result<Observed> {
    files.gates().require_remote_write()?;
    if generation != plan.generation {
        return Err(HostError::Changed(
            "the environment generation changed after this plan".to_owned(),
        ));
    }
    let observed = observe_plan(files, plan, plan.record_policy)?;
    let same_place = |left: &PathVersion, right: &PathVersion| {
        left.device == right.device && left.inode == right.inode
    };
    let selected = plan.touched_paths.is_some();
    let versions_match = if selected {
        observed.versions.len() == plan.versions.len()
            && plan.versions.iter().all(|(path, old)| {
                observed.versions.get(path).is_some_and(|new| {
                    if plan
                        .current
                        .iter()
                        .any(|entry| entry.p == *path && entry.t == EntryKind::Dir)
                    {
                        same_place(old, new)
                    } else {
                        old == new
                    }
                })
            })
    } else {
        observed.versions == plan.versions
    };
    if observed.fingerprint != plan.namespace_fingerprint
        || observed.ignore_fingerprint != plan.ignore_fingerprint
        || !versions_match
        || if selected {
            !same_place(&observed.directory_version, &plan.directory_version)
        } else {
            observed.directory_version != plan.directory_version
        }
    {
        return Err(HostError::Changed(
            "the included restore paths changed; make a new restore plan".to_owned(),
        ));
    }
    Ok(observed)
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;
    use crate::environment::{GateState, Gates, Limits};
    use crate::ignore::IgnoreRules;
    use crate::index::{HashCache, Index};
    use crate::paths::{PathStyle, Workspace};
    use crate::state_store::ObjectStore;
    use orch_link_contract::commands::IndexMode;
    use orch_link_contract::source::{FsRecord, RecordKind};
    use orch_types::new_id;
    use std::sync::Arc;

    fn at() -> Time {
        "2026-10-14T13:00:00.000Z".parse().unwrap()
    }

    fn fixture() -> (tempfile::TempDir, Files, FileStates, FsRestorePlan) {
        fixture_of(&[("code", "before")])
    }

    /// A recorded workspace of these files (a path with `/` makes its directories).
    fn fixture_of(made: &[(&str, &str)]) -> (tempfile::TempDir, Files, FileStates, FsRestorePlan) {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace");
        std::fs::create_dir(&workspace).unwrap();
        for (path, text) in made {
            let path = workspace.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let rules = Arc::new(IgnoreRules::new(&[], true));
        let files = Files::workspace(
            Workspace::open(&workspace, &[], PathStyle::Posix, true).unwrap(),
            rules,
            Arc::new(HashCache::new()),
            Limits::default(),
            Arc::new(GateState::new(Gates::OPEN)),
        );
        let states =
            FileStates::new(ObjectStore::open(&dir.path().join("kept"), &workspace).unwrap());
        let index = Index::new(
            IndexMode::Full,
            orch_link_contract::commands::WorkspaceLimits::default().index_entries,
        );
        index.scan(files.root(), files.ignore().unwrap()).unwrap();
        states.refresh(&files, &index, None, true).unwrap();
        let environment = new_id();
        let snapshot = new_id();
        states
            .record(
                &files,
                &FsRecord {
                    access: orch_link_contract::commands::FsAccess::roots(),
                    environment_id: environment,
                    snapshot_id: snapshot,
                    directory: String::new(),
                    wait_for_indexing: true,
                    kind: RecordKind::Turn,
                    record_days: crate::file_states::DEFAULT_RECORD_DAYS,
                    max_bytes: crate::file_states::DEFAULT_RECORD_MAX_BYTES,
                },
                1,
                at(),
            )
            .unwrap();
        (
            dir,
            files,
            states,
            FsRestorePlan {
                access: orch_link_contract::commands::FsAccess::roots(),
                touched: None,
                environment_id: environment,
                snapshot_id: snapshot,
                directory: String::new(),
                turn_id: None,
                record_days: None,
                max_bytes: None,
            },
        )
    }

    #[test]
    fn live_touched_restore_refuses_changed_since_then_keeps_only_selected_undo_even_when_recording_is_off()
     {
        use orch_api_contract::source::{
            FileChangeImage as Image, RestoreForm, TouchedRestore, TouchedRestorePath,
        };
        let (_dir, files, states, original) = fixture();
        let workspace = files.root().root_path();
        std::fs::write(workspace.join("code"), "changed since").unwrap();
        std::fs::write(workspace.join("new"), "added").unwrap();
        std::fs::write(workspace.join("unrelated"), "outside file tools").unwrap();
        let live = Index::new(IndexMode::Live, 1);
        states.refresh(&files, &live, None, true).unwrap();
        let snapshot = new_id();
        let unavailable = states
            .record(
                &files,
                &FsRecord {
                    access: orch_link_contract::commands::FsAccess::roots(),
                    environment_id: original.environment_id,
                    snapshot_id: snapshot,
                    directory: String::new(),
                    wait_for_indexing: true,
                    kind: RecordKind::Turn,
                    record_days: 7,
                    max_bytes: 1,
                },
                1,
                at(),
            )
            .unwrap();
        assert_eq!(
            unavailable.state,
            orch_link_contract::source::RecordState::Unavailable
        );
        assert_eq!(unavailable.reason.as_deref(), Some("recorded_over:1"));
        let text = |value: &str| Some(Image::Text { text: value.into() });
        let mut request = FsRestorePlan {
            snapshot_id: snapshot,
            record_days: Some(0),
            max_bytes: Some(1),
            touched: Some(TouchedRestore {
                thread_id: new_id(),
                turn_id: new_id(),
                whole_unavailable: "live_tree".into(),
                overwrite: Vec::new(),
                paths: vec![
                    TouchedRestorePath {
                        path: "code".into(),
                        before: text("zero"),
                        after: text("two"),
                    },
                    TouchedRestorePath {
                        path: "new".into(),
                        before: Some(Image::Absent),
                        after: text("added"),
                    },
                    TouchedRestorePath {
                        path: "gone".into(),
                        before: text("deleted contents"),
                        after: Some(Image::Absent),
                    },
                ],
            }),
            ..original
        };
        let (_, measured) = super::plan(&files, &states, &request, 1, at()).unwrap();
        assert!(matches!(
            measured.form,
            RestoreForm::TouchedFiles { count: 3, .. }
        ));
        assert!(measured.undo_available);
        assert_eq!(
            measured
                .paths
                .iter()
                .filter(|path| path.later_change == Some(true))
                .map(|path| path.path.as_str())
                .collect::<Vec<_>>(),
            vec!["code"]
        );
        let refused = confirmation(&request, &measured);
        assert!(matches!(
            super::apply(&files, &states, &refused, 1, at()),
            Err(HostError::Changed(_))
        ));
        assert!(!journal_path(&states, refused.job_id).exists());
        assert!(states.store().load(refused.undo_snapshot_id, at()).is_err());
        assert_eq!(
            std::fs::read(workspace.join("code")).unwrap(),
            b"changed since"
        );
        request
            .touched
            .as_mut()
            .unwrap()
            .overwrite
            .push("code".into());
        let (_, measured) = super::plan(&files, &states, &request, 1, at()).unwrap();
        std::fs::write(workspace.join("unrelated"), "a later unrelated write").unwrap();
        std::fs::write(workspace.join("also-unrelated"), "a new sibling").unwrap();
        let apply = confirmation(&request, &measured);
        let result = super::apply(&files, &states, &apply, 1, at()).unwrap();
        assert!(!result.undone);
        assert_eq!(std::fs::read(workspace.join("code")).unwrap(), b"zero");
        assert_eq!(
            std::fs::read(workspace.join("gone")).unwrap(),
            b"deleted contents"
        );
        assert!(!workspace.join("new").exists());
        let (undo_root, undo_entries) = states.store().load(result.undo_snapshot_id, at()).unwrap();
        assert_eq!(undo_root.selected_paths.as_ref().unwrap().len(), 3);
        assert!(
            undo_entries
                .entries
                .iter()
                .all(|entry| ["code", "new"].contains(&entry.p.as_str()))
        );
        assert_eq!(
            super::apply(&files, &states, &apply, 1, at()).unwrap(),
            result
        );
        let undo_request = FsRestorePlan {
            snapshot_id: result.undo_snapshot_id,
            touched: None,
            ..request
        };
        let (_, undo_plan) = super::plan(&files, &states, &undo_request, 1, at()).unwrap();
        let undone = super::apply(
            &files,
            &states,
            &confirmation(&undo_request, &undo_plan),
            1,
            at(),
        )
        .unwrap();
        assert!(!undone.undone);
        assert_eq!(
            std::fs::read(workspace.join("code")).unwrap(),
            b"changed since"
        );
        assert_eq!(std::fs::read(workspace.join("new")).unwrap(), b"added");
        assert!(!workspace.join("gone").exists());
        assert_eq!(
            std::fs::read(workspace.join("unrelated")).unwrap(),
            b"a later unrelated write"
        );
        assert_eq!(
            std::fs::read(workspace.join("also-unrelated")).unwrap(),
            b"a new sibling"
        );
    }

    #[test]
    fn touched_overwrite_never_accepts_a_write_after_the_plan_or_an_unknown_preimage() {
        use orch_api_contract::source::{
            FileChangeImage as Image, TouchedRestore, TouchedRestorePath,
        };
        let (_dir, files, states, mut request) = fixture();
        std::fs::write(files.root().root_path().join("code"), "final").unwrap();
        request.touched = Some(TouchedRestore {
            thread_id: new_id(),
            turn_id: new_id(),
            whole_unavailable: "off".into(),
            overwrite: vec!["code".into()],
            paths: vec![TouchedRestorePath {
                path: "code".into(),
                before: Some(Image::Text {
                    text: "before".into(),
                }),
                after: Some(Image::Text {
                    text: "final".into(),
                }),
            }],
        });
        let (_, plan) = super::plan(&files, &states, &request, 1, at()).unwrap();
        std::fs::write(files.root().root_path().join("code"), "after the plan").unwrap();
        assert!(matches!(
            super::apply(&files, &states, &confirmation(&request, &plan), 1, at()),
            Err(HostError::Changed(_))
        ));
        assert_eq!(
            std::fs::read(files.root().root_path().join("code")).unwrap(),
            b"after the plan"
        );
        for unavailable in [
            None,
            Some(Image::Blob {
                blob: Hash::of(b"unretained pre-image"),
                size: 20,
                executable: false,
            }),
        ] {
            request.touched.as_mut().unwrap().paths[0].before = unavailable;
            let (saved, plan) = super::plan(&files, &states, &request, 1, at()).unwrap();
            assert!(!plan.undo_available);
            assert_eq!(plan.blockers, vec!["preimage_unavailable:code"]);
            assert!(saved.target_root.is_none());
            let apply = confirmation(&request, &plan);
            assert!(super::apply(&files, &states, &apply, 1, at()).is_err());
            assert!(!journal_path(&states, apply.job_id).exists());
            assert!(!states.store().has_root(apply.undo_snapshot_id));
            assert_eq!(
                std::fs::read(files.root().root_path().join("code")).unwrap(),
                b"after the plan"
            );
        }
    }

    #[test]
    fn the_plan_names_replacements_and_later_additions_and_any_new_path_refuses_all_effects() {
        let (_dir, files, states, request) = fixture();
        std::fs::write(files.root().root_path().join("code"), "current").unwrap();
        std::fs::write(files.root().root_path().join("added"), "made later").unwrap();
        let (plan, result) = super::plan(&files, &states, &request, 1, at()).unwrap();
        assert!(result.undo_available);
        assert!(
            result
                .paths
                .iter()
                .any(|path| path.path == "code" && path.action == RestoreAction::Change)
        );
        assert!(
            result
                .paths
                .iter()
                .any(|path| path.path == "added" && path.action == RestoreAction::Remove)
        );
        assert!(
            result.paths.iter().all(|path| path.later_change.is_none()),
            "missing end observation never means unchanged"
        );
        recheck(&files, &states, &plan, 1, at()).unwrap();
        std::fs::write(files.root().root_path().join("unexpected"), "keep me").unwrap();
        assert!(matches!(
            recheck(&files, &states, &plan, 1, at()),
            Err(HostError::Changed(_))
        ));
        assert_eq!(
            std::fs::read(files.root().root_path().join("code")).unwrap(),
            b"current"
        );
        assert_eq!(
            std::fs::read(files.root().root_path().join("unexpected")).unwrap(),
            b"keep me"
        );
    }

    #[test]
    fn identical_bytes_recreated_paths_mode_changes_and_new_ignores_require_a_fresh_plan() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, files, states, request) = fixture();
        let (plan, _) = super::plan(&files, &states, &request, 1, at()).unwrap();
        std::fs::rename(
            files.root().root_path().join("code"),
            dir.path().join("previous"),
        )
        .unwrap();
        std::fs::write(files.root().root_path().join("code"), "before").unwrap();
        assert!(matches!(
            recheck(&files, &states, &plan, 1, at()),
            Err(HostError::Changed(_))
        ));
        let (fresh, _) = super::plan(&files, &states, &request, 1, at()).unwrap();
        std::fs::set_permissions(
            files.root().root_path().join("code"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        assert!(matches!(
            recheck(&files, &states, &fresh, 1, at()),
            Err(HostError::Changed(_))
        ));
        std::fs::write(files.root().root_path().join(".gitignore"), "code\n").unwrap();
        assert!(matches!(
            super::plan(&files, &states, &request, 1, at()),
            Err(HostError::Ignored(_))
        ));
        assert_eq!(
            std::fs::read(files.root().root_path().join("code")).unwrap(),
            b"before"
        );
    }

    fn confirmation(
        request: &FsRestorePlan,
        result: &FsRestorePlanResult,
    ) -> orch_link_contract::source::FsRestore {
        orch_link_contract::source::FsRestore {
            access: orch_link_contract::commands::FsAccess::roots(),
            work: None,
            recovery_only: None,
            environment_id: request.environment_id,
            job_id: new_id(),
            snapshot_id: request.snapshot_id,
            undo_snapshot_id: new_id(),
            plan_blob: result.plan_blob,
            generation: 1,
        }
    }

    #[test]
    fn raw_capture_and_restore_report_tree_and_configured_byte_boundary_measurements() {
        use std::io::Write as _;
        // A modest code-tree shape exercises path overhead separately from the shipped byte
        // bound. The boundary is the real configured default, not an invented smaller limit.
        const CODE_FILES: usize = 512;
        const CODE_BYTES: usize = 4096;
        fn stored_bytes(path: &std::path::Path) -> u64 {
            std::fs::read_dir(path)
                .unwrap()
                .map(|entry| {
                    let entry = entry.unwrap();
                    let metadata = entry.metadata().unwrap();
                    if metadata.is_dir() {
                        stored_bytes(&entry.path())
                    } else {
                        metadata.len()
                    }
                })
                .sum()
        }
        for boundary in [false, true] {
            let (_dir, files, states, mut request) = fixture();
            let root = files.root().root_path();
            let expected_bytes = if boundary {
                let file = std::fs::File::create(root.join("code")).unwrap();
                file.set_len(crate::file_states::DEFAULT_RECORD_MAX_BYTES as u64)
                    .unwrap();
                crate::file_states::DEFAULT_RECORD_MAX_BYTES
            } else {
                std::fs::create_dir(root.join("src")).unwrap();
                for number in 0..CODE_FILES {
                    let mut bytes = vec![b' '; CODE_BYTES];
                    let source = format!("fn generated_{number}() -> usize {{ {number} }}\n");
                    bytes[..source.len()].copy_from_slice(source.as_bytes());
                    std::fs::write(root.join(format!("src/code-{number:04}.rs")), bytes).unwrap();
                }
                (CODE_FILES * CODE_BYTES + b"before".len()) as i64
            };
            let index = Index::new(
                IndexMode::Full,
                orch_link_contract::commands::WorkspaceLimits::default().index_entries,
            );
            index.scan(files.root(), files.ignore().unwrap()).unwrap();
            let store_before = stored_bytes(states.store().root());
            let baseline_start = std::time::Instant::now();
            states.refresh(&files, &index, None, true).unwrap();
            let baseline_time = baseline_start.elapsed();
            request.snapshot_id = new_id();
            let record_start = std::time::Instant::now();
            let recorded = states
                .record(
                    &files,
                    &FsRecord {
                        access: orch_link_contract::commands::FsAccess::roots(),
                        environment_id: request.environment_id,
                        snapshot_id: request.snapshot_id,
                        directory: String::new(),
                        wait_for_indexing: true,
                        kind: RecordKind::Turn,
                        record_days: crate::file_states::DEFAULT_RECORD_DAYS,
                        max_bytes: crate::file_states::DEFAULT_RECORD_MAX_BYTES,
                    },
                    1,
                    at(),
                )
                .unwrap();
            let record_time = record_start.elapsed();
            assert_eq!(
                recorded.state,
                orch_link_contract::source::RecordState::Complete
            );
            assert_eq!(recorded.bytes, expected_bytes);
            let store_after_record = stored_bytes(states.store().root());
            let (_saved, entries) = states.store().load(request.snapshot_id, at()).unwrap();
            let original_hash = entries
                .entries
                .iter()
                .find(|entry| entry.p == "code")
                .unwrap()
                .h
                .unwrap();
            std::fs::OpenOptions::new()
                .write(true)
                .open(root.join("code"))
                .unwrap()
                .write_all(b"changed\n")
                .unwrap();
            let plan_start = std::time::Instant::now();
            let (_, shown) = super::plan(&files, &states, &request, 1, at()).unwrap();
            let plan_time = plan_start.elapsed();
            let restore_start = std::time::Instant::now();
            let restored =
                apply(&files, &states, &confirmation(&request, &shown), 1, at()).unwrap();
            let restore_time = restore_start.elapsed();
            assert!(!restored.undone);
            assert_eq!(
                crate::blobs::hash_file(&std::fs::File::open(root.join("code")).unwrap()).unwrap(),
                original_hash
            );
            let store_after_restore = stored_bytes(states.store().root());
            eprintln!(
                "raw-file-measurement boundary={boundary} paths={} bytes={} baseline_ms={} record_us={} plan_ms={} restore_ms={} capture_store_growth={} restore_store_growth={}",
                recorded.files,
                recorded.bytes,
                baseline_time.as_millis(),
                record_time.as_micros(),
                plan_time.as_millis(),
                restore_time.as_millis(),
                store_after_record.saturating_sub(store_before),
                store_after_restore.saturating_sub(store_after_record)
            );
        }
    }

    #[test]
    fn restoring_a_whole_state_keeps_an_exact_undo_and_never_changes_project_git() {
        let (_dir, files, states, request) = fixture();
        let workspace = files.root().root_path();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .current_dir(workspace)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "Git fixture failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "-b", "test"]);
        git(&["add", "code"]);
        git(&[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@orch.invalid",
            "commit",
            "-m",
            "base",
        ]);
        std::fs::write(workspace.join("code"), "current").unwrap();
        std::fs::write(workspace.join("added"), [0, 255, 4]).unwrap();
        git(&["add", "code"]);
        let git_paths = [
            ".git/index",
            ".git/HEAD",
            ".git/config",
            ".git/refs/heads/test",
            ".git/logs/HEAD",
        ];
        let unchanged: Vec<Vec<u8>> = git_paths
            .iter()
            .map(|path| std::fs::read(workspace.join(path)).unwrap())
            .collect();
        let (_, planned) = super::plan(&files, &states, &request, 1, at()).unwrap();
        let apply = confirmation(&request, &planned);
        let restored = super::apply(&files, &states, &apply, 1, at()).unwrap();
        assert!(!restored.undone);
        assert_eq!(std::fs::read(workspace.join("code")).unwrap(), b"before");
        assert!(!workspace.join("added").exists());
        assert_eq!(
            super::apply(&files, &states, &apply, 1, at()).unwrap(),
            restored,
            "lost replies return the same result"
        );
        let (_, undo_plan) = super::plan(
            &files,
            &states,
            &FsRestorePlan {
                snapshot_id: restored.undo_snapshot_id,
                ..request.clone()
            },
            1,
            at(),
        )
        .unwrap();
        let undo = orch_link_contract::source::FsRestore {
            work: None,
            recovery_only: None,
            snapshot_id: restored.undo_snapshot_id,
            ..confirmation(&request, &undo_plan)
        };
        let returned = super::apply(&files, &states, &undo, 1, at()).unwrap();
        assert!(!returned.undone);
        assert_eq!(std::fs::read(workspace.join("code")).unwrap(), b"current");
        assert_eq!(std::fs::read(workspace.join("added")).unwrap(), [0, 255, 4]);
        for (path, expected) in git_paths.iter().zip(unchanged) {
            assert_eq!(
                std::fs::read(workspace.join(path)).unwrap(),
                expected,
                "restore/Undo altered {path}"
            );
        }
    }

    #[test]
    fn recovery_only_requires_the_original_journal_and_never_captures_a_fresh_undo() {
        let (_dir, files, states, request) = fixture();
        std::fs::write(files.root().root_path().join("code"), "current").unwrap();
        let (_, plan) = super::plan(&files, &states, &request, 1, at()).unwrap();
        let mut apply = confirmation(&request, &plan);
        let normal = serde_json::to_value(&apply).unwrap();
        assert!(
            normal.get("recovery_only").is_none(),
            "ordinary wire bodies stay unchanged"
        );
        assert_eq!(
            serde_json::from_value::<orch_link_contract::source::FsRestore>(normal).unwrap(),
            apply
        );
        apply.recovery_only = Some(true);
        assert!(matches!(
            super::apply(&files, &states, &apply, 1, at()),
            Err(HostError::NotFound(_))
        ));
        assert_eq!(
            std::fs::read(files.root().root_path().join("code")).unwrap(),
            b"current"
        );
        assert!(!journal_path(&states, apply.job_id).exists());
        assert!(!states.store().has_root(apply.undo_snapshot_id));
        apply.recovery_only = None;
        let ordinary = super::apply(&files, &states, &apply, 1, at()).unwrap();
        assert!(!ordinary.undone);
        assert_eq!(
            std::fs::read(files.root().root_path().join("code")).unwrap(),
            b"before"
        );
    }

    #[test]
    fn recovery_only_reconciles_the_exact_native_journal_after_restart_and_rejects_another_identity()
     {
        let (_dir, files, states, request) = fixture();
        std::fs::write(files.root().root_path().join("code"), "current").unwrap();
        let (_, plan) = super::plan(&files, &states, &request, 1, at()).unwrap();
        let mut apply = confirmation(&request, &plan);
        let outcome = apply_with_checkpoints(&files, &states, &apply, 1, at(), &mut |phase, _| {
            if phase == "after_effect" {
                return Err(HostError::Internal("simulated native restart".into()));
            }
            Ok(())
        });
        assert!(outcome.is_err());
        assert!(journal_path(&states, apply.job_id).exists());
        let path = states.store().root().to_owned();
        drop(states);
        let states = FileStates::new(ObjectStore::open(&path, files.root().root_path()).unwrap());
        apply.recovery_only = Some(true);
        let mut other = apply.clone();
        other.undo_snapshot_id = new_id();
        let before = std::fs::read(files.root().root_path().join("code")).unwrap();
        assert!(matches!(
            super::apply(&files, &states, &other, 1, at()),
            Err(HostError::Changed(_))
        ));
        assert_eq!(
            std::fs::read(files.root().root_path().join("code")).unwrap(),
            before
        );
        let result = super::apply(&files, &states, &apply, 1, at()).unwrap();
        assert!(!result.undone);
        assert_eq!(result.undo_snapshot_id, apply.undo_snapshot_id);
        assert_eq!(
            std::fs::read(files.root().root_path().join("code")).unwrap(),
            b"before"
        );
        assert_eq!(
            super::apply(&files, &states, &apply, 1, at()).unwrap(),
            result
        );
    }

    #[test]
    fn restore_undo_metadata_never_falls_back_to_recording_an_unrelated_current_baseline() {
        let (_dir, files, states, request) = fixture();
        let undo = orch_link_contract::source::FsRecord {
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: request.environment_id,
            snapshot_id: new_id(),
            directory: request.directory,
            wait_for_indexing: true,
            kind: orch_link_contract::source::RecordKind::Restore,
            record_days: crate::file_states::DEFAULT_RECORD_DAYS,
            max_bytes: crate::file_states::DEFAULT_RECORD_MAX_BYTES,
        };
        assert!(!states.store().has_root(undo.snapshot_id));
        assert!(matches!(
            states.record(&files, &undo, 1, at()),
            Err(HostError::NotFound(_))
        ));
        assert!(!states.store().has_root(undo.snapshot_id));
        assert_eq!(
            std::fs::read(files.root().root_path().join("code")).unwrap(),
            b"before"
        );
    }

    #[test]
    fn a_restart_at_each_apply_boundary_finishes_the_same_state_and_keeps_original_undo() {
        for stopped_at in [
            "prepared",
            "applying",
            "before_effect",
            "after_effect",
            "after_advance",
            "complete",
        ] {
            let (_dir, files, states, request) = fixture();
            std::fs::write(files.root().root_path().join("code"), "current").unwrap();
            std::fs::write(files.root().root_path().join("added"), "keep in undo").unwrap();
            let (_, result) = super::plan(&files, &states, &request, 1, at()).unwrap();
            let apply = confirmation(&request, &result);
            let mut stopped = false;
            let outcome =
                apply_with_checkpoints(&files, &states, &apply, 1, at(), &mut |phase, _| {
                    if !stopped && phase == stopped_at {
                        stopped = true;
                        return Err(HostError::Internal(
                            "simulated connector restart".to_owned(),
                        ));
                    }
                    Ok(())
                });
            assert!(
                stopped && outcome.is_err(),
                "checkpoint {stopped_at} was not reached"
            );
            let store_path = states.store().root().to_owned();
            drop(states);
            let restarted =
                FileStates::new(ObjectStore::open(&store_path, files.root().root_path()).unwrap());
            let restored = super::apply(&files, &restarted, &apply, 1, at()).unwrap();
            assert!(!restored.undone, "{stopped_at}");
            assert_eq!(
                std::fs::read(files.root().root_path().join("code")).unwrap(),
                b"before",
                "{stopped_at}"
            );
            assert!(
                !files.root().root_path().join("added").exists(),
                "{stopped_at}"
            );
            let (undo, parsed) = restarted
                .store()
                .load(restored.undo_snapshot_id, at())
                .unwrap();
            let code = parsed
                .entries
                .iter()
                .find(|entry| entry.p == "code")
                .unwrap();
            assert_eq!(
                std::fs::read(restarted.store().read_entry(&undo, code).unwrap().path()).unwrap(),
                b"current",
                "{stopped_at}"
            );
            assert!(
                parsed.entries.iter().any(|entry| entry.p == "added"),
                "{stopped_at}"
            );
        }
    }

    #[test]
    fn interrupted_apply_keeps_roots_past_expiry_and_does_not_replace_a_later_writer() {
        let (_dir, files, states, request) = fixture();
        std::fs::write(files.root().root_path().join("code"), "current").unwrap();
        let (_, result) = super::plan(&files, &states, &request, 1, at()).unwrap();
        let apply = confirmation(&request, &result);
        let outcome = apply_with_checkpoints(&files, &states, &apply, 1, at(), &mut |phase, _| {
            if phase == "applying" {
                return Err(HostError::Internal("simulated restart".to_owned()));
            }
            Ok(())
        });
        assert!(outcome.is_err());
        let expired = Time::new(
            at().get() + chrono::Duration::days(crate::file_states::DEFAULT_RECORD_DAYS + 1),
        );
        assert!(
            states.store().load(request.snapshot_id, expired).is_err(),
            "ordinary expired reads still refuse"
        );
        assert_eq!(
            states
                .prune(&[request.snapshot_id, apply.undo_snapshot_id], expired)
                .unwrap(),
            0,
            "unfinished journals protect both immutable roots after pin expiry"
        );
        let restored = super::apply(&files, &states, &apply, 1, expired).unwrap();
        assert!(!restored.undone);
        assert_eq!(
            std::fs::read(files.root().root_path().join("code")).unwrap(),
            b"before"
        );

        let (_dir, files, states, request) = fixture();
        std::fs::write(files.root().root_path().join("code"), "current").unwrap();
        let (_, result) = super::plan(&files, &states, &request, 1, at()).unwrap();
        let apply = confirmation(&request, &result);
        apply_with_checkpoints(&files, &states, &apply, 1, at(), &mut |phase, _| {
            if phase == "after_effect" {
                return Err(HostError::Internal("simulated restart".to_owned()));
            }
            Ok(())
        })
        .unwrap_err();
        std::fs::write(files.root().root_path().join("code"), "later writer").unwrap();
        assert!(matches!(
            super::apply(&files, &states, &apply, 1, at()),
            Err(HostError::Changed(_))
        ));
        assert_eq!(
            std::fs::read(files.root().root_path().join("code")).unwrap(),
            b"later writer"
        );
        let bytes = std::fs::read(journal_path(&states, apply.job_id)).unwrap();
        let journal: Journal = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            journal.phase,
            JournalPhase::RollingBack,
            "recovery remains held instead of claiming success"
        );
    }

    #[test]
    fn a_whole_plan_lists_only_what_recordings_include_and_reads_only_what_a_restore_writes() {
        let (_dir, files, states, request) = fixture_of(&[
            (".gitignore", "left-out/\n"),
            ("code", "before"),
            ("kept/same", "as recorded"),
            ("kept/other", "also as recorded"),
            ("left-out/one", "x"),
            ("left-out/deep/two", "x"),
            ("left-out/deep/three", "x"),
        ]);
        let workspace = files.root().root_path().to_path_buf();
        std::fs::write(workspace.join("code"), "current").unwrap();
        std::fs::write(workspace.join("left-out/later"), "made later, left out").unwrap();
        // The stored bytes of a file that is as it was recorded are damaged: no restore writes them.
        let root = states.store().load(request.snapshot_id, at()).unwrap().0;
        let object = |path: &str| {
            let oid = root.objects.get(path).unwrap();
            states
                .store()
                .root()
                .join("git/objects")
                .join(&oid[..2])
                .join(&oid[2..])
        };
        std::fs::write(object("kept/same"), "damaged").unwrap();
        crate::walk::ENUMERATED_NAMES.with(|count| count.set(0));
        let (_, result) = super::plan(&files, &states, &request, 1, at()).unwrap();
        assert_eq!(
            crate::walk::ENUMERATED_NAMES.with(std::cell::Cell::get),
            6,
            "the four names of the directory and the two of `kept`; `left-out` is named and not entered"
        );
        assert_eq!(
            result
                .paths
                .iter()
                .map(|path| (path.path.as_str(), path.action))
                .collect::<Vec<_>>(),
            [("code", RestoreAction::Change)],
            "what the rules leave out is in no plan"
        );
        // The bytes a restore would write are read before its plan is shown.
        std::fs::write(workspace.join("kept/same"), "changed since").unwrap();
        assert!(
            super::plan(&files, &states, &request, 1, at()).is_err(),
            "a plan that would write damaged bytes is not offered"
        );
        std::fs::write(workspace.join("kept/same"), "as recorded").unwrap();
        let (_, result) = super::plan(&files, &states, &request, 1, at()).unwrap();
        let apply = confirmation(&request, &result);
        let done = super::apply(&files, &states, &apply, 1, at()).unwrap();
        assert!(!done.undone);
        assert_eq!(std::fs::read(workspace.join("code")).unwrap(), b"before");
        assert_eq!(
            std::fs::read(workspace.join("left-out/later")).unwrap(),
            b"made later, left out"
        );
    }

    #[test]
    fn the_undo_holds_the_bytes_of_a_file_rewritten_with_its_size_and_time_kept() {
        let (_dir, files, states, request) = fixture_of(&[("code", "before"), ("other", "kept")]);
        let workspace = files.root().root_path().to_path_buf();
        // The same length at the same time: what the last recording kept of the file still fits its size and time.
        let code = workspace.join("code");
        let written = std::fs::metadata(&code).unwrap().modified().unwrap();
        std::fs::write(&code, "BEFORE").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&code)
            .unwrap()
            .set_modified(written)
            .unwrap();
        assert_eq!(
            std::fs::metadata(&code).unwrap().modified().unwrap(),
            written
        );
        let (_, result) = super::plan(&files, &states, &request, 1, at()).unwrap();
        assert_eq!(
            result
                .paths
                .iter()
                .map(|path| (path.path.as_str(), path.action))
                .collect::<Vec<_>>(),
            [("code", RestoreAction::Change)]
        );
        let apply = confirmation(&request, &result);
        let done = super::apply(&files, &states, &apply, 1, at()).unwrap();
        assert!(!done.undone);
        assert_eq!(std::fs::read(&code).unwrap(), b"before");
        // The undo is what the file held, not what was kept of it.
        let (undo, kept) = states.store().load(done.undo_snapshot_id, at()).unwrap();
        let entry = kept.entries.iter().find(|entry| entry.p == "code").unwrap();
        assert_eq!(
            std::fs::read(states.store().read_entry(&undo, entry).unwrap().path()).unwrap(),
            b"BEFORE"
        );
    }

    #[test]
    fn the_journal_of_a_restore_does_not_grow_with_the_files_it_restores() {
        let (_dir, files, states, request) = fixture();
        let workspace = files.root().root_path().to_path_buf();
        std::fs::create_dir(workspace.join("made")).unwrap();
        for number in 0..40 {
            std::fs::write(workspace.join(format!("made/file-{number}")), "later").unwrap();
        }
        let (_, result) = super::plan(&files, &states, &request, 1, at()).unwrap();
        assert_eq!(result.paths.len(), 41);
        let apply = confirmation(&request, &result);
        let mut largest = 0;
        let mut interrupted = false;
        let now = at();
        let outcome =
            apply_with_checkpoints(&files, &states, &apply, 1, now, &mut |phase, taken| {
                if let Ok(meta) = std::fs::metadata(journal_path(&states, apply.job_id)) {
                    largest = largest.max(meta.len());
                }
                if phase == "after_advance" && taken == 20 && !interrupted {
                    interrupted = true;
                    return Err(HostError::Internal("simulated restart".to_owned()));
                }
                Ok(())
            });
        assert!(interrupted && outcome.is_err());
        assert!(
            largest < 1_000,
            "the journal holds its place, not the forty-one steps: {largest} bytes"
        );
        // The same job goes on from its place with the steps the plan names.
        let done = super::apply(&files, &states, &apply, 1, at()).unwrap();
        assert!(!done.undone);
        assert!(!workspace.join("made").exists());
        assert_eq!(std::fs::read(workspace.join("code")).unwrap(), b"before");
    }

    #[test]
    fn corrupted_target_bytes_write_nothing_and_a_mid_apply_failure_recovers_complete_undo() {
        let (_dir, files, states, request) = fixture();
        std::fs::write(files.root().root_path().join("code"), "current").unwrap();
        let (_, result) = super::plan(&files, &states, &request, 1, at()).unwrap();
        let apply = confirmation(&request, &result);
        let root = states.store().load(request.snapshot_id, at()).unwrap().0;
        let oid = root.objects.get("code").unwrap();
        let object = states
            .store()
            .root()
            .join("git/objects")
            .join(&oid[..2])
            .join(&oid[2..]);
        std::fs::write(&object, "corrupt target").unwrap();
        assert!(super::apply(&files, &states, &apply, 1, at()).is_err());
        assert_eq!(
            std::fs::read(files.root().root_path().join("code")).unwrap(),
            b"current",
            "every target byte is verified before any workspace effect"
        );

        let (_dir, files, states, request) = fixture();
        std::fs::write(files.root().root_path().join("code"), "current").unwrap();
        std::fs::write(files.root().root_path().join("added"), "made later").unwrap();
        let (_, result) = super::plan(&files, &states, &request, 1, at()).unwrap();
        let apply = confirmation(&request, &result);
        let root = states.store().load(request.snapshot_id, at()).unwrap().0;
        let oid = root.objects.get("code").unwrap();
        let object = states
            .store()
            .root()
            .join("git/objects")
            .join(&oid[..2])
            .join(&oid[2..]);
        let mut damaged = false;
        let outcome = apply_with_checkpoints(&files, &states, &apply, 1, at(), &mut |phase, _| {
            if phase == "after_effect" && !damaged {
                damaged = true;
                std::fs::write(&object, "a disk failure after the first effect").unwrap();
            }
            if phase == "after_rollback_effect" {
                return Err(HostError::Internal(
                    "simulated restart during rollback".to_owned(),
                ));
            }
            Ok(())
        });
        assert!(damaged && outcome.is_err());
        let store_path = states.store().root().to_owned();
        drop(states);
        let restarted =
            FileStates::new(ObjectStore::open(&store_path, files.root().root_path()).unwrap());
        let recovered = super::apply(&files, &restarted, &apply, 1, at()).unwrap();
        assert!(
            recovered.undone,
            "an incomplete apply returns the whole prior state"
        );
        assert_eq!(
            std::fs::read(files.root().root_path().join("code")).unwrap(),
            b"current"
        );
        assert_eq!(
            std::fs::read(files.root().root_path().join("added")).unwrap(),
            b"made later"
        );
        assert_eq!(
            super::apply(&files, &restarted, &apply, 1, at()).unwrap(),
            recovered
        );
    }

    #[test]
    fn whole_restore_keeps_binary_bytes_raw_links_empty_directories_and_executable_bits() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let (dir, files, states, mut request) = fixture();
        let workspace = files.root().root_path();
        std::fs::write(workspace.join("binary"), [0, 255, 1, 128]).unwrap();
        std::fs::set_permissions(
            workspace.join("binary"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        std::fs::create_dir(workspace.join("empty")).unwrap();
        std::fs::write(dir.path().join("outside"), "never follow this link").unwrap();
        symlink("../outside", workspace.join("raw-link")).unwrap();
        std::fs::write(workspace.join(".gitignore"), "private\n").unwrap();
        std::fs::write(workspace.join("private"), "ignored before").unwrap();
        let index = Index::new(
            IndexMode::Full,
            orch_link_contract::commands::WorkspaceLimits::default().index_entries,
        );
        index.scan(files.root(), files.ignore().unwrap()).unwrap();
        states.refresh(&files, &index, None, true).unwrap();
        request.snapshot_id = new_id();
        states
            .record(
                &files,
                &FsRecord {
                    access: orch_link_contract::commands::FsAccess::roots(),
                    environment_id: request.environment_id,
                    snapshot_id: request.snapshot_id,
                    directory: String::new(),
                    wait_for_indexing: true,
                    kind: RecordKind::Turn,
                    record_days: crate::file_states::DEFAULT_RECORD_DAYS,
                    max_bytes: crate::file_states::DEFAULT_RECORD_MAX_BYTES,
                },
                1,
                at(),
            )
            .unwrap();
        std::fs::write(workspace.join("binary"), "current").unwrap();
        std::fs::set_permissions(
            workspace.join("binary"),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        std::fs::remove_dir(workspace.join("empty")).unwrap();
        std::fs::remove_file(workspace.join("raw-link")).unwrap();
        symlink("../different-outside", workspace.join("raw-link")).unwrap();
        std::fs::write(workspace.join("private"), "ignored later").unwrap();
        let (_, result) = super::plan(&files, &states, &request, 1, at()).unwrap();
        super::apply(&files, &states, &confirmation(&request, &result), 1, at()).unwrap();
        assert_eq!(
            std::fs::read(workspace.join("binary")).unwrap(),
            [0, 255, 1, 128]
        );
        assert_eq!(
            std::fs::metadata(workspace.join("binary"))
                .unwrap()
                .permissions()
                .mode()
                & EXECUTABLE_BITS,
            0o111
        );
        assert!(workspace.join("empty").is_dir());
        assert_eq!(
            std::fs::read_link(workspace.join("raw-link")).unwrap(),
            std::path::PathBuf::from("../outside")
        );
        assert_eq!(
            std::fs::read(workspace.join("private")).unwrap(),
            b"ignored later"
        );
        assert_eq!(
            std::fs::read(dir.path().join("outside")).unwrap(),
            b"never follow this link"
        );
    }
}
