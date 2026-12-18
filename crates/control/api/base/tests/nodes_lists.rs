//! The tree of an org, the topics of a project, what was shared by name, a place's Activity and its audit trail, over HTTP.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]

mod places;
mod reader_diagnostics;
mod support;

use crate::support::FullArchiveReply as _;
use orch_api_contract::common::{ErrorCode, PageQuery};
use orch_api_contract::nodes::{
    ActivityKind, ArchivedFilter, HierarchySort, NewNodeAccess, Node, NodeActivityList,
    NodeActivityListQuery, NodeAuditList, NodeAuditListQuery, NodeUpdate, NodeUpdateBody,
    OrgTreeGet, OrgTreeGetQuery, ProjectCreate, ProjectCreateBody, SharedList, SharedListItem,
    TREE_SYNC_MAX_CHANGES, TopicList, TopicListQuery, TopicSort, TopicStatus, TopicStatusFilter,
    TopicUpdate, TopicUpdateBody,
};
use orch_db::queries::access::testing as access_rows;
use orch_db::queries::hierarchy;
use orch_types::{Id, new_id};
use places::{Who, join, make_org, make_project, make_topic, person};
use support::{Statements, World};

/// An org of `boss` with a viewer `dan` and a project with two topics.
struct Tree {
    boss: Who,
    dan: Who,
    acme: Id,
    web: Id,
    topics: Vec<Id>,
}

async fn tree(world: &World) -> Tree {
    let boss = person(world, "boss").await;
    let dan = person(world, "dan").await;
    let acme = make_org(world, &boss, "Acme", "acme").await;
    join(world, acme.base.id, acme.base.id, &dan, "viewer", &boss).await;
    let web = make_project(world, &boss, acme.base.id, "Web").await;
    let mut topics = Vec::new();
    for name in ["Login", "Billing"] {
        topics.push(make_topic(world, &boss, web.base.id, name).await.base.id);
    }
    Tree {
        boss,
        dan,
        acme: acme.base.id,
        web: web.base.id,
        topics,
    }
}

#[tokio::test]
async fn a_branch_read_brings_the_first_pages_of_its_open_places_as_their_own_reads_answer() {
    let world = World::new().await;
    let t = tree(&world).await;
    let read = |query: OrgTreeGetQuery| {
        world
            .app
            .call(OrgTreeGet, &[&t.acme])
            .token(&t.dan.token)
            .query(&query)
            .send()
    };
    let ids = |page: &orch_api_contract::nodes::OrgTreeGetReply| {
        page.readable().iter().map(|row| row.id).collect::<Vec<_>>()
    };
    let other = make_org(&world, &t.boss, "Elsewhere", "elsewhere").await;
    let outside = make_project(&world, &t.boss, other.base.id, "Outside").await;
    // Web is named twice and counts once; a place of another org is left out.
    let together = read(OrgTreeGetQuery {
        parent_id: Some(t.acme),
        open: Some(format!(
            "{},{}, {},{}",
            t.web, t.topics[0], t.web, outside.base.id
        )),
        ..Default::default()
    })
    .await
    .ok();
    let alone = |parent: Id| {
        read(OrgTreeGetQuery {
            parent_id: Some(parent),
            ..Default::default()
        })
    };
    let root = alone(t.acme).await.ok();
    let web = alone(t.web).await.ok();
    let topic = alone(t.topics[0]).await.ok();
    assert_eq!(ids(&together), ids(&root));
    assert_eq!(
        together
            .open
            .iter()
            .map(|page| page.parent_id)
            .collect::<Vec<_>>(),
        vec![t.web, t.topics[0]]
    );
    for (open, own) in together.open.iter().zip([&web, &topic]) {
        assert_eq!(ids(&open.page), ids(own));
        assert_eq!(open.page.page_size, own.page_size);
        assert_eq!(open.page.next_cursor.is_some(), own.next_cursor.is_some());
        assert!(open.page.open.is_empty());
        assert!(
            open.page.feed.is_some(),
            "each page keeps its own live window"
        );
    }
    assert_eq!(ids(&together.open[0].page).len(), 2);
    // Only a branch's first page takes open places.
    for refused in [
        OrgTreeGetQuery {
            open: Some(t.web.to_string()),
            ..Default::default()
        },
        OrgTreeGetQuery {
            parent_id: Some(t.acme),
            since: Some(together.seq),
            open: Some(t.web.to_string()),
            ..Default::default()
        },
        OrgTreeGetQuery {
            parent_id: Some(t.acme),
            open: Some("not-an-id".into()),
            ..Default::default()
        },
    ] {
        assert_eq!(
            read(refused).await.problem().code,
            ErrorCode::RequestInvalid
        );
    }
}

#[tokio::test]
async fn a_small_trees_first_visit_brings_the_pages_of_the_kinds_it_opens_with_the_roots_first_page()
 {
    let world = World::new().await;
    let t = tree(&world).await;
    let read = |query: OrgTreeGetQuery| {
        world
            .app
            .call(OrgTreeGet, &[&t.acme])
            .token(&t.dan.token)
            .query(&query)
            .send()
    };
    let first = |kinds: &str| OrgTreeGetQuery {
        parent_id: Some(t.acme),
        open_kinds: Some(kinds.into()),
        ..Default::default()
    };
    let opened = |reply: &orch_api_contract::nodes::OrgTreeGetReply| {
        reply
            .open
            .iter()
            .map(|page| page.parent_id)
            .collect::<Vec<_>>()
    };
    // Orgs and projects open on a first visit: Web's page comes, with its two topics; topics are not opened.
    let projects = read(first("org,project")).await.ok();
    let opened_ids = opened(&projects);
    assert!(opened_ids.contains(&t.web));
    assert!(!opened_ids.iter().any(|id| t.topics.contains(id)));
    // Each page holds the children of its own place.
    for page in &projects.open {
        assert!(
            page.page
                .readable()
                .iter()
                .all(|row| row.parent_id == Some(page.parent_id))
        );
    }
    let web = projects
        .open
        .iter()
        .find(|page| page.parent_id == t.web)
        .unwrap();
    assert_eq!(web.page.readable().len(), 2);
    // Each kind found below is opened in turn, level by level: Web, then both of its topics.
    let deeper = opened(&read(first("project,topic")).await.ok());
    for id in [t.web, t.topics[0], t.topics[1]] {
        assert!(deeper.contains(&id), "{id} is opened");
    }
    assert!(
        deeper.iter().position(|id| *id == t.web) < deeper.iter().position(|id| *id == t.topics[0]),
        "a place is opened after the place it stands in"
    );
    // Only the root's own first page takes kinds.
    for refused in [
        OrgTreeGetQuery {
            parent_id: Some(t.web),
            open_kinds: Some("project".into()),
            ..Default::default()
        },
        OrgTreeGetQuery {
            parent_id: Some(t.acme),
            open_kinds: Some("galaxy".into()),
            ..Default::default()
        },
    ] {
        assert_eq!(
            read(refused).await.problem().code,
            ErrorCode::RequestInvalid
        );
    }
}

/// How many times a statement that has `words` in it ran.
fn ran(work: &support::QueryMeasurements, words: &str) -> usize {
    work.statements
        .iter()
        .filter(|(sql, _)| sql.contains(words))
        .map(|(_, reads)| reads.statements)
        .sum()
}

#[tokio::test]
async fn the_pages_a_first_visit_opens_beside_the_roots_ask_for_the_org_and_the_order_once_between_them()
 {
    let world = World::new().await;
    let t = tree(&world).await;
    let read = |opens: Option<&str>| {
        let query = OrgTreeGetQuery {
            parent_id: Some(t.acme),
            sort: Some(HierarchySort::Navigation),
            open_kinds: opens.map(Into::into),
            ..Default::default()
        };
        let call = world
            .app
            .call(OrgTreeGet, &[&t.acme])
            .token(&t.dan.token)
            .query(&query)
            .send();
        Statements::queries(call)
    };
    let (alone, one_page) = read(None).await;
    assert!(alone.ok().open.is_empty());
    let (together, pages) = read(Some("org,project")).await;
    let together = together.ok();
    assert!(
        together.open.iter().any(|page| page.parent_id == t.web),
        "Web's page comes with the root's"
    );
    // What each page asks first about the tree is asked once for the request, not once for each page it carries.
    for (what, words) in [
        ("the org the read is of", "FROM orgs WHERE node_id = $1"),
        (
            "the order the sidebar chose",
            "FROM user_state WHERE user_id=$1 AND key=$2",
        ),
        ("how far the tree has changed", "SELECT tree_seq FROM orgs"),
    ] {
        assert_eq!(
            ran(&pages, words),
            ran(&one_page, words),
            "{what} was read {} times for the root's page and {} for its pages together: {words}",
            ran(&one_page, words),
            ran(&pages, words)
        );
    }
}

#[tokio::test]
async fn a_hierarchy_branch_pages_its_children_without_loading_other_branches() {
    let world = World::new().await;
    let t = tree(&world).await;
    let query: OrgTreeGetQuery =
        serde_json::from_value(serde_json::json!({"parent_id":t.web,"limit":1})).unwrap();
    let first = world
        .app
        .call(OrgTreeGet, &[&t.acme])
        .token(&t.boss.token)
        .query(&query)
        .send()
        .await
        .ok();
    assert_eq!(first.readable().len(), 1);
    assert_eq!(first.readable()[0].parent_id, Some(t.web));
    let cursor = first
        .next_cursor
        .clone()
        .expect("the other child has a continuation");
    let second_query: OrgTreeGetQuery =
        serde_json::from_value(serde_json::json!({"parent_id":t.web,"limit":1,"cursor":cursor}))
            .unwrap();
    let second = world
        .app
        .call(OrgTreeGet, &[&t.acme])
        .token(&t.boss.token)
        .query(&second_query)
        .send()
        .await
        .ok();
    assert_eq!(second.seq, first.seq);
    assert_eq!(second.readable().len(), 1);
    assert_ne!(first.readable()[0].id, second.readable()[0].id);
    assert_eq!(second.readable()[0].parent_id, Some(t.web));
    assert!(second.complete);
    let wrong: OrgTreeGetQuery =
        serde_json::from_value(serde_json::json!({"parent_id":t.acme,"cursor":first.next_cursor}))
            .unwrap();
    assert_eq!(
        world
            .app
            .call(OrgTreeGet, &[&t.acme])
            .token(&t.boss.token)
            .query(&wrong)
            .send()
            .await
            .problem()
            .code,
        ErrorCode::RequestInvalid
    );
}

#[tokio::test]
async fn a_tree_page_size_can_exceed_the_shipped_delta_threshold() {
    let world = World::new().await;
    let t = tree(&world).await;
    let query = OrgTreeGetQuery {
        limit: Some(u32::try_from(TREE_SYNC_MAX_CHANGES + 1).unwrap()),
        ..Default::default()
    };
    let reply = world
        .app
        .call(OrgTreeGet, &[&t.acme])
        .token(&t.boss.token)
        .query(&query)
        .send()
        .await
        .ok();
    assert!(reply.complete);
    assert_eq!(reply.readable().len(), 5);
}

#[tokio::test]
async fn a_tree_holds_every_node_the_caller_may_view_with_its_marks() {
    let world = World::new().await;
    let t = tree(&world).await;
    let reply = world
        .app
        .call(OrgTreeGet, &[&t.acme])
        .token(&t.boss.token)
        .query(&OrgTreeGetQuery::default())
        .send()
        .await
        .ok();
    assert!(reply.complete);
    assert_eq!(reply.since, None);
    assert!(reply.seq >= 1);
    // The org, General, Web and its two topics.
    assert_eq!(reply.readable().len(), 5);
    let login = reply
        .readable()
        .into_iter()
        .find(|n| n.id == t.topics[0])
        .unwrap();
    assert_eq!(login.name, "Login");
    assert_eq!(login.parent_id, Some(t.web));
    assert_eq!(login.topic.as_ref().unwrap().status, TopicStatus::Open);
    assert!(login.topic.as_ref().unwrap().tag_ids.is_empty());
    assert!(!login.chat.id.is_nil());
    assert!(!login.deleted && !login.archived && !login.restricted);
    assert!(login.tree_seq > 0);
}

#[tokio::test]
async fn a_full_tree_pages_past_the_delta_bound_and_keeps_its_initial_sequence() {
    let world = World::new().await;
    let t = tree(&world).await;
    let count = TREE_SYNC_MAX_CHANGES + 2;
    {
        let mut conn = world.conn().await;
        sqlx::query("INSERT INTO nodes (id,kind,parent_id,org_id,path,name,owner_id,created_by,created_at,updated_at)
            SELECT id,'project',$1,$1,ARRAY[$1,id]::uuid[],'Project ' || number,$2,$2,$4,$4
            FROM (SELECT ('ffffffff-ffff-7fff-8fff-' || lpad(to_hex(number),12,'0'))::uuid id,number
                  FROM generate_series(1,$3::bigint) number) made")
            .bind(t.acme).bind(t.boss.id()).bind(count).bind(world.now())
            .execute(&mut *conn).await.unwrap();
        // A function called a whole tree cannot silently apply its delta limit.
        assert_eq!(
            hierarchy::tree(&mut conn, t.acme, None, 1)
                .await
                .unwrap()
                .len(),
            usize::try_from(count + 5).unwrap()
        );
    }
    let first = world
        .app
        .call(OrgTreeGet, &[&t.acme])
        .token(&t.dan.token)
        .query(&OrgTreeGetQuery::default())
        .send()
        .await
        .ok();
    assert!(!first.complete);
    assert_eq!(
        first.nodes.len(),
        usize::try_from(TREE_SYNC_MAX_CHANGES).unwrap()
    );
    let seq = first.seq;
    // A change between pages must not advance the full-load watermark past
    // a row in an already delivered page. The live feed repairs from `seq`.
    let changed_seq = {
        let mut conn = world.conn().await;
        hierarchy::stamp(&mut conn, t.web).await.unwrap();
        hierarchy::tree_seq(&mut conn, t.acme).await.unwrap()
    };
    assert!(changed_seq > seq);
    let mut ids: std::collections::HashSet<_> =
        first.readable().iter().map(|node| node.id).collect();
    let mut cursor = first.next_cursor;
    while let Some(next) = cursor {
        let page = world
            .app
            .call(OrgTreeGet, &[&t.acme])
            .token(&t.dan.token)
            .query(&OrgTreeGetQuery {
                cursor: Some(next),
                ..Default::default()
            })
            .send()
            .await
            .ok();
        assert_eq!(page.seq, seq);
        assert_eq!(page.complete, page.next_cursor.is_none());
        for node in page.readable() {
            assert!(ids.insert(node.id), "pages never repeat an id");
        }
        cursor = page.next_cursor;
    }
    assert_eq!(ids.len(), usize::try_from(count + 5).unwrap());
    let newest: Id = format!("ffffffff-ffff-7fff-8fff-{:012x}", count)
        .parse()
        .unwrap();
    assert!(
        ids.contains(&newest),
        "the old oldest-first cap lost this last node"
    );
    let delta = world
        .app
        .call(OrgTreeGet, &[&t.acme])
        .token(&t.dan.token)
        .query(&OrgTreeGetQuery {
            parent_id: None,
            since: Some(seq),
            ..Default::default()
        })
        .send()
        .await
        .ok();
    assert!(delta.readable().iter().any(|node| node.id == t.web));
}

#[tokio::test]
async fn a_tree_page_is_filled_with_shared_places_without_publishing_private_progress() {
    let world = World::new().await;
    let t = tree(&world).await;
    let eve = person(&world, "eve").await;
    {
        let mut conn = world.conn().await;
        access_rows::add_entry(
            &mut conn,
            &orch_db::queries::access::PageKey::new("node", t.topics[1], "live"),
            "any",
            "topic.view",
            ("user", Some(eve.id()), None),
            None,
            world.now(),
        )
        .await
        .unwrap();
    }
    let page = world
        .app
        .call(OrgTreeGet, &[&t.acme])
        .token(&eve.token)
        .query(&OrgTreeGetQuery {
            limit: Some(1),
            ..Default::default()
        })
        .send()
        .await
        .ok();
    assert_eq!(
        page.readable()
            .iter()
            .map(|node| node.id)
            .collect::<Vec<_>>(),
        vec![t.topics[1]]
    );
    assert_eq!(page.nodes.len(), 1);
    assert!(page.complete);
    assert!(
        page.next_cursor.is_none(),
        "unreadable candidates do not publish progress"
    );
}

#[tokio::test]
async fn a_tree_leaves_out_what_the_caller_may_not_view_and_marks_what_is_private() {
    let world = World::new().await;
    let t = tree(&world).await;
    let secret = world
        .app
        .call(ProjectCreate, &[&t.acme])
        .token(&t.boss.token)
        .body(&ProjectCreateBody {
            name: "Secret".to_owned(),
            description: None,
            access: Some(NewNodeAccess::Private),
        })
        .send()
        .await
        .ok()
        .into_full()
        .expect("this control expects the ordinary full project response");
    let call = |who: &Who| {
        world
            .app
            .call(OrgTreeGet, &[&t.acme])
            .token(&who.token)
            .query(&OrgTreeGetQuery::default())
            .send()
    };
    let boss_sees = call(&t.boss).await.ok();
    let mine = boss_sees
        .readable()
        .into_iter()
        .find(|n| n.id == secret.base.id)
        .unwrap();
    assert!(mine.restricted);
    let dan_sees = call(&t.dan).await.ok();
    assert!(
        dan_sees
            .readable()
            .into_iter()
            .all(|n| n.id != secret.base.id)
    );
    assert!(dan_sees.hidden().is_empty(), "dan administers nothing here");
    assert_eq!(dan_sees.nodes.len(), 5);
    let eve = person(&world, "eve").await;
    let nothing = call(&eve).await.ok();
    assert!(nothing.nodes.is_empty(), "a stranger sees no node of it");
}

#[tokio::test]
async fn a_tree_since_a_sequence_holds_what_changed_and_marks_what_is_gone_from_view() {
    let world = World::new().await;
    let t = tree(&world).await;
    let first = world
        .app
        .call(OrgTreeGet, &[&t.acme])
        .token(&t.dan.token)
        .query(&OrgTreeGetQuery::default())
        .send()
        .await
        .ok();
    // One topic is renamed; the project is cut loose from the viewers.
    let login = match places::read(&world, &t.boss, t.topics[0]).await {
        Node::Topic(topic) => topic,
        _ => panic!("a topic stays one"),
    };
    world
        .app
        .call(NodeUpdate, &[&t.topics[0]])
        .token(&t.boss.token)
        .body(&NodeUpdateBody {
            readme_document_id: None,
            color: None,
            custom_color: None,
            name: Some("Sign in".to_owned()),
            description: None,
            expected_revision: login.base.revision,
        })
        .send()
        .await
        .ok();
    let since = world
        .app
        .call(OrgTreeGet, &[&t.acme])
        .token(&t.dan.token)
        .query(&OrgTreeGetQuery {
            parent_id: None,
            since: Some(first.seq),
            ..OrgTreeGetQuery::default()
        })
        .send()
        .await
        .ok();
    assert!(since.complete);
    assert_eq!(since.since, Some(first.seq));
    assert_eq!(since.nodes.len(), 1);
    assert_eq!(since.readable()[0].name, "Sign in");
    assert!(since.seq > first.seq);

    // Cutting the project's View row loose: dan no longer sees it, and the
    // view learns that, without a name.
    let mut conn = world.conn().await;
    sqlx::query(
        "INSERT INTO permission_rows (object_kind, object_id, page, profile, permission, inherit)
         VALUES ('node', $1, 'live', 'any', 'project.view', false)",
    )
    .bind(t.web)
    .execute(&mut *conn)
    .await
    .unwrap();
    hierarchy::stamp(&mut conn, t.web).await.unwrap();
    drop(conn);
    let after = world
        .app
        .call(OrgTreeGet, &[&t.acme])
        .token(&t.dan.token)
        .query(&OrgTreeGetQuery {
            parent_id: None,
            since: Some(since.seq),
            ..OrgTreeGetQuery::default()
        })
        .send()
        .await
        .ok();
    let gone = after
        .readable()
        .into_iter()
        .find(|n| n.id == t.web)
        .unwrap();
    assert!(gone.deleted);
    assert_eq!(
        gone.name, "",
        "a node that is not theirs to see is not named"
    );
}

#[tokio::test]
async fn a_tree_costs_the_same_statements_for_a_few_nodes_and_for_many() {
    let world = World::new().await;
    let t = tree(&world).await;
    async fn measure(world: &World, who: &Who, org: Id) -> (usize, usize) {
        let call = world
            .app
            .call(OrgTreeGet, &[&org])
            .token(&who.token)
            .query(&OrgTreeGetQuery::default());
        let before = Statements::now();
        let reply = call.send().await.ok();
        (Statements::now() - before, reply.nodes.len())
    }
    let (few, few_count) = measure(&world, &t.dan, t.acme).await;
    for index in 0..10 {
        let project = make_project(&world, &t.boss, t.acme, &format!("P{index}")).await;
        make_topic(&world, &t.boss, project.base.id, "T").await;
    }
    let (many, many_count) = measure(&world, &t.dan, t.acme).await;
    assert_eq!((few_count, many_count), (5, 25));
    assert_eq!(few, many, "{few} statements for 5 nodes, {many} for 25");
}

#[tokio::test]
async fn a_tree_is_asked_of_a_root_org_and_of_nothing_else() {
    let world = World::new().await;
    let t = tree(&world).await;
    for id in [t.web, new_id()] {
        let refused = world
            .app
            .call(OrgTreeGet, &[&id])
            .token(&t.boss.token)
            .query(&OrgTreeGetQuery::default())
            .send()
            .await
            .problem();
        assert_eq!(refused.code, ErrorCode::NotFound);
    }
}

async fn topics(world: &World, who: &Who, project: Id, query: &TopicListQuery) -> Vec<String> {
    world
        .app
        .call(TopicList, &[&project])
        .token(&who.token)
        .query(query)
        .send()
        .await
        .ok()
        .items
        .into_iter()
        .filter_map(orch_api_contract::common::Listed::into_visible)
        .map(|topic| topic.base.name)
        .collect()
}

#[tokio::test]
async fn the_open_topics_of_a_project_are_listed_and_done_ones_when_asked() {
    let world = World::new().await;
    let t = tree(&world).await;
    world
        .app
        .call(TopicUpdate, &[&t.topics[1]])
        .token(&t.boss.token)
        .body(&TopicUpdateBody {
            status: Some(TopicStatus::Done),
            tag_ids: None,
            expected_revision: None,
        })
        .send()
        .await
        .ok();
    let open = topics(&world, &t.boss, t.web, &TopicListQuery::default()).await;
    assert_eq!(open, vec!["Login".to_owned()]);
    let done = TopicListQuery {
        status: Some(TopicStatusFilter::Done),
        ..TopicListQuery::default()
    };
    assert_eq!(
        topics(&world, &t.boss, t.web, &done).await,
        vec!["Billing".to_owned()]
    );
    let all = TopicListQuery {
        status: Some(TopicStatusFilter::All),
        sort: Some(TopicSort::Name),
        ..TopicListQuery::default()
    };
    assert_eq!(
        topics(&world, &t.dan, t.web, &all).await,
        vec!["Billing".to_owned(), "Login".to_owned()],
        "by name"
    );
    let created = TopicListQuery {
        status: Some(TopicStatusFilter::All),
        sort: Some(TopicSort::Created),
        ..TopicListQuery::default()
    };
    assert_eq!(
        topics(&world, &t.dan, t.web, &created).await,
        vec!["Billing".to_owned(), "Login".to_owned()],
        "the latest made first"
    );
    let found = TopicListQuery {
        status: Some(TopicStatusFilter::All),
        q: Some("LOG".to_owned()),
        ..TopicListQuery::default()
    };
    assert_eq!(
        topics(&world, &t.dan, t.web, &found).await,
        vec!["Login".to_owned()]
    );
}

#[tokio::test]
async fn topics_are_paged_in_every_order_without_losing_or_repeating_one() {
    let world = World::new().await;
    let t = tree(&world).await;
    for name in ["Alpha", "Delta", "Charlie", "Bravo", "Echo"] {
        make_topic(&world, &t.boss, t.web, name).await;
    }
    for sort in [TopicSort::Activity, TopicSort::Created, TopicSort::Name] {
        let mut seen: Vec<String> = Vec::new();
        let mut cursor = None;
        loop {
            let page = world
                .app
                .call(TopicList, &[&t.web])
                .token(&t.dan.token)
                .query(&TopicListQuery {
                    status: Some(TopicStatusFilter::All),
                    sort: Some(sort),
                    limit: Some(3),
                    cursor: cursor.clone(),
                    ..TopicListQuery::default()
                })
                .send()
                .await
                .ok();
            seen.extend(
                page.items
                    .iter()
                    .filter_map(orch_api_contract::common::Listed::as_visible)
                    .map(|topic| topic.base.name.clone()),
            );
            cursor = page.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        let mut sorted = seen.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(seen.len(), 7, "{sort:?}: {seen:?}");
        assert_eq!(sorted.len(), 7, "{sort:?} repeats one: {seen:?}");
        if sort == TopicSort::Name {
            assert_eq!(seen[0], "Alpha");
            assert_eq!(seen[6], "Login");
        }
    }
}

#[tokio::test]
async fn topics_that_carry_every_tag_asked_for_are_listed_and_tags_come_from_the_project_or_above()
{
    let world = World::new().await;
    let t = tree(&world).await;
    let (urgent, mobile, elsewhere) = (new_id(), new_id(), new_id());
    {
        let mut conn = world.conn().await;
        let at = world.now();
        hierarchy::create_tag(&mut conn, urgent, t.acme, "urgent", 1, at)
            .await
            .unwrap();
        hierarchy::create_tag(&mut conn, mobile, t.web, "mobile", 2, at)
            .await
            .unwrap();
        let other = make_project(&world, &t.boss, t.acme, "Other").await;
        hierarchy::create_tag(&mut conn, elsewhere, other.base.id, "elsewhere", 3, at)
            .await
            .unwrap();
    }
    let set = |topic: Id, tags: Vec<Id>| {
        world
            .app
            .call(TopicUpdate, &[&topic])
            .token(&t.boss.token)
            .body(&TopicUpdateBody {
                status: None,
                tag_ids: Some(tags),
                expected_revision: None,
            })
            .send()
    };
    let both = set(t.topics[0], vec![urgent, mobile]).await.ok();
    assert_eq!(both.base.tags.len(), 2);
    assert_eq!(
        both.base.tags_source,
        orch_api_contract::nodes::FieldSource::User
    );
    assert_eq!(both.base.tags[0].node.name.as_deref(), Some("Acme"));
    set(t.topics[1], vec![urgent]).await.ok();
    // The binder cannot read a repeated parameter (`tag_id=a&tag_id=b`), so the
    // filter is looked at where it is made.
    let carrying = |tags: Vec<Id>| {
        let world = &world;
        let project = t.web;
        async move {
            let mut conn = world.conn().await;
            let mut found = hierarchy::topics_of(
                &mut conn,
                &hierarchy::TopicQuery {
                    project,
                    status: None,
                    tags: &tags,
                    attention: None,
                    with_folders: false,
                    text: None,
                    archived: hierarchy::ArchivedMode::Exclude,
                    order: hierarchy::TopicOrder::Name,
                    after: None,
                    limit: 10,
                },
            )
            .await
            .unwrap()
            .into_iter()
            .map(|(id, _)| id)
            .collect::<Vec<_>>();
            found.sort();
            found
        }
    };
    let mut both_topics = vec![t.topics[0], t.topics[1]];
    both_topics.sort();
    assert_eq!(carrying(vec![urgent, mobile]).await, vec![t.topics[0]]);
    assert_eq!(carrying(vec![urgent]).await, both_topics);
    assert_eq!(carrying(vec![]).await, both_topics);
    // A tag of another project is none of this topic's.
    let refused = set(t.topics[0], vec![elsewhere]).await.problem();
    assert_eq!(refused.code, ErrorCode::RequestInvalid);
    assert_eq!(refused.extra["errors"][0]["path"], "tag_ids[0]");
    // And no topic carries more than the setting allows (5 as shipped).
    let mut many = Vec::new();
    let mut conn = world.conn().await;
    for index in 0..6 {
        let id = new_id();
        hierarchy::create_tag(&mut conn, id, t.web, &format!("t{index}"), 0, world.now())
            .await
            .unwrap();
        many.push(id);
    }
    drop(conn);
    let refused = set(t.topics[0], many).await.problem();
    assert_eq!(refused.code, ErrorCode::RequestInvalid);
    assert_eq!(refused.extra["errors"][0]["path"], "tag_ids");
}

#[tokio::test]
async fn a_topic_marked_done_and_reopened_leaves_a_line_each_time_and_nothing_when_it_was_so() {
    let world = World::new().await;
    let t = tree(&world).await;
    let change = |status| {
        world
            .app
            .call(TopicUpdate, &[&t.topics[0]])
            .token(&t.boss.token)
            .body(&TopicUpdateBody {
                status: Some(status),
                tag_ids: None,
                expected_revision: None,
            })
            .send()
    };
    let done = change(TopicStatus::Done).await.ok();
    assert_eq!(done.status, TopicStatus::Done);
    assert!(done.done_at.is_some());
    change(TopicStatus::Done).await.ok();
    let open = change(TopicStatus::Open).await.ok();
    assert_eq!(open.status, TopicStatus::Open);
    assert!(open.done_at.is_none());
    let lines = world
        .audit()
        .await
        .into_iter()
        .filter(|action| action == "topic.status_changed")
        .count();
    assert_eq!(lines, 2);
    // A viewer may not change it.
    let refused = world
        .app
        .call(TopicUpdate, &[&t.topics[0]])
        .token(&t.dan.token)
        .body(&TopicUpdateBody {
            status: Some(TopicStatus::Done),
            tag_ids: None,
            expected_revision: None,
        })
        .send()
        .await
        .problem();
    assert_eq!(refused.extra["required"], "topic.interact");
}

#[tokio::test]
async fn archived_topics_are_listed_only_when_asked() {
    let world = World::new().await;
    let t = tree(&world).await;
    world
        .app
        .call(orch_api_contract::nodes::NodeArchive, &[&t.topics[0]])
        .token(&t.boss.token)
        .body(&places::archive_body(&world, &t.boss.token, t.topics[0], true).await)
        .send()
        .await
        .full_archive()
        .ok();
    async fn listed(world: &World, who: &Who, project: Id, filter: ArchivedFilter) -> Vec<String> {
        let query = TopicListQuery {
            archived: Some(filter),
            ..TopicListQuery::default()
        };
        topics(world, who, project, &query).await
    }
    assert_eq!(
        listed(&world, &t.boss, t.web, ArchivedFilter::Exclude).await,
        vec!["Billing".to_owned()]
    );
    assert_eq!(
        listed(&world, &t.boss, t.web, ArchivedFilter::Only).await,
        vec!["Login".to_owned()]
    );
    assert_eq!(
        listed(&world, &t.boss, t.web, ArchivedFilter::Include)
            .await
            .len(),
        2
    );
}

#[tokio::test]
async fn a_list_of_topics_costs_the_same_statements_for_two_and_for_many() {
    let world = World::new().await;
    let t = tree(&world).await;
    async fn measure(world: &World, who: &Who, project: Id) -> (usize, usize) {
        let call = world
            .app
            .call(TopicList, &[&project])
            .token(&who.token)
            .query(&TopicListQuery {
                limit: Some(100),
                ..TopicListQuery::default()
            });
        let before = Statements::now();
        let (reply, evidence) = reader_diagnostics::trace("topic_list_cost", call.send()).await;
        let count = Statements::now() - before;
        eprintln!(
            "topic_list_cost {}",
            serde_json::json!({"thread_statements":count,"scoped":evidence})
        );
        (count, reply.ok().items.len())
    }
    async fn cold(world: &World, who: &Who, org: Id) {
        sqlx::query("DELETE FROM org_user_activity WHERE org_id=$1 AND user_id=$2")
            .bind(org)
            .bind(who.id())
            .execute(&world.db.pool)
            .await
            .unwrap();
    }
    // Include the first Last seen publication, then its coalesced repeat, at both sizes.
    // These fixture resets are outside the measured requests; no initial cost is discarded.
    cold(&world, &t.dan, t.acme).await;
    let (few, few_count) = measure(&world, &t.dan, t.web).await;
    let (few_warm, few_warm_count) = measure(&world, &t.dan, t.web).await;
    for index in 0..15 {
        make_topic(&world, &t.boss, t.web, &format!("T{index}")).await;
    }
    cold(&world, &t.dan, t.acme).await;
    let (many, many_count) = measure(&world, &t.dan, t.web).await;
    let (many_warm, many_warm_count) = measure(&world, &t.dan, t.web).await;
    assert_eq!((few_count, many_count), (2, 17));
    assert_eq!((few_warm_count, many_warm_count), (2, 17));
    assert_eq!(few, many, "{few} statements for 2 topics, {many} for 17");
    assert_eq!(
        few_warm, many_warm,
        "coalesced requests cost the same at both sizes"
    );
    assert_eq!(
        few,
        few_warm + 1,
        "the cold request publishes Last seen once"
    );
    assert_eq!(
        many,
        many_warm + 1,
        "more topics add no extra Last seen publication"
    );
}

#[tokio::test]
async fn what_somebody_was_named_on_is_listed_apart_when_its_parent_is_not_theirs_to_view() {
    let world = World::new().await;
    let t = tree(&world).await;
    let eve = person(&world, "eve").await;
    {
        let mut conn = world.conn().await;
        // Eve is named in person on the Login topic's View row, in a tree she
        // is no member of, and Dan (a member) is named there too.
        for who in [&eve, &t.dan] {
            access_rows::add_entry(
                &mut conn,
                &orch_db::queries::access::PageKey::new("node", t.topics[0], "live"),
                "any",
                "topic.view",
                ("user", Some(who.id()), None),
                None,
                world.now(),
            )
            .await
            .unwrap();
        }
    }
    let shared = world
        .app
        .call(SharedList, &[])
        .token(&eve.token)
        .send()
        .await
        .ok();
    assert_eq!(shared.items.len(), 1);
    assert!(!shared.partial);
    let SharedListItem::Node(node) = &shared.items[0] else {
        panic!("a hierarchy node was named");
    };
    let Node::Topic(topic) = node.as_ref() else {
        panic!("a topic was named");
    };
    assert_eq!(
        serde_json::to_value(&shared.items[0]).unwrap(),
        serde_json::to_value(node.as_ref()).unwrap(),
        "the additive shared union never wraps or changes the legacy Node JSON"
    );
    assert_eq!(topic.base.id, t.topics[0]);
    assert!(
        topic.base.path.iter().any(|each| each.redacted),
        "the nodes above are shown as references without a name"
    );
    let none = world
        .app
        .call(SharedList, &[])
        .token(&t.dan.token)
        .send()
        .await
        .ok();
    assert!(
        none.items.is_empty(),
        "a member sees the parent, so it is not shared"
    );
}

#[tokio::test]
async fn shared_places_keep_the_newest_and_page_past_the_old_five_hundred_cap() {
    let world = World::new().await;
    let t = tree(&world).await;
    let eve = person(&world, "eve").await;
    const COUNT: i64 = 501; // One beyond the old silent bound.
    {
        let mut conn = world.conn().await;
        sqlx::query("INSERT INTO nodes (id,kind,parent_id,org_id,path,name,owner_id,created_by,created_at,updated_at)
            SELECT id,'topic',$1,$2,ARRAY[$2,$1,id]::uuid[],'Share ' || number,$3,$3,
                   $5::timestamptz - interval '1 day' + number * interval '1 second',$5
            FROM (SELECT ('ffffffff-ffff-7ffe-8fff-' || lpad(to_hex(number),12,'0'))::uuid id,number
                  FROM generate_series(1,$4::bigint) number) made")
            .bind(t.web).bind(t.acme).bind(t.boss.id()).bind(COUNT).bind(world.now())
            .execute(&mut *conn).await.unwrap();
        sqlx::query("INSERT INTO topics (node_id) SELECT id FROM nodes WHERE parent_id=$1 AND name LIKE 'Share %'")
            .bind(t.web).execute(&mut *conn).await.unwrap();
        sqlx::query("INSERT INTO permission_entries (id,object_kind,object_id,page,profile,permission,holder_kind,holder_id,created_by,created_at)
            SELECT gen_random_uuid(),'node',id,'live','any','topic.view','user',$2,$3,$4
            FROM nodes WHERE parent_id=$1 AND name LIKE 'Share %'")
            .bind(t.web).bind(eve.id()).bind(t.boss.id()).bind(world.now())
            .execute(&mut *conn).await.unwrap();
    }
    let first = world
        .app
        .call(SharedList, &[])
        .token(&eve.token)
        .query(&PageQuery {
            limit: Some(200),
            cursor: None,
        })
        .send()
        .await
        .ok();
    assert!(first.partial);
    let SharedListItem::Node(node) = &first.items[0] else {
        panic!("a hierarchy node was shared");
    };
    let Node::Topic(newest) = node.as_ref() else {
        panic!("a topic was shared");
    };
    assert_eq!(newest.base.name, "Share 501");
    assert!(newest.base.path.iter().any(|step| step.redacted));
    let mut ids = std::collections::HashSet::new();
    let mut page = first;
    loop {
        for item in &page.items {
            let SharedListItem::Node(node) = item else {
                panic!("a hierarchy node was shared");
            };
            let Node::Topic(topic) = node.as_ref() else {
                panic!("a topic was shared");
            };
            assert!(ids.insert(topic.base.id));
        }
        assert_eq!(page.partial, page.next_cursor.is_some());
        let Some(cursor) = page.next_cursor else {
            break;
        };
        page = world
            .app
            .call(SharedList, &[])
            .token(&eve.token)
            .query(&PageQuery {
                limit: Some(200),
                cursor: Some(cursor),
            })
            .send()
            .await
            .ok();
    }
    assert_eq!(ids.len(), usize::try_from(COUNT).unwrap());
}

#[tokio::test]
async fn the_activity_of_a_place_is_refused_to_somebody_who_may_not_view_the_place() {
    let world = World::new().await;
    let t = tree(&world).await;
    let stranger = person(&world, "stranger").await;
    let refused = world
        .app
        .call(NodeActivityList, &[&t.acme])
        .token(&stranger.token)
        .query(&NodeActivityListQuery::default())
        .send()
        .await
        .problem();
    assert_eq!(refused.code, ErrorCode::AuthzDenied);
    assert_eq!(refused.extra["required"], "org.view");
    assert_eq!(refused.extra["missing"][0]["permissions"][0], "org.view");
}

#[tokio::test]
async fn activity_lists_the_places_history_newest_first_and_leaves_out_what_is_not_viewable() {
    let world = World::new().await;
    let t = tree(&world).await;
    let secret = world
        .app
        .call(ProjectCreate, &[&t.acme])
        .token(&t.boss.token)
        .body(&ProjectCreateBody {
            name: "Secret".to_owned(),
            description: None,
            access: Some(NewNodeAccess::Private),
        })
        .send()
        .await
        .ok()
        .into_full()
        .expect("this control expects the ordinary full project response");
    let activity = |who: &Who, place: Id, mut query: NodeActivityListQuery| {
        query.depth = Some(orch_api_contract::nodes::ActivityDepth::Every);
        world
            .app
            .call(NodeActivityList, &[&place])
            .token(&who.token)
            .query(&query)
            .send()
    };
    let boss = activity(&t.boss, t.acme, NodeActivityListQuery::default())
        .await
        .ok();
    let titles: Vec<&str> = boss.items.iter().map(|line| line.title.as_str()).collect();
    assert_eq!(
        titles.len(),
        6,
        "the org, General, Web and Secret, and the two lines of making Secret private: {titles:?}"
    );
    assert!(titles[0].contains("Secret"), "newest first: {titles:?}");
    assert_eq!(boss.items[0].action.as_deref(), Some("node.created"));
    assert_eq!(boss.items[0].kind, ActivityKind::History);
    let actor = match boss.items[0].actor.as_ref().unwrap() {
        orch_api_contract::access::HistoryActor::User(user) => user.username.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(actor, "boss");
    assert_eq!(boss.items[0].node.id, secret.base.id);
    // Dan sees every line but those about the project he may not view.
    let dan = activity(&t.dan, t.acme, NodeActivityListQuery::default())
        .await
        .ok();
    assert_eq!(dan.items.len(), 3);
    assert!(dan.items.iter().all(|line| line.node.id != secret.base.id));
    // Paging.
    let first = activity(
        &t.boss,
        t.acme,
        NodeActivityListQuery {
            limit: Some(4),
            ..NodeActivityListQuery::default()
        },
    )
    .await
    .ok();
    assert_eq!(first.items.len(), 4);
    let rest = activity(
        &t.boss,
        t.acme,
        NodeActivityListQuery {
            limit: Some(4),
            cursor: first.next_cursor,
            ..NodeActivityListQuery::default()
        },
    )
    .await
    .ok();
    assert_eq!(rest.items.len(), 2);
    // A topic's own Activity has its own lines and those of nothing else.
    let topic = activity(&t.dan, t.topics[0], NodeActivityListQuery::default())
        .await
        .ok();
    assert_eq!(topic.items.len(), 1);
}

#[tokio::test]
async fn the_audit_trail_of_a_place_includes_what_is_below_it_and_is_for_its_auditors() {
    let world = World::new().await;
    let t = tree(&world).await;
    let audit = |who: &Who, query: NodeAuditListQuery| {
        world
            .app
            .call(NodeAuditList, &[&t.acme])
            .token(&who.token)
            .query(&query)
            .send()
    };
    let refused = audit(&t.dan, NodeAuditListQuery::default()).await.problem();
    assert_eq!(refused.code, ErrorCode::AuthzDenied);
    assert_eq!(refused.extra["required"], "audit.view");
    let all = audit(&t.boss, NodeAuditListQuery::default()).await.ok();
    assert_eq!(all.items.len(), 5, "the org, General, Web, and two topics");
    assert!(
        all.items
            .iter()
            .all(|row| row.action == "node.created" && row.history)
    );
    assert!(all.items[0].at >= all.items[4].at, "newest first");
    let first = &all.items[0];
    assert_eq!(first.node.as_ref().unwrap().id, t.topics[1]);
    assert_eq!(first.object.kind, "node");
    assert_eq!(first.object.id, Some(t.topics[1]));
    let by_boss = audit(
        &t.boss,
        NodeAuditListQuery {
            actor: Some(t.boss.id()),
            action: Some("node.created".to_owned()),
            limit: Some(2),
            ..NodeAuditListQuery::default()
        },
    )
    .await
    .ok();
    assert_eq!(by_boss.items.len(), 2);
    assert!(by_boss.next_cursor.is_some());
    let none = audit(
        &t.boss,
        NodeAuditListQuery {
            actor: Some(t.dan.id()),
            ..NodeAuditListQuery::default()
        },
    )
    .await
    .ok();
    assert!(none.items.is_empty());
}

#[tokio::test]
async fn fifty_thousand_places_open_as_one_bounded_first_level_with_folded_facts() {
    let world = World::new().await;
    let t = tree(&world).await;
    sqlx::query("INSERT INTO nodes(id,kind,parent_id,org_id,path,name,owner_id,created_by,created_at,updated_at)
        SELECT id,'project',$1,$2,ARRAY[$2,$1,id], 'Nested ' || n,$3,$3,$4,$4
        FROM (SELECT gen_random_uuid() id,n FROM generate_series(1,50000) n) made")
        .bind(t.web).bind(t.acme).bind(t.boss.id()).bind(world.now())
        .execute(&mut *world.conn().await).await.unwrap();
    let reply = world
        .app
        .call(OrgTreeGet, &[&t.acme])
        .token(&t.dan.token)
        .query(
            &serde_json::from_value::<OrgTreeGetQuery>(serde_json::json!({"parent_id":t.acme}))
                .unwrap(),
        )
        .send()
        .await
        .ok();
    assert_eq!(
        reply.readable().len(),
        2,
        "General and Web are the root's first level"
    );
    let wire = serde_json::to_value(&reply).unwrap();
    let web = wire["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["id"] == serde_json::json!(t.web))
        .unwrap();
    assert_eq!(web["folded"]["has_children"], true);
    assert!(serde_json::to_vec(&reply).unwrap().len() < 120_000);
    assert!(reply.complete);
}

#[tokio::test]
async fn a_deep_address_returns_its_ancestors_without_reading_siblings() {
    let mut config = orch_config::ServerConfig::default();
    config.limits.project_depth = 66;
    let world = World::with(config).await;
    let t = tree(&world).await;
    let mut parent = t.web;
    let mut expected = vec![t.acme, t.web];
    for index in 0..65 {
        parent = world
            .app
            .call(orch_api_contract::nodes::ProjectChildCreate, &[&parent])
            .token(&t.boss.token)
            .body(&ProjectCreateBody {
                name: format!("Folder {index}"),
                description: None,
                access: None,
            })
            .send()
            .await
            .ok()
            .into_full()
            .expect("the native folder creation returns its full project")
            .base
            .id;
        expected.push(parent);
    }
    let reply = world
        .app
        .call(OrgTreeGet, &[&t.acme])
        .token(&t.dan.token)
        .query(
            &serde_json::from_value::<OrgTreeGetQuery>(serde_json::json!({"path_to":parent}))
                .unwrap(),
        )
        .send()
        .await
        .ok();
    assert_eq!(
        reply
            .readable()
            .iter()
            .map(|row| row.id)
            .collect::<Vec<_>>(),
        expected
    );
    assert!(!reply.readable().iter().any(|row| row.id == t.topics[1]));
}

#[tokio::test]
async fn a_picker_search_finds_an_unopened_place_with_its_authorized_path() {
    let world = World::new().await;
    let t = tree(&world).await;
    let reply = world
        .app
        .call(OrgTreeGet, &[&t.acme])
        .token(&t.dan.token)
        .query(
            &serde_json::from_value::<OrgTreeGetQuery>(
                serde_json::json!({"q":"Web / Billing","below_id":t.web,"kind":"topic","limit":1}),
            )
            .unwrap(),
        )
        .send()
        .await
        .ok();
    assert_eq!(reply.readable().len(), 1);
    assert_eq!(reply.readable()[0].name, "Billing");
    let wire = serde_json::to_value(&reply).unwrap();
    assert_eq!(wire["ancestors"].as_array().unwrap().len(), 2);
}

async fn deny_project_view(world: &World, tree: &Tree, id: Id) {
    use orch_access_contract::permissions::Permission;
    use orch_db::queries::access::{self, PageKey, RowWrite};
    let mut conn = world.conn().await;
    for permission in
        std::iter::once(Permission::ProjectView).chain(Permission::ProjectView.held_through())
    {
        access::write_row(
            &mut conn,
            &RowWrite {
                page: &PageKey::new("node", id, "live"),
                profile: "any",
                permission: permission.as_str(),
                inherit: false,
                locked: false,
            },
            Some(tree.boss.id()),
            world.now(),
        )
        .await
        .unwrap();
    }
    access::bump_epoch(&mut conn).await.unwrap();
}

async fn private_project(world: &World, tree: &Tree, name: &str) -> Id {
    let id = make_project(world, &tree.boss, tree.acme, name)
        .await
        .base
        .id;
    deny_project_view(world, tree, id).await;
    id
}

#[tokio::test]
async fn private_name_guesses_never_create_ancestry_or_search_progress() {
    let world = World::new().await;
    let t = tree(&world).await;
    let first = private_project(&world, &t, "Private-only needle one").await;
    let second = private_project(&world, &t, "Private-only needle two").await;
    for text in ["Private-only", "Nothing can match this"] {
        let query: OrgTreeGetQuery =
            serde_json::from_value(serde_json::json!({"q":text,"kind":"project","limit":1}))
                .unwrap();
        let reply = world
            .app
            .call(OrgTreeGet, &[&t.acme])
            .token(&t.dan.token)
            .query(&query)
            .send()
            .await
            .ok();
        assert!(reply.nodes.is_empty());
        assert!(
            reply.ancestors.is_empty(),
            "a hidden match does not reveal its association with a readable root"
        );
        assert!(reply.complete);
        assert!(
            reply.next_cursor.is_none(),
            "a private candidate is not a public continuation witness"
        );
        let encoded = serde_json::to_string(&reply).unwrap();
        assert!(!encoded.contains(&first.to_string()) && !encoded.contains(&second.to_string()));
    }
    let visible = make_project(&world, &t.boss, t.acme, "Visible needle")
        .await
        .base
        .id;
    let query: OrgTreeGetQuery =
        serde_json::from_value(serde_json::json!({"q":"needle","kind":"project","limit":1}))
            .unwrap();
    let reply = world
        .app
        .call(OrgTreeGet, &[&t.acme])
        .token(&t.dan.token)
        .query(&query)
        .send()
        .await
        .ok();
    assert_eq!(
        reply
            .readable()
            .iter()
            .map(|row| row.id)
            .collect::<Vec<_>>(),
        vec![visible]
    );
    assert!(
        reply.complete && reply.next_cursor.is_none(),
        "only a second admitted match can create another page"
    );
}

#[tokio::test]
async fn an_unreadable_ancestor_name_never_makes_a_shared_child_match_a_search() {
    let world = World::new().await;
    let t = tree(&world).await;
    let hidden = private_project(&world, &t, "Private ancestor needle").await;
    let child = world
        .app
        .call(orch_api_contract::nodes::ProjectChildCreate, &[&hidden])
        .token(&t.boss.token)
        .body(&ProjectCreateBody {
            name: "Shared child".to_owned(),
            description: None,
            access: None,
        })
        .send()
        .await
        .ok()
        .into_full()
        .unwrap()
        .base
        .id;
    access_rows::add_entry(
        &mut *world.conn().await,
        &orch_db::queries::access::PageKey::new("node", child, "live"),
        "any",
        "project.view",
        ("user", Some(t.dan.id()), None),
        None,
        world.now(),
    )
    .await
    .unwrap();
    for (text, visible) in [("Private ancestor needle", false), ("Shared child", true)] {
        let query: OrgTreeGetQuery =
            serde_json::from_value(serde_json::json!({"q":text,"kind":"project","limit":1}))
                .unwrap();
        let reply = world
            .app
            .call(OrgTreeGet, &[&t.acme])
            .token(&t.dan.token)
            .query(&query)
            .send()
            .await
            .ok();
        assert_eq!(reply.readable().iter().any(|row| row.id == child), visible);
        if !visible {
            assert!(reply.ancestors.is_empty());
        }
        assert!(reply.complete && reply.next_cursor.is_none());
    }
}

#[tokio::test]
async fn a_lost_target_does_not_reveal_new_ancestors_after_it_moves() {
    let world = World::new().await;
    let t = tree(&world).await;
    let target = make_project(&world, &t.boss, t.acme, "Previously readable")
        .await
        .base
        .id;
    let destination = make_project(&world, &t.boss, t.acme, "New readable parent")
        .await
        .base
        .id;
    let query: OrgTreeGetQuery =
        serde_json::from_value(serde_json::json!({"path_to":target})).unwrap();
    let seen = world
        .app
        .call(OrgTreeGet, &[&t.acme])
        .token(&t.dan.token)
        .query(&query)
        .send()
        .await
        .ok();
    assert!(seen.readable().iter().any(|row| row.id == target));
    deny_project_view(&world, &t, target).await;
    let revision: i64 = sqlx::query_scalar("SELECT revision FROM nodes WHERE id=$1")
        .bind(target)
        .fetch_one(&world.db.pool)
        .await
        .unwrap();
    let moved = world
        .app
        .call(orch_api_contract::nodes::ProjectMove, &[&target])
        .token(&t.boss.token)
        .body(&orch_api_contract::nodes::NodeMoveBody {
            parent_id: destination,
            expected_revision: revision,
            preflight_id: None,
        })
        .send()
        .await;
    assert_eq!(moved.status, 200);
    let denied = world
        .app
        .call(OrgTreeGet, &[&t.acme])
        .token(&t.dan.token)
        .query(&query)
        .send()
        .await
        .problem();
    let absent = world
        .app
        .call(OrgTreeGet, &[&t.acme])
        .token(&t.dan.token)
        .query(
            &serde_json::from_value::<OrgTreeGetQuery>(serde_json::json!({"path_to":new_id()}))
                .unwrap(),
        )
        .send()
        .await
        .problem();
    assert_eq!((denied.status, denied.code), (absent.status, absent.code));
    assert_eq!(denied.code, ErrorCode::NotFound);
    assert!(
        !serde_json::to_string(&denied)
            .unwrap()
            .contains(&destination.to_string())
    );
}

#[tokio::test]
async fn current_management_inspection_can_still_reveal_its_own_private_target_path() {
    let world = World::new().await;
    let t = tree(&world).await;
    let target = private_project(&world, &t, "Managed private place").await;
    access_rows::add_entry(
        &mut *world.conn().await,
        &orch_db::queries::access::PageKey::new("node", target, "live"),
        "any",
        "access.manage",
        ("user", Some(t.dan.id()), None),
        None,
        world.now(),
    )
    .await
    .unwrap();
    let query: OrgTreeGetQuery =
        serde_json::from_value(serde_json::json!({"path_to":target})).unwrap();
    let shown = world
        .app
        .call(OrgTreeGet, &[&t.acme])
        .token(&t.dan.token)
        .query(&query)
        .send()
        .await
        .ok();
    assert!(shown.nodes.iter().any(
        |row| matches!(row,orch_api_contract::common::Listed::Hidden(hidden) if hidden.id==target)
    ));
}

#[tokio::test]
async fn archived_chat_attention_is_kept_separate_from_the_unarchived_branch() {
    use orch_api_contract::chats::{
        ChatMentionTarget, ChatMessageCreate, ChatMessageCreateBody, ChatPart,
    };
    let world = World::new().await;
    let t = tree(&world).await;
    let chat: Id = sqlx::query_scalar("SELECT id FROM chats WHERE node_id=$1")
        .bind(t.topics[0])
        .fetch_one(&world.db.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO chat_states(user_id,chat_id,level,engaged,last_read_seq) VALUES($1,$2,'all',true,0) ON CONFLICT(user_id,chat_id) DO UPDATE SET level='all',engaged=true,last_read_seq=0")
        .bind(t.dan.id()).bind(chat).execute(&world.db.pool).await.unwrap();
    let posted = world
        .app
        .call(ChatMessageCreate, &[&chat])
        .token(&t.boss.token)
        .body(&ChatMessageCreateBody {
            parts: vec![
                ChatPart::Text {
                    text: "An unread mention before archive".to_owned(),
                },
                ChatPart::Mention {
                    target: ChatMentionTarget::User { id: t.dan.id() },
                },
            ],
            reply_to: None,
            agent_review: None,
            client_id: new_id().to_string(),
        })
        .send()
        .await;
    assert_eq!(posted.status, 201);
    {
        let mut conn = world.conn().await;
        assert!(
            hierarchy::archive(&mut conn, t.topics[0], t.boss.id(), world.now())
                .await
                .unwrap()
        );
        hierarchy::stamp(&mut conn, t.topics[0]).await.unwrap();
    }
    let query: OrgTreeGetQuery =
        serde_json::from_value(serde_json::json!({"parent_id":t.acme})).unwrap();
    let reply = world
        .app
        .call(OrgTreeGet, &[&t.acme])
        .token(&t.dan.token)
        .query(&query)
        .send()
        .await
        .ok();
    let wire = serde_json::to_value(reply).unwrap();
    let web = wire["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == serde_json::json!(t.web))
        .unwrap();
    assert_eq!(web["folded"]["unread"], false);
    assert_eq!(web["folded"]["mentions"], 0);
    assert_eq!(web["folded"]["has_children"], true);
    assert_eq!(web["folded"]["archived"]["unread"], true);
    assert_eq!(web["folded"]["archived"]["mentions"], 1);
    assert_eq!(web["folded"]["archived"]["has_children"], true);
}

#[tokio::test]
async fn a_quiet_subtree_can_grow_by_fifty_thousand_without_growing_a_first_level_read_or_its_refresh()
 {
    let world = World::new().await;
    let t = tree(&world).await;
    let query = OrgTreeGetQuery {
        parent_id: Some(t.acme),
        ..Default::default()
    };
    let opening = world
        .app
        .call(OrgTreeGet, &[&t.acme])
        .token(&t.dan.token)
        .query(&query)
        .send()
        .await
        .ok();
    let sample = opening
        .page_size
        .expect("a branch publishes its native page default")
        + 1;
    async fn quiet(world: &World, t: &Tree, first: i64, last: i64) {
        sqlx::query("INSERT INTO nodes(id,kind,parent_id,org_id,path,name,owner_id,created_by,created_at,updated_at)
            SELECT id,'project',$1,$2,ARRAY[$2,$1,id],'Quiet ' || n,$3,$3,$4,$4
            FROM (SELECT ('ffffffff-ffff-4fff-8fff-' || lpad(to_hex(n),12,'0'))::uuid id,n
                  FROM generate_series($5::bigint,$6::bigint) n) made")
            .bind(t.web).bind(t.acme).bind(t.boss.id()).bind(world.now()).bind(first).bind(last)
            .execute(&mut *world.conn().await).await.unwrap();
    }
    quiet(&world, &t, 1, sample).await;
    let (small, small_rows) = support::Statements::measure_rows(
        world
            .app
            .call(OrgTreeGet, &[&t.acme])
            .token(&t.dan.token)
            .query(&query)
            .send(),
    )
    .await;
    let small = small.ok();
    assert!(
        small_rows > 0,
        "the measurement must observe actual returned database rows"
    );
    quiet(&world, &t, sample + 1, sample + 50_000).await;
    let (large, large_rows) = support::Statements::measure_rows(
        world
            .app
            .call(OrgTreeGet, &[&t.acme])
            .token(&t.dan.token)
            .query(&query)
            .send(),
    )
    .await;
    let large = large.ok();
    assert_eq!(large.readable().len(), small.readable().len());
    assert!(
        large_rows <= small_rows,
        "quiet descendants must add neither materialized nodes nor authorization work: {small_rows} -> {large_rows}"
    );
    let last: Id = sqlx::query_scalar("SELECT id FROM nodes WHERE name=$1")
        .bind(format!("Quiet {}", sample + 50_000))
        .fetch_one(&mut *world.conn().await)
        .await
        .unwrap();
    let mut tx = world.db.pool.begin().await.unwrap();
    sqlx::query("UPDATE nodes SET name='Changed far below the closed branch' WHERE id=$1")
        .bind(last)
        .execute(&mut *tx)
        .await
        .unwrap();
    orch_db::queries::hierarchy::stamp(&mut tx, last)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let (refreshed, refresh_rows) = support::Statements::measure_rows(
        world
            .app
            .call(OrgTreeGet, &[&t.acme])
            .token(&t.dan.token)
            .query(&query)
            .send(),
    )
    .await;
    assert_eq!(refreshed.ok().readable().len(), small.readable().len());
    assert!(
        refresh_rows <= small_rows,
        "a root refresh must keep the same bounded native read: {small_rows} -> {refresh_rows}"
    );
}

#[tokio::test]
async fn a_place_search_fills_its_first_page_with_places_instead_of_matching_threads() {
    let world = World::new().await;
    let t = tree(&world).await;
    let mut tx = world.db.pool.begin().await.unwrap();
    for number in 1..=3 {
        let id = Id::from_u128(0x0000_feed_0000_4000_8000_0000_0000_0000 + number);
        assert!(
            orch_db::queries::threads::insert_thread(
                &mut tx,
                id,
                t.topics[0],
                &format!("Needle thread {number}"),
                t.boss.id(),
                world.now()
            )
            .await
            .unwrap()
        );
    }
    tx.commit().await.unwrap();
    let project = make_project(&world, &t.boss, t.acme, "Needle destination").await;
    let ordinary = world
        .app
        .call(OrgTreeGet, &[&t.acme])
        .token(&t.boss.token)
        .query(&OrgTreeGetQuery {
            q: Some("Needle".to_owned()),
            limit: Some(2),
            ..Default::default()
        })
        .send()
        .await
        .ok();
    assert!(
        ordinary
            .readable()
            .iter()
            .any(|node| node.kind == orch_api_contract::nodes::NodeKind::Thread),
        "the earlier native thread matches must really be readable"
    );
    let query: OrgTreeGetQuery =
        serde_json::from_value(serde_json::json!({"q":"Needle","limit":2,"include_threads":false}))
            .unwrap();
    let page = world
        .app
        .call(OrgTreeGet, &[&t.acme])
        .token(&t.boss.token)
        .query(&query)
        .send()
        .await
        .ok();
    assert_eq!(
        page.readable()
            .iter()
            .map(|node| node.id)
            .collect::<Vec<_>>(),
        vec![project.base.id]
    );
    assert!(page.complete);
    assert!(page.next_cursor.is_none());
}

#[tokio::test]
async fn navigation_orders_the_first_screen_and_its_continuation_before_any_sibling_is_loaded() {
    let world = World::new().await;
    let t = tree(&world).await;
    let b = make_project(&world, &t.boss, t.acme, "Order 2")
        .await
        .base
        .id;
    let c = make_project(&world, &t.boss, t.acme, "Order 10")
        .await
        .base
        .id;
    let a = make_project(&world, &t.boss, t.acme, "Order 1")
        .await
        .base
        .id;
    for (id, minutes) in [(b, 3_i64), (c, 1), (a, 2)] {
        sqlx::query("UPDATE nodes SET activity_at=$2 WHERE id=$1")
            .bind(id)
            .bind(world.now() + chrono::Duration::minutes(minutes))
            .execute(&mut *world.conn().await)
            .await
            .unwrap();
    }
    for locale in ["en", "zh-CN"] {
        for (by, wanted) in [
            ("newest", vec![a, c, b]),
            ("name", vec![a, b, c]),
            ("changed", vec![b, a, c]),
            ("custom", vec![c, b, a]),
        ] {
            let custom = std::collections::BTreeMap::from([(t.acme.to_string(), vec![c, b])]);
            world
                .set_at(
                    orch_settings::Target::Node(t.acme),
                    "navigation.order",
                    serde_json::json!({"by":by,"custom":custom}),
                )
                .await;
            let query:OrgTreeGetQuery=serde_json::from_value(serde_json::json!({"parent_id":t.acme,"q":"Order","sort":"navigation","locale":locale,"limit":2})).unwrap();
            let first = world
                .app
                .call(OrgTreeGet, &[&t.acme])
                .token(&t.dan.token)
                .query(&query)
                .send()
                .await
                .ok();
            assert_eq!(
                first
                    .readable()
                    .iter()
                    .map(|row| row.id)
                    .collect::<Vec<_>>(),
                wanted[..2],
                "{by} {locale}: first screen"
            );
            let next = OrgTreeGetQuery {
                cursor: first.next_cursor.clone(),
                ..query
            };
            assert!(next.cursor.is_some());
            let rest = world
                .app
                .call(OrgTreeGet, &[&t.acme])
                .token(&t.dan.token)
                .query(&next)
                .send()
                .await
                .ok();
            assert_eq!(
                rest.readable().iter().map(|row| row.id).collect::<Vec<_>>(),
                wanted[2..],
                "{by} {locale}: continuation"
            );
            assert!(rest.complete);
            assert!(rest.next_cursor.is_none());
        }
    }
}

#[tokio::test]
async fn personal_navigation_order_wins_and_its_old_cursor_cannot_continue_another_order() {
    let world = World::new().await;
    let t = tree(&world).await;
    let a = make_project(&world, &t.boss, t.acme, "Personal A")
        .await
        .base
        .id;
    let b = make_project(&world, &t.boss, t.acme, "Personal B")
        .await
        .base
        .id;
    world
        .set_at(
            orch_settings::Target::Node(t.acme),
            "navigation.order",
            serde_json::json!({"by":"name"}),
        )
        .await;
    let orders = std::collections::BTreeMap::from([(
        t.acme.to_string(),
        serde_json::json!({"by":"newest"}),
    )]);
    world
        .app
        .call(orch_api_contract::personal::MeStateSet, &[&"sidebar"])
        .token(&t.dan.token)
        .body(&serde_json::json!({"order":orders}))
        .send()
        .await
        .ok();
    let query: OrgTreeGetQuery = serde_json::from_value(
        serde_json::json!({"parent_id":t.acme,"q":"Personal","sort":"navigation","limit":1}),
    )
    .unwrap();
    let first = world
        .app
        .call(OrgTreeGet, &[&t.acme])
        .token(&t.dan.token)
        .query(&query)
        .send()
        .await
        .ok();
    assert_eq!(first.readable()[0].id, b);
    assert_eq!(
        first.ordering.as_ref().unwrap().by,
        orch_api_contract::nodes::HierarchyOrderBy::Newest
    );
    let old = OrgTreeGetQuery {
        cursor: first.next_cursor,
        ..query.clone()
    };
    assert!(old.cursor.is_some());
    world
        .app
        .call(orch_api_contract::personal::MeStateSet, &[&"sidebar"])
        .token(&t.dan.token)
        .body(&serde_json::json!({}))
        .send()
        .await
        .ok();
    let problem = world
        .app
        .call(OrgTreeGet, &[&t.acme])
        .token(&t.dan.token)
        .query(&old)
        .send()
        .await
        .problem();
    assert_eq!(problem.status, 400);
    let current = world
        .app
        .call(OrgTreeGet, &[&t.acme])
        .token(&t.dan.token)
        .query(&query)
        .send()
        .await
        .ok();
    assert_eq!(current.readable()[0].id, a);
}

#[tokio::test]
async fn management_inspection_pages_never_publish_or_sort_by_private_work_times() {
    use base64::Engine as _;
    let world = World::new().await;
    let t = tree(&world).await;
    let a = private_project(&world, &t, "Inspect A").await;
    let b = private_project(&world, &t, "Inspect B").await;
    for (id, minutes) in [(a, 1), (b, 30)] {
        access_rows::add_entry(
            &mut *world.conn().await,
            &orch_db::queries::access::PageKey::new("node", id, "live"),
            "any",
            "access.manage",
            ("user", Some(t.dan.id()), None),
            None,
            world.now(),
        )
        .await
        .unwrap();
        sqlx::query("UPDATE nodes SET activity_at=$2 WHERE id=$1")
            .bind(id)
            .bind(world.now() + chrono::Duration::minutes(minutes))
            .execute(&mut *world.conn().await)
            .await
            .unwrap();
    }
    orch_db::queries::access::bump_epoch(&mut *world.conn().await)
        .await
        .unwrap();
    let query: OrgTreeGetQuery = serde_json::from_value(
        serde_json::json!({"parent_id":t.acme,"q":"Inspect","sort":"changed","limit":1}),
    )
    .unwrap();
    let first = world
        .app
        .call(OrgTreeGet, &[&t.acme])
        .token(&t.dan.token)
        .query(&query)
        .send()
        .await
        .ok();
    assert!(matches!(&first.nodes[0],orch_api_contract::common::Listed::Hidden(row) if row.id==a));
    let cursor = first.next_cursor.as_ref().unwrap();
    let key: serde_json::Value = serde_json::from_slice(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(cursor.split('|').next_back().unwrap())
            .unwrap(),
    )
    .unwrap();
    assert!(key["activity"].is_null());
    assert_eq!(key["seq"], 0);
    sqlx::query("UPDATE nodes SET activity_at=$2 WHERE id=$1")
        .bind(a)
        .bind(world.now() + chrono::Duration::minutes(60))
        .execute(&mut *world.conn().await)
        .await
        .unwrap();
    let next = OrgTreeGetQuery {
        cursor: Some(cursor.clone()),
        ..query
    };
    let rest = world
        .app
        .call(OrgTreeGet, &[&t.acme])
        .token(&t.dan.token)
        .query(&next)
        .send()
        .await
        .ok();
    assert!(matches!(&rest.nodes[0],orch_api_contract::common::Listed::Hidden(row) if row.id==b));
    assert!(rest.complete);
}

#[tokio::test]
async fn a_full_browsed_page_does_not_probe_each_quiet_place_in_separate_statements() {
    let world = World::new().await;
    let t = tree(&world).await;
    let query = OrgTreeGetQuery {
        parent_id: Some(t.acme),
        q: Some("Quiet witness".to_owned()),
        ..Default::default()
    };
    let empty = world
        .app
        .call(OrgTreeGet, &[&t.acme])
        .token(&t.boss.token)
        .query(&query)
        .send()
        .await
        .ok();
    let limit = empty
        .page_size
        .expect("the native opening supplies its actual page default");
    sqlx::query("INSERT INTO nodes(id,kind,parent_id,org_id,path,name,owner_id,created_by,created_at,updated_at)
        SELECT id,'project',$1,$1,ARRAY[$1,id],'Quiet witness ' || n,$2,$2,$3,$3
        FROM unnest($4::uuid[]) WITH ORDINALITY made(id,n)")
        // Time-ordered identifiers like the other places', so that these never sort before the tree's own: the
        // first child of the org, which its fold probes, is then the same place on every run.
        .bind(t.acme).bind(t.boss.id()).bind(world.now())
        .bind((0..=limit).map(|_| orch_types::new_id()).collect::<Vec<_>>())
        .execute(&mut *world.conn().await).await.unwrap();
    let small_query = OrgTreeGetQuery {
        limit: Some(1),
        ..query.clone()
    };
    let (small, small_statements) = Statements::measure(
        world
            .app
            .call(OrgTreeGet, &[&t.acme])
            .token(&t.boss.token)
            .query(&small_query)
            .send(),
    )
    .await;
    assert_eq!(small.ok().readable().len(), 1);
    // Both requests name their limit, so resolving the default is not counted as a row probe.
    let wide_query = OrgTreeGetQuery {
        limit: Some(u32::try_from(limit).unwrap()),
        ..query
    };
    let (wide, wide_statements) = Statements::measure(
        world
            .app
            .call(OrgTreeGet, &[&t.acme])
            .token(&t.boss.token)
            .query(&wide_query)
            .send(),
    )
    .await;
    assert_eq!(wide.ok().readable().len(), usize::try_from(limit).unwrap());
    assert!(small_statements > 0);
    assert!(
        wide_statements <= small_statements,
        "quiet rows share their native structural probe: {small_statements} -> {wide_statements}"
    );
}
