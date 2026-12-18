//! Machine sources of environment, harness, provider and host reports before any effects.

use crate::{Conn, DbError};
use orch_link_contract::streams::Stream;
use orch_types::{Id, Json};

/// Whether a machine owns a stream without considering a particular report's identifiers.
pub async fn owns(conn: &mut Conn, machine: Id, stream: &Stream) -> Result<bool, DbError> {
    if !active(conn, machine, Some(stream)).await? {
        return Ok(false);
    }
    owns_stream(conn, machine, stream).await
}

/// [`owns`] for a check that writes nothing and that its caller makes again in the transaction that writes (a frame
/// being taken in, before its events are ordered): it is not admitted among the writers, so it never waits for them.
pub async fn owns_unadmitted(
    conn: &mut Conn,
    machine: Id,
    stream: &Stream,
) -> Result<bool, DbError> {
    if !active(conn, machine, None).await? {
        return Ok(false);
    }
    owns_stream(conn, machine, stream).await
}

/// Admits the transaction as a writer of the reports of `stream` (none: a writer that needs no admission), and says
/// whether the machine may still report.
///
/// Every report transaction pins the machine's row with a key-share lock, and a report that changes the machine's
/// identity, capabilities or policy upgrades that pin to an exclusive one (`orch_machine_revision`). Two writers
/// that hold the pin and both upgrade it wait for each other, so a source that writes the machine's own row or its
/// host's (the machine stream, the node stream) is admitted alone, once the writers before it have ended, and the
/// ones after it wait for it (commit 41e653512c, kept as an advisory lock since a2c82d04fa).
///
/// The other streams (a thread's segment, an environment, a provider, a harness) write their own rows and never
/// upgrade the machine's: they are admitted together, and each only waits for the report before it on its own stream
/// (the link hands a stream one delivery at a time; a reset or a storage gap on the same stream comes through the
/// same door).
async fn active(conn: &mut Conn, machine: Id, admit: Option<&Stream>) -> Result<bool, DbError> {
    // Serialize report writers without taking the row lock that native commands use to
    // fence policy changes. Hardware measurements can still commit beside those commands.
    if let Some(stream) = admit {
        let machine_wide = format!("machine.report:{machine}");
        match stream {
            Stream::Machine | Stream::Node => {
                crate::queries::chats::lock_named(conn, &machine_wide).await?;
            }
            _ => {
                crate::queries::chats::lock_named_shared(conn, &machine_wide).await?;
                crate::queries::chats::lock_named(conn, &format!("{machine_wide}:{stream}"))
                    .await?;
            }
        }
    }
    Ok(sqlx::query_scalar::<_, bool>(
        "SELECT status = 'active' AND deleted_at IS NULL FROM machines WHERE id = $1 FOR KEY SHARE",
    )
    .bind(machine)
    .fetch_optional(&mut *conn)
    .await?
    .unwrap_or(false))
}

async fn owns_stream(conn: &mut Conn, machine: Id, stream: &Stream) -> Result<bool, DbError> {
    match *stream {
        Stream::Machine => Ok(true),
        Stream::Session {
            thread_id,
            segment_id,
        } => super::machine_streams::owns_segment(conn, thread_id, segment_id, machine).await,
        Stream::Env { environment_id } => Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM environments WHERE id = $1 AND machine_id = $2)",
        )
        .bind(environment_id)
        .bind(machine)
        .fetch_one(conn)
        .await?),
        Stream::Provider { provider_id } => Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM providers WHERE id = $1
             AND key_machine_id = $2)",
        )
        .bind(provider_id)
        .bind(machine)
        .fetch_one(conn)
        .await?),
        Stream::Harness {
            provider_id,
            agent_id,
        } => Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM providers p JOIN agents a ON a.id = $2
             WHERE p.id = $1 AND (a.machine_id IS NULL OR a.machine_id = $3)
             AND (p.machine_id = $3 OR EXISTS(
               SELECT 1 FROM commands c WHERE c.machine_id = $3 AND c.kind = 'agent.start'
               AND c.body->>'provider_id' = $1::text AND c.body->>'agent_id' = $2::text
               AND c.state IN ('sent','accepted','succeeded')) OR EXISTS(
               SELECT 1 FROM harnesses h WHERE h.provider_id = $1 AND h.agent_id = $2
               AND h.machine_id = $3)))",
        )
        .bind(provider_id)
        .bind(agent_id)
        .bind(machine)
        .fetch_one(conn)
        .await?),
        Stream::Node => Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM hosts WHERE machine_id = $1)",
        )
        .bind(machine)
        .fetch_one(conn)
        .await?),
    }
}

/// Whether every report belongs to its source, including objects named inside a node stream.
pub async fn accepts(
    conn: &mut Conn,
    machine: Id,
    stream: &Stream,
    reports: &[(&str, &Json)],
) -> Result<bool, DbError> {
    check(conn, machine, stream, reports, true).await
}

/// [`accepts`] for a check that writes nothing and that its caller makes again in the transaction that writes (a
/// frame being taken in, a transient report): it is not admitted among the writers, so it never waits for them.
pub async fn accepts_unadmitted(
    conn: &mut Conn,
    machine: Id,
    stream: &Stream,
    reports: &[(&str, &Json)],
) -> Result<bool, DbError> {
    check(conn, machine, stream, reports, false).await
}

async fn check(
    conn: &mut Conn,
    machine: Id,
    stream: &Stream,
    reports: &[(&str, &Json)],
    admitted: bool,
) -> Result<bool, DbError> {
    // A move successor can report before it owns the environment, but revocation/deletion
    // is final for this batch and must not fall through to that narrow move exception.
    // A load-only batch updates the host at its sample time and advances the node cursor.
    // It never upgrades the machine pin. Batches that can also change machine facts
    // still take the writer lock before pinning the machine.
    let host_load = matches!(stream, Stream::Node)
        && !reports.is_empty()
        && reports.iter().all(|(kind, _)| *kind == "node.load");
    if !active(conn, machine, (admitted && !host_load).then_some(stream)).await? {
        return Ok(false);
    }
    let owns = owns_stream(conn, machine, stream).await?;
    let mut accepted = owns;
    // The turns of this session found to be its own, each asked of the database once: a batch's events
    // are mostly one turn's, and each of them asked again in its transaction (C-turns).
    let mut turns_found: Vec<Id> = Vec::new();
    for (kind, body) in reports.iter().copied() {
        if let Stream::Provider { provider_id } = *stream
            && matches!(kind, "lease.usage" | "lease.denied")
        {
            let Some(lease) = id(body, "lease_id") else {
                return Ok(false);
            };
            // A public call has its own native command in place of a turn lease. Its original
            // machine may deliver the usage after the response ends or the provider moves.
            let relay_model = match kind {
                "lease.usage" => body.get("model").and_then(Json::as_str),
                _ => None,
            };
            if !sqlx::query_scalar::<_, bool>(
                "SELECT ($3 AND EXISTS(SELECT 1 FROM leases WHERE id=$1 AND provider_id=$2))
                 OR EXISTS(SELECT 1 FROM provider_relay_calls r JOIN commands c ON c.id=r.id
                     WHERE r.id=$1 AND r.provider_id=$2 AND r.machine_id=$4 AND r.model_name=$5
                     AND c.machine_id=r.machine_id AND c.kind='provider.relay' AND c.body=r.command_body)",
            )
            .bind(lease)
            .bind(provider_id)
            .bind(owns)
            .bind(machine)
            .bind(relay_model)
            .fetch_one(&mut *conn)
            .await?
            {
                return Ok(false);
            }
            accepted = true;
            continue;
        }
        if !owns {
            if let Stream::Env { environment_id } = *stream
                && requested_move_report(conn, machine, environment_id, kind, body).await?
            {
                accepted = true;
                continue;
            }
            return Ok(false);
        }
        match *stream {
            Stream::Session {
                thread_id,
                segment_id,
            } if body.get("turn_id").is_some_and(|value| !value.is_null()) => {
                let Some(turn) = id(body, "turn_id") else {
                    return Ok(false);
                };
                if turns_found.contains(&turn) {
                    continue;
                }
                if !sqlx::query_scalar::<_, bool>(
                    "SELECT EXISTS(SELECT 1 FROM turns WHERE id = $1 AND thread_id = $2 AND segment_id = $3)",
                ).bind(turn).bind(thread_id).bind(segment_id).fetch_one(&mut *conn).await? {
                    return Ok(false);
                }
                turns_found.push(turn);
            }
            Stream::Env { environment_id } if kind == "browser.state" => {
                let Some(browser) = id(body, "browser_id") else {
                    return Ok(false);
                };
                if !sqlx::query_scalar::<_, bool>(
                    "SELECT EXISTS(SELECT 1 FROM browser_sessions WHERE id = $1 AND environment_id = $2)",
                ).bind(browser).bind(environment_id).fetch_one(&mut *conn).await? {
                    return Ok(false);
                }
            }
            Stream::Env { environment_id } if kind == "pty.exited" => {
                let Some(terminal) = id(body, "terminal_id") else {
                    return Ok(false);
                };
                if !sqlx::query_scalar::<_, bool>(
                    "SELECT EXISTS(SELECT 1 FROM terminal_sessions WHERE id = $1 AND environment_id = $2)",
                ).bind(terminal).bind(environment_id).fetch_one(&mut *conn).await? {
                    return Ok(false);
                }
            }
            Stream::Node if matches!(kind, "node.runtime" | "node.network" | "node.hook") => {
                let Some(runtime) = id(body, "runtime_id") else {
                    continue;
                };
                if !owns_runtime(conn, machine, runtime).await? {
                    return Ok(false);
                }
            }
            Stream::Node if kind == "job.progress" => {
                let Some(job) = id(body, "job_id") else {
                    continue;
                };
                if !owns_host_job(conn, machine, job).await? {
                    return Ok(false);
                }
            }
            Stream::Env { environment_id } if kind == "job.progress" => {
                let Some(job) = id(body, "job_id") else {
                    continue;
                };
                if !sqlx::query_scalar::<_, bool>(
                    "SELECT EXISTS(SELECT 1 FROM jobs j WHERE j.id=$1 AND (j.environment_id=$2 OR
                      (j.kind='measurement' AND j.plan->'subject'->>'environment_id'=$2::text AND EXISTS(
                        SELECT 1 FROM commands c WHERE c.id::text=j.plan->'active_command'->>'id'
                        AND c.machine_id=$3 AND c.state IN ('sent','accepted','succeeded')
                        AND c.body->>'environment_id'=$2::text AND c.body->'work'->>'job_id'=$1::text))))",
                )
                .bind(job)
                .bind(environment_id)
                .bind(machine)
                .fetch_one(&mut *conn)
                .await?
                {
                    return Ok(false);
                }
            }
            _ => {}
        }
    }
    Ok(accepted)
}

fn id(body: &Json, key: &str) -> Option<Id> {
    body.get(key)?.as_str()?.parse().ok()
}

/// Whether `machine` is the unit that enrolled for the environment's current runtime while the
/// environment's own row does not name it yet. What such a unit reports is held until the row names
/// it: it is not another machine's report, and nothing is refused or counted for it.
pub async fn awaits_attachment(
    conn: &mut Conn,
    machine: Id,
    environment: Id,
) -> Result<bool, DbError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM runtimes r JOIN environments e ON e.id = r.environment_id
         WHERE r.environment_id = $1 AND r.machine_id = $2 AND r.successor_of IS NULL
         AND r.state IN ('creating','running') AND e.machine_id IS DISTINCT FROM $2)",
    )
    .bind(environment)
    .bind(machine)
    .fetch_one(conn)
    .await?)
}

/// Whether the machine is the registered node of this runtime's host.
pub async fn owns_runtime(conn: &mut Conn, machine: Id, runtime: Id) -> Result<bool, DbError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM runtimes r JOIN hosts h ON h.id = r.host_id
         WHERE r.id = $1 AND h.machine_id = $2)",
    )
    .bind(runtime)
    .bind(machine)
    .fetch_one(conn)
    .await?)
}

/// Whether the job's selected runtime and host belong to this node.
pub async fn owns_host_job(conn: &mut Conn, machine: Id, job: Id) -> Result<bool, DbError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM jobs j JOIN runtimes r ON r.id::text = j.plan->>'runtime'
         JOIN hosts h ON h.id = r.host_id WHERE j.id = $1 AND h.machine_id = $2
         AND (j.plan->>'host' IS NULL OR j.plan->>'host' = h.id::text)) OR EXISTS(
         SELECT 1 FROM jobs j JOIN commands c ON c.id::text=j.plan->'active_command'->>'id'
         WHERE j.id=$1 AND c.machine_id=$2 AND c.state IN ('sent','accepted','succeeded')
         AND (c.body->'work'->>'job_id'=$1::text OR c.body->>'job_id'=$1::text))",
    )
    .bind(job)
    .bind(machine)
    .fetch_one(conn)
    .await?)
}

/// A standalone file report names the exact current native command; machine presence alone is insufficient.
pub async fn owns_command_job(
    conn: &mut Conn,
    machine: Id,
    job: Id,
    command: Id,
) -> Result<bool, DbError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM jobs j JOIN commands c ON c.id=$3
        WHERE j.id=$1 AND c.machine_id=$2 AND c.state IN ('sent','accepted','succeeded')
        AND j.plan#>>'{active_command,id}'=$3::uuid::text
        AND j.plan#>>'{active_command,machine}'=$2::uuid::text
        AND (c.body#>>'{work,job_id}'=$1::uuid::text OR c.body->>'job_id'=$1::uuid::text))",
    )
    .bind(job)
    .bind(machine)
    .bind(command)
    .fetch_one(conn)
    .await?)
}

/// The active move whose enrolled successor this machine runs, before it takes over.
pub async fn move_candidate(
    conn: &mut Conn,
    machine: Id,
    environment: Id,
) -> Result<Option<Id>, DbError> {
    Ok(sqlx::query_scalar(
        "SELECT j.id FROM jobs j JOIN environments e ON e.id = j.environment_id
         JOIN runtimes r ON r.id::text = j.plan->>'runtime'
         JOIN runtimes old ON old.id = r.successor_of AND old.environment_id = e.id
         WHERE j.environment_id = $1 AND j.kind = 'environment_move' AND j.state = 'running'
         AND old.successor_of IS NULL AND old.state NOT IN ('retired','removed')
         AND r.environment_id = e.id AND r.machine_id = $2
         AND r.state IN ('creating','running') LIMIT 1",
    )
    .bind(environment)
    .bind(machine)
    .fetch_optional(conn)
    .await?)
}

async fn requested_move_report(
    conn: &mut Conn,
    machine: Id,
    environment: Id,
    kind: &str,
    body: &Json,
) -> Result<bool, DbError> {
    let Some(job) = move_candidate(conn, machine, environment).await? else {
        return Ok(false);
    };
    let commands: &[&str] = match kind {
        "env.facts" | "env.status" => &["env.attach"],
        "job.progress" if id(body, "job_id") == Some(job) => &["fs.snapshot", "fs.materialize"],
        _ => return Ok(false),
    };
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM commands WHERE machine_id = $1 AND kind = ANY($2)
         AND body->>'environment_id' = $3::text AND state IN ('sent','accepted','succeeded')
         AND (kind = 'env.attach' OR body->>'job_id' = $4::text))",
    )
    .bind(machine)
    .bind(commands)
    .bind(environment)
    .bind(job)
    .fetch_one(conn)
    .await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queries::resources;
    use orch_testkit::{clock, database::TestDb};
    use orch_types::new_id;
    use serde_json::json;

    #[tokio::test]
    async fn host_load_can_be_recorded_while_the_machine_is_reporting_its_facts() {
        let test = TestDb::fresh().await;
        let mut conn = test.pool.acquire().await.unwrap();
        let machine = resources::testing::insert_machine(&mut conn, "host", "connected")
            .await
            .unwrap();
        let host = new_id();
        sqlx::query("INSERT INTO hosts(id,machine_id,name) VALUES($1,$2,'Host')")
            .bind(host)
            .bind(machine)
            .execute(&mut *conn)
            .await
            .unwrap();
        let mut facts = test.pool.begin().await.unwrap();
        assert!(
            accepts(
                &mut facts,
                machine,
                &Stream::Machine,
                &[("machine.facts", &json!({"hostname":"Host"}))]
            )
            .await
            .unwrap()
        );
        let mut load = test.pool.begin().await.unwrap();
        let sample = json!({"running": 1});
        let batch = [("node.load", &sample)];
        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            assert!(
                accepts(&mut load, machine, &Stream::Node, &batch)
                    .await
                    .unwrap()
            );
            resources::hosting::record_node_load(&mut load, host, &sample, clock::start())
                .await
                .unwrap();
            load.commit().await.unwrap();
        })
        .await
        .expect("the machine facts transaction can still be open");
        let recorded: Json = sqlx::query_scalar("SELECT load FROM hosts WHERE id=$1")
            .bind(host)
            .fetch_one(&mut *conn)
            .await
            .unwrap();
        assert_eq!(recorded, sample);
        facts.rollback().await.unwrap();
    }

    /// A report transaction of a machine's source: its backend, and the reports it asked admission for.
    struct Writer {
        tx: sqlx::Transaction<'static, sqlx::Postgres>,
        pid: i32,
    }

    impl Writer {
        async fn begin(test: &TestDb) -> Self {
            let mut tx = test.pool.begin().await.unwrap();
            let pid = sqlx::query_scalar("SELECT pg_backend_pid()")
                .fetch_one(&mut *tx)
                .await
                .unwrap();
            Self { tx, pid }
        }
    }

    /// Whether `waiter` waits, right now, for a lock that `holder` holds.
    async fn waits_for(conn: &mut Conn, waiter: i32, holder: i32) -> bool {
        sqlx::query_scalar("SELECT pg_blocking_pids($1) @> ARRAY[$2]::integer[]")
            .bind(waiter)
            .bind(holder)
            .fetch_one(conn)
            .await
            .unwrap()
    }

    fn session() -> Stream {
        Stream::Session {
            thread_id: new_id(),
            segment_id: new_id(),
        }
    }

    #[tokio::test]
    async fn the_reports_of_different_streams_of_one_machine_are_admitted_together() {
        let test = TestDb::fresh().await;
        let mut conn = test.pool.acquire().await.unwrap();
        let machine = resources::testing::insert_machine(&mut conn, "host", "connected")
            .await
            .unwrap();
        // The fixture's pool holds four connections: three reports of a machine are in flight at a time (the case of
        // fifty threads reporting at once is the link's, in the API).
        let streams = [
            vec![session(), session(), session()],
            vec![
                session(),
                Stream::Env {
                    environment_id: new_id(),
                },
                Stream::Provider {
                    provider_id: new_id(),
                },
            ],
            vec![
                Stream::Harness {
                    provider_id: new_id(),
                    agent_id: new_id(),
                },
                session(),
                Stream::Env {
                    environment_id: new_id(),
                },
            ],
        ];
        for group in streams {
            let mut held = Vec::new();
            for stream in group {
                let mut writer = Writer::begin(&test).await;
                // Whether each source is the machine's own does not matter here; the admission comes first.
                tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    accepts(&mut writer.tx, machine, &stream, &[]),
                )
                .await
                .expect("a report of another stream must not wait for the ones in flight")
                .unwrap();
                held.push(writer);
            }
            for writer in held {
                writer.tx.rollback().await.unwrap();
            }
        }
    }

    #[tokio::test]
    async fn the_reports_of_one_stream_are_admitted_one_at_a_time() {
        let test = TestDb::fresh().await;
        let mut conn = test.pool.acquire().await.unwrap();
        let machine = resources::testing::insert_machine(&mut conn, "host", "connected")
            .await
            .unwrap();
        let stream = session();
        let mut first = Writer::begin(&test).await;
        let mut second = Writer::begin(&test).await;
        let (waiter, holder) = (second.pid, first.pid);
        accepts(&mut first.tx, machine, &stream, &[]).await.unwrap();
        let mut admission = Box::pin(accepts(&mut second.tx, machine, &stream, &[]));
        let observed = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while !waits_for(&mut conn, waiter, holder).await {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        });
        tokio::select! {
            result = &mut admission => panic!("a second report of the stream was admitted before the first ended: {result:?}"),
            result = observed => result.expect("the second report of the stream must wait for the first"),
        }
        first.tx.commit().await.unwrap();
        admission.await.unwrap();
    }

    #[tokio::test]
    async fn a_source_of_the_machines_own_rows_and_the_other_sources_wait_for_each_other() {
        let test = TestDb::fresh().await;
        let mut conn = test.pool.acquire().await.unwrap();
        let machine = resources::testing::insert_machine(&mut conn, "host", "connected")
            .await
            .unwrap();
        let body = json!({});
        let node = [("node.runtime", &body)];
        for (alone, others) in [(Stream::Machine, session()), (Stream::Node, session())] {
            for alone_first in [true, false] {
                let mut first = Writer::begin(&test).await;
                let mut second = Writer::begin(&test).await;
                let (first_stream, second_stream) = if alone_first {
                    (&alone, &others)
                } else {
                    (&others, &alone)
                };
                let (waiter, holder) = (second.pid, first.pid);
                accepts(&mut first.tx, machine, first_stream, &node)
                    .await
                    .unwrap();
                let mut admission =
                    Box::pin(accepts(&mut second.tx, machine, second_stream, &node));
                let observed = tokio::time::timeout(std::time::Duration::from_secs(10), async {
                    while !waits_for(&mut conn, waiter, holder).await {
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                });
                tokio::select! {
                    result = &mut admission => panic!("{second_stream} was admitted beside {first_stream}: {result:?}"),
                    result = observed => result.unwrap_or_else(|_| panic!("{second_stream} must wait for {first_stream}")),
                }
                first.tx.rollback().await.unwrap();
                admission.await.unwrap();
                second.tx.rollback().await.unwrap();
            }
        }
    }

    #[tokio::test]
    async fn a_check_made_beside_the_writers_never_waits_for_them() {
        let test = TestDb::fresh().await;
        let mut conn = test.pool.acquire().await.unwrap();
        let machine = resources::testing::insert_machine(&mut conn, "host", "connected")
            .await
            .unwrap();
        let mut writer = Writer::begin(&test).await;
        accepts(&mut writer.tx, machine, &Stream::Machine, &[])
            .await
            .unwrap();
        // The machine's own rows are being written by a report that holds the machine alone: a frame being taken in
        // is still checked at once, and so is a transient report.
        let stream = session();
        let within = std::time::Duration::from_secs(5);
        tokio::time::timeout(within, owns_unadmitted(&mut conn, machine, &stream))
            .await
            .expect("the source of a frame is checked without waiting for the writers")
            .unwrap();
        tokio::time::timeout(within, accepts_unadmitted(&mut conn, machine, &stream, &[]))
            .await
            .expect("a report is checked without waiting for the writers")
            .unwrap();
        writer.tx.rollback().await.unwrap();
    }

    #[tokio::test]
    async fn concurrent_streams_finish_their_reports_without_upgrading_shared_machine_locks() {
        let test = TestDb::fresh().await;
        let mut conn = test.pool.acquire().await.unwrap();
        let machine = resources::testing::insert_machine(&mut conn, "host", "connected")
            .await
            .unwrap();
        let host = new_id();
        sqlx::query("INSERT INTO hosts(id,machine_id,name) VALUES($1,$2,'Host')")
            .bind(host)
            .bind(machine)
            .execute(&mut *conn)
            .await
            .unwrap();
        let mut first = test.pool.begin().await.unwrap();
        let mut second = test.pool.begin().await.unwrap();
        let first_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut *first)
            .await
            .unwrap();
        let second_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut *second)
            .await
            .unwrap();
        let facts = json!({"hostname":"Host"});
        let reports = [("machine.facts", &facts)];
        assert!(
            accepts(&mut first, machine, &Stream::Machine, &reports)
                .await
                .unwrap()
        );
        // Commands and sessions only need a key-share lock for their machine reference.
        let referenced: Id =
            sqlx::query_scalar("SELECT id FROM machines WHERE id=$1 FOR KEY SHARE NOWAIT")
                .bind(machine)
                .fetch_one(&mut *conn)
                .await
                .unwrap();
        assert_eq!(referenced, machine);
        let mut admission = Box::pin(accepts(&mut second, machine, &Stream::Node, &[]));
        // The existing database concurrency cases allow ten seconds for scheduling, and poll at
        // ten milliseconds. The exact blocker proves serialization; elapsed time proves nothing.
        let observed = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let blocked: bool =
                    sqlx::query_scalar("SELECT pg_blocking_pids($1) @> ARRAY[$2]::integer[]")
                        .bind(second_pid)
                        .bind(first_pid)
                        .fetch_one(&mut *conn)
                        .await
                        .unwrap();
                if blocked {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        });
        tokio::select! {
            result = &mut admission => panic!("a second writer was admitted before the first report committed: {result:?}"),
            result = observed => result.expect("the second report must wait on the first machine writer"),
        }
        resources::set_machine_facts(
            &mut first,
            machine,
            &facts,
            (None, None),
            0.25,
            clock::start(),
        )
        .await
        .unwrap();
        first.commit().await.unwrap();
        assert!(admission.await.unwrap());
        resources::mounts::record_sizes(&mut second, host, &json!([]))
            .await
            .unwrap();
        second.commit().await.unwrap();
        assert_eq!(
            resources::machine(&mut conn, machine)
                .await
                .unwrap()
                .unwrap()
                .facts["hostname"],
            "Host"
        );
    }

    #[tokio::test]
    async fn a_machine_report_keeps_the_mount_sizes_reported_by_its_host() {
        let test = TestDb::fresh().await;
        let mut conn = test.pool.acquire().await.unwrap();
        let machine = resources::testing::insert_machine(&mut conn, "host", "connected")
            .await
            .unwrap();
        let host = new_id();
        sqlx::query("INSERT INTO hosts(id,machine_id,name) VALUES($1,$2,'Host')")
            .bind(host)
            .bind(machine)
            .execute(&mut *conn)
            .await
            .unwrap();
        let sizes = json!([{"mount_id":new_id(),"kind":"path","source":"/srv/work","bytes":123}]);
        resources::mounts::record_sizes(&mut conn, host, &sizes)
            .await
            .unwrap();
        resources::set_machine_facts(
            &mut conn,
            machine,
            &json!({"hostname":"Host"}),
            (None, None),
            0.25,
            clock::start(),
        )
        .await
        .unwrap();
        let snapshot = resources::mounts::on_machine(&mut conn, machine)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(snapshot.sizes, sizes);
        assert_eq!(
            resources::machine(&mut conn, machine)
                .await
                .unwrap()
                .unwrap()
                .facts,
            json!({"hostname":"Host"})
        );
    }

    #[tokio::test]
    async fn an_active_source_can_report_while_offline_but_revocation_and_deletion_end_its_admission()
     {
        let test = TestDb::fresh().await;
        let mut conn = test.pool.acquire().await.unwrap();
        let machine = resources::testing::insert_machine(&mut conn, "source", "connected")
            .await
            .unwrap();
        // These are source checks; the receiving link separately decodes the event's complete body.
        let facts = json!({});
        let reports = [("machine.facts", &facts)];
        assert!(owns(&mut conn, machine, &Stream::Machine).await.unwrap());
        assert!(
            accepts(&mut conn, machine, &Stream::Machine, &reports)
                .await
                .unwrap()
        );
        assert!(
            !resources::machine(&mut conn, machine)
                .await
                .unwrap()
                .unwrap()
                .online,
            "a queued report's authority does not depend on a transient online mark"
        );
        assert!(
            resources::revoke_machine(&mut conn, machine, clock::start())
                .await
                .unwrap()
        );
        assert!(!owns(&mut conn, machine, &Stream::Machine).await.unwrap());
        assert!(
            !accepts(&mut conn, machine, &Stream::Machine, &reports)
                .await
                .unwrap()
        );
        assert!(
            !accepts(
                &mut conn,
                machine,
                &Stream::Env {
                    environment_id: new_id()
                },
                &[("env.facts", &facts)]
            )
            .await
            .unwrap(),
            "an inactive source is refused before any move-successor exception is considered"
        );

        let removed = resources::testing::insert_machine(&mut conn, "removed-source", "connected")
            .await
            .unwrap();
        sqlx::query("UPDATE machines SET deleted_at=$2 WHERE id=$1")
            .bind(removed)
            .bind(clock::start())
            .execute(&mut *conn)
            .await
            .unwrap();
        assert!(!owns(&mut conn, removed, &Stream::Machine).await.unwrap());
        assert!(
            !accepts(&mut conn, removed, &Stream::Machine, &reports)
                .await
                .unwrap()
        );
        assert!(
            !accepts(&mut conn, new_id(), &Stream::Machine, &reports)
                .await
                .unwrap()
        );
    }
}
