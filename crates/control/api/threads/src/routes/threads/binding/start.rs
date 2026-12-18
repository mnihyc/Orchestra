//! Binding choices before a topic's first thread, judged in an existing environment or the resolved template.

use super::*;

use orch_api_contract::binding::NodeBindingOptionsGet;

use orch_api_contract::binding::NodeBindingOptionsGetQuery;

use orch_db::queries::hierarchy;

use orch_types::Json;

use serde_json::json;
pub(super) fn mount(registry: &mut Registry) {
    registry.on_snapshot_read_with_optional_operation(
        NodeBindingOptionsGet,
        crate::key_operations::native::selected::<operation::Options>,
        crate::key_operations::native::selected_read::<operation::Options>,
    );
}

fn bound_ref(node: &mut NodeRef, bounds: &crate::routes::access::page::NameBounds) {
    if bounds.limited && !bounds.nodes.contains(&node.id) {
        node.name = None;
        node.thread_display = None;
        node.redacted = true;
    }
}

fn bound_summary(summary: &mut AccessSummary, bounds: &crate::routes::access::page::NameBounds) {
    if let Some(NodeOrSystem::Node(node)) = &mut summary.from {
        bound_ref(node, bounds);
    }
}

/// How much of the answer is made: everything, what a picker draws (`choice`), or that with the previews of the page a thread
/// made here would start with (`access`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Detail {
    Full,
    Choice,
    Access,
}

impl Detail {
    fn of(query: &NodeBindingOptionsGetQuery) -> ApiResult<Self> {
        match query.detail.as_deref() {
            None | Some("full") => Ok(Self::Full),
            Some("choice") => Ok(Self::Choice),
            Some("access") => Ok(Self::Access),
            Some(_) => Err(ApiError::invalid(
                "detail",
                "is `full`, `choice` or `access`",
            )),
        }
    }
}

/// What the query asks of the providers: one provider only (`provider_id`), and with less than the full detail what a picker
/// draws. The declarations of each model (native tools, request options, what the endpoint offers, option schemas) belong to the
/// model once chosen and the arrangements to the agent once chosen: only the agent the defaults name keeps its arrangements.
fn narrow_providers(
    providers: &mut Vec<BindingProvider>,
    query: &NodeBindingOptionsGetQuery,
    detail: Detail,
    defaults: &BindingDefaults,
) {
    if let Some(only) = query.provider_id {
        providers.retain(|provider| provider.provider.id == only);
    }
    if detail != Detail::Full {
        for provider in providers.iter_mut() {
            for model in &mut provider.models {
                model.option_constraints.clear();
                model.parameters.native_tools.clear();
                model.parameters.request_options = None;
                model.parameters.offered = None;
            }
            let chosen_provider = Some(provider.provider.id) == defaults.provider_id;
            for agent in &mut provider.agents {
                if !(chosen_provider && Some(agent.agent.id) == defaults.agent_id) {
                    agent.arrangements.clear();
                }
            }
        }
    }
}

async fn render_selected(
    ctx: &Ctx,
    conn: &mut Conn,
    principal: &Principal,
    value: &operation::Selected,
) -> ApiResult<BindingOptions> {
    let detail = Detail::of(&value.query)?;
    let context = &value.context;
    let id = context.node.id;
    let environment = context.judged.as_ref().map(|(environment, _)| environment);
    let offers = context.judged.as_ref().map(|(_, offers)| offers);
    let scope = match context.policy_scope {
        Some(id) => value
            .projection
            .names
            .refs(conn, principal, &[id])
            .await?
            .remove(&id),
        None => None,
    };
    let translation_scope = match context.settings.translation_scope {
        Some(id) => value
            .projection
            .names
            .refs(conn, principal, &[id])
            .await?
            .remove(&id),
        None => None,
    };
    let defaults = defaults_of(conn, principal, id).await?;
    let mut providers = providers_from(
        conn,
        principal,
        &ctx.app,
        &Ground {
            thread: id,
            settings: &context.settings,
            environment,
            offers,
            orch_tools: &context.orch_tools,
            scope: scope.as_ref(),
            translation_scope: translation_scope.as_ref(),
        },
        &value.providers,
        Some(&value.inputs),
        Some(&value.projection),
    )
    .await?;
    let preference = orch_settings::resolve(conn, Place::Node(id), keys::APPROVAL_MODE)
        .await
        .map_err(ApiError::internal)?;
    let preferred = context.settings.approval_mode;
    let source = preference.resolved.source;
    let mut source_node = match source.node {
        Some(node) => node_view::refs(conn, principal, &[node], Policy::default())
            .await?
            .remove(&node),
        None => None,
    };
    if let Some(node) = &mut source_node {
        bound_ref(node, &value.projection.names);
    }
    let source = orch_api_contract::settings::SettingSource {
        scope: serde_json::from_value(
            serde_json::to_value(source.scope).map_err(ApiError::internal)?,
        )
        .map_err(ApiError::internal)?,
        node: source_node,
    };
    for provider in &mut providers {
        for agent in &mut provider.agents {
            let Some(descriptor) = value
                .inputs
                .agents
                .iter()
                .find(|(row, _)| row.id == agent.agent.id)
                .and_then(|(_, descriptor)| descriptor.as_ref())
            else {
                continue;
            };
            let effective = orch_engine::binding::offered_approval_mode(descriptor, preferred).ok();
            let reason = if effective.is_none() {
                Some(orch_api_contract::binding::ApprovalDefaultReason::NoOrdinaryMode)
            } else if effective != Some(preferred) {
                Some(orch_api_contract::binding::ApprovalDefaultReason::NotDeclared)
            } else {
                None
            };
            let revision = blake3::hash(
                &serde_json::to_vec(&(preferred, &source, &descriptor.approval_modes))
                    .map_err(ApiError::internal)?,
            )
            .to_hex()
            .to_string();
            let mode = |mode| {
                serde_json::to_value(mode)
                    .map_err(ApiError::internal)
                    .and_then(|value| {
                        value
                            .as_str()
                            .map(str::to_owned)
                            .ok_or_else(|| ApiError::internal("an approval mode is not a string"))
                    })
            };
            agent.approval_resolution =
                Some(orch_api_contract::binding::ApprovalDefaultResolution {
                    preferred: mode(preferred)?,
                    effective: effective.map(mode).transpose()?,
                    reason,
                    source: source.clone(),
                    revision,
                });
        }
    }
    // A visible provider can still be requested. None of its models can start work here
    // until the person has a Work entry permitting this placement.
    for provider in &mut providers {
        if matches!(
            provider.reason.as_deref(),
            Some(NO_USE | NOT_ALLOWED_WHERE | SUBSCRIPTION_NOT_SHARED)
        ) {
            for model in provider.models.iter_mut().filter(|model| model.allowed) {
                model.allowed = false;
                model.reason = Some(ModelOptionReason::ExcludedByEntry);
            }
        }
    }
    let pools = if value.query.provider_id.is_none() {
        pools_of(conn, principal, &providers, &value.pools).await?
    } else {
        Vec::new()
    };
    narrow_providers(&mut providers, &value.query, detail, &defaults);
    let mut environments = environments_from(
        conn,
        principal,
        &ctx.app,
        id,
        Permission::EnvironmentUse,
        &value.environments,
        Some(&value.projection),
    )
    .await?;
    if context.node.kind == "project" {
        for entry in &mut environments {
            let used_here =
                orch_db::queries::binding_start::used_in_project(conn, entry.environment.id, id)
                    .await?;
            entry.used = if used_here {
                EnvironmentUse::Project
            } else if entry.threads > 0 {
                EnvironmentUse::Elsewhere
            } else {
                EnvironmentUse::Unused
            };
        }
    }
    let default_environment =
        default_environment_of(conn, principal, id, &environments, &value.projection.names).await?;
    let (mut access, mut new_environment) = access_of(conn, principal, id).await?;
    bound_summary(&mut access.managed, &value.projection.names);
    bound_summary(&mut access.connected, &value.projection.names);
    bound_summary(&mut new_environment, &value.projection.names);
    let mut hosts = value.hosts.clone();
    crate::routes::environments::places::name_host_choices(
        conn,
        &mut hosts,
        Some(&value.projection.names),
    )
    .await?;
    crate::routes::environments::places::group_host_choices(
        &ctx.app,
        conn,
        principal,
        &mut hosts,
        Some(&value.projection.names),
        Some(&value.projection.machines),
    )
    .await?;
    let hosts = hosts.into_iter().map(|host| host.place).collect::<Vec<_>>();
    let chosen_host = match value.query.host_id {
        Some(id) => Some(id),
        None if value.query.host_auto => None,
        None => setting::<orch_provider_contract::pools::Target>(
            conn,
            Place::Node(id),
            keys::ENV_HOST_ID,
        )
        .await
        .map_err(ApiError::internal)?
        .and_then(|target| target.single_host()),
    };
    if environment.is_some_and(|row| row.id.is_nil())
        && value.can_create.allowed
        && !hosts
            .iter()
            .any(|host| host.usable && chosen_host.is_none_or(|id| host.host.id == id))
    {
        for provider in &mut providers {
            for agent in &mut provider.agents {
                if agent.usable {
                    agent.usable = false;
                    agent.reason = Some("no_host".to_owned());
                }
            }
        }
    }
    let mut source = source_for(conn, principal, id).await?;
    if let Some(node) = &mut source.from {
        bound_ref(node, &value.projection.names);
    }
    let viewer_setting =
        orch_settings::resolve(conn, Place::Node(id), keys::THREADS_LET_VIEWERS_IN)
            .await
            .map_err(ApiError::internal)?;
    let viewer_value = viewer_setting
        .resolved
        .value
        .as_ref()
        .and_then(Json::as_bool)
        .ok_or_else(|| ApiError::internal("the viewer environment default is not a boolean"))?;
    let viewer_source = viewer_setting.resolved.source;
    let mut viewer_node = match viewer_source.node {
        Some(node) => node_view::refs(conn, principal, &[node], Policy::default())
            .await?
            .remove(&node),
        None => None,
    };
    if let Some(node) = &mut viewer_node {
        bound_ref(node, &value.projection.names);
    }
    let viewer_default = orch_api_contract::binding::BindingViewerDefault {
        value: viewer_value,
        source: orch_api_contract::settings::SettingSource {
            scope: serde_json::from_value(
                serde_json::to_value(viewer_source.scope).map_err(ApiError::internal)?,
            )
            .map_err(ApiError::internal)?,
            node: viewer_node,
        },
    };
    let ids = value
        .machines
        .iter()
        .map(|machine| machine.id)
        .collect::<Vec<_>>();
    let refs = machine_refs(&ctx.app, conn, &ids).await?;
    let owner_ids = value
        .machines
        .iter()
        .filter_map(|row| row.owner_id)
        .collect::<Vec<_>>();
    let owners = refusals::user_refs(conn, &owner_ids).await?;
    let owner_ids = value
        .machines
        .iter()
        .map(|row| (row.id, row.owner_id))
        .collect::<HashMap<_, _>>();

    let grouped = value
        .grouping
        .render(
            &ctx.app,
            conn,
            principal,
            Some(&value.projection.names),
            Some(&value.projection.machines),
        )
        .await?;
    let machines = value
        .machines
        .iter()
        .filter_map(|row| refs.get(&row.id).cloned())
        .map(|machine| BindingMachine {
            owner: owner_ids
                .get(&machine.id)
                .copied()
                .flatten()
                .and_then(|id| owners.get(&id).cloned()),
            grouping: grouped
                .get(&("machine".to_owned(), machine.id))
                .cloned()
                .unwrap_or_default(),
            environments: environments
                .iter()
                .filter(|entry| entry.machine.as_ref().is_some_and(|on| on.id == machine.id))
                .map(|entry| entry.environment.id)
                .collect(),
            machine,
        })
        .collect();
    // What a thread made here would let its readers do with the environment, and what its creator may give of it to an
    // agent, are asked together of one prospective thread.
    let (environment_readers, agent_access) = if detail == Detail::Choice {
        (None, None)
    } else {
        let (readers, access) =
            creation::previews(conn, principal, id, &value.query, environment).await?;
        (readers, Some(access))
    };
    Ok(BindingOptions {
        viewer_default: Some(viewer_default),
        environment_readers,
        defaults,
        providers,
        pools,
        environments,
        environment_default: context.environment_default,
        default_environment,
        source,
        access,
        agent_access,
        new_environment,
        can_create: value.can_create.clone(),
        hosts,
        machines,
    })
}

async fn allowed(conn: &mut Conn, decision: Decision) -> ApiResult<()> {
    match decision {
        Decision::Allowed { .. } => Ok(()),
        Decision::Refused(refusal) => Err(refusals::denied(conn, refusal).await?),
    }
}

async fn chosen_environment(
    conn: &mut Conn,
    principal: &Principal,
    id: Id,
    node: Id,
) -> ApiResult<environments::EnvironmentRow> {
    let row = environments::environment(conn, id)
        .await?
        .filter(|row| row.deleted_at.is_none() && row.remove_at.is_none())
        .ok_or_else(ApiError::not_found)?;
    let object = orch_access_contract::decisions::ObjectRef {
        kind: ObjectKind::Environment,
        id,
    };
    let decision = resources::needs(
        conn,
        principal,
        &resources::Needs {
            required: Permission::EnvironmentUse,
            anchor: object,
            through: Some(node),
            items: vec![resources::Need {
                object,
                permissions: vec![Permission::EnvironmentUse],
                options: None,
            }],
        },
        Policy::default(),
    )
    .await
    .map_err(ApiError::internal)?;
    allowed(conn, decision).await?;
    if matches!(row.status.as_str(), "failed" | "disabled" | "removed") {
        return Err(ApiError::new(
            ErrorCode::EnvironmentNoneUsable,
            "This environment is unavailable. Choose another environment or retry its start.",
        ));
    }
    Ok(row)
}

fn strings(value: Option<&Json>) -> Vec<String> {
    value
        .and_then(Json::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Json::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

async fn template_ground_source(
    conn: &mut Conn,
    principal: &Principal,
    node: &hierarchy::NodeDetail,
    chosen: Option<Id>,
) -> ApiResult<Option<(environments::EnvironmentRow, EnvironmentOffers, Id)>> {
    let id = match chosen {
        Some(id) => id,
        None => setting::<Id>(conn, Place::Node(node.id), keys::ENV_TEMPLATE_ID)
            .await
            .map_err(ApiError::internal)?
            .unwrap_or(orch_db::seeds::DEFAULT_TEMPLATE_ID),
    };
    let template = orch_db::queries::resources::hosting::template(conn, id)
        .await?
        .filter(|row| row.deleted_at.is_none() && row.kind == "environment");
    let Some(template) = template else {
        if chosen.is_some() {
            return Err(ApiError::not_found());
        }
        return Ok(None);
    };
    if chosen.is_some() {
        let object = orch_access_contract::decisions::ObjectRef {
            kind: ObjectKind::Template,
            id,
        };
        let decision = resources::needs(
            conn,
            principal,
            &resources::Needs {
                required: Permission::TemplateUse,
                anchor: object,
                through: Some(node.id),
                items: vec![resources::Need {
                    object,
                    permissions: vec![Permission::TemplateUse],
                    options: None,
                }],
            },
            Policy::default(),
        )
        .await
        .map_err(ApiError::internal)?;
        allowed(conn, decision).await?;
        if !template.enabled {
            return Err(invalid("template_id", "this template is switched off"));
        }
    }
    let offers = EnvironmentOffers {
        offers: strings(
            template
                .spec
                .get("exec")
                .and_then(|exec| exec.get("offers")),
        ),
        colocated: orch_agent_programs::Programs::colocated_for(&template.spec),
    };
    // No row is made for a preview. Nil identifies this template promise to the shared projector.
    let environment = environments::EnvironmentRow {
        revision: 0,
        id: Id::nil(),
        template_id: Some(id),
        name: String::new(),
        owner_id: principal.user(),
        org_id: node.org_id,
        placement: "managed".to_owned(),
        home_node_id: node.id,
        workspace_root: String::new(),
        config: json!({ "exec.orch_tools": template.spec.get("exec").and_then(|exec| exec.get("orch_tools")).cloned().unwrap_or(Json::Bool(true)) }),
        machine_id: None,
        generation: 0,
        status: "none".to_owned(),
        status_detail: None,
        facts: json!({}),
        remove_at: None,
        deleted_at: None,
    };
    Ok(Some((environment, offers, template.id)))
}

#[path = "start/operation.rs"]
pub mod operation;

#[path = "start/prepared.rs"]
pub mod prepared;

#[path = "start/scope.rs"]
pub mod scope;
