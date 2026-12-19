//! Facts read on one connection during an effect-free repeatable-read transaction.

use super::access::{EntryRow, RoleRow};
use super::environment_facts::EnvironmentMachine;
use super::hierarchy::GovernedNode;
use super::resources::AccessFacts;
use super::source::ThreadDisplayFacts;
use super::threads::ThreadRow;
use crate::Conn;
use chrono::{DateTime, Utc};
use orch_access_contract::permissions::Placement;
use orch_types::{Id, Json, Seq, Time};
use std::{cell::RefCell, collections::HashMap};

#[derive(Default)]
pub(super) struct SnapshotFacts {
    opening: Option<OpeningFacts>,
    pub authority: AuthorityFacts,
    pub chats: HashMap<Id, Option<super::chats::ChatRow>>,
    /// What the snapshot has read of each environment it met: its machine and its permission profile.
    pub machine: HashMap<Id, EnvironmentMachine>,
    pub profile: HashMap<Id, Placement>,
    pub display: Option<(Option<Id>, Time, ThreadDisplayFacts)>,
}

/// The facts a permission decision reads. A read-only snapshot remembers them, and so does a writer's attempt
/// (see [`with_authority`]): nothing else is remembered for a writer, since a writer changes the thread row,
/// schedules, projections, environments, people, display and model names in the same attempt and nothing
/// bumps an authority epoch when it does.
#[derive(Default)]
pub(super) struct AuthorityFacts {
    pub participation:
        HashMap<super::access::participation::MarkSources, Vec<super::access::participation::Mark>>,
    pub audiences: HashMap<(DateTime<Utc>, super::access::HolderPeopleQuery), Vec<Id>>,
    pub owners: HashMap<(String, Id), Vec<EntryRow>>,
    pub roles: HashMap<(DateTime<Utc>, Id), Vec<RoleRow>>,
    /// The governed ancestors of each node read by the writer's own statement (the one that arms the watch)
    /// or, in a read-only snapshot, by the plain one.
    pub ancestors: HashMap<Id, GovernedNode>,
}

/// Only a database-enforced read-only snapshot can reuse queries that would
/// otherwise record authority dependencies when a writer arms its guard.
#[derive(Default)]
pub(super) struct OpeningFacts {
    pub people: HashMap<Id, Option<super::identity::UserBrief>>,
    pub settings: super::settings::OpeningSettings,
    /// The kind is absent when all resource tables have been read for this ID.
    pub resources: HashMap<(Id, Option<&'static str>), Vec<AccessFacts>>,
    pub thread: Option<ThreadRow>,
    pub details: Option<super::thread_continuations::OpeningDetails>,
    pub covering_caps: Option<(Id, bool)>,
    pub schedules: Option<super::thread_continuations::OpeningSchedules>,
    pub no_call_recovery: Option<Id>,
    pub activity: Option<(Option<Id>, super::threads::ThreadActivity)>,
    /// Thread, active continuation and current segment observed without background work.
    pub quiet_background: Option<(Id, Id, Option<Id>)>,
    /// The active read position for one (viewer, thread, continuation).
    pub active_read: Option<((Id, Id, Id), Seq)>,
    pub history_sources: HashMap<(Id, Id), super::thread_continuations::HistorySources>,
    pub projections: HashMap<(Id, Option<Id>), super::thread_continuations::Projection>,
    pub environments: HashMap<Id, super::environments::thread_engine::EnvironmentRow>,
    pub thread_environments: HashMap<Id, Option<super::settings::ThreadEnvironment>>,
    pub thread_model_parameters: HashMap<Id, HashMap<String, Option<Json>>>,
    /// Provider, routing name and display name seen while resolving the selected model.
    pub selected_model_name: Option<(Id, String, String)>,
    pub ownership_sources: HashMap<Id, Vec<(Id, String, Id)>>,
    /// Whether any place requires a second step of sign-in: asked once, however many people and places the read checks.
    pub second_step_anywhere: Option<bool>,
}

pub(super) fn with_opening<T>(
    conn: &Conn,
    use_facts: impl FnOnce(&mut OpeningFacts) -> T,
) -> Option<T> {
    with_snapshot(conn, |facts| facts.opening.as_mut().map(use_facts)).flatten()
}

tokio::task_local! { static SNAPSHOT: (usize, RefCell<SnapshotFacts>); }

pub(crate) async fn sharing<T>(
    connection: usize,
    read_only: bool,
    work: impl Future<Output = T>,
) -> T {
    let facts = SnapshotFacts {
        opening: read_only.then(OpeningFacts::default),
        ..SnapshotFacts::default()
    };
    SNAPSHOT
        .scope((connection, RefCell::new(facts)), work)
        .await
}

/// What a writer's attempt remembers of the stored settings: all rows of each node asked, and the rows of the
/// system place for the keys asked (the system place holds many rows that no resolution reads).
#[derive(Default)]
pub(super) struct AttemptSettings {
    pub nodes: HashMap<Id, Vec<super::settings::SettingRow>>,
    pub system: HashMap<String, Option<super::settings::SettingRow>>,
}

#[derive(Default)]
struct AttemptStore {
    generation: u64,
    authority: AuthorityFacts,
    settings_generation: u64,
    settings: AttemptSettings,
}

tokio::task_local! { static ATTEMPT_FACTS: RefCell<AttemptStore>; }
tokio::task_local! { static TOGETHER: RefCell<AuthorityFacts>; }

/// Runs `work`, which only reads, so that what it reads of who holds what (the governed ancestors, the roles, the owners,
/// the participation) is read once however often it asks, where it has neither a snapshot nor a writer's attempt to
/// share it in. What was read lasts as long as `work` does.
pub(crate) async fn together<T>(work: impl Future<Output = T>) -> T {
    TOGETHER.scope(RefCell::default(), work).await
}

pub(crate) async fn attempt<T>(work: impl Future<Output = T>) -> T {
    ATTEMPT_FACTS
        .scope(RefCell::new(AttemptStore::default()), work)
        .await
}

/// The authority facts of a read-only snapshot, or of a writer's attempt: the attempt's store is dropped
/// whenever its generation has moved (a discard, or a new attempt), and is used only from the connection
/// of the open guarded transaction.
pub(super) fn with_authority<T>(
    conn: &Conn,
    use_facts: impl FnOnce(&mut AuthorityFacts) -> T,
) -> Option<T> {
    if SNAPSHOT.try_with(|_| ()).is_ok() {
        return with_snapshot(conn, |facts| use_facts(&mut facts.authority));
    }
    let Some(generation) = crate::pool::attempt_generation(conn) else {
        return TOGETHER
            .try_with(|facts| use_facts(&mut facts.borrow_mut()))
            .ok();
    };
    ATTEMPT_FACTS
        .try_with(|store| {
            let mut store = store.borrow_mut();
            if store.generation != generation {
                store.generation = generation;
                store.authority = AuthorityFacts::default();
            }
            use_facts(&mut store.authority)
        })
        .ok()
}

/// The stored settings a writer's attempt remembers, dropped when a setting has been written (or a new attempt
/// began). A read-only snapshot has its own (`OpeningSettings`).
pub(super) fn with_attempt_settings<T>(
    conn: &Conn,
    use_facts: impl FnOnce(&mut AttemptSettings) -> T,
) -> Option<T> {
    if SNAPSHOT.try_with(|_| ()).is_ok() {
        return None;
    }
    let generation = crate::pool::attempt_settings_generation(conn)?;
    ATTEMPT_FACTS
        .try_with(|store| {
            let mut store = store.borrow_mut();
            if store.settings_generation != generation {
                store.settings_generation = generation;
                store.settings = AttemptSettings::default();
            }
            use_facts(&mut store.settings)
        })
        .ok()
}

/// Like [`with_authority`] for the governed ancestors, which a read-only snapshot keeps only when it is
/// effect-free (the plain statement is the one it reads with).
pub(super) fn with_ancestry<T>(
    conn: &Conn,
    use_facts: impl FnOnce(&mut AuthorityFacts) -> T,
) -> Option<T> {
    if SNAPSHOT.try_with(|_| ()).is_ok() {
        return with_snapshot(conn, |facts| {
            facts
                .opening
                .is_some()
                .then(|| use_facts(&mut facts.authority))
        })
        .flatten();
    }
    with_authority(conn, use_facts)
}

pub(super) fn with_snapshot<T>(
    conn: &Conn,
    use_facts: impl FnOnce(&mut SnapshotFacts) -> T,
) -> Option<T> {
    if !crate::pool::read_facts_unchanged() {
        return None;
    }
    SNAPSHOT
        .try_with(|(connection, facts)| {
            (*connection == std::ptr::from_ref(conn).addr())
                .then(|| use_facts(&mut facts.borrow_mut()))
        })
        .ok()
        .flatten()
}
