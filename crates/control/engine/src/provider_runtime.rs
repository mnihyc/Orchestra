//! A managed provider's runtime through its life: started when a thread needs it and by hand, stopped by hand and when idle, retired with the provider and taken away, and what a turn waits for while the unit comes up.
//!
//! A managed provider has one runtime for as long as it exists, shared by every thread bound to it
//! (`jobs::provider_provision` makes and starts it). It stops when it has had no turn, lease, session
//! or sign-in under way for as long as a positive `runtime.idle_stop_minutes` of the provider says.
//! The shipped 0 keeps it running. After an idle or person stop, a turn, sign-in, Start, Refresh or
//! renewal starts it again; its `state` volume, with the
//! sign-in and the conversations, stays. While the unit is not up the provider has no machine
//! (`providers.machine_id` is empty), which is how a turn's pre-flight knows to start it.
//!
//! **A turn that needs it** goes through [`Engine::await_provider_runtime`], at the head of the start
//! sequence beside the wait for the environment: the unit is started, or the job that starts it is
//! waited for, with the step `provider` shown on the thread. A unit that could not be made is not tried
//! again by every turn that comes: the thread is blocked with the reason, and a person starts it again.
//!
//! **Stopping** is refused while a turn runs on the provider unless the request says to interrupt it, and
//! is a compare-and-set on the runtime's state, like an environment's. A unit that was begun to be stopped
//! by a process that died is finished by the schedule.

use crate::commands::{Outcome, Outgoing};
use crate::engine::{Engine, lock};
use crate::environments::Awaited;
use crate::error::EngineError;
use crate::jobs::provider_provision::{self, Mode};
use crate::preflight::Blocked;
use crate::turns::{InputAfter, TurnEnd, error_json};
use crate::unit::Unit;
use chrono::{DateTime, Utc};
use futures::future::BoxFuture;
use orch_db::DbError;
use orch_db::queries::environments::hosting::{self as env_rows, RuntimeFull, runtime_state};
use orch_db::queries::jobs::{JobRow, provider_jobs};
use orch_db::queries::resources::hosting as host_rows;
use orch_db::queries::resources::provider_runtime::{self as rows, State};
use orch_db::queries::resources::thread_engine as machine_rows;
use orch_db::queries::threads::{self, thread_state, turn_state};
use orch_link_contract::commands::{NodeRuntimeStop, SerialKey};
use orch_settings::{Place as SettingsPlace, get as setting};
use orch_settings_contract::registry::keys;
use orch_types::{Id, Json};
use std::time::Duration;

/// How many runtimes or providers one look at the schedule takes up for each kind of work.
const REAP_BATCH: i64 = 100;
/// How long a unit that could not be made is left alone before a turn tries to make it again: a turn
/// does not make a unit that failed every second, and a person who starts it again is not made to wait.
pub const RETRY_AFTER: Duration = Duration::from_secs(300);
/// How often a stop that a turn or the schedule waits for looks at the turns it interrupted.
const STOP_LOOK_EVERY: Duration = Duration::from_millis(100);
/// How long a stop that interrupts turns waits for them to end, beyond the engine's own wait for an
/// interrupt to be answered.
const INTERRUPT_MARGIN: Duration = Duration::from_secs(5);

/// What a job about a provider's runtime is doing, as a word the screen says in the reader's language, and the
/// step it has come to: `make`, `start`, `renew`, `update` or `remove`; `None` for a job that is about something else.
pub(crate) fn work_of(job: &JobRow) -> (Option<&'static str>, String) {
    let step = crate::jobs::runner::read_progress(job).0.phase;
    let work = match (
        job.kind.as_str(),
        job.plan.get("mode").and_then(Json::as_str),
    ) {
        (provider_jobs::REMOVE, _) => Some("remove"),
        (provider_jobs::PROVISION, Some("start")) => Some("start"),
        (provider_jobs::PROVISION, Some("renew")) => Some("renew"),
        (provider_jobs::PROVISION, _) => Some("make"),
        (orch_db::queries::jobs::kind::PROVIDER_RECREATE, _) => Some("update"),
        _ => None,
    };
    (work, step)
}

/// What a job that holds a provider's unit back from a stop or a removal is, for the person who is refused: the
/// provider's own work on its unit, which forcing the act ends, or work of something else, which it does not.
pub(crate) fn hold_of(job: &JobRow) -> Hold {
    match work_of(job) {
        (Some(work), step) => Hold::own_work(work, step),
        (None, _) => Hold::of(HoldWhy::OtherWork),
    }
}

/// Resolves the environment of a provider's unit, retaining only sealed secret references in plans.
pub async fn definition(
    conn: &mut orch_db::Conn,
    provider: Id,
    template: &Json,
) -> Result<Json, EngineError> {
    let needs: Option<Json> =
        setting(conn, SettingsPlace::Provider(provider), keys::RUNTIME_NEEDS).await?;
    let limits: Option<Json> = setting(
        conn,
        SettingsPlace::Provider(provider),
        keys::RUNTIME_RESOURCES,
    )
    .await?;
    let variables = variables(conn, provider).await?;
    assembled(template, needs.as_ref(), limits.as_ref(), variables)
}

/// A provider unit's definition from its template and what its provider resolves: the needs a host counts it with,
/// and its variables and program list beside the template's own. The unit that is made and the comparison a page
/// shows of a running one both go through this one assembly, so a unit is behind its template only when the template
/// or one of these values changed. (The page once assembled less than the unit was made from, and every provider's
/// unit said "Update available" from its first minute.)
pub(crate) fn assembled(
    template: &Json,
    needs: Option<&Json>,
    limits: Option<&Json>,
    variables: serde_json::Map<String, Json>,
) -> Result<Json, EngineError> {
    let mut definition = template.clone();
    let plugins = orch_settings_contract::unit::template_plugins(template, true)
        .map_err(EngineError::unreadable)?;
    let limits = crate::places::limits_of(template, limits);
    let needs = crate::places::needs_of(template, needs, Some(&limits));
    // The frozen unit declaration also counts inherited needs when a host reports its load.
    definition["needs"] = serde_json::json!({"cpu_millis":needs.cpu_millis,"memory_mb":needs.memory_mb,"disk_gb":needs.disk_gb});
    let mut env = definition
        .get("env")
        .and_then(Json::as_object)
        .cloned()
        .unwrap_or_default();
    env.extend(variables);
    env.insert(
        "ORCH_PLUGINS".into(),
        Json::String(serde_json::to_string(&plugins).map_err(EngineError::from)?),
    );
    definition["env"] = Json::Object(env);
    Ok(definition)
}

/// One resolution for units and directly hosted harnesses; secrets remain references here.
pub(crate) async fn variables(
    conn: &mut orch_db::Conn,
    provider: Id,
) -> Result<serde_json::Map<String, Json>, EngineError> {
    let mut env = serde_json::Map::new();
    let variables: Option<Json> = setting(
        conn,
        SettingsPlace::Provider(provider),
        keys::RUNTIME_VARIABLES,
    )
    .await?;
    if let Some(values) = variables.as_ref().and_then(Json::as_object) {
        if values
            .keys()
            .any(|name| name.is_empty() || name.contains(['=', '\0']) || name.starts_with("ORCH_"))
        {
            return Err(EngineError::unreadable(
                "runtime variable names cannot be empty, contain equals or NUL, or replace ORCH_ variables",
            ));
        }
        env.extend(values.clone());
    }
    let names: Vec<String> = setting(
        conn,
        SettingsPlace::Provider(provider),
        keys::RUNTIME_SECRET_NAMES,
    )
    .await?
    .unwrap_or_default();
    for name in names {
        if name.starts_with("ORCH_") {
            return Err(EngineError::unreadable(
                "ORCH_ variables belong to the connector",
            ));
        }
        let stored = orch_db::queries::settings::secret(
            conn,
            "provider",
            provider,
            &format!("runtime:{name}"),
        )
        .await?
        .ok_or_else(|| {
            EngineError::unreadable(format!("the provider's runtime secret {name} has no value"))
        })?;
        env.insert(name, serde_json::json!({"$secret":stored.id}));
    }
    Ok(env)
}

/// Runtime values go only to this provider's runtime machine, never to an unrelated thread environment.
pub(crate) async fn harness_variables(
    conn: &mut orch_db::Conn,
    provider: Id,
    agent: Id,
    machine: Id,
) -> Result<Option<orch_link_contract::commands::AgentRuntime>, EngineError> {
    let locations: Option<(Option<Id>, Option<Id>)> = sqlx::query_as(
        "SELECT machine_id,key_machine_id FROM providers WHERE id=$1 AND deleted_at IS NULL",
    )
    .bind(provider)
    .fetch_optional(&mut *conn)
    .await
    .map_err(DbError::from)?;
    let Some((runtime, _)) = locations else {
        return Ok(None);
    };
    let candidate = if runtime.is_none() {
        orch_db::queries::resources::provider_runtime::live_runtime(conn, provider)
            .await?
            .is_some_and(|runtime| {
                runtime.machine_id == Some(machine)
                    && runtime.generation == 1
                    && runtime.state == "creating"
            })
    } else {
        false
    };
    if runtime == Some(machine) || candidate {
        return Ok(Some(harness_values(conn, provider, machine).await?));
    }
    let home = home_for_harness(conn, provider, agent, machine).await?;
    Ok(Some(orch_link_contract::commands::AgentRuntime {
        build: None,
        environment_home: false,
        resources: None,
        variables: Default::default(),
        home,
        home_storage: None,
    }))
}

/// The same home selection used in agent.start, without reading another runtime's secret values.
pub(crate) async fn home_for_harness(
    conn: &mut orch_db::Conn,
    provider: Id,
    agent: Id,
    machine: Id,
) -> Result<Option<orch_driver_contract::runtime::EnvironmentDataSource>, EngineError> {
    let locations: Option<(Option<Id>, Option<Id>)> = sqlx::query_as(
        "SELECT machine_id,key_machine_id FROM providers WHERE id=$1 AND deleted_at IS NULL",
    )
    .bind(provider)
    .fetch_optional(&mut *conn)
    .await
    .map_err(DbError::from)?;
    let Some((runtime, keeper)) = locations else {
        return Err(EngineError::unreadable("the provider is gone"));
    };
    Ok(if runtime == Some(machine) {
        orch_settings::provider_home_choice(conn, provider).await?
    } else if keeper == Some(machine) {
        orch_settings::credential_home_choice(conn, provider).await?
    } else {
        orch_settings::profile_home_choice(conn, Some(agent)).await?
    })
}

/// A verified candidate uses the same frozen provider values before its machine becomes current.
/// `machine` is the runtime's machine: whether it is a unit of the system decides what an unchosen home is.
pub(crate) async fn harness_values(
    conn: &mut orch_db::Conn,
    provider: Id,
    machine: Id,
) -> Result<orch_link_contract::commands::AgentRuntime, EngineError> {
    let values = variables(conn, provider).await?;
    let variables = serde_json::from_value(Json::Object(values))?;
    let home = orch_settings::runtime_home_choice(conn, provider, machine).await?;
    let storage: Option<orch_settings_contract::unit::UnitStorage> = orch_settings::get(
        conn,
        orch_settings::Place::Provider(provider),
        orch_settings_contract::registry::keys::RUNTIME_STORAGE,
    )
    .await?;
    let resources = orch_settings::get(
        conn,
        orch_settings::Place::Provider(provider),
        orch_settings_contract::registry::keys::RUNTIME_RESOURCES,
    )
    .await?;
    let environment_home: bool = sqlx::query_scalar(
        "SELECT connection_environment_id IS NOT NULL AND machine_id=$2 FROM providers WHERE id=$1",
    )
    .bind(provider)
    .bind(machine)
    .fetch_one(&mut *conn)
    .await
    .map_err(DbError::from)?;
    Ok(orch_link_contract::commands::AgentRuntime {
        build: None,
        environment_home,
        resources,
        variables,
        home,
        home_storage: storage.and_then(|storage| storage.home),
    })
}

/// What starting a provider's runtime came to.
#[derive(Debug, Clone)]
pub enum RuntimeStart {
    /// It is up already.
    Up,
    /// A job makes it ready: the one just queued, or the one that was under way.
    Job(Box<JobRow>),
}

/// Who asks for a provider's runtime to start, which decides what stands in the way of the start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asker {
    /// A person, a program or the system on its own account.
    Person,
    /// A queued observation, which cannot undo an intentional stop.
    Schedule,
    /// A turn waiting for the unit, which does not try again by itself within a while of a failure.
    Turn,
}

/// Why a provider's runtime cannot be started or stopped.
#[derive(Debug, thiserror::Error)]
pub enum RuntimeError {
    /// There is no such provider.
    #[error("there is no such provider")]
    NotFound,
    /// It is a provider on a person's machine: there is no unit of Orch's to start.
    #[error("this provider is on a person's machine, which is not started from here")]
    NotManaged,
    /// The provider is switched off or deleted.
    #[error("the provider is {0}")]
    Unavailable(String),
    /// The last attempt to make or start the unit failed, recently enough that a turn does not try again.
    #[error("{0}")]
    Failed(String),
    /// A turn runs on it, and the request did not say to interrupt.
    #[error("{0} turns run on it")]
    Busy(i64),
    /// The host could not stop the unit.
    #[error("the host could not stop it: {0}")]
    Host(String),
    /// Something stands in the way that a person can see and answer: work under way on the unit, or a host
    /// that has not said that it stopped it.
    #[error("{}", .0.sentence())]
    Held(Hold),
    /// The system failed.
    #[error(transparent)]
    Internal(#[from] EngineError),
}

/// Why an act on a provider's unit is held back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoldWhy {
    /// Work of the provider's own is under way on the unit: making, starting, renewing, updating or taking it away.
    /// Forcing the act ends that work.
    OwnWork,
    /// Something else the provider takes part in is under way: a move, an update of an environment, a copy of a
    /// thread. Forcing does not end that; it is waited for.
    OtherWork,
    /// The work is at its last step and can no longer be ended.
    PastCommit,
    /// The host has not said that the unit stopped. Stopping by force settles it without the host.
    HostSilent,
    /// The unit reads as being made and no work makes it. Stopping by force settles it.
    NothingMakesIt,
    /// The unit was replaced by an update and waits to be taken away.
    Replaced,
}

impl HoldWhy {
    /// The word of the reason, which the screen has its sentence for.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::OwnWork => "own_work",
            Self::OtherWork => "other_work",
            Self::PastCommit => "past_commit",
            Self::HostSilent => "host_silent",
            Self::NothingMakesIt => "nothing_makes_it",
            Self::Replaced => "replaced",
        }
    }

    /// Whether forcing the act changes what holds it back.
    #[must_use]
    pub const fn can_force(self) -> bool {
        matches!(
            self,
            Self::OwnWork | Self::HostSilent | Self::NothingMakesIt
        )
    }
}

/// What holds an act on a provider's unit back, as the screen says it in the reader's language: a word, and the
/// work under way and the step it has come to when there is such work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hold {
    /// Why.
    pub why: HoldWhy,
    /// What the work under way is: `make`, `start`, `renew`, `update` or `remove`.
    pub work: Option<&'static str>,
    /// The step of that work.
    pub step: Option<String>,
}

impl Hold {
    /// A reason that names no work.
    #[must_use]
    pub const fn of(why: HoldWhy) -> Self {
        Self {
            why,
            work: None,
            step: None,
        }
    }

    /// Work of the provider's own under way on the unit.
    #[must_use]
    pub fn own_work(work: &'static str, step: String) -> Self {
        Self {
            why: HoldWhy::OwnWork,
            work: Some(work),
            step: Some(step),
        }
    }

    /// The reason in an English sentence, for the log and for a client that reads the answer's `detail`; the
    /// screen says it from its catalogue, in the reader's language.
    #[must_use]
    pub fn sentence(&self) -> String {
        let work = match self.work {
            Some("make") => "being made",
            Some("start") => "being started",
            Some("renew") => "being started to renew its sign-in",
            Some("update") => "being replaced by an update",
            Some("remove") => "being taken away",
            _ => "being worked on",
        };
        let step = self
            .step
            .as_deref()
            .map(|step| format!(" (step: {step})"))
            .unwrap_or_default();
        match self.why {
            HoldWhy::OwnWork => format!("the runtime is {work}{step}"),
            HoldWhy::OtherWork => {
                "something else the provider takes part in is under way: wait for it to end"
                    .to_owned()
            }
            HoldWhy::PastCommit => {
                format!(
                    "the work on the runtime is at its last step{step} and can no longer be ended"
                )
            }
            HoldWhy::HostSilent => "the host has not said that the runtime stopped".to_owned(),
            HoldWhy::NothingMakesIt => {
                "the runtime shows as being made and nothing makes it".to_owned()
            }
            HoldWhy::Replaced => {
                "the runtime was replaced by an update and waits to be taken away".to_owned()
            }
        }
    }
}

impl From<DbError> for RuntimeError {
    fn from(error: DbError) -> Self {
        Self::Internal(error.into())
    }
}

#[derive(Clone, PartialEq, Eq)]
struct StopRegistration {
    owner: Id,
    home: Id,
    org: Id,
    machine: Option<Id>,
    agent: Option<Id>,
    harness: Option<String>,
}
impl StopRegistration {
    fn of(state: &State) -> Self {
        Self {
            owner: state.owner_id,
            home: state.home_id,
            org: state.org_id,
            machine: state.machine_id,
            agent: state.agent_id,
            harness: state.harness_kind.clone(),
        }
    }
    fn matches(&self, state: &State) -> bool {
        *self == Self::of(state) && state.deleted_at.is_none()
    }
}
pub(crate) struct SelectedProviderUnit {
    registration: orch_db::queries::runtime_incarnations::Registration,
    runtime: Id,
    host: Id,
    control: orch_db::queries::runtime_controls::Intent,
}
enum ProviderStopTarget {
    Unit(Box<SelectedProviderUnit>),
    Directory {
        registration: StopRegistration,
        harnesses: Vec<(Id, Id)>,
    },
    Empty(StopRegistration),
}
/// One committed Stop decision, carrying original native operands rather than a reusable grant.
pub struct AcceptedProviderStop {
    provider: Id,
    interrupt: bool,
    by: Id,
    target: ProviderStopTarget,
    force: bool,
}

impl Engine {
    pub(crate) async fn prepare_provider_stop(
        &self,
        conn: &mut orch_db::Conn,
        provider: Id,
        interrupt: bool,
        by: Id,
    ) -> Result<AcceptedProviderStop, RuntimeError> {
        self.prepare_provider_stop_with(conn, provider, interrupt, by, false)
            .await
    }

    pub(crate) async fn prepare_provider_stop_with(
        &self,
        conn: &mut orch_db::Conn,
        provider: Id,
        interrupt: bool,
        by: Id,
        force: bool,
    ) -> Result<AcceptedProviderStop, RuntimeError> {
        let state = rows::lock(conn, provider)
            .await?
            .filter(|row| row.deleted_at.is_none())
            .ok_or(RuntimeError::NotFound)?;
        if force
            && orch_db::queries::jobs::changes::provider_hold_besides_own(conn, provider)
                .await?
                .is_some()
        {
            return Err(RuntimeError::Held(Hold::of(HoldWhy::OtherWork)));
        }
        if !interrupt {
            let running = rows::busy(conn, provider).await?.turns;
            if running > 0 {
                return Err(RuntimeError::Busy(running));
            }
        }
        let registration = StopRegistration::of(&state);
        let directory = orch_db::queries::environment_facts::of_provider(conn, provider)
            .await?
            .is_some_and(|facts| facts.attaches());
        let target = if directory {
            let harnesses:Vec<(Id,Id)>=sqlx::query_as("SELECT DISTINCT agent_id,machine_id FROM harnesses WHERE provider_id=$1 AND machine_id=$2 AND status='online' ORDER BY agent_id,machine_id")
                .bind(provider).bind(state.machine_id).fetch_all(&mut *conn).await.map_err(DbError::from)?;
            ProviderStopTarget::Directory {
                registration,
                harnesses,
            }
        } else if let Some(runtime) = rows::live_runtime(conn, provider).await? {
            if !matches!(
                runtime.state.as_str(),
                runtime_state::RUNNING
                    | runtime_state::CREATING
                    | runtime_state::STOPPING
                    | runtime_state::STOPPED
                    | runtime_state::FAILED
            ) {
                return Err(RuntimeError::Unavailable(format!(
                    "its runtime is {}",
                    runtime.state
                )));
            }
            orch_db::queries::runtime_incarnations::current(conn, runtime.id)
                .await?
                .ok_or(RuntimeError::NotFound)?;
            let pending = orch_db::queries::runtime_incarnations::stop(conn, runtime.id).await?;
            let control = if !force
                && let Some(pending) = pending
                && orch_db::queries::runtime_controls::owns_current_source(conn, &pending.control)
                    .await?
                && pending.registration.matches(conn, &pending.control).await?
                && (pending.forced && pending.ready
                    || crate::commands::provider_unit::reusable(
                        conn,
                        self.inner.clock.as_ref(),
                        provider,
                        &pending,
                    )
                    .await?)
            {
                pending.control
            } else {
                orch_db::queries::runtime_controls::accept(conn, runtime.id, orch_types::new_id())
                    .await?
            };
            if force {
                if !orch_db::queries::runtime_incarnations::prepare_forced_stop(
                    conn,
                    runtime.id,
                    &control,
                    self.inner.clock.now(),
                )
                .await?
                {
                    return Err(RuntimeError::Unavailable(
                        "the unit changed before its forced Stop".into(),
                    ));
                }
                self.retain_forced_command(conn, provider, runtime.id, None)
                    .await?;
            } else if !self
                .admit_provider_unit_stop(conn, provider, runtime.id, &control, Some(by))
                .await?
            {
                return Err(RuntimeError::Unavailable(
                    "the original provider Start is not owned by this Stop".into(),
                ));
            }
            let registration =
                match orch_db::queries::runtime_incarnations::stop(conn, runtime.id).await? {
                    Some(stop) if stop.control == control => stop.registration,
                    None => orch_db::queries::runtime_incarnations::Registration::capture(
                        conn, runtime.id,
                    )
                    .await?
                    .ok_or(RuntimeError::NotFound)?,
                    _ => {
                        return Err(RuntimeError::Unavailable(
                            "the original Stop registration changed".into(),
                        ));
                    }
                };
            ProviderStopTarget::Unit(Box::new(SelectedProviderUnit {
                registration,
                runtime: runtime.id,
                host: runtime.host_id,
                control,
            }))
        } else {
            ProviderStopTarget::Empty(registration)
        };
        Ok(AcceptedProviderStop {
            provider,
            interrupt,
            by,
            force,
            target,
        })
    }

    async fn admit_provider_unit_stop(
        &self,
        conn: &mut orch_db::Conn,
        provider: Id,
        runtime: Id,
        control: &orch_db::queries::runtime_controls::Intent,
        by: Option<Id>,
    ) -> Result<bool, RuntimeError> {
        let row = env_rows::runtime(conn, runtime)
            .await?
            .ok_or(RuntimeError::NotFound)?;
        if row.state == runtime_state::CREATING && control.pending().is_empty() {
            let open = provider_jobs::open_of_provider(conn, provider).await?;
            return Err(RuntimeError::Held(match open.first() {
                Some(job) => hold_of(job),
                None => Hold::of(HoldWhy::NothingMakesIt),
            }));
        }
        if matches!(
            row.state.as_str(),
            runtime_state::STOPPED | runtime_state::FAILED
        ) && control.pending().is_empty()
        {
            orch_db::queries::runtime_controls::withdraw_previous_job(
                conn,
                control,
                by,
                self.inner.clock.now(),
            )
            .await?;
            return Ok(true);
        }
        if !orch_db::queries::runtime_incarnations::prepare_stop(
            conn,
            runtime,
            control,
            self.inner.clock.now(),
        )
        .await?
        {
            return Ok(false);
        }
        let stop = orch_db::queries::runtime_incarnations::stop(conn, runtime)
            .await?
            .ok_or_else(|| {
                RuntimeError::Unavailable("the original pending Stop disappeared".into())
            })?;
        if let Some(command) = crate::commands::provider_unit::pending(
            conn,
            self.inner.clock.as_ref(),
            provider,
            &stop,
        )
        .await?
        {
            let command = serde_json::to_value(command).map_err(EngineError::from)?;
            if !orch_db::queries::runtime_incarnations::bind_provider_command(conn, &stop, &command)
                .await?
            {
                return Err(RuntimeError::Unavailable(
                    "the original Stop changed before its producer was retained".into(),
                ));
            }
        }
        orch_db::queries::runtime_controls::withdraw_previous_job(
            conn,
            control,
            by,
            self.inner.clock.now(),
        )
        .await?;
        Ok(true)
    }

    async fn check_provider_stop_directory(
        &self,
        provider: Id,
        registration: &StopRegistration,
    ) -> Result<(), RuntimeError> {
        let mut tx = self.inner.db.begin().await?;
        let state = rows::lock(&mut tx, provider)
            .await?
            .ok_or(RuntimeError::NotFound)?;
        if !registration.matches(&state)
            || !orch_db::queries::environment_facts::of_provider(&mut tx, provider)
                .await?
                .is_some_and(|facts| facts.attaches())
        {
            return Err(RuntimeError::Unavailable(
                "the original provider directory registration changed".into(),
            ));
        }
        tx.commit().await.map_err(DbError::from)?;
        Ok(())
    }
    /// Finish only the selected native branch; a later unit or directory cannot inherit the decision.
    pub async fn finish_accepted_provider_stop(
        &self,
        accepted: AcceptedProviderStop,
    ) -> Result<(), RuntimeError> {
        let AcceptedProviderStop {
            provider,
            interrupt,
            by,
            force,
            target,
        } = accepted;
        match target {
            ProviderStopTarget::Unit(unit) => {
                self.stop_provider_unit_selected(
                    provider,
                    unit.runtime,
                    interrupt,
                    StopWhy::Person(by),
                    force,
                    Some(&unit),
                )
                .await
            }
            ProviderStopTarget::Empty(registration) => {
                let mut tx = self.inner.db.begin().await?;
                let state = rows::lock(&mut tx, provider)
                    .await?
                    .ok_or(RuntimeError::NotFound)?;
                if !registration.matches(&state)
                    || rows::live_runtime(&mut tx, provider).await?.is_some()
                {
                    return Err(RuntimeError::Unavailable(
                        "the provider selected by the Stop acquired another native unit".into(),
                    ));
                }
                tx.commit().await.map_err(DbError::from)?;
                Ok(())
            }
            ProviderStopTarget::Directory {
                registration,
                harnesses,
            } => {
                self.check_provider_stop_directory(provider, &registration)
                    .await?;
                self.clear_provider_turns(provider, interrupt, StopWhy::Person(by))
                    .await?;
                self.check_provider_stop_directory(provider, &registration)
                    .await?;
                for (agent, machine) in harnesses {
                    self.stop_harness_at(provider, agent, Some(machine))
                        .await
                        .map_err(|error| RuntimeError::Host(error.to_string()))?;
                }
                Ok(())
            }
        }
    }
}

/// Why a unit is being stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopWhy {
    /// A person asked.
    Person(Id),
    /// It had no activity for as long as its setting allows.
    Idle,
}

impl StopWhy {
    fn detail(self) -> &'static str {
        match self {
            Self::Idle => rows::STOPPED_IDLE,
            Self::Person(_) => rows::STOPPED_PERSON,
        }
    }
}

/// The words a provider that waits for its runtime says.
pub const STARTING_SENTENCE: &str = "its runtime is being started";

/// Writes down that a host manager asked to remove a provider's unit, on the host's page.
async fn append_removal_audit(
    conn: &mut orch_db::Conn,
    principal: &orch_authz::Principal,
    origin: &orch_db::audit::Origin,
    host: Id,
    details: Json,
) -> Result<(), RuntimeError> {
    let home = host_rows::host(conn, host)
        .await?
        .ok_or(RuntimeError::NotFound)?;
    let mut entry = orch_db::audit::Entry::new(
        orch_db::audit::Actor::User(principal.user()),
        orch_access_contract::audit::AuditAction::HostUpdated.as_str(),
        "host",
        Some(host),
        "A host manager asked to remove a provider unit",
    );
    entry.history = true;
    entry.node_id = home.home_id;
    entry.org_id = home.org_id;
    entry.details = details;
    orch_db::audit::append(conn, &entry, origin, principal.now().get()).await?;
    Ok(())
}

impl Engine {
    /// Starts or attaches the selected runtime from its declared lifecycle. An existing unit is reused;
    /// a new unit is made only when its unit runtime has none or failed.
    pub async fn start_provider_runtime(
        &self,
        provider: Id,
        by: Option<Id>,
    ) -> Result<RuntimeStart, RuntimeError> {
        self.queue_provider_runtime(provider, by, false, None, Asker::Person, None)
            .await
    }

    /// A public call starts only its already admitted dedicated runtime under the same source.
    pub async fn start_provider_runtime_for_relay(
        &self,
        provider: Id,
        by: Id,
        admission: &crate::provider_relay::RuntimeAdmission,
    ) -> Result<RuntimeStart, RuntimeError> {
        self.queue_provider_runtime(
            provider,
            Some(by),
            false,
            None,
            Asker::Person,
            Some(admission),
        )
        .await
    }

    /// A queued observation cannot undo an intentional stop made since its due selection.
    pub(crate) async fn start_provider_runtime_for_read(
        &self,
        provider: Id,
        scheduled: bool,
    ) -> Result<RuntimeStart, RuntimeError> {
        let asker = if scheduled {
            Asker::Schedule
        } else {
            Asker::Person
        };
        self.queue_provider_runtime(provider, None, false, None, asker, None)
            .await
    }

    pub(crate) async fn start_provider_runtime_for_return(
        &self,
        provider: Id,
        by: Option<Id>,
        authority: Option<&crate::credentials::handover_authority::HandoverAuthority>,
    ) -> Result<RuntimeStart, RuntimeError> {
        self.queue_provider_runtime(provider, by, false, authority, Asker::Person, None)
            .await
    }

    /// Starts the runtime for a turn that waits for it: refused, with the words of the last failure, when the last
    /// attempt failed within the provider's retry time. That is asked in the transaction that queues the job, after
    /// what is under way: a job that ends between two separate reads is neither, and a second one was made for it.
    async fn start_provider_runtime_for_turn(
        &self,
        provider: Id,
    ) -> Result<RuntimeStart, RuntimeError> {
        self.queue_provider_runtime(provider, None, false, None, Asker::Turn, None)
            .await
    }

    /// Renews the native sign-in in its running runtime, or starts the same stopped runtime first.
    pub async fn renew_provider_runtime(&self, provider: Id) -> Result<RuntimeStart, RuntimeError> {
        self.queue_provider_runtime(provider, None, true, None, Asker::Person, None)
            .await
    }

    fn queue_provider_runtime<'a>(
        &'a self,
        provider: Id,
        by: Option<Id>,
        renew: bool,
        authority: Option<&'a crate::credentials::handover_authority::HandoverAuthority>,
        asker: Asker,
        relay: Option<&'a crate::provider_relay::RuntimeAdmission>,
    ) -> BoxFuture<'a, Result<RuntimeStart, RuntimeError>> {
        Box::pin(async move {
            let mut tx = self.inner.db.begin().await?;
            if let Some(relay) = relay {
                relay
                    .require(&mut tx, self.inner.clock.as_ref(), provider)
                    .await?;
            }
            if let Some(authority) = authority {
                orch_db::queries::transaction_guard::lock_action(&mut tx).await?;
                authority
                    .require(&mut tx, self.inner.clock.time())
                    .await
                    .map_err(|error| match error {
                        crate::credentials::handover::ReturnError::Internal(error) => {
                            RuntimeError::Internal(error)
                        }
                        _ => RuntimeError::Unavailable(
                            "the accepted return is no longer authorized".into(),
                        ),
                    })?;
            }
            let now = self.inner.clock.now();
            let state = rows::lock(&mut tx, provider)
                .await?
                .ok_or(RuntimeError::NotFound)?;
            if let Some(authority) = authority {
                authority
                    .require(&mut tx, self.inner.clock.time())
                    .await
                    .map_err(|error| match error {
                        crate::credentials::handover::ReturnError::Internal(error) => {
                            RuntimeError::Internal(error)
                        }
                        _ => RuntimeError::Unavailable(
                            "the accepted return is no longer authorized".into(),
                        ),
                    })?;
            }
            if let Some(relay) = relay {
                relay
                    .require(&mut tx, self.inner.clock.as_ref(), provider)
                    .await?;
            }
            if state.deleted_at.is_some() {
                return Err(RuntimeError::Unavailable("deleted".to_owned()));
            }
            if state.status == "disabled" {
                return Err(RuntimeError::Unavailable("switched off".to_owned()));
            }
            if orch_db::queries::provider_connections::available(&mut tx, provider).await?
                == Some(false)
            {
                return Err(RuntimeError::Unavailable(
                    "the environment keeping this connection is unavailable".into(),
                ));
            }
            if orch_db::queries::runtime_incarnations::provider_withdrawn(&mut tx, provider).await?
            {
                return Err(RuntimeError::Unavailable(
                    "its original runtime is being stopped".into(),
                ));
            }
            if asker == Asker::Schedule
                && rows::live_runtime(&mut tx, provider)
                    .await?
                    .as_ref()
                    .is_some_and(rows::intentionally_stopped)
            {
                return Err(RuntimeError::Unavailable(
                    "the runtime was stopped deliberately".to_owned(),
                ));
            }
            let unavailable: Option<String> =
                sqlx::query_scalar("SELECT runtime_unavailable FROM providers WHERE id=$1")
                    .bind(provider)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(DbError::from)?;
            if let Some(reason) = unavailable {
                return Err(RuntimeError::Unavailable(format!(
                    "{reason}; review a re-creation before choosing another host"
                )));
            }
            if renew
                && state.key_machine_id.is_some()
                && !rows::keeper_has_unit(&mut tx, provider).await?
            {
                if !orch_settings::provider_sign_in(&mut tx, provider)
                    .await
                    .map_err(EngineError::from)?
                    .allowed
                {
                    return Err(RuntimeError::Unavailable("provider.signin: this credential keeper has not permitted renewal in its existing harness home".into()));
                }
                tx.commit().await.map_err(DbError::from)?;
                return match self.renew_sign_in(provider).await? {
                    crate::provider_setup::Renewed::Held => Ok(RuntimeStart::Up),
                    crate::provider_setup::Renewed::Lapsed(reason) => {
                        Err(RuntimeError::Unavailable(reason))
                    }
                };
            }
            let machine_facts =
                orch_db::queries::environment_facts::of_provider(&mut tx, provider).await?;
            if state.machine_id.is_some()
                && !machine_facts.as_ref().is_some_and(|facts| facts.attaches())
                && rows::live_runtime(&mut tx, provider).await?.is_none()
            {
                return Err(RuntimeError::Unavailable(
                    "the selected machine has not reported usable provider runtime services".into(),
                ));
            }
            if machine_facts.as_ref().is_some_and(|facts| facts.attaches()) {
                if renew
                    && !orch_settings::provider_sign_in(&mut tx, provider)
                        .await
                        .map_err(EngineError::from)?
                        .allowed
                {
                    return Err(RuntimeError::Unavailable("provider.signin: the credential keeper has not permitted renewal in this existing harness home".into()));
                }
                let machine = state.machine_id.ok_or_else(|| {
                    RuntimeError::Unavailable("the runtime has no machine".into())
                })?;
                let online = machine_rows::machine_place(&mut tx, machine)
                    .await?
                    .is_some_and(|m| m.online && m.status == "active" && m.deleted_at.is_none());
                if !online {
                    return Err(RuntimeError::Unavailable(
                        "the runtime's machine is away".into(),
                    ));
                }
                let profile = match state.agent_id {
                    Some(agent) => machine_rows::agent(&mut tx, agent).await?,
                    None => None,
                };
                tx.commit().await.map_err(DbError::from)?;
                if state.kind == "subscription" {
                    let profile = profile.ok_or_else(|| {
                        RuntimeError::Unavailable("the sign-in's agent profile is gone".into())
                    })?;
                    // A machine-bound source profile stays with its keeper. Other compatible profiles
                    // attach to this runtime when a binding actually chooses them.
                    if profile
                        .machine_id
                        .is_none_or(|required| required == machine)
                    {
                        let key = crate::harnesses::HarnessKey {
                            provider,
                            agent: profile.id,
                            machine,
                        };
                        match self
                            .ensure_harness(key, &profile, orch_types::new_id())
                            .await?
                        {
                            crate::harnesses::Started::Up => {}
                            crate::harnesses::Started::Failed(outcome) => {
                                return Err(RuntimeError::Host(
                                    crate::provider_setup::failure_text(&outcome),
                                ));
                            }
                        }
                    }
                } else if relay.is_none()
                    && let Err(reason) = Box::pin(self.ensure_provider_up(provider)).await?
                {
                    return Err(RuntimeError::Host(reason));
                }
                if renew
                    && let crate::provider_setup::Renewed::Lapsed(reason) =
                        self.renew_sign_in(provider).await?
                {
                    return Err(RuntimeError::Unavailable(reason));
                }
                return Ok(RuntimeStart::Up);
            }
            // Runtime updates honor the owner's policy before waking a stopped unit.
            if !renew && let Some(job) = self.provider_update_on_start(&mut tx, provider).await? {
                tx.commit().await.map_err(DbError::from)?;
                // Only a job that has not begun needs a sweep to be taken up. A look at one that is under
                // way is made by every thread that waits for it, each time it is dealt with, and asking for
                // a sweep at each made the engine sweep one after the other for as long as the host took.
                if job.state == orch_db::queries::jobs::state::QUEUED {
                    self.kick();
                }
                return Ok(RuntimeStart::Job(Box::new(job)));
            }
            let live = rows::live_runtime(&mut tx, provider).await?;
            if renew
                && live.as_ref().is_none_or(|runtime| {
                    runtime.loss_missing
                        || !matches!(
                            runtime.state.as_str(),
                            runtime_state::RUNNING
                                | runtime_state::STOPPED
                                | runtime_state::CREATING
                        )
                })
            {
                return Err(RuntimeError::Unavailable(
                    "renewal needs a manager to repair or recreate the runtime".to_owned(),
                ));
            }
            if let Some(runtime) = live.as_ref()
                && let Some(blocked) = crate::network::blocked(&mut tx, runtime.id).await?
            {
                return Err(RuntimeError::Unavailable(
                    blocked.detail.unwrap_or_else(|| blocked.reason.to_owned()),
                ));
            }
            let mode = match live.as_ref().map(|runtime| runtime.state.as_str()) {
                Some(runtime_state::RUNNING) => {
                    if renew {
                        Mode::Renew
                    } else {
                        return Ok(RuntimeStart::Up);
                    }
                }
                Some(runtime_state::STOPPED) => {
                    if live.as_ref().is_some_and(|runtime| runtime.loss_missing) {
                        tracing::info!(%provider, "the next start remakes the missing unit");
                        Mode::Make
                    } else if renew {
                        Mode::Renew
                    } else {
                        Mode::Start
                    }
                }
                Some(runtime_state::CREATING) => {
                    match provider_jobs::open_of_provider(&mut tx, provider)
                        .await?
                        .into_iter()
                        .next()
                    {
                        Some(job) => return Ok(RuntimeStart::Job(Box::new(job))),
                        // Nothing is making it any more: a unit left half made is replaced, like one that
                        // failed.
                        None => {
                            tracing::warn!(%provider, runtime = ?live.as_ref().map(|runtime| runtime.id), "a unit is shown as being made and no job makes it: a start makes a new one");
                            Mode::Make
                        }
                    }
                }
                Some(runtime_state::STOPPING) => {
                    return Err(RuntimeError::Held(Hold::of(HoldWhy::HostSilent)));
                }
                None | Some(_) => Mode::Make,
            };
            if asker == Asker::Turn {
                // What is under way is the answer, as queueing would find it; with nothing under way the last end
                // has been committed, and is read after that.
                if let Some(job) = provider_jobs::open_of_provider(&mut tx, provider)
                    .await?
                    .into_iter()
                    .next()
                {
                    return Ok(RuntimeStart::Job(Box::new(job)));
                }
                if let Some(why) = self.recently_failed(&mut tx, provider).await? {
                    return Err(RuntimeError::Failed(why));
                }
            }
            match provider_provision::queue(&mut tx, now, provider, mode, by).await? {
                provider_jobs::Queued::Made(job) => {
                    tx.commit().await.map_err(DbError::from)?;
                    tracing::info!(%provider, job = %job.id, mode = mode.word(), runtime = ?live.as_ref().map(|runtime| runtime.id), "provider runtime: a job was queued");
                    self.kick();
                    Ok(RuntimeStart::Job(job))
                }
                provider_jobs::Queued::Running(job) => {
                    tracing::info!(%provider, job = %job.id, "provider runtime: a job is under way already");
                    Ok(RuntimeStart::Job(job))
                }
                provider_jobs::Queued::NoProvider => Err(RuntimeError::NotFound),
            }
        })
    }

    // ------------------------------------------------------------ what a turn waits for

    /// What a turn's start sequence does about the runtime of its provider. A provider whose unit is up
    /// lets the sequence go on. One whose unit is stopped, failed or not made is started, and one whose
    /// unit is being made is waited for: the thread says that it waits for the provider, and the sweep
    /// brings the sequence back. A unit that could not be made ends the turn's start, which blocks the
    /// thread as `provider_unavailable` with the reason and keeps the input.
    pub async fn await_provider_runtime(&self, thread: Id) -> Result<Awaited, EngineError> {
        let (turn, provider_id) = {
            let mut conn = self.inner.db.acquire().await?;
            let Some(row) = threads::thread(&mut conn, thread).await? else {
                return Ok(Awaited::Ready);
            };
            let Some(provider) = row.provider_id else {
                return Ok(Awaited::Ready);
            };
            if row.state != thread_state::STARTING {
                return Ok(Awaited::Ready);
            }
            let Some(turn) = threads::active_turn(&mut conn, thread).await? else {
                return Ok(Awaited::Ready);
            };
            if turn.state != turn_state::STARTING {
                return Ok(Awaited::Ready);
            }
            (turn.id, provider)
        };
        let (state, runtime, machine_online, withdrawn) = {
            let mut conn = self.inner.db.begin_snapshot().await?;
            let Some(state) = rows::state(&mut conn, provider_id).await? else {
                return Ok(Awaited::Ready);
            };
            let runtime = rows::live_runtime(&mut conn, provider_id).await?;
            let withdrawn =
                orch_db::queries::runtime_incarnations::provider_withdrawn(&mut conn, provider_id)
                    .await?;
            let online = match state.machine_id {
                Some(machine) => machine_rows::machine_place(&mut conn, machine)
                    .await?
                    .is_some_and(|place| place.online && place.status == "active"),
                None => false,
            };
            (state, runtime, online, withdrawn)
        };
        if withdrawn {
            self.fail_turn_for_provider(thread, turn, "its original runtime is being stopped")
                .await?;
            return Ok(Awaited::Failed);
        }
        if (runtime.is_none() && state.machine_id.is_some())
            || state.deleted_at.is_some()
            || state.status == "disabled"
        {
            return Ok(Awaited::Ready);
        }
        match runtime.as_ref().map(|runtime| runtime.state.as_str()) {
            Some(runtime_state::RUNNING) if state.machine_id.is_some() && machine_online => {
                let mut conn = self.inner.db.acquire().await?;
                if let Some(runtime) = &runtime {
                    env_rows::touch_runtime(&mut conn, runtime.id, self.inner.clock.now()).await?;
                }
                return Ok(Awaited::Ready);
            }
            Some(runtime_state::RUNNING) => {
                // The unit is up as far as the rows say and its connector is not: it is waited for, and
                // the host's word that the unit is gone makes it a failed one, which is made again.
                self.set_step(thread, "provider").await?;
                return Ok(Awaited::Waiting);
            }
            _ => {}
        }
        match self.start_provider_runtime_for_turn(provider_id).await {
            Ok(_) => {}
            Err(RuntimeError::Internal(error)) => return Err(error),
            Err(other) => {
                self.fail_turn_for_provider(thread, turn, &other.to_string())
                    .await?;
                return Ok(Awaited::Failed);
            }
        }
        self.set_step(thread, "provider").await?;
        Ok(Awaited::Waiting)
    }

    /// Why the last attempt to make or start the unit failed, when it did so recently enough that a
    /// turn does not try again by itself.
    async fn recently_failed(
        &self,
        conn: &mut orch_db::Conn,
        provider: Id,
    ) -> Result<Option<String>, EngineError> {
        let Some(job) = provider_jobs::latest_of_provider(conn, provider).await? else {
            return Ok(None);
        };
        if job.kind != provider_jobs::PROVISION
            || !matches!(job.state.as_str(), "failed" | "cancelled")
        {
            return Ok(None);
        }
        let ended = job.finished_at.unwrap_or(job.updated_at);
        let seconds: i64 = setting(
            conn,
            SettingsPlace::Provider(provider),
            keys::RUNTIME_RETRY_AFTER_SECS,
        )
        .await?
        .unwrap_or(300);
        let wait = chrono::Duration::try_seconds(seconds).unwrap_or(chrono::Duration::MAX);
        if self.inner.clock.now() - ended >= wait {
            return Ok(None);
        }
        let said = job
            .error
            .as_ref()
            .and_then(|error| error.get("message"))
            .and_then(orch_types::Json::as_str)
            .unwrap_or("it was cancelled")
            .to_owned();
        Ok(Some(format!("its runtime could not be made: {said}")))
    }

    /// Ends the start of a turn whose provider's runtime cannot be brought up: the turn fails, its input
    /// waits again where it stood, and the thread is blocked as `provider_unavailable` with the reason.
    async fn fail_turn_for_provider(
        &self,
        thread_id: Id,
        turn_id: Id,
        why: &str,
    ) -> Result<(), EngineError> {
        let message = format!("the provider is not available: {why}");
        let mut tx = self.inner.db.begin().await?;
        let finished = {
            let mut unit = Unit::new(&mut tx, self.inner.clock.now());
            let Some(thread) = threads::lock(&mut *unit.conn, thread_id).await? else {
                return Ok(());
            };
            let Some(turn) = threads::turn(&mut *unit.conn, turn_id).await? else {
                return Ok(());
            };
            if turn.state != turn_state::STARTING {
                return Ok(());
            }
            crate::ingest::add_error_item(
                &mut unit,
                thread_id,
                turn.segment_id,
                Some(turn.id),
                "provider_unavailable",
                &message,
                true,
            )
            .await?;
            self.end_turn(
                &mut unit,
                &thread,
                &turn,
                TurnEnd {
                    state: turn_state::FAILED,
                    error: Some(error_json("provider_unavailable", &message, true)),
                    input: InputAfter::Retry { retryable: true },
                    then_block: Some(Blocked {
                        reason: "provider_unavailable",
                        detail: Some(why.to_owned()),
                    }),
                },
            )
            .await?;
            unit.finish().await?
        };
        self.commit(tx, finished).await?;
        Ok(())
    }

    // ------------------------------------------------------------ stopping

    /// Accepts removal of the exact provider unit selected by a host manager. The durable job
    /// owns all machine calls; no transaction is held while its stop or removal is awaited.
    ///
    /// With `force`, the work of the provider's own that is in the way (making or starting its unit, an update, the
    /// removal of another unit) is ended first, an update by its own undo so that the earlier unit is put back
    /// and no second unit is left on its volume. Everything that can refuse is looked at before anything is ended.
    #[expect(
        clippy::too_many_arguments,
        reason = "the request names the host and the unit and carries each choice the manager made"
    )]
    pub async fn remove_host_provider_unit_in(
        &self,
        mut tx: orch_db::Tx,
        principal: &orch_authz::Principal,
        origin: &orch_db::audit::Origin,
        host: Id,
        runtime: Id,
        volumes: bool,
        force: bool,
    ) -> Result<(), RuntimeError> {
        let mut row = env_rows::runtime(&mut tx, runtime)
            .await?
            .filter(|row| row.host_id == host && row.kind == "provider")
            .ok_or(RuntimeError::NotFound)?;
        let provider = row.provider_id.ok_or(RuntimeError::NotFound)?;
        if row.state == runtime_state::REMOVED {
            tx.commit().await.map_err(DbError::from)?;
            return Ok(());
        }
        let now = principal.now().get();
        tracing::info!(%provider, %runtime, %host, volumes, force, state = %row.state, "a host manager asked to remove a provider's unit");
        let mut audited = false;
        if force {
            if orch_db::queries::jobs::changes::provider_hold_besides_own(&mut tx, provider)
                .await?
                .is_some()
            {
                return Err(RuntimeError::Held(Hold::of(HoldWhy::OtherWork)));
            }
            let current = rows::live_runtime(&mut tx, provider)
                .await?
                .is_some_and(|current| current.id == runtime);
            if current {
                let busy = rows::busy(&mut tx, provider).await?.turns;
                if busy > 0 {
                    return Err(RuntimeError::Busy(busy));
                }
            }
            // The decision is written down, with the work that stands in the way, before any of it is ended; the
            // transaction is not held while the host is waited for.
            let in_the_way: Vec<Id> = provider_jobs::open_of_provider(&mut tx, provider)
                .await?
                .into_iter()
                .map(|job| job.id)
                .collect();
            append_removal_audit(
                &mut tx,
                principal,
                origin,
                host,
                serde_json::json!({"host":host,"runtime":runtime,"provider":provider,"volumes":volumes,"force":true,"jobs_in_the_way":in_the_way,"decision":"accepted"}),
            )
            .await?;
            audited = true;
            tx.commit().await.map_err(DbError::from)?;
            let ended = self
                .end_provider_work(
                    provider,
                    principal.user(),
                    crate::provider_force::Forcing::Removal { runtime, volumes },
                )
                .await?;
            tracing::warn!(%provider, %runtime, %host, ended_jobs = ?ended, "work in the way of a forced removal of a provider's unit was ended");
            tx = self.inner.db.begin().await?;
            // An update that was put back may have taken this unit away with it.
            row = env_rows::runtime(&mut tx, runtime)
                .await?
                .ok_or(RuntimeError::NotFound)?;
            if row.state == runtime_state::REMOVED {
                tx.commit().await.map_err(DbError::from)?;
                return Ok(());
            }
        }
        // queue locks the provider, serializing this acceptance with provisioning/recreation.
        match provider_provision::queue_removal_with_options(
            &mut tx,
            now,
            provider,
            runtime,
            volumes,
            Some(principal.user()),
        )
        .await?
        {
            provider_jobs::Queued::Made(_) => {}
            provider_jobs::Queued::Running(job)
                if job.kind == provider_jobs::REMOVE
                    && job
                        .plan
                        .get("runtime")
                        .and_then(Json::as_str)
                        .and_then(|id| id.parse::<Id>().ok())
                        == Some(runtime)
                    && job
                        .plan
                        .get("volumes")
                        .and_then(Json::as_bool)
                        .unwrap_or(true)
                        == volumes =>
            {
                tx.commit().await.map_err(DbError::from)?;
                self.kick();
                return Ok(());
            }
            provider_jobs::Queued::Running(job) => {
                return Err(RuntimeError::Held(hold_of(&job)));
            }
            provider_jobs::Queued::NoProvider => return Err(RuntimeError::NotFound),
        }
        if let Some(job) = orch_db::queries::jobs::changes::provider_hold(&mut tx, provider).await?
        {
            return Err(RuntimeError::Held(hold_of(&job)));
        }
        let current = rows::live_runtime(&mut tx, provider)
            .await?
            .is_some_and(|current| current.id == runtime);
        if current {
            let busy = rows::busy(&mut tx, provider).await?.turns;
            if busy > 0 {
                return Err(RuntimeError::Busy(busy));
            }
            // The next turn must make a unit, never restart this retired unit. A different
            // current runtime is untouched when a manager removes an older kept one.
            self.unit_is_gone(&mut tx, provider, runtime, row.machine_id, now)
                .await?;
        }
        env_rows::retire_runtime(&mut tx, runtime, Some("removed by the host's manager"), now)
            .await?;
        if !audited {
            append_removal_audit(
                &mut tx,
                principal,
                origin,
                host,
                serde_json::json!({"host":host,"runtime":runtime,"provider":provider,"volumes":volumes,"force":false,"decision":"accepted"}),
            )
            .await?;
        }
        tx.commit().await.map_err(DbError::from)?;
        tracing::info!(%provider, %runtime, %host, volumes, force, "the removal of a provider's unit was accepted");
        self.kick();
        Ok(())
    }

    /// Detaches a directory's harnesses or stops its unit and keeps its data. Running turns require
    /// an explicit interruption first.
    pub async fn stop_provider_runtime(
        &self,
        provider: Id,
        interrupt: bool,
        why: StopWhy,
    ) -> Result<(), RuntimeError> {
        self.stop_provider_runtime_with(provider, interrupt, why, false)
            .await
    }

    /// As [`Engine::stop_provider_runtime`]. With `force`, a unit whose host does not confirm its stop is
    /// settled as stopped all the same, the job that works on it is ended, and the host is told to stop
    /// the unit as soon as it can be told.
    pub async fn stop_provider_runtime_with(
        &self,
        provider: Id,
        interrupt: bool,
        why: StopWhy,
        force: bool,
    ) -> Result<(), RuntimeError> {
        if force {
            let StopWhy::Person(by) = why else {
                return Err(RuntimeError::Unavailable(
                    "only a person stops a unit by force".into(),
                ));
            };
            let mut tx = self.inner.db.begin().await?;
            let accepted = self
                .prepare_provider_stop_with(&mut tx, provider, interrupt, by, true)
                .await?;
            tx.commit().await.map_err(DbError::from)?;
            return self.finish_accepted_provider_stop(accepted).await;
        }
        let state = {
            let mut conn = self.inner.db.acquire().await?;
            rows::state(&mut conn, provider)
                .await?
                .ok_or(RuntimeError::NotFound)?
        };
        let directory = orch_db::queries::environment_facts::of_provider(
            &mut *self.inner.db.acquire().await?,
            provider,
        )
        .await?
        .is_some_and(|facts| facts.attaches());
        if directory {
            self.clear_provider_turns(provider, interrupt, why).await?;
            let agents: Vec<Id> = sqlx::query_scalar(
                "SELECT DISTINCT agent_id FROM harnesses WHERE provider_id=$1 AND status='online'",
            )
            .bind(provider)
            .fetch_all(&mut *self.inner.db.acquire().await?)
            .await
            .map_err(DbError::from)?;
            for agent in agents {
                self.stop_harness_at(provider, agent, state.machine_id)
                    .await
                    .map_err(|error| RuntimeError::Host(error.to_string()))?;
            }
            return Ok(());
        }
        let runtime = {
            let mut conn = self.inner.db.acquire().await?;
            rows::live_runtime(&mut conn, provider).await?
        };
        let Some(runtime) = runtime else {
            return Ok(());
        };
        self.stop_provider_unit(provider, runtime.id, interrupt, why, force)
            .await
    }

    /// Stops this unit alone; a host action must never follow a provider onto its newer unit.
    pub(crate) async fn stop_provider_unit(
        &self,
        provider: Id,
        runtime: Id,
        interrupt: bool,
        why: StopWhy,
        force: bool,
    ) -> Result<(), RuntimeError> {
        self.stop_provider_unit_selected(provider, runtime, interrupt, why, force, None)
            .await
    }

    async fn stop_provider_unit_selected(
        &self,
        provider: Id,
        runtime: Id,
        interrupt: bool,
        why: StopWhy,
        force: bool,
        accepted: Option<&SelectedProviderUnit>,
    ) -> Result<(), RuntimeError> {
        let mut conn = self.inner.db.acquire().await?;
        let runtime = env_rows::runtime(&mut conn, runtime)
            .await?
            .filter(|runtime| runtime.provider_id == Some(provider))
            .ok_or(RuntimeError::NotFound)?;
        let original_source =
            orch_db::queries::runtime_incarnations::current(&mut conn, runtime.id)
                .await?
                .ok_or(RuntimeError::NotFound)?;
        if accepted.is_some_and(|accepted| {
            accepted.runtime != runtime.id
                || accepted.host != runtime.host_id
                || (accepted.control.source() != original_source
                    && !original_source
                        .incarnation
                        .is_some_and(|id| accepted.control.pending().contains(&id)))
        }) {
            return Err(RuntimeError::Unavailable(
                "the provider native start selected by the decision changed".into(),
            ));
        }
        if runtime.state == runtime_state::RETIRED && force {
            return Err(RuntimeError::Held(Hold::of(HoldWhy::Replaced)));
        }
        if runtime.state == runtime_state::RETIRED {
            return Err(RuntimeError::Unavailable("the Provider unit selected by this Stop was replaced; its kept Host action is separate".into()));
        }
        let state = rows::state(&mut conn, provider)
            .await?
            .ok_or(RuntimeError::NotFound)?;
        if let Some(accepted) = accepted
            && (!accepted
                .registration
                .matches(&mut conn, &accepted.control)
                .await?
                || !orch_db::queries::runtime_controls::is_current(&mut conn, &accepted.control)
                    .await?)
        {
            return Err(RuntimeError::Unavailable(
                "the original provider registration or control changed".into(),
            ));
        }
        let current = rows::live_runtime(&mut conn, provider).await?;
        if current.is_none_or(|current| current.id != runtime.id) {
            // A unit that an update under way made to replace the provider's: stopping it by force ends the update.
            let open = provider_jobs::open_of_provider(&mut conn, provider).await?;
            drop(conn);
            if force && let StopWhy::Person(by) = why {
                self.end_provider_work(
                    provider,
                    by,
                    crate::provider_force::Forcing::Stop {
                        runtime: runtime.id,
                    },
                )
                .await?;
                return Ok(());
            }
            return Err(RuntimeError::Held(match open.first() {
                Some(job) => hold_of(job),
                None => Hold::of(HoldWhy::OtherWork),
            }));
        }
        drop(conn);
        tracing::info!(%provider, runtime = %runtime.id, state = %runtime.state, force, "a stop of a provider's unit was asked");
        if force {
            return self
                .stop_by_force(
                    provider,
                    &runtime,
                    interrupt,
                    why,
                    accepted.map(|unit| &unit.control),
                )
                .await;
        }
        match runtime.state.as_str() {
            runtime_state::STOPPED | runtime_state::FAILED => {
                // A stop a person forced keeps its word until the host has said that it stopped the unit.
                if runtime.state_detail.as_deref() == Some(rows::STOPPED_FORCED) {
                    return Ok(());
                }
                let mut tx = self.inner.db.begin().await?;
                rows::lock(&mut tx, provider)
                    .await?
                    .ok_or(RuntimeError::NotFound)?;
                let current = rows::live_runtime(&mut tx, provider).await?;
                if current
                    .as_ref()
                    .is_none_or(|current| current.id != runtime.id)
                    || orch_db::queries::runtime_incarnations::current(&mut tx, runtime.id).await?
                        != Some(original_source)
                {
                    return Err(RuntimeError::Unavailable("the original stopped Provider unit changed before its outcome was recorded".into()));
                }
                let terminal = orch_db::queries::runtime_incarnations::terminal(
                    &mut tx,
                    runtime.id,
                    original_source,
                )
                .await?;
                if let Some(accepted) = accepted
                    && (!accepted
                        .registration
                        .matches(&mut tx, &accepted.control)
                        .await?
                        || !orch_db::queries::runtime_controls::is_current(
                            &mut tx,
                            &accepted.control,
                        )
                        .await?)
                {
                    return Err(RuntimeError::Unavailable("the original accepted Provider Stop changed before its outcome was recorded".into()));
                }
                let original = match accepted {
                    Some(accepted) => accepted.control.clone(),
                    None => {
                        orch_db::queries::runtime_controls::accept(
                            &mut tx,
                            runtime.id,
                            orch_types::new_id(),
                        )
                        .await?
                    }
                };
                let by = match why {
                    StopWhy::Person(by) => Some(by),
                    StopWhy::Idle => None,
                };
                if !self
                    .admit_provider_unit_stop(&mut tx, provider, runtime.id, &original, by)
                    .await?
                {
                    return Err(RuntimeError::Unavailable(
                        "the original pending unit changed before Stop admission".into(),
                    ));
                }
                if !original.pending().is_empty() {
                    tx.commit().await.map_err(DbError::from)?;
                    return self.finish_provider_stop(provider, runtime.id).await;
                }
                let target = if accepted.is_some() && terminal {
                    runtime_state::STOPPED
                } else {
                    runtime.state.as_str()
                };
                env_rows::set_runtime_state(
                    &mut tx,
                    runtime.id,
                    &[runtime.state.as_str()],
                    target,
                    Some(why.detail()),
                    self.inner.clock.now(),
                )
                .await?;
                tx.commit().await.map_err(DbError::from)?;
                return Ok(());
            }
            runtime_state::RUNNING | runtime_state::CREATING | runtime_state::STOPPING => {}
            other => {
                return Err(RuntimeError::Unavailable(format!("its runtime is {other}")));
            }
        }
        if why == StopWhy::Idle && !self.runtime_is_idle(&state, &runtime).await? {
            return Ok(());
        }
        let control = {
            let mut tx = self.inner.db.begin().await?;
            let registered = rows::lock(&mut tx, provider)
                .await?
                .ok_or(RuntimeError::NotFound)?;
            let observed =
                orch_db::queries::runtime_incarnations::current(&mut tx, runtime.id).await?;
            let same_original = observed == Some(original_source)
                || if let Some(accepted) = accepted {
                    orch_db::queries::runtime_controls::owns_current_source(
                        &mut tx,
                        &accepted.control,
                    )
                    .await?
                } else {
                    false
                };
            let registration_changed = if let Some(accepted) = accepted {
                !accepted
                    .registration
                    .matches(&mut tx, &accepted.control)
                    .await?
            } else {
                registered.owner_id != state.owner_id
                    || registered.home_id != state.home_id
                    || registered.org_id != state.org_id
                    || registered.machine_id != state.machine_id
                    || registered.agent_id != state.agent_id
                    || registered.harness_kind != state.harness_kind
            };
            if registration_changed
                || rows::live_runtime(&mut tx, provider)
                    .await?
                    .is_none_or(|current| current.id != runtime.id)
                || !same_original
            {
                return Err(RuntimeError::Unavailable(
                    "the original provider registration or native start changed".into(),
                ));
            }
            if !interrupt {
                let running = rows::busy(&mut tx, provider).await?.turns;
                if running > 0 {
                    return Err(RuntimeError::Busy(running));
                }
            }
            let pending = orch_db::queries::runtime_incarnations::stop(&mut tx, runtime.id).await?;
            let control = if let Some(accepted) = accepted {
                if !accepted
                    .registration
                    .matches(&mut tx, &accepted.control)
                    .await?
                    || !orch_db::queries::runtime_controls::is_current(&mut tx, &accepted.control)
                        .await?
                {
                    return Err(RuntimeError::Unavailable(
                        "a newer provider control superseded the accepted Stop".into(),
                    ));
                }
                accepted.control.clone()
            } else if let Some(pending) = pending
                && pending.source == original_source
                && orch_db::queries::runtime_controls::is_current(&mut tx, &pending.control).await?
                && pending
                    .registration
                    .matches(&mut tx, &pending.control)
                    .await?
                && crate::commands::provider_unit::reusable(
                    &mut tx,
                    self.inner.clock.as_ref(),
                    provider,
                    &pending,
                )
                .await?
            {
                pending.control
            } else {
                orch_db::queries::runtime_controls::accept(
                    &mut tx,
                    runtime.id,
                    orch_types::new_id(),
                )
                .await?
            };
            let by = match why {
                StopWhy::Person(by) => Some(by),
                StopWhy::Idle => None,
            };
            if !self
                .admit_provider_unit_stop(&mut tx, provider, runtime.id, &control, by)
                .await?
            {
                return Err(RuntimeError::Unavailable(
                    "the original creating unit could not be stopped".into(),
                ));
            }
            tx.commit().await.map_err(DbError::from)?;
            control
        };
        self.clear_provider_turns(provider, interrupt, why).await?;
        let began = {
            let mut tx = self.inner.db.begin().await?;
            let registered = rows::lock(&mut tx, provider)
                .await?
                .ok_or(RuntimeError::NotFound)?;
            let registration_changed = if let Some(accepted) = accepted {
                !accepted
                    .registration
                    .matches(&mut tx, &accepted.control)
                    .await?
            } else {
                registered.owner_id != state.owner_id
                    || registered.home_id != state.home_id
                    || registered.org_id != state.org_id
                    || registered.machine_id != state.machine_id
                    || registered.agent_id != state.agent_id
                    || registered.harness_kind != state.harness_kind
            };
            if registration_changed
                || rows::live_runtime(&mut tx, provider)
                    .await?
                    .is_none_or(|current| current.id != runtime.id)
                || !orch_db::queries::runtime_controls::owns_current_source(&mut tx, &control)
                    .await?
            {
                return Err(RuntimeError::Unavailable(
                    "the original provider registration or native start changed during stop preparation".into(),
                ));
            }
            let changed = orch_db::queries::runtime_incarnations::begin_stop(
                &mut tx,
                runtime.id,
                &control,
                self.inner.clock.now(),
            )
            .await?;
            if changed {
                let pending = orch_db::queries::runtime_incarnations::stop(&mut tx, runtime.id)
                    .await?
                    .ok_or_else(|| {
                        RuntimeError::Unavailable("the original pending Stop disappeared".into())
                    })?;
                if let Some(command) = crate::commands::provider_unit::pending(
                    &mut tx,
                    self.inner.clock.as_ref(),
                    provider,
                    &pending,
                )
                .await?
                {
                    let command = serde_json::to_value(command).map_err(EngineError::from)?;
                    if !orch_db::queries::runtime_incarnations::bind_provider_command(
                        &mut tx, &pending, &command,
                    )
                    .await?
                    {
                        return Err(RuntimeError::Unavailable(
                            "the original pending Stop changed before its command was retained"
                                .into(),
                        ));
                    }
                }
                env_rows::set_runtime_state(
                    &mut tx,
                    runtime.id,
                    &[runtime_state::STOPPING],
                    runtime_state::STOPPING,
                    Some(why.detail()),
                    self.inner.clock.now(),
                )
                .await?;
            }
            tx.commit().await.map_err(DbError::from)?;
            changed
        };
        if !began {
            return Err(RuntimeError::Unavailable(format!(
                "its runtime is {}",
                runtime.state
            )));
        }
        self.finish_provider_stop(provider, runtime.id).await
    }

    /// Carries a stop through: the host stops the unit, and the rows say it. A stop that a process that
    /// died began is finished by the schedule with this.
    pub(crate) async fn finish_provider_stop(
        &self,
        provider: Id,
        runtime: Id,
    ) -> Result<(), RuntimeError> {
        let (row, host) = {
            let mut conn = self.inner.db.acquire().await?;
            let Some(row) = env_rows::runtime(&mut conn, runtime).await? else {
                return Ok(());
            };
            let host = host_rows::host(&mut conn, row.host_id).await?;
            (row, host)
        };
        if row.state != runtime_state::STOPPING {
            return Ok(());
        }
        if host.is_none() {
            return Err(RuntimeError::Host("the host is gone".to_owned()));
        }
        let stop = {
            let mut conn = self.inner.db.begin().await?;
            rows::lock(&mut conn, provider).await?;
            let stop = orch_db::queries::runtime_incarnations::stop(&mut conn, runtime)
                .await?
                .ok_or_else(|| {
                    RuntimeError::Unavailable(
                        "the provider stop has no original native source".into(),
                    )
                })?;
            if !stop.ready {
                return Ok(());
            }
            if !orch_db::queries::runtime_controls::owns_current_source(&mut conn, &stop.control)
                .await?
                || !stop.registration.matches(&mut conn, &stop.control).await?
            {
                return Err(RuntimeError::Unavailable(
                    "the original provider native start or control changed".into(),
                ));
            }
            let stop =
                if stop.producer == orch_db::queries::runtime_incarnations::StopProducer::Unbound {
                    orch_db::queries::runtime_incarnations::retry_stop(&mut conn, &stop)
                        .await?
                        .unwrap_or(stop)
                } else {
                    stop
                };
            conn.commit().await.map_err(DbError::from)?;
            stop
        };
        let mut command =
            if stop.producer != orch_db::queries::runtime_incarnations::StopProducer::Unbound {
                crate::commands::provider_unit::restore(provider, &stop)?
            } else {
                Outgoing::new(
                    stop.id,
                    stop.control.machine(),
                    SerialKey::Runtime(runtime),
                    &NodeRuntimeStop {
                        runtime_id: runtime,
                        reason: None,
                    },
                )
                .map_err(EngineError::from)?
            };
        command = command.with_native_target(crate::commands::provider_unit::target(&stop));
        let id = command.id;
        tracing::info!(%provider, %runtime, host = %row.host_id, command = %id, "the host is asked to stop the unit of a provider's runtime");
        let already_finished = stop.producer
            != orch_db::queries::runtime_incarnations::StopProducer::Unbound
            && self
                .inner
                .commands
                .status(id)
                .await
                .map_err(EngineError::from)?
                .is_some_and(|info| info.stage == crate::commands::Stage::Over);
        if already_finished {
            let original = self
                .inner
                .commands
                .retained_command(id)
                .await
                .map_err(EngineError::from)?
                .ok_or_else(|| {
                    RuntimeError::Unavailable(
                        "the completed Stop lost its original native command".into(),
                    )
                })?;
            if original.machine != command.machine
                || original.kind != command.kind.as_str()
                || original.key.as_deref() != command.key.wire().as_deref()
                || original.body != command.body
            {
                return Err(RuntimeError::Unavailable(
                    "the completed command does not confirm this original Stop".into(),
                ));
            }
        }
        if !already_finished {
            if stop.producer
                == orch_db::queries::runtime_incarnations::StopProducer::ProviderStopRefused
            {
                return Ok(());
            }
            if let Err(error) = self.inner.commands.issue(command).await {
                if stop.producer
                    == orch_db::queries::runtime_incarnations::StopProducer::ProviderStop
                {
                    let mut refused = self.inner.db.begin().await?;
                    rows::lock(&mut refused, provider).await?;
                    orch_db::queries::runtime_incarnations::refuse_provider_command(
                        &mut refused,
                        &stop,
                    )
                    .await?;
                    refused.commit().await.map_err(DbError::from)?;
                }
                return Err(EngineError::from(error).into());
            }
        }
        let waited = tokio::time::timeout(
            self.inner.config.hosting.stop_wait,
            self.inner.commands.wait(id),
        )
        .await;
        let now = self.inner.clock.now();
        let mut tx = self.inner.db.begin().await?;
        rows::lock(&mut tx, provider).await?;
        if let Ok(Ok(Outcome::Succeeded(result))) = &waited
            && orch_db::queries::runtime_controls::bind_stopped(
                &mut tx,
                &stop.control,
                id,
                result,
                Some(&stop.registration),
            )
            .await?
            .is_none()
        {
            tx.commit().await.map_err(DbError::from)?;
            return Err(RuntimeError::Unavailable(
                "the canonical Stop belongs to an older original; its data was kept".into(),
            ));
        }

        let current = env_rows::runtime(&mut tx, runtime).await?;
        if current.is_some()
            && (!orch_db::queries::runtime_controls::owns_current_source(&mut tx, &stop.control)
                .await?
                || !stop.registration.matches(&mut tx, &stop.control).await?)
        {
            return Err(RuntimeError::Unavailable(
                "the old stop reply does not confirm the current provider native start or control"
                    .into(),
            ));
        }
        if current
            .as_ref()
            .is_none_or(|current| current.state != runtime_state::STOPPING)
        {
            tx.commit().await.map_err(DbError::from)?;
            return Ok(());
        }
        if orch_db::queries::runtime_incarnations::stop(&mut tx, runtime)
            .await?
            .as_ref()
            != Some(&stop)
        {
            return Err(RuntimeError::Unavailable(
                "the old reply does not confirm the current provider stop".into(),
            ));
        }
        // A host that has no such unit has nothing left to stop: the unit is stopped, and the host's word
        // that it has none is written down, so that the next start makes a unit and does not start one.
        let missing = matches!(
            &waited,
            Ok(Ok(Outcome::Failed(error)))
                if error.code == orch_link_contract::commands::ErrorCode::NotFound.as_str()
        );
        let missing = missing
            && stop.command_row(&mut tx).await?.is_some_and(|row| {
                row.state == "failed"
                    && row
                        .error
                        .as_ref()
                        .and_then(|value| value.get("code"))
                        .and_then(Json::as_str)
                        == Some(orch_link_contract::commands::ErrorCode::NotFound.as_str())
            });
        let stopped = missing || matches!(&waited, Ok(Ok(Outcome::Succeeded(_))));
        match waited {
            _ if stopped => {
                let detail = env_rows::runtime(&mut tx, runtime)
                    .await?
                    .and_then(|runtime| runtime.state_detail);
                let moved = env_rows::set_runtime_state(
                    &mut tx,
                    runtime,
                    &[runtime_state::STOPPING],
                    runtime_state::STOPPED,
                    detail.as_deref(),
                    now,
                )
                .await?;
                if moved && missing {
                    env_rows::set_unit_missing(&mut tx, runtime, true).await?;
                }
                if moved
                    && rows::live_runtime(&mut tx, provider)
                        .await?
                        .is_some_and(|current| current.id == runtime)
                {
                    self.unit_is_gone(&mut tx, provider, runtime, row.machine_id, now)
                        .await?;
                }
                tx.commit().await.map_err(DbError::from)?;
                tracing::info!(%provider, %runtime, host = %row.host_id, missing, "the unit of a provider's runtime is stopped");
                Ok(())
            }
            Ok(Ok(Outcome::Failed(error))) => {
                env_rows::set_runtime_state(
                    &mut tx,
                    runtime,
                    &[runtime_state::STOPPING],
                    runtime_state::STOPPING,
                    Some(&format!(
                        "Stop unconfirmed: {}: {}",
                        error.code, error.detail
                    )),
                    now,
                )
                .await?;
                tx.commit().await.map_err(DbError::from)?;
                tracing::warn!(%provider, %runtime, host = %row.host_id, code = %error.code, reason = %error.detail, "the host refused to stop the unit of a provider's runtime; its stop is unconfirmed");
                Err(RuntimeError::Host(format!(
                    "{}: {}",
                    error.code, error.detail
                )))
            }
            Ok(Ok(_)) | Ok(Err(_)) | Err(_) => {
                // The schedule rejoins this phase, rotating only a durably expired unbound command.
                env_rows::set_runtime_state(
                    &mut tx,
                    runtime,
                    &[runtime_state::STOPPING],
                    runtime_state::STOPPING,
                    row.state_detail.as_deref(),
                    now,
                )
                .await?;
                tx.commit().await.map_err(DbError::from)?;
                tracing::warn!(%provider, %runtime, host = %row.host_id, reason = "the host did not answer in time", "the unit of a provider's runtime stands as being stopped; the stop is asked again");
                Err(RuntimeError::Held(Hold::of(HoldWhy::HostSilent)))
            }
        }
    }

    /// Detaches a gone current unit and clears its connector's harnesses and sessions.
    /// A noncurrent candidate cannot detach or invalidate another unit's connector.
    pub(crate) async fn unit_is_gone(
        &self,
        conn: &mut orch_db::Conn,
        provider: Id,
        runtime: Id,
        machine: Option<Id>,
        now: DateTime<Utc>,
    ) -> Result<(), EngineError> {
        // A creating successor initially inherits the old machine. Publication is the
        // existing current runtime identity, checked while the provider row is locked.
        // Every caller keeps this lock in its action transaction through cleanup.
        let state = rows::lock(conn, provider).await?;
        let current = rows::live_runtime(conn, provider).await?;
        let is_current = current.as_ref().is_some_and(|row| row.id == runtime);
        if is_current {
            rows::set_machine(conn, provider, None, now).await?;
        }
        if let Some(machine) = machine {
            // A failed candidate cannot take the other current unit's inherited connector
            // offline. Keep a still-attached association even if no live row was found.
            let attached_elsewhere = !is_current
                && (state
                    .as_ref()
                    .is_some_and(|row| row.machine_id == Some(machine))
                    || current
                        .as_ref()
                        .is_some_and(|row| row.machine_id == Some(machine)));
            if !attached_elsewhere {
                machine_rows::set_machine_harnesses_offline(conn, machine, now).await?;
                lock(&self.inner.sessions).machine_lost(machine);
            }
        }
        Ok(())
    }

    /// Makes sure no turn runs on a provider: it fails when there is one and the request did not say to
    /// interrupt; otherwise the turns are asked to stop, and waited for.
    pub(crate) async fn clear_provider_turns(
        &self,
        provider: Id,
        interrupt: bool,
        why: StopWhy,
    ) -> Result<(), RuntimeError> {
        let running = {
            let mut conn = self.inner.db.acquire().await?;
            rows::busy(&mut conn, provider).await?.turns
        };
        if running == 0 {
            return Ok(());
        }
        let by = match why {
            StopWhy::Person(by) if interrupt => by,
            _ => return Err(RuntimeError::Busy(running)),
        };
        let bound = {
            let mut conn = self.inner.db.acquire().await?;
            rows::threads_with_turns(&mut conn, provider).await?
        };
        for thread in bound {
            let mut tx = self.inner.db.begin().await?;
            let finished = {
                let mut unit = Unit::new(&mut tx, self.inner.clock.now());
                if threads::lock(&mut *unit.conn, thread).await?.is_none() {
                    continue;
                }
                if let Some(turn) = threads::active_turn(&mut *unit.conn, thread).await? {
                    let seq = unit.stamp(thread).await?;
                    threads::mark_interrupted_by(&mut *unit.conn, turn.id, by, seq).await?;
                    unit.wake(thread);
                }
                unit.finish().await?
            };
            self.commit(tx, finished).await?;
            self.drive_interrupt(thread).await?;
        }
        let wait = self.inner.config.interrupt_force + INTERRUPT_MARGIN;
        let began = tokio::time::Instant::now();
        loop {
            let left = {
                let mut conn = self.inner.db.acquire().await?;
                rows::busy(&mut conn, provider).await?.turns
            };
            if left == 0 {
                return Ok(());
            }
            if began.elapsed() >= wait {
                return Err(RuntimeError::Busy(left));
            }
            tokio::time::sleep(STOP_LOOK_EVERY).await;
        }
    }

    // ------------------------------------------------------------ being idle

    /// How long the runtime of a provider may be left without a turn, a lease, a session or a sign-in
    /// under way before it is stopped: the provider's own `runtime.idle_stop_minutes`, else what its home
    /// resolves. Zero never stops it.
    async fn idle_minutes(&self, provider: Id) -> Result<i64, EngineError> {
        let mut conn = self.inner.db.acquire().await?;
        Ok(setting::<i64>(
            &mut conn,
            SettingsPlace::Provider(provider),
            keys::RUNTIME_IDLE_STOP_MINUTES,
        )
        .await?
        .unwrap_or(0))
    }

    /// Whether the runtime has been idle for as long as its provider's setting allows: nothing is under
    /// way on it (no turn, no lease, no session, no sign-in that waits for the person) and the last
    /// thing that was is longer ago than the timeout.
    async fn runtime_is_idle(
        &self,
        provider: &State,
        runtime: &RuntimeFull,
    ) -> Result<bool, EngineError> {
        let minutes = self.idle_minutes(provider.id).await?;
        if minutes <= 0 {
            return Ok(false);
        }
        let mut conn = self.inner.db.acquire().await?;
        let busy = rows::busy(&mut conn, provider.id).await?;
        if busy.turns > 0
            || busy.leases > 0
            || crate::background_wake::running(&mut conn, None, Some(provider.id), None).await?
        {
            return Ok(false);
        }
        let signing_in = provider
            .login_state
            .as_ref()
            .and_then(|state| state.get("state"))
            .and_then(orch_types::Json::as_str)
            .is_some_and(|word| matches!(word, "starting" | "awaiting_user"));
        if signing_in || provider.login_pending.is_some() {
            return Ok(false);
        }
        let seen = rows::activity_at(&mut conn, provider.id).await?;
        let last = [runtime.last_active_at, seen, Some(runtime.created_at)]
            .into_iter()
            .flatten()
            .max()
            .unwrap_or(runtime.created_at);
        Ok(self.inner.clock.now() - last >= chrono::Duration::minutes(minutes))
    }

    // ------------------------------------------------------------ with the provider

    /// Says that the unit of a provider's runtime failed, in a sentence: the provider says why it is not
    /// ready, and a sign-in that waited for the unit is forgotten with its secrets. Without a `detail` the
    /// provider keeps its status and what it says (a person ended the work that made the unit), and only the
    /// sign-in is forgotten.
    pub(crate) async fn runtime_failed(
        &self,
        provider: Id,
        detail: Option<&str>,
        now: DateTime<Utc>,
    ) -> Result<(), EngineError> {
        let mut tx = self.inner.db.begin().await?;
        let mut forgotten = None;
        if let Some(state) = rows::lock(&mut tx, provider).await?
            && state.deleted_at.is_none()
        {
            forgotten = state
                .login_pending
                .as_deref()
                .and_then(|bytes| {
                    serde_json::from_slice::<crate::provider_setup::Pending>(bytes).ok()
                })
                .map(|pending| pending.method);
            rows::delete_login_secrets(&mut tx, provider, rows::LOGIN_SECRET_PREFIX).await?;
            rows::clear_pending(&mut tx, provider).await?;
            if let Some(detail) = detail
                && matches!(state.status.as_str(), "needs_setup" | "ready" | "exhausted")
            {
                orch_db::queries::resources::keeper::move_status(
                    &mut tx,
                    provider,
                    &["needs_setup", "ready", "exhausted"],
                    "needs_setup",
                    Some(detail),
                    now,
                )
                .await?;
            }
        }
        tx.commit().await.map_err(DbError::from)?;
        // The person who began a sign-in that waited for the unit is told that it will not go on.
        if let Some(method) = forgotten {
            self.note_login(
                provider,
                &serde_json::json!({
                    "state": "failed", "method": method, "shows": [], "asks": null,
                    "expires_at": null,
                    "error": match detail {
                        Some(detail) => format!("the provider's runtime could not be made ready: {detail}"),
                        None => "the work that was making the provider's runtime was ended by a person".to_owned(),
                    },
                }),
            )
            .await?;
        }
        self.reevaluate_provider(provider).await?;
        Ok(())
    }

    // ------------------------------------------------------------ the schedule

    /// What the schedule does about providers' runtimes at its own pace: finishes the stops a process that
    /// died began, stops the idle, starts the removal of what was retired, takes the sign-in that waits
    /// for a unit that is up, forgets the one that waited too long, ends the sign-in that nobody finished,
    /// looks at the facts after a sign-in that completed, and tells of a token that is about to lapse.
    pub(crate) fn reap_provider_runtimes(&self) -> BoxFuture<'_, Result<(), EngineError>> {
        Box::pin(async move {
            self.finish_stale_provider_stops().await?;
            self.stop_idle_providers().await?;
            self.start_due_provider_removals().await?;
            self.take_waiting_sign_ins().await?;
            self.look_after_sign_ins().await?;
            self.watch_token_ends().await?;
            self.refresh_due_provider_facts().await?;
            Ok(())
        })
    }

    async fn finish_stale_provider_stops(&self) -> Result<(), EngineError> {
        let wait =
            chrono::Duration::from_std(self.inner.config.hosting.stop_wait).unwrap_or_default();
        let before = self.inner.clock.now() - wait - wait;
        let stale = {
            let mut conn = self.inner.db.acquire().await?;
            rows::stale_stops(&mut conn, before, REAP_BATCH).await?
        };
        for runtime in stale {
            if let Some(provider) = runtime.provider_id {
                let engine = self.clone();
                tokio::spawn(async move {
                    if let Err(error) = engine.finish_provider_stop(provider, runtime.id).await {
                        tracing::warn!(%error, %provider, "a stop of a provider's runtime that was begun could not be finished");
                    }
                });
            }
        }
        Ok(())
    }

    async fn stop_idle_providers(&self) -> Result<(), EngineError> {
        let running = {
            let mut conn = self.inner.db.acquire().await?;
            rows::running(&mut conn, REAP_BATCH).await?
        };
        for runtime in running {
            let Some(provider) = runtime.provider_id else {
                continue;
            };
            let state = {
                let mut conn = self.inner.db.acquire().await?;
                rows::state(&mut conn, provider).await?
            };
            let Some(state) = state.filter(|state| state.deleted_at.is_none()) else {
                continue;
            };
            if !self.runtime_is_idle(&state, &runtime).await? {
                continue;
            }
            // A stop of this one that an earlier look began is not over: asking again before it has
            // answered is a second command to stop the same unit.
            if !lock(&self.inner.stopping).insert(provider) {
                continue;
            }
            let engine = self.clone();
            tokio::spawn(async move {
                let stopped = engine
                    .stop_provider_runtime(provider, false, StopWhy::Idle)
                    .await;
                lock(&engine.inner.stopping).remove(&provider);
                if let Err(error) = stopped {
                    tracing::debug!(%error, %provider, "an idle provider's runtime was not stopped");
                }
            });
        }
        Ok(())
    }

    async fn start_due_provider_removals(&self) -> Result<(), EngineError> {
        let now = self.inner.clock.now();
        let retired = {
            let mut conn = self.inner.db.acquire().await?;
            rows::retired_due(&mut conn, now, REAP_BATCH).await?
        };
        let mut queued = false;
        for runtime in retired {
            let Some(provider) = runtime.provider_id else {
                continue;
            };
            let mut tx = self.inner.db.begin().await?;
            match provider_provision::queue_removal(&mut tx, now, provider, runtime.id).await? {
                provider_jobs::Queued::Made(_) => {
                    tx.commit().await.map_err(DbError::from)?;
                    queued = true;
                }
                provider_jobs::Queued::Running(_) | provider_jobs::Queued::NoProvider => {}
            }
        }
        if queued {
            self.kick();
        }
        Ok(())
    }
}

// ---------------------------------------------------------------- what the rest of the system asks

/// Whether a turn on this provider finds its runtime not up and starts it: the provider is a managed
/// one that is not deleted or switched off, and has no machine that is there. Pre-flight does not ask
/// such a provider's machine; the start of the turn does what is needed.
pub(crate) async fn waits_for_runtime(
    conn: &mut orch_db::Conn,
    provider: &machine_rows::ProviderRow,
) -> Result<bool, EngineError> {
    let paused: bool =
        sqlx::query_scalar("SELECT runtime_unavailable IS NOT NULL FROM providers WHERE id=$1")
            .bind(provider.id)
            .fetch_one(&mut *conn)
            .await
            .map_err(DbError::from)?;
    if paused {
        return Ok(false);
    }
    if provider.deleted_at.is_some() || provider.status == "disabled" {
        return Ok(false);
    }
    if orch_db::queries::provider_connections::environment(conn, provider.id)
        .await?
        .is_some()
    {
        return Ok(false);
    }
    if orch_db::queries::environment_facts::of_provider(conn, provider.id)
        .await?
        .is_some_and(|facts| facts.attaches())
    {
        return Ok(false);
    }
    if provider.machine_id.is_some() && rows::live_runtime(conn, provider.id).await?.is_none() {
        return Ok(false);
    }
    let Some(machine) = provider.machine_id else {
        return Ok(true);
    };
    Ok(!machine_rows::machine_place(conn, machine)
        .await?
        .is_some_and(|place| {
            place.online && place.status == "active" && place.deleted_at.is_none()
        }))
}

/// Retires the runtime of a provider that is deleted, in the caller's transaction: its unit and its
/// `state` volume, with the sign-in in it, wait for the reaper to remove them. Returns the runtime that
/// was retired.
pub async fn retire_runtime(
    conn: &mut orch_db::Conn,
    provider: Id,
    now: DateTime<Utc>,
) -> Result<Option<Id>, EngineError> {
    let Some(runtime) = rows::live_runtime(conn, provider).await? else {
        return Ok(None);
    };
    env_rows::retire_runtime(conn, runtime.id, Some("its provider was deleted"), now).await?;
    rows::set_machine(conn, provider, None, now).await?;
    rows::delete_login_secrets(conn, provider, rows::LOGIN_SECRET_PREFIX).await?;
    rows::clear_pending(conn, provider).await?;
    Ok(Some(runtime.id))
}

impl Engine {
    /// What follows a job about a provider's runtime that ended: the threads that waited for the
    /// provider look again, and the sign-in that waited for the unit is given to its harness, or
    /// forgotten when the unit was not made.
    pub(crate) async fn after_provider_job(&self, row: &JobRow, provider: Id) {
        if let Err(error) = self.reevaluate_provider(provider).await {
            tracing::warn!(%error, %provider, "the threads of a provider could not be woken");
        }
        if let Err(error) = self.reevaluate_starts_waiting_for_provider(provider).await {
            tracing::warn!(%error, %provider, "the threads that waited for the unit of a provider could not be woken");
        }
        if row.kind != provider_jobs::PROVISION {
            return;
        }
        let ended = match self.inner.db.acquire().await {
            Ok(mut conn) => orch_db::queries::jobs::job(&mut conn, row.id)
                .await
                .ok()
                .flatten(),
            Err(_) => None,
        };
        let Some(ended) = ended else {
            return;
        };
        if ended.state == orch_db::queries::jobs::state::SUCCEEDED {
            if let Err(error) = self.deliver_sign_in(provider).await {
                tracing::warn!(%error, %provider, "a sign-in that waited for the unit could not be given to the harness");
            }
            // Renewal has already performed the immediate read in its refresh phase.
            if ended.plan.get("mode").and_then(orch_types::Json::as_str)
                != Some(crate::jobs::provider_provision::Mode::Renew.word())
                && let Err(error) = self.refresh_provider_after_job(provider).await
            {
                tracing::debug!(%error,%provider,"provider facts were not available after its runtime started");
            }
            let selected = match self.inner.db.acquire().await {
                Ok(mut conn) => machine_rows::provider(&mut conn, provider)
                    .await
                    .ok()
                    .flatten()
                    .is_some_and(|row| {
                        row.sources
                            .get("models")
                            .is_some_and(|choice| !choice.is_null())
                    }),
                Err(_) => false,
            };
            if selected
                && let Err(error) = self.discover_provider_models_for_read(provider, true).await
            {
                tracing::debug!(%error,%provider,"provider models were not available after its runtime started");
            }
        } else {
            let said = ended
                .error
                .as_ref()
                .and_then(|error| error.get("message"))
                .and_then(orch_types::Json::as_str)
                .unwrap_or("it was cancelled")
                .to_owned();
            // Work that a person ended by forcing a stop or a removal is not a failure of the runtime: the provider
            // keeps what it says, and only a sign-in that waited for the unit is forgotten.
            let ended_by_person = ended
                .error
                .as_ref()
                .and_then(|error| error.get("code"))
                .and_then(orch_types::Json::as_str)
                == Some("overruled");
            tracing::warn!(%provider, job = %row.id, state = %ended.state, reason = %said, ended_by_person, "provider runtime: its job ended without a runtime that is ready");
            let detail =
                (!ended_by_person).then(|| format!("its runtime could not be made: {said}"));
            if let Err(error) = self
                .runtime_failed(provider, detail.as_deref(), self.inner.clock.now())
                .await
            {
                tracing::warn!(%error, %provider, "a sign-in that waited for a unit that did not come up could not be forgotten");
            }
        }
    }

    /// Applies the failed unit's cleanup by its actual runtime identity, preserving another
    /// current unit even while a successor still shares its connector.
    pub(crate) async fn provider_unit_failed(
        &self,
        conn: &mut orch_db::Conn,
        provider: Id,
        runtime: Id,
        machine: Option<Id>,
        now: DateTime<Utc>,
    ) -> Result<(), EngineError> {
        self.unit_is_gone(conn, provider, runtime, machine, now)
            .await
    }
}
