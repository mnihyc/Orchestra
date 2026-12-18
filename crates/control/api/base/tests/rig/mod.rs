//! A whole system for the tests of threads over HTTP: the application with every bound request and the access engine behind it, a thread engine that sends its commands to a scripted machine reached through a hub, and the rows of a provider, an agent profile and an environment that were made through the queries because their requests belong to another part.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]
#![allow(dead_code, reason = "each test file uses some of what is here")]

use crate::places::Who;

use crate::places::make_org;

use crate::places::make_project;

use crate::places::make_topic;

use crate::places::person;

use crate::support::World;

use async_trait::async_trait;

use chrono::DateTime;

use chrono::Utc;

use orch_api_contract::nodes::Org;

use orch_api_contract::nodes::Project;

use orch_api_contract::nodes::Topic;

use orch_api_contract::threads::ContentPart;

use orch_api_contract::threads::ItemPayload;

use orch_api_core::backplane::Link;

use orch_api_core::registry::Registry;

use orch_api_core::state::AppState;

use orch_api_core::testing::TestApp;

use orch_api_core::thread_access::AuthzAccess;

use orch_build_info::BuildInfo;

use orch_db::Db;

use orch_db::queries::access::NewEntry;

use orch_db::queries::access::PageKey;

use orch_db::queries::access::insert_entry;

use orch_db::queries::link as link_queries;

use orch_db::queries::resources::testing::insert_machine;

use orch_engine::commands::Commands;

use orch_engine::commands::CommandsError;

use orch_engine::commands::Info;

use orch_engine::commands::Outcome;

use orch_engine::commands::Outgoing;

use orch_engine::commands::Stage;

use orch_engine::config::EngineConfig;

use orch_engine::live::Discard;

use orch_engine::Engine;

use orch_engine::EngineParts;

use orch_link::commands::CommandHandle;

use orch_link::commands::Progress;

use orch_link::controller::ControllerLink;

use orch_link::controller::Notice;

use orch_link_contract::commands::AgentStartResult;

use orch_link_contract::commands::Cmd;

use orch_link_contract::commands::Command;

use orch_link_contract::commands::CommandError;

use orch_link_contract::commands::CommandKind;

use orch_link_contract::commands::CommandResult;

use orch_link_contract::commands::Empty;

use orch_link_contract::commands::ErrorCode;

use orch_link_contract::commands::SessionMode;

use orch_link_contract::commands::SessionOpenResult;

use orch_link_contract::commands::TurnStart;

use orch_link_contract::events::DeltaField;

use orch_link_contract::events::EmittedItemKind;

use orch_link_contract::events::Event;

use orch_link_contract::events::ItemCompleted;

use orch_link_contract::events::ItemDelta;

use orch_link_contract::events::ItemStarted;

use orch_link_contract::events::TurnCompleted;

use orch_link_contract::events::TurnOutcome;

use orch_link_contract::events::TurnStarted;

use orch_link_contract::session::Role;

use orch_link_contract::streams::Stream;

use orch_testkit::doubles::link::Hub;

use orch_testkit::doubles::link::MachineRecord;

use orch_testkit::doubles::link::TestPki;

use orch_testkit::doubles::machine::MachineSpec;

use orch_testkit::doubles::machine::ScriptedMachine;

use orch_types::Clock;

use orch_types::Id;

use orch_types::Json;

use orch_types::Time;

use orch_types::new_id;

use serde_json::json;

use std::collections::HashMap;

use std::collections::VecDeque;

use std::sync::Arc;

use std::sync::Mutex;

use std::sync::MutexGuard;

use std::sync::PoisonError;

use std::time::Duration;

use std::time::Instant;

use tokio::sync::mpsc;
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How long a test waits for something to happen before it fails.
pub const PATIENCE: Duration = Duration::from_secs(25);

/// The model the tests' agent runs.
pub const MODEL: &str = "fake-1";

/// How long a test waits for a job that writes or reads an archive. Such a job compresses, which a debug build on
/// a busy machine does slowly, and it says its phase while it works.
pub const ARCHIVE_PATIENCE: Duration = Duration::from_secs(120);

/// Waits until `check` holds, looking again every few milliseconds.
pub async fn eventually<F, Fut>(what: &str, check: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    eventually_within(what, PATIENCE, check).await;
}

/// As `eventually`, with a patience of its own.
pub async fn eventually_within<F, Fut>(what: &str, patience: Duration, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let started = Instant::now();
    loop {
        if check().await {
            return;
        }
        assert!(started.elapsed() < patience, "gave up waiting for: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// What the tests' agent declares of itself.
pub fn descriptor() -> Json {
    json!({
        "kind": "fake", "adapter_version": 1,
        "harness": { "name": "Fake", "version": "1.0.0", "supported_range": ">=1.0.0", "status": "supported" },
        "arrangements": [
            { "type": "together" },
            { "type": "separated", "executor": "orch-exec", "executor_version": "*", "tool_sets": ["plain"] }
        ],
        "native_provider": { "harness_kind": "fake", "title": "Fake subscription", "arrangements": ["separated"] },
        "forwarded_protocols": ["openai-responses"],
        "approval_modes": ["ask", "on_request", "bypass"],
        "sandbox_modes": ["read_only", "workspace", "open"],
        "side_thread_modes": ["read_only"],
        "capabilities": {
            "steer": true, "interrupt": true, "approvals": ["command", "file_change", "user_input"],
            "input_images": true, "usage_tokens": true, "memory": "none"
        },
        "parameters": []
    })
}

/// The waits of the engine in a test: short, so that nothing waits for a minute.
pub fn engine_config() -> EngineConfig {
    EngineConfig {
        interrupt_force: Duration::from_millis(1_500),
        start_timeout: Duration::from_millis(6_000),
        sweep_every: Duration::from_millis(40),
        recheck_every: Duration::from_millis(250),
        post_commit_grace: Duration::from_millis(5),
        sweep_batch: 200,
        // Growing text is held as a deployment holds it, for a tenth of its interval.
        stream_flush: Duration::from_millis(100),
        cap_check: Duration::ZERO,
        ..EngineConfig::default()
    }
}

// ---------------------------------------------------------------- the engine's commands

struct Issued {
    link: ControllerLink,
    mirrored: bool,
    session_offer: Option<Box<orch_engine::tools::catalogue::AcceptedOrchTools>>,
    authority: Option<orch_engine::commands::CommandAuthority>,
    return_source: Option<orch_engine::credentials::handover_authority::ReturnSource>,
    machine: Id,
    kind: String,
    key: Option<String>,
    body: Json,
    deadline: Time,
    handle: CommandHandle,
    at: DateTime<Utc>,
}

/// The API's end of a machine's commands: each is kept from the moment it is issued, and a command asked
/// for twice under one identifier is made once.
pub struct ScriptedCommands {
    /// Optional exact native mapping used by operation tests; absent means unsupported.
    pub native: Mutex<Option<orch_api_contract::native::NativeCatalog>>,
    db: Db,
    access: Arc<dyn orch_engine::access::ResourceAccess>,
    link: ControllerLink,
    peers: Mutex<HashMap<Id, ControllerLink>>,
    issued: Mutex<HashMap<Id, Issued>>,
    issue_stops: Mutex<HashMap<CommandKind, tokio::sync::oneshot::Sender<Outgoing>>>,
    turn_wire: Mutex<Option<std::sync::Weak<AppState>>>,
    clock: Arc<dyn Clock>,
}

fn stage_of(progress: &Progress) -> Stage {
    match progress {
        Progress::Queued => Stage::Queued,
        Progress::Sent => Stage::Sent,
        Progress::Accepted | Progress::Running | Progress::Released => Stage::Accepted,
        _ => Stage::Over,
    }
}

fn outcome_of(progress: &Progress) -> Option<Outcome> {
    match progress {
        Progress::Succeeded(body) => Some(Outcome::Succeeded(body.clone())),
        Progress::Failed(error) => Some(Outcome::Failed(error.clone())),
        Progress::Expired => Some(Outcome::Expired),
        Progress::Cancelled => Some(Outcome::Cancelled),
        _ => None,
    }
}

impl ScriptedCommands {
    /// Check each stored turn start on the real API wire path before the machine receives it.
    pub fn check_turn_starts_on_wire(&self, app: &Arc<AppState>) {
        *lock(&self.turn_wire) = Some(Arc::downgrade(app));
    }

    async fn settle_finished(&self) -> Result<(), CommandsError> {
        let finished: Vec<_> = lock(&self.issued)
            .iter()
            .filter_map(|(id, entry)| {
                (!entry.mirrored)
                    .then(|| outcome_of(&entry.handle.progress()).map(|outcome| (*id, outcome)))
                    .flatten()
            })
            .collect();
        for (id, outcome) in finished {
            let error = match &outcome {
                Outcome::Failed(error) => Some(
                    serde_json::to_value(error)
                        .map_err(|error| CommandsError::Body(error.to_string()))?,
                ),
                _ => None,
            };
            let ending = match &outcome {
                Outcome::Succeeded(value) => link_queries::Ending::Succeeded(value),
                Outcome::Failed(_) => link_queries::Ending::Failed(
                    error.as_ref().expect("a failed receipt has its error"),
                ),
                Outcome::Cancelled => link_queries::Ending::Cancelled,
                Outcome::Expired => link_queries::Ending::Expired,
            };
            let mut conn = self
                .db
                .acquire()
                .await
                .map_err(|error| CommandsError::Other(error.to_string()))?;
            link_queries::finish_command(&mut conn, id, &ending, self.clock.now())
                .await
                .map_err(|error| CommandsError::Other(error.to_string()))?;
            if let Some(entry) = lock(&self.issued).get_mut(&id) {
                entry.mirrored = true;
            }
        }
        Ok(())
    }

    /// Observe the next real attempt of this kind before journal or link delivery, then
    /// keep its owning future pending until cancelled. There is no release that could
    /// resume work under a source checked before the stop.
    pub fn stop_next_issue(&self, kind: CommandKind) -> tokio::sync::oneshot::Receiver<Outgoing> {
        let (stopped, observed) = tokio::sync::oneshot::channel();
        assert!(lock(&self.issue_stops).insert(kind, stopped).is_none());
        observed
    }

    /// The actual immutable issued envelope, for exact test-only origin correlation.
    /// Commands without authority keep None; private envelopes are never logged.
    pub fn issued_authority(&self, id: Id) -> Option<orch_engine::commands::CommandAuthority> {
        lock(&self.issued)
            .get(&id)
            .and_then(|entry| entry.authority.clone())
    }

    /// The actual issued envelope and its wire deadline, including in-process commands.
    /// Reading it neither inserts a durable command nor supplies any admission.
    pub fn issued_command(&self, id: Id) -> Option<(orch_engine::commands::RetainedCommand, Time)> {
        lock(&self.issued).get(&id).map(|entry| {
            (
                orch_engine::commands::RetainedCommand {
                    machine: entry.machine,
                    kind: entry.kind.clone(),
                    key: entry.key.clone(),
                    body: entry.body.clone(),
                },
                entry.deadline,
            )
        })
    }

    /// How many commands of any kind the API issued to the machine.
    pub fn issued_total(&self) -> usize {
        lock(&self.issued).len()
    }

    /// How many commands of a kind were issued.
    pub fn issued_of(&self, kind: &str) -> usize {
        lock(&self.issued)
            .values()
            .filter(|entry| entry.kind == kind)
            .count()
    }

    /// A wait observes the same durable terminal receipt as the production dispatcher.
    /// Commands without an admitted row remain solely in the scripted link.
    async fn complete_admitted(&self, id: Id, outcome: Outcome) -> Result<Outcome, CommandsError> {
        let error = match &outcome {
            Outcome::Failed(error) => Some(
                serde_json::to_value(error)
                    .map_err(|error| CommandsError::Body(error.to_string()))?,
            ),
            _ => None,
        };
        let ending = match &outcome {
            Outcome::Succeeded(value) => link_queries::Ending::Succeeded(value),
            Outcome::Failed(_) => link_queries::Ending::Failed(error.as_ref().unwrap()),
            Outcome::Expired => link_queries::Ending::Expired,
            Outcome::Cancelled => link_queries::Ending::Cancelled,
        };
        let mut tx = self
            .db
            .begin()
            .await
            .map_err(|error| CommandsError::Other(error.to_string()))?;
        link_queries::finish_command(&mut tx, id, &ending, self.clock.now())
            .await
            .map_err(|error| CommandsError::Other(error.to_string()))?;
        let retained = link_queries::command(&mut tx, id)
            .await
            .map_err(|error| CommandsError::Other(error.to_string()))?;
        tx.commit()
            .await
            .map_err(|error| CommandsError::Other(error.to_string()))?;
        let Some(retained) = retained else {
            return Ok(outcome);
        };
        match retained.state.as_str() {
            "succeeded" => Ok(Outcome::Succeeded(retained.result.unwrap_or(Json::Null))),
            "failed" => serde_json::from_value(retained.error.unwrap_or(Json::Null))
                .map(Outcome::Failed)
                .map_err(|error| CommandsError::Body(error.to_string())),
            "expired" => Ok(Outcome::Expired),
            "cancelled" => Ok(Outcome::Cancelled),
            _ => Err(CommandsError::Other(
                "the scripted command has no durable terminal receipt".into(),
            )),
        }
    }
}

#[async_trait]
impl Commands for ScriptedCommands {
    async fn retained_return_source(
        &self,
        id: Id,
    ) -> Result<Option<orch_engine::credentials::handover_authority::ReturnSource>, CommandsError>
    {
        Ok(lock(&self.issued)
            .get(&id)
            .and_then(|entry| entry.return_source.clone()))
    }
    async fn observe(&self, command: Outgoing) -> Result<Outcome, CommandsError> {
        if command.kind != CommandKind::SessionNativeActions {
            return Err(CommandsError::Other(
                "this scripted observation is unsupported".to_owned(),
            ));
        }
        let mut catalog = lock(&self.native).clone().unwrap_or_else(|| {
            orch_api_contract::native::NativeCatalog::unavailable(
                orch_api_contract::native::NativeCatalogState::Unsupported,
                "The scripted session offers no native selectors",
            )
        });
        if catalog.state == orch_api_contract::native::NativeCatalogState::Ready {
            catalog.revision = format!(
                "{}:{}",
                command.body["segment_id"].as_str().unwrap_or_default(),
                catalog.revision
            );
        }
        serde_json::to_value(catalog)
            .map(Outcome::Succeeded)
            .map_err(|error| CommandsError::Body(error.to_string()))
    }
    async fn retained_body(&self, id: Id) -> Result<Option<Json>, CommandsError> {
        Ok(lock(&self.issued).get(&id).map(|entry| entry.body.clone()))
    }
    async fn retained_session_offer(
        &self,
        id: Id,
    ) -> Result<Option<orch_engine::tools::catalogue::AcceptedOrchTools>, CommandsError> {
        Ok(lock(&self.issued)
            .get(&id)
            .and_then(|command| command.session_offer.as_deref().cloned()))
    }
    async fn retained_command(
        &self,
        id: Id,
    ) -> Result<Option<orch_engine::commands::RetainedCommand>, CommandsError> {
        Ok(self.issued_command(id).map(|(command, _)| command))
    }
    async fn issue_prepared(
        &self,
        mut command: Outgoing,
        before: Option<orch_engine::commands::BeforeCommand<'_>>,
    ) -> Result<(), CommandsError> {
        let stopped = { lock(&self.issue_stops).remove(&command.kind) };
        if let Some(stopped) = stopped {
            let _ = stopped.send(command);
            return std::future::pending().await;
        }
        if matches!(
            command.kind,
            CommandKind::TurnStart | CommandKind::TurnStartFenced
        ) {
            let wire = lock(&self.turn_wire).clone();
            if let Some(wire) = wire {
                let app = wire.upgrade().ok_or(CommandsError::Stopping)?;
                if !orch_api_core::testing::admit_stored_command(&app, command.id)
                    .await
                    .map_err(CommandsError::Other)?
                {
                    return Err(CommandsError::AuthorityMismatch);
                }
            }
        }
        let before = if paid_commands::needs_journal(&command) {
            command.deadline = Some(paid_commands::journal(self, &command, before).await?);
            None
        } else {
            before
        };
        let deadline = command.deadline.unwrap_or_else(|| {
            Time::new(
                self.clock.now()
                    + chrono::Duration::seconds(i64::from(command.kind.deadline_secs())),
            )
        });
        if lock(&self.issued).contains_key(&command.id) {
            if let Some(check) = before {
                check().map_err(CommandsError::BeforeEffect)?;
            }
            return Ok(());
        }
        let now = self.clock.now();
        let authority = command.authority.clone();
        let return_source = command
            .authority
            .as_ref()
            .and_then(|authority| authority.handover_source())
            .cloned();
        let facts = {
            let mut tx = self
                .db
                .begin()
                .await
                .map_err(|error| CommandsError::Other(error.to_string()))?;
            if let Some(check) = before {
                check().map_err(CommandsError::BeforeEffect)?;
            }
            let serial = command.key.wire();
            let private = authority
                .as_ref()
                .map(serde_json::to_value)
                .transpose()
                .map_err(|error| CommandsError::Body(error.to_string()))?;
            link_queries::insert_command_with_authority(
                &mut tx,
                &link_queries::NewCommand {
                    content_transit: command.content_transit,
                    native_target: command.native_target.as_ref(),
                    id: command.id,
                    machine_id: command.machine,
                    kind: command.kind.as_str(),
                    body: &command.body,
                    serial_key: serial.as_deref(),
                    deadline_at: deadline.get(),
                },
                now,
                private.as_ref(),
            )
            .await
            .map_err(|error| CommandsError::Other(error.to_string()))?;
            let facts =
                orch_db::queries::session_dependencies::command_tool_session(&mut tx, command.id)
                    .await
                    .map_err(|error| CommandsError::Other(error.to_string()))?;
            tx.commit()
                .await
                .map_err(|error| CommandsError::Other(error.to_string()))?;
            facts
        };
        let mut cmd = Cmd {
            authority_until: None,
            native_members: None,
            native_revision: None,
            native_target: command.native_target,
            id: command.id,
            kind: command.kind.as_str().to_owned(),
            key: command.key.wire(),
            deadline,
            body: command.body,
        };
        if let Some(facts) = facts {
            cmd.set_session_facts(&facts)
                .map_err(|error| CommandsError::Body(error.to_string()))?;
        }
        let kind = cmd.kind.clone();
        let key = cmd.key.clone();
        let body = cmd.body.clone();
        let mut issued = lock(&self.issued);
        if issued.contains_key(&command.id) {
            return Ok(());
        }
        let link = lock(&self.peers)
            .get(&command.machine)
            .cloned()
            .unwrap_or_else(|| self.link.clone());
        let handle = link.commands().issue(cmd);
        issued.insert(
            command.id,
            Issued {
                link,
                mirrored: false,
                session_offer: command.session_offer,
                authority,
                return_source,
                machine: command.machine,
                body,
                kind,
                key,
                deadline,
                handle,
                at: now,
            },
        );
        Ok(())
    }

    async fn status(&self, id: Id) -> Result<Option<Info>, CommandsError> {
        Ok(lock(&self.issued).get(&id).map(|entry| {
            let progress = entry.handle.progress();
            Info {
                stage: stage_of(&progress),
                issued_at: entry.at,
                outcome: outcome_of(&progress),
            }
        }))
    }

    async fn wait(&self, id: Id) -> Result<Outcome, CommandsError> {
        let handle = lock(&self.issued)
            .get(&id)
            .map(|entry| entry.handle.clone());
        let Some(mut handle) = handle else {
            return Err(CommandsError::Other("there is no such command".to_owned()));
        };
        let progress = handle.wait().await;
        let outcome = outcome_of(&progress).ok_or(CommandsError::Stopping)?;
        self.complete_admitted(id, outcome).await
    }

    async fn cancel(&self, id: Id) -> Result<bool, CommandsError> {
        let issued = lock(&self.issued);
        if let Some(entry) = issued
            .get(&id)
            .filter(|entry| !entry.handle.progress().is_final())
        {
            entry.link.commands().cancel(id);
            return Ok(true);
        }
        Ok(false)
    }

    async fn stopped(&self, id: Id) -> Result<bool, CommandsError> {
        Ok(lock(&self.issued)
            .get(&id)
            .is_none_or(|entry| entry.link.commands().answered(id)))
    }
}

// ---------------------------------------------------------------- what the scripted machine saw

/// The commands the scripted machine ran, in the order it ran them, and the failures it is to answer
/// the next commands of a kind with.
#[derive(Default)]
pub struct Seen {
    commands: Mutex<Vec<Command>>,
    refusals: Mutex<HashMap<CommandKind, VecDeque<CommandError>>>,
}

impl Seen {
    pub fn all(&self) -> Vec<Command> {
        lock(&self.commands).clone()
    }

    pub fn of_kind(&self, kind: CommandKind) -> Vec<Command> {
        self.all()
            .into_iter()
            .filter(|command| command.kind() == kind)
            .collect()
    }

    /// Answers the next command of `kind` the machine is given with `error`.
    pub fn refuse(&self, kind: CommandKind, error: CommandError) {
        lock(&self.refusals)
            .entry(kind)
            .or_default()
            .push_back(error);
    }
}

// ---------------------------------------------------------------- the events a harness says

/// The harness began the turn.
pub fn turn_began(turn: Id) -> Event {
    Event::TurnStarted(TurnStarted {
        turn_id: turn,
        native_turn_ref: Some(format!("native-{turn}")),
    })
}

/// The agent began a message.
pub fn message_began(turn: Id, native_ref: &str) -> Event {
    Event::ItemStarted(ItemStarted {
        turn_id: turn,
        native_ref: native_ref.to_owned(),
        stream: "main".to_owned(),
        parent_native_ref: None,
        kind: EmittedItemKind::AgentMessage,
        payload: orch_link_contract::foreign::ItemPayload::AgentMessage(
            orch_agent_contract::events::AgentMessagePayload {
                text: String::new(),
                text_len: 0,
                phase: Some(orch_agent_contract::events::AgentMessagePhase::Final),
            },
        ),
    })
}

/// The message grew by `data`, which came after `before` characters.
pub fn message_grew(native_ref: &str, before: i64, data: &str) -> Event {
    Event::ItemDelta(ItemDelta {
        native_ref: native_ref.to_owned(),
        field: DeltaField::Text,
        offset: before,
        len: i64::try_from(data.chars().count()).unwrap_or(i64::MAX),
        data: data.to_owned(),
    })
}

/// The message is final.
pub fn message_done(native_ref: &str, text: &str) -> Event {
    Event::ItemCompleted(ItemCompleted {
        native_ref: native_ref.to_owned(),
        status: orch_agent_contract::events::ItemStatus::Completed,
        payload: orch_link_contract::foreign::ItemPayload::AgentMessage(
            orch_agent_contract::events::AgentMessagePayload {
                text: text.to_owned(),
                text_len: i64::try_from(text.chars().count()).unwrap_or(i64::MAX),
                phase: Some(orch_agent_contract::events::AgentMessagePhase::Final),
            },
        ),
        output_blob: None,
    })
}

/// The turn ended as `outcome`.
pub fn turn_ended(turn: Id, outcome: TurnOutcome) -> Event {
    Event::TurnCompleted(TurnCompleted {
        turn_id: turn,
        status: outcome,
        error: None,
    })
}

/// The harness asks whether a command may run.
pub fn command_asked(turn: Id, request_ref: &str) -> Event {
    Event::ApprovalRequested(orch_link_contract::events::ApprovalRequested {
        turn_id: turn,
        request_ref: request_ref.to_owned(),
        title: "Run a command".to_owned(),
        request: serde_json::from_value(json!({
            "request_kind": "command",
            "detail": { "command": "rm -rf build", "cwd": "/workspace/web", "reason": null },
            "options": [
                { "id": "allow_once", "label": "Allow once", "style": "allow", "scope": "once" },
                { "id": "deny", "label": "Deny", "style": "deny", "scope": null }
            ]
        }))
        .unwrap(),
    })
}

/// What was said in a thread, in the order it was made: `user: ...` and `agent: ...`.
pub fn said(items: &[orch_api_contract::threads::Item]) -> Vec<String> {
    items
        .iter()
        .filter_map(|item| match &item.payload {
            ItemPayload::UserMessage(message) => Some(format!(
                "user: {}",
                message
                    .parts
                    .iter()
                    .filter_map(|part| match part {
                        ContentPart::Text { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            )),
            ItemPayload::AgentMessage(message) => Some(format!("agent: {}", message.text)),
            _ => None,
        })
        .collect()
}

// ---------------------------------------------------------------- the rig

/// A content-store decorator installed before the scripted engine starts.
pub type BlobLayer = Box<
    dyn FnOnce(
            Arc<dyn orch_blob_contract::store::BlobStore>,
        ) -> Arc<dyn orch_blob_contract::store::BlobStore>
        + Send,
>;

/// The application, its database, a machine behind a hub, and the thread engine between them.
pub struct Rig {
    pki: TestPki,
    pub world: World,
    pub hub: Hub,
    pub machine: Arc<ScriptedMachine>,
    pub machine_id: Id,
    pub commands: Arc<ScriptedCommands>,
    pub seen: Arc<Seen>,
    pub engine: Engine,
    pub db: Db,
    applier: Option<tokio::task::JoinHandle<()>>,
    reported: Mutex<HashMap<(Id, Id), Vec<Event>>>,
    _blob_directory: Option<tempfile::TempDir>,
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Some(applier) = self.applier.take() {
            applier.abort();
        }
        self.engine.stop();
    }
}

impl Rig {
    /// A system with one machine that is online and has the roles of an agent, an environment and a provider.
    pub async fn new() -> Self {
        Self::with_world(World::new().await).await
    }

    /// Connect an independently addressed node alongside the fixture's provider connector.
    pub async fn program_node(
        &self,
    ) -> (
        Id,
        ScriptedMachine,
        tokio::sync::mpsc::UnboundedReceiver<Notice>,
    ) {
        let mut conn = self.db.acquire().await.unwrap();
        let id = insert_machine(&mut conn, "image-node", "connected")
            .await
            .unwrap();
        sqlx::query("UPDATE machines SET roles=ARRAY['node'],online=true,last_seen_at=clock_timestamp() WHERE id=$1")
            .bind(id).execute(&mut *conn).await.unwrap();
        drop(conn);
        let (link, notices) = self.hub.add_machine(
            id,
            vec![Role::Node],
            Default::default(),
            MachineRecord {
                active: true,
                fingerprint: None,
            },
        );
        let node = ScriptedMachine::start(
            &self.hub,
            &self.commands.clock,
            &self.pki.machine(id),
            &MachineSpec {
                roles: vec![Role::Node],
                ..Default::default()
            },
        );
        node.handler.on(CommandKind::NodeProgramAdmit, |_| {
            Ok(CommandResult::NodeProgramAdmit(
                orch_link_contract::commands::Empty {},
            ))
        });
        lock(&self.commands.peers).insert(id, link);
        eventually("the capability node connects", || async {
            self.hub.session_of(id).is_some()
        })
        .await;
        (id, node, notices)
    }

    /// A rig whose API and engine share the deployed request profile.
    pub async fn for_requests() -> Self {
        Self::with_world(World::for_requests().await).await
    }

    /// Decorate the actual native supplier while retaining the same scripted machine and engine.
    pub async fn with_blob_layer(layer: BlobLayer) -> Self {
        Self::with_world_and_blobs(World::new().await, Some(layer), true).await
    }

    async fn with_world(world: World) -> Self {
        Self::with_world_and_blobs(world, None, true).await
    }

    async fn with_world_and_blobs(
        mut world: World,
        layer: Option<BlobLayer>,
        start_supervisor: bool,
    ) -> Self {
        let old = world.app.app.clone();
        let db = old.db.clone();
        let clock: Arc<dyn Clock> = Arc::clone(&old.clock);
        let mut conn = db.acquire().await.unwrap();
        let machine_id = insert_machine(&mut conn, "m1", "connected").await.unwrap();
        sqlx::query(
            "UPDATE machines SET roles = ARRAY['agent','environment','provider'], online = true, facts = $2 WHERE id = $1",
        )
        .bind(machine_id)
        .bind(json!({
            "adapters": [{"kind":"fake","adapter_version":1,"builtin":true,"default_home_owned":true}],
            "harnesses": [{"kind":"fake","path":"/test/harness","version":"1.0.0","daemon":false}],
            "policy": {"agent.harnesses":[{"kind":"fake","path":"/test/harness"}],
                "provider.arrangements":["separated","key_separated","credential_shared","handed_over"]}
        }))
        .execute(&mut *conn)
        .await
        .unwrap();
        drop(conn);

        let pki = TestPki::new(Arc::clone(&clock));
        let identity = pki.machine(machine_id);
        let hub = Hub::new(Arc::clone(&clock), pki.certificate());
        let roles = vec![Role::Agent, Role::Environment, Role::Provider];
        let (link, notices) = hub.add_machine(
            machine_id,
            roles.clone(),
            Default::default(),
            MachineRecord {
                active: true,
                fingerprint: None,
            },
        );
        let machine = Arc::new(ScriptedMachine::start(
            &hub,
            &clock,
            &identity,
            &MachineSpec {
                roles,
                ..MachineSpec::default()
            },
        ));
        let access: Arc<dyn orch_engine::access::ResourceAccess> =
            Arc::new(AuthzAccess::new(Arc::clone(&clock)));
        let commands = Arc::new(ScriptedCommands {
            native: Mutex::new(None),
            db: db.clone(),
            access: Arc::clone(&access),
            link: link.clone(),
            peers: Mutex::new(HashMap::new()),
            issued: Mutex::new(HashMap::new()),
            issue_stops: Mutex::new(HashMap::new()),
            turn_wire: Mutex::new(None),
            clock: Arc::clone(&clock),
        });
        let engine = Engine::new(EngineParts {
            db: db.clone(),
            clock: Arc::clone(&clock),
            config: engine_config(),
            commands: commands.clone(),
            access,
            live: Arc::new(Discard),
        });
        // What keeps the files of a copy until the thread's next turn, as the API's own engine has.
        engine.attach_parcels(Arc::new(orch_engine::parcels::WorkspaceParcels::new(
            &engine,
        )));
        // The content store, which the engine is given before it starts, as the API's own is: a fork's
        // or a switch's history is kept there, and the API reads from the same one.
        let (blobs, blob_directory) = match layer {
            Some(layer) => {
                let directory = tempfile::tempdir().unwrap();
                let store = layer(orch_api_core::blobs::Blobs::in_memory().store());
                (
                    orch_api_core::blobs::Blobs::new(store, directory.path()),
                    Some(directory),
                )
            }
            None => (orch_api_core::blobs::Blobs::in_memory(), None),
        };
        engine.attach_blobs(blobs.store());
        if start_supervisor {
            engine.start();
        }
        let link_for_state =
            Link::detached(db.clone(), Arc::clone(&clock), Arc::clone(&old.config))
                .expect("a link without gateways can be made");
        let state = Arc::new(AppState {
            builtin_sources: old.builtin_sources.clone(),
            metrics_listener_failed: old.metrics_listener_failed.clone(),
            host_ports: old.host_ports.clone(),
            db: db.clone(),
            config: Arc::clone(&old.config),
            clock: Arc::clone(&clock),
            link: link_for_state,
            engine: engine.clone(),
            realtime: orch_api_core::realtime::Realtime::new(&db, &clock, &old.config),
            build: BuildInfo::new("api", "0.0.0-test", "", "1"),
            blobs,
            cache: orch_api_core::cache::Cache::detached(),
        });
        let mut registry = Registry::new();
        orch_api_core::routes::mount(&mut registry);
        world.app = TestApp::over(state, world.app.clock.clone(), registry);
        let mut rig = Self {
            pki,
            world,
            hub,
            machine,
            machine_id,
            commands,
            seen: Arc::new(Seen::default()),
            engine,
            db,
            applier: None,
            reported: Mutex::new(HashMap::new()),
            _blob_directory: blob_directory,
        };
        rig.answer_commands();
        rig.spawn_applier(link, notices);
        let (hub, machine) = (rig.hub.clone(), rig.machine_id);
        eventually("the machine connects", || {
            let up = hub.session_of(machine).is_some();
            async move { up }
        })
        .await;
        rig
    }

    /// What the API does with a machine's events: applies them in a transaction that moves the stream's
    /// cursor, and tells the link they are committed (or that they are not).
    fn spawn_applier(
        &mut self,
        link: ControllerLink,
        mut notices: mpsc::UnboundedReceiver<Notice>,
    ) {
        let (pool, machine) = (self.db.clone(), self.machine_id);
        let engine = self.engine.clone();
        let clock = Arc::clone(&self.world.app.app.clock);
        let commands = Arc::clone(&self.commands);
        self.applier = Some(tokio::spawn(async move {
            let committed = orch_api_core::thread_engine::EngineApplier::new(engine.clone());
            let mut receipts = tokio::time::interval(Duration::from_millis(20));
            loop {
                let notice = tokio::select! {
                    notice = notices.recv() => match notice {Some(notice) => notice,None => break},
                    _ = receipts.tick() => {
                        commands.settle_finished().await.expect("native receipts can be committed");
                        continue;
                    }
                };
                match notice {
                    Notice::Deliver(delivery) => {
                        let applied = async {
                            let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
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
                            .await
                            .map_err(|error| error.to_string())?
                            {
                                return Ok(true);
                            }
                            if delivery.stream == Stream::Machine {
                                for event in &delivery.events {
                                    if let Ok(Event::MachineFacts(facts)) =
                                        Event::decode(&event.kind, event.body.clone())
                                    {
                                        // This double keeps the accepted report; link-rate smoothing belongs to the API backplane.
                                        sqlx::query("UPDATE machines SET facts=$2 WHERE id=$1")
                                            .bind(machine)
                                            .bind(
                                                serde_json::to_value(facts)
                                                    .map_err(|error| error.to_string())?,
                                            )
                                            .execute(&mut *tx)
                                            .await
                                            .map_err(|error| error.to_string())?;
                                    }
                                }
                            }
                            engine
                                .apply_events(&mut tx, machine, &delivery)
                                .await
                                .map_err(|e| e.to_string())?;
                            let first = delivery.events.first().map_or(1, |event| event.seq);
                            let moved = link_queries::advance_cursor(
                                &mut tx,
                                machine,
                                &delivery.stream.to_string(),
                                first - 1,
                                delivery.last_seq,
                                clock.now(),
                            )
                            .await
                            .map_err(|e| e.to_string())?;
                            if !moved {
                                return Ok::<bool, String>(false);
                            }
                            tx.commit().await.map_err(|e| e.to_string())?;
                            orch_api_core::backplane::EventApplier::committed(
                                &committed, machine, &delivery,
                            );
                            Ok(true)
                        }
                        .await;
                        match applied {
                            Ok(true) => link.committed(&delivery),
                            Ok(false) => link.abandoned(&delivery),
                            Err(error) => {
                                eprintln!("events could not be applied: {error}");
                                link.abandoned(&delivery);
                            }
                        }
                    }
                    Notice::Online { .. } => {
                        set_online(&pool, machine, true).await;
                        let _ = engine.machine_online(machine).await;
                    }
                    Notice::Offline { .. } => {
                        set_online(&pool, machine, false).await;
                        let _ = engine.machine_offline(machine).await;
                    }
                    _ => {}
                }
            }
        }));
    }

    /// The scripted machine answers the commands a harness answers, and keeps what it was asked.
    fn answer_commands(&self) {
        let handler = &self.machine.handler;
        for kind in [
            CommandKind::AgentStart,
            CommandKind::SessionOpen,
            CommandKind::SessionOpenFenced,
            CommandKind::TurnStart,
            CommandKind::TurnStartFenced,
            CommandKind::TurnSteer,
            CommandKind::TurnInterrupt,
            CommandKind::ApprovalResolve,
            CommandKind::SessionClose,
            CommandKind::SessionCloseFenced,
            CommandKind::LeaseOpen,
            CommandKind::LeaseClose,
            CommandKind::OrchToolResult,
        ] {
            let seen = Arc::clone(&self.seen);
            handler.on(kind, move |command| {
                lock(&seen.commands).push(command.clone());
                if let Some(error) = lock(&seen.refusals)
                    .get_mut(&kind)
                    .and_then(VecDeque::pop_front)
                {
                    return Err(error);
                }
                Ok(match command {
                    Command::AgentStart(_) => CommandResult::AgentStart(AgentStartResult {
                        home: None,
                        reused: false,
                        harness_version: "1.0.0".to_owned(),
                        descriptor: serde_json::from_value(descriptor()).unwrap(),
                    }),
                    Command::SessionOpen(open) => CommandResult::SessionOpen(SessionOpenResult {
                        mcp: Some(open.mcp.iter().map(|server| server.name.clone()).collect()),
                        native_session_ref: format!("native-{}", open.segment_id),
                        resumed: open.mode == SessionMode::Resume,
                        import_report: None,
                        instruction_sources: Vec::new(),
                        approval_reviewer: None,
                    }),
                    Command::SessionOpenFenced(open) => {
                        CommandResult::SessionOpenFenced(SessionOpenResult {
                            mcp: Some(
                                open.session
                                    .mcp
                                    .iter()
                                    .map(|server| server.name.clone())
                                    .collect(),
                            ),
                            native_session_ref: format!("native-{}", open.session.segment_id),
                            resumed: open.session.mode == SessionMode::Resume,
                            import_report: None,
                            instruction_sources: Vec::new(),
                            approval_reviewer: None,
                        })
                    }
                    Command::TurnStart(_) => CommandResult::TurnStart(Empty {}),
                    Command::TurnStartFenced(_) => CommandResult::TurnStartFenced(Empty {}),
                    Command::TurnSteer(_) => CommandResult::TurnSteer(Empty {}),
                    Command::TurnInterrupt(_) => CommandResult::TurnInterrupt(Empty {}),
                    Command::ApprovalResolve(_) => CommandResult::ApprovalResolve(Empty {}),
                    Command::SessionClose(_) => CommandResult::SessionClose(Empty {}),
                    Command::SessionCloseFenced(_) => CommandResult::SessionCloseFenced(Empty {}),
                    Command::LeaseOpen(_) => CommandResult::LeaseOpen(Empty {}),
                    Command::LeaseClose(_) => CommandResult::LeaseClose(
                        serde_json::from_value(json!({ "requests": 0, "usage": null }))
                            .map_err(|e| CommandError::new(ErrorCode::Internal, e.to_string()))?,
                    ),
                    Command::OrchToolResult(_) => CommandResult::OrchToolResult(Empty {}),
                    other => {
                        return Err(CommandError::new(
                            ErrorCode::Unsupported,
                            format!("no script for {}", other.kind()),
                        ));
                    }
                })
            });
        }
    }

    // ------------------------------------------------------------ the machine, as the tests drive it

    /// The `turn.start` commands the machine ran for a thread, in order.
    pub fn turn_starts(&self, thread: Id) -> Vec<TurnStart> {
        self.seen
            .all()
            .into_iter()
            .filter_map(|command| match command {
                Command::TurnStart(start) if start.thread_id == thread => Some(start),
                Command::TurnStartFenced(start) if start.thread_id == thread => Some(*start.turn),
                _ => None,
            })
            .collect()
    }

    /// Waits for the machine to have run a thread's `nth` turn start (from 0), and returns it.
    pub async fn turn_start(&self, thread: Id, nth: usize) -> TurnStart {
        let mut found = None;
        eventually(&format!("turn.start number {nth}"), || {
            found = self.turn_starts(thread).get(nth).cloned();
            let done = found.is_some();
            async move { done }
        })
        .await;
        found.expect("a turn start was seen")
    }

    /// How the agent profiles take Orch's tools (`mcp`, or `none`): as stored, and as their harness says
    /// again whenever it starts, since what it reports replaces what was stored.
    pub async fn tools_of_agents(&self, tools: Json) {
        sqlx::query(
            "UPDATE agents SET descriptor = jsonb_set(descriptor, '{capabilities,orch_tools}', $1)",
        )
        .bind(&tools)
        .execute(self.db.pool())
        .await
        .unwrap();
        let mut declares = descriptor();
        declares["capabilities"]["orch_tools"] = tools;
        let seen = Arc::clone(&self.seen);
        self.machine
            .handler
            .on(CommandKind::AgentStart, move |command| {
                lock(&seen.commands).push(command.clone());
                if let Some(error) = lock(&seen.refusals)
                    .get_mut(&CommandKind::AgentStart)
                    .and_then(VecDeque::pop_front)
                {
                    return Err(error);
                }
                Ok(CommandResult::AgentStart(AgentStartResult {
                    home: None,
                    reused: false,
                    harness_version: "1.0.0".to_owned(),
                    descriptor: serde_json::from_value(declares.clone()).unwrap(),
                }))
            });
    }

    /// The tests' agent says, whenever its harness starts, that it can take a copy of a login that is shared
    /// (an access token) beside the arrangements it declares otherwise.
    pub fn agents_that_take_a_shared_login(&self) {
        let mut declares = descriptor();
        declares["arrangements"]
            .as_array_mut()
            .unwrap()
            .push(json!({ "type": "credential_shared" }));
        declares["credentials"] = json!({
            "issues": [{ "form": "access_token", "custody": "shared", "lifetime_secs": 3600 }],
            "accepts": ["access_token"]
        });
        let seen = Arc::clone(&self.seen);
        self.machine
            .handler
            .on(CommandKind::AgentStart, move |command| {
                lock(&seen.commands).push(command.clone());
                Ok(CommandResult::AgentStart(AgentStartResult {
                    home: None,
                    reused: false,
                    harness_version: "1.0.0".to_owned(),
                    descriptor: serde_json::from_value(declares.clone()).unwrap(),
                }))
            });
    }

    /// The segment a thread is in now.
    pub async fn segment_of(&self, thread: Id) -> Id {
        sqlx::query_scalar("SELECT current_segment_id FROM threads WHERE node_id = $1")
            .bind(thread)
            .fetch_one(self.db.pool())
            .await
            .unwrap()
    }

    /// The harness says something about a thread's session.
    pub async fn say(&self, thread: Id, event: Event) {
        let segment = self.segment_of(thread).await;
        if let Some(opening) =
            orch_testkit::doubles::sessions::prepare(self.db.pool(), thread, segment)
                .await
                .unwrap()
        {
            let command = Outgoing::new(
                new_id(),
                opening.machine,
                orch_link_contract::commands::SerialKey::Thread(thread),
                &opening.body,
            )
            .unwrap();
            let result = orch_engine::commands::run(self.commands.as_ref(), command)
                .await
                .unwrap();
            let Outcome::Succeeded(result) = result else {
                panic!("the fixture session did not open: {result:?}")
            };
            orch_testkit::doubles::sessions::opened(self.db.pool(), segment, &result)
                .await
                .unwrap();
        }
        let reported = lock(&self.reported)
            .get(&(thread, segment))
            .cloned()
            .unwrap_or_default();
        let original = orch_testkit::doubles::sessions::report_opening(
            self.db.pool(),
            thread,
            segment,
            &event,
            &reported,
        )
        .await
        .expect("the report retains its own turn or item source");
        if matches!(event, Event::ItemStarted(_)) {
            lock(&self.reported)
                .entry((thread, segment))
                .or_default()
                .push(event.clone());
        }
        self.machine
            .publish_from(
                original,
                &Stream::Session {
                    thread_id: thread,
                    segment_id: segment,
                },
                &event,
            )
            .await;
    }

    /// The harness takes the turn up and answers with `reply`.
    pub async fn answer(&self, thread: Id, turn: &TurnStart, native_ref: &str, reply: &str) {
        self.say(thread, turn_began(turn.turn_id)).await;
        self.say(thread, message_began(turn.turn_id, native_ref))
            .await;
        self.say(thread, message_grew(native_ref, 0, reply)).await;
        self.say(thread, message_done(native_ref, reply)).await;
    }

    /// The state of a turn.
    pub async fn turn_state(&self, turn: Id) -> String {
        sqlx::query_scalar("SELECT state FROM turns WHERE id = $1")
            .bind(turn)
            .fetch_one(self.db.pool())
            .await
            .unwrap()
    }

    /// Waits for a turn to be in a state.
    pub async fn wait_turn(&self, turn: Id, state: &str) {
        eventually(&format!("turn in state {state}"), || async move {
            self.turn_state(turn).await == state
        })
        .await;
    }

    /// Waits until the terminal event and its deferred notice and file work have committed.
    pub async fn wait_for_terminal_facts(&self, turn: Id, state: &str) {
        eventually(&format!("the {state} turn has published its final facts"), || async {
            sqlx::query_scalar::<_, bool>(
                "SELECT state=$2 AND end_work IS NULL AND NOT files_end_due AND NOT files_work_pending
                 FROM turns WHERE id=$1",
            )
            .bind(turn)
            .bind(state)
            .fetch_one(self.db.pool())
            .await
            .unwrap()
        }).await;
    }

    /// The state of a thread: (state, blocked reason).
    pub async fn state(&self, thread: Id) -> (String, Option<String>) {
        sqlx::query_as("SELECT state, blocked_reason FROM threads WHERE node_id = $1")
            .bind(thread)
            .fetch_one(self.db.pool())
            .await
            .unwrap()
    }

    /// Waits for a thread to be in a state.
    pub async fn wait_state(&self, thread: Id, state: &str) {
        eventually(&format!("thread in state {state}"), || async move {
            self.state(thread).await.0 == state
        })
        .await;
    }

    /// A whole turn: waits for the machine to be asked for the thread's `nth` turn, answers, and ends it.
    pub async fn run_turn(&self, thread: Id, nth: usize, reply: &str) -> TurnStart {
        let start = self.turn_start(thread, nth).await;
        self.answer(thread, &start, &format!("m{nth}"), reply).await;
        self.say(thread, turn_ended(start.turn_id, TurnOutcome::Completed))
            .await;
        self.wait_turn(start.turn_id, "completed").await;
        start
    }

    // ------------------------------------------------------------ the people and the tree

    /// A person with a bearer token.
    pub async fn person(&self, username: &str) -> Who {
        person(&self.world, username).await
    }

    /// An org of `owner`'s with a project and a topic in it.
    pub async fn tree(&self, owner: &Who) -> Tree {
        let org = make_org(&self.world, owner, "Acme", "acme").await;
        let project = make_project(&self.world, owner, org.base.id, "Web").await;
        let topic = make_topic(&self.world, owner, project.base.id, "Login").await;
        Tree {
            org,
            project,
            topic,
        }
    }

    /// A provider that runs the tests' agent, the agent profile that holds its login, a model, and an
    /// environment on the machine, all `owner`'s and homed in the org, each with `owner` in its Owners row.
    pub async fn resources(&self, owner: &Who, tree: &Tree) -> Resources {
        self.resources_named(owner, tree, "Workspace").await
    }

    /// The same native fixture with a caller-selected environment name for repeated resources.
    pub async fn resources_named(&self, owner: &Who, tree: &Tree, name: &str) -> Resources {
        let root = tree.org.base.id;
        let (agent, provider, environment, template) = (new_id(), new_id(), new_id(), new_id());
        let mut conn = self.db.acquire().await.unwrap();
        sqlx::query(
            "INSERT INTO agents (id, name, owner_id, org_id, home_id, harness_kind, profile, descriptor)
             VALUES ($1, 'Fake agent', $2, $3, $3, 'fake', '{}', $4)",
        )
        .bind(agent)
        .bind(owner.id())
        .bind(root)
        .bind(descriptor())
        .execute(&mut *conn)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO providers (id, name, owner_id, org_id, home_id, kind, harness_kind, agent_id,
                                    machine_id, arrangements, status)
             VALUES ($1, 'Fake subscription', $2, $3, $3, 'subscription', 'fake', $4, $5,
                     ARRAY['separated'], 'ready')",
        )
        .bind(provider)
        .bind(owner.id())
        .bind(root)
        .bind(agent)
        .bind(self.machine_id)
        .execute(&mut *conn)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO provider_models (id, provider_id, model_name, display_name, parameters, enabled, source, created_by)
             VALUES ($1, $2, $3, 'Fake One', $4, true, 'manual', $5)",
        )
        .bind(new_id())
        .bind(provider)
        .bind(MODEL)
        .bind(json!({ "efforts": ["low", "high"], "default_effort": "low", "input_images": true }))
        .bind(owner.id())
        .execute(&mut *conn)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO env_templates (id, name, driver, spec) VALUES ($1, 'template', 'test', '{}')",
        )
        .bind(template)
        .execute(&mut *conn)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO environments (id, name, owner_id, org_id, placement, home_node_id, workspace_root,
                                       machine_id, template_id, generation, status, facts)
             VALUES ($1, $8, $2, $3, 'managed', $4, '/workspace', $5, $6, 1, 'running', $7)",
        )
        .bind(environment)
        .bind(owner.id())
        .bind(root)
        .bind(tree.topic.base.id)
        .bind(self.machine_id)
        .bind(template)
        .bind(json!({"executors":[{"kind":"orch-exec","available":true,"sandbox_modes":["read_only","workspace","open"],"tool_sets":["plain"]}]}))
        .bind(name)
        .execute(&mut *conn)
        .await
        .unwrap();
        for (kind, id) in [
            ("agent", agent),
            ("provider", provider),
            ("environment", environment),
        ] {
            insert_entry(
                &mut conn,
                &NewEntry {
                    id: new_id(),
                    page: &PageKey::new(kind, id, "live"),
                    profile: "any",
                    permission: "access.own",
                    holder_kind: "user",
                    holder_id: Some(owner.id()),
                    holder_role: None,
                    options: &json!({}),
                    expires_at: None,
                    note: "",
                    source: "creation",
                    created_by: Some(owner.id()),
                    at: self.world.now(),
                },
            )
            .await
            .unwrap();
        }
        Resources {
            agent,
            provider,
            environment,
        }
    }

    /// Names a person in the Use row of a resource, for some models or all.
    pub async fn lets_use(&self, kind: &str, id: Id, permission: &str, who: &Who, options: Json) {
        let mut conn = self.db.acquire().await.unwrap();
        insert_entry(
            &mut conn,
            &NewEntry {
                id: new_id(),
                page: &PageKey::new(kind, id, "live"),
                profile: "any",
                permission,
                holder_kind: "user",
                holder_id: Some(who.id()),
                holder_role: None,
                options: &options,
                expires_at: None,
                note: "",
                source: "page",
                created_by: None,
                at: self.world.now(),
            },
        )
        .await
        .unwrap();
    }
}

/// The nodes of a test: an org, a project in it, and a topic in that.
pub struct Tree {
    pub org: Org,
    pub project: Project,
    pub topic: Topic,
}

/// The resources a thread runs on.
#[derive(Debug, Clone, Copy)]
pub struct Resources {
    pub agent: Id,
    pub provider: Id,
    pub environment: Id,
}

async fn set_online(pool: &Db, machine: Id, online: bool) {
    sqlx::query("UPDATE machines SET online = $2 WHERE id = $1")
        .bind(machine)
        .bind(online)
        .execute(pool.pool())
        .await
        .unwrap();
}

// ---------------------------------------------------------------- a scene with people

/// The usual scene of a test: Ada owns an org with a topic and everything a thread runs on; Bea is a
/// stranger; Cai may read; Dan drives threads of the org but has no use of its provider; and Eve works
/// in the org as a developer and uses the provider.
pub struct Scene {
    pub rig: Rig,
    pub ada: Who,
    pub bea: Who,
    pub cai: Who,
    pub dan: Who,
    pub eve: Who,
    pub tree: Tree,
    pub on: Resources,
}

impl Scene {
    pub async fn new() -> Self {
        Self::with_rig(Rig::new().await).await
    }

    /// A scene whose serving connections have the deployed request profile.
    pub async fn for_requests() -> Self {
        Self::with_rig(Rig::for_requests().await).await
    }

    /// A scene whose server keeps as many connections as a deployment does, so that what a request waits for is the
    /// database's own and not the fixture's four connections.
    pub async fn for_requests_on(connections: u32) -> Self {
        Self::with_rig(
            Rig::with_world_and_blobs(World::for_requests_on(connections).await, None, true).await,
        )
        .await
    }

    /// The same with `warm` of the connections kept open and ready, as `api.db_pool_warm` says.
    pub async fn for_requests_on_warm(connections: u32, warm: u32) -> Self {
        Self::with_rig(
            Rig::with_world_and_blobs(
                World::for_requests_on_warm(connections, warm).await,
                None,
                true,
            )
            .await,
        )
        .await
    }

    /// Keep deployed request limits while the case drives work without a supervisor.
    pub async fn for_requests_without_supervisor() -> Self {
        Self::with_rig(Rig::with_world_and_blobs(World::for_requests().await, None, false).await)
            .await
    }

    /// The test drives engine work directly, with no competing supervisor.
    pub async fn without_supervisor() -> Self {
        Self::with_rig(Rig::with_world_and_blobs(World::new().await, None, false).await).await
    }

    /// Keep the native scripted supplier wrapped from its initial attachment.
    pub async fn with_blob_layer(layer: BlobLayer) -> Self {
        Self::with_rig(Rig::with_blob_layer(layer).await).await
    }

    async fn with_rig(rig: Rig) -> Self {
        let ada = rig.person("ada").await;
        let bea = rig.person("bea").await;
        let cai = rig.person("cai").await;
        let dan = rig.person("dan").await;
        let eve = rig.person("eve").await;
        let tree = rig.tree(&ada).await;
        let on = rig.resources(&ada, &tree).await;
        let org = tree.org.base.id;
        crate::places::join(&rig.world, org, org, &cai, "viewer", &ada).await;
        crate::places::join(&rig.world, org, org, &dan, "developer", &ada).await;
        crate::places::join(&rig.world, org, org, &eve, "developer", &ada).await;
        rig.lets_use("provider", on.provider, "provider.use", &eve, json!({}))
            .await;
        rig.lets_use("agent", on.agent, "agent.use", &eve, json!({}))
            .await;
        rig.lets_use(
            "environment",
            on.environment,
            "environment.manage",
            &eve,
            json!({}),
        )
        .await;
        Self {
            rig,
            ada,
            bea,
            cai,
            dan,
            eve,
            tree,
            on,
        }
    }

    /// A thread made by `by` in the topic, on what the scene has.
    pub async fn thread_by(&self, by: &Who, name: &str) -> orch_api_contract::threads::Thread {
        use orch_api_contract::binding::EnvironmentChoice;
        use orch_api_contract::nodes::{CreateThread, CreateThreadBinding, ThreadCreate};
        self.rig
            .world
            .app
            .call(ThreadCreate, &[&self.tree.topic.base.id])
            .token(&by.token)
            .body(&CreateThread {
                name: Some(name.to_owned()),
                binding: Some(CreateThreadBinding {
                    agent_id: self.on.agent,
                    provider_id: self.on.provider,
                    arrangement: None,
                    pool_id: None,
                }),
                model: Some(MODEL.to_owned()),
                environment: Some(EnvironmentChoice::Use(self.on.environment)),
                directory: Some("web".to_owned()),
                ..CreateThread::default()
            })
            .send()
            .await
            .ok()
            .into_full()
            .unwrap()
    }

    /// A thread made by Ada.
    pub async fn thread(&self) -> orch_api_contract::threads::Thread {
        self.thread_by(&self.ada, "Fix login").await
    }

    /// `by` says `words` to the thread.
    pub async fn say(
        &self,
        by: &Who,
        thread: Id,
        words: &str,
        delivery: orch_api_contract::threads::Delivery,
        client_id: &str,
    ) -> orch_api_core::testing::Reply<orch_api_contract::threads::ThreadInputCreateReply> {
        use orch_api_contract::threads::{ThreadInputCreate, ThreadInputCreateBody};
        let reply = self
            .rig
            .world
            .app
            .call(ThreadInputCreate, &[&thread])
            .token(&by.token)
            .body(&ThreadInputCreateBody {
                draft_sent: false,
                plan: false,
                content: vec![ContentPart::Text {
                    text: words.to_owned(),
                }],
                delivery,
                client_id: client_id.to_owned(),
                bypass: None,
                native_action: None,
            })
            .send()
            .await;
        orch_api_core::testing::Reply {
            status: reply.status,
            headers: reply.headers,
            body: reply.body.map(|response| {
                response
                    .into_full()
                    .expect("a browser-session input keeps its full projection")
            }),
            raw: reply.raw,
        }
    }

    /// Ada queues `words`, the machine takes the turn up, answers with `reply`, and the turn ends.
    pub async fn exchange(&self, thread: Id, nth: usize, words: &str, reply: &str) {
        let sent = self
            .say(
                &self.ada,
                thread,
                words,
                orch_api_contract::threads::Delivery::Queue,
                &format!("exchange-{nth}"),
            )
            .await;
        assert!(sent.status.is_success(), "{:?}", sent.body);
        self.rig.run_turn(thread, nth, reply).await;
        self.rig.wait_state(thread, "idle").await;
    }
}

/// This queue proof uses the connected machine's implemented attachment protocol, not a
/// managed template whose scripted driver cannot create a unit.
pub async fn queue_environment(s: &Scene) -> Id {
    use orch_api_contract::environment::{MachineEnvironmentCreate, MachineEnvironmentCreateBody};
    use orch_driver_contract::descriptor::{DriverDescriptor, EnvironmentDataStorage};
    use orch_link_contract::commands::ExecStartResult;

    let descriptor = DriverDescriptor::registered_directories(
        "test",
        EnvironmentDataStorage {
            made_by_orch: None,
            existing_directory: true,
            reason: None,
        },
    );
    sqlx::query("UPDATE machines SET owner_id=$2,home_id=n.id,org_id=n.org_id,facts=jsonb_set(facts || $3,'{policy}',COALESCE(facts->'policy','{}') || $4) FROM users u, nodes n WHERE machines.id=$1 AND u.id=$2 AND n.id=u.personal_org_id")
        .bind(s.rig.machine_id).bind(s.ada.id()).bind(json!({"environment_descriptor":descriptor}))
        .bind(json!({"environment.roots":["/workspace"],"environment.remote_write":true,"agent.max_sandbox":"workspace"}))
        .execute(s.rig.db.pool()).await.unwrap();
    sqlx::query("INSERT INTO permission_entries (id,object_kind,object_id,page,permission,holder_kind,holder_id,created_by,source)
        VALUES ($1,'machine',$2,'live','access.own','user',$3,$3,'creation') ON CONFLICT DO NOTHING")
        .bind(orch_types::new_id()).bind(s.rig.machine_id).bind(s.ada.id())
        .execute(s.rig.db.pool()).await.unwrap();
    s.rig.machine.handler.on(CommandKind::EnvAttach, |command| {
        let Command::EnvAttach(body) = command else { unreachable!() };
        Ok(CommandResult::EnvAttach(serde_json::from_value(json!({
            "os":"linux","arch":"x86_64","shell":{"name":"sh","path":"/bin/sh"},
            "user":"agent","home":"/home/agent","workspace_root":body.workspace_root.as_deref().unwrap_or("/workspace"),
            "path_style":"posix","case_sensitive":true,"executors":[{"kind":"orch-exec","version":"1.0.0","available":true,
                "reason":null,"sandbox_modes":["read_only","workspace","open"],"tool_sets":["plain"]}],
            "mcp_found":[],"index":"full","mounts":[],"private_views":false,"suspend":false,"git":false,"generation":1
        })).unwrap()))
    });
    s.rig.machine.handler.on(CommandKind::ExecStart, |command| {
        let Command::ExecStart(body) = command else {
            unreachable!()
        };
        assert_eq!(body.executor, "orch-exec");
        Ok(CommandResult::ExecStart(ExecStartResult {
            service: "exec".into(),
            version: "1.0.0".into(),
            tool_sets: vec!["plain".into()],
        }))
    });
    s.rig
        .world
        .app
        .call(MachineEnvironmentCreate, &[&s.rig.machine_id])
        .token(&s.ada.token)
        .body(&MachineEnvironmentCreateBody {
            data_sources: None,
            home_id: Some(s.tree.org.base.id),
            name: "Queue workspace".into(),
            root: "/workspace".into(),
            home_node_id: Some(s.tree.topic.base.id),
            remote_write: Some(true),
            terminal: None,
            access: None,
        })
        .send()
        .await
        .ok()
        .into_full()
        .expect("ordinary directory registration retains full native content")
        .base
        .id
}

#[path = "paid_commands.rs"]
pub mod paid_commands;
