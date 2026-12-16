//! A model pool as the model of a thread: the pools a thread's Model choice offers, the member that serves each
//! turn by the pool's policy, and the turn that no member can serve.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]

mod places;
mod rig;
mod support;
mod thread_history_scope;

use orch_access_contract::{decisions::ObjectRef, permissions::ObjectKind};
use orch_api_contract::binding::{
    EnvironmentChoice, ThreadBindingOptionsGet, ThreadBindingSet, ThreadBindingSetBody,
};
use orch_api_contract::nodes::{CreateThread, CreateThreadBinding, ThreadCreate};
use orch_api_contract::threads::Delivery;
use orch_authz::ownership::{NewAccess, start_resource};
use orch_types::{Id, Json, Time, new_id};
use places::Who;
use rig::{MODEL, Scene};
use serde_json::json;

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

fn model_rule(provider: Id, model: &str) -> Json {
    json!({"type":"single","resource":{"kind":"model","backend":{"route":"generation.model","offering":{"provider":provider,"offering":model},"config":{}}}})
}

/// A model pool owned by Eve in the topic, written with its policy and members in order; `uses` may use it.
async fn model_pool(s: &Scene, name: &str, policy: &str, rules: &[Json], uses: Option<&Who>) -> Id {
    let mut conn = s.rig.db.acquire().await.unwrap();
    let pool = orch_db::queries::resources::access_fixtures::insert_resource(
        &mut conn,
        "pool",
        Some(s.eve.id()),
        Some(s.tree.topic.base.id),
        name,
    )
    .await
    .unwrap();
    start_resource(
        &mut conn,
        ObjectRef {
            kind: ObjectKind::Pool,
            id: pool,
        },
        s.eve.id(),
        NewAccess::OnlyMe,
        Time::new(s.rig.world.now()),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE pools SET kind='model',definition=$2 WHERE id=$1")
        .bind(pool)
        .bind(json!({"kind":"model","enabled":true,"policy":{"type":policy},"lend_members":false,"members":[],"config":{}}))
        .execute(&mut *conn)
        .await
        .unwrap();
    for (position, rule) in rules.iter().enumerate() {
        sqlx::query(
            "INSERT INTO pool_members(pool_id,id,position,rule,enabled) VALUES($1,$2,$3,$4,true)",
        )
        .bind(pool)
        .bind(new_id())
        .bind(i64::try_from(position).unwrap())
        .bind(rule)
        .execute(&mut *conn)
        .await
        .unwrap();
    }
    drop(conn);
    if let Some(who) = uses {
        s.rig
            .lets_use("pool", pool, "pool.use", who, json!({"provider":{}}))
            .await;
        s.rig
            .lets_use("pool", pool, "pool.view", who, json!({}))
            .await;
    }
    pool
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
