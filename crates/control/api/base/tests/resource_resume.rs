//! Lifecycle Enable continues exact resource-stopped work as its original author before preserving queued work.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]

mod places;
mod rig;
mod support;

use futures::FutureExt;

use orch_api_contract::environment::{EnvironmentDisable, EnvironmentEnable};
use orch_api_contract::resource_facts::{ResourcePauseQuery, ResourceResumeQuery};
use orch_api_contract::resources::{
    AgentUpdate, AgentUpdateBody, ProviderDisable, ProviderEnable, ProviderModelUpdate,
    ProviderModelUpdateBody,
};
use orch_api_contract::threads::Delivery;
use orch_link_contract::commands::{CommandKind, CommandResult, Empty};
use orch_link_contract::events::TurnOutcome;
use orch_types::{Id, Json};
use rig::{MODEL, Scene, eventually};
use serde_json::json;

type InputAuthority = (Option<Id>, Option<Json>, Option<Id>, Option<Json>);

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_resource_enable_continues_the_stopped_task_as_its_author_then_runs_the_unchanged_queue()
 {
    for kind in ["provider", "model", "agent", "environment"] {
        let mut s = Scene::new().await;
        let observe = std::env::var_os("ORCH_TEST_SQL_TIMINGS").is_some();
        if observe {
            eprintln!("resource resume kind={kind} stage=setup");
        }
        s.rig.machine.handler.on(CommandKind::AgentStop, |_| {
            Ok(CommandResult::AgentStop(Empty {}))
        });
        s.rig.machine.handler.on(CommandKind::ProviderStop, |_| {
            Ok(CommandResult::ProviderStop(Empty {}))
        });
        if kind == "environment" {
            s.on.environment = rig::queue_environment(&s).await;
            s.rig
                .lets_use(
                    "environment",
                    s.on.environment,
                    "environment.manage",
                    &s.eve,
                    json!({}),
                )
                .await;
        } else {
            let (resource, id, permission) = if kind == "agent" {
                ("agent", s.on.agent, "agent.manage")
            } else {
                ("provider", s.on.provider, "provider.manage")
            };
            s.rig
                .lets_use(resource, id, permission, &s.eve, json!({}))
                .await;
        }
        let thread = s.thread().await.base.id;
        let origin = s
            .say(
                &s.ada,
                thread,
                "Finish this task",
                Delivery::Queue,
                "original-task",
            )
            .await
            .ok()
            .input
            .id;
        let stopped = s.rig.turn_start(thread, 0).await;
        s.rig.say(thread, rig::turn_began(stopped.turn_id)).await;
        s.rig.wait_turn(stopped.turn_id, "running").await;
        let pending = s
            .say(
                &s.ada,
                thread,
                "Then do the next task",
                Delivery::Queue,
                "queued-task",
            )
            .await
            .ok()
            .input
            .id;
        let position: String =
            sqlx::query_scalar("SELECT position::text FROM thread_inputs WHERE id=$1")
                .bind(pending)
                .fetch_one(s.rig.db.pool())
                .await
                .unwrap();
        let provenance:InputAuthority=sqlx::query_as("SELECT author_id,submission_authority,run_as,run_as_authority FROM thread_inputs WHERE id=$1")
            .bind(origin).fetch_one(s.rig.db.pool()).await.unwrap();
        let model: Id = sqlx::query_scalar(
            "SELECT id FROM provider_models WHERE provider_id=$1 AND model_name=$2",
        )
        .bind(s.on.provider)
        .bind(MODEL)
        .fetch_one(s.rig.db.pool())
        .await
        .unwrap();
        match kind {
            "provider" => {
                s.rig
                    .world
                    .app
                    .call(ProviderDisable, &[&s.on.provider])
                    .token(&s.eve.token)
                    .send()
                    .await
                    .ok();
            }
            "model" => {
                let body: ProviderModelUpdateBody =
                    serde_json::from_value(json!({"enabled":false})).unwrap();
                s.rig
                    .world
                    .app
                    .call(ProviderModelUpdate, &[&s.on.provider, &model])
                    .token(&s.eve.token)
                    .body(&body)
                    .send()
                    .await
                    .ok();
            }
            "agent" => {
                let revision: i64 = sqlx::query_scalar("SELECT revision FROM agents WHERE id=$1")
                    .bind(s.on.agent)
                    .fetch_one(s.rig.db.pool())
                    .await
                    .unwrap();
                let body: AgentUpdateBody =
                    serde_json::from_value(json!({"expected_revision":revision,"disabled":true}))
                        .unwrap();
                s.rig
                    .world
                    .app
                    .call(AgentUpdate, &[&s.on.agent])
                    .token(&s.eve.token)
                    .body(&body)
                    .send()
                    .await
                    .ok();
            }
            _ => {
                s.rig
                    .world
                    .app
                    .call(EnvironmentDisable, &[&s.on.environment])
                    .token(&s.eve.token)
                    .send()
                    .await
                    .ok();
            }
        }
        s.rig
            .say(
                thread,
                rig::turn_ended(stopped.turn_id, TurnOutcome::Interrupted),
            )
            .await;
        s.rig.wait_turn(stopped.turn_id, "interrupted").await;
        eventually("the accepted native stop has settled",||async {
            !sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM jobs WHERE kind='resource_quiesce' AND state IN ('queued','running'))").fetch_one(s.rig.db.pool()).await.unwrap()
        }).await;
        let states: Vec<String> =
            sqlx::query_scalar("SELECT state FROM jobs WHERE kind='resource_quiesce'")
                .fetch_all(s.rig.db.pool())
                .await
                .unwrap();
        assert_eq!(
            states,
            ["succeeded"],
            "the stop is actually confirmed: {kind}"
        );
        let resume = ResourceResumeQuery {
            run_waiting: Some(true),
        };
        let patch = ResourcePauseQuery {
            note: None,
            run_waiting: Some(true),
        };
        match kind {
            "provider" => {
                s.rig
                    .world
                    .app
                    .call(ProviderEnable, &[&s.on.provider])
                    .token(&s.eve.token)
                    .query(&resume)
                    .send()
                    .await
                    .ok();
            }
            "model" => {
                let body: ProviderModelUpdateBody =
                    serde_json::from_value(json!({"enabled":true})).unwrap();
                s.rig
                    .world
                    .app
                    .call(ProviderModelUpdate, &[&s.on.provider, &model])
                    .token(&s.eve.token)
                    .query(&patch)
                    .body(&body)
                    .send()
                    .await
                    .ok();
            }
            "agent" => {
                let revision: i64 = sqlx::query_scalar("SELECT revision FROM agents WHERE id=$1")
                    .bind(s.on.agent)
                    .fetch_one(s.rig.db.pool())
                    .await
                    .unwrap();
                let body: AgentUpdateBody =
                    serde_json::from_value(json!({"expected_revision":revision,"disabled":false}))
                        .unwrap();
                s.rig
                    .world
                    .app
                    .call(AgentUpdate, &[&s.on.agent])
                    .token(&s.eve.token)
                    .query(&patch)
                    .body(&body)
                    .send()
                    .await
                    .ok();
            }
            _ => {
                s.rig
                    .world
                    .app
                    .call(EnvironmentEnable, &[&s.on.environment])
                    .token(&s.eve.token)
                    .query(&resume)
                    .send()
                    .await
                    .ok();
            }
        }
        let continued = if observe {
            eprintln!("resource resume kind={kind} stage=waiting-for-continue");
            match std::panic::AssertUnwindSafe(s.rig.turn_start(thread, 1))
                .catch_unwind()
                .await
            {
                Ok(start) => start,
                Err(panic) => {
                    let state = tokio::time::timeout(
                        std::time::Duration::from_secs(2),
                        sqlx::query_scalar::<_, Json>(
                        "SELECT jsonb_build_object('thread_state',t.state,'blocked_reason',t.blocked_reason,
                            'placement',e.placement,'environment_status',e.status,'disabled',e.status='disabled',
                            'has_machine',e.machine_id IS NOT NULL,'active_runtimes',
                            (SELECT count(*) FROM runtimes r WHERE r.environment_id=e.id AND r.state NOT IN ('retired','removed')))
                         FROM threads t LEFT JOIN environments e ON e.id=t.environment_id WHERE t.node_id=$1",
                        )
                        .bind(thread)
                        .fetch_optional(s.rig.db.pool()),
                    )
                    .await;
                    eprintln!("resource resume kind={kind} stage=continue-timeout state={state:?}");
                    std::panic::resume_unwind(panic);
                }
            }
        } else {
            s.rig.turn_start(thread, 1).await
        };
        let (input,content):(Id,Json)=sqlx::query_as("SELECT i.id,i.content FROM turns t JOIN thread_inputs i ON i.id=t.input_id WHERE t.id=$1").bind(continued.turn_id).fetch_one(s.rig.db.pool()).await.unwrap();
        assert_ne!(input, origin);
        assert_ne!(input, pending);
        assert_eq!(content, json!([{"type":"text","text":"Continue"}]));
        let actual:InputAuthority=sqlx::query_as("SELECT author_id,submission_authority,run_as,run_as_authority FROM thread_inputs WHERE id=$1").bind(input).fetch_one(s.rig.db.pool()).await.unwrap();
        assert_eq!(
            actual, provenance,
            "all original authority survives the manager's operation: {kind}"
        );
        assert_eq!(actual.0, Some(s.ada.id()));
        assert_ne!(actual.0, Some(s.eve.id()));
        let receipt:Json=sqlx::query_scalar("SELECT payload FROM items WHERE turn_id=$1 AND kind='marker' AND payload->>'marker'='resource_resumed'").bind(stopped.turn_id).fetch_one(s.rig.db.pool()).await.unwrap();
        assert_eq!(receipt["data"]["input_id"], input.to_string());
        assert_eq!(receipt["data"]["by"]["id"], s.eve.id().to_string());
        assert!(receipt["data"]["reason"].is_null());
        let recoveries: i64 =
            sqlx::query_scalar("SELECT count(*) FROM model_call_recovery WHERE node_id=$1")
                .bind(thread)
                .fetch_one(s.rig.db.pool())
                .await
                .unwrap();
        assert_eq!(
            recoveries, 0,
            "an administrative interruption invents no failed model call: {kind}"
        );
        s.rig.say(thread, rig::turn_began(continued.turn_id)).await;
        s.rig
            .say(
                thread,
                rig::turn_ended(continued.turn_id, TurnOutcome::Completed),
            )
            .await;
        s.rig.wait_turn(continued.turn_id, "completed").await;
        let next = s.rig.turn_start(thread, 2).await;
        let next_input: Id = sqlx::query_scalar("SELECT input_id FROM turns WHERE id=$1")
            .bind(next.turn_id)
            .fetch_one(s.rig.db.pool())
            .await
            .unwrap();
        assert_eq!(
            next_input, pending,
            "the queued input keeps its identity after Continue: {kind}"
        );
        let after: String =
            sqlx::query_scalar("SELECT position::text FROM thread_inputs WHERE id=$1")
                .bind(pending)
                .fetch_one(s.rig.db.pool())
                .await
                .unwrap();
        assert_eq!(after, position);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_provider_stop_notifies_each_person_once_only_when_that_operation_was_chosen() {
    use orch_access_contract::{decisions::ObjectRef, permissions::ObjectKind};
    use orch_api_contract::resource_facts::{FactTarget, ResourceImpactRead};
    for notify in [false, true] {
        let s = Scene::new().await;
        s.rig.machine.handler.on(CommandKind::AgentStop, |_| {
            Ok(CommandResult::AgentStop(Empty {}))
        });
        s.rig.machine.handler.on(CommandKind::ProviderStop, |_| {
            Ok(CommandResult::ProviderStop(Empty {}))
        });
        for person in [&s.ada, &s.eve] {
            s.rig
                .lets_use(
                    "provider",
                    s.on.provider,
                    "provider.manage",
                    person,
                    json!({}),
                )
                .await;
        }
        let mut threads = Vec::new();
        let mut turns = Vec::new();
        // The owner's simultaneous ten threads share one resource operation and one audience.
        for index in 0..10 {
            let thread = s.thread().await.base.id;
            s.say(
                &s.ada,
                thread,
                "Working",
                Delivery::Queue,
                &format!("running-{index}"),
            )
            .await
            .ok();
            let running = s.rig.turn_start(thread, 0).await;
            s.rig.say(thread, rig::turn_began(running.turn_id)).await;
            s.rig.wait_turn(running.turn_id, "running").await;
            s.say(
                &s.ada,
                thread,
                "Waiting",
                Delivery::Queue,
                &format!("waiting-{index}"),
            )
            .await
            .ok();
            threads.push(thread);
            turns.push((thread, running.turn_id));
        }
        let target = FactTarget {
            object: ObjectRef {
                kind: ObjectKind::Provider,
                id: s.on.provider,
            },
            model_id: None,
        };
        let plan = s
            .rig
            .world
            .app
            .call(ResourceImpactRead, &[])
            .query(&json!({"operation_notice":true}))
            .token(&s.ada.token)
            .body(&target)
            .send()
            .await
            .ok();
        let plan = plan.notification.unwrap();
        assert!(!plan.default_on);
        // A provider's stop tells the people whose own visible work it touches: ada owns the threads, and eve, who
        // manages the provider with no thread on it, is not among them.
        assert!(plan.people >= 1);
        let query = serde_json::from_value::<orch_api_contract::resource_facts::ResourceStopQuery>(
            json!({"notify":notify,"notification_review":plan.preview_id}),
        )
        .unwrap();
        s.rig
            .world
            .app
            .call(ProviderDisable, &[&s.on.provider])
            .token(&s.ada.token)
            .query(&query)
            .send()
            .await
            .ok();
        for (thread, turn) in turns {
            s.rig
                .say(thread, rig::turn_ended(turn, TurnOutcome::Interrupted))
                .await;
            s.rig.wait_turn(turn, "interrupted").await;
        }
        eventually("the grouped resource stop settles", || async {
            !sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM jobs WHERE kind='resource_quiesce' AND state IN ('queued','running'))").fetch_one(s.rig.db.pool()).await.unwrap()
        }).await;
        let duplicates:i64=sqlx::query_scalar("SELECT count(*) FROM notifications WHERE node_id=ANY($1) AND kind IN ('thread.blocked','turn.completed','turn.failed')").bind(&threads).fetch_one(s.rig.db.pool()).await.unwrap();
        assert_eq!(
            duplicates, 0,
            "child work must not bypass the per-operation choice"
        );
        let grouped:Vec<(Id,i64)>=sqlx::query_as("SELECT user_id,count(*) FROM notifications WHERE kind='environment.attention' AND data ? 'operation_id' GROUP BY user_id").fetch_all(s.rig.db.pool()).await.unwrap();
        assert!(grouped.iter().all(|(_, count)| *count == 1));
        assert_eq!(!grouped.is_empty(), notify);
        assert!(
            grouped.iter().all(|(user, _)| *user != s.eve.id()),
            "a provider's manager with no thread on it is told nothing"
        );
    }
}
