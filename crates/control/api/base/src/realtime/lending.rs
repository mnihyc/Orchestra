//! One connection of the pool for everything a delivery to a subscription asks of the database.
//!
//! A delivery asks for the pool's connections several times in a row: the guard of the socket's credential, the
//! rows, the authorization epoch, the check made again at the delivery's boundary (and, where the epoch moved, the
//! person's deadline, the epoch of authority and the decision of the feed). Every ask used to wait in the pool's
//! line of its own, and when the pool is busy each wait is seconds: five waits in turn made a frame's lag. Inside
//! [`Inner::lending`] the first ask takes a connection and the later ones find it resting: the same statements, in
//! the same order, on one checkout. A connection is held only by the code of that scope, and it never waits for
//! anything but the database while it holds it: the subscription's lock is taken before the scope begins.

use crate::realtime::Inner;

use orch_db::DbError;

use orch_db::Lease;

use orch_db::Leased;

use orch_db::Tx;

use std::future::Future;

tokio::task_local! {
    /// The lease of the delivery this task is making.
    static LEASE: Lease;
}

impl Inner {
    /// Runs `work`, whose asks for the database (`conn`, `begin`, `begin_reading`) share one connection of the pool.
    /// Inside a scope that is already open its connection is the one used.
    pub(crate) async fn lending<T>(&self, work: impl Future<Output = T>) -> T {
        if LEASE.try_with(|_| ()).is_ok() {
            return work.await;
        }
        LEASE.scope(Lease::new(), work).await
    }

    fn lease() -> Option<Lease> {
        LEASE.try_with(Clone::clone).ok()
    }

    /// A connection for statements that need no transaction: the delivery's, inside [`Inner::lending`].
    pub(crate) async fn conn(&self) -> Result<Leased, DbError> {
        self.db.acquire_in(Self::lease().as_ref()).await
    }

    /// A transaction on the delivery's connection, inside [`Inner::lending`].
    pub(crate) async fn begin(&self) -> Result<Tx, DbError> {
        self.db.begin_in(Self::lease().as_ref()).await
    }

    /// A repeatable-read transaction on the delivery's connection, inside [`Inner::lending`].
    pub(crate) async fn begin_reading(&self) -> Result<Tx, DbError> {
        orch_db::queries::feeds::begin_reading_in(&self.db, Self::lease().as_ref()).await
    }
}
