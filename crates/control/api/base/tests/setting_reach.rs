//! A setting's actual visible descendants and overrides, with merge rules, locks and bounded paging over the real routes.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]

mod places;
mod support;

use crate::support::FullPermissionPageReply;
use orch_api_contract::access::{PageChange, PermissionPageUpdate};
use orch_api_contract::admin::AdminSettingReachGet;
use orch_api_contract::common::{ErrorCode, PageQuery};
use orch_api_contract::settings::{
    NodeSettingReachGet, NodeSettingSet, NodeSettingSetBody, SettingReach,
};
use orch_types::{Id, Json, new_id};
use places::{Who, admin, join, make_org, make_project, make_topic, person};
use serde_json::json;
use support::{Statements, World};

async fn put(world: &World, who: &Who, at: Id, key: &str, value: Json, locked: bool) {
    world
        .app
        .call(NodeSettingSet, &[&at, &key])
        .token(&who.token)
        .body(&NodeSettingSetBody {
            model_choice: None,
            value,
            locked: Some(locked),
            expected_revision: None,
        })
        .send()
        .await
        .ok();
}

async fn reach(world: &World, who: &Who, at: Id, key: &str, page: PageQuery) -> SettingReach {
    world
        .app
        .call(NodeSettingReachGet, &[&at, &key])
        .token(&who.token)
        .query(&page)
        .send()
        .await
        .ok()
}

async fn thread(world: &World, owner: &Who, topic: Id) -> Id {
    named_thread(world, owner, topic, "A thread", true).await
}

/// A thread of `topic`; without an `audience` nobody but its owner may read it.
async fn named_thread(world: &World, owner: &Who, topic: Id, name: &str, audience: bool) -> Id {
    let id = new_id();
    let mut conn = world.conn().await;
    orch_db::queries::hierarchy::testing::insert_node(
        &mut conn,
        id,
        "thread",
        Some(topic),
        name,
        owner.id(),
    )
    .await
    .unwrap();
    // Define its read audience explicitly; the reach fixture does not need a running binding.
    if audience {
        orch_db::queries::access::testing::add_entry(
            &mut conn,
            &orch_db::queries::access::PageKey::new("node", id, "live"),
            "any",
            "thread.view",
            ("role", Some(topic), Some("viewer")),
            None,
            world.now(),
        )
        .await
        .unwrap();
    }
    id
}

#[tokio::test]
async fn a_viewer_can_inspect_reach_and_a_private_branch_leaks_neither_its_name_nor_its_count() {
    let world = World::new().await;
    let owner = person(&world, "owner").await;
    let viewer = person(&world, "viewer").await;
    let org = make_org(&world, &owner, "Team", "team").await.base.id;
    join(&world, org, org, &viewer, "viewer", &owner).await;
    let project = make_project(&world, &owner, org, "Web").await.base.id;
    let topic = make_topic(&world, &owner, project, "Login").await.base.id;
    thread(&world, &owner, topic).await;
    let hidden = make_topic(&world, &owner, project, "Secret override")
        .await
        .base
        .id;
    thread(&world, &owner, hidden).await;
    put(
        &world,
        &owner,
        org,
        "agents.subagents_at_once",
        json!(4),
        false,
    )
    .await;
    put(
        &world,
        &owner,
        hidden,
        "agents.subagents_at_once",
        json!(2),
        false,
    )
    .await;
    world
        .app
        .call(PermissionPageUpdate, &[&"nodes", &hidden])
        .token(&owner.token)
        .body(&serde_json::from_value::<PageChange>(json!({"whole":"private"})).unwrap())
        .send()
        .await
        .full_permission_page()
        .ok();
    let shown = reach(
        &world,
        &viewer,
        org,
        "agents.subagents_at_once",
        PageQuery::default(),
    )
    .await;
    // Web, and the General project a team's org starts with.
    assert_eq!(
        (
            shown.applies.projects,
            shown.applies.topics,
            shown.applies.threads
        ),
        (2, 1, 1)
    );
    assert!(shown.overrides.items.is_empty());
    let owner_view = reach(
        &world,
        &owner,
        org,
        "agents.subagents_at_once",
        PageQuery::default(),
    )
    .await;
    assert_eq!(
        owner_view
            .overrides
            .items
            .iter()
            .map(|node| node.id)
            .collect::<Vec<_>>(),
        vec![hidden]
    );
    let outsider = person(&world, "outsider").await;
    assert_eq!(
        world
            .app
            .call(NodeSettingReachGet, &[&org, &"agents.subagents_at_once"])
            .token(&outsider.token)
            .send()
            .await
            .problem()
            .code,
        ErrorCode::AuthzDenied
    );
}

#[tokio::test]
async fn an_ignored_wider_minimum_is_not_an_override_and_a_tighter_one_is() {
    let world = World::new().await;
    let owner = person(&world, "owner").await;
    let org = make_org(&world, &owner, "Team", "team").await.base.id;
    let project = make_project(&world, &owner, org, "Web").await.base.id;
    let topic = make_topic(&world, &owner, project, "Login").await.base.id;
    thread(&world, &owner, topic).await;
    // The project's wider minimum was chosen before the org's ceiling, which only narrows it.
    put(
        &world,
        &owner,
        project,
        "agents.subagents_at_once",
        json!(8),
        false,
    )
    .await;
    put(
        &world,
        &owner,
        org,
        "agents.subagents_at_once",
        json!(4),
        false,
    )
    .await;
    let same = reach(
        &world,
        &owner,
        org,
        "agents.subagents_at_once",
        PageQuery::default(),
    )
    .await;
    // Web, and the General project a team's org starts with.
    assert_eq!(
        (
            same.applies.projects,
            same.applies.topics,
            same.applies.threads
        ),
        (2, 1, 1)
    );
    assert!(same.overrides.items.is_empty());
    put(
        &world,
        &owner,
        topic,
        "agents.subagents_at_once",
        json!(2),
        false,
    )
    .await;
    let tighter = reach(
        &world,
        &owner,
        org,
        "agents.subagents_at_once",
        PageQuery::default(),
    )
    .await;
    assert_eq!(
        (
            tighter.applies.projects,
            tighter.applies.topics,
            tighter.applies.threads
        ),
        (2, 0, 0)
    );
    assert_eq!(
        tighter
            .overrides
            .items
            .iter()
            .map(|node| node.id)
            .collect::<Vec<_>>(),
        vec![topic]
    );
}

#[tokio::test]
async fn additive_values_keep_the_parent_contribution_and_locked_out_rows_are_not_overrides() {
    let world = World::new().await;
    let owner = person(&world, "owner").await;
    let org = make_org(&world, &owner, "Team", "team").await.base.id;
    let project = make_project(&world, &owner, org, "Web").await.base.id;
    let topic = make_topic(&world, &owner, project, "Login").await.base.id;
    put(
        &world,
        &owner,
        org,
        "agent.instructions",
        json!("Team guidance"),
        false,
    )
    .await;
    put(
        &world,
        &owner,
        topic,
        "agent.instructions",
        json!("Topic guidance"),
        false,
    )
    .await;
    let added = reach(
        &world,
        &owner,
        org,
        "agent.instructions",
        PageQuery::default(),
    )
    .await;
    // Web, and the General project a team's org starts with.
    assert_eq!((added.applies.projects, added.applies.topics), (2, 1));
    assert!(added.overrides.items.is_empty());
    put(&world, &owner, topic, "auto.title", json!("off"), false).await;
    put(&world, &owner, org, "auto.title", json!("harness"), true).await;
    let locked = reach(&world, &owner, org, "auto.title", PageQuery::default()).await;
    assert_eq!((locked.applies.projects, locked.applies.topics), (2, 1));
    assert!(locked.overrides.items.is_empty());
}

#[tokio::test]
async fn overrides_page_without_changing_the_counts_and_the_query_count_does_not_grow_with_children()
 {
    let world = World::new().await;
    let owner = person(&world, "owner").await;
    let org = make_org(&world, &owner, "Team", "team").await.base.id;
    let project = make_project(&world, &owner, org, "Web").await.base.id;
    put(&world, &owner, org, "auto.title", json!("harness"), false).await;
    let mut topics = Vec::new();
    let mut one_child_statements = None;
    for index in 0..11 {
        let topic = make_topic(&world, &owner, project, &format!("Topic {index}"))
            .await
            .base
            .id;
        put(&world, &owner, topic, "auto.title", json!("off"), false).await;
        topics.push(topic);
        if index == 0 {
            let before = Statements::now();
            reach(&world, &owner, org, "auto.title", PageQuery::default()).await;
            one_child_statements = Some(Statements::now() - before);
        }
    }
    topics.sort_unstable();
    let start = Statements::now();
    let first = reach(
        &world,
        &owner,
        org,
        "auto.title",
        PageQuery {
            limit: Some(2),
            cursor: None,
        },
    )
    .await;
    let statements = Statements::now() - start;
    assert_eq!(
        first
            .overrides
            .items
            .iter()
            .map(|node| node.id)
            .collect::<Vec<_>>(),
        topics[..2]
    );
    let next = reach(
        &world,
        &owner,
        org,
        "auto.title",
        PageQuery {
            limit: Some(200),
            cursor: first.overrides.next_cursor,
        },
    )
    .await;
    assert_eq!(
        next.overrides
            .items
            .iter()
            .map(|node| node.id)
            .collect::<Vec<_>>(),
        topics[2..]
    );
    assert_eq!(first.applies, next.applies);
    assert_eq!(
        statements,
        one_child_statements.unwrap(),
        "one frame and one settings read for one or eleven children"
    );
}

#[tokio::test]
async fn system_reach_has_the_system_settings_read_gate_and_unknown_keys_are_not_settings() {
    let world = World::new().await;
    let ordinary = person(&world, "ordinary").await;
    let boss = admin(&world, "boss").await;
    assert_eq!(
        world
            .app
            .call(AdminSettingReachGet, &[&"agents.subagents_at_once"])
            .token(&ordinary.token)
            .send()
            .await
            .problem()
            .code,
        ErrorCode::AuthzDenied
    );
    world
        .app
        .call(AdminSettingReachGet, &[&"agents.subagents_at_once"])
        .token(&boss.token)
        .send()
        .await
        .ok();
    assert_eq!(
        world
            .app
            .call(AdminSettingReachGet, &[&"not.a.setting"])
            .token(&boss.token)
            .send()
            .await
            .problem()
            .code,
        ErrorCode::NotFound
    );
}

/// A managed environment homed at `home`, made from a template of its own; `running` gives it a running runtime.
async fn environment(world: &World, owner: &Who, home: Id, name: &str, running: bool) -> Id {
    let mut conn = world.conn().await;
    let id = orch_db::queries::resources::access_fixtures::insert_environment(
        &mut conn,
        owner.id(),
        Some(home),
        name,
        "managed",
    )
    .await
    .unwrap();
    if running {
        let machine =
            orch_db::queries::resources::testing::insert_machine(&mut conn, name, "managed")
                .await
                .unwrap();
        let host = new_id();
        // A host belongs to an org, however deep its environments are homed.
        let org: Id = sqlx::query_scalar("SELECT org_id FROM nodes WHERE id = $1")
            .bind(home)
            .fetch_one(&mut *conn)
            .await
            .unwrap();
        orch_db::queries::resources::insert_host(
            &mut conn,
            &orch_db::queries::resources::NewHost {
                id: host,
                machine_id: machine,
                owner_id: Some(owner.id()),
                home_id: Some(org),
                name,
            },
            world.now(),
        )
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO runtimes (id, kind, host_id, environment_id, unit_name, driver, template_id, spec_hash, state)
             SELECT $1, 'environment', $2, e.id, $3, 'test', e.template_id, decode(repeat('00', 32), 'hex'), 'running'
               FROM environments e WHERE e.id = $4",
        )
        .bind(new_id())
        .bind(host)
        .bind(format!("unit-{id}"))
        .bind(id)
        .execute(&mut *conn)
        .await
        .unwrap();
    }
    id
}

/// A thread of `topic` that runs in `environment`.
async fn thread_in(world: &World, owner: &Who, topic: Id, environment: Id, name: &str) -> Id {
    let id = new_id();
    let mut conn = world.conn().await;
    assert!(
        orch_db::queries::threads::insert_thread(
            &mut conn,
            id,
            topic,
            name,
            owner.id(),
            world.now()
        )
        .await
        .unwrap()
    );
    sqlx::query("UPDATE threads SET environment_id = $2 WHERE node_id = $1")
        .bind(id)
        .bind(environment)
        .execute(&mut *conn)
        .await
        .unwrap();
    orch_db::queries::access::testing::add_entry(
        &mut conn,
        &orch_db::queries::access::PageKey::new("node", id, "live"),
        "any",
        "thread.view",
        ("role", Some(topic), Some("viewer")),
        None,
        world.now(),
    )
    .await
    .unwrap();
    id
}

fn group(
    reach: &SettingReach,
    when: orch_api_contract::resource_facts::ResourceApplicationWhen,
) -> Option<&orch_api_contract::resource_facts::ResourceApplicationGroup> {
    reach.applications.iter().find(|group| group.when == when)
}

#[tokio::test]
async fn a_skills_change_reaches_every_thread_below_at_the_next_turn_and_counts_what_the_reader_may_not_see()
 {
    use orch_api_contract::resource_facts::ResourceApplicationWhen::BeforeNextTurn;
    let world = World::new().await;
    let owner = person(&world, "owner").await;
    let viewer = person(&world, "viewer").await;
    let org = make_org(&world, &owner, "Team", "team").await.base.id;
    join(&world, org, org, &viewer, "viewer", &owner).await;
    let project = make_project(&world, &owner, org, "Web").await.base.id;
    let topic = make_topic(&world, &owner, project, "Login").await.base.id;
    thread(&world, &owner, topic).await;
    thread(&world, &owner, topic).await;
    let other = make_topic(&world, &owner, project, "Other topic")
        .await
        .base
        .id;
    named_thread(&world, &owner, other, "Other thread", false).await;
    put(&world, &owner, org, "agents.skills", json!({}), false).await;
    // Three threads are below. The viewer is given the number of all of them and the names of those it may read.
    let shown = reach(&world, &viewer, org, "agents.skills", PageQuery::default()).await;
    let later =
        group(&shown, BeforeNextTurn).expect("threads read a changed skill at their next turn");
    assert_eq!(later.count, 3);
    assert_eq!(later.visible.len() as i64 + later.hidden, 3);
    assert!(later.visible.iter().all(|row| row.object.is_some()));
    assert!(later.apply.is_none() && later.apply_targets.is_empty());
    let owner_view = reach(&world, &owner, org, "agents.skills", PageQuery::default()).await;
    let all = group(&owner_view, BeforeNextTurn).unwrap();
    assert_eq!((all.count, all.visible.len(), all.hidden), (3, 3, 0));
    // A setting whose change waits for nobody has no groups.
    let plain = reach(
        &world,
        &owner,
        org,
        "agents.subagents_at_once",
        PageQuery::default(),
    )
    .await;
    assert!(plain.applications.is_empty());
}

#[tokio::test]
async fn an_mcp_change_reaches_the_threads_of_the_environments_below_and_a_switched_off_server_refuses_their_calls_now()
 {
    use orch_api_contract::resource_facts::ResourceApplicationWhen::{BeforeNextTurn, Now};
    let world = World::new().await;
    let owner = person(&world, "owner").await;
    let org = make_org(&world, &owner, "Team", "team").await.base.id;
    let project = make_project(&world, &owner, org, "Web").await.base.id;
    let topic = make_topic(&world, &owner, project, "Login").await.base.id;
    let inside = environment(&world, &owner, topic, "Inside", false).await;
    // An environment of the project is not below the topic: its threads are not reached.
    let outside = environment(&world, &owner, project, "Outside", false).await;
    thread_in(&world, &owner, topic, inside, "First").await;
    thread_in(&world, &owner, topic, inside, "Second").await;
    thread_in(&world, &owner, topic, outside, "Third").await;
    put(&world, &owner, org, "mcp.enabled", json!({}), false).await;
    let at_topic = reach(&world, &owner, topic, "mcp.enabled", PageQuery::default()).await;
    assert_eq!(group(&at_topic, BeforeNextTurn).unwrap().count, 2);
    assert_eq!(group(&at_topic, Now).unwrap().count, 2);
    assert_eq!(
        group(&at_topic, BeforeNextTurn)
            .unwrap()
            .visible
            .iter()
            .map(|row| row.name.as_str())
            .collect::<Vec<_>>()
            .len(),
        2
    );
    // The whole org reaches all three.
    let at_org = reach(&world, &owner, org, "mcp.enabled", PageQuery::default()).await;
    assert_eq!(group(&at_org, BeforeNextTurn).unwrap().count, 3);
}

#[tokio::test]
async fn a_mount_change_reaches_running_environments_only_after_an_update_and_a_template_only_new_ones()
 {
    use orch_api_contract::resource_facts::{
        ResourceApplicationAction,
        ResourceApplicationWhen::{Updated, WhenMade},
    };
    let world = World::new().await;
    let owner = person(&world, "owner").await;
    let viewer = person(&world, "viewer").await;
    let org = make_org(&world, &owner, "Team", "team").await.base.id;
    join(&world, org, org, &viewer, "viewer", &owner).await;
    let project = make_project(&world, &owner, org, "Web").await.base.id;
    let topic = make_topic(&world, &owner, project, "Login").await.base.id;
    let running = environment(&world, &owner, topic, "Running one", true).await;
    environment(&world, &owner, topic, "Stopped one", false).await;
    put(&world, &owner, org, "env.mounts", json!({}), false).await;
    let mounts = reach(&world, &owner, org, "env.mounts", PageQuery::default()).await;
    let updated =
        group(&mounts, Updated).expect("a running environment keeps what it started with");
    assert_eq!(updated.count, 1);
    assert_eq!(updated.apply, Some(ResourceApplicationAction::Update));
    assert_eq!(
        updated
            .apply_targets
            .iter()
            .map(|object| object.id)
            .collect::<Vec<_>>(),
        vec![running]
    );
    assert!(group(&mounts, WhenMade).is_none());
    // Both environments are made from their own template: a default template reaches only those made after it.
    let templates = reach(&world, &owner, org, "env.template_id", PageQuery::default()).await;
    let made = group(&templates, WhenMade).unwrap();
    assert_eq!(made.count, 2);
    assert!(made.apply.is_none() && group(&templates, Updated).is_none());
    // A reader who may not manage an environment is given the number and no act on it.
    let seen = reach(&world, &viewer, org, "env.mounts", PageQuery::default()).await;
    let counted = group(&seen, Updated).unwrap();
    assert_eq!(counted.count, 1);
    assert_eq!(counted.visible.len() as i64 + counted.hidden, 1);
    assert!(counted.apply_targets.is_empty());
}
