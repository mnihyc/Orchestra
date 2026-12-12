//! What the connector keeps of a provider's catalogue and of an agent program's interface, counted by the
//! allocator itself: live bytes after each step. Run `cargo test -p orch-connector --test memory_accounting
//! -- --nocapture` and read the lines beginning `MEM`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::print_stderr,
    unsafe_code,
    reason = "a test fails by panicking and reports by printing; a counting allocator is unsafe by its trait"
)]

use orch_agent_contract::discovery::ModelSuggestion;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use url::Url;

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

fn report(what: &str, before: usize) {
    eprintln!("MEM {what}: {} bytes live", live().saturating_sub(before));
}

fn names() -> Vec<String> {
    include_str!("fixtures/openrouter-model-names.txt")
        .lines()
        .map(str::to_owned)
        .collect()
}

fn catalogue(
    sources: &orch_provider_contract::builtins::BuiltinSources,
    names: &[String],
    protocol: &str,
    base: &Url,
) -> Vec<ModelSuggestion> {
    let mut models: Vec<ModelSuggestion> = names
        .iter()
        .map(|name| ModelSuggestion::named(name, None))
        .collect();
    for model in &mut models {
        let projected = sources.endpoint_capabilities(protocol, base, &model.model_name);
        orch_connector_core::sources::endpoints::enrich_with_catalogue(model, projected);
    }
    models
}

/// What a lease of a 400-model catalogue holds while its turn runs: measured 350 KB on a hosted run (before the
/// repair it held every model's whole declarations, 92 MB); the bound is twice that.
const HELD_BOUND: usize = 700 * 1000;
/// What the closed lease holds: measured 40 KB, twice that.
const CLOSED_BOUND: usize = 80 * 1000;
/// The most that discovering a 400-model catalogue holds at once above what it began with: measured 110 MB (228 MB
/// before the repair: the list, a copy of it, a cleaned copy and the typed list together), twice that. Most of it was
/// the typed list, whose every model carried its own copy of the catalogue's declarations; since the list no longer
/// copies them (they are taken from the catalogue at each use) it holds far less, and the bound stays an upper one.
const DISCOVER_PEAK_BOUND: usize = 220 * 1000 * 1000;

fn catalogue_holds() {
    let names = names();
    // What one compiled schema costs, the first (with what a process builds once) and the next ones.
    for (index, schema) in [
        serde_json::json!({"type":"object","properties":{"a":{"type":"string"}}}),
        serde_json::json!({"type":"object","properties":{"b":{"type":"integer"}},"required":["b"]}),
        serde_json::json!({"type":"array","items":{"type":"string","enum":["x","y"]}}),
    ]
    .iter()
    .enumerate()
    {
        let before = live();
        let prepared = orch_types::schema::prepare(schema).unwrap();
        report(&format!("compiled schema {index}"), before);
        std::mem::forget(prepared);
    }
    let before = live();
    let mut sources = orch_provider_builtins::sources().unwrap();
    report(
        "the vendors' built-in sources and their declarations",
        before,
    );
    for (name, declarations) in orch_image_backends::declarations().unwrap() {
        sources.register_capabilities(name, declarations).unwrap();
        report(&format!("  and after registering {name}"), before);
    }
    report("the registry of declarations", before);
    let merged_before = live();
    let merged = sources.capabilities().declarations().clone();
    report("  one copy of its merged declarations", merged_before);
    eprintln!(
        "MEM   the merged declarations are {} bytes of JSON",
        serde_json::to_vec(&merged).unwrap().len()
    );
    drop(merged);

    for (protocol, base) in [
        ("openai-chat", "https://openrouter.ai/api/v1"),
        ("openai-responses", "https://openrouter.ai/api/v1"),
        ("anthropic-messages", "https://openrouter.ai/api"),
    ] {
        let base = Url::parse(base).unwrap();
        let before = live();
        let models = catalogue(&sources, &names, protocol, &base);
        report(&format!("{protocol}: 400 models, typed, as listed"), before);
        let wire = serde_json::to_vec(&models).unwrap();
        eprintln!(
            "MEM {protocol}: the listing is {} bytes of JSON",
            wire.len()
        );
        drop(wire);
        let distinct: std::collections::BTreeSet<String> = models
            .iter()
            .map(|model| serde_json::to_string(&model.parameters).unwrap())
            .collect();
        eprintln!(
            "MEM {protocol}: {} distinct parameter documents among {}",
            distinct.len(),
            models.len()
        );
        // What discovery does with the list, from the endpoints' own read to the cleaned suggestions.
        let started = live();
        PEAK.store(started, Ordering::Relaxed);
        let listed = orch_provider_contract::source::ModelsReport::listed_owned(models);
        let raw = listed
            .models
            .map_or(serde_json::Value::Null, serde_json::Value::Array);
        let clean = orch_connector_core::sources::reports::models_owned(
            raw,
            &[],
            orch_provider_contract::models::UpstreamPolicy::default().whole_limit(),
        )
        .unwrap();
        let peak = PEAK.load(Ordering::Relaxed).saturating_sub(before);
        eprintln!(
            "MEM {protocol}: discovery peak {peak} bytes above the start; cleaned {} models, notes {:?}",
            clean.models.as_ref().map_or(0, Vec::len),
            clean.notes
        );
        assert!(
            peak <= DISCOVER_PEAK_BOUND,
            "discovery held {peak} bytes at once"
        );
        drop(clean);
        report("  after discovery is dropped", before);

        // What a lease keeps of the catalogue while its turn runs.
        let leased = live();
        let models = catalogue(&sources, &names, protocol, &base);
        let mut body: orch_link_contract::commands::LeaseOpen =
            serde_json::from_value(serde_json::json!({
                "lease_id": orch_types::new_id(), "provider_id": orch_types::new_id(),
                "thread_id": orch_types::new_id(), "mode": "forwarded", "protocol": protocol,
                "allowed_models": names
            }))
            .unwrap();
        body.model_parameters = models
            .into_iter()
            .map(|model| (model.model_name, model.parameters))
            .collect();
        let leases = orch_connector_core::leases::Leases::new();
        let lease = leases
            .open(&body, "2026-12-03T12:00:00.000Z".parse().unwrap())
            .unwrap();
        drop(body);
        let held = live().saturating_sub(leased);
        eprintln!("MEM {protocol}: a lease of 400 models holds {held} bytes live");
        assert!(held <= HELD_BOUND, "a lease held {held} bytes");
        assert!(lease.model_parameters(&names[7]).is_some());
        leases.close(lease.id(), "2026-12-03T12:01:00.000Z".parse().unwrap());
        let closed = live().saturating_sub(leased);
        eprintln!("MEM {protocol}: the closed lease holds {closed} bytes live");
        assert!(closed <= CLOSED_BOUND, "a closed lease held {closed} bytes");
    }

    // What the pinned Codex protocol bundles cost when parsed and kept for the life of the process.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../extensions/agents/codex/schema");
    for version in ["0.165.0", "0.167.2"] {
        let text =
            std::fs::read_to_string(root.join(version).join("app-server.schema.json")).unwrap();
        let before = live();
        let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
        eprintln!(
            "MEM codex {version}: {} bytes of text, {} bytes parsed",
            text.len(),
            live() - before
        );
        drop(parsed);
    }
}

#[tokio::test]
async fn what_a_catalogue_and_an_interface_hold() {
    catalogue_holds();
    use orch_connector_core::interface_probe::{OUT, Probe, missing};
    use orch_link_contract::commands::ToolInterface;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../extensions/agents/codex/schema/0.167.2");
    let directory = tempfile::tempdir().unwrap();
    let program = directory.path().join("print-interface.sh");
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\ncp '{}' \"$1/app-server.schema.json\"\n",
            root.join("app-server.schema.json").display()
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let scratch = tempfile::tempdir().unwrap();
    let args = [OUT.to_owned()];
    let names = ["thread/backgroundTerminals/list".to_owned()];
    let probe = Probe {
        args: &args,
        printed: ToolInterface::Schema,
        names: &names,
        timeout: std::time::Duration::from_secs(30),
    };
    let before = live();
    PEAK.store(before, Ordering::Relaxed);
    let answer = missing(
        &program,
        &probe,
        scratch.path(),
        &tokio_util::sync::CancellationToken::new(),
    )
    .await;
    eprintln!(
        "MEM probe of the 0.167.2 bundle answered {answer:?}: peak {} bytes over the start, {} bytes live after",
        PEAK.load(Ordering::Relaxed).saturating_sub(before),
        live().saturating_sub(before)
    );
}
