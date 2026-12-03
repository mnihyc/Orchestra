//! Files with rename, copy and the search inside them, what an archive holds, uploads in chunks that go on where they stopped, snapshots with their archives, and cached views; the text a new thread's `AGENTS.md` is to hold; jobs with their phases, percentage and what a failed one undid.
//!
//! A workspace is the environment's, whichever thread, topic or page it is
//! reached from: its Files door is on the environment's own page, `files.view`
//! to look and `files.manage` to change, which whoever manages the
//! environment holds without being named. A request that names a thread says
//! beside which one the caller works and gives nothing. Paths are
//! `/`-separated, without `..` or a leading `/`, from the workspace root; the
//! empty string is the root. Reading
//! a file takes two steps, a fetch that reports whether that exact version is
//! in the blob store and then the content by its hash. A write names the
//! version it was made on, so that nobody overwrites what they have not seen.
//! A snapshot is a thread's directory kept as of a moment, and work that takes a
//! while, such as taking one, is a [`Job`].

use crate::operations::{
    FacetSpec as Facet, OperationSpec as Op, TargetResolver as Target, VariantSpec as Variant,
};
use orch_access_contract::key_scope::KeyAction::{Manage, Read, Write};
use orch_access_contract::key_scope::KeyIdentityKind as I;
use orch_access_contract::key_scope::KeyTargetKind::{Identity, Object};
use orch_access_contract::permissions::ObjectKind as K;

pub use orch_access_contract::permissions::{FileReach, FileReachFacts};
use orch_types::{Hash, Id, Json, Time};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::common::Page;
use crate::environment::{EnvironmentRef, ThroughThreadQuery};
use crate::forks::FilesSource;
use crate::nodes::JobState;
use crate::routes::Access::{Permission, Rule};
use crate::threads::FileChange;
use crate::users::UserRef;

/// The most seconds a request to fetch a file waits for it to arrive.
pub const FETCH_WAIT_MAX_SECONDS: u32 = 25;
/// What `expected_hash` is for a file that must not exist yet.
pub const EXPECTED_HASH_NONE: &str = "none";
/// The fewest characters a search for files may be asked.
pub const FILE_SEARCH_QUERY_MIN_CHARS: u32 = 2;
/// How many matches a search in content returns when it does not say.
pub const FILE_SEARCH_LIMIT_DEFAULT: u32 = 200;
/// How many characters of a line a match carries, cut around the match.
pub const FILE_MATCH_TEXT_CHARS: u32 = 400;
/// How many entries a listing of an archive holds when it is not told.
pub const ARCHIVE_LIST_LIMIT_DEFAULT: u32 = 1_000;
/// The header that is `1` when the native difference has another page.
pub const TRUNCATED_HEADER: &str = "x-truncated";

/// How far a phase of a job has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PhaseState {
    /// Not begun.
    Pending,
    /// Under way.
    Running,
    /// Done.
    Done,
    /// Left out.
    Skipped,
}

/// One phase of a job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct JobPhase {
    /// Its name.
    pub name: String,
    /// Its share of the progress bar, out of one hundred for all phases.
    pub weight: u32,
    /// How far it has come.
    pub state: PhaseState,
}

/// How far a job has come.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct JobProgress {
    /// Freshness, directory counts and stopping status for work reported live.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<JobActivity>,
    /// The phase it is in.
    pub phase: String,
    /// All its phases, in order.
    pub phases: Vec<JobPhase>,
    /// From 0 to 100, never decreasing.
    pub percent: u32,
    /// Files done.
    pub files_done: i64,
    /// Files in all, where known.
    pub files_total: Option<i64>,
    /// Bytes done.
    pub bytes_done: i64,
    /// Bytes in all, where known.
    pub bytes_total: Option<i64>,
    /// Bytes a second.
    pub rate_bps: Option<i64>,
    /// Seconds to go.
    pub eta_seconds: Option<i64>,
    /// A line to show beside the bar.
    pub message: Option<String>,
}

/// What the controller knows a running job is waiting for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum JobWaiting {
    /// A machine owns an outstanding command.
    Machine {
        /// Its display name.
        name: String,
    },
    /// A change of the environment must end before file work may begin.
    EnvironmentChange,
    /// Independent recovery or removal work must finish before its parent continues.
    Operations {
        /// Unfinished accepted operations.
        count: i64,
    },
    /// The remaining environments need their own managers to recover or remove them.
    HostEnvironments {
        /// Current environment dependents, counted by the shared facts service.
        count: i64,
    },
    /// A frozen recovery promise has not reached its purge date.
    RetainedData {
        /// The next promised end; the plan retains each item's full date.
        until: Time,
    },
}

/// Live activity accompanying a job's counters without changing its durable state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct JobActivity {
    /// The actual native execution budget, captured where that same timer is enforced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_deadline: Option<JobWorkDeadline>,
    /// What the controller knows this work is waiting for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_for: Option<JobWaiting>,
    /// When a counter, phase or waiting reason last changed.
    pub updated_at: Time,
    /// Seconds without a change before the view marks the job as waiting.
    pub stall_after_seconds: i64,
    /// Directories counted so far, or null when this phase does not count them.
    pub directories_done: Option<i64>,
    /// Cancellation was requested and machine cleanup has not finished.
    pub stopping: bool,
}

/// The only origins used by system-scoped work allowances.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkPolicyOrigin {
    /// The settings registry's value.
    Default,
    /// An explicit system row.
    System,
}

/// The existing system keys that govern native work and count timing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum JobWorkPolicyKey {
    /// Active observer grace.
    #[serde(rename = "jobs.measurement_keepalive_secs")]
    MeasurementKeepalive,
    /// Reuse validity at assessment.
    #[serde(rename = "jobs.measurement_valid_secs")]
    MeasurementValidity,
    /// Native count execution allowance.
    #[serde(rename = "jobs.measurement_timeout_secs")]
    MeasurementTimeout,
    /// Time without progress on a repository clone.
    #[serde(rename = "source.clone_idle_secs")]
    CloneIdle,
    /// Native file work execution allowance.
    #[serde(rename = "jobs.io_timeout_secs")]
    IoTimeout,
}

/// The public system setting actually used, without private values or ancestor names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct JobWorkPolicy {
    /// Its public registry key.
    pub key: JobWorkPolicyKey,
    /// The exact layer which supplied this allowance.
    pub origin: WorkPolicyOrigin,
    /// The stored row's revision, or null for the registry default.
    pub revision: Option<orch_types::Revision>,
}

/// The connector's actual execution timer, distinct from the command's admission deadline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct JobWorkDeadline {
    /// The native invocation which owns this budget; never a display label.
    pub command: Id,
    /// Its actual phase.
    pub phase: String,
    /// When execution was accepted by the enforcing dispatcher.
    pub accepted_at: Time,
    /// The instant corresponding to the same native monotonic deadline.
    pub at: Time,
    /// The accepted allowance, not today's setting.
    pub seconds: u64,
    /// Captured settings provenance, or null when it was not reported.
    pub policy: Option<JobWorkPolicy>,
}

/// Why a job failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct JobError {
    /// A stable code.
    pub code: String,
    /// What went wrong.
    pub message: String,
    /// The phase where it failed.
    pub phase: String,
    /// Whether everything it had made was removed again.
    pub undone: bool,
}

/// A job: work that takes a while and is carried out apart from the request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Job {
    /// A completed change's retained handoff input and result, under this job's current read authority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_result: Option<crate::summary_facts::HandoffResult>,
    /// The actual placement decision retained even when a later phase failed or was cancelled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calculation: Option<Box<crate::environment::PlacementCalculation>>,
    /// The retained notes decision of this change, without borrowing today's proposal or private directory names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_outcome: Option<crate::forks::MemoryOutcome>,
    /// The current native count assessment and observer grace, never calculated by the browser.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measurement_timing: Option<crate::forks::MeasurementTiming>,
    /// A completed fork or switch's captured history transport and coverage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_coverage: Option<crate::forks::HistoryCoverage>,
    /// Captured retry and lease facts under this job's current read authority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifecycle_wait: Option<JobLifecycleWait>,
    /// A model recovery awaited by this workflow, with its known due time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_recovery: Option<crate::calls::CallRecovery>,
    /// The job's identifier.
    pub id: Id,
    /// What it does, as a word such as `thread_fork`.
    pub kind: String,
    /// The node it is about.
    pub node_id: Option<Id>,
    /// The environment it is about.
    pub environment_id: Option<Id>,
    /// The provider it is about.
    pub provider_id: Option<Id>,
    /// The batch it belongs to.
    pub batch_id: Option<Id>,
    /// Where it stands.
    pub state: JobState,
    /// How far it has come.
    pub progress: JobProgress,
    /// What it produced; a fork's is the identifier of the new thread.
    pub result: Option<Json>,
    /// Why it failed.
    pub error: Option<JobError>,
    /// The end of what a phase printed, for the phases that print. For an image build this is at
    /// most 64 KiB of its output, which is kept when the build fails.
    pub log: Option<String>,
    /// Who made it.
    pub created_by: Option<UserRef>,
    /// When it was made.
    pub created_at: Time,
    /// When it began.
    pub started_at: Option<Time>,
    /// When it ended.
    pub finished_at: Option<Time>,
}

/// An operational time is unknown, inapplicable or recorded; eligibility never promises execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum JobWaitTime {
    /// This record did not capture the instant.
    Unreported,
    /// This job is not waiting on that kind of boundary.
    NotApplicable,
    /// The boundary captured by the actual operational decision.
    At {
        /// The recorded boundary, never a guaranteed execution time.
        at: Time,
    },
}

/// What an accepted cleanup or retry currently waits on, separate from progress counters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct JobLifecycleWait {
    /// The actual phase, or cleanup after an accepted abort.
    pub phase: String,
    /// The retry boundary retained by the deciding operation.
    pub retry_eligible_at: JobWaitTime,
    /// The current runner lease's recoverable boundary.
    pub lease_recoverable_at: JobWaitTime,
    /// When the latest retained attempt was claimed or ended in a retry.
    pub last_attempt_at: JobWaitTime,
    /// The ordinary public failure wording; never a runner's private diagnostic.
    pub reason: Option<String>,
    /// The public failure catalogue key, for the reader's language.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<String>,
    /// Whether the current claim recovers an earlier execution, when captured.
    pub recovering: Option<bool>,
    /// When these retry or lease facts were last recorded; null if not reported.
    pub observed_at: Option<Time>,
}

/// What `result` is on the job that takes a snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SnapshotJobResult {
    /// The snapshot that was taken.
    pub snapshot_id: Id,
    /// Files listed without a readable copy; a nonzero count requires an incomplete-copy warning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing_count: Option<i64>,
}

/// What an entry of a directory is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DirEntryKind {
    /// A file.
    File,
    /// A directory.
    Dir,
    /// A symbolic link.
    Symlink,
    /// Anything else.
    Other,
    /// The name was listed, but the native account has no permission to read it.
    PermissionDenied,
    /// The name disappeared before it could be described or its page delivered.
    Vanished,
    /// The machine could not read this entry for another filesystem reason.
    Unreadable,
}

impl DirEntryKind {
    /// Whether the directory reports only the name, path and reason.
    #[must_use]
    pub fn is_unavailable(self) -> bool {
        matches!(
            self,
            Self::PermissionDenied | Self::Vanished | Self::Unreadable
        )
    }
}

/// One entry of a directory. For an unavailable name only the name, path and type describe the entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DirEntry {
    /// Its name.
    pub name: String,
    /// Its path from the workspace root.
    pub path: String,
    /// What it is.
    #[serde(rename = "type")]
    pub kind: DirEntryKind,
    /// Its size in bytes.
    pub size: i64,
    /// When it was last changed.
    pub mtime: Time,
    /// Its permission bits.
    pub mode: u32,
    /// For a symbolic link, where it points.
    pub link_target: Option<String>,
    /// Whether its content is in the blob store for this exact version.
    pub cached: bool,
}

/// Native source classification, independent of the caller's write permission.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FileSourceKind {
    /// The attached workspace, with Orch's configured and local exclusions.
    Workspace,
    /// A read-only attached root, without workspace exclusions.
    Mount,
    /// An owned data root copied whole, without workspace exclusions.
    OwnedData,
    /// An intentional native path outside the attached roots.
    Machine,
}

/// The source whose rules contributed; rule contents are never disclosed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FileRuleKind {
    /// Environment-supplied configured patterns.
    Configured,
    /// A local exclusion file in an applicable ancestor directory.
    Local,
}

/// An applicable rule source, redacted independently of the allowed directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FileRuleSource {
    /// Configured rules or a local file.
    pub kind: FileRuleKind,
    /// A readable workspace-relative rule file; null means not shared.
    pub path: Option<String>,
}

/// The inclusion policy captured while reading this exact source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FileInclusion {
    /// Applicable configured and ancestor-local rules, shallow to deep.
    pub governing_rule_sources: Vec<FileRuleSource>,
    /// Deeper local rules take precedence over earlier sources.
    pub deeper_rules_override: bool,
    /// An excluded ancestor prevents traversal even if a deeper rule would include a file.
    pub parent_excluded: bool,
    /// Internal markers and protected control-file rules apply.
    pub internal_rules_applied: bool,
}

/// Native source rules, without granting the caller permission to write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FileSourcePolicy {
    /// Which root is being read.
    pub kind: FileSourceKind,
    /// Whether workspace exclusions apply; false means the whole source root.
    pub workspace_exclusions: bool,
    /// Whether the source itself admits writes, before caller and operation checks.
    pub writable: bool,
}

/// The configuration supplier of a native directory watcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FileWatchSource {
    /// The machine configuration accepted by the installed watcher.
    MachineConfiguration,
}

/// The active native watcher, rather than a browser timer or a later configuration edit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FileWatchFacts {
    /// The supplier of the accepted fallback interval.
    pub source: FileWatchSource,
    /// Whether native notifications are available; false uses fallback refresh.
    pub native: bool,
    /// Native coverage includes only explicitly opened directories when false.
    pub recursive: bool,
    /// The fallback interval accepted when this watcher started, in seconds.
    pub fallback_interval_secs: u64,
    /// The directory observation to which this watcher fact belongs.
    pub observation_id: String,
}

/// Safe native facts captured with one authorized file-source observation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FileSourceFacts {
    /// Source identity and rules.
    pub policy: FileSourcePolicy,
    /// Applicable exclusion provenance; absent for a source without workspace rules.
    pub inclusion: Option<FileInclusion>,
    /// Watch facts; absent for retained sources or unreported watches.
    pub watch: Option<FileWatchFacts>,
    /// When these facts were observed, not when the reader opened the disclosure.
    pub observed_at: Time,
}

/// The particular allowance that prevented a file preview or original viewer read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PreviewAllowanceKind {
    /// Original bytes admitted to the static decoder.
    DecodedSourceBytes,
    /// Original image pixels, before decode or rendering.
    Pixels,
    /// Encoded bytes of the bounded static preview.
    EncodedPreviewBytes,
    /// Original bytes admitted to an interactive viewer.
    ViewerBytes,
}

/// A captured allowance, not an inference from an unrelated read limit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PreviewAllowance {
    /// The accounting that refused this preview.
    pub kind: PreviewAllowanceKind,
    /// The accepted allowance in bytes or pixels, according to kind.
    pub limit: u64,
    /// The measured original or encoded amount, only when known.
    pub actual_if_known: Option<u64>,
    /// The source of the accepted value.
    pub source: crate::settings::SettingSource,
}

/// The last known state of the exact native manifest transfer for this source incarnation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FileTransferState {
    /// The native publisher announced a transfer that has not completed.
    Transferring,
    /// The native publisher reported an interrupted transfer.
    Interrupted,
    /// Cleanup removed its unfinished pieces after the captured expiry.
    Expired,
}

/// A machine transfer receipt; browser upload sessions are a separate source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FileTransferFacts {
    /// Exact announced content, never inferred from size or recent machine activity.
    pub transfer_id: Hash,
    /// The publisher's observed state, or confirmed cleanup.
    pub state: FileTransferState,
    /// Actual last accepted piece; null when no piece was reported.
    pub last_piece_at: Option<Time>,
    /// Captured idle expiry; null when not reported, never calculated from a later default.
    pub expires_at: Option<Time>,
    /// Accepted idle retention in seconds.
    pub idle_retention_secs: Option<i64>,
    /// Captured default or System source; absent when the original transfer did not record it.
    pub retention_source: Option<crate::settings::SettingSource>,
}

/// Current source transfer facts read on intent, without a scan or a new native command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FileTransferReply {
    /// None when there is no announced unfinished transfer for this exact source incarnation.
    pub transfer: Option<FileTransferFacts>,
}

/// A directory and what is in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DirListing {
    /// Captured source facts; absent means not reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facts: Option<FileSourceFacts>,
    /// The directory.
    pub path: String,
    /// The mount that was listed, when it was not the workspace.
    pub mount: Option<String>,
    /// Whether it was read from the environment now, or from the last manifest.
    pub source: FilesSource,
    /// Observation completion for live metadata; the retained source's time for cached metadata.
    pub as_of: Time,
    /// When this live metadata observation began; absent when the source cannot report it.
    /// Pages of the same revision keep this interval, not a claim of instantaneous membership.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_from: Option<Time>,
    /// Its entries.
    pub entries: Vec<DirEntry>,
    /// Whether there are more than were listed.
    pub truncated: bool,
    /// Identity of this directory observation. Wide or changing folders retain a live reader;
    /// their pages cover an interval rather than an instantaneous whole-directory snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// Read the next page with the same environment/source/path; null means the actual end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    /// Five minutes after page use, subject to earlier bounded-cache eviction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<Time>,
}

/// One file or directory, with what is known of its content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FileStat {
    /// Facts captured by the native read; absent is not inferred from current defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facts: Option<FileSourceFacts>,
    /// What a directory lists of it.
    #[serde(flatten)]
    pub entry: DirEntry,
    /// The hash of its content, where that is known.
    pub hash: Option<Hash>,
    /// Its media type.
    pub media_type: String,
    /// Whether it is text.
    pub is_text: bool,
}

/// A completed rename or move, including any source entries a cross-filesystem copy kept safe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FileRenameResult {
    /// The destination as it stands after the move.
    #[serde(flatten)]
    pub stat: FileStat,
    /// Entries observed left at the source, including containing directories. Unreadable
    /// subtrees count once. Zero means none were observed; a later writer can create more.
    pub kept_entries: u64,
}

/// Where a request to have a file brought to the blob store stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FetchStatus {
    /// That exact version can be read from the selected live source or retained cache.
    Ready,
    /// The environment is describing the version or supplying the selected cache.
    Fetching,
    /// It cannot be had.
    Unavailable,
}

/// Why a file cannot be had.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FetchUnavailable {
    /// A relayed file needs its source environment online; no server copy is selected.
    Offline,
    /// The environment is offline and the file is not cached.
    OfflineNotCached,
    /// The ignore rules leave it out.
    Ignored,
    /// It is larger than a blob may be.
    TooLarge,
    /// It is not there.
    NotFound,
}

/// Whether the selected file version is known and can be read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FetchState {
    /// Where it stands.
    pub state: FetchStatus,
    /// The hash of the version, once it is known.
    pub hash: Option<Hash>,
    /// Its size in bytes, once it is known.
    pub size: Option<i64>,
    /// How many bytes have arrived, while it is fetching.
    pub received: Option<i64>,
    /// Why it cannot be had.
    pub reason: Option<FetchUnavailable>,
}

/// How far the taking of a snapshot has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotState {
    /// Being taken.
    Running,
    /// All of it was taken.
    Complete,
    /// Some files could not be taken.
    Partial,
    /// Nothing usable came of it.
    Failed,
    /// Recording could not supply a complete state, with its reason retained.
    Unavailable,
    /// The kept state expired; its metadata still explains the turn's fallback.
    Expired,
}

/// Why a snapshot exists.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotKind {
    /// A manually requested blob snapshot.
    #[default]
    Manual,
    /// Files immediately before a turn.
    Turn,
    /// Complete undo files before a restore.
    Restore,
}

/// Where the immutable snapshot bytes belong.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotStorage {
    /// The server's existing blob store.
    #[default]
    Blobs,
    /// The recorded state's owning environment, outside its workspace.
    Environment,
}

/// Which files a snapshot was asked to take.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SnapshotSelection {
    /// Patterns of what to take.
    pub include: Vec<String>,
    /// Patterns of what to leave out of that.
    pub exclude: Vec<String>,
}

/// A thread's directory kept as of a moment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Snapshot {
    /// This maker-owned whole-workspace snapshot was opened administratively.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admin_access: Option<crate::access::AdminAccess>,
    /// The snapshot's identifier.
    pub id: Id,
    /// The thread it was taken for; absent for a whole-workspace export.
    pub thread_id: Option<Id>,
    /// The environment it was taken in.
    pub environment: EnvironmentRef,
    /// What it is called.
    pub label: String,
    /// Why this state was kept.
    pub kind: SnapshotKind,
    /// Where its immutable bytes are held.
    pub storage: SnapshotStorage,
    /// The repository's HEAD when recorded, when locally known.
    pub repository_head: Option<String>,
    /// The recorded workspace-relative directory, null for older manual snapshots.
    pub directory: Option<String>,
    /// When an environment-owned state expires; manual snapshots do not expire this way.
    pub expires_at: Option<Time>,
    /// Why a recording cannot supply a whole state.
    pub unavailable_reason: Option<String>,
    /// Where it stands.
    pub state: SnapshotState,
    /// What it was asked to take.
    pub selection: SnapshotSelection,
    /// How many files it holds.
    pub file_count: i64,
    /// How many bytes it holds.
    pub total_bytes: i64,
    /// How many files could not be taken.
    pub missing_count: i64,
    /// The generation of the environment's unit when it was taken.
    pub env_generation: i64,
    /// Who took it.
    pub created_by: Option<UserRef>,
    /// When it was started.
    pub created_at: Time,
    /// When it ended.
    pub completed_at: Option<Time>,
}

/// One line of a file that a search in content found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FileMatch {
    /// The file.
    pub path: String,
    /// The line, counted from one.
    pub line: i64,
    /// The line, cut to [`FILE_MATCH_TEXT_CHARS`] characters around the match.
    pub text: String,
    /// Where in `text` it matches, as pairs of start and end.
    pub ranges: Vec<(u32, u32)>,
}

/// What a search in content found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FileSearchContent {
    /// Continue the same live traversal; null means it reached the end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    /// The beginning of live observation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_from: Option<Time>,
    /// The lines that hold it.
    pub matches: Vec<FileMatch>,
    /// Whether traversal can continue; another slice may examine entries without finding a match.
    pub truncated: bool,
    /// How many files were searched.
    pub searched: i64,
}

/// A filename-search window with its actual source and continuation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FileSearchNames {
    /// Matching paths from this observation.
    pub entries: Vec<DirEntry>,
    /// The next window of the same selected search.
    pub next_cursor: Option<String>,
    /// Live traversal or the last complete cached manifest.
    pub source: FilesSource,
    /// The end of this page's observation.
    pub as_of: Time,
    /// The beginning of live traversal, or the cached manifest's observation time.
    pub observed_from: Option<Time>,
    /// Entries examined so far; this is not a count of the whole directory.
    pub searched: i64,
}

/// What a search in files looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FileSearchIn {
    /// A substring of the path, from live traversal or the last complete cached manifest.
    Names,
    /// The lines of text files, in the environment as it is now.
    Content,
}

/// The kind of compression an archive has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveCompression {
    /// gzip.
    Gzip,
    /// Zstandard.
    Zstd,
    /// xz.
    Xz,
    /// bzip2.
    Bzip2,
}

/// The format of an archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveFormat {
    /// A zip file.
    Zip,
    /// A tar file, compressed or not.
    Tar,
}

/// What an entry of an archive is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveEntryKind {
    /// A file.
    File,
    /// A directory.
    Dir,
    /// A link.
    Link,
}

/// One entry of an archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArchiveEntry {
    /// Its path inside the archive.
    pub path: String,
    /// What it is.
    pub kind: ArchiveEntryKind,
    /// Its size in bytes, where the format says.
    pub size: Option<i64>,
    /// When it was changed, where the format says.
    pub modified_at: Option<Time>,
}

/// What an archive holds, read where the file lies and without unpacking it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArchiveListing {
    /// Continue the same archive traversal, including a slice with no matching child.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    /// Its format.
    pub format: ArchiveFormat,
    /// How it is compressed, if it is.
    pub compression: Option<ArchiveCompression>,
    /// The entries of the directory asked for, directories first.
    pub entries: Vec<ArchiveEntry>,
    /// Whether there are more than the limit.
    pub truncated: bool,
    /// Whether it asks for a password. It is listed where its format lets names be read, and no
    /// entry of it is opened.
    pub encrypted: bool,
}

/// Why no repository can be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GitUnavailable {
    /// The directory is in no repository.
    NotARepository,
    /// The environment has no `git`.
    GitMissing,
    /// The environment is offline.
    Offline,
}

/// One changed path of a repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GitChange {
    /// The path.
    pub path: String,
    /// The status letter in the index, as `git status --porcelain` writes it.
    pub index: String,
    /// The status letter in the work tree, as `git status --porcelain` writes it.
    pub worktree: String,
}

/// The state of a repository in a workspace. It is read-only and best-effort: it runs the
/// environment's own `git` in the workspace, which has to be online.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GitStatus {
    /// Whether it could be read.
    pub available: bool,
    /// Why not, when not.
    pub reason: Option<GitUnavailable>,
    /// The discovered workspace-relative repository directory.
    pub repository_dir: Option<String>,
    /// The canonical reviewed HEAD, index entries and changed working bytes.
    pub status_hash: Option<Hash>,
    /// Configured local remotes with embedded credentials removed.
    pub remotes: Vec<GitStatusRemote>,
    /// The branch's configured upstream, when known.
    pub upstream: Option<String>,
    /// The branch checked out.
    pub branch: Option<String>,
    /// The commit checked out.
    pub head: Option<String>,
    /// How many commits it is ahead of its upstream.
    pub ahead: Option<i64>,
    /// How many commits it is behind its upstream.
    pub behind: Option<i64>,
    /// The changed paths.
    pub changes: Vec<GitChange>,
}

/// A locally configured Git destination, with authentication material removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GitStatusRemote {
    /// Its configured name.
    pub name: String,
    /// Its safe display URL.
    pub url: String,
}

/// A file change an agent made, with where it came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct EnvironmentChange {
    /// The change.
    #[serde(flatten)]
    pub change: FileChange,
    /// The item of the thread whose tool call made it.
    pub item_id: Id,
    /// The thread.
    pub thread_id: Id,
    /// When.
    pub at: Time,
}

/// The latest change to each path, from the file-change tool calls.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct EnvironmentChangeListReply {
    /// The changes.
    pub changes: Vec<EnvironmentChange>,
    /// With the account: the paths the turns of the scope observed changed that no change above names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub observed: Vec<String>,
}

/// What a search in files found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum EnvironmentFileSearchReply {
    /// Matching names with source coverage and continuation.
    Names(FileSearchNames),
    /// For a search in content.
    Content(FileSearchContent),
}

/// Which listing a directory is read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FileListSource {
    /// Live when the environment is online, otherwise the last manifest.
    Auto,
    /// The environment as it is now; an offline environment answers `source.offline`.
    Live,
    /// The last manifest.
    Cached,
}

/// A directory to list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentFileListQuery {
    /// Optional case-insensitive child-name prefix for one-level completion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    /// The thread the caller works beside. It gives nothing: what is needed is held on the environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<Id>,
    /// The directory; the empty string is the workspace root.
    pub path: String,
    /// Where to read it from; `auto` when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<FileListSource>,
    /// A mount of the environment to list instead of the workspace; `path` is then relative to
    /// it. A mount is read live only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mount: Option<String>,
    /// Opaque continuation of exactly this environment/source/path membership.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// Positive rows per page; omitted uses the workspace default, with independent wire-byte paging.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// A file or directory to describe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentFileStatQuery {
    /// The thread the caller works beside. It gives nothing: what is needed is held on the environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<Id>,
    /// The path.
    pub path: String,
    /// A mount of the environment, as for a listing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mount: Option<String>,
}

/// How long to wait for a file to arrive.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentFileFetchQuery {
    /// The thread the caller works beside. It gives nothing: what is needed is held on the environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<Id>,
    /// A mount of the environment, as for a listing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mount: Option<String>,
    /// Seconds to hold the call while the state is `fetching`, at most
    /// [`FETCH_WAIT_MAX_SECONDS`]; the call returns at once when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait: Option<u32>,
}

/// A path alone: the file to fetch, or the directory to make.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FilePathBody {
    /// The path from the workspace root.
    pub path: String,
}

/// One version of a file to read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentFileContentGetQuery {
    /// Return a bounded static preview instead of the original file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<bool>,
    /// The thread the caller works beside. It gives nothing: what is needed is held on the environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<Id>,
    /// A mount of the environment, as for a listing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mount: Option<String>,
    /// The path.
    pub path: String,
    /// The hash the fetch reported, which has to belong to that path in this environment.
    pub hash: Hash,
    /// Whether to serve it as a download rather than for showing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download: Option<bool>,
}

/// A file to write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentFileContentPutQuery {
    /// The thread the caller works beside. It gives nothing: what is needed is held on the environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<Id>,
    /// The path.
    pub path: String,
    /// The hash of the version the writer loaded, or [`EXPECTED_HASH_NONE`] for a file that is
    /// not to exist yet. When the file is another version by then, the write is refused with the
    /// file as it stands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_hash: Option<String>,
    /// The hash of an upload that already holds the content, in place of a body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<Hash>,
    /// The browser's upload batch, so its file writes form one history entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upload_batch: Option<Id>,
}

/// One completed private upload to write through a durable, cancellable job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentUploadWriteBody {
    /// Its workspace-relative destination.
    pub path: String,
    /// Its completed content, which the caller must still be allowed to attach.
    pub blob: Hash,
    /// The expected version, or `none` for a destination which must still be absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_hash: Option<String>,
    /// The batch that groups this actual write with its other files in History.
    pub upload_batch: Id,
    /// The verified native upload session, or omission for a retained private blob source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<Id>,
}

/// How a browser upload batch or one of its files ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceUploadOutcome {
    /// All requested bytes were written.
    Complete,
    /// A transfer or final write failed.
    Failed,
    /// The person cancelled unfinished work.
    Cancelled,
}

/// One selected file, including the upload session that proves how many bytes arrived.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceUploadAttempt {
    /// Its selected relative name, including folders when a directory was dropped.
    pub name: String,
    /// Its selected size in bytes.
    pub size: i64,
    /// Its upload session, where it began one.
    pub upload_id: Option<Id>,
    /// Its completed bytes, where upload finished before its workspace write failed.
    pub blob: Option<Hash>,
    /// How this attempt ended.
    pub outcome: WorkspaceUploadOutcome,
}

/// Completes the history of one upload without sending a notice to anybody.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentUploadFinishBody {
    /// The chosen workspace folder, empty at the root.
    pub folder: String,
    /// The selected files and the sessions whose partial progress is retained.
    pub files: Vec<WorkspaceUploadAttempt>,
    /// How the batch ended.
    pub outcome: WorkspaceUploadOutcome,
}

/// A path to move or to copy, and where to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileFromToBody {
    /// The path now.
    pub from: String,
    /// The path to put it at; a file or a directory with all that is in it.
    pub to: String,
}

/// A path to delete.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentFileDeleteQuery {
    /// The thread the caller works beside. It gives nothing: what is needed is held on the environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<Id>,
    /// The path.
    pub path: String,
    /// Whether to delete a directory with what is in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recursive: Option<bool>,
}

/// Which changes to list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentChangeListQuery {
    /// The thread the caller works beside, which gives nothing: its changes are listed, and without a
    /// thread those of every thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<Id>,
    /// Only the changes of this turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<Id>,
    /// Only the changes recorded by this exact file-change item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<Id>,
    /// With a thread: the changes of every thread of the environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all: Option<bool>,
    /// Read the scope as the turns' account: every edit of each path, oldest first, and with them the paths the
    /// turns observed changed that no tool reported (written by a command).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<bool>,
}

/// What to look for in the files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentFileSearchQuery {
    /// Continue exactly this selected search.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// The thread the caller works beside. It gives nothing: what is needed is held on the environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<Id>,
    /// What to look for, at least [`FILE_SEARCH_QUERY_MIN_CHARS`] characters.
    pub q: String,
    /// Names, or content; names when left out.
    #[serde(default, rename = "in", skip_serializing_if = "Option::is_none")]
    pub scope: Option<FileSearchIn>,
    /// With content: a directory to stay in; the thread's own unless given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// With content: which file names to look in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glob: Option<String>,
    /// With content: whether `q` is a regular expression.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub regex: Option<bool>,
    /// With content: whether case matters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub case: Option<bool>,
    /// Matches in this page; the workspace's default when omitted. Continuation retains the rest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// An archive to read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentArchiveListQuery {
    /// Match child names without regard to case.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub q: Option<String>,
    /// Continue the same archive selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// The thread the caller works beside. It gives nothing: what is needed is held on the environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<Id>,
    /// The archive: a zip, or a tar with or without gzip, zstd, xz or bzip2.
    pub path: String,
    /// A directory within it to list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inside: Option<String>,
    /// Entries in this page; omitted uses the workspace default. Continuation retains the rest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// One entry of an archive to read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentArchiveEntryGetQuery {
    /// The thread the caller works beside. It gives nothing: what is needed is held on the environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<Id>,
    /// The archive.
    pub path: String,
    /// A file within it.
    pub entry: String,
}

/// A repository to read.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentGitStatusGetQuery {
    /// The thread the caller works beside. It gives nothing: what is needed is held on the environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<Id>,
    /// The repository's directory; the workspace root when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// A diff to read.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentGitDiffGetQuery {
    /// Continue the same native Git output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// Preferred bytes in this page; omitted uses the workspace default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
    /// The thread the caller works beside. It gives nothing: what is needed is held on the environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<Id>,
    /// The repository's directory; the workspace root when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Whether to diff what is staged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged: Option<bool>,
}

/// Which files a snapshot takes; the thread's directory when none is given.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ThreadSnapshotCreateSelection {
    /// Patterns of what to take.
    pub include: Vec<String>,
    /// Patterns of what to leave out of that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclude: Option<Vec<String>>,
}

/// Takes a snapshot of a thread's directory.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ThreadSnapshotCreateBody {
    /// What to call it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Which files; the thread's directory unless a selection says otherwise. Where the tree is too
    /// large to index, a selection is required.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<ThreadSnapshotCreateSelection>,
}

/// A path inside a snapshot.
/// Measures a snapshot selection before confirming it. No snapshot or job is made.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ThreadSnapshotPreflightBody {
    /// Exactly the paths to take, with ignored paths left out; required for a live tree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<ThreadSnapshotCreateSelection>,
}

/// Why a selection cannot yet be taken as a snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotSelectionRefusal {
    /// More than 250,000 entries were selected.
    EntryLimit,
    /// The selection could not be measured within ten seconds.
    ScanTime,
    /// Some selected entries could not be measured.
    Unreadable,
    /// A live tree requires explicit paths.
    SelectionRequired,
}

/// A directory among the ten largest in the measured selection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SnapshotDirectoryMeasure {
    /// Path relative to the environment's workspace.
    pub path: String,
    /// Selected regular files below it.
    pub file_count: i64,
    /// Bytes in those files.
    pub total_bytes: i64,
}

/// A read-only snapshot preflight. Incomplete counts are lower bounds, never an approved size.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SnapshotPreflight {
    /// The exact normalized selection that was measured.
    pub selection: SnapshotSelection,
    /// Files, directories, links and other selected entries together.
    pub entry_count: i64,
    /// Selected regular files.
    pub file_count: i64,
    /// Selected directories.
    pub directory_count: i64,
    /// Bytes in the selected regular files.
    pub total_bytes: i64,
    /// At most ten directories, ordered by bytes, then path.
    pub largest_directories: Vec<SnapshotDirectoryMeasure>,
    /// Whether the complete selection fits the limits; creation measures it again before making a job.
    pub allowed: bool,
    /// Why it cannot start, or null when allowed.
    pub refusal: Option<SnapshotSelectionRefusal>,
    /// A line explaining a refusal, or null when allowed.
    pub reason: Option<String>,
    /// The maximum number of selected entries.
    pub max_entries: i64,
    /// The maximum time spent measuring a selection.
    pub scan_seconds: u64,
    /// Time to scan, hash and upload, with whether its rates were measured or assumed.
    pub estimate: crate::forks::Estimate,
}

/// A path inside a snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SnapshotPathQuery {
    /// The path from the snapshot's root.
    pub path: String,
}

/// How a snapshot is packed as one stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum SnapshotArchiveFormat {
    /// A tar compressed with Zstandard.
    #[serde(rename = "tar.zst")]
    TarZst,
    /// A zip, which every desktop opens: for a person who downloads a folder.
    #[serde(rename = "zip")]
    Zip,
}

/// How to pack a snapshot.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SnapshotArchiveGetQuery {
    /// The format; `tar.zst` when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<SnapshotArchiveFormat>,
}

/// Renames a snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SnapshotUpdateBody {
    /// The new label.
    pub label: String,
}

/// A completed label change without existing Snapshot metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SnapshotUpdateReceipt {
    /// Identifies the restricted acknowledgement.
    pub projection: crate::common::ReceiptProjection,
    /// The supplied Snapshot whose label was changed.
    pub snapshot_id: Id,
}

/// The existing metadata under current source Read, or the completed label acknowledgement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum SnapshotUpdateResponse {
    /// The original native complete Snapshot body.
    Full(Box<Snapshot>),
    /// No existing metadata is disclosed.
    Receipt(SnapshotUpdateReceipt),
}
impl SnapshotUpdateResponse {
    /// Extract ordinary content without treating a completed receipt as content.
    pub fn into_full(self) -> Result<Snapshot, SnapshotUpdateReceipt> {
        match self {
            Self::Full(snapshot) => Ok(*snapshot),
            Self::Receipt(receipt) => Err(receipt),
        }
    }
}

/// The identities of a newly accepted snapshot and the job that will take it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SnapshotStartReceipt {
    /// Identifies the restricted acknowledgement.
    pub projection: crate::common::ReceiptProjection,
    /// The new native job.
    pub job_id: Id,
    /// The new native snapshot.
    pub snapshot_id: Id,
}

/// The immutable newly queued job, or its safe accepted identities.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum SnapshotStartResponse {
    /// The native initial job body under current same-operation source Read.
    Full(Box<Job>),
    /// No existing source references or later job content.
    Receipt(SnapshotStartReceipt),
}
impl SnapshotStartResponse {
    /// Extract ordinary initial content while keeping a receipt distinct.
    pub fn into_full(self) -> Result<Job, SnapshotStartReceipt> {
        match self {
            Self::Full(job) => Ok(*job),
            Self::Receipt(receipt) => Err(receipt),
        }
    }
}

/// A completed native copy acknowledgement without existing file metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FileCopyReceipt {
    /// Identifies the restricted acknowledgement.
    pub projection: crate::common::ReceiptProjection,
    /// The supplied Environment identity.
    pub environment_id: Id,
    /// The supplied destination path after normal path validation.
    pub path: String,
}

/// The native copied metadata, or the safe completed path acknowledgement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum FileCopyResponse {
    /// Metadata admitted through this copy operation's current Read.
    Full(Box<FileStat>),
    /// The copy completed without disclosing existing file metadata.
    Receipt(FileCopyReceipt),
}
impl FileCopyResponse {
    /// Extract ordinary content while keeping a receipt distinct.
    pub fn into_full(self) -> Result<FileStat, FileCopyReceipt> {
        match self {
            Self::Full(stat) => Ok(*stat),
            Self::Receipt(receipt) => Err(receipt),
        }
    }
}

/// The accepted directory path without existing filesystem metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FileMkdirReceipt {
    /// Identifies the restricted acknowledgement.
    pub projection: crate::common::ReceiptProjection,
    /// The supplied Environment identity.
    pub environment_id: Id,
    /// The supplied path after native validation.
    pub path: String,
}
crate::common::full_or_receipt! {
    /// Confirmed native directory metadata, or its truthful accepted path.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
    pub enum FileMkdirResponse {
        Full(FileStat),
        Receipt(FileMkdirReceipt),
    }
}

/// A completed cancellation request without existing job progress or result content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct JobCancelReceipt {
    /// Identifies the restricted acknowledgement.
    pub projection: crate::common::ReceiptProjection,
    /// The supplied Job identity.
    pub job_id: Id,
    /// Whether this call recorded a cancellation request; false for an already ended job.
    pub cancel_requested: bool,
}

/// The ordinary job body or a truthful cancellation acknowledgement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum JobCancelResponse {
    /// Existing content admitted through this operation's Read facet.
    Full(Box<Job>),
    /// No existing progress, plan or result is disclosed.
    Receipt(JobCancelReceipt),
}

impl JobCancelResponse {
    /// Extract ordinary content while keeping a receipt distinct.
    pub fn into_full(self) -> Result<Job, JobCancelReceipt> {
        match self {
            Self::Full(job) => Ok(*job),
            Self::Receipt(receipt) => Err(receipt),
        }
    }
}

/// Only the job newly accepted by a native creation, without existing job content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct JobCreationReceipt {
    /// Restricted acknowledgement marker.
    pub projection: crate::common::ReceiptProjection,
    /// The actual newly queued job.
    pub job_id: Id,
}
crate::common::full_or_receipt! {
    /// Current native job content or its accepted identity acknowledgement.
    #[derive(Debug,Clone,PartialEq,Serialize,Deserialize,JsonSchema)]
    pub enum JobCreationResponse {Full(Job),Receipt(JobCreationReceipt),}
}

crate::endpoints! {
    /// Lists a directory of an environment's workspace, or of one of its mounts, live or from the last manifest.
    EnvironmentFileList: GET "/environments/{id}/files", Permission("files.view"), query EnvironmentFileListQuery, none, json DirListing, 200;
    /// Reads the exact current manifest transfer under the existing Files authority.
    EnvironmentFileTransferGet: GET "/environments/{id}/files/transfer", Permission("files.view"), query ThroughThreadQuery, none, json FileTransferReply, 200;
    /// Describes one file or directory of an environment.
    EnvironmentFileStat: GET "/environments/{id}/files/stat", Permission("files.view"), query EnvironmentFileStatQuery, none, json FileStat, 200;
    /// Returns a bounded preview of the current workspace file without downloading its original to the browser.
    EnvironmentFilePreviewGet: GET "/environments/{id}/files/preview", Permission("files.view"), query EnvironmentFileStatQuery, none, raw, 200;
    /// Asks for one version of a file to be in the blob store and says where that stands, waiting a while if asked to.
    EnvironmentFileFetch: POST "/environments/{id}/files/fetch", Permission("files.view"), query EnvironmentFileFetchQuery, json FilePathBody, json FetchState, 200;
    /// Serves the bytes of one version of a file, found by its hash, with the hash as its ETag and ranges supported.
    EnvironmentFileContentGet: GET "/environments/{id}/files/content", Permission("files.view"), query EnvironmentFileContentGetQuery, none, raw, 200;
    /// Writes a file of an environment from the body or from an upload, if the file is still the version the writer saw.
    EnvironmentFileContentPut: PUT "/environments/{id}/files/content", Permission("files.manage"), query EnvironmentFileContentPutQuery, bytes, json FileStat, 200,
        operation Op::single(Write, &[Object(K::Environment)], Target::PermissionObject);
    /// Writes completed uploaded content as a job, whose cancellation waits for the machine to stop.
    EnvironmentUploadWrite: POST "/environments/{id}/files/uploads/{upload_id}/write", Permission("files.manage"), query ThroughThreadQuery, json EnvironmentUploadWriteBody, json JobCreationResponse, 202,
        operation Op::receipt(&Op::facets(&[
            Facet::required(Write, &[Object(K::Environment)], Target::PermissionObject),
            Facet::response_content(&[Object(K::Environment)], Target::Resolved("upload_job_environment")),
            Facet::response_content(&[Object(K::Machine)], Target::ResolvedCollection("job_machine_names")),
        ]));
    /// Reads the confirmed file receipt, or the actual refusal, after an upload job ends.
    EnvironmentUploadWriteResult: GET "/environments/{id}/files/uploads/{upload_id}/write", Permission("files.view"), query ThroughThreadQuery, none, json FileStat, 200;
    /// Groups the caller's upload writes and retained partial progress into one history entry.
    EnvironmentUploadFinish: POST "/environments/{id}/files/uploads/{upload_id}/finish", Permission("files.manage"), query ThroughThreadQuery, json EnvironmentUploadFinishBody, none, 204,
        operation Op::single(Write, &[Object(K::Environment)], Target::PermissionObject);
    /// Makes a directory in an environment's workspace.
    EnvironmentFileMkdir: POST "/environments/{id}/files/mkdir", Permission("files.manage"), query ThroughThreadQuery, json FilePathBody, json FileMkdirResponse, 200,
        operation Op::receipt(&Op::returning(Write, &[Object(K::Environment)], Target::PermissionObject));
    /// Renames a file or a directory, which is also how one is moved.
    EnvironmentFileRename: POST "/environments/{id}/files/rename", Permission("files.manage"), query ThroughThreadQuery, json FileFromToBody, json FileRenameResult, 200,
        operation Op::single(Write, &[Object(K::Environment)], Target::PermissionObject);
    /// Copies a file, or a directory with what is in it.
    EnvironmentFileCopy: POST "/environments/{id}/files/copy", Permission("files.manage"), query ThroughThreadQuery, json FileFromToBody, json FileCopyResponse, 200,
        operation Op::receipt(&Op::facets(&[
            Facet::required(
                Read,
                &[Object(K::Environment)],
                Target::Resolved("copy_source"),
            ),
            Facet::required(
                Write,
                &[Object(K::Environment)],
                Target::Resolved("copy_destination"),
            ),
            Facet::response_content(&[Object(K::Environment)], Target::Resolved("copy_reply_environment")),
        ]));
    /// Deletes a file, or a directory with what is in it.
    EnvironmentFileDelete: DELETE "/environments/{id}/files", Permission("files.manage"), query EnvironmentFileDeleteQuery, none, none, 204,
        operation Op::single(Write, &[Object(K::Environment)], Target::PermissionObject);
    /// Lists the latest change to each path that agents made, from their file-change tool calls.
    EnvironmentChangeList: GET "/environments/{id}/changes", Permission("files.view"), query EnvironmentChangeListQuery, none, json EnvironmentChangeListReply, 200;
    /// Searches an environment's files by name, or the lines of its text files.
    EnvironmentFileSearch: GET "/environments/{id}/files/search", Permission("files.view"), query EnvironmentFileSearchQuery, none, json EnvironmentFileSearchReply, 200;
    /// Lists what an archive holds, without unpacking it.
    EnvironmentArchiveList: GET "/environments/{id}/files/archive", Permission("files.view"), query EnvironmentArchiveListQuery, none, json ArchiveListing, 200;
    /// Serves the bytes of one entry of an archive for a viewer; nothing is written anywhere.
    EnvironmentArchiveEntryGet: GET "/environments/{id}/files/archive/entry", Permission("files.view"), query EnvironmentArchiveEntryGetQuery, none, raw, 200;
    /// Reads the state of a repository in the workspace.
    EnvironmentGitStatusGet: GET "/environments/{id}/git/status", Permission("files.view"), query EnvironmentGitStatusGetQuery, none, json GitStatus, 200;
    /// Reads the unified diff of a repository in the workspace, as plain text.
    EnvironmentGitDiffGet: GET "/environments/{id}/git/diff", Permission("files.view"), query EnvironmentGitDiffGetQuery, none, raw, 200;
    /// Lists the snapshots of a thread, newest first.
    ThreadSnapshotList: GET "/threads/{id}/snapshots", Rule("files.view on the thread's environment"), query crate::common::CollectionQuery, none, json Page<Snapshot>, 200,
        operation Op::facets(&[
            Facet::required(Read, &[Object(K::Environment)], Target::ResolvedCollection("snapshot_governors")),
            Facet::required(Read, &[Object(K::Environment)], Target::ResolvedCollection("snapshot_origins")),
        ]);
    /// Whole-workspace exports kept by this reader, or inspected in browser administration.
    EnvironmentSnapshotList: GET "/environments/{id}/snapshots", Rule("files.view and snapshot custody"), query crate::common::CollectionQuery, none, json Page<Snapshot>, 200,
        operation Op::facets(&[Facet::required(Read, &[Object(K::Environment)], Target::Path("id"))]);
    /// Starts taking a snapshot of a thread's directory as a job whose result names the snapshot.
    ThreadSnapshotCreate: POST "/threads/{id}/snapshots", Rule("files.manage on the thread's environment"), none, json ThreadSnapshotCreateBody, json SnapshotStartResponse, 202,
        operation Op::receipt(&Op::facets(&[
            Facet::required(
                Read,
                &[Object(K::Environment)],
                Target::Resolved("environment"),
            ),
            Facet::required(
                Manage,
                &[Object(K::Environment)],
                Target::Resolved("environment"),
            ),
            Facet::response_content(&[Object(K::Environment)], Target::Resolved("snapshot_reply_environment")),
        ]));
    /// Captures an owner's complete workspace through the same leased snapshot job, even without a thread.
    EnvironmentFilesExport: POST "/environments/{id}/files/export", Rule("environment.manage"), none, none, json SnapshotStartResponse, 202,
        operation Op::receipt(&Op::facets(&[
            Facet::required(
                Read,
                &[Object(K::Environment)],
                Target::Resolved("environment"),
            ),
            Facet::required(
                Manage,
                &[Object(K::Environment)],
                Target::Resolved("environment"),
            ),
            Facet::response_content(&[Object(K::Environment)], Target::Resolved("snapshot_reply_environment")),
        ]));
    /// Measures selected files and refuses an oversized or slow selection before any snapshot job exists.
    ThreadSnapshotPreflight: POST "/threads/{id}/snapshots/preflight", Rule("files.manage on the thread's environment"), none, json ThreadSnapshotPreflightBody, json SnapshotPreflight, 200,
        operation Op::facets(&[
            Facet::required(
                Read,
                &[Object(K::Environment)],
                Target::Resolved("environment"),
            ),
            Facet::required(
                Manage,
                &[Object(K::Environment)],
                Target::Resolved("environment"),
            ),
        ]);
    /// Reads one snapshot.
    SnapshotGet: GET "/snapshots/{id}", Rule("private export maker, recorded owning environment files.view, or files.view where the thread runs now"), none, none, json Snapshot, 200,
        operation Op::facets(&[
            Facet::required(Read, &[Object(K::Environment)], Target::Resolved("snapshot_environment")),
            Facet::required(Read, &[Object(K::Environment)], Target::Resolved("snapshot_origin_environment")),
        ]);
    /// Lists a directory of a snapshot.
    SnapshotFileList: GET "/snapshots/{id}/files", Rule("private export maker, recorded owning environment files.view, or files.view where the thread runs now"), query SnapshotPathQuery, none, json DirListing, 200,
        operation Op::single(
            Read,
            &[Object(K::Environment)],
            Target::Resolved("snapshot_environment"),
        );
    /// Serves the bytes of one file of a snapshot.
    SnapshotFileContentGet: GET "/snapshots/{id}/files/content", Rule("private export maker, recorded owning environment files.view, or files.view where the thread runs now"), query SnapshotPathQuery, none, raw, 200,
        operation Op::single(
            Read,
            &[Object(K::Environment)],
            Target::Resolved("snapshot_environment"),
        );
    /// Serves a snapshot as one stream.
    SnapshotArchiveGet: GET "/snapshots/{id}/archive", Rule("private export maker, recorded owning environment files.view, or files.view where the thread runs now"), query SnapshotArchiveGetQuery, none, raw, 200,
        operation Op::single(
            Read,
            &[Object(K::Environment)],
            Target::Resolved("snapshot_environment"),
        );
    /// Renames a snapshot.
    SnapshotUpdate: PATCH "/snapshots/{id}", Rule("files.manage on the environment its thread runs in now"), none, json SnapshotUpdateBody, json SnapshotUpdateResponse, 200,
        operation Op::receipt(&Op::facets(&[
            Facet::required(Manage, &[Object(K::Environment)], Target::Resolved("snapshot_environment")),
            Facet::response_content(&[Object(K::Environment)], Target::Resolved("snapshot_environment")),
            Facet::response_content(&[Object(K::Environment)], Target::Resolved("snapshot_origin")),
        ]));
    /// Deletes a snapshot and unpins its blobs.
    SnapshotDelete: DELETE "/snapshots/{id}", Rule("files.manage on the environment its thread runs in now"), none, none, none, 204,
        operation Op::single(
            Manage,
            &[Object(K::Environment)],
            Target::Resolved("snapshot_environment"),
        );
    /// Reads a job.
    JobGet: GET "/jobs/{id}", Rule("node.view on the job's thread, any permission on its environment, or provider.manage on its provider; an export or thread move-out's maker, or current access to a measurement's subject"), none, none, json Job, 200,
        operation Op::variants(&[
            Variant {
                name: "ordinary",
                selector: "job uses ordinary subject visibility rather than provider-only management",
                facets: &[
                    Facet::required(Read, &[Identity(I::Job)], Target::Path("id")),
                    Facet::required(
                        Read,
                        &[
                            Object(K::Org),
                            Object(K::Project),
                            Object(K::Topic),
                            Object(K::Thread),
                            Object(K::Document),
                            Object(K::Environment),
                            Object(K::Provider),
                            Object(K::Host),
                            Object(K::Machine),
                            Object(K::Mount),
                            Identity(I::Export),
                            Identity(I::Import),
                        ],
                        Target::ResolvedCollection("job_subjects"),
                    ),
                    Facet::response_content(&[Object(K::Machine)], Target::ResolvedCollection("job_machine_names")),
                ],
            },
            Variant {
                name: "provider",
                selector: "job uses current provider management for visibility",
                facets: &[
                    Facet::required(Read, &[Identity(I::Job)], Target::Path("id")),
                    Facet::required(
                        Manage,
                        &[Object(K::Provider)],
                        Target::ResolvedCollection("job_subjects"),
                    ),
                    Facet::response_content(&[Object(K::Machine)], Target::ResolvedCollection("job_machine_names")),
                ],
            },
        ]);
    /// Cancels a job that has not passed its commit phase; one that has is undone like a failure.
    JobCancel: POST "/jobs/{id}/cancel", Rule("whoever could have started it"), none, none, json JobCancelResponse, 200,
        operation Op::receipt(&Op::variants(&[
            Variant {
                name: "continuation",
                selector: "stored kind is thread continuation",
                facets: &[
                    Facet::required(Manage, &[Identity(I::Job)], Target::Path("id")),
                    Facet::required(
                        Write,
                        &[Object(K::Thread)],
                        Target::ResolvedCollection("job_subjects"),
                    ),
                    Facet::response_content(&[Identity(I::Job)], Target::Path("id")),
                    Facet::response_content(&[Object(K::Machine)], Target::ResolvedCollection("job_machine_names")),
                ],
            },
            Variant {
                name: "lifecycle",
                selector: "stored kind is not thread continuation",
                facets: &[
                    Facet::required(Manage, &[Identity(I::Job)], Target::Path("id")),
                    Facet::required(
                        Manage,
                        &[
                            Object(K::Org),
                            Object(K::Project),
                            Object(K::Topic),
                            Object(K::Thread),
                            Object(K::Document),
                            Object(K::Environment),
                            Object(K::Provider),
                            Object(K::Host),
                            Object(K::Machine),
                            Object(K::Mount),
                            Identity(I::Export),
                            Identity(I::Import),
                        ],
                        Target::ResolvedCollection("job_subjects"),
                    ),
                    Facet::response_content(&[Identity(I::Job)], Target::Path("id")),
                    Facet::response_content(&[Object(K::Machine)], Target::ResolvedCollection("job_machine_names")),
                ],
            },
        ]));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn directory_observation_start_is_additive_and_legacy_or_cached_times_remain_unknown() {
        let legacy = json!({"path":"src","mount":null,"source":"live","as_of":"2026-10-08T17:04:09.456Z",
            "entries":[],"truncated":false});
        let read: DirListing = serde_json::from_value(legacy.clone()).unwrap();
        assert_eq!(read.observed_from, None);
        assert_eq!(serde_json::to_value(read).unwrap(), legacy);
        let mut current = legacy;
        current["observed_from"] = json!("2026-10-08T17:04:05.123Z");
        let read: DirListing = serde_json::from_value(current.clone()).unwrap();
        assert!(read.observed_from.is_some_and(|start| start < read.as_of));
        assert_eq!(serde_json::to_value(read).unwrap(), current);
    }

    #[test]
    fn a_job_that_failed_says_whether_everything_it_made_was_removed() {
        let job: Job = serde_json::from_value(json!({
            "id": "0199d1a8-7f3c-7a1e-8b3a-1c2d3e4f5a6b", "kind": "thread_fork",
            "node_id": null, "environment_id": null, "provider_id": null, "batch_id": null,
            "state": "failed",
            "progress": {
                "phase": "copy", "phases": [{ "name": "copy", "weight": 100, "state": "running" }], "percent": 40,
                "files_done": 4, "files_total": 10, "bytes_done": 400, "bytes_total": null, "rate_bps": null, "eta_seconds": null, "message": null
            },
            "result": null,
            "error": { "code": "environment.unavailable", "message": "The host went away.", "phase": "copy", "undone": true },
            "log": null, "created_by": null, "created_at": "2026-10-08T17:04:05.123Z", "started_at": null, "finished_at": null
        }))
        .unwrap();
        assert_eq!(job.state, JobState::Failed);
        assert!(job.error.is_some_and(|error| error.undone));
    }

    #[test]
    fn a_snapshot_says_what_it_was_asked_to_take_and_how_many_files_could_not_be() {
        let written = json!({
            "id": "0199d1a8-7f3c-7a1e-8b3a-1c2d3e4f5a6b",
            "thread_id": "0199d1a8-7f3c-7a1e-8b3a-1c2d3e4f5a6c",
            "environment": {
                "id": "0199d1a8-7f3c-7a1e-8b3a-1c2d3e4f5a6d", "name": "Main",
                "owner": { "id": "0199d1a8-7f3c-7a1e-8b3a-1c2d3e4f5a6e", "kind": "human", "username": "bo", "display_name": "Bo", "avatar": { "text": "B", "color": 2 } },
                "address": "acme.bo.main", "ports_exposed": false, "placement": "managed", "status": "running"
            },
            "label": "Before the refactor", "kind": "manual", "storage": "blobs",
            "repository_head": null, "directory": null, "expires_at": null, "unavailable_reason": null,
            "state": "partial",
            "selection": { "include": ["src/**"], "exclude": ["target/**"] },
            "file_count": 120, "total_bytes": 4096000, "missing_count": 2, "env_generation": 3,
            "created_by": null, "created_at": "2026-10-08T17:04:05.123Z", "completed_at": "2026-10-08T17:04:09.456Z"
        });
        let snapshot: Snapshot = serde_json::from_value(written.clone()).unwrap();
        assert_eq!(snapshot.state, SnapshotState::Partial);
        assert_eq!(snapshot.missing_count, 2);
        assert_eq!(snapshot.selection.exclude, ["target/**"]);
        assert_eq!(serde_json::to_value(&snapshot).unwrap(), written);
    }

    #[test]
    fn a_file_is_a_directory_entry_with_what_is_known_of_its_content() {
        let written = json!({
            "name": "main.rs", "path": "src/main.rs", "type": "file", "size": 1204,
            "mtime": "2026-10-08T17:04:05.123Z", "mode": 420, "link_target": null, "cached": true,
            "hash": "7a1e0d9c3b5f4a2e8d6c1b0a9f8e7d6c5b4a39281706f5e4d3c2b1a09f8e7d6c",
            "media_type": "text/x-rust", "is_text": true
        });
        let stat: FileStat = serde_json::from_value(written.clone()).unwrap();
        assert_eq!(stat.entry.kind, DirEntryKind::File);
        assert!(stat.is_text && stat.hash.is_some());
        assert_eq!(serde_json::to_value(&stat).unwrap(), written);
    }

    #[test]
    fn a_search_answers_with_names_or_with_the_lines_that_hold_the_text() {
        let by_content: EnvironmentFileSearchReply = serde_json::from_value(json!({
            "matches": [{ "path": "src/lib.rs", "line": 12, "text": "fn parse()", "ranges": [[3, 8]] }],
            "truncated": false, "searched": 41
        }))
        .unwrap();
        assert!(matches!(
            by_content,
            EnvironmentFileSearchReply::Content(FileSearchContent { searched: 41, .. })
        ));
        let by_name: EnvironmentFileSearchReply = serde_json::from_value(json!({
            "entries":[], "next_cursor":null, "source":"cached", "as_of":"2026-10-08T17:04:05.000Z", "observed_from":null, "searched":0
        })).unwrap();
        assert!(
            matches!(by_name, EnvironmentFileSearchReply::Names(names) if names.entries.is_empty())
        );
        let query: EnvironmentFileSearchQuery = serde_json::from_value(
            json!({ "q": "parse", "in": "content", "glob": "*.rs", "case": true }),
        )
        .unwrap();
        assert_eq!(query.scope, Some(FileSearchIn::Content));
        assert_eq!(query.regex, None);
    }

    #[test]
    fn a_write_names_the_version_it_was_made_on_or_that_none_was_there() {
        let query: EnvironmentFileContentPutQuery = serde_json::from_value(
            json!({ "path": "notes.md", "expected_hash": EXPECTED_HASH_NONE }),
        )
        .unwrap();
        assert_eq!(query.expected_hash.as_deref(), Some("none"));
        assert_eq!(query.blob, None);
        assert!(
            serde_json::from_value::<EnvironmentFileContentPutQuery>(
                json!({ "expected_hash": "x" })
            )
            .is_err(),
            "a write names its path"
        );
    }

    #[test]
    fn a_snapshot_is_packed_as_a_zstd_tar_unless_a_zip_is_asked_for() {
        let default: SnapshotArchiveGetQuery = serde_json::from_value(json!({})).unwrap();
        assert_eq!(default.format, None);
        let zip: SnapshotArchiveGetQuery =
            serde_json::from_value(json!({ "format": "zip" })).unwrap();
        assert_eq!(zip.format, Some(SnapshotArchiveFormat::Zip));
        assert_eq!(
            serde_json::to_value(SnapshotArchiveFormat::TarZst).unwrap(),
            json!("tar.zst")
        );
    }

    #[test]
    fn an_archive_that_asks_for_a_password_is_listed_and_no_entry_is_opened() {
        let listing: ArchiveListing = serde_json::from_value(json!({
            "format": "zip", "compression": null,
            "entries": [{ "path": "docs/", "kind": "dir", "size": null, "modified_at": null }],
            "truncated": false, "encrypted": true
        }))
        .unwrap();
        assert!(listing.encrypted);
        assert_eq!(listing.entries[0].kind, ArchiveEntryKind::Dir);
    }
}
