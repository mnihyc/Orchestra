//! The rollups by day and by month follow the ledger row by row and are the same as a rebuild from the ledger makes of it, whatever the ledger holds; a figure read from the ledger is the one read from the days.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]

use chrono::{DateTime, Duration, NaiveDate, TimeZone, Utc};
use orch_api_contract::usage::{UsageBucket, UsageDimension};
use orch_db::usage::ledger::{
    self, Attribution, NewEvent, NewSummary, SummaryAttribution, Tokens, record, record_summary,
};
use orch_db::usage::rollup::{self, Filter, Read};
use orch_db::{Conn, Db};
use orch_testkit::database::TestDb;
use orch_types::{Id, Json, new_id};
use serde_json::json;
use sqlx::postgres::PgPoolOptions;

async fn world() -> (TestDb, Db) {
    let db = TestDb::fresh().await;
    let pool = Db::from_pool(
        PgPoolOptions::new()
            .max_connections(4)
            .connect(&db.url)
            .await
            .unwrap(),
    );
    (db, pool)
}

async fn same_health_window(
    conn: &mut Conn,
    provider: Id,
    from: DateTime<Utc>,
    until: DateTime<Utc>,
) {
    let filter = Filter {
        provider: Some(provider),
        ..Filter::default()
    };
    let expected = rollup::window(conn, from, until, &filter)
        .await
        .unwrap()
        .performance;
    let actual = rollup::performance_window(conn, from, until, &filter)
        .await
        .unwrap();
    assert_eq!(
        actual, expected,
        "exact boundaries, error counts and percentile buckets stay the ledger's own"
    );
}

#[tokio::test]
async fn provider_health_keeps_negative_instants_and_the_last_microsecond_before_a_large_prefix_boundary()
 {
    let (_fixture, db) = world().await;
    let mut tx = db.begin().await.unwrap();
    let provider = new_id();
    let boundary = DateTime::<Utc>::from_timestamp_micros(1_i64 << 56).unwrap();
    let epoch = DateTime::<Utc>::from_timestamp_micros(0).unwrap();
    for at in [
        epoch - Duration::microseconds(1),
        epoch,
        boundary - Duration::microseconds(1),
        boundary,
    ] {
        sqlx::query("INSERT INTO usage_events(id,change_seq,at,origin,scope,counted,org_id,project_id,topic_id,provider_id,model,outcome) VALUES($1,0,$2,'orch','request',false,$3,$4,$5,$6,'test-model','done')")
            .bind(new_id()).bind(at).bind(new_id()).bind(new_id()).bind(new_id()).bind(provider).execute(&mut *tx).await.unwrap();
    }
    same_health_window(&mut tx, provider, epoch, boundary).await;
    same_health_window(&mut tx, provider, epoch - Duration::seconds(1), epoch).await;
    tx.rollback().await.unwrap();
}

#[tokio::test]
async fn a_repeated_provider_health_read_does_not_replay_the_requests_in_its_window() {
    let (_fixture, db) = world().await;
    let mut tx = db.begin().await.unwrap();
    let provider = new_id();
    let now = Utc.with_ymd_and_hms(2026, 11, 15, 12, 0, 0).unwrap();
    // Many requests at distinct instants distinguish a hot window read from a rate-sized scan.
    sqlx::query("INSERT INTO usage_events(id,change_seq,at,origin,scope,counted,org_id,project_id,topic_id,provider_id,model,outcome,first_token_ms,speed_milli,generation_ms,streamed_output_tokens) SELECT md5('health-request-'||n)::uuid,0,$1::timestamptz-n*interval '1 millisecond','forwarder','request',false,$2,$3,$4,$5,'test-model',CASE WHEN n%5=0 THEN 'provider_busy' ELSE 'done' END,n*10,n*100,100,2 FROM generate_series(1,1000) AS n")
        .bind(now).bind(new_id()).bind(new_id()).bind(new_id()).bind(provider).execute(&mut *tx).await.unwrap();
    let from = now - Duration::minutes(15);
    let until = now + Duration::microseconds(1);
    same_health_window(&mut tx, provider, from, until).await;
    let reads = "SELECT COALESCE(sum(seq_tup_read+idx_tup_fetch),0)::bigint FROM pg_stat_xact_user_tables WHERE relid='usage_events'::regclass";
    let before: i64 = sqlx::query_scalar(reads).fetch_one(&mut *tx).await.unwrap();
    let value = rollup::performance_window(
        &mut tx,
        from,
        until,
        &Filter {
            provider: Some(provider),
            ..Filter::default()
        },
    )
    .await
    .unwrap();
    let after: i64 = sqlx::query_scalar(reads).fetch_one(&mut *tx).await.unwrap();
    assert_eq!(value.requests, 1000);
    assert_eq!(
        after - before,
        0,
        "an unchanged window reread historical ledger rows"
    );
    sqlx::query(
        "UPDATE usage_events SET first_token_ms=12000 WHERE id=md5('health-request-1')::uuid",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    let before: i64 = sqlx::query_scalar(reads).fetch_one(&mut *tx).await.unwrap();
    rollup::performance_window(
        &mut tx,
        from,
        until,
        &Filter {
            provider: Some(provider),
            ..Filter::default()
        },
    )
    .await
    .unwrap();
    let after: i64 = sqlx::query_scalar(reads).fetch_one(&mut *tx).await.unwrap();
    assert!(
        after - before <= 1,
        "one changed request replayed {} ledger rows",
        after - before
    );
    tx.commit().await.unwrap();
    let mut tx = db.begin().await.unwrap();
    same_health_window(&mut tx, provider, now - Duration::milliseconds(500), until).await;
    same_health_window(&mut tx, provider, from, until).await;
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn provider_health_keeps_late_replacements_expiry_and_exact_time_boundaries_without_double_counting()
 {
    let (_fixture, db) = world().await;
    let mut tx = db.begin().await.unwrap();
    let provider = new_id();
    let other = new_id();
    let at = Utc.with_ymd_and_hms(2026, 11, 15, 12, 0, 0).unwrap();
    let first = new_id();
    let second = new_id();
    for (id, who, when) in [
        (first, provider, at),
        (second, provider, at + Duration::microseconds(1)),
        (new_id(), other, at),
    ] {
        sqlx::query("INSERT INTO usage_events(id,change_seq,at,origin,scope,counted,org_id,project_id,topic_id,provider_id,model,outcome,first_token_ms,speed_milli,generation_ms,streamed_output_tokens) VALUES($1,0,$2,'forwarder','request',false,$3,$4,$5,$6,'test-model','done',0,1000,100,2)")
            .bind(id).bind(when).bind(new_id()).bind(new_id()).bind(new_id()).bind(who).execute(&mut *tx).await.unwrap();
    }
    same_health_window(&mut tx, provider, at, at + Duration::microseconds(1)).await;
    same_health_window(&mut tx, provider, at, at + Duration::microseconds(2)).await;
    sqlx::query("UPDATE usage_events SET outcome='provider_busy',first_token_ms=4000,speed_milli=NULL,measurement_states=$2 WHERE id=$1")
        .bind(first).bind(json!({"reasoning_hidden":true,"speed_milli":{"state":"empty"}})).execute(&mut *tx).await.unwrap();
    same_health_window(&mut tx, provider, at, at + Duration::microseconds(2)).await;
    sqlx::query("UPDATE usage_events SET provider_id=$2,at=$3 WHERE id=$1")
        .bind(second)
        .bind(other)
        .bind(at - Duration::microseconds(1))
        .execute(&mut *tx)
        .await
        .unwrap();
    same_health_window(&mut tx, provider, at, at + Duration::microseconds(2)).await;
    same_health_window(
        &mut tx,
        other,
        at - Duration::seconds(1),
        at + Duration::seconds(1),
    )
    .await;
    let late = new_id();
    sqlx::query("INSERT INTO usage_events(id,change_seq,at,origin,scope,counted,org_id,project_id,topic_id,provider_id,model,outcome) VALUES($1,0,$2,'orch','request',false,$3,$4,$5,$6,'test-model','done') ON CONFLICT DO NOTHING")
        .bind(late).bind(at).bind(new_id()).bind(new_id()).bind(new_id()).bind(provider).execute(&mut *tx).await.unwrap();
    same_health_window(&mut tx, provider, at, at + Duration::microseconds(2)).await;
    sqlx::query("DELETE FROM usage_events WHERE id=$1")
        .bind(first)
        .execute(&mut *tx)
        .await
        .unwrap();
    same_health_window(&mut tx, provider, at, at + Duration::microseconds(2)).await;
    same_health_window(
        &mut tx,
        provider,
        at + Duration::seconds(1),
        at + Duration::seconds(2),
    )
    .await;
    same_health_window(
        &mut tx,
        provider,
        at - Duration::seconds(1),
        at + Duration::seconds(1),
    )
    .await;
    tx.rollback().await.unwrap();
}

/// Requests `lo..=hi` of one statement, every column a function of its number and `salt`, so that a statement can be
/// made again: outcomes (also none), the speed and first-token figures at their edges (none, zero, ordinary, past the
/// last bucket), hidden reasoning and short streams, many requests at one instant, instants before 1970 and around
/// 2^56 microseconds, and two providers.
async fn mixed_requests(conn: &mut Conn, salt: &str, lo: i32, hi: i32, providers: (Id, Id)) {
    sqlx::query("INSERT INTO usage_events(id,change_seq,at,origin,purpose,scope,counted,org_id,project_id,topic_id,provider_id,model,input_tokens,total_tokens,credits,outcome,first_token_ms,speed_milli,generation_ms,streamed_output_tokens,measurement_states)
      SELECT md5(s.salt||g.n)::uuid,0,
        CASE abs(hashtext(s.salt||'a'||g.n))%6
          WHEN 0 THEN timestamptz '2026-11-01 00:00:00+00'+(abs(hashtext(s.salt||'b'||g.n))%120)*interval '1 second'
          WHEN 1 THEN timestamptz '2026-11-01 00:00:00+00'+(abs(hashtext(s.salt||'b'||g.n))%7)*interval '1 microsecond'
          WHEN 2 THEN timestamptz '2019-03-04 05:06:07.123456+00'+(abs(hashtext(s.salt||'b'||g.n))%900000)*interval '1 minute'
          WHEN 3 THEN timestamptz '1969-12-31 23:59:59.999999+00'-(abs(hashtext(s.salt||'b'||g.n))%5000)*interval '1 microsecond'
          WHEN 4 THEN to_timestamp(0)+((1::bigint<<56)-3+(abs(hashtext(s.salt||'b'||g.n))%7))*interval '1 microsecond'
          ELSE timestamptz '2026-11-01 00:00:00+00'+(abs(hashtext(s.salt||'b'||g.n))%86400)*interval '1 second' END,
        'forwarder','turn','request',false,md5('org')::uuid,md5('project')::uuid,md5('topic')::uuid,
        CASE WHEN abs(hashtext(s.salt||'p'||g.n))%4=0 THEN $3 ELSE $2 END,'m',8000,10000,0,
        CASE abs(hashtext(s.salt||'o'||g.n))%9 WHEN 0 THEN NULL WHEN 1 THEN 'provider_busy' WHEN 2 THEN 'rate_limited' WHEN 3 THEN 'failed'
          WHEN 4 THEN 'cancelled' WHEN 5 THEN 'some_other_code' ELSE 'done' END,
        CASE abs(hashtext(s.salt||'f'||g.n))%7 WHEN 0 THEN NULL WHEN 1 THEN 0 WHEN 2 THEN 1 WHEN 3 THEN 5000000 ELSE 20+abs(hashtext(s.salt||'g'||g.n))%4000 END,
        CASE abs(hashtext(s.salt||'s'||g.n))%7 WHEN 0 THEN NULL WHEN 1 THEN 0 WHEN 2 THEN 1 WHEN 3 THEN 2000000000 ELSE 500+abs(hashtext(s.salt||'t'||g.n))%90000 END,
        CASE abs(hashtext(s.salt||'m'||g.n))%4 WHEN 0 THEN NULL ELSE abs(hashtext(s.salt||'n'||g.n))%9000 END,
        CASE abs(hashtext(s.salt||'k'||g.n))%4 WHEN 0 THEN NULL ELSE abs(hashtext(s.salt||'l'||g.n))%500 END,
        CASE abs(hashtext(s.salt||'r'||g.n))%8 WHEN 0 THEN '{\"reasoning_hidden\":true}'::jsonb WHEN 1 THEN '{\"reasoning_hidden\":false}'::jsonb
          WHEN 2 THEN '{\"speed_milli\":{\"state\":\"empty\"}}'::jsonb WHEN 3 THEN '{\"speed_milli\":{\"state\":\"measured\"}}'::jsonb
          WHEN 4 THEN '{\"reasoning_hidden\":true,\"speed_milli\":{\"state\":\"empty\"}}'::jsonb ELSE '{}'::jsonb END
      FROM (SELECT $1::text AS salt) s, generate_series($4::int,$5::int) g(n)")
        .bind(salt).bind(providers.0).bind(providers.1).bind(lo).bind(hi)
        .execute(conn).await.unwrap();
}

/// Both providers' health over the whole span of the ledger, and over three narrow spans (a cluster of instants, the
/// instants before 1970, those around 2^56 microseconds) is the ledger's own.
async fn same_health_everywhere(conn: &mut Conn, providers: (Id, Id)) {
    let at = |y, m, d| Utc.with_ymd_and_hms(y, m, d, 0, 0, 0).unwrap();
    let boundary = DateTime::<Utc>::from_timestamp_micros(1_i64 << 56).unwrap();
    for provider in [providers.0, providers.1] {
        for (from, until) in [
            (at(1900, 1, 1), at(4400, 1, 1)),
            (at(2026, 11, 1), at(2026, 11, 1) + Duration::seconds(120)),
            (at(1969, 12, 31), at(1970, 1, 1)),
            (
                boundary - Duration::microseconds(4),
                boundary + Duration::microseconds(5),
            ),
        ] {
            same_health_window(conn, provider, from, until).await;
        }
    }
}

/// The first half of a history: statements of a thousand, of one, of seven and of fifty requests, and one of none.
async fn requests_in_statements(conn: &mut Conn, providers: (Id, Id)) {
    mixed_requests(conn, "thousand", 1, 1000, providers).await;
    for i in 1..=40 {
        mixed_requests(conn, &format!("single-{i}"), i, i, providers).await;
    }
    mixed_requests(conn, "seven", 1, 7, providers).await;
    mixed_requests(conn, "fifty", 1, 50, providers).await;
    mixed_requests(conn, "none", 1, 0, providers).await;
}

/// The second half: updates of every figure the fold reads (and one of figures it does not), deletes, a provider
/// emptied, and requests written again into the nodes that are left at zero. Health is the ledger's after each.
async fn requests_changed(conn: &mut Conn, providers: (Id, Id)) {
    for change in [
        "UPDATE usage_events SET outcome='failed' WHERE id IN (SELECT id FROM usage_events WHERE outcome='done' ORDER BY id LIMIT 40)",
        "UPDATE usage_events SET first_token_ms=first_token_ms+17,speed_milli=speed_milli+1000 WHERE id IN (SELECT id FROM usage_events WHERE speed_milli IS NOT NULL AND first_token_ms IS NOT NULL ORDER BY id LIMIT 40)",
        "UPDATE usage_events SET at=at+interval '3 days' WHERE id IN (SELECT id FROM usage_events ORDER BY id DESC LIMIT 40)",
        "UPDATE usage_events SET provider_id=$1 WHERE id IN (SELECT id FROM usage_events WHERE provider_id=$2 ORDER BY id LIMIT 40)",
        "UPDATE usage_events SET measurement_states='{\"reasoning_hidden\":true,\"speed_milli\":{\"state\":\"empty\"}}'::jsonb WHERE id IN (SELECT id FROM usage_events ORDER BY id LIMIT 40)",
        "UPDATE usage_events SET outcome=NULL WHERE id IN (SELECT id FROM usage_events WHERE outcome IS NOT NULL ORDER BY id LIMIT 25)",
        "UPDATE usage_events SET outcome='done' WHERE id IN (SELECT id FROM usage_events WHERE outcome IS NULL ORDER BY id LIMIT 10)",
        "UPDATE usage_events SET model='other',input_tokens=input_tokens+1",
        "DELETE FROM usage_events WHERE id IN (SELECT id FROM usage_events ORDER BY id LIMIT 100)",
        "DELETE FROM usage_events WHERE provider_id=$1",
    ] {
        let query = sqlx::query(change);
        let query = if change.contains("$2") {
            query.bind(providers.1).bind(providers.0)
        } else if change.contains("$1") {
            query.bind(providers.1)
        } else {
            query
        };
        query.execute(&mut *conn).await.unwrap();
        same_health_everywhere(conn, providers).await;
    }
    mixed_requests(conn, "again", 1, 300, providers).await;
    same_health_everywhere(conn, providers).await;
}

#[tokio::test]
async fn provider_health_of_mixed_statements_updates_and_deletes_is_the_ledgers_in_every_node() {
    let (_fixture, db) = world().await;
    let mut tx = db.begin().await.unwrap();
    let providers = (new_id(), new_id());
    requests_in_statements(&mut tx, providers).await;
    same_health_everywhere(&mut tx, providers).await;
    requests_changed(&mut tx, providers).await;
    tx.rollback().await.unwrap();
}

/// The text of `migrations/<file>` from the line that starts with `from` to the line that starts with `to`.
fn migration_part(file: &str, from: &str, to: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../migrations")
        .join(file);
    let text = std::fs::read_to_string(path).expect("the migration is shipped");
    let start = text.find(from).expect("the part starts here");
    let end = start + text[start..].find(to).expect("the part ends here");
    text[start..end].to_string()
}

#[tokio::test]
async fn the_update_of_the_health_fold_leaves_the_tree_of_a_ledger_with_rows_as_it_is_and_keeps_it_the_ledgers()
 {
    let (_fixture, db) = world().await;
    let mut tx = db.begin().await.unwrap();
    // The fold as 0014 shipped it, put back over the schema of now.
    for (from, to) in [
        (
            "CREATE FUNCTION usage_health_add(",
            "CREATE AGGREGATE usage_health_merge",
        ),
        (
            "CREATE FUNCTION usage_health_changed(",
            "CREATE TRIGGER usage_health_changed",
        ),
        (
            "CREATE FUNCTION usage_health_inserted(",
            "CREATE TRIGGER usage_health_inserted",
        ),
    ] {
        let shipped = migration_part("0014_usage.sql", from, to).replacen(
            "CREATE FUNCTION",
            "CREATE OR REPLACE FUNCTION",
            1,
        );
        sqlx::raw_sql(sqlx::AssertSqlSafe(shipped))
            .execute(&mut *tx)
            .await
            .unwrap();
    }
    let providers = (new_id(), new_id());
    requests_in_statements(&mut tx, providers).await;
    same_health_everywhere(&mut tx, providers).await;
    let tree = "SELECT provider_id,level,prefix,totals FROM usage_health_tree ORDER BY 1,2,3";
    let before: Vec<(Id, i16, i64, Json)> = sqlx::query_as(tree).fetch_all(&mut *tx).await.unwrap();
    assert!(before.len() > 1000, "the ledger has made a tree to keep");
    let update = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../migrations/0026_provider_health_fold.sql"),
    )
    .expect("the update is shipped");
    sqlx::raw_sql(sqlx::AssertSqlSafe(update))
        .execute(&mut *tx)
        .await
        .unwrap();
    let after: Vec<(Id, i16, i64, Json)> = sqlx::query_as(tree).fetch_all(&mut *tx).await.unwrap();
    assert_eq!(before, after, "the update changes no node");
    requests_changed(&mut tx, providers).await;
    tx.rollback().await.unwrap();
}

/// A small deterministic source of choices, so that a failing ledger can be made again.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(n).unwrap()).unwrap()
    }

    fn one_of<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

/// The places, people and providers a random ledger is made of.
struct Pool {
    topics: Vec<(Id, Id, Id)>,
    threads: Vec<Id>,
    providers: Vec<Id>,
    entries: Vec<Id>,
    users: Vec<Id>,
    agents: Vec<Id>,
}

impl Pool {
    fn new() -> Self {
        let ids = |n: usize| (0..n).map(|_| new_id()).collect::<Vec<_>>();
        Self {
            topics: (0..4).map(|_| (new_id(), new_id(), new_id())).collect(),
            threads: ids(6),
            providers: ids(3),
            entries: ids(2),
            users: ids(3),
            agents: ids(2),
        }
    }
}

impl Pool {
    /// Topics that moved: each is found under two orgs and projects, so its rows name either place.
    fn moved() -> Self {
        let mut pool = Self::new();
        pool.topics = pool
            .topics
            .iter()
            .flat_map(|&(org, project, topic)| [(org, project, topic), (new_id(), new_id(), topic)])
            .collect();
        pool
    }
}

fn attribution(pool: &Pool, dice: &mut Dice, turn: Id) -> Attribution {
    let (org, project, topic) = *dice.one_of(&pool.topics);
    Attribution {
        org_id: org,
        project_id: project,
        topic_id: topic,
        thread_id: *dice.one_of(&pool.threads),
        segment_id: new_id(),
        turn_id: turn,
        provider_id: *dice.one_of(&pool.providers),
        entry_id: dice.below(2).eq(&0).then(|| *dice.one_of(&pool.entries)),
        user_id: dice.below(4).ne(&0).then(|| *dice.one_of(&pool.users)),
        agent_id: Some(*dice.one_of(&pool.agents)),
        harness_kind: dice
            .below(5)
            .ne(&0)
            .then(|| (*dice.one_of(&["codex", "claude-code"])).to_owned()),
        environment_id: None,
        environment_kind: dice
            .below(3)
            .ne(&0)
            .then(|| (*dice.one_of(&["managed", "connected"])).to_owned()),
        arrangement: Some("key_separated".to_owned()),
        turn_model: "gpt-6-sol".to_owned(),
        effort: dice
            .below(2)
            .eq(&0)
            .then(|| (*dice.one_of(&["low", "high"])).to_owned()),
        params: Json::Null,
    }
}

fn moment(dice: &mut Dice) -> DateTime<Utc> {
    // From the last days of September to the first of December: two month boundaries, and the
    // hours around midnight, where a day is told from the next.
    let start = Utc.with_ymd_and_hms(2026, 9, 27, 0, 0, 0).unwrap();
    let seconds = i64::try_from(dice.next() % (66 * 24 * 3600)).unwrap();
    let edge = [0, 1, 23 * 3600 + 3599, 3600, 12 * 3600];
    if dice.below(4) == 0 {
        start
            + Duration::days(i64::try_from(dice.below(66)).unwrap())
            + Duration::seconds(edge[dice.below(edge.len())])
    } else {
        start + Duration::seconds(seconds)
    }
}

/// Writes a random ledger live, a row at a time.
async fn random_ledger(conn: &mut Conn, pool: &Pool, dice: &mut Dice, rows: usize) {
    let mut turns: Vec<(Id, usize)> = Vec::new();
    for _ in 0..rows {
        // A turn that already has rows gets another now and then: a turn made many requests.
        let turn = if !turns.is_empty() && dice.below(3) == 0 {
            turns[dice.below(turns.len())].0
        } else {
            let turn = new_id();
            turns.push((turn, 0));
            turn
        };
        let place = attribution(pool, dice, turn);
        let input = i64::try_from(dice.below(5000)).unwrap();
        let cached = input / 4;
        let output = i64::try_from(dice.below(900)).unwrap();
        let tokens = Tokens {
            input,
            cached_input: cached,
            cache_write: input / 8,
            output,
            reasoning: output / 3,
            total: input + output,
        };
        let model = *dice.one_of(&["gpt-6-sol", "openai/gpt-6-mini", "claude-opus-5"]);
        // A third of the rows had no rate; of the rest some were estimated by the catalogue.
        let (rate, source, credits) = match dice.below(3) {
            0 => (None, None, None),
            1 => (
                Some(json!({ "input_per_mtok": "2" })),
                Some(ledger::rate_source::CATALOGUE),
                Some(format!("{}.{:06}", dice.below(3), dice.below(1_000_000))),
            ),
            _ => (
                Some(json!({ "input_per_mtok": "3" })),
                Some(ledger::rate_source::RATE_CARD),
                Some(format!("{}.{:06}", dice.below(3), dice.below(1_000_000))),
            ),
        };
        record(
            conn,
            &NewEvent {
                id: new_id(),
                at: moment(dice),
                origin: ledger::origin::FORWARDER,
                scope: ledger::scope::REQUEST,
                counted: dice.below(5) != 0,
                attribution: &place,
                model,
                // A third of the rows ran at the speed `fast`, a third at `flex`, and the rest at the ordinary one.
                tier: *dice.one_of(&[None, Some("fast"), Some("flex")]),
                tokens,
                context_tokens: Some(input),
                request_ref: None,
                rate: rate.as_ref(),
                rate_source: source,
                credits: credits.as_deref(),
            },
        )
        .await
        .unwrap();
        // Now and then Orch asked a model for a summary of a topic.
        if dice.below(10) == 0 {
            let (org, project, topic) = *dice.one_of(&pool.topics);
            record_summary(
                conn,
                &NewSummary {
                    id: new_id(),
                    at: moment(dice),
                    attribution: &SummaryAttribution {
                        org_id: org,
                        project_id: project,
                        topic_id: topic,
                        thread_id: None,
                        provider_id: *dice.one_of(&pool.providers),
                        entry_id: None,
                        user_id: Some(*dice.one_of(&pool.users)),
                    },
                    model: "gpt-6-mini",
                    tier: None,
                    tokens: Tokens {
                        input: 400,
                        cached_input: 0,
                        cache_write: 0,
                        output: 20,
                        reasoning: 0,
                        total: 420,
                    },
                    context_tokens: Some(400),
                    request_ref: None,
                    rate: None,
                    rate_source: None,
                    credits: None,
                },
            )
            .await
            .unwrap();
        }
    }
}

/// Both rollup tables as text, in a fixed order.
async fn both(conn: &mut Conn) -> (Vec<String>, Vec<String>) {
    let daily = sqlx::query_scalar("SELECT row_to_json(t)::text FROM usage_daily t ORDER BY 1")
        .fetch_all(&mut *conn)
        .await
        .unwrap();
    let monthly = sqlx::query_scalar("SELECT row_to_json(t)::text FROM usage_monthly t ORDER BY 1")
        .fetch_all(&mut *conn)
        .await
        .unwrap();
    (daily, monthly)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_rollups_kept_as_rows_arrive_are_what_a_rebuild_makes_of_any_ledger() {
    let (_db, db) = world().await;
    let mut conn = db.acquire().await.unwrap();
    let pool = Pool::new();
    for seed in [7_u64, 1234, 987_654_321, 42_424_242] {
        sqlx::query("TRUNCATE usage_events, usage_daily, usage_monthly")
            .execute(&mut *conn)
            .await
            .unwrap();
        let mut dice = Dice(seed);
        random_ledger(&mut conn, &pool, &mut dice, 220).await;
        let live = both(&mut conn).await;
        assert!(live.0.len() > 20, "a ledger of some size: {}", live.0.len());
        assert!(live.1.len() > 5);

        let mut tx = db.begin().await.unwrap();
        let rebuilt = rollup::rebuild(&mut tx, None).await.unwrap();
        tx.commit().await.unwrap();
        assert_eq!(rebuilt.daily, live.0.len() as u64);
        assert_eq!(rebuilt.monthly, live.1.len() as u64);
        let after = both(&mut conn).await;
        assert_eq!(live.0, after.0, "daily rows, seed {seed}");
        assert_eq!(live.1, after.1, "monthly rows, seed {seed}");

        // From a day in the middle of a month, and only from there on.
        let from = NaiveDate::from_ymd_opt(2026, 10, 14).unwrap();
        let mut tx = db.begin().await.unwrap();
        rollup::rebuild(&mut tx, Some(from)).await.unwrap();
        tx.commit().await.unwrap();
        let partial = both(&mut conn).await;
        assert_eq!(live.0, partial.0, "daily rows from a day, seed {seed}");
        assert_eq!(live.1, partial.1, "monthly rows from a day, seed {seed}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_topic_that_moved_has_its_earliest_rows_place_kept_live_as_a_rebuild_finds_it() {
    let (_db, db) = world().await;
    let mut conn = db.acquire().await.unwrap();
    let pool = Pool::moved();
    for seed in [5_u64, 77_777, 31_415_926] {
        sqlx::query("TRUNCATE usage_events, usage_daily, usage_monthly")
            .execute(&mut *conn)
            .await
            .unwrap();
        // The rows arrive out of the order of their times, so a row often names an earlier place than the one kept.
        random_ledger(&mut conn, &pool, &mut Dice(seed), 220).await;
        let live = both(&mut conn).await;
        let mut tx = db.begin().await.unwrap();
        rollup::rebuild(&mut tx, None).await.unwrap();
        tx.commit().await.unwrap();
        let after = both(&mut conn).await;
        assert_eq!(live.0, after.0, "daily rows, seed {seed}");
        assert_eq!(live.1, after.1, "monthly rows, seed {seed}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_month_is_the_sum_of_its_days() {
    let (_db, db) = world().await;
    let mut conn = db.acquire().await.unwrap();
    random_ledger(&mut conn, &Pool::new(), &mut Dice(99), 150).await;
    let (days, months): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT COALESCE(sum(total_tokens), 0)::bigint FROM usage_daily),
                (SELECT COALESCE(sum(total_tokens), 0)::bigint FROM usage_monthly)",
    )
    .fetch_one(&mut *conn)
    .await
    .unwrap();
    assert!(days > 0);
    assert_eq!(days, months);
    let different: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (
            SELECT date_trunc('month', day)::date AS month, topic_id, sum(credits) AS credits, sum(turns) AS turns
              FROM usage_daily GROUP BY 1, 2) d
          FULL JOIN (SELECT month, topic_id, sum(credits) AS credits, sum(turns) AS turns
                       FROM usage_monthly GROUP BY 1, 2) m USING (month, topic_id)
          WHERE d.credits IS DISTINCT FROM m.credits OR d.turns IS DISTINCT FROM m.turns",
    )
    .fetch_one(&mut *conn)
    .await
    .unwrap();
    assert_eq!(different, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rebuilding_rollups_restores_cache_writes_from_the_retained_ledger() {
    let (_db, db) = world().await;
    let mut conn = db.acquire().await.unwrap();
    // Different counted rows and nullable attribution keys exercise rebuilding real retained totals.
    random_ledger(&mut conn, &Pool::new(), &mut Dice(99), 80).await;
    let written: i64 =
        sqlx::query_scalar("SELECT sum(cache_write_tokens)::bigint FROM usage_daily")
            .fetch_one(&mut *conn)
            .await
            .unwrap();
    assert!(written > 0);
    let before = both(&mut conn).await;
    sqlx::raw_sql(
        "UPDATE usage_daily SET cache_write_tokens=0;
         UPDATE usage_monthly SET cache_write_tokens=0;",
    )
    .execute(&mut *conn)
    .await
    .unwrap();
    let mut tx = db.begin().await.unwrap();
    rollup::rebuild(&mut tx, None).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(before, both(&mut conn).await);
}

/// A counted row of a turn of a thread, by hand.
fn row<'a>(
    id: Id,
    at: DateTime<Utc>,
    place: &'a Attribution,
    tokens: Tokens,
    credits: Option<&'a str>,
    source: Option<&'a str>,
    counted: bool,
) -> NewEvent<'a> {
    NewEvent {
        id,
        at,
        origin: ledger::origin::FORWARDER,
        scope: ledger::scope::REQUEST,
        counted,
        attribution: place,
        model: "gpt-6-sol",
        tier: None,
        tokens,
        context_tokens: None,
        request_ref: None,
        rate: None,
        rate_source: source,
        credits,
    }
}

fn used(input: i64, output: i64) -> Tokens {
    Tokens {
        input,
        cached_input: 0,
        cache_write: 0,
        output,
        reasoning: 0,
        total: input + output,
    }
}

#[tokio::test]
async fn a_million_requests_in_a_thousand_threads_keep_ten_billion_tokens_and_cache_parts() {
    let (_fixture, db) = world().await;
    let mut conn = db.acquire().await.unwrap();
    let owner = new_id();
    let org = new_id();
    let project = new_id();
    let topic = new_id();
    orch_db::queries::identity::testing::insert_user(&mut conn, owner, "large-ledger")
        .await
        .unwrap();
    for (id, kind, parent, name) in [
        (org, "org", None, "Scale"),
        (project, "project", Some(org), "Project"),
        (topic, "topic", Some(project), "Topic"),
    ] {
        orch_db::queries::hierarchy::testing::insert_node(&mut conn, id, kind, parent, name, owner)
            .await
            .unwrap();
    }
    let provider = orch_db::queries::resources::access_fixtures::insert_resource(
        &mut conn,
        "provider",
        Some(owner),
        Some(org),
        "Ledger provider",
    )
    .await
    .unwrap();
    sqlx::query("INSERT INTO nodes(id,kind,parent_id,org_id,path,name,owner_id,created_by)
        SELECT md5('scale-thread-'||g.n::text)::uuid,'thread',$1,$2,ARRAY[$2,$3,$1,md5('scale-thread-'||g.n::text)::uuid],
          'Thread '||g.n::text,$4,$4 FROM generate_series(0,999) AS g(n)")
        .bind(topic).bind(org).bind(project).bind(owner).execute(&mut *conn).await.unwrap();
    sqlx::query("INSERT INTO threads(node_id,topic_id) SELECT id,$1 FROM nodes WHERE kind='thread' AND parent_id=$1")
        .bind(topic).execute(&mut *conn).await.unwrap();
    let now = Utc.with_ymd_and_hms(2026, 10, 28, 12, 0, 0).unwrap();
    // This fixture measures retained-ledger totals, rebuilds and upgrades at size.
    // Seed bounded ingestion transactions, retaining native commit stamps and
    // every row, rather than measuring one million-row write transaction.
    const REQUESTS: i64 = 1_000_000;
    const REQUESTS_PER_TRANSACTION: i64 = 1_000;
    for first in (0..REQUESTS).step_by(REQUESTS_PER_TRANSACTION as usize) {
        let mut tx = db.begin().await.unwrap();
        let written = sqlx::query("INSERT INTO usage_events(id,change_seq,at,origin,purpose,scope,counted,org_id,project_id,topic_id,thread_id,turn_id,
          provider_id,user_id,model,harness_kind,environment_kind,input_tokens,cached_input_tokens,cache_write_tokens,output_tokens,reasoning_tokens,total_tokens,credits,outcome)
        SELECT md5('scale-usage-'||g.n::text)::uuid,g.n+1,$1::timestamptz-(g.n%1440)*interval '1 minute','forwarder','turn','request',true,$2,$3,$4,
          md5('scale-thread-'||(CASE WHEN g.n<10000 THEN 0 ELSE 1+g.n%999 END)::text)::uuid,md5('scale-turn-'||g.n::text)::uuid,
          $5,$6,'scale-model','codex','connected',8000,2000,1000,2000,500,10000,0,'done' FROM generate_series($7::bigint,$8::bigint) AS g(n)")
            .bind(now).bind(org).bind(project).bind(topic).bind(provider).bind(owner)
            .bind(first).bind(first + REQUESTS_PER_TRANSACTION - 1)
            .execute(&mut *tx).await.unwrap();
        assert_eq!(written.rows_affected(), REQUESTS_PER_TRANSACTION as u64);
        let pending: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM usage_commit_rows WHERE xact=pg_current_xact_id()",
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        assert_eq!(pending, REQUESTS_PER_TRANSACTION);
        tx.commit().await.unwrap();
    }
    let stamped: i64 = sqlx::query_scalar("SELECT count(*) FROM usage_events WHERE change_seq > 0")
        .fetch_one(&mut *conn)
        .await
        .unwrap();
    assert_eq!(stamped, REQUESTS, "every native commit stamp is retained");
    let (threads,total,hottest):(i64,i64,i64)=sqlx::query_as("SELECT count(*)::bigint,sum(tokens)::bigint,max(tokens)::bigint FROM (SELECT thread_id,sum(total_tokens)::bigint AS tokens FROM usage_events GROUP BY thread_id) t")
        .fetch_one(&mut *conn).await.unwrap();
    assert_eq!(threads, 1000);
    assert_eq!(total, 10_000_000_000);
    assert_eq!(hottest, 100_000_000);
    let mut tx = db.begin().await.unwrap();
    let rebuilt = rollup::rebuild(&mut tx, None).await.unwrap();
    tx.commit().await.unwrap();
    assert!(rebuilt.daily <= 2000);
    assert_eq!(rebuilt.monthly, 1);
    let filter = Filter {
        provider: Some(provider),
        ..Default::default()
    };
    let cells = rollup::read(
        &mut conn,
        &Read {
            from: (now - Duration::days(2)).date_naive(),
            to: now.date_naive(),
            filter: &filter,
            bucket: Some(UsageBucket::Day),
            by: None,
            under: None,
        },
    )
    .await
    .unwrap();
    assert!(cells.len() <= 2);
    assert_eq!(
        cells
            .iter()
            .map(|cell| cell.figures.total_tokens)
            .sum::<i64>(),
        10_000_000_000
    );
    assert_eq!(
        cells
            .iter()
            .map(|cell| cell.figures.cache_write_tokens)
            .sum::<i64>(),
        1_000_000_000
    );
    assert_eq!(
        cells
            .iter()
            .map(|cell| cell.figures.cached_input_tokens)
            .sum::<i64>(),
        2_000_000_000
    );
    assert_eq!(
        cells
            .iter()
            .map(|cell| cell.figures.performance.requests)
            .sum::<i64>(),
        1_000_000
    );
    let before = both(&mut conn).await;
    let mut tx = db.begin().await.unwrap();
    rollup::rebuild(&mut tx, None).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        before,
        both(&mut conn).await,
        "rebuilding a retained billion-token history preserves every rollup"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_row_adds_its_tokens_and_credits_once_and_tokens_without_a_rate_are_counted_apart() {
    let (_db, db) = world().await;
    let mut conn = db.acquire().await.unwrap();
    let pool = Pool::new();
    let mut dice = Dice(5);
    let turn = new_id();
    let place = attribution(&pool, &mut dice, turn);
    let noon = Utc.with_ymd_and_hms(2026, 10, 5, 12, 0, 0).unwrap();
    let first = new_id();
    for _ in 0..2 {
        // Written again, it is the same row.
        record(
            &mut conn,
            &row(
                first,
                noon,
                &place,
                used(1000, 100),
                Some("0.002500"),
                Some("rate_card"),
                true,
            ),
        )
        .await
        .unwrap();
    }
    record(
        &mut conn,
        &row(
            new_id(),
            noon + Duration::hours(1),
            &place,
            used(2000, 0),
            Some("0.001000"),
            Some("catalogue"),
            true,
        ),
    )
    .await
    .unwrap();
    record(
        &mut conn,
        &row(
            new_id(),
            noon + Duration::hours(2),
            &place,
            used(500, 50),
            None,
            None,
            true,
        ),
    )
    .await
    .unwrap();
    // Trace: kept in the ledger, in no figure.
    record(
        &mut conn,
        &row(
            new_id(),
            noon,
            &place,
            used(9_000_000, 0),
            Some("99.000000"),
            Some("rate_card"),
            false,
        ),
    )
    .await
    .unwrap();

    let day = noon.date_naive();
    let filter = Filter {
        thread: Some(place.thread_id),
        ..Filter::default()
    };
    let cells = rollup::read(
        &mut conn,
        &Read {
            from: day,
            to: day,
            filter: &filter,
            bucket: None,
            by: None,
            under: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(cells.len(), 1);
    let figures = &cells[0].figures;
    assert_eq!(figures.turns, 1, "three requests of one turn are one turn");
    assert_eq!(figures.total_tokens, 1100 + 2000 + 550);
    assert_eq!(figures.input_tokens, 3500);
    assert_eq!(figures.credits.parse::<f64>().unwrap(), 0.0035);
    assert_eq!(figures.estimated_credits.parse::<f64>().unwrap(), 0.001);
    assert_eq!(
        figures.unrated_tokens, 550,
        "a row without a rate leaves its tokens out of the credits"
    );

    // One turn can cross midnight and change its model. Its requests remain two model groups,
    // but the span's turn count still agrees with distinct turn ids in the records.
    let mut later = row(
        new_id(),
        noon + Duration::days(1),
        &place,
        used(0, 0),
        None,
        None,
        true,
    );
    later.model = "another-model";
    record(&mut conn, &later).await.unwrap();
    let span = Read {
        from: day,
        to: day.succ_opt().unwrap(),
        filter: &filter,
        bucket: None,
        by: None,
        under: None,
    };
    assert_eq!(
        rollup::read(&mut conn, &span).await.unwrap()[0]
            .figures
            .turns,
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_span_read_by_the_hour_from_the_ledger_is_the_span_read_by_the_day_from_the_rollup() {
    let (_db, db) = world().await;
    let mut conn = db.acquire().await.unwrap();
    random_ledger(&mut conn, &Pool::new(), &mut Dice(31), 200).await;
    let (from, to) = (
        NaiveDate::from_ymd_opt(2026, 10, 1).unwrap(),
        NaiveDate::from_ymd_opt(2026, 10, 31).unwrap(),
    );
    let filter = Filter::default();
    let by_hour = rollup::read(
        &mut conn,
        &Read {
            from,
            to,
            filter: &filter,
            bucket: Some(UsageBucket::Hour),
            by: None,
            under: None,
        },
    )
    .await
    .unwrap();
    let by_day = rollup::read(
        &mut conn,
        &Read {
            from,
            to,
            filter: &filter,
            bucket: Some(UsageBucket::Day),
            by: None,
            under: None,
        },
    )
    .await
    .unwrap();
    let by_month = rollup::read(
        &mut conn,
        &Read {
            from,
            to,
            filter: &filter,
            bucket: Some(UsageBucket::Month),
            by: None,
            under: None,
        },
    )
    .await
    .unwrap();
    let total = |cells: &[rollup::Cell]| -> (i64, f64, i64) {
        cells.iter().fold((0, 0.0, 0), |sum, cell| {
            (
                sum.0 + cell.figures.total_tokens,
                sum.1 + cell.figures.credits.parse::<f64>().unwrap(),
                sum.2 + cell.figures.unrated_tokens,
            )
        })
    };
    let (hours, days, month) = (total(&by_hour), total(&by_day), total(&by_month));
    assert!(hours.0 > 0);
    assert_eq!(hours.0, days.0);
    assert_eq!(hours.2, days.2);
    assert!((hours.1 - days.1).abs() < 1e-6);
    assert_eq!(days.0, month.0);
    assert_eq!(by_month.len(), 1);
    assert_eq!(
        by_month[0].bucket.unwrap(),
        Utc.with_ymd_and_hms(2026, 10, 1, 0, 0, 0).unwrap()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_breakdown_by_a_dimension_adds_up_to_the_total_and_names_nobody_for_use_put_down_to_nobody()
 {
    let (_db, db) = world().await;
    let mut conn = db.acquire().await.unwrap();
    random_ledger(&mut conn, &Pool::new(), &mut Dice(77), 200).await;
    let (from, to) = (
        NaiveDate::from_ymd_opt(2026, 9, 1).unwrap(),
        NaiveDate::from_ymd_opt(2026, 12, 31).unwrap(),
    );
    let filter = Filter::default();
    let all = rollup::read(
        &mut conn,
        &Read {
            from,
            to,
            filter: &filter,
            bucket: None,
            by: None,
            under: None,
        },
    )
    .await
    .unwrap();
    let total = all[0].figures.total_tokens;
    for dimension in [
        UsageDimension::Person,
        UsageDimension::Model,
        UsageDimension::Provider,
        UsageDimension::Agent,
        UsageDimension::Environment,
        UsageDimension::Effort,
        UsageDimension::Tier,
        UsageDimension::Org,
        UsageDimension::Project,
        UsageDimension::Topic,
        UsageDimension::Thread,
    ] {
        let cells = rollup::read(
            &mut conn,
            &Read {
                from,
                to,
                filter: &filter,
                bucket: None,
                by: Some(dimension),
                under: None,
            },
        )
        .await
        .unwrap();
        let sum: i64 = cells.iter().map(|cell| cell.figures.total_tokens).sum();
        assert_eq!(sum, total, "{dimension:?}");
    }
    let people = rollup::read(
        &mut conn,
        &Read {
            from,
            to,
            filter: &filter,
            bucket: None,
            by: Some(UsageDimension::Person),
            under: None,
        },
    )
    .await
    .unwrap();
    assert!(
        people.iter().any(|cell| cell.key.is_none()),
        "some use was put down to nobody"
    );
}

/// A row of the ledger at a service tier.
fn at_tier<'a>(
    id: Id,
    at: DateTime<Utc>,
    place: &'a Attribution,
    tier: Option<&'a str>,
    tokens: i64,
) -> NewEvent<'a> {
    NewEvent {
        tier,
        ..row(id, at, place, used(tokens, 0), None, None, true)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn use_at_two_speeds_is_two_rows_in_both_rollups_and_the_figures_by_speed_are_the_ledgers() {
    let (_db, db) = world().await;
    let mut conn = db.acquire().await.unwrap();
    let place = attribution(&Pool::new(), &mut Dice(3), new_id());
    let noon = Utc.with_ymd_and_hms(2026, 10, 5, 12, 0, 0).unwrap();
    for (tier, tokens) in [
        (None, 100),
        (Some("fast"), 20),
        (Some("fast"), 5),
        (None, 1),
    ] {
        record(&mut conn, &at_tier(new_id(), noon, &place, tier, tokens))
            .await
            .unwrap();
    }
    let tiers: Vec<(Option<String>, i64)> =
        sqlx::query_as("SELECT tier, total_tokens FROM usage_daily ORDER BY tier NULLS FIRST")
            .fetch_all(&mut *conn)
            .await
            .unwrap();
    assert_eq!(
        tiers,
        [(None, 101), (Some("fast".to_owned()), 25)],
        "the ordinary speed and the fast one are told apart, each once"
    );
    let months: Vec<(Option<String>, i64)> =
        sqlx::query_as("SELECT tier, total_tokens FROM usage_monthly ORDER BY tier NULLS FIRST")
            .fetch_all(&mut *conn)
            .await
            .unwrap();
    assert_eq!(months, tiers, "a month is its days, speed by speed");

    // Read by the speed, the days give what the ledger gives.
    let day = noon.date_naive();
    let filter = Filter::default();
    let from_days = rollup::read(
        &mut conn,
        &Read {
            from: day,
            to: day,
            filter: &filter,
            bucket: None,
            by: Some(UsageDimension::Tier),
            under: None,
        },
    )
    .await
    .unwrap();
    let mut by_tier: Vec<(Option<String>, i64)> = from_days
        .iter()
        .map(|cell| (cell.key.clone(), cell.figures.total_tokens))
        .collect();
    by_tier.sort();
    assert_eq!(
        by_tier,
        [(None, 101), (Some("fast".to_owned()), 25)]
            .into_iter()
            .collect::<Vec<_>>()
    );
    let in_the_ledger: Vec<(Option<String>, i64)> = sqlx::query_as(
        "SELECT tier, sum(total_tokens)::bigint FROM usage_events WHERE counted GROUP BY tier ORDER BY tier NULLS FIRST",
    )
    .fetch_all(&mut *conn)
    .await
    .unwrap();
    assert_eq!(in_the_ledger, [(None, 101), (Some("fast".to_owned()), 25)]);

    // Made again from the ledger, the rollups keep the speed.
    let before = both(&mut conn).await;
    let mut tx = db.begin().await.unwrap();
    rollup::rebuild(&mut tx, None).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(before, both(&mut conn).await);
}

/// Mixed retained measurement envelopes, independent of provider identity. The ledger
/// still owns all consumption; only tier-specific grouping needs its reporting state.
async fn tier_reporting_world() -> (TestDb, Db, chrono::NaiveDate, Id) {
    let (test, db) = world().await;
    let mut conn = db.acquire().await.unwrap();
    let place = attribution(&Pool::new(), &mut Dice(3), new_id());
    let noon = Utc.with_ymd_and_hms(2026, 10, 5, 12, 0, 0).unwrap();
    let cases = [
        (None, 1, json!({})),
        (
            None,
            2,
            json!({"requested_service_tier":"default","reported_service_tier":{"state":"told","value":"default"}}),
        ),
        (
            None,
            4,
            json!({"requested_service_tier":"priority","reported_service_tier":{"state":"told","value":"standard"}}),
        ),
        (
            Some("priority"),
            8,
            json!({"requested_service_tier":"priority","reported_service_tier":{"state":"told","value":"priority"}}),
        ),
        (
            None,
            16,
            json!({"requested_service_tier":"auto","reported_service_tier":{"state":"empty"}}),
        ),
        (
            None,
            32,
            json!({"requested_service_tier":"custom-choice","reported_service_tier":{"state":"empty"}}),
        ),
        (
            None,
            64,
            json!({"requested_service_tier":"priority","reported_service_tier":{"state":"unsupported"}}),
        ),
        (
            None,
            128,
            json!({"requested_service_tier":"auto","reported_service_tier":{"state":"unread"}}),
        ),
        (None, 256, json!({"requested_service_tier":"priority"})),
    ];
    for (tier, tokens, states) in cases {
        let id = new_id();
        record(&mut conn, &at_tier(id, noon, &place, tier, tokens))
            .await
            .unwrap();
        // Existing immutable-envelope fixtures include states introduced after historical
        // rows were recorded; raw reporting metadata never changes token attribution.
        sqlx::query("UPDATE usage_events SET measurement_states=$2,outcome='done',speed_milli=1000,generation_ms=1000,streamed_output_tokens=1 WHERE id=$1")
            .bind(id).bind(states).execute(&mut *conn).await.unwrap();
    }
    drop(conn);
    let mut tx = db.begin().await.unwrap();
    rollup::rebuild(&mut tx, None).await.unwrap();
    tx.commit().await.unwrap();
    (test, db, noon.date_naive(), place.provider_id)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actual_unreported_tier_is_separate_from_historical_ordinary_and_unavailable() {
    let (_test, db, day, _) = tier_reporting_world().await;
    let mut conn = db.acquire().await.unwrap();
    let filter = Filter::default();
    let read = |bucket, by| Read {
        from: day,
        to: day,
        filter: &filter,
        bucket,
        by,
        under: None,
    };
    let total = rollup::read(&mut conn, &read(None, None)).await.unwrap();
    assert_eq!(
        total[0].figures.total_tokens, 511,
        "unavailable tier reporting never drops consumption totals"
    );
    for bucket in [None, Some(UsageBucket::Hour), Some(UsageBucket::Day)] {
        let rows = rollup::read(&mut conn, &read(bucket, Some(UsageDimension::Tier)))
            .await
            .unwrap();
        let mut got: Vec<_> = rows
            .iter()
            .map(|row| (row.key.clone(), row.figures.total_tokens))
            .collect();
        got.sort();
        assert_eq!(
            got,
            vec![(None, 7), (None, 48), (Some("priority".into()), 8)],
            "ordinary, actual-unreported and unavailable are distinct at every bucket granularity"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn raw_unread_and_unsupported_tier_facts_never_create_tier_facets_or_zero_cut_buckets() {
    let (_test, db) = world().await;
    let mut conn = db.acquire().await.unwrap();
    let place = attribution(&Pool::new(), &mut Dice(3), new_id());
    let noon = Utc.with_ymd_and_hms(2026, 10, 5, 12, 0, 0).unwrap();
    for (tier, tokens, states) in [
        (None, 1, json!({})),
        (
            Some("priority"),
            2,
            json!({"reported_service_tier":{"state":"told","value":"priority"}}),
        ),
        (
            Some("retained-old-tier"),
            4,
            json!({"reported_service_tier":{"state":"unread"}}),
        ),
        (
            Some("retained-old-tier"),
            8,
            json!({"wire_protocol":"unsupported-wire","reported_service_tier":{"state":"unsupported"}}),
        ),
        (None, 0, json!({"reported_service_tier":{"state":"unread"}})),
    ] {
        let id = new_id();
        record(&mut conn, &at_tier(id, noon, &place, tier, tokens))
            .await
            .unwrap();
        sqlx::query("UPDATE usage_events SET measurement_states=$2 WHERE id=$1")
            .bind(id)
            .bind(states)
            .execute(&mut *conn)
            .await
            .unwrap();
    }
    let day = noon.date_naive();
    let filter = Filter::default();
    for bucket in [None, Some(UsageBucket::Hour), Some(UsageBucket::Day)] {
        let rows = rollup::read(
            &mut conn,
            &Read {
                from: day,
                to: day,
                filter: &filter,
                bucket,
                by: Some(UsageDimension::Tier),
                under: None,
            },
        )
        .await
        .unwrap();
        let mut got: Vec<_> = rows
            .iter()
            .map(|row| (row.key.clone(), row.figures.total_tokens))
            .collect();
        got.sort();
        assert_eq!(got, [(None, 1), (Some("priority".to_owned()), 2)]);
    }
    let totals = rollup::read(
        &mut conn,
        &Read {
            from: day,
            to: day,
            filter: &filter,
            bucket: Some(UsageBucket::Hour),
            by: None,
            under: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        totals[0].figures.total_tokens, 15,
        "unavailable facets still retain consumption"
    );
    for (tier, expected) in [("retained-old-tier", 0), ("priority", 2)] {
        let filter = Filter {
            tier: Some(tier.to_owned()),
            ..Filter::default()
        };
        let selected = rollup::read(
            &mut conn,
            &Read {
                from: day,
                to: day,
                filter: &filter,
                bucket: None,
                by: None,
                under: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(
            selected
                .iter()
                .map(|row| row.figures.total_tokens)
                .sum::<i64>(),
            expected,
            "a named-tier drilldown uses the actual reporting capability too"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ordinary_tier_drilldown_never_selects_unreported_or_unsupported_requests() {
    let (_test, db, day, _) = tier_reporting_world().await;
    let mut conn = db.acquire().await.unwrap();
    let filter = Filter {
        tier: Some("none".into()),
        ..Filter::default()
    };
    let rows = rollup::read(
        &mut conn,
        &Read {
            from: day,
            to: day,
            filter: &filter,
            bucket: None,
            by: None,
            under: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        rows[0].figures.total_tokens, 7,
        "ordinary NULL drilldown follows actual/default or historical ordinary facts only"
    );
    let events = ledger::list(
        &mut conn,
        &ledger::Listing {
            from: Some(day.and_hms_opt(0, 0, 0).unwrap().and_utc()),
            until: Some(
                (day + Duration::days(1))
                    .and_hms_opt(0, 0, 0)
                    .unwrap()
                    .and_utc(),
            ),
            filter: &filter,
            counted: None,
            newest_first: false,
            after: None,
            limit: 20,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        events.iter().map(|row| row.total_tokens).sum::<i64>(),
        7,
        "the exact ledger drilldown and chart select the same records"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn model_and_provider_performance_keep_the_same_actual_tier_reporting_groups() {
    let (_test, db, day, provider) = tier_reporting_world().await;
    let mut conn = db.acquire().await.unwrap();
    let filter = Filter::default();
    let rows = rollup::comparison(&mut conn, day, day, &filter)
        .await
        .unwrap();
    let mut got: Vec<_> = rows
        .iter()
        .map(|row| (row.tier.clone(), row.performance.requests))
        .collect();
    got.sort();
    assert_eq!(
        got,
        vec![(None, 2), (None, 3), (Some("priority".into()), 1)],
        "unreported actual tiers cannot become the ordinary performance baseline; unsupported reporting has no tier comparison"
    );
    let rows = rollup::provider_comparisons(&mut conn, day, day, &[provider])
        .await
        .unwrap();
    let mut providers: Vec<_> = rows
        .iter()
        .map(|(id, row)| {
            assert_eq!(*id, provider);
            (row.tier.clone(), row.performance.requests)
        })
        .collect();
    providers.sort();
    assert_eq!(
        providers, got,
        "batched provider comparisons use the identical grouping state"
    );
}

#[tokio::test]
async fn exact_turn_memberships_compress_retries_and_survive_ledger_update_delete_and_rebuild() {
    let (_test, db) = world().await;
    let mut conn = db.acquire().await.unwrap();
    let pool = Pool::new();
    let mut dice = Dice(17);
    let turn = new_id();
    let place = attribution(&pool, &mut dice, turn);
    let at = Utc.with_ymd_and_hms(2026, 11, 5, 12, 0, 0).unwrap();
    let first = new_id();
    for number in 0..64 {
        let id = if number == 0 { first } else { new_id() };
        assert!(
            record(
                &mut conn,
                &row(id, at, &place, used(0, 0), None, None, false)
            )
            .await
            .unwrap()
        );
    }
    assert!(
        !record(
            &mut conn,
            &row(first, at, &place, used(0, 0), None, None, false)
        )
        .await
        .unwrap()
    );
    let membership: (i64, i64) = sqlx::query_as(
        "SELECT count(*),sum(members)::bigint FROM usage_turn_daily WHERE turn_id=$1",
    )
    .bind(turn)
    .fetch_one(&mut *conn)
    .await
    .unwrap();
    assert_eq!(
        membership,
        (1, 64),
        "unmetered repeated rows share one exact membership"
    );
    let filter = Filter {
        thread: Some(place.thread_id),
        ..Filter::default()
    };
    let read = Read {
        from: at.date_naive(),
        to: at.date_naive(),
        filter: &filter,
        bucket: None,
        by: None,
        under: None,
    };
    assert_eq!(
        rollup::read(&mut conn, &read).await.unwrap()[0]
            .figures
            .turns,
        1
    );
    sqlx::query("UPDATE usage_events SET measurement_states=$2,outcome='done' WHERE id=$1")
        .bind(first)
        .bind(
            json!({"requested_service_tier":"priority","reported_service_tier":{"state":"empty"}}),
        )
        .execute(&mut *conn)
        .await
        .unwrap();
    let membership: (i64, i64) = sqlx::query_as(
        "SELECT count(*),sum(members)::bigint FROM usage_turn_daily WHERE turn_id=$1",
    )
    .bind(turn)
    .fetch_one(&mut *conn)
    .await
    .unwrap();
    assert_eq!(
        membership,
        (2, 64),
        "moving a nullable tier/outcome key decrements its prior membership"
    );
    sqlx::query("DELETE FROM usage_events WHERE id=$1")
        .bind(first)
        .execute(&mut *conn)
        .await
        .unwrap();
    let membership: (i64, i64) = sqlx::query_as(
        "SELECT count(*),sum(members)::bigint FROM usage_turn_daily WHERE turn_id=$1",
    )
    .bind(turn)
    .fetch_one(&mut *conn)
    .await
    .unwrap();
    assert_eq!(membership, (1, 63));
    let before:Json=sqlx::query_scalar("SELECT jsonb_agg(body ORDER BY body::text) FROM(SELECT to_jsonb(d) body FROM usage_turn_daily d) source").fetch_one(&mut *conn).await.unwrap();
    drop(conn);
    let mut tx = db.begin().await.unwrap();
    rollup::rebuild(&mut tx, None).await.unwrap();
    tx.commit().await.unwrap();
    let mut conn = db.acquire().await.unwrap();
    let after:Json=sqlx::query_scalar("SELECT jsonb_agg(body ORDER BY body::text) FROM(SELECT to_jsonb(d) body FROM usage_turn_daily d) source").fetch_one(&mut *conn).await.unwrap();
    assert_eq!(after, before);
    sqlx::query("DELETE FROM usage_events WHERE turn_id=$1")
        .bind(turn)
        .execute(&mut *conn)
        .await
        .unwrap();
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM usage_turn_daily WHERE turn_id=$1")
        .bind(turn)
        .fetch_one(&mut *conn)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn membership_turn_reads_preserve_hour_day_span_and_model_identity_without_raw_ledger_access()
{
    let (_test, db) = world().await;
    let mut conn = db.acquire().await.unwrap();
    let pool = Pool::new();
    let mut dice = Dice(23);
    let turn = new_id();
    let place = attribution(&pool, &mut dice, turn);
    let at = Utc.with_ymd_and_hms(2026, 11, 5, 23, 0, 0).unwrap();
    for when in [
        at,
        at + Duration::minutes(10),
        at + Duration::hours(1),
        at + Duration::hours(2),
    ] {
        record(
            &mut conn,
            &row(new_id(), when, &place, used(0, 0), None, None, false),
        )
        .await
        .unwrap();
    }
    let mut later = row(
        new_id(),
        at + Duration::hours(2),
        &place,
        used(0, 0),
        None,
        None,
        false,
    );
    later.model = "changed-model";
    record(&mut conn, &later).await.unwrap();
    let filter = Filter {
        thread: Some(place.thread_id),
        ..Filter::default()
    };
    let mut read = Read {
        from: at.date_naive(),
        to: (at + Duration::days(1)).date_naive(),
        filter: &filter,
        bucket: None,
        by: None,
        under: None,
    };
    assert_eq!(
        rollup::read(&mut conn, &read).await.unwrap()[0]
            .figures
            .turns,
        1,
        "one turn stays one across UTC days and model choices"
    );
    read.bucket = Some(UsageBucket::Hour);
    let hours = rollup::read(&mut conn, &read).await.unwrap();
    assert_eq!(hours.iter().map(|cell| cell.figures.turns).sum::<i64>(), 3);
    read.bucket = Some(UsageBucket::Day);
    let days = rollup::read(&mut conn, &read).await.unwrap();
    assert_eq!(days.iter().map(|cell| cell.figures.turns).sum::<i64>(), 2);
    read.bucket = None;
    read.by = Some(UsageDimension::Model);
    let models = rollup::read(&mut conn, &read).await.unwrap();
    assert_eq!(models.iter().map(|cell| cell.figures.turns).sum::<i64>(), 2);
    // The ordinary day/span path needs only its real maintained projections.
    // Renaming the actual ledger makes an accidental raw turn scan fail immediately.
    drop(conn);
    let mut tx = db.begin().await.unwrap();
    sqlx::query("ALTER TABLE usage_events RENAME TO retained_usage_events")
        .execute(&mut *tx)
        .await
        .unwrap();
    let read = Read {
        from: at.date_naive(),
        to: (at + Duration::days(1)).date_naive(),
        filter: &filter,
        bucket: None,
        by: None,
        under: None,
    };
    assert_eq!(
        rollup::read(&mut tx, &read).await.unwrap()[0].figures.turns,
        1
    );
    tx.rollback().await.unwrap();
}

async fn same_status_credits(conn: &mut Conn, thread: Id, turn: Option<Id>) {
    let expected:ledger::ThreadCredits=sqlx::query_as(
        "WITH days AS (SELECT CASE WHEN sum(rated_rows)>0 THEN sum(credits) END AS credits,
          COALESCE(sum(estimated_credits),0) AS estimated_credits,COALESCE(sum(unrated_tokens),0)::bigint AS unrated_tokens FROM usage_daily WHERE thread_id=$1),
         turn AS (SELECT sum(credits) AS credits,COALESCE(sum(credits) FILTER(WHERE rate_source='catalogue'),0) AS estimated_credits,
          COALESCE(sum(total_tokens) FILTER(WHERE credits IS NULL),0)::bigint AS unrated_tokens FROM usage_events WHERE thread_id=$1 AND turn_id=$2 AND counted)
         SELECT days.credits::text,days.estimated_credits::text,days.unrated_tokens,turn.credits::text AS turn_credits,
          turn.estimated_credits::text AS turn_estimated_credits,turn.unrated_tokens AS turn_unrated_tokens FROM days,turn")
        .bind(thread).bind(turn).fetch_one(&mut *conn).await.unwrap();
    let actual = ledger::status_credits(conn, thread, turn).await.unwrap();
    for (actual, expected) in [
        (actual.credits, expected.credits),
        (
            Some(actual.estimated_credits),
            Some(expected.estimated_credits),
        ),
        (actual.turn_credits, expected.turn_credits),
        (
            Some(actual.turn_estimated_credits),
            Some(expected.turn_estimated_credits),
        ),
    ] {
        let same: bool = sqlx::query_scalar("SELECT $1::numeric IS NOT DISTINCT FROM $2::numeric")
            .bind(actual)
            .bind(expected)
            .fetch_one(&mut *conn)
            .await
            .unwrap();
        assert!(
            same,
            "known, unknown and exact numeric amounts stay the recorded ledger's own"
        );
    }
    assert_eq!(actual.unrated_tokens, expected.unrated_tokens);
    assert_eq!(actual.turn_unrated_tokens, expected.turn_unrated_tokens);
}

#[tokio::test]
async fn a_long_running_turns_repeated_cost_read_keeps_exact_amounts_without_replaying_its_requests()
 {
    let (_fixture, db) = world().await;
    let mut tx = db.begin().await.unwrap();
    let (thread, turn, other) = (new_id(), new_id(), new_id());
    let at = Utc.with_ymd_and_hms(2026, 11, 15, 12, 0, 0).unwrap();
    // Four thousand distinct instants share native hourly cells but cannot hide a ledger replay.
    sqlx::query("INSERT INTO usage_events(id,change_seq,at,origin,scope,counted,org_id,project_id,topic_id,thread_id,turn_id,provider_id,model,input_tokens,total_tokens,credits,rate_source)
      SELECT md5('thread-cost:'||g)::uuid,0,$1::timestamptz+g*interval '1 millisecond','forwarder','request',g%13<>0,$2,$3,$4,$5,$6,$7,'test-model',g%17,g%17,
        CASE WHEN g%4=0 THEN NULL ELSE g::numeric/100000000 END,CASE WHEN g%4=0 THEN NULL WHEN g%5=0 THEN 'catalogue' ELSE 'rate_card' END
      FROM generate_series(1,4000) g")
        .bind(at).bind(new_id()).bind(new_id()).bind(new_id()).bind(thread).bind(turn).bind(new_id()).execute(&mut *tx).await.unwrap();
    rollup::rebuild(&mut tx, None).await.unwrap();
    same_status_credits(&mut tx, thread, Some(turn)).await;
    same_status_credits(&mut tx, thread, None).await;
    let empty = new_id();
    let batch = ledger::status_credits_many(&mut tx, &[(thread, Some(turn)), (empty, None)])
        .await
        .unwrap();
    assert_eq!(
        batch[&thread],
        ledger::status_credits(&mut tx, thread, Some(turn))
            .await
            .unwrap()
    );
    assert_eq!(batch[&empty].credits, None);
    assert_eq!(batch[&empty].turn_credits, None);
    assert_eq!(batch[&empty].unrated_tokens, 0);
    let read_count = "SELECT COALESCE(sum(seq_tup_read+idx_tup_fetch),0)::bigint FROM pg_stat_xact_user_tables WHERE relid='usage_events'::regclass";
    let before: i64 = sqlx::query_scalar(read_count)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    for _ in 0..10 {
        ledger::status_credits(&mut tx, thread, Some(turn))
            .await
            .unwrap();
    }
    let after: i64 = sqlx::query_scalar(read_count)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(
        after, before,
        "a live status read must not replay old requests in its current turn"
    );
    sqlx::query("SAVEPOINT before_cost_correction")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("UPDATE usage_events SET credits=123.0000001,rate_source='catalogue',total_tokens=total_tokens+5 WHERE id=md5('thread-cost:1')::uuid").execute(&mut *tx).await.unwrap();
    sqlx::query("UPDATE usage_events SET counted=NOT counted WHERE id=md5('thread-cost:13')::uuid")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("UPDATE usage_events SET turn_id=$1 WHERE id=md5('thread-cost:2')::uuid")
        .bind(other)
        .execute(&mut *tx)
        .await
        .unwrap();
    same_status_credits(&mut tx, thread, Some(turn)).await;
    same_status_credits(&mut tx, thread, Some(other)).await;
    sqlx::query("DELETE FROM usage_events WHERE id=md5('thread-cost:3')::uuid")
        .execute(&mut *tx)
        .await
        .unwrap();
    same_status_credits(&mut tx, thread, Some(turn)).await;
    sqlx::query("ROLLBACK TO SAVEPOINT before_cost_correction")
        .execute(&mut *tx)
        .await
        .unwrap();
    same_status_credits(&mut tx, thread, Some(turn)).await;
    same_status_credits(&mut tx, thread, Some(other)).await;
    sqlx::query("TRUNCATE usage_events")
        .execute(&mut *tx)
        .await
        .unwrap();
    same_status_credits(&mut tx, thread, Some(turn)).await;
    sqlx::query("INSERT INTO usage_events(id,change_seq,at,origin,scope,counted,org_id,project_id,topic_id,thread_id,turn_id,provider_id,model,total_tokens) VALUES(md5('thread-cost:zero')::uuid,0,$1,'forwarder','request',true,$2,$3,$4,$5,$6,$7,'test-model',7)")
        .bind(at).bind(new_id()).bind(new_id()).bind(new_id()).bind(thread).bind(turn).bind(new_id()).execute(&mut *tx).await.unwrap();
    same_status_credits(&mut tx, thread, Some(turn)).await;
    sqlx::query("UPDATE usage_events SET credits=0,rate_source='provider' WHERE id=md5('thread-cost:zero')::uuid").execute(&mut *tx).await.unwrap();
    same_status_credits(&mut tx, thread, Some(turn)).await;
    tx.rollback().await.unwrap();
}
