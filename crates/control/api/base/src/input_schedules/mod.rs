//! Guarded future-input definitions, private drafts, safe occurrence views and the API's due sweep.

use crate::key_operations::targets;

use crate::middleware::requests::ApiError;

use crate::middleware::requests::ApiResult;

use crate::middleware::authorization;

use crate::middleware::transaction_guard;

use crate::registry::Ctx;

use crate::registry::Registry;

use crate::routes::nodes::view;

use orch_access_contract::audit::AuditAction;

use orch_access_contract::key_scope::KeyResolvedTarget;

use orch_access_contract::permissions::Permission;

use orch_api_contract::common::ErrorCode;

use orch_api_contract::common::Page;

use orch_api_contract::common::PageQuery;

use orch_api_contract::input_schedules::*;

use orch_api_contract::threads::ContentPart;

use orch_api_contract::users::UserRef;

use orch_authz::Act;

use orch_authz::Caller;

use orch_authz::Policy;

use orch_authz::Principal;

use orch_db::audit;

use orch_db::audit::Actor;

use orch_db::audit::Entry;

use orch_db::audit::Origin;

use orch_db::queries::input_schedules as rows;

use orch_db::queries::storage;

use orch_db::queries::threads;

use orch_db::Conn;

use orch_db::DbError;

use orch_engine::inputs::InputRequest;

use orch_types::Id;

use orch_types::Json;

use orch_types::Seq;

use orch_types::Time;

use orch_types::new_id;

use serde::de::DeserializeOwned;

use serde_json::json;

use sqlx::Acquire;

pub use agent::install;

pub use runner::run_due;

pub use runner::start;
/// Binds the ordinary schedule metadata, authored edit and controller routes.
pub fn mount(registry: &mut Registry) {
    registry
        .creation(TopicInputScheduleCreate, creation_replay::binding())
        .on_with_operation(TopicInputScheduleList, operation::read, list)
        .on_with_initial_operation(
            TopicInputScheduleCreate,
            operation::initial_create,
            operation::create,
            create,
        )
        .on_with_operation(InputScheduleGet, operation::read, get)
        .on_with_operation(InputScheduleRunList, operation::read, runs)
        .on_with_initial_operation(
            InputScheduleUpdate,
            operation::initial_update,
            operation::update,
            update,
        )
        .on_with_operation(InputScheduleDelete, operation::delete, delete);
}

fn decode<T: DeserializeOwned>(raw: Json) -> ApiResult<T> {
    serde_json::from_value(raw).map_err(ApiError::internal)
}

fn encode<T: serde::Serialize>(value: &T) -> ApiResult<Json> {
    serde_json::to_value(value).map_err(ApiError::internal)
}

fn target(row: &rows::ScheduleRow) -> ApiResult<InputScheduleTarget> {
    decode(row.target.clone())
}

fn content(row: &rows::ScheduleRow) -> ApiResult<Vec<ContentPart>> {
    decode(row.content.clone())
}

fn timing_of(row: &rows::ScheduleRow) -> ApiResult<InputTiming> {
    decode(row.timing.clone())
}

fn name(value: &str) -> ApiResult<String> {
    let name = value.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(ApiError::invalid("name", "use 1 to 80 characters"));
    }
    Ok(name.to_owned())
}

/// Original tokens retain the session-only authoring restriction; explicit operation keys
/// use the same writer after complete current admission, never a browser reconstruction.
fn authored(ctx: &Ctx, caller: &Caller) -> ApiResult<()> {
    if !ctx.user()?.is_session()
        && caller
            .grant()
            .is_none_or(|grant| grant.requires_legacy_compatibility())
    {
        return Err(ApiError::new(
            ErrorCode::AuthSessionRequired,
            "this credential cannot author or resume future work",
        ));
    }
    Ok(())
}

async fn stamp(conn: &mut Conn, topic: Id) -> ApiResult<Seq> {
    let seq: Seq = sqlx::query_scalar(
        "UPDATE topics SET topic_seq=topic_seq+1 WHERE node_id=$1 RETURNING topic_seq",
    )
    .bind(topic)
    .fetch_optional(&mut *conn)
    .await
    .map_err(DbError::from)?
    .ok_or_else(ApiError::not_found)?;
    orch_db::sequences::notify_topic(conn, topic, seq).await?;
    Ok(seq)
}

/// Authorship survives a lost page grant, while token scopes/subtrees and suspensions still narrow it.
async fn author_reaches_destination(
    conn: &mut Conn,
    principal: &Principal,
    destination: Id,
    permission: Permission,
) -> ApiResult<bool> {
    let path: Option<Vec<Id>> = sqlx::query_scalar("SELECT path FROM nodes WHERE id=$1")
        .bind(destination)
        .fetch_optional(&mut *conn)
        .await
        .map_err(DbError::from)?;
    Ok(principal.caller().permits(permission)
        && principal.caller().reaches(path.as_deref())
        && principal
            .suspension()
            .closing(path.as_deref().unwrap_or_default())
            .is_none())
}

async fn allowed(
    conn: &mut Conn,
    principal: &Principal,
    id: Id,
    permission: Permission,
) -> ApiResult<bool> {
    match orch_authz::nodes::check(conn, principal, id, permission, Act::Use, Policy::default())
        .await
    {
        Ok(decision) => Ok(decision.is_allowed()),
        Err(
            orch_authz::Error::NotFound(_)
            | orch_authz::Error::Archived { .. }
            | orch_authz::Error::Suspended { .. },
        ) => Ok(false),
        Err(error) => Err(ApiError::internal(error)),
    }
}

async fn readable(
    conn: &mut Conn,
    principal: &Principal,
    row: &rows::ScheduleRow,
) -> ApiResult<bool> {
    let (destination, permission) = match target(row)? {
        InputScheduleTarget::Thread { thread_id } => (thread_id, Permission::ThreadView),
        InputScheduleTarget::NewThread { .. } => (row.topic_id, Permission::TopicView),
    };
    destination_permitted(conn, principal, row.author_id, destination, permission).await
}

async fn destination_permitted(
    conn: &mut Conn,
    principal: &Principal,
    author: Id,
    destination: Id,
    permission: Permission,
) -> ApiResult<bool> {
    Ok((author == principal.user()
        && author_reaches_destination(conn, principal, destination, permission).await?)
        || allowed(conn, principal, destination, permission).await?)
}

async fn controller(
    conn: &mut Conn,
    principal: &Principal,
    row: &rows::ScheduleRow,
) -> ApiResult<()> {
    let (destination, permission) = match target(row)? {
        InputScheduleTarget::Thread { thread_id } => (thread_id, Permission::ThreadInteract),
        InputScheduleTarget::NewThread { .. } => (row.topic_id, Permission::TopicManage),
    };
    if destination_permitted(conn, principal, row.author_id, destination, permission).await? {
        Ok(())
    } else {
        Err(ApiError::new(
            ErrorCode::AuthzDenied,
            "only the author or the current destination controller controls this schedule",
        ))
    }
}

async fn run_view(
    conn: &mut Conn,
    principal: &Principal,
    row: rows::RunRow,
    bounds: Option<&crate::routes::access::page::NameBounds>,
) -> ApiResult<InputScheduleRun> {
    let ids = row.thread_id.into_iter().collect::<Vec<_>>();
    let refs = match bounds {
        Some(bounds) => bounds.refs(conn, principal, &ids).await?,
        None => view::refs(conn, principal, &ids, Policy::default()).await?,
    };
    let thread = row
        .thread_id
        .and_then(|id| refs.get(&id).filter(|item| !item.redacted).cloned());
    let mut state = row.state;
    let mut reason = row.reason;
    let mut turn_id = row.turn_id;
    let mut started_at = row.started_at;
    if let Some(input) = row.input_id
        && let Some(input) = threads::input(conn, input).await?
    {
        turn_id = input.turn_id;
        if let Some(turn) = input.turn_id
            && let Some(turn) = threads::turn(conn, turn).await?
            && let Some(at) = turn.started_at
        {
            state = "started".to_owned();
            started_at = Some(at);
        }
        if input.state == "cancelled" || input.state == "failed" {
            state = "failed".to_owned();
            reason = Some(input.state_detail.unwrap_or(input.state));
        } else if input.state == "pending" && input.state_detail.is_some() {
            state = "blocked".to_owned();
            reason = input.state_detail;
        }
    }
    let outcome = row
        .outcome
        .map(decode::<InputScheduleOccurrenceOutcome>)
        .transpose()?
        .map(|mut outcome| {
            if thread.is_none() {
                outcome.accepted_input_ref = None;
            }
            outcome
        });
    Ok(InputScheduleRun {
        id: row.id,
        occurrence: row.occurrence,
        scheduled_for: row.scheduled_for.map(Time::new),
        state: decode(json!(state))?,
        thread,
        input_id: row.input_id,
        turn_id,
        reason,
        outcome,
        created_at: Time::new(row.created_at),
        started_at: started_at.map(Time::new),
    })
}

async fn present(
    conn: &mut Conn,
    principal: &Principal,
    row: rows::ScheduleRow,
) -> ApiResult<InputSchedule> {
    present_bounded(conn, principal, row, None).await
}

async fn present_bounded(
    conn: &mut Conn,
    principal: &Principal,
    row: rows::ScheduleRow,
    bounds: Option<&crate::routes::access::page::NameBounds>,
) -> ApiResult<InputSchedule> {
    let selected = target(&row)?;
    let thread = match selected {
        InputScheduleTarget::Thread { thread_id } => Some(thread_id),
        InputScheduleTarget::NewThread { .. } => None,
    };
    let ids: Vec<Id> = std::iter::once(row.topic_id).chain(thread).collect();
    let refs = match bounds {
        Some(bounds) => bounds.refs(conn, principal, &ids).await?,
        None => view::refs(conn, principal, &ids, Policy::default()).await?,
    };
    let definition = if row.author_id == principal.user() {
        Some(InputScheduleDefinition {
            target: target(&row)?,
            content: content(&row)?,
            native_action: row.native_action.clone().map(decode).transpose()?,
        })
    } else {
        None
    };
    let author: UserRef = decode(
        orch_engine::views::user_ref_json(conn, row.author_id)
            .await
            .map_err(ApiError::internal)?,
    )?;
    let last_run = match rows::runs(conn, row.id).await?.into_iter().next() {
        Some(run) => Some(run_view(conn, principal, run, bounds).await?),
        None => None,
    };
    Ok(InputSchedule {
        timing_policy: Some(InputTimingPolicy::of(&decode::<InputTiming>(
            row.timing.clone(),
        )?)),
        id: row.id,
        plan: row.plan,
        delivery: decode(json!(&row.delivery))?,
        kind: agent::metadata(&row)?.map(|_| InputScheduleKind::Agent),
        agent: agent::metadata(&row)?,
        topic: refs
            .get(&row.topic_id)
            .filter(|item| !item.redacted)
            .cloned(),
        author,
        name: row.name,
        destination: InputScheduleDestination {
            thread: thread.and_then(|id| refs.get(&id).filter(|item| !item.redacted).cloned()),
            new_thread: thread.is_none(),
        },
        definition,
        timing: decode(row.timing)?,
        state: decode(json!(row.state))?,
        next_run_at: row.next_run_at.map(Time::new),
        revision: row.revision,
        last_run,
        created_at: Time::new(row.created_at),
        updated_at: Time::new(row.updated_at),
        topic_seq: row.topic_seq,
    })
}

fn page<T>(items: Vec<T>, query: &PageQuery, id: impl Fn(&T) -> Id) -> ApiResult<Page<T>> {
    let start = match &query.cursor {
        None => 0,
        Some(cursor) => {
            let after: Id = cursor
                .parse()
                .map_err(|_| ApiError::invalid("cursor", "use the returned cursor"))?;
            items
                .iter()
                .position(|item| id(item) == after)
                .map_or(items.len(), |position| position + 1)
        }
    };
    let limit = usize::try_from(query.limit()).unwrap_or(usize::MAX);
    let more = items.len() > start.saturating_add(limit);
    let selected: Vec<T> = items.into_iter().skip(start).take(limit).collect();
    let next_cursor = if more {
        selected.last().map(|item| id(item).to_string())
    } else {
        None
    };
    Ok(Page {
        items: selected,
        next_cursor,
    })
}

/// The same metadata cut used by the initial topic snapshot and later feed updates.
pub async fn for_topic(
    conn: &mut Conn,
    principal: &Principal,
    topic: Id,
    since: Option<Seq>,
) -> ApiResult<Vec<InputSchedule>> {
    let mut items = Vec::new();
    for row in rows::topic(conn, topic, since).await? {
        if readable(conn, principal, &row).await? {
            items.push(present(conn, principal, row).await?);
        }
    }
    Ok(items)
}

/// Stored pending rows, with their exact response sources and publication identities.
pub struct PreparedThreadPending {
    pub value: ThreadPendingAgentSchedules,
    pub sources: Vec<KeyResolvedTarget>,
    pub witness: Vec<(Id, i64)>,
}

/// Uses the same stored rows and native agent-origin classifier as the topic snapshot.
/// Private definitions, people-authored work and other destinations never enter the result.
pub async fn prepare_thread_pending(
    conn: &mut Conn,
    principal: &Principal,
    topic: Id,
    thread: Id,
) -> ApiResult<PreparedThreadPending> {
    if !allowed(conn, principal, topic, Permission::TopicView).await? {
        return Err(ApiError::new(
            ErrorCode::AuthzDenied,
            "the schedule topic is not readable",
        ));
    }
    if let Some(seq) =
        orch_db::queries::thread_continuations::empty_schedule_seq(conn, topic, thread)
    {
        return Ok(PreparedThreadPending {
            value: ThreadPendingAgentSchedules {
                seq,
                items: Vec::new(),
            },
            sources: vec![targets::node(conn, topic).await?],
            witness: Vec::new(),
        });
    }
    #[derive(serde::Deserialize)]
    struct PendingLine {
        id: Id,
        author_id: Id,
        name: String,
        revision: i64,
        next_run_at: chrono::DateTime<chrono::Utc>,
        target: Json,
        definition_authority: Json,
        has_native_action: bool,
    }
    let lines: Vec<(Seq, Option<sqlx::types::Json<PendingLine>>)> = sqlx::query_as(
        "SELECT t.topic_seq, CASE WHEN pending.id IS NOT NULL THEN to_jsonb(pending) END
         FROM topics t LEFT JOIN LATERAL (
            SELECT s.id,s.author_id,s.name,s.revision,s.next_run_at,s.target,
                   s.definition_authority,(s.native_action IS NOT NULL) AS has_native_action
              FROM input_schedules s
             WHERE s.topic_id=t.node_id AND s.target->>'kind'='thread' AND s.target->>'thread_id'=$2
               AND s.state='active' AND s.deleted_at IS NULL AND s.next_run_at IS NOT NULL
               AND s.definition_authority IS NOT NULL AND jsonb_typeof(s.definition_authority)<>'array'
         ) pending ON true WHERE t.node_id=$1 ORDER BY pending.next_run_at,pending.id",
    )
    .bind(topic)
    .bind(thread.to_string())
    .fetch_all(&mut *conn)
    .await
    .map_err(DbError::from)?;
    let seq = lines.first().ok_or_else(ApiError::not_found)?.0;
    let topic_target = targets::node(conn, topic).await?;
    let mut sources = vec![topic_target.clone()];
    let mut items = Vec::new();
    let mut witness = Vec::new();
    let mut author_visibility = None;
    let mut viewer_visibility = None;
    for (_, row) in lines {
        let Some(sqlx::types::Json(row)) = row else {
            continue;
        };
        let origin = agent::pending_metadata(
            &row.definition_authority,
            row.author_id,
            row.has_native_action,
            &row.target,
        )?;
        if origin.thread_id != thread {
            continue;
        }
        // Each line has the same destination. Only authorship changes its read permission.
        let visibility = if row.author_id == principal.user() {
            &mut author_visibility
        } else {
            &mut viewer_visibility
        };
        let visible = match *visibility {
            Some(value) => value,
            None => {
                let value = destination_permitted(
                    conn,
                    principal,
                    row.author_id,
                    thread,
                    Permission::ThreadView,
                )
                .await?;
                *visibility = Some(value);
                value
            }
        };
        if !visible {
            continue;
        }
        sources.push(operation::subject_in_topic(topic_target.clone(), row.id)?);
        witness.push((row.id, row.revision));
        items.push(ThreadPendingAgentSchedule {
            id: row.id,
            name: row.name,
            state: InputScheduleState::Active,
            next_run_at: Time::new(row.next_run_at),
        });
    }
    witness.sort_unstable();
    Ok(PreparedThreadPending {
        value: ThreadPendingAgentSchedules { seq, items },
        sources,
        witness,
    })
}

async fn list(ctx: Ctx, query: InputScheduleListQuery, (): ()) -> ApiResult<Page<InputSchedule>> {
    let mut tx = ctx.app.db.begin_snapshot().await?;
    let guard = transaction_guard::check(&ctx, &mut tx).await?;
    let data = guard.operation_data::<operation::Reading>()?;
    let principal = guard.into_principal();
    let mut items = Vec::new();
    for row in &data.rows {
        let state: InputScheduleState = decode(json!(row.state))?;
        if query.state.is_some_and(|wanted| wanted != state) {
            continue;
        }
        items.push(present_bounded(&mut tx, &principal, row.clone(), Some(&data.names)).await?);
    }
    items.retain(|row| {
        query.thread_id.is_none_or(|thread| {
            !row.destination.new_thread
                && row
                    .destination
                    .thread
                    .as_ref()
                    .is_some_and(|target| target.id == thread)
                && (row.kind != Some(InputScheduleKind::Agent)
                    || row
                        .agent
                        .as_ref()
                        .is_some_and(|agent| agent.thread_id == thread))
        })
    });
    crate::collection::snapshot(
        &orch_api_contract::common::CollectionQuery {
            q: query.q,
            limit: query.page.limit,
            cursor: query.page.cursor,
        },
        &format!(
            "topic-schedules:{}:{}:{:?}:{:?}",
            ctx.user()?.id(),
            ctx.id("id")?,
            query.state,
            query.thread_id
        ),
        items,
        |row| row.id,
        |row| row.name.clone(),
        false,
    )
}

async fn get(ctx: Ctx, (): (), (): ()) -> ApiResult<InputSchedule> {
    let mut tx = ctx.app.db.begin_snapshot().await?;
    let guard = transaction_guard::check(&ctx, &mut tx).await?;
    let data = guard.operation_data::<operation::Reading>()?;
    let principal = guard.into_principal();
    let row = data.rows.first().cloned().ok_or_else(ApiError::not_found)?;
    present_bounded(&mut tx, &principal, row, Some(&data.names)).await
}

async fn runs(ctx: Ctx, query: PageQuery, (): ()) -> ApiResult<Page<InputScheduleRun>> {
    let mut tx = ctx.app.db.begin_snapshot().await?;
    let guard = transaction_guard::check(&ctx, &mut tx).await?;
    let data = guard.operation_data::<operation::Reading>()?;
    let principal = guard.into_principal();
    let mut items = Vec::new();
    for run in &data.runs {
        items.push(run_view(&mut tx, &principal, run.clone(), Some(&data.names)).await?);
    }
    page(items, &query, |row| row.id)
}

async fn record(
    conn: &mut Conn,
    row: &rows::ScheduleRow,
    actor: Actor,
    action: AuditAction,
    origin: &Origin,
    extra: Json,
    now: chrono::DateTime<chrono::Utc>,
) -> ApiResult<()> {
    let summary = match action {
        AuditAction::InputScheduleCreated => "Created a scheduled input",
        AuditAction::InputScheduleUpdated => "Changed a scheduled input",
        AuditAction::InputSchedulePaused => "Paused future inputs",
        AuditAction::InputScheduleResumed => "Resumed future inputs",
        AuditAction::InputScheduleDeleted => "Removed future inputs",
        AuditAction::InputScheduleRan => "Queued the scheduled input",
        AuditAction::InputScheduleCannotStart => "The scheduled input could not start",
        _ => action.records(),
    };
    let mut entry = Entry::new(
        actor,
        action.as_str(),
        "input_schedule",
        Some(row.id),
        summary,
    );
    entry.node_id = Some(row.topic_id);
    entry.history = true;
    if matches!(actor, Actor::Agent(_)) {
        entry.for_user_id = Some(row.author_id);
    }
    entry.details =
        json!({"schedule":row.id,"author":row.author_id,"name":row.name,"revision":row.revision});
    if let Some(extra) = extra.as_object() {
        for (key, value) in extra {
            entry.details[key] = value.clone();
        }
    }
    audit::append(conn, &entry, origin, now).await?;
    Ok(())
}

async fn creation_check(
    app: &crate::state::AppState,
    tx: &mut orch_db::Tx,
    caller: &Caller,
    row: &rows::ScheduleRow,
    operands: Option<&orch_engine::inputs::InputSourceOperands>,
) -> ApiResult<()> {
    let mut trial = tx.begin().await.map_err(DbError::from)?;
    let result = runner::validate(app, &mut trial, caller, row, operands).await;
    orch_db::pool::discard_attempt();
    trial.rollback().await.map_err(DbError::from)?;
    result.map(|_| ())
}

async fn create(
    ctx: Ctx,
    (): (),
    body: InputScheduleCreateBody,
) -> ApiResult<InputScheduleWriteResponse> {
    let (mut tx, guard) = transaction_guard::begin(&ctx).await?;
    let operands = guard.operation_data::<orch_engine::inputs::InputSourceOperands>()?;
    let principal = guard.into_principal();
    authored(&ctx, principal.caller())?;
    let now = principal.now().get();
    let next = timing::next(&body.timing, now)?;
    let mut row = rows::ScheduleRow {
        id: new_id(),
        topic_id: ctx.id("id")?,
        author_id: principal.user(),
        name: name(body.name.as_deref().unwrap_or("Scheduled input"))?,
        target: encode(&body.target)?,
        content: encode(&body.content)?,
        plan: body.plan,
        delivery: orch_engine::inputs::delivery_word(body.delivery).into(),
        native_action: body.native_action.as_ref().map(encode).transpose()?,
        definition_authority: None,
        timing: encode(&body.timing)?,
        state: "active".to_owned(),
        next_run_at: Some(next.due),
        revision: 1,
        topic_seq: 0,
        created_at: now,
        updated_at: now,
        deleted_at: None,
    };
    row.definition_authority = Some(authority::capture(&row, principal.caller())?);
    creation_check(&ctx.app, &mut tx, principal.caller(), &row, Some(&operands)).await?;
    row.topic_seq = stamp(&mut tx, row.topic_id).await?;
    rows::insert(&mut tx, &row).await?;
    storage::schedule_pins(
        &mut tx,
        row.id,
        &orch_chat::following::content_blobs(&body.content),
        now,
    )
    .await?;
    record(
        &mut tx,
        &row,
        Actor::User(principal.user()),
        orch_db::audit::action!(AuditAction::InputScheduleCreated),
        &crate::sign_in::origin(&ctx),
        json!({}),
        now,
    )
    .await?;
    orch_db::idempotency::creation::observe_with(
        &mut tx,
        Some(principal.user()),
        "input_schedule",
        row.id,
        json!({"revision":row.revision,"topic_seq":row.topic_seq,"topic":row.topic_id}),
    )
    .await?;
    let receipt = operation::receipt(&row);
    let result = operation::full(&ctx, &mut tx, principal.caller(), row).await?;
    tx.commit().await.map_err(DbError::from)?;
    Ok(match result {
        Some(row) if !ctx.key_receipt_required() => InputScheduleWriteResponse::full(row),
        _ => InputScheduleWriteResponse::Receipt(receipt),
    })
}

async fn update(
    ctx: Ctx,
    (): (),
    body: InputScheduleUpdateBody,
) -> ApiResult<InputScheduleWriteResponse> {
    let definition = operation::definition(&body);
    if body.state.is_some_and(|state| {
        !matches!(
            state,
            InputScheduleState::Active | InputScheduleState::Paused
        )
    }) {
        return Err(ApiError::invalid("state", "choose active or paused"));
    }
    let (mut tx, guard) = transaction_guard::begin(&ctx).await?;
    let prepared_operands =
        definition.then(|| guard.operation_data::<orch_engine::inputs::InputSourceOperands>());
    let principal = guard.into_principal();
    if definition || body.state == Some(InputScheduleState::Active) {
        authored(&ctx, principal.caller())?;
    }
    let now = principal.now().get();
    let mut row = rows::schedule(&mut tx, ctx.id("id")?, true)
        .await?
        .ok_or_else(ApiError::not_found)?;
    if definition && agent::metadata(&row)?.is_some() {
        return Err(ApiError::invalid(
            "definition",
            "control or cancel the agent's schedule; create a personal schedule to author another definition",
        ));
    }
    controller(&mut tx, &principal, &row).await?;
    if row.revision != body.revision {
        let mut error = ApiError::new(
            ErrorCode::ConflictStaleRevision,
            "the schedule changed since it was read",
        );
        if let Some(current) = operation::full(&ctx, &mut tx, principal.caller(), row).await? {
            error = error.with("current", current);
        }
        return Err(error);
    }
    if row.state == "deleted" {
        return Err(ApiError::not_found());
    }
    if definition && row.author_id != principal.user() {
        return Err(ApiError::new(
            ErrorCode::AuthzDenied,
            "only its author edits the prepared definition",
        ));
    }
    let previous = row.state.clone();
    operation::apply(&mut row, &body)?;
    if definition {
        row.definition_authority = Some(authority::capture(&row, principal.caller())?);
    }
    if let Some(state) = body.state {
        row.state = match state {
            InputScheduleState::Active => "active",
            _ => "paused",
        }
        .to_owned();
    }
    if definition || (previous != "active" && row.state == "active") {
        let next = timing::next(&timing_of(&row)?, now)?;
        row.next_run_at = Some(next.due);
        agent::check_resume(&mut row, now)?;
        let operands = prepared_operands.transpose()?;
        if row.state == "active" {
            creation_check(
                &ctx.app,
                &mut tx,
                principal.caller(),
                &row,
                operands.as_deref(),
            )
            .await?;
        }
    }
    if row.state != "active" {
        row.next_run_at = None;
    }
    row.revision += 1;
    row.updated_at = now;
    row.topic_seq = stamp(&mut tx, row.topic_id).await?;
    rows::update(&mut tx, &row).await?;
    storage::schedule_pins(
        &mut tx,
        row.id,
        &orch_chat::following::content_blobs(&content(&row)?),
        now,
    )
    .await?;
    if definition {
        record(
            &mut tx,
            &row,
            Actor::User(principal.user()),
            orch_db::audit::action!(AuditAction::InputScheduleUpdated),
            &crate::sign_in::origin(&ctx),
            json!({}),
            now,
        )
        .await?;
    }
    if previous != row.state {
        let action = if row.state == "active" {
            orch_db::audit::action!(AuditAction::InputScheduleResumed)
        } else {
            orch_db::audit::action!(AuditAction::InputSchedulePaused)
        };
        record(
            &mut tx,
            &row,
            Actor::User(principal.user()),
            action,
            &crate::sign_in::origin(&ctx),
            json!({}),
            now,
        )
        .await?;
    }
    let receipt = operation::receipt(&row);
    let result = operation::full(&ctx, &mut tx, principal.caller(), row).await?;
    tx.commit().await.map_err(DbError::from)?;
    Ok(match result {
        Some(row) if !ctx.key_receipt_required() => InputScheduleWriteResponse::full(row),
        _ => InputScheduleWriteResponse::Receipt(receipt),
    })
}

async fn delete(ctx: Ctx, (): (), (): ()) -> ApiResult<()> {
    let (mut tx, guard) = transaction_guard::begin(&ctx).await?;
    let principal = guard.into_principal();
    let now = principal.now().get();
    let mut row = rows::schedule(&mut tx, ctx.id("id")?, true)
        .await?
        .ok_or_else(ApiError::not_found)?;
    controller(&mut tx, &principal, &row).await?;
    if row.state != "deleted" {
        row.state = "deleted".to_owned();
        row.next_run_at = None;
        row.deleted_at = Some(now);
        row.updated_at = now;
        row.revision += 1;
        row.topic_seq = stamp(&mut tx, row.topic_id).await?;
        rows::update(&mut tx, &row).await?;
        storage::schedule_pins(&mut tx, row.id, &[], now).await?;
        record(
            &mut tx,
            &row,
            Actor::User(principal.user()),
            if agent::metadata(&row)?.is_some() {
                orch_db::audit::action!(AuditAction::ScheduleCancelled)
            } else {
                orch_db::audit::action!(AuditAction::InputScheduleDeleted)
            },
            &crate::sign_in::origin(&ctx),
            json!({}),
            now,
        )
        .await?;
    }
    tx.commit().await.map_err(DbError::from)?;
    Ok(())
}

#[path = "agent.rs"]
pub mod agent;

#[path = "authority.rs"]
pub mod authority;

#[path = "creation_replay.rs"]
pub mod creation_replay;

#[path = "cron.rs"]
pub mod cron;

#[path = "operation.rs"]
pub mod operation;

#[path = "runner.rs"]
pub mod runner;

#[path = "timing.rs"]
pub mod timing;
