//! When a change of one setting reaches the work below a place: who reads it at the next turn, who keeps what
//! they started with until they are updated, and who keeps what they were made from.
//!
//! The groups are the ones a resource's own impact read gives for the same things (`ResourceApplicationGroup`), so
//! one line of words serves both. Everything below the place is counted in one pass over the nodes and the
//! environments already read for the reach; what the reader may not see is counted and never named.

use super::{chain, contributes, resolved};

use crate::middleware::requests::ApiError;

use crate::middleware::requests::ApiResult;

use orch_access_contract::decisions::ObjectRef;

use orch_access_contract::permissions::NodePermission;

use orch_access_contract::permissions::ObjectKind;

use orch_access_contract::permissions::Permission;

use orch_access_contract::permissions::PermissionName;

use orch_api_contract::resource_facts::DependentRelation;

use orch_api_contract::resource_facts::ResourceApplicationAction;

use orch_api_contract::resource_facts::ResourceApplicationGroup;

use orch_api_contract::resource_facts::ResourceApplicationWhen;

use orch_api_contract::resource_facts::VisibleDependent;

use orch_api_contract::nodes::NodeRef;

use orch_api_contract::settings::SettingTakenElsewhere;

use orch_authz::Act;

use orch_authz::Policy;

use orch_authz::Principal;

use orch_authz::nodes;

use orch_db::Conn;

use orch_db::DbError;

use orch_db::queries::hierarchy::NodeRow;

use orch_settings::merge::OwnValues;

use orch_settings::merge::Rows;

use orch_settings::merge::Stack;

use orch_settings::merge::resolve_key;

use orch_settings_contract::provenance::Resolved;

use orch_settings_contract::registry::Scope;

use orch_settings_contract::registry::SettingDef;

use orch_settings_contract::registry::keys;

use orch_types::Id;

use orch_types::Json;

use std::collections::HashMap;

use std::collections::HashSet;

/// What the reach has already read, for the one place and key asked about.
pub(super) struct Below<'a> {
    pub principal: &'a Principal,
    pub def: &'a SettingDef,
    pub rows: &'a Rows,
    pub place: Option<Id>,
    /// The value the place itself resolves to: what a descendant must still hold to be reached.
    pub baseline: &'a Resolved<Id>,
    /// Every node of the place, its ancestors and everything below it.
    pub by_id: &'a HashMap<Id, &'a NodeRow>,
    /// The live nodes below the place.
    pub candidates: &'a [&'a NodeRow],
    /// Those of them the reader may see.
    pub visible: &'a HashSet<Id>,
}

/// Which keys a change reaches the work through, and when.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reaches {
    /// The next turn of the threads whose chain holds the value.
    ThreadsByNode,
    /// The next turn of the threads in the environments that hold the value; a server switched off also
    /// refuses its calls at once.
    ThreadsByEnvironment,
    /// Running environments, until they are updated.
    RunningEnvironments,
    /// Environments made from now on; existing ones keep what they were made from.
    NewEnvironments,
}

fn reaches(key: &str) -> Option<Reaches> {
    match key {
        keys::AGENTS_SKILLS => Some(Reaches::ThreadsByNode),
        keys::MCP_ENABLED => Some(Reaches::ThreadsByEnvironment),
        keys::ENV_MOUNTS => Some(Reaches::RunningEnvironments),
        keys::ENV_TEMPLATE_ID => Some(Reaches::NewEnvironments),
        _ => None,
    }
}

/// What a change at the place reaches below it, and where the place's own threads run in environments that it does
/// not reach.
pub(super) struct Applications {
    pub groups: Vec<ResourceApplicationGroup>,
    pub elsewhere: Vec<SettingTakenElsewhere>,
}

/// The groups for the asked key, empty groups left out (none for a key whose change waits for nobody), and the
/// environments that the place's threads run in and that take the setting from another place.
pub(super) async fn read(conn: &mut Conn, below: &Below<'_>) -> ApiResult<Applications> {
    Ok(Applications {
        groups: groups(conn, below).await?,
        elsewhere: elsewhere(conn, below).await?,
    })
}

async fn groups(conn: &mut Conn, below: &Below<'_>) -> ApiResult<Vec<ResourceApplicationGroup>> {
    let Some(reaches) = reaches(below.def.key) else {
        return Ok(Vec::new());
    };
    match reaches {
        Reaches::ThreadsByNode => {
            let threads = below
                .candidates
                .iter()
                .filter(|node| node.kind == "thread" && below.unarchived(node))
                .filter(|node| {
                    contributes(
                        below.baseline,
                        &resolved(below.def, below.rows, &chain_of(below, node)),
                    )
                })
                .map(|node| (node.id, node.name.clone()))
                .collect::<Vec<_>>();
            Ok(thread_groups(
                &threads,
                below.visible,
                &[ResourceApplicationWhen::BeforeNextTurn],
            ))
        }
        Reaches::ThreadsByEnvironment => {
            let environments = environments(conn, below).await?;
            let ids: Vec<Id> = environments.iter().map(|row| row.id).collect();
            let threads: Vec<(Id, String)> = sqlx::query_as(
                "SELECT n.id, n.name FROM threads t JOIN nodes n ON n.id = t.node_id
                  WHERE t.environment_id = ANY($1) AND n.deleted_at IS NULL AND n.archived_at IS NULL
                    AND NOT EXISTS (SELECT 1 FROM nodes up WHERE up.id = ANY(n.path)
                                       AND (up.deleted_at IS NOT NULL OR up.archived_at IS NOT NULL))",
            )
            .bind(&ids)
            .fetch_all(&mut *conn)
            .await
            .map_err(DbError::from)?;
            let thread_ids: Vec<Id> = threads.iter().map(|(id, _)| *id).collect();
            let seen: HashSet<Id> = nodes::holding(
                conn,
                below.principal,
                &thread_ids,
                PermissionName::OfNode(NodePermission::View),
                Act::Use,
                Policy::default(),
            )
            .await
            .map_err(ApiError::internal)?
            .into_iter()
            .map(|node| node.id)
            .collect();
            Ok(thread_groups(
                &threads,
                &seen,
                &[
                    ResourceApplicationWhen::Now,
                    ResourceApplicationWhen::BeforeNextTurn,
                ],
            ))
        }
        Reaches::RunningEnvironments | Reaches::NewEnvironments => {
            let running = reaches == Reaches::RunningEnvironments;
            let environments: Vec<Environment> = environments(conn, below)
                .await?
                .into_iter()
                .filter(|row| row.running || !running)
                .collect();
            let ids: Vec<Id> = environments.iter().map(|row| row.id).collect();
            let seen = holding(conn, below, &ids, Permission::EnvironmentView).await?;
            let manageable = if running {
                holding(conn, below, &ids, Permission::EnvironmentManage).await?
            } else {
                HashSet::new()
            };
            let visible: Vec<VisibleDependent> = environments
                .iter()
                .filter(|row| seen.contains(&row.id))
                .map(|row| dependent(ObjectKind::Environment, row.id, &row.name))
                .collect();
            Ok(group(
                if running {
                    ResourceApplicationWhen::Updated
                } else {
                    ResourceApplicationWhen::WhenMade
                },
                ObjectKind::Environment,
                environments.len(),
                visible,
                running.then_some(ResourceApplicationAction::Update),
                environments
                    .iter()
                    .filter(|row| manageable.contains(&row.id))
                    .map(|row| ObjectRef {
                        kind: ObjectKind::Environment,
                        id: row.id,
                    })
                    .collect(),
            )
            .into_iter()
            .collect())
        }
    }
}

impl Below<'_> {
    /// A thread of an archived place takes no turns.
    fn unarchived(&self, node: &NodeRow) -> bool {
        node.path.iter().all(|id| {
            self.by_id
                .get(id)
                .is_some_and(|ancestor| ancestor.archived_at.is_none())
        })
    }
}

fn chain_of(below: &Below<'_>, node: &NodeRow) -> Vec<orch_settings::merge::Link> {
    chain(node, below.by_id).unwrap_or_default()
}

/// One environment below the place that still holds the value, with whether it runs now.
struct Environment {
    id: Id,
    name: String,
    running: bool,
}

#[derive(sqlx::FromRow)]
struct EnvironmentRow {
    id: Id,
    name: String,
    home: Id,
    own: Json,
    revision: i64,
    running: bool,
}

/// The live environments homed at the place or below it whose own resolved value still comes from the place,
/// read in one statement.
async fn environments(conn: &mut Conn, below: &Below<'_>) -> ApiResult<Vec<Environment>> {
    let homes: Vec<Id> = below
        .by_id
        .values()
        .filter(|node| {
            below.place.is_none_or(|place| node.path.contains(&place))
                && node.path.iter().all(|id| {
                    below
                        .by_id
                        .get(id)
                        .is_some_and(|ancestor| ancestor.deleted_at.is_none())
                })
        })
        .map(|node| node.id)
        .collect();
    let found: Vec<EnvironmentRow> = sqlx::query_as(
        "SELECT e.id, e.name, e.home_node_id AS home, COALESCE(e.config, '{}'::jsonb) AS own, e.revision,
                EXISTS (SELECT 1 FROM runtimes r WHERE r.environment_id = e.id AND r.state = 'running'
                           AND r.lost_at IS NULL) AS running
           FROM environments e
          WHERE e.deleted_at IS NULL AND e.home_node_id = ANY($1)
          ORDER BY e.name, e.id",
    )
    .bind(&homes)
    .fetch_all(conn)
    .await
    .map_err(DbError::from)?;
    Ok(found
        .into_iter()
        .filter(|row| {
            let Some(home) = below.by_id.get(&row.home) else {
                return false;
            };
            let Ok(links) = chain(home, below.by_id) else {
                return false;
            };
            // The environment's own values come after its home's, as when its settings are read.
            let own = OwnValues {
                scope: Scope::Environment,
                values: row.own.clone(),
                revision: row.revision,
            };
            let value = resolve_key(
                below.def,
                &Stack {
                    rows: below.rows,
                    chain: &links,
                    own: Some(&own),
                },
                None,
            );
            contributes(below.baseline, &value)
        })
        .map(|row| Environment {
            id: row.id,
            name: row.name,
            running: row.running,
        })
        .collect())
}

/// The environments that threads of the place run in and that are homed outside it, by the place each is homed at.
///
/// The engine resolves the mounts and the MCP servers of an environment from the settings of its home and the
/// places above its home, then its own values (`mounts::requested`, `mcp::resolve_where_candidates`): never from the
/// place of a thread that works in it. A change made at a place therefore reaches no environment homed above it,
/// whoever works there, and these are the ones to say so about. Environments are counted over everything, the
/// place each is homed at is named only for a reader who may see it.
async fn elsewhere(conn: &mut Conn, below: &Below<'_>) -> ApiResult<Vec<SettingTakenElsewhere>> {
    let Some(place) = below.place else {
        return Ok(Vec::new());
    };
    if !matches!(below.def.key, keys::ENV_MOUNTS | keys::MCP_ENABLED) {
        return Ok(Vec::new());
    }
    let threads: Vec<Id> = below
        .candidates
        .iter()
        .filter(|node| node.kind == "thread" && below.unarchived(node))
        .map(|node| node.id)
        .collect();
    if threads.is_empty() {
        return Ok(Vec::new());
    }
    let inside: Vec<Id> = below
        .by_id
        .values()
        .filter(|node| node.path.contains(&place))
        .map(|node| node.id)
        .collect();
    let homes: Vec<(Id, String, i64)> = sqlx::query_as(
        "SELECT e.home_node_id, h.kind, COUNT(DISTINCT e.id)
           FROM threads t
           JOIN environments e ON e.id = t.environment_id
           JOIN nodes h ON h.id = e.home_node_id
          WHERE t.node_id = ANY($1) AND e.deleted_at IS NULL AND h.deleted_at IS NULL
            AND NOT (e.home_node_id = ANY($2))
          GROUP BY e.home_node_id, h.kind
          ORDER BY COUNT(DISTINCT e.id) DESC, e.home_node_id",
    )
    .bind(&threads)
    .bind(&inside)
    .fetch_all(&mut *conn)
    .await
    .map_err(DbError::from)?;
    let ids: Vec<Id> = homes.iter().map(|(id, _, _)| *id).collect();
    let named =
        crate::routes::nodes::view::qualified_refs(conn, below.principal, &ids, Policy::default())
            .await?;
    homes
        .into_iter()
        .map(|(id, kind, environments)| {
            let from = match named.get(&id) {
                Some(node) => node.clone(),
                None => NodeRef {
                    thread_display: None,
                    id,
                    kind: crate::middleware::authorization::refusals::node_kind(&kind)
                        .ok_or_else(|| ApiError::internal("a setting place has no node kind"))?,
                    name: None,
                    redacted: true,
                },
            };
            Ok(SettingTakenElsewhere { from, environments })
        })
        .collect()
}

/// Which of the environments the reader holds the permission on.
async fn holding(
    conn: &mut Conn,
    below: &Below<'_>,
    ids: &[Id],
    permission: Permission,
) -> ApiResult<HashSet<Id>> {
    Ok(
        orch_authz::resources::holding(conn, below.principal, ids, permission, Policy::default())
            .await
            .map_err(ApiError::internal)?
            .into_iter()
            .map(|resource| resource.id)
            .collect(),
    )
}

fn dependent(kind: ObjectKind, id: Id, name: &str) -> VisibleDependent {
    VisibleDependent {
        object: Some(ObjectRef { kind, id }),
        name: name.to_owned(),
        relation: DependentRelation::Attachment,
        until: None,
    }
}

/// One group, unless it counts nothing. What the reader may not see is in the count and not in the names.
fn group(
    when: ResourceApplicationWhen,
    object_kind: ObjectKind,
    count: usize,
    visible: Vec<VisibleDependent>,
    apply: Option<ResourceApplicationAction>,
    apply_targets: Vec<ObjectRef>,
) -> Option<ResourceApplicationGroup> {
    (count > 0).then(|| ResourceApplicationGroup {
        when,
        object_kind,
        count: count as i64,
        hidden: (count - visible.len()) as i64,
        visible,
        apply,
        apply_targets,
    })
}

/// The same threads at each of the asked moments.
fn thread_groups(
    threads: &[(Id, String)],
    seen: &HashSet<Id>,
    whens: &[ResourceApplicationWhen],
) -> Vec<ResourceApplicationGroup> {
    let visible: Vec<VisibleDependent> = threads
        .iter()
        .filter(|(id, _)| seen.contains(id))
        .map(|(id, name)| dependent(ObjectKind::Thread, *id, name))
        .collect();
    whens
        .iter()
        .filter_map(|when| {
            group(
                *when,
                ObjectKind::Thread,
                threads.len(),
                visible.clone(),
                None,
                Vec::new(),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use orch_types::new_id;

    #[test]
    fn what_the_reader_may_not_see_is_counted_and_never_named() {
        let (one, two, three) = (new_id(), new_id(), new_id());
        let threads = vec![
            (one, "First".to_owned()),
            (two, "Second".to_owned()),
            (three, "Secret".to_owned()),
        ];
        let seen: HashSet<Id> = [one, two].into_iter().collect();
        let groups = thread_groups(
            &threads,
            &seen,
            &[
                ResourceApplicationWhen::Now,
                ResourceApplicationWhen::BeforeNextTurn,
            ],
        );
        assert_eq!(groups.len(), 2);
        for group in &groups {
            assert_eq!((group.count, group.hidden), (3, 1));
            assert_eq!(
                group
                    .visible
                    .iter()
                    .map(|row| row.name.as_str())
                    .collect::<Vec<_>>(),
                ["First", "Second"]
            );
            assert!(group.apply.is_none() && group.apply_targets.is_empty());
        }
    }

    #[test]
    fn nothing_below_makes_no_group() {
        assert!(
            thread_groups(
                &[],
                &HashSet::new(),
                &[ResourceApplicationWhen::BeforeNextTurn]
            )
            .is_empty()
        );
        assert!(
            group(
                ResourceApplicationWhen::Updated,
                ObjectKind::Environment,
                0,
                Vec::new(),
                None,
                Vec::new()
            )
            .is_none()
        );
    }

    #[test]
    fn four_settings_wait_for_the_work_below_and_the_rest_for_nobody() {
        for key in [
            keys::AGENTS_SKILLS,
            keys::MCP_ENABLED,
            keys::ENV_MOUNTS,
            keys::ENV_TEMPLATE_ID,
        ] {
            assert!(reaches(key).is_some(), "{key}");
        }
        assert!(reaches(keys::AGENTS_PERSONAL_SKILLS).is_none());
        assert!(reaches("env.idle_stop_minutes").is_none());
    }
}
