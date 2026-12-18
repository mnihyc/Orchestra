//! A model pool as the model of a thread: the pools a thread's Model choice offers, the member that serves each
//! turn by the pool's policy, and the turn that no member can serve.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]

mod places;
mod pool_support;
mod rig;
mod support;
mod thread_history_scope;

use orch_api_contract::binding::{
    BindingOptions, EnvironmentChoice, NodeBindingOptionsGet, NodeBindingOptionsGetQuery,
    ThreadBindingOptionsGet, ThreadBindingSet, ThreadBindingSetBody,
};
use orch_api_contract::nodes::{CreateThread, CreateThreadBinding, ThreadCreate};
use orch_api_contract::settings::{NodeSettingSet, NodeSettingSetBody};
use orch_api_contract::threads::Delivery;
use orch_types::{Id, new_id};
use pool_support::{lending_model_pool, model_pool, model_rule};
use rig::{MODEL, Scene};
use serde_json::json;
use thread_history_scope::{Proof, key, rule};

const SECOND: &str = "fake-2";

/// A second model on the scene's provider.
async fn a_second_model(s: &Scene) {
    sqlx::query(
        "INSERT INTO provider_models (id, provider_id, model_name, display_name, parameters, enabled, source, created_by)
         VALUES ($1, $2, $3, 'Fake Two', $4, true, 'manual', $5)",
    )
    .bind(new_id())
    .bind(s.on.provider)
    .bind(SECOND)
    .bind(json!({ "efforts": ["low", "high"], "default_effort": "low", "input_images": true }))
    .bind(s.ada.id())
    .execute(s.rig.db.pool())
    .await
    .unwrap();
}

async fn bound_model(s: &Scene, thread: Id) -> (Option<Id>, Option<String>) {
    let pool = sqlx::query_scalar("SELECT pool_id FROM thread_model_pools WHERE thread_id=$1")
        .bind(thread)
        .fetch_optional(s.rig.db.pool())
        .await
        .unwrap();
    let model = sqlx::query_scalar(
        "SELECT value #>> '{}' FROM settings WHERE node_id=$1 AND key='agent.model'",
    )
    .bind(thread)
    .fetch_optional(s.rig.db.pool())
    .await
    .unwrap()
    .flatten();
    (pool, model)
}

async fn bind_to(
    s: &Scene,
    thread: Id,
    pool: Id,
) -> orch_api_core::testing::Reply<orch_api_contract::binding::ThreadBindingResponse> {
    s.rig
        .world
        .app
        .call(ThreadBindingSet, &[&thread])
        .token(&s.ada.token)
        .body(&ThreadBindingSetBody {
            agent_id: s.on.agent,
            provider_id: s.on.provider,
            arrangement: None,
            model: None,
            effort: None,
            pool_id: Some(pool),
        })
        .send()
        .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pool_given_to_the_place_with_a_fitting_member_is_offered_and_one_that_fits_none_is_not()
{
    let s = Scene::new().await;
    a_second_model(&s).await;
    let thread = s.thread().await.base.id;
    let strangers = s
        .rig
        .resources_named(&s.eve, &s.tree, "Eve's own workspace")
        .await;
    let both = [
        model_rule(s.on.provider, SECOND),
        model_rule(s.on.provider, MODEL),
    ];
    let fast = model_pool(&s, "Fast models", "ordered", &both, Some(&s.ada)).await;
    // Every member is a model of a provider that Ada may not use: nothing of it can be run.
    model_pool(
        &s,
        "Somebody else's models",
        "weighted",
        &[model_rule(strangers.provider, MODEL)],
        Some(&s.ada),
    )
    .await;
    // Ada has no use of this pool, though its members would fit.
    model_pool(&s, "Not given to Ada", "ordered", &both, None).await;
    let options = s
        .rig
        .world
        .app
        .call(ThreadBindingOptionsGet, &[&thread])
        .token(&s.ada.token)
        .send()
        .await
        .ok();
    assert_eq!(options.pools.len(), 1, "{:?}", options.pools);
    let offered = &options.pools[0];
    assert_eq!(offered.pool.id, fast);
    assert_eq!(offered.pool.name, "Fast models");
    assert!(matches!(
        offered.policy,
        Some(orch_provider_contract::pools::Policy::Ordered)
    ));
    assert_eq!(offered.members, 2);
    let fits: Vec<_> = offered
        .fits
        .iter()
        .map(|member| (member.provider_id, member.model_name.as_str()))
        .collect();
    assert_eq!(fits, [(s.on.provider, SECOND), (s.on.provider, MODEL)]);
    assert!(
        offered
            .fits
            .iter()
            .all(|member| member.agent_ids.contains(&s.on.agent))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_bound_to_a_pool_keeps_the_pool_and_runs_each_turn_on_the_member_its_policy_chooses()
 {
    let s = Scene::new().await;
    a_second_model(&s).await;
    let thread = s.thread().await.base.id;
    let pool = model_pool(
        &s,
        "Fast models",
        "ordered",
        &[
            model_rule(s.on.provider, SECOND),
            model_rule(s.on.provider, MODEL),
        ],
        Some(&s.ada),
    )
    .await;
    let bound = bind_to(&s, thread, pool).await.ok().into_full().unwrap();
    // The thread begins on the member the policy chose, and keeps the pool.
    assert_eq!(
        bound
            .binding
            .as_ref()
            .and_then(|b| b.model_pool.as_ref())
            .map(|pool| pool.name.as_str()),
        Some("Fast models")
    );
    assert_eq!(
        bound_model(&s, thread).await,
        (Some(pool), Some(SECOND.to_owned()))
    );
    // The pool is edited between turns: the first member now is the other model.
    sqlx::query("UPDATE pool_members SET position = 1 - position WHERE pool_id = $1")
        .bind(pool)
        .execute(s.rig.db.pool())
        .await
        .unwrap();
    s.say(
        &s.ada,
        thread,
        "Which model are you?",
        Delivery::Queue,
        "pooled-turn",
    )
    .await
    .ok();
    let started = s.rig.turn_start(thread, 0).await;
    let (turn_model, served): (String, (Option<String>, Option<String>, String)) = (
        sqlx::query_scalar("SELECT model FROM turns WHERE id=$1")
            .bind(started.turn_id)
            .fetch_one(s.rig.db.pool())
            .await
            .unwrap(),
        sqlx::query_as("SELECT pool_name, policy, model FROM turn_model_pools WHERE turn_id=$1")
            .bind(started.turn_id)
            .fetch_one(s.rig.db.pool())
            .await
            .unwrap(),
    );
    assert_eq!(
        turn_model, MODEL,
        "the turn runs on the member chosen when it starts"
    );
    assert_eq!(
        served,
        (
            Some("Fast models".to_owned()),
            Some("ordered".to_owned()),
            MODEL.to_owned()
        )
    );
    // The thread's model follows its member, as after a change of model by hand.
    assert_eq!(
        bound_model(&s, thread).await,
        (Some(pool), Some(MODEL.to_owned()))
    );
}

/// A person chooses a model for a thread as the composer's Model list does: the thread's own `agent.model`.
async fn choose_model(s: &Scene, thread: Id, model: &str) {
    let reply = s
        .rig
        .world
        .app
        .call(NodeSettingSet, &[&thread, &"agent.model"])
        .token(&s.ada.token)
        .body(&NodeSettingSetBody {
            model_choice: None,
            value: json!(model),
            locked: None,
            expected_revision: None,
        })
        .send()
        .await;
    assert!(reply.status.is_success(), "{:?}", reply.raw);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_chosen_for_a_thread_bound_to_a_pool_lets_go_of_the_pool_as_a_switch_to_a_model_does()
 {
    let s = Scene::new().await;
    a_second_model(&s).await;
    let thread = s.thread().await.base.id;
    // The policy chooses the second model first, so that the thread's own choice is told from the pool's.
    let pool = model_pool(
        &s,
        "Fast models",
        "ordered",
        &[
            model_rule(s.on.provider, SECOND),
            model_rule(s.on.provider, MODEL),
        ],
        Some(&s.ada),
    )
    .await;
    bind_to(&s, thread, pool).await.ok().into_full().unwrap();
    assert_eq!(
        bound_model(&s, thread).await,
        (Some(pool), Some(SECOND.to_owned()))
    );
    // Another model of the provider is picked in the Model list: the thread is bound to it and to no pool.
    choose_model(&s, thread, MODEL).await;
    assert_eq!(
        bound_model(&s, thread).await,
        (None, Some(MODEL.to_owned())),
        "a model chosen for the thread lets go of the pool"
    );
    s.say(&s.ada, thread, "Which model?", Delivery::Queue, "own-model")
        .await
        .ok();
    let started = s.rig.turn_start(thread, 0).await;
    let (turn_model, served): (String, i64) = (
        sqlx::query_scalar("SELECT model FROM turns WHERE id=$1")
            .bind(started.turn_id)
            .fetch_one(s.rig.db.pool())
            .await
            .unwrap(),
        sqlx::query_scalar("SELECT count(*) FROM turn_model_pools WHERE turn_id=$1")
            .bind(started.turn_id)
            .fetch_one(s.rig.db.pool())
            .await
            .unwrap(),
    );
    assert_eq!(turn_model, MODEL, "the turn runs on the model chosen");
    assert_eq!(served, 0, "no pool served the turn");
    // The model the thread runs on while it is on the pool is chosen again: the same value is still the choice of a model.
    bind_directly(&s, thread, pool).await;
    assert_eq!(
        bound_model(&s, thread).await,
        (Some(pool), Some(MODEL.to_owned()))
    );
    choose_model(&s, thread, MODEL).await;
    assert_eq!(
        bound_model(&s, thread).await,
        (None, Some(MODEL.to_owned())),
        "the model the pool serves, chosen again, takes the thread off the pool"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_no_member_can_serve_does_not_start_and_names_the_pool_and_each_members_reason() {
    let s = Scene::new().await;
    a_second_model(&s).await;
    let thread = s.thread().await.base.id;
    let pool = model_pool(
        &s,
        "Fast models",
        "ordered",
        &[model_rule(s.on.provider, SECOND)],
        Some(&s.ada),
    )
    .await;
    // The pool was bound while its member could serve; the model is switched off since.
    bind_to(&s, thread, pool).await.ok();
    sqlx::query("UPDATE provider_models SET enabled=false WHERE provider_id=$1 AND model_name=$2")
        .bind(s.on.provider)
        .bind(SECOND)
        .execute(s.rig.db.pool())
        .await
        .unwrap();
    s.say(
        &s.ada,
        thread,
        "Anyone there?",
        Delivery::Queue,
        "unserved-turn",
    )
    .await
    .ok();
    rig::eventually("the thread is blocked with the pool's reasons", || async {
        let blocked: Option<(Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT blocked_reason, blocked_detail FROM threads WHERE node_id=$1 AND state='blocked'",
        )
        .bind(thread)
        .fetch_optional(s.rig.db.pool())
        .await
        .unwrap();
        blocked.is_some_and(|(reason, detail)| {
            reason.as_deref() == Some("model_not_allowed")
                && detail.is_some_and(|detail| {
                    detail.contains("Fast models") && detail.contains(SECOND)
                })
        })
    })
    .await;
    let turns: i64 = sqlx::query_scalar("SELECT count(*) FROM turns WHERE thread_id=$1")
        .bind(thread)
        .fetch_one(s.rig.db.pool())
        .await
        .unwrap();
    assert_eq!(turns, 0, "no turn was made");
}

#[tokio::test(flavor = "multi_thread")]
async fn binding_to_a_pool_none_of_whose_members_can_serve_says_why_and_a_thread_made_on_a_pool_keeps_it()
 {
    let s = Scene::new().await;
    a_second_model(&s).await;
    let thread = s.thread().await.base.id;
    let strangers = s
        .rig
        .resources_named(&s.eve, &s.tree, "Eve's own workspace")
        .await;
    let nothing = model_pool(
        &s,
        "Somebody else's models",
        "ordered",
        &[model_rule(strangers.provider, MODEL)],
        Some(&s.ada),
    )
    .await;
    let refused = bind_to(&s, thread, nothing).await;
    let said = String::from_utf8_lossy(&refused.raw).into_owned();
    assert_eq!(refused.status, 400, "{said}");
    assert!(
        said.contains("Somebody else's models"),
        "the refusal names the pool: {said}"
    );
    assert_eq!(bound_model(&s, thread).await.0, None);
    // A thread made on a pool begins on its member and keeps the pool.
    let pool = model_pool(
        &s,
        "Fast models",
        "ordered",
        &[model_rule(s.on.provider, SECOND)],
        Some(&s.ada),
    )
    .await;
    let made = s
        .rig
        .world
        .app
        .call(ThreadCreate, &[&s.tree.topic.base.id])
        .token(&s.ada.token)
        .body(&CreateThread {
            name: Some("On a pool".to_owned()),
            binding: Some(CreateThreadBinding {
                agent_id: s.on.agent,
                provider_id: s.on.provider,
                arrangement: None,
                pool_id: Some(pool),
            }),
            environment: Some(EnvironmentChoice::Use(s.on.environment)),
            ..CreateThread::default()
        })
        .send()
        .await
        .ok()
        .into_full()
        .unwrap();
    assert_eq!(
        bound_model(&s, made.base.id).await,
        (Some(pool), Some(SECOND.to_owned()))
    );
    assert_eq!(made.model.as_deref(), Some(SECOND));
}

/// What a key that holds `grants` reads as the options of the scene's topic, with its Ada's environment chosen.
async fn options_by_key(s: &Scene, grants: Vec<serde_json::Value>) -> Proof<BindingOptions> {
    let key = key(&s.rig.world, s.ada.id(), grants).await?;
    let reply = s
        .rig
        .world
        .app
        .call(NodeBindingOptionsGet, &[&s.tree.topic.base.id])
        .token(&key.secret)
        .query(&NodeBindingOptionsGetQuery {
            environment_id: Some(s.on.environment),
            ..Default::default()
        })
        .send_bytes()
        .await;
    assert_eq!(
        reply.status.as_u16(),
        200,
        "{}",
        String::from_utf8_lossy(&reply.raw)
    );
    Ok(serde_json::from_slice(&reply.raw)?)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_scoped_key_lists_only_the_pools_its_scope_reaches() -> Proof {
    const OP: &str = "NodeBindingOptionsGet";
    let s = Scene::new().await;
    let members = [model_rule(s.on.provider, MODEL)];
    let reached = model_pool(&s, "Reached pool", "ordered", &members, Some(&s.ada)).await;
    let beyond = model_pool(&s, "Beyond the key", "ordered", &members, Some(&s.ada)).await;
    // The agent a pool member runs with is listed with the machine it runs on, which the key reads too.
    let machine = s.rig.machine_id;
    sqlx::query("UPDATE machines SET owner_id=$2,home_id=$3,org_id=$3 WHERE id=$1")
        .bind(machine)
        .bind(s.ada.id())
        .bind(s.tree.org.base.id)
        .execute(s.rig.db.pool())
        .await?;
    s.rig
        .lets_use("machine", machine, "machine.view", &s.ada, json!({}))
        .await;
    let base = || {
        vec![
            rule(OP, "topic", s.tree.topic.base.id, "self", "read"),
            rule(OP, "environment", s.on.environment, "self", "read"),
            rule(OP, "provider", s.on.provider, "self", "read"),
            rule(OP, "agent", s.on.agent, "self", "read"),
            rule(OP, "machine", machine, "self", "read"),
        ]
    };
    // Ada herself reads both pools.
    let thread = s.thread().await.base.id;
    let plain = s
        .rig
        .world
        .app
        .call(ThreadBindingOptionsGet, &[&thread])
        .token(&s.ada.token)
        .send()
        .await
        .ok();
    assert_eq!(plain.pools.len(), 2, "{:?}", plain.pools);
    // A key whose scope reaches one pool lists that one only.
    let mut grants = base();
    grants.push(rule(OP, "pool", reached, "self", "read"));
    let narrowed = options_by_key(&s, grants).await?;
    let listed: Vec<_> = narrowed.pools.iter().map(|each| each.pool.id).collect();
    assert_eq!(
        listed,
        [reached],
        "the pool beyond the scope ({beyond}) is not listed"
    );
    // A key that reaches none lists none, though the providers it reaches are listed.
    let none = options_by_key(&s, base()).await?;
    assert!(none.pools.is_empty(), "{:?}", none.pools);
    assert_eq!(none.providers.len(), 1);
    Ok(())
}

async fn bind_directly(s: &Scene, thread: Id, pool: Id) {
    sqlx::query("INSERT INTO thread_model_pools (thread_id, pool_id) VALUES ($1, $2)")
        .bind(thread)
        .bind(pool)
        .execute(s.rig.db.pool())
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_a_pool_member_serves_records_its_attempt_and_settles_it_with_its_end() {
    let s = Scene::new().await;
    a_second_model(&s).await;
    let thread = s.thread().await.base.id;
    let pool = model_pool(
        &s,
        "Fast models",
        "ordered",
        &[model_rule(s.on.provider, SECOND)],
        Some(&s.ada),
    )
    .await;
    bind_directly(&s, thread, pool).await;
    s.say(
        &s.ada,
        thread,
        "Which model are you?",
        Delivery::Queue,
        "attempt-turn",
    )
    .await
    .ok();
    let started = s.rig.turn_start(thread, 0).await;
    let (chosen,): (Option<Id>,) =
        sqlx::query_as("SELECT choice_id FROM turn_model_pools WHERE turn_id=$1")
            .bind(started.turn_id)
            .fetch_one(s.rig.db.pool())
            .await
            .unwrap();
    let choice = chosen.expect("the turn records the choice that named its member");
    let admitted: Vec<(Id, bool)> = sqlx::query_as(
        "SELECT choice_id, settled_at IS NOT NULL FROM pool_attempt_scopes WHERE attempt_id=$1",
    )
    .bind(started.turn_id)
    .fetch_all(s.rig.db.pool())
    .await
    .unwrap();
    assert!(
        !admitted.is_empty()
            && admitted
                .iter()
                .all(|(of, settled)| *of == choice && !settled),
        "the start admits the member's health scopes under the turn: {admitted:?}"
    );
    // The turn ends: what the start admitted is settled with it.
    s.rig.run_turn(thread, 0, "A member answered").await;
    rig::eventually("the attempt is settled with the turn", || async {
        let open: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pool_attempt_scopes WHERE attempt_id=$1 AND settled_at IS NULL",
        )
        .bind(started.turn_id)
        .fetch_one(s.rig.db.pool())
        .await
        .unwrap();
        open == 0
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_a_person_may_use_only_through_the_pools_lending_serves_when_the_pool_lends() {
    let s = Scene::new().await;
    let thread = s.thread().await.base.id;
    // Dan may drive the thread but may not use its provider, so a message of his would wait for a model.
    let pool = lending_model_pool(
        &s,
        "Lent models",
        "ordered",
        &[model_rule(s.on.provider, MODEL)],
        Some(&s.dan),
        true,
    )
    .await;
    bind_directly(&s, thread, pool).await;
    sqlx::query("INSERT INTO pool_lending(id,resource_kind,resource_id,giver_id,matcher,options) VALUES($1,'provider',$2,$3,$4,'{}')")
        .bind(new_id())
        .bind(s.on.provider)
        .bind(s.ada.id())
        .bind(json!({"kind":"pool","pool_id":pool}))
        .execute(s.rig.db.pool())
        .await
        .unwrap();
    s.say(
        &s.dan,
        thread,
        "May I use what the pool lends?",
        Delivery::Queue,
        "lent-turn",
    )
    .await
    .ok();
    let started = s.rig.turn_start(thread, 0).await;
    let served: (String, String) =
        sqlx::query_as("SELECT p.pool_name, p.model FROM turn_model_pools p WHERE p.turn_id=$1")
            .bind(started.turn_id)
            .fetch_one(s.rig.db.pool())
            .await
            .unwrap();
    assert_eq!(served, ("Lent models".to_owned(), MODEL.to_owned()));
    let author: Option<Id> = sqlx::query_scalar(
        "SELECT i.author_id FROM turns t JOIN thread_inputs i ON i.id = t.input_id WHERE t.id=$1",
    )
    .bind(started.turn_id)
    .fetch_one(s.rig.db.pool())
    .await
    .unwrap();
    assert_eq!(
        author,
        Some(s.dan.id()),
        "the turn is Dan's, served by the lending"
    );
}
