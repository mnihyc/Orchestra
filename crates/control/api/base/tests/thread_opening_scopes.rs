//! A compound thread read retains its own namespace, actual panes and original publication sources.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "native HTTP integration assertions"
)]
mod places;
mod rig;
mod rig_tool_source;
mod support;

use chrono::Duration;
use http::StatusCode;
use orch_access_contract::key_scope::KeyScope;
use orch_agent_contract::events::OrchTool;
use orch_api_contract::common::ErrorCode;
use orch_api_contract::input_schedules::{
    InputScheduleDelete, InputScheduleGet, InputScheduleState, InputScheduleUpdate,
    InputScheduleUpdateBody,
};
use orch_api_contract::settings::{NodeSettingSet, NodeSettingSetBody};
use orch_api_contract::threads::{
    ContentPart, Delivery, ThreadDraftSet, ThreadDraftSetBody, ThreadOpening, ThreadOpeningGet,
    ThreadOpeningGetQuery, ThreadSyncGet, ThreadSyncGetQuery,
};
use orch_api_contract::usage::{CapInput, CapMeter, CapSplit, CapSubjectInput, UsageCapCreate};
use orch_api_core::middleware::authentication::token_hash;
use orch_api_core::testing::RawReply;
use orch_db::queries::identity;
use orch_engine::commands::Commands;
use orch_engine::tools::CallContext;
use orch_settings::Target;
use orch_types::{Id, Json, new_id};
use places::Who;
use rig::Scene;
use serde_json::json;
use std::time::Duration as Wait;
use tokio::task::JoinHandle;

const OP: &str = "ThreadOpeningGet";
const PRIVATE_DRAFT: &str = "The selected author's unfinished private question";
const WAIT: Wait = Wait::from_secs(30);

#[tokio::test]
async fn signing_in_restores_the_shell_and_the_saved_threads_authorized_first_screen_together() {
    use orch_api_contract::auth::{MeLandingGet, MeLandingQuery};
    use orch_api_contract::personal::MeStateSet;

    let s = Scene::without_supervisor().await;
    let app = &s.rig.world.app;
    let thread = s.thread().await.base.id;
    draft(&s, thread).await;
    app.call(MeStateSet, &[&"sidebar"])
        .token(&s.ada.token)
        .body(&json!({"last_place":{"node_id":thread,"route":format!("/thread/{thread}")}}))
        .send()
        .await
        .ok();
    let reply = app
        .call(MeLandingGet, &[])
        .token(&s.ada.token)
        .query(&MeLandingQuery::default())
        .send()
        .await
        .ok();
    assert_eq!(reply.shell.person.user.id, s.ada.id());
    let data = serde_json::to_value(&reply.thread).unwrap();
    assert_eq!(data["status"], "ready");
    assert_eq!(data["data"]["sync"]["thread"]["id"], json!(thread));
    assert!(data["data"]["draft"].to_string().contains(PRIVATE_DRAFT));

    // The conversation the device names, read beside the shell, gives the same first screen.
    let named = app
        .call(MeLandingGet, &[])
        .token(&s.ada.token)
        .query(&MeLandingQuery {
            thread: Some(thread),
        })
        .send()
        .await
        .ok();
    assert_eq!(named.shell.person.user.id, s.ada.id());
    assert_eq!(named.thread_id, Some(thread));
    let named = serde_json::to_value(&named.thread).unwrap();
    assert_eq!(named["status"], "ready");
    assert_eq!(named["data"]["sync"]["thread"]["id"], json!(thread));
    assert!(named["data"]["draft"].to_string().contains(PRIVATE_DRAFT));

    let other = app
        .call(MeLandingGet, &[])
        .token(&s.bea.token)
        .query(&MeLandingQuery {
            thread: Some(thread),
        })
        .send()
        .await
        .ok();
    assert_eq!(other.shell.person.user.id, s.bea.id());
    let denied = serde_json::to_value(&other.thread).unwrap();
    assert!(matches!(
        denied["problem"]["status"].as_u64(),
        Some(403 | 404)
    ));
    assert!(!denied.to_string().contains(PRIVATE_DRAFT));
}

#[tokio::test]
async fn one_cookie_request_restores_the_reader_and_opens_only_a_thread_they_can_read() {
    use orch_api_contract::auth::AuthSessionThreadOpen;
    use orch_api_contract::common::CSRF_HEADER;

    let s = Scene::without_supervisor().await;
    let thread = s.thread().await.base.id;
    draft(&s, thread).await;
    let call = || s.rig.world.app.call(AuthSessionThreadOpen, &[&thread]);
    assert!(!call().send_bytes().await.status.is_success());
    let anonymous = call().header(CSRF_HEADER, "1").send().await.ok();
    assert!(anonymous.is_none());
    let signed = s.rig.world.sign_in(&s.ada.person).await;
    let reply = call()
        .header(CSRF_HEADER, "1")
        .header("cookie", &signed.browser())
        .send_bytes()
        .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(reply.headers.contains_key("set-cookie"));
    let result = body(&reply);
    assert_eq!(result["session"]["user"]["id"], json!(s.ada.id()));
    assert!(
        result["session"]["access_token"]
            .as_str()
            .is_some_and(|value| !value.is_empty())
    );
    assert_eq!(result["opening"]["status"], "ready");
    assert_eq!(
        result["opening"]["data"]["sync"]["thread"]["id"],
        json!(thread)
    );
    assert!(
        result["opening"]["data"]["draft"]
            .to_string()
            .contains(PRIVATE_DRAFT)
    );

    let stranger = s.rig.world.sign_in(&s.bea.person).await;
    let denied = call()
        .header(CSRF_HEADER, "1")
        .header("cookie", &stranger.browser())
        .send_bytes()
        .await;
    let denied = body(&denied);
    assert_eq!(denied["session"]["user"]["id"], json!(s.bea.id()));
    assert!(matches!(
        denied["opening"]["problem"]["status"].as_u64(),
        Some(403 | 404)
    ));
    assert!(!denied.to_string().contains(PRIVATE_DRAFT));

    let missing = new_id();
    let refused = s
        .rig
        .world
        .app
        .call(AuthSessionThreadOpen, &[&missing])
        .header(CSRF_HEADER, "1")
        .header("cookie", &signed.browser())
        .send_bytes()
        .await;
    assert_eq!(refused.status, StatusCode::OK);
    let result = body(&refused);
    assert_eq!(result["session"]["user"]["id"], json!(s.ada.id()));
    assert_eq!(result["opening"]["status"], "failed");
    assert!(matches!(
        result["opening"]["problem"]["status"].as_u64(),
        Some(403 | 404)
    ));
    assert!(!result.to_string().contains(PRIVATE_DRAFT));
}

/// The lines of a page opening, the session's first, then each read by its position.
fn opening_lines(reply: &RawReply) -> (Json, std::collections::BTreeMap<u64, Json>) {
    let mut lines = reply
        .raw
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice::<Json>(line).unwrap());
    let session = lines.next().unwrap();
    let reads = lines
        .map(|line| (line["read"].as_u64().unwrap(), line))
        .collect();
    (session, reads)
}

#[tokio::test]
async fn one_cookie_request_restores_the_reader_and_answers_each_first_read_of_a_page_as_that_read()
{
    use orch_api_contract::auth::{AuthSessionOpen, MeBootstrapGet};
    use orch_api_contract::common::CSRF_HEADER;

    let s = Scene::without_supervisor().await;
    let thread = s.thread().await.base.id;
    draft(&s, thread).await;
    let missing = new_id();
    let reads = [
        "/me/bootstrap".to_owned(),
        format!("/threads/{thread}/opening"),
        format!("/threads/{missing}/opening"),
        "me/bootstrap".to_owned(),
    ];
    let query = form_urlencoded::Serializer::new(String::new())
        .extend_pairs(reads.iter().map(|read| ("read", read)))
        .finish();
    let call = || s.rig.world.app.call(AuthSessionOpen, &[]).raw_query(&query);
    assert!(!call().send_bytes().await.status.is_success());
    let anonymous = call().header(CSRF_HEADER, "1").send_bytes().await;
    assert_eq!(anonymous.status, StatusCode::OK);
    let (session, answered) = opening_lines(&anonymous);
    assert_eq!(session, json!({"session": null}));
    assert!(answered.is_empty());

    let signed = s.rig.world.sign_in(&s.ada.person).await;
    let reply = call()
        .header(CSRF_HEADER, "1")
        .header("cookie", &signed.browser())
        .send_bytes()
        .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(reply.headers.contains_key("set-cookie"));
    assert_eq!(
        reply.headers.get("content-type").unwrap(),
        "application/x-ndjson"
    );
    let (session, answered) = opening_lines(&reply);
    assert_eq!(session["session"]["user"]["id"], json!(s.ada.id()));
    let token = session["session"]["access_token"].as_str().unwrap();
    assert!(!token.is_empty());
    assert_eq!(answered.len(), reads.len());
    // The shell is the shell the issued credential reads by itself.
    let shell = ok(s
        .rig
        .world
        .app
        .call(MeBootstrapGet, &[])
        .header("authorization", &format!("Bearer {token}"))
        .send_bytes()
        .await);
    assert_eq!(answered[&0]["status"], "ready");
    assert_eq!(answered[&0]["data"]["person"], shell["person"]);
    assert_eq!(answered[&1]["status"], "ready");
    assert_eq!(answered[&1]["data"]["sync"]["thread"]["id"], json!(thread));
    assert!(
        answered[&1]["data"]["draft"]
            .to_string()
            .contains(PRIVATE_DRAFT)
    );
    assert_eq!(answered[&2]["status"], "failed");
    assert!(matches!(
        answered[&2]["problem"]["status"].as_u64(),
        Some(403 | 404)
    ));
    assert_eq!(answered[&3]["status"], "failed");
    assert_eq!(answered[&3]["problem"]["status"], json!(400));

    let stranger = s.rig.world.sign_in(&s.bea.person).await;
    let denied = call()
        .header(CSRF_HEADER, "1")
        .header("cookie", &stranger.browser())
        .send_bytes()
        .await;
    let (session, answered) = opening_lines(&denied);
    assert_eq!(session["session"]["user"]["id"], json!(s.bea.id()));
    assert_eq!(answered[&1]["status"], "failed");
    assert!(matches!(
        answered[&1]["problem"]["status"].as_u64(),
        Some(403 | 404)
    ));
    assert!(!String::from_utf8_lossy(&denied.raw).contains(PRIVATE_DRAFT));
}

#[tokio::test]
async fn retained_input_continuations_keep_the_ordinary_thread_read_boundary_without_repeating_items()
 {
    use orch_api_contract::threads::{
        ThreadInputCancel, ThreadInputCreate, ThreadInputCreateBody, ThreadItemList,
        ThreadItemListQuery,
    };
    let s = Scene::without_supervisor().await;
    let thread = s.thread().await.base.id;
    sqlx::query("UPDATE environments SET status='failed',status_detail='not started' WHERE id=$1")
        .bind(s.on.environment)
        .execute(s.rig.db.pool())
        .await
        .unwrap();
    let mut accepted = Vec::new();
    for index in 0..3 {
        let created = s
            .rig
            .world
            .app
            .call(ThreadInputCreate, &[&thread])
            .token(&s.ada.token)
            .body(&ThreadInputCreateBody {
                draft_sent: false,
                content: vec![ContentPart::Text {
                    text: format!("Retained authored input {index}"),
                }],
                delivery: Delivery::Queue,
                client_id: format!("retained-author-{index}"),
                bypass: None,
                native_action: None,
                plan: false,
            })
            .send()
            .await
            .ok()
            .into_full()
            .unwrap();
        s.rig
            .world
            .app
            .call(ThreadInputCancel, &[&thread, &created.input.id])
            .token(&s.ada.token)
            .send()
            .await
            .ok();
        accepted.push(created.input.id);
    }
    let opened: ThreadOpening = serde_json::from_value(ok(open(
        &s,
        &s.ada.token,
        thread,
        &ThreadOpeningGetQuery {
            limit: Some(1),
            ..Default::default()
        },
    )
    .await))
    .unwrap();
    assert_eq!(opened.sync.retained_inputs.len(), 1);
    assert_eq!(opened.sync.retained_inputs[0].id, accepted[0]);
    let cursor = opened.sync.retained_inputs_next[0].cursor.clone();
    let query = ThreadItemListQuery {
        retained_inputs_cursor: Some(cursor),
        limit: Some(1),
        ..Default::default()
    };
    let denied = s
        .rig
        .world
        .app
        .call(ThreadItemList, &[&thread])
        .token(&s.bea.token)
        .query(&query)
        .send_bytes()
        .await;
    assert!(matches!(
        denied.status,
        StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
    ));
    assert!(!String::from_utf8_lossy(&denied.raw).contains("Retained authored input"));
    let only_thread = key(
        &s,
        &s.ada,
        // Stored-content readers admit their read selection separately from inspection.
        vec![rule_for("ThreadItemList.read", "thread", thread, "read")],
    )
    .await;
    let page = s
        .rig
        .world
        .app
        .call(ThreadItemList, &[&thread])
        .token(&only_thread.secret)
        .query(&query)
        .send()
        .await
        .ok();
    assert!(page.items.is_empty());
    assert_eq!(page.retained_inputs.len(), 1);
    assert_eq!(page.retained_inputs[0].id, accepted[1]);
    assert_eq!(
        page.retained_inputs[0].after_item,
        opened.sync.retained_inputs[0].after_item
    );
    assert!(
        page.retained_inputs[0]
            .outcome
            .as_ref()
            .unwrap()
            .by
            .is_some()
    );
    assert_eq!(page.retained_inputs_next.len(), 1);
}

struct Key {
    id: Id,
    secret: String,
}
fn rule_for(operation: &str, kind: &str, id: Id, action: &str) -> Json {
    json!({"target":{"kind":kind,"id":id,"reach":"self"},
        "allow":[{"operation":operation,"actions":[action]}]})
}
fn rule(kind: &str, id: Id) -> Json {
    rule_for(OP, kind, id, "read")
}
fn full(s: &Scene, thread: Id) -> Vec<Json> {
    vec![
        rule("thread", thread),
        rule("provider", s.on.provider),
        rule("agent", s.on.agent),
        rule("environment", s.on.environment),
        rule("org", s.tree.org.base.id),
        rule("project", s.tree.project.base.id),
        rule("topic", s.tree.topic.base.id),
    ]
}
async fn key(s: &Scene, actor: &Who, rules: Vec<Json>) -> Key {
    let scope: KeyScope = serde_json::from_value(json!({"rules":rules})).unwrap();
    assert!(scope.validate().is_empty());
    let issued_key_id = new_id();
    let value = Key {
        id: issued_key_id,
        secret: orch_api_core::middleware::authentication::new_api_token(issued_key_id),
    };
    identity::create_api_token_scoped(
        &mut *s.rig.world.conn().await,
        &identity::NewApiToken {
            id: value.id,
            user_id: actor.id(),
            name: "Compound native reader fixture",
            token_hash: &token_hash(&value.secret),
            scopes: &[],
            node_id: None,
            at: s.rig.world.now(),
            expires_at: Some(s.rig.world.now() + Duration::hours(1)),
        },
        Some(&json!(scope)),
    )
    .await
    .unwrap();
    value
}
async fn open(s: &Scene, token: &str, thread: Id, query: &ThreadOpeningGetQuery) -> RawReply {
    s.rig
        .world
        .app
        .call(ThreadOpeningGet, &[&thread])
        .token(token)
        .query(query)
        .send_bytes()
        .await
}
// The scoped subscriber follows this request's polls and retains query shapes for failures.
async fn profiled<F: std::future::Future>(
    future: F,
) -> (F::Output, usize, support::failure_trace::FailureTrace) {
    use tracing::instrument::WithSubscriber;
    support::Statements::now();
    // Retain the observed 487-query request plus its native and pool checkpoints.
    let trace =
        support::failure_trace::FailureTrace::with_tail("Opening statement budget", WAIT, 1024);
    let recorder = trace.recorder();
    let output = future.with_subscriber(recorder.clone()).await;
    let heard = recorder.heard();
    let statements = heard
        .split_whitespace()
        .find_map(|entry| entry.strip_prefix("sqlx::query="))
        .expect("the native request emitted real SQL events")
        .parse()
        .unwrap();
    (output, statements, trace)
}

fn body(reply: &RawReply) -> Json {
    serde_json::from_slice(&reply.raw).unwrap()
}
fn ok(reply: RawReply) -> Json {
    assert_eq!(
        reply.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&reply.raw)
    );
    body(&reply)
}
async fn draft(s: &Scene, thread: Id) {
    s.rig
        .world
        .app
        .call(ThreadDraftSet, &[&thread])
        .token(&s.ada.token)
        .body(&ThreadDraftSetBody {
            native_action: None,
            content: vec![ContentPart::Text {
                text: PRIVATE_DRAFT.into(),
            }],
            delivery: Delivery::Queue,
            review_comments: None,
        })
        .send()
        .await
        .ok();
}

async fn pending_schedule(s: &Scene, thread: Id, note: &str) -> Id {
    s.rig
        .world
        .set_at(Target::Node(thread), "threads.agent_schedules", json!("on"))
        .await;
    let turn = rig_tool_source::active(s, thread).await.unwrap();
    let reference = format!("opening-schedule-{}", new_id());
    s.rig
        .engine
        .answer_tool_call(&CallContext {
            machine: s.rig.machine_id,
            thread,
            turn,
            call_ref: reference.clone(),
            attempt: None,
            tool: OrchTool::Schedule,
            arguments: json!({"in_seconds":600,"note":note}),
        })
        .await
        .unwrap();
    let reply = s
        .rig
        .commands
        .retained_body(orch_engine::ids::tool_result(thread, &reference))
        .await
        .unwrap()
        .expect("the native tool command retains its schedule answer");
    assert!(reply["error"].is_null(), "{reply}");
    serde_json::from_value(reply["result"]["id"].clone()).unwrap()
}

#[tokio::test]
async fn pending_agent_lines_are_native_opening_sources_and_never_borrow_schedule_get() {
    let s = Scene::new().await;
    let thread = s.thread().await.base.id;
    let note = format!(
        "{}PRIVATE_DEFINITION_TAIL",
        "A safe pending label ".repeat(8)
    );
    let schedule = pending_schedule(&s, thread, &note).await;
    let paused = pending_schedule(&s, thread, "Paused continuation").await;
    let before = s
        .rig
        .world
        .app
        .call(InputScheduleGet, &[&paused])
        .token(&s.ada.token)
        .send()
        .await
        .ok();
    s.rig
        .world
        .app
        .call(InputScheduleUpdate, &[&paused])
        .token(&s.ada.token)
        .body(&InputScheduleUpdateBody {
            revision: before.revision,
            state: Some(InputScheduleState::Paused),
            ..Default::default()
        })
        .send()
        .await
        .ok();
    let other = s
        .thread_by(&s.ada, "Another schedule destination")
        .await
        .base
        .id;
    let foreign = pending_schedule(&s, other, "Other thread continuation").await;
    let (reply, reads) = support::Statements::queries(open(
        &s,
        &s.ada.token,
        thread,
        &ThreadOpeningGetQuery::default(),
    ))
    .await;
    let ordinary = ok(reply);
    let schedule_reads: Vec<_> = reads
        .statements
        .iter()
        .filter(|(sql, _)| sql.contains("FROM input_schedules") && sql.contains("next_run_at"))
        .collect();
    assert_eq!(
        schedule_reads.len(),
        1,
        "the pending lines and their topic stamp use one read"
    );
    let (sql, measured) = schedule_reads[0];
    assert_eq!(
        measured.rows, 1,
        "only the active schedule for this thread crosses the database boundary"
    );
    assert!(
        !sql.contains("SELECT * FROM input_schedules")
            && !sql.contains("s.content")
            && !sql.contains("s.timing"),
        "the opening reads only the pending line and its source"
    );
    let pending = &ordinary["pending_agent_schedules"];
    assert_eq!(pending["status"], "ready");
    assert_eq!(pending["data"]["items"].as_array().unwrap().len(), 1);
    let line = &pending["data"]["items"][0];
    assert_eq!(line["id"], json!(schedule));
    assert_eq!(line["state"], "active");
    assert!(line["next_run_at"].is_string());
    assert_eq!(line.as_object().unwrap().len(), 4);
    assert!(!pending.to_string().contains("PRIVATE_DEFINITION_TAIL"));
    assert!(!pending.to_string().contains("input_authority"));
    assert!(!pending.to_string().contains("native_action"));
    assert!(!pending.to_string().contains(&paused.to_string()));
    assert!(!pending.to_string().contains(&foreign.to_string()));

    let mut borrowed = full(&s, thread);
    borrowed.push(rule_for("InputScheduleGet", "schedule", schedule, "read"));
    let wrong_namespace = key(&s, &s.ada, borrowed).await;
    let refused = ok(open(
        &s,
        &wrong_namespace.secret,
        thread,
        &ThreadOpeningGetQuery::default(),
    )
    .await);
    assert_eq!(refused["pending_agent_schedules"]["status"], "failed");
    assert_eq!(refused["sync"]["thread"]["id"], json!(thread));
    assert!(
        !refused["pending_agent_schedules"]
            .to_string()
            .contains(&schedule.to_string())
    );

    let mut rules = full(&s, thread);
    rules.push(rule("schedule", schedule));
    let reader = key(&s, &s.ada, rules).await;
    let allowed = ok(open(
        &s,
        &reader.secret,
        thread,
        &ThreadOpeningGetQuery::default(),
    )
    .await);
    assert_eq!(
        allowed["pending_agent_schedules"],
        ordinary["pending_agent_schedules"]
    );
    let mut wrong_target = full(&s, thread);
    wrong_target.push(rule("schedule", new_id()));
    let reader = key(&s, &s.ada, wrong_target).await;
    let refused = ok(open(
        &s,
        &reader.secret,
        thread,
        &ThreadOpeningGetQuery::default(),
    )
    .await);
    assert_eq!(refused["pending_agent_schedules"]["status"], "failed");
    s.rig
        .world
        .app
        .call(InputScheduleDelete, &[&schedule])
        .token(&s.ada.token)
        .send()
        .await
        .ok();
    let cancelled = ok(open(&s, &s.ada.token, thread, &ThreadOpeningGetQuery::default()).await);
    assert_eq!(
        cancelled["pending_agent_schedules"]["data"]["items"],
        json!([])
    );
}
async fn activity_wait(s: &Scene, pid: i32, request: &JoinHandle<RawReply>) {
    tokio::time::timeout(WAIT,async {
        loop {
            assert!(!request.is_finished(),"the native screen must reach its real publication wait");
            let blocked:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock' AND $1=ANY(pg_blocking_pids(pid)) AND query LIKE '%INSERT INTO api_token_activity%')")
                .bind(pid).fetch_one(s.rig.db.pool()).await.unwrap();
            if blocked { break; }
            tokio::task::yield_now().await;
        }
    }).await.expect("the actual activity write follows the successful read snapshot");
}

#[tokio::test]
async fn an_opening_uses_its_own_thread_read_and_preserves_the_callers_draft_and_native_window() {
    let s = Scene::new().await;
    let thread = s.thread().await.base.id;
    s.exchange(
        thread,
        0,
        "Original authored prompt",
        "Original native answer",
    )
    .await;
    rig::eventually("the native terminal accounting is committed", || async {
        !orch_db::queries::threads::turn_end_work_pending(&mut *s.rig.world.conn().await, thread)
            .await
            .unwrap()
    })
    .await;
    draft(&s, thread).await;
    let reader = key(&s, &s.ada, vec![rule("thread", thread)]).await;
    let query = ThreadOpeningGetQuery {
        limit: Some(1),
        ..Default::default()
    };
    let opened = ok(open(&s, &reader.secret, thread, &query).await);
    let ordinary = ok(open(&s, &s.ada.token, thread, &query).await);
    assert_eq!(opened["sync"]["thread"]["id"], json!(thread));
    assert_eq!(opened["sync"]["items"], ordinary["sync"]["items"]);
    for opening in [&opened, &ordinary] {
        assert!(opening.get("outline").is_none());
        assert!(opening.get("settings").is_none());
        assert!(opening["sync"]["projection"].is_object());
    }
    assert_eq!(opened["draft"], ordinary["draft"]);
    assert!(opened["draft"].to_string().contains(PRIVATE_DRAFT));
    assert!(
        opened["parameters"].is_null(),
        "binding sources are an independent Read"
    );
    assert!(ordinary["parameters"].is_object());
    assert!(opened.get("settings").is_none());
    assert_eq!(
        s.rig
            .world
            .app
            .call(ThreadSyncGet, &[&thread])
            .token(&reader.secret)
            .query(&ThreadSyncGetQuery::default())
            .send_bytes()
            .await
            .status,
        StatusCode::FORBIDDEN,
        "the opening's Read never lends its child reader's namespace"
    );
    let viewer = key(&s, &s.cai, vec![rule("thread", thread)]).await;
    let viewed = ok(open(&s, &viewer.secret, thread, &query).await);
    assert!(viewed["draft"].is_null());
    assert!(!viewed.to_string().contains(PRIVATE_DRAFT));
}

#[tokio::test]
async fn child_namespaces_wrong_targets_and_write_do_not_admit_the_opening() {
    let s = Scene::new().await;
    let thread = s.thread().await.base.id;
    let other = s.thread_by(&s.ada, "Another native thread").await.base.id;
    for rules in [
        vec![rule("thread", other)],
        vec![rule_for(OP, "thread", thread, "write")],
        [
            "ThreadSyncGet",
            "ThreadDraftGet",
            "ThreadParameterGet",
            "ThreadLimitsGet",
            "NodeSettingList",
        ]
        .map(|operation| rule_for(operation, "thread", thread, "read"))
        .to_vec(),
    ] {
        let reader = key(&s, &s.ada, rules).await;
        let reply = open(
            &s,
            &reader.secret,
            thread,
            &ThreadOpeningGetQuery::default(),
        )
        .await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN);
        assert!(!String::from_utf8_lossy(&reply.raw).contains("Fix login"));
    }
    let outsider = key(&s, &s.bea, full(&s, thread)).await;
    assert_eq!(
        open(
            &s,
            &outsider.secret,
            thread,
            &ThreadOpeningGetQuery::default()
        )
        .await
        .status,
        StatusCode::FORBIDDEN,
        "scope cannot supply the native conversation View"
    );
}

#[tokio::test]
async fn native_parameter_sources_require_this_operation_and_do_not_borrow_provider_get() {
    let s = Scene::new().await;
    let thread = s.thread().await.base.id;
    let mut borrowed = full(&s, thread);
    borrowed.retain(|rule| rule["target"]["kind"] != "provider");
    borrowed.push(rule_for("ProviderGet", "provider", s.on.provider, "read"));
    let reader = key(&s, &s.ada, borrowed).await;
    let opened = ok(open(
        &s,
        &reader.secret,
        thread,
        &ThreadOpeningGetQuery::default(),
    )
    .await);
    assert!(opened["parameters"].is_null());
    let reader = key(&s, &s.ada, full(&s, thread)).await;
    let opened = ok(open(
        &s,
        &reader.secret,
        thread,
        &ThreadOpeningGetQuery::default(),
    )
    .await);
    let ordinary = ok(open(&s, &s.ada.token, thread, &ThreadOpeningGetQuery::default()).await);
    assert!(opened["parameters"].is_object());
    assert_eq!(
        opened["parameters"]["model"]["options"],
        ordinary["parameters"]["model"]["options"]
    );
    assert_eq!(
        opened["parameters"]["effort"]["value"],
        ordinary["parameters"]["effort"]["value"]
    );
    assert_eq!(opened["parameters"]["provider"]["id"], json!(s.on.provider));
    assert_eq!(
        opened["parameters"]["provider"]["name"],
        ordinary["parameters"]["provider"]["name"]
    );
    assert_eq!(
        opened["parameters"]["provider"]["access"],
        ordinary["parameters"]["provider"]["access"]
    );
}

#[tokio::test]
async fn composer_values_keep_their_provenance_with_only_the_openings_own_names() {
    let s = Scene::new().await;
    let topic = s.tree.topic.base.id;
    for (name, value) in [
        ("agent.model", json!(rig::MODEL)),
        ("agent.effort", json!("high")),
    ] {
        s.rig
            .world
            .app
            .call(NodeSettingSet, &[&topic, &name])
            .token(&s.ada.token)
            .body(&NodeSettingSetBody {
                model_choice: None,
                value,
                locked: None,
                expected_revision: None,
            })
            .send()
            .await
            .ok();
    }
    let thread = s.thread().await.base.id;
    let ordinary = ok(open(&s, &s.ada.token, thread, &ThreadOpeningGetQuery::default()).await);
    let ordinary_effort = &ordinary["parameters"]["effort"];
    assert_eq!(ordinary_effort["value"], "high");
    assert_eq!(ordinary_effort["source"]["node"]["id"], json!(topic));
    let reader = key(
        &s,
        &s.ada,
        vec![
            rule("thread", thread),
            rule("provider", s.on.provider),
            rule("agent", s.on.agent),
            rule("environment", s.on.environment),
            rule_for("NodeSettingList", "topic", topic, "read"),
        ],
    )
    .await;
    let opened = ok(open(
        &s,
        &reader.secret,
        thread,
        &ThreadOpeningGetQuery::default(),
    )
    .await);
    let setting = &opened["parameters"]["effort"];
    assert_eq!(setting["value"], ordinary_effort["value"]);
    assert_eq!(setting["source"]["node"]["id"], json!(topic));
    assert!(setting["source"]["node"]["name"].is_null());
    assert_eq!(setting["source"]["node"]["redacted"], true);
    let reader = key(
        &s,
        &s.ada,
        vec![
            rule("thread", thread),
            rule("provider", s.on.provider),
            rule("agent", s.on.agent),
            rule("environment", s.on.environment),
            rule("topic", topic),
        ],
    )
    .await;
    let opened = ok(open(
        &s,
        &reader.secret,
        thread,
        &ThreadOpeningGetQuery::default(),
    )
    .await);
    let setting = &opened["parameters"]["effort"];
    assert_eq!(setting["value"], ordinary_effort["value"]);
    assert_eq!(
        setting["source"]["node"]["name"],
        json!(s.tree.topic.base.name)
    );
    assert_eq!(setting["source"]["node"]["redacted"], false);
}

#[tokio::test]
async fn a_limits_pane_keeps_the_actual_reached_cap_or_is_unavailable_as_a_whole() {
    let s = Scene::new().await;
    let thread = s.thread().await.base.id;
    let running = s
        .thread_by(&s.ada, "Another current native turn")
        .await
        .base
        .id;
    let cap = s
        .rig
        .world
        .app
        .call(UsageCapCreate, &[])
        .token(&s.ada.token)
        .body(&CapInput {
            node_id: Some(s.tree.topic.base.id),
            provider_id: None,
            subject: CapSubjectInput::Everyone,
            split: CapSplit::Shared,
            models: None,
            services: None,
            purposes: None,
            tiers: None,
            harness_kinds: None,
            meter: CapMeter::Running,
            period: None,
            counted_from: None,
            amount: Some("1".into()),
            at_limit: None,
            warn_percent: None,
            uncounted: None,
            note: None,
        })
        .send()
        .await
        .ok()
        .into_full()
        .unwrap();
    s.say(
        &s.ada,
        running,
        "Keep this actual native turn running",
        Delivery::Queue,
        "actual-cap-holder",
    )
    .await
    .ok();
    let start = s.rig.turn_start(running, 0).await;
    s.rig.say(running, rig::turn_began(start.turn_id)).await;
    s.rig.wait_turn(start.turn_id, "running").await;
    let ordinary = ok(open(&s, &s.ada.token, thread, &ThreadOpeningGetQuery::default()).await);
    let native = ordinary["limits"]["reached"].as_array().unwrap();
    assert_eq!(
        native.len(),
        1,
        "the real cap is reached before scope assertions"
    );
    assert_eq!(native[0]["cap"]["cap"]["id"], json!(cap.id));
    let narrow = key(&s, &s.ada, vec![rule("thread", thread)]).await;
    let opened = ok(open(
        &s,
        &narrow.secret,
        thread,
        &ThreadOpeningGetQuery::default(),
    )
    .await);
    assert!(
        opened["limits"].is_null(),
        "never a misleading empty list from a partial key"
    );
    let complete = key(
        &s,
        &s.ada,
        vec![rule("thread", thread), rule("topic", s.tree.topic.base.id)],
    )
    .await;
    let opened = ok(open(
        &s,
        &complete.secret,
        thread,
        &ThreadOpeningGetQuery::default(),
    )
    .await);
    assert_eq!(
        opened["limits"]["reached"][0]["cap"]["cap"]["id"],
        json!(cap.id)
    );
    assert_eq!(opened["limits"]["reached"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn an_opened_parameter_body_cannot_borrow_a_later_narrower_read_at_publication() {
    let s = Scene::new().await;
    let thread = s.thread().await.base.id;
    draft(&s, thread).await;
    let reader = key(&s, &s.ada, full(&s, thread)).await;
    let premise = ok(open(
        &s,
        &reader.secret,
        thread,
        &ThreadOpeningGetQuery::default(),
    )
    .await);
    assert!(premise["parameters"].is_object());
    let mut blocker = s.rig.db.pool().begin().await.unwrap();
    sqlx::query("LOCK TABLE api_token_activity IN SHARE MODE")
        .execute(&mut *blocker)
        .await
        .unwrap();
    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *blocker)
        .await
        .unwrap();
    let app = s.rig.world.app.clone();
    let secret = reader.secret.clone();
    let request = tokio::spawn(async move {
        let call = app
            .call(ThreadOpeningGet, &[&thread])
            .token(&secret)
            .query(&ThreadOpeningGetQuery::default());
        call.send_bytes().await
    });
    activity_wait(&s, pid, &request).await;
    let scope: KeyScope = serde_json::from_value(json!({"rules":[rule("thread",thread)]})).unwrap();
    sqlx::query("UPDATE api_tokens SET operation_scope=$2 WHERE id=$1")
        .bind(reader.id)
        .bind(json!(scope))
        .execute(s.rig.db.pool())
        .await
        .unwrap();
    blocker.commit().await.unwrap();
    let refused = tokio::time::timeout(WAIT, request).await.unwrap().unwrap();
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert!(!String::from_utf8_lossy(&refused.raw).contains(PRIVATE_DRAFT));
    let fresh = ok(open(
        &s,
        &reader.secret,
        thread,
        &ThreadOpeningGetQuery::default(),
    )
    .await);
    assert!(
        fresh["parameters"].is_null(),
        "a new admitted read can still open its real narrower screen"
    );
}

#[tokio::test]
async fn a_native_screen_is_not_returned_after_the_original_key_expires_in_activity_bookkeeping() {
    let s = Scene::new().await;
    let thread = s.thread().await.base.id;
    draft(&s, thread).await;
    let reader = key(&s, &s.ada, vec![rule("thread", thread)]).await;
    let mut blocker = s.rig.db.pool().begin().await.unwrap();
    sqlx::query("LOCK TABLE api_token_activity IN SHARE MODE")
        .execute(&mut *blocker)
        .await
        .unwrap();
    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *blocker)
        .await
        .unwrap();
    let app = s.rig.world.app.clone();
    let request = tokio::spawn(async move {
        let call = app
            .call(ThreadOpeningGet, &[&thread])
            .token(&reader.secret)
            .query(&ThreadOpeningGetQuery::default());
        call.send_bytes().await
    });
    activity_wait(&s, pid, &request).await;
    s.rig.world.advance(Duration::hours(2));
    blocker.commit().await.unwrap();
    let refused = tokio::time::timeout(WAIT, request).await.unwrap().unwrap();
    assert_eq!(refused.status, StatusCode::UNAUTHORIZED);
    assert!(!String::from_utf8_lossy(&refused.raw).contains(PRIVATE_DRAFT));
}

#[tokio::test]
async fn the_opening_keeps_native_branch_membership_and_cursor_reset_under_its_own_read() {
    let s = Scene::new().await;
    let thread = s.thread().await.base.id;
    let other = s
        .thread_by(&s.ada, "Foreign continuation owner")
        .await
        .base
        .id;
    let foreign = orch_db::queries::threads::thread(&mut *s.rig.world.conn().await, other)
        .await
        .unwrap()
        .unwrap()
        .active_continuation_id;
    let reader = key(&s, &s.ada, vec![rule("thread", thread)]).await;
    let query = ThreadOpeningGetQuery {
        continuation_id: Some(foreign),
        ..Default::default()
    };
    assert_eq!(
        open(&s, &reader.secret, thread, &query).await.status,
        StatusCode::NOT_FOUND
    );
    let query = ThreadOpeningGetQuery {
        projection_revision: Some(0),
        ..Default::default()
    };
    let reset: ThreadOpening =
        serde_json::from_value(ok(open(&s, &reader.secret, thread, &query).await)).unwrap();
    let native = s
        .rig
        .world
        .app
        .call(ThreadSyncGet, &[&thread])
        .token(&s.ada.token)
        .query(&ThreadSyncGetQuery {
            projection_revision: Some(0),
            ..Default::default()
        })
        .send()
        .await
        .ok();
    assert!(!reset.sync.complete && !native.complete);
    assert!(
        reset.sync.items.is_empty()
            && reset.sync.turns.is_empty()
            && reset.sync.inputs.is_empty()
            && reset.sync.segments.is_empty()
    );
    assert_eq!(reset.sync.projection, native.projection);
    let current = reset.sync.projection.unwrap();
    let reloaded: ThreadOpening = serde_json::from_value(ok(open(
        &s,
        &reader.secret,
        thread,
        &ThreadOpeningGetQuery {
            continuation_id: Some(current.viewed_continuation_id),
            projection_revision: Some(current.projection_revision),
            ..Default::default()
        },
    )
    .await))
    .unwrap();
    assert!(
        reloaded.sync.complete,
        "the native returned selector opens a current window"
    );
    let query = ThreadOpeningGetQuery {
        limit: Some(0),
        ..Default::default()
    };
    assert_eq!(
        open(&s, &reader.secret, thread, &query)
            .await
            .problem()
            .code,
        orch_api_contract::common::ErrorCode::RequestInvalid
    );
    assert_eq!(
        open(&s, &s.ada.token, thread, &query).await.problem().code,
        orch_api_contract::common::ErrorCode::RequestInvalid
    );
}

#[tokio::test]
async fn an_opening_carries_the_threads_row_of_its_provider_and_not_the_providers_own_page() {
    let s = Scene::new().await;
    let thread = s.thread().await.base.id;
    let opened = ok(open(&s, &s.ada.token, thread, &ThreadOpeningGetQuery::default()).await);
    let provider = &opened["parameters"]["provider"];
    assert_eq!(provider["id"], json!(s.on.provider));
    assert!(provider["name"].is_string() && provider["access"].is_object());
    assert!(
        provider["models_count"].is_number(),
        "it says how many models the provider lists"
    );
    assert!(provider["facts"].is_object() && provider["facts_state"].is_object());
    for member in [
        "models",
        "sources",
        "upstreams",
        "harnesses",
        "runtime",
        "service_catalogue",
        "model_group_options",
        "arrangements",
        "config",
    ] {
        assert!(
            provider.get(member).is_none(),
            "{member} is the provider's own page's, read from GET /providers/id"
        );
    }
    assert!(
        provider["facts"].get("models").is_none(),
        "nor is the list its upstream gave"
    );
    let ordinary = ok(open(&s, &s.ada.token, thread, &ThreadOpeningGetQuery::default()).await);
    assert_eq!(
        provider, &ordinary["parameters"]["provider"],
        "the same row whoever asks"
    );
}

#[tokio::test]
async fn a_cold_composer_keeps_native_mode_values_and_defaults_without_loading_the_settings_panel()
{
    let s = Scene::new().await;
    let thread = s.thread().await.base.id;
    let settings = s
        .rig
        .world
        .app
        .call(orch_api_contract::settings::NodeSettingList, &[&thread])
        .token(&s.ada.token)
        .send()
        .await
        .ok();
    let approval = settings
        .iter()
        .find(|row| row.key == "approval.mode")
        .unwrap();
    let sandbox = settings
        .iter()
        .find(|row| row.key == "sandbox.mode")
        .unwrap();
    let opened = ok(open(&s, &s.ada.token, thread, &ThreadOpeningGetQuery::default()).await);
    let composer = &opened["parameters"]["composer"];
    assert_eq!(
        composer["approval_default"],
        approval.source.scope != orch_api_contract::settings::SettingScope::Thread
    );
    assert_eq!(
        composer["sandbox_mode"],
        serde_json::to_value(&sandbox.value).unwrap()
    );
    assert_eq!(
        composer["sandbox_default"],
        sandbox.source.scope != orch_api_contract::settings::SettingScope::Thread
    );
    for (name, value) in [("approval.mode", "ask"), ("sandbox.mode", "read_only")] {
        s.rig
            .world
            .app
            .call(NodeSettingSet, &[&thread, &name])
            .token(&s.ada.token)
            .body(&NodeSettingSetBody {
                model_choice: None,
                value: json!(value),
                locked: None,
                expected_revision: None,
            })
            .send()
            .await
            .ok();
    }
    let own = ok(open(&s, &s.ada.token, thread, &ThreadOpeningGetQuery::default()).await);
    assert_eq!(own["parameters"]["composer"]["approval_default"], false);
    assert_eq!(own["parameters"]["composer"]["sandbox_default"], false);
    assert_eq!(own["parameters"]["composer"]["sandbox_mode"], "read_only");
}

#[tokio::test]
async fn the_first_screen_does_not_plan_unopened_approval_or_runtime_choices_for_every_model() {
    use support::Statements;

    Statements::now();
    let s = Scene::new().await;
    let thread = s.thread().await.base.id;
    sqlx::query("UPDATE agents SET descriptor=jsonb_set(descriptor,'{approval_modes}',$2::jsonb) WHERE id=$1")
        .bind(s.on.agent).bind(json!(["ask","on_request","bypass","auto"]))
        .execute(s.rig.db.pool()).await.unwrap();
    let mut added = 0;
    let mut budgets = Vec::new();
    let mut traces = Vec::new();
    // Ten then forty models include the fixture's original selected model.
    for offered in [10, 40] {
        for n in added..offered - 1 {
            sqlx::query("INSERT INTO provider_models (id,provider_id,model_name,display_name,parameters,enabled,source,created_by) VALUES ($1,$2,$3,$3,'{}'::jsonb,true,'manual',$4)")
                .bind(new_id()).bind(s.on.provider).bind(format!("review-choice-{n}"))
                .bind(s.ada.id()).execute(s.rig.db.pool()).await.unwrap();
        }
        added = offered - 1;
        // Warm request-local setup identically at both sizes before comparing the work.
        ok(open(&s, &s.ada.token, thread, &ThreadOpeningGetQuery::default()).await);
        let began = std::time::Instant::now();
        let (reply, statements, trace) = profiled(open(
            &s,
            &s.ada.token,
            thread,
            &ThreadOpeningGetQuery::default(),
        ))
        .await;
        traces.push(trace);
        let opened = ok(reply);
        let parameters = &opened["parameters"];
        assert!(parameters.is_object());
        for field in [
            "approval_modes",
            "approval_reviewer",
            "subagent_limits",
            "port_tools",
        ] {
            assert!(
                parameters[field].is_null(),
                "{field} belongs to its opened native control"
            );
        }
        assert_eq!(parameters["model"]["options"].as_array().unwrap().len(), 1);
        assert!(statements > 0);
        eprintln!(
            "Opening model budget offered={offered} statements={statements} elapsed_ms={}",
            began.elapsed().as_millis()
        );
        budgets.push(statements);
    }
    assert_eq!(
        budgets[0], budgets[1],
        "unopened controls must not authorize every provider model"
    );
    for trace in &mut traces {
        trace.finish();
    }
    let full = s
        .rig
        .world
        .app
        .call(orch_api_contract::settings::ThreadParameterGet, &[&thread])
        .token(&s.ada.token)
        .send()
        .await
        .ok();
    assert!(full.approval_modes.is_some());
    assert!(full.subagent_limits.is_some());
    assert!(full.port_tools.is_some());
    assert!(
        !full.approval_mode.is_empty(),
        "the native current value remains available"
    );
}

#[tokio::test]
async fn the_same_first_screen_uses_the_same_statement_budget_when_its_history_grows_fourfold() {
    use orch_engine::ingest::{ItemSpec, add_item};
    use orch_engine::unit::Unit;
    use support::Statements;

    Statements::now();
    let s = Scene::new().await;
    let thread = s.thread().await.base.id;
    s.say(
        &s.ada,
        thread,
        "Inspect the workspace",
        Delivery::Queue,
        "read-budget",
    )
    .await
    .ok();
    let start = s.rig.turn_start(thread, 0).await;
    s.rig.say(thread, rig::turn_began(start.turn_id)).await;
    // Publish the native prompt and terminal facts before adding either length of saved tool history.
    s.rig
        .say(
            thread,
            rig::turn_ended(
                start.turn_id,
                orch_link_contract::events::TurnOutcome::Completed,
            ),
        )
        .await;
    s.rig
        .wait_for_terminal_facts(start.turn_id, "completed")
        .await;
    let segment: Id = sqlx::query_scalar("SELECT current_segment_id FROM threads WHERE node_id=$1")
        .bind(thread)
        .fetch_one(s.rig.db.pool())
        .await
        .unwrap();
    let output = json!({"inline":"ok","total_len":2,"truncated":false,"blob":null});
    let payload = json!({"title":"Inspect a module","started_at":s.rig.world.now(),"duration_ms":1,
        "tool":{"kind":"command","command":"inspect module","cwd":"/workspace","exit_code":0,"background":false,"process_id":null,"actions":[],"output":output}});
    let mut added = 0;
    let mut budgets = Vec::new();
    let mut traces = Vec::new();
    // Both fixtures exceed the same forty-item first screen; setup is outside the measured request.
    for history in [200, 800] {
        let mut tx = s.rig.db.begin().await.unwrap();
        {
            let mut unit = Unit::new(&mut tx, s.rig.world.now());
            for n in added..history {
                let reference = format!("budget-step-{n}");
                add_item(
                    &mut unit,
                    &ItemSpec {
                        thread,
                        segment,
                        turn: Some(start.turn_id),
                        stream: "main",
                        parent: None,
                        kind: "tool_call",
                        status: "completed",
                        author: None,
                        payload: &payload,
                        native_ref: Some(&reference),
                    },
                )
                .await
                .unwrap();
            }
        }
        tx.commit().await.unwrap();
        added = history;
        let query = ThreadOpeningGetQuery::default();
        for pass in ["cold", "warm"] {
            let began = std::time::Instant::now();
            let (reply, statements, trace) = profiled(open(&s, &s.ada.token, thread, &query)).await;
            traces.push(trace);
            let opened = ok(reply);
            let items = opened["sync"]["items"].as_array().unwrap();
            assert_eq!(items.len(), 40);
            assert!(
                items.iter().all(|item| item["kind"] == "tool_call"),
                "both openings must display the same forty tool results"
            );
            assert!(
                opened["sync"]["turns"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|turn| turn["id"] == json!(start.turn_id) && turn["state"] == "completed"),
                "both history sizes open the same completed turn"
            );
            assert_eq!(opened["sync"]["has_older"], true);
            assert!(
                statements > 0,
                "the real native HTTP request must be observed"
            );
            eprintln!(
                "Opening budget history={history} pass={pass} statements={statements} elapsed_ms={}",
                began.elapsed().as_millis()
            );
            if pass == "warm" {
                budgets.push(statements);
            }
        }
    }
    assert_eq!(
        budgets[0], budgets[1],
        "the native first-screen statement count must not grow with undisplayed history"
    );
    for trace in &mut traces {
        trace.finish();
    }
    let (reply, sync) = Statements::measure(
        s.rig
            .world
            .app
            .call(ThreadSyncGet, &[&thread])
            .token(&s.ada.token)
            .query(&ThreadSyncGetQuery {
                limit: Some(40),
                ..Default::default()
            })
            .send_bytes(),
    )
    .await;
    ok(reply);
    let (reply, parameters) = Statements::measure(
        s.rig
            .world
            .app
            .call(orch_api_contract::settings::ThreadParameterGet, &[&thread])
            .token(&s.ada.token)
            .send_bytes(),
    )
    .await;
    ok(reply);
    let (reply, limits) = Statements::measure(
        s.rig
            .world
            .app
            .call(orch_api_contract::threads::ThreadLimitsGet, &[&thread])
            .token(&s.ada.token)
            .send_bytes(),
    )
    .await;
    ok(reply);
    eprintln!("Opening component statements sync={sync} parameters={parameters} limits={limits}");
}

#[tokio::test]
async fn a_two_hundred_item_thread_opens_with_one_screen_under_one_hundred_twenty_kilobytes() {
    use orch_engine::ingest::{ItemSpec, add_item};
    use orch_engine::unit::Unit;
    let s = Scene::new().await;
    let thread = s.thread().await.base.id;
    s.say(
        &s.ada,
        thread,
        "Inspect the workspace",
        Delivery::Queue,
        "screen-size",
    )
    .await
    .ok();
    let start = s.rig.turn_start(thread, 0).await;
    s.rig.say(thread, rig::turn_began(start.turn_id)).await;
    let segment: Id = sqlx::query_scalar("SELECT current_segment_id FROM threads WHERE node_id=$1")
        .bind(thread)
        .fetch_one(s.rig.db.pool())
        .await
        .unwrap();
    let listing: Vec<_> = (0..96).map(|n| json!({
        "model_name":format!("listed-{n}"), "display_name":format!("Listed {n}"), "listed":true,
        "parameters":{"request_options":{"openai-responses":{"type":"object","description":"x".repeat(4096)}}}
    })).collect();
    sqlx::query(
        "INSERT INTO provider_model_lists (provider_id, models) VALUES ($1, $2) ON CONFLICT (provider_id) DO UPDATE SET models = EXCLUDED.models",
    )
    .bind(s.on.provider)
    .bind(json!(listing))
    .execute(s.rig.db.pool())
    .await
    .unwrap();
    for n in 0..95 {
        sqlx::query("INSERT INTO provider_models (id,provider_id,model_name,display_name,parameters,enabled,source,created_by) VALUES ($1,$2,$3,$3,$4,true,'manual',$5)")
            .bind(new_id()).bind(s.on.provider).bind(format!("choice-{n}"))
            .bind(json!({"context_window":200_000,"request_options":{"openai-responses":{"type":"object","description":"x".repeat(1024)}}}))
            .bind(s.ada.id()).execute(s.rig.db.pool()).await.unwrap();
    }
    // A footer needs the meaning of recorded options even when the current model no longer
    // offers them. Profile help and unrelated declarations belong to their own editor.
    sqlx::query(
        "UPDATE provider_models SET parameters=parameters || jsonb_build_object('context_max',1000000,'default_context',200000) WHERE provider_id=$1",
    )
    .bind(s.on.provider)
    .execute(s.rig.db.pool())
    .await
    .unwrap();
    let declared = json!([
        {"key":"old_context","title":"Context","description":"profile help ".repeat(20_000),
         "group":"model","type":"integer","range":{"min":1000,"max":{"from_model":"context_max"}},
         "default":{"from_model":"default_context"},"scopes":["thread"],"apply":"new_session",
         "eligible_when":{"model_has":"context_max"}},
        {"key":"verbosity","title":"Verbosity","description":"profile help ".repeat(20_000),
         "group":"behaviour","type":"enum","options":[{"value":"terse","label":"Terse"}],
         "default":"terse","scopes":["thread"],"apply":"next_turn",
         "eligible_when":{"model_has":"context_max"}}
    ]);
    sqlx::query("UPDATE agents SET descriptor=jsonb_set(descriptor,'{parameters}',$2::jsonb),descriptor_overrides='{}' WHERE id=$1")
        .bind(s.on.agent).bind(declared).execute(s.rig.db.pool()).await.unwrap();
    let runtime: Json = sqlx::query_scalar(
        "SELECT descriptor FROM harnesses WHERE agent_id=$1 AND provider_id=$2 AND machine_id=$3",
    )
    .bind(s.on.agent)
    .bind(s.on.provider)
    .bind(s.rig.machine_id)
    .fetch_one(s.rig.db.pool())
    .await
    .unwrap();
    assert_eq!(
        runtime["parameters"],
        json!([]),
        "the running process still has its earlier declaration"
    );
    // A forwarded form can be large even for the selected model; it belongs to the opened control.
    sqlx::query("UPDATE segments SET credential_path='forwarded' WHERE id=$1")
        .bind(segment)
        .execute(s.rig.db.pool())
        .await
        .unwrap();
    sqlx::query("UPDATE provider_models SET parameters=parameters || jsonb_build_object('request_options',$2::jsonb) WHERE provider_id=$1")
        .bind(s.on.provider).bind(json!({"openai-responses":{"type":"object","properties":{
            "temperature":{"type":"number","description":"forwarded form help ".repeat(20_000)}
        }}})).execute(s.rig.db.pool()).await.unwrap();
    // A representative screen holds command excerpts as well as short message rows; the
    // repeated raw form must not multiply either the history size or the upstream catalogue.
    let output = json!({"inline":"fixture output ".repeat(70),"total_len":1050,"truncated":false,"blob":null});
    let payload = json!({"title":"Inspect a module","started_at":s.rig.world.now(),"duration_ms":1,
        "tool":{"kind":"command","command":"inspect module","cwd":"/workspace","exit_code":0,"background":false,"process_id":null,"actions":[],"output":output},
        "raw":{"name":"Bash","input":{"inline":"inspect module","total_len":14,"truncated":false,"blob":null},"output":output,"is_error":false}});
    let mut tx = s.rig.db.begin().await.unwrap();
    {
        let mut unit = Unit::new(&mut tx, s.rig.world.now());
        for n in 0..200 {
            let reference = format!("screen-step-{n}");
            add_item(
                &mut unit,
                &ItemSpec {
                    thread,
                    segment,
                    turn: Some(start.turn_id),
                    stream: "main",
                    parent: None,
                    kind: "tool_call",
                    status: "completed",
                    author: None,
                    payload: &payload,
                    native_ref: Some(&reference),
                },
            )
            .await
            .unwrap();
        }
    }
    tx.commit().await.unwrap();
    let stored: Vec<Id> = sqlx::query_scalar(
        "SELECT id FROM items WHERE thread_id=$1 AND native_ref LIKE 'screen-step-%'",
    )
    .bind(thread)
    .fetch_all(s.rig.db.pool())
    .await
    .unwrap();
    assert_eq!(
        stored.len(),
        200,
        "the source history really contains all two hundred command items"
    );
    let accepted: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM provider_models WHERE provider_id=$1")
            .bind(s.on.provider)
            .fetch_one(s.rig.db.pool())
            .await
            .unwrap();
    let upstream: i32 =
        sqlx::query_scalar("SELECT listed FROM provider_model_lists WHERE provider_id=$1")
            .bind(s.on.provider)
            .fetch_one(s.rig.db.pool())
            .await
            .unwrap();
    assert_eq!(accepted, 96);
    assert_eq!(upstream, 96);
    let reply = open(&s, &s.ada.token, thread, &ThreadOpeningGetQuery::default()).await;
    assert_eq!(
        reply.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&reply.raw)
    );
    assert!(
        reply.raw.len() < 120_000,
        "the first screen was {} bytes",
        reply.raw.len()
    );
    let opening = body(&reply);
    assert!(opening.get("outline").is_none() && opening.get("settings").is_none());
    let items = opening["sync"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 40);
    assert_eq!(opening["sync"]["has_older"], true);
    assert_eq!(
        opening["parameters"]["model"]["options"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(opening["parameters"]["model"]["options_partial"], true);
    let declarations = opening["parameters"]["agent"]["parameters"]
        .as_array()
        .unwrap();
    assert_eq!(
        declarations.len(),
        1,
        "only recorded footer traits travel with the first screen"
    );
    assert_eq!(declarations[0]["key"], "old_context");
    assert!(declarations[0].get("description").is_none() && declarations[0].get("title").is_none());
    let controls = opening["parameters"]["parameters"].as_array().unwrap();
    assert!(
        controls
            .iter()
            .any(|parameter| parameter["key"] == "old_context")
    );
    assert!(
        controls
            .iter()
            .all(|parameter| parameter["key"] != "verbosity")
    );
    assert!(
        controls
            .iter()
            .all(|parameter| parameter["def"].get("description").is_none())
    );
    assert!(
        controls
            .iter()
            .all(|parameter| parameter["def"].get("provider_interface").is_none())
    );
    let full_controls = s
        .rig
        .world
        .app
        .call(orch_api_contract::settings::ThreadParameterGet, &[&thread])
        .token(&s.ada.token)
        .send()
        .await
        .ok();
    let full_context = full_controls
        .parameters
        .iter()
        .find(|parameter| parameter.key == "old_context")
        .unwrap();
    assert!(
        full_context.def["description"].as_str().unwrap().len() > 200_000,
        "eligible help remains available in the control's own full read"
    );
    let form = full_controls
        .parameters
        .iter()
        .find(|parameter| parameter.key == "provider_options:openai-responses")
        .expect("the forwarded generation form remains in the opened control");
    assert!(
        form.def["provider_constraint"]["properties"]["temperature"]["description"]
            .as_str()
            .unwrap()
            .len()
            > 200_000
    );
    assert!(opening["parameters"]["environment"]["workspace_root"].is_string());
    let before = serde_json::from_value(items[0]["seq_created"].clone()).unwrap();
    let older = s
        .rig
        .world
        .app
        .call(orch_api_contract::threads::ThreadItemList, &[&thread])
        .token(&s.ada.token)
        .query(&orch_api_contract::threads::ThreadItemListQuery {
            before: Some(before),
            limit: Some(200),
            ..Default::default()
        })
        .send()
        .await
        .ok();
    assert!(
        older.items.len() >= 160,
        "the rest remains available by cursor"
    );
    let mut reached: std::collections::BTreeSet<Id> = items
        .iter()
        .map(|item| serde_json::from_value(item["id"].clone()).unwrap())
        .collect();
    reached.extend(older.items.iter().map(|item| item.id));
    assert!(
        stored.iter().all(|id| reached.contains(id)),
        "the bounded first screen and its cursor retain every stored command item"
    );
    s.rig
        .world
        .set_at(Target::Node(thread), "threads.opening_items", json!(60))
        .await;
    let larger = ok(open(&s, &s.ada.token, thread, &ThreadOpeningGetQuery::default()).await);
    assert_eq!(
        larger["sync"]["items"].as_array().unwrap().len(),
        60,
        "the first window is a default, not a cap"
    );
}

#[tokio::test]
async fn an_opening_keeps_the_visible_older_models_speed_label_before_choices_are_opened() {
    let s = Scene::new().await;
    let thread = s.thread().await.base.id;
    s.say(
        &s.ada,
        thread,
        "Keep this turn visible",
        Delivery::Queue,
        "older-model-label",
    )
    .await
    .ok();
    let started = s.rig.turn_start(thread, 0).await;
    s.rig.say(thread, rig::turn_began(started.turn_id)).await;
    let previous: String = sqlx::query_scalar("SELECT model FROM turns WHERE id=$1")
        .bind(started.turn_id)
        .fetch_one(s.rig.db.pool())
        .await
        .unwrap();
    sqlx::query(
        "UPDATE turns SET params=jsonb_build_object('service_tier','priority') WHERE id=$1",
    )
    .bind(started.turn_id)
    .execute(s.rig.db.pool())
    .await
    .unwrap();
    sqlx::query("UPDATE provider_models SET parameters=parameters || $3 WHERE provider_id=$1 AND model_name=$2")
        .bind(s.on.provider).bind(&previous)
        .bind(json!({"service_tiers":[{"id":"priority","label":"Fast lane"}]}))
        .execute(s.rig.db.pool()).await.unwrap();
    sqlx::query("UPDATE agents SET descriptor=jsonb_set(descriptor,'{parameters}',$2::jsonb),descriptor_overrides='{}' WHERE id=$1")
        .bind(s.on.agent).bind(json!([{"key":"service_tier","title":"Speed","description":"Unopened help",
            "group":"model","type":"enum","options":{"from_model":"service_tiers"},"default":null,
            "scopes":["thread"],"apply":"next_turn","eligible_when":{"model_has":"service_tiers"}}]))
        .execute(s.rig.db.pool()).await.unwrap();
    sqlx::query("INSERT INTO provider_models(id,provider_id,model_name,display_name,parameters,enabled,source,created_by) VALUES($1,$2,'current-model','Current model',$3,true,'manual',$4)")
        .bind(new_id()).bind(s.on.provider).bind(json!({"context_window":200_000})).bind(s.ada.id())
        .execute(s.rig.db.pool()).await.unwrap();
    s.rig
        .world
        .set_at(Target::Node(thread), "agent.model", json!("current-model"))
        .await;
    let opening = ok(open(&s, &s.ada.token, thread, &ThreadOpeningGetQuery::default()).await);
    assert_eq!(opening["parameters"]["model"]["value"], "current-model");
    assert!(
        opening["sync"]["turns"]
            .as_array()
            .unwrap()
            .iter()
            .any(|turn| turn["model"] == previous && turn["params"]["service_tier"] == "priority")
    );
    let shown = opening["parameters"]["model"]["options"]
        .as_array()
        .unwrap();
    let historical = shown
        .iter()
        .find(|model| model["model_name"] == previous)
        .expect("a visible turn needs its model's short speed labels, not its routing value");
    assert_eq!(
        historical["parameters"]["service_tiers"][0]["label"],
        "Fast lane"
    );
    assert!(historical["parameters"].get("request_options").is_none());
    let full = s
        .rig
        .world
        .app
        .call(orch_api_contract::settings::ThreadParameterGet, &[&thread])
        .token(&s.ada.token)
        .send()
        .await
        .ok();
    let current = full
        .model
        .options
        .iter()
        .find(|model| model.model_name == previous)
        .unwrap();
    assert_eq!(
        serde_json::to_value(&current.parameters.service_tiers).unwrap(),
        historical["parameters"]["service_tiers"]
    );
}

#[tokio::test]
async fn activity_and_plan_policy_are_small_same_thread_facts_with_their_own_read_authority() {
    use orch_api_contract::threads::ThreadScreenFactsGet;
    let s = Scene::new().await;
    let thread = s.thread().await.base.id;
    s.rig
        .world
        .set_at(
            Target::Node(s.tree.topic.base.id),
            "thread.silent_after_secs",
            json!(600),
        )
        .await;
    s.rig
        .world
        .set_at(
            Target::Node(s.tree.topic.base.id),
            "thread.plan_answered_by",
            json!("managers"),
        )
        .await;
    let opening = ok(open(&s, &s.ada.token, thread, &ThreadOpeningGetQuery::default()).await);
    assert_eq!(opening["screen"]["status"], "ready");
    assert_eq!(
        opening["screen"]["data"],
        json!({"silent_after_secs":600,"plan_answered_by":"managers"})
    );
    let owned = key(
        &s,
        &s.ada,
        vec![rule_for("ThreadScreenFactsGet", "thread", thread, "read")],
    )
    .await;
    let reply = s
        .rig
        .world
        .app
        .call(ThreadScreenFactsGet, &[&thread])
        .token(&owned.secret)
        .send_bytes()
        .await;
    let facts = ok(reply);
    assert_eq!(facts, opening["screen"]["data"]);
    assert_eq!(
        facts.as_object().unwrap().len(),
        2,
        "neither model metadata nor a settings list travels here"
    );
    let other = key(
        &s,
        &s.ada,
        vec![rule_for("ThreadParameterGet", "thread", thread, "read")],
    )
    .await;
    let refused = s
        .rig
        .world
        .app
        .call(ThreadScreenFactsGet, &[&thread])
        .token(&other.secret)
        .send_bytes()
        .await;
    assert_eq!(
        refused.status,
        StatusCode::FORBIDDEN,
        "another read's scope cannot admit these facts"
    );
}

#[tokio::test]
async fn file_links_use_a_current_absolute_workspace_report_and_keep_the_registered_fallback() {
    let s = Scene::new().await;
    let thread = s.thread().await.base.id;
    let generation: i32 = sqlx::query_scalar(
        "UPDATE environments SET workspace_root='/registered' WHERE id=$1 RETURNING generation",
    )
    .bind(s.on.environment)
    .fetch_one(s.rig.db.pool())
    .await
    .unwrap();
    for (reported_generation, reported_root, expected) in [
        (generation, "/native", "/native"),
        (generation - 1, "/old", "/registered"),
        (generation, "relative/root", "/registered"),
        (generation, "9:/invalid", "/registered"),
        (generation, "C:\\native", "C:/native"),
    ] {
        sqlx::query("UPDATE environments SET facts=facts || $2::jsonb WHERE id=$1")
            .bind(s.on.environment)
            .bind(json!({"generation":reported_generation,"workspace_root":reported_root}))
            .execute(s.rig.db.pool())
            .await
            .unwrap();
        let opening = ok(open(&s, &s.ada.token, thread, &ThreadOpeningGetQuery::default()).await);
        let compact = &opening["parameters"]["environment"];
        assert_eq!(compact["id"], s.on.environment.to_string());
        assert_eq!(compact["registered_root"], "/registered");
        assert_eq!(compact["workspace_root"], expected);
        assert_eq!(compact["generation"], generation);
        assert!(compact.get("facts").is_none() && compact.get("config").is_none());
        let parameters = s
            .rig
            .world
            .app
            .call(orch_api_contract::settings::ThreadParameterGet, &[&thread])
            .token(&s.ada.token)
            .send()
            .await
            .ok();
        assert_eq!(parameters.environment.unwrap().workspace_root, expected);
    }
}

#[tokio::test]
async fn a_later_request_sees_a_new_private_draft_while_the_old_opening_is_still_in_flight() {
    use orch_api_core::testing::{Boundaries, follow};
    use std::sync::Arc;
    use tokio::sync::Notify;
    let scene = Scene::for_requests_without_supervisor().await;
    let thread = scene.thread().await.base.id;
    let arrived = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let log = Boundaries::new();
    let entered = Arc::clone(&arrived);
    let released = Arc::clone(&release);
    log.hold(move |op, phase| {
        let entered = entered.clone();
        let released = released.clone();
        Box::pin(async move {
            if op == OP && phase == "selected.settle" {
                entered.notify_one();
                released.notified().await;
            }
        })
    });
    let query = ThreadOpeningGetQuery::default();
    let first = follow(log, open(&scene, &scene.ada.token, thread, &query));
    let change = async {
        arrived.notified().await;
        draft(&scene, thread).await;
        let latest = ok(open(&scene, &scene.ada.token, thread, &query).await);
        release.notify_one();
        latest
    };
    let (first, latest) = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        tokio::join!(first, change)
    })
    .await
    .expect("a later request must not wait for an earlier projection");
    assert!(ok(first)["draft"].is_null());
    assert!(latest["draft"].to_string().contains(PRIVATE_DRAFT));
}

#[tokio::test]
async fn revoking_the_browser_session_after_render_lets_that_opening_finish_and_refuses_the_next() {
    use orch_api_core::testing::{Boundaries, follow};
    let scene = Scene::for_requests_without_supervisor().await;
    let thread = scene.thread().await.base.id;
    let pool = scene.rig.world.db.pool.clone();
    let now = scene.rig.world.now();
    let user = scene.ada.id();
    let session = identity::session_by_access_token(
        &mut *scene.rig.world.conn().await,
        &token_hash(&scene.ada.token),
        now,
    )
    .await
    .unwrap()
    .unwrap()
    .session_id;
    let log = Boundaries::new();
    log.hold(move |op, phase| {
        let pool = pool.clone();
        Box::pin(async move {
            if op == OP && phase == "selected.settle" {
                assert!(
                    identity::revoke_session(
                        &mut pool.acquire().await.unwrap(),
                        session,
                        user,
                        now
                    )
                    .await
                    .unwrap()
                );
            }
        })
    });
    let reply = follow(
        log,
        open(
            &scene,
            &scene.ada.token,
            thread,
            &ThreadOpeningGetQuery::default(),
        ),
    )
    .await;
    // The opening was authenticated before the session ended: it finishes and delivers what it read.
    assert_eq!(reply.status, StatusCode::OK);
    // The next request begins after the revocation committed and is refused.
    let next = open(
        &scene,
        &scene.ada.token,
        thread,
        &ThreadOpeningGetQuery::default(),
    )
    .await;
    assert_eq!(next.status, StatusCode::UNAUTHORIZED);
    assert_eq!(next.problem().code, ErrorCode::AuthInvalidToken);
}

#[tokio::test]
async fn losing_view_after_the_shared_render_withholds_the_opening_from_every_waiter() {
    use orch_api_core::testing::{Boundaries, follow};
    use std::sync::Arc;
    use tokio::sync::Notify;
    let scene = Scene::for_requests_without_supervisor().await;
    let thread = scene.thread().await.base.id;
    let query = ThreadOpeningGetQuery::default();
    let pool = scene.rig.world.db.pool.clone();
    let org = scene.tree.org.base.id;
    let reader = scene.cai.id();
    let by = scene.ada.id();
    let log = Boundaries::new();
    let joined = Arc::new(Notify::new());
    log.hold(move |op, phase| {
        let joined = joined.clone();
        let pool = pool.clone();
        Box::pin(async move {
            if op == OP {
                match phase {
                    "opening.joined" => joined.notify_one(),
                    "selected.settle" => {
                        joined.notified().await;
                        orch_db::queries::access::testing::suspend_in(
                            &mut pool.acquire().await.unwrap(),
                            org,
                            reader,
                            by,
                        )
                        .await
                        .unwrap();
                    }
                    _ => {}
                }
            }
        })
    });
    let calls = (0..2).map(|_| follow(log.clone(), open(&scene, &scene.cai.token, thread, &query)));
    let replies = tokio::time::timeout(WAIT, futures::future::join_all(calls))
        .await
        .expect("both ordinary openings must reach the shared read");
    for reply in replies {
        assert_eq!(reply.status, StatusCode::FORBIDDEN);
        assert!(!String::from_utf8_lossy(&reply.raw).contains("Fix login"));
    }
}

#[tokio::test]
async fn an_opening_arriving_after_session_revocation_cannot_join_an_earlier_identity_read() {
    use orch_api_core::testing::{Boundaries, follow};
    use std::sync::Arc;
    use tokio::sync::Notify;
    let scene = Scene::for_requests_without_supervisor().await;
    let thread = scene.thread().await.base.id;
    let query = ThreadOpeningGetQuery::default();
    let now = scene.rig.world.now();
    let session = {
        let mut conn = scene.rig.world.conn().await;
        identity::session_by_access_token(&mut conn, &token_hash(&scene.ada.token), now)
            .await
            .unwrap()
            .unwrap()
            .session_id
    };
    let first_sample = Arc::new(Notify::new());
    let resume = Arc::new(Notify::new());
    let first_trace = Boundaries::new();
    let held = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let sampled = first_sample.clone();
    let release = resume.clone();
    first_trace.hold(move |op, phase| {
        let held = held.clone();
        let sampled = sampled.clone();
        let release = release.clone();
        Box::pin(async move {
            if op == OP
                && phase == "opening.identity_sampled"
                && !held.swap(true, std::sync::atomic::Ordering::Relaxed)
            {
                sampled.notify_one();
                release.notified().await;
            }
        })
    });
    let late_trace = Boundaries::new();
    late_trace.hold(move |op, phase| {
        let release = resume.clone();
        Box::pin(async move {
            if op == OP && phase == "opening.identity_enrolled" {
                release.notify_one();
            }
        })
    });
    let first = follow(first_trace, open(&scene, &scene.ada.token, thread, &query));
    let late = async {
        first_sample.notified().await;
        {
            let mut conn = scene.rig.world.conn().await;
            assert!(
                identity::revoke_session(&mut conn, session, scene.ada.id(), now)
                    .await
                    .unwrap()
            );
        }
        follow(
            late_trace.clone(),
            open(&scene, &scene.ada.token, thread, &query),
        )
        .await
    };
    let (first, late) = tokio::time::timeout(WAIT, async { tokio::join!(first, late) })
        .await
        .unwrap();
    // Each read checks its credential in its own snapshot. The first opening's entry sample came before the revocation,
    // but its snapshot's check comes after it: it is refused as every read checked after a revocation is (a read
    // already past that check finishes: revoking_the_browser_session_after_render_lets_that_opening_finish...). The
    // late one cannot reuse the earlier sample either.
    assert_eq!(first.status, StatusCode::UNAUTHORIZED);
    assert_eq!(late.status, StatusCode::UNAUTHORIZED);
    assert!(
        !late_trace.entered(OP, "opening.handler"),
        "the new request must fail its entry authentication"
    );
}
