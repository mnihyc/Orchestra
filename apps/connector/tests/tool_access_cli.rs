//! The real executable sets the machine's own ceiling for the agents' tools, as asked or as strict as the listed
//! programs can keep, and says what it set.
#![cfg(unix)]
#![allow(clippy::unwrap_used, reason = "a test fails by panicking")]

use std::path::Path;

fn run(data: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_orch-connector"))
        .env_clear()
        .env("HOME", data)
        .env("PATH", "/usr/bin:/bin")
        .arg("--data-dir")
        .arg(data)
        .arg("tool-access")
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[test]
fn the_real_tool_access_command_sets_and_says_the_ceiling() {
    let data = tempfile::tempdir().unwrap();
    let identity = data.path().join("identity");
    std::fs::create_dir_all(&identity).unwrap();
    std::fs::write(identity.join(orch_pki::enrollment::KEY_FILE), b"").unwrap();
    std::fs::write(
        identity.join(orch_connector_core::enrollment::RECORD_FILE),
        b"",
    )
    .unwrap();
    assert_eq!(
        run(data.path(), &[]),
        "Tool access on this computer: Workspace"
    );
    assert_eq!(
        run(data.path(), &["full"]),
        "Tool access on this computer: Full access"
    );
    assert_eq!(
        run(data.path(), &[]),
        "Tool access on this computer: Full access"
    );
    assert_eq!(
        run(data.path(), &["workspace"]),
        "Tool access on this computer: Workspace"
    );
    // No program is listed, so nothing stands in the way of Workspace.
    assert_eq!(
        run(data.path(), &["keep"]),
        "Tool access on this computer: Workspace (every listed program can keep it here)"
    );
    // The machine's own limits show it.
    let policy = std::process::Command::new(env!("CARGO_BIN_EXE_orch-connector"))
        .env_clear()
        .env("HOME", data.path())
        .arg("--data-dir")
        .arg(data.path())
        .args(["policy", "show"])
        .output()
        .unwrap();
    assert!(
        String::from_utf8(policy.stdout)
            .unwrap()
            .contains("agent.max_sandbox")
    );
}
