//! A mode means the same when Orch's executor tools carry the work. What the harness's own tools do without
//! asking in every mode (a read, a search, the stopping of a background command) is answered without a person;
//! under "On request" a file change inside the thread's directory is allowed as the harness's own edit tools
//! would be; a command, a change outside the directory, and a change in any other mode are asked for.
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
    asked_in(tool, path, mode, inside, false).await
}

/// The same, in a turn that plans where `plan` says so.
async fn asked_in(
    tool: &str,
    path: &str,
    mode: ApprovalMode,
    inside: bool,
    plan: bool,
) -> (bool, Option<Json>) {
    let (_directory, program) = stand_in();
    let mut rig = rig(&program, mode).await;
    let path = if inside {
        format!("{}/{path}", rig.directory())
    } else {
        path.to_owned()
    };
    let mut turn = rig.turn(&format!("GO {tool} {path}"));
    turn.approval_mode = mode;
    turn.plan = plan;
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

/// The tools of both of the executor's sets whose counterparts in the harness need no permission.
const FREE: [&str; 9] = [
    "mcp__exec__Read",
    "mcp__exec__Glob",
    "mcp__exec__Grep",
    "mcp__exec__TaskStop",
    "mcp__exec__read",
    "mcp__exec__list",
    "mcp__exec__search",
    "mcp__exec__shell_output",
    "mcp__exec__shell_stop",
];

#[tokio::test]
async fn the_executors_reads_and_searches_are_answered_without_a_card_even_where_the_mode_asks_most()
 {
    // The path is outside the thread's directory on purpose: what a read reaches is the executor's to hold.
    for tool in FREE {
        let (requested, answer) = asked(tool, "/etc/hosts", ApprovalMode::Ask, false).await;
        assert!(!requested, "{tool}");
        assert_eq!(answer.unwrap()["behavior"], "allow", "{tool}");
    }
}

#[tokio::test]
async fn the_executors_reads_are_answered_without_a_card_under_on_request_and_while_planning() {
    for (mode, plan) in [
        (ApprovalMode::OnRequest, false),
        (ApprovalMode::OnRequest, true),
        (ApprovalMode::Ask, true),
    ] {
        let (requested, answer) = asked_in("mcp__exec__Read", "src/a.txt", mode, true, plan).await;
        assert!(!requested, "{mode:?} plan {plan}");
        assert_eq!(answer.unwrap()["behavior"], "allow", "{mode:?} plan {plan}");
    }
}

#[tokio::test]
async fn a_command_by_the_executor_is_asked_for_as_before() {
    for mode in [ApprovalMode::Ask, ApprovalMode::OnRequest] {
        let (requested, answer) = asked("mcp__exec__Bash", "src/a.txt", mode, true).await;
        assert!(requested, "{mode:?}");
        assert!(answer.is_none(), "{mode:?}");
    }
}

#[tokio::test]
async fn a_read_the_harness_asks_for_itself_or_for_another_server_is_left_as_it_was() {
    for tool in ["Read", "mcp__other__Read"] {
        let (requested, answer) = asked(tool, "/etc/hosts", ApprovalMode::OnRequest, false).await;
        assert!(requested, "{tool}");
        assert!(answer.is_none(), "{tool}");
    }
}
