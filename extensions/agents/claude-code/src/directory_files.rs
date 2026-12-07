//! What a process read of the directory's own files when it started, so that a turn restarts it only for a change.
//!
//! The harness reads its instruction files, the project's settings, its rules, commands, skills and agents when a
//! process starts, and keeps what it read. A process resumed at an idle turn boundary reads them again, so a change
//! made between two turns (a `CLAUDE.md` written through Files, a rule the agent itself added) holds from the next
//! turn on. Restarting at every boundary gave that, and put a start and a resume of the whole conversation before
//! every turn: most of a second on a short thread, more on a long one. This module takes a stamp of those files
//! before a process starts; at the next boundary the stamp is taken again, and the process is restarted only where
//! the two differ. Where a stamp cannot be taken whole, there is none, and the process is restarted as before.
//!
//! What is stamped is what [`crate::sessions`] already knows this build to read: the instruction files and the
//! project settings of each directory from the workspace root to where the session works, the configuration
//! directories beside them, the same in the harness's home, the notes' index where the harness keeps the notes,
//! and every file the process itself reported loading (an import of a `CLAUDE.md`, a nested one).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use orch_agent_contract::session::{NoteKeeper, SessionSpec, directory_chain};

use crate::sessions::{HarnessSetup, through_executor};

/// The files of a directory on the way from the workspace root to where the session works that a starting process
/// reads by name: the instruction files, the project's settings and its own list of MCP servers.
const DIRECTORY_FILES: [&str; 8] = [
    "CLAUDE.md",
    ".claude/CLAUDE.md",
    "CLAUDE.local.md",
    "AGENTS.md",
    ".claude/AGENTS.md",
    ".claude/settings.json",
    ".claude/settings.local.json",
    ".mcp.json",
];
/// The configuration directories of a project and of the harness's home whose files a starting process reads.
const CONFIGURATION_DIRECTORIES: [&str; 4] = ["rules", "commands", "skills", "agents"];
/// The files of the harness's home that a starting process reads by name.
const HOME_FILES: [&str; 2] = ["CLAUDE.md", "settings.json"];
/// How many entries of the configuration directories one stamp holds at most. The rules, commands, skills and agents
/// of a large project are some hundreds of files, and looking at one takes microseconds, so a whole stamp stays
/// within a few milliseconds. A tree with more than this is not stamped: its process is restarted at every boundary.
const ENTRY_LIMIT: usize = 4_096;
/// How deep a configuration directory is followed: `skills/<name>/<part>/<file>` is as deep as the harness's own
/// layout goes, and one level more is left for a person's own arrangement.
const DEPTH_LIMIT: usize = 5;

/// What a file or a directory entry looked like: enough to notice a write, a replacement or a removal without
/// reading a byte of it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stamp {
    directory: bool,
    length: u64,
    modified: Option<std::time::SystemTime>,
    /// On Unix, where the entry is (device and inode) and when its inode last changed: a file rewritten with its
    /// length and time kept, or replaced by another, still differs.
    identity: Option<(u64, u64, i64, i64)>,
    /// Where a link points, as written.
    link: Option<PathBuf>,
}

fn stamp(path: &Path) -> Option<Stamp> {
    let own = std::fs::symlink_metadata(path).ok()?;
    let link = own
        .file_type()
        .is_symlink()
        .then(|| std::fs::read_link(path).ok())
        .flatten();
    // A link is followed to what it names: a `CLAUDE.md` that is a link to `AGENTS.md` changes when that file does.
    let meta = if link.is_some() {
        std::fs::metadata(path).unwrap_or(own)
    } else {
        own
    };
    #[cfg(unix)]
    let identity = {
        use std::os::unix::fs::MetadataExt;
        Some((meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()))
    };
    #[cfg(not(unix))]
    let identity = None;
    Some(Stamp {
        directory: meta.is_dir(),
        length: if meta.is_dir() { 0 } else { meta.len() },
        modified: meta.modified().ok(),
        identity,
        link,
    })
}

/// The stamps of the files a process of this session reads when it starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectoryFiles(BTreeMap<PathBuf, Option<Stamp>>);

impl DirectoryFiles {
    /// The stamp as the files stand now, or none where it cannot be taken whole: the session's tools run somewhere
    /// else (its files are not here to look at), the working directory is not under the workspace root, or the
    /// configuration directories hold more than a stamp does. `reported` are the files the process said it loaded.
    #[must_use]
    pub fn now(
        setup: &HarnessSetup,
        spec: &SessionSpec,
        reported: &BTreeSet<PathBuf>,
    ) -> Option<Self> {
        if through_executor(spec) {
            return None;
        }
        let mut seen = BTreeMap::new();
        let mut left = ENTRY_LIMIT;
        for directory in directory_chain(&spec.settings.workspace_root, &spec.settings.cwd)? {
            for name in DIRECTORY_FILES {
                let path = directory.join(name);
                let stamp = stamp(&path);
                seen.insert(path, stamp);
            }
            for name in CONFIGURATION_DIRECTORIES {
                walk(
                    &directory.join(".claude").join(name),
                    DEPTH_LIMIT,
                    &mut left,
                    &mut seen,
                )?;
            }
        }
        if let Some(home) = setup.files_home() {
            for name in HOME_FILES {
                let path = home.join(name);
                let stamp = stamp(&path);
                seen.insert(path, stamp);
            }
            for name in CONFIGURATION_DIRECTORIES {
                walk(&home.join(name), DEPTH_LIMIT, &mut left, &mut seen)?;
            }
        }
        if let Some(memory) = spec
            .settings
            .memory
            .as_ref()
            .filter(|memory| memory.kept_by == NoteKeeper::Harness)
        {
            let path =
                Path::new(&memory.directory).join(orch_agent_contract::session::MEMORY_INDEX_FILE);
            let stamp = stamp(&path);
            seen.insert(path, stamp);
        }
        for path in reported {
            if !seen.contains_key(path) {
                seen.insert(path.clone(), stamp(path));
            }
        }
        Some(Self(seen))
    }

    /// The process said it loaded `path` just now: unless it is stamped already, it is as it stands.
    pub fn loaded(&mut self, path: &Path) {
        if !self.0.contains_key(path) {
            self.0.insert(path.to_path_buf(), stamp(path));
        }
    }
}

/// Stamps `directory` and what is under it, links not followed into. None when the entries run out.
fn walk(
    directory: &Path,
    depth: usize,
    left: &mut usize,
    seen: &mut BTreeMap<PathBuf, Option<Stamp>>,
) -> Option<()> {
    let own = stamp(directory);
    let enter = own
        .as_ref()
        .is_some_and(|own| own.directory && own.link.is_none());
    seen.insert(directory.to_path_buf(), own);
    if !enter {
        return Some(());
    }
    if depth == 0 {
        // Deeper than the layout goes: what lies below is not known, so there is no whole stamp.
        return None;
    }
    let Ok(entries) = std::fs::read_dir(directory) else {
        // A directory that cannot be listed is stamped by itself: its own time changes when its entries do.
        return Some(());
    };
    for entry in entries.flatten() {
        *left = left.checked_sub(1)?;
        let path = entry.path();
        let is_directory = entry
            .file_type()
            .is_ok_and(|kind| kind.is_dir() && !kind.is_symlink());
        if is_directory {
            walk(&path, depth - 1, left, seen)?;
        } else {
            let stamp = stamp(&path);
            seen.insert(path, stamp);
        }
    }
    Some(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test fails by panicking")]
mod tests {
    use super::*;
    use serde_json::json;

    fn spec(root: &Path, cwd: &Path, executor: bool) -> SessionSpec {
        serde_json::from_value(json!({"opening_id":orch_types::new_id(),"agent_id":orch_types::new_id(),"thread_id":orch_types::new_id(),"segment_id":orch_types::new_id(),"mode":"new","native_session_ref":null,"upto_turn_ordinal":null,"workspace_root":root,"instruction_root_marker":false,"directory":root,"cwd":cwd,"mounts":[],"model":"claude-opus-5","effort":null,"params":{},"approval_mode":"on_request","sandbox_mode":"workspace","instructions":"","memory":null,"arrangement":"together","orch_tools":[],"output_capture_bytes":67108864, "web_action_wait_secs":120,"raw_events":false,"session_key":"abc","archive":null,"history":null,"provider":{"path":"native","provider_id":orch_types::new_id()},"exec":{"executor": if executor { json!("orch-exec") } else { json!(null) },"environment_id":orch_types::new_id(),"generation":1},"mcp":[]})).unwrap()
    }

    fn setup(home: &Path) -> HarnessSetup {
        HarnessSetup {
            program: "claude".into(),
            home: Some(home.to_path_buf()),
            managed_home: true,
            loopback: orch_agent_contract::loopback::Loopback::new(
                41231,
                orch_plugin_contract::Secret::new("t".repeat(64)),
            ),
            profile_env: BTreeMap::new(),
            config: crate::config::ProfileConfig::default(),
            inherited: BTreeMap::from([("PATH".to_owned(), "/usr/bin".to_owned())]),
            as_root: false,
            sandbox: Default::default(),
        }
    }

    #[test]
    fn a_stamp_stays_the_same_until_a_file_a_starting_process_reads_is_written_made_or_removed() {
        let workspace = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let root = workspace.path();
        std::fs::create_dir_all(root.join("api/.claude/rules")).unwrap();
        std::fs::write(root.join("CLAUDE.md"), "root").unwrap();
        std::fs::write(root.join("api/.claude/rules/style.md"), "style").unwrap();
        std::fs::write(root.join("api/notes.txt"), "work").unwrap();
        let setup = setup(home.path());
        let spec = spec(root, &root.join("api"), false);
        let none = BTreeSet::new();
        let at_start = DirectoryFiles::now(&setup, &spec, &none).unwrap();
        // The work of a turn changes the workspace and none of these files.
        std::fs::write(root.join("api/notes.txt"), "more work").unwrap();
        std::fs::create_dir_all(root.join("api/src")).unwrap();
        std::fs::write(root.join("api/src/main.rs"), "fn main() {}").unwrap();
        assert_eq!(DirectoryFiles::now(&setup, &spec, &none).unwrap(), at_start);
        // A new instruction file, a rule written again, a new command, the home's own file, a removal: each differs.
        let mut last = at_start;
        let mut differs = |what: &str| {
            let now = DirectoryFiles::now(&setup, &spec, &none).unwrap();
            assert_ne!(now, last, "{what}");
            last = now;
        };
        std::fs::write(root.join("api/CLAUDE.md"), "api").unwrap();
        differs("a new instruction file where the session works");
        std::fs::write(root.join("api/.claude/rules/style.md"), "other").unwrap();
        differs("a rule written again, with the same length");
        std::fs::create_dir_all(root.join(".claude/commands")).unwrap();
        std::fs::write(root.join(".claude/commands/ship.md"), "ship").unwrap();
        differs("a new command of the project");
        std::fs::write(home.path().join("CLAUDE.md"), "mine").unwrap();
        differs("the instruction file of the harness's home");
        std::fs::write(root.join(".mcp.json"), "{}").unwrap();
        differs("the project's own list of servers");
        std::fs::remove_file(root.join("CLAUDE.md")).unwrap();
        differs("an instruction file removed");
    }

    #[test]
    fn a_file_the_process_reported_loading_is_stamped_and_a_session_whose_files_are_elsewhere_has_no_stamp()
     {
        let workspace = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let root = workspace.path();
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(root.join("CLAUDE.md"), "@docs/rule.md").unwrap();
        std::fs::write(root.join("docs/rule.md"), "one").unwrap();
        let setup = setup(home.path());
        let local = spec(root, root, false);
        let reported: BTreeSet<PathBuf> = [root.join("docs/rule.md")].into();
        let at_start = DirectoryFiles::now(&setup, &local, &reported).unwrap();
        std::fs::write(root.join("docs/rule.md"), "two").unwrap();
        assert_ne!(
            DirectoryFiles::now(&setup, &local, &reported).unwrap(),
            at_start,
            "an imported file changed"
        );
        // Without the report the import is no file a stamp knows of.
        assert_eq!(
            DirectoryFiles::now(&setup, &local, &BTreeSet::new()),
            DirectoryFiles::now(&setup, &local, &BTreeSet::new())
        );
        assert!(DirectoryFiles::now(&setup, &spec(root, root, true), &reported).is_none());
        // A working directory that is not under the workspace root has no chain to stamp.
        assert!(DirectoryFiles::now(&setup, &spec(root, home.path(), false), &reported).is_none());
    }

    #[test]
    fn configuration_directories_with_more_entries_than_a_stamp_holds_have_no_stamp() {
        let workspace = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let root = workspace.path();
        let skills = root.join(".claude/skills/many");
        std::fs::create_dir_all(&skills).unwrap();
        for number in 0..=ENTRY_LIMIT {
            std::fs::write(skills.join(format!("part-{number}.md")), "x").unwrap();
        }
        assert!(
            DirectoryFiles::now(
                &setup(home.path()),
                &spec(root, root, false),
                &BTreeSet::new()
            )
            .is_none()
        );
    }
}
