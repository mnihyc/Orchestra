//! The environment host as a whole, through the functions that carry out the commands: attaching, files, snapshots, watching, manifests, shells and gates.
#![cfg(target_os = "linux")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use orch_envhost::blobs::{BlobError, BlobSource, BlobWriter, MemoryBlobs};
use orch_envhost::environment::{EnvHost, Gates, HostSettings, Report, Reported, Reports};
use orch_envhost::error::HostError;
use orch_envhost::manifest;
use orch_envhost::snapshot::ProgressLog;
use orch_envhost::terminal::Event;
use orch_link_contract::commands::{
    EnvAttach, EnvAttachMount, EnvDetach, ErrorCode, ExpectedHash, FsCopy, FsFetch, FsList,
    FsManifest, FsMaterialize, FsMkdir, FsRemove, FsRename, FsSnapshot, FsStat, FsUnwatch, FsWrite,
    IndexMode, MaterializePurpose, PtyClose, PtyOpen, Selection, WatchSet,
};
use orch_link_contract::events::{EnvironmentFacts, PathStyle};
use orch_link_contract::session::Os;
use orch_types::{Hash, Id, SystemClock};
use tokio::sync::mpsc;

#[path = "environment/mcp_visibility.rs"]
mod mcp_visibility;

/// How long a test waits for something the host does by itself.
const PATIENCE: Duration = Duration::from_secs(15);

/// A shell must answer or end in the required order; this generous guard only
/// prevents hanging while a busy machine starts or reaps its real process.
#[cfg(target_os = "linux")]
const SHELL_PATIENCE: Duration = Duration::from_secs(300);

/// How long a test waits to be sure that the host does not do something.
const QUIET: Duration = Duration::from_millis(2500);

/// An environment host with one environment in a temporary directory that holds everything the
/// test makes: the workspace, the connector's data directory and the store of content.
struct Rig {
    dir: tempfile::TempDir,
    root: PathBuf,
    host: EnvHost,
    env: Id,
    store: MemoryBlobs,
    reports: mpsc::Receiver<Reported>,
    facts: EnvironmentFacts,
}

fn body(env: Id, root: &Path) -> EnvAttach {
    EnvAttach {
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
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_large_live_tree_searches_all_names_in_replayable_continuation_pages() {
    use orch_api_contract::workspace::FileSearchIn;
    use orch_link_contract::commands::FsSearch;
    let rig = rig_with(
        &[
            ("one/needle-a", "a"),
            ("two/needle-b", "b"),
            ("two/needle-c", "c"),
            ("skip/needle-secret", "hidden"),
        ],
        |_, body| {
            body.workspace.index_entries = 1;
            body.ignore = vec!["skip/".to_owned()];
        },
    )
    .await;
    assert_eq!(rig.facts.index, IndexMode::Live);
    let mut request = FsSearch {
        access: orch_link_contract::commands::FsAccess::roots(),
        environment_id: rig.env,
        path: String::new(),
        query: "needle".to_owned(),
        scope: FileSearchIn::Names,
        cursor: None,
        regex: false,
        case: false,
        glob: None,
        limit: 1,
    };
    let mut paths = Vec::new();
    loop {
        let page = rig.host.fs_search(&request).await.unwrap();
        if request.cursor.is_some() {
            let replay = rig.host.fs_search(&request).await.unwrap();
            assert_eq!(page, replay);
        }
        paths.extend(page.names.unwrap().into_iter().map(|entry| entry.path));
        request.cursor = page.next_cursor;
        if request.cursor.is_none() {
            break;
        }
    }
    paths.sort();
    assert_eq!(paths, ["one/needle-a", "two/needle-b", "two/needle-c"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn content_search_continuation_reaches_matches_beyond_the_first_window() {
    use orch_api_contract::workspace::FileSearchIn;
    use orch_link_contract::commands::FsSearch;
    let rig = rig(&[("code.txt", "needle one\nneedle two\nneedle three\n")]).await;
    let mut request = FsSearch {
        access: orch_link_contract::commands::FsAccess::roots(),
        environment_id: rig.env,
        path: String::new(),
        query: "needle".to_owned(),
        scope: FileSearchIn::Content,
        cursor: None,
        regex: false,
        case: false,
        glob: None,
        limit: 1,
    };
    let mut lines = Vec::new();
    loop {
        let page = rig.host.fs_search(&request).await.unwrap();
        lines.extend(page.matches.into_iter().map(|entry| entry.line));
        request.cursor = page.next_cursor;
        if request.cursor.is_none() {
            break;
        }
    }
    assert_eq!(lines, [1, 2, 3]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_archive_member_remains_reachable_beyond_the_first_listing_window() {
    let rig = rig(&[]).await;
    let file = std::fs::File::create(rig.root.join("packed.zip")).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    for n in 0..37 {
        zip.start_file(
            format!("member-{n:02}"),
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
    }
    zip.finish().unwrap();
    let mut request = orch_link_contract::commands::FsArchiveList {
        access: orch_link_contract::commands::FsAccess::roots(),
        query: None,
        environment_id: rig.env,
        path: "packed.zip".to_owned(),
        inside: None,
        limit: 3,
        cursor: None,
    };
    let mut paths = std::collections::BTreeSet::new();
    loop {
        let page = rig.host.fs_archive_list(&request).await.unwrap();
        assert!(page.entries.len() <= 3);
        paths.extend(page.entries.into_iter().map(|entry| entry.path));
        request.cursor = page.next_cursor;
        if request.cursor.is_none() {
            break;
        }
    }
    assert_eq!(paths.len(), 37);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_large_zip_finds_its_last_member_without_retaining_a_whole_archive_index() {
    let rig = rig(&[]).await;
    let file = std::fs::File::create(rig.root.join("packed.zip")).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    for n in 0..100_001 {
        zip.start_file(
            format!("member-{n:06}"),
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
    }
    zip.finish().unwrap();
    let page = rig
        .host
        .fs_archive_list(&orch_link_contract::commands::FsArchiveList {
            access: orch_link_contract::commands::FsAccess::roots(),
            query: Some("member-100000".to_owned()),
            environment_id: rig.env,
            path: "packed.zip".to_owned(),
            inside: None,
            limit: 2,
            cursor: None,
        })
        .await
        .unwrap();
    assert_eq!(page.entries.len(), 1);
    assert_eq!(page.entries[0].path, "member-100000");
    assert!(page.next_cursor.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recently_opened_names_arrive_before_another_walk_of_a_large_tree() {
    use orch_api_contract::workspace::FileSearchIn;
    use orch_link_contract::commands::FsSearch;
    let rig = rig_with(
        &[("cold/needle", "cold"), ("recent/needle", "recent")],
        |_, body| body.workspace.index_entries = 1,
    )
    .await;
    assert_eq!(rig.facts.index, IndexMode::Live);
    assert_eq!(rig.names("recent").await, ["needle"]);
    let page = rig
        .host
        .fs_search(&FsSearch {
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: rig.env,
            scope: FileSearchIn::Names,
            cursor: None,
            path: String::new(),
            query: "needle".to_owned(),
            regex: false,
            case: false,
            glob: None,
            limit: 1,
        })
        .await
        .unwrap();
    assert_eq!(page.names.unwrap()[0].path, "recent/needle");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn completed_searches_do_not_take_the_next_readers_only_slot() {
    use orch_api_contract::workspace::FileSearchIn;
    use orch_link_contract::commands::FsSearch;
    let rig = rig_with(&[("one", "one"), ("two", "two")], |_, body| {
        body.index = IndexMode::Live;
        body.workspace.directory_slots = 1;
    })
    .await;
    let request = FsSearch {
        access: orch_link_contract::commands::FsAccess::roots(),
        environment_id: rig.env,
        scope: FileSearchIn::Names,
        cursor: None,
        path: String::new(),
        query: "one".to_owned(),
        regex: false,
        case: false,
        glob: None,
        limit: 100,
    };
    let first = rig.host.fs_search(&request).await.unwrap();
    assert!(first.next_cursor.is_none());
    let second = rig
        .host
        .fs_search(&FsSearch {
            query: "two".to_owned(),
            ..request
        })
        .await
        .unwrap();
    assert_eq!(second.names.unwrap()[0].path, "two");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_directory_keeps_its_observed_rule_sources_and_actual_watch_interval() {
    let mut rig = rig_with(
        &[
            (".orch_ignore", "*.log\n"),
            ("sub/.orch_ignore", "!kept.log\n"),
            ("sub/kept.log", "keep"),
        ],
        |settings, attach| {
            settings.limits.rescan = Duration::from_secs(97);
            attach.index = IndexMode::Live;
            attach.ignore = vec!["*.tmp".into()];
        },
    )
    .await;
    let request = FsList {
        prefix: None,
        access: orch_link_contract::commands::FsAccess::roots(),
        environment_id: rig.env,
        mount: None,
        path: "sub".into(),
        watch_id: Some(orch_types::new_id()),
        watch_instance: None,
        page: None,
    };
    let first = rig.host.fs_list(&request).await.unwrap();
    rig.report(
        "the initial directory observation",
        |report| matches!(report, Report::FsChanged(changed) if changed.reset),
    )
    .await;
    let facts = first.facts.unwrap();
    let inclusion = facts.inclusion.as_ref().unwrap();
    assert_eq!(inclusion.governing_rule_sources.len(), 3);
    assert_eq!(
        inclusion.governing_rule_sources[2].path.as_deref(),
        Some("sub/.orch_ignore")
    );
    assert!(inclusion.internal_rules_applied);
    assert!(!inclusion.parent_excluded);
    assert_eq!(facts.watch.as_ref().unwrap().fallback_interval_secs, 97);
    assert!(first.entries.iter().any(|entry| entry.name == "kept.log"));
    std::fs::write(rig.root.join("sub/.orch_ignore"), "*.log\n").unwrap();
    rig.report("the exclusion change", |report| matches!(report, Report::FsChanged(changed) if changed.invalidated || changed.removed.iter().any(|path| path.ends_with("kept.log")))).await;
    let later = rig.host.fs_list(&request).await.unwrap();
    assert!(!later.entries.iter().any(|entry| entry.name == "kept.log"));
    assert_eq!(
        facts
            .inclusion
            .as_ref()
            .unwrap()
            .governing_rule_sources
            .len(),
        3
    );
    assert_eq!(facts.watch.as_ref().unwrap().fallback_interval_secs, 97);
    assert!(later.facts.unwrap().observed_at >= facts.observed_at);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_excluded_rule_name_is_redacted_without_crawling_the_omitted_directory() {
    let rig = rig_with(
        &[
            (".orch_ignore", "private/\n"),
            ("sub/.orch_ignore", "*.log\n"),
            ("sub/visible", "keep"),
            ("private/.orch_ignore", "invalid[\n"),
        ],
        |_, attach| {
            attach.ignore = vec!["sub/.orch_ignore".into()];
            attach.index = IndexMode::Live;
        },
    )
    .await;
    let listing = rig
        .host
        .fs_list(&FsList {
            prefix: None,
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: rig.env,
            mount: None,
            path: "sub".into(),
            watch_id: None,
            watch_instance: None,
            page: None,
        })
        .await
        .unwrap();
    let sources = listing
        .facts
        .unwrap()
        .inclusion
        .unwrap()
        .governing_rule_sources;
    assert!(sources.iter().any(|source| source.kind
        == orch_api_contract::workspace::FileRuleKind::Local
        && source.path.is_none()));
    assert!(
        sources
            .iter()
            .all(|source| source.path.as_deref() != Some("private/.orch_ignore"))
    );
}

fn write_tree(root: &Path, files: &[(&str, &str)]) {
    for (path, content) in files {
        let full = root.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, content).unwrap();
    }
}

#[cfg(unix)]
fn symlink_file(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[cfg(windows)]
fn symlink_file(target: &Path, link: &Path) {
    std::os::windows::fs::symlink_file(target, link).unwrap();
}

#[cfg(unix)]
fn symlink_directory(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[cfg(windows)]
fn symlink_directory(target: &Path, link: &Path) {
    std::os::windows::fs::symlink_dir(target, link).unwrap();
}

/// A host that offers the temporary directory, with `files` in the workspace, tuned by `tune`.
async fn rig_with(
    files: &[(&str, &str)],
    tune: impl FnOnce(&mut HostSettings, &mut EnvAttach),
) -> Rig {
    rig_with_clock(files, tune, Arc::new(SystemClock)).await
}

async fn rig_with_clock(
    files: &[(&str, &str)],
    tune: impl FnOnce(&mut HostSettings, &mut EnvAttach),
    clock: Arc<dyn orch_types::Clock>,
) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("ws");
    std::fs::create_dir_all(&root).unwrap();
    write_tree(&root, files);
    let mut settings =
        HostSettings::connected(dir.path().join("data"), vec![dir.path().to_path_buf()]);
    settings.gates = Gates::OPEN;
    settings.generation = 7;
    let env = orch_types::new_id();
    let mut attach = body(env, &root);
    tune(&mut settings, &mut attach);
    let store = MemoryBlobs::new();
    let (reports, receiver) = Reports::channel(256);
    let host = EnvHost::new(
        settings,
        clock,
        reports,
        Arc::new(store.clone()),
        Vec::new(),
    );
    let facts = host.env_attach(&attach, &BTreeMap::new()).await.unwrap();
    Rig {
        root: root.canonicalize().unwrap(),
        dir,
        host,
        env,
        store,
        reports: receiver,
        facts,
    }
}

async fn rig(files: &[(&str, &str)]) -> Rig {
    rig_with(files, |_, _| {}).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_unit_home_store_keeps_its_publication_lease_through_upload_and_refuses_destructive_work()
-> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use orch_envhost::environment::ManagedPlaces;
    use orch_link_contract::source::{
        EnvironmentDataPart, FsDataImport, FsRecord, RecordKind, RecordState,
    };
    let rig = rig_with(&[("code.txt", "original")], |settings, attach| {
        let Some(root) = &attach.workspace_root else {
            panic!("the rig supplies a workspace root");
        };
        settings.managed = Some(ManagedPlaces {
            workspace_root: PathBuf::from(root),
            home: Some(settings.data_dir.join("unit-home")),
            mounts_file: None,
            tools_dir: None,
            mounts_enforced: false,
        });
    })
    .await;
    let environment = rig.host.environment(rig.env)?;
    tokio::time::timeout(PATIENCE, async {
        while !environment.initial_scan_complete() {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    let request = FsRecord {
        access: orch_link_contract::commands::FsAccess::roots(),
        environment_id: rig.env,
        snapshot_id: orch_types::new_id(),
        directory: String::new(),
        wait_for_indexing: true,
        kind: RecordKind::Turn,
        record_days: orch_envhost::file_states::DEFAULT_RECORD_DAYS,
        max_bytes: orch_envhost::file_states::DEFAULT_RECORD_MAX_BYTES,
    };
    let until = orch_types::Time::new(
        chrono::Utc::now()
            + chrono::Duration::seconds(i64::from(
                orch_link_contract::commands::CommandKind::FsRecord.deadline_secs(),
            )),
    );
    let captured = rig
        .host
        .fs_record_capture(
            &request,
            orch_types::new_id(),
            until,
            until,
            tokio_util::sync::CancellationToken::new(),
        )
        .await?;
    assert_eq!(captured.result.state, RecordState::Complete);
    let root = PathBuf::from(&rig.facts.home)
        .join(".orch/file-states")
        .join(rig.env.to_string())
        .join("roots")
        .join(format!("{}.json", request.snapshot_id));
    let original_root = std::fs::read(&root)?;
    let orch_envhost::file_states::CapturedState { input, hold, .. } = captured;
    input
        .ok_or("capture has no manifest input")?
        .publish(&rig.store)
        .await?;
    let Err(busy) = rig
        .host
        .env_detach(&EnvDetach {
            environment_id: rig.env,
        })
        .await
    else {
        return Err("detach discarded a live publication/finalization lease".into());
    };
    assert_eq!(busy.command_error().code, "busy");
    assert!(busy.command_error().retryable);
    for part in [EnvironmentDataPart::Home, EnvironmentDataPart::FileStates] {
        let result = rig
            .host
            .fs_data_import(
                &FsDataImport {
                    access: orch_link_contract::commands::FsAccess::roots(),
                    work: None,
                    environment_id: rig.env,
                    job_id: orch_types::new_id(),
                    part,
                    manifest_blob: Hash::of(b"import is forbidden before reading this content"),
                },
                &rig.store,
                &ProgressLog::new(),
            )
            .await;
        let Err(busy) = result else {
            return Err("import replaced a live recorded-state store".into());
        };
        assert_eq!(busy.command_error().code, "busy");
        assert!(busy.command_error().retryable);
        assert_eq!(std::fs::read(&root)?, original_root);
    }
    drop(hold);
    rig.host
        .env_detach(&EnvDetach {
            environment_id: rig.env,
        })
        .await?;
    assert_eq!(std::fs::read(&root)?, original_root);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn recorded_exports_send_saved_bytes_and_the_original_manifest_after_live_files_change() {
    use orch_link_contract::source::{FsRecord, FsRecordRead, RecordKind, RecordState};
    let rig = rig(&[("code.txt", "before")]).await;
    let snapshot = orch_types::new_id();
    let recorded = rig
        .host
        .fs_record(
            &FsRecord {
                access: orch_link_contract::commands::FsAccess::roots(),
                environment_id: rig.env,
                snapshot_id: snapshot,
                directory: String::new(),
                wait_for_indexing: true,
                kind: RecordKind::Turn,
                record_days: orch_envhost::file_states::DEFAULT_RECORD_DAYS,
                max_bytes: orch_envhost::file_states::DEFAULT_RECORD_MAX_BYTES,
            },
            &rig.store,
        )
        .await
        .unwrap();
    assert_eq!(
        recorded.state,
        RecordState::Complete,
        "the first recording identity must be usable: {recorded:?}"
    );
    std::fs::write(rig.root.join("code.txt"), "after").unwrap();
    let exported = rig
        .host
        .fs_record_read(
            &FsRecordRead {
                access: orch_link_contract::commands::FsAccess::roots(),
                environment_id: rig.env,
                snapshot_id: snapshot,
                path: None,
                export: true,
            },
            orch_types::new_id(),
            &rig.store,
        )
        .await
        .unwrap();
    assert_eq!(Some(exported.blob), recorded.manifest_blob);
    let manifest =
        orch_envhost::manifest::parse(&rig.store.get_bytes(&exported.blob).unwrap()).unwrap();
    let entry = manifest
        .entries
        .iter()
        .find(|entry| entry.p == "code.txt")
        .unwrap();
    assert_eq!(
        rig.store.get_bytes(&entry.h.unwrap()).unwrap().as_ref(),
        b"before"
    );
    let single = rig
        .host
        .fs_record_read(
            &FsRecordRead {
                access: orch_link_contract::commands::FsAccess::roots(),
                environment_id: rig.env,
                snapshot_id: snapshot,
                path: Some("code.txt".to_owned()),
                export: false,
            },
            orch_types::new_id(),
            &rig.store,
        )
        .await
        .unwrap();
    assert_eq!(single.blob, entry.h.unwrap());
    assert_eq!(single.size, 6);
}

#[tokio::test(flavor = "multi_thread")]
async fn restore_commands_transfer_the_reviewed_plan_and_undo_the_exact_prior_files() {
    use orch_link_contract::source::{FsRecord, FsRestore, FsRestorePlan, RecordKind, RecordState};
    let rig = rig(&[("code.txt", "before")]).await;
    let snapshot = orch_types::new_id();
    let recorded = rig
        .host
        .fs_record(
            &FsRecord {
                access: orch_link_contract::commands::FsAccess::roots(),
                environment_id: rig.env,
                snapshot_id: snapshot,
                directory: String::new(),
                wait_for_indexing: true,
                kind: RecordKind::Turn,
                record_days: orch_envhost::file_states::DEFAULT_RECORD_DAYS,
                max_bytes: orch_envhost::file_states::DEFAULT_RECORD_MAX_BYTES,
            },
            &rig.store,
        )
        .await
        .unwrap();
    assert_eq!(
        recorded.state,
        RecordState::Complete,
        "a first turn needs no recording retry: {recorded:?}"
    );
    std::fs::write(rig.root.join("code.txt"), "current").unwrap();
    std::fs::write(rig.root.join("later.txt"), "made later").unwrap();
    let make_plan = FsRestorePlan {
        access: orch_link_contract::commands::FsAccess::roots(),
        touched: None,
        environment_id: rig.env,
        snapshot_id: snapshot,
        directory: String::new(),
        turn_id: None,
        record_days: None,
        max_bytes: None,
    };
    let plan = rig
        .host
        .fs_restore_plan(&make_plan, &rig.store)
        .await
        .unwrap();
    assert!(!plan.writers_active && plan.undo_available);
    assert!(
        rig.store.get_bytes(&plan.plan_blob).is_some(),
        "the private plan must reach control-plane content storage"
    );
    let apply = FsRestore {
        access: orch_link_contract::commands::FsAccess::roots(),
        work: None,
        recovery_only: None,
        environment_id: rig.env,
        job_id: orch_types::new_id(),
        snapshot_id: snapshot,
        undo_snapshot_id: orch_types::new_id(),
        plan_blob: plan.plan_blob,
        generation: rig.facts.generation,
    };
    let result = rig.host.fs_restore(&apply, &rig.store).await.unwrap();
    assert!(!result.undone);
    assert_eq!(std::fs::read(rig.root.join("code.txt")).unwrap(), b"before");
    assert!(!rig.root.join("later.txt").exists());
    let plan = rig
        .host
        .fs_restore_plan(
            &FsRestorePlan {
                snapshot_id: result.undo_snapshot_id,
                ..make_plan
            },
            &rig.store,
        )
        .await
        .unwrap();
    rig.host
        .fs_restore(
            &FsRestore {
                work: None,
                recovery_only: None,
                job_id: orch_types::new_id(),
                snapshot_id: result.undo_snapshot_id,
                undo_snapshot_id: orch_types::new_id(),
                plan_blob: plan.plan_blob,
                ..apply
            },
            &rig.store,
        )
        .await
        .unwrap();
    assert_eq!(
        std::fs::read(rig.root.join("code.txt")).unwrap(),
        b"current"
    );
    assert_eq!(
        std::fs::read(rig.root.join("later.txt")).unwrap(),
        b"made later"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_first_turn_in_a_new_directory_records_and_restores_with_the_shipped_defaults() {
    use orch_link_contract::source::{FsRecord, FsRestore, FsRestorePlan, RecordKind, RecordState};
    use orch_settings_contract::registry::{self, keys};
    let rig = rig(&[("web/feature/code.txt", "before"), ("other.txt", "outside")]).await;
    let record_days = registry::get(keys::WORKSPACE_RECORD_DAYS)
        .unwrap()
        .default_value()
        .unwrap()
        .as_i64()
        .unwrap();
    let max_bytes = registry::get(keys::WORKSPACE_RECORD_MAX_BYTES)
        .unwrap()
        .default_value()
        .unwrap()
        .as_i64()
        .unwrap();
    assert_eq!(record_days, orch_envhost::file_states::DEFAULT_RECORD_DAYS);
    assert_eq!(
        max_bytes,
        orch_envhost::file_states::DEFAULT_RECORD_MAX_BYTES
    );
    let request = FsRecord {
        access: orch_link_contract::commands::FsAccess::roots(),
        environment_id: rig.env,
        snapshot_id: orch_types::new_id(),
        directory: "web/feature".into(),
        wait_for_indexing: true,
        kind: RecordKind::Turn,
        record_days,
        max_bytes,
    };
    let recorded = rig.host.fs_record(&request, &rig.store).await.unwrap();
    assert_eq!(
        recorded.state,
        RecordState::Complete,
        "one first-turn request must finish its prepared scope: {recorded:?}"
    );
    assert_eq!(recorded.files, 1);
    assert_eq!(recorded.bytes, 6);
    let manifest = manifest::parse(
        &rig.store
            .get_bytes(&recorded.manifest_blob.unwrap())
            .unwrap(),
    )
    .unwrap();
    assert_eq!(manifest.header.generation, rig.facts.generation);
    assert_eq!(
        manifest.header.root,
        rig.root.join("web/feature").display().to_string()
    );
    assert!(
        manifest
            .entries
            .iter()
            .any(|entry| entry.p == "code.txt" && entry.h == Some(Hash::of(b"before")))
    );
    let store = rig
        .dir
        .path()
        .join("data/file-states")
        .join(rig.env.to_string());
    assert!(
        store
            .join("roots")
            .join(format!("{}.json", request.snapshot_id))
            .is_file()
    );
    assert!(
        !store.starts_with(&rig.root),
        "recorded files use the connector's persistent data, outside the project"
    );

    std::fs::write(rig.root.join("web/feature/code.txt"), "after").unwrap();
    std::fs::write(rig.root.join("web/feature/later.txt"), "later").unwrap();
    assert_eq!(
        rig.host.fs_record(&request, &rig.store).await.unwrap(),
        recorded,
        "a retry never captures the later files"
    );
    let plan = rig
        .host
        .fs_restore_plan(
            &FsRestorePlan {
                access: orch_link_contract::commands::FsAccess::roots(),
                touched: None,
                environment_id: rig.env,
                snapshot_id: request.snapshot_id,
                directory: request.directory.clone(),
                turn_id: None,
                record_days: None,
                max_bytes: None,
            },
            &rig.store,
        )
        .await
        .unwrap();
    assert!(plan.undo_available);
    rig.host
        .fs_restore(
            &FsRestore {
                access: orch_link_contract::commands::FsAccess::roots(),
                work: None,
                recovery_only: None,
                environment_id: rig.env,
                job_id: orch_types::new_id(),
                snapshot_id: request.snapshot_id,
                undo_snapshot_id: orch_types::new_id(),
                plan_blob: plan.plan_blob,
                generation: rig.facts.generation,
            },
            &rig.store,
        )
        .await
        .unwrap();
    assert_eq!(
        std::fs::read(rig.root.join("web/feature/code.txt")).unwrap(),
        b"before"
    );
    assert!(!rig.root.join("web/feature/later.txt").exists());
    assert_eq!(
        std::fs::read(rig.root.join("other.txt")).unwrap(),
        b"outside"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_that_is_a_link_records_what_a_turn_wrote_and_restores_through_the_link() {
    use orch_link_contract::source::{FsRecord, FsRestore, FsRestorePlan, RecordKind, RecordState};
    let rig = rig_with(
        &[("src/deep/code.txt", "before"), ("notes.txt", "one")],
        |settings, attach| {
            // The folder as registered is a link to the real one, as `~/orch` -> `~/big` was.
            let real = PathBuf::from(attach.workspace_root.as_deref().unwrap());
            let link = settings.data_dir.parent().unwrap().join("linked");
            std::os::unix::fs::symlink(&real, &link).unwrap();
            attach.workspace_root = Some(link.to_string_lossy().into_owned());
        },
    )
    .await;
    let ask = || FsRecord {
        access: orch_link_contract::commands::FsAccess::roots(),
        environment_id: rig.env,
        snapshot_id: orch_types::new_id(),
        directory: String::new(),
        wait_for_indexing: true,
        kind: RecordKind::Turn,
        record_days: orch_envhost::file_states::DEFAULT_RECORD_DAYS,
        max_bytes: orch_envhost::file_states::DEFAULT_RECORD_MAX_BYTES,
    };
    let before = ask();
    let first = rig.host.fs_record(&before, &rig.store).await.unwrap();
    assert_eq!(first.state, RecordState::Complete, "{first:?}");
    assert_eq!(first.files, 2);
    // What a turn does: a file written below, one changed in place, one appended at the top.
    std::fs::create_dir_all(rig.root.join("out")).unwrap();
    std::fs::write(rig.root.join("out/f1.txt"), "1").unwrap();
    std::fs::write(rig.root.join("src/deep/code.txt"), "after!").unwrap();
    std::fs::write(rig.root.join("notes.txt"), "one two").unwrap();
    let mut later = None;
    for _ in 0..30 {
        let now = rig.host.fs_record(&ask(), &rig.store).await.unwrap();
        if now.manifest_blob != first.manifest_blob && now.files == 3 {
            later = Some(now);
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let later = later.expect("a record after the writes differs from the one before them");
    assert_eq!(later.state, RecordState::Complete);
    let plan = rig
        .host
        .fs_restore_plan(
            &FsRestorePlan {
                access: orch_link_contract::commands::FsAccess::roots(),
                touched: None,
                environment_id: rig.env,
                snapshot_id: before.snapshot_id,
                directory: String::new(),
                turn_id: None,
                record_days: None,
                max_bytes: None,
            },
            &rig.store,
        )
        .await
        .unwrap();
    assert!(
        plan.paths.len() >= 3,
        "the plan names the three differing files: {:?}",
        plan.paths
    );
    rig.host
        .fs_restore(
            &FsRestore {
                access: orch_link_contract::commands::FsAccess::roots(),
                work: None,
                recovery_only: None,
                environment_id: rig.env,
                job_id: orch_types::new_id(),
                snapshot_id: before.snapshot_id,
                undo_snapshot_id: orch_types::new_id(),
                plan_blob: plan.plan_blob,
                generation: rig.facts.generation,
            },
            &rig.store,
        )
        .await
        .unwrap();
    assert_eq!(
        std::fs::read(rig.root.join("src/deep/code.txt")).unwrap(),
        b"before"
    );
    assert_eq!(std::fs::read(rig.root.join("notes.txt")).unwrap(), b"one");
    assert!(!rig.root.join("out/f1.txt").exists());
}

/// What every door of an environment says about its folder: the names listed at the root, the names a
/// search finds, and a recording of the whole folder.
struct Doors {
    listed: Vec<String>,
    found: Vec<String>,
    recorded: orch_link_contract::source::FsRecordResult,
}

async fn doors_of(rig: &Rig) -> Result<Doors, HostError> {
    use orch_api_contract::workspace::FileSearchIn;
    let listing = rig
        .host
        .fs_list(&FsList {
            prefix: None,
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: rig.env,
            mount: None,
            path: String::new(),
            watch_id: None,
            watch_instance: None,
            page: None,
        })
        .await?;
    let found = rig
        .host
        .fs_search(&orch_link_contract::commands::FsSearch {
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: rig.env,
            path: String::new(),
            query: "txt".to_owned(),
            scope: FileSearchIn::Names,
            cursor: None,
            regex: false,
            case: false,
            glob: None,
            limit: 100,
        })
        .await?;
    let recorded = rig.host.fs_record(&recording_of(rig), &rig.store).await?;
    let mut listed: Vec<String> = listing.entries.into_iter().map(|e| e.name).collect();
    let mut found: Vec<String> = found
        .names
        .unwrap_or_default()
        .into_iter()
        .map(|entry| entry.path)
        .collect();
    listed.sort();
    found.sort();
    Ok(Doors {
        listed,
        found,
        recorded,
    })
}

/// Records until the recording holds `files` files, as the end of a turn does after its writes.
async fn recorded_files(rig: &Rig, files: i64) -> orch_link_contract::source::FsRecordResult {
    for _ in 0..40 {
        let now = rig
            .host
            .fs_record(&recording_of(rig), &rig.store)
            .await
            .unwrap();
        if now.files == files {
            return now;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    panic!("no recording holds {files} files");
}

/// The folder as the environment was attached is removed and a real directory with other files is made again.
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_removed_and_made_again_is_what_every_door_reads() {
    use orch_link_contract::source::RecordState;
    let rig = rig(&[("old.txt", "old")]).await;
    let before = doors_of(&rig).await.unwrap();
    assert_eq!(before.listed, ["old.txt"]);
    assert_eq!(before.recorded.files, 1);
    let registered = rig.dir.path().join("ws");
    std::fs::remove_dir_all(&registered).unwrap();
    std::fs::create_dir_all(&registered).unwrap();
    write_tree(&registered, &[("new-a.txt", "a"), ("new-b.txt", "bb")]);
    let after = doors_of(&rig).await.unwrap();
    assert_eq!(after.listed, ["new-a.txt", "new-b.txt"]);
    assert_eq!(after.found, ["new-a.txt", "new-b.txt"]);
    assert_eq!(after.recorded.state, RecordState::Complete);
    assert_eq!(after.recorded.files, 2, "{:?}", after.recorded);
    std::fs::write(registered.join("new-c.txt"), "ccc").unwrap();
    let later = recorded_files(&rig, 3).await;
    assert_ne!(later.manifest_blob, after.recorded.manifest_blob);
}

/// The folder is replaced by a link to a directory that has files, as `~/orch` was by a link to `~/big`.
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_replaced_by_a_link_is_what_every_door_reads() {
    use orch_link_contract::source::RecordState;
    let rig = rig(&[("old.txt", "old")]).await;
    assert_eq!(doors_of(&rig).await.unwrap().recorded.files, 1);
    let big = rig.dir.path().join("big");
    std::fs::create_dir_all(&big).unwrap();
    write_tree(
        &big,
        &[("big-a.txt", "a"), ("big-b.txt", "b"), ("big-c.txt", "c")],
    );
    let registered = rig.dir.path().join("ws");
    std::fs::remove_dir_all(&registered).unwrap();
    std::os::unix::fs::symlink(&big, &registered).unwrap();
    let after = doors_of(&rig).await.unwrap();
    assert_eq!(after.listed, ["big-a.txt", "big-b.txt", "big-c.txt"]);
    assert_eq!(after.found, ["big-a.txt", "big-b.txt", "big-c.txt"]);
    assert_eq!(after.recorded.state, RecordState::Complete);
    assert_eq!(after.recorded.files, 3, "{:?}", after.recorded);
    std::fs::write(big.join("big-d.txt"), "d").unwrap();
    recorded_files(&rig, 4).await;
    let facts = rig.host.facts_changed(rig.env).await.unwrap();
    assert_eq!(
        facts.workspace_root,
        big.canonicalize().unwrap().to_string_lossy()
    );
}

/// The folder is gone for a while: every door says so, and nothing is recorded as complete; when it is
/// made again the next act attaches it and the recording holds its files.
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_that_is_not_there_is_said_and_taken_up_again_when_it_is() {
    use orch_link_contract::source::RecordState;
    let rig = rig(&[("old.txt", "old")]).await;
    assert_eq!(doors_of(&rig).await.unwrap().recorded.files, 1);
    let registered = rig.dir.path().join("ws");
    std::fs::remove_dir_all(&registered).unwrap();
    let error = doors_of(&rig)
        .await
        .err()
        .expect("the listing says the folder is gone");
    assert!(
        error.to_string().contains("folder is not there now"),
        "{error}"
    );
    let recorded = rig
        .host
        .fs_record(&recording_of(&rig), &rig.store)
        .await
        .unwrap();
    assert_eq!(recorded.state, RecordState::Unavailable);
    assert_eq!(recorded.reason.as_deref(), Some("folder_missing"));
    std::fs::create_dir_all(&registered).unwrap();
    write_tree(&registered, &[("again-a.txt", "a"), ("again-b.txt", "b")]);
    let after = doors_of(&rig).await.unwrap();
    assert_eq!(after.listed, ["again-a.txt", "again-b.txt"]);
    assert_eq!(after.recorded.state, RecordState::Complete);
    assert_eq!(after.recorded.files, 2);
}

/// With no act at all, the folder made again is attached within a few seconds.
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_made_again_is_attached_without_any_act() {
    let rig = rig(&[("old.txt", "old")]).await;
    let registered = rig.dir.path().join("ws");
    std::fs::remove_dir_all(&registered).unwrap();
    assert!(doors_of(&rig).await.is_err());
    std::fs::create_dir_all(&registered).unwrap();
    write_tree(&registered, &[("back.txt", "x")]);
    let held = rig.host.environment(rig.env).unwrap();
    let until = std::time::Instant::now() + PATIENCE;
    loop {
        let now = rig.host.environment(rig.env).unwrap();
        if !Arc::ptr_eq(&held, &now) {
            break;
        }
        assert!(
            std::time::Instant::now() < until,
            "the folder was not attached again"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// A link that leads outside the allowed roots is refused after the replacement as it is at a start.
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_replaced_by_a_link_outside_the_allowed_roots_is_refused() {
    let rig = rig(&[("old.txt", "old")]).await;
    let outside = tempfile::tempdir().unwrap();
    write_tree(outside.path(), &[("secret.txt", "s")]);
    let registered = rig.dir.path().join("ws");
    std::fs::remove_dir_all(&registered).unwrap();
    std::os::unix::fs::symlink(outside.path(), &registered).unwrap();
    let refused = doors_of(&rig).await;
    assert!(
        refused.is_err(),
        "the door reads a directory outside the roots"
    );
    let at_start = {
        let root = rig.dir.path().join("ws");
        let (reports, _receiver) = Reports::channel(8);
        let mut settings = HostSettings::connected(
            rig.dir.path().join("data2"),
            vec![rig.dir.path().to_path_buf()],
        );
        settings.gates = Gates::OPEN;
        let host = EnvHost::new(
            settings,
            Arc::new(SystemClock),
            reports,
            Arc::new(MemoryBlobs::new()),
            Vec::new(),
        );
        host.env_attach(&body(orch_types::new_id(), &root), &BTreeMap::new())
            .await
    };
    assert!(at_start.is_err(), "a start refuses it the same");
}

/// A project whose index is live because of what `.gitignore` leaves out: `tracked` files that are recorded and
/// forty files below `big/` that are not. The entry limit is set so that the whole tree is over it and the recorded
/// files alone are under it.
async fn a_tree_that_is_live_only_by_its_ignored_files(limit: u64) -> Rig {
    let ignored: Vec<(String, &str)> = (0..40).map(|n| (format!("big/f{n}.js"), "x")).collect();
    let mut files: Vec<(&str, &str)> = vec![
        (".gitignore", "big/\n"),
        ("keep.txt", "keep"),
        ("src/a.txt", "before"),
        ("src/b.txt", "stays"),
    ];
    files.extend(ignored.iter().map(|(path, text)| (path.as_str(), *text)));
    let rig = rig_with(&files, |_, attach| attach.workspace.index_entries = limit).await;
    assert_eq!(
        rig.facts.index,
        IndexMode::Live,
        "the whole tree is over the limit"
    );
    rig
}

fn recording_of(rig: &Rig) -> orch_link_contract::source::FsRecord {
    orch_link_contract::source::FsRecord {
        access: orch_link_contract::commands::FsAccess::roots(),
        environment_id: rig.env,
        snapshot_id: orch_types::new_id(),
        directory: String::new(),
        wait_for_indexing: true,
        kind: orch_link_contract::source::RecordKind::Turn,
        record_days: orch_envhost::file_states::DEFAULT_RECORD_DAYS,
        max_bytes: orch_envhost::file_states::DEFAULT_RECORD_MAX_BYTES,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_directory_too_big_to_index_records_the_files_it_records_and_restores_them() {
    use orch_link_contract::source::{FsRestore, FsRestorePlan, RecordState};
    // Twelve entries: the recorded files are five (a folder and four files), the whole tree is forty-six.
    let rig = a_tree_that_is_live_only_by_its_ignored_files(12).await;
    let before = recording_of(&rig);
    let first = rig.host.fs_record(&before, &rig.store).await.unwrap();
    assert_eq!(first.state, RecordState::Complete, "{first:?}");
    assert_eq!(first.files, 4, "the files `.gitignore` leaves in");
    // What a turn does: one file written, one changed in place, one removed, and one more below `big/`.
    std::fs::write(rig.root.join("src/new.txt"), "written").unwrap();
    std::fs::write(rig.root.join("src/a.txt"), "after!").unwrap();
    std::fs::remove_file(rig.root.join("keep.txt")).unwrap();
    std::fs::write(rig.root.join("big/new.js"), "ignored").unwrap();
    let after = recording_of(&rig);
    let second = rig.host.fs_record(&after, &rig.store).await.unwrap();
    assert_eq!(second.state, RecordState::Complete, "{second:?}");
    assert_eq!(second.files, 4);
    let read = |result: &orch_link_contract::source::FsRecordResult| {
        let bytes = rig.store.get_bytes(&result.manifest_blob.unwrap()).unwrap();
        manifest::parse(&bytes)
            .unwrap()
            .entries
            .into_iter()
            .map(|entry| (entry.p, entry.h))
            .collect::<BTreeMap<_, _>>()
    };
    let (was, now) = (read(&first), read(&second));
    let differing: Vec<&String> = was
        .keys()
        .chain(now.keys())
        .filter(|path| was.get(*path) != now.get(*path))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    assert_eq!(differing, ["keep.txt", "src/a.txt", "src/new.txt"]);
    assert!(
        !now.contains_key("big/new.js"),
        "what .gitignore leaves out is not recorded"
    );
    let plan = rig
        .host
        .fs_restore_plan(
            &FsRestorePlan {
                access: orch_link_contract::commands::FsAccess::roots(),
                touched: None,
                environment_id: rig.env,
                snapshot_id: before.snapshot_id,
                directory: String::new(),
                turn_id: None,
                record_days: None,
                max_bytes: None,
            },
            &rig.store,
        )
        .await
        .unwrap();
    assert_eq!(plan.paths.len(), 3, "{:?}", plan.paths);
    rig.host
        .fs_restore(
            &FsRestore {
                access: orch_link_contract::commands::FsAccess::roots(),
                work: None,
                recovery_only: None,
                environment_id: rig.env,
                job_id: orch_types::new_id(),
                snapshot_id: before.snapshot_id,
                undo_snapshot_id: orch_types::new_id(),
                plan_blob: plan.plan_blob,
                generation: rig.facts.generation,
            },
            &rig.store,
        )
        .await
        .unwrap();
    assert_eq!(
        std::fs::read(rig.root.join("src/a.txt")).unwrap(),
        b"before"
    );
    assert_eq!(std::fs::read(rig.root.join("keep.txt")).unwrap(), b"keep");
    assert!(!rig.root.join("src/new.txt").exists());
    assert!(
        rig.root.join("big/new.js").exists(),
        "files left out of recordings stay as they are"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recorded_files_that_are_themselves_over_the_entry_limit_say_so_and_not_that_the_tree_is_live()
 {
    use orch_link_contract::source::RecordState;
    // Three entries: the recorded files are five.
    let rig = a_tree_that_is_live_only_by_its_ignored_files(3).await;
    let result = rig
        .host
        .fs_record(&recording_of(&rig), &rig.store)
        .await
        .unwrap();
    assert_eq!(result.state, RecordState::Unavailable);
    assert_eq!(result.reason.as_deref(), Some("recorded_over:3"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn several_threads_that_record_a_directory_too_big_to_index_at_once_are_all_recorded() {
    use orch_link_contract::source::{FsRecord, RecordState, WorkspaceObserve};
    let rig = a_tree_that_is_live_only_by_its_ignored_files(12).await;
    // The directory has its first state.
    let begun = recording_of(&rig);
    let first = rig.host.fs_record(&begun, &rig.store).await.unwrap();
    assert_eq!(first.state, RecordState::Complete, "{first:?}");
    // Rounds as several threads make them: after a file was written, one thread's turn starts (its
    // recording, one at a time as the environment's line gives them, with no chosen wait as a turn
    // has none) while the turns of five others end at the same moment (their end observations stand
    // in no line). Every one of them asks for a walk; none takes another's answer away.
    let (mut before, mut last) = (begun.snapshot_id, first.manifest_blob);
    for round in 0..8 {
        // A text of another length each round: the change shows whatever the clock of the file system.
        std::fs::write(
            rig.root.join("src/a.txt"),
            format!("round {}", "x".repeat(round + 1)),
        )
        .unwrap();
        let request = FsRecord {
            wait_for_indexing: false,
            ..recording_of(&rig)
        };
        let ends: Vec<WorkspaceObserve> = (0..5)
            .map(|_| WorkspaceObserve {
                sealed: None,
                environment_id: rig.env,
                thread_id: orch_types::new_id(),
                turn_id: Some(orch_types::new_id()),
                before_snapshot_id: Some(before),
                directory: String::new(),
            })
            .collect();
        let (recorded, ended) = tokio::join!(
            rig.host.fs_record(&request, &rig.store),
            futures::future::join_all(
                ends.iter()
                    .map(|end| rig.host.workspace_observe(end, &rig.store))
            ),
        );
        let recorded = recorded.unwrap();
        assert_eq!(
            recorded.state,
            RecordState::Complete,
            "round {round}: {recorded:?}"
        );
        assert_ne!(
            recorded.manifest_blob, last,
            "round {round}: the file written before the asking is in the recording"
        );
        for end in ended {
            let end = end.unwrap();
            assert_eq!(
                end.end_manifest_blob, recorded.manifest_blob,
                "round {round}: every end is sealed from a walk that began after it asked: {end:?}"
            );
        }
        (before, last) = (request.snapshot_id, recorded.manifest_blob);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn re_enabling_the_shipped_recording_policy_prepares_the_next_identity_before_answering() {
    use orch_link_contract::source::{FsRecord, RecordKind, RecordState};
    let rig = rig(&[("code.txt", "before")]).await;
    let off = FsRecord {
        access: orch_link_contract::commands::FsAccess::roots(),
        environment_id: rig.env,
        snapshot_id: orch_types::new_id(),
        directory: String::new(),
        wait_for_indexing: true,
        kind: RecordKind::Turn,
        record_days: 0,
        max_bytes: orch_envhost::file_states::DEFAULT_RECORD_MAX_BYTES,
    };
    let disabled = rig.host.fs_record(&off, &rig.store).await.unwrap();
    assert_eq!(disabled.state, RecordState::Unavailable);
    assert_eq!(disabled.reason.as_deref(), Some("off"));
    let on = FsRecord {
        snapshot_id: orch_types::new_id(),
        record_days: orch_envhost::file_states::DEFAULT_RECORD_DAYS,
        ..off.clone()
    };
    let enabled = rig.host.fs_record(&on, &rig.store).await.unwrap();
    assert_eq!(enabled.state, RecordState::Complete, "{enabled:?}");
    assert_eq!(
        rig.host.fs_record(&off, &rig.store).await.unwrap(),
        disabled,
        "the previous disabled result stays immutable"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_burst_of_new_files_reaches_the_next_recording_by_their_own_paths() {
    use orch_link_contract::source::{FsRecord, RecordKind, RecordState};
    let rig = rig(&[("seed.txt", "seed")]).await;
    let ask = || FsRecord {
        access: orch_link_contract::commands::FsAccess::roots(),
        environment_id: rig.env,
        snapshot_id: orch_types::new_id(),
        directory: String::new(),
        wait_for_indexing: true,
        kind: RecordKind::Turn,
        record_days: orch_envhost::file_states::DEFAULT_RECORD_DAYS,
        max_bytes: orch_envhost::file_states::DEFAULT_RECORD_MAX_BYTES,
    };
    let first = rig.host.fs_record(&ask(), &rig.store).await.unwrap();
    assert_eq!((first.state, first.files), (RecordState::Complete, 1));
    for number in 0..300 {
        std::fs::write(
            rig.root.join(format!("burst-{number}.txt")),
            format!("burst {number}"),
        )
        .unwrap();
    }
    let began = std::time::Instant::now();
    loop {
        let recorded = rig.host.fs_record(&ask(), &rig.store).await.unwrap();
        if recorded.state == RecordState::Complete && recorded.files == 301 {
            break;
        }
        assert!(
            began.elapsed() < PATIENCE,
            "the burst did not reach a recording in time: {recorded:?}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_beyond_whole_recording_still_names_the_paths_that_changed() {
    use orch_link_contract::source::{FsRecord, RecordKind, WorkspaceObserve};
    let rig = rig(&[("project/code.txt", "before"), ("other.txt", "outside")]).await;
    let environment = rig.host.environment(rig.env).unwrap();
    let request = FsRecord {
        access: orch_link_contract::commands::FsAccess::roots(),
        environment_id: rig.env,
        snapshot_id: orch_types::new_id(),
        directory: "project".into(),
        wait_for_indexing: true,
        kind: RecordKind::Turn,
        record_days: orch_envhost::file_states::DEFAULT_RECORD_DAYS,
        max_bytes: 1,
    };
    let recorded = rig.host.fs_record(&request, &rig.store).await.unwrap();
    assert_eq!(recorded.reason.as_deref(), Some("too_large"));
    std::fs::write(rig.root.join("project/code.txt"), "after").unwrap();
    let changed = environment.files().parse("project/code.txt").unwrap();
    environment.index().observe(&[
        changed.clone(),
        changed,
        environment.files().parse("other.txt").unwrap(),
    ]);
    assert_eq!(
        rig.host.fs_record(&request, &rig.store).await.unwrap(),
        recorded,
        "a replay cannot move the starting journal cursor"
    );
    let observe = WorkspaceObserve {
        sealed: None,
        environment_id: rig.env,
        thread_id: orch_types::new_id(),
        turn_id: Some(orch_types::new_id()),
        before_snapshot_id: Some(request.snapshot_id),
        directory: request.directory,
    };
    let result = rig
        .host
        .workspace_observe(&observe, &rig.store)
        .await
        .unwrap();
    assert_eq!(result.changed_paths, Some(vec!["code.txt".to_owned()]));
    assert!(
        result.end_manifest_blob.is_none(),
        "a journal never claims whole coverage"
    );
    environment.index().lost_events();
    let lost = rig
        .host
        .workspace_observe(&observe, &rig.store)
        .await
        .unwrap();
    assert!(
        lost.changed_paths.is_none(),
        "lost notices never claim an empty change list"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_degraded_index_keeps_native_shell_edit_observations_with_scoped_coverage() {
    use orch_link_contract::source::{FsRecord, RecordKind, WorkspaceObserve};
    let rig = rig_with(&[("code", "before"), ("another", "kept")], |_, body| {
        body.workspace.index_entries = 1;
    })
    .await;
    let environment = rig.host.environment(rig.env).unwrap();
    assert!(!environment.index().state().is_full());
    let request = FsRecord {
        access: orch_link_contract::commands::FsAccess::roots(),
        environment_id: rig.env,
        snapshot_id: orch_types::new_id(),
        directory: String::new(),
        wait_for_indexing: false,
        kind: RecordKind::Turn,
        record_days: orch_envhost::file_states::DEFAULT_RECORD_DAYS,
        max_bytes: orch_envhost::file_states::DEFAULT_RECORD_MAX_BYTES,
    };
    let recorded = rig.host.fs_record(&request, &rig.store).await.unwrap();
    assert_eq!(recorded.reason.as_deref(), Some("recorded_over:1"));
    let watch_id = orch_types::new_id();
    rig.host
        .fs_list(&FsList {
            prefix: None,
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: rig.env,
            mount: None,
            path: String::new(),
            watch_id: Some(watch_id),
            watch_instance: None,
            page: None,
        })
        .await
        .unwrap();
    rig.host.fs_unwatch(&FsUnwatch { watch_id }).unwrap();
    let before = environment
        .file_changes_cursor()
        .expect("a scoped observer still has a starting cursor");
    std::fs::write(rig.root.join("code"), "a native shell edit").unwrap();
    tokio::time::timeout(PATIENCE, async {
        loop {
            if environment
                .file_changes_since(before)
                .is_some_and(|paths| paths.iter().any(|path| path.as_str() == "code"))
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the native notice is kept after metadata coverage degrades");
    let result = rig
        .host
        .workspace_observe(
            &WorkspaceObserve {
                sealed: None,
                environment_id: rig.env,
                thread_id: orch_types::new_id(),
                turn_id: Some(orch_types::new_id()),
                before_snapshot_id: Some(request.snapshot_id),
                directory: String::new(),
            },
            &rig.store,
        )
        .await
        .unwrap();
    assert!(
        result
            .changed_paths
            .as_ref()
            .is_some_and(|paths| paths.iter().any(|path| path == "code"))
    );
    assert!(
        !result.changed_paths_complete,
        "scoped native observations never promise whole-tree coverage"
    );
    assert!(result.end_manifest_blob.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sealing_a_warm_one_path_turn_uses_prepared_metadata_without_uploading_a_namespace() {
    struct NoPublication;
    #[async_trait::async_trait]
    impl orch_envhost::blobs::BlobSink for NoPublication {
        async fn missing(&self, _: &[Hash]) -> Result<Vec<Hash>, BlobError> {
            panic!("sealing cannot inspect remote content")
        }
        async fn put(
            &self,
            _: Hash,
            _: i64,
            _: &mut dyn orch_envhost::blobs::BlobReader,
        ) -> Result<(), BlobError> {
            panic!("sealing cannot upload a directory-sized namespace")
        }
    }
    use orch_link_contract::source::{FsRecord, RecordKind, RecordState, WorkspaceObserve};
    let rig = rig(&[("code", "before")]).await;
    let ask = || FsRecord {
        access: orch_link_contract::commands::FsAccess::roots(),
        environment_id: rig.env,
        snapshot_id: orch_types::new_id(),
        directory: String::new(),
        wait_for_indexing: true,
        kind: RecordKind::Turn,
        record_days: 7,
        max_bytes: 1_048_576,
    };
    let first = ask();
    assert_eq!(
        rig.host.fs_record(&first, &rig.store).await.unwrap().state,
        RecordState::Complete
    );
    std::fs::write(rig.root.join("code"), "one changed path").unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let prepared = rig.host.fs_record(&ask(), &rig.store).await.unwrap();
    assert_eq!(prepared.state, RecordState::Complete);
    let body: WorkspaceObserve = serde_json::from_value(serde_json::json!({
        "environment_id": rig.env, "thread_id": orch_types::new_id(), "turn_id": orch_types::new_id(),
        "before_snapshot_id": first.snapshot_id, "directory": ""
    })).unwrap();
    let sealed = rig
        .host
        .workspace_observe(&body, &NoPublication)
        .await
        .unwrap();
    assert_eq!(sealed.end_manifest_blob, prepared.manifest_blob);
}

impl Drop for Rig {
    /// A test that fails half way leaves no shell behind: each is closed with everything it started.
    fn drop(&mut self) {
        for environment in self.host.environments() {
            if tokio::runtime::Handle::try_current().is_ok() {
                tokio::task::block_in_place(|| {
                    tokio::runtime::Handle::current().block_on(environment.terminals().close_all());
                });
            }
        }
    }
}

impl Rig {
    fn list(&self, path: &str) -> FsList {
        FsList {
            prefix: None,
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: self.env,
            mount: None,
            path: path.to_owned(),
            watch_id: None,
            watch_instance: None,
            page: None,
        }
    }

    async fn names(&self, path: &str) -> Vec<String> {
        let listed = tokio::time::timeout(PATIENCE, async {
            loop {
                match self.host.fs_list(&self.list(path)).await {
                    Err(HostError::Changed(_) | HostError::Stale { .. }) => {
                        tokio::task::yield_now().await
                    }
                    result => break result.unwrap(),
                }
            }
        })
        .await
        .expect("a fresh directory observation settles within the fixture patience");
        let mut names: Vec<String> = listed
            .entries
            .iter()
            .map(|entry| entry.name.clone())
            .collect();
        names.sort();
        names
    }

    /// The next report the test is interested in; fails if none comes.
    async fn report(&mut self, what: &str, mut wanted: impl FnMut(&Report) -> bool) -> Report {
        let deadline = tokio::time::Instant::now() + PATIENCE;
        loop {
            let reported = tokio::time::timeout_at(deadline, self.reports.recv())
                .await
                .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
                .expect("the host stopped reporting");
            assert_eq!(reported.environment_id, self.env);
            if wanted(&reported.report) {
                return reported.report;
            }
        }
    }

    /// Fails if a report the test is interested in comes within the quiet time.
    async fn no_report(&mut self, what: &str, mut unwanted: impl FnMut(&Report) -> bool) {
        let deadline = tokio::time::Instant::now() + QUIET;
        while let Ok(Some(reported)) = tokio::time::timeout_at(deadline, self.reports.recv()).await
        {
            assert!(
                !unwanted(&reported.report),
                "unexpected {what}: {:?}",
                reported.report
            );
        }
    }

    fn store_text(&self, text: &str) -> Hash {
        self.store.insert(text.as_bytes().to_vec())
    }

    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.root.join(path)).unwrap()
    }
}

fn git_exists() -> bool {
    std::process::Command::new("git")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
}

fn code_of<T: std::fmt::Debug>(result: Result<T, HostError>) -> ErrorCode {
    result.unwrap_err().code()
}

// ---------------------------------------------------------------------------------------------
// Attaching

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn attaching_an_environment_says_where_it_is_and_what_it_can_do() {
    let rig = rig(&[("src/main.rs", "fn main() {}\n")]).await;
    let facts = &rig.facts;
    assert_eq!(facts.workspace_root, rig.root.to_string_lossy());
    let expected_os = if cfg!(windows) {
        Os::Windows
    } else if cfg!(target_os = "macos") {
        Os::Macos
    } else {
        Os::Linux
    };
    assert_eq!(facts.os, expected_os);
    assert_eq!(
        facts.path_style,
        if cfg!(windows) {
            PathStyle::Windows
        } else {
            PathStyle::Posix
        }
    );
    // Before anything is written here: a file the watcher reports starts the first pass over the
    // files, after which the environment says more of its recording than it did at the attachment.
    assert_eq!(rig.host.environment(rig.env).unwrap().facts(), rig.facts);
    std::fs::write(rig.root.join("CaseProbe"), "case probe").unwrap();
    assert_eq!(facts.case_sensitive, !rig.root.join("caseprobe").exists());
    assert_eq!(facts.index, IndexMode::Full);
    assert_eq!(facts.suspend, cfg!(unix));
    assert_eq!(facts.generation, 7);
    assert_eq!(facts.git, git_exists());
    assert!(!facts.shell.path.is_empty(), "a person gets a shell");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_managed_units_manifest_and_live_facts_use_the_generation_sent_when_attaching() {
    let mut rig = rig_with(&[("code.txt", "generation two")], |settings, attach| {
        settings.generation = 0;
        attach.data_generation = Some(2);
        settings.managed = Some(orch_envhost::environment::ManagedPlaces {
            workspace_root: PathBuf::from(attach.workspace_root.as_ref().unwrap()),
            home: Some(settings.data_dir.join("unit-home")),
            mounts_file: None,
            tools_dir: None,
            mounts_enforced: false,
        });
    })
    .await;
    assert_eq!(rig.facts.generation, 2);
    let Report::Manifest(published) = rig
        .report("the generation-bound initial manifest", |report| {
            matches!(report, Report::Manifest(_))
        })
        .await
    else {
        unreachable!()
    };
    let automatic =
        manifest::parse(&rig.store.get_bytes(&published.manifest_blob).unwrap()).unwrap();
    assert_eq!(automatic.header.generation, 2);
    let current = rig
        .host
        .fs_manifest(
            &FsManifest {
                access: orch_link_contract::commands::FsAccess::roots(),
                environment_id: rig.env,
                selection: Selection::default(),
            },
            &rig.store,
        )
        .await
        .unwrap();
    let explicit = manifest::parse(&rig.store.get_bytes(&current.manifest_blob).unwrap()).unwrap();
    assert_eq!(explicit.header.generation, 2);
    rig.host.before_offline().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_capture_after_managed_reattachment_keeps_generation_two_and_its_actual_workspace_bytes()
{
    use orch_link_contract::source::{FsRecord, RecordKind, RecordState};
    let mut rig = rig_with(&[("code.txt", "generation one")], |settings, attach| {
        settings.generation = 0;
        attach.data_generation = Some(1);
        settings.managed = Some(orch_envhost::environment::ManagedPlaces {
            workspace_root: PathBuf::from(attach.workspace_root.as_ref().unwrap()),
            home: Some(settings.data_dir.join("unit-home")),
            mounts_file: None,
            tools_dir: None,
            mounts_enforced: false,
        });
    })
    .await;
    assert_eq!(rig.facts.generation, 1);
    rig.report("the first generation's manifest", |report| {
        matches!(report, Report::Manifest(_))
    })
    .await;
    rig.host
        .env_detach(&EnvDetach {
            environment_id: rig.env,
        })
        .await
        .unwrap();
    std::fs::write(rig.root.join("code.txt"), b"generation two").unwrap();
    let mut attach = body(rig.env, &rig.root);
    attach.data_generation = Some(2);
    rig.facts = rig
        .host
        .env_attach(&attach, &BTreeMap::new())
        .await
        .unwrap();
    assert_eq!(rig.facts.generation, 2);
    assert_eq!(rig.host.environment(rig.env).unwrap().facts().generation, 2);
    let store = rig.store.clone();
    rig.report("the reattached generation's manifest", |report| {
        matches!(report, Report::Manifest(published)
            if manifest::parse(&store.get_bytes(&published.manifest_blob).unwrap()).unwrap().header.generation == 2)
    })
    .await;
    let captured = rig
        .host
        .fs_record(
            &FsRecord {
                access: orch_link_contract::commands::FsAccess::roots(),
                environment_id: rig.env,
                snapshot_id: orch_types::new_id(),
                directory: String::new(),
                wait_for_indexing: true,
                kind: RecordKind::Turn,
                record_days: orch_envhost::file_states::DEFAULT_RECORD_DAYS,
                max_bytes: orch_envhost::file_states::DEFAULT_RECORD_MAX_BYTES,
            },
            &rig.store,
        )
        .await
        .unwrap();
    assert_eq!(captured.state, RecordState::Complete);
    let blob = captured
        .manifest_blob
        .expect("a complete capture has its manifest");
    let recorded = manifest::parse(&rig.store.get_bytes(&blob).unwrap()).unwrap();
    assert_eq!(recorded.header.generation, 2);
    assert!(
        recorded
            .entries
            .iter()
            .any(|entry| { entry.p == "code.txt" && entry.h == Some(Hash::of(b"generation two")) })
    );
    rig.host.before_offline().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_root_the_machines_owner_does_not_offer_is_refused_however_it_is_spelled() {
    let dir = tempfile::tempdir().unwrap();
    let offered = dir.path().join("offered");
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(offered.join("ws")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    symlink_directory(&outside, &offered.join("link"));
    let settings = HostSettings::connected(dir.path().join("data"), vec![offered.clone()]);
    let (reports, _receiver) = Reports::channel(16);
    let host = EnvHost::new(
        settings,
        Arc::new(SystemClock),
        reports,
        Arc::new(MemoryBlobs::new()),
        Vec::new(),
    );

    for spelled in [
        outside.clone(),
        offered.join("..").join("outside"),
        offered.join("link"),
        dir.path().to_path_buf(),
    ] {
        let attach = body(orch_types::new_id(), &spelled);
        assert_eq!(
            code_of(host.env_attach(&attach, &BTreeMap::new()).await),
            ErrorCode::PolicyRootNotAllowed,
            "{} is not offered",
            spelled.display()
        );
    }
    let missing = body(orch_types::new_id(), &offered.join("nowhere"));
    assert!(host.env_attach(&missing, &BTreeMap::new()).await.is_err());
    let inside = body(orch_types::new_id(), &offered.join("ws"));
    assert!(host.env_attach(&inside, &BTreeMap::new()).await.is_ok());
    assert!(host.environment(inside.environment_id).is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tree_above_the_entry_limit_is_listed_live_and_not_indexed() {
    let files: Vec<(String, &str)> = (1..=3)
        .flat_map(|d| (0..10).map(move |f| (format!("d{d}/f{f}.txt"), "x")))
        .collect();
    let refs: Vec<(&str, &str)> = files
        .iter()
        .map(|(path, text)| (path.as_str(), *text))
        .collect();
    let mut rig = rig_with(&refs, |_, attach| attach.workspace.index_entries = 10).await;
    assert_eq!(
        rig.facts.index,
        IndexMode::Live,
        "thirty-three entries do not fit in ten"
    );
    let environment = rig.host.environment(rig.env).unwrap();
    assert!(
        !environment.index().is_empty(),
        "bounded partial metadata survives"
    );

    assert_eq!(
        rig.names("d2").await.len(),
        10,
        "it is listed from the file system as it is now"
    );
    let whole = FsManifest {
        access: orch_link_contract::commands::FsAccess::roots(),
        environment_id: rig.env,
        selection: Selection::default(),
    };
    assert_eq!(
        code_of(rig.host.fs_manifest(&whole, &rig.store).await),
        ErrorCode::Unsupported,
        "the whole of it is not listed in one go"
    );
    let part = FsManifest {
        access: orch_link_contract::commands::FsAccess::roots(),
        environment_id: rig.env,
        selection: Selection {
            include: vec!["d1".into()],
            exclude: vec![],
        },
    };
    assert_eq!(
        rig.host
            .fs_manifest(&part, &rig.store)
            .await
            .unwrap()
            .file_count,
        10
    );

    rig.host.turn_completed(rig.env);
    rig.no_report("manifest", |report| matches!(report, Report::Manifest(_)))
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tree_that_grows_past_the_entry_limit_after_attaching_turns_live_and_says_so() {
    let mut rig = rig_with(&[("a.txt", "1")], |_, attach| {
        attach.workspace.index_entries = 5
    })
    .await;
    assert_eq!(rig.facts.index, IndexMode::Full);
    // The first manifest of a small tree is not held back.
    rig.report("the first manifest", |report| {
        matches!(report, Report::Manifest(_))
    })
    .await;
    for n in 0..10 {
        std::fs::write(rig.root.join(format!("more{n}.txt")), "x").unwrap();
    }
    let report = rig
        .report(
            "the facts of a tree that is live now",
            |report| matches!(report, Report::Facts(facts) if facts.index == IndexMode::Live),
        )
        .await;
    let Report::Facts(facts) = report else {
        unreachable!()
    };
    assert_eq!(facts.index, IndexMode::Live);
    assert_eq!(
        rig.host.environment(rig.env).unwrap().facts().index,
        IndexMode::Live
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn broken_exclusions_leave_the_environment_available_and_explain_why_its_files_are_not_served()
 {
    let rig = rig(&[
        (".orch_ignore", "[z-a]\n"),
        ("hidden.txt", "do not return this"),
    ])
    .await;
    let problem = rig
        .facts
        .exclusion_problem
        .as_ref()
        .expect("the rules problem is reported");
    assert_eq!(problem.path, ".orch_ignore");
    assert_eq!(problem.line, Some(1));
    let error = rig
        .host
        .fs_stat(&FsStat {
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: rig.env,
            mount: None,
            path: "hidden.txt".to_owned(),
        })
        .await
        .unwrap_err();
    assert!(error.to_string().contains(".orch_ignore"));
    assert!(
        rig.host
            .fs_stat(&FsStat {
                access: orch_link_contract::commands::FsAccess::roots(),
                environment_id: rig.env,
                mount: None,
                path: ".orch_ignore".to_owned()
            })
            .await
            .is_ok(),
        "the environment and its broken control file remain available for correction"
    );
}

// ---------------------------------------------------------------------------------------------
// Files

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_is_listed_described_and_fetched_into_the_store_once() {
    let rig = rig(&[
        ("src/main.rs", "fn main() {}\n"),
        ("README.md", "# readme\n"),
    ])
    .await;
    assert_eq!(rig.names("").await, ["README.md", "src"]);
    let stat = rig
        .host
        .fs_stat(&FsStat {
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: rig.env,
            mount: None,
            path: "src/main.rs".into(),
        })
        .await
        .unwrap();
    assert_eq!(stat.entry.size, 13);
    assert!(stat.is_text);

    let fetch = FsFetch {
        access: orch_link_contract::commands::FsAccess::roots(),
        environment_id: rig.env,
        mount: None,
        path: "src/main.rs".into(),
        expect: None,
        max_bytes: None,
    };
    let first = rig.host.fs_fetch(&fetch, &rig.store).await.unwrap();
    assert_eq!(first.hash, Hash::of(b"fn main() {}\n"));
    let times_up = || {
        rig.store
            .uploads()
            .iter()
            .filter(|hash| **hash == first.hash)
            .count()
    };
    assert_eq!(times_up(), 1);
    let again = rig.host.fs_fetch(&fetch, &rig.store).await.unwrap();
    assert_eq!(again.hash, first.hash);
    assert_eq!(times_up(), 1, "the store has it, so nothing goes up again");

    let wrong = FsFetch {
        expect: Some(orch_link_contract::commands::FileVersion {
            size: 1,
            mtime_ns: 1,
        }),
        ..fetch
    };
    assert_eq!(
        code_of(rig.host.fs_fetch(&wrong, &rig.store).await),
        ErrorCode::Changed,
        "a file that is not the version expected is not fetched"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_path_that_leaves_the_workspace_reaches_nothing_whatever_the_command() {
    let rig = rig(&[("inside.txt", "inside")]).await;
    std::fs::write(rig.dir.path().join("outside.txt"), "outside").unwrap();
    symlink_file(Path::new("../outside.txt"), &rig.root.join("escape.txt"));
    symlink_directory(rig.dir.path(), &rig.root.join("up"));
    let blob = rig.store_text("changed");
    let env = rig.env;

    // Spelled to go out, or going out through a link on the way: no command gets anywhere.
    for path in [
        "../outside.txt",
        "/etc/passwd",
        "a/../../outside.txt",
        "up/outside.txt",
        "up/ws/inside.txt",
    ] {
        let stat = rig
            .host
            .fs_stat(&FsStat {
                access: orch_link_contract::commands::FsAccess::roots(),
                environment_id: env,
                mount: None,
                path: path.into(),
            })
            .await;
        let fetch = rig
            .host
            .fs_fetch(
                &FsFetch {
                    access: orch_link_contract::commands::FsAccess::roots(),
                    environment_id: env,
                    mount: None,
                    path: path.into(),
                    expect: None,
                    max_bytes: None,
                },
                &rig.store,
            )
            .await;
        let write = rig
            .host
            .fs_write(
                &FsWrite {
                    access: orch_link_contract::commands::FsAccess::roots(),
                    work: None,
                    environment_id: env,
                    path: path.into(),
                    blob,
                    mode: None,
                    expected_hash: None,
                },
                &rig.store,
            )
            .await;
        let remove = rig
            .host
            .fs_remove(&FsRemove {
                access: orch_link_contract::commands::FsAccess::roots(),
                environment_id: env,
                path: path.into(),
                recursive: true,
            })
            .await;
        let rename = rig
            .host
            .fs_rename(&FsRename {
                access: orch_link_contract::commands::FsAccess::roots(),
                environment_id: env,
                from: "inside.txt".into(),
                to: path.into(),
            })
            .await;
        let copy = rig
            .host
            .fs_copy(&FsCopy {
                access: orch_link_contract::commands::FsAccess::roots(),
                environment_id: env,
                from: path.into(),
                to: "copy.txt".into(),
            })
            .await;
        let mkdir = rig
            .host
            .fs_mkdir(&FsMkdir {
                access: orch_link_contract::commands::FsAccess::roots(),
                environment_id: env,
                path: format!("{path}/dir"),
            })
            .await;
        assert!(
            stat.is_err()
                && fetch.is_err()
                && write.is_err()
                && remove.is_err()
                && rename.is_err()
                && copy.is_err()
                && mkdir.is_err(),
            "{path} must reach nothing"
        );
    }
    assert_eq!(
        std::fs::read_to_string(rig.dir.path().join("outside.txt")).unwrap(),
        "outside",
        "nothing outside was written or removed"
    );
    assert_eq!(rig.read("inside.txt"), "inside");
    assert!(!rig.root.join("copy.txt").exists());
    assert!(!rig.dir.path().join("dir").exists());

    // A link that is the last component and leaves the workspace is a link and no more: it is
    // described, but nothing is read or written through it.
    let described = rig
        .host
        .fs_stat(&FsStat {
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: env,
            mount: None,
            path: "escape.txt".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        described.entry.link_target.as_deref(),
        Some("../outside.txt")
    );
    assert_eq!(
        code_of(
            rig.host
                .fs_fetch(
                    &FsFetch {
                        access: orch_link_contract::commands::FsAccess::roots(),
                        environment_id: env,
                        mount: None,
                        path: "escape.txt".into(),
                        expect: None,
                        max_bytes: None,
                    },
                    &rig.store
                )
                .await
        ),
        ErrorCode::NotFound
    );
    let write = FsWrite {
        access: orch_link_contract::commands::FsAccess::roots(),
        work: None,
        environment_id: env,
        path: "escape.txt".into(),
        blob,
        mode: None,
        expected_hash: None,
    };
    assert_eq!(
        code_of(rig.host.fs_write(&write, &rig.store).await),
        ErrorCode::NotFound
    );
    assert_eq!(
        std::fs::read_to_string(rig.dir.path().join("outside.txt")).unwrap(),
        "outside"
    );
    // Removing it removes the link, not the file it points to.
    rig.host
        .fs_remove(&FsRemove {
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: env,
            path: "escape.txt".into(),
            recursive: false,
        })
        .await
        .unwrap();
    assert!(std::fs::symlink_metadata(rig.root.join("escape.txt")).is_err());
    assert_eq!(
        std::fs::read_to_string(rig.dir.path().join("outside.txt")).unwrap(),
        "outside"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_write_over_a_newer_version_is_refused_and_leaves_the_file_as_it_was() {
    let rig = rig(&[("notes.txt", "version one")]).await;
    let env = rig.env;
    let fetch = FsFetch {
        access: orch_link_contract::commands::FsAccess::roots(),
        environment_id: env,
        mount: None,
        path: "notes.txt".into(),
        expect: None,
        max_bytes: None,
    };
    let seen = rig.host.fs_fetch(&fetch, &rig.store).await.unwrap().hash;
    // Somebody else saves a newer version after the writer looked.
    std::fs::write(rig.root.join("notes.txt"), "version two, by someone else").unwrap();
    let blob = rig.store_text("version three");

    let write = |expected| FsWrite {
        access: orch_link_contract::commands::FsAccess::roots(),
        work: None,
        environment_id: env,
        path: "notes.txt".into(),
        blob,
        mode: None,
        expected_hash: expected,
    };
    let refused = rig
        .host
        .fs_write(&write(Some(ExpectedHash::Is(seen))), &rig.store)
        .await
        .unwrap_err();
    assert_eq!(refused.code(), ErrorCode::Conflict);
    let wire = serde_json::to_value(refused.command_error()).unwrap();
    assert_eq!(
        wire["details"]["current"]["hash"],
        serde_json::json!(Hash::of(b"version two, by someone else"))
    );
    let HostError::Stale { current } = &refused else {
        panic!("expected a stale write, got {refused:?}")
    };
    assert_eq!(
        current.as_ref().and_then(|stat| stat.hash),
        Some(Hash::of(b"version two, by someone else")),
        "the writer is told what is there now"
    );
    assert_eq!(
        rig.read("notes.txt"),
        "version two, by someone else",
        "the newer version is untouched"
    );
    let leftovers: Vec<_> = std::fs::read_dir(&rig.root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(
        leftovers,
        ["notes.txt"],
        "no half-written file stays behind"
    );

    assert_eq!(
        rig.host
            .fs_write(&write(Some(ExpectedHash::Absent)), &rig.store)
            .await
            .unwrap_err()
            .code(),
        ErrorCode::Conflict,
        "'must not exist' does not hold either"
    );
    let now = Hash::of(b"version two, by someone else");
    rig.host
        .fs_write(&write(Some(ExpectedHash::Is(now))), &rig.store)
        .await
        .unwrap();
    assert_eq!(rig.read("notes.txt"), "version three");
}

/// A store that gives half of what it was asked for and then stops.
struct CutOff;

#[async_trait::async_trait]
impl BlobSource for CutOff {
    async fn get(&self, _hash: Hash, target: &mut dyn BlobWriter) -> Result<i64, BlobError> {
        target
            .write(0, bytes::Bytes::from_static(b"half of the new"))
            .await
            .map_err(|error| BlobError::Local(error.to_string()))?;
        Err(BlobError::StoodStill)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_write_that_is_cut_off_leaves_the_old_file_whole() {
    let rig = rig(&[("notes.txt", "the old content, whole")]).await;
    let write = FsWrite {
        access: orch_link_contract::commands::FsAccess::roots(),
        work: None,
        environment_id: rig.env,
        path: "notes.txt".into(),
        blob: Hash::of(b"half of the new content"),
        mode: None,
        expected_hash: None,
    };
    assert!(rig.host.fs_write(&write, &CutOff).await.is_err());
    assert_eq!(rig.read("notes.txt"), "the old content, whole");
    assert_eq!(
        std::fs::read_dir(&rig.root).unwrap().count(),
        1,
        "the part that arrived is gone"
    );

    let fresh = FsWrite {
        work: None,
        path: "created/new.txt".into(),
        expected_hash: Some(ExpectedHash::Absent),
        ..write
    };
    assert!(rig.host.fs_write(&fresh, &CutOff).await.is_err());
    assert!(
        !rig.root.join("created/new.txt").exists(),
        "a file that was never whole never exists"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ignored_file_is_neither_listed_nor_fetched_nor_snapshotted() {
    let rig = rig_with(
        &[
            ("src/lib.rs", "pub fn f() {}"),
            ("target/debug/big.o", "object"),
            ("keep.txt", "kept"),
            ("secret.env", "KEY=1"),
        ],
        |_, attach| {
            attach.ignore = vec!["target/".into(), "*.env".into()];
        },
    )
    .await;
    assert_eq!(rig.names("").await, ["keep.txt", "src"]);
    assert_eq!(
        code_of(
            rig.host
                .fs_stat(&FsStat {
                    access: orch_link_contract::commands::FsAccess::roots(),
                    environment_id: rig.env,
                    mount: None,
                    path: "secret.env".into()
                })
                .await
        ),
        ErrorCode::Ignored
    );
    let fetch = FsFetch {
        access: orch_link_contract::commands::FsAccess::roots(),
        environment_id: rig.env,
        mount: None,
        path: "target/debug/big.o".into(),
        expect: None,
        max_bytes: None,
    };
    assert_eq!(
        code_of(rig.host.fs_fetch(&fetch, &rig.store).await),
        ErrorCode::Ignored
    );

    let snapshot = FsSnapshot {
        access: orch_link_contract::commands::FsAccess::roots(),
        work: None,
        environment_id: rig.env,
        job_id: orch_types::new_id(),
        selection: Selection::default(),
    };
    let result = rig
        .host
        .fs_snapshot(&snapshot, &rig.store, &ProgressLog::new())
        .await
        .unwrap();
    let listed = manifest::parse(&rig.store.get_bytes(&result.manifest_blob).unwrap()).unwrap();
    let paths: Vec<&str> = listed
        .entries
        .iter()
        .map(|entry| entry.p.as_str())
        .collect();
    assert!(
        paths
            .iter()
            .all(|path| !path.starts_with("target") && !path.ends_with(".env")),
        "{paths:?}"
    );
    assert_eq!(result.file_count, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_gates_decide_whether_a_remote_may_change_files_and_open_shells() {
    let rig = rig_with(&[("a.txt", "a")], |settings, _| {
        settings.gates = Gates::CLOSED
    })
    .await;
    let env = rig.env;
    let blob = rig.store_text("b");
    let attempts = [
        code_of(
            rig.host
                .fs_write(
                    &FsWrite {
                        access: orch_link_contract::commands::FsAccess::roots(),
                        work: None,
                        environment_id: env,
                        path: "b.txt".into(),
                        blob,
                        mode: None,
                        expected_hash: None,
                    },
                    &rig.store,
                )
                .await,
        ),
        code_of(
            rig.host
                .fs_mkdir(&FsMkdir {
                    access: orch_link_contract::commands::FsAccess::roots(),
                    environment_id: env,
                    path: "dir".into(),
                })
                .await,
        ),
        code_of(
            rig.host
                .fs_rename(&FsRename {
                    access: orch_link_contract::commands::FsAccess::roots(),
                    environment_id: env,
                    from: "a.txt".into(),
                    to: "c.txt".into(),
                })
                .await,
        ),
        code_of(
            rig.host
                .fs_copy(&FsCopy {
                    access: orch_link_contract::commands::FsAccess::roots(),
                    environment_id: env,
                    from: "a.txt".into(),
                    to: "d.txt".into(),
                })
                .await,
        ),
        code_of(
            rig.host
                .fs_remove(&FsRemove {
                    access: orch_link_contract::commands::FsAccess::roots(),
                    environment_id: env,
                    path: "a.txt".into(),
                    recursive: false,
                })
                .await,
        ),
    ];
    assert!(
        attempts
            .iter()
            .all(|code| *code == ErrorCode::PolicyRemoteWriteDisabled),
        "{attempts:?}"
    );
    assert_eq!(rig.names("").await, ["a.txt"], "nothing changed");
    let open = PtyOpen {
        environment_id: env,
        terminal_id: orch_types::new_id(),
        cols: 80,
        rows: 24,
        cwd: String::new(),
        record: false,
    };
    assert_eq!(
        code_of(rig.host.pty_open(&open).await),
        ErrorCode::Unsupported
    );

    // The machine's owner changes the gates while the host runs.
    rig.host.set_policy(
        Gates {
            files_reach: orch_link_contract::policy::FileReach::Machine,
            remote_write: true,
            deliver_files: false,
            terminal: false,
            browser: false,
            vnc: false,
        },
        Some(vec![rig.dir.path().to_path_buf()]),
        None,
        orch_envhost::mcp::McpGates {
            import: true,
            add: false,
        },
    );
    rig.host
        .fs_mkdir(&FsMkdir {
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: env,
            path: "dir".into(),
        })
        .await
        .unwrap();
    assert!(rig.root.join("dir").is_dir());
    assert_eq!(
        code_of(rig.host.pty_open(&open).await),
        ErrorCode::Unsupported,
        "shells stay off"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_directory_of_a_thread_is_made_with_an_orch_directory_that_a_repository_does_not_list()
{
    let rig = rig(&[("web/app/index.html", "<html>")]).await;
    let made = rig.host.thread_directory(rig.env, "web/app").await.unwrap();
    assert_eq!(made.path.to_string(), "web/app");
    assert_eq!(made.orch.to_string(), "web/app/.orch");
    assert_eq!(rig.read("web/app/.orch/.gitignore"), "*\n");
    assert_eq!(
        rig.names("web/app").await,
        [".orch", "index.html"],
        ".orch is visible in Orch"
    );
    // Again, and a thread that shares the directory: nothing changes.
    rig.host.thread_directory(rig.env, "web/app").await.unwrap();
    assert_eq!(rig.read("web/app/.orch/.gitignore"), "*\n");
    // Not inside an .orch, and not out of the workspace.
    assert!(
        rig.host
            .thread_directory(rig.env, "web/app/.orch")
            .await
            .is_err()
    );
    assert!(
        rig.host
            .thread_directory(rig.env, "../elsewhere")
            .await
            .is_err()
    );
    assert!(!rig.dir.path().join("elsewhere").exists());

    let closed = rig_with(&[], |settings, _| settings.gates = Gates::CLOSED).await;
    assert_eq!(
        code_of(closed.host.thread_directory(closed.env, "work").await),
        ErrorCode::PolicyRemoteWriteDisabled
    );
    assert!(!closed.root.join("work").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn files_are_made_moved_copied_and_removed_inside_the_workspace() {
    let rig = rig(&[("a/one.txt", "1"), ("a/two.txt", "2")]).await;
    let env = rig.env;
    rig.host
        .fs_mkdir(&FsMkdir {
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: env,
            path: "b/c".into(),
        })
        .await
        .unwrap();
    rig.host
        .fs_copy(&FsCopy {
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: env,
            from: "a".into(),
            to: "b/c/a2".into(),
        })
        .await
        .unwrap();
    rig.host
        .fs_rename(&FsRename {
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: env,
            from: "a/one.txt".into(),
            to: "b/one.txt".into(),
        })
        .await
        .unwrap();
    assert_eq!(rig.names("b").await, ["c", "one.txt"]);
    assert_eq!(rig.names("b/c/a2").await, ["one.txt", "two.txt"]);
    assert_eq!(
        code_of(
            rig.host
                .fs_remove(&FsRemove {
                    access: orch_link_contract::commands::FsAccess::roots(),
                    environment_id: env,
                    path: "b".into(),
                    recursive: false
                })
                .await
        ),
        ErrorCode::Conflict,
        "a directory with things in it is not removed unless it is asked to"
    );
    rig.host
        .fs_remove(&FsRemove {
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: env,
            path: "b".into(),
            recursive: true,
        })
        .await
        .unwrap();
    assert_eq!(rig.names("").await, ["a"]);
}

// ---------------------------------------------------------------------------------------------
// Snapshots and moves

fn tree_of(root: &Path) -> BTreeMap<String, String> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        entries.sort();
        for path in entries {
            let relative = path
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            #[cfg(windows)]
            let relative = relative.replace('\\', "/");
            let meta = std::fs::symlink_metadata(&path).unwrap();
            let kind = if meta.file_type().is_symlink() {
                format!("link -> {}", std::fs::read_link(&path).unwrap().display())
            } else if meta.is_dir() {
                walk(base, &path, out);
                "dir".to_owned()
            } else {
                #[cfg(unix)]
                let permissions = {
                    use std::os::unix::fs::PermissionsExt;
                    format!("{:o}", meta.permissions().mode() & 0o777)
                };
                #[cfg(windows)]
                let permissions = if meta.permissions().readonly() {
                    "read-only"
                } else {
                    "writable"
                };
                format!(
                    "file {} {}",
                    permissions,
                    Hash::of(&std::fs::read(&path).unwrap())
                )
            };
            out.insert(relative, kind);
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_snapshot_uploads_only_what_the_store_lacks_and_materializes_to_an_equal_tree() {
    let rig = rig_with(
        &[
            ("src/lib.rs", "pub fn f() {}\n"),
            ("docs/readme.md", "# docs\n"),
            ("data/blob.bin", &"0123456789abcdef".repeat(200_000)),
            ("target/junk", "ignored"),
        ],
        |_, attach| attach.ignore = vec!["target/".into()],
    )
    .await;
    std::fs::create_dir(rig.root.join("empty")).unwrap();
    std::fs::create_dir_all(rig.root.join("bin")).unwrap();
    std::fs::write(rig.root.join("bin/run.sh"), "#!/bin/sh\necho hi\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            rig.root.join("bin/run.sh"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
    }
    symlink_file(Path::new("src/lib.rs"), &rig.root.join("link"));

    let progress = ProgressLog::new();
    let snapshot = FsSnapshot {
        access: orch_link_contract::commands::FsAccess::roots(),
        work: None,
        environment_id: rig.env,
        job_id: orch_types::new_id(),
        selection: Selection::default(),
    };
    let first = rig
        .host
        .fs_snapshot(&snapshot, &rig.store, &progress)
        .await
        .unwrap();
    assert_eq!(
        first.file_count, 4,
        "four files; the ignored one is not among them"
    );
    assert!(
        first.uploaded_bytes >= 3_200_000,
        "everything went up the first time"
    );
    let uploads_after_first = rig.store.uploads().len();
    let mut as_snapshotted = tree_of(&rig.root);
    as_snapshotted.remove("target");
    as_snapshotted.remove("target/junk");
    assert!(
        !progress.reports().is_empty(),
        "the job reported its progress"
    );
    assert_eq!(progress.reports().last().unwrap().percent, 100);

    // One small file changes: only it and the new list go up.
    std::fs::write(rig.root.join("docs/readme.md"), "# docs, edited\n").unwrap();
    let second = rig
        .host
        .fs_snapshot(&snapshot, &rig.store, &ProgressLog::new())
        .await
        .unwrap();
    assert_eq!(
        rig.store.uploads().len(),
        uploads_after_first + 2,
        "the changed file and the new list; the big file stays where it is"
    );
    let list_bytes =
        i64::try_from(rig.store.get_bytes(&second.manifest_blob).unwrap().len()).unwrap();
    assert_eq!(
        second.uploaded_bytes,
        15 + list_bytes,
        "the changed file's bytes and the list's"
    );
    assert_ne!(second.manifest_blob, first.manifest_blob);

    // The list of the first snapshot becomes the tree of another environment, equal to the first one as it was then.
    let other = orch_types::new_id();
    let other_root = rig.dir.path().join("other");
    std::fs::create_dir_all(&other_root).unwrap();
    rig.host
        .env_attach(&body(other, &other_root), &BTreeMap::new())
        .await
        .unwrap();
    let materialize = FsMaterialize {
        access: orch_link_contract::commands::FsAccess::roots(),
        work: None,
        environment_id: other,
        job_id: None,
        manifest_blob: first.manifest_blob,
        target_root: String::new(),
        purpose: MaterializePurpose::Move,
    };
    let report = rig
        .host
        .fs_materialize(&materialize, &rig.store, &ProgressLog::new())
        .await
        .unwrap();
    assert_eq!(report.files, 4);
    assert_eq!(
        tree_of(&other_root.canonicalize().unwrap()),
        as_snapshotted,
        "the trees are equal, including modes, links and empty directories"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_list_of_files_from_the_store_that_is_not_what_it_claims_to_be_writes_nothing() {
    let rig = rig(&[]).await;
    let junk = rig.store_text("this is no list of files");
    let materialize = FsMaterialize {
        access: orch_link_contract::commands::FsAccess::roots(),
        work: None,
        environment_id: rig.env,
        job_id: None,
        manifest_blob: junk,
        target_root: String::new(),
        purpose: MaterializePurpose::Move,
    };
    assert!(
        rig.host
            .fs_materialize(&materialize, &rig.store, &ProgressLog::new())
            .await
            .is_err()
    );
    assert_eq!(std::fs::read_dir(&rig.root).unwrap().count(), 0);
    let absent = FsMaterialize {
        work: None,
        manifest_blob: Hash::of(b"not in the store"),
        ..materialize
    };
    assert!(
        rig.host
            .fs_materialize(&absent, &rig.store, &ProgressLog::new())
            .await
            .is_err()
    );
}

// ---------------------------------------------------------------------------------------------
// Watching and manifests

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_directory_that_is_watched_reports_what_appears_changes_and_goes() {
    let mut rig = rig(&[("a/old.txt", "old")]).await;
    let watch_id = orch_types::new_id();
    let listing = rig
        .host
        .fs_list(&FsList {
            prefix: None,
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: rig.env,
            mount: None,
            path: "a".into(),
            watch_id: Some(watch_id),
            watch_instance: None,
            page: None,
        })
        .await
        .unwrap();
    assert_eq!(listing.entries.len(), 1);

    let Report::FsChanged(initial) = rig
        .report(
            "the watched directory's initial state",
            |report| matches!(report, Report::FsChanged(data) if data.reset),
        )
        .await
    else {
        unreachable!()
    };
    assert_eq!(initial.watch_id, watch_id);
    assert_eq!(initial.changed[0].name, "old.txt");
    assert!(!initial.truncated);

    std::fs::write(rig.root.join("a/new.txt"), "new").unwrap();
    let Report::FsChanged(changed) = rig
        .report("the new file", |report| {
            matches!(report, Report::FsChanged(_))
        })
        .await
    else {
        unreachable!()
    };
    assert_eq!(changed.watch_id, watch_id);
    assert_eq!(changed.changed.len(), 1);
    assert_eq!(changed.changed[0].name, "new.txt");
    assert!(changed.removed.is_empty());

    std::fs::remove_file(rig.root.join("a/old.txt")).unwrap();
    let Report::FsChanged(gone) = rig
        .report("the removed file", |report| {
            matches!(report, Report::FsChanged(_))
        })
        .await
    else {
        unreachable!()
    };
    assert_eq!(gone.removed, ["old.txt"]);

    rig.host.fs_unwatch(&FsUnwatch { watch_id }).unwrap();
    std::fs::write(rig.root.join("a/after.txt"), "x").unwrap();
    rig.no_report("a change of a directory nobody watches", |report| {
        matches!(report, Report::FsChanged(_))
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_complete_empty_index_publishes_its_first_manifest_and_then_stays_quiet() {
    let mut rig = rig(&[]).await;
    let Report::Manifest(first) = rig
        .report("the initial empty tree", |report| {
            matches!(report, Report::Manifest(_))
        })
        .await
    else {
        unreachable!()
    };
    assert_eq!(first.file_count, 0);
    assert_eq!(first.total_bytes, 0);
    let bytes = rig
        .store
        .get_bytes(&first.manifest_blob)
        .expect("the initial empty manifest was uploaded");
    let tree = manifest::parse(&bytes).unwrap();
    assert!(tree.entries.is_empty());
    assert_eq!(tree.header.root, rig.root.display().to_string());
    rig.no_report("an unchanged empty tree", |report| {
        matches!(report, Report::Manifest(_))
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_manifest_is_published_for_the_first_time_and_again_when_a_turn_completes_after_a_change()
{
    let mut rig = rig(&[("src/a.rs", "a"), ("src/b.rs", "bb")]).await;
    let Report::Manifest(first) = rig
        .report("the first manifest", |report| {
            matches!(report, Report::Manifest(_))
        })
        .await
    else {
        unreachable!()
    };
    assert_eq!(first.file_count, 2);
    assert_eq!(first.total_bytes, 3);
    let listed = manifest::parse(
        &rig.store
            .get_bytes(&first.manifest_blob)
            .expect("the system holds the list"),
    )
    .unwrap();
    let described: Vec<(&str, i64)> = listed
        .entries
        .iter()
        .map(|entry| (entry.p.as_str(), entry.s))
        .collect();
    assert_eq!(described, [("src", 0), ("src/a.rs", 1), ("src/b.rs", 2)]);

    // A turn that completes without a change publishes nothing.
    rig.host.turn_completed(rig.env);
    rig.no_report("a manifest of an unchanged tree", |report| {
        matches!(report, Report::Manifest(_))
    })
    .await;

    // A change, and then the end of a turn, publishes at once rather than at the next interval.
    std::fs::write(rig.root.join("src/c.rs"), "ccc").unwrap();
    rig.host.turn_completed(rig.env);
    let Report::Manifest(second) = rig
        .report("the manifest after the turn", |report| {
            matches!(report, Report::Manifest(_))
        })
        .await
    else {
        unreachable!()
    };
    assert_eq!(second.file_count, 3);
    assert_eq!(second.total_bytes, 6);
    assert_ne!(second.manifest_blob, first.manifest_blob);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_waiting_to_be_published_goes_out_before_the_machine_goes_offline() {
    let mut rig = rig(&[("a.txt", "a")]).await;
    rig.report("the first manifest", |report| {
        matches!(report, Report::Manifest(_))
    })
    .await;
    std::fs::write(rig.root.join("b.txt"), "b").unwrap();
    // The change is seen after the watch's quiet time; going offline publishes what is waiting then.
    let environment = rig.host.environment(rig.env).unwrap();
    let deadline = tokio::time::Instant::now() + PATIENCE;
    while !environment.index().is_dirty() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the change was never seen"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    rig.host.before_offline().await;
    let Report::Manifest(last) = rig
        .report("the manifest before going offline", |report| {
            matches!(report, Report::Manifest(_))
        })
        .await
    else {
        unreachable!()
    };
    assert_eq!(last.file_count, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_measurements_asked_for_are_reported_and_stop_when_they_are_not_asked_for_any_more() {
    let mut rig = rig(&[]).await;
    let environment_id = rig.env;
    let ask = |stats, procs| WatchSet {
        environment_id,
        stats,
        procs,
        ports: false,
        terminals: false,
        interval_ms: 1000,
    };
    rig.host.watch_set(&ask(true, true)).await.unwrap();
    rig.report("a sample of what the environment uses", |report| {
        matches!(report, Report::Stats(_))
    })
    .await;
    rig.report("the processes", |report| {
        matches!(report, Report::Procs { .. })
    })
    .await;

    rig.host.watch_set(&ask(false, false)).await.unwrap();
    while rig.reports.try_recv().is_ok() {}
    rig.no_report("a measurement nobody asked for", |report| {
        matches!(report, Report::Stats(_) | Report::Procs { .. })
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_ports_and_terminal_foreground_are_reported_only_while_their_views_are_watched() {
    let mut rig = rig(&[]).await;
    let terminal_id = orch_types::new_id();
    rig.host
        .watch_set(&WatchSet {
            environment_id: rig.env,
            stats: false,
            procs: false,
            ports: true,
            terminals: false,
            interval_ms: 1000,
        })
        .await
        .unwrap();
    let Report::Ports(initial) = rig
        .report("the initial scoped port observation", |report| {
            matches!(report, Report::Ports(_))
        })
        .await
    else {
        unreachable!()
    };
    assert_eq!(initial.request_ref, None);
    assert_eq!(initial.snapshot.environment_id, rig.env);
    rig.host
        .watch_set(&WatchSet {
            environment_id: rig.env,
            stats: false,
            procs: false,
            ports: true,
            terminals: true,
            interval_ms: 1000,
        })
        .await
        .unwrap();
    let Report::Terminals(initial) = rig
        .report("the initial terminal list", |report| {
            matches!(report, Report::Terminals(_))
        })
        .await
    else {
        unreachable!()
    };
    assert!(initial.terminals.is_empty());
    rig.host
        .pty_open(&PtyOpen {
            environment_id: rig.env,
            terminal_id,
            cols: 80,
            rows: 24,
            cwd: String::new(),
            record: false,
        })
        .await
        .unwrap();
    let Report::Terminals(opened) = rig.report("the new shell", |report|
        matches!(report, Report::Terminals(data) if data.terminals.iter().any(|shell| shell.terminal_id == terminal_id))).await
        else { unreachable!() };
    assert_eq!(opened.terminals.len(), 1);
    rig.host
        .watch_set(&WatchSet {
            environment_id: rig.env,
            stats: false,
            procs: false,
            ports: false,
            terminals: false,
            interval_ms: 1000,
        })
        .await
        .unwrap();
    while rig.reports.try_recv().is_ok() {}
    rig.host
        .pty_close(&orch_link_contract::commands::PtyClose { terminal_id })
        .await
        .unwrap();
    rig.no_report(
        "a foreground or port observation after the view closed",
        |report| matches!(report, Report::Ports(_) | Report::Terminals(_)),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_git_view_gets_its_initial_state_and_native_changes_and_unwatch_stops_it() {
    if !git_exists() {
        return;
    }
    let mut rig = rig(&[("tracked.txt", "one\n")]).await;
    let git = |args: &[&str]| {
        let result = std::process::Command::new("git")
            .args(args)
            .current_dir(&rig.root)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", rig.dir.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["add", "tracked.txt"]);
    git(&["commit", "-q", "-m", "first"]);
    let watch_id = orch_types::new_id();
    let current = rig
        .host
        .git_status(&orch_link_contract::commands::GitStatus {
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: rig.env,
            path: None,
            watch_id: Some(watch_id),
        })
        .await
        .unwrap();
    assert!(current.available);
    assert!(current.changes.is_empty());
    let Report::GitChanged(initial) = rig
        .report(
            "the initial repository status",
            |report| matches!(report, Report::GitChanged(data) if data.watch_id == watch_id),
        )
        .await
    else {
        unreachable!()
    };
    assert_eq!(initial.status, current);
    std::fs::write(rig.root.join("tracked.txt"), "changed\n").unwrap();
    let Report::GitChanged(changed) = rig
        .report(
            "a native repository edit",
            |report| matches!(report, Report::GitChanged(data) if !data.status.changes.is_empty()),
        )
        .await
    else {
        unreachable!()
    };
    assert_eq!(changed.watch_id, watch_id);
    assert_eq!(changed.status.changes.len(), 1);
    rig.host.fs_unwatch(&FsUnwatch { watch_id }).unwrap();
    while rig.reports.try_recv().is_ok() {}
    std::fs::write(rig.root.join("tracked.txt"), "after unsubscribe\n").unwrap();
    rig.no_report("Git status after its view closed", |report| {
        matches!(report, Report::GitChanged(_))
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reattaching_during_a_git_watch_cooldown_keeps_its_subscriber_refreshing() {
    if !git_exists() {
        return;
    }
    let mut rig = rig(&[("tracked.txt", "one\n")]).await;
    for args in [
        vec!["init", "-q", "-b", "main"],
        vec!["add", "tracked.txt"],
        vec!["commit", "-q", "-m", "first"],
    ] {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(&rig.root)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", rig.dir.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let watch_id = orch_types::new_id();
    rig.host
        .git_status(&orch_link_contract::commands::GitStatus {
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: rig.env,
            path: None,
            watch_id: Some(watch_id),
        })
        .await
        .unwrap();
    rig.report("the initial Git observation", |report| {
        matches!(report,
        Report::GitChanged(data) if data.watch_id == watch_id)
    })
    .await;
    std::fs::write(rig.root.join("tracked.txt"), "changed\n").unwrap();
    rig.report("the old worker entering its cooldown", |report| {
        matches!(report,
        Report::GitChanged(data) if data.watch_id == watch_id && !data.status.changes.is_empty())
    })
    .await;
    let mut replacement = body(rig.env, &rig.root);
    replacement.ignore = vec!["*.tmp".into()];
    rig.host
        .env_attach(&replacement, &BTreeMap::new())
        .await
        .unwrap();
    rig.report(
        "the replacement observes for the same subscriber",
        |report| {
            matches!(report,
        Report::GitChanged(data) if data.watch_id == watch_id)
        },
    )
    .await;
    std::fs::write(rig.root.join("tracked.txt"), "one\n").unwrap();
    rig.report(
        "a later edit is observed without subscribing again",
        |report| {
            matches!(report,
        Report::GitChanged(data) if data.watch_id == watch_id && data.status.changes.is_empty())
        },
    )
    .await;
    rig.host.fs_unwatch(&FsUnwatch { watch_id }).unwrap();
}

// ---------------------------------------------------------------------------------------------
// Updating and detaching

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn attaching_again_takes_the_new_ignore_rules_and_keeps_what_runs_in_the_environment() {
    let mut rig = rig(&[("visible.txt", "v"), ("hidden.txt", "h")]).await;
    let terminal_id = orch_types::new_id();
    let open = PtyOpen {
        environment_id: rig.env,
        terminal_id,
        cols: 80,
        rows: 24,
        cwd: String::new(),
        record: false,
    };
    rig.host.pty_open(&open).await.unwrap();
    let watch_id = orch_types::new_id();
    rig.host
        .fs_list(&FsList {
            prefix: None,
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: rig.env,
            mount: None,
            path: String::new(),
            watch_id: Some(watch_id),
            watch_instance: None,
            page: None,
        })
        .await
        .unwrap();
    rig.host
        .watch_set(&WatchSet {
            environment_id: rig.env,
            stats: true,
            procs: false,
            ports: false,
            terminals: false,
            interval_ms: 1000,
        })
        .await
        .unwrap();
    assert_eq!(rig.names("").await, ["hidden.txt", "visible.txt"]);

    let mut again = body(rig.env, &rig.root);
    again.ignore = vec!["hidden.txt".into()];
    again
        .variables
        .insert("ORCH_TEST_VARIABLE".into(), "after".into());
    rig.host.env_attach(&again, &BTreeMap::new()).await.unwrap();

    assert_eq!(
        rig.names("").await,
        ["visible.txt"],
        "the new rules are in force"
    );
    let mut screen = rig
        .host
        .pty_attach(terminal_id, true)
        .expect("the shell is still open");
    let command = if cfg!(windows) {
        b"echo variable-is-%ORCH_TEST_VARIABLE%\r\nexit\r\n".as_slice()
    } else {
        b"echo variable-is-$ORCH_TEST_VARIABLE\nexit\n".as_slice()
    };
    screen.send_input(command.to_vec()).unwrap();
    let mut seen = String::new();
    while !seen.contains("variable-is-") {
        match tokio::time::timeout(PATIENCE, screen.next()).await.unwrap() {
            Some(Event::Data(bytes)) => seen.push_str(&String::from_utf8_lossy(&bytes)),
            other => panic!("the shell ended before it answered: {other:?}; saw {seen:?}"),
        }
    }
    // Shells keep the variables they started with; a shell opened now gets the new ones.
    assert!(!seen.contains("variable-is-after"), "{seen}");

    rig.report("a sample, as asked before the update", |report| {
        matches!(report, Report::Stats(_))
    })
    .await;
    std::fs::write(rig.root.join("later.txt"), "x").unwrap();
    rig.report(
        "a change of the watched directory after the update",
        |report| matches!(report, Report::FsChanged(_)),
    )
    .await;
    rig.host.pty_close(&PtyClose { terminal_id }).await.ok();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shells_a_previous_run_left_open_are_reported_as_ended_when_the_environment_is_attached_again()
 {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("ws");
    std::fs::create_dir_all(&root).unwrap();
    let env = orch_types::new_id();
    let (lost_one, lost_two) = (orch_types::new_id(), orch_types::new_id());
    // What the previous run wrote down before it stopped.
    let record_dir = dir.path().join("data/terminals").join(env.to_string());
    std::fs::create_dir_all(&record_dir).unwrap();
    std::fs::write(
        record_dir.join("shells.json"),
        format!(r#"{{"open":["{lost_one}","{lost_two}"]}}"#),
    )
    .unwrap();

    let settings = HostSettings::connected(dir.path().join("data"), vec![dir.path().to_path_buf()]);
    let (reports, mut receiver) = Reports::channel(16);
    let host = EnvHost::new(
        settings,
        Arc::new(SystemClock),
        reports,
        Arc::new(MemoryBlobs::new()),
        Vec::new(),
    );
    host.env_attach(&body(env, &root), &BTreeMap::new())
        .await
        .unwrap();

    let mut ended = Vec::new();
    while ended.len() < 2 {
        let reported = tokio::time::timeout(PATIENCE, receiver.recv())
            .await
            .expect("the lost shells were never reported")
            .unwrap();
        if let Report::PtyExited(exited) = reported.report {
            assert_eq!(reported.environment_id, env);
            assert_eq!(
                (exited.exit_code, exited.kept),
                (None, None),
                "nobody knows how a shell ended that the connector no longer has"
            );
            ended.push(exited.terminal_id);
        }
    }
    ended.sort();
    let mut expected = vec![lost_one, lost_two];
    expected.sort();
    assert_eq!(ended, expected);
    assert!(
        host.pty_attach(lost_one, true).is_err(),
        "there is nothing to attach to"
    );

    // Reported once: a second attach (a changed mount, say) has nothing more to say.
    host.env_attach(&body(env, &root), &BTreeMap::new())
        .await
        .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(500), async {
            loop {
                if let Some(Reported {
                    report: Report::PtyExited(_),
                    ..
                }) = receiver.recv().await
                {
                    return;
                }
            }
        })
        .await
        .is_err()
    );
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn detaching_ends_the_shells_of_the_environment_and_forgets_it() {
    let rig = rig(&[]).await;
    let terminal_id = orch_types::new_id();
    rig.host
        .pty_open(&PtyOpen {
            environment_id: rig.env,
            terminal_id,
            cols: 80,
            rows: 24,
            cwd: String::new(),
            record: false,
        })
        .await
        .unwrap();
    let pid = shell_pid(&rig.host, terminal_id).await;
    assert!(process_alive(pid));

    rig.host
        .env_detach(&EnvDetach {
            environment_id: rig.env,
        })
        .await
        .unwrap();
    wait_for_within(SHELL_PATIENCE, "the shell to end", || !process_alive(pid)).await;
    assert!(rig.host.pty_attach(terminal_id, true).is_err());
    assert_eq!(
        code_of(rig.host.fs_list(&rig.list("")).await),
        ErrorCode::NotFound
    );
    rig.host
        .env_detach(&EnvDetach {
            environment_id: rig.env,
        })
        .await
        .unwrap();
}

// ---------------------------------------------------------------------------------------------
// Shells and processes

/// Asks the shell for its own process number.
#[cfg(target_os = "linux")]
async fn shell_pid(host: &EnvHost, terminal_id: Id) -> u32 {
    let mut screen = host.pty_attach(terminal_id, true).unwrap();
    screen
        .send_input(b"echo shell-pid=$$=end\n".to_vec())
        .unwrap();
    let mut seen = String::new();
    let deadline = tokio::time::Instant::now() + SHELL_PATIENCE;
    loop {
        let event = tokio::time::timeout_at(deadline, screen.next())
            .await
            .expect("the shell never answered");
        match event {
            Some(Event::Data(bytes)) => seen.push_str(&String::from_utf8_lossy(&bytes)),
            other => panic!("the shell ended: {other:?}; saw {seen:?}"),
        }
        // The echo of what was typed has '$$' in it; the answer has digits.
        if let Some(found) = seen.split("shell-pid=").skip(1).find_map(|rest| {
            rest.split("=end")
                .next()
                .filter(|digits| !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()))
        }) {
            return found.parse().unwrap();
        }
    }
}

#[cfg(target_os = "linux")]
fn process_alive(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|text| {
        text.rsplit_once(')')
            .is_some_and(|(_, rest)| !rest.trim_start().starts_with(['Z', 'X']))
    })
}

#[cfg(target_os = "linux")]
async fn wait_for(what: &str, mut condition: impl FnMut() -> bool) {
    wait_for_within(PATIENCE, what, &mut condition).await;
}

#[cfg(target_os = "linux")]
async fn wait_for_within(patience: Duration, what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + patience;
    while !condition() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_shell_opened_through_the_host_runs_where_it_was_asked_with_the_variables_and_is_listed_as_a_process()
 {
    let rig = rig_with(&[("sub/file.txt", "x")], |_, attach| {
        attach
            .variables
            .insert("ORCH_TEST_VARIABLE".into(), "plain".into());
        attach.secrets.insert(
            "ORCH_TEST_SECRET".into(),
            orch_link_contract::commands::Secret::Ref(orch_types::new_id()),
        );
    })
    .await;
    // The caller unseals secrets; here the shell is given one by a second attach.
    let mut again = body(rig.env, &rig.root);
    again
        .variables
        .insert("ORCH_TEST_VARIABLE".into(), "plain".into());
    let secrets = BTreeMap::from([("ORCH_TEST_SECRET".to_owned(), "hunter2".to_owned())]);
    rig.host.env_attach(&again, &secrets).await.unwrap();

    let terminal_id = orch_types::new_id();
    let opened = rig
        .host
        .pty_open(&PtyOpen {
            environment_id: rig.env,
            terminal_id,
            cols: 100,
            rows: 30,
            cwd: "sub".into(),
            record: false,
        })
        .await
        .unwrap();
    assert_eq!(opened.service, format!("pty/{terminal_id}"));
    let mut screen = rig.host.pty_attach(terminal_id, true).unwrap();
    screen
        .send_input(b"pwd; echo v=$ORCH_TEST_VARIABLE s=$ORCH_TEST_SECRET\n".to_vec())
        .unwrap();
    let mut seen = String::new();
    let deadline = tokio::time::Instant::now() + SHELL_PATIENCE;
    while !seen.contains("v=plain s=hunter2") {
        match tokio::time::timeout_at(deadline, screen.next())
            .await
            .expect("the shell never answered")
        {
            Some(Event::Data(bytes)) => seen.push_str(&String::from_utf8_lossy(&bytes)),
            other => panic!("the shell ended: {other:?}; saw {seen:?}"),
        }
    }
    assert!(
        seen.contains(&rig.root.join("sub").to_string_lossy().into_owned()),
        "it starts in the directory asked for: {seen}"
    );
    drop(screen);

    let pid = shell_pid(&rig.host, terminal_id).await;
    let listed = rig
        .host
        .proc_list(&orch_link_contract::commands::ProcList {
            environment_id: rig.env,
        })
        .await
        .unwrap();
    assert!(
        listed.processes.iter().any(|process| process.pid == pid),
        "the shell is among the processes of the environment"
    );

    let outside = PtyOpen {
        environment_id: rig.env,
        terminal_id: orch_types::new_id(),
        cols: 80,
        rows: 24,
        cwd: "../".into(),
        record: false,
    };
    assert!(
        rig.host.pty_open(&outside).await.is_err(),
        "a shell starts inside the workspace"
    );
    let closed = rig.host.pty_close(&PtyClose { terminal_id }).await.unwrap();
    assert!(closed.bytes_out > 0);
    wait_for_within(SHELL_PATIENCE, "the shell to end", || !process_alive(pid)).await;
    assert!(
        rig.host.pty_close(&PtyClose { terminal_id }).await.is_err(),
        "a shell that is closed is gone"
    );
}

/// Processes a test starts, ended when the test ends: each in a group of its own, so only those
/// groups and numbers are ever signalled.
#[cfg(target_os = "linux")]
struct Sleepers {
    children: Vec<std::process::Child>,
}

#[cfg(target_os = "linux")]
impl Sleepers {
    fn new() -> Self {
        Self {
            children: Vec::new(),
        }
    }

    fn start(&mut self) -> u32 {
        let mut command = std::process::Command::new("sleep");
        command
            .arg("300")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        orch_envhost::platform::prepare_group(&mut command);
        let child = command.spawn().unwrap();
        let pid = child.id();
        self.children.push(child);
        pid
    }
}

#[cfg(target_os = "linux")]
impl Drop for Sleepers {
    fn drop(&mut self) {
        for child in &mut self.children {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_signal_reaches_a_process_the_host_started_and_nobody_else() {
    use orch_envhost::processes::RootKind;
    use orch_link_contract::commands::{ProcList, ProcResume, ProcSignal, ProcSuspend, Signal};
    let rig = rig(&[]).await;
    let mut sleepers = Sleepers::new();
    let bystander = sleepers.start();

    let environment = rig.host.environment(rig.env).unwrap();
    let mut command = std::process::Command::new("sleep");
    command
        .arg("300")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let ours = environment
        .processes()
        .spawn_tracked(&mut command, RootKind::Executor)
        .unwrap();
    let ours_pid = ours.id();
    sleepers.children.push(ours);
    wait_for("the process to be sleep", || {
        std::fs::read_to_string(format!("/proc/{ours_pid}/cmdline"))
            .is_ok_and(|text| text.starts_with("sleep"))
    })
    .await;

    let listed = rig
        .host
        .proc_list(&ProcList {
            environment_id: rig.env,
        })
        .await
        .unwrap();
    assert!(
        listed
            .processes
            .iter()
            .any(|process| process.pid == ours_pid)
    );
    assert!(
        listed
            .processes
            .iter()
            .all(|process| process.pid != bystander),
        "a process the host did not start is not the environment's"
    );
    let started_at = listed
        .processes
        .iter()
        .find(|process| process.pid == ours_pid)
        .map(|process| process.started_at)
        .unwrap();

    let signal = |pid: u32, started_at, signal| ProcSignal {
        environment_id: rig.env,
        pid: i64::from(pid),
        started_at,
        signal,
    };
    assert!(
        rig.host
            .proc_signal(&signal(bystander, started_at, Signal::Kill))
            .await
            .is_err(),
        "not the environment's process"
    );
    assert!(process_alive(bystander), "the bystander was not touched");
    let wrong_start =
        orch_types::Time::new(chrono::DateTime::from_timestamp(1_000_000, 0).unwrap());
    assert!(
        rig.host
            .proc_signal(&signal(ours_pid, wrong_start, Signal::Kill))
            .await
            .is_err(),
        "the number now belongs to another process, as far as the caller knows"
    );
    assert!(process_alive(ours_pid));

    // Held still, then let go.
    let held = rig
        .host
        .proc_suspend(&ProcSuspend {
            environment_id: rig.env,
        })
        .await
        .unwrap();
    assert!(held.processes >= 1);
    wait_for("the process to be stopped", || {
        std::fs::read_to_string(format!("/proc/{ours_pid}/stat"))
            .is_ok_and(|text| text.contains(") T "))
    })
    .await;
    let released = rig
        .host
        .proc_resume(&ProcResume {
            environment_id: rig.env,
        })
        .await
        .unwrap();
    assert_eq!(released.processes, held.processes);
    wait_for("the process to run again", || {
        std::fs::read_to_string(format!("/proc/{ours_pid}/stat"))
            .is_ok_and(|text| !text.contains(") T "))
    })
    .await;

    rig.host
        .proc_signal(&signal(ours_pid, started_at, Signal::Term))
        .await
        .unwrap();
    wait_for("the process to end", || !process_alive(ours_pid)).await;
    assert!(process_alive(bystander), "still untouched");
}

// ---------------------------------------------------------------------------------------------
// Mounts, executors and repositories

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mount_that_is_attached_in_place_is_listed_and_read_by_name_and_stays_inside_itself() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("shared-data");
    write_tree(&source, &[("table.csv", "a,b\n1,2\n")]);
    std::fs::write(dir.path().join("private.txt"), "not part of the mount").unwrap();
    let mount_id = orch_types::new_id();
    let mut settings =
        HostSettings::connected(dir.path().join("data"), vec![dir.path().to_path_buf()]);
    settings.gates = Gates::OPEN;
    let (reports, _receiver) = Reports::channel(16);
    let host = EnvHost::new(
        settings,
        Arc::new(SystemClock),
        reports,
        Arc::new(MemoryBlobs::new()),
        Vec::new(),
    );
    let root = dir.path().join("ws");
    std::fs::create_dir_all(&root).unwrap();
    let env = orch_types::new_id();
    let mut attach = body(env, &root);
    attach.mounts = Some(vec![EnvAttachMount {
        volume: None,
        mount_id,
        name: "data".into(),
        source: source.to_string_lossy().into_owned(),
        mode: orch_link_contract::commands::AttachMode::ReadOnly,
    }]);
    let facts = host.env_attach(&attach, &BTreeMap::new()).await.unwrap();
    assert_eq!(facts.mounts.len(), 1);
    assert_eq!(facts.mounts[0].name, "data");

    let listed = host
        .fs_list(&FsList {
            prefix: None,
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: env,
            mount: Some("data".into()),
            path: String::new(),
            watch_id: None,
            watch_instance: None,
            page: None,
        })
        .await
        .unwrap();
    assert_eq!(listed.entries.len(), 1);
    let store = MemoryBlobs::new();
    let fetch = FsFetch {
        access: orch_link_contract::commands::FsAccess::roots(),
        environment_id: env,
        mount: Some("data".into()),
        path: "table.csv".into(),
        expect: None,
        max_bytes: None,
    };
    assert_eq!(
        host.fs_fetch(&fetch, &store).await.unwrap().hash,
        Hash::of(b"a,b\n1,2\n")
    );
    let escape = FsFetch {
        path: "../private.txt".into(),
        ..fetch.clone()
    };
    assert!(
        host.fs_fetch(&escape, &store).await.is_err(),
        "a mount ends where it ends"
    );
    let unknown = FsFetch {
        mount: Some("nothing".into()),
        ..fetch
    };
    assert_eq!(
        code_of(host.fs_fetch(&unknown, &store).await),
        ErrorCode::NotFound
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_executor_is_started_only_where_the_machines_owner_lets_its_exec_node_offer_it() {
    use async_trait::async_trait;
    use orch_agent_contract::adapter::AdapterError;
    use orch_agent_contract::descriptor::SandboxMode;
    use orch_envhost::environment::ExecutorFactory;
    use orch_executor_contract::context::EnvironmentContext;
    use orch_executor_contract::descriptor::{ExecutorAvailability, ExecutorDescriptor};
    use orch_executor_contract::executor::{Executor, ExecutorEndpoint};

    struct Stub {
        started_in: Arc<std::sync::Mutex<Option<EnvironmentContext>>>,
    }

    #[async_trait]
    impl Executor for Stub {
        fn kind(&self) -> &'static str {
            "stub-exec"
        }
        fn describe(&self) -> ExecutorDescriptor {
            serde_json::from_value(serde_json::json!({
                "kind": "stub-exec", "title": "A stand-in", "protocol": "mcp",
                "tool_sets": [{ "name": "plain", "summary": "Plain tools." }],
                "sandbox_modes": ["open"],
                "attribution": { "thread_id": "ORCH_THREAD_ID", "tool_call_id": "ORCH_ITEM_ID" }
            }))
            .unwrap()
        }
        async fn available(&self, _env: &EnvironmentContext) -> ExecutorAvailability {
            ExecutorAvailability::available("0.1.0", vec![SandboxMode::Open])
        }
        async fn start(
            &mut self,
            env: &EnvironmentContext,
        ) -> Result<ExecutorEndpoint, AdapterError> {
            *self.started_in.lock().unwrap() = Some(env.clone());
            Ok(ExecutorEndpoint {
                address: "127.0.0.1:41999".into(),
                token: None,
                version: "0.1.0".into(),
                tool_sets: vec![],
                sandbox_modes: vec![SandboxMode::Open],
            })
        }
        async fn stop(&mut self) -> Result<(), AdapterError> {
            Ok(())
        }
    }

    let started_in = Arc::new(std::sync::Mutex::new(None));
    let make = |allowed: Option<Vec<String>>| {
        let started_in = Arc::clone(&started_in);
        let factory: ExecutorFactory = Arc::new(move || {
            Box::new(Stub {
                started_in: Arc::clone(&started_in),
            })
        });
        (allowed, factory)
    };

    // The owner offers nothing: refused, and nothing started.
    let (allowed, factory) = make(Some(Vec::new()));
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("ws");
    std::fs::create_dir_all(&root).unwrap();
    let mut settings =
        HostSettings::connected(dir.path().join("data"), vec![dir.path().to_path_buf()]);
    settings.exec_offers_allowed = allowed;
    let (reports, mut receiver) = Reports::channel(16);
    let host = EnvHost::new(
        settings,
        Arc::new(SystemClock),
        reports,
        Arc::new(MemoryBlobs::new()),
        vec![factory],
    );
    let env = orch_types::new_id();
    let facts = host
        .env_attach(&body(env, &root), &BTreeMap::new())
        .await
        .unwrap();
    assert_eq!(facts.executors.len(), 1);
    assert!(facts.executors[0].available);
    let start = orch_link_contract::commands::ExecStart {
        environment_id: env,
        executor: "stub-exec".into(),
    };
    assert_eq!(
        code_of(host.exec_start(&start).await),
        ErrorCode::PolicyExecNotOffered
    );
    assert!(started_in.lock().unwrap().is_none());
    assert_eq!(
        code_of(
            host.exec_start(&orch_link_contract::commands::ExecStart {
                executor: "no-such".into(),
                ..start.clone()
            })
            .await
        ),
        ErrorCode::NotFound
    );

    // The owner offers it (by its kind): started, with the environment as the executor needs it.
    host.set_policy(
        Gates::OPEN,
        Some(vec![dir.path().to_path_buf()]),
        Some(vec!["stub-exec".into()]),
        orch_envhost::mcp::McpGates {
            import: true,
            add: false,
        },
    );
    let started = host.exec_start(&start).await.unwrap();
    assert_eq!(
        started.service, "mcp/exec",
        "an executor that offers MCP tools is reached by the server that is called exec"
    );
    let context = started_in
        .lock()
        .unwrap()
        .clone()
        .expect("the executor was started");
    assert_eq!(context.environment_id, env);
    assert_eq!(
        context.workspace_root,
        root.canonicalize().unwrap().to_string_lossy()
    );
    assert!(
        context.data_dir.starts_with(&*dir.path().to_string_lossy()),
        "an executor keeps its files under the connector's directory: {}",
        context.data_dir
    );
    while let Ok(Some(reported)) =
        tokio::time::timeout(Duration::from_millis(200), receiver.recv()).await
    {
        assert_eq!(reported.environment_id, env);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tool_server_definition_is_kept_by_the_connector_only_and_forgotten_on_request() {
    use orch_agent_contract::discovery::McpDefinition;
    use orch_link_contract::commands::McpImport;
    let rig = rig(&[]).await;
    let server_id = orch_types::new_id();
    let definition: McpDefinition = serde_json::from_value(serde_json::json!({
        "spec": { "transport": "stdio", "command": ["github-mcp"], "secret_env": ["GITHUB_TOKEN"] },
        "secrets": { "GITHUB_TOKEN": "ghp_very_secret" }
    }))
    .unwrap();
    let request = McpImport {
        profile: None,
        expected_fingerprint: None,
        stored: None,
        transfer: None,
        environment_id: Some(rig.env),
        server_id,
        source: "codex".into(),
        scope: "user".into(),
        name: "github".into(),
        directory: None,
    };

    let answer = rig.host.mcp_import(&request, &definition, Some(3)).unwrap();
    assert_eq!(
        (answer.transport.as_str(), answer.tools),
        ("stdio", Some(3))
    );
    assert!(
        !serde_json::to_string(&answer)
            .unwrap()
            .contains("ghp_very_secret"),
        "the system is told the shape and never the secret"
    );
    let copy = rig
        .dir
        .path()
        .join("data/mcp")
        .join(format!("{server_id}.json"));
    assert!(copy.is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&copy).unwrap().permissions().mode() & 0o777,
            0o600,
            "only the connector's user reads it"
        );
    }

    rig.host.mcp_forget(server_id).unwrap();
    assert!(!copy.exists());
    rig.host.mcp_forget(server_id).unwrap();

    // A machine that lets none be imported refuses, and keeps nothing.
    rig.host.set_policy(
        Gates::OPEN,
        Some(vec![rig.dir.path().to_path_buf()]),
        None,
        orch_envhost::mcp::McpGates {
            import: false,
            add: false,
        },
    );
    assert_eq!(
        code_of(rig.host.mcp_import(&request, &definition, None)),
        ErrorCode::PolicyMcpImportDisabled
    );
    assert!(!copy.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_state_of_a_repository_is_read_through_the_host() {
    if !git_exists() {
        eprintln!("git is not installed here; skipped");
        return;
    }
    let rig = rig_with(&[("tracked.txt", "one\n")], |_, body| {
        body.workspace.git_diff_bytes = 256
    })
    .await;
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(&rig.root)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", rig.dir.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["add", "tracked.txt"]);
    git(&["commit", "-q", "-m", "first"]);
    std::fs::write(rig.root.join("tracked.txt"), "one\ntwo\n").unwrap();

    let status = rig
        .host
        .git_status(&orch_link_contract::commands::GitStatus {
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: rig.env,
            path: None,
            watch_id: None,
        })
        .await
        .unwrap();
    assert!(status.available);
    assert_eq!(status.branch.as_deref(), Some("main"));
    assert_eq!(status.changes.len(), 1);
    let diff = rig
        .host
        .git_diff(&orch_link_contract::commands::GitDiff {
            access: orch_link_contract::commands::FsAccess::roots(),
            cursor: None,
            max_bytes: None,
            environment_id: rig.env,
            path: None,
            staged: None,
        })
        .await
        .unwrap();
    assert!(diff.text.contains("+two"), "{}", diff.text);
    assert!(!diff.truncated);
    let text = (0..300)
        .map(|n| format!("line-{n:03}-界🦀\n"))
        .collect::<String>();
    std::fs::write(rig.root.join("tracked.txt"), text).unwrap();
    let mut request = orch_link_contract::commands::GitDiff {
        access: orch_link_contract::commands::FsAccess::roots(),
        max_bytes: None,
        environment_id: rig.env,
        path: None,
        staged: None,
        cursor: None,
    };
    let mut all = String::new();
    let mut pages = 0;
    loop {
        let page = rig.host.git_diff(&request).await.unwrap();
        assert!(page.text.len() <= 256);
        all.push_str(&page.text);
        pages += 1;
        request.cursor = page.next_cursor;
        if request.cursor.is_none() {
            break;
        }
    }
    assert!(pages > 1);
    assert!(
        all.contains("+line-299-界🦀"),
        "the tail of the same native difference remains reachable"
    );
    assert!(!all.contains('�'), "page boundaries preserve UTF-8");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relay_upload_resumes_its_native_temp_and_a_conflict_keeps_it_for_the_persons_choice() {
    use bytes::Bytes;
    use orch_envhost::blobs::RelaySource;
    use orch_link_contract::commands::{FsRelayCommit, FsRelayReceive};
    struct Source {
        cut: bool,
    }
    #[async_trait::async_trait]
    impl RelaySource for Source {
        async fn receive(&self, size: i64, target: &mut dyn BlobWriter) -> Result<(), BlobError> {
            let held = target
                .received()
                .await
                .map_err(|e| BlobError::Local(e.to_string()))?;
            if self.cut {
                assert_eq!(held, 0);
                target
                    .write(0, Bytes::from_static(b"abc"))
                    .await
                    .map_err(|e| BlobError::Local(e.to_string()))?;
                return Err(BlobError::StoodStill);
            }
            assert_eq!(
                (held, size),
                (3, 6),
                "the resumed command reads the actual destination prefix"
            );
            target
                .write(3, Bytes::from_static(b"def"))
                .await
                .map_err(|e| BlobError::Local(e.to_string()))?;
            Ok(())
        }
    }
    let rig = rig(&[("target.txt", "original")]).await;
    let receive = FsRelayReceive {
        access: orch_link_contract::commands::FsAccess::roots(),
        retention_secs: 24 * 60 * 60,
        environment_id: rig.env,
        path: "target.txt".into(),
        session_id: orch_types::new_id(),
        relay_id: orch_types::new_id(),
        size: 6,
        end: 6,
        idle_secs: 120,
        retry_ms: 250,
        expires_at: orch_types::Time::new(chrono::Utc::now() + chrono::Duration::hours(24)),
    };
    assert!(
        rig.host
            .fs_relay_receive(&receive, &Source { cut: true })
            .await
            .is_err()
    );
    assert_eq!(
        std::fs::read(rig.root.join("target.txt")).unwrap(),
        b"original"
    );
    let received = rig
        .host
        .fs_relay_receive(&receive, &Source { cut: false })
        .await
        .unwrap();
    assert_eq!(received.received, 6);
    let received = rig
        .host
        .fs_relay_verify(&orch_link_contract::commands::FsRelayVerify {
            retention_secs: 24 * 60 * 60,
            environment_id: rig.env,
            receive_path: receive.path.clone(),
            session_id: receive.session_id,
        })
        .await
        .unwrap()
        .file;
    assert_eq!((received.hash, received.size), (Hash::of(b"abcdef"), 6));
    std::fs::write(rig.root.join("target.txt"), b"new version").unwrap();
    let mut commit = FsRelayCommit {
        access: orch_link_contract::commands::FsAccess::roots(),
        work: None,
        environment_id: rig.env,
        receive_path: receive.path.clone(),
        path: receive.path.clone(),
        session_id: receive.session_id,
        hash: received.hash,
        size: received.size,
        mode: None,
        expected_hash: Some(ExpectedHash::Is(Hash::of(b"original"))),
    };
    assert!(matches!(
        rig.host.fs_relay_commit(&commit).await,
        Err(HostError::Stale { .. })
    ));
    assert_eq!(
        std::fs::read(rig.root.join("target.txt")).unwrap(),
        b"new version"
    );
    commit.path = "kept.txt".into();
    commit.expected_hash = Some(ExpectedHash::Absent);
    let done = rig.host.fs_relay_commit(&commit).await.unwrap();
    assert_eq!(done.hash, Some(received.hash));
    assert_eq!(std::fs::read(rig.root.join("kept.txt")).unwrap(), b"abcdef");
    assert_eq!(
        std::fs::read(rig.root.join("target.txt")).unwrap(),
        b"new version"
    );
    assert!(
        !rig.store.holds(&received.hash),
        "a native relay stage uses no content store"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relay_description_and_ranged_read_keep_no_copy_and_refuse_a_changed_source() {
    use orch_envhost::blobs::{BlobReader, RelaySink};
    use orch_link_contract::commands::{FsRelayDescribe, FsRelaySend};
    struct Sink(std::sync::Mutex<Vec<u8>>);
    #[async_trait::async_trait]
    impl RelaySink for Sink {
        async fn send(&self, size: i64, source: &mut dyn BlobReader) -> Result<(), BlobError> {
            let mut at = 0;
            while at < size {
                let piece = source
                    .read(at, (size - at).min(2))
                    .await
                    .map_err(|e| BlobError::Local(e.to_string()))?;
                assert!(!piece.is_empty());
                at += i64::try_from(piece.len()).unwrap();
                self.0.lock().unwrap().extend_from_slice(&piece);
            }
            Ok(())
        }
    }
    let rig = rig_with(&[("source.txt", "abcdefghij")], |settings, _| {
        settings.limits.max_blob_bytes = 1
    })
    .await;
    let described = rig
        .host
        .fs_relay_describe(&FsRelayDescribe {
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: rig.env,
            mount: None,
            path: "source.txt".into(),
        })
        .await
        .unwrap();
    assert_eq!(described.hash, Hash::of(b"abcdefghij"));
    let read = FsRelaySend {
        access: orch_link_contract::commands::FsAccess::roots(),
        environment_id: rig.env,
        mount: None,
        path: "source.txt".into(),
        hash: described.hash,
        offset: 3,
        len: 4,
        relay_id: orch_types::new_id(),
        idle_secs: 120,
        retry_ms: 250,
    };
    let sink = Sink(std::sync::Mutex::new(Vec::new()));
    rig.host.fs_relay_send(&read, &sink).await.unwrap();
    assert_eq!(*sink.0.lock().unwrap(), b"defg");
    assert!(
        !rig.store.holds(&described.hash),
        "a transit file is not copied into blob storage"
    );
    std::fs::write(rig.root.join("source.txt"), b"changed").unwrap();
    let refused = Sink(std::sync::Mutex::new(Vec::new()));
    assert!(rig.host.fs_relay_send(&read, &refused).await.is_err());
    assert!(
        refused.0.lock().unwrap().is_empty(),
        "a changed source is refused before its first piece"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_committed_relay_replays_its_receipt_without_rewriting_a_later_edit_and_expired_temps_are_removed()
 {
    use bytes::Bytes;
    use orch_envhost::blobs::RelaySource;
    use orch_link_contract::commands::{FsRelayCommit, FsRelayReceive};
    use orch_types::{Clock, ManualClock, Time};
    struct Source;
    #[async_trait::async_trait]
    impl RelaySource for Source {
        async fn receive(&self, _: i64, target: &mut dyn BlobWriter) -> Result<(), BlobError> {
            target
                .write(0, Bytes::from_static(b"new"))
                .await
                .map_err(|e| BlobError::Local(e.to_string()))
        }
    }
    let clock = ManualClock::new(chrono::Utc::now());
    let rig = rig_with_clock(&[], |_, _| {}, Arc::new(clock.clone())).await;
    let expires = Time::new(clock.now() + chrono::Duration::hours(1));
    let make = |name: &str| FsRelayReceive {
        access: orch_link_contract::commands::FsAccess::roots(),
        retention_secs: 60 * 60,
        environment_id: rig.env,
        path: name.into(),
        session_id: orch_types::new_id(),
        relay_id: orch_types::new_id(),
        size: 3,
        end: 3,
        idle_secs: 120,
        retry_ms: 250,
        expires_at: expires,
    };
    let received = make("published.txt");
    let prefix = rig.host.fs_relay_receive(&received, &Source).await.unwrap();
    assert_eq!(prefix.received, 3);
    let payload = rig
        .host
        .fs_relay_verify(&orch_link_contract::commands::FsRelayVerify {
            retention_secs: 60 * 60,
            environment_id: rig.env,
            receive_path: received.path.clone(),
            session_id: received.session_id,
        })
        .await
        .unwrap()
        .file;
    let commit = FsRelayCommit {
        access: orch_link_contract::commands::FsAccess::roots(),
        work: None,
        environment_id: rig.env,
        receive_path: received.path.clone(),
        path: received.path.clone(),
        session_id: received.session_id,
        hash: payload.hash,
        size: 3,
        mode: None,
        expected_hash: Some(ExpectedHash::Absent),
    };
    let first = rig.host.fs_relay_commit(&commit).await.unwrap();
    std::fs::write(rig.root.join("published.txt"), b"a later edit").unwrap();
    assert_eq!(
        rig.host.fs_relay_commit(&commit).await.unwrap(),
        first,
        "a lost answer replays the accepted write instead of writing again"
    );
    assert_eq!(
        std::fs::read(rig.root.join("published.txt")).unwrap(),
        b"a later edit"
    );
    let abandoned = make("unfinished.txt");
    rig.host
        .fs_relay_receive(&abandoned, &Source)
        .await
        .unwrap();
    let temporary = rig
        .root
        .join(format!(".orch-tmp-up-{}", abandoned.session_id.simple()));
    assert!(temporary.exists());
    clock.advance(chrono::Duration::hours(2));
    rig.host.prune_file_relays().await;
    assert!(
        !temporary.exists(),
        "the native upload expiry collects its temporary bytes"
    );
    assert!(!rig.root.join("unfinished.txt").exists());
    assert_eq!(
        std::fs::read(rig.root.join("published.txt")).unwrap(),
        b"a later edit",
        "cleanup cannot remove a committed destination"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn receiving_upload_bytes_does_not_publish_or_verify_them_under_the_piece_request() {
    use bytes::Bytes;
    use orch_envhost::blobs::RelaySource;
    use orch_link_contract::commands::{FsRelayCommit, FsRelayReceive};
    struct Source;
    #[async_trait::async_trait]
    impl RelaySource for Source {
        async fn receive(&self, _: i64, target: &mut dyn BlobWriter) -> Result<(), BlobError> {
            target
                .write(0, Bytes::from_static(b"new"))
                .await
                .map_err(|error| BlobError::Local(error.to_string()))
        }
    }
    let rig = rig(&[]).await;
    let receive = FsRelayReceive {
        access: orch_link_contract::commands::FsAccess::roots(),
        retention_secs: 24 * 60 * 60,
        environment_id: rig.env,
        path: "later.txt".into(),
        session_id: orch_types::new_id(),
        relay_id: orch_types::new_id(),
        size: 3,
        end: 3,
        idle_secs: 120,
        retry_ms: 250,
        expires_at: orch_types::Time::new(chrono::Utc::now() + chrono::Duration::hours(24)),
    };
    rig.host.fs_relay_receive(&receive, &Source).await.unwrap();
    let attempt = rig
        .host
        .fs_relay_commit(&FsRelayCommit {
            access: orch_link_contract::commands::FsAccess::roots(),
            work: None,
            environment_id: rig.env,
            receive_path: receive.path.clone(),
            path: receive.path.clone(),
            session_id: receive.session_id,
            hash: Hash::of(b"new"),
            size: 3,
            mode: None,
            expected_hash: Some(ExpectedHash::Absent),
        })
        .await;
    assert!(
        matches!(attempt, Err(HostError::Busy(_))),
        "receiving bytes leaves verification to its own resumable work"
    );
    assert!(!rig.root.join("later.txt").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_upload_left_by_a_detached_directory_is_collected_after_a_host_restart_without_reopening_the_environment()
 {
    use bytes::Bytes;
    use orch_envhost::blobs::RelaySource;
    use orch_link_contract::commands::FsRelayReceive;
    use orch_types::{Clock, ManualClock, Time};
    struct Source;
    #[async_trait::async_trait]
    impl RelaySource for Source {
        async fn receive(&self, _: i64, target: &mut dyn BlobWriter) -> Result<(), BlobError> {
            target
                .write(0, Bytes::from_static(b"new"))
                .await
                .map_err(|error| BlobError::Local(error.to_string()))
        }
    }
    let clock = ManualClock::new(chrono::Utc::now());
    let mut rig = rig_with_clock(&[], |_, _| {}, Arc::new(clock.clone())).await;
    let mut settings = HostSettings::connected(
        rig.dir.path().join("data"),
        vec![rig.dir.path().to_path_buf()],
    );
    settings.gates = Gates::OPEN;
    let session = orch_types::new_id();
    rig.host
        .fs_relay_receive(
            &FsRelayReceive {
                access: orch_link_contract::commands::FsAccess::roots(),
                environment_id: rig.env,
                path: "abandoned.txt".into(),
                session_id: session,
                relay_id: orch_types::new_id(),
                size: 3,
                end: 3,
                idle_secs: 120,
                retry_ms: 250,
                retention_secs: 60 * 60,
                expires_at: Time::new(clock.now() + chrono::Duration::hours(1)),
            },
            &Source,
        )
        .await
        .unwrap();
    rig.host
        .env_detach(&EnvDetach {
            environment_id: rig.env,
        })
        .await
        .unwrap();
    let temporary = rig.root.join(format!(".orch-tmp-up-{}", session.simple()));
    assert!(temporary.exists());
    assert!(rig.dir.path().join("data/file-relay-roots.json").exists());
    let directory = std::mem::replace(&mut rig.dir, tempfile::tempdir().unwrap());
    let root = rig.root.clone();
    let store = rig.store.clone();
    drop(rig);
    clock.advance(chrono::Duration::hours(2));
    let (reports, _) = Reports::channel(256);
    let restarted = EnvHost::new(
        settings,
        Arc::new(clock),
        reports,
        Arc::new(store),
        Vec::new(),
    );
    restarted.prune_file_relays().await;
    let _directory = directory;
    assert!(
        !temporary.exists(),
        "known native upload roots survive restart without a source-tree scan"
    );
    assert!(!root.join("abandoned.txt").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn named_machine_reads_do_not_create_outside_write_authority() {
    use orch_link_contract::commands::FsAccess;
    use orch_link_contract::policy::FileReach;
    let rig = rig(&[("inside.txt", "inside")]).await;
    let outside = rig.dir.path().join("outside.txt");
    std::fs::write(&outside, "outside").unwrap();
    let path = outside.to_string_lossy().into_owned();
    let roots = FsStat {
        access: FsAccess::roots(),
        environment_id: rig.env,
        mount: None,
        path: path.clone(),
    };
    assert!(matches!(
        rig.host.fs_stat(&roots).await,
        Err(HostError::FileReachDenied)
    ));
    let access = FsAccess {
        view: Some(FileReach::Machine),
        manage: Some(FileReach::Roots),
    };
    let described = rig.host.fs_stat(&FsStat { access, ..roots }).await.unwrap();
    assert_eq!(described.entry.size, 7);
    rig.host
        .fs_copy(&FsCopy {
            access,
            environment_id: rig.env,
            from: path.clone(),
            to: "copied.txt".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(rig.root.join("copied.txt")).unwrap(),
        "outside"
    );
    assert!(matches!(
        rig.host
            .fs_remove(&FsRemove {
                access,
                environment_id: rig.env,
                path: path.clone(),
                recursive: false
            })
            .await,
        Err(HostError::FileReachDenied)
    ));
    assert!(outside.exists());
    let machine = FsAccess {
        view: Some(FileReach::Machine),
        manage: Some(FileReach::Machine),
    };
    rig.host
        .fs_remove(&FsRemove {
            access: machine,
            environment_id: rig.env,
            path,
            recursive: false,
        })
        .await
        .unwrap();
    assert!(!outside.exists());
    assert!(matches!(
        rig.host
            .fs_stat(&FsStat {
                access: FsAccess::default(),
                environment_id: rig.env,
                mount: None,
                path: "inside.txt".to_owned()
            })
            .await,
        Err(HostError::FileReachDenied)
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_machine_ceiling_still_bounds_an_explicit_machine_file_command() {
    use orch_link_contract::commands::FsAccess;
    use orch_link_contract::policy::FileReach;
    let rig = rig_with(&[], |settings, _| {
        settings.gates.files_reach = FileReach::Roots
    })
    .await;
    let outside = rig.dir.path().join("outside.txt");
    std::fs::write(&outside, "outside").unwrap();
    assert!(matches!(
        rig.host
            .fs_stat(&FsStat {
                access: FsAccess {
                    view: Some(FileReach::Machine),
                    manage: Some(FileReach::Machine)
                },
                environment_id: rig.env,
                mount: None,
                path: outside.to_string_lossy().into_owned()
            })
            .await,
        Err(HostError::FileReachDenied)
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_explicit_machine_path_follows_a_read_link_but_removes_only_the_link_entry() {
    use orch_link_contract::commands::FsAccess;
    use orch_link_contract::policy::FileReach;
    let rig = rig(&[]).await;
    let outside = rig.dir.path().join("outside.txt");
    std::fs::write(&outside, "kept").unwrap();
    std::os::unix::fs::symlink(&outside, rig.root.join("outside-link")).unwrap();
    let access = FsAccess {
        view: Some(FileReach::Machine),
        manage: Some(FileReach::Machine),
    };
    let stat = rig
        .host
        .fs_stat(&FsStat {
            access,
            environment_id: rig.env,
            mount: None,
            path: "outside-link".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(stat.entry.path, "outside-link");
    rig.host
        .fs_remove(&FsRemove {
            access,
            environment_id: rig.env,
            path: "outside-link".to_owned(),
            recursive: false,
        })
        .await
        .unwrap();
    assert!(!rig.root.join("outside-link").exists());
    assert_eq!(std::fs::read_to_string(outside).unwrap(), "kept");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_absolute_workspace_path_keeps_the_root_grant_and_its_native_exclusions() {
    use orch_link_contract::commands::FsAccess;
    let rig = rig(&[("inside.txt", "inside")]).await;
    let stat = rig
        .host
        .fs_stat(&FsStat {
            access: FsAccess::roots(),
            environment_id: rig.env,
            mount: None,
            path: rig.root.join("inside.txt").to_string_lossy().into_owned(),
        })
        .await
        .unwrap();
    assert_eq!(stat.entry.size, 6);
    assert!(matches!(
        rig.host
            .fs_stat(&FsStat {
                access: FsAccess::roots(),
                environment_id: rig.env,
                mount: None,
                path: rig
                    .root
                    .join("../outside.txt")
                    .to_string_lossy()
                    .into_owned()
            })
            .await,
        Err(HostError::FileReachDenied)
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_machine_directory_continuation_cannot_outlive_its_machine_bound() {
    use orch_link_contract::commands::{FsAccess, FsListPage};
    use orch_link_contract::policy::FileReach;
    let rig = rig(&[]).await;
    let outside = rig.dir.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    for name in ["a", "b", "c"] {
        std::fs::write(outside.join(name), name).unwrap();
    }
    let access = FsAccess {
        view: Some(FileReach::Machine),
        manage: None,
    };
    let mut request = FsList {
        prefix: None,
        access,
        environment_id: rig.env,
        mount: None,
        path: outside.to_string_lossy().into_owned(),
        watch_id: None,
        watch_instance: None,
        page: Some(FsListPage {
            cursor: None,
            limit: Some(1),
            generation: Some(rig.facts.generation),
        }),
    };
    let first = rig.host.fs_list(&request).await.unwrap();
    assert_eq!(first.entries.len(), 1);
    assert!(first.entries[0].path.starts_with(&request.path));
    assert_eq!(
        first.facts.unwrap().policy.kind,
        orch_api_contract::workspace::FileSourceKind::Machine
    );
    request.page.as_mut().unwrap().cursor = first.page.unwrap().next_cursor;
    assert!(request.page.as_ref().unwrap().cursor.is_some());
    rig.host.set_policy(
        Gates {
            files_reach: FileReach::Roots,
            ..Gates::OPEN
        },
        None,
        None,
        orch_envhost::mcp::McpGates {
            import: true,
            add: true,
        },
    );
    assert!(matches!(
        rig.host.fs_list(&request).await,
        Err(HostError::FileReachDenied)
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_roots_machine_bound_does_not_claim_to_confine_an_unconfined_human_shell() {
    let rig = rig_with(&[], |settings, _| {
        settings.gates.files_reach = orch_link_contract::policy::FileReach::Roots
    })
    .await;
    assert!(matches!(
        rig.host
            .pty_open(&orch_link_contract::commands::PtyOpen {
                environment_id: rig.env,
                terminal_id: orch_types::new_id(),
                cols: 80,
                rows: 24,
                cwd: String::new(),
                record: false
            })
            .await,
        Err(HostError::FileReachDenied)
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn folder_completion_filters_child_names_before_its_first_page() {
    use orch_link_contract::commands::{FsAccess, FsListPage};
    let rig = rig(&[
        ("cold-a", "a"),
        ("cold-b", "b"),
        ("Needle-one", "one"),
        ("needle-two", "two"),
    ])
    .await;
    let mut request = FsList {
        access: FsAccess::roots(),
        prefix: Some("needle".to_owned()),
        environment_id: rig.env,
        mount: None,
        path: String::new(),
        watch_id: None,
        watch_instance: None,
        page: Some(FsListPage {
            cursor: None,
            limit: Some(1),
            generation: Some(rig.facts.generation),
        }),
    };
    let first = rig.host.fs_list(&request).await.unwrap();
    assert_eq!(first.entries.len(), 1);
    assert!(first.entries[0].name.to_lowercase().starts_with("needle"));
    let first_name = first.entries[0].name.clone();
    request.page.as_mut().unwrap().cursor = first.page.unwrap().next_cursor;
    assert!(request.page.as_ref().unwrap().cursor.is_some());
    let second = rig.host.fs_list(&request).await.unwrap();
    let mut names = vec![first_name, second.entries[0].name.clone()];
    names.sort();
    assert_eq!(names, ["Needle-one", "needle-two"]);
    request.prefix = Some("cold".to_owned());
    assert!(matches!(
        rig.host.fs_list(&request).await,
        Err(HostError::Stale { .. })
    ));
}
