//! A connector that has to start (again) while the disk it keeps its data on is full goes on trying, and connects once there is room:
//! it neither ends nor waits to be started by hand. A start that fails for another reason still ends it, as it always did.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::TimeZone;
use common::{PATIENCE, registry};
use orch_connector_core::connector::{
    ConnectorBuilder, ConnectorParams, StartError, Supervision, run_until,
};
use orch_connector_core::enrollment::{
    DataDir, EnrollError, EnrollTransport, EnrollmentRecord, RECORD_FILE, endpoints_of, roles_of,
};
use orch_connector_core::policy::write_atomically;
use orch_link::machine::StartError as LinkStartError;
use orch_link::spool::SpoolError;
use orch_link_contract::enrollment::{
    Endpoint, EnrollReply, EnrollReplySystem, EnrollRequest, EnrollmentToken, RenewReply,
    RenewRequest,
};
use orch_link_contract::session::{Arch, Os, Platform, Role};
use orch_link_contract::version::PROTOCOL_VERSION;
use orch_pki::enrollment::MachineIdentity;
use orch_testkit::doubles::controller::ScriptedController;
use orch_testkit::doubles::link::{Hub, TestPki};
use orch_types::{Clock, ManualClock, new_id};
use tokio_util::sync::CancellationToken;

/// The system has nothing to renew in this case.
struct NoRenewal;

#[async_trait]
impl EnrollTransport for NoRenewal {
    async fn enroll(
        &self,
        _address: &str,
        _token: &EnrollmentToken,
        _request: &EnrollRequest,
    ) -> Result<EnrollReply, EnrollError> {
        Err(EnrollError::Unreachable("not part of this test".to_owned()))
    }

    async fn renew(
        &self,
        _endpoint: &Endpoint,
        _identity: &MachineIdentity,
        _request: &RenewRequest,
    ) -> Result<RenewReply, EnrollError> {
        Err(EnrollError::Unreachable("nothing is due".to_owned()))
    }
}

/// What the spool says when the disk under it has no room.
fn disk_full() -> StartError {
    StartError::Link(LinkStartError::Spool(SpoolError::Io {
        path: "/var/lib/orch-connector/spool/machine/0000000001.log".to_owned(),
        source: std::io::ErrorKind::StorageFull.into(),
    }))
}

/// A machine's data directory as enrollment leaves it, and the system that answers it.
struct Machine {
    clock: Arc<dyn Clock>,
    hub: Hub,
    machine_id: orch_types::Id,
    dir: tempfile::TempDir,
    data: DataDir,
    controller: ScriptedController,
}

fn machine() -> Machine {
    let manual = ManualClock::new(
        chrono::Utc
            .with_ymd_and_hms(2026, 12, 18, 12, 0, 0)
            .unwrap(),
    );
    let clock: Arc<dyn Clock> = Arc::new(manual);
    let pki = TestPki::new(Arc::clone(&clock));
    let hub = Hub::new(Arc::clone(&clock), pki.certificate());
    let machine_id = new_id();
    let dir = tempfile::tempdir().unwrap();
    let data = DataDir::open(dir.path()).unwrap();
    let issued = pki.machine(machine_id);
    let identity = MachineIdentity {
        machine_id,
        key: issued.key,
        certificate: issued.certificate,
        authority: pki.certificate(),
    };
    identity.save(&data.identity_dir()).unwrap();
    let record = EnrollmentRecord {
        gateway_measured_at: None,
        gateways: Vec::new(),
        gateway_measurements: Vec::new(),
        server_endpoints: vec![Hub::endpoint()],
        machine_id,
        name: "Full disk".to_owned(),
        system: EnrollReplySystem {
            name: "Test".to_owned(),
            public_url: "https://orch.test".to_owned(),
        },
        pin: URL_SAFE_NO_PAD.encode(identity.authority.spki_sha256()),
        protocol_version: PROTOCOL_VERSION,
        enrolled_at: clock.time(),
        managed: false,
    };
    write_atomically(
        &data.identity_dir().join(RECORD_FILE),
        &serde_json::to_vec_pretty(&record).unwrap(),
    )
    .unwrap();
    data.update_config(|config| {
        config.connector.roles = vec!["agent".to_owned()];
        config.endpoints = vec![orch_config::connector::ConnectorEndpoint {
            url: Hub::endpoint().url,
            trust: "pinned".to_owned(),
        }];
        config.environment.roots = vec![std::env::temp_dir().to_string_lossy().into_owned()];
    })
    .unwrap();
    let controller =
        ScriptedController::attach(&hub, Arc::clone(&clock), machine_id, vec![Role::Agent]);
    Machine {
        clock,
        hub,
        machine_id,
        dir,
        data,
        controller,
    }
}

#[tokio::test]
async fn a_connector_that_cannot_start_for_want_of_room_tries_again_and_connects_when_there_is_room()
 {
    let machine = machine();
    let starts = AtomicUsize::new(0);
    let make = |identity: MachineIdentity| {
        // The disk has no room for the first three starts, and has some after.
        if starts.fetch_add(1, Ordering::SeqCst) < 3 {
            return Err(disk_full());
        }
        let config = machine.data.config(|_| None).map_err(StartError::from)?;
        Ok(ConnectorBuilder::new(ConnectorParams {
            follow_system_endpoints: true,
            hosted_endpoints: None,
            version: "0.1.0".to_owned(),
            data_dir: machine.dir.path().to_owned(),
            dialer: machine.hub.dialer(Some(identity.certificate.clone())),
            endpoints: endpoints_of(&config),
            roles: roles_of(&config),
            config,
            identity,
            managed: false,
            clock: Arc::clone(&machine.clock),
            platform: Platform {
                os: Os::Linux,
                arch: Arch::X86_64,
            },
            adapters: registry(),
            tools_dir: None,
            blobs: None,
        }))
    };
    let shutdown = CancellationToken::new();
    let running = run_until(
        &machine.data,
        &make,
        &NoRenewal,
        Arc::clone(&machine.clock),
        Supervision {
            look_every: Duration::from_millis(20),
            idle_every: Duration::from_millis(20),
        },
        &|_| None,
        shutdown.cancelled(),
    );
    let watching = async {
        let connected = machine
            .controller
            .wait_until(PATIENCE, |_| {
                machine.hub.session_of(machine.machine_id).is_some()
            })
            .await;
        assert!(
            connected,
            "the connector never connected after {} starts",
            starts.load(Ordering::SeqCst)
        );
        assert_eq!(
            starts.load(Ordering::SeqCst),
            4,
            "three starts found no room, the fourth did"
        );
        shutdown.cancel();
    };
    let (ended, ()) = tokio::join!(running, watching);
    ended.expect("a connector that waited for room ends only when it is asked to stop");
}

#[tokio::test]
async fn a_start_that_fails_for_another_reason_still_ends_the_connector() {
    let machine = machine();
    let make = |_identity: MachineIdentity| -> Result<ConnectorBuilder, StartError> {
        Err(StartError::Link(LinkStartError::Spool(SpoolError::Io {
            path: "/var/lib/orch-connector/spool".to_owned(),
            source: std::io::ErrorKind::PermissionDenied.into(),
        })))
    };
    let shutdown = CancellationToken::new();
    let ended = tokio::time::timeout(
        PATIENCE,
        run_until(
            &machine.data,
            &make,
            &NoRenewal,
            Arc::clone(&machine.clock),
            Supervision {
                look_every: Duration::from_millis(20),
                idle_every: Duration::from_millis(20),
            },
            &|_| None,
            shutdown.cancelled(),
        ),
    )
    .await
    .expect("a start that can never work ends the connector at once");
    assert!(matches!(ended, Err(StartError::Link(_))));
}
