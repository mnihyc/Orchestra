//! A model pool as the model of a thread: which pools a thread's Model choice offers, which member a bind or a
//! turn's start takes from one.
//!
//! One mechanism is used throughout: the resource-choice walk that call recovery and the summarizer already use
//! to turn a pool target into one leaf (`resource_choice`). Only the requirements differ: the options judge a
//! member by what the providers' own lists already say of it, a bind or a turn by the availability of its
//! provider and the caller's use of it.

use super::*;
use crate::resource_choice::{
    ChoiceRequest, Event, Hop, ProviderSelection,
    database::{Database, Requirements},
};
use orch_db::Conn;
use orch_db::queries::model_pools::{self, TurnPool};
use orch_provider_contract::capabilities::{BackendRef, OfferingRef};
use orch_provider_contract::pools::{Kind, Leaf, Policy, Target as ResourceTarget};
use std::collections::HashMap;

/// The route of a model that answers a thread's turns, as the pool's members carry it.
pub const ROUTE: &str = "generation.model";

/// What the options know of the models a thread's agent programs can run: for each model of a provider, the agent
/// profiles that can run it there. A model that is not in it cannot be chosen.
pub type Offered = HashMap<(Id, String), Vec<Id>>;

/// The provider and the model of a leaf that is an ordinary generation model.
#[must_use]
pub fn model_of(leaf: &Leaf) -> Option<(Id, &str)> {
    match leaf {
        Leaf::Model { backend }
            if backend.route == ROUTE
                && backend.extensions.is_empty()
                && (backend.config.is_null()
                    || backend
                        .config
                        .as_object()
                        .is_some_and(serde_json::Map::is_empty)) =>
        {
            let offering = backend.offering.as_ref()?;
            Some((offering.provider, &offering.offering))
        }
        _ => None,
    }
}

fn generation_leaf(provider: Id, model: &str) -> Leaf {
    Leaf::Model {
        backend: BackendRef {
            route: ROUTE.into(),
            offering: Some(OfferingRef {
                provider,
                offering: model.into(),
            }),
            config: json!({}),
            ..Default::default()
        },
    }
}

fn target(pool: Id) -> ResourceTarget {
    ResourceTarget::Pool {
        id: pool,
        kind: Kind::Model,
    }
}

/// What the options judge a member by: the lists of the providers, each model with the agents that can run it.
struct Listed<'a> {
    offered: &'a Offered,
}

#[async_trait::async_trait]
impl Requirements for Listed<'_> {
    async fn model(
        &mut self,
        _: &mut Conn,
        provider: Id,
        model: &str,
    ) -> Result<Leaf, EngineError> {
        Ok(generation_leaf(provider, model))
    }
    async fn reason(
        &mut self,
        _: &mut Conn,
        _: &Principal,
        leaf: &Leaf,
        _: &[Hop],
    ) -> Result<Option<String>, EngineError> {
        Ok(match model_of(leaf) {
            Some((provider, model))
                if self
                    .offered
                    .get(&(provider, model.to_owned()))
                    .is_some_and(|agents| !agents.is_empty()) =>
            {
                None
            }
            Some(_) => Some("not_offered".into()),
            None => Some("candidate_purpose".into()),
        })
    }
}

/// What a person's switch to a pool's member needs of the member: that it is an ordinary generation model.
struct Anyone;

#[async_trait::async_trait]
impl Requirements for Anyone {
    async fn model(
        &mut self,
        _: &mut Conn,
        provider: Id,
        model: &str,
    ) -> Result<Leaf, EngineError> {
        Ok(generation_leaf(provider, model))
    }
    async fn reason(
        &mut self,
        _: &mut Conn,
        _: &Principal,
        leaf: &Leaf,
        _: &[Hop],
    ) -> Result<Option<String>, EngineError> {
        Ok(model_of(leaf)
            .is_none()
            .then(|| "candidate_purpose".to_owned()))
    }
}

/// Whether the pool, as the principal reaches it, has the model of a provider among its members.
pub(crate) async fn offers_member(
    conn: &mut Conn,
    principal: &Principal,
    pool: Id,
    provider: Id,
    model: &str,
) -> Result<bool, EngineError> {
    let target = target(pool);
    let mut walk = crate::resource_choice::Resolver::new(
        Database::new(conn, principal, Anyone),
        &target,
        Kind::Model,
    )
    .await?;
    while let Some(event) = walk.next().await? {
        if let Event::Candidate {
            leaf, reason: None, ..
        } = event
            && model_of(&leaf).is_some_and(|(of, name)| of == provider && name == model)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A pool as a thread's Model choice offers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    /// How the pool chooses.
    pub policy: Option<Policy>,
    /// How many members it expands to, nested pools' included.
    pub members: u32,
    /// The members that can be run, in the order the pool lists them: the provider and the model.
    pub fits: Vec<(Id, String)>,
}

/// What a pool is as a choice for a caller who may use it: its policy, its members and those that fit. None when
/// the pool cannot be walked for them at all (disabled, without a policy, not theirs to use).
pub async fn offer(
    conn: &mut Conn,
    principal: &Principal,
    pool: Id,
    offered: &Offered,
) -> Result<Option<Offer>, EngineError> {
    let target = target(pool);
    let mut walk = crate::resource_choice::Resolver::new(
        Database::new(conn, principal, Listed { offered }),
        &target,
        Kind::Model,
    )
    .await?;
    let mut found = None::<Offer>;
    while let Some(event) = walk.next().await? {
        match event {
            Event::Enter { pool, path } if path.is_empty() => {
                found = Some(Offer {
                    policy: pool.definition.policy.clone(),
                    members: 0,
                    fits: Vec::new(),
                });
            }
            Event::Candidate { leaf, reason, .. } => {
                if let Some(offer) = found.as_mut() {
                    offer.members = offer.members.saturating_add(1);
                    if reason.is_none()
                        && let Some((provider, model)) = model_of(&leaf)
                        && !offer.fits.iter().any(|(p, m)| *p == provider && m == model)
                    {
                        offer.fits.push((provider, model.to_owned()));
                    }
                }
            }
            Event::Enter { .. } | Event::Skipped { .. } | Event::Leave { .. } => {}
        }
    }
    Ok(found)
}

/// What serves a bind or a turn: the availability of each member's provider and the caller's use of it. The same
/// facts that a model alone has to pass, asked of each member.
struct Serving<'a> {
    engine: &'a Engine,
    node: Id,
    /// A thread whose session runs on one provider takes only that provider's members.
    provider: Option<Id>,
    /// The provider the thread's session runs on, where a member of another provider may serve through the
    /// switch of the thread to it.
    switch_from: Option<Id>,
    effort: Option<&'a str>,
    models_allowed: Option<&'a [String]>,
    runs_in: Option<RunsIn>,
}

#[async_trait::async_trait]
impl Requirements for Serving<'_> {
    async fn model(
        &mut self,
        _: &mut Conn,
        provider: Id,
        model: &str,
    ) -> Result<Leaf, EngineError> {
        Ok(generation_leaf(provider, model))
    }
    async fn reason(
        &mut self,
        conn: &mut Conn,
        principal: &Principal,
        leaf: &Leaf,
        hops: &[Hop],
    ) -> Result<Option<String>, EngineError> {
        let Some((provider_id, model)) = model_of(leaf) else {
            return Ok(Some("candidate_purpose".into()));
        };
        if self.provider.is_some_and(|only| only != provider_id) {
            return Ok(Some("other_provider".into()));
        }
        let Some(provider) = resources::provider(conn, provider_id)
            .await?
            .filter(|provider| provider.deleted_at.is_none())
        else {
            return Ok(Some("provider_unavailable".into()));
        };
        if !crate::providers::request_status_available(&provider.status) {
            return Ok(Some("provider_unavailable".into()));
        }
        if crate::provider_policy::forbidden(conn, self.node, provider_id)
            .await?
            .is_some()
        {
            return Ok(Some("provider_not_allowed".into()));
        }
        let entry = resources::model(conn, provider_id, model).await?;
        if crate::models::check_allowed(entry.as_ref(), self.models_allowed, model).is_err() {
            return Ok(Some("model_unavailable".into()));
        }
        if let (Some(wanted), Some(row)) = (self.effort, entry.as_ref())
            && model_parameters(row)?.effort_is_gone(Some(wanted))
        {
            return Ok(Some("effort_not_listed".into()));
        }
        let ask = |pool| ProviderUse {
            pool,
            purpose: orch_access_contract::permissions::UsagePurpose::Turn,
            person: principal.user(),
            node: self.node,
            provider: provider_id,
            model: Some(model),
            effort: self.effort,
            runs_in: self.runs_in,
        };
        let access = &self.engine.inner.access;
        // The person's own use of the member serves; so does the pool's lending of it, asked with the pool's
        // selection, when the pool lends its members.
        let mut allowed = access.provider_use(conn, &ask(None)).await?.is_allowed();
        let selection = ProviderSelection::prospective(
            leaf,
            hops,
            orch_access_contract::permissions::UsagePurpose::Turn,
            principal.caller(),
        );
        if !allowed && let Some(selection) = &selection {
            allowed = access
                .provider_use(conn, &ask(Some(selection)))
                .await?
                .is_allowed();
        }
        if !allowed {
            return Ok(Some("no_use".into()));
        }
        if self.switch_from.is_some_and(|from| from != provider_id)
            && !self
                .engine
                .switch_is_clear(
                    conn,
                    principal.caller(),
                    self.node,
                    selection.as_ref(),
                    provider_id,
                    model,
                )
                .await?
        {
            return Ok(Some("switch_blocked".into()));
        }
        Ok(None)
    }
}

/// The words a member's reason is told in.
#[must_use]
pub fn reason_words(reason: &str) -> &'static str {
    match reason {
        "other_provider" => "runs on another provider than the thread's session",
        "provider_unavailable" => "its provider is not ready",
        "provider_not_allowed" => "its provider is not allowed here",
        "model_unavailable" => "the model is switched off or not allowed here",
        "effort_not_listed" => "the model does not take the effort",
        "no_use" => "not usable by you",
        "switch_blocked" => "the thread cannot be switched to it",
        "candidate_purpose" => "not a model a thread can run",
        "member_cooling" => "cooling down after a failure",
        "member_trial_in_progress" => "being tried again after a failure",
        _ => "not available now",
    }
}

/// The member a pool chose, or what each member said against it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Picked {
    /// The member that serves, with the pool's name and policy as they stand.
    Member(TurnPool),
    /// No member can serve: the pool's name and each member's reason, in the order the pool lists them.
    None {
        pool: String,
        members: Vec<(Id, String, String)>,
    },
}

/// Where a pick is made and what it must satisfy.
pub struct Pick<'a> {
    /// The thread, or the topic a thread is being made in.
    pub node: Id,
    /// The pool.
    pub pool: Id,
    /// Whose use it is.
    pub caller: Caller,
    /// A key that makes the same pick again return the same member: a thread's input, or a bind.
    pub request: Id,
    /// A thread whose session runs on one provider takes only that provider's members.
    pub provider: Option<Id>,
    /// The provider the thread's session runs on, where a member of another provider may serve through the switch
    /// of the thread to it.
    pub switch_from: Option<Id>,
    /// The effort the thread asks.
    pub effort: Option<&'a str>,
    /// The models the place allows.
    pub models_allowed: Option<&'a [String]>,
    /// The thread's environment, where its turns run.
    pub environment: Option<Id>,
    /// Why the pick is made, for the choice's record.
    pub source: Json,
}

impl Engine {
    /// Chooses one member of a model pool by its policy, once for `request`: asked again, it returns the member it
    /// chose, unless that member cannot serve any more and another can, when the policy chooses again. The members
    /// are judged by the same facts a model alone has to pass; when none passes, each member's reason is given.
    pub async fn pick_pool_member(
        &self,
        conn: &mut Conn,
        pick: &Pick<'_>,
    ) -> Result<Picked, EngineError> {
        let principal =
            Principal::load(conn, pick.caller.clone(), Time::new(self.inner.clock.now())).await?;
        let serving = |engine| Serving {
            engine,
            node: pick.node,
            provider: pick.provider,
            switch_from: pick.switch_from,
            effort: pick.effort,
            models_allowed: pick.models_allowed,
            runs_in: RunsIn::of(pick.environment),
        };
        let pool = orch_db::queries::pools::get(conn, pick.pool).await?;
        let name = pool
            .as_ref()
            .map_or_else(String::new, |row| row.name.clone());
        let policy = pool
            .as_ref()
            .and_then(|row| row.definition.get("policy"))
            .and_then(|policy| policy.get("type"))
            .and_then(Json::as_str)
            .map(str::to_owned);
        let mut request = pick.request;
        let mut again = false;
        loop {
            let choice = Database::new(conn, &principal, serving(self))
                .reserve(&ChoiceRequest {
                    id: request,
                    target: target(pick.pool),
                    source: pick.source.clone(),
                })
                .await?;
            if let Some((provider, model)) = choice.leaf.as_ref().and_then(model_of) {
                return Ok(Picked::Member(TurnPool {
                    pool_id: pick.pool,
                    pool_name: name,
                    policy,
                    provider_id: provider,
                    model: model.to_owned(),
                    choice_id: Some(choice.id),
                }));
            }
            let mut members = Vec::new();
            let target = target(pick.pool);
            let mut walk = crate::resource_choice::Resolver::new(
                Database::new(conn, &principal, serving(self)),
                &target,
                Kind::Model,
            )
            .await?;
            while let Some(event) = walk.next().await? {
                match event {
                    Event::Candidate { leaf, reason, .. } => {
                        if let Some((provider, model)) = model_of(&leaf) {
                            members.push((provider, model.to_owned(), reason));
                        }
                    }
                    Event::Skipped { reason, .. } if members.is_empty() => {
                        members.push((Id::nil(), String::new(), Some(reason)));
                    }
                    _ => {}
                }
            }
            // The member chosen for this request earlier cannot serve now, and another can: choose again.
            if !again
                && members
                    .iter()
                    .any(|(_, model, reason)| !model.is_empty() && reason.is_none())
            {
                again = true;
                request = new_id();
                continue;
            }
            return Ok(Picked::None {
                pool: name,
                members: members
                    .into_iter()
                    .map(|(provider, model, reason)| {
                        (
                            provider,
                            model,
                            reason.unwrap_or_else(|| "unavailable".into()),
                        )
                    })
                    .collect(),
            });
        }
    }

    /// Whether any member of the pool can serve the caller, by what a pick judges a member by; nothing is chosen
    /// or recorded.
    pub async fn pool_has_server(
        &self,
        conn: &mut Conn,
        pick: &Pick<'_>,
    ) -> Result<bool, EngineError> {
        let principal =
            Principal::load(conn, pick.caller.clone(), Time::new(self.inner.clock.now())).await?;
        let target = target(pick.pool);
        let serving = Serving {
            engine: self,
            node: pick.node,
            provider: pick.provider,
            switch_from: pick.switch_from,
            effort: pick.effort,
            models_allowed: pick.models_allowed,
            runs_in: RunsIn::of(pick.environment),
        };
        let mut walk = crate::resource_choice::Resolver::new(
            Database::new(conn, &principal, serving),
            &target,
            Kind::Model,
        )
        .await?;
        while let Some(event) = walk.next().await? {
            if matches!(event, Event::Candidate { reason: None, .. }) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Binds a thread to a pool, or lets it go of the pool it had.
    pub async fn bind_model_pool(
        &self,
        conn: &mut Conn,
        thread: Id,
        pool: Option<Id>,
    ) -> Result<(), EngineError> {
        match pool {
            Some(pool) => model_pools::bind(conn, thread, pool).await?,
            None => {
                model_pools::unbind(conn, thread).await?;
            }
        }
        Ok(())
    }
}

/// The sentence a turn that no member can serve says: the pool and each member's reason.
#[must_use]
pub fn no_member_sentence(
    pool: &str,
    members: &[(Id, String, String)],
    names: &HashMap<Id, String>,
) -> String {
    let mut told: Vec<String> = Vec::new();
    for (provider, model, reason) in members {
        if model.is_empty() {
            told.push(reason_words(reason).to_owned());
            continue;
        }
        let place = names.get(provider).map_or("", String::as_str);
        let word = reason_words(reason);
        told.push(if place.is_empty() {
            format!("{model}: {word}")
        } else {
            format!("{model} on {place}: {word}")
        });
    }
    if told.is_empty() {
        format!("No member of {pool} can serve")
    } else {
        format!("No member of {pool} can serve · {}", told.join("; "))
    }
}

/// Admits the start of a turn that a pool's member serves, in the transaction that sends it: the member's health and
/// attempt facts are taken as a turn on a pool member takes them, and the turn's end settles them. False when the
/// member is no longer ready; a turn of a thread bound to a model has nothing to admit.
pub(crate) async fn admit_turn(
    conn: &mut Conn,
    node: Id,
    turn: Id,
    provider: Id,
    model: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<bool, EngineError> {
    let Some(choice) = model_pools::of_turns(conn, &[turn])
        .await?
        .pop()
        .and_then(|(_, served)| served.choice_id)
    else {
        return Ok(true);
    };
    crate::resource_choice::health::admit_choice(
        conn, choice, turn, node, provider, model, None, now,
    )
    .await
}

impl Engine {
    /// Whether the thread can be switched, in place, to the member `provider` and `model` of the pool `selection`
    /// names, by the ordinary switch's own plan: the same rules for the agent program's session as a person's own
    /// switch to another provider.
    pub(crate) async fn switch_is_clear(
        &self,
        conn: &mut Conn,
        caller: &orch_authz::Caller,
        node: Id,
        selection: Option<&ProviderSelection>,
        provider: Id,
        model: &str,
    ) -> Result<bool, EngineError> {
        let Some(selection) = selection else {
            return Ok(false);
        };
        let request: orch_api_contract::forks::ForkRequest = serde_json::from_value(json!({
            "result": "replace",
            "to": {"provider_id": provider, "model": model},
            "history": {"mode": "all"},
        }))?;
        match self
            .draft_pooled_in(
                conn,
                caller,
                node,
                &request,
                crate::fork_plan::Reach::Seen,
                selection,
            )
            .await
        {
            Ok(draft) => Ok(draft.is_clear()),
            Err(crate::fork_plan::PlanError::Internal(error)) => Err(error),
            Err(_) => Ok(false),
        }
    }
}
