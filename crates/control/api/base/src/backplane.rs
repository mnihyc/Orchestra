//! Gateway authentication, machine presence and command/event routing.
//!
//! Gateways dial in, one connection each, and say which machines they hold.
//! [`Link`] is what the rest of the API sees of them: it asks whether a
//! session may start, keeps for each machine one [`ControllerLink`] built
//! from the cursors in the database, writes presence, takes a machine's
//! events in and sends its commands out.
//!
//! **Events.** A machine's events are applied in one transaction together
//! with the move of the stream's cursor, and only after that commits is the
//! machine told, so a stream that is cut at any point is taken in once and in
//! order. What an event changes is for whoever registers an [`EventApplier`];
//! this module itself keeps only what a machine says about itself.
//!
//! **Commands.** Commands are rows ([`crate::dispatch`]); here they are put
//! on the wire whenever the machine has a session, with the references in
//! them replaced by a value sealed to the machine or by a ticket signed then.
//!
//! **Sessions.** A gateway holds the session and tells the API about it; a
//! gateway that goes away takes its sessions with it, and the machines are
//! offline until a gateway says again that it holds them.

use crate::certificates::CertificateService;

use crate::certificates::CertificateSettings;

use crate::dispatch::Dispatcher;

use crate::dispatch::SecretSource;

use crate::dispatch::StoredSecrets;

use crate::tickets::Tickets;

use async_trait::async_trait;

use axum::extract::ws::Message;

use axum::extract::ws::WebSocket;

use bytes::Bytes;

use chrono::DateTime;

use chrono::Utc;

use futures::future::BoxFuture;

use futures::SinkExt;

use futures::StreamExt;

use orch_config::ServerConfig;

use orch_db::audit::Actor;

use orch_db::audit::Origin;

use orch_db::queries::link as queries;

use orch_db::queries::resources;

use orch_db::secrets::MasterKey;

use orch_db::Conn;

use orch_db::Db;

use orch_db::DbError;

use orch_link::commands::CommandHandle;

use orch_link::commands::Progress;

use orch_link::controller::ControllerLink;

use orch_link::controller::Notice;
use orch_link::framing::{
    LinkMeter, MessageAssembly, MessageSink, Refused, TransportError, backplane_queues, write_loop,
};

use orch_link::streams::Delivery;

use orch_link::tunnels::terminal::ApiOut;

use orch_link::tunnels::terminal::TerminalHub;

use orch_link_contract::backplane::ApiHello;

use orch_link_contract::backplane::AuthQuery;

use orch_link_contract::backplane::AuthReply;

use orch_link_contract::backplane::BackplaneData;

use orch_link_contract::backplane::BackplaneFrame;

use orch_link_contract::backplane::Down;

use orch_link_contract::backplane::DownFrame;

use orch_link_contract::backplane::Kick;

use orch_link_contract::backplane::MachineDown;

use orch_link_contract::backplane::MachineUp;

use orch_link_contract::backplane::STATS_EVERY_SECS;

use orch_link_contract::backplane::Stats;

use orch_link_contract::backplane::UpFrame;

use orch_link_contract::commands::Cmd;

use orch_link_contract::commands::{CommandError, CommandKind};

use orch_link_contract::commands::ErrorCode;

use orch_link_contract::commands::SerialKey;

use orch_link_contract::commands::SessionResync;

use orch_link_contract::events::Event;

use orch_link_contract::events::EventKind;

use orch_link_contract::frames;

use orch_link_contract::frames::{PartFrame, Text};

use orch_link_contract::session::Role;

use orch_link_contract::streams::Eph;

use orch_link_contract::streams::ResetReason;

use orch_link_contract::streams::Stream;

use orch_link_contract::version::ByeCode;

use orch_link_contract::version::ConnectorVersions;

use orch_link_contract::version::Limits;

use orch_link_contract::version::MAX_CHANNELS;

use orch_link_contract::version::RejectCode;

use orch_pki::PkiError;

use orch_pki::ca::CertificateAuthority;

use orch_types::Clock;

use orch_types::Id;

use orch_types::Json;

use orch_types::Seq;

use orch_types::Time;

use std::collections::BTreeMap;

use std::collections::HashMap;

use std::collections::HashSet;

use std::net::IpAddr;

use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU64;

use std::sync::atomic::Ordering;

use std::sync::Arc;

use std::sync::Mutex;

use std::sync::MutexGuard;

use std::sync::PoisonError;

use std::time::Duration;

use tokio::sync::OnceCell;

use tokio::sync::broadcast;

use tokio::sync::mpsc;

use tokio_util::sync::CancellationToken;
/// The release a system states as its own when it is run without a build of its own, such as one made for a
/// test: the first release, which spoke this protocol. A system takes in the connectors of its release and of
/// the ones after it, so this one accepts every connector.
pub const FIRST_CONNECTOR_VERSION: &str = "0.1.0";

/// The share of a new measurement of a machine's rate in the average the
/// system keeps. A quarter: a rate is noisy, and one slow report is not a
/// slow link.
pub const RATE_WEIGHT: f64 = 0.25;

/// The most bytes of one live frame: the figure that pages and transient messages kept for the browser are
/// measured against. What the backplane carries between a gateway and the system is not held to it: that is
/// a machine's largest message whole, and the setting of the link says how large (`Limits::backplane_bytes`).
pub const MAX_BACKPLANE_FRAME_BYTES: usize = 4 * 1024 * 1024;

/// What the type `"t":"cmd",` adds to a command written as a frame: the machine's session is sent the command
/// with its type in front of its members.
const COMMAND_FRAME_TAG_BYTES: usize = 10;

// JSON framing adds a type name, request reference and separators around a local reply.
// Reserve more than that fixed envelope before accepting a complete canonical DTO.
const PORT_LOCAL_ENVELOPE_BYTES: usize = 128;

/// How long a gateway has to say who it is after it connected.
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

/// How often the system looks at the clocks of its commands, and at which
/// machines have lost their gateway.
const TICK_EVERY: Duration = Duration::from_secs(1);

/// How many ticks pass between two looks for commands that no machine took
/// in time, on machines whose link is not loaded.
const SWEEP_EVERY_TICKS: u32 = 10;

/// How long a connected machine's last-seen time may stand before it is written again: once a
/// minute keeps it within a minute and a quarter of the truth (with the gateway's figures every
/// fifteen seconds) for one write a minute per machine, not one per figure.
const SEEN_EVERY_SECS: i64 = 60;

/// How often the system pings a gateway, in the absence of anything else the
/// gateway says: its own figures come at this pace.
const PING_EVERY: Duration = Duration::from_secs(STATS_EVERY_SECS as u64);

/// How many of these silences end a gateway's connection.
const DEAD_AFTER_PINGS: u32 = 3;

/// How many measurements wait for a subscriber before the slow ones are
/// told they missed some.
const REPORT_BACKLOG: usize = 1024;

/// How many deliveries of one machine are applied at once, each in a transaction of its own and each of
/// another stream: eight times what one at a time takes in, and a quarter of the API's pooled connections
/// as shipped (32), so that one busy machine leaves the rest of the pool to people and to other machines.
const DELIVERIES_AT_ONCE: usize = 8;

/// How many frames of one machine are taken in at once, each of another stream: the same share of the
/// pool as its deliveries, for the frames whose source is checked against the database.
const FRAMES_AT_ONCE: usize = 8;

/// Command results keep their own ordered persistence task without delaying the gateway's reader.
const COMMAND_RESULTS_QUEUE: &str = "command_results";

/// How long a stream of a machine keeps its task with nothing to take in: longer than the pauses of a
/// session that works, short enough that the tasks of sessions that ended go.
const STREAM_IDLE: Duration = Duration::from_secs(30);

/// How long a session stream whose source was checked is taken from its machine without asking the
/// database again: a minute, against a binding that changes when a thread moves to another machine. The
/// check here only keeps another machine's frames out of the stream's order; whatever a delivery does is
/// checked again in its own transaction (`apply_delivery`), so a frame let in on an older word is refused
/// there and counted.
const STREAM_TRUST: Duration = Duration::from_secs(60);

/// How many trusted streams a machine's link keeps before it forgets those whose word is old: far more
/// sessions than one machine runs at once.
const TRUSTED_STREAMS_KEPT: usize = 4096;

/// How many frames of one stream are remembered as come and not taken in: more than a stream's window
/// lets a machine have on the wire in frames of a few events; past it the oldest are forgotten, and
/// only what is said of how long frames waited is the poorer for it.
const ARRIVALS_KEPT: usize = 1024;

/// Registration waits for initial facts instead of treating an empty report as a local policy refusal.
pub fn require_facts(facts: &Json) -> crate::middleware::requests::ApiResult<()> {
    if facts.get("adapters").and_then(Json::as_array).is_none() {
        return Err(crate::middleware::requests::ApiError::new(
            orch_api_contract::common::ErrorCode::SourceOffline,
            "the machine is waiting to report its initial facts",
        )
        .with("reason", "machine_facts_pending"));
    }
    Ok(())
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

// ---------------------------------------------------------------- applying events

/// Why events could not be applied.
#[derive(Debug, thiserror::Error)]
pub enum ApplyError {
    /// The database failed.
    #[error("{0}")]
    Db(#[from] DbError),
    /// The effects could not be applied for another reason; the events are
    /// sent again.
    #[error("{0}")]
    Other(String),
}

/// What an event changes. Called for each delivery inside the transaction in
/// which the stream's cursor is moved, so that the effects and the cursor
/// happen together or not at all; whatever it returns as an error rolls the
/// transaction back and the machine sends the events again. It must be safe
/// to run twice on the same events, as the rules of the link allow.
#[async_trait]
pub trait EventApplier: Send + Sync {
    /// Retains the reason before a deterministic refusal is acknowledged and later events continue.
    async fn storage_gap(
        &self,
        conn: &mut Conn,
        machine: Id,
        delivery: &Delivery,
        code: &str,
    ) -> Result<(), ApplyError> {
        for event in &delivery.events {
            orch_db::queries::machine_streams::record_storage_gap(
                conn,
                machine,
                &delivery.stream.to_string(),
                event.seq,
                code,
                event.at.get(),
            )
            .await?;
        }
        Ok(())
    }
    /// Learns installed harness descriptors from committed facts, outside the event transaction.
    async fn discover(&self, _machine: Id, _retry: bool) -> Result<(), ApplyError> {
        Ok(())
    }

    /// Starts follow-up work only after the delivery and its effects have committed.
    fn committed(&self, _machine: Id, _delivery: &Delivery) {}

    /// A committed physical update fence ended, successfully or with a refusal/failure.
    fn component_update_finished(&self, _machine: Id) {}

    /// Retains factual accounting from an actual machine reply before its journal
    /// is acknowledged, including replies to already cancelled commands.
    async fn command_reply(
        &self,
        _tx: &mut Conn,
        _machine: Id,
        _reply: &orch_link_contract::commands::CmdRes,
    ) -> Result<(), ApplyError> {
        Ok(())
    }

    /// Applies the events of one delivery, in their order.
    async fn apply(
        &self,
        tx: &mut Conn,
        machine: Id,
        delivery: &Delivery,
    ) -> Result<(), ApplyError>;

    /// The machine said that events of a stream are gone; the cursor was
    /// set in the same transaction.
    async fn reset(
        &self,
        _tx: &mut Conn,
        _machine: Id,
        _stream: &Stream,
        _reason: ResetReason,
    ) -> Result<(), ApplyError> {
        Ok(())
    }
}

/// The applier that records nothing but the cursor: what stands until the
/// thread engine and the others register theirs.
#[derive(Debug, Clone, Copy, Default)]
pub struct RecordsCursorsOnly;

#[async_trait]
impl EventApplier for RecordsCursorsOnly {
    async fn apply(&self, _: &mut Conn, _: Id, _: &Delivery) -> Result<(), ApplyError> {
        Ok(())
    }
}

/// A measurement that a machine sent and the system does not keep.
#[derive(Debug, Clone)]
pub struct Report {
    /// The machine.
    pub machine_id: Id,
    /// The measurement.
    pub eph: Eph,
}

// ---------------------------------------------------------------- settings

/// What the link states to gateways and machines.
#[derive(Debug, Clone)]
pub struct LinkSettings {
    /// Placement samples expire on the existing live-link silence horizon.
    pub placement_sample_max_age_secs: u64,
    /// Close unused auxiliary transports after this operator-selected interval.
    pub tunnel_session_idle_secs: u64,
    /// The limits every session states.
    pub limits: Limits,
    /// The connector builds the system accepts and prefers.
    pub versions: ConnectorVersions,
}

impl LinkSettings {
    /// The settings a deployment's configuration gives, for a release of
    /// `release_version`: that is the build the system would have every
    /// machine run.
    #[must_use]
    pub fn from_config(config: &ServerConfig, release_version: &str) -> Self {
        let limits = Limits {
            max_frame_bytes: u32::try_from(config.link.max_frame_bytes)
                .unwrap_or(Limits::default().max_frame_bytes),
            max_message_bytes: u32::try_from(config.link.max_message_bytes)
                .unwrap_or(Limits::default().max_message_bytes),
            tunnel_window_bytes: u32::try_from(config.link.tunnel_window_bytes)
                .unwrap_or(Limits::default().tunnel_window_bytes),
            max_channels: MAX_CHANNELS,
            ports: orch_link::ports::limits_of(&config.link),
        };
        Self {
            placement_sample_max_age_secs: config.link.dead_after_secs,
            tunnel_session_idle_secs: config.link.tunnel_session_idle_secs,
            limits,
            versions: ConnectorVersions::of_release(release_version),
        }
    }

    /// The oldest connector this system accepts: the figure its gateways refuse older connectors by,
    /// and the one a page names when a machine has to update.
    #[must_use]
    pub fn connector_minimum(&self) -> &str {
        &self.versions.min
    }
}

// ---------------------------------------------------------------- gateway connections

/// The backplane uses the same paced and ordered writer as machine sessions.
struct ApiBackplaneSink(futures::stream::SplitSink<WebSocket, Message>);

#[async_trait]
impl MessageSink for ApiBackplaneSink {
    async fn ready(&mut self) {
        let _ = futures::future::poll_fn(|cx| {
            futures::Sink::poll_ready(std::pin::Pin::new(&mut self.0), cx)
        })
        .await;
    }
    async fn send(&mut self, message: orch_link::framing::Message) -> Result<(), TransportError> {
        let message = match message {
            orch_link::framing::Message::Text(text) => Message::Text(text.into()),
            orch_link::framing::Message::Binary(bytes) => Message::Binary(bytes),
        };
        self.0
            .send(message)
            .await
            .map_err(|error| TransportError::Io(error.to_string()))
    }
    async fn ping(&mut self) -> Result<(), TransportError> {
        self.0
            .send(Message::Ping(Bytes::new()))
            .await
            .map_err(|error| TransportError::Io(error.to_string()))
    }
    async fn close(&mut self) {
        let _ = self.0.close().await;
    }
}

/// What is sent to a gateway.
#[derive(Debug)]
enum Outbound {
    Frame(Box<BackplaneFrame>),
    Data(Bytes),
    Datagram {
        machine: Id,
        packet: orch_link::ports::Datagram,
    },
}

#[cfg(feature = "test-observers")]
impl Outbound {
    fn observed_bytes(&self) -> Option<usize> {
        match self {
            Self::Frame(frame) => frames::encode(frame.as_ref(), usize::MAX)
                .ok()
                .map(|text| text.len()),
            Self::Data(bytes) => Some(bytes.len()),
            Self::Datagram { machine, packet } => {
                orch_link_contract::ports::BackplanePortDatagram {
                    machine_id: *machine,
                    datagram: packet.frame.clone(),
                }
                .encode()
                .ok()
                .map(|bytes| bytes.len())
            }
        }
    }
}

/// One connection of a gateway to the system.
pub struct GatewayConn {
    generation: u64,
    out: mpsc::UnboundedSender<Outbound>,
    closed: CancellationToken,
    stats: Mutex<Option<Stats>>,
    /// When the gateway's process started, as its hello said; when it connected, where it did not.
    started_at: orch_types::Time,
    #[cfg(feature = "test-observers")]
    observed: Arc<orch_link::test_observers::QueueGauge>,
}

impl std::fmt::Debug for GatewayConn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GatewayConn")
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

impl GatewayConn {
    fn send_datagram(&self, machine: Id, packet: orch_link::ports::Datagram) -> bool {
        self.send_outbound(Outbound::Datagram { machine, packet })
    }
    fn send(&self, frame: BackplaneFrame) -> bool {
        self.send_outbound(Outbound::Frame(Box::new(frame)))
    }

    fn send_data(&self, data: &BackplaneData) -> bool {
        match data.encode() {
            Ok(bytes) => self.send_outbound(Outbound::Data(bytes)),
            Err(_) => false,
        }
    }

    fn send_outbound(&self, message: Outbound) -> bool {
        #[cfg(feature = "test-observers")]
        let bytes = message.observed_bytes();
        #[cfg(feature = "test-observers")]
        self.observed.enqueue(bytes);
        let sent = self.out.send(message).is_ok();
        #[cfg(feature = "test-observers")]
        if !sent {
            self.observed.failed_enqueue(bytes);
        }
        sent
    }
}

/// Where a machine's session is: the gateway that holds it.
#[derive(Clone)]
struct SessionRoute {
    gateway: Arc<GatewayConn>,
    session_id: Id,
    fingerprint: Option<String>,
    ip: Option<IpAddr>,
}

/// How far a command's state has been written down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mirrored {
    Queued,
    Sent,
    Accepted,
    Running,
    Released,
    Over,
}

impl Mirrored {
    fn of(progress: &Progress) -> Self {
        match progress {
            Progress::Queued => Self::Queued,
            Progress::Sent => Self::Sent,
            Progress::Accepted => Self::Accepted,
            Progress::Running => Self::Running,
            Progress::Released => Self::Released,
            Progress::Succeeded(_)
            | Progress::Failed(_)
            | Progress::Expired
            | Progress::Cancelled => Self::Over,
        }
    }
}

struct Tracked {
    handle: CommandHandle,
    mirrored: Mirrored,
}

#[derive(Default)]
struct EntryState {
    database_retries: HashMap<String, orch_engine::database_retry::Episode>,
    rejected_events: HashMap<String, (i64, String)>,
    gateway_samples: Option<tunnel_routing::GatewaySamples>,
    route: Option<SessionRoute>,
    pending_fingerprint: Option<String>,
    supports_tunnel_attachments: bool,
    tracked: HashMap<Id, Tracked>,
    /// Explicit request-owned observations have no durable queue row or replay body.
    observations: HashMap<Id, Option<Json>>,
    discovering: bool,
    received_through: HashMap<String, i64>,
    discarded_through: HashMap<String, i64>,
    /// Commands put on the wire whose rows do not yet say so: the machine's mirror writes them.
    handed_over: Vec<Id>,
    /// The session streams whose source was last found to be this machine, and when ([`STREAM_TRUST`]).
    trusted: HashMap<String, std::time::Instant>,
    /// When the frames of each stream not taken in yet came, by the last number each carries, so that a
    /// delivery says how long its frames waited here ([`ARRIVALS_KEPT`] a stream at most; C-turns).
    arrived: HashMap<String, std::collections::VecDeque<(i64, std::time::Instant)>>,
}

/// A frame of a machine on its way to the machine's own task, with the gateway and the session it came by.
type UpItem = (Arc<GatewayConn>, Id, UpFrame);

/// The system's end of one machine: its link, where its session is, and the
/// commands it has not finished with.
pub struct MachineEntry {
    pub id: Id,
    pub controller: ControllerLink,
    state: Mutex<EntryState>,
    retired: CancellationToken,
    /// The tasks of the machine's streams, each taking its stream's frames in the order they came
    /// ([`Link::stream_loop`]): their sources are checked against the database there, never in the reader
    /// of a gateway, which serves every machine behind it, and no stream waits for another's.
    streams: Mutex<HashMap<String, mpsc::UnboundedSender<UpItem>>>,
    /// How many of the machine's frames are taken in at once ([`FRAMES_AT_ONCE`]).
    intake: Arc<tokio::sync::Semaphore>,
    /// Asks the machine's mirror ([`Link::mirror_loop`]) to write into the rows what its commands went
    /// through: handed over, acknowledged, answered.
    mirror: tokio::sync::Notify,
    /// How many of the machine's deliveries are applied at once ([`DELIVERIES_AT_ONCE`]).
    deliveries: Arc<tokio::sync::Semaphore>,
}

struct Observation<'a> {
    entry: &'a MachineEntry,
    id: Id,
}

impl Drop for Observation<'_> {
    fn drop(&mut self) {
        lock(&self.entry.state).observations.remove(&self.id);
    }
}

impl MachineEntry {
    fn observation(&self) -> Observation<'_> {
        let id = orch_types::new_id();
        lock(&self.state).observations.insert(id, None);
        Observation { entry: self, id }
    }

    pub fn owns_observation(&self, id: Id) -> bool {
        lock(&self.state).observations.contains_key(&id)
    }

    pub(crate) fn observation_facts(&self, id: Id) -> Option<Json> {
        lock(&self.state).observations.get(&id).cloned().flatten()
    }

    fn keep_observation_facts(&self, id: Id, facts: Json) {
        if let Some(accepted) = lock(&self.state).observations.get_mut(&id) {
            *accepted = Some(facts);
        }
    }

    fn route(&self) -> Option<SessionRoute> {
        lock(&self.state).route.clone()
    }

    /// Whether the machine has a session now.
    pub fn is_online(&self) -> bool {
        lock(&self.state).route.is_some()
    }

    /// Takes a command into the link and follows it.
    pub fn adopt(&self, cmd: Cmd, progress: Progress) {
        let id = cmd.id;
        let mut state = lock(&self.state);
        if state.tracked.contains_key(&id) {
            return;
        }
        let handle = self.controller.commands().adopt(cmd, progress);
        let mirrored = Mirrored::of(&handle.progress());
        state.tracked.insert(id, Tracked { handle, mirrored });
    }

    pub fn reconcile_terminal(&self, id: Id, terminal: Progress) {
        self.controller.commands().reconcile_terminal(id, terminal);
        self.mirror.notify_one();
    }
}

/// Why a machine has no link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum EntryError {
    /// The system does not know the machine, or it was deleted.
    #[error("the system does not know that machine")]
    Unknown,
    /// The machine was revoked.
    #[error("the machine was revoked")]
    Revoked,
    /// The database could not be asked.
    #[error("the database could not be asked")]
    Database,
}

impl From<DbError> for EntryError {
    fn from(error: DbError) -> Self {
        tracing::error!(%error, "a machine could not be looked up");
        Self::Database
    }
}

// ---------------------------------------------------------------- the link

/// A pending port report's machine, connection generation and reply channel.
type PortQuery = (
    Id,
    u64,
    Option<Id>,
    tokio::sync::oneshot::Sender<orch_api_contract::ports::PortConnectionList>,
);

pub struct LinkInner {
    tunnel_attachments: Mutex<HashMap<Id, tunnel_routing::PendingAttachment>>,
    tool_gateways: Mutex<HashMap<Id, tunnel_routing::ToolGateway>>,
    tool_ready: AtomicBool,
    tool_wait_ms: AtomicU64,
    tool_publish: Mutex<()>,
    port_queries: Mutex<HashMap<Id, PortQuery>>,
    pub(crate) db: Db,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) settings: LinkSettings,
    store_metrics: bool,
    machine_requests: Mutex<Option<Arc<dyn crate::machine_requests::Handler>>>,
    pub(crate) read_tools: Mutex<Option<Arc<dyn orch_engine::tools::read_tools::ReadTools>>>,
    machine_request_slots: Arc<tokio::sync::Semaphore>,
    port_local_slots: Arc<tokio::sync::Semaphore>,
    pub(crate) certificates: CertificateService,
    pub(crate) tickets: Tickets,
    pub(crate) secrets: Mutex<Arc<dyn SecretSource>>,
    applier: Mutex<Arc<dyn EventApplier>>,
    machines: Mutex<HashMap<Id, Arc<OnceCell<Arc<MachineEntry>>>>>,
    gateways: Mutex<HashMap<String, Arc<GatewayConn>>>,
    generations: AtomicU64,
    terminals: TerminalHub,
    terminal_out: Mutex<Option<mpsc::UnboundedReceiver<ApiOut>>>,
    #[cfg(feature = "test-observers")]
    terminal_observed: Mutex<Option<orch_link::test_observers::ReceiverLifetime>>,
    terminal_channels: Mutex<HashMap<Id, HashSet<u32>>>,
    pub(crate) finished: tokio::sync::Notify,
    /// The commands somebody waits for ([`crate::dispatch::Dispatcher::wait`]), each told by the mirror
    /// that writes its end: one ended command wakes its own waiters, not every waiter's read of its row.
    ended: Mutex<HashMap<Id, Arc<tokio::sync::Notify>>>,
    reports: broadcast::Sender<Report>,
    refusals: report_refusals::Refusals,
    pub(crate) shutdown: CancellationToken,
    started: Mutex<bool>,
}

/// What the rest of the API sees of the machines and the gateways: commands,
/// presence, certificates, tickets and terminals.
#[derive(Clone)]
pub struct Link {
    pub(crate) inner: Arc<LinkInner>,
}

impl std::fmt::Debug for Link {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Link").finish_non_exhaustive()
    }
}

/// What a link is made from.
pub struct LinkParts {
    /// The database.
    pub db: Db,
    /// Where the time comes from.
    pub clock: Arc<dyn Clock>,
    /// The deployment's configuration.
    pub config: Arc<ServerConfig>,
    /// The release the system is: the build every machine would run.
    pub release_version: String,
    /// The certificate authority.
    pub authority: Arc<CertificateAuthority>,
    /// The key that stored secrets are sealed under.
    pub master_key: MasterKey,
}

impl Link {
    pub fn serve_read_tools(&self, tools: Arc<dyn orch_engine::tools::read_tools::ReadTools>) {
        *lock(&self.inner.read_tools) = Some(tools);
    }
    pub fn serve_machine_requests(&self, handler: Arc<dyn crate::machine_requests::Handler>) {
        *lock(&self.inner.machine_requests) = Some(handler);
    }

    /// A link over `parts`. Nothing runs until [`Link::start`].
    #[must_use]
    pub fn new(parts: LinkParts) -> Self {
        let LinkParts {
            db,
            clock,
            config,
            release_version,
            authority,
            master_key,
        } = parts;
        let (terminal_tx, terminal_rx) = mpsc::unbounded_channel();
        #[cfg(feature = "test-observers")]
        let observed_terminal = orch_link::test_observers::QueueGauge::new("api.terminal_out");
        let terminals = TerminalHub::new(terminal_tx)
            .with_port_limits(orch_link::ports::limits_of(&config.link));
        #[cfg(feature = "test-observers")]
        let terminals = terminals.with_observer(Arc::clone(&observed_terminal));
        let (reports, _) = broadcast::channel(REPORT_BACKLOG);
        let certificates = CertificateService::new(
            db.clone(),
            Arc::clone(&clock),
            authority,
            CertificateSettings::from_config(&config),
        );
        let tickets = Tickets::new(
            orch_pki::tickets::TicketSigner::from_secret(master_key.link_ticket_seed()),
            Arc::clone(&clock),
        );
        let secrets: Arc<dyn SecretSource> = Arc::new(StoredSecrets::new(db.clone(), master_key));
        Self {
            inner: Arc::new(LinkInner {
                tunnel_attachments: Mutex::new(HashMap::new()),
                tool_gateways: Mutex::new(HashMap::new()),
                tool_ready: AtomicBool::new(false),
                tool_publish: Mutex::new(()),
                tool_wait_ms: AtomicU64::new(
                    orch_link_contract::tool_sessions::DEFAULT_ADMISSION_TIMEOUT_MS,
                ),
                port_queries: Mutex::new(HashMap::new()),
                tickets,
                settings: LinkSettings::from_config(&config, &release_version),
                store_metrics: config.metrics.store,
                machine_requests: Mutex::new(None),
                read_tools: Mutex::new(None),
                machine_request_slots: Arc::new(tokio::sync::Semaphore::new(
                    orch_link_contract::mcp_import::MAX_PENDING,
                )),
                port_local_slots: Arc::new(tokio::sync::Semaphore::new(
                    orch_link_contract::local_ports::LOCAL_CONCURRENT,
                )),
                db,
                clock,
                certificates,
                secrets: Mutex::new(secrets),
                applier: Mutex::new(Arc::new(RecordsCursorsOnly)),
                machines: Mutex::new(HashMap::new()),
                gateways: Mutex::new(HashMap::new()),
                generations: AtomicU64::new(1),
                terminals,
                terminal_out: Mutex::new(Some(terminal_rx)),
                #[cfg(feature = "test-observers")]
                terminal_observed: Mutex::new(Some(observed_terminal.receiver())),
                terminal_channels: Mutex::new(HashMap::new()),
                finished: tokio::sync::Notify::new(),
                ended: Mutex::new(HashMap::new()),
                reports,
                refusals: report_refusals::Refusals::default(),
                shutdown: CancellationToken::new(),
                started: Mutex::new(false),
            }),
        }
    }

    /// A link with an authority and a master key of its own, made here, and
    /// no gateway: for tests of the rest of the API, and for a system that is
    /// run without its machines.
    pub fn detached(
        db: Db,
        clock: Arc<dyn Clock>,
        config: Arc<ServerConfig>,
    ) -> Result<Self, PkiError> {
        let authority = Arc::new(CertificateAuthority::create(
            &config.system.name,
            config.pki.ca_validity_days,
            clock.as_ref(),
        )?);
        let mut key = [0u8; 32];
        rand::fill(&mut key[..]);
        Ok(Self::new(LinkParts {
            db,
            clock,
            config,
            release_version: FIRST_CONNECTOR_VERSION.to_owned(),
            authority,
            master_key: MasterKey::new(key),
        }))
    }

    /// Starts what runs beside requests: the clocks of the commands, the
    /// terminals' frames to their gateways. Presence is forgotten, because
    /// no gateway has yet said which sessions it holds. Called once.
    pub async fn start(&self) -> Result<(), DbError> {
        {
            let mut started = lock(&self.inner.started);
            if *started {
                return Ok(());
            }
            *started = true;
        }
        self.inner.certificates.load_gateway_catalogue().await?;
        {
            let mut conn = self.inner.db.acquire().await?;
            orch_db::queries::public_addresses::read(
                &mut conn,
                &self.inner.certificates.settings().address_seed,
                self.inner.clock.now(),
            )
            .await?;
            resources::reset_presence(&mut conn).await?;
        }
        let tool_notices = self.prepare_tool_control().await?;
        let link = self.clone();
        tokio::spawn(async move { link.tick_loop().await });
        let link = self.clone();
        tokio::spawn(async move { link.tool_session_loop(Some(tool_notices)).await });
        if let Some(out) = lock(&self.inner.terminal_out).take() {
            #[cfg(feature = "test-observers")]
            let observed = lock(&self.inner.terminal_observed).take();
            let link = self.clone();
            tokio::spawn(async move {
                link.terminal_loop(
                    out,
                    #[cfg(feature = "test-observers")]
                    observed,
                )
                .await
            });
        }
        Ok(())
    }

    /// Advertise new entrances to primary control sessions, without requesting a reconnect.
    pub async fn publish_gateway_catalogue(&self) -> Result<(), DbError> {
        let machines: Vec<Id> = lock(&self.inner.machines).keys().copied().collect();
        let advertisement = self.inner.certificates.gateway_advertisement();
        let mut conn = self.inner.db.acquire().await?;
        for machine in machines {
            let endpoints = crate::certificates::endpoints_for_machine(
                &mut conn,
                machine,
                &advertisement.endpoints,
            )
            .await?;
            self.send_primary(
                machine,
                DownFrame::Gateways(orch_link_contract::gateways::GatewayAdvertisement {
                    gateways: advertisement.gateways.clone(),
                    endpoints,
                }),
            );
        }
        Ok(())
    }

    /// Ends everything that runs: gateways are let go, links are retired.
    pub fn shutdown(&self) {
        self.inner.shutdown.cancel();
        for gateway in lock(&self.inner.gateways).values() {
            gateway.closed.cancel();
        }
        for cell in lock(&self.inner.machines).values() {
            if let Some(entry) = cell.get() {
                entry.retired.cancel();
            }
        }
    }

    /// The commands the rest of the API issues, and waits for.
    #[must_use]
    pub fn dispatcher(&self) -> Dispatcher {
        Dispatcher::new(self.clone())
    }

    pub fn component_update_finished(&self, machine: Id) {
        let applier = Arc::clone(&lock(&self.inner.applier));
        applier.component_update_finished(machine);
    }

    /// The oldest connector this system accepts, as it states it to its gateways.
    #[must_use]
    pub fn connector_minimum(&self) -> &str {
        self.inner.settings.connector_minimum()
    }

    /// The certificate authority and what is made with it.
    #[must_use]
    pub fn certificates(&self) -> &CertificateService {
        &self.inner.certificates
    }

    /// The tickets that open tunnels.
    #[must_use]
    pub fn tickets(&self) -> &Tickets {
        &self.inner.tickets
    }

    /// The terminals the system opens to machines.
    #[must_use]
    pub fn terminals(&self) -> &TerminalHub {
        &self.inner.terminals
    }

    /// Registers what carries out the events of machines.
    pub fn set_applier(&self, applier: Arc<dyn EventApplier>) {
        *lock(&self.inner.applier) = applier;
    }

    /// Registers where the values of stored secrets come from.
    pub fn set_secret_source(&self, secrets: Arc<dyn SecretSource>) {
        *lock(&self.inner.secrets) = secrets;
    }

    /// The measurements machines send, as they come. A subscriber that is
    /// too slow is told how many it missed.
    #[must_use]
    pub fn reports(&self) -> broadcast::Receiver<Report> {
        self.inner.reports.subscribe()
    }

    /// Reads a native session through the live command route without a database result or replay.
    pub async fn session_native_actions(
        &self,
        machine: Id,
        body: &orch_link_contract::commands::SessionNativeActions,
    ) -> Result<orch_api_contract::native::NativeCatalog, EntryError> {
        const WAIT: Duration = Duration::from_secs(30);
        let entry = self.entry(machine).await?;
        if entry.route().is_none() {
            return Err(EntryError::Unknown);
        }
        let deadline = Time::new(self.inner.clock.now() + chrono::Duration::seconds(30));
        let observation = entry.observation();
        let cmd = self
            .observation_command(
                &entry,
                observation.id,
                &SerialKey::Thread(body.thread_id),
                deadline,
                body,
            )
            .await?;
        let mut handle = entry.controller.commands().issue(cmd);
        let id = handle.id();
        let result = tokio::time::timeout(
            WAIT,
            handle.wait_for::<orch_link_contract::commands::SessionNativeActions>(),
        )
        .await;
        if result.is_err() {
            entry.controller.commands().cancel(id);
        }
        entry.controller.commands().forget_ended();
        result
            .map_err(|_| EntryError::Database)?
            .map_err(|_| EntryError::Database)
    }

    async fn observation_command<B: orch_link_contract::commands::CommandBody>(
        &self,
        entry: &MachineEntry,
        id: Id,
        key: &SerialKey,
        deadline: Time,
        body: &B,
    ) -> Result<Cmd, EntryError> {
        let mut cmd = Cmd::new(id, key, deadline, body).map_err(|_| EntryError::Database)?;
        if let Some(action) =
            orch_link_contract::native_target::session_action(&cmd.kind, &cmd.body)
        {
            let (thread, segment) =
                orch_link_contract::native_target::session_address(&cmd.kind, &cmd.body)
                    .ok_or(EntryError::Database)?;
            let facts = if action == orch_link_contract::native_target::SessionAction::Model {
                let mut tx = self.inner.db.begin().await?;
                let facts = orch_db::queries::session_dependencies::admit_transport(
                    &mut tx, id, entry.id, &cmd.body,
                )
                .await?;
                tx.commit().await.map_err(DbError::from)?;
                facts
            } else {
                let mut conn = self.inner.db.acquire().await?;
                let target =
                    orch_db::queries::session_dependencies::target(&mut conn, thread, segment)
                        .await?;
                serde_json::json!({"native_target":target})
            };
            cmd.native_target = facts
                .get("native_target")
                .cloned()
                .map(serde_json::from_value)
                .transpose()
                .map_err(|_| EntryError::Database)?;
            entry.keep_observation_facts(id, facts);
        }
        Ok(cmd)
    }

    /// Rebinds an open session's model transport without a durable API command or replay. The outer
    /// error is the link's (the machine is unknown, has no session, or its record could not be read);
    /// the inner one is the machine's own answer, kept with its code and words, so that the caller can
    /// open the session anew instead of taking a refusal for an outage.
    pub async fn session_transport(
        &self,
        machine: Id,
        body: &orch_link_contract::commands::SessionOpen,
    ) -> Result<Result<orch_link_contract::commands::SessionOpenResult, CommandError>, EntryError>
    {
        // Like a roster read, this changes only the live session and makes no vendor request.
        const WAIT: Duration = Duration::from_secs(15);
        let entry = self.entry(machine).await?;
        if entry.route().is_none() {
            return Err(EntryError::Unknown);
        }
        let deadline = Time::new(self.inner.clock.now() + chrono::Duration::seconds(15));
        let observation = entry.observation();
        let cmd = self
            .observation_command(
                &entry,
                observation.id,
                &SerialKey::Thread(body.thread_id),
                deadline,
                body,
            )
            .await?;
        let mut handle = entry.controller.commands().issue(cmd);
        let id = handle.id();
        let result = tokio::time::timeout(
            WAIT,
            handle.wait_for::<orch_link_contract::commands::SessionOpen>(),
        )
        .await;
        if result.is_err() {
            entry.controller.commands().cancel(id);
        }
        entry.controller.commands().forget_ended();
        Ok(match result {
            Ok(Ok(rebound)) => Ok(rebound),
            Ok(Err(orch_link::commands::CommandFailure::Failed(error))) => Err(error),
            Ok(Err(orch_link::commands::CommandFailure::Expired)) => Err(CommandError::new(
                ErrorCode::Timeout,
                "the program did not take the new model connection in time",
            )),
            Ok(Err(other)) => Err(CommandError::new(ErrorCode::Internal, other.to_string())),
            Err(_) => Err(CommandError::new(
                ErrorCode::Timeout,
                "the program did not take the new model connection in time",
            )),
        })
    }

    /// Reads a native session through the live command route without a database result or replay.
    pub async fn session_background(
        &self,
        machine: Id,
        body: &orch_link_contract::commands::SessionBackground,
    ) -> Result<orch_link_contract::background::NativeBackground, EntryError> {
        const WAIT: Duration = Duration::from_secs(15);
        let entry = self.entry(machine).await?;
        if entry.route().is_none() {
            return Err(EntryError::Unknown);
        }
        let deadline = Time::new(self.inner.clock.now() + chrono::Duration::seconds(15));
        let observation = entry.observation();
        let cmd = self
            .observation_command(
                &entry,
                observation.id,
                &SerialKey::Thread(body.thread_id),
                deadline,
                body,
            )
            .await?;
        let mut handle = entry.controller.commands().issue(cmd);
        let id = handle.id();
        let result = tokio::time::timeout(
            WAIT,
            handle.wait_for::<orch_link_contract::commands::SessionBackground>(),
        )
        .await;
        if result.is_err() {
            entry.controller.commands().cancel(id);
        }
        entry.controller.commands().forget_ended();
        result
            .map_err(|_| EntryError::Database)?
            .map_err(|_| EntryError::Database)
    }

    /// Has the harness of an open session count what fills its context, through the live command route
    /// without a database result or replay: the engine keeps what it answers itself.
    pub async fn session_context(
        &self,
        machine: Id,
        body: &orch_link_contract::commands::SessionContext,
    ) -> Result<orch_link_contract::commands::SessionContextResult, EntryError> {
        // The harness asks the vendor's counter about each part: a little longer than a read of its roster.
        const WAIT: Duration = Duration::from_secs(25);
        let entry = self.entry(machine).await?;
        if entry.route().is_none() {
            return Err(EntryError::Unknown);
        }
        let deadline = Time::new(self.inner.clock.now() + chrono::Duration::seconds(25));
        let observation = entry.observation();
        let cmd = self
            .observation_command(
                &entry,
                observation.id,
                &SerialKey::Thread(body.thread_id),
                deadline,
                body,
            )
            .await?;
        let mut handle = entry.controller.commands().issue(cmd);
        let id = handle.id();
        let result = tokio::time::timeout(
            WAIT,
            handle.wait_for::<orch_link_contract::commands::SessionContext>(),
        )
        .await;
        if result.is_err() {
            entry.controller.commands().cancel(id);
        }
        entry.controller.commands().forget_ended();
        result
            .map_err(|_| EntryError::Database)?
            .map_err(|_| EntryError::Database)
    }

    /// Reads a bounded current gateway registry over the live backplane, never command storage.
    async fn carrier_port_connections(
        &self,
        machine: Id,
        environment: Id,
        generation: i64,
        query: orch_api_contract::ports::EnvironmentPortConnectionListQuery,
        node: bool,
    ) -> Result<orch_api_contract::ports::PortConnectionList, EntryError> {
        let route = self
            .entry(machine)
            .await?
            .route()
            .ok_or(EntryError::Unknown)?;
        let request_ref = orch_types::new_id();
        let (answer, waiting) = tokio::sync::oneshot::channel();
        {
            let mut pending = lock(&self.inner.port_queries);
            if pending
                .values()
                .filter(|(env, _, _, _)| *env == environment)
                .count()
                >= orch_link::ports::TCP_WAITING
            {
                return Err(EntryError::Database);
            }
            pending.insert(
                request_ref,
                (
                    environment,
                    route.gateway.generation,
                    node.then_some(machine),
                    answer,
                ),
            );
        }
        let _registration = PortQueryRegistration {
            link: self,
            reference: request_ref,
        };
        let request = orch_link_contract::ports::PortConnectionsQuery {
            request_ref,
            environment_id: environment,
            generation,
            query,
        };
        if node {
            route.gateway.send(BackplaneFrame::Down(Down {
                machine_id: machine,
                frame: DownFrame::PortConnectionsQuery(request),
            }));
        } else {
            route
                .gateway
                .send(BackplaneFrame::PortConnectionsQuery(request));
        }
        const LIVE_QUERY_DEADLINE: Duration = Duration::from_secs(15);
        let result = tokio::time::timeout(LIVE_QUERY_DEADLINE, waiting).await;
        lock(&self.inner.port_queries).remove(&request_ref);
        result
            .map_err(|_| EntryError::Database)?
            .map_err(|_| EntryError::Database)
    }

    /// Whether a machine has a session now.
    #[must_use]
    pub fn is_online(&self, machine: Id) -> bool {
        lock(&self.inner.machines)
            .get(&machine)
            .and_then(|cell| cell.get().cloned())
            .is_some_and(|entry| entry.is_online())
    }

    /// Whether events a machine with a session sent on `stream` are here and not taken in yet (C-turns):
    /// checked and handed on, but not committed, whether a transaction has them, they wait for one or
    /// they wait behind one. What the engine waits to hear from a harness (that a turn began) may be
    /// among them: under load a hundred sessions' events were taken in a minute and more after they
    /// came, and turns their harness had begun at once were given up as never begun.
    #[must_use]
    pub fn hears_behind(&self, machine: Id, stream: &Stream) -> bool {
        let Some(entry) = self.loaded_entry(machine) else {
            return false;
        };
        if !entry.is_online() {
            return false;
        }
        let name = stream.to_string();
        let Some(received) = lock(&entry.state).received_through.get(&name).copied() else {
            return false;
        };
        received > entry.controller.cursors().get(&name).copied().unwrap_or(0)
    }

    /// The session a machine has now, if it has one.
    #[must_use]
    pub fn session_of(&self, machine: Id) -> Option<Id> {
        self.loaded_entry(machine)
            .and_then(|entry| entry.route())
            .map(|route| route.session_id)
    }

    /// The machines that have a session now.
    #[must_use]
    pub fn online_machines(&self) -> Vec<Id> {
        let cells: Vec<_> = lock(&self.inner.machines).values().cloned().collect();
        cells
            .into_iter()
            .filter_map(|cell| cell.get().cloned())
            .filter(|entry| entry.is_online())
            .map(|entry| entry.id)
            .collect()
    }

    /// How many gateways are connected.
    #[must_use]
    pub fn gateways_connected(&self) -> usize {
        lock(&self.inner.gateways).len()
    }

    /// The figures a gateway last reported, by its name.
    #[must_use]
    pub fn gateway_stats(&self, gateway_id: &str) -> Option<Stats> {
        lock(&self.inner.gateways)
            .get(gateway_id)
            .and_then(|gateway| lock(&gateway.stats).clone())
    }

    // ------------------------------------------------------------ machines

    /// The link of a machine, made from the database if it is not there.
    ///
    /// Boxed, because making a link starts tasks that may ask for another
    /// link (a reset asks a machine for a command), and the type of such a
    /// loop cannot be written without a box in it.
    pub fn entry(&self, id: Id) -> BoxFuture<'_, Result<Arc<MachineEntry>, EntryError>> {
        Box::pin(async move {
            let cell = lock(&self.inner.machines).entry(id).or_default().clone();
            let made = cell.get_or_try_init(|| self.create_entry(id)).await;
            match made {
                Ok(entry) => {
                    // Entry acquisition may use the cache after a gateway already attached.
                    #[cfg(any(test, feature = "test-support"))]
                    command_admission_tests::entry_acquired(id).await;
                    Ok(Arc::clone(entry))
                }
                Err(error) => {
                    lock(&self.inner.machines).remove(&id);
                    Err(error)
                }
            }
        })
    }

    async fn create_entry(&self, id: Id) -> Result<Arc<MachineEntry>, EntryError> {
        let (row, cursors, open) = {
            let mut conn = self.inner.db.acquire().await?;
            let row = resources::machine(&mut conn, id)
                .await?
                .filter(|row| row.deleted_at.is_none())
                .ok_or(EntryError::Unknown)?;
            if !row.is_active() {
                return Err(EntryError::Revoked);
            }
            let cursors = queries::cursors(&mut conn, id).await?;
            let open = queries::open_commands(&mut conn, id).await?;
            (row, cursors, open)
        };
        #[cfg(any(test, feature = "test-support"))]
        command_admission_tests::entry_loaded(id).await;
        let roles = roles_of(&row.roles);
        let (controller, outputs) =
            ControllerLink::new(id, roles, cursors, Arc::clone(&self.inner.clock));
        let entry = Arc::new(MachineEntry {
            id,
            controller,
            state: Mutex::new(EntryState::default()),
            retired: CancellationToken::new(),
            streams: Mutex::new(HashMap::new()),
            intake: Arc::new(tokio::sync::Semaphore::new(FRAMES_AT_ONCE)),
            mirror: tokio::sync::Notify::new(),
            deliveries: Arc::new(tokio::sync::Semaphore::new(DELIVERIES_AT_ONCE)),
        });
        for row in open {
            let progress = if row.state == "accepted" {
                match row.key_phase {
                    1 => Progress::Running,
                    2 => Progress::Released,
                    _ => Progress::Accepted,
                }
            } else {
                Progress::Queued
            };
            entry.adopt(crate::dispatch::cmd_of(&row), progress);
        }
        let link = self.clone();
        let for_notices = Arc::clone(&entry);
        tokio::spawn(async move {
            link.notice_loop(
                for_notices,
                outputs.notices,
                #[cfg(feature = "test-observers")]
                outputs.observed_notices,
            )
            .await
        });
        let link = self.clone();
        let for_down = Arc::clone(&entry);
        tokio::spawn(async move {
            link.down_loop(
                for_down,
                outputs.down,
                #[cfg(feature = "test-observers")]
                outputs.observed_down,
            )
            .await
        });
        let link = self.clone();
        let for_mirror = Arc::clone(&entry);
        tokio::spawn(async move { link.mirror_loop(for_mirror).await });
        Ok(entry)
    }

    /// The link of a machine, if one is loaded.
    pub fn loaded_entry(&self, id: Id) -> Option<Arc<MachineEntry>> {
        lock(&self.inner.machines)
            .get(&id)
            .and_then(|cell| cell.get().cloned())
    }

    /// Replaces the link of a machine by one made anew from the database:
    /// after its roles changed, or when what the link holds and the database
    /// disagree.
    pub async fn rebuild(&self, id: Id) {
        let old = lock(&self.inner.machines).remove(&id);
        if let Some(entry) = old.and_then(|cell| cell.get().cloned()) {
            entry.retired.cancel();
        }
    }

    /// Revokes a machine: its row says so, what was asked of it is
    /// cancelled, and a session it holds is ended at once.
    pub async fn revoke_machine(
        &self,
        machine: Id,
        by: Actor,
        origin: &Origin,
    ) -> Result<bool, DbError> {
        let changed = self.inner.certificates.revoke(machine, by, origin).await?;
        self.let_go(machine).await;
        Ok(changed)
    }

    /// Lets a machine whose revocation was committed go: a session it holds is ended at once, and
    /// what was asked of it is cancelled.
    pub async fn let_go(&self, machine: Id) {
        // Auxiliary presence is deliberately not a routing table; every live gateway is kicked.
        for gateway in lock(&self.inner.gateways).values() {
            gateway.send(BackplaneFrame::Kick(Kick {
                machine_id: machine,
                code: ByeCode::Revoked,
            }));
        }
        let entry = lock(&self.inner.machines)
            .get(&machine)
            .and_then(|cell| cell.get().cloned());
        if let Some(entry) = entry {
            let open: Vec<Id> = lock(&entry.state).tracked.keys().copied().collect();
            for id in open {
                entry.controller.commands().cancel(id);
            }
            self.sync_commands(&entry).await;
            if let Some(route) = entry.route() {
                entry.controller.session_down(route.session_id);
            }
            lock(&entry.state).route = None;
            self.rebuild(machine).await;
        }
    }

    // ------------------------------------------------------------ authorizing a session

    /// Whether a machine may have a session, as a gateway asks.
    pub async fn authorize(&self, query: &AuthQuery) -> AuthReply {
        let refused = |code: RejectCode| AuthReply {
            tunnel_session_idle_secs: orch_link_contract::gateways::TUNNEL_IDLE_SECS,
            gateways: Vec::new(),
            endpoints: None,
            update_permit: None,
            n: query.n,
            ok: false,
            code: Some(code),
            cursors: None,
            placement: None,
        };
        if self.inner.shutdown.is_cancelled() {
            return refused(RejectCode::Busy);
        }
        match self.try_authorize(query).await {
            Ok((cursors, placement, pending_update)) => {
                if !query.purpose.is_primary() {
                    return AuthReply {
                        tunnel_session_idle_secs: self.inner.settings.tunnel_session_idle_secs,
                        gateways: Vec::new(),
                        endpoints: None,
                        update_permit: None,
                        n: query.n,
                        ok: true,
                        code: None,
                        cursors: Some(BTreeMap::new()),
                        placement: Some(placement),
                    };
                }
                let needs_update = query.roles.contains(&Role::Node)
                    && matches!(
                        self.inner
                            .settings
                            .versions
                            .standing(&query.connector_version),
                        Ok(orch_link_contract::version::Standing::TooOld)
                    );
                let advertisement = self.inner.certificates.gateway_advertisement();
                let endpoints = match self
                    .connection_addresses(query, !needs_update, &advertisement.endpoints)
                    .await
                {
                    Ok(endpoints) => endpoints,
                    Err(error) => {
                        tracing::warn!(%error, "the machine's address list could not be read");
                        return refused(RejectCode::Busy);
                    }
                };
                let update_permit = match pending_update {
                    Some(grant) => match self.finish_minimum_component_update(grant).await {
                        Ok(permit) => permit,
                        Err(error) => {
                            tracing::warn!(%error,"the physical update grant could not be checked");
                            return refused(RejectCode::Busy);
                        }
                    },
                    None => None,
                };
                AuthReply {
                    tunnel_session_idle_secs: self.inner.settings.tunnel_session_idle_secs,
                    gateways: advertisement.gateways,
                    endpoints: Some(endpoints),
                    update_permit,
                    n: query.n,
                    ok: !needs_update,
                    code: needs_update.then_some(RejectCode::UpgradeRequired),
                    cursors: (!needs_update).then_some(cursors),
                    placement: Some(placement),
                }
            }
            Err(code) => refused(code),
        }
    }

    async fn connection_addresses(
        &self,
        query: &AuthQuery,
        keep: bool,
        system: &[orch_link_contract::enrollment::Endpoint],
    ) -> Result<Vec<orch_link_contract::enrollment::Endpoint>, DbError> {
        use orch_db::queries::settings::{self, Stored};
        let mut conn = self.inner.db.acquire().await?;
        if keep && query.roles.contains(&Role::Node) {
            let effective = query
                .hosted_endpoints
                .as_ref()
                .or(query.endpoints.as_ref())
                .map(Vec::as_slice)
                .unwrap_or(system);
            let value = serde_json::to_value(effective)
                .map_err(|error| DbError::Other(sqlx::Error::Decode(error.into())))?;
            settings::put(
                &mut conn,
                None,
                &format!("machine_endpoints:{}", query.machine_id),
                &Stored {
                    value: &value,
                    locked: false,
                    by: None,
                    at: self.inner.clock.now(),
                },
                None,
            )
            .await?;
        }
        crate::certificates::endpoints_for_machine(&mut conn, query.machine_id, system).await
    }

    async fn try_authorize(
        &self,
        query: &AuthQuery,
    ) -> Result<
        (
            BTreeMap<String, Seq>,
            String,
            Option<crate::component_updates::MinimumGrant>,
        ),
        RejectCode,
    > {
        let busy = |error: DbError| {
            tracing::error!(%error, "a session could not be authorized");
            RejectCode::Busy
        };
        let now = self.inner.clock.now();
        let mut conn = self.inner.db.begin().await.map_err(busy)?;
        // Turn admission takes this fence before any FK can pin a machine. Keep the same
        // order before the certificate row lock, including on a new-version reconnect.
        orch_db::queries::component_updates::lock(&mut conn, query.machine_id)
            .await
            .map_err(busy)?;
        let row = resources::reenrollment::lock(&mut conn, query.machine_id)
            .await
            .map_err(busy)?
            .filter(|row| row.deleted_at.is_none());
        let Some(row) = row else {
            conn.rollback().await.map_err(DbError::from).map_err(busy)?;
            return Err(RejectCode::UnknownMachine);
        };
        if !row.is_active() {
            conn.rollback().await.map_err(DbError::from).map_err(busy)?;
            return Err(RejectCode::Revoked);
        }
        let current = hex::encode(&row.cert_fingerprint);
        if query.fingerprint != current {
            let renewed = row
                .link()
                .next
                .is_some_and(|next| next.fingerprint == query.fingerprint);
            let promoted = renewed
                && resources::promote_next_certificate(&mut conn, row.id, &query.fingerprint, now)
                    .await
                    .map_err(busy)?;
            if !promoted {
                // Finish our own rollback before replying. Drop only queues it, which can leave
                // this rejected certificate's version fence busy for the next valid session.
                conn.rollback().await.map_err(DbError::from).map_err(busy)?;
                return Err(RejectCode::Revoked);
            }
        }
        if !query.purpose.is_primary() {
            let roles_hold = query
                .roles
                .iter()
                .all(|role| row.roles.iter().any(|known| known == &role_name(role)));
            let version_holds = matches!(
                self.inner
                    .settings
                    .versions
                    .standing(&query.connector_version),
                Ok(orch_link_contract::version::Standing::Behind
                    | orch_link_contract::version::Standing::Current)
            );
            if !roles_hold || !version_holds {
                conn.rollback().await.map_err(DbError::from).map_err(busy)?;
                return Err(if roles_hold {
                    RejectCode::UpgradeRequired
                } else {
                    RejectCode::Revoked
                });
            }
            conn.commit().await.map_err(DbError::from).map_err(busy)?;
            return Ok((BTreeMap::new(), row.placement, None));
        }
        let roles: Vec<String> = query.roles.iter().map(role_name).collect();
        let changed_roles = roles != row.roles;
        let minimum_program = (row.placement == "connected"
            || (row.roles.iter().any(|role| role == "node") && query.roles.contains(&Role::Node)))
            && matches!(
                self.inner
                    .settings
                    .versions
                    .standing(&query.connector_version),
                Ok(orch_link_contract::version::Standing::TooOld)
            );
        resources::record_session(&mut conn, row.id, &query.connector_version, &roles, now)
            .await
            .map_err(busy)?;
        let update = orch_db::queries::component_updates::among(&mut conn, &[row.id])
            .await
            .map_err(busy)?
            .pop();
        let finished_update = if update.as_ref().is_some_and(|update| {
            !crate::component_updates::newer(&update.recommended_version, &query.connector_version)
        }) {
            orch_db::queries::component_updates::finish(&mut conn, row.id, "current", None, now)
                .await
                .map_err(busy)?
        } else {
            if !minimum_program && update.is_some_and(|update| update.state == "updating") {
                // The old process may have stopped after acknowledging but before installation.
                // Preserve its drain fence and give this session a fresh journal identity.
                orch_db::queries::component_updates::reconnected(&mut conn, row.id, now)
                    .await
                    .map_err(busy)?;
            }
            false
        };
        let pending_update = if minimum_program {
            let recommended = &self.inner.settings.versions.recommended;
            self.request_automatic_component_update(
                &mut conn,
                row.id,
                &query.connector_version,
                recommended,
            )
            .await
            .map_err(busy)?;
            self.begin_minimum_component_update(&mut conn, row.id)
                .await
                .map_err(busy)?
        } else {
            None
        };
        conn.commit().await.map_err(DbError::from).map_err(busy)?;
        if finished_update {
            self.component_update_finished(row.id);
        }
        if changed_roles {
            self.rebuild(row.id).await;
        }
        let entry = self.entry(row.id).await.map_err(|error| match error {
            EntryError::Unknown => RejectCode::UnknownMachine,
            EntryError::Revoked => RejectCode::Revoked,
            EntryError::Database => RejectCode::Busy,
        })?;
        lock(&entry.state).pending_fingerprint = Some(query.fingerprint.clone());
        lock(&entry.state).supports_tunnel_attachments = query
            .capabilities
            .iter()
            .any(|capability| capability == orch_link_contract::gateways::TUNNEL_CAPABILITY);
        Ok((entry.controller.cursors(), row.placement, pending_update))
    }

    // ------------------------------------------------------------ what a gateway says

    async fn machine_up(&self, gateway: &Arc<GatewayConn>, up: MachineUp) {
        if !up.purpose.is_primary() {
            return;
        }
        self.attach(gateway, up.machine_id, up.session_id, Some(up.ip))
            .await;
        if let Some(entry) = lock(&self.inner.machines)
            .get(&up.machine_id)
            .and_then(|cell| cell.get().cloned())
        {
            let mut state = lock(&entry.state);
            if state.route.as_ref().is_some_and(|route| {
                route.session_id == up.session_id && Arc::ptr_eq(&route.gateway, gateway)
            }) {
                state.supports_tunnel_attachments = up.capabilities.iter().any(|capability| {
                    capability == orch_link_contract::gateways::TUNNEL_CAPABILITY
                });
            }
        }
    }

    /// Records that a gateway holds a session of a machine, and tells the
    /// machine's link. A machine the system does not accept is let go.
    async fn attach(
        &self,
        gateway: &Arc<GatewayConn>,
        machine: Id,
        session: Id,
        ip: Option<IpAddr>,
    ) {
        let entry = match self.entry(machine).await {
            Ok(entry) => entry,
            Err(EntryError::Database) => return,
            Err(EntryError::Unknown | EntryError::Revoked) => {
                gateway.send(BackplaneFrame::Kick(Kick {
                    machine_id: machine,
                    code: ByeCode::Revoked,
                }));
                return;
            }
        };
        {
            let mut state = lock(&entry.state);
            let fingerprint = state.pending_fingerprint.take();
            state.route = Some(SessionRoute {
                gateway: Arc::clone(gateway),
                session_id: session,
                fingerprint,
                ip,
            });
        }
        let synced = self.publish_machine_tool_sessions(machine).await.is_ok();
        self.publish_machine_tool_control(gateway, machine, synced);
        entry.controller.session_up(session);
    }

    async fn write_presence(&self, machine: Id, online: bool, ip: Option<IpAddr>) {
        let now = self.inner.clock.now();
        let result = async {
            let mut conn = self.inner.db.acquire().await?;
            resources::set_session_presence(
                &mut conn,
                machine,
                online,
                ip,
                self.session_of(machine),
                now,
            )
            .await
        }
        .await;
        if let Err(error) = result {
            tracing::warn!(%error, %machine, "presence could not be written");
        } else if let Err(error) = crate::realtime::ephemeral::broadcast(
            &self.inner.db,
            &crate::realtime::ephemeral::Message::Machine {
                machine,
                session: if online {
                    self.session_of(machine)
                } else {
                    None
                },
            },
        )
        .await
        {
            tracing::debug!(%error, "transient watches could not be told of machine presence");
        }
    }

    async fn machine_down(&self, down: MachineDown) {
        if !down.purpose.is_primary() {
            return;
        }
        let entry = lock(&self.inner.machines)
            .get(&down.machine_id)
            .and_then(|cell| cell.get().cloned());
        let Some(entry) = entry else { return };
        let ours = {
            let mut state = lock(&entry.state);
            let ours = state
                .route
                .as_ref()
                .is_some_and(|route| route.session_id == down.session_id);
            if ours {
                state.route = None;
            }
            ours
        };
        entry.controller.session_down(down.session_id);
        if ours {
            // The commands sent on that session wait again; their rows are written by the mirror.
            entry.mirror.notify_one();
            self.close_terminals_of(down.machine_id);
        }
    }

    /// Takes a frame a machine sent without waiting for the database (C-turns). An acknowledgement or a
    /// result of a command reaches the command's issuer at once, and the machine's mirror writes the row a
    /// moment later; every other frame goes, in the order it came, to the machine's own task, which checks
    /// its source against the database and takes it in there ([`Link::up`]). The reader of a gateway serves
    /// every machine behind it: under load, acknowledgements stood behind the checks of events long enough
    /// for their commands to be failed as unacknowledged, or expired by the sweep while their machine ran
    /// them, and every machine's frames waited for one pool.
    async fn route_up(&self, gateway: &Arc<GatewayConn>, machine: Id, session: Id, frame: UpFrame) {
        let mut entry = lock(&self.inner.machines)
            .get(&machine)
            .and_then(|cell| cell.get().cloned());
        if entry.as_ref().is_none_or(|entry| !entry.is_online()) {
            // As in `up`: what comes on a session says that it exists as well as the word would have.
            self.attach(gateway, machine, session, None).await;
            entry = lock(&self.inner.machines)
                .get(&machine)
                .and_then(|cell| cell.get().cloned());
        }
        let Some(entry) = entry else { return };
        if entry.route().is_none_or(|route| {
            route.session_id != session || !Arc::ptr_eq(&route.gateway, gateway)
        }) {
            return;
        }
        if self.tunnel_control(machine, session, &frame).await {
            return;
        }
        match frame {
            UpFrame::CmdSeen(_) => {
                entry.controller.up(session, frame);
            }
            UpFrame::CmdAck(_) => {
                entry.controller.up(session, frame);
                entry.mirror.notify_one();
            }
            UpFrame::CmdRes(result) => {
                entry
                    .controller
                    .up(session, UpFrame::CmdRes(result.clone()));
                entry.mirror.notify_one();
                // A cancelled issuer already has its first outcome. The authenticated native
                // reply must still persist its stop proof and any file that actually finished.
                self.to_stream(
                    &entry,
                    COMMAND_RESULTS_QUEUE.to_owned(),
                    (Arc::clone(gateway), session, UpFrame::CmdRes(result)),
                );
            }
            frame => match report_sources::frame_stream(&frame).map(|(name, _)| name.to_owned()) {
                // A stream's frames go to the stream's own task, in the order they came: the order of a
                // stream holds, and no stream waits for another's check (a hundred threads' sessions
                // stood in one line behind one machine's database checks, and their turns were given up
                // before their start was heard).
                Some(stream) => {
                    if let Some((_, last)) = report_sources::frame_range(&frame) {
                        Self::note_arrival(&entry, &stream, last);
                    }
                    self.to_stream(&entry, stream, (Arc::clone(gateway), session, frame));
                }
                // The rest touch no database here (the requests a machine makes are served on tasks of
                // their own).
                None => self.up(gateway, machine, session, frame).await,
            },
        }
    }

    /// Notes when a frame of `stream` whose events go up to `last` came, unless it is one sent again
    /// ([`EntryState::arrived`]).
    fn note_arrival(entry: &MachineEntry, stream: &str, last: i64) {
        let mut state = lock(&entry.state);
        if state
            .received_through
            .get(stream)
            .is_some_and(|through| last <= *through)
        {
            return;
        }
        let arrived = state.arrived.entry(stream.to_owned()).or_default();
        if arrived.len() >= ARRIVALS_KEPT {
            arrived.pop_front();
        }
        arrived.push_back((last, std::time::Instant::now()));
    }

    /// How many frames of `stream` a delivery through `last` took in, and when the first and the last of
    /// them came ([`Link::note_arrival`]).
    fn arrivals_taken(
        entry: &MachineEntry,
        stream: &str,
        last: i64,
    ) -> (
        usize,
        Option<std::time::Instant>,
        Option<std::time::Instant>,
    ) {
        let mut state = lock(&entry.state);
        let Some(arrived) = state.arrived.get_mut(stream) else {
            return (0, None, None);
        };
        let (mut frames, mut first, mut latest) = (0, None, None);
        while arrived.front().is_some_and(|(through, _)| *through <= last) {
            if let Some((_, at)) = arrived.pop_front() {
                frames += 1;
                first.get_or_insert(at);
                latest = Some(at);
            }
        }
        if arrived.is_empty() {
            state.arrived.remove(stream);
        }
        (frames, first, latest)
    }

    /// Hands a frame to the task of its stream, and starts one where the stream has none.
    fn to_stream(&self, entry: &Arc<MachineEntry>, stream: String, item: UpItem) {
        let mut streams = lock(&entry.streams);
        let item = match streams.get(&stream) {
            Some(sender) => match sender.send(item) {
                Ok(()) => return,
                Err(mpsc::error::SendError(item)) => item,
            },
            None => item,
        };
        let (sender, frames) = mpsc::unbounded_channel();
        let _ = sender.send(item);
        streams.insert(stream.clone(), sender);
        let link = self.clone();
        let owner = Arc::downgrade(entry);
        let machine = entry.id;
        tokio::spawn(async move { link.stream_loop(owner, machine, stream, frames).await });
    }

    /// The task of one stream of a machine ([`Link::to_stream`]): its frames are taken in by [`Link::up`],
    /// one after the other in the order they came, at most [`FRAMES_AT_ONCE`] of the machine's at a
    /// time. A stream with nothing for [`STREAM_IDLE`] gives its task up; the table of streams is held
    /// while a frame is handed over, so none is lost between the two.
    async fn stream_loop(
        &self,
        owner: std::sync::Weak<MachineEntry>,
        machine: Id,
        stream: String,
        mut frames: mpsc::UnboundedReceiver<UpItem>,
    ) {
        loop {
            let next = tokio::select! {
                () = self.inner.shutdown.cancelled() => return,
                next = tokio::time::timeout(STREAM_IDLE, frames.recv()) => next,
            };
            let item = match next {
                Ok(Some(item)) => item,
                Ok(None) => return,
                Err(_idle) => {
                    let Some(entry) = owner.upgrade() else { return };
                    let mut streams = lock(&entry.streams);
                    match frames.try_recv() {
                        Ok(item) => item,
                        Err(_) => {
                            streams.remove(&stream);
                            return;
                        }
                    }
                }
            };
            let permit = match owner.upgrade() {
                Some(entry) => Arc::clone(&entry.intake).acquire_owned().await.ok(),
                None => None,
            };
            let (gateway, session, frame) = item;
            self.up(&gateway, machine, session, frame).await;
            drop(permit);
        }
    }

    /// The machine's mirror: writes what its commands went through into their rows whenever something
    /// happened to them ([`Link::sync_commands`]), one pass at a time, and once more when its link is let
    /// go, so that nothing a machine said is lost from the rows.
    async fn mirror_loop(&self, entry: Arc<MachineEntry>) {
        loop {
            tokio::select! {
                () = entry.retired.cancelled() => break,
                () = self.inner.shutdown.cancelled() => return,
                () = entry.mirror.notified() => {}
            }
            self.sync_commands(&entry).await;
        }
        self.sync_commands(&entry).await;
    }

    async fn up(&self, gateway: &Arc<GatewayConn>, machine: Id, session: Id, mut frame: UpFrame) {
        let mut entry = lock(&self.inner.machines)
            .get(&machine)
            .and_then(|cell| cell.get().cloned());
        if entry.as_ref().is_none_or(|entry| !entry.is_online()) {
            // The word that this session exists did not get through: what
            // comes on it says so as well as that word would have.
            self.attach(gateway, machine, session, None).await;
            entry = lock(&self.inner.machines)
                .get(&machine)
                .and_then(|cell| cell.get().cloned());
        }
        let Some(entry) = entry else { return };
        if entry.route().is_none_or(|route| {
            route.session_id != session || !Arc::ptr_eq(&route.gateway, gateway)
        }) {
            return;
        }
        if let UpFrame::PortConnectionsReply(reply) = frame {
            let pending = {
                let mut pending = lock(&self.inner.port_queries);
                if pending
                    .get(&reply.request_ref)
                    .is_some_and(|(env, generation, owner, _)| {
                        *env == reply.environment_id
                            && *generation == gateway.generation
                            && *owner == Some(machine)
                    })
                {
                    pending.remove(&reply.request_ref)
                } else {
                    None
                }
            };
            if let Some((_, _, _, answer)) = pending {
                // A host node reports observed address callers only; it cannot supply a proved person/link.
                let valid = reply.connections.owner
                    == orch_api_contract::ports::PortConnectionOwner::Node
                    && reply.connections.connections.as_ref().is_some_and(|rows| {
                        rows.len() <= 200
                            && rows.iter().all(|row| {
                                row.environment_id == reply.environment_id
                                    && matches!(
                                        &row.outside.caller,
                                        orch_api_contract::ports::PortCaller::Address
                                    )
                            })
                    })
                    && reply.connections.totals.as_ref().is_some_and(|totals| {
                        totals.len()
                            <= orch_link::ports::share(
                                orch_api_contract::ports::PortConnectionOwner::Node,
                                self.inner.settings.limits.ports.caller_totals,
                            ) + 1
                            && totals.iter().all(|total| match &total.caller {
                                Some(orch_api_contract::ports::PortCaller::Address) => !total.other,
                                None => total.other && total.address.is_none(),
                                Some(_) => false,
                            })
                    });
                if valid {
                    let _ = answer.send(reply.connections);
                }
            }
            return;
        }
        if let UpFrame::PortLocalAsk(request) = frame {
            let handler = lock(&self.inner.machine_requests).clone();
            // Reserve room for the frame tag/correlation; a whole DTO that does not fit a message of the
            // link is refused, never silently truncated or put into a retained command result.
            let reply_bytes = self
                .inner
                .settings
                .limits
                .message_bytes()
                .saturating_sub(PORT_LOCAL_ENVELOPE_BYTES);
            let Ok(permit) = Arc::clone(&self.inner.port_local_slots).try_acquire_owned() else {
                gateway.send(BackplaneFrame::Down(Down {
                    machine_id: machine,
                    frame: DownFrame::PortLocalAnswer(
                        orch_link_contract::local_ports::PortLocalAnswer::unavailable(
                            request.request_id,
                            "the live read slots are full",
                        ),
                    ),
                }));
                return;
            };
            tokio::spawn(async move {
                let _permit = permit;
                let id = request.request_id;
                let answer = match handler {
                    Some(handler) => tokio::time::timeout(
                        std::time::Duration::from_secs(
                            orch_link_contract::local_ports::ANSWER_WITHIN_SECS,
                        ),
                        handler.local_ports(machine, request),
                    )
                    .await
                    .unwrap_or_else(|_| {
                        orch_link_contract::local_ports::PortLocalAnswer::unavailable(
                            id,
                            "the live read timed out",
                        )
                    }),
                    None => orch_link_contract::local_ports::PortLocalAnswer::unavailable(
                        id,
                        "the system is not ready for inside port reads",
                    ),
                };
                let answer =
                    if serde_json::to_vec(&answer).is_ok_and(|bytes| bytes.len() <= reply_bytes) {
                        answer
                    } else {
                        orch_link_contract::local_ports::PortLocalAnswer::unavailable(
                            id,
                            "the whole live reply exceeds what a message of this link may be",
                        )
                    };
                if let Some(route) = entry.route() {
                    route.gateway.send(BackplaneFrame::Down(Down {
                        machine_id: machine,
                        frame: DownFrame::PortLocalAnswer(answer),
                    }));
                }
            });
            return;
        }
        if let UpFrame::McpImportAsk(request) = frame {
            let handler = lock(&self.inner.machine_requests).clone();
            let permit = Arc::clone(&self.inner.machine_request_slots).try_acquire_owned();
            let Ok(permit) = permit else {
                gateway.send(BackplaneFrame::Down(Down {
                    machine_id: machine,
                    frame: DownFrame::McpImportAnswer(crate::machine_requests::unavailable(
                        request.request_id(),
                        "the system is busy with local tool requests",
                    )),
                }));
                return;
            };
            // Copying and removal use the ordinary command path on this very link. Never wait for it in
            // the backplane reader, which must keep receiving that command's answer.
            tokio::spawn(async move {
                let _permit = permit;
                let id = request.request_id();
                let answer = match handler {
                    Some(handler) => match tokio::time::timeout(
                        std::time::Duration::from_secs(
                            orch_link_contract::mcp_import::ANSWER_WITHIN_SECS,
                        ),
                        handler.import(machine, request),
                    )
                    .await
                    {
                        Ok(answer) => answer,
                        Err(_) => crate::machine_requests::unavailable(
                            id,
                            "the tool-server request is unconfirmed; inspect Tools before retrying",
                        ),
                    },
                    None => crate::machine_requests::unavailable(
                        id,
                        "the system is not ready to handle local tool-server requests",
                    ),
                };
                if let Some(route) = entry.route() {
                    route.gateway.send(BackplaneFrame::Down(Down {
                        machine_id: machine,
                        frame: DownFrame::McpImportAnswer(answer),
                    }));
                }
            });
            return;
        }
        if let Some((name, through)) = report_sources::frame_stream(&frame)
            && let Ok(stream) = name.parse::<Stream>()
        {
            // The events of a session stream whose source was checked lately go in without asking the
            // database again ([`STREAM_TRUST`]): each frame of a hundred sessions waited for a pooled
            // connection here, and the turns' starts were heard minutes late (C-turns).
            let trustable = matches!(stream, Stream::Session { .. })
                && matches!(frame, UpFrame::Ev(_) | UpFrame::Evb(_));
            let trusted = trustable
                && lock(&entry.state)
                    .trusted
                    .get(name)
                    .is_some_and(|at| at.elapsed() < STREAM_TRUST);
            let allowed = if trusted {
                Ok(true)
            } else {
                async {
                    report_sources::accepts_frame(
                        &mut *self.inner.db.acquire().await?,
                        machine,
                        &stream,
                        &frame,
                    )
                    .await
                }
                .await
            };
            match &allowed {
                Ok(true) if trustable && !trusted => {
                    let mut state = lock(&entry.state);
                    if state.trusted.len() >= TRUSTED_STREAMS_KEPT {
                        state.trusted.retain(|_, at| at.elapsed() < STREAM_TRUST);
                    }
                    state
                        .trusted
                        .insert(name.to_owned(), std::time::Instant::now());
                }
                Ok(false) => {
                    lock(&entry.state).trusted.remove(name);
                }
                _ => {}
            }
            match allowed {
                Ok(false) => {
                    // A unit that enrolled before its environment names it is not another machine: nothing
                    // is answered, so that it sends the report again once the environment names it.
                    if self.awaits_its_environment(machine, &stream).await {
                        return;
                    }
                    // A node can still send its own work after discarding another host's report.
                    // Keep consecutive refusals in the link's acknowledgement order, with no DB
                    // cursor. Whole foreign streams and gaps are discarded before ordering.
                    if let Some((first, last)) = report_sources::frame_range(&frame) {
                        let known = entry.controller.cursors().get(name).copied().unwrap_or(0);
                        let next = lock(&entry.state)
                            .received_through
                            .get(name)
                            .copied()
                            .unwrap_or(known)
                            .saturating_add(1);
                        let owned = async {
                            let mut conn = self.inner.db.acquire().await?;
                            report_sources::owns(&mut conn, machine, &stream).await
                        }
                        .await;
                        if first <= next && matches!(owned, Ok(true)) {
                            lock(&entry.state)
                                .received_through
                                .insert(name.to_owned(), last.max(next - 1));
                            entry.controller.up(session, frame);
                            return;
                        }
                    }
                    // A foreign spool is discarded even after reconnect, when its numbers may be
                    // beyond the unchanged database cursor. It never enters stream ordering.
                    self.record_report_refusal(
                        machine,
                        &stream,
                        report_sources::frame_count(&frame),
                    )
                    .await;
                    if let Some(seq) = through {
                        gateway.send(BackplaneFrame::Down(Down {
                            machine_id: machine,
                            frame: DownFrame::Ack(orch_link_contract::streams::Ack {
                                stream: name.to_owned(),
                                seq,
                            }),
                        }));
                    }
                    return;
                }
                Ok(true) => {}
                Err(error) => {
                    tracing::warn!(%error, %machine, "a report's source could not be checked");
                    return;
                }
            }
            if let Some((first, last)) = report_sources::frame_range(&frame) {
                let known = entry.controller.cursors().get(name).copied().unwrap_or(0);
                let mut state = lock(&entry.state);
                let received = state
                    .received_through
                    .entry(name.to_owned())
                    .or_insert(known);
                if first <= received.saturating_add(1) {
                    *received = (*received).max(last);
                }
            }
        }
        let touches_commands = matches!(frame, UpFrame::CmdAck(_) | UpFrame::CmdRes(_));
        if let UpFrame::CmdRes(result) = &frame {
            let key = format!("command-reply:{}", result.id);
            if !Self::database_ready(&entry, &key) {
                return;
            }
            let confirmed = async {
                let mut tx = self.inner.db.begin().await?;
                let rejected:Option<String>=sqlx::query_scalar("SELECT g.sqlstate FROM command_storage_gaps g JOIN commands c ON c.id=g.command_id WHERE c.id=$1 AND c.machine_id=$2")
                    .bind(result.id).bind(entry.id).fetch_optional(&mut *tx).await.map_err(DbError::from)?;
                if let Some(code)=rejected {return Err(ApplyError::Db(DbError::Data {code}));}
                retain_native_reply(
                    &mut tx,
                    entry.id,
                    result.id,
                    &result.outcome,
                    self.inner.clock.now(),
                )
                .await?;
                let applier = Arc::clone(&lock(&self.inner.applier));
                applier.command_reply(&mut tx, entry.id, result).await?;
                sqlx::query(
                    "UPDATE commands SET stop_confirmed_at=$3 WHERE id=$1 AND machine_id=$2
                    AND stop_confirmed_at IS NULL",
                )
                .bind(result.id)
                .bind(entry.id)
                .bind(self.inner.clock.now())
                .execute(&mut *tx)
                .await
                .map_err(DbError::from)?;
                tx.commit().await.map_err(DbError::from)?;
                Ok::<_, ApplyError>(())
            }
            .await;
            if let Err(error) = confirmed {
                if let ApplyError::Db(ref error) = error
                    && let Some(code) = error.data_code()
                {
                    let code = code.to_owned();
                    let recorded = async {
                        let mut conn = self.inner.db.acquire().await?;
                        queries::record_command_storage_gap(
                            &mut conn,
                            result.id,
                            &code,
                            self.inner.clock.now(),
                        )
                        .await
                    }
                    .await;
                    if recorded.is_err() {
                        self.database_failed(&entry, &key).await;
                        return;
                    }
                    if let UpFrame::CmdRes(result) = &mut frame {
                        result.outcome = Err(command_storage_error(&code));
                    }
                } else {
                    self.database_failed(&entry, &key).await;
                    return;
                }
            }
            lock(&entry.state).database_retries.remove(&key);
        }
        entry.controller.up(session, frame);
        if touches_commands {
            self.sync_commands(&entry).await;
        }
    }

    // ------------------------------------------------------------ a machine's own task

    async fn notice_loop(
        &self,
        entry: Arc<MachineEntry>,
        mut notices: mpsc::UnboundedReceiver<Notice>,
        #[cfg(feature = "test-observers")] observed: orch_link::test_observers::ReceiverLifetime,
    ) {
        loop {
            let notice = tokio::select! {
                () = entry.retired.cancelled() => return,
                () = self.inner.shutdown.cancelled() => return,
                notice = notices.recv() => notice,
            };
            let Some(notice) = notice else { return };
            #[cfg(feature = "test-observers")]
            let mut flight = Some(observed.selected(notice.observed_bytes()));
            match notice {
                Notice::Deliver(delivery) => {
                    // Deliveries of different streams are applied side by side, a few at a time: the link
                    // hands a stream's next delivery only once its last one committed or was given up, so
                    // every stream keeps its order (C-turns: every thread's events waited on this task for
                    // every other thread's transaction).
                    let Ok(permit) = Arc::clone(&entry.deliveries).acquire_owned().await else {
                        return;
                    };
                    let link = self.clone();
                    let for_delivery = Arc::clone(&entry);
                    #[cfg(feature = "test-observers")]
                    let delivery_flight = flight.take();
                    tokio::spawn(async move {
                        let _permit = permit;
                        link.apply_delivery(for_delivery.id, &for_delivery.controller, delivery)
                            .await;
                        #[cfg(feature = "test-observers")]
                        if let Some(flight) = delivery_flight {
                            flight.processed();
                        }
                    });
                }
                Notice::Reset(notice) => self.apply_reset(&entry, &notice).await,
                Notice::Report { session_id, eph } => {
                    let allowed = async {
                        let Ok(stream) = eph.stream.parse::<Stream>() else {
                            return Ok(false);
                        };
                        let mut conn = self.inner.db.acquire().await?;
                        let allowed = orch_db::queries::machine_reports::accepts(
                            &mut conn,
                            entry.id,
                            &stream,
                            &[(eph.kind.as_str(), &eph.body)],
                        )
                        .await?;
                        if allowed && eph.kind == "stats.sample"
                            && let Stream::Env { environment_id } = stream
                        {
                            use orch_link_contract::events::EnvironmentSample;
                            let Ok(report) = serde_json::from_value::<EnvironmentSample>(eph.body.clone())
                            else {
                                return Ok(false);
                            };
                            if let Err(error) = orch_db::queries::environments::record_load_sample(
                                &mut conn,
                                environment_id,
                                entry.id,
                                session_id,
                                &report,
                                self.inner.clock.time(),
                                self.inner.settings.placement_sample_max_age_secs,
                            )
                            .await
                            {
                                tracing::warn!(%error, %environment_id, "environment load could not be retained for placement");
                            }
                        }
                        Ok(allowed)
                    }
                    .await;
                    if !matches!(allowed, Ok::<_, DbError>(true)) {
                        if matches!(allowed, Ok(false))
                            && let Ok(stream) = eph.stream.parse::<Stream>()
                            && !self.awaits_its_environment(entry.id, &stream).await
                        {
                            self.record_report_refusal(entry.id, &stream, 1).await;
                        }
                        #[cfg(feature = "test-observers")]
                        if let Some(flight) = flight.take() {
                            flight.processed();
                        }
                        continue;
                    }
                    self.record_spool_status(entry.id, &eph).await;
                    let report = Report {
                        machine_id: entry.id,
                        eph,
                    };
                    let _ = self.inner.reports.send(report.clone());
                    if let Err(error) =
                        crate::realtime::ephemeral::forward_report(&self.inner.db, &report).await
                    {
                        tracing::debug!(%error, "a transient report could not be forwarded");
                    }
                }
                Notice::Online { .. } => {
                    let ip = entry.route().and_then(|route| route.ip);
                    self.write_presence(entry.id, true, ip).await;
                }
                Notice::Offline { .. } => {
                    // Another session may have taken the place of the one that
                    // ended; the machine is offline only if none stands.
                    if !entry.is_online() {
                        self.write_presence(entry.id, false, None).await;
                    }
                }
            }
            #[cfg(feature = "test-observers")]
            if let Some(flight) = flight {
                flight.processed();
            }
        }
    }

    /// Commits a controller's delivery through the event transaction before acknowledging it.
    pub async fn apply_delivery(
        &self,
        machine: Id,
        controller: &ControllerLink,
        mut delivery: Delivery,
    ) -> bool {
        if !matches!(delivery.stream, Stream::Session { .. }) {
            for event in &mut delivery.events {
                orch_engine::ingest::storable_event_body(&event.kind, &mut event.body);
            }
        }
        enum Taken {
            /// Applied, with how many of its reports were refused beside the applied ones.
            Applied(Option<crate::realtime::raw_traffic::Boundary>, usize),
            Refused,
            Waits,
            CursorMismatch,
        }
        let stream = delivery.stream.to_string();
        let Some(first) = delivery.events.first() else {
            controller.committed(&delivery);
            return true;
        };
        let expected = first.seq - 1;
        let rejected = self.loaded_entry(machine).and_then(|entry| {
            let state = lock(&entry.state);
            state
                .rejected_events
                .get(&stream)
                .filter(|(last, _)| *last == delivery.last_seq)
                .map(|(_, code)| code.clone())
        });
        // How long the delivery waited for a pooled connection and held its transaction (C-turns).
        let entered = std::time::Instant::now();
        let mut begun = entered;
        // The development guard names a machine's delivery in what it reports.
        let result = orch_db::pool::serving("machine delivery", async {
            if let Some(code) = rejected.as_deref() {
                return if self
                    .keep_rejected_delivery(machine, &delivery, expected, code)
                    .await?
                {
                    Ok(Taken::Applied(None, 0))
                } else {
                    Ok(Taken::CursorMismatch)
                };
            }
            let mut tx = self.inner.db.begin().await?;
            begun = std::time::Instant::now();
            // Reports can change provider availability or discover owned resources: what they change
            // moves the authorization epochs at commit; nothing is locked for it here.
            orch_db::queries::transaction_guard::lock_authority(&mut tx).await?;
            // A host's own reports, where others of the same delivery are refused.
            let mut own: Option<Delivery> = None;
            if !orch_db::queries::machine_reports::accepts(
                &mut tx,
                machine,
                &delivery.stream,
                &delivery
                    .events
                    .iter()
                    .map(|event| (event.kind.as_str(), &event.body))
                    .collect::<Vec<_>>(),
            )
            .await?
            {
                if let Stream::Env { environment_id } = delivery.stream
                    && orch_db::queries::machine_reports::awaits_attachment(
                        &mut tx,
                        machine,
                        environment_id,
                    )
                    .await?
                {
                    return Ok(Taken::Waits);
                }
                // A host's stream also carries what it reports about itself (its drivers, capacity and load):
                // when the same delivery reports on a runtime or job of another host, such as a unit an earlier
                // install left on the same Docker, only those reports are refused and its own are taken.
                if delivery.stream == Stream::Node {
                    let mut kept = Vec::new();
                    for event in &delivery.events {
                        if orch_db::queries::machine_reports::accepts(
                            &mut tx,
                            machine,
                            &Stream::Node,
                            &[(event.kind.as_str(), &event.body)],
                        )
                        .await?
                        {
                            kept.push(event.clone());
                        }
                    }
                    if !kept.is_empty() {
                        own = Some(delivery.only(kept));
                    }
                }
                if own.is_none() {
                    return Ok(Taken::Refused);
                }
            }
            let applied = own.as_ref().unwrap_or(&delivery);
            let refused = delivery.events.len() - applied.events.len();
            if delivery
                .events
                .iter()
                .any(|event| event.kind == EventKind::ProviderFound.as_str())
            {
                // Discovery may create owned resources and their access pages: an authority change,
                // whose epochs move at commit.
                orch_db::queries::transaction_guard::lock_authority(&mut tx).await?;
            }
            let raw_boundary = crate::realtime::raw_traffic::before(&mut tx, &delivery).await?;
            let now = self.inner.clock.now();
            let applier = Arc::clone(&lock(&self.inner.applier));
            sqlx::query("SAVEPOINT event_batch")
                .execute(&mut *tx)
                .await
                .map_err(DbError::from)?;
            match self
                .apply_delivery_effects(&mut tx, machine, applied, now, &*applier)
                .await
            {
                Ok(()) => {
                    sqlx::query("RELEASE SAVEPOINT event_batch")
                        .execute(&mut *tx)
                        .await
                        .map_err(DbError::from)?;
                }
                Err(ApplyError::Db(ref error)) if error.data_code().is_some() => {
                    orch_db::pool::rollback_query("ROLLBACK TO SAVEPOINT event_batch")
                        .execute(&mut *tx)
                        .await
                        .map_err(DbError::from)?;
                    sqlx::query("RELEASE SAVEPOINT event_batch")
                        .execute(&mut *tx)
                        .await
                        .map_err(DbError::from)?;
                    for event in &applied.events {
                        let isolated = applied.isolated(event);
                        sqlx::query("SAVEPOINT isolated_event")
                            .execute(&mut *tx)
                            .await
                            .map_err(DbError::from)?;
                        match self
                            .apply_delivery_effects(&mut tx, machine, &isolated, now, &*applier)
                            .await
                        {
                            Ok(()) => {
                                sqlx::query("RELEASE SAVEPOINT isolated_event")
                                    .execute(&mut *tx)
                                    .await
                                    .map_err(DbError::from)?;
                            }
                            Err(ApplyError::Db(error)) if error.data_code().is_some() => {
                                orch_db::pool::rollback_query(
                                    "ROLLBACK TO SAVEPOINT isolated_event",
                                )
                                .execute(&mut *tx)
                                .await
                                .map_err(DbError::from)?;
                                sqlx::query("RELEASE SAVEPOINT isolated_event")
                                    .execute(&mut *tx)
                                    .await
                                    .map_err(DbError::from)?;
                                applier
                                    .storage_gap(
                                        &mut tx,
                                        machine,
                                        &isolated,
                                        error.data_code().unwrap_or("22000"),
                                    )
                                    .await?;
                            }
                            Err(error) => return Err(error),
                        }
                    }
                }
                Err(error) => return Err(error),
            }
            let skipped = self.loaded_entry(machine).is_some_and(|entry| {
                lock(&entry.state)
                    .discarded_through
                    .get(&stream)
                    .is_some_and(|last| *last >= expected)
            });
            let expected = if skipped {
                let persisted = queries::cursors(&mut tx, machine)
                    .await?
                    .get(&stream)
                    .copied()
                    .unwrap_or(0);
                if persisted > expected {
                    return Ok(Taken::CursorMismatch);
                }
                persisted
            } else {
                expected
            };
            if !queries::advance_cursor(&mut tx, machine, &stream, expected, delivery.last_seq, now)
                .await?
            {
                return Ok(Taken::CursorMismatch);
            }
            tx.commit().await.map_err(DbError::from)?;
            applier.committed(machine, applied);
            if delivery.stream == Stream::Machine
                && delivery
                    .events
                    .iter()
                    .any(|event| event.kind == EventKind::MachineUpdateFailed.as_str())
            {
                applier.component_update_finished(machine);
            }
            Ok::<_, ApplyError>(Taken::Applied(raw_boundary, refused))
        })
        .await;
        let result = match result {
            Err(ApplyError::Db(error)) if error.data_code().is_some() => {
                let code = error.data_code().unwrap_or("22000");
                if let Some(entry) = self.loaded_entry(machine) {
                    lock(&entry.state)
                        .rejected_events
                        .insert(stream.clone(), (delivery.last_seq, code.to_owned()));
                }
                // Even a refusal at commit moves to safe gap work, never another native-value attempt.
                self.keep_rejected_delivery(machine, &delivery, expected, code)
                    .await
                    .map(|advanced| {
                        if advanced {
                            Taken::Applied(None, 0)
                        } else {
                            Taken::CursorMismatch
                        }
                    })
            }
            other => other,
        };
        let ended = std::time::Instant::now();
        match result {
            Ok(Taken::Applied(boundary, refused)) => {
                if let Some(entry) = self.loaded_entry(machine) {
                    let mut state = lock(&entry.state);
                    state.database_retries.remove(&stream);
                    state.rejected_events.remove(&stream);
                }
                if refused > 0 {
                    self.record_report_refusal(machine, &delivery.stream, refused)
                        .await;
                }
                self.committed_gateway_samples(machine, &delivery);
                let kind = delivery.stream.family().prefix();
                metrics::counter!("orch_link_events_total","stream_kind"=>kind)
                    .increment(delivery.events.len() as u64);
                for event in &delivery.events {
                    let lag = (self.inner.clock.now() - event.at.get())
                        .num_milliseconds()
                        .max(0) as f64
                        / 1000.0;
                    metrics::histogram!("orch_link_event_lag_seconds","stream_kind"=>kind)
                        .record(lag);
                }
                // From the frames' arrival here to their commit, and where that time went (C-turns: the
                // engine, and a person, see a turn begin only when its `turn.started` is committed).
                let (frames, first_came, last_came) =
                    self.loaded_entry(machine).map_or((0, None, None), |entry| {
                        Self::arrivals_taken(&entry, &stream, delivery.last_seq)
                    });
                let millis = |from: std::time::Instant, to: std::time::Instant| {
                    u64::try_from(to.saturating_duration_since(from).as_millis())
                        .unwrap_or(u64::MAX)
                };
                if let Some(came) = first_came {
                    metrics::histogram!("orch_link_delivery_wait_seconds","stream_kind"=>kind)
                        .record(ended.saturating_duration_since(came).as_secs_f64());
                }
                metrics::histogram!("orch_link_delivery_transaction_seconds","stream_kind"=>kind)
                    .record(ended.saturating_duration_since(begun).as_secs_f64());
                tracing::debug!(
                    target: "orch_link_intake",
                    stream_kind = kind,
                    events = delivery.events.len(),
                    frames,
                    first_came_ms = first_came.map(|came| millis(came, ended)),
                    last_came_ms = last_came.map(|came| millis(came, ended)),
                    before_apply_ms = first_came.map(|came| millis(came, entered)),
                    connection_ms = millis(entered, begun),
                    transaction_ms = millis(begun, ended),
                    "a delivery was committed"
                );
                if let Some(entry) = self.loaded_entry(machine) {
                    lock(&entry.state).discarded_through.remove(&stream);
                }
                controller.committed(&delivery);
                if delivery.stream == Stream::Machine
                    && let Some(entry) = self.loaded_entry(machine)
                {
                    self.discover(&entry, true);
                }
                if let Err(error) =
                    crate::realtime::raw_traffic::after(&self.inner.db, boundary, &delivery).await
                {
                    tracing::debug!(%error, "committed diagnostic or sign-in events could not be forwarded");
                }
                true
            }
            Ok(Taken::Waits) => {
                tracing::debug!(
                    %machine, stream,
                    "the report of a unit waits until its environment names it; it is sent again"
                );
                controller.abandoned(&delivery);
                false
            }
            Ok(Taken::Refused) => {
                if let Some(entry) = self.loaded_entry(machine) {
                    lock(&entry.state)
                        .discarded_through
                        .insert(stream.clone(), delivery.last_seq);
                }
                self.record_report_refusal(machine, &delivery.stream, delivery.events.len())
                    .await;
                controller.committed(&delivery);
                true
            }
            Ok(Taken::CursorMismatch) => {
                tracing::error!(
                    %machine, stream,
                    "the cursor in the database is not where these events continue; the machine's link is made anew"
                );
                controller.abandoned(&delivery);
                self.rebuild(machine).await;
                false
            }
            Err(_error) => {
                let entry = self.loaded_entry(machine);
                if let Some(entry) = &entry {
                    let missing = !lock(&entry.state).database_retries.contains_key(&stream);
                    if missing {
                        let policy =
                            orch_engine::database_retry::Policy::load(&self.inner.db).await;
                        lock(&entry.state)
                            .database_retries
                            .entry(stream.clone())
                            .or_insert_with(|| policy.episode());
                    }
                    let (pause, report) = {
                        let mut state = lock(&entry.state);
                        state
                            .database_retries
                            .get_mut(&stream)
                            .map(|episode| episode.failed())
                            .unwrap_or_default()
                    };
                    if let Some(failures) = report {
                        tracing::warn!(%machine,stream,failures,"event storage is waiting for database recovery");
                    }
                    // The failed transaction and its connection are gone before waiting.
                    if !orch_engine::database_retry::wait(pause, &self.inner.shutdown).await {
                        return false;
                    }
                } else {
                    tracing::debug!(%machine,stream,"an event storage owner retired");
                }
                controller.abandoned(&delivery);
                false
            }
        }
    }

    async fn apply_delivery_effects(
        &self,
        conn: &mut Conn,
        machine: Id,
        delivery: &Delivery,
        now: chrono::DateTime<chrono::Utc>,
        applier: &dyn EventApplier,
    ) -> Result<(), ApplyError> {
        self.apply_machine_facts(conn, machine, delivery, now)
            .await?;
        self.apply_component_updates(conn, machine, delivery)
            .await?;
        self.apply_found_providers(conn, machine, delivery, now)
            .await?;
        applier.apply(conn, machine, delivery).await
    }

    async fn keep_rejected_delivery(
        &self,
        machine: Id,
        delivery: &Delivery,
        expected: i64,
        code: &str,
    ) -> Result<bool, ApplyError> {
        let mut tx = self.inner.db.begin().await?;
        orch_db::queries::transaction_guard::lock_authority(&mut tx).await?;
        if !orch_db::queries::machine_reports::owns(&mut tx, machine, &delivery.stream).await? {
            return Ok(false);
        }
        let applier = Arc::clone(&lock(&self.inner.applier));
        applier
            .storage_gap(&mut tx, machine, delivery, code)
            .await?;
        if !queries::advance_cursor(
            &mut tx,
            machine,
            &delivery.stream.to_string(),
            expected,
            delivery.last_seq,
            self.inner.clock.now(),
        )
        .await?
        {
            return Ok(false);
        }
        tx.commit().await.map_err(DbError::from)?;
        Ok(true)
    }

    fn discover(&self, entry: &Arc<MachineEntry>, retry: bool) {
        {
            let mut state = lock(&entry.state);
            if state.discovering || state.route.is_none() {
                return;
            }
            state.discovering = true;
        }
        let entry = Arc::clone(entry);
        let applier = Arc::clone(&lock(&self.inner.applier));
        let shutdown = self.inner.shutdown.clone();
        tokio::spawn(async move {
            tokio::select! {
                () = shutdown.cancelled() => {}
                result = applier.discover(entry.id, retry) => {
                    if let Err(error) = result { tracing::warn!(machine = %entry.id, %error, "startup harness discovery failed"); }
                }
            }
            lock(&entry.state).discovering = false;
        });
    }

    async fn apply_found_providers(
        &self,
        conn: &mut Conn,
        machine: Id,
        delivery: &Delivery,
        now: DateTime<Utc>,
    ) -> Result<(), ApplyError> {
        if delivery.stream != Stream::Machine {
            return Ok(());
        }
        use orch_db::queries::{
            binding_start, resources::binding as registrations, resources::routes as rows,
        };
        for event in &delivery.events {
            let Ok(Event::ProviderFound(found)) = Event::decode(&event.kind, event.body.clone())
            else {
                continue;
            };
            let Some((owner, home)) = binding_start::discovery_owner(conn, machine).await? else {
                continue;
            };
            let place = resources::thread_engine::machine_place(conn, machine).await?;
            if place.as_ref().is_none_or(|place| {
                !place.roles.iter().any(|role| role == "provider")
                    || !place.roles.iter().any(|role| role == "agent")
            }) {
                continue;
            }
            if let Some((provider, _)) =
                binding_start::found_subscription(conn, machine, &found.harness_kind).await?
            {
                if binding_start::set_identity(conn, provider, found.identity.as_deref(), now)
                    .await?
                {
                    orch_db::sequences::notify_user_event(
                        conn,
                        &[owner],
                        &serde_json::json!({"what": "resources"}),
                    )
                    .await?;
                }
                continue;
            }
            // Discovery defaults to the machine's registered home. With no usable home,
            // the owner chooses one through the existing registration action.
            let Some(home) = home else {
                continue;
            };
            let agent = match registrations::machine_agent(conn, machine, home, &found.harness_kind)
                .await?
            {
                Some(agent) => agent,
                None => {
                    let agent = orch_types::new_id();
                    rows::insert_agent(
                        conn,
                        &rows::NewAgent {
                            id: agent,
                            name: &found.harness_kind,
                            owner_id: owner,
                            home_id: home,
                            harness_kind: &found.harness_kind,
                            machine_id: Some(machine),
                            profile: &serde_json::json!({}),
                        },
                        now,
                    )
                    .await?;
                    orch_authz::ownership::start_resource(
                        conn,
                        orch_access_contract::decisions::ObjectRef {
                            kind: orch_access_contract::permissions::ObjectKind::Agent,
                            id: agent,
                        },
                        owner,
                        orch_authz::ownership::NewAccess::Defaults,
                        orch_types::Time::new(now),
                    )
                    .await
                    .map_err(|error| ApplyError::Other(error.to_string()))?;
                    agent
                }
            };
            let provider = orch_types::new_id();
            // Discovery grants no credential copies; the owner can allow further arrangements on its page.
            let arrangements = vec!["separated".to_owned()];
            let facts = serde_json::to_value(orch_agent_contract::facts::ProviderFacts {
                identity: found.identity.clone(),
                ..Default::default()
            })
            .map_err(|error| ApplyError::Other(error.to_string()))?;
            registrations::insert_machine_subscription(
                conn,
                &registrations::NewMachineSubscription {
                    id: provider,
                    name: &found.harness_kind,
                    owner_id: owner,
                    home_id: home,
                    harness_kind: &found.harness_kind,
                    agent_id: agent,
                    machine_id: machine,
                    arrangements: &arrangements,
                    facts: &facts,
                },
                now,
            )
            .await?;
            orch_authz::ownership::start_resource(
                conn,
                orch_access_contract::decisions::ObjectRef {
                    kind: orch_access_contract::permissions::ObjectKind::Provider,
                    id: provider,
                },
                owner,
                orch_authz::ownership::NewAccess::Defaults,
                orch_types::Time::new(now),
            )
            .await
            .map_err(|error| ApplyError::Other(error.to_string()))?;
            orch_db::sequences::notify_user_event(
                conn,
                &[owner],
                &serde_json::json!({"what": "resources"}),
            )
            .await?;
        }
        Ok(())
    }

    /// What a machine says about itself is kept, whatever else its events
    /// change: the latest report in a delivery stands.
    async fn apply_machine_facts(
        &self,
        tx: &mut Conn,
        machine: Id,
        delivery: &Delivery,
        now: DateTime<Utc>,
    ) -> Result<(), DbError> {
        let latest = delivery
            .events
            .iter()
            .rev()
            .find(|event| event.kind == EventKind::MachineFacts.as_str());
        let Some(event) = latest else { return Ok(()) };
        let Ok(Event::MachineFacts(facts)) = Event::decode(&event.kind, event.body.clone()) else {
            tracing::warn!(%machine, "a report of a machine's facts could not be read");
            return Ok(());
        };
        resources::set_machine_facts(
            tx,
            machine,
            &event.body,
            (facts.rates.up_bps, facts.rates.down_bps),
            RATE_WEIGHT,
            now,
        )
        .await
    }

    async fn apply_reset(
        &self,
        entry: &Arc<MachineEntry>,
        notice: &orch_link::streams::ResetNotice,
    ) {
        let stream = notice.stream.to_string();
        tracing::warn!(
            machine = %entry.id, stream, from = notice.from, reason = ?notice.reason,
            "a machine says that events of a stream are gone"
        );
        metrics::counter!("orch_link_stream_resets_total", "reason" => notice.reason.as_str())
            .increment(1);
        let result = async {
            let mut tx = self.inner.db.begin().await?;
            if !report_sources::owns(&mut tx, entry.id, &notice.stream).await? {
                return Ok(false);
            }
            let now = self.inner.clock.now();
            queries::set_cursor(&mut tx, entry.id, &stream, notice.from.max(1) - 1, now).await?;
            let applier = Arc::clone(&lock(&self.inner.applier));
            applier
                .reset(&mut tx, entry.id, &notice.stream, notice.reason)
                .await?;
            tx.commit().await.map_err(DbError::from)?;
            Ok::<_, ApplyError>(true)
        }
        .await;
        match result {
            Ok(true) => {
                let mut state = lock(&entry.state);
                state
                    .received_through
                    .insert(stream.clone(), notice.from.max(1) - 1);
                state.discarded_through.remove(&stream);
            }
            Ok(false) => {
                if !self.awaits_its_environment(entry.id, &notice.stream).await {
                    self.record_report_refusal(entry.id, &notice.stream, 1)
                        .await;
                }
                return;
            }
            Err(error) => {
                tracing::error!(%error, machine = %entry.id, stream, "a reset could not be recorded");
                return;
            }
        }
        if let (true, Stream::Session { thread_id, .. }) = (notice.resync, notice.stream) {
            let resync = self
                .dispatcher()
                .issue(
                    entry.id,
                    &SerialKey::Thread(thread_id),
                    &SessionResync { thread_id },
                )
                .await;
            if let Err(error) = resync {
                tracing::error!(%error, machine = %entry.id, "a session could not be asked to report again");
            }
        }
    }

    async fn down_loop(
        &self,
        entry: Arc<MachineEntry>,
        mut down: mpsc::UnboundedReceiver<DownFrame>,
        #[cfg(feature = "test-observers")] observed: orch_link::test_observers::ReceiverLifetime,
    ) {
        loop {
            let frame = tokio::select! {
                () = entry.retired.cancelled() => return,
                () = self.inner.shutdown.cancelled() => return,
                frame = down.recv() => frame,
            };
            let Some(frame) = frame else { return };
            #[cfg(feature = "test-observers")]
            let flight = observed.selected(
                frames::encode(&frame, usize::MAX)
                    .ok()
                    .map(|text| text.len()),
            );
            let Some(route) = entry.route() else {
                // The machine has no session: what was meant for it is sent
                // again when it has, as the rules of the link have it.
                #[cfg(feature = "test-observers")]
                flight.processed();
                continue;
            };
            let mut current_callers = Vec::new();
            let frame = match frame {
                DownFrame::Cmd(cmd) => {
                    let id = cmd.id;
                    let original = cmd.clone();
                    let prepared = self
                        .prepare(&entry, route.fingerprint.as_deref(), cmd)
                        .await;
                    let admitted = match prepared {
                        Ok(cmd) => self.admit_wire_command(&entry, &original, cmd).await,
                        Err(error) => Err(error),
                    };
                    match admitted {
                        Ok(Some((cmd, callers))) => {
                            current_callers = callers;
                            DownFrame::Cmd(cmd)
                        }
                        Ok(None) => {
                            #[cfg(feature = "test-observers")]
                            flight.processed();
                            continue;
                        }
                        Err(error) => {
                            tracing::warn!(%error, command = %id, "a command cannot be put on the wire");
                            // The native ACK reaches the controller before its DB mirror.
                            // Atomically preserve that acknowledgement (or a native result)
                            // when a queued duplicate fails preparation or scope admission.
                            self.refuse_unaccepted_publication(&entry, id, &error);
                            #[cfg(any(test, feature = "test-support"))]
                            crate::backplane::command_admission_tests::local_refused(id).await;
                            #[cfg(feature = "test-observers")]
                            flight.processed();
                            continue;
                        }
                    }
                }
                other => other,
            };
            // Publication is synchronous and holds no database lease. Rebuild/route
            // replacement cannot let an older output task publish after its successor.
            let command = match &frame {
                DownFrame::Cmd(command) => Some(command.id),
                _ => None,
            };
            let sent = self.send_current(&entry, &route, frame, &current_callers);
            if let Err(error) = &sent
                && let Some(id) = command
            {
                self.refuse_unaccepted_publication(&entry, id, error);
            }
            #[cfg(feature = "test-observers")]
            if matches!(sent, Ok(true)) {
                flight.complete();
            } else {
                flight.processed();
            }
        }
    }

    fn send_current(
        &self,
        entry: &Arc<MachineEntry>,
        route: &SessionRoute,
        frame: DownFrame,
        callers: &[(Option<orch_authz::Caller>, Option<Time>)],
    ) -> Result<bool, CommandError> {
        let machines = lock(&self.inner.machines);
        let current = machines.get(&entry.id).and_then(|cell| cell.get());
        if !current.is_some_and(|current| Arc::ptr_eq(current, entry))
            || entry.retired.is_cancelled()
        {
            return Ok(false);
        }
        let mut state = lock(&entry.state);
        if !state.route.as_ref().is_some_and(|current| {
            current.session_id == route.session_id && Arc::ptr_eq(&current.gateway, &route.gateway)
        }) {
            return Ok(false);
        }
        let command = match &frame {
            DownFrame::Cmd(command) => Some(command.id),
            _ => None,
        };
        if let Some(id) = command {
            // Actual native acknowledgement/result custody is factual reconciliation, not
            // new forwarding authority. New work checks every real caller deadline and
            // every raw ownership/source deadline, including credential-free owned cleanup.
            let progress = entry.controller.commands().progress(id);
            if progress.as_ref().is_some_and(Progress::is_final) {
                return Ok(false);
            }
            let accepted = progress
                .as_ref()
                .is_some_and(|progress| progress.key_phase().is_some());
            if !accepted
                && callers.iter().any(|(caller, source_deadline)| {
                    caller.as_ref().is_some_and(|caller| {
                        !caller.key_deadline_allows(self.inner.clock.as_ref())
                    }) || source_deadline.is_some_and(|end| end.get() <= self.inner.clock.now())
                })
            {
                return Err(CommandError::new(
                    ErrorCode::Conflict,
                    "the originating operation expired before native publication",
                ));
            }
        }
        // A command larger than a message may be is failed here, with its size and the setting, and is not
        // handed to a gateway that would refuse it.
        if let DownFrame::Cmd(cmd) = &frame
            && !cmd
                .kind
                .parse::<CommandKind>()
                .is_ok_and(CommandKind::is_paged)
            && let Ok(written) = serde_json::to_vec(cmd)
        {
            let bytes = written.len() + COMMAND_FRAME_TAG_BYTES;
            let limit = self.inner.settings.limits.message_bytes();
            if bytes > limit {
                return Err(orch_link::commands::command_too_large(bytes, limit));
            }
        }
        let sent = route.gateway.send(BackplaneFrame::Down(Down {
            machine_id: entry.id,
            frame,
        }));
        if sent && let Some(id) = command {
            state.handed_over.push(id);
            entry.mirror.notify_one();
        }
        Ok(sent)
    }

    /// The ordinary backplane message allowance, including its machine/session envelope.
    /// Paged values cross it in bounded parts.
    #[must_use]
    pub fn backplane_bytes(&self) -> usize {
        self.inner.settings.limits.backplane_bytes()
    }

    /// A gateway could not put a frame of ours into a machine's session. A command it was fails at once, with
    /// the reason, and is not left to wait for a machine that never had it.
    fn down_refused(&self, refused: orch_link_contract::backplane::DownRefused) {
        tracing::error!(
            machine = %refused.machine_id,
            frame = %refused.frame,
            bytes = refused.bytes,
            limit = refused.limit,
            "a gateway could not put a frame into a machine's session"
        );
        let Some(id) = refused.command else {
            return;
        };
        let entry = lock(&self.inner.machines)
            .get(&refused.machine_id)
            .and_then(|cell| cell.get().cloned());
        let Some(entry) = entry else {
            return;
        };
        let error = if refused.bytes == 0 {
            CommandError::new(
                ErrorCode::Internal,
                "the command could not be written for the machine",
            )
        } else {
            orch_link::commands::command_too_large(
                usize::try_from(refused.bytes).unwrap_or(usize::MAX),
                usize::try_from(refused.limit).unwrap_or(usize::MAX),
            )
        };
        self.refuse_unaccepted_publication(&entry, id, &error);
    }

    fn refuse_unaccepted_publication(&self, entry: &MachineEntry, id: Id, error: &CommandError) {
        entry.controller.commands().refuse_unaccepted(id, error);
        entry.mirror.notify_one();
    }

    /// Puts what the issuer follows into the rows: the commands handed to a gateway, and the states a
    /// command went through since the last time, all on one pooled connection (a busy pool is waited for
    /// once a pass, not once a command). Whoever waits for a command that ended is told.
    pub async fn sync_commands(&self, entry: &MachineEntry) {
        const RETRY_KEY: &str = "command-storage";
        if !Self::database_ready(entry, RETRY_KEY) {
            return;
        }
        let mut failed = false;
        let (handed_over, changes): (Vec<Id>, Vec<(Id, Progress, Mirrored)>) = {
            let mut state = lock(&entry.state);
            let handed_over = std::mem::take(&mut state.handed_over);
            let mut changes = Vec::new();
            for (id, tracked) in &mut state.tracked {
                let progress = tracked.handle.progress();
                let now = Mirrored::of(&progress);
                if now != tracked.mirrored {
                    changes.push((*id, progress, tracked.mirrored));
                    tracked.mirrored = now;
                }
            }
            (handed_over, changes)
        };
        if !handed_over.is_empty() || !changes.is_empty() {
            match self.inner.db.acquire().await {
                Ok(mut conn) => {
                    let now = self.inner.clock.now();
                    // The hand-overs before the states: a later state of the same command is then the one
                    // that stands (each write moves a row only forward).
                    for id in handed_over {
                        if let Err(error) = queries::mark_sent(&mut conn, id, now).await {
                            let _ = error;
                            failed = true;
                            lock(&entry.state).handed_over.push(id);
                        }
                    }
                    for (id, progress, before) in changes {
                        #[cfg(any(test, feature = "test-support"))]
                        crate::backplane::command_admission_tests::before_mirror_progress(
                            id, &progress,
                        )
                        .await;
                        if let Err(error) =
                            write_progress(&mut conn, id, &progress, self.inner.clock.as_ref())
                                .await
                        {
                            let _ = error;
                            failed = true;
                            if let Some(tracked) = lock(&entry.state).tracked.get_mut(&id) {
                                tracked.mirrored = before;
                            }
                            continue;
                        }
                        if progress.is_final() {
                            lock(&entry.state).tracked.remove(&id);
                            self.command_ended(id);
                        }
                    }
                }
                Err(error) => {
                    let _ = error;
                    failed = true;
                    let mut state = lock(&entry.state);
                    state.handed_over.extend(handed_over);
                    for (id, _, before) in changes {
                        if let Some(tracked) = state.tracked.get_mut(&id) {
                            tracked.mirrored = before;
                        }
                    }
                }
            }
        }
        if failed {
            self.database_failed(entry, RETRY_KEY).await;
        } else {
            lock(&entry.state).database_retries.remove(RETRY_KEY);
        }
        entry.controller.commands().forget_ended();
    }

    fn database_ready(entry: &MachineEntry, key: &str) -> bool {
        lock(&entry.state)
            .database_retries
            .get(key)
            .is_none_or(orch_engine::database_retry::Episode::ready)
    }

    async fn database_failed(&self, entry: &MachineEntry, key: &str) {
        if !lock(&entry.state).database_retries.contains_key(key) {
            let policy = orch_engine::database_retry::Policy::load(&self.inner.db).await;
            lock(&entry.state)
                .database_retries
                .entry(key.to_owned())
                .or_insert_with(|| policy.episode());
        }
        let report = lock(&entry.state)
            .database_retries
            .get_mut(key)
            .and_then(|episode| episode.failed().1);
        if let Some(failures) = report {
            tracing::warn!(machine=%entry.id,operation=key,failures,"command storage is waiting for database recovery");
        }
    }

    /// Tells whoever waits for command `id` that its row says it is over.
    fn command_ended(&self, id: Id) {
        if let Some(waiting) = lock(&self.inner.ended).get(&id) {
            waiting.notify_waiters();
        }
    }

    /// What a caller that waits for command `id` is told by (`Link::command_ended`); kept while
    /// somebody waits.
    pub fn end_signal(&self, id: Id) -> EndSignal<'_> {
        let notify = Arc::clone(
            lock(&self.inner.ended)
                .entry(id)
                .or_insert_with(|| Arc::new(tokio::sync::Notify::new())),
        );
        EndSignal {
            link: self,
            id,
            notify,
        }
    }

    // ------------------------------------------------------------ the clocks

    async fn tick_loop(&self) {
        let mut ticks: u32 = 0;
        let mut interval = tokio::time::interval(TICK_EVERY);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = self.inner.shutdown.cancelled() => return,
                _ = interval.tick() => {}
            }
            ticks = ticks.wrapping_add(1);
            self.expire_tool_gateway_reports();
            if let Err(error) = self.advance_component_updates().await {
                tracing::warn!(%error, "physical component updates could not be advanced");
            }
            let entries: Vec<Arc<MachineEntry>> = lock(&self.inner.machines)
                .values()
                .filter_map(|cell| cell.get().cloned())
                .collect();
            for entry in &entries {
                self.adopt_watch_commands(entry).await;
                entry
                    .controller
                    .commands()
                    .tick(tokio::time::Instant::now());
                self.sync_commands(entry).await;
                if ticks.is_multiple_of(SWEEP_EVERY_TICKS) {
                    self.discover(entry, false);
                }
            }
            if ticks.is_multiple_of(SWEEP_EVERY_TICKS) {
                // A command a loaded link follows is ended by that link (its issuer lets one that no machine
                // took expire, and its mirror writes it); its row may not yet say that its machine took it,
                // and the sweep must not end one its machine is running (C-turns).
                let followed: Vec<Id> = entries
                    .iter()
                    .flat_map(|entry| {
                        lock(&entry.state)
                            .tracked
                            .keys()
                            .copied()
                            .collect::<Vec<_>>()
                    })
                    .collect();
                let swept = async {
                    let mut conn = self.inner.db.acquire().await?;
                    queries::expire_unstarted(&mut conn, self.inner.clock.now(), &followed).await
                }
                .await;
                match swept {
                    Ok(expired) if !expired.is_empty() => self.inner.finished.notify_waiters(),
                    Ok(_) => {}
                    Err(error) => tracing::warn!(%error, "expired commands could not be swept"),
                }
            }
        }
    }

    // ------------------------------------------------------------ terminals

    async fn terminal_loop(
        &self,
        mut out: mpsc::UnboundedReceiver<ApiOut>,
        #[cfg(feature = "test-observers")] observed: Option<
            orch_link::test_observers::ReceiverLifetime,
        >,
    ) {
        loop {
            let item = tokio::select! {
                () = self.inner.shutdown.cancelled() => return,
                item = out.recv() => item,
            };
            let Some(item) = item else { return };
            #[cfg(feature = "test-observers")]
            let flight = observed
                .as_ref()
                .map(|observed| observed.selected(item.observed_bytes()));
            let machine = match &item {
                ApiOut::Text(frame) => machine_of(frame),
                ApiOut::Data(data) => Some(data.machine_id),
                ApiOut::Datagram { machine, .. } => Some(*machine),
            };
            let Some(machine) = machine else {
                #[cfg(feature = "test-observers")]
                if let Some(flight) = flight {
                    flight.processed();
                }
                continue;
            };
            self.note_terminal_frame(&item);
            let gateway = lock(&self.inner.machines)
                .get(&machine)
                .and_then(|cell| cell.get().cloned())
                .and_then(|entry| entry.route())
                .map(|route| route.gateway);
            if let ApiOut::Datagram { machine, packet } = item {
                if let Some(gateway) = gateway {
                    let sent = gateway.send_datagram(machine, packet);
                    #[cfg(feature = "test-observers")]
                    if let Some(flight) = flight {
                        if sent {
                            flight.complete();
                        } else {
                            flight.processed();
                        }
                    }
                    #[cfg(not(feature = "test-observers"))]
                    let _ = sent;
                } else {
                    #[cfg(feature = "test-observers")]
                    if let Some(flight) = flight {
                        flight.processed();
                    }
                }
                continue;
            }
            let delivered = match (&gateway, &item) {
                (Some(gateway), ApiOut::Text(frame)) => gateway.send(frame.as_ref().clone()),
                (Some(gateway), ApiOut::Data(data)) => gateway.send_data(data),
                (Some(_), ApiOut::Datagram { .. }) => false,
                (None, _) => false,
            };
            #[cfg(feature = "test-observers")]
            if let Some(flight) = flight {
                if delivered {
                    flight.complete();
                } else {
                    flight.processed();
                }
            }
            if !delivered
                && let ApiOut::Text(frame) = &item
                && let BackplaneFrame::TunOpen(open) = frame.as_ref()
            {
                // Nobody can carry the opening: say so now, not after the
                // time an opening is waited for.
                self.inner.terminals.on_frame(BackplaneFrame::TunOpenErr(
                    orch_link_contract::backplane::TunOpenErr {
                        machine_id: open.machine_id,
                        channel: open.channel,
                        code: orch_link_contract::tunnels::OpenErrorCode::PeerOffline,
                        detail: "the machine has no session".to_owned(),
                    },
                ));
            }
        }
    }

    fn note_terminal_frame(&self, item: &ApiOut) {
        let mut channels = lock(&self.inner.terminal_channels);
        if let ApiOut::Text(frame) = item {
            match frame.as_ref() {
                BackplaneFrame::TunOpen(open) => {
                    channels
                        .entry(open.machine_id)
                        .or_default()
                        .insert(open.channel);
                }
                BackplaneFrame::TunClose(close) => {
                    if let Some(open) = channels.get_mut(&close.machine_id) {
                        open.remove(&close.channel);
                    }
                }
                _ => {}
            }
        }
    }

    /// Ends the terminals of a machine whose session is gone: the tunnels
    /// the gateway held for them are gone with it.
    fn close_terminals_of(&self, machine: Id) {
        let open = lock(&self.inner.terminal_channels).remove(&machine);
        for channel in open.into_iter().flatten() {
            self.inner.terminals.on_frame(BackplaneFrame::TunClose(
                orch_link_contract::backplane::TunClose {
                    machine_id: machine,
                    channel,
                    code: orch_link_contract::tunnels::CloseCode::Reset,
                    detail: "the machine's session ended".to_owned(),
                },
            ));
        }
    }

    // ------------------------------------------------------------ a gateway's connection

    /// Serves one connection of a gateway until it ends.
    pub async fn serve_gateway(&self, socket: WebSocket) {
        let ceiling = self.backplane_bytes();
        let (sink, mut source) = socket.split();
        let first = tokio::time::timeout(HELLO_TIMEOUT, source.next()).await;
        let hello = match first {
            Ok(Some(Ok(Message::Text(text)))) => {
                match frames::decode::<BackplaneFrame>(text.as_str(), ceiling) {
                    Ok(Text::Known(BackplaneFrame::GwHello(hello))) => hello,
                    _ => return,
                }
            }
            _ => return,
        };
        let (out, mut queued) = mpsc::unbounded_channel();
        let gateway = Arc::new(GatewayConn {
            generation: self.inner.generations.fetch_add(1, Ordering::Relaxed),
            out,
            closed: CancellationToken::new(),
            stats: Mutex::new(None),
            started_at: hello
                .started_at
                .unwrap_or_else(|| orch_types::Time::new(self.inner.clock.now())),
            #[cfg(feature = "test-observers")]
            observed: orch_link::test_observers::QueueGauge::new("api.backplane"),
        });
        let replaced =
            lock(&self.inner.gateways).insert(hello.gateway_id.clone(), Arc::clone(&gateway));
        if let Some(old) = replaced {
            tracing::info!(gateway = %hello.gateway_id, "a gateway came back before its old connection was given up");
            old.closed.cancel();
        }
        tracing::info!(gateway = %hello.gateway_id, version = %hello.version, "a gateway connected");
        gateway.send(BackplaneFrame::ApiHello(ApiHello {
            ticket_public_key: self.inner.tickets.public_key(),
            limits: self.inner.settings.limits,
            versions: self.inner.settings.versions.clone(),
        }));
        gateway.send(BackplaneFrame::ToolSessionControl(
            orch_link_contract::tool_sessions::ToolSessionControl {
                refreshing: false,
                available: self.inner.tool_ready.load(Ordering::Acquire),
                admission_timeout_ms: self.inner.tool_wait_ms.load(Ordering::Acquire),
            },
        ));
        self.heartbeat(&hello.version, &gateway).await;

        let writer_closed = gateway.closed.clone();
        let limits = self.inner.settings.limits;
        #[cfg(feature = "test-observers")]
        let writer_observed = Arc::clone(&gateway.observed);
        let (transport_out, transport_queues) = backplane_queues(limits);
        let transport_closed = gateway.closed.clone();
        let transport_writer = tokio::spawn(async move {
            let result = write_loop(
                Box::new(ApiBackplaneSink(sink)),
                transport_queues,
                LinkMeter::new(),
                limits.frame_bytes(),
                transport_closed.clone(),
            )
            .await;
            transport_closed.cancel();
            result
        });
        let writer = tokio::spawn(async move {
            #[cfg(feature = "test-observers")]
            let _receiver_lifetime = writer_observed.receiver();
            let mut ping = tokio::time::interval(PING_EVERY);
            ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                let item = tokio::select! {
                    () = writer_closed.cancelled() => break,
                    _ = ping.tick() => {
                        if transport_out.keep_alive().is_err() { break; }
                        continue;
                    },
                    item = queued.recv() => match item { Some(item) => item, None => break },
                };
                #[cfg(feature = "test-observers")]
                let observed_send = writer_observed.selected(item.observed_bytes());
                let mut lease = None;
                let receipt = match item {
                    Outbound::Frame(frame) => {
                        #[cfg(feature = "test-observers")]
                        orch_link::test_observers::api_sending(frame.as_ref());
                        transport_out.backplane(frame.as_ref())
                    }
                    Outbound::Data(bytes) => {
                        transport_out.data_bytes_sent(bytes).map_err(Refused::from)
                    }
                    Outbound::Datagram { machine, packet } => {
                        let data = orch_link_contract::ports::BackplanePortDatagram {
                            machine_id: machine,
                            datagram: packet.frame.clone(),
                        };
                        let Ok(bytes) = data.encode() else {
                            continue;
                        };
                        lease = Some(packet);
                        transport_out.data_bytes_sent(bytes).map_err(Refused::from)
                    }
                };
                let receipt = match receipt {
                    Ok(receipt) => receipt,
                    Err(error) => {
                        tracing::error!(%error, "a frame of the backplane cannot be queued");
                        continue;
                    }
                };
                if lease.is_some() || cfg!(feature = "test-observers") {
                    tokio::spawn(async move {
                        if receipt.await.is_ok() {
                            if let Some(packet) = lease {
                                packet.delivered();
                            }
                            #[cfg(feature = "test-observers")]
                            observed_send.complete();
                        }
                    });
                }
            }
        });

        let dead_after = PING_EVERY * DEAD_AFTER_PINGS;
        let mut assembly = MessageAssembly::default();
        loop {
            let read_until = assembly
                .deadline(dead_after)
                .unwrap_or_else(|| tokio::time::Instant::now() + dead_after);
            let message = tokio::select! {
                () = gateway.closed.cancelled() => break,
                () = self.inner.shutdown.cancelled() => break,
                message = tokio::time::timeout_at(read_until, source.next()) => message,
            };
            let message = match message {
                Ok(Some(Ok(message))) => message,
                Ok(Some(Err(_)) | None) => break,
                Err(_) => {
                    tracing::warn!(gateway = %hello.gateway_id, "a gateway has been silent for too long");
                    break;
                }
            };
            match message {
                Message::Binary(bytes)
                    if bytes.first().is_some_and(|kind| PartFrame::is_kind(*kind)) =>
                {
                    match assembly.take_backplane(bytes, limits, tokio::time::Instant::now()) {
                        Ok(Some(text)) => match frames::decode::<BackplaneFrame>(&text, usize::MAX)
                        {
                            Ok(Text::Known(frame)) if text.len() <= ceiling || frame.is_paged() => {
                                #[cfg(feature = "test-observers")]
                                orch_link::test_observers::api_received(&frame);
                                self.on_frame(&gateway, &hello.version, frame).await;
                            }
                            _ => {
                                tracing::warn!("a gateway sent an invalid paged frame");
                                break;
                            }
                        },
                        Ok(None) => {}
                        Err(error) => {
                            tracing::warn!(%error, "a gateway sent an invalid part");
                            break;
                        }
                    }
                }
                Message::Text(text) => {
                    match frames::decode::<BackplaneFrame>(text.as_str(), ceiling) {
                        Ok(Text::Known(frame)) => {
                            #[cfg(feature = "test-observers")]
                            orch_link::test_observers::api_received(&frame);
                            self.on_frame(&gateway, &hello.version, frame).await
                        }
                        Ok(Text::Unknown(kind)) => {
                            tracing::debug!(kind, "a frame of an unknown type was passed over");
                        }
                        Err(error) => {
                            tracing::warn!(%error, "a gateway sent a frame that is not one");
                            break;
                        }
                    }
                }
                Message::Binary(bytes)
                    if bytes.first() == Some(&orch_link_contract::ports::PortDatagram::KIND) =>
                {
                    if let Ok(data) =
                        orch_link_contract::ports::BackplanePortDatagram::decode(bytes)
                    {
                        self.inner.terminals.on_datagram(data);
                    }
                }
                Message::Binary(bytes) => match BackplaneData::decode(bytes) {
                    Ok(data) => self.inner.terminals.on_data(data),
                    Err(error) => {
                        tracing::warn!(%error, "a gateway sent data that is not data");
                        break;
                    }
                },
                Message::Close(_) => break,
                Message::Ping(_) | Message::Pong(_) => {}
            }
        }
        gateway.closed.cancel();
        let _ = writer.await;
        let _ = transport_writer.await;
        self.gateway_lost(&gateway, &hello.gateway_id).await;
    }

    async fn on_frame(&self, gateway: &Arc<GatewayConn>, version: &str, frame: BackplaneFrame) {
        if !frame.sent_by(orch_link_contract::backplane::BackplaneSide::Gateway) {
            tracing::warn!("a gateway sent a frame that only the system sends");
            return;
        }
        match frame {
            BackplaneFrame::PortConnectionsReply(reply) => {
                let pending = {
                    let mut pending = lock(&self.inner.port_queries);
                    if pending
                        .get(&reply.request_ref)
                        .is_some_and(|(env, generation, owner, _)| {
                            *env == reply.environment_id
                                && *generation == gateway.generation
                                && owner.is_none()
                        })
                    {
                        pending.remove(&reply.request_ref)
                    } else {
                        None
                    }
                };
                if let Some((_, _, _, answer)) = pending {
                    let _ = answer.send(reply.connections);
                }
            }
            BackplaneFrame::ToolSessionQuery(query) => {
                let link = self.clone();
                let gateway = Arc::clone(gateway);
                let permit = Arc::clone(&self.inner.machine_request_slots).try_acquire_owned();
                if self.inner.tool_ready.load(Ordering::Acquire)
                    && let Ok(permit) = permit
                {
                    tokio::spawn(async move {
                        let _permit = permit;
                        let wait =
                            Duration::from_millis(link.inner.tool_wait_ms.load(Ordering::Acquire));
                        let reply = tokio::time::timeout(wait, link.authorize_tool_session(&query))
                            .await
                            .unwrap_or(orch_link_contract::tool_sessions::ToolSessionReply {
                                n: query.n,
                                allowed: false,
                                revision: 0,
                            });
                        gateway.send(BackplaneFrame::ToolSessionReply(reply));
                    });
                } else {
                    gateway.send(BackplaneFrame::ToolSessionReply(
                        orch_link_contract::tool_sessions::ToolSessionReply {
                            n: query.n,
                            allowed: false,
                            revision: 0,
                        },
                    ));
                }
            }
            BackplaneFrame::AuthQuery(query) => {
                let link = self.clone();
                let gateway = Arc::clone(gateway);
                tokio::spawn(async move {
                    let reply = link.authorize(&query).await;
                    gateway.send(BackplaneFrame::AuthReply(reply));
                });
            }
            BackplaneFrame::MachineUp(up) => self.machine_up(gateway, up).await,
            BackplaneFrame::MachineDown(down) => self.machine_down(down).await,
            BackplaneFrame::DownRefused(refused) => self.down_refused(refused),
            BackplaneFrame::Up(up) => {
                if !up.purpose.is_primary() {
                    return;
                }
                self.route_up(gateway, up.machine_id, up.session_id, up.frame)
                    .await
            }
            BackplaneFrame::Stats(mut stats) => {
                let samples = std::mem::take(&mut stats.metrics);
                *lock(&gateway.stats) = Some(stats);
                // What the figures write goes to the database on a task of its own: this reader serves every
                // machine behind the gateway, and waits for no pool (C-turns).
                let link = self.clone();
                let gateway = Arc::clone(gateway);
                let version = version.to_owned();
                tokio::spawn(async move {
                    if link.inner.store_metrics {
                        let result = async {
                            let mut conn = link.inner.db.acquire().await?;
                            orch_db::queries::metrics::write_process_samples(
                                &mut conn,
                                link.inner.clock.now(),
                                "gateway",
                                run_id(gateway.generation),
                                &samples,
                            )
                            .await
                        }
                        .await;
                        if let Err(error) = result {
                            tracing::debug!(%error,"the gateway's measured interval could not be stored");
                        }
                    }
                    link.heartbeat(&version, &gateway).await;
                    link.touch_seen(&gateway).await;
                });
            }
            frame @ (BackplaneFrame::TunOpenOk(_)
            | BackplaneFrame::TunOpenErr(_)
            | BackplaneFrame::TunCredit(_)
            | BackplaneFrame::TunEof(_)
            | BackplaneFrame::TunClose(_)
            | BackplaneFrame::TunText(_)) => {
                if let BackplaneFrame::TunClose(close) = &frame
                    && let Some(open) =
                        lock(&self.inner.terminal_channels).get_mut(&close.machine_id)
                {
                    open.remove(&close.channel);
                }
                self.inner.terminals.on_frame(frame);
            }
            BackplaneFrame::GwHello(_)
            | BackplaneFrame::ApiHello(_)
            | BackplaneFrame::ToolSessionReply(_)
            | BackplaneFrame::ToolSessionUpdate(_)
            | BackplaneFrame::ToolSessionControl(_)
            | BackplaneFrame::AuthReply(_)
            | BackplaneFrame::Down(_)
            | BackplaneFrame::Kick(_)
            | BackplaneFrame::TunOpen(_) => {}
            BackplaneFrame::PortConnectionsQuery(_) => {}
        }
    }

    /// The machines whose sessions this gateway holds are seen now: their last-seen time moves,
    /// at most once in [`SEEN_EVERY_SECS`] for each, at the gateway's figures (every
    /// `STATS_EVERY_SECS`), so a machine that stays connected never reads as seen long ago.
    async fn touch_seen(&self, gateway: &Arc<GatewayConn>) {
        let held: Vec<Id> = lock(&self.inner.machines)
            .values()
            .filter_map(|cell| cell.get().cloned())
            .filter(|entry| {
                entry
                    .route()
                    .is_some_and(|route| Arc::ptr_eq(&route.gateway, gateway))
            })
            .map(|entry| entry.id)
            .collect();
        if held.is_empty() {
            return;
        }
        let now = self.inner.clock.now();
        let result = async {
            let mut conn = self.inner.db.acquire().await?;
            resources::touch_seen(&mut conn, &held, now, SEEN_EVERY_SECS).await
        }
        .await;
        if let Err(error) = result {
            tracing::warn!(%error, "the machines' last-seen times could not be written");
        }
    }

    async fn heartbeat(&self, version: &str, gateway: &GatewayConn) {
        let now = self.inner.clock.now();
        let run = run_id(gateway.generation);
        let result = async {
            let mut conn = self.inner.db.acquire().await?;
            let started_at = gateway.started_at.get();
            orch_db::heartbeat::beat(&mut conn, "gateway", run, version, started_at, now).await
        }
        .await;
        if let Err(error) = result {
            tracing::warn!(%error, "the gateway's heartbeat could not be written");
        }
    }

    /// A gateway's connection ended: the sessions it held are gone with it.
    async fn gateway_lost(&self, gateway: &Arc<GatewayConn>, gateway_id: &str) {
        {
            let mut gateways = lock(&self.inner.gateways);
            if gateways
                .get(gateway_id)
                .is_some_and(|current| current.generation == gateway.generation)
            {
                gateways.remove(gateway_id);
            }
        }
        tracing::info!(gateway = %gateway_id, "a gateway is gone");
        let entries: Vec<Arc<MachineEntry>> = lock(&self.inner.machines)
            .values()
            .filter_map(|cell| cell.get().cloned())
            .collect();
        for entry in entries {
            let lost = {
                let mut state = lock(&entry.state);
                match &state.route {
                    Some(route) if route.gateway.generation == gateway.generation => {
                        let session = route.session_id;
                        state.route = None;
                        Some(session)
                    }
                    _ => None,
                }
            };
            if let Some(session) = lost {
                entry.controller.session_down(session);
                self.sync_commands(&entry).await;
                self.close_terminals_of(entry.id);
            }
        }
    }
}

// Commands for transient watches may have been issued by another API process.
impl Link {
    async fn adopt_watch_commands(&self, entry: &MachineEntry) {
        if !entry.is_online() {
            return;
        }
        let open = async {
            let mut conn = self.inner.db.acquire().await?;
            queries::open_commands(&mut conn, entry.id).await
        }
        .await;
        match open {
            Ok(open) => {
                for row in open {
                    if matches!(row.kind.as_str(), "watch.set" | "fs.list" | "fs.unwatch") {
                        let progress = if row.state == "accepted" {
                            match row.key_phase {
                                1 => Progress::Running,
                                2 => Progress::Released,
                                _ => Progress::Accepted,
                            }
                        } else {
                            Progress::Queued
                        };
                        entry.adopt(crate::dispatch::cmd_of(&row), progress);
                    }
                }
            }
            Err(error) => {
                tracing::debug!(%error, "watch commands issued elsewhere could not be read")
            }
        }
    }
}

/// The identifier a gateway's connection reports as its run: the same for
/// the life of one connection.
fn run_id(generation: u64) -> Id {
    let mut bytes = [0u8; 16];
    bytes[8..].copy_from_slice(&generation.to_be_bytes());
    Id::from_bytes(bytes)
}

fn machine_of(frame: &BackplaneFrame) -> Option<Id> {
    match frame {
        BackplaneFrame::TunOpen(f) => Some(f.machine_id),
        BackplaneFrame::TunCredit(f) => Some(f.machine_id),
        BackplaneFrame::TunEof(f) => Some(f.machine_id),
        BackplaneFrame::TunClose(f) => Some(f.machine_id),
        BackplaneFrame::TunText(f) => Some(f.machine_id),
        _ => None,
    }
}

fn role_name(role: &Role) -> String {
    match serde_json::to_value(role) {
        Ok(Json::String(name)) => name,
        _ => String::new(),
    }
}

fn roles_of(names: &[String]) -> Vec<Role> {
    names
        .iter()
        .filter_map(|name| serde_json::from_value(Json::String(name.clone())).ok())
        .collect()
}

struct PortQueryRegistration<'a> {
    link: &'a Link,
    reference: Id,
}

impl Drop for PortQueryRegistration<'_> {
    fn drop(&mut self) {
        lock(&self.link.inner.port_queries).remove(&self.reference);
    }
}

/// Records native receipts before publishing terminal command state.
pub(crate) async fn retain_native_reply(
    conn: &mut Conn,
    machine: Id,
    command: Id,
    outcome: &Result<Json, CommandError>,
    at: DateTime<Utc>,
) -> Result<(), DbError> {
    if let Ok(written) = outcome {
        orch_engine::operation_scope::upload_session::retain_verified(
            conn, machine, command, written, at,
        )
        .await?;
        orch_engine::jobs::workspace_upload::retain_native_result(
            conn, machine, command, written, at,
        )
        .await?;
    }
    orch_db::queries::provider_relay::command_done(conn, machine, command, at).await?;
    Ok(())
}

/// Writes one state of a command into its row, on a connection the caller holds. Each write moves a row
/// only forward, whatever was written before it.
pub(crate) async fn write_progress(
    conn: &mut Conn,
    id: Id,
    progress: &Progress,
    clock: &dyn orch_types::Clock,
) -> Result<(), DbError> {
    if !progress.is_final() {
        return write_progress_in(conn, id, progress, clock).await;
    }
    use sqlx::Connection as _;
    let mut tx = conn.begin().await.map_err(DbError::from)?;
    match write_progress_in(&mut tx, id, progress, clock).await {
        Ok(()) => tx.commit().await.map_err(DbError::from),
        Err(error) if error.data_code().is_some() => {
            let code = error.data_code().unwrap_or("22000").to_owned();
            tx.rollback().await.map_err(DbError::from)?;
            let mut tx = conn.begin().await.map_err(DbError::from)?;
            queries::record_command_storage_gap(&mut tx, id, &code, clock.now()).await?;
            let failure = Progress::Failed(command_storage_error(&code));
            write_progress_in(&mut tx, id, &failure, clock).await?;
            tx.commit().await.map_err(DbError::from)
        }
        Err(error) => Err(error),
    }
}

fn command_storage_error(code: &str) -> CommandError {
    CommandError {
        code: "storage.data".to_owned(),
        detail: "The native reply could not be stored.".to_owned(),
        retryable: false,
        details: Some(serde_json::json!({"sqlstate":code})),
    }
}

async fn write_progress_in(
    conn: &mut Conn,
    id: Id,
    progress: &Progress,
    clock: &dyn orch_types::Clock,
) -> Result<(), DbError> {
    let now = clock.now();
    if matches!(progress, Progress::Succeeded(_)) {
        let copy = orch_engine::jobs::provider_provision::recorded_credential_copy(conn, id)
            .await
            .map_err(native_import_error)?;
        if let Some(copy) = copy {
            use sqlx::Connection as _;
            let mut tx = conn.begin().await.map_err(DbError::from)?;
            copy.lock_source(&mut tx)
                .await
                .map_err(native_import_error)?;
            let Progress::Succeeded(result) = progress else {
                return Ok(());
            };
            queries::finish_command(&mut tx, id, &queries::Ending::Succeeded(result), now).await?;
            copy.reconcile(&mut tx, clock)
                .await
                .map_err(native_import_error)?;
            tx.commit().await.map_err(DbError::from)?;
            return Ok(());
        }
        let source = orch_engine::environment_mcp::existing::recorded_command(conn, id)
            .await
            .map_err(native_import_error)?;
        if let Some(source) = source {
            use sqlx::Connection as _;
            let mut tx = conn.begin().await.map_err(DbError::from)?;
            if source.changes_authority() {
                orch_db::queries::transaction_guard::lock_authority(&mut tx).await?;
            }
            source
                .lock_source(&mut tx)
                .await
                .map_err(native_import_error)?;
            let Progress::Succeeded(result) = progress else {
                return Ok(());
            };
            queries::finish_command(&mut tx, id, &queries::Ending::Succeeded(result), now).await?;
            source
                .reconcile(&mut tx, clock)
                .await
                .map_err(native_import_error)?;
            tx.commit().await.map_err(DbError::from)?;
            return Ok(());
        }
    }
    match progress {
        Progress::Queued => {
            queries::mark_queued(conn, id, now).await?;
        }
        // Handing over is written from the hand-overs the link keeps ([`Link::sync_commands`]).
        Progress::Sent => {}
        Progress::Accepted | Progress::Running | Progress::Released => {
            let phase = progress.key_phase().map_or(0, |phase| phase as i16);
            queries::mark_accepted_phase(conn, id, phase, now).await?;
        }
        Progress::Succeeded(result) => {
            queries::finish_command(conn, id, &queries::Ending::Succeeded(result), now).await?;
        }
        Progress::Failed(error) => {
            let error = serde_json::to_value(error).unwrap_or(Json::Null);
            queries::finish_command(conn, id, &queries::Ending::Failed(&error), now).await?;
        }
        Progress::Expired => {
            queries::finish_command(conn, id, &queries::Ending::Expired, now).await?;
        }
        Progress::Cancelled => {
            queries::finish_command(conn, id, &queries::Ending::Cancelled, now).await?;
        }
    }
    Ok(())
}

fn native_import_error(error: orch_engine::EngineError) -> DbError {
    if let Some(code) = error.data_code() {
        return DbError::Data {
            code: code.to_owned(),
        };
    }
    match error {
        orch_engine::EngineError::Db(error) => error,
        error => DbError::Other(sqlx::Error::Protocol(error.to_string())),
    }
}

/// A caller's wait for one command to end ([`Link::end_signal`]): told by the mirror that writes its end,
/// and forgotten when the last one that waits for that command stops.
pub struct EndSignal<'a> {
    link: &'a Link,
    id: Id,
    notify: Arc<tokio::sync::Notify>,
}

impl EndSignal<'_> {
    /// Resolves when the command is said to have ended, from the moment this is made and enabled.
    pub fn notified(&self) -> tokio::sync::futures::Notified<'_> {
        self.notify.notified()
    }
}

impl Drop for EndSignal<'_> {
    fn drop(&mut self) {
        let mut ended = lock(&self.link.inner.ended);
        // The table holds one, this wait another: nobody else waits for the command.
        if ended
            .get(&self.id)
            .is_some_and(|kept| Arc::ptr_eq(kept, &self.notify) && Arc::strong_count(kept) <= 2)
        {
            ended.remove(&self.id);
        }
    }
}

#[path = "backplane/tunnel_routing.rs"]
pub mod tunnel_routing;

// Replacement enrollment and certificate handover through session authorization.
#[cfg(any(test, feature = "test-support"))]
#[path = "backplane/component_update_tests.rs"]
pub mod component_update_tests;

#[cfg(any(test, feature = "test-support"))]
#[path = "backplane/reenrollment_tests.rs"]
pub mod reenrollment_tests;

#[cfg(any(test, feature = "test-support"))]
#[path = "backplane/rate_presence_tests.rs"]
pub mod rate_presence_tests;

#[cfg(any(test, feature = "test-support"))]
#[path = "backplane/binding_tests.rs"]
pub mod binding_tests;

#[path = "backplane/port_records.rs"]
pub mod port_records;

#[path = "backplane/report_sources.rs"]
pub mod report_sources;

#[cfg(any(test, feature = "test-support"))]
#[path = "backplane/session_source_tests.rs"]
pub mod session_source_tests;

#[cfg(any(test, feature = "test-support"))]
#[path = "backplane/machine_report_tests.rs"]
pub mod machine_report_tests;

#[path = "backplane/report_refusals.rs"]
pub mod report_refusals;
#[path = "backplane/spool_status.rs"]
mod spool_status;

#[cfg(any(test, feature = "test-support"))]
#[path = "backplane/command_admission_tests.rs"]
pub mod command_admission_tests;

#[path = "backplane/tool_sessions.rs"]
mod tool_sessions;
