//! A directory as big as a real project: 60,000 tracked source files in 3,000 folders and, beside them,
//! 240,000 files that a `.gitignore` leaves out. The cases print the seconds they take (`bigdir-bench …`) so that
//! a hosted run shows them with `-- --nocapture`, and assert what a person has to see.
#![cfg(target_os = "linux")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use orch_api_contract::workspace::FileSearchIn;
use orch_envhost::blobs::MemoryBlobs;
use orch_envhost::environment::{EnvHost, Gates, HostSettings, Reports};
use orch_link_contract::commands::{EnvAttach, FsAccess, FsSearch, IndexMode};
use orch_link_contract::source::{FsRecord, RecordKind, RecordState};
use orch_types::{Id, SystemClock};

/// The CPU seconds this process has used (user and system), from the kernel's own count.
fn cpu_seconds() -> f64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
    let after = &stat[stat.rfind(')').unwrap() + 2..];
    let fields: Vec<&str> = after.split(' ').collect();
    // `after` starts at field 3 of the line; fields 14 and 15 are the user and system ticks.
    (fields[11].parse::<f64>().unwrap() + fields[12].parse::<f64>().unwrap()) / 100.0
}

/// 60,000 files of about 4 KB in 3,000 directories under `src/`; one holds a literal once and one is
/// called `needle_target.ts`. With `ignored`, 240,000 small files in 30,000 directories under
/// `node_modules/`, which `.gitignore` leaves out.
fn make_tree(root: &Path, ignored: bool) {
    let mut line = String::new();
    for (index, word) in [
        "alpha", "beta", "gamma", "delta", "render", "parse", "config",
    ]
    .iter()
    .cycle()
    .take(40)
    .enumerate()
    {
        line.push_str(&format!(
            "export function {word}_{index}(x) {{ return x + {index}; }} // handler buffer\n"
        ));
    }
    for a in 0..10 {
        for b in 0..10 {
            for c in 0..30 {
                let dir = root.join(format!("src/a{a}/b{b}/c{c}"));
                std::fs::create_dir_all(&dir).unwrap();
                for number in 0..20 {
                    let text = if (a, b, c, number) == (7, 3, 11, 5) {
                        format!("{line}export const marker = \"zebrafishmarker9317\";\n")
                    } else {
                        line.clone()
                    };
                    std::fs::write(dir.join(format!("mod{number}.ts")), text).unwrap();
                }
            }
        }
    }
    std::fs::write(
        root.join("src/a7/b3/c11/needle_target.ts"),
        "export const other = 1;\n",
    )
    .unwrap();
    if ignored {
        for a in 0..30 {
            for b in 0..1000 {
                let dir = root.join(format!("node_modules/pkg{a}/lib{b}"));
                std::fs::create_dir_all(&dir).unwrap();
                for number in 0..8 {
                    std::fs::write(dir.join(format!("f{number}.js")), "module.exports = 1;\n")
                        .unwrap();
                }
            }
        }
        std::fs::write(root.join(".gitignore"), "node_modules/\n").unwrap();
    }
}

struct Rig {
    _dir: tempfile::TempDir,
    root: PathBuf,
    host: EnvHost,
    env: Id,
    generation: i64,
    store: MemoryBlobs,
}

async fn rig(ignored: bool) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("ws");
    std::fs::create_dir_all(&root).unwrap();
    let made = Instant::now();
    make_tree(&root, ignored);
    println!(
        "bigdir-bench make-tree seconds={:.1}",
        made.elapsed().as_secs_f64()
    );
    let mut settings =
        HostSettings::connected(dir.path().join("data"), vec![dir.path().to_path_buf()]);
    settings.gates = Gates::OPEN;
    settings.generation = 7;
    let env = orch_types::new_id();
    let store = MemoryBlobs::new();
    let (reports, receiver) = Reports::channel(256);
    std::mem::forget(receiver);
    let host = EnvHost::new(
        settings,
        Arc::new(SystemClock),
        reports,
        Arc::new(store.clone()),
        Vec::new(),
    );
    let attach = EnvAttach {
        workspace: Default::default(),
        resources: None,
        data_generation: None,
        storage: None,
        data_sources: None,
        environment_id: env,
        workspace_root: Some(root.to_string_lossy().into_owned()),
        ignore: Vec::new(),
        index: IndexMode::Full,
        mounts: None,
        variables: BTreeMap::new(),
        secrets: BTreeMap::new(),
    };
    let started = Instant::now();
    let facts = host.env_attach(&attach, &BTreeMap::new()).await.unwrap();
    println!(
        "bigdir-bench attach seconds={:.1} index={:?} reason={:?}",
        started.elapsed().as_secs_f64(),
        facts.index,
        facts.index_reason
    );
    Rig {
        _dir: dir,
        root,
        host,
        env,
        generation: facts.generation,
        store,
    }
}

fn search(rig: &Rig, scope: FileSearchIn, query: &str, cursor: Option<String>) -> FsSearch {
    FsSearch {
        access: FsAccess::roots(),
        environment_id: rig.env,
        path: String::new(),
        query: query.to_owned(),
        scope,
        cursor,
        regex: false,
        case: false,
        glob: None,
        limit: 200,
    }
}

/// Waits until the host's own background work (indexing, the first recording pass) has stopped using the
/// processor, so that a search is measured by itself.
async fn settle() {
    let mut last = cpu_seconds();
    for _ in 0..600 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let now = cpu_seconds();
        if now - last < 0.05 {
            return;
        }
        last = now;
    }
}

/// Follows a search to its end the way the page does, printing each page.
async fn run_search(rig: &Rig, scope: FileSearchIn, query: &str) -> (Vec<String>, i64) {
    let label = if scope == FileSearchIn::Names {
        "names"
    } else {
        "content"
    };
    let (wall, cpu) = (Instant::now(), cpu_seconds());
    let mut cursor = None;
    let mut pages = 0;
    let mut found = Vec::new();
    let mut searched;
    loop {
        let page = rig
            .host
            .fs_search(&search(rig, scope, query, cursor))
            .await
            .unwrap();
        pages += 1;
        searched = page.searched;
        println!(
            "bigdir-bench {label} {query} page={pages} wall={:.2} cpu={:.2} searched={} more={} names={} lines={}",
            wall.elapsed().as_secs_f64(),
            cpu_seconds() - cpu,
            page.searched,
            page.next_cursor.is_some(),
            page.names.as_ref().map_or(0, Vec::len),
            page.matches.len()
        );
        found.extend(page.names.unwrap_or_default().into_iter().map(|e| e.path));
        found.extend(page.matches.into_iter().map(|hit| hit.path));
        cursor = page.next_cursor;
        if cursor.is_none() || pages > 1000 {
            break;
        }
    }
    println!(
        "bigdir-bench {label} {query} total wall={:.2} cpu={:.2} pages={pages} searched={searched}",
        wall.elapsed().as_secs_f64(),
        cpu_seconds() - cpu
    );
    (found, searched)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "a timing over a tree of tens of thousands of files: run it by name with --ignored"]
async fn bigdir_search_in_files_over_sixty_thousand_files() {
    let rig = rig(false).await;
    settle().await;
    let (found, _) = run_search(&rig, FileSearchIn::Content, "zebrafishmarker9317").await;
    assert_eq!(found, ["src/a7/b3/c11/mod5.ts"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "a timing over a tree of tens of thousands of files: run it by name with --ignored"]
async fn bigdir_search_by_name_finds_a_file_in_sixty_thousand() {
    let rig = rig(false).await;
    settle().await;
    for (query, expected) in [
        ("needle_target", "src/a7/b3/c11/needle_target.ts"),
        ("mod19.ts", "src/a9/b9/c29/mod19.ts"),
    ] {
        let (found, _) = run_search(&rig, FileSearchIn::Names, query).await;
        assert!(
            found.iter().any(|path| path == expected),
            "{query}: {expected} is among {} names found",
            found.len()
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "a timing over a tree of tens of thousands of files: run it by name with --ignored"]
async fn bigdir_record_of_the_files_before_a_turn() {
    let rig = rig(true).await;
    let environment = rig.host.environment(rig.env).unwrap();
    let waited = Instant::now();
    while !environment.initial_scan_complete() && waited.elapsed() < Duration::from_secs(300) {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    println!(
        "bigdir-bench first-scan seconds={:.1} complete={}",
        waited.elapsed().as_secs_f64(),
        environment.initial_scan_complete()
    );
    let ask = || FsRecord {
        access: FsAccess::roots(),
        environment_id: rig.env,
        snapshot_id: orch_types::new_id(),
        directory: String::new(),
        wait_for_indexing: true,
        kind: RecordKind::Turn,
        record_days: orch_envhost::file_states::DEFAULT_RECORD_DAYS,
        max_bytes: orch_envhost::file_states::DEFAULT_RECORD_MAX_BYTES,
    };
    let (wall, cpu) = (Instant::now(), cpu_seconds());
    let first = rig.host.fs_record(&ask(), &rig.store).await.unwrap();
    println!(
        "bigdir-bench record-first wall={:.2} cpu={:.2} state={:?} reason={:?} files={}",
        wall.elapsed().as_secs_f64(),
        cpu_seconds() - cpu,
        first.state,
        first.reason,
        first.files
    );
    // The index is live here, yet the recorded files (60,001 and the rules file) are recorded: a walk of
    // their own, which does not enter the 240,000 files `.gitignore` leaves out.
    assert_eq!(first.state, RecordState::Complete, "{first:?}");
    assert_eq!(first.files, 60_002);
    std::fs::write(rig.root.join("src/a0/b0/c0/mod0.ts"), "changed\n").unwrap();
    let (wall, cpu) = (Instant::now(), cpu_seconds());
    let second = rig.host.fs_record(&ask(), &rig.store).await.unwrap();
    println!(
        "bigdir-bench record-after-one-change wall={:.2} cpu={:.2} state={:?} reason={:?} files={} same-manifest={}",
        wall.elapsed().as_secs_f64(),
        cpu_seconds() - cpu,
        second.state,
        second.reason,
        second.files,
        second.manifest_blob == first.manifest_blob
    );
    assert_eq!(second.state, RecordState::Complete, "{second:?}");
    assert_ne!(second.manifest_blob, first.manifest_blob);
    // And again with nothing changed: the walk is made, nothing is read.
    let (wall, cpu) = (Instant::now(), cpu_seconds());
    let third = rig.host.fs_record(&ask(), &rig.store).await.unwrap();
    println!(
        "bigdir-bench record-after-no-change wall={:.2} cpu={:.2} state={:?} reason={:?} files={}",
        wall.elapsed().as_secs_f64(),
        cpu_seconds() - cpu,
        third.state,
        third.reason,
        third.files
    );
    assert_eq!(third.state, RecordState::Complete, "{third:?}");
    // The same tree through the searches: here the index is live, so names and lines are looked for on disk.
    settle().await;
    for (query, expected) in [
        ("needle_target", "src/a7/b3/c11/needle_target.ts"),
        ("mod19.ts", "src/a9/b9/c29/mod19.ts"),
    ] {
        let (found, _) = run_search(&rig, FileSearchIn::Names, query).await;
        assert!(
            found.iter().any(|path| path == expected),
            "{query}: {expected} is among {} names found",
            found.len()
        );
    }
    let (found, _) = run_search(&rig, FileSearchIn::Content, "zebrafishmarker9317").await;
    assert_eq!(found, ["src/a7/b3/c11/mod5.ts"]);
}

/// A turn in the big directory as a person meets it: the recording before it, what the end of the turn
/// costs after one file changed and after a command wrote two thousand, and the restore of that turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "a timing over a tree of tens of thousands of files: run it by name with --ignored"]
async fn bigdir_a_turn_of_two_thousand_files_and_its_restore() {
    use orch_link_contract::source::{FsRestore, FsRestorePlan, WorkspaceObserve};
    let rig = rig(true).await;
    let environment = rig.host.environment(rig.env).unwrap();
    let waited = Instant::now();
    while !environment.initial_scan_complete() && waited.elapsed() < Duration::from_secs(300) {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let record = || FsRecord {
        access: FsAccess::roots(),
        environment_id: rig.env,
        snapshot_id: orch_types::new_id(),
        directory: String::new(),
        wait_for_indexing: true,
        kind: RecordKind::Turn,
        record_days: orch_envhost::file_states::DEFAULT_RECORD_DAYS,
        max_bytes: orch_envhost::file_states::DEFAULT_RECORD_MAX_BYTES,
    };
    let end_of = |before: Id| WorkspaceObserve {
        sealed: None,
        environment_id: rig.env,
        thread_id: orch_types::new_id(),
        turn_id: Some(orch_types::new_id()),
        before_snapshot_id: Some(before),
        directory: String::new(),
    };
    let first = record();
    let recorded = rig.host.fs_record(&first, &rig.store).await.unwrap();
    assert_eq!(recorded.state, RecordState::Complete, "{recorded:?}");

    // A turn that changed one file.
    let original = std::fs::read(rig.root.join("src/a0/b0/c0/mod0.ts")).unwrap();
    std::fs::write(rig.root.join("src/a0/b0/c0/mod0.ts"), "changed\n").unwrap();
    let (wall, cpu) = (Instant::now(), cpu_seconds());
    let end = rig
        .host
        .workspace_observe(&end_of(first.snapshot_id), &rig.store)
        .await
        .unwrap();
    println!(
        "bigdir-bench end-after-one-change wall={:.2} cpu={:.2} noticed={:?} whole={}",
        wall.elapsed().as_secs_f64(),
        cpu_seconds() - cpu,
        end.changed_paths.as_ref().map(Vec::len),
        end.end_manifest_blob.is_some()
    );
    // Nothing tells a live tree what changed (the paths noticed are only what its watches saw): the end
    // of the turn is the whole state of a walk made after the change, which differs from the start.
    assert!(end.end_manifest_blob.is_some(), "{end:?}");
    assert_ne!(end.end_manifest_blob, recorded.manifest_blob);

    // The next turn: recorded before, then a command writes two thousand files.
    let second = record();
    let (wall, cpu) = (Instant::now(), cpu_seconds());
    let recorded = rig.host.fs_record(&second, &rig.store).await.unwrap();
    println!(
        "bigdir-bench record-before-the-command wall={:.2} cpu={:.2} state={:?} reason={:?}",
        wall.elapsed().as_secs_f64(),
        cpu_seconds() - cpu,
        recorded.state,
        recorded.reason
    );
    assert_eq!(recorded.state, RecordState::Complete, "{recorded:?}");
    std::fs::create_dir(rig.root.join("out")).unwrap();
    for number in 0..2000 {
        std::fs::write(
            rig.root.join(format!("out/file-{number}.txt")),
            format!("line {number}\n"),
        )
        .unwrap();
    }
    std::fs::write(rig.root.join("src/a1/b1/c1/mod1.ts"), "changed too\n").unwrap();
    let (wall, cpu) = (Instant::now(), cpu_seconds());
    let end = rig
        .host
        .workspace_observe(&end_of(second.snapshot_id), &rig.store)
        .await
        .unwrap();
    println!(
        "bigdir-bench end-after-two-thousand-files wall={:.2} cpu={:.2} noticed={:?} whole={}",
        wall.elapsed().as_secs_f64(),
        cpu_seconds() - cpu,
        end.changed_paths.as_ref().map(Vec::len),
        end.end_manifest_blob.is_some()
    );
    assert!(end.end_manifest_blob.is_some(), "{end:?}");
    assert_ne!(end.end_manifest_blob, recorded.manifest_blob);

    // Restore the state before that command: the plan a person reads, then the restore itself.
    let make_plan = FsRestorePlan {
        access: FsAccess::roots(),
        touched: None,
        environment_id: rig.env,
        snapshot_id: second.snapshot_id,
        directory: String::new(),
        turn_id: None,
        record_days: None,
        max_bytes: None,
    };
    let (wall, cpu) = (Instant::now(), cpu_seconds());
    let plan = rig
        .host
        .fs_restore_plan(&make_plan, &rig.store)
        .await
        .unwrap();
    println!(
        "bigdir-bench restore-plan wall={:.2} cpu={:.2} paths={} plan-bytes={}",
        wall.elapsed().as_secs_f64(),
        cpu_seconds() - cpu,
        plan.paths.len(),
        rig.store
            .get_bytes(&plan.plan_blob)
            .map_or(0, |bytes| bytes.len())
    );
    // The two thousand files, their directory and the changed file.
    assert_eq!(plan.paths.len(), 2002);
    let apply = FsRestore {
        access: FsAccess::roots(),
        work: None,
        recovery_only: None,
        environment_id: rig.env,
        job_id: orch_types::new_id(),
        snapshot_id: second.snapshot_id,
        undo_snapshot_id: orch_types::new_id(),
        plan_blob: plan.plan_blob,
        generation: rig.generation,
    };
    let (wall, cpu) = (Instant::now(), cpu_seconds());
    let restored = rig.host.fs_restore(&apply, &rig.store).await.unwrap();
    println!(
        "bigdir-bench restore-apply wall={:.2} cpu={:.2} undone={}",
        wall.elapsed().as_secs_f64(),
        cpu_seconds() - cpu,
        restored.undone
    );
    assert!(!restored.undone);
    assert!(!rig.root.join("out").exists());
    assert_ne!(
        std::fs::read(rig.root.join("src/a1/b1/c1/mod1.ts")).unwrap(),
        b"changed too\n"
    );
    assert_eq!(
        std::fs::read(rig.root.join("src/a0/b0/c0/mod0.ts")).unwrap(),
        b"changed\n",
        "the first turn's change is part of the restored state"
    );
    assert_ne!(original, b"changed\n");

    // Undo of that restore: its plan and its apply.
    let (wall, cpu) = (Instant::now(), cpu_seconds());
    let back = rig
        .host
        .fs_restore_plan(
            &FsRestorePlan {
                snapshot_id: restored.undo_snapshot_id,
                ..make_plan
            },
            &rig.store,
        )
        .await
        .unwrap();
    println!(
        "bigdir-bench undo-plan wall={:.2} cpu={:.2} paths={}",
        wall.elapsed().as_secs_f64(),
        cpu_seconds() - cpu,
        back.paths.len()
    );
    assert_eq!(back.paths.len(), 2002);
    let (wall, cpu) = (Instant::now(), cpu_seconds());
    rig.host
        .fs_restore(
            &FsRestore {
                job_id: orch_types::new_id(),
                snapshot_id: restored.undo_snapshot_id,
                undo_snapshot_id: orch_types::new_id(),
                plan_blob: back.plan_blob,
                ..apply
            },
            &rig.store,
        )
        .await
        .unwrap();
    println!(
        "bigdir-bench undo-apply wall={:.2} cpu={:.2}",
        wall.elapsed().as_secs_f64(),
        cpu_seconds() - cpu
    );
    assert_eq!(
        std::fs::read_dir(rig.root.join("out")).unwrap().count(),
        2000
    );
}
