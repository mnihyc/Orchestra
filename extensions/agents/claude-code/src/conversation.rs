//! One conversation: its process, its turn and the events it yields.
//!
//! Every open session is a task of its own that owns the session's process (when it has one), reads what the
//! process writes, and answers what the adapter asks of it, one thing at a time. That keeps every rule of a
//! turn in one place: a process is started when a turn needs it and ended when it is idle; the model, the
//! effort and the mode are brought up to date between turns; a permission request waits for a person; a
//! message added to a running turn is either taken in or taken back; and a process that dies takes its turn
//! with it, reported as a lost session, to be resumed by the next.
//!
//! A call into the task can be dropped by its caller at any moment (the link gives every call a deadline);
//! the task finishes what it was asked all the same, so that the session is never left half changed.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, PoisonError};

use orch_agent_contract::adapter::{AdapterError, EventSink};
use orch_agent_contract::credentials::CredentialNeed;
use orch_agent_contract::descriptor::ApprovalMode;
use orch_agent_contract::events::{
    ApprovalClosed, ContextCount, ContextFill, CredentialNeeded, HarnessRequestKind, ModelTokens,
    SessionEvent, SessionLost, TokenUsage, TurnStarted, UsageUpdated, turn_error,
};
use orch_agent_contract::flow;
use orch_agent_contract::requests::UsageRequest;
use orch_agent_contract::session::{
    ApprovalDecision, ProviderAccess, SessionSpec, ThreadId, TurnId, TurnStart, TurnSteer,
};
use orch_types::{Clock, Id, Json, Time};
use serde_json::json;
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use crate::approvals::PermissionAsk;
use crate::child_usage::{Heard, Settling};
use crate::config::{EXIT_GRACE, READY_TIMEOUT, STEER_ACK_WAIT};
use crate::events::{EventMapper, MapperSettings};
use crate::failure;
use crate::process::{ExitInfo, Launcher, ProcessEvent, Running, spawn};
use crate::provider::LOGIN_FILE;
use crate::sessions::{
    HarnessSetup, Launch, Origin, TurnSettings, launch_with_mcp, through_executor,
};
use crate::stream::{
    ControlOutcome, Frame, FrameKind, control_error, control_request, control_success, encode_line,
    text_block, user_message,
};
use crate::tools::ToolContext;

/// The credential the harness runs on, shared with the adapter that installs it.
pub type SharedToken = Arc<Mutex<Option<String>>>;

/// What the adapter can ask of a conversation.
#[derive(Debug)]
pub enum Command {
    /// Starts a turn: the text and the images are already the blocks of the message.
    StartTurn {
        /// The turn.
        turn: Box<TurnStart>,
        /// The content blocks of the message: the text, then the images.
        blocks: Vec<Json>,
        /// The answer.
        reply: oneshot::Sender<Result<(), AdapterError>>,
    },
    /// Adds to the running turn.
    Steer {
        /// What to add.
        steer: TurnSteer,
        /// The content blocks of the message.
        blocks: Vec<Json>,
        /// The answer.
        reply: oneshot::Sender<Result<(), AdapterError>>,
    },
    /// Stops the running turn.
    Interrupt {
        /// The turn.
        turn_id: TurnId,
        /// The answer.
        reply: oneshot::Sender<Result<(), AdapterError>>,
    },
    /// Answers a request of the harness.
    Resolve {
        /// The request.
        request_ref: String,
        /// What the person decided.
        decision: ApprovalDecision,
        /// The answer.
        reply: oneshot::Sender<Result<(), AdapterError>>,
    },
    /// The session is opened again with another setting: it takes effect with the next turn.
    Reconfigure {
        /// The session as it is now.
        spec: Box<SessionSpec>,
        /// The answer.
        reply: oneshot::Sender<()>,
    },
    /// The credential the harness runs on changed: the next turn starts a process that has it.
    CredentialChanged {
        /// The answer.
        reply: oneshot::Sender<()>,
    },
    /// Starts the process now, so that a fork holds the history of this moment.
    Warm {
        /// What the process is started with.
        turn: Box<TurnSettings>,
        /// The answer.
        reply: oneshot::Sender<Result<(), AdapterError>>,
    },
    /// The source metadata already observed, including loads during a warmed fork opening.
    InstructionSources {
        /// The answer, in native load order.
        reply: oneshot::Sender<Vec<orch_agent_contract::session::InstructionFile>>,
    },
    /// Has the harness count what fills the context with its vendor's counter: only between turns, in a
    /// process that runs. `None` where it cannot.
    CountContext {
        /// The answer.
        reply: oneshot::Sender<Option<ContextFill>>,
    },
    /// Whether this exact conversation has no running turn or pending steer.
    Quiescent {
        /// The answer is observed on the conversation's own command lane.
        reply: oneshot::Sender<bool>,
    },
    /// Lists only tasks this live conversation observed and owns.
    Background {
        /// The current owned native set.
        reply: oneshot::Sender<orch_agent_contract::background::NativeBackground>,
    },
    /// Ends an exact task/run through the existing native control channel.
    EndBackground {
        /// The opaque task/run identity from Background.
        id: String,
        /// The factual native outcome.
        reply: oneshot::Sender<orch_agent_contract::background::NativeBackgroundEnd>,
    },
    /// Ends the session.
    Close {
        /// The answer.
        reply: oneshot::Sender<()>,
    },
}

fn encoded_weight(value: &impl serde::Serialize) -> usize {
    serde_json::to_value(value)
        .map(|value| flow::json_weight(&value))
        .unwrap_or(usize::MAX)
}

fn background_command_id(task: &orch_agent_contract::background::BackgroundTask) -> String {
    json!([task.id, task.run_id]).to_string()
}

fn command_weight(command: &Command) -> usize {
    let blocks = |blocks: &Vec<Json>| {
        blocks
            .capacity()
            .saturating_mul(std::mem::size_of::<Json>())
            .saturating_add(
                blocks
                    .iter()
                    .map(flow::json_weight)
                    .fold(0usize, usize::saturating_add),
            )
    };
    std::mem::size_of::<Command>().saturating_add(match command {
        Command::StartTurn {
            turn,
            blocks: values,
            ..
        } => encoded_weight(turn).saturating_add(blocks(values)),
        Command::Steer {
            steer,
            blocks: values,
            ..
        } => encoded_weight(steer).saturating_add(blocks(values)),
        Command::Resolve {
            request_ref,
            decision,
            ..
        } => request_ref
            .capacity()
            .saturating_add(encoded_weight(decision)),
        Command::Reconfigure { spec, .. } => encoded_weight(spec),
        Command::EndBackground { id, .. } => id.capacity(),
        Command::Warm { turn, .. } => turn
            .model
            .capacity()
            .saturating_add(turn.effort.as_ref().map_or(0, String::capacity))
            .saturating_add(turn.cache_lifetimes.as_ref().map_or(0, |values| {
                values.iter().fold(
                    values
                        .capacity()
                        .saturating_mul(std::mem::size_of::<String>()),
                    |weight, value| weight.saturating_add(value.capacity()),
                )
            }))
            .saturating_add(flow::json_weight(&turn.params)),
        _ => 0,
    })
}

/// A handle on a conversation.
#[derive(Debug, Clone)]
pub struct ConversationHandle {
    sender: flow::Sender<Command>,
}

impl ConversationHandle {
    /// Asks and waits for the answer. A conversation that has ended answers that the session is gone.
    pub async fn ask<T>(
        &self,
        command: impl FnOnce(oneshot::Sender<T>) -> Command,
    ) -> Result<T, AdapterError> {
        let (reply, answer) = oneshot::channel();
        self.sender
            .send(command(reply))
            .await
            .map_err(|_| AdapterError::SessionNotFound("the session has ended".to_owned()))?;
        answer
            .await
            .map_err(|_| AdapterError::SessionNotFound("the session has ended".to_owned()))
    }

    /// Whether the conversation still runs.
    #[must_use]
    pub fn is_open(&self) -> bool {
        !self.sender.is_closed()
    }
}

/// What a conversation is made from.
pub struct Params {
    /// The thread.
    pub thread_id: ThreadId,
    /// The segment of the thread this session serves.
    pub segment_id: Id,
    /// The session.
    pub spec: SessionSpec,
    /// What fixes the harness.
    pub setup: Arc<HarnessSetup>,
    /// How processes are started.
    pub launcher: Arc<dyn Launcher>,
    /// Where events go.
    pub sink: EventSink,
    /// The clock.
    pub clock: Arc<dyn Clock>,
    /// The harness's id of the session.
    pub session_id: String,
    /// Where the first process takes the conversation from.
    pub origin: Origin,
    /// The credential the harness runs on, when it has one.
    pub token: SharedToken,
}

/// Starts the task of a conversation.
#[must_use]
pub fn start(params: Params) -> ConversationHandle {
    start_with(params, Arc::new(crate::child_usage::Files))
}

/// Starts the task of a conversation that reads the transcripts of sub-agents by `files`.
#[must_use]
pub fn start_with(
    params: Params,
    files: Arc<dyn crate::child_usage::Transcripts>,
) -> ConversationHandle {
    start_with_settler(params, files).0
}

/// As [`start_with`], and the handle of the conversation's settler of sub-agent requests too, so that a case can make
/// the settler fail and see what the conversation does without it. Nothing else calls it.
#[doc(hidden)]
#[must_use]
pub fn start_with_settler(
    params: Params,
    files: Arc<dyn crate::child_usage::Transcripts>,
) -> (ConversationHandle, Settling) {
    let (sender, receiver) = flow::channel(command_weight);
    let (process_tx, process_rx) = crate::process::event_channel();
    let mut mapper = EventMapper::new(
        MapperSettings {
            directory: params.spec.settings.directory.clone(),
            cwd: params.spec.settings.cwd.clone(),
            raw_events: params.spec.settings.raw_events,
        },
        Arc::clone(&params.clock),
    );
    mapper.set_output_capture_bytes(params.spec.settings.output_capture_bytes);
    mapper.set_retry_notice_attempt(params.setup.config.retry_notice_attempt);
    mapper.configure_native_counters(&params.spec.provider);
    if let Some(directory) = params.setup.outputs_directory() {
        mapper.set_image_outputs(directory);
    }
    mapper.set_native_session(&params.session_id);
    let windows = Arc::new(AtomicU64::new(0));
    mapper.share_windows(Arc::clone(&windows));
    let first_origin = params.origin.clone();
    // What a sub-agent made is settled from its transcript by a task of its own, so that no file is waited for here.
    let (settling, gates) = Settling::spawn_with(
        params.sink.clone(),
        params.thread_id,
        params.setup.files_home(),
        params.setup.config.child_usage_wait(),
        files,
    );
    let failing = settling.clone();
    let conversation = Conversation {
        physical_opening: params.spec.opening_id,
        params,
        mapper,
        settling,
        gates,
        gates_closed: false,
        windows,
        main_rows: HashMap::new(),
        next_gate: 0,
        outbox: Mutex::new(Outbox::default()),
        process: None,
        process_tx,
        process_rx,
        generation: 0,
        retiring: std::collections::HashSet::new(),
        first_origin,
        materialized: false,
        turn: None,
        last_turn_id: None,
        native_wake_wait: None,
        consumed_background: std::collections::HashSet::new(),
        silent_native: None,
        unadmitted_reply: UnadmittedReply::default(),
        live: None,
        live_reviewer: None,
        needs_restart: false,
        requests: HashMap::new(),
        context_asks: HashMap::new(),
        settings_ask: None,
        asks: HashMap::new(),
        steers: HashMap::new(),
        request_counter: 0,
        idle_since: None,
        last_exit: None,
        heard_at: Instant::now(),
        retrying_since: None,
        stop_asked: None,
        reported_permission_mode: None,
        plan_proceeded: None,
        plan_restore: None,
        instruction_sources: Vec::new(),
        read_at_start: None,
        reported_loads: std::collections::BTreeSet::new(),
    };
    tokio::spawn(conversation.run(receiver));
    (ConversationHandle { sender }, failing)
}

/// The harness's permission mode for what a turn states: plan mode while it plans, otherwise the mode of the
/// approval mode.
fn mode_of(settings: &TurnSettings) -> &'static str {
    if settings.plan {
        crate::approvals::PLAN_MODE
    } else {
        crate::approvals::permission_mode(settings.approval_mode)
    }
}

struct ActiveTurn {
    turn_id: TurnId,
}

/// A request for what fills the context that waits for its answer.
struct ContextAsk {
    /// Counted by the vendor's counter (`full`), or estimated by the harness (`summary`).
    count: ContextCount,
    /// Whoever waits for it; nobody for the breakdown asked at the end of a turn.
    reply: Option<oneshot::Sender<Option<ContextFill>>>,
}

struct PendingSteer {
    reply: Option<oneshot::Sender<Result<(), AdapterError>>>,
    deadline: Instant,
}

#[derive(Debug)]
struct NativeWakeWait {
    token: String,
    origins: Vec<TurnId>,
    task_ids: Vec<String>,
    frames: Vec<String>,
    bytes: usize,
}

#[derive(Clone, Copy)]
struct SilentNative {
    origin: TurnId,
    /// The actual native notice UUID namespaces calls that happen after the owning turn ended.
    notice: Option<Id>,
}

/// An idle reply awaiting the result's exact stopped-run provenance.
#[derive(Default)]
struct UnadmittedReply {
    frames: Vec<(Frame, Time)>,
    bytes: usize,
    rejected: bool,
}

impl UnadmittedReply {
    fn reject(&mut self) {
        *self = Self {
            rejected: true,
            ..Self::default()
        };
    }

    fn push(&mut self, frame: &Frame, bytes: usize, arrived: Time) {
        if self.rejected {
            return;
        }
        if self.bytes.saturating_add(bytes) > crate::config::FRAME_MAX_BYTES {
            self.reject();
            return;
        }
        self.bytes += bytes;
        self.frames.push((frame.clone(), arrived));
    }
}

/// How many things may wait in the outbox before the conversation stops reading the program: what the sink's own
/// lane holds. While a gate is shut nothing is sent, and the program is slowed as a slow sink would slow it.
const OUTBOX_MAX: usize = flow::QUEUE_ITEMS;

/// The physical producer at the time an observation enters the outbox.
#[derive(Clone, Copy)]
struct Source {
    opening_id: Id,
    segment_id: Id,
}

/// What waits to go to the host, in the order it happened.
enum Out {
    /// An event of the session, with the segment it was made in.
    Event(Source, Box<SessionEvent>),
    /// A request report: the segment, the turn and the request.
    Request(Source, TurnId, Box<UsageRequest>),
    /// The use of a turn that ends, with the window of totals its result closed, and what the rows of the main
    /// conversation's own requests of the turn, reported before the result, carry of that use (`MainRows::carried`: the
    /// requests that ended with their stop reason in full, the others as far as the result's own tally of the main
    /// conversation leaves room). When it goes out, which is after the reports of the requests named for the window, it
    /// states the figure that and the sub-agents' requests named for the window carry of it, and what the requests of
    /// other turns' sub-agents added to the totals in that window is left out of it: the engine closes a turn as its use
    /// less the stated figure, and counts the rows whenever they come.
    Usage(Source, Box<UsageUpdated>, u64, TokenUsage),
    /// The gate holds a turn's use, up to the configured wait, until the figures of the rows inside that use are final,
    /// so that the stated figure and the rows agree. Only the settler opens it.
    Gate(u64),
}

#[derive(Default)]
struct Outbox {
    queue: VecDeque<Out>,
    /// The gates the settler has opened that the queue has not yet passed.
    open: HashSet<u64>,
    /// The settler is gone: nothing waits for it.
    abandoned: bool,
    /// The use of the last turns that ended, as it went out: with what other turns' sub-agents added left out, and
    /// with the figure its own rows carry of it.
    sent: VecDeque<Sent>,
}

/// The figures of the main conversation's own requests a turn has reported: each request once, as its first final
/// report said it (the engine keeps the first final report of a request). The requests that ended with their stop
/// reason (`done`) are kept apart from the others (a stop cut them off, or their stream was lost, or a failing result
/// closed them): the program's totals hold the first for certain, and the others as the cause decides.
#[derive(Default)]
struct MainRows {
    seen: HashSet<String>,
    done: TokenUsage,
    others: TokenUsage,
}

impl MainRows {
    fn add(&mut self, request: &UsageRequest) {
        // A report the engine refuses (`UsageRequest::check`, which the engine asks of every report it is given) is
        // not counted by it, so its figure is not carried by the use's statement either: the use would hold what no row
        // counts, and the turn's remainder must keep it.
        if request.subagent
            || EventMapper::is_notice_request(&request.id)
            || request.outcome.is_none()
            || request.tokens.is_empty()
            || request.check().is_err()
            || !self.seen.insert(request.id.clone())
        {
            return;
        }
        let figures = request.tokens.usage();
        if request
            .outcome
            .as_ref()
            .map(orch_agent_contract::requests::RequestOutcome::code)
            == Some("done")
        {
            self.done = self.done.plus(figures);
        } else {
            self.others = self.others.plus(figures);
        }
    }

    /// What the use's statement carries of these rows, given the main conversation's own tally in the result (`usage`),
    /// which is all the use holds of the main conversation: the requests that ended with their stop reason in full (the
    /// program adds a request to its totals when its message ends, so these are in the use, whatever the tally says of
    /// them), and of the others no more than is left of the tally, since the totals hold such a request only in part or
    /// not at all, as the cause decides (measured on the pinned program: a stop, a stream lost and retried).
    fn carried(&self, tally: Option<TokenUsage>) -> TokenUsage {
        match tally {
            Some(tally) => self.done.plus(crate::events::within(
                self.others,
                crate::events::less(tally, self.done),
            )),
            None => self.done.plus(self.others),
        }
    }
}

/// The use of a turn as it went out.
struct Sent {
    turn: TurnId,
    used: TokenUsage,
    models: Vec<ModelTokens>,
    carried: Option<TokenUsage>,
}

/// How many turns' use is remembered, to be said again as it was.
const SENT_USES_MAX: usize = 16;

impl Outbox {
    /// Remembers the use of a turn as it goes out.
    fn remember(&mut self, usage: &UsageUpdated) {
        self.sent.retain(|sent| sent.turn != usage.turn_id);
        let models = usage
            .report
            .as_ref()
            .map(|report| report.models.clone())
            .unwrap_or_default();
        self.sent.push_back(Sent {
            turn: usage.turn_id,
            used: usage.turn,
            models,
            carried: usage
                .report
                .as_ref()
                .and_then(|report| report.carried_by_rows),
        });
        while self.sent.len() > SENT_USES_MAX {
            self.sent.pop_front();
        }
    }

    /// A report of use that comes after the turn's own (the breakdown of the context, a notice of the harness's own
    /// turn) is made from what the mapper kept, which still holds what other turns' sub-agents added: the figure of
    /// the turn, and what its rows carry of it, are the ones that went out, wherever it is said from, since the engine
    /// keeps what it heard last. A report that holds only quantities (`counters_only`) says nothing of the turn's use,
    /// and is left as it is.
    fn as_sent(&self, event: &mut SessionEvent) {
        let SessionEvent::UsageUpdated(usage) = event else {
            return;
        };
        if usage
            .report
            .as_ref()
            .is_some_and(|report| report.counters_only)
        {
            return;
        }
        let Some(sent) = self.sent.iter().find(|sent| sent.turn == usage.turn_id) else {
            return;
        };
        usage.turn = sent.used;
        if let Some(report) = usage.report.as_mut() {
            report.carried_by_rows = sent.carried;
            if !report.models.is_empty() && !sent.models.is_empty() {
                report.models.clone_from(&sent.models);
            }
        }
    }
}

/// Whether an event asks a person or the engine for an answer, or takes such a question back. Such an event is never
/// held behind a gate: the program waits for the answer, and the engine would answer what the adapter has already
/// let go (a question taken back when its turn ended) if it learnt of that late.
fn asks(event: &SessionEvent) -> bool {
    matches!(
        event,
        SessionEvent::ApprovalRequested(_)
            | SessionEvent::ApprovalClosed(_)
            | SessionEvent::CredentialNeeded(_)
            | SessionEvent::OrchToolCall(_)
    )
}

impl Outbox {
    /// What goes out next: what is first in the queue, unless it is a gate that is not open; then only what asks
    /// (or takes an ask back) goes out, in its order, and the rest waits.
    fn next(&mut self) -> Option<Out> {
        let held = !self.abandoned
            && matches!(self.queue.front(), Some(Out::Gate(gate)) if !self.open.contains(gate));
        if held {
            let at = self
                .queue
                .iter()
                .position(|out| matches!(out, Out::Event(_, event) if asks(event)))?;
            // The call a question names is shown before the question, if its start waits behind the gate too.
            let named = match self.queue.get(at) {
                Some(Out::Event(_, event)) => match &**event {
                    SessionEvent::ApprovalRequested(requested) => requested
                        .request
                        .detail
                        .native_item_ref()
                        .map(str::to_owned),
                    _ => None,
                },
                _ => None,
            };
            if let Some(named) = named
                && let Some(item) = self.queue.iter().take(at).position(|out| {
                    matches!(out, Out::Event(_, event)
                        if matches!(&**event, SessionEvent::ItemStarted(started) if started.native_ref == named))
                })
            {
                return self.queue.remove(item);
            }
            return self.queue.remove(at);
        }
        let out = self.queue.pop_front()?;
        if let Out::Gate(gate) = &out {
            self.open.remove(gate);
        }
        Some(out)
    }

    /// Whether the conversation may go on reading the program: what waits is less than the sink's lane holds.
    fn has_room(&self) -> bool {
        self.queue.len() < OUTBOX_MAX
    }
}

struct Conversation {
    params: Params,
    mapper: EventMapper,
    /// How the requests of sub-agents are handed to the task that settles them.
    settling: Settling,
    /// The gates that task has opened.
    gates: mpsc::UnboundedReceiver<u64>,
    gates_closed: bool,
    /// The numbers of the windows of totals, which no mapper of this conversation uses twice.
    windows: Arc<AtomicU64>,
    /// What the main conversation's own requests of the turns under way have reported so far, by turn: the figures
    /// of the rows the turn's use holds (a request that ended before the turn's result is in the use that result
    /// reports, and its figure is final).
    main_rows: HashMap<TurnId, MainRows>,
    next_gate: u64,
    outbox: Mutex<Outbox>,
    process: Option<Running>,
    /// Captured by this native process generation, independently of a later logical reconfiguration.
    physical_opening: Id,
    process_tx: flow::Sender<(u64, ProcessEvent)>,
    process_rx: flow::Receiver<(u64, ProcessEvent)>,
    generation: u64,
    /// Native generations whose quiet shutdown has not reported its actual exit.
    retiring: std::collections::HashSet<u64>,
    /// Where the conversation comes from until a message has made it exist in the harness's home.
    first_origin: Origin,
    materialized: bool,
    turn: Option<ActiveTurn>,
    last_turn_id: Option<TurnId>,
    native_wake_wait: Option<NativeWakeWait>,
    consumed_background: std::collections::HashSet<String>,
    silent_native: Option<SilentNative>,
    unadmitted_reply: UnadmittedReply,
    live: Option<TurnSettings>,
    /// Declaration for the process that actually emitted native review facts.
    live_reviewer: Option<orch_agent_contract::review::ApprovalReviewer>,
    needs_restart: bool,
    /// The tool use of a plan a person proceeded with, until its result shows that plan mode was left.
    plan_proceeded: Option<String>,
    /// The request that puts the thread's approval mode back after a proceeded plan.
    plan_restore: Option<String>,
    requests: HashMap<String, oneshot::Sender<ControlOutcome>>,
    /// Requests for what fills the context, by their id.
    context_asks: HashMap<String, ContextAsk>,
    /// A native read-back is owned by its requesting boundary, never a later reserved turn.
    settings_ask: Option<(String, Option<TurnId>, Instant)>,
    asks: HashMap<String, PermissionAsk>,
    steers: HashMap<String, PendingSteer>,
    request_counter: u64,
    idle_since: Option<Instant>,
    last_exit: Option<String>,
    /// When the process last wrote a line.
    heard_at: Instant,
    /// Since when the harness has been announcing that it tries again, with nothing else between.
    retrying_since: Option<Instant>,
    /// When the running turn was first asked to stop: the profile's stop grace counts from then.
    stop_asked: Option<Instant>,
    /// The native permission mode confirmed by this process's system/init.
    reported_permission_mode: Option<String>,
    instruction_sources: Vec<orch_agent_contract::session::InstructionFile>,
    /// What the running process read of the directory's own files when it started, as far as a stamp can tell
    /// ([`crate::directory_files`]); none where no whole stamp could be taken.
    read_at_start: Option<crate::directory_files::DirectoryFiles>,
    /// The files a process of this conversation said it loaded: imports and nested files that no rule names.
    reported_loads: std::collections::BTreeSet<std::path::PathBuf>,
}

/// Whether two sessions are given the same skills in the same directory, in whatever order they are named. The
/// process takes the directory as a plugin when it starts: one that is given, taken away or laid out elsewhere
/// needs a new process, and what changes inside it is for [`crate::directory_files`] to see.
fn same_skills(
    one: Option<&orch_agent_contract::session::SessionSkills>,
    other: Option<&orch_agent_contract::session::SessionSkills>,
) -> bool {
    match (one, other) {
        (None, None) => true,
        (Some(one), Some(other)) => {
            one.dir == other.dir
                && one.names.iter().collect::<std::collections::BTreeSet<_>>()
                    == other
                        .names
                        .iter()
                        .collect::<std::collections::BTreeSet<_>>()
        }
        _ => false,
    }
}

impl Conversation {
    /// Whether a file the running process read when it started has changed since, as far as a stamp can tell.
    /// Where no stamp could be taken, then or now, it is taken to have: the process is restarted as it always was.
    fn directory_files_changed(&self) -> bool {
        let now = crate::directory_files::DirectoryFiles::now(
            &self.params.setup,
            &self.params.spec,
            &self.reported_loads,
        );
        match (&self.read_at_start, now) {
            (Some(then), Some(now)) => then.changed_by(&now),
            _ => true,
        }
    }

    fn background_busy(&self) -> bool {
        self.mapper.background_running()
            || self.native_wake_wait.is_some()
            || self.silent_native.is_some()
            || self.mapper.background_tasks().iter().any(|task| {
                task.state.wakes()
                    && !self
                        .consumed_background
                        .contains(&json!([task.id, task.run_id]).to_string())
            })
    }

    async fn run(mut self, mut commands: flow::Receiver<Command>) {
        loop {
            let wake = self.next_wake();
            let reading = self.lock_outbox().has_room();
            tokio::select! {
                command = commands.recv() => match command {
                    Some(command) => {
                        if self.handle(command).await {
                            break;
                        }
                    }
                    None => {
                        self.shutdown().await;
                        break;
                    }
                },
                event = self.process_rx.recv(), if reading => {
                    if let Some((generation, event)) = event {
                        self.on_process_event(generation, event).await;
                    }
                }
                gate = self.gates.recv(), if !self.gates_closed => match gate {
                    Some(gate) => {
                        self.lock_outbox().open.insert(gate);
                        self.drain().await;
                    }
                    None => {
                        self.gates_closed = true;
                        self.lock_outbox().abandoned = true;
                        self.drain().await;
                    }
                },
                () = sleep_until(wake) => self.on_timer().await,
                () = self.params.sink.closed() => {
                    if let Some(mut process) = self.process.take() { process.kill(); }
                    break;
                },
            }
        }
        self.flush().await;
    }

    /// What waits behind a gate goes out when the settler opens the gate (it reports what the sub-agents of the
    /// turn made, within the one budget of [`crate::child_usage`], and then opens it), or when the settler is gone.
    async fn flush(&mut self) {
        loop {
            self.drain().await;
            if self.params.sink.is_closed() || self.lock_outbox().queue.is_empty() {
                return;
            }
            match self.gates.recv().await {
                Some(gate) => {
                    self.lock_outbox().open.insert(gate);
                }
                None => {
                    self.gates_closed = true;
                    self.lock_outbox().abandoned = true;
                }
            }
        }
    }

    /// The nearest moment something is due: an idle process to end, or a steer to answer.
    fn next_wake(&self) -> Option<Instant> {
        let idle = self.process.as_ref().and_then(|_| {
            self.idle_since.and_then(|since| {
                self.params
                    .setup
                    .config
                    .idle_exit()
                    .filter(|_| through_executor(&self.params.spec) && !self.background_busy())
                    .map(|after| since + after)
            })
        });
        let steer = self
            .steers
            .values()
            .filter(|steer| steer.reply.is_some())
            .map(|steer| steer.deadline)
            .min();
        let settings = self
            .settings_ask
            .as_ref()
            .map(|(_, _, at)| *at + READY_TIMEOUT);
        [
            idle,
            steer,
            self.impatience_due(),
            self.stop_due(),
            settings,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// The moment a turn that was asked to stop runs out of the grace the profile gives it, if it was asked and one
    /// is given: its process is then ended and the turn with it.
    fn stop_due(&self) -> Option<Instant> {
        self.turn.as_ref()?;
        self.process.as_ref()?;
        let grace = self.params.setup.config.stop_grace()?;
        self.stop_asked.map(|asked| asked + grace)
    }

    /// The moment a turn runs out of the patience it is given, if one does: it has heard nothing for too long
    /// while the harness waits for the model alone, or the harness has gone on trying again for too long.
    fn impatience_due(&self) -> Option<Instant> {
        self.turn.as_ref()?;
        self.process.as_ref()?;
        let config = &self.params.setup.config;
        let silent = config
            .silence()
            .filter(|_| self.asks.is_empty() && !self.mapper.waiting_on_a_tool())
            .map(|after| self.heard_at + after);
        let trying = config
            .retry_patience()
            .zip(self.retrying_since)
            .map(|(after, since)| since + after);
        [silent, trying].into_iter().flatten().min()
    }

    async fn on_timer(&mut self) {
        let now = Instant::now();
        if self
            .settings_ask
            .as_ref()
            .is_some_and(|(_, _, at)| *at + READY_TIMEOUT <= now)
            && let Some((request, turn, _)) = self.settings_ask.take()
        {
            self.emit_all(self.mapper.native_settings_unavailable(&request, turn))
                .await;
        }
        for steer in self.steers.values_mut() {
            if steer.deadline <= now
                && let Some(reply) = steer.reply.take()
            {
                let _ = reply.send(Ok(()));
            }
        }
        if self.stop_due().is_some_and(|due| due <= now) {
            self.end_after_stop(now).await;
        }
        if self.impatience_due().is_some_and(|due| due <= now) {
            self.give_up_on_the_harness(now).await;
            return;
        }
        let idle_due = self.turn.is_none()
            && self.idle_since.is_some_and(|since| {
                self.params
                    .setup
                    .config
                    .idle_exit()
                    .is_some_and(|after| since + after <= now)
            });
        if idle_due && through_executor(&self.params.spec) && !self.background_busy() {
            self.stop_process_quietly();
        }
    }

    fn lock_outbox(&self) -> std::sync::MutexGuard<'_, Outbox> {
        self.outbox.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn put(&self, out: Out) {
        self.lock_outbox().queue.push_back(out);
    }

    /// Sends what is first in the outbox, up to a gate that is not open yet.
    async fn drain(&self) {
        loop {
            let next = self.lock_outbox().next();
            match next {
                None => return,
                Some(Out::Gate(..)) => {}
                Some(Out::Usage(source, mut usage, window, main)) => {
                    let carried = self.settling.take_window(window, usage.turn_id);
                    crate::child_usage::leave_out(&mut usage, &carried.others);
                    if let Some(report) = usage.report.as_mut() {
                        report.carried_by_rows = Some(carried.own.plus(main));
                    }
                    self.lock_outbox().remember(&usage);
                    self.send_event(source, SessionEvent::UsageUpdated(*usage))
                        .await;
                }
                Some(Out::Event(source, mut event)) => {
                    self.lock_outbox().as_sent(&mut event);
                    self.send_event(source, *event).await;
                }
                Some(Out::Request(source, turn, request)) => {
                    let _ = self
                        .params
                        .sink
                        .for_opening(source.opening_id)
                        .request(self.params.thread_id, source.segment_id, turn, *request)
                        .await;
                }
            }
        }
    }

    async fn send_event(&self, source: Source, event: SessionEvent) {
        if self
            .params
            .sink
            .for_opening(source.opening_id)
            .session(self.params.thread_id, source.segment_id, event)
            .await
            .is_err()
            && let Some(kill) = self.process.as_ref().and_then(Running::kill_handle)
        {
            kill.notify_one();
        }
    }

    fn source(&self, segment_id: Id) -> Source {
        Source {
            opening_id: self.physical_opening,
            segment_id,
        }
    }

    async fn emit(&self, event: SessionEvent) {
        self.put(Out::Event(
            self.source(self.params.spec.settings.segment_id),
            Box::new(event),
        ));
        self.drain().await;
    }

    /// Hands what the mapper heard of sub-agents to the settler.
    fn hear_children(&mut self) {
        let segment = self.params.spec.settings.segment_id;
        for heard in self.mapper.take_child_heard() {
            match heard {
                Heard::Printed { turn, printed } => {
                    self.settling
                        .printed(self.physical_opening, segment, turn, *printed)
                }
                Heard::Placed(placement) => self.settling.placed(placement),
                Heard::Dropped(keys) => self.settling.dropped(keys),
            }
        }
    }

    /// A turn whose result closed `window` is complete: its use goes out after the reports of the requests named for the
    /// window, and so does its completion.
    fn end_turn(&mut self, window: Option<u64>) {
        let Some(window) = window.filter(|_| self.settling.owes()) else {
            return;
        };
        let gate = self.next_gate;
        self.next_gate += 1;
        self.put(Out::Gate(gate));
        self.settling.gate(window, gate);
    }

    async fn emit_all(&mut self, events: Vec<SessionEvent>) {
        self.hear_children();
        let segment = self.params.spec.settings.segment_id;
        let window = self.mapper.take_usage_window();
        let main_use = self.mapper.take_main_use();
        let mut requests = Some(self.mapper.take_requests());
        // The gate of a turn that ends goes before its use, where there is one: the use is made up when the reports
        // are in.
        let mut gates: HashMap<usize, TurnId> = HashMap::new();
        for (at, event) in events.iter().enumerate() {
            if let SessionEvent::TurnCompleted(end) = event {
                let usage = events[..at].iter().position(|before| {
                    matches!(before, SessionEvent::UsageUpdated(usage) if usage.turn_id == end.turn_id)
                });
                gates.insert(usage.unwrap_or(at), end.turn_id);
            }
        }
        let ending: HashSet<TurnId> = gates.values().copied().collect();
        for (at, event) in events.into_iter().enumerate() {
            if gates.contains_key(&at) {
                for (turn, request) in requests.take().unwrap_or_default() {
                    self.put_request(segment, turn, request);
                }
                self.end_turn(window);
            }
            match event {
                SessionEvent::UsageUpdated(usage)
                    if window.is_some() && ending.contains(&usage.turn_id) =>
                {
                    // What the rows of the main conversation's requests carry of the use (see `MainRows::carried`).
                    let main = self
                        .main_rows
                        .get(&usage.turn_id)
                        .map_or_else(TokenUsage::default, |rows| rows.carried(main_use));
                    self.put(Out::Usage(
                        self.source(segment),
                        Box::new(usage),
                        window.unwrap_or_default(),
                        main,
                    ));
                }
                event => self.put(Out::Event(self.source(segment), Box::new(event))),
            }
        }
        for (turn, request) in requests.take().unwrap_or_default() {
            self.put_request(segment, turn, request);
        }
        // The turns that ended have said their use: what their requests reported is not kept.
        for turn in &ending {
            self.main_rows.remove(turn);
        }
        self.drain().await;
    }

    /// Queues a request report. The main conversation's own requests of a turn are counted as the turn reports them, and
    /// the turn's statement of what its rows carry of its use includes their figures as far as the use holds them
    /// (`MainRows::carried`).
    fn put_request(&mut self, segment: Id, turn: TurnId, request: UsageRequest) {
        self.main_rows.entry(turn).or_default().add(&request);
        self.put(Out::Request(self.source(segment), turn, Box::new(request)));
    }

    // -----------------------------------------------------------------------------------------------------
    // Commands

    /// Handles one command; `true` when the conversation is over.
    async fn handle(&mut self, command: Command) -> bool {
        match command {
            Command::StartTurn {
                turn,
                blocks,
                reply,
            } => {
                let outcome = self.start_turn(*turn, blocks).await;
                let _ = reply.send(outcome);
            }
            Command::Steer {
                steer,
                blocks,
                reply,
            } => self.steer(&steer, blocks, reply).await,
            Command::Interrupt { turn_id, reply } => {
                let _ = reply.send(self.interrupt(turn_id).await);
            }
            Command::Resolve {
                request_ref,
                decision,
                reply,
            } => {
                let _ = reply.send(self.resolve(&request_ref, &decision).await);
            }
            Command::Reconfigure { spec, reply } => {
                self.reconfigure(*spec);
                let _ = reply.send(());
            }
            Command::CredentialChanged { reply } => {
                if self.process.is_some() {
                    self.needs_restart = true;
                }
                let _ = reply.send(());
            }
            Command::Warm { turn, reply } => {
                let outcome = self.ensure_process(&turn).await;
                let _ = reply.send(outcome);
            }
            Command::InstructionSources { reply } => {
                let _ = reply.send(self.instruction_sources.clone());
            }
            Command::CountContext { reply } => {
                // Never while a turn runs: a count is asked of an idle harness, between turns.
                if self.turn.is_some() || self.process.is_none() {
                    let _ = reply.send(None);
                } else {
                    self.ask_context(ContextCount::Counted, Some(reply)).await;
                }
            }
            Command::Quiescent { reply } => {
                let _ = reply.send(
                    self.turn.is_none()
                        && self.steers.is_empty()
                        && self.retiring.is_empty()
                        && !self.background_busy(),
                );
            }
            Command::Background { reply } => {
                let _ = reply.send(self.background());
            }
            Command::EndBackground { id, reply } => {
                let result = self.end_background(&id).await;
                let _ = reply.send(result);
            }
            Command::Close { reply } => {
                self.shutdown().await;
                // What waits behind a gate goes out before Close answers: a host that tears the session down on the
                // answer would lose it.
                self.flush().await;
                let _ = reply.send(());
                return true;
            }
        }
        false
    }

    fn background(&self) -> orch_agent_contract::background::NativeBackground {
        use orch_agent_contract::background::{
            BackgroundPlace, BackgroundState, BackgroundTaskState, NativeBackground,
            NativeBackgroundCommand,
        };
        if self.process.is_none() {
            return NativeBackground {
                supported: true,
                as_of: None,
                state: BackgroundState::Offline,
                reason: Some("the native conversation is no longer running".to_owned()),
                items: Vec::new(),
                next_cursor: None,
                total: None,
            };
        }
        let place = if through_executor(&self.params.spec) {
            BackgroundPlace::Provider
        } else {
            BackgroundPlace::Environment
        };
        let tasks: Vec<_> = self
            .mapper
            .background_tasks()
            .into_iter()
            .filter(|task| task.state == BackgroundTaskState::Running)
            .collect();
        let total = tasks.len();
        let items = tasks
            .into_iter()
            .map(|task| NativeBackgroundCommand {
                id: background_command_id(&task),
                native_item_ref: Some(task.native_item_ref),
                turn_id: Some(task.origin_turn),
                command: Some(task.label),
                command_truncated: false,
                cwd: None,
                place,
                since: None,
                cpu_percent: None,
                memory_bytes: None,
            })
            .collect();
        NativeBackground {
            supported: true,
            as_of: Some(self.params.clock.time()),
            state: BackgroundState::Live,
            reason: None,
            items,
            next_cursor: None,
            total: Some(i64::try_from(total).unwrap_or(i64::MAX)),
        }
    }

    async fn end_background(
        &mut self,
        id: &str,
    ) -> orch_agent_contract::background::NativeBackgroundEnd {
        use orch_agent_contract::background::{
            BackgroundEndState, BackgroundTaskState, NativeBackgroundEnd,
        };
        let Some(task) = self
            .mapper
            .background_tasks()
            .into_iter()
            .find(|task| background_command_id(task) == id)
        else {
            return NativeBackgroundEnd {
                id: id.to_owned(),
                state: BackgroundEndState::Unknown,
                reason: Some("this exact task run is not owned by the live session".to_owned()),
            };
        };
        if task.state != BackgroundTaskState::Running {
            return NativeBackgroundEnd {
                id: id.to_owned(),
                state: BackgroundEndState::AlreadyEnded,
                reason: None,
            };
        }
        let deadline = Instant::now() + READY_TIMEOUT;
        let state = match self
            .control(json!({"subtype":"stop_task","task_id":task.id}))
            .await
        {
            Some(ControlOutcome::Success(_)) => {
                // Control success acknowledges the request. Only a matching terminal event proves its outcome.
                loop {
                    let observed = self
                        .mapper
                        .background_tasks()
                        .into_iter()
                        .find(|task| background_command_id(task) == id)
                        .and_then(|task| match task.state {
                            BackgroundTaskState::Stopped => Some(BackgroundEndState::Ended),
                            BackgroundTaskState::Completed | BackgroundTaskState::Failed => {
                                Some(BackgroundEndState::AlreadyEnded)
                            }
                            BackgroundTaskState::Lost => Some(BackgroundEndState::Unknown),
                            BackgroundTaskState::Running => None,
                        });
                    if let Some(observed) = observed {
                        break observed;
                    }
                    if self.process.is_none() {
                        break BackgroundEndState::Unknown;
                    }
                    tokio::select! {
                        event = self.process_rx.recv() => {
                            let Some((generation,event)) = event else { break BackgroundEndState::Unknown; };
                            self.on_process_event(generation,event).await;
                        }
                        () = tokio::time::sleep_until(deadline) => break BackgroundEndState::Unknown,
                    }
                }
            }
            Some(ControlOutcome::Error(_)) => BackgroundEndState::StillRunning,
            None => BackgroundEndState::Unknown,
        };
        if state == BackgroundEndState::Ended
            && self
                .native_wake_wait
                .as_ref()
                .is_some_and(|wait| wait.task_ids.iter().all(|key| key == id))
        {
            let _ = self.interrupt(task.origin_turn).await;
        }
        NativeBackgroundEnd {
            id: id.to_owned(),
            state,
            reason: match state {
                BackgroundEndState::StillRunning => {
                    Some("the native program refused to stop this task".to_owned())
                }
                BackgroundEndState::Unknown => {
                    Some("the native program did not confirm the task's end".to_owned())
                }
                _ => None,
            },
        }
    }

    fn reconfigure(&mut self, spec: SessionSpec) {
        let page_reader_changed = crate::sessions::native_page_fetch(
            spec.settings.native_model.as_deref(),
            &spec.settings.model,
        )
        .unwrap_or(true)
            != crate::sessions::native_page_fetch(
                self.params.spec.settings.native_model.as_deref(),
                &self.params.spec.settings.model,
            )
            .unwrap_or(true);
        let changed = spec.opening_id != self.params.spec.opening_id
            || spec.settings.side_reading != self.params.spec.settings.side_reading
            || spec.settings.prompt_cache_ttl != self.params.spec.settings.prompt_cache_ttl
            || page_reader_changed
            || spec.settings.background_wake != self.params.spec.settings.background_wake
            || spec.mcp != self.params.spec.mcp
            || spec.settings.subagent_limits != self.params.spec.settings.subagent_limits
            || ((spec.settings.approval_mode == ApprovalMode::Auto
                || self.params.spec.settings.approval_mode == ApprovalMode::Auto)
                && spec.settings.available_models != self.params.spec.settings.available_models)
            || spec.settings.instructions != self.params.spec.settings.instructions
            || spec.settings.memory != self.params.spec.settings.memory
            || spec.settings.orch_tools != self.params.spec.settings.orch_tools
            || spec.settings.orch_tool_schemas != self.params.spec.settings.orch_tool_schemas
            || !same_skills(spec.skills.as_ref(), self.params.spec.skills.as_ref())
            || spec.settings.cwd != self.params.spec.settings.cwd
            || spec.settings.directory != self.params.spec.settings.directory
            || spec.settings.mounts != self.params.spec.settings.mounts
            || spec.session_key != self.params.spec.session_key
            || spec.exec != self.params.spec.exec
            || spec.provider != self.params.spec.provider;
        let mut mapper = EventMapper::new(
            MapperSettings {
                directory: spec.settings.directory.clone(),
                cwd: spec.settings.cwd.clone(),
                raw_events: spec.settings.raw_events,
            },
            Arc::clone(&self.params.clock),
        );
        mapper.share_windows(Arc::clone(&self.windows));
        if self.process.is_some() {
            mapper.inherit_process_report(&self.mapper);
        }
        mapper.set_output_capture_bytes(spec.settings.output_capture_bytes);
        mapper.set_retry_notice_attempt(self.params.setup.config.retry_notice_attempt);
        mapper.configure_native_counters(&spec.provider);
        if let Some(directory) = self.params.setup.outputs_directory() {
            mapper.set_image_outputs(directory);
        }
        mapper.set_native_session(&self.params.session_id);
        self.hear_children();
        self.mapper = mapper;
        self.params.spec = spec;
        if changed && self.process.is_some() {
            self.needs_restart = true;
        }
    }

    fn turn_settings(turn: &TurnStart) -> TurnSettings {
        TurnSettings {
            program_output: crate::sessions::native_program_output(
                turn.native_model.as_deref(),
                &turn.model,
            ),
            cache_lifetimes: crate::sessions::native_cache_lifetimes(
                turn.native_model.as_deref(),
                &turn.model,
            ),
            page_fetch: crate::sessions::native_page_fetch(
                turn.native_model.as_deref(),
                &turn.model,
            ),
            model: turn.model.clone(),
            effort: turn.effort.clone(),
            approval_mode: turn.approval_mode,
            sandbox_mode: turn.sandbox_mode,
            params: turn.params.clone(),
            plan: turn.plan,
        }
    }

    async fn adopt_native_wake(
        &mut self,
        turn: &TurnStart,
        token: &str,
    ) -> Result<(), AdapterError> {
        if self.turn.is_some()
            || self
                .native_wake_wait
                .as_ref()
                .is_none_or(|wait| wait.token != token)
        {
            return Err(AdapterError::SessionNotFound(
                "the native completion no longer belongs to this session generation".to_owned(),
            ));
        }
        let Some(wait) = self.native_wake_wait.take() else {
            return Err(AdapterError::SessionNotFound(
                "the native continuation is gone".to_owned(),
            ));
        };
        self.mapper
            .expect_permission_mode(mode_of(&Self::turn_settings(turn)));
        let model_events = self.mapper.begin_turn_with_model(
            turn.turn_id,
            &turn.model,
            crate::parameters::Values::from_json(&turn.params).context,
        );
        self.turn = Some(ActiveTurn {
            turn_id: turn.turn_id,
        });
        self.last_turn_id = Some(turn.turn_id);
        self.idle_since = None;
        self.emit(SessionEvent::TurnStarted(TurnStarted {
            turn_id: turn.turn_id,
            native_turn_ref: token.to_owned(),
        }))
        .await;
        self.emit_all(model_events).await;
        // The controller committed the visible wake cause and author before releasing any output.
        for line in wait.frames {
            Box::pin(self.on_line(&line)).await;
        }
        Ok(())
    }

    fn stopped_origin(&self, run: Option<&str>, source: Option<(&str, &str)>) -> Option<TurnId> {
        use orch_agent_contract::background::BackgroundTaskState;
        let mut stopped = self.mapper.background_tasks().into_iter().filter(|task| {
            task.state == BackgroundTaskState::Stopped
                && match run {
                    Some(run) => task.run_id.as_deref() == Some(run),
                    None => source
                        .is_some_and(|(id, tool)| task.id == id && task.native_item_ref == tool),
                }
        });
        let origin = stopped.next()?.origin_turn;
        stopped
            .all(|task| task.origin_turn == origin)
            .then_some(origin)
    }

    async fn capture_unadmitted_reply(&mut self, frame: &Frame, bytes: usize) -> bool {
        let arrived = self.params.clock.time();
        match frame.kind() {
            FrameKind::User => {
                // A replay supplied its own provenance. Respect the earlier refusal
                // when the result arrives.
                self.unadmitted_reply.reject();
                false
            }
            FrameKind::Assistant | FrameKind::StreamEvent => {
                if frame
                    .session_id()
                    .is_some_and(|id| id != self.params.session_id.as_str())
                {
                    self.unadmitted_reply.reject();
                } else {
                    self.unadmitted_reply.push(frame, bytes, arrived);
                }
                true
            }
            FrameKind::Result => {
                let held = std::mem::take(&mut self.unadmitted_reply);
                if !held.rejected
                    && !held.frames.is_empty()
                    && frame.session_id() == Some(self.params.session_id.as_str())
                    && frame.raw().pointer("/origin/kind").and_then(Json::as_str)
                        == Some("task-notification")
                    && let Some(run) = frame.raw().pointer("/origin/runId").and_then(Json::as_str)
                    && !run.is_empty()
                    && let Some(origin) = self.stopped_origin(Some(run), None)
                    && let Some(source) = frame.uuid().and_then(|uuid| uuid.parse::<Id>().ok())
                {
                    // The result can identify a native notice whose user echo was omitted.
                    // Use the received times and the result's own UUID for these observations.
                    for (held, at) in held.frames {
                        let events = self
                            .mapper
                            .observe_unadmitted_native_at(&held, origin, source, at);
                        self.emit_all(events).await;
                    }
                    let events = self
                        .mapper
                        .observe_unadmitted_native_at(frame, origin, source, arrived);
                    self.emit_all(events).await;
                    self.on_turn_over().await;
                }
                true
            }
            _ => false,
        }
    }

    async fn capture_native_followup(&mut self, frame: &Frame, line: &str) -> bool {
        if self.turn.is_some() || self.silent_native.is_some() {
            return false;
        }
        if matches!(
            frame.kind(),
            FrameKind::ControlResponse | FrameKind::ControlCancelRequest | FrameKind::KeepAlive
        ) {
            return false;
        }
        if frame.kind() == FrameKind::System {
            return false;
        }
        if frame
            .raw()
            .get("parent_tool_use_id")
            .is_some_and(|parent| !parent.is_null())
        {
            return false;
        }
        if frame.kind() == FrameKind::User
            && frame
                .blocks()
                .iter()
                .any(|block| block.get("type").and_then(Json::as_str) == Some("tool_result"))
        {
            return false;
        }
        if frame.has_native_notice_origin()
            && frame.text("session_id") == Some(self.params.session_id.as_str())
            && let Some(notice) = frame
                .text("uuid")
                .and_then(|value| value.parse::<Id>().ok())
        {
            let run = match frame.raw().pointer("/origin/runId") {
                None | Some(Json::Null) => None,
                Some(Json::String(run)) if !run.is_empty() => Some(run.as_str()),
                _ => {
                    self.unadmitted_reply.reject();
                    return false;
                }
            };
            if let Some(origin) = self.stopped_origin(run, frame.stopped_task_notice()) {
                // The native stop notice can call the model itself. Meter it under the proved
                // source without admitting a continuation or releasing any of its output.
                self.silent_native = Some(SilentNative {
                    origin,
                    notice: Some(notice),
                });
                self.unadmitted_reply = UnadmittedReply::default();
                return false;
            }
        }
        if self.native_wake_wait.is_none() {
            if !matches!(
                frame.kind(),
                FrameKind::Assistant | FrameKind::StreamEvent | FrameKind::User | FrameKind::Result
            ) {
                return false;
            }
            use orch_agent_contract::background::{
                BackgroundTaskState, BackgroundTasks, NativeBackgroundWake,
            };
            let known = self.mapper.background_tasks();
            let stopped = known
                .iter()
                .any(|task| task.state == BackgroundTaskState::Stopped);
            let key = |task: &orch_agent_contract::background::BackgroundTask| {
                json!([task.id, task.run_id]).to_string()
            };
            self.consumed_background
                .retain(|id| known.iter().any(|task| key(task) == *id));
            let run = frame.raw().pointer("/origin/runId").and_then(Json::as_str);
            let completed: Vec<_> = known
                .into_iter()
                .filter(|task| {
                    task.state.wakes()
                        && !self.consumed_background.contains(&key(task))
                        && run.is_none_or(|run| task.run_id.as_deref() == Some(run))
                })
                .collect();
            if completed.is_empty() {
                if stopped {
                    return self.capture_unadmitted_reply(frame, line.len()).await;
                }
                self.unadmitted_reply = UnadmittedReply::default();
                // Late tool results have their own path above; unowned model output is never shown.
                return matches!(
                    frame.kind(),
                    FrameKind::Assistant | FrameKind::StreamEvent | FrameKind::Result
                );
            }
            self.unadmitted_reply = UnadmittedReply::default();
            let task_ids: Vec<_> = completed.iter().map(key).collect();
            self.consumed_background.extend(task_ids.iter().cloned());
            let token = format!("{}:{}", self.generation, orch_types::new_id());
            self.native_wake_wait = Some(NativeWakeWait {
                token: token.clone(),
                origins: completed.iter().map(|task| task.origin_turn).collect(),
                task_ids: task_ids.clone(),
                frames: Vec::new(),
                bytes: 0,
            });
            self.emit(SessionEvent::BackgroundTasks(BackgroundTasks {
                self_waking: true,
                native_idle: false,
                tasks: completed,
                native_wake: Some(NativeBackgroundWake { token, task_ids }),
            }))
            .await;
        }
        if let Some(wait) = self.native_wake_wait.as_mut() {
            // Use the existing native-frame budget for unpublished continuation output.
            if wait.bytes.saturating_add(line.len()) > crate::config::FRAME_MAX_BYTES {
                if let Some(process) = self.process.as_mut() {
                    process.kill();
                }
                wait.frames.clear();
            } else {
                wait.bytes += line.len();
                wait.frames.push(line.to_owned());
            }
        }
        true
    }

    async fn start_turn(&mut self, turn: TurnStart, blocks: Vec<Json>) -> Result<(), AdapterError> {
        if let Some(token) = turn.native_wake.as_deref() {
            return self.adopt_native_wake(&turn, token).await;
        }
        if self.native_wake_wait.is_some() || self.silent_native.is_some() {
            return Err(AdapterError::HarnessError(
                "a native continuation is still being interrupted".to_owned(),
            ));
        }
        if turn.sandbox_mode == orch_agent_contract::descriptor::SandboxMode::ReadOnly {
            return Err(AdapterError::Unsupported(
                "a native read-only sandbox has not been proved for this Claude Code build"
                    .to_owned(),
            ));
        }
        if self.turn.is_some() {
            return Err(AdapterError::HarnessError(
                "a turn is running in this session".to_owned(),
            ));
        }
        self.check_credential_is_there().await?;
        // Directory files are cached by a running native process. A resumed process reads the
        // actual files again; doing this at an idle turn boundary also preserves in-turn steering.
        // It is done where one of those files changed since the process started: a start and a resume of
        // the whole conversation before every turn cost about a second, and a first request without the
        // servers the program connects at its start.
        if self.materialized
            && !crate::sessions::through_executor(&self.params.spec)
            && self.process.is_some()
            && !self.background_busy()
            && self.directory_files_changed()
        {
            self.needs_restart = true;
        }
        let settings = Self::turn_settings(&turn);
        let reviewer =
            crate::sessions::approval_reviewer(&self.params.setup, &self.params.spec, &settings)?;
        if settings.approval_mode == orch_agent_contract::descriptor::ApprovalMode::Auto {
            if !crate::descriptor::auto_proven() {
                return Err(AdapterError::Unsupported(
                    "This program declares no Auto approval check.".to_owned(),
                ));
            }
            if self.params.spec.settings.approval_mode != settings.approval_mode {
                self.needs_restart = true;
            }
        }
        self.params.spec.settings.approval_mode = settings.approval_mode;
        self.mapper.expect_permission_mode(mode_of(&settings));
        self.bring_up_to_date(&settings).await?;
        self.ensure_process(&settings).await?;
        self.unadmitted_reply = UnadmittedReply::default();
        self.live_reviewer = reviewer;
        self.idle_since = None;
        self.heard_at = Instant::now();
        self.retrying_since = None;
        self.stop_asked = None;
        let model_events = self.mapper.begin_turn_with_model(
            turn.turn_id,
            &settings.model,
            crate::parameters::Values::from_json(&settings.params).context,
        );
        self.last_turn_id = Some(turn.turn_id);
        self.turn = Some(ActiveTurn {
            turn_id: turn.turn_id,
        });
        let message = user_message(&turn.turn_id.to_string(), blocks);
        self.emit(SessionEvent::TurnStarted(TurnStarted {
            turn_id: turn.turn_id,
            native_turn_ref: turn.turn_id.to_string(),
        }))
        .await;
        self.emit_all(model_events).await;
        if !self.write(&message).await {
            // The process went between the handshake and now; the turn ends with the session.
            self.lose_session("the harness process ended before it took the input")
                .await;
            return Err(AdapterError::HarnessError(
                "the harness process ended before it took the input".to_owned(),
            ));
        }
        self.materialized = true;
        Ok(())
    }

    /// Makes a running process agree with what the turn states, live where the harness allows and by a
    /// restart where it does not.
    async fn bring_up_to_date(&mut self, wanted: &TurnSettings) -> Result<(), AdapterError> {
        if self.process.is_none() {
            return Ok(());
        }
        let Some(live) = self.live.clone() else {
            return Ok(());
        };
        let params_changed = crate::parameters::Values::from_json(&live.params)
            != crate::parameters::Values::from_json(&wanted.params);
        // The model and the effort reach the harness through its environment, which only a new process
        // reads; the permission mode is the one thing that is changed in the running one.
        let page_reader_changed =
            live.page_fetch.unwrap_or(true) != wanted.page_fetch.unwrap_or(true);
        let must_restart = self.needs_restart
            || live.model != wanted.model
            || live.effort != wanted.effort
            || live.program_output != wanted.program_output
            || live.sandbox_mode != wanted.sandbox_mode
            || page_reader_changed
            || (live.approval_mode == ApprovalMode::Bypass)
                != (wanted.approval_mode == ApprovalMode::Bypass)
            || params_changed;
        if must_restart && self.background_busy() {
            self.needs_restart = true;
            if page_reader_changed {
                return Err(AdapterError::Other {
                    code: "busy".into(),
                    message:
                        "The page reader can change after this session's background work finishes."
                            .into(),
                    retryable: true,
                });
            }
            return Ok(());
        }
        if must_restart {
            self.restart_process().await;
            return Ok(());
        }
        if live.approval_mode != wanted.approval_mode || live.plan != wanted.plan {
            self.mapper.forget_permission_report();
            let accepted = self
                .control(json!({ "subtype": "set_permission_mode", "mode": mode_of(wanted) }))
                .await;
            if matches!(accepted, Some(ControlOutcome::Success(_))) {
                if let Some(live) = &mut self.live {
                    live.approval_mode = wanted.approval_mode;
                    live.plan = wanted.plan;
                }
            } else {
                self.restart_process().await;
            }
        }
        Ok(())
    }

    /// Once a plan that a person proceeded with has left plan mode, the harness is put back into the mode of
    /// the thread's approval mode, which leaving plan mode does not restore. Sent without waiting: the answer
    /// changes nothing that the adapter does next.
    async fn restore_after_plan(&mut self) {
        self.plan_proceeded = None;
        let Some(live) = &mut self.live else {
            return;
        };
        live.plan = false;
        let mode = crate::approvals::permission_mode(live.approval_mode);
        self.mapper.plan_left(mode);
        let id = self.next_request_id();
        let (reply, _) = oneshot::channel();
        self.requests.insert(id.clone(), reply);
        self.plan_restore = Some(id.clone());
        if !self
            .write(&control_request(
                &id,
                json!({ "subtype": "set_permission_mode", "mode": mode }),
            ))
            .await
        {
            self.requests.remove(&id);
            self.plan_restore = None;
        }
    }

    // -----------------------------------------------------------------------------------------------------
    // The process

    async fn ensure_process(&mut self, settings: &TurnSettings) -> Result<(), AdapterError> {
        if self.process.is_some() {
            self.ask_native_settings(settings).await;
            return Ok(());
        }
        let session_id = self.params.session_id.clone();
        let origin = if self.materialized {
            Origin::Resume
        } else {
            self.first_origin.clone()
        };
        let token = self
            .params
            .token
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if !self.params.spec.settings.instructions.trim().is_empty() {
            let path = crate::sessions::instructions_path(&self.params.setup, &self.params.spec);
            let parent = path.parent().ok_or_else(|| {
                AdapterError::HarnessError("the instruction file has no directory".to_owned())
            })?;
            tokio::fs::create_dir_all(parent).await.map_err(|error| {
                AdapterError::HarnessError(format!(
                    "the instruction directory could not be made: {error}"
                ))
            })?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                tokio::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))
                    .await
                    .map_err(|error| {
                        AdapterError::HarnessError(format!(
                            "the instruction directory could not be protected: {error}"
                        ))
                    })?;
            }
            tokio::fs::write(&path, self.params.spec.settings.instructions.as_bytes())
                .await
                .map_err(|error| {
                    AdapterError::HarnessError(format!(
                        "the instruction file could not be written: {error}"
                    ))
                })?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                tokio::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                    .await
                    .map_err(|error| {
                        AdapterError::HarnessError(format!(
                            "the instruction file could not be protected: {error}"
                        ))
                    })?;
            }
        }
        let reviewer =
            crate::sessions::approval_reviewer(&self.params.setup, &self.params.spec, settings)?;
        let (spec, definitions) = launch_with_mcp(&Launch {
            setup: &self.params.setup,
            spec: &self.params.spec,
            session_id: &session_id,
            origin: &origin,
            turn: settings,
            oauth_token: token.as_deref(),
        })?;
        if (through_executor(&self.params.spec) || crate::confinement::no_tools(&self.params.spec))
            && let Err(error) = tokio::fs::create_dir_all(&spec.cwd).await
        {
            return Err(AdapterError::HarnessError(format!(
                "the working directory of the session could not be made: {error}"
            )));
        }
        // Taken before the process starts: a file written while it starts differs at the next boundary, which
        // costs one restart more and never a change that goes unread.
        self.read_at_start = crate::directory_files::DirectoryFiles::now(
            &self.params.setup,
            &self.params.spec,
            &self.reported_loads,
        );
        self.generation += 1;
        let running = match spawn(
            self.params.launcher.as_ref(),
            &spec,
            self.generation,
            self.process_tx.clone(),
        ) {
            Ok(running) => running,
            Err(error) => return Err(AdapterError::HarnessUnavailable(error.to_string())),
        };
        self.physical_opening = self.params.spec.opening_id;
        self.process = Some(running);
        self.settings_ask = None;
        // A process that begins the conversation counts its use from nothing; one that resumes or forks it
        // starts from what the harness restored.
        self.mapper.process_started(matches!(origin, Origin::New));
        let configured = self
            .mapper
            .configure_mcp(definitions, self.params.spec.opening_command);
        self.emit_all(configured).await;
        self.unadmitted_reply = UnadmittedReply::default();
        self.mapper
            .expect_process_resume(matches!(origin, Origin::Resume));
        self.reported_permission_mode = None;
        self.needs_restart = false;
        match self.handshake().await {
            Ok(()) => {
                self.live = Some(settings.clone());
                self.live_reviewer = reviewer;
                self.ask_native_settings(settings).await;
                Ok(())
            }
            Err(error) => {
                self.stop_process_quietly();
                Err(error)
            }
        }
    }

    /// The first request of a process, which only a harness that has started and loaded its session can
    /// answer: a session that cannot be resumed ends the process before this is answered.
    async fn handshake(&mut self) -> Result<(), AdapterError> {
        let id = self.next_request_id();
        let (reply, answer) = oneshot::channel();
        self.requests.insert(id.clone(), reply);
        let line = control_request(
            &id,
            json!({ "subtype": "initialize", "hooks": crate::review::hooks() }),
        );
        if !self.write(&line).await {
            return Err(AdapterError::HarnessError(
                "the harness process could not be written to".to_owned(),
            ));
        }
        let deadline = Instant::now() + READY_TIMEOUT;
        let mut answer = answer;
        loop {
            tokio::select! {
                outcome = &mut answer => {
                    return match outcome {
                        Ok(ControlOutcome::Success(result)) => {
                            if self.params.spec.settings.approval_mode == orch_agent_contract::descriptor::ApprovalMode::Auto {
                                crate::review::confirmed(result.get("current_permission_mode").and_then(Json::as_str).or(self.reported_permission_mode.as_deref()), None)
                            } else { Ok(()) }
                        },
                        Ok(ControlOutcome::Error(error)) => Err(AdapterError::HarnessError(error)),
                        Err(_) => Err(self.startup_failure()),
                    };
                }
                event = self.process_rx.recv() => {
                    if let Some((generation, event)) = event {
                        self.on_process_event(generation, event).await;
                        if self.process.is_none() {
                            self.requests.remove(&id);
                            return Err(self.startup_failure());
                        }
                    }
                }
                () = tokio::time::sleep_until(deadline) => {
                    self.requests.remove(&id);
                    return Err(AdapterError::Timeout);
                }
            }
        }
    }

    fn startup_failure(&mut self) -> AdapterError {
        let said = self
            .last_exit
            .take()
            .unwrap_or_else(|| "the harness process ended".to_owned());
        if said.contains("No conversation found") {
            AdapterError::SessionNotFound(self.params.session_id.clone())
        } else if let Some(words) = crate::sandbox::refusal_in_words(&said) {
            // The harness's own words lead with unrelated warnings; the cause and the way on are said plainly.
            AdapterError::HarnessError(words)
        } else {
            AdapterError::HarnessError(said)
        }
    }

    fn next_request_id(&mut self) -> String {
        self.request_counter += 1;
        format!("orch-{}", self.request_counter)
    }

    /// Writes a message to the process; `false` when there is none.
    async fn write(&self, message: &Json) -> bool {
        if let Some(raw) = self.mapper.raw_outgoing(message) {
            self.emit(raw).await;
        }
        match self.process.as_ref() {
            Some(process) => process.write(encode_line(message)).await,
            None => false,
        }
    }

    /// A request to the harness and its answer; `None` when the process went before it answered.
    async fn control(&mut self, request: Json) -> Option<ControlOutcome> {
        let id = self.next_request_id();
        let (reply, mut answer) = oneshot::channel();
        self.requests.insert(id.clone(), reply);
        if !self.write(&control_request(&id, request)).await {
            self.requests.remove(&id);
            return None;
        }
        let deadline = Instant::now() + READY_TIMEOUT;
        loop {
            tokio::select! {
                outcome = &mut answer => return outcome.ok(),
                event = self.process_rx.recv() => {
                    if let Some((generation, event)) = event {
                        self.on_process_event(generation, event).await;
                    }
                }
                () = tokio::time::sleep_until(deadline) => {
                    self.requests.remove(&id);
                    return None;
                }
            }
        }
    }

    /// Read-only native settings inspection; it sends no user input or model request.
    async fn ask_native_settings(&mut self, settings: &TurnSettings) {
        let pins =
            crate::sessions::expected_managed_pins(&self.params.setup, &self.params.spec, settings);
        self.mapper.expect_managed_pins(pins);
        if !self.params.setup.managed_home {
            return;
        }
        if self
            .settings_ask
            .as_ref()
            .is_some_and(|(_, _, at)| at.elapsed() < READY_TIMEOUT)
        {
            return;
        }
        if let Some((request, turn, _)) = self.settings_ask.take() {
            self.emit_all(self.mapper.native_settings_unavailable(&request, turn))
                .await;
        }
        let id = self.next_request_id();
        self.settings_ask = Some((
            id.clone(),
            self.turn.as_ref().map(|turn| turn.turn_id),
            Instant::now(),
        ));
        if !self
            .write(&control_request(&id, json!({"subtype":"get_settings"})))
            .await
        {
            self.settings_ask = None;
        }
    }

    /// Asks the harness what fills its context, without waiting: the answer comes as a control response, and
    /// whoever waits for it gets it then. A harness that cannot be written to answers nothing.
    async fn ask_context(
        &mut self,
        count: ContextCount,
        reply: Option<oneshot::Sender<Option<ContextFill>>>,
    ) {
        let id = self.next_request_id();
        if self
            .write(&control_request(&id, crate::context_usage::request(count)))
            .await
        {
            self.context_asks.insert(id, ContextAsk { count, reply });
        } else if let Some(reply) = reply {
            let _ = reply.send(None);
        }
    }

    /// The harness answered what fills its context. The breakdown is reported with the last use; an older
    /// harness that does not know the request says so, which leaves the context without a breakdown and fails
    /// nothing.
    async fn on_context_answer(&mut self, ask: ContextAsk, outcome: ControlOutcome) {
        let fill = match outcome {
            ControlOutcome::Success(answer) => {
                let (fill, event) = self.mapper.context_answered(&answer, ask.count);
                if let Some(event) = event {
                    self.emit(event).await;
                }
                fill
            }
            ControlOutcome::Error(error) => {
                tracing::debug!(%error, "the harness gave no breakdown of its context");
                // Its own estimate, which needs nothing beyond the machine, refused: it has none. A count by the
                // vendor's counter may fail where the summary works (an upstream without one).
                if ask.count == ContextCount::Estimated {
                    self.mapper.breakdown_refused();
                }
                None
            }
        };
        if let Some(reply) = ask.reply {
            let _ = reply.send(fill);
        }
    }

    /// Ends the process and starts another from the same conversation.
    async fn restart_process(&mut self) {
        // The old process is told to end; the new one is a different generation, so its lines are never
        // mistaken for the old one's.
        self.stop_process_quietly();
    }

    /// Ends the process without it being an event: input closed, killed if it lingers.
    fn stop_process_quietly(&mut self) {
        self.unadmitted_reply = UnadmittedReply::default();
        if let Some(mut process) = self.process.take() {
            // Its files are complete once it has exited: what its sub-agents made is read then.
            self.settling.lost(Some(process.exit_watch()));
            self.retiring.insert(process.generation());
            process.close_input();
            // A process that has not gone within the grace period is killed. The process object is moved
            // into a task that waits, so the conversation does not.
            tokio::spawn(async move {
                tokio::time::sleep(EXIT_GRACE).await;
                process.kill();
            });
        }
        self.live = None;
        self.live_reviewer = None;
        self.settings_ask = None;
        self.idle_since = None;
    }

    async fn shutdown(&mut self) {
        let refusals: Vec<_> = self.asks.drain().collect();
        for (request_ref, ask) in refusals {
            let _ = self
                .write(&control_success(
                    &ask.control_id,
                    ask.refusal("the session was closed"),
                ))
                .await;
            self.emit(SessionEvent::ApprovalClosed(ApprovalClosed { request_ref }))
                .await;
        }
        for (_, steer) in self.steers.drain() {
            if let Some(reply) = steer.reply {
                let _ = reply.send(Err(AdapterError::SessionNotFound(
                    "the session was closed".to_owned(),
                )));
            }
        }
        self.stop_process_quietly();
    }

    // -----------------------------------------------------------------------------------------------------
    // Interrupt, steer, approvals

    async fn interrupt(&mut self, turn_id: TurnId) -> Result<(), AdapterError> {
        if self
            .native_wake_wait
            .as_ref()
            .is_some_and(|wait| wait.origins.contains(&turn_id))
        {
            let id = self.next_request_id();
            if !self
                .write(&control_request(&id, json!({"subtype":"interrupt"})))
                .await
            {
                return Err(AdapterError::HarnessError(
                    "the native continuation process is gone".to_owned(),
                ));
            }
            self.mapper.begin_rejected_wake(turn_id);
            self.silent_native = Some(SilentNative {
                origin: turn_id,
                notice: None,
            });
            if let Some(wait) = self.native_wake_wait.take() {
                for line in wait.frames {
                    Box::pin(self.on_line(&line)).await;
                }
            }
            return Ok(());
        }
        let Some(active) = &self.turn else {
            return Ok(());
        };
        if active.turn_id != turn_id {
            return Ok(());
        }
        self.mapper.note_interrupt();
        let id = self.next_request_id();
        let line = control_request(&id, json!({ "subtype": "interrupt" }));
        if self.write(&line).await {
            // A harness that goes on working past the grace has its process ended (see `end_after_stop`).
            self.stop_asked.get_or_insert_with(Instant::now);
            Ok(())
        } else {
            Err(AdapterError::HarnessError(
                "the harness process is gone".to_owned(),
            ))
        }
    }

    async fn steer(
        &mut self,
        steer: &TurnSteer,
        blocks: Vec<Json>,
        reply: oneshot::Sender<Result<(), AdapterError>>,
    ) {
        let running = self
            .turn
            .as_ref()
            .is_some_and(|active| active.turn_id == steer.turn_id);
        if !running {
            let _ = reply.send(Err(AdapterError::NotFound(
                "no such turn is running".to_owned(),
            )));
            return;
        }
        let uuid = orch_types::new_id().to_string();
        if !self.write(&user_message(&uuid, blocks)).await {
            let _ = reply.send(Err(AdapterError::HarnessError(
                "the harness process is gone".to_owned(),
            )));
            return;
        }
        self.steers.insert(
            uuid,
            PendingSteer {
                reply: Some(reply),
                deadline: Instant::now() + STEER_ACK_WAIT,
            },
        );
    }

    async fn resolve(
        &mut self,
        request_ref: &str,
        decision: &ApprovalDecision,
    ) -> Result<(), AdapterError> {
        let Some(ask) = self.asks.get(request_ref) else {
            return Err(AdapterError::NotFound(format!(
                "there is no request {request_ref:?} to answer"
            )));
        };
        let answer = ask.answer(decision)?;
        let line = control_success(&ask.control_id, answer);
        // A plan proceeded with leaves plan mode when the harness has run its tool; the thread's own mode is
        // set again once that tool's result is seen.
        if ask.tool_name == crate::approvals::EXIT_PLAN_TOOL
            && matches!(decision, ApprovalDecision::Option { option_id, .. } if option_id == crate::approvals::OPTION_PROCEED)
        {
            self.plan_proceeded = Some(ask.tool_use_id.clone().unwrap_or_default());
            self.mapper.plan_is_being_left();
        }
        self.asks.remove(request_ref);
        if self.write(&line).await {
            Ok(())
        } else {
            Err(AdapterError::HarnessError(
                "the harness process is gone".to_owned(),
            ))
        }
    }

    // -----------------------------------------------------------------------------------------------------
    // What the process says

    async fn on_process_event(&mut self, generation: u64, event: ProcessEvent) {
        if generation != self.generation && !matches!(event, ProcessEvent::Exited(_)) {
            return;
        }
        match event {
            ProcessEvent::Line(line) => self.on_line(&line).await,
            ProcessEvent::TooLong => {
                let events = self
                    .mapper
                    .protocol_error("the harness wrote a line longer than a frame may be");
                self.emit_all(events).await;
            }
            ProcessEvent::Unreadable(error) => {
                let events = self
                    .mapper
                    .protocol_error(&format!("a line of the harness could not be read: {error}"));
                self.emit_all(events).await;
            }
            ProcessEvent::Exited(info) => self.on_exit(generation, &info).await,
        }
    }

    async fn on_line(&mut self, line: &str) {
        self.heard_at = Instant::now();
        let frame = match Frame::parse(line) {
            Ok(frame) => frame,
            Err(error) => {
                let events = self.mapper.protocol_error(&error.to_string());
                self.emit_all(events).await;
                return;
            }
        };
        // A future stream method is visible even while idle, without admitting unknown native work.
        if EventMapper::unknown_stream_event_name(&frame).is_some() {
            let observed = self.mapper.on_frame(&frame);
            self.emit_all(observed).await;
            return;
        }
        if frame.kind() == FrameKind::Result
            && frame.raw().pointer("/origin/kind").and_then(Json::as_str)
                == Some("task-notification")
            && frame.get("num_turns").and_then(Json::as_u64) == Some(0)
            && frame.get("is_error").and_then(Json::as_bool) == Some(false)
            && frame.text("result").unwrap_or_default().is_empty()
        {
            if frame.parent_tool_use_id().is_none() {
                self.unadmitted_reply = UnadmittedReply::default();
            }
            if self.silent_native.is_some()
                && !self.mapper.turn_active()
                && frame.parent_tool_use_id().is_none()
            {
                self.silent_native = None;
                self.on_turn_over().await;
            }
            return;
        }
        if self.turn.is_some()
            && frame.kind() == FrameKind::User
            && frame.raw().pointer("/origin/kind").and_then(Json::as_str)
                == Some("task-notification")
        {
            let run = frame.raw().pointer("/origin/runId").and_then(Json::as_str);
            let tasks: Vec<_> = self
                .mapper
                .background_tasks()
                .into_iter()
                .filter(|task| {
                    task.state.wakes() && run.is_none_or(|run| task.run_id.as_deref() == Some(run))
                })
                .collect();
            for task in &tasks {
                self.consumed_background
                    .insert(json!([task.id, task.run_id]).to_string());
            }
            if !tasks.is_empty() {
                self.emit(SessionEvent::BackgroundTasks(
                    orch_agent_contract::background::BackgroundTasks {
                        self_waking: true,
                        native_idle: true,
                        tasks,
                        native_wake: None,
                    },
                ))
                .await;
            }
        }
        if self.capture_native_followup(&frame, line).await {
            return;
        }
        crate::provider::observe_frame(
            frame.raw(),
            self.params.setup.home.as_deref(),
            &self.params.sink,
            self.params.clock.time(),
        )
        .await;
        self.note_trying_again(&frame);
        if frame.kind() == FrameKind::System
            && matches!(
                frame.subtype(),
                Some("settings_changed" | "managed_settings_changed" | "session_state_changed")
            )
            && let Some(settings) = self.live.clone()
        {
            self.ask_native_settings(&settings).await;
        }
        if frame.kind() == FrameKind::System
            && let Some(mode) = frame.text("permissionMode")
        {
            self.reported_permission_mode = Some(mode.to_owned());
        }
        if let Some(tool_use) = &self.plan_proceeded
            && frame.kind() == FrameKind::User
            && frame.blocks().iter().any(|block| {
                block.get("type").and_then(Json::as_str) == Some("tool_result")
                    && (tool_use.is_empty()
                        || block.get("tool_use_id").and_then(Json::as_str) == Some(tool_use))
            })
        {
            self.restore_after_plan().await;
        }
        match frame.kind() {
            FrameKind::ControlRequest => self.on_control_request(&frame).await,
            FrameKind::ControlResponse => {
                let modes = self.mapper.permission_mode_answer(&frame);
                self.emit_all(modes).await;
                if let Some((id, outcome)) = frame.control_outcome() {
                    if self.plan_restore.as_deref() == Some(id.as_str()) {
                        self.plan_restore = None;
                        if matches!(outcome, ControlOutcome::Success(_)) {
                            self.mapper.plan_left_into_the_threads_mode();
                        } else {
                            let held = self.mapper.plan_left_into_the_programs_mode();
                            self.emit_all(held).await;
                        }
                    }
                    if self
                        .settings_ask
                        .as_ref()
                        .is_some_and(|(pending, _, _)| pending == &id)
                    {
                        if let Some((_, turn, _)) = self.settings_ask.take() {
                            let events = self.mapper.native_settings(&frame, &outcome, turn);
                            self.emit_all(events).await;
                        }
                    } else if let Some(ask) = self.context_asks.remove(&id) {
                        self.on_context_answer(ask, outcome).await;
                    } else if let Some(reply) = self.requests.remove(&id) {
                        let _ = reply.send(outcome);
                    }
                }
            }
            FrameKind::ControlCancelRequest => {
                if let Some(id) = frame.text("request_id")
                    && self.asks.remove(id).is_some()
                {
                    self.emit(SessionEvent::ApprovalClosed(ApprovalClosed {
                        request_ref: id.to_owned(),
                    }))
                    .await;
                }
            }
            _ => {
                let is_result = frame.kind() == FrameKind::Result;
                let shortened = frame.kind() == FrameKind::System
                    && frame.subtype() == Some("compact_boundary");
                let rejected_native = self.silent_native.is_some() && self.mapper.turn_active();
                if let Some(observed) = self.silent_native.filter(|_| !self.mapper.turn_active())
                    && let Some(notice) = observed.notice
                    && frame.parent_tool_use_id().is_none()
                    && (matches!(
                        frame.kind(),
                        FrameKind::Assistant | FrameKind::StreamEvent | FrameKind::Result
                    ) || (frame.kind() == FrameKind::System
                        && frame.subtype() == Some("api_retry")))
                {
                    let events =
                        self.mapper
                            .observe_unadmitted_native(&frame, observed.origin, notice);
                    self.emit_all(events).await;
                    if is_result {
                        self.silent_native = None;
                        self.on_turn_over().await;
                    }
                    return;
                }
                let mut events = self.mapper.on_frame(&frame);
                if rejected_native {
                    events.retain(|event| matches!(event, SessionEvent::BackgroundTasks(_)));
                    self.emit_all(events).await;
                    if is_result {
                        self.silent_native = None;
                        self.emit(SessionEvent::BackgroundTasks(
                            orch_agent_contract::background::BackgroundTasks {
                                self_waking: true,
                                native_idle: true,
                                tasks: Vec::new(),
                                native_wake: None,
                            },
                        ))
                        .await;
                        self.on_turn_over().await;
                    }
                    return;
                }
                if is_result {
                    self.say_when_the_credential_was_refused(&mut events);
                }
                self.emit_all(events).await;
                for uuid in self.mapper.take_echoed() {
                    if let Some(steer) = self.steers.remove(&uuid)
                        && let Some(reply) = steer.reply
                    {
                        let _ = reply.send(Ok(()));
                    }
                }
                // What fills the context after a turn, and after the conversation was shortened, as the harness
                // estimates it from its last response: no request leaves the machine for it.
                if is_result || shortened {
                    self.ask_context(ContextCount::Estimated, None).await;
                }
                if is_result {
                    self.on_turn_over().await;
                } else if self.turn.is_some()
                    && is_unauthorized_retry(&frame)
                    && self.token_cannot_be_renewed()
                {
                    self.give_up_on_the_credential().await;
                }
            }
        }
    }

    async fn on_control_request(&mut self, frame: &Frame) {
        let Some(request_id) = frame.text("request_id") else {
            return;
        };
        if let Some(request) = frame.get("request")
            && request.get("subtype").and_then(Json::as_str) == Some("hook_callback")
            && request.get("callback_id").and_then(Json::as_str) == Some("orch-instructions-loaded")
        {
            // This callback only observes. It never changes loading or supplies an input.
            let _ = self.write(&control_success(request_id, json!({}))).await;
            // The file was read a moment ago: it joins what this process read when it started, so that a change
            // of an import or a nested file restarts the process at the next boundary like one of a named file.
            if let Some(path) = request
                .get("input")
                .and_then(|input| input.get("file_path"))
                .and_then(Json::as_str)
                .map(std::path::PathBuf::from)
                .filter(|path| path.is_absolute())
            {
                if let Some(read) = &mut self.read_at_start {
                    read.loaded(&path);
                }
                self.reported_loads.insert(path);
            }
            if let Some(source) = request
                .get("input")
                .and_then(|input| crate::instruction_sources::loaded(input, &self.params.spec))
            {
                if let Some(old) = self.instruction_sources.iter_mut().find(|old| {
                    old.path == source.path && old.label == source.label && old.home == source.home
                }) {
                    *old = source.clone();
                } else {
                    self.instruction_sources.push(source.clone());
                }
                self.emit(SessionEvent::InstructionSources(
                    orch_agent_contract::events::InstructionSources {
                        sources: vec![source],
                    },
                ))
                .await;
            }
            return;
        }
        if let Some(request) = frame.get("request")
            && request.get("subtype").and_then(Json::as_str) == Some("hook_callback")
            && request.get("callback_id").and_then(Json::as_str) == Some("orch-permission-review")
        {
            if let Some(input) = request.get("input") {
                let events = crate::review::denial_for_reviewer(
                    input,
                    self.live_reviewer.as_ref(),
                    self.turn
                        .as_ref()
                        .map(|turn| turn.turn_id)
                        .or(self.last_turn_id),
                    self.params.clock.time(),
                );
                self.emit_all(events).await;
            }
            // Observe the native decision; do not retry, approve, deny or inject words.
            let _ = self.write(&control_success(request_id, json!({}))).await;
            return;
        }
        let Some(ask) = PermissionAsk::from_frame(frame) else {
            let observed = self.mapper.unrecognized_control(frame);
            self.emit_all(observed).await;
            let subtype = frame
                .get("request")
                .and_then(|request| request.get("subtype"))
                .and_then(Json::as_str)
                .unwrap_or("a request");
            let _ = self
                .write(&control_error(
                    request_id,
                    &format!("{subtype} is not something this host answers"),
                ))
                .await;
            return;
        };
        if crate::confinement::no_tools(&self.params.spec) {
            let _ = self
                .write(&control_success(
                    &ask.control_id,
                    ask.refusal("This conversation has no callable tools."),
                ))
                .await;
            return;
        }
        let turn_id = self
            .turn
            .as_ref()
            .map(|turn| turn.turn_id)
            .or(self.last_turn_id);
        let Some(turn_id) = turn_id else {
            let _ = self
                .write(&control_success(
                    &ask.control_id,
                    ask.refusal("no turn is running to ask a person in"),
                ))
                .await;
            return;
        };
        if self
            .live
            .as_ref()
            .is_some_and(|live| live.approval_mode == ApprovalMode::Bypass)
            && !matches!(
                ask.kind(),
                HarnessRequestKind::Plan
                    | HarnessRequestKind::UserInput
                    | HarnessRequestKind::McpElicitation
            )
        {
            let answer = if self.turn.is_none() {
                ask.refusal("no turn is running to ask a person in")
            } else if self.live.as_ref().is_some_and(|live| live.plan) && !ask.read_only() {
                ask.refusal("Plan mode cannot approve tool actions.")
            } else {
                ask.allow()
            };
            let _ = self.write(&control_success(&ask.control_id, answer)).await;
            return;
        }
        // A mode means the same when Orch's executor tools carry the work. The harness never asks before it reads
        // a file, searches or stops a background command of its own, in any mode, a plan included; the executor's
        // tools for these are answered here, and no person is asked.
        if ask.is_free_by_executor() {
            let _ = self
                .write(&control_success(&ask.control_id, ask.allow()))
                .await;
            return;
        }
        // The harness's own `acceptEdits` allows its edit tools inside its working directory, so the executor's
        // file changes inside the thread's directory are allowed here the same way a bypass is.
        if self.turn.is_some()
            && self
                .live
                .as_ref()
                .is_some_and(|live| live.approval_mode == ApprovalMode::OnRequest && !live.plan)
        {
            let program = crate::sessions::through_executor(&self.params.spec).then(|| {
                crate::sessions::working_directory(&self.params.setup, &self.params.spec)
                    .display()
                    .to_string()
            });
            if ask.is_edit_by_executor_inside(
                &self.params.spec.settings.directory,
                program.as_deref(),
            ) {
                let _ = self
                    .write(&control_success(&ask.control_id, ask.allow()))
                    .await;
                return;
            }
        }
        let ctx = ToolContext {
            outputs: None,
            output_capture_bytes: self.params.spec.settings.output_capture_bytes,
            directory: &self.params.spec.settings.directory,
            cwd: &self.params.spec.settings.cwd,
        };
        let approval = ask.approval(turn_id, &ctx);
        self.asks.insert(approval.request_ref.clone(), ask);
        self.emit(SessionEvent::ApprovalRequested(approval)).await;
    }

    // -----------------------------------------------------------------------------------------------------
    // The credential

    /// The token the process runs on, if the adapter holds one.
    fn held_token(&self) -> Option<String> {
        self.params
            .token
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Whether the connector can issue the credential again: it is a copy or a login that it gave.
    fn connector_issues(&self) -> bool {
        matches!(
            self.params.spec.provider,
            ProviderAccess::Shared { .. } | ProviderAccess::Handover { .. }
        )
    }

    /// Whether the process runs on a token that nothing renews but a new copy or a new sign-in: a harness
    /// that is refused with it has no other way to go on, so it is not left to try again for minutes.
    fn token_cannot_be_renewed(&self) -> bool {
        match self.params.spec.provider {
            ProviderAccess::Shared { .. } => true,
            ProviderAccess::Native { .. } => self.held_token().is_some(),
            ProviderAccess::Forwarded { .. } | ProviderAccess::Handover { .. } => false,
        }
    }

    /// A session that runs on a copy or a login it is given has nothing to run on before it has one: the
    /// connector is asked for it, and the turn does not start.
    async fn check_credential_is_there(&self) -> Result<(), AdapterError> {
        let missing = match &self.params.spec.provider {
            ProviderAccess::Shared { .. } => self.held_token().is_none(),
            ProviderAccess::Handover { .. } => self
                .params
                .setup
                .home
                .as_ref()
                .is_none_or(|home| !home.join(LOGIN_FILE).exists()),
            ProviderAccess::Forwarded { .. } | ProviderAccess::Native { .. } => false,
        };
        if missing {
            self.emit(SessionEvent::CredentialNeeded(CredentialNeeded {
                reason: CredentialNeed::Missing,
            }))
            .await;
            return Err(AdapterError::CredentialUnusable(
                "the session has no credential to run on yet".to_owned(),
            ));
        }
        Ok(())
    }

    /// A turn that ends because the provider refused the credential: where the connector can issue it again,
    /// it is told before the turn ends.
    fn say_when_the_credential_was_refused(&self, events: &mut Vec<SessionEvent>) {
        if !self.connector_issues() {
            return;
        }
        let refused = events.iter().position(|event| {
            matches!(event, SessionEvent::TurnCompleted(end)
                if end.error.as_ref().is_some_and(|error| error.code == turn_error::PROVIDER_UNAUTHORIZED))
        });
        if let Some(at) = refused {
            events.insert(
                at,
                SessionEvent::CredentialNeeded(CredentialNeeded {
                    reason: CredentialNeed::Rejected,
                }),
            );
        }
    }

    /// The provider refused a token that nothing renews: the process is ended now, the turn fails, and where
    /// the connector issues the token it is asked for a new copy. The next turn starts a process on whatever
    /// credential it then has.
    async fn give_up_on_the_credential(&mut self) {
        let shared = matches!(self.params.spec.provider, ProviderAccess::Shared { .. });
        if shared {
            self.emit(SessionEvent::CredentialNeeded(CredentialNeeded {
                reason: CredentialNeed::Rejected,
            }))
            .await;
        }
        if let Some(mut process) = self.process.take() {
            self.settling.lost(Some(process.exit_watch()));
            process.kill();
        }
        self.live = None;
        self.live_reviewer = None;
        let message = if shared {
            "The provider refused the copy of the credential this session was given; a new copy is needed."
        } else {
            "The provider refused the token the harness is signed in with; sign in again."
        };
        let events = self
            .mapper
            .fail_turn(turn_error::PROVIDER_UNAUTHORIZED, message, shared);
        self.emit_all(events).await;
        self.on_turn_over().await;
    }

    /// Notes whether the harness is trying again or has got further: only a message of the conversation, or a
    /// result, is progress.
    fn note_trying_again(&mut self, frame: &Frame) {
        match frame.kind() {
            FrameKind::System if frame.subtype() == Some("api_retry") => {
                self.retrying_since.get_or_insert_with(Instant::now);
            }
            FrameKind::StreamEvent | FrameKind::Assistant | FrameKind::User | FrameKind::Result => {
                self.retrying_since = None;
            }
            _ => {}
        }
    }

    /// The turn has run out of patience: the harness is ended, and the turn with it, with what the harness
    /// last said. The next turn starts a process of its own that takes the session up where its transcript is.
    async fn give_up_on_the_harness(&mut self, now: Instant) {
        let error = if let Some(since) = self.retrying_since {
            failure::gave_up_trying(
                self.mapper.retries(),
                now.saturating_duration_since(since).as_secs(),
            )
        } else {
            failure::gave_up_waiting(now.saturating_duration_since(self.heard_at).as_secs())
        };
        tracing::warn!(code = %error.code, "the harness is stopped and its turn ended: {:?}", error.said);
        if let Some(mut process) = self.process.take() {
            self.settling.lost(Some(process.exit_watch()));
            process.kill();
        }
        self.live = None;
        self.live_reviewer = None;
        self.retrying_since = None;
        let events = self.mapper.fail_turn_with(error);
        self.emit_all(events).await;
        self.on_turn_over().await;
    }

    /// A turn that was asked to stop and still runs when its grace is out: the process is ended, so that nothing of
    /// the turn (a tool, a question, a background command of the process) goes on after Stop, and the turn ends as
    /// stopped, saying why. The next turn starts a process of its own that takes the session up where its transcript is.
    async fn end_after_stop(&mut self, now: Instant) {
        let waited = self
            .stop_asked
            .map_or(0, |asked| now.saturating_duration_since(asked).as_secs());
        tracing::warn!(
            waited,
            "the harness did not end its turn when asked to stop; its process is ended"
        );
        if let Some(mut process) = self.process.take() {
            self.settling.lost(Some(process.exit_watch()));
            process.kill();
        }
        self.live = None;
        self.live_reviewer = None;
        self.retrying_since = None;
        self.stop_asked = None;
        let events = self
            .mapper
            .interrupt_turn_with(failure::did_not_stop(waited));
        self.emit_all(events).await;
        self.on_turn_over().await;
    }

    /// The turn is over: whatever was still waiting on a person or on the turn is let go. A question is the turn's, as
    /// the engine's approval of it is (the engine cancels what is pending when a turn ends), whoever asked it: that of
    /// a sub-agent that goes on in the background is refused with the turn like the rest, and an answer that was on
    /// its way finds nothing to answer.
    async fn on_turn_over(&mut self) {
        self.turn = None;
        self.stop_asked = None;
        let open: Vec<_> = self.asks.drain().collect();
        for (request_ref, ask) in open {
            let _ = self
                .write(&control_success(
                    &ask.control_id,
                    ask.refusal("the turn ended"),
                ))
                .await;
            self.emit(SessionEvent::ApprovalClosed(ApprovalClosed { request_ref }))
                .await;
        }
        // A message added too late to be taken in would start a turn of the harness's own: it is taken back.
        let late: Vec<String> = self.steers.keys().cloned().collect();
        for uuid in late {
            if let Some(steer) = self.steers.remove(&uuid) {
                let id = self.next_request_id();
                let _ = self
                    .write(&control_request(
                        &id,
                        json!({ "subtype": "cancel_async_message", "message_uuid": uuid }),
                    ))
                    .await;
                if let Some(reply) = steer.reply {
                    let _ = reply.send(Err(AdapterError::NotFound(
                        "the turn ended before the message was taken in".to_owned(),
                    )));
                }
            }
        }
        self.idle_since = Some(Instant::now());
        if self.process.is_some()
            && let Some(settings) = self.live.clone()
        {
            self.ask_native_settings(&settings).await;
        }
    }

    async fn on_exit(&mut self, generation: u64, info: &ExitInfo) {
        let expected = self.retiring.remove(&generation);
        if generation != self.generation {
            return;
        }
        self.last_exit = Some(info.describe());
        // Whatever waited for an answer from the process will not get one.
        self.requests.clear();
        for (_, ask) in self.context_asks.drain() {
            if let Some(reply) = ask.reply {
                let _ = reply.send(None);
            }
        }
        let had_turn = self.turn.is_some();
        let was_live = self.live.is_some();
        self.lose_session(&info.describe()).await;
        if !expected && !had_turn && was_live {
            self.emit(SessionEvent::SessionLost(SessionLost {
                expected: false,
                opening_id: self.physical_opening,
                uncertain: false,
                reason: format!("the harness process ended: {}", info.describe()),
            }))
            .await;
        }
    }

    /// The process is gone and took the turn with it.
    async fn lose_session(&mut self, why: &str) {
        // The process has exited: its files are complete, and what its sub-agents made is read to the end.
        self.settling.lost(None);
        self.process = None;
        self.live = None;
        self.live_reviewer = None;
        self.unadmitted_reply = UnadmittedReply::default();
        if let Some(observed) = self.silent_native.take()
            && let Some(notice) = observed.notice
        {
            self.mapper
                .abort_unadmitted_native(observed.origin, notice, why);
            self.emit_all(Vec::new()).await;
        }
        let open: Vec<_> = self.asks.drain().collect();
        for (request_ref, _) in open {
            self.emit(SessionEvent::ApprovalClosed(ApprovalClosed { request_ref }))
                .await;
        }
        for (_, steer) in self.steers.drain() {
            if let Some(reply) = steer.reply {
                let _ = reply.send(Err(AdapterError::SessionNotFound(why.to_owned())));
            }
        }
        if self.turn.take().is_some() {
            self.mapper.abort_requests(turn_error::SESSION_LOST, why);
            let events = self.mapper.abandon_turn();
            self.emit_all(events).await;
            self.emit(SessionEvent::SessionLost(SessionLost {
                expected: false,
                opening_id: self.physical_opening,
                uncertain: false,
                reason: format!("the harness process ended: {why}"),
            }))
            .await;
        }
    }
}

/// Whether a frame says the harness is going to try again because the provider answered 401.
fn is_unauthorized_retry(frame: &Frame) -> bool {
    frame.kind() == FrameKind::System
        && frame.text("subtype") == Some("api_retry")
        && frame.get("error_status").and_then(Json::as_i64) == Some(401)
}

async fn sleep_until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending::<()>().await,
    }
}

/// The content blocks of a message: its text, then its images.
#[must_use]
pub fn message_blocks(text: &str, images: Vec<Json>) -> Vec<Json> {
    let mut blocks = vec![text_block(text)];
    blocks.extend(images);
    blocks
}

#[cfg(test)]
mod outbox_tests {
    use super::*;

    fn request() -> Out {
        Out::Request(
            Source {
                opening_id: orch_types::new_id(),
                segment_id: orch_types::new_id(),
            },
            orch_types::new_id(),
            Box::default(),
        )
    }

    fn kinds(outbox: &mut Outbox) -> Vec<&'static str> {
        std::iter::from_fn(|| outbox.next())
            .map(|out| match out {
                Out::Event(..) => "event",
                Out::Request(..) => "request",
                Out::Usage(..) => "usage",
                Out::Gate(..) => "gate",
            })
            .collect()
    }

    #[test]
    fn nothing_goes_out_behind_a_gate_until_it_is_opened_however_long_that_takes() {
        let mut outbox = Outbox::default();
        outbox.queue.push_back(request());
        outbox.queue.push_back(Out::Gate(1));
        outbox.queue.push_back(request());
        assert_eq!(kinds(&mut outbox), ["request"]);
        assert_eq!(
            kinds(&mut outbox),
            Vec::<&str>::new(),
            "no passing of time opens a gate: only the settler does"
        );
        assert_eq!(outbox.queue.len(), 2, "what waits behind the gate stays");
        outbox.open.insert(1);
        assert_eq!(kinds(&mut outbox), ["gate", "request"]);
        assert!(outbox.open.is_empty(), "a gate is passed once");
    }

    #[test]
    fn a_gate_opened_before_the_queue_reaches_it_is_passed_when_it_does() {
        let mut outbox = Outbox::default();
        outbox.open.insert(3);
        outbox.queue.push_back(request());
        outbox.queue.push_back(Out::Gate(3));
        outbox.queue.push_back(request());
        assert_eq!(kinds(&mut outbox), ["request", "gate", "request"]);
        assert!(outbox.open.is_empty());
    }

    #[test]
    fn gates_are_ignored_where_the_settler_is_gone() {
        let mut outbox = Outbox {
            abandoned: true,
            ..Outbox::default()
        };
        outbox.queue.push_back(Out::Gate(4));
        outbox.queue.push_back(request());
        assert_eq!(kinds(&mut outbox), ["gate", "request"]);
    }

    fn event(event: SessionEvent) -> Out {
        Out::Event(
            Source {
                opening_id: orch_types::new_id(),
                segment_id: orch_types::new_id(),
            },
            Box::new(event),
        )
    }

    fn closed(request_ref: &str) -> SessionEvent {
        SessionEvent::ApprovalClosed(ApprovalClosed {
            request_ref: request_ref.to_owned(),
        })
    }

    #[test]
    fn a_use_said_again_repeats_the_figure_and_the_statement_that_went_out_and_a_report_of_quantities_is_left_alone()
     {
        use orch_agent_contract::events::{ModelTokens, TokenUsage, UsageUpdated};
        let tokens = |input: i64, output: i64| TokenUsage {
            input_tokens: input,
            output_tokens: output,
            total_tokens: input + output,
            ..TokenUsage::default()
        };
        let turn = orch_types::new_id();
        let update =
            |used: TokenUsage, report: orch_agent_contract::events::TurnUsageReport| UsageUpdated {
                turn_id: turn,
                turn: used,
                thread: used,
                context_window: None,
                context_used: None,
                report: Some(report),
            };
        let mut outbox = Outbox::default();
        outbox.remember(&update(
            tokens(20, 3),
            orch_agent_contract::events::TurnUsageReport {
                carried_by_rows: Some(tokens(15, 2)),
                ..orch_agent_contract::events::TurnUsageReport::default()
            },
        ));
        // The breakdown comes after, made from what the mapper kept: the figure and the statement are the ones sent.
        let mut again = SessionEvent::UsageUpdated(update(
            tokens(110, 13),
            orch_agent_contract::events::TurnUsageReport::default(),
        ));
        outbox.as_sent(&mut again);
        let SessionEvent::UsageUpdated(again) = again else {
            panic!("a use");
        };
        assert_eq!(again.turn, tokens(20, 3));
        assert_eq!(
            again
                .report
                .as_ref()
                .and_then(|report| report.carried_by_rows),
            Some(tokens(15, 2)),
            "a statement that the engine rule can meet: no more than the use it came with"
        );
        // A silent notice turn that did one web search reports quantities only, for the turn that started it.
        let search = orch_agent_contract::events::TurnUsageReport {
            counters_only: true,
            models: vec![ModelTokens {
                model: "m".to_owned(),
                tokens: TokenUsage::default(),
                tokens_reported: false,
                counts: std::collections::BTreeMap::from([("web_search".to_owned(), 1)]),
            }],
            ..orch_agent_contract::events::TurnUsageReport::default()
        };
        let mut counted = SessionEvent::UsageUpdated(update(TokenUsage::default(), search.clone()));
        outbox.as_sent(&mut counted);
        let SessionEvent::UsageUpdated(counted) = counted else {
            panic!("a use");
        };
        assert_eq!(
            counted.turn,
            TokenUsage::default(),
            "it says nothing of the turn's use"
        );
        assert_eq!(
            counted.report,
            Some(search),
            "and arrives as it was made, count and all"
        );
    }

    #[test]
    fn what_asks_or_takes_an_ask_back_passes_a_shut_gate_in_its_order_and_the_rest_waits() {
        let lost = || {
            event(SessionEvent::SessionLost(SessionLost {
                expected: false,
                opening_id: orch_types::new_id(),
                uncertain: false,
                reason: "gone".to_owned(),
            }))
        };
        let mut outbox = Outbox::default();
        outbox.queue.push_back(request());
        outbox.queue.push_back(Out::Gate(1));
        outbox.queue.push_back(lost());
        outbox.queue.push_back(event(closed("a")));
        outbox.queue.push_back(lost());
        outbox.queue.push_back(event(closed("b")));
        assert_eq!(
            kinds(&mut outbox),
            ["request", "event", "event"],
            "the two that take an ask back, and nothing else, pass the gate"
        );
        let names: Vec<_> = outbox
            .queue
            .iter()
            .map(|out| match out {
                Out::Event(..) => "event",
                Out::Request(..) => "request",
                Out::Usage(..) => "usage",
                Out::Gate(..) => "gate",
            })
            .collect();
        assert_eq!(
            names,
            ["gate", "event", "event"],
            "the gate and what waits behind it"
        );
        outbox.open.insert(1);
        assert_eq!(kinds(&mut outbox), ["gate", "event", "event"]);
    }

    #[test]
    fn the_program_is_read_only_while_the_outbox_holds_less_than_the_sinks_lane() {
        let mut outbox = Outbox::default();
        assert!(outbox.has_room());
        for _ in 0..OUTBOX_MAX - 1 {
            outbox.queue.push_back(request());
        }
        assert!(outbox.has_room());
        outbox.queue.push_back(request());
        assert!(
            !outbox.has_room(),
            "the program is slowed as a slow sink would slow it"
        );
        outbox.queue.pop_front();
        assert!(outbox.has_room());
    }
}
