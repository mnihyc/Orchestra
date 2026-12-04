//! What a rule for a thread is made of, for every agent program alike.
//!
//! An adapter says what a request's parts are; the engine compares lists of words and interprets nothing. A command
//! made only of simple commands joined by `&&`, `||`, `;` or `|`, with plain redirections of the standard streams, is
//! split into its parts, and a part is known by the words it begins with. A command that is anything else (a
//! subshell, a substitution, a heredoc, a redirection to a file, a pattern that could expand to a program, an
//! assignment before the command) is allowed exactly as written. A change of files is known by the folder it is in.

use std::collections::BTreeSet;

use crate::events::ApprovalMatcher;

/// The programs whose second word, where it is a bare word, names what the command does: `git status`,
/// `npm test`, `cargo build`. For any other program the first word is the whole prefix.
pub const SUBCOMMAND_PROGRAMS: [&str; 12] = [
    "git", "npm", "pnpm", "yarn", "npx", "cargo", "go", "docker", "kubectl", "pip", "uv", "make",
];

/// The redirections of the standard streams a command may carry without being exact: each is one word, and it is
/// left out of the part it stands in.
const PLAIN_REDIRECTIONS: [&str; 8] = [
    "2>&1",
    "1>&2",
    ">&2",
    ">/dev/null",
    "1>/dev/null",
    "2>/dev/null",
    "&>/dev/null",
    "</dev/null",
];

/// The words of a prefix a program suggests (`git status`, `node --test`): one simple command, nothing else.
#[must_use]
pub fn prefix_words(text: &str) -> Option<Vec<String>> {
    let mut parts = split_parts(text)?;
    (parts.len() == 1).then(|| parts.remove(0))
}

/// The parts of a command made only of simple commands, each as its words; `None` for any other command.
#[must_use]
pub fn split_parts(command: &str) -> Option<Vec<Vec<String>>> {
    let mut parts: Vec<Vec<String>> = Vec::new();
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut redirect = false;
    let mut quote: Option<char> = None;
    let mut after_semicolon = false;
    let mut chars = command.trim().chars().peekable();

    // Ends the word being read: a redirection is dropped where it is a plain one and refuses the command otherwise.
    macro_rules! end_word {
        () => {
            end_word(&mut word, &mut in_word, &mut redirect, &mut words)?
        };
    }
    // Ends the part before an operator: an empty part is no command.
    macro_rules! end_part {
        () => {
            end_word!();
            if words.is_empty() {
                return None;
            }
            parts.push(std::mem::take(&mut words));
        };
    }

    while let Some(character) = chars.next() {
        if let Some(open) = quote {
            if character == open {
                quote = None;
            } else if open == '"' && matches!(character, '$' | '`' | '\\') {
                return None;
            } else {
                word.push(character);
            }
            continue;
        }
        if !matches!(character, ' ' | '\t') {
            after_semicolon = false;
        }
        match character {
            '\'' | '"' => {
                quote = Some(character);
                in_word = true;
            }
            ' ' | '\t' => end_word!(),
            '&' => {
                if in_word && (word.ends_with('>') || word.ends_with('<')) {
                    word.push('&');
                } else if !in_word && chars.peek() == Some(&'>') {
                    word.push('&');
                    in_word = true;
                } else if chars.peek() == Some(&'&') {
                    chars.next();
                    end_part!();
                } else {
                    // A command left to run in the background.
                    return None;
                }
            }
            '|' => {
                if chars.peek() == Some(&'|') {
                    chars.next();
                }
                end_part!();
            }
            ';' => {
                end_part!();
                after_semicolon = true;
            }
            '>' | '<' => {
                word.push(character);
                in_word = true;
                redirect = true;
            }
            '(' | ')' | '{' | '}' | '$' | '`' | '\\' | '\n' | '\r' | '#' | '*' | '?' | '['
            | ']' | '~' | '!' => return None,
            _ => {
                word.push(character);
                in_word = true;
            }
        }
    }
    if quote.is_some() {
        return None;
    }
    end_word!();
    if !words.is_empty() {
        parts.push(words);
    } else if parts.is_empty() || !after_semicolon {
        return None;
    }
    // A first word that assigns a variable, or is empty, is not the command it runs.
    parts
        .iter()
        .all(|part| {
            part.first()
                .is_some_and(|first| !first.is_empty() && !first.contains('='))
        })
        .then_some(parts)
}

/// Ends the word being read into `words`: a redirection is dropped where it is a plain one and refuses the command
/// otherwise.
fn end_word(
    word: &mut String,
    in_word: &mut bool,
    redirect: &mut bool,
    words: &mut Vec<String>,
) -> Option<()> {
    if std::mem::take(in_word) {
        let finished = std::mem::take(word);
        if std::mem::take(redirect) {
            if !PLAIN_REDIRECTIONS.contains(&finished.as_str()) {
                return None;
            }
        } else {
            words.push(finished);
        }
    }
    Some(())
}

/// Whether a word names what a command does: no flag, path, file name or assignment.
fn bare(word: &str) -> bool {
    !word.is_empty() && !word.starts_with('-') && !word.contains(['/', '.', '='])
}

/// The words a part begins with in a rule: the longest of the program's own suggestions that the part begins with,
/// otherwise its first word, and its second too where the first is a program of sub-commands and the second is bare.
fn prefix_of(part: &[String], suggested: &[Vec<String>]) -> Vec<String> {
    if let Some(best) = suggested
        .iter()
        .filter(|prefix| !prefix.is_empty() && part.starts_with(prefix))
        .max_by_key(|prefix| prefix.len())
    {
        return best.clone();
    }
    let mut prefix = vec![part[0].clone()];
    if SUBCOMMAND_PROGRAMS.contains(&part[0].as_str())
        && let Some(second) = part.get(1)
        && bare(second)
    {
        prefix.push(second.clone());
    }
    prefix
}

/// What a person allows by "Allow for this thread" on a command: the prefixes of its parts where it is made only of
/// simple commands, otherwise exactly the command. `suggested` holds the prefixes the program itself suggested, each
/// one to be used for the part it begins.
#[must_use]
pub fn command_matcher(
    command: &str,
    cwd: &str,
    suggested: &[Vec<String>],
) -> Option<ApprovalMatcher> {
    let command = command.trim();
    if command.is_empty() {
        return None;
    }
    let cwd = cwd.to_owned();
    if let Some(parts) = split_parts(command) {
        let prefixes: BTreeSet<Vec<String>> = parts
            .iter()
            .map(|part| prefix_of(part, suggested))
            .collect();
        return Some(ApprovalMatcher::CommandParts {
            prefixes: prefixes.into_iter().collect(),
            cwd,
        });
    }
    Some(ApprovalMatcher::CommandExact {
        command: command.to_owned(),
        cwd,
    })
}

/// What a person allows by "Allow for this thread" on changes of files: every file in the thread's folder `root`;
/// none where a file is outside it, or where a path cannot be told to be inside.
#[must_use]
pub fn file_changes_matcher<'a>(
    root: &str,
    paths: impl IntoIterator<Item = &'a str>,
) -> Option<ApprovalMatcher> {
    let root = root.trim_end_matches('/');
    if !root.starts_with('/') || root.is_empty() || root.split('/').any(|part| part == "..") {
        return None;
    }
    let mut any = false;
    for path in paths {
        any = true;
        if path.is_empty() || path.split('/').any(|part| part == "..") {
            return None;
        }
        let inside = if path.starts_with('/') {
            path.strip_prefix(root)
                .is_some_and(|rest| rest.starts_with('/'))
        } else {
            true
        };
        if !inside {
            return None;
        }
    }
    any.then(|| ApprovalMatcher::FileChanges {
        root: root.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        reason = "a test fails by panicking"
    )]

    use super::*;

    fn words(list: &[&str]) -> Vec<String> {
        list.iter().map(|word| (*word).to_owned()).collect()
    }

    fn parts(command: &str) -> Vec<Vec<String>> {
        let ApprovalMatcher::CommandParts { prefixes, .. } =
            command_matcher(command, "/work", &[]).unwrap()
        else {
            panic!("{command} is exact");
        };
        prefixes
    }

    fn exact(command: &str) -> bool {
        matches!(
            command_matcher(command, "/work", &[]),
            Some(ApprovalMatcher::CommandExact { .. })
        )
    }

    #[test]
    fn a_compound_command_of_the_walk_is_the_prefixes_of_its_parts() {
        let suggested = [words(&["node", "--test"])];
        let found = command_matcher(
            "cd /work/env1/walk-demo && node --test test/slugify.test.js 2>&1 | tail -20",
            "/work/env1/walk-demo",
            &suggested,
        )
        .unwrap();
        assert_eq!(
            found,
            ApprovalMatcher::CommandParts {
                prefixes: vec![words(&["cd"]), words(&["node", "--test"]), words(&["tail"])],
                cwd: "/work/env1/walk-demo".to_owned(),
            }
        );
        // Another file of the same suite is the same set.
        assert_eq!(
            command_matcher(
                "cd /work/env1/walk-demo && node --test test/wordcount.test.js 2>&1 | tail -5",
                "/work/env1/walk-demo",
                &suggested,
            )
            .unwrap(),
            found
        );
    }

    #[test]
    fn the_second_command_of_the_walk_has_four_parts_and_a_sub_command() {
        assert_eq!(
            parts(
                "cd /work/env1/walk-demo && npm test 2>&1 | tail -15; echo ---; cat package.json"
            ),
            vec![
                words(&["cat"]),
                words(&["cd"]),
                words(&["echo"]),
                words(&["npm", "test"]),
                words(&["tail"]),
            ]
        );
    }

    #[test]
    fn a_heredoc_and_a_redirection_to_a_file_stay_exact() {
        assert!(exact("cat > src/csvjoin.js <<'EOF'\nline\nEOF"));
        assert!(exact("cat > src/csvjoin.js <<'EOF'"));
        assert!(exact("echo hi > out.txt"));
        assert!(exact("echo hi >> out.txt"));
        assert!(exact("cat < in.txt"));
    }

    #[test]
    fn a_stream_redirection_is_left_out_of_its_part() {
        assert_eq!(parts("make 2>/dev/null"), vec![words(&["make"])]);
        assert_eq!(parts("make >/dev/null 2>&1"), vec![words(&["make"])]);
        assert_eq!(parts("make &>/dev/null"), vec![words(&["make"])]);
        assert_eq!(parts("ls </dev/null"), vec![words(&["ls"])]);
        assert!(exact("make 2> log"));
        assert!(exact("make &> log"));
    }

    #[test]
    fn sed_with_an_in_place_script_is_one_part_sed() {
        assert_eq!(parts("sed -i 's#a#b#' package.json"), vec![words(&["sed"])]);
    }

    #[test]
    fn anything_that_is_not_simple_is_exact() {
        for command in [
            "(cd x && make)",
            "echo $(pwd)",
            "echo `pwd`",
            "echo \"$HOME\"",
            "FOO=1 make",
            "ls *.js",
            "ls ?",
            "ls [a]",
            "echo ~",
            "echo hi &",
            "make &",
            "echo a\necho b",
            "echo \\n",
            "echo 'unclosed",
            "make && ",
            "&& make",
            "make ;; ls",
            "ls # comment",
            "echo {a,b}",
            "git status | & ls",
            "''",
        ] {
            assert!(exact(command), "{command:?} must stay exact");
        }
    }

    #[test]
    fn a_trailing_semicolon_is_no_extra_part_and_quoted_operators_are_words() {
        assert_eq!(parts("make;"), vec![words(&["make"])]);
        assert_eq!(parts("echo 'a && b; c | d'"), vec![words(&["echo"])]);
        assert_eq!(parts("echo \">\" x"), vec![words(&["echo"])]);
        assert_eq!(parts("a || b"), vec![words(&["a"]), words(&["b"])]);
        assert_eq!(parts("a|b"), vec![words(&["a"]), words(&["b"])]);
        assert_eq!(parts("a&&b"), vec![words(&["a"]), words(&["b"])]);
    }

    #[test]
    fn a_program_of_sub_commands_adds_a_bare_second_word_and_each_one_is_listed() {
        for program in SUBCOMMAND_PROGRAMS {
            assert_eq!(
                parts(&format!("{program} sub --flag")),
                vec![words(&[program, "sub"])],
                "{program}"
            );
            // A flag, a path, a file name and an assignment are not sub-commands.
            for second in ["-v", "./x", "a/b", "file.js", "k=v"] {
                assert_eq!(
                    parts(&format!("{program} {second}")),
                    vec![words(&[program])],
                    "{program} {second}"
                );
            }
        }
        // A program that is not on the list keeps its first word alone.
        assert_eq!(parts("node run test"), vec![words(&["node"])]);
        assert_eq!(parts("cargo"), vec![words(&["cargo"])]);
    }

    #[test]
    fn the_program_suggestion_is_the_prefix_of_the_part_it_begins() {
        let suggested = [words(&["npm", "run", "build"]), words(&["npm"])];
        let ApprovalMatcher::CommandParts { prefixes, .. } =
            command_matcher("npm run build && npm run lint", "/w", &suggested).unwrap()
        else {
            panic!("exact");
        };
        assert_eq!(
            prefixes,
            vec![words(&["npm"]), words(&["npm", "run", "build"])]
        );
        // A suggestion that no part begins with is not used.
        let ApprovalMatcher::CommandParts { prefixes, .. } =
            command_matcher("git status", "/w", &[words(&["npm", "test"])]).unwrap()
        else {
            panic!("exact");
        };
        assert_eq!(prefixes, vec![words(&["git", "status"])]);
    }

    #[test]
    fn equal_prefixes_are_listed_once_and_in_order() {
        assert_eq!(
            parts("ls && cat a && ls && cat b"),
            vec![words(&["cat"]), words(&["ls"])]
        );
    }

    #[test]
    fn a_suggestion_is_one_simple_command() {
        assert_eq!(
            prefix_words("node --test"),
            Some(words(&["node", "--test"]))
        );
        assert_eq!(prefix_words("a && b"), None);
        assert_eq!(prefix_words(""), None);
    }

    #[test]
    fn changes_inside_the_folder_are_one_rule_and_outside_it_none() {
        let root = "/work/env1/walk-demo";
        assert_eq!(
            file_changes_matcher(root, ["/work/env1/walk-demo/src/a.js", "docs/b.md"]),
            Some(ApprovalMatcher::FileChanges {
                root: root.to_owned()
            })
        );
        assert_eq!(
            file_changes_matcher("/work/env1/walk-demo/", ["/work/env1/walk-demo/a"]),
            file_changes_matcher(root, ["/work/env1/walk-demo/a"])
        );
        for path in [
            "/work/env1/other/a.js",
            "/work/env1/walk-demo-2/a.js",
            "/work/env1/walk-demo",
            "/work/env1/walk-demo/../x",
            "../x",
            "",
        ] {
            assert_eq!(file_changes_matcher(root, [path]), None, "{path:?}");
        }
        assert_eq!(file_changes_matcher(root, []), None);
        assert_eq!(file_changes_matcher("work", ["a"]), None);
        assert_eq!(file_changes_matcher("", ["a"]), None);
    }
}
