//! Ordinary native tools share Ask's reader, retain accepted results, and disclose them before sharing.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test assertions fail by panicking"
)]

mod places;
mod rig;
mod rig_tool_source;
mod support;

use orch_agent_contract::events::{ItemContent, OrchTool, ToolCallPayload, ToolPayload};
use orch_api_contract::access::{OwnerReadDisclosure, PermissionPageUpdate, SharePreviewCreate};
use orch_api_contract::common::ErrorCode;
use orch_api_contract::directory::OrgGroupCreate;
use orch_api_contract::share::ShareAgentCreate;
use orch_api_contract::threads::{
    ItemPayload, OutputRef, RawCall, ThreadItemList, ThreadItemListQuery, ThreadItemRawGet,
};
use orch_api_core::dispatch::StoredCommand;
use orch_engine::commands::Commands;
use orch_engine::tools::{CallContext, offered_for_session, read_tools::owner_is_only_viewer};
use orch_link_contract::events::{Event, ItemCompleted};
use orch_settings::Target;
use orch_types::{Id, Json};
use serde_json::json;

#[path = "../../../engine/tests/common/program_node.rs"]
mod program_node;

async fn setup(enabled: bool) -> (rig::Scene, Id, Id) {
    let scene = rig::Scene::new().await;
    let thread = scene.thread().await.base.id;
    scene
        .rig
        .world
        .app
        .call(PermissionPageUpdate, &[&"nodes", &thread])
        .token(&scene.ada.token)
        .raw_body(&json!({"whole":"private"}))
        .send()
        .await
        .ok();
    if enabled {
        scene
            .rig
            .world
            .set_at(Target::Node(thread), "orch_tools.owner_reads", json!(true))
            .await;
    }
    let turn = rig_tool_source::active(&scene, thread).await.unwrap();
    (scene, thread, turn)
}

async fn call(
    scene: &rig::Scene,
    thread: Id,
    turn: Id,
    reference: &str,
    tool: OrchTool,
    arguments: Json,
) -> Json {
    scene
        .rig
        .engine
        .answer_tool_call(&CallContext {
            machine: scene.rig.machine_id,
            thread,
            turn,
            call_ref: reference.into(),
            attempt: None,
            tool,
            arguments,
        })
        .await
        .unwrap();
    scene
        .rig
        .commands
        .retained_body(orch_engine::ids::tool_result(thread, reference))
        .await
        .unwrap()
        .unwrap()
}

/// Rig's scripted command transport has no SQL publisher. Exercise the production publisher
/// with the same genuine admitted source and retained answer, rather than manufacturing a read grant.
async fn publish(scene: &rig::Scene, thread: Id, reference: &str, body: Json) -> Json {
    let id = orch_engine::ids::tool_result(thread, reference);
    // The rig's transport stored this answer when the engine issued it, and a stored command is not stored again:
    // the production publisher is exercised on the answer as the engine first issues it, so the rig's copy goes.
    sqlx::query("DELETE FROM commands WHERE id=$1 AND kind='orch.tool_result'")
        .bind(id)
        .execute(scene.rig.db.pool())
        .await
        .unwrap();
    scene
        .rig
        .world
        .app
        .app
        .link
        .dispatcher()
        .issue_stored(StoredCommand {
            content_transit: false,
            native_target: None,
            id: Some(id),
            machine: scene.rig.machine_id,
            kind: "orch.tool_result".into(),
            key: None,
            deadline: None,
            body,
            authority: None,
        })
        .await
        .unwrap();
    sqlx::query_scalar("SELECT body FROM commands WHERE id=$1")
        .bind(id)
        .fetch_one(scene.rig.db.pool())
        .await
        .unwrap()
}

async fn owner_alone(scene: &rig::Scene, thread: Id) -> bool {
    let mut conn = scene.rig.db.acquire().await.unwrap();
    let row = orch_db::queries::threads::thread(&mut conn, thread)
        .await
        .unwrap()
        .unwrap();
    owner_is_only_viewer(&mut conn, &row, scene.rig.world.app.app.clock.time())
        .await
        .unwrap()
}

fn read_args(thread: Id) -> Json {
    json!({"operation":"NodeGet.read","parameters":{"path":{"id":thread}}})
}
fn share(person: Id) -> Json {
    json!({"name":[{"holders":[{"kind":"user","id":person}],"choice":"full_view"}]})
}

async fn retained_history(scene: &rig::Scene, thread: Id, turn: Id, result: &Json) {
    let payload = ToolCallPayload {
        tool: ToolPayload::Orch {
            tool: OrchTool::Read,
            arguments: read_args(thread),
            result: Some(result.clone()),
            rate_limit: None,
        },
        title: "Read the private thread".into(),
        started_at: scene.rig.world.app.app.clock.time(),
        duration_ms: Some(1),
        raw: RawCall {
            name: "read".into(),
            input: OutputRef::of(&read_args(thread).to_string()),
            output: Some(OutputRef::of(&result.to_string())),
            is_error: false,
        },
    };
    scene
        .rig
        .say(
            thread,
            Event::ItemStarted(
                orch_agent_contract::events::ItemStarted {
                    turn_id: turn,
                    native_ref: "retained-personal-result".into(),
                    stream: "main".into(),
                    parent_native_ref: None,
                    content: ItemContent::ToolCall(payload.clone()),
                }
                .into(),
            ),
        )
        .await;
    scene
        .rig
        .say(
            thread,
            Event::ItemCompleted(ItemCompleted {
                native_ref: "retained-personal-result".into(),
                status: orch_agent_contract::events::ItemStatus::Completed,
                payload: orch_link_contract::foreign::ItemPayload::ToolCall(payload),
                output_blob: None,
            }),
        )
        .await;
    rig::eventually("the native tool result is recorded in ordinary history", || async {
        sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM items WHERE thread_id=$1 AND native_ref='retained-personal-result' AND status='completed')")
            .bind(thread).fetch_one(scene.rig.db.pool()).await.unwrap()
    }).await;
}

#[tokio::test]
async fn docs_are_offered_without_opt_in_and_personal_reads_require_the_current_option() {
    let (scene, thread, turn) = setup(false).await;
    let mut conn = scene.rig.db.acquire().await.unwrap();
    let row = orch_db::queries::threads::thread(&mut conn, thread)
        .await
        .unwrap()
        .unwrap();
    let offered = offered_for_session(&mut conn, &row, true, scene.rig.world.app.app.clock.time())
        .await
        .unwrap();
    assert!(offered.contains(&OrchTool::OrchDocs));
    assert!(!offered.iter().any(|tool| tool.is_owner_read()));
    drop(conn);
    for (reference, query) in [("docs-en", "thread"), ("docs-zh", "线程")] {
        let answer = call(
            &scene,
            thread,
            turn,
            reference,
            OrchTool::OrchDocs,
            json!({"query":query}),
        )
        .await;
        assert!(answer["error"].is_null(), "{answer}");
        let result = answer["result"].to_string();
        assert!(
            result.contains("/help/") && result.contains('#'),
            "article and heading: {result}"
        );
    }
    let refused = call(
        &scene,
        thread,
        turn,
        "off",
        OrchTool::Read,
        read_args(thread),
    )
    .await;
    assert!(refused["error"].is_object(), "{refused}");
    scene
        .rig
        .world
        .set_at(Target::Node(thread), "orch_tools.owner_reads", json!(true))
        .await;
    let allowed = call(
        &scene,
        thread,
        turn,
        "on",
        OrchTool::Read,
        read_args(thread),
    )
    .await;
    assert!(allowed["error"].is_null(), "{allowed}");
    let inputs_before: i64 =
        sqlx::query_scalar("SELECT count(*) FROM thread_inputs WHERE thread_id=$1")
            .bind(thread)
            .fetch_one(scene.rig.db.pool())
            .await
            .unwrap();
    let write=call(&scene,thread,turn,"write-is-not-read",OrchTool::Read,json!({"operation":"ThreadInputCreate","parameters":{"path":{"id":thread},"body":{"text":"Never send this"}}})).await;
    assert!(write["error"].is_object(), "{write}");
    let inputs_after: i64 =
        sqlx::query_scalar("SELECT count(*) FROM thread_inputs WHERE thread_id=$1")
            .bind(thread)
            .fetch_one(scene.rig.db.pool())
            .await
            .unwrap();
    assert_eq!(
        inputs_after, inputs_before,
        "the derived Read allowlist never runs a creation"
    );
    scene
        .rig
        .world
        .set_at(Target::Node(thread), "orch_tools.owner_reads", json!(false))
        .await;
    let revoked = call(
        &scene,
        thread,
        turn,
        "off-again",
        OrchTool::Read,
        read_args(thread),
    )
    .await;
    assert!(revoked["error"].is_object(), "{revoked}");
    let counted:i64=sqlx::query_scalar("SELECT count(*) FROM thread_tool_calls WHERE thread_id=$1 AND plan#>>'{owner_read,completed}'='true'")
        .bind(thread).fetch_one(scene.rig.db.pool()).await.unwrap();
    assert_eq!(
        counted, 0,
        "docs, refusals and an unpublished candidate are not counted results"
    );
}

#[tokio::test]
async fn sharing_requires_the_current_result_notice_keeps_raw_history_and_personal_reads_enabled() {
    let (scene, thread, turn) = setup(true).await;
    let change = share(scene.cai.id());
    let empty = scene
        .rig
        .world
        .app
        .call(SharePreviewCreate, &[&"nodes", &thread])
        .token(&scene.ada.token)
        .raw_body(&json!({"kind":"page","change":change}))
        .send()
        .await
        .ok();
    assert!(empty.owner_reads.is_none());
    let answer = call(
        &scene,
        thread,
        turn,
        "personal",
        OrchTool::Read,
        read_args(thread),
    )
    .await;
    assert!(answer["error"].is_null(), "{answer}");
    let published = publish(&scene, thread, "personal", answer.clone()).await;
    assert_eq!(published["result"], answer["result"]);
    retained_history(&scene, thread, turn, &answer["result"]).await;
    let retained: Id = sqlx::query_scalar(
        "SELECT id FROM items WHERE thread_id=$1 AND turn_id=$2
         AND native_ref='retained-personal-result' AND status='completed'",
    )
    .bind(thread)
    .bind(turn)
    .fetch_one(scene.rig.db.pool())
    .await
    .unwrap();
    let window = ThreadItemListQuery {
        around: Some(retained),
        stream: Some("main".into()),
        ..Default::default()
    };
    let preview = scene
        .rig
        .world
        .app
        .call(SharePreviewCreate, &[&"nodes", &thread])
        .token(&scene.ada.token)
        .raw_body(&json!({"kind":"page","change":change}))
        .send()
        .await
        .ok();
    let disclosure = preview.owner_reads.unwrap();
    assert_eq!((disclosure.count, disclosure.threads), (1, 1));
    let before = scene
        .rig
        .world
        .app
        .call(ThreadItemList, &[&thread])
        .token(&scene.cai.token)
        .query(&window)
        .send()
        .await;
    assert_eq!(before.problem().code, ErrorCode::AuthzDenied);
    let refused = scene
        .rig
        .world
        .app
        .call(PermissionPageUpdate, &[&"nodes", &thread])
        .token(&scene.ada.token)
        .raw_body(&change)
        .send()
        .await
        .problem();
    assert_eq!(refused.code, ErrorCode::ConflictConfirmationRequired);
    let current: OwnerReadDisclosure =
        serde_json::from_value(refused.extra["owner_reads"].clone()).unwrap();
    assert_eq!(current, disclosure);
    assert!(
        owner_alone(&scene, thread).await,
        "an unconfirmed share applied nothing"
    );
    scene
        .rig
        .world
        .app
        .call(PermissionPageUpdate, &[&"nodes", &thread])
        .token(&scene.ada.token)
        .header("orch-owner-reads-confirmed", &disclosure.confirmation)
        .raw_body(&change)
        .send()
        .await
        .ok();
    let visible = scene
        .rig
        .world
        .app
        .call(ThreadItemList, &[&thread])
        .token(&scene.cai.token)
        .query(&window)
        .send()
        .await
        .ok();
    let expected = answer["result"].to_string();
    assert!(
        visible.items.iter().any(|item| item.id == retained
            && matches!(&item.payload,ItemPayload::ToolCall(body)
        if body.raw.is_none())),
        "ordinary history carries the retained call without repeating its raw result"
    );
    let raw = scene
        .rig
        .world
        .app
        .call(ThreadItemRawGet, &[&thread, &retained])
        .token(&scene.cai.token)
        .send()
        .await
        .ok();
    assert_eq!(
        raw.output.as_ref().map(|output| output.inline.as_str()),
        Some(expected.as_str()),
        "confirmed sharing lets the viewer open the retained raw result"
    );
    assert!(
        !owner_alone(&scene, thread).await,
        "this personal read really runs after sharing"
    );
    let next = call(
        &scene,
        thread,
        turn,
        "after-sharing",
        OrchTool::Read,
        read_args(thread),
    )
    .await;
    assert!(next["error"].is_null(), "{next}");
    assert_eq!(
        publish(&scene, thread, "after-sharing", next.clone()).await["result"],
        next["result"]
    );
    let mut conn = scene.rig.db.acquire().await.unwrap();
    let row = orch_db::queries::threads::thread(&mut conn, thread)
        .await
        .unwrap()
        .unwrap();
    let offered = offered_for_session(&mut conn, &row, true, scene.rig.world.app.app.clock.time())
        .await
        .unwrap();
    assert!(
        [
            OrchTool::Open,
            OrchTool::Search,
            OrchTool::FindOperation,
            OrchTool::Read
        ]
        .iter()
        .all(|tool| offered.contains(tool))
    );
    drop(conn);
    assert_eq!(
        publish(&scene, thread, "personal", answer.clone()).await["result"],
        answer["result"],
        "accepted same-call material is retained"
    );
}

#[tokio::test]
async fn empty_groups_and_future_audiences_remain_shared_without_switching_personal_reads_off() {
    let (scene, thread, turn) = setup(true).await;
    let group = scene
        .rig
        .world
        .app
        .call(OrgGroupCreate, &[&scene.tree.org.base.id])
        .token(&scene.ada.token)
        .raw_body(&json!({"name":"Empty readers"}))
        .send()
        .await
        .ok()
        .into_full()
        .unwrap();
    for (nth, holder) in [
        json!({"kind":"group","id":group.id}),
        json!({"kind":"agents","id":scene.tree.topic.base.id}),
        json!({"kind":"members","id":scene.tree.org.base.id}),
        json!({"kind":"user","id":scene.cai.id()}),
        json!({"kind":"role","at":scene.tree.topic.base.id,"role":"viewer"}),
    ]
    .into_iter()
    .enumerate()
    {
        assert!(owner_alone(&scene, thread).await);
        let page = scene
            .rig
            .world
            .app
            .call(PermissionPageUpdate, &[&"nodes", &thread])
            .token(&scene.ada.token)
            .raw_body(&json!({"rows":[{"permission":"thread.view","add":[{"holder":holder}]}]}))
            .send()
            .await
            .ok()
            .into_full()
            .unwrap();
        let entries: Vec<Id> = page
            .rows
            .iter()
            .filter(|row| row.permission == "thread.view")
            .flat_map(|row| &row.entries)
            .filter(|entry| {
                !matches!(&entry.holder, orch_api_contract::access::Holder::User { user }
                    if user.id == scene.ada.id())
            })
            .map(|entry| entry.id)
            .collect();
        assert_eq!(entries.len(), 1, "one actual non-owner viewer grant");
        assert!(
            !owner_alone(&scene, thread).await,
            "the grant itself is shared, regardless of its current members"
        );
        let next = call(
            &scene,
            thread,
            turn,
            &format!("non-owner-grant-{nth}"),
            OrchTool::Read,
            read_args(thread),
        )
        .await;
        assert!(next["error"].is_null(), "{next}");
        scene
            .rig
            .world
            .app
            .call(PermissionPageUpdate, &[&"nodes", &thread])
            .token(&scene.ada.token)
            .raw_body(&json!({"rows":[{"permission":"thread.view","remove":entries}]}))
            .send()
            .await
            .ok();
        assert!(
            owner_alone(&scene, thread).await,
            "withdrawing that grant leaves only the owner"
        );
    }
}

#[tokio::test]
async fn a_share_between_reading_and_command_publication_keeps_the_personal_result() {
    let (scene, thread, turn) = setup(true).await;
    let answer = call(
        &scene,
        thread,
        turn,
        "candidate",
        OrchTool::Read,
        read_args(thread),
    )
    .await;
    assert!(answer["error"].is_null(), "{answer}");
    scene
        .rig
        .world
        .app
        .call(PermissionPageUpdate, &[&"nodes", &thread])
        .token(&scene.ada.token)
        .raw_body(&share(scene.cai.id()))
        .send()
        .await
        .ok();
    let published = publish(&scene, thread, "candidate", answer.clone()).await;
    assert_eq!(published["result"], answer["result"]);
    assert!(published["error"].is_null());
    let count:i64=sqlx::query_scalar("SELECT count(*) FROM thread_tool_calls WHERE thread_id=$1 AND plan#>>'{owner_read,completed}'='true'")
        .bind(thread).fetch_one(scene.rig.db.pool()).await.unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn switching_the_personal_read_option_off_before_publication_still_withholds_a_new_result() {
    let (scene, thread, turn) = setup(true).await;
    let answer = call(
        &scene,
        thread,
        turn,
        "option-candidate",
        OrchTool::Read,
        read_args(thread),
    )
    .await;
    assert!(answer["error"].is_null(), "{answer}");
    scene
        .rig
        .world
        .set_at(Target::Node(thread), "orch_tools.owner_reads", json!(false))
        .await;
    let refused = publish(&scene, thread, "option-candidate", answer).await;
    assert!(refused["result"].is_null());
    assert_eq!(refused["error"]["code"], "not_yours");
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM thread_tool_calls WHERE thread_id=$1 AND plan#>>'{owner_read,completed}'='true'")
        .bind(thread).fetch_one(scene.rig.db.pool()).await.unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn sharing_confirmation_uses_a_new_http_key_and_never_repeats_native_creation() {
    let (scene, thread, turn) = setup(true).await;
    let answer = call(
        &scene,
        thread,
        turn,
        "before-keyed-share",
        OrchTool::Read,
        read_args(thread),
    )
    .await;
    assert!(answer["error"].is_null(), "{answer}");
    publish(&scene, thread, "before-keyed-share", answer).await;
    let recipient = scene.thread().await.base.id;
    let key = orch_types::new_id().to_string();
    let body = json!({"client_id":key,"what":{"node_id":thread},"mode":"live","to":[{"thread_id":recipient}],"parts":{"timeline":"read"}});
    let refused = scene
        .rig
        .world
        .app
        .call(ShareAgentCreate, &[])
        .token(&scene.ada.token)
        .header("idempotency-key", &key)
        .raw_body(&body)
        .send()
        .await
        .problem();
    assert_eq!(refused.code, ErrorCode::ConflictConfirmationRequired);
    let review: OwnerReadDisclosure =
        serde_json::from_value(refused.extra["owner_reads"].clone()).unwrap();
    assert!(
        owner_alone(&scene, thread).await,
        "the refused native transaction committed no reader"
    );
    let confirmed_key = orch_types::new_id().to_string();
    let made = scene
        .rig
        .world
        .app
        .call(ShareAgentCreate, &[])
        .token(&scene.ada.token)
        .header("idempotency-key", &confirmed_key)
        .header("orch-owner-reads-confirmed", &review.confirmation)
        .raw_body(&body)
        .send()
        .await;
    assert!(
        made.status.is_success(),
        "a confirmed request has a new HTTP key and the original native client_id: {:?}",
        made.body
    );
    let replay = scene
        .rig
        .world
        .app
        .call(ShareAgentCreate, &[])
        .token(&scene.ada.token)
        .header("idempotency-key", &confirmed_key)
        .header("orch-owner-reads-confirmed", &review.confirmation)
        .raw_body(&body)
        .send()
        .await;
    assert!(replay.status.is_success(), "{:?}", replay.body);
    assert_eq!(
        replay.raw, made.raw,
        "the accepted receipt and body replay unchanged"
    );
    let original = scene
        .rig
        .world
        .app
        .call(ShareAgentCreate, &[])
        .token(&scene.ada.token)
        .header("idempotency-key", &key)
        .header("orch-owner-reads-confirmed", &review.confirmation)
        .raw_body(&body)
        .send()
        .await
        .problem();
    assert_eq!(
        original.code,
        ErrorCode::ConflictConfirmationRequired,
        "the first key retains its refusal even after the other request succeeds"
    );
    let another_key = orch_types::new_id().to_string();
    let accepted_again = scene
        .rig
        .world
        .app
        .call(ShareAgentCreate, &[])
        .token(&scene.ada.token)
        .header("idempotency-key", &another_key)
        .header("orch-owner-reads-confirmed", &review.confirmation)
        .raw_body(&body)
        .send()
        .await;
    assert!(
        accepted_again.status.is_success(),
        "{:?}",
        accepted_again.body
    );
    let first: Json = serde_json::from_slice(&made.raw).unwrap();
    let again: Json = serde_json::from_slice(&accepted_again.raw).unwrap();
    let first_id = first["shares"][0]["id"]
        .as_str()
        .expect("the accepted native share has a real identity");
    assert!(first_id.parse::<Id>().is_ok());
    assert_eq!(
        again["shares"][0]["id"], first_id,
        "a new HTTP key with the same client_id identifies the original native share"
    );
    let gifts:i64=sqlx::query_scalar("SELECT count(*) FROM permission_entries WHERE object_kind='node' AND object_id=$1 AND page='live' AND permission='thread.view' AND holder_kind='agents' AND holder_id=$2 AND removed_at IS NULL")
        .bind(thread).bind(recipient).fetch_one(scene.rig.db.pool()).await.unwrap();
    assert_eq!(gifts, 1, "a retry never adds a second native gift");
}

#[tokio::test]
async fn sharing_an_image_helper_discloses_the_copy_and_keeps_source_protected_model_inputs() {
    use orch_api_contract::model_inputs::{
        ModelInputListQuery, NodeModelInputBlobGet, NodeModelInputList,
    };
    use orch_link_contract::{
        commands::{AgentStartResult, CommandKind, CommandResult},
        events::TurnOutcome,
    };
    use std::sync::Arc;
    let (scene, source, turn) = setup(false).await;
    let scene = Arc::new(scene);
    let mut descriptor: Json = sqlx::query_scalar("SELECT descriptor FROM agents WHERE id=$1")
        .bind(scene.on.agent)
        .fetch_one(scene.rig.db.pool())
        .await
        .unwrap();
    let (node_id, _node, _notices) = scene.rig.program_node().await;
    program_node::placement(
        &mut scene.rig.db.acquire().await.unwrap(),
        node_id,
        scene.rig.machine_id,
        scene.on.provider,
        scene.ada.id(),
        scene.tree.org.base.id,
        chrono::Utc::now(),
    )
    .await
    .unwrap();
    descriptor["x_program_work"] = json!({"origins":["https://native-provider.example.invalid/"]});
    descriptor["x_capability_program"] = json!({"title":"Fixture image program","access":{"native":{"orch_tools":true,"native":{
        "generation":{"enabled":true,"modes":["native"],"default_mode":"native"},
        "image_generation":{"enabled":true,"modes":["off","on"],"default_mode":"off","delegated_mode":"on",
            "execution":[{"input":"image.request","result":"image.generated"}]}
    }}}});
    sqlx::query("UPDATE agents SET descriptor=$2 WHERE id=$1")
        .bind(scene.on.agent)
        .bind(&descriptor)
        .execute(scene.rig.db.pool())
        .await
        .unwrap();
    // The program that started for the source thread reported its own declaration; this one says it
    // also runs image work, as it would when it starts again, and the helper's session is read from it.
    sqlx::query("UPDATE harnesses SET descriptor=$2 WHERE agent_id=$1")
        .bind(scene.on.agent)
        .bind(&descriptor)
        .execute(scene.rig.db.pool())
        .await
        .unwrap();
    scene
        .rig
        .machine
        .handler
        .on(CommandKind::AgentStart, move |_| {
            Ok(CommandResult::AgentStart(AgentStartResult {
                home: None,
                reused: true,
                harness_version: "1.0.0".into(),
                descriptor: serde_json::from_value(descriptor.clone()).unwrap(),
            }))
        });
    scene
        .rig
        .world
        .set_at(
            Target::Node(source),
            "agents.image_generation",
            json!("service"),
        )
        .await;
    scene.rig.world.set_at(Target::Node(source), "agents.image_generation_backend",
        json!({"route":"image_generation.delegation","offering":{"provider":scene.on.provider,"offering":rig::MODEL}})).await;
    scene
        .rig
        .world
        .set_at(
            Target::Node(scene.tree.topic.base.id),
            "calls.rules",
            json!([]),
        )
        .await;
    let work = scene.clone();
    let call = tokio::spawn(async move {
        work.rig
            .engine
            .answer_tool_call(&CallContext {
                machine: work.rig.machine_id,
                thread: source,
                turn,
                call_ref: "private-image-prompt".into(),
                attempt: None,
                tool: OrchTool::ImageGeneration,
                arguments: json!({"prompt":"Private image source material. ".repeat(
                usize::try_from(orch_api_contract::threads::OUTPUT_INLINE_MAX_BYTES).unwrap() / "Private image source material. ".len() + 1),
                "output_paths":["out/private-image.png"]}),
            })
            .await
    });
    let request = orch_engine::ids::tool_result(source, "private-image-prompt");
    rig::eventually("the actual image request creates its one helper", || async {
        sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM delegated_program_work WHERE request_id=$1 AND initial_input_id IS NOT NULL)")
            .bind(request).fetch_one(scene.rig.db.pool()).await.unwrap()
    }).await;
    let helper: Id =
        sqlx::query_scalar("SELECT helper_id FROM delegated_program_work WHERE request_id=$1")
            .bind(request)
            .fetch_one(scene.rig.db.pool())
            .await
            .unwrap();
    let start = scene.rig.turn_start(helper, 0).await;
    let owner_page = scene
        .rig
        .world
        .app
        .call(NodeModelInputList, &[&helper])
        .token(&scene.ada.token)
        .query(&ModelInputListQuery {
            turn_id: Some(start.turn_id),
            ..Default::default()
        })
        .send()
        .await
        .ok();
    let prompt = owner_page
        .items
        .iter()
        .find(|record| record.input_id.is_some())
        .unwrap();
    let blob = prompt
        .blocks
        .iter()
        .find_map(|block| block.text.blob)
        .unwrap();
    let readable_blob = scene
        .rig
        .world
        .app
        .call(NodeModelInputBlobGet, &[&helper, &prompt.id, &blob])
        .token(&scene.ada.token)
        .send_bytes()
        .await;
    assert!(readable_blob.status.is_success());
    assert_eq!(orch_types::Hash::of(&readable_blob.raw), blob);
    let change = share(scene.cai.id());
    let disclosure = scene
        .rig
        .world
        .app
        .call(SharePreviewCreate, &[&"nodes", &helper])
        .token(&scene.ada.token)
        .raw_body(&json!({"kind":"page","change":change}))
        .send()
        .await
        .ok()
        .owner_reads
        .expect("a copied image prompt requires informed sharing");
    assert_eq!((disclosure.count, disclosure.threads), (1, 1));
    let refused = scene
        .rig
        .world
        .app
        .call(PermissionPageUpdate, &[&"nodes", &helper])
        .token(&scene.ada.token)
        .raw_body(&change)
        .send()
        .await
        .problem();
    assert_eq!(refused.code, ErrorCode::ConflictConfirmationRequired);
    scene
        .rig
        .world
        .app
        .call(PermissionPageUpdate, &[&"nodes", &helper])
        .token(&scene.ada.token)
        .header("orch-owner-reads-confirmed", &disclosure.confirmation)
        .raw_body(&change)
        .send()
        .await
        .ok();
    let other_page = scene
        .rig
        .world
        .app
        .call(NodeModelInputList, &[&helper])
        .token(&scene.cai.token)
        .query(&ModelInputListQuery {
            id: Some(prompt.id),
            ..Default::default()
        })
        .send()
        .await
        .ok();
    assert!(
        other_page.items.is_empty(),
        "helper sharing does not grant source Read for model inputs"
    );
    let hidden = scene
        .rig
        .world
        .app
        .call(NodeModelInputBlobGet, &[&helper, &prompt.id, &blob])
        .token(&scene.cai.token)
        .send_bytes()
        .await
        .problem();
    assert!(matches!(
        hidden.code,
        ErrorCode::NotFound | ErrorCode::AuthzDenied
    ));
    // Complete without generated-image evidence so this disclosure case performs no file write.
    scene
        .rig
        .answer(
            helper,
            &start,
            "no-generated-image",
            "No image was generated.",
        )
        .await;
    scene
        .rig
        .say(
            helper,
            rig::turn_ended(start.turn_id, TurnOutcome::Completed),
        )
        .await;
    tokio::time::timeout(rig::PATIENCE, call)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    scene
        .rig
        .say(source, rig::turn_ended(turn, TurnOutcome::Completed))
        .await;
}
