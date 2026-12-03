//! Under "On request" a file change by Orch's executor tools inside the thread's directory is allowed as the
//! harness's own edit tools would be; outside it, and in any other mode, a person is asked.
#![cfg(unix)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use common::Rig;
use orch_agent_contract::adapter::AgentAdapter;
use orch_agent_contract::descriptor::ApprovalMode;
use orch_agent_contract::events::SessionEvent;
use orch_agent_contract::session::SessionMode;
use orch_types::Json;
use serde_json::json;

// This stand-in only exchanges protocol frames. It never executes the requested command.
const HARNESS: &str = r#"#!/usr/bin/env python3
import json, os, sys
if '--version' in sys.argv:
    print('__RELEASE_CLAUDE_VERSION__ (Claude Code)')
    sys.exit(0)
def send(frame):
    print(json.dumps(frame, separators=(',', ':')), flush=True)
for line in sys.stdin:
    frame = json.loads(line)
    if frame.get('type') == 'control_request':
        send({'type':'control_response','response':{'subtype':'success','request_id':frame['request_id'],'response':{}}})
    elif frame.get('type') == 'user':
        content = frame['message']['content']
        text = content if isinstance(content, str) else ''.join(b.get('text', '') for b in content)
        words = text.split()
        at = words.index('GO')
        tool = words[at + 1]
        path = words[at + 2]
        send({'type':'control_request','request_id':'ask-1','request':{'subtype':'can_use_tool','tool_name':tool,'input':{'file_path':path,'content':'x'},'tool_use_id':'tool-1'}})
    elif frame.get('type') == 'control_response':
        with open(sys.argv[0] + '.answers', 'a', encoding='utf-8') as out:
            out.write(json.dumps(frame) + '\n')
        send({'type':'result','subtype':'success','is_error':False,'terminal_reason':'completed','result':'done','usage':{'input_tokens':1,'output_tokens':1}})
"#;

fn stand_in() -> (tempfile::TempDir, PathBuf) {
    let directory = tempfile::tempdir().unwrap();
    let program = directory.path().join("harness");
    let builds: Vec<Json> =
        serde_json::from_str(include_str!("../../../../deploy/harness-builds.json")).unwrap();
    // Match the release's native fixture build instead of keeping an obsolete protocol version here.
    let version = builds
        .iter()
        .find(|build| {
            build["kind"] == "claude-code"
                && build["os"] == "linux"
                && build["arch"] == "x86_64"
                && build["is_default"] == true
        })
        .and_then(|build| build["version"].as_str())
        .expect("the release declares its default Claude Code fixture build");
    std::fs::write(
        &program,
        HARNESS.replace("__RELEASE_CLAUDE_VERSION__", version),
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    (directory, program)
}

fn records(program: &Path, suffix: &str) -> Vec<Json> {
    std::fs::read_to_string(format!("{}{suffix}", program.display()))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

async fn rig(program: &Path) -> Rig {
    let mut rig = Rig::standing_in(program).await;
    rig.start_quick().await;
    let mut spec = rig.spec(SessionMode::New, None);
    spec.settings.approval_mode = ApprovalMode::Bypass;
    rig.open_with(spec).await;
    rig
}

async fn rig(program: &Path, mode: ApprovalMode) -> Rig {
    let mut rig = Rig::standing_in(program).await;
    rig.start_quick().await;
    let mut spec = rig.spec(SessionMode::New, None);
    spec.settings.approval_mode = mode;
    rig.open_with(spec).await;
    rig
}

/// Asks for `tool` at `path` in a turn of `mode`; whether a person was asked, and what was answered.
async fn asked(tool: &str, path: &str, mode: ApprovalMode, inside: bool) -> (bool, Option<Json>) {
    let (_directory, program) = stand_in();
    let mut rig = rig(&program, mode).await;
    let path = if inside {
        format!("{}/{path}", rig.directory())
    } else {
        path.to_owned()
    };
    let mut turn = rig.turn(&format!("GO {tool} {path}"));
    turn.approval_mode = mode;
    rig.adapter.start_turn(turn).await.unwrap();
    let events = rig
        .until(
            |event| {
                matches!(
                    event,
                    SessionEvent::ApprovalRequested(_) | SessionEvent::TurnCompleted(_)
                )
            },
            20,
        )
        .await;
    let requested = events
        .iter()
        .any(|event| matches!(event, SessionEvent::ApprovalRequested(_)));
    let answer = records(&program, ".answers")
        .first()
        .map(|record| record["response"]["response"].clone());
    rig.adapter.stop().await.unwrap();
    (requested, answer)
}

#[tokio::test]
async fn on_request_allows_the_executors_file_changes_inside_the_directory_without_a_card() {
    for tool in ["mcp__exec__Write", "mcp__exec__Edit"] {
        let (requested, answer) = asked(tool, "src/a.txt", ApprovalMode::OnRequest, true).await;
        assert!(!requested, "{tool}");
        assert_eq!(answer.unwrap()["behavior"], "allow", "{tool}");
    }
}

#[tokio::test]
async fn on_request_asks_for_a_file_change_outside_the_directory() {
    let (requested, answer) = asked(
        "mcp__exec__Write",
        "/etc/outside.txt",
        ApprovalMode::OnRequest,
        false,
    )
    .await;
    assert!(requested);
    assert!(answer.is_none());
}

#[tokio::test]
async fn ask_still_asks_for_a_file_change_inside_the_directory() {
    let (requested, answer) = asked("mcp__exec__Write", "src/a.txt", ApprovalMode::Ask, true).await;
    assert!(requested);
    assert!(answer.is_none());
}

#[tokio::test]
async fn a_request_of_the_harnesss_own_tool_is_left_as_it_was() {
    let (requested, answer) = asked("Write", "src/a.txt", ApprovalMode::OnRequest, true).await;
    assert!(requested);
    assert!(answer.is_none());
}
