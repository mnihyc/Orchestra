//! The permission tool, approval modes and the shell sandbox mapping.
//!
//! When the harness would act on something its mode does not already allow, it asks the program that
//! drives it on its own standard streams: a request that names the tool and its input, answered with an
//! allowance or a refusal. This module turns such a request into an approval of the neutral kind (a command,
//! a change of files, a question, or more permissions), and a person's decision back into the answer the
//! harness reads. It also holds the two halves of what confines an agent: the harness's permission mode that
//! follows Orch's approval mode, and the settings of the harness's shell sandbox that follow Orch's sandbox
//! mode.

use std::collections::BTreeMap;

use orch_agent_contract::adapter::AdapterError;
use orch_agent_contract::descriptor::{ApprovalMode, SandboxMode};
use orch_agent_contract::events::{
    ApprovalMatcher, ApprovalOption, ApprovalRequested, HarnessRequest, HarnessRequestDetail,
    HarnessRequestKind, OptionScope, OptionStyle, Question, QuestionOption,
};
use orch_agent_contract::loopback::EXEC_SERVER;
use orch_agent_contract::rules::{command_matcher, file_changes_matcher, prefix_words};
use orch_agent_contract::session::{ApprovalDecision, TurnId};
use orch_types::Json;
use serde_json::json;

use crate::sandbox::SandboxSupport;
use crate::stream::Frame;
use crate::tools::{Family, MCP_PREFIX, ToolContext, call_title, family_of, tool_payload};

/// The option that lets the one thing happen.
pub const OPTION_ALLOW_ONCE: &str = "allow_once";
/// The option that lets it happen and keeps a rule for this thread that answers the later requests of its kind:
/// Orch keeps the rule, never the harness's settings.
pub const OPTION_ALLOW_THREAD: &str = "allow_thread";
/// The option that refuses it.
pub const OPTION_DENY: &str = "deny";

/// What the harness is told when a person refuses and says nothing more.
pub const DEFAULT_REFUSAL: &str = "The person did not allow this.";

/// The option that proceeds with a proposed plan.
pub const OPTION_PROCEED: &str = "proceed";
/// The option that keeps planning, with the person's words.
pub const OPTION_KEEP_PLANNING: &str = "keep_planning";
/// What the harness is told when a person keeps planning and says nothing more.
pub const DEFAULT_KEEP_PLANNING: &str =
    "The person is not ready to proceed. Keep planning, and propose the plan again.";

/// The tool with which the harness proposes its plan and asks to leave plan mode.
pub const EXIT_PLAN_TOOL: &str = "ExitPlanMode";
/// The harness's own permission mode in which it reads and plans and changes nothing.
pub const PLAN_MODE: &str = "plan";

/// The launch variable that lets bypass mode skip the native dangerous-delete prompt.
pub const BYPASS_ENV: &str = "CLAUDE_CODE_EVEN_MORE_DANGEROUSLY_SKIP_PERMISSIONS";

/// The permission mode of the harness for an approval mode of Orch. The harness is always told one: left
/// to itself it chooses a starting mode, and in a non-interactive run that may be a mode that decides by a
/// classifier.
#[must_use]
pub const fn permission_mode(mode: ApprovalMode) -> &'static str {
    match mode {
        ApprovalMode::Ask => "default",
        ApprovalMode::OnRequest => "acceptEdits",
        ApprovalMode::Auto => "auto",
        ApprovalMode::Bypass => "bypassPermissions",
    }
}

/// The settings of the harness's shell sandbox for a sandbox mode of Orch, to be merged into the session's
/// settings. `workspace` turns the sandbox on and makes it a hard requirement, so that a sandbox that cannot
/// start fails the session and never runs a command unconfined; with the approval mode `on_request`, commands
/// that run inside the sandbox run without asking. Where the sandbox starts here only as the harness's weaker
/// nested sandbox (`support`, see [`crate::sandbox`]), it is asked for that one. `open` asks for nothing: the
/// environment is the boundary.
#[must_use]
pub fn sandbox_settings(
    approval: ApprovalMode,
    sandbox: SandboxMode,
    support: &SandboxSupport,
) -> Option<Json> {
    match sandbox {
        SandboxMode::Open | SandboxMode::ReadOnly => None,
        SandboxMode::Workspace => {
            let mut settings = json!({
                "enabled": true,
                "failIfUnavailable": true,
                "allowUnsandboxedCommands": false,
                "autoAllowBashIfSandboxed": matches!(approval, ApprovalMode::OnRequest),
            });
            if support.weaker_nested {
                settings["enableWeakerNestedSandbox"] = json!(true);
            }
            Some(json!({ "sandbox": settings }))
        }
    }
}

/// `path` tidied by its text alone: no `.` parts, and a `..` taking away the part before it.
fn tidy_path(path: &std::path::Path) -> std::path::PathBuf {
    let mut tidy = std::path::PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if !tidy.pop() {
                    tidy.push(part.as_os_str());
                }
            }
            other => tidy.push(other.as_os_str()),
        }
    }
    tidy
}

/// A request of the harness for permission.
#[derive(Debug, Clone, PartialEq)]
pub struct PermissionAsk {
    /// The harness's id for the request, which the answer names.
    pub control_id: String,
    /// The tool that wants to act.
    pub tool_name: String,
    /// What it wants to do.
    pub input: Json,
    /// The tool use the request is about.
    pub tool_use_id: Option<String>,
    /// The sub-agent that asks, when one does.
    pub agent_id: Option<String>,
    /// The harness's sentence on it.
    pub description: Option<String>,
    /// The permission updates the harness suggests so that it is not asked again (`permission_suggestions`): what
    /// its own prompt offers as "don't ask again", read for the rule this thread may keep.
    suggestions: Vec<Json>,
    /// Native content elicitation keeps its own response protocol inside the same pending approvals.
    elicitation: bool,
}

impl PermissionAsk {
    /// Reads native tool permission or MCP content elicitation through the existing approval queue.
    #[must_use]
    pub fn from_frame(frame: &Frame) -> Option<Self> {
        let request = frame.get("request")?;
        if request.get("subtype")?.as_str()? == "elicitation" {
            let server = request.get("mcp_server_name")?.as_str()?.to_owned();
            if server.is_empty() {
                return None;
            }
            let message = request.get("message")?.as_str()?.to_owned();
            return Some(Self {
                control_id: frame.text("request_id")?.to_owned(),
                tool_name: server,
                input: request.clone(),
                tool_use_id: request
                    .get("tool_use_id")
                    .and_then(Json::as_str)
                    .map(str::to_owned),
                agent_id: request
                    .get("agent_id")
                    .and_then(Json::as_str)
                    .map(str::to_owned),
                description: Some(message),
                suggestions: Vec::new(),
                elicitation: true,
            });
        }
        if request.get("subtype")?.as_str()? != "can_use_tool" {
            return None;
        }
        Some(Self {
            control_id: frame.text("request_id")?.to_owned(),
            tool_name: request.get("tool_name")?.as_str()?.to_owned(),
            input: request.get("input").cloned().unwrap_or_else(|| json!({})),
            tool_use_id: request
                .get("tool_use_id")
                .and_then(Json::as_str)
                .map(str::to_owned),
            agent_id: request
                .get("agent_id")
                .and_then(Json::as_str)
                .map(str::to_owned),
            description: request
                .get("description")
                .and_then(Json::as_str)
                .map(str::to_owned),
            suggestions: request
                .get("permission_suggestions")
                .and_then(Json::as_array)
                .cloned()
                .unwrap_or_default(),
            elicitation: false,
        })
    }

    /// What kind of approval this is.
    #[must_use]
    pub fn kind(&self) -> HarnessRequestKind {
        if self.elicitation {
            return HarnessRequestKind::McpElicitation;
        }
        if self.tool_name == EXIT_PLAN_TOOL {
            return HarnessRequestKind::Plan;
        }
        match family_of(&self.tool_name) {
            Family::Command => HarnessRequestKind::Command,
            Family::Edit | Family::Write | Family::NotebookEdit => HarnessRequestKind::FileChange,
            Family::Question => HarnessRequestKind::UserInput,
            Family::Other => HarnessRequestKind::Other,
            _ => HarnessRequestKind::Permissions,
        }
    }

    /// Whether this native tool only reads or searches while a plan is being prepared.
    #[must_use]
    pub fn read_only(&self) -> bool {
        matches!(
            family_of(&self.tool_name),
            Family::Read | Family::Glob | Family::Grep | Family::WebSearch | Family::WebFetch
        )
    }

    /// The approval a person is asked to decide.
    #[must_use]
    pub fn approval(&self, turn_id: TurnId, ctx: &ToolContext<'_>) -> ApprovalRequested {
        let family = family_of(&self.tool_name);
        let kind = self.kind();
        let reason = self.description.clone();
        let (options, detail) = match kind {
            HarnessRequestKind::Other => (
                allow_or_deny(None),
                HarnessRequestDetail::Other {
                    summary: self
                        .description
                        .clone()
                        .unwrap_or_else(|| format!("Allow {}?", self.tool_name)),
                    raw: json!({"tool":self.tool_name,"input":self.input}),
                },
            ),
            HarnessRequestKind::McpElicitation => {
                let mut message = self.description.clone().unwrap_or_default();
                if self.input.get("mode").and_then(Json::as_str) == Some("url")
                    && let Some(url) = self.input.get("url").and_then(Json::as_str)
                {
                    message.push('\n');
                    message.push_str(url);
                }
                (
                    Vec::new(),
                    HarnessRequestDetail::McpElicitation {
                        native_item_ref: self.tool_use_id.clone(),
                        server: self.tool_name.clone(),
                        message,
                        schema: self
                            .input
                            .get("requested_schema")
                            .cloned()
                            .unwrap_or_else(|| json!({})),
                    },
                )
            }
            HarnessRequestKind::Command => (
                allow_or_deny(self.command_rule(ctx)),
                HarnessRequestDetail::Command {
                    command: self
                        .input
                        .get("command")
                        .and_then(Json::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    cwd: ctx.cwd.to_owned(),
                    reason,
                },
            ),
            HarnessRequestKind::FileChange => {
                let changes =
                    match tool_payload(&family, &self.tool_name, "", &self.input, None, ctx) {
                        orch_agent_contract::events::ToolPayload::FileChange { changes } => changes,
                        _ => Vec::new(),
                    };
                (
                    allow_or_deny(self.file_rule(ctx)),
                    HarnessRequestDetail::FileChange { changes, reason },
                )
            }
            HarnessRequestKind::UserInput => (
                Vec::new(),
                HarnessRequestDetail::UserInput {
                    native_item_ref: self.tool_use_id.clone(),
                    questions: questions_of(&self.input),
                },
            ),
            HarnessRequestKind::Plan => (
                proceed_or_keep_planning(),
                HarnessRequestDetail::Plan {
                    plan: self
                        .input
                        .get("plan")
                        .and_then(Json::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                },
            ),
            _ => (
                allow_or_deny(if family == Family::WebFetch {
                    self.host_rule()
                } else {
                    None
                }),
                HarnessRequestDetail::Permissions {
                    permissions: json!({ "tool": self.tool_name, "input": self.input }),
                    reason,
                },
            ),
        };
        ApprovalRequested {
            turn_id,
            request_ref: self.control_id.clone(),
            title: if self.elicitation {
                format!("{} requests input", self.tool_name)
            } else {
                approval_title(self, &family, ctx)
            },
            request: HarnessRequest {
                request_kind: kind,
                options,
                detail,
            },
        }
    }

    /// The answer to give the harness for a person's decision.
    pub fn answer(&self, decision: &ApprovalDecision) -> Result<Json, AdapterError> {
        if self.elicitation {
            let ApprovalDecision::Elicitation { action, content } = decision else {
                return Err(AdapterError::Unsupported(
                    "MCP elicitation requires accept, decline or cancel".to_owned(),
                ));
            };
            let mut answer = json!({"action":action});
            if self.input.get("mode").and_then(Json::as_str) != Some("url")
                && let Some(content) = content
            {
                answer["content"] = content.clone();
            }
            return Ok(answer);
        }
        match decision {
            ApprovalDecision::Option { option_id, note } => match option_id.as_str() {
                OPTION_ALLOW_ONCE | OPTION_ALLOW_THREAD | OPTION_PROCEED => Ok(self.allow()),
                OPTION_KEEP_PLANNING => Ok(json!({
                    "behavior": "deny",
                    "message": note.clone().filter(|note| !note.is_empty()).unwrap_or_else(|| DEFAULT_KEEP_PLANNING.to_owned()),
                })),
                OPTION_DENY => Ok(json!({
                    "behavior": "deny",
                    "message": note.clone().filter(|note| !note.is_empty()).unwrap_or_else(|| DEFAULT_REFUSAL.to_owned()),
                })),
                other => Err(AdapterError::NotFound(format!(
                    "the request has no option {other:?}"
                ))),
            },
            ApprovalDecision::Answers { answers, .. } => {
                if self.kind() != HarnessRequestKind::UserInput {
                    return Err(AdapterError::Unsupported(
                        "answers are given to a question only".to_owned(),
                    ));
                }
                Ok(
                    json!({ "behavior": "allow", "updatedInput": answered_input(&self.input, answers) }),
                )
            }
            ApprovalDecision::Elicitation { .. } => {
                Err(AdapterError::Unsupported("mcp_elicitation".to_owned()))
            }
        }
    }

    /// The rule this thread may keep for a command: the prefixes of its parts where it is made only of simple commands
    /// (a part's prefix is the harness's own "don't ask again" suggestion for it, otherwise its first word and, for a
    /// program of sub-commands, its second), otherwise exactly this command. A later request offers the rule it has
    /// by the same reading, and the engine answers it when every part is one the thread allowed.
    fn command_rule(&self, ctx: &ToolContext<'_>) -> Option<ApprovalMatcher> {
        let command = self.input.get("command").and_then(Json::as_str)?;
        command_matcher(command, ctx.cwd, &suggested_prefixes(&self.suggestions))
    }

    /// The rule this thread may keep for a change of files: every change inside the thread's folder; none for a file
    /// outside it, which is allowed once only.
    fn file_rule(&self, ctx: &ToolContext<'_>) -> Option<ApprovalMatcher> {
        let path = self
            .input
            .get("file_path")
            .or_else(|| self.input.get("notebook_path"))
            .and_then(Json::as_str)?;
        file_changes_matcher(ctx.directory, [path])
    }

    /// The tool of Orch's executor this asks for, by the name its tool set gives it; none for the harness's own
    /// tools and for those of other servers.
    fn executor_tool(&self) -> Option<&str> {
        self.tool_name
            .strip_prefix(MCP_PREFIX)
            .and_then(|rest| rest.split_once("__"))
            .filter(|(server, _)| *server == EXEC_SERVER)
            .map(|(_, tool)| tool)
    }

    /// Whether this asks for something the harness's own tools do without asking in every mode, done here by a
    /// tool of Orch's executor: a read of a file, a search by name or by content, a listing, the output of a
    /// background command, or the stopping of one (the harness's `Read`, `Glob`, `Grep` and `TaskStop` need no
    /// permission). To the harness these are tools of a server like any other, which it asks for each time; a
    /// thread whose tools run in its environment would stop before every file it reads.
    ///
    /// The harness reads freely inside its working directory and the directories added to it. What these tools
    /// reach is held by the executor itself and follows the thread's sandbox mode: the thread's directory, the
    /// attached mounts and the output of its own background commands, and the rest of the environment only where
    /// the mode is `open`. So no path is judged here.
    #[must_use]
    pub fn is_free_by_executor(&self) -> bool {
        matches!(
            self.executor_tool(),
            Some(
                "Read"
                    | "Glob"
                    | "Grep"
                    | "TaskStop"
                    | "read"
                    | "list"
                    | "search"
                    | "shell_output"
                    | "shell_stop"
            )
        )
    }

    /// Whether this asks to change a file by a tool of Orch's executor at a path inside the thread's
    /// `directory`, which the harness's own `acceptEdits` would allow for its own edit tools in its working
    /// directory. A path under `program`, the harness's own working directory where it runs apart from its
    /// tools, is the same path under `directory`. A relative path with no climb in it is inside wherever the
    /// executor's current directory is, since that stays inside the thread's directory.
    #[must_use]
    pub fn is_edit_by_executor_inside(&self, directory: &str, program: Option<&str>) -> bool {
        if self.executor_tool().is_none() || self.kind() != HarnessRequestKind::FileChange {
            return false;
        }
        let Some(path) = self
            .input
            .get("file_path")
            .or_else(|| self.input.get("path"))
            .and_then(Json::as_str)
        else {
            return false;
        };
        let given = std::path::Path::new(path);
        if !given.is_absolute() {
            return !path.is_empty()
                && !given
                    .components()
                    .any(|part| matches!(part, std::path::Component::ParentDir));
        }
        let tidy = tidy_path(given);
        tidy.starts_with(tidy_path(std::path::Path::new(directory)))
            || program
                .is_some_and(|program| tidy.starts_with(tidy_path(std::path::Path::new(program))))
    }

    /// The rule this thread may keep for a page fetch: the host of its address, by protocol and port.
    fn host_rule(&self) -> Option<ApprovalMatcher> {
        let url = self.input.get("url").and_then(Json::as_str)?;
        let (scheme, rest) = url.split_once("://")?;
        let protocol = scheme.to_ascii_lowercase();
        let default_port = match protocol.as_str() {
            "https" => 443,
            "http" => 80,
            _ => return None,
        };
        let authority = rest.split(['/', '?', '#']).next()?;
        // A user name or a bracketed address is not a plain host name: no rule is offered.
        if authority.contains('@') || authority.contains('[') {
            return None;
        }
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) => (host, port.parse().ok()?),
            None => (authority, default_port),
        };
        if host.is_empty() {
            return None;
        }
        Some(ApprovalMatcher::Host {
            host: host.to_ascii_lowercase(),
            protocol,
            port,
        })
    }

    /// Allows this exact tool input without changing it.
    #[must_use]
    pub fn allow(&self) -> Json {
        json!({ "behavior": "allow", "updatedInput": self.input })
    }

    /// The answer when nobody can decide: the process is going away, or the mode says never to ask.
    #[must_use]
    pub fn refusal(&self, why: &str) -> Json {
        if self.elicitation {
            return json!({"action":"cancel"});
        }
        json!({ "behavior": "deny", "message": why })
    }
}

/// Proceeding leaves plan mode and the turn goes on with the work; keeping planning tells the agent what to change.
fn proceed_or_keep_planning() -> Vec<ApprovalOption> {
    vec![
        ApprovalOption {
            id: OPTION_PROCEED.to_owned(),
            label: "Proceed".to_owned(),
            style: OptionStyle::Allow,
            scope: Some(OptionScope::Once),
            rule: None,
            note: false,
        },
        ApprovalOption {
            id: OPTION_KEEP_PLANNING.to_owned(),
            label: "Keep planning".to_owned(),
            style: OptionStyle::Deny,
            scope: None,
            rule: None,
            note: true,
        },
    ]
}

/// Allow once; allow for this thread where a rule can be kept; deny, with the person's words for the agent.
fn allow_or_deny(rule: Option<ApprovalMatcher>) -> Vec<ApprovalOption> {
    let mut options = vec![ApprovalOption {
        id: OPTION_ALLOW_ONCE.to_owned(),
        label: "Allow once".to_owned(),
        style: OptionStyle::Allow,
        scope: Some(OptionScope::Once),
        rule: None,
        note: false,
    }];
    if let Some(rule) = rule {
        options.push(ApprovalOption {
            id: OPTION_ALLOW_THREAD.to_owned(),
            label: "Allow for this thread".to_owned(),
            style: OptionStyle::Allow,
            scope: Some(OptionScope::Thread),
            rule: Some(rule),
            note: false,
        });
    }
    options.push(ApprovalOption {
        id: OPTION_DENY.to_owned(),
        label: "Deny".to_owned(),
        style: OptionStyle::Deny,
        scope: None,
        rule: None,
        // The harness reads the words as the refusal's message.
        note: true,
    });
    options
}

/// The command prefixes of the harness's suggested shell rules (`find:*`, `npm run test *`): those with a wildcard,
/// each as its words. A rule without one names a single command and is no prefix.
fn suggested_prefixes(suggestions: &[Json]) -> Vec<Vec<String>> {
    suggestions
        .iter()
        .filter(|suggestion| {
            suggestion.get("type").and_then(Json::as_str) == Some("addRules")
                && suggestion.get("behavior").and_then(Json::as_str) == Some("allow")
        })
        .flat_map(|suggestion| {
            suggestion
                .get("rules")
                .and_then(Json::as_array)
                .into_iter()
                .flatten()
        })
        .filter(|rule| rule.get("toolName").and_then(Json::as_str) == Some("Bash"))
        .filter_map(|rule| rule.get("ruleContent").and_then(Json::as_str))
        .filter_map(|content| {
            content
                .strip_suffix(":*")
                .or_else(|| content.strip_suffix(" *"))
        })
        .filter_map(|prefix| prefix_words(prefix.trim()))
        .collect()
}

fn approval_title(ask: &PermissionAsk, family: &Family, ctx: &ToolContext<'_>) -> String {
    let title = call_title(family, &ask.tool_name, &ask.input, ctx);
    match family {
        Family::Command => format!(
            "Run {}",
            ask.input
                .get("command")
                .and_then(Json::as_str)
                .map_or(title, |command| {
                    command
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .chars()
                        .take(120)
                        .collect()
                })
        ),
        Family::Question => "The agent asks a question".to_owned(),
        _ if ask.tool_name == EXIT_PLAN_TOOL => "The agent proposes a plan".to_owned(),
        Family::Other | Family::Mcp { .. } | Family::Orch(_) | Family::Plan(_) => {
            format!("Use {}", ask.tool_name)
        }
        _ => title,
    }
}

/// The questions of the harness's question tool, in the neutral form. The tool always lets a person answer
/// in words of their own.
fn questions_of(input: &Json) -> Vec<Question> {
    input
        .get("questions")
        .and_then(Json::as_array)
        .map(|questions| {
            questions
                .iter()
                .enumerate()
                .map(|(position, question)| Question {
                    id: format!("q{}", position + 1),
                    header: question
                        .get("header")
                        .and_then(Json::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    question: question
                        .get("question")
                        .and_then(Json::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    multiple: question
                        .get("multiSelect")
                        .and_then(Json::as_bool)
                        .unwrap_or(false),
                    allow_other: true,
                    options: question
                        .get("options")
                        .and_then(Json::as_array)
                        .map(|options| {
                            options
                                .iter()
                                .map(|option| QuestionOption {
                                    label: option
                                        .get("label")
                                        .and_then(Json::as_str)
                                        .unwrap_or_default()
                                        .to_owned(),
                                    description: option
                                        .get("description")
                                        .and_then(Json::as_str)
                                        .unwrap_or_default()
                                        .to_owned(),
                                })
                                .collect()
                        }),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The input of the question tool with the answers added, each under the text of its question and several
/// choices joined by commas, as the tool reads them.
fn answered_input(input: &Json, answers: &BTreeMap<String, Vec<String>>) -> Json {
    let mut by_question = serde_json::Map::new();
    for (position, question) in input
        .get("questions")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        let id = format!("q{}", position + 1);
        let text = question
            .get("question")
            .and_then(Json::as_str)
            .unwrap_or_default();
        if let Some(chosen) = answers.get(&id) {
            by_question.insert(text.to_owned(), Json::String(chosen.join(", ")));
        }
    }
    let mut updated = input.clone();
    if let Some(object) = updated.as_object_mut() {
        object.insert("answers".to_owned(), Json::Object(by_question));
    }
    updated
}

#[cfg(test)]
mod tests {
    use super::*;
    use orch_agent_contract::events::{FileChangeKind, HarnessRequestKind};
    use orch_types::new_id;

    fn ctx() -> ToolContext<'static> {
        ToolContext {
            outputs: None,
            output_capture_bytes: orch_agent_contract::output::DEFAULT_CAPTURE_BYTES,
            directory: "/workspace/web",
            cwd: "/workspace/web",
        }
    }

    fn ask(tool: &str, input: Json) -> PermissionAsk {
        PermissionAsk::from_frame(&Frame::from_value(json!({
            "type": "control_request", "request_id": "req-1",
            "request": { "subtype": "can_use_tool", "tool_name": tool, "input": input,
                         "tool_use_id": "toolu_1", "description": "Say hello" }
        })))
        .unwrap()
    }

    fn elicitation() -> PermissionAsk {
        PermissionAsk::from_frame(&Frame::from_value(json!({"type":"control_request","request_id":"elicitation-1","request":{"subtype":"elicitation","mcp_server_name":"issues","message":"Choose a project","requested_schema":{"type":"object","properties":{"project":{"type":"string","enum":["one","two"]}},"required":["project"]}}}))).unwrap()
    }
    #[test]
    fn a_file_change_by_the_executor_inside_the_threads_directory_is_what_on_request_allows() {
        let inside = |tool: &str, input: Json| {
            ask(tool, input).is_edit_by_executor_inside("/ws", Some("/h/sessions/k/work"))
        };
        for tool in ["mcp__exec__Write", "mcp__exec__Edit", "mcp__exec__write"] {
            assert!(inside(tool, json!({"file_path": "/ws/a/b.txt"})), "{tool}");
        }
        assert!(inside(
            "mcp__exec__Write",
            json!({"file_path": "/ws/a/../b.txt"})
        ));
        assert!(inside("mcp__exec__Write", json!({"file_path": "src/a.rs"})));
        assert!(inside("mcp__exec__write", json!({"path": "/ws/a.rs"})));
        assert!(inside(
            "mcp__exec__Write",
            json!({"file_path": "/h/sessions/k/work/a.txt"})
        ));
        assert!(inside("mcp__exec__Write", json!({"file_path": "/ws"})));
        // Outside: elsewhere, a sibling that shares the prefix, a climb out, a relative climb.
        assert!(!inside(
            "mcp__exec__Write",
            json!({"file_path": "/etc/passwd"})
        ));
        assert!(!inside(
            "mcp__exec__Write",
            json!({"file_path": "/ws2/a.txt"})
        ));
        assert!(!inside(
            "mcp__exec__Write",
            json!({"file_path": "/ws/../etc/a"})
        ));
        assert!(!inside(
            "mcp__exec__Write",
            json!({"file_path": "../a.txt"})
        ));
        assert!(!inside(
            "mcp__exec__Write",
            json!({"file_path": "/h/sessions/k/work2/a.txt"})
        ));
        assert!(!inside("mcp__exec__Write", json!({})));
        // A command, a read, the harness's own tools and other servers are not file changes by the executor.
        assert!(!inside("mcp__exec__Bash", json!({"command": "ls"})));
        assert!(!inside("mcp__exec__Read", json!({"file_path": "/ws/a"})));
        assert!(!inside("Write", json!({"file_path": "/ws/a"})));
        assert!(!inside("mcp__other__Write", json!({"file_path": "/ws/a"})));
    }

    #[test]
    fn what_the_harness_does_without_asking_is_free_when_the_executor_does_it() {
        let free = |tool: &str| ask(tool, json!({"file_path": "/etc/hosts"})).is_free_by_executor();
        // Both tool sets: reads, searches and listings, and the agent's own background commands.
        for tool in [
            "Read",
            "Glob",
            "Grep",
            "TaskStop",
            "read",
            "list",
            "search",
            "shell_output",
            "shell_stop",
        ] {
            assert!(free(&format!("mcp__exec__{tool}")), "{tool}");
        }
        // A command and a change of files are asked for as the mode says.
        for tool in ["Bash", "shell", "Write", "Edit", "write", "edit"] {
            assert!(!free(&format!("mcp__exec__{tool}")), "{tool}");
        }
        // The harness's own tools are its own to decide; another server's tools and an unknown tool are asked for.
        for tool in [
            "Read",
            "mcp__other__Read",
            "mcp__orch__Read",
            "mcp__exec__Fetch",
            "mcp__exec",
        ] {
            assert!(!free(tool), "{tool}");
        }
    }

    #[test]
    fn native_mcp_elicitation_uses_the_existing_human_form_and_its_original_control_identity() {
        let ask = elicitation();
        let turn = new_id();
        let approval = ask.approval(turn, &ctx());
        assert_eq!(ask.kind(), HarnessRequestKind::McpElicitation);
        assert_eq!(approval.turn_id, turn);
        assert_eq!(approval.request_ref, "elicitation-1");
        assert!(approval.request.options.is_empty());
        let HarnessRequestDetail::McpElicitation {
            server,
            message,
            schema,
            ..
        } = approval.request.detail
        else {
            panic!("the native form stays a content approval");
        };
        assert_eq!(server, "issues");
        assert_eq!(message, "Choose a project");
        assert_eq!(schema, ask.input["requested_schema"]);
        let decision: ApprovalDecision =
            serde_json::from_value(json!({"action":"accept","content":{"project":"two"}})).unwrap();
        assert_eq!(
            ask.answer(&decision).unwrap(),
            json!({"action":"accept","content":{"project":"two"}})
        );
        let wrong: ApprovalDecision =
            serde_json::from_value(json!({"option_id":"allow_once"})).unwrap();
        assert!(
            ask.answer(&wrong).is_err(),
            "a tool allowance cannot fabricate a form answer"
        );
    }
    #[test]
    fn declined_cancelled_and_withdrawn_elicitations_use_content_protocol_responses() {
        let ask = elicitation();
        for action in ["decline", "cancel"] {
            let decision: ApprovalDecision =
                serde_json::from_value(json!({"action":action})).unwrap();
            assert_eq!(ask.answer(&decision).unwrap(), json!({"action":action}));
        }
        assert_eq!(ask.refusal("the turn ended"), json!({"action":"cancel"}));
        assert!(!matches!(
            ask.kind(),
            HarnessRequestKind::Command | HarnessRequestKind::Permissions
        ));
    }
    #[test]
    fn a_url_elicitation_keeps_the_native_url_and_never_invents_form_content() {
        let ask=PermissionAsk::from_frame(&Frame::from_value(json!({"type":"control_request","request_id":"url-1","request":{"subtype":"elicitation","mcp_server_name":"accounts","mode":"url","message":"Sign in at this address","url":"https://example.invalid/consent","elicitation_id":"native-url-1"}}))).unwrap();
        let approval = ask.approval(new_id(), &ctx());
        let HarnessRequestDetail::McpElicitation { message, .. } = approval.request.detail else {
            panic!("an elicitation approval");
        };
        assert!(message.contains("https://example.invalid/consent"));
        let decision: ApprovalDecision =
            serde_json::from_value(json!({"action":"accept","content":{}})).unwrap();
        assert_eq!(ask.answer(&decision).unwrap(), json!({"action":"accept"}));
    }

    #[test]
    fn a_proposed_plan_is_a_plan_to_proceed_with_or_to_keep_planning_in_the_persons_words() {
        let plan = ask(
            EXIT_PLAN_TOOL,
            json!({ "plan": "1. Read the handler\n2. Fix the redirect" }),
        );
        assert_eq!(plan.kind(), HarnessRequestKind::Plan);
        let approval = plan.approval(new_id(), &ctx());
        assert_eq!(approval.title, "The agent proposes a plan");
        assert_eq!(
            approval.request.detail,
            HarnessRequestDetail::Plan {
                plan: "1. Read the handler\n2. Fix the redirect".into()
            }
        );
        assert_eq!(
            approval
                .request
                .options
                .iter()
                .map(|option| option.id.as_str())
                .collect::<Vec<_>>(),
            [OPTION_PROCEED, OPTION_KEEP_PLANNING]
        );
        let proceed = plan
            .answer(&ApprovalDecision::Option {
                option_id: OPTION_PROCEED.into(),
                note: None,
            })
            .unwrap();
        assert_eq!(proceed["behavior"], "allow");
        let keep = plan
            .answer(&ApprovalDecision::Option {
                option_id: OPTION_KEEP_PLANNING.into(),
                note: Some("Split the second step".into()),
            })
            .unwrap();
        assert_eq!(
            keep,
            json!({ "behavior": "deny", "message": "Split the second step" })
        );
        let bare = plan
            .answer(&ApprovalDecision::Option {
                option_id: OPTION_KEEP_PLANNING.into(),
                note: None,
            })
            .unwrap();
        assert_eq!(bare["message"], DEFAULT_KEEP_PLANNING);
    }

    #[test]
    fn the_approval_mode_of_orch_is_always_a_permission_mode_of_the_harness() {
        assert_eq!(permission_mode(ApprovalMode::Ask), "default");
        assert_eq!(permission_mode(ApprovalMode::OnRequest), "acceptEdits");
        assert_eq!(permission_mode(ApprovalMode::Auto), "auto");
        assert_eq!(permission_mode(ApprovalMode::Bypass), "bypassPermissions");
    }

    #[test]
    fn the_sandbox_is_a_hard_requirement_in_workspace_mode_and_absent_in_open_mode() {
        let here = SandboxSupport::declared();
        let ask_each = sandbox_settings(ApprovalMode::Ask, SandboxMode::Workspace, &here).unwrap();
        assert_eq!(ask_each["sandbox"]["enabled"], true);
        assert_eq!(ask_each["sandbox"]["failIfUnavailable"], true);
        assert_eq!(ask_each["sandbox"]["allowUnsandboxedCommands"], false);
        assert_eq!(ask_each["sandbox"]["autoAllowBashIfSandboxed"], false);
        assert!(
            ask_each["sandbox"]
                .get("enableWeakerNestedSandbox")
                .is_none()
        );
        let on_request =
            sandbox_settings(ApprovalMode::OnRequest, SandboxMode::Workspace, &here).unwrap();
        assert_eq!(on_request["sandbox"]["autoAllowBashIfSandboxed"], true);
        assert!(sandbox_settings(ApprovalMode::Bypass, SandboxMode::Open, &here).is_none());
    }

    #[test]
    fn the_settings_written_follow_what_the_sandbox_does_where_the_harness_runs() {
        // Where only the weaker nested sandbox starts (a container that keeps its /proc), that one is asked for,
        // still as a hard requirement.
        let nested = SandboxSupport {
            workspace: true,
            weaker_nested: true,
            reason: None,
        };
        let written =
            sandbox_settings(ApprovalMode::OnRequest, SandboxMode::Workspace, &nested).unwrap();
        assert_eq!(written["sandbox"]["enableWeakerNestedSandbox"], true);
        assert_eq!(written["sandbox"]["failIfUnavailable"], true);
        // Where it cannot start, the program declares Open alone, so that no turn asks for Workspace; Open writes
        // no sandbox at all.
        let none = SandboxSupport {
            workspace: false,
            weaker_nested: false,
            reason: Some(
                "Claude Code's sandbox needs bubblewrap (bwrap) and socat, which are not installed on this machine."
                    .into(),
            ),
        };
        assert_eq!(none.modes(), [SandboxMode::Open]);
        assert!(sandbox_settings(ApprovalMode::OnRequest, SandboxMode::Open, &none).is_none());
        let declared = crate::descriptor::descriptor_where("2.1.322", false, &none);
        assert_eq!(declared.sandbox_modes, [SandboxMode::Open]);
        assert_eq!(declared.sandbox_reason, none.reason);
        assert_eq!(declared.check(), Ok(()));
        let full = crate::descriptor::descriptor_where("2.1.322", false, &nested);
        assert_eq!(
            full.sandbox_modes,
            [SandboxMode::Workspace, SandboxMode::Open]
        );
        assert!(full.sandbox_reason.is_none());
    }

    #[test]
    fn a_request_for_a_command_is_an_approval_of_that_command_that_can_be_allowed_once_or_denied() {
        let ask = ask(
            "Bash",
            json!({ "command": "mkdir -p out && echo hi > out/x", "description": "Say hello" }),
        );
        let turn = new_id();
        let approval = ask.approval(turn, &ctx());
        assert_eq!(
            (approval.turn_id, approval.request_ref.as_str()),
            (turn, "req-1")
        );
        assert_eq!(approval.title, "Run mkdir -p out && echo hi > out/x");
        assert_eq!(approval.request.request_kind, HarnessRequestKind::Command);
        assert_eq!(
            approval.request.first_allowing().map(|o| o.id.as_str()),
            Some(OPTION_ALLOW_ONCE)
        );
        let HarnessRequestDetail::Command {
            command,
            cwd,
            reason,
        } = &approval.request.detail
        else {
            panic!("a command");
        };
        assert_eq!(
            (command.as_str(), cwd.as_str()),
            ("mkdir -p out && echo hi > out/x", "/workspace/web")
        );
        assert_eq!(reason.as_deref(), Some("Say hello"));
    }

    fn suggested(tool: &str, input: Json, suggestions: Json) -> PermissionAsk {
        PermissionAsk::from_frame(&Frame::from_value(json!({
            "type": "control_request", "request_id": "req-2",
            "request": { "subtype": "can_use_tool", "tool_name": tool, "input": input,
                         "tool_use_id": "toolu_2", "permission_suggestions": suggestions }
        })))
        .unwrap()
    }

    fn find_rule() -> Json {
        json!([{ "type": "addRules", "rules": [{ "toolName": "Bash", "ruleContent": "find:*" }],
                 "behavior": "allow", "destination": "localSettings" }])
    }

    fn ids(approval: &ApprovalRequested) -> Vec<&str> {
        approval
            .request
            .options
            .iter()
            .map(|option| option.id.as_str())
            .collect()
    }

    #[test]
    fn the_harness_own_dont_ask_again_becomes_a_rule_this_thread_keeps_for_commands_that_begin_so()
    {
        let ask = suggested(
            "Bash",
            json!({ "command": "find . -name '*.rs' -type f" }),
            find_rule(),
        );
        let approval = ask.approval(new_id(), &ctx());
        assert_eq!(
            ids(&approval),
            [OPTION_ALLOW_ONCE, OPTION_ALLOW_THREAD, OPTION_DENY]
        );
        let thread = &approval.request.options[1];
        assert_eq!(
            (thread.style, thread.scope),
            (OptionStyle::Allow, Some(OptionScope::Thread))
        );
        assert_eq!(thread.rule, Some(parts_rule(&[&["find"]])));
        // Choosing it allows this command; the rule is Orch's to keep, never written into the harness's settings.
        let allowed = ask
            .answer(&ApprovalDecision::Option {
                option_id: OPTION_ALLOW_THREAD.into(),
                note: None,
            })
            .unwrap();
        assert_eq!(
            allowed,
            json!({ "behavior": "allow", "updatedInput": ask.input })
        );
        assert!(allowed.get("updatedPermissions").is_none());
        // A later find offers the very same rule, which then answers it.
        let later = suggested(
            "Bash",
            json!({ "command": "find src -type d" }),
            find_rule(),
        );
        assert_eq!(
            later.approval(new_id(), &ctx()).request.options[1].rule,
            thread.rule
        );
    }

    fn parts_rule(prefixes: &[&[&str]]) -> ApprovalMatcher {
        ApprovalMatcher::CommandParts {
            prefixes: prefixes
                .iter()
                .map(|prefix| prefix.iter().map(|word| (*word).to_owned()).collect())
                .collect(),
            cwd: "/workspace/web".into(),
        }
    }

    fn rule_of(command: &str, suggestions: Json) -> Option<ApprovalMatcher> {
        suggested("Bash", json!({ "command": command }), suggestions)
            .approval(new_id(), &ctx())
            .request
            .options
            .into_iter()
            .find_map(|option| option.rule)
    }

    #[test]
    fn a_command_of_simple_parts_is_kept_as_the_prefixes_of_its_parts() {
        // The real commands of a long turn: each is asked once, and the next with another file is the same rule.
        let node = json!([{ "type": "addRules", "behavior": "allow", "destination": "session",
            "rules": [{ "toolName": "Bash", "ruleContent": "node --test:*" }] }]);
        let first = rule_of(
            "cd /work/env1/walk-demo && node --test test/slugify.test.js 2>&1 | tail -20",
            node.clone(),
        );
        assert_eq!(
            first,
            Some(parts_rule(&[&["cd"], &["node", "--test"], &["tail"]]))
        );
        assert_eq!(
            rule_of(
                "cd /work/env1/walk-demo && node --test test/wordcount.test.js 2>&1 | tail -5",
                node
            ),
            first
        );
        assert_eq!(
            rule_of(
                "cd /work/env1/walk-demo && npm test 2>&1 | tail -15; echo ---; cat package.json",
                json!([])
            ),
            Some(parts_rule(&[
                &["cat"],
                &["cd"],
                &["echo"],
                &["npm", "test"],
                &["tail"]
            ]))
        );
        assert_eq!(
            rule_of("sed -i 's#a#b#' package.json", json!([])),
            Some(parts_rule(&[&["sed"]]))
        );
        // No suggestion at all: the first word.
        assert_eq!(
            rule_of("find . -type f", json!([])),
            Some(parts_rule(&[&["find"]]))
        );
    }

    #[test]
    fn a_suggestion_serves_the_part_it_begins_and_others_do_not_change_the_rest() {
        let several = json!([{ "type": "addRules", "behavior": "allow", "destination": "session",
            "rules": [{ "toolName": "Bash", "ruleContent": "git status:*" },
                      { "toolName": "Bash", "ruleContent": "git log:*" },
                      { "toolName": "Bash", "ruleContent": "cd /x" }] }]);
        assert_eq!(
            rule_of("git status && git log -3 | head", several),
            Some(parts_rule(&[
                &["git", "log"],
                &["git", "status"],
                &["head"]
            ]))
        );
        assert_eq!(
            rule_of(
                "npm run test -- --watch=false",
                json!([{ "type": "addRules", "behavior": "allow", "destination": "localSettings",
                         "rules": [{ "toolName": "Bash", "ruleContent": "npm run test *" }] }])
            ),
            Some(parts_rule(&[&["npm", "run", "test"]]))
        );
    }

    #[test]
    fn a_command_with_a_heredoc_a_file_redirection_or_an_expansion_is_kept_only_exactly() {
        for command in [
            "cat > src/csvjoin.js <<'EOF'\nline\nEOF",
            "find . > list.txt",
            "find \"$HOME\" -type f",
            "find . -name $(pwd)",
            "(cd x && make)",
            "FIND=1 find .",
            "find *.rs",
        ] {
            assert_eq!(
                rule_of(command, find_rule()),
                Some(ApprovalMatcher::CommandExact {
                    command: command.into(),
                    cwd: "/workspace/web".into()
                }),
                "{command}"
            );
        }
        assert_eq!(rule_of("  ", json!([])), None);
    }

    #[test]
    fn a_page_fetch_may_be_kept_for_its_host_and_a_refusal_carries_the_persons_words() {
        let fetch = ask(
            "WebFetch",
            json!({ "url": "https://Example.com/docs?q=1", "prompt": "What is its title?" }),
        );
        let approval = fetch.approval(new_id(), &ctx());
        assert_eq!(
            approval.request.options[1].rule,
            Some(ApprovalMatcher::Host {
                host: "example.com".into(),
                protocol: "https".into(),
                port: 443
            })
        );
        assert!(
            ask("WebFetch", json!({ "url": "https://user@example.com/" }))
                .approval(new_id(), &ctx())
                .request
                .options
                .iter()
                .all(|option| option.rule.is_none())
        );
        // A change of files inside the thread's folder may be kept for the folder; every refusal takes the person's
        // words for the agent.
        let edit = ask(
            "Edit",
            json!({ "file_path": "/workspace/web/a.txt", "old_string": "one", "new_string": "two" }),
        );
        let approval = edit.approval(new_id(), &ctx());
        assert_eq!(
            ids(&approval),
            [OPTION_ALLOW_ONCE, OPTION_ALLOW_THREAD, OPTION_DENY]
        );
        assert_eq!(
            approval.request.options[1].rule,
            Some(ApprovalMatcher::FileChanges {
                root: "/workspace/web".into()
            })
        );
        assert!(approval.request.options[2].note && !approval.request.options[0].note);
        for (tool, input) in [
            (
                "Write",
                json!({ "file_path": "/workspace/web/src/new.js", "content": "x" }),
            ),
            (
                "NotebookEdit",
                json!({ "notebook_path": "/workspace/web/n.ipynb", "new_source": "x" }),
            ),
        ] {
            let asked = ask(tool, input).approval(new_id(), &ctx());
            assert_eq!(
                asked.request.options[1].rule,
                Some(ApprovalMatcher::FileChanges {
                    root: "/workspace/web".into()
                }),
                "{tool}"
            );
        }
        // Outside the folder: once only, as before.
        let outside = ask(
            "Write",
            json!({ "file_path": "/workspace/other/a.txt", "content": "x" }),
        )
        .approval(new_id(), &ctx());
        assert_eq!(ids(&outside), [OPTION_ALLOW_ONCE, OPTION_DENY]);
        assert_eq!(
            edit.answer(&ApprovalDecision::Option {
                option_id: OPTION_DENY.into(),
                note: Some("Edit b.txt instead".into()),
            })
            .unwrap(),
            json!({ "behavior": "deny", "message": "Edit b.txt instead" })
        );
    }

    #[test]
    fn a_request_to_change_a_file_shows_the_change() {
        let ask = ask(
            "Edit",
            json!({ "file_path": "/workspace/web/a.txt", "old_string": "one", "new_string": "two" }),
        );
        let approval = ask.approval(new_id(), &ctx());
        assert_eq!(
            approval.request.request_kind,
            HarnessRequestKind::FileChange
        );
        let HarnessRequestDetail::FileChange { changes, .. } = &approval.request.detail else {
            panic!("a change");
        };
        assert_eq!(
            (changes[0].path.as_str(), changes[0].change),
            ("a.txt", FileChangeKind::Modify)
        );
        assert_eq!((changes[0].added, changes[0].removed), (1, 1));
    }

    #[test]
    fn a_request_for_anything_else_asks_for_the_permission_to_use_the_tool() {
        let ask = ask("mcp__github__create_issue", json!({ "title": "x" }));
        let approval = ask.approval(new_id(), &ctx());
        assert_eq!(
            approval.request.request_kind,
            HarnessRequestKind::Permissions
        );
        assert_eq!(approval.title, "Use mcp__github__create_issue");
    }

    #[test]
    fn allowing_gives_the_tool_its_input_and_denying_gives_the_agent_the_reason() {
        let ask = ask("Bash", json!({ "command": "ls" }));
        let allowed = ask
            .answer(&ApprovalDecision::Option {
                option_id: OPTION_ALLOW_ONCE.into(),
                note: None,
            })
            .unwrap();
        assert_eq!(
            allowed,
            json!({ "behavior": "allow", "updatedInput": { "command": "ls" } })
        );
        let denied = ask
            .answer(&ApprovalDecision::Option {
                option_id: OPTION_DENY.into(),
                note: Some("not now".into()),
            })
            .unwrap();
        assert_eq!(denied, json!({ "behavior": "deny", "message": "not now" }));
        let silent = ask
            .answer(&ApprovalDecision::Option {
                option_id: OPTION_DENY.into(),
                note: None,
            })
            .unwrap();
        assert_eq!(silent["message"], DEFAULT_REFUSAL);
        assert!(matches!(
            ask.answer(&ApprovalDecision::Option {
                option_id: "always".into(),
                note: None
            }),
            Err(AdapterError::NotFound(_))
        ));
    }

    #[test]
    fn a_question_is_put_to_the_person_and_the_answers_go_back_in_the_input_of_the_tool() {
        let input = json!({ "questions": [
            { "question": "Which database?", "header": "DB", "multiSelect": false,
              "options": [{ "label": "Postgres", "description": "default" }, { "label": "SQLite", "description": "small" }] },
            { "question": "Which features?", "header": "Features", "multiSelect": true, "options": [] }
        ] });
        let ask = ask("AskUserQuestion", input.clone());
        let approval = ask.approval(new_id(), &ctx());
        assert_eq!(approval.request.request_kind, HarnessRequestKind::UserInput);
        assert!(approval.request.options.is_empty());
        let HarnessRequestDetail::UserInput { questions, .. } = &approval.request.detail else {
            panic!("questions");
        };
        assert_eq!(questions[0].id, "q1");
        assert_eq!(questions[0].options.as_ref().unwrap()[1].label, "SQLite");
        assert!(questions[1].multiple && questions[1].allow_other);
        let answers = BTreeMap::from([
            ("q1".to_owned(), vec!["Postgres".to_owned()]),
            ("q2".to_owned(), vec!["a".to_owned(), "b".to_owned()]),
        ]);
        let answer = ask
            .answer(&ApprovalDecision::Answers {
                answers,
                note: None,
            })
            .unwrap();
        assert_eq!(answer["behavior"], "allow");
        assert_eq!(
            answer["updatedInput"]["answers"]["Which database?"],
            "Postgres"
        );
        assert_eq!(answer["updatedInput"]["answers"]["Which features?"], "a, b");
        assert_eq!(
            answer["updatedInput"]["questions"], input["questions"],
            "the questions stay"
        );
    }

    #[test]
    fn a_control_request_that_is_not_a_permission_is_not_an_ask() {
        let frame = Frame::from_value(json!({
            "type": "control_request", "request_id": "r", "request": { "subtype": "hook_callback" }
        }));
        assert!(PermissionAsk::from_frame(&frame).is_none());
    }
}
