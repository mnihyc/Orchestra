//! A real harness's existing test sign-in is discovered on reconnect before any thread or model call.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]

#[cfg(target_os = "linux")]
mod common;

#[cfg(target_os = "linux")]
use async_trait::async_trait;
#[cfg(target_os = "linux")]
use common::Rig;
#[cfg(target_os = "linux")]
use common::docker::{CodexDocker, Containers};
#[cfg(target_os = "linux")]
use orch_adapter_codex::CodexAdapter;
#[cfg(target_os = "linux")]
use orch_adapter_codex::process::{HarnessProcess, LaunchError, LaunchRequest, Launcher};
#[cfg(target_os = "linux")]
use orch_connector_core::harnesses::{
    AdapterRegistration, AdapterRegistry, HomeRule, SignInReading, SignInSource,
};
#[cfg(target_os = "linux")]
use orch_connector_core::roles::provider::{ProviderParts, plug_in};
#[cfg(target_os = "linux")]
use orch_link_contract::session::Role;
#[cfg(target_os = "linux")]
use orch_types::{Clock, SystemClock};
#[cfg(target_os = "linux")]
use serde_json::json;
#[cfg(target_os = "linux")]
use std::path::PathBuf;
#[cfg(target_os = "linux")]
use std::sync::Arc;
#[cfg(target_os = "linux")]
use std::time::Duration;

#[cfg(target_os = "linux")]
struct TestHome {
    docker: CodexDocker,
    home: PathBuf,
}

#[cfg(target_os = "linux")]
#[async_trait]
impl Launcher for TestHome {
    async fn launch(&self, mut request: LaunchRequest) -> Result<HarnessProcess, LaunchError> {
        // The harness runs only in the image and reads only the disposable test sign-in: the program the machine
        // found (this case's stand-in for it, below) is the image's own.
        request.program = "codex".to_owned();
        request
            .env
            .insert("CODEX_HOME".to_owned(), self.home.display().to_string());
        self.docker.launch(request).await
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_existing_sign_in_is_announced_again_after_reconnect_without_starting_a_thread() {
    let present = std::process::Command::new("docker")
        .args(["image", "inspect", "orch-dev-harness"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(
        present.success(),
        "the real harness image is required for this test"
    );
    let home = tempfile::tempdir().unwrap();
    // An existing test sign-in, accepted by the real harness's account/read path. It opens no live account.
    let id_token = "eyJhbGciOiJSUzI1NiJ9.eyJlbWFpbCI6InByb2JlQGV4YW1wbGUudGVzdCIsImh0dHBzOi8vYXBpLm9wZW5haS5jb20vYXV0aCI6eyJjaGF0Z3B0X3BsYW5fdHlwZSI6InRlYW0iLCJjaGF0Z3B0X2FjY291bnRfaWQiOiJwcm9iZS1hY2NvdW50In19.c2lnbmF0dXJl";
    std::fs::write(home.path().join("auth.json"), json!({
        "auth_mode": "chatgpt", "OPENAI_API_KEY": null,
        "tokens": {"id_token": id_token, "access_token": "test-access", "refresh_token": "test-refresh", "account_id": "probe-account"},
        "last_refresh": SystemClock.now().to_rfc3339(),
    }).to_string()).unwrap();
    let containers = Containers::new("kfix-binding-discovery");
    let home_path = home.path().to_owned();
    let launching = containers.clone();
    let mut registry = AdapterRegistry::new();
    registry
        .register(AdapterRegistration {
            kind: "codex",
            adapter_version: 1,
            builtin: true,
            needs_binary: true,
            home_rule: HomeRule::Harness,
            factory: Arc::new(move |clock| {
                Box::new(
                    CodexAdapter::with_launcher(Arc::new(TestHome {
                        docker: CodexDocker::new(launching.clone(), vec![home_path.clone()]),
                        home: home_path.clone(),
                    }))
                    .with_clock(clock),
                )
            }),
        })
        .unwrap();
    // The program is asked how it is signed in as the shipped connector asks it, here in the image with the same home.
    let asking = containers.clone();
    let asked_home = home.path().to_owned();
    registry.set_sign_in(
        "codex",
        SignInSource {
            read: Arc::new(move |program| {
                let launcher = TestHome {
                    docker: CodexDocker::new(asking.clone(), vec![asked_home.clone()]),
                    home: asked_home.clone(),
                };
                Box::pin(async move {
                    SignInReading {
                        signed_in: orch_adapter_codex::provider::read_sign_in(
                            &launcher,
                            &program.display().to_string(),
                        )
                        .await,
                        lapses_at: None,
                    }
                })
            }),
            watch: Arc::new(Vec::new),
        },
    );
    // The machine finds the program where its harness setting points: here a stand-in that runs the image's program with
    // the same home, so that this machine's own programs are neither found nor asked.
    let tools = tempfile::tempdir().unwrap();
    let program = tools.path().join("codex");
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\nexec docker run --rm -i --network none -v '{home}:{home}' -e 'CODEX_HOME={home}' {image} codex \"$@\"\n",
            home = home.path().display(),
            image = common::docker::IMAGE,
        ),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut rig = Rig::with_roles(vec![Role::Agent, Role::Provider]);
    rig.adapters = registry;
    rig.config.agent.harnesses =
        serde_json::from_value(json!([{"kind":"codex", "path": program.display().to_string()}]))
            .unwrap();
    rig.plug = Some(Arc::new(|builder, roles, data, key, clock| {
        plug_in(
            builder,
            roles,
            ProviderParts::new(common::model::protocols(), data, key, clock).unwrap(),
        )
    }));
    // Account metadata may reach the harness's own server for limits; no model operation is used.
    let patience = Duration::from_secs(90);
    rig.patience = patience;
    rig.start().await;
    assert!(
        rig.controller
            .wait_until(patience, |controller| controller
                .applied("machine")
                .iter()
                .any(|event| event.kind == "provider.found"))
            .await
    );
    let first: Vec<_> = rig
        .controller
        .applied("machine")
        .into_iter()
        .filter(|event| event.kind == "provider.found")
        .collect();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].body["harness_kind"], "codex");
    assert!(
        first[0].body["identity"].is_null(),
        "the offline test sign-in reports no verified identity"
    );
    // The same connector stays running: only its transport session is replaced.
    rig.hub.faults().sever_now();
    assert!(
        rig.controller
            .wait_until(patience, |controller| controller
                .applied("machine")
                .iter()
                .filter(|event| event.kind == "provider.found")
                .count()
                == 2)
            .await
    );
    let found: Vec<_> = rig
        .controller
        .applied("machine")
        .into_iter()
        .filter(|event| event.kind == "provider.found")
        .collect();
    assert_eq!(found[0].body, found[1].body);
    assert!(
        rig.controller
            .applied(&format!("session:{}:{}", rig.provider, rig.agent))
            .is_empty()
    );
    rig.connector.take().unwrap().stop().await;
    containers.remove_all();
}
