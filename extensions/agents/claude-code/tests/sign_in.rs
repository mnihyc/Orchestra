//! What the program says of its own sign-in, read as the person's program answers it before and after it renews
//! its login by itself: nothing is started, refreshed or re-linked, and nothing of the account is kept.
#![cfg(unix)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]

use orch_adapter_claude_code::process::DirectLauncher;
use orch_adapter_claude_code::provider::{self, SignInReading};
use orch_types::Time;
use serde_json::json;
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

fn at(text: &str) -> Time {
    text.parse().unwrap()
}

/// A program that prints what is in `answer` and exits with the code in `code`, the way `claude auth status` does.
fn program(directory: &Path) -> std::path::PathBuf {
    let path = directory.join("claude");
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\n[ \"$1 $2 $3\" = 'auth status --json' ] || exit 64\ncat '{}'\nexit \"$(cat '{}')\"\n",
            directory.join("answer").display(),
            directory.join("code").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn says(directory: &Path, answer: &str, code: i32) {
    std::fs::write(directory.join("answer"), answer).unwrap();
    std::fs::write(directory.join("code"), code.to_string()).unwrap();
}

/// The login file the program keeps, without the token that renews it.
fn login(home: &Path, expires: Time, renews: bool) {
    std::fs::create_dir_all(home).unwrap();
    let mut oauth = json!({"accessToken": "made-up-access", "expiresAt": expires.unix_millis()});
    if renews {
        oauth["refreshToken"] = json!("made-up-refresh");
    }
    std::fs::write(
        home.join(".credentials.json"),
        json!({"claudeAiOauth": oauth}).to_string(),
    )
    .unwrap();
}

fn person(home: &Path) -> BTreeMap<String, String> {
    BTreeMap::from([("CLAUDE_CONFIG_DIR".to_owned(), home.display().to_string())])
}

#[tokio::test]
async fn a_lapsed_login_that_the_program_renewed_reads_signed_in_again_with_its_new_lapse() {
    let directory = tempfile::tempdir().unwrap();
    let home = directory.path().join("home");
    let claude = program(directory.path());
    let now = at("2026-12-05T14:00:00Z");
    says(
        directory.path(),
        r#"{"loggedIn":true,"authMethod":"claude.ai"}"#,
        0,
    );

    login(&home, at("2026-12-05T13:49:00Z"), false);
    let before = provider::read_sign_in(&DirectLauncher, &claude, &person(&home), now).await;
    assert_eq!(
        before,
        SignInReading {
            signed_in: Some(false),
            lapses_at: Some(at("2026-12-05T13:49:00Z"))
        },
        "a login that cannot renew itself and has lapsed is not a sign-in"
    );

    let files = provider::sign_in_files(&person(&home));
    let seen: Vec<_> = files
        .iter()
        .map(|file| std::fs::metadata(file).ok().map(|meta| meta.len()))
        .collect();
    login(&home, at("2026-12-05T22:10:00Z"), false);
    let after = provider::read_sign_in(&DirectLauncher, &claude, &person(&home), now).await;
    assert_eq!(
        after,
        SignInReading {
            signed_in: Some(true),
            lapses_at: Some(at("2026-12-05T22:10:00Z"))
        }
    );
    assert!(files[0].ends_with(".credentials.json") && files[1].ends_with("settings.json"));
    assert!(
        seen[0].is_some(),
        "the file the connector watches is the login file"
    );
}

#[tokio::test]
async fn a_login_that_renews_itself_reports_no_lapse_and_a_program_that_says_no_is_not_signed_in() {
    let directory = tempfile::tempdir().unwrap();
    let home = directory.path().join("home");
    let claude = program(directory.path());
    let now = at("2026-12-05T14:00:00Z");
    login(&home, at("2026-12-05T13:49:00Z"), true);
    says(directory.path(), r#"{"loggedIn":true}"#, 0);
    assert_eq!(
        provider::read_sign_in(&DirectLauncher, &claude, &person(&home), now).await,
        SignInReading {
            signed_in: Some(true),
            lapses_at: None
        }
    );
    says(directory.path(), r#"{"loggedIn":false}"#, 1);
    assert_eq!(
        provider::read_sign_in(&DirectLauncher, &claude, &person(&home), now)
            .await
            .signed_in,
        Some(false)
    );
}

#[tokio::test]
async fn a_program_that_does_not_answer_in_its_own_form_cannot_be_told() {
    let directory = tempfile::tempdir().unwrap();
    let claude = program(directory.path());
    says(directory.path(), "this is not json", 0);
    let reading = provider::read_sign_in(
        &DirectLauncher,
        &claude,
        &person(&directory.path().join("none")),
        at("2026-12-05T14:00:00Z"),
    )
    .await;
    assert_eq!(reading.signed_in, None);
    let missing = provider::read_sign_in(
        &DirectLauncher,
        &directory.path().join("no-such-program"),
        &BTreeMap::new(),
        at("2026-12-05T14:00:00Z"),
    )
    .await;
    assert_eq!(missing.signed_in, None);
}
