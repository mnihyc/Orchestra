//! A machine's sign-in becomes a provider in one place.
//!
//! The machine reports a program that says it is signed in (`provider.found`), or the person presses "Use this
//! sign-in"; either way the provider that comes of it is the same: named "<Program> on <machine>", owned by the
//! machine's owner, with its audit row, on the profile the machine keeps for the program, and, once it is
//! committed, asked once with the models the program lists switched on. [`make`] is the row and its audit lines;
//! [`finish`] is what follows the commit.

use crate::backplane::ApplyError;
use crate::middleware::requests::{ApiError, ApiResult};
use crate::routes::access::page::same;
use chrono::{DateTime, Utc};
use orch_access_contract::audit::AuditAction;
use orch_api_contract::resources as api;
use orch_api_contract::resources::ModelParameters;
use orch_db::Conn;
use orch_db::audit::{Actor, Entry, Origin};
use orch_db::queries::resources::routes as rows;
use orch_engine::Engine;
use orch_types::Id;
use serde_json::{Value as Json, json};

/// Where a provider stands once what it has is known: ready with a credential and a model that
/// is enabled, otherwise it has to be set up. A provider that is switched off, exhausted, in
/// error or out of reach stays as it is: its machine or its owner says when that ends.
#[must_use]
pub fn derived_status(
    current: &str,
    credential: bool,
    enabled_models: usize,
) -> Option<&'static str> {
    match current {
        "ready" | "needs_setup" => Some(if credential && enabled_models > 0 {
            "ready"
        } else {
            "needs_setup"
        }),
        _ => None,
    }
}

/// Whether a provider has what it needs to be asked for a model: a key that is held somewhere, or
/// no need of one.
#[must_use]
pub fn has_credential(row: &rows::ProviderRow, key_set: bool, keyless: bool) -> bool {
    // A subscription has the sign-in its harness holds, unless the machine looked and found none.
    if row.kind == "subscription"
        && row.status_detail.as_deref() == Some(orch_engine::provider_setup::SIGNED_OUT)
    {
        return false;
    }
    key_set || row.key_machine_id.is_some() || keyless
}

/// What the organization has chosen to switch on when a model is added from the catalogue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddSwitches {
    /// Efforts, the window, every context size, every speed and every access program.
    All,
    /// Efforts, the window and every context size.
    Basic,
    /// What the model states of itself, its window and its efforts; the rest stays on offer.
    Nothing,
}

impl AddSwitches {
    /// The choice as the setting words it; an unset or unknown word is the shipped one.
    pub fn read(word: Option<&str>) -> Self {
        match word {
            Some("basic") => Self::Basic,
            Some("nothing") => Self::Nothing,
            _ => Self::All,
        }
    }
}

/// What the organization that holds a provider has chosen to switch on for the models added to it.
pub async fn add_switches(conn: &mut orch_db::Conn, home: Id) -> ApiResult<AddSwitches> {
    let word = orch_settings::get::<String>(
        conn,
        orch_settings::Place::Node(home),
        orch_settings_contract::registry::keys::MODELS_ADD_SWITCHES_ON,
    )
    .await
    .map_err(ApiError::internal)?;
    Ok(AddSwitches::read(word.as_deref()))
}

/// What a suggestion becomes when it is accepted. The window is the model's own: the one its source gives,
/// or else the largest context the source says the model takes, since an entry without one cannot measure its
/// context. What the speeds, the access programs and a context larger than the window do depends on what the
/// organization chose to switch on: each is either enabled on the entry or left on offer, and a manager
/// enables the rest by writing it in. What a thread starts with is a manager's choice and never discovery's,
/// so no start comes from a suggestion, except that a larger context that is switched on leaves a thread
/// starting with the model's own window, which costs no more than before; the larger sizes are a choice.
pub fn accepted_parameters(suggested: &ModelParameters, switches: AddSwitches) -> ApiResult<Json> {
    let mut parameters = suggested.clone();
    let mut offered = parameters.offered.take().unwrap_or_default();
    if let Some(modes) = parameters.web_search.take() {
        offered.web_search.get_or_insert(modes);
    }
    if let Some(lifetimes) = parameters.cache_lifetimes.take() {
        offered.cache_lifetimes.get_or_insert(lifetimes);
    }
    parameters.default_web_search = None;
    if let Some(modes) = parameters.reasoning_modes.take() {
        offered.reasoning_modes.get_or_insert(modes);
    }
    parameters.default_reasoning_mode = None;
    if let Some(tiers) = parameters.service_tiers.take() {
        offered.service_tiers.get_or_insert(tiers);
    }
    if let Some(tiers) = parameters.capacity_tiers.take() {
        offered.capacity_tiers.get_or_insert(tiers);
    }
    parameters.default_capacity_tier = None;
    if let Some(programs) = parameters.access_programs.take() {
        offered.access_programs.get_or_insert(programs);
    }
    if let Some(largest) = parameters.context_max.take() {
        offered.context_max.get_or_insert(largest);
    }
    parameters.default_service_tier = None;
    parameters.default_access_program = None;
    parameters.default_context = None;
    parameters.request_options = None;
    // A model with no window of its own has the one its source reports.
    if parameters.context_window.is_none() {
        parameters.context_window = offered.context_max.filter(|largest| *largest > 0);
    }
    // A context that is no more than the model's own window offers nothing.
    if let (Some(largest), Some(window)) = (offered.context_max, parameters.context_window)
        && largest <= window
    {
        offered.context_max = None;
    }
    if switches != AddSwitches::Nothing
        && let Some(largest) = offered.context_max
    {
        parameters.context_max = Some(largest);
        parameters.default_context = parameters.context_window;
    }
    if switches == AddSwitches::All {
        parameters.service_tiers.clone_from(&offered.service_tiers);
        parameters
            .access_programs
            .clone_from(&offered.access_programs);
    }
    if offered != api::ModelOffered::default() {
        parameters.offered = Some(offered);
    }
    serde_json::to_value(&parameters).map_err(ApiError::internal)
}

/// A sign-in a machine reports, and who it is for.
#[derive(Debug, Clone, Copy)]
pub struct Found<'a> {
    /// The machine that holds the sign-in.
    pub machine: Id,
    /// Its owner, who owns what is made.
    pub owner: Id,
    /// The org the machine is registered in.
    pub home: Id,
    /// The program that is signed in.
    pub kind: &'a str,
    /// As whom, where the program says.
    pub identity: Option<&'a str>,
}

/// One line of the audit trail for what the machine's own report made.
async fn record(
    conn: &mut Conn,
    action: AuditAction,
    object: Id,
    home: Id,
    org: Id,
    summary: &str,
    details: Json,
    now: DateTime<Utc>,
) -> Result<(), ApplyError> {
    let mut entry = Entry::new(
        Actor::System,
        action.as_str(),
        action.object_kind().unwrap_or("resource"),
        Some(object),
        summary,
    );
    entry.history = action.is_history_line();
    entry.node_id = Some(home);
    entry.org_id = Some(org);
    entry.details = details;
    orch_db::audit::append(conn, &entry, &Origin::default(), now).await?;
    Ok(())
}

/// Registers the machine's sign-in as a provider: "<Program> on <machine>", owned by the machine's owner, on the
/// machine's profile for the program (made here, with the profile Add machine makes, where it has none). Returns the
/// provider, or nothing where the home is gone. What follows the commit is [`finish`].
///
/// # Errors
/// The database failed.
pub async fn make(
    conn: &mut Conn,
    found: &Found<'_>,
    now: DateTime<Utc>,
) -> Result<Option<Id>, ApplyError> {
    use orch_db::queries::resources::binding as registrations;
    let Some(machine) = orch_db::queries::resources::machine(conn, found.machine).await? else {
        return Ok(None);
    };
    let org: Option<Id> =
        sqlx::query_scalar("SELECT org_id FROM nodes WHERE id = $1 AND deleted_at IS NULL")
            .bind(found.home)
            .fetch_optional(&mut *conn)
            .await
            .map_err(orch_db::DbError::from)?;
    let Some(org) = org else {
        return Ok(None);
    };
    let programs = orch_db::programs::registry(conn).await?;
    let title = orch_engine::programs::harness_name(&programs, found.kind, None).name;
    let name = format!("{title} on {}", machine.name);
    let agent = match registrations::machine_agent(conn, found.machine, found.home, found.kind)
        .await?
    {
        Some(agent) => agent,
        None => {
            // The profile Add machine makes: the program as the machine lists it.
            let path = machine
                .facts
                .pointer("/policy/agent.harnesses")
                .and_then(Json::as_array)
                .and_then(|listed| {
                    listed
                        .iter()
                        .find(|each| each.get("kind").and_then(Json::as_str) == Some(found.kind))
                })
                .and_then(|each| each.get("path"))
                .and_then(Json::as_str)
                .filter(|path| !path.is_empty());
            let profile =
                path.map_or_else(|| json!({}), |path| json!({"attach": {"binary": path}}));
            let agent = orch_types::new_id();
            if !rows::insert_agent(
                conn,
                &rows::NewAgent {
                    id: agent,
                    name: &name,
                    owner_id: found.owner,
                    home_id: found.home,
                    harness_kind: found.kind,
                    machine_id: Some(found.machine),
                    profile: &profile,
                },
                now,
            )
            .await?
            {
                return Ok(None);
            }
            orch_authz::ownership::start_resource(
                conn,
                orch_access_contract::decisions::ObjectRef {
                    kind: orch_access_contract::permissions::ObjectKind::Agent,
                    id: agent,
                },
                found.owner,
                orch_authz::ownership::NewAccess::Defaults,
                orch_types::Time::new(now),
            )
            .await
            .map_err(|error| ApplyError::Other(error.to_string()))?;
            record(
                conn,
                AuditAction::AgentCreated,
                agent,
                found.home,
                org,
                &format!(
                    "{} found a sign-in and added the agent profile {name} for the harness {} on the machine {}",
                    "Orch", found.kind, machine.name
                ),
                json!({"harness": found.kind, "machine": found.machine}),
                now,
            )
            .await?;
            agent
        }
    };
    let provider = orch_types::new_id();
    // The sign-in grants no credential copies; its owner can allow further arrangements on its page.
    let arrangements = vec!["separated".to_owned()];
    let facts = serde_json::to_value(orch_agent_contract::facts::ProviderFacts {
        identity: found.identity.map(str::to_owned),
        ..Default::default()
    })
    .map_err(|error| ApplyError::Other(error.to_string()))?;
    if !registrations::insert_machine_subscription(
        conn,
        &registrations::NewMachineSubscription {
            id: provider,
            name: &name,
            owner_id: found.owner,
            home_id: found.home,
            harness_kind: found.kind,
            agent_id: agent,
            machine_id: found.machine,
            arrangements: &arrangements,
            facts: &facts,
        },
        now,
    )
    .await?
    {
        return Ok(None);
    }
    orch_authz::ownership::start_resource(
        conn,
        orch_access_contract::decisions::ObjectRef {
            kind: orch_access_contract::permissions::ObjectKind::Provider,
            id: provider,
        },
        found.owner,
        orch_authz::ownership::NewAccess::Defaults,
        orch_types::Time::new(now),
    )
    .await
    .map_err(|error| ApplyError::Other(error.to_string()))?;
    record(
        conn,
        AuditAction::ProviderCreated,
        provider,
        found.home,
        org,
        &format!("Orch added the subscription {name} of {}", found.kind),
        json!({"provider": provider, "name": name, "harness_kind": found.kind, "agent": agent, "found_on": found.machine}),
        now,
    )
    .await?;
    orch_db::sequences::notify_user_event(conn, &[found.owner], &json!({"what": "resources"}))
        .await?;
    Ok(Some(provider))
}

/// What follows the commit of a registered sign-in: the program is asked once for the models it lists, those are
/// switched on as accepting them on the provider's page does, and the provider is asked again. A program that lists
/// none leaves the provider as it stands, and its page says what is missing.
pub async fn finish(engine: &Engine, provider: Id) {
    if let Err(error) = finish_inner(engine, provider).await {
        tracing::warn!(%provider, %error, "the models of a registered sign-in could not be switched on");
    }
}

async fn finish_inner(engine: &Engine, provider: Id) -> Result<(), String> {
    let listed = engine
        .discover_provider_models(provider)
        .await
        .map_err(|error| error.to_string())?
        .unwrap_or_default();
    if !listed.is_empty() {
        let mut tx = engine
            .db()
            .begin()
            .await
            .map_err(|error| error.to_string())?;
        let now = Utc::now();
        let row = rows::providers(&mut tx, &[provider])
            .await
            .map_err(|error| error.to_string())?
            .pop()
            .ok_or_else(|| "the provider is gone".to_owned())?;
        let switches = add_switches(&mut tx, row.home_id)
            .await
            .map_err(|error| error.to_string())?;
        let mut kept = rows::models_of(&mut tx, &[provider])
            .await
            .map_err(|error| error.to_string())?;
        let mut added: Vec<String> = Vec::new();
        for each in &listed {
            let display = each.display_name.trim().to_owned();
            let taken = kept.iter().any(|model| {
                model.model_name == each.model_name
                    || (!display.is_empty()
                        && model.display_name.to_lowercase() == display.to_lowercase())
            });
            if taken {
                continue;
            }
            let suggested = same::<_, ModelParameters>(&each.parameters).unwrap_or_default();
            let parameters =
                accepted_parameters(&suggested, switches).map_err(|error| error.to_string())?;
            rows::insert_model(
                &mut tx,
                &rows::NewModel {
                    id: orch_types::new_id(),
                    provider_id: provider,
                    model_name: &each.model_name,
                    display_name: &display,
                    parameters: &parameters,
                    groups: &[],
                    source: "suggested",
                    created_by: row.owner_id,
                },
                now,
            )
            .await
            .map_err(|error| error.to_string())?;
            added.push(each.model_name.clone());
            kept = rows::models_of(&mut tx, &[provider])
                .await
                .map_err(|error| error.to_string())?;
        }
        if !added.is_empty() {
            record(
                &mut tx,
                AuditAction::ProviderModelsChanged,
                provider,
                row.home_id,
                row.org_id,
                &format!(
                    "Orch switched on the models the sign-in lists for the provider {}",
                    row.name
                ),
                json!({"added": added, "source": "suggested"}),
                now,
            )
            .await
            .map_err(|error| error.to_string())?;
            let enabled = kept.iter().filter(|model| model.enabled).count();
            if let Some(next) =
                derived_status(&row.status, has_credential(&row, false, true), enabled)
                && next != row.status
            {
                rows::set_provider_standing(&mut tx, provider, next, None, now)
                    .await
                    .map_err(|error| error.to_string())?;
            }
        }
        tx.commit().await.map_err(|error| error.to_string())?;
    }
    engine
        .refresh_provider(provider)
        .await
        .map_err(|error| error.to_string())?;
    Ok(())
}
