//! Helpers for the tests of a model pool as the model of a thread: a pool of models written with its members in
//! order, and who may use it.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]
#![allow(dead_code, reason = "each test file uses some of what is here")]

use crate::places::Who;
use crate::rig::Scene;
use orch_access_contract::{decisions::ObjectRef, permissions::ObjectKind};
use orch_authz::ownership::{NewAccess, start_resource};
use orch_types::{Id, Json, Time, new_id};
use serde_json::json;

/// A member rule that is one model of a provider.
pub fn model_rule(provider: Id, model: &str) -> Json {
    json!({"type":"single","resource":{"kind":"model","backend":{"route":"generation.model","offering":{"provider":provider,"offering":model},"config":{}}}})
}

/// A model pool owned by Eve in the topic, written with its policy and members in order; `uses` may use it.
pub async fn model_pool(
    s: &Scene,
    name: &str,
    policy: &str,
    rules: &[Json],
    uses: Option<&Who>,
) -> Id {
    lending_model_pool(s, name, policy, rules, uses, false).await
}

/// As [`model_pool`], and the pool lends its members to those who may use it when `lends` is true.
pub async fn lending_model_pool(
    s: &Scene,
    name: &str,
    policy: &str,
    rules: &[Json],
    uses: Option<&Who>,
    lends: bool,
) -> Id {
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
        .bind(json!({"kind":"model","enabled":true,"policy":{"type":policy},"lend_members":lends,"members":[],"config":{}}))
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
