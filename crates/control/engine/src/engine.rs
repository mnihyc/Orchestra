//! The engine: what it is made of, how it is started, and how work is found.
//!
//! An [`Engine`] is cheap to clone and holds the handles the requests of
//! every other module use. It keeps nothing in memory that a restart would
//! lose: the few things it does keep are hints (which threads somebody
//! thinks have work, which sessions it opened itself) and a missing hint is
//! made up for by the supervisor, which looks at the database again and
//! again. A process that is built anew on the same database goes on where
//! the last one stopped.

use crate::access::ResourceAccess;
use crate::commands::Commands;
use crate::config::EngineConfig;
use crate::error::EngineError;
use crate::harnesses::OpenSessions;
use crate::hosting::HostServices;
use crate::live::LiveSink;
use crate::tools::definitions::CallRate;
use crate::tools::manage::Plans;
use chrono::{DateTime, Utc};
use orch_blob_contract::store::BlobStore;
use orch_db::Db;
use orch_db::queries::threads;
use orch_types::{Clock, Id};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, RwLock};
use tokio::sync::Notify;
use tokio::time::Instant;

/// What an engine is made from.
pub struct EngineParts {
    /// The database.
    pub db: Db,
    /// Where the time comes from.
    pub clock: Arc<dyn Clock>,
    /// The waits of the engine.
    pub config: EngineConfig,
    /// The machine link, as far as commands go.
    pub commands: Arc<dyn Commands>,
    /// The resource side of the access engine.
    pub access: Arc<dyn ResourceAccess>,
    /// Where growing text is forwarded.
    pub live: Arc<dyn LiveSink>,
}

impl std::fmt::Debug for EngineParts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineParts").finish_non_exhaustive()
    }
}

/// The shared state of an engine.
pub struct Inner {
    pub(crate) db: Db,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) config: EngineConfig,
    pub(crate) commands: Arc<dyn Commands>,
    pub(crate) access: Arc<dyn ResourceAccess>,
    pub(crate) live: Arc<dyn LiveSink>,
    pub(crate) sessions: Mutex<OpenSessions>,
    /// The threads whose follow-up work is being carried out, and whether
    /// more was asked for meanwhile.
    pub(crate) flights: Mutex<HashMap<Id, bool>>,
    database_recoveries: Mutex<HashMap<&'static str, crate::database_retry::Episode>>,
    /// The threads somebody thinks have work, and when that was thought.
    pub(crate) wakes: Mutex<HashMap<Id, Instant>>,
    /// The last active goal examined by the supervisor's bounded round-robin pass.
    pub(crate) goal_cursor: Mutex<Option<Id>>,
    /// The last thread blocked by a cause of its own that the recheck looked at: it goes round them all, a page a pass.
    pub(crate) blocked_cursor: Mutex<Option<Id>>,
    pub(crate) signal: Notify,
    /// Tells the task that hands woken threads to their work ([`Engine::deliver_wakes`]) that one was woken.
    pub(crate) woken: Notify,
    pub(crate) stopped: tokio_util::sync::CancellationToken,
    pub(crate) started: AtomicBool,
    pub(crate) ask_runtime: AtomicBool,
    /// How many sweeps of everything that may be due the supervisor has made.
    pub(crate) sweeps: AtomicU64,
    /// When the indexer of search by meaning last began a turn here, whether one runs, and how many seconds the
    /// system's tuning puts between turns (as last read; the shipped default until then).
    pub(crate) indexed: Mutex<Option<Instant>>,
    pub(crate) indexing: AtomicBool,
    pub(crate) index_every: AtomicU64,
    /// What making a unit asks of the program the engine lives in, once that has been attached.
    pub(crate) host_services: RwLock<Option<Arc<dyn HostServices>>>,
    /// What answers the four port tools, once the program the engine lives in has attached it.
    pub(crate) port_tools: RwLock<Option<Arc<dyn crate::tools::ports::PortTools>>>,
    pub(crate) read_tools: RwLock<Option<Arc<dyn crate::tools::read_tools::ReadTools>>>,
    /// The API's existing scheduled-input producer, reached by the managed schedule tool.
    pub(crate) schedule_tools: RwLock<Option<Arc<dyn crate::tools::schedule::ScheduleTools>>>,
    pub(crate) capability_services:
        RwLock<Option<Arc<orch_provider_contract::builtins::BuiltinSources>>>,
    /// What keeps the files of copies shared with agents, once that has been attached.
    pub(crate) parcels: RwLock<Option<Arc<dyn crate::sharing::Parcels>>>,
    /// What writes the forms of a single export that need the API's views, once that has been attached (the
    /// export of a place).
    pub(crate) forms: RwLock<Option<Arc<dyn crate::exports::Forms>>>,
    /// When the schedule of environments last looked at what is due.
    pub(crate) reaped: Mutex<Option<Instant>>,
    /// When this process last examined age-based node retention.
    pub(crate) retained: Mutex<Option<Instant>>,
    /// Coalesced native cache work, independent of the supervisor's machine checks.
    pub(crate) agent_history: Mutex<crate::agent_history::Memory>,
    /// The environments on people's machines that this process is attaching now.
    pub(crate) attaching: Mutex<HashSet<Id>>,
    /// Serializes live mount resolution and acknowledgments; inactive entries own no locks.
    pub(crate) mount_changes: Mutex<HashMap<Id, std::sync::Weak<tokio::sync::Mutex<()>>>>,
    pub(crate) harness_starts:
        Mutex<HashMap<crate::harnesses::HarnessKey, std::sync::Weak<tokio::sync::Mutex<()>>>>,
    /// The calls the agents of threads made of Orch's tools in the last minute.
    pub(crate) call_rate: Mutex<CallRate>,
    /// What the agents of threads were told `manage_shared` would do, and have not yet confirmed.
    pub(crate) manage_plans: Mutex<Plans>,
    /// When the usage caps of a thread's running turn were last looked at (a hint that thins the looks out).
    pub(crate) cap_checks: Mutex<HashMap<Id, DateTime<Utc>>>,
    /// The threads whose caps a look waits to make when the window of the last look ends: a report came inside it.
    pub(crate) cap_looks_due: Mutex<HashSet<Id>>,
    /// The caps, and the person for one counted per person, whose running turns are being stopped.
    pub(crate) cap_stops: Mutex<HashSet<(Id, Option<Id>)>>,
    /// When room in a cap may have been made and the threads that wait for it were not yet looked at.
    pub(crate) room_made: Mutex<Option<Instant>>,
    /// Whether the threads that wait for room are being looked at now.
    pub(crate) releasing: AtomicBool,
    /// The cap that a thread was last found to wait for: what a pass that releases waiting threads reads
    /// right after it looked at one, so that no thread a full cap covers overtakes it.
    pub(crate) cap_waits: Mutex<HashMap<Id, Id>>,
    /// The store of content, once the program the engine lives in has attached it.
    pub(crate) blobs: OnceLock<Arc<dyn BlobStore>>,
    /// The idle environments that this process is stopping now.
    pub(crate) stopping: Mutex<HashSet<Id>>,
    /// The units stopped by force whose host confirmations this process is following.
    pub(crate) forced_stops: Mutex<HashSet<Id>>,
    /// The threads whose Stops, or the work that follows them, a task of this process is carrying out now.
    pub(crate) stops: Mutex<HashMap<Id, Arc<tokio::sync::Notify>>>,
    pub(crate) decision_settlements: Mutex<HashSet<Id>>,
    pub(crate) approval_notifications: Mutex<HashSet<Id>>,
    pub(crate) start_waits: Mutex<HashMap<Id, tokio_util::sync::CancellationToken>>,
    pub(crate) preparation_reads: Mutex<HashMap<Id, (Id, tokio_util::sync::CancellationToken)>>,
    /// At most one end publication per thread; seals of later turns remain independent.
    pub(crate) end_publications: Mutex<HashSet<Id>>,
    /// The manifests of recordings before a turn found already to cover their directory.
    pub(crate) verified_manifests: Mutex<crate::source::VerifiedManifests>,
    /// Current browser profiles, counts and the API's volatile transport.
    pub(crate) browser_memory: Arc<crate::browsers::Memory>,
    /// Display sealing and transient-list hooks supplied by the API.
    pub(crate) display_memory: Arc<crate::displays::Memory>,
    /// Native command observations and reviews are strictly volatile.
    pub(crate) background: crate::background::Memory,
    // The part that forks and switches: what writes the text of a summary handoff, once something
    // better than the transcript has been attached.
    pub(crate) handoff: RwLock<Option<Arc<dyn crate::fork_history::Handoff>>>,
    /// Additional summary producers; the built-in model is constructed per call with its host port.
    pub(crate) summarizers:
        RwLock<HashMap<String, Arc<dyn orch_summarizer_contract::summarizer::Summarizer>>>,
    /// What this process remembers of the credentials that left their providers (the part that keeps
    /// providers): the copies issued under each lease, and the returns under way.
    pub(crate) credentials: Mutex<crate::credentials::Issuing>,
}

/// The thread engine.
#[derive(Clone)]
pub struct Engine {
    pub(crate) inner: Arc<Inner>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine").finish_non_exhaustive()
    }
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Engine {
    /// An engine over `parts`. Nothing runs until [`Engine::start`].
    #[must_use]
    pub fn new(parts: EngineParts) -> Self {
        let EngineParts {
            db,
            clock,
            config,
            commands,
            access,
            live,
        } = parts;
        let plans_kept = config.manage_plan_kept;
        Self {
            inner: Arc::new(Inner {
                db,
                clock,
                config,
                commands,
                access,
                live,
                sessions: Mutex::new(OpenSessions::default()),
                flights: Mutex::new(HashMap::new()),
                database_recoveries: Mutex::new(HashMap::new()),
                wakes: Mutex::new(HashMap::new()),
                goal_cursor: Mutex::new(None),
                blocked_cursor: Mutex::new(None),
                signal: Notify::new(),
                woken: Notify::new(),
                stopped: tokio_util::sync::CancellationToken::new(),
                started: AtomicBool::new(false),
                ask_runtime: AtomicBool::new(false),
                sweeps: AtomicU64::new(0),
                indexed: Mutex::new(None),
                indexing: AtomicBool::new(false),
                index_every: AtomicU64::new(INDEX_EVERY_SECS),
                host_services: RwLock::new(None),
                port_tools: RwLock::new(None),
                read_tools: RwLock::new(None),
                schedule_tools: RwLock::new(None),
                capability_services: RwLock::new(None),
                parcels: RwLock::new(None),
                forms: RwLock::new(None),
                reaped: Mutex::new(None),
                retained: Mutex::new(None),
                agent_history: Mutex::new(crate::agent_history::Memory::default()),
                attaching: Mutex::new(HashSet::new()),
                mount_changes: Mutex::new(HashMap::new()),
                harness_starts: Mutex::new(HashMap::new()),
                call_rate: Mutex::new(CallRate::default()),
                manage_plans: Mutex::new(Plans::new(plans_kept)),
                cap_checks: Mutex::new(HashMap::new()),
                cap_looks_due: Mutex::new(HashSet::new()),
                cap_stops: Mutex::new(HashSet::new()),
                room_made: Mutex::new(None),
                releasing: AtomicBool::new(false),
                cap_waits: Mutex::new(HashMap::new()),
                blobs: OnceLock::new(),
                stopping: Mutex::new(HashSet::new()),
                forced_stops: Mutex::new(HashSet::new()),
                stops: Mutex::new(HashMap::new()),
                decision_settlements: Mutex::new(HashSet::new()),
                approval_notifications: Mutex::new(HashSet::new()),
                start_waits: Mutex::new(HashMap::new()),
                preparation_reads: Mutex::new(HashMap::new()),
                end_publications: Mutex::new(HashSet::new()),
                verified_manifests: Mutex::new(crate::source::VerifiedManifests::default()),
                browser_memory: Arc::new(crate::browsers::Memory::default()),
                display_memory: Arc::new(crate::displays::Memory::default()),
                background: crate::background::Memory::default(),
                handoff: RwLock::new(None),
                summarizers: RwLock::new(HashMap::new()),
                credentials: Mutex::new(crate::credentials::Issuing::default()),
            }),
        }
    }

    /// Attaches the store of content: what the engine reads from it (the list of a snapshot) and
    /// writes to it (the list of files to be written into a workspace). Attached once; asked again
    /// it does nothing.
    pub fn attach_blobs(&self, blobs: Arc<dyn BlobStore>) {
        let _ = self.inner.blobs.set(blobs);
    }

    /// The store of content, if it was attached.
    #[must_use]
    pub fn blobs(&self) -> Option<Arc<dyn BlobStore>> {
        self.inner.blobs.get().cloned()
    }

    /// The database.
    #[must_use]
    pub fn db(&self) -> &Db {
        &self.inner.db
    }

    /// The waits of the engine.
    #[must_use]
    pub fn config(&self) -> &EngineConfig {
        &self.inner.config
    }

    /// Attaches what making a unit asks of the program the engine lives in: the token its connector
    /// enrolls with, the address it dials and the programs it runs. What was attached before is
    /// replaced, by a program that knows better than the default it started with.
    pub fn attach_host_services(&self, services: Arc<dyn HostServices>) {
        *self
            .inner
            .host_services
            .write()
            .unwrap_or_else(PoisonError::into_inner) = Some(services);
    }

    /// What making a unit asks of the program the engine lives in, if it was attached.
    #[must_use]
    pub fn host_services(&self) -> Option<Arc<dyn HostServices>> {
        self.inner
            .host_services
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Whether [`Engine::stop`] was called.
    pub(crate) fn is_stopped(&self) -> bool {
        self.inner.stopped.is_cancelled()
    }

    /// Stops what [`Engine::start`] started. Work in hand is left where it
    /// is in the database, for the next process to take up.
    pub fn stop(&self) {
        self.inner.stopped.cancel();
        for waiting in lock(&self.inner.start_waits).values() {
            waiting.cancel();
        }
        for (_, reading) in lock(&self.inner.preparation_reads).values() {
            reading.cancel();
        }
        self.stop_agent_history();
        self.inner.signal.notify_waiters();
        self.inner.woken.notify_waiters();
    }

    /// How many sweeps of everything that may be due the supervisor has begun. It goes up by one a second at
    /// rest in a deployment; a figure that rises much faster says that something asks for a sweep over and
    /// over (`kick`).
    #[must_use]
    pub fn sweeps_run(&self) -> u64 {
        self.inner.sweeps.load(Ordering::Relaxed)
    }

    /// Asks that the work of `thread` be looked at soon, after the
    /// transaction that asked has had time to commit. A hint: the supervisor
    /// finds the same work by itself. The woken thread is handed to its work
    /// by the engine's own task for wakes, not by a sweep of everything else.
    pub fn wake(&self, thread: Id) {
        lock(&self.inner.wakes).insert(thread, Instant::now());
        self.inner.woken.notify_one();
    }
}

// ---------------------------------------------------------------- supervision

/// The seconds between turns of the indexer before the system's `search.semantic.tuning` is read: its shipped
/// `interval_secs`.
const INDEX_EVERY_SECS: u64 = 10;

impl Engine {
    /// Starts what runs beside requests: the supervisor, which looks at the
    /// database again and again for work that is due and carries it out. A
    /// process that is started on a database that another process left in
    /// the middle of its work finds that work by the same looking. Called
    /// once; asked again it does nothing.
    pub fn start(&self) {
        if self.inner.started.swap(true, Ordering::SeqCst) {
            return;
        }
        let engine = self.clone();
        tokio::spawn(async move { engine.supervise().await });
        let engine = self.clone();
        tokio::spawn(async move { engine.follow_forced_stops().await });
        let engine = self.clone();
        tokio::spawn(async move { engine.deliver_wakes().await });
        let engine = self.clone();
        tokio::spawn(async move { engine.write_held_text().await });
        let engine = self.clone();
        tokio::spawn(async move {
            if let Err(error) = engine.repair_context_search().await {
                tracing::warn!(%error, "legacy conversation search text awaits repair; injected context stays excluded");
            }
        });
    }

    /// Hands every woken thread to its work ([`Engine::dispatch`]) once its wake is a grace old (so that the
    /// transaction that asked has committed), by itself and never behind a sweep: under load one sweep of
    /// everything else takes seconds, and every step of every turn waited for the next one (C-turns), while
    /// every wake also started a whole sweep. The supervisor's sweep, once a second, still finds the same
    /// work, and a thread has one task of work at a time whoever asks.
    async fn deliver_wakes(&self) {
        let grace = self.inner.config.post_commit_grace;
        while !self.is_stopped() {
            let next = lock(&self.inner.wakes)
                .values()
                .map(|at| (*at + grace).saturating_duration_since(Instant::now()))
                .min();
            match next {
                None => tokio::select! {
                    ()=self.inner.woken.notified()=>{},
                    ()=self.inner.stopped.cancelled()=>return,
                },
                Some(wait) if !wait.is_zero() => {
                    tokio::select! {
                        () = self.inner.woken.notified() => {}
                        () = tokio::time::sleep(wait) => {}
                        () = self.inner.stopped.cancelled() => return,
                    }
                }
                Some(_) => {}
            }
            let ripe: Vec<Id> = {
                let mut wakes = lock(&self.inner.wakes);
                let ripe: Vec<Id> = wakes
                    .iter()
                    .filter(|(_, at)| at.elapsed() >= grace)
                    .map(|(thread, _)| *thread)
                    .collect();
                for thread in &ripe {
                    wakes.remove(thread);
                }
                ripe
            };
            for thread in ripe {
                if self.is_stopped() {
                    return;
                }
                self.dispatch(thread);
            }
        }
    }

    async fn recovery_step<T>(
        &self,
        operation: &'static str,
        work: impl std::future::Future<Output = Result<T, EngineError>>,
    ) -> Option<T> {
        // A sweep that is under way when the engine is stopped goes no further than the step in hand: its
        // remaining steps are the next process's, and a stop does not wait for the whole sweep of a large database.
        if self.is_stopped()
            || lock(&self.inner.database_recoveries)
                .get(operation)
                .is_some_and(|episode| !episode.ready())
        {
            return None;
        }
        match work.await {
            Ok(value) => {
                lock(&self.inner.database_recoveries).remove(operation);
                Some(value)
            }
            Err(error) => {
                if !lock(&self.inner.database_recoveries).contains_key(operation) {
                    let policy = crate::database_retry::Policy::load(self.db()).await;
                    lock(&self.inner.database_recoveries)
                        .entry(operation)
                        .or_insert_with(|| policy.episode());
                }
                if let Some(code) = error.data_code() {
                    let report = lock(&self.inner.database_recoveries)
                        .get_mut(operation)
                        .and_then(|episode| {
                            let report = episode.failed().1;
                            episode.reject();
                            report
                        });
                    if let Some(failures) = report {
                        tracing::error!(
                            operation,
                            sqlstate = code,
                            failures,
                            "background data was refused; fresh state is needed before it is reconsidered"
                        );
                    }
                    return None;
                }
                let report = lock(&self.inner.database_recoveries)
                    .get_mut(operation)
                    .and_then(|episode| episode.failed().1);
                if let Some(failures) = report {
                    tracing::warn!(
                        operation,
                        failures,
                        "background work is waiting for database recovery"
                    );
                }
                None
            }
        }
    }

    pub(crate) fn fresh_database_work(&self) {
        for episode in lock(&self.inner.database_recoveries).values_mut() {
            episode.reconsider();
        }
    }

    async fn supervise(&self) {
        if let Err(error) = self.reconcile_startup().await {
            tracing::warn!(%error, "startup supervision could not be restored; ordinary sweeps continue recovery");
        }
        let mut last_recheck: Option<Instant> = None;
        while !self.is_stopped() {
            let recheck =
                last_recheck.is_none_or(|at| at.elapsed() >= self.inner.config.recheck_every);
            if recheck {
                last_recheck = Some(Instant::now());
            }
            // One sweep contains every recovery branch; do not embed it again in
            // both the supervisor and the task that polls the supervisor.
            self.inner.sweeps.fetch_add(1, Ordering::Relaxed);
            self.recovery_step("engine sweep", Box::pin(self.sweep(recheck)))
                .await;
            let pause = if lock(&self.inner.wakes).is_empty() {
                self.inner.config.sweep_every
            } else {
                self.inner.config.post_commit_grace
            };
            tokio::select! {
                () = self.inner.signal.notified() => {}
                () = tokio::time::sleep(pause) => {}
                () = self.inner.stopped.cancelled() => return,
            }
            // A wake is held back for as long as the transaction behind it may
            // take to commit.
            if !lock(&self.inner.wakes).is_empty() {
                tokio::select! {
                    ()=tokio::time::sleep(self.inner.config.post_commit_grace)=>{},
                    ()=self.inner.stopped.cancelled()=>return,
                }
            }
        }
    }

    /// One look at everything that may be due.
    async fn sweep(&self, recheck: bool) -> Result<(), EngineError> {
        let grace = self.inner.config.post_commit_grace;
        let ripe: Vec<Id> = {
            let mut wakes = lock(&self.inner.wakes);
            let ripe: Vec<Id> = wakes
                .iter()
                .filter(|(_, at)| at.elapsed() >= grace)
                .map(|(thread, _)| *thread)
                .collect();
            for thread in &ripe {
                wakes.remove(thread);
            }
            ripe
        };
        let batch = self.inner.config.sweep_batch;
        // A person's Stop comes before everything else the sweep looks at, and is handed to a task of its
        // thread that the sweep does not wait for.
        self.recovery_step("keep_stops", self.keep_stops()).await;
        if recheck {
            self.recovery_step("keep_pool_uses", self.keep_pool_uses())
                .await;
        }
        self.recovery_step(
            "keep_decision_settlements",
            self.keep_decision_settlements(),
        )
        .await;
        // A commit may skip a busy thread; idle threads still get their durable file work paid.
        self.recovery_step("invalidate_work", self.invalidate_work())
            .await;
        self.recovery_step(
            "keep_approval_notifications",
            self.keep_approval_notifications(),
        )
        .await;
        self.recovery_step("reap", crate::tools::source::reap(self, None))
            .await;
        self.recovery_step(
            "closed side history",
            crate::side_threads::history::reap_closed(self),
        )
        .await;
        self.recovery_step("sweep_running_requests", self.sweep_running_requests(batch))
            .await;
        self.recovery_step("reconcile_networks", self.reconcile_networks())
            .await;
        // Providers, and the leases that no turn holds, come before the threads they decide.
        self.keep_providers().await;
        // Environments: the jobs that make and remove them, and what is due for removal or stopping.
        self.keep_environments().await;
        self.recovery_step("keep_live_mount_facts", self.keep_live_mount_facts())
            .await;
        self.recovery_step("keep_call_recoveries", self.keep_call_recoveries())
            .await;
        // Summaries claim their own work and await providers in independent tasks.
        self.recovery_step("keep_summaries", self.keep_summaries())
            .await;
        // Search by meaning indexes in a task of its own, one turn at a time, never holding the sweep.
        self.keep_indexing_due();
        let mut due: Vec<Id> = ripe;
        {
            let mut conn = self.inner.db.acquire().await?;
            due.extend(
                threads::threads_in_state(&mut conn, threads::thread_state::STARTING, batch)
                    .await?,
            );
            due.extend(
                threads::delivering_inputs_of_running_turns(&mut conn, batch)
                    .await?
                    .into_iter()
                    .map(|input| input.thread_id),
            );
            due.extend(threads::offline::due(&mut conn, self.inner.clock.now(), batch).await?);
            due.extend(
                threads::interrupted_active_turns(&mut conn, batch)
                    .await?
                    .into_iter()
                    .map(|turn| turn.thread_id),
            );
            if recheck {
                due.extend(threads::threads_with_waiting_inputs(&mut conn, batch).await?);
                let after = *lock(&self.inner.goal_cursor);
                let (goals, next) = orch_db::queries::goals::threads_with_goal_work(
                    &mut conn,
                    self.inner.clock.now(),
                    after,
                    batch,
                )
                .await?;
                *lock(&self.inner.goal_cursor) = next;
                due.extend(goals);
                let after = *lock(&self.inner.blocked_cursor);
                let (blocked, next) = threads::threads_blocked_by_their_own_cause(
                    &mut conn,
                    crate::preflight::CAUSES_OF_THE_THREAD,
                    after,
                    batch,
                )
                .await?;
                *lock(&self.inner.blocked_cursor) = next;
                due.extend(blocked);
            }
            // A turn's end that is still to be observed, after the commit that ended it.
            due.extend(orch_db::queries::source::threads_with_end_due(&mut conn, batch).await?);
            due.extend(threads::threads_with_turn_end_work(&mut conn, batch).await?);
        }
        due.extend(self.threads_with_decisions_to_deliver().await?);
        due.extend(self.threads_with_leases_to_close().await?);
        self.sync_presence(batch).await?;
        self.recovery_step(
            "expire_capability_requests",
            self.expire_capability_requests(),
        )
        .await;
        self.recovery_step("expire_chat_memberships", self.expire_chat_memberships())
            .await;
        self.recovery_step("expire_access_requests", self.expire_access_requests())
            .await;
        self.recovery_step(
            "reconcile_source_requests",
            self.reconcile_source_requests(),
        )
        .await;
        due.sort_unstable();
        due.dedup();
        for thread in due {
            self.dispatch(thread);
        }
        // The threads that wait for room in a usage cap are looked at together, the one whose oldest input is
        // oldest first, so that a cap behaves as a queue: when room is made, the first of them it fits starts.
        if !self.inner.releasing.load(Ordering::SeqCst) && (self.take_room_made() || recheck) {
            let engine = self.clone();
            tokio::spawn(async move {
                engine
                    .recovery_step("release_waiting_threads", engine.release_waiting_threads())
                    .await;
            });
        }
        Ok(())
    }

    /// Blocks the threads whose turn runs on a machine that went away, and
    /// puts back those whose machine came back, from what the database
    /// knows of presence.
    async fn sync_presence(&self, batch: i64) -> Result<(), EngineError> {
        let (away, back) = {
            let mut conn = self.inner.db.acquire().await?;
            (
                threads::running_threads_on_offline_machines(&mut conn, batch).await?,
                threads::offline_threads_on_online_machines(&mut conn, batch).await?,
            )
        };
        for thread in away {
            self.block_as_offline(thread).await?;
        }
        for thread in back {
            self.restore_after_offline(thread).await?;
            self.wake(thread);
        }
        Ok(())
    }

    /// Begins a turn of the indexer of search by meaning when its interval has passed and none runs here.
    fn keep_indexing_due(&self) {
        let every =
            std::time::Duration::from_secs(self.inner.index_every.load(Ordering::Relaxed).max(1));
        {
            let mut last = lock(&self.inner.indexed);
            if last.is_some_and(|at: Instant| at.elapsed() < every) {
                return;
            }
            *last = Some(Instant::now());
        }
        if self.inner.indexing.swap(true, Ordering::SeqCst) {
            return;
        }
        let engine = self.clone();
        tokio::spawn(async move {
            if let Err(error) = engine.keep_indexing().await {
                tracing::warn!(%error, "search by meaning could not look for work; its next turn looks again");
            }
            engine.inner.indexing.store(false, Ordering::SeqCst);
        });
    }

    /// The threads that have a forwarded lease closed whose provider has not been told, a page at a time through
    /// the window, however many leases closed in it.
    async fn threads_with_leases_to_close(&self) -> Result<Vec<Id>, EngineError> {
        let mut after = (
            crate::config::decisions_since(self.inner.clock.now()),
            Id::nil(),
        );
        let mut due = Vec::new();
        loop {
            let page = {
                let mut conn = self.inner.db.acquire().await?;
                threads::leases_closed_after(&mut conn, None, after, self.inner.config.sweep_batch)
                    .await?
            };
            let full =
                i64::try_from(page.len()).unwrap_or(i64::MAX) >= self.inner.config.sweep_batch;
            for lease in page {
                after = (lease.closed_at.unwrap_or(after.0), lease.id);
                if self.lease_needs_close(&lease).await? {
                    due.push(lease.thread_id);
                }
            }
            if !full {
                return Ok(due);
            }
        }
    }

    /// Carries out the outstanding work of a thread in a task of its own. Of
    /// two asks for one thread at once the second makes the first look again
    /// when it is done, so a thread has one such task at a time.
    pub(crate) fn dispatch(&self, thread: Id) {
        tracing::debug!(target:"orch_engine::terminal_work",%thread,phase="dispatch",outcome="enter",stopped=self.is_stopped());
        {
            let mut flights = lock(&self.inner.flights);
            if let Some(again) = flights.get_mut(&thread) {
                *again = true;
                return;
            }
            flights.insert(thread, false);
        }
        let engine = self.clone();
        tokio::spawn(async move {
            let mut retry = None;
            let mut rejected: Option<String> = None;
            loop {
                // Named for the development guard, which reports a transaction held long or a
                // pooled connection asked for while this task holds one.
                if engine.is_stopped() {
                    lock(&engine.inner.flights).remove(&thread);
                    return;
                }
                let result = if let Some(code) = rejected.as_deref() {
                    engine.fail_storage_work(thread, code).await
                } else {
                    orch_db::pool::serving("thread work", Box::pin(engine.reconcile(thread))).await
                };
                if let Err(error) = result {
                    if rejected.is_none()
                        && let Some(code) = error.data_code()
                    {
                        // From now on only its safe gap is retried, never the rejected work.
                        rejected = Some(code.to_owned());
                        continue;
                    }
                    if retry.is_none() {
                        retry = Some(
                            crate::database_retry::Policy::load(engine.db())
                                .await
                                .episode(),
                        );
                    }
                    if let Some(episode) = retry.as_mut() {
                        let (pause, report) = episode.failed();
                        // Only the database's own failure waits for its recovery; anything else is said
                        // in its own words, so that a refusal is never taken for an outage.
                        if let Some(failures) = report {
                            if error.is_database() {
                                tracing::warn!(%thread,failures,%error,"thread work is waiting for database recovery");
                            } else {
                                tracing::warn!(%thread,failures,%error,"thread work failed and is tried again");
                            }
                        }
                        // Reconciliation returned and released its transaction before this wait.
                        if !crate::database_retry::wait(pause, &engine.inner.stopped).await {
                            lock(&engine.inner.flights).remove(&thread);
                            return;
                        }
                    }
                    continue;
                } else if let Some(episode) = retry.as_mut() {
                    episode.recovered();
                }
                rejected = None;
                let mut flights = lock(&engine.inner.flights);
                match flights.get_mut(&thread) {
                    Some(again) if *again && !engine.is_stopped() => *again = false,
                    _ => {
                        flights.remove(&thread);
                        break;
                    }
                }
            }
        });
    }

    /// The providers' state changed: the threads that were blocked for
    /// want of it are looked at.
    pub async fn reevaluate_provider(&self, provider: Id) -> Result<usize, EngineError> {
        let blocked = {
            let mut conn = self.inner.db.acquire().await?;
            threads::blocked_threads_of_provider(&mut conn, provider, None).await?
        };
        for thread in &blocked {
            self.wake(*thread);
        }
        Ok(blocked.len())
    }

    /// The job that makes or starts a provider's unit has ended, and its end is committed: the threads whose
    /// start waits for the unit are looked at, so that they see what became of it. Those on their way to wait
    /// for it are looked at too (one that has found the job and not yet said that it waits stands at an earlier
    /// step). Not before the end is committed: a thread that looks while the unit is failed and the job is not
    /// yet over would make another.
    pub(crate) async fn reevaluate_starts_waiting_for_provider(
        &self,
        provider: Id,
    ) -> Result<usize, EngineError> {
        let waiting = {
            let mut conn = self.inner.db.acquire().await?;
            threads::starting_threads_of_provider(&mut conn, provider).await?
        };
        for thread in &waiting {
            self.wake(*thread);
        }
        Ok(waiting.len())
    }

    /// An environment's state changed: the threads that were blocked for
    /// want of it are looked at.
    pub async fn reevaluate_environment(&self, environment: Id) -> Result<usize, EngineError> {
        let blocked = {
            let mut conn = self.inner.db.acquire().await?;
            threads::blocked_threads_of_environment(&mut conn, environment).await?
        };
        for thread in &blocked {
            self.wake(*thread);
        }
        Ok(blocked.len())
    }

    /// Current configuration or committed build facts can release only their waiting binding inputs.
    pub async fn reevaluate_bindings(
        &self,
        machine: Option<Id>,
        environment: Option<Id>,
    ) -> Result<usize, EngineError> {
        let blocked: Vec<Id> = {
            let mut conn = self.inner.db.acquire().await?;
            threads::invalid_bindings_of(&mut conn, machine, environment).await?
        };
        for thread in &blocked {
            self.wake(*thread);
        }
        Ok(blocked.len())
    }
}
