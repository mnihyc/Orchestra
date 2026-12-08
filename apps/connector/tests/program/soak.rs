//! A real connector process under a day's kind of load gives back what it used: its resident memory
//! and its open descriptors return near where they began once one housekeeping tick has run. To see
//! the numbers, `cargo test -p orch-connector --test program soak -- --nocapture` prints a line
//! beginning `SOAK`.
use super::*;
use anyhow::{Context, Result, ensure};
use orch_link_contract::commands::{
    CommandBody, EnvAttach, FsAccess, FsList, FsRelayDescribe, FsStat, IndexMode, PtyClose,
    PtyOpen, SessionClose, SessionOpen, TurnStart,
};
use orch_types::Time;
use serde_json::json;

/// Files in the tree that is hashed: a few thousand small ones, as a source tree has.
const FILES: usize = 3000;
/// Shells opened and closed, as a person opens terminals through a day.
const SHELLS: usize = 40;
/// Turns of the scripted harness, each with its session.
const TURNS: usize = 30;
/// How many commands are in flight together.
const WINDOW: usize = 32;
/// The housekeeping period is 5 s (`orch_heap::DEFAULT_PERIOD`); two periods and a margin.
/// How long after its start the connector's memory is read once, before any load.
const BOOT: Duration = Duration::from_secs(60);
/// Measured on a hosted run: 152 MiB at sixty seconds in this debug build; the bound is twice that.
const RSS_BOOT_KIB: u64 = 311_296;
const SETTLE: Duration = Duration::from_secs(13);
/// What a reading may grow from the quiet start to the end of the load and one tick: see the
/// assertions for how the numbers were chosen.
const RSS_GROWTH_KIB: u64 = 24_576;
/// What may stay open beyond the start once the load has ended and its streams have been idle for one housekeeping
/// period. Measured on a hosted run before the repair: 31 more (a spool segment for each of the thirty sessions and
/// one for the scripted harness: the thirty directories of the tree were never held), and 231 more before the first
/// repair, the `stat` files of ended processes. A stream's file is let go once nothing was written to it for
/// `orch_link::spool::IDLE_BEFORE_RELEASE` and all of it is on disk; the streams that are still at work (the
/// machine's own) keep theirs. Measured on a hosted run after the repair: none more than at the start (24 and 24), so
/// two are allowed for a stream that happens to be at work when the count is read.
const FD_GROWTH: usize = 2;

fn status_kib(pid: u32, field: &str) -> Result<u64> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status"))?;
    status
        .lines()
        .find_map(|line| line.strip_prefix(field))
        .and_then(|rest| rest.split_whitespace().next())
        .context("a field of /proc status")?
        .parse()
        .context("a number in /proc status")
}

fn descriptors(pid: u32) -> Result<usize> {
    Ok(std::fs::read_dir(format!("/proc/{pid}/fd"))?.count())
}

/// What the descriptors are, by the kind of thing each names, for the line that reports them.
fn descriptor_kinds(pid: u32) -> String {
    let mut kinds = std::collections::BTreeMap::<String, usize>::new();
    if let Ok(entries) = std::fs::read_dir(format!("/proc/{pid}/fd")) {
        for entry in entries.flatten() {
            let target = std::fs::read_link(entry.path())
                .map(|path| path.display().to_string())
                .unwrap_or_default();
            let kind = if target.starts_with("/proc/") && target.ends_with("/stat") {
                "proc-stat".to_owned()
            } else if let Some(rest) = target.strip_prefix("anon_inode:") {
                rest.to_owned()
            } else if target.starts_with("socket:") || target.starts_with("pipe:") {
                target.split(':').next().unwrap_or_default().to_owned()
            } else if target.starts_with('/') {
                "path".to_owned()
            } else {
                target
            };
            *kinds.entry(kind).or_default() += 1;
        }
    }
    format!("{kinds:?}")
}

/// What each descriptor of kind `path` names, with identifiers shortened to their kind, counted.
fn descriptor_paths(pid: u32, data: &Path, workspace: &Path) -> String {
    let mut names = std::collections::BTreeMap::<String, usize>::new();
    if let Ok(entries) = std::fs::read_dir(format!("/proc/{pid}/fd")) {
        for entry in entries.flatten() {
            let Ok(target) = std::fs::read_link(entry.path()) else {
                continue;
            };
            let mut shown = target.display().to_string();
            if !shown.starts_with('/') || shown.starts_with("/proc/") {
                continue;
            }
            for (prefix, word) in [
                (workspace.display().to_string(), "<workspace>"),
                (data.display().to_string(), "<data>"),
            ] {
                if let Some(rest) = shown.strip_prefix(&prefix) {
                    shown = format!("{word}{rest}");
                    break;
                }
            }
            let shortened: Vec<String> = shown
                .split('/')
                .map(|part| {
                    let hex = part.chars().filter(char::is_ascii_hexdigit).count();
                    if part.len() >= 16 && hex * 10 >= part.len() * 8 {
                        "*".to_owned()
                    } else if part.len() > 30 {
                        format!("{}*", &part[..part.len().min(8)])
                    } else if part.len() == 3
                        && part.starts_with('d')
                        && part[1..].chars().all(|c| c.is_ascii_digit())
                    {
                        "d##".to_owned()
                    } else {
                        part.to_owned()
                    }
                })
                .collect();
            *names.entry(shortened.join("/")).or_default() += 1;
        }
    }
    format!("{names:#?}")
}

async fn issue<B: CommandBody>(
    controller: &ScriptedController,
    key: &SerialKey,
    body: &B,
) -> Result<serde_json::Value> {
    let id = controller.issue(
        key,
        Time::new(chrono::Utc::now() + chrono::Duration::from_std(PATIENCE)?),
        body,
    );
    settle(controller, id).await
}

async fn settle(controller: &ScriptedController, id: Id) -> Result<serde_json::Value> {
    match tokio::time::timeout(PATIENCE, controller.wait_command(id)).await? {
        orch_link::commands::Progress::Succeeded(value) => Ok(value),
        other => anyhow::bail!("the command did not succeed: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_connector_that_hashed_a_tree_ran_shells_and_turns_gives_its_memory_and_descriptors_back()
-> Result<()> {
    let data = tempfile::tempdir()?;
    let work = tempfile::tempdir()?;
    let workspace = work.path().canonicalize()?;
    let (system, port) = start_system().await;
    let enrolled = program(data.path())
        .args(["enroll", "--url", &format!("https://127.0.0.1:{port}")])
        .args(["--token", &system.token(), "--name", "soak"])
        .args(["--roles", "environment,agent"])
        .output()
        .await?;
    ensure!(enrolled.status.success(), "the connector could not enroll");
    let mut share = program(data.path());
    share.args(["env", "add-root"]).arg(&workspace);
    succeeds(share).await;
    // Shells are off on a machine until its owner turns them on.
    let mut terminal = program(data.path());
    terminal.args(["policy", "set", "environment.terminal", "true"]);
    succeeds(terminal).await;
    let mut child = program(data.path())
        .arg("run")
        .kill_on_drop(true)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let pid = child.id().context("the program has no process id")?;
    let (machine, controller) = system.machine();
    ensure!(
        eventually(|| system.hub.session_of(machine).is_some()).await,
        "the connector did not sign in"
    );

    // What it holds sixty seconds after its start, with nothing asked of it: what it read and kept
    // while starting, and what start-up freed and the allocator kept.
    tokio::time::sleep(BOOT).await;
    let rss_boot = status_kib(pid, "VmRSS:")?;

    // The tree: thirty directories of one hundred small files each.
    for directory in 0..30 {
        let path = workspace.join(format!("d{directory:02}"));
        std::fs::create_dir(&path)?;
        for file in 0..FILES / 30 {
            let text = format!("file {directory} {file}\n").repeat(1 + (file * 7) % 90);
            std::fs::write(path.join(format!("f{file:03}.txt")), text)?;
        }
    }
    let environment = new_id();
    let key = SerialKey::Environment(environment);
    issue(
        &controller,
        &key,
        &EnvAttach {
            workspace: Default::default(),
            resources: None,
            data_generation: None,
            storage: None,
            data_sources: None,
            environment_id: environment,
            workspace_root: Some(workspace.to_string_lossy().into_owned()),
            ignore: Vec::new(),
            index: IndexMode::Live,
            mounts: Some(Vec::new()),
            variables: Default::default(),
            secrets: Default::default(),
        },
    )
    .await?;
    // The program at rest, with its environment attached and one answer given.
    issue(
        &controller,
        &key,
        &FsList {
            access: FsAccess::roots(),
            prefix: None,
            environment_id: environment,
            mount: None,
            path: String::new(),
            watch_id: None,
            watch_instance: None,
            page: None,
        },
    )
    .await?;
    tokio::time::sleep(SETTLE).await;
    let rss_start = status_kib(pid, "VmRSS:")?;
    let fds_start = descriptors(pid)?;
    let kinds_start = descriptor_kinds(pid);
    eprintln!(
        "SOAK path descriptors at start {}",
        descriptor_paths(pid, data.path(), &workspace)
    );

    // Hashing: every file's content is read to describe it.
    let mut paths = Vec::with_capacity(FILES);
    for directory in 0..30 {
        for file in 0..FILES / 30 {
            paths.push(format!("d{directory:02}/f{file:03}.txt"));
        }
    }
    for window in paths.chunks(WINDOW) {
        let ids: Vec<Id> = window
            .iter()
            .map(|path| {
                controller.issue(
                    &key,
                    Time::new(chrono::Utc::now() + chrono::Duration::minutes(5)),
                    &FsRelayDescribe {
                        access: FsAccess::roots(),
                        environment_id: environment,
                        mount: None,
                        path: path.clone(),
                    },
                )
            })
            .collect();
        for id in ids {
            settle(&controller, id).await?;
        }
    }
    for path in paths.iter().step_by(10) {
        issue(
            &controller,
            &key,
            &FsStat {
                access: FsAccess::roots(),
                environment_id: environment,
                mount: None,
                path: path.clone(),
            },
        )
        .await?;
    }

    // Shells: each starts a process with its reading threads and ends.
    for _ in 0..SHELLS {
        let terminal = new_id();
        issue(
            &controller,
            &SerialKey::None,
            &PtyOpen {
                environment_id: environment,
                terminal_id: terminal,
                cols: 100,
                rows: 30,
                cwd: String::new(),
                record: false,
            },
        )
        .await?;
        issue(
            &controller,
            &SerialKey::None,
            &PtyClose {
                terminal_id: terminal,
            },
        )
        .await?;
    }

    // Turns of the scripted harness, each with its session.
    let (provider, agent) = (new_id(), new_id());
    let agent_key = SerialKey::Harness {
        provider_id: provider,
        agent_id: agent,
    };
    issue(
        &controller,
        &agent_key,
        &serde_json::from_value::<AgentStart>(json!({
            "provider_id": provider, "agent_id": agent, "harness_kind": "fake",
            "profile": { "harness_version": null, "config": {}, "env": {} }, "home": null
        }))?,
    )
    .await?;
    for turn_number in 0..TURNS {
        let (thread, segment) = (new_id(), new_id());
        let open: SessionOpen = serde_json::from_value(json!({
            "agent_id": agent, "thread_id": thread, "segment_id": segment, "mode": "new",
            "native_session_ref": null, "archive": null, "history": null, "upto_turn_ordinal": null,
            "workspace_root": workspace, "instruction_root_marker": false,
            "directory": workspace, "cwd": workspace, "mounts": [],
            "model": "fake-large", "effort": "medium", "params": {},
            "approval_mode": "on_request", "web_action_wait_secs": 120, "sandbox_mode": "workspace",
            "instructions": "You are working inside Orch.", "memory": null, "arrangement": "together",
            "provider": { "path": "native", "provider_id": provider },
            "exec": { "executor": null, "environment_id": new_id(), "generation": 1 },
            "mcp": [], "orch_tools": [], "output_capture_bytes":67108864, "raw_events": false
        }))?;
        let thread_key = SerialKey::Thread(thread);
        issue(&controller, &thread_key, &open).await?;
        let turn: TurnStart = serde_json::from_value(json!({
            "thread_id": thread, "turn_id": new_id(), "text": format!("soak {turn_number}"),
            "images": [], "model": "fake-large", "effort": "high", "params": {},
            "approval_mode": "on_request", "sandbox_mode": "workspace"
        }))?;
        issue(&controller, &thread_key, &turn).await?;
        let stream = Stream::Session {
            thread_id: thread,
            segment_id: segment,
        }
        .to_string();
        ensure!(
            controller
                .wait_until(PATIENCE, |c| c
                    .applied(&stream)
                    .iter()
                    .any(|event| event.kind == "turn.completed"))
                .await,
            "a turn did not end"
        );
        issue(
            &controller,
            &thread_key,
            &SessionClose { thread_id: thread },
        )
        .await?;
    }
    let rss_loaded = status_kib(pid, "VmRSS:")?;
    let fds_loaded = descriptors(pid)?;

    // One housekeeping tick (and then another) later.
    tokio::time::sleep(SETTLE).await;
    let rss_after = status_kib(pid, "VmRSS:")?;
    let fds_after = descriptors(pid)?;
    eprintln!(
        "SOAK path descriptors after {}",
        descriptor_paths(pid, data.path(), &workspace)
    );
    eprintln!(
        "SOAK descriptors at start {kinds_start}; after {}",
        descriptor_kinds(pid)
    );
    eprintln!(
        "SOAK rss_boot_kib={rss_boot} rss_start_kib={rss_start} rss_loaded_kib={rss_loaded} rss_after_kib={rss_after} \
         fds_start={fds_start} fds_loaded={fds_loaded} fds_after={fds_after}"
    );
    ensure!(
        rss_boot <= RSS_BOOT_KIB,
        "the connector held {rss_boot} KiB sixty seconds after its start"
    );
    ensure!(
        rss_after <= rss_start + RSS_GROWTH_KIB,
        "the connector kept {} KiB more than it began with",
        rss_after.saturating_sub(rss_start)
    );
    ensure!(
        !descriptor_kinds(pid).contains("proc-stat"),
        "the connector still holds the stat file of a process that ended"
    );
    ensure!(
        fds_after <= fds_start + FD_GROWTH,
        "the connector holds {fds_after} descriptors, it began with {fds_start}"
    );
    child.kill().await?;
    Ok(())
}
