//! A page's first screen, planned on a connection before the connection serves.
//!
//! A first screen sends the same statements for every person: about two hundred, many of them large, which PostgreSQL
//! took longer to plan than to run. A connection that plans each statement once ([`crate::pool::Warm::plan_once`])
//! makes that plan at the statement's first run and keeps it; [`plan`] makes it before then, so that no request after
//! the server starts waits for a plan. Each statement is prepared as its read sends it (the same text and parameter
//! types, under the name the connection's statement cache gives it, so that the read finds it ready) and planned
//! without being run. The service names its first screens' statements ([`crate::pool::Db::warm`]).

use crate::pool::Conn;
use sqlx::SqlSafeStr as _;
use std::collections::HashMap;

/// Statements as a first screen sends them: each one's parameter types, as PostgreSQL names them, and its text.
pub type Statements = &'static [(&'static [&'static str], &'static str)];

/// Prepares and plans `statements` on `conn`, once: the session remembers it, so a later call returns at once. Only
/// on a session that plans each statement once (`plan_cache_mode = force_generic_plan`): elsewhere a plan made now
/// would not be kept. A statement that does not prepare (a type the database does not have, a table it no longer has)
/// is left for its first run. How many were planned.
pub(crate) async fn plan(conn: &mut Conn, statements: Statements) -> usize {
    use sqlx::Executor as _;
    let state: Result<(Option<String>, String), sqlx::Error> = sqlx::query_as(
        "SELECT current_setting('orch.first_screens_planned', true), current_setting('plan_cache_mode')",
    )
    .persistent(false)
    .fetch_one(&mut *conn)
    .await;
    let Ok((planned, mode)) = state else {
        return 0;
    };
    if planned.is_some_and(|said| !said.is_empty()) || mode != "force_generic_plan" {
        return 0;
    }
    let mut names: Vec<&str> = statements
        .iter()
        .flat_map(|(types, _)| types.iter().copied())
        .collect();
    names.sort_unstable();
    names.dedup();
    let found: Result<Vec<(String, Option<i64>)>, sqlx::Error> =
        sqlx::query_as("SELECT name, to_regtype(name)::oid::int8 FROM unnest($1::text[]) AS name")
            .bind(&names)
            .persistent(false)
            .fetch_all(&mut *conn)
            .await;
    let Ok(found) = found else {
        return 0;
    };
    let oids: HashMap<String, u32> = found
        .into_iter()
        .filter_map(|(name, oid)| Some((name, u32::try_from(oid?).ok()?)))
        .collect();
    let mut prepared = Vec::new();
    for (types, sql) in statements {
        let Some(types) = types
            .iter()
            .map(|name| {
                oids.get(*name).map(|oid| {
                    sqlx::postgres::PgTypeInfo::with_oid(sqlx::postgres::types::Oid(*oid))
                })
            })
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        if (&mut *conn)
            .prepare_with((*sql).into_sql_str(), &types)
            .await
            .is_ok()
        {
            prepared.push(*sql);
        }
    }
    let count = plan_kept(conn, &prepared).await;
    let _ = sqlx::query("SELECT set_config('orch.first_screens_planned', 'on', false)")
        .persistent(false)
        .execute(&mut *conn)
        .await;
    count
}

/// Has PostgreSQL make the plans of the statements `sqls` that `conn` keeps prepared, and keep them, without running
/// them: on a session that plans each statement once (`force_generic_plan`), `EXPLAIN EXECUTE` of a prepared
/// statement makes its one plan, which does not depend on the values given (NULL for each), and leaves it with the
/// statement for its next run. The names are looked up once for all of them. How many it planned; a statement this
/// connection has not prepared is left alone.
pub(crate) async fn plan_kept(conn: &mut Conn, sqls: &[&str]) -> usize {
    if sqls.is_empty() {
        return 0;
    }
    let prepared: Result<Vec<(String, i32)>, sqlx::Error> = sqlx::query_as(
        "SELECT name, cardinality(parameter_types) FROM pg_prepared_statements
          WHERE NOT from_sql AND statement = ANY($1)",
    )
    .bind(sqls)
    .persistent(false)
    .fetch_all(&mut *conn)
    .await;
    let Ok(prepared) = prepared else {
        return 0;
    };
    let mut planned = 0;
    for (name, parameters) in prepared {
        // Only the names the statement cache gives (`sqlx_s_` and a number) are written into the statement below.
        let cached = name
            .strip_prefix("sqlx_s_")
            .is_some_and(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()));
        if !cached {
            continue;
        }
        let values = match usize::try_from(parameters).unwrap_or(0) {
            0 => String::new(),
            count => format!("({})", vec!["NULL"; count].join(",")),
        };
        if sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "EXPLAIN (COSTS OFF) EXECUTE {name}{values}"
        )))
        .execute(&mut *conn)
        .await
        .is_ok()
        {
            planned += 1;
        }
    }
    planned
}

#[cfg(test)]
mod tests {
    use super::*;
    use orch_testkit::database::TestDb;

    /// Two statements as reads would send them: one on a table, with parameters, and one without any.
    static LISTED: Statements = &[
        (
            &["uuid", "timestamp with time zone"],
            "SELECT id, username FROM users WHERE id = $1 AND created_at <= $2",
        ),
        (&[], "SELECT count(*) FROM users WHERE status = 'active'"),
    ];

    #[tokio::test]
    async fn a_connection_that_plans_once_has_the_listed_statements_planned_once_and_kept() {
        let test = TestDb::fresh().await;
        let mut conn = test.pool.acquire().await.unwrap();
        assert_eq!(
            plan(&mut conn, LISTED).await,
            0,
            "a session that chooses its plans keeps none made now"
        );
        sqlx::query("SET plan_cache_mode = force_generic_plan")
            .execute(&mut *conn)
            .await
            .unwrap();
        assert_eq!(
            plan(&mut conn, LISTED).await,
            LISTED.len(),
            "every listed statement planned"
        );
        let kept: Vec<(Vec<String>, i64, i64)> = sqlx::query_as(
            "SELECT parameter_types::text[], generic_plans, custom_plans FROM pg_prepared_statements
              WHERE NOT from_sql AND statement = ANY($1) ORDER BY statement DESC",
        )
        .bind(LISTED.iter().map(|(_, sql)| *sql).collect::<Vec<_>>())
        .persistent(false)
        .fetch_all(&mut *conn)
        .await
        .unwrap();
        assert_eq!(
            kept,
            vec![
                (
                    vec!["uuid".to_owned(), "timestamp with time zone".to_owned()],
                    1,
                    0
                ),
                (vec![], 1, 0)
            ],
            "each prepared with its types and planned once, nothing planned for values"
        );
        // The read finds its statement ready: it runs on the plan kept, and plans nothing.
        let found: Option<(orch_types::Id, String)> = sqlx::query_as(LISTED[0].1)
            .bind(orch_types::new_id())
            .bind(chrono::Utc::now())
            .fetch_optional(&mut *conn)
            .await
            .unwrap();
        assert!(found.is_none());
        let runs: (i64, i64) = sqlx::query_as(
            "SELECT generic_plans, custom_plans FROM pg_prepared_statements WHERE statement = $1",
        )
        .bind(LISTED[0].1)
        .persistent(false)
        .fetch_one(&mut *conn)
        .await
        .unwrap();
        assert_eq!(runs, (2, 0), "the read ran on the kept plan");
        assert_eq!(
            plan(&mut conn, LISTED).await,
            0,
            "a connection is planned once"
        );
    }
}
