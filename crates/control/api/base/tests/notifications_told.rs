//! A request tells its eligible human starter while other eligible people may still decide it. Failures reach subscribers and destinations, and opening a thread reads what it told.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]

mod outside;
mod places;
mod rig;
mod support;
use support::FullApprovalReply;

use orch_api_contract::approvals::{
    ApprovalDecide, ApprovalDecision, ApprovalGet, HarnessOptionDecision,
};
use orch_api_contract::common::ErrorCode;
use orch_api_contract::nodes::{CreateThread, ThreadCreate};
use orch_api_contract::notifications::{
    NodeDestinationCreate, NodeDestinationCreateBody, Notification, NotificationGrouping,
    NotificationKind, NotificationList, NotificationListQuery, NotificationRead,
    NotificationReadBody, NotificationSummaryGet,
};
use orch_api_contract::threads::Delivery;
use orch_db::queries::hierarchy;
use orch_link_contract::commands::TurnStart;
use orch_link_contract::events::TurnOutcome;
use orch_types::Id;
use places::Who;
use rig::{Scene, command_asked, turn_began, turn_ended};
use serde_json::json;
use std::collections::BTreeMap;

async fn terminal_followup(s: &Scene, turn: Id) {
    rig::eventually("the terminal notification transaction", || async {
        sqlx::query_scalar::<_, bool>("SELECT end_work IS NULL FROM turns WHERE id=$1")
            .bind(turn)
            .fetch_one(&s.rig.world.db.pool)
            .await
            .unwrap()
    })
    .await;
}

async fn failed_and_waiting_for_a_person(s: &Scene, thread: Id, turn: Id) {
    s.rig.wait_turn(turn, "failed").await;
    s.rig.wait_state(thread, "blocked").await;
    assert_eq!(s.rig.state(thread).await.1.as_deref(), Some("error"));
    let (detail, current): (Option<String>, Option<Id>) =
        sqlx::query_as("SELECT blocked_detail,current_turn_id FROM threads WHERE node_id=$1")
            .bind(thread)
            .fetch_one(s.rig.db.pool())
            .await
            .unwrap();
    assert_eq!(detail.as_deref(), Some("call_recovery"));
    assert!(current.is_none(), "the failed turn is no longer running");
    terminal_followup(s, turn).await;
}

async fn summary(s: &Scene, who: &Who) -> (i64, i64) {
    let counted = s
        .rig
        .world
        .app
        .call(NotificationSummaryGet, &[])
        .token(&who.token)
        .send()
        .await
        .ok();
    (counted.unread, counted.approvals_pending)
}

async fn inbox(s: &Scene, who: &Who, kind: NotificationKind) -> Vec<Notification> {
    s.rig
        .world
        .app
        .call(NotificationList, &[])
        .token(&who.token)
        .query(&NotificationListQuery::default())
        .send()
        .await
        .ok()
        .items
        .into_iter()
        .filter(|each| each.kind == kind)
        .collect()
}

/// A turn that runs and has asked whether a command may run.
async fn asking(s: &Scene, thread: Id, request_ref: &str) -> TurnStart {
    let sent = s
        .say(&s.ada, thread, "Clean up", Delivery::Queue, "ask")
        .await;
    assert!(sent.status.is_success());
    let start = s.rig.turn_start(thread, 0).await;
    s.rig.say(thread, turn_began(start.turn_id)).await;
    s.rig
        .say(thread, command_asked(start.turn_id, request_ref))
        .await;
    s.rig.wait_state(thread, "waiting_approval").await;
    start
}

#[tokio::test]
async fn an_approval_tells_its_eligible_starter_while_other_deciders_have_no_inbox_wait() {
    let s = Scene::new().await;
    let thread = s.thread().await.base.id;
    // Cai may read the thread and follows it at all, and cannot decide what its agent asks.
    {
        let mut conn = s.rig.world.conn().await;
        hierarchy::put_subscription(
            &mut conn,
            s.cai.id(),
            thread,
            "all",
            "manual",
            s.rig.world.now(),
        )
        .await
        .unwrap();
    }
    asking(&s, thread, "r1").await;

    {
        let who = &s.ada;
        let told = inbox(&s, who, NotificationKind::ApprovalRequested).await;
        assert_eq!(told.len(), 1, "{}", who.person.username);
        assert_eq!(told[0].thread_id, Some(thread));
        // It opens the approval itself, where it is decided.
        let approval = told[0].approval_id.unwrap();
        assert_eq!(told[0].url, format!("/approvals?approval={approval}"));
        assert_eq!(told[0].title, "Fix login asks for approval");
        assert_eq!(summary(&s, who).await, (1, 1), "{}", who.person.username);
    }
    for who in [&s.cai, &s.bea] {
        assert!(
            inbox(&s, who, NotificationKind::ApprovalRequested)
                .await
                .is_empty(),
            "{}",
            who.person.username
        );
        assert_eq!(summary(&s, who).await.1, 0, "nothing for them to decide");
    }

    // Eve answers it; for everybody it is done and nothing waits.
    let approval = inbox(&s, &s.ada, NotificationKind::ApprovalRequested).await[0]
        .approval_id
        .unwrap();
    for who in [&s.eve, &s.dan] {
        assert!(
            inbox(&s, who, NotificationKind::ApprovalRequested)
                .await
                .is_empty(),
            "only the eligible human starter is told"
        );
        assert_eq!(summary(&s, who).await, (0, 0));
        let card = s
            .rig
            .world
            .app
            .call(ApprovalGet, &[&approval])
            .token(&who.token)
            .send()
            .await
            .ok();
        assert!(card.can_decide, "other eligible people can still decide");
    }
    {
        let mut conn = s.rig.world.conn().await;
        sqlx::query("UPDATE users SET display_name='Eve Reviewer' WHERE id=$1")
            .bind(s.eve.id())
            .execute(&mut *conn)
            .await
            .unwrap();
    }
    let decided = s
        .rig
        .world
        .app
        .call(ApprovalDecide, &[&approval])
        .token(&s.eve.token)
        .body(&ApprovalDecision::Option(HarnessOptionDecision {
            option_id: "allow_once".to_owned(),
            note: None,
        }))
        .send()
        .await
        .full_approval();
    assert!(decided.status.is_success(), "{:?}", decided.body);
    // The decision is durable before its independent thread and Inbox effects commit.
    rig::eventually("the approval settlement transaction", || async {
        let mut conn = s.rig.world.conn().await;
        orch_db::queries::approvals::decision_settlement(&mut conn, approval)
            .await
            .unwrap()
            .is_none()
    })
    .await;
    {
        let who = &s.ada;
        assert_eq!(summary(&s, who).await, (0, 0), "{}", who.person.username);
        let told = inbox(&s, who, NotificationKind::ApprovalRequested).await;
        assert!(told[0].read_at.is_some(), "the row stays, read");
        assert_eq!(
            told[0].actor.as_ref().map(|person| person.id),
            Some(s.eve.id()),
            "the row now names its actual decider"
        );
        assert_eq!(
            told[0]
                .actor
                .as_ref()
                .map(|person| person.display_name.as_str()),
            Some("Eve Reviewer"),
            "current display name rather than the username or an old stored name"
        );
        assert_eq!(told[0].data["approval_state"], "approved");
        let details = told[0]
            .details
            .as_ref()
            .expect("the same notice carries current action facts");
        assert_eq!(details.parameters["approval_state"], "approved");
        assert_eq!(details.parameters["decided_by"], json!(s.eve.id()));
        assert!(
            !told[0].waiting_for_me,
            "a decided row no longer asks for a decision"
        );
    }
    for who in [&s.eve, &s.dan] {
        assert_eq!(summary(&s, who).await, (0, 0));
        assert!(
            inbox(&s, who, NotificationKind::ApprovalRequested)
                .await
                .is_empty(),
            "settling a request does not create another notice"
        );
    }
    let grouped = s
        .rig
        .world
        .app
        .call(NotificationList, &[])
        .token(&s.ada.token)
        .query(&NotificationListQuery {
            group_by: Some(NotificationGrouping::Place),
            ..NotificationListQuery::default()
        })
        .send()
        .await
        .ok();
    let same = grouped
        .items
        .iter()
        .find(|row| row.approval_id == Some(approval))
        .expect("grouping keeps the same settled notice");
    assert_eq!(
        same.actor.as_ref().map(|person| person.id),
        Some(s.eve.id())
    );
    assert_eq!(same.data["approval_state"], "approved");
    assert!(!same.waiting_for_me);
    let mut conn = s.rig.world.conn().await;
    let stored: orch_types::Json = sqlx::query_scalar("SELECT data FROM notifications WHERE user_id=$1 AND approval_id=$2 AND kind='approval.requested'")
        .bind(s.ada.id()).bind(approval).fetch_one(&mut *conn).await.unwrap();
    assert!(
        stored.get("approval_state").is_none(),
        "a notification read projects the approval's current state without writing historical rows"
    );
}

#[tokio::test]
async fn a_failed_turn_tells_its_subscriber_and_opening_the_thread_reads_it() {
    let s = Scene::new().await;
    let thread = s.thread().await;
    let id = thread.base.id;
    {
        let mut conn = s.rig.world.conn().await;
        hierarchy::put_subscription(
            &mut conn,
            s.ada.id(),
            id,
            "important",
            "manual",
            s.rig.world.now(),
        )
        .await
        .unwrap();
    }
    let sent = s.say(&s.ada, id, "Fix it", Delivery::Queue, "go").await;
    assert!(sent.status.is_success());
    let start = s.rig.turn_start(id, 0).await;
    s.rig.say(id, turn_began(start.turn_id)).await;
    s.rig
        .say(id, turn_ended(start.turn_id, TurnOutcome::Failed))
        .await;
    failed_and_waiting_for_a_person(&s, id, start.turn_id).await;

    let failed = inbox(&s, &s.ada, NotificationKind::TurnFailed).await;
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].title, "Fix login: turn failed");
    assert_eq!(failed[0].thread_id, Some(id));
    assert_eq!(failed[0].url, format!("/thread/{id}"));
    assert_eq!(
        failed[0]
            .node
            .as_ref()
            .and_then(|node| node.name.as_deref()),
        Some("Fix login")
    );
    assert_eq!(summary(&s, &s.ada).await, (1, 0));
    assert!(
        inbox(&s, &s.eve, NotificationKind::TurnFailed)
            .await
            .is_empty(),
        "Eve follows nothing here"
    );

    // Opening the thread: the client reads what it told.
    let read = s
        .rig
        .world
        .app
        .call(NotificationRead, &[])
        .token(&s.ada.token)
        .body(&NotificationReadBody {
            node_id: Some(id),
            ..NotificationReadBody::default()
        })
        .send()
        .await
        .ok();
    assert_eq!(read.unread, 0);
    assert!(
        inbox(&s, &s.ada, NotificationKind::TurnFailed).await[0]
            .read_at
            .is_some()
    );
}

#[tokio::test]
async fn a_destination_at_the_topic_is_sent_what_fails_below_it_and_cannot_be_set_at_a_thread() {
    let s = Scene::new().await;
    outside::install();
    let thread = s.thread().await.base.id;
    let far = outside::FarSide::taking().await;
    s.rig
        .world
        .set("outbound.allowed_private_hosts", json!(["127.0.0.1"]))
        .await;
    let body = NodeDestinationCreateBody {
        channel: None,
        name: "Ops room".to_owned(),
        config: json!({ "url": far.url }),
        secrets: Some(BTreeMap::new()),
        templates: None,
        kinds: None,
        level: None,
        enabled: None,
    };
    let at_topic = s
        .rig
        .world
        .app
        .call(NodeDestinationCreate, &[&s.tree.topic.base.id])
        .token(&s.ada.token)
        .body(&body)
        .send()
        .await
        .ok()
        .into_full()
        .expect("this control expects the ordinary full destination response");
    let at_thread = s
        .rig
        .world
        .app
        .call(NodeDestinationCreate, &[&thread])
        .token(&s.ada.token)
        .body(&body)
        .send()
        .await
        .problem();
    assert_eq!(
        at_thread.code,
        ErrorCode::RequestInvalid,
        "destinations are set at an org, a project or a topic"
    );

    let sent = s.say(&s.ada, thread, "Fix it", Delivery::Queue, "go").await;
    assert!(sent.status.is_success());
    let start = s.rig.turn_start(thread, 0).await;
    s.rig.say(thread, turn_began(start.turn_id)).await;
    s.rig
        .say(thread, turn_ended(start.turn_id, TurnOutcome::Failed))
        .await;
    failed_and_waiting_for_a_person(&s, thread, start.turn_id).await;

    let rows: Vec<(Option<Id>, serde_json::Value)> = sqlx::query_as(
        "SELECT destination_id, payload FROM outbox WHERE destination_id IS NOT NULL",
    )
    .fetch_all(&s.rig.world.db.pool)
    .await
    .unwrap();
    assert_eq!(
        rows.len(),
        1,
        "a failure is for the level it was set at, once"
    );
    assert_eq!(rows[0].0, Some(at_topic.id));
    assert_eq!(rows[0].1["notifications"][0]["kind"], "turn.failed");
    assert_eq!(rows[0].1["notifications"][0]["id"], serde_json::Value::Null);
}

#[tokio::test]
async fn a_thread_made_over_http_is_followed_by_its_maker() {
    let s = Scene::new().await;
    let thread = s
        .rig
        .world
        .app
        .call(ThreadCreate, &[&s.tree.topic.base.id])
        .token(&s.eve.token)
        .body(&CreateThread {
            name: Some("Eve's".to_owned()),
            binding: Some(orch_api_contract::nodes::CreateThreadBinding {
                agent_id: s.on.agent,
                provider_id: s.on.provider,
                arrangement: None,
                pool_id: None,
            }),
            model: Some(rig::MODEL.to_owned()),
            environment: Some(orch_api_contract::binding::EnvironmentChoice::Use(
                s.on.environment,
            )),
            directory: Some("web".to_owned()),
            ..CreateThread::default()
        })
        .send()
        .await
        .ok()
        .into_full()
        .unwrap();
    let level: Option<(String, String)> = sqlx::query_as(
        "SELECT level, source FROM subscriptions WHERE user_id = $1 AND node_id = $2",
    )
    .bind(s.eve.id())
    .bind(thread.base.id)
    .fetch_optional(&s.rig.world.db.pool)
    .await
    .unwrap();
    assert_eq!(level, Some(("all".to_owned(), "auto".to_owned())));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recorded_notice_facts_keep_the_decision_after_settings_change_and_require_current_view() {
    use orch_api_contract::threads::{ThreadHistoryListQuery, ThreadTurnList};
    let s = Scene::new().await;
    let thread = s.thread().await.base.id;
    {
        let mut conn = s.rig.world.conn().await;
        hierarchy::put_subscription(
            &mut conn,
            s.cai.id(),
            thread,
            "all",
            "manual",
            s.rig.world.now(),
        )
        .await
        .unwrap();
    }
    s.say(&s.ada, thread, "Work", Delivery::Queue, "decision-input")
        .await
        .ok();
    let start = s.rig.turn_start(thread, 0).await;
    s.rig.say(thread, turn_began(start.turn_id)).await;
    s.rig
        .engine
        .interrupt(
            &orch_authz::Caller::session(s.ada.id()),
            thread,
            start.turn_id,
        )
        .await
        .unwrap();
    s.rig
        .say(thread, turn_ended(start.turn_id, TurnOutcome::Interrupted))
        .await;
    s.rig.wait_turn(start.turn_id, "interrupted").await;
    rig::eventually(
        "terminal effects have recorded their notice decision",
        || async {
            sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM notification_decisions WHERE subject_id=$1)",
            )
            .bind(start.turn_id)
            .fetch_one(s.rig.db.pool())
            .await
            .unwrap()
        },
    )
    .await;
    let first = s
        .rig
        .world
        .app
        .call(ThreadTurnList, &[&thread])
        .token(&s.cai.token)
        .query(&ThreadHistoryListQuery::default())
        .send()
        .await
        .ok();
    let value = serde_json::to_value(&first).unwrap();
    assert_eq!(
        value["turns"][0]["notice_decision"]["reason"],
        "interrupted"
    );
    assert_eq!(
        value["turns"][0]["notice_decision"]["requested_but_suppressed"],
        true
    );
    s.rig.world.set("calls.notify_on_stop", json!(true)).await;
    let later = s
        .rig
        .world
        .app
        .call(ThreadTurnList, &[&thread])
        .token(&s.cai.token)
        .query(&ThreadHistoryListQuery::default())
        .send()
        .await
        .ok();
    assert_eq!(
        serde_json::to_value(later).unwrap()["turns"][0]["notice_decision"],
        value["turns"][0]["notice_decision"]
    );
    let mut conn = s.rig.world.conn().await;
    let role: Id = sqlx::query_scalar(
        "SELECT id FROM node_roles WHERE node_id=$1 AND subject_id=$2 AND role='viewer'",
    )
    .bind(s.tree.org.base.id)
    .bind(s.cai.id())
    .fetch_one(&mut *conn)
    .await
    .unwrap();
    orch_db::queries::access::testing::take_role_away(
        &mut conn,
        role,
        s.ada.id(),
        s.rig.world.now(),
    )
    .await
    .unwrap();
    orch_db::queries::access::bump_epoch(&mut conn)
        .await
        .unwrap();
    drop(conn);
    let denied = s
        .rig
        .world
        .app
        .call(ThreadTurnList, &[&thread])
        .token(&s.cai.token)
        .query(&ThreadHistoryListQuery::default())
        .send()
        .await;
    assert!(denied.status.as_u16() >= 400);
}
