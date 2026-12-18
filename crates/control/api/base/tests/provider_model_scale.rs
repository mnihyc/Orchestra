//! A provider whose source lists as many models as OpenRouter's (about 800): what the server spends of time and memory to
//! store the list the machine answers with, to page through it, and to add every model of it. Run it alone, as one
//! program, so that the allocator's counts are its own: `cargo test -p orch-api-core --test provider_model_scale --
//! --nocapture`, and read the lines beginning `SCALE`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::print_stderr,
    unsafe_code,
    reason = "a test fails by panicking and reports by printing; a counting allocator is unsafe by its trait"
)]

mod places;
mod resources;
mod support;

use orch_api_contract::resources::{
    CreateProvider, Provider, ProviderCreate, ProviderGet, ProviderModelList,
    ProviderModelSuggestionAccept, ProviderModelSuggestionAcceptBody, ProviderModelSuggestionList,
    ProviderModelSuggestionListQuery, Upstream,
};
use orch_api_core::routes::resources::sealing::install_master_key;
use orch_db::secrets::MasterKey;
use orch_types::Id;
use resources::{answer_discovery, company, machine_forwarding_to, online};
use serde_json::json;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;
use support::{Statements, World};

struct Counting;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call is forwarded unchanged to the system allocator; only counters are touched.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            let live = LIVE.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
            PEAK.fetch_max(live, Ordering::Relaxed);
        }
        pointer
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        unsafe { System.dealloc(pointer, layout) };
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
    }
    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let moved = unsafe { System.realloc(pointer, layout, new_size) };
        if !moved.is_null() {
            if new_size >= layout.size() {
                let live = LIVE.fetch_add(new_size - layout.size(), Ordering::Relaxed)
                    + (new_size - layout.size());
                PEAK.fetch_max(live, Ordering::Relaxed);
            } else {
                LIVE.fetch_sub(layout.size() - new_size, Ordering::Relaxed);
            }
        }
        moved
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn live() -> usize {
    LIVE.load(Ordering::Relaxed)
}

/// What one step took: its time, and how far the live bytes rose above where they stood when it began.
struct Step {
    began: Instant,
    held: usize,
}

fn begin() -> Step {
    let held = live();
    PEAK.store(held, Ordering::Relaxed);
    Step {
        began: Instant::now(),
        held,
    }
}

impl Step {
    fn end(self, what: &str) -> (std::time::Duration, usize) {
        let took = self.began.elapsed();
        let peak = PEAK.load(Ordering::Relaxed).saturating_sub(self.held);
        eprintln!(
            "SCALE {what}: {} ms, peak {} KiB above the start",
            took.as_millis(),
            peak / 1024
        );
        (took, peak)
    }
}

/// The models a vendor lists, as the machine that reads them answers: a name, the name shown, the context the endpoint
/// states, its prices, what the catalogue offers.
fn answered(count: usize) -> serde_json::Value {
    let suggestions: Vec<serde_json::Value> = (0..count)
        .map(|number| {
            json!({
                "model_name": format!("vendor-{}/model-{number:04}", number % 60),
                "display_name": format!("Vendor {}: Model {number:04}", number % 60),
                "listed": true,
                "parameters": {
                    "offered": {
                        "context_max": 32_000 + 1_000 * (number as i64 % 200),
                        "web_search": ["live"],
                        "purposes": ["generation"]
                    },
                    "rate": {
                        "input_per_mtok": "2.5",
                        "output_per_mtok": "10",
                        "cached_input_per_mtok": "1.25"
                    }
                },
                "origins": {
                    "/model_name": "vendor",
                    "/display_name": "vendor",
                    "/parameters/offered/context_max": "vendor",
                    "/parameters/offered/purposes": "vendor",
                    "/parameters/offered/web_search": "catalogue",
                    "/parameters/rate/input_per_mtok": "vendor",
                    "/parameters/rate/output_per_mtok": "vendor",
                    "/parameters/rate/cached_input_per_mtok": "vendor"
                }
            })
        })
        .collect();
    json!({ "suggestions": suggestions })
}

async fn provider(world: &World, who: &places::Who, home: Id, machine: Id) -> Provider {
    world
        .app
        .call(ProviderCreate, &[])
        .token(&who.token)
        .body(&CreateProvider::Api {
            runtime_location: None,
            name: "OpenRouter".to_owned(),
            home_id: home,
            access: None,
            arrangements: None,
            runtime_config: None,
            upstreams: vec![Upstream {
                protocol: "openai-responses".to_owned(),
                base_url: "https://api.example.com/v1".to_owned(),
                options: json!({}),
            }],
            api_key: None,
            secrets: None,
            key_machine_id: Some(machine),
            sources: None,
        })
        .send()
        .await
        .ok()
        .into_full()
        .unwrap()
        .provider
}

#[tokio::test]
async fn a_list_of_eight_hundred_models_is_stored_paged_and_added_within_its_own_size() {
    const MODELS: usize = 800;
    install_master_key(MasterKey::new([7; 32]));
    let world = World::new().await;
    let c = company(&world).await;
    let machine = machine_forwarding_to(&world, c.boss.id(), &["https://api.example.com/v1"]).await;
    let id = provider(&world, &c.boss, c.acme, machine).await.base.id;
    online(&world, machine).await;
    let answer = answered(MODELS);
    eprintln!(
        "SCALE the machine's answer: {} bytes for {MODELS} models",
        serde_json::to_vec(&answer).unwrap().len()
    );

    // The machine is asked, and its answer stored as the provider's list (a refresh of the Models tab).
    let machine_says = answer_discovery(&world, machine, answer);
    let step = begin();
    let first = world
        .app
        .call(ProviderModelSuggestionList, &[&id])
        .token(&c.boss.token)
        .query(&ProviderModelSuggestionListQuery {
            refresh: Some(true),
            ..ProviderModelSuggestionListQuery::default()
        })
        .send()
        .await
        .ok();
    machine_says.await.unwrap();
    step.end("asking the machine and storing its list (first page back)");
    assert_eq!(first.items.len(), 50);

    // A second refresh, with the provider up: what it spends beyond the machine's own answer.
    let machine_says = answer_discovery(&world, machine, answered(MODELS));
    let step = begin();
    let again = world
        .app
        .call(ProviderModelSuggestionList, &[&id])
        .token(&c.boss.token)
        .query(&ProviderModelSuggestionListQuery {
            refresh: Some(true),
            ..ProviderModelSuggestionListQuery::default()
        })
        .send()
        .await
        .ok();
    machine_says.await.unwrap();
    step.end("asking the machine again and storing its list");
    assert_eq!(again.items.len(), 50);

    // The pages of the stored list, as the tab reads them.
    let step = begin();
    let mut cursor = first.next_cursor;
    let mut pages = 1;
    let mut seen = first.items.len();
    while let Some(next) = cursor {
        let page = world
            .app
            .call(ProviderModelSuggestionList, &[&id])
            .token(&c.boss.token)
            .query(&ProviderModelSuggestionListQuery {
                cursor: Some(next),
                ..ProviderModelSuggestionListQuery::default()
            })
            .send()
            .await
            .ok();
        seen += page.items.len();
        pages += 1;
        cursor = page.next_cursor;
    }
    step.end(&format!("reading the other {} pages", pages - 1));
    assert_eq!(seen, MODELS);

    // Every model of the list is added, from the list the provider keeps.
    let names: Vec<String> = (0..MODELS)
        .map(|number| format!("vendor-{}/model-{number:04}", number % 60))
        .collect();
    let step = begin();
    let (added, reads) = Statements::reads(
        world
            .app
            .call(ProviderModelSuggestionAccept, &[&id])
            .token(&c.boss.token)
            .body(&ProviderModelSuggestionAcceptBody { model_names: names })
            .send(),
    )
    .await;
    step.end("adding all of them");
    eprintln!(
        "SCALE adding all of them took {} statements and read {} rows",
        reads.statements, reads.rows
    );
    eprintln!(
        "SCALE the answer to adding all of them is {} bytes",
        added.raw.len()
    );
    // What changed, by what names it: not the models again, and not the provider's own list in the answer.
    assert!(
        added.raw.len() < 500 * 1000,
        "the answer to adding {MODELS} models was {} bytes",
        added.raw.len()
    );
    let accepted = added
        .ok()
        .into_full()
        .expect("the ordinary caller receives the full acceptance");
    assert_eq!(accepted.added.len(), MODELS);
    assert_eq!(accepted.provider.models_count, MODELS as i64);
    assert_eq!(accepted.provider.models.len(), 50, "a page of the list");
    // What the request reads is the models it adds and the few rows around them, never the list again for each model.
    assert!(
        reads.rows <= 8 * MODELS as u64,
        "adding {MODELS} models read {} rows",
        reads.rows
    );
    assert!(
        reads.statements <= 2 * MODELS + 100,
        "adding {MODELS} models took {} statements",
        reads.statements
    );
    // The provider's own page, which lists its models.
    let step = begin();
    let page = world
        .app
        .call(ProviderGet, &[&id])
        .token(&c.boss.token)
        .send()
        .await;
    eprintln!("SCALE the provider's own page is {} bytes", page.raw.len());
    assert!(
        page.raw.len() < 600 * 1000,
        "the provider's own page was {} bytes for {MODELS} models",
        page.raw.len()
    );
    let own = page.ok();
    assert_eq!((own.models_count, own.models.len()), (MODELS as i64, 50));
    assert_eq!(
        own.model_groups
            .iter()
            .map(|group| group.models)
            .sum::<i64>(),
        0,
        "the added models are in no group"
    );
    step.end("reading the provider's own page");
    let saved = world
        .app
        .call(ProviderModelList, &[&id])
        .token(&c.boss.token)
        .query(&orch_api_contract::common::CollectionQuery {
            limit: Some(1000),
            ..Default::default()
        })
        .send()
        .await
        .ok()
        .items;
    assert_eq!(saved.len(), MODELS);
}
