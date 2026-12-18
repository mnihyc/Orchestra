//! A reviewed deletion: the plan counts every node and document it removes, says until when and by
//! whom it can be brought back, and the deletion that names it removes exactly that set or nothing.
//! The plan is one-use and the caller's own; a replaced child refuses it even when the totals are
//! the same. What ending a membership touches counts documents, those owned with others by kind.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]

mod places;
mod support;

use orch_api_contract::common::ErrorCode;
use orch_api_contract::documents::{NodeDocumentCreate, NodeDocumentCreateBody};
use orch_api_contract::nodes::NodeOrSystem;
use orch_api_contract::ownership::{
    DeletedResources, NodeDelete, NodeDeleteBody, NodeDeletePlan, NodeDeletePreview, NodeDeleted,
    OrgMemberHoldings,
};
use orch_api_core::testing::Reply;
use orch_types::Id;
use places::{Who, make_department, make_org, make_project, make_topic, person};
use support::World;

async fn preview(world: &World, by: &Who, node: Id) -> Reply<NodeDeletePlan> {
    let reply = world
        .app
        .call(NodeDeletePreview, &[&node])
        .token(&by.token)
        .send()
        .await;
    Reply {
        status: reply.status,
        headers: reply.headers,
        raw: reply.raw,
        body: reply.body.map(|body| {
            body.into_full()
                .expect("ordinary deletion previews keep the full plan")
        }),
    }
}

async fn delete(
    world: &World,
    by: &Who,
    node: Id,
    plan: Option<&NodeDeletePlan>,
) -> Reply<NodeDeleted> {
    world
        .app
        .call(NodeDelete, &[&node])
        .token(&by.token)
        .body(&NodeDeleteBody {
            preflight_id: plan.map(|plan| plan.preflight_id),
            expected_revision: plan.map(|plan| plan.revision),
            ..NodeDeleteBody::default()
        })
        .send()
        .await
}

async fn document(world: &World, by: &Who, node: Id, title: &str) {
    world
        .app
        .call(NodeDocumentCreate, &[&node])
        .token(&by.token)
        .body(&NodeDocumentCreateBody {
            title: title.to_owned(),
            blocks: None,
            markdown: Some(format!("# {title}")),
            access: None,
        })
        .send()
        .await
        .ok()
        .into_full()
        .unwrap();
}

#[tokio::test]
async fn a_plan_counts_documents_and_says_until_when_and_by_whom_and_its_deletion_removes_that() {
    let world = World::new().await;
    let boss = person(&world, "boss").await;
    let acme = make_org(&world, &boss, "Acme", "acme").await;
    let web = make_project(&world, &boss, acme.base.id, "Web").await;
    let login = make_topic(&world, &boss, web.base.id, "Login").await;
    make_topic(&world, &boss, web.base.id, "Signup").await;
    document(&world, &boss, web.base.id, "Plan").await;
    document(&world, &boss, login.base.id, "Notes").await;

    let plan = preview(&world, &boss, web.base.id).await.ok();
    assert_eq!(
        (
            plan.counts.orgs,
            plan.counts.projects,
            plan.counts.topics,
            plan.counts.threads,
            plan.counts.documents
        ),
        (0, 1, 2, 0, 2),
        "the project, its two topics and the documents beside it and below it"
    );
    assert_eq!(plan.node.id, web.base.id);
    assert!(
        plan.purge_at.get() > world.now(),
        "it can be brought back until a later day"
    );
    assert_eq!(plan.restore_by.permission, "org.manage");
    match &plan.restore_by.place {
        NodeOrSystem::Node(place) => assert_eq!(place.id, acme.base.id),
        NodeOrSystem::System(_) => panic!("a project is brought back by whoever manages its org"),
        NodeOrSystem::DocumentContainer(_) => {
            panic!("a project is brought back by whoever manages its org")
        }
    }
    let root = preview(&world, &boss, acme.base.id).await.ok();
    assert_eq!(
        root.restore_by.permission, "access.own",
        "a root org: one of its owners"
    );
    assert_eq!(root.counts.orgs, 1);

    assert_eq!(
        delete(&world, &boss, web.base.id, Some(&plan)).await.status,
        200
    );
    let gone = world
        .app
        .call(orch_api_contract::nodes::NodeGet, &[&web.base.id])
        .token(&boss.token)
        .send()
        .await;
    assert_eq!(gone.status, 404, "the reviewed set is deleted");
}

#[tokio::test]
async fn a_replaced_child_with_the_same_totals_refuses_the_plan_with_the_plan_as_it_now_is() {
    let world = World::new().await;
    let boss = person(&world, "boss").await;
    let acme = make_org(&world, &boss, "Acme", "acme").await;
    let web = make_project(&world, &boss, acme.base.id, "Web").await;
    let login = make_topic(&world, &boss, web.base.id, "Login").await;
    let plan = preview(&world, &boss, web.base.id).await.ok();
    assert_eq!(plan.counts.topics, 1);

    // One topic goes and another comes: the totals are what the plan showed, the set is not.
    assert_eq!(delete(&world, &boss, login.base.id, None).await.status, 200);
    make_topic(&world, &boss, web.base.id, "Signup").await;

    let stale = delete(&world, &boss, web.base.id, Some(&plan))
        .await
        .problem();
    assert_eq!(stale.code, ErrorCode::ConflictStaleRevision);
    let current: NodeDeletePlan = serde_json::from_value(stale.extra["current"].clone()).unwrap();
    assert_eq!(current.counts.topics, 1);
    assert_ne!(
        current.preflight_id, plan.preflight_id,
        "a fresh plan to confirm"
    );
    let still = world
        .app
        .call(orch_api_contract::nodes::NodeGet, &[&web.base.id])
        .token(&boss.token)
        .send()
        .await;
    assert_eq!(still.status, 200, "nothing was deleted");

    // The plan was used up by that refusal; the fresh one deletes.
    let used = delete(&world, &boss, web.base.id, Some(&plan))
        .await
        .problem();
    assert_eq!(used.code, ErrorCode::PreflightExpired);
    assert_eq!(
        delete(&world, &boss, web.base.id, Some(&current))
            .await
            .status,
        200
    );
}

#[tokio::test]
async fn a_plan_is_its_callers_own_and_of_its_node() {
    let world = World::new().await;
    let boss = person(&world, "boss").await;
    let eve = person(&world, "eve").await;
    let acme = make_org(&world, &boss, "Acme", "acme").await;
    let web = make_project(&world, &boss, acme.base.id, "Web").await;
    let api = make_project(&world, &boss, acme.base.id, "Api").await;
    let plan = preview(&world, &boss, web.base.id).await.ok();

    let elsewhere = delete(&world, &boss, api.base.id, Some(&plan))
        .await
        .problem();
    assert_eq!(
        elsewhere.code,
        ErrorCode::PreflightExpired,
        "a plan of another node"
    );
    let refused = preview(&world, &eve, web.base.id).await.problem();
    assert!(
        matches!(refused.code, ErrorCode::NotFound | ErrorCode::AuthzDenied),
        "eve may not delete the project, so she reads no plan of it: {refused:?}"
    );
    // The plan that was refused for another node is still boss's to confirm for its own.
    assert_eq!(
        delete(&world, &boss, web.base.id, Some(&plan)).await.status,
        200
    );
}

#[tokio::test]
async fn holdings_count_documents_and_what_is_owned_with_others_by_kind() {
    let world = World::new().await;
    let boss = person(&world, "boss").await;
    let acme = make_org(&world, &boss, "Acme", "acme").await;
    let web = make_project(&world, &boss, acme.base.id, "Web").await;
    document(&world, &boss, web.base.id, "Plan").await;
    let held = world
        .app
        .call(OrgMemberHoldings, &[&acme.base.id, &"me"])
        .token(&boss.token)
        .send()
        .await
        .ok()
        .into_full()
        .expect("ordinary holdings retains its full body");
    assert_eq!(held.nodes.documents, 1, "the document is hers alone");
    assert_eq!(held.shared_by_kind.documents, 0);
    assert_eq!(
        held.shared,
        held.shared_by_kind.orgs
            + held.shared_by_kind.projects
            + held.shared_by_kind.topics
            + held.shared_by_kind.threads
            + held.shared_by_kind.documents
            + held.shared_by_kind.resources,
        "the kinds add up to what is shared"
    );
}

/// A person's connector machine at home in `org`, revoked as `revoked` says, and a pool of models there: what an org
/// can have left in it when everything people made in it is gone.
async fn machine_and_pool(world: &World, by: &Who, org: Id, revoked: bool) -> (Id, Id) {
    use orch_api_contract::access::NewResourceAccess;
    use orch_api_contract::pools::{PoolCreate, PoolCreateBody};
    use orch_provider_contract::pools::{Definition, Kind, Policy};
    let machine = {
        let mut conn = world.conn().await;
        let machine = orch_db::queries::resources::access_fixtures::insert_persons_machine(
            &mut conn,
            by.id(),
            "laptop",
        )
        .await
        .unwrap();
        sqlx::query("UPDATE machines m SET home_id=n.id,org_id=n.org_id,status=CASE WHEN $3 THEN 'revoked' ELSE m.status END FROM nodes n WHERE m.id=$1 AND n.id=$2")
            .bind(machine)
            .bind(org)
            .bind(revoked)
            .execute(&mut *conn)
            .await
            .unwrap();
        machine
    };
    let pool = world
        .app
        .call(PoolCreate, &[])
        .token(&by.token)
        .body(&PoolCreateBody {
            home_id: org,
            name: "Team models".into(),
            description: String::new(),
            access: NewResourceAccess::OnlyMe,
            definition: Definition {
                kind: Kind::Model,
                enabled: true,
                policy: Some(Policy::Ordered),
                lend_members: false,
                members: vec![],
                config: serde_json::json!({}),
            },
        })
        .send()
        .await
        .ok()
        .id;
    (machine, pool)
}

#[tokio::test]
async fn an_org_with_only_a_machine_and_a_pool_left_at_home_in_it_is_deleted_like_any_place() {
    let world = World::new().await;
    let boss = person(&world, "boss").await;
    let acme = make_org(&world, &boss, "Acme", "acme").await;
    let (machine, pool) = machine_and_pool(&world, &boss, acme.base.id, true).await;

    // The review lists what is at home in it; the deletion that names it goes through.
    let plan = preview(&world, &boss, acme.base.id).await.ok();
    let deleted = delete(&world, &boss, acme.base.id, Some(&plan)).await;
    assert_eq!(deleted.status, 200, "{:?}", deleted.raw);
    let gone = world
        .app
        .call(orch_api_contract::nodes::NodeGet, &[&acme.base.id])
        .token(&boss.token)
        .send()
        .await;
    assert_eq!(gone.status, 404, "the org is deleted");

    // The machine stays its person's connection, as it was; the pool is switched off with its home.
    let (status, enabled): (String, bool) = sqlx::query_as(
        "SELECT m.status,(p.definition->>'enabled')::boolean FROM machines m,pools p WHERE m.id=$1 AND p.id=$2",
    )
    .bind(machine)
    .bind(pool)
    .fetch_one(&world.db.pool)
    .await
    .unwrap();
    assert_eq!(status, "revoked");
    assert!(!enabled, "a pool is switched off with its home");
}

#[tokio::test]
async fn a_live_machine_stays_connected_with_its_org_gone_and_a_nested_orgs_resources_go_to_its_parent()
 {
    let world = World::new().await;
    let boss = person(&world, "boss").await;
    let acme = make_org(&world, &boss, "Acme", "acme").await;
    let unit = make_department(&world, &boss, acme.base.id, "Unit", "unit").await;
    let (machine, pool) = machine_and_pool(&world, &boss, unit.base.id, false).await;
    let by_default = delete(&world, &boss, unit.base.id, None).await;
    assert_eq!(by_default.status, 200, "{:?}", by_default.raw);
    let (status, enabled): (String, bool) = sqlx::query_as(
        "SELECT m.status,(p.definition->>'enabled')::boolean FROM machines m,pools p WHERE m.id=$1 AND p.id=$2",
    )
    .bind(machine)
    .bind(pool)
    .fetch_one(&world.db.pool)
    .await
    .unwrap();
    assert_eq!(
        status, "active",
        "a live machine is not revoked by its home's ending"
    );
    assert!(!enabled);

    let team = make_department(&world, &boss, acme.base.id, "Team", "team").await;
    let (machine, pool) = machine_and_pool(&world, &boss, team.base.id, false).await;
    let handed = world
        .app
        .call(NodeDelete, &[&team.base.id])
        .token(&boss.token)
        .body(&NodeDeleteBody {
            resources: Some(DeletedResources::ToParent),
            ..NodeDeleteBody::default()
        })
        .send()
        .await;
    assert_eq!(handed.status, 200, "{:?}", handed.raw);
    let homes: (Id, Id) = sqlx::query_as(
        "SELECT m.home_id,p.home_id FROM machines m,pools p WHERE m.id=$1 AND p.id=$2",
    )
    .bind(machine)
    .bind(pool)
    .fetch_one(&world.db.pool)
    .await
    .unwrap();
    assert_eq!(
        homes,
        (acme.base.id, acme.base.id),
        "handed to the parent org"
    );
}
