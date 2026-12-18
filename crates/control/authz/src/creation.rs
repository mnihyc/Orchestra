//! Request-local source bounds through the same creation and page writers as the real request.

use crate::engine::{Frame, Graph, Site};
use crate::giving::{Acting, Giving, Judgement};
use crate::pages::{self, ChangeError, Target};
use crate::{Error, Policy, Principal, ownership};
use orch_access_contract::pages::{PageChange, PageKind, StoredKind};
use orch_access_contract::permissions::{NodePermission, Permission as P, Placement, Profile};
use orch_access_contract::roles::{NodeKind, PlaceRef};
use orch_db::Conn;
use orch_db::queries::{access, hierarchy, threads};
use orch_types::{Id, new_id};

fn settings_error(error: orch_settings::Error) -> Error {
    match error {
        orch_settings::Error::Db(error) => Error::Db(error),
        other => Error::Stored(other.to_string()),
    }
}

fn can_share(giving: &Giving<'_, '_>, rows: &[(P, Profile)]) -> bool {
    match giving.judge(rows) {
        Judgement::Allowed { rows } => {
            !rows.is_empty()
                && rows
                    .iter()
                    .all(|(permission, profile)| giving.can_give(*permission, *profile))
        }
        _ => false,
    }
}

fn source_permissions(frame: &Frame<'_>, site: &Site, policy: Policy, inside: bool) -> Vec<P> {
    let Some(view) = site
        .kind
        .node()
        .and_then(|kind| NodePermission::View.on(kind))
    else {
        return Vec::new();
    };
    if frame.ways(site, view).is_empty() {
        return Vec::new();
    }
    let live = Giving::of(frame, Some(site), PageKind::Live, Acting::Share).with_policy(policy);
    let defaults =
        Giving::of(frame, Some(site), PageKind::Defaults, Acting::Share).with_policy(policy);
    let mut allowed = Vec::new();
    let groups: &[&[P]] = if inside {
        &[
            &[P::ThreadView, P::ThreadInteract],
            &[P::ChatView, P::ChatInteract],
            &[P::DocView, P::DocEdit, P::DocManage],
        ]
    } else {
        &[
            &[P::ChatView, P::ChatInteract],
            &[P::DocView, P::DocEdit, P::DocManage],
        ]
    };
    for group in groups {
        for end in 1..=group.len() {
            let chosen = &group[..end];
            let own: Vec<_> = chosen
                .iter()
                .filter(|permission| {
                    **permission != P::ThreadView && **permission != P::ThreadInteract
                })
                .map(|permission| (*permission, Profile::Any))
                .collect();
            let inherited: Vec<_> = chosen
                .iter()
                .flat_map(|permission| {
                    if permission.profiles() {
                        vec![
                            (*permission, Profile::Managed),
                            (*permission, Profile::Connected),
                        ]
                    } else {
                        vec![(*permission, Profile::Any)]
                    }
                })
                .collect();
            if (!own.is_empty() && !can_share(&live, &own))
                || (inside && !can_share(&defaults, &inherited))
            {
                break;
            }
            allowed.push(group[end - 1]);
        }
    }
    allowed
}

/// Source permissions for This thread, This topic and This project, in that order.
/// One trial runs the normal creation/page producers and is always rolled back. It performs
/// no input, agent start or file work, and never commits a preview object or permission entry.
/// Admission remains with the calling route, so fork/adopt previews gain no parent door.
pub async fn agent_permissions(
    conn: &mut Conn,
    principal: &Principal,
    parent: Id,
    topic_change: Option<&PageChange>,
    thread_change: Option<&PageChange>,
    placement: Placement,
    environment: Option<Id>,
) -> Result<[Vec<P>; 3], ChangeError> {
    projected_permissions(
        conn,
        principal,
        parent,
        PagePlan {
            topic_change,
            thread_change,
            copy_from: None,
            existing_topic: false,
        },
        placement,
        environment,
    )
    .await
}

/// Source bounds of a fork after the same birth page change and copied-page overlay
/// as its normal job. The existing fork producer supplies the admitted source/topic;
/// this adds no parent binding-options permission check.
pub async fn fork_agent_permissions(
    conn: &mut Conn,
    principal: &Principal,
    topic: Id,
    thread_change: Option<&PageChange>,
    copy_from: Option<Id>,
    placement: Placement,
    environment: Option<Id>,
) -> Result<[Vec<P>; 3], ChangeError> {
    projected_permissions(
        conn,
        principal,
        topic,
        PagePlan {
            topic_change: None,
            thread_change,
            copy_from,
            existing_topic: true,
        },
        placement,
        environment,
    )
    .await
}

struct PagePlan<'a> {
    topic_change: Option<&'a PageChange>,
    thread_change: Option<&'a PageChange>,
    copy_from: Option<Id>,
    existing_topic: bool,
}

async fn projected_permissions(
    conn: &mut Conn,
    principal: &Principal,
    parent: Id,
    page: PagePlan<'_>,
    placement: Placement,
    environment: Option<Id>,
) -> Result<[Vec<P>; 3], ChangeError> {
    let mut trial = access::begin_trial(conn).await?;
    let outcome = orch_db::audit::unrecorded(async {
        let made = prepare_page(&mut trial, principal, parent, page, environment).await?;
        projected_in(&mut trial, parent, made, placement).await
    })
    .await;
    access::end_trial(trial).await?;
    outcome
}

/// What the creator of the prospective thread `made` (its thread, topic and project, and the creator as the new pages
/// see them) may give of it, read in the trial that made it.
async fn projected_in(
    trial: &mut Conn,
    parent: Id,
    (thread, topic, project, creator): (Id, Id, Id, Principal),
    placement: Placement,
) -> Result<[Vec<P>; 3], ChangeError> {
    let graph = Graph::load(trial, &[thread, topic, project]).await?;
    let thread = graph.site_of(thread).ok_or(Error::NotFound(thread))?;
    let topic = graph.site_of(topic).ok_or(Error::NotFound(topic))?;
    let project = graph.site_of(project).ok_or(Error::NotFound(project))?;
    // A real chosen environment carries its actual hosting/section facts into the common frame.
    // The only unregistered promise this existing endpoint makes is a new managed template.
    if thread.placement != placement {
        return Err(Error::Stored(
            "the resolved environment placement differs from its preview".into(),
        )
        .into());
    }
    let sites = [thread.clone(), topic.clone(), project.clone()];
    let policies = [parent, project.id];
    let holders =
        orch_settings::resolver::get_at_nodes::<bool>(trial, &policies, "sharing.allow_holders")
            .await
            .map_err(settings_error)?;
    let external =
        orch_settings::resolver::get_at_nodes::<bool>(trial, &policies, "sharing.allow_external")
            .await
            .map_err(settings_error)?;
    let policy_at = |id| Policy {
        holders_share: holders.get(&id).copied().flatten().unwrap_or(true),
        owners_name_outsiders: external.get(&id).copied().flatten().unwrap_or(true),
    };
    let visible = if creator.caller().as_admin() {
        let frame = Frame::load_with_participation(
            trial,
            &creator,
            Policy::default(),
            graph.clone(),
            &sites,
            P::ALL,
            &[],
        )
        .await?;
        !frame.ways(&thread, P::ThreadView).is_empty()
    } else {
        true
    };
    let ordinary = creator.ordinary(trial).await?;
    let frame = Frame::load_with_participation(
        trial,
        &ordinary,
        Policy::default(),
        graph,
        &sites,
        P::ALL,
        &[],
    )
    .await?;
    if !visible
        || (!creator.caller().as_admin() && frame.ways(&thread, P::ThreadView).is_empty())
        || thread.is_archived()
    {
        return Ok([Vec::new(), Vec::new(), Vec::new()]);
    }
    Ok([
        source_permissions(&frame, &thread, policy_at(parent), false),
        source_permissions(&frame, &topic, policy_at(parent), true),
        source_permissions(&frame, &project, policy_at(project.id), true),
    ])
}

// Both prospective operations use the normal birth/page producers inside a rolled-back trial.
async fn prepare_page(
    conn: &mut Conn,
    principal: &Principal,
    parent: Id,
    page: PagePlan<'_>,
    environment: Option<Id>,
) -> Result<(Id, Id, Id, Principal), ChangeError> {
    let PagePlan {
        topic_change,
        thread_change,
        copy_from,
        existing_topic,
    } = page;
    let graph = Graph::load(conn, &[parent]).await?;
    let node = graph.get(parent).ok_or(Error::NotFound(parent))?;
    if existing_topic && node.kind != NodeKind::Topic {
        return Err(ChangeError::Invalid(vec![orch_types::fields::FieldError {
            path: "topic_id".into(),
            message: "fork and adoption previews use the selected existing topic".into(),
        }]));
    }
    if !matches!(node.kind, NodeKind::Topic | NodeKind::Project) {
        return Err(ChangeError::Invalid(vec![orch_types::fields::FieldError {
            path: "access".into(),
            message: "a creation preview starts in a topic or project".into(),
        }]));
    }
    let project = node
        .path
        .iter()
        .rev()
        .copied()
        .find(|id| {
            graph
                .get(*id)
                .is_some_and(|node| node.kind == NodeKind::Project)
        })
        .ok_or(Error::NotFound(parent))?;
    let topic = if node.kind == NodeKind::Project {
        let first = ownership::owner_of_new(conn, principal.user(), Some(parent)).await?;
        let topic = new_id();
        hierarchy::create(
            conn,
            &hierarchy::NewNode {
                id: topic,
                kind: "topic",
                parent: Some(parent),
                name: "New topic",
                name_by_person: false,
                description: "",
                owner: first,
                org: None,
                at: principal.now().get(),
            },
        )
        .await?;
        pages::start(
            conn,
            StoredKind::Node,
            topic,
            principal.user(),
            principal.now(),
        )
        .await?;
        if let Some(change) = topic_change {
            // Exactly as normal topic creation: its live page and its defaults are separate acts.
            for target in [Target::Live(topic), Target::Defaults(PlaceRef::Node(topic))] {
                pages::change(
                    conn,
                    principal,
                    target,
                    change,
                    Policy::default(),
                    &Default::default(),
                )
                .await?;
            }
        }
        topic
    } else {
        if topic_change.is_some() {
            return Err(ChangeError::Invalid(vec![orch_types::fields::FieldError {
                path: "topic_access".into(),
                message: "an existing topic is not changed by a thread preview".into(),
            }]));
        }
        parent
    };
    // The normal first-thread producer reloads this same scoped Caller after the topic exists.
    let mut creator = Principal::load(conn, principal.caller().clone(), principal.now()).await?;
    if let Some(hold) = principal.second_step_hold() {
        creator = creator.held_for_second_step(hold.clone());
    }
    let thread = new_id();
    if !threads::insert_thread(
        conn,
        thread,
        topic,
        "New thread",
        creator.user(),
        creator.now().get(),
    )
    .await?
    {
        return Err(Error::NotFound(topic).into());
    }
    pages::start(
        conn,
        StoredKind::Node,
        thread,
        creator.user(),
        creator.now(),
    )
    .await?;
    threads::make_node_chat(conn, thread, creator.user(), creator.now().get()).await?;
    if let Some(environment) = environment {
        threads::set_environment(conn, thread, environment, "", 0).await?;
    }
    if let Some(change) = thread_change {
        pages::change(
            conn,
            &creator,
            Target::Live(thread),
            change,
            Policy::default(),
            &Default::default(),
        )
        .await?;
    }
    if let Some(source) = copy_from {
        // Production applies Birth.page first, then carries the selected source page
        // at fork commit. Preserve that order, including its own locks and entries.
        ownership::carry_fork_page(conn, source, thread, creator.user(), creator.now()).await?;
    }
    Ok((thread, topic, project, creator))
}

/// The precise future human audience's environment View gift, without a committed new thread.
/// Refusal is the ordinary resource-page refusal; no missing permission becomes an access request.
pub async fn environment_reader_change(
    conn: &mut Conn,
    principal: &Principal,
    parent: Id,
    topic_change: Option<&PageChange>,
    thread_change: Option<&PageChange>,
    environment: Id,
    policies: &crate::usable::Policies,
) -> Result<PageChange, ChangeError> {
    let mut trial = access::begin_trial(conn).await?;
    let result = orch_db::audit::unrecorded(async {
        let (thread, _, _, creator) = prepare_page(
            &mut trial,
            principal,
            parent,
            PagePlan {
                topic_change,
                thread_change,
                copy_from: None,
                existing_topic: false,
            },
            Some(environment),
        )
        .await?;
        readers_in(&mut trial, &creator, thread, environment, policies).await
    })
    .await;
    access::end_trial(trial).await?;
    result
}

/// The first statement that would write the readers' View of the environment ends the judgement of it: the page
/// change is judged by the rules that make it, and not made.
struct WouldWrite;

/// The change of the environment's page that gives the readers of the prospective thread `thread` a view of it, and
/// whether its creator may make it, judged by the rules of the page change itself. Nothing is written.
async fn readers_in(
    trial: &mut Conn,
    creator: &Principal,
    thread: Id,
    environment: Id,
    policies: &crate::usable::Policies,
) -> Result<PageChange, ChangeError> {
    let change = crate::doors::reader_change(trial, creator, thread, environment, policies).await?;
    let facts = orch_db::queries::resources::resource_facts(trial, &[environment]).await?;
    let home = facts.first().ok_or(Error::NotFound(environment))?.home_id;
    match pages::change_resource_under_fenced(
        trial,
        creator,
        orch_access_contract::decisions::ObjectRef {
            kind: orch_access_contract::permissions::ObjectKind::Environment,
            id: environment,
        },
        &change,
        policies.sharing_at(home),
        policies.at(home),
        &Default::default(),
        || Err(WouldWrite),
    )
    .await
    {
        Ok(_) | Err(pages::EffectFailure::BeforeEffect(WouldWrite)) => Ok(change),
        Err(pages::EffectFailure::Native(error)) => Err(error),
    }
}

/// What a thread made with these choices would come to, asked together of one prospective thread: what its creator
/// may give of it (as [`agent_permissions`]) and, where the thread would be let into an existing `environment` that
/// `readers` hold the policies of, whether its readers may be given a view of that (as [`environment_reader_change`]).
/// Each answer is its own: one that is refused does not end the other.
pub struct Previews {
    /// Source permissions for This thread, This topic and This project.
    pub agent: Result<[Vec<P>; 3], ChangeError>,
    /// The change that gives the readers their view of the environment, or why it may not be made.
    pub readers: Option<Result<PageChange, ChangeError>>,
}

/// The two previews of a thread's creation in one trial, which makes the prospective thread once.
pub async fn previews(
    conn: &mut Conn,
    principal: &Principal,
    parent: Id,
    topic_change: Option<&PageChange>,
    thread_change: Option<&PageChange>,
    placement: Placement,
    environment: Option<(Id, &crate::usable::Policies)>,
) -> Result<Previews, ChangeError> {
    let mut trial = access::begin_trial(conn).await?;
    let outcome = orch_db::audit::unrecorded(async {
        let made = prepare_page(
            &mut trial,
            principal,
            parent,
            PagePlan {
                topic_change,
                thread_change,
                copy_from: None,
                existing_topic: false,
            },
            environment.map(|(id, _)| id),
        )
        .await?;
        let readers = match environment {
            Some((environment, policies)) => {
                Some(readers_in(&mut trial, &made.3, made.0, environment, policies).await)
            }
            None => None,
        };
        let agent = projected_in(&mut trial, parent, made, placement).await;
        Ok(Previews { agent, readers })
    })
    .await;
    access::end_trial(trial).await?;
    outcome
}
