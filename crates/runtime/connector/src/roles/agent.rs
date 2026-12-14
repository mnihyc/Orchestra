//! Adapter hosting and harness lifecycle.
//!
//! The agent role answers the commands that concern harnesses: starting and stopping a harness process
//! for a provider and an agent profile, opening, closing, exporting and reporting again the sessions in
//! it, starting, steering and interrupting turns, answering what a harness asked and what Orch's tools
//! returned, and the sign-in and the credentials of a provider whose login the harness holds. Each is
//! turned from the link's body into the call of the adapter, and what the adapter answers into the
//! link's result. What an adapter reports on its own goes to the spool in the order it was said
//! ([`crate::harnesses`]).
//!
//! Adapters are registered by kind ([`crate::harnesses::AdapterRegistry`]): the scripted one is
//! registered by the program that composes the connector, and so are the adapters of Codex and Claude
//! Code when they exist. A command for a harness kind with no adapter is answered
//! `harness_unavailable`; a command for an operation the adapter does not support, `unsupported`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use orch_agent_contract::credentials::{GivenCredential, UpstreamTarget};
use orch_agent_contract::discovery::NativeSession;
use orch_agent_contract::history::{
    ExportKind, NativeInputPrefix, NativePrefixOpened, NativePrefixSource, SessionArchive,
};
use orch_agent_contract::login::{LoginRequest, LoginValues};
use orch_agent_contract::session::{
    ApprovalDecision, ExecAccess, ImageInput, LocalFile, ProviderAccess, SessionSettings,
    SessionSpec, ThreadId, ToolError, TurnStart as AdapterTurn, TurnSteer as AdapterSteer,
};
use orch_link_contract::commands::{
    AgentCredentialReturn, AgentCredentialSet, AgentDiscoverSessionsResult, AgentReadSessionResult,
    BlobRef, Command, CommandError, CommandKind, CommandResult, Empty, ErrorCode,
    ProviderDiscoverModels, ProviderRefresh, RecordRef, Sealed, SealedCredential,
    Secret as LinkSecret, SecretOrText, SessionExportResult, SessionOpen, SessionOpenProvider,
    SessionOpenResult, SessionResyncResult, TicketSlot, TurnImage,
};
use orch_link_contract::session::Role;
use orch_plugin_contract::Secret;
use orch_types::{Field, FieldType, Id, Json};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::credentials::{Direction, exchange_info};
use crate::facts::FactsDraft;
use crate::harnesses::{Hosting, Process, command_error};
use crate::loopback::Tickets;
use crate::roles::{Call, RoleHandler};

pub use crate::harnesses::{AdapterRegistration, AdapterRegistry, HomeRule};

/// The kinds of command the agent role takes.
const TAKES: &[CommandKind] = &[
    CommandKind::UnitAfterUp,
    CommandKind::AgentStart,
    CommandKind::AgentStop,
    CommandKind::AgentDiscoverSessions,
    CommandKind::AgentReadSession,
    CommandKind::SessionOpen,
    CommandKind::SessionOpenFenced,
    CommandKind::SessionPrefixInspect,
    CommandKind::SessionPrefixOpen,
    CommandKind::SessionContinuationResume,
    CommandKind::SessionContinuationClose,
    CommandKind::SessionClose,
    CommandKind::AgentHistoryManage,
    CommandKind::AgentHistoryHomeCleanup,
    CommandKind::SessionCloseFenced,
    CommandKind::SessionMcpReload,
    CommandKind::SessionBackground,
    CommandKind::SessionNativeActions,
    CommandKind::SessionBackgroundEnd,
    CommandKind::SessionContext,
    CommandKind::SessionExport,
    CommandKind::SessionResync,
    CommandKind::TurnStart,
    CommandKind::TurnStartFenced,
    CommandKind::TurnSteer,
    CommandKind::TurnInterrupt,
    CommandKind::ApprovalResolve,
    CommandKind::OrchToolResult,
    CommandKind::ProviderLoginStart,
    CommandKind::ProviderLoginInput,
    CommandKind::ProviderLoginCancel,
    CommandKind::ProviderLogout,
    CommandKind::ProviderRefresh,
    CommandKind::ProviderResetConsume,
    CommandKind::ProviderDiscoverModels,
    CommandKind::AgentCredentialReturn,
    CommandKind::AgentCredentialSet,
];

/// The agent role.
pub struct AgentRole {
    after_up: crate::after_up::Runner,
    hosting: Arc<Hosting>,
    background: crate::background::Reads,
}

enum OpenIntent {
    Ordinary,
    Guarded(Option<NativePrefixSource>),
    Prefix(NativeInputPrefix),
    Resume {
        source: NativePrefixSource,
        replace_segment: Option<Id>,
        retained: Option<NativePrefixSource>,
    },
}

/// A cancelled opening owns only its own local key and physical slot.
struct OpeningBinding {
    process: Arc<Process>,
    loopback: Arc<crate::loopback::Loopback>,
    binding: Arc<crate::loopback::SessionBinding>,
    opening_id: orch_types::Id,
    kept: bool,
}
impl OpeningBinding {
    fn keep(mut self) {
        self.kept = true;
    }
}
impl Drop for OpeningBinding {
    fn drop(&mut self) {
        if !self.kept {
            self.process
                .session_closed_if(self.binding.thread_id, self.opening_id);
            self.loopback.unbind(&self.binding.session_key);
        }
    }
}

struct Opened {
    session: orch_agent_contract::session::SessionOpened,
    prefix: Option<NativeInputPrefix>,
}

impl Opened {
    fn ordinary(self) -> SessionOpenResult {
        SessionOpenResult {
            mcp: self.session.mcp,
            native_session_ref: self.session.native_session_ref,
            resumed: self.session.resumed,
            import_report: self.session.import_report,
            instruction_sources: self.session.instruction_sources,
            approval_reviewer: self.session.approval_reviewer,
        }
    }
}

impl std::fmt::Debug for AgentRole {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentRole").finish_non_exhaustive()
    }
}

/// Turns a body of the link into the type of the adapter's contract that has the same shape.
fn recast<A: Serialize, B: DeserializeOwned>(value: &A) -> Result<B, CommandError> {
    serde_json::to_value(value)
        .and_then(serde_json::from_value)
        .map_err(|e| {
            CommandError::new(
                ErrorCode::Internal,
                format!("a command's body does not fit what the adapter takes: {e}"),
            )
        })
}

fn native_selection(
    segment: Option<Id>,
    selection: Option<&orch_agent_contract::native::NativeInvocation>,
) -> Result<Option<orch_agent_contract::native::NativeInvocation>, CommandError> {
    let Some(selection) = selection else {
        return Ok(None);
    };
    let raw = segment.and_then(|segment| {
        selection
            .revision
            .strip_prefix(&format!("{segment}:"))
            .map(str::to_owned)
    });
    let Some(revision) = raw.filter(|revision| !revision.is_empty()) else {
        let mut error = CommandError::new(
            ErrorCode::Unsupported,
            "The session's command list changed; refresh the selection",
        );
        error.code = "native_action.stale".to_owned();
        return Err(error);
    };
    let mut selected = selection.clone();
    selected.revision = revision;
    Ok(Some(selected))
}

fn provider_of(provider: &SessionOpenProvider) -> Id {
    match provider {
        SessionOpenProvider::Native { provider_id }
        | SessionOpenProvider::Forwarded { provider_id, .. }
        | SessionOpenProvider::Shared { provider_id, .. }
        | SessionOpenProvider::Handover { provider_id, .. } => *provider_id,
    }
}

fn signed(slot: &TicketSlot) -> Option<String> {
    match slot {
        TicketSlot::Routed(routed) => Some(routed.ticket.clone()),
        TicketSlot::Signed(ticket) => Some(ticket.clone()),
        TicketSlot::Asked(_) => None,
    }
}

fn retain_route(
    tickets: &mut Tickets,
    key: String,
    slot: &TicketSlot,
    link: &orch_link::machine::MachineLink,
) {
    if let TicketSlot::Routed(routed) = slot {
        tickets.routes.insert(key.clone(), routed.route.clone());
        tickets
            .route_leases
            .insert(key, link.retain_tunnel_plans(vec![routed.route.clone()]));
    }
}

impl AgentRole {
    fn captured_session(
        call: &Call,
        thread: Id,
        segment: Option<Id>,
    ) -> Result<orch_link_contract::commands::SessionTarget, CommandError> {
        let Some(orch_link_contract::commands::NativeTarget::Session(target)) =
            &call.context.native_target
        else {
            return Err(CommandError::new(
                ErrorCode::Conflict,
                "the command has no captured native session target",
            ));
        };
        if !target.coherent()
            || target.thread_id != thread
            || segment.is_some_and(|segment| target.segment_id != Some(segment))
        {
            return Err(CommandError::new(
                ErrorCode::Conflict,
                "the captured native session target names another logical address",
            ));
        }
        Ok(target.clone())
    }

    async fn observe_target(
        call: &Call,
        target: &orch_link_contract::commands::SessionTarget,
        action: orch_link_contract::native_target::SessionAction,
    ) -> Result<bool, CommandError> {
        let fences = call
            .context
            .native_fences
            .clone()
            .ok_or_else(|| internal("the native ordering store is unavailable"))?;
        let target = target.clone();
        tokio::task::spawn_blocking(move || fences.observe_session(&target, action))
            .await
            .map_err(|_| internal("the native ordering check failed"))?
            .map_err(|_| internal("the native ordering marker cannot be read or saved"))
    }

    async fn apply_tool_snapshot(&self, call: &Call, thread: Id) -> Result<(), CommandError> {
        let fences = call
            .context
            .native_fences
            .clone()
            .ok_or_else(|| internal("the native ordering store is unavailable"))?;
        let snapshot = tokio::task::spawn_blocking(move || {
            let saved = fences.tools(thread)?;
            let current = fences.current_tools(thread)?;
            Ok::<_, std::io::Error>((saved, current))
        })
        .await;
        match snapshot {
            Ok(Ok((saved, current))) => {
                if let Some(update) = saved {
                    self.hosting
                        .services()
                        .loopback
                        .restrict_tool_update(&update);
                }
                if let Some((update, round)) = current {
                    self.hosting
                        .services()
                        .loopback
                        .revalidate_tool_update(&update, round);
                }
            }
            _ => {
                self.hosting.services().loopback.tool_control(false);
                return Err(internal("the committed tool withdrawal cannot be read"));
            }
        }
        Ok(())
    }

    async fn close_captured(
        &self,
        call: &Call,
        thread: Id,
        segment: Option<Id>,
    ) -> Result<(), CommandError> {
        let target = Self::captured_session(call, thread, segment)?;
        if target.opening_id.is_none() {
            return Ok(());
        }
        let _ = Self::observe_target(
            call,
            &target,
            orch_link_contract::native_target::SessionAction::Close,
        )
        .await?;
        self.hosting.retire_older_session_keys(&target);
        let Some(process) = self.hosting.process_for_target(&target) else {
            return Ok(());
        };
        if process
            .call_session(&target, |adapter| adapter.close_session(thread))
            .await?
            .is_some()
            && let Some(opening) = target.opening_id
        {
            process.session_closed_if(thread, opening);
        }
        Ok(())
    }

    /// The role over the hosting of this connector's harness processes.
    #[must_use]
    pub fn new(hosting: Arc<Hosting>) -> Self {
        Self {
            after_up: crate::after_up::Runner::new(hosting.services()),
            hosting,
            background: crate::background::Reads::default(),
        }
    }

    /// The hosting of the processes.
    #[must_use]
    pub fn hosting(&self) -> &Arc<Hosting> {
        &self.hosting
    }

    fn process_of_thread(&self, thread: ThreadId) -> Result<Arc<Process>, CommandError> {
        self.hosting.process_of(thread)
    }

    /// Puts up, as the content of the command, a file the adapter made for it, and removes the file
    /// whichever way that ends: it is done, it failed, the system asked for the command not to be carried
    /// out, or this call was dropped (the dispatcher drops a command that has taken longer than it is
    /// allowed). When the system asks, the upload ends at its next piece and the answer says so; the part
    /// that arrived stays with the system, which continues an upload of the same bytes from there.
    async fn upload_made(
        &self,
        call: &Call,
        path: PathBuf,
        kind: CommandKind,
    ) -> Result<BlobRef, CommandError> {
        let file = Removed(path);
        let stop = &call.context.cancel;
        let put = self
            .hosting
            .services()
            .content
            .put(call.context.id, &file.0);
        let uploaded = crate::content::stoppable(stop, u64::from(kind.deadline_secs()), put).await;
        drop(file);
        uploaded.map_err(|error| {
            if stop.is_cancelled() {
                cancelled("the upload of the file")
            } else {
                error
            }
        })
    }

    /// Fetches content named by a command into the command's own directory, ending at the next piece
    /// when the system asks for the command not to be carried out.
    async fn fetch(
        &self,
        call: &Call,
        blob: orch_types::Hash,
        size: i64,
        name: &str,
    ) -> Result<PathBuf, CommandError> {
        let stop = &call.context.cancel;
        let fetch = self
            .hosting
            .services()
            .content
            .fetch(call.context.id, blob, size, name);
        // The allowance of the ordinary opening of a session: what the dispatcher gives the command.
        let allowance = u64::from(CommandKind::SessionOpen.deadline_secs());
        crate::content::stoppable(stop, allowance, fetch)
            .await
            .map_err(|error| {
                if stop.is_cancelled() {
                    cancelled("the fetch of the content")
                } else {
                    error
                }
            })
    }

    /// The processes that can hold the login of a provider: those of its processes whose adapter has a
    /// sign-in of its own, in a fixed order. Which of them is signed in only the adapter knows, so what needs
    /// the login asks them in turn and passes over one that says it has none.
    fn processes_with_login(&self, provider_id: Id) -> Result<Vec<Arc<Process>>, CommandError> {
        let processes = self.hosting.processes_with_login(provider_id);
        if processes.is_empty() {
            return Err(CommandError::new(
                ErrorCode::NotFound,
                "no harness process of this provider holds a sign-in",
            ));
        }
        Ok(processes)
    }

    async fn open(
        &self,
        call: &Call,
        body: SessionOpen,
        mut intent: OpenIntent,
    ) -> Result<Opened, CommandError> {
        self.hosting
            .services()
            .publisher
            .raw_after(
                orch_link_contract::streams::Stream::Session {
                    thread_id: body.thread_id,
                    segment_id: body.segment_id,
                },
                body.raw_after,
            )
            .await
            .map_err(|error| CommandError::new(ErrorCode::Internal, error.to_string()))?;
        let target = Self::captured_session(call, body.thread_id, Some(body.segment_id))?;
        let fences = call
            .context
            .native_fences
            .clone()
            .ok_or_else(|| internal("the native ordering store is unavailable"))?;
        self.hosting
            .services()
            .loopback
            .native_fences(Arc::clone(&fences));
        if !body.transport_only && target.opening_id != Some(call.context.id) {
            return Err(CommandError::new(
                ErrorCode::Conflict,
                "the physical opening does not own this command",
            ));
        }
        let action = if body.transport_only {
            orch_link_contract::native_target::SessionAction::Model
        } else {
            orch_link_contract::native_target::SessionAction::Open
        };
        if !Self::observe_target(call, &target, action).await? {
            return Err(CommandError::new(
                ErrorCode::Conflict,
                "the accepted physical opening was superseded or closed",
            ));
        }
        if !body.transport_only {
            self.hosting.retire_older_session_keys(&target);
        }
        let provider_id = provider_of(&body.provider);
        let process = self.hosting.process(provider_id, body.agent_id)?;
        let program_io: Option<Arc<dyn orch_agent_contract::program_work::ProgramIo>> =
            match &body.program_work {
                Some(work) => {
                    if work.helper != body.thread_id
                        || body.transport_only
                        || body.mode != orch_link_contract::commands::SessionMode::New
                        || body.archive.is_some()
                        || body.history.is_some()
                        || !matches!(body.provider, SessionOpenProvider::Native { .. })
                    {
                        return Err(internal(
                            "The isolated work does not match this new native helper session.",
                        ));
                    }
                    let ticket = signed(&work.ticket)
                        .ok_or_else(|| internal("The isolated program channel was not signed."))?;
                    let content = &self.hosting.services().content;
                    let mut files = Vec::with_capacity(work.input_files.len());
                    for blob in &work.input_files {
                        let size = content.size_of(call.context.id, *blob).await?;
                        let path = content
                            .fetch(call.context.id, *blob, size, &blob.to_string())
                            .await?;
                        files.push((*blob, path));
                    }
                    Some(crate::program_work::Work::new(
                        orch_link::program_work::Client::new(
                            self.hosting.services().link.clone(),
                            ticket,
                        ),
                        work.work,
                        files,
                    ))
                }
                None => None,
            };
        if body.transport_only {
            if process.session_target(body.thread_id).as_ref() != Some(&target) {
                return Err(CommandError::new(
                    ErrorCode::SessionNotFound,
                    "the captured physical session is no longer current",
                ));
            }
            process.check_segment(body.thread_id, Some(body.segment_id))?;
            if body.native_session_ref.as_deref()
                != process.native_session_ref(body.thread_id).as_deref()
            {
                return Err(internal(
                    "The model transport names another native session.",
                ));
            }
            let key = process
                .session_key(body.thread_id)
                .ok_or_else(|| internal("The retained native session is not open."))?;
            self.hosting
                .services()
                .loopback
                .replace_llm_admitted(
                    &key,
                    match &body.provider {
                        SessionOpenProvider::Forwarded { ticket, .. } => signed(ticket),
                        _ => None,
                    },
                    call.context.native_members.as_deref().ok_or_else(|| {
                        CommandError::new(
                            ErrorCode::Conflict,
                            "the transport has no accepted native member facts",
                        )
                    })?,
                )
                .ok_or_else(|| {
                    CommandError::new(
                        ErrorCode::Conflict,
                        "the accepted model transport was superseded or closed",
                    )
                })?;
            self.apply_tool_snapshot(call, body.thread_id).await?;
            return Ok(Opened {
                session: orch_agent_contract::session::SessionOpened {
                    mcp: None,
                    native_session_ref: body
                        .native_session_ref
                        .clone()
                        .ok_or_else(|| internal("The retained session has no native identity."))?,
                    resumed: true,
                    import_report: None,
                    instruction_sources: Vec::new(),
                    approval_reviewer: None,
                },
                prefix: None,
            });
        }
        if process.background_running(body.thread_id) {
            return Err(CommandError::new(
                ErrorCode::Busy,
                "Session updates apply when the running tasks finish.",
            ));
        }
        match &mut intent {
            OpenIntent::Prefix(prefix) => process.check_idle_source(&prefix.source, None)?,
            OpenIntent::Resume {
                source,
                replace_segment,
                retained,
            } => {
                *replace_segment =
                    process.idle_resume_replacement(source, *replace_segment, retained.as_ref())?;
            }
            OpenIntent::Ordinary => {}
            OpenIntent::Guarded(Some(source)) => process.check_idle_source(source, None)?,
            OpenIntent::Guarded(None) if process.session_key(body.thread_id).is_some() => {
                return Err(internal(
                    "The replacement session requires an empty native lane.",
                ));
            }
            OpenIntent::Guarded(None) => {}
        }
        if matches!(&intent, OpenIntent::Ordinary) {
            process.check_refresh(
                body.thread_id,
                body.segment_id,
                body.native_session_ref.as_deref(),
            )?;
        }
        let content = &self.hosting.services().content;
        let command = call.context.id;
        let fenced =
            !matches!(&intent, OpenIntent::Ordinary) || process.continuation_fenced(body.thread_id);
        let mut opening_binding = None;
        let outcome = async {
            let archive = match &body.archive {
                Some(archive) => {
                    let path = self
                        .fetch(call, archive.blob, archive.size, "archive")
                        .await?;
                    Some(SessionArchive {
                        format: archive.format.clone(),
                        path: path.display().to_string(),
                        size: archive.size,
                    })
                }
                None => None,
            };
            let history = match &body.history {
                Some(history) => {
                    let path = self
                        .fetch(call, history.blob, history.size, "history.jsonl")
                        .await?;
                    Some(LocalFile {
                        path: path.display().to_string(),
                        size: history.size,
                    })
                }
                None => None,
            };
            // The thread's skills, laid out in its own directory whether it is given any or not, so that a
            // program started now finds the directory its later skills are put into.
            let cache = crate::skills::SkillCache::new(&self.hosting.services().data_dir);
            let mut given = Vec::with_capacity(body.skills.len());
            for skill in &body.skills {
                let version = cache.version_dir(&skill.blob);
                let version = if version.join("SKILL.md").is_file() {
                    version
                } else {
                    let archive = self
                        .fetch(call, skill.blob, skill.size, "skill.tar.gz")
                        .await?;
                    cache.unpack(&skill.blob, &archive).map_err(|error| {
                        internal(format!(
                            "the skill {} could not be laid out: {error}",
                            skill.name
                        ))
                    })?
                };
                given.push((skill.name.clone(), version));
            }
            let skills = Some(cache.lay_out(body.thread_id, &given).map_err(|error| {
                internal(format!(
                    "the thread's skills could not be laid out: {error}"
                ))
            })?);
            let settings: SessionSettings = recast(&body)?;
            let provider = match &body.provider {
                SessionOpenProvider::Native { provider_id } => ProviderAccess::Native {
                    provider_id: *provider_id,
                },
                SessionOpenProvider::Forwarded {
                    provider_id,
                    protocol,
                    ..
                } => ProviderAccess::Forwarded {
                    provider_id: *provider_id,
                    protocol: protocol.clone(),
                },
                SessionOpenProvider::Shared { provider_id, form } => ProviderAccess::Shared {
                    provider_id: *provider_id,
                    form: form.clone(),
                },
                SessionOpenProvider::Handover { provider_id, form } => ProviderAccess::Handover {
                    provider_id: *provider_id,
                    form: form.clone(),
                },
            };
            let mut tickets = Tickets {
                routes: Default::default(),
                route_leases: Default::default(),
                llm: match &body.provider {
                    SessionOpenProvider::Forwarded { ticket, .. } => signed(ticket),
                    _ => None,
                },
                exec: body.exec.ticket.as_ref().and_then(signed),
                mcp: body
                    .mcp
                    .iter()
                    .filter_map(|server| signed(&server.ticket).map(|t| (server.name.clone(), t)))
                    .collect(),
            };
            if let SessionOpenProvider::Forwarded { ticket, .. } = &body.provider {
                retain_route(
                    &mut tickets,
                    "llm".into(),
                    ticket,
                    &self.hosting.services().link,
                );
            }
            if let Some(ticket) = &body.exec.ticket {
                retain_route(
                    &mut tickets,
                    "exec".into(),
                    ticket,
                    &self.hosting.services().link,
                );
            }
            for server in &body.mcp {
                retain_route(
                    &mut tickets,
                    format!("mcp/{}", server.name),
                    &server.ticket,
                    &self.hosting.services().link,
                );
            }
            if let Some(work) = &body.program_work {
                retain_route(
                    &mut tickets,
                    "program".into(),
                    &work.ticket,
                    &self.hosting.services().link,
                );
            }
            if !Self::observe_target(call, &target, action).await? {
                return Err(CommandError::new(
                    ErrorCode::Conflict,
                    "the accepted physical opening ended during preparation",
                ));
            }
            if process.session_key(body.thread_id).is_some() {
                process.session_closed(body.thread_id);
            }
            let binding = self
                .hosting
                .bind(&process, &target, tickets)?;
            opening_binding = Some(OpeningBinding {
                process: Arc::clone(&process),
                loopback: Arc::clone(&self.hosting.services().loopback),
                binding: Arc::clone(&binding),
                opening_id: command,
                kept: false,
            });
            self.apply_tool_snapshot(call,body.thread_id).await?;
            let spec = SessionSpec {
                opening_id: command,
                opening_command: Some(call.context.id),
                settings,
                session_key: binding.session_key.clone(),
                archive,
                history,
                provider,
                exec: ExecAccess {
                    executor: body.exec.executor.clone(),
                    tool_set: body.exec.tool_set.clone(),
                    environment_id: body.exec.environment_id,
                    generation: body.exec.generation,
                },
                mcp: body.mcp.iter().map(|server| server.name.clone()).collect(),
                skills,
            };
            let mut reach = crate::loopback::Reach::of(&body);
            if body.exec.executor.is_some() {
                let wanted = spec.clone();
                reach.program_directory = process
                    .call(move |adapter| {
                        Box::pin(async move { Ok(adapter.program_directory(&wanted)) })
                    })
                    .await?;
            }
            self.hosting
                .services()
                .loopback
                .set_reach(&binding.session_key, reach);
            let recorded_directory = spec.settings.directory.clone();
            let recorded_cwd = spec.settings.cwd.clone();
            let recorded_capture = spec.settings.output_capture_bytes;
            let generation = process.generation();
            if !fences.wait_tool_control(&call.context.cancel).await {
                return Err(cancelled("the physical session opening"));
            }
            self.apply_tool_snapshot(call,body.thread_id).await?;
            let opening = process
                .call_opening(&call.context, generation, move |adapter| {
                    Box::pin(async move {
                        match intent {
                            OpenIntent::Ordinary | OpenIntent::Guarded(_) => {
                                let opened = match program_io {
                                    Some(io) => adapter.open_program_session(spec, io).await,
                                    None => adapter.open_session(spec).await,
                                };
                                opened.map(|session| Opened {
                                    session,
                                    prefix: None,
                                })
                            }
                            OpenIntent::Prefix(prefix) => adapter
                                .open_input_prefix(spec, prefix)
                                .await
                                .map(|opened| Opened {
                                    session: opened.session,
                                    prefix: Some(opened.prefix),
                                }),
                            OpenIntent::Resume {
                                source,
                                replace_segment,
                                ..
                            } => adapter
                                .resume_continuation(spec, source, replace_segment)
                                .await
                                .map(|session| Opened {
                                    session,
                                    prefix: None,
                                }),
                        }
                    })
                });
            tokio::pin!(opening);
            let opened=tokio::select! {
                biased;
                ()=call.context.cancel.cancelled()=>Err(CommandError::new(ErrorCode::Conflict,"the physical session opening was cancelled")),
                result=&mut opening=>result,
            };
            match opened {
                Ok(opened) => {
                    process.session_opened(
                        &binding.session_key,
                        crate::ledger::HostedSession {
                            thread_id: binding.thread_id,
                            segment_id: binding.segment_id,
                            opening_id: command,
                            native_session_ref: opened.session.native_session_ref.clone(),
                            directory: recorded_directory,
                            cwd: recorded_cwd,
                            output_capture_bytes: recorded_capture,
                            running_turn: None,
                            native_turn_ref: None,
                        },
                        target.opening_epoch.ok_or_else(|| internal("the physical opening has no accepted order"))?,
                        generation,
                        body.exec.executor.is_none().then_some(body.exec.environment_id),
                    )?;
                    if fenced {
                        process.fence_continuation(body.thread_id);
                    }
                    self.hosting
                        .report_sandbox(
                            (body.thread_id, body.segment_id),
                            None,
                            call.context.id,
                            body.sandbox_mode,
                            target.opening_id, &call.clamps,
                        )
                        .await?;
                    Ok(opened)
                }
                Err(error) => {
                    self.hosting
                        .services()
                        .loopback
                        .unbind(&binding.session_key);
                    Err(error)
                }
            }
        }
        .await;
        content.finish(command).await;
        if call.context.cancel.is_cancelled() {
            return Err(CommandError::new(
                ErrorCode::Conflict,
                "the physical session opening was cancelled",
            ));
        }
        if outcome.is_ok()
            && let Some(binding) = opening_binding.take()
        {
            binding.keep();
        }
        outcome
    }

    async fn start(
        &self,
        call: &Call,
        body: orch_link_contract::commands::TurnStart,
        expected: Option<Id>,
    ) -> Result<Empty, CommandError> {
        let target = Self::captured_session(call, body.thread_id, expected)?;
        let process = self.process_of_thread(body.thread_id)?;
        process.check_segment(body.thread_id, expected)?;
        let selection = native_selection(
            self.hosting.segment_of(body.thread_id),
            body.native_action.as_ref(),
        )?;
        self.hosting
            .services()
            .loopback
            .note_turn(body.thread_id, body.sandbox_mode);
        let images = self.images(call, &body.images).await?;
        if !images.is_empty() {
            process.keep_for_turn(target.opening_id, body.turn_id, call.context.id);
        }
        let turn = AdapterTurn {
            native_model: body.native_model,
            native_wake: body.native_wake,
            thread_id: body.thread_id,
            turn_id: body.turn_id,
            text: body.text,
            images,
            model: body.model,
            effort: body.effort,
            params: Json::Object(body.params),
            approval_mode: recast(&body.approval_mode)?,
            sandbox_mode: recast(&body.sandbox_mode)?,
            plan: body.plan,
        };
        process.reserve_turn(body.thread_id, Some(body.turn_id));
        if let Err(error) = process
            .call_target(&call.context, move |adapter| {
                Box::pin(async move {
                    match selection {
                        Some(selection) => adapter.start_native_turn(turn, selection).await,
                        None => adapter.start_turn(turn).await,
                    }
                })
            })
            .await
        {
            process.reserve_turn(body.thread_id, None);
            return Err(error);
        }
        if let Some(segment) = self.hosting.segment_of(body.thread_id) {
            self.hosting
                .report_sandbox(
                    (body.thread_id, segment),
                    Some(body.turn_id),
                    call.context.id,
                    body.sandbox_mode,
                    target.opening_id,
                    &call.clamps,
                )
                .await?;
        }
        Ok(Empty {})
    }

    async fn images(
        &self,
        call: &Call,
        images: &[TurnImage],
    ) -> Result<Vec<ImageInput>, CommandError> {
        let content = &self.hosting.services().content;
        let mut fetched = Vec::with_capacity(images.len());
        for image in images {
            let size = content.size_of(call.context.id, image.blob).await?;
            let path = content
                .fetch(call.context.id, image.blob, size, &image.name)
                .await?;
            fetched.push(ImageInput {
                blob: image.blob,
                media_type: image.media_type.clone(),
                name: image.name.clone(),
                workspace_path: image.workspace_path.clone(),
                path: Some(path.display().to_string()),
            });
        }
        Ok(fetched)
    }

    /// The values of a sign-in as the adapter takes them: a text as it is, a boolean from `true` or
    /// `false`, and a map from a JSON object of texts, each by the type of the field it was given for. A
    /// command carries every value as text; a value with no field is left a text, and the adapter says
    /// whether it fits.
    fn unseal_values(
        &self,
        command: Id,
        values: &BTreeMap<String, SecretOrText>,
        fields: &[Field],
    ) -> Result<LoginValues, CommandError> {
        let keys = &self.hosting.services().keys;
        let mut opened = BTreeMap::new();
        for (name, value) in values {
            let text = match value {
                SecretOrText::Text(text) => text.clone(),
                SecretOrText::Secret(LinkSecret::Sealed(sealed)) => keys.open(command, sealed)?,
                SecretOrText::Secret(LinkSecret::Ref(_)) => {
                    return Err(CommandError::new(
                        ErrorCode::Internal,
                        format!("{name} is a reference to a secret that was not replaced"),
                    ));
                }
            };
            let kind = fields
                .iter()
                .find(|field| &field.name == name)
                .map(|field| field.kind);
            opened.insert(name.clone(), typed(name, kind, text)?);
        }
        Ok(LoginValues(opened))
    }
}

/// A value of a sign-in in the type of its field. What does not read as the type is refused, naming the
/// field, and never showing the value: it may be a secret.
fn typed(name: &str, kind: Option<FieldType>, text: String) -> Result<Json, CommandError> {
    let unfit = |what: &str| {
        CommandError::new(
            ErrorCode::Internal,
            format!("{name} is not {what}, as the field says it is"),
        )
    };
    match kind {
        Some(FieldType::Json) => serde_json::from_str(&text).map_err(|_| unfit("valid JSON")),
        Some(FieldType::Boolean) => match text.as_str() {
            "true" => Ok(Json::Bool(true)),
            "false" => Ok(Json::Bool(false)),
            _ => Err(unfit("true or false")),
        },
        Some(FieldType::Map | FieldType::SecretMap) => match serde_json::from_str::<Json>(&text) {
            Ok(object @ Json::Object(_)) => Ok(object),
            _ => Err(unfit("names with values, written as a JSON object")),
        },
        _ => Ok(Json::String(text)),
    }
}

#[async_trait]
impl RoleHandler for AgentRole {
    fn tool_session_restrict(&self, update: &orch_link_contract::tool_sessions::ToolSessionUpdate) {
        self.hosting
            .services()
            .loopback
            .restrict_tool_update(update);
    }
    fn tool_session_refresh(&self) {
        self.hosting.services().loopback.refresh_tool_control();
    }
    fn tool_session_update(&self, update: &orch_link_contract::tool_sessions::ToolSessionUpdate) {
        self.hosting.services().loopback.apply_tool_update(update);
    }
    fn tool_session_control(&self, available: bool) {
        self.hosting.services().loopback.tool_control(available);
    }
    fn role(&self) -> Role {
        Role::Agent
    }

    fn takes(&self) -> &'static [CommandKind] {
        TAKES
    }

    /// The models and the state of a provider are asked of the machine that holds its sign-in or of the one
    /// that holds its key: this role answers for a provider whose sign-in one of its harness processes holds.
    fn claims(&self, command: &Command) -> bool {
        match command {
            Command::UnitAfterUp(body) => {
                body.environment_id.is_none()
                    && body.provider_id.is_some()
                    && body.agent_id.is_some()
            }
            Command::ProviderRefresh(ProviderRefresh { provider_id, .. })
            | Command::ProviderDiscoverModels(ProviderDiscoverModels { provider_id, .. }) => {
                self.processes_with_login(*provider_id).is_ok()
            }
            Command::ProviderResetConsume(body) => {
                self.processes_with_login(body.provider_id).is_ok()
            }
            _ => true,
        }
    }

    #[allow(
        clippy::too_many_lines,
        reason = "one arm for each command of the role is the clearest form of the table"
    )]
    async fn handle(&self, call: Call, command: Command) -> Result<CommandResult, CommandError> {
        let action =
            orch_link_contract::native_target::session_action(command.kind().as_str(), &Json::Null);
        if matches!(
            action,
            Some(
                orch_link_contract::native_target::SessionAction::Use
                    | orch_link_contract::native_target::SessionAction::Mcp
            )
        ) {
            let written = command
                .body()
                .map_err(|_| internal("the native command address cannot be read"))?;
            let (thread, segment) = orch_link_contract::native_target::session_address(
                command.kind().as_str(),
                &written,
            )
            .ok_or_else(|| internal("the native command has no session address"))?;
            let target = Self::captured_session(&call, thread, segment)?;
            if !Self::observe_target(
                &call,
                &target,
                action.ok_or_else(|| internal("the native session action is missing"))?,
            )
            .await?
            {
                return Err(CommandError::new(
                    ErrorCode::SessionNotFound,
                    "the captured physical session is no longer current",
                ));
            }
            if self.hosting.process_for_target(&target).is_none() {
                return Err(CommandError::new(
                    ErrorCode::SessionNotFound,
                    "the captured physical session is no longer open",
                ));
            }
        }
        Ok(match command {
            Command::UnitAfterUp(body) => {
                let process = self.hosting.process(
                    body.provider_id
                        .ok_or_else(|| internal("a provider is required"))?,
                    body.agent_id
                        .ok_or_else(|| internal("an agent profile is required"))?,
                )?;
                let (home, variables) = process.after_up_context()?;
                CommandResult::UnitAfterUp(
                    self.after_up
                        .run_in(&body, &home, &variables, &process.resource_launcher())
                        .await?,
                )
            }
            Command::AgentStart(body) => CommandResult::AgentStart(
                self.hosting
                    .start_cancellable(Some(call.context.id), &body, &call.context.cancel)
                    .await?,
            ),
            Command::AgentStop(body) => {
                let logout = if body.logout == Some(true) {
                    match self.hosting.process(body.provider_id, body.agent_id) {
                        Ok(process) => match process.sign_in_allowed() {
                            Ok(()) => process.call(|adapter| adapter.logout()).await,
                            Err(error) => Err(error),
                        },
                        Err(error) => Err(error),
                    }
                } else {
                    Ok(())
                };
                let stopped = self.hosting.stop(body.provider_id, body.agent_id).await;
                if self
                    .hosting
                    .processes_with_login(body.provider_id)
                    .is_empty()
                {
                    self.hosting
                        .services()
                        .source_runtime
                        .forget(body.provider_id)
                        .await;
                }
                stopped?;
                logout?;
                CommandResult::AgentStop(Empty {})
            }
            Command::AgentDiscoverSessions(body) => {
                let process = self.hosting.process(body.provider_id, body.agent_id)?;
                let sessions: Vec<NativeSession> =
                    process.call(|adapter| adapter.discover_sessions()).await?;
                CommandResult::AgentDiscoverSessions(AgentDiscoverSessionsResult { sessions })
            }
            Command::AgentReadSession(body) => {
                let process = self.hosting.process(body.provider_id, body.agent_id)?;
                let reference = body.native_session_ref.clone();
                let write = body.write;
                let (record, output_directory) = process
                    .call(move |adapter| {
                        Box::pin(async move {
                            let record = adapter.read_session(&reference, write).await?;
                            Ok((record, adapter.output_directory()))
                        })
                    })
                    .await?;
                let _unpublished_record = record
                    .file
                    .as_ref()
                    .map(|file| Removed(PathBuf::from(&file.path)));
                if let Some(file) = &record.file {
                    let keep = crate::harnesses::output_blobs::keep_record(
                        &self.hosting.services().content,
                        output_directory.as_deref(),
                        std::path::Path::new(&file.path),
                    );
                    Box::pin(crate::content::stoppable(
                        &call.context.cancel,
                        u64::from(CommandKind::AgentReadSession.deadline_secs()),
                        keep,
                    ))
                    .await?;
                }
                // The record goes up as content of this command, and its file does not stay behind.
                let uploaded = match &record.file {
                    Some(file) => {
                        let blob = self
                            .upload_made(
                                &call,
                                PathBuf::from(&file.path),
                                CommandKind::AgentReadSession,
                            )
                            .await?;
                        Some(RecordRef {
                            blob: blob.hash,
                            size: blob.size,
                        })
                    }
                    None => None,
                };
                CommandResult::AgentReadSession(AgentReadSessionResult {
                    model: record.model,
                    effort: record.effort,
                    turns: record.turns,
                    entries: record.entries,
                    record: uploaded,
                    report: record.report,
                })
            }
            Command::SessionOpen(body) => CommandResult::SessionOpen(
                self.open(&call, body, OpenIntent::Ordinary)
                    .await?
                    .ordinary(),
            ),
            Command::SessionOpenFenced(body) => {
                if body.thread_id != body.session.thread_id
                    || body
                        .predecessor
                        .as_ref()
                        .is_some_and(|source| source.thread_id != body.thread_id)
                {
                    return Err(internal("The replacement session names another thread."));
                }
                CommandResult::SessionOpenFenced(
                    self.open(&call, *body.session, OpenIntent::Guarded(body.predecessor))
                        .await?
                        .ordinary(),
                )
            }
            Command::SessionPrefixInspect(body) => {
                if body.thread_id != body.source.thread_id {
                    return Err(internal("The prefix source names another thread."));
                }
                let process = self.hosting.process(body.provider_id, body.agent_id)?;
                process.check_idle_source(&body.source, None)?;
                CommandResult::SessionPrefixInspect(
                    process
                        .call(move |adapter| {
                            Box::pin(async move {
                                adapter
                                    .inspect_input_prefix(body.source, &body.before_input_ref)
                                    .await
                            })
                        })
                        .await?,
                )
            }
            Command::SessionPrefixOpen(body) => {
                if body.thread_id != body.session.thread_id
                    || body.thread_id != body.prefix.source.thread_id
                {
                    return Err(internal("The prefix session names another thread."));
                }
                let opened = self
                    .open(&call, *body.session, OpenIntent::Prefix(body.prefix))
                    .await?;
                CommandResult::SessionPrefixOpen(NativePrefixOpened {
                    session: opened.session,
                    prefix: opened.prefix.ok_or_else(|| {
                        internal("The native program returned no applied prefix.")
                    })?,
                })
            }
            Command::SessionContinuationResume(body) => {
                if body.thread_id != body.session.thread_id
                    || body.thread_id != body.source.thread_id
                {
                    return Err(internal("The retained session names another thread."));
                }
                CommandResult::SessionContinuationResume(
                    self.open(
                        &call,
                        *body.session,
                        OpenIntent::Resume {
                            source: body.source,
                            replace_segment: body.replace_segment_id,
                            retained: body.replace_retained_source,
                        },
                    )
                    .await?
                    .ordinary(),
                )
            }
            Command::SessionContinuationClose(body) => {
                if body.thread_id != body.source.thread_id {
                    return Err(internal("The retained session names another thread."));
                }
                let target =
                    Self::captured_session(&call, body.thread_id, Some(body.source.segment_id))?;
                if let Ok(process) = self.hosting.process(body.provider_id, body.agent_id)
                    && process.session_target(body.thread_id).as_ref() == Some(&target)
                {
                    process.check_idle_source(&body.source, None)?;
                    self.close_captured(&call, body.thread_id, Some(body.source.segment_id))
                        .await?;
                }
                CommandResult::SessionContinuationClose(Empty {})
            }
            Command::AgentHistoryHomeCleanup(body) => {
                let process = self.hosting.process(body.provider_id, body.agent_id)?;
                let items = process
                    .call(|adapter| adapter.cleanup_history_home(body.before))
                    .await?;
                CommandResult::AgentHistoryHomeCleanup(
                    orch_link_contract::commands::AgentHistoryHomeCleanupResult { items },
                )
            }
            Command::AgentHistoryManage(body) => {
                let process = self.hosting.process(body.provider_id, body.agent_id)?;
                let requested: Vec<_> = body
                    .sources
                    .iter()
                    .map(|source| source.source.clone())
                    .collect();
                let facts = process
                    .call(|adapter| adapter.manage_history(body.sources, body.remove))
                    .await?;
                if facts.len() != requested.len()
                    || facts
                        .iter()
                        .zip(&requested)
                        .any(|(fact, source)| &fact.source != source)
                {
                    return Err(internal(
                        "The native history results do not match the requested sessions.",
                    ));
                }
                if body.remove {
                    for fact in &facts {
                        if fact.removed && fact.error.is_none() {
                            process.history_removed(&fact.source);
                        }
                    }
                }
                CommandResult::AgentHistoryManage(
                    orch_link_contract::commands::AgentHistoryManageResult { facts },
                )
            }
            Command::SessionClose(body) => {
                self.close_captured(&call, body.thread_id, None).await?;
                CommandResult::SessionClose(Empty {})
            }
            Command::SessionCloseFenced(body) => {
                self.close_captured(&call, body.thread_id, Some(body.segment_id))
                    .await?;
                CommandResult::SessionCloseFenced(Empty {})
            }
            Command::SessionMcpReload(body) => {
                let process = self.process_of_thread(body.thread_id)?;
                if !process.has_segment(body.thread_id, body.segment_id) {
                    return Err(internal("the MCP reload names another segment"));
                }
                if !process
                    .started()
                    .1
                    .is_some_and(|descriptor| descriptor.capabilities.mcp.reload)
                {
                    return Err(CommandError::new(
                        ErrorCode::Unsupported,
                        "the adapter takes MCP changes at its next turn",
                    ));
                }
                let key = process
                    .session_key(body.thread_id)
                    .ok_or_else(|| internal("the session is not open"))?;
                let members = call.context.native_members.as_deref().ok_or_else(|| {
                    CommandError::new(
                        ErrorCode::Conflict,
                        "the MCP update has no accepted native member facts",
                    )
                })?;
                let accepted = members
                    .iter()
                    .filter(|member| member.member.starts_with("mcp:"))
                    .map(|member| member.member.clone())
                    .collect::<std::collections::BTreeSet<_>>();
                let addressed = body
                    .mcp
                    .iter()
                    .map(|server| format!("mcp:{}", server.server_id))
                    .collect::<std::collections::BTreeSet<_>>();
                if addressed.len() != body.mcp.len() || accepted != addressed {
                    return Err(CommandError::new(
                        ErrorCode::Conflict,
                        "the MCP body differs from its accepted member identities",
                    ));
                }
                let tickets = body
                    .mcp
                    .iter()
                    .filter_map(|server| {
                        signed(&server.ticket).map(|ticket| (server.name.clone(), ticket))
                    })
                    .collect();
                let names = body.mcp.iter().map(|server| server.name.clone()).collect();
                let mut replacement = crate::loopback::McpRoutes {
                    tickets,
                    ..Default::default()
                };
                for server in &body.mcp {
                    if let TicketSlot::Routed(routed) = &server.ticket {
                        replacement
                            .routes
                            .insert(server.name.clone(), routed.route.clone());
                        replacement.leases.insert(
                            server.name.clone(),
                            self.hosting
                                .services()
                                .link
                                .retain_tunnel_plans(vec![routed.route.clone()]),
                        );
                    }
                }
                let loopback = &self.hosting.services().loopback;
                let previous = loopback
                    .replace_mcp_admitted(&key, replacement, members)
                    .ok_or_else(|| {
                        CommandError::new(
                            ErrorCode::Conflict,
                            "the accepted MCP configuration was superseded or closed",
                        )
                    })?;
                self.apply_tool_snapshot(&call, body.thread_id).await?;
                if let Err(error) = process
                    .call_config(
                        &call.context,
                        orch_link_contract::native_target::SessionAction::Mcp,
                        |adapter| adapter.reload_mcp(body.thread_id, names),
                    )
                    .await
                {
                    loopback.replace_mcp_routed(&key, previous);
                    self.apply_tool_snapshot(&call, body.thread_id).await?;
                    return Err(error);
                }
                self.apply_tool_snapshot(&call, body.thread_id).await?;
                CommandResult::SessionMcpReload(Empty {})
            }
            Command::SessionExport(body) => {
                let process = self.process_of_thread(body.thread_id)?;
                let kind: ExportKind = recast(&body.kind)?;
                // The program writes the archive. When the system asks for the command not to be carried
                // out the asking ends: a program that writes its archive a page at a time stops at the
                // next page and removes what it wrote, as the contract of `export_session` says.
                let archive = tokio::select! {
                    biased;
                    () = call.context.cancel.cancelled() => {
                        return Err(cancelled("the export of the session"));
                    }
                    archive = process.call_target(&call.context, |adapter| {
                        adapter.export_session(body.thread_id, kind, body.upto_turn_ordinal)
                    }) => archive?,
                };
                let blob = self
                    .upload_made(
                        &call,
                        PathBuf::from(&archive.path),
                        CommandKind::SessionExport,
                    )
                    .await?;
                CommandResult::SessionExport(SessionExportResult {
                    format: archive.format,
                    blob: blob.hash,
                    size: blob.size,
                })
            }
            Command::SessionContext(body) => {
                // Only the session of that segment, where it is open: a count never opens one.
                let process = self
                    .hosting
                    .process_of_segment(body.thread_id, body.segment_id)?;
                let fill = if process.has_segment(body.thread_id, body.segment_id) {
                    process
                        .call_target(&call.context, |adapter| {
                            adapter.count_context(body.thread_id)
                        })
                        .await?
                } else {
                    None
                };
                CommandResult::SessionContext(orch_link_contract::commands::SessionContextResult {
                    fill,
                })
            }
            Command::SessionBackground(body) => {
                let process = self
                    .hosting
                    .process_of_segment(body.thread_id, body.segment_id)?;
                if !process.has_segment(body.thread_id, body.segment_id) {
                    return Err(CommandError::new(
                        ErrorCode::SessionNotFound,
                        "that native session generation is no longer open",
                    ));
                }
                let initial = if body.cursor.is_none() {
                    Some(
                        process
                            .call_target(&call.context, |adapter| {
                                adapter.background_commands(body.thread_id)
                            })
                            .await?,
                    )
                } else {
                    None
                };
                CommandResult::SessionBackground(self.background.page(
                    body.thread_id,
                    body.segment_id,
                    body.cursor.as_deref(),
                    initial,
                    body.limits,
                )?)
            }
            Command::SessionNativeActions(body) => {
                let process = self
                    .hosting
                    .process_of_segment(body.thread_id, body.segment_id)?;
                if !process.has_segment(body.thread_id, body.segment_id) {
                    return Err(CommandError::new(
                        ErrorCode::SessionNotFound,
                        "that native session generation is no longer open",
                    ));
                }
                let mut catalog = process
                    .call_target(&call.context, |adapter| {
                        adapter.native_actions(body.thread_id, body.refresh)
                    })
                    .await?;
                if catalog.state == orch_agent_contract::native::NativeCatalogState::Ready {
                    catalog.revision = format!("{}:{}", body.segment_id, catalog.revision);
                }
                CommandResult::SessionNativeActions(catalog)
            }
            Command::SessionBackgroundEnd(body) => {
                let process = self
                    .hosting
                    .process_of_segment(body.thread_id, body.segment_id)?;
                if !process.has_segment(body.thread_id, body.segment_id) {
                    return Err(CommandError::new(
                        ErrorCode::SessionNotFound,
                        "that native session generation is no longer open",
                    ));
                }
                CommandResult::SessionBackgroundEnd(
                    process
                        .call_target(&call.context, move |adapter| {
                            Box::pin(async move {
                                adapter
                                    .end_background_command(body.thread_id, &body.command_id)
                                    .await
                            })
                        })
                        .await?,
                )
            }
            // Export and resync keep reading native history if Stop arrives; they never restart a turn.
            // Steer and approval keep their exact native target and report its ordinary accepted/ended result.
            Command::SessionResync(body) => {
                let process = self.process_of_thread(body.thread_id)?;
                let items = process
                    .call_target(&call.context, |adapter| {
                        adapter.resync_session(body.thread_id)
                    })
                    .await?;
                CommandResult::SessionResync(SessionResyncResult {
                    items: i64::from(items),
                })
            }
            Command::TurnStart(body) => {
                CommandResult::TurnStart(self.start(&call, body, None).await?)
            }
            Command::TurnStartFenced(body) => {
                if body.thread_id != body.turn.thread_id {
                    return Err(internal("The turn names another thread."));
                }
                CommandResult::TurnStartFenced(
                    self.start(&call, *body.turn, Some(body.segment_id)).await?,
                )
            }
            Command::TurnSteer(body) => {
                let target = Self::captured_session(&call, body.thread_id, None)?;
                let process = self.process_of_thread(body.thread_id)?;
                let selection = native_selection(
                    self.hosting.segment_of(body.thread_id),
                    body.native_action.as_ref(),
                )?;
                let images = self.images(&call, &body.images).await?;
                if !images.is_empty() {
                    process.keep_for_turn(target.opening_id, body.turn_id, call.context.id);
                }
                let steer = AdapterSteer {
                    thread_id: body.thread_id,
                    turn_id: body.turn_id,
                    text: body.text.clone(),
                    images,
                };
                process
                    .call_target(&call.context, move |adapter| {
                        Box::pin(async move {
                            match selection {
                                Some(selection) => adapter.steer_native(steer, selection).await,
                                None => adapter.steer(steer).await,
                            }
                        })
                    })
                    .await?;
                CommandResult::TurnSteer(Empty {})
            }
            Command::TurnInterrupt(body) => {
                let process = self.process_of_thread(body.thread_id)?;
                process
                    .interrupt(&call.context, body.thread_id, body.turn_id)
                    .await?;
                CommandResult::TurnInterrupt(Empty {})
            }
            Command::ApprovalResolve(body) => {
                let process = self.process_of_thread(body.thread_id)?;
                let decision: ApprovalDecision = body.decision.clone();
                let (thread, request_ref) = (body.thread_id, body.request_ref.clone());
                process
                    .call_target(&call.context, move |adapter| {
                        Box::pin(async move {
                            adapter
                                .resolve_approval(thread, &request_ref, decision)
                                .await
                        })
                    })
                    .await?;
                CommandResult::ApprovalResolve(Empty {})
            }
            Command::OrchToolResult(body) => {
                // The answer to a call that a harness made through the listener is the listener's; an adapter
                // that makes its calls itself is handed its own.
                if self.hosting.orch_calls().answer(
                    body.thread_id,
                    &body.call_ref,
                    match (&body.error, &body.result) {
                        (Some(error), _) => Err(orch_link_contract::commands::ToolError {
                            rate_limit: error.rate_limit.clone(),
                            code: error.code.clone(),
                            message: error.message.clone(),
                        }),
                        (None, result) => Ok(result.clone().unwrap_or(Json::Null)),
                    },
                ) {
                    return Ok(CommandResult::OrchToolResult(Empty {}));
                }
                let process = self.process_of_thread(body.thread_id)?;
                let result: Result<Json, ToolError> = match body.error {
                    Some(error) => Err(ToolError {
                        rate_limit: error.rate_limit,
                        code: error.code,
                        message: error.message,
                    }),
                    None => Ok(body.result.unwrap_or(Json::Null)),
                };
                let (thread, call_ref) = (body.thread_id, body.call_ref.clone());
                process
                    .call_target(&call.context, move |adapter| {
                        Box::pin(
                            async move { adapter.tool_result(thread, &call_ref, result).await },
                        )
                    })
                    .await?;
                CommandResult::OrchToolResult(Empty {})
            }
            Command::ProviderLoginStart(body) => {
                let process = self.hosting.process(body.provider_id, body.agent_id)?;
                process.sign_in_allowed()?;
                let fields = process.login_fields(&body.method);
                let values = match &body.values {
                    Some(values) => self.unseal_values(call.context.id, values, &fields)?,
                    None => LoginValues::default(),
                };
                let request = LoginRequest {
                    method: body.method.clone(),
                    values,
                    config: body.config.clone(),
                };
                process.call(|adapter| adapter.login(request)).await?;
                CommandResult::ProviderLoginStart(Empty {})
            }
            Command::ProviderLoginInput(body) => {
                let process = self.hosting.process(body.provider_id, body.agent_id)?;
                process.sign_in_allowed()?;
                let values =
                    self.unseal_values(call.context.id, &body.values, &process.login_asks())?;
                process.call(|adapter| adapter.login_input(values)).await?;
                CommandResult::ProviderLoginInput(Empty {})
            }
            Command::ProviderLoginCancel(body) => {
                let process = self.hosting.process(body.provider_id, body.agent_id)?;
                process.call(|adapter| adapter.cancel_login()).await?;
                CommandResult::ProviderLoginCancel(Empty {})
            }
            Command::ProviderLogout(body) => {
                let process = self.hosting.process(body.provider_id, body.agent_id)?;
                process.sign_in_allowed()?;
                process.call(|adapter| adapter.logout()).await?;
                CommandResult::ProviderLogout(Empty {})
            }
            Command::ProviderRefresh(body) => {
                let source = crate::sources::dispatch::Context::native(
                    Arc::clone(self.hosting.services()),
                    call.context.id,
                    body.provider_id,
                    self.processes_with_login(body.provider_id)?,
                    body.renew.unwrap_or(false),
                );
                CommandResult::ProviderRefresh(source.refresh(body.facts.as_ref()).await)
            }
            Command::ProviderResetConsume(body) => {
                let source = crate::sources::dispatch::Context::native(
                    Arc::clone(self.hosting.services()),
                    call.context.id,
                    body.provider_id,
                    self.processes_with_login(body.provider_id)?,
                    false,
                );
                let result = source
                    .reset(
                        body.facts.as_ref(),
                        crate::sources::dispatch::reset_request(
                            body.provider_id,
                            body.request_id,
                            body.reset_id,
                        ),
                    )
                    .await
                    .unwrap_or_else(crate::sources::dispatch::failed_reset);
                CommandResult::ProviderResetConsume(result)
            }
            Command::ProviderDiscoverModels(body) => {
                let source = crate::sources::dispatch::Context::native(
                    Arc::clone(self.hosting.services()),
                    call.context.id,
                    body.provider_id,
                    self.processes_with_login(body.provider_id)?,
                    false,
                );
                CommandResult::ProviderDiscoverModels(
                    source
                        .discover(body.models.as_ref(), body.max_report_bytes)
                        .await,
                )
            }
            Command::AgentCredentialReturn(AgentCredentialReturn {
                provider_id,
                agent_id,
                custodian,
            }) => {
                let process = self.hosting.process(provider_id, agent_id)?;
                let given = process.call(|adapter| adapter.return_credential()).await?;
                let sealed = self.hosting.services().keys.seal_with(
                    &custodian.public_key,
                    &exchange_info(Direction::Returned, provider_id, &given.form),
                    given.credential.expose(),
                )?;
                CommandResult::AgentCredentialReturn(SealedCredential {
                    form: given.form,
                    credential: Sealed { value: sealed },
                    expires_at: given.expires_at,
                })
            }
            Command::AgentCredentialSet(AgentCredentialSet {
                provider_id,
                agent_id,
                form,
                credential,
                expires_at,
                upstream,
                ..
            }) => {
                let process = self.hosting.process(provider_id, agent_id)?;
                if upstream.is_none() {
                    process.sign_in_allowed()?;
                }
                let opened = self.hosting.services().keys.open_with(
                    &exchange_info(Direction::Issued, provider_id, &form),
                    &credential.value,
                )?;
                let given = GivenCredential {
                    form,
                    credential: Secret::new(opened),
                    expires_at,
                    upstream: upstream.map(|target| UpstreamTarget {
                        protocol: target.protocol,
                        base_url: target.base_url,
                    }),
                };
                process
                    .call(|adapter| adapter.set_credential(given))
                    .await?;
                CommandResult::AgentCredentialSet(Empty {})
            }
            other => {
                return Err(CommandError::new(
                    ErrorCode::Unsupported,
                    format!("the agent role does not take {}", other.kind()),
                ));
            }
        })
    }

    fn contribute(&self, facts: &mut FactsDraft) {
        self.hosting.contribute(facts);
        facts.provider_home_storage =
            Some(orch_driver_contract::descriptor::EnvironmentDataStorage {
                made_by_orch: Some(orch_driver_contract::descriptor::MadeDataKind::Directory),
                existing_directory: orch_envhost::RUNTIME_VERIFIED,
                reason: (!orch_envhost::RUNTIME_VERIFIED)
                    .then(|| crate::harnesses::BORROWED_HOME_UNSUPPORTED.into()),
            });
    }

    async fn recover(&self) {
        crate::reconciliation::reconcile(&self.hosting).await;
    }

    async fn stop(&self) {
        self.hosting.stop_all().await;
    }
}

/// What an adapter's error is as a command's, for a caller that holds the adapter itself.
#[must_use]
pub fn refusal_of(error: &orch_agent_contract::adapter::AdapterError) -> CommandError {
    command_error(error)
}

/// A fault of this side: what the server is told when the connector itself cannot do what was asked.
fn internal(detail: impl Into<String>) -> CommandError {
    CommandError::new(ErrorCode::Internal, detail)
}

/// What a command that the system asked not to be carried out answers: it stopped, and says what.
fn cancelled(what: &str) -> CommandError {
    CommandError::new(
        ErrorCode::Conflict,
        format!(
            "{what} was stopped because the system asked for the command not to be carried out"
        ),
    )
}

/// A file made for one command that nothing else keeps: removed when this is dropped, whatever the
/// way the command ends, so that an archive of gigabytes is not left behind by a command that was
/// given up, cancelled or timed out. A file that is gone already is not a fault.
struct Removed(PathBuf);

impl Drop for Removed {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_file(&self.0)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(%error, "a file made for a command could not be removed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Removed, cancelled};
    use orch_link_contract::commands::ErrorCode;
    use std::time::Duration;

    #[test]
    fn a_made_file_is_removed_with_its_holder_and_a_file_already_gone_is_no_fault() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("archive");
        std::fs::write(&path, b"bytes").unwrap();
        drop(Removed(path.clone()));
        assert!(!path.exists());
        drop(Removed(path));
    }

    #[tokio::test]
    async fn a_made_file_is_removed_when_the_command_is_dropped_part_way() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("archive");
        std::fs::write(&path, b"bytes").unwrap();
        let held = path.clone();
        // The dispatcher drops a command that has taken longer than it is allowed.
        let command = async move {
            let _file = Removed(held);
            std::future::pending::<()>().await;
        };
        assert!(
            tokio::time::timeout(Duration::from_millis(50), command)
                .await
                .is_err()
        );
        assert!(!path.exists());
    }

    #[test]
    fn a_command_given_up_answers_with_a_conflict_that_says_what_stopped() {
        let answer = cancelled("the export of the session");
        assert_eq!(answer.known(), Some(ErrorCode::Conflict));
        assert!(
            answer
                .detail
                .starts_with("the export of the session was stopped")
        );
    }
}
