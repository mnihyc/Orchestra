//! Shared ordinary facts within one effect-free repeatable read, and within a guarded writer's attempt, never a retained admission.

use crate::engine::{PageRef, Store};
use crate::holders::AccountFacts;
use orch_access_contract::permissions::Permission;
use orch_db::queries::access::{self, GroupHolderRow, GroupRow};
use orch_db::{Conn, Tx};
use orch_types::{Id, Time};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;

struct Facts {
    /// The connection of a read-only snapshot; a writer's attempt keys its store by generation instead.
    connection: usize,
    accounts: HashMap<(Id, bool), AccountFacts>,
    rows: Store,
    loaded: HashSet<(PageRef, Permission)>,
}

tokio::task_local! {static CURRENT:RefCell<Facts>;}
tokio::task_local! {static ATTEMPT:RefCell<(u64, Facts)>;}
tokio::task_local! {static PREFETCHED:Prefetched;}

/// What a read that asks about several people at once reads for all of them together: the facts of one effect-free read
/// (their accounts, the pages, the places), and the groups they may be members of, so that asking for any of it again,
/// for any of them, costs nothing.
struct Prefetched {
    people: Vec<Id>,
    facts: RefCell<Facts>,
    /// Each group's structural edges and the direct membership of `people`.
    rosters: RefCell<HashMap<Id, Vec<GroupHolderRow>>>,
    groups: RefCell<HashMap<Id, GroupRow>>,
}

impl Facts {
    fn empty(connection: usize) -> Self {
        Self {
            connection,
            accounts: HashMap::new(),
            rows: Store::default(),
            loaded: HashSet::new(),
        }
    }
}

/// Runs a request whose guarded writer's attempts remember the authority facts they read: the principal's
/// account, and the page rows and entries of each (page, permission). What is remembered is the answer of the
/// attempt's own first read, which armed the authority watch, so the commit check covers it as it covers a
/// repeated read; any write of what these facts are read from (`orch_db::pool::discard_attempt_facts`) makes
/// the next ask read again. The store is used only from the attempt's open transaction and starts empty in
/// every attempt.
pub async fn attempts_remembered<T>(work: impl Future<Output = T>) -> T {
    orch_db::pool::attempts_remembered(ATTEMPT.scope(RefCell::new((0, Facts::empty(0))), work))
        .await
}

/// The store this connection may use: a read-only snapshot's while one is open, otherwise the open writer
/// attempt's, emptied when its generation has moved.
fn with_facts<T>(conn: &Conn, use_facts: impl FnOnce(&mut Facts) -> T) -> Option<T> {
    if CURRENT.try_with(|_| ()).is_ok() {
        if !orch_db::pool::read_facts_unchanged() {
            return None;
        }
        return CURRENT
            .try_with(|current| {
                let mut facts = current.borrow_mut();
                (facts.connection == connection(conn)).then(|| use_facts(&mut facts))
            })
            .ok()
            .flatten();
    }
    let Some(generation) = orch_db::pool::attempt_generation(conn) else {
        // Neither a snapshot nor an attempt: what a batch of people reads for them all is shared inside it.
        return PREFETCHED
            .try_with(|batch| use_facts(&mut batch.facts.borrow_mut()))
            .ok();
    };
    ATTEMPT
        .try_with(|store| {
            let mut store = store.borrow_mut();
            if store.0 != generation {
                *store = (generation, Facts::empty(0));
            }
            use_facts(&mut store.1)
        })
        .ok()
}

/// Run only effect-free factual selection/projection on this still-open snapshot.
/// Credential restoration, source admission, deadlines and final publication still run normally.
/// The shared store ends with this future or its cancellation; another connection and
/// a fresh attempt read their own facts.
/// Ordinary write transactions take the uncached path, including their own subsequent writes.
pub async fn scope<'a, T>(
    tx: &'a mut Tx,
    read: impl FnOnce(&'a mut Conn) -> Pin<Box<dyn Future<Output = T> + Send + 'a>> + Send + 'a,
) -> T {
    if !tx.repeatable_read() {
        return read(tx).await;
    }
    let facts = Facts::empty(std::ptr::from_ref::<Conn>(tx).addr());
    orch_db::pool::reading_facts(tx, move |conn| {
        CURRENT.scope(RefCell::new(facts), read(conn))
    })
    .await
}

fn connection(conn: &Conn) -> usize {
    std::ptr::from_ref(conn).addr()
}

pub(crate) fn account(conn: &Conn, user: Id, native: bool, now: Time) -> Option<AccountFacts> {
    with_facts(conn, |facts| {
        facts
            .accounts
            .get(&(user, native))
            .and_then(|account| account.at(now))
    })
    .flatten()
}

/// Runs `work`, which only reads, for several people at once: what it reads of them and of the places they hold things in
/// (their accounts, the pages, the roles, the owners, the ancestors of the nodes) is read once however often it asks,
/// and so is what it reads of the groups they may be members of, on the connection it runs on.
pub(crate) async fn with_people<T>(people: Vec<Id>, work: impl Future<Output = T>) -> T {
    let batch = Prefetched {
        people,
        facts: RefCell::new(Facts::empty(0)),
        rosters: RefCell::default(),
        groups: RefCell::default(),
    };
    PREFETCHED
        .scope(batch, orch_db::pool::reading_together(work))
        .await
}

/// The direct members of `groups` as `access::group_holders_many` gives them for `person`: when `person` is one of
/// the people a batch was made for, the members of all of them are read once for the batch.
pub(crate) async fn group_holders(
    conn: &mut Conn,
    groups: &[Id],
    person: Id,
) -> Result<HashMap<Id, Vec<GroupHolderRow>>, orch_db::DbError> {
    let missing = PREFETCHED
        .try_with(|batch| {
            batch.people.contains(&person).then(|| {
                let known = batch.rosters.borrow();
                let missing: Vec<Id> = groups
                    .iter()
                    .copied()
                    .filter(|group| !known.contains_key(group))
                    .collect();
                (batch.people.clone(), missing)
            })
        })
        .ok()
        .flatten();
    let Some((people, missing)) = missing else {
        return access::group_holders_many(conn, groups, Some(person)).await;
    };
    if !missing.is_empty() {
        let mut fetched = access::group_holders_for_people(conn, &missing, &people).await?;
        let _ = PREFETCHED.try_with(|batch| {
            let mut rosters = batch.rosters.borrow_mut();
            for group in &missing {
                rosters.insert(*group, fetched.remove(group).unwrap_or_default());
            }
        });
    }
    Ok(PREFETCHED
        .try_with(|batch| {
            let rosters = batch.rosters.borrow();
            groups
                .iter()
                .filter_map(|group| {
                    rosters.get(group).map(|rows| {
                        (
                            *group,
                            rows.iter()
                                .filter(|row| row.user_id.is_none_or(|user| user == person))
                                .cloned()
                                .collect(),
                        )
                    })
                })
                .collect()
        })
        .unwrap_or_default())
}

/// The groups `groups`, as `access::groups` gives them; read once for a batch of people.
pub(crate) async fn group_rows(
    conn: &mut Conn,
    groups: &[Id],
) -> Result<Vec<GroupRow>, orch_db::DbError> {
    let missing = PREFETCHED
        .try_with(|batch| {
            let known = batch.groups.borrow();
            groups
                .iter()
                .copied()
                .filter(|group| !known.contains_key(group))
                .collect::<Vec<_>>()
        })
        .ok();
    let Some(missing) = missing else {
        return access::groups(conn, groups).await;
    };
    if !missing.is_empty() {
        let fetched = access::groups(conn, &missing).await?;
        let _ = PREFETCHED.try_with(|batch| {
            let mut known = batch.groups.borrow_mut();
            for row in fetched {
                known.insert(row.id, row);
            }
        });
    }
    Ok(PREFETCHED
        .try_with(|batch| {
            let known = batch.groups.borrow();
            groups
                .iter()
                .filter_map(|group| known.get(group).cloned())
                .collect()
        })
        .unwrap_or_default())
}

pub(crate) fn remember_account(conn: &Conn, user: Id, native: bool, account: &AccountFacts) {
    let _ = with_facts(conn, |facts| {
        facts.accounts.insert((user, native), account.clone());
    });
}

pub(crate) fn stored(conn: &Conn, pages: &[PageRef], permissions: &[Permission]) -> Option<Store> {
    with_facts(conn, |facts| {
        pages
            .iter()
            .all(|page| {
                permissions
                    .iter()
                    .all(|permission| facts.loaded.contains(&(*page, *permission)))
            })
            .then(|| facts.rows.selected(pages, permissions))
    })
    .flatten()
}

pub(crate) fn remember_stored(
    conn: &Conn,
    pages: &[PageRef],
    permissions: &[Permission],
    rows: &Store,
) {
    let _ = with_facts(conn, |facts| {
        facts.loaded.extend(pages.iter().flat_map(|page| {
            permissions
                .iter()
                .map(move |permission| (*page, *permission))
        }));
        facts.rows.extend(rows.clone());
    });
}
