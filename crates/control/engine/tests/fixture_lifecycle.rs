//! Fixture shutdown runs while the current-thread runtime can still release its owned work.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]

mod common;

use common::{PATIENCE, World, eventually};
use orch_engine::commands::{CommandsError, Outgoing};
use orch_link::commands::Progress;
use orch_link_contract::commands::{CommandKind, SerialKey, SessionClose, SessionResync};
use orch_types::new_id;

#[tokio::test(flavor = "current_thread")]
async fn successive_worlds_join_retired_appliers_and_release_all_engine_generations_before_removal()
{
    for _ in 0..3 {
        let world = World::new().await;
        let thread = world.thread("Owned fixture lifecycle").await;
        world
            .running_turn(thread, "One actual admitted input before shutdown")
            .await;
        world.restart_api().await;
        let application = world.pool.pool().clone();
        let database = world.db.pool.clone();
        tokio::time::timeout(PATIENCE, world.shutdown())
            .await
            .expect("fixture shutdown stays within the existing proof budget");
        assert!(application.is_closed());
        assert!(database.is_closed());
        assert_eq!(application.size(), 0);
        let issued = world.commands.kinds().len();
        let commands = world.commands.as_engine();
        let command = Outgoing::new(
            new_id(),
            world.machine_id,
            SerialKey::Thread(thread),
            &SessionClose { thread_id: thread },
        )
        .unwrap();
        assert!(matches!(
            commands.issue(command).await,
            Err(CommandsError::Stopping)
        ));
        assert_eq!(
            world.commands.kinds().len(),
            issued,
            "a retired fixture cannot send new work"
        );
        drop(commands);
        tokio::time::timeout(PATIENCE, world.shutdown())
            .await
            .expect("shutdown is idempotent");
        drop(world);
        assert!(
            matches!(application.acquire().await, Err(sqlx::Error::PoolClosed)),
            "the former application pool never reconnects to a removed database"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_held_observation_releases_its_process_owner_on_shutdown_without_waiting_out_its_command_deadline()
 {
    let world = World::new().await;
    let thread = world.thread("Held native observation").await;
    world.machine.handler.hold(CommandKind::SessionResync);
    let commands = world.commands.as_engine();
    let id = new_id();
    let command = Outgoing::new(
        id,
        world.machine_id,
        SerialKey::Thread(thread),
        &SessionResync { thread_id: thread },
    )
    .unwrap();
    let mut observing = tokio::spawn(async move { commands.observe(command).await });
    eventually(
        "the actual native observation is admitted before fixture shutdown",
        || {
            let admitted = world
                .machine
                .handler
                .executions()
                .iter()
                .any(|run| run.kind == CommandKind::SessionResync);
            async move { admitted }
        },
    )
    .await;
    // Keep one real engine-generation owner until the held native command has itself ended.
    // Stopping a fixture must release the observation waiter without cancelling/replaying that command.
    let generation = world.engine();
    let shutting = world.shutdown();
    tokio::pin!(shutting);
    tokio::time::timeout(PATIENCE, async {
        let result = tokio::select! {
            result = &mut observing => result.unwrap(),
            () = &mut shutting => panic!("shutdown cannot finish while an engine generation is retained"),
        };
        assert!(matches!(result, Err(CommandsError::Stopping)));
        assert!(!world.commands.native_progress(world.machine_id, id).unwrap().is_final(),
            "the native hold was not lifted to release the observation waiter");
        world.machine.handler.release();
        eventually("the original held native command is durably answered before link shutdown", || {
            let complete = matches!(world.commands.native_progress(world.machine_id, id), Some(Progress::Succeeded(_)));
            async move { complete }
        }).await;
        drop(generation);
        shutting.await;
    }).await.expect("the held process releases ownership within the unchanged proof budget");
    assert_eq!(
        world.machine.handler.runs_of(id),
        1,
        "shutdown neither replays nor cancels native work"
    );
    assert!(world.pool.pool().is_closed());
    assert!(world.db.pool.is_closed());
    assert_eq!(world.commands.issued_of("turn.interrupt"), 0);
}

#[tokio::test(flavor = "current_thread")]
async fn a_scripted_effect_can_finish_while_its_original_reply_stays_held_without_replaying_it() {
    use orch_engine::commands::Outcome;
    use orch_link_contract::commands::{CommandResult, NodeRuntimeStart, NodeRuntimeStartResult};
    use orch_link_contract::native_target::RuntimeSource;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let world = World::new().await;
    let node = world.add_machine("Reply boundary node", &["node"]).await;
    let effects = Arc::new(AtomicUsize::new(0));
    let completed = effects.clone();
    let source = RuntimeSource {
        incarnation: Some(new_id()),
    };
    node.machine
        .handler
        .on(CommandKind::NodeRuntimeStart, move |_| {
            completed.fetch_add(1, Ordering::SeqCst);
            Ok(CommandResult::NodeRuntimeStart(NodeRuntimeStartResult {
                source,
                reused: false,
            }))
        });
    node.machine
        .handler
        .hold_result(CommandKind::NodeRuntimeStart);
    let id = new_id();
    let commands = world.commands.as_engine();
    let runtime = new_id();
    commands
        .issue(
            Outgoing::new(
                id,
                node.id,
                SerialKey::Runtime(runtime),
                &NodeRuntimeStart {
                    runtime_id: runtime,
                },
            )
            .unwrap(),
        )
        .await
        .unwrap();
    eventually(
        "the scripted native effect really finished before its reply",
        || {
            let finished = effects.load(Ordering::SeqCst) == 1;
            async move { finished }
        },
    )
    .await;
    assert!(
        !world
            .commands
            .native_progress(node.id, id)
            .unwrap()
            .is_final(),
        "holding a reply must not hold the script before its actual effect"
    );
    node.machine
        .handler
        .release_kind(CommandKind::NodeRuntimeStart);
    let result = tokio::time::timeout(PATIENCE, commands.wait(id))
        .await
        .unwrap()
        .unwrap();
    let Outcome::Succeeded(result) = result else {
        panic!("the original native result is preserved");
    };
    assert_eq!(result["source"], serde_json::json!(source));
    assert_eq!(effects.load(Ordering::SeqCst), 1);
    assert_eq!(node.machine.handler.runs_of(id), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stopped_engine_does_not_hold_its_owner_for_what_is_left_of_the_pause_of_its_loops() {
    // The periods of a deployment, as the full-size history program runs with them, and a reaper pause longer than
    // the patience of a shutdown here (a deployment's is thirty seconds): a stop must not wait for the next look
    // of a loop that sleeps between two.
    let world = World::tuned(|config| {
        let deployed = orch_engine::config::EngineConfig::default();
        config.sweep_every = deployed.sweep_every;
        config.recheck_every = deployed.recheck_every;
        config.post_commit_grace = deployed.post_commit_grace;
        config.cap_check = deployed.cap_check;
        config.hosting.reaper_every = PATIENCE * 4;
    })
    .await;
    world
        .thread("A reaper pause longer than the patience")
        .await;
    tokio::time::timeout(PATIENCE * 2, world.shutdown())
        .await
        .expect("the engine's loops end with its stop, not with their pause");
}
