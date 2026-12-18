//! The commands Claude Code lists in the first frame of its stream, reported to the thread when a session opens and
//! whenever a later opening lists other commands. The program writes that frame for every process and again for
//! every input, so the same list comes many times; the thread keeps the last one and needs it once.
use super::*;
use orch_agent_contract::events::{
    PROGRAM_COMMANDS_DEFAULT_LIMIT, ProgramCommand, ProgramCommandKind, ProgramCommands,
};

/// The longest name or description kept, in characters: a command's name and one line about it.
const NAME_CHARS: usize = 80;
const DESCRIPTION_CHARS: usize = 200;

/// The names a frame lists under `key`, as the program wrote them.
fn names<'a>(frame: &'a Frame, key: &str) -> impl Iterator<Item = &'a str> {
    frame
        .get(key)
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            entry
                .as_str()
                .or_else(|| entry.get("name").and_then(Json::as_str))
        })
        .map(|name| name.trim().trim_start_matches('/'))
        .filter(|name| !name.is_empty())
}

/// What an `init` frame says of the program's commands: `slash_commands` names them, `skills` names those of them
/// that are skills. The program's internal commands (written with two leading underscores) are not for a person, and
/// the ones it lists under `terminal_slash_commands` need its own terminal, which a session held here does not have.
pub(super) fn from_init(frame: &Frame) -> Option<ProgramCommands> {
    frame.get("slash_commands")?;
    let skills: HashSet<&str> = names(frame, "skills").collect();
    let terminal: HashSet<&str> = names(frame, "terminal_slash_commands").collect();
    let mut seen = HashSet::new();
    let all: Vec<&str> = names(frame, "slash_commands")
        .filter(|name| !name.starts_with("__") && !terminal.contains(name) && seen.insert(*name))
        .collect();
    let commands = all
        .iter()
        .take(PROGRAM_COMMANDS_DEFAULT_LIMIT)
        .map(|name| ProgramCommand {
            name: format!("/{}", name.chars().take(NAME_CHARS).collect::<String>()),
            description: describe(frame, name),
            kind: skills.contains(name).then_some(ProgramCommandKind::Skill),
        })
        .collect();
    Some(ProgramCommands {
        program: "Claude Code".into(),
        commands,
        total: u32::try_from(all.len()).unwrap_or(u32::MAX),
    })
}

/// One line about a command where the frame gives one: a member `description` of an entry of `slash_commands`.
fn describe(frame: &Frame, name: &str) -> Option<String> {
    let entry = frame
        .get("slash_commands")
        .and_then(Json::as_array)?
        .iter()
        .find(|entry| {
            entry
                .get("name")
                .and_then(Json::as_str)
                .map(|n| n.trim_start_matches('/'))
                == Some(name)
        })?;
    let line = entry
        .get("description")
        .and_then(Json::as_str)?
        .lines()
        .next()?
        .trim();
    (!line.is_empty()).then(|| line.chars().take(DESCRIPTION_CHARS).collect())
}

impl EventMapper {
    /// A main session's opening names the commands its program runs; the list it named last is not named again.
    pub(super) fn observe_program_commands(&mut self, frame: &Frame, out: &mut Vec<SessionEvent>) {
        if let Some(commands) = from_init(frame)
            && self.told_commands.as_ref() != Some(&commands)
        {
            self.told_commands = Some(commands.clone());
            out.push(SessionEvent::ProgramCommands(commands));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_opening_names_the_commands_skills_marked_and_internal_ones_left_out() {
        let frame = Frame::from_value(json!({"type":"system","subtype":"init",
            "slash_commands":["compact","review","__remote-workflow","compact",{"name":"/deploy","description":"Ship it\nmore"}],
            "skills":["review"]}));
        let listed = from_init(&frame).unwrap();
        let named: Vec<_> = listed.commands.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(named, ["/compact", "/review", "/deploy"]);
        assert_eq!(listed.total, 3);
        assert_eq!(listed.commands[1].kind, Some(ProgramCommandKind::Skill));
        assert_eq!(listed.commands[0].kind, None);
        assert_eq!(listed.commands[2].description.as_deref(), Some("Ship it"));
    }

    #[test]
    fn the_commands_that_need_the_programs_own_terminal_are_left_out() {
        let frame = Frame::from_value(json!({"type":"system","subtype":"init",
            "slash_commands":["compact","doctor","color","focus","reload-plugins","review"],
            "skills":["doctor","review"],
            "terminal_slash_commands":["doctor","color","focus","reload-plugins"]}));
        let listed = from_init(&frame).unwrap();
        let named: Vec<_> = listed.commands.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(named, ["/compact", "/review"]);
        assert_eq!(listed.total, 2);
    }

    #[test]
    fn a_long_list_is_cut_with_its_count_said_and_a_frame_without_a_list_reports_nothing() {
        let many: Vec<String> = (0..PROGRAM_COMMANDS_DEFAULT_LIMIT + 20)
            .map(|n| format!("c{n}"))
            .collect();
        let listed = from_init(&Frame::from_value(json!({"slash_commands":many}))).unwrap();
        assert_eq!(listed.commands.len(), PROGRAM_COMMANDS_DEFAULT_LIMIT);
        assert_eq!(listed.total as usize, PROGRAM_COMMANDS_DEFAULT_LIMIT + 20);
        assert!(from_init(&Frame::from_value(json!({"subtype":"init"}))).is_none());
    }

    #[test]
    fn an_opening_that_lists_the_same_commands_reports_nothing_and_a_changed_list_is_reported() {
        let mut mapper = EventMapper::new(
            MapperSettings {
                directory: "/workspace/web".into(),
                cwd: "/workspace/web".into(),
                raw_events: false,
            },
            Arc::new(orch_types::ManualClock::new(
                "2026-10-11T10:00:00Z".parse().unwrap(),
            )),
        );
        let opening = |commands: Json| {
            Frame::from_value(json!({"type":"system","subtype":"init","slash_commands":commands}))
        };
        let reported = |mapper: &mut EventMapper, frame: &Frame| {
            let mut out = Vec::new();
            mapper.observe_program_commands(frame, &mut out);
            out.into_iter()
                .filter_map(|event| match event {
                    SessionEvent::ProgramCommands(listed) => Some(listed.total),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let first = opening(json!(["compact", "review"]));
        assert_eq!(reported(&mut mapper, &first), [2]);
        // The next process of the session, and the next input of a process that is kept, open with the same frame.
        assert_eq!(reported(&mut mapper, &first), Vec::<u32>::new());
        assert_eq!(
            reported(&mut mapper, &opening(json!(["compact", "review", "ship"]))),
            [3]
        );
        assert_eq!(reported(&mut mapper, &first), [2]);
    }
}
