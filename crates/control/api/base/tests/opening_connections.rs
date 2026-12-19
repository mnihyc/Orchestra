//! What a page's composed opening holds of the pool: its parts run at once, each on a connection of its own, and none
//! of them asks for another while it holds a transaction (a pool whose connections are all held by parts that wait
//! for another stalls every opening beside them). The figure of each part alone is printed.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]

mod places;
mod rig;
mod support;

use orch_types::Id;
use rig::Scene;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The most connections of the pool that were in use at once while `work` ran, as the pool counts them every half
/// millisecond; a connection held for less than that may be missed, so this is a lower bound.
async fn most_in_use_during<F: Future>(db: &orch_db::Db, work: F) -> (usize, F::Output) {
    let peak = Arc::new(AtomicUsize::new(0));
    let sampled = Arc::clone(&peak);
    let pool = db.pool().clone();
    let sampler = tokio::spawn(async move {
        loop {
            let held = usize::try_from(pool.size()).unwrap() - pool.num_idle();
            sampled.fetch_max(held, Ordering::Relaxed);
            tokio::time::sleep(std::time::Duration::from_micros(500)).await;
        }
    });
    let output = work.await;
    sampler.abort();
    (peak.load(Ordering::Relaxed), output)
}

/// One composed opening of `reads` with the browser's cookie, read to its last line.
async fn open_once(world: &support::World, cookie: &str, reads: &[String]) {
    use futures::StreamExt as _;
    use orch_api_contract::auth::AuthSessionOpen;
    use orch_api_contract::common::CSRF_HEADER;
    let query = form_urlencoded::Serializer::new(String::new())
        .extend_pairs(reads.iter().map(|read| ("read", read)))
        .finish();
    let response = world
        .app
        .call(AuthSessionOpen, &[])
        .raw_query(&query)
        .header(CSRF_HEADER, "1")
        .header("cookie", cookie)
        .send_response()
        .await;
    assert_eq!(response.status().as_u16(), 200);
    let mut body = response.into_body().into_data_stream();
    let mut raw = Vec::new();
    while let Some(chunk) = body.next().await {
        raw.extend_from_slice(&chunk.unwrap());
    }
    let lines: Vec<serde_json::Value> = raw
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect();
    assert_eq!(lines.len(), reads.len() + 1);
    for line in &lines[1..] {
        assert_eq!(line["status"], "ready", "{line}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_parts_of_an_opening_hold_one_connection_each_and_none_asks_for_another_while_it_holds_one()
 {
    let s = Scene::for_requests_on(32).await;
    let world = &s.rig.world;
    let (org, project, topic) = (
        s.tree.org.base.id,
        s.tree.project.base.id,
        s.tree.topic.base.id,
    );
    let thread = s.thread().await.base.id;
    let (provider, environment) = (s.on.provider, s.on.environment);
    let tree = |parent: Id| {
        let opens = if parent == org {
            "&open_kinds=org%2Cproject"
        } else {
            ""
        };
        format!("/orgs/{org}/tree?sort=navigation&locale=en&parent_id={parent}{opens}")
    };
    // The thread page's first reads, as the browser names them.
    let reads = vec![
        "/me/bootstrap".to_owned(),
        format!("/threads/{thread}/opening"),
        format!("/providers/{provider}"),
        format!("/nodes/{thread}/permissions"),
        format!("/environments/{environment}/sync"),
        format!("/threads/{thread}/outline?limit=200&projection_revision=1"),
        format!(
            "/search/names?kinds=org%2Cproject%2Ctopic%2Cthread%2Cdocument&limit=10&org_id={org}"
        ),
        format!("/orgs/{org}/tree?path_to={thread}"),
        tree(org),
        tree(project),
        tree(topic),
        format!("/nodes/{org}/settings"),
    ];
    let cookie = world.sign_in(&s.ada.person).await.browser();
    let db = world.app.app.db.clone();
    // Once for the connections, the plans and the caches of a first opening.
    open_once(world, &cookie, &reads).await;
    let (_, nested_before) = orch_db::pool::guard_reports();
    // What the fixture itself holds while nothing is asked of it (its supervisor and listeners): the opening with no
    // part. Each figure is the least of three runs, so that a background task that came by once does not count.
    let mut baseline = usize::MAX;
    for _ in 0..3 {
        baseline = baseline.min(
            most_in_use_during(&db, open_once(world, &cookie, &[]))
                .await
                .0,
        );
    }
    let mut each = Vec::new();
    for read in &reads {
        let mut held = usize::MAX;
        for _ in 0..3 {
            held = held.min(
                most_in_use_during(&db, open_once(world, &cookie, std::slice::from_ref(read)))
                    .await
                    .0,
            );
        }
        each.push((read.split('?').next().unwrap_or(read).to_owned(), held));
    }
    let mut whole = usize::MAX;
    for _ in 0..3 {
        whole = whole.min(
            most_in_use_during(&db, open_once(world, &cookie, &reads))
                .await
                .0,
        );
    }
    let (_, nested_after) = orch_db::pool::guard_reports();
    println!(
        "opening connections: {} parts; held at once with no part {baseline}, with all of them {whole}; asks made while a transaction was held {}",
        reads.len(),
        nested_after - nested_before
    );
    for (read, held) in &each {
        println!("part connections held alone {held} (beyond the fixture's {baseline}) {read}");
    }
    assert_eq!(
        nested_after - nested_before,
        0,
        "a part asked the pool for a connection while it held a transaction"
    );
    // One connection for each part, and the one the page's own session read may still be giving back to the pool
    // when the parts begin (a connection is in use until the pool has taken it back).
    assert!(
        whole <= baseline + reads.len() + 1,
        "{} parts held {} connections at once",
        reads.len(),
        whole - baseline
    );
}
