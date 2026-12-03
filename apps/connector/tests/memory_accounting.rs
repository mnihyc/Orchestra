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

fn catalogue_holds() {
    let names = names();
    let before = live();
    let mut sources = orch_provider_builtins::sources().unwrap();
    for (name, declarations) in orch_image_backends::declarations().unwrap() {
        sources.register_capabilities(name, declarations).unwrap();
    }
    report("the registry of declarations", before);

    for (protocol, base) in [
        ("openai-chat", "https://openrouter.ai/api/v1"),
        ("openai-responses", "https://openrouter.ai/api/v1"),
        ("anthropic-messages", "https://openrouter.ai/api"),
    ] {
        let base = Url::parse(base).unwrap();
        let before = live();
        let mut models: Vec<ModelSuggestion> = names
            .iter()
            .map(|name| ModelSuggestion::named(name, None))
            .collect();
        report(&format!("{protocol}: 400 names"), before);
        for model in &mut models {
            let projected = sources.endpoint_capabilities(protocol, &base, &model.model_name);
            orch_connector_core::sources::endpoints::enrich_with_catalogue(
                model, protocol, projected,
            );
        }
        report(&format!("{protocol}: 400 models, typed, as listed"), before);
        let wire = serde_json::to_vec(&models).unwrap();
        eprintln!(
            "MEM {protocol}: the listing is {} bytes of JSON",
            wire.len()
        );
        let one = serde_json::to_vec(&models[0]).unwrap();
        eprintln!("MEM {protocol}: one model is {} bytes of JSON", one.len());
        let distinct: std::collections::BTreeSet<String> = models
            .iter()
            .map(|model| serde_json::to_string(&model.parameters).unwrap())
            .collect();
        eprintln!(
            "MEM {protocol}: {} distinct parameter documents among {}",
            distinct.len(),
            models.len()
        );
        let after_typed = live();
        let report_value = orch_provider_contract::source::ModelsReport::listed(&models);
        report("  ModelsReport::listed (Json per model)", after_typed);
        let raw = serde_json::to_value(&report_value.models).unwrap();
        report("  and its whole as one Json", after_typed);
        let clean = orch_connector_core::sources::reports::models(&raw, &[]).unwrap();
        report("  and the cleaned models again typed", after_typed);
        eprintln!(
            "MEM {protocol}: cleaned {} models, notes {:?}",
            clean.models.as_ref().map_or(0, Vec::len),
            clean.notes
        );
        drop((report_value, raw, clean));
        report("  after all three dropped", after_typed);
        let _ = std::hint::black_box(&models);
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
