//! Listing, stat, fetch, atomic conflict-aware writes, rename, copy, the search inside files, and what an archive holds.
//!
//! Everything here is about one workspace (or one mount, which is read and listed the same way
//! and never written). A request names a path; the path is walked through [`Workspace::locate`],
//! so that it cannot leave the root; it is checked against the ignore rules both as it was spelled
//! and as it really is, so that a link cannot lead to what is left out; and the operation is then
//! done through the handle of the directory that holds the entry.
//!
//! **Writing** never changes a file in place. The content is received into a file of its own next
//! to the target, made whole and flushed, and only then renamed over the target in one step. The
//! writer says which version it saw (the hash of the content it loaded, or that there was none),
//! and the version is checked before anything is received and again just before the rename; a
//! write over a newer version is refused and leaves the file as it was. A write that is cut off at
//! any point leaves the old file whole, and the half-received file is removed.

mod relay;

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Seek, SeekFrom, Write};
use std::sync::Arc;

use chrono::DateTime;
use orch_api_contract::workspace::{DirEntry, DirEntryKind, FileRenameResult, FileStat};
use orch_link_contract::commands::{ExpectedHash, FileVersion, FsFetchResult};
use orch_types::{Hash, Time};

use crate::blobs::{
    BlobError, BlobSink, BlobSource, FileReader, FileWriter, Uploads, download_checked, hash_file,
    hash_file_prefix,
};
use crate::environment::{GateState, Limits};
use crate::error::{HostError, Result, blocking};
use crate::ignore::IgnoreRules;
use crate::index::HashCache;
use crate::media::{self, SNIFF_BYTES};
use crate::paths::{Locate, Located, RelPath, TEMP_PREFIX, Workspace, is_internal_name};
use crate::platform::{
    Dir, Kind, Meta, file_meta, is_cross_device, read_at, set_file_mode, write_at,
};
use crate::walk::WALK_DEPTH_MAX;

/// How many bytes one step of a copy moves: a mebibyte keeps the number of system calls low and
/// the time a cancelled copy keeps running short.
const COPY_CHUNK_BYTES: usize = 1024 * 1024;

/// The permission bits that Orch will set on a file it writes. The set-user-id, set-group-id and
/// sticky bits are never set from outside: a connector may run as a privileged user.
const WRITABLE_MODE_BITS: u32 = 0o777;

/// The bits a new file is made with before the process's umask takes its part.
const NEW_FILE_MODE: u32 = 0o666;

/// The bits a new directory is made with before the process's umask takes its part.
const NEW_DIR_MODE: u32 = 0o777;

/// The bits a directory has while its content is being copied into it, so that it can be written
/// whatever the original's bits are; the original's are set when the copy is done.
const COPYING_DIR_MODE: u32 = 0o700;

/// A directory as a listing returns it.
#[derive(Debug, Clone, PartialEq)]
pub struct Listing {
    /// The entries: directories first, then by name without regard to case.
    pub entries: Vec<DirEntry>,
    /// Whether there are more than a listing returns.
    pub truncated: bool,
}

/// A directory's actual identity, independent of child membership and modification time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DirectoryLocation {
    /// Canonical workspace-relative directory, after the ordinary path/ignore checks.
    pub(crate) path: RelPath,
    device: u64,
    node: crate::platform::FileNumber,
}

/// Directory identity and stat evidence collected around a streamed metadata observation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DirectoryVersion {
    pub(crate) location: DirectoryLocation,
    identity: crate::platform::Identity,
}

/// A visible directory streamed through its held native handle, with a checked observation end.
pub(crate) struct DirectoryStream {
    prefix: Option<String>,
    directory: ListedDirectory,
    names: Box<dyn Iterator<Item = std::io::Result<OsString>>>,
    before: DirectoryVersion,
    done: bool,
    verify_end: bool,
    saw_vanished: bool,
}

/// One authorized directory and the rules in force when it was opened.
pub(crate) struct ListedDirectory {
    files: Files,
    path: RelPath,
    real: RelPath,
    dir: Dir,
    scope: Option<crate::ignore::Scope>,
}

fn unavailable(name: &str, path: &RelPath, error: std::io::Error) -> DirEntry {
    use std::io::ErrorKind;
    DirEntry {
        name: name.to_owned(),
        path: path.to_string(),
        kind: match error.kind() {
            ErrorKind::PermissionDenied => DirEntryKind::PermissionDenied,
            ErrorKind::NotFound | ErrorKind::NotADirectory => DirEntryKind::Vanished,
            _ => DirEntryKind::Unreadable,
        },
        size: 0,
        mode: 0,
        mtime: time_of(0),
        cached: false,
        link_target: None,
    }
}

impl ListedDirectory {
    fn excluded(&self, real: &RelPath, shown: &RelPath, directory: bool) -> bool {
        self.scope
            .as_ref()
            .is_some_and(|scope| scope.is_ignored(real, directory))
            || real != shown
                && self
                    .files
                    .ignore()
                    .is_some_and(|rules| rules.is_ignored(self.files.ws(), shown, directory))
    }

    fn entry(&self, name: &str, check_access: bool) -> Result<Option<DirEntry>> {
        if is_internal_name(name) {
            return Ok(None);
        }
        let shown = self.path.join(name)?;
        let real = self.real.join(name)?;
        let native = OsStr::new(name);
        let meta = match self.dir.lstat(native) {
            Ok(meta) => meta,
            Err(error) => {
                // Without a type, either a file exclusion or a directory exclusion withholds the name.
                return Ok((!self.excluded(&real, &shown, false)
                    && !self.excluded(&real, &shown, true))
                .then(|| unavailable(name, &shown, error)));
            }
        };
        if self.excluded(&real, &shown, meta.is_dir()) {
            return Ok(None);
        }
        if check_access && let Err(error) = self.dir.check_readable(native, meta.kind) {
            return Ok(Some(unavailable(name, &shown, error)));
        }
        let mut displayed = meta;
        let target = if meta.is_symlink() {
            let target = match self.dir.read_link(native) {
                Ok(target) => target,
                Err(error) => return Ok(Some(unavailable(name, &shown, error))),
            };
            displayed.size = 0;
            if let Ok(located) = self.files.ws().locate(&shown, Locate::THROUGH)
                && let Some(found) = located.meta
                && found.is_file()
                && self.files.check_visible(&shown, &located, false).is_ok()
            {
                if check_access
                    && let Err(error) = located.parent.check_readable(located.name()?, found.kind)
                {
                    return Ok(Some(unavailable(name, &shown, error)));
                }
                displayed = Meta {
                    kind: Kind::Symlink,
                    ..found
                };
            }
            Some(target.to_string_lossy().into_owned())
        } else {
            None
        };
        Ok(Some(self.files.entry_of(&shown, name, &displayed, target)))
    }

    /// Preserve the captured metadata and membership while checking each name against today's access and exclusions.
    pub(crate) fn check_page(
        &self,
        entries: &mut Vec<DirEntry>,
        check: impl Fn() -> Result<()>,
    ) -> Result<()> {
        let mut visible = Vec::with_capacity(entries.len());
        for entry in entries.drain(..) {
            check()?;
            if let Some(current) = self.entry(&entry.name, true)? {
                visible.push(if current.kind.is_unavailable() {
                    current
                } else {
                    entry
                });
            }
        }
        *entries = visible;
        Ok(())
    }
}

impl DirectoryStream {
    pub(crate) fn location(&self) -> &DirectoryLocation {
        &self.before.location
    }

    pub(crate) fn with_prefix(mut self, prefix: Option<&str>) -> Self {
        self.prefix = prefix.map(str::to_lowercase);
        self
    }
    /// The directory being listed, held open: its files can be opened by name without a walk from the root.
    pub(crate) fn dir(&self) -> &Dir {
        &self.directory.dir
    }

    pub(crate) fn footprint(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.directory.path.as_str().len()
            + self.directory.real.as_str().len()
            + self.prefix.as_ref().map_or(0, String::len)
    }
}

impl Iterator for DirectoryStream {
    type Item = Result<DirEntry>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        loop {
            let name = match self.names.next() {
                Some(Ok(name)) => name,
                Some(Err(error)) => {
                    self.done = true;
                    return Some(Err(HostError::io(
                        format!("listing {}", self.directory.path),
                        error,
                    )));
                }
                None => {
                    self.done = true;
                    if !self.verify_end {
                        return None;
                    }
                    return match self.directory.files.directory_version(&self.directory.path) {
                        // A vanished row records membership changing during this interval. Keep its evidence
                        // only for the same directory. Native invalidation still retires the observation.
                        Ok(version)
                            if version == self.before
                                || (self.saw_vanished
                                    && version.location == self.before.location) =>
                        {
                            None
                        }
                        Ok(_) => Some(Err(HostError::Changed(
                            "the directory changed during its metadata observation".to_owned(),
                        ))),
                        Err(error) => Some(Err(error)),
                    };
                }
            };
            let Some(name) = name.to_str() else { continue };
            if self
                .prefix
                .as_ref()
                .is_some_and(|prefix| !name.to_lowercase().starts_with(prefix))
            {
                continue;
            }
            match self.directory.entry(name, false) {
                Ok(None) => {}
                Ok(Some(entry)) => {
                    self.saw_vanished |= entry.kind == DirEntryKind::Vanished;
                    return Some(Ok(entry));
                }
                Err(error) => {
                    self.done = true;
                    return Some(Err(error));
                }
            }
        }
    }
}

/// A file opened for reading, checked to be a regular file, with the version it is.
#[derive(Debug, Clone)]
pub struct Opened {
    /// The open file.
    pub file: Arc<File>,
    /// What it was when it was opened.
    pub meta: Meta,
    /// Where it really is.
    pub real: RelPath,
}

/// The files of one workspace or one mount.
#[derive(Debug)]
pub struct Files {
    inner: Arc<Inner>,
    recorded_operation: Option<Arc<crate::state_store::DestructiveLease>>,
    machine_reach: bool,
}

impl Clone for Files {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
            recorded_operation: self.recorded_operation.clone(),
            machine_reach: self.machine_reach,
        }
    }
}

#[derive(Debug)]
struct Inner {
    workspace: Workspace,
    ignore: Option<Arc<IgnoreRules>>,
    cache: Arc<HashCache>,
    limits: Limits,
    gates: Arc<GateState>,
    uploads: Uploads,
    writable: bool,
    relay: Arc<relay::Stages>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.relay.stop.cancel();
    }
}

fn time_of(nanos: i64) -> Time {
    Time::new(DateTime::from_timestamp_nanos(nanos))
}

fn kind_of(kind: Kind) -> DirEntryKind {
    match kind {
        Kind::File => DirEntryKind::File,
        Kind::Dir => DirEntryKind::Dir,
        Kind::Symlink => DirEntryKind::Symlink,
        Kind::Other => DirEntryKind::Other,
    }
}

/// The size a listing shows: that of a file, or of the file a link leads to. A directory has none
/// worth showing, and what a system says of the size of something else is not a size of content.
fn size_of(meta: &Meta) -> i64 {
    if meta.is_file() || meta.is_symlink() {
        i64::try_from(meta.size).unwrap_or(i64::MAX)
    } else {
        0
    }
}

fn blob_failure(error: BlobError) -> HostError {
    match error {
        BlobError::HashMismatch => {
            HostError::Changed("the content was another by the time it was sent".to_owned())
        }
        other => HostError::Content(other.to_string()),
    }
}

fn temp_name() -> OsString {
    OsString::from(format!("{TEMP_PREFIX}{}", orch_types::new_id().simple()))
}

/// Removes a half-made file or directory when the work that made it ends any other way than by
/// renaming it into place.
struct Cleanup {
    parent: Dir,
    name: OsString,
    is_dir: bool,
    armed: bool,
}

/// Copy evidence is streamed to disk, in children-first order, rather than retained for a whole
/// source tree in memory. Losing the journal leaves the source intact.
struct CopyJournal(BufWriter<File>);

#[derive(serde::Serialize, serde::Deserialize)]
struct CopyRecord {
    path: String,
    meta: Meta,
    parent_dev: u64,
    parent_ino: crate::platform::FileNumber,
}

impl CopyJournal {
    fn new() -> Result<Self> {
        tempfile::tempfile()
            .map(|file| Self(BufWriter::new(file)))
            .map_err(|error| HostError::io("recording what a move copied", error))
    }

    fn record(&mut self, real: &RelPath, meta: Meta, parent: &Dir) -> Result<()> {
        let parent = parent
            .stat_self()
            .map_err(|error| HostError::io("checking a copied entry's parent", error))?;
        serde_json::to_writer(
            &mut self.0,
            &CopyRecord {
                path: real.to_string(),
                meta,
                parent_dev: parent.dev,
                parent_ino: parent.ino,
            },
        )
        .map_err(|error| {
            HostError::io("recording what a move copied", std::io::Error::other(error))
        })?;
        self.0
            .write_all(b"\n")
            .map_err(|error| HostError::io("recording what a move copied", error))
    }

    fn reader(self) -> Result<BufReader<File>> {
        let mut file = self
            .0
            .into_inner()
            .map_err(|error| HostError::io("finishing a move's copy record", error.into_error()))?;
        file.seek(SeekFrom::Start(0))
            .map_err(|error| HostError::io("reading a move's copy record", error))?;
        Ok(BufReader::new(file))
    }
}

/// Count the entries observed left at the source, including their containing directories.
/// An unreadable or excessively deep directory counts once; it is never removed to count it.
fn entries_left(parent: &Dir, name: &OsStr, depth: usize) -> u64 {
    let meta = match parent.lstat(name) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return 0,
        Err(_) => return 1,
    };
    if !meta.is_dir() || depth >= WALK_DEPTH_MAX {
        return 1;
    }
    let Ok(dir) = parent.open_child(name) else {
        return 1;
    };
    let mut count = 1u64;
    let _ = dir.visit_names(&mut |child| {
        count = count.saturating_add(entries_left(&dir, child, depth + 1));
        true
    });
    count
}

impl Cleanup {
    fn new(parent: &Dir, name: &OsStr, is_dir: bool) -> Result<Self> {
        let parent = parent
            .try_clone()
            .map_err(|error| HostError::io("holding a directory", error))?;
        Ok(Self {
            parent,
            name: name.to_owned(),
            is_dir,
            armed: true,
        })
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if self.is_dir {
            let _ = remove_tree(&self.parent, &self.name, 0);
        } else {
            let _ = self.parent.unlink(&self.name);
        }
    }
}

/// Removes the entry `name` of `parent`: a file or a link at once, a directory with all that is in
/// it, never following a link.
pub(crate) fn remove_tree(parent: &Dir, name: &OsStr, depth: usize) -> Result<()> {
    let meta = parent
        .lstat(name)
        .map_err(|error| HostError::io("looking at what is to be removed", error))?;
    if !meta.is_dir() {
        return parent
            .unlink(name)
            .map_err(|error| HostError::io("removing a file", error));
    }
    if depth >= WALK_DEPTH_MAX {
        return Err(HostError::Unsupported(
            "a directory tree this deep is not removed in one step".to_owned(),
        ));
    }
    let child = parent
        .open_child(name)
        .map_err(|error| HostError::io("entering a directory to remove it", error))?;
    for entry in child
        .names()
        .map_err(|error| HostError::io("listing a directory to remove it", error))?
    {
        remove_tree(&child, &entry, depth + 1)?;
    }
    parent
        .rmdir(name)
        .map_err(|error| HostError::io("removing a directory", error))
}

impl Files {
    /// The files of a workspace, whose ignore rules are `ignore`, written only as `gates` allow.
    #[must_use]
    pub fn workspace(
        workspace: Workspace,
        ignore: Arc<IgnoreRules>,
        cache: Arc<HashCache>,
        limits: Limits,
        gates: Arc<GateState>,
    ) -> Self {
        Self::build(workspace, Some(ignore), cache, limits, gates, true)
    }

    /// A closed owned-data root is copied whole; project ignore files cannot hide its contents.
    pub(crate) fn owned_data(
        workspace: Workspace,
        cache: Arc<HashCache>,
        limits: Limits,
        gates: Arc<GateState>,
    ) -> Self {
        Self::build(workspace, None, cache, limits, gates, true)
    }

    /// An explicitly admitted path in the environment user's native namespace.
    pub(crate) fn machine(
        workspace: Workspace,
        cache: Arc<HashCache>,
        limits: Limits,
        gates: Arc<GateState>,
    ) -> Self {
        let mut files = Self::build(workspace, None, cache, limits, gates, true);
        files.machine_reach = true;
        files
    }

    fn require_reach(&self) -> Result<()> {
        if self.machine_reach
            && self.inner.gates.get().files_reach != orch_link_contract::policy::FileReach::Machine
        {
            return Err(HostError::FileReachDenied);
        }
        Ok(())
    }

    /// Blocking materialization clones retain destructive admission even if their caller is dropped.
    pub(crate) fn with_recorded_operation(
        mut self,
        lease: Arc<crate::state_store::DestructiveLease>,
    ) -> Self {
        self.recorded_operation = Some(lease);
        self
    }

    /// The files of a mount: listed and read as they are, with no ignore rules, and never written.
    #[must_use]
    pub fn mount(
        workspace: Workspace,
        cache: Arc<HashCache>,
        limits: Limits,
        gates: Arc<GateState>,
    ) -> Self {
        Self::build(workspace, None, cache, limits, gates, false)
    }

    fn build(
        workspace: Workspace,
        ignore: Option<Arc<IgnoreRules>>,
        cache: Arc<HashCache>,
        limits: Limits,
        gates: Arc<GateState>,
        writable: bool,
    ) -> Self {
        Self {
            recorded_operation: None,
            machine_reach: false,
            inner: Arc::new(Inner {
                workspace,
                ignore,
                cache,
                limits,
                gates,
                uploads: Uploads::new(),
                writable,
                relay: Arc::new(relay::Stages::default()),
            }),
        }
    }

    /// The root and the rules for walking from it.
    #[must_use]
    pub fn root(&self) -> &Workspace {
        &self.inner.workspace
    }

    /// The ignore rules, where there are any.
    #[must_use]
    pub fn ignore(&self) -> Option<&Arc<IgnoreRules>> {
        self.inner.ignore.as_ref()
    }

    /// The hashes remembered for the files of this workspace.
    #[must_use]
    pub fn hashes(&self) -> &Arc<HashCache> {
        &self.inner.cache
    }

    /// Captures only this root and its applicable ancestor rules, never omitted children.
    pub(crate) fn source_facts(
        &self,
        path: &RelPath,
        observed_at: Time,
    ) -> Result<orch_api_contract::workspace::FileSourceFacts> {
        use orch_api_contract::workspace::{
            FileInclusion, FileSourceFacts, FileSourceKind, FileSourcePolicy,
        };
        self.require_reach()?;
        let kind = if self.machine_reach {
            FileSourceKind::Machine
        } else if self.inner.ignore.is_some() {
            FileSourceKind::Workspace
        } else if self.inner.writable {
            FileSourceKind::OwnedData
        } else {
            FileSourceKind::Mount
        };
        let inclusion = if let Some(rules) = &self.inner.ignore {
            let stat = self.stat(path)?;
            let directory = if stat.entry.kind == DirEntryKind::Dir {
                path.clone()
            } else {
                path.parent().unwrap_or_else(RelPath::root)
            };
            let scope = rules
                .scope_at(self.root(), &directory)
                .ok_or_else(|| HostError::Ignored(path.as_str().to_owned()))?;
            if let Some(problem) = scope.problem() {
                return Err(HostError::Unsupported(problem.message()));
            }
            Some(FileInclusion {
                governing_rule_sources: scope.sources(),
                deeper_rules_override: true,
                parent_excluded: false,
                internal_rules_applied: true,
            })
        } else {
            None
        };
        Ok(FileSourceFacts {
            policy: FileSourcePolicy {
                kind,
                workspace_exclusions: self.inner.ignore.is_some(),
                writable: self.inner.writable,
            },
            inclusion,
            watch: None,
            observed_at,
        })
    }

    /// The limits in force.
    #[must_use]
    pub fn limits(&self) -> &Limits {
        &self.inner.limits
    }

    /// What the machine's owner lets work from outside do here.
    #[must_use]
    pub fn gates(&self) -> &Arc<GateState> {
        &self.inner.gates
    }

    /// Whether this is a workspace, which Orch writes, and not a mount.
    #[must_use]
    pub fn is_writable(&self) -> bool {
        self.inner.writable
    }

    fn ws(&self) -> &Workspace {
        &self.inner.workspace
    }

    /// Parses a path as the environment writes it.
    pub fn parse(&self, text: &str) -> Result<RelPath> {
        self.ws().parse(text)
    }

    /// Refuses unless Orch may change files here.
    fn require_write(&self) -> Result<()> {
        self.require_reach()?;
        if !self.inner.writable {
            return Err(HostError::Unsupported(
                "an attached mount is not written through Orch".to_owned(),
            ));
        }
        self.inner.gates.require_remote_write()
    }

    /// Refuses a path the ignore rules leave out, as it was spelled and as it really is.
    pub(crate) fn check_visible(
        &self,
        asked: &RelPath,
        located: &Located,
        is_dir: bool,
    ) -> Result<()> {
        self.require_reach()?;
        if asked.has_component(orch_agent_contract::session::INSTRUCTION_ROOT_MARKER)
            || located
                .real
                .has_component(orch_agent_contract::session::INSTRUCTION_ROOT_MARKER)
        {
            return Err(HostError::Ignored(
                "instruction-root control metadata is not workspace content".to_owned(),
            ));
        }
        let Some(rules) = &self.inner.ignore else {
            return Ok(());
        };
        let ignored = rules
            .check(self.ws(), asked, is_dir)
            .map_err(|problem| HostError::Unsupported(problem.message()))?;
        let real_ignored = &located.real != asked
            && rules
                .check(self.ws(), &located.real, is_dir)
                .map_err(|problem| HostError::Unsupported(problem.message()))?;
        if ignored || real_ignored {
            return Err(HostError::Ignored(format!(
                "{asked} is left out by the workspace's ignore rules"
            )));
        }
        Ok(())
    }

    fn entry_of(
        &self,
        path: &RelPath,
        name: &str,
        meta: &Meta,
        link_target: Option<String>,
    ) -> DirEntry {
        DirEntry {
            name: name.to_owned(),
            path: path.to_string(),
            kind: kind_of(meta.kind),
            size: size_of(meta),
            mtime: time_of(meta.mtime_ns),
            mode: meta.mode,
            link_target,
            cached: false,
        }
    }

    // ------------------------------------------------------------------ listing and stat

    /// Validates the same path/visibility as listing before its watch is installed.
    pub(crate) fn directory_location(&self, path: &RelPath) -> Result<DirectoryLocation> {
        let located = self.ws().locate(path, Locate::THROUGH)?;
        let meta = located
            .meta
            .ok_or_else(|| HostError::NotFound(format!("{path} is not there")))?;
        if !meta.is_dir() {
            return Err(HostError::NotFound(format!("{path} is not a directory")));
        }
        self.check_visible(path, &located, true)?;
        Ok(DirectoryLocation {
            path: located.real,
            device: meta.dev,
            node: meta.ino,
        })
    }

    /// Reads directory identity/stat evidence without enumerating children; equality is not proof
    /// that no native membership mutation occurred.
    pub(crate) fn directory_version(&self, path: &RelPath) -> Result<DirectoryVersion> {
        let located = self.ws().locate(path, Locate::THROUGH)?;
        let meta = located
            .meta
            .ok_or_else(|| HostError::NotFound(format!("{path} is not there")))?;
        if !meta.is_dir() {
            return Err(HostError::NotFound(format!("{path} is not a directory")));
        }
        self.check_visible(path, &located, true)?;
        Ok(DirectoryVersion {
            location: DirectoryLocation {
                path: located.real,
                device: meta.dev,
                node: meta.ino,
            },
            identity: meta.identity(),
        })
    }

    /// Streams visible children; a failed/replaced entry never becomes a successful omitted row.
    pub(crate) fn visit_directory(
        &self,
        path: &RelPath,
        visit: &mut dyn FnMut(DirEntry) -> Result<()>,
    ) -> Result<DirectoryVersion> {
        let mut stream = self.directory_stream(path)?;
        let before = stream.before.clone();
        for entry in &mut stream {
            visit(entry?)?;
        }
        Ok(before)
    }

    pub(crate) fn live_directory_stream(&self, path: &RelPath) -> Result<DirectoryStream> {
        let mut stream = self.directory_stream(path)?;
        // A live traversal reports an interval, not immutable membership of the whole tree.
        stream.verify_end = false;
        Ok(stream)
    }

    pub(crate) fn directory_stream(&self, path: &RelPath) -> Result<DirectoryStream> {
        let before = self.directory_version(path)?;
        let directory = self.listed_directory(path, &before.location)?;
        let names = directory
            .dir
            .names_stream()
            .map_err(|error| HostError::io(format!("listing {path}"), error))?;
        Ok(DirectoryStream {
            prefix: None,
            directory,
            names,
            before,
            done: false,
            verify_end: true,
            saw_vanished: false,
        })
    }

    pub(crate) fn listed_directory(
        &self,
        path: &RelPath,
        expected: &DirectoryLocation,
    ) -> Result<ListedDirectory> {
        let located = self.ws().locate(path, Locate::THROUGH)?;
        self.check_visible(path, &located, true)?;
        let dir = self.ws().open_dir(&located)?;
        let held = dir
            .stat_self()
            .map_err(|error| HostError::io(format!("checking {path}"), error))?;
        if expected.path != located.real || (expected.device, expected.node) != (held.dev, held.ino)
        {
            return Err(HostError::Changed(
                "the directory was replaced during its listing".to_owned(),
            ));
        }
        let scope = self
            .ignore()
            .map(|rules| {
                rules.scope_at(self.ws(), &located.real).ok_or_else(|| {
                    HostError::Ignored(format!(
                        "{path} is left out by the workspace's ignore rules"
                    ))
                })
            })
            .transpose()?;
        if let Some(problem) = scope.as_ref().and_then(crate::ignore::Scope::problem) {
            return Err(HostError::Unsupported(problem.message()));
        }
        Ok(ListedDirectory {
            files: self.clone(),
            path: path.clone(),
            real: located.real,
            dir,
            scope,
        })
    }

    /// Lists the directory at `path` (through a link, if it is one): at most
    /// [`orch_link_contract::commands::FS_LIST_MAX_ENTRIES`], directories first and then by name without regard to case.
    pub fn list(&self, path: &RelPath) -> Result<Listing> {
        crate::directory_pages::preview(self, path)
    }

    /// Describes the entry at `path`: what a listing says of it, the hash of its content where
    /// that is known, its media type and whether it is text. A link is described by what it
    /// leads to when that is a regular file.
    pub fn stat(&self, path: &RelPath) -> Result<FileStat> {
        let located = self.ws().locate(path, Locate::ENTRY)?;
        let meta = located
            .meta
            .ok_or_else(|| HostError::NotFound(format!("{path} is not there")))?;
        self.check_visible(path, &located, meta.is_dir())?;
        let name = located
            .name()
            .ok()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        if meta.is_dir() {
            let entry = self.entry_of(path, name, &meta, None);
            return Ok(FileStat {
                facts: None,
                entry,
                hash: None,
                media_type: media::DIRECTORY.to_owned(),
                is_text: false,
            });
        }
        if meta.is_symlink() {
            let link_target = located
                .parent
                .read_link(located.name()?)
                .ok()
                .map(|target| target.to_string_lossy().into_owned());
            if let Ok(target) = self.ws().locate(path, Locate::THROUGH)
                && target.meta.is_some_and(|found| found.is_file())
                && self.check_visible(path, &target, false).is_ok()
            {
                let (found, hash, media_type, is_text) = self.read_file_facts(&target, name)?;
                let entry = self.entry_of(
                    path,
                    name,
                    &Meta {
                        kind: Kind::Symlink,
                        ..found
                    },
                    link_target,
                );
                return Ok(FileStat {
                    facts: None,
                    entry,
                    hash,
                    media_type,
                    is_text,
                });
            }
            let entry = self.entry_of(path, name, &Meta { size: 0, ..meta }, link_target);
            return Ok(FileStat {
                facts: None,
                entry,
                hash: None,
                media_type: media::SYMLINK.to_owned(),
                is_text: false,
            });
        }
        if !meta.is_file() {
            let entry = self.entry_of(path, name, &meta, None);
            return Ok(FileStat {
                facts: None,
                entry,
                hash: None,
                media_type: media::UNKNOWN.to_owned(),
                is_text: false,
            });
        }
        let (found, hash, media_type, is_text) = self.read_file_facts(&located, name)?;
        Ok(FileStat {
            facts: None,
            entry: self.entry_of(path, name, &found, None),
            hash,
            media_type,
            is_text,
        })
    }

    /// The version, the known hash, the media type and the text-ness of the regular file `located`.
    fn read_file_facts(
        &self,
        located: &Located,
        name: &str,
    ) -> Result<(Meta, Option<Hash>, String, bool)> {
        let entry_name = located.name()?;
        let file = located
            .parent
            .open_read(entry_name)
            .map_err(|error| HostError::io(format!("opening {}", located.real), error))?;
        let meta = file_meta(&file)
            .map_err(|error| HostError::io(format!("looking at {}", located.real), error))?;
        let mut head = vec![0u8; SNIFF_BYTES];
        let count = read_at(&file, &mut head, 0)
            .map_err(|error| HostError::io(format!("reading {}", located.real), error))?;
        head.truncate(count);
        let hash = self.inner.cache.get(&located.real, &meta.identity());
        Ok((
            meta,
            hash,
            media::media_type(name, &head).to_owned(),
            media::is_text(&head),
        ))
    }

    // ------------------------------------------------------------------ reading

    /// Opens the regular file at `path`, through a link if it is one, and says which version it is.
    pub fn open_regular(&self, path: &RelPath) -> Result<Opened> {
        let located = self.ws().locate(path, Locate::THROUGH)?;
        let meta = located
            .meta
            .ok_or_else(|| HostError::NotFound(format!("{path} is not there")))?;
        self.check_visible(path, &located, meta.is_dir())?;
        if !meta.is_file() {
            return Err(HostError::Unsupported(format!(
                "{path} is not a regular file, and only those are read"
            )));
        }
        let file = located
            .parent
            .open_read(located.name()?)
            .map_err(|error| HostError::io(format!("opening {path}"), error))?;
        let meta =
            file_meta(&file).map_err(|error| HostError::io(format!("looking at {path}"), error))?;
        Ok(Opened {
            file: Arc::new(file),
            meta,
            real: located.real,
        })
    }

    /// The hash of an opened file: remembered if this very version was hashed before, otherwise
    /// computed, and checked not to have changed while it was read.
    pub async fn hash_opened(&self, opened: &Opened) -> Result<Hash> {
        let version = opened.meta.identity();
        if let Some(hash) = self.inner.cache.get(&opened.real, &version) {
            return Ok(hash);
        }
        let file = Arc::clone(&opened.file);
        let length = opened.meta.size;
        let hash = blocking(move || {
            let hash = hash_file_prefix(&file, length)
                .map_err(|error| HostError::io("reading a file to hash it", error))?;
            let after = file_meta(&file)
                .map_err(|error| HostError::io("looking at a file after hashing it", error))?;
            Ok((hash, after.identity()))
        })
        .await?;
        if hash.1 != version {
            return Err(HostError::Changed(format!(
                "{} changed while it was being read",
                opened.real
            )));
        }
        self.inner.cache.put(&opened.real, version, hash.0);
        Ok(hash.0)
    }

    /// Hashes the file at `path` and puts its content into the store unless the store holds it
    /// already. With `expect`, a file that is another version than that one is not sent.
    /// `max_bytes` can only narrow the host's own file limit.
    pub async fn fetch(
        &self,
        path: &RelPath,
        expect: Option<FileVersion>,
        max_bytes: Option<i64>,
        sink: &dyn BlobSink,
    ) -> Result<FsFetchResult> {
        if max_bytes.is_some_and(|limit| limit < 0) {
            return Err(HostError::Unsupported(
                "the file size limit must be zero or greater".to_owned(),
            ));
        }
        let limit = max_bytes
            .unwrap_or(self.inner.limits.max_blob_bytes)
            .min(self.inner.limits.max_blob_bytes);
        let this = self.clone();
        let asked = path.clone();
        let opened = blocking(move || this.open_regular(&asked)).await?;
        let size = i64::try_from(opened.meta.size).unwrap_or(i64::MAX);
        if let Some(expected) = expect
            && (expected.size != size || expected.mtime_ns != opened.meta.mtime_ns)
        {
            return Err(HostError::Changed(format!(
                "{path} is not the version that was asked for"
            )));
        }
        if size > limit {
            return Err(HostError::TooLarge {
                what: path.to_string(),
                size,
                limit,
            });
        }
        let hash = self.hash_opened(&opened).await?;
        let mut reader = FileReader::new(Arc::clone(&opened.file));
        let sent = self
            .inner
            .uploads
            .ensure(sink, hash, size, &mut reader)
            .await;
        let file = Arc::clone(&opened.file);
        let after = blocking(move || {
            file_meta(&file)
                .map_err(|error| HostError::io("looking at a file after sending it", error))
        })
        .await?;
        if after.identity() != opened.meta.identity() {
            return Err(HostError::Changed(format!(
                "{path} changed while it was being sent; try reading it again"
            )));
        }
        sent.map_err(blob_failure)?;
        Ok(FsFetchResult {
            minimum_reach: if self.machine_reach {
                orch_link_contract::policy::FileReach::Machine
            } else {
                orch_link_contract::policy::FileReach::Roots
            },
            hash,
            size,
            mtime_ns: opened.meta.mtime_ns,
        })
    }

    // ------------------------------------------------------------------ writing

    /// What is at the target of a write: its hash if it is a regular file, `None` if nothing is.
    fn current_hash(&self, parent: &Dir, name: &OsStr, real: &RelPath) -> Result<Option<Hash>> {
        let meta = match parent.lstat(name) {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(HostError::io(format!("looking at {real}"), error)),
        };
        if !meta.is_file() {
            return Err(HostError::Exists(format!(
                "{real} is there and is not a file"
            )));
        }
        let file = parent
            .open_read(name)
            .map_err(|error| HostError::io(format!("opening {real}"), error))?;
        let version = file_meta(&file)
            .map_err(|error| HostError::io(format!("looking at {real}"), error))?
            .identity();
        if let Some(hash) = self.inner.cache.get(real, &version) {
            return Ok(Some(hash));
        }
        let hash =
            hash_file(&file).map_err(|error| HostError::io(format!("reading {real}"), error))?;
        self.inner.cache.put(real, version, hash);
        Ok(Some(hash))
    }

    /// Whether the file at the target is the version the writer saw.
    fn matches_expected(
        &self,
        parent: &Dir,
        name: &OsStr,
        real: &RelPath,
        expected: Option<ExpectedHash>,
    ) -> Result<bool> {
        let Some(expected) = expected else {
            return Ok(true);
        };
        let current = self.current_hash(parent, name, real)?;
        Ok(match expected {
            ExpectedHash::Absent => current.is_none(),
            ExpectedHash::Is(hash) => current == Some(hash),
        })
    }

    fn stale(&self, path: &RelPath) -> HostError {
        let current = self.stat(path).ok().map(|mut stat| {
            if stat.hash.is_none() {
                stat.hash = self
                    .ws()
                    .locate(path, Locate::THROUGH)
                    .ok()
                    .and_then(|located| {
                        self.current_hash(&located.parent, located.name().ok()?, &located.real)
                            .ok()
                            .flatten()
                    });
            }
            Box::new(stat)
        });
        HostError::Stale { current }
    }

    /// Writes the content `blob` holds to the file at `path`, creating the directories above it.
    /// With `expected` set, only when the file there is that version.
    pub async fn write(
        &self,
        path: &RelPath,
        blob: Hash,
        mode: Option<u32>,
        expected: Option<ExpectedHash>,
        source: &dyn BlobSource,
    ) -> Result<FileStat> {
        self.require_write()?;
        let this = self.clone();
        let asked = path.clone();
        let prepared = blocking(move || {
            let located = this.ws().locate(&asked, Locate::FOR_WRITE)?;
            if located.name.is_none() {
                return Err(HostError::Unsupported(
                    "the workspace root is not a file".to_owned(),
                ));
            }
            this.check_visible(&asked, &located, false)?;
            if located.meta.is_some_and(|meta| meta.is_dir()) {
                return Err(HostError::Exists(format!("{asked} is a directory")));
            }
            let name = located.name()?.to_owned();
            if !this.matches_expected(&located.parent, &name, &located.real, expected)? {
                return Err(this.stale(&asked));
            }
            let existing_mode = located.meta.map(|meta| meta.mode);
            Ok((located.parent, name, located.real, existing_mode))
        })
        .await?;
        let (parent, name, real, existing_mode) = prepared;

        let temp = temp_name();
        let file = parent
            .create_new(&temp, NEW_FILE_MODE)
            .map_err(|error| HostError::io(format!("receiving {path}"), error))?;
        let mut cleanup = Cleanup::new(&parent, &temp, false)?;
        let file = Arc::new(file);
        let mut writer = FileWriter::new(Arc::clone(&file));
        download_checked(source, blob, &mut writer)
            .await
            .map_err(blob_failure)?;

        let this = self.clone();
        let asked = path.clone();
        let finished = Arc::clone(&file);
        let stat = blocking(move || {
            let bits = mode
                .map(|bits| bits & WRITABLE_MODE_BITS)
                .or_else(|| existing_mode.map(|bits| bits & WRITABLE_MODE_BITS));
            if let Some(bits) = bits {
                set_file_mode(&finished, bits).map_err(|error| {
                    HostError::io("setting the permissions of a new file", error)
                })?;
            }
            finished
                .sync_all()
                .map_err(|error| HostError::io(format!("flushing {asked}"), error))?;
            // The version is checked once more as late as it can be: between here and the rename is
            // the only moment another writer could still get in.
            if !this.matches_expected(&parent, &name, &real, expected)? {
                return Err(this.stale(&asked));
            }
            let replace = !matches!(expected, Some(ExpectedHash::Absent));
            parent
                .rename_to(&temp, &parent, &name, replace)
                .map_err(|error| {
                    if error.kind() == std::io::ErrorKind::AlreadyExists {
                        this.stale(&asked)
                    } else {
                        HostError::io(format!("putting {asked} in place"), error)
                    }
                })?;
            cleanup.disarm();
            let _ = parent.sync();
            let after = file_meta(&finished)
                .map_err(|error| HostError::io(format!("looking at {asked}"), error))?;
            this.inner.cache.put(&real, after.identity(), blob);
            this.note_orch_write(&real);
            let mut stat = this.stat(&asked)?;
            stat.hash = Some(blob);
            Ok(stat)
        })
        .await?;
        Ok(stat)
    }

    /// Makes the directory at `path`, and the directories above it that are missing. A directory
    /// that is there already is not an error.
    pub fn make_dir(&self, path: &RelPath) -> Result<FileStat> {
        self.require_write()?;
        let located = self.ws().locate(path, Locate::FOR_CREATE)?;
        if located.name.is_none() {
            return self.stat(path);
        }
        self.check_visible(path, &located, true)?;
        match located.meta {
            Some(meta) if meta.is_dir() => {}
            Some(_) => {
                return Err(HostError::Exists(format!(
                    "{path} is there and is not a directory"
                )));
            }
            None => located
                .parent
                .mkdir(located.name()?, NEW_DIR_MODE)
                .map_err(|error| HostError::io(format!("making {path}"), error))?,
        }
        self.note_orch_write(&located.real);
        self.stat(path)
    }

    /// Renames the entry at `from` to `to`, which must not exist. A link is renamed, not what it
    /// leads to.
    pub fn rename(&self, from: &RelPath, to: &RelPath) -> Result<FileRenameResult> {
        self.rename_into(from, self, to)
    }

    /// Both native roots retain their independent mutation gates.
    pub(crate) fn rename_into(
        &self,
        from: &RelPath,
        destination: &Self,
        to: &RelPath,
    ) -> Result<FileRenameResult> {
        self.require_write()?;
        destination.require_write()?;
        let source = self.ws().locate(from, Locate::ENTRY)?;
        let source_meta = source
            .meta
            .ok_or_else(|| HostError::NotFound(format!("{from} is not there")))?;
        let source_name = source.name()?.to_owned();
        self.check_visible(from, &source, source_meta.is_dir())?;
        let target = destination.ws().locate(to, Locate::ENTRY)?;
        let target_name = target
            .name()
            .map_err(|_| HostError::Exists("the workspace root is there".to_owned()))?
            .to_owned();
        destination.check_visible(to, &target, source_meta.is_dir())?;
        if source_meta.is_dir()
            && target
                .real
                .under(destination.ws().root_path())
                .starts_with(source.real.under(self.ws().root_path()))
        {
            return Err(HostError::Exists(format!(
                "{from} cannot be moved into itself"
            )));
        }
        let mut replace = false;
        if let Some(there) = target.meta {
            // On a file system that does not tell case apart, a name changed only in case is the
            // same file under a new spelling, and that is allowed.
            // Where the system numbers no files, the same directory and the same name but for case
            // is the same file.
            let same_file = if there.ino != crate::platform::FileNumber::ZERO {
                there.dev == source_meta.dev && there.ino == source_meta.ino
            } else {
                source.real.parent() == target.real.parent()
                    && source_name.to_string_lossy().to_lowercase()
                        == target_name.to_string_lossy().to_lowercase()
            };
            if !same_file || self.ws().case_sensitive() {
                return Err(HostError::Exists(format!("{to} is there already")));
            }
            replace = true;
        }
        match source
            .parent
            .rename_to(&source_name, &target.parent, &target_name, replace)
        {
            Ok(()) => {}
            Err(error) if is_cross_device(&error) => {
                let (stat, journal) = self.copy_for_move_into(from, destination, to)?;
                let kept_entries = self.remove_copied(from, journal)?;
                return Ok(FileRenameResult { stat, kept_entries });
            }
            Err(error) => return Err(HostError::io(format!("renaming {from}"), error)),
        }
        self.inner.cache.forget(&source.real);
        destination.note_orch_write(&target.real);
        Ok(FileRenameResult {
            stat: destination.stat(to)?,
            kept_entries: 0,
        })
    }

    // Used only by the unit cases below, which run on Unix.
    #[cfg(all(test, unix))]
    fn copy_for_move(&self, from: &RelPath, to: &RelPath) -> Result<(FileStat, CopyJournal)> {
        self.copy_for_move_into(from, self, to)
    }

    fn copy_for_move_into(
        &self,
        from: &RelPath,
        destination: &Self,
        to: &RelPath,
    ) -> Result<(FileStat, CopyJournal)> {
        let mut journal = CopyJournal::new()?;
        let stat = self.copy_recorded(from, destination, to, Some(&mut journal))?;
        Ok((stat, journal))
    }

    fn remove_copied(&self, from: &RelPath, journal: CopyJournal) -> Result<u64> {
        for line in journal.reader()?.lines() {
            crate::error::check_cancelled()?;
            let line =
                line.map_err(|error| HostError::io("reading a move's copy record", error))?;
            let record: CopyRecord = serde_json::from_str(&line).map_err(|error| {
                HostError::io("reading a move's copy record", std::io::Error::other(error))
            })?;
            // A source without a stable file identity cannot be proved to be this copy.
            // Leave it available at its old name and include it in the returned count.
            if record.meta.ino == crate::platform::FileNumber::ZERO
                || record.parent_ino == crate::platform::FileNumber::ZERO
            {
                continue;
            }
            let path = self.parse(&record.path)?;
            let Ok(located) = self.ws().locate(&path, Locate::ENTRY) else {
                continue;
            };
            let Some(meta) = located.meta else {
                continue;
            };
            let Ok(parent) = located.parent.stat_self() else {
                continue;
            };
            if parent.dev != record.parent_dev
                || parent.ino != record.parent_ino
                || meta.kind != record.meta.kind
            {
                continue;
            }
            let same = if meta.is_dir() {
                meta.dev == record.meta.dev && meta.ino == record.meta.ino
            } else {
                meta.identity() == record.meta.identity()
            };
            if !same {
                continue;
            }
            // A writer can still change this entry between this last check and its unlink.
            // Never recurse here: uncopied, changed and newly created children must survive.
            let removed = if meta.is_dir() {
                located.parent.rmdir(located.name()?)
            } else {
                located.parent.unlink(located.name()?)
            };
            if removed.is_ok() {
                self.inner.cache.forget(&located.real);
            }
        }
        let source = match self.ws().locate(from, Locate::ENTRY) {
            Ok(source) => source,
            Err(HostError::NotFound(_)) => return Ok(0),
            Err(error) => return Err(error),
        };
        Ok(entries_left(&source.parent, source.name()?, 0))
    }

    /// Removes the entry at `path`; a directory with what is in it only if `recursive` is set. A
    /// link is removed, not what it leads to.
    pub fn remove(&self, path: &RelPath, recursive: bool) -> Result<()> {
        self.require_write()?;
        self.remove_checked(path, recursive)
    }

    fn remove_checked(&self, path: &RelPath, recursive: bool) -> Result<()> {
        let located = self.ws().locate(path, Locate::ENTRY)?;
        let meta = located
            .meta
            .ok_or_else(|| HostError::NotFound(format!("{path} is not there")))?;
        let name = located.name()?;
        self.check_visible(path, &located, meta.is_dir())?;
        if meta.is_dir() {
            if recursive {
                remove_tree(&located.parent, name, 0)?;
            } else {
                located
                    .parent
                    .rmdir(name)
                    .map_err(|error| HostError::io(format!("removing {path}"), error))?;
            }
        } else {
            located
                .parent
                .unlink(name)
                .map_err(|error| HostError::io(format!("removing {path}"), error))?;
        }
        self.inner.cache.forget(&located.real);
        Ok(())
    }

    /// Copies the entry at `from` to `to`, which must not exist: a file, or a directory with what
    /// is in it that the ignore rules do not leave out. The copy appears whole or not at all.
    pub fn copy(&self, from: &RelPath, to: &RelPath) -> Result<FileStat> {
        self.copy_into(from, self, to)
    }

    /// The source needs read reach; only the independently admitted destination needs write reach.
    pub(crate) fn copy_into(
        &self,
        from: &RelPath,
        destination: &Self,
        to: &RelPath,
    ) -> Result<FileStat> {
        self.copy_recorded(from, destination, to, None)
    }

    fn copy_recorded(
        &self,
        from: &RelPath,
        destination: &Self,
        to: &RelPath,
        journal: Option<&mut CopyJournal>,
    ) -> Result<FileStat> {
        self.require_reach()?;
        destination.require_write()?;
        let source = self.ws().locate(from, Locate::ENTRY)?;
        let source_meta = source
            .meta
            .ok_or_else(|| HostError::NotFound(format!("{from} is not there")))?;
        let source_name = source.name()?.to_owned();
        self.check_visible(from, &source, source_meta.is_dir())?;
        let target = destination.ws().locate(to, Locate::ENTRY)?;
        let target_name = target
            .name()
            .map_err(|_| HostError::Exists("the workspace root is there".to_owned()))?
            .to_owned();
        destination.check_visible(to, &target, source_meta.is_dir())?;
        if target.meta.is_some() {
            return Err(HostError::Exists(format!("{to} is there already")));
        }
        if source_meta.is_dir()
            && target
                .real
                .under(destination.ws().root_path())
                .starts_with(source.real.under(self.ws().root_path()))
        {
            return Err(HostError::Exists(format!(
                "{from} cannot be copied into itself"
            )));
        }
        let scope = match (&self.inner.ignore, source_meta.is_dir()) {
            (Some(rules), true) => rules.scope_at(self.ws(), &source.real),
            _ => None,
        };
        let temp = temp_name();
        let mut cleanup = Cleanup::new(&target.parent, &temp, source_meta.is_dir())?;
        // A move streams between local filesystems, without storing a blob on the server.
        let moving = journal.is_some();
        let mut budget = (!moving).then(|| Budget {
            left: self
                .inner
                .limits
                .max_blob_bytes
                .min(destination.inner.limits.max_blob_bytes),
            limit: self
                .inner
                .limits
                .max_blob_bytes
                .min(destination.inner.limits.max_blob_bytes),
            what: from.to_string(),
        });
        self.copy_entry(
            &source.parent,
            &source_name,
            &source_meta,
            &source.real,
            scope.as_ref(),
            &target.parent,
            &temp,
            0,
            &mut budget,
            journal,
        )?;
        target
            .parent
            .rename_to(&temp, &target.parent, &target_name, false)
            .map_err(|error| HostError::io(format!("putting the copy {to} in place"), error))?;
        cleanup.disarm();
        if moving {
            target
                .parent
                .sync()
                .map_err(|error| HostError::io("flushing the destination of a move", error))?;
        } else {
            let _ = target.parent.sync();
        }
        destination.note_orch_write(&target.real);
        destination.stat(to)
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "a recursive copy carries its whole position with it"
    )]
    fn copy_entry(
        &self,
        from_dir: &Dir,
        from_name: &OsStr,
        meta: &Meta,
        real: &RelPath,
        scope: Option<&crate::ignore::Scope>,
        to_dir: &Dir,
        to_name: &OsStr,
        depth: usize,
        budget: &mut Option<Budget>,
        mut journal: Option<&mut CopyJournal>,
    ) -> Result<()> {
        if let Some(problem) = scope.and_then(crate::ignore::Scope::problem) {
            return Err(HostError::Unsupported(problem.message()));
        }
        match meta.kind {
            Kind::File => {
                let source = from_dir
                    .open_read(from_name)
                    .map_err(|error| HostError::io(format!("opening {real}"), error))?;
                let before = file_meta(&source)
                    .map_err(|error| HostError::io(format!("looking at {real}"), error))?;
                if !before.is_file() {
                    return Err(HostError::Changed(format!(
                        "{real} changed before it was copied"
                    )));
                }
                if let Some(budget) = budget {
                    budget.take(before.size)?;
                }
                let target = to_dir
                    .create_new(to_name, before.mode & WRITABLE_MODE_BITS)
                    .map_err(|error| HostError::io("making the copy of a file", error))?;
                let mut offset = 0u64;
                let mut buffer = crate::blobs::scratch(before.size, COPY_CHUNK_BYTES);
                loop {
                    crate::error::check_cancelled()?;
                    let count = read_at(&source, &mut buffer, offset)
                        .map_err(|error| HostError::io(format!("reading {real}"), error))?;
                    if count == 0 {
                        break;
                    }
                    let mut written = 0usize;
                    while written < count {
                        let step =
                            write_at(&target, &buffer[written..count], offset + written as u64)
                                .map_err(|error| {
                                    HostError::io("writing the copy of a file", error)
                                })?;
                        if step == 0 {
                            return Err(HostError::io(
                                "writing the copy of a file",
                                std::io::Error::from(std::io::ErrorKind::WriteZero),
                            ));
                        }
                        written += step;
                    }
                    offset += count as u64;
                }
                let _ = target.set_modified(
                    std::time::UNIX_EPOCH
                        + std::time::Duration::from_nanos(
                            u64::try_from(before.mtime_ns).unwrap_or(0),
                        ),
                );
                target
                    .sync_all()
                    .map_err(|error| HostError::io("flushing a copied file", error))?;
                if let Some(journal) = journal {
                    let after = file_meta(&source)
                        .map_err(|error| HostError::io(format!("looking at {real}"), error))?;
                    if before.identity() == after.identity() {
                        journal.record(real, before, from_dir)?;
                    }
                }
                Ok(())
            }
            Kind::Symlink => {
                let target = from_dir
                    .read_link(from_name)
                    .map_err(|error| HostError::io(format!("reading the link {real}"), error))?;
                to_dir
                    .symlink(&target, to_name)
                    .map_err(|error| HostError::io("making the copy of a link", error))?;
                if let Some(journal) = journal
                    && from_dir
                        .lstat(from_name)
                        .is_ok_and(|after| after.identity() == meta.identity())
                {
                    journal.record(real, *meta, from_dir)?;
                }
                Ok(())
            }
            Kind::Dir => {
                if depth >= WALK_DEPTH_MAX {
                    return Err(HostError::Unsupported(
                        "a directory tree this deep is not copied".to_owned(),
                    ));
                }
                to_dir
                    .mkdir(to_name, COPYING_DIR_MODE)
                    .map_err(|error| HostError::io("making the copy of a directory", error))?;
                let from_child = from_dir
                    .open_child(from_name)
                    .map_err(|error| HostError::io(format!("entering {real}"), error))?;
                let opened = from_child
                    .stat_self()
                    .map_err(|error| HostError::io(format!("looking at {real}"), error))?;
                let to_child = to_dir
                    .open_child(to_name)
                    .map_err(|error| HostError::io("entering the copy of a directory", error))?;
                let mut failure = None;
                from_child
                    .visit_names(&mut |name| {
                        let copied = (|| -> Result<()> {
                            let Some(text) = name.to_str() else {
                                return Ok(());
                            };
                            if is_internal_name(text) {
                                return Ok(());
                            }
                            let Ok(child_real) = real.join(text) else {
                                return Ok(());
                            };
                            let Ok(child_meta) = from_child.lstat(name) else {
                                return Ok(());
                            };
                            if let Some(scope) = scope
                                && scope.is_ignored(&child_real, child_meta.is_dir())
                            {
                                return Ok(());
                            }
                            let child_scope = match (scope, child_meta.is_dir()) {
                                (Some(scope), true) => Some(scope.enter(
                                    &child_real,
                                    &from_child.open_child(name).map_err(|error| {
                                        HostError::io(format!("entering {child_real}"), error)
                                    })?,
                                )),
                                _ => None,
                            };
                            self.copy_entry(
                                &from_child,
                                name,
                                &child_meta,
                                &child_real,
                                child_scope.as_ref(),
                                &to_child,
                                name,
                                depth + 1,
                                budget,
                                journal.as_deref_mut(),
                            )
                        })();
                        if let Err(error) = copied {
                            failure = Some(error);
                            false
                        } else {
                            true
                        }
                    })
                    .map_err(|error| HostError::io(format!("listing {real}"), error))?;
                if let Some(error) = failure {
                    return Err(error);
                }
                let _ = to_dir.set_mode(to_name, meta.mode & WRITABLE_MODE_BITS);
                let _ = to_dir.set_mtime(to_name, meta.mtime_ns);
                to_child
                    .sync()
                    .map_err(|error| HostError::io("flushing a copied directory", error))?;
                if let Some(journal) = journal {
                    journal.record(real, opened, from_dir)?;
                }
                Ok(())
            }
            Kind::Other => Ok(()),
        }
    }
}

/// How many bytes a copy may still move before it passes what Orch stores.
struct Budget {
    left: i64,
    limit: i64,
    what: String,
}

impl Budget {
    fn take(&mut self, bytes: u64) -> Result<()> {
        let bytes = i64::try_from(bytes).unwrap_or(i64::MAX);
        self.left = self.left.saturating_sub(bytes);
        if self.left < 0 {
            return Err(HostError::TooLarge {
                what: self.what.clone(),
                size: self.limit - self.left,
                limit: self.limit,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;
    use crate::blobs::MemoryBlobs;
    use crate::environment::Gates;
    use crate::paths::PathStyle;
    use std::path::Path;

    struct Fixture {
        _root: tempfile::TempDir,
        dir: std::path::PathBuf,
        files: Files,
        blobs: MemoryBlobs,
    }

    fn fixture_with(patterns: &[&str], gates: Gates) -> Fixture {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().canonicalize().unwrap();
        let ws = Workspace::open(&dir, &[], PathStyle::Posix, true).unwrap();
        let rules = Arc::new(IgnoreRules::new(
            &patterns.iter().map(|p| (*p).to_owned()).collect::<Vec<_>>(),
            true,
        ));
        let files = Files::workspace(
            ws,
            rules,
            Arc::new(HashCache::new()),
            Limits::default(),
            Arc::new(GateState::new(gates)),
        );
        Fixture {
            _root: root,
            dir,
            files,
            blobs: MemoryBlobs::new(),
        }
    }

    fn fixture() -> Fixture {
        fixture_with(&[], Gates::OPEN)
    }

    fn path(text: &str) -> RelPath {
        RelPath::parse(text, PathStyle::Posix).unwrap()
    }

    fn read(dir: &Path, name: &str) -> String {
        std::fs::read_to_string(dir.join(name)).unwrap()
    }

    #[test]
    fn an_enumerated_name_that_vanishes_stays_marked_and_excluded_names_stay_private() {
        for verify_end in [true, false] {
            let f = fixture_with(&["hidden/"], Gates::OPEN);
            std::fs::create_dir(f.dir.join("hidden")).unwrap();
            for name in ["vanishing", "readable"] {
                std::fs::write(f.dir.join(name), name).unwrap();
            }
            let mut stream = f.files.directory_stream(&RelPath::root()).unwrap();
            stream.verify_end = verify_end;
            let names: Vec<_> = stream.names.by_ref().collect();
            std::fs::remove_file(f.dir.join("vanishing")).unwrap();
            std::fs::remove_dir(f.dir.join("hidden")).unwrap();
            stream.names = Box::new(names.into_iter());
            let rows = serde_json::to_value(stream.collect::<Result<Vec<_>>>().unwrap()).unwrap();
            let rows = rows.as_array().unwrap();
            assert_eq!(rows.len(), 2);
            assert!(
                rows.iter()
                    .any(|row| row["name"] == "vanishing" && row["type"] == "vanished")
            );
            assert!(
                rows.iter()
                    .any(|row| row["name"] == "readable" && row["type"] == "file")
            );
        }
    }

    #[test]
    fn a_listing_has_directories_first_then_names_without_regard_to_case_and_marks_links() {
        let f = fixture();
        std::fs::create_dir_all(f.dir.join("Zeta")).unwrap();
        std::fs::create_dir_all(f.dir.join("alpha")).unwrap();
        std::fs::write(f.dir.join("b.txt"), "bb").unwrap();
        std::fs::write(f.dir.join("A.txt"), "a").unwrap();
        std::os::unix::fs::symlink("b.txt", f.dir.join("link")).unwrap();
        let listing = f.files.list(&RelPath::root()).unwrap();
        let names: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["alpha", "Zeta", "A.txt", "b.txt", "link"]);
        assert!(!listing.truncated);
        let link = listing.entries.iter().find(|e| e.name == "link").unwrap();
        assert_eq!(link.kind, DirEntryKind::Symlink);
        assert_eq!(link.link_target.as_deref(), Some("b.txt"));
        assert_eq!(
            link.size, 2,
            "a link to a file shows the version of the file, which is what a read of it will be"
        );
    }

    #[test]
    fn a_source_policy_describes_the_native_mount_or_owned_root_without_workspace_rules() {
        use orch_api_contract::workspace::FileSourceKind;
        let f = fixture_with(&["*.key"], Gates::OPEN);
        std::fs::write(f.dir.join("file.key"), "kept outside workspace policy").unwrap();
        let at = Time::new(chrono::Utc::now());
        let workspace = f.files.source_facts(&RelPath::root(), at).unwrap();
        assert_eq!(workspace.policy.kind, FileSourceKind::Workspace);
        assert!(workspace.policy.workspace_exclusions);
        let mounted = Files::mount(
            Workspace::open(&f.dir, &[], PathStyle::Posix, true).unwrap(),
            Arc::new(HashCache::new()),
            Limits::default(),
            Arc::new(GateState::new(Gates::OPEN)),
        );
        let mount = mounted.source_facts(&RelPath::root(), at).unwrap();
        assert_eq!(mount.policy.kind, FileSourceKind::Mount);
        assert!(!mount.policy.writable);
        assert!(!mount.policy.workspace_exclusions);
        let owned = Files::owned_data(
            Workspace::open(&f.dir, &[], PathStyle::Posix, true).unwrap(),
            Arc::new(HashCache::new()),
            Limits::default(),
            Arc::new(GateState::new(Gates::OPEN)),
        );
        let policy = owned.source_facts(&RelPath::root(), at).unwrap().policy;
        assert_eq!(policy.kind, FileSourceKind::OwnedData);
        assert!(policy.writable);
        assert!(!policy.workspace_exclusions);
        assert!(mounted.stat(&path("file.key")).is_ok());
    }

    #[test]
    fn a_listing_stops_at_five_thousand_entries_and_says_so() {
        let f = fixture();
        for n in 0..5001 {
            std::fs::write(f.dir.join(format!("f{n:05}")), "").unwrap();
        }
        let listing = f.files.list(&RelPath::root()).unwrap();
        assert_eq!(listing.entries.len(), 5000);
        assert!(listing.truncated);
    }

    #[test]
    fn an_ignored_file_is_neither_listed_nor_readable_nor_writable_and_a_link_does_not_lead_to_it()
    {
        let f = fixture_with(&["secret/", "*.key"], Gates::OPEN);
        std::fs::create_dir_all(f.dir.join("secret")).unwrap();
        std::fs::write(f.dir.join("secret/token"), "t").unwrap();
        std::fs::write(f.dir.join("id.key"), "k").unwrap();
        std::fs::write(f.dir.join("shown.txt"), "s").unwrap();
        std::os::unix::fs::symlink("secret/token", f.dir.join("innocent")).unwrap();
        let names: Vec<String> = f
            .files
            .list(&RelPath::root())
            .unwrap()
            .entries
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, ["innocent", "shown.txt"]);
        for hidden in ["secret", "secret/token", "id.key"] {
            assert!(
                matches!(f.files.stat(&path(hidden)), Err(HostError::Ignored(_))),
                "{hidden} must not be described"
            );
        }
        assert!(matches!(
            f.files.list(&path("secret")),
            Err(HostError::Ignored(_))
        ));
        assert!(matches!(
            f.files.open_regular(&path("id.key")),
            Err(HostError::Ignored(_))
        ));
        assert!(
            matches!(
                f.files.open_regular(&path("innocent")),
                Err(HostError::Ignored(_))
            ),
            "a link cannot be used to read what is left out"
        );
        let blob = f.blobs.insert(&b"new"[..]);
        let written = block_on(f.files.write(&path("id.key"), blob, None, None, &f.blobs));
        assert!(matches!(written, Err(HostError::Ignored(_))));
        assert!(matches!(
            f.files.make_dir(&path("secret/new")),
            Err(HostError::Ignored(_))
        ));
        assert!(matches!(
            f.files.rename(&path("shown.txt"), &path("moved.key")),
            Err(HostError::Ignored(_))
        ));
        assert_eq!(read(&f.dir, "id.key"), "k");
    }

    /// Runs one future to its end on a runtime of its own, for the tests of the parts that are async.
    fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }

    #[test]
    fn a_stat_tells_the_media_type_and_whether_the_file_is_text_and_a_hash_only_when_one_is_known()
    {
        let f = fixture();
        std::fs::write(f.dir.join("notes.md"), "# hello\n").unwrap();
        std::fs::write(f.dir.join("blob.bin"), [0u8, 1, 2, 3]).unwrap();
        std::fs::create_dir(f.dir.join("sub")).unwrap();
        let notes = f.files.stat(&path("notes.md")).unwrap();
        assert_eq!(notes.media_type, "text/markdown");
        assert!(notes.is_text);
        assert_eq!(notes.hash, None, "nothing hashed it yet");
        assert_eq!(notes.entry.size, 8);
        let blob = f.files.stat(&path("blob.bin")).unwrap();
        assert!(!blob.is_text);
        assert_eq!(
            f.files.stat(&path("sub")).unwrap().media_type,
            "inode/directory"
        );
        assert!(matches!(
            f.files.stat(&path("missing")),
            Err(HostError::NotFound(_))
        ));
    }

    #[test]
    fn fetching_a_file_uploads_only_what_the_store_lacks_and_refuses_another_version() {
        let f = fixture();
        std::fs::write(f.dir.join("a.txt"), "first content").unwrap();
        let result = block_on(f.files.fetch(&path("a.txt"), None, None, &f.blobs)).unwrap();
        assert_eq!(result.hash, Hash::of(b"first content"));
        assert_eq!(f.blobs.uploads(), vec![result.hash]);
        // The same content again is not uploaded again, and the hash is now known to a stat.
        block_on(f.files.fetch(&path("a.txt"), None, None, &f.blobs)).unwrap();
        assert_eq!(f.blobs.uploads().len(), 1);
        assert_eq!(
            f.files.stat(&path("a.txt")).unwrap().hash,
            Some(result.hash)
        );
        // A file that is another version than the one asked for is not sent.
        let wrong = FileVersion {
            size: result.size + 1,
            mtime_ns: result.mtime_ns,
        };
        assert!(matches!(
            block_on(f.files.fetch(&path("a.txt"), Some(wrong), None, &f.blobs)),
            Err(HostError::Changed(_))
        ));
        let right = FileVersion {
            size: result.size,
            mtime_ns: result.mtime_ns,
        };
        assert!(block_on(f.files.fetch(&path("a.txt"), Some(right), None, &f.blobs)).is_ok());
    }

    #[test]
    fn a_file_over_the_size_limit_is_listed_and_not_read() {
        let mut f = fixture();
        let limits = Limits {
            max_blob_bytes: 4,
            ..Limits::default()
        };
        let ws = Workspace::open(&f.dir, &[], PathStyle::Posix, true).unwrap();
        f.files = Files::workspace(
            ws,
            Arc::new(IgnoreRules::new(&[], true)),
            Arc::new(HashCache::new()),
            limits,
            Arc::new(GateState::new(Gates::OPEN)),
        );
        std::fs::write(f.dir.join("big"), "123456789").unwrap();
        assert_eq!(f.files.list(&RelPath::root()).unwrap().entries.len(), 1);
        assert!(matches!(
            block_on(f.files.fetch(&path("big"), None, None, &f.blobs)),
            Err(HostError::TooLarge { .. })
        ));
        assert!(
            matches!(
                block_on(f.files.fetch(&path("big"), None, Some(100), &f.blobs)),
                Err(HostError::TooLarge {
                    size: 9,
                    limit: 4,
                    ..
                })
            ),
            "a caller cannot raise the native file limit"
        );
        assert!(f.blobs.uploads().is_empty());
    }

    struct GrowingSink<'a> {
        file: std::path::PathBuf,
        blobs: &'a MemoryBlobs,
    }

    #[async_trait::async_trait]
    impl BlobSink for GrowingSink<'_> {
        async fn missing(&self, hashes: &[Hash]) -> std::result::Result<Vec<Hash>, BlobError> {
            self.blobs.missing(hashes).await
        }

        async fn put(
            &self,
            hash: Hash,
            size: i64,
            source: &mut dyn crate::blobs::BlobReader,
        ) -> std::result::Result<(), BlobError> {
            use std::io::Write;
            assert_eq!(size, 4, "the upload stays bounded to the captured size");
            std::fs::OpenOptions::new()
                .append(true)
                .open(&self.file)
                .and_then(|mut file| file.write_all(b"grew"))
                .map_err(|error| BlobError::Local(error.to_string()))?;
            self.blobs.put(hash, size, source).await
        }
    }

    #[test]
    fn a_file_that_grows_during_upload_is_not_returned_as_a_successful_attachment()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let f = fixture();
        let file = f.dir.join("result.bin");
        std::fs::write(&file, b"1234")?;
        let sink = GrowingSink {
            file: file.clone(),
            blobs: &f.blobs,
        };
        let result = block_on(f.files.fetch(&path("result.bin"), None, Some(4), &sink));
        let Err(HostError::Changed(detail)) = result else {
            panic!("the changed file must not be acknowledged: {result:?}");
        };
        assert!(detail.contains("result.bin") && detail.contains("try reading it again"));
        assert_eq!(std::fs::read(file)?, b"1234grew");
        let uploaded = f
            .blobs
            .get_bytes(&Hash::of(b"1234"))
            .ok_or("the captured content is missing")?;
        assert_eq!(uploaded.as_ref(), b"1234");
        assert!(!f.blobs.holds(&Hash::of(b"1234grew")));
        Ok(())
    }

    #[test]
    fn a_write_replaces_the_file_whole_and_a_write_on_a_stale_version_is_refused_and_changes_nothing()
     {
        let f = fixture();
        std::fs::write(f.dir.join("doc.txt"), "version one").unwrap();
        let one = Hash::of(b"version one");
        let two_blob = f.blobs.insert(&b"version two"[..]);
        let three_blob = f.blobs.insert(&b"version three"[..]);

        // Written on the version the editor loaded: accepted, and the answer knows the hash.
        let stat = block_on(f.files.write(
            &path("doc.txt"),
            two_blob,
            None,
            Some(ExpectedHash::Is(one)),
            &f.blobs,
        ))
        .unwrap();
        assert_eq!(read(&f.dir, "doc.txt"), "version two");
        assert_eq!(stat.hash, Some(two_blob));

        // The same writer, still on version one, is refused; the file stays as the other left it.
        let refused = block_on(f.files.write(
            &path("doc.txt"),
            three_blob,
            None,
            Some(ExpectedHash::Is(one)),
            &f.blobs,
        ));
        match refused {
            Err(HostError::Stale {
                current: Some(current),
            }) => assert_eq!(current.entry.size, 11, "with the file as it stands"),
            other => panic!("expected a stale refusal, got {other:?}"),
        }
        assert_eq!(read(&f.dir, "doc.txt"), "version two");
        let leftovers: Vec<_> = std::fs::read_dir(&f.dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(
            leftovers.len(),
            1,
            "no half-written file is left beside it: {leftovers:?}"
        );

        // "Must not exist" holds only for a file that is not there.
        let absent = block_on(f.files.write(
            &path("doc.txt"),
            three_blob,
            None,
            Some(ExpectedHash::Absent),
            &f.blobs,
        ));
        assert!(matches!(absent, Err(HostError::Stale { .. })));
        block_on(f.files.write(
            &path("new/dir/file.txt"),
            three_blob,
            None,
            Some(ExpectedHash::Absent),
            &f.blobs,
        ))
        .unwrap();
        assert_eq!(read(&f.dir, "new/dir/file.txt"), "version three");
    }

    #[test]
    fn a_write_that_is_cut_off_leaves_the_old_file_whole_and_removes_what_it_had_received() {
        use crate::blobs::BlobWriter;
        use async_trait::async_trait;

        /// A store whose download sends half of the content and then fails, as a link that is cut does.
        struct Cut;
        #[async_trait]
        impl BlobSource for Cut {
            async fn get(
                &self,
                _hash: Hash,
                target: &mut dyn BlobWriter,
            ) -> std::result::Result<i64, BlobError> {
                target
                    .write(0, bytes::Bytes::from_static(b"half of"))
                    .await
                    .map_err(|e| BlobError::Local(e.to_string()))?;
                Err(BlobError::StoodStill)
            }
        }
        let f = fixture();
        std::fs::write(f.dir.join("keep.txt"), "the old content").unwrap();
        let result = block_on(f.files.write(
            &path("keep.txt"),
            Hash::of(b"half of the new"),
            None,
            None,
            &Cut,
        ));
        assert!(matches!(result, Err(HostError::Content(_))));
        assert_eq!(read(&f.dir, "keep.txt"), "the old content");
        let names: Vec<_> = std::fs::read_dir(&f.dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(
            names,
            [std::ffi::OsString::from("keep.txt")],
            "the received half is removed"
        );

        // Content that arrives whole but is not what was named is not written either.
        let wrong = f.blobs.insert(&b"something else"[..]);
        let fake = Hash::of(b"what was promised");
        let lie = block_on(async {
            struct Swap(MemoryBlobs, Hash);
            #[async_trait]
            impl BlobSource for Swap {
                async fn get(
                    &self,
                    _hash: Hash,
                    target: &mut dyn BlobWriter,
                ) -> std::result::Result<i64, BlobError> {
                    self.0.get(self.1, target).await
                }
            }
            f.files
                .write(
                    &path("keep.txt"),
                    fake,
                    None,
                    None,
                    &Swap(f.blobs.clone(), wrong),
                )
                .await
        });
        assert!(matches!(lie, Err(HostError::Changed(_))));
        assert_eq!(read(&f.dir, "keep.txt"), "the old content");
    }

    #[test]
    fn a_write_keeps_the_permissions_of_the_file_it_replaces_and_never_sets_the_special_bits() {
        use std::os::unix::fs::PermissionsExt;
        let f = fixture();
        std::fs::write(f.dir.join("run.sh"), "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(f.dir.join("run.sh"), std::fs::Permissions::from_mode(0o750))
            .unwrap();
        let blob = f.blobs.insert(&b"#!/bin/sh\necho hi\n"[..]);
        block_on(f.files.write(&path("run.sh"), blob, None, None, &f.blobs)).unwrap();
        assert_eq!(
            std::fs::metadata(f.dir.join("run.sh"))
                .unwrap()
                .permissions()
                .mode()
                & 0o7777,
            0o750
        );
        block_on(
            f.files
                .write(&path("run.sh"), blob, Some(0o4755), None, &f.blobs),
        )
        .unwrap();
        assert_eq!(
            std::fs::metadata(f.dir.join("run.sh"))
                .unwrap()
                .permissions()
                .mode()
                & 0o7777,
            0o755,
            "no set-user-id from outside"
        );
    }

    #[test]
    fn nothing_is_written_renamed_copied_or_removed_where_the_machine_accepts_no_writes_from_outside()
     {
        let f = fixture_with(&[], Gates::CLOSED);
        std::fs::write(f.dir.join("a"), "a").unwrap();
        let blob = f.blobs.insert(&b"x"[..]);
        assert!(matches!(
            block_on(f.files.write(&path("a"), blob, None, None, &f.blobs)),
            Err(HostError::RemoteWriteDisabled)
        ));
        assert!(matches!(
            f.files.make_dir(&path("d")),
            Err(HostError::RemoteWriteDisabled)
        ));
        assert!(matches!(
            f.files.rename(&path("a"), &path("b")),
            Err(HostError::RemoteWriteDisabled)
        ));
        assert!(matches!(
            f.files.copy(&path("a"), &path("b")),
            Err(HostError::RemoteWriteDisabled)
        ));
        assert!(matches!(
            f.files.remove(&path("a"), false),
            Err(HostError::RemoteWriteDisabled)
        ));
        assert_eq!(read(&f.dir, "a"), "a");
        // Reading is not writing.
        assert!(f.files.stat(&path("a")).is_ok());
    }

    #[test]
    fn a_rename_or_a_copy_does_not_make_the_directory_it_moves_into() {
        let f = fixture();
        std::fs::write(f.dir.join("a.txt"), "a").unwrap();
        assert!(matches!(
            f.files.rename(&path("a.txt"), &path("sub/c.txt")),
            Err(HostError::NotFound(_))
        ));
        assert!(matches!(
            f.files.copy(&path("a.txt"), &path("sub/c.txt")),
            Err(HostError::NotFound(_))
        ));
        assert!(!f.dir.join("sub").exists());
        assert_eq!(read(&f.dir, "a.txt"), "a");
    }

    #[test]
    fn rename_and_copy_refuse_a_destination_that_exists_and_a_directory_into_itself() {
        let f = fixture();
        std::fs::create_dir_all(f.dir.join("src/inner")).unwrap();
        std::fs::write(f.dir.join("src/inner/f.txt"), "f").unwrap();
        std::fs::write(f.dir.join("a.txt"), "a").unwrap();
        std::fs::write(f.dir.join("b.txt"), "b").unwrap();
        assert!(matches!(
            f.files.rename(&path("a.txt"), &path("b.txt")),
            Err(HostError::Exists(_))
        ));
        assert!(matches!(
            f.files.copy(&path("a.txt"), &path("b.txt")),
            Err(HostError::Exists(_))
        ));
        assert!(matches!(
            f.files.rename(&path("src"), &path("src/inner/src")),
            Err(HostError::Exists(_))
        ));
        assert!(matches!(
            f.files.copy(&path("src"), &path("src/inner/again")),
            Err(HostError::Exists(_))
        ));
        assert_eq!(
            (read(&f.dir, "a.txt"), read(&f.dir, "b.txt")),
            ("a".to_owned(), "b".to_owned())
        );
        assert!(matches!(
            f.files.rename(&RelPath::root(), &path("x")),
            Err(HostError::Unsupported(_))
        ));
    }

    #[test]
    fn a_file_is_renamed_moved_and_copied_and_a_directory_goes_with_what_is_in_it() {
        let f = fixture();
        std::fs::create_dir_all(f.dir.join("src/inner")).unwrap();
        std::fs::write(f.dir.join("src/inner/f.txt"), "deep").unwrap();
        std::fs::write(f.dir.join("src/top.txt"), "top").unwrap();
        std::os::unix::fs::symlink("top.txt", f.dir.join("src/ln")).unwrap();
        std::fs::create_dir(f.dir.join("dest")).unwrap();

        f.files
            .rename(&path("src/top.txt"), &path("dest/moved.txt"))
            .unwrap();
        assert!(!f.dir.join("src/top.txt").exists());
        assert_eq!(read(&f.dir, "dest/moved.txt"), "top");

        let copy = f.files.copy(&path("src"), &path("copy")).unwrap();
        assert_eq!(copy.entry.kind, DirEntryKind::Dir);
        assert_eq!(read(&f.dir, "copy/inner/f.txt"), "deep");
        assert_eq!(
            read(&f.dir, "src/inner/f.txt"),
            "deep",
            "the original is as it was"
        );
        assert_eq!(
            std::fs::read_link(f.dir.join("copy/ln")).unwrap(),
            Path::new("top.txt"),
            "a link is copied as a link"
        );

        f.files.rename(&path("copy"), &path("renamed")).unwrap();
        assert!(f.dir.join("renamed/inner/f.txt").exists() && !f.dir.join("copy").exists());
        let names: Vec<_> = std::fs::read_dir(&f.dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert!(
            names.iter().all(|n| !n.starts_with(TEMP_PREFIX)),
            "no half-made copy is left: {names:?}"
        );
    }

    #[test]
    fn a_copy_leaves_out_what_the_ignore_rules_leave_out() {
        let f = fixture_with(&["*.o"], Gates::OPEN);
        std::fs::create_dir_all(f.dir.join("proj")).unwrap();
        std::fs::write(f.dir.join("proj/main.c"), "c").unwrap();
        std::fs::write(f.dir.join("proj/main.o"), "o").unwrap();
        f.files.copy(&path("proj"), &path("proj2")).unwrap();
        assert!(f.dir.join("proj2/main.c").exists());
        assert!(!f.dir.join("proj2/main.o").exists());
    }

    #[test]
    fn a_move_between_filesystems_keeps_ignored_and_new_entries_at_the_source() {
        let f = fixture_with(&["*.key"], Gates::OPEN);
        std::fs::create_dir(f.dir.join("src")).unwrap();
        std::fs::write(f.dir.join("src/copied"), "original").unwrap();
        std::fs::write(f.dir.join("src/keep.key"), "private").unwrap();
        let (_, journal) = f.files.copy_for_move(&path("src"), &path("dest")).unwrap();
        std::fs::write(f.dir.join("src/new"), "arrived during the copy").unwrap();
        assert_eq!(f.files.remove_copied(&path("src"), journal).unwrap(), 3);
        assert_eq!(read(&f.dir, "dest/copied"), "original");
        assert!(!f.dir.join("dest/keep.key").exists());
        assert!(!f.dir.join("src/copied").exists());
        assert_eq!(read(&f.dir, "src/keep.key"), "private");
        assert_eq!(read(&f.dir, "src/new"), "arrived during the copy");
    }

    #[test]
    fn a_move_between_filesystems_keeps_a_file_changed_through_an_open_handle() {
        use std::io::Write;
        let f = fixture();
        std::fs::write(f.dir.join("src"), "original").unwrap();
        let mut writer = std::fs::OpenOptions::new()
            .append(true)
            .open(f.dir.join("src"))
            .unwrap();
        let (_, journal) = f.files.copy_for_move(&path("src"), &path("dest")).unwrap();
        writer.write_all(b" and later work").unwrap();
        writer.sync_all().unwrap();
        assert_eq!(f.files.remove_copied(&path("src"), journal).unwrap(), 1);
        assert_eq!(read(&f.dir, "src"), "original and later work");
        assert_eq!(read(&f.dir, "dest"), "original");
    }

    #[test]
    fn a_move_between_filesystems_keeps_a_replaced_file_even_when_its_bytes_match() {
        let f = fixture();
        std::fs::write(f.dir.join("src"), "original").unwrap();
        let (_, journal) = f.files.copy_for_move(&path("src"), &path("dest")).unwrap();
        std::fs::write(f.dir.join("replacement"), "original").unwrap();
        std::fs::rename(f.dir.join("replacement"), f.dir.join("src")).unwrap();
        assert_eq!(f.files.remove_copied(&path("src"), journal).unwrap(), 1);
        assert_eq!(read(&f.dir, "src"), "original");
        assert_eq!(read(&f.dir, "dest"), "original");
    }

    #[test]
    fn a_move_between_filesystems_does_not_clean_a_replacement_parent() {
        let f = fixture();
        std::fs::create_dir(f.dir.join("src")).unwrap();
        std::fs::write(f.dir.join("src/file"), "original").unwrap();
        let (_, journal) = f.files.copy_for_move(&path("src"), &path("dest")).unwrap();
        std::fs::rename(f.dir.join("src"), f.dir.join("elsewhere")).unwrap();
        std::fs::create_dir(f.dir.join("src")).unwrap();
        std::fs::hard_link(f.dir.join("elsewhere/file"), f.dir.join("src/file")).unwrap();
        assert_eq!(f.files.remove_copied(&path("src"), journal).unwrap(), 2);
        assert_eq!(read(&f.dir, "src/file"), "original");
        assert_eq!(read(&f.dir, "elsewhere/file"), "original");
        assert_eq!(read(&f.dir, "dest/file"), "original");
    }

    #[test]
    fn a_move_between_filesystems_removes_only_unchanged_copies_children_first() {
        let f = fixture();
        std::fs::create_dir_all(f.dir.join("src/inner")).unwrap();
        std::fs::write(f.dir.join("src/inner/file"), "original").unwrap();
        std::os::unix::fs::symlink("inner/file", f.dir.join("src/link")).unwrap();
        let (_, journal) = f.files.copy_for_move(&path("src"), &path("dest")).unwrap();
        assert_eq!(f.files.remove_copied(&path("src"), journal).unwrap(), 0);
        assert!(!f.dir.join("src").exists());
        assert_eq!(read(&f.dir, "dest/inner/file"), "original");
        assert_eq!(
            std::fs::read_link(f.dir.join("dest/link")).unwrap(),
            std::path::Path::new("inner/file")
        );
    }

    #[test]
    fn a_local_move_does_not_use_the_servers_blob_storage_limit() {
        let mut f = fixture();
        Arc::get_mut(&mut f.files.inner)
            .unwrap()
            .limits
            .max_blob_bytes = 1;
        std::fs::write(f.dir.join("src"), "larger than a stored blob").unwrap();
        let (_, journal) = f.files.copy_for_move(&path("src"), &path("dest")).unwrap();
        assert_eq!(f.files.remove_copied(&path("src"), journal).unwrap(), 0);
        assert_eq!(read(&f.dir, "dest"), "larger than a stored blob");
        assert!(!f.dir.join("src").exists());
    }

    #[test]
    fn removing_a_directory_needs_recursive_and_a_link_is_removed_without_touching_what_it_leads_to()
     {
        let f = fixture();
        std::fs::create_dir_all(f.dir.join("d/e")).unwrap();
        std::fs::write(f.dir.join("d/e/x"), "x").unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("keep"), "keep").unwrap();
        std::os::unix::fs::symlink(outside.path(), f.dir.join("d/out")).unwrap();
        assert!(matches!(
            f.files.remove(&path("d"), false),
            Err(HostError::Exists(_))
        ));
        f.files.remove(&path("d"), true).unwrap();
        assert!(!f.dir.join("d").exists());
        assert_eq!(
            read(outside.path(), "keep"),
            "keep",
            "a recursive removal does not follow a link out"
        );
        assert!(matches!(
            f.files.remove(&RelPath::root(), true),
            Err(HostError::Unsupported(_))
        ));
        assert!(matches!(
            f.files.remove(&path("d"), true),
            Err(HostError::NotFound(_))
        ));
    }

    #[test]
    fn a_path_out_of_the_workspace_is_refused_by_every_operation() {
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret"), "secret").unwrap();
        let f = fixture();
        std::os::unix::fs::symlink(outside.path(), f.dir.join("out")).unwrap();
        std::fs::write(f.dir.join("inside"), "inside").unwrap();
        let blob = f.blobs.insert(&b"x"[..]);
        assert!(matches!(
            f.files.list(&path("out")),
            Err(HostError::NotFound(_))
        ));
        assert!(matches!(
            f.files.open_regular(&path("out/secret")),
            Err(HostError::NotFound(_))
        ));
        assert!(matches!(
            f.files.stat(&path("out/secret")),
            Err(HostError::NotFound(_))
        ));
        assert!(matches!(
            block_on(
                f.files
                    .write(&path("out/secret"), blob, None, None, &f.blobs)
            ),
            Err(HostError::NotFound(_))
        ));
        assert!(matches!(
            block_on(f.files.write(&path("out/new"), blob, None, None, &f.blobs)),
            Err(HostError::NotFound(_))
        ));
        assert!(
            f.files
                .rename(&path("inside"), &path("out/secret2"))
                .is_err()
        );
        assert!(f.files.copy(&path("inside"), &path("out/copy")).is_err());
        assert!(f.files.copy(&path("out/secret"), &path("stolen")).is_err());
        assert!(f.files.remove(&path("out/secret"), false).is_err());
        assert!(f.files.make_dir(&path("out/newdir")).is_err());
        assert!(RelPath::parse("../x", PathStyle::Posix).is_err());
        assert_eq!(read(outside.path(), "secret"), "secret");
        assert!(!outside.path().join("new").exists() && !outside.path().join("secret2").exists());
        assert!(!f.dir.join("stolen").exists());
    }

    #[test]
    fn a_mount_is_listed_and_read_without_ignore_rules_and_never_written() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("data.csv"), "a,b\n").unwrap();
        std::fs::write(root.path().join("debug.log"), "x").unwrap();
        let ws = Workspace::open(root.path(), &[], PathStyle::Posix, true).unwrap();
        let mount = Files::mount(
            ws,
            Arc::new(HashCache::new()),
            Limits::default(),
            Arc::new(GateState::new(Gates::OPEN)),
        );
        let names: Vec<String> = mount
            .list(&RelPath::root())
            .unwrap()
            .entries
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, ["data.csv", "debug.log"]);
        assert!(matches!(
            mount.make_dir(&path("new")),
            Err(HostError::Unsupported(_))
        ));
        assert!(matches!(
            mount.remove(&path("data.csv"), false),
            Err(HostError::Unsupported(_))
        ));
    }
}
