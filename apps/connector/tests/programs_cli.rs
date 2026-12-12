//! The real executable finds the agent programs on this computer by the connector's own search, and names them in the
//! machine's own limits: `programs` shows, `programs use-found` lists, and listing twice changes nothing.
#![cfg(unix)]
#![allow(clippy::unwrap_used, reason = "a test fails by panicking")]

use std::{os::unix::fs::PermissionsExt, path::Path};

fn programs(data: &Path, bin: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_orch-connector"))
        .env_clear()
        .env("HOME", data)
        .env("XDG_CONFIG_HOME", data.join("config-home"))
        .env("XDG_DATA_HOME", data.join("data-home"))
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .current_dir(data)
        .arg("--data-dir")
        .arg(data)
        .arg("programs")
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn the_real_programs_command_lists_what_the_search_finds_once() {
    let data = tempfile::tempdir().unwrap();
    // What an enrolled data directory holds, as far as the local commands look.
    let identity = data.path().join("identity");
    std::fs::create_dir_all(&identity).unwrap();
    std::fs::write(identity.join(orch_pki::enrollment::KEY_FILE), b"").unwrap();
    std::fs::write(
        identity.join(orch_connector_core::enrollment::RECORD_FILE),
        b"",
    )
    .unwrap();
    // A program of the Claude Code adapter that answers `--version`, first on the search path.
    let bin = tempfile::tempdir().unwrap();
    let claude = bin.path().join("claude");
    std::fs::write(&claude, "#!/bin/sh\necho '2.1.9 (Claude Code)'\n").unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    // The command names the program as the search found it; where the temporary directory lies behind a link (macOS's
    // /var is /private/var), that is either spelling of the one file.
    let given = claude.to_string_lossy().into_owned();
    let canonical = std::fs::canonicalize(&claude)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let says = |text: &str, state: &str| {
        text.lines().any(|line| {
            line.starts_with("Claude Code")
                && [&given, &canonical]
                    .iter()
                    .any(|path| line.contains(&format!("at {path}: {state}")))
        })
    };

    let shown = programs(data.path(), bin.path(), &[]);
    assert!(says(&shown, "found, not listed"), "{shown}");
    let listed = programs(data.path(), bin.path(), &["use-found"]);
    assert!(says(&listed, "listed"), "{listed}");
    // It is the machine's own limit now, and the same search names it again as listed.
    let again = programs(data.path(), bin.path(), &["list"]);
    assert!(says(&again, "listed"), "{again}");
    assert_eq!(programs(data.path(), bin.path(), &["use-found"]), again);
    let policy = std::process::Command::new(env!("CARGO_BIN_EXE_orch-connector"))
        .env_clear()
        .env("HOME", data.path())
        .arg("--data-dir")
        .arg(data.path())
        .args(["policy", "show"])
        .output()
        .unwrap();
    let policy = String::from_utf8(policy.stdout).unwrap();
    assert!(
        policy.contains("agent.harnesses")
            && (policy.contains(&given) || policy.contains(&canonical)),
        "{policy}"
    );
}
