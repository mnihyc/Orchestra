//! Environments made from a template on a host, over HTTP: where one could be made, making one and the job that makes it, a topic's own, starting and stopping, keeping awake and keeping from removal, the fleet of a place, and what a host's manager sees on it and takes away.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]

#[path = "hosted_environments/list_scopes.rs"]
mod list_scopes;
mod places;
mod resources;
mod rig;
mod support;

use orch_access_contract::decisions::ObjectRef;
use orch_access_contract::permissions::ResourceKind;
use orch_api_contract::binding::NewEnvironment;
use orch_api_contract::common::ErrorCode;
use orch_api_contract::environment::{
    Environment, EnvironmentCreate, EnvironmentDelete, EnvironmentDeleteQuery, EnvironmentGet,
    EnvironmentKeep, EnvironmentKeepAwake, EnvironmentStart, EnvironmentStatus, EnvironmentStop,
    EnvironmentStopBody, HostReason, NodeEnvironmentList, NodeEnvironmentListQuery, Place,
};
use orch_api_contract::nodes::JobState;
use orch_api_contract::resources::{
    HostRuntimeDelete, HostRuntimeDeleteQuery, HostRuntimeList, HostRuntimeListQuery, UnitKind,
};
use orch_api_contract::topics::{
    TopicDefaultEnvironmentSet, TopicDefaultEnvironmentSetBody, TopicEnvironmentList,
    TopicPlaceList,
};
use orch_api_contract::workspace::{Job, JobCancel, JobGet};
use orch_authz::ownership::{NewAccess, start_resource};
use orch_db::queries::resources::access_fixtures as fixtures;
use orch_types::{Id, Time};
use places::{Who, make_project, make_topic, missing_permissions};
use resources::{Company, company};
use serde_json::json;
use support::World;

/// What a team has to make environments with: an org with its people, a topic, a host and a template
/// that the admin owns.
struct Team {
    c: Company,
    topic: Id,
    host: Id,
    template: Id,
}

/// A host named `name`, at home in `home`, owned by `owner`, that reports a Docker driver and `memory_mb`.
async fn a_host(world: &World, owner: &Who, home: Id, name: &str, memory_mb: i64) -> Id {
    let mut conn = world.conn().await;
    let id = fixtures::insert_resource(&mut conn, "host", Some(owner.id()), Some(home), name)
        .await
        .unwrap();
    start_resource(
        &mut conn,
        ObjectRef {
            kind: ResourceKind::Host.into(),
            id,
        },
        owner.id(),
        NewAccess::Defaults,
        Time::new(world.now()),
    )
    .await
    .unwrap();
    drop(conn);
    reports_docker(world, id, memory_mb).await;
    id
}

/// What the node of the host `id` reports once its session stands: a Docker driver and `memory_mb`.
async fn reports_docker(world: &World, id: Id, memory_mb: i64) {
    let mut conn = world.conn().await;
    sqlx::query(
        "UPDATE hosts SET drivers = $2, capacity = $3, storages = $4 WHERE id = $1",
    )
    .bind(id)
    .bind(json!({ "docker": {
        "name": "docker", "title": "Docker",
        "spec_schemas": { "environment": {}, "provider": {} },
        "runtime_classes": ["runc"], "sources": ["image", "build", "archive"]
    }}))
    .bind(json!({ "cpus": 8, "memory_mb": memory_mb, "disk_gb": 500 }))
    .bind(json!([{ "name": "fast", "default": true, "capacity_gb": 500, "free_gb": 300, "private_views": false }]))
    .execute(&mut *conn)
    .await
    .unwrap();
    // Its node holds a session, and has reported the drivers its operator lets it offer.
    sqlx::query(
        "UPDATE machines SET online = true,
                facts = jsonb_set(facts, '{policy}', COALESCE(facts -> 'policy', '{}') || $2)
          WHERE id = (SELECT machine_id FROM hosts WHERE id = $1)",
    )
    .bind(id)
    .bind(json!({
        "drivers": serde_json::to_value(orch_link_contract::policy::MachineDrivers::managed())
            .unwrap()
    }))
    .execute(&mut *conn)
    .await
    .unwrap();
}

/// A template of environments that a Docker host makes from a small image.
async fn a_template(world: &World, owner: &Who, home: Id, name: &str) -> Id {
    let mut conn = world.conn().await;
    let id = fixtures::insert_resource(&mut conn, "template", Some(owner.id()), Some(home), name)
        .await
        .unwrap();
    start_resource(
        &mut conn,
        ObjectRef {
            kind: ResourceKind::Template.into(),
            id,
        },
        owner.id(),
        NewAccess::Defaults,
        Time::new(world.now()),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE env_templates SET driver = 'docker', spec = $2 WHERE id = $1")
        .bind(id)
        .bind(json!({
            "image": "busybox:latest", "runtime": "runc",
            "user": { "name": "agent", "uid": 1000, "gid": 1000 },
            "resources": { "cpu_millis": 2000, "memory_mb": 2048, "pids": 512, "disk_gb": 20 },
            "needs": { "cpu_millis": 500, "memory_mb": 1024, "disk_gb": 5 },
            "exec": { "offers": ["orch-exec"], "orch_tools": true },
            "colocated_harnesses": [], "host_labels": [], "init": null
        }))
        .execute(&mut *conn)
        .await
        .unwrap();
    id
}

async fn team(world: &World) -> Team {
    let c = company(world).await;
    let project = make_project(world, &c.boss, c.acme, "Web").await;
    let topic = make_topic(world, &c.boss, project.base.id, "Login")
        .await
        .base
        .id;
    let host = a_host(world, &c.admin, c.acme, "Build box", 16_384).await;
    let template = a_template(world, &c.admin, c.acme, "Small").await;
    Team {
        c,
        topic,
        host,
        template,
    }
}

fn wanted(team: &Team, name: &str) -> NewEnvironment {
    NewEnvironment {
        name: Some(name.to_owned()),
        home_node_id: Some(team.topic),
        template_id: Some(team.template),
        ..NewEnvironment::default()
    }
}

/// The plan of the job that makes the environment `id` the first time.
async fn first_make_plan(world: &World, id: Id) -> serde_json::Value {
    sqlx::query_scalar(
        "SELECT plan FROM jobs WHERE environment_id = $1 AND kind = 'environment_provision' ORDER BY created_at LIMIT 1",
    )
    .bind(id)
    .fetch_one(&world.db.pool)
    .await
    .unwrap()
}

/// A system admin acting as one makes an environment in an org he is not a member of. As anything an outsider makes,
/// it is the org's first owner's, and so is its first Make, as every later one is. The creator's authority used to
/// require the creator to be its owner: the request ended in a 500 and nothing was made. It is placed on a host that
/// owner may use, where that Make can run: the boss is given Use of the team's host and template here (without them the
/// request is refused, naming the boss, as the next case says).
#[tokio::test]
async fn a_system_admin_makes_an_environment_in_an_org_he_is_no_member_of() {
    let world = World::new().await;
    let t = team(&world).await;
    resources::name_person(&world, "host", t.host, "host.use", t.c.boss.id()).await;
    resources::name_person(
        &world,
        "template",
        t.template,
        "template.use",
        t.c.boss.id(),
    )
    .await;
    world.make_admin(&t.c.stranger.person).await;
    places::admin_mode(&world, &t.c.stranger, true).await;
    let made = world
        .app
        .call(EnvironmentCreate, &[])
        .token(&t.c.stranger.token)
        .body(&wanted(&t, "Made from outside"))
        .send()
        .await
        .ok()
        .into_full()
        .unwrap();
    assert_eq!(made.base.owner.id, t.c.boss.id());
    let plan = first_make_plan(&world, made.base.id).await;
    assert_eq!(plan["mode"], json!("make"));
    assert!(plan.get("creator_provision").is_none(), "{plan}");
    assert_eq!(plan["admitted_host"], json!(t.host));
    places::admin_mode(&world, &t.c.stranger, false).await;
    // A member makes hers as before: she owns it, and its first Make keeps her own authority.
    let own = world
        .app
        .call(EnvironmentCreate, &[])
        .token(&t.c.admin.token)
        .body(&wanted(&t, "Made from inside"))
        .send()
        .await
        .ok()
        .into_full()
        .unwrap();
    assert_eq!(own.base.owner.id, t.c.admin.id());
    let plan = first_make_plan(&world, own.base.id).await;
    assert_eq!(
        plan["creator_provision"]["standalone"],
        json!(true),
        "{plan}"
    );
}

/// A system admin making an environment in an org he is not a member of makes it for that org's first owner, so on a
/// host that owner may use, where its first Make, which runs as theirs, can run. Where the owner may use none it is
/// refused, naming them, and nothing is made: it used to be made, given to the owner, and fail to be placed for good.
#[tokio::test]
async fn an_outsiders_environment_lands_on_a_host_its_owner_may_use_or_is_refused_naming_the_owner()
{
    let world = World::new().await;
    let t = team(&world).await;
    let olga = places::person(&world, "olga").await;
    let org = places::make_org(&world, &olga, "Olga's", "olgas")
        .await
        .base
        .id;
    let project = make_project(&world, &olga, org, "Site").await.base.id;
    let topic = make_topic(&world, &olga, project, "Home").await.base.id;
    let olgas_name: String = sqlx::query_scalar("SELECT display_name FROM users WHERE id = $1")
        .bind(olga.id())
        .fetch_one(&world.db.pool)
        .await
        .unwrap();
    world.make_admin(&t.c.stranger.person).await;
    places::admin_mode(&world, &t.c.stranger, true).await;
    let body = NewEnvironment {
        name: Some("For Olga".to_owned()),
        home_node_id: Some(topic),
        template_id: Some(t.template),
        ..NewEnvironment::default()
    };
    // As admin he may use the team's host; Olga, whose it would be, may use none.
    let refused = world
        .app
        .call(EnvironmentCreate, &[])
        .token(&t.c.stranger.token)
        .body(&body)
        .send()
        .await
        .problem();
    // The refusal says whose it would be, by name, rather than that the admin may use no host.
    assert_eq!(refused.code, ErrorCode::PlanBlocked);
    assert_eq!(
        refused.extra["reason"],
        json!("owner_no_host"),
        "{refused:?}"
    );
    assert_eq!(
        refused.extra["owner"]["id"],
        json!(olga.id()),
        "{refused:?}"
    );
    assert_eq!(
        refused.extra["owner"]["display_name"],
        json!(olgas_name),
        "{refused:?}"
    );
    let made: i64 = sqlx::query_scalar("SELECT count(*) FROM environments WHERE name = 'For Olga'")
        .fetch_one(&world.db.pool)
        .await
        .unwrap();
    assert_eq!(made, 0, "nothing is made");
    // Olga may use the team's host and template: it is made for her, on that host.
    resources::name_person(&world, "host", t.host, "host.use", olga.id()).await;
    resources::name_person(&world, "template", t.template, "template.use", olga.id()).await;
    let made = world
        .app
        .call(EnvironmentCreate, &[])
        .token(&t.c.stranger.token)
        .body(&body)
        .send()
        .await
        .ok()
        .into_full()
        .unwrap();
    assert_eq!(made.base.owner.id, olga.id());
    let plan = first_make_plan(&world, made.base.id).await;
    assert_eq!(plan["admitted_host"], json!(t.host));
}

#[tokio::test]
async fn ten_creations_through_a_lent_host_pool_share_one_last_slot_and_keep_the_admitted_host() {
    let world = World::new().await;
    let t = team(&world).await;
    contend_for_one_pool_slot(
        &world,
        &t,
        &[&t.c.viewer],
        ("user", Some(t.c.viewer.id()), None),
    )
    .await;
}

#[tokio::test]
async fn three_people_share_one_last_host_pool_slot_across_ten_concurrent_creations() {
    let world = World::new().await;
    let t = team(&world).await;
    let second = places::person(&world, "second-builder").await;
    let third = places::person(&world, "third-builder").await;
    for person in [&second, &third] {
        places::join(&world, t.c.acme, t.c.acme, person, "viewer", &t.c.boss).await;
    }
    contend_for_one_pool_slot(
        &world,
        &t,
        &[&t.c.viewer, &second, &third],
        ("role", Some(t.topic), Some("developer")),
    )
    .await;
}

async fn contend_for_one_pool_slot(
    world: &World,
    t: &Team,
    builders: &[&Who],
    holder: (&str, Option<Id>, Option<&str>),
) {
    use orch_access_contract::permissions::Permission;
    use orch_provider_contract::pools::{Kind, Target};
    use std::sync::Arc;
    let other = a_host(world, &t.c.admin, t.c.acme, "Second build box", 32768).await;
    for person in builders {
        places::give_role(world, t.topic, person, "developer", &t.c.boss).await;
        resources::name_person(world, "template", t.template, "template.use", person.id()).await;
    }
    let mut conn = world.conn().await;
    let pool = fixtures::insert_resource(
        &mut conn,
        "pool",
        Some(t.c.admin.id()),
        Some(t.c.acme),
        "Shared build hosts",
    )
    .await
    .unwrap();
    start_resource(
        &mut conn,
        ObjectRef {
            kind: ResourceKind::Pool.into(),
            id: pool,
        },
        t.c.admin.id(),
        NewAccess::OnlyMe,
        Time::new(world.now()),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE pools SET kind='host',definition=$2 WHERE id=$1").bind(pool)
        .bind(json!({"kind":"host","enabled":true,"policy":{"type":"round_robin"},"lend_members":true,"members":[],"config":{}}))
        .execute(&mut *conn).await.unwrap();
    for (position, host) in [t.host, other].into_iter().enumerate() {
        sqlx::query(
            "INSERT INTO pool_members(pool_id,id,position,rule,enabled) VALUES($1,$2,$3,$4,true)",
        )
        .bind(pool)
        .bind(orch_types::new_id())
        .bind(i64::try_from(position).unwrap())
        .bind(json!({"type":"single","resource":{"kind":"host","id":host}}))
        .execute(&mut *conn)
        .await
        .unwrap();
        sqlx::query("INSERT INTO pool_lending(id,resource_kind,resource_id,giver_id,matcher,options) VALUES($1,'host',$2,$3,$4,'{}')")
            .bind(orch_types::new_id()).bind(host).bind(t.c.admin.id()).bind(json!({"kind":"pool","pool_id":pool})).execute(&mut *conn).await.unwrap();
    }
    drop(conn);
    let entry =
        resources::name_on_page(world, "pool", pool, Permission::PoolUse.as_str(), holder).await;
    sqlx::query("UPDATE permission_entries SET options=$2 WHERE id=$1")
        .bind(entry)
        .bind(json!({"host":{"max_environments":1}}))
        .execute(&world.db.pool)
        .await
        .unwrap();
    {
        let mut conn = world.conn().await;
        for person in builders {
            let principal = orch_authz::Principal::load(
                &mut conn,
                orch_authz::Caller::session(person.id()),
                Time::new(world.now()),
            )
            .await
            .unwrap();
            let allowances = orch_authz::pools::pool_allowances(
                &mut conn,
                &principal,
                pool,
                Some(t.topic),
                &Default::default(),
            )
            .await
            .unwrap();
            assert!(
                allowances
                    .iter()
                    .any(|(source, bounds)| *source == Some(entry)
                        && bounds.host.max_environments == Some(1)),
                "every contender must hold the same limited pool grant before the race"
            );
        }
    }
    let target = Target::Pool {
        id: pool,
        kind: Kind::Host,
    };
    let barrier = Arc::new(tokio::sync::Barrier::new(10));
    let mut requests = Vec::new();
    for index in 0..10 {
        let app = world.app.clone();
        let person = builders[index % builders.len()];
        let actor = person.id();
        let token = person.token.clone();
        let barrier = barrier.clone();
        let mut body = wanted(t, &format!("Pool last slot {index}"));
        body.host_id = Some(Some(target.clone()));
        requests.push(tokio::spawn(async move {
            barrier.wait().await;
            let reply = app
                .call(EnvironmentCreate, &[])
                .token(&token)
                .body(&body)
                .send_bytes()
                .await;
            (actor, reply)
        }));
    }
    let mut admitted = Vec::new();
    for request in requests {
        let (actor, reply) = request.await.unwrap();
        if reply.status.as_u16() == 201 {
            admitted.push(actor);
        } else {
            let problem: orch_api_contract::common::Problem =
                serde_json::from_slice(&reply.raw).unwrap();
            assert_eq!(
                problem.code,
                ErrorCode::PlanBlocked,
                "{}",
                String::from_utf8_lossy(&reply.raw)
            );
        }
    }
    assert_eq!(
        admitted.len(),
        1,
        "the post-lock count holds across both physical hosts"
    );
    let (environment, chosen, leaf): (Id, Id, serde_json::Value) = sqlx::query_as(
        "SELECT e.id,(j.plan->>'admitted_host')::uuid,c.leaf FROM environments e
         JOIN jobs j ON j.environment_id=e.id AND j.kind='environment_provision'
         JOIN pool_choices c ON c.id=(j.plan->>'pool_choice')::uuid
         WHERE e.name LIKE 'Pool last slot %'",
    )
    .fetch_one(&world.db.pool)
    .await
    .unwrap();
    assert!([t.host, other].contains(&chosen));
    assert_eq!(leaf, json!({"kind":"host","id":chosen}));
    let counted: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM environment_creation_entries WHERE environment_id=$1 AND entry_id=$2",
    )
    .bind(environment)
    .bind(entry)
    .fetch_one(&world.db.pool)
    .await
    .unwrap();
    assert_eq!(counted, 1);
    let actors: Vec<_> = builders.iter().map(|person| person.id()).collect();
    let choices: Vec<Id> = sqlx::query_scalar(
        "SELECT actor_id FROM pool_choices WHERE actor_id=ANY($1) AND source->>'kind'='environment_creation'",
    )
    .bind(&actors[..])
    .fetch_all(&world.db.pool)
    .await
    .unwrap();
    assert_eq!(
        choices, admitted,
        "failed creations roll their draws and rotation back"
    );
    sqlx::query(
        "UPDATE pools SET definition=jsonb_set(definition,'{enabled}','false') WHERE id=$1",
    )
    .bind(pool)
    .execute(&world.db.pool)
    .await
    .unwrap();
    resources::name_person(world, "host", t.host, "host.use", t.c.viewer.id()).await;
    let mut body = wanted(t, "Closed pool cannot become automatic");
    body.host_id = Some(Some(target));
    let refused = world
        .app
        .call(EnvironmentCreate, &[])
        .token(&t.c.viewer.token)
        .body(&body)
        .send()
        .await
        .problem();
    assert_eq!(refused.code, ErrorCode::PlanBlocked);
    body.name = Some("Explicit single host remains available".into());
    body.host_id = Some(Some(Target::host(t.host)));
    assert_eq!(
        world
            .app
            .call(EnvironmentCreate, &[])
            .token(&t.c.viewer.token)
            .body(&body)
            .send()
            .await
            .status
            .as_u16(),
        201
    );
}

/// A reported forwarded harness: the template's executor promise is checked again at actual admission.
async fn start_binding(world: &World, t: &Team) -> orch_api_contract::nodes::CreateThreadBinding {
    let owner = &t.c.admin;
    let mut conn = world.conn().await;
    let agent = fixtures::insert_resource(
        &mut conn,
        "agent",
        Some(owner.id()),
        Some(t.c.acme),
        "Atomic agent",
    )
    .await
    .unwrap();
    let provider = fixtures::insert_resource(
        &mut conn,
        "provider",
        Some(owner.id()),
        Some(t.c.acme),
        "Atomic provider",
    )
    .await
    .unwrap();
    for (kind, id) in [
        (ResourceKind::Agent, agent),
        (ResourceKind::Provider, provider),
    ] {
        start_resource(
            &mut conn,
            ObjectRef {
                kind: kind.into(),
                id,
            },
            owner.id(),
            NewAccess::Defaults,
            Time::new(world.now()),
        )
        .await
        .unwrap();
    }
    sqlx::query("UPDATE agents SET harness_kind='fake',descriptor=$2 WHERE id=$1")
        .bind(agent)
        .bind(rig::descriptor())
        .execute(&mut *conn)
        .await
        .unwrap();
    sqlx::query("UPDATE providers SET kind='api',harness_kind=NULL,agent_id=NULL,machine_id=NULL,key_machine_id=NULL,protocols=ARRAY['openai-responses'],status='ready' WHERE id=$1")
        .bind(provider).execute(&mut *conn).await.unwrap();
    sqlx::query("INSERT INTO provider_models(id,provider_id,model_name,display_name,parameters,enabled,source,created_by) VALUES($1,$2,'atomic-1','Atomic model','{}',true,'manual',$3)")
        .bind(orch_types::new_id()).bind(provider).bind(owner.id()).execute(&mut *conn).await.unwrap();
    drop(conn);
    world
        .set_at(
            orch_settings::Target::Node(t.topic),
            "env.template_id",
            json!(t.template),
        )
        .await;
    orch_api_contract::nodes::CreateThreadBinding {
        agent_id: agent,
        provider_id: provider,
        arrangement: Some(orch_api_contract::binding::ArrangementType::Separated),
        pool_id: None,
    }
}

async fn creation_counts(world: &World) -> (i64, i64, i64, i64) {
    sqlx::query_as("SELECT (SELECT count(*) FROM environments),(SELECT count(*) FROM jobs),(SELECT count(*) FROM threads),(SELECT count(*) FROM nodes WHERE kind='topic')")
        .fetch_one(&world.db.pool).await.unwrap()
}

#[tokio::test]
async fn a_new_environment_and_its_thread_are_accepted_together_before_executor_facts_exist() {
    use orch_api_contract::binding::EnvironmentChoice;
    use orch_api_contract::nodes::{CreateThread, ThreadCreate};
    let world = World::new().await;
    let t = team(&world).await;
    let binding = start_binding(&world, &t).await;
    let mut environment = wanted(&t, "Atomic workspace");
    environment.config = Some(json!({"env.lifetime":"thread"}));
    let made = world
        .app
        .call(ThreadCreate, &[&t.topic])
        .token(&t.c.admin.token)
        .body(&CreateThread {
            binding: Some(binding.clone()),
            model: Some("atomic-1".into()),
            environment: Some(EnvironmentChoice::New(Box::new(environment))),
            ..Default::default()
        })
        .send()
        .await
        .ok()
        .into_full()
        .unwrap();
    let workspace = made.environment.as_ref().unwrap();
    assert_eq!(made.binding.as_ref().unwrap().agent.id, binding.agent_id);
    assert_eq!(
        made.binding.as_ref().unwrap().provider.id,
        binding.provider_id
    );
    let (facts, creator): (serde_json::Value, Option<Id>) = sqlx::query_as("SELECT e.facts,l.thread_id FROM environments e JOIN environment_lifetimes l ON l.environment_id=e.id WHERE e.id=$1")
        .bind(workspace.id).fetch_one(&world.db.pool).await.unwrap();
    assert!(
        facts.get("executors").is_none(),
        "admission uses the declared template, not nonexistent live facts"
    );
    assert_eq!(creator, Some(made.base.id));
    let jobs: i64 = sqlx::query_scalar("SELECT count(*) FROM jobs WHERE environment_id=$1")
        .bind(workspace.id)
        .fetch_one(&world.db.pool)
        .await
        .unwrap();
    assert!(
        jobs > 0,
        "the accepted workspace has its durable provisioning job"
    );
}

#[tokio::test]
async fn an_omitted_environment_creates_main_from_the_topics_permitted_defaults() {
    use orch_api_contract::nodes::{CreateThread, ThreadCreate};
    let world = World::new().await;
    let t = team(&world).await;
    let binding = start_binding(&world, &t).await;
    let made = world
        .app
        .call(ThreadCreate, &[&t.topic])
        .token(&t.c.admin.token)
        .body(&CreateThread {
            binding: Some(binding),
            model: Some("atomic-1".into()),
            ..Default::default()
        })
        .send()
        .await
        .ok()
        .into_full()
        .unwrap();
    let workspace = made.environment.as_ref().unwrap();
    assert_eq!(workspace.name, "Main");
    assert_eq!(workspace.owner.id, t.c.admin.id());
    assert_eq!(made.base.owner.id, t.c.admin.id());
    let template: Id = sqlx::query_scalar("SELECT template_id FROM environments WHERE id=$1")
        .bind(workspace.id)
        .fetch_one(&world.db.pool)
        .await
        .unwrap();
    assert_eq!(template, t.template);
    let has_job: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM jobs WHERE environment_id=$1)")
            .bind(workspace.id)
            .fetch_one(&world.db.pool)
            .await
            .unwrap();
    assert!(
        has_job,
        "the accepted workspace has its durable provisioning job"
    );
}

#[tokio::test]
async fn no_join_or_creation_authority_refuses_a_thread_without_creating_anything() {
    use orch_api_contract::nodes::{CreateThread, ThreadCreate};
    use orch_api_contract::resources::{HostGet, TemplateGet};
    let world = World::new().await;
    let t = team(&world).await;
    let binding = start_binding(&world, &t).await;
    places::give_role(&world, t.topic, &t.c.viewer, "developer", &t.c.admin).await;
    for (kind, id, permission) in [
        ("agent", binding.agent_id, "agent.use"),
        ("provider", binding.provider_id, "provider.use"),
        ("host", t.host, "host.view"),
        ("template", t.template, "template.view"),
    ] {
        resources::name_person(&world, kind, id, permission, t.c.viewer.id()).await;
    }
    let host = world
        .app
        .call(HostGet, &[&t.host])
        .token(&t.c.viewer.token)
        .send()
        .await
        .ok();
    let template = world
        .app
        .call(TemplateGet, &[&t.template])
        .token(&t.c.viewer.token)
        .send()
        .await
        .ok();
    assert!(!host.access.permissions.iter().any(|p| p == "host.use"));
    assert!(
        !template
            .access
            .permissions
            .iter()
            .any(|p| p == "template.use")
    );
    let places = world
        .app
        .call(TopicPlaceList, &[&t.topic])
        .token(&t.c.viewer.token)
        .query(&orch_api_contract::environment::PlaceListQuery {
            template_id: Some(t.template),
            config: None,
        })
        .send()
        .await
        .ok();
    assert!(places.is_empty());
    let before = creation_counts(&world).await;
    assert_eq!(before.0, 0, "there is no existing environment to join");
    let refused = world
        .app
        .call(ThreadCreate, &[&t.topic])
        .token(&t.c.viewer.token)
        .body(&CreateThread {
            binding: Some(binding),
            model: Some("atomic-1".into()),
            ..Default::default()
        })
        .send()
        .await
        .problem();
    assert_eq!(creation_counts(&world).await, before);
    assert_eq!(
        refused.code,
        ErrorCode::EnvironmentNoneUsable,
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_template_change_after_preview_refuses_the_whole_start_without_an_environment_or_job() {
    use orch_api_contract::binding::{
        EnvironmentChoice, NodeBindingOptionsGet, NodeBindingOptionsGetQuery,
    };
    use orch_api_contract::nodes::{CreateThread, ThreadCreate};
    let world = World::new().await;
    let t = team(&world).await;
    let binding = start_binding(&world, &t).await;
    let preview = world
        .app
        .call(NodeBindingOptionsGet, &[&t.topic])
        .token(&t.c.admin.token)
        .query(&NodeBindingOptionsGetQuery {
            environment_new: true,
            ..Default::default()
        })
        .send()
        .await
        .ok();
    assert!(
        preview
            .providers
            .iter()
            .find(|row| row.provider.id == binding.provider_id)
            .unwrap()
            .agents
            .iter()
            .find(|row| row.agent.id == binding.agent_id)
            .unwrap()
            .usable
    );
    sqlx::query("UPDATE env_templates SET spec=jsonb_set(spec,'{exec,offers}','[]') WHERE id=$1")
        .bind(t.template)
        .execute(&world.db.pool)
        .await
        .unwrap();
    let before = creation_counts(&world).await;
    let refused = world
        .app
        .call(ThreadCreate, &[&t.topic])
        .token(&t.c.admin.token)
        .body(&CreateThread {
            binding: Some(binding),
            model: Some("atomic-1".into()),
            environment: Some(EnvironmentChoice::New(Box::new(wanted(
                &t,
                "Must not remain",
            )))),
            ..Default::default()
        })
        .send()
        .await
        .problem();
    assert_eq!(refused.code, ErrorCode::BindingIncompatible);
    assert_eq!(refused.extra["reason"], json!("executor_missing"));
    assert_eq!(creation_counts(&world).await, before);
}

#[tokio::test]
async fn an_invalid_model_or_directory_rolls_back_the_environment_and_its_provisioning_job() {
    use orch_api_contract::binding::EnvironmentChoice;
    use orch_api_contract::nodes::{CreateThread, ThreadCreate};
    let world = World::new().await;
    let t = team(&world).await;
    let binding = start_binding(&world, &t).await;
    let before = creation_counts(&world).await;
    for bad_directory in [false, true] {
        let refused = world
            .app
            .call(ThreadCreate, &[&t.topic])
            .token(&t.c.admin.token)
            .body(&CreateThread {
                binding: Some(binding.clone()),
                model: Some(
                    if bad_directory {
                        "atomic-1"
                    } else {
                        "not-a-model"
                    }
                    .into(),
                ),
                directory: bad_directory.then(|| "../outside".to_owned()),
                environment: Some(EnvironmentChoice::New(Box::new(wanted(
                    &t,
                    "Must not remain",
                )))),
                ..Default::default()
            })
            .send()
            .await
            .problem();
        assert_eq!(
            refused.code,
            if bad_directory {
                ErrorCode::RequestInvalid
            } else {
                ErrorCode::ModelNotAllowed
            }
        );
        assert_eq!(creation_counts(&world).await, before);
    }
}

#[tokio::test]
async fn an_invalid_first_message_rolls_back_the_new_environment_thread_and_jobs() {
    use orch_api_contract::binding::EnvironmentChoice;
    use orch_api_contract::nodes::{CreateThread, FirstInput, ThreadCreate};
    let world = World::new().await;
    let t = team(&world).await;
    let binding = start_binding(&world, &t).await;
    let before = creation_counts(&world).await;
    let refused = world
        .app
        .call(ThreadCreate, &[&t.topic])
        .token(&t.c.admin.token)
        .body(&CreateThread {
            binding: Some(binding),
            model: Some("atomic-1".into()),
            environment: Some(EnvironmentChoice::New(Box::new(wanted(
                &t,
                "Must not remain",
            )))),
            first_input: Some(FirstInput {
                content: vec![],
                client_id: "empty-first".into(),
            }),
            ..Default::default()
        })
        .send()
        .await
        .problem();
    assert_eq!(refused.code, ErrorCode::RequestInvalid);
    assert_eq!(creation_counts(&world).await, before);
}

#[tokio::test]
async fn a_project_admits_its_topic_environment_and_first_thread_in_the_same_action() {
    use orch_api_contract::binding::EnvironmentChoice;
    use orch_api_contract::nodes::{CreateThread, TopicCreate, TopicCreateBody, TopicCreateReply};
    let world = World::new().await;
    let t = team(&world).await;
    let binding = start_binding(&world, &t).await;
    let project: Id = sqlx::query_scalar("SELECT parent_id FROM nodes WHERE id=$1")
        .bind(t.topic)
        .fetch_one(&world.db.pool)
        .await
        .unwrap();
    let mut environment = wanted(&t, "Project start");
    environment.home_node_id = None;
    let reply = world
        .app
        .call(TopicCreate, &[&project])
        .token(&t.c.admin.token)
        .body(&TopicCreateBody {
            first_thread: Some(CreateThread {
                binding: Some(binding.clone()),
                model: Some("atomic-1".into()),
                environment: Some(EnvironmentChoice::New(Box::new(environment))),
                ..Default::default()
            }),
            ..Default::default()
        })
        .send()
        .await
        .ok();
    let TopicCreateReply::WithThread(made) = reply else {
        panic!("the accepted topic must carry its first thread")
    };
    assert_eq!(made.topic.base.parent_id, Some(project));
    assert_eq!(made.thread.topic_id, made.topic.base.id);
    assert_eq!(
        made.thread.binding.as_ref().unwrap().agent.id,
        binding.agent_id
    );
    let workspace = made.thread.environment.as_ref().unwrap();
    let home: Id = sqlx::query_scalar("SELECT home_node_id FROM environments WHERE id=$1")
        .bind(workspace.id)
        .fetch_one(&world.db.pool)
        .await
        .unwrap();
    assert_eq!(
        home, made.topic.base.id,
        "an automatic workspace belongs to the actual admitted topic"
    );
}

#[tokio::test]
async fn a_refused_first_thread_leaves_no_project_topic_environment_or_job() {
    use orch_api_contract::binding::EnvironmentChoice;
    use orch_api_contract::nodes::{CreateThread, TopicCreate, TopicCreateBody};
    let world = World::new().await;
    let t = team(&world).await;
    let binding = start_binding(&world, &t).await;
    let project: Id = sqlx::query_scalar("SELECT parent_id FROM nodes WHERE id=$1")
        .bind(t.topic)
        .fetch_one(&world.db.pool)
        .await
        .unwrap();
    let mut environment = wanted(&t, "Must not remain");
    environment.home_node_id = None;
    let before = creation_counts(&world).await;
    let refused = world
        .app
        .call(TopicCreate, &[&project])
        .token(&t.c.admin.token)
        .body(&TopicCreateBody {
            first_thread: Some(CreateThread {
                binding: Some(binding),
                model: Some("not-a-model".into()),
                environment: Some(EnvironmentChoice::New(Box::new(environment))),
                ..Default::default()
            }),
            ..Default::default()
        })
        .send()
        .await
        .problem();
    assert_eq!(refused.code, ErrorCode::ModelNotAllowed);
    assert_eq!(
        creation_counts(&world).await,
        before,
        "even the enclosing topic is rolled back"
    );
}

#[tokio::test]
async fn an_explicit_empty_live_executor_report_overrules_the_templates_initial_promise() {
    use orch_api_contract::binding::{
        EnvironmentChoice, NodeBindingOptionsGet, NodeBindingOptionsGetQuery,
    };
    use orch_api_contract::nodes::{CreateThread, ThreadCreate};
    let world = World::new().await;
    let t = team(&world).await;
    let binding = start_binding(&world, &t).await;
    let environment = make(&world, &t, &t.c.admin, "Reported empty").await;
    sqlx::query("UPDATE environments SET facts=$2 WHERE id=$1")
        .bind(environment.base.id)
        .bind(json!({"executors":[]}))
        .execute(&world.db.pool)
        .await
        .unwrap();
    let options = world
        .app
        .call(NodeBindingOptionsGet, &[&t.topic])
        .token(&t.c.admin.token)
        .query(&NodeBindingOptionsGetQuery {
            environment_id: Some(environment.base.id),
            ..Default::default()
        })
        .send()
        .await
        .ok();
    let agent = options
        .providers
        .iter()
        .find(|row| row.provider.id == binding.provider_id)
        .unwrap()
        .agents
        .iter()
        .find(|row| row.agent.id == binding.agent_id)
        .unwrap();
    assert!(!agent.usable);
    assert!(
        agent
            .arrangements
            .iter()
            .all(|option| !option.available || !option.permitted)
    );
    world
        .set_at(
            orch_settings::Target::Node(t.topic),
            "env.default_id",
            json!(environment.base.id),
        )
        .await;
    let fresh = world
        .app
        .call(NodeBindingOptionsGet, &[&t.topic])
        .token(&t.c.admin.token)
        .query(&NodeBindingOptionsGetQuery {
            environment_new: true,
            ..Default::default()
        })
        .send()
        .await
        .ok();
    assert!(
        fresh
            .providers
            .iter()
            .find(|row| row.provider.id == binding.provider_id)
            .unwrap()
            .agents
            .iter()
            .find(|row| row.agent.id == binding.agent_id)
            .unwrap()
            .usable,
        "explicit New judges the template, not the existing shared default's live empty report"
    );
    let ambiguous = world
        .app
        .call(NodeBindingOptionsGet, &[&t.topic])
        .token(&t.c.admin.token)
        .query(&NodeBindingOptionsGetQuery {
            environment_new: true,
            environment_id: Some(environment.base.id),
            ..NodeBindingOptionsGetQuery::default()
        })
        .send()
        .await
        .problem();
    assert_eq!(ambiguous.code, ErrorCode::RequestInvalid);
    let before = creation_counts(&world).await;
    let refused = world
        .app
        .call(ThreadCreate, &[&t.topic])
        .token(&t.c.admin.token)
        .body(&CreateThread {
            binding: Some(binding),
            model: Some("atomic-1".into()),
            environment: Some(EnvironmentChoice::Use(environment.base.id)),
            ..Default::default()
        })
        .send()
        .await
        .problem();
    assert_eq!(refused.code, ErrorCode::BindingIncompatible);
    assert_eq!(refused.extra["reason"], json!("executor_missing"));
    assert_eq!(creation_counts(&world).await, before);
}

#[tokio::test]
async fn temporary_creation_reports_the_places_idle_time_and_keep_makes_it_lasting_in_one_reply() {
    let world = World::new().await;
    let t = team(&world).await;
    let mut request = wanted(&t, "Disposable work");
    request.config = Some(json!({"env.lifetime":"temporary"}));
    let made = world
        .app
        .call(EnvironmentCreate, &[])
        .token(&t.c.admin.token)
        .body(&request)
        .send()
        .await
        .ok()
        .into_full()
        .expect("ordinary standalone creation remains full");
    assert_eq!(made.home.id, t.topic);
    assert_eq!(made.config["env.lifetime"], json!("temporary"));
    assert_eq!(made.temporary.as_ref().unwrap().idle_hours, 24);
    sqlx::query("UPDATE jobs SET state='cancelled',finished_at=$2 WHERE environment_id=$1")
        .bind(made.base.id)
        .bind(world.now())
        .execute(&world.db.pool)
        .await
        .unwrap();
    let shown = world
        .app
        .call(EnvironmentGet, &[&made.base.id])
        .token(&t.c.admin.token)
        .send()
        .await
        .ok();
    assert_eq!(
        shown.temporary.unwrap().expires_at,
        Some(Time::new(world.now() + chrono::Duration::hours(24)))
    );
    let denied = world
        .app
        .call(EnvironmentKeep, &[&made.base.id])
        .token(&t.c.viewer.token)
        .send()
        .await
        .problem();
    assert_eq!(denied.code, ErrorCode::AuthzDenied);
    let kept = world
        .app
        .call(EnvironmentKeep, &[&made.base.id])
        .token(&t.c.admin.token)
        .send()
        .await
        .ok();
    assert!(kept.temporary.is_none() && kept.remove_at.is_none());
    assert_eq!(kept.config["env.lifetime"], json!("lasting"));
    let again = world
        .app
        .call(EnvironmentKeep, &[&made.base.id])
        .token(&t.c.admin.token)
        .send()
        .await
        .ok();
    assert_eq!(again.revision, kept.revision, "Keep is safe to retry");
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM environment_lifetimes WHERE environment_id=$1")
            .bind(made.base.id)
            .fetch_one(&world.db.pool)
            .await
            .unwrap();
    assert_eq!(count, 0);
    world
        .set_at(
            orch_settings::Target::Node(t.topic),
            "env.temporary_idle_hours",
            json!(6),
        )
        .await;
    request.name = Some("Six hour work".into());
    let shorter = world
        .app
        .call(EnvironmentCreate, &[])
        .token(&t.c.admin.token)
        .body(&request)
        .send()
        .await
        .ok()
        .into_full()
        .expect("ordinary standalone creation remains full");
    assert_eq!(shorter.temporary.unwrap().idle_hours, 6);
}

#[tokio::test]
async fn creation_in_an_explicit_place_works_with_multiple_orgs_and_a_missing_place_is_a_field_fault()
 {
    let world = World::new().await;
    let t = team(&world).await;
    let mut request = wanted(&t, "Placed work");
    request.home_node_id = None;
    let refused = world
        .app
        .call(EnvironmentCreate, &[])
        .token(&t.c.admin.token)
        .body(&request)
        .send()
        .await
        .problem();
    assert_eq!(refused.code, ErrorCode::RequestInvalid);
    assert!(
        refused.extra["errors"]
            .as_array()
            .unwrap()
            .iter()
            .any(|fault| fault["path"] == "home_node_id")
    );
    request.home_node_id = Some(t.topic);
    request.host_id = Some(Some(orch_provider_contract::pools::Target::host(t.host)));
    let made = world
        .app
        .call(EnvironmentCreate, &[])
        .token(&t.c.admin.token)
        .body(&request)
        .send()
        .await
        .ok()
        .into_full()
        .expect("ordinary standalone creation remains full");
    assert_eq!(made.home.id, t.topic);
    assert_eq!(made.template.unwrap().id, t.template);
    // The host it was asked for is its own value; it is shown as its host once its unit has volumes
    // there.
    assert_eq!(
        made.config["env.host_id"],
        json!(orch_provider_contract::pools::Target::host(t.host))
    );
    assert!(made.host.is_none());
}

#[tokio::test]
async fn keep_cannot_turn_a_failed_but_already_started_removal_into_a_false_promise() {
    let world = World::new().await;
    let t = team(&world).await;
    let mut request = wanted(&t, "Removal already began");
    request.config = Some(json!({"env.lifetime":"temporary"}));
    let made = world
        .app
        .call(EnvironmentCreate, &[])
        .token(&t.c.admin.token)
        .body(&request)
        .send()
        .await
        .ok()
        .into_full()
        .expect("ordinary standalone creation remains full");
    sqlx::query("UPDATE jobs SET state='failed',finished_at=$2 WHERE environment_id=$1")
        .bind(made.base.id)
        .bind(world.now())
        .execute(&world.db.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE environments SET removal_phase='removing',remove_at=$2 WHERE id=$1")
        .bind(made.base.id)
        .bind(world.now())
        .execute(&world.db.pool)
        .await
        .unwrap();
    let refused = world
        .app
        .call(EnvironmentKeep, &[&made.base.id])
        .token(&t.c.admin.token)
        .send()
        .await
        .problem();
    assert_eq!(refused.code, ErrorCode::PlanBlocked);
    let config: serde_json::Value =
        sqlx::query_scalar("SELECT config FROM environments WHERE id=$1")
            .bind(made.base.id)
            .fetch_one(&world.db.pool)
            .await
            .unwrap();
    assert_eq!(config["env.lifetime"], json!("temporary"));
}

async fn initial_source(world: &World, t: &Team, foreign: bool) -> Id {
    let owner = if foreign { &t.c.stranger } else { &t.c.admin };
    let topic = if foreign {
        let project = make_project(world, owner, owner.person.personal_org, "Other files").await;
        make_topic(world, owner, project.base.id, "Other source")
            .await
            .base
            .id
    } else {
        t.topic
    };
    let thread = orch_types::new_id();
    let mut conn = world.conn().await;
    orch_db::queries::hierarchy::testing::insert_node(
        &mut conn,
        thread,
        "thread",
        Some(topic),
        "Source",
        owner.id(),
    )
    .await
    .unwrap();
    let environment = orch_db::queries::hierarchy::testing::put_thread_in_environment(
        &mut conn,
        thread,
        "connected",
        owner.id(),
        topic,
    )
    .await
    .unwrap();
    start_resource(
        &mut conn,
        ObjectRef {
            kind: ResourceKind::Environment.into(),
            id: environment,
        },
        owner.id(),
        NewAccess::OnlyMe,
        Time::new(world.now()),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE environments SET status='running',workspace_root='/work',machine_id=(SELECT machine_id FROM hosts WHERE id=$2),generation=1,facts='{}' WHERE id=$1")
        .bind(environment).bind(t.host).execute(&mut *conn).await.unwrap();
    sqlx::query("UPDATE threads SET workspace_dir='selected' WHERE node_id=$1")
        .bind(thread)
        .execute(&mut *conn)
        .await
        .unwrap();
    thread
}

#[tokio::test]
async fn initial_files_accept_a_readable_selection_and_refuse_traversal_or_foreign_references_before_creation()
 {
    use orch_api_contract::{binding::NewEnvironmentFiles, forks::FileSelection};
    let world = World::new().await;
    let t = team(&world).await;
    let source = initial_source(&world, &t, false).await;
    let mut request = wanted(&t, "Selected files");
    request.files = Some(NewEnvironmentFiles::FromThread {
        from_thread: source,
        selection: Some(FileSelection::Selection {
            include: vec!["uploads/report.txt".into(), "shares/reference.md".into()],
            exclude: Some(vec!["shares/cache".into()]),
        }),
    });
    let made = world
        .app
        .call(EnvironmentCreate, &[])
        .token(&t.c.admin.token)
        .body(&request)
        .send()
        .await
        .ok()
        .into_full()
        .expect("ordinary standalone creation remains full");
    assert_eq!(made.base.status, EnvironmentStatus::Provisioning);
    let row = orch_db::queries::jobs::job(&mut *world.conn().await, made.job.unwrap().id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.plan["initial_files"]["thread"], json!(source));
    assert_eq!(
        row.plan["initial_files"]["selection"]["include"],
        json!(["uploads/report.txt", "shares/reference.md"])
    );
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM environments")
        .fetch_one(&world.db.pool)
        .await
        .unwrap();
    for path in ["../private", "/etc/passwd", "a/../../b", "a\\b"] {
        let mut request = wanted(&t, "Refused path");
        request.files = Some(NewEnvironmentFiles::FromThread {
            from_thread: source,
            selection: Some(FileSelection::Selection {
                include: vec![path.into()],
                exclude: None,
            }),
        });
        let reply = world
            .app
            .call(EnvironmentCreate, &[])
            .token(&t.c.admin.token)
            .body(&request)
            .send()
            .await;
        assert_eq!(reply.status, 400, "{path}: {:?}", reply.body);
    }
    let foreign = initial_source(&world, &t, true).await;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM environments")
        .fetch_one(&world.db.pool)
        .await
        .unwrap();
    let jobs_before: i64 = sqlx::query_scalar("SELECT count(*) FROM jobs")
        .fetch_one(&world.db.pool)
        .await
        .unwrap();
    let mut request = wanted(&t, "Refused foreign source");
    request.files = Some(NewEnvironmentFiles::FromThread {
        from_thread: foreign,
        selection: None,
    });
    let reply = world
        .app
        .call(EnvironmentCreate, &[])
        .token(&t.c.admin.token)
        .body(&request)
        .send()
        .await;
    assert_eq!(reply.problem().code, ErrorCode::AuthzDenied);
    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM environments")
        .fetch_one(&world.db.pool)
        .await
        .unwrap();
    let jobs_after: i64 = sqlx::query_scalar("SELECT count(*) FROM jobs")
        .fetch_one(&world.db.pool)
        .await
        .unwrap();
    assert_eq!((after, jobs_after), (count, jobs_before));
    assert_eq!(
        count,
        before + 1,
        "the only extra environment was the foreign source fixture"
    );
}

#[tokio::test]
async fn an_initial_snapshot_reference_has_to_exist_and_a_hash_is_not_an_initial_file_authority() {
    use orch_api_contract::binding::NewEnvironmentFiles;
    let world = World::new().await;
    let t = team(&world).await;
    let mut request = wanted(&t, "No such snapshot");
    request.files = Some(NewEnvironmentFiles::Snapshot {
        snapshot_id: orch_types::new_id(),
    });
    assert_eq!(
        world
            .app
            .call(EnvironmentCreate, &[])
            .token(&t.c.admin.token)
            .body(&request)
            .send()
            .await
            .problem()
            .code,
        ErrorCode::NotFound
    );
    let mut raw = serde_json::to_value(wanted(&t, "A hash is not authority")).unwrap();
    raw["files"] = json!({"blob":"a".repeat(64)});
    assert_eq!(
        world
            .app
            .call(EnvironmentCreate, &[])
            .token(&t.c.admin.token)
            .raw_body(&raw)
            .send()
            .await
            .status,
        400
    );
}

#[tokio::test]
async fn restart_is_one_manager_job_on_the_existing_unit_and_rejects_an_overlap_or_invalid_mode() {
    use orch_api_contract::environment::{
        EnvironmentRestart, EnvironmentRestartBody, EnvironmentRestartMode,
    };
    let world = World::new().await;
    let t = team(&world).await;
    let made = make(&world, &t, &t.c.admin, "Restart this unit").await;
    let runtime = orch_types::new_id();
    let mut conn = world.conn().await;
    sqlx::query("UPDATE jobs SET state='cancelled',finished_at=$2 WHERE environment_id=$1")
        .bind(made.base.id)
        .bind(world.now())
        .execute(&mut *conn)
        .await
        .unwrap();
    sqlx::query("UPDATE environments SET status='running',generation=1 WHERE id=$1")
        .bind(made.base.id)
        .execute(&mut *conn)
        .await
        .unwrap();
    sqlx::query("INSERT INTO runtimes(id,kind,host_id,unit_name,environment_id,driver,template_id,spec_hash,generation,state,volumes)
        VALUES($1,'environment',$2,'restart-unit',$3,'docker',$4,$5,1,'running','{}')")
        .bind(runtime).bind(t.host).bind(made.base.id).bind(t.template).bind([1_u8;32].as_slice()).execute(&mut *conn).await.unwrap();
    drop(conn);
    let refused = world
        .app
        .call(EnvironmentRestart, &[&made.base.id])
        .token(&t.c.viewer.token)
        .body(&EnvironmentRestartBody::default())
        .send()
        .await
        .problem();
    assert_eq!(refused.code, ErrorCode::AuthzDenied);
    let malformed = world
        .app
        .call(EnvironmentRestart, &[&made.base.id])
        .token(&t.c.admin.token)
        .raw_body(&json!({"mode":"force"}))
        .send()
        .await;
    assert_eq!(malformed.status, 400);
    let key_id = orch_types::new_id();
    // A key is bound to its stored identity: the bearer carries the row's ID.
    let key = orch_api_core::middleware::authentication::new_api_token(key_id);
    let policy: orch_access_contract::key_scope::KeyScope =
        serde_json::from_value(json!({"rules":[{
            "target":{"kind":"environment","id":made.base.id,"reach":"self"},
            "allow":[{"operation":"EnvironmentRestart","actions":["manage"]}]
        }]}))
        .unwrap();
    assert!(policy.validate().is_empty());
    orch_db::queries::identity::create_api_token_scoped(
        &mut *world.conn().await,
        &orch_db::queries::identity::NewApiToken {
            id: key_id,
            user_id: t.c.admin.id(),
            name: "Only this restart",
            token_hash: &orch_api_core::middleware::authentication::token_hash(&key),
            scopes: &[],
            node_id: None,
            at: world.now(),
            expires_at: None,
        },
        Some(&json!(policy)),
    )
    .await
    .unwrap();
    let reply = world
        .app
        .call(EnvironmentRestart, &[&made.base.id])
        .token(&key)
        .body(&EnvironmentRestartBody {
            mode: EnvironmentRestartMode::Wait,
        })
        .send()
        .await;
    assert_eq!(reply.status, 202);
    let job = reply.ok();
    assert_eq!(job.kind, "environment_restart");
    let row = orch_db::queries::jobs::job(&mut *world.conn().await, job.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.plan["runtime"], json!(runtime));
    assert_eq!(row.plan["restart_mode"], "wait");
    assert_eq!(row.created_by, Some(t.c.admin.id()));
    assert!(
        orch_engine::jobs::lifecycle_commands::environment::present(&row),
        "the deferred restart must retain its own operation instead of a caller-only fallback"
    );
    let retained: orch_engine::operation_scope::http_origin::HttpOrigin =
        serde_json::from_value(row.plan["environment_lifecycle"]["accepted"].clone()).unwrap();
    assert_eq!(retained.origin().operation(), "EnvironmentRestart");
    assert_eq!(retained.origin().user(), t.c.admin.id());
    assert!(
        matches!(retained.credential(),
        orch_engine::operation_scope::request_origin::Credential::Token { id, .. } if *id == key_id),
        "the actual original key must survive into later native phases"
    );
    let overlap = world
        .app
        .call(EnvironmentRestart, &[&made.base.id])
        .token(&t.c.admin.token)
        .body(&EnvironmentRestartBody {
            mode: EnvironmentRestartMode::Interrupt,
        })
        .send()
        .await
        .problem();
    assert_eq!(overlap.code, ErrorCode::EnvironmentUnavailable);
    let units: i64 = sqlx::query_scalar("SELECT count(*) FROM runtimes WHERE environment_id=$1")
        .bind(made.base.id)
        .fetch_one(&world.db.pool)
        .await
        .unwrap();
    assert_eq!(units, 1, "accepting restart allocates no successor");
}

async fn make(world: &World, team: &Team, by: &Who, name: &str) -> Environment {
    world
        .app
        .call(EnvironmentCreate, &[])
        .token(&by.token)
        .body(&wanted(team, name))
        .send()
        .await
        .ok()
        .into_full()
        .expect("ordinary standalone creation remains full")
}

#[tokio::test]
async fn a_known_unit_recipe_remains_a_unit_when_its_hosts_driver_report_is_missing() {
    let world = World::new().await;
    let t = team(&world).await;
    world
        .set_at(
            orch_settings::Target::Node(t.topic),
            "env.host_id",
            json!(orch_provider_contract::pools::Target::host(t.host)),
        )
        .await;
    let made = make(&world, &t, &t.c.admin, "Waiting for driver report").await;
    sqlx::query("UPDATE hosts SET drivers='{}'::jsonb WHERE id=$1")
        .bind(t.host)
        .execute(&world.db.pool)
        .await
        .unwrap();
    let shown = world
        .app
        .call(EnvironmentGet, &[&made.base.id])
        .token(&t.c.admin.token)
        .send()
        .await
        .ok();
    assert_eq!(
        shown.facts["environment_descriptor"]["lifecycle"],
        json!("unit"),
        "the template recipe is independent of a cached native driver report"
    );
    assert!(
        shown.facts["environment_descriptor"]["name"].is_null(),
        "missing native support is not invented"
    );
    let mut conn = world.conn().await;
    assert!(
        orch_db::queries::environment_facts::has_unit(&mut conn, made.base.id)
            .await
            .unwrap(),
        "Start and Stop do not misclassify the unit as a directory"
    );
}

#[tokio::test]
async fn creation_commits_its_owned_environment_and_job_before_a_slow_response_read() {
    let world = World::new().await;
    let t = team(&world).await;
    let mut blocker = world.db.pool.begin().await.unwrap();
    // This table is read only while assembling the response, after admission and its writes.
    sqlx::query("LOCK TABLE component_updates IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *blocker)
        .await
        .unwrap();
    let making = make(&world, &t, &t.c.admin, "Committed before response");
    let inspect = async {
        rig::eventually("the response's blocked component update read", || async {
            sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE datname=current_database() AND pid<>pg_backend_pid() AND wait_event_type='Lock' AND query LIKE 'SELECT machine_id,recommended_version,state,detail,command_id%FROM component_updates%')")
                .fetch_one(&world.db.pool).await.unwrap()
        }).await;
        let committed: (Id, Id) = sqlx::query_as(
            "SELECT id,owner_id FROM environments WHERE name='Committed before response'",
        )
        .fetch_one(&world.db.pool)
        .await
        .expect("slow presentation must not retain the creation transaction");
        assert_eq!(committed.1, t.c.admin.id());
        let jobs: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM jobs WHERE environment_id=$1 AND kind='environment_provision'",
        )
        .bind(committed.0)
        .fetch_one(&world.db.pool)
        .await
        .unwrap();
        assert_eq!(
            jobs, 1,
            "the environment and its durable job commit together"
        );
        blocker.rollback().await.unwrap();
    };
    let (made, ()) = tokio::join!(making, inspect);
    assert_eq!(made.base.name, "Committed before response");
}

#[tokio::test]
async fn confirmed_immediate_delete_returns_its_durable_job_and_no_predicted_expired_purge_date() {
    let world = World::new().await;
    let t = team(&world).await;
    let made = make(&world, &t, &t.c.admin, "Delete now").await;
    sqlx::query("UPDATE jobs SET state='cancelled',finished_at=$2 WHERE environment_id=$1")
        .bind(made.base.id)
        .bind(world.now())
        .execute(&world.db.pool)
        .await
        .unwrap();
    let call = || {
        let request = world
            .app
            .call(EnvironmentDelete, &[&made.base.id])
            .token(&t.c.admin.token)
            .query(&EnvironmentDeleteQuery {
                confirm: "Delete now".into(),
                at: None,
                expected_keep_days: None,
                expected_revision: None,
            });
        async move { request.send().await }
    };
    let reply = call().await;
    assert_eq!(reply.status, 202);
    let accepted: Environment = reply.ok();
    let promise = accepted.removal.as_ref().unwrap();
    assert_eq!(
        promise.phase,
        orch_api_contract::environment::EnvironmentRemovalPhase::Removing
    );
    assert!(promise.deleted_at.is_none() && promise.purge_at.is_none());
    let job = promise.job.as_ref().unwrap();
    assert_eq!(job.kind, "environment_remove");
    assert_eq!(accepted.job.as_ref().unwrap().id, job.id);
    let repeated: Environment = call().await.ok();
    assert_eq!(
        repeated.removal.as_ref().unwrap().job.as_ref().unwrap().id,
        job.id
    );
    assert_eq!(
        repeated.removal.as_ref().unwrap().revision,
        promise.revision
    );
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM jobs WHERE environment_id=$1 AND kind='environment_remove'",
    )
    .bind(made.base.id)
    .fetch_one(&world.db.pool)
    .await
    .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn a_person_makes_an_environment_on_a_host_they_may_use_and_is_given_the_job_that_makes_its_unit()
 {
    let world = World::new().await;
    let t = team(&world).await;
    let made = make(&world, &t, &t.c.admin, "Main").await;
    assert_eq!(made.base.name, "Main");
    assert_eq!(made.base.owner.username, "admin");
    assert_eq!(made.base.status, EnvironmentStatus::Provisioning);
    assert_eq!(made.home.id, t.topic);
    let job = made.job.expect("the job that makes the unit");
    assert_eq!(job.kind, "environment_provision");
    assert_eq!(job.state, JobState::Queued);
    assert_eq!(job.percent, 0);
    // The job is read by its own address, with its phases in the order they are carried out.
    let read: Job = world
        .app
        .call(JobGet, &[&job.id])
        .token(&t.c.admin.token)
        .send()
        .await
        .ok();
    assert_eq!(read.environment_id, Some(made.base.id));
    let phases: Vec<&str> = read
        .progress
        .phases
        .iter()
        .map(|phase| phase.name.as_str())
        .collect();
    assert_eq!(
        phases,
        [
            "schedule", "image", "volumes", "tools", "create", "enroll", "attach", "files",
            "after_up", "verify", "commit"
        ]
    );
    assert_eq!(read.created_by.unwrap().username, "admin");
    // The environment is theirs, and read back it shows the same job.
    let again: Environment = world
        .app
        .call(EnvironmentGet, &[&made.base.id])
        .token(&t.c.admin.token)
        .send()
        .await
        .ok();
    assert_eq!(again.job.unwrap().id, job.id);
    assert!(
        again
            .access
            .permissions
            .iter()
            .any(|word| word == "environment.manage")
    );
}

/// The first day of an install made as its README says: the stack starts with no account, and the token its own node
/// enrolls with waits for the first administrator, who is made at setup. The host the node enrolls then is that
/// administrator's to use as themself, with As admin off: Add environment with its defaults (a template, the host with
/// the most room) makes the environment there. Nobody else may use the host until its page says so.
#[tokio::test]
async fn the_administrator_made_at_setup_makes_an_environment_on_the_bundled_host_with_as_admin_off()
 {
    use orch_api_base::certificates::Adopted;
    use orch_api_contract::auth::{SetupCreate, SetupCreateBody};
    use orch_api_contract::binding::NewEnvironmentAccess;
    use orch_api_contract::resources::HostGet;
    use orch_link_contract::enrollment::EnrollRequest;
    use orch_link_contract::session::{Arch, Os, Platform, Role};
    let world = World::new().await;
    let certificates = world.app.app.link.certificates();
    // The first start writes the bundled node's token, and there is nobody yet to register it in the name of.
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("node_enrollment_token");
    let issued = orch_pki::enrollment::issue_token(
        certificates.authority(),
        std::time::Duration::ZERO,
        &world.app.clock,
    );
    std::fs::write(&file, format!("{}\n", issued.token)).unwrap();
    assert_eq!(
        certificates.adopt_token_file(&file).await.unwrap(),
        Adopted::WaitingForAdministrator
    );
    // Setup makes the first administrator, whose session starts with As admin off.
    let first = world
        .app
        .call(SetupCreate, &[])
        .body(&SetupCreateBody {
            username: "owner".to_owned(),
            display_name: "Owner".to_owned(),
            password: support::PASSWORD.to_owned(),
            email: None,
            timezone: None,
        })
        .send()
        .await
        .ok()
        .into_full()
        .expect("setup returns its first session");
    let owner = Who {
        person: support::Person {
            id: first.user.user.id,
            username: "owner".to_owned(),
            email: String::new(),
            personal_org: first
                .user
                .personal_org_id
                .expect("the first administrator has a place of their own"),
        },
        token: first.access_token,
    };
    // The token is registered in their name, the node enrolls with it, and its session reports what it offers.
    assert_eq!(
        certificates.adopt_token_file(&file).await.unwrap(),
        Adopted::Registered
    );
    let enrolled = certificates
        .enroll(
            &EnrollRequest {
                machine_id: None,
                token: issued.token.to_string(),
                csr_pem: orch_pki::enrollment::PendingEnrollment::start()
                    .unwrap()
                    .csr_pem()
                    .to_owned(),
                name: "orch-node".to_owned(),
                platform: Platform {
                    os: Os::Linux,
                    arch: Arch::X86_64,
                },
                connector_version: "0.1.0".to_owned(),
                protocol_versions: vec![orch_link_contract::version::PROTOCOL_VERSION],
                roles: vec![Role::Node],
            },
            &orch_db::audit::Origin::default(),
        )
        .await
        .unwrap();
    let host: Id =
        sqlx::query_scalar("SELECT id FROM hosts WHERE machine_id = $1 AND bundled_with_server")
            .bind(enrolled.machine_id)
            .fetch_one(&world.db.pool)
            .await
            .unwrap();
    reports_docker(&world, host, 16_384).await;
    let seen: orch_api_contract::resources::Host = world
        .app
        .call(HostGet, &[&host])
        .token(&owner.token)
        .send()
        .await
        .ok();
    assert!(
        seen.access
            .permissions
            .iter()
            .any(|permission| permission == "host.use"),
        "the first administrator uses the bundled host as themself: {:?}",
        seen.access.permissions
    );
    // Add environment, as its dialog sends it by default: in their own place, Host Automatic, Only me.
    let template = a_template(&world, &owner, owner.person.personal_org, "Default").await;
    let asked = |home: Id, template: Id| NewEnvironment {
        name: Some("Mine".to_owned()),
        home_node_id: Some(home),
        template_id: Some(template),
        host_id: Some(None),
        access: Some(NewEnvironmentAccess::OnlyMe),
        ..NewEnvironment::default()
    };
    let made: Environment = world
        .app
        .call(EnvironmentCreate, &[])
        .token(&owner.token)
        .body(&asked(owner.person.personal_org, template))
        .send()
        .await
        .ok()
        .into_full()
        .expect("ordinary standalone creation remains full");
    // Its unit is not there yet, so the host it goes to is the one its job was admitted on.
    let job = made.job.expect("the job that makes its unit");
    let admitted: Option<Id> =
        sqlx::query_scalar("SELECT (plan->>'admitted_host')::uuid FROM jobs WHERE id = $1")
            .bind(job.id)
            .fetch_one(&world.db.pool)
            .await
            .unwrap();
    assert_eq!(admitted, Some(host), "Automatic chose the bundled host");
    // Another member neither sees the host nor has an environment made on it.
    let member = places::person(&world, "member").await;
    let hidden = world
        .app
        .call(HostGet, &[&host])
        .token(&member.token)
        .send()
        .await
        .problem();
    assert_eq!(hidden.code, ErrorCode::AuthzDenied);
    let theirs = a_template(&world, &member, member.person.personal_org, "Theirs").await;
    let blocked = world
        .app
        .call(EnvironmentCreate, &[])
        .token(&member.token)
        .body(&asked(member.person.personal_org, theirs))
        .send()
        .await
        .problem();
    assert_eq!(blocked.code, ErrorCode::PlanBlocked);
    assert_eq!(blocked.extra["reason"], "no_host");
}

#[tokio::test]
async fn a_person_cannot_make_two_environments_under_one_name_in_an_org() {
    let world = World::new().await;
    let t = team(&world).await;
    let first = make(&world, &t, &t.c.admin, "Main").await;
    let again = world
        .app
        .call(EnvironmentCreate, &[])
        .token(&t.c.admin.token)
        .body(&wanted(&t, "main"))
        .send()
        .await
        .problem();
    assert_eq!(again.code, ErrorCode::ConflictExists);
    assert_eq!(again.extra["existing_id"], json!(first.base.id));
}

#[tokio::test]
async fn somebody_who_may_not_interact_in_the_place_is_refused_with_what_is_missing() {
    let world = World::new().await;
    let t = team(&world).await;
    let refused = world
        .app
        .call(EnvironmentCreate, &[])
        .token(&t.c.viewer.token)
        .body(&wanted(&t, "Main"))
        .send()
        .await
        .problem();
    assert_eq!(refused.code, ErrorCode::AuthzDenied);
    assert!(
        missing_permissions(&refused).contains(&"topic.interact".to_owned()),
        "{refused:?}"
    );
    let nothing: i64 = sqlx::query_scalar("SELECT count(*) FROM environments")
        .fetch_one(&world.db.pool)
        .await
        .unwrap();
    assert_eq!(nothing, 0, "a refusal makes nothing");
}

#[tokio::test]
async fn a_host_that_is_named_and_cannot_take_the_environment_is_not_replaced_by_another() {
    let world = World::new().await;
    let t = team(&world).await;
    let busy = a_host(&world, &t.c.admin, t.c.acme, "Busy box", 100_000).await;
    sqlx::query("UPDATE hosts SET schedulable = false WHERE id = $1")
        .bind(busy)
        .execute(&world.db.pool)
        .await
        .unwrap();
    let mut asking = wanted(&t, "Main");
    asking.host_id = Some(Some(orch_provider_contract::pools::Target::host(busy)));
    let blocked = world
        .app
        .call(EnvironmentCreate, &[])
        .token(&t.c.admin.token)
        .body(&asking)
        .send()
        .await
        .problem();
    assert_eq!(blocked.code, ErrorCode::PlanBlocked);
    assert_eq!(blocked.extra["reason"], "no_host");
    // The detail is the code's sentence; the host is named among what blocks.
    assert_eq!(
        blocked.detail,
        orch_api_contract::messages::for_code(ErrorCode::PlanBlocked)
    );
    assert_eq!(
        blocked.extra["host_blockers"][0]["host"]["name"],
        "Busy box"
    );
    assert_eq!(
        blocked.extra["host_blockers"].as_array().unwrap().len(),
        1,
        "a named plan reports only its selected host"
    );
    assert_eq!(blocked.extra["host_blockers"][0]["host"]["id"], json!(busy));
    // Left to the scheduler, the host that can is used.
    let made = make(&world, &t, &t.c.admin, "Main").await;
    assert_eq!(made.base.status, EnvironmentStatus::Provisioning);
}

#[tokio::test]
async fn a_blocked_creation_names_each_authorized_offline_host_and_its_first_observed_time_without_making_anything()
 {
    let world = World::new().await;
    let t = team(&world).await;
    let second = a_host(&world, &t.c.admin, t.c.acme, "docker-2", 16_384).await;
    let since = world.now() - chrono::Duration::minutes(20);
    {
        let mut conn = world.conn().await;
        sqlx::query("UPDATE hosts SET name='docker-1' WHERE id=$1")
            .bind(t.host)
            .execute(&mut *conn)
            .await
            .unwrap();
        let policy = orch_link_contract::policy::LocalPolicy::installed(
            orch_link_contract::policy::PolicyDefaults::Managed,
        );
        for host in [t.host, second] {
            let machine: Id = sqlx::query_scalar("SELECT machine_id FROM hosts WHERE id=$1")
                .bind(host)
                .fetch_one(&mut *conn)
                .await
                .unwrap();
            sqlx::query("UPDATE machines SET facts=facts || $2 WHERE id=$1")
                .bind(machine)
                .bind(json!({"policy":policy.reported()}))
                .execute(&mut *conn)
                .await
                .unwrap();
            orch_db::queries::resources::set_presence(&mut conn, machine, false, None, since)
                .await
                .unwrap();
            orch_db::queries::resources::set_presence(
                &mut conn,
                machine,
                false,
                None,
                since + chrono::Duration::minutes(1),
            )
            .await
            .unwrap();
        }
    }
    let before: (i64, i64) =
        sqlx::query_as("SELECT (SELECT count(*) FROM environments),(SELECT count(*) FROM jobs)")
            .fetch_one(&world.db.pool)
            .await
            .unwrap();
    let refused = world
        .app
        .call(EnvironmentCreate, &[])
        .token(&t.c.admin.token)
        .body(&wanted(&t, "Blocked by offline hosts"))
        .send()
        .await
        .problem();
    assert_eq!(refused.code, ErrorCode::PlanBlocked);
    let hosts = refused.extra["host_blockers"].as_array().unwrap();
    assert_eq!(hosts.len(), 2);
    for name in ["docker-1", "docker-2"] {
        let host = hosts
            .iter()
            .find(|host| host["host"]["name"] == name)
            .unwrap();
        assert_eq!(host["online"], false);
        assert_eq!(host["offline_since"], json!(Time::new(since)));
        assert!(host["message"].as_str().unwrap().contains("offline"));
    }
    let after: (i64, i64) =
        sqlx::query_as("SELECT (SELECT count(*) FROM environments),(SELECT count(*) FROM jobs)")
            .fetch_one(&world.db.pool)
            .await
            .unwrap();
    assert_eq!(after, before, "a refused plan never creates a unit or job");
}

#[tokio::test]
async fn a_job_is_read_by_those_who_may_see_what_it_is_about_and_by_nobody_else() {
    let world = World::new().await;
    let t = team(&world).await;
    let made = make(&world, &t, &t.c.admin, "Main").await;
    let job = made.job.unwrap().id;
    let stranger = world
        .app
        .call(JobGet, &[&job])
        .token(&t.c.stranger.token)
        .send()
        .await
        .problem();
    assert_eq!(stranger.code, ErrorCode::AuthzDenied);
    let unknown = world
        .app
        .call(JobGet, &[&orch_types::new_id()])
        .token(&t.c.admin.token)
        .send()
        .await
        .problem();
    assert_eq!(unknown.code, ErrorCode::NotFound);
}

#[tokio::test]
async fn a_job_is_stopped_by_whoever_manages_its_environment_and_a_removal_is_not_stopped() {
    let world = World::new().await;
    let t = team(&world).await;
    let made = make(&world, &t, &t.c.admin, "Main").await;
    let job = made.job.unwrap().id;
    let refused = world
        .app
        .call(JobCancel, &[&job])
        .token(&t.c.stranger.token)
        .send()
        .await
        .problem();
    assert_eq!(refused.code, ErrorCode::AuthzDenied);
    let asked: Job = world
        .app
        .call(JobCancel, &[&job])
        .token(&t.c.admin.token)
        .send()
        .await
        .ok()
        .into_full()
        .expect("ordinary cancellation keeps the full job");
    assert_eq!(asked.id, job);
    let requested: bool = sqlx::query_scalar("SELECT plan ? 'cancel' FROM jobs WHERE id = $1")
        .bind(job)
        .fetch_one(&world.db.pool)
        .await
        .unwrap();
    assert!(
        requested,
        "the request to stop is written on the job, for whichever process runs it"
    );
    // A removal is withdrawn before it begins, never stopped under way.
    let removal = {
        let mut conn = world.conn().await;
        sqlx::query("UPDATE jobs SET state = 'succeeded', finished_at = now() WHERE id = $1")
            .bind(job)
            .execute(&mut *conn)
            .await
            .unwrap();
        world
            .app
            .app
            .engine
            .schedule_environment_removal(
                &mut conn,
                made.base.id,
                Some(t.c.admin.id()),
                world.now(),
                world.now(),
            )
            .await
            .unwrap();
        orch_engine::jobs::remove::queue(&mut conn, world.now(), made.base.id, None)
            .await
            .unwrap()
    };
    let stopping = world
        .app
        .call(JobCancel, &[&removal.id])
        .token(&t.c.admin.token)
        .send()
        .await
        .problem();
    assert_eq!(stopping.code, ErrorCode::PlanBlocked);
}

#[tokio::test]
async fn the_places_of_a_topic_are_the_hosts_the_caller_may_use_with_why_one_cannot_be_chosen_and_the_environments_they_manage()
 {
    let world = World::new().await;
    let t = team(&world).await;
    let small = a_host(&world, &t.c.admin, t.c.acme, "Small box", 8_192).await;
    sqlx::query("UPDATE hosts SET schedulable = false WHERE id = $1")
        .bind(small)
        .execute(&world.db.pool)
        .await
        .unwrap();
    let made = make(&world, &t, &t.c.admin, "Main").await;
    let listed = world
        .app
        .call(TopicPlaceList, &[&t.topic])
        .token(&t.c.admin.token)
        .query(&orch_api_contract::environment::PlaceListQuery {
            template_id: Some(t.template),
            config: None,
        })
        .send()
        .await
        .ok();
    let hosts: Vec<_> = listed
        .iter()
        .filter_map(|place| match place {
            Place::Host(host) => Some(host),
            Place::Environment(_) => None,
        })
        .collect();
    assert_eq!(hosts.len(), 2);
    assert_eq!(
        hosts[0].host.name, "Build box",
        "the most free memory first"
    );
    assert!(hosts[0].usable && hosts[0].automatic);
    assert_eq!(hosts[0].owner.as_ref().unwrap().username, "admin");
    assert_eq!(hosts[0].host.address, "acme.admin.Build box");
    assert_eq!(hosts[0].capacity.memory_mb, 16_384);
    let captured = hosts[0]
        .calculation
        .as_ref()
        .expect("the scheduler supplies its calculation");
    assert_eq!(captured.capacities.memory_mb, 16_384);
    assert!(
        captured.capacities_as_of.is_none(),
        "fixture declarations carry no report date"
    );
    let mut old = serde_json::to_value(hosts[0]).unwrap();
    old.as_object_mut().unwrap().remove("calculation");
    assert!(
        serde_json::from_value::<orch_api_contract::environment::PlaceHost>(old)
            .unwrap()
            .calculation
            .is_none()
    );

    assert!(!hosts[1].usable && !hosts[1].automatic);
    assert_eq!(hosts[1].reasons, [HostReason::Unschedulable]);
    let environments: Vec<_> = listed
        .iter()
        .filter_map(|place| match place {
            Place::Environment(each) => Some(each),
            Place::Host(_) => None,
        })
        .collect();
    assert_eq!(
        environments.len(),
        1,
        "the environments the caller manages follow the hosts"
    );
    assert_eq!(environments[0].environment.id, made.base.id);
    // The viewer may not interact in the place: they are not shown where one could be made.
    let refused = world
        .app
        .call(TopicPlaceList, &[&t.topic])
        .token(&t.c.viewer.token)
        .query(&orch_api_contract::environment::PlaceListQuery {
            template_id: Some(t.template),
            config: None,
        })
        .send()
        .await
        .problem();
    assert_eq!(refused.code, ErrorCode::AuthzDenied);
}

#[tokio::test]
async fn program_consent_is_readable_in_a_config_preview_but_cannot_be_copied_into_a_new_environment()
 {
    use orch_api_contract::binding::EnvironmentChoice;
    use orch_api_contract::nodes::{CreateThread, ThreadCreate};
    let world = World::new().await;
    let t = team(&world).await;
    let binding = start_binding(&world, &t).await;
    let config = json!({"exec.version_overrides":{"codex":{
        "path":"/controlled/codex","version":"unknown","by":t.c.admin.id(),
        "at":"2026-10-31T00:00:00.000Z"
    }}});
    let before = creation_counts(&world).await;
    let audit_before: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_log")
        .fetch_one(&world.db.pool)
        .await
        .unwrap();
    let preview = world
        .app
        .call(TopicPlaceList, &[&t.topic])
        .token(&t.c.admin.token)
        .query(&orch_api_contract::environment::PlaceListQuery {
            template_id: Some(t.template),
            config: Some(config.to_string()),
        })
        .send()
        .await
        .ok();
    assert!(preview.iter().any(|place| matches!(place, Place::Host(_))));
    let mut malformed = config.clone();
    malformed["exec.version_overrides"]["codex"]
        .as_object_mut()
        .unwrap()
        .remove("at");
    let invalid = world
        .app
        .call(TopicPlaceList, &[&t.topic])
        .token(&t.c.admin.token)
        .query(&orch_api_contract::environment::PlaceListQuery {
            template_id: Some(t.template),
            config: Some(malformed.to_string()),
        })
        .send()
        .await
        .problem();
    assert_eq!(invalid.code, ErrorCode::RequestInvalid);
    let mut request = wanted(&t, "Cannot copy consent");
    request.config = Some(config);
    let refused = world
        .app
        .call(EnvironmentCreate, &[])
        .token(&t.c.admin.token)
        .body(&request)
        .send()
        .await
        .problem();
    assert_eq!(refused.code, ErrorCode::RequestInvalid);
    assert_eq!(
        refused.extra["errors"][0]["path"],
        "config.exec.version_overrides"
    );
    let refused = world
        .app
        .call(ThreadCreate, &[&t.topic])
        .token(&t.c.admin.token)
        .body(&CreateThread {
            binding: Some(binding),
            model: Some("atomic-1".into()),
            environment: Some(EnvironmentChoice::New(Box::new(request))),
            ..Default::default()
        })
        .send()
        .await
        .problem();
    assert_eq!(refused.code, ErrorCode::RequestInvalid);
    assert_eq!(creation_counts(&world).await, before);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM audit_log")
            .fetch_one(&world.db.pool)
            .await
            .unwrap(),
        audit_before
    );
}

#[tokio::test]
async fn a_topic_names_the_environment_that_new_threads_join_and_lists_its_environments_with_that_one_first()
 {
    let world = World::new().await;
    let t = team(&world).await;
    let first = make(&world, &t, &t.c.admin, "First").await;
    let second = make(&world, &t, &t.c.admin, "Second").await;
    let set = |environment: Option<Id>, who: &Who| {
        let call = world
            .app
            .call(TopicDefaultEnvironmentSet, &[&t.topic])
            .token(&who.token)
            .body(&TopicDefaultEnvironmentSetBody {
                environment_id: environment,
            });
        async move { call.send().await }
    };
    let topic = set(Some(second.base.id), &t.c.admin).await.ok();
    assert_eq!(topic.default_environment_id, Some(second.base.id));
    let listed = world
        .app
        .call(TopicEnvironmentList, &[&t.topic])
        .token(&t.c.admin.token)
        .send()
        .await
        .ok()
        .items;
    assert_eq!(
        listed
            .iter()
            .map(|each| each.base.id)
            .collect::<Vec<_>>()
            .first(),
        Some(&second.base.id),
        "the default first"
    );
    let searched = world
        .app
        .call(TopicEnvironmentList, &[&t.topic])
        .token(&t.c.admin.token)
        .query(&orch_api_contract::common::CollectionQuery {
            q: Some("First".into()),
            limit: Some(1),
            cursor: None,
        })
        .send()
        .await
        .ok();
    assert_eq!(searched.items.len(), 1);
    assert_eq!(searched.items[0].base.id, first.base.id);
    let one = world
        .app
        .call(TopicEnvironmentList, &[&t.topic])
        .token(&t.c.admin.token)
        .query(&orch_api_contract::common::CollectionQuery {
            limit: Some(1),
            ..Default::default()
        })
        .send()
        .await
        .ok();
    assert_eq!(one.items[0].base.id, second.base.id);
    let rest = world
        .app
        .call(TopicEnvironmentList, &[&t.topic])
        .token(&t.c.admin.token)
        .query(&orch_api_contract::common::CollectionQuery {
            limit: Some(1),
            cursor: one.next_cursor,
            ..Default::default()
        })
        .send()
        .await
        .ok();
    assert_eq!(rest.items[0].base.id, first.base.id);
    assert_ne!(first.base.id, second.base.id);
    // Only whoever manages the topic names its default, and nothing changes for the rest.
    let refused = set(Some(first.base.id), &t.c.viewer).await.problem();
    assert_eq!(refused.code, ErrorCode::AuthzDenied);
    let still = world
        .app
        .call(TopicEnvironmentList, &[&t.topic])
        .token(&t.c.admin.token)
        .send()
        .await
        .ok()
        .items;
    assert_eq!(still[0].base.id, second.base.id);
    let cleared = set(None, &t.c.admin).await.ok();
    assert_eq!(cleared.default_environment_id, None);
}

#[tokio::test]
async fn an_environment_that_is_stopped_is_started_by_a_job_and_one_that_is_up_is_told_so() {
    let world = World::new().await;
    let t = team(&world).await;
    let made = make(&world, &t, &t.c.admin, "Main").await;
    let open = made.job.unwrap().id;
    // The making is under way: starting it shows that job, and makes no second.
    let started: Job = world
        .app
        .call(EnvironmentStart, &[&made.base.id])
        .token(&t.c.admin.token)
        .send()
        .await
        .ok();
    assert_eq!(started.id, open);
    // Up, there is no job to show.
    sqlx::query("UPDATE jobs SET state = 'succeeded', finished_at = now() WHERE id = $1")
        .bind(open)
        .execute(&world.db.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE environments SET status = 'running' WHERE id = $1")
        .bind(made.base.id)
        .execute(&world.db.pool)
        .await
        .unwrap();
    let up = world
        .app
        .call(EnvironmentStart, &[&made.base.id])
        .token(&t.c.admin.token)
        .send()
        .await
        .problem();
    assert_eq!(up.code, ErrorCode::ConflictExists);
    // Stopped, and without a unit to start, it is made anew by a job of its own.
    sqlx::query("UPDATE environments SET status = 'stopped' WHERE id = $1")
        .bind(made.base.id)
        .execute(&world.db.pool)
        .await
        .unwrap();
    let anew: Job = world
        .app
        .call(EnvironmentStart, &[&made.base.id])
        .token(&t.c.admin.token)
        .send()
        .await
        .ok();
    assert_ne!(anew.id, open);
    assert_eq!(anew.kind, "environment_provision");
    // Somebody who does not manage it cannot start it.
    let refused = world
        .app
        .call(EnvironmentStart, &[&made.base.id])
        .token(&t.c.viewer.token)
        .send()
        .await
        .problem();
    assert_eq!(refused.code, ErrorCode::AuthzDenied);
}

#[tokio::test]
async fn an_environment_without_a_unit_is_stopped_at_once_and_a_directory_on_a_machine_is_not_stopped_from_here()
 {
    let world = World::new().await;
    let t = team(&world).await;
    let made = make(&world, &t, &t.c.admin, "Main").await;
    sqlx::query(
        "UPDATE jobs SET state = 'cancelled', finished_at = now() WHERE environment_id = $1",
    )
    .bind(made.base.id)
    .execute(&world.db.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE environments SET status = 'running' WHERE id = $1")
        .bind(made.base.id)
        .execute(&world.db.pool)
        .await
        .unwrap();
    let stopped: Environment = world
        .app
        .call(EnvironmentStop, &[&made.base.id])
        .token(&t.c.admin.token)
        .body(&EnvironmentStopBody { interrupt: false })
        .send()
        .await
        .ok();
    assert_eq!(stopped.base.status, EnvironmentStatus::Stopped);
    sqlx::query("UPDATE environments SET placement = 'connected', template_id = NULL, status = 'running' WHERE id = $1")
        .bind(made.base.id)
        .execute(&world.db.pool)
        .await
        .unwrap();
    let refused = world
        .app
        .call(EnvironmentStop, &[&made.base.id])
        .token(&t.c.admin.token)
        .body(&EnvironmentStopBody { interrupt: false })
        .send()
        .await
        .problem();
    assert_eq!(refused.code, ErrorCode::PlanBlocked);
}

#[tokio::test]
async fn keeping_awake_counts_as_activity_and_keeping_withdraws_a_removal_that_has_not_begun() {
    let world = World::new().await;
    let t = team(&world).await;
    let made = make(&world, &t, &t.c.admin, "Main").await;
    sqlx::query(
        "UPDATE jobs SET state = 'cancelled', finished_at = now() WHERE environment_id = $1",
    )
    .bind(made.base.id)
    .execute(&world.db.pool)
    .await
    .unwrap();
    let kept: Environment = world
        .app
        .call(EnvironmentKeepAwake, &[&made.base.id])
        .token(&t.c.admin.token)
        .send()
        .await
        .ok();
    assert!(kept.last_activity_at.is_some(), "it counts as activity now");
    // A removal is scheduled for it, and withdrawn.
    let scheduled: Environment = world
        .app
        .call(EnvironmentDelete, &[&made.base.id])
        .token(&t.c.admin.token)
        .query(&EnvironmentDeleteQuery {
            confirm: "Main".to_owned(),
            at: Some(Time::new(world.now() + chrono::Duration::days(1))),
            expected_keep_days: None,
            expected_revision: None,
        })
        .send()
        .await
        .ok();
    assert!(scheduled.remove_at.is_some());
    let kept: Environment = world
        .app
        .call(EnvironmentKeep, &[&made.base.id])
        .token(&t.c.admin.token)
        .send()
        .await
        .ok();
    assert!(kept.remove_at.is_none() && kept.remove_reason.is_none());
    // Somebody who does not manage it cannot keep it awake.
    let refused = world
        .app
        .call(EnvironmentKeepAwake, &[&made.base.id])
        .token(&t.c.viewer.token)
        .send()
        .await
        .problem();
    assert_eq!(refused.code, ErrorCode::AuthzDenied);
}

#[tokio::test]
async fn running_native_work_defers_the_reported_idle_deadline_until_the_work_ends() {
    use orch_db::queries::threads::{self, NewSegment};
    use orch_link_contract::background::{BackgroundTask, BackgroundTaskKind, BackgroundTaskState};

    let world = World::new().await;
    let t = team(&world).await;
    let made = make(&world, &t, &t.c.admin, "Native work").await;
    let binding = start_binding(&world, &t).await;
    sqlx::query("UPDATE jobs SET state='cancelled',finished_at=now() WHERE environment_id=$1")
        .bind(made.base.id)
        .execute(&world.db.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO runtimes(id,kind,host_id,unit_name,environment_id,driver,template_id,spec_hash,generation,state,volumes) VALUES($1,'environment',$2,'idle-work-unit',$3,'docker',$4,$5,1,'running','{}')")
        .bind(orch_types::new_id()).bind(t.host).bind(made.base.id).bind(t.template).bind([0_u8;32].as_slice())
        .execute(&world.db.pool).await.unwrap();
    sqlx::query("UPDATE environments SET status='running',generation=1,config=$2,last_activity_at=$3 WHERE id=$1")
        .bind(made.base.id).bind(json!({"env.idle_stop_minutes":60})).bind(world.now()-chrono::Duration::hours(2))
        .execute(&world.db.pool).await.unwrap();
    let idle: Environment = world
        .app
        .call(EnvironmentGet, &[&made.base.id])
        .token(&t.c.admin.token)
        .send()
        .await
        .ok();
    assert!(
        idle.idle_stop_at.is_some(),
        "the fixture has an enabled unit idle policy"
    );

    let thread = orch_types::new_id();
    let segment = orch_types::new_id();
    let item = orch_types::new_id();
    let mut conn = world.conn().await;
    assert!(
        threads::insert_thread(
            &mut conn,
            thread,
            t.topic,
            "Background work",
            t.c.admin.id(),
            world.now()
        )
        .await
        .unwrap()
    );
    threads::insert_segment(
        &mut conn,
        &NewSegment {
            id: segment,
            thread_id: thread,
            agent_id: binding.agent_id,
            provider_id: binding.provider_id,
            environment_id: made.base.id,
            env_generation: 1,
            arrangement: "separated",
            executor: Some("orch-exec"),
            tool_set: None,
            credential_path: "forwarded",
            native_session_ref: Some("idle-work-session"),
            started_by: Some(t.c.admin.id()),
            started_at: world.now(),
        },
        1,
    )
    .await
    .unwrap();
    sqlx::query("UPDATE threads SET environment_id=$2,current_segment_id=$3,agent_id=$4,provider_id=$5,state='idle' WHERE node_id=$1")
        .bind(thread).bind(made.base.id).bind(segment).bind(binding.agent_id).bind(binding.provider_id).execute(&mut *conn).await.unwrap();
    let task = BackgroundTask {
        id: "native-work".into(),
        run_id: None,
        native_item_ref: "background-item".into(),
        origin_turn: orch_types::new_id(),
        kind: BackgroundTaskKind::Command,
        label: "Indexing".into(),
        name: None,
        nickname: None,
        role: None,
        state: BackgroundTaskState::Running,
        exit_code: None,
        can_end: false,
    };
    sqlx::query("INSERT INTO items(id,thread_id,segment_id,stream,kind,status,payload,seq_created,seq_updated) VALUES($1,$2,$3,'main','tool_call','completed',$4,1,1)")
        .bind(item).bind(thread).bind(segment).bind(json!({"name":"run","arguments":{},"background_tasks":{"work":{"task":task}}}))
        .execute(&mut *conn).await.unwrap();
    drop(conn);
    let held: Environment = world
        .app
        .call(EnvironmentGet, &[&made.base.id])
        .token(&t.c.admin.token)
        .send()
        .await
        .ok();
    assert!(
        held.idle_stop_at.is_none(),
        "running native work holds the idle stop"
    );
    assert_eq!(
        serde_json::to_value(&held).unwrap()["idle_stop_deferred"],
        true
    );

    sqlx::query("UPDATE environments SET config=$2 WHERE id=$1")
        .bind(made.base.id)
        .bind(json!({"env.idle_stop_minutes":0}))
        .execute(&world.db.pool)
        .await
        .unwrap();
    let off: Environment = world
        .app
        .call(EnvironmentGet, &[&made.base.id])
        .token(&t.c.admin.token)
        .send()
        .await
        .ok();
    assert_eq!(
        serde_json::to_value(&off).unwrap()["idle_stop_deferred"],
        false,
        "an off policy is not a deferred stop"
    );
    sqlx::query("UPDATE environments SET config=$2 WHERE id=$1")
        .bind(made.base.id)
        .bind(json!({"env.idle_stop_minutes":60}))
        .execute(&world.db.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE items SET payload=jsonb_set(payload,'{background_tasks,work,task,state}', '\"completed\"') WHERE id=$1").bind(item).execute(&world.db.pool).await.unwrap();
    let ready: Environment = world
        .app
        .call(EnvironmentGet, &[&made.base.id])
        .token(&t.c.admin.token)
        .send()
        .await
        .ok();
    assert!(ready.idle_stop_at.is_some());
    assert_eq!(
        serde_json::to_value(&ready).unwrap()["idle_stop_deferred"],
        false
    );
}

#[tokio::test]
async fn a_removal_uses_the_previewed_recovery_window_and_refuses_a_changed_policy_before_effects()
{
    let world = World::new().await;
    orch_db::queries::settings::put(
        &mut *world.conn().await,
        None,
        "retention.deleted_keep_days",
        &orch_db::queries::settings::Stored {
            value: &serde_json::json!(1),
            locked: false,
            by: None,
            at: world.now(),
        },
        None,
    )
    .await
    .unwrap();
    let t = team(&world).await;
    sqlx::query("DELETE FROM settings WHERE key='env.removed_keep_days'")
        .execute(&world.db.pool)
        .await
        .unwrap();
    let made = make(&world, &t, &t.c.admin, "Recovery window").await;
    sqlx::query("UPDATE jobs SET state='cancelled',finished_at=$2 WHERE environment_id=$1")
        .bind(made.base.id)
        .bind(world.now())
        .execute(&world.db.pool)
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(&made).unwrap()["removal_keep_days"],
        1,
        "the displayed default is bounded by deployment retention"
    );
    sqlx::query("INSERT INTO settings(node_id,key,value) VALUES($1,'env.removed_keep_days','0') ON CONFLICT(node_id,key) DO UPDATE SET value='0'")
        .bind(t.c.acme).execute(&world.db.pool).await.unwrap();
    let refused = world.app.call(EnvironmentDelete, &[&made.base.id]).token(&t.c.admin.token)
        .query(&json!({"confirm":"Recovery window","expected_keep_days":1,"expected_revision":made.revision}))
        .send().await.problem();
    assert_eq!(refused.code, ErrorCode::ConflictStaleRevision);
    let current: Environment = world
        .app
        .call(EnvironmentGet, &[&made.base.id])
        .token(&t.c.admin.token)
        .send()
        .await
        .ok();
    assert!(
        current.remove_at.is_none(),
        "no removal was accepted under a different promise"
    );
    assert_eq!(
        serde_json::to_value(&current).unwrap()["removal_keep_days"],
        0
    );
    let accepted: Environment = world.app.call(EnvironmentDelete, &[&made.base.id]).token(&t.c.admin.token)
        .query(&json!({"confirm":"Recovery window","expected_keep_days":0,"expected_revision":current.revision}))
        .send().await.ok();
    assert_eq!(accepted.removal.unwrap().keep_days, 0);
}

#[tokio::test]
async fn the_fleet_of_a_place_lists_its_environments_with_their_hosts_and_the_hosts_the_caller_manages()
 {
    let world = World::new().await;
    let t = team(&world).await;
    let made = make(&world, &t, &t.c.admin, "Main").await;
    let fleet = world
        .app
        .call(NodeEnvironmentList, &[&t.topic])
        .token(&t.c.admin.token)
        .query(&NodeEnvironmentListQuery::default())
        .send()
        .await
        .ok();
    assert_eq!(fleet.entries.len(), 1);
    let entry = &fleet.entries[0];
    assert_eq!(entry.environment.id, made.base.id);
    assert_eq!(entry.template.as_ref().unwrap().name, "Small");
    assert!(entry.manageable);
    assert_eq!(fleet.hosts.len(), 1);
    assert_eq!(fleet.hosts[0].name, "Build box");
    assert_eq!(fleet.hosts[0].memory_capacity_mb, 16_384);
    assert!(fleet.hosts[0].schedulable);
    let none = world
        .app
        .call(NodeEnvironmentList, &[&t.topic])
        .token(&t.c.admin.token)
        .query(&NodeEnvironmentListQuery {
            status: Some(EnvironmentStatus::Running),
            ..NodeEnvironmentListQuery::default()
        })
        .send()
        .await
        .ok();
    assert!(none.entries.is_empty(), "only those in the state asked for");
}

#[tokio::test]
async fn a_hosts_manager_sees_everything_that_runs_on_it_and_takes_a_unit_away_after_naming_it() {
    let world = World::new().await;
    let t = team(&world).await;
    let made = make(&world, &t, &t.c.admin, "Main").await;
    sqlx::query(
        "UPDATE jobs SET state = 'cancelled', finished_at = now() WHERE environment_id = $1",
    )
    .bind(made.base.id)
    .execute(&world.db.pool)
    .await
    .unwrap();
    let runtime = orch_types::new_id();
    sqlx::query(
        "INSERT INTO runtimes (id, kind, host_id, unit_name, environment_id, driver, template_id, spec_hash, state, volumes)
         VALUES ($1, 'environment', $2, 'orch-environment-0123456789ab', $3, 'docker', $4, $5, 'running', '{}')",
    )
    .bind(runtime)
    .bind(t.host)
    .bind(made.base.id)
    .bind(t.template)
    .bind([0_u8; 32].as_slice())
    .execute(&world.db.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE environments SET status = 'running' WHERE id = $1")
        .bind(made.base.id)
        .execute(&world.db.pool)
        .await
        .unwrap();
    let listed = world
        .app
        .call(HostRuntimeList, &[&t.host])
        .token(&t.c.admin.token)
        .query(&HostRuntimeListQuery {
            kind: Some(UnitKind::Environment),
            ..Default::default()
        })
        .send()
        .await
        .ok()
        .items;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].unit_name, "orch-environment-0123456789ab");
    assert_eq!(listed[0].environment.as_ref().unwrap().id, made.base.id);
    assert_eq!(listed[0].template.name, "Small");
    let providers = world
        .app
        .call(HostRuntimeList, &[&t.host])
        .token(&t.c.admin.token)
        .query(&HostRuntimeListQuery {
            kind: Some(UnitKind::Provider),
            ..Default::default()
        })
        .send()
        .await
        .ok()
        .items;
    assert!(providers.is_empty());
    // Somebody who does not manage the host sees nothing of it.
    let refused = world
        .app
        .call(HostRuntimeList, &[&t.host])
        .token(&t.c.viewer.token)
        .query(&HostRuntimeListQuery::default())
        .send()
        .await
        .problem();
    assert_eq!(refused.code, ErrorCode::AuthzDenied);
    // The unit's name is asked for, to be sure; then the unit goes and the environment stands stopped.
    let wrong = world
        .app
        .call(HostRuntimeDelete, &[&t.host, &runtime])
        .token(&t.c.admin.token)
        .query(&HostRuntimeDeleteQuery {
            confirm: "another".to_owned(),
            volumes: None,
            force: None,
        })
        .send()
        .await
        .problem();
    assert_eq!(wrong.code, ErrorCode::RequestInvalid);
    // By force is for a provider's unit: for an environment's it is refused with its reason, and changes nothing.
    let forced = world
        .app
        .call(HostRuntimeDelete, &[&t.host, &runtime])
        .token(&t.c.admin.token)
        .query(&HostRuntimeDeleteQuery {
            confirm: "orch-environment-0123456789ab".to_owned(),
            volumes: None,
            force: Some(true),
        })
        .send()
        .await
        .problem();
    assert_eq!(forced.code, ErrorCode::PlanBlocked);
    assert_eq!(
        forced
            .extra
            .get("reason")
            .and_then(|reason| reason.as_str()),
        Some("force_environment")
    );
    assert_eq!(
        forced.extra.get("can_force"),
        Some(&serde_json::Value::Bool(false))
    );
    world
        .app
        .call(HostRuntimeDelete, &[&t.host, &runtime])
        .token(&t.c.admin.token)
        .query(&HostRuntimeDeleteQuery {
            confirm: "orch-environment-0123456789ab".to_owned(),
            volumes: None,
            force: None,
        })
        .send()
        .await
        .ok();
    let (state, status): (String, String) = sqlx::query_as(
        "SELECT r.state, e.status FROM runtimes r JOIN environments e ON e.id = r.environment_id WHERE r.id = $1",
    )
    .bind(runtime)
    .fetch_one(&world.db.pool)
    .await
    .unwrap();
    assert_eq!((state.as_str(), status.as_str()), ("retired", "stopped"));
}

#[tokio::test]
async fn explicit_new_keeps_its_placement_refusal_while_implicit_creation_needs_template_use() {
    use orch_api_contract::binding::EnvironmentChoice;
    use orch_api_contract::nodes::{CreateThread, ThreadCreate};
    use orch_api_contract::resources::{HostGet, TemplateGet};
    let world = World::new().await;
    let t = team(&world).await;
    let binding = start_binding(&world, &t).await;
    places::give_role(&world, t.topic, &t.c.viewer, "developer", &t.c.admin).await;
    for (kind, id, permission) in [
        ("agent", binding.agent_id, "agent.use"),
        ("provider", binding.provider_id, "provider.use"),
        ("host", t.host, "host.use"),
        ("template", t.template, "template.view"),
    ] {
        resources::name_person(&world, kind, id, permission, t.c.viewer.id()).await;
    }
    let host = world
        .app
        .call(HostGet, &[&t.host])
        .token(&t.c.viewer.token)
        .send()
        .await
        .ok();
    let template = world
        .app
        .call(TemplateGet, &[&t.template])
        .token(&t.c.viewer.token)
        .send()
        .await
        .ok();
    assert!(host.access.permissions.iter().any(|p| p == "host.use"));
    assert!(
        !template
            .access
            .permissions
            .iter()
            .any(|p| p == "template.use")
    );
    let before = creation_counts(&world).await;
    assert_eq!(before.0, 0);
    let mut request = CreateThread {
        binding: Some(binding),
        model: Some("atomic-1".into()),
        environment: Some(EnvironmentChoice::New(Box::new(wanted(
            &t,
            "Explicit workspace",
        )))),
        ..Default::default()
    };
    let explicit = world
        .app
        .call(ThreadCreate, &[&t.topic])
        .token(&t.c.viewer.token)
        .body(&request)
        .send()
        .await
        .problem();
    assert_eq!(explicit.code, ErrorCode::PlanBlocked, "{explicit:?}");
    assert_eq!(explicit.extra["reason"], json!("no_host"));
    assert_eq!(creation_counts(&world).await, before);
    request.environment = None;
    let implicit = world
        .app
        .call(ThreadCreate, &[&t.topic])
        .token(&t.c.viewer.token)
        .body(&request)
        .send()
        .await
        .problem();
    assert_eq!(creation_counts(&world).await, before);
    assert_eq!(
        implicit.code,
        ErrorCode::EnvironmentNoneUsable,
        "{implicit:?}"
    );
}

#[tokio::test]
async fn choosing_another_template_checks_the_agent_and_host_that_will_actually_start() {
    use orch_api_contract::binding::NodeBindingOptionsGet;
    let world = World::new().await;
    let t = team(&world).await;
    let binding = start_binding(&world, &t).await;
    let alternate = a_template(&world, &t.c.admin, t.c.acme, "Agent ready").await;
    sqlx::query("UPDATE env_templates SET spec=jsonb_set(spec,'{exec,offers}','[]') WHERE id=$1")
        .bind(t.template)
        .execute(&world.db.pool)
        .await
        .unwrap();
    world
        .set_at(
            orch_settings::Target::Node(t.topic),
            "env.host_id",
            json!(orch_provider_contract::pools::Target::host(
                orch_types::new_id()
            )),
        )
        .await;
    for (template, host, automatic, ready) in [
        (t.template, Some(t.host), false, false),
        (alternate, Some(t.host), false, true),
        (alternate, Some(orch_types::new_id()), false, false),
        (alternate, None, false, false),
        (alternate, None, true, true),
    ] {
        let mut query =
            json!({ "environment_new": true, "template_id": template, "host_auto": automatic });
        if let Some(host) = host {
            query["host_id"] = json!(host);
        }
        let offered = world
            .app
            .call(NodeBindingOptionsGet, &[&t.topic])
            .token(&t.c.admin.token)
            .query(&query)
            .send()
            .await
            .ok();
        let agent = offered
            .providers
            .iter()
            .find(|row| row.provider.id == binding.provider_id)
            .unwrap()
            .agents
            .iter()
            .find(|row| row.agent.id == binding.agent_id)
            .unwrap();
        assert_eq!(
            agent.usable, ready,
            "the exact chosen template and host decide readiness"
        );
    }
}

#[tokio::test]
async fn a_pool_manager_cancels_only_its_pending_placements_while_direct_host_users_keep_working() {
    use orch_api_contract::{
        environment::EnvironmentCreateResponse,
        pools::{PoolUpdate, PoolUpdateBody},
    };
    use orch_provider_contract::pools::{Kind, Target};
    let world = World::new().await;
    let t = team(&world).await;
    places::give_role(&world, t.topic, &t.c.viewer, "developer", &t.c.boss).await;
    resources::name_person(
        &world,
        "template",
        t.template,
        "template.use",
        t.c.viewer.id(),
    )
    .await;
    resources::name_person(&world, "host", t.host, "host.use", t.c.viewer.id()).await;
    let mut conn = world.conn().await;
    let pool = fixtures::insert_resource(
        &mut conn,
        "pool",
        Some(t.c.admin.id()),
        Some(t.c.acme),
        "Pending build pool",
    )
    .await
    .unwrap();
    start_resource(
        &mut conn,
        ObjectRef {
            kind: ResourceKind::Pool.into(),
            id: pool,
        },
        t.c.admin.id(),
        NewAccess::OnlyMe,
        Time::new(world.now()),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE pools SET kind='host',definition=$2 WHERE id=$1").bind(pool)
        .bind(json!({"kind":"host","enabled":true,"policy":{"type":"round_robin"},"lend_members":false,"members":[],"config":{}}))
        .execute(&mut *conn).await.unwrap();
    sqlx::query(
        "INSERT INTO pool_members(pool_id,id,position,rule,enabled) VALUES($1,$2,0,$3,true)",
    )
    .bind(pool)
    .bind(orch_types::new_id())
    .bind(json!({"type":"single","resource":{"kind":"host","id":t.host}}))
    .execute(&mut *conn)
    .await
    .unwrap();
    drop(conn);
    resources::name_person(&world, "pool", pool, "pool.use", t.c.viewer.id()).await;
    let mut jobs = Vec::new();
    for (name, target) in [
        (
            "Pending through pool",
            Target::Pool {
                id: pool,
                kind: Kind::Host,
            },
        ),
        ("Pending directly", Target::host(t.host)),
    ] {
        let mut body = wanted(&t, name);
        body.host_id = Some(Some(target));
        let made = world
            .app
            .call(EnvironmentCreate, &[])
            .token(&t.c.viewer.token)
            .body(&body)
            .send()
            .await
            .ok();
        let environment = match made {
            EnvironmentCreateResponse::Full(environment) => environment.base.id,
            EnvironmentCreateResponse::Receipt(receipt) => receipt.environment_id,
        };
        let id: Id = sqlx::query_scalar(
            "SELECT id FROM jobs WHERE environment_id=$1 AND kind='environment_provision'",
        )
        .bind(environment)
        .fetch_one(&world.db.pool)
        .await
        .unwrap();
        jobs.push(id);
    }
    world
        .app
        .call(PoolUpdate, &[&pool])
        .token(&t.c.admin.token)
        .body(&PoolUpdateBody {
            expected_revision: 1,
            name: "Pending build pool".into(),
            description: String::new(),
            enabled: false,
            policy: Some(orch_provider_contract::pools::Policy::RoundRobin),
            lend_members: false,
            config: None,
        })
        .send()
        .await
        .ok();
    let mut conn = world.conn().await;
    let pooled = orch_db::queries::jobs::job(&mut conn, jobs[0])
        .await
        .unwrap()
        .unwrap();
    let direct = orch_db::queries::jobs::job(&mut conn, jobs[1])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pooled.created_by, Some(t.c.viewer.id()));
    assert_eq!(direct.created_by, Some(t.c.viewer.id()));
    assert!(pooled.plan["pool_choice"].is_string());
    assert!(direct.plan["pool_choice"].is_null());
    assert!(
        pooled.cancel_requested(),
        "the manager closes the actual admitted pool job even when its actor still has direct Host Use"
    );
    assert!(
        !direct.cancel_requested(),
        "the direct peer does not borrow the pool's stop"
    );
    let disabled: bool = sqlx::query_scalar("SELECT disabled FROM hosts WHERE id=$1")
        .bind(t.host)
        .fetch_one(&mut *conn)
        .await
        .unwrap();
    assert!(!disabled);
    drop(conn);
    let mut body = wanted(&t, "Direct work after pool disable");
    body.host_id = Some(Some(Target::host(t.host)));
    assert_eq!(
        world
            .app
            .call(EnvironmentCreate, &[])
            .token(&t.c.viewer.token)
            .body(&body)
            .send()
            .await
            .status
            .as_u16(),
        201
    );
}
