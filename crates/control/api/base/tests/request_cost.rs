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

    let reply = measure("GET /nodes/{topic}/binding/options", 440, |_| {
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
        245,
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
    measure("PATCH /environments/{id}", 545, |n| async move {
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
    measure("GET /nodes/{thread}/permissions", UNBOUND, |_| {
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
    measure("GET /environments/{id}/sync", UNBOUND, |_| {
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
