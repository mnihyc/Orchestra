//! Codex notifications to neutral events: each item as a step of its kind, with the call as Codex made it kept whole beside it.
//!
//! One [`Mapper`] follows one session. It is fed the notifications of the harness for its thread, and for the
//! threads of the sub-agents that thread starts, one at a time and in order, and answers with the neutral
//! events they come to ([`Mapper::handle`]); it does no input or output of its own except for the files that
//! hold a long output ([`OutputStore`]), so that every rule here is tested with the frames of a real harness.
//!
//! * What a person said is never reported: the engine writes that item itself, and the harness's echo of it
//!   (`userMessage`) is dropped.
//! * Every tool is reported twice: by the kind of thing it was (a command, a change of files, an MCP call, …)
//!   and as Codex made it, with the item's type as the name, its arguments as JSON text and its result as
//!   text. An item of a type the mapper does not know shows as a tool of kind `other`, whole.
//! * Growing text arrives as deltas with offsets in the unit of the field (code points for what is said, bytes
//!   for what a command prints), and the item completes with its final text.
//! * A turn that ends with an item still open closes it: a message or a reasoning cut short by a failure is
//!   `cancelled` or `failed`, and a command that goes on in the background stays open and is marked so, since
//!   Codex completes it when its process ends, whenever that is.
//! * An attempt of the model that fails and is made again leaves the text it had streamed behind: those items
//!   are completed as `cancelled`, and the new attempt's are new items.

mod automation;
mod hooks;
mod native_settings;
mod tool_images;
mod turn_diff;

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use orch_agent_contract::discovery::{RecordBuilder, RecordedEntry};
use orch_agent_contract::events::UsageRequest;
use orch_agent_contract::events::{
    AgentMessagePayload, AgentMessagePhase, BlobRef, CommandAction, DeltaField, ErrorPayload,
    FILE_CHANGE_DIFF_MAX_BYTES, FileChange, FileChangeKind, ItemCompleted, ItemContent, ItemDelta,
    ItemStarted, ItemStatus, ItemUpdated, MAIN_STREAM, MarkerPayload, OrchTool, OutputRef,
    PlanPayload, PlanStep, PlanStepStatus, RawCall, RawFrame, ReasoningPayload, SessionEvent,
    SessionLost, SessionTitle, SubagentState, TokenUsage, ToolCallPayload, ToolPayload,
    TurnCompleted, TurnError, TurnOutcome, TurnPhase, TurnPhaseKind, TurnStarted, UsageUpdated,
    WebAction, WebSearchResult, count_diff_lines, sub_stream, turn_error,
};
use orch_agent_contract::events::{ContextShortening, ModelTokens, StreamTokens, TurnUsageReport};
use orch_agent_contract::loopback::ORCH_SERVER;
use orch_agent_contract::session::{ThreadId, TurnId};
use orch_types::{Clock, Hash, Id, Json, Time};
use serde_json::json;

use crate::failure::{self, Notes, Patience, Windows};

/// The longest line shown as the title of a tool call, in characters.
pub const TITLE_MAX_CHARS: usize = 160;

pub use orch_agent_contract::output::OutputStore;
use orch_agent_contract::output::{self, OutputCapture};

/// What the mapper needs of the world around it.
pub struct Context<'a> {
    /// Where the time comes from.
    pub clock: &'a dyn Clock,
    /// Where long outputs are kept.
    pub outputs: &'a OutputStore,
    /// The windows of the plan as the app-server last reported them, for a failure that is a limit.
    pub windows: Option<&'a Windows>,
}

/// The native and MCP result producers share one byte/MIME validation and retained-output writer.
pub(crate) fn retain_inline_image(
    media_type: &str,
    encoded: Option<&str>,
    name: Option<String>,
    outputs: &OutputStore,
) -> Result<ToolPayload, &'static str> {
    tool_images::retain_inline_image(media_type, encoded, name, outputs)
}

// ---------------------------------------------------------------------------------------------------------
// Small readers of the harness's JSON

fn text<'a>(value: &'a Json, key: &str) -> &'a str {
    value.get(key).and_then(Json::as_str).unwrap_or_default()
}

fn opt_text(value: &Json, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Json::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn whole(value: &Json, key: &str) -> Option<i64> {
    value.get(key).and_then(Json::as_i64)
}

fn count_chars(text: &str) -> i64 {
    i64::try_from(text.chars().count()).unwrap_or(i64::MAX)
}

fn count_bytes(text: &str) -> i64 {
    i64::try_from(text.len()).unwrap_or(i64::MAX)
}

/// The first line of `text` that has something on it, cut to [`TITLE_MAX_CHARS`] characters.
pub fn first_line(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    if line.chars().count() <= TITLE_MAX_CHARS {
        return line.to_owned();
    }
    let mut cut: String = line.chars().take(TITLE_MAX_CHARS - 1).collect();
    cut.push('…');
    cut
}

// ---------------------------------------------------------------------------------------------------------
// Commands

/// Splits a command line into its words the way a POSIX shell does, as far as quoting goes. `None` when a
/// quote is not closed.
#[must_use]
pub fn shell_words(line: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut started = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                started = true;
                loop {
                    match chars.next()? {
                        '\'' => break,
                        other => word.push(other),
                    }
                }
            }
            '"' => {
                started = true;
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => match chars.next()? {
                            escaped @ ('"' | '\\' | '$' | '`') => word.push(escaped),
                            other => {
                                word.push('\\');
                                word.push(other);
                            }
                        },
                        other => word.push(other),
                    }
                }
            }
            '\\' => {
                started = true;
                word.push(chars.next()?);
            }
            c if c.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            other => {
                started = true;
                word.push(other);
            }
        }
    }
    if started {
        words.push(word);
    }
    Some(words)
}

/// The command a person reads: the script of `bash -lc '<script>'` and its like, which is what the agent
/// wrote, and otherwise the command line as it is.
#[must_use]
pub fn display_command(command: &str) -> String {
    let Some(words) = shell_words(command) else {
        return command.to_owned();
    };
    if words.len() < 3 {
        return command.to_owned();
    }
    let program = Path::new(&words[0])
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !matches!(program.as_str(), "sh" | "bash" | "zsh" | "dash" | "ksh") {
        return command.to_owned();
    }
    let flags = &words[1..words.len() - 1];
    let only_flags = flags.iter().all(|flag| flag.starts_with('-'));
    let runs_a_script = flags
        .iter()
        .any(|flag| flag.starts_with('-') && !flag.starts_with("--") && flag.contains('c'));
    if only_flags && runs_a_script {
        words[words.len() - 1].clone()
    } else {
        command.to_owned()
    }
}

fn command_actions(item: &Json) -> Vec<CommandAction> {
    item.get("commandActions")
        .and_then(Json::as_array)
        .map(|actions| {
            actions
                .iter()
                .map(|action| match text(action, "type") {
                    "read" => CommandAction::Read {
                        path: text(action, "path").to_owned(),
                    },
                    "listFiles" => CommandAction::List {
                        path: opt_text(action, "path"),
                    },
                    "search" => CommandAction::Search {
                        query: text(action, "query").to_owned(),
                        path: opt_text(action, "path"),
                    },
                    _ => CommandAction::Other,
                })
                .collect()
        })
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------------------
// File changes

fn relative_to(path: &str, directory: &str) -> String {
    if directory.is_empty() {
        return path.to_owned();
    }
    Path::new(path)
        .strip_prefix(directory)
        .ok()
        .filter(|rest| !rest.as_os_str().is_empty())
        .map_or_else(
            || path.to_owned(),
            |rest| rest.to_string_lossy().into_owned(),
        )
}

/// The unified diff, without file headers, of a file that is all new (`before` empty) or all gone (`after`
/// empty), with three lines of context.
#[must_use]
pub fn whole_file_diff(before: &str, after: &str) -> String {
    similar::TextDiff::from_lines(before, after)
        .unified_diff()
        .context_radius(3)
        .to_string()
}

fn cut_diff(diff: String) -> (String, bool) {
    let limit = usize::try_from(FILE_CHANGE_DIFF_MAX_BYTES).unwrap_or(usize::MAX);
    if diff.len() <= limit {
        return (diff, false);
    }
    let mut end = limit;
    while !diff.is_char_boundary(end) {
        end -= 1;
    }
    let end = diff[..end].rfind('\n').map_or(end, |line_end| line_end + 1);
    (diff[..end].to_owned(), true)
}

/// The change of one file as the neutral model has it, from an entry of a `fileChange` item.
#[must_use]
pub fn file_change(change: &Json, directory: &str) -> FileChange {
    let raw_path = text(change, "path");
    let kind = change.get("kind").cloned().unwrap_or(Json::Null);
    let given = text(change, "diff");
    let binary = given.contains('\0');
    let (kind, path, old_path, diff) = match text(&kind, "type") {
        "add" => (
            FileChangeKind::Add,
            relative_to(raw_path, directory),
            None,
            whole_file_diff("", given),
        ),
        "delete" => (
            FileChangeKind::Delete,
            relative_to(raw_path, directory),
            None,
            whole_file_diff(given, ""),
        ),
        _ => {
            let moved_to = opt_text(&kind, "move_path");
            match moved_to {
                Some(target) => (
                    FileChangeKind::Rename,
                    relative_to(&target, directory),
                    Some(relative_to(raw_path, directory)),
                    given.to_owned(),
                ),
                None => (
                    FileChangeKind::Modify,
                    relative_to(raw_path, directory),
                    None,
                    given.to_owned(),
                ),
            }
        }
    };
    if binary {
        return FileChange {
            before: match kind {
                FileChangeKind::Add => Some(orch_agent_contract::events::FileChangeImage::Absent),
                FileChangeKind::Delete => {
                    Some(orch_agent_contract::events::FileChangeImage::Text {
                        text: given.to_owned(),
                    })
                }
                _ => None,
            },
            after: match kind {
                FileChangeKind::Delete => {
                    Some(orch_agent_contract::events::FileChangeImage::Absent)
                }
                FileChangeKind::Add => Some(orch_agent_contract::events::FileChangeImage::Text {
                    text: given.to_owned(),
                }),
                _ => None,
            },
            path,
            change: kind,
            old_path,
            diff: None,
            added: 0,
            removed: 0,
            binary: true,
            truncated: false,
        };
    }
    let (added, removed) = count_diff_lines(&diff);
    let (diff, truncated) = cut_diff(diff);
    FileChange {
        before: match kind {
            FileChangeKind::Add => Some(orch_agent_contract::events::FileChangeImage::Absent),
            FileChangeKind::Delete => Some(orch_agent_contract::events::FileChangeImage::Text {
                text: given.to_owned(),
            }),
            _ => None,
        },
        after: match kind {
            FileChangeKind::Delete => Some(orch_agent_contract::events::FileChangeImage::Absent),
            FileChangeKind::Add => Some(orch_agent_contract::events::FileChangeImage::Text {
                text: given.to_owned(),
            }),
            _ => None,
        },
        path,
        change: kind,
        old_path,
        diff: (!diff.is_empty() || kind != FileChangeKind::Modify).then_some(diff),
        added,
        removed,
        binary: false,
        truncated,
    }
}

/// The changes of a `fileChange` item.
#[must_use]
pub fn file_changes(item: &Json, directory: &str) -> Vec<FileChange> {
    item.get("changes")
        .and_then(Json::as_array)
        .map(|changes| {
            changes
                .iter()
                .map(|change| file_change(change, directory))
                .collect()
        })
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------------------
// Errors

// ---------------------------------------------------------------------------------------------------------
// The mapper

/// The safe subset of the actual native request that settings notifications can acknowledge.
#[must_use]
pub fn native_settings_snapshot(asked: &Json) -> BTreeMap<String, Json> {
    native_settings::snapshot(asked)
}

/// What the mapper is told about the session it follows.
#[derive(Debug, Clone)]
pub struct MapperConfig {
    /// The physical opening that owns every asynchronous lifecycle report.
    pub opening_id: Id,
    /// The resolved session allowance for retained native output.
    pub output_capture_bytes: u64,
    /// The thread of Orch.
    pub thread_id: ThreadId,
    /// The segment of the thread.
    pub segment_id: Id,
    /// The harness's id for the thread.
    pub native_thread: String,
    /// The thread's directory, which the paths shown are relative to.
    pub directory: String,
}

/// The turn that runs.
#[derive(Debug)]
struct TurnState {
    id: TurnId,
    native: String,
    usage: TokenUsage,
    /// The sub-agents' share of `usage`.
    subagents: TokenUsage,
    /// Each sub-agent's share, by the stream of its items.
    by_subagent: BTreeMap<String, TokenUsage>,
    plan_started: bool,
    plan_text: Option<(String, String)>,
    compaction_item: Option<String>,
    /// What the harness announced about trying again, and about the answer being written.
    notes: Notes,
    /// The failure the harness reported last, classified, for the end of the turn.
    failure: Option<TurnError>,
    /// Since when the harness has been announcing that it tries again, with no word of an answer between.
    retrying_since: Option<Time>,
    /// The model the harness moved the turn to, when it ran on another than the one chosen.
    ran_on: Option<String>,
    reroute_ref: Option<String>,
    native_counts: BTreeMap<(String, &'static str), Option<i64>>,
    native_seen: std::collections::BTreeSet<crate::viewed_images::Key>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ItemKind {
    AgentMessage,
    Reasoning,
    Command,
    Tool,
    UserInput,
}

/// An item that has begun and is not yet complete.
#[derive(Debug)]
struct OpenItem {
    turn_id: TurnId,
    /// Only a matching native turn id proves that Stop owns this command.
    command_turn: Option<TurnId>,
    kind: ItemKind,
    stream: String,
    started_at: Time,
    text: String,
    text_chars: i64,
    summary_parts: i64,
    phase: Option<AgentMessagePhase>,
    output: OutputRef,
    capture: Option<OutputCapture>,
    output_bytes: i64,
    background: bool,
    /// The call as it was last reported, for a tool: what an item that is cut short is completed with.
    call: Option<ToolCallPayload>,
    native_model: Option<String>,
    native_source: Option<(String, String)>,
    web_wait_started: Option<Time>,
    web_wait_expired: bool,
}

impl OpenItem {
    fn new(kind: ItemKind, stream: &str, started_at: Time, turn_id: TurnId) -> Self {
        Self {
            turn_id,
            command_turn: None,
            kind,
            stream: stream.to_owned(),
            started_at,
            text: String::new(),
            text_chars: 0,
            summary_parts: 0,
            phase: None,
            output: OutputRef::default(),
            capture: None,
            output_bytes: 0,
            background: false,
            call: None,
            native_model: None,
            native_source: None,
            web_wait_started: None,
            web_wait_expired: false,
        }
    }
}

/// A sub-agent's thread.
#[derive(Debug, Clone)]
struct Child {
    parent_item: Option<String>,
    turn_id: Option<TurnId>,
    name: Option<String>,
    nickname: Option<String>,
    role: Option<String>,
    path: Option<String>,
    native_turn: Option<String>,
    reported_name: Option<String>,
    reported_role: Option<String>,
}

#[derive(Debug)]
struct ViewOrigin {
    turn: TurnId,
    stream: String,
    at: Time,
    name: Option<String>,
}

/// Follows one session.
#[derive(Debug)]
pub struct Mapper {
    background_control: bool,
    observation_epoch: Id,
    opening_command: Option<Id>,
    unrecognized_sequence: u64,
    warning_sequence: u64,
    native_settings: native_settings::NativeSettings,
    mcp_definitions: BTreeMap<String, &'static str>,
    hook_runs: HashMap<(String, String), hooks::HookRun>,
    completed_reviews: std::collections::HashSet<(String, String)>,
    requests: crate::performance::Requests,
    request_turn: Option<TurnId>,
    request_reports: Vec<(TurnId, UsageRequest)>,
    request_owners: HashMap<String, TurnId>,
    config: MapperConfig,
    /// The concrete opening answer, compared with the choice that produced that answer.
    session_model: Option<(String, String)>,
    opened_model: Option<(String, String)>,
    requested_model: Option<String>,
    review_model: Option<String>,
    review_follows_session: bool,
    pending_turn: Option<TurnId>,
    turn: Option<TurnState>,
    // One retained origin covers late notices without retaining a paged history.
    last_owned_turn: Option<(String, TurnId)>,
    compaction_sources: HashMap<String, (String, Option<String>)>,
    turn_diffs: HashMap<String, (String, Hash)>,
    foreign_turn: Option<String>,
    items: HashMap<String, OpenItem>,
    external_images: bool,
    pending_views: BTreeMap<crate::viewed_images::Key, ViewOrigin>,
    prepared_views: BTreeMap<crate::viewed_images::Key, crate::viewed_images::Prepared>,
    native_web_results: bool,
    native_web_counts: bool,
    web_action_wait: std::time::Duration,
    pending_web: BTreeMap<crate::viewed_images::Key, crate::native_web::Pending>,
    prepared_web: BTreeMap<crate::viewed_images::Key, crate::native_web::Proof>,
    child_models: HashMap<String, String>,
    /// Thinking is published only when the harness supplies readable text.
    pending_starts: HashMap<String, SessionEvent>,
    children: HashMap<String, Child>,
    spawn_items: HashMap<String, String>,
    open_spawn: Option<String>,
    /// The state each sub-agent's card last said, by the sub-agent's thread: its spawn call's card follows the
    /// sub-agent, which goes on after the call that started it has completed.
    child_states: HashMap<String, SubagentState>,
    background_records: HashMap<String, orch_agent_contract::background::BackgroundTask>,
    background_changes: Vec<orch_agent_contract::background::BackgroundTask>,
    thread_usage: TokenUsage,
    children_usage: TokenUsage,
    /// The size of the last prompt of the session's own thread, for a shortening's size before it.
    last_prompt: Option<i64>,
    /// A shortening of the conversation that waits for the next prompt to say its size after it.
    pending_shortening: Option<ContextShortening>,
    /// The row of the table of failures that found the last failure, for a log and for the tests.
    last_failure_row: Option<&'static str>,
    /// When the harness last said anything about this session.
    last_heard: Option<Time>,
}

impl TurnState {
    /// What the turn reported beyond its totals so far.
    fn report(
        &self,
        compact_at: Option<i64>,
        shortened: Option<ContextShortening>,
    ) -> TurnUsageReport {
        let mut models: Vec<_> = self
            .ran_on
            .iter()
            .map(|model| ModelTokens {
                tokens_reported: true,
                counts: Default::default(),
                model: model.clone(),
                tokens: self.usage,
            })
            .collect();
        for ((model, capability), count) in &self.native_counts {
            let Some(count) = count else {
                continue;
            };
            if let Some(known) = models.iter_mut().find(|known| &known.model == model) {
                known.counts.insert((*capability).into(), *count);
            } else {
                models.push(ModelTokens {
                    model: model.clone(),
                    tokens: TokenUsage::default(),
                    tokens_reported: false,
                    counts: BTreeMap::from([((*capability).into(), *count)]),
                });
            }
        }
        TurnUsageReport {
            counters_only: false,
            api_time_ms: None,
            subagents: Some(self.subagents),
            carried_by_rows: None,
            by_subagent: self
                .by_subagent
                .iter()
                .map(|(stream, tokens)| StreamTokens {
                    stream: stream.clone(),
                    tokens: *tokens,
                })
                .collect(),
            // The harness reports no use by model; a turn it moved to another model ran on that one alone.
            models,
            compact_at,
            shortened,
            context: None,
            // This harness says nothing of what fills its context: Orch estimates it.
            breakdown: false,
        }
    }
}

impl Mapper {
    /// The retention allowance accepted by this native session.
    #[must_use]
    pub const fn output_capture_bytes(&self) -> u64 {
        self.config.output_capture_bytes
    }

    /// A mapper for the session `config` describes.
    #[must_use]
    pub fn new(config: MapperConfig) -> Self {
        Self {
            background_control: false,
            observation_epoch: orch_types::new_id(),
            opening_command: None,
            unrecognized_sequence: 0,
            warning_sequence: 0,
            native_settings: native_settings::NativeSettings::default(),
            mcp_definitions: BTreeMap::new(),
            hook_runs: HashMap::new(),
            completed_reviews: std::collections::HashSet::new(),
            requests: crate::performance::Requests::default(),
            request_turn: None,
            request_reports: Vec::new(),
            request_owners: HashMap::new(),
            config,
            session_model: None,
            opened_model: None,
            requested_model: None,
            review_model: None,
            review_follows_session: false,
            pending_turn: None,
            turn: None,
            last_owned_turn: None,
            compaction_sources: HashMap::new(),
            turn_diffs: HashMap::new(),
            foreign_turn: None,
            items: HashMap::new(),
            external_images: false,
            pending_views: BTreeMap::new(),
            prepared_views: BTreeMap::new(),
            native_web_results: false,
            native_web_counts: false,
            web_action_wait: std::time::Duration::from_secs(120),
            pending_web: BTreeMap::new(),
            prepared_web: BTreeMap::new(),
            child_models: HashMap::new(),
            pending_starts: HashMap::new(),
            children: HashMap::new(),
            spawn_items: HashMap::new(),
            open_spawn: None,
            child_states: HashMap::new(),
            background_records: HashMap::new(),
            background_changes: Vec::new(),
            thread_usage: TokenUsage::default(),
            children_usage: TokenUsage::default(),
            last_prompt: None,
            pending_shortening: None,
            last_failure_row: None,
            last_heard: None,
        }
    }

    /// An external environment's path is never read on the provider's own disk.
    pub(crate) fn with_external_images(mut self, external: bool) -> Self {
        self.external_images = external;
        self
    }

    pub(crate) fn with_review_model(
        mut self,
        model: Option<String>,
        follows_session: bool,
    ) -> Self {
        self.review_model = model;
        self.review_follows_session = follows_session;
        self
    }
    pub(crate) fn images_are_external(&self) -> bool {
        self.external_images
    }
    pub(crate) fn with_native_web_results(mut self, enabled: bool) -> Self {
        self.native_web_results = enabled;
        self.native_web_counts = enabled;
        self
    }
    pub(crate) fn pending_web_results(
        &self,
        native: &str,
        turn: &str,
    ) -> BTreeMap<crate::viewed_images::Key, Option<Hash>> {
        self.pending_web
            .iter()
            .filter(|(key, _)| key.native_thread == native && key.native_turn == turn)
            .map(|(key, pending)| (key.clone(), pending.snapshot))
            .collect()
    }
    pub(crate) fn with_web_action_wait(mut self, wait: std::time::Duration) -> Self {
        self.web_action_wait = wait;
        self
    }

    /// The runtime timer calls this even when the program sends no more notifications.
    pub(crate) fn expire_silent_web_actions(&mut self, now: Time) -> Vec<SessionEvent> {
        let mut events = Vec::new();
        for (id, open) in &mut self.items {
            let Some(since) = open.web_wait_started else {
                continue;
            };
            if open.web_wait_expired
                || (now.get() - since.get()).to_std().unwrap_or_default() < self.web_action_wait
            {
                continue;
            }
            let Some(mut call) = open.call.clone() else {
                continue;
            };
            open.web_wait_expired = true;
            call.duration_ms = Some((now.unix_millis() - open.started_at.unix_millis()).max(0));
            call.raw.is_error = true;
            let wait_secs = self.web_action_wait.as_secs();
            let message = format!(
                "Codex did not report the end of this web action within {wait_secs} seconds. A later result can still update it."
            );
            call.raw.output = Some(OutputRef::of(&message));
            events.push(SessionEvent::ItemCompleted(ItemCompleted {
                native_ref: id.clone(),
                status: ItemStatus::Failed,
                payload: serde_json::to_value(call).unwrap_or(Json::Null),
                output_blob: None,
            }));
            let error = ErrorPayload {
                code: "native_web_no_end".into(),
                message,
                retryable: false,
                details: Some(json!({"reason":"native_web_no_end","wait_secs":wait_secs})),
                window: None,
                resets_at: None,
            };
            let reference = format!("web-wait-notice:{id}");
            events.push(SessionEvent::ItemStarted(ItemStarted {
                turn_id: open.turn_id,
                native_ref: reference.clone(),
                stream: open.stream.clone(),
                parent_native_ref: Some(id.clone()),
                content: ItemContent::Error(error.clone()),
            }));
            events.push(SessionEvent::ItemCompleted(ItemCompleted {
                native_ref: reference,
                status: ItemStatus::Failed,
                payload: serde_json::to_value(error).unwrap_or(Json::Null),
                output_blob: None,
            }));
        }
        events
    }
    pub(crate) fn install_web_results(
        &mut self,
        proofs: BTreeMap<crate::viewed_images::Key, crate::native_web::Proof>,
    ) {
        self.prepared_web.extend(proofs);
    }
    pub(crate) fn complete_web_results(
        &mut self,
        values: BTreeMap<crate::viewed_images::Key, crate::native_web::Checked>,
    ) -> Vec<SessionEvent> {
        let mut out = Vec::new();
        let mut counted = false;
        for (key, (proof, completion)) in values {
            let Some(mut pending) = self.pending_web.remove(&key) else {
                continue;
            };
            if self
                .turn
                .as_ref()
                .is_none_or(|turn| turn.id != pending.turn)
            {
                pending.unproven = Some("native_web_turn_closed");
            }
            let (events, count) = crate::native_web::finish(&key, &pending, &proof, completion);
            out.extend(events);
            if self.native_web_counts
                && let Some(count) = count
                && let Some(model) = pending.model.as_ref().or(proof.model.as_ref())
                && let Some(capability) = pending.capability
                && let Some(turn) = self.turn.as_mut().filter(|turn| turn.id == pending.turn)
            {
                let slot = turn
                    .native_counts
                    .entry((model.clone(), capability))
                    .or_insert(Some(0));
                *slot = slot.and_then(|previous| previous.checked_add(count));
                counted = true;
            }
        }
        if counted && let Some(turn) = &self.turn {
            let mut report = turn.report(None, None);
            report.counters_only = true;
            report.models.retain(|model| !model.counts.is_empty());
            for model in &mut report.models {
                model.tokens = TokenUsage::default();
                model.tokens_reported = false;
            }
            out.push(SessionEvent::UsageUpdated(UsageUpdated {
                turn_id: turn.id,
                turn: turn.usage,
                thread: self.thread_usage.plus(self.children_usage),
                context_window: None,
                context_used: None,
                report: Some(report),
            }));
        }
        out
    }
    pub(crate) fn pending_view_keys(
        &self,
        native: &str,
        turn: &str,
    ) -> Vec<crate::viewed_images::Key> {
        self.pending_views
            .keys()
            .filter(|key| key.native_thread == native && key.native_turn == turn)
            .cloned()
            .collect()
    }
    pub(crate) fn install_view_results(
        &mut self,
        values: BTreeMap<crate::viewed_images::Key, crate::viewed_images::Prepared>,
    ) {
        self.prepared_views.extend(values);
    }
    pub(crate) fn complete_view_results(
        &mut self,
        values: BTreeMap<crate::viewed_images::Key, crate::viewed_images::Prepared>,
    ) -> Vec<SessionEvent> {
        let mut events = Vec::new();
        for (key, value) in values {
            if let Some(origin) = self.pending_views.remove(&key) {
                events.extend(crate::viewed_images::additional_events(
                    &key.call,
                    &value,
                    origin.turn,
                    &origin.stream,
                    origin.at,
                    origin.name.as_deref(),
                ));
            }
        }
        events
    }

    /// Retains only the supplied definition sources, without a command, address or secret.
    #[must_use]
    pub fn with_mcp_definitions(
        mut self,
        native: std::collections::BTreeSet<String>,
        supplied: &[String],
    ) -> Self {
        self.mcp_definitions = native.into_iter().map(|name| (name, "native")).collect();
        self.mcp_definitions
            .extend(supplied.iter().map(|name| (name.clone(), "orch")));
        self
    }

    /// Associates native configuration with the command whose real launch selected it.
    #[must_use]
    pub fn with_opening_command(mut self, command: Option<Id>) -> Self {
        self.opening_command = command;
        self
    }

    /// Each opening identifies its configuration even when no server has reported a state yet.
    pub fn mcp_configuration(&mut self, at: Time) -> Vec<SessionEvent> {
        let mut out = Vec::new();
        let value = json!({"epoch":self.observation_epoch,"opening_command":self.opening_command,"servers":self.mcp_definitions.iter().map(|(name, source)|json!({"name":name,"definition_source":source})).collect::<Vec<_>>()});
        if let Some((serial, data)) = self.native_settings.state(
            &self.config.native_thread,
            "mcp_configuration",
            None,
            value,
            None,
            at,
        ) {
            self.emit_harness_change(serial, MAIN_STREAM, None, data, None, &mut out);
        }
        out
    }

    /// Snapshot only native configuration fields, never input, instructions or transport credentials.
    #[must_use]
    pub fn with_expected_native_settings(mut self, asked: BTreeMap<String, Json>) -> Self {
        self.native_settings.expect(asked);
        self
    }

    /// The actual build's verified schema, not a reported process number, determines native End support.
    #[must_use]
    pub fn with_background_control(mut self, supported: bool) -> Self {
        self.background_control = supported;
        self
    }

    /// The concrete opening answer is the initial observation, distinct from what was requested.
    #[must_use]
    pub fn with_observed_native_settings(mut self, opened: &Json) -> Self {
        self.native_settings
            .opened(&self.config.native_thread, opened);
        self
    }

    /// The actual final turn payload is the expectation, after every native override.
    pub fn expect_native_settings(&mut self, asked: &Json) {
        self.native_settings.expect(native_settings_snapshot(asked));
        self.native_settings.expect_instructions(asked);
    }

    /// A native effective-config mismatch is an observation, with no config body or action retained.
    pub fn managed_configuration_mismatches(
        &mut self,
        pins: &[String],
        at: Time,
    ) -> Vec<SessionEvent> {
        if pins.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        if let Some((serial, mut data)) = self.native_settings.state(
            &self.config.native_thread,
            "managed_settings_readback",
            None,
            json!({"status":"mismatch","pins":pins}),
            None,
            at,
        ) {
            data.expected = orch_api_contract::usage::UsageMeasurement::Told {
                value: json!({"pins":[]}),
            };
            data.diverged = true;
            self.emit_harness_change(serial, MAIN_STREAM, None, data, None, &mut out);
        }
        out
    }

    fn settings_updated(&mut self, params: &Json, out: &mut Vec<SessionEvent>, ctx: &Context<'_>) {
        let thread = text(params, "threadId");
        let Some(stream) = self.stream_of(thread) else {
            return;
        };
        let turn = self.turn_for(thread);
        if thread != self.config.native_thread && turn.is_none() {
            return;
        }
        let subject = self
            .children
            .get(thread)
            .and_then(|child| child.reported_name.clone().or_else(|| child.name.clone()));
        let parent = self
            .children
            .get(thread)
            .and_then(|child| child.parent_item.clone());
        if thread == self.config.native_thread
            && let Some(model) = params
                .pointer("/threadSettings/model")
                .and_then(Json::as_str)
                .filter(|model| !model.trim().is_empty())
            && self
                .session_model
                .as_ref()
                .is_some_and(|(_, opened)| opened != model)
        {
            // Future defaults invalidate an older opening observation for future owned turns.
            // The running turn's separately observed model stays with that turn.
            self.session_model = None;
        }
        let reports = self.native_settings.observe(
            params,
            thread == self.config.native_thread,
            turn,
            subject,
            ctx.clock.time(),
        );
        for (serial, data) in reports {
            self.emit_harness_change(serial, &stream, parent.clone(), data, None, out);
        }
    }

    fn emit_harness_change(
        &self,
        serial: u64,
        stream: &str,
        parent: Option<String>,
        data: orch_api_contract::threads::MarkerHarnessChanged,
        error: Option<ErrorPayload>,
        out: &mut Vec<SessionEvent>,
    ) {
        let native_ref = format!(
            "harness-settings-{}-{}-{serial}",
            self.config.segment_id, self.observation_epoch
        );
        self.emit_harness_observation(native_ref, stream, parent, data, error, out);
    }

    fn emit_harness_observation(
        &self,
        native_ref: String,
        stream: &str,
        parent: Option<String>,
        data: orch_api_contract::threads::MarkerHarnessChanged,
        error: Option<ErrorPayload>,
        out: &mut Vec<SessionEvent>,
    ) {
        let turn = data.turn_id;
        let content = MarkerPayload::HarnessChanged(Box::new(data.clone()));
        if let Some(turn) = turn {
            out.push(started_event(
                turn,
                &native_ref,
                stream,
                parent.clone(),
                ItemContent::Marker(content.clone()),
            ));
        }
        out.push(SessionEvent::ItemCompleted(ItemCompleted {
            native_ref: native_ref.clone(),
            status: ItemStatus::Completed,
            payload: serde_json::to_value(content).unwrap_or(Json::Null),
            output_blob: None,
        }));
        let error = error.or_else(|| {
            data.diverged.then(|| ErrorPayload {
                details: None,
                window: None,
                resets_at: None,
                code: turn_error::HARNESS_DIVERGED.into(),
                message: format!(
                    "Codex reported {} that differs from Orch's request{}.",
                    data.change.replace('_', " "),
                    if data.next_turn {
                        " for future turns"
                    } else {
                        ""
                    }
                ),
                retryable: false,
            })
        });
        if let Some(error) = error {
            let reference = format!("{native_ref}-notice");
            if let Some(turn) = turn {
                out.push(started_event(
                    turn,
                    &reference,
                    stream,
                    parent,
                    ItemContent::Error(error.clone()),
                ));
            }
            let mut payload = serde_json::to_value(error).unwrap_or(Json::Null);
            payload["details"] =
                json!({"turn_id":data.turn_id,"change":data.change,"next_turn":data.next_turn});
            if data.change == "mcp_startup" {
                payload["details"]["server"] = json!(data.subject);
                payload["details"]["message"] = json!(data.value.get("message"));
            }
            out.push(SessionEvent::ItemCompleted(ItemCompleted {
                native_ref: reference,
                status: ItemStatus::Completed,
                payload,
                output_blob: None,
            }));
        }
    }

    fn status_updated(
        &mut self,
        method: &str,
        params: &Json,
        out: &mut Vec<SessionEvent>,
        ctx: &Context<'_>,
    ) {
        let thread = text(params, "threadId");
        let Some(stream) = self.stream_of(thread) else {
            return;
        };
        let turn = self.turn_for(thread);
        if thread != self.config.native_thread && turn.is_none() {
            return;
        }
        let parent = self
            .children
            .get(thread)
            .and_then(|child| child.parent_item.clone());
        let (change, subject, value, error) = if method == "mcpServer/startupStatus/updated" {
            let name = text(params, "name");
            let status = text(params, "status");
            if name.is_empty() || status.is_empty() {
                return;
            }
            let words = params.get("error").and_then(Json::as_str);
            let value = json!({"status":status,"message":words,"failure_reason":params.get("failureReason").and_then(Json::as_str),"definition_source":self.mcp_definitions.get(name).copied().unwrap_or("native"),"epoch":self.observation_epoch});
            let error = (status == "failed").then(|| ErrorPayload {
                details: None,
                window: None,
                resets_at: None,
                code: "mcp_server_failed".into(),
                message: format!(
                    "MCP server {name} failed to start: {}",
                    words.unwrap_or("the program gave no reason")
                ),
                retryable: false,
            });
            ("mcp_startup", Some(name.to_owned()), value, error)
        } else {
            let Some(status) = params.get("status").filter(|value| value.is_object()) else {
                return;
            };
            let value = json!({"type":status.get("type"),"active_flags":status.get("activeFlags")});
            ("session_status", None, value, None)
        };
        if let Some((serial, data)) =
            self.native_settings
                .state(thread, change, subject, value, turn, ctx.clock.time())
        {
            self.emit_harness_change(serial, &stream, parent, data, error, out);
        }
    }

    fn thread_closed(&mut self, params: &Json, out: &mut Vec<SessionEvent>, ctx: &Context<'_>) {
        let thread = text(params, "threadId");
        let Some(stream) = self.stream_of(thread) else {
            return;
        };
        let turn = self.turn_for(thread);
        let parent = self
            .children
            .get(thread)
            .and_then(|child| child.parent_item.clone());
        if let Some((serial, mut data)) = self.native_settings.state(
            thread,
            "session_lifecycle",
            None,
            json!("closed"),
            turn,
            ctx.clock.time(),
        ) {
            data.previous = orch_api_contract::usage::UsageMeasurement::Told {
                value: json!("opened"),
            };
            data.changed = true;
            self.emit_harness_change(serial, &stream, parent, data, None, out);
        }
        if thread == self.config.native_thread
            && (self.turn.is_some() || self.pending_turn.is_some())
        {
            self.turn = None;
            self.pending_turn = None;
            // Unloaded is not evidence that native tools or child processes ended.
            out.push(SessionEvent::SessionLost(SessionLost {
                expected: false,
                opening_id: self.config.opening_id,
                uncertain: false,
                reason: "Codex closed the session while a turn was running.".into(),
            }));
        }
    }

    /// An actual resume of a thread this process observed closing, with no fabricated active turn.
    pub fn resumed_after_close(&mut self, at: Time) -> Vec<SessionEvent> {
        let thread = self.config.native_thread.clone();
        let mut out = Vec::new();
        if let Some((serial, mut data)) = self.native_settings.state(
            &thread,
            "session_lifecycle",
            None,
            json!("resumed"),
            None,
            at,
        ) {
            data.previous = orch_api_contract::usage::UsageMeasurement::Told {
                value: json!("closed"),
            };
            data.changed = true;
            self.emit_harness_change(serial, MAIN_STREAM, None, data, None, &mut out);
        }
        out
    }

    /// Retain the opening answer until the next owned turn can name its real turn identity.
    #[must_use]
    pub fn with_opened_model(mut self, requested: &str, reported: Option<&str>) -> Self {
        self.requested_model = (!requested.trim().is_empty()).then(|| requested.to_owned());
        self.opened_model = reported
            .filter(|model| !model.trim().is_empty() && !requested.trim().is_empty())
            .map(|model| (requested.to_owned(), model.to_owned()));
        self.session_model = self
            .opened_model
            .clone()
            .filter(|(asked, actual)| asked != actual);
        self
    }

    /// A later explicit model choice needs its own native evidence, not the old opening answer.
    pub fn expect_turn_model(&mut self, turn_id: TurnId, model: &str) {
        self.requested_model = (!model.trim().is_empty()).then(|| model.to_owned());
        if self
            .session_model
            .as_ref()
            .is_some_and(|(asked, _)| asked != model)
        {
            self.session_model = None;
        }
        if self
            .opened_model
            .as_ref()
            .is_some_and(|(asked, _)| asked != model)
        {
            self.opened_model = None;
        }
        self.expect_turn(turn_id);
    }

    /// Gives up on the turn that runs if it has waited for too long: the harness has said nothing for
    /// `patience.silence` while only the model was awaited (no command runs, no person is asked), or it has
    /// announced for `patience.retrying` that it tries again, with no word of an answer between. The turn
    /// then ends as failed, with what is open closed, and the harness's own end of it, when it comes, is
    /// dropped. Gives the harness's id of the turn, which is to be interrupted, and the events.
    pub fn give_up_if_tired(
        &mut self,
        ctx: &Context<'_>,
        patience: &Patience,
        asking_a_person: bool,
    ) -> Option<(String, Vec<SessionEvent>)> {
        let now = ctx.clock.now();
        let turn = self.turn.as_ref()?;
        let secs_since = |since: Time| (now - since.get()).num_seconds();
        let waiting_for_more_than_the_model = asking_a_person
            || self.items.values().any(|item| {
                matches!(
                    item.kind,
                    ItemKind::Command | ItemKind::Tool | ItemKind::UserInput
                )
            });
        let trying = patience
            .retrying
            .zip(turn.retrying_since)
            .filter(|(after, since)| {
                secs_since(*since) >= i64::try_from(after.as_secs()).unwrap_or(i64::MAX)
            });
        let silent = patience
            .silence
            .filter(|_| !waiting_for_more_than_the_model)
            .zip(self.last_heard)
            .filter(|(after, heard)| {
                secs_since(*heard) >= i64::try_from(after.as_secs()).unwrap_or(i64::MAX)
            });
        let error = if let Some((_, since)) = trying {
            failure::gave_up_trying(&turn.notes, secs_since(since))
        } else if let Some((_, heard)) = silent {
            failure::gave_up_waiting(secs_since(heard))
        } else {
            return None;
        };
        let native = turn.native.clone();
        let thread = self.config.native_thread.clone();
        for mut request in self.requests.abort_all(&error.code, Some(&error.message)) {
            request.error_reason = error.reason.clone();
            request.upstream_status = error.status;
            if let Some(orch_agent_contract::requests::RequestOutcome::Error { said, .. }) =
                &mut request.outcome
            {
                *said = error.said.clone();
            }
            self.publish_request(request);
        }
        let mut out = Vec::new();
        self.finish_turn(
            &thread,
            TurnOutcome::Failed,
            ItemStatus::Failed,
            ctx,
            &mut out,
            |_, _| error,
        );
        self.foreign_turn = Some(native.clone());
        Some((native, out))
    }

    /// The row of the table of failures (see [`failure`]) that found the last failure of the session.
    #[must_use]
    pub fn last_failure_row(&self) -> Option<&'static str> {
        self.last_failure_row
    }

    /// The physical opening of this mapper, retained by a replay before it starts asynchronous reads.
    #[must_use]
    pub fn opening_id(&self) -> Id {
        self.config.opening_id
    }

    /// The thread of Orch.
    #[must_use]
    pub fn thread_id(&self) -> ThreadId {
        self.config.thread_id
    }

    /// The segment of the thread.
    #[must_use]
    pub fn segment_id(&self) -> Id {
        self.config.segment_id
    }

    /// The harness's id for the thread.
    #[must_use]
    pub fn native_thread(&self) -> &str {
        &self.config.native_thread
    }

    /// Whether `thread` is the session's own thread or one of its sub-agents'.
    #[must_use]
    pub fn follows(&self, thread: &str) -> bool {
        thread == self.config.native_thread || self.children.contains_key(thread)
    }

    /// Child identities declared by native spawn items or thread notices, for the process's routing table.
    pub fn child_threads(&self) -> impl Iterator<Item = &str> {
        self.children.keys().map(String::as_str)
    }

    /// Says that a turn of Orch is about to be started in the harness; its `turn/started` is the next.
    pub fn expect_turn(&mut self, turn_id: TurnId) {
        for request in self.requests.abort(
            &self.config.native_thread.clone(),
            "session_lost",
            Some("The previous turn ended before its request report."),
        ) {
            self.publish_request(request);
        }
        self.request_turn = Some(turn_id);
        self.pending_turn = Some(turn_id);
    }

    /// Records the moment the input is given to the harness, before awaiting its turn/start reply.
    pub fn request_asked(&mut self, at: Time) {
        self.requests.asked(&self.config.native_thread, at);
    }

    /// Raw model-request observations, carried separately from conversation events.
    pub fn take_requests(&mut self) -> Vec<(TurnId, UsageRequest)> {
        std::mem::take(&mut self.request_reports)
    }

    /// Takes back what [`Mapper::expect_turn`] said, when the harness did not accept the turn.
    pub fn forget_expected_turn(&mut self) {
        self.pending_turn = None;
    }

    /// Whether a turn is expected or runs.
    #[must_use]
    pub fn turn_in_progress(&self) -> bool {
        self.pending_turn.is_some() || self.turn.is_some()
    }

    /// The turn that runs: the neutral id and the harness's.
    #[must_use]
    pub fn running_turn(&self) -> Option<(TurnId, String)> {
        self.turn
            .as_ref()
            .map(|turn| (turn.id, turn.native.clone()))
    }

    /// Whether an open command was started by this turn, including one without a process id yet.
    #[must_use]
    pub fn owns_command(&self, turn: TurnId, item: &str) -> bool {
        self.items
            .get(item)
            .is_some_and(|open| open.kind == ItemKind::Command && open.command_turn == Some(turn))
    }

    /// The recorded turn of a native command, without guessing from the active turn.
    #[must_use]
    pub fn command_turn(&self, item: &str) -> Option<TurnId> {
        self.items
            .get(item)
            .filter(|open| open.kind == ItemKind::Command)
            .and_then(|open| open.command_turn)
    }

    /// Counts only open commands correlated to this exact stopped turn.
    #[must_use]
    pub fn open_commands(&self, turn: TurnId) -> i64 {
        i64::try_from(
            self.items
                .keys()
                .filter(|item| self.owns_command(turn, item))
                .count(),
        )
        .unwrap_or(i64::MAX)
    }

    /// Leaves commands whose end is not known open, with that uncertainty stated on their lines.
    pub fn commands_may_still_run(&mut self, turn: TurnId) -> Vec<SessionEvent> {
        let mut out = Vec::new();
        let mut ids: Vec<_> = self.items.keys().cloned().collect();
        ids.sort();
        for id in ids {
            if !self.owns_command(turn, &id) {
                continue;
            }
            if let Some(open) = self.items.get_mut(&id)
                && let Some(call) = open.call.as_mut()
            {
                call.title = format!("Command may still be running: {}", call.title);
                out.push(SessionEvent::ItemUpdated(ItemUpdated {
                    native_ref: id,
                    payload: json!({ "title": call.title }),
                }));
            }
        }
        out
    }

    /// The turn that runs, as a neutral id.
    #[must_use]
    pub fn current_turn_id(&self) -> Option<TurnId> {
        self.turn.as_ref().map(|turn| turn.id)
    }

    /// The changes of the file-change item `item`, as it was last reported, if it is open.
    #[must_use]
    pub fn file_changes_of(&self, item: &str) -> Vec<FileChange> {
        self.items
            .get(item)
            .and_then(|open| open.call.as_ref())
            .and_then(|call| match &call.tool {
                ToolPayload::FileChange { changes } => Some(changes.clone()),
                _ => None,
            })
            .unwrap_or_default()
    }

    fn stream_of(&self, thread: &str) -> Option<String> {
        if thread == self.config.native_thread {
            Some(MAIN_STREAM.to_owned())
        } else if self.children.contains_key(thread) {
            Some(sub_stream(thread))
        } else {
            None
        }
    }

    fn turn_for(&self, thread: &str) -> Option<TurnId> {
        if thread == self.config.native_thread {
            self.turn.as_ref().map(|turn| turn.id)
        } else {
            self.children.get(thread).and_then(|child| child.turn_id)
        }
    }

    /// Observe an unfamiliar scoped notification without copying its private body or taking an action.
    pub fn unrecognized(
        &mut self,
        method: &str,
        params: &Json,
        ctx: &Context<'_>,
    ) -> Vec<SessionEvent> {
        let thread = text(params, "threadId");
        let Some(stream) = self.stream_of(thread) else {
            return Vec::new();
        };
        let turn = params
            .get("turnId")
            .and_then(Json::as_str)
            .and_then(|native| {
                if thread == self.config.native_thread {
                    self.turn
                        .as_ref()
                        .filter(|turn| turn.native == native)
                        .map(|turn| turn.id)
                } else {
                    self.children
                        .get(thread)
                        .filter(|child| child.native_turn.as_deref() == Some(native))
                        .and_then(|child| child.turn_id)
                }
            });
        let parent = self
            .children
            .get(thread)
            .and_then(|child| child.parent_item.clone());
        self.unrecognized_sequence = self.unrecognized_sequence.saturating_add(1);
        let mut events = orch_agent_contract::observations::unrecognized_event(
            "Codex",
            method,
            self.unrecognized_sequence,
            turn,
            ctx.clock.time(),
        )
        .unwrap_or_default();
        // The helper's counter is session-local; the epoch keeps a later resume's ids disjoint.
        for event in &mut events {
            match event {
                SessionEvent::ItemStarted(item) => {
                    item.native_ref = format!("{}-{}", self.observation_epoch, item.native_ref);
                    item.stream.clone_from(&stream);
                    item.parent_native_ref.clone_from(&parent);
                }
                SessionEvent::ItemCompleted(item) => {
                    item.native_ref = format!("{}-{}", self.observation_epoch, item.native_ref);
                }
                _ => {}
            }
        }
        events
    }

    /// A process-level parse error has no reliable turn identity. Never assign it to the active turn.
    pub fn malformed_frame(&mut self, text: Option<&str>) -> SessionEvent {
        self.unrecognized_sequence = self.unrecognized_sequence.saturating_add(1);
        SessionEvent::ItemCompleted(ItemCompleted {
            native_ref: format!(
                "{}-malformed-frame-{}",
                self.observation_epoch, self.unrecognized_sequence
            ),
            status: ItemStatus::Completed,
            payload: json!({
                "code":"malformed_native_frame",
                "message": text.map_or_else(
                    || "Codex emitted a malformed protocol frame. Its text is unavailable because the process serves several sessions.".to_owned(),
                    |text| format!("Codex emitted a malformed protocol frame: {text}"),
                ),
                "retryable":false,
                "details":{"turn_id":null,"origin":"native_transport"},
            }),
            output_blob: None,
        })
    }

    /// The events a notification of the harness comes to. `method` and `params` are as the harness sent
    /// them; a notification that is not of this session, or means nothing to Orch, gives none.
    pub fn handle(&mut self, method: &str, params: &Json, ctx: &Context<'_>) -> Vec<SessionEvent> {
        let arrived = ctx.clock.time();
        let mut out = Vec::new();
        self.last_heard = Some(ctx.clock.time());
        // A repeated start names the same owned turn. Keep its completion and request/retry state intact.
        if method == "turn/started"
            && text(params, "threadId") == self.config.native_thread
            && self.turn.as_ref().is_some_and(|turn| {
                Some(turn.native.as_str()) == params.pointer("/turn/id").and_then(Json::as_str)
            })
        {
            return out;
        }
        match method {
            "thread/closed" => self.thread_closed(params, &mut out, ctx),
            "mcpServer/startupStatus/updated" | "thread/status/changed" => {
                self.status_updated(method, params, &mut out, ctx)
            }
            "thread/settings/updated" => self.settings_updated(params, &mut out, ctx),
            "thread/environment/connected"
            | "thread/environment/disconnected"
            | "model/safetyBuffering/updated"
            | "thread/goal/updated"
            | "thread/goal/cleared" => self.automation_updated(method, params, &mut out, ctx),
            "hook/started" | "hook/completed" => self.hook_updated(method, params, &mut out, ctx),
            "thread/started" => self.thread_started(params, &mut out),
            "turn/started" => self.turn_started(params, &mut out),
            "turn/completed" => self.turn_completed(params, &mut out, ctx),
            "item/started" => self.item_started(params, &mut out, ctx),
            "item/completed" => self.item_completed(params, &mut out, ctx),
            "item/agentMessage/delta" => self.text_delta(params, DeltaField::Text, &mut out),
            "item/reasoning/summaryTextDelta" => {
                self.text_delta(params, DeltaField::Summary, &mut out);
            }
            "item/reasoning/textDelta" => self.text_delta(params, DeltaField::Summary, &mut out),
            "item/reasoning/summaryPartAdded" => self.summary_part(params, &mut out),
            "item/commandExecution/outputDelta" => self.output_delta(params, &mut out, ctx),
            "item/fileChange/patchUpdated" => self.patch_updated(params, &mut out),
            "turn/plan/updated" => self.plan_updated(params, &mut out),
            "turn/diff/updated" => self.turn_diff_updated(params, &mut out, ctx),
            // Codex has one local receipt; Orch tracks reading independently for every person.
            "thread/readState/changed" => {}
            "thread/tokenUsage/updated" => self.usage_updated(params, &mut out),
            "item/plan/delta" => self.plan_delta(params, &mut out),
            "item/autoApprovalReview/started" | "item/autoApprovalReview/completed" => {
                self.auto_review(method, params, &mut out, ctx);
            }
            "thread/compacted" => self.compacted(params, &mut out, ctx),
            "model/rerouted" => self.rerouted(params, &mut out),
            "thread/name/updated" => Self::named(params, &self.config.native_thread, &mut out),
            "error" => self.error(params, &mut out, ctx),
            "warning" if failure::row_name(params) == "credential_refused" => {
                self.error(params, &mut out, ctx);
            }
            // Words that Codex addresses to the person, in a notice of their own: shown as its other warnings are.
            "warning"
            | "guardianWarning"
            | "modelProvider/authRecoveryStarted"
            | "modelProvider/authRecoveryCompleted" => self.runtime_warning(params, &mut out, ctx),
            // What Codex's own interface keeps up for itself, or a feature Orch does not start: the thread store's
            // bookkeeping, a running call's transient progress, the input an agent types into a command's terminal,
            // a request's moderation facts, the realtime voice session. None carries a sentence for the person; the raw
            // event log holds each frame. Only a notification that the pinned schema does not declare is unfamiliar.
            "thread/archived"
            | "thread/unarchived"
            | "thread/deleted"
            | "thread/reverted"
            | "thread/section/changed"
            | "thread/attachment/updated"
            | "thread/prediction/updated"
            | "thread/queue/changed"
            | "thread/project/updated"
            | "autoApprovalReview/strictReviewRequired"
            | "item/commandExecution/terminalInteraction"
            | "item/fileChange/outputDelta"
            | "item/mcpToolCall/progress"
            | "mcpServer/oauthLogin/completed"
            | "model/verification"
            | "turn/moderationMetadata"
            | "thread/realtime/started"
            | "thread/realtime/itemAdded"
            | "thread/realtime/item/started"
            | "thread/realtime/item/transcript/delta"
            | "thread/realtime/item/completed"
            | "thread/realtime/transcript/delta"
            | "thread/realtime/transcript/done"
            | "thread/realtime/outputAudio/delta"
            | "thread/realtime/sdp"
            | "thread/realtime/error"
            | "thread/realtime/closed" => {}
            _ => out.extend(self.unrecognized(method, params, ctx)),
        }
        self.observe_request(method, params, arrived, &out);
        if !self.background_changes.is_empty() {
            out.push(SessionEvent::BackgroundTasks(
                orch_agent_contract::background::BackgroundTasks {
                    self_waking: false,
                    native_idle: false,
                    tasks: std::mem::take(&mut self.background_changes),
                    native_wake: None,
                },
            ));
        }
        out
    }

    pub(crate) fn observe_request(
        &mut self,
        method: &str,
        params: &Json,
        arrived: Time,
        out: &[SessionEvent],
    ) {
        if !self.follows(text(params, "threadId")) {
            return;
        }
        if method == "error" && !text(params, "turnId").is_empty() {
            let thread = text(params, "threadId");
            let native = text(params, "turnId");
            let owns = if thread == self.config.native_thread {
                self.turn.as_ref().is_some_and(|turn| turn.native == native)
                    || out
                        .iter()
                        .any(|event| matches!(event, SessionEvent::TurnCompleted(_)))
            } else {
                self.children.get(thread).is_some_and(|child| {
                    child
                        .native_turn
                        .as_deref()
                        .is_none_or(|turn| turn == native)
                })
            };
            if !owns {
                return;
            }
        }
        if method == "thread/tokenUsage/updated"
            && text(params, "threadId") == self.config.native_thread
            && self
                .turn
                .as_ref()
                .is_none_or(|turn| turn.native != text(params, "turnId"))
        {
            return;
        }
        let error = out.iter().find_map(|event| match event {
            SessionEvent::TurnCompleted(t) => t.error.as_ref(),
            _ => None,
        });
        let status = text(params.pointer("/turn").unwrap_or(&Json::Null), "status");
        let code = error
            .map(|e| e.code.as_str())
            .unwrap_or(if status == "interrupted" {
                "forced"
            } else if status == "failed" {
                "harness_error"
            } else {
                "done"
            });
        let mut requests = self.requests.observe(
            method,
            params,
            arrived,
            Some((code, error.map(|e| e.message.as_str()))),
        );
        if method == "turn/completed" && text(params, "threadId") == self.config.native_thread {
            requests.extend(self.requests.abort(
                &self.config.native_thread,
                code,
                error.map(|e| e.message.as_str()),
            ));
        }
        for mut request in requests {
            if request.subagent
                && let Some(turn) = self
                    .children
                    .get(text(params, "threadId"))
                    .and_then(|child| child.turn_id)
            {
                self.request_owners
                    .entry(request.id.clone())
                    .or_insert(turn);
            }
            if let Some(error) = error
                && matches!(
                    request.outcome,
                    Some(orch_agent_contract::requests::RequestOutcome::Error { .. })
                )
            {
                request.error_reason = request.error_reason.or_else(|| error.reason.clone());
                request.upstream_status = request.upstream_status.or(error.status);
            }
            if let Some(orch_agent_contract::requests::RequestOutcome::Error { said, .. }) =
                &mut request.outcome
                && let Some(words) = error.and_then(|error| error.said.clone())
            {
                *said = Some(words);
            }
            self.publish_request(request);
        }
    }

    fn publish_request(&mut self, request: UsageRequest) {
        let turn_id = if request.subagent {
            let owner = self.request_owners.get(&request.id).copied().or_else(|| {
                request
                    .id
                    .rsplit_once(':')
                    .and_then(|(thread, _)| self.children.get(thread))
                    .and_then(|child| child.turn_id)
            });
            if let Some(owner) = owner {
                self.request_owners
                    .entry(request.id.clone())
                    .or_insert(owner);
            }
            owner
        } else {
            self.request_turn
        };
        let Some(turn_id) = turn_id else {
            return;
        };
        if request.subagent && request.outcome.is_some() && request.tokens.total_tokens.is_some() {
            self.request_owners.remove(&request.id);
        }
        self.request_reports.push((turn_id, request));
    }

    // -- threads -------------------------------------------------------------------------------------

    pub(crate) fn background_running(&self) -> bool {
        self.background_records
            .values()
            .any(|task| task.state == orch_agent_contract::background::BackgroundTaskState::Running)
    }

    fn record_background(&mut self, task: orch_agent_contract::background::BackgroundTask) {
        let key = format!(
            "{}:{}",
            if task.kind == orch_agent_contract::background::BackgroundTaskKind::Command {
                "command"
            } else {
                "agent"
            },
            task.id
        );
        if self.background_records.get(&key) == Some(&task) {
            return;
        }
        self.background_records.insert(key, task.clone());
        self.background_changes.push(task);
    }

    fn command_background(
        &self,
        id: &str,
    ) -> Option<orch_agent_contract::background::BackgroundTask> {
        use orch_agent_contract::background::{
            BackgroundTask, BackgroundTaskKind, BackgroundTaskState,
        };
        let item = self.items.get(id)?;
        let call = item.call.as_ref()?;
        let ToolPayload::Command {
            command,
            process_id,
            ..
        } = &call.tool
        else {
            return None;
        };
        Some(BackgroundTask {
            id: id.to_owned(),
            run_id: None,
            native_item_ref: id.to_owned(),
            origin_turn: item.command_turn?,
            kind: BackgroundTaskKind::Command,
            label: command.clone(),
            name: None,
            nickname: None,
            role: None,
            state: BackgroundTaskState::Running,
            exit_code: None,
            can_end: self.background_control && process_id.is_some(),
        })
    }

    fn record_child_background(&mut self, id: &str, state: SubagentState) {
        use orch_agent_contract::background::{
            BackgroundTask, BackgroundTaskKind, BackgroundTaskState,
        };
        let Some(child) = self.children.get(id) else {
            return;
        };
        let (Some(origin), Some(item)) = (child.turn_id, child.parent_item.as_ref()) else {
            return;
        };
        let task = BackgroundTask {
            id: format!("child:{id}:{origin}"),
            run_id: None,
            native_item_ref: item.clone(),
            origin_turn: origin,
            kind: BackgroundTaskKind::Subagent,
            label: child
                .name
                .clone()
                .or_else(|| child.nickname.clone())
                .or_else(|| child.path.clone())
                .unwrap_or_else(|| id.to_owned()),
            name: child.name.clone(),
            nickname: child.nickname.clone(),
            role: child.role.clone(),
            state: match state {
                SubagentState::Running => BackgroundTaskState::Running,
                SubagentState::Completed => BackgroundTaskState::Completed,
                SubagentState::Failed => BackgroundTaskState::Failed,
                SubagentState::Interrupted => BackgroundTaskState::Stopped,
            },
            exit_code: None,
            can_end: false,
        };
        self.record_background(task);
    }

    fn child_metadata(&mut self, id: &str, out: &mut Vec<SessionEvent>) {
        let Some(child) = self.children.get_mut(id) else {
            return;
        };
        let Some(spawn) = child.parent_item.clone() else {
            return;
        };
        let name = child
            .name
            .clone()
            .or_else(|| child.nickname.clone())
            .or_else(|| child.path.clone());
        if child.reported_name == name && child.reported_role == child.role {
            return;
        }
        child.reported_name = name.clone();
        child.reported_role = child.role.clone();
        let mut tool = json!({});
        if let Some(name) = name {
            tool["name"] = json!(name);
        }
        if let Some(role) = &child.role {
            tool["role"] = json!(role);
        }
        if tool.as_object().is_some_and(|tool| !tool.is_empty()) {
            out.push(SessionEvent::ItemUpdated(ItemUpdated {
                native_ref: spawn,
                payload: json!({"tool":tool}),
            }));
        }
        self.record_child_background(
            id,
            self.child_states
                .get(id)
                .copied()
                .unwrap_or(SubagentState::Running),
        );
    }

    fn thread_started(&mut self, params: &Json, out: &mut Vec<SessionEvent>) {
        let thread = params.get("thread").unwrap_or(&Json::Null);
        let id = text(thread, "id");
        let parent = text(thread, "parentThreadId");
        if id.is_empty() || parent.is_empty() || id == self.config.native_thread {
            return;
        }
        if self.follows(parent) && !self.children.contains_key(id) {
            let parent_item = self.open_spawn.clone();
            if let Some(item) = &parent_item {
                self.spawn_items.insert(id.to_owned(), item.clone());
            }
            self.children.insert(
                id.to_owned(),
                Child {
                    parent_item,
                    turn_id: self.turn.as_ref().map(|turn| turn.id),
                    name: None,
                    nickname: None,
                    role: None,
                    path: None,
                    native_turn: None,
                    reported_name: None,
                    reported_role: None,
                },
            );
        }
        if let Some(child) = self.children.get_mut(id) {
            if let Some(name) = opt_text(thread, "name") {
                child.name = Some(name);
            }
            if let Some(name) = opt_text(thread, "agentNickname") {
                child.nickname = Some(name);
            }
            if let Some(role) = opt_text(thread, "agentRole") {
                child.role = Some(role);
            }
            self.child_metadata(id, out);
        }
    }

    fn spawn_children(&mut self, item: &Json, parent_thread: &str) {
        if text(item, "type") != "collabAgentToolCall" || text(item, "tool") != "spawnAgent" {
            return;
        }
        let spawn = text(item, "id");
        if spawn.is_empty() {
            return;
        }
        let turn_id = self.turn_for(parent_thread);
        for child in item
            .get("receiverThreadIds")
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
            .filter_map(Json::as_str)
        {
            if child.is_empty() || child == self.config.native_thread || child == parent_thread {
                continue;
            }
            // The final native spawn identity wins over a tentative association from an earlier notice.
            self.spawn_items.insert(child.to_owned(), spawn.to_owned());
            self.children.insert(
                child.to_owned(),
                Child {
                    parent_item: Some(spawn.to_owned()),
                    turn_id: turn_id
                        .or_else(|| self.children.get(child).and_then(|child| child.turn_id)),
                    name: self
                        .children
                        .get(child)
                        .and_then(|child| child.name.clone()),
                    nickname: self
                        .children
                        .get(child)
                        .and_then(|child| child.nickname.clone()),
                    role: self
                        .children
                        .get(child)
                        .and_then(|child| child.role.clone()),
                    path: self
                        .children
                        .get(child)
                        .and_then(|child| child.path.clone()),
                    native_turn: self
                        .children
                        .get(child)
                        .and_then(|child| child.native_turn.clone()),
                    reported_name: self
                        .children
                        .get(child)
                        .and_then(|child| child.reported_name.clone()),
                    reported_role: self
                        .children
                        .get(child)
                        .and_then(|child| child.reported_role.clone()),
                },
            );
            self.record_child_background(
                child,
                self.child_states
                    .get(child)
                    .copied()
                    .unwrap_or(SubagentState::Running),
            );
        }
    }

    /// A new input to an idle retained child belongs to the input sending it, not its old spawn.
    fn resume_children(&mut self, item: &Json, parent_thread: &str) {
        if text(item, "type") != "collabAgentToolCall"
            || !matches!(text(item, "tool"), "sendInput" | "resumeAgent")
        {
            return;
        }
        let Some(origin) = self.turn_for(parent_thread) else {
            return;
        };
        let source = text(item, "id");
        for id in item
            .get("receiverThreadIds")
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
            .filter_map(Json::as_str)
        {
            if self.child_states.get(id) == Some(&SubagentState::Running) {
                continue;
            }
            let Some(child) = self.children.get_mut(id) else {
                continue;
            };
            child.parent_item = Some(source.to_owned());
            child.turn_id = Some(origin);
            child.native_turn = None;
            self.spawn_items.insert(id.to_owned(), source.to_owned());
            self.child_states
                .insert(id.to_owned(), SubagentState::Running);
            self.record_child_background(id, SubagentState::Running);
        }
    }

    fn named(params: &Json, native_thread: &str, out: &mut Vec<SessionEvent>) {
        if text(params, "threadId") != native_thread {
            return;
        }
        let title = text(params, "threadName");
        if !title.is_empty() {
            out.push(SessionEvent::SessionTitle(SessionTitle {
                title: title.chars().take(TITLE_MAX_CHARS).collect(),
            }));
        }
    }

    // -- turns ---------------------------------------------------------------------------------------

    fn turn_started(&mut self, params: &Json, out: &mut Vec<SessionEvent>) {
        if text(params, "threadId") != self.config.native_thread {
            if let Some(child) = self.children.get_mut(text(params, "threadId")) {
                let native = opt_text(params.get("turn").unwrap_or(&Json::Null), "id");
                let changed = child.native_turn != native;
                child.native_turn = native;
                if changed {
                    self.child_models.remove(text(params, "threadId"));
                }
            }
            return;
        }
        let native = text(params.get("turn").unwrap_or(&Json::Null), "id").to_owned();
        if native.is_empty() {
            return;
        }
        let Some(id) = self.pending_turn.take() else {
            tracing::debug!(turn = %native, "a turn started that Orch did not ask for; its events are not reported");
            self.foreign_turn = Some(native);
            return;
        };
        self.foreign_turn = None;
        self.turn = Some(TurnState {
            id,
            native: native.clone(),
            usage: TokenUsage::default(),
            subagents: TokenUsage::default(),
            by_subagent: BTreeMap::new(),
            plan_started: false,
            plan_text: None,
            compaction_item: None,
            notes: Notes::default(),
            failure: None,
            retrying_since: None,
            ran_on: None,
            reroute_ref: None,
            native_counts: BTreeMap::new(),
            native_seen: Default::default(),
        });
        out.push(SessionEvent::TurnStarted(TurnStarted {
            turn_id: id,
            native_turn_ref: native,
        }));
        if let Some((from, to)) = self.session_model.clone()
            && let Some(turn) = &self.turn
        {
            let answered = json!({"threadId":self.config.native_thread,"turnId":turn.native,
                "fromModel":from,"toModel":to});
            self.rerouted(&answered, out);
        }
    }

    fn turn_completed(&mut self, params: &Json, out: &mut Vec<SessionEvent>, ctx: &Context<'_>) {
        let thread = text(params, "threadId");
        let turn = params.get("turn").unwrap_or(&Json::Null);
        let native = text(turn, "id");
        let status = text(turn, "status");
        let (outcome, item_status) = match status {
            "completed" => (TurnOutcome::Completed, ItemStatus::Completed),
            "interrupted" => (TurnOutcome::Interrupted, ItemStatus::Cancelled),
            _ => (TurnOutcome::Failed, ItemStatus::Failed),
        };
        if thread != self.config.native_thread {
            if let Some(child) = self.children.get(thread) {
                if child.native_turn.as_deref().is_some_and(|id| id != native) {
                    return;
                }
                self.close_items_of(thread, item_status, false, out);
                self.child_changed(
                    thread,
                    match outcome {
                        TurnOutcome::Completed => SubagentState::Completed,
                        TurnOutcome::Interrupted => SubagentState::Interrupted,
                        TurnOutcome::Failed => SubagentState::Failed,
                    },
                    None,
                    out,
                );
            }
            return;
        }
        if self.foreign_turn.as_deref() == Some(native) {
            self.foreign_turn = None;
            return;
        }
        if self
            .turn
            .as_ref()
            .is_none_or(|state| state.native != native)
        {
            return;
        }
        self.finish_turn(thread, outcome, item_status, ctx, out, |mapper, state| {
            if status != "failed" {
                return TurnError::new(
                    turn_error::HARNESS_ERROR,
                    "the harness returned an unrecognized turn status",
                    false,
                )
                .saying(status);
            }
            // What the turn ends with is read from the error it carries; the one the harness reported
            // as it happened is what is left where the turn carries none.
            turn.get("error")
                .filter(|error| error.is_object())
                .map(|error| {
                    mapper.last_failure_row = Some(failure::row_name(error));
                    failure::classify(
                        error,
                        &state.notes,
                        ctx.windows,
                        ctx.clock.now(),
                        &chrono::Local,
                    )
                })
                .or_else(|| state.failure.clone())
                .unwrap_or_else(|| {
                    TurnError::new(
                        turn_error::HARNESS_ERROR,
                        "the turn failed without a reason from the harness",
                        false,
                    )
                })
        });
    }

    /// Ends the turn that runs: what is open is closed with `item_status`, and the turn completes with
    /// `outcome`, and, for a failure, with the error `error_of` makes of the turn's state.
    fn finish_turn(
        &mut self,
        thread: &str,
        outcome: TurnOutcome,
        item_status: ItemStatus,
        ctx: &Context<'_>,
        out: &mut Vec<SessionEvent>,
        error_of: impl FnOnce(&mut Self, &TurnState) -> TurnError,
    ) {
        self.close_items_of(thread, item_status, true, out);
        let Some(state) = self.turn.take() else {
            return;
        };
        self.last_owned_turn = Some((state.native.clone(), state.id));
        if state.compaction_item.is_some() {
            out.push(SessionEvent::TurnPhase(TurnPhase {
                turn_id: state.id,
                retry_attempt: None,
                kind: TurnPhaseKind::Working,
                at: ctx.clock.time(),
            }));
        }
        if state.plan_started {
            out.push(SessionEvent::ItemCompleted(ItemCompleted {
                native_ref: plan_ref(&state.native),
                status: item_status,
                payload: Json::Null,
                output_blob: None,
            }));
        }
        let error = (outcome == TurnOutcome::Failed).then(|| error_of(self, &state));
        out.push(SessionEvent::TurnCompleted(TurnCompleted {
            turn_id: state.id,
            status: outcome,
            error,
        }));
    }

    /// Completes the items of a thread that are still open. A command whose process goes on is left open
    /// and marked, when `keep_background` says so: Codex completes it when the process ends.
    fn close_items_of(
        &mut self,
        thread: &str,
        status: ItemStatus,
        keep_background: bool,
        out: &mut Vec<SessionEvent>,
    ) {
        let Some(stream) = self.stream_of(thread) else {
            return;
        };
        let mut ids: Vec<String> = self
            .items
            .iter()
            .filter(|(_, item)| {
                item.stream == stream
                    && (!keep_background
                        || self
                            .turn
                            .as_ref()
                            .is_none_or(|turn| item.turn_id == turn.id))
            })
            .map(|(id, _)| id.clone())
            .collect();
        ids.sort();
        for id in ids {
            let goes_on = self
                .items
                .get(&id)
                .is_some_and(|item| item.kind == ItemKind::Command);
            if keep_background && goes_on {
                if let Some(item) = self.items.get_mut(&id)
                    && !item.background
                {
                    item.background = true;
                    if let Some(call) = item.call.as_mut() {
                        if let ToolPayload::Command { background, .. } = &mut call.tool {
                            *background = true;
                        }
                        out.push(SessionEvent::ItemUpdated(ItemUpdated {
                            native_ref: id.clone(),
                            payload: json!({ "tool": call.tool }),
                        }));
                    }
                }
                if let Some(task) = self.command_background(&id) {
                    self.record_background(task);
                }
                continue;
            }
            self.complete_cut_short(&id, status, out);
        }
    }

    /// Completes an item that ends without the harness saying so, with what it had so far.
    fn complete_cut_short(&mut self, id: &str, status: ItemStatus, out: &mut Vec<SessionEvent>) {
        let Some(mut item) = self.items.remove(id) else {
            return;
        };
        if item.web_wait_expired {
            return;
        }
        if self.pending_starts.remove(id).is_some() {
            return;
        }
        let mut captured_blob = None;
        let payload = match item.kind {
            ItemKind::AgentMessage => serde_json::to_value(AgentMessagePayload {
                text: item.text,
                text_len: item.text_chars,
                phase: item.phase,
            }),
            ItemKind::Reasoning => serde_json::to_value(ReasoningPayload {
                hidden: item.text.is_empty(),
                summary: item.text,
                text_len: item.text_chars,
            }),
            ItemKind::Command | ItemKind::Tool | ItemKind::UserInput => match item.call.take() {
                Some(mut call) => {
                    if let ToolPayload::Command { output, .. } = &mut call.tool {
                        let retained = match item.capture.as_ref().map(OutputCapture::finish) {
                            Some(Ok((output, blob))) => {
                                captured_blob = blob;
                                output
                            }
                            Some(Err(error)) => {
                                tracing::warn!(%error,"native output capture is unavailable");
                                item.output.clone()
                            }
                            None => item.output.clone(),
                        };
                        *output = retained.clone();
                        call.raw.output = Some(retained);
                    }
                    serde_json::to_value(call)
                }
                None => Ok(Json::Null),
            },
        }
        .unwrap_or(Json::Null);
        out.push(SessionEvent::ItemCompleted(ItemCompleted {
            native_ref: id.to_owned(),
            status,
            payload,
            output_blob: captured_blob,
        }));
    }

    // -- items ---------------------------------------------------------------------------------------

    /// Codex reports this call as a server request, without item/started or item/completed.
    /// Keep that observed request in the same item lifecycle as ordinary native calls.
    pub fn user_input_requested(
        &mut self,
        params: &Json,
        title: &str,
        now: Time,
    ) -> Option<SessionEvent> {
        let id = text(params, "itemId");
        let turn = self.turn.as_ref()?;
        if id.is_empty() || self.items.contains_key(id) || text(params, "turnId") != turn.native {
            return None;
        }
        let call = ToolCallPayload {
            tool: ToolPayload::Other {
                name: "request_user_input".into(),
                arguments: Some(params.clone()),
                result: None,
            },
            title: title.to_owned(),
            started_at: now,
            duration_ms: None,
            raw: RawCall {
                name: "item/tool/requestUserInput".into(),
                input: OutputRef::of(&params.to_string()),
                output: None,
                is_error: false,
            },
        };
        let mut open = OpenItem::new(ItemKind::UserInput, MAIN_STREAM, now, turn.id);
        open.call = Some(call.clone());
        self.items.insert(id.to_owned(), open);
        Some(started_event(
            turn.id,
            id,
            MAIN_STREAM,
            None,
            ItemContent::ToolCall(call),
        ))
    }

    /// Retain the actual written response, without claiming the harness has resolved it yet.
    pub fn user_input_answered(&mut self, id: &str, response: &Json) {
        let Some(open) = self
            .items
            .get_mut(id)
            .filter(|item| item.kind == ItemKind::UserInput)
        else {
            return;
        };
        if let Some(call) = &mut open.call {
            call.raw.output = Some(OutputRef::of(&response.to_string()));
            if let ToolPayload::Other { result, .. } = &mut call.tool {
                *result = Some(response.clone());
            }
        }
    }

    /// Only serverRequest/resolved confirms an answer; an unobserved answer is cancellation.
    pub fn user_input_resolved(&mut self, id: &str, now: Time) -> Vec<SessionEvent> {
        let Some(open) = self
            .items
            .get_mut(id)
            .filter(|item| item.kind == ItemKind::UserInput)
        else {
            return Vec::new();
        };
        let status = if let Some(call) = &mut open.call {
            call.duration_ms = Some((now.unix_millis() - open.started_at.unix_millis()).max(0));
            if call.raw.output.is_some() {
                ItemStatus::Completed
            } else {
                ItemStatus::Cancelled
            }
        } else {
            ItemStatus::Cancelled
        };
        let mut out = Vec::new();
        self.complete_cut_short(id, status, &mut out);
        out
    }

    fn item_started(&mut self, params: &Json, out: &mut Vec<SessionEvent>, ctx: &Context<'_>) {
        let thread = text(params, "threadId");
        let Some(stream) = self.stream_of(thread) else {
            return;
        };
        let Some(turn_id) = self.turn_for(thread) else {
            return;
        };
        let item = params.get("item").unwrap_or(&Json::Null);
        let id = text(item, "id");
        if id.is_empty() || self.items.contains_key(id) {
            return;
        }
        self.resume_children(item, thread);
        let started_at = params
            .get("startedAtMs")
            .and_then(Json::as_i64)
            .and_then(time_of_millis)
            .unwrap_or_else(|| ctx.clock.time());
        let parent = self
            .children
            .get(thread)
            .and_then(|child| child.parent_item.clone());
        let kind = text(item, "type");
        if kind == "imageGeneration"
            && !self.owns_active_turn(params)
            && !self.children.get(thread).is_some_and(|child| {
                child.native_turn.as_deref() == Some(text(params, "turnId"))
                    && child.turn_id.is_some()
            })
        {
            out.extend(self.unrecognized("item/started", params, ctx));
            return;
        }
        if !matches!(
            kind,
            "userMessage" | "hookPrompt" | "functionCallOutput" | "plan" | "contextCompaction"
        ) && let Some(turn) = self.turn.as_mut()
        {
            turn.notes.streamed = true;
            turn.retrying_since = None;
        }
        match kind {
            "userMessage" | "functionCallOutput" => {}
            "hookPrompt" => self.hook_prompt(params, out, ctx),
            "plan" => {
                if self.owns_active_turn(params) {
                    if self
                        .turn
                        .as_ref()
                        .and_then(|turn| turn.plan_text.as_ref())
                        .is_some_and(|(active, _)| active == id)
                    {
                        return;
                    }
                    let body = text(item, "text").to_owned();
                    if let Some(turn) = &mut self.turn {
                        turn.plan_text = Some((id.to_owned(), body.clone()));
                    }
                    self.put_plan(
                        PlanPayload {
                            explanation: Some(body),
                            steps: Vec::new(),
                        },
                        out,
                    );
                }
            }
            "contextCompaction" => {
                if self.owns_active_turn(params)
                    && let Some(turn) = self.turn.as_mut()
                {
                    turn.compaction_item = Some(id.to_owned());
                    out.push(SessionEvent::TurnPhase(TurnPhase {
                        turn_id,
                        retry_attempt: None,
                        kind: TurnPhaseKind::Compacting,
                        at: started_at,
                    }));
                }
            }
            "agentMessage" => {
                let body = text(item, "text").to_owned();
                let chars = count_chars(&body);
                let phase = message_phase(item);
                let mut open = OpenItem::new(ItemKind::AgentMessage, &stream, started_at, turn_id);
                open.text.clone_from(&body);
                open.text_chars = chars;
                open.phase = phase;
                self.items.insert(id.to_owned(), open);
                out.push(started_event(
                    turn_id,
                    id,
                    &stream,
                    parent,
                    ItemContent::AgentMessage(AgentMessagePayload {
                        text: body,
                        text_len: chars,
                        phase,
                    }),
                ));
            }
            "reasoning" => {
                let summary = reasoning_summary(item);
                let chars = count_chars(&summary);
                let mut open = OpenItem::new(ItemKind::Reasoning, &stream, started_at, turn_id);
                open.text.clone_from(&summary);
                open.text_chars = chars;
                open.summary_parts = item
                    .get("summary")
                    .and_then(Json::as_array)
                    .map_or(0, |parts| i64::try_from(parts.len()).unwrap_or(i64::MAX));
                self.items.insert(id.to_owned(), open);
                let started = started_event(
                    turn_id,
                    id,
                    &stream,
                    parent,
                    ItemContent::Reasoning(ReasoningPayload {
                        summary,
                        text_len: chars,
                        hidden: false,
                    }),
                );
                if chars == 0 {
                    self.pending_starts.insert(id.to_owned(), started);
                } else {
                    out.push(started);
                }
            }
            _ => {
                let Some((call, _)) = self.tool_call(item, started_at, None, ctx) else {
                    return;
                };
                let is_command = kind == "commandExecution";
                let mut open = OpenItem::new(
                    if is_command {
                        ItemKind::Command
                    } else {
                        ItemKind::Tool
                    },
                    &stream,
                    started_at,
                    turn_id,
                );
                if is_command {
                    open.command_turn = self
                        .turn
                        .as_ref()
                        .filter(|turn| turn.native == text(params, "turnId"))
                        .map(|turn| turn.id);
                }
                open.call = Some(call.clone());
                if kind == "webSearch" {
                    open.web_wait_started = Some(ctx.clock.time());
                }
                if matches!(kind, "webSearch" | "imageGeneration") {
                    let native_turn = text(params, "turnId");
                    if !native_turn.is_empty() {
                        open.native_source = Some((thread.into(), native_turn.into()));
                    }
                    open.native_model = if thread == self.config.native_thread {
                        self.turn
                            .as_ref()
                            .filter(|turn| turn.id == turn_id)
                            .and_then(|turn| turn.ran_on.clone())
                    } else {
                        self.child_models.get(thread).cloned()
                    };
                }
                if kind == "collabAgentToolCall" && text(item, "tool") == "spawnAgent" {
                    self.open_spawn = Some(id.to_owned());
                    self.spawn_children(item, thread);
                }
                self.items.insert(id.to_owned(), open);
                let started =
                    started_event(turn_id, id, &stream, parent, ItemContent::ToolCall(call));
                if kind == "imageGeneration" {
                    // Its completion is either an image or an allowance notice, not an empty tool card.
                    self.pending_starts.insert(id.to_owned(), started);
                } else {
                    out.push(started);
                }
            }
        }
    }

    fn item_completed(&mut self, params: &Json, out: &mut Vec<SessionEvent>, ctx: &Context<'_>) {
        let thread = text(params, "threadId");
        if self.stream_of(thread).is_none() {
            return;
        }
        let item = params.get("item").unwrap_or(&Json::Null);
        let id = text(item, "id");
        let kind = text(item, "type");
        let image_origin_known = self.items.contains_key(id)
            || self.owns_active_turn(params)
            || self.children.get(thread).is_some_and(|child| {
                child.native_turn.as_deref() == Some(text(params, "turnId"))
                    && child.turn_id.is_some()
            });
        if kind == "imageGeneration"
            && (!image_origin_known
                || self
                    .items
                    .get(id)
                    .and_then(|open| open.native_source.as_ref())
                    .is_some_and(|(source_thread, source_turn)| {
                        source_thread != thread
                            || (!text(params, "turnId").is_empty()
                                && source_turn != text(params, "turnId"))
                    }))
        {
            out.extend(self.unrecognized("item/completed", params, ctx));
            return;
        }
        match kind {
            "contextCompaction" => {
                if self.owns_active_turn(params) {
                    self.compaction_ended(id, out, ctx);
                }
                self.compaction_observed(params, Some(id), out, ctx);
                return;
            }
            "userMessage" | "functionCallOutput" => return,
            "hookPrompt" => {
                self.hook_prompt(params, out, ctx);
                return;
            }
            "subAgentActivity" => {
                self.sub_agent_activity(item, out);
                return;
            }
            "plan" => {
                if self.owns_active_turn(params) {
                    self.plan_item_completed(item, out);
                }
                return;
            }
            _ => {}
        }
        if kind == "webSearch" && self.native_web_results {
            let source = self
                .items
                .get(id)
                .and_then(|open| open.native_source.as_ref());
            let key = crate::viewed_images::Key {
                native_thread: source.map_or(thread, |(native, _)| native).into(),
                native_turn: source
                    .map_or(text(params, "turnId"), |(_, turn)| turn)
                    .into(),
                call: id.into(),
            };
            if self
                .turn
                .as_ref()
                .is_some_and(|turn| turn.native_seen.contains(&key))
            {
                return;
            }
        }
        let view_key = crate::viewed_images::Key {
            native_thread: thread.to_owned(),
            native_turn: text(params, "turnId").to_owned(),
            call: id.to_owned(),
        };
        let prepared_view = (kind == "imageView")
            .then(|| self.prepared_views.remove(&view_key))
            .flatten();
        if !self.items.contains_key(id) {
            // Completed without having been seen to start, as when a session joins late: start it first.
            let synthetic = json!({ "item": item, "threadId": thread, "turnId": params.get("turnId"), "startedAtMs": params.get("startedAtMs") });
            self.item_started(&synthetic, out, ctx);
        }
        let Some(open) = self.items.remove(id) else {
            return;
        };
        if kind == "imageGeneration"
            && let Some(failure) = image_generation_failure(item)
        {
            let mut started = self.pending_starts.remove(id).unwrap_or_else(|| {
                started_event(
                    open.turn_id,
                    id,
                    &open.stream,
                    None,
                    ItemContent::Error(failure.clone()),
                )
            });
            if let SessionEvent::ItemStarted(started) = &mut started {
                started.content = ItemContent::Error(failure.clone());
            }
            out.push(started);
            out.push(SessionEvent::ItemCompleted(ItemCompleted {
                native_ref: id.to_owned(),
                status: ItemStatus::Failed,
                payload: serde_json::to_value(failure).unwrap_or(Json::Null),
                output_blob: None,
            }));
            return;
        }

        if kind == "commandExecution"
            && open.background
            && let Some(mut task) = self
                .background_records
                .get(&format!("command:{id}"))
                .cloned()
        {
            task.exit_code = whole(item, "exitCode");
            task.state = if text(item, "status") == "completed"
                && task.exit_code.is_none_or(|code| code == 0)
            {
                orch_agent_contract::background::BackgroundTaskState::Completed
            } else {
                orch_agent_contract::background::BackgroundTaskState::Failed
            };
            self.record_background(task);
        }
        self.spawn_children(item, thread);
        if kind == "collabAgentToolCall" && self.open_spawn.as_deref() == Some(id) {
            self.open_spawn = None;
        }
        if kind == "collabAgentToolCall" {
            self.children_reported(item, out);
            if matches!(text(item, "tool"), "sendInput" | "resumeAgent")
                && matches!(text(item, "status"), "failed" | "interrupted")
            {
                for child in item
                    .get("receiverThreadIds")
                    .and_then(Json::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Json::as_str)
                {
                    if self
                        .children
                        .get(child)
                        .is_some_and(|child| child.parent_item.as_deref() == Some(id))
                    {
                        self.child_changed(
                            child,
                            if text(item, "status") == "interrupted" {
                                SubagentState::Interrupted
                            } else {
                                SubagentState::Failed
                            },
                            None,
                            out,
                        );
                    }
                }
            }
        }
        match open.kind {
            ItemKind::AgentMessage => {
                let body = text(item, "text").to_owned();
                let payload = AgentMessagePayload {
                    text_len: count_chars(&body),
                    text: body,
                    phase: message_phase(item).or(open.phase),
                };
                out.push(SessionEvent::ItemCompleted(ItemCompleted {
                    native_ref: id.to_owned(),
                    status: ItemStatus::Completed,
                    payload: serde_json::to_value(payload).unwrap_or(Json::Null),
                    output_blob: None,
                }));
            }
            ItemKind::Reasoning => {
                let mut summary = reasoning_summary(item);
                if summary.is_empty() {
                    summary = open.text;
                }
                if let Some(started) = self.pending_starts.remove(id) {
                    if summary.is_empty() {
                        return;
                    }
                    out.push(started);
                }
                let payload = ReasoningPayload {
                    text_len: count_chars(&summary),
                    summary,
                    hidden: false,
                };
                out.push(SessionEvent::ItemCompleted(ItemCompleted {
                    native_ref: id.to_owned(),
                    status: ItemStatus::Completed,
                    payload: serde_json::to_value(payload).unwrap_or(Json::Null),
                    output_blob: None,
                }));
            }
            ItemKind::Command | ItemKind::Tool | ItemKind::UserInput => {
                let status = item_status_of(item);
                let Some((mut call, blob)) =
                    self.tool_call(item, open.started_at, Some(&open), ctx)
                else {
                    return;
                };
                if call.duration_ms.is_none() {
                    call.duration_ms = params
                        .get("completedAtMs")
                        .and_then(Json::as_i64)
                        .map(|end| (end - open.started_at.unix_millis()).max(0));
                }
                if let Some(SessionEvent::ItemStarted(mut started)) = self.pending_starts.remove(id)
                {
                    started.content = ItemContent::ToolCall(call.clone());
                    out.push(SessionEvent::ItemStarted(started));
                }
                if kind == "imageGeneration"
                    && status == ItemStatus::Completed
                    && image_origin_known
                    && self.native_web_counts
                    && matches!(&call.tool,ToolPayload::Image {capability:Some(capability),..} if capability=="image_generation")
                {
                    let model = if thread == self.config.native_thread {
                        self.turn
                            .as_ref()
                            .filter(|turn| turn.id == open.turn_id)
                            .and_then(|turn| turn.ran_on.clone())
                            .or_else(|| open.native_model.clone())
                            .or_else(|| {
                                self.opened_model.as_ref().map(|(_, actual)| actual.clone())
                            })
                    } else {
                        open.native_model
                            .clone()
                            .or_else(|| self.child_models.get(thread).cloned())
                    };
                    if let Some(model) = model
                        && let Some(turn) =
                            self.turn.as_mut().filter(|turn| turn.id == open.turn_id)
                        && turn.native_seen.insert(crate::viewed_images::Key {
                            native_thread: thread.into(),
                            native_turn: open
                                .native_source
                                .as_ref()
                                .map_or(text(params, "turnId"), |(_, native)| native)
                                .into(),
                            call: id.into(),
                        })
                    {
                        let slot = turn
                            .native_counts
                            .entry((model, "image_generation"))
                            .or_insert(Some(0));
                        *slot = slot.and_then(|count| count.checked_add(1));
                        let mut report = turn.report(None, None);
                        report.counters_only = true;
                        report.models.retain(|model| !model.counts.is_empty());
                        for model in &mut report.models {
                            model.tokens = TokenUsage::default();
                            model.tokens_reported = false;
                        }
                        out.push(SessionEvent::UsageUpdated(UsageUpdated {
                            turn_id: turn.id,
                            turn: turn.usage,
                            thread: self.thread_usage.plus(self.children_usage),
                            context_window: None,
                            context_used: None,
                            report: Some(report),
                        }));
                    }
                }
                let completed = ItemCompleted {
                    native_ref: id.to_owned(),
                    status,
                    payload: serde_json::to_value(&call).unwrap_or(Json::Null),
                    output_blob: blob,
                };
                if kind == "webSearch" && image_origin_known && self.native_web_results {
                    let source = open.native_source.as_ref();
                    let key = crate::viewed_images::Key {
                        native_thread: source.map_or(thread, |(native, _)| native).into(),
                        native_turn: source
                            .map_or(text(params, "turnId"), |(_, turn)| turn)
                            .into(),
                        call: id.into(),
                    };
                    let mut proof = self.prepared_web.remove(&key);
                    let mut pending = crate::native_web::Pending::new(
                        &completed,
                        &call,
                        open.turn_id,
                        &open.stream,
                        open.native_model.clone(),
                        proof.is_none().then_some(ctx.outputs),
                    );
                    if source.is_some_and(|(native, turn)| {
                        native != thread || turn != text(params, "turnId")
                    }) {
                        pending.unproven = Some("native_web_owner_mismatch");
                    }
                    if self
                        .turn
                        .as_ref()
                        .is_none_or(|turn| turn.id != open.turn_id)
                    {
                        pending.unproven = Some("native_web_turn_closed");
                    }
                    if let Some(reason) = pending.unproven {
                        proof = Some(crate::native_web::Proof::unavailable(reason));
                    }
                    if let Some(turn) = self.turn.as_mut().filter(|turn| turn.id == open.turn_id) {
                        turn.native_seen.insert(key.clone());
                    }
                    self.pending_web.insert(key.clone(), pending);
                    if let Some(proof) = proof {
                        out.extend(self.complete_web_results(BTreeMap::from([(
                            key,
                            (proof, Some(completed)),
                        )])));
                    } else {
                        out.push(SessionEvent::ItemCompleted(completed));
                    }
                } else {
                    out.push(SessionEvent::ItemCompleted(completed));
                }
                if kind == "imageView" && image_origin_known && self.external_images {
                    if let Some(prepared) = &prepared_view {
                        out.extend(crate::viewed_images::additional_events(
                            id,
                            prepared,
                            open.turn_id,
                            &open.stream,
                            open.started_at,
                            Path::new(text(item, "path"))
                                .file_name()
                                .and_then(|name| name.to_str()),
                        ));
                    } else {
                        self.pending_views.insert(
                            view_key,
                            ViewOrigin {
                                turn: open.turn_id,
                                stream: open.stream.clone(),
                                at: open.started_at,
                                name: Path::new(text(item, "path"))
                                    .file_name()
                                    .map(|name| name.to_string_lossy().into_owned()),
                            },
                        );
                    }
                }
                if kind == "mcpToolCall" && image_origin_known {
                    out.extend(tool_images::returned_images(
                        item,
                        open.turn_id,
                        &open.stream,
                        open.started_at,
                        ctx,
                    ));
                }
            }
        }
    }

    // -- deltas --------------------------------------------------------------------------------------

    fn text_delta(&mut self, params: &Json, field: DeltaField, out: &mut Vec<SessionEvent>) {
        let id = text(params, "itemId");
        let delta = text(params, "delta");
        if delta.is_empty() {
            return;
        }
        out.extend(self.pending_starts.remove(id));
        let Some(item) = self.items.get_mut(id) else {
            return;
        };
        let offset = item.text_chars;
        item.text.push_str(delta);
        item.text_chars += count_chars(delta);
        out.push(SessionEvent::ItemDelta(ItemDelta::text(
            id, field, offset, delta,
        )));
    }

    fn summary_part(&mut self, params: &Json, out: &mut Vec<SessionEvent>) {
        let id = text(params, "itemId");
        let Some(item) = self.items.get_mut(id) else {
            return;
        };
        item.summary_parts += 1;
        if item.summary_parts > 1 && !item.text.is_empty() {
            let offset = item.text_chars;
            item.text.push_str("\n\n");
            item.text_chars += 2;
            out.push(SessionEvent::ItemDelta(ItemDelta::text(
                id,
                DeltaField::Summary,
                offset,
                "\n\n",
            )));
        }
    }

    fn output_delta(&mut self, params: &Json, out: &mut Vec<SessionEvent>, ctx: &Context<'_>) {
        let id = text(params, "itemId");
        let delta = text(params, "delta");
        if delta.is_empty() {
            return;
        }
        let allowance = self.config.output_capture_bytes;
        let Some(item) = self.items.get_mut(id) else {
            return;
        };
        let offset = item.output_bytes;
        item.output_bytes += count_bytes(delta);
        item.output.inline_limit =
            Some(allowance.min(orch_agent_contract::events::OUTPUT_INLINE_MAX_BYTES as u64));
        item.output.push(delta);
        item.capture
            .get_or_insert_with(|| OutputCapture::new(ctx.outputs.clone(), allowance))
            .push(delta);
        out.push(SessionEvent::ItemDelta(ItemDelta::output(
            id,
            offset,
            delta.as_bytes(),
        )));
    }

    fn patch_updated(&mut self, params: &Json, out: &mut Vec<SessionEvent>) {
        let id = text(params, "itemId");
        let Some(item) = self.items.get_mut(id) else {
            return;
        };
        let changes: Vec<FileChange> = params
            .get("changes")
            .and_then(Json::as_array)
            .map(|changes| {
                changes
                    .iter()
                    .map(|change| file_change(change, &self.config.directory))
                    .collect()
            })
            .unwrap_or_default();
        let Some(call) = item.call.as_mut() else {
            return;
        };
        call.tool = ToolPayload::FileChange { changes };
        out.push(SessionEvent::ItemUpdated(ItemUpdated {
            native_ref: id.to_owned(),
            payload: json!({ "tool": call.tool }),
        }));
    }

    // -- plan ----------------------------------------------------------------------------------------

    fn owns_active_turn(&self, params: &Json) -> bool {
        text(params, "threadId") == self.config.native_thread
            && self
                .turn
                .as_ref()
                .is_some_and(|turn| turn.native == text(params, "turnId"))
    }

    fn plan_delta(&mut self, params: &Json, out: &mut Vec<SessionEvent>) {
        if !self.owns_active_turn(params) {
            return;
        }
        let id = text(params, "itemId");
        let delta = text(params, "delta");
        if id.is_empty() || delta.is_empty() {
            return;
        }
        let Some(turn) = &mut self.turn else {
            return;
        };
        let (active, body) = turn
            .plan_text
            .get_or_insert_with(|| (id.to_owned(), String::new()));
        if active != id {
            return;
        }
        body.push_str(delta);
        let plan = PlanPayload {
            explanation: Some(body.clone()),
            steps: Vec::new(),
        };
        self.put_plan(plan, out);
    }

    fn plan_updated(&mut self, params: &Json, out: &mut Vec<SessionEvent>) {
        if !self.owns_active_turn(params) {
            return;
        }
        let steps: Vec<PlanStep> = params
            .get("plan")
            .and_then(Json::as_array)
            .map(|steps| {
                steps
                    .iter()
                    .map(|step| PlanStep {
                        text: text(step, "step").to_owned(),
                        status: match text(step, "status") {
                            "completed" => PlanStepStatus::Completed,
                            "inProgress" => PlanStepStatus::InProgress,
                            _ => PlanStepStatus::Pending,
                        },
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.put_plan(
            PlanPayload {
                explanation: opt_text(params, "explanation"),
                steps,
            },
            out,
        );
    }

    fn plan_item_completed(&mut self, item: &Json, out: &mut Vec<SessionEvent>) {
        if let Some(turn) = &mut self.turn {
            turn.plan_text = Some((text(item, "id").to_owned(), text(item, "text").to_owned()));
        }
        self.put_plan(
            PlanPayload {
                explanation: opt_text(item, "text"),
                steps: Vec::new(),
            },
            out,
        );
    }

    /// The turn's plan: one item for each turn, which is begun by the first plan and updated in place.
    fn put_plan(&mut self, plan: PlanPayload, out: &mut Vec<SessionEvent>) {
        let Some(turn) = self.turn.as_mut() else {
            return;
        };
        let native_ref = plan_ref(&turn.native);
        if turn.plan_started {
            let mut payload = json!({ "explanation": plan.explanation });
            if !plan.steps.is_empty() {
                payload["steps"] = json!(plan.steps);
            }
            out.push(SessionEvent::ItemUpdated(ItemUpdated {
                native_ref,
                payload,
            }));
        } else {
            turn.plan_started = true;
            out.push(SessionEvent::ItemStarted(ItemStarted {
                turn_id: turn.id,
                native_ref,
                stream: MAIN_STREAM.to_owned(),
                parent_native_ref: None,
                content: ItemContent::Plan(plan),
            }));
        }
    }

    fn auto_review(
        &mut self,
        method: &str,
        params: &Json,
        out: &mut Vec<SessionEvent>,
        ctx: &Context<'_>,
    ) {
        let thread = text(params, "threadId");
        let Some(stream) = self.stream_of(thread) else {
            return;
        };
        let turn = if thread == self.config.native_thread {
            self.turn
                .as_ref()
                .filter(|turn| turn.native == text(params, "turnId"))
                .map(|turn| turn.id)
        } else {
            self.children
                .get(thread)
                .filter(|child| child.native_turn.as_deref() == Some(text(params, "turnId")))
                .and_then(|child| child.turn_id)
        };
        let Some(turn) = turn else {
            return;
        };
        let id = text(params, "reviewId");
        let key = (thread.to_owned(), id.to_owned());
        if id.is_empty() || self.completed_reviews.contains(&key) {
            return;
        }
        let native_ref = if thread == self.config.native_thread {
            format!("approval-review:{id}")
        } else {
            format!("approval-review:{thread}:{id}")
        };
        let parent = self
            .children
            .get(thread)
            .and_then(|child| child.parent_item.clone());
        let starting = method.ends_with("/started");
        if starting && self.items.contains_key(&native_ref) {
            return;
        }
        let at = params
            .get("startedAtMs")
            .and_then(Json::as_i64)
            .and_then(time_of_millis)
            .unwrap_or_else(|| ctx.clock.time());
        let model = if self.review_follows_session {
            if thread == self.config.native_thread {
                self.turn
                    .as_ref()
                    .and_then(|turn| turn.ran_on.as_deref())
                    .or(self.requested_model.as_deref())
                    .or(self.review_model.as_deref())
            } else {
                self.child_models.get(thread).map(String::as_str)
            }
        } else {
            self.review_model.as_deref()
        }
        .unwrap_or(crate::review::CODEX_REVIEW_MODEL);
        let events = crate::review::with_model(params, Some(turn), at, starting, model);
        if events.is_empty() {
            return;
        }
        let open = if starting {
            None
        } else {
            self.items.remove(&native_ref)
        };
        for event in events {
            match event {
                SessionEvent::ItemStarted(mut item) => {
                    item.native_ref = native_ref.clone();
                    item.stream = stream.clone();
                    item.parent_native_ref = parent.clone();
                    if open.is_some() {
                        continue;
                    }
                    if starting && let ItemContent::ToolCall(call) = &item.content {
                        let mut open = OpenItem::new(ItemKind::Tool, &stream, at, item.turn_id);
                        open.call = Some(call.clone());
                        self.items.insert(native_ref.clone(), open);
                    }
                    out.push(SessionEvent::ItemStarted(item));
                }
                SessionEvent::ItemCompleted(mut item) => {
                    item.native_ref = native_ref.clone();
                    let began = open.as_ref().map_or(at, |open| open.started_at);
                    let ended = params
                        .get("completedAtMs")
                        .and_then(Json::as_i64)
                        .and_then(time_of_millis)
                        .unwrap_or_else(|| ctx.clock.time());
                    item.payload["started_at"] = json!(began);
                    item.payload["duration_ms"] =
                        json!((ended.unix_millis() - began.unix_millis()).max(0));
                    out.push(SessionEvent::ItemCompleted(item));
                }
                other => out.push(other),
            }
        }
        if !starting {
            self.completed_reviews.insert(key);
        }
    }

    // -- compaction ----------------------------------------------------------------------------------

    fn compaction_ended(&mut self, id: &str, out: &mut Vec<SessionEvent>, ctx: &Context<'_>) {
        if self
            .turn
            .as_ref()
            .is_some_and(|turn| turn.compaction_item.as_deref() == Some(id))
        {
            self.note_shortening(ctx.clock.time());
        }
        let Some(turn) = self.turn.as_mut() else {
            return;
        };
        if turn.compaction_item.as_deref() == Some(id) {
            turn.compaction_item = None;
            out.push(SessionEvent::TurnPhase(TurnPhase {
                turn_id: turn.id,
                retry_attempt: None,
                kind: TurnPhaseKind::Working,
                at: ctx.clock.time(),
            }));
        }
    }

    fn compacted(&mut self, params: &Json, out: &mut Vec<SessionEvent>, ctx: &Context<'_>) {
        let item = if self.owns_active_turn(params) {
            self.turn
                .as_ref()
                .and_then(|turn| turn.compaction_item.clone())
        } else {
            None
        };
        if let Some(id) = &item {
            self.compaction_ended(id, out, ctx);
        }
        self.compaction_observed(params, item.as_deref(), out, ctx);
    }

    // -- usage ---------------------------------------------------------------------------------------

    fn usage_updated(&mut self, params: &Json, out: &mut Vec<SessionEvent>) {
        let thread = text(params, "threadId");
        let usage = params.get("tokenUsage").unwrap_or(&Json::Null);
        let total = token_usage(usage.get("total").unwrap_or(&Json::Null));
        let last = token_usage(usage.get("last").unwrap_or(&Json::Null));
        let window = whole(usage, "modelContextWindow");
        let native_turn = text(params, "turnId");
        if thread == self.config.native_thread {
            self.thread_usage = total;
            // The harness repeats the last usage of a thread when it is resumed, under the id of the turn
            // that made it: that is no use of the turn that runs.
            let Some(turn) = self.turn.as_mut().filter(|turn| turn.native == native_turn) else {
                return;
            };
            turn.usage = turn.usage.plus(last);
            // What fills the context is the prompt of the last request: its input, which already holds the
            // cached and the cache-write parts as this harness counts. Its output is in the next prompt.
            let prompt = last.input_tokens;
            let shortened = self.pending_shortening.take().map(|mut shortening| {
                shortening.after = Some(prompt);
                shortening
            });
            self.last_prompt = Some(prompt);
            out.push(SessionEvent::UsageUpdated(UsageUpdated {
                turn_id: turn.id,
                turn: turn.usage,
                thread: self.thread_usage.plus(self.children_usage),
                context_window: window,
                context_used: Some(prompt),
                report: Some(turn.report(window.map(compact_point), shortened)),
            }));
        } else if self.children.contains_key(thread) {
            self.children_usage = self.children_usage.plus(last);
            let Some(turn) = self.turn.as_mut() else {
                return;
            };
            turn.usage = turn.usage.plus(last);
            turn.subagents = turn.subagents.plus(last);
            let mine = turn.by_subagent.entry(sub_stream(thread)).or_default();
            *mine = mine.plus(last);
            out.push(SessionEvent::UsageUpdated(UsageUpdated {
                turn_id: turn.id,
                turn: turn.usage,
                thread: self.thread_usage.plus(self.children_usage),
                context_window: None,
                context_used: None,
                report: Some(turn.report(None, None)),
            }));
        }
    }

    /// The conversation was shortened: its size before is the last prompt, its size after the next one.
    fn note_shortening(&mut self, at: Time) {
        self.pending_shortening = Some(ContextShortening {
            at,
            before: self.last_prompt,
            after: None,
            automatic: None,
        });
    }

    // -- a turn moved to another model ---------------------------------------------------------------

    /// The harness moved the turn to another model than the one chosen (`model/rerouted`): the turn says so
    /// where it happened, and its use is reported under the model that ran.
    fn rerouted(&mut self, params: &Json, out: &mut Vec<SessionEvent>) {
        if text(params, "threadId") != self.config.native_thread {
            let thread = text(params, "threadId");
            let model = text(params, "toModel");
            if !model.is_empty()
                && self.children.get(thread).is_some_and(|child| {
                    child.native_turn.as_deref() == Some(text(params, "turnId"))
                })
            {
                self.child_models.insert(thread.into(), model.into());
            }
            return;
        }
        let to = text(params, "toModel");
        let from = params
            .get("fromModel")
            .and_then(Json::as_str)
            .filter(|model| !model.trim().is_empty())
            .map(str::to_owned)
            .or_else(|| self.requested_model.clone());
        let Some(turn) = self
            .turn
            .as_mut()
            .filter(|turn| turn.native == text(params, "turnId") && !to.trim().is_empty())
        else {
            return;
        };
        let native_ref = if turn.ran_on.as_deref() == Some(to) {
            turn.reroute_ref
                .clone()
                .unwrap_or_else(|| format!("rerouted-{}-{}", turn.native, orch_types::new_id()))
        } else {
            format!("rerouted-{}-{}", turn.native, orch_types::new_id())
        };
        turn.reroute_ref = Some(native_ref.clone());
        turn.ran_on = Some(to.to_owned());
        let why = match text(params, "reason") {
            "highRiskCyberActivity" => "it judged the request high-risk cyber activity".to_owned(),
            "" => "it gave no reason".to_owned(),
            other => format!("its reason: {other}"),
        };
        let payload = ErrorPayload {
            details: None,
            window: None,
            resets_at: None,
            code: turn_error::MODEL_REROUTED.to_owned(),
            message: format!(
                "The harness ran this turn on {to} instead of {}: {why}.",
                from.as_deref().unwrap_or("the requested model")
            ),
            retryable: false,
        };
        out.push(started_event(
            turn.id,
            &native_ref,
            MAIN_STREAM,
            None,
            ItemContent::Error(payload.clone()),
        ));
        let mut payload = serde_json::to_value(payload).unwrap_or(Json::Null);
        payload["details"] = json!({"turn_id":turn.id,"from_model":from,"to_model":to,"reason":params.get("reason")});
        out.push(SessionEvent::ItemCompleted(ItemCompleted {
            native_ref,
            status: ItemStatus::Completed,
            payload,
            output_blob: None,
        }));
    }

    // -- errors --------------------------------------------------------------------------------------

    fn error(&mut self, params: &Json, out: &mut Vec<SessionEvent>, ctx: &Context<'_>) {
        if text(params, "threadId") != self.config.native_thread {
            return;
        }
        let error = params.get("error").unwrap_or(params);
        let Some(turn) = self.turn.as_ref().filter(|turn| {
            text(params, "turnId").is_empty() || turn.native == text(params, "turnId")
        }) else {
            return;
        };
        let failure = failure::classify(
            error,
            &turn.notes,
            ctx.windows,
            ctx.clock.now(),
            &chrono::Local,
        );
        if failure.code == turn_error::PROVIDER_UNAUTHORIZED {
            let native = turn.native.clone();
            let native_ref = format!("error-{native}");
            let payload = ErrorPayload {
                details: failure
                    .reason
                    .as_ref()
                    .map(|reason| json!({"reason":reason})),
                window: None,
                resets_at: None,
                code: failure.code.clone(),
                message: failure.message.clone(),
                retryable: failure.retryable,
            };
            out.push(started_event(
                turn.id,
                &native_ref,
                MAIN_STREAM,
                None,
                ItemContent::Error(payload.clone()),
            ));
            out.push(SessionEvent::ItemCompleted(ItemCompleted {
                native_ref,
                status: ItemStatus::Failed,
                payload: serde_json::to_value(payload).unwrap_or(Json::Null),
                output_blob: None,
            }));
            self.last_failure_row = Some(failure::row_name(error));
            let thread = self.config.native_thread.clone();
            self.finish_turn(
                &thread,
                TurnOutcome::Failed,
                ItemStatus::Failed,
                ctx,
                out,
                |_, _| failure,
            );
            // The vendor has already refused the credential. A late final notice from the harness's
            // retry loop must not end the turn twice or replace that refusal with a generic failure.
            self.foreign_turn = Some(native);
            return;
        }
        if params.get("willRetry").and_then(Json::as_bool) == Some(true) {
            // The request is made again from the start: what the failed attempt streamed is left behind.
            tracing::debug!(
                message = text(error, "message"),
                "the harness retries the request"
            );
            if let Some(turn) = self.turn.as_mut() {
                turn.notes.retries += 1;
                turn.notes
                    .first_retry_at
                    .get_or_insert_with(|| ctx.clock.time());
                turn.retrying_since.get_or_insert_with(|| ctx.clock.time());
                turn.notes.streamed = false;
                turn.notes.last_retry = error
                    .get("additionalDetails")
                    .and_then(Json::as_str)
                    .or_else(|| error.get("message").and_then(Json::as_str))
                    .map(str::to_owned);
            }
            let mut ids: Vec<String> = self
                .items
                .iter()
                .filter(|(_, item)| {
                    matches!(item.kind, ItemKind::AgentMessage | ItemKind::Reasoning)
                })
                .map(|(id, _)| id.clone())
                .collect();
            ids.sort();
            for id in ids {
                self.complete_cut_short(&id, ItemStatus::Cancelled, out);
            }
            if let Some(turn) = self.turn.as_ref() {
                let details = text(error, "additionalDetails");
                let message = format!(
                    "The harness is trying again: {}{}{}",
                    text(error, "message"),
                    if details.is_empty() { "" } else { ": " },
                    details
                );
                let native_ref = format!("retry-{}-{}", turn.native, turn.notes.retries);
                let payload = ErrorPayload {
                    details: failure
                        .reason
                        .as_ref()
                        .map(|reason| json!({"reason":reason})),
                    window: None,
                    resets_at: None,
                    code: failure.code,
                    message,
                    retryable: false,
                };
                out.push(started_event(
                    turn.id,
                    &native_ref,
                    MAIN_STREAM,
                    None,
                    ItemContent::Error(payload.clone()),
                ));
                out.push(SessionEvent::ItemCompleted(ItemCompleted {
                    native_ref,
                    status: ItemStatus::Completed,
                    payload: serde_json::to_value(payload).unwrap_or(Json::Null),
                    output_blob: None,
                }));
            }
            return;
        }
        let Some(turn) = self
            .turn
            .as_mut()
            .filter(|turn| turn.native == text(params, "turnId"))
        else {
            return;
        };
        turn.failure = Some(failure.clone());
        self.last_failure_row = Some(failure::row_name(error));
        let native_ref = format!("error-{}-{}", turn.native, ctx.clock.time().unix_millis());
        let payload = ErrorPayload {
            details: failure
                .reason
                .as_ref()
                .map(|reason| json!({"reason":reason})),
            window: None,
            resets_at: None,
            code: failure.code,
            message: failure.message,
            retryable: failure.retryable,
        };
        out.push(SessionEvent::ItemStarted(ItemStarted {
            turn_id: turn.id,
            native_ref: native_ref.clone(),
            stream: MAIN_STREAM.to_owned(),
            parent_native_ref: None,
            content: ItemContent::Error(payload.clone()),
        }));
        out.push(SessionEvent::ItemCompleted(ItemCompleted {
            native_ref,
            status: ItemStatus::Failed,
            payload: serde_json::to_value(payload).unwrap_or(Json::Null),
            output_blob: None,
        }));
    }

    // -- sub-agents ----------------------------------------------------------------------------------

    fn sub_agent_activity(&mut self, item: &Json, out: &mut Vec<SessionEvent>) {
        let child = text(item, "agentThreadId");
        if let Some(record) = self.children.get_mut(child)
            && let Some(path) = opt_text(item, "agentPath")
        {
            record.path = Some(path);
        }
        let Some(spawn) = self.spawn_items.get(child).cloned() else {
            return;
        };
        let state = match text(item, "kind") {
            "interrupted" => SubagentState::Interrupted,
            "completed" => SubagentState::Completed,
            _ => SubagentState::Running,
        };
        let metadata = self.children.get(child).map(|child| {
            (
                child
                    .name
                    .clone()
                    .or_else(|| child.nickname.clone())
                    .or_else(|| child.path.clone()),
                child.role.clone(),
            )
        });
        let Some(call) = self
            .items
            .get_mut(&spawn)
            .and_then(|open| open.call.as_mut())
        else {
            // The spawn call has completed and the sub-agent goes on: its card is told what became of it.
            self.child_changed(child, state, opt_text(item, "model"), out);
            return;
        };
        self.child_states.insert(child.to_owned(), state);
        if let ToolPayload::Subagent {
            state: current,
            model,
            name,
            role,
            ..
        } = &mut call.tool
        {
            *current = state;
            if let Some((reported_name, reported_role)) = &metadata {
                if reported_name.is_some() {
                    *name = reported_name.clone();
                }
                if reported_role.is_some() {
                    *role = reported_role.clone();
                }
            }
            // The activity names the model the sub-agent runs on, where the spawn asked for none.
            if let Some(running) = opt_text(item, "model") {
                *model = Some(running);
            }
        }
        let payload = json!({ "tool": call.tool });
        out.push(SessionEvent::ItemUpdated(ItemUpdated {
            native_ref: spawn,
            payload,
        }));
        if let Some((name, role)) = metadata
            && let Some(record) = self.children.get_mut(child)
        {
            record.reported_name = name;
            record.reported_role = role;
        }
        self.record_child_background(child, state);
    }

    /// Tells the card of the call that started the sub-agent of thread `child` its new state, where it
    /// changed, after that call has completed: only the state and the model are told, so that the rest of
    /// the card stays as the call left it.
    fn child_changed(
        &mut self,
        child: &str,
        state: SubagentState,
        model: Option<String>,
        out: &mut Vec<SessionEvent>,
    ) {
        let Some(spawn) = self.spawn_items.get(child).cloned() else {
            return;
        };
        let metadata = self.children.get(child).map(|child| {
            (
                child
                    .name
                    .clone()
                    .or_else(|| child.nickname.clone())
                    .or_else(|| child.path.clone()),
                child.role.clone(),
            )
        });
        let metadata_changed = metadata.as_ref().is_some_and(|(name, role)| {
            self.children
                .get(child)
                .is_some_and(|child| child.reported_name != *name || child.reported_role != *role)
        });
        if self.child_states.get(child) == Some(&state) && model.is_none() && !metadata_changed {
            return;
        }
        self.child_states.insert(child.to_owned(), state);
        self.record_child_background(child, state);
        let mut tool = json!({ "state": state });
        if let Some((name, role)) = metadata {
            if let Some(name) = &name {
                tool["name"] = json!(name);
            }
            if let Some(role) = &role {
                tool["role"] = json!(role);
            }
            if let Some(child) = self.children.get_mut(child) {
                child.reported_name = name;
                child.reported_role = role;
            }
        }
        if let Some(model) = model {
            tool["model"] = json!(model);
        }
        out.push(SessionEvent::ItemUpdated(ItemUpdated {
            native_ref: spawn,
            payload: json!({ "tool": tool }),
        }));
    }

    /// What a completed call of the collaboration tools says of the sub-agents it names (`agentsStates`):
    /// each one's card follows.
    fn children_reported(&mut self, item: &Json, out: &mut Vec<SessionEvent>) {
        let Some(states) = item.get("agentsStates").and_then(Json::as_object) else {
            return;
        };
        let mut reported: Vec<(String, SubagentState)> = states
            .iter()
            .filter_map(|(child, state)| {
                child_state(text(state, "status")).map(|state| (child.clone(), state))
            })
            .collect();
        reported.sort_by(|a, b| a.0.cmp(&b.0));
        for (child, state) in reported {
            if self.spawn_items.get(&child).map(String::as_str) == Some(text(item, "id")) {
                // The spawn call itself: its own card says it.
                self.child_states.insert(child.clone(), state);
                self.record_child_background(&child, state);
                continue;
            }
            self.child_changed(&child, state, None, out);
        }
    }

    // -- the tool calls ------------------------------------------------------------------------------

    /// The call a tool item stands for, both ways, and the blob that holds the whole of its output.
    #[allow(
        clippy::too_many_lines,
        reason = "one arm for each kind of tool item, each building the two forms of its call"
    )]
    fn tool_call(
        &self,
        item: &Json,
        started_at: Time,
        open: Option<&OpenItem>,
        ctx: &Context<'_>,
    ) -> Option<(ToolCallPayload, Option<BlobRef>)> {
        let kind = text(item, "type");
        let directory = &self.config.directory;
        let mut blob = None;
        let keep = |body: &str, total: i64, blob: &mut Option<BlobRef>| -> OutputRef {
            match ctx
                .outputs
                .retain(body, total, self.config.output_capture_bytes)
            {
                Ok((output, kept)) => {
                    if let Some(kept) = kept {
                        blob.get_or_insert(kept);
                    }
                    output
                }
                Err(error) => {
                    tracing::warn!(%error,"native output capture is unavailable");
                    output::inline(output::tail(body, self.config.output_capture_bytes), total)
                }
            }
        };
        let (tool, title, input, result, is_error) = match kind {
            "commandExecution" => {
                let command = text(item, "command");
                let shown = display_command(command);
                let status = text(item, "status");
                let aggregate = item.get("aggregatedOutput").and_then(Json::as_str);
                let captured = open
                    .and_then(|open| open.capture.as_ref())
                    .filter(|capture| {
                        aggregate.is_none_or(|body| capture.total() > count_bytes(body))
                    });
                let output = match (captured, aggregate, open) {
                    (Some(capture), _, _) => keep(&capture.text(), capture.total(), &mut blob),
                    (_, Some(body), _) => keep(body, count_bytes(body), &mut blob),
                    (_, None, Some(open)) => open.output.clone(),
                    (_, None, None) => keep("", 0, &mut blob),
                };
                let exit_code = whole(item, "exitCode");
                let tool = ToolPayload::Command {
                    command: shown.clone(),
                    cwd: text(item, "cwd").to_owned(),
                    exit_code,
                    output: output.clone(),
                    process_id: opt_text(item, "processId"),
                    background: open.is_some_and(|open| open.background),
                    actions: command_actions(item),
                };
                let input = json!({
                    "command": command, "cwd": item.get("cwd"), "processId": item.get("processId"),
                    "source": item.get("source"), "commandActions": item.get("commandActions"),
                });
                let failed = matches!(status, "failed" | "declined")
                    || exit_code.is_some_and(|code| code != 0);
                let result = (status != "inProgress" && status != "declined").then_some(output);
                (tool, first_line(&shown), input, result, failed)
            }
            "fileChange" => {
                let changes = file_changes(item, directory);
                let title = match changes.as_slice() {
                    [] => "Edit files".to_owned(),
                    [one] => format!("Edit {}", one.path),
                    many => format!("Edit {} files", many.len()),
                };
                let status = text(item, "status");
                let input = json!({ "changes": item.get("changes") });
                let result =
                    (status != "inProgress" && status != "declined").then(|| OutputRef::of(status));
                let failed = matches!(status, "failed" | "declined");
                (
                    ToolPayload::FileChange { changes },
                    title,
                    input,
                    result,
                    failed,
                )
            }
            "mcpToolCall" => {
                let server = text(item, "server").to_owned();
                let tool_name = text(item, "tool").to_owned();
                let arguments = item.get("arguments").cloned().unwrap_or(Json::Null);
                let original_result = item.get("result").filter(|result| !result.is_null());
                let result = original_result.map(tool_images::result_without_image_data);
                let error = item
                    .get("error")
                    .filter(|error| !error.is_null())
                    .map(|error| text(error, "message").to_owned());
                let orch = (server == ORCH_SERVER)
                    .then(|| OrchTool::parse(&tool_name))
                    .flatten();
                let tool = match orch {
                    Some(tool) => ToolPayload::Orch {
                        tool,
                        arguments: arguments.clone(),
                        rate_limit: orch_agent_contract::events::tool_rate_limit(result.as_ref()),
                        result: result.clone(),
                    },
                    None => ToolPayload::Mcp {
                        server: server.clone(),
                        tool: tool_name.clone(),
                        arguments: arguments.clone(),
                        result: result.clone(),
                        error: error.clone(),
                    },
                };
                let input = json!({ "server": server, "tool": tool_name, "arguments": arguments });
                let output = original_result
                    .map(|result| {
                        tool_images::raw_result(
                            result,
                            ctx,
                            &mut blob,
                            self.config.output_capture_bytes,
                        )
                        .unwrap_or_else(|| {
                            let text = result.to_string();
                            keep(&text, count_bytes(&text), &mut blob)
                        })
                    })
                    .or_else(|| error.as_deref().map(OutputRef::of));
                let failed = error.is_some() || text(item, "status") == "failed";
                (
                    tool,
                    format!("{server}: {tool_name}"),
                    input,
                    output,
                    failed,
                )
            }
            "webSearch" => {
                // One representation for every native web action (D-1828): the search payload carries the
                // reported action, so page operations keep their meaning in timelines and written
                // conversations; plural queries, page sources and a failed status are read as reported.
                let raw_action = item.get("action");
                let action = raw_action.map(|action| match text(action, "type") {
                    "search" => WebAction::Search,
                    "openPage" => WebAction::OpenPage {
                        url: opt_text(action, "url").filter(|url| !url.is_empty()),
                    },
                    "findInPage" => WebAction::FindInPage {
                        url: opt_text(action, "url").filter(|url| !url.is_empty()),
                        pattern: opt_text(action, "pattern"),
                    },
                    _ => WebAction::Other,
                });
                let query = raw_action
                    .and_then(|action| opt_text(action, "query"))
                    .filter(|query| !query.is_empty())
                    .or_else(|| {
                        raw_action
                            .and_then(|action| action.get("queries"))
                            .and_then(Json::as_array)
                            .filter(|queries| !queries.is_empty())
                            .and_then(|queries| {
                                queries.iter().map(Json::as_str).collect::<Option<Vec<_>>>()
                            })
                            .map(|queries| queries.join("\n"))
                    })
                    .or_else(|| opt_text(item, "query"))
                    .unwrap_or_default();
                let found = crate::native_web::reported_result(item);
                let results: Vec<WebSearchResult> = found
                    .and_then(Json::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|result| {
                        Some(WebSearchResult {
                            title: text(result, "title").to_owned(),
                            url: result.get("url")?.as_str()?.to_owned(),
                        })
                    })
                    .collect();
                let input = json!({ "query": item.get("query"), "action": raw_action });
                let output = found.filter(|value| !value.is_null()).map(|value| {
                    let text = value.to_string();
                    keep(&text, count_bytes(&text), &mut blob)
                });
                let failed = text(item, "status") == "failed";
                let title = match &action {
                    Some(WebAction::OpenPage { url }) => url.as_deref().map_or_else(
                        || "Open page".to_owned(),
                        |url| format!("Open page: {}", first_line(url)),
                    ),
                    Some(WebAction::FindInPage { pattern, .. }) => pattern.as_deref().map_or_else(
                        || "Find in page".to_owned(),
                        |pattern| format!("Find in page: {}", first_line(pattern)),
                    ),
                    Some(WebAction::Other) => "Web action".to_owned(),
                    _ => format!("Search the web: {}", first_line(&query)),
                };
                (
                    ToolPayload::WebSearch {
                        action,
                        query,
                        results,
                    },
                    title,
                    input,
                    output,
                    failed,
                )
            }
            "collabAgentToolCall" => {
                let child = item
                    .get("receiverThreadIds")
                    .and_then(Json::as_array)
                    .and_then(|ids| ids.first())
                    .and_then(Json::as_str)
                    .unwrap_or_default();
                let tool_name = text(item, "tool");
                let state = if tool_name == "spawnAgent" {
                    // A spawn's card stands for the sub-agent it started: the call completes once the
                    // sub-agent is started, and the sub-agent's own state is what the card says.
                    item.get("agentsStates")
                        .and_then(|states| states.get(child))
                        .and_then(|state| child_state(text(state, "status")))
                        .unwrap_or(match text(item, "status") {
                            "failed" => SubagentState::Failed,
                            "interrupted" => SubagentState::Interrupted,
                            _ => SubagentState::Running,
                        })
                } else {
                    match text(item, "status") {
                        "completed" => SubagentState::Completed,
                        "failed" => SubagentState::Failed,
                        "interrupted" => SubagentState::Interrupted,
                        _ => SubagentState::Running,
                    }
                };
                let tool = ToolPayload::Subagent {
                    child_stream: if child.is_empty() {
                        String::new()
                    } else {
                        sub_stream(child)
                    },
                    name: self.children.get(child).and_then(|child| {
                        child
                            .name
                            .clone()
                            .or_else(|| child.nickname.clone())
                            .or_else(|| child.path.clone())
                    }),
                    role: self
                        .children
                        .get(child)
                        .and_then(|child| child.role.clone()),
                    prompt: opt_text(item, "prompt"),
                    state,
                    model: opt_text(item, "model"),
                };
                let input = json!({
                    "tool": tool_name, "senderThreadId": item.get("senderThreadId"),
                    "receiverThreadIds": item.get("receiverThreadIds"), "prompt": item.get("prompt"),
                    "model": item.get("model"), "reasoningEffort": item.get("reasoningEffort"),
                });
                let output = item
                    .get("agentsStates")
                    .filter(|states| states.as_object().is_some_and(|states| !states.is_empty()))
                    .map(|states| OutputRef::of(&states.to_string()));
                (
                    tool,
                    format!("Sub-agent: {tool_name}"),
                    input,
                    output,
                    state == SubagentState::Failed,
                )
            }
            "imageView" | "imageGeneration" => {
                let generated = kind == "imageGeneration";
                let path = if generated {
                    text(item, "savedPath")
                } else {
                    text(item, "path")
                };
                let caption = opt_text(item, "revisedPrompt");
                let input = if generated {
                    json!({ "revisedPrompt": item.get("revisedPrompt"), "status": item.get("status"),
                        "savedPath": item.get("savedPath"), "failure": item.get("failure") })
                } else {
                    json!({ "path": path })
                };
                let title = if generated && path.is_empty() {
                    "Generated image".to_owned()
                } else {
                    format!("Image: {}", first_line(&relative_to(path, directory)))
                };
                let kept = if generated {
                    generated_image_blob(item, ctx.outputs)
                } else if !self.external_images {
                    image_blob(path, ctx.outputs).map(|(hash, media_type)| {
                        (
                            hash,
                            media_type,
                            Path::new(path)
                                .file_name()
                                .map(|name| name.to_string_lossy().into_owned()),
                        )
                    })
                } else {
                    None
                };
                let tool = match kept {
                    Some((hash, media_type, name)) => ToolPayload::Image {
                        blob: hash,
                        media_type,
                        name,
                        caption,
                        capability: generated.then(|| "image_generation".to_owned()),
                    },
                    None => ToolPayload::Other {
                        name: kind.to_owned(),
                        arguments: Some(input.clone()),
                        result: None,
                    },
                };
                (tool, title, input, None, false)
            }
            "dynamicToolCall" => {
                let arguments = json!({
                    "namespace": item.get("namespace"), "tool": item.get("tool"),
                    "arguments": item.get("arguments"),
                });
                let result = item
                    .get("contentItems")
                    .filter(|items| !items.is_null())
                    .cloned();
                let failed = item.get("success").and_then(Json::as_bool) == Some(false);
                let output = result.as_ref().map(|result| {
                    let text = result.to_string();
                    keep(&text, count_bytes(&text), &mut blob)
                });
                (
                    ToolPayload::Other {
                        name: kind.to_owned(),
                        arguments: Some(arguments.clone()),
                        result,
                    },
                    text(item, "tool").to_owned(),
                    arguments,
                    output,
                    failed,
                )
            }
            "" => return None,
            other => {
                // Sleeps, review markers and whatever a later harness adds: kept whole, as a tool of kind
                // `other` named by the item's type.
                let mut arguments = item.clone();
                if let Some(members) = arguments.as_object_mut() {
                    members.remove("id");
                    members.remove("type");
                }
                (
                    ToolPayload::Other {
                        name: other.to_owned(),
                        arguments: Some(arguments.clone()),
                        result: None,
                    },
                    other.to_owned(),
                    arguments,
                    None,
                    false,
                )
            }
        };
        let input = input.to_string();
        let raw = RawCall {
            name: kind.to_owned(),
            input: keep(&input, count_bytes(&input), &mut blob),
            output: result,
            is_error,
        };
        let blob = blob.filter(|blob| {
            raw.output.as_ref().is_some_and(|output| output.blob == Some(blob.hash))
                || matches!(&tool, ToolPayload::Command { output, .. } if output.blob == Some(blob.hash))
        });
        Some((
            ToolCallPayload {
                tool,
                title,
                started_at,
                duration_ms: whole(item, "durationMs"),
                raw,
            },
            blob,
        ))
    }

    // -- the end of the session ----------------------------------------------------------------------

    /// What a session whose harness is gone comes to: every item that was open ends, and the session is
    /// lost.
    pub fn lost(&mut self, reason: &str) -> Vec<SessionEvent> {
        for request in self.requests.abort_all("session_lost", Some(reason)) {
            self.publish_request(request);
        }
        let mut out = Vec::new();
        let mut ids: Vec<String> = self.items.keys().cloned().collect();
        ids.sort();
        for id in ids {
            self.complete_cut_short(&id, ItemStatus::Cancelled, &mut out);
        }
        // A sub-agent of the session goes with it.
        let mut running: Vec<String> = self
            .child_states
            .iter()
            .filter(|(_, state)| **state == SubagentState::Running)
            .map(|(child, _)| child.clone())
            .collect();
        running.sort();
        for child in running {
            self.child_changed(&child, SubagentState::Interrupted, None, &mut out);
        }
        self.turn = None;
        self.pending_turn = None;
        out.push(SessionEvent::SessionLost(SessionLost {
            expected: false,
            opening_id: self.config.opening_id,
            uncertain: false,
            reason: reason.to_owned(),
        }));
        out
    }
}

/// What a sub-agent's state is, from the status a call of the collaboration tools gives it; none for a
/// status this adapter does not know.
fn child_state(status: &str) -> Option<SubagentState> {
    match status {
        "pendingInit" | "running" => Some(SubagentState::Running),
        "completed" => Some(SubagentState::Completed),
        "errored" => Some(SubagentState::Failed),
        "interrupted" | "shutdown" | "notFound" => Some(SubagentState::Interrupted),
        _ => None,
    }
}

/// A raw frame of the harness's protocol, for the session's diagnostics.
#[must_use]
pub fn raw_frame(direction: &str, payload: &Json) -> SessionEvent {
    use orch_agent_contract::events::NativeTraceText;
    let method = payload
        .get("method")
        .and_then(Json::as_str)
        .unwrap_or_default();
    let item = payload
        .pointer("/params/itemId")
        .and_then(Json::as_str)
        .or_else(|| payload.pointer("/params/item/id").and_then(Json::as_str));
    let field = match method {
        "item/agentMessage/delta" | "item/plan/delta" => Some("text"),
        "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => Some("summary"),
        "item/commandExecution/outputDelta" => Some("output"),
        _ => None,
    };
    let mut spans = Vec::new();
    if let (Some(item), Some(field)) = (item, field) {
        spans.push(NativeTraceText {
            start: false,
            stream: format!("{item}:{field}"),
            pointer: Some("/params/delta".into()),
            end: false,
        });
    }
    if matches!(method, "item/started" | "item/completed")
        && let Some(item) = item
    {
        for (field, path) in [
            ("text", "/params/item/text"),
            ("summary", "/params/item/summary"),
            ("output", "/params/item/aggregatedOutput"),
        ] {
            let pointer = payload
                .pointer(path)
                .and_then(Json::as_str)
                .map(|_| path.to_owned());
            spans.push(NativeTraceText {
                start: method == "item/started" || pointer.is_some(),
                stream: format!("{item}:{field}"),
                pointer,
                end: method == "item/completed",
            });
        }
    }
    let opaque_initial_summary = method == "item/started"
        && payload
            .pointer("/params/item/summary")
            .and_then(Json::as_array)
            .is_some_and(|items| !items.is_empty());
    let complete = !opaque_initial_summary
        && (direction == "out"
            || payload.get("id").is_some() && method.is_empty()
            || field.is_some()
            || matches!(
                method,
                "item/started"
                    | "item/completed"
                    | "turn/started"
                    | "turn/completed"
                    | "thread/started"
                    | "thread/closed"
                    | "thread/name/updated"
                    | "thread/status/changed"
                    | "thread/settings/updated"
                    | "thread/tokenUsage/updated"
                    | "turn/plan/updated"
                    | "turn/diff/updated"
                    | "model/rerouted"
                    | "error"
                    | "warning"
                    | "thread/compacted"
                    | "item/fileChange/patchUpdated"
                    | "item/reasoning/summaryPartAdded"
                    | "hook/started"
                    | "hook/completed"
            ));
    SessionEvent::RawFrame(RawFrame {
        text: spans,
        text_complete: complete,
        direction: direction.to_owned(),
        payload: payload.clone(),
    })
}

fn plan_ref(native_turn: &str) -> String {
    format!("plan-{native_turn}")
}

fn started_event(
    turn_id: TurnId,
    native_ref: &str,
    stream: &str,
    parent: Option<String>,
    content: ItemContent,
) -> SessionEvent {
    SessionEvent::ItemStarted(ItemStarted {
        turn_id,
        native_ref: native_ref.to_owned(),
        stream: stream.to_owned(),
        parent_native_ref: if stream == MAIN_STREAM { None } else { parent },
        content,
    })
}

fn time_of_millis(millis: i64) -> Option<Time> {
    chrono::DateTime::from_timestamp_millis(millis).map(Time::new)
}

fn message_phase(item: &Json) -> Option<AgentMessagePhase> {
    match text(item, "phase") {
        "commentary" => Some(AgentMessagePhase::Commentary),
        "final_answer" | "partial_answer" => Some(AgentMessagePhase::Final),
        _ => None,
    }
}

/// The summary of a reasoning item: its parts, one after the other with a blank line between.
fn reasoning_summary(item: &Json) -> String {
    item.get("summary")
        .and_then(Json::as_array)
        .map(|parts| {
            parts
                .iter()
                .filter_map(Json::as_str)
                .collect::<Vec<_>>()
                .join("\n\n")
        })
        .unwrap_or_default()
}

fn item_status_of(item: &Json) -> ItemStatus {
    match text(item, "status") {
        "failed" => ItemStatus::Failed,
        "declined" | "interrupted" => ItemStatus::Cancelled,
        "inProgress" => ItemStatus::InProgress,
        _ => ItemStatus::Completed,
    }
}

/// A breakdown as the harness counts it: its input includes the cached and the cache-write parts, as OpenAI
/// counts, and its output the reasoning, which is how Orch's tokens are counted too.
fn token_usage(breakdown: &Json) -> TokenUsage {
    TokenUsage {
        input_tokens: whole(breakdown, "inputTokens").unwrap_or_default(),
        cached_input_tokens: whole(breakdown, "cachedInputTokens").unwrap_or_default(),
        // Zero where the upstream writes no cache apart (it is a member with a default of its own).
        cache_write_tokens: whole(breakdown, "cacheWriteInputTokens").unwrap_or_default(),
        output_tokens: whole(breakdown, "outputTokens").unwrap_or_default(),
        reasoning_tokens: whole(breakdown, "reasoningOutputTokens").unwrap_or_default(),
        total_tokens: whole(breakdown, "totalTokens").unwrap_or_default(),
    }
}

/// How much of the window it works with this harness reports as usable, in twentieths: nineteen, 95 % (it was
/// seen to report 828 400 of 872 000, and 258 400 of 272 000).
const REPORTED_TWENTIETHS: i64 = 19;
/// How many twentieths make the whole window.
const TWENTIETHS: i64 = 20;

/// Where the harness shortens the conversation, from the window it reports: that is 95 % of the window it works
/// with, and it shortens at nine tenths of that window, its own rule and the one the adapter writes out (for a
/// reported 258 400, at 244 800).
fn compact_point(reported_window: i64) -> i64 {
    crate::parameters::compact_limit(
        reported_window.saturating_mul(TWENTIETHS) / REPORTED_TWENTIETHS,
    )
}

/// A failed image operation is a timeline notice; it does not exhaust the text model's provider.
fn image_generation_failure(item: &Json) -> Option<ErrorPayload> {
    let failure = item.get("failure").filter(|value| !value.is_null());
    if failure.is_none() && text(item, "status") != "failed" {
        return None;
    }
    let failure = failure.unwrap_or(&Json::Null);
    let limited = text(failure, "type") == "usageLimitExceeded";
    let window = opt_text(failure, "limitId");
    let resets_at = failure.get("resetsAt").and_then(|value| {
        value
            .as_i64()
            .and_then(|seconds| chrono::DateTime::from_timestamp(seconds, 0).map(Time::new))
            .or_else(|| serde_json::from_value::<Time>(value.clone()).ok())
    });
    Some(ErrorPayload {
        details: Some(json!({"capability":"image_generation","failure":{
            "code":if limited {"rate_limited"} else {"unavailable"},
            "reason":if limited {"capability_limit"} else {"image_generation_failed"},
            "message":if limited {"Image generation reached its usage limit."} else {"The native image capability did not complete."},
            "retryable":limited,"window":window,"resets_at":resets_at
        }})),
        code: if limited {
            turn_error::IMAGE_GENERATION_LIMIT
        } else {
            turn_error::IMAGE_GENERATION_FAILED
        }
        .to_owned(),
        message: if limited {
            "Image generation reached its usage limit.".to_owned()
        } else {
            opt_text(failure, "message")
                .unwrap_or_else(|| "The image could not be generated.".to_owned())
        },
        retryable: false,
        window,
        resets_at,
    })
}

/// Native image generation returns PNG base64 if no saved path is available. Only the existing
/// output cache is written; a saved original is read in place and never moved or removed.
fn generated_image_blob(
    item: &Json,
    outputs: &OutputStore,
) -> Option<(Hash, String, Option<String>)> {
    let path = text(item, "savedPath");
    if !path.is_empty() {
        return image_blob(path, outputs).map(|(hash, media_type)| {
            (
                hash,
                media_type,
                Path::new(path)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned()),
            )
        });
    }
    use base64::Engine as _;
    let result = item
        .get("result")
        .and_then(Json::as_str)
        .filter(|result| !result.trim().is_empty())
        .or_else(|| item.pointer("/image/result").and_then(Json::as_str))?
        .trim();
    if result.is_empty() {
        return None;
    }
    let (media_type, encoded) = if let Some(data) = result.strip_prefix("data:") {
        let (media_type, encoded) = data.split_once(";base64,")?;
        if !media_type.starts_with("image/") {
            return None;
        }
        (media_type, encoded)
    } else {
        ("image/png", result)
    };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .ok()?;
    if bytes.is_empty() {
        return None;
    }
    let kept = outputs.put(&bytes).ok()?;
    let name = match media_type {
        "image/jpeg" => "generated-image.jpg",
        "image/webp" => "generated-image.webp",
        "image/gif" => "generated-image.gif",
        "image/png" => "generated-image.png",
        _ => "generated-image",
    };
    Some((kept.hash, media_type.to_owned(), Some(name.to_owned())))
}

/// The picture a tool item points to, kept as a blob of its own, with the type its name says. `None` when
/// the file is not on this machine or is not a picture of a kind the mapper knows.
fn image_blob(path: &str, outputs: &OutputStore) -> Option<(Hash, String)> {
    if path.is_empty() || !outputs.native_paths_allowed() {
        return None;
    }
    let media_type = match Path::new(path)
        .extension()?
        .to_str()?
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => return None,
    };
    let bytes = std::fs::read(path).ok()?;
    let kept = outputs.put(&bytes).ok()?;
    Some((kept.hash, media_type.to_owned()))
}

/// The events a history of turns comes to when it is reported again, as `item.started` and `item.completed`
/// for each item and `turn.completed` for each turn that ended, under turn ids that `turn_id` makes from the
/// harness's. A history read twice gives the same events, which a receiver applies once.
pub fn replay(
    turns: &[Json],
    config: MapperConfig,
    ctx: &Context<'_>,
    turn_id: impl Fn(&str) -> TurnId,
) -> Vec<SessionEvent> {
    Replay::new(config).page(turns, ctx, turn_id)
}

/// A history reported again a page of turns at a time: the mapper is kept from one page to the next, and the
/// turns of a page are let go once its events are made, so that a history of any length is held no more than a
/// page at once.
pub struct Replay {
    mapper: Mapper,
    native_thread: String,
}

impl Replay {
    pub(crate) fn with_native_web_results(mut self) -> Self {
        self.mapper = self.mapper.with_native_web_results(true);
        self.mapper.native_web_counts = false;
        self
    }
    pub(crate) fn install_web_results(
        &mut self,
        values: BTreeMap<crate::viewed_images::Key, crate::native_web::Proof>,
    ) {
        self.mapper.install_web_results(values);
    }
    /// A report of the history of the thread `config` names, before its first page.
    #[must_use]
    pub fn new(config: MapperConfig) -> Self {
        Self {
            native_thread: config.native_thread.clone(),
            mapper: Mapper::new(config),
        }
    }

    pub(crate) fn with_external_images(mut self, external: bool) -> Self {
        self.mapper = self.mapper.with_external_images(external);
        self
    }
    pub(crate) fn install_view_results(
        &mut self,
        values: BTreeMap<crate::viewed_images::Key, crate::viewed_images::Prepared>,
    ) {
        self.mapper.install_view_results(values);
    }

    /// The events of the next turns of the history, oldest first, as [`replay`] makes them.
    pub fn page(
        &mut self,
        turns: &[Json],
        ctx: &Context<'_>,
        turn_id: impl Fn(&str) -> TurnId,
    ) -> Vec<SessionEvent> {
        let mut out = Vec::new();
        for turn in turns {
            let native = text(turn, "id");
            if native.is_empty() || text(turn, "status") == "inProgress" {
                continue;
            }
            let clock = recorded_clock(turn);
            let recorded = Context {
                clock: &clock,
                outputs: ctx.outputs,
                windows: ctx.windows,
            };
            self.mapper.expect_turn(turn_id(native));
            let _ = self.mapper.handle(
                "turn/started",
                &json!({ "threadId": self.native_thread, "turn": { "id": native } }),
                &recorded,
            );
            for item in turn
                .get("items")
                .and_then(Json::as_array)
                .into_iter()
                .flatten()
            {
                let completed =
                    json!({ "threadId": self.native_thread, "turnId": native, "item": item });
                out.extend(self.mapper.handle("item/completed", &completed, &recorded));
            }
            out.extend(self.mapper.handle(
                "turn/completed",
                &json!({ "threadId": self.native_thread, "turn": turn }),
                &recorded,
            ));
        }
        out
    }
}

/// The moment a turn of the harness states in seconds under `key`.
fn turn_time(turn: &Json, key: &str) -> Option<Time> {
    whole(turn, key)
        .and_then(|seconds| chrono::DateTime::from_timestamp(seconds, 0))
        .map(Time::new)
}

/// Full turn pages have native turn dates, not the item-list timing envelope.
/// Synthetic history events use that stable anchor: start, otherwise known end.
/// This is a coarse fallback, not a recovered per-item start time.
/// A legacy turn with neither uses epoch zero for the mandatory tool timestamp;
/// its optional recorded `at` remains unknown. Reading never dates old work anew.
fn recorded_clock(turn: &Json) -> orch_types::ManualClock {
    let at = turn_time(turn, "startedAt")
        .or_else(|| turn_time(turn, "completedAt"))
        .map_or(chrono::DateTime::UNIX_EPOCH, Time::get);
    orch_types::ManualClock::new(at)
}

/// The words of a person's message, and how many of its parts were something other than words (a picture, a
/// sound, a skill or a file named), which are not carried.
fn said_words(item: &Json) -> (String, i64) {
    let mut words: Vec<&str> = Vec::new();
    let mut other = 0i64;
    for part in item
        .get("content")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
    {
        match (text(part, "type"), part.get("text").and_then(Json::as_str)) {
            ("text", Some(said)) => words.push(said),
            _ => other += 1,
        }
    }
    (words.join("\n\n"), other)
}

/// What a history of turns comes to as a record, for a person who adopts the thread: for each turn that ended,
/// what the person said in it and the items the mapper makes of the rest, each where it began in the harness's
/// record and under the `native_ref` that [`replay`] gives the same item. A picture or a file that came with the
/// words is counted and not carried.
pub fn record(
    turns: &[Json],
    config: MapperConfig,
    ctx: &Context<'_>,
    turn_id: impl Fn(&str) -> TurnId,
) -> Vec<Vec<RecordedEntry>> {
    let mut recorder = Recorder::new(config, false);
    recorder.page(turns, ctx, turn_id);
    recorder.finish()
}

/// Retains mapper state between bounded image-preparation pages without changing the public record API.
pub(crate) struct Recorder {
    native_thread: String,
    mapper: Mapper,
    record: RecordBuilder,
}
impl Recorder {
    pub(crate) fn with_native_web_results(mut self) -> Self {
        self.mapper = self.mapper.with_native_web_results(true);
        self.mapper.native_web_counts = false;
        self
    }
    pub(crate) fn install_web_results(
        &mut self,
        values: BTreeMap<crate::viewed_images::Key, crate::native_web::Proof>,
    ) {
        self.mapper.install_web_results(values);
    }
    pub(crate) fn new(config: MapperConfig, external_images: bool) -> Self {
        Self {
            native_thread: config.native_thread.clone(),
            mapper: Mapper::new(config).with_external_images(external_images),
            record: RecordBuilder::new(),
        }
    }
    pub(crate) fn install_view_results(
        &mut self,
        values: BTreeMap<crate::viewed_images::Key, crate::viewed_images::Prepared>,
    ) {
        self.mapper.install_view_results(values);
    }
    pub(crate) fn page(
        &mut self,
        turns: &[Json],
        ctx: &Context<'_>,
        turn_id: impl Fn(&str) -> TurnId,
    ) {
        let native_thread = &self.native_thread;
        let mapper = &mut self.mapper;
        let record = &mut self.record;
        for turn in turns {
            let native = text(turn, "id");
            if native.is_empty() || text(turn, "status") == "inProgress" {
                continue;
            }
            let started_at = turn_time(turn, "startedAt");
            let ended_at = turn_time(turn, "completedAt").or(started_at);
            let clock = recorded_clock(turn);
            let recorded = Context {
                clock: &clock,
                outputs: ctx.outputs,
                windows: ctx.windows,
            };
            record.begin_turn();
            mapper.expect_turn(turn_id(native));
            let _ = mapper.handle(
                "turn/started",
                &json!({ "threadId": native_thread, "turn": { "id": native } }),
                &recorded,
            );
            for item in turn
                .get("items")
                .and_then(Json::as_array)
                .into_iter()
                .flatten()
            {
                if text(item, "type") == "userMessage" {
                    let (words, left_out) = said_words(item);
                    record.said(text(item, "id"), words, left_out, started_at);
                    continue;
                }
                let completed =
                    json!({ "threadId": native_thread, "turnId": native, "item": item });
                record.events(
                    mapper.handle("item/completed", &completed, &recorded),
                    ended_at,
                );
            }
            record.events(
                mapper.handle(
                    "turn/completed",
                    &json!({ "threadId": native_thread, "turn": turn }),
                    &recorded,
                ),
                ended_at,
            );
        }
    }
    pub(crate) fn finish(self) -> Vec<Vec<RecordedEntry>> {
        self.record.finish()
    }
}

#[cfg(test)]
mod recorded_images;

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use orch_agent_contract::events::{HarnessRequestKind, OUTPUT_INLINE_MAX_BYTES};
    use orch_types::ManualClock;

    const THREAD: &str = "thr_main";
    const TURN: &str = "turn_1";

    #[test]
    fn an_isolated_native_image_path_never_reads_a_file_on_the_connector() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("private.png");
        std::fs::write(&path, b"private connector bytes").unwrap();
        let outputs = OutputStore::new(dir.path().join("outputs"));
        assert!(image_blob(path.to_str().unwrap(), &outputs).is_some());
        outputs.deny_native_paths();
        assert!(image_blob(path.to_str().unwrap(), &outputs).is_none());
        assert!(generated_image_blob(&json!({"savedPath":path,"result":""}), &outputs).is_none());
    }

    fn id(n: u8) -> Id {
        format!("0199abcd-1234-7000-8000-0000000000{n:02}")
            .parse()
            .unwrap()
    }

    struct Rig {
        mapper: Mapper,
        outputs: OutputStore,
        clock: ManualClock,
        windows: Option<Windows>,
        _dir: tempfile::TempDir,
    }

    impl Rig {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            Self {
                mapper: Mapper::new(MapperConfig {
                    opening_id: orch_types::new_id(),
                    output_capture_bytes: 67_108_864,
                    thread_id: id(1),
                    segment_id: id(2),
                    native_thread: THREAD.into(),
                    directory: "/workspace/web".into(),
                }),
                outputs: OutputStore::new(dir.path().join("outputs")),
                clock: ManualClock::new(
                    chrono::Utc
                        .with_ymd_and_hms(2026, 10, 11, 10, 0, 0)
                        .unwrap(),
                ),
                windows: None,
                _dir: dir,
            }
        }

        fn feed(&mut self, method: &str, params: Json) -> Vec<SessionEvent> {
            let ctx = Context {
                clock: &self.clock,
                outputs: &self.outputs,
                windows: self.windows.as_ref(),
            };
            self.mapper.handle(method, &params, &ctx)
        }

        fn begin(&mut self) -> Vec<SessionEvent> {
            self.mapper.expect_turn(id(9));
            self.feed(
                "turn/started",
                json!({ "threadId": THREAD, "turn": { "id": TURN } }),
            )
        }

        fn item_started(&mut self, item: Json) -> Vec<SessionEvent> {
            self.feed("item/started", json!({ "threadId": THREAD, "turnId": TURN, "item": item, "startedAtMs": 1_791_716_400_000_i64 }))
        }

        fn item_completed(&mut self, item: Json) -> Vec<SessionEvent> {
            self.feed("item/completed", json!({ "threadId": THREAD, "turnId": TURN, "item": item, "completedAtMs": 1_791_716_401_500_i64 }))
        }

        fn end(&mut self, status: &str, error: Json) -> Vec<SessionEvent> {
            self.feed("turn/completed", json!({ "threadId": THREAD, "turn": { "id": TURN, "status": status, "error": error } }))
        }
    }

    fn kinds(events: &[SessionEvent]) -> Vec<&'static str> {
        events
            .iter()
            .filter(|event| !matches!(event, SessionEvent::BackgroundTasks(_)))
            .map(SessionEvent::kind)
            .collect()
    }

    #[test]
    fn a_forwarded_native_review_names_its_admitted_parent_on_start_and_completion() {
        let mut rig = Rig::new();
        rig.mapper = rig
            .mapper
            .with_review_model(Some("parent-model".into()), true);
        rig.mapper.expect_turn_model(id(9), "parent-model");
        rig.feed(
            "turn/started",
            json!({"threadId":THREAD,"turn":{"id":TURN}}),
        );
        for (method, status) in [
            ("item/autoApprovalReview/started", "inProgress"),
            ("item/autoApprovalReview/completed", "approved"),
        ] {
            let events = rig.feed(
                method,
                json!({"threadId":THREAD,"turnId":TURN,
                "reviewId":"parent-review","targetItemId":"command-1",
                "review":{"status":status,"rationale":"The native decision"},
                "action":{"type":"command","command":"true"}}),
            );
            let payload = events
                .iter()
                .find_map(|event| match event {
                    SessionEvent::ItemStarted(item) => match &item.content {
                        ItemContent::ToolCall(call) => serde_json::to_value(call).ok(),
                        _ => None,
                    },
                    SessionEvent::ItemCompleted(item) => Some(item.payload.clone()),
                    _ => None,
                })
                .expect("the native reviewer has an ordinary timeline card");
            assert_eq!(payload["tool"]["result"]["model"], "parent-model");
            assert_eq!(payload["tool"]["result"]["reported"], false);
            assert_eq!(payload["tool"]["result"]["outcome"], status);
        }
    }

    const IMAGE_PIXEL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

    #[test]
    fn web_actions_name_search_open_and_find_without_losing_the_native_action()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut rig = Rig::new();
        rig.begin();
        for (native, normalized, title) in [
            (
                json!({"type":"search", "query":"orchards"}),
                json!({"type":"search"}),
                "Search the web: orchards",
            ),
            (
                json!({"type":"openPage", "url":"https://docs.example.invalid/guide"}),
                json!({"type":"open_page", "url":"https://docs.example.invalid/guide"}),
                "Open page: https://docs.example.invalid/guide",
            ),
            (
                json!({"type":"findInPage", "url":null, "pattern":"harvest"}),
                json!({"type":"find_in_page", "url":null, "pattern":"harvest"}),
                "Find in page: harvest",
            ),
            (
                json!({"type":"openPage", "url":null}),
                json!({"type":"open_page", "url":null}),
                "Open page",
            ),
            (
                json!({"type":"futureAction", "extra":true}),
                json!({"type":"other"}),
                "Web action",
            ),
        ] {
            let events = rig
                .item_completed(json!({"type":"webSearch", "id":format!("action-{title}"),
                "query":"orchards", "action":native, "results":[]}));
            let completed = events
                .iter()
                .find_map(|event| match event {
                    SessionEvent::ItemCompleted(item) => Some(item),
                    _ => None,
                })
                .ok_or("the web action completed")?;
            assert_eq!(completed.payload["title"], title);
            assert_eq!(completed.payload["tool"]["action"], normalized);
            let raw: Json = serde_json::from_str(
                completed.payload["raw"]["input"]["inline"]
                    .as_str()
                    .ok_or("raw input")?,
            )?;
            assert_eq!(
                raw["action"], native,
                "the original native vocabulary is retained only in raw source"
            );
        }
        let old = rig.item_completed(
            json!({"type":"webSearch", "id":"legacy-search", "query":"orchards", "results":[]}),
        );
        assert!(old.iter().any(|event| matches!(event, SessionEvent::ItemCompleted(item)
            if item.payload["title"] == "Search the web: orchards" && item.payload["tool"].get("action").is_none())));
        Ok(())
    }

    #[test]
    fn retained_tool_input_keeps_its_own_reference_without_becoming_an_output_attachment() {
        let mut rig = Rig::new();
        rig.begin();
        let arguments = json!({"text":"input only ".repeat(4_000)});
        let events = rig.item_completed(json!({"type":"dynamicToolCall","id":"input-only","tool":"outline","arguments":arguments,"contentItems":null,"success":true,"status":"completed"}));
        let completed = events
            .iter()
            .find_map(|event| match event {
                SessionEvent::ItemCompleted(item) => Some(item),
                _ => None,
            })
            .expect("completed");
        let call: ToolCallPayload = serde_json::from_value(completed.payload.clone()).unwrap();
        let input = call.raw.input.blob.expect("the complete input is retained");
        assert!(call.raw.output.is_none());
        assert!(
            completed.output_blob.is_none(),
            "an input is not an output attachment"
        );
        let held: Json = serde_json::from_slice(
            &std::fs::read(rig.outputs.directory().join(input.to_string())).unwrap(),
        )
        .unwrap();
        assert_eq!(held["arguments"], arguments);
    }

    #[test]
    fn mcp_image_results_keep_their_tool_origin_bytes_and_replay_identity()
    -> Result<(), Box<dyn std::error::Error>> {
        use base64::Engine as _;
        let mut rig = Rig::new();
        rig.begin();
        let item = json!({"type":"mcpToolCall", "id":"pictures", "server":"gallery", "tool":"render",
            "status":"completed", "arguments":{"prompt":"an orchard"}, "result":{"content":[
                {"type":"text", "text":"Two views"},
                {"type":"image", "mimeType":"image/png", "data":IMAGE_PIXEL, "name":"orchard.png"},
                {"type":"image", "mimeType":"image/png", "data":IMAGE_PIXEL}
            ], "structuredContent":{"description":"An orchard"}}});
        rig.item_started(
            json!({"type":"mcpToolCall", "id":"pictures", "server":"gallery", "tool":"render"}),
        );
        rig.mapper.expect_turn(id(8));
        rig.feed(
            "turn/started",
            json!({"threadId":THREAD, "turn":{"id":"next-turn"}}),
        );
        let events = rig.item_completed(item.clone());
        let images: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                SessionEvent::ItemStarted(started)
                    if matches!(
                        &started.content,
                        ItemContent::ToolCall(ToolCallPayload {
                            tool: ToolPayload::Image { .. },
                            ..
                        })
                    ) =>
                {
                    Some(started)
                }
                _ => None,
            })
            .collect();
        assert_eq!(images.len(), 2);
        let mut refs = Vec::new();
        for image in images {
            assert_eq!(
                image.turn_id,
                id(9),
                "the open native tool owns the late image"
            );
            assert_eq!(image.stream, MAIN_STREAM);
            assert_eq!(image.parent_native_ref.as_deref(), Some("pictures"));
            let ItemContent::ToolCall(call) = &image.content else {
                return Err("an image call".into());
            };
            assert!(call.duration_ms.is_none());
            let ToolPayload::Image {
                blob,
                media_type,
                caption,
                capability,
                ..
            } = &call.tool
            else {
                return Err("an image payload".into());
            };
            assert_eq!(media_type, "image/png");
            assert!(caption.is_none(), "no revised prompt was supplied");
            assert!(
                capability.is_none(),
                "a tool attachment is not proof of generation"
            );
            assert_eq!(
                std::fs::read(rig.outputs.directory().join(blob.to_string()))?,
                base64::engine::general_purpose::STANDARD.decode(IMAGE_PIXEL)?
            );
            refs.push(image.native_ref.clone());
        }
        assert_eq!(std::fs::read_dir(rig.outputs.directory())?.count(), 2);
        let parent = events
            .iter()
            .find_map(|event| match event {
                SessionEvent::ItemCompleted(item) if item.native_ref == "pictures" => Some(item),
                _ => None,
            })
            .ok_or("the original MCP completion remains")?;
        assert_eq!(
            parent.payload["tool"]["result"]["content"][0]["text"],
            "Two views"
        );
        assert_eq!(
            parent.payload["tool"]["result"]["structuredContent"]["description"],
            "An orchard"
        );
        assert!(
            !parent.payload.to_string().contains(IMAGE_PIXEL),
            "binary parts have image items"
        );
        let raw_blob = parent
            .output_blob
            .as_ref()
            .ok_or("the original raw result is retained")?;
        let original: Json = serde_json::from_slice(&std::fs::read(
            rig.outputs.directory().join(raw_blob.hash.to_string()),
        )?)?;
        assert_eq!(original, item["result"], "raw source is complete on demand");
        assert!(
            !rig.item_completed(item.clone())
                .iter()
                .any(|event| matches!(event,
            SessionEvent::ItemStarted(started) if started.native_ref.starts_with("image-result:"))),
            "a late duplicate without its original open tool cannot borrow the new turn"
        );

        let ctx = Context {
            clock: &rig.clock,
            outputs: &rig.outputs,
            windows: None,
        };
        let replayed = replay(
            &[json!({"id":TURN, "status":"completed", "items":[item]})],
            MapperConfig {
                opening_id: orch_types::new_id(),
                output_capture_bytes: 67_108_864,
                thread_id: id(1),
                segment_id: id(2),
                native_thread: THREAD.into(),
                directory: "/workspace/web".into(),
            },
            &ctx,
            |_| id(9),
        );
        let replay_refs: Vec<_> = replayed
            .iter()
            .filter_map(|event| match event {
                SessionEvent::ItemStarted(started)
                    if started.native_ref.starts_with("image-result:") =>
                {
                    Some(started.native_ref.clone())
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            replay_refs, refs,
            "the normal receiver applies the same native refs once"
        );
        assert_eq!(std::fs::read_dir(rig.outputs.directory())?.count(), 2);
        Ok(())
    }

    #[test]
    fn mcp_image_results_report_missing_invalid_and_unretainable_bytes()
    -> Result<(), Box<dyn std::error::Error>> {
        let invalid = [
            json!({"type":"image", "mimeType":"text/plain", "data":IMAGE_PIXEL}),
            json!({"type":"image", "mimeType":"image/png", "url":"https://outside.invalid/picture.png"}),
            json!({"type":"image", "mimeType":"image/png", "data":"invalid base64"}),
            json!({"type":"image", "mimeType":"image/png", "data":""}),
            json!({"type":"image", "mimeType":"image/png", "data":IMAGE_PIXEL}),
        ];
        for (index, part) in invalid.iter().enumerate() {
            let mut rig = Rig::new();
            if index == invalid.len() - 1 {
                let unavailable = rig._dir.path().join("unavailable-output-store");
                std::fs::write(&unavailable, b"a file cannot be an output directory")?;
                rig.outputs = OutputStore::new(unavailable);
            }
            rig.begin();
            let events = rig.item_completed(json!({"type":"mcpToolCall", "id":"bad-image",
                "server":"gallery", "tool":"render", "status":"completed", "result":{"content":[part]}}));
            let failures: Vec<_> = events
                .iter()
                .filter_map(|event| match event {
                    SessionEvent::ItemStarted(started)
                        if started.parent_native_ref.as_deref() == Some("bad-image") =>
                    {
                        Some(started)
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(failures.len(), 1);
            assert!(matches!(&failures[0].content, ItemContent::Error(error)
                if error.code == "image_result_unavailable" && error.window.is_none() && error.resets_at.is_none()));
            assert!(events.iter().any(|event| matches!(event,
                SessionEvent::ItemCompleted(item) if item.native_ref == failures[0].native_ref && item.status == ItemStatus::Failed)));
        }
        Ok(())
    }

    #[test]
    fn a_retained_output_never_claims_different_bytes_under_a_matching_file_name()
    -> std::io::Result<()> {
        let rig = Rig::new();
        let bytes = b"an actual tool result";
        std::fs::create_dir_all(rig.outputs.directory())?;
        let path = rig.outputs.directory().join(Hash::of(bytes).to_string());
        std::fs::write(&path, b"different bytes")?;
        assert!(rig.outputs.put(bytes).is_err());
        assert_eq!(std::fs::read(path)?, b"different bytes");
        Ok(())
    }

    #[test]
    fn a_credit_program_refusal_retains_its_reason_in_the_native_error_item() {
        let mut rig = Rig::new();
        rig.begin();
        let body = json!({"error":{"code":"codex_byok_restricted_by_api_credit_promo","type":"invalid_request_error","message":"An Organization Owner must cancel the monthly API Credits benefit in billing."}}).to_string();
        let events = rig.feed("error", json!({"threadId":THREAD,"turnId":TURN,"willRetry":false,"error":{"message":body,"codexErrorInfo":{"httpConnectionFailed":{"httpStatusCode":400}},"additionalDetails":null}}));
        let error = events
            .iter()
            .find_map(|event| match event {
                SessionEvent::ItemStarted(item) => match &item.content {
                    ItemContent::Error(error) => Some(error),
                    _ => None,
                },
                _ => None,
            })
            .unwrap();
        assert_eq!(error.code, "model_unavailable");
        assert_eq!(error.details.as_ref().unwrap()["reason"], "credit_program");
        assert!(!error.retryable);
    }

    #[test]
    fn image_generation_keeps_a_saved_original_and_its_revised_prompt_as_an_image_result() {
        use base64::Engine as _;
        let mut rig = Rig::new();
        rig.begin();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(IMAGE_PIXEL)
            .unwrap();
        let path = rig._dir.path().join("generated.png");
        std::fs::write(&path, &bytes).unwrap();
        let started = rig.item_started(json!({"type":"imageGeneration","id":"draw-saved","status":"in_progress","result":"","revisedPrompt":null,"savedPath":null}));
        assert!(
            !started
                .iter()
                .any(|event| matches!(event, SessionEvent::ItemStarted(_)))
        );
        let events = rig.item_completed(json!({"type":"imageGeneration","id":"draw-saved","status":"completed","result":"","savedPath":path,"revisedPrompt":"An orchard in morning light.","failure":null}));
        let completed = events
            .iter()
            .find_map(|event| match event {
                SessionEvent::ItemCompleted(item) => Some(item),
                _ => None,
            })
            .unwrap();
        assert_eq!(completed.payload["tool"]["kind"], "image");
        assert_eq!(completed.payload["tool"]["capability"], "image_generation");
        assert_eq!(
            completed.payload["tool"]["caption"],
            "An orchard in morning light."
        );
        assert_eq!(completed.payload["tool"]["media_type"], "image/png");
        let hash = Hash::of(&bytes);
        assert_eq!(completed.payload["tool"]["blob"], hash.to_string());
        assert_eq!(
            std::fs::read(rig.outputs.directory().join(hash.to_string())).unwrap(),
            bytes
        );
        assert_eq!(
            std::fs::read(path).unwrap(),
            bytes,
            "the native original stays in place"
        );
    }

    #[test]
    fn image_generation_uses_inline_bytes_when_no_saved_path_was_reported() {
        use base64::Engine as _;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(IMAGE_PIXEL)
            .unwrap();
        for result in [
            IMAGE_PIXEL.to_owned(),
            format!("data:image/png;base64,{IMAGE_PIXEL}"),
        ] {
            let mut rig = Rig::new();
            rig.begin();
            let events = rig.item_completed(json!({"type":"imageGeneration","id":"draw-inline","status":"completed","result":result,"savedPath":null,"revisedPrompt":"The revised prompt.","failure":null}));
            let completed = events
                .iter()
                .find_map(|event| match event {
                    SessionEvent::ItemCompleted(item) => Some(item),
                    _ => None,
                })
                .unwrap();
            assert_eq!(completed.payload["tool"]["kind"], "image");
            assert_eq!(completed.payload["tool"]["capability"], "image_generation");
            assert_eq!(completed.payload["tool"]["caption"], "The revised prompt.");
            let hash = Hash::of(&bytes);
            assert_eq!(completed.payload["tool"]["blob"], hash.to_string());
            assert_eq!(
                std::fs::read(rig.outputs.directory().join(hash.to_string())).unwrap(),
                bytes
            );
            assert!(
                !rig._dir.path().join("generated-image.png").exists(),
                "inline bytes use only the existing output cache"
            );
        }
    }

    fn generated_image(id: &str) -> Json {
        json!({"type":"imageGeneration","id":id,"status":"completed","result":IMAGE_PIXEL,"savedPath":null,"revisedPrompt":"A native orchard.","failure":null})
    }

    #[test]
    fn native_image_counts_use_the_answered_model_once_without_changing_tokens() {
        let mut rig = Rig::new();
        rig.mapper = rig
            .mapper
            .with_native_web_results(true)
            .with_opened_model("native-model", Some("native-model"));
        rig.begin();
        let before = rig.mapper.turn.as_ref().unwrap().usage;
        let first = rig.item_completed(generated_image("counted-native-image"));
        assert_eq!(
            web_counts(&first),
            BTreeMap::from([(("native-model".into(), "image_generation".into()), 1)])
        );
        assert_eq!(rig.mapper.turn.as_ref().unwrap().usage, before);
        assert!(
            first
                .iter()
                .filter_map(|event| match event {
                    SessionEvent::UsageUpdated(usage) => usage.report.as_ref(),
                    _ => None,
                })
                .all(|report| report.counters_only
                    && report.models.iter().all(
                        |model| !model.tokens_reported && model.tokens == TokenUsage::default()
                    ))
        );
        let repeated = rig.item_completed(generated_image("counted-native-image"));
        assert!(web_counts(&repeated).is_empty());
        assert_eq!(
            rig.mapper.turn.as_ref().unwrap().native_counts
                [&("native-model".into(), "image_generation")],
            Some(1)
        );
        let failed = rig.item_completed(json!({"type":"imageGeneration","id":"failed-image","status":"failed","result":"","savedPath":null,
            "failure":{"type":"usageLimitExceeded","limitId":"synthetic-images"}}));
        assert!(web_counts(&failed).is_empty());
        let view = rig
            .item_completed(json!({"type":"imageView","id":"view-only","path":"missing-view.png"}));
        assert!(web_counts(&view).is_empty());
        assert_eq!(
            rig.mapper.turn.as_ref().unwrap().native_counts
                [&("native-model".into(), "image_generation")],
            Some(1)
        );
    }

    #[test]
    fn native_image_results_need_their_own_turn_and_never_guess_an_unreported_model() {
        let mut rig = Rig::new();
        rig.mapper = rig.mapper.with_native_web_results(true);
        rig.begin();
        let stale = rig.feed(
            "item/completed",
            json!({"threadId":THREAD,"turnId":"stale-turn","item":generated_image("stale-image")}),
        );
        assert!(
            stale
                .iter()
                .all(|event| !matches!(event, SessionEvent::ItemStarted(_)))
        );
        assert!(stale.iter().all(|event|!matches!(event,SessionEvent::ItemCompleted(item) if item.payload["tool"]["kind"]=="image")));
        assert!(web_counts(&stale).is_empty());
        assert!(!rig.mapper.items.contains_key("stale-image"));
        let unreported = rig.item_completed(generated_image("unreported-model"));
        assert!(unreported.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.payload["tool"]["capability"]=="image_generation")), "a current image remains visible even when its model is unknown");
        assert!(web_counts(&unreported).is_empty());
        rig.mapper = rig.mapper.with_opened_model("previous", Some("previous"));
        rig.mapper.expect_turn_model(id(8), "new-model");
        rig.feed(
            "turn/started",
            json!({"threadId":THREAD,"turn":{"id":"new-turn"}}),
        );
        let changed = rig.feed(
            "item/completed",
            json!({"threadId":THREAD,"turnId":"new-turn","item":generated_image("changed-model")}),
        );
        assert!(
            web_counts(&changed).is_empty(),
            "the old opening answer is no proof of the later model choice"
        );
    }

    #[test]
    fn a_childs_proven_image_count_names_its_reported_model_and_record_reads_never_charge() {
        let mut rig = Rig::new();
        rig.mapper = rig
            .mapper
            .with_native_web_results(true)
            .with_opened_model("parent-model", Some("parent-model"));
        rig.begin();
        rig.feed(
            "thread/started",
            json!({"thread":{"id":"image-child","parentThreadId":THREAD}}),
        );
        rig.feed(
            "turn/started",
            json!({"threadId":"image-child","turn":{"id":"child-turn"}}),
        );
        rig.feed("model/rerouted",json!({"threadId":"image-child","turnId":"child-turn","fromModel":"requested-child","toModel":"actual-child"}));
        let child=rig.feed("item/completed",json!({"threadId":"image-child","turnId":"child-turn","item":generated_image("child-draw")}));
        assert_eq!(
            web_counts(&child),
            BTreeMap::from([(("actual-child".into(), "image_generation".into()), 1)])
        );
        let config = rig.mapper.config.clone();
        let mut replay = Replay::new(config).with_native_web_results();
        let ctx = Context {
            clock: &rig.clock,
            outputs: &rig.outputs,
            windows: None,
        };
        let turns =
            [json!({"id":TURN,"status":"completed","items":[generated_image("historical-draw")]})];
        let historical = replay.page(&turns, &ctx, |_| id(9));
        assert!(historical.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.payload["tool"]["capability"]=="image_generation")));
        assert!(
            web_counts(&historical).is_empty(),
            "reading actual retained native output cannot charge another generation"
        );
    }

    #[test]
    fn schema_derived_image_generation_limit_keeps_reset_and_does_not_fail_the_text_turn() {
        let mut rig = Rig::new();
        rig.begin();
        rig.item_started(json!({"type":"imageGeneration","id":"draw-limit","status":"in_progress","result":"","savedPath":null}));
        let reset = 1_791_810_152_i64;
        let events = rig.item_completed(json!({"type":"imageGeneration","id":"draw-limit","status":"failed","result":"","savedPath":null,"revisedPrompt":"An orchard.",
            "failure":{"type":"usageLimitExceeded","limitId":"imagegen_premium","resetsAt":reset}}));
        assert!(events.iter().any(|event| matches!(event, SessionEvent::ItemStarted(item) if matches!(&item.content, ItemContent::Error(error) if error.code == turn_error::IMAGE_GENERATION_LIMIT))));
        assert!(!events.iter().any(|event| matches!(event, SessionEvent::ItemStarted(item) if matches!(&item.content, ItemContent::ToolCall(_)))));
        let completed = events
            .iter()
            .find_map(|event| match event {
                SessionEvent::ItemCompleted(item) => Some(item),
                _ => None,
            })
            .unwrap();
        assert_eq!(completed.status, ItemStatus::Failed);
        assert_eq!(completed.payload["window"], "imagegen_premium");
        let resets: Time = serde_json::from_value(completed.payload["resets_at"].clone()).unwrap();
        assert_eq!(resets.unix_millis(), reset * 1_000);
        assert!(rig.end("completed", Json::Null).iter().any(|event| matches!(event, SessionEvent::TurnCompleted(turn) if turn.status == TurnOutcome::Completed && turn.error.is_none())));
    }

    #[test]
    fn image_generation_failure_without_a_reset_does_not_invent_one() {
        let mut rig = Rig::new();
        rig.begin();
        let events = rig.item_completed(json!({"type":"imageGeneration","id":"draw-failed","status":"failed","result":"","savedPath":null,"failure":null}));
        let completed = events
            .iter()
            .find_map(|event| match event {
                SessionEvent::ItemCompleted(item) => Some(item),
                _ => None,
            })
            .unwrap();
        assert_eq!(
            completed.payload["code"],
            turn_error::IMAGE_GENERATION_FAILED
        );
        assert!(completed.payload.get("resets_at").is_none());
        assert!(completed.payload.get("window").is_none());
    }

    #[test]
    fn background_command_completion_reports_the_original_turn_without_a_native_wake() {
        use orch_agent_contract::background::BackgroundTaskState;
        let mut rig = Rig::new();
        rig.begin();
        rig.item_started(command(
            "build",
            "inProgress",
            json!("22"),
            Json::Null,
            Json::Null,
        ));
        let ended = rig.end("completed", Json::Null);
        assert!(ended.iter().any(
            |event| matches!(event, SessionEvent::BackgroundTasks(report)
            if report.tasks.iter().any(|task| task.state == BackgroundTaskState::Running))
        ));
        let completed = rig.item_completed(command(
            "build",
            "failed",
            json!("22"),
            json!("failed"),
            json!(2),
        ));
        let task = completed
            .iter()
            .find_map(|event| match event {
                SessionEvent::BackgroundTasks(report) => {
                    assert!(!report.self_waking);
                    assert!(report.native_wake.is_none());
                    report.tasks.first()
                }
                _ => None,
            })
            .expect("the terminal completion is a task event for controller admission");
        assert_eq!(task.origin_turn, id(9));
        assert_eq!(task.native_item_ref, "build");
        assert_eq!(task.exit_code, Some(2));
        assert_eq!(task.state, BackgroundTaskState::Failed);
        assert!(!rig.mapper.background_running());
        assert!(
            !completed
                .iter()
                .any(|event| matches!(event, SessionEvent::TurnStarted(_)))
        );
    }

    #[test]
    fn late_child_completion_keeps_its_native_name_nickname_role_and_origin() {
        use orch_agent_contract::background::BackgroundTaskState;
        let mut rig = Rig::new();
        rig.begin();
        rig.item_started(
            json!({"type":"collabAgentToolCall","id":"spawn","tool":"spawnAgent",
            "status":"inProgress","receiverThreadIds":["child"],"agentsStates":{}}),
        );
        rig.feed(
            "thread/started",
            json!({"thread":{"id":"child","parentThreadId":THREAD,
            "name":"Review changes","agentNickname":"Finch","agentRole":"reviewer"}}),
        );
        rig.item_completed(json!({"type":"collabAgentToolCall","id":"spawn","tool":"spawnAgent",
            "status":"completed","receiverThreadIds":["child"],"agentsStates":{"child":{"status":"running"}}}));
        rig.end("completed", Json::Null);
        let completed = rig.feed(
            "turn/completed",
            json!({"threadId":"child",
            "turn":{"id":"child-run","status":"failed"}}),
        );
        let task = completed
            .iter()
            .find_map(|event| match event {
                SessionEvent::BackgroundTasks(report) => report.tasks.first(),
                _ => None,
            })
            .expect("a failed child completes independently of its foreground parent");
        assert_eq!(task.origin_turn, id(9));
        assert_eq!(task.native_item_ref, "spawn");
        assert_eq!(task.name.as_deref(), Some("Review changes"));
        assert_eq!(task.nickname.as_deref(), Some("Finch"));
        assert_eq!(task.role.as_deref(), Some("reviewer"));
        assert_eq!(task.state, BackgroundTaskState::Failed);
        assert!(!task.can_end);
    }

    #[test]
    fn new_input_to_an_idle_child_binds_its_next_work_to_the_new_origin() {
        let mut rig = Rig::new();
        rig.begin();
        rig.item_started(json!({"type":"collabAgentToolCall","id":"spawn","tool":"spawnAgent","status":"inProgress","receiverThreadIds":["child"],"agentsStates":{}}));
        rig.feed(
            "thread/started",
            json!({"thread":{"id":"child","parentThreadId":THREAD,"name":"Review"}}),
        );
        rig.item_completed(json!({"type":"collabAgentToolCall","id":"spawn","tool":"spawnAgent","status":"completed","receiverThreadIds":["child"],"agentsStates":{"child":{"status":"completed"}}}));
        rig.end("completed", Json::Null);
        rig.mapper.expect_turn(id(10));
        rig.feed(
            "turn/started",
            json!({"threadId":THREAD,"turn":{"id":"next-root"}}),
        );
        let events=rig.feed("item/started",json!({"threadId":THREAD,"turnId":"next-root","item":{"type":"collabAgentToolCall","id":"send-again","tool":"sendInput","status":"inProgress","receiverThreadIds":["child"],"agentsStates":{}}}));
        let task = events
            .iter()
            .find_map(|event| match event {
                SessionEvent::BackgroundTasks(report) => report.tasks.first(),
                _ => None,
            })
            .expect("new owned child work");
        assert_eq!(task.origin_turn, id(10));
        assert_eq!(task.native_item_ref, "send-again");
        assert_eq!(task.label, "Review");
    }

    #[test]
    fn a_missing_or_unknown_turn_status_is_not_reported_as_success() {
        for status in ["", "new_status"] {
            let mut rig = Rig::new();
            rig.begin();
            let events = rig.end(status, Json::Null);
            let [SessionEvent::TurnCompleted(end)] = events.as_slice() else {
                panic!("one completed event");
            };
            assert_eq!(end.status, TurnOutcome::Failed);
            let error = end.error.as_ref().expect("the failure has a reason");
            assert_eq!(error.code, turn_error::HARNESS_ERROR);
            assert!(error.message.contains("unrecognized turn status"));
            assert_eq!(error.said.as_deref(), Some(status));
        }
    }

    #[test]
    fn native_question_rpc_keeps_its_input_and_answer_until_native_resolution() {
        let mut rig = Rig::new();
        rig.begin();
        let request = json!({"threadId":THREAD,"turnId":TURN,"itemId":"question",
            "questions":[{"id":"choice","question":"Which?"}]});
        let started = rig
            .mapper
            .user_input_requested(&request, "Which?", rig.clock.time())
            .unwrap();
        let SessionEvent::ItemStarted(item) = started else {
            panic!("question source")
        };
        assert_eq!(item.turn_id, id(9));
        assert_eq!(item.native_ref, "question");
        let ItemContent::ToolCall(call) = item.content else {
            panic!("native call")
        };
        assert_eq!(
            serde_json::from_str::<Json>(&call.raw.input.inline).unwrap(),
            request
        );
        assert!(call.raw.output.is_none());
        assert!(
            rig.mapper
                .user_input_requested(&request, "Which?", rig.clock.time())
                .is_none()
        );
        let response = json!({"answers":{"choice":{"answers":["  exact answer  "]}}});
        rig.mapper.user_input_answered("question", &response);
        assert!(
            rig.mapper.items.contains_key("question"),
            "writing an answer does not confirm native resolution"
        );
        let completed = rig.mapper.user_input_resolved("question", rig.clock.time());
        let [SessionEvent::ItemCompleted(item)] = completed.as_slice() else {
            panic!("one completion")
        };
        assert_eq!(item.status, ItemStatus::Completed);
        let call: ToolCallPayload = serde_json::from_value(item.payload.clone()).unwrap();
        assert_eq!(
            serde_json::from_str::<Json>(&call.raw.output.unwrap().inline).unwrap(),
            response
        );
        assert!(
            rig.mapper
                .user_input_resolved("question", rig.clock.time())
                .is_empty()
        );
        assert_eq!(kinds(&rig.end("completed", Json::Null)), ["turn.completed"]);
    }

    #[test]
    fn native_question_withdrawal_and_turn_or_session_loss_never_invent_success() {
        for (end, answered) in [
            ("resolved", false),
            ("turn", false),
            ("turn", true),
            ("lost", false),
            ("lost", true),
        ] {
            let mut rig = Rig::new();
            rig.begin();
            let request =
                json!({"threadId":THREAD,"turnId":TURN,"itemId":"question","questions":[]});
            assert!(
                rig.mapper
                    .user_input_requested(&request, "Question", rig.clock.time())
                    .is_some()
            );
            if answered {
                rig.mapper
                    .user_input_answered("question", &json!({"answers":{}}));
            }
            let events = match end {
                "resolved" => rig.mapper.user_input_resolved("question", rig.clock.time()),
                "turn" => rig.end("interrupted", Json::Null),
                _ => rig.mapper.lost("gone"),
            };
            let ended: Vec<_> = events
                .iter()
                .filter_map(|event| match event {
                    SessionEvent::ItemCompleted(item) if item.native_ref == "question" => {
                        Some(item)
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(ended.len(), 1);
            assert_eq!(ended[0].status, ItemStatus::Cancelled);
            assert!(
                rig.mapper
                    .user_input_resolved("question", rig.clock.time())
                    .is_empty()
            );
        }
    }

    #[test]
    fn a_question_from_an_old_native_turn_cannot_be_an_item_of_the_current_turn() {
        let mut rig = Rig::new();
        rig.begin();
        let request =
            json!({"threadId":THREAD,"turnId":"old-turn","itemId":"question","questions":[]});
        assert!(
            rig.mapper
                .user_input_requested(&request, "Question", rig.clock.time())
                .is_none()
        );
        assert!(rig.mapper.items.is_empty());
    }

    fn message(id: &str, text: &str) -> Json {
        json!({ "type": "agentMessage", "id": id, "text": text, "phase": null, "memoryCitation": null, "delivery": null, "questions": null })
    }

    fn command(id: &str, status: &str, process: Json, output: Json, exit: Json) -> Json {
        json!({ "type": "commandExecution", "id": id, "pluginId": null, "scriptPath": null,
                "command": "/bin/bash -lc 'cargo test && echo done'", "cwd": "/workspace/web/api", "processId": process,
                "source": "agent", "status": status, "commandActions": [ { "type": "unknown", "command": "cargo test && echo done" } ],
                "aggregatedOutput": output, "exitCode": exit, "durationMs": null })
    }

    #[test]
    fn what_a_person_said_is_never_reported_and_what_the_agent_says_arrives_in_pieces() {
        let mut rig = Rig::new();
        let began = rig.begin();
        let SessionEvent::TurnStarted(started) = &began[0] else {
            panic!("the turn begins");
        };
        assert_eq!(
            (started.turn_id, started.native_turn_ref.as_str()),
            (id(9), TURN)
        );
        let user = json!({ "type": "userMessage", "id": "u1", "clientId": null, "content": [ { "type": "text", "text": "hello", "text_elements": [] } ] });
        assert!(rig.item_started(user.clone()).is_empty() && rig.item_completed(user).is_empty());

        let started = rig.item_started(message("m1", ""));
        let SessionEvent::ItemStarted(item) = &started[0] else {
            panic!("an item");
        };
        assert_eq!(
            (item.native_ref.as_str(), item.stream.as_str(), item.turn_id),
            ("m1", "main", id(9))
        );
        let delta = |text: &str| {
            rig.feed(
                "item/agentMessage/delta",
                json!({ "threadId": THREAD, "turnId": TURN, "itemId": "m1", "delta": text }),
            )
        };
        let _ = delta;
        let first = rig.feed(
            "item/agentMessage/delta",
            json!({ "threadId": THREAD, "turnId": TURN, "itemId": "m1", "delta": "añb" }),
        );
        let second = rig.feed(
            "item/agentMessage/delta",
            json!({ "threadId": THREAD, "turnId": TURN, "itemId": "m1", "delta": "cd" }),
        );
        let (SessionEvent::ItemDelta(one), SessionEvent::ItemDelta(two)) = (&first[0], &second[0])
        else {
            panic!("deltas");
        };
        assert_eq!(
            (one.offset, one.len),
            (0, 3),
            "the offsets count code points"
        );
        assert_eq!((two.offset, two.len), (3, 2));
        let done = rig.item_completed(message("m1", "añbcd"));
        let SessionEvent::ItemCompleted(item) = &done[0] else {
            panic!("completed");
        };
        assert_eq!(item.status, ItemStatus::Completed);
        assert_eq!(
            item.payload,
            json!({ "text": "añbcd", "text_len": 5, "phase": null })
        );
    }

    #[test]
    fn a_command_is_reported_as_the_agent_wrote_it_and_as_the_harness_made_it() {
        let mut rig = Rig::new();
        rig.begin();
        let started = rig.item_started(command(
            "c1",
            "inProgress",
            Json::Null,
            Json::Null,
            Json::Null,
        ));
        let SessionEvent::ItemStarted(item) = &started[0] else {
            panic!("an item");
        };
        let ItemContent::ToolCall(call) = &item.content else {
            panic!("a tool call");
        };
        assert_eq!(call.title, "cargo test && echo done");
        let ToolPayload::Command {
            command: shown,
            cwd,
            exit_code,
            background,
            process_id,
            actions,
            ..
        } = &call.tool
        else {
            panic!("a command");
        };
        assert_eq!(shown, "cargo test && echo done");
        assert_eq!(
            (cwd.as_str(), *exit_code, *background, process_id.as_deref()),
            ("/workspace/web/api", None, false, None)
        );
        assert_eq!(actions, &[CommandAction::Other]);
        assert_eq!(call.raw.name, "commandExecution");
        let raw: Json = serde_json::from_str(&call.raw.input.inline).unwrap();
        assert_eq!(
            raw["command"], "/bin/bash -lc 'cargo test && echo done'",
            "the harness's own command line, whole"
        );
        assert!(call.raw.output.is_none());
        assert_eq!(call.started_at.to_string(), "2026-10-11T11:00:00.000Z");

        let output = rig.feed(
            "item/commandExecution/outputDelta",
            json!({ "threadId": THREAD, "turnId": TURN, "itemId": "c1", "delta": "ok\n" }),
        );
        let SessionEvent::ItemDelta(delta) = &output[0] else {
            panic!("output");
        };
        assert_eq!(
            (delta.field, delta.offset, delta.len),
            (DeltaField::Output, 0, 3)
        );
        let done = rig.item_completed(command(
            "c1",
            "completed",
            json!("4242"),
            json!("ok\nall green\n"),
            json!(0),
        ));
        let SessionEvent::ItemCompleted(item) = &done[0] else {
            panic!("completed");
        };
        assert_eq!(item.status, ItemStatus::Completed);
        let call: ToolCallPayload = serde_json::from_value(item.payload.clone()).unwrap();
        let ToolPayload::Command {
            exit_code,
            output,
            process_id,
            ..
        } = &call.tool
        else {
            panic!("a command");
        };
        assert_eq!(
            (*exit_code, output.inline.as_str(), process_id.as_deref()),
            (Some(0), "ok\nall green\n", Some("4242"))
        );
        assert_eq!(
            call.duration_ms,
            Some(1500),
            "from the moments the harness gives"
        );
        assert_eq!(call.raw.output.as_ref().unwrap().inline, "ok\nall green\n");
        assert!(!call.raw.is_error && item.output_blob.is_none());
    }

    #[test]
    fn a_command_that_fails_or_is_refused_says_so_in_both_forms() {
        let mut rig = Rig::new();
        rig.begin();
        rig.item_started(command(
            "c1",
            "inProgress",
            json!("1"),
            Json::Null,
            Json::Null,
        ));
        let failed = rig.item_completed(command(
            "c1",
            "failed",
            json!("1"),
            json!("boom\n"),
            json!(101),
        ));
        let SessionEvent::ItemCompleted(item) = &failed[0] else {
            panic!("completed");
        };
        assert_eq!(item.status, ItemStatus::Failed);
        let call: ToolCallPayload = serde_json::from_value(item.payload.clone()).unwrap();
        assert!(
            call.raw.is_error
                && matches!(
                    call.tool,
                    ToolPayload::Command {
                        exit_code: Some(101),
                        ..
                    }
                )
        );
        rig.item_started(command(
            "c2",
            "inProgress",
            Json::Null,
            Json::Null,
            Json::Null,
        ));
        let refused = rig.item_completed(command(
            "c2",
            "declined",
            Json::Null,
            Json::Null,
            Json::Null,
        ));
        let SessionEvent::ItemCompleted(item) = &refused[0] else {
            panic!("completed");
        };
        assert_eq!(item.status, ItemStatus::Cancelled);
        let call: ToolCallPayload = serde_json::from_value(item.payload.clone()).unwrap();
        assert!(
            call.raw.output.is_none() && call.raw.is_error,
            "a call that was refused has no output"
        );
    }

    #[test]
    fn streamed_command_output_is_retained_whole_when_completion_omits_aggregated_output() {
        let mut rig = Rig::new();
        rig.begin();
        rig.item_started(command(
            "c1",
            "inProgress",
            json!("1"),
            Json::Null,
            Json::Null,
        ));
        let whole = format!("{}END", "ordinary output\n".repeat(5_000));
        for part in whole.as_bytes().chunks(4_096) {
            rig.feed("item/commandExecution/outputDelta",json!({"threadId":THREAD,"turnId":TURN,"itemId":"c1","delta":std::str::from_utf8(part).unwrap()}));
        }
        let done = rig.item_completed(command("c1", "completed", json!("1"), Json::Null, json!(0)));
        let SessionEvent::ItemCompleted(item) = &done[0] else {
            panic!("completed")
        };
        let blob = item
            .output_blob
            .as_ref()
            .expect("every captured byte survives beyond the inline tail");
        assert_eq!(
            std::fs::read(rig.outputs.directory().join(blob.hash.to_string())).unwrap(),
            whole.as_bytes()
        );
    }

    #[test]
    fn shorter_completion_output_does_not_erase_bytes_already_captured_from_native_deltas() {
        let whole = format!("{}END", "ordinary output\n".repeat(5_000));
        for summary in ["", "END"] {
            let mut rig = Rig::new();
            rig.begin();
            rig.item_started(command(
                "c1",
                "inProgress",
                json!("1"),
                Json::Null,
                Json::Null,
            ));
            for part in whole.as_bytes().chunks(4_096) {
                rig.feed("item/commandExecution/outputDelta",json!({"threadId":THREAD,"turnId":TURN,"itemId":"c1","delta":std::str::from_utf8(part).unwrap()}));
            }
            let done = rig.item_completed(command(
                "c1",
                "completed",
                json!("1"),
                json!(summary),
                json!(0),
            ));
            let SessionEvent::ItemCompleted(item) = &done[0] else {
                panic!("completed")
            };
            let call: ToolCallPayload = serde_json::from_value(item.payload.clone()).unwrap();
            let ToolPayload::Command { output, .. } = call.tool else {
                panic!("command")
            };
            assert_eq!(output.total_len, i64::try_from(whole.len()).unwrap());
            let blob = item
                .output_blob
                .as_ref()
                .expect("captured output survives a short final summary");
            assert_eq!(
                std::fs::read(rig.outputs.directory().join(blob.hash.to_string())).unwrap(),
                whole.as_bytes()
            );
        }
    }

    #[test]
    fn retained_output_keeps_its_original_count_and_honors_an_allowance_above_the_shipped_default()
    {
        let default = orch_agent_contract::output::DEFAULT_CAPTURE_BYTES;
        let whole = "x".repeat(usize::try_from(default).unwrap() + 8_192);
        for allowance in [default, default + 16_384] {
            let mut rig = Rig::new();
            rig.mapper.config.output_capture_bytes = allowance;
            rig.begin();
            let done = rig.item_completed(command(
                "c1",
                "completed",
                json!("1"),
                json!(whole),
                json!(0),
            ));
            let item = done
                .iter()
                .find_map(|event| match event {
                    SessionEvent::ItemCompleted(item) => Some(item),
                    _ => None,
                })
                .expect("completed");
            let call: ToolCallPayload = serde_json::from_value(item.payload.clone()).unwrap();
            let ToolPayload::Command { output, .. } = call.tool else {
                panic!("command")
            };
            let expected = orch_agent_contract::output::tail(&whole, allowance);
            assert_eq!(output.total_len, i64::try_from(whole.len()).unwrap());
            let blob = item.output_blob.as_ref().unwrap();
            assert_eq!(blob.size, i64::try_from(expected.len()).unwrap());
            assert_eq!(
                output.retained.unwrap().offset,
                output.total_len - blob.size
            );
            assert_eq!(
                std::fs::read(rig.outputs.directory().join(blob.hash.to_string())).unwrap(),
                expected.as_bytes()
            );
        }
    }

    #[test]
    fn a_long_output_keeps_its_end_inline_and_the_whole_in_a_file_named_by_its_hash() {
        let mut rig = Rig::new();
        rig.begin();
        rig.item_started(command(
            "c1",
            "inProgress",
            json!("1"),
            Json::Null,
            Json::Null,
        ));
        let whole = format!("{}END", "line of output\n".repeat(5_000));
        let done = rig.item_completed(command(
            "c1",
            "completed",
            json!("1"),
            json!(whole.clone()),
            json!(0),
        ));
        let SessionEvent::ItemCompleted(item) = &done[0] else {
            panic!("completed");
        };
        let call: ToolCallPayload = serde_json::from_value(item.payload.clone()).unwrap();
        let ToolPayload::Command { output, .. } = &call.tool else {
            panic!("a command");
        };
        assert!(output.truncated && output.inline.ends_with("END"));
        assert!(i64::try_from(output.inline.len()).unwrap() <= OUTPUT_INLINE_MAX_BYTES);
        assert_eq!(output.total_len, i64::try_from(whole.len()).unwrap());
        let blob = item.output_blob.clone().expect("the whole is kept");
        assert_eq!(output.blob, Some(blob.hash));
        assert_eq!(blob.size, i64::try_from(whole.len()).unwrap());
        let kept =
            std::fs::read_to_string(rig.outputs.directory().join(blob.hash.to_string())).unwrap();
        assert_eq!(kept, whole);
        assert_eq!(Hash::of(kept.as_bytes()), blob.hash);
    }

    #[test]
    fn the_shell_around_a_command_is_taken_off_only_where_it_is_one() {
        assert_eq!(
            display_command("/bin/bash -lc 'echo hi && pwd'"),
            "echo hi && pwd"
        );
        assert_eq!(display_command("bash -c \"ls -la\""), "ls -la");
        assert_eq!(
            display_command("sh -c 'echo \"quoted\"'"),
            "echo \"quoted\""
        );
        assert_eq!(display_command("/usr/bin/zsh -l -c 'make'"), "make");
        assert_eq!(display_command("git status"), "git status");
        assert_eq!(
            display_command("python3 -c 'print(1)'"),
            "python3 -c 'print(1)'"
        );
        assert_eq!(display_command("bash script.sh arg"), "bash script.sh arg");
        assert_eq!(display_command("bash -lc 'unclosed"), "bash -lc 'unclosed");
        assert_eq!(
            shell_words(r#"a 'b c' "d\"e" f\ g"#),
            Some(vec!["a".into(), "b c".into(), "d\"e".into(), "f g".into()])
        );
        assert_eq!(first_line("\n  first line  \nsecond"), "first line");
        assert_eq!(
            first_line(&"x".repeat(500)).chars().count(),
            TITLE_MAX_CHARS
        );
    }

    #[test]
    fn a_change_of_files_is_a_difference_for_each_file_in_the_form_the_neutral_model_has() {
        let directory = "/workspace/web";
        let added = file_change(
            &json!({ "path": "/workspace/web/new.txt", "kind": { "type": "add" }, "diff": "hello\nworld\n" }),
            directory,
        );
        assert_eq!(
            (
                added.path.as_str(),
                added.change,
                added.added,
                added.removed
            ),
            ("new.txt", FileChangeKind::Add, 2, 0)
        );
        assert_eq!(
            added.diff.as_deref(),
            Some("@@ -0,0 +1,2 @@\n+hello\n+world\n")
        );
        let deleted = file_change(
            &json!({ "path": "/workspace/web/old.txt", "kind": { "type": "delete" }, "diff": "gone\n" }),
            directory,
        );
        assert_eq!(
            (deleted.change, deleted.added, deleted.removed),
            (FileChangeKind::Delete, 0, 1)
        );
        assert_eq!(deleted.diff.as_deref(), Some("@@ -1 +0,0 @@\n-gone\n"));
        let changed = file_change(
            &json!({ "path": "/workspace/web/src/a.rs", "kind": { "type": "update", "move_path": null }, "diff": "@@ -1,3 +1,3 @@\n one\n-two\n+TWO\n three\n" }),
            directory,
        );
        assert_eq!(
            (
                changed.path.as_str(),
                changed.change,
                changed.added,
                changed.removed
            ),
            ("src/a.rs", FileChangeKind::Modify, 1, 1)
        );
        let moved = file_change(
            &json!({ "path": "/workspace/web/c.txt", "kind": { "type": "update", "move_path": "/workspace/web/d.txt" }, "diff": "@@ -1 +1 @@\n-a\n+b\n" }),
            directory,
        );
        assert_eq!(
            (moved.change, moved.path.as_str(), moved.old_path.as_deref()),
            (FileChangeKind::Rename, "d.txt", Some("c.txt"))
        );
        let outside = file_change(
            &json!({ "path": "/etc/hosts", "kind": { "type": "update", "move_path": null }, "diff": "@@ -1 +1 @@\n-a\n+b\n" }),
            directory,
        );
        assert_eq!(
            outside.path, "/etc/hosts",
            "a path outside the thread's directory stays absolute"
        );
        let binary = file_change(
            &json!({ "path": "/workspace/web/p.png", "kind": { "type": "add" }, "diff": "\u{0}PNG" }),
            directory,
        );
        assert!(binary.binary && binary.diff.is_none());
        let huge = file_change(
            &json!({ "path": "/workspace/web/big.txt", "kind": { "type": "add" }, "diff": "a line\n".repeat(60_000) }),
            directory,
        );
        assert!(
            huge.truncated
                && i64::try_from(huge.diff.as_ref().unwrap().len()).unwrap()
                    <= FILE_CHANGE_DIFF_MAX_BYTES
        );
        assert_eq!(huge.added, 60_000, "counted before the difference was cut");
    }

    #[test]
    fn a_change_of_files_grows_while_it_is_written() {
        let mut rig = Rig::new();
        rig.begin();
        let item =
            json!({ "type": "fileChange", "id": "f1", "status": "inProgress", "changes": [] });
        let started = rig.item_started(item.clone());
        assert!(
            matches!(&started[0], SessionEvent::ItemStarted(i) if matches!(&i.content,
            ItemContent::ToolCall(call) if matches!(&call.tool, ToolPayload::FileChange { changes } if changes.is_empty())))
        );
        let updated = rig.feed(
            "item/fileChange/patchUpdated",
            json!({ "threadId": THREAD, "turnId": TURN, "itemId": "f1",
                    "changes": [ { "path": "/workspace/web/a.txt", "kind": { "type": "add" }, "diff": "x\n" } ] }),
        );
        let SessionEvent::ItemUpdated(update) = &updated[0] else {
            panic!("an update");
        };
        assert_eq!(update.payload["tool"]["kind"], "file_change");
        assert_eq!(update.payload["tool"]["changes"][0]["path"], "a.txt");
        let mut finished = item;
        finished["status"] = json!("completed");
        finished["changes"] =
            json!([ { "path": "/workspace/web/a.txt", "kind": { "type": "add" }, "diff": "x\n" } ]);
        let done = rig.item_completed(finished);
        let SessionEvent::ItemCompleted(item) = &done[0] else {
            panic!("completed");
        };
        assert_eq!(item.payload["title"], "Edit a.txt");
        assert_eq!(item.payload["raw"]["name"], "fileChange");
    }

    #[test]
    fn reasoning_starts_with_its_first_readable_piece_and_keeps_its_summary() {
        let mut rig = Rig::new();
        rig.begin();
        assert!(
            rig.item_started(
                json!({ "type": "reasoning", "id": "r1", "summary": [], "content": [] })
            )
            .is_empty()
        );
        let delta = |rig: &mut Rig, part: i64, text: &str| {
            rig.feed("item/reasoning/summaryTextDelta", json!({ "threadId": THREAD, "turnId": TURN, "itemId": "r1", "delta": text, "summaryIndex": part }))
        };
        rig.feed(
            "item/reasoning/summaryPartAdded",
            json!({ "threadId": THREAD, "turnId": TURN, "itemId": "r1", "summaryIndex": 0 }),
        );
        let a = delta(&mut rig, 0, "First thought.");
        let boundary = rig.feed(
            "item/reasoning/summaryPartAdded",
            json!({ "threadId": THREAD, "turnId": TURN, "itemId": "r1", "summaryIndex": 1 }),
        );
        let b = delta(&mut rig, 1, "Second.");
        let (SessionEvent::ItemDelta(a), SessionEvent::ItemDelta(gap), SessionEvent::ItemDelta(b)) =
            (&a[1], &boundary[0], &b[0])
        else {
            panic!("deltas");
        };
        assert_eq!((a.field, a.offset), (DeltaField::Summary, 0));
        assert_eq!(
            (gap.data.as_str(), gap.offset),
            ("\n\n", 14),
            "a new part is set apart by a blank line"
        );
        assert_eq!(b.offset, 16);
        let done = rig.item_completed(json!({ "type": "reasoning", "id": "r1", "summary": ["First thought.", "Second."], "content": [] }));
        let SessionEvent::ItemCompleted(item) = &done[0] else {
            panic!("completed");
        };
        assert_eq!(
            item.payload,
            json!({ "summary": "First thought.\n\nSecond.", "text_len": 23, "hidden": false })
        );
    }

    #[test]
    fn thinking_that_ends_empty_never_becomes_a_line_even_when_the_turn_is_interrupted() {
        let mut rig = Rig::new();
        rig.begin();
        let empty = json!({ "type": "reasoning", "id": "r2", "summary": [], "content": [] });
        assert!(rig.item_started(empty.clone()).is_empty());
        assert!(rig.item_completed(empty.clone()).is_empty());
        assert!(rig.item_completed(empty.clone()).is_empty());
        assert!(rig.item_started(empty).is_empty());
        let interrupted = rig.end("interrupted", Json::Null);
        assert_eq!(kinds(&interrupted), ["turn.completed"]);
    }

    #[test]
    fn native_hook_and_review_reports_keep_the_known_child_lane_and_its_original_turn() {
        let mut rig = Rig::new();
        rig.begin();
        rig.feed(
            "thread/started",
            json!({"thread":{"id":"thr_helper","parentThreadId":THREAD}}),
        );
        rig.feed(
            "turn/started",
            json!({"threadId":"thr_helper","turn":{"id":"child-turn"}}),
        );
        let hook=rig.feed("hook/completed",json!({"threadId":"thr_helper","turnId":"child-turn","run":{"id":"child-hook","eventName":"preToolUse","status":"completed"}}));
        assert!(hook.iter().any(|event|matches!(event,SessionEvent::ItemStarted(item) if item.stream=="sub:thr_helper" && item.turn_id==id(9))));
        let review=rig.feed("item/autoApprovalReview/completed",json!({"threadId":"thr_helper","turnId":"child-turn","reviewId":"review-shared-name","review":{"status":"approved"},"action":{"type":"applyPatch","cwd":"/workspace","files":[]}}));
        assert!(review.iter().any(|event|matches!(event,SessionEvent::ItemStarted(item) if item.stream=="sub:thr_helper" && item.turn_id==id(9) && item.native_ref=="approval-review:thr_helper:review-shared-name")));
        let parent=rig.feed("item/autoApprovalReview/completed",json!({"threadId":THREAD,"turnId":TURN,"reviewId":"review-shared-name","review":{"status":"denied"}}));
        assert!(parent.iter().any(|event|matches!(event,SessionEvent::ItemStarted(item) if item.stream==MAIN_STREAM && item.native_ref=="approval-review:review-shared-name")));
        assert!(rig.feed("item/plan/delta",json!({"threadId":"thr_helper","turnId":"child-turn","itemId":"child-plan","delta":"Not the parent's plan"})).is_empty());
        assert!(rig.feed("item/autoApprovalReview/started",json!({"threadId":"thr_helper","turnId":"old-child-turn","reviewId":"stale-review","review":{"status":"inProgress"}})).is_empty());
        let compact = rig.feed("item/completed",json!({"threadId":"thr_helper","turnId":"child-turn","item":{"id":"child-compact","type":"contextCompaction"}}));
        assert!(compact.iter().any(|event|matches!(event,SessionEvent::ItemStarted(item) if item.stream=="sub:thr_helper" && item.turn_id==id(9))));
        assert!(!compact.iter().any(|event| matches!(
            event,
            SessionEvent::TurnPhase(_) | SessionEvent::UsageUpdated(_)
        )));
    }

    #[test]
    fn hook_prompts_join_native_run_names_without_copying_instructions_or_output() {
        let mut rig = Rig::new();
        rig.begin();
        let frame = |id: &str, status: &str| json!({"threadId":THREAD,"turnId":TURN,"run":{"id":id,"eventName":"preToolUse","status":status,"sourcePath":"never-copy-this-path","entries":[{"text":"never-copy-this-output"}],"durationMs":if status=="running" {Json::Null} else {json!(20)}}});
        let begin = rig.feed("hook/started", frame("hook-1", "running"));
        let reference = begin
            .iter()
            .find_map(|event| match event {
                SessionEvent::ItemCompleted(item) => Some(item.native_ref.clone()),
                _ => None,
            })
            .unwrap();
        assert!(begin.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.payload["data"]["subject"]=="preToolUse" && item.payload["data"]["value"]["status"]=="running")));
        assert!(begin.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.payload["code"]=="harness_diverged" && item.payload["details"]["change"]=="hook" && item.payload["details"]["next_turn"]==false)));
        let prompt = json!({"type":"hookPrompt","id":"hook-prompt","fragments":[{"hookRunId":"hook-1","text":"never-copy-this-instruction"}]});
        let delivered = rig.item_completed(prompt.clone());
        assert!(delivered.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.native_ref==reference && item.payload["data"]["value"]["status"]=="completed")));
        let done = rig.feed("hook/completed", frame("hook-1", "completed"));
        assert!(done.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.native_ref==reference && item.payload["data"]["value"]["duration_ms"]==20)));
        assert!(rig.item_completed(prompt).is_empty());
        assert!(
            rig.feed("hook/completed", frame("hook-1", "completed"))
                .is_empty()
        );
        assert!(
            !serde_json::to_string(&[begin, delivered, done])
                .unwrap()
                .contains("never-copy")
        );
        let mut resumed = Rig::new();
        resumed.begin();
        let replay = resumed.feed("hook/completed", frame("hook-1", "completed"));
        assert!(replay.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.native_ref==reference)),"the exact native run retains its ref across mapper epochs");
        let second = rig.feed("hook/completed", frame("hook-2", "failed"));
        assert!(second.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.native_ref!=reference && item.payload["data"]["value"]["status"]=="failed")));
        assert!(rig.item_completed(json!({"type":"hookPrompt","id":"late-prompt","fragments":[{"hookRunId":"hook-2","text":"never-copy-late-instruction"}]})).is_empty(), "a late prompt cannot revive a failed run");
        let mut foreign = frame("foreign", "completed");
        foreign["threadId"] = json!("unowned");
        assert!(rig.feed("hook/completed", foreign).is_empty());
    }

    #[test]
    fn idle_hook_reports_keep_their_origin_when_later_prompt_fragments_arrive() {
        let mut rig = Rig::new();
        let idle=rig.feed("hook/completed",json!({"threadId":THREAD,"turnId":null,"run":{"id":"session-hook","eventName":"sessionStart","status":"completed"}}));
        assert!(idle.iter().all(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.payload["data"]["turn_id"].is_null())));
        assert!(!idle.is_empty());
        rig.begin();
        assert!(rig.item_completed(json!({"type":"hookPrompt","id":"prompt","fragments":[{"hookRunId":"session-hook","text":"private"}]})).is_empty());
        let unnamed=rig.item_completed(json!({"type":"hookPrompt","id":"prompt-2","fragments":[{"hookRunId":"unannounced","text":"private"}]}));
        assert!(unnamed.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.payload["data"]["subject"].is_null() && item.payload["data"]["turn_id"]==json!(id(9)))));
    }

    #[test]
    fn streamed_plan_text_and_its_final_replacement_share_the_existing_turn_plan() {
        let mut rig = Rig::new();
        rig.begin();
        let delta =
            |body: &str| json!({"threadId":THREAD,"turnId":TURN,"itemId":"proposal","delta":body});
        let first = rig.feed("item/plan/delta", delta("Draft "));
        assert_eq!(kinds(&first), ["item.started"]);
        let SessionEvent::ItemStarted(first) = &first[0] else {
            panic!("plan begins");
        };
        assert_eq!(first.native_ref, "plan-turn_1");
        assert!(
            matches!(&first.content, ItemContent::Plan(plan) if plan.explanation.as_deref()==Some("Draft "))
        );
        let next = rig.feed("item/plan/delta", delta("approach"));
        assert!(
            matches!(&next[0], SessionEvent::ItemUpdated(item) if item.native_ref==first.native_ref && item.payload["explanation"]=="Draft approach")
        );
        rig.feed(
            "turn/plan/updated",
            json!({"threadId":THREAD,"turnId":TURN,"plan":[{"step":"Read","status":"completed"}]}),
        );
        let final_text = rig.item_completed(
            json!({"id":"proposal","type":"plan","text":"Final authoritative plan"}),
        );
        assert_eq!(kinds(&final_text), ["item.updated"]);
        assert!(
            matches!(&final_text[0], SessionEvent::ItemUpdated(item) if item.native_ref==first.native_ref && item.payload["explanation"]=="Final authoritative plan" && item.payload.get("steps").is_none())
        );
        assert!(
            rig.feed(
                "item/plan/delta",
                json!({"threadId":THREAD,"turnId":"old-turn","itemId":"proposal","delta":"Stale"})
            )
            .is_empty()
        );
        assert!(
            rig.feed(
                "item/plan/delta",
                json!({"threadId":"foreign","turnId":TURN,"itemId":"proposal","delta":"Foreign"})
            )
            .is_empty()
        );
        assert_eq!(
            kinds(&rig.end("completed", Json::Null)),
            ["item.completed", "turn.completed"]
        );
    }

    #[test]
    fn a_review_start_and_verdict_update_one_factual_card_with_native_timing() {
        let mut rig = Rig::new();
        rig.begin();
        let frame = |status: &str| json!({"threadId":THREAD,"turnId":TURN,"reviewId":"review-live", "startedAtMs":1_791_716_400_000_i64,"completedAtMs":1_791_716_401_500_i64,"review":{"status":status,"rationale":"Only the workspace is affected"},"action":{"type":"command","command":"build"}});
        let start = rig.feed("item/autoApprovalReview/started", frame("inProgress"));
        assert_eq!(kinds(&start), ["item.started"]);
        let SessionEvent::ItemStarted(item) = &start[0] else {
            panic!("review opens");
        };
        assert_eq!(item.native_ref, "approval-review:review-live");
        assert!(
            matches!(&item.content, ItemContent::ToolCall(call) if matches!(&call.tool, ToolPayload::Other { result:Some(result), .. } if result["outcome"]=="inProgress") && call.started_at.unix_millis()==1_791_716_400_000_i64)
        );
        assert!(
            rig.feed("item/autoApprovalReview/started", frame("inProgress"))
                .is_empty()
        );
        let verdict = rig.feed("item/autoApprovalReview/completed", frame("approved"));
        assert_eq!(kinds(&verdict), ["item.completed"]);
        assert!(
            matches!(&verdict[0], SessionEvent::ItemCompleted(item) if item.native_ref=="approval-review:review-live" && item.payload["duration_ms"]==1500 && item.payload.pointer("/tool/result/outcome")==Some(&json!("approved")))
        );
        assert!(
            rig.feed("item/autoApprovalReview/completed", frame("approved"))
                .is_empty()
        );
        let mut stale = frame("inProgress");
        stale["reviewId"] = json!("stale");
        stale["turnId"] = json!("old-turn");
        assert!(
            rig.feed("item/autoApprovalReview/started", stale)
                .is_empty()
        );
        let mut foreign = frame("inProgress");
        foreign["threadId"] = json!("foreign");
        assert!(
            rig.feed("item/autoApprovalReview/started", foreign)
                .is_empty()
        );
        let mut unseen = frame("denied");
        unseen["reviewId"] = json!("unseen");
        let late = rig.feed("item/autoApprovalReview/completed", unseen);
        assert_eq!(kinds(&late), ["item.started", "item.completed"]);
        assert!(
            !late
                .iter()
                .any(|event| matches!(event, SessionEvent::ApprovalRequested(_)))
        );
    }

    #[test]
    fn the_plan_of_a_turn_is_one_item_that_is_updated_in_place_and_ends_with_the_turn() {
        let mut rig = Rig::new();
        rig.begin();
        let update = |rig: &mut Rig, steps: Json| {
            rig.feed(
                "turn/plan/updated",
                json!({ "threadId": THREAD, "turnId": TURN, "explanation": "why", "plan": steps }),
            )
        };
        let first = update(
            &mut rig,
            json!([ { "step": "read", "status": "inProgress" }, { "step": "fix", "status": "pending" } ]),
        );
        let SessionEvent::ItemStarted(item) = &first[0] else {
            panic!("the plan begins");
        };
        assert_eq!(item.native_ref, "plan-turn_1");
        let ItemContent::Plan(plan) = &item.content else {
            panic!("a plan");
        };
        assert_eq!(
            (
                plan.explanation.as_deref(),
                plan.steps.len(),
                plan.steps[0].status
            ),
            (Some("why"), 2, PlanStepStatus::InProgress)
        );
        let second = update(
            &mut rig,
            json!([ { "step": "read", "status": "completed" }, { "step": "fix", "status": "inProgress" } ]),
        );
        let SessionEvent::ItemUpdated(changed) = &second[0] else {
            panic!("the plan is updated");
        };
        assert_eq!(changed.payload["steps"][0]["status"], "completed");
        let end = rig.end("completed", Json::Null);
        assert_eq!(kinds(&end), ["item.completed", "turn.completed"]);
    }

    #[test]
    fn a_native_close_is_visible_without_claiming_commands_ended_and_a_resume_has_a_new_epoch() {
        let mut rig = Rig::new();
        rig.begin();
        let out = rig.feed("thread/closed", json!({"threadId":THREAD}));
        assert!(out.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.payload["data"]["change"]=="session_lifecycle" && item.payload["data"]["value"]=="closed")));
        assert!(
            out.iter()
                .any(|event| matches!(event, SessionEvent::SessionLost(_)))
        );
        assert!(
            !out.iter()
                .any(|event| matches!(event, SessionEvent::TurnCommandCleanup(_)))
        );
        let old: Vec<_> = out
            .iter()
            .filter_map(|event| match event {
                SessionEvent::ItemCompleted(item) => Some(item.native_ref.clone()),
                _ => None,
            })
            .collect();
        let mut next = Mapper::new(rig.mapper.config.clone());
        let resumed = next.resumed_after_close(rig.clock.time());
        assert!(resumed.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.payload["data"]["value"]=="resumed" && !old.contains(&item.native_ref))));
    }

    #[test]
    fn scoped_mcp_and_thread_status_reports_keep_names_words_and_native_state_without_controlling_the_turn()
     {
        let mut rig = Rig::new();
        rig.begin();
        let update = json!({"threadId":THREAD,"name":"Source catalog","status":"failed","error":"Credentials expired","failureReason":"reauthenticationRequired"});
        let events = rig.feed("mcpServer/startupStatus/updated", update.clone());
        assert!(events.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.payload["marker"]=="harness_changed" && item.payload["data"]["subject"]=="Source catalog" && item.payload["data"]["value"]["message"]=="Credentials expired" && item.payload["data"]["next_turn"]==false)));
        assert!(events.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.payload["code"]=="mcp_server_failed" && item.payload["details"]["server"]=="Source catalog" && item.payload["details"]["message"]=="Credentials expired")));
        assert!(
            rig.feed("mcpServer/startupStatus/updated", update)
                .is_empty()
        );
        let status=rig.feed("thread/status/changed",json!({"threadId":THREAD,"status":{"type":"active","activeFlags":["waitingOnApproval"]}}));
        assert!(status.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.payload["data"]["change"]=="session_status" && item.payload["data"]["value"]["active_flags"]==json!(["waitingOnApproval"]))));
        rig.feed(
            "thread/status/changed",
            json!({"threadId":THREAD,"status":{"type":"idle"}}),
        );
        assert!(
            rig.mapper.turn_in_progress(),
            "native status is a reported fact, not an invented completion"
        );
        assert!(
            rig.feed(
                "thread/status/changed",
                json!({"threadId":"unrelated","status":{"type":"systemError"}})
            )
            .is_empty()
        );
    }

    #[test]
    fn native_server_reports_say_which_definition_the_local_program_uses() {
        let mut rig = Rig::new();
        rig.mapper = rig.mapper.with_mcp_definitions(
            ["docs".to_owned()].into_iter().collect(),
            &["extra".to_owned()],
        );
        rig.begin();
        let events = rig.feed(
            "mcpServer/startupStatus/updated",
            json!({"threadId":THREAD,"name":"docs","status":"ready"}),
        );
        assert!(events.iter().any(|event| matches!(event, SessionEvent::ItemCompleted(item) if item.payload["data"]["value"]["definition_source"]=="native")));
        let events = rig.feed(
            "mcpServer/startupStatus/updated",
            json!({"threadId":THREAD,"name":"extra","status":"ready"}),
        );
        assert!(events.iter().any(|event| matches!(event, SessionEvent::ItemCompleted(item) if item.payload["data"]["value"]["definition_source"]=="orch")));
    }

    #[test]
    fn a_connection_report_belongs_to_the_configuration_of_its_actual_opening() {
        let mut rig = Rig::new();
        let opening = orch_types::new_id();
        rig.mapper = rig.mapper.with_opening_command(Some(opening));
        rig.mapper = rig.mapper.with_mcp_definitions(
            ["docs".to_owned()].into_iter().collect(),
            &["orch".to_owned()],
        );
        let setup = rig.mapper.mcp_configuration(rig.clock.time());
        assert!(setup.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.payload["data"]["value"]["opening_command"]==json!(opening))));
        let epoch = setup
            .iter()
            .find_map(|event| match event {
                SessionEvent::ItemCompleted(item)
                    if item.payload["data"]["change"] == "mcp_configuration" =>
                {
                    Some(item.payload["data"]["value"]["epoch"].clone())
                }
                _ => None,
            })
            .expect("the actual opening names its MCP configuration");
        rig.begin();
        let events = rig.feed(
            "mcpServer/startupStatus/updated",
            json!({"threadId":THREAD,"name":"orch","status":"ready"}),
        );
        assert!(events.iter().any(|event| matches!(event,SessionEvent::ItemCompleted(item) if item.payload["data"]["value"]["epoch"]==epoch && item.payload["data"]["value"]["definition_source"]=="orch")));
    }

    #[test]
    fn native_settings_updates_keep_five_actual_values_scope_and_requested_expectations() {
        let mut rig = Rig::new();
        let asked = json!({"model":"chosen-model","effort":"high","approvalPolicy":"on-request","approvalsReviewer":"user","sandboxPolicy":{"type":"workspaceWrite","writableRoots":["/workspace"],"networkAccess":false},"collaborationMode":{"mode":"default","settings":{"model":"chosen-model","reasoning_effort":"high","developer_instructions":"never-copy-this-instruction"}},"config":{"private":"never-copy-this-config"}});
        rig.mapper = rig
            .mapper
            .with_expected_native_settings(native_settings_snapshot(&asked))
            .with_observed_native_settings(&asked);
        rig.begin();
        let actual = json!({"threadId":THREAD,"threadSettings":{"model":"reported-model","effort":"low","approvalPolicy":"never","approvalsReviewer":"user","sandboxPolicy":{"type":"readOnly","networkAccess":false},"collaborationMode":{"mode":"plan","settings":{"model":"reported-model","reasoning_effort":"low","developer_instructions":"never-copy-this-instruction"}}}});
        let out = rig.feed("thread/settings/updated", actual.clone());
        let changes: Vec<_> = out
            .iter()
            .filter_map(|event| match event {
                SessionEvent::ItemCompleted(item)
                    if item.payload["marker"] == "harness_changed" =>
                {
                    Some(&item.payload["data"])
                }
                _ => None,
            })
            .collect();
        assert_eq!(changes.len(), 5);
        for data in changes {
            assert_eq!(data["program"], "Codex");
            assert_eq!(data["next_turn"], true);
            assert_eq!(data["diverged"], true);
            assert_eq!(data["turn_id"], json!(id(9)));
            assert_eq!(data["expected"]["state"], "told");
        }
        assert_eq!(out.iter().filter(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.payload["code"]=="harness_diverged")).count(),5);
        let words = serde_json::to_string(&out).unwrap();
        assert!(!words.contains("never-copy-this-instruction"));
        assert!(!words.contains("never-copy-this-config"));
        assert!(
            rig.mapper.turn.as_ref().unwrap().ran_on.is_none(),
            "future settings are not evidence of the active model"
        );
        assert!(
            rig.feed("thread/settings/updated", actual).is_empty(),
            "a repeated snapshot does not duplicate markers or warnings"
        );
        assert!(
            rig.feed(
                "thread/settings/updated",
                json!({"threadId":"unrelated","threadSettings":{"model":"foreign"}})
            )
            .is_empty()
        );
    }

    #[test]
    fn idle_settings_are_history_facts_without_a_fabricated_owned_turn() {
        let mut rig = Rig::new();
        rig.mapper = rig
            .mapper
            .with_expected_native_settings(native_settings_snapshot(&json!({"model":"chosen"})))
            .with_observed_native_settings(&json!({"model":"chosen"}));
        let out = rig.feed(
            "thread/settings/updated",
            json!({"threadId":THREAD,"threadSettings":{"model":"reported"}}),
        );
        assert!(
            out.iter()
                .all(|event| matches!(event, SessionEvent::ItemCompleted(_)))
        );
        assert!(out.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.payload["marker"]=="harness_changed" && item.payload["data"]["turn_id"].is_null())));
        assert!(rig.mapper.current_turn_id().is_none());
    }

    #[test]
    fn a_future_native_model_invalidates_only_old_opening_evidence_for_later_turns() {
        let mut rig = Rig::new();
        rig.mapper = rig.mapper.with_opened_model("chosen", Some("opened"));
        rig.begin();
        assert_eq!(
            rig.mapper.turn.as_ref().unwrap().ran_on.as_deref(),
            Some("opened")
        );
        rig.feed(
            "thread/settings/updated",
            json!({"threadId":THREAD,"threadSettings":{"model":"future"}}),
        );
        assert_eq!(
            rig.mapper.turn.as_ref().unwrap().ran_on.as_deref(),
            Some("opened")
        );
        rig.end("completed", Json::Null);
        rig.begin();
        assert!(rig.mapper.turn.as_ref().unwrap().ran_on.is_none());
    }

    #[test]
    fn returning_to_a_previously_routed_model_retains_each_actual_transition() {
        let mut rig = Rig::new();
        rig.begin();
        let first = rig.feed(
            "model/rerouted",
            json!({"threadId":THREAD,"turnId":TURN,"fromModel":"first","toModel":"second"}),
        );
        let repeated=rig.feed("model/rerouted",json!({"threadId":THREAD,"turnId":TURN,"fromModel":"first","toModel":"second","reason":"additionalReason"}));
        let middle = rig.feed(
            "model/rerouted",
            json!({"threadId":THREAD,"turnId":TURN,"fromModel":"second","toModel":"third"}),
        );
        let returned = rig.feed(
            "model/rerouted",
            json!({"threadId":THREAD,"turnId":TURN,"fromModel":"third","toModel":"second"}),
        );
        let reference = |events: &[SessionEvent]| {
            events
                .iter()
                .find_map(|event| match event {
                    SessionEvent::ItemCompleted(item) => Some(item.native_ref.clone()),
                    _ => None,
                })
                .unwrap()
        };
        assert_eq!(reference(&first), reference(&repeated));
        assert_ne!(reference(&first), reference(&middle));
        assert_ne!(reference(&first), reference(&returned));
        assert!(
            matches!(returned.last(),Some(SessionEvent::ItemCompleted(item)) if item.payload["details"]["from_model"]=="third" && item.payload["details"]["to_model"]=="second")
        );
    }

    #[test]
    fn an_opened_model_difference_uses_the_existing_owned_turn_marker_and_usage() {
        let mut rig = Rig::new();
        rig.mapper = rig
            .mapper
            .with_opened_model("gpt-6-sol", Some("gpt-6-sol-safe"));
        assert!(
            rig.feed(
                "turn/started",
                json!({"threadId":THREAD,"turn":{"id":"unasked"}})
            )
            .is_empty()
        );
        let started = rig.begin();
        assert_eq!(
            kinds(&started),
            ["turn.started", "item.started", "item.completed"]
        );
        assert!(
            matches!(&started[1],SessionEvent::ItemStarted(item) if matches!(&item.content,ItemContent::Error(error) if error.code==turn_error::MODEL_REROUTED && !error.retryable && error.message.contains("gpt-6-sol-safe instead of gpt-6-sol")))
        );
        assert!(
            matches!(&started[2],SessionEvent::ItemCompleted(item) if item.payload.pointer("/details/from_model")==Some(&json!("gpt-6-sol")) && item.payload.pointer("/details/to_model")==Some(&json!("gpt-6-sol-safe")) && item.payload.pointer("/details/turn_id")==Some(&json!(id(9))))
        );
        let used=rig.feed("thread/tokenUsage/updated",json!({"threadId":THREAD,"turnId":TURN,"tokenUsage":{
            "total":{"totalTokens":120,"inputTokens":100,"outputTokens":20},
            "last":{"totalTokens":120,"inputTokens":100,"outputTokens":20},"modelContextWindow":258400}}));
        let SessionEvent::UsageUpdated(update) = &used[0] else {
            panic!("native usage")
        };
        let report = update.report.as_ref().unwrap();
        assert_eq!(report.models.len(), 1);
        assert_eq!(report.models[0].model, "gpt-6-sol-safe");
        assert_eq!(report.models[0].tokens.total_tokens, 120);
        let ended = rig.end("completed", Json::Null);
        assert!(
            matches!(ended.last(),Some(SessionEvent::TurnCompleted(end)) if end.status==TurnOutcome::Completed)
        );
        let again = rig.begin();
        assert_eq!(
            kinds(&again),
            ["turn.started", "item.started", "item.completed"],
            "each owned turn retains the reported session model"
        );
    }

    #[test]
    fn an_explicit_reroute_can_replace_the_opening_model_observation() {
        let mut rig = Rig::new();
        rig.mapper = rig
            .mapper
            .with_opened_model("gpt-6-sol", Some("gpt-6-sol-safe"));
        rig.begin();
        rig.feed("model/rerouted",json!({"threadId":THREAD,"turnId":TURN,"fromModel":"gpt-6-sol-safe","toModel":"gpt-6-sol-other"}));
        let used=rig.feed("thread/tokenUsage/updated",json!({"threadId":THREAD,"turnId":TURN,"tokenUsage":{
            "total":{"totalTokens":120,"inputTokens":100,"outputTokens":20},
            "last":{"totalTokens":120,"inputTokens":100,"outputTokens":20},"modelContextWindow":258400}}));
        let SessionEvent::UsageUpdated(update) = &used[0] else {
            panic!("native usage")
        };
        assert_eq!(
            update.report.as_ref().unwrap().models[0].model,
            "gpt-6-sol-other"
        );
    }

    #[test]
    fn matching_or_unknown_opening_models_and_a_new_turn_choice_invent_no_reroute() {
        for reported in [None, Some(""), Some("  "), Some("gpt-6-sol")] {
            let mut rig = Rig::new();
            rig.mapper = rig.mapper.with_opened_model("gpt-6-sol", reported);
            assert_eq!(kinds(&rig.begin()), ["turn.started"]);
        }
        let mut rig = Rig::new();
        rig.mapper = rig
            .mapper
            .with_opened_model("gpt-6-sol", Some("gpt-6-sol-safe"));
        rig.mapper.expect_turn_model(id(9), "a-new-explicit-choice");
        let started = rig.feed(
            "turn/started",
            json!({"threadId":THREAD,"turn":{"id":TURN}}),
        );
        assert_eq!(kinds(&started), ["turn.started"]);
    }

    #[test]
    fn a_turn_the_harness_moved_to_another_model_says_so_and_reports_its_use_under_that_model() {
        let mut rig = Rig::new();
        rig.begin();
        let moved = rig.feed(
            "model/rerouted",
            json!({ "threadId": THREAD, "turnId": TURN, "fromModel": "gpt-6-sol",
                    "toModel": "gpt-6-sol-safe", "reason": "highRiskCyberActivity" }),
        );
        assert_eq!(kinds(&moved), ["item.started", "item.completed"]);
        let SessionEvent::ItemStarted(notice) = &moved[0] else {
            panic!("the notice");
        };
        assert!(
            matches!(&notice.content, ItemContent::Error(error)
                if error.code == turn_error::MODEL_REROUTED && !error.retryable
                    && error.message.contains("gpt-6-sol-safe instead of gpt-6-sol")),
            "{notice:?}"
        );
        assert!(
            matches!(&moved[1], SessionEvent::ItemCompleted(done) if done.status == ItemStatus::Completed),
            "a notice, not a failure"
        );
        // Another thread's or another turn's word moves nothing here.
        assert!(
            rig.feed(
                "model/rerouted",
                json!({ "threadId": "elsewhere", "turnId": TURN, "fromModel": "a", "toModel": "b", "reason": "highRiskCyberActivity" }),
            )
            .is_empty()
        );
        let used = rig.feed(
            "thread/tokenUsage/updated",
            json!({ "threadId": THREAD, "turnId": TURN, "tokenUsage": {
                "total": { "totalTokens": 120, "inputTokens": 100, "cachedInputTokens": 0, "cacheWriteInputTokens": 0, "outputTokens": 20, "reasoningOutputTokens": 0 },
                "last": { "totalTokens": 120, "inputTokens": 100, "cachedInputTokens": 0, "cacheWriteInputTokens": 0, "outputTokens": 20, "reasoningOutputTokens": 0 },
                "modelContextWindow": 258_400 } }),
        );
        let SessionEvent::UsageUpdated(update) = &used[0] else {
            panic!("use");
        };
        let report = update.report.as_ref().expect("a report");
        assert_eq!(report.models.len(), 1);
        assert_eq!(report.models[0].model, "gpt-6-sol-safe");
        assert_eq!(report.models[0].tokens.total_tokens, 120);
    }

    #[test]
    fn use_is_summed_over_the_requests_of_a_turn_and_a_repeated_one_is_no_use_of_it() {
        let mut rig = Rig::new();
        let usage = |turn: &str, total: i64, last: i64| {
            json!({ "threadId": THREAD, "turnId": turn, "tokenUsage": {
                "total": { "totalTokens": total, "inputTokens": total - 2, "cachedInputTokens": 1, "cacheWriteInputTokens": 0, "outputTokens": 2, "reasoningOutputTokens": 1 },
                "last": { "totalTokens": last, "inputTokens": last - 1, "cachedInputTokens": 0, "cacheWriteInputTokens": 0, "outputTokens": 1, "reasoningOutputTokens": 0 },
                "modelContextWindow": 258_400 } })
        };
        // The usage of an earlier turn comes again when the thread is resumed.
        assert!(
            rig.feed("thread/tokenUsage/updated", usage("turn_0", 8_000, 8_000))
                .is_empty()
        );
        rig.begin();
        let first = rig.feed("thread/tokenUsage/updated", usage(TURN, 8_600, 600));
        let second = rig.feed("thread/tokenUsage/updated", usage(TURN, 9_500, 900));
        let (SessionEvent::UsageUpdated(one), SessionEvent::UsageUpdated(two)) =
            (&first[0], &second[0])
        else {
            panic!("use");
        };
        assert_eq!((one.turn.total_tokens, two.turn.total_tokens), (600, 1_500));
        assert_eq!(
            two.thread.total_tokens, 9_500,
            "the thread is what the harness says it has used"
        );
        // The context holds the prompt of the last request, its input; the output is in the next prompt.
        assert_eq!(
            (two.context_window, two.context_used),
            (Some(258_400), Some(899))
        );
        assert!(two.turn.is_consistent());
        assert_eq!(
            (two.turn.cached_input_tokens, two.turn.reasoning_tokens),
            (0, 0)
        );
        let report = two.report.as_ref().expect("a report beside the totals");
        assert_eq!(
            report.compact_at,
            Some(244_800),
            "nine tenths of the window of which the harness reports 95 %"
        );
        assert_eq!(report.subagents, Some(TokenUsage::default()));
    }

    #[test]
    fn cache_writes_sub_agents_and_a_shortening_are_carried_whole() {
        let mut rig = Rig::new();
        rig.begin();
        let request = |thread: &str, turn: &str, input: i64, cached: i64, written: i64| {
            json!({ "threadId": thread, "turnId": turn, "tokenUsage": {
                "total": { "totalTokens": input + 10, "inputTokens": input, "cachedInputTokens": cached,
                           "cacheWriteInputTokens": written, "outputTokens": 10, "reasoningOutputTokens": 4 },
                "last": { "totalTokens": input + 10, "inputTokens": input, "cachedInputTokens": cached,
                          "cacheWriteInputTokens": written, "outputTokens": 10, "reasoningOutputTokens": 4 },
                "modelContextWindow": 258_400 } })
        };
        let first = rig.feed(
            "thread/tokenUsage/updated",
            request(THREAD, TURN, 1_000, 600, 300),
        );
        let SessionEvent::UsageUpdated(first) = &first[0] else {
            panic!("use");
        };
        assert_eq!(
            (
                first.turn.cached_input_tokens,
                first.turn.cache_write_tokens
            ),
            (600, 300),
            "the input written to a cache is counted apart, inside the input"
        );
        assert!(first.turn.is_consistent());
        assert_eq!(
            first.context_used,
            Some(1_000),
            "the cached parts are not added to the input again"
        );
        // A compaction, then the next prompt says what is left.
        rig.item_started(json!({ "type": "contextCompaction", "id": "k9" }));
        rig.item_completed(json!({ "type": "contextCompaction", "id": "k9" }));
        let after = rig.feed(
            "thread/tokenUsage/updated",
            request(THREAD, TURN, 400, 0, 0),
        );
        let SessionEvent::UsageUpdated(after) = &after[0] else {
            panic!("use");
        };
        let shortened = after
            .report
            .as_ref()
            .and_then(|report| report.shortened.clone())
            .expect("the shortening, with its sizes");
        assert_eq!(
            (shortened.before, shortened.after),
            (Some(1_000), Some(400))
        );
        // A sub-agent's use belongs to the turn, and to the sub-agent's share of it.
        rig.feed(
            "thread/started",
            json!({ "thread": { "id": "thr_helper", "parentThreadId": THREAD } }),
        );
        let child = rig.feed(
            "thread/tokenUsage/updated",
            request("thr_helper", "turn_h", 200, 0, 0),
        );
        let SessionEvent::UsageUpdated(child) = &child[0] else {
            panic!("use");
        };
        let report = child.report.as_ref().expect("a report");
        assert_eq!(
            report.subagents.map(|tokens| tokens.total_tokens),
            Some(210)
        );
        assert_eq!(report.by_subagent.len(), 1);
        assert_eq!(report.by_subagent[0].stream, "sub:thr_helper");
        assert_eq!(child.turn.total_tokens, 1_010 + 410 + 210);
        assert_eq!(
            child.context_used, None,
            "a sub-agent's prompt is not this context"
        );
    }

    #[test]
    fn compaction_is_a_phase_of_the_turn_and_a_marker_when_only_its_end_is_heard() {
        let mut rig = Rig::new();
        rig.begin();
        let begun = rig.item_started(json!({ "type": "contextCompaction", "id": "k1" }));
        let SessionEvent::TurnPhase(phase) = &begun[0] else {
            panic!("a phase");
        };
        assert_eq!(
            (phase.kind, phase.turn_id),
            (TurnPhaseKind::Compacting, id(9))
        );
        assert_eq!(phase.at.to_string(), "2026-10-11T11:00:00.000Z");
        let ended = rig.item_completed(json!({ "type": "contextCompaction", "id": "k1" }));
        assert!(
            matches!(&ended[0], SessionEvent::TurnPhase(phase) if phase.kind == TurnPhaseKind::Working)
        );
        assert!(ended.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.payload.pointer("/data/change")==Some(&json!("context_compaction")))));
        assert!(
            rig.feed(
                "thread/compacted",
                json!({ "threadId": THREAD, "turnId": TURN }),
            )
            .is_empty(),
            "the deprecated notice does not duplicate the same item's compaction"
        );
        let mut only_end = Rig::new();
        only_end.begin();
        let marker = only_end.feed("thread/compacted", json!({"threadId":THREAD,"turnId":TURN}));
        assert_eq!(kinds(&marker), ["item.started", "item.completed"]);
        assert!(matches!(&marker[0], SessionEvent::ItemStarted(item)
            if matches!(&item.content, ItemContent::Marker(MarkerPayload::HarnessChanged(data)) if data.change=="context_compaction" && data.turn_id==Some(id(9)))));
        // A turn that ends while it compacts leaves no phase behind.
        rig.item_started(json!({ "type": "contextCompaction", "id": "k2" }));
        let end = rig.end("completed", Json::Null);
        assert_eq!(kinds(&end), ["turn.phase", "turn.completed"]);
    }

    #[test]
    fn compaction_after_a_failed_response_keeps_unknown_usage_and_the_exact_late_origin() {
        let mut rig = Rig::new();
        rig.begin();
        let compact =
            rig.item_completed(json!({"type":"contextCompaction","id":"failed-compaction"}));
        assert!(compact.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.payload["data"]["change"]=="context_compaction")));
        assert!(
            !compact
                .iter()
                .any(|event| matches!(event, SessionEvent::UsageUpdated(_))),
            "a compaction does not invent a request or token report"
        );
        let failed = rig.end("failed",json!({"message":"Request did not complete","codexErrorInfo":"responseStreamConnectionFailed"}));
        assert!(failed.iter().any(|event|matches!(event,SessionEvent::TurnCompleted(turn) if turn.status==TurnOutcome::Failed)));
        rig.mapper.expect_turn(id(8));
        rig.feed(
            "turn/started",
            json!({"threadId":THREAD,"turn":{"id":"next-owned-turn"}}),
        );
        let late = rig.feed("item/completed",json!({"threadId":THREAD,"turnId":TURN,"item":{"type":"contextCompaction","id":"late-failed-compaction"}}));
        assert!(
            late.iter().any(
                |event| matches!(event,SessionEvent::ItemStarted(item) if item.turn_id==id(9))
            )
        );
        assert!(!late.iter().any(|event| matches!(
            event,
            SessionEvent::TurnPhase(_) | SessionEvent::UsageUpdated(_)
        )));
        assert_eq!(rig.mapper.current_turn_id(), Some(id(8)));
        let mut idle = Rig::new();
        idle.mapper.expect_turn(id(9));
        let notice = idle.feed(
            "thread/compacted",
            json!({"threadId":THREAD,"turnId":"native-idle-origin"}),
        );
        assert!(notice.iter().all(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.payload["data"]["turn_id"].is_null())));
        assert!(
            !notice.is_empty(),
            "an unassigned compaction remains visible, without borrowing a reserved turn"
        );
        assert!(
            !notice
                .iter()
                .any(|event| matches!(event, SessionEvent::UsageUpdated(_)))
        );
    }

    #[test]
    fn native_environment_reconnection_and_reply_notices_never_start_or_reroute_a_turn() {
        let mut rig = Rig::new();
        let disconnected = json!({"threadId":THREAD,"environmentId":"native-environment"});
        let first = rig.feed("thread/environment/disconnected", disconnected.clone());
        assert!(first.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.payload["data"]["value"]=="disconnected" && item.payload["data"]["turn_id"].is_null())));
        assert!(
            rig.feed("thread/environment/disconnected", disconnected.clone())
                .is_empty()
        );
        rig.begin();
        let connected = rig.feed("thread/environment/connected", disconnected);
        assert!(connected.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.payload["data"]["change"]=="environment_connection" && item.payload["data"]["value"]=="connected")));
        let buffering=rig.feed("model/safetyBuffering/updated",json!({"threadId":THREAD,"turnId":TURN,"model":"chosen","useCases":["private-label"],"reasons":["private-reason"],"showBufferingUi":true,"fasterModel":"suggested-model"}));
        assert!(buffering.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.payload["data"]["value"]["show_ui"]==true)));
        let raw = serde_json::to_string(&buffering).unwrap();
        assert!(!raw.contains("suggested-model") && !raw.contains("private-"));
        assert!(rig.mapper.turn.as_ref().unwrap().ran_on.is_none());
        assert!(
            !connected
                .iter()
                .chain(buffering.iter())
                .any(|event| matches!(
                    event,
                    SessionEvent::TurnStarted(_) | SessionEvent::TurnCompleted(_)
                ))
        );
        let goal=rig.feed("thread/goal/updated",json!({"threadId":THREAD,"turnId":null,"goal":{"objective":"never-copy-objective","status":"active"}}));
        assert!(goal.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.payload["code"]=="harness_diverged")));
        assert!(!serde_json::to_string(&goal).unwrap().contains("never-copy"));
        assert!(
            rig.feed(
                "thread/environment/connected",
                json!({"threadId":"unowned","environmentId":"ignored"})
            )
            .is_empty()
        );
    }

    #[test]
    fn a_turn_is_told_apart_by_how_it_ended_and_the_items_it_left_open_end_with_it() {
        let mut rig = Rig::new();
        rig.begin();
        rig.item_started(message("m1", ""));
        rig.feed(
            "item/agentMessage/delta",
            json!({ "threadId": THREAD, "turnId": TURN, "itemId": "m1", "delta": "half" }),
        );
        rig.item_started(command(
            "c1",
            "inProgress",
            Json::Null,
            Json::Null,
            Json::Null,
        ));
        rig.item_started(command(
            "c2",
            "inProgress",
            json!("77"),
            Json::Null,
            Json::Null,
        ));
        rig.feed(
            "item/commandExecution/outputDelta",
            json!({ "threadId": THREAD, "turnId": TURN, "itemId": "c2", "delta": "tick\n" }),
        );
        let end = rig.end("interrupted", Json::Null);
        assert_eq!(
            kinds(&end),
            [
                "item.updated",
                "item.updated",
                "item.completed",
                "turn.completed"
            ]
        );
        let SessionEvent::ItemUpdated(unknown_process) = &end[0] else {
            panic!("the command whose process was not named yet");
        };
        assert_eq!(
            (
                unknown_process.native_ref.as_str(),
                unknown_process.payload["tool"]["background"].clone()
            ),
            ("c1", json!(true)),
            "{end:?}"
        );
        let SessionEvent::ItemUpdated(background) = &end[1] else {
            panic!("the background command");
        };
        assert_eq!(
            (
                background.native_ref.as_str(),
                background.payload["tool"]["background"].clone()
            ),
            ("c2", json!(true))
        );
        let SessionEvent::ItemCompleted(said) = &end[2] else {
            panic!("the message");
        };
        assert_eq!(
            (said.native_ref.as_str(), said.status),
            ("m1", ItemStatus::Cancelled)
        );
        assert_eq!(
            said.payload,
            json!({ "text": "half", "text_len": 4, "phase": null })
        );
        let SessionEvent::TurnCompleted(ended) = &end[3] else {
            panic!("the turn");
        };
        assert_eq!(ended.status, TurnOutcome::Interrupted);
        // The command that went on is completed when its process ends, after the turn.
        let late = rig.feed(
            "item/commandExecution/outputDelta",
            json!({ "threadId": THREAD, "turnId": TURN, "itemId": "c2", "delta": "tock\n" }),
        );
        assert!(matches!(&late[0], SessionEvent::ItemDelta(delta) if delta.offset == 5));
        let finished = rig.item_completed(command(
            "c2",
            "completed",
            json!("77"),
            json!("tick\ntock\n"),
            json!(0),
        ));
        assert!(
            matches!(&finished[0], SessionEvent::ItemCompleted(item) if item.status == ItemStatus::Completed
            && item.payload["tool"]["background"] == json!(true))
        );
    }

    #[test]
    fn a_request_that_is_made_again_leaves_what_the_failed_attempt_streamed_cancelled() {
        let mut rig = Rig::new();
        rig.begin();
        rig.item_started(message("m1", ""));
        rig.feed(
            "item/agentMessage/delta",
            json!({ "threadId": THREAD, "turnId": TURN, "itemId": "m1", "delta": "par" }),
        );
        let retry = rig.feed(
            "error",
            json!({ "threadId": THREAD, "turnId": TURN, "willRetry": true,
                    "error": { "message": "Reconnecting... 1/5", "codexErrorInfo": { "responseStreamDisconnected": { "httpStatusCode": null } } } }),
        );
        assert_eq!(
            kinds(&retry),
            ["item.completed", "item.started", "item.completed"]
        );
        assert!(
            matches!(&retry[0], SessionEvent::ItemCompleted(item) if item.status == ItemStatus::Cancelled && item.native_ref == "m1")
        );
        rig.item_started(message("m2", ""));
        rig.item_completed(message("m2", "partial text"));
        let fail = json!({ "message": "stream disconnected before completion", "codexErrorInfo": "other", "additionalDetails": null });
        let last = rig.feed(
            "error",
            json!({ "threadId": THREAD, "turnId": TURN, "willRetry": false, "error": fail }),
        );
        assert_eq!(kinds(&last), ["item.started", "item.completed"]);
        let SessionEvent::ItemStarted(item) = &last[0] else {
            panic!("the error");
        };
        assert!(
            matches!(&item.content, ItemContent::Error(error) if error.code == "stream_interrupted" && error.retryable)
        );
        let end = rig.end("failed", fail);
        let Some(SessionEvent::TurnCompleted(ended)) = end.last() else {
            panic!("the turn");
        };
        assert_eq!(ended.status, TurnOutcome::Failed);
        let error = ended.error.as_ref().unwrap();
        assert_eq!(error.code, "stream_interrupted");
        assert!(error.incomplete, "the last attempt wrote part of an answer");
        assert!(
            error
                .said
                .as_deref()
                .unwrap()
                .contains("tried again 1 times"),
            "{error:?}"
        );
    }

    #[test]
    fn a_turn_that_ends_in_the_plans_limit_carries_the_moment_the_rate_limits_gave() {
        let mut rig = Rig::new();
        rig.windows = Some(Windows::read(&json!({
            "primary": { "usedPercent": 100, "windowDurationMins": 300, "resetsAt": 1_791_810_152 },
            "secondary": { "usedPercent": 40, "windowDurationMins": 10080, "resetsAt": null }
        })));
        rig.begin();
        let fail = json!({ "message": "You\u{2019}ve hit your usage limit. Visit https://example.test or try again at 9:02 PM.",
                           "codexErrorInfo": "usageLimitExceeded", "additionalDetails": null });
        let last = rig.feed(
            "error",
            json!({ "threadId": THREAD, "turnId": TURN, "willRetry": false, "error": fail }),
        );
        assert!(matches!(&last[0], SessionEvent::ItemStarted(item)
                if matches!(&item.content, ItemContent::Error(error) if error.code == "provider_exhausted" && !error.retryable)));
        let end = rig.end("failed", fail);
        let Some(SessionEvent::TurnCompleted(ended)) = end.last() else {
            panic!("the turn");
        };
        let error = ended.error.as_ref().unwrap();
        assert_eq!(error.code, "provider_exhausted");
        assert_eq!(
            error.resets_at.map(|time| time.unix_millis()),
            Some(1_791_810_152_000)
        );
        assert!(
            error
                .said
                .as_deref()
                .unwrap()
                .contains("try again at 9:02 PM")
        );
        // A turn that carries no error of its own ends with the one the harness reported as it happened.
        let mut rig = Rig::new();
        rig.begin();
        rig.feed(
            "error",
            json!({ "threadId": THREAD, "turnId": TURN, "willRetry": false,
                    "error": { "message": "unexpected status 502 Bad Gateway", "codexErrorInfo": { "httpConnectionFailed": { "httpStatusCode": 502 } } } }),
        );
        let end = rig.end("failed", Json::Null);
        let Some(SessionEvent::TurnCompleted(ended)) = end.last() else {
            panic!("the turn");
        };
        assert_eq!(ended.error.as_ref().unwrap().code, "overloaded");
    }

    #[test]
    fn a_turn_the_harness_started_by_itself_is_not_reported() {
        let mut rig = Rig::new();
        let by_itself = rig.feed(
            "turn/started",
            json!({ "threadId": THREAD, "turn": { "id": "turn_x" } }),
        );
        assert!(by_itself.is_empty());
        assert!(
            rig.item_started(message("m1", "")).is_empty(),
            "there is no turn of Orch to put it in"
        );
        assert!(
            rig.feed(
                "turn/completed",
                json!({ "threadId": THREAD, "turn": { "id": "turn_x", "status": "completed" } })
            )
            .is_empty()
        );
        assert!(!rig.mapper.turn_in_progress());
    }

    #[test]
    fn native_web_actions_keep_plural_queries_and_page_operations_in_their_common_families() {
        let mut rig = Rig::new();
        rig.begin();
        for (index, line) in include_str!("../tests/fixtures/native-web-actions.jsonl")
            .lines()
            .enumerate()
        {
            let item: Json = serde_json::from_str(line).unwrap();
            let events = rig.item_completed(item.clone());
            let started = events
                .iter()
                .filter(|event| matches!(event, SessionEvent::ItemStarted(_)))
                .count();
            assert_eq!(started, 1);
            let complete = events
                .iter()
                .find_map(|event| match event {
                    SessionEvent::ItemCompleted(done) => Some(done),
                    _ => None,
                })
                .unwrap();
            assert_eq!(complete.native_ref, item["id"].as_str().unwrap());
            let call: ToolCallPayload = serde_json::from_value(complete.payload.clone()).unwrap();
            assert_eq!(
                serde_json::from_str::<Json>(&call.raw.input.inline).unwrap()["action"],
                item["action"]
            );
            match (index, call.tool) {
                (
                    0,
                    ToolPayload::WebSearch {
                        action,
                        query,
                        results,
                    },
                ) => {
                    assert_eq!(action, Some(WebAction::Search));
                    assert_eq!(query, "Python official website\nPython docs");
                    assert!(
                        results.is_empty(),
                        "native frames do not expose any result links"
                    );
                }
                (1, ToolPayload::WebSearch { action, .. }) => assert_eq!(
                    action,
                    Some(WebAction::OpenPage {
                        url: Some("https://docs.python.org/".to_owned())
                    })
                ),
                (2, ToolPayload::WebSearch { action, .. }) => assert_eq!(
                    action,
                    Some(WebAction::FindInPage {
                        url: Some("https://docs.python.org/tutorial/".to_owned()),
                        pattern: Some("classes".to_owned()),
                    })
                ),
                (3, ToolPayload::WebSearch { action, .. }) => {
                    assert_eq!(action, Some(WebAction::OpenPage { url: None }));
                }
                (4, ToolPayload::WebSearch { action, .. }) => {
                    assert_eq!(action, Some(WebAction::Other));
                }
                (5, ToolPayload::WebSearch { action, query, .. }) => {
                    assert_eq!(action, Some(WebAction::Search));
                    assert_eq!(query, "actual native query")
                }
                (_, other) => panic!("the native operation lost its family: {other:?}"),
            }
            assert!(
                !events
                    .iter()
                    .any(|event| matches!(event, SessionEvent::UsageUpdated(_))),
                "a displayed operation is no evidence of a billable request count"
            );
        }
    }

    #[test]
    fn the_calls_of_mcp_servers_and_of_orchs_own_tools_are_told_apart() {
        let mut rig = Rig::new();
        rig.begin();
        let item = |server: &str, tool: &str| {
            json!({ "type": "mcpToolCall", "id": format!("{server}-{tool}"), "server": server, "tool": tool,
            "status": "completed", "arguments": { "title": "x" }, "result": { "content": [ { "type": "text", "text": "done" } ], "structuredContent": null, "_meta": null },
            "error": null, "durationMs": 12, "appContext": null, "mcpAppUi": null, "pluginId": null, "readOnlyHint": null })
        };
        let github = rig.item_completed(item("github", "create_issue"));
        let call: ToolCallPayload = serde_json::from_value(match &github[1] {
            SessionEvent::ItemCompleted(i) => i.payload.clone(),
            _ => panic!("completed"),
        })
        .unwrap();
        assert!(
            matches!(&call.tool, ToolPayload::Mcp { server, tool, error: None, .. } if server == "github" && tool == "create_issue")
        );
        assert_eq!(
            (
                call.title.as_str(),
                call.duration_ms,
                call.raw.name.as_str()
            ),
            ("github: create_issue", Some(12), "mcpToolCall")
        );
        let orch = rig.item_completed(item("orch", "announce"));
        let call: ToolCallPayload = serde_json::from_value(match &orch[1] {
            SessionEvent::ItemCompleted(i) => i.payload.clone(),
            _ => panic!("completed"),
        })
        .unwrap();
        assert!(matches!(
            &call.tool,
            ToolPayload::Orch {
                tool: OrchTool::Announce,
                ..
            }
        ));
        let unknown = rig.item_completed(item("orch", "not_one_of_the_registered_tools"));
        let call: ToolCallPayload = serde_json::from_value(match &unknown[1] {
            SessionEvent::ItemCompleted(i) => i.payload.clone(),
            _ => panic!("completed"),
        })
        .unwrap();
        assert!(
            matches!(&call.tool, ToolPayload::Mcp { .. }),
            "an unregistered tool of that server is an MCP call"
        );
        let broken = rig.item_completed(json!({ "type": "mcpToolCall", "id": "b1", "server": "github", "tool": "x", "status": "failed",
            "arguments": {}, "result": null, "error": { "message": "rate limited" }, "durationMs": null }));
        let SessionEvent::ItemCompleted(done) = &broken[1] else {
            panic!("completed");
        };
        assert_eq!(done.status, ItemStatus::Failed);
        assert!(done.payload["raw"]["is_error"].as_bool().unwrap());
        assert_eq!(done.payload["tool"]["error"], "rate limited");
    }

    #[test]
    fn what_the_mapper_does_not_know_is_kept_whole_as_a_tool_of_kind_other() {
        let mut rig = Rig::new();
        rig.begin();
        let started = rig
            .item_started(json!({ "type": "holographicProjection", "id": "h1", "intensity": 11 }));
        let SessionEvent::ItemStarted(item) = &started[0] else {
            panic!("an item");
        };
        let ItemContent::ToolCall(call) = &item.content else {
            panic!("a tool call");
        };
        assert!(
            matches!(&call.tool, ToolPayload::Other { name, arguments: Some(arguments), .. }
            if name == "holographicProjection" && arguments["intensity"] == 11)
        );
        assert_eq!(call.raw.name, "holographicProjection");
        let slept = rig.item_started(json!({ "type": "sleep", "id": "s1", "durationMs": 5000 }));
        assert!(
            matches!(&slept[0], SessionEvent::ItemStarted(item) if matches!(&item.content,
            ItemContent::ToolCall(call) if matches!(&call.tool, ToolPayload::Other { name, .. } if name == "sleep")))
        );
        // An unfamiliar thread notice is counted without claiming the active turn or keeping its body.
        let unknown = rig.feed(
            "some/new/notification",
            json!({ "threadId": THREAD, "private": "never-copy-this-body" }),
        );
        assert!(matches!(&unknown[..], [SessionEvent::ItemCompleted(item)]
            if item.payload["data"]["change"] == "unrecognized_event"
                && item.payload["data"]["subject"] == "some/new/notification"
                && item.payload["data"]["turn_id"].is_null()));
        assert!(
            !serde_json::to_string(&unknown)
                .unwrap()
                .contains("never-copy")
        );
    }

    #[test]
    fn a_spawn_result_binds_its_child_without_a_thread_notice_even_after_the_parent_finishes() {
        let mut rig = Rig::new();
        rig.begin();
        rig.item_started(json!({"type":"collabAgentToolCall","id":"spawn","tool":"spawnAgent","status":"inProgress","receiverThreadIds":[],"agentsStates":{}}));
        assert!(!rig.mapper.follows("thr_child"));
        rig.item_completed(json!({"type":"collabAgentToolCall","id":"spawn","tool":"spawnAgent","status":"completed","receiverThreadIds":["thr_child"],"agentsStates":{"thr_child":{"status":"pendingInit"}}}));
        assert!(rig.mapper.follows("thr_child"));
        rig.feed(
            "turn/completed",
            json!({"threadId":THREAD,"turn":{"id":TURN,"status":"completed"}}),
        );
        assert!(!rig.mapper.turn_in_progress());
        let late = rig.feed("item/started", json!({"threadId":"thr_child","turnId":"child-turn","item":message("child-message", "native child marker")}));
        assert!(
            matches!(&late[..], [SessionEvent::ItemStarted(item)] if item.stream == "sub:thr_child" && item.parent_native_ref.as_deref() == Some("spawn") && item.turn_id == id(9))
        );
        assert!(rig.feed("item/started", json!({"threadId":"unrelated","turnId":"foreign","item":message("foreign-message", "unrelated")})).is_empty());
    }

    #[test]
    fn a_sub_agent_s_card_follows_the_sub_agent_after_the_call_that_started_it_has_completed() {
        let mut rig = Rig::new();
        rig.begin();
        rig.item_started(json!({"type":"collabAgentToolCall","id":"spawn","tool":"spawnAgent","status":"inProgress","receiverThreadIds":[],"agentsStates":{},"model":"gpt-6-mini"}));
        let spawned = rig.item_completed(json!({"type":"collabAgentToolCall","id":"spawn","tool":"spawnAgent","status":"completed","receiverThreadIds":["thr_child"],"agentsStates":{"thr_child":{"status":"pendingInit"}},"model":"gpt-6-mini"}));
        let card = spawned
            .iter()
            .find_map(|event| match event {
                SessionEvent::ItemCompleted(done) if done.native_ref == "spawn" => {
                    Some(done.payload.clone())
                }
                _ => None,
            })
            .expect("the spawn's card completes");
        assert_eq!(
            card["tool"]["state"], "running",
            "the call completed; the sub-agent it started runs"
        );
        assert_eq!(card["tool"]["model"], "gpt-6-mini");
        let state_of = |events: &[SessionEvent]| -> Vec<(String, Json)> {
            events
                .iter()
                .filter_map(|event| match event {
                    SessionEvent::ItemUpdated(update) => {
                        Some((update.native_ref.clone(), update.payload.clone()))
                    }
                    _ => None,
                })
                .collect()
        };
        let ended = rig.item_completed(json!({"type":"subAgentActivity","id":"act1","kind":"completed","model":null,"reasoningEffort":null,"agentThreadId":"thr_child","agentPath":"/root/t"}));
        assert_eq!(
            state_of(&ended),
            [(
                "spawn".to_owned(),
                json!({ "tool": { "state": "completed", "name": "/root/t" } })
            )]
        );
        let again = rig.item_completed(json!({"type":"subAgentActivity","id":"act2","kind":"completed","model":null,"reasoningEffort":null,"agentThreadId":"thr_child","agentPath":"/root/t"}));
        assert!(
            state_of(&again).is_empty(),
            "what the card says already is not said again"
        );
        // A second sub-agent, whose end a call waiting for it reports.
        rig.item_started(json!({"type":"collabAgentToolCall","id":"spawn2","tool":"spawnAgent","status":"inProgress","receiverThreadIds":[],"agentsStates":{}}));
        rig.item_completed(json!({"type":"collabAgentToolCall","id":"spawn2","tool":"spawnAgent","status":"completed","receiverThreadIds":["thr_other"],"agentsStates":{"thr_other":{"status":"running"}}}));
        rig.item_started(json!({"type":"collabAgentToolCall","id":"wait1","tool":"wait","status":"inProgress","receiverThreadIds":["thr_other"],"agentsStates":{}}));
        let waited = rig.item_completed(json!({"type":"collabAgentToolCall","id":"wait1","tool":"wait","status":"completed","receiverThreadIds":["thr_other"],"agentsStates":{"thr_other":{"status":"errored","message":"it crashed"}}}));
        assert_eq!(
            state_of(&waited),
            [(
                "spawn2".to_owned(),
                json!({ "tool": { "state": "failed" } })
            )]
        );
        // A third that still runs when the session goes: its card says it was stopped.
        rig.item_started(json!({"type":"collabAgentToolCall","id":"spawn3","tool":"spawnAgent","status":"inProgress","receiverThreadIds":[],"agentsStates":{}}));
        rig.item_completed(json!({"type":"collabAgentToolCall","id":"spawn3","tool":"spawnAgent","status":"completed","receiverThreadIds":["thr_third"],"agentsStates":{"thr_third":{"status":"running"}}}));
        let lost = rig.mapper.lost("the harness ended");
        assert_eq!(
            state_of(&lost),
            [(
                "spawn3".to_owned(),
                json!({ "tool": { "state": "interrupted" } })
            )]
        );
    }

    #[test]
    fn the_work_of_a_sub_agent_is_in_a_stream_of_its_own_under_the_call_that_started_it() {
        let mut rig = Rig::new();
        rig.begin();
        let spawn = |status: &str| {
            json!({ "type": "collabAgentToolCall", "id": "spawn1", "tool": "spawnAgent", "status": status,
            "senderThreadId": THREAD, "receiverThreadIds": ["thr_child"], "prompt": "look at the tests", "model": null,
            "reasoningEffort": null, "agentsStates": {} })
        };
        let started = rig.item_started(spawn("inProgress"));
        let SessionEvent::ItemStarted(item) = &started[0] else {
            panic!("an item");
        };
        assert!(matches!(&item.content, ItemContent::ToolCall(call)
            if matches!(&call.tool, ToolPayload::Subagent { child_stream, prompt, state, .. }
                if child_stream == "sub:thr_child" && prompt.as_deref() == Some("look at the tests") && *state == SubagentState::Running)));
        assert!(
            rig.feed(
                "thread/started",
                json!({ "thread": { "id": "thr_child", "parentThreadId": THREAD } })
            )
            .is_empty()
        );
        assert!(rig.mapper.follows("thr_child"));
        let child_item = rig.feed(
            "item/started",
            json!({ "threadId": "thr_child", "turnId": "turn_child", "item": message("cm1", ""), "startedAtMs": 1 }),
        );
        let SessionEvent::ItemStarted(inner) = &child_item[0] else {
            panic!("the child's item");
        };
        assert_eq!(
            (
                inner.stream.as_str(),
                inner.parent_native_ref.as_deref(),
                inner.turn_id
            ),
            ("sub:thr_child", Some("spawn1"), id(9))
        );
        let usage = rig.feed(
            "thread/tokenUsage/updated",
            json!({ "threadId": "thr_child", "turnId": "turn_child", "tokenUsage": {
                "total": { "totalTokens": 50, "inputTokens": 40, "cachedInputTokens": 0, "cacheWriteInputTokens": 0, "outputTokens": 10, "reasoningOutputTokens": 0 },
                "last": { "totalTokens": 50, "inputTokens": 40, "cachedInputTokens": 0, "cacheWriteInputTokens": 0, "outputTokens": 10, "reasoningOutputTokens": 0 },
                "modelContextWindow": 1000 } }),
        );
        assert!(
            matches!(&usage[0], SessionEvent::UsageUpdated(u) if u.turn.total_tokens == 50 && u.thread.total_tokens == 50)
        );
        let activity = rig.item_completed(
            json!({ "type": "subAgentActivity", "id": "act1", "kind": "completed", "model": null,
            "reasoningEffort": null, "agentThreadId": "thr_child", "agentPath": "/root/t" }),
        );
        let SessionEvent::ItemUpdated(update) = &activity[0] else {
            panic!("the call is updated");
        };
        assert_eq!(
            (
                update.native_ref.as_str(),
                update.payload["tool"]["state"].clone()
            ),
            ("spawn1", json!("completed"))
        );
        assert_eq!(update.payload["tool"]["kind"], "subagent");
        assert_eq!(update.payload["tool"]["name"], "/root/t");
        // The child's own turn ends its items.
        let ended = rig.feed("turn/completed", json!({ "threadId": "thr_child", "turn": { "id": "turn_child", "status": "completed" } }));
        assert_eq!(kinds(&ended), ["item.completed"]);
    }

    #[test]
    fn a_session_whose_harness_is_gone_ends_what_was_open_and_is_lost() {
        let mut rig = Rig::new();
        rig.begin();
        rig.item_started(message("m1", ""));
        rig.item_started(command(
            "c1",
            "inProgress",
            json!("5"),
            Json::Null,
            Json::Null,
        ));
        let lost = rig.mapper.lost("the harness exited with code 1");
        assert_eq!(
            kinds(&lost),
            ["item.completed", "item.completed", "session.lost"]
        );
        assert!(matches!(&lost[2], SessionEvent::SessionLost(l) if l.reason.contains("code 1")));
        assert!(!rig.mapper.turn_in_progress());
    }

    #[test]
    fn a_history_that_is_told_again_comes_to_the_same_events() {
        let turns = vec![json!({
            "id": "t1", "status": "completed", "error": null, "items": [
                { "type": "userMessage", "id": "u1", "clientId": null, "content": [] },
                message("m1", "done"),
                command("c1", "completed", json!("9"), json!("ok\n"), json!(0)),
            ] })];
        let config = MapperConfig {
            opening_id: orch_types::new_id(),
            output_capture_bytes: 67_108_864,
            thread_id: id(1),
            segment_id: id(2),
            native_thread: THREAD.into(),
            directory: "/w".into(),
        };
        let rig = Rig::new();
        let ctx = Context {
            clock: &rig.clock,
            outputs: &rig.outputs,
            windows: None,
        };
        let turn_id = |native: &str| if native == "t1" { id(7) } else { id(8) };
        let once = replay(&turns, config.clone(), &ctx, turn_id);
        rig.clock.advance(chrono::Duration::days(1));
        let twice = replay(&turns, config, &ctx, turn_id);
        assert_eq!(once, twice);
        assert_eq!(
            kinds(&once),
            [
                "item.started",
                "item.completed",
                "item.started",
                "item.completed",
                "turn.completed"
            ]
        );
        assert!(
            matches!(once.last(), Some(SessionEvent::TurnCompleted(ended)) if ended.turn_id == id(7) && ended.status == TurnOutcome::Completed)
        );
        let running = vec![json!({ "id": "t2", "status": "inProgress", "items": [] })];
        assert!(
            replay(
                &running,
                MapperConfig {
                    opening_id: orch_types::new_id(),
                    output_capture_bytes: 67_108_864,
                    thread_id: id(1),
                    segment_id: id(2),
                    native_thread: THREAD.into(),
                    directory: "/w".into()
                },
                &ctx,
                turn_id
            )
            .is_empty()
        );
    }

    #[test]
    fn a_history_told_a_page_at_a_time_comes_to_the_events_of_the_whole() {
        let turns: Vec<Json> = (0..7)
            .map(|index| {
                json!({
                    "id": format!("t{index}"), "status": "completed", "error": null, "items": [
                        { "type": "userMessage", "id": format!("u{index}"), "clientId": null, "content": [] },
                        message(&format!("m{index}"), "done"),
                        command(&format!("c{index}"), "completed", json!("9"), json!("ok\n"), json!(0)),
                    ] })
            })
            .collect();
        let config = MapperConfig {
            opening_id: orch_types::new_id(),
            output_capture_bytes: 67_108_864,
            thread_id: id(1),
            segment_id: id(2),
            native_thread: THREAD.into(),
            directory: "/w".into(),
        };
        let rig = Rig::new();
        let ctx = Context {
            clock: &rig.clock,
            outputs: &rig.outputs,
            windows: None,
        };
        let turn_id = |native: &str| id(native.trim_start_matches('t').parse::<u8>().unwrap() + 10);
        let whole = replay(&turns, config.clone(), &ctx, turn_id);
        assert!(!whole.is_empty());
        for size in [1, 2, 3, 7] {
            let mut paged = Replay::new(config.clone());
            let told: Vec<SessionEvent> = turns
                .chunks(size)
                .flat_map(|page| paged.page(page, &ctx, turn_id))
                .collect();
            assert_eq!(told, whole, "pages of {size} turns");
        }
    }

    #[test]
    fn a_full_record_and_completed_turn_cut_keep_all_fields_across_read_clocks() {
        let mut tool = command(
            "c1",
            "completed",
            json!("9"),
            json!("kept tool result\n"),
            json!(0),
        );
        tool["durationMs"] = json!(37);
        let turns = vec![
            json!({"id":"t1","status":"completed","error":null,"startedAt":100,"completedAt":102,"items":[
                {"type":"userMessage","id":"u1","content":[{"type":"text","text":"first"}]},
                message("before-tool", "before"), tool, message("m1", "after")
            ]}),
            json!({"id":"t2","status":"completed","error":null,"startedAt":110,"completedAt":112,"items":[
                {"type":"userMessage","id":"u2","content":[{"type":"text","text":"second"}]}, message("m2", "second answer")
            ]}),
            json!({"id":"t3","status":"completed","error":null,"startedAt":120,"completedAt":122,"items":[
                {"type":"userMessage","id":"u3","content":[{"type":"text","text":"third"}]}, message("m3", "third answer")
            ]}),
        ];
        let source_before = serde_json::to_vec(&turns).unwrap();
        let config = MapperConfig {
            opening_id: orch_types::new_id(),
            output_capture_bytes: 67_108_864,
            thread_id: id(1),
            segment_id: id(2),
            native_thread: THREAD.into(),
            directory: "/w".into(),
        };
        let rig = Rig::new();
        let ctx = Context {
            clock: &rig.clock,
            outputs: &rig.outputs,
            windows: None,
        };
        let turn_id = |native: &str| match native {
            "t1" => id(7),
            "t2" => id(8),
            _ => id(9),
        };
        let read_at = rig.clock.time();
        let parent = record(&turns, config.clone(), &ctx, turn_id);
        assert_eq!(
            rig.clock.time(),
            read_at,
            "historical mapping cannot rewind the live clock it was given"
        );
        assert_eq!(parent.iter().map(Vec::len).collect::<Vec<_>>(), [4, 2, 2]);
        let identities = parent
            .iter()
            .flatten()
            .map(|entry| match entry {
                RecordedEntry::Said(words) => words.native_ref.as_str(),
                RecordedEntry::Item(item) => item.native_ref.as_str(),
            })
            .collect::<Vec<_>>();
        assert_eq!(
            identities,
            [
                "said:u1",
                "before-tool",
                "c1",
                "m1",
                "said:u2",
                "m2",
                "said:u3",
                "m3"
            ]
        );
        let RecordedEntry::Item(item) = &parent[0][2] else {
            panic!("the actual command must retain its original position")
        };
        let ItemContent::ToolCall(call) = &item.content else {
            panic!("the command must remain a structured tool")
        };
        assert_eq!(call.started_at.unix_millis(), 100_000);
        assert_eq!(call.duration_ms, Some(37));
        assert_eq!(item.at.map(Time::unix_millis), Some(102_000));
        assert_eq!(call.raw.name, "commandExecution");
        assert_eq!(
            call.raw.output.as_ref().unwrap().inline,
            "kept tool result\n"
        );
        let raw: Json = serde_json::from_str(&call.raw.input.inline).unwrap();
        assert_eq!(
            raw,
            json!({"command":"/bin/bash -lc 'cargo test && echo done'","cwd":"/workspace/web/api","processId":"9","source":"agent","commandActions":[{"type":"unknown","command":"cargo test && echo done"}]})
        );
        let (serialized, kept, count, omitted) = orch_agent_contract::discovery::record_lines(
            &parent,
            orch_agent_contract::discovery::RECORD_MAX_BYTES,
        )
        .unwrap();
        assert_eq!((kept, count, omitted), (3, 8, 0));
        rig.clock.advance(chrono::Duration::milliseconds(87));
        let child = record(&turns[..2], config.clone(), &ctx, turn_id);
        assert_eq!(child.iter().map(Vec::len).collect::<Vec<_>>(), [4, 2]);
        assert_eq!(
            child.as_slice(),
            &parent[..2],
            "the complete six-entry cut, including timing/raw/tool fields, must equal the original prefix"
        );
        rig.clock.advance(chrono::Duration::days(2));
        let reread_at = rig.clock.time();
        let reread = record(&turns, config, &ctx, turn_id);
        assert_eq!(rig.clock.time(), reread_at);
        assert_eq!(
            reread, parent,
            "every retained field must be independent of read time"
        );
        assert_eq!(
            orch_agent_contract::discovery::record_lines(
                &reread,
                orch_agent_contract::discovery::RECORD_MAX_BYTES
            )
            .unwrap()
            .0,
            serialized
        );
        assert_eq!(serde_json::to_vec(&turns).unwrap(), source_before);
    }

    #[test]
    fn recorded_timing_uses_only_valid_native_dates_and_keeps_absent_dates_unknown() {
        let rig = Rig::new();
        let ctx = Context {
            clock: &rig.clock,
            outputs: &rig.outputs,
            windows: None,
        };
        let config = MapperConfig {
            opening_id: orch_types::new_id(),
            output_capture_bytes: 67_108_864,
            thread_id: id(1),
            segment_id: id(2),
            native_thread: THREAD.into(),
            directory: "/w".into(),
        };
        for (start, end, anchor, said_at, item_at) in [
            (Json::Null, Json::Null, 0, None, None),
            (json!(10), Json::Null, 10_000, Some(10_000), Some(10_000)),
            (Json::Null, json!(12), 12_000, None, Some(12_000)),
            (json!("invalid"), json!(12), 12_000, None, Some(12_000)),
            (json!(i64::MAX), Json::Null, 0, None, None),
            (json!(0), Json::Null, 0, Some(0), Some(0)),
        ] {
            let opaque = json!({"type":"futureTool","id":"opaque","arguments":{"kept":[1,"opaque value"]},"status":"completed"});
            let turns = vec![
                json!({"id":"t1","status":"completed","error":null,"startedAt":start,"completedAt":end,"items":[
                    {"type":"userMessage","id":"u1","content":[{"type":"text","text":"legacy words"}]}, opaque
                ]}),
            ];
            let first = record(&turns, config.clone(), &ctx, |_| id(7));
            let events = replay(&turns, config.clone(), &ctx, |_| id(7));
            assert_eq!(
                kinds(&events),
                ["item.started", "item.completed", "turn.completed"]
            );
            let SessionEvent::ItemStarted(started) = &events[0] else {
                panic!("replay must retain the same native tool")
            };
            let ItemContent::ToolCall(replayed) = &started.content else {
                panic!("replay must retain structured timing")
            };
            assert_eq!(replayed.started_at.unix_millis(), anchor);
            rig.clock.advance(chrono::Duration::hours(3));
            assert_eq!(record(&turns, config.clone(), &ctx, |_| id(7)), first);
            assert_eq!(replay(&turns, config.clone(), &ctx, |_| id(7)), events);
            assert_eq!(first[0].len(), 2);
            let RecordedEntry::Said(words) = &first[0][0] else {
                panic!("the authored words must remain first")
            };
            assert_eq!(words.at.map(Time::unix_millis), said_at);
            let RecordedEntry::Item(item) = &first[0][1] else {
                panic!("the unknown native item must remain whole")
            };
            assert_eq!(item.at.map(Time::unix_millis), item_at);
            let ItemContent::ToolCall(call) = &item.content else {
                panic!("the unknown tool must remain a tool")
            };
            assert_eq!(call.started_at.unix_millis(), anchor);
            assert_eq!(
                call.duration_ms, None,
                "a coarse turn anchor must not invent a tool duration"
            );
            assert_eq!(call.raw.name, "futureTool");
            assert_eq!(
                serde_json::from_str::<Json>(&call.raw.input.inline).unwrap(),
                json!({"arguments":{"kept":[1,"opaque value"]},"status":"completed"})
            );
        }
    }

    #[test]
    fn a_live_completion_seen_without_its_start_keeps_the_native_millisecond_timing() {
        let mut rig = Rig::new();
        rig.begin();
        let events = rig.feed(
            "item/completed",
            json!({"threadId":THREAD,"turnId":TURN,"startedAtMs":123_456,"completedAtMs":123_581,
            "item":command("late", "completed", Json::Null, json!("done"), json!(0))}),
        );
        assert_eq!(kinds(&events), ["item.started", "item.completed"]);
        let SessionEvent::ItemStarted(started) = &events[0] else {
            panic!("the late start must be explicit")
        };
        let ItemContent::ToolCall(call) = &started.content else {
            panic!("the late command must remain structured")
        };
        assert_eq!(call.started_at.unix_millis(), 123_456);
        let SessionEvent::ItemCompleted(completed) = &events[1] else {
            panic!("the original command must complete")
        };
        assert_eq!(started.native_ref, "late");
        assert_eq!(completed.native_ref, "late");
        let call: ToolCallPayload = serde_json::from_value(completed.payload.clone()).unwrap();
        assert_eq!(call.started_at.unix_millis(), 123_456);
        assert_eq!(call.duration_ms, Some(125));
        assert_eq!(call.raw.output.unwrap().inline, "done");
    }

    #[test]
    fn ordinary_live_start_and_missing_timestamp_fallback_keep_their_existing_clocks() {
        let mut rig = Rig::new();
        rig.begin();
        let at = rig.clock.time();
        let begun = rig.item_started(command(
            "known",
            "inProgress",
            Json::Null,
            Json::Null,
            Json::Null,
        ));
        let SessionEvent::ItemStarted(started) = &begun[0] else {
            panic!("the normal native start must be reported")
        };
        let ItemContent::ToolCall(first) = &started.content else {
            panic!("the normal command must remain structured")
        };
        assert_eq!(first.started_at.unix_millis(), 1_791_716_400_000);
        rig.clock.advance(chrono::Duration::seconds(1));
        let ended = rig.feed("item/completed", json!({"threadId":THREAD,"turnId":TURN,"startedAtMs":0,"completedAtMs":1_791_716_400_080_i64,
            "item":command("known", "completed", Json::Null, json!("known done"), json!(0))}));
        assert_eq!(kinds(&ended), ["item.completed"]);
        let SessionEvent::ItemCompleted(completed) = &ended[0] else {
            panic!("the known command must complete once")
        };
        let call: ToolCallPayload = serde_json::from_value(completed.payload.clone()).unwrap();
        assert_eq!(
            call.started_at, first.started_at,
            "a completion cannot retime an already observed native start"
        );
        assert_eq!(call.duration_ms, Some(80));
        let arrived = rig.clock.time();
        assert!(arrived > at);
        let late = rig.feed(
            "item/completed",
            json!({"threadId":THREAD,"turnId":TURN,"completedAtMs":arrived.unix_millis()+50,
            "item":command("missing", "completed", Json::Null, json!("missing done"), json!(0))}),
        );
        assert_eq!(kinds(&late), ["item.started", "item.completed"]);
        let SessionEvent::ItemStarted(started) = &late[0] else {
            panic!("the missing live start must be reported")
        };
        let ItemContent::ToolCall(call) = &started.content else {
            panic!("the live command must remain structured")
        };
        assert_eq!(
            call.started_at, arrived,
            "only a genuinely live frame without native timing uses its arrival clock"
        );
        let SessionEvent::ItemCompleted(completed) = &late[1] else {
            panic!("the live fallback must still complete")
        };
        let call: ToolCallPayload = serde_json::from_value(completed.payload.clone()).unwrap();
        assert_eq!(call.started_at, arrived);
        assert_eq!(call.duration_ms, Some(50));
    }

    #[test]
    fn the_title_the_harness_gives_a_thread_is_the_sessions_title() {
        let mut rig = Rig::new();
        let named = rig.feed(
            "thread/name/updated",
            json!({ "threadId": THREAD, "threadName": "Fix the login redirect" }),
        );
        assert!(
            matches!(&named[0], SessionEvent::SessionTitle(title) if title.title == "Fix the login redirect")
        );
        assert!(
            rig.feed(
                "thread/name/updated",
                json!({ "threadId": "thr_other", "threadName": "x" })
            )
            .is_empty()
        );
        let _ = HarnessRequestKind::Command;
    }

    fn native_view_source(rig: &Rig, call: &str) -> crate::viewed_images::Sources {
        let home = rig._dir.path().join("native-home");
        let path = home.join(format!(
            "sessions/2026/10/11/rollout-2026-10-11T10-00-00-{THREAD}.jsonl"
        ));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let rows = [
            json!({"type":"session_meta","payload":{"id":THREAD}}),
            json!({"type":"turn_context","payload":{"turn_id":TURN}}),
            json!({"type":"response_item","payload":{"type":"function_call_output","call_id":call,"output":[
                {"type":"input_image","image_url":format!("data:image/png;base64,{IMAGE_PIXEL}")}
            ]}}),
        ];
        std::fs::write(
            &path,
            rows.iter()
                .map(|row| format!("{row}\n"))
                .collect::<String>(),
        )
        .unwrap();
        crate::viewed_images::Sources::new(Some(home), &json!({"id":THREAD,"path":path}))
    }
    fn image_refs(events: &[SessionEvent]) -> Vec<String> {
        events
            .iter()
            .filter_map(|event| match event {
                SessionEvent::ItemCompleted(item) if item.payload["tool"]["kind"] == "image" => {
                    Some(item.native_ref.clone())
                }
                _ => None,
            })
            .collect()
    }
    #[test]
    fn separated_view_images_never_read_a_runtime_file_and_a_late_result_keeps_its_original_turn() {
        use base64::Engine as _;
        let mut rig = Rig::new();
        rig.mapper = rig.mapper.with_external_images(true);
        rig.begin();
        let wrong = b"an unrelated provider-runtime file";
        let path = rig._dir.path().join("native-view.png");
        std::fs::write(&path, wrong).unwrap();
        let parent = rig.item_completed(json!({"type":"imageView","id":"view","path":path}));
        assert!(image_refs(&parent).is_empty());
        assert!(parent.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.native_ref=="view" && item.payload["tool"]["kind"]=="other")),"the native tool completes without waiting for byte retention");
        assert!(
            !rig.outputs
                .directory()
                .join(Hash::of(wrong).to_string())
                .exists()
        );
        let keys = rig.mapper.pending_view_keys(THREAD, TURN);
        assert_eq!(keys.len(), 1);
        let mut source = native_view_source(&rig, "view");
        let prepared = source.prepare(&keys, &rig.outputs);
        rig.mapper.expect_turn(id(10));
        rig.feed(
            "turn/started",
            json!({"threadId":THREAD,"turn":{"id":"turn-next"}}),
        );
        let images = rig.mapper.complete_view_results(prepared);
        assert_eq!(image_refs(&images), ["image-result:view:0"]);
        assert!(images.iter().any(|event|matches!(event,SessionEvent::ItemStarted(item)
            if item.turn_id==id(9) && item.stream==MAIN_STREAM && item.parent_native_ref.as_deref()==Some("view"))));
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(IMAGE_PIXEL)
            .unwrap();
        let kept = images
            .iter()
            .find_map(|event| match event {
                SessionEvent::ItemCompleted(item) if item.payload["tool"]["kind"] == "image" => {
                    Some(&item.payload)
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(kept["tool"]["blob"], Hash::of(&bytes).to_string());
        assert_eq!(kept["tool"]["name"], "native-view.png");
        assert_eq!(
            std::fs::read(rig.outputs.directory().join(Hash::of(&bytes).to_string())).unwrap(),
            bytes
        );
        assert!(kept["raw"]["output"]["blob"].is_string());
        assert!(!kept.to_string().contains(IMAGE_PIXEL));
        assert!(rig.mapper.complete_view_results(BTreeMap::new()).is_empty());
        assert!(rig.mapper.pending_view_keys(THREAD, TURN).is_empty());
    }
    #[test]
    fn separated_view_replay_uses_the_same_native_result_refs_and_missing_source_is_explicit() {
        let mut rig = Rig::new();
        rig.mapper = rig.mapper.with_external_images(true);
        rig.begin();
        rig.item_completed(
            json!({"type":"imageView","id":"view","path":"/not-on-the-runtime/native-view.png"}),
        );
        let keys = rig.mapper.pending_view_keys(THREAD, TURN);
        let mut source = native_view_source(&rig, "view");
        let live = rig
            .mapper
            .complete_view_results(source.prepare(&keys, &rig.outputs));
        let turns = [
            json!({"id":TURN,"status":"completed","startedAt":1791716400_i64,"completedAt":1791716401_i64,
            "items":[{"type":"imageView","id":"view","path":"/not-on-the-runtime/native-view.png"}]}),
        ];
        let prepared = source.prepare(
            &crate::viewed_images::page_keys(THREAD, &turns),
            &rig.outputs,
        );
        let mut replay = Replay::new(rig.mapper.config.clone()).with_external_images(true);
        replay.install_view_results(prepared);
        let ctx = Context {
            clock: &rig.clock,
            outputs: &rig.outputs,
            windows: None,
        };
        let historical = replay.page(&turns, &ctx, |_| id(9));
        assert_eq!(image_refs(&historical), image_refs(&live));
        let mut missing = Rig::new();
        missing.mapper = missing.mapper.with_external_images(true);
        missing.begin();
        missing
            .item_completed(json!({"type":"imageView","id":"missing","path":"/unknown/pixel.png"}));
        let keys = missing.mapper.pending_view_keys(THREAD, TURN);
        let failed = missing.mapper.complete_view_results(
            crate::viewed_images::Sources::default().prepare(&keys, &missing.outputs),
        );
        assert!(image_refs(&failed).is_empty());
        assert!(failed.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.payload["code"]=="image_result_unavailable" && item.status==ItemStatus::Failed)));
        let done = missing.end("completed", Json::Null);
        assert!(done.iter().any(|event|matches!(event,SessionEvent::TurnCompleted(turn) if turn.status==TurnOutcome::Completed)));
    }
    fn native_native_source(
        rig: &Rig,
        turn: &str,
        model: Option<&str>,
        outputs: &[(&str, Json)],
    ) -> crate::viewed_images::Sources {
        let home = rig._dir.path().join("native-web-home");
        let path = home.join(format!(
            "sessions/2026/10/11/rollout-2026-10-11T10-00-00-{THREAD}.jsonl"
        ));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut context = json!({"type":"turn_context","payload":{"turn_id":turn}});
        if let Some(model) = model {
            context["payload"]["model"] = json!(model);
        }
        let mut rows = vec![
            json!({"type":"session_meta","payload":{"id":THREAD}}),
            context,
        ];
        rows.extend(outputs.iter().map(|(call, output)| {
            json!({"type":"response_item","payload":{
            "type":"function_call_output","call_id":call,"output":output}})
        }));
        std::fs::write(
            &path,
            rows.iter()
                .map(|row| format!("{row}\n"))
                .collect::<String>(),
        )
        .unwrap();
        crate::viewed_images::Sources::new(Some(home), &json!({"id":THREAD,"path":path}))
            .with_web_version("0.167.2")
    }
    fn prove_web(rig: &mut Rig, source: &mut crate::viewed_images::Sources) -> Vec<SessionEvent> {
        let pending = rig.mapper.pending_web_results(THREAD, TURN);
        let keys: Vec<_> = pending.keys().cloned().collect();
        let prepared = crate::native_web::checked_results(source, &keys, &pending, &rig.outputs);
        rig.mapper.complete_web_results(prepared)
    }
    fn web_counts(events: &[SessionEvent]) -> BTreeMap<(String, String), i64> {
        events
            .iter()
            .filter_map(|event| match event {
                SessionEvent::UsageUpdated(usage) => usage.report.as_ref(),
                _ => None,
            })
            .flat_map(|report| {
                report.models.iter().flat_map(|model| {
                    model
                        .counts
                        .iter()
                        .map(|(kind, count)| ((model.model.clone(), kind.clone()), *count))
                })
            })
            .collect()
    }
    #[test]
    fn turn_diff_snapshots_replace_the_changed_files_without_inventing_a_tool_call() {
        let mut rig = Rig::new();
        rig.begin();
        let diff = "diff --git a/src/main.rs b/src/main.rs\n--- a/src/main.rs\n+++ b/src/main.rs\n@@ -1 +1 @@\n-old\n+new\n";
        let params = json!({"threadId":THREAD,"turnId":TURN,"diff":diff});
        let events = rig.feed("turn/diff/updated", params.clone());
        let completed = events
            .iter()
            .find_map(|event| match event {
                SessionEvent::ItemCompleted(item)
                    if item.payload["data"]["change"] == "turn_diff" =>
                {
                    Some(item.clone())
                }
                _ => None,
            })
            .expect("the turn diff feeds the changed files");
        assert_eq!(
            completed.payload["data"]["value"]["changes"][0]["path"],
            "src/main.rs"
        );
        assert_eq!(completed.payload["data"]["value"]["changes"][0]["added"], 1);
        assert!(!events.iter().any(|event| matches!(event, SessionEvent::ItemStarted(item) if matches!(&item.content, ItemContent::ToolCall(_)))));
        assert!(rig.feed("turn/diff/updated", params).is_empty());
        let unreadable = rig.feed(
            "turn/diff/updated",
            json!({"threadId":THREAD,"turnId":TURN,"diff":"an unsupported patch format"}),
        );
        assert!(
            unreadable
                .iter()
                .any(|event| matches!(event, SessionEvent::ItemCompleted(item)
            if item.payload["data"]["change"] == "turn_diff_unavailable"
                && item.payload["data"]["value"]["reason"] == "format_unknown"))
        );
        assert_eq!(rig.mapper.turn_diffs[THREAD].1, Hash::of(diff.as_bytes()));
        let cleared = rig.feed(
            "turn/diff/updated",
            json!({"threadId":THREAD,"turnId":TURN,"diff":""}),
        );
        assert!(cleared.iter().any(|event| matches!(event, SessionEvent::ItemCompleted(item)
            if item.native_ref == completed.native_ref && item.payload["data"]["value"]["changes"] == json!([]))));
        assert!(
            rig.feed(
                "turn/diff/updated",
                json!({"threadId":THREAD,"turnId":"another-turn","diff":diff})
            )
            .is_empty()
        );
    }

    #[test]
    fn native_read_receipts_do_not_change_any_persons_unread_state_or_add_a_timeline_warning() {
        let mut rig = Rig::new();
        rig.begin();
        for first in [
            Json::Null,
            json!({"type":"threadStart"}),
            json!({"type":"turn","turnId":TURN}),
        ] {
            let events = rig.feed("thread/readState/changed", json!({"threadId":THREAD,"readState":{"firstUnread":first,"revision":"opaque-receipt"}}));
            assert!(events.is_empty());
        }
        assert!(rig.mapper.turn_in_progress());
    }

    #[test]
    fn the_same_native_warning_keeps_its_own_record_in_each_turn() {
        let mut rig = Rig::new();
        rig.begin();
        let warning = json!({"threadId":THREAD,"message":"The selected model changed."});
        let first = rig.feed("warning", warning.clone());
        rig.end("completed", Json::Null);
        rig.mapper.expect_turn(id(10));
        rig.feed(
            "turn/started",
            json!({"threadId":THREAD,"turn":{"id":"second-native-turn"}}),
        );
        let second = rig.feed("warning", warning);
        let report = |events: Vec<SessionEvent>, turn| {
            events.into_iter().find_map(|event| match event {
            SessionEvent::ItemStarted(item) if item.turn_id == turn && matches!(&item.content,
                ItemContent::Marker(MarkerPayload::HarnessChanged(data)) if data.change == "warning") => Some(item.native_ref),
            _ => None,
        }).unwrap()
        };
        assert_ne!(report(first, id(9)), report(second, id(10)));
    }

    #[test]
    fn a_native_runtime_warning_shows_its_words_without_failing_the_turn() {
        let mut rig = Rig::new();
        rig.begin();
        let message = "The selected model changed; continuing with the session model.";
        let events = rig.feed("warning", json!({"threadId":THREAD,"message":message}));
        assert!(events.iter().any(|event| matches!(event, SessionEvent::ItemCompleted(item)
            if item.payload["data"]["change"] == "warning" && item.payload["data"]["value"]["message"] == message
                && item.status == ItemStatus::Completed)));
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, SessionEvent::TurnCompleted(_)))
        );
        assert!(rig.mapper.turn_in_progress());
    }

    /// What the person sees of the notifications that Codex declares for a thread: none of them reaches the line
    /// "Unrecognized Codex event", which is for a notification that the pinned schema does not declare. Each is either
    /// shown as words or kept out of the conversation (its frame stays in the raw event log).
    #[test]
    fn no_notification_the_pinned_codex_schemas_declare_for_a_thread_is_shown_as_unrecognized() {
        let mut shown = Vec::new();
        let mut declared = 0;
        for version in ["0.167.0", "0.167.2"] {
            let path = format!(
                "{}/schema/{version}/app-server.schema.json",
                env!("CARGO_MANIFEST_DIR")
            );
            let schema: Json =
                serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
            let definitions = &schema["definitions"];
            for variant in definitions["ServerNotification"]["oneOf"]
                .as_array()
                .unwrap()
            {
                let method = variant["properties"]["method"]["enum"][0].as_str().unwrap();
                let reference = variant["properties"]["params"]["$ref"].as_str().unwrap();
                let params = reference
                    .trim_start_matches("#/definitions/")
                    .split('/')
                    .fold(definitions, |at, part| &at[part]);
                // Only a notification that names a thread reaches the mapper of a session, and the runtime answers
                // `serverRequest/resolved` itself, from the requests it holds.
                if params["properties"].get("threadId").is_none()
                    || method == "serverRequest/resolved"
                {
                    continue;
                }
                declared += 1;
                let mut rig = Rig::new();
                rig.begin();
                let events = rig.feed(
                    method,
                    json!({"threadId":THREAD,"turnId":TURN,"itemId":"item-1","message":"words for the person"}),
                );
                if serde_json::to_string(&events)
                    .unwrap()
                    .contains("unrecognized_event")
                {
                    shown.push(format!("{version} {method}"));
                }
            }
        }
        assert!(
            declared > 40,
            "the schemas declare their notifications: {declared}"
        );
        assert!(
            shown.is_empty(),
            "these reach the conversation as unrecognized: {shown:#?}"
        );
    }

    #[test]
    fn words_that_codex_addresses_to_the_person_are_shown_as_its_other_warnings_are() {
        for (method, extra) in [
            ("guardianWarning", json!({})),
            (
                "modelProvider/authRecoveryStarted",
                json!({"turnId":TURN,"provider":"openai"}),
            ),
            (
                "modelProvider/authRecoveryCompleted",
                json!({"turnId":TURN,"provider":"openai"}),
            ),
        ] {
            let mut rig = Rig::new();
            rig.begin();
            let message = format!("Codex says, through {method}, what the person should read.");
            let mut params = json!({"threadId":THREAD,"message":message});
            params
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            let events = rig.feed(method, params);
            assert!(
                events
                    .iter()
                    .any(|event| matches!(event, SessionEvent::ItemCompleted(item)
                    if item.payload["data"]["change"] == "warning"
                        && item.payload["data"]["value"]["message"] == message.as_str()
                        && item.status == ItemStatus::Completed)),
                "{method} is shown with its words: {events:#?}"
            );
            assert!(rig.mapper.turn_in_progress());
        }
    }

    #[test]
    fn what_codex_keeps_for_its_own_interface_stays_out_of_the_conversation() {
        let mut rig = Rig::new();
        rig.begin();
        for (method, params) in [
            ("thread/queue/changed", json!({"threadId":THREAD})),
            (
                "item/mcpToolCall/progress",
                json!({"threadId":THREAD,"turnId":TURN,"itemId":"call-1","message":"Indexed 40 of 100 files"}),
            ),
            (
                "item/commandExecution/terminalInteraction",
                json!({"threadId":THREAD,"turnId":TURN,"itemId":"cmd-1","processId":"7","stdin":"q\n"}),
            ),
            (
                "model/verification",
                json!({"threadId":THREAD,"turnId":TURN,"verifications":["trustedAccessForCyber"]}),
            ),
            (
                "thread/realtime/transcript/delta",
                json!({"threadId":THREAD,"role":"assistant","delta":"a spoken word"}),
            ),
        ] {
            assert!(
                rig.feed(method, params).is_empty(),
                "{method} adds nothing to the conversation"
            );
        }
        assert!(rig.mapper.turn_in_progress());
        // A notification that the schema does not declare is still counted, as before.
        let unknown = rig.feed("future/notification", json!({"threadId":THREAD}));
        assert!(matches!(&unknown[..], [SessionEvent::ItemCompleted(item)]
            if item.payload["data"]["change"] == "unrecognized_event"));
    }

    #[test]
    fn a_silent_web_action_closes_once_with_its_reason_and_a_late_result_can_still_finish_it() {
        let mut rig = Rig::new();
        rig.mapper = rig
            .mapper
            .with_native_web_results(true)
            .with_web_action_wait(std::time::Duration::from_secs(3));
        rig.begin();
        rig.item_started(
            json!({"type":"webSearch","id":"silent","action":{"type":"search","query":"question"}}),
        );
        rig.item_started(json!({"type":"commandExecution","id":"still-running","command":"work"}));
        rig.clock.advance(chrono::Duration::seconds(2));
        assert!(
            rig.mapper
                .expire_silent_web_actions(rig.clock.time())
                .is_empty()
        );
        rig.clock.advance(chrono::Duration::seconds(1));
        let expired = rig.mapper.expire_silent_web_actions(rig.clock.time());
        assert!(
            expired
                .iter()
                .any(|event| matches!(event, SessionEvent::ItemCompleted(item)
            if item.native_ref == "silent" && item.status == ItemStatus::Failed
                && item.payload["raw"]["is_error"] == true))
        );
        assert!(expired.iter().any(|event| matches!(event, SessionEvent::ItemStarted(item)
            if item.turn_id == id(9) && item.parent_native_ref.as_deref() == Some("silent")
                && matches!(&item.content, ItemContent::Error(error)
                    if error.code == "native_web_no_end" && error.details.as_ref().unwrap()["wait_secs"] == 3))));
        assert!(web_counts(&expired).is_empty());
        assert!(rig.mapper.turn_in_progress());
        assert!(rig.mapper.items.contains_key("still-running"));
        assert!(
            rig.mapper
                .expire_silent_web_actions(rig.clock.time())
                .is_empty()
        );
        let late = rig.item_completed(
            json!({"type":"webSearch","id":"silent","action":{"type":"search","query":"question"}}),
        );
        assert!(
            late.iter()
                .any(|event| matches!(event, SessionEvent::ItemCompleted(item)
            if item.native_ref == "silent" && item.status == ItemStatus::Completed
                && item.payload["raw"]["is_error"] == false))
        );
        let mut source = native_native_source(
            &rig,
            TURN,
            Some("source-model"),
            &[("silent", json!([{"type":"input_text","text":"returned"}]))],
        );
        assert_eq!(
            web_counts(&prove_web(&mut rig, &mut source)),
            BTreeMap::from([(("source-model".into(), "web_search".into()), 1)])
        );
    }

    #[test]
    fn a_turn_ending_does_not_erase_a_silent_web_actions_failure() {
        let mut rig = Rig::new();
        rig.mapper = rig
            .mapper
            .with_web_action_wait(std::time::Duration::from_secs(1));
        rig.begin();
        rig.item_started(json!({"type":"webSearch","id":"silent","action":{"type":"other"}}));
        rig.clock.advance(chrono::Duration::seconds(1));
        assert!(
            !rig.mapper
                .expire_silent_web_actions(rig.clock.time())
                .is_empty()
        );
        let ended = rig.end("completed", Json::Null);
        assert!(!ended.iter().any(|event| matches!(event, SessionEvent::ItemCompleted(item) if item.native_ref == "silent")));
        assert!(rig.mapper.items.is_empty());
    }

    #[test]
    fn a_web_action_finishes_at_its_own_end_and_missing_proof_does_not_turn_it_into_a_failure() {
        let mut rig = Rig::new();
        rig.mapper = rig.mapper.with_native_web_results(true);
        rig.begin();
        rig.item_started(json!({"type":"webSearch","id":"hosted","action":{"type":"other"}}));
        let ended = rig.item_completed(json!({"type":"webSearch","id":"hosted","action":{"type":"search","query":"a current announcement"}}));
        let completed = ended
            .iter()
            .find_map(|event| match event {
                SessionEvent::ItemCompleted(item) if item.native_ref == "hosted" => Some(item),
                _ => None,
            })
            .expect("the program's end closes the action before the turn ends");
        assert_eq!(completed.status, ItemStatus::Completed);
        assert_eq!(completed.payload["tool"]["query"], "a current announcement");
        assert_eq!(completed.payload["raw"]["is_error"], false);
        assert!(rig.mapper.turn_in_progress());
        assert!(web_counts(&ended).is_empty());

        let mut source = native_native_source(&rig, TURN, Some("source-model"), &[]);
        let checked = prove_web(&mut rig, &mut source);
        assert!(web_counts(&checked).is_empty());
        assert!(checked.iter().any(|event| matches!(event,
            SessionEvent::ItemCompleted(item) if item.payload["code"] == "native_web_action_unproven"
                && item.payload["details"]["reason"] == "native_result_not_found")));
        assert!(!checked.iter().any(|event| matches!(event,
            SessionEvent::ItemCompleted(item) if item.native_ref == "hosted"
                && (item.status != ItemStatus::Completed || item.payload["raw"]["is_error"] != false))));
        assert!(!checked.iter().any(|event| matches!(event,
            SessionEvent::ItemCompleted(item) if item.payload["code"] == "native_web_action_failed")));
    }

    #[test]
    fn a_web_action_keeps_its_reported_failure_or_cancellation_without_waiting_for_the_turn() {
        for (native, status) in [
            ("failed", ItemStatus::Failed),
            ("interrupted", ItemStatus::Cancelled),
        ] {
            let mut rig = Rig::new();
            rig.mapper = rig.mapper.with_native_web_results(true);
            rig.begin();
            let ended = rig.item_completed(json!({"type":"webSearch","id":"call","status":native,"action":{"type":"search","query":"question"}}));
            assert!(ended.iter().any(|event| matches!(event,
                SessionEvent::ItemCompleted(item) if item.native_ref == "call" && item.status == status)));
            let mut source = native_native_source(&rig, TURN, Some("source-model"), &[]);
            let checked = prove_web(&mut rig, &mut source);
            assert!(!checked.iter().any(|event| matches!(event,
                SessionEvent::ItemCompleted(item) if item.native_ref == "call" && item.status != status)));
        }
    }

    #[test]
    fn native_web_counts_only_proven_successes_and_page_actions_keep_their_own_counter() {
        let mut rig = Rig::new();
        rig.mapper = rig.mapper.with_native_web_results(true);
        rig.begin();
        let actions = [
            ("search", json!({"type":"search","query":"question"})),
            ("failed", json!({"type":"search","query":"not counted"})),
            ("missing", json!({"type":"search","query":"unproven"})),
            (
                "open",
                json!({"type":"openPage","url":"https://source.invalid/"}),
            ),
            (
                "find",
                json!({"type":"findInPage","url":"https://source.invalid/","pattern":"needle"}),
            ),
        ];
        for (id, action) in &actions {
            let ended=rig.item_completed(json!({"type":"webSearch","id":id,"query":"native detail","action":action,"results":[]}));
            assert!(ended.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.native_ref==*id && item.status == ItemStatus::Completed)),"the program's end closes the row independently of usage proof");
            assert!(web_counts(&ended).is_empty(), "an end is not usage proof");
        }
        assert!(
            rig.item_completed(
                json!({"type":"webSearch","id":"search","action":actions[0].1,"results":[]})
            )
            .is_empty(),
            "a repeated end keeps the first pending observation"
        );
        let ok = json!([{"type":"input_text","text":"No results is a successful response, not a citation count"}]);
        let mut source = native_native_source(
            &rig,
            TURN,
            Some("source-model"),
            &[
                ("search", ok.clone()),
                ("failed", json!("HTTP failure")),
                ("open", ok.clone()),
                ("find", ok),
            ],
        );
        let events = prove_web(&mut rig, &mut source);
        assert_eq!(
            web_counts(&events),
            BTreeMap::from([
                (("source-model".into(), "web_search".into()), 1),
                (("source-model".into(), "page_fetch".into()), 2)
            ])
        );
        for id in ["search", "open", "find"] {
            assert!(events.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.native_ref==id&&item.status==ItemStatus::Completed)));
        }
        assert!(events.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.native_ref=="failed"&&item.status==ItemStatus::Failed)));
        assert!(events.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.native_ref=="missing"&&item.status==ItemStatus::Completed)));
        for code in ["native_web_action_failed", "native_web_action_unproven"] {
            assert!(events.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.payload["code"]==code)));
        }
        assert!(
            events
                .iter()
                .filter_map(|event| match event {
                    SessionEvent::UsageUpdated(usage) => usage.report.as_ref(),
                    _ => None,
                })
                .flat_map(|report| &report.models)
                .all(|model| !model.tokens_reported),
            "capability proof cannot invent model token counts"
        );
        assert!(prove_web(&mut rig, &mut source).is_empty());
        assert!(rig.end("completed",Json::Null).iter().any(|event|matches!(event,SessionEvent::TurnCompleted(turn) if turn.status==TurnOutcome::Completed)));
    }
    #[test]
    fn unmatched_web_turns_models_and_late_ownership_never_borrow_another_turns_counter() {
        for (source_turn, model, version) in [
            ("another-turn", Some("source-model"), "0.167.2"),
            (TURN, None, "0.167.2"),
            (TURN, Some("source-model"), "0.166.9"),
        ] {
            let mut rig = Rig::new();
            rig.mapper = rig
                .mapper
                .with_native_web_results(true)
                .with_opened_model("chosen", Some("chosen"));
            rig.begin();
            rig.item_completed(json!({"type":"webSearch","id":"call","action":{"type":"search","query":"question"}}));
            let mut source = native_native_source(
                &rig,
                source_turn,
                model,
                &[("call", json!([{"type":"input_text","text":"ok"}]))],
            )
            .with_web_version(version);
            let events = prove_web(&mut rig, &mut source);
            assert!(web_counts(&events).is_empty());
            assert!(events.iter().any(|event|matches!(event,SessionEvent::ItemCompleted(item) if item.payload["code"]=="native_web_action_unproven")));
        }
        let mut rig = Rig::new();
        rig.mapper = rig.mapper.with_native_web_results(true);
        rig.begin();
        rig.item_completed(
            json!({"type":"webSearch","id":"late","action":{"type":"search","query":"earlier"}}),
        );
        let mut source = native_native_source(
            &rig,
            TURN,
            Some("source-model"),
            &[("late", json!([{"type":"input_text","text":"ok"}]))],
        );
        rig.mapper.expect_turn(id(10));
        rig.feed(
            "turn/started",
            json!({"threadId":THREAD,"turn":{"id":"next-native-turn"}}),
        );
        let events = prove_web(&mut rig, &mut source);
        assert!(web_counts(&events).is_empty());
        assert!(events.iter().any(|event|matches!(event,SessionEvent::ItemStarted(item) if item.turn_id==id(9)&&item.parent_native_ref.as_deref()==Some("late"))));
        assert!(rig.mapper.turn.as_ref().unwrap().native_counts.is_empty());
    }
    #[test]
    fn web_history_is_verified_for_display_without_rebilling_replay_or_adoption() {
        let mut rig = Rig::new();
        rig.mapper = rig.mapper.with_native_web_results(true);
        rig.begin();
        rig.item_completed(json!({"type":"webSearch","id":"call","action":{"type":"search","query":"question"},"results":[]}));
        let mut source = native_native_source(
            &rig,
            TURN,
            Some("historical-model"),
            &[("call", json!([{"type":"input_text","text":"ok"}]))],
        );
        let live = prove_web(&mut rig, &mut source);
        let turns = [
            json!({"id":TURN,"status":"completed","startedAt":1791716400_i64,"completedAt":1791716401_i64,
            "items":[{"type":"webSearch","id":"call","action":{"type":"search","query":"question"},"results":[]} ]}),
        ];
        let proofs = source.prepare_web_inputs(
            &crate::viewed_images::page_web_keys(THREAD, &turns),
            &crate::native_web::page_reported(THREAD, &turns),
            &rig.outputs,
        );
        let ctx = Context {
            clock: &rig.clock,
            outputs: &rig.outputs,
            windows: None,
        };
        let mut replay = Replay::new(rig.mapper.config.clone()).with_native_web_results();
        replay.install_web_results(proofs.clone());
        let historical = replay.page(&turns, &ctx, |_| id(9));
        assert!(
            web_counts(&historical).is_empty(),
            "resync is not another native bill"
        );
        let parent = |events: &[SessionEvent]| {
            events
                .iter()
                .find_map(|event| match event {
                    SessionEvent::ItemCompleted(item) if item.native_ref == "call" => {
                        Some(item.clone())
                    }
                    _ => None,
                })
                .unwrap()
        };
        let live_parent = parent(&live);
        let old_parent = parent(&historical);
        assert_eq!(live_parent.native_ref, old_parent.native_ref);
        assert_eq!(live_parent.status, old_parent.status);
        assert_eq!(live_parent.payload["tool"], old_parent.payload["tool"]);
        assert_eq!(live_parent.payload["raw"], old_parent.payload["raw"]);
        let mut record = Recorder::new(rig.mapper.config.clone(), false).with_native_web_results();
        record.install_web_results(proofs);
        record.page(&turns, &ctx, |_| id(9));
        assert!(record.finish().iter().flatten().any(|entry|matches!(entry,RecordedEntry::Item(item) if item.native_ref=="call"&&item.status==ItemStatus::Completed)));
    }
}
