//! Fork, switch and move plans: history up to any turn, files, the agent's notes, fidelity, estimates, options, who owns the result and who of the people on the page may go on, what is locked and what is left behind; the update plan of a provider's runtime.
//!
//! A fork leaves a thread as it is and makes a new one; a switch is the same
//! operation whose result takes the source's place. Both are planned first: a
//! [`ForkRequest`] gets a [`ForkPlan`] that says how the history travels
//! ([`HistoryReport`]), which files are copied, whose the result is, who of
//! the people on the page can go on using it, what stands still meanwhile and
//! what is left behind, with an [`Estimate`] and the blockers that stop it.
//! The plan is good for fifteen minutes and is carried out by a [`Job`].
//! Moving an environment to another host and updating the unit of an
//! environment or of a provider's runtime are planned the same way.

use crate::operations::{FacetSpec as Facet, OperationSpec as Op, TargetResolver as Target};
use orch_access_contract::key_scope::KeyAction::{Manage, Read};
use orch_access_contract::key_scope::KeyTargetKind::Object;
use orch_access_contract::permissions::ObjectKind as K;

use std::collections::BTreeMap;

use orch_types::{Id, Json, Time};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::access::{AccessSummary, Dependency, Holder, MissingAccess, ThreadAccess};
use crate::binding::{ArrangementType, HostRef, Isolation};
use crate::nodes::{EnvironmentRef, NodeRef};
use crate::routes::Access::Rule;
use crate::threads::{AgentRef, ProviderRef};
use crate::users::UserRef;

/// How long a plan stays good, in minutes; a later request to carry it out is
/// refused as out of date.
pub const PREFLIGHT_VALID_MINUTES: i64 = 15;
/// How well a history that was taken over was kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Fidelity {
    /// All of it, as it was.
    Lossless,
    /// Its structure, converted.
    Structured,
    /// A summary written for the new agent.
    Summary,
}

/// What became of the items of one kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ReportKind {
    /// Kept as they were.
    pub kept: i64,
    /// Converted.
    pub converted: i64,
    /// Dropped.
    pub dropped: i64,
}

/// Items of one kind that were dropped, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ReportDropped {
    /// The kind.
    pub kind: String,
    /// How many.
    pub count: i64,
    /// Why.
    pub reason: String,
}

/// What was kept, converted and dropped when a history travelled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HistoryReport {
    /// Actual bounded handoff observations, independent of estimated history and transcript coverage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff: Option<Box<crate::summary_facts::HandoffResult>>,
    /// How well it was kept.
    pub fidelity: Fidelity,
    /// How many items there were.
    pub items_total: i64,
    /// What became of the items of each kind.
    pub by_kind: BTreeMap<String, ReportKind>,
    /// What was dropped, and why.
    pub dropped: Vec<ReportDropped>,
    /// Anything the reader should know.
    pub warnings: Vec<String>,
}

/// How an estimate was arrived at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EstimateBasis {
    /// From what this system measured before.
    Measured,
    /// From a guess.
    Assumed,
}

/// How long something takes, as a range.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Estimate {
    /// At the least.
    pub seconds_low: i64,
    /// At the most.
    pub seconds_high: i64,
    /// What it rests on.
    pub basis: EstimateBasis,
}

/// How paths change when a workspace moves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PathMap {
    /// The root before.
    pub from: String,
    /// The root after.
    pub to: String,
}

/// What a fork is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ForkResult {
    /// A thread of its own.
    New,
    /// This thread goes on as the result: a switch.
    Replace,
}

/// How much of the history goes along.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HistoryMode {
    /// All of it.
    All,
    /// A range of turns.
    Range,
    /// A summary written for the new agent.
    Summary,
    /// Nothing: a fresh thread that only shares the binding or the files.
    #[serde(rename = "none")]
    Nothing,
}

/// The history a fork or a switch takes along.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ForkHistory {
    /// How much.
    pub mode: HistoryMode,
    /// For a range: the first turn, by number; the first turn when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_turn: Option<i64>,
    /// For a range: the last turn; the last completed turn when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_turn: Option<i64>,
}

/// What the result runs on; each member left out stays as it is on the source.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ForkTo {
    /// The provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<Id>,
    /// The agent profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<Id>,
    /// The model, by its routing name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The effort.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// How the agent is placed. What carries out its tool calls is not asked for: the environment
    /// it lands in decides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arrangement: Option<ArrangementType>,
    /// The model pool the result keeps instead of one model; the provider and the model above are the member it
    /// begins on. A switch that names a model and no pool lets go of the pool the thread had.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool_id: Option<Id>,
}

/// What to do about a turn that is running when the change is confirmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ActiveTurn {
    /// Wait for it.
    Wait,
    /// Interrupt it.
    Interrupt,
}

/// The parameters of a change; each one left out takes its setting.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChangeOptions {
    /// How to treat a turn that is under way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_turn: Option<ActiveTurn>,
    /// With waiting: how long to wait before giving up with nothing changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_minutes: Option<i64>,
    /// How long the health checks may take.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify_timeout_secs: Option<i64>,
    /// Keep what is left behind rather than scheduling it for removal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_previous: Option<bool>,
    /// For a switch out of an environment that others stay in: end this
    /// thread's processes there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_processes: Option<bool>,
}

/// The values of a change that will apply: the request's, else the settings'.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AppliedChangeOptions {
    /// How to treat a turn that is under way.
    pub active_turn: ActiveTurn,
    /// How long to wait for it.
    pub wait_minutes: i64,
    /// How long the health checks may take.
    pub verify_timeout_secs: i64,
    /// Whether what is left behind is kept.
    pub keep_previous: bool,
    /// Whether this thread's processes are ended.
    pub stop_processes: bool,
}

/// Which files go along.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum FileSelection {
    /// All of them.
    All,
    /// None.
    #[serde(rename = "none")]
    Nothing,
    /// Those that match.
    Selection {
        /// Patterns of what to take.
        include: Vec<String>,
        /// Patterns of what to leave out of that.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exclude: Option<Vec<String>>,
    },
}

/// A new environment for a fork or a switch: made now, owned by the caller.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ForkNewEnvironment {
    /// Its name, unique among the caller's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The place whose settings it takes: a topic, a project or an org.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_node_id: Option<Id>,
    /// The template; what its home resolves when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template_id: Option<Id>,
    /// A canonical host or host-pool target; omission inherits its home and `null` explicitly
    /// chooses Most room. The ordinary plan retains the actual admitted placement separately.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::common::absent_or_null"
    )]
    #[schemars(with = "Option<orch_provider_contract::pools::Target>")]
    pub host_id: Option<Option<orch_provider_contract::pools::Target>>,
    /// Values of its own for the keys whose scope is environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<Json>,
    /// Who may use it; by its home's defaults when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<crate::binding::NewEnvironmentAccess>,
    /// Which of the source's files it starts with; all when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<FileSelection>,
    /// Whether the home directory goes along; no when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<bool>,
    /// Whether what was written in private views goes along; yes when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private_views: Option<bool>,
}

/// Where the result of a fork or a switch goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged, deny_unknown_fields)]
pub enum ForkEnvironment {
    /// Stay in the source's environment and directory; files are shared and not copied.
    Same {
        /// Always true.
        same: bool,
    },
    /// A different environment that the caller manages, used as it stands.
    Existing {
        /// The environment.
        #[serde(rename = "use")]
        environment_id: Id,
        /// Which files go along; all when left out.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        files: Option<FileSelection>,
    },
    /// An environment made now, which is its maker's.
    New {
        /// What to make.
        new: Box<ForkNewEnvironment>,
    },
}

/// What a person asks for when they want a fork or a switch: one shape serves both.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ForkRequest {
    /// A thread of its own, or this thread as the result.
    pub result: ForkResult,
    /// For a new thread: the topic it is made in; the source's when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic_id: Option<Id>,
    /// For a new thread: its name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// For a new thread: the page it starts with; the source's page, carried
    /// over, when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<ThreadAccess>,
    /// For a new thread: its confirmed initial agent contribution, or the destination's creation
    /// preset when omitted. A switch keeps its existing contributions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_access: Option<crate::nodes::AgentAccessChoice>,
    /// How much of the history; all of it when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history: Option<ForkHistory>,
    /// What it runs on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<ForkTo>,
    /// Where it goes; the source's environment when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<ForkEnvironment>,
    /// An own worktree on a new branch, for a new thread in the same environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<crate::source::WorktreeChoice>,
    /// Complete saved files at the chosen conversation point, copied into an unused directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files_at: Option<ForkFilesAt>,
    /// Used when the directory differs: whether the agent's own notes are carried over. They are by
    /// default in a switch, and in a fork that takes history; a fork without history leaves them
    /// behind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<bool>,
    /// The thread's directory relative to the target workspace. Omission keeps its current
    /// relative directory; an empty string selects the workspace root, including on a machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory: Option<String>,
    /// Where the agent starts in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// What to do about a turn that is running, and the rest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<ChangeOptions>,
    /// What becomes of each mount in a new environment; each one left out takes its manager's default. An
    /// environment that is used as it stands keeps its mounts as they are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mounts: Option<Vec<MountChoice>>,
    /// Compare attached read-only synced locations with their source now; omitted or false reads no contents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_fingerprints: Option<bool>,
    /// Identifies one explicit content check across its live progress and subsequent replans.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint_request_id: Option<Id>,
}

/// Where a copy goes when the target machine's location for the mount holds data already.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CopyInto {
    /// Into that location; what it holds is kept aside until somebody purges it.
    Replace,
    /// Into a new location, which becomes the machine's; the previous one is kept aside until somebody purges it.
    NewLocation,
}

/// What a request asks of one mount when its environment goes to another machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MountChoice {
    /// The mount.
    pub mount_id: Id,
    /// What becomes of it.
    pub fate: MountFate,
    /// For a copy into a location that holds data: replace that data, or copy into a new location.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub into: Option<CopyInto>,
}

/// The recorded state explicitly chosen for the fork's files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ForkFilesAt {
    /// The complete saved state in its owning environment.
    pub snapshot_id: Id,
}

/// An own-worktree base resolved before a fork starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ForkPlanWorktree {
    /// The new directory, branch and source choice.
    pub choice: crate::source::WorktreeChoice,
    /// The resolved base commit.
    pub base_commit: String,
    /// Whether included saved file changes are carried.
    pub changes_carried: bool,
}

/// Carries out a plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ForkCreateBody {
    /// Explicit notification choice for operations that provide an affected-audience plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notify: Option<bool>,
    /// The plan, as it was answered.
    pub preflight_id: Id,
    /// Options that differ from the plan's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<ChangeOptions>,
}

/// Optional notices when a reviewed runtime update interrupts other people's work.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateConfirmQuery {
    /// Send one notice per affected person for this operation; true when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notify: Option<bool>,
}

/// The current audience of an update, without naming people in hidden threads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct UpdateAudience {
    /// Distinct visible people, excluding the person making the plan.
    pub people: Vec<crate::users::UserRef>,
    /// Additional affected people whose thread the reader may not view.
    pub hidden: i64,
}

/// Plans a switch of several threads at once. Exactly one of `thread_ids` and
/// `all_of_environment`, `all_of_provider` or `all_of_agent` is given.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ForkBatchPreflightBody {
    /// The threads, within the resolved system batch setting, each switched in place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_ids: Option<Vec<Id>>,
    /// Every thread of an environment that the caller manages, including those they cannot see. It
    /// goes with `environment` alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all_of_environment: Option<Id>,
    /// Threads bound to this provider that the caller may switch. Others are counted as skipped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all_of_provider: Option<Id>,
    /// Threads bound to this profile that the caller may switch. Others are counted as skipped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all_of_agent: Option<Id>,
    /// Narrows all_of_provider to one model membership at that source provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_model_id: Option<Id>,
    /// What they run on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<ForkTo>,
    /// Where they go; a new environment is made once for all of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<ForkEnvironment>,
    /// What to do about turns that are running, and the rest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<ChangeOptions>,
}

pub use crate::environment::{
    Amounts, EnvironmentReason, HostReason, HostStorage, HostWarning, PendingUpdate, Place,
    PlaceEnvironment, PlaceEnvironments, PlaceFacts, PlaceHost, PlaceMount, PlaceUsed, UpdateWhat,
    WhenFull,
};
pub use crate::mounts::{MountDataKind, MountFate, MountRef};

/// How the history of the source travels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HistoryMethod {
    /// The same session goes on.
    SameSession,
    /// The harness forks its own session.
    NativeFork,
    /// The harness's session is carried over to the other.
    NativeTransplant,
    /// The history is converted into a neutral form and imported.
    NeutralImport,
    /// The full conversation is a file the new agent reads, without a model summary.
    FileHandoff,
    /// A summary is handed to the new agent.
    SummaryHandoff,
    /// Nothing travels.
    #[serde(rename = "none")]
    Nothing,
}

/// Where the files of a plan are read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FilesSource {
    /// From the environment itself.
    Live,
    /// From what was cached when it was last reachable.
    Cached,
}

/// Files that cannot be copied: the machine is offline and they are not cached.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FilesMissing {
    /// How many.
    pub count: i64,
    /// How many bytes, where known.
    pub bytes: Option<i64>,
    /// A few of their paths.
    pub sample: Vec<String>,
}

/// The home directory that goes along.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Measurement {
    /// This reference's native cache assessment and observer grace, when captured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<MeasurementTiming>,
    /// The background job counting this data; its ordinary live feed carries the counts.
    pub job_id: Id,
    /// When the complete count was taken; null while counting.
    pub measured_at: Option<Time>,
}

/// A native assessment of one count's reuse and actual observer-cancellation wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MeasurementTiming {
    /// Reuse boundary under the policy actually assessed; pending and inapplicable remain distinct.
    pub cache_valid_until: crate::workspace::JobWaitTime,
    /// The actual retained grace while work is active; completion makes it inapplicable.
    pub observer_grace_until: crate::workspace::JobWaitTime,
    /// When the native supplier made this assessment.
    pub assessed_at: Time,
    /// The captured cache policy and revision.
    pub cache_policy: Option<crate::workspace::JobWorkPolicy>,
    /// The captured observer-grace policy and revision.
    pub observer_policy: Option<crate::workspace::JobWorkPolicy>,
}

/// The home directory that goes along.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FilesHome {
    /// The reusable background measurement, when requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measurement: Option<Measurement>,
    /// Whether the old host measured this whole volume; an unavailable measurement blocks confirmation.
    #[serde(default)]
    pub measured: bool,
    /// How many files.
    pub file_count: i64,
    /// How many bytes.
    pub total_bytes: i64,
}

/// What was written in a private view of a mount, and whether it goes along.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PrivateViewPlan {
    /// The reusable background measurement, when requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measurement: Option<Measurement>,
    /// The mount.
    pub mount: MountRef,
    /// Whether the old host measured the whole owned layer; false counts must not be shown as an empty layer.
    #[serde(default)]
    pub measured: bool,
    /// How many files.
    pub file_count: i64,
    /// How many bytes.
    pub total_bytes: i64,
    /// Whether it is carried.
    pub carried: bool,
    /// Why the target does not carry it; null when it is carried.
    pub left_because: Option<PrivateViewLeftBecause>,
}

/// Why an environment's private mount changes do not travel to the target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PrivateViewLeftBecause {
    /// The person chose to leave the changes behind.
    Asked,
    /// The target has no location for the mount.
    NoLocation,
    /// The target attaches the mount in another mode.
    OtherMode,
    /// The target cannot make a private view.
    NoPrivateViews,
}

/// The files a plan copies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FilesPlan {
    /// Source policy chosen by this actual workspace read/copy operation; absent for an unreported old plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_policy: Option<crate::workspace::FileSourcePolicy>,
    /// Whole-root policy of an actually measured home copy, separate from workspace exclusions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_policy: Option<crate::workspace::FileSourcePolicy>,
    /// Whole-root policy of an actually measured recorded-data copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_states_policy: Option<crate::workspace::FileSourcePolicy>,
    /// Owned installed-file layers carried by an environment move; the full archive also includes its base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept_image_bytes: Option<i64>,
    /// Where they are read from.
    pub source: FilesSource,
    /// As of when, for cached files.
    pub source_as_of: Time,
    /// How many files.
    pub file_count: i64,
    /// How many bytes.
    pub total_bytes: i64,
    /// How many bytes go up to the server.
    pub bytes_to_upload: i64,
    /// How many bytes go down to the target.
    pub bytes_to_download: i64,
    /// What cannot be copied.
    pub missing: FilesMissing,
    /// How paths change.
    pub path_map: PathMap,
    /// The home directory, if it goes along.
    pub home: Option<FilesHome>,
    /// The mandatory owned file-state store on a whole-environment move; null for an ordinary file copy.
    #[serde(default)]
    pub file_states: Option<FilesPlanFileStates>,
    /// The private views of mounts.
    pub private_views: Vec<PrivateViewPlan>,
}

/// Persistent recorded-state data measured before a whole-environment move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FilesPlanFileStates {
    /// The reusable background measurement, when requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measurement: Option<Measurement>,
    /// Saved root metadata records.
    pub roots: i64,
    /// Owned immutable Git objects.
    pub objects: i64,
    /// Bytes carried independently of the choice for other home contents.
    pub total_bytes: i64,
    /// Restore, worktree, publication and materialization journals.
    pub journals: i64,
    /// Whether all persistent parts were measured.
    pub complete: bool,
}

impl From<orch_driver_contract::volumes::FileStatesMeasure> for FilesPlanFileStates {
    fn from(value: orch_driver_contract::volumes::FileStatesMeasure) -> Self {
        Self {
            measurement: None,
            roots: value.roots,
            objects: value.objects,
            total_bytes: value.total_bytes,
            journals: value.journals,
            complete: value.complete,
        }
    }
}

/// What a plan does with a mount.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MountAction {
    /// The mount stays attached.
    Keep,
    /// The mount is detached.
    Detach,
    /// The mount is newly attached.
    Attach,
}

/// What a plan does with one mount.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlanMount {
    /// The mount.
    pub mount: MountRef,
    /// What happens to it.
    pub action: MountAction,
    /// Where it will be, when it is kept or attached.
    pub path: Option<String>,
    /// The mode on the target; null when detached.
    pub mode: Option<crate::mounts::MountMode>,
    /// Why it is detached; null when kept or attached.
    pub detached_because: Option<MountDetachedBecause>,
    /// What becomes of it: what the request chose, else its manager's default where that can be done here.
    pub fate: MountFate,
    /// What its manager has plans preselect.
    pub default_fate: MountFate,
    /// What may be chosen for it in this plan, in the order they are offered. Only `as_is` where the result stays
    /// in an environment that is used as it stands.
    pub fates: Vec<MountFate>,
    /// Why its data cannot be copied to the target; null when it can.
    pub copy_unavailable: Option<CopyUnavailable>,
    /// The copy, when its fate is `copy`.
    pub copy: Option<PlanMountCopy>,
    /// What the data of its location on the source machine is, as its managers say; null when nobody said.
    pub data_kind: Option<MountDataKind>,
    /// Whether both locations can be compared and the target is an attached read-only synced copy.
    #[serde(default)]
    pub fingerprints_available: bool,
    /// The requested point-in-time comparison; null until checked, or when not applicable.
    pub fingerprints: Option<PlanMountFingerprints>,
    /// The background read requested by Check, retained for its live progress and cancellation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint_measurement: Option<Measurement>,
}

/// A comparison of a mount's source and target content at the stated time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlanMountFingerprints {
    /// When both locations finished being read, from the server's clock.
    pub checked_at: Time,
    /// Whether their content fingerprints are equal.
    pub matches: bool,
}

/// Why a mount's data cannot be copied to a plan's target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CopyUnavailable {
    /// The result stays in an environment that is used as it stands; its mounts are not changed.
    Unchanged,
    /// The target is the machine the data is on.
    SameMachine,
    /// The source environment does not have it attached, so there is nothing to read.
    NotAttached,
    /// The source or the target cannot read or write a whole location: it is not a host, or its driver cannot
    /// copy whole volumes there.
    Unsupported,
}

/// What a copy carries to the target machine, and where it lands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlanMountCopy {
    /// The reusable source measurement, when requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measurement: Option<Measurement>,
    /// Whether the source location was measured whole; an unmeasured copy cannot be confirmed.
    pub measured: bool,
    /// How many files it copies.
    pub file_count: i64,
    /// How many bytes.
    pub total_bytes: i64,
    /// The location it lands in.
    pub location: PlanCopyLocation,
    /// What the target machine's location holds now, when it holds anything; `into` is then required.
    pub holds: Option<PlanCopyHolds>,
    /// What the request chose for the data that is there.
    pub into: Option<CopyInto>,
    /// Whether the copy may replace what is there: not where that is a directory Orch did not make, nor while an
    /// environment on that machine has it attached.
    pub replace: bool,
}

/// The location a copy lands in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlanCopyLocation {
    /// True when the copy makes it: a volume with a name of that machine's own; false for the machine's location.
    pub made: bool,
    /// A directory or a volume.
    pub kind: crate::mounts::MountLocationKind,
    /// The volume's name, or the directory; null unless the caller may change the machine's locations.
    pub source: Option<String>,
    /// For a volume, the host's storage it is on; null for its default.
    pub storage: Option<String>,
}

/// What the target machine's location of a mount holds before a copy lands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlanCopyHolds {
    /// The reusable target measurement, when requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measurement: Option<Measurement>,
    /// Whether it was measured whole; when it was not, the counts are what is known.
    pub measured: bool,
    /// How many files.
    pub file_count: i64,
    /// How many bytes.
    pub total_bytes: i64,
}

/// Why a plan leaves a mount detached on its target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MountDetachedBecause {
    /// The request detaches it.
    Asked,
    /// The target machine has no location for the mount.
    NoLocation,
    /// The target driver does not attach it.
    Driver,
    /// The target machine's policy refuses it.
    Refused,
}

/// What becomes of an MCP server when its environment goes elsewhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum McpFate {
    /// It is there on both sides.
    Kept,
    /// It is not there on the target: imported from the source machine's harness configuration, the source
    /// environment's own, or not switched on there.
    Lost,
    /// It is switched on there and cannot start; `reason` says why.
    Unavailable,
    /// It is there only on the target.
    New,
}

/// One MCP server of a plan's source or target environment, and what it becomes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlanMcpServer {
    /// The server's identifier.
    pub id: Id,
    /// Its name, as the harness sees it.
    pub name: String,
    /// Whether it is the source environment's own.
    pub own: bool,
    /// Whether it was imported from a machine's harness configuration.
    pub imported: bool,
    /// What it becomes.
    pub fate: McpFate,
    /// Why it is lost or unavailable, in words; null when it is kept or new.
    pub reason: Option<String>,
    /// Stable catalogue reason; a native explanation is kept in reason as optional detail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<crate::environment::McpReasonCode>,
}

/// Whether the agent's notes travel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ForkPlanMemory {
    /// The conditional reviewed rule, rather than proof of a copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal: Option<MemoryProposal>,
    /// Whether they are asked to go along.
    pub carried: bool,
    /// How many source files were actually measured; null when not measured.
    pub files: Option<i64>,
    /// How many source bytes were actually measured; null when not measured.
    pub bytes: Option<i64>,
}

/// What a reviewed change proposes for the source's agent notes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemoryProposedFate {
    /// The same environment and directory remain shared.
    Shared,
    /// A native conditional copy keeps any target that appears meanwhile.
    CopyIfAbsent,
    /// The requested history/notes choice leaves source notes behind.
    NotCarried,
    /// The source has agent memory switched off; files follow the ordinary file selection.
    Off,
}

/// Directory facts from the already admitted original file plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MemoryProposal {
    /// Source-relative note directory, or null when its name is withheld.
    pub source_directory: Option<String>,
    /// Target-relative note directory, or null when its name is withheld.
    pub target_directory: Option<String>,
    /// The reviewed conditional fate.
    pub proposed_fate: MemoryProposedFate,
    /// The metadata revision actually observed, never a claim that the physical directory is absent.
    pub observed_target_revision: Option<orch_types::Revision>,
}

/// The actual native notes decision, independent of a later preview or setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemoryFate {
    /// The selected directory stays shared.
    Shared,
    /// The complete notes directory was published.
    Copied,
    /// The native target directory won and was kept unchanged.
    TargetKept,
    /// Source notes were not copied.
    NotCarried,
    /// Source memory was off; the ordinary file rule applied.
    Off,
}

/// A retained outcome, captured by the native decision rather than the current plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MemoryOutcome {
    /// What actually happened.
    pub fate: MemoryFate,
    /// When that decision was recorded.
    pub at: Time,
    /// Uncertain work in a private stage was preserved instead of being deleted.
    pub cleanup_pending: bool,
}

/// The actual execution program of the source, with only resources it really binds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ForkPlanFrom {
    /// A native agent profile and its provider, optionally placed in an environment.
    Agent {
        /// The actual agent profile.
        agent: Box<AgentRef>,
        /// The actual provider.
        provider: ProviderRef,
        /// The actual environment, when the source has one.
        environment: Option<Box<EnvironmentRef>>,
    },
    /// A built-in control-plane program with its actual API provider and model.
    Program {
        /// The compiled program and its fixed knowledge domain.
        program: crate::threads::BuiltinThreadProgram,
        /// The provider that supplied the selected execution.
        provider: ProviderRef,
        /// The model that supplied the selected execution.
        model: String,
    },
}

impl ForkPlanFrom {
    /// The source profile exists only for native execution.
    #[must_use]
    pub fn agent(&self) -> Option<&AgentRef> {
        match self {
            Self::Agent { agent, .. } => Some(agent.as_ref()),
            Self::Program { .. } => None,
        }
    }
    /// Both execution shapes retain their actual provider.
    #[must_use]
    pub const fn provider(&self) -> &ProviderRef {
        match self {
            Self::Agent { provider, .. } | Self::Program { provider, .. } => provider,
        }
    }
    /// A built-in program supplies no source filesystem.
    #[must_use]
    pub fn environment(&self) -> Option<&EnvironmentRef> {
        match self {
            Self::Agent { environment, .. } => environment.as_deref(),
            Self::Program { .. } => None,
        }
    }
}

/// An environment to be made, and where.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PlannedEnvironment {
    /// Its name.
    pub name: String,
    /// Where it would be made.
    pub place: Place,
}

/// The environment the result goes to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
#[expect(
    clippy::large_enum_variant,
    reason = "a plan is built once to be written; boxing the environment to be made would put a layer in every use"
)]
pub enum ForkPlanTarget {
    /// One that exists.
    Existing(EnvironmentRef),
    /// One to be made, which is the caller's.
    Made {
        /// What and where.
        new: PlannedEnvironment,
    },
}

/// What the result will run on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ForkPlanTo {
    /// The agent profile.
    pub agent: AgentRef,
    /// The provider.
    pub provider: ProviderRef,
    /// The model, by its routing name.
    pub model: String,
    /// The effort.
    pub effort: Option<String>,
    /// The approval mode the confirmed target will use, by its settings identifier.
    /// Older saved plans may omit this choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_mode: Option<String>,
    /// How the agent is placed.
    pub arrangement: ArrangementType,
    /// What that amounts to there.
    pub isolation: Isolation,
    /// Whether the arrangement and what it amounts to are predicted from the template of an environment that is
    /// not made yet: what it actually offers is checked before anything is committed, and a plan it cannot hold
    /// stops there with nothing left behind.
    pub predicted: bool,
    /// The environment.
    pub environment: ForkPlanTarget,
    /// The directory there.
    pub directory: String,
}

/// What a summary of the conversation will send to the summary model, and what that comes to, before it is confirmed.
/// Every figure is an estimate: the conversation is cut to the share of the model's window and is not written yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HistorySummaryEstimate {
    /// Whether a summary can be made here: a summary model is chosen for the place.
    pub available: bool,
    /// The summary model's window in tokens; `null` where its entry does not say.
    pub window: Option<i64>,
    /// The share of the window that is sent at most, in percent (`summary.handoff_input_share`).
    pub share: i64,
    /// About how many tokens are sent: the newest turns in brief and the older ones as one line each, never more than
    /// the share.
    pub input_tokens: i64,
    /// About how many tokens come back, at most.
    pub output_tokens: i64,
    /// About what the call costs, in the place's credits, as a decimal string; `null` where no rate names the model.
    pub credits: Option<String>,
}

/// How the history travels in a plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ForkPlanHistory {
    /// Native ordinal bounds selected by this proposal, never a loaded-page index.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_range: Option<HistoryTurnRange>,
    /// The actual computed allowance basis used by the proposed transport.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_allowance: Option<HistoryContextAllowance>,
    /// The target build whose check disabled native import; Carry uses the remaining method.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_import_unavailable: Option<crate::admin::RunningHarnessBuild>,
    /// How much of it.
    pub mode: HistoryMode,
    /// How many turns.
    pub turns: i64,
    /// How it travels.
    pub method: HistoryMethod,
    /// Whether the source harness can export its native session now.
    pub source_available: bool,
    /// What is kept, converted and dropped.
    pub report: HistoryReport,
    /// How big the archive of it is, where there is one.
    pub archive_bytes: Option<i64>,
    /// For a summary: what it will send to the summary model and cost.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<HistorySummaryEstimate>,
}

/// Inclusive ordinals in the source conversation's native view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HistoryTurnRange {
    /// The first selected ordinal.
    pub from: i64,
    /// The last selected ordinal.
    pub through: i64,
}

/// The actual input used to calculate the carried context, independent of the transcript.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HistoryAllowanceSource {
    /// The target model's declared window and the resolved carry share.
    DeclaredModelWindow,
    /// The target model did not declare a window; the existing brief fallback applies.
    UnknownModelWindow,
    /// A native session owns its own context management.
    NativeSession,
    /// A real summary, rather than literal carried turns.
    Summary,
    /// No summary was produced; brief turns accompany the transcript.
    SummaryFallback,
    /// No history is requested.
    Nothing,
}

/// A proposal or captured attempt's context allowance, not its measured token usage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HistoryContextAllowance {
    /// The resolved percentage actually used; null where no model-window share applies.
    pub share: Option<i64>,
    /// The resulting token allowance; null when the window is unknown or the transport does not use it.
    pub tokens: Option<i64>,
    /// The native calculation or fallback that supplied this allowance.
    pub source: HistoryAllowanceSource,
    /// The captured policy layer, when a carry-share setting was used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setting_scope: Option<crate::settings::SettingScope>,
}

/// How source turns are represented in the new agent's context.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HistoryContextForm {
    /// The harness receives native session history.
    Native,
    /// Literal recorded text is carried.
    Verbatim,
    /// The selected turns are carried in brief.
    Brief,
    /// A model's fallible summary is carried instead of literal turns.
    Summary,
    /// No source history is carried.
    Nothing,
}

/// The separate transcript file's actual delivery, never inferred from context coverage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HistoryTranscriptCoverage {
    /// The complete selected transcript was delivered.
    Complete,
    /// Only part of the selected transcript was delivered.
    Partial,
    /// This transport needs no separate transcript file; the readable conversation remains retained.
    NotApplicable,
    /// No delivery coverage was captured.
    Unreported,
}

/// A history transport's actual outcome, retained with its opened session rather than today's policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HistoryCoverage {
    /// The transport that actually succeeded.
    pub method: HistoryMethod,
    /// The confirmed native selection bounds.
    pub selected_range: Option<HistoryTurnRange>,
    /// Exact ordinals represented in context; summary form has no literal turn ranges.
    pub actual_ranges: Vec<HistoryTurnRange>,
    /// A carried turn cut by the actual byte budget, when any.
    pub partial_turn: Option<i64>,
    /// Selected turns before this ordinal were not included in context.
    pub omitted_prefix: Option<i64>,
    /// Native, literal, brief, derived or absent context.
    pub context_form: HistoryContextForm,
    /// What happened to the separate transcript file.
    pub transcript_coverage: HistoryTranscriptCoverage,
    /// The actual allowance in force for this transport.
    pub context_allowance: HistoryContextAllowance,
    /// When the successful transport was recorded.
    pub at: Time,
}

/// A permission whose holders differ on the result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ForkPlanDifference {
    /// The permission.
    pub permission: String,
    /// Who held it.
    pub before: Vec<Holder>,
    /// Who would.
    pub after: Vec<Holder>,
}

/// The page the result will have.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ForkPlanAccess {
    /// The page in three lines.
    pub summary: AccessSummary,
    /// Which of the defaults the result's agent, files and terminal rows follow there.
    pub profile: crate::access::PageProfile,
    /// For a fork: only what the rows that follow the defaults would give in another topic, and
    /// whatever the request itself changes. For a switch: what the inherited part gains or loses
    /// when the thread goes from a managed environment to a person's machine or back. Empty when
    /// nothing differs.
    pub differs: Vec<ForkPlanDifference>,
}

/// Whose the result is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ForkPlanOwner {
    /// For a switch, the first owner before; `null` for a fork.
    pub before: Option<UserRef>,
    /// The first owner after: for a switch the same, for a fork the caller alone.
    pub after: UserRef,
}

/// What happens to the environment left behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LeftAction {
    /// Its removal is scheduled when the job commits.
    Remove,
    /// The request said to keep it.
    Keep,
    /// Other threads stay in it.
    InUse,
    /// The caller is not allowed to remove it, or it is only a directory on a machine.
    NotRemovable,
}

/// The environment a switch leaves, and what becomes of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LeftEnvironment {
    /// The environment.
    pub environment: EnvironmentRef,
    /// What becomes of it.
    pub action: LeftAction,
    /// How many of this thread's processes there are, ended unless told otherwise.
    pub processes: i64,
}

/// What a switch leaves behind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ForkPlanLeaves {
    /// Whether an old session is closed.
    pub session: bool,
    /// The old environment, if it is one.
    pub environment: Option<LeftEnvironment>,
}

/// Something that stops a plan from being carried out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlanBlocker {
    /// A stable code.
    pub code: String,
    /// What is wrong, in a sentence.
    pub message: String,
    /// What the caller lacks, where that is the reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing: Option<Vec<MissingAccess>>,
}

/// What a fork or a switch would do, before anything does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ForkPlan {
    /// The plan's identifier, which carries it out.
    pub preflight_id: Id,
    /// When it goes out of date.
    pub expires_at: Time,
    /// The thread it is made from.
    pub source: NodeRef,
    /// A thread of its own, or a switch.
    pub result: ForkResult,
    /// What the source runs on now.
    pub from: ForkPlanFrom,
    /// What the result will run on.
    pub to: ForkPlanTo,
    /// How the history travels.
    pub history: ForkPlanHistory,
    /// The files copied; `null` when the environment is shared or used as it
    /// is and nothing is copied.
    pub files: Option<FilesPlan>,
    /// The own-worktree choice, when the files and index are independent.
    #[serde(default)]
    pub worktree: Option<ForkPlanWorktree>,
    /// The exact saved files explicitly chosen, with their original availability and expiry.
    #[serde(default)]
    pub files_at: Option<crate::workspace::Snapshot>,
    /// Whether the agent's notes of the source directory go along; `null` when
    /// the directory is the same or has none.
    pub memory: Option<ForkPlanMemory>,
    /// What happens to each mount.
    pub mounts: Vec<PlanMount>,
    /// What becomes of each MCP server of the source's environment and of the target's.
    pub mcp: Vec<PlanMcpServer>,
    /// The values that will apply.
    pub options: AppliedChangeOptions,
    /// The page the result will have.
    pub access: ForkPlanAccess,
    /// Initial agent gift bounds for a new thread's actual prospective human page.
    /// Absent for a switch, an older saved plan or an unadmitted copied page;
    /// never inferred from the parent summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_access: Option<crate::nodes::AgentAccessAvailability>,
    /// Whose the result is.
    pub owner: ForkPlanOwner,
    /// What the result needs on its new side to be talked to, and whether the people on its page
    /// have it: the model on the target provider, for instance. The wizard offers to add it in the
    /// same step.
    pub depends: Vec<Dependency>,
    /// The threads that stand still from confirmation on; none for a fork.
    pub locks: Vec<NodeRef>,
    /// For a switch: what is left behind.
    pub leaves: Option<ForkPlanLeaves>,
    /// The time it takes, and for a switch the time the thread stands still.
    pub estimate: Estimate,
    /// Whether a turn is running at this moment; it is waited for or interrupted according to the
    /// options.
    pub turn_running: bool,
    /// What stops it; when there is any, it cannot be carried out.
    pub blockers: Vec<PlanBlocker>,
}

/// Why a thread was left out of a batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    /// The caller may not switch it.
    NoPermission,
    /// It is archived.
    Archived,
    /// There is no such thread.
    NotFound,
}

/// A thread left out of a batch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ForkSkipped {
    /// The thread.
    pub thread: NodeRef,
    /// Why.
    pub reason: SkipReason,
}

/// What a batch switches the threads to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ForkBatchTarget {
    /// The provider.
    pub provider: Option<ProviderRef>,
    /// The agent profile.
    pub agent: Option<AgentRef>,
    /// The model.
    pub model: Option<String>,
    /// The effort.
    pub effort: Option<String>,
}

/// Several threads switched together.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ForkBatchPlan {
    /// The explicit reviewed notification choice for the whole batch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notification: Option<crate::loss::OperationNotificationPlan>,
    /// The plan's identifier, which carries it out.
    pub preflight_id: Id,
    /// When it goes out of date.
    pub expires_at: Time,
    /// What they are switched to.
    pub to: ForkBatchTarget,
    /// One plan for every thread the caller may switch, each carrying its own blockers. With
    /// `all_of_environment`, threads the caller cannot see are planned as well: their `source` is
    /// redacted and their plan says only where they go.
    pub plans: Vec<ForkPlan>,
    /// Threads left out.
    pub skipped: Vec<ForkSkipped>,
    /// How many plans have no blockers.
    pub executable: i64,
    /// The values that will apply.
    pub options: AppliedChangeOptions,
    /// How long it takes.
    pub estimate: Estimate,
    /// How many turns are running.
    pub turns_running: i64,
}

pub use crate::workspace::{Job, JobError, JobPhase, JobProgress, PhaseState};

/// One job of a batch, with the thread it is for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ForkBatchJob {
    /// The thread.
    pub thread: NodeRef,
    /// Its job.
    pub job: Job,
}

/// How many jobs of a batch are in each state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ForkBatchCounts {
    /// Waiting for their turn.
    pub queued: i64,
    /// Under way.
    pub running: i64,
    /// Finished well.
    pub succeeded: i64,
    /// Failed.
    pub failed: i64,
    /// Stopped.
    pub cancelled: i64,
}

/// A batch of switches being carried out, one job for each plan without blockers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ForkBatch {
    /// The batch.
    pub batch_id: Id,
    /// The jobs, for the threads the caller may view.
    pub jobs: Vec<ForkBatchJob>,
    /// How far the batch has come.
    pub percent: u32,
    /// Jobs belonging to threads the caller may not view; they are counted but not listed.
    pub hidden: i64,
    /// How many jobs are in each state.
    pub counts: ForkBatchCounts,
}

/// Only the cancellation outcomes produced by this request; existing job content needs Read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ForkBatchCancelReceipt {
    pub projection: crate::common::ReceiptProjection,
    pub batch_id: Id,
    /// Queued jobs that this request ended.
    pub cancelled: Vec<Id>,
    /// Running jobs whose cancellation request was accepted.
    pub requested: Vec<Id>,
    /// False if authority closed after earlier members had already committed.
    pub complete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum ForkBatchCancelResponse {
    Receipt(ForkBatchCancelReceipt),
    Full(Box<ForkBatch>),
}

/// What the thread of a moved environment does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MoveThreadAction {
    /// It goes on as it is.
    Continue,
    /// Its history is imported again on the other side.
    Reimport,
    /// It stops the move.
    Blocked,
}

/// A thread in an environment that is moved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MovedThread {
    /// The thread; `null` when the caller may not view it. It is moved all the same.
    pub thread: Option<NodeRef>,
    /// What happens to it.
    pub action: MoveThreadAction,
    /// Whether a turn is running in it.
    pub turn_running: bool,
    /// A sentence about it.
    pub note: String,
}

/// What a move does with a mount.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MoveMountAction {
    /// It stays attached.
    Keep,
    /// It is detached.
    Detach,
}

/// What a move does with one mount.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MovedMount {
    /// The mount.
    pub mount: MountRef,
    /// What happens to it.
    pub action: MoveMountAction,
    /// Where it will be, when it is kept.
    pub path: Option<String>,
    /// The mode on the target; null when detached.
    pub mode: Option<crate::mounts::MountMode>,
    /// Why it is detached; null when kept.
    pub detached_because: Option<MountDetachedBecause>,
}

/// What the native source and destination lifecycles do with the reviewed data.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EnvironmentTransferKind {
    /// A template-made environment changes the host of its unit.
    #[default]
    Move,
    /// A machine directory participates: switch its execution and copy the reviewed data.
    SwitchCopy,
}

impl EnvironmentTransferKind {
    /// Classify the two selected native lifecycles, independently of their display placement.
    pub const fn between_units(source_unit: bool, destination_unit: bool) -> Self {
        if source_unit && destination_unit {
            Self::Move
        } else {
            Self::SwitchCopy
        }
    }
}

/// The reviewed transfer of an environment to another native lifecycle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct EnvironmentMovePlan {
    /// Chosen by the native source and destination, independent of the route's historic name.
    #[serde(default)]
    pub kind: EnvironmentTransferKind,
    /// Whether an actual old unit exists. A directory has no unit to remove.
    #[serde(default)]
    pub source_has_unit: bool,
    /// The unique affected audience and the explicit confirmation choice.
    #[serde(default)]
    pub notification: crate::loss::OperationNotificationPlan,
    /// The plan's identifier, which carries it out.
    pub preflight_id: Id,
    /// When it goes out of date.
    pub expires_at: Time,
    /// The environment.
    pub environment: EnvironmentRef,
    /// Where it is.
    pub from: Option<HostRef>,
    /// The physical source machine, also present when it has no host page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_machine: Option<crate::resources::MachineRef>,
    /// The host that was asked for, or the one the scheduler would pick now.
    pub to: crate::environment::EnvironmentMovePlace,
    /// The files that are copied.
    pub files: FilesPlan,
    /// Actual and requested egress, verified before the destination becomes current.
    pub network: crate::environment::NetworkState,
    /// The threads in it.
    pub threads: Vec<MovedThread>,
    /// What happens to the mounts.
    pub mounts: Vec<PlanMount>,
    /// What becomes of each of its MCP servers there.
    pub mcp: Vec<PlanMcpServer>,
    /// Whether its processes can be suspended while the files are copied.
    pub held_still: bool,
    /// The values that will apply.
    pub options: AppliedChangeOptions,
    /// How long it takes.
    pub estimate: Estimate,
    /// What stops it.
    pub blockers: Vec<PlanBlocker>,
}

/// Why a unit is replaced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum UpdateReason {
    /// Updates are applied.
    Update,
    /// A person asked for a fresh unit.
    Recreate,
    /// Its template changed.
    Template,
    /// Its configuration changed.
    Configuration,
}

/// What a failed replacement brings back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Rollback {
    /// The previous physical source is lost and cannot be brought back.
    Unavailable,
    /// The old unit.
    Unit,
    /// The same unit with its old spec.
    Restart,
}

/// A thread that stands still while a unit is replaced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct UpdateThread {
    /// The thread; `null` when the caller may not view it.
    pub thread: Option<NodeRef>,
    /// Whether a turn is running in it.
    pub turn_running: bool,
}

/// A fresh unit for the same environment on the same host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct EnvironmentUpdatePlan {
    /// Exact immutable program builds selected for this unit's platform.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_programs: Option<Vec<crate::admin::RunningHarnessBuild>>,
    /// People the optional update notice reaches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notify: Option<UpdateAudience>,
    /// The plan's identifier, which carries it out.
    pub preflight_id: Id,
    /// When it goes out of date.
    pub expires_at: Time,
    /// The environment.
    pub environment: EnvironmentRef,
    /// Why.
    pub reason: UpdateReason,
    /// What will change; empty for a plain recreate.
    pub updates: Vec<PendingUpdate>,
    /// What stays, in words: the workspace, the home.
    pub kept: Vec<String>,
    /// What is lost, in words: running processes, files outside volumes.
    pub lost: Vec<String>,
    /// What a failure brings back.
    pub rollback: Rollback,
    /// Actual and requested egress; a failed restriction keeps an old open unit stopped.
    pub network: crate::environment::NetworkState,
    /// The threads in it.
    pub threads: Vec<UpdateThread>,
    /// The values that will apply.
    pub options: AppliedChangeOptions,
    /// How long it takes.
    pub estimate: Estimate,
    /// What stops it.
    pub blockers: Vec<PlanBlocker>,
}

/// The same plan, for a provider's runtime: the provider replaces the environment, and the threads
/// are the ones bound to that provider, every one of which stands still.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProviderUpdatePlan {
    /// Exact immutable program builds selected for this runtime's platform.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_programs: Option<Vec<crate::admin::RunningHarnessBuild>>,
    /// People the optional update notice reaches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notify: Option<UpdateAudience>,
    /// A lost runtime is made again rather than replaced on its old machine.
    #[serde(default)]
    pub recovery: bool,
    /// One explicit notification choice for this recovery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notification: Option<crate::loss::OperationNotificationPlan>,
    /// Reviewed administrative page additions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub admin_grants: Vec<crate::loss::OperationAdminGrant>,
    /// The plan's identifier, which carries it out.
    pub preflight_id: Id,
    /// When it goes out of date.
    pub expires_at: Time,
    /// Why.
    pub reason: UpdateReason,
    /// What will change; empty for a plain recreate.
    pub updates: Vec<PendingUpdate>,
    /// What stays, in words.
    pub kept: Vec<String>,
    /// What is lost, in words.
    pub lost: Vec<String>,
    /// What a failure brings back.
    pub rollback: Rollback,
    /// Actual and requested egress of the provider's own runtime.
    pub network: crate::environment::NetworkState,
    /// The threads bound to the provider.
    pub threads: Vec<UpdateThread>,
    /// The values that will apply.
    pub options: AppliedChangeOptions,
    /// How long it takes.
    pub estimate: Estimate,
    /// What stops it.
    pub blockers: Vec<PlanBlocker>,
    /// The provider.
    pub provider: ProviderRef,
}

/// A fork with nothing to choose: a thread of its own in the same topic and the same environment, on the same
/// provider, profile and model, with all of the history or the history up to a turn. Nothing about the
/// environment, its home or its mounts changes; a fork that changes where or on what it runs is planned first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ForkNowBody {
    /// Its confirmed initial agent contribution, or the topic's creation preset when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_access: Option<crate::nodes::AgentAccessChoice>,
    /// Its name; the source's with a mark when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The last turn the history takes, from a message's "Fork from here"; all of it when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_turn: Option<i64>,
}

impl ForkNowBody {
    /// The existing immediate fork's fixed native request.
    pub fn request(&self) -> ForkRequest {
        ForkRequest {
            result: ForkResult::New,
            topic_id: None,
            name: self.name.clone(),
            access: None,
            agent_access: self.agent_access,
            history: self.to_turn.map(|to_turn| ForkHistory {
                mode: HistoryMode::Range,
                from_turn: None,
                to_turn: Some(to_turn),
            }),
            to: None,
            environment: None,
            worktree: None,
            files_at: None,
            memory: None,
            directory: None,
            cwd: None,
            options: None,
            check_fingerprints: None,
            fingerprint_request_id: None,
            mounts: None,
        }
    }
}

/// What a fork with nothing to choose started: the job, and the thread it makes, which exists once the job has
/// made it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ForkNowReply {
    /// The job.
    pub job: crate::workspace::Job,
    /// The thread it makes.
    pub thread_id: Id,
}

/// Only the actual accepted job and newly reserved Thread identities.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ForkNowReceipt {
    pub projection: crate::common::ReceiptProjection,
    pub job_id: Id,
    pub thread_id: Id,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum ForkNowResponse {
    Receipt(ForkNowReceipt),
    Full(Box<ForkNowReply>),
}
impl ForkNowResponse {
    pub fn into_full(self) -> Result<ForkNowReply, ForkNowReceipt> {
        match self {
            Self::Full(value) => Ok(*value),
            Self::Receipt(receipt) => Err(receipt),
        }
    }
}

/// The actual accepted private plan identity and counts, without member names or content.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ForkPlanReceipt {
    pub projection: crate::common::ReceiptProjection,
    pub preflight_id: Id,
    pub planned: usize,
    pub executable: usize,
    pub blocked: usize,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum ForkPlanResponse {
    Receipt(ForkPlanReceipt),
    Full(Box<ForkPlan>),
}
impl ForkPlanResponse {
    pub fn into_full(self) -> Result<ForkPlan, ForkPlanReceipt> {
        match self {
            Self::Full(value) => Ok(*value),
            Self::Receipt(value) => Err(value),
        }
    }
}

/// The accepted aggregate identity and native counts, without member identities or names.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ForkBatchPlanReceipt {
    pub projection: crate::common::ReceiptProjection,
    pub preflight_id: Id,
    pub planned: usize,
    pub executable: usize,
    pub blocked: usize,
    pub skipped: usize,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum ForkBatchPlanResponse {
    Receipt(ForkBatchPlanReceipt),
    Full(Box<ForkBatchPlan>),
}
impl ForkBatchPlanResponse {
    pub fn into_full(self) -> Result<ForkBatchPlan, ForkBatchPlanReceipt> {
        match self {
            Self::Full(value) => Ok(*value),
            Self::Receipt(value) => Err(value),
        }
    }
}

/// The accepted native job without its existing source or configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ForkCreateReceipt {
    pub projection: crate::common::ReceiptProjection,
    pub job_id: Id,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum ForkCreateResponse {
    Receipt(ForkCreateReceipt),
    Full(Box<Job>),
}
impl ForkCreateResponse {
    pub fn into_full(self) -> Result<Job, ForkCreateReceipt> {
        match self {
            Self::Full(value) => Ok(*value),
            Self::Receipt(value) => Err(value),
        }
    }
}
/// The accepted aggregate without naming its carried members.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ForkBatchCreateReceipt {
    pub projection: crate::common::ReceiptProjection,
    pub batch_id: Id,
    pub queued: usize,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum ForkBatchCreateResponse {
    Receipt(ForkBatchCreateReceipt),
    Full(Box<ForkBatch>),
}
impl ForkBatchCreateResponse {
    pub fn into_full(self) -> Result<ForkBatch, ForkBatchCreateReceipt> {
        match self {
            Self::Full(value) => Ok(*value),
            Self::Receipt(value) => Err(value),
        }
    }
}

crate::endpoints! {
    /// Forks a thread at once, with nothing to choose and no plan to review: the same topic, environment, provider, profile and model, with all of the history.
    ThreadForkNow: POST "/threads/{id}/forks/now", Rule("the same as planning a fork of it"), none, json ForkNowBody, json ForkNowResponse, 202,
        operation Op::receipt(&Op::facets(crate::fork_sources::NOW_FACETS));
    /// Plans a fork or a switch of a thread, before anything is done.
    ThreadForkPreflight: POST "/threads/{id}/forks/preflight", Rule("what the result needs: for a new thread, manage or fork on the source and what making it takes; for a switch, what the request changes"), none, json ForkRequest, json ForkPlanResponse, 200,
        operation Op::receipt(&Op::variants(&crate::fork_sources::SINGLE_VARIANTS));
    /// Carries out a plan of a fork or a switch of a thread as a job; a switch locks the thread at once.
    ThreadForkCreate: POST "/threads/{id}/forks", Rule("the same as planning it"), none, json ForkCreateBody, json ForkCreateResponse, 202,
        operation Op::receipt(&Op::variants(&crate::fork_sources::SINGLE_VARIANTS));
    /// Plans a switch of several threads together.
    ForkBatchPreflight: POST "/forks/preflight", Rule("what a switch needs, on each thread planned"), none, json ForkBatchPreflightBody, json ForkBatchPlanResponse, 200,
        operation Op::receipt(&Op::variants(&crate::fork_sources::BATCH_VARIANTS));
    /// Carries out a plan of a batch: one job for each plan without blockers.
    ForkBatchCreate: POST "/forks", Rule("as for each plan"), none, json ForkCreateBody, json ForkBatchCreateResponse, 202,
        operation Op::receipt(&Op::variants(&crate::fork_sources::BATCH_VARIANTS));
    /// Reads where a batch stands, limited to the threads the caller may view.
    ForkBatchGet: GET "/forks/{batch_id}", Rule("the batch's creator, or thread.manage on a listed thread"), none, none, json ForkBatch, 200,
        operation Op::facets(&[
            Facet::required(Read, &[Object(K::Thread), Object(K::Environment)], Target::ResolvedCollection("batch_subjects")),
            Facet::response_content(&[Object(K::Machine)], Target::ResolvedCollection("batch_waiting_machines")),
            Facet::response_content(&[Object(K::Org)], Target::ResolvedCollection("batch_names_orgs")),
            Facet::response_content(&[Object(K::Project)], Target::ResolvedCollection("batch_names_projects")),
            Facet::response_content(&[Object(K::Topic)], Target::ResolvedCollection("batch_names_topics")),
            Facet::response_content(&[Object(K::Thread)], Target::ResolvedCollection("batch_names_threads")),
        ]);
    /// Cancels the jobs of a batch that have not passed their commit phase.
    ForkBatchCancel: POST "/forks/{batch_id}/cancel", Rule("the batch's creator"), none, none, json ForkBatchCancelResponse, 200,
        operation Op::receipt(&Op::facets(&[
            Facet::required(Manage, &[Object(K::Thread), Object(K::Environment)], Target::ResolvedCollection("remaining_batch_subjects")),
            Facet::response_content(&[Object(K::Thread), Object(K::Environment)], Target::ResolvedCollection("batch_subjects")),
            Facet::response_content(&[Object(K::Machine)], Target::ResolvedCollection("batch_waiting_machines")),
            Facet::response_content(&[Object(K::Org)], Target::ResolvedCollection("batch_names_orgs")),
            Facet::response_content(&[Object(K::Project)], Target::ResolvedCollection("batch_names_projects")),
            Facet::response_content(&[Object(K::Topic)], Target::ResolvedCollection("batch_names_topics")),
            Facet::response_content(&[Object(K::Thread)], Target::ResolvedCollection("batch_names_threads")),
        ]));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fork_sources_name_only_their_real_program_resources() {
        // EN browser: kept Orch thread > Switch > choose a native profile and environment;
        // review Orch as the source, with its provider/model and no invented agent or workspace.
        // 中文浏览器：已保留的 Orch 会话 > 切换 > 选择原生配置和环境；
        // 原来源应显示 Orch、提供方和模型，不显示虚构的智能体或工作区。
        let provider = json!({
            "id":orch_types::new_id(),"name":"API","kind":"api",
            "harness_kind":null,"harness":null,"address":"/org/api",
            "placement":"managed","status":"ready"
        });
        let program = json!({
            "kind":"program", "program":crate::threads::BuiltinThreadProgram::orch(orch_types::new_id()),
            "provider":provider,"model":"question-model"
        });
        let source: ForkPlanFrom = serde_json::from_value(program.clone()).unwrap();
        assert!(source.agent().is_none());
        assert!(source.environment().is_none());
        assert_eq!(serde_json::to_value(&source).unwrap(), program);
        for member in ["agent", "environment"] {
            let mut fake = program.clone();
            fake[member] = json!({"id":orch_types::new_id()});
            assert!(serde_json::from_value::<ForkPlanFrom>(fake).is_err());
        }
        let native = json!({
            "kind":"agent","provider":provider,"environment":null,
            "agent":{"id":orch_types::new_id(),"name":"Profile","address":"/org/agent",
                "harness_kind":"fake","harness":{"kind":"fake","name":"Fake"},
                "machine":null,"disabled":false}
        });
        let source: ForkPlanFrom = serde_json::from_value(native.clone()).unwrap();
        assert!(source.agent().is_some());
        assert!(source.environment().is_none());
        assert_eq!(serde_json::to_value(&source).unwrap(), native);
        // The history marker uses the same source shape, including its discriminator.
        let mut marker = program;
        marker["directory"] = json!("");
        let value: crate::threads::MarkerSwitchedFrom =
            serde_json::from_value(marker.clone()).unwrap();
        assert_eq!(serde_json::to_value(value).unwrap(), marker);
    }

    #[test]
    fn a_switch_names_only_what_it_changes_and_the_rest_stays() {
        let request: ForkRequest = serde_json::from_value(json!({
            "result": "replace",
            "to": { "provider_id": "0199d1a8-7f3c-7a1e-8b3a-1c2d3e4f5a6b", "effort": "high" },
            "environment": { "same": true },
            "options": { "active_turn": "interrupt" }
        }))
        .unwrap();
        assert_eq!(request.result, ForkResult::Replace);
        assert_eq!(request.to.as_ref().and_then(|to| to.agent_id), None);
        assert!(matches!(
            request.environment,
            Some(ForkEnvironment::Same { same: true })
        ));
        assert_eq!(
            request.options.and_then(|options| options.active_turn),
            Some(ActiveTurn::Interrupt)
        );
    }

    #[test]
    fn the_environment_of_a_fork_is_the_same_one_another_or_a_new_one() {
        let existing: ForkEnvironment =
            serde_json::from_value(json!({ "use": "0199d1a8-7f3c-7a1e-8b3a-1c2d3e4f5a6b", "files": { "mode": "selection", "include": ["src/**"] } })).unwrap();
        assert!(matches!(
            existing,
            ForkEnvironment::Existing {
                files: Some(FileSelection::Selection { .. }),
                ..
            }
        ));
        let made: ForkEnvironment = serde_json::from_value(json!({ "new": { "name": "Trial", "files": { "mode": "none" }, "private_views": false } })).unwrap();
        assert!(matches!(
            made,
            ForkEnvironment::New { new } if new.private_views == Some(false)
        ));
        assert!(
            serde_json::from_value::<ForkEnvironment>(
                json!({ "same": true, "files": { "mode": "all" } })
            )
            .is_err()
        );
    }

    #[test]
    fn a_request_says_what_becomes_of_each_mount_and_where_a_copy_goes_into_data() {
        let request: ForkRequest = serde_json::from_value(json!({
            "result": "new",
            "environment": { "new": { "name": "Trial" } },
            "mounts": [
                { "mount_id": "0199d1a8-7f3c-7a1e-8b3a-1c2d3e4f5a6b", "fate": "detach" },
                { "mount_id": "0199d1a8-7f3c-7a1e-8b3a-1c2d3e4f5a6c", "fate": "copy", "into": "new_location" }
            ]
        }))
        .unwrap();
        let mounts = request.mounts.unwrap();
        assert_eq!(mounts[0].fate, MountFate::Detach);
        assert_eq!(mounts[0].into, None);
        assert_eq!(mounts[1].into, Some(CopyInto::NewLocation));
        assert!(
            serde_json::from_value::<MountChoice>(json!({
                "mount_id": "0199d1a8-7f3c-7a1e-8b3a-1c2d3e4f5a6b", "fate": "copy", "into": "merge"
            }))
            .is_err(),
            "a copy into data replaces it or keeps both"
        );
    }

    #[test]
    fn content_is_checked_only_when_the_request_explicitly_asks() {
        for checked in [None, Some(false), Some(true)] {
            let mut value = json!({"result":"new"});
            if let Some(checked) = checked {
                value["check_fingerprints"] = json!(checked);
            }
            let request: ForkRequest = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(request.check_fingerprints, checked);
            assert_eq!(serde_json::to_value(&request).unwrap(), value);
            let mut movement = value;
            movement.as_object_mut().unwrap().remove("result");
            let request: crate::environment::EnvironmentMovePreflightBody =
                serde_json::from_value(movement.clone()).unwrap();
            assert_eq!(request.check_fingerprints, checked);
            assert_eq!(serde_json::to_value(&request).unwrap(), movement);
        }
        assert!(
            serde_json::from_value::<ForkRequest>(
                json!({"result":"new","check_fingerprints":"true"})
            )
            .is_err()
        );
        let id = orch_types::new_id();
        let written = json!({"result":"new","check_fingerprints":true,"fingerprint_request_id":id});
        let request: ForkRequest = serde_json::from_value(written.clone()).unwrap();
        assert_eq!(request.fingerprint_request_id, Some(id));
        assert_eq!(serde_json::to_value(&request).unwrap(), written);
        let written = json!({"check_fingerprints":true,"fingerprint_request_id":id});
        let movement: crate::environment::EnvironmentMovePreflightBody =
            serde_json::from_value(written.clone()).unwrap();
        assert_eq!(movement.fingerprint_request_id, Some(id));
        assert_eq!(serde_json::to_value(movement).unwrap(), written);
    }

    #[test]
    fn a_plan_mount_says_its_fate_its_default_what_may_be_chosen_and_the_copy() {
        let written = json!({
            "mount": { "id": "0199d1a8-7f3c-7a1e-8b3a-1c2d3e4f5a6b", "name": "datasets", "address": "acme.datasets" },
            "action": "keep", "path": "/mnt/datasets", "mode": "read_only", "detached_because": null,
            "fate": "copy", "default_fate": "as_is", "fates": ["detach", "as_is", "copy"], "copy_unavailable": null,
            "copy": {
                "measured": true, "file_count": 3, "total_bytes": 8192,
                "location": { "made": true, "kind": "volume", "source": "orch-mount-x-1", "storage": null },
                "holds": { "measured": true, "file_count": 2, "total_bytes": 2048 },
                "into": "new_location", "replace": true
            },
            "data_kind": "synced", "fingerprints_available": false, "fingerprints": null
        });
        let mount: PlanMount = serde_json::from_value(written.clone()).unwrap();
        assert_eq!(mount.default_fate, MountFate::AsIs);
        assert_eq!(
            mount.copy.as_ref().unwrap().into,
            Some(CopyInto::NewLocation)
        );
        assert_eq!(serde_json::to_value(&mount).unwrap(), written);
        let server: PlanMcpServer = serde_json::from_value(json!({
            "id": "0199d1a8-7f3c-7a1e-8b3a-1c2d3e4f5a6d", "name": "local-db", "own": false, "imported": true,
            "fate": "lost", "reason": "its imported definition belongs to another machine"
        }))
        .unwrap();
        assert_eq!(server.fate, McpFate::Lost);
    }

    #[test]
    fn a_plan_that_cannot_be_carried_out_says_what_the_caller_lacks() {
        let blocker: PlanBlocker = serde_json::from_value(
            json!({ "code": "thread.not_idle", "message": "A turn is running." }),
        )
        .unwrap();
        assert_eq!(blocker.missing, None);
        assert_eq!(
            serde_json::to_value(&blocker).unwrap(),
            json!({ "code": "thread.not_idle", "message": "A turn is running." })
        );
    }

    #[test]
    fn a_place_is_a_host_or_an_environment_by_its_kind() {
        let place: Place = serde_json::from_value(json!({
            "home": null, "home_path": [], "origin_machine": null, "availability": [],
            "kind": "environment",
            "environment": {
                "id": "0199d1a8-7f3c-7a1e-8b3a-1c2d3e4f5a6b", "name": "Main",
                "owner": { "id": "0199d1a8-7f3c-7a1e-8b3a-1c2d3e4f5a6c", "kind": "human", "username": "bo", "display_name": "Bo", "avatar": { "text": "B", "color": 2 } },
                "address": "acme.bo.main", "ports_exposed": false, "placement": "connected", "status": "offline"
            },
            "host": null, "machine": null,
            "facts": { "os": "linux", "cpus": 8, "memory_mb": null },
            "threads": 2, "topics": [], "topics_hidden": 1, "mounts": [],
            "usable": false, "reasons": ["offline"], "current": true
        }))
        .unwrap();
        assert!(matches!(
            place,
            Place::Environment(PlaceEnvironment { usable: false, .. })
        ));
    }
}
