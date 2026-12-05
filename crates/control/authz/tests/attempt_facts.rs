//! What a guarded writer's attempt remembers of a permission decision's facts (the caller's account, the page
//! rows and entries, the governed ancestors, the participation marks): a second ask of the same decision issues
//! no statement, and a page change made in the same attempt makes the next ask read again and answer anew.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]

mod support;

use orch_access_contract::permissions::Permission as P;
use orch_authz::pages::{self, Target};
use orch_authz::read_facts::attempts_remembered;
use orch_authz::{Act, Caller, Policy, Principal, nodes};
use orch_db::queries::transaction_guard::{self, Scope};
use orch_db::{Db, Tx};
use serde_json::json;
use support::{Statements, World};

async fn attempt(w: &World) -> Tx {
    let db = Db::from_pool(w.db.pool.clone());
    let mut tx = transaction_guard::request_scope(Scope::Authority, db.begin())
        .await
        .unwrap();
    let armed: bool = sqlx::query_scalar("SELECT orch_authz_saw(orch_authz_epochs($1::uuid[]))")
        .bind([w.root])
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert!(armed);
    tx.remember_attempt();
    orch_db::pool::attempt_watch_armed(&tx);
    tx
}

async fn may_view(tx: &mut Tx, principal: &Principal, w: &World) -> bool {
    nodes::check(
        tx,
        principal,
        w.thread,
        P::ThreadView,
        Act::Use,
        Policy::default(),
    )
    .await
    .unwrap()
    .is_allowed()
}

#[tokio::test]
async fn a_decision_asked_again_in_an_attempt_issues_no_statement_until_a_page_change_of_the_attempt()
 {
    attempts_remembered(async {
        let w = World::new().await;
        let reader = w.member("reader").await;
        let mut tx = attempt(&w).await;
        let principal = Principal::load(&mut tx, Caller::session(reader), w.now)
            .await
            .unwrap();
        let start = Statements::now();
        let first = may_view(&mut tx, &principal, &w).await;
        assert!(!first, "nothing names the reader yet");
        let first_cost = Statements::now() - start;

        // The same decision again: the facts that arm the watch or come from a page are remembered, so none of
        // them is read; what is left are reads that are not facts of the authority store (settings of sharing,
        // people, administrators), which this mechanism does not hold.
        let before = Statements::now();
        assert!(!may_view(&mut tx, &principal, &w).await);
        let second_cost = Statements::now() - before;
        let texts = Statements::texts_since(before);
        assert!(second_cost < first_cost, "{first_cost} then {second_cost}: {texts:#?}");
        for text in &texts {
            for fact in ["orch_authz_saw", "permission_rows", "permission_entries", "found AS"] {
                assert!(!text.contains(fact), "read again: {text}");
            }
        }
        // The same caller's account is not read again either.
        let before = Statements::now();
        Principal::load(&mut tx, Caller::session(reader), w.now)
            .await
            .unwrap();
        let texts = Statements::texts_since(before);
        assert!(
            texts.iter().all(|text| !text.contains("FROM users u")),
            "the account was read again: {texts:#?}"
        );

        // The page of the thread is changed in the same attempt, by its owner.
        let maker = Principal::load(&mut tx, Caller::session(w.maker), w.now)
            .await
            .unwrap();
        let change: orch_access_contract::pages::PageChange = serde_json::from_value(json!({
            "rows": [{"permission": "thread.view", "add": [{"holder": support::user_holder(reader)}]}]
        }))
        .unwrap();
        pages::change(
            &mut tx,
            &maker,
            Target::Live(w.thread),
            &change,
            Policy::default(),
            &orch_db::audit::Origin::default(),
        )
        .await
        .unwrap();

        let before = Statements::now();
        assert!(
            may_view(&mut tx, &principal, &w).await,
            "the ask after the change reads the new page"
        );
        let texts = Statements::texts_since(before);
        assert!(
            texts.iter().any(|text| text.contains("permission_")),
            "the pages were read again: {texts:#?}"
        );
        // And remembered again from there on.
        let before = Statements::now();
        assert!(may_view(&mut tx, &principal, &w).await);
        let texts = Statements::texts_since(before);
        assert!(
            texts.iter().all(|text| !text.contains("permission_")),
            "the pages were read again: {texts:#?}"
        );
        tx.rollback().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn a_read_outside_an_attempts_open_transaction_is_never_remembered() {
    attempts_remembered(async {
        let w = World::new().await;
        let reader = w.user("reader").await;
        let principal = w.principal(Caller::session(reader)).await;
        let mut conn = w.conn().await;
        for _ in 0..2 {
            let before = Statements::now();
            nodes::check(
                &mut conn,
                &principal,
                w.thread,
                P::ThreadView,
                Act::Use,
                Policy::default(),
            )
            .await
            .unwrap();
            assert!(Statements::now() - before > 0, "a plain connection reads");
        }
    })
    .await;
}

#[tokio::test]
async fn a_rollback_to_a_savepoint_makes_the_attempt_read_again_what_it_remembered_after_it() {
    attempts_remembered(async {
        let w = World::new().await;
        let reader = w.member("reader").await;
        let mut tx = attempt(&w).await;
        let principal = Principal::load(&mut tx, Caller::session(reader), w.now)
            .await
            .unwrap();
        assert!(!may_view(&mut tx, &principal, &w).await);
        sqlx::query("SAVEPOINT trial_change")
            .execute(&mut *tx)
            .await
            .unwrap();
        let maker = Principal::load(&mut tx, Caller::session(w.maker), w.now)
            .await
            .unwrap();
        let change: orch_access_contract::pages::PageChange = serde_json::from_value(json!({
            "rows": [{"permission": "thread.view", "add": [{"holder": support::user_holder(reader)}]}]
        }))
        .unwrap();
        pages::change(
            &mut tx,
            &maker,
            Target::Live(w.thread),
            &change,
            Policy::default(),
            &orch_db::audit::Origin::default(),
        )
        .await
        .unwrap();
        // The decision remembers the changed rows ...
        assert!(may_view(&mut tx, &principal, &w).await);
        assert!(may_view(&mut tx, &principal, &w).await);
        // ... and after the rollback it reads again and gets the rows from before.
        orch_db::pool::rollback_query("ROLLBACK TO SAVEPOINT trial_change")
            .execute(&mut *tx)
            .await
            .unwrap();
        assert!(!may_view(&mut tx, &principal, &w).await);
        tx.rollback().await.unwrap();
    })
    .await;
}
