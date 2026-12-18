//! A machine program's identity is its reported version, including a bounded unknown result.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncReadExt as _;
use tokio::process::Command;

/// A machine refresh and a version check at use share the same interactive bound.
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
/// A program that did not answer in time is asked once more, with this many times the time, before anything is
/// concluded: a first start of a container or a cold disk is slower than a program that has run before.
const RETRY_FACTOR: u32 = 3;
/// A version is one short line; a different program must not buffer arbitrary output.
const OUTPUT_LIMIT: u64 = 4096;

/// What asking a program for its version came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Reported {
    /// The program said its version.
    Version(String),
    /// The program answered, and what it said is no version (or it failed, or said too much).
    Unreadable,
    /// The program did not answer within the time, nor within the longer time of the second try.
    Unanswered { waited: Duration },
}

enum Output {
    Text(String),
    Failed,
    TimedOut,
}

/// Asks the confirmed file directly, with the connector's PATH and no environment values. A question that is not
/// answered in time is asked once more, with three times the time.
pub(super) async fn probe(program: &Path) -> Reported {
    let mut waited = Duration::ZERO;
    for time in [PROBE_TIMEOUT, PROBE_TIMEOUT * RETRY_FACTOR] {
        waited += time;
        match output(program, time).await {
            Output::Text(text) => {
                return parse(&text).map_or(Reported::Unreadable, Reported::Version);
            }
            Output::Failed => return Reported::Unreadable,
            Output::TimedOut => {}
        }
    }
    Reported::Unanswered { waited }
}

/// The version the program reports, "unknown" where it reports none.
pub(super) async fn reported(program: &Path) -> String {
    match probe(program).await {
        Reported::Version(version) => version,
        Reported::Unreadable | Reported::Unanswered { .. } => "unknown".to_owned(),
    }
}

async fn output(program: &Path, time: Duration) -> Output {
    let mut command = Command::new(program);
    command.env_clear();
    if let Some(path) = std::env::var_os("PATH") {
        command.env("PATH", path);
    }
    let Ok(mut child) = command
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
    else {
        return Output::Failed;
    };
    let Some(stdout) = child.stdout.take() else {
        return Output::Failed;
    };
    let answered = tokio::time::timeout(time, async {
        let mut bytes = Vec::new();
        stdout
            .take(OUTPUT_LIMIT + 1)
            .read_to_end(&mut bytes)
            .await
            .ok()?;
        if bytes.len() > OUTPUT_LIMIT as usize {
            return None;
        }
        child.wait().await.ok()?.success().then_some(())?;
        String::from_utf8(bytes).ok()
    })
    .await;
    if !matches!(child.try_wait(), Ok(Some(_))) {
        let _ = child.kill().await;
    }
    match answered {
        Ok(Some(text)) => Output::Text(text),
        Ok(None) => Output::Failed,
        Err(_) => Output::TimedOut,
    }
}

fn parse(text: &str) -> Option<String> {
    text.split_whitespace().find_map(|word| {
        semver::Version::parse(word.strip_prefix('v').unwrap_or(word))
            .ok()
            .map(|version| version.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn the_first_semantic_word_drops_exactly_one_leading_v() {
        assert_eq!(parse("tool vv1.2.3 v1.2.4 1.2.5"), Some("1.2.4".into()));
        assert_eq!(parse("tool v1.2.3-rc.1"), Some("1.2.3-rc.1".into()));
        assert_eq!(parse("tool unknown vv1.2.3"), None);
    }
}
