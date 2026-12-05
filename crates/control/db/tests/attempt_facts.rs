//! What a guarded writer's attempt remembers of the authority it reads: the governed ancestors of a node and the
//! roles of a place are read once, a write of what they are read from ends reuse, a read outside the open
//! guarded transaction is never remembered, and the commit check still covers what was remembered.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]

use chrono::Utc;
use orch_db::pool::attempts_remembered;
use orch_db::queries::access;
use orch_db::queries::hierarchy::{self, testing::insert_node};
use orch_db::queries::identity::testing::insert_user;
use orch_db::queries::threads;
use orch_db::queries::transaction_guard::{self, Scope};
use orch_db::{Db, DbError, Tx};
use orch_testkit::database::TestDb;
use orch_types::{Id, new_id};

struct World {
    test: TestDb,
    db: Db,
    ada: Id,
    org: Id,
    topic: Id,
}

async fn world() -> World {
    let test = TestDb::fresh().await;
    let db = Db::from_pool(test.pool.clone());
    let mut conn = test.pool.acquire().await.unwrap();
    let (ada, org, topic) = (new_id(), new_id(), new_id());
    insert_user(&mut conn, ada, "ada").await.unwrap();
    insert_node(&mut conn, org, "org", None, "Acme", ada)
        .await
        .unwrap();
    insert_node(&mut conn, topic, "topic", Some(org), "Web", ada)
        .await
        .unwrap();
    drop(conn);
    World {
        test,
        db,
        ada,
        org,
        topic,
    }
}

async fn finish(w: World) {
    let World { test, db, .. } = w;
    drop(db);
    test.close().await.unwrap();
}

/// A guarded writer's transaction of an attempt, with the authority watch armed as the guard arms it.
async fn attempt(db: &Db, org: Id) -> Tx {
    let mut tx = transaction_guard::request_scope(Scope::Authority, db.begin())
        .await
        .unwrap();
    let armed: bool = sqlx::query_scalar("SELECT orch_authz_saw(orch_authz_epochs($1::uuid[]))")
        .bind([org])
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert!(armed);
    let _: String =
        sqlx::query_scalar("SELECT set_config('orch.authz_scope',to_jsonb($1::uuid[])::text,true)")
            .bind([org])
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    tx.remember_attempt();
    orch_db::pool::attempt_watch_armed(&tx);
    tx
}

/// What the attempt asks: the name of the topic as its governed ancestors say, and the roles at the org.
async fn asked(tx: &mut Tx, topic: Id, org: Id) -> (String, usize) {
    // One moment for every ask: the roles of a place are remembered for the moment they were read at.
    static AT: std::sync::LazyLock<chrono::DateTime<Utc>> = std::sync::LazyLock::new(Utc::now);
    let rows = hierarchy::with_ancestor_governance(tx, &[topic])
        .await
        .unwrap();
    let name = rows
        .into_iter()
        .find(|(node, _)| node.id == topic)
        .unwrap()
        .0
        .name;
    let roles = access::roles_in_places(tx, &[org], *AT)
        .await
        .unwrap()
        .len();
    (name, roles)
}

/// A write of both facts that no discard point sees: the raw statements.
async fn quietly_change(tx: &mut Tx, w: &World, name: &str) {
    sqlx::query("UPDATE nodes SET name=$2 WHERE id=$1")
        .bind(w.topic)
        .bind(name)
        .execute(&mut **tx)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO node_roles (id, node_id, subject_kind, subject_id, role, created_by)
         VALUES ($1, $2, 'user', $3, 'viewer', $3)",
    )
    .bind(new_id())
    .bind(w.org)
    .bind(w.ada)
    .execute(&mut **tx)
    .await
    .unwrap();
}

#[derive(Debug, Clone, Copy)]
enum Point {
    BumpEpoch,
    BumpEpochInRoot,
    InsertThread,
    InsertNode,
    Stamp,
    Trial,
    RoleWrite,
}

async fn discard(point: Point, tx: &mut Tx, w: &World) {
    match point {
        Point::BumpEpoch => {
            access::bump_epoch(tx).await.unwrap();
        }
        Point::BumpEpochInRoot => {
            access::bump_epoch_in_root(tx, w.org).await.unwrap();
        }
        Point::InsertThread => {
            threads::insert_thread(tx, new_id(), w.topic, "t", w.ada, Utc::now())
                .await
                .unwrap();
        }
        Point::InsertNode => {
            insert_node(tx, new_id(), "topic", Some(w.org), "Other", w.ada)
                .await
                .unwrap();
        }
        Point::Stamp => {
            hierarchy::stamp(tx, w.topic).await.unwrap();
        }
        Point::Trial => {
            let trial = access::begin_trial(tx).await.unwrap();
            access::end_trial(trial).await.unwrap();
        }
        Point::RoleWrite => {
            let role = access::NewRole {
                id: new_id(),
                node: w.topic,
                subject_kind: "user",
                subject: w.ada,
                subject_role: None,
                role: "viewer",
                expires_at: None,
                note: "",
                by: w.ada,
                at: Utc::now(),
            };
            access::put_role(tx, &role).await.unwrap();
        }
    }
}

#[tokio::test]
async fn a_fact_read_in_an_attempt_is_served_again_without_a_statement_until_a_write_of_its_source()
{
    attempts_remembered(async {
        let w = world().await;
        for point in [
            Point::BumpEpoch,
            Point::BumpEpochInRoot,
            Point::InsertThread,
            Point::InsertNode,
            Point::Stamp,
            Point::Trial,
            Point::RoleWrite,
        ] {
            let mut tx = attempt(&w.db, w.org).await;
            let (name, roles) = asked(&mut tx, w.topic, w.org).await;
            let changed = format!("{point:?}");
            // No write of the attempt: the second ask is served from what the first read. The database holds
            // the new rows (a raw statement is no discard point), so only a statement could show them.
            quietly_change(&mut tx, &w, &changed).await;
            assert_eq!(
                asked(&mut tx, w.topic, w.org).await,
                (name.clone(), roles),
                "{point:?}: the second ask issued a statement"
            );
            // The write the point stands for happens in the same attempt: the next ask reads again.
            discard(point, &mut tx, &w).await;
            let (name_now, roles_now) = asked(&mut tx, w.topic, w.org).await;
            assert_eq!(name_now, changed, "{point:?}: the node is read again");
            assert!(roles_now > roles, "{point:?}: the roles are read again");
            tx.rollback().await.unwrap();
        }
        finish(w).await;
    })
    .await;
}

#[tokio::test]
async fn what_an_attempt_remembered_is_not_carried_into_the_next_attempt_or_a_plain_connection() {
    attempts_remembered(async {
        let w = world().await;
        let mut first = attempt(&w.db, w.org).await;
        let (before, _) = asked(&mut first, w.topic, w.org).await;
        first.commit().await.unwrap();
        sqlx::query("UPDATE nodes SET name='after' WHERE id=$1")
            .bind(w.topic)
            .execute(&w.test.pool)
            .await
            .unwrap();
        // A read outside a guarded transaction is never remembered and never served from the store.
        let mut plain = w.test.pool.acquire().await.unwrap();
        let rows = hierarchy::with_ancestor_governance(&mut plain, &[w.topic])
            .await
            .unwrap();
        assert_eq!(
            rows.iter().find(|(n, _)| n.id == w.topic).unwrap().0.name,
            "after"
        );
        drop(plain);
        // The next attempt starts empty.
        let mut second = attempt(&w.db, w.org).await;
        let (after, _) = asked(&mut second, w.topic, w.org).await;
        assert_eq!(before, "Web");
        assert_eq!(after, "after");
        second.rollback().await.unwrap();
        // A transaction that was not armed by the guard reads every time.
        let mut unarmed = transaction_guard::request_scope(Scope::Action, w.db.begin())
            .await
            .unwrap();
        let (seen, _) = asked(&mut unarmed, w.topic, w.org).await;
        sqlx::query("UPDATE nodes SET name='later' WHERE id=$1")
            .bind(w.topic)
            .execute(&mut *unarmed)
            .await
            .unwrap();
        assert_eq!(seen, "after");
        assert_eq!(asked(&mut unarmed, w.topic, w.org).await.0, "later");
        unarmed.rollback().await.unwrap();
        finish(w).await;
    })
    .await;
}

#[tokio::test]
async fn a_remembered_ancestors_answer_is_still_covered_by_the_commit_check() {
    attempts_remembered(async {
        let w = world().await;
        let mut older = attempt(&w.db, w.org).await;
        let (name, _) = asked(&mut older, w.topic, w.org).await;
        // Another transaction changes the authority of the org after the first read, and commits.
        // (In a task of its own, as another request is: it has no part in this attempt's store.)
        let (db, org) = (w.db.clone(), w.org);
        tokio::spawn(async move {
            let mut other = transaction_guard::request_scope(Scope::Authority, db.begin())
                .await
                .unwrap();
            let _: String = sqlx::query_scalar(
                "SELECT set_config('orch.authz_scope',to_jsonb($1::uuid[])::text,true)",
            )
            .bind([org])
            .fetch_one(&mut *other)
            .await
            .unwrap();
            access::bump_epoch(&mut other).await.unwrap();
            other.commit().await.unwrap();
        })
        .await
        .unwrap();
        // The second ask of the attempt is served from the first read (no statement), and the commit refuses.
        sqlx::query("UPDATE nodes SET name='moved' WHERE id=$1")
            .bind(w.topic)
            .execute(&w.test.pool)
            .await
            .unwrap();
        assert_eq!(asked(&mut older, w.topic, w.org).await.0, name);
        let refused = older
            .commit()
            .await
            .expect_err("the stale decision must not commit");
        let database = refused.as_database_error().expect("a database refusal");
        assert_eq!(database.code().as_deref(), Some("40001"));
        assert_eq!(database.constraint(), Some("authz_epoch_moved"));
        assert!(matches!(DbError::from(refused), DbError::Retry));
        finish(w).await;
    })
    .await;
}

#[tokio::test]
async fn stored_settings_are_read_once_in_an_attempt_until_a_setting_is_written() {
    use orch_db::queries::settings::{self, Stored};
    attempts_remembered(async {
        let w = world().await;
        let mut tx = attempt(&w.db, w.org).await;
        let keys = ["approval.mode".to_owned(), "sandbox.mode".to_owned()];
        let rows = settings::rows_on_chain(&mut tx, &[w.topic, w.org], Some(&keys))
            .await
            .unwrap();
        assert!(rows.is_empty());
        // A raw statement is no write the attempt knows of: the second ask is served from the first read.
        sqlx::query(
            "INSERT INTO settings (node_id, key, value, locked, revision, updated_at)
             VALUES ($1, 'approval.mode', '\"auto\"', false, 1, now())",
        )
        .bind(w.topic)
        .execute(&mut *tx)
        .await
        .unwrap();
        let again = settings::rows_on_chain(&mut tx, &[w.topic, w.org], Some(&keys))
            .await
            .unwrap();
        assert!(again.is_empty(), "the second ask issued a statement");
        // The attempt writes a setting: the next ask reads again, and sees both rows.
        let value = serde_json::json!("workspace");
        settings::put(
            &mut tx,
            Some(w.topic),
            "sandbox.mode",
            &Stored {
                value: &value,
                locked: false,
                by: Some(w.ada),
                at: Utc::now(),
            },
            None,
        )
        .await
        .unwrap();
        let after = settings::rows_on_chain(&mut tx, &[w.topic, w.org], Some(&keys))
            .await
            .unwrap();
        assert_eq!(after.len(), 2);
        tx.rollback().await.unwrap();
        finish(w).await;
    })
    .await;
}

#[tokio::test]
async fn another_transaction_of_the_task_is_never_served_the_writers_facts_nor_adds_to_them() {
    attempts_remembered(async {
        let w = world().await;
        let mut writer = attempt(&w.db, w.org).await;
        let (name, _) = asked(&mut writer, w.topic, w.org).await;
        assert_eq!(name, "Web");
        sqlx::query("UPDATE nodes SET name='elsewhere' WHERE id=$1")
            .bind(w.topic)
            .execute(&w.test.pool)
            .await
            .unwrap();
        // A second transaction of the same task, on another connection, reads for itself.
        let mut other = transaction_guard::request_scope(Scope::Action, w.db.begin())
            .await
            .unwrap();
        assert_eq!(asked(&mut other, w.topic, w.org).await.0, "elsewhere");
        assert_eq!(asked(&mut other, w.topic, w.org).await.0, "elsewhere");
        other.rollback().await.unwrap();
        // The writer still has its own facts, and nothing the other read has entered them.
        assert_eq!(asked(&mut writer, w.topic, w.org).await.0, "Web");
        writer.rollback().await.unwrap();
        finish(w).await;
    })
    .await;
}

struct Holder {
    padding: [u8; 512],
    tx: Tx,
}

#[tokio::test]
async fn a_moved_transaction_is_still_served_its_facts_and_a_second_one_never_is() {
    attempts_remembered(async {
        let w = world().await;
        let mut writer = attempt(&w.db, w.org).await;
        assert_eq!(asked(&mut writer, w.topic, w.org).await.0, "Web");
        sqlx::query("UPDATE nodes SET name='elsewhere' WHERE id=$1")
            .bind(w.topic)
            .execute(&w.test.pool)
            .await
            .unwrap();
        // Move it into a struct and back, across an await, and open a second transaction in between that is used first.
        let holder = Holder {
            padding: [0; 512],
            tx: writer,
        };
        tokio::task::yield_now().await;
        let mut other = transaction_guard::request_scope(Scope::Action, w.db.begin())
            .await
            .unwrap();
        assert_eq!(asked(&mut other, w.topic, w.org).await.0, "elsewhere");
        let Holder { padding, tx } = holder;
        assert_eq!(padding.len(), 512);
        let boxed = Box::new(tx);
        tokio::task::yield_now().await;
        let mut writer = *boxed;
        assert_eq!(asked(&mut other, w.topic, w.org).await.0, "elsewhere");
        assert_eq!(
            asked(&mut writer, w.topic, w.org).await.0,
            "Web",
            "the moved writer is served its own facts"
        );
        other.rollback().await.unwrap();
        writer.rollback().await.unwrap();
        finish(w).await;
    })
    .await;
}
