//! Map harness approval and user-input requests.
//!
//! The harness asks, as a request of its own that waits for an answer: to run a command, to change files, to
//! be given more permissions, to put questions to the person, and, for an MCP server, to ask for input. Each
//! is reported as an approval with the options a person may choose among ([`translate`]); the id of an option
//! is the adapter's, and the answer that comes back names one of them ([`answer`]).
//!
//! * A command offers what the harness lists as its decisions (allow once; allow for the session; allow
//!   commands like this one from now on; allow or block a host), and always a plain **Deny**, which is
//!   `decline`: the harness takes it though it does not list it, the command is not run, and the turn goes
//!   on with the refusal told to the model. A second refusal, **Deny and stop the turn**, is `cancel`.
//! * A change of files offers the same four. The request itself names no file; the changes are those of the
//!   item it is about, which the mapper holds.
//! * A request for more permissions can be granted for this turn or for the session, or refused.
//! * Questions are answered by choosing among their options (or writing an answer of one's own where the
//!   question allows it), and an MCP server's request for input is accepted with what was asked for,
//!   declined or cancelled.
//!
//! Unknown approval kinds use the generic card with cancellation only. Other unknown requests are rejected.

use std::collections::BTreeMap;

use orch_agent_contract::adapter::AdapterError;
use orch_agent_contract::events::ApprovalMatcher;
use orch_agent_contract::events::{
    ApprovalOption, FileChange, HarnessRequest, HarnessRequestDetail, HarnessRequestKind,
    OptionScope, OptionStyle, Question, QuestionOption,
};
use orch_agent_contract::rules::{command_matcher, file_changes_matcher};
use orch_agent_contract::session::{ApprovalDecision, ElicitationAction};
use orch_types::Json;
use serde_json::json;

use crate::events::{display_command, first_line};

/// The id of the option that allows once.
pub const ONCE: &str = "once";
/// The id of the option that allows for the rest of the session.
pub const SESSION: &str = "session";
/// The id of the option that allows for this thread: Orch keeps the rule, the harness is told a plain accept.
pub const THREAD: &str = "thread";
/// The id of the option that allows commands like this one from now on.
pub const ALWAYS: &str = "always";
/// The id of the option that allows a host from now on.
pub const HOST_ALLOW: &str = "host_allow";
/// The id of the option that blocks a host from now on.
pub const HOST_DENY: &str = "host_deny";
/// The id of the option that refuses and lets the turn go on.
pub const DENY: &str = "deny";
/// The id of the option that refuses and stops the turn.
pub const ABORT: &str = "abort";

/// What the adapter keeps of a request until it is answered.
#[derive(Debug, Clone, PartialEq)]
pub struct Pending {
    /// The kind of request, which decides the shape of the answer.
    pub kind: PendingKind,
    /// The harness's thread the request is about.
    pub native_thread: String,
    /// The item the request is about, where it names one.
    pub item: Option<String>,
    /// For the options of a command or a change: the decision each option stands for.
    pub decisions: BTreeMap<String, Json>,
    /// Whether it has been answered, so that the harness's note that it is settled is not a withdrawal.
    pub answered: bool,
    /// Whether it was reported as withdrawn, so that the note that follows is not reported again and an
    /// answer that comes too late is refused.
    pub closed: bool,
}

/// The kinds of request the adapter answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingKind {
    /// To run a command.
    Command,
    /// A managed checkpoint requires one fresh person decision, even in Auto or Bypass.
    HumanCommand,
    /// A native managed-network prompt is answered by a person through its own decision callback.
    Network,
    /// To change files.
    FileChange,
    /// To be given more permissions; holds what was asked for.
    Permissions(Json),
    /// Questions for the person; holds their ids.
    UserInput(Vec<String>),
    /// An MCP server's request for input.
    Elicitation,
    /// A future command-approval kind with the known command cancellation response.
    UnrecognizedCommand,
    /// A future approval method; cancellation is a JSON-RPC method-not-found response.
    UnrecognizedRequest,
}

/// A request of the harness, as the neutral model has it.
#[derive(Debug, Clone, PartialEq)]
pub struct Translated {
    /// The line shown for it.
    pub title: String,
    /// What is asked.
    pub request: HarnessRequest,
    /// What the adapter keeps.
    pub pending: Pending,
}

fn option(id: &str, label: &str, style: OptionStyle, scope: Option<OptionScope>) -> ApprovalOption {
    ApprovalOption {
        id: id.to_owned(),
        label: label.to_owned(),
        style,
        scope,
        // A rule for the thread is offered beside "Allow once" where a request has one (`offer_thread_rule`).
        rule: None,
        note: false,
    }
}

/// Offers "Allow for this thread" right after "Allow once": Orch keeps the rule, and when it answers a later request
/// the harness gets its own plain accept. Nothing is offered where the request has no plain accept.
fn offer_thread_rule(
    options: &mut Vec<ApprovalOption>,
    decisions: &mut BTreeMap<String, Json>,
    rule: Option<ApprovalMatcher>,
) {
    let (Some(rule), Some(accept)) = (rule, decisions.get(ONCE).cloned()) else {
        return;
    };
    let Some(at) = options.iter().position(|option| option.id == ONCE) else {
        return;
    };
    let mut offered = option(
        THREAD,
        "Allow for this thread",
        OptionStyle::Allow,
        Some(OptionScope::Thread),
    );
    offered.rule = Some(rule);
    options.insert(at + 1, offered);
    decisions.insert(THREAD.to_owned(), accept);
}

/// The prefixes the harness proposes for its own rules: the amendment it proposes and those its decisions carry.
fn proposed_prefixes(params: &Json) -> Vec<Vec<String>> {
    let words = |value: &Json| -> Option<Vec<String>> {
        value
            .as_array()?
            .iter()
            .map(|word| word.as_str().map(str::to_owned))
            .collect()
    };
    let mut found: Vec<Vec<String>> = Vec::new();
    if let Some(amendment) = params.get("proposedExecpolicyAmendment") {
        found.extend(words(amendment));
    }
    for decision in params
        .get("availableDecisions")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(amendment) = decision
            .get("acceptWithExecpolicyAmendment")
            .and_then(|members| members.get("execpolicy_amendment"))
        {
            found.extend(words(amendment));
        }
    }
    found.retain(|prefix| !prefix.is_empty());
    found
}

fn text<'a>(value: &'a Json, key: &str) -> &'a str {
    value.get(key).and_then(Json::as_str).unwrap_or_default()
}

fn opt_text(value: &Json, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Json::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// The decisions a command or a change offers, in the order they are shown: what allows first, then what
/// refuses.
fn decision_options(
    listed: Option<&Vec<Json>>,
    with_amendments: bool,
) -> (Vec<ApprovalOption>, BTreeMap<String, Json>) {
    let default = [
        json!("accept"),
        json!("acceptForSession"),
        json!("decline"),
        json!("cancel"),
    ];
    let listed: Vec<&Json> = match listed {
        Some(listed) => listed.iter().collect(),
        None => default.iter().collect(),
    };
    let mut options = Vec::new();
    let mut decisions = BTreeMap::new();
    let mut add = |id: &str, label: &str, style, scope, decision: Json| {
        if decisions.values().any(|old| old == &decision) {
            return;
        }
        let id = if decisions.contains_key(id) {
            format!(
                "{id}:{}",
                orch_types::Hash::of(decision.to_string().as_bytes())
            )
        } else {
            id.to_owned()
        };
        options.push(option(&id, label, style, scope));
        decisions.insert(id, decision);
    };
    for decision in listed {
        match decision {
            Json::String(word) if word == "accept" => {
                add(
                    ONCE,
                    "Allow once",
                    OptionStyle::Allow,
                    Some(OptionScope::Once),
                    decision.clone(),
                );
            }
            Json::String(word) if word == "acceptForSession" => add(
                SESSION,
                "Allow for this session",
                OptionStyle::Allow,
                Some(OptionScope::Session),
                decision.clone(),
            ),
            Json::Object(members)
                if with_amendments && members.contains_key("acceptWithExecpolicyAmendment") =>
            {
                add(
                    ALWAYS,
                    "Always allow commands like this",
                    OptionStyle::Allow,
                    Some(OptionScope::Always),
                    decision.clone(),
                )
            }
            Json::Object(members) if with_amendments => {
                if let Some(amendment) = members.get("applyNetworkPolicyAmendment") {
                    let allow = amendment
                        .get("network_policy_amendment")
                        .and_then(|amendment| amendment.get("action"))
                        .and_then(Json::as_str)
                        != Some("deny");
                    let host = amendment
                        .get("network_policy_amendment")
                        .map(|amendment| text(amendment, "host"))
                        .unwrap_or_default();
                    if allow {
                        add(
                            HOST_ALLOW,
                            &format!("Allow {host} from now on"),
                            OptionStyle::Allow,
                            Some(OptionScope::Always),
                            decision.clone(),
                        );
                    } else {
                        add(
                            HOST_DENY,
                            &format!("Block {host} from now on"),
                            OptionStyle::Deny,
                            Some(OptionScope::Always),
                            decision.clone(),
                        );
                    }
                }
            }
            _ => {}
        }
    }
    add(DENY, "Deny", OptionStyle::Deny, None, json!("decline"));
    add(
        ABORT,
        "Deny and stop the turn",
        OptionStyle::Deny,
        None,
        json!("cancel"),
    );
    (options, decisions)
}

/// Older builds supplied the complete list; newer builds supply optional proposed amendments.
fn command_decisions(params: &Json, human: bool) -> Vec<Json> {
    if human {
        return vec![json!("accept")];
    }
    if let Some(listed) = params.get("availableDecisions").and_then(Json::as_array) {
        return listed.clone();
    }
    let mut listed = vec![json!("accept"), json!("acceptForSession")];
    if let Some(amendment) = params
        .get("proposedExecpolicyAmendment")
        .filter(|value| !value.is_null())
    {
        listed.push(json!({"acceptWithExecpolicyAmendment":{"execpolicy_amendment":amendment}}));
    }
    for amendment in params
        .get("proposedNetworkPolicyAmendments")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
    {
        listed.push(json!({"applyNetworkPolicyAmendment":{"network_policy_amendment":amendment}}));
    }
    listed
}

fn mcp_schema(params: &Json) -> (String, Json) {
    let message = match text(params, "mode") {
        "openai/userVerification" => {
            format!("{}\n{}", text(params, "title"), text(params, "description"))
        }
        _ => text(params, "message").to_owned(),
    };
    let mut schema = json!({ "mode": text(params, "mode") });
    for key in ["requestedSchema", "url", "elicitationId", "challenge"] {
        if let Some(value) = params.get(key) {
            schema[key] = value.clone();
        }
    }
    (message, schema)
}

/// The approval a request of the harness is, or `None` for a request that is not one of those the adapter
/// answers. `changes` are the changes of the item the request is about, where it is a change of files; `directory` is
/// the thread's folder, which a rule for changes of files is held to.
#[must_use]
pub fn translate(
    method: &str,
    params: &Json,
    changes: Vec<FileChange>,
    directory: &str,
) -> Option<Translated> {
    let native_thread = text(params, "threadId").to_owned();
    let item = opt_text(params, "itemId");
    match method {
        "item/commandExecution/requestApproval" => {
            let command = text(params, "command");
            let shown = display_command(command);
            let kind = params.get("kind");
            if kind.is_some_and(|kind| {
                !matches!(
                    kind.as_str(),
                    Some("command" | "writeStdin" | "humanCommand")
                )
            }) {
                return Some(unrecognized(
                    method,
                    params,
                    PendingKind::UnrecognizedCommand,
                ));
            }
            let human = kind.and_then(Json::as_str) == Some("humanCommand");
            let network = params
                .get("networkApprovalContext")
                .filter(|value| !value.is_null());
            let listed = command_decisions(params, human);
            let (mut options, mut decisions) = decision_options(Some(&listed), !human);
            if !human && network.is_none() && kind.and_then(Json::as_str) != Some("writeStdin") {
                offer_thread_rule(
                    &mut options,
                    &mut decisions,
                    command_matcher(&shown, text(params, "cwd"), &proposed_prefixes(params)),
                );
            }
            let (title, request_kind, detail) = if let Some(network) = network {
                let host = text(network, "host");
                let protocol = text(network, "protocol");
                (
                    if host.is_empty() {
                        "Connect to the network".to_owned()
                    } else {
                        format!("Connect to {host} ({protocol})")
                    },
                    HarnessRequestKind::Permissions,
                    HarnessRequestDetail::Permissions {
                        permissions: json!({"network":{"enabled":true,"host":host,"protocol":protocol}}),
                        reason: opt_text(params, "reason"),
                    },
                )
            } else {
                let title = if kind.and_then(Json::as_str) == Some("writeStdin") {
                    "Send input to a running command".to_owned()
                } else {
                    format!("Run {}", first_line(&shown))
                };
                (
                    title,
                    HarnessRequestKind::Command,
                    HarnessRequestDetail::Command {
                        command: shown,
                        cwd: text(params, "cwd").to_owned(),
                        reason: opt_text(params, "reason"),
                    },
                )
            };
            Some(Translated {
                title,
                request: HarnessRequest {
                    request_kind,
                    options,
                    detail,
                },
                pending: Pending {
                    kind: if human {
                        PendingKind::HumanCommand
                    } else if network.is_some() {
                        PendingKind::Network
                    } else {
                        PendingKind::Command
                    },
                    native_thread,
                    item,
                    decisions,
                    answered: false,
                    closed: false,
                },
            })
        }
        "item/fileChange/requestApproval" => {
            let (mut options, mut decisions) = decision_options(None, false);
            // Changes inside the thread's folder; a request for more than that (`grantRoot`) is allowed once only.
            if params.get("grantRoot").is_none_or(Json::is_null) {
                offer_thread_rule(
                    &mut options,
                    &mut decisions,
                    file_changes_matcher(
                        directory,
                        changes.iter().flat_map(|change| {
                            std::iter::once(change.path.as_str()).chain(change.old_path.as_deref())
                        }),
                    ),
                );
            }
            let title = match changes.as_slice() {
                [] => "Change files".to_owned(),
                [one] => format!("Change {}", one.path),
                many => format!("Change {} files", many.len()),
            };
            Some(Translated {
                title,
                request: HarnessRequest {
                    request_kind: HarnessRequestKind::FileChange,
                    options,
                    detail: HarnessRequestDetail::FileChange {
                        changes,
                        reason: opt_text(params, "reason"),
                    },
                },
                pending: Pending {
                    kind: PendingKind::FileChange,
                    native_thread,
                    item,
                    decisions,
                    answered: false,
                    closed: false,
                },
            })
        }
        "item/permissions/requestApproval" => {
            let requested = params.get("permissions").cloned().unwrap_or(Json::Null);
            let options = vec![
                option(
                    ONCE,
                    "Allow for this turn",
                    OptionStyle::Allow,
                    Some(OptionScope::Once),
                ),
                option(
                    SESSION,
                    "Allow for this session",
                    OptionStyle::Allow,
                    Some(OptionScope::Session),
                ),
                option(DENY, "Deny", OptionStyle::Deny, None),
            ];
            Some(Translated {
                title: "Be given more permissions".to_owned(),
                request: HarnessRequest {
                    request_kind: HarnessRequestKind::Permissions,
                    options,
                    detail: HarnessRequestDetail::Permissions {
                        permissions: requested.clone(),
                        reason: opt_text(params, "reason"),
                    },
                },
                pending: Pending {
                    kind: PendingKind::Permissions(requested),
                    native_thread,
                    item,
                    decisions: BTreeMap::new(),
                    answered: false,
                    closed: false,
                },
            })
        }
        "item/tool/requestUserInput" => {
            let questions: Vec<Question> = params
                .get("questions")
                .and_then(Json::as_array)
                .map(|questions| {
                    questions
                        .iter()
                        .map(|question| Question {
                            id: text(question, "id").to_owned(),
                            header: text(question, "header").to_owned(),
                            question: text(question, "question").to_owned(),
                            multiple: false,
                            allow_other: question
                                .get("isOther")
                                .and_then(Json::as_bool)
                                .unwrap_or(false),
                            options: question.get("options").and_then(Json::as_array).map(
                                |options| {
                                    options
                                        .iter()
                                        .map(|choice| QuestionOption {
                                            label: text(choice, "label").to_owned(),
                                            description: text(choice, "description").to_owned(),
                                        })
                                        .collect()
                                },
                            ),
                        })
                        .collect()
                })
                .unwrap_or_default();
            let ids = questions
                .iter()
                .map(|question| question.id.clone())
                .collect();
            Some(Translated {
                title: questions.first().map_or_else(
                    || "A question for you".to_owned(),
                    |question| first_line(&question.question),
                ),
                request: HarnessRequest {
                    request_kind: HarnessRequestKind::UserInput,
                    options: Vec::new(),
                    detail: HarnessRequestDetail::UserInput {
                        questions,
                        native_item_ref: item.clone(),
                    },
                },
                pending: Pending {
                    kind: PendingKind::UserInput(ids),
                    native_thread,
                    item,
                    decisions: BTreeMap::new(),
                    answered: false,
                    closed: false,
                },
            })
        }
        "mcpServer/elicitation/request" => {
            let (message, schema) = mcp_schema(params);
            let server = text(params, "serverName").to_owned();
            Some(Translated {
                title: format!("{server} asks for input"),
                request: HarnessRequest {
                    request_kind: HarnessRequestKind::McpElicitation,
                    options: Vec::new(),
                    detail: HarnessRequestDetail::McpElicitation {
                        native_item_ref: item.clone(),
                        server,
                        message,
                        schema,
                    },
                },
                pending: Pending {
                    kind: PendingKind::Elicitation,
                    native_thread,
                    item,
                    decisions: BTreeMap::new(),
                    answered: false,
                    closed: false,
                },
            })
        }
        _ if method.ends_with("/requestApproval") => Some(unrecognized(
            method,
            params,
            PendingKind::UnrecognizedRequest,
        )),
        _ => None,
    }
}

fn unrecognized(method: &str, params: &Json, kind: PendingKind) -> Translated {
    let title = format!("Unrecognized Codex approval {method}");
    Translated {
        request: orch_agent_contract::observations::generic_approval(
            title.clone(),
            json!({"method":method,"kind":params.get("kind").filter(|kind| kind.is_string())}),
            vec![],
        ),
        title,
        pending: Pending {
            kind,
            native_thread: text(params, "threadId").into(),
            item: opt_text(params, "itemId"),
            decisions: BTreeMap::new(),
            answered: false,
            closed: false,
        },
    }
}

fn unusable(what: &str) -> AdapterError {
    AdapterError::Other {
        code: "invalid_decision".to_owned(),
        message: what.to_owned(),
        retryable: false,
    }
}

/// The answer to give the harness for the decision a person made.
pub fn answer(pending: &Pending, decision: &ApprovalDecision) -> Result<Json, AdapterError> {
    match (&pending.kind, decision) {
        (
            PendingKind::UnrecognizedCommand | PendingKind::UnrecognizedRequest,
            ApprovalDecision::Option { option_id, .. },
        ) if option_id == orch_agent_contract::observations::CANCEL_UNRECOGNIZED_APPROVAL => {
            Ok(refusal(&pending.kind))
        }
        (
            PendingKind::Command
            | PendingKind::HumanCommand
            | PendingKind::Network
            | PendingKind::FileChange,
            ApprovalDecision::Option { option_id, .. },
        ) => {
            let chosen = pending
                .decisions
                .get(option_id)
                .ok_or_else(|| unusable(&format!("the request has no option {option_id:?}")))?;
            Ok(json!({ "decision": chosen }))
        }
        (PendingKind::Permissions(requested), ApprovalDecision::Option { option_id, .. }) => {
            match option_id.as_str() {
                ONCE => Ok(json!({ "permissions": requested, "scope": "turn" })),
                SESSION => Ok(json!({ "permissions": requested, "scope": "session" })),
                DENY => Ok(json!({ "permissions": {}, "scope": "turn" })),
                other => Err(unusable(&format!("the request has no option {other:?}"))),
            }
        }
        (PendingKind::UserInput(ids), ApprovalDecision::Answers { answers, .. }) => {
            let mut given = serde_json::Map::new();
            for id in ids {
                let chosen = answers.get(id).cloned().unwrap_or_default();
                given.insert(id.clone(), json!({ "answers": chosen }));
            }
            Ok(json!({ "answers": given }))
        }
        (PendingKind::Elicitation, ApprovalDecision::Elicitation { action, content }) => {
            let action = match action {
                ElicitationAction::Accept => "accept",
                ElicitationAction::Decline => "decline",
                ElicitationAction::Cancel => "cancel",
            };
            Ok(json!({
                "action": action,
                "content": if action == "accept" { content.clone().unwrap_or(Json::Null) } else { Json::Null },
                "_meta": Json::Null,
            }))
        }
        _ => Err(unusable(
            "that kind of answer does not fit that kind of request",
        )),
    }
}

/// Allows a residual tool permission request for this turn; questions and forms still need a person.
#[must_use]
pub fn bypass_answer(kind: &PendingKind) -> Option<Json> {
    match kind {
        PendingKind::Command | PendingKind::FileChange => Some(json!({ "decision": "accept" })),
        PendingKind::Permissions(requested) => {
            Some(json!({ "permissions": requested, "scope": "turn" }))
        }
        PendingKind::HumanCommand
        | PendingKind::Network
        | PendingKind::UserInput(_)
        | PendingKind::Elicitation
        | PendingKind::UnrecognizedCommand
        | PendingKind::UnrecognizedRequest => None,
    }
}

/// The answer that says no to a request of the given kind, for one nobody is left to answer.
#[must_use]
pub fn refusal(kind: &PendingKind) -> Json {
    match kind {
        PendingKind::Command
        | PendingKind::HumanCommand
        | PendingKind::Network
        | PendingKind::FileChange
        | PendingKind::UnrecognizedCommand => json!({ "decision": "cancel" }),
        // The actor sends a protocol error for this kind, never a successful null grant.
        PendingKind::UnrecognizedRequest => Json::Null,
        PendingKind::Permissions(_) => json!({ "permissions": {}, "scope": "turn" }),
        PendingKind::UserInput(ids) => {
            let empty: serde_json::Map<String, Json> = ids
                .iter()
                .map(|id| (id.clone(), json!({ "answers": [] })))
                .collect();
            json!({ "answers": empty })
        }
        PendingKind::Elicitation => json!({ "action": "cancel", "content": null, "_meta": null }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command_request() -> Json {
        json!({
            "kind": "command", "threadId": "thr_1", "turnId": "turn_1", "itemId": "call_1",
            "startedAtMs": 1, "environmentId": "local",
            "command": "/bin/bash -lc 'npm test && echo done'", "cwd": "/workspace/web",
            "commandActions": [{ "type": "unknown", "command": "npm test && echo done" }],
            "proposedExecpolicyAmendment": ["/bin/bash", "-lc", "npm test"],
            "availableDecisions": ["accept", { "acceptWithExecpolicyAmendment": { "execpolicy_amendment": ["npm", "test"] } }, "cancel"]
        })
    }

    fn translated(method: &str, params: &Json) -> Translated {
        translate(method, params, Vec::new(), "/workspace").unwrap()
    }

    #[test]
    fn managed_command_checkpoints_offer_only_fresh_person_decisions_and_never_bypass() {
        let mut params = command_request();
        params["kind"] = json!("humanCommand");
        params["availableDecisions"] = json!(["acceptForSession",{"acceptWithExecpolicyAmendment":{"execpolicy_amendment":["deploy"]}}]);
        let asked = translated("item/commandExecution/requestApproval", &params);
        assert_eq!(asked.pending.kind, PendingKind::HumanCommand);
        assert_eq!(
            asked
                .request
                .options
                .iter()
                .map(|option| option.id.as_str())
                .collect::<Vec<_>>(),
            [ONCE, DENY, ABORT]
        );
        assert!(
            asked
                .request
                .options
                .iter()
                .all(|option| option.rule.is_none())
        );
        assert!(bypass_answer(&asked.pending.kind).is_none());
        assert!(
            answer(
                &asked.pending,
                &ApprovalDecision::Option {
                    option_id: SESSION.into(),
                    note: None
                }
            )
            .is_err()
        );
        assert_eq!(
            answer(
                &asked.pending,
                &ApprovalDecision::Option {
                    option_id: ONCE.into(),
                    note: None
                }
            )
            .unwrap(),
            json!({"decision":"accept"})
        );
    }

    #[test]
    fn network_prompts_use_the_reported_host_and_protocol_and_a_persons_exact_amendment() {
        let params = json!({"kind":"command","threadId":"thr_1","turnId":"turn_1","itemId":"network-parent","networkApprovalContext":{"host":"api.example.invalid","protocol":"https"},"proposedNetworkPolicyAmendments":[{"host":"api.example.invalid","action":"allow"},{"host":"other.example.invalid","action":"allow"},{"host":"api.example.invalid","action":"deny"}]});
        let asked = translated("item/commandExecution/requestApproval", &params);
        assert_eq!(asked.pending.kind, PendingKind::Network);
        assert_eq!(asked.request.request_kind, HarnessRequestKind::Permissions);
        assert!(
            matches!(&asked.request.detail,HarnessRequestDetail::Permissions {permissions,..} if permissions.pointer("/network/host")==Some(&json!("api.example.invalid")) && permissions.pointer("/network/protocol")==Some(&json!("https")))
        );
        assert!(bypass_answer(&asked.pending.kind).is_none());
        let grants: Vec<_> = asked
            .request
            .options
            .iter()
            .filter(|option| option.id.starts_with(HOST_ALLOW))
            .collect();
        assert_eq!(grants.len(), 2);
        assert_ne!(grants[0].id, grants[1].id);
        for (option, host) in grants
            .iter()
            .zip(["api.example.invalid", "other.example.invalid"])
        {
            let result = answer(
                &asked.pending,
                &ApprovalDecision::Option {
                    option_id: option.id.clone(),
                    note: None,
                },
            )
            .unwrap();
            assert_eq!(
                result
                    .pointer("/decision/applyNetworkPolicyAmendment/network_policy_amendment/host"),
                Some(&json!(host))
            );
        }
    }

    #[test]
    fn a_command_is_shown_as_the_agent_wrote_it_with_the_options_the_harness_lists_and_a_deny() {
        let approval = translated("item/commandExecution/requestApproval", &command_request());
        assert_eq!(approval.title, "Run npm test && echo done");
        let HarnessRequestDetail::Command {
            command,
            cwd,
            reason,
        } = &approval.request.detail
        else {
            panic!("a command");
        };
        assert_eq!(
            (command.as_str(), cwd.as_str(), reason),
            ("npm test && echo done", "/workspace/web", &None)
        );
        let ids: Vec<_> = approval
            .request
            .options
            .iter()
            .map(|option| option.id.as_str())
            .collect();
        assert_eq!(
            ids,
            [ONCE, THREAD, ALWAYS, DENY, ABORT],
            "the allowing ones first, then the refusing ones"
        );
        assert_eq!(approval.request.first_allowing().unwrap().id, ONCE);
        let deny = &approval.request.options[3];
        assert_eq!((deny.style, deny.scope), (OptionStyle::Deny, None));
        assert_eq!(approval.pending.kind, PendingKind::Command);
    }

    #[test]
    fn a_decision_names_an_option_and_becomes_the_harnesss_own_word_for_it() {
        let approval = translated("item/commandExecution/requestApproval", &command_request());
        let pick = |id: &str| {
            answer(
                &approval.pending,
                &ApprovalDecision::Option {
                    option_id: id.into(),
                    note: None,
                },
            )
            .unwrap()
        };
        assert_eq!(pick(ONCE), json!({ "decision": "accept" }));
        assert_eq!(pick(DENY), json!({ "decision": "decline" }));
        assert_eq!(pick(ABORT), json!({ "decision": "cancel" }));
        assert_eq!(
            pick(ALWAYS),
            json!({ "decision": { "acceptWithExecpolicyAmendment": { "execpolicy_amendment": ["npm", "test"] } } })
        );
        assert!(
            answer(
                &approval.pending,
                &ApprovalDecision::Option {
                    option_id: "nonsense".into(),
                    note: None
                }
            )
            .is_err(),
            "an option the request does not have is refused"
        );
    }

    #[test]
    fn without_a_list_of_decisions_the_four_the_harness_always_has_are_offered() {
        let mut params = command_request();
        params.as_object_mut().unwrap().remove("availableDecisions");
        params
            .as_object_mut()
            .unwrap()
            .remove("proposedExecpolicyAmendment");
        let approval = translated("item/commandExecution/requestApproval", &params);
        let ids: Vec<_> = approval
            .request
            .options
            .iter()
            .map(|option| option.id.as_str())
            .collect();
        assert_eq!(ids, [ONCE, THREAD, SESSION, DENY, ABORT]);
    }

    #[test]
    fn an_omitted_decision_list_keeps_an_exact_native_proposed_amendment() {
        let mut params = command_request();
        params.as_object_mut().unwrap().remove("availableDecisions");
        let approval = translated("item/commandExecution/requestApproval", &params);
        let ids: Vec<_> = approval
            .request
            .options
            .iter()
            .map(|option| option.id.as_str())
            .collect();
        assert_eq!(ids, [ONCE, THREAD, SESSION, ALWAYS, DENY, ABORT]);
        let decision = answer(
            &approval.pending,
            &ApprovalDecision::Option {
                option_id: ALWAYS.into(),
                note: None,
            },
        )
        .unwrap();
        assert_eq!(
            decision,
            json!({"decision":{"acceptWithExecpolicyAmendment":{"execpolicy_amendment":params["proposedExecpolicyAmendment"]}}})
        );
    }

    #[test]
    fn a_change_of_files_is_shown_with_the_changes_of_the_item_it_is_about() {
        let change = FileChange {
            before: None,
            after: None,
            path: "src/main.rs".into(),
            change: orch_agent_contract::events::FileChangeKind::Modify,
            old_path: None,
            diff: Some("@@ -1 +1 @@\n-a\n+b\n".into()),
            added: 1,
            removed: 1,
            binary: false,
            truncated: false,
        };
        let approval = translate(
            "item/fileChange/requestApproval",
            &json!({ "threadId": "thr_1", "turnId": "t", "itemId": "call_2", "reason": "outside the workspace", "grantRoot": null }),
            vec![change],
            "/workspace",
        )
        .unwrap();
        assert_eq!(approval.title, "Change src/main.rs");
        assert!(matches!(
            &approval.request.detail,
            HarnessRequestDetail::FileChange { changes, reason } if changes.len() == 1 && reason.as_deref() == Some("outside the workspace")
        ));
        let ids: Vec<_> = approval
            .request
            .options
            .iter()
            .map(|option| option.id.as_str())
            .collect();
        assert_eq!(ids, [ONCE, THREAD, SESSION, DENY, ABORT]);
        let offered = &approval.request.options[1];
        assert_eq!(
            (offered.style, offered.scope, offered.rule.clone()),
            (
                OptionStyle::Allow,
                Some(OptionScope::Thread),
                Some(ApprovalMatcher::FileChanges {
                    root: "/workspace".into()
                })
            )
        );
        // Orch keeps the rule; the harness is told its own plain accept, now and when the rule answers later.
        assert_eq!(
            answer(
                &approval.pending,
                &ApprovalDecision::Option {
                    option_id: THREAD.into(),
                    note: None
                }
            )
            .unwrap(),
            json!({"decision":"accept"})
        );
    }

    #[test]
    fn a_change_outside_the_folder_or_with_a_wider_grant_is_allowed_once_only() {
        let change = |path: &str| FileChange {
            before: None,
            after: None,
            path: path.into(),
            change: orch_agent_contract::events::FileChangeKind::Modify,
            old_path: None,
            diff: None,
            added: 0,
            removed: 0,
            binary: false,
            truncated: false,
        };
        let ask = |params: Json, changes: Vec<FileChange>| {
            translate(
                "item/fileChange/requestApproval",
                &params,
                changes,
                "/workspace",
            )
            .unwrap()
            .request
            .options
            .iter()
            .map(|option| option.id.clone())
            .collect::<Vec<_>>()
        };
        let plain = json!({ "threadId": "thr_1", "turnId": "t", "itemId": "i", "grantRoot": null });
        assert!(ask(plain.clone(), vec![change("/workspace/a.rs")]).contains(&THREAD.to_owned()));
        for outside in ["/etc/hosts", "/workspace-two/a.rs", "../a.rs"] {
            assert!(
                !ask(plain.clone(), vec![change(outside)]).contains(&THREAD.to_owned()),
                "{outside}"
            );
        }
        assert!(
            !ask(
                plain.clone(),
                vec![change("/workspace/a.rs"), change("/tmp/b")]
            )
            .contains(&THREAD.to_owned())
        );
        assert!(!ask(plain.clone(), Vec::new()).contains(&THREAD.to_owned()));
        let wider = json!({ "threadId": "thr_1", "turnId": "t", "itemId": "i", "grantRoot": "/" });
        assert!(!ask(wider, vec![change("/workspace/a.rs")]).contains(&THREAD.to_owned()));
    }

    #[test]
    fn a_command_offers_the_rule_of_its_parts_and_a_plain_accept() {
        let approval = translated("item/commandExecution/requestApproval", &command_request());
        let offered = approval
            .request
            .options
            .iter()
            .find(|option| option.id == THREAD)
            .unwrap();
        assert_eq!(
            (offered.label.as_str(), offered.style, offered.scope),
            (
                "Allow for this thread",
                OptionStyle::Allow,
                Some(OptionScope::Thread)
            )
        );
        // `npm test` is the harness's own proposal for the first part; `echo` is the first word of the second.
        assert_eq!(
            offered.rule,
            Some(ApprovalMatcher::CommandParts {
                prefixes: vec![vec!["echo".into()], vec!["npm".into(), "test".into()]],
                cwd: "/workspace/web".into()
            })
        );
        assert_eq!(
            answer(
                &approval.pending,
                &ApprovalDecision::Option {
                    option_id: THREAD.into(),
                    note: None
                }
            )
            .unwrap(),
            json!({"decision":"accept"})
        );
        // A heredoc, a command sent to a running one, a network prompt: exact, or no rule at all.
        let mut heredoc = command_request();
        heredoc["command"] = json!("/bin/bash -lc \"cat > a.js <<'EOF'\\nx\\nEOF\"");
        let approval = translated("item/commandExecution/requestApproval", &heredoc);
        assert!(matches!(
            approval
                .request
                .options
                .iter()
                .find_map(|option| option.rule.clone()),
            Some(ApprovalMatcher::CommandExact { .. })
        ));
        let mut stdin = command_request();
        stdin["kind"] = json!("writeStdin");
        let approval = translated("item/commandExecution/requestApproval", &stdin);
        assert!(
            approval
                .request
                .options
                .iter()
                .all(|option| option.rule.is_none())
        );
    }

    #[test]
    fn more_permissions_can_be_granted_for_a_turn_for_a_session_or_refused() {
        let asked = json!({ "network": { "enabled": true }, "fileSystem": null });
        let approval = translated(
            "item/permissions/requestApproval",
            &json!({ "threadId": "thr_1", "turnId": "t", "itemId": "i", "cwd": "/w", "reason": "to fetch", "permissions": asked }),
        );
        let pick = |id: &str| {
            answer(
                &approval.pending,
                &ApprovalDecision::Option {
                    option_id: id.into(),
                    note: None,
                },
            )
            .unwrap()
        };
        assert_eq!(pick(ONCE), json!({ "permissions": asked, "scope": "turn" }));
        assert_eq!(
            pick(SESSION),
            json!({ "permissions": asked, "scope": "session" })
        );
        assert_eq!(pick(DENY), json!({ "permissions": {}, "scope": "turn" }));
    }

    #[test]
    fn questions_are_answered_by_their_ids() {
        let approval = translated(
            "item/tool/requestUserInput",
            &json!({ "threadId": "thr_1", "turnId": "t", "itemId": "i", "isBlocking": true, "autoResolutionMs": null,
                     "questions": [ { "id": "db", "header": "Database", "question": "Which database?", "isOther": true,
                                      "isSecret": false, "options": [ { "label": "Postgres", "description": "The default" } ] },
                                    { "id": "name", "header": "Name", "question": "What name?", "isOther": false,
                                      "isSecret": false, "options": null } ] }),
        );
        assert_eq!(approval.title, "Which database?");
        let HarnessRequestDetail::UserInput { questions, .. } = &approval.request.detail else {
            panic!("questions");
        };
        assert!(questions[0].allow_other && questions[0].options.as_ref().unwrap().len() == 1);
        assert!(questions[1].options.is_none(), "a free answer");
        assert!(approval.request.options.is_empty());
        let given = answer(
            &approval.pending,
            &ApprovalDecision::Answers {
                answers: BTreeMap::from([("db".to_owned(), vec!["Postgres".to_owned()])]),
                note: None,
            },
        )
        .unwrap();
        assert_eq!(
            given,
            json!({ "answers": { "db": { "answers": ["Postgres"] }, "name": { "answers": [] } } })
        );
    }

    #[test]
    fn an_mcp_servers_request_for_input_is_accepted_declined_or_cancelled() {
        let approval = translated(
            "mcpServer/elicitation/request",
            &json!({ "threadId": "thr_1", "turnId": null, "serverName": "github", "mode": "form",
                     "message": "Which repository?", "requestedSchema": { "type": "object" }, "_meta": null }),
        );
        let HarnessRequestDetail::McpElicitation {
            server,
            message,
            schema,
            ..
        } = &approval.request.detail
        else {
            panic!("an elicitation");
        };
        assert_eq!(
            (server.as_str(), message.as_str()),
            ("github", "Which repository?")
        );
        assert_eq!(schema["requestedSchema"], json!({ "type": "object" }));
        let accepted = answer(
            &approval.pending,
            &ApprovalDecision::Elicitation {
                action: ElicitationAction::Accept,
                content: Some(json!({ "repo": "x" })),
            },
        )
        .unwrap();
        assert_eq!(
            accepted,
            json!({ "action": "accept", "content": { "repo": "x" }, "_meta": null })
        );
        let declined = answer(
            &approval.pending,
            &ApprovalDecision::Elicitation {
                action: ElicitationAction::Decline,
                content: Some(json!({ "repo": "x" })),
            },
        )
        .unwrap();
        assert_eq!(
            declined["content"],
            Json::Null,
            "nothing is given with a refusal"
        );
    }

    #[test]
    fn a_kind_of_answer_that_does_not_fit_the_request_is_refused_and_an_unknown_request_is_not_an_approval()
     {
        let approval = translated("item/commandExecution/requestApproval", &command_request());
        assert!(
            answer(
                &approval.pending,
                &ApprovalDecision::Elicitation {
                    action: ElicitationAction::Accept,
                    content: None
                }
            )
            .is_err()
        );
        assert!(translate("item/tool/call", &json!({}), Vec::new(), "/workspace").is_none());
    }

    #[test]
    fn a_request_nobody_is_left_to_answer_is_refused_in_its_own_shape() {
        assert_eq!(
            refusal(&PendingKind::Command),
            json!({ "decision": "cancel" })
        );
        assert_eq!(
            refusal(&PendingKind::Permissions(Json::Null)),
            json!({ "permissions": {}, "scope": "turn" })
        );
        assert_eq!(
            refusal(&PendingKind::UserInput(vec!["q".into()])),
            json!({ "answers": { "q": { "answers": [] } } })
        );
        assert_eq!(refusal(&PendingKind::Elicitation)["action"], "cancel");
    }
}
