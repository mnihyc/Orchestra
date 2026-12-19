//! The nodes of a whole tree for a view of it, what somebody let the caller into by name, and the topics of a project with the filters of a list.
//!
//! A tree view is every node of a root org that the caller may view, or the
//! ones that changed since a sequence they hold. The engine says which they
//! may view for all of them in the statements it takes for one. A node
//! somebody named the caller on, whose parent they cannot view, is listed
//! apart, so that it can be found without the tree above it. Document-only
//! folders use their own current Read and never become hierarchy nodes. The topics of
//! a project are filtered, ordered and paged in the database, and the ones
//! the caller may not view are dropped afterwards, a batch at a time, until
//! the page is full.

use super::hierarchy_operation as scope;
use base64::Engine as _;

use super::hierarchy_operation::PreparedTree;

use super::NodeKind;

use super::Placed;

use super::actor_name;

use super::invalid;

use super::placed;

use super::record;

use super::shown;

use super::threads_are_not_served_here;

use super::view;

use crate::key_operations::native;

use crate::key_operations::targets;

use crate::middleware::authorization::refusals;

use crate::middleware::authorization::refusals::node_kind;

use crate::middleware::requests::ApiError;

use crate::middleware::requests::ApiResult;

use crate::registry::Ctx;

use crate::registry::Registry;

use crate::routes::access::page::NameSources;

use orch_access_contract::audit::AuditAction;

use orch_access_contract::permissions::NodePermission;

use orch_access_contract::permissions::Permission;

use orch_access_contract::permissions::PermissionName;

use orch_api_contract::common::ErrorCode;

use orch_api_contract::common::HiddenItem;

use orch_api_contract::common::Listed;

use orch_api_contract::common::Page;

use orch_api_contract::common::PageQuery;

use orch_api_contract::hierarchy_sources as sources;

use orch_api_contract::hierarchy_sources::Source;

use orch_api_contract::nodes::ArchivedFilter;

use orch_api_contract::nodes::AttentionFilter;

use orch_api_contract::nodes::Node;

use orch_api_contract::nodes::NodeTagSet;

use orch_api_contract::nodes::NodeTagSetBody;

use orch_api_contract::nodes::OrgTreeGet;

use orch_api_contract::nodes::OrgTreeGetQuery;

use orch_api_contract::nodes::OrgTreeGetReply;

use orch_api_contract::nodes::OrgTreeOpenPage;

use orch_api_contract::nodes::SharedList;

use orch_api_contract::nodes::SharedListItem;

use orch_api_contract::nodes::{SharedListKind, SharedListQuery, SharedListReply};

use orch_api_contract::nodes::TREE_SYNC_MAX_CHANGES;

use orch_api_contract::nodes::Topic;

use orch_api_contract::nodes::TopicList;

use orch_api_contract::nodes::TopicListQuery;

use orch_api_contract::nodes::TopicSort;

use orch_api_contract::nodes::TopicStatus;

use orch_api_contract::nodes::TopicStatusFilter;

use orch_api_contract::nodes::TopicUpdate;

use orch_api_contract::nodes::TopicUpdateBody;

use orch_api_contract::nodes::TreeNodeChat;

use orch_api_contract::nodes::TreeNode;

use orch_api_contract::nodes::TreeThread;

use orch_api_contract::nodes::TreeTopic;

use orch_api_contract::nodes::TreeWaiting;

use orch_api_contract::users::UserRef;

use orch_authz::Caller;

use orch_authz::nodes as access;

use orch_authz::Act;

use orch_authz::Policy;

use orch_db::Conn;

use orch_db::queries::hierarchy;

use orch_db::queries::hierarchy::ArchivedMode;

use orch_db::queries::hierarchy::TopicCursor;

use orch_db::queries::hierarchy::TopicOrder;

use orch_db::queries::hierarchy::TopicQuery;

use orch_types::Id;

use serde::de::DeserializeOwned;

use serde_json::json;

use std::collections::BTreeMap;

use std::collections::BTreeSet;

use std::collections::HashMap;

use std::collections::HashSet;

use std::collections::VecDeque;
/// Binds this module's requests.
pub fn mount(registry: &mut Registry) {
    registry
        .on_snapshot_read_with_optional_operation(
            OrgTreeGet,
            native::selected::<scope::Tree>,
            org_tree,
        )
        .on_with_optional_operation(SharedList, super::shared_operation::prepare, shared)
        .on_with_optional_operation(TopicList, super::list_operation::topics, topic_list)
        .on_with_operation(TopicUpdate, super::metadata_mutation::topic, topic_update)
        .on_with_operation(NodeTagSet, super::metadata_mutation::tags, tag_set);
}

fn word<T: DeserializeOwned>(text: &str) -> Option<T> {
    serde_json::from_value(serde_json::Value::String(text.to_owned())).ok()
}

/// The nodes of an org's tree that the caller may view, whole or since a
/// sequence.
async fn org_tree(ctx: Ctx, query: OrgTreeGetQuery, (): ()) -> ApiResult<OrgTreeGetReply> {
    native::selected_read::<scope::Tree>(ctx, query, ()).await
}

#[derive(Clone, Copy)]
enum WindowAccess {
    All,
    View,
    Inspection,
}

/// Resolve names and ordinary authority before a row can become a search or continuation witness.
async fn window_rows(
    ctx: &Ctx,
    conn: &mut Conn,
    caller: &Caller,
    rows: Vec<hierarchy::TreeRow>,
    text: Option<&str>,
    access: WindowAccess,
) -> ApiResult<(
    Vec<hierarchy::TreeRow>,
    Vec<orch_access_contract::key_scope::KeyResolvedTarget>,
)> {
    if rows.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let graph =
        orch_authz::engine::Graph::load(conn, &rows.iter().map(|row| row.id).collect::<Vec<_>>())
            .await
            .map_err(ApiError::internal)?;
    let mut ids = BTreeSet::new();
    for row in &rows {
        ids.insert(row.id);
        if let Some(node) = graph.get(row.id) {
            ids.extend(node.path.iter().copied());
        }
    }
    let mut targets = BTreeMap::new();
    for id in ids {
        if let Some(target) = orch_engine::operation_scope::targets::from_node_identity(&graph, id)
            && scope::permits(
                ctx,
                caller,
                &sources::TREE,
                Source::Results,
                target.object.kind,
                &target,
            )?
        {
            targets.insert(id, target);
        }
    }
    let primary = scope::collection(Source::Results, targets.values().cloned().collect());
    let plan = native::bind_known(ctx, &sources::TREE, &[primary])?;
    let principal = native::preparation_principal(ctx, conn, caller, &plan).await?;
    let needle = text.filter(|text| !text.is_empty()).map(str::to_lowercase);
    let checked = if needle.is_some() {
        targets.keys().copied().collect::<Vec<_>>()
    } else {
        rows.iter()
            .filter(|row| targets.contains_key(&row.id))
            .map(|row| row.id)
            .collect::<Vec<_>>()
    };
    let names = access::tree_names(conn, &principal, &graph, &checked)
        .await
        .map_err(ApiError::internal)?;
    let mut selected = Vec::new();
    let mut selected_targets = Vec::new();
    for row in rows {
        let Some((_, readable)) = names.get(&row.id) else {
            continue;
        };
        let admitted = match access {
            WindowAccess::All => true,
            WindowAccess::View => *readable,
            WindowAccess::Inspection => !readable,
        };
        if row.deleted || !admitted {
            continue;
        }
        let Some(target) = targets.remove(&row.id) else {
            continue;
        };
        if let Some(needle) = &needle {
            let path = graph
                .get(row.id)
                .into_iter()
                .flat_map(|node| node.path.iter())
                .filter_map(|id| names.get(id).map(|(name, _)| name.as_str()))
                .collect::<Vec<_>>()
                .join(" / ");
            if !path.to_lowercase().contains(needle) {
                continue;
            }
        }
        selected.push(row);
        selected_targets.push(target);
    }
    Ok((selected, selected_targets))
}

/// Revealing ancestry requires current access to its target, not only to some ancestors.
async fn require_path_target(ctx: &Ctx, conn: &mut Conn, caller: &Caller, id: Id) -> ApiResult<()> {
    let graph = orch_authz::engine::Graph::load(conn, &[id])
        .await
        .map_err(ApiError::internal)?;
    let target = orch_engine::operation_scope::targets::from_node_identity(&graph, id)
        .ok_or_else(ApiError::not_found)?;
    if !scope::permits(
        ctx,
        caller,
        &sources::TREE,
        Source::Results,
        target.object.kind,
        &target,
    )? {
        return Err(ApiError::not_found());
    }
    let primary = scope::collection(Source::Results, vec![target]);
    let plan = native::bind_known(ctx, &sources::TREE, &[primary])?;
    let principal = native::preparation_principal(ctx, conn, caller, &plan).await?;
    if access::tree_names(conn, &principal, &graph, &[id])
        .await
        .map_err(ApiError::internal)?
        .contains_key(&id)
    {
        return Ok(());
    }
    Err(ApiError::not_found())
}

/// One native producer for ordinary and bounded full/incremental tree openings, with the first pages of the places a
/// branch read names in `open` (`OrgTreeGetQuery::open`): each is produced as its own branch read would be, and its
/// rows join this read's facts, so that a scoped key admits the whole answer or none of it.
pub(super) async fn org_tree_in(
    ctx: &Ctx,
    conn: &mut Conn,
    caller: &Caller,
    query: &OrgTreeGetQuery,
    opening: bool,
) -> ApiResult<(PreparedTree, Vec<native::Facts<Source>>)> {
    let open = open_places(query)?;
    let kinds = open_kinds(ctx, query)?;
    let own = OrgTreeGetQuery {
        open: None,
        open_kinds: None,
        ..query.clone()
    };
    let common = Common::default();
    let (mut prepared, mut facts) =
        org_tree_page_in(ctx, conn, caller, &own, opening, &common).await?;
    let mut done = BTreeSet::from_iter(query.parent_id);
    for id in open {
        if done.insert(id) {
            beside(
                ctx,
                conn,
                caller,
                &own,
                opening,
                &common,
                id,
                &mut prepared,
                &mut facts,
            )
            .await?;
        }
    }
    // A small tree's first visit: the places of the asked kinds, found level by level in the pages themselves, so that
    // only readable places are read. Small means the root's readable tree fits one first page, which bounds this.
    if !kinds.is_empty() && small(&prepared.reply, ctx.id("id")?) {
        let mut waiting = VecDeque::from(placed_of(&prepared.reply, &kinds));
        let mut found = 0;
        while let Some(id) = waiting.pop_front() {
            let bound = prepared.reply.page_size.unwrap_or(i64::MAX);
            if found >= bound {
                break;
            }
            if !done.insert(id) {
                continue;
            }
            found += 1;
            if let Some(page) = beside(
                ctx,
                conn,
                caller,
                &own,
                opening,
                &common,
                id,
                &mut prepared,
                &mut facts,
            )
            .await?
            {
                waiting.extend(placed_of(page, &kinds));
            }
        }
    }
    Ok((prepared, facts))
}

/// Reads the first page of `id` as its own branch read would, and adds it to `prepared` with its facts. A place this
/// reader may not open, or that is gone, is left out: its own read says why.
#[allow(
    clippy::too_many_arguments,
    reason = "one page read beside a branch takes that read's own context, query and opening, and the answer it joins"
)]
async fn beside<'a>(
    ctx: &Ctx,
    conn: &mut Conn,
    caller: &Caller,
    own: &OrgTreeGetQuery,
    opening: bool,
    common: &Common,
    id: Id,
    prepared: &'a mut PreparedTree,
    facts: &mut Vec<native::Facts<Source>>,
) -> ApiResult<Option<&'a OrgTreeGetReply>> {
    let branch = OrgTreeGetQuery {
        parent_id: Some(id),
        ..own.clone()
    };
    let (page, page_facts) = match Box::pin(org_tree_page_in(
        ctx, conn, caller, &branch, opening, common,
    ))
    .await
    {
        Ok(read) => read,
        Err(error)
            if matches!(
                error.code(),
                orch_api_contract::common::ErrorCode::NotFound
                    | orch_api_contract::common::ErrorCode::AuthzDenied
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    prepared.ids.extend(page.ids);
    prepared.visible.extend(page.visible);
    prepared.hidden.extend(page.hidden);
    prepared.docs.extend(page.docs);
    prepared.groups.extend(page.groups);
    joined(facts, page_facts);
    prepared.reply.open.push(OrgTreeOpenPage {
        parent_id: id,
        page: Box::new(page.reply),
    });
    Ok(prepared.reply.open.last().map(|open| &*open.page))
}

/// Whether the root's readable tree fits one first page, as the root's own fold says on its first page.
fn small(reply: &OrgTreeGetReply, root: Id) -> bool {
    reply
        .ancestors
        .iter()
        .chain(&reply.nodes)
        .filter_map(Listed::as_visible)
        .any(|node| {
            node.id == root && node.folded.as_ref().and_then(|fold| fold.small_tree) == Some(true)
        })
}

/// The readable places of `kinds` a page holds.
fn placed_of(reply: &OrgTreeGetReply, kinds: &[NodeKind]) -> Vec<Id> {
    reply
        .nodes
        .iter()
        .filter_map(Listed::as_visible)
        .filter(|node| kinds.contains(&node.kind))
        .map(|node| node.id)
        .collect()
}

/// The kinds a root's first page asks to be opened with it (`open_kinds`), refused beside anything else.
fn open_kinds(ctx: &Ctx, query: &OrgTreeGetQuery) -> ApiResult<Vec<NodeKind>> {
    let Some(text) = query.open_kinds.as_deref() else {
        return Ok(Vec::new());
    };
    if query.parent_id != Some(ctx.id("id")?) || query.since.is_some() || query.cursor.is_some() {
        return Err(invalid(
            "open_kinds",
            "goes only with the root's first page (parent_id set to the root)",
        ));
    }
    let mut kinds = Vec::new();
    for part in text
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        let kind: NodeKind =
            word(part).ok_or_else(|| invalid("open_kinds", "names place kinds"))?;
        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }
    Ok(kinds)
}

/// The places a branch read names in `open`, once each and in their order; refused beside anything but a branch's own
/// first page.
fn open_places(query: &OrgTreeGetQuery) -> ApiResult<Vec<Id>> {
    let Some(text) = query.open.as_deref() else {
        return Ok(Vec::new());
    };
    if query.parent_id.is_none()
        || query.since.is_some()
        || query.cursor.is_some()
        || query.path_to.is_some()
        || query.q.is_some()
        || query.kind.is_some()
        || query.below_id.is_some()
    {
        return Err(invalid(
            "open",
            "goes only with a branch's first page (parent_id)",
        ));
    }
    let mut places = Vec::new();
    for part in text
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        let id: Id = part
            .parse()
            .map_err(|_| invalid("open", "is a comma-separated list of place ids"))?;
        if !places.contains(&id) {
            places.push(id);
        }
    }
    Ok(places)
}

/// Adds a page's facts to the facts of the answer it joins, each source once.
fn joined(facts: &mut Vec<native::Facts<Source>>, page: Vec<native::Facts<Source>>) {
    for fact in page {
        let Some(held) = facts.iter_mut().find(|held| held.source == fact.source) else {
            facts.push(fact);
            continue;
        };
        for (family, targets) in fact.groups {
            match held.groups.iter_mut().find(|(known, _)| *known == family) {
                Some((_, known)) => {
                    for target in targets {
                        if !known.contains(&target) {
                            known.push(target);
                        }
                    }
                }
                None => held.groups.push((family, targets)),
            }
        }
    }
}

/// What the pages of one tree read have in common, asked of the database once however many places the read opens
/// beside its own: that the read is of the root of an org, the order its person's sidebar and the settings give, and how
/// far the tree has changed (a snapshot shows every page the same).
#[derive(Default)]
struct Common {
    root: tokio::sync::OnceCell<()>,
    order: tokio::sync::OnceCell<Option<super::tree_order::Preference>>,
    seq: tokio::sync::OnceCell<i64>,
}

/// One branch's page, a full load or a change: what `org_tree_in` answers for the query alone.
async fn org_tree_page_in(
    ctx: &Ctx,
    conn: &mut Conn,
    caller: &Caller,
    query: &OrgTreeGetQuery,
    opening: bool,
    common: &Common,
) -> ApiResult<(PreparedTree, Vec<native::Facts<Source>>)> {
    let root = ctx.id("id")?;
    common
        .root
        .get_or_try_init(|| async {
            let (place, kind) = placed(conn, root).await?;
            let is_root = hierarchy::org(conn, root)
                .await?
                .is_some_and(|org| org.parent_id.is_none());
            if kind != NodeKind::Org || !is_root || place.org != root {
                return Err(ApiError::not_found());
            }
            Ok(())
        })
        .await?;
    let scoped = query.parent_id.is_some()
        || query.path_to.is_some()
        || query.q.is_some()
        || query.kind.is_some()
        || query.below_id.is_some()
        || query.include_threads == Some(false)
        || query.sort.is_some();
    let mut parent_kind = None;
    for (position, id) in [query.parent_id, query.path_to, query.below_id]
        .into_iter()
        .enumerate()
    {
        let Some(id) = id else { continue };
        let (at, kind) = placed(conn, id).await?;
        if at.org != root {
            return Err(ApiError::not_found());
        }
        if position == 0 {
            parent_kind = Some(kind);
        }
    }
    if query.since.is_some() && (query.cursor.is_some() || query.limit.is_some() || scoped) {
        return Err(invalid(
            "since",
            "cannot be combined with a snapshot selector",
        ));
    }
    if query.path_to.is_some()
        && (query.parent_id.is_some()
            || query.q.is_some()
            || query.kind.is_some()
            || query.below_id.is_some()
            || query.cursor.is_some()
            || query.include_threads == Some(false)
            || query.sort.is_some())
    {
        return Err(invalid(
            "path_to",
            "cannot be combined with a directory or search",
        ));
    }
    let path = if let Some(id) = query.path_to {
        Box::pin(require_path_target(ctx, conn, caller, id)).await?;
        Some(
            hierarchy::node(conn, id)
                .await?
                .ok_or_else(ApiError::not_found)?
                .path,
        )
    } else {
        None
    };
    let limit = if let Some(limit) = query.limit {
        i64::from(limit)
    } else if scoped {
        let parent = query.parent_id.unwrap_or(root);
        orch_settings::get::<i64>(
            conn,
            orch_settings::Place::Node(parent),
            orch_settings_contract::registry::keys::NAVIGATION_TREE_PAGE_SIZE,
        )
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::internal("the hierarchy page size has no value"))?
    } else {
        TREE_SYNC_MAX_CHANGES
    };
    if limit < 1 {
        return Err(invalid("limit", "must be positive"));
    }
    let preference = common
        .order
        .get_or_try_init(|| super::tree_order::preference(conn, caller.user(), root, query))
        .await?;
    let ordered = super::tree_order::resolve(preference.as_ref(), parent_kind, query)?;
    let branch = orch_types::Hash::of(
        &serde_json::to_vec(&(
            query.parent_id,
            query.path_to,
            &query.q,
            query.kind,
            query.below_id,
            query.include_threads.unwrap_or(true),
            ordered.revision,
        ))
        .map_err(ApiError::internal)?,
    )
    .to_string();
    let (seq, after) = if let Some(cursor) = query.cursor.as_deref() {
        let bad = || invalid("cursor", "is not a cursor of this tree");
        let parts: Vec<&str> = cursor.split('|').collect();
        if parts.len() != 5
            || parts[0] != root.to_string()
            || parts[1] != caller.user().to_string()
            || parts[3] != branch
        {
            return Err(bad());
        }
        let seq: i64 = parts[2].parse().map_err(|_| bad())?;
        if seq < 0 {
            return Err(bad());
        }
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(parts[4])
            .map_err(|_| bad())?;
        let progress: hierarchy::order::Progress =
            serde_json::from_slice(&bytes).map_err(|_| bad())?;
        if ordered.native.by == hierarchy::order::By::Changed
            && !progress.inspection
            && progress.activity.is_none()
        {
            return Err(bad());
        }
        if ordered.native.by == hierarchy::order::By::Custom {
            Box::pin(require_path_target(ctx, conn, caller, progress.id)).await?;
            if hierarchy::node(conn, progress.id)
                .await?
                .is_none_or(|node| node.parent_id != progress.parent)
            {
                return Err(bad());
            }
        }
        (seq, Some(progress))
    } else {
        let seq = common
            .seq
            .get_or_try_init(|| hierarchy::tree_seq(conn, root))
            .await?;
        (*seq, None)
    };
    let mut selected_targets = Vec::new();
    let mut inspected_cursor = BTreeSet::new();
    let mut rows = if query.since.is_some() {
        let rows = hierarchy::tree(conn, root, query.since, TREE_SYNC_MAX_CHANGES + 1).await?;
        if i64::try_from(rows.len()).unwrap_or(i64::MAX) > TREE_SYNC_MAX_CHANGES {
            return Ok((
                PreparedTree {
                    reply: OrgTreeGetReply {
                        ordering: None,
                        settings: None,
                        ancestors: Vec::new(),
                        feed: None,
                        page_size: None,
                        seq,
                        since: query.since,
                        complete: false,
                        next_cursor: None,
                        nodes: Vec::new(),
                        open: Vec::new(),
                    },
                    ids: BTreeSet::new(),
                    visible: BTreeSet::new(),
                    hidden: BTreeSet::new(),
                    docs: BTreeSet::new(),
                    groups: BTreeSet::new(),
                },
                vec![
                    scope::collection(Source::Results, Vec::new()),
                    scope::collection(Source::Names, Vec::new()),
                    scope::collection(Source::Settings, Vec::new()),
                    scope::collection(Source::Groups, Vec::new()),
                ],
            ));
        }
        let (rows, targets) = scope::selected_rows(ctx, conn, caller, rows).await?;
        selected_targets.extend(targets);
        rows
    } else {
        let mut selected = Vec::new();
        let mut position = after;
        let mut inspection = position.as_ref().is_some_and(|key| key.inspection);
        'pages: loop {
            let kind = match query.kind {
                Some(NodeKind::Org) => Some("org"),
                Some(NodeKind::Project) => Some("project"),
                Some(NodeKind::Topic) => Some("topic"),
                Some(NodeKind::Thread) => Some("thread"),
                None => None,
            };
            let inspect_order = hierarchy::order::Order {
                by: hierarchy::order::By::Name,
                locale: ordered.native.locale,
                ..Default::default()
            };
            let active_order = if inspection {
                &inspect_order
            } else {
                &ordered.native
            };
            let batch = hierarchy::tree_window(
                conn,
                root,
                query.parent_id,
                position.as_ref(),
                if path.is_some() {
                    i64::MAX
                } else {
                    limit.saturating_add(1)
                },
                &hierarchy::TreeSelector {
                    text: query.q.as_deref(),
                    kind,
                    below: query.below_id,
                    ids: path.as_deref(),
                    exclude_threads: query.include_threads == Some(false),
                    order: Some(active_order),
                    progress: None,
                },
            )
            .await?;
            let exhausted = i64::try_from(batch.len()).unwrap_or(i64::MAX) <= limit;
            if let Some(last) = batch.last() {
                position = Some(hierarchy::order::Progress::row(
                    last,
                    active_order.by,
                    inspection,
                ));
            }
            let (batch, targets) = Box::pin(window_rows(
                ctx,
                conn,
                caller,
                batch,
                query.q.as_deref(),
                if inspection {
                    WindowAccess::Inspection
                } else if ordered.native.by == hierarchy::order::By::Changed {
                    WindowAccess::View
                } else {
                    WindowAccess::All
                },
            ))
            .await?;
            for (row, target) in batch.into_iter().zip(targets) {
                if inspection {
                    inspected_cursor.insert(row.id);
                }
                selected.push(row);
                selected_targets.push(target);
                if path.is_none() && i64::try_from(selected.len()).unwrap_or(i64::MAX) > limit {
                    break 'pages;
                }
            }
            if exhausted || path.is_some() {
                if exhausted
                    && path.is_none()
                    && ordered.native.by == hierarchy::order::By::Changed
                    && !inspection
                {
                    inspection = true;
                    position = None;
                    continue;
                }
                break;
            }
        }
        selected
    };
    let next_cursor = if query.since.is_none()
        && path.is_none()
        && i64::try_from(rows.len()).unwrap_or(i64::MAX) > limit
    {
        rows.truncate(usize::try_from(limit).unwrap_or(0));
        rows.last()
            .map(|row| {
                let key = hierarchy::order::Progress::row(
                    row,
                    ordered.native.by,
                    inspected_cursor.contains(&row.id),
                );
                let bytes = serde_json::to_vec(&key).map_err(ApiError::internal)?;
                Ok::<String, ApiError>(format!(
                    "{root}|{}|{seq}|{branch}|{}",
                    caller.user(),
                    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
                ))
            })
            .transpose()?
    } else {
        None
    };
    let result_ids = rows.iter().map(|row| row.id).collect::<HashSet<_>>();
    if scoped && path.is_none() {
        let ids = rows
            .iter()
            .map(|row| row.id)
            .chain(query.parent_id)
            .collect::<Vec<_>>();
        let ancestors = hierarchy::with_ancestors(conn, &ids)
            .await?
            .into_iter()
            .filter(|row| !result_ids.contains(&row.id))
            .map(|row| row.id)
            .collect::<Vec<_>>();
        let native = hierarchy::tree_window(
            conn,
            root,
            None,
            None,
            i64::MAX,
            &hierarchy::TreeSelector {
                ids: Some(&ancestors),
                ..Default::default()
            },
        )
        .await?;
        let (ancestors, targets) = scope::selected_rows(ctx, conn, caller, native).await?;
        rows.extend(ancestors);
        selected_targets.extend(targets);
    }
    let fold_parents = if scoped && path.is_none() {
        result_ids
            .iter()
            .copied()
            .chain(query.parent_id.filter(|_| query.cursor.is_none()))
            .collect::<HashSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let folded = super::tree_fold::prepare(
        ctx,
        conn,
        caller,
        super::tree_fold::Read {
            root,
            parents: &fold_parents,
            limit,
            opening,
        },
        &rows,
    )
    .await?;
    let mut selected_ids = selected_targets
        .iter()
        .filter_map(|target| target.object.id)
        .collect::<BTreeSet<_>>();
    for (id, target) in folded.nodes {
        if selected_ids.insert(id) {
            selected_targets.push(target);
        }
    }
    let all_ids = selected_targets
        .iter()
        .filter_map(|target| target.object.id)
        .collect::<BTreeSet<_>>();
    let primary = scope::collection(Source::Results, selected_targets);
    let group_facts =
        scope::collection(Source::Groups, folded.group_targets.into_values().collect());
    let plan = native::bind_known(ctx, &sources::TREE, &[primary.clone(), group_facts.clone()])?;
    let principal = native::preparation_principal(ctx, conn, caller, &plan).await?;
    let fold_visible = folded.visible;
    let mut folds = folded.folds;
    let groups = folded.groups;
    let ids: Vec<Id> = rows.iter().map(|row| row.id).collect();
    let readable_docs = super::tree_docs::readable(conn, &principal, &ids)
        .await
        .map_err(ApiError::internal)?;
    let listed: HashMap<Id, access::Listed> = access::holding(
        conn,
        &principal,
        &ids,
        PermissionName::OfNode(NodePermission::View),
        Act::Use,
        Policy::default(),
    )
    .await
    .map_err(ApiError::internal)?
    .into_iter()
    .map(|each| (each.id, each))
    .collect();
    // A private node the caller administers and may not view is its minimal row.
    let unseen = unviewed(&rows, &listed);
    let managed = if unseen.is_empty() {
        Vec::new()
    } else {
        access::holding(
            conn,
            &principal,
            &unseen,
            PermissionName::Exact(Permission::AccessManage),
            Act::Use,
            Policy::default(),
        )
        .await
        .map_err(ApiError::internal)?
    };
    let people = refusals::user_refs(conn, &owners_of(&rows, &managed)).await?;
    let mut hidden = hidden_rows(&rows, &managed, &people);
    let admin_ids: Vec<Id> = listed
        .values()
        .filter_map(|each| each.admin_access.and_then(|reach| reach.place.node()))
        .collect();
    let prepared_settings = if !scoped && query.since.is_none() && query.cursor.is_none() {
        let target = targets::node(conn, root).await?;
        if scope::permits(
            ctx,
            caller,
            &sources::TREE,
            Source::Settings,
            target.object.kind,
            &target,
        )? {
            match crate::routes::settings::readers::prepare_settings(conn, &principal, root).await {
                Ok(value) => Some((value, target)),
                Err(error) if error.problem.status == 403 => None,
                Err(error) => return Err(error),
            }
        } else {
            None
        }
    } else {
        None
    };
    let mut wanted = NameSources::default();
    wanted.nodes.extend(admin_ids.iter().copied());
    if let Some((settings, _)) = &prepared_settings {
        wanted.nodes.extend(settings.source_nodes());
    }
    let address_ids = rows
        .iter()
        .filter(|row| row.address.is_some() && !row.deleted && listed.contains_key(&row.id))
        .map(|row| row.id)
        .collect::<Vec<_>>();
    let graph = orch_authz::engine::Graph::load(conn, &address_ids)
        .await
        .map_err(ApiError::internal)?;
    let address_sources = address_ids
        .iter()
        .map(|id| {
            (
                *id,
                graph
                    .get(*id)
                    .into_iter()
                    .flat_map(|n| n.path.iter())
                    .filter(|ancestor| {
                        graph
                            .get(**ancestor)
                            .is_some_and(|n| n.kind == orch_access_contract::roles::NodeKind::Org)
                    })
                    .copied()
                    .collect::<BTreeSet<_>>(),
            )
        })
        .collect::<HashMap<_, _>>();
    wanted
        .nodes
        .extend(address_sources.values().flatten().copied());
    let (names, name_facts) =
        scope::names(ctx, conn, &principal, caller, &sources::TREE, wanted).await?;
    let admin_refs = names.qualified_refs(conn, &principal, &admin_ids).await?;
    let hidden_ids = hidden.keys().copied().collect::<BTreeSet<_>>();
    let mut visible = rows
        .iter()
        .filter(|row| !row.deleted && listed.contains_key(&row.id))
        .map(|row| row.id)
        .collect::<BTreeSet<_>>();
    visible.extend(fold_visible);
    let docs = readable_docs
        .iter()
        .filter(|id| visible.contains(id))
        .copied()
        .collect::<BTreeSet<_>>();
    let waiting_threads: Vec<Id> = rows
        .iter()
        .filter(|row| {
            row.kind == "thread"
                && !row.deleted
                && !row.archived
                && row.pending_approvals > 0
                && listed.contains_key(&row.id)
        })
        .map(|row| row.id)
        .collect();
    let waiting =
        super::tree_work::waiting(conn, &principal, &waiting_threads, ctx.now, &ctx.app.engine)
            .await?;
    let display_ids: Vec<Id> = rows
        .iter()
        .filter(|row| row.kind == "thread" && !row.deleted && listed.contains_key(&row.id))
        .map(|row| row.id)
        .collect();
    let displays = orch_engine::views::thread_displays(
        conn,
        &display_ids,
        Some(caller.user()),
        principal.now(),
    )
    .await
    .map_err(ApiError::internal)?;
    let nodes: Vec<Listed<TreeNode>> = rows
        .into_iter()
        .filter_map(|row| {
            let kind = node_kind(&row.kind)?;
            if let Some(minimal) = hidden.remove(&row.id) {
                return Some(Listed::hidden(minimal));
            }
            let Some(each) = listed.get(&row.id).filter(|_| !row.deleted) else {
                // Changed since the caller last looked, and not theirs to see
                // now: the view drops it, and learns no more than that.
                return query.since.map(|_| Listed::visible(gone(&row, kind)));
            };
            Some(Listed::visible(TreeNode {
                folded: folds.remove(&row.id),
                activity_at: Some(orch_types::Time::new(row.activity_at)),
                admin_access: each
                    .admin_access
                    .and_then(|place| view::admin_access(place, &admin_refs)),
                participating: each.participating,
                address: if names.limited
                    && address_sources
                        .get(&row.id)
                        .is_some_and(|ids| !ids.is_subset(&names.nodes))
                {
                    None
                } else {
                    row.address.clone()
                },
                id: row.id,
                kind,
                parent_id: row.parent_id,
                name: each.name.clone(),
                color: row.color.and_then(|color| u32::try_from(color).ok()),
                custom_color: row.custom_color.clone(),
                docs: if readable_docs.contains(&row.id) {
                    row.docs
                } else {
                    0
                },
                docs_seq: if readable_docs.contains(&row.id) {
                    row.docs_seq
                } else {
                    0
                },
                shortcuts: row.shortcuts,
                archived: each.archived,
                restricted: each.restricted,
                deleted: false,
                tree_seq: row.tree_seq,
                topic: (kind == NodeKind::Topic).then(|| TreeTopic {
                    status: if row.topic_status.as_deref() == Some("done") {
                        TopicStatus::Done
                    } else {
                        TopicStatus::Open
                    },
                    tag_ids: row.tag_ids.clone(),
                }),
                thread: (kind == NodeKind::Thread)
                    .then(|| thread_of(&row, waiting.get(&row.id), displays.get(&row.id)))
                    .flatten(),
                chat: TreeNodeChat {
                    id: row.chat_id.unwrap_or_else(Id::nil),
                    seq: row
                        .chat_id
                        .filter(|id| groups.contains(id))
                        .map(|_| row.chat_seq),
                },
            }))
        })
        .collect();
    let (mut nodes, ancestors): (Vec<_>, Vec<_>) = nodes.into_iter().partition(|row| match row {
        Listed::Visible(row) => result_ids.contains(&row.content.id),
        Listed::Hidden(row) => result_ids.contains(&row.id),
    });
    if let Some(path) = &path {
        nodes.sort_by_key(|row| {
            path.iter().position(|id| match row {
                Listed::Visible(row) => *id == row.content.id,
                Listed::Hidden(row) => *id == row.id,
            })
        });
    }
    let feed = scoped.then(|| {
        orch_realtime_contract::feeds::Feed::DocumentTree(
            orch_realtime_contract::document_tree::DocumentTreeView::Hierarchy {},
        )
        .to_string()
    });
    let (settings, settings_facts) = match prepared_settings {
        Some((prepared, target)) => (
            Some(
                crate::routes::settings::readers::show_settings(
                    ctx, conn, &principal, &prepared, &names,
                )
                .await?,
            ),
            scope::collection(Source::Settings, vec![target]),
        ),
        None => (None, scope::collection(Source::Settings, Vec::new())),
    };
    Ok((
        PreparedTree {
            reply: OrgTreeGetReply {
                ordering: ordered.metadata(&nodes, &ancestors),
                settings,
                ancestors,
                feed,
                page_size: query.since.is_none().then_some(limit),
                seq,
                since: query.since,
                complete: next_cursor.is_none(),
                next_cursor,
                nodes,
                open: Vec::new(),
            },
            ids: all_ids,
            visible,
            hidden: hidden_ids,
            docs,
            groups,
        },
        vec![primary, name_facts, settings_facts, group_facts],
    ))
}

/// The live nodes of `rows` that the caller may not view: those an admin of a place above may still
/// be shown as minimal rows.
pub(crate) fn unviewed(
    rows: &[hierarchy::TreeRow],
    viewable: &HashMap<Id, access::Listed>,
) -> Vec<Id> {
    rows.iter()
        .filter(|row| !row.deleted && !viewable.contains_key(&row.id))
        .map(|row| row.id)
        .collect()
}
orch_api_base::__api_bind_89b9752c11!();

/// The first owners of the nodes the caller administers among `rows`, to be named on their rows.
pub(crate) fn owners_of(rows: &[hierarchy::TreeRow], managed: &[access::Listed]) -> Vec<Id> {
    let mut owners: Vec<Id> = rows
        .iter()
        .filter(|row| managed.iter().any(|each| each.id == row.id))
        .map(|row| row.owner_id)
        .collect();
    owners.sort_unstable();
    owners.dedup();
    owners
}
orch_api_base::__api_bind_610ad28454!();

/// The minimal rows of the nodes the caller administers and may not view, by id: what places each in
/// the tree (its parent, kind and name), its first owner, and that it is private; nothing of its
/// content, work, counts, tags or activity.
pub(crate) fn hidden_rows(
    rows: &[hierarchy::TreeRow],
    managed: &[access::Listed],
    people: &HashMap<Id, UserRef>,
) -> HashMap<Id, HiddenItem> {
    managed
        .iter()
        .filter_map(|each| {
            let row = rows.iter().find(|row| row.id == each.id)?;
            Some((
                row.id,
                HiddenItem {
                    id: row.id,
                    parent_id: row.parent_id,
                    kind: row.kind.clone(),
                    name: each.name.clone(),
                    owner: people.get(&row.owner_id).cloned(),
                    content_hidden: true,
                    private: true,
                },
            ))
        })
        .collect()
}
orch_api_base::__api_bind_0890f40f66!();

/// What a tree view says of a thread, from the columns that hold it.
pub(crate) fn thread_of(
    row: &hierarchy::TreeRow,
    waiting: Option<&TreeWaiting>,
    display: Option<&orch_api_contract::threads::ThreadDisplay>,
) -> Option<TreeThread> {
    Some(TreeThread {
        display: Box::new(display.cloned()?),
        attention: row
            .attention
            .clone()
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or_default(),
        state: word(row.state.as_deref()?)?,
        blocked_reason: row.blocked_reason.as_deref().and_then(word),
        blocked_cause: super::tree_work::blocked_cause(
            row.state.as_deref(),
            row.blocked_reason.as_deref(),
            row.blocked_detail.as_deref(),
        ),
        waiting: waiting.copied(),
        pending_approvals: row.pending_approvals,
        activity_seq: row.activity_seq.unwrap_or_default(),
        last_activity_at: row.last_activity_at.map(orch_types::Time::new),
    })
}
orch_api_base::__api_bind_a30b746301!();

/// A node of a tree that changed and that the caller is not shown now: it
/// is marked deleted, with nothing else of it.
fn gone(row: &hierarchy::TreeRow, kind: NodeKind) -> TreeNode {
    TreeNode {
        folded: None,
        activity_at: None,
        admin_access: None,
        participating: false,
        address: None,
        id: row.id,
        kind,
        parent_id: row.parent_id,
        name: String::new(),
        color: None,
        custom_color: None,
        docs: 0,
        docs_seq: 0,
        shortcuts: 0,
        archived: false,
        restricted: false,
        deleted: true,
        tree_seq: row.tree_seq,
        topic: None,
        thread: None,
        chat: TreeNodeChat {
            id: row.chat_id.unwrap_or_else(Id::nil),
            seq: None,
        },
    }
}

/// Stable descending tie order: hierarchy node, document folder, text document.
#[derive(
    Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub(super) enum SharedKind {
    Document,
    Folder,
    Node,
}

impl SharedKind {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Node => "node",
            Self::Folder => "document_container",
            Self::Document => "document",
        }
    }
}

/// One scanned identity in the merged creation-time order; no hidden name is retained here.
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
pub(super) struct SharedCandidate {
    pub(super) id: Id,
    pub(super) at: chrono::DateTime<chrono::Utc>,
    pub(super) kind: SharedKind,
}

pub(super) fn shared_cursor(
    query: &SharedListQuery,
    user: Id,
) -> ApiResult<Option<SharedCandidate>> {
    crate::collection::after(
        &query.collection(),
        &format!("shared:{user}:{:?}", query.kind),
    )
}

fn shared_name<K>(
    base: &orch_api_contract::nodes::NodeBase<K>,
) -> (&str, &str, &[orch_api_contract::nodes::NodeRef]) {
    (&base.name, &base.description, &base.path)
}

pub(super) fn shared_matches(item: &SharedListItem, query: &SharedListQuery) -> bool {
    let (kind, (name, description, path)) = match item {
        SharedListItem::Node(node) => match node.as_ref() {
            orch_api_contract::nodes::Node::Org(row) => {
                (SharedListKind::Org, shared_name(&row.base))
            }
            orch_api_contract::nodes::Node::Project(row) => {
                (SharedListKind::Project, shared_name(&row.base))
            }
            orch_api_contract::nodes::Node::Topic(row) => {
                (SharedListKind::Topic, shared_name(&row.base))
            }
            orch_api_contract::nodes::Node::Thread(row) => {
                (SharedListKind::Thread, shared_name(&row.base))
            }
        },
        SharedListItem::Document { document, path, .. } => (
            SharedListKind::Document,
            (document.title.as_str(), "", path.as_slice()),
        ),
        SharedListItem::DocumentContainer { folder, path, .. } => (
            SharedListKind::DocumentContainer,
            (folder.name.as_deref().unwrap_or(""), "", path.as_slice()),
        ),
    };
    if query.kind.is_some_and(|wanted| wanted != kind) {
        return false;
    }
    if query.q.as_deref().is_none_or(|q| q.trim().is_empty()) {
        return true;
    }
    let visible_path = path
        .iter()
        .filter(|part| !part.redacted)
        .filter_map(|part| part.name.as_deref())
        .collect::<Vec<_>>()
        .join(" ");
    orch_db::queries::search::Query::parse(query.q.as_deref().unwrap_or(""))
        .matches(&format!("{name} {description} {visible_path}"))
}

async fn shared(ctx: Ctx, query: SharedListQuery, (): ()) -> ApiResult<SharedListReply> {
    super::shared_operation::read(ctx, query).await
}

/// The original two native candidate producers and stable union ordering.
pub(super) async fn shared_candidates(
    conn: &mut orch_db::Conn,
    principal: &orch_authz::Principal,
    now: chrono::DateTime<chrono::Utc>,
    before: Option<SharedCandidate>,
    limit: u32,
) -> ApiResult<Vec<SharedCandidate>> {
    let boundary = before.map(|last| (last.at, last.id));
    let mut candidates: Vec<_> = hierarchy::named_for(
        conn,
        principal.user(),
        principal.groups(),
        principal.member_of(),
        now,
        boundary,
        i64::from(limit) + 1,
    )
    .await?
    .into_iter()
    .map(|(id, at)| SharedCandidate {
        id,
        at,
        kind: SharedKind::Node,
    })
    .collect();
    let holders = orch_authz::holders::held(conn, principal.user(), orch_types::Time::new(now))
        .await
        .map_err(ApiError::internal)?;
    candidates.extend(
        orch_db::queries::shared::documents(
            conn,
            &orch_db::queries::shared::DocumentQuery {
                user: principal.user(),
                held: &holders.held,
                at: now,
                before: boundary,
                after_kind: before.map_or("node", |last| last.kind.name()),
                limit: i64::from(limit) + 1,
            },
        )
        .await?
        .into_iter()
        .map(|entry| SharedCandidate {
            id: entry.id,
            at: entry.created_at,
            kind: if entry.kind == "document" {
                SharedKind::Document
            } else {
                SharedKind::Folder
            },
        }),
    );
    candidates.sort_by(|one, other| {
        other
            .at
            .cmp(&one.at)
            .then(other.id.cmp(&one.id))
            .then(other.kind.cmp(&one.kind))
    });
    Ok(candidates)
}

/// The original account visibility, parent suppression and native DTO producers.
pub(super) async fn shared_items(
    conn: &mut orch_db::Conn,
    principal: &orch_authz::Principal,
    now: chrono::DateTime<chrono::Utc>,
    candidates: &[SharedCandidate],
    names: Option<&crate::routes::access::page::NameBounds>,
) -> ApiResult<Vec<SharedListItem>> {
    let ids: Vec<Id> = candidates
        .iter()
        .filter(|candidate| candidate.kind == SharedKind::Node)
        .map(|candidate| candidate.id)
        .collect();
    let nodes = view::visible(conn, principal, &ids, now, Policy::default()).await?;
    let parents: Vec<Id> = nodes
        .iter()
        .filter_map(view::parent_of)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let seen_parents: HashSet<Id> = access::holding(
        conn,
        principal,
        &parents,
        PermissionName::OfNode(NodePermission::View),
        Act::Use,
        Policy::default(),
    )
    .await
    .map_err(ApiError::internal)?
    .into_iter()
    .map(|each| each.id)
    .collect();
    let mut nodes: HashMap<_, _> = nodes
        .into_iter()
        .filter(|node| view::parent_of(node).is_none_or(|parent| !seen_parents.contains(&parent)))
        .map(|node| (super::node_id(&node), SharedListItem::Node(Box::new(node))))
        .collect();
    let ids: Vec<_> = candidates
        .iter()
        .filter(|candidate| candidate.kind != SharedKind::Node)
        .map(|candidate| candidate.id)
        .collect();
    let mut documents = shared_documents(conn, principal, &ids, now, names).await?;
    let items = candidates
        .iter()
        .filter_map(|candidate| {
            if candidate.kind == SharedKind::Node {
                nodes.remove(&candidate.id)
            } else {
                documents.remove(&(candidate.kind, candidate.id))
            }
        })
        .collect();
    Ok(items)
}

/// The unchanged ordinary union window. Scope adapters use the same selectors.
pub(super) async fn shared_in(
    conn: &mut orch_db::Conn,
    principal: &orch_authz::Principal,
    now: chrono::DateTime<chrono::Utc>,
    query: &SharedListQuery,
) -> ApiResult<SharedListReply> {
    let mut before = shared_cursor(query, principal.user())?;
    let limit = query.limit();
    let wanted = usize::try_from(limit).map_err(ApiError::internal)?;
    let mut selected = Vec::new();
    let mut shown = HashMap::new();
    loop {
        let mut candidates = shared_candidates(conn, principal, now, before, limit).await?;
        candidates.truncate(wanted + 1);
        let Some(last) = candidates.last().copied() else {
            break;
        };
        before = Some(last);
        let items = shared_items(conn, principal, now, &candidates, None).await?;
        let keyed = |item: &SharedListItem| match item {
            SharedListItem::Node(node) => (SharedKind::Node, super::node_id(node)),
            SharedListItem::Document { document, .. } => (SharedKind::Document, document.id),
            SharedListItem::DocumentContainer { folder, .. } => (SharedKind::Folder, folder.id),
        };
        shown.extend(
            items
                .into_iter()
                .filter(|item| shared_matches(item, query))
                .map(|item| (keyed(&item), item)),
        );
        selected.extend(
            candidates
                .into_iter()
                .filter(|row| !query.filtered() || shown.contains_key(&(row.kind, row.id))),
        );
        if selected.len() > wanted || !query.filtered() {
            break;
        }
    }
    let partial = selected.len() > wanted;
    selected.truncate(wanted);
    let next_cursor = if partial {
        selected
            .last()
            .map(|last| shared_cursor_text(principal.user(), *last, query))
            .transpose()?
    } else {
        None
    };
    let items = selected
        .into_iter()
        .filter_map(|row| shown.remove(&(row.kind, row.id)))
        .collect();
    Ok(SharedListReply {
        partial,
        next_cursor,
        items,
    })
}

pub(super) fn shared_cursor_text(
    user: Id,
    last: SharedCandidate,
    query: &SharedListQuery,
) -> ApiResult<String> {
    crate::collection::cursor(
        &query.collection(),
        &format!("shared:{user}:{:?}", query.kind),
        last,
    )
}

/// Project both document-domain kinds through their one native permission frame.
pub(super) async fn shared_documents(
    conn: &mut orch_db::Conn,
    principal: &orch_authz::Principal,
    ids: &[Id],
    now: chrono::DateTime<chrono::Utc>,
    names: Option<&crate::routes::access::page::NameBounds>,
) -> ApiResult<HashMap<(SharedKind, Id), SharedListItem>> {
    use orch_access_contract::permissions::ObjectKind;
    use orch_api_contract::document_tree::{DocumentContainerMark, DocumentContainerRef};
    use orch_api_contract::documents::DocumentMark;
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let readable: Vec<_> = orch_authz::documents::listed(conn, principal, ids, Policy::default())
        .await
        .map_err(ApiError::internal)?
        .into_iter()
        .filter(|listed| !listed.document.deleted && listed.holds(Permission::DocView))
        .collect();
    if readable.is_empty() {
        return Ok(HashMap::new());
    }
    let nodes: Vec<_> = readable.iter().map(|listed| listed.document.node).collect();
    let paths = match names {
        Some(names) => {
            view::ways_with_name_sources(conn, principal, &nodes, Policy::default(), &names.nodes)
                .await?
        }
        None => view::ways(conn, principal, &nodes, Policy::default()).await?,
    };
    let admin_ids: Vec<_> = readable
        .iter()
        .filter_map(|listed| listed.admin_access.and_then(|reach| reach.place.node()))
        .collect();
    let admin_refs = match names {
        Some(names) => names.qualified_refs(conn, principal, &admin_ids).await?,
        None => view::qualified_refs(conn, principal, &admin_ids, Policy::default()).await?,
    };
    let mut result = HashMap::new();
    let mut text = HashMap::new();
    for listed in readable {
        if listed.document.kind == ObjectKind::Document {
            text.insert(listed.document.id, listed);
            continue;
        }
        if listed.document.kind != ObjectKind::DocumentContainer {
            continue;
        }
        let admin_access = listed
            .admin_access
            .and_then(|reach| view::admin_access(reach, &admin_refs));
        let folder = listed.document;
        result.insert(
            (SharedKind::Folder, folder.id),
            SharedListItem::DocumentContainer {
                kind: DocumentContainerMark::DocumentContainer,
                folder: DocumentContainerRef {
                    id: folder.id,
                    kind: DocumentContainerMark::DocumentContainer,
                    name: Some(folder.title),
                    redacted: false,
                },
                path: paths.get(&folder.node).cloned().unwrap_or_default(),
                participating: listed.participating,
                admin_access,
            },
        );
    }
    if text.is_empty() {
        return Ok(result);
    }
    // Ordinary work remains in its browsable place. Shared supplies the entrance
    // for a directly readable document whose containing place is unavailable.
    let places: Vec<_> = text.values().map(|listed| listed.document.node).collect();
    let visible: HashSet<_> = access::holding(
        conn,
        principal,
        &places,
        PermissionName::OfNode(NodePermission::View),
        Act::Use,
        Policy::default(),
    )
    .await
    .map_err(ApiError::internal)?
    .into_iter()
    .map(|node| node.id)
    .collect();
    text.retain(|_, listed| !visible.contains(&listed.document.node));
    if text.is_empty() {
        return Ok(result);
    }
    let wanted: Vec<_> = text.keys().copied().collect();
    let entries: Vec<_> = orch_db::queries::documents::get_many(conn, &wanted)
        .await?
        .into_iter()
        .filter_map(|row| text.remove(&row.id).map(|listed| (row, listed)))
        .collect();
    let participation: HashMap<_, _> = entries
        .iter()
        .map(|(row, listed)| (row.id, listed.participating))
        .collect();
    let references = match names {
        None => {
            crate::routes::documents::build::refs(conn, principal, &entries, now, Policy::default())
                .await?
        }
        Some(names) => {
            let allowed: Vec<_> = names
                .nodes
                .iter()
                .copied()
                .map(crate::routes::documents::build::WrittenLabelSource::Node)
                .collect();
            crate::routes::documents::build::ProjectedDocumentRef::capture_many_allowed(
                conn,
                principal,
                &entries,
                now,
                Policy::default(),
                &allowed,
            )
            .await?
            .0
        }
    };
    for document in references {
        let path = paths.get(&document.node.id).cloned().unwrap_or_default();
        result.insert(
            (SharedKind::Document, document.id),
            SharedListItem::Document {
                kind: DocumentMark::Document,
                participating: participation.get(&document.id).copied().unwrap_or(false),
                document: Box::new(document),
                path,
            },
        );
    }
    Ok(result)
}

/// A cursor of a list of topics: the key of the order, then the identifier.
fn topic_cursor(order: TopicOrder, text: &str) -> ApiResult<TopicCursor> {
    let bad = || invalid("cursor", "is not a cursor of this list");
    let (key, id) = text.rsplit_once('|').ok_or_else(bad)?;
    let id: Id = id.parse().map_err(|_| bad())?;
    Ok(match order {
        TopicOrder::Activity => TopicCursor::Activity(
            key.parse::<i64>()
                .ok()
                .and_then(chrono::DateTime::from_timestamp_micros)
                .ok_or_else(bad)?,
            id,
        ),
        TopicOrder::Created => TopicCursor::Created(id),
        TopicOrder::Name => TopicCursor::Name(key.to_owned(), id),
    })
}

fn cursor_text(cursor: &TopicCursor) -> String {
    match cursor {
        TopicCursor::Activity(at, id) => format!("{}|{id}", at.timestamp_micros()),
        TopicCursor::Created(id) => format!("|{id}"),
        TopicCursor::Name(name, id) => format!("{name}|{id}"),
    }
}

/// The topics of a project that the caller may view.
/// The most private topics a first page names for an admin: an existence list, sorted by name, and
/// bounded so that the first page costs what the others do.
const PRIVATE_TOPICS_MOST: i64 = 200;

/// The minimal rows of the topics of a project that the caller administers and may not view, sorted by
/// name and then id: only the name filter applies to them, since a status, tag or attention filter
/// would tell their work. The first page of the list carries them, after the readable rows.
async fn private_topics(
    conn: &mut orch_db::Conn,
    principal: &orch_authz::Principal,
    project: Id,
    query: &TopicListQuery,
    archived: ArchivedMode,
    scope: Option<&super::projection::Projection<'_>>,
) -> ApiResult<Vec<HiddenItem>> {
    let candidates = hierarchy::topics_of(
        conn,
        &TopicQuery {
            project,
            status: None,
            tags: &[],
            attention: None,
            with_folders: query.with_folders.unwrap_or(false),
            text: query.q.as_deref().filter(|text| !text.is_empty()),
            archived,
            order: TopicOrder::Name,
            after: None,
            limit: PRIVATE_TOPICS_MOST,
        },
    )
    .await?;
    let ids: Vec<Id> = candidates.iter().map(|(id, _)| *id).collect();
    match scope {
        Some(scope) => scope.private_rows(conn, &ids).await,
        None => private_rows(conn, principal, &ids).await,
    }
}

/// The minimal rows of the nodes `ids` that the caller administers and may not view, sorted by name
/// and then id: their identity, the place each lies in, kind, name, first owner and Private, and
/// nothing else. The statements are the same for any number of nodes; none beyond the first is taken
/// when the caller may view them all.
pub(crate) async fn private_rows(
    conn: &mut orch_db::Conn,
    principal: &orch_authz::Principal,
    ids: &[Id],
) -> ApiResult<Vec<HiddenItem>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let viewable: HashSet<Id> = access::holding(
        conn,
        principal,
        ids,
        PermissionName::OfNode(NodePermission::View),
        Act::Use,
        Policy::default(),
    )
    .await
    .map_err(ApiError::internal)?
    .into_iter()
    .map(|each| each.id)
    .collect();
    let unseen: Vec<Id> = ids
        .iter()
        .copied()
        .filter(|id| !viewable.contains(id))
        .collect();
    if unseen.is_empty() {
        return Ok(Vec::new());
    }
    let managed = access::holding(
        conn,
        principal,
        &unseen,
        PermissionName::Exact(Permission::AccessManage),
        Act::Use,
        Policy::default(),
    )
    .await
    .map_err(ApiError::internal)?;
    if managed.is_empty() {
        return Ok(Vec::new());
    }
    let managed_ids: Vec<Id> = managed.iter().map(|each| each.id).collect();
    let rows = hierarchy::with_ancestors(conn, &managed_ids).await?;
    let mut owners: Vec<Id> = rows
        .iter()
        .filter(|row| managed_ids.contains(&row.id))
        .map(|row| row.owner_id)
        .collect();
    owners.sort_unstable();
    owners.dedup();
    let people = refusals::user_refs(conn, &owners).await?;
    let mut hidden: Vec<HiddenItem> = managed
        .iter()
        .filter_map(|each| {
            let row = rows.iter().find(|row| row.id == each.id)?;
            Some(HiddenItem {
                id: row.id,
                parent_id: row.parent_id,
                kind: row.kind.clone(),
                name: each.name.clone(),
                owner: people.get(&row.owner_id).cloned(),
                content_hidden: true,
                private: true,
            })
        })
        .collect();
    hidden.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then(a.id.cmp(&b.id))
    });
    Ok(hidden)
}
orch_api_base::__api_bind_e99356e299!();

async fn topic_list(ctx: Ctx, query: TopicListQuery, (): ()) -> ApiResult<Page<Listed<Topic>>> {
    super::list_operation::read_topics(ctx, query).await
}

/// The existing native topic filters, ordering and cursor/window producer.
pub(super) async fn topic_list_in(
    ctx: &Ctx,
    query: &TopicListQuery,
    conn: &mut orch_db::Conn,
    principal: &orch_authz::Principal,
    scope: Option<&super::projection::Projection<'_>>,
) -> ApiResult<super::projection::Window<Topic>> {
    let project = ctx.id("id")?;
    let page = PageQuery {
        limit: query.limit,
        cursor: query.cursor.clone(),
    };
    let limit = usize::try_from(page.limit()).unwrap_or(usize::MAX);
    let order = match query.sort.unwrap_or_default() {
        TopicSort::Activity => TopicOrder::Activity,
        TopicSort::Created => TopicOrder::Created,
        TopicSort::Name => TopicOrder::Name,
    };
    let status = match query.status.unwrap_or_default() {
        TopicStatusFilter::Open => Some("open"),
        TopicStatusFilter::Done => Some("done"),
        TopicStatusFilter::All => None,
    };
    let attention = query.attention.map(|each| match each {
        AttentionFilter::NeedsAttention => "needs_attention",
        AttentionFilter::Running => "running",
        AttentionFilter::WaitingApproval => "waiting_approval",
        AttentionFilter::Blocked => "blocked",
    });
    let archived = match query.archived.unwrap_or_default() {
        ArchivedFilter::Exclude => ArchivedMode::Exclude,
        ArchivedFilter::Include => ArchivedMode::Include,
        ArchivedFilter::Only => ArchivedMode::Only,
    };
    let mut after = query
        .cursor
        .as_deref()
        .map(|text| topic_cursor(order, text))
        .transpose()?;
    let batch = i64::try_from(limit + 1).unwrap_or(i64::MAX);
    let mut items: Vec<(Topic, TopicCursor)> = Vec::new();
    loop {
        let found = hierarchy::topics_of(
            conn,
            &TopicQuery {
                project,
                status,
                tags: &query.tag_id,
                attention,
                with_folders: query.with_folders.unwrap_or(false),
                text: query.q.as_deref().filter(|text| !text.is_empty()),
                archived,
                order,
                after: after.clone(),
                limit: batch,
            },
        )
        .await?;
        let exhausted = i64::try_from(found.len()).is_ok_and(|count| count < batch);
        let Some((_, last)) = found.last() else {
            break;
        };
        after = Some(last.clone());
        let ids: Vec<Id> = found.iter().map(|(id, _)| *id).collect();
        let cursors: HashMap<Id, TopicCursor> = found.into_iter().collect();
        let nodes = match scope {
            Some(scope) => scope.visible(conn, &ids).await?,
            None => view::visible(conn, principal, &ids, ctx.now, Policy::default()).await?,
        };
        for node in nodes {
            if let Node::Topic(topic) = node
                && (!query.participating.unwrap_or(false) || topic.base.access.participating)
                && let Some(cursor) = cursors.get(&topic.base.id)
            {
                items.push((topic, cursor.clone()));
            }
        }
        if items.len() > limit || exhausted {
            break;
        }
    }
    let more = items.len() > limit;
    let witness = items.get(limit).map(|(topic, _)| topic.base.id);
    items.truncate(limit);
    // The private topics the caller administers stand once, on the first page, after what they may read.
    let hidden = if query.cursor.is_none() && !query.participating.unwrap_or(false) {
        private_topics(conn, principal, project, query, archived, scope).await?
    } else {
        Vec::new()
    };
    Ok(super::projection::Window {
        page: Page {
            next_cursor: more
                .then(|| items.last().map(|(_, cursor)| cursor_text(cursor)))
                .flatten(),
            items: items
                .into_iter()
                .map(|(topic, _)| Listed::visible(topic))
                .chain(hidden.into_iter().map(Listed::hidden))
                .collect(),
        },
        more: witness,
    })
}

pub(super) async fn prepare_topic(
    ctx: &Ctx,
    conn: &mut orch_db::Conn,
    principal: &orch_authz::Principal,
    body: &TopicUpdateBody,
) -> ApiResult<super::metadata_mutation::TopicChange> {
    let id = ctx.id("id")?;
    let (place, kind) = placed(conn, id).await?;
    if kind != NodeKind::Topic {
        return Err(if kind == NodeKind::Thread {
            threads_are_not_served_here()
        } else {
            ApiError::not_found()
        });
    }
    let before = match shown(ctx, conn, principal, id).await? {
        Node::Topic(topic) => topic,
        _ => return Err(ApiError::not_found()),
    };
    if let Some(expected) = body.expected_revision
        && expected != before.base.revision
    {
        return Err(ApiError::new(
            ErrorCode::ConflictStaleRevision,
            "the topic was changed since it was read",
        )
        .with("current", &before));
    }
    if let Some(tags) = &body.tag_ids {
        check_tags(conn, id, tags).await?;
    }
    Ok(super::metadata_mutation::TopicChange { place, before })
}

pub(super) async fn prepare_tags(
    ctx: &Ctx,
    conn: &mut orch_db::Conn,
    principal: &orch_authz::Principal,
    body: &NodeTagSetBody,
) -> ApiResult<super::metadata_mutation::Tags> {
    let id = ctx.id("id")?;
    let (place, _) = placed(conn, id).await?;
    let before = shown(ctx, conn, principal, id).await?;
    let revision = match &before {
        Node::Org(row) => row.base.revision,
        Node::Project(row) => row.base.revision,
        Node::Topic(row) => row.base.revision,
        Node::Thread(row) => row.base.revision,
    };
    if body
        .expected_revision
        .is_some_and(|expected| expected != revision)
    {
        return Err(super::stale(&before));
    }
    check_tags(conn, id, &body.tag_ids).await?;
    Ok(super::metadata_mutation::Tags { place, before })
}

/// Changes a topic's status or tags.
async fn topic_update(ctx: Ctx, (): (), body: TopicUpdateBody) -> ApiResult<Topic> {
    let id = ctx.id("id")?;
    let (ctx, mut tx, _initial) = super::action(&ctx).await?;
    let (ctx, guard) = super::lock_node_change(&ctx, &mut tx, id).await?;
    let principal = guard.principal().clone();
    let prepared = guard.operation_data::<super::metadata_mutation::TopicChange>()?;
    let super::metadata_mutation::TopicChange { place, before } = prepared.as_ref().clone();
    guard.check_deadline(&ctx)?;
    let who = actor_name(&ctx)?;
    if let Some(tags) = &body.tag_ids {
        hierarchy::set_node_tags(&mut tx, id, tags, ctx.now).await?;
        record_topic(
            &ctx,
            &mut tx,
            AuditAction::NodeUpdated,
            place,
            &format!("{who} set the tags of {}", before.base.name),
            json!({ "tags": tags }),
        )
        .await?;
    }
    if let Some(status) = body.status {
        let word = match status {
            TopicStatus::Open => "open",
            TopicStatus::Done => "done",
        };
        if hierarchy::set_topic_status(&mut tx, id, word, principal.user(), ctx.now).await? {
            let said = match status {
                TopicStatus::Open => "reopened",
                TopicStatus::Done => "marked done",
            };
            record_topic(
                &ctx,
                &mut tx,
                orch_db::audit::action!(AuditAction::TopicStatusChanged),
                place,
                &format!("{who} {said} {}", before.base.name),
                json!({ "status": word }),
            )
            .await?;
        }
    }
    hierarchy::stamp(&mut tx, id).await?;
    let node = shown(&ctx, &mut tx, &principal, id).await?;
    tx.commit().await.map_err(orch_db::DbError::from)?;
    match node {
        Node::Topic(topic) => Ok(topic),
        _ => Err(ApiError::not_found()),
    }
}

async fn tag_set(ctx: Ctx, (): (), body: NodeTagSetBody) -> ApiResult<Node> {
    let id = ctx.id("id")?;
    let (ctx, mut tx, _initial) = super::action(&ctx).await?;
    let (ctx, guard) = super::lock_node_change(&ctx, &mut tx, id).await?;
    let principal = guard.principal().clone();
    let prepared = guard.operation_data::<super::metadata_mutation::Tags>()?;
    let super::metadata_mutation::Tags { place, before } = prepared.as_ref().clone();
    guard.check_deadline(&ctx)?;
    hierarchy::set_node_tags(&mut tx, id, &body.tag_ids, ctx.now).await?;
    let who = actor_name(&ctx)?;
    record(
        &ctx,
        &mut tx,
        AuditAction::NodeUpdated,
        place,
        &format!("{who} set the tags of {}", super::before_name(&before)),
        json!({ "tags": body.tag_ids }),
    )
    .await?;
    hierarchy::stamp(&mut tx, id).await?;
    let node = shown(&ctx, &mut tx, &principal, id).await?;
    tx.commit().await.map_err(orch_db::DbError::from)?;
    Ok(node)
}

async fn record_topic(
    ctx: &Ctx,
    conn: &mut orch_db::Conn,
    action: AuditAction,
    place: Placed,
    summary: &str,
    details: serde_json::Value,
) -> ApiResult<()> {
    record(ctx, conn, action, place, summary, details).await
}

/// The tags a topic is to carry must be defined by its project, by a folder or project above it or
/// by an org above it, and be no more than the setting allows. A tag it carries already may stay
/// when the place that defined it is no longer above it, as it is when the topic has been moved:
/// only a tag that is added is held to the rule.
async fn check_tags(conn: &mut orch_db::Conn, topic: Id, tags: &[Id]) -> ApiResult<()> {
    let carried: Vec<Id> = hierarchy::node_tags(conn, &[topic])
        .await?
        .into_iter()
        .map(|each| each.id)
        .collect();
    super::tags::check(conn, Some(topic), tags, &carried).await
}

/// Live hierarchy pages use the same admitted native read as their HTTP opening.
pub(crate) async fn hierarchy_metadata(
    ctx: &Ctx,
    conn: &mut Conn,
    principal: &orch_authz::Principal,
    query: &OrgTreeGetQuery,
) -> ApiResult<OrgTreeGetReply> {
    // A live page is one branch: the places a first read named in `open` have live pages of their own.
    Ok(org_tree_page_in(
        ctx,
        conn,
        principal.caller(),
        query,
        false,
        &Common::default(),
    )
    .await?
    .0
    .reply)
}
orch_api_base::__api_bind_eb1fd91e22!();
