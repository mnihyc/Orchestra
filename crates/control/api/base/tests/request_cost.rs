//! What a request costs the server, told by the answer itself: every answer carries `Server-Timing` with the whole
//! time, the database's part and its statement count, and the machine round trips; and the five requests a person
//! waits on print what they issue (`route … statements=N db_ms=… total_ms=…`, medians of ten calls).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]

mod places;
mod rig;
mod support;

use orch_api_contract::access::PermissionPageGet;
use orch_api_contract::binding::{
    EnvironmentChoice, NodeBindingOptionsGet, NodeBindingOptionsGetQuery,
};
use orch_api_contract::chats::{NodeChatOpeningGet, NodeChatOpeningGetQuery};
use orch_api_contract::documents::{InlineRefKind, ReferencePreviewGet, ReferencePreviewQuery};
use orch_api_contract::environment::{
    EnvironmentGet, EnvironmentSyncGet, EnvironmentSyncGetQuery, EnvironmentUpdate,
    EnvironmentUpdateBody,
};
use orch_api_contract::nodes::{CreateThread, CreateThreadBinding, NodeKind, ThreadCreate};
use orch_api_contract::settings::{NodeSettingSet, NodeSettingSetBody, ThreadParameterGet};
use orch_api_contract::threads::{
    ContentPart, Delivery, ThreadInputCreate, ThreadInputCreateBody, ThreadLimitsGet,
    ThreadLimitsGetQuery, ThreadOpeningGet, ThreadOpeningGetQuery, ThreadOutlineGet,
    ThreadOutlineGetQuery,
};
use orch_types::Id;
use rig::{MODEL, Scene};
use serde_json::json;
use tracing_subscriber::layer::SubscriberExt;

/// One answer's `Server-Timing`, read.
#[derive(Debug, Clone, Copy)]
struct Timing {
    total_ms: f64,
    db_ms: f64,
    statements: u64,
    machine_ms: f64,
    round_trips: u64,
    bytes: usize,
}

/// The statements of one answer, as `Server-Timing` lists them: first words and milliseconds.
fn statements_of(reply: &orch_api_core::testing::RawReply) -> Vec<(String, f64)> {
    let header = reply
        .headers
        .get("server-timing")
        .unwrap()
        .to_str()
        .unwrap();
    let pieces: Vec<&str> = header.split('"').collect();
    let mut out = Vec::new();
    for pair in pieces.chunks(2) {
        let [before, words] = pair else { continue };
        // `before` ends with `, s<N>;dur=<ms>;desc=`: the statement metrics are the ones named s<N>.
        let Some(metric) = before.rsplit(", ").next() else {
            continue;
        };
        let mut fields = metric.split(';');
        let name = fields.next().unwrap_or("");
        if !(name.starts_with('s')
            && name[1..].chars().all(|c| c.is_ascii_digit())
            && name.len() > 1)
        {
            continue;
        }
        let dur = fields
            .next()
            .and_then(|d| d.strip_prefix("dur="))
            .and_then(|d| d.parse().ok());
        if let Some(dur) = dur {
            out.push(((*words).to_owned(), dur));
        }
    }
    out
}

/// Prints the bytes of an answer by member, two levels down for lists of objects (a list's members are summed by name).
fn sizes(label: &str, value: &serde_json::Value, depth: usize) {
    let Some(members) = value.as_object() else {
        return;
    };
    let mut rows: Vec<(String, usize)> = members
        .iter()
        .map(|(key, member)| (key.clone(), member.to_string().len()))
        .collect();
    rows.sort_by_key(|b| std::cmp::Reverse(b.1));
    for (key, bytes) in rows.iter().take(14) {
        println!("bytes {label}.{key} {bytes}");
    }
    if depth == 0 {
        return;
    }
    for (key, member) in members {
        match member {
            serde_json::Value::Array(items)
                if items.iter().all(serde_json::Value::is_object) && !items.is_empty() =>
            {
                let mut by: std::collections::BTreeMap<String, usize> = Default::default();
                for item in items {
                    for (inner, v) in item.as_object().unwrap() {
                        *by.entry(inner.clone()).or_default() += v.to_string().len();
                    }
                }
                let mut by: Vec<_> = by.into_iter().collect();
                by.sort_by_key(|b| std::cmp::Reverse(b.1));
                for (inner, bytes) in by.iter().take(8) {
                    println!(
                        "bytes {label}.{key}[].{inner} {bytes} (over {} items)",
                        items.len()
                    );
                }
            }
            serde_json::Value::Object(_) => sizes(&format!("{label}.{key}"), member, 0),
            _ => {}
        }
    }
}

/// Prints what one call of the route issued: the same first words together, by the time they took (largest first).
fn explain(route: &str, reply: &orch_api_core::testing::RawReply) {
    let mut by_statement: std::collections::BTreeMap<String, (usize, f64)> = Default::default();
    let mut by_caller: std::collections::BTreeMap<String, (usize, f64)> = Default::default();
    for (words, ms) in statements_of(reply) {
        let (statement, chain) = words.split_once(" | ").unwrap_or((words.as_str(), ""));
        let nearest = chain.split(" < ").take(5).collect::<Vec<_>>().join(" < ");
        for (map, key) in [
            (&mut by_statement, statement),
            (&mut by_caller, nearest.as_str()),
        ] {
            let entry = map.entry(key.to_owned()).or_default();
            entry.0 += 1;
            entry.1 += ms;
        }
    }
    for (kind, map) in [("statement", by_statement), ("caller", by_caller)] {
        let mut rows: Vec<_> = map.into_iter().collect();
        rows.sort_by(|a, b| b.1.1.total_cmp(&a.1.1));
        for (words, (count, ms)) in rows.into_iter().take(40) {
            println!("{kind} {route} x{count} {ms:.2}ms {words}");
        }
    }
}

fn install_statement_counting() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let subscriber =
            tracing_subscriber::registry().with(orch_telemetry::database::statements_layer());
        tracing::subscriber::set_global_default(subscriber)
            .expect("no other subscriber in this program");
    });
}

fn timing(reply: &orch_api_core::testing::RawReply) -> Timing {
    let header = reply
        .headers
        .get("server-timing")
        .expect("every answer carries Server-Timing")
        .to_str()
        .unwrap()
        .to_owned();
    let metric = |name: &str| -> (f64, u64) {
        let part = header
            .split(", ")
            .find(|part| part.starts_with(&format!("{name};")))
            .unwrap_or_else(|| panic!("{name} in {header}"));
        let dur = part
            .split(';')
            .find_map(|piece| piece.strip_prefix("dur="))
            .unwrap()
            .parse()
            .unwrap();
        let count = part
            .split('"')
            .nth(1)
            .and_then(|desc| desc.split(' ').next())
            .and_then(|n| n.parse().ok())
            .unwrap_or(0);
        (dur, count)
    };
    let (total_ms, _) = metric("total");
    let (db_ms, statements) = metric("db");
    let (machine_ms, round_trips) = metric("machine");
    Timing {
        total_ms,
        db_ms,
        statements,
        machine_ms,
        round_trips,
        bytes: reply.raw.len(),
    }
}

/// Prints the median of `runs`, by total time, with the median of the statement counts of all of them. A first
/// call fills what the later ones find in place and costs a score of statements more; which call lands in the middle
/// by time is the runner's noise, and a count read from it says nothing of what the route costs once it is warm.
fn report(route: &str, mut runs: Vec<Timing>) -> Timing {
    let mut counts: Vec<u64> = runs.iter().map(|run| run.statements).collect();
    println!("route {route} statements per call, in the order of the calls: {counts:?}");
    counts.sort_unstable();
    runs.sort_by(|a, b| a.total_ms.total_cmp(&b.total_ms));
    let median = Timing {
        statements: counts[counts.len() / 2],
        ..runs[runs.len() / 2]
    };
    println!(
        "route {route} statements={} db_ms={:.1} total_ms={:.1} machine_round_trips={} machine_ms={:.1} bytes={}",
        median.statements,
        median.db_ms,
        median.total_ms,
        median.round_trips,
        median.machine_ms,
        median.bytes
    );
    median
}

/// Calls a route ten times for the median (the statements are not listed then), and once more with the listing on, for what
/// its statements are and who asked for them.
/// The median number of statements stays within `bound`: what each route was brought to, with a few percent over.
async fn measure<F, Fut>(label: &str, bound: u64, mut call: F) -> orch_api_core::testing::RawReply
where
    F: FnMut(usize) -> Fut,
    Fut: std::future::Future<Output = orch_api_core::testing::RawReply>,
{
    orch_telemetry::cost::list_statements(false);
    let mut runs = Vec::new();
    for n in 0..10 {
        let reply = call(n).await;
        assert!(reply.status.is_success(), "{label}: {:?}", reply.raw);
        runs.push(timing(&reply));
    }
    let median = report(label, runs);
    // Every route is measured and printed before the first overrun fails the program.
    if median.statements > bound {
        OVERRUNS.lock().unwrap().push(format!(
            "{label} issued {} statements, more than the {bound} it was brought to",
            median.statements
        ));
    }
    orch_telemetry::cost::list_statements(true);
    let reply = call(10).await;
    orch_telemetry::cost::list_statements(false);
    assert!(reply.status.is_success(), "{label}: {:?}", reply.raw);
    explain(label, &reply);
    reply
}

static OVERRUNS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

async fn options(s: &Scene, detail: Option<&str>) -> orch_api_core::testing::RawReply {
    s.rig
        .world
        .app
        .call(NodeBindingOptionsGet, &[&s.tree.topic.base.id])
        .token(&s.ada.token)
        .query(&NodeBindingOptionsGetQuery {
            environment_id: Some(s.on.environment),
            detail: detail.map(str::to_owned),
            ..Default::default()
        })
        .send_bytes()
        .await
}

#[tokio::test(flavor = "multi_thread")]
async fn every_answer_carries_its_cost_and_the_five_waited_requests_print_theirs() {
    install_statement_counting();
    let s = Scene::new().await;
    let app = &s.rig.world.app;
    let token = &s.ada.token;
    let topic = s.tree.topic.base.id;
    let thread = s.thread().await.base.id;

    // The header is there, and its parts add up: the database's time is within the whole, and a read that
    // touches the database counts statements.
    let first = app
        .call(NodeBindingOptionsGet, &[&topic])
        .token(token)
        .query(&NodeBindingOptionsGetQuery::default())
        .send_bytes()
        .await;
    let seen = timing(&first);
    assert!(seen.statements > 0, "{seen:?}");
    assert!(seen.db_ms <= seen.total_ms + 0.5, "{seen:?}");
    assert!(seen.machine_ms <= seen.total_ms + 0.5, "{seen:?}");

    let reply = measure("GET /nodes/{topic}/binding/options", 305, |_| {
        options(&s, None)
    })
    .await;
    let answer: serde_json::Value = serde_json::from_slice(&reply.raw).unwrap();
    sizes("options", &answer, 1);
    if let Some(providers) = answer["providers"].as_array() {
        for provider in providers {
            sizes("options.provider", provider, 1);
        }
    }
    measure(
        "GET /nodes/{topic}/binding/options?detail=choice",
        230,
        |_| options(&s, Some("choice")),
    )
    .await;

    for (key, values) in [
        ("approval.mode", ["on_request", "auto"]),
        ("sandbox.mode", ["read_only", "workspace"]),
    ] {
        measure(&format!("PUT /nodes/{{thread}}/settings/{key}"), 330, |n| {
            app.call(NodeSettingSet, &[&thread, &key])
                .token(token)
                .body(&NodeSettingSetBody {
                    model_choice: None,
                    value: json!(values[n % 2]),
                    locked: None,
                    expected_revision: None,
                })
                .send_bytes()
        })
        .await;
    }

    measure("POST /topics/{id}/threads", 425, |n| {
        app.call(ThreadCreate, &[&topic])
            .token(token)
            .body(&CreateThread {
                name: Some(format!("cost {n}")),
                binding: Some(CreateThreadBinding {
                    agent_id: s.on.agent,
                    provider_id: s.on.provider,
                    arrangement: None,
                    pool_id: None,
                }),
                model: Some(MODEL.to_owned()),
                environment: Some(EnvironmentChoice::Use(s.on.environment)),
                directory: Some("web".to_owned()),
                ..CreateThread::default()
            })
            .send_bytes()
    })
    .await;

    measure("POST /threads/{id}/inputs", 102, |n| {
        app.call(ThreadInputCreate, &[&thread])
            .token(token)
            .body(&ThreadInputCreateBody {
                draft_sent: false,
                plan: false,
                content: vec![ContentPart::Text {
                    text: format!("send {n}"),
                }],
                delivery: Delivery::Queue,
                client_id: format!("cost-{n}"),
                bypass: None,
                native_action: None,
            })
            .send_bytes()
    })
    .await;

    // A change of an environment reads the authority once per attempt, as the three routes before it do.
    let environment = s.on.environment;
    measure("PATCH /environments/{id}", 485, |n| async move {
        let current = app
            .call(EnvironmentGet, &[&environment])
            .token(token)
            .send()
            .await
            .ok();
        app.call(EnvironmentUpdate, &[&environment])
            .token(token)
            .body(&EnvironmentUpdateBody {
                name: Some(format!("cost environment {n}")),
                config: None,
                data_sources: None,
                remote_write: None,
                terminal: None,
                browser: None,
                vnc: None,
                home_node_id: None,
                expected_revision: current.revision,
            })
            .send_bytes()
            .await
    })
    .await;

    // The reads a thread's page makes as it opens, each asked alone: what they issue and who asks for it. They
    // are listed here before any of them is brought down, so they carry no bound yet.
    const UNBOUND: u64 = u64::MAX;
    measure("GET /threads/{id}/opening", UNBOUND, |_| {
        app.call(ThreadOpeningGet, &[&thread])
            .token(token)
            .query(&ThreadOpeningGetQuery::default())
            .send_bytes()
    })
    .await;
    measure("GET /nodes/{thread}/permissions", 180, |_| {
        app.call(PermissionPageGet, &[&"nodes", &thread])
            .token(token)
            .send_bytes()
    })
    .await;
    measure("GET /nodes/{thread}/chat-opening", UNBOUND, |_| {
        app.call(NodeChatOpeningGet, &[&thread])
            .token(token)
            .query(&NodeChatOpeningGetQuery {
                scope: Some(NodeKind::Thread),
                limit: Some(100),
                ..Default::default()
            })
            .send_bytes()
    })
    .await;
    // The chat a topic's page opens beside its threads.
    measure("GET /nodes/{topic}/chat-opening", UNBOUND, |_| {
        app.call(NodeChatOpeningGet, &[&topic])
            .token(token)
            .query(&NodeChatOpeningGetQuery {
                scope: Some(NodeKind::Thread),
                limit: Some(100),
                ..Default::default()
            })
            .send_bytes()
    })
    .await;
    measure("GET /threads/{id}/parameters", UNBOUND, |_| {
        app.call(ThreadParameterGet, &[&thread])
            .token(token)
            .send_bytes()
    })
    .await;
    measure("GET /threads/{id}/limits", UNBOUND, |_| {
        app.call(ThreadLimitsGet, &[&thread])
            .token(token)
            .query(&ThreadLimitsGetQuery::default())
            .send_bytes()
    })
    .await;
    measure("GET /threads/{id}/outline", UNBOUND, |_| {
        app.call(ThreadOutlineGet, &[&thread])
            .token(token)
            .query(&ThreadOutlineGetQuery::default())
            .send_bytes()
    })
    .await;
    measure("GET /environments/{id}/sync", 104, |_| {
        app.call(EnvironmentSyncGet, &[&environment])
            .token(token)
            .query(&EnvironmentSyncGetQuery::default())
            .send_bytes()
    })
    .await;
    // The card of a file a message names, with the environment's machine away: the checks of who may see the
    // file, without a round trip to the machine.
    sqlx::query("UPDATE environments SET status='offline' WHERE id=$1")
        .bind(environment)
        .execute(s.rig.db.pool())
        .await
        .unwrap();
    measure(
        "GET /references/preview?kind=environment_file",
        UNBOUND,
        |_| {
            app.call(ReferencePreviewGet, &[])
                .token(token)
                .query(&ReferencePreviewQuery {
                    kind: InlineRefKind::EnvironmentFile,
                    id: environment,
                    block: None,
                    turn: None,
                    message: None,
                    path: Some("src/auth.rs".to_owned()),
                    line: None,
                })
                .send_bytes()
        },
    )
    .await;
    let overruns = OVERRUNS.lock().unwrap();
    assert!(overruns.is_empty(), "{overruns:#?}");
}

/// One part of a composed opening: the path asked, when its line arrived, its size, and the cost its line tells.
struct Part {
    read: String,
    at_ms: f64,
    bytes: usize,
    statements: u64,
    db_ms: f64,
}

/// One composed opening of `reads` with the browser's cookie: the time to its first byte and to its last, and each part
/// as it arrived.
async fn opened(world: &support::World, cookie: &str, reads: &[String]) -> (f64, f64, Vec<Part>) {
    use futures::StreamExt as _;
    use orch_api_contract::auth::AuthSessionOpen;
    use orch_api_contract::common::CSRF_HEADER;
    let query = form_urlencoded::Serializer::new(String::new())
        .extend_pairs(reads.iter().map(|read| ("read", read)))
        .finish();
    let start = std::time::Instant::now();
    let response = world
        .app
        .call(AuthSessionOpen, &[])
        .raw_query(&query)
        .header(CSRF_HEADER, "1")
        .header("cookie", cookie)
        .send_response()
        .await;
    assert_eq!(response.status().as_u16(), 200);
    let mut body = response.into_body().into_data_stream();
    let mut raw = Vec::new();
    let mut first = None;
    let mut arrived = Vec::new();
    while let Some(chunk) = body.next().await {
        raw.extend_from_slice(&chunk.unwrap());
        first.get_or_insert_with(|| start.elapsed().as_secs_f64() * 1000.0);
        let complete = raw.iter().filter(|byte| **byte == b'\n').count();
        arrived.resize(complete, start.elapsed().as_secs_f64() * 1000.0);
    }
    let total = start.elapsed().as_secs_f64() * 1000.0;
    let lines: Vec<serde_json::Value> = raw
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect();
    assert_eq!(lines.len(), reads.len() + 1);
    let parts = lines[1..]
        .iter()
        .zip(&arrived[1..])
        .map(|(line, at)| {
            assert_eq!(line["status"], "ready", "{line}");
            let timing = line["timing"].as_str().expect("a part tells its cost");
            let metric = |name: &str| {
                timing
                    .split(", ")
                    .find(|part| part.starts_with(&format!("{name};")))
                    .unwrap()
                    .to_owned()
            };
            let db = metric("db");
            Part {
                read: reads[usize::try_from(line["read"].as_u64().unwrap()).unwrap()].clone(),
                at_ms: *at,
                bytes: line["data"].to_string().len(),
                statements: db
                    .split('"')
                    .nth(1)
                    .and_then(|desc| desc.split(' ').next())
                    .and_then(|n| n.parse().ok())
                    .unwrap(),
                db_ms: db
                    .split(';')
                    .find_map(|piece| piece.strip_prefix("dur="))
                    .unwrap()
                    .parse()
                    .unwrap(),
            }
        })
        .collect();
    (first.unwrap_or(total), total, parts)
}

/// Prints one page's composed opening, five times after a first: the figures of the run in the middle by its last
/// byte, each part with its statements and database time. Returns that run's last byte, and the statements of all its
/// parts.
async fn page_opening(
    world: &support::World,
    cookie: &str,
    page: &str,
    reads: &[String],
) -> (f64, u64) {
    let _ = opened(world, cookie, reads).await;
    let mut runs = Vec::new();
    for _ in 0..5 {
        runs.push(opened(world, cookie, reads).await);
    }
    runs.sort_by(|a, b| a.1.total_cmp(&b.1));
    let (first, total, mut parts) = runs.swap_remove(2);
    let statements: u64 = parts.iter().map(|part| part.statements).sum();
    let slowest = parts.iter().map(|part| part.at_ms).fold(0.0_f64, f64::max);
    println!(
        "opening page={page} first_byte_ms={first:.1} last_byte_ms={total:.1} parts={} statements={statements} last_part_ms={slowest:.1}",
        parts.len()
    );
    parts.sort_by(|a, b| a.at_ms.total_cmp(&b.at_ms));
    for part in &parts {
        println!(
            "part page={page} at_ms={:.1} statements={} db_ms={:.1} bytes={} read={}",
            part.at_ms,
            part.statements,
            part.db_ms,
            part.bytes,
            part.read.split('?').next().unwrap_or(&part.read)
        );
    }
    (total, statements)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_first_reads_of_a_page_come_in_one_opening_and_each_part_tells_what_it_cost() {
    install_statement_counting();
    let s = Scene::for_requests_on(32).await;
    let world = &s.rig.world;
    let (org, project, topic) = (
        s.tree.org.base.id,
        s.tree.project.base.id,
        s.tree.topic.base.id,
    );
    let thread = s.thread().await.base.id;
    let (provider, environment) = (s.on.provider, s.on.environment);
    let today = world.now().date_naive();
    let from = today - chrono::Days::new(4);
    let names = format!(
        "/search/names?kinds=org%2Cproject%2Ctopic%2Cthread%2Cdocument&limit=10&org_id={org}"
    );
    // The left bar's reads: the org's first page also names the kinds it opens; the pages of a project and of a topic ask
    // only for their own children.
    let tree = |parent: Id| {
        let opens = if parent == org {
            "&open_kinds=org%2Cproject"
        } else {
            ""
        };
        format!("/orgs/{org}/tree?sort=navigation&locale=en&parent_id={parent}{opens}")
    };
    let left_bar = |place: Id| {
        vec![
            format!("/orgs/{org}/tree?path_to={place}"),
            tree(org),
            tree(project),
            tree(topic),
            format!("/nodes/{org}/settings"),
        ]
    };
    let shell = "/me/bootstrap".to_owned();
    let mut thread_reads = vec![
        shell.clone(),
        format!("/threads/{thread}/opening"),
        format!("/providers/{provider}"),
        format!("/nodes/{thread}/permissions"),
        format!("/environments/{environment}/sync"),
        format!("/threads/{thread}/outline?limit=200&projection_revision=1"),
        names.clone(),
    ];
    thread_reads.extend(left_bar(thread));
    let mut topic_reads = vec![
        shell.clone(),
        format!("/topics/{topic}/input-schedules"),
        format!(
            "/everything?scope=mine&show_archived=true&parent={topic}&kinds=thread&sort=created&direction=asc&limit=50"
        ),
        format!("/nodes/{topic}/chat-opening?scope=thread&limit=100"),
        format!(
            "/nodes/{topic}/overview?from={from}&to={today}&breakdowns=person%2Cmodel&limit=10"
        ),
        names.clone(),
        format!("/nodes/{topic}/binding/options?environment_new=false&host_auto=false"),
    ];
    topic_reads.extend(left_bar(topic));
    let providers_reads = vec![
        shell.clone(),
        "/everything?scope=mine&parent=resources&kinds=provider&resource_rows=true&resource_view=usable&sort=name&direction=asc&limit=50".to_owned(),
        "/harness-kinds".to_owned(),
    ];
    let cookie = world.sign_in(&s.ada.person).await.browser();
    let mut figures = Vec::new();
    for (page, reads) in [
        ("thread", &thread_reads),
        ("topic", &topic_reads),
        ("providers", &providers_reads),
    ] {
        figures.push((page, page_opening(world, &cookie, page, reads).await));
    }
    // Management: a system administrator's browser with As admin on, for the reads the page asks first.
    let root = places::admin(world, "system-admin").await;
    let signed = world.sign_in(&root.person).await;
    world
        .app
        .call(orch_api_contract::auth::MeAdminModeSet, &[])
        .token(&signed.result.access_token)
        .body(&orch_api_contract::auth::AdminModeSetBody { as_admin: true })
        .send()
        .await
        .ok();
    let to = world
        .now()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let since = (world.now() - chrono::Duration::hours(24))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let management_reads = vec![
        shell,
        names,
        "/admin/installation-records".to_owned(),
        format!(
            "/admin/metrics?name=threads&name=turns_total&name=turn_seconds&name=link_sessions&name=outbox_pending&name=turns_waiting&name=blob_store_bytes&name=blob_store_free_bytes&from={since}&to={to}"
        ),
        "/admin/settings".to_owned(),
        "/admin/system".to_owned(),
        tree(org),
        format!("/nodes/{org}/settings"),
        "/admin/server-update".to_owned(),
    ];
    figures.push((
        "management",
        page_opening(world, &signed.browser(), "management", &management_reads).await,
    ));
    for (page, (total, statements)) in &figures {
        println!("figure page={page} last_byte_ms={total:.1} statements={statements}");
    }
    // What the first reads of a page issue together, as they were brought to, with a few percent over.
    for (page, bound) in [("thread", 790), ("topic", 855)] {
        let statements = figures
            .iter()
            .find(|(name, _)| *name == page)
            .map(|(_, (_, statements))| *statements)
            .unwrap();
        assert!(
            statements <= bound,
            "the first reads of the {page} page issued {statements} statements, more than the {bound} they were brought to"
        );
    }
}

async fn make_thread(
    s: &Scene,
    topic: Id,
    name: String,
) -> (orch_api_core::testing::RawReply, f64) {
    let start = std::time::Instant::now();
    let reply = s
        .rig
        .world
        .app
        .call(ThreadCreate, &[&topic])
        .token(&s.ada.token)
        .body(&CreateThread {
            name: Some(name),
            binding: Some(CreateThreadBinding {
                agent_id: s.on.agent,
                provider_id: s.on.provider,
                arrangement: None,
                pool_id: None,
            }),
            model: Some(MODEL.to_owned()),
            environment: Some(EnvironmentChoice::Use(s.on.environment)),
            directory: Some("web".to_owned()),
            ..CreateThread::default()
        })
        .send_bytes()
        .await;
    (reply, start.elapsed().as_secs_f64() * 1000.0)
}

/// What the statements waiting for a lock were, sampled while `work` runs: the statement and what it waited for,
/// with how many samples found it so.
async fn lock_waits<T>(
    url: &str,
    work: impl std::future::Future<Output = T>,
) -> (T, Vec<(String, usize)>) {
    use sqlx::Connection as _;
    let mut watcher = sqlx::PgConnection::connect(url).await.unwrap();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen = std::sync::Arc::clone(&stop);
    let sampler = tokio::spawn(async move {
        let mut found: std::collections::BTreeMap<String, usize> = Default::default();
        while !seen.load(std::sync::atomic::Ordering::Relaxed) {
            let rows: Vec<(String, String, String)> = sqlx::query_as(
                "SELECT left(regexp_replace(a.query,'\\s+',' ','g'),70),
                        COALESCE((SELECT string_agg(DISTINCT l.locktype||' '||l.mode,', ') FROM pg_locks l
                                   WHERE l.pid=a.pid AND NOT l.granted),''),
                        a.wait_event
                   FROM pg_stat_activity a
                  WHERE a.datname=current_database() AND a.pid<>pg_backend_pid() AND a.wait_event_type='Lock'",
            )
            .fetch_all(&mut watcher)
            .await
            .unwrap_or_default();
            for (query, kind, event) in rows {
                *found
                    .entry(format!("{event} | {kind} | {query}"))
                    .or_default() += 1;
            }
            tokio::time::sleep(std::time::Duration::from_millis(15)).await;
        }
        found
    });
    let done = work.await;
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let mut found: Vec<_> = sampler.await.unwrap().into_iter().collect();
    found.sort_by_key(|row| std::cmp::Reverse(row.1));
    (done, found)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn threads_made_at_once_in_one_topic_all_succeed_and_none_waits_for_the_others() {
    install_statement_counting();
    let s = Scene::for_requests_on(32).await;
    let topic = s.tree.topic.base.id;
    // One alone, as the others are measured against.
    let mut alone = Vec::new();
    for n in 0..3 {
        let (reply, ms) = make_thread(&s, topic, format!("alone {n}")).await;
        assert!(reply.status.is_success(), "{:?}", reply.raw);
        alone.push(ms);
    }
    println!("creation alone_ms={alone:.1?}");
    // Six at once, three times: what each answered and how long it took.
    let mut failures = Vec::new();
    let mut slowest = 0.0_f64;
    for round in 0..3 {
        let url = s.rig.world.db.url.clone();
        let (made, waits) = lock_waits(&url, async {
            futures::future::join_all(
                (0..6).map(|n| make_thread(&s, topic, format!("at once {round}-{n}"))),
            )
            .await
        })
        .await;
        let line: Vec<String> = made
            .iter()
            .map(|(reply, ms)| format!("{}@{ms:.0}ms", reply.status.as_u16()))
            .collect();
        println!("creation six_at_once round={round} {line:?}");
        for (words, samples) in waits.iter().take(8) {
            println!("creation waits round={round} samples={samples} {words}");
        }
        for (reply, ms) in &made {
            slowest = slowest.max(*ms);
            if !reply.status.is_success() {
                failures.push(
                    String::from_utf8_lossy(&reply.raw)
                        .chars()
                        .take(300)
                        .collect::<String>(),
                );
            }
        }
    }
    println!("creation slowest_of_the_parallel_ms={slowest:.0}");
    assert!(
        failures.is_empty(),
        "{} of 18 failed: {failures:#?}",
        failures.len()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_first_reads_of_four_pages_each_listed_by_what_they_issue() {
    use orch_api_contract::auth::MeBootstrapGet;
    use orch_api_contract::everything::EverythingList;
    use orch_api_contract::input_schedules::TopicInputScheduleList;
    use orch_api_contract::nodes::{NodeOverviewGet, OrgTreeGet};
    use orch_api_contract::resources::{HarnessKindList, ProviderGet};
    use orch_api_contract::search::NameSearchList;
    use orch_api_contract::settings::NodeSettingList;
    install_statement_counting();
    let s = Scene::for_requests_on(32).await;
    let app = &s.rig.world.app;
    let token = &s.ada.token;
    let (org, project, topic) = (
        s.tree.org.base.id,
        s.tree.project.base.id,
        s.tree.topic.base.id,
    );
    let thread = s.thread().await.base.id;
    let today = s.rig.world.now().date_naive();
    let from = today - chrono::Days::new(4);
    const UNBOUND: u64 = u64::MAX;
    macro_rules! part {
        ($label:expr, $endpoint:expr, $params:expr, $query:expr) => {
            part!($label, $endpoint, $params, $query, UNBOUND)
        };
        ($label:expr, $endpoint:expr, $params:expr, $query:expr, $bound:expr) => {
            measure($label, $bound, |_| {
                app.call($endpoint, $params)
                    .token(token)
                    .raw_query($query)
                    .send_bytes()
            })
            .await
        };
    }
    part!("GET /me/bootstrap", MeBootstrapGet, &[], "");
    part!(
        "GET /search/names",
        NameSearchList,
        &[],
        &format!("kinds=org%2Cproject%2Ctopic%2Cthread%2Cdocument&limit=10&org_id={org}"),
        17
    );
    part!(
        "GET /orgs/{id}/tree?path_to=",
        OrgTreeGet,
        &[&org],
        &format!("path_to={thread}")
    );
    part!(
        "GET /orgs/{id}/tree?parent_id=org",
        OrgTreeGet,
        &[&org],
        &format!("sort=navigation&locale=en&parent_id={org}&open_kinds=org%2Cproject"),
        90
    );
    part!(
        "GET /orgs/{id}/tree?parent_id=project",
        OrgTreeGet,
        &[&org],
        &format!("sort=navigation&locale=en&parent_id={project}"),
        45
    );
    part!(
        "GET /nodes/{org}/settings",
        NodeSettingList,
        &[&org],
        "",
        33
    );
    part!(
        "GET /providers/{id}",
        ProviderGet,
        &[&s.on.provider],
        "",
        63
    );
    part!("GET /harness-kinds", HarnessKindList, &[], "");
    part!(
        "GET /everything (providers)",
        EverythingList,
        &[],
        "scope=mine&parent=resources&kinds=provider&resource_rows=true&resource_view=usable&sort=name&direction=asc&limit=50"
    );
    part!(
        "GET /everything (topic's threads)",
        EverythingList,
        &[],
        &format!(
            "scope=mine&show_archived=true&parent={topic}&kinds=thread&sort=created&direction=asc&limit=50"
        )
    );
    part!(
        "GET /topics/{id}/input-schedules",
        TopicInputScheduleList,
        &[&topic],
        ""
    );
    part!(
        "GET /nodes/{topic}/overview",
        NodeOverviewGet,
        &[&topic],
        &format!("from={from}&to={today}&breakdowns=person%2Cmodel&limit=10")
    );
    part!(
        "GET /nodes/{topic}/binding/options (topic page)",
        NodeBindingOptionsGet,
        &[&topic],
        "environment_new=false&host_auto=false"
    );
}

/// Where in one creation the rows that every creation in the topic takes are first written: the statement's place among
/// those the creation issues, and the time that came before it and the time that follows it (what the other creations
/// of the topic wait out, the transaction being open until its last statement).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_thread_creation_says_where_it_takes_the_rows_every_creation_of_its_topic_takes() {
    install_statement_counting();
    let s = Scene::for_requests_on(32).await;
    let topic = s.tree.topic.base.id;
    // The first creation fills what a first call fills.
    let (first, _) = make_thread(&s, topic, "first".to_owned()).await;
    assert!(first.status.is_success(), "{:?}", first.raw);
    orch_telemetry::cost::list_statements(true);
    let (reply, ms) = make_thread(&s, topic, "listed".to_owned()).await;
    orch_telemetry::cost::list_statements(false);
    assert!(reply.status.is_success(), "{:?}", reply.raw);
    let all = statements_of(&reply);
    let total: f64 = all.iter().map(|(_, ms)| ms).sum();
    let place = |needle: &str| all.iter().position(|(words, _)| words.contains(needle));
    println!(
        "creation statements={} database_ms={total:.1} request_ms={ms:.1}",
        all.len()
    );
    for (what, needle) in [
        (
            "first permission entry written",
            "INSERT INTO permission_entries",
        ),
        (
            "a node stamped (row lock of the node, topic counter)",
            "WITH node AS MATERIALIZED",
        ),
        ("first setting written", "INSERT INTO settings"),
        (
            "first thread row read after the thread exists",
            "FROM threads",
        ),
    ] {
        match place(needle) {
            Some(at) => {
                let before: f64 = all[..at].iter().map(|(_, ms)| ms).sum();
                println!(
                    "creation phase {what}: statement {} of {}, {before:.1} ms of database time before it, {:.1} ms from it on",
                    at + 1,
                    all.len(),
                    total - before
                );
            }
            None => println!("creation phase {what}: not found"),
        }
    }
    for (n, (words, ms)) in all.iter().enumerate() {
        println!(
            "creation statement {:03} {ms:6.2} ms {}",
            n + 1,
            words.split(" | ").next().unwrap_or(words)
        );
    }
}

/// What a page's first reads cost the first time after a pause: the pool keeps `warm` connections ready (the API's
/// default is eight) and a page's reads run at once, so a page of more reads than that finds some of them on connections
/// the database has not served. Opens the thread page's twelve reads once on a fresh pool for each count, as a person
/// does who comes back to the page.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_first_opening_after_a_pause_finds_its_connections_ready() {
    install_statement_counting();
    for warm in [8_u32, 16] {
        let mut lasts = Vec::new();
        for _ in 0..3 {
            let s = Scene::for_requests_on_warm(32, warm).await;
            let world = &s.rig.world;
            let (org, project, topic) = (
                s.tree.org.base.id,
                s.tree.project.base.id,
                s.tree.topic.base.id,
            );
            let thread = s.thread().await.base.id;
            let (provider, environment) = (s.on.provider, s.on.environment);
            world
                .app
                .app
                .db
                .warm(orch_api_core::first_screens::STATEMENTS)
                .await;
            let tree = |parent: Id| {
                let opens = if parent == org {
                    "&open_kinds=org%2Cproject"
                } else {
                    ""
                };
                format!("/orgs/{org}/tree?sort=navigation&locale=en&parent_id={parent}{opens}")
            };
            let reads = vec![
                "/me/bootstrap".to_owned(),
                format!("/threads/{thread}/opening"),
                format!("/providers/{provider}"),
                format!("/nodes/{thread}/permissions"),
                format!("/environments/{environment}/sync"),
                format!("/threads/{thread}/outline?limit=200&projection_revision=1"),
                format!(
                    "/search/names?kinds=org%2Cproject%2Ctopic%2Cthread%2Cdocument&limit=10&org_id={org}"
                ),
                format!("/orgs/{org}/tree?path_to={thread}"),
                tree(org),
                tree(project),
                tree(topic),
                format!("/nodes/{org}/settings"),
            ];
            let cookie = world.sign_in(&s.ada.person).await.browser();
            let (_, last, _) = opened(world, &cookie, &reads).await;
            lasts.push(last);
        }
        println!("first_opening warm={warm} last_byte_ms={lasts:.1?}");
    }
}
