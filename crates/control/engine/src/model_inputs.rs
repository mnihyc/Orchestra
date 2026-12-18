//! What Orch supplies to a model, recorded before it is sent and settled once its sending ends: a session's opening
//! text and each input's text (a turn's start, a steer), block by block, as `model_inputs` keeps it.
//!
//! The record is written in a transaction of its own before the command that carries the text goes, and the command
//! is not sent when the record cannot be written: a model is never given text that nobody can read afterwards. Every
//! attempt at one delivery shares its reference (the turn, the steered input, the session's opening), so an attempt
//! made again writes what it sends over what the earlier one held. When the sending ends the record says how: taken,
//! refused, or not known.

use crate::engine::Engine;
use crate::error::EngineError;
use crate::unit::Unit;
use orch_db::queries::model_inputs::{self as rows, NewModelInput};
use orch_db::queries::threads;
use orch_types::{Id, Json, new_id};
use serde_json::json;

/// One block of the text a model is given: what it is (its key in `agent.messages`, `input`, `standing`), where it
/// comes from, and the text exactly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelBlock {
    /// What it is.
    pub key: String,
    /// Where it comes from and what it is for.
    pub source: &'static str,
    /// The text.
    pub text: String,
    /// The held inputs that the text tells of: the turn that carries it marks exactly these delivered.
    pub inputs: Vec<Id>,
}

impl ModelBlock {
    /// A block.
    #[must_use]
    pub fn new(key: impl Into<String>, source: &'static str, text: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            source,
            text: text.into(),
            inputs: Vec::new(),
        }
    }

    /// The same block, telling of these held inputs.
    #[must_use]
    pub fn telling_of(mut self, inputs: Vec<Id>) -> Self {
        self.inputs = inputs;
        self
    }

    /// The block as the record keeps it.
    fn as_json(&self) -> Json {
        let mut value = json!({ "key": self.key, "source": self.source, "text": self.text });
        if !self.inputs.is_empty() {
            value["inputs"] = json!(self.inputs);
        }
        value
    }
}

/// The blocks as the record keeps them.
#[must_use]
pub fn blocks_json(blocks: &[ModelBlock]) -> Json {
    Json::Array(blocks.iter().map(ModelBlock::as_json).collect())
}

/// The text the blocks make together, as it is sent.
#[must_use]
pub fn joined(blocks: &[ModelBlock]) -> String {
    blocks
        .iter()
        .map(|block| block.text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// What a record is written for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Delivery<'a> {
    /// The thread.
    pub thread: Id,
    /// The segment whose session it goes to.
    pub segment: Id,
    /// The turn it starts or goes into.
    pub turn: Option<Id>,
    /// The input whose words it carries.
    pub input: Option<Id>,
    /// `session` or `input`.
    pub purpose: &'a str,
    /// What every attempt at it shares.
    pub reference: &'a str,
}

/// How the sending of a record ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sent {
    /// The harness took it.
    Taken,
    /// The harness refused it, or it could not be sent.
    Refused,
    /// No answer came: whether it arrived is not known.
    Unknown,
}

/// Only a real summary source supplies these retained facts; the marker grants no Read.
pub(crate) async fn retain_summary_governors(
    conn: &mut orch_db::Conn,
    record: Id,
    request: Option<Id>,
    viewer: Option<Id>,
    refs: &[orch_api_contract::summaries::SummaryTarget],
) -> Result<(), EngineError> {
    if refs.is_empty() {
        return Err(EngineError::unreadable(
            "The summary prompt has no native governors",
        ));
    }
    let refs = serde_json::to_value(refs)?;
    sqlx::query("INSERT INTO resource_summary_model_inputs(model_input_id,request_id,viewer_id,source_refs) VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING")
        .bind(record).bind(request).bind(viewer).bind(&refs).execute(&mut *conn).await.map_err(orch_db::DbError::from)?;
    let kept: (Option<Id>, Option<Id>, Json) = sqlx::query_as("SELECT request_id,viewer_id,source_refs FROM resource_summary_model_inputs WHERE model_input_id=$1")
        .bind(record).fetch_one(conn).await.map_err(orch_db::DbError::from)?;
    if kept != (request, viewer, refs) {
        return Err(EngineError::unreadable(
            "The prompt belongs to another summary source",
        ));
    }
    Ok(())
}

/// An actual delegated producer retains its source identities; the marker grants no Read.
pub(crate) async fn retain_program_governors(
    conn: &mut orch_db::Conn,
    record: Id,
    work: Id,
    viewer: Option<Id>,
    refs: &[orch_api_contract::summaries::SummaryTarget],
) -> Result<(), EngineError> {
    if refs.is_empty() {
        return Err(EngineError::unreadable(
            "The copied prompt has no native governors",
        ));
    }
    let refs = serde_json::to_value(refs)?;
    sqlx::query("INSERT INTO delegated_program_model_inputs(model_input_id,work_id,source_refs,viewer_id) VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING")
        .bind(record).bind(work).bind(&refs).bind(viewer).execute(&mut *conn).await.map_err(orch_db::DbError::from)?;
    let kept: (Option<Id>, Json,Option<Id>) = sqlx::query_as(
        "SELECT work_id,source_refs,viewer_id FROM delegated_program_model_inputs WHERE model_input_id=$1",
    )
    .bind(record)
    .fetch_one(conn)
    .await
    .map_err(orch_db::DbError::from)?;
    if kept != (Some(work), refs, viewer) {
        return Err(EngineError::unreadable(
            "The prompt belongs to another native source",
        ));
    }
    Ok(())
}

impl Engine {
    /// Bounded inline tails with the exact full bytes in the ordinary content store.
    async fn stored_model_blocks(
        &self,
        conn: &mut orch_db::Conn,
        blocks: &[ModelBlock],
    ) -> Result<Json, EngineError> {
        let mut kept = Vec::new();
        for block in blocks {
            let mut value = block.as_json();
            if block.text.len()
                > usize::try_from(orch_api_contract::threads::OUTPUT_INLINE_MAX_BYTES)
                    .unwrap_or(usize::MAX)
            {
                let full = self
                    .put_manifest(conn, block.text.as_bytes().to_vec())
                    .await?;
                let output = orch_api_contract::threads::OutputRef::of(&block.text);
                value["text"] = json!(output.inline);
                value["blob"] = json!(full.hash);
                value["total_len"] = json!(full.size);
                value["truncated"] = json!(true);
            }
            kept.push(value);
        }
        Ok(Json::Array(kept))
    }
    /// Records an auxiliary prompt at a node, which need not have a thread or native segment.
    pub(crate) async fn record_node_model_input(
        &self,
        node: Id,
        purpose: &str,
        reference: &str,
        blocks: &[ModelBlock],
    ) -> Result<Id, EngineError> {
        self.record_model_input_at(node, None, None, purpose, reference, blocks)
            .await
    }

    /// Record the exact auxiliary prompt under its immutable native summary governors.
    pub(crate) async fn record_summary_model_input(
        &self,
        node: Id,
        request: Id,
        reference: &str,
        blocks: &[ModelBlock],
    ) -> Result<Id, EngineError> {
        self.record_model_input_at(node, None, Some(request), "summary", reference, blocks)
            .await
    }

    async fn record_model_input_at(
        &self,
        node: Id,
        document: Option<Id>,
        summary: Option<Id>,
        purpose: &str,
        reference: &str,
        blocks: &[ModelBlock],
    ) -> Result<Id, EngineError> {
        // Large bodies may write the file store. Prepare those bytes before the record's transaction.
        let blocks = {
            let mut conn = self.inner.db.acquire().await?;
            self.stored_model_blocks(&mut conn, blocks).await?
        };
        let mut tx = self.inner.db.begin().await?;
        // The thread's row first, then the node's, as every writer of a thread takes them (a change of state stamps
        // the tree, which locks the node after the thread's own row): taken the other way round, this met a change
        // of state that held the thread's row and waited for the node's, and PostgreSQL ended the one of the two
        // that it chose after a second as a deadlock.
        let thread_seq = orch_db::sequences::next(&mut tx, node).await?;
        let exists: Option<Id> = sqlx::query_scalar(
            "SELECT id FROM nodes WHERE id=$1 AND deleted_at IS NULL FOR UPDATE",
        )
        .bind(node)
        .fetch_optional(&mut *tx)
        .await
        .map_err(orch_db::DbError::from)?;
        if exists.is_none() {
            return Err(EngineError::unreadable(
                "the node is gone: its prompt was not sent",
            ));
        }
        let seq=match thread_seq {Some(seq)=>seq,None=>sqlx::query_scalar::<_,i64>("SELECT GREATEST(COALESCE(max(seq_created),0),COALESCE(max(seq_updated),0))+1 FROM model_inputs WHERE node_id=$1").bind(node).fetch_one(&mut *tx).await.map_err(orch_db::DbError::from)?};
        let id = rows::prepare(
            &mut tx,
            &NewModelInput {
                id: new_id(),
                node,
                segment: None,
                turn: None,
                input: None,
                purpose,
                reference,
                blocks: &blocks,
                seq,
            },
        )
        .await?;
        if let Some(document) = document {
            sqlx::query("INSERT INTO document_model_inputs (model_input_id,document_id) VALUES ($1,$2) ON CONFLICT DO NOTHING")
                .bind(id).bind(document).execute(&mut *tx).await.map_err(orch_db::DbError::from)?;
            let bound: Id = sqlx::query_scalar(
                "SELECT document_id FROM document_model_inputs WHERE model_input_id=$1",
            )
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .map_err(orch_db::DbError::from)?;
            if bound != document {
                return Err(EngineError::unreadable(
                    "the model input already belongs to another document",
                ));
            }
        }
        if let Some(request) = summary {
            let row = orch_db::queries::summaries::request(&mut tx, request)
                .await?
                .ok_or_else(|| EngineError::unreadable("The summary request is gone"))?;
            let refs = row
                .prepared
                .as_ref()
                .and_then(|work| work.get("refs"))
                .filter(|refs| refs.as_array().is_some_and(|values| !values.is_empty()))
                .ok_or_else(|| {
                    EngineError::unreadable("The summary prompt has no native governors")
                })?;
            let refs = serde_json::from_value::<Vec<orch_api_contract::summaries::SummaryTarget>>(
                refs.clone(),
            )?;
            retain_summary_governors(&mut tx, id, Some(request), row.requested_by, &refs).await?;
        }
        if thread_seq.is_some() {
            orch_db::sequences::notify(&mut tx, node, seq).await?;
        }
        tx.commit().await.map_err(orch_db::DbError::from)?;
        Ok(id)
    }

    /// A changed session opens before its records are attached. At commit they name the actual fork
    /// segment, or the newly inserted switch segment, and get the same marker as an ordinary turn.
    pub(crate) async fn attach_model_inputs(
        &self,
        unit: &mut Unit<'_>,
        thread: Id,
        segment: Id,
        records: &[Id],
    ) -> Result<(), EngineError> {
        for id in records {
            let purpose: Option<String> =
                sqlx::query_scalar("SELECT purpose FROM model_inputs WHERE id=$1 AND node_id=$2")
                    .bind(id)
                    .bind(thread)
                    .fetch_optional(&mut *unit.conn)
                    .await
                    .map_err(orch_db::DbError::from)?;
            let Some(purpose) = purpose else {
                continue;
            };
            let seq = unit.stamp(thread).await?;
            sqlx::query("UPDATE model_inputs SET segment_id=$2,seq_updated=$3 WHERE id=$1")
                .bind(id)
                .bind(segment)
                .bind(seq)
                .execute(&mut *unit.conn)
                .await
                .map_err(orch_db::DbError::from)?;
            if purpose == "session" {
                let key = format!("model-input:{id}");
                crate::ingest::add_marker(unit, thread, segment, None, &json!({"marker":"orch_context","data":{"model_input_id":id,"purpose":purpose}}), &key).await?;
                let seq = unit.stamp(thread).await?;
                sqlx::query("UPDATE items SET model_input_id=$3,seq_updated=$4 WHERE thread_id=$1 AND native_ref=$2")
                    .bind(thread).bind(&key).bind(id).bind(seq).execute(&mut *unit.conn).await.map_err(orch_db::DbError::from)?;
                sqlx::query("UPDATE model_inputs SET item_id=(SELECT id FROM items WHERE thread_id=$2 AND native_ref=$3),seq_updated=$4 WHERE id=$1")
                    .bind(id).bind(thread).bind(&key).bind(seq).execute(&mut *unit.conn).await.map_err(orch_db::DbError::from)?;
            }
        }
        Ok(())
    }

    /// Auxiliary prompt state, without altering a thread's native session or starting a turn.
    pub(crate) async fn settle_node_model_input(&self, node: Id, id: Id, sent: Sent) {
        let result = async {
            let mut tx = self.inner.db.begin().await?;
            sqlx::query("SELECT id FROM nodes WHERE id=$1 FOR UPDATE")
                .bind(node)
                .fetch_optional(&mut *tx)
                .await
                .map_err(orch_db::DbError::from)?;
            let thread_seq = orch_db::sequences::next(&mut tx, node).await?;
            let seq = match thread_seq {
                Some(seq) => seq,
                None => sqlx::query_scalar::<_, i64>(
                    "SELECT COALESCE(max(seq_updated),0)+1 FROM model_inputs WHERE node_id=$1",
                )
                .bind(node)
                .fetch_one(&mut *tx)
                .await
                .map_err(orch_db::DbError::from)?,
            };
            let (state, at) = match sent {
                Sent::Taken => ("sent", Some(self.inner.clock.now())),
                Sent::Refused => ("failed", None),
                Sent::Unknown => ("uncertain", None),
            };
            rows::settle(&mut tx, id, state, at, seq).await?;
            if thread_seq.is_some() {
                orch_db::sequences::notify(&mut tx, node, seq).await?;
            }
            tx.commit().await.map_err(orch_db::DbError::from)?;
            Ok::<_, EngineError>(())
        }
        .await;
        if let Err(error) = result {
            tracing::warn!(%error,%node,%id,"an auxiliary prompt's sending state could not be kept");
        }
    }

    /// Writes the record of what goes to a model before it is sent. An error stops the sending: nothing is sent that
    /// nobody could read afterwards.
    pub(crate) async fn record_model_input(
        &self,
        delivery: &Delivery<'_>,
        blocks: &[ModelBlock],
    ) -> Result<Id, EngineError> {
        let mut tx = self.inner.db.begin().await?;
        let blocks = self.stored_model_blocks(&mut tx, blocks).await?;
        let (id, finished) = {
            let mut unit = Unit::new(&mut tx, self.inner.clock.now());
            if threads::lock(&mut *unit.conn, delivery.thread)
                .await?
                .is_none()
            {
                return Err(EngineError::unreadable(
                    "the thread is gone: what would have been sent to its model is not",
                ));
            }
            let seq = unit.stamp(delivery.thread).await?;
            let id = rows::prepare(
                &mut *unit.conn,
                &NewModelInput {
                    id: new_id(),
                    node: delivery.thread,
                    segment: Some(delivery.segment),
                    turn: delivery.turn,
                    input: delivery.input,
                    purpose: delivery.purpose,
                    reference: delivery.reference,
                    blocks: &blocks,
                    seq,
                },
            )
            .await?;
            if let Some(input_id) = delivery.input {
                let input = threads::input(unit.conn, input_id)
                    .await?
                    .filter(|input| input.thread_id == delivery.thread)
                    .ok_or_else(|| EngineError::unreadable("The native prompt input is gone"))?;
                if let Some(authority) =
                    crate::inputs::saved_authority(input.submission_authority.as_ref())?
                    && let Some(parent) = authority.capability_parent()
                {
                    parent
                        .retain_prompt_governors(unit.conn, input_id, id)
                        .await?;
                }
            }
            if matches!(delivery.purpose, "session" | "input") {
                let key = format!("model-input:{id}");
                crate::ingest::add_marker(&mut unit,delivery.thread,delivery.segment,delivery.turn,&json!({"marker":"orch_context","data":{"model_input_id":id,"purpose":delivery.purpose}}),&key).await?;
                let seq = unit.stamp(delivery.thread).await?;
                sqlx::query("UPDATE items SET model_input_id=$3,seq_updated=$4 WHERE thread_id=$1 AND segment_id=$5 AND native_ref=$2")
                    .bind(delivery.thread).bind(&key).bind(id).bind(seq).bind(delivery.segment).execute(&mut *unit.conn).await.map_err(orch_db::DbError::from)?;
                sqlx::query("UPDATE model_inputs SET item_id=(SELECT id FROM items WHERE thread_id=$2 AND segment_id=$4 AND native_ref=$3) WHERE id=$1")
                    .bind(id).bind(delivery.thread).bind(&key).bind(delivery.segment).execute(&mut *unit.conn).await.map_err(orch_db::DbError::from)?;
                if let Some(input) = delivery.input {
                    sqlx::query("UPDATE items SET model_input_id=$3,seq_updated=$4 WHERE thread_id=$1 AND kind='user_message' AND payload->>'input_id'=$2::text")
                        .bind(delivery.thread).bind(input).bind(id).bind(seq).execute(&mut *unit.conn).await.map_err(orch_db::DbError::from)?;
                }
            }
            (id, unit.finish().await?)
        };
        self.commit(tx, finished).await?;
        Ok(id)
    }

    /// Says how the sending of a record ended. Where this is not reached the record stays `prepared`, which says the
    /// same as not knowing.
    pub(crate) async fn settle_model_input(&self, thread: Id, id: Id, sent: Sent) {
        let settled = async {
            let mut tx = self.inner.db.begin().await?;
            let finished = {
                let mut unit = Unit::new(&mut tx, self.inner.clock.now());
                if threads::lock(&mut *unit.conn, thread).await?.is_none() {
                    return Ok(());
                }
                let seq = unit.stamp(thread).await?;
                settle_in(&mut unit, id, sent, seq).await?;
                unit.finish().await?
            };
            self.commit(tx, finished).await?;
            Ok::<_, EngineError>(())
        };
        if let Err(error) = settled.await {
            tracing::warn!(%error, %thread, record = %id, "how the sending of what a model was given ended could not be kept");
        }
    }
}

/// Says, in the unit of the thread that holds the record (its lock taken, `seq` its stamp), how the sending of the
/// record `id` ended.
pub(crate) async fn settle_in(
    unit: &mut Unit<'_>,
    id: Id,
    sent: Sent,
    seq: orch_types::Seq,
) -> Result<(), EngineError> {
    let (state, at) = match sent {
        Sent::Taken => ("sent", Some(unit.now())),
        Sent::Refused => ("failed", None),
        Sent::Unknown => ("uncertain", None),
    };
    rows::settle(&mut *unit.conn, id, state, at, seq).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_blocks_are_kept_in_their_order_and_make_the_text_that_is_sent() {
        let blocks = [
            ModelBlock::new("where_you_are", "orch", "<orch>\nWhere you are\n</orch>"),
            ModelBlock::new("input", "input", "Fix the login"),
        ];
        assert_eq!(
            joined(&blocks),
            "<orch>\nWhere you are\n</orch>\n\nFix the login"
        );
        assert_eq!(
            blocks_json(&blocks),
            json!([
                { "key": "where_you_are", "source": "orch", "text": "<orch>\nWhere you are\n</orch>" },
                { "key": "input", "source": "input", "text": "Fix the login" },
            ])
        );
    }

    /// Every writer of a thread takes the thread's own row first and the node's row after it (a change of state
    /// stamps the tree, which locks the node). A record of an auxiliary prompt that took the node's row first and
    /// then waited for the thread's, while a change of state held the thread's row and waited for the node's, was
    /// a deadlock that PostgreSQL ended after a second by failing one of them (a switch's history phase, once).
    #[tokio::test]
    async fn an_auxiliary_prompt_waiting_for_its_threads_row_holds_nothing_of_the_nodes() {
        use sqlx::Connection as _;
        let world = crate::test_common::World::new().await;
        let thread = world.thread("Recorded").await;
        let mut own = sqlx::PgConnection::connect(&world.db.url).await.unwrap();
        let mut holder = sqlx::PgConnection::connect(&world.db.url).await.unwrap();
        let mut held = holder.begin().await.unwrap();
        sqlx::query("SELECT node_id FROM threads WHERE node_id=$1 FOR UPDATE")
            .bind(thread)
            .execute(&mut *held)
            .await
            .unwrap();
        let engine = world.engine();
        let recording = tokio::spawn(async move {
            engine
                .record_node_model_input(
                    thread,
                    "summary",
                    "waits-for-the-thread",
                    &[ModelBlock::new("input", "input", "Summarise")],
                )
                .await
        });
        // The record is queued for the thread's row, which the holder keeps.
        let mut waited = false;
        for _ in 0..500 {
            waited = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM pg_stat_activity
                  WHERE datname=current_database() AND wait_event_type='Lock' AND query LIKE 'UPDATE threads SET next_seq%')",
            )
            .fetch_one(&mut own)
            .await
            .unwrap();
            if waited {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(waited, "the record never queued for the thread's row");
        // Meanwhile the node's row is free: a writer that holds the thread's row and comes for the node's is not made to wait.
        let node: Option<Id> =
            sqlx::query_scalar("SELECT id FROM nodes WHERE id=$1 FOR UPDATE NOWAIT")
                .bind(thread)
                .fetch_optional(&mut own)
                .await
                .unwrap_or_else(|error| {
                    panic!(
                        "the record holds the node's row while it waits for the thread's: {error}"
                    )
                });
        assert_eq!(node, Some(thread));
        held.commit().await.unwrap();
        recording.await.unwrap().unwrap();
    }
}
