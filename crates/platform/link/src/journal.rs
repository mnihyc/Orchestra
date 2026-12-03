//! Durable command deduplication and result replay.
//!
//! A machine writes a command down before it says that it has it, and the
//! result before it says how the command ended. The journal is where it is
//! written: one small file for each command, replaced whole at each step, so
//! that a reader finds the step before or the step after and never a half.
//!
//! The journal is why a command can be sent again without harm. The system
//! sends it again after a broken session and after its own restart; the
//! machine looks the command up by identifier and, if it has run, answers
//! with what was written instead of running it a second time. Entries are
//! kept for a day, longer than any command runs and longer than a system
//! stays down for an update.
//!
//! What the journal holds in memory is small: an index with what is read on
//! every command (its kind, when it was written down, whether it ended and
//! whether it succeeded), and the whole entry only of a command that has not
//! ended, which is what the machine may have to run again. The command and its
//! result of an ended command stay in its file, and are read from it when
//! the system asks for that command again.

use orch_link_contract::commands::{Cmd, CmdRes, CommandError};
use orch_types::{Id, Json, Time};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Milliseconds in a second.
const SECOND_MILLIS: i64 = 1_000;

/// Why the journal could not be read or written.
#[derive(Debug, thiserror::Error)]
pub enum JournalError {
    /// A file could not be read or written.
    #[error("journal file {path}: {source}")]
    Io {
        /// The file.
        path: String,
        /// What went wrong.
        #[source]
        source: std::io::Error,
    },
    /// The command is not in the journal.
    #[error("the command {0} is not in the journal")]
    Unknown(Id),
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> JournalError + '_ {
    move |source| JournalError::Io {
        path: path.display().to_string(),
        source,
    }
}

/// How far a command got.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum Step {
    /// Written down and acknowledged; not started.
    Accepted,
    /// Started; no result yet.
    Started,
    /// Ended, with this result.
    Done {
        /// The result as it is sent.
        result: CmdRes,
    },
}

/// What is written about a command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// The command as it arrived.
    pub cmd: Cmd,
    /// When it was written down.
    pub accepted_at: Time,
    /// How far it got.
    #[serde(flatten)]
    pub step: Step,
}

impl Entry {
    /// The result, if the command ended.
    #[must_use]
    pub fn result(&self) -> Option<&CmdRes> {
        match &self.step {
            Step::Done { result } => Some(result),
            Step::Accepted | Step::Started => None,
        }
    }
}

/// What is to be written about a command, staged by the journal and written by whoever staged it, with no
/// hold on the journal while the disk is at work.
#[derive(Debug, Clone)]
pub struct Staged {
    dir: PathBuf,
    /// What is written.
    pub entry: Entry,
    #[cfg(test)]
    control: Option<std::sync::Arc<TestWrites>>,
}

impl Staged {
    /// Writes it down, durably: blocks while the disk is at work.
    pub fn write(&self) -> Result<(), JournalError> {
        #[cfg(test)]
        if let Some(control) = &self.control
            && control.gates(&self.entry.step)
        {
            control.before(&self.entry)?;
        }
        write_entry(&self.dir, &self.entry)
    }
}

fn path_in(dir: &Path, id: Id) -> PathBuf {
    dir.join(format!("{id}.json"))
}

/// One command's file, replaced whole: a reader finds the step before or the step after, never a half.
/// Files of different commands are written side by side.
fn write_entry(dir: &Path, entry: &Entry) -> Result<(), JournalError> {
    let path = path_in(dir, entry.cmd.id);
    let bytes = serde_json::to_vec(entry).map_err(|e| JournalError::Io {
        path: path.display().to_string(),
        source: std::io::Error::other(e),
    })?;
    let mut staged = tempfile::NamedTempFile::new_in(dir).map_err(io(&path))?;
    staged.write_all(&bytes).map_err(io(&path))?;
    staged.as_file().sync_all().map_err(io(&path))?;
    staged.persist(&path).map_err(|e| io(&path)(e.error))?;
    #[cfg(unix)]
    std::fs::File::open(dir)
        .and_then(|directory| directory.sync_all())
        .map_err(io(&path))?;
    Ok(())
}

/// How far a command got, as the index tells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Written down and acknowledged; not started.
    Accepted,
    /// Started; no result yet.
    Started,
    /// Ended, and succeeded.
    Succeeded,
    /// Ended, and failed.
    Failed,
}

/// What the index holds of a command: what is read on every command, without reading its file.
#[derive(Debug, Clone, Copy)]
pub struct Facts<'a> {
    /// The command's kind.
    pub kind: &'a str,
    /// When it was written down.
    pub accepted_at: Time,
    /// How far it got.
    pub phase: Phase,
}

/// What a lookup found of a command.
#[derive(Debug)]
pub enum Lookup {
    /// Nothing is written about it.
    Unknown,
    /// It has not ended: the whole entry, as it is now.
    Open(Entry),
    /// It has ended: its command and result are in its file, which a [`Reader`] reads.
    Ended,
}

/// Reads the file of an ended command, with no hold on the journal.
#[derive(Debug, Clone)]
pub struct Reader {
    dir: PathBuf,
}

impl Reader {
    /// The entry of a command, from its file.
    pub fn read(&self, id: Id) -> Result<Entry, JournalError> {
        read_entry(&self.dir, id)
    }
}

/// What the journal holds in memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Held {
    /// Commands in the index.
    pub entries: usize,
    /// Of those, commands whose whole entry is held, since they have not ended.
    pub open: usize,
    /// The bytes those entries take: an index slot for each, and the written size of each open entry.
    pub bytes: usize,
}

/// The index slot of a command that ended.
#[derive(Debug, Clone)]
struct Brief {
    kind: String,
    accepted_at: Time,
    succeeded: bool,
}

#[derive(Debug)]
enum Slot {
    Open(Entry),
    Ended(Brief),
}

impl Slot {
    fn of(entry: Entry) -> Self {
        match &entry.step {
            Step::Done { result } => Self::Ended(Brief {
                kind: entry.cmd.kind.clone(),
                accepted_at: entry.accepted_at,
                succeeded: result.outcome.is_ok(),
            }),
            Step::Accepted | Step::Started => Self::Open(entry),
        }
    }

    fn accepted_at(&self) -> Time {
        match self {
            Self::Open(entry) => entry.accepted_at,
            Self::Ended(brief) => brief.accepted_at,
        }
    }
}

/// An ended command's file, read only as far as the index needs it: the command's identifier and
/// kind, when it was written down, and whether it succeeded. The rest is skipped as it is read.
#[derive(Deserialize)]
struct Light {
    cmd: LightCmd,
    accepted_at: Time,
    step: String,
    #[serde(default)]
    result: Option<LightResult>,
}

#[derive(Deserialize)]
struct LightCmd {
    id: Id,
    #[serde(rename = "k")]
    kind: String,
}

#[derive(Deserialize)]
struct LightResult {
    ok: bool,
}

/// Reads one entry file for the index: an ended command in brief, any other in whole.
fn indexed(bytes: &[u8]) -> Option<(Id, Slot)> {
    if let Ok(light) = serde_json::from_slice::<Light>(bytes)
        && light.step == "done"
        && let Some(result) = light.result
    {
        return Some((
            light.cmd.id,
            Slot::Ended(Brief {
                kind: light.cmd.kind,
                accepted_at: light.accepted_at,
                succeeded: result.ok,
            }),
        ));
    }
    let entry = serde_json::from_slice::<Entry>(bytes).ok()?;
    Some((entry.cmd.id, Slot::of(entry)))
}

fn read_entry(dir: &Path, id: Id) -> Result<Entry, JournalError> {
    let path = path_in(dir, id);
    let bytes = std::fs::read(&path).map_err(io(&path))?;
    serde_json::from_slice(&bytes).map_err(|error| JournalError::Io {
        path: path.display().to_string(),
        source: std::io::Error::other(error),
    })
}

/// The journal of a machine.
#[derive(Debug)]
pub struct Journal {
    dir: PathBuf,
    keep: Duration,
    slots: HashMap<Id, Slot>,
    /// The first terminal outcome, staged but not observable until its write succeeds.
    finishing: HashMap<Id, Staged>,
    #[cfg(test)]
    control: Option<std::sync::Arc<TestWrites>>,
}

impl Journal {
    /// Opens the journal in `dir`, reading what is there, and forgetting
    /// what is older than `keep`. A file that cannot be read is left alone
    /// and ignored: it is not a command the machine can answer.
    pub fn open(dir: &Path, keep: Duration, now: Time) -> Result<Self, JournalError> {
        std::fs::create_dir_all(dir).map_err(io(dir))?;
        let mut journal = Self {
            dir: dir.to_owned(),
            keep,
            slots: HashMap::new(),
            finishing: HashMap::new(),
            #[cfg(test)]
            control: None,
        };
        for item in std::fs::read_dir(dir).map_err(io(dir))? {
            let item = item.map_err(io(dir))?;
            let path = item.path();
            if path.extension().is_none_or(|extension| extension != "json") {
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let Some((id, slot)) = indexed(&bytes) else {
                continue;
            };
            journal.slots.insert(id, slot);
        }
        journal.purge(now)?;
        Ok(journal)
    }

    pub(crate) fn native_fences_directory(&self) -> PathBuf {
        self.dir.join("native-fences")
    }

    fn path_of(&self, id: Id) -> PathBuf {
        path_in(&self.dir, id)
    }

    fn write(&self, entry: &Entry) -> Result<(), JournalError> {
        write_entry(&self.dir, entry)
    }

    /// What the index holds of a command, without reading its file.
    #[must_use]
    pub fn facts(&self, id: Id) -> Option<Facts<'_>> {
        Some(match self.slots.get(&id)? {
            Slot::Open(entry) => Facts {
                kind: &entry.cmd.kind,
                accepted_at: entry.accepted_at,
                phase: match entry.step {
                    Step::Accepted => Phase::Accepted,
                    Step::Started => Phase::Started,
                    Step::Done { .. } => Phase::Succeeded,
                },
            },
            Slot::Ended(brief) => Facts {
                kind: &brief.kind,
                accepted_at: brief.accepted_at,
                phase: if brief.succeeded {
                    Phase::Succeeded
                } else {
                    Phase::Failed
                },
            },
        })
    }

    /// Whether anything is written about a command.
    #[must_use]
    pub fn knows(&self, id: Id) -> bool {
        self.slots.contains_key(&id)
    }

    /// What a command's entry is: held whole when it has not ended, to be read from its file when it has.
    #[must_use]
    pub fn lookup(&self, id: Id) -> Lookup {
        match self.slots.get(&id) {
            None => Lookup::Unknown,
            Some(Slot::Open(entry)) => Lookup::Open(entry.clone()),
            Some(Slot::Ended(_)) => Lookup::Ended,
        }
    }

    /// A reader of ended commands' files, which can be used with no hold on the journal.
    #[must_use]
    pub fn reader(&self) -> Reader {
        Reader {
            dir: self.dir.clone(),
        }
    }

    /// What is written about a command, read from its file when it has ended. A file that cannot be
    /// read is an error, never an answer that nothing is written.
    pub fn read(&self, id: Id) -> Result<Option<Entry>, JournalError> {
        match self.slots.get(&id) {
            None => Ok(None),
            Some(Slot::Open(entry)) => Ok(Some(entry.clone())),
            Some(Slot::Ended(_)) => read_entry(&self.dir, id).map(Some),
        }
    }

    /// What is written about a command; `None` when nothing is, or when its file cannot be read
    /// ([`Journal::read`] tells those apart).
    #[must_use]
    pub fn get(&self, id: Id) -> Option<Entry> {
        self.read(id).ok().flatten()
    }

    /// What the index holds in memory, for whoever must see that it stays small.
    #[must_use]
    pub fn held(&self) -> Held {
        let mut open = 0;
        let mut bytes = 0;
        for slot in self.slots.values() {
            bytes += size_of::<Id>() + size_of::<Slot>();
            match slot {
                Slot::Open(entry) => {
                    open += 1;
                    bytes += serde_json::to_vec(entry).map_or(0, |written| written.len());
                }
                Slot::Ended(brief) => bytes += brief.kind.len(),
            }
        }
        Held {
            entries: self.slots.len(),
            open,
            bytes,
        }
    }

    /// Writes a command down, durably, before the machine says that it has
    /// it. A command already there is left as it is.
    pub fn accept(&mut self, cmd: &Cmd, now: Time) -> Result<(), JournalError> {
        let Some(staged) = self.stage_accept(cmd, now) else {
            return Ok(());
        };
        self.write(&staged.entry)?;
        self.keep(staged.entry);
        Ok(())
    }

    /// Writes that a command started.
    pub fn started(&mut self, id: Id) -> Result<(), JournalError> {
        if let Some(staged) = self.stage_started(id)? {
            self.write(&staged.entry)?;
        }
        Ok(())
    }

    /// Writes how a command ended, durably, before the machine says so.
    pub fn finish(
        &mut self,
        id: Id,
        outcome: Result<Json, CommandError>,
    ) -> Result<CmdRes, JournalError> {
        let (result, staged) = self.stage_finish(id, outcome)?;
        if let Some(staged) = staged {
            staged.write()?;
            self.keep_finished(staged.entry);
        }
        Ok(result)
    }

    /// What writing a command down would write, where nothing is written about it yet: written by
    /// [`Staged::write`] with no hold on the journal, and kept with [`Journal::keep`] once it is on the
    /// disk. Commands arriving together can be persisted independently rather than waiting for each
    /// other's disk flushes.
    #[must_use]
    pub fn stage_accept(&self, cmd: &Cmd, now: Time) -> Option<Staged> {
        if self.slots.contains_key(&cmd.id) {
            return None;
        }
        Some(Staged {
            dir: self.dir.clone(),
            #[cfg(test)]
            control: self.control.clone(),
            entry: Entry {
                cmd: cmd.clone(),
                accepted_at: now,
                step: Step::Accepted,
            },
        })
    }

    /// Keeps a command that [`Journal::stage_accept`] staged, once it is written down.
    pub fn keep(&mut self, entry: Entry) {
        self.slots
            .entry(entry.cmd.id)
            .or_insert_with(|| Slot::of(entry));
    }

    /// Notes that a command started, and says what is to be written for it, if anything.
    pub fn stage_started(&mut self, id: Id) -> Result<Option<Staged>, JournalError> {
        let Some(Slot::Open(entry)) = self.slots.get_mut(&id) else {
            return if self.slots.contains_key(&id) {
                Ok(None)
            } else {
                Err(JournalError::Unknown(id))
            };
        };
        if entry.step != Step::Accepted {
            return Ok(None);
        }
        entry.step = Step::Started;
        Ok(Some(Staged {
            dir: self.dir.clone(),
            entry: entry.clone(),
            #[cfg(test)]
            control: self.control.clone(),
        }))
    }

    /// Notes how a command ended, and says what is to be written for it: nothing when it had ended
    /// already, since the first result stands.
    pub fn stage_finish(
        &mut self,
        id: Id,
        outcome: Result<Json, CommandError>,
    ) -> Result<(CmdRes, Option<Staged>), JournalError> {
        let entry = match self.slots.get(&id).ok_or(JournalError::Unknown(id))? {
            Slot::Open(entry) => entry,
            Slot::Ended(_) => {
                // The first result stands: a command ends once. It is in the command's file.
                let ended = read_entry(&self.dir, id)?;
                return match ended.step {
                    Step::Done { result } => Ok((result, None)),
                    Step::Accepted | Step::Started => Err(JournalError::Unknown(id)),
                };
            }
        };
        if let Some(staged) = self.finishing.get(&id) {
            let Step::Done { result } = &staged.entry.step else {
                return Err(JournalError::Unknown(id));
            };
            return Ok((result.clone(), Some(staged.clone())));
        }
        let result = CmdRes { id, outcome };
        let mut entry = entry.clone();
        entry.step = Step::Done {
            result: result.clone(),
        };
        let staged = Staged {
            dir: self.dir.clone(),
            entry,
            #[cfg(test)]
            control: self.control.clone(),
        };
        self.finishing.insert(id, staged.clone());
        Ok((result, Some(staged)))
    }

    /// Makes a terminal entry observable only after its staged bytes are durable.
    pub fn keep_finished(&mut self, entry: Entry) {
        let id = entry.cmd.id;
        if matches!(entry.step, Step::Done { .. }) {
            self.slots.insert(id, Slot::of(entry));
            self.finishing.remove(&id);
        }
    }

    /// The commands that were accepted or started and have no result: what
    /// was in the machine's hands when it stopped.
    #[must_use]
    pub fn unfinished(&self) -> Vec<&Entry> {
        let mut found: Vec<&Entry> = self
            .slots
            .values()
            .filter_map(|slot| match slot {
                Slot::Open(entry) => Some(entry),
                Slot::Ended(_) => None,
            })
            .collect();
        found.sort_by_key(|entry| entry.accepted_at);
        found
    }

    /// Forgets what is older than the journal keeps. Returns how many
    /// commands that was.
    pub fn purge(&mut self, now: Time) -> Result<usize, JournalError> {
        self.purge_except(now, &HashSet::new())
    }

    /// Live commands and staged terminal writes remain replayable regardless of journal age.
    pub fn purge_except(&mut self, now: Time, live: &HashSet<Id>) -> Result<usize, JournalError> {
        let keep_millis =
            i64::try_from(self.keep.as_secs()).unwrap_or(i64::MAX / SECOND_MILLIS) * SECOND_MILLIS;
        let old: Vec<Id> = self
            .slots
            .iter()
            .filter(|(id, slot)| {
                !live.contains(*id)
                    && !self.finishing.contains_key(*id)
                    && slot.accepted_at().unix_millis() + keep_millis <= now.unix_millis()
            })
            .map(|(id, _)| *id)
            .collect();
        for id in &old {
            self.slots.remove(id);
            let path = self.path_of(*id);
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(io(&path)(error)),
            }
        }
        Ok(old.len())
    }

    /// How many commands are written.
    #[must_use]
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    /// Whether nothing is written.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn terminal_writes(&mut self, control: std::sync::Arc<TestWrites>) {
        self.control = Some(control);
    }
}

/// Per-journal deterministic fault/latch, compiled only into the library's unit tests.
#[cfg(test)]
#[derive(Debug)]
pub(crate) struct TestWrites {
    id: Id,
    blocked: std::sync::Mutex<bool>,
    changed: std::sync::Condvar,
    failures: std::sync::atomic::AtomicUsize,
    hold_retry: bool,
    /// Gate the first write of the command (the one that writes it down) instead of the one that ends it.
    on_accept: bool,
    entered: tokio::sync::Semaphore,
}

#[cfg(test)]
impl TestWrites {
    pub(crate) fn new(id: Id, blocked: bool, failures: usize) -> Self {
        Self {
            id,
            blocked: std::sync::Mutex::new(blocked),
            changed: std::sync::Condvar::new(),
            failures: std::sync::atomic::AtomicUsize::new(failures),
            hold_retry: false,
            on_accept: false,
            entered: tokio::sync::Semaphore::new(0),
        }
    }

    /// Gates the write that writes the command down, which is the first, instead of the write that ends it.
    pub(crate) fn accepting(mut self) -> Self {
        self.on_accept = true;
        self
    }

    fn gates(&self, step: &Step) -> bool {
        if self.on_accept {
            matches!(step, Step::Accepted)
        } else {
            matches!(step, Step::Done { .. })
        }
    }

    pub(crate) fn hold_retry(mut self) -> Self {
        self.hold_retry = true;
        self
    }

    pub(crate) async fn entered(&self) -> Result<(), tokio::sync::AcquireError> {
        self.entered.acquire().await?.forget();
        Ok(())
    }

    pub(crate) fn release(&self) {
        *self
            .blocked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = false;
        self.changed.notify_all();
    }

    fn before(&self, entry: &Entry) -> Result<(), JournalError> {
        if entry.cmd.id != self.id {
            return Ok(());
        }
        self.entered.add_permits(1);
        let mut blocked = self
            .blocked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while *blocked {
            blocked = self
                .changed
                .wait(blocked)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        if self
            .failures
            .fetch_update(
                std::sync::atomic::Ordering::SeqCst,
                std::sync::atomic::Ordering::SeqCst,
                |left| left.checked_sub(1),
            )
            .is_ok()
        {
            if self.hold_retry {
                *blocked = true;
            }
            return Err(JournalError::Io {
                path: "test terminal journal".to_owned(),
                source: std::io::Error::other("injected terminal write failure"),
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod durable_tests;
