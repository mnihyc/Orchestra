//! Shared ordinary facts within one effect-free repeatable read, and within a guarded writer's attempt, never a retained admission.

use crate::engine::{PageRef, Store};
use crate::holders::AccountFacts;
use orch_access_contract::permissions::Permission;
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
    let generation = orch_db::pool::attempt_generation(conn)?;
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
