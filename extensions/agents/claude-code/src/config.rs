//! The names, limits and profile options of this adapter, each with the reason for its value.
//!
//! Everything that shapes behaviour and is not read from a request is here, so that a number never hides in
//! the code that uses it. The profile of an agent may override the few options of [`ProfileConfig`]; the
//! rest is fixed by what the harness does and by what Orch promises around it.

use std::time::Duration;

use orch_types::Json;
use serde::Deserialize;

/// The harness kind this adapter drives.
pub const KIND: &str = "claude-code";

/// The version of this adapter's declarations (`AgentDescriptor.adapter_version`).
pub const ADAPTER_VERSION: u32 = 1;

/// What a subscription of the harness is called where one is added or listed.
pub const SUBSCRIPTION_TITLE: &str = "Claude subscription";

/// The builds the adapter says it supports: the line (the same major and minor version) of the oldest build the whole
/// suite was proven on, from that build upward. A build of a later line is started and called untested; one older than
/// [`OLDEST_PROVEN_BUILD`] does not start. This is the status shown to people; the acts below do not follow it.
pub const SUPPORTED_RANGE: &str = ">=2.1.319, <2.2.0";

/// The oldest build the whole suite was proven on (2.1.319 and 2.1.322 both had it). Nothing that a new release alone
/// could switch back on is withheld from this build or any later one.
pub const OLDEST_PROVEN_BUILD: &str = "2.1.319";

/// The build Orch installs itself and the newest one the suite was proven on.
pub const SHIPPED_BUILD: &str = "2.1.322";

/// Whether `version` is at or above [`OLDEST_PROVEN_BUILD`], compared as versions, with no upper bound. A number that
/// cannot be read is not.
pub(crate) fn at_or_above_oldest_proven(version: &str) -> bool {
    match (
        semver::Version::parse(version),
        semver::Version::parse(OLDEST_PROVEN_BUILD),
    ) {
        (Ok(version), Ok(oldest)) => version >= oldest,
        _ => false,
    }
}

/// Whether the native UUID-prefix protocol (exact input checkpoints) is declared for `version`: for every build at or
/// above the oldest proven one. A later build that has really changed it fails at the use of the act, with the
/// program's own error, not beforehand.
pub(crate) fn input_prefix_supported(version: &str) -> bool {
    at_or_above_oldest_proven(version)
}

/// The build whose same-version native transcript is the one an archive is imported from.
pub(crate) const PORTABLE_ARCHIVE_CANDIDATE: &str = SHIPPED_BUILD;

/// The oldest build of which the reader's cases hold a recorded transcript (the session in
/// `tests/fixtures/adopt`). A transcript written by an older build is read all the same, as the program itself
/// resumes it; the record of the session says that the build is beyond what the cases cover.
pub(crate) const OLDEST_RECORDED_TRANSCRIPT: &str = "2.1.296";

/// The program looked up on the search path when no binary is given.
pub const PROGRAM: &str = "claude";

/// The format of an exported transcript. Named for the harness and for the line of versions it was written
/// by: a transcript from another line is refused on import.
pub const TRANSCRIPT_FORMAT: &str = "claude-code-jsonl-v1";

/// The directory name under the harness's `projects` directory in which every session of a home managed by
/// Orch keeps its transcript, whatever its working directory (`CLAUDE_CODE_PROJECT_DIR_NAME`). One place
/// means a session is found by its id alone.
pub const MANAGED_PROJECT_DIR: &str = "orch";

/// The directory of a home managed by Orch under which the harness keeps what the libraries it is made of keep
/// by the freedesktop rules where nothing says otherwise: a cache, its logs, data and configuration of their own.
/// Left alone they go below the account's home (`~/.cache`), among what people keep there, and are not in the home
/// the harness was given.
pub const MANAGED_XDG_DIR: &str = "xdg";

/// The variables of those rules, each with the directory below [`MANAGED_XDG_DIR`] it is pointed at.
pub const MANAGED_XDG_PLACES: [(&str, &str); 4] = [
    ("XDG_CACHE_HOME", "cache"),
    ("XDG_CONFIG_HOME", "config"),
    ("XDG_DATA_HOME", "data"),
    ("XDG_STATE_HOME", "state"),
];

/// How long an idle process of a session that works through Orch's executor stays alive: long enough that
/// a quick follow-up finds it, short enough that an idle thread holds no memory (the harness is about a
/// gibibyte for each running agent).
pub const DEFAULT_IDLE_EXIT_SECS: u64 = 300;

/// How long a turn may go without a word from the harness, while the harness waits for the model and for nothing
/// else, before the turn is ended and the process with it: fifteen minutes. The harness has deadlines of its own
/// for a model that does not answer (ten minutes for a request), so this is the one for a harness that has none
/// left; a model that thinks for a long time still says that it is alive, and a command that runs for a long time
/// is not waited for here at all.
pub const DEFAULT_SILENCE_SECS: u64 = 15 * 60;

/// How long the harness may go on announcing that it tries again, with nothing else between, before the turn is
/// ended and the process with it: ten minutes. Its own limit is ten tries over about two and a half minutes, so
/// this is only for a harness that is set to try longer, or for one that does not stop.
pub const DEFAULT_RETRY_PATIENCE_SECS: u64 = 10 * 60;

/// How long the harness is given to end a turn it was asked to stop (a person's Stop) before its process is ended,
/// and the turn with it: five seconds. The harness's own Esc stops at once, so a turn that still runs tools or asks
/// for approvals five seconds after the interrupt is not stopping; and it is well under the 30 seconds after which
/// the engine gives up on an unanswered interrupt and leaves the process running. The next turn starts a process
/// of its own that takes the session up where its transcript is.
pub const DEFAULT_STOP_GRACE_SECS: u64 = 5;

/// How long a request whose window is decided waits for its transcript to show it before it is reported as the
/// stream said it. Measured on the pinned build against runs of a sub-agent with two requests: the transcript held
/// all the lines of a message 0.10 to 0.25 s after the message ended; a second is four times the longest.
pub const DEFAULT_CHILD_USAGE_WAIT_MS: u64 = 1_000;

/// The profile options that hold back the end of a turn, as the descriptor declares them. A turn's completion waits
/// for the reports of its sub-agents for the option `child_usage_wait_ms` at the most and, when the program has been
/// told to stop, for [`EXIT_GRACE`] besides; the engine ends a turn by itself when an interrupt has gone unanswered
/// for `[engine] interrupt_force_secs` (30 seconds by default), and a completion held longer than that is the
/// engine's to give. The adapter keeps no limit of its own: the engine honours a value the profile sets or refuses
/// the profile, naming both numbers, and an option the profile does not set takes its default, or less where the
/// engine's time leaves less.
#[must_use]
pub fn turn_end_delays() -> Json {
    use orch_agent_contract::turn_end_delays::{Delay, TurnEndDelays};
    serde_json::to_value(TurnEndDelays {
        version: 1,
        delays: vec![Delay {
            pointer: "/child_usage_wait_ms".to_owned(),
            also_ms: u64::try_from(EXIT_GRACE.as_millis()).unwrap_or(u64::MAX),
            default_ms: DEFAULT_CHILD_USAGE_WAIT_MS,
            default_setting: None,
            pending_buffer: None,
        }],
    })
    .unwrap_or(Json::Null)
}

/// How long a process is given to end after its input is closed before it is killed: it has nothing left
/// to do, so a few seconds are plenty, and a hung one must not hold a session open.
pub const EXIT_GRACE: Duration = Duration::from_secs(8);

/// How long a process is given to answer the handshake that follows its start: the harness is a large
/// program that loads its settings, plugins and servers first.
pub const READY_TIMEOUT: Duration = Duration::from_secs(60);

/// How long the question of the harness's version, or of a sign-in, may take.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(30);

/// How long an added message may wait to be taken into the running turn before the call that added it
/// answers that it is queued. The link gives such a call thirty seconds; this leaves it room to answer.
pub const STEER_ACK_WAIT: Duration = Duration::from_secs(20);

/// How long a count of what fills the context is waited for: the harness asks the vendor's token counter
/// about each part of it, a second or two each. The link gives the command thirty seconds; this leaves it
/// room to answer that there is none.
pub const CONTEXT_COUNT_WAIT: Duration = Duration::from_secs(20);

/// How many lines of the harness's standard error are kept to explain a death.
pub const STDERR_KEPT_LINES: usize = 40;

/// The longest line the harness may write: a tool result can carry a whole file or an image, and nothing
/// the harness writes is larger than a request it can make of its model (32 MiB) plus its framing.
pub const FRAME_MAX_BYTES: usize = 64 * 1024 * 1024;

/// How many entries of the configuration directories (rules, commands, skills, agents, output styles) a stamp of
/// what a starting process reads holds ([`crate::directory_files`]). Those of a large project are some hundreds of
/// files, and looking at one takes microseconds, so a whole stamp stays within a few milliseconds on Linux and some
/// tens on Windows, where looking at a file costs ten times as much: far less than the start of a process it saves.
/// A session with more is not stamped and is started again before every turn, which is what a stamp of tens of
/// thousands of entries would cost there anyway. Profiles can change this default; `0` takes no stamp at all.
pub const DEFAULT_STAMP_ENTRIES: u64 = 4_096;

/// How many failed attempts in a row the harness announces before a turn says so to the people watching:
/// the first retries are routine, the fifth is not. Profiles can change this default.
pub const RETRY_NOTICE_ATTEMPT: u64 = 5;

/// What the harness's `fast_mode_state` says when the vendor's limit for the fast mode was reached and the harness went on at
/// the ordinary speed by itself (the other states are `on` and `off`).
pub const FAST_MODE_PAUSED: &str = "cooldown";

/// The largest frame that is kept whole as a diagnostic; a larger one is kept as a stub that says what it
/// was and how large, so that a file read by the agent does not fill the diagnostics.
pub const RAW_FRAME_MAX_BYTES: usize = 256 * 1024;

/// The profile's own options (`AgentProfile.config`), merged over the defaults. A value that is not of the
/// right type is ignored, so that a mistyped option never stops a harness from starting.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct ProfileConfig {
    /// Seconds an idle process stays alive when the harness works through Orch's executor; `0` keeps it.
    pub idle_exit_secs: u64,
    /// Legacy profile preference; the resolved thread background-wake setting governs conversations.
    /// Version and provider probes always keep autonomous background work disabled.
    pub background_tasks: bool,
    /// Whether the harness's own to-do tools are offered, which is what a plan is made of.
    pub todo_tools: bool,
    /// Which settings files the harness reads, as it names them (`user`, `project`, `local`, separated by
    /// commas). Only the project's own by default: in a runtime that is the instruction file, the skills
    /// and the settings of the thread's directory and nothing of anyone's home.
    pub setting_sources: String,
    /// Seconds a turn may go without a word from the harness, while it waits for the model, before the turn is
    /// ended and the process stopped; `0` never.
    pub silence_secs: u64,
    /// Seconds the harness may go on trying again, with nothing else between, before the turn is ended and the
    /// process stopped; `0` never.
    pub retry_patience_secs: u64,
    /// Seconds the harness is given to end a turn it was asked to stop before its process is ended and the turn is
    /// ended as stopped; `0` never (the engine's own wait for an unanswered interrupt then applies).
    pub stop_grace_secs: u64,
    /// Native retry number at which an error notice appears; zero means the first reported retry.
    /// Live retry status is always reported, independently of this threshold.
    pub retry_notice_attempt: u64,
    /// Milliseconds a request whose window is decided waits for its transcript to show the model's closing usage of it,
    /// before it is reported with the figures the stream gave; `0` is no wait at all. A turn's completion waits for
    /// these reports for this long at the most (see [`turn_end_delays`]). Not set, it is 1 000, or less where
    /// `[engine] interrupt_force_secs` leaves less after the 8 seconds the program is given to end; a value that is set
    /// is kept, and the engine refuses a profile that sets it so long that the wait and those 8 seconds do not fit
    /// under what the engine gives an unanswered interrupt.
    pub child_usage_wait_ms: u64,
    /// How many entries of rules, commands, skills, agents and output styles a stamp of what a starting process
    /// reads holds (see [`DEFAULT_STAMP_ENTRIES`]). A session with more is started again before every turn; `0`
    /// takes no stamp, so every session whose files are on this machine is.
    pub stamp_entries: u64,
}

impl Default for ProfileConfig {
    fn default() -> Self {
        Self {
            idle_exit_secs: DEFAULT_IDLE_EXIT_SECS,
            background_tasks: false,
            todo_tools: true,
            setting_sources: "project".to_owned(),
            silence_secs: DEFAULT_SILENCE_SECS,
            retry_patience_secs: DEFAULT_RETRY_PATIENCE_SECS,
            stop_grace_secs: DEFAULT_STOP_GRACE_SECS,
            retry_notice_attempt: RETRY_NOTICE_ATTEMPT,
            child_usage_wait_ms: DEFAULT_CHILD_USAGE_WAIT_MS,
            stamp_entries: DEFAULT_STAMP_ENTRIES,
        }
    }
}

impl ProfileConfig {
    /// The options a profile's `config` states; absent or unreadable ones keep their defaults.
    #[must_use]
    pub fn from_json(config: &Json) -> Self {
        let mut options = Self::default();
        let Some(map) = config.as_object() else {
            return options;
        };
        if let Some(secs) = map.get("idle_exit_secs").and_then(Json::as_u64) {
            options.idle_exit_secs = secs;
        }
        if let Some(on) = map.get("background_tasks").and_then(Json::as_bool) {
            options.background_tasks = on;
        }
        if let Some(on) = map.get("todo_tools").and_then(Json::as_bool) {
            options.todo_tools = on;
        }
        if let Some(secs) = map.get("silence_secs").and_then(Json::as_u64) {
            options.silence_secs = secs;
        }
        if let Some(secs) = map.get("retry_patience_secs").and_then(Json::as_u64) {
            options.retry_patience_secs = secs;
        }
        if let Some(secs) = map.get("stop_grace_secs").and_then(Json::as_u64) {
            options.stop_grace_secs = secs;
        }
        if let Some(attempt) = map.get("retry_notice_attempt").and_then(Json::as_u64) {
            options.retry_notice_attempt = attempt;
        }
        if let Some(wait) = map.get("child_usage_wait_ms").and_then(Json::as_u64) {
            options.child_usage_wait_ms = wait;
        }
        if let Some(entries) = map.get("stamp_entries").and_then(Json::as_u64) {
            options.stamp_entries = entries;
        }
        if let Some(sources) = map.get("setting_sources").and_then(Json::as_str) {
            let known = ["user", "project", "local"];
            if !sources.is_empty()
                && sources
                    .split(',')
                    .all(|source| known.contains(&source.trim()))
            {
                options.setting_sources = sources.replace(' ', "");
            }
        }
        options
    }

    /// How long a turn may be silent, `None` for as long as it takes.
    #[must_use]
    pub fn silence(&self) -> Option<Duration> {
        (self.silence_secs > 0).then(|| Duration::from_secs(self.silence_secs))
    }

    /// How long the harness may try again without end, `None` for as long as it takes.
    #[must_use]
    pub fn retry_patience(&self) -> Option<Duration> {
        (self.retry_patience_secs > 0).then(|| Duration::from_secs(self.retry_patience_secs))
    }

    /// How long a turn that was asked to stop is given before its process is ended, `None` for as long as it takes.
    #[must_use]
    pub fn stop_grace(&self) -> Option<Duration> {
        (self.stop_grace_secs > 0).then(|| Duration::from_secs(self.stop_grace_secs))
    }

    /// How long a due sub-agent request waits for its transcript.
    #[must_use]
    pub fn child_usage_wait(&self) -> Duration {
        Duration::from_millis(self.child_usage_wait_ms)
    }

    /// How long an idle process is kept, `None` for always.
    #[must_use]
    pub fn idle_exit(&self) -> Option<Duration> {
        (self.idle_exit_secs > 0).then(|| Duration::from_secs(self.idle_exit_secs))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_profile_that_says_nothing_gets_the_defaults() {
        let options = ProfileConfig::from_json(&json!({}));
        assert_eq!(options, ProfileConfig::default());
        assert_eq!(options.idle_exit(), Some(Duration::from_secs(300)));
        assert!(!options.background_tasks);
        assert_eq!(options.silence(), Some(Duration::from_secs(900)));
        assert_eq!(options.retry_patience(), Some(Duration::from_secs(600)));
        assert_eq!(options.stop_grace(), Some(Duration::from_secs(5)));
        assert_eq!(
            ProfileConfig::from_json(&json!({ "stop_grace_secs": 0 })).stop_grace(),
            None
        );
        assert_eq!(
            ProfileConfig::from_json(&json!({ "stop_grace_secs": 2 })).stop_grace(),
            Some(Duration::from_secs(2))
        );
    }

    #[test]
    fn the_size_of_a_stamp_is_a_default_a_profile_can_change() {
        assert_eq!(ProfileConfig::default().stamp_entries, 4_096);
        for value in [0, 100, 1_000_000] {
            assert_eq!(
                ProfileConfig::from_json(&json!({"stamp_entries":value})).stamp_entries,
                value
            );
        }
        assert_eq!(
            ProfileConfig::from_json(&json!({"stamp_entries":"many"})).stamp_entries,
            4_096
        );
    }

    #[test]
    fn retry_notices_have_a_configurable_default_without_delaying_live_status() {
        assert_eq!(ProfileConfig::default().retry_notice_attempt, 5);
        for value in [0, 2, 100] {
            assert_eq!(
                ProfileConfig::from_json(&json!({"retry_notice_attempt":value}))
                    .retry_notice_attempt,
                value
            );
        }
        assert_eq!(
            ProfileConfig::from_json(&json!({"retry_notice_attempt":"later"})).retry_notice_attempt,
            5
        );
    }

    #[test]
    fn the_wait_for_a_sub_agents_transcript_has_a_configurable_default() {
        assert_eq!(
            ProfileConfig::default().child_usage_wait(),
            Duration::from_secs(1)
        );
        assert_eq!(
            ProfileConfig::from_json(&json!({"child_usage_wait_ms":0})).child_usage_wait(),
            Duration::ZERO
        );
        assert_eq!(
            ProfileConfig::from_json(&json!({"child_usage_wait_ms":"long"})).child_usage_wait(),
            Duration::from_secs(1)
        );
        // Nothing is taken for the option here: what limits it is the engine's bound, which the descriptor lets the
        // engine fit the profile under.
        assert_eq!(
            ProfileConfig::from_json(&json!({"child_usage_wait_ms":60_000})).child_usage_wait(),
            Duration::from_secs(60)
        );
        let declared: orch_agent_contract::turn_end_delays::TurnEndDelays =
            serde_json::from_value(turn_end_delays()).unwrap();
        let bound = Duration::from_secs(30);
        let fits = (bound - EXIT_GRACE).as_millis();
        assert!(
            declared
                .check(
                    &json!({"child_usage_wait_ms": u64::try_from(fits).unwrap()}),
                    bound
                )
                .is_ok()
        );
        let refused = declared
            .check(
                &json!({"child_usage_wait_ms": u64::try_from(fits).unwrap() + 1}),
                bound,
            )
            .unwrap_err();
        assert!(
            refused.contains("child_usage_wait_ms") && refused.contains("interrupt_force_secs"),
            "{refused}"
        );
    }

    #[test]
    fn what_a_profile_states_replaces_the_default_and_a_wrong_type_is_ignored() {
        let options = ProfileConfig::from_json(&json!({
            "idle_exit_secs": 0, "background_tasks": true, "todo_tools": "yes"
        }));
        assert_eq!(options.idle_exit(), None, "zero keeps the process");
        assert!(options.background_tasks);
        assert!(
            options.todo_tools,
            "a text is no boolean, so the default stays"
        );
        assert_eq!(
            ProfileConfig::from_json(&json!("not an object")),
            ProfileConfig::default()
        );
        let patient =
            ProfileConfig::from_json(&json!({ "silence_secs": 0, "retry_patience_secs": 30 }));
        assert_eq!(
            (patient.silence(), patient.retry_patience()),
            (None, Some(Duration::from_secs(30)))
        );
    }
}
