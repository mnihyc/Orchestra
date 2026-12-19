//! The thread feed: the rows of a thread by its sequence, the thread itself, and who is looking.
//!
//! A thread's feed carries its segments, turns, inputs and items as the
//! thread's own request for them (`GET /threads/{id}/sync`) returns them: the
//! rows and caller-specific thread view are read on a snapshot for each credential.
//! The announcement wakes that reader; its actual snapshot head is the delivered cut.
//! The rows of one frame are read once for the readers that take it (`SharedRows`); each reader's own parts
//! (the thread itself, prompt summaries, decisions) are read on a snapshot of that reader's.
//! The thread itself is added when its own row moved in that range.
//!
//! Who may follow it is `thread.view`; for a side thread, on the thread it was
//! taken from.

use crate::realtime::deltas::Held;

use crate::realtime::subscriptions::Access;

use crate::realtime::subscriptions::may_view;

use crate::realtime::subscriptions::principal_of;

use crate::realtime::sync::Cache;

use crate::realtime::sync::Frame;

use crate::realtime::sync::Head;

use crate::realtime::sync::Rows;

use crate::realtime::Fail;

use crate::realtime::Inner;

use crate::routes::nodes::view;

use orch_api_contract::nodes::Node;

use orch_api_contract::threads::Item;

use orch_api_contract::threads::Segment;

use orch_api_contract::threads::THREAD_SYNC_MAX_CHANGES;

use orch_api_contract::threads::Thread;

use orch_api_contract::threads::ThreadContinuationProjection;

use orch_api_contract::threads::ThreadInput;

use orch_api_contract::threads::Turn;

use orch_authz::Policy;

use orch_authz::Principal;

use orch_db::Conn;

use orch_db::queries::feeds;

use orch_db::queries::thread_continuations as continuation_rows;

use orch_db::queries::threads;

use orch_db::sequences;

use orch_engine::views::ReadError;

use orch_realtime_contract::delta::growing;

use orch_realtime_contract::feeds::SyncData;

use orch_realtime_contract::feeds::ThreadData;

use orch_realtime_contract::sync::FeedHead;

use orch_types::Id;

use orch_types::Seq;

use std::sync::Arc;
/// One immutable subscription selector; its revision belongs to the last admitted cut.
#[derive(Debug, Clone, Copy, Default)]
pub struct ReadScope {
    pub(crate) continuation: Option<Id>,
    pub(crate) revision: Option<i64>,
}

/// One cut of a thread's rows. Nothing in it is of anybody's own view: every reader of the same cut is given its
/// own copy, and adds what only they see (their prompt summaries, the thread as they read it, their decisions).
#[derive(Debug, Clone)]
struct Snapshot {
    retained_inputs: Vec<orch_api_contract::threads::RetainedInput>,
    retained_inputs_next: Vec<orch_api_contract::threads::RetainedInputContinuation>,
    projection: Option<ThreadContinuationProjection>,
    inputs_next_after: Option<Id>,
    inputs_queue_revision: Option<i64>,
    seq: Seq,
    gone: bool,
    complete: bool,
    items: Vec<Item>,
    turns: Vec<Turn>,
    inputs: Vec<ThreadInput>,
    segments: Vec<Segment>,
    /// The stamp of the thread's own row.
    state_stamp: Seq,
    /// The highest stamp among the rows above.
    highest: Option<Seq>,
    held: Vec<Held>,
}

impl Snapshot {
    fn empty() -> Self {
        Self {
            retained_inputs: Vec::new(),
            retained_inputs_next: Vec::new(),
            projection: None,
            inputs_next_after: None,
            inputs_queue_revision: None,
            seq: 0,
            gone: false,
            complete: true,
            items: Vec::new(),
            turns: Vec::new(),
            inputs: Vec::new(),
            segments: Vec::new(),
            state_stamp: 0,
            highest: None,
            held: Vec::new(),
        }
    }
}

/// Resolve the sequence and read projection together; a number alone cannot identify history.
pub(crate) async fn head_scoped(
    inner: &Inner,
    thread: Id,
    since: Option<Seq>,
    scope: ReadScope,
) -> Result<Option<(Head, ThreadContinuationProjection, bool)>, Fail> {
    let mut tx = feeds::begin_reading(&inner.db).await?;
    let Some(seq) = sequences::current(&mut tx, thread).await? else {
        return Ok(None);
    };
    let Some(projection) =
        continuation_rows::projection(&mut tx, thread, scope.continuation).await?
    else {
        return Ok(None);
    };
    let current = projection.accepts_cursor(since.is_some(), scope.revision);
    let rows_after = if let Some(since) = since.filter(|since| current && *since <= seq) {
        let rows = inner
            .engine()?
            .rows_since_view_in(&mut tx, thread, since, scope.continuation, scope.revision)
            .await
            .map_err(Fail::other)?;
        if rows.complete {
            i64::try_from(
                rows.items.len() + rows.turns.len() + rows.inputs.len() + rows.segments.len(),
            )
            .unwrap_or(i64::MAX)
        } else {
            THREAD_SYNC_MAX_CHANGES + 1
        }
    } else {
        0
    };
    let projection = orch_engine::continuations::projection::scope(&projection);
    tx.commit().await.map_err(orch_db::DbError::from)?;
    Ok(Some((
        Head {
            feed: FeedHead {
                seq,
                purged_seq: 0,
                incremental_limit: THREAD_SYNC_MAX_CHANGES,
            },
            rows_after,
        },
        projection,
        current,
    )))
}

/// One bounded delta batch may append only to this view's mutable suffix, never its frozen prefix.
pub(crate) async fn live_items(
    inner: &Inner,
    thread: Id,
    scope: ReadScope,
    expected: &ThreadContinuationProjection,
    items: &[Id],
) -> Result<Option<Vec<Id>>, Fail> {
    let mut tx = inner.begin_reading().await?;
    let Some(projection) =
        continuation_rows::projection(&mut tx, thread, scope.continuation).await?
    else {
        return Ok(None);
    };
    if !projection.accepts_cursor(true, scope.revision)
        || projection.viewed_continuation_id != expected.viewed_continuation_id
        || projection.follows_active != expected.follows_active
    {
        return Ok(None);
    }
    let visible = continuation_rows::reading::mutable_items_among(
        &mut tx,
        thread,
        projection.viewed_continuation_id,
        items,
    )
    .await?;
    tx.commit().await.map_err(orch_db::DbError::from)?;
    Ok(Some(visible))
}

/// Whether `user` may follow the thread.
pub(crate) async fn decide(inner: &Inner, user: Id, thread: Id) -> Result<Access, Fail> {
    let mut conn = inner.conn().await?;
    let Some(row) = threads::thread(&mut conn, thread).await? else {
        return Ok(Access::NotFound);
    };
    if !feeds::gone_nodes(&mut conn, &[thread]).await?.is_empty() {
        return Ok(Access::Gone);
    }
    let Some(principal) = principal_of(inner, &mut conn, user).await? else {
        return Ok(Access::Forbidden);
    };
    // A side thread is followed on the strength of the thread it was taken
    // from.
    may_view(&mut conn, &principal, row.side_of.unwrap_or(thread)).await
}

/// Where the thread's feed stands, and how many rows lie above `since`.
pub(crate) async fn head(
    inner: &Inner,
    thread: Id,
    since: Option<Seq>,
) -> Result<Option<Head>, Fail> {
    let mut conn = feeds::begin_reading(&inner.db).await?;
    let Some(seq) = sequences::current(&mut conn, thread).await? else {
        return Ok(None);
    };
    let rows_after = match since {
        Some(since) if since <= seq => {
            threads::count_changed_since(&mut conn, thread, since).await?
        }
        _ => 0,
    };
    conn.commit().await.map_err(orch_db::DbError::from)?;
    Ok(Some(Head {
        feed: FeedHead {
            seq,
            purged_seq: 0,
            incremental_limit: THREAD_SYNC_MAX_CHANGES,
        },
        rows_after,
    }))
}

/// Reads through this snapshot's actual head, as the thread's own request returns them.
async fn load(
    inner: &Inner,
    conn: &mut Conn,
    thread: Id,
    after: Seq,
    scope: ReadScope,
) -> Result<Snapshot, Fail> {
    let engine = inner.engine()?;
    let synced = match engine
        .rows_since_view_in(conn, thread, after, scope.continuation, scope.revision)
        .await
    {
        Ok(synced) => synced,
        Err(ReadError::NotFound) => {
            return Ok(Snapshot {
                gone: true,
                ..Snapshot::empty()
            });
        }
        Err(error) => return Err(Fail::other(error)),
    };
    if !synced.complete {
        return Ok(Snapshot {
            projection: Some(synced.projection),
            seq: synced.seq,
            complete: false,
            ..Snapshot::empty()
        });
    }
    // A notification is a wake-up. Read through this snapshot's actual head; filtering a
    // mutable row back to an older wake-up cannot reconstruct its former value.
    let items = synced.items;
    let turns = synced.turns;
    let inputs = synced.inputs;
    let segments = synced.segments;
    let state_stamp = synced.state_stamp;
    let highest = items
        .iter()
        .map(|item| item.seq_updated)
        .chain(turns.iter().map(|turn| turn.seq_updated))
        .chain(inputs.iter().map(|input| input.seq_updated))
        .chain(segments.iter().map(|segment| segment.seq_updated))
        .max();
    let held = items
        .iter()
        .filter_map(|item| {
            growing(item).map(|(field, len)| Held {
                item: item.id,
                field,
                len,
            })
        })
        .collect();
    Ok(Snapshot {
        retained_inputs: synced.retained_inputs,
        retained_inputs_next: synced.retained_inputs_next,
        projection: Some(synced.projection),
        inputs_next_after: synced.inputs_next_after,
        inputs_queue_revision: Some(synced.inputs_queue_revision),
        seq: synced.seq,
        gone: false,
        complete: true,
        items,
        turns,
        inputs,
        segments,
        state_stamp,
        highest,
        held,
    })
}

/// The thread as `person` sees it, where the application can show it.
async fn thread_view(
    inner: &Inner,
    conn: &mut Conn,
    principal: &Principal,
    thread: Id,
) -> Result<Option<Thread>, Fail> {
    let built = view::build(
        conn,
        principal,
        &[thread],
        inner.clock.now(),
        Policy::default(),
    )
    .await
    .map_err(Fail::other)?;
    Ok(built.into_iter().find_map(|each| match each.node {
        Node::Thread(thread) if each.viewable => Some(thread),
        _ => None,
    }))
}

fn some<T>(rows: Vec<T>) -> Option<Vec<T>> {
    if rows.is_empty() { None } else { Some(rows) }
}

/// One subscriber's rows through a coherent head at least as new as the wake-up `upto`.
#[cfg(any(test, feature = "test-support"))]
pub(crate) async fn read(
    inner: &Arc<Inner>,
    person: Id,
    thread: Id,
    after: Seq,
    upto: Seq,
    cache: &mut Cache,
) -> Result<Rows, Fail> {
    read_scoped(
        inner,
        person,
        thread,
        after,
        upto,
        cache,
        ReadScope::default(),
    )
    .await
}

/// The rows of a thread's frame, before anybody's own view of them: what every subscriber that takes the same
/// frame (the same thread, the same cursor and the same selected continuation) is given.
#[derive(Debug)]
pub(crate) struct SharedRows {
    snapshot: Snapshot,
    /// The items whose prompt changed in the range.
    changed: Vec<Id>,
}

/// What reading a frame's shared rows found.
enum Cut {
    Gone,
    ProjectionChanged,
    TooMany,
    Rows(Arc<SharedRows>),
}

/// Reads a frame's rows once, on `tx`: the thread's rows after `after` and the items whose prompt changed.
async fn read_shared(
    inner: &Arc<Inner>,
    tx: &mut Conn,
    thread: Id,
    after: Seq,
    upto: Seq,
    scope: ReadScope,
) -> Result<Cut, Fail> {
    let snapshot = load(inner, tx, thread, after, scope).await?;
    #[cfg(any(test, feature = "test-support"))]
    super::history_read_tests::pause(super::history_read_tests::Cut::SocketRows).await;
    if snapshot.gone {
        return Ok(Cut::Gone);
    }
    if snapshot.projection.as_ref().is_some_and(|projection| {
        scope
            .revision
            .is_some_and(|revision| revision != projection.projection_revision)
            || scope.revision.is_none()
                && projection.follows_active
                && projection.execution_revision > 1
    }) {
        return Ok(Cut::ProjectionChanged);
    }
    if !snapshot.complete || snapshot.seq < upto {
        return Ok(Cut::TooMany);
    }
    let projection = snapshot
        .projection
        .as_ref()
        .ok_or_else(|| Fail::other("The thread read has no projection identity."))?;
    let changed = orch_engine::continuations::projection::changed_ids(
        tx,
        thread,
        projection.viewed_continuation_id,
        Some(after),
        THREAD_SYNC_MAX_CHANGES + 1,
    )
    .await
    .map_err(Fail::other)?;
    if i64::try_from(changed.len()).unwrap_or(i64::MAX) > THREAD_SYNC_MAX_CHANGES {
        return Ok(Cut::TooMany);
    }
    Ok(Cut::Rows(Arc::new(SharedRows { snapshot, changed })))
}

pub(crate) async fn read_scoped(
    inner: &Arc<Inner>,
    person: Id,
    thread: Id,
    after: Seq,
    upto: Seq,
    cache: &mut Cache,
    scope: ReadScope,
) -> Result<Rows, Fail> {
    // The rows of the frame are of nobody's own: they are read once for the subscribers that take the same frame,
    // and each subscriber's own parts (its prompt summaries, the thread as it reads it, its decisions) are read in
    // a snapshot of its own, after the authority of that subscriber was decided. A reader that is the first of
    // them reads the rows in that same snapshot.
    let mut tx = inner.begin_reading().await?;
    let key = (thread, after, scope.continuation, scope.revision);
    // Rows read for an earlier subscriber are used only while they are still the head at this subscriber's own cut:
    // nothing was stamped on the thread since, so what is added to them below is of the same commit and a frame
    // never holds two (the first statement of the snapshot is this question).
    let earlier = match cache
        .threads
        .get(&key)
        .filter(|shared| shared.snapshot.seq >= upto)
    {
        Some(shared) => {
            let head = sequences::current(&mut tx, thread).await?;
            (head == Some(shared.snapshot.seq)).then(|| Arc::clone(shared))
        }
        None => None,
    };
    let shared = match earlier {
        Some(shared) => shared,
        None => match read_shared(inner, &mut tx, thread, after, upto, scope).await? {
            Cut::Rows(shared) => {
                cache.threads.insert(key, Arc::clone(&shared));
                shared
            }
            Cut::Gone => return Ok(Rows::Gone),
            Cut::ProjectionChanged => return Ok(Rows::ProjectionChanged),
            Cut::TooMany => return Ok(Rows::TooMany),
        },
    };
    let mut snapshot = shared.snapshot.clone();
    let projection = snapshot
        .projection
        .as_ref()
        .ok_or_else(|| Fail::other("The thread read has no projection identity."))?;
    let changed = shared.changed.clone();
    let mut ids = orch_engine::continuations::projection::item_inputs(&snapshot.items);
    ids.extend(changed);
    let state_changed = snapshot.state_stamp > after;
    let prompt_changed = !ids.is_empty()
        || state_changed
        || snapshot
            .inputs
            .iter()
            .any(|input| input.seq_updated > after)
        || snapshot.turns.iter().any(|turn| turn.seq_updated > after)
        || snapshot
            .segments
            .iter()
            .any(|segment| segment.seq_updated > after);
    let mut items = snapshot.items;
    let approvals_changed = items.iter().any(|item| {
        matches!(
            &item.payload,
            orch_api_contract::threads::ItemPayload::Approval(_)
        )
    });
    let mut metadata = orch_engine::continuations::projection::PromptMetadata {
        summaries: Vec::new(),
        viewed_prompt: None,
    };
    let mut highest = snapshot.highest;
    let mut own = None;
    // Item-only frames retain the socket's current admission and the boundary recheck in deliver.
    // Older segments/turns may accompany a new item as its context; they do not change the prompt.
    // Their raw rows need no account/prompt projection. Changed prompt groups, other timeline rows,
    // the thread's state or an approval still use the full current personalized projection.
    if prompt_changed || approvals_changed {
        let Some(principal) = principal_of(inner, &mut tx, person).await? else {
            return Ok(Rows::Nothing);
        };
        if prompt_changed {
            metadata = orch_engine::continuations::projection::metadata(
                inner.engine()?,
                &mut tx,
                &principal,
                thread,
                projection.viewed_continuation_id,
                ids,
            )
            .await
            .map_err(Fail::other)?;
        }
        if state_changed
            && let Some(mut found) = thread_view(inner, &mut tx, &principal, thread).await?
        {
            if projection.viewed_continuation_id != projection.active_continuation_id {
                found.queue.eligibility =
                    Some(orch_api_contract::threads::QueueEligibility::Unreported);
            }
            found.my_last_read_seq = continuation_rows::reading::last_read(
                &mut tx,
                person,
                thread,
                projection.viewed_continuation_id,
            )
            .await?;
            highest = highest.max(Some(snapshot.state_stamp));
            own = Some(found);
        }
        if approvals_changed {
            crate::routes::threads::approval_items::project(
                &mut tx,
                &principal,
                thread,
                &mut items,
                inner.clock.now(),
                inner.engine()?,
            )
            .await
            .map_err(Fail::other)?;
        }
    }
    if !metadata.summaries.is_empty() || metadata.viewed_prompt.is_some() {
        highest = highest.max(Some(snapshot.seq));
    }
    let Some(highest) = highest else {
        return Ok(Rows::Nothing);
    };
    // `principal_of` admits only the socket's own user: item-only frames read no principal.
    orch_engine::notifications::decisions::project(
        &mut tx,
        person,
        &mut snapshot.turns,
        &mut items,
    )
    .await
    .map_err(Fail::other)?;
    tx.commit().await.map_err(orch_db::DbError::from)?;
    Ok(Rows::Frame(Box::new(Frame {
        data: SyncData::Thread(ThreadData {
            retained_inputs: some(snapshot.retained_inputs),
            retained_inputs_next: some(snapshot.retained_inputs_next),
            projection: snapshot.projection,
            prompt_summaries: metadata.summaries,
            viewed_prompt: metadata.viewed_prompt,
            inputs_next_after: snapshot.inputs_next_after,
            inputs_queue_revision: snapshot.inputs_queue_revision,
            complete: Some(true),
            thread: own,
            items: some(items),
            turns: some(snapshot.turns),
            inputs: some(snapshot.inputs),
            segments: some(snapshot.segments),
        }),
        highest: snapshot.seq.max(highest),
        held: snapshot.held,
    })))
}
