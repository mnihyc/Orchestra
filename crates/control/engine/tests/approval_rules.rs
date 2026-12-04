//! One narrow rule model: an action allowed for a thread, held to the matcher its adapter verifies, answers a later
//! request offering the same matcher once, is taken back by a person, and is never answered by a mode or kept from one.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]

mod common;

use common::World;
use orch_api_contract::approvals::{ApprovalDecision, HarnessOptionDecision};
use orch_authz::{Caller, Principal};
use orch_link_contract::events::Event;
use orch_types::{Id, Time};
use serde_json::json;

/// A request to run a command that offers, beside Allow once and Deny, Allow for this thread with its matcher.
fn asked_with_rule(turn: Id, request_ref: &str) -> Event {
    Event::ApprovalRequested(orch_link_contract::events::ApprovalRequested {
        turn_id: turn,
        request_ref: request_ref.to_owned(),
        title: "Run the tests".to_owned(),
        request: serde_json::from_value(json!({
            "request_kind": "command",
            "detail": { "command": "cargo test -p web", "cwd": "/workspace/web", "reason": null },
            "options": [
                { "id": "allow_once", "label": "Allow once", "style": "allow", "scope": "once", "rule": null },
                { "id": "allow_thread", "label": "Allow for this thread", "style": "allow", "scope": "thread",
                  "rule": { "type": "command_prefix", "argv": ["cargo", "test"], "cwd": "/workspace/web" } },
                { "id": "deny", "label": "Deny", "style": "deny", "scope": null, "rule": null }
            ]
        })).unwrap(),
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lasting_allowance_is_kept_even_if_its_one_native_request_ends_before_settlement() {
    let world = World::new().await;
    let thread = world.thread("Keep the lasting choice").await;
    let (start, _) = world.running_turn(thread, "Begin").await;
    world
        .say(thread, asked_with_rule(start.turn_id, "ending-request"))
        .await;
    world.wait_state(thread, "waiting_approval").await;
    let approval: Id = world
        .scalar("SELECT id FROM approvals WHERE thread_id=$1", thread)
        .await;
    let mut holder = world.pool.begin().await.unwrap();
    orch_db::queries::threads::lock(&mut holder, thread)
        .await
        .unwrap();
    world
        .engine()
        .decide_approval(
            &Caller::session(world.ada),
            approval,
            &ApprovalDecision::Option(HarnessOptionDecision {
                option_id: "allow_thread".to_owned(),
                note: None,
            }),
        )
        .await
        .unwrap();
    // The native delivery can fail before the separate settlement worker takes this row.
    sqlx::query("UPDATE approvals SET state='cancelled' WHERE id=$1")
        .bind(approval)
        .execute(world.pool.pool())
        .await
        .unwrap();
    holder.commit().await.unwrap();
    common::eventually("the recorded lasting choice is applied", || async {
        world
            .scalar::<i64>(
                "SELECT count(*) FROM thread_approval_rules WHERE approval_id=$1",
                approval,
            )
            .await
            == 1
    })
    .await;
    assert_eq!(
        world
            .scalar::<String>("SELECT state FROM approvals WHERE id=$1", approval)
            .await,
        "cancelled"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_action_allowed_for_a_thread_answers_the_same_request_once_until_it_is_taken_back() {
    let world = World::new().await;
    let thread = world.thread("Tests").await;
    let (start, _) = world.running_turn(thread, "Run the tests").await;
    world
        .say(thread, asked_with_rule(start.turn_id, "req-1"))
        .await;
    world.wait_state(thread, "waiting_approval").await;
    let first: Id = world
        .scalar("SELECT id FROM approvals WHERE thread_id = $1", thread)
        .await;
    world
        .engine()
        .decide_approval(
            &Caller::session(world.ada),
            first,
            &ApprovalDecision::Option(HarnessOptionDecision {
                option_id: "allow_thread".to_owned(),
                note: None,
            }),
        )
        .await
        .unwrap();
    world.wait_state(thread, "running").await;
    let rule: Id = world
        .scalar(
            "SELECT id FROM thread_approval_rules WHERE thread_id = $1 AND revoked_at IS NULL",
            thread,
        )
        .await;
    world.wait_state(thread, "running").await;

    // The same request again: answered once by the rule, with the request's own Allow once, and nobody asked.
    world
        .say(thread, asked_with_rule(start.turn_id, "req-2"))
        .await;
    common::eventually("the second request answered by the rule", || {
        let world = &world;
        async move {
            world
                .count(
                    "SELECT count(*) FROM approvals WHERE thread_id = $1 AND native_ref = 'req-2' AND state = 'approved' AND decided_by IS NULL",
                    thread,
                )
                .await
                == 1
        }
    })
    .await;
    let chosen: serde_json::Value = world
        .scalar(
            "SELECT decision FROM approvals WHERE thread_id = $1 AND native_ref = 'req-2'",
            thread,
        )
        .await;
    assert_eq!(
        chosen["option_id"], "allow_once",
        "a rule answers once, never with a lasting option"
    );
    assert_eq!(
        world
            .count(
                "SELECT count(*) FROM audit_log WHERE action = 'approval.decided' AND details->>'rule' IS NOT NULL AND node_id = $1",
                thread
            )
            .await,
        1,
        "the audit names the rule that answered"
    );

    // Taken back: the next request waits for a person again.
    let mut tx = world.pool.begin().await.unwrap();
    let principal = Principal::load(
        &mut tx,
        Caller::session(world.ada),
        Time::new(world.clock.now()),
    )
    .await
    .unwrap();
    world
        .engine()
        .revoke_approval_rule_guarded(tx, principal, thread, rule)
        .await
        .unwrap();
    world
        .say(thread, asked_with_rule(start.turn_id, "req-3"))
        .await;
    world.wait_state(thread, "waiting_approval").await;
    assert_eq!(
        world
            .count(
                "SELECT count(*) FROM approvals WHERE thread_id = $1 AND native_ref = 'req-3' AND state = 'pending'",
                thread
            )
            .await,
        1
    );
}

/// A request of kind `kind` whose Allow for this thread offers `rule`.
fn asked_offering(
    turn: Id,
    request_ref: &str,
    kind: &str,
    detail: serde_json::Value,
    rule: serde_json::Value,
) -> Event {
    Event::ApprovalRequested(orch_link_contract::events::ApprovalRequested {
        turn_id: turn,
        request_ref: request_ref.to_owned(),
        title: "Ask".to_owned(),
        request: serde_json::from_value(json!({
            "request_kind": kind,
            "detail": detail,
            "options": [
                { "id": "allow_once", "label": "Allow once", "style": "allow", "scope": "once", "rule": null },
                { "id": "allow_thread", "label": "Allow for this thread", "style": "allow", "scope": "thread", "rule": rule },
                { "id": "deny", "label": "Deny", "style": "deny", "scope": null, "rule": null }
            ]
        }))
        .unwrap(),
    })
}

fn command_parts(
    command: &str,
    prefixes: serde_json::Value,
    cwd: &str,
) -> (&'static str, serde_json::Value, serde_json::Value) {
    (
        "command",
        json!({ "command": command, "cwd": cwd, "reason": null }),
        json!({ "type": "command_parts", "prefixes": prefixes, "cwd": cwd }),
    )
}

async fn allow_for_the_thread(world: &World, thread: Id, native_ref: &str) {
    let approval: Id = world
        .scalar(
            &format!(
                "SELECT id FROM approvals WHERE thread_id = $1 AND native_ref = '{native_ref}'"
            ),
            thread,
        )
        .await;
    world
        .engine()
        .decide_approval(
            &Caller::session(world.ada),
            approval,
            &ApprovalDecision::Option(HarnessOptionDecision {
                option_id: "allow_thread".to_owned(),
                note: None,
            }),
        )
        .await
        .unwrap();
}

async fn answered_by_a_rule(world: &World, thread: Id, native_ref: &str) -> bool {
    world
        .count(
            &format!("SELECT count(*) FROM approvals WHERE thread_id = $1 AND native_ref = '{native_ref}' AND state = 'approved' AND decided_by IS NULL"),
            thread,
        )
        .await
        == 1
}

async fn asks_a_person(world: &World, thread: Id, native_ref: &str) -> bool {
    world
        .count(
            &format!("SELECT count(*) FROM approvals WHERE thread_id = $1 AND native_ref = '{native_ref}' AND state = 'pending'"),
            thread,
        )
        .await
        == 1
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_command_of_several_parts_is_answered_when_every_part_is_allowed_and_asks_when_one_is_not()
 {
    let world = World::new().await;
    let thread = world.thread("Parts").await;
    let (start, _) = world.running_turn(thread, "Run the tests").await;
    let (kind, detail, rule) = command_parts(
        "cd /w && node --test a.test.js 2>&1 | tail -20",
        json!([["cd"], ["node", "--test"], ["tail"]]),
        "/w",
    );
    world
        .say(
            thread,
            asked_offering(start.turn_id, "p-1", kind, detail, rule),
        )
        .await;
    world.wait_state(thread, "waiting_approval").await;
    allow_for_the_thread(&world, thread, "p-1").await;
    world.wait_state(thread, "running").await;

    // Another file of the same suite: the same parts, nobody asked, the request's own Allow once.
    let (kind, detail, rule) = command_parts(
        "cd /w && node --test b.test.js 2>&1 | tail -5",
        json!([["cd"], ["node", "--test"], ["tail"]]),
        "/w",
    );
    world
        .say(
            thread,
            asked_offering(start.turn_id, "p-2", kind, detail, rule),
        )
        .await;
    common::eventually("the same parts answered by the rule", || {
        let world = &world;
        async move { answered_by_a_rule(world, thread, "p-2").await }
    })
    .await;
    let chosen: serde_json::Value = world
        .scalar(
            "SELECT decision FROM approvals WHERE thread_id = $1 AND native_ref = 'p-2'",
            thread,
        )
        .await;
    assert_eq!(chosen["option_id"], "allow_once");

    // A part the thread has not allowed: a person is asked.
    let (kind, detail, rule) =
        command_parts("cd /w && rm -rf build", json!([["cd"], ["rm"]]), "/w");
    world
        .say(
            thread,
            asked_offering(start.turn_id, "p-3", kind, detail, rule),
        )
        .await;
    world.wait_state(thread, "waiting_approval").await;
    assert!(asks_a_person(&world, thread, "p-3").await);
    // Another directory is another request.
    world
        .engine()
        .decide_approval(
            &Caller::session(world.ada),
            world
                .scalar(
                    "SELECT id FROM approvals WHERE thread_id = $1 AND native_ref = 'p-3'",
                    thread,
                )
                .await,
            &ApprovalDecision::Option(HarnessOptionDecision {
                option_id: "deny".to_owned(),
                note: None,
            }),
        )
        .await
        .unwrap();
    world.wait_state(thread, "running").await;
    let (kind, detail, rule) = command_parts(
        "cd /other && node --test a.test.js",
        json!([["cd"], ["node", "--test"]]),
        "/other",
    );
    world
        .say(
            thread,
            asked_offering(start.turn_id, "p-4", kind, detail, rule),
        )
        .await;
    world.wait_state(thread, "waiting_approval").await;
    assert!(asks_a_person(&world, thread, "p-4").await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn edits_in_a_folder_are_answered_inside_that_folder_only_and_a_changed_directory_ends_the_rule()
 {
    let world = World::new().await;
    let thread = world.thread("Edits").await;
    let (start, _) = world.running_turn(thread, "Edit things").await;
    let edit = |native_ref: &str, root: &str| {
        asked_offering(
            start.turn_id,
            native_ref,
            "file_change",
            json!({ "changes": [], "reason": null }),
            json!({ "type": "file_changes", "root": root }),
        )
    };
    world.say(thread, edit("e-1", "/workspace/web")).await;
    world.wait_state(thread, "waiting_approval").await;
    allow_for_the_thread(&world, thread, "e-1").await;
    world.wait_state(thread, "running").await;

    world.say(thread, edit("e-2", "/workspace/web")).await;
    common::eventually("an edit in the same folder answered", || {
        let world = &world;
        async move { answered_by_a_rule(world, thread, "e-2").await }
    })
    .await;

    world.say(thread, edit("e-3", "/workspace/other")).await;
    world.wait_state(thread, "waiting_approval").await;
    assert!(asks_a_person(&world, thread, "e-3").await);
    world
        .engine()
        .decide_approval(
            &Caller::session(world.ada),
            world
                .scalar(
                    "SELECT id FROM approvals WHERE thread_id = $1 AND native_ref = 'e-3'",
                    thread,
                )
                .await,
            &ApprovalDecision::Option(HarnessOptionDecision {
                option_id: "deny".to_owned(),
                note: None,
            }),
        )
        .await
        .unwrap();
    world.wait_state(thread, "running").await;

    // The thread works in another directory now: what was allowed for the first no longer answers.
    sqlx::query("UPDATE threads SET workspace_dir = '/elsewhere' WHERE node_id = $1")
        .bind(thread)
        .execute(world.pool.pool())
        .await
        .unwrap();
    world.say(thread, edit("e-4", "/workspace/web")).await;
    world.wait_state(thread, "waiting_approval").await;
    assert!(asks_a_person(&world, thread, "e-4").await);
}
