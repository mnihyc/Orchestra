//! What one request cost: the database statements it issued and the time they took, and the round trips it made to
//! machines with the time it waited for them. Read once, as the `Server-Timing` header of the answer.
//!
//! A request runs under [`scope`]; statements are noted by the layer in [`crate::database`], which sees every SQLx
//! statement event on the task that polls the query, and machine waits are noted where a command's answer is awaited.
//! What it cannot see: work spawned onto another task (it ends up in no request), and a statement whose logging was
//! turned off for its connection.

use std::future::Future;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

/// The counters of one request.
#[derive(Debug, Default)]
pub struct Cost {
    statements: AtomicU64,
    database_micros: AtomicU64,
    machine_trips: AtomicU64,
    machine_micros: AtomicU64,
    listed: Mutex<Vec<(String, f64)>>,
}

/// Whether each statement is also listed, by the first words of its text, in the answer's header (off: a process
/// that is asked to say what its requests issue turns it on; tests do).
static LIST_STATEMENTS: AtomicBool = AtomicBool::new(false);

/// Turns the listing of statements in `Server-Timing` on or off for this process.
pub fn list_statements(on: bool) {
    LIST_STATEMENTS.store(on, Ordering::Relaxed);
}

/// Whether statements are being listed.
#[must_use]
pub fn listing() -> bool {
    LIST_STATEMENTS.load(Ordering::Relaxed)
}

/// The functions of the program that asked for the statement being run, nearest first, from the stack of the task that
/// runs it: only for a listing (it costs a stack walk a statement). The names are the program's own (`orch_…`), without
/// closures and hashes, and each once in a row.
#[must_use]
pub fn callers() -> String {
    let trace = std::backtrace::Backtrace::force_capture().to_string();
    let mut names: Vec<String> = Vec::new();
    for line in trace.lines() {
        let Some((_, name)) = line.trim().split_once(": ") else {
            continue;
        };
        if !name.starts_with("orch_") || name.starts_with("orch_telemetry") {
            continue;
        }
        let mut name = name.to_owned();
        if let Some(at) = name.rfind("::h")
            && name[at + 3..].chars().all(|c| c.is_ascii_hexdigit())
        {
            name.truncate(at);
        }
        let name = name.replace("::{{closure}}", "");
        if names.last() != Some(&name) {
            names.push(name);
        }
    }
    names.truncate(7);
    names.join(" < ")
}

/// A request's counters, read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    /// Statements issued.
    pub statements: u64,
    /// Seconds the statements took, summed (statements of one request mostly run one after another).
    pub database_seconds: f64,
    /// Commands whose answer was waited for.
    pub machine_trips: u64,
    /// Seconds spent waiting for them.
    pub machine_seconds: f64,
}

/// The first words of a statement's text and how long it took, when listing is on ([`list_statements`]).
pub type Listed = Vec<(String, f64)>;

tokio::task_local! {
    static CURRENT: Arc<Cost>;
}

/// Runs `work` with counters of its own, and gives them back with its result.
pub async fn scope<F: Future>(work: F) -> (F::Output, Reading, Listed) {
    let cost = Arc::new(Cost::default());
    let output = CURRENT.scope(Arc::clone(&cost), work).await;
    let listed = std::mem::take(
        &mut *cost
            .listed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    );
    (output, cost.read(), listed)
}

fn micros(seconds: f64) -> u64 {
    // Rounded to a microsecond; a negative or non-finite figure counts as nothing.
    if seconds.is_finite() && seconds > 0.0 {
        (seconds * 1_000_000.0).round() as u64
    } else {
        0
    }
}

/// Notes one statement that took `seconds`, for the request running on this task (none: nothing).
pub fn note_statement(seconds: f64, summary: &str, callers: &str) {
    let _ = CURRENT.try_with(|cost| {
        if LIST_STATEMENTS.load(Ordering::Relaxed) {
            cost.listed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((
                    format!(
                        "{} | {callers}",
                        summary.chars().take(40).collect::<String>()
                    ),
                    seconds,
                ));
        }
        cost.statements.fetch_add(1, Ordering::Relaxed);
        cost.database_micros
            .fetch_add(micros(seconds), Ordering::Relaxed);
    });
}

/// Notes one wait for a machine's answer that took `waited`.
pub fn note_machine_wait(waited: Duration) {
    let _ = CURRENT.try_with(|cost| {
        cost.machine_trips.fetch_add(1, Ordering::Relaxed);
        cost.machine_micros
            .fetch_add(micros(waited.as_secs_f64()), Ordering::Relaxed);
    });
}

impl Cost {
    fn read(&self) -> Reading {
        Reading {
            statements: self.statements.load(Ordering::Relaxed),
            database_seconds: self.database_micros.load(Ordering::Relaxed) as f64 / 1_000_000.0,
            machine_trips: self.machine_trips.load(Ordering::Relaxed),
            machine_seconds: self.machine_micros.load(Ordering::Relaxed) as f64 / 1_000_000.0,
        }
    }
}

impl Reading {
    /// The value of a `Server-Timing` header: the whole time, the database's part with its statement count, and the
    /// machines' part with its round trips (durations in milliseconds, as the header defines them).
    #[must_use]
    pub fn server_timing(&self, total: Duration) -> String {
        format!(
            "total;dur={:.1}, db;dur={:.1};desc=\"{} statements\", machine;dur={:.1};desc=\"{} round trips\"",
            total.as_secs_f64() * 1000.0,
            self.database_seconds * 1000.0,
            self.statements,
            self.machine_seconds * 1000.0,
            self.machine_trips,
        )
    }
}

/// The listed statements as `Server-Timing` metrics `s1`, `s2`, …: duration, and the first words as the description
/// (quotes, control and non-ASCII characters replaced, at most 400 characters).
#[must_use]
pub fn listed_metrics(listed: &Listed) -> String {
    listed
        .iter()
        .enumerate()
        .map(|(n, (summary, seconds))| {
            let words: String = summary
                .chars()
                .map(|c| {
                    if c == '"' || c == '\\' || !c.is_ascii() || c.is_control() {
                        ' '
                    } else {
                        c
                    }
                })
                .take(400)
                .collect();
            format!(
                ", s{};dur={:.2};desc=\"{}\"",
                n + 1,
                seconds * 1000.0,
                words
            )
        })
        .collect()
}
