//! The people behind the holders a page names, each decided by the same rule whether asked together or alone, and read in
//! statements that do not grow with the number of people the holders reach.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]

mod support;

use orch_access_contract::pages::Holder;
use orch_access_contract::permissions::Permission as P;
use orch_access_contract::roles::Role;
use orch_authz::holders::audience_people;
use orch_db::Db;
use orch_db::queries::access::{HolderPeopleQuery, testing::*};
use orch_types::Id;
use support::{Statements, World};

/// The mixed audience of a thread: the groups, roles and viewers a permission page names, with the people who were
/// removed from them.
struct Audience {
    group: Id,
    members: Vec<Id>,
    removed_from_group: Id,
    removed_role: Id,
    chips: Vec<HolderPeopleQuery>,
}

async fn audience(w: &World, group_members: usize) -> Audience {
    let mut conn = w.conn().await;
    let mut members = Vec::new();
    for number in 0..group_members {
        members.push(w.member(&format!("member{number}")).await);
    }
    let group = w.group(w.root, "Reviewers", &members).await;
    let removed_from_group = w.member("leaver").await;
    add_to_group(&mut conn, group, removed_from_group)
        .await
        .unwrap();
    remove_from_group(&mut conn, group, removed_from_group)
        .await
        .unwrap();
    let interactor = w.member("interactor").await;
    w.give(w.topic, interactor, Role::Interactor).await;
    let removed_role = w.member("lostrole").await;
    let given = w.give(w.topic, removed_role, Role::Developer).await;
    take_role_away(&mut conn, given, w.boss, w.now.get())
        .await
        .unwrap();
    // The thread is seen by a group and by one person, besides its owner.
    w.name(w.thread, P::ThreadView, Holder::Group { id: group })
        .await;
    w.name(w.thread, P::ThreadView, Holder::User { id: interactor })
        .await;
    let system_admin = w.member("sysadmin").await;
    make_system_admin(&mut conn, system_admin).await.unwrap();
    let chips = vec![
        HolderPeopleQuery {
            kind: "group",
            id: Some(group),
            role: "",
        },
        HolderPeopleQuery {
            kind: "role",
            id: Some(w.topic),
            role: "interactor",
        },
        HolderPeopleQuery {
            kind: "role",
            id: Some(w.topic),
            role: "admin",
        },
        HolderPeopleQuery {
            kind: "visible",
            id: Some(w.thread),
            role: "viewer",
        },
        HolderPeopleQuery {
            kind: "user",
            id: Some(interactor),
            role: "",
        },
        HolderPeopleQuery {
            kind: "members",
            id: Some(w.root),
            role: "",
        },
    ];
    Audience {
        group,
        members,
        removed_from_group,
        removed_role,
        chips,
    }
}

/// The names of people, sorted, for a failure to tell and a test to compare.
async fn named(w: &World, people: &[Id]) -> Vec<String> {
    let mut conn = w.conn().await;
    let mut names: Vec<String> =
        sqlx::query_scalar("SELECT username FROM users WHERE id = ANY($1)")
            .bind(people)
            .fetch_all(&mut *conn)
            .await
            .unwrap();
    names.sort();
    names
}

/// The people each chip names, by its place in the list, and the statements it took to find them: asked as a page
/// reads them, in a read-only snapshot whose facts are shared, or by itself on a connection.
async fn ask(
    w: &World,
    chips: &[HolderPeopleQuery],
    in_a_page: bool,
) -> (Vec<Vec<Id>>, Vec<String>) {
    let before = Statements::now();
    let found = if in_a_page {
        let mut tx = Db::from_pool(w.db.pool.clone())
            .begin_opening_snapshot()
            .await
            .unwrap();
        let found = orch_authz::read_facts::scope(&mut tx, |conn| {
            Box::pin(audience_people(conn, chips, w.now))
        })
        .await
        .unwrap();
        tx.commit().await.unwrap();
        found
    } else {
        let mut conn = w.conn().await;
        audience_people(&mut conn, chips, w.now).await.unwrap()
    };
    let statements = Statements::texts_since(before);
    let mut by_chip = vec![Vec::new(); chips.len()];
    for (index, person) in found {
        by_chip[usize::try_from(index - 1).unwrap()].push(person);
    }
    for people in &mut by_chip {
        people.sort_unstable();
        people.dedup();
    }
    (by_chip, statements)
}

#[tokio::test]
async fn a_mixed_audience_is_the_same_asked_together_or_alone_and_its_statements_do_not_grow_with_its_people()
 {
    let w = World::new().await;
    let a = audience(&w, 2).await;
    let (few, few_texts) = ask(&w, &a.chips, true).await;
    let few_statements = few_texts.len();
    // Who each chip names today: the group's members and not who left it; the owner above, the person given the role and the
    // administrator for a role, and not who lost it; the people named on the thread and its owner for its viewers.
    assert_eq!(named(&w, &few[0]).await, ["member0", "member1"]);
    assert_eq!(named(&w, &few[1]).await, ["boss", "interactor", "sysadmin"]);
    assert_eq!(named(&w, &few[2]).await, ["boss", "sysadmin"]);
    assert_eq!(
        named(&w, &few[3]).await,
        ["interactor", "maker", "member0", "member1"]
    );
    assert_eq!(named(&w, &few[4]).await, ["interactor"]);
    assert_eq!(
        named(&w, &few[5]).await,
        [
            "boss",
            "interactor",
            "leaver",
            "lostrole",
            "maker",
            "member0",
            "member1",
            "sysadmin"
        ]
    );

    // Each chip alone answers what it answers among the others, in a page and by itself.
    for (position, chip) in a.chips.iter().enumerate() {
        for in_a_page in [true, false] {
            let (alone, _) = ask(&w, std::slice::from_ref(chip), in_a_page).await;
            assert_eq!(
                alone[0], few[position],
                "chip {position}: {chip:?} (in a page: {in_a_page})"
            );
        }
    }
    assert_eq!(
        ask(&w, &a.chips, false).await.0,
        few,
        "a page and a connection by itself find the same people"
    );

    let mut expected_group = a.members.clone();
    expected_group.sort_unstable();
    assert_eq!(few[0], expected_group);
    assert!(!few[0].contains(&a.removed_from_group));
    assert!(!few[1].contains(&a.removed_role) && !few[2].contains(&a.removed_role));

    // Many more people in the group: the answers follow the same rule, and a page reads them in the same statements.
    let mut conn = w.conn().await;
    let mut more = Vec::new();
    for number in 0..14 {
        let member = w.member(&format!("later{number}")).await;
        add_to_group(&mut conn, a.group, member).await.unwrap();
        more.push(member);
    }
    drop(conn);
    let (many, many_texts) = ask(&w, &a.chips, true).await;
    let many_statements = many_texts.len();
    let later = more.clone();
    let mut expected_group = [a.members.clone(), more].concat();
    expected_group.sort_unstable();
    assert_eq!(many[0], expected_group);
    assert_eq!(
        [&many[1], &many[2], &many[4]],
        [&few[1], &few[2], &few[4]],
        "who holds a role, or is a person, is not moved by who joined the group"
    );
    let mut seen_by_the_group = [few[3].clone(), later.clone()].concat();
    seen_by_the_group.sort_unstable();
    assert_eq!(
        many[3], seen_by_the_group,
        "the thread's viewers include the group's members"
    );
    let mut members_of_the_org = [few[5].clone(), later].concat();
    members_of_the_org.sort_unstable();
    assert_eq!(many[5], members_of_the_org, "so does the org's people");
    let (by_itself, by_itself_texts) = ask(&w, &a.chips, false).await;
    assert_eq!(by_itself, many);
    eprintln!(
        "the mixed audience in a page: {few_statements} statements for {} people in the group, {many_statements} for {}; by itself on a connection {}",
        a.members.len(),
        expected_group.len(),
        by_itself_texts.len()
    );
    assert!(
        many_statements <= few_statements,
        "{many_statements} statements for {} people in the group, but {few_statements} for {}: {many_texts:#?}",
        expected_group.len(),
        a.members.len(),
    );
    assert!(
        many_statements <= AUDIENCE_IN_A_PAGE && by_itself_texts.len() <= AUDIENCE_IN_A_PAGE,
        "{many_statements} statements in a page and {} by itself for a mixed audience of {} people: {many_texts:#?}",
        by_itself_texts.len(),
        expected_group.len()
    );
}

/// The most statements the mixed audience above may take, in a page or by itself, whatever the number of people in it
/// (it took 153 in a page and 311 by itself for sixteen people in the group). A budget only moves down.
const AUDIENCE_IN_A_PAGE: usize = 14;
