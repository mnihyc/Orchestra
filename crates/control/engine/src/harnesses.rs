//! The harness of each provider and profile, as one process or one for each conversation, and session supervision.
//!
//! One harness process serves every thread bound to its provider and agent
//! profile on the machine where the arrangement places it. This module knows
//! which machine that is, whether the process is online, how to start it
//! (`agent.start`, which is idempotent on the machine), and what the process
//! says about itself (`harness.status`, `harness.descriptor`). It also keeps
//! the hint of which sessions this process itself saw opened, so that a turn
//! does not open a session that is open; a hint that is missing costs one
//! `session.open` of mode `resume`, which a session already open answers
//! with itself.

pub mod preparation;

use crate::commands::{Outcome, Outgoing};
use crate::engine::{Engine, lock};
use crate::error::EngineError;
use crate::unit::Unit;
use orch_agent_contract::descriptor::AgentDescriptor;
use orch_db::queries::resources::binding as resources_binding;
use orch_db::queries::resources::thread_engine::{self as resources, AgentRow, ProviderRow};
use orch_db::queries::threads;
use orch_link_contract::commands::{
    AgentDiscoverSessions, AgentDiscoverSessionsResult, AgentStart, AgentStartResult, AgentStop,
    CommandError, ErrorCode, SerialKey, UnitAfterUp, UnitAfterUpResult,
};
use orch_link_contract::events::HarnessStatus;
use orch_types::{Id, Json};
use std::collections::HashMap;

/// The `harnesses.status` of a process that is up.
pub const ONLINE: &str = "online";
/// The `harnesses.status` of a process that is not.
pub const OFFLINE: &str = "offline";

/// A harness process: a provider and an agent profile on a machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HarnessKey {
    /// The provider it serves.
    pub provider: Id,
    /// The profile it runs.
    pub agent: Id,
    /// The machine it runs on.
    pub machine: Id,
}

/// The effective external MCP definitions, authority and native reports, without session tickets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct McpRevision(orch_types::Hash);

impl McpRevision {
    pub(crate) fn of(bytes: &[u8]) -> Self {
        Self(orch_types::Hash::of(bytes))
    }
}

/// The ordered Orch tool catalogue, including descriptions and policy-narrowed schemas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrchToolsRevision(orch_types::Hash);

impl OrchToolsRevision {
    pub(crate) fn of(catalogue: &Json) -> Self {
        Self(orch_types::Hash::of(catalogue.to_string().as_bytes()))
    }
}

/// Session-only values which a turn cannot replace on an already open native conversation.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SessionConfiguration {
    /// Retention allowance accepted by the native session.
    pub output_capture_bytes: u64,
    /// The resolved absolute start directory.
    pub cwd: String,
    /// Explicit cache lifetime accepted by a program which declares it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_cache_ttl: Option<orch_agent_contract::session::PromptCacheTtl>,
    /// The background completion preference accepted when the session opened.
    pub background_wake: bool,
    /// The native web action wait accepted when the session opened.
    pub web_action_wait_secs: u64,
    /// Native image generation accepted when the session opened.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_generation: Option<bool>,
    /// The core's credential-free native instructions which the opening actually accepted.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub native_configuration: std::collections::BTreeMap<String, Json>,
    /// Only model details explicitly declared session-bound by this program/access path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_details: Option<Json>,
    /// Native process-bound turn choices, absent for live-switchable harnesses.
    pub restart_sensitive: Option<Json>,
    /// The resolved notes directory/keeper, or disabled native and agent notes.
    pub memory: Option<orch_link_contract::commands::SessionOpenMemory>,
    /// The native executor build named by the accepted tool ticket.
    pub executor_version: Option<String>,
    /// The accepted workspace configuration and exact files the environment answered for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_configuration: Option<orch_link_contract::commands::WorkspaceConfiguration>,
}

/// The values of a turn's parameters that somebody chose, for the comparison that decides whether a process-bound
/// harness opens its session again. The model's own window goes beside the parameters and is nobody's choice: it is
/// learned from the harness, often during a thread's first turn, and a session that told it never opens again for it
/// (a thread's second message used to wait for a new session and say that "a setting … changed").
#[must_use]
pub(crate) fn chosen_params(params: &Json) -> Json {
    let mut chosen = params.clone();
    if let Some(values) = chosen.as_object_mut() {
        values.remove(orch_agent_contract::parameters::MODEL_WINDOW_KEY);
    }
    chosen
}

impl From<&orch_link_contract::commands::SessionOpen> for SessionConfiguration {
    fn from(open: &orch_link_contract::commands::SessionOpen) -> Self {
        Self {
            output_capture_bytes: open.output_capture_bytes,
            cwd: open.cwd.clone(),
            workspace_configuration: open.workspace_configuration.clone(),
            prompt_cache_ttl: open.prompt_cache_ttl,
            background_wake: open.background_wake,
            web_action_wait_secs: open.web_action_wait_secs,
            image_generation: open.image_generation,
            native_configuration: open
                .native_model
                .as_deref()
                .filter(|native| native.model == open.model)
                .map(|native| native.native_configuration())
                .unwrap_or_default(),
            model_details: open
                .native_model
                .as_deref()
                .filter(|native| native.model == open.model)
                .and_then(|native| native.extensions.get("model_details"))
                .cloned(),
            restart_sensitive: open.turn_changes_require_restart.then(|| {
                serde_json::json!({
                    "model":open.model,"effort":open.effort,"params":chosen_params(&Json::Object(open.params.clone())),
                    "approval_mode":open.approval_mode,"sandbox_mode":open.sandbox_mode,
                })
            }),
            memory: open.memory.clone(),
            executor_version: open.exec.ticket.as_ref().and_then(|ticket| match ticket {
                orch_link_contract::commands::TicketSlot::Asked(asked)
                    if asked.ticket.kind == orch_link_contract::tunnels::TunnelKind::Exec =>
                {
                    asked
                        .ticket
                        .more
                        .get("executor_version")
                        .and_then(Json::as_str)
                        .map(str::to_owned)
                }
                _ => None,
            }),
        }
    }
}

/// Credential-free comparison evidence from an acknowledged opening, not native liveness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SessionHints {
    thread: Id,
    harness: HarnessKey,
    instructions: orch_types::Hash,
    subagent_limits: orch_agent_contract::session::SubagentLimits,
    mcp: orch_types::Hash,
    orch_tools: orch_types::Hash,
    skills: orch_types::Hash,
}

impl SessionHints {
    pub(crate) fn of(
        thread: Id,
        harness: HarnessKey,
        instructions: &str,
        subagent_limits: orch_agent_contract::session::SubagentLimits,
        mcp: McpRevision,
        orch_tools: OrchToolsRevision,
        skills: orch_types::Hash,
    ) -> Self {
        Self {
            thread,
            harness,
            instructions: orch_types::Hash::of(instructions.as_bytes()),
            subagent_limits,
            mcp: mcp.0,
            orch_tools: orch_tools.0,
            skills,
        }
    }

    pub(crate) fn belongs_to(&self, thread: Id, harness: HarnessKey) -> bool {
        self.thread == thread && self.harness == harness
    }
}

/// The sessions this process saw opened, and in which harness process.
#[derive(Debug, Default)]
pub struct OpenSessions {
    by_segment: HashMap<Id, (Id, HarnessKey)>,
    requested_instructions: HashMap<Id, orch_types::Hash>,
    requested_mcp: HashMap<Id, McpRevision>,
    requested_orch_tools: HashMap<Id, OrchToolsRevision>,
    requested_subagent_limits: HashMap<Id, orch_agent_contract::session::SubagentLimits>,
    accepted_configuration: HashMap<Id, SessionConfiguration>,
    /// Last captured setup for comparison; it never puts a session into by_segment.
    restored_configuration: HashMap<Id, Json>,
    requested_skills: HashMap<Id, orch_types::Hash>,
}

impl OpenSessions {
    /// Whether the session of a segment is known to be open in `key`.
    #[must_use]
    pub fn is_open(&self, segment: Id, key: HarnessKey) -> bool {
        self.by_segment.get(&segment).map(|(_, held)| held) == Some(&key)
    }

    /// The session of a segment of `thread` was opened in `key`.
    pub fn opened(&mut self, segment: Id, thread: Id, key: HarnessKey) {
        self.by_segment.insert(segment, (thread, key));
    }

    /// Whether the effective cwd/notes plan differs from the last acknowledged opening.
    #[must_use]
    pub fn configuration_changed(&self, segment: Id, configuration: &SessionConfiguration) -> bool {
        match self.accepted_configuration.get(&segment) {
            Some(accepted) => accepted != configuration,
            None => self
                .restored_configuration
                .get(&segment)
                .is_none_or(|accepted| {
                    serde_json::to_value(configuration).ok().as_ref() != Some(accepted)
                }),
        }
    }

    /// A captured accepted setup supports comparison independently of live-session verification.
    pub(crate) fn configuration_known(&self, segment: Id) -> bool {
        self.accepted_configuration.contains_key(&segment)
            || self.restored_configuration.contains_key(&segment)
    }

    /// Restores only acknowledged comparisons; opening still needs native confirmation.
    pub(crate) fn restore_setup(&mut self, segment: Id, hints: SessionHints, configuration: Json) {
        self.requested_instructions
            .insert(segment, hints.instructions);
        self.requested_subagent_limits
            .insert(segment, hints.subagent_limits);
        self.requested_mcp.insert(segment, McpRevision(hints.mcp));
        self.requested_orch_tools
            .insert(segment, OrchToolsRevision(hints.orch_tools));
        self.requested_skills.insert(segment, hints.skills);
        self.restored_configuration.insert(segment, configuration);
    }

    /// Records only an actual successful SessionOpen body, never a requested or refused change.
    pub fn configuration_accepted(&mut self, segment: Id, configuration: SessionConfiguration) {
        self.restored_configuration.remove(&segment);
        self.accepted_configuration.insert(segment, configuration);
    }

    /// Whether current text differs from the last accepted session-setup request.
    #[must_use]
    pub fn instructions_changed(&self, segment: Id, text: &str) -> bool {
        self.requested_instructions.get(&segment) != Some(&orch_types::Hash::of(text.as_bytes()))
    }

    /// Remembers the accepted request; the adapter separately reports any native retention.
    pub fn instructions_requested(&mut self, segment: Id, text: &str) {
        self.requested_instructions
            .insert(segment, orch_types::Hash::of(text.as_bytes()));
    }

    /// A place's limits take effect at a session boundary, before the next accepted turn.
    #[must_use]
    pub fn subagent_limits_changed(
        &self,
        segment: Id,
        limits: orch_agent_contract::session::SubagentLimits,
    ) -> bool {
        self.requested_subagent_limits.get(&segment) != Some(&limits)
    }

    /// Records what the accepted native opening was told to enforce.
    pub fn subagent_limits_requested(
        &mut self,
        segment: Id,
        limits: orch_agent_contract::session::SubagentLimits,
    ) {
        self.requested_subagent_limits.insert(segment, limits);
    }

    /// Whether the effective MCP set differs from the last accepted session request.
    #[must_use]
    pub fn mcp_changed(&self, segment: Id, revision: McpRevision) -> bool {
        self.requested_mcp.get(&segment) != Some(&revision)
    }

    /// Records external definitions accepted by an opening or successful live reload. A reload
    /// does not acknowledge a new Orch catalogue, whose independent revision stays unchanged.
    pub fn mcp_requested(&mut self, segment: Id, revision: McpRevision) {
        self.requested_mcp.insert(segment, revision);
    }

    /// Whether the ordered Orch catalogue differs from the last accepted session opening.
    #[must_use]
    pub fn orch_tools_changed(&self, segment: Id, revision: OrchToolsRevision) -> bool {
        self.requested_orch_tools.get(&segment) != Some(&revision)
    }

    /// A session opening accepted this exact Orch catalogue; an external reload cannot set it.
    pub fn orch_tools_requested(&mut self, segment: Id, revision: OrchToolsRevision) {
        self.requested_orch_tools.insert(segment, revision);
    }

    /// Whether the skill versions a thread is given differ from those its open session was opened with: a program
    /// takes its skills when its session opens, so a change reaches the thread by opening it anew.
    #[must_use]
    pub fn skills_changed(&self, segment: Id, fingerprint: &orch_types::Hash) -> bool {
        self.requested_skills.get(&segment) != Some(fingerprint)
    }

    /// Records the skill versions an accepted opening was given.
    pub fn skills_requested(&mut self, segment: Id, fingerprint: orch_types::Hash) {
        self.requested_skills.insert(segment, fingerprint);
    }

    /// No session of the thread is known to be open.
    pub fn forget_thread_sessions(&mut self, thread: Id) {
        self.by_segment.retain(|_, (held_by, _)| *held_by != thread);
        self.requested_instructions
            .retain(|id, _| self.by_segment.contains_key(id));
        self.requested_mcp
            .retain(|id, _| self.by_segment.contains_key(id));
        self.requested_orch_tools
            .retain(|id, _| self.by_segment.contains_key(id));
        self.requested_subagent_limits
            .retain(|id, _| self.by_segment.contains_key(id));
        self.accepted_configuration
            .retain(|id, _| self.by_segment.contains_key(id));
        self.restored_configuration
            .retain(|id, _| self.by_segment.contains_key(id));
        self.requested_skills
            .retain(|id, _| self.by_segment.contains_key(id));
    }

    /// The session of a segment is not open any longer.
    pub fn closed(&mut self, segment: Id) {
        self.by_segment.remove(&segment);
        self.requested_instructions.remove(&segment);
        self.requested_mcp.remove(&segment);
        self.requested_orch_tools.remove(&segment);
        self.requested_subagent_limits.remove(&segment);
        self.accepted_configuration.remove(&segment);
        self.restored_configuration.remove(&segment);
        self.requested_skills.remove(&segment);
    }

    /// The harness process `key` was started anew or went away: none of the
    /// sessions it held is known to be open.
    pub fn restarted(&mut self, key: HarnessKey) {
        self.by_segment.retain(|_, (_, held)| *held != key);
        self.requested_instructions
            .retain(|id, _| self.by_segment.contains_key(id));
        self.requested_mcp
            .retain(|id, _| self.by_segment.contains_key(id));
        self.requested_orch_tools
            .retain(|id, _| self.by_segment.contains_key(id));
        self.accepted_configuration
            .retain(|id, _| self.by_segment.contains_key(id));
        self.restored_configuration
            .retain(|id, _| self.by_segment.contains_key(id));
        self.requested_skills
            .retain(|id, _| self.by_segment.contains_key(id));
    }

    /// The sessions known to be open in harness processes of a provider, as (segment, thread, process): what
    /// the part that keeps providers closes before a credential leaves, or comes home.
    #[must_use]
    pub fn of_provider(&self, provider: Id) -> Vec<(Id, Id, HarnessKey)> {
        self.by_segment
            .iter()
            .filter(|(_, (_, key))| key.provider == provider)
            .map(|(segment, (thread, key))| (*segment, *thread, *key))
            .collect()
    }

    /// Every session on `machine` is gone from view: it went away.
    pub fn machine_lost(&mut self, machine: Id) {
        self.by_segment
            .retain(|_, (_, held)| held.machine != machine);
        self.requested_mcp
            .retain(|id, _| self.by_segment.contains_key(id));
        self.requested_orch_tools
            .retain(|id, _| self.by_segment.contains_key(id));
        self.accepted_configuration
            .retain(|id, _| self.by_segment.contains_key(id));
        self.restored_configuration
            .retain(|id, _| self.by_segment.contains_key(id));
    }
}

/// The machine a harness runs on in an arrangement: with the provider for
/// `separated`, in the environment for every other type.
#[must_use]
pub fn machine_of(
    arrangement: Option<&str>,
    provider: &ProviderRow,
    environment_machine: Option<Id>,
) -> Option<Id> {
    if arrangement == Some("separated") {
        provider.machine_id
    } else {
        environment_machine
    }
}

/// The descriptor a profile's harness declares, with the system's overrides
/// merged over it. None for a profile whose harness never reported one.
pub fn descriptor_of(agent: &AgentRow) -> Result<Option<AgentDescriptor>, EngineError> {
    let declared = agent
        .descriptor
        .as_object()
        .is_some_and(|members| !members.is_empty());
    if !declared {
        return Ok(None);
    }
    let base: AgentDescriptor = serde_json::from_value(agent.descriptor.clone())?;
    Ok(Some(
        if agent
            .descriptor_overrides
            .as_object()
            .is_some_and(|o| !o.is_empty())
        {
            base.with_overrides(&agent.descriptor_overrides)?
        } else {
            base
        },
    ))
}

/// The selected runtime's declaration, or the profile's last declaration before that runtime reports.
/// A reported version (or an exact pin for an unstarted runtime) remains a fact after display overrides.
pub async fn descriptor_at(
    conn: &mut orch_db::Conn,
    agent: &AgentRow,
    provider: Id,
    machine: Option<Id>,
) -> Result<Option<AgentDescriptor>, EngineError> {
    let report = match machine {
        Some(machine) => resources::harness(conn, provider, agent.id, machine).await?,
        None => None,
    };
    let mut selected = agent.clone();
    if let Some(report) = &report
        && report
            .descriptor
            .as_object()
            .is_some_and(|members| !members.is_empty())
    {
        selected.descriptor.clone_from(&report.descriptor);
    }
    let version = report
        .and_then(|report| report.harness_version)
        .or_else(|| {
            agent
                .profile
                .get("harness_version")
                .and_then(Json::as_str)
                .map(str::to_owned)
        })
        .or_else(|| {
            selected
                .descriptor
                .pointer("/harness/version")
                .and_then(Json::as_str)
                .map(str::to_owned)
        });
    if selected
        .descriptor
        .as_object()
        .is_some_and(|members| !members.is_empty())
    {
        selected.descriptor["kind"] = Json::String(agent.harness_kind.clone());
        if let Some(version) = &version {
            selected.descriptor["harness"]["version"] = Json::String(version.clone());
        }
        selected.descriptor = crate::hosting::build_limits_on(conn, selected.descriptor, machine)
            .await?
            .0;
    }
    let mut descriptor = descriptor_of(&selected)?;
    if let Some(descriptor) = &mut descriptor {
        descriptor.kind.clone_from(&agent.harness_kind);
        if let Some(version) = version {
            descriptor.harness.version = version;
        }
    }
    Ok(descriptor)
}

/// Current native build evidence with the profile's current parameter definitions.
pub async fn descriptor_for_thread(
    conn: &mut orch_db::Conn,
    agent: &AgentRow,
    provider: &ProviderRow,
    thread: &threads::ThreadRow,
) -> Result<Option<AgentDescriptor>, EngineError> {
    let environment_machine = match thread.environment_id {
        Some(environment) => {
            orch_db::queries::environments::thread_engine::environment(conn, environment)
                .await?
                .and_then(|environment| environment.machine_id)
        }
        None => None,
    };
    let machine = machine_of(thread.arrangement.as_deref(), provider, environment_machine);
    let mut descriptor = descriptor_at(conn, agent, provider.id, machine).await?;
    // A process report may precede a profile's parameter changes. Its native build and approval
    // proof still govern admission, while the profile keeps the controls and recorded option meanings.
    if let Some(descriptor) = &mut descriptor
        && let Some(profile) = descriptor_of(agent)?
    {
        descriptor.parameters = profile.parameters;
    }
    Ok(descriptor)
}

/// What the provider's owner configured about the harness as a whole (`providers.config`), as `agent.start` carries
/// it to the adapter; `{}` for a provider that set nothing or is gone.
pub(crate) async fn provider_config_of(
    conn: &mut orch_db::Conn,
    provider: Id,
) -> Result<Json, EngineError> {
    Ok(provider_start_options(conn, provider).await?.1)
}

/// Account kind and program configuration are selected together; no credential fields are read.
pub(crate) async fn provider_start_options(
    conn: &mut orch_db::Conn,
    provider: Id,
) -> Result<(Option<orch_agent_contract::descriptor::ProviderKind>, Json), EngineError> {
    let row: Option<(String, Json)> =
        sqlx::query_as("SELECT kind, config FROM providers WHERE id = $1")
            .bind(provider)
            .fetch_optional(conn)
            .await
            .map_err(orch_db::DbError::from)?;
    match row {
        Some((kind, config)) => Ok((Some(serde_json::from_value(Json::String(kind))?), config)),
        None => Ok((None, serde_json::json!({}))),
    }
}

/// Why a harness process could not be had.
#[derive(Debug)]
pub enum Started {
    /// It is up (it was, or `agent.start` brought it up).
    Up,
    /// The command ended otherwise.
    Failed(Outcome),
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct AttachCommands {
    #[serde(
        default,
        deserialize_with = "preparation::present_stored",
        skip_serializing_if = "Option::is_none"
    )]
    preparation: Option<preparation::Stored>,
    request: Option<AgentStart>,
    ready_before_start: bool,
    commands: Vec<orch_settings_contract::unit::NamedAfterUpCommand>,
    notice: Option<String>,
    refusal: Option<String>,
}

/// Native machine preference, shared by discovery and current preparation association checks.
pub(crate) async fn places_on(
    conn: &mut orch_db::Conn,
    provider: &ProviderRow,
    agent: Id,
) -> Result<Vec<Id>, EngineError> {
    let mut places: Vec<Id> = resources_binding::harness_rows(conn, provider.id, agent)
        .await?
        .into_iter()
        .map(|row| row.machine_id)
        .collect();
    let profile = resources::agent(conn, agent).await?;
    for machine in [profile.and_then(|row| row.machine_id), provider.machine_id]
        .into_iter()
        .flatten()
    {
        if !places.contains(&machine) {
            places.push(machine);
        }
    }
    Ok(places)
}

/// Serializes the existing native claim tuple across processes, including an absent row.
pub(crate) async fn claim_lock(
    conn: &mut orch_db::Conn,
    key: HarnessKey,
) -> Result<(), EngineError> {
    let tuple = format!(
        "harness.claim:{}:{}:{}",
        key.provider, key.agent, key.machine
    );
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
        .bind(tuple)
        .execute(conn)
        .await
        .map_err(orch_db::DbError::from)?;
    Ok(())
}

/// The exact frozen native command of an actual retained attach run, never arbitrary JSON.
pub(crate) async fn retained_attach_command(
    conn: &mut orch_db::Conn,
    key: HarnessKey,
    body: &UnitAfterUp,
) -> Result<Option<UnitAfterUp>, EngineError> {
    let raw: Option<Json> = sqlx::query_scalar("SELECT after_up_plan FROM harnesses WHERE provider_id=$1 AND agent_id=$2 AND machine_id=$3 AND start_command_id=$4")
        .bind(key.provider).bind(key.agent).bind(key.machine).bind(body.run_id).fetch_optional(conn).await.map_err(orch_db::DbError::from)?;
    let Some(raw) = raw else {
        return Ok(None);
    };
    let plan: AttachCommands = serde_json::from_value(raw)?;
    let Some(entry) = usize::try_from(body.position)
        .ok()
        .and_then(|position| plan.commands.get(position))
    else {
        return Ok(None);
    };
    Ok(Some(attach_command(key, body.run_id, body.position, entry)))
}
fn attach_command(
    key: HarnessKey,
    run: Id,
    position: u32,
    entry: &orch_settings_contract::unit::NamedAfterUpCommand,
) -> UnitAfterUp {
    UnitAfterUp {
        run_id: run,
        environment_id: None,
        provider_id: Some(key.provider),
        agent_id: Some(key.agent),
        position,
        name: entry.name.clone(),
        run: orch_settings_contract::unit::AfterUpCommand {
            command: entry.command.clone(),
            timeout_secs: entry.timeout_secs,
        },
    }
}

impl Engine {
    fn harness_serial(&self, key: HarnessKey) -> std::sync::Arc<tokio::sync::Mutex<()>> {
        let mut locks = lock(&self.inner.harness_starts);
        locks.retain(|_, serial| serial.strong_count() > 0);
        if let Some(serial) = locks.get(&key).and_then(std::sync::Weak::upgrade) {
            return serial;
        }
        let serial = std::sync::Arc::new(tokio::sync::Mutex::new(()));
        locks.insert(key, std::sync::Arc::downgrade(&serial));
        serial
    }

    /// Freeze the same scoped commands and fact/policy admission before starting a directory runtime.
    async fn provider_attach_plan(&self, key: HarnessKey) -> Result<AttachCommands, EngineError> {
        let mut conn = self.inner.db.acquire().await?;
        let current: Option<Id> =
            sqlx::query_scalar("SELECT machine_id FROM providers WHERE id=$1")
                .bind(key.provider)
                .fetch_optional(&mut *conn)
                .await
                .map_err(orch_db::DbError::from)?
                .flatten();
        if current != Some(key.machine) {
            return Ok(AttachCommands::default());
        }
        let Some(machine) =
            orch_db::queries::environment_facts::of_provider(&mut conn, key.provider).await?
        else {
            return Ok(AttachCommands::default());
        };
        if !machine.attaches() {
            return Ok(AttachCommands::default());
        }
        // A directory has no unit recipe. Only its scoped commands apply at attachment.
        let scoped: Option<Json> = orch_settings::get(
            &mut conn,
            orch_settings::Place::Provider(key.provider),
            orch_settings_contract::registry::keys::RUNTIME_AFTER_UP,
        )
        .await?;
        let commands = crate::jobs::after_up::commands(
            &serde_json::json!({}),
            &scoped.unwrap_or_else(|| serde_json::json!({})),
        )
        .map_err(EngineError::unreadable)?;
        if commands.is_empty() {
            return Ok(AttachCommands::default());
        }
        Ok(match crate::jobs::after_up::admission(&machine) {
            Ok(false) => AttachCommands {
                notice: Some(crate::jobs::after_up::MACHINE_POLICY_OFF.into()),
                ..Default::default()
            },
            Err(reason) => AttachCommands {
                refusal: Some(reason),
                ..Default::default()
            },
            Ok(true) => AttachCommands {
                commands,
                ..Default::default()
            },
        })
    }

    /// The marker and frozen plan survive a server restart; concurrent servers share the same run IDs.
    async fn begin_harness(
        &self,
        key: HarnessKey,
        command: Id,
        plan: &AttachCommands,
        configuration: &str,
        preparation: Option<&preparation::Preparation>,
    ) -> Result<Option<(Id, AttachCommands)>, EngineError> {
        let mut conn = self.inner.db.begin().await?;
        let target = preparation::Target::Harness(key);
        // Keep the original/current minimum even across the actual native serial wait.
        let accepted = match preparation {
            Some(source) => {
                let check = source
                    .checkpoint(&mut conn, self.inner.clock.as_ref(), target)
                    .await?;
                Some(source.accepted_at(&check)?)
            }
            None => None,
        };
        claim_lock(&mut conn, key).await?;
        let mut stored_plan = serde_json::to_value(plan)?;
        let pending = orch_types::new_id();
        if accepted.is_some() {
            // Transaction-local ownership marker, replaced by exact private evidence before commit.
            stored_plan["preparation_pending"] = serde_json::to_value(pending)?;
        }
        let accepted = match accepted {
            Some(source) => {
                let check = source
                    .checkpoint(&mut conn, self.inner.clock.as_ref(), target)
                    .await?;
                let source = source.accepted_at(&check)?;
                check.check(self.inner.clock.as_ref())?;
                Some(source)
            }
            None => None,
        };
        let row:Option<(Id,Json)>=sqlx::query_as(
            "INSERT INTO harnesses(provider_id,agent_id,machine_id,status,start_command_id,after_up_plan,updated_at)
             VALUES($1,$2,$3,'starting',$4,$5,$6)
             ON CONFLICT(provider_id,agent_id,machine_id) DO UPDATE SET
               start_command_id=CASE WHEN harnesses.status='error' THEN EXCLUDED.start_command_id ELSE COALESCE(harnesses.start_command_id,EXCLUDED.start_command_id) END,
               after_up_plan=CASE WHEN harnesses.start_command_id IS NULL OR harnesses.status='error' THEN EXCLUDED.after_up_plan ELSE harnesses.after_up_plan END,
               status='starting',status_detail=NULL,updated_at=EXCLUDED.updated_at
             WHERE harnesses.status<>'online' OR harnesses.start_command_id IS NOT NULL OR harnesses.after_up_plan->>'configuration_hash' IS DISTINCT FROM $7::text
             RETURNING start_command_id,after_up_plan")
            .bind(key.provider).bind(key.agent).bind(key.machine).bind(command).bind(stored_plan)
            .bind(self.inner.clock.now()).bind(configuration).fetch_optional(&mut *conn).await.map_err(orch_db::DbError::from)?;
        let mut result = None;
        if let Some((run, raw)) = row {
            let own = raw.get("preparation_pending") == Some(&serde_json::to_value(pending)?);
            if raw.get("preparation_pending").is_some() && !own {
                return Err(EngineError::unreadable(
                    "native startup has unfinished private source evidence",
                ));
            }
            let mut plan: AttachCommands = serde_json::from_value(raw)?;
            if own {
                let source = accepted.as_ref().ok_or_else(|| {
                    EngineError::unreadable("native startup claim lost its source")
                })?;
                let request = plan.request.as_ref().ok_or_else(|| {
                    EngineError::unreadable("native startup claim lost its request")
                })?;
                let outgoing = Outgoing::new(
                    run,
                    key.machine,
                    SerialKey::Harness {
                        provider_id: key.provider,
                        agent_id: key.agent,
                    },
                    request,
                )?;
                let mut commands = vec![
                    source
                        .evidence(&mut conn, self.inner.clock.as_ref(), target, &outgoing)
                        .await?,
                ];
                for (position, entry) in plan.commands.iter().enumerate() {
                    let position = u32::try_from(position).map_err(|_| {
                        EngineError::unreadable("too many commands after provider attach")
                    })?;
                    let body = attach_command(key, run, position, entry);
                    let id = crate::ids::derived(
                        "unit.after_up",
                        &[run.as_bytes(), &position.to_be_bytes()],
                    );
                    let outgoing =
                        Outgoing::new(id, key.machine, SerialKey::Runtime(key.provider), &body)?;
                    commands.push(
                        source
                            .evidence(&mut conn, self.inner.clock.as_ref(), target, &outgoing)
                            .await?,
                    );
                }
                plan.preparation = Some(preparation::Stored::commands(commands));
                sqlx::query("UPDATE harnesses SET after_up_plan=$5 WHERE provider_id=$1 AND agent_id=$2 AND machine_id=$3 AND start_command_id=$4")
                    .bind(key.provider).bind(key.agent).bind(key.machine).bind(run).bind(serde_json::to_value(&plan)?)
                    .execute(&mut *conn).await.map_err(orch_db::DbError::from)?;
            }
            result = Some((run, plan));
        }
        if let Some(source) = accepted {
            source
                .checkpoint(&mut conn, self.inner.clock.as_ref(), target)
                .await?
                .check(self.inner.clock.as_ref())?;
        }
        conn.commit().await.map_err(orch_db::DbError::from)?;
        Ok(result)
    }

    /// Release only this failed setup claim when no native command at that boundary is open.
    /// A later independently authorized attempt follows the ordinary native error/retry path.
    async fn end_unissued_preparation(
        &self,
        key: HarnessKey,
        run: Id,
        pending: Id,
        error: &EngineError,
    ) -> Result<(), EngineError> {
        if !matches!(error, EngineError::BeforeEffect(_)) {
            return Ok(());
        }
        sqlx::query("UPDATE harnesses SET status='error',status_detail='The setup request ended before its next command.' WHERE provider_id=$1 AND agent_id=$2 AND machine_id=$3 AND start_command_id=$4 AND NOT EXISTS(SELECT 1 FROM commands WHERE id=$5 AND state IN ('queued','sent','accepted'))")
            .bind(key.provider).bind(key.agent).bind(key.machine).bind(run).bind(pending).execute(&mut *self.inner.db.acquire().await?).await.map_err(orch_db::DbError::from)?;
        Ok(())
    }

    /// Directory provider runtimes use the unit command journal after their actual home attaches.
    async fn provider_attach_commands(
        &self,
        key: HarnessKey,
        run: Id,
        plan: &AttachCommands,
    ) -> Result<Result<Option<String>, Outcome>, EngineError> {
        if let Some(reason) = &plan.refusal {
            return Ok(Err(Outcome::Failed(CommandError::new(
                ErrorCode::Unsupported,
                reason,
            ))));
        }
        for (position, entry) in plan.commands.iter().enumerate() {
            let position = u32::try_from(position)
                .map_err(|_| EngineError::unreadable("too many commands after provider attach"))?;
            let body = attach_command(key, run, position, entry);
            let id =
                crate::ids::derived("unit.after_up", &[run.as_bytes(), &position.to_be_bytes()]);
            let sent = Outgoing::new(id, key.machine, SerialKey::Runtime(key.provider), &body)?;
            let sent = match &plan.preparation {
                Some(preparation) => match preparation.command(self, key, sent).await {
                    Ok(sent) => sent,
                    Err(error) => {
                        self.end_unissued_preparation(key, run, id, &error).await?;
                        return Err(error);
                    }
                },
                None => sent,
            };
            let outcome = crate::commands::run(self.inner.commands.as_ref(), sent).await?;
            if let Outcome::Failed(error) = &outcome
                && error
                    .details
                    .as_ref()
                    .and_then(|details| details.get("policy_key"))
                    .and_then(Json::as_str)
                    == Some("environment.after_up")
            {
                return Ok(Ok(Some(crate::jobs::after_up::MACHINE_POLICY_OFF.into())));
            }
            match outcome {
                Outcome::Succeeded(value) => {
                    let result: UnitAfterUpResult = serde_json::from_value(value)?;
                    if result.name != body.name {
                        return Err(EngineError::unreadable(
                            "the provider answered for a different after-start command",
                        ));
                    }
                    crate::jobs::after_up::record_direct(self, &body, Some(&result)).await?;
                    if !result.passed() {
                        return Ok(Err(Outcome::Failed(CommandError::new(
                            ErrorCode::Unsupported,
                            format!(
                                "after-start command {} failed: {}",
                                body.name, result.first_lines
                            ),
                        ))));
                    }
                }
                other => {
                    crate::jobs::after_up::record_direct(self, &body, None).await?;
                    return Ok(Err(other));
                }
            }
        }
        Ok(Ok(plan.notice.clone()))
    }
    /// Whether the harness process is online as far as the database says.
    pub(crate) async fn harness_is_online(&self, key: HarnessKey) -> Result<bool, EngineError> {
        let mut conn = self.inner.db.acquire().await?;
        Ok(sqlx::query_scalar::<_,bool>("SELECT status='online' AND start_command_id IS NULL FROM harnesses WHERE provider_id=$1 AND agent_id=$2 AND machine_id=$3")
            .bind(key.provider).bind(key.agent).bind(key.machine).fetch_optional(&mut *conn).await.map_err(orch_db::DbError::from)?.unwrap_or(false))
    }

    /// Makes sure the harness process is up: `agent.start` where it is not, with the provider's own configuration.
    /// The command is the same for every thread and every turn that needs the
    /// process, and a process that is up answers it with itself.
    pub(crate) async fn ensure_harness(
        &self,
        key: HarnessKey,
        agent: &AgentRow,
        command: Id,
    ) -> Result<Started, EngineError> {
        Box::pin(self.ensure_harness_with_preparation(key, agent, command, None)).await
    }

    /// A thread may withdraw its wait without dropping a process transaction or cancelling the shared start.
    pub(crate) async fn ensure_harness_for_turn(
        &self,
        key: HarnessKey,
        agent: &AgentRow,
        command: Id,
        turn: Id,
    ) -> Result<Option<Started>, EngineError> {
        let cancel = tokio_util::sync::CancellationToken::new();
        lock(&self.inner.start_waits).insert(turn, cancel.clone());
        let current = async {
            let mut conn = self.inner.db.acquire().await?;
            threads::turn(&mut conn, turn).await
        }
        .await;
        match current {
            Ok(Some(row)) if row.state == "starting" && row.interrupted_by.is_none() => {}
            other => {
                lock(&self.inner.start_waits).remove(&turn);
                return match other {
                    Err(error) => Err(error.into()),
                    _ => Ok(None),
                };
            }
        }
        let engine = self.clone();
        let agent = agent.clone();
        let serial = self.harness_serial(key);
        let withdrawn = cancel.clone();
        let starting = tokio::spawn(async move {
            let _held = tokio::select! {
                biased;
                () = withdrawn.cancelled() => return Ok(Started::Up),
                held = serial.lock() => held,
            };
            // From here the process serves every waiter. Finish it even if this turn leaves.
            engine
                .ensure_harness_locked(key, &agent, command, None)
                .await
        });
        let result = tokio::select! {
            biased;
            () = cancel.cancelled() => Ok(None),
            joined = starting => match joined {
                Ok(result) => result.map(Some),
                Err(error) => Err(EngineError::unreadable(format!("the shared process start did not finish: {error}"))),
            },
        };
        lock(&self.inner.start_waits).remove(&turn);
        result
    }

    /// The profile the program is started with: an option that holds back the end of a turn which the profile does not
    /// set takes its default, or less where `[engine] interrupt_force_secs` leaves less (see
    /// [`orch_agent_contract::turn_end_delays`]). A value the profile sets is kept as it is; the profile that sets one
    /// that does not fit is refused when a turn is prepared, not here.
    async fn profile_under_the_bound(&self, agent: &AgentRow) -> Result<Json, EngineError> {
        let mut profile = agent.profile.clone();
        let Some(mut delays) = descriptor_of(agent)?
            .as_ref()
            .and_then(crate::preflight::declared_turn_end_delays)
        else {
            return Ok(profile);
        };
        let mut config = profile.get("config").cloned().unwrap_or(Json::Null);
        let before = config.clone();
        for delay in &mut delays.delays {
            if let Some(buffer) = &mut delay.pending_buffer
                && config
                    .pointer(&buffer.pointer)
                    .and_then(Json::as_u64)
                    .is_none()
            {
                buffer.default_bytes = orch_settings::get::<u64>(
                    &mut *self.inner.db.acquire().await?,
                    orch_settings::Place::System,
                    &buffer.default_setting,
                )
                .await?
                .ok_or_else(|| {
                    EngineError::unreadable(format!(
                        "the native notification buffer setting {} has no default",
                        buffer.default_setting
                    ))
                })?;
            }
            if config
                .pointer(&delay.pointer)
                .and_then(Json::as_u64)
                .is_some()
            {
                continue;
            }
            if let Some(setting) = &delay.default_setting {
                delay.default_ms = orch_settings::get::<u64>(
                    &mut *self.inner.db.acquire().await?,
                    orch_settings::Place::System,
                    setting,
                )
                .await?
                .ok_or_else(|| {
                    EngineError::unreadable(format!(
                        "the native wait setting {setting} has no default"
                    ))
                })?;
            }
        }
        match delays.fit(&mut config, self.inner.config.interrupt_force) {
            Ok(lowered) => {
                for each in lowered {
                    tracing::info!(
                        agent = %agent.id,
                        option = %each.pointer.trim_start_matches('/'),
                        default_ms = each.default_ms,
                        started_with_ms = each.to_ms,
                        interrupt_force_ms = each.bound_ms,
                        "an option of the agent profile that holds back the end of a turn is not set: the program is started with less than its default, because [engine] interrupt_force_secs leaves no more"
                    );
                }
            }
            Err(_) => return Ok(profile),
        }
        if config != before
            && let Some(members) = profile.as_object_mut()
        {
            members.insert("config".to_owned(), config);
        }
        Ok(profile)
    }

    pub(crate) async fn ensure_harness_with_preparation(
        &self,
        key: HarnessKey,
        agent: &AgentRow,
        command: Id,
        preparation: Option<&preparation::Preparation>,
    ) -> Result<Started, EngineError> {
        let serial = self.harness_serial(key);
        let _held = serial.lock().await;
        self.ensure_harness_locked(key, agent, command, preparation)
            .await
    }

    /// Build acquisition has the host tool allowance, separately from the ordinary process start budget.
    pub(crate) async fn harness_start_timeout(
        &self,
        key: HarnessKey,
    ) -> Result<std::time::Duration, EngineError> {
        let mut conn = self.inner.db.acquire().await?;
        let Some(machine) = orch_db::queries::resources::machine(&mut conn, key.machine).await?
        else {
            return Ok(self.inner.config.start_timeout);
        };
        if machine.placement != "connected"
            || machine
                .facts
                .pointer("/build_fetch/supported")
                .and_then(Json::as_bool)
                != Some(true)
            || machine
                .facts
                .get("policy")
                .and_then(|policy| policy.get("agent.programs"))
                .and_then(Json::as_bool)
                != Some(true)
        {
            return Ok(self.inner.config.start_timeout);
        }
        let Some(agent) = resources::agent(&mut conn, key.agent).await? else {
            return Ok(self.inner.config.start_timeout);
        };
        let explicit = machine
            .facts
            .get("policy")
            .and_then(|policy| policy.get("agent.harnesses"))
            .and_then(Json::as_array)
            .is_some_and(|programs| {
                programs.iter().any(|program| {
                    program.get("kind").and_then(Json::as_str) == Some(agent.harness_kind.as_str())
                })
            });
        let needs_binary = machine
            .facts
            .get("adapters")
            .and_then(Json::as_array)
            .and_then(|adapters| {
                adapters.iter().find(|adapter| {
                    adapter.get("kind").and_then(Json::as_str) == Some(agent.harness_kind.as_str())
                })
            })
            .and_then(|adapter| adapter.get("needs_binary"))
            .and_then(Json::as_bool)
            != Some(false);
        if explicit || !needs_binary {
            return Ok(self.inner.config.start_timeout);
        }
        let seconds: u64 = orch_settings::get(
            &mut conn,
            orch_settings::Place::Provider(key.provider),
            orch_settings_contract::registry::keys::AGENTS_HARNESS_FETCH_TIMEOUT_SECS,
        )
        .await?
        .ok_or_else(|| EngineError::unreadable("the program download timeout is unset"))?;
        self.inner
            .config
            .start_timeout
            .checked_add(std::time::Duration::from_secs(seconds))
            .ok_or_else(|| {
                EngineError::unreadable(
                    "the program download timeout exceeds the duration representation",
                )
            })
    }

    /// Resolve the same named, checked catalogue build used by a host, without choosing a machine or a path.
    async fn harness_build(
        &self,
        key: HarnessKey,
        agent: &AgentRow,
    ) -> Result<Option<orch_link_contract::commands::NodeToolEnsure>, EngineError> {
        let mut conn = self.inner.db.acquire().await?;
        let Some(machine) = orch_db::queries::resources::machine(&mut conn, key.machine).await?
        else {
            return Ok(None);
        };
        let facts = &machine.facts;
        let policy = facts.get("policy");
        let installed = policy
            .and_then(|policy| policy.get("agent.harnesses"))
            .and_then(Json::as_array)
            .is_some_and(|programs| {
                programs.iter().any(|program| {
                    program.get("kind").and_then(Json::as_str) == Some(agent.harness_kind.as_str())
                })
            });
        let needs_binary = facts
            .get("adapters")
            .and_then(Json::as_array)
            .and_then(|adapters| {
                adapters.iter().find(|adapter| {
                    adapter.get("kind").and_then(Json::as_str) == Some(agent.harness_kind.as_str())
                })
            })
            .and_then(|adapter| adapter.get("needs_binary"))
            .and_then(Json::as_bool)
            != Some(false);
        if machine.placement != "connected"
            || installed
            || !needs_binary
            || facts
                .pointer("/build_fetch/supported")
                .and_then(Json::as_bool)
                != Some(true)
            || policy
                .and_then(|policy| policy.get("agent.programs"))
                .and_then(Json::as_bool)
                != Some(true)
        {
            return Ok(None);
        }
        let Some(services) = self.host_services() else {
            return Ok(None);
        };
        let request = crate::hosting::HarnessRequest {
            kind: agent.harness_kind.clone(),
            version: agent
                .profile
                .get("harness_version")
                .and_then(Json::as_str)
                .map(str::to_owned),
            newest: None,
        };
        let versions: Option<Json> = orch_settings::get(
            &mut conn,
            orch_settings::Place::Provider(key.provider),
            orch_settings_contract::registry::keys::AGENTS_HARNESS_VERSIONS,
        )
        .await?;
        let requests: Vec<_> = crate::hosting::with_place_versions(
            std::collections::BTreeSet::from([request]),
            versions.as_ref(),
        )
        .into_iter()
        .collect();
        let builds = services
            .requested_tools(
                &mut conn,
                &machine.platform_os,
                &machine.platform_arch,
                &requests,
            )
            .await
            .map_err(EngineError::unreadable)?;
        Ok(builds
            .into_iter()
            .find(|build| build.name == agent.harness_kind)
            .map(|build| orch_link_contract::commands::NodeToolEnsure {
                job_id: None,
                name: build.name,
                version: build.version,
                url: build.url,
                sha256: build.sha256,
            }))
    }

    /// The caller owns the harness serial lock for all process effects and database transactions.
    async fn ensure_harness_locked(
        &self,
        key: HarnessKey,
        agent: &AgentRow,
        command: Id,
        preparation: Option<&preparation::Preparation>,
    ) -> Result<Started, EngineError> {
        if let Some(source) = preparation {
            source
                .check_selection(self, preparation::Target::Harness(key))
                .await?;
        }
        let was_ready = self.harness_is_online(key).await?;
        if was_ready
            && let Some(pin) = agent.profile.get("harness_version").and_then(Json::as_str)
            && let Some(reported) = resources::harness(
                &mut *self.inner.db.acquire().await?,
                key.provider,
                key.agent,
                key.machine,
            )
            .await?
            && let Some(version) = reported.harness_version
            && version != pin
        {
            return Ok(Started::Failed(Outcome::Failed(CommandError::new(
                ErrorCode::Unsupported,
                format!("{} {} is running, but this profile requires {}. Update the runtime or choose a matching profile", agent.harness_kind, version, pin),
            ).retryable())));
        }
        let home = None;
        let (provider_kind, provider_config) =
            provider_start_options(&mut *self.inner.db.acquire().await?, key.provider).await?;
        let mut runtime = crate::provider_runtime::harness_variables(
            &mut *self.inner.db.acquire().await?,
            key.provider,
            key.agent,
            key.machine,
        )
        .await?;
        if let Some(build) = self.harness_build(key, agent).await? {
            runtime.get_or_insert_with(Default::default).build = Some(build);
        }
        let body = AgentStart {
            provider_id: key.provider,
            provider_kind,
            agent_id: key.agent,
            harness_kind: agent.harness_kind.clone(),
            profile: serde_json::from_value(self.profile_under_the_bound(agent).await?)?,
            home,
            provider_config,
            runtime,
        };
        let wanted = orch_types::Hash::of(&serde_json::to_vec(&body)?).to_string();
        let prior_configuration=sqlx::query_scalar::<_,Option<String>>("SELECT after_up_plan->>'configuration_hash' FROM harnesses WHERE provider_id=$1 AND agent_id=$2 AND machine_id=$3 AND start_command_id IS NULL")
            .bind(key.provider).bind(key.agent).bind(key.machine)
            .fetch_optional(&mut *self.inner.db.acquire().await?).await.map_err(orch_db::DbError::from)?.flatten();
        let configured = was_ready && prior_configuration.as_deref() == Some(wanted.as_str());
        eprintln!("DIAG ensure_harness key={key:?} was_ready={was_ready} configured={configured} prior={prior_configuration:?}");
        if configured {
            return Ok(Started::Up);
        }
        if was_ready
            && crate::background_wake::live_harness_thread(
                &mut *self.inner.db.acquire().await?,
                key.provider,
                key.agent,
                Some(key.machine),
            )
            .await?
            .is_some()
        {
            return Ok(Started::Up);
        }
        let mut proposed = self.provider_attach_plan(key).await?;
        proposed.request = Some(body.clone());
        proposed.ready_before_start = was_ready || prior_configuration.is_some();
        let Some((command, plan)) = self
            .begin_harness(key, command, &proposed, &wanted, preparation)
            .await?
        else {
            return Ok(Started::Up);
        };
        let frozen = plan.request.is_some();
        let body = plan.request.clone().unwrap_or(body);
        let configuration = orch_types::Hash::of(&serde_json::to_vec(&body)?);
        let mut outgoing = Outgoing::new(
            command,
            key.machine,
            SerialKey::Harness {
                provider_id: key.provider,
                agent_id: key.agent,
            },
            &body,
        )?;
        if body
            .runtime
            .as_ref()
            .is_some_and(|runtime| runtime.build.is_some())
        {
            let allowance = chrono::Duration::from_std(self.harness_start_timeout(key).await?)
                .map_err(EngineError::unreadable)?;
            let deadline = self
                .inner
                .clock
                .now()
                .checked_add_signed(allowance)
                .ok_or_else(|| {
                    EngineError::unreadable(
                        "the program download deadline exceeds the time representation",
                    )
                })?;
            outgoing.deadline = Some(orch_types::Time::new(deadline));
        }
        let outgoing = match &plan.preparation {
            Some(preparation) => match preparation.command(self, key, outgoing).await {
                Ok(outgoing) => outgoing,
                Err(error) => {
                    self.end_unissued_preparation(key, command, command, &error)
                        .await?;
                    return Err(error);
                }
            },
            None => outgoing,
        };
        let outcome = crate::commands::run(self.inner.commands.as_ref(), outgoing).await?;
        let Outcome::Succeeded(result) = outcome else {
            let mut conn = self.inner.db.acquire().await?;
            sqlx::query("UPDATE harnesses SET status='error',status_detail='The harness could not start.' WHERE provider_id=$1 AND agent_id=$2 AND machine_id=$3 AND start_command_id=$4")
                .bind(key.provider).bind(key.agent).bind(key.machine).bind(command).execute(&mut *conn).await.map_err(orch_db::DbError::from)?;
            return Ok(Started::Failed(outcome));
        };
        let result: AgentStartResult = serde_json::from_value(result)?;
        // A profile excludes every other version, including an already installed program.
        if let Some(pin) = agent.profile.get("harness_version").and_then(Json::as_str)
            && pin != result.harness_version
        {
            let detail = format!(
                "{} {} is running, but this profile requires {}. Update the runtime or choose a matching profile",
                agent.harness_kind, result.harness_version, pin
            );
            let mut tx = self.inner.db.begin().await?;
            let refusal = serde_json::json!({"actual": &result.harness_version, "required": pin, "detail": &detail});
            let cleared = sqlx::query("UPDATE harnesses SET start_command_id=NULL,after_up_plan=jsonb_build_object('version_pin_refusal',$5::jsonb) WHERE provider_id=$1 AND agent_id=$2 AND machine_id=$3 AND start_command_id=$4")
                .bind(key.provider).bind(key.agent).bind(key.machine).bind(command).bind(&refusal).execute(&mut *tx).await.map_err(orch_db::DbError::from)?.rows_affected()>0;
            let mut waiting = Vec::new();
            if cleared {
                resources::set_harness_status(
                    &mut tx,
                    key.provider,
                    key.agent,
                    key.machine,
                    &resources::HarnessReport {
                        home: None,
                        status: "error",
                        detail: Some(&detail),
                        version: Some(&result.harness_version),
                        sessions_open: 0,
                    },
                    self.inner.clock.now(),
                )
                .await?;
                // The report remains useful even though this profile excludes its build.
                let descriptor = crate::hosting::with_build_limits(
                    &mut tx,
                    serde_json::to_value(&result.descriptor)?,
                )
                .await?;
                resources::set_harness_descriptor(
                    &mut tx,
                    key.provider,
                    key.agent,
                    key.machine,
                    &descriptor,
                    self.inner.clock.now(),
                )
                .await?;
                waiting = orch_db::queries::threads::blocked_threads_of_provider(
                    &mut tx,
                    key.provider,
                    Some(key.agent),
                )
                .await?;
            }
            tx.commit().await.map_err(orch_db::DbError::from)?;
            for thread in waiting {
                self.wake(thread);
            }
            // Keep the input queued; the new report makes the next preflight name the missing build.
            return Ok(Started::Failed(Outcome::Failed(
                CommandError::new(ErrorCode::Unsupported, detail).retryable(),
            )));
        }
        let commands = if result.reused && plan.ready_before_start {
            Ok(plan.notice.clone())
        } else {
            self.provider_attach_commands(key, command, &plan).await?
        };
        let notice = match commands {
            Ok(notice) => notice,
            Err(outcome) => {
                let detail = format!("provider commands after attach did not finish: {outcome:?}");
                let mut conn = self.inner.db.acquire().await?;
                resources::set_harness_status(
                    &mut conn,
                    key.provider,
                    key.agent,
                    key.machine,
                    &resources::HarnessReport {
                        home: None,
                        status: "error",
                        detail: Some(&detail),
                        version: Some(&result.harness_version),
                        sessions_open: 0,
                    },
                    self.inner.clock.now(),
                )
                .await?;
                return Ok(Started::Failed(outcome));
            }
        };
        let notice = orch_agent_contract::facts::build_detail(
            agent.profile.get("harness_version").and_then(Json::as_str),
            &result.harness_version,
            notice,
        );
        let now = self.inner.clock.now();
        let mut tx = self.inner.db.begin().await?;
        let cleared=sqlx::query("UPDATE harnesses SET start_command_id=NULL,home=COALESCE(NULLIF(home,'null'::jsonb),$6),after_up_plan=jsonb_build_object('configuration_hash',$5::text) WHERE provider_id=$1 AND agent_id=$2 AND machine_id=$3 AND start_command_id=$4")
            .bind(key.provider).bind(key.agent).bind(key.machine).bind(command).bind(frozen.then(||configuration.to_string())).bind(serde_json::to_value(&result.home)?)
            .execute(&mut *tx).await.map_err(orch_db::DbError::from)?.rows_affected()>0;
        if !cleared {
            let online = resources::harness(&mut tx, key.provider, key.agent, key.machine)
                .await?
                .is_some_and(|row| row.status == ONLINE);
            return if online {
                Ok(Started::Up)
            } else {
                Err(EngineError::unreadable(
                    "a newer harness start replaced this run",
                ))
            };
        }
        resources::set_harness_status(
            &mut tx,
            key.provider,
            key.agent,
            key.machine,
            &resources::HarnessReport {
                home: None,
                status: ONLINE,
                detail: notice.as_deref(),
                version: Some(&result.harness_version),
                sessions_open: 0,
            },
            now,
        )
        .await?;
        let descriptor =
            crate::hosting::with_build_limits(&mut tx, serde_json::to_value(&result.descriptor)?)
                .await?;
        resources::set_harness_descriptor(
            &mut tx,
            key.provider,
            key.agent,
            key.machine,
            &descriptor,
            now,
        )
        .await?;
        let waiting = orch_db::queries::threads::blocked_threads_of_provider(
            &mut tx,
            key.provider,
            Some(key.agent),
        )
        .await?;
        tx.commit().await.map_err(orch_db::DbError::from)?;
        for thread in waiting {
            self.wake(thread);
        }
        lock(&self.inner.sessions).restarted(key);
        Ok(Started::Up)
    }

    /// `harness.status`: the state of a harness process, as it reports it.
    /// A process that comes up frees the threads that were blocked for want
    /// of it; one that goes away loses the sessions it held.
    pub(crate) async fn apply_harness_status(
        &self,
        unit: &mut Unit<'_>,
        machine: Id,
        provider: Id,
        agent: Id,
        status: &HarnessStatus,
    ) -> Result<(), EngineError> {
        let key = HarnessKey {
            provider,
            agent,
            machine,
        };
        let sessions_open = i32::try_from(status.sessions_open).unwrap_or(i32::MAX);
        let now = unit.now();
        let pending:Option<(String,Option<Id>,Option<String>)>=sqlx::query_as("SELECT status,start_command_id,status_detail FROM harnesses WHERE provider_id=$1 AND agent_id=$2 AND machine_id=$3 FOR UPDATE")
            .bind(provider).bind(agent).bind(machine).fetch_optional(&mut *unit.conn).await.map_err(orch_db::DbError::from)?;
        if status.status == "starting" && pending.as_ref().is_some_and(|(_, run, _)| run.is_none())
        {
            // A supervised process restart has a new after-start phase. A mere link reconnect
            // reports presence/offline instead and keeps the completed configuration record.
            sqlx::query("UPDATE harnesses SET after_up_plan='{}' WHERE provider_id=$1 AND agent_id=$2 AND machine_id=$3")
                .bind(provider).bind(agent).bind(machine).execute(&mut *unit.conn).await.map_err(orch_db::DbError::from)?;
        }
        // Online means the process exists; readiness also requires the frozen after-start plan.
        // A supervised restart reports Starting first and must pass the same start machinery again.
        let effective = if status.status == ONLINE {
            match pending.as_ref() {
                Some((previous, Some(_), _)) if previous == "error" => "error",
                Some((_, Some(_), _)) => "starting",
                Some((previous, None, _)) if previous == "starting" => "starting",
                _ => ONLINE,
            }
        } else {
            status.status.as_str()
        };
        let detail = if effective == "error" && status.status == ONLINE {
            pending
                .as_ref()
                .and_then(|(_, _, detail)| detail.as_deref())
                .or(status.detail.as_deref())
        } else {
            status.detail.as_deref()
        };
        let home = status.home.as_ref().map(serde_json::to_value).transpose()?;
        let before = resources::set_harness_status(
            &mut *unit.conn,
            provider,
            agent,
            machine,
            &resources::HarnessReport {
                home: home.as_ref(),
                status: effective,
                detail,
                version: status.harness_version.as_deref(),
                sessions_open,
            },
            now,
        )
        .await?;
        let detail_changed = pending
            .as_ref()
            .and_then(|(_, _, detail)| detail.as_deref())
            != detail;
        if before.as_deref() != Some(effective) || detail_changed {
            crate::audit_facts::harness_status(
                unit,
                provider,
                agent,
                machine,
                before.as_deref(),
                effective,
                detail_changed,
            )
            .await?;
        }
        if status.status == "error" {
            sqlx::query("UPDATE harnesses SET last_error_at=$4,last_error_detail=$5 WHERE provider_id=$1 AND agent_id=$2 AND machine_id=$3")
                .bind(provider).bind(agent).bind(machine).bind(now).bind(status.detail.as_deref())
                .execute(&mut *unit.conn).await.map_err(orch_db::DbError::from)?;
        }
        if effective != ONLINE {
            lock(&self.inner.sessions).restarted(key);
        }
        if matches!(status.status.as_str(), "stopped" | "error")
            || status.status == "offline" && status.sessions_open == 0
        {
            let sources: Vec<(Id, Id)> = sqlx::query_as(
                r#"SELECT DISTINCT i.thread_id,i.segment_id FROM items i
                JOIN segments s ON s.id=i.segment_id WHERE s.provider_id=$1 AND s.agent_id=$2
                AND s.machine_id=$3 AND i.kind='tool_call'
                AND (i.payload @? '$.background_tasks.*.task.state ? (@ == "running")'
                  OR i.payload @? '$.background_tasks.*.awaiting_native_wake ? (@ == true)')"#,
            )
            .bind(provider)
            .bind(agent)
            .bind(machine)
            .fetch_all(&mut *unit.conn)
            .await
            .map_err(orch_db::DbError::from)?;
            for (thread, segment) in sources {
                crate::background_wake::lost(unit, thread, segment).await?;
            }
        }
        if status.status == ONLINE && before.as_deref() != Some(ONLINE) {
            for thread in orch_db::queries::threads::blocked_threads_of_provider(
                &mut *unit.conn,
                provider,
                Some(agent),
            )
            .await?
            {
                unit.wake(thread);
            }
        }
        Ok(())
    }

    /// `harness.descriptor`: what the adapter declares about its harness.
    pub(crate) async fn apply_harness_descriptor(
        &self,
        unit: &mut Unit<'_>,
        machine: Id,
        provider: Id,
        agent: Id,
        descriptor: &Json,
    ) -> Result<(), EngineError> {
        let now = unit.now();
        let descriptor =
            crate::hosting::with_build_limits(&mut *unit.conn, descriptor.clone()).await?;
        resources::set_harness_descriptor(
            &mut *unit.conn,
            provider,
            agent,
            machine,
            &descriptor,
            now,
        )
        .await?;
        Ok(())
    }
}

/// The build's current proof with the profile's permitted overrides, for an act being planned now.
pub async fn current_descriptor(
    conn: &mut orch_db::Conn,
    agent: &AgentRow,
) -> Result<Option<AgentDescriptor>, EngineError> {
    let mut limited = agent.clone();
    if limited
        .descriptor
        .as_object()
        .is_some_and(|members| !members.is_empty())
    {
        limited.descriptor["kind"] = Json::String(agent.harness_kind.clone());
        if let Some(version) = agent.profile.get("harness_version").and_then(Json::as_str) {
            limited.descriptor["harness"]["version"] = Json::String(version.to_owned());
        }
    }
    limited.descriptor = crate::hosting::with_build_limits(conn, limited.descriptor).await?;
    let mut descriptor = descriptor_of(&limited)?;
    if let Some(descriptor) = &mut descriptor {
        descriptor.kind.clone_from(&agent.harness_kind);
        if let Some(version) = limited
            .descriptor
            .pointer("/harness/version")
            .and_then(Json::as_str)
        {
            descriptor.harness.version = version.to_owned();
        }
    }
    Ok(descriptor)
}

/// What bringing a harness process up anew came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Restarted {
    /// It was stopped where it ran and started again, on this many machines.
    Done(usize),
    /// There is no such provider or profile.
    Gone,
    /// The provider has no machine to run on and no process of the harness is known.
    NoMachine,
    /// No machine it runs on is there.
    Offline,
    /// A machine could not start it again, with this.
    Failed(String),
}

/// What listing the conversations a harness holds came to.
#[derive(Debug, Clone, PartialEq)]
pub enum Discovered {
    /// The conversations, as the adapter lists them.
    Sessions(Vec<Json>),
    /// The harness cannot list them.
    Unsupported,
    /// There is no such provider or profile.
    Gone,
    /// The provider has no machine to run on and no process of the harness is known.
    NoMachine,
    /// The machine it runs on is not there.
    Offline,
    /// The machine could not do it, with this.
    Failed(String),
}

impl Engine {
    /// The machines a harness of `agent` for `provider` is, or would be, run on first: those that hold a
    /// process of it, the one heard of last first, then the profile's declared machine and the
    /// provider's runtime. Credential custody is independent of where an agent process runs.
    async fn harness_places(
        &self,
        provider: &ProviderRow,
        agent: Id,
    ) -> Result<Vec<Id>, EngineError> {
        places_on(&mut *self.inner.db.acquire().await?, provider, agent).await
    }

    /// Brings the harness process of a profile for a provider up anew, on every machine that holds one:
    /// stopped there, forgotten as far as the sessions it held go (the next turn opens each again), and
    /// started; so that what it declares is learned again. Where none is known it is started where the
    /// provider runs.
    pub async fn restart_harness(&self, provider: Id, agent: Id) -> Result<Restarted, EngineError> {
        let mut conn = self.inner.db.acquire().await?;
        if let Some(thread) =
            crate::background_wake::live_harness_thread(&mut conn, provider, agent, None).await?
        {
            return Err(EngineError::BackgroundRunning(thread));
        }
        let Some(keeper) = resources::provider(&mut conn, provider)
            .await?
            .filter(|row| row.deleted_at.is_none())
        else {
            return Ok(Restarted::Gone);
        };
        let Some(profile) = resources::agent(&mut conn, agent)
            .await?
            .filter(|row| row.deleted_at.is_none())
        else {
            return Ok(Restarted::Gone);
        };
        drop(conn);
        let places = self.harness_places(&keeper, agent).await?;
        if places.is_empty() {
            return Ok(Restarted::NoMachine);
        }
        let mut done = 0;
        for machine in places {
            let mut conn = self.inner.db.acquire().await?;
            let place = resources::machine_place(&mut conn, machine)
                .await?
                .filter(|place| {
                    place.deleted_at.is_none() && place.status == "active" && place.online
                });
            drop(conn);
            let Some(_) = place else {
                continue;
            };
            let key = HarnessKey {
                provider,
                agent,
                machine,
            };
            let stop = Outgoing::new(
                orch_types::new_id(),
                machine,
                SerialKey::Harness {
                    provider_id: provider,
                    agent_id: agent,
                },
                &AgentStop {
                    provider_id: provider,
                    agent_id: agent,
                    logout: None,
                },
            )?;
            // A process that is not there to be stopped is no obstacle to starting one.
            let _ = tokio::time::timeout(
                self.inner.config.start_timeout,
                crate::commands::run(self.inner.commands.as_ref(), stop),
            )
            .await;
            let mut tx = self.inner.db.begin().await?;
            resources::set_harness_status(
                &mut tx,
                provider,
                agent,
                machine,
                &resources::HarnessReport {
                    home: None,
                    status: OFFLINE,
                    detail: None,
                    version: None,
                    sessions_open: 0,
                },
                self.inner.clock.now(),
            )
            .await?;
            tx.commit().await.map_err(orch_db::DbError::from)?;
            lock(&self.inner.sessions).restarted(key);
            let command = orch_types::new_id();
            let started = tokio::time::timeout(
                self.harness_start_timeout(key).await?,
                self.ensure_harness(key, &profile, command),
            )
            .await;
            match started {
                Err(_elapsed) => {
                    self.inner.commands.cancel(command).await?;
                    return Ok(Restarted::Failed(
                        "the harness did not start in time".to_owned(),
                    ));
                }
                Ok(Err(error)) => return Err(error),
                Ok(Ok(Started::Up)) => done += 1,
                Ok(Ok(Started::Failed(outcome))) => {
                    return Ok(Restarted::Failed(crate::provider_setup::failure_text(
                        &outcome,
                    )));
                }
            }
        }
        Ok(if done == 0 {
            Restarted::Offline
        } else {
            Restarted::Done(done)
        })
    }

    /// Stops the harness process of a profile for a provider wherever it runs, as far as its machine
    /// answers: for a harness that was started to look at a login that was not kept. Nothing is wrong if
    /// none runs.
    pub async fn stop_harness(&self, provider: Id, agent: Id) -> Result<(), EngineError> {
        self.stop_harness_at(provider, agent, None).await
    }

    /// Stops only the selected runtime; an independent credential keeper keeps its native process.
    pub(crate) async fn stop_harness_at(
        &self,
        provider: Id,
        agent: Id,
        machine: Option<Id>,
    ) -> Result<(), EngineError> {
        let mut conn = self.inner.db.acquire().await?;
        let rows = resources_binding::harness_rows(&mut conn, provider, agent).await?;
        drop(conn);
        for row in rows
            .into_iter()
            .filter(|row| machine.is_none_or(|machine| row.machine_id == machine))
        {
            let key = HarnessKey {
                provider,
                agent,
                machine: row.machine_id,
            };
            let stop = Outgoing::new(
                orch_types::new_id(),
                row.machine_id,
                SerialKey::Harness {
                    provider_id: provider,
                    agent_id: agent,
                },
                &AgentStop {
                    provider_id: provider,
                    agent_id: agent,
                    logout: None,
                },
            )?;
            let stopped = tokio::time::timeout(
                self.inner.config.start_timeout,
                crate::commands::run(self.inner.commands.as_ref(), stop),
            )
            .await;
            if machine.is_some() {
                if !matches!(stopped, Ok(Ok(Outcome::Succeeded(_)))) {
                    return Err(EngineError::unreadable(
                        "the runtime's machine did not confirm stopping its harness",
                    ));
                }
                let mut conn = self.inner.db.acquire().await?;
                resources::set_harness_status(
                    &mut conn,
                    provider,
                    agent,
                    row.machine_id,
                    &resources::HarnessReport {
                        home: None,
                        status: OFFLINE,
                        detail: None,
                        version: None,
                        sessions_open: 0,
                    },
                    self.inner.clock.now(),
                )
                .await?;
            }
            lock(&self.inner.sessions).restarted(key);
        }
        Ok(())
    }

    /// Asks the harness of a profile for a provider which conversations it holds: where the adapter
    /// declares that it can say, on the machine that has a process of it (else where the provider runs,
    /// where it is started first).
    pub async fn discover_sessions(
        &self,
        provider: Id,
        agent: Id,
    ) -> Result<Discovered, EngineError> {
        self.discover_sessions_with_preparation(provider, agent, None)
            .await
    }

    pub(crate) async fn discover_sessions_with_preparation(
        &self,
        provider: Id,
        agent: Id,
        preparation: Option<&crate::adoption::operation::Preparation>,
    ) -> Result<Discovered, EngineError> {
        self.discover_sessions_observed(provider, agent, preparation)
            .await
            .map(|(outcome, _)| outcome)
    }

    /// The exact machine that supplied the observation, retained for its later native history read.
    pub(crate) async fn discover_sessions_observed(
        &self,
        provider: Id,
        agent: Id,
        preparation: Option<&crate::adoption::operation::Preparation>,
    ) -> Result<(Discovered, Option<Id>), EngineError> {
        let mut conn = self.inner.db.acquire().await?;
        let Some(keeper) = resources::provider(&mut conn, provider)
            .await?
            .filter(|row| row.deleted_at.is_none())
        else {
            return Ok((Discovered::Gone, None));
        };
        let Some(profile) = resources::agent(&mut conn, agent)
            .await?
            .filter(|row| row.deleted_at.is_none())
        else {
            return Ok((Discovered::Gone, None));
        };
        drop(conn);
        if descriptor_of(&profile)?
            .is_some_and(|descriptor| !descriptor.capabilities.discover_sessions)
        {
            return Ok((Discovered::Unsupported, None));
        }
        let places = self.harness_places(&keeper, agent).await?;
        let has_places = !places.is_empty();
        let mut found = None;
        for machine in places {
            let mut conn = self.inner.db.acquire().await?;
            let place = resources::machine_place(&mut conn, machine)
                .await?
                .filter(|place| {
                    place.deleted_at.is_none() && place.status == "active" && place.online
                });
            drop(conn);
            if let Some(place) = place {
                found = Some((machine, place));
                break;
            }
        }
        let Some((machine, _)) = found else {
            return Ok((
                if has_places {
                    Discovered::Offline
                } else {
                    Discovered::NoMachine
                },
                None,
            ));
        };
        let key = HarnessKey {
            provider,
            agent,
            machine,
        };
        let startup = preparation.cloned().map(preparation::Preparation::new);
        let command = orch_types::new_id();
        let started = tokio::time::timeout(
            self.harness_start_timeout(key).await?,
            self.ensure_harness_with_preparation(key, &profile, command, startup.as_ref()),
        )
        .await;
        match started {
            Err(_elapsed) => {
                self.inner.commands.cancel(command).await?;
                return Ok((
                    Discovered::Failed("the harness did not start in time".to_owned()),
                    Some(machine),
                ));
            }
            Ok(Err(error)) => return Err(error),
            Ok(Ok(Started::Up)) => {}
            Ok(Ok(Started::Failed(outcome))) => {
                return Ok((
                    Discovered::Failed(crate::provider_setup::failure_text(&outcome)),
                    Some(machine),
                ));
            }
        }
        // What the harness declared by starting is what says whether it can list its conversations.
        let mut conn = self.inner.db.acquire().await?;
        let profile = resources::agent(&mut conn, agent).await?.unwrap_or(profile);
        drop(conn);
        let can = descriptor_of(&profile)?
            .is_some_and(|descriptor| descriptor.capabilities.discover_sessions);
        if !can {
            return Ok((Discovered::Unsupported, Some(machine)));
        }
        let asked = orch_types::new_id();
        let command = Outgoing::new(
            asked,
            machine,
            SerialKey::Harness {
                provider_id: provider,
                agent_id: agent,
            },
            &AgentDiscoverSessions {
                provider_id: provider,
                agent_id: agent,
            },
        )?;
        let command = match preparation {
            Some(preparation) => preparation.command(self, key, command).await?,
            None => command,
        };
        let outcome = tokio::time::timeout(
            self.inner.config.start_timeout,
            crate::commands::run(self.inner.commands.as_ref(), command),
        )
        .await;
        let outcome = match outcome {
            Err(_elapsed) => {
                self.inner.commands.cancel(asked).await?;
                Ok(Discovered::Failed(
                    "the machine did not answer in time".to_owned(),
                ))
            }
            Ok(answered) => match answered? {
                Outcome::Succeeded(result) => {
                    let result: AgentDiscoverSessionsResult = serde_json::from_value(result)?;
                    Ok(Discovered::Sessions(
                        result
                            .sessions
                            .into_iter()
                            .map(serde_json::to_value)
                            .collect::<Result<_, _>>()?,
                    ))
                }
                other => Ok(Discovered::Failed(crate::provider_setup::failure_text(
                    &other,
                ))),
            },
        };
        outcome.map(|outcome| (outcome, Some(machine)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orch_types::new_id;

    fn key(machine: Id) -> HarnessKey {
        HarnessKey {
            provider: new_id(),
            agent: new_id(),
            machine,
        }
    }

    #[test]
    fn a_session_is_known_open_only_in_the_process_that_opened_it() {
        let (segment, machine) = (new_id(), new_id());
        let (first, second) = (key(machine), key(machine));
        let mut sessions = OpenSessions::default();
        sessions.opened(segment, new_id(), first);
        assert!(sessions.is_open(segment, first));
        assert!(!sessions.is_open(segment, second));
        sessions.restarted(first);
        assert!(
            !sessions.is_open(segment, first),
            "a restarted process holds none"
        );
    }

    #[test]
    fn captured_setup_keeps_its_comparison_without_claiming_the_conversation_is_open()
    -> serde_json::Result<()> {
        let process = key(new_id());
        let segment = new_id();
        let configuration = SessionConfiguration {
            cwd: "/workspace/retained".into(),
            prompt_cache_ttl: None,
            background_wake: true,
            output_capture_bytes: 67_108_864,
            web_action_wait_secs: 120,
            image_generation: None,
            native_configuration: Default::default(),
            model_details: None,
            restart_sensitive: None,
            memory: None,
            executor_version: None,
            workspace_configuration: None,
        };
        let mcp = McpRevision::of(b"accepted external tools");
        let tools = OrchToolsRevision::of(&serde_json::json!({"tools":[]}));
        let skills = orch_types::Hash::of(b"accepted skills");
        let limits = orch_agent_contract::session::SubagentLimits::default();
        let hints = SessionHints::of(
            new_id(),
            process,
            "accepted instructions",
            limits,
            mcp,
            tools,
            skills,
        );
        let mut sessions = OpenSessions::default();
        sessions.restore_setup(segment, hints, serde_json::to_value(&configuration)?);
        assert!(sessions.configuration_known(segment));
        assert!(!sessions.configuration_changed(segment, &configuration));
        assert!(!sessions.instructions_changed(segment, "accepted instructions"));
        assert!(!sessions.subagent_limits_changed(segment, limits));
        assert!(!sessions.mcp_changed(segment, mcp));
        assert!(!sessions.orch_tools_changed(segment, tools));
        assert!(!sessions.skills_changed(segment, &skills));
        assert!(!sessions.is_open(segment, process));
        assert!(sessions.of_provider(process.provider).is_empty());
        let edited = SessionConfiguration {
            background_wake: false,
            ..configuration
        };
        assert!(sessions.configuration_changed(segment, &edited));
        sessions.closed(segment);
        assert!(!sessions.configuration_known(segment));
        assert!(!sessions.is_open(segment, process));
        Ok(())
    }

    #[test]
    fn the_models_own_window_is_no_choice_and_reopens_no_session() {
        // A thread's first turn goes without the window; the harness reports it, and from the second turn it goes
        // beside the parameters. Only what somebody chose is compared.
        let first = serde_json::json!({"webfetch_preflight":"auto"});
        let second = serde_json::json!({"context_window":1_000_000,"webfetch_preflight":"auto"});
        assert_eq!(chosen_params(&first), chosen_params(&second));
        let chosen = serde_json::json!({"context":1_000_000,"context_window":200_000,"webfetch_preflight":"auto"});
        assert_eq!(
            chosen_params(&chosen),
            serde_json::json!({"context":1_000_000,"webfetch_preflight":"auto"})
        );
        assert_ne!(
            chosen_params(&chosen),
            chosen_params(&second),
            "a chosen context is a choice"
        );
        assert_eq!(chosen_params(&Json::Null), Json::Null);
    }

    #[test]
    fn accepted_session_configuration_expires_with_the_actual_process_or_lane() {
        let machine = new_id();
        let process = key(machine);
        let segment = new_id();
        let thread = new_id();
        let configuration = SessionConfiguration {
            cwd: "/workspace/child".into(),
            prompt_cache_ttl: None,
            background_wake: true,
            output_capture_bytes: 67_108_864,
            web_action_wait_secs: 120,
            image_generation: None,
            native_configuration: Default::default(),
            model_details: None,
            restart_sensitive: None,
            memory: None,
            executor_version: None,
            workspace_configuration: None,
        };
        let mut sessions = OpenSessions::default();
        sessions.opened(segment, thread, process);
        assert!(
            sessions.configuration_changed(segment, &configuration),
            "an opened event does not acknowledge configuration bytes"
        );
        sessions.configuration_accepted(segment, configuration.clone());
        assert!(!sessions.configuration_changed(segment, &configuration));
        for (answer, files) in [
            (
                orch_link_contract::commands::ConfigTrust::Trust,
                "first-files",
            ),
            (
                orch_link_contract::commands::ConfigTrust::KeepOut,
                "first-files",
            ),
            (
                orch_link_contract::commands::ConfigTrust::KeepOut,
                "changed-files",
            ),
        ] {
            let trust = SessionConfiguration {
                workspace_configuration: Some(
                    orch_link_contract::commands::WorkspaceConfiguration {
                        answer,
                        files: files.to_owned(),
                    },
                ),
                ..configuration.clone()
            };
            assert!(
                sessions.configuration_changed(segment, &trust),
                "a first answer, changed answer or new file revision reaches the session"
            );
            sessions.configuration_accepted(segment, trust.clone());
            assert!(!sessions.configuration_changed(segment, &trust));
        }
        sessions.configuration_accepted(segment, configuration.clone());

        let details = SessionConfiguration {
            model_details: Some(
                serde_json::json!({"model":"current","parameters":{"context_window":40_000}}),
            ),
            ..configuration.clone()
        };
        assert!(sessions.configuration_changed(segment, &details));
        sessions.configuration_accepted(segment, details.clone());
        assert!(!sessions.configuration_changed(segment, &details));
        let next_model = SessionConfiguration {
            model_details: Some(
                serde_json::json!({"model":"next","parameters":{"context_window":40_000}}),
            ),
            ..details
        };
        assert!(sessions.configuration_changed(segment, &next_model));
        sessions.configuration_accepted(segment, configuration.clone());
        assert!(
            serde_json::to_value(&configuration)
                .unwrap()
                .get("model_details")
                .is_none()
        );
        let images = SessionConfiguration {
            image_generation: Some(true),
            ..configuration.clone()
        };
        assert!(sessions.configuration_changed(segment, &images));
        let native = SessionConfiguration {
            native_configuration: [("declared-switch".into(), serde_json::json!(true))]
                .into_iter()
                .collect(),
            ..configuration.clone()
        };
        assert!(sessions.configuration_changed(segment, &native));
        sessions.configuration_accepted(segment, native.clone());
        assert!(!sessions.configuration_changed(segment, &native));
        assert!(
            sessions.configuration_changed(segment, &configuration),
            "removing a native instruction is a session change too"
        );
        sessions.configuration_accepted(segment, configuration.clone());
        assert!(
            serde_json::to_value(&configuration)
                .unwrap()
                .get("image_generation")
                .is_none()
        );
        assert_eq!(
            serde_json::to_value(&images).unwrap()["image_generation"],
            true
        );
        let cache = SessionConfiguration {
            prompt_cache_ttl: Some(orch_agent_contract::session::PromptCacheTtl::OneHour),
            ..configuration.clone()
        };
        assert!(
            sessions.configuration_changed(segment, &cache),
            "an explicit cache lifetime belongs to the accepted session opening"
        );
        let notes = SessionConfiguration {
            memory: Some(orch_link_contract::commands::SessionOpenMemory {
                directory: "/workspace/.orch/memory".into(),
                kept_by: orch_link_contract::commands::MemoryKeeper::Agent,
            }),
            ..configuration.clone()
        };
        assert!(sessions.configuration_changed(segment, &notes));
        assert!(
            !sessions.configuration_changed(segment, &configuration),
            "a desired change is not an accepted opening"
        );
        for retirement in [0, 1, 2, 3] {
            sessions.opened(segment, thread, process);
            sessions.configuration_accepted(segment, configuration.clone());
            match retirement {
                0 => sessions.closed(segment),
                1 => sessions.forget_thread_sessions(thread),
                2 => sessions.restarted(process),
                _ => sessions.machine_lost(machine),
            }
            assert!(sessions.configuration_changed(segment, &configuration));
        }
    }

    #[test]
    fn a_machine_that_is_lost_takes_every_session_on_it() {
        let (one, other, machine) = (new_id(), new_id(), new_id());
        let (here, elsewhere) = (key(machine), key(new_id()));
        let mut sessions = OpenSessions::default();
        sessions.opened(one, new_id(), here);
        sessions.opened(other, new_id(), elsewhere);
        sessions.machine_lost(machine);
        assert!(!sessions.is_open(one, here));
        assert!(sessions.is_open(other, elsewhere));
    }

    #[test]
    fn a_live_external_reload_keeps_the_accepted_own_catalogue_and_cannot_acknowledge_an_unapplied_change()
     {
        let segment = new_id();
        let external_before = McpRevision::of(b"external revision one");
        let external_after = McpRevision::of(b"external revision two");
        let own_before =
            OrchToolsRevision::of(&serde_json::json!(["read_shared", "announce/topic"]));
        let own_after =
            OrchToolsRevision::of(&serde_json::json!(["read_shared", "announce/project"]));
        let mut sessions = OpenSessions::default();
        sessions.opened(segment, new_id(), key(new_id()));
        sessions.mcp_requested(segment, external_before);
        sessions.orch_tools_requested(segment, own_before);
        sessions.mcp_requested(segment, external_after);
        assert!(
            !sessions.mcp_changed(segment, external_after),
            "a successful reload and turn admission use the same revision type"
        );
        assert!(
            !sessions.orch_tools_changed(segment, own_before),
            "the accepted catalogue stays accepted across an external reload"
        );
        assert!(
            sessions.orch_tools_changed(segment, own_after),
            "a live reload never claims to apply a changed own-tool schema"
        );
        sessions.orch_tools_requested(segment, own_after);
        assert!(!sessions.orch_tools_changed(segment, own_after));
    }

    #[test]
    fn retiring_a_session_retires_both_tool_revision_slots() {
        for retire in 0..4 {
            let (segment, thread, machine) = (new_id(), new_id(), new_id());
            let key = key(machine);
            let external = McpRevision::of(b"external");
            let own = OrchToolsRevision::of(&serde_json::json!(["own"]));
            let mut sessions = OpenSessions::default();
            sessions.opened(segment, thread, key);
            sessions.mcp_requested(segment, external);
            sessions.orch_tools_requested(segment, own);
            match retire {
                0 => sessions.closed(segment),
                1 => sessions.forget_thread_sessions(thread),
                2 => sessions.restarted(key),
                _ => sessions.machine_lost(machine),
            }
            assert!(!sessions.is_open(segment, key));
            assert!(sessions.mcp_changed(segment, external));
            assert!(sessions.orch_tools_changed(segment, own));
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "fixture assertions")]
mod acquisition_tests {
    use super::*;
    use crate::hosting::{Enrollment, EnrollmentAsk, HostServices, HostingError, ToolBuild};
    use crate::test_common::World;
    use orch_db::Conn;
    use serde_json::json;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Catalogue(AtomicUsize);
    #[async_trait::async_trait]
    impl HostServices for Catalogue {
        async fn enrollment(
            &self,
            _conn: &mut Conn,
            _ask: &EnrollmentAsk,
        ) -> Result<Enrollment, HostingError> {
            Err(HostingError::Failed(
                "this catalogue makes no runtime".into(),
            ))
        }
        async fn tools(
            &self,
            _conn: &mut Conn,
            os: &str,
            arch: &str,
            harnesses: &[String],
        ) -> Result<Vec<ToolBuild>, HostingError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            assert_eq!((os, arch), ("linux", "x86_64"));
            assert_eq!(harnesses, ["fake"]);
            Ok(vec![ToolBuild {
                name: "fake".into(),
                version: "1.0.0".into(),
                url: "https://artifacts.example/fake".into(),
                sha256: "11".repeat(32),
            }])
        }
    }

    #[tokio::test]
    async fn a_connected_harness_gets_its_pinned_catalogue_artifact_without_replacing_an_explicit_local_program()
     {
        let world = World::observed().await;
        let engine = world.engine();
        let catalogue = Arc::new(Catalogue(AtomicUsize::new(0)));
        engine.attach_host_services(catalogue.clone());
        let key = HarnessKey {
            provider: world.provider,
            agent: world.agent,
            machine: world.machine_id,
        };
        let mut conn = world.pool.acquire().await.unwrap();
        sqlx::query("UPDATE machines SET placement='connected',platform_os='linux',platform_arch='x86_64',facts=$2 WHERE id=$1")
            .bind(world.machine_id).bind(json!({"adapters":[{"kind":"fake","needs_binary":true}],"build_fetch":{"supported":true,"reason":null},
                "policy":{"agent.harnesses":[],"agent.programs":true,"tools.fetch":true}}))
            .execute(&mut *conn).await.unwrap();
        let mut agent = resources::agent(&mut conn, world.agent)
            .await
            .unwrap()
            .unwrap();
        agent.profile["harness_version"] = json!("1.0.0");
        sqlx::query("UPDATE agents SET machine_id=$2 WHERE id=$1")
            .bind(world.agent)
            .bind(world.machine_id)
            .execute(&mut *conn)
            .await
            .unwrap();
        sqlx::query("DELETE FROM harnesses WHERE agent_id=$1 AND machine_id=$2")
            .bind(world.agent)
            .bind(world.machine_id)
            .execute(&mut *conn)
            .await
            .unwrap();
        drop(conn);
        engine
            .discover_descriptors_after_facts(world.machine_id, true)
            .await
            .unwrap();
        assert_eq!(
            catalogue.0.load(Ordering::SeqCst),
            0,
            "a passive machine report does not acquire a missing program"
        );
        let selected = engine.harness_build(key, &agent).await.unwrap().unwrap();
        assert_eq!(selected.name, "fake");
        assert_eq!(selected.version, "1.0.0");
        assert_eq!(selected.sha256, "11".repeat(32));
        assert!(selected.job_id.is_none());
        assert!(
            engine.harness_start_timeout(key).await.unwrap() > engine.inner.config.start_timeout
        );
        let mut conn = world.pool.acquire().await.unwrap();
        sqlx::query(
            "UPDATE machines SET facts=jsonb_set(facts,'{policy,agent.harnesses}',$2) WHERE id=$1",
        )
        .bind(world.machine_id)
        .bind(json!([{"kind":"fake","path":"/owner/installed/fake"}]))
        .execute(&mut *conn)
        .await
        .unwrap();
        drop(conn);
        assert!(engine.harness_build(key, &agent).await.unwrap().is_none());
        assert_eq!(
            engine.harness_start_timeout(key).await.unwrap(),
            engine.inner.config.start_timeout
        );
        assert_eq!(catalogue.0.load(Ordering::SeqCst), 1);
    }
}
