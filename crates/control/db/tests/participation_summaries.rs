//! Participation keeps descendant assignments, exact deadlines and transactional moves without reading the owned inventory.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]

use chrono::{Duration, TimeZone, Utc};
use orch_db::{
    Conn,
    queries::{
        access::{self, PageKey},
        hierarchy::testing::insert_node,
        identity::testing::insert_user,
    },
};
use orch_testkit::database::TestDb;
use orch_types::{Id, Time, new_id};
use std::collections::BTreeSet;

struct Fixture {
    person: Id,
    root: Id,
    branch: Id,
    deep: Id,
    destination: Id,
    document: Id,
    at: Time,
}
#[derive(Default)]
struct Focus {
    groups: Vec<Id>,
    members: Option<Vec<Id>>,
    closed: Vec<Id>,
    subtree: Option<Id>,
    at: Option<Time>,
}

async fn fixture(conn: &mut Conn) -> Fixture {
    let [person, root, branch, deep, destination, document] = std::array::from_fn(|_| new_id());
    insert_user(conn, person, "reader").await.unwrap();
    insert_node(conn, root, "org", None, "Root", person)
        .await
        .unwrap();
    insert_node(conn, branch, "topic", Some(root), "Branch", person)
        .await
        .unwrap();
    insert_node(conn, deep, "topic", Some(branch), "Deep", person)
        .await
        .unwrap();
    insert_node(
        conn,
        destination,
        "topic",
        Some(root),
        "Destination",
        person,
    )
    .await
    .unwrap();
    sqlx::query("INSERT INTO documents(id,node_id,org_id,owner_id,created_by,title,basename) VALUES($1,$2,$3,$4,$4,'A document','document.md')")
        .bind(document).bind(deep).bind(root).bind(person).execute(&mut *conn).await.unwrap();
    Fixture {
        person,
        root,
        branch,
        deep,
        destination,
        document,
        at: Time::new(Utc.with_ymd_and_hms(2026, 10, 30, 0, 0, 0).unwrap()),
    }
}

async fn marks(conn: &mut Conn, f: &Fixture, focus: &Focus) -> BTreeSet<(String, Id)> {
    let nodes = [f.root, f.branch, f.deep, f.destination];
    let mut pages: Vec<_> = nodes
        .iter()
        .map(|id| PageKey::new("node", *id, "live"))
        .collect();
    pages.push(PageKey::new("document", f.document, "live"));
    let all: BTreeSet<_> = access::participation::marks(
        conn,
        f.person,
        &focus.groups,
        &[f.root],
        focus.at.unwrap_or(f.at),
        &nodes,
        &pages,
        focus.members.as_deref().unwrap_or(&[f.root]),
        &focus.closed,
        focus.subtree,
        &[f.root],
        false,
    )
    .await
    .unwrap()
    .into_iter()
    .map(|m| (m.kind, m.id))
    .collect();
    // The single-node page must reflect the same descendant grants as the full
    // inventory through group changes, expiry, suspensions and transactional moves.
    for node in [f.branch, f.destination] {
        let selected = access::participation::marks(
            conn,
            f.person,
            &focus.groups,
            &[f.root],
            focus.at.unwrap_or(f.at),
            &[node],
            &[PageKey::new("node", node, "live")],
            focus.members.as_deref().unwrap_or(&[f.root]),
            &focus.closed,
            focus.subtree,
            &[f.root],
            true,
        )
        .await
        .unwrap();
        assert_eq!(
            selected
                .iter()
                .any(|mark| mark.kind == "node" && mark.id == node),
            all.contains(&("node".to_owned(), node))
        );
    }
    all
}
fn expected(f: &Fixture, parent: Id) -> BTreeSet<(String, Id)> {
    [
        ("node", f.root),
        ("node", parent),
        ("node", f.deep),
        ("document", f.document),
    ]
    .into_iter()
    .map(|(kind, id)| (kind.to_owned(), id))
    .collect()
}

#[tokio::test]
async fn a_follow_returns_with_its_branch_while_a_role_elsewhere_stays_visible() {
    let db = TestDb::fresh().await;
    let mut conn = db.pool.acquire().await.unwrap();
    let f = fixture(&mut conn).await;
    sqlx::query("INSERT INTO subscriptions (user_id,node_id,level,source) VALUES ($1,$2,'important','manual')")
        .bind(f.person).bind(f.deep).execute(&mut *conn).await.unwrap();
    access::testing::give_role(
        &mut conn,
        f.destination,
        "user",
        f.person,
        "viewer",
        f.person,
        None,
    )
    .await
    .unwrap();
    let focus = Focus::default();
    let before = marks(&mut conn, &f, &focus).await;
    let nodes = |ids: &[Id]| {
        ids.iter()
            .map(|id| ("node".to_owned(), *id))
            .collect::<BTreeSet<_>>()
    };
    assert_eq!(before, nodes(&[f.root, f.branch, f.deep, f.destination]));
    sqlx::query("UPDATE nodes SET deleted_at=$2 WHERE id=$1")
        .bind(f.branch)
        .bind(f.at.get())
        .execute(&mut *conn)
        .await
        .unwrap();
    assert_eq!(
        marks(&mut conn, &f, &focus).await,
        nodes(&[f.root, f.destination])
    );
    sqlx::query("UPDATE nodes SET deleted_at=NULL WHERE id=$1")
        .bind(f.branch)
        .execute(&mut *conn)
        .await
        .unwrap();
    assert_eq!(marks(&mut conn, &f, &focus).await, before);
}

#[tokio::test]
async fn a_tree_clock_and_document_edit_do_not_wait_for_unrelated_assignment_upkeep() {
    let db = TestDb::fresh().await;
    let mut conn = db.pool.acquire().await.unwrap();
    let f = fixture(&mut conn).await;
    let mut held = db.pool.begin().await.unwrap();
    sqlx::query("SELECT object_id FROM participation_object_facts ORDER BY object_kind,object_id FOR UPDATE")
        .fetch_all(&mut *held).await.unwrap();
    // The other transaction deliberately retains every projection row until this check ends.
    // A lock timeout detects a dependency, independently of the runner's query execution speed.
    sqlx::query("SET lock_timeout='1s'")
        .execute(&mut *conn)
        .await
        .unwrap();
    sqlx::query("UPDATE nodes SET tree_seq=tree_seq+1 WHERE id=$1")
        .bind(f.deep)
        .execute(&mut *conn)
        .await
        .expect("a tree clock changes no assignment or path");
    sqlx::query("UPDATE documents SET doc_seq=doc_seq+1,title='An edited document' WHERE id=$1")
        .bind(f.document)
        .execute(&mut *conn)
        .await
        .expect("document content changes no assignment or home");
    held.rollback().await.unwrap();
    let facts: (Id, Id, bool) = sqlx::query_as(
        "SELECT home_id,org_id,live FROM participation_object_facts WHERE object_kind='document' AND object_id=$1",
    ).bind(f.document).fetch_one(&mut *conn).await.unwrap();
    assert_eq!(facts, (f.deep, f.root, true));
}

#[tokio::test]
async fn descendant_assignments_keep_membership_group_time_closed_and_move_semantics() {
    let db = TestDb::fresh().await;
    let mut conn = db.pool.acquire().await.unwrap();
    let f = fixture(&mut conn).await;
    let owner = new_id();
    sqlx::query("INSERT INTO permission_entries(id,object_kind,object_id,page,permission,holder_kind,holder_id,source) VALUES($1,'document',$2,'live','access.own','user',$3,'creation')")
        .bind(owner).bind(f.document).bind(f.person).execute(&mut *conn).await.unwrap();
    assert_eq!(
        marks(&mut conn, &f, &Focus::default()).await,
        expected(&f, f.branch)
    );
    let outsider = Focus {
        members: Some(vec![]),
        ..Focus::default()
    };
    assert!(
        marks(&mut conn, &f, &outsider).await.is_empty(),
        "Owners still need membership"
    );
    let [group, grant] = std::array::from_fn(|_| new_id());
    sqlx::query("INSERT INTO permission_entries(id,object_kind,object_id,page,permission,holder_kind,holder_id,source,expires_at) VALUES($1,'document',$2,'live','doc.view','group',$3,'page',$4)")
        .bind(grant).bind(f.document).bind(group).bind(f.at.get()+Duration::milliseconds(1)).execute(&mut *conn).await.unwrap();
    let grouped = Focus {
        groups: vec![group],
        members: Some(vec![]),
        ..Focus::default()
    };
    assert_eq!(marks(&mut conn, &f, &grouped).await, expected(&f, f.branch));
    assert!(
        marks(
            &mut conn,
            &f,
            &Focus {
                at: Some(Time::new(f.at.get() + Duration::milliseconds(1))),
                groups: vec![group],
                members: Some(vec![]),
                ..Focus::default()
            }
        )
        .await
        .is_empty(),
        "the exact expiry instant is excluded"
    );
    assert!(
        marks(
            &mut conn,
            &f,
            &Focus {
                closed: vec![f.branch],
                ..Focus::default()
            }
        )
        .await
        .is_empty()
    );
    assert!(
        marks(
            &mut conn,
            &f,
            &Focus {
                subtree: Some(f.destination),
                ..Focus::default()
            }
        )
        .await
        .is_empty()
    );
    assert_eq!(
        marks(
            &mut conn,
            &f,
            &Focus {
                subtree: Some(f.deep),
                ..Focus::default()
            }
        )
        .await,
        expected(&f, f.branch)
    );
    sqlx::query("UPDATE permission_entries SET removed_at=$2 WHERE id=$1")
        .bind(grant)
        .bind(f.at.get())
        .execute(&mut *conn)
        .await
        .unwrap();
    assert!(marks(&mut conn, &f, &grouped).await.is_empty());
    sqlx::query("UPDATE nodes SET deleted_at=$2 WHERE id=$1")
        .bind(f.branch)
        .bind(f.at.get())
        .execute(&mut *conn)
        .await
        .unwrap();
    assert!(marks(&mut conn, &f, &Focus::default()).await.is_empty());
    sqlx::query("UPDATE nodes SET deleted_at=NULL WHERE id=$1")
        .bind(f.branch)
        .execute(&mut *conn)
        .await
        .unwrap();
    assert_eq!(
        marks(&mut conn, &f, &Focus::default()).await,
        expected(&f, f.branch)
    );
    sqlx::query("UPDATE documents SET deleted_at=$2 WHERE id=$1")
        .bind(f.document)
        .bind(f.at.get())
        .execute(&mut *conn)
        .await
        .unwrap();
    assert!(marks(&mut conn, &f, &Focus::default()).await.is_empty());
    sqlx::query("UPDATE documents SET deleted_at=NULL WHERE id=$1")
        .bind(f.document)
        .execute(&mut *conn)
        .await
        .unwrap();
    sqlx::query("BEGIN").execute(&mut *conn).await.unwrap();
    sqlx::query("UPDATE nodes SET parent_id=$2,path=ARRAY[$3,$2,$1] WHERE id=$1")
        .bind(f.deep)
        .bind(f.destination)
        .bind(f.root)
        .execute(&mut *conn)
        .await
        .unwrap();
    assert_eq!(
        marks(&mut conn, &f, &Focus::default()).await,
        expected(&f, f.destination)
    );
    sqlx::query("ROLLBACK").execute(&mut *conn).await.unwrap();
    assert_eq!(
        marks(&mut conn, &f, &Focus::default()).await,
        expected(&f, f.branch)
    );
    sqlx::query("DELETE FROM permission_entries WHERE id=$1")
        .bind(owner)
        .execute(&mut *conn)
        .await
        .unwrap();
    assert!(marks(&mut conn, &f, &Focus::default()).await.is_empty());
}

/// How many rows of the three count tables differ from a count made anew from `participation_entries`, in either
/// direction: none where the tables are exact.
async fn counts_off(conn: &mut Conn) -> i64 {
    sqlx::query_scalar(
        "WITH timed AS (SELECT c.*,t.time_shift,t.time_bucket FROM participation_entries c
                         CROSS JOIN LATERAL orch_participation_time_keys(c.expires_at) t),
              direct AS (SELECT subject_kind,subject_id,object_kind,object_id,time_shift,time_bucket,owner_org,count(*)::bigint total
                           FROM timed GROUP BY 1,2,3,4,5,6,7),
              home AS (SELECT subject_kind,subject_id,home_id,time_shift,time_bucket,owner_org,count(*)::bigint total
                         FROM timed WHERE home_id IS NOT NULL GROUP BY 1,2,3,4,5,6),
              node AS (SELECT subject_kind,subject_id,a.node_id,p.path[1] scope_root,time_shift,time_bucket,owner_org,count(*)::bigint total
                         FROM timed c JOIN participation_paths p ON p.node_id=c.home_id AND p.live
                         CROSS JOIN LATERAL unnest(p.path) a(node_id) GROUP BY 1,2,3,4,5,6,7),
              kept_direct AS (SELECT subject_kind,subject_id,object_kind,object_id,time_shift,time_bucket,owner_org,total FROM participation_direct_counts),
              kept_home AS (SELECT subject_kind,subject_id,home_id,time_shift,time_bucket,owner_org,total FROM participation_home_counts),
              kept_node AS (SELECT subject_kind,subject_id,node_id,scope_root,time_shift,time_bucket,owner_org,total FROM participation_node_counts)
         SELECT (SELECT count(*) FROM ((TABLE direct EXCEPT ALL TABLE kept_direct) UNION ALL (TABLE kept_direct EXCEPT ALL TABLE direct)) x)
              + (SELECT count(*) FROM ((TABLE home EXCEPT ALL TABLE kept_home) UNION ALL (TABLE kept_home EXCEPT ALL TABLE home)) x)
              + (SELECT count(*) FROM ((TABLE node EXCEPT ALL TABLE kept_node) UNION ALL (TABLE kept_node EXCEPT ALL TABLE node)) x)",
    )
    .fetch_one(&mut *conn)
    .await
    .unwrap()
}

/// The rows and the sum of the totals of the three count tables, to see that a statement left them alone.
async fn counts_kept(conn: &mut Conn) -> (i64, i64, i64) {
    sqlx::query_as(
        "SELECT (SELECT count(*) FROM participation_entries),
                (SELECT count(*) FROM participation_direct_counts) + (SELECT count(*) FROM participation_home_counts) + (SELECT count(*) FROM participation_node_counts),
                (SELECT COALESCE(sum(total),0)::bigint FROM participation_direct_counts) + (SELECT COALESCE(sum(total),0)::bigint FROM participation_home_counts)
                  + (SELECT COALESCE(sum(total),0)::bigint FROM participation_node_counts)",
    )
    .fetch_one(&mut *conn)
    .await
    .unwrap()
}

#[tokio::test]
async fn the_counts_are_exact_however_entries_are_written_and_a_statement_that_changes_nothing_counts_nothing()
 {
    let db = TestDb::fresh().await;
    let mut conn = db.pool.acquire().await.unwrap();
    let f = fixture(&mut conn).await;
    let later = f.at.get() + Duration::days(3);
    // What the fixture itself made is counted exactly before anything is written here.
    assert_eq!(counts_off(&mut conn).await, 0);
    let before = counts_kept(&mut conn).await;

    // One entry a statement, as a creation writes them: an owner, a timed reader and a group.
    let [own, timed, group_grant, group] = std::array::from_fn(|_| new_id());
    sqlx::query("INSERT INTO permission_entries(id,object_kind,object_id,page,permission,holder_kind,holder_id,source) VALUES($1,'document',$2,'live','access.own','user',$3,'creation')")
        .bind(own).bind(f.document).bind(f.person).execute(&mut *conn).await.unwrap();
    sqlx::query("INSERT INTO permission_entries(id,object_kind,object_id,page,permission,holder_kind,holder_id,source,expires_at) VALUES($1,'document',$2,'live','doc.view','user',$3,'page',$4)")
        .bind(timed).bind(f.document).bind(f.person).bind(later).execute(&mut *conn).await.unwrap();
    sqlx::query("INSERT INTO permission_entries(id,object_kind,object_id,page,permission,holder_kind,holder_id,source) VALUES($1,'document',$2,'live','doc.view','group',$3,'page')")
        .bind(group_grant).bind(f.document).bind(group).execute(&mut *conn).await.unwrap();
    let one_by_one = counts_kept(&mut conn).await;
    assert_eq!(
        one_by_one.0,
        before.0 + 3,
        "each entry of a person or a group is a participation"
    );
    assert!(one_by_one.2 > before.2);
    assert_eq!(counts_off(&mut conn).await, 0);

    // Statements that change no row leave every count as it stands: they are the common case, since a refresh
    // deletes nothing and merges nothing for most writes.
    for nothing in [
        "UPDATE permission_entries SET note = note WHERE false",
        "DELETE FROM permission_entries WHERE false",
        "INSERT INTO permission_entries(id,object_kind,object_id,page,permission,holder_kind,holder_id,source) SELECT gen_random_uuid(),'document',object_id,'live','doc.view','group',gen_random_uuid(),'page' FROM permission_entries WHERE false",
        "DELETE FROM participation_entries WHERE false",
        "UPDATE participation_entries SET expires_at = expires_at WHERE false",
    ] {
        sqlx::query(nothing).execute(&mut *conn).await.unwrap();
        assert_eq!(counts_kept(&mut conn).await, one_by_one, "{nothing}");
    }
    assert_eq!(counts_off(&mut conn).await, 0);

    // Several entries in one statement count as the same entries would one by one.
    sqlx::query(
        "INSERT INTO permission_entries(id,object_kind,object_id,page,permission,holder_kind,holder_id,source,expires_at)
         SELECT gen_random_uuid(),'document',$1,'live','doc.view','group',gen_random_uuid(),'page',CASE WHEN n % 2 = 0 THEN $2::timestamptz END
           FROM generate_series(1,5) n",
    )
    .bind(f.document)
    .bind(later)
    .execute(&mut *conn)
    .await
    .unwrap();
    let together = counts_kept(&mut conn).await;
    assert_eq!(together.0, one_by_one.0 + 5);
    assert_eq!(counts_off(&mut conn).await, 0);

    // A deadline moved and a deadline taken away: the counts follow the entry to its new time keys.
    sqlx::query("UPDATE permission_entries SET expires_at = $2 WHERE id = $1")
        .bind(timed)
        .bind(later + Duration::days(30))
        .execute(&mut *conn)
        .await
        .unwrap();
    assert_eq!(counts_off(&mut conn).await, 0);
    sqlx::query("UPDATE permission_entries SET expires_at = NULL WHERE object_kind = 'document' AND object_id = $1 AND holder_kind = 'group' AND expires_at IS NOT NULL")
        .bind(f.document).execute(&mut *conn).await.unwrap();
    assert_eq!(
        counts_kept(&mut conn).await.0,
        together.0,
        "a moved deadline adds and removes no participation"
    );
    assert_eq!(counts_off(&mut conn).await, 0);

    // One entry removed, then the rest together: what was written here is gone from every count.
    sqlx::query("DELETE FROM permission_entries WHERE id = $1")
        .bind(group_grant)
        .execute(&mut *conn)
        .await
        .unwrap();
    assert_eq!(counts_kept(&mut conn).await.0, together.0 - 1);
    assert_eq!(counts_off(&mut conn).await, 0);
    sqlx::query("DELETE FROM permission_entries WHERE object_kind = 'document' AND object_id = $1")
        .bind(f.document)
        .execute(&mut *conn)
        .await
        .unwrap();
    assert_eq!(counts_kept(&mut conn).await, before);
    assert_eq!(counts_off(&mut conn).await, 0);
}

#[tokio::test]
async fn time_prefixes_are_an_exact_strict_future_cover_including_negative_and_infinite_deadlines()
{
    let db = TestDb::fresh().await;
    let exact: bool = sqlx::query_scalar("WITH times AS (
       SELECT to_timestamp(i)::timestamptz at FROM generate_series(-64,64)i
       UNION ALL SELECT unnest(ARRAY['-infinity','infinity','2026-10-30 00:00:00.000001+00','2500-01-01+00']::timestamptz[])
      ), deadlines AS (SELECT at FROM times UNION ALL SELECT NULL::timestamptz)
      SELECT bool_and((SELECT count(*) FROM orch_participation_time_keys(d.at) k
       JOIN orch_participation_after_keys(t.at) a USING(time_shift,time_bucket))
       =CASE WHEN d.at IS NULL OR d.at>t.at THEN 1 ELSE 0 END) FROM times t CROSS JOIN deadlines d")
        .fetch_one(&db.pool).await.unwrap();
    assert!(
        exact,
        "each live deadline has exactly one matching prefix; an expired deadline has none"
    );
}

#[tokio::test]
async fn legacy_match_pages_resolve_only_the_selected_document_at_two_inventory_sizes() {
    use orch_db::queries::{everything, search};
    let db = TestDb::fresh().await;
    let mut conn = db.pool.acquire().await.unwrap();
    let f = fixture(&mut conn).await;
    let grants = serde_json::json!({});
    let mut previous = 0;
    for size in [1000_i64, 10000_i64] {
        sqlx::query("INSERT INTO documents(id,node_id,org_id,owner_id,created_by,title,basename)
          SELECT md5('unrelated/'||i)::uuid,$1,$2,$3,$3,'Unrelated '||i,'unrelated-'||i||'.md' FROM generate_series($4::bigint,$5::bigint)i")
            .bind(f.deep).bind(f.root).bind(f.person).bind(previous+1).bind(size).execute(&mut *conn).await.unwrap();
        let raw = search::content_candidates(
            &mut conn,
            &search::Content {
                continuation: None,
                user: f.person,
                groups: &[],
                member_roots: &[],
                grants: &grants,
                at: f.at.get(),
                scope: None,
                chat: None,
                document: None,
                participating: false,
                relevance: false,
                names: false,
                with_file: false,
                mentions_me: None,
                text: "A document",
                item_kinds: &[],
                chat_messages: false,
                document_content: true,
                author: None,
                from: None,
                to: None,
                after: None,
                limit: 201,
                selected: None,
                items: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(raw.len(), 1);
        let selected = search::CandidateSet::from_content(&raw);
        assert_eq!(selected.documents, vec![f.document]);
        let seeds = everything::search_seeds(
            &mut conn,
            None,
            &selected.documents,
            &selected.chats,
            &selected.nodes,
        )
        .await
        .unwrap();
        assert_eq!(
            seeds.len(),
            2,
            "one document and its one home, independent of the unrelated inventory"
        );
        previous = size;
    }
}

async fn provider_marks(
    conn: &mut Conn,
    f: &Fixture,
    provider: Id,
    focus: &Focus,
    selected: bool,
) -> BTreeSet<(String, Id)> {
    let nodes = if selected {
        Vec::new()
    } else {
        vec![f.root, f.branch, f.deep, f.destination]
    };
    let mut pages: Vec<_> = nodes
        .iter()
        .map(|id| PageKey::new("node", *id, "live"))
        .collect();
    pages.extend([
        PageKey::new("provider", provider, "live"),
        PageKey::new("provider", provider, "live"),
    ]);
    let found = access::participation::marks(
        conn,
        f.person,
        &focus.groups,
        &[f.root],
        focus.at.unwrap_or(f.at),
        &nodes,
        &pages,
        focus.members.as_deref().unwrap_or(&[f.root]),
        &focus.closed,
        focus.subtree,
        &[f.root],
        selected,
    )
    .await
    .unwrap();
    let found: Vec<_> = found
        .into_iter()
        .filter(|mark| mark.kind == "provider" && mark.id == provider)
        .collect();
    assert!(
        found.len() <= 1,
        "duplicate requested pages do not duplicate a resource mark"
    );
    found.into_iter().map(|mark| (mark.kind, mark.id)).collect()
}

#[tokio::test]
async fn selected_provider_marks_match_full_owner_group_and_scope_boundaries() {
    let db = TestDb::fresh().await;
    let mut conn = db.pool.acquire().await.unwrap();
    let f = fixture(&mut conn).await;
    let provider = orch_db::queries::resources::access_fixtures::insert_resource(
        &mut conn,
        "provider",
        Some(f.person),
        Some(f.root),
        "Selected provider",
    )
    .await
    .unwrap();
    let owner = new_id();
    sqlx::query("INSERT INTO permission_entries(id,object_kind,object_id,page,permission,holder_kind,holder_id,source) VALUES($1,'provider',$2,'live','access.own','user',$3,'creation')")
        .bind(owner).bind(provider).bind(f.person).execute(&mut *conn).await.unwrap();
    let present = BTreeSet::from([("provider".to_owned(), provider)]);
    for (focus, expected) in [
        (Focus::default(), present.clone()),
        (
            Focus {
                members: Some(vec![]),
                ..Focus::default()
            },
            BTreeSet::new(),
        ),
        (
            Focus {
                closed: vec![f.root],
                ..Focus::default()
            },
            BTreeSet::new(),
        ),
        (
            Focus {
                subtree: Some(f.root),
                ..Focus::default()
            },
            present.clone(),
        ),
        (
            Focus {
                subtree: Some(f.deep),
                ..Focus::default()
            },
            BTreeSet::new(),
        ),
    ] {
        let full = provider_marks(&mut conn, &f, provider, &focus, false).await;
        let selected = provider_marks(&mut conn, &f, provider, &focus, true).await;
        assert_eq!(full, expected);
        assert_eq!(selected, full);
    }
    sqlx::query("UPDATE permission_entries SET removed_at=$2 WHERE id=$1")
        .bind(owner)
        .bind(f.at.get())
        .execute(&mut *conn)
        .await
        .unwrap();
    let [group, grant] = std::array::from_fn(|_| new_id());
    sqlx::query("INSERT INTO permission_entries(id,object_kind,object_id,page,permission,holder_kind,holder_id,source,expires_at) VALUES($1,'provider',$2,'live','provider.use','group',$3,'page',$4)")
        .bind(grant).bind(provider).bind(group).bind(f.at.get()+Duration::milliseconds(1))
        .execute(&mut *conn).await.unwrap();
    for (focus, expected) in [
        (
            Focus {
                groups: vec![group],
                members: Some(vec![]),
                ..Focus::default()
            },
            present.clone(),
        ),
        (Focus::default(), BTreeSet::new()),
        (
            Focus {
                groups: vec![group],
                at: Some(Time::new(f.at.get() + Duration::milliseconds(1))),
                ..Focus::default()
            },
            BTreeSet::new(),
        ),
        (
            Focus {
                groups: vec![group],
                closed: vec![f.root],
                ..Focus::default()
            },
            BTreeSet::new(),
        ),
        (
            Focus {
                groups: vec![group],
                subtree: Some(f.root),
                ..Focus::default()
            },
            present.clone(),
        ),
        (
            Focus {
                groups: vec![group],
                subtree: Some(f.deep),
                ..Focus::default()
            },
            BTreeSet::new(),
        ),
    ] {
        let full = provider_marks(&mut conn, &f, provider, &focus, false).await;
        let selected = provider_marks(&mut conn, &f, provider, &focus, true).await;
        assert_eq!(full, expected);
        assert_eq!(selected, full);
    }
}

/// Custom and generic plan counts of this connection's prepared summaries statements, summed over their shapes.
async fn summary_plans(conn: &mut Conn) -> (i64, i64) {
    let (custom, generic): (Option<i64>, Option<i64>) = sqlx::query_as(
        "SELECT sum(custom_plans)::bigint, sum(generic_plans)::bigint FROM pg_prepared_statements
          WHERE statement LIKE '-- Ordinary assignment summaries%'",
    )
    .persistent(false)
    .fetch_one(&mut *conn)
    .await
    .unwrap();
    (custom.unwrap_or(0), generic.unwrap_or(0))
}

#[tokio::test]
async fn a_transaction_reads_its_summaries_on_one_plan_with_the_same_answers() {
    use sqlx::Connection as _;
    let db = TestDb::fresh().await;
    let mut conn = db.pool.acquire().await.unwrap();
    let f = fixture(&mut conn).await;
    sqlx::query("INSERT INTO subscriptions (user_id,node_id,level,source) VALUES ($1,$2,'important','manual')")
        .bind(f.person).bind(f.deep).execute(&mut *conn).await.unwrap();
    access::testing::give_role(
        &mut conn,
        f.destination,
        "user",
        f.person,
        "viewer",
        f.person,
        None,
    )
    .await
    .unwrap();
    let closed = Focus {
        closed: vec![f.branch],
        ..Focus::default()
    };
    // Outside a transaction each call is planned for its own sets, as before.
    let planned = (
        marks(&mut conn, &f, &Focus::default()).await,
        marks(&mut conn, &f, &closed).await,
    );
    assert!(!planned.0.is_empty() && planned.0 != planned.1);
    let (custom, generic) = summary_plans(&mut conn).await;
    assert!(custom > 0, "the summaries were planned for their sets");
    let mut tx = conn.begin().await.unwrap();
    let rounds = 6;
    for _ in 0..rounds {
        assert_eq!(marks(&mut tx, &f, &Focus::default()).await, planned.0);
        assert_eq!(marks(&mut tx, &f, &closed).await, planned.1);
    }
    let (custom_after, generic_after) = summary_plans(&mut tx).await;
    assert_eq!(
        custom_after, custom,
        "no summaries call of the transaction is planned again"
    );
    assert!(
        generic_after >= generic + rounds * 2,
        "every call of the transaction runs on its connection's one plan ({generic} -> {generic_after})"
    );
    let mode: String = sqlx::query_scalar("SELECT current_setting('plan_cache_mode')")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(
        mode, "auto",
        "the transaction's own statements keep their planning"
    );
    tx.rollback().await.unwrap();
}
