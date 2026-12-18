//! A whole system on loopback: a database, the secrets of a deployment, the API's listeners, a gateway, and machines.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    dead_code,
    reason = "a test fails by panicking, and each test file uses some of the helpers"
)]

#[path = "../content_support/mod.rs"]
mod content_support;

use async_trait::async_trait;
use axum::Router;
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper_util::rt::TokioIo;
use orch_api_core::backplane::{ApplyError, EventApplier, Link, LinkParts};
use orch_api_core::certificates::{TokenFor, TokenRequest};
use orch_api_core::server;
use orch_api_core::state::{App, AppState};
use orch_build_info::BuildInfo;
use orch_config::ServerConfig;
use orch_db::queries::resources::testing as rows;
use orch_db::secrets::MasterKey;
use orch_db::{Conn, Db, DbError};
use orch_gateway_core::{Gateway, GatewayParts, Settings};
use orch_link::commands::CommandHandler;
use orch_link::machine::{MachineConfig, MachineLink};
use orch_link::reconnect::{DialError, Dialer};
use orch_link::spool::SpoolOptions;
use orch_link::streams::Delivery;
use orch_link::tunnels::channel::TunnelOptions;
use orch_link::websocket::TlsDialer;
use orch_link_contract::enrollment::{
    ENROLL_PATH, Endpoint, EnrollReply, EnrollRequest, EnrollmentToken, Trust,
};
use orch_link_contract::session::{Arch, Os, Platform, Role};
use orch_pki::ca::{CA_CERT_FILE, CA_KEY_FILE, CaFiles, CertificateAuthority, Holder};
use orch_pki::certificates::{Certificate, LeafKey, ServiceName, write_file, write_private_file};
use orch_pki::enrollment::{MachineIdentity, PendingEnrollment};
use orch_pki::verification::{
    ServerTrust, TlsIdentity, pinned_client_config, public_client_config, root_store,
};
use orch_testkit::database::TestDb;
use orch_testkit::doubles::machine::ScriptedHandler;
use orch_types::{Clock, Id, SystemClock};
use rustls::ClientConfig;
use rustls::pki_types::ServerName;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio_rustls::TlsConnector;
use tokio_util::sync::CancellationToken;

/// The names the service certificates of a test deployment are good for.
const NAMES: [&str; 6] = [
    "api",
    "gateway",
    "worker",
    "gateway.orch.internal",
    "localhost",
    "127.0.0.1",
];

/// How long a test waits for something that has to happen.
pub const PATIENCE: Duration = Duration::from_secs(30);

/// Waits until `check` holds, for `PATIENCE`.
pub async fn eventually<F, Fut>(what: &str, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let waited = tokio::time::timeout(PATIENCE, async {
        loop {
            if check().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    assert!(waited.is_ok(), "gave up waiting for {what}");
}

/// The secrets of a deployment, laid out in a directory as the program that
/// composes them lays them out.
pub struct Secrets {
    pub dir: tempfile::TempDir,
}

impl Secrets {
    pub fn compose(clock: &dyn Clock) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let files = CaFiles::in_dir(dir.path());
        let (authority, _) = files.create_if_missing("Test", 3_650, clock).unwrap();
        for service in [ServiceName::Api, ServiceName::Gateway, ServiceName::Worker] {
            let (key, certificate) = authority
                .issue_with_new_key(
                    &Holder::Service {
                        service,
                        names: NAMES.iter().map(|name| (*name).to_owned()).collect(),
                    },
                    365,
                    clock,
                )
                .unwrap();
            write_private_file(
                &dir.path().join(format!("service_{service}_key.pem")),
                &key.to_pem(),
            )
            .unwrap();
            write_file(
                &dir.path().join(format!("service_{service}_cert.pem")),
                &certificate.pem(),
            )
            .unwrap();
        }
        Self { dir }
    }

    pub fn authority(&self) -> CertificateAuthority {
        CaFiles::in_dir(self.dir.path()).load().unwrap()
    }

    pub fn ca_certificate(&self) -> Certificate {
        Certificate::from_pem(&std::fs::read_to_string(self.dir.path().join(CA_CERT_FILE)).unwrap())
            .unwrap()
    }

    pub fn identity(&self, service: ServiceName) -> TlsIdentity {
        let read = |name: String| std::fs::read_to_string(self.dir.path().join(name)).unwrap();
        TlsIdentity {
            chain: vec![
                Certificate::from_pem(&read(format!("service_{service}_cert.pem"))).unwrap(),
            ],
            key: LeafKey::from_pem(&read(format!("service_{service}_key.pem"))).unwrap(),
        }
    }

    /// A certificate authority that is not this deployment's, and a service
    /// certificate it issued for the gateway: what a stranger shows.
    pub fn stranger(clock: &dyn Clock) -> TlsIdentity {
        let other = CertificateAuthority::create("Other", 3_650, clock).unwrap();
        let (key, certificate) = other
            .issue_with_new_key(
                &Holder::Service {
                    service: ServiceName::Gateway,
                    names: NAMES.iter().map(|name| (*name).to_owned()).collect(),
                },
                365,
                clock,
            )
            .unwrap();
        TlsIdentity {
            chain: vec![certificate],
            key,
        }
    }

    pub fn ca_key_path(&self) -> PathBuf {
        self.dir.path().join(CA_KEY_FILE)
    }
}

/// Applies events under unique request keys in the initial fixture user's canonical ledger, in the transaction that moves
/// the cursor, so that what was applied can be read back and a second
/// application of anything is refused by the unique ledger key.
pub struct RecordingApplier {
    pub refused: AtomicUsize,
    pub applied: AtomicUsize,
}

#[async_trait]
impl EventApplier for RecordingApplier {
    async fn apply(
        &self,
        tx: &mut Conn,
        machine: Id,
        delivery: &Delivery,
    ) -> Result<(), ApplyError> {
        for event in &delivery.events {
            let result = sqlx::query(
                "INSERT INTO idempotency_keys (user_id,key,method,path,status,response) SELECT id,$1::uuid::text || '/' || $2::text || '/' || $3::bigint::text,'LINK_EVENT',$2,200,jsonb_build_object('machine_id',$1::uuid,'seq',$3::bigint,'body',$4::jsonb) FROM users ORDER BY created_at,id LIMIT 1",
            )
            .bind(machine)
            .bind(delivery.stream.to_string())
            .bind(event.seq)
            .bind(&event.body)
            .execute(&mut *tx)
            .await;
            if let Err(error) = result {
                self.refused.fetch_add(1, Ordering::SeqCst);
                return Err(ApplyError::Db(DbError::from(error)));
            }
            self.applied.fetch_add(1, Ordering::SeqCst);
        }
        Ok(())
    }
}

/// The API's two listeners over a link, as the program composes them: only
/// the internal one, which is all a gateway reaches.
pub struct Api {
    pub link: Link,
    pub app: App,
    pub port: u16,
    pub applier: Arc<RecordingApplier>,
    listener: Option<std::net::TcpListener>,
    stop: CancellationToken,
    task: Option<JoinHandle<std::io::Result<()>>>,
}

impl Api {
    pub async fn stop(&mut self) {
        self.stop.cancel();
        self.link.shutdown();
        drop(self.listener.take());
        join_stopped(&mut self.task).await;
    }
}

/// A timed-out JoinHandle must be aborted and joined, not detached while it still owns a listener.
async fn join_stopped<T>(slot: &mut Option<JoinHandle<T>>) {
    let Some(mut task) = slot.take() else {
        return;
    };
    if tokio::time::timeout(Duration::from_secs(15), &mut task)
        .await
        .is_err()
    {
        task.abort();
        let _ = task.await;
    }
}

/// A gateway on two ports.
pub struct Running {
    pub gateway: Gateway,
    pub pinned: SocketAddr,
    pub edge: SocketAddr,
    task: Option<JoinHandle<()>>,
}

impl Running {
    pub async fn stop(&mut self) {
        self.gateway.shutdown();
        join_stopped(&mut self.task).await;
    }
}

/// Everything a test stands on.
pub struct World {
    pub db: Db,
    pub test_db: TestDb,
    pub clock: Arc<dyn Clock>,
    pub secrets: Secrets,
    pub config: Arc<ServerConfig>,
    pub api: Api,
    pub gateway: Running,
    pub user: Id,
    pub machines_dir: tempfile::TempDir,
    pub content: Router<App>,
    /// The key that stored secrets are sealed under.
    pub master: [u8; 32],
    /// How many times events were refused by an API that has since stopped.
    pub refused_before: usize,
    /// How many events an API that has since stopped applied.
    pub applied_before: usize,
}

fn loopback(port: u16) -> String {
    format!("127.0.0.1:{port}")
}

/// Keep an immediate restart's listening socket reserved; a real outage drops it instead.
enum ApiListener {
    Bind(u16),
    Retained(std::net::TcpListener),
}

async fn start_api(
    db: &Db,
    clock: &Arc<dyn Clock>,
    secrets: &Secrets,
    config: &Arc<ServerConfig>,
    content: Router<App>,
    master: [u8; 32],
    listen: ApiListener,
) -> Api {
    let link = Link::new(LinkParts {
        db: db.clone(),
        clock: Arc::clone(clock),
        config: Arc::clone(config),
        release_version: "0.1.0".to_owned(),
        authority: Arc::new(secrets.authority()),
        master_key: MasterKey::new(master),
    });
    let applier = Arc::new(RecordingApplier {
        refused: AtomicUsize::new(0),
        applied: AtomicUsize::new(0),
    });
    link.set_applier(applier.clone());
    link.start().await.unwrap();
    let app: App = Arc::new(AppState {
        metrics_listener_failed: Default::default(),
        host_ports: Default::default(),
        builtin_sources: Default::default(),
        db: db.clone(),
        config: Arc::clone(config),
        clock: Arc::clone(clock),
        link: link.clone(),
        engine: orch_api_core::thread_engine::detached(db, clock, config, &link),
        realtime: orch_api_core::realtime::Realtime::new(db, clock, config),
        build: BuildInfo::new("api", "0.0.0-test", "", "1"),
        blobs: orch_api_core::blobs::Blobs::in_memory(),
        cache: orch_api_core::cache::Cache::detached(),
    });
    let router = server::internal_router(Arc::clone(&app), content);
    let tls = server::internal_tls_config(
        &secrets.identity(ServiceName::Api),
        &secrets.ca_certificate(),
        Arc::clone(clock),
    )
    .unwrap();
    // A restart takes the same port back, as the program would: the gateway
    // dials an address it was given.
    let listener = match listen {
        ApiListener::Bind(port) => bind_with_retry(&loopback(port)).await,
        ApiListener::Retained(listener) => TcpListener::from_std(listener).unwrap(),
    };
    let port = listener.local_addr().unwrap().port();
    let retained = listener.into_std().unwrap();
    let listener = TcpListener::from_std(retained.try_clone().unwrap()).unwrap();
    let stop = CancellationToken::new();
    let task = tokio::spawn(server::serve_tls(listener, tls, router, stop.clone()));
    Api {
        link,
        app,
        port,
        applier,
        listener: Some(retained),
        stop,
        task: Some(task),
    }
}

/// Binds an address, trying again for a few seconds while the last holder of
/// it lets go.
pub async fn bind_with_retry(address: &str) -> TcpListener {
    for _ in 0..100 {
        if let Ok(listener) = TcpListener::bind(address).await {
            return listener;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{address} could not be bound");
}

async fn start_gateway(
    world_clock: &Arc<dyn Clock>,
    secrets: &Secrets,
    api_port: u16,
    pinned: TcpListener,
    edge: TcpListener,
    identity: Option<TlsIdentity>,
) -> Running {
    let settings = Settings {
        gateway_id: "test-gateway".to_owned(),
        version: "0.0.0-test".to_owned(),
        backplane_url: format!("wss://127.0.0.1:{api_port}/internal/backplane"),
        heartbeat_secs: 20,
        limits: orch_link_contract::version::Limits::default(),
        tunnel_resume_grace: Duration::from_secs(60),
        expired_renew_grace_days: 90,
        trusted_proxy_cidrs: Vec::new(),
    };
    let gateway = Gateway::new(GatewayParts {
        settings,
        identity: identity.unwrap_or_else(|| secrets.identity(ServiceName::Gateway)),
        authority: secrets.ca_certificate(),
        clock: Arc::clone(world_clock),
    })
    .unwrap();
    let (pinned_addr, edge_addr) = (pinned.local_addr().unwrap(), edge.local_addr().unwrap());
    let running = gateway.clone();
    let task = tokio::spawn(async move { running.run(pinned, edge).await });
    Running {
        gateway,
        pinned: pinned_addr,
        edge: edge_addr,
        task: Some(task),
    }
}

impl World {
    /// A transport case uses a real admitted physical session, with the same frozen ticket reference as production.
    pub async fn tool_ticket(
        &self,
        source: Id,
        destination: Id,
        executor: &str,
        expires: orch_types::Time,
    ) -> String {
        use orch_db::queries::{
            hierarchy,
            link::{NewCommand, insert_command},
            resources::access_fixtures as fixtures,
            threads,
        };
        use orch_link_contract::commands::{TicketSlot, TicketWanted};
        use orch_link_contract::tunnels::TunnelKind;
        use serde_json::json;
        let (root, project, topic, thread, segment, opening) = (
            orch_types::new_id(),
            orch_types::new_id(),
            orch_types::new_id(),
            orch_types::new_id(),
            orch_types::new_id(),
            orch_types::new_id(),
        );
        let mut conn = self.db.acquire().await.unwrap();
        for (id, kind, parent) in [
            (root, "org", None),
            (project, "project", Some(root)),
            (topic, "topic", Some(project)),
        ] {
            hierarchy::testing::insert_node(&mut conn, id, kind, parent, kind, self.user)
                .await
                .unwrap();
        }
        threads::insert_thread(
            &mut conn,
            thread,
            topic,
            "Tool transport",
            self.user,
            self.clock.now(),
        )
        .await
        .unwrap();
        let environment = fixtures::insert_environment(
            &mut conn,
            self.user,
            Some(topic),
            "Tool workspace",
            "connected",
        )
        .await
        .unwrap();
        let provider = fixtures::insert_resource(
            &mut conn,
            "provider",
            Some(self.user),
            Some(topic),
            "Tool provider",
        )
        .await
        .unwrap();
        let agent = fixtures::insert_resource(
            &mut conn,
            "agent",
            Some(self.user),
            Some(topic),
            "Tool agent",
        )
        .await
        .unwrap();
        sqlx::query(
            "UPDATE environments SET machine_id=$2,status='running',generation=1 WHERE id=$1",
        )
        .bind(environment)
        .bind(destination)
        .execute(&mut *conn)
        .await
        .unwrap();
        threads::insert_segment(
            &mut conn,
            &threads::NewSegment {
                id: segment,
                thread_id: thread,
                agent_id: agent,
                provider_id: provider,
                environment_id: environment,
                env_generation: 1,
                arrangement: "separated",
                executor: Some(executor),
                tool_set: None,
                credential_path: "native",
                native_session_ref: None,
                started_by: Some(self.user),
                started_at: self.clock.now(),
            },
            1,
        )
        .await
        .unwrap();
        sqlx::query("UPDATE segments SET machine_id=$2 WHERE id=$1")
            .bind(segment)
            .bind(source)
            .execute(&mut *conn)
            .await
            .unwrap();
        sqlx::query("UPDATE threads SET current_segment_id=$2,environment_id=$3,provider_id=$4,agent_id=$5 WHERE node_id=$1")
            .bind(thread).bind(segment).bind(environment).bind(provider).bind(agent).execute(&mut *conn).await.unwrap();
        let wanted=TicketWanted {kind:TunnelKind::Exec,more:json!({"service":format!("exec/{executor}"),"dst":destination,"thread_id":thread,"environment_id":environment,"environment_generation":1,"ttl_secs":(expires.get()-self.clock.now()).num_seconds().max(0)}).as_object().unwrap().clone()};
        let mut ticket = TicketSlot::ask(TunnelKind::Exec);
        if let TicketSlot::Asked(ask) = &mut ticket {
            ask.ticket = wanted.clone();
        }
        let body = json!({"thread_id":thread,"segment_id":segment,"exec":{"environment_id":environment,"generation":1,"ticket":ticket},"mcp":[],"skills":[]});
        insert_command(
            &mut conn,
            &NewCommand {
                content_transit: false,
                native_target: None,
                id: opening,
                machine_id: source,
                kind: "session.open",
                body: &body,
                serial_key: None,
                deadline_at: self.clock.now() + chrono::Duration::minutes(2),
            },
            self.clock.now(),
        )
        .await
        .unwrap();
        // The machine of a transport case has no native program to apply this opening, and the scripted
        // handler answers an unscripted `session.open` with "unsupported". A failed opening withdraws its
        // tool admission, so a ticket would live only until the command reached the machine (after an API
        // restart: until the redelivery). The opening is therefore recorded as already applied, as it is
        // for a real session whose program has taken it.
        sqlx::query("UPDATE commands SET state='succeeded',updated_at=$2 WHERE id=$1")
            .bind(opening)
            .bind(self.clock.now())
            .execute(&mut *conn)
            .await
            .unwrap();
        let facts =
            orch_db::queries::session_dependencies::command_tool_session(&mut conn, opening)
                .await
                .unwrap()
                .unwrap();
        let scope =
            orch_api_core::tickets::Tickets::command_scope(&facts, &wanted, source).unwrap();
        self.api
            .link
            .tickets()
            .for_session_request(&wanted, source, &scope)
            .unwrap()
    }

    /// A gateway/API fixture with content explicitly disabled.
    pub async fn start() -> Self {
        Self::start_with(content_support::router()).await
    }

    /// As [`World::start`], with something that answers content requests.
    pub async fn start_with(content: Router<App>) -> Self {
        Self::start_with_config(content, |_| {}).await
    }

    /// The same real listeners with operator configuration supplied before startup.
    pub async fn start_with_config(
        content: Router<App>,
        configure: impl FnOnce(&mut ServerConfig),
    ) -> Self {
        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        let secrets = Secrets::compose(clock.as_ref());
        let test_db = TestDb::fresh().await;
        let db = Db::from_pool(test_db.pool.clone());
        let user = {
            let mut conn = db.acquire().await.unwrap();
            rows::insert_person_with_home(&mut conn, "ada", clock.now())
                .await
                .unwrap()
        };
        // Own both advertised addresses through API startup and gateway handoff.
        // Dropping a port probe would let another fixture take the same address.
        let pinned = bind_with_retry(&loopback(0)).await;
        let edge = bind_with_retry(&loopback(0)).await;
        let pinned_port = pinned.local_addr().unwrap().port();
        let edge_port = edge.local_addr().unwrap().port();
        let mut config = ServerConfig::default();
        config.gateway.gateway_id = "test-gateway".to_owned();
        // Renewal must issue the same deployment names that the fixture's original services use.
        config.pki.service_dns_names = NAMES.iter().map(|name| (*name).to_owned()).collect();
        config.gateway.endpoints = vec![
            orch_config::server::GatewayEndpoint {
                url: format!("wss://127.0.0.1:{pinned_port}"),
                trust: "pinned".to_owned(),
            },
            orch_config::server::GatewayEndpoint {
                url: format!("wss://127.0.0.1:{edge_port}"),
                trust: "public".to_owned(),
            },
        ];
        configure(&mut config);
        let config = Arc::new(config);
        let mut master = [0u8; 32];
        rand::fill(&mut master[..]);
        let api = start_api(
            &db,
            &clock,
            &secrets,
            &config,
            content.clone(),
            master,
            ApiListener::Bind(0),
        )
        .await;
        let gateway = start_gateway(&clock, &secrets, api.port, pinned, edge, None).await;
        gateway.gateway.wait_for_backplane().await;
        Self {
            db,
            test_db,
            clock,
            secrets,
            config,
            api,
            gateway,
            user,
            machines_dir: tempfile::tempdir().unwrap(),
            content,
            master,
            refused_before: 0,
            applied_before: 0,
        }
    }

    /// The API stops and starts again over the same database, on the same
    /// port, with a link made anew from what the database holds.
    pub async fn restart_api(&mut self) {
        let port = self.api.port;
        let listen = self
            .api
            .listener
            .take()
            .map_or(ApiListener::Bind(port), ApiListener::Retained);
        self.api.stop().await;
        self.refused_before += self.api.applier.refused.load(Ordering::SeqCst);
        self.applied_before += self.api.applier.applied.load(Ordering::SeqCst);
        self.api = start_api(
            &self.db,
            &self.clock,
            &self.secrets,
            &self.config,
            self.content.clone(),
            self.master,
            listen,
        )
        .await;
        assert_eq!(self.api.port, port);
    }

    /// The API goes away, and the gateway is left holding its sessions.
    pub async fn api_goes_away(&mut self) {
        self.api.stop().await;
        self.refused_before += self.api.applier.refused.load(Ordering::SeqCst);
        self.applied_before += self.api.applier.applied.load(Ordering::SeqCst);
    }

    /// The API comes back, on the same port, over the same database.
    pub async fn api_comes_back(&mut self) {
        let port = self.api.port;
        self.api = start_api(
            &self.db,
            &self.clock,
            &self.secrets,
            &self.config,
            self.content.clone(),
            self.master,
            ApiListener::Bind(port),
        )
        .await;
    }

    /// The gateway stops and starts again, on the same ports.
    pub async fn restart_gateway(&mut self) {
        let (pinned, edge) = (self.gateway.pinned, self.gateway.edge);
        self.gateway.stop().await;
        let pinned = bind_with_retry(&pinned.to_string()).await;
        let edge = bind_with_retry(&edge.to_string()).await;
        self.gateway = start_gateway(
            &self.clock,
            &self.secrets,
            self.api.port,
            pinned,
            edge,
            None,
        )
        .await;
        self.gateway.gateway.wait_for_backplane().await;
    }

    /// The gateway stops and starts again, on the same ports, showing `identity`.
    pub async fn restart_gateway_with(&mut self, identity: TlsIdentity) {
        let (pinned, edge) = (self.gateway.pinned, self.gateway.edge);
        self.gateway.stop().await;
        let pinned = bind_with_retry(&pinned.to_string()).await;
        let edge = bind_with_retry(&edge.to_string()).await;
        self.gateway = start_gateway(
            &self.clock,
            &self.secrets,
            self.api.port,
            pinned,
            edge,
            Some(identity),
        )
        .await;
        self.gateway.gateway.wait_for_backplane().await;
    }

    /// A gateway certificate of this deployment's authority issued `days_ago` days ago for a year.
    pub fn gateway_identity_issued(&self, days_ago: i64) -> TlsIdentity {
        let then =
            orch_types::ManualClock::new(chrono::Utc::now() - chrono::Duration::days(days_ago));
        let (key, certificate) = self
            .secrets
            .authority()
            .issue_with_new_key(
                &Holder::Service {
                    service: ServiceName::Gateway,
                    names: NAMES.iter().map(|name| (*name).to_owned()).collect(),
                },
                365,
                &then,
            )
            .unwrap();
        TlsIdentity {
            chain: vec![certificate],
            key,
        }
    }

    /// A token for one machine, made as the system makes them.
    pub async fn token(&self) -> String {
        self.api
            .link
            .certificates()
            .issue_token(&TokenRequest {
                created_by: self.user,
                purpose: TokenFor::Machine,
                name_hint: None,
            })
            .await
            .unwrap()
            .token
    }

    /// A machine enrolls through the pinned port, trusting only the pin its
    /// token carries.
    pub async fn enroll(&self, name: &str) -> Enrolled {
        let token_text = self.token().await;
        self.enroll_with(&token_text, name).await.unwrap()
    }

    pub async fn enroll_with(
        &self,
        token_text: &str,
        name: &str,
    ) -> Result<Enrolled, (u16, String)> {
        let token: EnrollmentToken = token_text.parse().unwrap();
        let pending = PendingEnrollment::start().unwrap();
        let request = EnrollRequest {
            machine_id: None,
            token: token_text.to_owned(),
            csr_pem: pending.csr_pem().to_owned(),
            name: name.to_owned(),
            platform: Platform {
                os: Os::Linux,
                arch: Arch::X86_64,
            },
            connector_version: "0.1.0".to_owned(),
            protocol_versions: vec![orch_link_contract::version::PROTOCOL_VERSION],
            roles: vec![Role::Agent, Role::Environment],
        };
        let tls = pinned_client_config(
            ServerTrust::Pin(*token.pin()),
            Some(ServiceName::Gateway),
            None,
            Arc::clone(&self.clock),
        )
        .unwrap();
        let (status, body) = post_json(
            self.gateway.pinned,
            tls,
            ENROLL_PATH,
            &serde_json::to_string(&request).unwrap(),
            &[],
        )
        .await;
        if status != 201 {
            return Err((status, String::from_utf8_lossy(&body).into_owned()));
        }
        let reply: EnrollReply = serde_json::from_slice(&body).unwrap();
        let identity = pending
            .complete(&token, &reply, self.clock.as_ref())
            .unwrap();
        Ok(Enrolled { identity, reply })
    }

    /// The client configuration with which an enrolled machine reaches the
    /// pinned port.
    pub fn pinned_config(&self, enrolled: &Enrolled) -> Arc<ClientConfig> {
        pinned_client_config(
            ServerTrust::Authority(Box::new(self.secrets.ca_certificate())),
            Some(ServiceName::Gateway),
            Some(&enrolled.identity.tls().unwrap()),
            Arc::clone(&self.clock),
        )
        .unwrap()
    }

    /// An enrolled machine starts its link, trying the endpoints it was given
    /// in their order.
    pub fn start_machine(&self, enrolled: &Enrolled, endpoints: Vec<Endpoint>) -> Machine {
        self.start_machine_as(enrolled, endpoints, vec![Role::Agent, Role::Environment])
    }

    /// As [`World::start_machine`], with the roles the machine switches on.
    pub fn start_machine_as(
        &self,
        enrolled: &Enrolled,
        endpoints: Vec<Endpoint>,
        roles: Vec<Role>,
    ) -> Machine {
        let dir = self.machines_dir.path().join(format!(
            "{}-{}",
            enrolled.identity.machine_id,
            orch_types::new_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        self.start_machine_in(enrolled, endpoints, roles, &dir)
    }

    pub fn start_machine_in(
        &self,
        enrolled: &Enrolled,
        endpoints: Vec<Endpoint>,
        roles: Vec<Role>,
        dir: &Path,
    ) -> Machine {
        self.start_machine_with_gateway(
            enrolled,
            endpoints,
            roles,
            dir,
            Default::default(),
            Vec::new(),
        )
    }

    /// A fixed primary for regional tests; advertisements still contain the full catalogue.
    pub fn start_machine_on_gateway(
        &self,
        enrolled: &Enrolled,
        gateway: &str,
        roles: Vec<Role>,
    ) -> Machine {
        self.start_machine_with_reachability(enrolled, gateway, roles, Vec::new())
    }

    /// Block only auxiliary entrances, leaving each side's selected primary intact.
    pub fn start_machine_with_reachability(
        &self,
        enrolled: &Enrolled,
        gateway: &str,
        roles: Vec<Role>,
        denied_tunnel_urls: Vec<String>,
    ) -> Machine {
        let catalogue = self.config.gateway.advertised_gateways();
        let endpoints = catalogue
            .iter()
            .find(|entry| entry.id == gateway)
            .unwrap()
            .endpoints
            .iter()
            .filter(|endpoint| endpoint.trust == Trust::Pinned)
            .cloned()
            .collect();
        let dir = self.machines_dir.path().join(format!(
            "{}-{}",
            enrolled.identity.machine_id,
            orch_types::new_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        self.start_machine_with_gateway(
            enrolled,
            endpoints,
            roles,
            &dir,
            orch_link::gateways::PrimaryGateway {
                choice: orch_link_contract::gateways::GatewayChoice {
                    selection: orch_link_contract::gateways::GatewaySelection::Selected,
                    gateway_id: Some(gateway.to_owned()),
                },
                catalogue,
            },
            denied_tunnel_urls,
        )
    }

    fn start_machine_with_gateway(
        &self,
        enrolled: &Enrolled,
        endpoints: Vec<Endpoint>,
        roles: Vec<Role>,
        dir: &Path,
        gateway: orch_link::gateways::PrimaryGateway,
        denied_tunnel_urls: Vec<String>,
    ) -> Machine {
        self.start_ranked_machine(
            enrolled,
            endpoints,
            roles,
            dir,
            gateway,
            denied_tunnel_urls,
            None,
        )
    }

    /// Actual TLS/proof probes with authored RTT rankings; no claim of a physical WAN delay.
    pub fn start_automatic_machine(&self, enrolled: &Enrolled, scores: ProbeScores) -> Machine {
        let catalogue = self.config.gateway.advertised_gateways();
        let endpoints = catalogue
            .iter()
            .flat_map(|gateway| gateway.endpoints.iter())
            .filter(|endpoint| endpoint.trust == Trust::Pinned)
            .cloned()
            .collect();
        let dir = self
            .machines_dir
            .path()
            .join(format!("{}-automatic", enrolled.identity.machine_id));
        std::fs::create_dir_all(&dir).unwrap();
        self.start_ranked_machine(
            enrolled,
            endpoints,
            vec![Role::Agent],
            &dir,
            orch_link::gateways::PrimaryGateway {
                choice: Default::default(),
                catalogue,
            },
            Vec::new(),
            Some(scores),
        )
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "one native machine fixture also permits controlled verified probe rankings"
    )]
    fn start_ranked_machine(
        &self,
        enrolled: &Enrolled,
        endpoints: Vec<Endpoint>,
        roles: Vec<Role>,
        dir: &Path,
        gateway: orch_link::gateways::PrimaryGateway,
        denied_tunnel_urls: Vec<String>,
        probe_scores: Option<ProbeScores>,
    ) -> Machine {
        let public = public_client_config(
            root_store(&[self.secrets.ca_certificate()]).unwrap(),
            Arc::clone(&self.clock),
        )
        .unwrap();
        let pinned = self.pinned_config(enrolled);
        let prober = orch_connector_core::gateway_selection::HttpsGatewayProber::new(
            Arc::clone(&pinned),
            Arc::clone(&public),
            &self.secrets.ca_certificate(),
            Arc::clone(&self.clock),
        )
        .unwrap();
        let dialer =
            TlsDialer::new(Some(pinned), Some(public)).with_gateway_prober(Arc::new(prober));
        #[cfg(feature = "test-observers")]
        let observed_buffers = Arc::new(orch_link::tunnels::flow::Gauge::new());
        let link = MachineLink::start(
            MachineConfig {
                gateway,
                hosted_endpoints: None,
                follow_system_endpoints: false,
                machine_id: enrolled.identity.machine_id,
                connector_version: "0.1.0".to_owned(),
                platform: Platform {
                    os: Os::Linux,
                    arch: Arch::X86_64,
                },
                roles,
                proof: Some((
                    enrolled.identity.key.duplicate().unwrap(),
                    enrolled.identity.certificate.clone(),
                )),
                endpoints,
                data_dir: dir.to_owned(),
                spool: SpoolOptions {
                    max_bytes: 256 * 1024 * 1024,
                    max_age: Duration::from_secs(7 * 86_400),
                    segment_bytes: 8 * 1024 * 1024,
                },
                journal_keep: Duration::from_secs(24 * 3_600),
                connected: true,
                tunnels: TunnelOptions::default(),
                tunnel_gauge: {
                    #[cfg(feature = "test-observers")]
                    {
                        Some(Arc::clone(&observed_buffers))
                    }
                    #[cfg(not(feature = "test-observers"))]
                    {
                        None
                    }
                },
            },
            Arc::new(Reachable {
                dialer,
                denied_tunnel_urls,
                probe_scores,
            }),
            Arc::clone(&self.clock),
        )
        .unwrap();
        let handler = Arc::new(ScriptedHandler::default());
        link.serve(handler.clone() as Arc<dyn CommandHandler>);
        Machine {
            id: enrolled.identity.machine_id,
            link,
            handler,
            #[cfg(feature = "test-observers")]
            observed_buffers,
        }
    }

    /// Stops the gateway and the API, and closes the pool. The database is
    /// dropped when the world is, on a thread that blocks this one; a
    /// connection that was being opened by a task of the API at that moment
    /// would stay half made, and the server would wait for it for as long as
    /// it gives a connection to authenticate, a minute, before it let the
    /// database go.
    pub async fn stop(&mut self) {
        self.gateway.stop().await;
        self.api.stop().await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        self.db.pool().close().await;
    }
}

pub type ProbeScores = Arc<std::sync::Mutex<std::collections::HashMap<String, u64>>>;

struct Reachable {
    probe_scores: Option<ProbeScores>,
    dialer: TlsDialer,
    denied_tunnel_urls: Vec<String>,
}

#[async_trait]
impl Dialer for Reachable {
    async fn dial(&self, endpoint: &Endpoint) -> Result<orch_link::framing::Connection, DialError> {
        self.dialer.dial(endpoint).await
    }
    async fn dial_tunnel(
        &self,
        endpoint: &Endpoint,
    ) -> Result<orch_link::framing::Connection, DialError> {
        if self.denied_tunnel_urls.contains(&endpoint.url) {
            return Err(DialError::Connect("fixture entrance is unreachable".into()));
        }
        self.dialer.dial_tunnel(endpoint).await
    }
    async fn probe(
        &self,
        endpoint: &Endpoint,
    ) -> Result<orch_link_contract::gateways::GatewayMeasurement, DialError> {
        let mut sample = self.dialer.probe(endpoint).await?;
        if let Some(scores) = &self.probe_scores
            && let Some(score) = scores.lock().unwrap().get(&sample.gateway_id)
        {
            sample.round_trip_ms = *score;
        }
        Ok(sample)
    }
}

/// A machine that has enrolled.
pub struct Enrolled {
    pub identity: MachineIdentity,
    pub reply: EnrollReply,
}

impl Enrolled {
    pub fn endpoints(&self, trust: Trust) -> Vec<Endpoint> {
        self.reply
            .endpoints
            .iter()
            .filter(|endpoint| endpoint.trust == trust)
            .cloned()
            .collect()
    }
}

/// A machine's link, with what answers its commands.
pub struct Machine {
    pub id: Id,
    pub link: MachineLink,
    pub handler: Arc<ScriptedHandler>,
    #[cfg(feature = "test-observers")]
    pub observed_buffers: Arc<orch_link::tunnels::flow::Gauge>,
}

/// A port that nothing holds right now: found by binding and letting go.
pub fn reserve_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

/// One HTTPS request with a JSON body, over a connection of its own.
pub async fn post_json(
    address: SocketAddr,
    tls: Arc<ClientConfig>,
    path: &str,
    body: &str,
    headers: &[(&str, &str)],
) -> (u16, Vec<u8>) {
    request(address, tls, "POST", path, Some(body), headers).await
}

pub async fn request(
    address: SocketAddr,
    tls: Arc<ClientConfig>,
    method: &str,
    path: &str,
    body: Option<&str>,
    headers: &[(&str, &str)],
) -> (u16, Vec<u8>) {
    try_request(address, tls, method, path, body, headers)
        .await
        .unwrap()
}

/// As [`request`], saying why when the request did not get an answer: the
/// connection was refused, or ended before one came.
pub async fn try_request(
    address: SocketAddr,
    tls: Arc<ClientConfig>,
    method: &str,
    path: &str,
    body: Option<&str>,
    headers: &[(&str, &str)],
) -> Result<(u16, Vec<u8>), String> {
    let socket = TcpStream::connect(address)
        .await
        .map_err(|e| e.to_string())?;
    let stream = TlsConnector::from(tls)
        .connect(ServerName::try_from("127.0.0.1").unwrap(), socket)
        .await
        .map_err(|e| e.to_string())?;
    let (mut sender, connection) =
        hyper::client::conn::http1::handshake::<_, Full<Bytes>>(TokioIo::new(stream))
            .await
            .map_err(|e| e.to_string())?;
    tokio::spawn(connection);
    let mut builder = hyper::Request::builder()
        .method(method)
        .uri(path)
        .header("host", format!("127.0.0.1:{}", address.port()));
    if body.is_some() {
        builder = builder.header("content-type", "application/json");
    }
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder
        .body(Full::new(Bytes::from(body.unwrap_or_default().to_owned())))
        .unwrap();
    let response = sender
        .send_request(request)
        .await
        .map_err(|e| e.to_string())?;
    let status = response.status().as_u16();
    let bytes = response
        .into_body()
        .collect()
        .await
        .map_err(|e| e.to_string())?
        .to_bytes();
    Ok((status, bytes.to_vec()))
}
