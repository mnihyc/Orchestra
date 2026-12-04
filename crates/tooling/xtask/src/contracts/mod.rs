//! Contract artifacts and implementer help generated from the authored Rust contracts.
//!
//! `cargo xtask contracts` writes what other parts are generated from the
//! contract crates: OpenAPI, browser types, the full UI operation fixture, settings help
//! and provider interface pages/schemas/examples.

pub mod check;
pub mod openapi;
pub mod providers;
pub mod settings;
pub mod token_operations;
pub mod typescript;

use std::path::Path;

/// Generates the contract artifacts under `root`; with `check`, generates
/// them elsewhere and compares.
pub fn run(root: &Path, check: bool) -> Result<(), String> {
    let committed_openapi = root.join("docs/openapi.json");
    let committed_types = root.join("frontend/src/generated/api-types.ts");
    let committed_settings = root.join("frontend/src/generated/settings-registry.ts");
    let committed_operations = root.join("frontend/tests/doubles/token-operations.ts");
    let scratch = root.join("target/contracts");
    std::fs::create_dir_all(&scratch)
        .map_err(|error| format!("cannot create {}: {error}", scratch.display()))?;
    let (openapi, types) = if check {
        (scratch.join("openapi.json"), scratch.join("api-types.ts"))
    } else {
        (committed_openapi.clone(), committed_types.clone())
    };

    let routes = orch_api_contract::routes::all();
    let document = openapi::document(&routes, env!("CARGO_PKG_VERSION"));
    let mut text = serde_json::to_string_pretty(&document).map_err(|error| error.to_string())?;
    text.push('\n');
    std::fs::write(&openapi, text)
        .map_err(|error| format!("cannot write {}: {error}", openapi.display()))?;
    let published: usize = document["paths"]
        .as_object()
        .into_iter()
        .flat_map(|paths| paths.values())
        .map(|path| path.as_object().map_or(0, serde_json::Map::len))
        .sum();
    eprintln!("{}: {published} key business requests", openapi.display());

    // The full browser/auth contract is an ignored generator input, not public OpenAPI.
    let internal_path = scratch.join("frontend-contract.json");
    let internal = openapi::internal_document(&routes, env!("CARGO_PKG_VERSION"));
    std::fs::write(
        &internal_path,
        serde_json::to_vec(&internal).map_err(|error| error.to_string())?,
    )
    .map_err(|error| format!("cannot write {}: {error}", internal_path.display()))?;
    typescript::api_types(&root.join("frontend"), &internal_path, &internal, &types)?;
    eprintln!("{}", types.display());

    let operation_fixture = if check {
        scratch.join("token-operations.ts")
    } else {
        committed_operations.clone()
    };
    let operation_count = token_operations::write(&operation_fixture, &internal)?;
    if operation_count != routes.len() {
        return Err(
            "the UI operation fixture must retain the full native route catalogue".to_owned(),
        );
    }
    eprintln!(
        "{}: {operation_count} canonical operations",
        operation_fixture.display()
    );

    let settings = if check {
        scratch.join("settings-registry.ts")
    } else {
        committed_settings.clone()
    };
    settings::write(&settings)?;
    eprintln!("{}", settings.display());

    providers::run(root, check)?;
    eprintln!(
        "docs/development/extensions/providers: schemas, member tables, constants and examples"
    );

    if check {
        check::same(&openapi, &committed_openapi)?;
        check::same(&types, &committed_types)?;
        check::same(&operation_fixture, &committed_operations)?;
        check::same(&settings, &committed_settings)?;
    }
    Ok(())
}

#[cfg(test)]
mod diff_probe {
    #[test]
    #[allow(
        clippy::unwrap_used,
        clippy::print_stdout,
        reason = "a temporary probe"
    )]
    fn the_published_document_against_the_committed_one() {
        let routes = orch_api_contract::routes::all();
        let document = super::openapi::document(&routes, env!("CARGO_PKG_VERSION"));
        let mut text = serde_json::to_string_pretty(&document).unwrap();
        text.push('\n');
        let committed = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/openapi.json"),
        )
        .unwrap();
        let (a, b): (Vec<&str>, Vec<&str>) = (text.lines().collect(), committed.lines().collect());
        let mut shown = 0;
        let (mut i, mut j) = (0, 0);
        while i < a.len() && j < b.len() && shown < 6 {
            if a[i] == b[j] {
                i += 1;
                j += 1;
                continue;
            }
            println!("DIFF generated line {} committed line {}", i + 1, j + 1);
            for k in i.saturating_sub(2)..(i + 14).min(a.len()) {
                println!("DIFF gen {}: {}", k + 1, a[k]);
            }
            for k in j.saturating_sub(2)..(j + 14).min(b.len()) {
                println!("DIFF com {}: {}", k + 1, b[k]);
            }
            shown += 1;
            // Resynchronise on the next line both documents share.
            let mut found = false;
            'search: for di in 0..60 {
                for dj in 0..60 {
                    if i + di + 5 < a.len()
                        && j + dj + 5 < b.len()
                        && a[i + di..i + di + 5] == b[j + dj..j + dj + 5]
                    {
                        i += di;
                        j += dj;
                        found = true;
                        break 'search;
                    }
                }
            }
            if !found {
                break;
            }
        }
        println!("DIFF lines generated {} committed {}", a.len(), b.len());
    }
}
