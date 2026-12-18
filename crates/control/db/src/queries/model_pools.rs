//! The model pool a thread is bound to, and the member that served each of its turns.
use crate::{Conn, DbError};
use orch_types::Id;

/// Binds a thread to a model pool, replacing the pool it had.
pub async fn bind(conn: &mut Conn, thread: Id, pool: Id) -> Result<(), DbError> {
    sqlx::query(
        "INSERT INTO thread_model_pools (thread_id, pool_id) VALUES ($1, $2)
         ON CONFLICT (thread_id) DO UPDATE SET pool_id = EXCLUDED.pool_id, bound_at = now()",
    )
    .bind(thread)
    .bind(pool)
    .execute(conn)
    .await?;
    Ok(())
}

/// Lets a thread go of its pool: it is bound to a model again. Whether it had one.
pub async fn unbind(conn: &mut Conn, thread: Id) -> Result<bool, DbError> {
    let gone = sqlx::query("DELETE FROM thread_model_pools WHERE thread_id = $1")
        .bind(thread)
        .execute(conn)
        .await?;
    Ok(gone.rows_affected() > 0)
}

/// The pool a thread is bound to, with its name and the policy it is written with.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct ThreadPool {
    pub pool_id: Id,
    pub name: String,
    pub policy: Option<String>,
}

const POLICY: &str = "definition->'policy'->>'type'";

/// The pool a thread is bound to, while it lives.
pub async fn of_thread(conn: &mut Conn, thread: Id) -> Result<Option<ThreadPool>, DbError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT p.id AS pool_id, p.name, p.{POLICY} AS policy FROM thread_model_pools t JOIN pools p ON p.id = t.pool_id
          WHERE t.thread_id = $1 AND p.deleted_at IS NULL"
    )))
    .bind(thread)
    .fetch_optional(conn)
    .await?)
}

/// How many threads are bound to a pool.
pub async fn threads_of(conn: &mut Conn, pool: Id) -> Result<i64, DbError> {
    Ok(sqlx::query_scalar(
        "SELECT count(*) FROM thread_model_pools t JOIN nodes n ON n.id = t.thread_id
          WHERE t.pool_id = $1 AND n.deleted_at IS NULL",
    )
    .bind(pool)
    .fetch_one(conn)
    .await?)
}

/// The member that served a turn.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct TurnPool {
    pub pool_id: Id,
    pub pool_name: String,
    pub policy: Option<String>,
    pub provider_id: Id,
    pub model: String,
    pub choice_id: Option<Id>,
}

/// Records the member a turn runs on, with the pool as it is named now.
pub async fn record_turn(conn: &mut Conn, turn: Id, served: &TurnPool) -> Result<(), DbError> {
    sqlx::query(
        "INSERT INTO turn_model_pools (turn_id, pool_id, pool_name, policy, provider_id, model, choice_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT (turn_id) DO NOTHING",
    )
    .bind(turn)
    .bind(served.pool_id)
    .bind(&served.pool_name)
    .bind(&served.policy)
    .bind(served.provider_id)
    .bind(&served.model)
    .bind(served.choice_id)
    .execute(conn)
    .await?;
    Ok(())
}

/// The member that served each of the turns, for those that were served through a pool.
pub async fn of_turns(conn: &mut Conn, turns: &[Id]) -> Result<Vec<(Id, TurnPool)>, DbError> {
    #[derive(sqlx::FromRow)]
    struct Row {
        turn_id: Id,
        #[sqlx(flatten)]
        pool: TurnPool,
    }
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT turn_id, pool_id, pool_name, policy, provider_id, model, choice_id
           FROM turn_model_pools WHERE turn_id = ANY($1)",
    )
    .bind(turns)
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| (row.turn_id, row.pool))
        .collect())
}
