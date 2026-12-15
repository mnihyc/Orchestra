//! Before-state preparation precedes every turn and lease; watcher end facts name actual changes.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]

mod common;

use common::{World, queued};
use futures::StreamExt;
use orch_authz::Caller;
use orch_blob_contract::store::{BlobStore, stream_of};
use orch_blob_local::LocalBlobStore;
use orch_db::queries::{storage, threads};
use orch_engine::manifest::{self, Entry, EntryKind, Header, Written};
use orch_link_contract::commands::{Command, CommandKind, CommandResult};
use orch_link_contract::events::{Event, TurnCompleted, TurnOutcome};
use orch_link_contract::source::{FsRecordResult, RecordState, WorkspaceObserveResult};
use orch_types::{Hash, Time};
use serde_json::json;
use std::sync::Arc;

fn fallback() -> FsRecordResult {
    FsRecordResult {
        indexing: None,

        state: RecordState::Unavailable,
        tree_ref: None,
        repository_head: None,
        manifest_blob: None,
        files: 0,
        bytes: 0,
        expires_at: None,
        reason: Some("not_ready".to_owned()),
    }
}

#[tokio::test]
async fn an_end_without_retained_metadata_finishes_with_one_native_observation() {
    let world = World::new().await;
    let thread = world.thread("An end with observed paths only").await;
    world
        .machine
        .handler
        .on(CommandKind::WorkspaceObserve, |_| {
            Ok(CommandResult::WorkspaceObserve(WorkspaceObserveResult {
                end_patch_blob: None,
                end_manifest_blob: None,
                changed_paths: Some(Vec::new()),
                changed_paths_complete: false,
            }))
        });
    world
        .engine()
        .submit_input(
            &Caller::session(world.ada),
            thread,
            queued("Observe this turn"),
        )
        .await
        .unwrap();
    let turn = world.run_turn(thread, 0, "Done").await;
    world.wait_followed_up(thread).await;
    assert_eq!(world.commands.issued_of("workspace.observe"), 1);
    assert_eq!(
        world
            .scalar::<Option<bool>>(
                "SELECT files_changed_complete FROM turns WHERE id=$1",
                turn.turn_id
            )
            .await,
        Some(false),
        "settling an empty observed journal does not claim complete coverage"
    );
    world.shutdown().await;
}

#[tokio::test]
async fn a_file_invalidation_skipped_by_a_busy_thread_finishes_without_another_commit() {
    let world = World::new().await;
    let thread = world.thread("An invalidation owed after a lock").await;
    world
        .engine()
        .submit_input(
            &Caller::session(world.ada),
            thread,
            queued("Finish before the lock"),
        )
        .await
        .unwrap();
    let turn = world.run_turn(thread, 0, "Done").await;
    world.wait_followed_up(thread).await;
    let mut held = world.pool.begin().await.unwrap();
    threads::lock(&mut held, thread).await.unwrap().unwrap();
    sqlx::query("UPDATE turns SET files_work_pending=true WHERE id=$1")
        .bind(turn.turn_id)
        .execute(world.pool.pool())
        .await
        .unwrap();
    // An unrelated explicit read tries the durable invalidation but has no thread of its own to write.
    world
        .engine()
        .begin_git_read(
            world.environment,
            "another-directory",
            orch_types::new_id(),
            Time::new(world.clock.now()),
        )
        .await
        .unwrap();
    assert!(
        world
            .scalar::<bool>(
                "SELECT files_work_pending FROM turns WHERE id=$1",
                turn.turn_id
            )
            .await
    );
    held.rollback().await.unwrap();
    common::eventually(
        "the skipped invalidation is retried while the thread stays idle",
        || async {
            !world
                .scalar::<bool>(
                    "SELECT files_work_pending FROM turns WHERE id=$1",
                    turn.turn_id,
                )
                .await
        },
    )
    .await;
    world.shutdown().await;
}

#[tokio::test]
async fn an_older_watch_report_cannot_erase_a_newer_explicit_git_read_reservation() {
    let world = World::new().await;
    let thread = world.thread("A delayed watch").await;
    let mut conn = world.pool.acquire().await.unwrap();
    let row = threads::thread(&mut conn, thread).await.unwrap().unwrap();
    drop(conn);
    let environment = row.environment_id.unwrap();
    let directory = row.workspace_dir;
    let at = Time::new(world.clock.now());
    let clear = orch_api_contract::workspace::GitStatus {
        available: true,
        reason: None,
        repository_dir: Some(directory.clone()),
        status_hash: None,
        remotes: Vec::new(),
        upstream: Some("origin/work".into()),
        branch: Some("work".into()),
        head: Some("kept".into()),
        ahead: Some(0),
        behind: Some(0),
        changes: Vec::new(),
    };
    world
        .engine()
        .remember_git_report(environment, &directory, at, &clear)
        .await
        .unwrap();
    let request = orch_types::new_id();
    let fresh_at = Time::new(at.get() + chrono::Duration::seconds(2));
    world
        .engine()
        .begin_git_read(environment, &directory, request, fresh_at)
        .await
        .unwrap();
    world
        .engine()
        .remember_git_report(
            environment,
            &directory,
            Time::new(at.get() + chrono::Duration::seconds(1)),
            &clear,
        )
        .await
        .unwrap();
    let mut changed = clear;
    changed
        .changes
        .push(orch_api_contract::workspace::GitChange {
            path: "code".into(),
            index: ".".into(),
            worktree: "M".into(),
        });
    world
        .engine()
        .finish_git_read(environment, &directory, request, fresh_at, &changed)
        .await
        .unwrap();
    let work = world.sync(thread).await.thread.work.unwrap();
    assert_eq!(work.as_of, fresh_at);
    assert_eq!(work.uncommitted, Some(true));
    assert_eq!(work.changed_files, Some(1));
    world.shutdown().await;
}

#[tokio::test]
async fn the_latest_requested_status_wins_with_a_held_clock_and_intervening_changes_stay_stale() {
    let world = World::new().await;
    let thread = world.thread("Requested work").await;
    let mut conn = world.pool.acquire().await.unwrap();
    let row = threads::thread(&mut conn, thread).await.unwrap().unwrap();
    drop(conn);
    let environment = row.environment_id.unwrap();
    let directory = row.workspace_dir;
    let older = orch_types::new_id();
    let newer = orch_types::new_id();
    let at = Time::new(world.clock.now());
    let clear = orch_api_contract::workspace::GitStatus {
        available: true,
        reason: None,
        repository_dir: Some(directory.clone()),
        status_hash: None,
        remotes: Vec::new(),
        upstream: Some("origin/work".into()),
        branch: Some("work".into()),
        head: Some("kept".into()),
        ahead: Some(0),
        behind: Some(0),
        changes: Vec::new(),
    };
    let mut changed = clear.clone();
    changed
        .changes
        .push(orch_api_contract::workspace::GitChange {
            path: "code".into(),
            index: ".".into(),
            worktree: "M".into(),
        });
    world
        .engine()
        .begin_git_read(environment, &directory, older, at)
        .await
        .unwrap();
    world
        .engine()
        .begin_git_read(environment, &directory, newer, at)
        .await
        .unwrap();
    world
        .engine()
        .finish_git_read(environment, &directory, newer, at, &changed)
        .await
        .unwrap();
    world
        .engine()
        .finish_git_read(environment, &directory, older, at, &clear)
        .await
        .unwrap();
    let work = world.sync(thread).await.thread.work.unwrap();
    assert_eq!(work.uncommitted, Some(true));
    assert_eq!(work.changed_files, Some(1));
    assert_eq!(work.as_of, at);
    let request = orch_types::new_id();
    world
        .engine()
        .begin_git_read(environment, &directory, request, at)
        .await
        .unwrap();
    let mut tx = world.pool.begin().await.unwrap();
    let mut unit = orch_engine::unit::Unit::new(&mut tx, world.clock.now());
    let seq = unit.stamp(thread).await.unwrap();
    orch_db::queries::source::stale_work(&mut *unit.conn, thread, world.clock.now(), seq)
        .await
        .unwrap();
    unit.finish().await.unwrap();
    tx.commit().await.unwrap();
    world
        .engine()
        .finish_git_read(environment, &directory, request, at, &clear)
        .await
        .unwrap();
    let work = world.sync(thread).await.thread.work.unwrap();
    assert!(work.stale);
    assert_eq!(work.reason.as_deref(), Some("files_changed"));
    assert!(
        !serde_json::to_string(&work).unwrap().contains("_requested"),
        "private ordering never appears in a thread's facts"
    );
    let request = orch_types::new_id();
    world
        .engine()
        .begin_git_read(environment, &directory, request, at)
        .await
        .unwrap();
    let mut tx = world.pool.begin().await.unwrap();
    let mut unit = orch_engine::unit::Unit::new(&mut tx, world.clock.now());
    let seq = unit.stamp(thread).await.unwrap();
    orch_db::queries::source::stale_work_reason(
        &mut *unit.conn,
        thread,
        world.clock.now(),
        seq,
        "coverage_unknown",
    )
    .await
    .unwrap();
    unit.finish().await.unwrap();
    tx.commit().await.unwrap();
    world
        .engine()
        .finish_git_read(environment, &directory, request, at, &clear)
        .await
        .unwrap();
    let work = world.sync(thread).await.thread.work.unwrap();
    assert!(work.stale);
    assert_eq!(work.reason.as_deref(), Some("coverage_unknown"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_recording_creates_no_turn_or_lease_and_unknown_coverage_is_explained() {
    let world = World::new().await;
    world.machine.handler.on(CommandKind::FsRecord, |_| {
        Ok(CommandResult::FsRecord(fallback()))
    });
    world.machine.handler.hold(CommandKind::FsRecord);
    let thread = world.thread("Before files").await;
    let sent = world
        .engine()
        .submit_input(
            &Caller::session(world.ada),
            thread,
            queued("Keep this input"),
        )
        .await
        .unwrap();
    world.wait_began(CommandKind::FsRecord, 1).await;
    assert_eq!(
        world
            .count("SELECT count(*) FROM turns WHERE thread_id = $1", thread)
            .await,
        0
    );
    assert_eq!(
        world
            .count("SELECT count(*) FROM leases WHERE thread_id = $1", thread)
            .await,
        0
    );
    assert_eq!(world.input_state(sent.input.id).await.0, "pending");
    assert_eq!(world.began(CommandKind::SessionOpen), 0);
    world.machine.handler.release();
    let start = world.turn_start(thread, 0).await;
    let mut conn = world.pool.acquire().await.unwrap();
    let turn = threads::turn(&mut conn, start.turn_id)
        .await
        .unwrap()
        .unwrap();
    let before = storage::snapshot(&mut conn, turn.before_snapshot_id.unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(before.state, "unavailable");
    assert_eq!(before.unavailable_reason.as_deref(), Some("not_ready"));
    assert!(before.manifest_blob.is_none() && before.tree_ref.is_none());
    assert_eq!(before.storage, "environment");
    assert_eq!(common::words_after_where(&start.text), "Keep this input");
    let ran = world.machine.handler.executions();
    assert!(
        ran.iter()
            .position(|run| run.kind == CommandKind::FsRecord)
            .unwrap()
            < ran
                .iter()
                .position(|run| run.kind == CommandKind::SessionOpen)
                .unwrap()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancelled_recording_keeps_its_cancellation_reason_instead_of_a_store_failure() {
    let world = World::new().await;
    world.machine.handler.on(CommandKind::FsRecord, |_| {
        Ok(CommandResult::FsRecord(fallback()))
    });
    world.machine.handler.hold(CommandKind::FsRecord);
    let thread = world.thread("Cancelled recording").await;
    world
        .engine()
        .submit_input(
            &Caller::session(world.ada),
            thread,
            queued("Keep the reason"),
        )
        .await
        .unwrap();
    world.wait_began(CommandKind::FsRecord, 1).await;
    let command = world
        .machine
        .handler
        .executions()
        .into_iter()
        .find(|run| run.kind == CommandKind::FsRecord)
        .unwrap()
        .id;
    sqlx::query("WITH held AS (UPDATE threads SET queue_held = true WHERE node_id = $1 RETURNING node_id)
        UPDATE thread_inputs SET queue_held = true WHERE thread_id IN (SELECT node_id FROM held) AND state = 'pending'")
        .bind(thread)
        .execute(world.pool.pool())
        .await
        .unwrap();
    assert!(world.commands.as_engine().cancel(command).await.unwrap());
    common::eventually("the cancelled preparation keeps its reason", || async {
        world.scalar::<Option<String>>("SELECT unavailable_reason FROM snapshots WHERE thread_id = $1 ORDER BY created_at DESC, id DESC LIMIT 1", thread).await.as_deref() == Some("cancelled")
    }).await;
    assert_eq!(
        world
            .count("SELECT count(*) FROM turns WHERE thread_id = $1", thread)
            .await,
        0
    );
    world.machine.handler.release();
    let mut tx = world.pool.begin().await.unwrap();
    let principal = orch_authz::Principal::load(
        &mut tx,
        Caller::session(world.ada),
        Time::new(world.clock.now()),
    )
    .await
    .unwrap();
    let revision = threads::lock(&mut tx, thread)
        .await
        .unwrap()
        .unwrap()
        .queue_revision;
    world
        .engine()
        .resume_queue_guarded(tx, principal, thread, revision)
        .await
        .unwrap();
    let start = world.turn_start(thread, 0).await;
    let mut conn = world.pool.acquire().await.unwrap();
    let turn = threads::turn(&mut conn, start.turn_id)
        .await
        .unwrap()
        .unwrap();
    let before = storage::snapshot(&mut conn, turn.before_snapshot_id.unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(before.unavailable_reason.as_deref(), Some("not_ready"));
    assert_eq!(
        world.began(CommandKind::FsRecord),
        2,
        "resuming the same input asks once with a fresh immutable identity"
    );
    assert_eq!(
        world
            .count(
                "SELECT count(*) FROM thread_inputs WHERE thread_id = $1",
                thread
            )
            .await,
        1
    );
    let cancelled: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM snapshots WHERE thread_id = $1 AND unavailable_reason = 'cancelled'",
    )
    .bind(thread)
    .fetch_one(&mut *conn)
    .await
    .unwrap();
    assert_eq!(cancelled, 1, "the original cancellation remains explained");
    assert!(before.manifest_blob.is_none() && before.tree_ref.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_first_turn_uses_a_short_default_wait_while_its_directory_is_still_being_recorded() {
    use orch_settings_contract::registry::{self, keys};
    let wait = registry::get(keys::WORKSPACE_RECORD_WAIT_SECS)
        .unwrap()
        .default_value()
        .unwrap();
    assert_eq!(
        wait.as_i64(),
        Some(5),
        "the shipped first turn never owes half a minute to a baseline"
    );
    let world = World::new().await;
    world.machine.handler.hold(CommandKind::FsRecord);
    let thread = world.thread("Working before the baseline").await;
    world
        .engine()
        .submit_input(
            &Caller::session(world.ada),
            thread,
            queued("Start while it records"),
        )
        .await
        .unwrap();
    world.wait_began(CommandKind::FsRecord, 1).await;
    assert_eq!(
        world.commands.issued_bodies("fs.record")[0].1["wait_for_indexing"],
        false,
        "the shipped turn starts immediately while initial indexing is in progress"
    );
    let start = world.turn_start(thread, 0).await;
    let mut conn = world.pool.acquire().await.unwrap();
    let turn = threads::turn(&mut conn, start.turn_id)
        .await
        .unwrap()
        .unwrap();
    let before = storage::snapshot(&mut conn, turn.before_snapshot_id.unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(before.state, "unavailable");
    assert!(
        matches!(
            before.unavailable_reason.as_deref(),
            Some("timeout" | "not_ready")
        ),
        "{before:?}"
    );
    assert_eq!(
        world.began(CommandKind::FsRecord),
        1,
        "the turn never re-walks or retries the directory"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn choosing_a_recording_wait_also_waits_for_initial_indexing() {
    let world = World::new().await;
    world
        .set(
            world.root,
            orch_settings_contract::registry::keys::WORKSPACE_RECORD_WAIT_SECS,
            json!(5),
        )
        .await;
    world.machine.handler.on(CommandKind::FsRecord, |command| {
        let Command::FsRecord(request) = command else {
            panic!("unexpected command")
        };
        assert!(
            request.wait_for_indexing,
            "an explicit wait is honored even at the shipped numeric value"
        );
        Ok(CommandResult::FsRecord(fallback()))
    });
    let thread = world.thread("Wait for the whole point").await;
    world
        .engine()
        .submit_input(
            &Caller::session(world.ada),
            thread,
            queued("Keep whole files"),
        )
        .await
        .unwrap();
    world.turn_start(thread, 0).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_turn_whose_files_were_not_recorded_is_stored_as_not_complete_with_the_reason() {
    let world = World::new().await;
    world.machine.handler.on(CommandKind::FsRecord, |_| {
        Ok(CommandResult::FsRecord(FsRecordResult {
            reason: Some("recorded_over:250000".to_owned()),
            ..fallback()
        }))
    });
    // The machine could say nothing of what the turn changed: no list, no whole end.
    world
        .machine
        .handler
        .on(CommandKind::WorkspaceObserve, |_| {
            Ok(CommandResult::WorkspaceObserve(WorkspaceObserveResult {
                end_patch_blob: None,
                end_manifest_blob: None,
                changed_paths: None,
                changed_paths_complete: false,
            }))
        });
    let thread = world.thread("Files that were not recorded").await;
    world
        .engine()
        .submit_input(&Caller::session(world.ada), thread, queued("Write files"))
        .await
        .unwrap();
    let turn = world.run_turn(thread, 0, "Done").await;
    world.wait_followed_up(thread).await;
    assert_eq!(
        world
            .scalar::<Option<bool>>(
                "SELECT files_changed_complete FROM turns WHERE id=$1",
                turn.turn_id
            )
            .await,
        Some(false),
        "a turn nobody recorded is not stored as one without changes"
    );
    assert_eq!(
        world
            .scalar::<Option<String>>(
                "SELECT recording_notice FROM turns WHERE id=$1",
                turn.turn_id
            )
            .await
            .as_deref(),
        Some("recorded_over:250000")
    );
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_turn_that_starts_during_indexing_keeps_the_progress_that_explains_its_restore_point() {
    let world = World::new().await;
    world.machine.handler.on(CommandKind::FsRecord, |_| {
        Ok(CommandResult::FsRecord(FsRecordResult {
            reason: Some("indexing".to_owned()),
            indexing: Some(orch_link_contract::events::IndexingProgress {
                done: 80_000,
                total: 200_000,
            }),
            ..fallback()
        }))
    });
    let thread = world.thread("Start during indexing").await;
    world
        .engine()
        .submit_input(&Caller::session(world.ada), thread, queued("Start now"))
        .await
        .unwrap();
    let start = world.turn_start(thread, 0).await;
    let mut conn = world.pool.acquire().await.unwrap();
    let row = threads::turn(&mut conn, start.turn_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.recording_notice.as_deref(), Some("indexing"));
    assert_eq!(
        row.recording_indexing,
        Some(json!({ "done": 80_000, "total": 200_000 }))
    );
}

#[tokio::test]
async fn a_recording_that_expires_before_its_answer_is_kept_as_an_expired_fallback_without_recapture()
-> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let world = World::new().await;
    let expires = Time::new(world.clock.now() - chrono::Duration::seconds(1));
    world.machine.handler.on(CommandKind::FsRecord, move |_| {
        Ok(CommandResult::FsRecord(FsRecordResult {
            indexing: None,

            state: RecordState::Complete,
            tree_ref: Some("synthetic-original-tree".to_owned()),
            repository_head: None,
            manifest_blob: Some(Hash::of(b"expired original manifest")),
            files: 1,
            bytes: 8,
            expires_at: Some(expires),
            reason: None,
        }))
    });
    let thread = world.thread("Expired recording").await;
    world
        .engine()
        .submit_input(
            &Caller::session(world.ada),
            thread,
            queued("Run with the explained fallback"),
        )
        .await?;
    let start = world.turn_start(thread, 0).await;
    let mut conn = world.pool.acquire().await?;
    let turn = threads::turn(&mut conn, start.turn_id)
        .await?
        .ok_or("turn absent")?;
    let before = storage::snapshot(
        &mut conn,
        turn.before_snapshot_id.ok_or("before-state absent")?,
    )
    .await?
    .ok_or("snapshot absent")?;
    assert_eq!(before.state, "unavailable");
    assert_eq!(before.unavailable_reason.as_deref(), Some("expired"));
    assert!(before.manifest_blob.is_none() && before.tree_ref.is_none());
    assert_eq!(world.began(CommandKind::FsRecord), 1);
    Ok(())
}

fn file(path: &str, content: &[u8]) -> Entry {
    Entry {
        path: path.to_owned(),
        kind: EntryKind::File,
        size: content.len() as i64,
        mtime_ns: 0,
        mode: 0o644,
        hash: Some(Hash::of(content)),
        link: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pending_or_failed_source_retains_the_first_input_until_explicit_preparation_succeeds() {
    use orch_api_contract::source::{SourceInfo, SourceKind, SourceState};
    for state in [SourceState::Pending, SourceState::Failed] {
        let world = World::new().await;
        let thread = world.thread("Source waits").await;
        let directory: String = world
            .scalar(
                "SELECT workspace_dir FROM threads WHERE node_id = $1",
                thread,
            )
            .await;
        let source = SourceInfo {
            kind: SourceKind::Repository,
            directory,
            repository_url: Some("https://example.test/team/repo.git".to_owned()),
            branch: Some("work".to_owned()),
            head: None,
            state,
            job: None,
            reason: Some("authentication_failed".to_owned()),
        };
        sqlx::query("UPDATE threads SET source = $2 WHERE node_id = $1")
            .bind(thread)
            .bind(serde_json::to_value(&source).unwrap())
            .execute(world.pool.pool())
            .await
            .unwrap();
        let sent = world
            .engine()
            .submit_input(
                &Caller::session(world.ada),
                thread,
                queued("Retain these words"),
            )
            .await
            .unwrap();
        if state == SourceState::Failed {
            world.wait_blocked(thread, "source_failed").await;
            let detail: Option<String> = world
                .scalar(
                    "SELECT blocked_detail FROM threads WHERE node_id=$1",
                    thread,
                )
                .await;
            assert_eq!(
                detail.as_deref(),
                Some("Source preparation failed. Choose Prepare again to retry.")
            );
            assert!(!detail.unwrap().contains("authentication_failed"));
            world.engine().wake(thread);
            let outcome = world.engine().preflight(thread).await.unwrap();
            assert!(
                matches!(outcome, orch_engine::preflight::Outcome::Blocked(_)),
                "a failed source does not restart on an unrelated wake"
            );
        } else {
            world.wait_state(thread, "starting").await;
        }
        assert_eq!(
            world
                .count("SELECT count(*) FROM turns WHERE thread_id = $1", thread)
                .await,
            0
        );
        assert_eq!(world.began(CommandKind::FsRecord), 0);
        assert_eq!(world.began(CommandKind::SessionOpen), 0);
        let ready = SourceInfo {
            state: SourceState::Ready,
            reason: None,
            ..source
        };
        sqlx::query("UPDATE threads SET source = $2 WHERE node_id = $1")
            .bind(thread)
            .bind(serde_json::to_value(ready).unwrap())
            .execute(world.pool.pool())
            .await
            .unwrap();
        world.machine.handler.on(CommandKind::FsRecord, |_| {
            Ok(CommandResult::FsRecord(fallback()))
        });
        world.engine().wake(thread);
        let start = world.turn_start(thread, 0).await;
        assert_eq!(common::words_after_where(&start.text), "Retain these words");
        let input: orch_types::Id = world
            .scalar("SELECT input_id FROM turns WHERE id = $1", start.turn_id)
            .await;
        assert_eq!(input, sent.input.id);
        assert_eq!(
            world
                .count(
                    "SELECT count(*) FROM thread_inputs WHERE thread_id = $1",
                    thread
                )
                .await,
            1
        );
    }
}

async fn keep(store: &LocalBlobStore, written: &Written) {
    store
        .put(
            &written.hash,
            Some(written.bytes.len() as i64),
            stream_of(vec![bytes::Bytes::copy_from_slice(&written.bytes)]),
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn terminal_export_pins_are_recovered_once_and_an_independent_content_pin_remains() {
    use orch_db::queries::jobs;
    let world = World::new().await;
    let thread = world.thread("Kept content").await;
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(
        LocalBlobStore::open(directory.path().join("content"))
            .await
            .unwrap(),
    );
    world.engine().attach_blobs(store.clone());
    let bytes = bytes::Bytes::from_static(b"retained raw binary\0\xff");
    let hash = Hash::of(&bytes);
    store
        .put(
            &hash,
            Some(bytes.len() as i64),
            stream_of(vec![bytes.clone()]),
        )
        .await
        .unwrap();
    let mut tx = world.pool.begin().await.unwrap();
    storage::register_blob(&mut tx, &hash, bytes.len() as i64, world.clock.now())
        .await
        .unwrap();
    storage::pin_blobs(&mut tx, &[hash]).await.unwrap(); // another retained association
    storage::pin_blobs(&mut tx, &[hash]).await.unwrap(); // this export's temporary association
    let progress = serde_json::to_value(orch_engine::jobs::runner::initial_progress(
        &orch_engine::jobs::source::PHASES,
    ))
    .unwrap();
    let row = jobs::insert(
        &mut tx,
        &jobs::NewJob {
            id: orch_types::new_id(),
            kind: orch_engine::jobs::fork::KIND,
            node_id: Some(thread),
            environment_id: Some(world.environment),
            provider_id: None,
            plan: &json!({ "fork_file_pins": [hash] }),
            progress: &progress,
            created_by: Some(world.ada),
        },
        world.clock.now(),
    )
    .await
    .unwrap();
    jobs::finish(
        &mut tx,
        row.id,
        "failed",
        &progress,
        None,
        None,
        world.clock.now(),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    // A startup sweep may already own the lease. An explicit call is then a no-op;
    // the durable receipt, not the number of calls, says that recovery completed.
    common::eventually("the terminal export's pin release is committed", || async {
        world.engine().run_retention().await.unwrap();
        let mut conn = world.pool.acquire().await.unwrap();
        jobs::job(&mut conn, row.id).await.unwrap().unwrap().plan["fork_file_pins_released"] == true
    })
    .await;
    world.engine().run_retention().await.unwrap();
    let mut conn = world.pool.acquire().await.unwrap();
    let count: i32 = sqlx::query_scalar("SELECT pin_count FROM blobs WHERE hash = $1")
        .bind(hash.as_bytes().as_slice())
        .fetch_one(&mut *conn)
        .await
        .unwrap();
    assert_eq!(
        count, 1,
        "only the terminal export's temporary pin is released"
    );
    let receipt = jobs::job(&mut conn, row.id).await.unwrap().unwrap();
    assert_eq!(receipt.plan["fork_file_pins_released"], true);
    let read = store.get(&hash, None).await.unwrap();
    let kept = read
        .body
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .flat_map(Result::unwrap)
        .collect::<Vec<_>>();
    assert_eq!(
        kept,
        bytes.as_ref(),
        "the remaining association still reads its original bytes"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failure_attention_uses_acceptance_order_even_when_clock_and_later_row_updates_match() {
    use orch_api_contract::source::{SourceInfo, SourceKind, SourceState};
    // The wall clock is held, so that the new input is made at the very moment the turn ended.
    let world = World::with_clock(Arc::new(orch_testkit::clock::manual())).await;
    world.machine.handler.on(CommandKind::FsRecord, |_| {
        Ok(CommandResult::FsRecord(fallback()))
    });
    let thread = world.thread("Failure attention").await;
    let sent = world
        .engine()
        .submit_input(
            &Caller::session(world.ada),
            thread,
            queued("Original words"),
        )
        .await
        .unwrap();
    let start = world.turn_start(thread, 0).await;
    world
        .say(
            thread,
            Event::TurnCompleted(TurnCompleted {
                turn_id: start.turn_id,
                status: TurnOutcome::Failed,
                error: None,
            }),
        )
        .await;
    world.wait_turn(start.turn_id, "failed").await;
    assert!(world.sync(thread).await.thread.attention.failed);

    // These are real thread stamps, but they describe an older input edit and a late
    // turn update. Neither is a newly accepted input, even at this held clock.
    let mut tx = world.pool.begin().await.unwrap();
    let mut unit = orch_engine::unit::Unit::new(&mut tx, world.clock.now());
    let edited = unit.stamp(thread).await.unwrap();
    sqlx::query("UPDATE thread_inputs SET seq_updated = $2 WHERE id = $1")
        .bind(sent.input.id)
        .bind(edited)
        .execute(&mut *unit.conn)
        .await
        .unwrap();
    let late = unit.stamp(thread).await.unwrap();
    sqlx::query("UPDATE turns SET seq_updated = $2 WHERE id = $1")
        .bind(start.turn_id)
        .bind(late)
        .execute(&mut *unit.conn)
        .await
        .unwrap();
    let row = threads::thread(&mut *unit.conn, thread)
        .await
        .unwrap()
        .unwrap();
    let source = SourceInfo {
        kind: SourceKind::Repository,
        directory: row.workspace_dir,
        repository_url: Some("https://example.test/team/repo.git".to_owned()),
        branch: None,
        head: None,
        state: SourceState::Pending,
        job: None,
        reason: None,
    };
    let seq = unit.stamp(thread).await.unwrap();
    sqlx::query("UPDATE threads SET source = $2, seq_state = $3 WHERE node_id = $1")
        .bind(thread)
        .bind(serde_json::to_value(source).unwrap())
        .bind(seq)
        .execute(&mut *unit.conn)
        .await
        .unwrap();
    unit.finish().await.unwrap();
    tx.commit().await.unwrap();
    assert!(
        world.sync(thread).await.thread.attention.failed,
        "an old edit did not answer the failure"
    );

    let newer = world
        .engine()
        .submit_input(
            &Caller::session(world.ada),
            thread,
            queued("A new response"),
        )
        .await
        .unwrap();
    let same_time: bool = sqlx::query_scalar("SELECT i.created_at = t.completed_at FROM thread_inputs i JOIN turns t ON t.id = $2 WHERE i.id = $1")
        .bind(newer.input.id).bind(start.turn_id).fetch_one(world.pool.pool()).await.unwrap();
    assert!(
        same_time,
        "the regression deliberately holds the wall clock"
    );
    assert_eq!(
        world
            .count("SELECT count(*) FROM turns WHERE thread_id = $1", thread)
            .await,
        1,
        "the new response still waits for source, so another turn did not clear the flag"
    );
    assert!(
        !world.sync(thread).await.thread.attention.failed,
        "a newly accepted input clears the old failure independently of its hold"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_successful_empty_recording_survives_store_validation_and_is_kept_for_the_turn() {
    let world = World::new().await;
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(LocalBlobStore::open(directory.path()).await.unwrap());
    world.engine().attach_blobs(store.clone());
    let thread = world.thread("An empty before-state is complete").await;
    let (root, relative, generation): (String, String, i32) = sqlx::query_as(
        "SELECT e.workspace_root,t.workspace_dir,e.generation FROM threads t JOIN environments e ON e.id=t.environment_id WHERE t.node_id=$1")
        .bind(thread).fetch_one(world.pool.pool()).await.unwrap();
    let before = manifest::build(
        &Header {
            v: manifest::MANIFEST_VERSION,
            root: orch_engine::sessions::absolute_directory(&root, &relative),
            generated_at: Time::new(world.clock.now()),
            generation: i64::from(generation),
            case_sensitive: true,
        },
        Vec::new(),
    )
    .unwrap();
    keep(&store, &before).await;
    let hash = before.hash;
    let expires = Time::new(world.clock.now() + chrono::Duration::days(7));
    world.machine.handler.on(CommandKind::FsRecord, move |_| {
        Ok(CommandResult::FsRecord(FsRecordResult {
            indexing: None,

            state: RecordState::Complete,
            tree_ref: Some("4b825dc642cb6eb9a060e54bf8d69288fbee4904".into()),
            repository_head: None,
            manifest_blob: Some(hash),
            files: 0,
            bytes: 0,
            expires_at: Some(expires),
            reason: None,
        }))
    });
    world
        .engine()
        .submit_input(
            &Caller::session(world.ada),
            thread,
            queued("Start from the empty directory"),
        )
        .await
        .unwrap();
    let start = world.turn_start(thread, 0).await;
    let mut conn = world.pool.acquire().await.unwrap();
    let turn = threads::turn(&mut conn, start.turn_id)
        .await
        .unwrap()
        .unwrap();
    let saved = storage::snapshot(&mut conn, turn.before_snapshot_id.unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.state, "complete");
    assert_eq!(saved.unavailable_reason, None);
    assert_eq!(saved.manifest_blob, Some(hash));
    assert_eq!(saved.file_count, 0);
    assert_eq!(saved.total_bytes, 0);
    assert_eq!(
        saved.tree_ref.as_deref(),
        Some("4b825dc642cb6eb9a060e54bf8d69288fbee4904")
    );
    let id = saved.id;
    drop(conn);
    // Simulate the old server losing only its validation/store attachment at capture time.
    // The native command and original immutable manifest remain successful and unchanged.
    sqlx::query("UPDATE snapshots SET state='unavailable',unavailable_reason='store_unavailable',tree_ref=NULL,manifest_blob=NULL WHERE id=$1")
        .bind(id).execute(world.pool.pool()).await.unwrap();
    assert!(world.engine().recover_recording(id).await.unwrap());
    assert!(
        !world.engine().recover_recording(id).await.unwrap(),
        "revalidation is idempotent"
    );
    assert_eq!(
        world.began(CommandKind::FsRecord),
        1,
        "recovery must never record today's files"
    );
    let mut conn = world.pool.acquire().await.unwrap();
    let restored = storage::snapshot(&mut conn, id).await.unwrap().unwrap();
    assert_eq!(restored.state, "complete");
    assert_eq!(restored.manifest_blob, Some(hash));
    let pins: i32 = sqlx::query_scalar("SELECT pin_count FROM blobs WHERE hash=$1")
        .bind(hash.as_bytes().as_slice())
        .fetch_one(&mut *conn)
        .await
        .unwrap();
    assert_eq!(
        pins, 1,
        "the retained manifest has one logical snapshot pin"
    );
    drop(conn);
    sqlx::query("UPDATE snapshots SET state='unavailable',unavailable_reason='store_unavailable',env_generation=env_generation+1 WHERE id=$1")
        .bind(id).execute(world.pool.pool()).await.unwrap();
    assert!(
        !world.engine().recover_recording(id).await.unwrap(),
        "another generation is never repaired from this capture"
    );
    assert_eq!(world.began(CommandKind::FsRecord), 1);
}

#[tokio::test]
async fn a_git_watch_report_updates_shared_threads_once_and_an_older_read_cannot_replace_it() {
    let world = World::new().await;
    let thread = world.thread("Watched work").await;
    let peer = world.thread("The same watched files").await;
    let separate = world.thread("Other files").await;
    sqlx::query("UPDATE threads SET workspace_dir = 'elsewhere' WHERE node_id = $1")
        .bind(separate)
        .execute(world.pool.pool())
        .await
        .unwrap();
    let mut conn = world.pool.acquire().await.unwrap();
    let row = threads::thread(&mut conn, thread).await.unwrap().unwrap();
    drop(conn);
    let environment = row.environment_id.unwrap();
    let at = Time::new(world.clock.now());
    let status = orch_api_contract::workspace::GitStatus {
        available: true,
        reason: None,
        repository_dir: Some(row.workspace_dir.clone()),
        status_hash: None,
        remotes: Vec::new(),
        upstream: Some("origin/work".into()),
        branch: Some("work".into()),
        head: Some("kept".into()),
        ahead: Some(0),
        behind: Some(0),
        changes: Vec::new(),
    };
    let sequence: i64 = world
        .scalar("SELECT next_seq FROM threads WHERE node_id = $1", thread)
        .await;
    world
        .engine()
        .remember_git_report(environment, &row.workspace_dir, at, &status)
        .await
        .unwrap();
    assert_eq!(
        world
            .scalar::<i64>("SELECT next_seq FROM threads WHERE node_id = $1", thread)
            .await,
        sequence + 1
    );
    world
        .engine()
        .remember_git_report(environment, &row.workspace_dir, at, &status)
        .await
        .unwrap();
    assert_eq!(
        world
            .scalar::<i64>("SELECT next_seq FROM threads WHERE node_id = $1", thread)
            .await,
        sequence + 1,
        "a replay does not stamp the same facts twice"
    );
    assert_eq!(
        world.sync(peer).await.thread.work.unwrap().changed_files,
        Some(0)
    );
    assert!(world.sync(separate).await.thread.work.is_none());
    let request = orch_types::new_id();
    world
        .engine()
        .begin_git_read(environment, &row.workspace_dir, request, at)
        .await
        .unwrap();
    let mut changed = status.clone();
    changed
        .changes
        .push(orch_api_contract::workspace::GitChange {
            path: "code".into(),
            index: ".".into(),
            worktree: "M".into(),
        });
    world
        .engine()
        .remember_git_report(environment, &row.workspace_dir, at, &changed)
        .await
        .unwrap();
    world
        .engine()
        .finish_git_read(environment, &row.workspace_dir, request, at, &status)
        .await
        .unwrap();
    assert_eq!(
        world.sync(thread).await.thread.work.unwrap().changed_files,
        Some(1)
    );
    assert_eq!(
        world.sync(peer).await.thread.work.unwrap().changed_files,
        Some(1)
    );
    let older = Time::new(at.get() - chrono::Duration::seconds(1));
    world
        .engine()
        .remember_git_report(environment, &row.workspace_dir, older, &status)
        .await
        .unwrap();
    assert_eq!(
        world.sync(thread).await.thread.work.unwrap().changed_files,
        Some(1),
        "a delayed report cannot replace newer work facts"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_large_directory_turn_has_a_changed_files_count_without_a_whole_recording() {
    let world = World::new().await;
    let thread = world.thread("Large directory").await;
    world.machine.handler.on(CommandKind::FsRecord, |_| {
        Ok(CommandResult::FsRecord(FsRecordResult {
            reason: Some("too_large".to_owned()),
            ..fallback()
        }))
    });
    world
        .machine
        .handler
        .on(CommandKind::WorkspaceObserve, |command| {
            let Command::WorkspaceObserve(request) = command else {
                panic!("unexpected command")
            };
            assert!(request.before_snapshot_id.is_some());
            Ok(CommandResult::WorkspaceObserve(WorkspaceObserveResult {
                end_patch_blob: None,
                changed_paths_complete: true,
                end_manifest_blob: None,
                changed_paths: Some(vec!["code.txt".into(), "new.txt".into()]),
            }))
        });
    world
        .engine()
        .submit_input(&Caller::session(world.ada), thread, queued("Change files"))
        .await
        .unwrap();
    let start = world.turn_start(thread, 0).await;
    world
        .say(
            thread,
            Event::TurnCompleted(TurnCompleted {
                turn_id: start.turn_id,
                status: TurnOutcome::Completed,
                error: None,
            }),
        )
        .await;
    common::eventually("the journal supplies the turn's file count", || async {
        world
            .scalar::<Option<i32>>(
                "SELECT files_changed FROM turns WHERE id = $1",
                start.turn_id,
            )
            .await
            == Some(2)
    })
    .await;
    let mut conn = world.pool.acquire().await.unwrap();
    let turn = threads::turn(&mut conn, start.turn_id)
        .await
        .unwrap()
        .unwrap();
    assert!(turn.end_manifest_blob.is_none());
    let saved = storage::snapshot(&mut conn, turn.before_snapshot_id.unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.unavailable_reason.as_deref(), Some("too_large"));
    assert_eq!(turn.recording_notice.as_deref(), Some("too_large"));
    assert_eq!(
        turn.files_changed_paths,
        Some(json!(["code.txt", "new.txt"]))
    );
    let details: serde_json::Value = sqlx::query_scalar("SELECT details FROM audit_log WHERE action = 'workspace.changed_by_agent' AND node_id = $1")
        .bind(thread).fetch_one(&mut *conn).await.unwrap();
    assert_eq!(details["paths"], json!(["code.txt", "new.txt"]));
    // The changes read's account of the turn names the files a command wrote: no tool reported them.
    let environment: orch_types::Id =
        sqlx::query_scalar("SELECT environment_id FROM threads WHERE node_id = $1")
            .bind(thread)
            .fetch_one(&mut *conn)
            .await
            .unwrap();
    for (thread_scope, turn_scope) in [
        (Some(thread), Some(start.turn_id)),
        (Some(thread), None),
        (None, None),
    ] {
        assert_eq!(
            orch_db::queries::environments::workspace::observed_paths(
                &mut conn,
                environment,
                thread_scope,
                turn_scope,
            )
            .await
            .unwrap(),
            ["code.txt", "new.txt"]
        );
    }
    assert!(
        orch_db::queries::environments::workspace::observed_paths(
            &mut conn,
            environment,
            Some(thread),
            Some(orch_types::new_id()),
        )
        .await
        .unwrap()
        .is_empty(),
        "another turn observed nothing"
    );
    assert!(
        orch_db::queries::environments::workspace::observed_paths(
            &mut conn,
            environment,
            Some(orch_types::new_id()),
            None,
        )
        .await
        .unwrap()
        .is_empty(),
        "another thread of the environment did not observe these files"
    );
    // The turn carries its own line totals beside its observed paths, and is written at a sequence of the thread,
    // so that a page that is open is sent both with the turn's end.
    let (added, removed, written, thread_seq): (Option<i64>, Option<i64>, i64, i64) = sqlx::query_as(
        "SELECT t.files_added, t.files_removed, t.seq_updated, th.next_seq - 1 FROM turns t JOIN threads th ON th.node_id = t.thread_id WHERE t.id = $1",
    )
    .bind(start.turn_id)
    .fetch_one(&mut *conn)
    .await
    .unwrap();
    assert_eq!((added, removed), (Some(0), Some(0)));
    assert!(
        written > 0 && written <= thread_seq,
        "the observation is a change of the thread, not a silent write"
    );
    assert_eq!(world.began(CommandKind::GitStatus), 0);
    drop(conn);
    world
        .engine()
        .submit_input(
            &Caller::session(world.ada),
            thread,
            queued("Change more files"),
        )
        .await
        .unwrap();
    let next = world.turn_start(thread, 1).await;
    let mut conn = world.pool.acquire().await.unwrap();
    assert!(
        threads::turn(&mut conn, next.turn_id)
            .await
            .unwrap()
            .unwrap()
            .recording_notice
            .is_none(),
        "whole-recording coverage is explained once in this thread"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn complete_before_and_watcher_end_states_make_one_bounded_actual_change_history() {
    let world = World::new().await;
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(
        LocalBlobStore::open(directory.path().join("content"))
            .await
            .unwrap(),
    );
    world.engine().attach_blobs(store.clone());
    let thread = world.thread("Observed files").await;
    let peer = world.thread("The same files").await;
    let separate = world.thread("Different files").await;
    sqlx::query("UPDATE threads SET workspace_dir = 'elsewhere' WHERE node_id = $1")
        .bind(separate)
        .execute(world.pool.pool())
        .await
        .unwrap();
    for id in [peer, separate] {
        sqlx::query("UPDATE threads SET work_observed = $2 WHERE node_id = $1").bind(id)
            .bind(json!({ "uncommitted": false, "unpushed": null, "changed_files": 0, "ahead": null,
                "as_of": Time::new(world.clock.now()), "stale": false, "reason": "upstream_unknown" }))
            .execute(world.pool.pool()).await.unwrap();
    }
    let relative: String = world
        .scalar(
            "SELECT workspace_dir FROM threads WHERE node_id = $1",
            thread,
        )
        .await;
    let header = Header {
        v: manifest::MANIFEST_VERSION,
        root: orch_engine::sessions::absolute_directory("/workspace", &relative),
        generated_at: Time::new(world.clock.now()),
        generation: 1,
        case_sensitive: true,
    };
    let before = manifest::build(
        &header,
        vec![file("code", b"before"), file("removed", b"was here")],
    )
    .unwrap();
    let mut after = vec![file("code", b"after")];
    for number in 0..25 {
        after.push(file(&format!("added-{number:02}"), b"new"));
    }
    let end = manifest::build(&header, after).unwrap();
    keep(&store, &before).await;
    keep(&store, &end).await;
    let before_hash = before.hash;
    let end_hash = end.hash;
    let expires = Time::new(world.clock.now() + chrono::Duration::days(7));
    world
        .machine
        .handler
        .on(CommandKind::FsRecord, move |command| {
            let Command::FsRecord(_) = command else {
                panic!("unexpected command")
            };
            Ok(CommandResult::FsRecord(FsRecordResult {
                indexing: None,

                state: RecordState::Complete,
                tree_ref: Some("an-owned-tree".to_owned()),
                repository_head: None,
                manifest_blob: Some(before_hash),
                files: 2,
                bytes: 14,
                expires_at: Some(expires),
                reason: None,
            }))
        });
    world
        .machine
        .handler
        .on(CommandKind::WorkspaceObserve, move |_| {
            Ok(CommandResult::WorkspaceObserve(WorkspaceObserveResult {
                end_patch_blob: None,
                changed_paths_complete: true,
                end_manifest_blob: Some(end_hash),
                changed_paths: None,
            }))
        });
    world
        .engine()
        .submit_input(&Caller::session(world.ada), thread, queued("Change code"))
        .await
        .unwrap();
    let start = world.turn_start(thread, 0).await;
    world
        .say(
            thread,
            Event::TurnCompleted(TurnCompleted {
                turn_id: start.turn_id,
                status: TurnOutcome::Completed,
                error: None,
            }),
        )
        .await;
    world.wait_turn(start.turn_id, "completed").await;
    // The machine is asked after the commit that ended the turn, with no transaction open.
    common::eventually(
        "the end of the turn is observed after its commit",
        || async {
            !world
                .scalar::<bool>(
                    "SELECT files_end_due FROM turns WHERE id = $1",
                    start.turn_id,
                )
                .await
        },
    )
    .await;
    let mut conn = world.pool.acquire().await.unwrap();
    let turn = threads::turn(&mut conn, start.turn_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(turn.end_manifest_blob, Some(end_hash.as_bytes().to_vec()));
    let end_pins: i32 = sqlx::query_scalar("SELECT pin_count FROM blobs WHERE hash = $1")
        .bind(end_hash.as_bytes().as_slice())
        .fetch_one(&mut *conn)
        .await
        .unwrap();
    assert_eq!(
        end_pins, 1,
        "the turn retains its verified end manifest for later comparisons"
    );
    let end_files = world.engine().read_end_namespace(end_hash).await.unwrap();
    assert_eq!(
        end_files["code"]["h"],
        serde_json::to_value(Hash::of(b"after")).unwrap()
    );
    assert_eq!(end_files["code"]["t"], "f");
    assert_eq!(end_files["code"]["x"], 0);
    assert!(
        !end_files.to_string().contains("after"),
        "stored end facts contain hashes, not raw file bytes"
    );
    let snapshot = storage::snapshot(&mut conn, turn.before_snapshot_id.unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(snapshot.manifest_blob, Some(before_hash));
    let details: serde_json::Value = sqlx::query_scalar("SELECT details FROM audit_log WHERE action = 'workspace.changed_by_agent' AND node_id = $1")
        .bind(thread).fetch_one(&mut *conn).await.unwrap();
    assert_eq!(details["files"], 27);
    assert_eq!(details["added"], 25);
    assert_eq!(details["removed"], 1);
    assert_eq!(details["paths"].as_array().unwrap().len(), 20);
    assert_eq!(details["more"], 7);
    assert_eq!(details["turn_id"], start.turn_id.to_string());
    assert!(
        !details.to_string().contains("before"),
        "history contains names and counts, never file content"
    );
    assert_eq!(
        world.began(CommandKind::GitStatus),
        0,
        "turn end does not invoke Git"
    );
    assert!(
        threads::thread(&mut conn, thread)
            .await
            .unwrap()
            .unwrap()
            .work_observed
            .is_none(),
        "watcher hashes do not manufacture Git publication facts"
    );
    drop(conn);
    common::eventually(
        "the overlapping observation is invalidated after the turn commits",
        || async {
            world
                .sync(peer)
                .await
                .thread
                .work
                .is_some_and(|work| work.stale)
        },
    )
    .await;
    let peer_work = world.sync(peer).await.thread.work.unwrap();
    assert_eq!(
        peer_work.uncommitted,
        Some(false),
        "an included change does not invent a Git count"
    );
    assert_eq!(peer_work.reason.as_deref(), Some("files_changed"));
    assert!(!world.sync(separate).await.thread.work.unwrap().stale);
    // A crash after the turn commit but before its follow-up retains the pending bit.
    sqlx::query("UPDATE turns SET files_work_pending = true WHERE id = $1")
        .bind(start.turn_id)
        .execute(world.pool.pool())
        .await
        .unwrap();
    sqlx::query("UPDATE threads SET work_observed = jsonb_set(work_observed, '{stale}', 'false') WHERE node_id = $1")
        .bind(peer).execute(world.pool.pool()).await.unwrap();
    world.engine().run_retention().await.unwrap();
    assert!(
        world.sync(peer).await.thread.work.unwrap().stale,
        "startup/retention replays a committed invalidation"
    );
    assert!(
        !world
            .scalar::<bool>(
                "SELECT files_work_pending FROM turns WHERE id = $1",
                start.turn_id
            )
            .await
    );
    world
        .say(
            thread,
            Event::TurnCompleted(TurnCompleted {
                turn_id: start.turn_id,
                status: TurnOutcome::Completed,
                error: None,
            }),
        )
        .await;
    assert_eq!(world.count("SELECT count(*) FROM audit_log WHERE action = 'workspace.changed_by_agent' AND node_id = $1", thread).await, 1);

    // Expiry keeps the turn's menu and change count, while dropping the associations
    // that owned its two content-store pins. Repeating the sweep cannot release them twice.
    let mut conn = world.pool.acquire().await.unwrap();
    sqlx::query("UPDATE snapshots SET expires_at = $2 WHERE id = $1")
        .bind(snapshot.id)
        .bind(world.clock.now() - chrono::Duration::seconds(1))
        .execute(&mut *conn)
        .await
        .unwrap();
    drop(conn);
    world.machine.handler.on(CommandKind::FsRecordPrune, |_| {
        Ok(CommandResult::FsRecordPrune(
            orch_link_contract::source::FsRecordPruneResult { removed: 1 },
        ))
    });
    world.engine().run_retention().await.unwrap();
    world.engine().run_retention().await.unwrap();
    let mut conn = world.pool.acquire().await.unwrap();
    let kept_turn = threads::turn(&mut conn, start.turn_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(kept_turn.before_snapshot_id, Some(snapshot.id));
    assert_eq!(
        world.engine().read_end_namespace(end_hash).await.unwrap(),
        end_files,
        "semantic end facts outlive the expired restore bytes"
    );
    assert_eq!(
        kept_turn.end_manifest_blob,
        Some(end_hash.as_bytes().to_vec())
    );
    let expired = storage::snapshot(&mut conn, snapshot.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(expired.state, "expired");
    assert_eq!(expired.unavailable_reason.as_deref(), Some("expired"));
    assert!(expired.manifest_blob.is_none());
    for (hash, expected) in [(before_hash, 0), (end_hash, 1)] {
        let pins: i32 = sqlx::query_scalar("SELECT pin_count FROM blobs WHERE hash = $1")
            .bind(hash.as_bytes().as_slice())
            .fetch_one(&mut *conn)
            .await
            .unwrap();
        assert_eq!(
            pins, expected,
            "restore bytes expire while semantic end metadata stays pinned once"
        );
    }
}

#[path = "source/touched_restore.rs"]
mod touched_restore;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_while_the_files_are_recorded_ends_the_wait_and_holds_the_message_with_no_turn() {
    let world = World::new().await;
    world.machine.handler.on(CommandKind::FsRecord, |_| {
        Ok(CommandResult::FsRecord(fallback()))
    });
    world.machine.handler.hold(CommandKind::FsRecord);
    let thread = world.thread("Stop before the turn").await;
    let ada = Caller::session(world.ada);
    let sent = world
        .engine()
        .submit_input(&ada, thread, queued("Keep this input"))
        .await
        .unwrap();
    world.wait_began(CommandKind::FsRecord, 1).await;
    assert_eq!(world.state(thread).await.0, "starting");
    // There is no turn to name: the Stop is of the start itself.
    let stopped = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        world.engine().stop_thread(&ada, thread, None),
    )
    .await
    .expect("a Stop is answered while the files are being recorded")
    .unwrap();
    assert!(stopped.turn.is_none());
    world.wait_state(thread, "idle").await;
    let sync = world.sync(thread).await;
    assert!(
        sync.thread.queue.held,
        "what the Stop holds is the message, which stays"
    );
    assert_eq!(world.input_state(sent.input.id).await.0, "pending");
    assert_eq!(
        world
            .count("SELECT count(*) FROM turns WHERE thread_id = $1", thread)
            .await,
        0
    );
    world.machine.handler.release();
    common::meanwhile(std::time::Duration::from_millis(300)).await;
    assert_eq!(
        world.turn_starts(thread).len(),
        0,
        "nothing starts the turn behind the Stop's back"
    );
    assert_eq!(world.began(CommandKind::SessionOpen), 0);
    world
        .engine()
        .resume_queue(&ada, thread, sync.thread.queue.revision)
        .await
        .unwrap();
    let start = world.turn_start(thread, 0).await;
    assert_eq!(common::words_after_where(&start.text), "Keep this input");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_end_of_a_turn_is_written_down_before_the_threads_row_is_taken_for_the_short_part() {
    let world = World::new().await;
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(
        LocalBlobStore::open(directory.path().join("content"))
            .await
            .unwrap(),
    );
    world.engine().attach_blobs(store.clone());
    let thread = world.thread("Large end").await;
    let relative: String = world
        .scalar(
            "SELECT workspace_dir FROM threads WHERE node_id = $1",
            thread,
        )
        .await;
    let header = Header {
        v: manifest::MANIFEST_VERSION,
        root: orch_engine::sessions::absolute_directory("/workspace", &relative),
        generated_at: Time::new(world.clock.now()),
        generation: 1,
        case_sensitive: true,
    };
    let end = manifest::build(&header, vec![file("code", b"after")]).unwrap();
    keep(&store, &end).await;
    let end_hash = end.hash;
    world.machine.handler.on(CommandKind::FsRecord, |_| {
        Ok(CommandResult::FsRecord(fallback()))
    });
    world
        .machine
        .handler
        .on(CommandKind::WorkspaceObserve, move |_| {
            Ok(CommandResult::WorkspaceObserve(WorkspaceObserveResult {
                end_patch_blob: None,
                changed_paths_complete: true,
                end_manifest_blob: Some(end_hash),
                changed_paths: None,
            }))
        });
    world
        .engine()
        .submit_input(&Caller::session(world.ada), thread, queued("Change code"))
        .await
        .unwrap();
    let start = world.turn_start(thread, 0).await;
    world.machine.handler.hold(CommandKind::WorkspaceObserve);
    world
        .say(
            thread,
            Event::TurnCompleted(TurnCompleted {
                turn_id: start.turn_id,
                status: TurnOutcome::Completed,
                error: None,
            }),
        )
        .await;
    world.wait_turn(start.turn_id, "completed").await;
    world.wait_began(CommandKind::WorkspaceObserve, 1).await;
    // Another change holds the thread's row while the machine's answer is taken in.
    let mut holder = world.pool.begin().await.unwrap();
    threads::lock(&mut holder, thread).await.unwrap();
    world.machine.handler.release();
    common::eventually(
        "the end of the turn, which is as large as the directory, is written while the row is held",
        || async {
            world
                .scalar::<bool>(
                    "SELECT end_manifest_blob IS NOT NULL FROM turns WHERE id = $1",
                    start.turn_id,
                )
                .await
        },
    )
    .await;
    assert!(
        world
            .scalar::<bool>(
                "SELECT files_end_due FROM turns WHERE id = $1",
                start.turn_id
            )
            .await,
        "and the observation is not over until the row is taken"
    );
    holder.commit().await.unwrap();
    common::eventually("the observation is over", || async {
        !world
            .scalar::<bool>(
                "SELECT files_end_due FROM turns WHERE id = $1",
                start.turn_id,
            )
            .await
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_next_turn_starts_while_a_warm_end_manifests_publication_and_comparison_are_parked() {
    use orch_blob_contract::range::ByteRange;
    use orch_blob_contract::store::{BlobError, BlobRead, ByteStream, Stored};
    struct PausedManifest {
        store: Arc<LocalBlobStore>,
        hash: Hash,
        entered: tokio::sync::Notify,
        resume: tokio::sync::Notify,
    }
    #[async_trait::async_trait]
    impl BlobStore for PausedManifest {
        fn lifetimes(&self) -> &orch_blob_contract::lifetime::Lifetimes {
            self.store.lifetimes()
        }

        async fn put_held(
            &self,
            hash: &Hash,
            size: Option<i64>,
            stream: ByteStream,
            publication: &orch_blob_contract::lifetime::Publication,
        ) -> Result<Stored, BlobError> {
            publication.check(self.lifetimes(), hash)?;
            self.store.put_held(hash, size, stream, publication).await
        }
        async fn get(&self, hash: &Hash, range: Option<ByteRange>) -> Result<BlobRead, BlobError> {
            if *hash == self.hash {
                let resumed = self.resume.notified();
                self.entered.notify_one();
                resumed.await;
            }
            self.store.get(hash, range).await
        }
        async fn exists(&self, hash: &Hash) -> Result<bool, BlobError> {
            self.store.exists(hash).await
        }
        async fn size(&self, hash: &Hash) -> Result<Option<i64>, BlobError> {
            self.store.size(hash).await
        }
        async fn delete_held(
            &self,
            hash: &Hash,
            retirement: &orch_blob_contract::lifetime::Retirement,
        ) -> Result<bool, BlobError> {
            retirement.check(self.lifetimes(), hash)?;
            self.store.delete_held(hash, retirement).await
        }
    }
    struct Resume(Arc<PausedManifest>);
    impl Drop for Resume {
        fn drop(&mut self) {
            self.0.resume.notify_waiters();
        }
    }
    let world = World::new().await;
    let thread = world.thread("A warm one-path turn").await;
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(
        LocalBlobStore::open(directory.path().join("content"))
            .await
            .unwrap(),
    );
    let relative: String = world
        .scalar("SELECT workspace_dir FROM threads WHERE node_id=$1", thread)
        .await;
    let header = Header {
        v: manifest::MANIFEST_VERSION,
        root: orch_engine::sessions::absolute_directory("/workspace", &relative),
        generated_at: Time::new(world.clock.now()),
        generation: 1,
        case_sensitive: true,
    };
    let entries: Vec<_> = (0..20_000)
        .map(|number| file(&format!("file-{number:05}"), b"before"))
        .collect();
    let before = manifest::build(&header, entries.clone()).unwrap();
    let mut edited = entries;
    edited[0] = file("file-00000", b"after");
    let end = manifest::build(&header, edited).unwrap();
    keep(&store, &before).await;
    keep(&store, &end).await;
    let before_hash = before.hash;
    let end_hash = end.hash;
    let paused = Arc::new(PausedManifest {
        store,
        hash: end_hash,
        entered: tokio::sync::Notify::new(),
        resume: tokio::sync::Notify::new(),
    });
    let resume = Resume(Arc::clone(&paused));
    world.engine().attach_blobs(paused.clone());
    let expires = Time::new(world.clock.now() + chrono::Duration::days(7));
    world.machine.handler.on(CommandKind::FsRecord, move |_| {
        Ok(CommandResult::FsRecord(FsRecordResult {
            indexing: None,
            state: RecordState::Complete,
            tree_ref: Some("warm-tree".into()),
            repository_head: None,
            manifest_blob: Some(before_hash),
            files: 20_000,
            bytes: 120_000,
            expires_at: Some(expires),
            reason: None,
        }))
    });
    world
        .machine
        .handler
        .on(CommandKind::WorkspaceObserve, move |_| {
            Ok(CommandResult::WorkspaceObserve(WorkspaceObserveResult {
                end_patch_blob: None,
                changed_paths_complete: true,
                end_manifest_blob: Some(end_hash),
                changed_paths: Some(vec!["file-00000".into()]),
            }))
        });
    let caller = Caller::session(world.ada);
    world
        .engine()
        .submit_input(&caller, thread, queued("Edit one file"))
        .await
        .unwrap();
    let first = world.turn_start(thread, 0).await;
    world
        .say(
            thread,
            Event::TurnCompleted(TurnCompleted {
                turn_id: first.turn_id,
                status: TurnOutcome::Completed,
                error: None,
            }),
        )
        .await;
    tokio::time::timeout(
        std::time::Duration::from_secs(15),
        paused.entered.notified(),
    )
    .await
    .unwrap();
    world
        .engine()
        .submit_input(&caller, thread, queued("Start without the publication"))
        .await
        .unwrap();
    let second = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        world.turn_start(thread, 1),
    )
    .await
    .expect("a sealed end leaves directory-sized publication and comparison off the next start");
    assert_ne!(first.turn_id, second.turn_id);
    assert!(
        world
            .scalar::<bool>("SELECT files_end_due FROM turns WHERE id=$1", first.turn_id)
            .await,
        "the expensive observation is genuinely still outstanding"
    );
    drop(resume);
    common::eventually("the background end publication finishes", || async {
        !world
            .scalar::<bool>("SELECT files_end_due FROM turns WHERE id=$1", first.turn_id)
            .await
    })
    .await;
    world.shutdown().await;
}
