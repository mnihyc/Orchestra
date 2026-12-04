//! Frozen source choices, explicit work observations and recorded file-state associations.

use crate::{Conn, DbError};
use orch_types::{Hash, Id, Json, Seq};

/// Replaces safe source facts and their private frozen choice under the thread's row lock.
pub async fn set_source(
    conn: &mut Conn,
    thread: Id,
    source: &Json,
    seq: Seq,
) -> Result<(), DbError> {
    sqlx::query(
        "UPDATE threads SET source = $2, seq_state = GREATEST(seq_state, $3) WHERE node_id = $1",
    )
    .bind(thread)
    .bind(source)
    .bind(seq)
    .execute(conn)
    .await?;
    Ok(())
}

/// Lock the source-bearing threads of one activation in deterministic thread order.
/// The Engine still decides which accepted source may receive the candidate generation.
pub async fn lock_creator_generation_threads(
    conn: &mut Conn,
    environment: Id,
) -> Result<Vec<Id>, DbError> {
    Ok(sqlx::query_scalar(
        "SELECT node_id FROM threads WHERE environment_id=$1 AND source ? 'creator_environment_generation' ORDER BY node_id FOR UPDATE",
    )
    .bind(environment)
    .fetch_all(conn)
    .await?)
}

/// Stamp only the accepted creator's generation under its existing thread row lock.
/// The caller supplies the generation proven by the owning activation's actual candidate.
pub async fn set_creator_environment_generation(
    conn: &mut Conn,
    thread: Id,
    generation: i32,
) -> Result<(), DbError> {
    sqlx::query("UPDATE threads SET source=jsonb_set(source,'{creator_environment_generation}',$2) WHERE node_id=$1")
        .bind(thread)
        .bind(serde_json::json!(generation))
        .execute(conn)
        .await?;
    Ok(())
}

/// The current stored token grant for a file job, without storing its credential hash in the job.
pub async fn job_token(
    conn: &mut Conn,
    token: Id,
    user: Id,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<Option<super::identity::ApiTokenRow>, DbError> {
    Ok(sqlx::query_as(
        "SELECT id, user_id, scopes, operation_scope, node_id, expires_at
        FROM api_tokens WHERE id = $1 AND user_id = $2
        AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > $3) FOR SHARE",
    )
    .bind(token)
    .bind(user)
    .bind(now)
    .fetch_optional(conn)
    .await?)
}

/// Only the most recent completed main answer supplies link suggestions; they are never accepted automatically.
pub async fn last_agent_message(conn: &mut Conn, thread: Id) -> Result<Option<Json>, DbError> {
    Ok(sqlx::query_scalar(
        "SELECT payload FROM items WHERE thread_id = $1 AND kind = 'agent_message'
        AND status = 'completed' AND stream = 'main' ORDER BY seq_created DESC, id DESC LIMIT 1",
    )
    .bind(thread)
    .fetch_optional(conn)
    .await?)
}

/// The same completed-main source for a page, retaining explicit absence for each actual thread.
pub async fn last_agent_messages(
    conn: &mut Conn,
    threads: &[Id],
) -> Result<std::collections::BTreeMap<Id, Option<Json>>, DbError> {
    if threads.is_empty() {
        return Ok(std::collections::BTreeMap::new());
    }
    let rows:Vec<(Id,Option<Json>)>=sqlx::query_as("SELECT t.node_id,i.payload FROM threads t LEFT JOIN LATERAL (SELECT payload FROM items WHERE thread_id=t.node_id AND kind='agent_message' AND status='completed' AND stream='main' ORDER BY seq_created DESC,id DESC LIMIT 1) i ON true WHERE t.node_id=ANY($1)")
        .bind(threads).fetch_all(conn).await?;
    Ok(rows.into_iter().collect())
}

/// One declared attention projection, on the fixed `th` alias, shared by tree and finder reads.
pub const ATTENTION_SQL: &str = "CASE WHEN th.node_id IS NOT NULL THEN jsonb_build_object(
    'uncommitted', th.work_observed -> 'uncommitted', 'unpushed', th.work_observed -> 'unpushed',
    'as_of', th.work_observed -> 'as_of',
    'stale', COALESCE((th.work_observed ->> 'stale')::boolean, false) OR
        (th.work_observed IS NOT NULL AND COALESCE((SELECT e.status <> 'running' OR e.deleted_at IS NOT NULL
            OR m.id IS NULL OR NOT m.online OR m.status <> 'active' OR m.deleted_at IS NOT NULL
            FROM environments e LEFT JOIN machines m ON m.id = e.machine_id WHERE e.id = th.environment_id), true)),
    'reason', CASE WHEN th.work_observed IS NOT NULL AND COALESCE((SELECT e.status <> 'running' OR e.deleted_at IS NOT NULL
            OR m.id IS NULL OR NOT m.online OR m.status <> 'active' OR m.deleted_at IS NOT NULL
            FROM environments e LEFT JOIN machines m ON m.id = e.machine_id WHERE e.id = th.environment_id), true)
        THEN to_jsonb('source_offline'::text) ELSE th.work_observed -> 'reason' END,
    'failed', COALESCE((SELECT CASE WHEN last_turn.state = 'failed' THEN
        NOT COALESCE((SELECT max(i.seq_created) FROM thread_inputs i WHERE i.thread_id=th.node_id AND i.seq_created>0)
            > COALESCE(NULLIF(last_turn.completed_seq,0),last_turn.seq_updated),false)
        AND NOT COALESCE((SELECT max(i.created_at) FROM thread_inputs i WHERE i.thread_id=th.node_id AND i.seq_created=0)
            > last_turn.completed_at,false) ELSE false END
        FROM turns last_turn WHERE last_turn.thread_id = th.node_id ORDER BY last_turn.ordinal DESC LIMIT 1), false)) END";

/// Work flags are read together for only the authorized thread ids; no Git is invoked.
pub async fn attentions(conn: &mut Conn, threads: &[Id]) -> Result<Vec<(Id, Json)>, DbError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT th.node_id, {ATTENTION_SQL} FROM threads th WHERE th.node_id = ANY($1)"
    )))
    .bind(threads)
    .fetch_all(conn)
    .await?)
}

/// Current execution, queue, completion and read facts for one authorized thread.
#[derive(Debug, Clone, Default, sqlx::FromRow)]
pub struct ThreadDisplayFacts {
    /// The execution facts' thread sequence.
    pub seq: Seq,
    /// This reader's active-history position.
    pub read_seq: Seq,
    /// The thread's identity.
    pub id: Id,
    /// Its execution state.
    pub state: String,
    /// Its safe blocked reason.
    pub blocked_reason: Option<String>,
    /// The stable blocked-state detail used to recognize automatic recovery.
    pub blocked_detail: Option<String>,
    /// A binding or runtime job retains its existing lock precedence.
    pub recovery_has_lock: bool,
    /// The joined agent recovery's current state.
    pub recovery_state: Option<String>,
    /// The attempt within the recorded step.
    pub recovery_attempt: i64,
    /// When automatic handling may run again.
    pub recovery_due_at: Option<chrono::DateTime<chrono::Utc>>,
    /// The recorded rule identifier.
    pub recovery_rule_id: Option<String>,
    /// The action type, without candidate parameters.
    pub recovery_step_type: Option<String>,
    /// The recorded step's attempt denominator.
    pub recovery_step_times: Option<i64>,
    /// Retained effects require a continuation.
    pub recovery_continuing: bool,
    /// The stable failure code, never the vendor message.
    pub recovery_failure_kind: Option<String>,
    /// The stable refusal or access reason.
    pub recovery_failure_reason: Option<String>,
    /// The recorded stop reason, before recognized-code projection.
    pub recovery_stop_reason: Option<String>,
    /// The repeat guard's recorded occurrences.
    pub recovery_count: Option<i64>,
    /// The repeat guard's recorded window.
    pub recovery_window_secs: Option<i64>,
    /// Whether the thread or an ancestor is archived.
    pub archived: bool,
    /// Unanswered requests that have not expired.
    pub approvals: i64,
    /// A native question or elicitation asks for an answer.
    pub waiting_for_answer: bool,
    /// Messages waiting to start, excluding personal holds.
    pub queued_inputs: i64,
    /// Messages held until Resume.
    pub held_inputs: i64,
    /// Messages waiting for a person's decision or recovery.
    pub waiting_inputs: i64,
    /// The persistent queue hold, including a hold before the next message arrives.
    pub queue_held: bool,
    /// The last turn failed with no later accepted input.
    pub failed: bool,
    /// A completed turn is ahead of this reader's read position.
    pub unread_completion: bool,
    /// The latest successful turn's completion time.
    pub finished_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(sqlx::FromRow)]
struct OpeningDisplay {
    #[sqlx(flatten)]
    display: ThreadDisplayFacts,
    active_continuation_id: Id,
    current_segment_id: Option<Id>,
    quiet_background: bool,
    pending_inputs: i64,
    held_pending_inputs: i64,
    harness_approvals: i64,
    answer_link_text: Option<String>,
    stopping: Option<sqlx::types::Json<super::threads::StoppingRow>>,
}

/// Whether the addressed thread's status already ruled out every source of background
/// work at this continuation and segment in the same read-only snapshot.
pub fn background_known_empty(conn: &Conn, thread: &super::threads::ThreadRow) -> bool {
    super::read_facts::with_opening(conn, |facts| {
        facts.quiet_background
            == Some((
                thread.node_id,
                thread.active_continuation_id,
                thread.current_segment_id,
            ))
    }) == Some(true)
}

/// Reads all icon facts in one statement for an already authorized batch, never one query per row.
pub async fn thread_display_facts(
    conn: &mut Conn,
    threads: &[Id],
    reader: Option<Id>,
    at: orch_types::Time,
) -> Result<Vec<ThreadDisplayFacts>, DbError> {
    if threads.is_empty() {
        return Ok(Vec::new());
    }
    if let [id] = threads
        && let Some(row) = super::read_facts::with_snapshot(conn, |facts| {
            let (person, clock, row) = facts.display.as_ref()?;
            (row.id == *id && *person == reader && *clock == at).then(|| row.clone())
        })
        .flatten()
    {
        return Ok(vec![row]);
    }
    // The opening already read this thread in its read-only snapshot. For a thread
    // that is not blocked, the status cannot depend on any recovery job.
    let opening_state = match threads {
        [id] => super::read_facts::with_opening(conn, |facts| {
            facts
                .thread
                .as_ref()
                .filter(|row| row.node_id == *id)
                .map(|row| {
                    (
                        row.state != "blocked",
                        facts
                            .history_sources
                            .get(&(*id, row.active_continuation_id))
                            .copied(),
                    )
                })
        })
        .flatten(),
        _ => None,
    };
    let history = opening_state.and_then(|(_, history)| history);
    let no_recovery = matches!(threads, [id] if super::threads::no_call_recovery(conn, *id));
    let recovery_join = if no_recovery {
        "CROSS JOIN (SELECT NULL::text state, NULL::jsonb action, NULL::timestamptz due_at,
            NULL::jsonb rule, NULL::jsonb context, NULL::jsonb failure) call_recovery"
    } else {
        "LEFT JOIN model_call_recovery call_recovery ON call_recovery.node_id=th.node_id
            AND call_recovery.purpose='agent' AND call_recovery.call_key=th.node_id
            AND call_recovery.state NOT IN ('completed','dismissed')"
    };
    let recovery_lock = if no_recovery || opening_state.is_some_and(|(unblocked, _)| unblocked) {
        "false".to_owned()
    } else {
        "CASE WHEN th.state='blocked' AND th.blocked_reason='error' AND th.blocked_detail='call_recovery'
           AND call_recovery.state IN ('scheduled','running','stopped','waiting')
           THEN EXISTS(SELECT 1 FROM jobs j WHERE __RECOVERY_HOLD__) ELSE false END"
            .replace("__RECOVERY_HOLD__", &super::jobs::changes::thread_hold_predicate("th.node_id"))
    };
    // Only the addressed thread's read-only snapshot also needs native activity.
    // Lists still read display alone. Both projections count the same active inputs
    // in one scan, but delivering inputs count only towards the display.
    let (activity_columns, input_counts, answer_join) = if opening_state.is_some() {
        (
            format!(
                r#", th.active_continuation_id, th.current_segment_id, inputs.pending_inputs, inputs.held_pending_inputs,
            NOT COALESCE(inputs.held_background,false)
            AND NOT EXISTS (SELECT 1 FROM items i WHERE i.thread_id=th.node_id AND i.kind='tool_call'
                AND i.payload @? '$.background_tasks.*.task.state ? (@ == "running")')
            AND NOT EXISTS (SELECT 1 FROM items i WHERE i.thread_id=th.node_id AND i.segment_id=th.current_segment_id
                AND i.kind='tool_call' AND i.payload @? '$.background_tasks.*.task.state ? (@ == "lost")') AS quiet_background,
            pending.harness_approvals,
            (SELECT to_jsonb(st) FROM ({} WHERE s.thread_id=th.node_id) st) stopping,
            CASE WHEN strpos(answer.words,'http') > 0 THEN answer.words END answer_link_text"#,
                super::threads::STOPPING_SELECT
            ),
            ", count(*) FILTER (WHERE i.state='pending') pending_inputs,
            count(*) FILTER (WHERE i.state='pending' AND i.queue_held) held_pending_inputs,
            bool_or(i.state='pending' AND i.state_detail='background_stopped') held_background",
            super::threads::ACTIVITY_ANSWER_JOIN,
        )
    } else {
        (String::new(), "", "")
    };
    let (turn_columns, turn_join) = if history.is_some_and(|facts| !facts.has_turns) {
        (
            "false failed, false unread_completion, NULL::timestamptz finished_at",
            "",
        )
    } else {
        ("CASE WHEN last_turn.state='failed' THEN
            NOT COALESCE((SELECT max(i.seq_created) FROM thread_inputs i WHERE i.thread_id=th.node_id AND i.seq_created>0)
              > COALESCE(NULLIF(last_turn.completed_seq,0),last_turn.seq_updated),false)
            AND NOT COALESCE((SELECT max(i.created_at) FROM thread_inputs i WHERE i.thread_id=th.node_id AND i.seq_created=0)
              > last_turn.completed_at,false) ELSE false END failed,
          COALESCE($2::uuid IS NOT NULL AND completed.completed_seq>COALESCE(r.last_read_seq,0),false) unread_completion,
          completed.completed_at finished_at", "LEFT JOIN LATERAL (SELECT t.state,t.completed_seq,t.seq_updated,t.completed_at FROM turns t
           WHERE t.thread_id=th.node_id ORDER BY t.ordinal DESC LIMIT 1) last_turn ON true
         LEFT JOIN LATERAL (SELECT t.completed_seq,t.completed_at FROM turns t
           WHERE t.thread_id=th.node_id AND t.continuation_id=th.active_continuation_id AND t.state='completed'
           ORDER BY t.ordinal DESC LIMIT 1) completed ON true")
    };
    let inputs_join = if history.is_some_and(|facts| !facts.has_open_inputs) {
        "CROSS JOIN (SELECT 0::bigint queued_inputs, 0::bigint held_inputs, 0::bigint waiting_inputs,
            0::bigint pending_inputs, 0::bigint held_pending_inputs, false held_background) inputs"
    } else {
        "CROSS JOIN LATERAL (SELECT
           count(*) FILTER(WHERE NOT i.queue_held AND COALESCE(i.state_detail,'') NOT IN
             ('model_use_required','attachments','second_step_required','owner_lacks_access') AND NOT starts_with(COALESCE(i.state_detail,''),'native_action.')) queued_inputs,
           count(*) FILTER(WHERE i.queue_held) held_inputs,
           count(*) FILTER(WHERE NOT i.queue_held AND (i.state_detail IN
             ('model_use_required','attachments','second_step_required','owner_lacks_access') OR starts_with(i.state_detail,'native_action.'))) waiting_inputs __INPUT_COUNTS__
          FROM thread_inputs i WHERE i.thread_id=th.node_id AND i.continuation_id=th.active_continuation_id
            AND i.state IN ('pending','delivering')) inputs"
    };
    // The activity count includes every pending harness review, even when its
    // expiration or continuation keeps it out of the displayed status.
    let visible_approval = "(a.expires_at IS NULL OR a.expires_at>$3)
        AND (a.turn_id IS NULL OR EXISTS (SELECT 1 FROM turns t
            WHERE t.id=a.turn_id AND t.continuation_id=th.active_continuation_id))";
    let pending_approvals = if opening_state.is_some() {
        format!("SELECT count(*) FILTER (WHERE visible) approvals,
                bool_or(request->>'request_kind' IN ('user_input','mcp_elicitation')) FILTER (WHERE visible) waiting_for_answer,
                count(*) FILTER (WHERE kind='harness') harness_approvals
            FROM (SELECT a.kind,a.request,{visible_approval} AS visible
                FROM approvals a WHERE a.thread_id=th.node_id AND a.state='pending' OFFSET 0) reviews")
    } else {
        format!("SELECT count(*) approvals,
                bool_or(a.request->>'request_kind' IN ('user_input','mcp_elicitation')) waiting_for_answer
            FROM approvals a WHERE a.thread_id=th.node_id AND a.state='pending' AND {visible_approval}")
    };
    let schedule_count = match threads {
        [thread] if opening_state.is_some() => {
            super::thread_continuations::opening_schedule_count(conn, *thread)
        }
        _ => None,
    };
    let scheduled = if schedule_count.is_some() {
        "$4::bigint".to_owned()
    } else {
        super::thread_continuations::active_schedule_count("th.node_id")
    };
    let sql = sqlx::AssertSqlSafe(
        "SELECT th.node_id id, th.next_seq-1 seq, COALESCE(r.last_read_seq,0) read_seq, th.state, th.blocked_reason, th.blocked_detail, th.queue_held,
          __RECOVERY_LOCK__ recovery_has_lock,
          call_recovery.state recovery_state,
          COALESCE((call_recovery.action->>'attempt')::bigint,0) recovery_attempt,
          call_recovery.due_at recovery_due_at, call_recovery.rule->>'id' recovery_rule_id,
          call_recovery.action#>>'{step,type}' recovery_step_type,
          (call_recovery.action#>>'{step,times}')::bigint recovery_step_times,
          COALESCE((call_recovery.context->>'effects')::boolean,false) recovery_continuing,
          call_recovery.failure->>'code' recovery_failure_kind,
          call_recovery.failure->>'reason' recovery_failure_reason,
          COALESCE(call_recovery.context->>'detail',call_recovery.context->>'skipped',call_recovery.action->>'detail') recovery_stop_reason,
          (call_recovery.action->>'count')::bigint recovery_count,
          (call_recovery.action->>'window_secs')::bigint recovery_window_secs,
          EXISTS(SELECT 1 FROM nodes ancestor WHERE ancestor.id=ANY(n.path) AND ancestor.archived_at IS NOT NULL) archived,
          pending.approvals, COALESCE(pending.waiting_for_answer,false) waiting_for_answer,
          inputs.queued_inputs + __SCHEDULED__ queued_inputs,
          inputs.held_inputs, inputs.waiting_inputs,
          __TURN_COLUMNS__ __ACTIVITY_COLUMNS__
         FROM threads th JOIN nodes n ON n.id=th.node_id
         __RECOVERY_JOIN__
         CROSS JOIN LATERAL (__PENDING_APPROVALS__) pending
         LEFT JOIN thread_reads r ON r.user_id=$2 AND r.thread_id=th.node_id AND r.continuation_id=th.active_continuation_id
         __TURN_JOIN__
         __INPUTS_JOIN__
         __ANSWER_JOIN__
         WHERE th.node_id=ANY($1)"
            .replace("__SCHEDULED__", &scheduled)
            .replace("__RECOVERY_JOIN__", recovery_join)
            .replace("__PENDING_APPROVALS__", &pending_approvals)
            .replace("__RECOVERY_LOCK__", &recovery_lock)
            .replace("__ACTIVITY_COLUMNS__", &activity_columns)
            .replace("__TURN_COLUMNS__", turn_columns)
            .replace("__TURN_JOIN__", turn_join)
            .replace("__INPUTS_JOIN__", inputs_join)
            .replace("__INPUT_COUNTS__", input_counts)
            .replace("__ANSWER_JOIN__", answer_join),
    );
    let rows: Vec<ThreadDisplayFacts> = if opening_state.is_some() {
        let query = sqlx::query_as(sql)
            .bind(threads)
            .bind(reader)
            .bind(at.get());
        let query = if let Some(count) = schedule_count {
            query.bind(count)
        } else {
            query
        };
        let row: Option<OpeningDisplay> = query.fetch_optional(&mut *conn).await?;
        row.into_iter()
            .map(|row| {
                let display = row.display;
                let _ = super::read_facts::with_opening(conn, |facts| {
                    if let Some(user) = reader {
                        facts.active_read = Some((
                            (user, display.id, row.active_continuation_id),
                            display.read_seq,
                        ));
                    }
                    facts.quiet_background = row.quiet_background.then_some((
                        display.id,
                        row.active_continuation_id,
                        row.current_segment_id,
                    ));
                    facts.activity = Some((
                        reader,
                        super::threads::ThreadActivity {
                            thread_id: display.id,
                            pending_inputs: row.pending_inputs,
                            held_inputs: row.held_pending_inputs,
                            pending_approvals: row.harness_approvals,
                            last_read_seq: reader.map(|_| display.read_seq),
                            answer_link_text: row.answer_link_text,
                            stopping: row.stopping.map(|value| value.0),
                        },
                    ));
                });
                display
            })
            .collect()
    } else {
        sqlx::query_as(sql)
            .bind(threads)
            .bind(reader)
            .bind(at.get())
            .fetch_all(&mut *conn)
            .await?
    };
    if let [row] = rows.as_slice() {
        let _ = super::read_facts::with_snapshot(conn, |facts| {
            facts.display = Some((reader, at, row.clone()));
        });
    }
    Ok(rows)
}

/// A keyset page of contained metadata, before the caller applies each thread's View door.
pub async fn topic_threads_page(
    conn: &mut Conn,
    topics: &[Id],
    after: Option<(Id, Id)>,
    limit: i64,
) -> Result<Vec<(Id, Id, bool)>, DbError> {
    if let Some((topic, thread)) = after {
        Ok(sqlx::query_as("SELECT th.topic_id, th.node_id, th.side_of IS NULL FROM threads th JOIN nodes n ON n.id=th.node_id
            WHERE th.topic_id=ANY($1) AND (th.topic_id,th.node_id)>($2,$3) AND n.deleted_at IS NULL
            ORDER BY th.topic_id,th.node_id LIMIT $4")
            .bind(topics).bind(topic).bind(thread).bind(limit).fetch_all(conn).await?)
    } else {
        Ok(sqlx::query_as("SELECT th.topic_id, th.node_id, th.side_of IS NULL FROM threads th JOIN nodes n ON n.id=th.node_id
            WHERE th.topic_id=ANY($1) AND n.deleted_at IS NULL ORDER BY th.topic_id,th.node_id LIMIT $2")
            .bind(topics).bind(limit).fetch_all(conn).await?)
    }
}

/// SQL totals for an already authorized page of main threads; no per-thread flags enter the caller's memory.
pub async fn topic_attention_counts(
    conn: &mut Conn,
    threads: &[Id],
) -> Result<Vec<(Id, i64, i64, i64)>, DbError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "WITH flags AS MATERIALIZED (SELECT th.topic_id, {ATTENTION_SQL} value FROM threads th WHERE th.node_id=ANY($1))
         SELECT topic_id,count(*) FILTER(WHERE value->'uncommitted'='true'::jsonb),
           count(*) FILTER(WHERE value->'unpushed'='true'::jsonb),count(*) FILTER(WHERE value->'failed'='true'::jsonb)
         FROM flags GROUP BY topic_id"
    ))).bind(threads).fetch_all(conn).await?)
}

/// The next turn number while the thread's row is held, before a turn or lease exists.
pub async fn next_turn_ordinal(conn: &mut Conn, thread: Id) -> Result<i32, DbError> {
    Ok(
        sqlx::query_scalar("SELECT COALESCE(MAX(ordinal), 0) + 1 FROM turns WHERE thread_id = $1")
            .bind(thread)
            .fetch_one(conn)
            .await?,
    )
}

/// Reserves the recorded state before the command, without turning it into a manual snapshot.
pub async fn begin_recorded(
    conn: &mut Conn,
    new: &super::storage::NewSnapshot<'_>,
    directory: &str,
    kind: &str,
) -> Result<(), DbError> {
    sqlx::query("INSERT INTO snapshots (id, thread_id, environment_id, env_generation, kind, storage,
        directory, label, selection, state, created_by, created_at)
        VALUES ($1, $2, $3, $4, $5, 'environment', $6, $7, $8, 'running', $9, $10) ON CONFLICT (id) DO NOTHING")
        .bind(new.id).bind(new.thread_id).bind(new.environment_id).bind(new.env_generation).bind(kind)
        .bind(directory).bind(new.label).bind(new.selection).bind(new.created_by).bind(new.at).execute(conn).await?;
    Ok(())
}

/// Finishes one reserved immutable state once; only its manifest is a server blob pin.
pub async fn finish_recorded(
    conn: &mut Conn,
    snapshot: Id,
    result: &orch_link_contract::source::FsRecordResult,
    at: chrono::DateTime<chrono::Utc>,
) -> Result<bool, DbError> {
    let state = if result.state == orch_link_contract::source::RecordState::Complete {
        "complete"
    } else {
        "unavailable"
    };
    Ok(sqlx::query("UPDATE snapshots SET state = $2, tree_ref = $3, repository_head = $4,
        manifest_blob = $5, file_count = $6, total_bytes = $7, missing_count = 0,
        expires_at = $8, unavailable_reason = $9, completed_at = $10, recording_indexing = $11 WHERE id = $1 AND state = 'running'")
        .bind(snapshot).bind(state).bind(&result.tree_ref).bind(&result.repository_head)
        .bind(result.manifest_blob.map(|hash| hash.as_bytes().to_vec())).bind(result.files).bind(result.bytes)
        .bind(result.expires_at.map(|at| at.get())).bind(&result.reason).bind(at)
        .bind(result.indexing.map(|progress| serde_json::json!({ "done": progress.done, "total": progress.total }))).execute(conn).await?.rows_affected() == 1)
}

/// Replaces accepted labelled links while the caller holds the thread's row and action guard.
pub async fn set_links(
    conn: &mut Conn,
    thread: Id,
    links: &Json,
    seq: Seq,
) -> Result<bool, DbError> {
    Ok(sqlx::query(
        "UPDATE threads SET links = $2, seq_state = GREATEST(seq_state, $3) WHERE node_id = $1",
    )
    .bind(thread)
    .bind(links)
    .bind(seq)
    .execute(conn)
    .await?
    .rows_affected()
        == 1)
}

/// Whether the latest turn failed without a later accepted input, preserving a held queue.
pub async fn unresolved_last_failure(conn: &mut Conn, thread: Id) -> Result<bool, DbError> {
    Ok(sqlx::query_scalar(
        "SELECT COALESCE((SELECT CASE WHEN last_turn.state='failed' THEN
            NOT COALESCE((SELECT max(i.seq_created) FROM thread_inputs i WHERE i.thread_id=$1 AND i.seq_created>0)
              > COALESCE(NULLIF(last_turn.completed_seq,0),last_turn.seq_updated),false)
            AND NOT COALESCE((SELECT max(i.created_at) FROM thread_inputs i WHERE i.thread_id=$1 AND i.seq_created=0)
              > last_turn.completed_at,false) ELSE false END
            FROM turns last_turn WHERE last_turn.thread_id = $1 ORDER BY last_turn.ordinal DESC LIMIT 1), false)",
    ).bind(thread).fetch_one(conn).await?)
}

/// Recorded-state owning environments, for a per-entry authorization filter before pagination.
pub async fn snapshot_environments(conn: &mut Conn, thread: Id) -> Result<Vec<Id>, DbError> {
    Ok(sqlx::query_scalar("SELECT DISTINCT environment_id FROM snapshots WHERE thread_id = $1 AND storage = 'environment'")
        .bind(thread).fetch_all(conn).await?)
}

/// Keeps a turn's referenced metadata while releasing its server manifest association once.
pub async fn expire_recorded(
    conn: &mut Conn,
    snapshot: Id,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<Option<Option<Hash>>, DbError> {
    let raw: Option<Option<Vec<u8>>> = sqlx::query_scalar("WITH prior AS (
        SELECT id, manifest_blob FROM snapshots WHERE id = $1 AND storage = 'environment' AND state <> 'running' FOR UPDATE
        ), changed AS (UPDATE snapshots s SET state = 'expired', unavailable_reason = CASE WHEN s.unavailable_reason = 'cancelled' THEN 'cancelled' ELSE 'expired' END, manifest_blob = NULL,
            expires_at = LEAST(COALESCE(s.expires_at, $2), $2) FROM prior p WHERE s.id = p.id RETURNING p.manifest_blob)
        SELECT manifest_blob FROM changed")
        .bind(snapshot).bind(now).fetch_optional(&mut *conn).await?;
    if raw.is_some() {
        sqlx::query("DELETE FROM snapshot_blob_refs WHERE snapshot_id=$1")
            .bind(snapshot)
            .execute(&mut *conn)
            .await?;
    }
    raw.map(|hash| {
        hash.map(|bytes| {
            Hash::from_slice(&bytes).map_err(|_| {
                DbError::Other(sqlx::Error::Decode(
                    "a recorded manifest hash is not 32 bytes".into(),
                ))
            })
        })
        .transpose()
    })
    .transpose()
}

/// The last explicitly requested Git facts; watcher observation never replaces them with guesses.
pub async fn set_work(
    conn: &mut Conn,
    thread: Id,
    observation: &Json,
    seq: Seq,
) -> Result<bool, DbError> {
    Ok(sqlx::query("UPDATE threads SET work_observed = $2, seq_state = GREATEST(seq_state, $3) WHERE node_id = $1")
        .bind(thread).bind(observation).bind(seq).execute(conn).await?.rows_affected() == 1)
}

/// A complete unsolicited report updates and announces every sharing thread in one statement.
/// A report retires an older read's reservation; its late answer cannot replace the report.
/// Delayed or replayed reports never move facts backwards.
pub async fn remember_work_report(
    conn: &mut Conn,
    environment: Id,
    directory: &str,
    observation: &Json,
    at: orch_types::Time,
) -> Result<(), DbError> {
    sqlx::query(
        "WITH locked AS MATERIALIZED (
        SELECT t.node_id FROM threads t JOIN nodes n ON n.id = t.node_id
        WHERE t.environment_id = $1 AND t.workspace_dir = $2 AND n.deleted_at IS NULL
        ORDER BY t.node_id FOR UPDATE OF t
    ), changed AS (
        UPDATE threads t SET work_observed = $3, seq_state = t.next_seq, next_seq = t.next_seq + 1
        FROM locked WHERE t.node_id = locked.node_id
          AND t.environment_id = $1 AND t.workspace_dir = $2
          AND (t.work_observed IS NULL OR (t.work_observed->>'as_of')::timestamptz <= $4)
          AND (t.work_observed->>'_requested_at' IS NULL OR (t.work_observed->>'_requested_at')::timestamptz <= $4)
          AND t.work_observed IS DISTINCT FROM $3::jsonb
        RETURNING t.node_id, t.seq_state
    ) SELECT pg_notify($5, node_id::text || ':' || seq_state::text) FROM changed",
    )
    .bind(environment)
    .bind(directory)
    .bind(observation)
    .bind(at.get())
    .bind(crate::sequences::THREAD_CHANNEL)
    .execute(conn)
    .await?;
    Ok(())
}

/// Reserves a requested observation without replacing the previous public facts.
pub async fn reserve_work(
    conn: &mut Conn,
    thread: Id,
    request: Id,
    at: orch_types::Time,
    seq: Seq,
) -> Result<(), DbError> {
    sqlx::query("UPDATE threads SET work_observed = jsonb_set(jsonb_set(COALESCE(work_observed,
        jsonb_build_object('uncommitted',NULL,'unpushed',NULL,'changed_files',NULL,'ahead',NULL,'as_of',to_jsonb($3::timestamptz),
            'stale',true,'reason','not_observed')), '{_requested}', to_jsonb($2::text)), '{_requested_at}', to_jsonb($3::timestamptz)) - '_requested_changed' - '_requested_reason',
        seq_state = GREATEST(seq_state, $4) WHERE node_id = $1")
        .bind(thread).bind(request.to_string()).bind(at.get()).bind(seq).execute(conn).await?;
    Ok(())
}

/// An older or replayed answer never replaces a later request, even when the wall clock is held.
pub async fn finish_work(
    conn: &mut Conn,
    thread: Id,
    request: Id,
    observation: &Json,
    seq: Seq,
) -> Result<bool, DbError> {
    Ok(sqlx::query("UPDATE threads SET work_observed = CASE WHEN work_observed->>'_requested_changed' = 'true'
        THEN jsonb_set(jsonb_set($3::jsonb,'{stale}','true'),'{reason}',COALESCE(work_observed->'_requested_reason','\"files_changed\"'::jsonb)) ELSE $3::jsonb END,
        seq_state = GREATEST(seq_state, $4) WHERE node_id = $1 AND work_observed->>'_requested' = $2")
        .bind(thread).bind(request.to_string()).bind(observation).bind(seq).execute(conn).await?.rows_affected() == 1)
}

/// Threads using exactly these files; a different nested repository is never guessed from a prefix.
pub async fn work_threads(
    conn: &mut Conn,
    environment: Id,
    directory: &str,
) -> Result<Vec<Id>, DbError> {
    Ok(sqlx::query_scalar("SELECT t.node_id FROM threads t JOIN nodes n ON n.id = t.node_id
        WHERE t.environment_id = $1 AND t.workspace_dir = $2 AND n.deleted_at IS NULL ORDER BY t.node_id")
        .bind(environment).bind(directory).fetch_all(conn).await?)
}

/// Distinct thread directories in a repository's subtree, for an explicit Git act's fresh reads.
pub async fn work_directories(
    conn: &mut Conn,
    environment: Id,
    repository: &str,
) -> Result<Vec<String>, DbError> {
    Ok(sqlx::query_scalar("SELECT DISTINCT t.workspace_dir FROM threads t JOIN nodes n ON n.id = t.node_id
        WHERE t.environment_id = $1 AND n.deleted_at IS NULL
          AND ($2 = '' OR t.workspace_dir = $2 OR starts_with(t.workspace_dir, $2 || '/')) ORDER BY t.workspace_dir")
        .bind(environment).bind(repository).fetch_all(conn).await?)
}

/// Included watcher changes make the previous requested facts stale; they never invent new Git flags.
pub async fn stale_work(
    conn: &mut Conn,
    thread: Id,
    at: chrono::DateTime<chrono::Utc>,
    seq: Seq,
) -> Result<(), DbError> {
    stale_work_reason(conn, thread, at, seq, "files_changed").await
}

/// Keeps the reason for a known change or unknown coverage through an in-flight requested read.
pub async fn stale_work_reason(
    conn: &mut Conn,
    thread: Id,
    at: chrono::DateTime<chrono::Utc>,
    seq: Seq,
    reason: &str,
) -> Result<(), DbError> {
    sqlx::query("UPDATE threads SET work_observed = jsonb_set(jsonb_set(work_observed, '{stale}', 'true'),
        '{reason}', to_jsonb($4::text)) || CASE WHEN work_observed ? '_requested' THEN jsonb_build_object('_requested_changed',true,'_requested_reason',$4::text) ELSE '{}'::jsonb END,
        seq_state = GREATEST(seq_state, $3)
        WHERE node_id = $1 AND work_observed IS NOT NULL AND (work_observed->>'as_of')::timestamptz <= $2")
        .bind(thread).bind(at).bind(seq).bind(reason).execute(conn).await?;
    Ok(())
}

/// Records a deferred invalidation without locking another thread inside this turn's transaction.
pub async fn work_pending(conn: &mut Conn, turn: Id, pending: bool) -> Result<(), DbError> {
    sqlx::query("UPDATE turns SET files_work_pending = $2 WHERE id = $1")
        .bind(turn)
        .bind(pending)
        .execute(conn)
        .await?;
    Ok(())
}

/// Leaves the end observation of `turn` to after the commit of the transaction that ends it:
/// the machine is asked with no transaction open, and the thread's next turn waits for the answer.
pub async fn end_due(conn: &mut Conn, turn: Id) -> Result<(), DbError> {
    sqlx::query("UPDATE turns SET files_end_due = true WHERE id = $1")
        .bind(turn)
        .execute(conn)
        .await?;
    Ok(())
}

/// Takes the due end observation of `turn`, once: says whether it was still due. The caller holds the
/// thread's lock, so two processes never write one observation twice.
pub async fn take_end_due(conn: &mut Conn, turn: Id) -> Result<bool, DbError> {
    Ok(
        sqlx::query("UPDATE turns SET files_end_due = false WHERE id = $1 AND files_end_due")
            .bind(turn)
            .execute(conn)
            .await?
            .rows_affected()
            == 1,
    )
}

/// The oldest turn of `thread` whose end observation is due, if one is.
pub async fn end_due_turn(conn: &mut Conn, thread: Id) -> Result<Option<Id>, DbError> {
    Ok(sqlx::query_scalar(
        "SELECT id FROM turns WHERE thread_id = $1 AND files_end_due AND files_end_sealed ORDER BY ordinal LIMIT 1",
    )
    .bind(thread)
    .fetch_optional(conn)
    .await?)
}

/// A small native seal still needed before another turn may change these files.
pub async fn unsealed_end_turn(conn: &mut Conn, thread: Id) -> Result<Option<Id>, DbError> {
    Ok(sqlx::query_scalar("SELECT id FROM turns WHERE thread_id=$1 AND files_end_due AND NOT files_end_sealed ORDER BY ordinal LIMIT 1")
        .bind(thread).fetch_optional(conn).await?)
}

/// Publication can continue in the background once its exact native observation is durable.
pub async fn seal_end(conn: &mut Conn, turn: Id) -> Result<(), DbError> {
    sqlx::query("UPDATE turns SET files_end_sealed=true WHERE id=$1 AND files_end_due")
        .bind(turn)
        .execute(conn)
        .await?;
    Ok(())
}

/// The threads that have a turn whose end observation is due, for the engine's sweep: a process that
/// stopped between a turn's end and its observation leaves them to the next.
pub async fn threads_with_end_due(conn: &mut Conn, limit: i64) -> Result<Vec<Id>, DbError> {
    Ok(
        sqlx::query_scalar("SELECT DISTINCT thread_id FROM turns WHERE files_end_due LIMIT $1")
            .bind(limit)
            .fetch_all(conn)
            .await?,
    )
}

/// Keeps a turn's before-state association, allowing an unavailable state's explained fallback.
pub async fn set_before_state(conn: &mut Conn, turn: Id, snapshot: Id) -> Result<bool, DbError> {
    Ok(sqlx::query(
        "UPDATE turns SET before_snapshot_id = $2 WHERE id = $1 AND before_snapshot_id IS NULL",
    )
    .bind(turn)
    .bind(snapshot)
    .execute(conn)
    .await?
    .rows_affected()
        == 1)
}

/// Keeps how many included files a turn changed, from its before-state and its observed end; none when either
/// is unknown.
pub async fn set_end_changes(
    conn: &mut Conn,
    turn: Id,
    changed: Option<i32>,
    paths: Option<&Json>,
    complete: Option<bool>,
    lines: Option<(i64, i64)>,
    seq: i64,
) -> Result<(), DbError> {
    // The turn row is written at a sequence of the thread, so that a page that is open is sent it with the turn's end.
    sqlx::query("UPDATE turns SET files_changed = $2, files_changed_paths = $3, files_changed_complete = $4, files_added = $5, files_removed = $6, seq_updated = $7 WHERE id = $1")
        .bind(turn)
        .bind(changed)
        .bind(paths)
        .bind(complete)
        .bind(lines.map(|(added, _)| added))
        .bind(lines.map(|(_, removed)| removed))
        .bind(seq)
        .execute(conn)
        .await?;
    Ok(())
}

/// Attaches immutable semantic end metadata once; the caller pins it in this same transaction.
pub async fn retain_end_manifest(conn: &mut Conn, turn: Id, blob: &Hash) -> Result<bool, DbError> {
    Ok(sqlx::query("UPDATE turns SET end_manifest_blob = $2 WHERE id = $1 AND files_end_due AND end_manifest_blob IS NULL")
        .bind(turn)
        .bind(blob.as_bytes().to_vec())
        .execute(conn)
        .await?.rows_affected() == 1)
}
