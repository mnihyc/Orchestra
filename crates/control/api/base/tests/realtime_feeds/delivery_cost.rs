//! What a frame costs the pool when many subscriptions take it: a delivery asks for one connection to read and one
//! to publish, and the rows of the frame are read once for every subscriber that takes it.

use super::*;
use orch_types::new_id;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

/// What one measured piece of a delivery did: how often it asked the pool for a connection (the pool says so for
/// each ask), how many statements it ran, and how many of those read the thread's changed items.
#[derive(Default)]
struct Tally {
    asks: AtomicUsize,
    statements: AtomicUsize,
    item_reads: AtomicUsize,
}

struct Counting(Arc<Tally>);

#[derive(Default)]
struct Seen {
    asking: bool,
    answered: bool,
    statement: String,
}

impl tracing::field::Visit for Seen {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "db.statement" {
            self.statement = value.to_owned();
        }
    }
    fn record_u64(&mut self, field: &tracing::field::Field, _: u64) {
        if field.name() == "pool_size" {
            self.asking = true;
        }
    }
    fn record_f64(&mut self, field: &tracing::field::Field, _: f64) {
        if field.name() == "elapsed_secs" {
            self.answered = true;
        }
    }
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "db.statement" {
            self.statement = format!("{value:?}");
        }
    }
}

impl tracing::Subscriber for Counting {
    fn enabled(&self, meta: &tracing::Metadata<'_>) -> bool {
        matches!(meta.target(), "orch_db::pool" | "sqlx::query")
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let mut seen = Seen::default();
        event.record(&mut seen);
        match event.metadata().target() {
            // The line the pool says when a caller asks for a connection; the one it says when it has it carries the wait.
            "orch_db::pool" if seen.asking && !seen.answered => {
                self.0.asks.fetch_add(1, Ordering::Relaxed);
            }
            "sqlx::query" => {
                self.0.statements.fetch_add(1, Ordering::Relaxed);
                if seen
                    .statement
                    .contains("FROM items i WHERE i.thread_id=$1 AND i.continuation_id=o.owner")
                {
                    self.0.item_reads.fetch_add(1, Ordering::Relaxed);
                }
            }
            _ => {}
        }
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// What each measured piece of a delivery did: its phase, how often it asked the pool, how many statements it ran and
/// how many of them read the thread's changed items.
type Measured = Arc<Mutex<Vec<(&'static str, usize, usize, usize)>>>;

/// Has the server measure every delivery from now on.
fn record(rig: &Rig) -> Measured {
    let measured: Measured = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&measured);
    rig.server.realtime.trace_frame_sql(
        move |_, _, phase| -> (tracing::Dispatch, Box<dyn FnOnce() + Send>) {
            let tally = Arc::new(Tally::default());
            let recorded = Arc::clone(&recorded);
            let done = Arc::clone(&tally);
            (
                tracing::Dispatch::new(Counting(tally)),
                Box::new(move || {
                    recorded.lock().unwrap().push((
                        phase,
                        done.asks.load(Ordering::Relaxed),
                        done.statements.load(Ordering::Relaxed),
                        done.item_reads.load(Ordering::Relaxed),
                    ));
                }),
            )
        },
    );
    measured
}

const SOCKETS: usize = 20;
const FOLLOWS: i64 = 5;
const FRAMES: usize = 3;

fn median(sorted: &[u128]) -> u128 {
    sorted[sorted.len() / 2]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hundred_subscriptions_to_a_thread_ask_the_pool_twice_for_a_frame_and_its_rows_are_read_once()
 {
    let rig = Rig::with_unstarted_engine().await;
    let thread = rig.thread("Delivery cost").await;
    let first = rig.rows(thread).await.seq;
    let feed = format!("thread:{thread}");
    // Twenty tabs of one person, each following the thread five times: a hundred subscriptions to one feed.
    let mut clients = Vec::new();
    for _ in 0..SOCKETS {
        let mut client = Client::signed_in(rig.server.addr, &rig.token).await;
        for id in 1..=FOLLOWS {
            client.sub(id, &feed, Some(first)).await;
            loop {
                let frame = client.frame().await;
                assert_ne!(frame["op"], "error", "{frame}");
                if frame["op"] == "subscribed" && frame["id"] == id {
                    break;
                }
            }
        }
        clients.push(client);
    }
    let measured = record(&rig);
    // The pool of the busy installation: most of its connections are in other hands, so that every ask for one
    // waits its turn behind the others' (the rig's pool holds 24).
    let mut others = Vec::new();
    for _ in 0..19 {
        others.push(rig.pool.acquire().await.unwrap());
    }
    let wrote = Arc::new(Mutex::new(vec![None; FRAMES]));
    let mut readers = tokio::task::JoinSet::new();
    for mut client in clients {
        let wrote = Arc::clone(&wrote);
        readers.spawn(async move {
            let mut lags = Vec::new();
            // The newest number each subscription has been sent: it is done with the last frame's.
            let mut newest = std::collections::BTreeMap::<i64, i64>::new();
            let last = first + i64::try_from(FRAMES).unwrap();
            while newest.len() < usize::try_from(FOLLOWS).unwrap()
                || newest.values().any(|seq| *seq < last)
            {
                let frame = client.frame().await;
                assert_ne!(frame["op"], "error", "{frame}");
                assert_ne!(
                    frame["op"], "resync",
                    "an ordinary live item needs no replacement page"
                );
                if frame["op"] != "sync" {
                    continue;
                }
                let number = frame["seq"].as_i64().unwrap() - first - 1;
                let at: Option<Instant> = wrote.lock().unwrap()[usize::try_from(number).unwrap()];
                lags.push(at.expect("a frame follows its write").elapsed().as_millis());
                newest.insert(
                    frame["id"].as_i64().unwrap(),
                    frame["seq"].as_i64().unwrap(),
                );
            }
            (client, lags)
        });
    }
    for number in 0..FRAMES {
        wrote.lock().unwrap()[number] = Some(Instant::now());
        let mut tx = rig.pool.begin().await.unwrap();
        let seq = orch_db::sequences::next(&mut tx, thread)
            .await
            .unwrap()
            .unwrap();
        sqlx::query(
            "INSERT INTO items(id,thread_id,segment_id,kind,status,payload,seq_created,seq_updated)
             SELECT $1,$2,id,'agent_message','completed',
                    jsonb_build_object('text','A live message','text_len',14),$3,$3
               FROM segments WHERE thread_id=$2 ORDER BY ordinal LIMIT 1",
        )
        .bind(new_id())
        .bind(thread)
        .bind(seq)
        .execute(&mut *tx)
        .await
        .unwrap();
        orch_db::sequences::notify(&mut tx, thread, seq)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let mut lags = Vec::new();
    let mut sockets = Vec::new();
    while let Some(done) = readers.join_next().await {
        let (client, mut each) = done.unwrap();
        lags.append(&mut each);
        sockets.push(client);
    }
    drop(others);
    drop(sockets);
    rig.shutdown().await;
    lags.sort_unstable();
    let measured = measured.lock().unwrap();
    let of = |phase: &str| -> Vec<(usize, usize, usize)> {
        measured
            .iter()
            .filter(|(each, ..)| *each == phase)
            .map(|(_, asks, statements, item_reads)| (*asks, *statements, *item_reads))
            .collect()
    };
    let most = |phase: &str| of(phase).iter().map(|each| each.0).max().unwrap_or(0);
    eprintln!(
        "delivery cost: {} deliveries, lag p50 {} ms max {} ms; pool asks of one delivery: read {} + epoch {} + access {} + identity {}; \
         item reads over all reads {}; statements over all reads {}",
        lags.len(),
        median(&lags),
        lags.last().unwrap(),
        most("read"),
        most("publication.epoch"),
        most("publication.access"),
        most("publication.identity"),
        of("read").iter().map(|each| each.2).sum::<usize>(),
        of("read").iter().map(|each| each.1).sum::<usize>(),
    );
    // A frame that waits for the next write is taken together with it; every subscription still gets the last.
    assert!(lags.len() >= SOCKETS * usize::try_from(FOLLOWS).unwrap());
    assert!(
        of("read").len() >= lags.len(),
        "every delivery was measured: {} of {}",
        of("read").len(),
        lags.len()
    );
    // What a delivery asks of the pool: one connection for what it reads and checks, one for what it publishes.
    assert!(most("read") <= 1, "read asked {} times", most("read"));
    assert!(
        most("publication.epoch") <= 1,
        "the epoch asked {} times",
        most("publication.epoch")
    );
    assert_eq!(
        most("publication.access"),
        0,
        "the check before publication uses the connection the epoch was read on"
    );
    assert!(most("publication.identity") <= 1);
    // The rows of a frame are read once for the subscribers that take it, each subscriber then reading its own view.
    let item_reads: usize = of("read").iter().map(|each| each.2).sum();
    assert!(
        item_reads * 10 <= lags.len(),
        "the changed items of {FRAMES} frames were read {item_reads} times for {} deliveries",
        lags.len()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_deliveries_of_a_turn_ask_the_pool_once_to_read_and_once_to_publish() {
    // The frames of a turn carry what is each reader's own (the thread as they read it, their prompt summaries,
    // their decisions): everything a delivery reads, on one connection.
    let rig = Rig::new().await;
    let thread = rig.thread("Delivery asks").await;
    let first = rig.rows(thread).await.seq;
    let feed = format!("thread:{thread}");
    let mut clients = Vec::new();
    for _ in 0..3 {
        let mut client = Client::signed_in(rig.server.addr, &rig.token).await;
        client.sub(1, &feed, Some(first)).await;
        loop {
            let frame = client.frame().await;
            assert_ne!(frame["op"], "error", "{frame}");
            if frame["op"] == "subscribed" {
                break;
            }
        }
        clients.push(client);
    }
    let measured = record(&rig);
    let turn = rig.send(thread, "Show what a delivery costs").await;
    rig.begin_message(thread, &turn, "reply").await;
    rig.finish_turn(thread, &turn, "reply", "Completed text")
        .await;
    for client in &mut clients {
        while !client.is_quiet_for(Duration::from_millis(1_500)).await {}
    }
    drop(clients);
    rig.shutdown().await;
    let measured = measured.lock().unwrap();
    let reads = measured.iter().filter(|each| each.0 == "read").count();
    assert!(reads >= 3, "every reader was read for: {reads}");
    for phase in [
        "read",
        "publication.identity",
        "publication.epoch",
        "publication.access",
    ] {
        let most = measured
            .iter()
            .filter(|each| each.0 == phase)
            .map(|each| each.1)
            .max()
            .unwrap_or(0);
        eprintln!("turn deliveries: {phase} asked the pool at most {most} times");
        let allowed = usize::from(phase == "read" || phase == "publication.epoch");
        assert!(
            most <= allowed,
            "{phase} asked the pool {most} times in one delivery"
        );
    }
}
