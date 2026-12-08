//! The flags the adapter passes to Claude Code are the flags every build is checked for
//! (the interface of the manifest of the program), apart from the two its help does not list.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]

use std::collections::BTreeSet;
use std::path::Path;

use orch_agent_programs::manifest::Need;

/// Flags the adapter passes that Claude Code's help does not list, so that no build can be checked for them; and
/// the flag of `claude auth status`, a command of its own. `--max-turns` is accepted and not listed: asked of the real
/// program without a model turn (`claude --max-turns 1 mcp list`), it runs the command, while an invented option
/// (`claude --no-such-option-xyz mcp list`) is refused with "unknown option".
const UNLISTED: [&str; 4] = [
    "--append-system-prompt-file",
    "--max-turns",
    "--resume-session-at",
    "--json",
];

/// The flags of bubblewrap, the sandbox tool the adapter starts to prove that Claude Code's own sandbox can start
/// where it runs (`sandbox.rs`): another program's, so no build of Claude Code is checked for them, and they are
/// listed here apart from Claude Code's, so that neither list hides a flag of the other.
const BUBBLEWRAP: [&str; 8] = [
    "--die-with-parent",
    "--dev",
    "--new-session",
    "--proc",
    "--ro-bind",
    "--unshare-net",
    "--unshare-pid",
    "--version",
];

/// The source file that starts the sandbox tool.
const SANDBOX: &str = "sandbox.rs";

/// The code of every source file, without its tests; `sandbox` says whether the file that starts the sandbox
/// tool is the one wanted, or every other.
fn code(sandbox: bool) -> String {
    let mut all = String::new();
    let mut pending = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs")
                && (path.file_name().is_some_and(|name| name == SANDBOX) == sandbox)
            {
                let text = std::fs::read_to_string(&path).unwrap();
                all.push_str(text.split("#[cfg(test)]").next().unwrap());
                all.push('\n');
            }
        }
    }
    all
}

/// Every flag a string literal of `code` begins with.
fn flags(code: &str) -> BTreeSet<String> {
    code.split('"')
        .skip(1)
        .step_by(2)
        .filter(|literal| {
            literal
                .strip_prefix("--")
                .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_alphabetic()))
        })
        .map(|literal| {
            literal
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
                .next()
                .unwrap()
                .to_owned()
        })
        .collect()
}

#[test]
fn every_flag_the_adapter_passes_is_checked_in_each_build_and_every_flag_checked_is_passed() {
    let code = code(false);
    let manifest = orch_adapter_claude_code::descriptor::manifest();
    let needs: &[Need] = &manifest.checks.interface.as_ref().unwrap().needs;
    let listed: BTreeSet<&str> = needs.iter().map(|need| need.name.as_str()).collect();
    let unchecked: Vec<String> = flags(&code)
        .into_iter()
        .filter(|flag| !listed.contains(flag.as_str()) && !UNLISTED.contains(&flag.as_str()))
        .collect();
    assert!(
        unchecked.is_empty(),
        "flags the adapter passes that no build is checked for: {unchecked:?}"
    );
    let unused: Vec<&str> = listed
        .iter()
        .filter(|flag| !code.contains(&format!("\"{flag}")))
        .copied()
        .collect();
    assert!(
        unused.is_empty(),
        "flags checked that the adapter does not pass: {unused:?}"
    );
}

#[test]
fn the_flags_of_the_sandbox_tool_are_listed_apart_from_those_of_claude_code() {
    let started: BTreeSet<String> = flags(&code(true));
    let listed: BTreeSet<String> = BUBBLEWRAP.iter().map(|flag| (*flag).to_owned()).collect();
    assert_eq!(
        started, listed,
        "the sandbox tool's flags in sandbox.rs and the list of them here must be the same"
    );
}
