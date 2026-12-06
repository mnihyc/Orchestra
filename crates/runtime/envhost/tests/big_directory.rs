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
    for (index, word) in ["alpha", "beta", "gamma", "delta", "render", "parse", "config"]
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
    store: MemoryBlobs,
}

async fn rig(ignored: bool) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("ws");
    std::fs::create_dir_all(&root).unwrap();
    let made = Instant::now();
    make_tree(&root, ignored);
    println!("bigdir-bench make-tree seconds={:.1}", made.elapsed().as_secs_f64());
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bigdir_search_in_files_over_sixty_thousand_files() {
    let rig = rig(false).await;
    let (wall, cpu) = (Instant::now(), cpu_seconds());
    let mut cursor = None;
    let mut pages = 0;
    let mut lines = Vec::new();
    loop {
        let page = rig
            .host
            .fs_search(&search(&rig, FileSearchIn::Content, "zebrafishmarker9317", cursor))
            .await
            .unwrap();
        pages += 1;
        println!(
            "bigdir-bench content page={pages} wall={:.2} cpu={:.2} searched={} more={}",
            wall.elapsed().as_secs_f64(),
            cpu_seconds() - cpu,
            page.searched,
            page.next_cursor.is_some()
        );
        lines.extend(page.matches.into_iter().map(|hit| hit.path));
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    println!(
        "bigdir-bench content total wall={:.2} cpu={:.2} pages={pages}",
        wall.elapsed().as_secs_f64(),
        cpu_seconds() - cpu
    );
    assert_eq!(lines, ["src/a7/b3/c11/mod5.ts"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bigdir_search_by_name_finds_a_file_in_sixty_thousand() {
    let rig = rig(false).await;
    for (query, expected) in [
        ("needle_target", "src/a7/b3/c11/needle_target.ts"),
        ("mod19.ts", "src/a9/b9/c29/mod19.ts"),
    ] {
        let wall = Instant::now();
        let mut cursor = None;
        let mut found = Vec::new();
        let mut pages = 0;
        loop {
            let page = rig
                .host
                .fs_search(&search(&rig, FileSearchIn::Names, query, cursor))
                .await
                .unwrap();
            pages += 1;
            println!(
                "bigdir-bench names {query} page={pages} wall={:.2} names={} searched={} more={}",
                wall.elapsed().as_secs_f64(),
                page.names.as_ref().map_or(0, Vec::len),
                page.searched,
                page.next_cursor.is_some()
            );
            found.extend(page.names.unwrap_or_default().into_iter().map(|e| e.path));
            cursor = page.next_cursor;
            if cursor.is_none() || pages > 400 {
                break;
            }
        }
        assert!(
            found.iter().any(|path| path == expected),
            "{query}: {expected} is among {} names found",
            found.len()
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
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
    let _ = RecordState::Complete;
}
