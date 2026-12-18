//! What it costs to count a very long conversation: no statement reads the history whole. The database ends a request's
//! statement after fifteen seconds, and one statement over a history of 100,000 turns took ten (200,000 turns: twenty). The
//! conversation here is long for the limit this case gives its connection, one tenth of that, as one of 150,000 turns is for
//! the limit a request has.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]

mod common;

use common::{World, eventually, queued};
use orch_authz::Caller;
use orch_db::pool::Limits;
use orch_db::queries::{exports, threads};
use std::time::{Duration, Instant};

/// Turns of the conversation: with the four items each of them makes, about as many statements-worth as the limit allows
/// a statement over the whole history to take, several times over.
const TURNS: i64 = 60_000;
/// The limit of a statement on the connection that reads the history: a tenth of a request's.
const LIMIT: Duration = Duration::from_millis(1_500);

#[tokio::test]
async fn the_size_of_a_very_long_conversation_is_counted_in_statements_that_each_stay_inside_the_limit()
 {
    let world = World::new().await;
    let source = world
        .thread("A conversation too long for one statement")
        .await;
    world
        .engine()
        .submit_input(&Caller::session(world.ada), source, queued("Ask"))
        .await
        .unwrap();
    world.run_turn(source, 0, "Answer").await;
    eventually("the seed turn is accounted", || async {
        let mut conn = world.pool.acquire().await.unwrap();
        !threads::turn_end_work_pending(&mut conn, source)
            .await
            .unwrap()
    })
    .await;
    world.wait_followed_up(source).await;
    world.grow_history(source, TURNS).await;

    let defaults = orch_config::ServerConfig::default().database;
    let limited = orch_db::Db::connect_with_limits(
        &world.db.url,
        1,
        Duration::from_millis(defaults.slow_statement_ms),
        Duration::from_millis(defaults.slow_acquire_ms),
        Limits {
            statement: Some(LIMIT),
            ..Limits::REQUESTS
        },
    )
    .await
    .unwrap();
    let mut conn = limited.acquire().await.unwrap();
    let span = exports::Span::default();

    // The history is long for this limit: one statement that reads it whole, as the size was counted once, is ended.
    const WHOLE: &str = "WITH owners AS (SELECT t.node_id AS thread_id,t.active_continuation_id AS owner,1 AS first_turn,
          2147483647 AS last_turn,0::bigint AS first_seq,9223372036854775807::bigint AS last_seq
          FROM threads t WHERE t.node_id=$1)
        SELECT COALESCE(sum(pg_column_size(to_jsonb(i)->'payload')),0)::bigint
          FROM owners o JOIN items i ON i.thread_id=o.thread_id AND i.continuation_id=o.owner
         WHERE i.seq_created BETWEEN o.first_seq AND o.last_seq AND i.stream='main' AND i.kind<>'reasoning'
           AND (i.turn_id IS NULL OR EXISTS(SELECT 1 FROM turns t WHERE t.id=i.turn_id
                AND t.ordinal BETWEEN o.first_turn AND o.last_turn))";
    let whole = sqlx::query_scalar::<_, i64>(WHOLE)
        .bind(source)
        .fetch_one(&mut *conn)
        .await;
    assert!(
        whole
            .as_ref()
            .is_err_and(|error| error.to_string().contains("statement timeout")),
        "one statement over {TURNS} turns is ended by a limit of {} ms: {whole:?}",
        LIMIT.as_millis()
    );

    let began = Instant::now();
    let facts = exports::conversation_facts(&mut conn, &[source], span)
        .await
        .expect("counting the size of the conversation takes no statement the limit ends");
    eprintln!(
        "history-statements conversation_facts {} ms",
        began.elapsed().as_millis()
    );
    let began = Instant::now();
    let files = exports::input_files(&mut conn, &[source], 1_000_000, span)
        .await
        .expect("counting the files of its messages takes no statement the limit ends");
    eprintln!(
        "history-statements input_files {} ms",
        began.elapsed().as_millis()
    );

    // What the size is, said by a plain sum over the items: the conversation's main stream without its reasoning.
    let bytes: i64 = sqlx::query_scalar(WHOLE)
        .bind(source)
        .fetch_one(world.pool.pool())
        .await
        .unwrap();
    assert!(bytes > 0);
    assert_eq!(facts[&source].bytes, bytes);
    // The messages of the conversation carry no file.
    assert_eq!(
        files.get(&source).copied().unwrap_or_default(),
        exports::FileFacts::default()
    );
    drop(conn);
    limited.pool().close().await;
}
