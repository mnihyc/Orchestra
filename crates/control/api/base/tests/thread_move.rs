//! A reviewed move keeps the conversation, its side paths, held work and workspace while its topic changes.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]

#[path = "thread_move/native_scopes.rs"]
mod native_scopes;
mod places;
mod rig;
mod support;
mod thread_history_scope;

use orch_api_contract::common::ErrorCode;
use orch_api_contract::nodes::{
    Node, NodeActivityList, NodeActivityListQuery, ProjectChildCreate, ProjectCreateBody,
};
use orch_api_contract::thread_move::{
    ThreadMove, ThreadMoveBody, ThreadMovePlan, ThreadMovePreview, ThreadMovePreviewBody,
};
use orch_api_contract::threads::{
    Delivery, ItemPayload, MarkerPayload, QueueEligibility, Thread, ThreadInterrupt,
    ThreadInterruptBody, ThreadQueue, ThreadSync, ThreadSyncGet, ThreadSyncGetQuery,
};
use orch_link_contract::events::TurnOutcome;
use orch_settings::Target;
use orch_types::{Id, new_id};
use rig::{Scene, turn_began, turn_ended};
use serde_json::json;

async fn preview(s: &Scene, thread: Id, to: Id) -> ThreadMovePlan {
    s.rig
        .world
        .app
        .call(ThreadMovePreview, &[&thread])
        .token(&s.ada.token)
        .body(&ThreadMovePreviewBody { parent_id: to })
        .send()
        .await
        .ok()
        .into_full()
        .expect("ordinary preview returns the native complete review")
}

fn confirmation(plan: &ThreadMovePlan) -> ThreadMoveBody {
    ThreadMoveBody {
        parent_id: plan.movement.to.id,
        expected_revision: plan.expected_revision,
        preflight_id: plan.movement.preflight_id,
    }
}

async fn sync(s: &Scene, thread: Id) -> ThreadSync {
    s.rig
        .world
        .app
        .call(ThreadSyncGet, &[&thread])
        .token(&s.ada.token)
        .query(&ThreadSyncGetQuery::default())
        .send()
        .await
        .ok()
}

async fn destination(s: &Scene) -> Id {
    let folder = s
        .rig
        .world
        .app
        .call(ProjectChildCreate, &[&s.tree.project.base.id])
        .token(&s.ada.token)
        .body(&ProjectCreateBody {
            name: "Payments".to_owned(),
            description: None,
            access: None,
        })
        .send()
        .await
        .ok()
        .into_full()
        .expect("this control expects the ordinary full project response");
    places::make_topic(&s.rig.world, &s.ada, folder.base.id, "Refunds")
        .await
        .base
        .id
}

// This is a retained idle lane, not a substitute for the native mechanism's conformance tests.
async fn retained_side(s: &Scene, main: Id) -> Id {
    let side = new_id();
    sqlx::query("INSERT INTO nodes (id,kind,parent_id,org_id,path,name,owner_id,created_by) SELECT $2,'thread',id,org_id,path||$2::uuid,'An aside',owner_id,created_by FROM nodes WHERE id=$1")
        .bind(main).bind(side).execute(s.rig.db.pool()).await.unwrap();
    sqlx::query("INSERT INTO threads (node_id,topic_id,environment_id,workspace_dir,agent_id,provider_id,arrangement,side_of,side_reading) SELECT $2,topic_id,environment_id,workspace_dir,agent_id,provider_id,arrangement,node_id,'read_only' FROM threads WHERE node_id=$1")
        .bind(main).bind(side).execute(s.rig.db.pool()).await.unwrap();
    s.rig
        .lets_use("node", side, "access.own", &s.ada, json!({}))
        .await;
    side
}

#[tokio::test]
async fn a_move_keeps_the_same_history_workspace_and_stop_held_inputs_and_moves_retained_side_paths()
 {
    let s = Scene::new().await;
    let id = s.thread().await.base.id;
    s.exchange(id, 0, "Find the bug", "The failing test is in web/login.ts")
        .await;
    s.say(&s.ada, id, "Fix it", Delivery::Queue, "running")
        .await
        .ok();
    let active = s.rig.turn_start(id, 1).await;
    s.rig.say(id, turn_began(active.turn_id)).await;
    s.rig.wait_turn(active.turn_id, "running").await;
    s.say(&s.ada, id, "Check the result", Delivery::Queue, "held")
        .await
        .ok();
    s.rig
        .world
        .app
        .call(ThreadInterrupt, &[&id])
        .token(&s.ada.token)
        .body(&ThreadInterruptBody {
            turn_id: Some(active.turn_id),
        })
        .send()
        .await
        .ok();
    s.rig
        .say(id, turn_ended(active.turn_id, TurnOutcome::Interrupted))
        .await;
    s.rig
        .wait_for_terminal_facts(active.turn_id, "interrupted")
        .await;
    s.rig.wait_state(id, "idle").await;
    let before = sync(&s, id).await;
    assert!(before.thread.queue.held);
    assert_eq!(
        before
            .turns
            .iter()
            .find(|turn| turn.id == active.turn_id)
            .and_then(|turn| turn.notice_decision.as_ref())
            .and_then(|decision| decision.reason),
        Some(orch_api_contract::notifications::NoticeSuppressionReason::Interrupted),
        "the move preserves the completed interruption decision"
    );
    let side = retained_side(&s, id).await;
    let to = destination(&s).await;
    let home: Id = sqlx::query_scalar("SELECT home_node_id FROM environments WHERE id=$1")
        .bind(s.on.environment)
        .fetch_one(s.rig.db.pool())
        .await
        .unwrap();
    let opens = s.rig.commands.issued_of("session.open");
    let starts = s.rig.commands.issued_of("turn.start");
    let plan = preview(&s, id, to).await;
    assert!(plan.movement.blockers.is_empty());
    assert_eq!(plan.unchanged.owner.id, s.ada.id());
    assert_eq!(
        plan.unchanged.environment.as_ref().unwrap().id,
        s.on.environment
    );
    assert_eq!(plan.unchanged.directory, "web");
    assert_eq!(
        sync(&s, id).await.thread.topic_id,
        s.tree.topic.base.id,
        "review does not move anything"
    );
    let moved: Thread = s
        .rig
        .world
        .app
        .call(ThreadMove, &[&id])
        .token(&s.ada.token)
        .body(&confirmation(&plan))
        .send()
        .await
        .ok()
        .into_full()
        .expect("ordinary move returns the native Thread");
    assert_eq!(moved.base.id, id);
    assert_eq!(moved.topic_id, to);
    assert_eq!(moved.base.owner, before.thread.base.owner);
    assert_eq!(moved.environment, before.thread.environment);
    assert_eq!(moved.directory, before.thread.directory);
    assert_eq!(moved.binding, before.thread.binding);
    // The queue survives. Its admission observation depends on the path of the destination.
    assert!(
        match &moved.queue.eligibility {
            Some(QueueEligibility::Unreported) => true,
            Some(QueueEligibility::None { queue_revision, .. }) =>
                *queue_revision == moved.queue.revision,
            _ => false,
        },
        "a held queue can report only a current no-selection decision or an unreported one"
    );
    assert_eq!(
        moved.queue,
        ThreadQueue {
            eligibility: moved.queue.eligibility.clone(),
            ..before.thread.queue.clone()
        }
    );
    let after = sync(&s, id).await;
    assert_eq!(
        after.inputs, before.inputs,
        "held authors, ids, content and order stay"
    );
    assert_eq!(after.turns, before.turns);
    for item in &before.items {
        assert!(
            after
                .items
                .iter()
                .any(|kept| kept.id == item.id && kept.payload == item.payload)
        );
    }
    assert!(after.items.iter().any(|item| matches!(&item.payload, ItemPayload::Marker(MarkerPayload::ThreadMoved(marker)) if marker.from.id == s.tree.topic.base.id && marker.to.id == to && marker.by.id == s.ada.id())));
    let Node::Thread(lane) = places::read(&s.rig.world, &s.ada, side).await else {
        panic!("the aside remains a thread");
    };
    assert_eq!(lane.side_of.as_ref().unwrap().id, id);
    assert_eq!(lane.topic_id, to);
    assert_eq!(lane.base.parent_id, Some(id));
    assert!(lane.base.path.iter().any(|place| place.id == to));
    let home_after: Id = sqlx::query_scalar("SELECT home_node_id FROM environments WHERE id=$1")
        .bind(s.on.environment)
        .fetch_one(s.rig.db.pool())
        .await
        .unwrap();
    assert_eq!(home_after, home);
    assert_eq!(s.rig.commands.issued_of("session.open"), opens);
    assert_eq!(s.rig.commands.issued_of("turn.start"), starts);
    assert_eq!(s.rig.commands.issued_of("provider.complete"), 0);
    for topic in [s.tree.topic.base.id, to] {
        let activity = s
            .rig
            .world
            .app
            .call(NodeActivityList, &[&topic])
            .token(&s.ada.token)
            .query(&NodeActivityListQuery::default())
            .send()
            .await
            .ok();
        assert_eq!(
            activity
                .items
                .iter()
                .filter(|line| line.action.as_deref() == Some("thread.moved"))
                .count(),
            1,
            "one move is one act in each topic's Activity"
        );
    }
}

#[tokio::test]
async fn a_move_asks_only_for_manage_of_the_thread_and_interact_of_the_destination() {
    let s = Scene::new().await;
    let id = s.thread().await.base.id;
    let to = destination(&s).await;
    s.rig
        .lets_use("node", id, "thread.manage", &s.dan, json!({}))
        .await;
    let plan = s
        .rig
        .world
        .app
        .call(ThreadMovePreview, &[&id])
        .token(&s.dan.token)
        .body(&ThreadMovePreviewBody { parent_id: to })
        .send()
        .await
        .ok()
        .into_full()
        .expect("ordinary controller reads the native review");
    let moved = s
        .rig
        .world
        .app
        .call(ThreadMove, &[&id])
        .token(&s.dan.token)
        .body(&confirmation(&plan))
        .send()
        .await
        .ok()
        .into_full()
        .expect("ordinary controller reads the native moved Thread");
    assert_eq!(
        moved.topic_id, to,
        "Dan needs neither provider Use nor environment Manage"
    );
    let refusal = s
        .rig
        .world
        .app
        .call(ThreadMovePreview, &[&id])
        .token(&s.cai.token)
        .body(&ThreadMovePreviewBody {
            parent_id: s.tree.topic.base.id,
        })
        .send()
        .await
        .problem();
    assert_eq!(refusal.code, ErrorCode::AuthzDenied);
    assert_eq!(refusal.extra["required"], "thread.manage");
}

#[tokio::test]
async fn busy_side_lanes_and_settings_changed_since_the_review_refuse_the_whole_move() {
    let s = Scene::new().await;
    // This test writes a retained lane's state directly; no supervisor may settle that synthetic
    // state before the move request reads it. None of its acts require background execution.
    s.rig.engine.stop();
    let id = s.thread().await.base.id;
    let side = retained_side(&s, id).await;
    let to = destination(&s).await;
    let plan = preview(&s, id, to).await;
    s.rig
        .world
        .set_at(Target::Node(to), "approval.mode", json!("auto"))
        .await;
    let stale = s
        .rig
        .world
        .app
        .call(ThreadMove, &[&id])
        .token(&s.ada.token)
        .body(&confirmation(&plan))
        .send()
        .await
        .problem();
    assert_eq!(stale.code, ErrorCode::ConflictStaleRevision);
    sqlx::query("UPDATE threads SET state='starting',starting_step='files' WHERE node_id=$1")
        .bind(side)
        .execute(s.rig.db.pool())
        .await
        .unwrap();
    let busy = preview(&s, id, to).await;
    assert!(
        busy.movement
            .blockers
            .iter()
            .any(|blocker| blocker.code == "thread.not_idle")
    );
    let refusal = s
        .rig
        .world
        .app
        .call(ThreadMove, &[&id])
        .token(&s.ada.token)
        .body(&confirmation(&busy))
        .send()
        .await
        .problem();
    assert_eq!(refusal.code, ErrorCode::ThreadNotIdle);
    assert_eq!(sync(&s, id).await.thread.topic_id, s.tree.topic.base.id);
    let side_only = s
        .rig
        .world
        .app
        .call(ThreadMovePreview, &[&side])
        .token(&s.ada.token)
        .body(&ThreadMovePreviewBody { parent_id: to })
        .send()
        .await
        .problem();
    assert_eq!(side_only.code, ErrorCode::NodeWrongParent);
}

#[tokio::test]
async fn a_review_cannot_be_reused_by_another_actor_or_after_it_expires() {
    let s = Scene::new().await;
    let id = s.thread().await.base.id;
    let to = destination(&s).await;
    s.rig
        .lets_use("node", id, "thread.manage", &s.dan, json!({}))
        .await;
    let plan = preview(&s, id, to).await;
    let other = s
        .rig
        .world
        .app
        .call(ThreadMove, &[&id])
        .token(&s.dan.token)
        .body(&confirmation(&plan))
        .send()
        .await
        .problem();
    assert_eq!(other.code, ErrorCode::PreflightExpired);
    s.rig.world.advance(chrono::Duration::minutes(16));
    let expired = s
        .rig
        .world
        .app
        .call(ThreadMove, &[&id])
        .token(&s.ada.token)
        .body(&confirmation(&plan))
        .send()
        .await
        .problem();
    assert_eq!(expired.code, ErrorCode::PreflightExpired);
    assert_eq!(sync(&s, id).await.thread.topic_id, s.tree.topic.base.id);
}

/// A thread whose first message could not be delivered: its start was refused, the message waits, and the engine
/// tries the start again by itself.
async fn undelivered(s: &Scene) -> Id {
    use orch_link_contract::commands::{CommandError, CommandKind, ErrorCode as Code};
    let id = s.thread().await.base.id;
    s.rig.seen.refuse(
        CommandKind::TurnStart,
        CommandError::new(Code::Timeout, "the start was not taken").retryable(),
    );
    s.say(&s.ada, id, "Keep this", Delivery::Queue, "first")
        .await
        .ok();
    let turn = s.rig.turn_start(id, 0).await;
    s.rig.wait_turn(turn.turn_id, "failed").await;
    id
}

#[tokio::test]
async fn bringing_back_what_an_archive_ended_is_not_stopped_by_what_the_thread_wrote_after_it() {
    use orch_api_contract::nodes::{
        NodeArchive, NodeArchiveBody, NodeArchivePreview, NodeUnarchive,
    };
    use support::FullArchiveReply as _;
    let s = Scene::new().await;
    let id = undelivered(&s).await;
    let plan = s
        .rig
        .world
        .app
        .call(NodeArchivePreview, &[&id])
        .token(&s.ada.token)
        .send()
        .await
        .ok();
    let archived = s
        .rig
        .world
        .app
        .call(NodeArchive, &[&id])
        .token(&s.ada.token)
        .body(&NodeArchiveBody {
            preflight_id: plan.preflight_id,
            stamp: plan.stamp.clone(),
            expected_revision: plan.revision,
        })
        .send()
        .await
        .full_archive();
    assert!(archived.status.is_success(), "{:?}", archived.status);
    let undo = archived
        .body
        .unwrap()
        .undo
        .expect("an archive offers its Undo");
    // The start of the message that was not delivered was still under way when the thread was archived: when it ends,
    // it writes what became of it to the thread's row, as every start does.
    sqlx::query(
        "UPDATE threads SET state='blocked', blocked_reason='error', seq_state=seq_state+7 WHERE node_id=$1",
    )
    .bind(id)
    .execute(s.rig.db.pool())
    .await
    .unwrap();
    let undone = s
        .rig
        .world
        .app
        .call(NodeUnarchive, &[&id])
        .token(&s.ada.token)
        .body(&NodeArchiveBody {
            preflight_id: undo.preflight_id,
            stamp: undo.stamp.clone(),
            expected_revision: undo.revision,
        })
        .send()
        .await;
    assert!(
        undone.status.is_success(),
        "Undo of the archive answered {}: {}",
        undone.status,
        String::from_utf8_lossy(&undone.raw)
            .chars()
            .take(300)
            .collect::<String>()
    );
    let archived_at: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT archived_at FROM nodes WHERE id=$1")
            .bind(id)
            .fetch_one(s.rig.db.pool())
            .await
            .unwrap();
    assert!(archived_at.is_none(), "the thread is back");
}

#[tokio::test]
async fn a_review_stands_while_the_thread_and_the_others_in_its_environment_write() {
    let s = Scene::new().await;
    let id = s.thread().await.base.id;
    let other = s.thread_by(&s.ada, "Another").await.base.id;
    let to = destination(&s).await;
    let plan = preview(&s, id, to).await;
    assert!(plan.movement.blockers.is_empty());
    // The thread writes what a thread writes (each line takes a step of its sequence) and another thread working in
    // its environment starts a turn: neither is a change of what the review showed.
    sqlx::query("UPDATE threads SET seq_state=seq_state+7,next_seq=next_seq+7 WHERE node_id=$1")
        .bind(id)
        .execute(s.rig.db.pool())
        .await
        .unwrap();
    sqlx::query("UPDATE threads SET state='running' WHERE node_id=$1")
        .bind(other)
        .execute(s.rig.db.pool())
        .await
        .unwrap();
    let moved = s
        .rig
        .world
        .app
        .call(ThreadMove, &[&id])
        .token(&s.ada.token)
        .body(&confirmation(&plan))
        .send()
        .await;
    assert_eq!(
        moved.status,
        200,
        "the move answered {}: {}",
        moved.status,
        String::from_utf8_lossy(&moved.raw)
            .chars()
            .take(300)
            .collect::<String>()
    );
    assert_eq!(sync(&s, id).await.thread.topic_id, to);
}

#[tokio::test]
async fn a_review_of_moving_a_project_stands_while_a_thread_in_it_writes() {
    use crate::support::FullMoveReply as _;
    use orch_api_contract::nodes::{
        MovePreviewBody, NodeMoveBody, NodeMovePlan, ProjectMove, ProjectMovePreview,
    };
    let s = Scene::new().await;
    let id = s.thread().await.base.id;
    let project = s.tree.project.base.id;
    let research = places::make_department(
        &s.rig.world,
        &s.ada,
        s.tree.org.base.id,
        "Research",
        "research",
    )
    .await
    .base
    .id;
    let review: NodeMovePlan = s
        .rig
        .world
        .app
        .call(ProjectMovePreview, &[&project])
        .token(&s.ada.token)
        .body(&MovePreviewBody {
            parent_id: research,
        })
        .send()
        .await
        .full_move()
        .ok();
    // A thread inside it writes its row, as every turn and every late answer does.
    sqlx::query("UPDATE threads SET seq_state=seq_state+7,next_seq=next_seq+7 WHERE node_id=$1")
        .bind(id)
        .execute(s.rig.db.pool())
        .await
        .unwrap();
    let moved = s
        .rig
        .world
        .app
        .call(ProjectMove, &[&project])
        .token(&s.ada.token)
        .body(&NodeMoveBody {
            parent_id: research,
            expected_revision: review.revision,
            preflight_id: Some(review.preflight_id),
        })
        .send()
        .await;
    assert_eq!(
        moved.status,
        200,
        "the move answered {}: {}",
        moved.status,
        String::from_utf8_lossy(&moved.raw)
            .chars()
            .take(300)
            .collect::<String>()
    );
}
