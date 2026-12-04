//! The commands that only read or change what is in the data directory: `status`, `policy`, `env` and
//! `provider set-key`.
//!
//! They work on the files and need no session, so they work with the connector stopped. A connector that
//! is running reads its limits when it starts, when the system hands it a change of a key it was given, and
//! within seconds of a change of its file: a limit changed here is in force at once.

use std::path::Path;

use anyhow::Context;
use orch_connector_core::LocalProgram;
use orch_connector_core::enrollment::{DataDir, roles_of};
use orch_connector_core::policy::PolicyStore;
use orch_link_contract::enrollment::Trust;
use orch_link_contract::policy::{ALL_KEYS, PolicyKey};
use orch_types::{Id, Json, Time};

use crate::arguments::{Env, Policy, ToolAccessMode};

/// Opens a data directory that holds an identity, or says what to do. A directory that does not is
/// left as it was found: a command that only looks makes nothing.
fn enrolled(dir: &Path) -> anyhow::Result<DataDir> {
    anyhow::ensure!(
        DataDir::enrolled_at(dir),
        "{} holds no identity: enroll first, with `orch-connector enroll --url <address> --token <token>`",
        dir.display()
    );
    DataDir::open(dir).with_context(|| format!("opening {}", dir.display()))
}

/// The moment two thirds of a certificate's life have passed, which is when it is renewed.
#[must_use]
pub fn renewal_from(not_before: Time, not_after: Time) -> Time {
    const PARTS_PASSED: i64 = 2;
    const PARTS_IN_ALL: i64 = 3;
    let whole = not_after.unix_millis() - not_before.unix_millis();
    Time::new(
        not_before.get() + chrono::Duration::milliseconds(whole / PARTS_IN_ALL * PARTS_PASSED),
    )
}

/// What the owner of the machine sees of it, as lines.
pub fn status(dir: &Path, adapters: &[&str]) -> anyhow::Result<String> {
    let data = enrolled(dir)?;
    let record = data
        .record()
        .context("reading the record of the enrollment")?;
    let identity = data.identity().context("reading the identity")?;
    let config = data
        .config(|name| std::env::var(name).ok())
        .context("reading config.toml")?;
    let mut lines = vec![
        format!("Machine      {} ({})", record.name, record.machine_id),
        format!(
            "System       {} ({}), enrolled {}{}",
            record.system.name,
            record.system.public_url,
            record.enrolled_at,
            if record.managed {
                ", made by the system"
            } else {
                ""
            }
        ),
        format!("Data         {}", dir.display()),
        format!(
            "Certificate  valid until {}, renewed from {}",
            identity.certificate.not_after(),
            renewal_from(
                identity.certificate.not_before(),
                identity.certificate.not_after()
            )
        ),
    ];
    let endpoints = data.endpoints(&config)?;
    lines.push(format!(
        "Primary gateway choice   {}",
        orch_connector_core::gateway_selector::choice_name(
            &config.connector.gateway,
            &record.gateways
        )
    ));
    lines.push(format!(
        "Entrances    {}",
        if endpoints.is_empty() {
            "(none)".to_owned()
        } else {
            endpoints
                .iter()
                .map(|e| format!("{} ({})", e.url, trust_name(e.trust)))
                .collect::<Vec<_>>()
                .join(", ")
        }
    ));
    lines.push(format!(
        "Roles        {}",
        roles_of(&config)
            .iter()
            .map(orch_connector_core::enrollment::role_name)
            .collect::<Vec<_>>()
            .join(", ")
    ));
    lines.push(format!("Adapters     {}", adapters.join(", ")));
    lines.push(format!(
        "Harnesses    {}",
        if config.agent.harnesses.is_empty() {
            "none named; `policy set agent.harnesses '[{\"kind\":\"…\",\"path\":\"…\"}]'` names them".to_owned()
        } else {
            config
                .agent
                .harnesses
                .iter()
                .map(|h| format!("{} at {}", h.kind, h.path))
                .collect::<Vec<_>>()
                .join(", ")
        }
    ));
    lines.push("Session      open the console to view the running connection".to_owned());
    lines.push(String::new());
    lines.push(policy_lines(&PolicyStore::connected(config, None)?).join("\n"));
    Ok(lines.join("\n"))
}

/// How an endpoint is trusted, as the configuration writes it.
const fn trust_name(trust: Trust) -> &'static str {
    match trust {
        Trust::Pinned => "pinned",
        Trust::Public => "public",
    }
}

/// Every key of the policy with its value, and a mark on those handed to the system.
fn policy_lines(store: &PolicyStore) -> Vec<String> {
    store.describe()
}

/// What a person typed for a value, as the policy reads it: JSON where it is JSON; for a key that holds
/// a list, a plain word or words separated by commas; otherwise the text itself.
#[must_use]
pub fn value_of(text: &str, current: &Json) -> Json {
    orch_connector_core::policy::value_from_text(text, current)
}

/// A locally kept machine fact, deliberately outside the delegable policy catalogue.
pub fn dedicated(dir: &Path, value: bool) -> anyhow::Result<String> {
    let data = enrolled(dir)?;
    data.update_config(|config| config.connector.dedicated = value)?;
    Ok(if value {
        "Isolated: this machine is dedicated to Orch"
    } else {
        "This machine is not dedicated to Orch; its directories use the harness sandbox"
    }
    .into())
}

/// The local operator may set roles independently of handover; the next session reports them.
pub fn roles(dir: &Path, command: &crate::arguments::Roles) -> anyhow::Result<String> {
    let data = enrolled(dir)?;
    match command {
        crate::arguments::Roles::Show => Ok(data.config(|_| None)?.connector.roles.join(",")),
        crate::arguments::Roles::Set { roles } => {
            let selected = crate::enrollment_options::connector_roles(&roles.join(","))?;
            let names = selected
                .iter()
                .map(orch_connector_core::enrollment::role_name)
                .collect::<Vec<_>>();
            data.update_config(|config| config.connector.roles = names.clone())?;
            Ok(format!(
                "Roles saved: {}. Restart the connector to activate them; stop and start its per-user service, or restart the hand-started program.",
                names.join(",")
            ))
        }
    }
}

/// `policy`: shows or changes the limits in the file.
pub fn policy(dir: &Path, command: &Policy) -> anyhow::Result<String> {
    let data = enrolled(dir)?;
    // The file's own contents: what the environment overrides is not to be written into it.
    let config = data.config(|_| None).context("reading config.toml")?;
    let store = PolicyStore::connected(config, Some(data.config_path()))?;
    if store.is_managed() {
        anyhow::bail!("this machine has no limits of its own");
    }
    match command {
        Policy::Show => {}
        Policy::Set { key, value } => {
            let key: PolicyKey = key.parse().map_err(|error| anyhow::anyhow!("{error}"))?;
            let current = store.policy().map_or(Json::Null, |policy| policy.get(key));
            store.set_here(key, &value_of(value, &current))?;
        }
        Policy::Delegate { key } => store.delegate(&[keys_of(key)])?,
        Policy::Undelegate { key } => store.undelegate(&[keys_of(key)])?,
    }
    Ok(policy_lines(&store).join("\n"))
}

/// `env add-root`, `remove-root` and `list-roots`: the directories environments may be made in, which is the
/// key `environment.roots` of the owner's limits. A directory is added as its absolute path, and only where it
/// is one; one that is gone can still be removed as it was written. The answer is the list as it stands.
pub fn env_roots(dir: &Path, command: &Env) -> anyhow::Result<String> {
    let data = enrolled(dir)?;
    // The file's own contents: what the environment overrides is not to be written into it.
    let config = data.config(|_| None).context("reading config.toml")?;
    let store = PolicyStore::connected(config, Some(data.config_path()))?;
    let Some(policy) = store.policy() else {
        anyhow::bail!("this machine has no limits of its own");
    };
    let mut roots = policy.environment_roots;
    match command {
        Env::ListRoots => {}
        Env::AddRoot { dir: root } => {
            let absolute = std::fs::canonicalize(root)
                .with_context(|| format!("{} is no directory here", root.display()))?;
            anyhow::ensure!(absolute.is_dir(), "{} is no directory", absolute.display());
            let text = absolute.to_string_lossy().into_owned();
            if !roots.contains(&text) {
                roots.push(text);
                store.set_here(PolicyKey::EnvironmentRoots, &Json::from(roots.clone()))?;
            }
        }
        Env::RemoveRoot { dir: root } => {
            let written = root.to_string_lossy().into_owned();
            let absolute = std::fs::canonicalize(root)
                .ok()
                .map(|path| path.to_string_lossy().into_owned());
            let before = roots.len();
            roots.retain(|each| *each != written && Some(each) != absolute.as_ref());
            anyhow::ensure!(
                roots.len() < before,
                "{} is not one of the directories environments may be made in",
                root.display()
            );
            store.set_here(PolicyKey::EnvironmentRoots, &Json::from(roots.clone()))?;
        }
    }
    Ok(if roots.is_empty() {
        "No directory: no environment can be made on this machine until one is added \
         (`orch-connector env add-root <dir>`)."
            .to_owned()
    } else {
        roots.join("\n")
    })
}

/// `programs` and `programs use-found`: the agent programs `found` on this computer next to the ones the machine's
/// limits list (`agent.harnesses`). With `use_found` every kind that is found and not yet listed is listed at the
/// first path found for it; a kind that is listed is left as it is, with whatever the machine's manager decided for
/// it. A program is named by `title` and its version, one line each; nothing found is said as such. Finding a program
/// is no failure, and the answer is the lines as they stand.
pub fn programs(
    dir: &Path,
    use_found: bool,
    found: &[LocalProgram],
    title: impl Fn(&str) -> String,
) -> anyhow::Result<String> {
    let data = enrolled(dir)?;
    // The file's own contents: what the environment overrides is not to be written into it.
    let config = data.config(|_| None).context("reading config.toml")?;
    let store = PolicyStore::connected(config, Some(data.config_path()))?;
    let Some(policy) = store.policy() else {
        anyhow::bail!("this machine has no limits of its own");
    };
    let mut listed = policy.agent_harnesses;
    let mut lines = Vec::new();
    let mut changed = false;
    let mut seen: Vec<&str> = Vec::new();
    for program in found {
        // The first path found for a kind is the one that is offered.
        if seen.contains(&program.kind.as_str()) {
            continue;
        }
        seen.push(&program.kind);
        let name = if program.version == "unknown" {
            title(&program.kind)
        } else {
            format!("{} {}", title(&program.kind), program.version)
        };
        let state = match listed.iter().find(|entry| entry.kind == program.kind) {
            Some(entry) if entry.path == program.path => "listed".to_owned(),
            Some(entry) => format!("not listed ({} is listed at {})", program.kind, entry.path),
            None if use_found => {
                listed.push(orch_link_contract::policy::PolicyHarness {
                    kind: program.kind.clone(),
                    path: program.path.clone(),
                    confirmation: None,
                });
                changed = true;
                "listed".to_owned()
            }
            None => "found, not listed".to_owned(),
        };
        lines.push(format!("{name} at {}: {state}", program.path));
    }
    if changed {
        let value = serde_json::to_value(&listed).context("writing the list of programs")?;
        store.set_here(PolicyKey::AgentHarnesses, &value)?;
    }
    if lines.is_empty() {
        lines.push("none found".to_owned());
    }
    for entry in &listed {
        if !seen.contains(&entry.kind.as_str()) {
            lines.push(format!(
                "{} at {}: listed, not found by the search",
                title(&entry.kind),
                entry.path
            ));
        }
    }
    Ok(lines.join("\n"))
}

/// The listed programs whose own sandbox cannot confine the agent's tools to its workspace on this computer, each with
/// its name and the reason its adapter gives, by the adapter's own check (the one that decides what Claude Code
/// declares). Codex confines its tools itself and needs nothing more of the computer.
pub async fn programs_that_cannot_keep_workspace(
    dir: &Path,
) -> anyhow::Result<Vec<(String, String)>> {
    let data = enrolled(dir)?;
    let config = data.config(|_| None).context("reading config.toml")?;
    let store = PolicyStore::connected(config, Some(data.config_path()))?;
    let listed = store
        .policy()
        .map(|policy| policy.agent_harnesses)
        .unwrap_or_default();
    let mut cannot = Vec::new();
    if listed.iter().any(|entry| entry.kind == "claude-code") {
        let environment: std::collections::BTreeMap<String, String> = ["PATH", "HOME"]
            .iter()
            .filter_map(|name| {
                std::env::var(name)
                    .ok()
                    .map(|value| ((*name).to_owned(), value))
            })
            .collect();
        let support = orch_adapter_claude_code::sandbox::probe(
            &orch_adapter_claude_code::process::DirectLauncher,
            &environment,
        )
        .await;
        if !support.workspace {
            cannot.push((
                "Claude Code".to_owned(),
                support
                    .reason
                    .unwrap_or_else(|| "its sandbox cannot start here".to_owned()),
            ));
        }
    }
    Ok(cannot)
}

/// `tool-access`: shows or sets `agent.max_sandbox`, the widest tool access this machine's own limits allow an agent.
/// `keep` sets Workspace where every listed program can enforce it on this computer, and Full access where one cannot,
/// and says which and why: `cannot_keep` holds each such program's name with the reason its adapter gives. The machine's
/// other limits and what is handed to Orch stay as they are.
pub fn tool_access(
    dir: &Path,
    mode: Option<ToolAccessMode>,
    cannot_keep: &[(String, String)],
) -> anyhow::Result<String> {
    let data = enrolled(dir)?;
    let config = data.config(|_| None).context("reading config.toml")?;
    let store = PolicyStore::connected(config, Some(data.config_path()))?;
    let Some(policy) = store.policy() else {
        anyhow::bail!("this machine has no limits of its own");
    };
    fn say(word: &str) -> &str {
        match word {
            "workspace" => "Workspace",
            "open" => "Full access",
            other => other,
        }
    }
    let Some(mode) = mode else {
        return Ok(format!(
            "Tool access on this computer: {}",
            say(policy.agent_max_sandbox.as_str())
        ));
    };
    let (value, why) = match mode {
        ToolAccessMode::Workspace => ("workspace", String::new()),
        ToolAccessMode::Full => ("open", String::new()),
        ToolAccessMode::Keep => match cannot_keep.first() {
            None => (
                "workspace",
                " (every listed program can keep it here)".to_owned(),
            ),
            Some((name, reason)) => (
                "open",
                format!(
                    " ({name} cannot keep Workspace here: {})",
                    reason.trim_end_matches('.')
                ),
            ),
        },
    };
    store.set_here(PolicyKey::AgentMaxSandbox, &Json::from(value))?;
    Ok(format!("Tool access on this computer: {}{why}", say(value)))
}

/// The most a key may have of bytes: what the system itself takes of a secret, so that a key kept here
/// is one the system could have been given.
const KEY_MAX_BYTES: usize = 65_536;

/// `provider set-key`: keeps the key read from `input` for the provider `provider`, sealed to this machine
/// under the name the provider role looks for, in the sealed store of the data directory. Nothing is sent
/// anywhere, and the key is not shown: a provider started here without a key (the key is kept on this
/// machine) finds it there when a request needs it. A key kept before is replaced.
pub fn set_key(
    dir: &Path,
    provider: &str,
    mut input: impl std::io::Read,
) -> anyhow::Result<String> {
    use orch_connector_core::credentials::{SecretStore, local_key_name};
    use orch_connector_core::roles::Keys;
    use std::io::Read;
    use std::sync::Arc;

    let provider: Id = provider.trim().parse().map_err(|_| {
        anyhow::anyhow!("{provider:?} is not a provider's identifier; the system shows it on the provider's page")
    })?;
    let data = enrolled(dir)?;
    let mut text = String::new();
    input
        .by_ref()
        .take(u64::try_from(KEY_MAX_BYTES).unwrap_or(u64::MAX) + 1)
        .read_to_string(&mut text)
        .context("reading the key from standard input")?;
    // A newline that a pipe or a shell adds after the key is no part of it.
    let key = text.trim_end_matches(['\r', '\n']);
    anyhow::ensure!(
        !key.is_empty(),
        "no key was given: pipe it in, such as `printf '%s' \"$KEY\" | orch-connector provider set-key --provider {provider}`"
    );
    anyhow::ensure!(
        key.len() <= KEY_MAX_BYTES,
        "a key has at most {KEY_MAX_BYTES} bytes"
    );
    let identity = data.identity().context("reading the identity")?;
    let store = SecretStore::open(dir, Arc::new(Keys::new(identity.key)))
        .context("opening the store of keys")?;
    store
        .put(&local_key_name(provider), key)
        .context("keeping the key")?;
    Ok(format!(
        "The key of the provider {provider} is kept on this machine, sealed to it. It is not sent to the system."
    ))
}

/// The entry of `policy.delegated` a word stands for: `all` is every key.
fn keys_of(word: &str) -> String {
    if word == "all" {
        ALL_KEYS.to_owned()
    } else {
        word.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_value_is_json_where_it_is_json_a_list_of_words_for_a_list_and_a_text_otherwise() {
        let list = json!([]);
        let flag = json!(true);
        let text = json!("workspace");
        assert_eq!(value_of("true", &flag), json!(true));
        assert_eq!(value_of("[\"/a\",\"/b\"]", &list), json!(["/a", "/b"]));
        assert_eq!(value_of("/a, /b,", &list), json!(["/a", "/b"]));
        assert_eq!(value_of("\"/a\"", &list), json!(["/a"]));
        assert_eq!(value_of("open", &text), json!("open"));
        assert_eq!(value_of("\"open\"", &text), json!("open"));
    }

    #[test]
    fn the_renewal_begins_two_thirds_into_the_life() {
        let from = renewal_from(
            "2026-01-01T00:00:00.000Z".parse().unwrap(),
            "2026-01-31T00:00:00.000Z".parse().unwrap(),
        );
        assert_eq!(from.to_string(), "2026-01-21T00:00:00.000Z");
    }

    #[test]
    fn local_roles_change_the_saved_configuration_but_cannot_turn_this_program_into_a_node() {
        let directory = tempfile::tempdir().unwrap();
        let identity = directory.path().join("identity");
        std::fs::create_dir_all(&identity).unwrap();
        std::fs::write(identity.join(orch_pki::enrollment::KEY_FILE), b"").unwrap();
        std::fs::write(
            identity.join(orch_connector_core::enrollment::RECORD_FILE),
            b"",
        )
        .unwrap();
        let said = roles(
            directory.path(),
            &crate::arguments::Roles::Set {
                roles: vec!["environment".into(), "provider".into()],
            },
        )
        .unwrap();
        assert!(said.contains("Restart the connector"));
        let data = DataDir::open(directory.path()).unwrap();
        assert_eq!(
            data.config(|_| None).unwrap().connector.roles,
            ["environment", "provider"]
        );
        let before = std::fs::read(data.config_path()).unwrap();
        assert_eq!(
            roles(
                directory.path(),
                &crate::arguments::Roles::Set {
                    roles: vec!["node".into()]
                }
            )
            .unwrap_err()
            .to_string(),
            orch_link_contract::enrollment_choices::CONNECTOR_NODE_REFUSAL
        );
        assert_eq!(
            std::fs::read(data.config_path()).unwrap(),
            before,
            "the refused role leaves consent unchanged"
        );
    }

    #[test]
    fn a_directory_without_an_identity_says_what_to_do_and_is_left_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let error = status(dir.path(), &[]).unwrap_err().to_string();
        assert!(error.contains("orch-connector enroll"), "{error}");
        let error = policy(dir.path(), &Policy::Show).unwrap_err().to_string();
        assert!(error.contains("holds no identity"), "{error}");
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            0,
            "nothing was made in it"
        );
    }

    #[test]
    fn a_root_is_added_as_its_absolute_path_once_and_removed_as_written() {
        let data = tempfile::tempdir().unwrap();
        // What `enrolled` looks for; the commands below read and write the configuration file alone.
        let identity = data.path().join("identity");
        std::fs::create_dir_all(&identity).unwrap();
        std::fs::write(identity.join(orch_pki::enrollment::KEY_FILE), b"").unwrap();
        std::fs::write(
            identity.join(orch_connector_core::enrollment::RECORD_FILE),
            b"",
        )
        .unwrap();
        let work = tempfile::tempdir().unwrap();
        let absolute = std::fs::canonicalize(work.path()).unwrap();
        let written = absolute.to_string_lossy().into_owned();
        let roots = |command: &Env| env_roots(data.path(), command).unwrap();

        let listed = roots(&Env::AddRoot {
            dir: work.path().join("."),
        });
        assert!(listed.lines().any(|line| line == written), "{listed}");
        let again = roots(&Env::AddRoot {
            dir: work.path().to_owned(),
        });
        assert_eq!(
            again.lines().filter(|line| *line == written).count(),
            1,
            "added once: {again}"
        );
        assert!(
            env_roots(
                data.path(),
                &Env::AddRoot {
                    dir: work.path().join("absent")
                }
            )
            .is_err(),
            "a directory that is not there is not added"
        );
        assert_eq!(roots(&Env::ListRoots), again);
        let left = roots(&Env::RemoveRoot {
            dir: absolute.clone(),
        });
        assert!(!left.lines().any(|line| line == written), "{left}");
        assert!(
            env_roots(data.path(), &Env::RemoveRoot { dir: absolute }).is_err(),
            "what is not listed cannot be removed"
        );
    }

    #[test]
    fn found_programs_are_listed_once_and_what_is_listed_is_kept_as_it_is() {
        let data = tempfile::tempdir().unwrap();
        let identity = data.path().join("identity");
        std::fs::create_dir_all(&identity).unwrap();
        std::fs::write(identity.join(orch_pki::enrollment::KEY_FILE), b"").unwrap();
        std::fs::write(
            identity.join(orch_connector_core::enrollment::RECORD_FILE),
            b"",
        )
        .unwrap();
        let program = |kind: &str, path: &str, version: &str| LocalProgram {
            kind: kind.into(),
            path: path.into(),
            version: version.into(),
        };
        let title = |kind: &str| match kind {
            "claude_code" => "Claude Code".to_owned(),
            other => other.to_owned(),
        };
        let found = [
            program("claude_code", "/home/a/.local/bin/claude", "2.1.9"),
            program("claude_code", "/usr/local/bin/claude", "2.0.0"),
            program("codex", "/usr/bin/codex", "unknown"),
        ];
        let none = programs(data.path(), false, &[], title).unwrap();
        assert_eq!(none, "none found");
        let shown = programs(data.path(), false, &found, title).unwrap();
        assert_eq!(
            shown,
            "Claude Code 2.1.9 at /home/a/.local/bin/claude: found, not listed\n\
             codex at /usr/bin/codex: found, not listed"
        );
        let listed = programs(data.path(), true, &found, title).unwrap();
        assert_eq!(
            listed,
            "Claude Code 2.1.9 at /home/a/.local/bin/claude: listed\n\
             codex at /usr/bin/codex: listed"
        );
        // Run again: the same answer, and nothing is listed twice.
        assert_eq!(programs(data.path(), true, &found, title).unwrap(), listed);
        assert_eq!(programs(data.path(), false, &found, title).unwrap(), listed);
        // A kind that is listed elsewhere is not replaced.
        let moved = [program("codex", "/opt/codex", "1.0.0")];
        let said = programs(data.path(), true, &moved, title).unwrap();
        assert!(
            said.contains(
                "codex 1.0.0 at /opt/codex: not listed (codex is listed at /usr/bin/codex)"
            ),
            "{said}"
        );
        assert!(
            said.contains(
                "Claude Code at /home/a/.local/bin/claude: listed, not found by the search"
            ),
            "{said}"
        );
    }

    #[test]
    fn tool_access_is_set_as_asked_or_as_strict_as_the_listed_programs_can_keep_and_says_why() {
        let data = tempfile::tempdir().unwrap();
        let identity = data.path().join("identity");
        std::fs::create_dir_all(&identity).unwrap();
        std::fs::write(identity.join(orch_pki::enrollment::KEY_FILE), b"").unwrap();
        std::fs::write(
            identity.join(orch_connector_core::enrollment::RECORD_FILE),
            b"",
        )
        .unwrap();
        let cannot = [(
            "Claude Code".to_owned(),
            "Claude Code's sandbox needs bubblewrap (bwrap) and socat, which are not installed on this machine."
                .to_owned(),
        )];
        let run =
            |mode, cannot: &[(String, String)]| tool_access(data.path(), mode, cannot).unwrap();
        assert_eq!(
            run(None, &[]),
            "Tool access on this computer: Workspace",
            "the cautious start"
        );
        assert_eq!(
            run(Some(ToolAccessMode::Keep), &cannot),
            "Tool access on this computer: Full access (Claude Code cannot keep Workspace here: Claude Code's sandbox needs bubblewrap (bwrap) and socat, which are not installed on this machine)"
        );
        assert_eq!(run(None, &[]), "Tool access on this computer: Full access");
        assert_eq!(
            run(Some(ToolAccessMode::Keep), &[]),
            "Tool access on this computer: Workspace (every listed program can keep it here)"
        );
        assert_eq!(
            run(Some(ToolAccessMode::Full), &[]),
            "Tool access on this computer: Full access"
        );
        assert_eq!(
            run(Some(ToolAccessMode::Workspace), &cannot),
            "Tool access on this computer: Workspace"
        );
        assert_eq!(run(None, &[]), "Tool access on this computer: Workspace");
    }
}
