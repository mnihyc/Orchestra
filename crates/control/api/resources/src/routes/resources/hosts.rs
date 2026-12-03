//! Hosts: the machines that make environments from templates, listed by what the caller may use or manage, read, changed by their managers, and the token with which one enrolls.
//!
//! A host is a resource with a machine behind it: the machine is where its node runs, and the host
//! is what is owned, shared and used. What the node reports about itself (its drivers, its
//! capacity, its storages) is shown as it reports it; what an owner decides (the name, the labels,
//! whether it takes new environments, what it does when it is full) is changed here. Its stored
//! revision counter advances on configuration and ownership changes. Taking a host away, its metrics and its recycling
//! wait for the node and the engine's jobs. Its runtimes are listed, stopped and removed by its managers,
//! whoever's they are: that is their machine.

use crate::certificates::TokenFor;

use crate::certificates::TokenRequest;

use crate::middleware::authorization;

use crate::middleware::authorization::refusals;

use crate::middleware::requests::ApiError;

use crate::middleware::requests::ApiResult;

use crate::registry::Ctx;

use crate::registry::Registry;

use crate::routes::access::page::NameBounds;

use crate::routes::nodes::actor_name;

use crate::routes::nodes::invalid;

use crate::routes::nodes::placed;

use crate::routes::nodes::policy_at;

use crate::routes::nodes::view as node_view;

use crate::routes::resources::machines::Installer;

use crate::routes::resources::machines::enrollment_commands;

use crate::routes::resources::machines::enrollment_commands_choices;

use crate::routes::resources::providers::home_policies;

use crate::routes::resources::providers::refused_making;

use crate::routes::resources::view::Holding;

use crate::routes::resources::view::accesses_prepared;

use crate::routes::resources::view::addresses_with_names;

use crate::routes::resources::view::environment_refs;

use crate::routes::resources::view::environment_refs_from_rows_with_names;

use crate::routes::resources::view::machine_refs;

use crate::routes::resources::view::parse;

use crate::routes::resources::view::prepare_accesses;

use crate::routes::resources::view::provider_refs;

use crate::routes::resources::Home;

use crate::routes::resources::begin_mutation;

use crate::routes::resources::clean_name;

use crate::routes::resources::record;

use crate::routes::resources::require;

use orch_access_contract::audit::AuditAction;

use orch_access_contract::decisions::ObjectRef;

use orch_access_contract::permissions::Permission;

use orch_access_contract::permissions::ResourceKind;

use orch_api_contract::admin::Runtime;

use orch_api_contract::common::ErrorCode;

use orch_api_contract::environment::Amounts;

use orch_api_contract::environment::EnvironmentRef;

use orch_api_contract::environment::HostStorage;

use orch_api_contract::environment::TemplateRef;

use orch_api_contract::environment::WhenFull;

use orch_api_contract::nodes::NodeKind;

use orch_api_contract::ports::HostPorts;

use orch_api_contract::resources as api;

use orch_api_contract::resources::EnrollmentToken;

use orch_api_contract::resources::Host;

use orch_api_contract::resources::HostDriver;

use orch_api_contract::resources::HostRef;

use orch_api_contract::resources::HostRunning;

use orch_api_contract::resources::HostWhenFull;

use orch_api_contract::resources::ProviderRef;

use orch_api_contract::resources::UnitKind;

use orch_authz::ownership;

use orch_authz::ownership::Basis;

use orch_authz::ownership::Making;

use orch_authz::Policy;

use orch_authz::Principal;

use orch_authz::resources;

use orch_db::queries::environments::hosting as environment_hosting;

use orch_db::queries::environments::hosting::RuntimeFull;

use orch_db::queries::environments::routes as environment_queries;

use orch_db::queries::resources::routes as queries;

use orch_db::queries::resources::routes::HostChange;

use orch_db::queries::resources::routes::HostRow;

use orch_db::Conn;

use orch_db::DbError;

use orch_engine::environments::StopError;

use orch_settings::Place;

use orch_settings::get as setting;

use orch_settings_contract::registry::keys;

use orch_types::Id;

use orch_types::Json;

use serde_json::json;

use std::collections::BTreeMap;

use std::collections::BTreeSet;

use std::collections::HashMap;

pub use orch_api_base::routes::resources::hosts::Standing;

pub use orch_api_base::routes::resources::hosts::KeptData;

pub use orch_api_base::routes::resources::hosts::PreparedRetention;

pub use orch_api_base::routes::resources::hosts::PreparedInventory;
/// CPU samples retain three decimal places in the integer resource projection.
const CPU_PERCENT_MILLI_SCALE: f64 = 1_000.0;

/// How many labels a host has at most.
const LABELS_MAX: usize = 32;

/// How long a label is at most, in characters.
const LABEL_MAX_CHARS: usize = 40;

/// Binds this module's requests.
pub fn mount(registry: &mut Registry) {
    read::mount(registry);
    registry
        .on_with_operation(
            api::HostEnrollmentTokenCreate,
            enrollment::resolve,
            token_create,
        )
        .on(api::HostUpdate, update)
        .on_with_operation(
            api::HostUpdateNow,
            crate::key_operations::native::effects::prepare::<update_now::Update>,
            update_now::run,
        )
        .on(api::HostRuntimeList, runtime_list)
        .on(api::HostRuntimeStop, runtime_stop)
        .on(api::HostRuntimeDelete, runtime_delete);
}

/// A number the node reported, if it is a whole one.
fn whole(value: &Json, key: &str) -> Option<i64> {
    value.get(key).and_then(Json::as_i64)
}

/// Amounts as a node reports them (`cpus`, `memory_mb`, `disk_gb`) or as the API names them
/// (`cpu_millis` in place of `cpus`); what is missing is nothing.
fn amounts(value: &Json) -> Amounts {
    let cpu_millis = whole(value, "cpu_millis")
        .or_else(|| whole(value, "cpus").map(|cpus| cpus.saturating_mul(1000)))
        .or_else(|| {
            value.get("cpus").and_then(Json::as_f64).map(|cpus| {
                #[allow(
                    clippy::cast_possible_truncation,
                    reason = "a count of CPUs that a node reports is small"
                )]
                let millis = (cpus * 1000.0).round() as i64;
                millis
            })
        })
        .unwrap_or(0);
    Amounts {
        cpu_millis,
        memory_mb: whole(value, "memory_mb").unwrap_or(0),
        disk_gb: whole(value, "disk_gb").unwrap_or(0),
    }
}

/// The drivers a host reports, by name: what each is called and what it makes units for. What a
/// host reports that cannot be read as a driver is left out; the host is not wrong about itself,
/// this is only what the API shows.
fn drivers_of(value: &Json) -> Vec<HostDriver> {
    let Some(reported) = value.as_object() else {
        return Vec::new();
    };
    reported
        .iter()
        .map(|(name, descriptor)| HostDriver {
            availability: serde_json::from_value::<
                orch_driver_contract::descriptor::DriverDescriptor,
            >(descriptor.clone())
            .map(|driver| driver.availability())
            .unwrap_or_default(),
            name: descriptor
                .get("name")
                .and_then(Json::as_str)
                .unwrap_or(name)
                .to_owned(),
            title: descriptor
                .get("title")
                .and_then(Json::as_str)
                .unwrap_or(name)
                .to_owned(),
            creates: descriptor
                .get("spec_schemas")
                .and_then(Json::as_object)
                .map(|schemas| {
                    schemas
                        .keys()
                        .filter_map(|pool| parse::<UnitKind>(pool).ok())
                        .collect()
                })
                .unwrap_or_default(),
            runtimes: descriptor
                .get("runtimes")
                .and_then(|classes| serde_json::from_value(classes.clone()).ok())
                .unwrap_or_default(),
            default_runtime: descriptor
                .get("default_runtime")
                .and_then(Json::as_str)
                .map(str::to_owned),
            runtime_classes: descriptor
                .get("runtime_classes")
                .and_then(Json::as_array)
                .map(|classes| {
                    classes
                        .iter()
                        .filter_map(|class| class.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default(),
        })
        .collect()
}

/// The storages a host reports; one that cannot be read is left out.
fn storages_of(value: &Json) -> Vec<HostStorage> {
    value
        .as_array()
        .map(|reported| {
            reported
                .iter()
                .filter_map(|storage| serde_json::from_value(storage.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}

fn when_full_word(value: WhenFull) -> &'static str {
    match value {
        WhenFull::Warn => "warn",
        WhenFull::Block => "block",
    }
}

/// The labels of a change: each trimmed, none empty, none twice, the longest and the most bounded.
fn clean_labels(path: &str, labels: &[String]) -> ApiResult<Vec<String>> {
    let mut clean: Vec<String> = Vec::with_capacity(labels.len());
    for label in labels {
        let label = label.trim();
        if label.is_empty()
            || label.chars().count() > LABEL_MAX_CHARS
            || label.chars().any(char::is_control)
        {
            return Err(invalid(
                path,
                "a label is one to forty characters, none of them a control character",
            ));
        }
        if !clean.iter().any(|each| each == label) {
            clean.push(label.to_owned());
        }
    }
    if clean.len() > LABELS_MAX {
        return Err(invalid(path, "a host has at most thirty-two labels"));
    }
    Ok(clean)
}

async fn prepare_kept_layers(
    conn: &mut Conn,
    ids: &[Id],
) -> ApiResult<HashMap<Id, Vec<orch_driver_contract::kept::KeptImage>>> {
    let inventories: Vec<(Id, Json)> =
        sqlx::query_as("SELECT id,kept_images FROM hosts WHERE id=ANY($1)")
            .bind(ids)
            .fetch_all(&mut *conn)
            .await
            .map_err(DbError::from)?;
    let images: HashMap<Id, Vec<orch_driver_contract::kept::KeptImage>> = inventories
        .into_iter()
        .map(|(host, value)| {
            (
                host,
                serde_json::from_value(value.get("images").cloned().unwrap_or_else(|| json!([])))
                    .unwrap_or_default(),
            )
        })
        .collect();
    Ok(images)
}

async fn layer_environment_rows(
    conn: &mut Conn,
    images: &HashMap<Id, Vec<orch_driver_contract::kept::KeptImage>>,
) -> ApiResult<Vec<queries::EnvironmentRefRow>> {
    let environment_ids: Vec<Id> = images
        .values()
        .flatten()
        .map(|image| image.environment)
        .collect();
    if environment_ids.is_empty() {
        return Ok(Vec::new());
    }
    Ok(queries::environments_among(conn, &environment_ids, &[]).await?)
}

async fn layer_environment_refs(
    conn: &mut Conn,
    rows: &[queries::EnvironmentRefRow],
    now: orch_types::Time,
    bounds: Option<&NameBounds>,
    selected: Option<&BTreeSet<Id>>,
) -> ApiResult<HashMap<Id, EnvironmentRef>> {
    let rows = rows
        .iter()
        .filter(|row| selected.is_none_or(|ids| ids.contains(&row.id)))
        .cloned()
        .collect::<Vec<_>>();
    if rows.is_empty() {
        return Ok(HashMap::new());
    }
    Ok(
        environment_refs_from_rows_with_names(conn, rows, now, bounds)
            .await?
            .into_iter()
            .map(|(_, row)| (row.id, row))
            .collect(),
    )
}
orch_api_base::__api_bind_abd603b8b5!();

fn kept_layers_prepared(
    images: &HashMap<Id, Vec<orch_driver_contract::kept::KeptImage>>,
    environments: &HashMap<Id, EnvironmentRef>,
) -> HashMap<Id, Vec<api::HostKeptLayers>> {
    images
        .iter()
        .map(|(&host, images)| {
            let mut latest = HashMap::<Id, i64>::new();
            for image in images {
                latest
                    .entry(image.environment)
                    .and_modify(|generation| *generation = (*generation).max(image.generation))
                    .or_insert(image.generation);
            }
            (
                host,
                images
                    .iter()
                    .map(|image| api::HostKeptLayers {
                        latest: latest.get(&image.environment) == Some(&image.generation),
                        environment_id: image.environment,
                        environment: environments.get(&image.environment).cloned(),
                        generation: image.generation,
                        bytes: image.bytes,
                    })
                    .collect(),
            )
        })
        .collect()
}
orch_api_base::__api_bind_7a74f15f7b!();

fn preserves_kept(
    old_data: &[KeptData],
    old_layers: &HashMap<Id, Vec<orch_driver_contract::kept::KeptImage>>,
    named: Option<&BTreeSet<Id>>,
    fresh_data: &[KeptData],
    fresh_layers: &HashMap<Id, Vec<orch_driver_contract::kept::KeptImage>>,
) -> bool {
    let data: BTreeMap<_, _> = fresh_data
        .iter()
        .map(|entry| ((entry.row.host_id, entry.row.environment_id), entry))
        .collect();
    let layers: BTreeSet<_> = fresh_layers
        .iter()
        .flat_map(|(host, images)| {
            images
                .iter()
                .map(move |image| (*host, image.environment, image.generation))
        })
        .collect();
    old_data.iter().all(|old| {
        data.get(&(old.row.host_id, old.row.environment_id))
            .is_some_and(|current| {
                old.row.home_id == current.row.home_id
                    && (!(old.removal.can_inspect
                        && named.is_none_or(|ids| ids.contains(&old.row.environment_id)))
                        || current.removal.can_inspect)
            })
    }) && old_layers.iter().all(|(host, images)| {
        images
            .iter()
            .all(|image| layers.contains(&(*host, image.environment, image.generation)))
    })
}
orch_api_base::__api_bind_e32b4d7a69!();

async fn prepare_kept_data(
    ctx: &Ctx,
    conn: &mut Conn,
    principal: &Principal,
    hosts: &[Id],
) -> ApiResult<Vec<KeptData>> {
    let rows = orch_db::queries::environments::retained::on_hosts(conn, hosts).await?;
    let mut prepared = Vec::new();
    for row in rows {
        let Some(removal) = crate::routes::environments::retained::present(
            ctx,
            conn,
            principal,
            row.environment_id,
        )
        .await?
        else {
            continue;
        };
        if matches!(
            removal.phase,
            orch_api_contract::environment::EnvironmentRemovalPhase::Kept
                | orch_api_contract::environment::EnvironmentRemovalPhase::Restoring
                | orch_api_contract::environment::EnvironmentRemovalPhase::Purging
        ) {
            prepared.push(KeptData { row, removal });
        }
    }
    Ok(prepared)
}

async fn kept_data_views_bounded(
    conn: &mut Conn,
    principal: &Principal,
    rows: &[KeptData],
    bounds: Option<&NameBounds>,
    environments: Option<&BTreeSet<Id>>,
) -> ApiResult<HashMap<Id, Vec<api::HostKeptData>>> {
    let homes: Vec<Id> = rows.iter().map(|entry| entry.row.home_id).collect();
    let homes = match bounds {
        Some(bounds) => bounds.refs(conn, principal, &homes).await?,
        None => node_view::refs(conn, principal, &homes, Policy::default()).await?,
    };
    let mut grouped: HashMap<Id, Vec<api::HostKeptData>> = HashMap::new();
    for KeptData { row, removal } in rows {
        grouped
            .entry(row.host_id)
            .or_default()
            .push(api::HostKeptData {
                environment_id: row.environment_id,
                name: (removal.can_inspect
                    && environments.is_none_or(|ids| ids.contains(&row.environment_id)))
                .then(|| row.name.clone()),
                home: homes.get(&row.home_id).cloned(),
                storages: row.storages.clone(),
                phase: removal.phase,
                bytes: removal.bytes,
                purge_at: removal.purge_at,
                job: removal.job.clone(),
            });
    }
    Ok(grouped)
}
orch_api_base::__api_bind_13e7353061!();

pub(crate) async fn prepare_retention(
    ctx: &Ctx,
    conn: &mut Conn,
    principal: &Principal,
    hosts: &[Id],
    managed: &[Id],
) -> ApiResult<PreparedRetention> {
    let data = prepare_kept_data(ctx, conn, principal, managed).await?;
    let layers = prepare_kept_layers(conn, hosts).await?;
    let environments = layer_environment_rows(conn, &layers).await?;
    let environment_nodes = resources::address_name_sources(
        conn,
        &environments.iter().map(|row| row.id).collect::<Vec<_>>(),
    )
    .await
    .map_err(authorization::restoration_error)?
    .into_iter()
    .collect();
    Ok(PreparedRetention {
        data,
        layers,
        environments,
        environment_nodes,
        names: None,
        now: orch_types::Time::new(ctx.now),
    })
}
orch_api_base::__api_bind_795fa7a950!();

fn holdings<'a>(rows: &'a [HostRow], standing: &'a HashMap<Id, Standing>) -> Vec<Holding<'a>> {
    rows.iter()
        .filter_map(|row| {
            standing.get(&row.id).map(|each| Holding {
                admin_only: &each.admin_only,
                admin_access: each.admin_access,
                admin_place: each.admin_place,
                participating: each.participating,
                id: row.id,
                owner: each.owner,
                administers: each.administers,
                held: &each.held,
            })
        })
        .collect()
}

fn shows_layers(standing: Option<&Standing>) -> bool {
    standing.is_some_and(|standing| {
        standing.held.iter().any(|held| {
            matches!(
                held.permission,
                Permission::HostView | Permission::HostManage
            )
        })
    })
}

async fn prepare_host_views(
    ctx: &Ctx,
    conn: &mut Conn,
    principal: &Principal,
    rows: Vec<HostRow>,
    standing: HashMap<Id, Standing>,
) -> ApiResult<PreparedInventory> {
    let ids: Vec<_> = rows.iter().map(|row| row.id).collect();
    let managed: Vec<_> = ids
        .iter()
        .copied()
        .filter(|id| {
            standing.get(id).is_some_and(|each| {
                each.held
                    .iter()
                    .any(|held| held.permission == Permission::HostManage)
            })
        })
        .collect();
    let data = prepare_kept_data(ctx, conn, principal, &managed).await?;
    let layers = prepare_kept_layers(conn, &ids).await?;
    let layer_environments = layer_environment_rows(conn, &layers).await?;
    let access = prepare_accesses(conn, &holdings(&rows, &standing)).await?;
    let mut sources = access.names.clone();
    sources
        .nodes
        .extend(rows.iter().filter_map(|row| row.home_id));
    sources
        .nodes
        .extend(data.iter().map(|entry| entry.row.home_id));
    sources.nodes.extend(
        resources::address_name_sources(
            conn,
            &layer_environments
                .iter()
                .map(|row| row.id)
                .collect::<Vec<_>>(),
        )
        .await
        .map_err(authorization::restoration_error)?,
    );
    let mut retained_name_sources: BTreeSet<_> = data
        .iter()
        .filter(|entry| entry.removal.can_inspect)
        .map(|entry| entry.row.environment_id)
        .collect();
    let layer_ids: BTreeSet<_> = layer_environments.iter().map(|row| row.id).collect();
    retained_name_sources.extend(
        layers
            .iter()
            .filter(|(host, _)| shows_layers(standing.get(*host)))
            .flat_map(|(_, images)| images.iter().map(|image| image.environment))
            .filter(|id| layer_ids.contains(id)),
    );
    Ok(PreparedInventory {
        rows,
        standing,
        access,
        sources,
        bounds: NameBounds::default(),
        layers,
        data,
        layer_environments,
        retained_name_sources: retained_name_sources.into_iter().collect(),
        retained_bounds: None,
    })
}

pub(crate) async fn show_inventory_prepared(
    ctx: &Ctx,
    conn: &mut Conn,
    principal: &Principal,
    prepared: &PreparedInventory,
) -> ApiResult<Vec<Host>> {
    let rows = prepared.rows.clone();
    let standing = &prepared.standing;
    let bounds = prepared.bounds.limited.then_some(&prepared.bounds);
    let full_percent = orch_engine::places::system_full_percent(conn)
        .await
        .map_err(ApiError::internal)?;
    let ids: Vec<Id> = rows.iter().map(|row| row.id).collect();
    let kept_data = kept_data_views_bounded(
        conn,
        principal,
        &prepared.data,
        bounds,
        prepared.retained_bounds.as_ref(),
    )
    .await?;
    let environments = layer_environment_refs(
        conn,
        &prepared.layer_environments,
        orch_types::Time::new(ctx.now),
        bounds,
        prepared.retained_bounds.as_ref(),
    )
    .await?;
    let kept_layers = kept_layers_prepared(&prepared.layers, &environments);
    let loads = orch_db::queries::resources::hosting::loads(conn, &ids).await?;
    let mut by_host: HashMap<Id, Vec<_>> = HashMap::new();
    for load in loads {
        by_host.entry(load.host_id).or_default().push(load);
    }
    let declared: HashMap<Id, _> = by_host
        .into_iter()
        .map(|(id, held)| (id, orch_engine::places::declared_of(&held)))
        .collect();
    let addresses = addresses_with_names(conn, &ids, bounds).await?;
    let people: Vec<Id> = rows.iter().filter_map(|row| row.owner_id).collect();
    let people = refusals::user_refs(conn, &people).await?;
    let homes: Vec<Id> = rows.iter().filter_map(|row| row.home_id).collect();
    let homes = match bounds {
        Some(bounds) => bounds.refs(conn, principal, &homes).await?,
        None => node_view::refs(conn, principal, &homes, Policy::default()).await?,
    };
    let machines: Vec<Id> = rows.iter().map(|row| row.machine_id).collect();
    let software_updates = crate::component_updates::views(&ctx.app.link, conn, &machines).await?;
    let machines = machine_refs(&ctx.app, conn, &machines).await?;
    let system: Option<String> = setting(conn, Place::System, keys::HOSTS_WHEN_FULL)
        .await
        .map_err(ApiError::internal)?;
    let system: WhenFull = parse(system.as_deref().unwrap_or("warn"))?;
    let holdings = holdings(&rows, standing);
    let access = accesses_prepared(conn, principal, &holdings, &prepared.access, bounds).await?;
    rows.into_iter()
        .map(|row| {
            let own = row
                .when_full
                .as_deref()
                .map(parse::<WhenFull>)
                .transpose()?;
            let capacity = amounts(&row.capacity);
            let host_declared = declared
                .get(&row.id)
                .cloned()
                .unwrap_or_else(|| amounts(&row.declared));
            Ok(Host {
                next_cursor: None,
                bundled_with_server: row.bundled_with_server,
                provenance: orch_api_contract::resource_groups::ResourceProvenance {
                    origin_machine: machines.get(&row.machine_id).cloned(),
                    availability: Vec::new(),
                },
                lost_at: row.lost_at.map(orch_types::Time::new),
                full: Some(orch_engine::places::is_full(
                    &capacity,
                    &host_declared,
                    full_percent,
                )),
                usage: row.load_at.map(|at| api::HostUsage {
                    // Thousandths retain the node's fractional percentage without a floating wire count.
                    cpu_percent_milli: row
                        .load
                        .get("cpu_percent")
                        .and_then(Json::as_f64)
                        .filter(|value| value.is_finite())
                        .map(|value| (value * CPU_PERCENT_MILLI_SCALE).round() as i64),
                    memory_used_mb: row.load.get("memory_used_mb").and_then(Json::as_i64),
                    observed_at: orch_types::Time::new(at),
                }),
                stopped_environments: Some(row.stopped_environments),
                offline_since: if machines
                    .get(&row.machine_id)
                    .is_some_and(|machine| machine.online)
                {
                    None
                } else {
                    row.offline_since.map(orch_types::Time::new)
                },
                software_update: software_updates.get(&row.machine_id).cloned(),
                kept_data: kept_data.get(&row.id).cloned().unwrap_or_default(),
                kept_layers: if shows_layers(standing.get(&row.id)) {
                    kept_layers.get(&row.id).cloned().unwrap_or_default()
                } else {
                    Vec::new()
                },
                base: HostRef {
                    id: row.id,
                    name: row.name.clone(),
                    address: addresses.get(&row.id).cloned().unwrap_or_default(),
                },
                owner: row.owner_id.and_then(|owner| people.get(&owner).cloned()),
                org_id: row.org_id,
                home: row.home_id.and_then(|home| homes.get(&home).cloned()),
                machine: machines
                    .get(&row.machine_id)
                    .cloned()
                    .ok_or_else(|| ApiError::internal("the machine of a host is not there"))?,
                labels: row.labels.clone(),
                drivers: drivers_of(&row.drivers),
                ports: row
                    .ports
                    .as_ref()
                    .and_then(|saved| serde_json::from_value(saved.clone()).ok()),
                ports_revision: row.ports_revision,
                ports_proposal: crate::host_ports::proposal_of(&ctx.app, row.id),
                capacity,
                declared: host_declared,
                schedulable: row.schedulable,
                when_full: HostWhenFull {
                    value: own.unwrap_or(system),
                    own: own.is_some(),
                },
                storages: storages_of(&row.storages),
                running: HostRunning {
                    provider: row.provider_units,
                    environment: row.environment_units,
                },
                mine: row.mine,
                revision: row.revision,
                access: access.get(&row.id).cloned().ok_or_else(|| {
                    ApiError::internal("what the caller holds on a host was not read")
                })?,
            })
        })
        .collect()
}
orch_api_base::__api_bind_60ce0f2a85!();

/// Bounded inventory rows use the normal host view without another visibility scan.
pub(crate) async fn inventory(
    ctx: &Ctx,
    conn: &mut Conn,
    principal: &Principal,
    seen: &[resources::Seen],
) -> ApiResult<Vec<Host>> {
    let prepared = prepare_inventory(ctx, conn, principal, seen).await?;
    show_inventory_prepared(ctx, conn, principal, &prepared).await
}
orch_api_base::__api_bind_5f012c09b2!();

pub(crate) async fn prepare_inventory(
    ctx: &Ctx,
    conn: &mut Conn,
    principal: &Principal,
    seen: &[resources::Seen],
) -> ApiResult<PreparedInventory> {
    let ids: Vec<_> = seen.iter().map(|each| each.resource.id).collect();
    let rows = queries::hosts(conn, &ids, principal.user()).await?;
    let standing = seen
        .iter()
        .map(|each| {
            (
                each.resource.id,
                Standing {
                    admin_access: each.admin_access,
                    admin_place: each.admin_place,
                    participating: each.participating,
                    admin_only: each.admin_only.clone(),
                    owner: each.owner,
                    administers: each.administers,
                    held: each.held.clone(),
                },
            )
        })
        .collect();
    prepare_host_views(ctx, conn, principal, rows, standing).await
}
orch_api_base::__api_bind_5b3da33bcf!();

/// Memory load for ordering uses the scheduler's same declarations and reported capacity.
pub(crate) async fn inventory_loads(conn: &mut Conn, ids: &[Id]) -> ApiResult<orch_types::Json> {
    let loads = orch_db::queries::resources::hosting::loads(conn, ids).await?;
    let mut by_host: HashMap<Id, Vec<_>> = HashMap::new();
    for load in loads {
        by_host.entry(load.host_id).or_default().push(load);
    }
    let capacities: Vec<(Id, Json)> =
        sqlx::query_as("SELECT id,capacity FROM hosts WHERE id=ANY($1)")
            .bind(ids)
            .fetch_all(conn)
            .await
            .map_err(DbError::from)?;
    Ok(Json::Object(
        capacities
            .into_iter()
            .map(|(id, capacity)| {
                let declared =
                    orch_engine::places::declared_of(by_host.get(&id).map_or(&[], Vec::as_slice));
                let capacity = amounts(&capacity).memory_mb;
                let load = if capacity > 0 {
                    json!(declared.memory_mb as f64 / capacity as f64)
                } else {
                    Json::Null
                };
                (id.to_string(), load)
            })
            .collect(),
    ))
}
orch_api_base::__api_bind_2109b1c7fb!();

pub(crate) async fn show(
    ctx: &Ctx,
    conn: &mut Conn,
    principal: &Principal,
    id: Id,
) -> ApiResult<Host> {
    let prepared = prepare_single(ctx, conn, principal, id).await?;
    show_inventory_prepared(ctx, conn, principal, &prepared)
        .await?
        .pop()
        .ok_or_else(|| ApiError::internal("a host was read and is not shown"))
}
orch_api_base::__api_bind_8c15bb6b04!();

/// The same passive individual Host factory, before rendering or a Get-only ports probe.
pub(crate) async fn prepare_single(
    ctx: &Ctx,
    conn: &mut Conn,
    principal: &Principal,
    id: Id,
) -> ApiResult<PreparedInventory> {
    let row = queries::hosts(conn, &[id], principal.user())
        .await?
        .pop()
        .ok_or_else(ApiError::not_found)?;
    let object = ObjectRef {
        kind: ResourceKind::Host.into(),
        id,
    };
    let effective = resources::effective(conn, principal, object, Policy::default())
        .await
        .map_err(ApiError::internal)?;
    let standing = HashMap::from([(
        id,
        Standing {
            admin_access: effective.admin_access,
            admin_place: effective.admin_place,
            participating: effective.participating,
            admin_only: effective.admin_only,
            owner: effective.owner,
            administers: effective.administers,
            held: effective.held,
        },
    )]);
    prepare_host_views(ctx, conn, principal, vec![row], standing).await
}

/// Makes the token with which a host enrolls: single use, and the host that uses it is the
/// caller's and has the home asked for. Who may use it is the page of the host to decide once it has
/// enrolled; its creation choice is bound to the token's one-use server ledger.
async fn token_create(
    ctx: Ctx,
    (): (),
    body: api::HostEnrollmentTokenCreateBody,
) -> ApiResult<EnrollmentToken> {
    let (ctx, mut conn, principal) = begin_mutation(&ctx).await?;
    let (_, name_hint) = enrollment::validate(&ctx, &mut conn, &body).await?;
    if let Some(home) = body.home_id {
        let (_, kind) = placed(&mut conn, home).await?;
        if kind != NodeKind::Org {
            return Err(invalid("home_id", "a host is at home in an org"));
        }
    }
    let members_make = match body.home_id {
        Some(home) => home_policies(&mut conn, home).await?.members_make,
        None => Vec::new(),
    };
    let policy = match body.home_id {
        Some(home) => policy_at(&mut conn, home).await?,
        None => Policy::default(),
    };
    match ownership::may_make(
        &mut conn,
        &principal,
        ResourceKind::Host,
        body.home_id,
        &members_make,
        policy,
    )
    .await
    {
        Ok(Making::Allowed(Basis::Member | Basis::Rules(_) | Basis::SystemAdmin)) => {}
        Ok(Making::Refused(why)) => {
            return Err(match body.home_id {
                Some(home) => refused_making(&mut conn, home, why).await,
                None => {
                    refusals::system_admin_only("only a system admin adds a host of the system")
                }
            });
        }
        Err(error) => return Err(refusals::problem(&mut conn, error).await),
    }
    let choices = body.delegate_policy.map(|handover| {
        orch_link_contract::enrollment_choices::EnrollmentChoices {
            roles: vec![orch_link_contract::session::Role::Node],
            delegate: if handover {
                vec!["*".into()]
            } else {
                Vec::new()
            },
            dedicated: false,
        }
    });
    let request = TokenRequest {
        created_by: principal.user(),
        purpose: TokenFor::Host { home: body.home_id },
        name_hint,
    };
    let certificates = ctx.app.link.certificates();
    let prepared = certificates
        .prepare_host_token_choices(&mut conn, &request, body.access, choices.as_ref())
        .await
        .map_err(enrollment::fault)?;
    let origin =
        orch_authz::CapturedOperation::capture(principal.caller()).map_err(ApiError::internal)?;
    let raw =
        crate::key_operations::native::http_origin::capture_operation(&ctx, &mut conn, &origin)
            .await?;
    let frame = raw
        .prepare::<orch_engine::host_enrollment::Creation>(
            &mut conn,
            ctx.app.clock.as_ref(),
            orch_engine::host_enrollment::Destination { home: body.home_id },
        )
        .await
        .map_err(enrollment::mapped)?;
    let packet = orch_engine::host_enrollment::Issuer::capture(
        frame
            .http_origin()
            .cloned()
            .ok_or_else(|| ApiError::internal("the host token lost its HTTP issuer"))?,
        prepared.binding(),
        frame.principal().caller(),
    )
    .map_err(enrollment::mapped)?;
    let accepted = frame.principal().caller().clone();
    let made = certificates
        .apply_host_token(&mut conn, prepared, || {
            frame
                .into_parts()
                .first_effect
                .check(ctx.app.clock.as_ref())
                .map_err(enrollment::mapped)
        })
        .await?
        .map_err(enrollment::fault)?;
    if !orch_db::queries::resources::set_enrollment_issuer_origin(
        &mut conn,
        &packet.token().hash,
        &serde_json::to_value(&packet).map_err(ApiError::internal)?,
    )
    .await?
    {
        return Err(ApiError::internal(
            "the original host enrollment reservation disappeared",
        ));
    }
    let current = packet
        .prepare(&mut conn, ctx.app.clock.as_ref())
        .await
        .map_err(enrollment::mapped)?;
    current
        .check_deadline(ctx.app.clock.as_ref())
        .map_err(enrollment::mapped)?;
    let installation = super::machines::installation_config(&ctx, &mut conn).await?;
    conn.commit().await.map_err(DbError::from)?;
    current
        .check_deadline(ctx.app.clock.as_ref())
        .map_err(enrollment::mapped)?;
    ctx.publication.retain_ceiling(&accepted)?;
    let reply = EnrollmentToken {
        receipt: Some(made.receipt),
        commands: choices.as_ref().map_or_else(
            || enrollment_commands(&installation, &made.token, Installer::Node),
            |choices| {
                enrollment_commands_choices(&installation, &made.token, Installer::Node, choices)
            },
        ),
        token: made.token,
        expires_at: made.expires_at,
    };
    crate::key_operations::publication::receipt(&ctx, &reply)?;
    Ok(reply)
}

async fn stale(ctx: &Ctx, conn: &mut Conn, principal: &Principal, id: Id) -> ApiError {
    let current = show(ctx, conn, principal, id).await.ok();
    ApiError::new(
        ErrorCode::ConflictStaleRevision,
        "the host was changed since it was read",
    )
    .with("current", current)
}

/// Changes a host: its name, its labels, whether it takes new environments, and what it does when
/// it is full.
/// The declaration of host ports a host has saved.
fn saved_ports(row: &HostRow) -> Option<HostPorts> {
    row.ports
        .as_ref()
        .and_then(|saved| serde_json::from_value(saved.clone()).ok())
}

/// Has the host's node check a new declaration of host ports under its own ceiling, before anything is
/// written and outside any transaction (the node may take seconds): answers the revision it accepted it at.
async fn accepted_ports(ctx: &Ctx, id: Id, declaration: &HostPorts) -> ApiResult<i64> {
    let row = {
        let mut conn = ctx.app.db.acquire().await?;
        let principal = authorization::principal(ctx, &mut conn).await?;
        queries::hosts(&mut conn, &[id], principal.user())
            .await?
            .pop()
            .ok_or_else(ApiError::not_found)?
    };
    if saved_ports(&row).as_ref() == Some(declaration) {
        sync_ports_policy(ctx, row.machine_id, Some(declaration.clone())).await?;
        return Ok(row.ports_revision);
    }
    let connected = {
        let mut conn = ctx.app.db.acquire().await?;
        orch_db::queries::resources::machine(&mut conn, row.machine_id)
            .await?
            .is_some_and(|machine| {
                crate::routes::resources::view::is_online(&ctx.app, machine.id, machine.online)
            })
    };
    if !connected {
        return Err(ApiError::new(
            ErrorCode::SourceOffline,
            "the host's node is not connected: a declaration of host ports is saved once its node accepted it",
        ));
    }
    let revision = row.ports_revision + 1;
    let answer = crate::host_ports::ask(
        &ctx.app,
        id,
        row.machine_id,
        Some(declaration.clone()),
        revision,
    )
    .await
    .map_err(|_| {
        ApiError::new(
            ErrorCode::SourceOffline,
            "the host's node did not answer: a declaration of host ports is saved once its node accepted it",
        )
    })?;
    if !answer.accepted || answer.revision != revision {
        return Err(ApiError::new(
            ErrorCode::PortsNotAllowed,
            answer
                .reason
                .unwrap_or_else(|| "the host's node did not accept the declaration".to_owned()),
        ));
    }
    sync_ports_policy(ctx, row.machine_id, Some(declaration.clone())).await?;
    Ok(revision)
}

async fn sync_ports_policy(ctx: &Ctx, machine: Id, publish: Option<HostPorts>) -> ApiResult<()> {
    let mut conn = ctx.app.db.acquire().await?;
    let facts = orch_db::queries::environment_facts::machine(&mut conn, machine, None).await?;
    let mut policy = facts
        .and_then(|facts| facts.policy)
        .and_then(|policy| {
            serde_json::from_value::<orch_link_contract::policy::LocalPolicy>(policy).ok()
        })
        .ok_or_else(|| {
            ApiError::new(
                ErrorCode::SourceOffline,
                "the machine has not reported its ports policy",
            )
        })?;
    if policy.ports.publish == publish {
        return Ok(());
    }
    policy.ports.publish = publish;
    drop(conn);
    super::machines::policy_update_on(
        ctx.clone(),
        machine,
        std::collections::BTreeMap::from([("ports".into(), json!(policy.ports))]),
    )
    .await?;
    Ok(())
}

async fn update(ctx: Ctx, (): (), body: api::HostUpdateBody) -> ApiResult<Host> {
    let id = ctx.id("id")?;
    let name = body
        .name
        .as_deref()
        .map(|name| clean_name("name", name))
        .transpose()?;
    let labels = body
        .labels
        .as_deref()
        .map(|labels| clean_labels("labels", labels))
        .transpose()?;
    // A declaration of host ports is checked by the host's node before the change is written.
    let accepted = match &body.ports {
        Some(Some(declaration)) => Some(accepted_ports(&ctx, id, declaration).await?),
        Some(None) => {
            let mut conn = ctx.app.db.acquire().await?;
            let principal = authorization::principal(&ctx, &mut conn).await?;
            let host = queries::hosts(&mut conn, &[id], principal.user())
                .await?
                .pop()
                .ok_or_else(ApiError::not_found)?;
            drop(conn);
            // Clearing what is not there changes nothing, and needs no node.
            if saved_ports(&host).is_some() {
                sync_ports_policy(&ctx, host.machine_id, None).await?;
            }
            None
        }
        _ => None,
    };
    let (ctx, mut tx, principal) = begin_mutation(&ctx).await?;
    let row = queries::hosts(&mut tx, &[id], principal.user())
        .await?
        .pop()
        .ok_or_else(ApiError::not_found)?;
    if body.schedulable == Some(true)
        && orch_db::queries::loss::machine_lost(&mut tx, row.machine_id).await?
    {
        return Err(ApiError::new(
            ErrorCode::PlanBlocked,
            "A host declared lost cannot take new work",
        ));
    }
    // Only what differs is a change: asking for what is there changes nothing, and moves nothing.
    let when_full = body.when_full.map(|value| value.map(when_full_word));
    let change = HostChange {
        name: name.as_deref().filter(|name| *name != row.name),
        labels: labels
            .as_deref()
            .filter(|labels| *labels != row.labels.as_slice()),
        schedulable: body.schedulable.filter(|each| *each != row.schedulable),
        when_full: when_full.filter(|each| *each != row.when_full.as_deref()),
    };
    let ports = body
        .ports
        .clone()
        .filter(|wanted| *wanted != saved_ports(&row));
    if change == HostChange::default() && ports.is_none() {
        if row.revision != body.expected_revision {
            return Err(stale(&ctx, &mut tx, &principal, id).await);
        }
        return show(&ctx, &mut tx, &principal, id).await;
    }
    if change != HostChange::default()
        && !queries::change_host(&mut tx, id, body.expected_revision, &change, ctx.now).await?
    {
        return Err(stale(&ctx, &mut tx, &principal, id).await);
    }
    if let Some(ports) = &ports {
        let revision = match ports {
            Some(_) => accepted.ok_or_else(|| {
                ApiError::internal("a declaration of host ports was not checked by its node")
            })?,
            None => row.ports_revision + 1,
        };
        let written = ports
            .as_ref()
            .map(serde_json::to_value)
            .transpose()
            .map_err(ApiError::internal)?;
        // The revision was checked by the change just written, where there was one.
        let expected = (change == HostChange::default()).then_some(body.expected_revision);
        if !queries::set_host_ports(&mut tx, id, expected, written.as_ref(), revision, ctx.now)
            .await?
        {
            return Err(stale(&ctx, &mut tx, &principal, id).await);
        }
        let who = actor_name(&ctx)?;
        record(
            &ctx,
            &mut tx,
            orch_db::audit::action!(AuditAction::HostPortsChanged),
            id,
            Home {
                node: row.home_id,
                org: row.org_id,
            },
            &format!("{who} changed the host ports of {}", row.name),
            json!({
                "host": id,
                "incoming_address": ports.as_ref().map(|each| each.incoming_address.clone()),
                "listen": ports.as_ref().map(|each| each.listen.clone()),
                "ranges": ports.as_ref().map(|each| each.ranges.clone()),
                "revision": revision,
            }),
        )
        .await?;
        if change == HostChange::default() {
            let changed = show(&ctx, &mut tx, &principal, id).await?;
            tx.commit().await.map_err(DbError::from)?;
            ports_changed(&ctx, id, ports.is_none()).await;
            return Ok(changed);
        }
    }
    let who = actor_name(&ctx)?;
    record(
        &ctx,
        &mut tx,
        orch_db::audit::action!(AuditAction::HostUpdated),
        id,
        Home {
            node: row.home_id,
            org: row.org_id,
        },
        &format!("{who} changed the host {}", row.name),
        json!({
            "host": id,
            "name": change.name,
            "labels": change.labels,
            "schedulable": change.schedulable,
            "when_full": change.when_full,
        }),
    )
    .await?;
    let changed = show(&ctx, &mut tx, &principal, id).await?;
    tx.commit().await.map_err(DbError::from)?;
    if let Some(ports) = &ports {
        ports_changed(&ctx, id, ports.is_none()).await;
    }
    Ok(changed)
}

/// What a saved change of a host's declaration does to the host openings it holds: a cleared declaration
/// ends them on the node and leaves them unavailable until one is saved again; a changed one publishes each
/// again under it (a changed listen address rebinds).
async fn ports_changed(ctx: &Ctx, host: Id, cleared: bool) {
    let held = match ctx.app.db.acquire().await {
        Ok(mut conn) => orch_db::queries::ports::host_openings_on(&mut conn, host)
            .await
            .unwrap_or_default(),
        Err(_) => Vec::new(),
    };
    if cleared {
        if let Ok(mut conn) = ctx.app.db.acquire().await {
            for (opening, revision) in &held {
                let _ = orch_db::queries::ports::host_published(
                    &mut conn,
                    *opening,
                    *revision,
                    false,
                    Some("the host's declaration of host ports was cleared"),
                )
                .await;
            }
        }
        let ids: Vec<Id> = held.iter().map(|(opening, _)| *opening).collect();
        crate::host_ports::unpublish_in_background(&ctx.app, &ids);
    } else {
        for (opening, _) in held {
            crate::host_ports::publish_in_background(&ctx.app, opening);
        }
    }
}

// ---------------------------------------------------------------- what runs on a host

/// The word the API writes a unit's kind in, and the one it is stored in.
fn unit_kind_word(kind: UnitKind) -> &'static str {
    match kind {
        UnitKind::Environment => "environment",
        UnitKind::Provider => "provider",
    }
}

/// The runtimes of a host as the API shows them, for any number of them in the same few statements.
async fn runtime_views(
    ctx: &Ctx,
    conn: &mut Conn,
    runtimes: Vec<RuntimeFull>,
) -> ApiResult<Vec<Runtime>> {
    let environment_ids: Vec<Id> = runtimes
        .iter()
        .filter_map(|row| row.environment_id)
        .collect();
    let provider_ids: Vec<Id> = runtimes.iter().filter_map(|row| row.provider_id).collect();
    let machine_ids: Vec<Id> = runtimes.iter().filter_map(|row| row.machine_id).collect();
    let template_ids: Vec<Id> = runtimes.iter().map(|row| row.template_id).collect();
    let environments: HashMap<Id, EnvironmentRef> =
        environment_refs(conn, &environment_ids, &[], orch_types::Time::new(ctx.now))
            .await?
            .into_iter()
            .map(|(_, each)| (each.id, each))
            .collect();
    // An environment whose place is in the Trash cannot be opened until the place is restored: its row says so.
    let trashed =
        orch_db::queries::resources::routes::environments_in_trash(conn, &environment_ids).await?;
    let providers: HashMap<Id, ProviderRef> = provider_refs(conn, &provider_ids, &[])
        .await?
        .into_iter()
        .map(|(_, each)| (each.id, each))
        .collect();
    let machines = machine_refs(&ctx.app, conn, &machine_ids).await?;
    let templates = environment_queries::template_names(conn, &template_ids).await?;
    let runtime_ids: Vec<Id> = runtimes.iter().map(|row| row.id).collect();
    let networks = crate::routes::environments::network::of_runtimes(conn, &runtime_ids).await?;
    let updates = ctx
        .app
        .engine
        .pending_runtime_updates(conn, &runtime_ids)
        .await
        .map_err(ApiError::internal)?;
    runtimes
        .into_iter()
        .map(|row| {
            let name = templates
                .iter()
                .find(|(id, _, _)| *id == row.template_id)
                .map(|(_, name, _)| name.clone())
                .unwrap_or_default();
            Ok(Runtime {
                network: networks
                    .get(&row.id)
                    .cloned()
                    .unwrap_or_else(|| crate::routes::environments::network::state_of(None, false)),
                id: row.id,
                kind: parse(&row.kind)?,
                host_id: row.host_id,
                driver: row.driver.clone(),
                unit_name: row.unit_name.clone(),
                state: row.state.clone(),
                state_detail: row.state_detail.clone(),
                generation: i64::from(row.generation),
                machine: row.machine_id.and_then(|id| machines.get(&id).cloned()),
                template: TemplateRef {
                    id: row.template_id,
                    name,
                },
                updates: updates.get(&row.id).map_or(0, |updates| {
                    i64::try_from(updates.len()).unwrap_or(i64::MAX)
                }),
                successor_of: row.successor_of,
                remove_at: row.remove_at.map(orch_types::Time::new),
                environment: row
                    .environment_id
                    .and_then(|id| environments.get(&id).cloned()),
                in_trash: row.environment_id.is_some_and(|id| trashed.contains(&id)),
                provider: row.provider_id.and_then(|id| providers.get(&id).cloned()),
                last_active_at: row.last_active_at.map(orch_types::Time::new),
            })
        })
        .collect()
}

/// The runtime `runtime` of the host `host`: it is not found under another host.
async fn runtime_of_host(conn: &mut Conn, host: Id, runtime: Id) -> ApiResult<RuntimeFull> {
    environment_hosting::runtime(conn, runtime)
        .await?
        .filter(|row| row.host_id == host)
        .ok_or_else(ApiError::not_found)
}

/// Everything that runs on a host, whoever's it is.
async fn runtime_list(
    ctx: Ctx,
    query: api::HostRuntimeListQuery,
    (): (),
) -> ApiResult<orch_api_contract::common::Page<Runtime>> {
    let host = ctx.id("id")?;
    let mut conn = ctx.app.db.acquire().await?;
    orch_db::queries::resources::hosting::host(&mut conn, host)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let found =
        environment_hosting::runtimes_on(&mut conn, host, query.kind.map(unit_kind_word)).await?;
    let chronology: Vec<_> = found.iter().map(|row| row.created_at).collect();
    let rows = runtime_views(&ctx, &mut conn, found).await?;
    let rows: Vec<_> = chronology.into_iter().zip(rows).collect();
    let page = crate::collection::snapshot(
        &query.collection(),
        &format!("host-runtimes:{}:{host}:{:?}", ctx.user()?.id(), query.kind),
        rows,
        |(at, row)| (-at.timestamp_micros(), row.id),
        |(_, row)| {
            format!(
                "{} {} {} {}",
                row.environment
                    .as_ref()
                    .map_or("", |item| item.name.as_str()),
                row.provider.as_ref().map_or("", |item| item.name.as_str()),
                row.driver,
                row.state
            )
        },
        false,
    )?;
    Ok(orch_api_contract::common::Page {
        items: page.items.into_iter().map(|(_, row)| row).collect(),
        next_cursor: page.next_cursor,
    })
}

/// What a request to force the stop or the removal of an environment's unit is told: that is for a provider's unit,
/// and nothing is changed.
fn force_is_for_providers() -> ApiError {
    ApiError::new(
        ErrorCode::PlanBlocked,
        "Stopping or deleting by force is for a provider's runtime; the unit of an environment is stopped or deleted without it.",
    )
    .with("reason", "force_environment")
    .with("can_force", false)
}

/// Stops the selected unit on the host, returning credentials and respecting active work.
async fn runtime_stop(
    ctx: Ctx,
    (): (),
    body: api::HostRuntimeStopBody,
) -> ApiResult<api::HostRuntimeStopResponse> {
    let host = ctx.id("id")?;
    let runtime = ctx.id("runtime_id")?;
    let (ctx, mut tx, principal) = begin_mutation(&ctx).await?;
    let row = runtime_of_host(&mut tx, host, runtime).await?;
    let caller = orch_engine::commands::host_unit::admit(&mut tx, principal.caller(), host)
        .await
        .map_err(ApiError::engine)?;
    let principal = Principal::load(&mut tx, caller, principal.now())
        .await
        .map_err(orch_engine::EngineError::from)
        .map_err(ApiError::engine)?;
    let captured =
        orch_authz::CapturedOperation::capture(principal.caller()).map_err(ApiError::internal)?;
    let http =
        crate::key_operations::native::http_origin::capture_operation(&ctx, &mut tx, &captured)
            .await?;
    let selected = runtime_reply::Input::capture(&mut tx, &row).await?;
    let accepted = principal.caller().clone();
    http.scope(async {
        if row.kind == "provider" {
            ctx.app
                .engine
                .stop_host_provider_unit_in(
                    tx,
                    &principal,
                    &crate::sign_in::origin(&ctx),
                    host,
                    runtime,
                    body.interrupt,
                    body.force == Some(true),
                )
                .await
                .map_err(super::provider_runtime::refused)?;
            return Ok(());
        }
        if row.environment_id.is_none() || row.kind != "environment" {
            return Err(ApiError::new(
                ErrorCode::PlanBlocked,
                "this unit has no environment or provider",
            ));
        }
        if body.force == Some(true) {
            return Err(force_is_for_providers());
        }
        ctx.app
            .engine
            .stop_host_environment_unit_in(
                tx,
                &principal,
                &crate::sign_in::origin(&ctx),
                host,
                runtime,
                body.interrupt,
            )
            .await
            .map_err(|error| match error {
                StopError::NotFound => ApiError::not_found(),
                StopError::NotManaged => ApiError::new(ErrorCode::PlanBlocked, error.to_string()),
                StopError::Busy(turns) => ApiError::new(
                    ErrorCode::ResourceInUse,
                    "turns run in the environment; stop it with interrupt to end them first",
                )
                .with("turns", turns),
                StopError::Unavailable(status) => ApiError::new(
                    ErrorCode::PlanBlocked,
                    format!("the environment is {status}"),
                ),
                StopError::CredentialReturnFailed(why) => {
                    ApiError::new(ErrorCode::CredentialReturnFailed, why)
                }
                StopError::Host(why) => ApiError::new(ErrorCode::EnvironmentUnavailable, why),
                StopError::Internal(error) => ApiError::engine(error),
            })?;
        Ok(())
    })
    .await?;
    runtime_reply::render(&ctx, &accepted, selected).await
}

/// Takes this exact environment or provider unit away from its host. Provider removal uses its
/// durable lifecycle job, retaining volumes unless requested. Active work prevents acceptance.
async fn runtime_delete(ctx: Ctx, query: api::HostRuntimeDeleteQuery, (): ()) -> ApiResult<()> {
    let host = ctx.id("id")?;
    let runtime = ctx.id("runtime_id")?;
    let (ctx, mut tx, principal) = begin_mutation(&ctx).await?;
    let row = runtime_of_host(&mut tx, host, runtime).await?;
    if query.confirm != row.unit_name {
        return Err(invalid("confirm", "the name of the unit, to be sure"));
    }
    if row.kind == "provider" {
        return ctx
            .app
            .engine
            .remove_host_provider_unit_in(
                tx,
                &principal,
                &crate::sign_in::origin(&ctx),
                host,
                runtime,
                query.volumes == Some(true),
                query.force == Some(true),
            )
            .await
            .map_err(super::provider_runtime::refused);
    }
    let Some(environment) = row.environment_id.filter(|_| row.kind == "environment") else {
        return Err(ApiError::new(
            ErrorCode::PlanBlocked,
            "this unit has no environment or provider",
        ));
    };
    if query.force == Some(true) {
        return Err(force_is_for_providers());
    }
    if !orch_db::queries::jobs::open_of_environment(&mut tx, environment)
        .await?
        .is_empty()
    {
        return Err(ApiError::new(
            ErrorCode::PlanBlocked,
            "a job works on the environment",
        ));
    }
    let turns = environment_hosting::active_turns(&mut tx, environment).await?;
    if turns > 0 {
        return Err(
            ApiError::new(ErrorCode::ResourceInUse, "turns run in the environment")
                .with("turns", turns),
        );
    }
    if query.volumes == Some(true) {
        let bound = environment_queries::threads_bound(&mut tx, environment).await?;
        if bound > 0 {
            return Err(ApiError::new(
                ErrorCode::ResourceInUse,
                "threads are bound to the environment, whose volumes would go with its unit",
            )
            .with("threads", bound));
        }
        if ctx
            .app
            .engine
            .schedule_environment_removal(
                &mut tx,
                environment,
                Some(principal.user()),
                ctx.now,
                ctx.now,
            )
            .await
            .map_err(ApiError::internal)?
        {
            let env = environment_hosting::environment(&mut tx, environment)
                .await?
                .ok_or_else(ApiError::not_found)?;
            let promise = orch_db::queries::environments::retained::removal(&mut tx, environment)
                .await?
                .ok_or_else(ApiError::not_found)?;
            let mut entry = orch_db::audit::Entry::new(
                orch_db::audit::Actor::User(principal.user()),
                "environment.removal_scheduled",
                "environment",
                Some(environment),
                "Removal of the environment was scheduled by its host manager",
            );
            entry.history = true;
            entry.node_id = Some(env.home_node_id);
            entry.org_id = Some(env.org_id);
            entry.environment_id = Some(environment);
            entry.details = json!({"reason":"host_manager","runtime":runtime,"at":ctx.now,"removal_revision":promise.removal_revision,"keep_days":promise.removed_keep_days});
            orch_db::audit::append(&mut tx, &entry, &crate::sign_in::origin(&ctx), ctx.now).await?;
        }
    } else {
        // The unit goes, the volumes stay: the environment is stopped, and its next start makes a new unit on them.
        environment_hosting::retire_runtime(
            &mut tx,
            runtime,
            Some("removed by the host's manager"),
            ctx.now,
        )
        .await?;
        environment_hosting::set_status(
            &mut tx,
            environment,
            &["running", "offline", "stopped", "failed"],
            "stopped",
            None,
            ctx.now,
        )
        .await?;
    }
    let who = actor_name(&ctx)?;
    record(
        &ctx,
        &mut tx,
        AuditAction::HostUpdated,
        host,
        Home::default(),
        &format!("{who} removed the unit {} from the host", row.unit_name),
        json!({ "host": host, "runtime": runtime, "environment": environment, "volumes": query.volumes == Some(true) }),
    )
    .await?;
    tx.commit().await.map_err(DbError::from)?;
    ctx.app.engine.kick();
    Ok(())
}

#[path = "hosts/enrollment.rs"]
pub mod enrollment;

#[path = "hosts/read.rs"]
pub mod read;

#[path = "hosts/runtime_reply.rs"]
mod runtime_reply;

#[path = "hosts/update_now.rs"]
pub mod update_now;

#[cfg(any(test, feature = "test-support"))]
pub mod tests {

    use super::*;
    #[cfg(any(test, feature = "test-support"))]
    fn amounts_are_read_as_a_node_reports_them_or_as_the_api_names_them() {
        assert_eq!(
            amounts(&json!({ "cpus": 4, "memory_mb": 8192, "disk_gb": 100 })),
            Amounts {
                cpu_millis: 4000,
                memory_mb: 8192,
                disk_gb: 100
            }
        );
        assert_eq!(amounts(&json!({ "cpus": 0.5 })).cpu_millis, 500);
        assert_eq!(amounts(&json!({ "cpu_millis": 1500 })).cpu_millis, 1500);
        assert_eq!(
            amounts(&json!({})),
            Amounts {
                cpu_millis: 0,
                memory_mb: 0,
                disk_gb: 0
            }
        );
    }
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn __api_run_amounts_are_read_as_a_node_reports_them_or_as_the_api_names_them() {
        self::amounts_are_read_as_a_node_reports_them_or_as_the_api_names_them()
    }

    #[cfg(any(test, feature = "test-support"))]
    fn what_a_node_reports_of_its_drivers_and_storages_is_shown_and_what_is_not_readable_is_left_out()
     {
        let drivers = drivers_of(&json!({
            "docker": {
                "name": "docker",
                "title": "Docker",
                "spec_schemas": { "environment": {}, "provider": {}, "elsewhere": {} },
                "runtime_classes": ["runc", "gvisor"]
            },
            "host": { "title": "Plain processes" }
        }));
        assert_eq!(drivers.len(), 2);
        assert_eq!(drivers[0].name, "docker");
        assert_eq!(
            drivers[0].creates,
            [UnitKind::Environment, UnitKind::Provider]
        );
        assert_eq!(drivers[0].runtime_classes, ["runc", "gvisor"]);
        assert_eq!(drivers[1].name, "host");
        assert!(drivers[1].creates.is_empty() && drivers[1].runtime_classes.is_empty());
        assert!(drivers_of(&json!([1, 2])).is_empty());
        let storages = storages_of(&json!([
            { "name": "fast", "default": true, "capacity_gb": 500, "free_gb": 200, "private_views": false },
            { "name": "broken" }
        ]));
        assert_eq!(storages.len(), 1);
        assert_eq!(storages[0].name, "fast");
    }
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn __api_run_what_a_node_reports_of_its_drivers_and_storages_is_shown_and_what_is_not_readable_is_left_out()
     {
        self::what_a_node_reports_of_its_drivers_and_storages_is_shown_and_what_is_not_readable_is_left_out()
    }

    #[cfg(any(test, feature = "test-support"))]
    fn labels_are_trimmed_kept_once_and_bounded() {
        let labels = |each: &[&str]| {
            each.iter()
                .map(|label| (*label).to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            clean_labels("labels", &labels(&[" gpu ", "fast", "gpu"])).unwrap(),
            ["gpu", "fast"]
        );
        assert!(clean_labels("labels", &labels(&["  "])).is_err());
        assert!(clean_labels("labels", &labels(&[&"l".repeat(41)])).is_err());
        assert!(clean_labels("labels", &labels(&["a\nb"])).is_err());
        let many: Vec<String> = (0..33).map(|index| format!("label{index}")).collect();
        assert!(clean_labels("labels", &many).is_err());
        assert!(clean_labels("labels", &many[..32]).is_ok());
    }
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn __api_run_labels_are_trimmed_kept_once_and_bounded() {
        self::labels_are_trimmed_kept_once_and_bounded()
    }
}
