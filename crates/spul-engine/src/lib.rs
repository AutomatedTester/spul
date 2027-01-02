//! The wired engine: what the daemon's methods do, joined to the crates that
//! do the work. It grows one method at a time; every method
//! it does not override still answers `not_implemented`.
//!
//! Today: `build.run` and `test.run` through the build driver,
//! `timeline.query` from the timeline store, and browser sessions
//! (`app.open`, `act.perform`, `tree.get`, `assert.state`,
//! `assert.history`) in real Chrome over WebDriver BiDi, and
//! `timeline.diverge` through spul-diverge, and the virtual clock
//! (`clock.advance`, `clock.now`) that `spul.toml`'s `[world]` declares,
//! browserless sessions (`http.send`), which run a slice of `[services]`
//! for an API test,
//! and snapshots (`snapshot.save`, `snapshot.restore`) of a session's
//! browser state, and `component.mount`, which mounts a component from
//! `spul.toml`'s `[components]` alone in its harness page, and
//! `graph.gaps`, what a change leaves untested.
//! Every run is recorded with the commit it ran at, so a run's evidence
//! outlives it.

mod beside;
mod browser;
mod components;
mod contracts;
mod front;
mod gaps;
mod gate;
mod git;
pub mod home;
mod kept;
mod misses;
mod native;
mod promote;
pub mod record;
mod redact;
mod requests;
mod shared;
mod slice;
mod snapshots;
pub mod timed;
mod trace;
mod verdict;
pub mod view;
pub mod world;

pub use browser::{clock_preload_script, idle_preload_script, Launches, CLOCK_PROBE, IDLE_PROBE};
pub use native::{NativeApp, NativeApps};

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
    time::{SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use serde_json::json;
use spul_browser::finder::Finder;
use spul_build::driver::{Driver, Report};
use spul_daemon::engine::{Engine, EngineResult, KeptRun, PromoteTarget, Sent, Session, Written};
use spul_daemon::promote::Step;
use spul_diverge::baseline::CheckedOut;
use spul_protocol::protocol::{GraphGapsParams, GraphGapsResult};
use spul_protocol::{
    codes::ErrorCode,
    protocol::{
        ActPerformParams, ActPerformResult, AppLifecycleParams, AppLifecycleResult, AppOpenParams,
        AppOpenResult, AssertHistoryParams, AssertResult, AssertStateParams, BuildRunParams,
        Capability, ClockAdvanceParams, ClockAdvanceResult, ClockState, ComponentMountParams,
        ComponentMountResult, ContractCheckParams, ContractCheckResult, DivergeParams,
        DivergeResult, Error, ErrorKind, FirstChange, HttpSendParams, HttpSendResult, ItemOutcome,
        Locator, Method, NextCall, Node, Outcome, ProbeAccess, RequestListParams, RunItem,
        SessionClient, SessionPromoteParams, SessionSnapshot, SnapshotInfo, SnapshotKey,
        SnapshotRestoreParams, SnapshotSaveParams, TestRunParams, TimelineQueryParams,
    },
    timeline::{Event, Run, RunOutcome, Stream},
    tool::{ToolError, ToolResult},
    world::World,
};
use spul_timeline::{Hash, Query, RunOptions, Store, TimelineWriter};
use spul_world::redact::Redactor;

use crate::redact::Redacted;

/// How long a passing run that divergence no longer needs is kept, so a
/// recent run can still be read back or compared by name.
pub const PRUNE_WINDOW: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

/// How often opening a repo prunes it, at most.
const PRUNE_EVERY: std::time::Duration = std::time::Duration::from_secs(3600);
/// How long a shutdown waits for builds and tests: what they run is
/// killed before this, and then they have only to hear of it.
const STOP_CEILING: std::time::Duration = std::time::Duration::from_secs(8);

/// The engine `spul up` and the built-in daemon run.
pub struct Wired {
    /// The build driver. Reading its graph needs no turn, so a session can
    /// work out its snapshot while a run is going.
    driver: Arc<Driver>,
    /// The driver keeps state on disk (test results, nextest reports), so
    /// runs take turns: each holds this for its whole length.
    turn: Arc<Mutex<()>>,
    /// Held for reading while `graph.gaps` looks, which may be in a copy of
    /// the repository that it then has to remove.
    asking: Arc<RwLock<()>>,
    store: Store,
    browsers: browser::Browsers,
    /// The slices of browserless sessions.
    slices: Arc<slice::Slices>,
    /// What the slices share, which `browsers` start too.
    shared: shared::Shared,
    /// The repository: its git history gives each run's commit and the
    /// accepted baseline.
    root: PathBuf,
    /// `spul.toml`'s `[world]` table.
    world: world::Table,
    /// What each run that is not kept yet has to leave out, by its id: the
    /// table can change before its session ends.
    redactors: Mutex<HashMap<String, Redactor>>,
    /// What the tests looked for and did not find.
    misses: Arc<misses::Misses>,
    /// The inputs the tests that open sessions run on, when the build
    /// driver said (see [`Wired::with_dep_hash`]).
    dep_hash: Option<Hash>,
    /// The harness pages `component.mount` has built.
    pages: Arc<components::Pages>,
    /// While recording: whether the snapshots of earlier recordings have
    /// been forgotten.
    fresh: Option<Arc<std::sync::Once>>,
}

impl Wired {
    /// An engine for the repository at `root`: adapters for whatever it
    /// contains, timelines under `target/spul/timelines`, the browser
    /// that `SPUL_BROWSER` and its variables name or that Selenium Manager
    /// finds (see [`spul_browser::browser::LaunchOptions::find`]), and
    /// session runs on the inputs `SPUL_DEP_HASH` names. The build driver
    /// sets that for a test script, so a daemon the script starts records
    /// which inputs its sessions' tests ran on.
    pub fn for_repo(root: impl Into<PathBuf>) -> ToolResult<Wired> {
        let root = root.into();
        let timelines = root.join("target").join("spul").join("timelines");
        // Only session runs use it, so a bad one is said and set aside
        // rather than stopping every command.
        let dep_hash = std::env::var("SPUL_DEP_HASH")
            .ok()
            .filter(|h| !h.is_empty())
            .map(Hash)
            .filter(|h| match h.hex() {
                Ok(_) => true,
                Err(_) => {
                    eprintln!(
                        "spul: ignoring SPUL_DEP_HASH {:?}: not sha256: and 64 hex digits",
                        h.0
                    );
                    false
                }
            });
        let wired = Wired::new(Driver::for_repo(root), timelines)?
            .with_browser(Finder::of_this_machine())
            .with_dep_hash(dep_hash)?;
        wired.prune_now_and_then();
        Ok(wired)
    }

    /// Prunes at most once an hour, so commands that open the repo do not
    /// each scan the store. Best effort: a store that cannot be pruned still
    /// records runs, and says why on stderr.
    fn prune_now_and_then(&self) {
        let stamp = self.store.root().join(".pruned");
        let recent = std::fs::metadata(&stamp)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age < PRUNE_EVERY);
        if recent {
            return;
        }
        let _ = std::fs::write(&stamp, b"");
        match self.prune(PRUNE_WINDOW) {
            Ok((_, gc)) => {
                if let Some(why) = gc.kept_all_because {
                    eprintln!("spul: kept every blob: {why}");
                }
            }
            Err(e) => eprintln!("spul: could not prune {}: {e}", self.timelines().display()),
        }
    }

    /// Removes passing runs that can never be an accepted baseline again
    /// (spul-diverge's `baseline::superseded`), then blobs no remaining run
    /// names, once they are older than `window`. Returns the runs removed.
    pub fn prune(
        &self,
        window: std::time::Duration,
    ) -> ToolResult<(Vec<String>, spul_timeline::BlobGc)> {
        let cutoff = SystemTime::now().checked_sub(window).unwrap_or(UNIX_EPOCH);
        let runs = self.store.runs()?;
        let gone: Vec<&str> = spul_diverge::baseline::superseded(&runs)
            .into_iter()
            .map(|r| r.id.as_str())
            .collect();
        let removed = self.store.remove_runs(&gone, cutoff)?;
        kept::forget_gone(&self.store);
        snapshots::keep(&self.store);
        let gc = self.store.collect_blobs(cutoff)?;
        Ok((removed, gc))
    }

    /// An engine over `driver`'s repository. Its `spul.toml` is read for
    /// each session, and once now: a `[world]` table that does not parse, or a clock start that is
    /// not a time, stops the engine here rather than failing every session.
    pub fn new(driver: Driver, timelines: impl Into<PathBuf>) -> ToolResult<Wired> {
        let root = driver.root().to_path_buf();
        let world = world::Table::new(&root)?;
        let led = driver.led();
        let shared = shared::Shared::new(&root, led.clone());
        Ok(Wired {
            root: root.clone(),
            driver: Arc::new(driver),
            turn: Arc::new(Mutex::new(())),
            asking: Arc::default(),
            store: Store::open(timelines.into())?,
            browsers: browser::Browsers::new(
                None.into(),
                root.clone(),
                led.clone(),
                shared.clone(),
            ),
            slices: Arc::new(slice::Slices::new(root.clone(), led, shared.clone())),
            shared,
            world,
            redactors: Mutex::default(),
            misses: Arc::default(),
            dep_hash: None,
            pages: Arc::new(components::Pages::new(&root)),
            fresh: None,
        })
    }

    /// Keeps an ended session's browser warm, so the next session starts
    /// without launching one: only one session runs in a browser at a
    /// time. Call [`Engine::shutdown`] before the process exits, so the
    /// warm browsers are closed cleanly.
    pub fn keeping_browsers_warm(self) -> Wired {
        Wired {
            browsers: self.browsers.keeping_warm(),
            ..self
        }
    }

    /// How many browsers this engine has launched.
    pub fn launches(&self) -> browser::Launches {
        self.browsers.launches()
    }

    /// Opens browser sessions with the browser `finder` gives, or with these
    /// options; `None` makes every session a tool error that says how to
    /// configure one.
    pub fn with_browser(self, finder: impl Into<Finder>) -> Wired {
        Wired {
            browsers: self.browsers.with_finder(finder.into()),
            ..self
        }
    }

    /// Gives each session an app of `apps` in place of a browser. What only
    /// a browser has is then not implemented, and nor is a `[world]`
    /// that does more than set the clock and the seed: it has to say
    /// `network = "open"`, as nothing gates the app's.
    pub fn with_native_apps(self, apps: Arc<dyn NativeApps>) -> Wired {
        Wired {
            browsers: self.browsers.with_native_apps(apps),
            ..self
        }
    }

    /// `items` with each failing item's reason followed by the first
    /// divergence of its test's run among `runs` (the runs its test run
    /// made) from that run's accepted baseline, or why there is none. A
    /// passing item gains a reason only when its run's timeline differs
    /// from its baseline's on the same inputs: undeclared nondeterminism.
    pub async fn first_divergences(&self, items: Vec<RunItem>, runs: &[String]) -> Vec<RunItem> {
        let (store, root, runs) = (self.store.clone(), self.root.clone(), runs.to_vec());
        let fallback = items.clone();
        let misses = self.misses.clone();
        let explained = move || first_divergences(&store, &root, &misses, items, &runs, None);
        tokio::task::spawn_blocking(explained)
            .await
            .unwrap_or(fallback)
    }

    /// Gives the services of a browserless session `limit` to settle, or to
    /// answer, before a call fails, in place of 30 seconds. Say so before
    /// any session starts.
    pub fn settling_services_within(mut self, limit: std::time::Duration) -> Wired {
        let slices = Arc::get_mut(&mut self.slices);
        slices.expect("no session has started").settle_within = limit;
        self
    }

    /// Runs sessions in record mode: requests that no fixture or
    /// pass-through host answers go to the real network, and each session's
    /// test gets its tape written when the session ends (`spec/world.md`).
    ///
    /// Snapshots saved while recording last only as long as this engine:
    /// each recording sees the live network afresh, and the app it records
    /// may be served at another origin each time. An earlier engine's are
    /// forgotten when this one's first session starts, so one that opens
    /// none leaves those of an engine still recording alone.
    pub fn recording_tapes(self) -> Wired {
        let mut slices =
            slice::Slices::new(self.root.clone(), self.driver.led(), self.shared.clone());
        slices.settle_within = self.slices.settle_within;
        Wired {
            browsers: self.browsers.recording_tapes(),
            slices: Arc::new(slices.recording_tapes()),
            fresh: Some(Arc::new(std::sync::Once::new())),
            ..self
        }
    }

    /// Records `dep_hash` on every session's run: the hash of the inputs
    /// the tests that open sessions run on, so two runs of a test on the
    /// same inputs that end differently are nondeterministic. A hash that
    /// is not `sha256:` and 64 hex digits is a tool error.
    pub fn with_dep_hash(self, dep_hash: Option<Hash>) -> ToolResult<Wired> {
        if let Some(hash) = &dep_hash {
            hash.hex().map_err(|_| {
                ToolError::Internal(format!(
                    "SPUL_DEP_HASH {:?} is not a dependency hash (sha256: and 64 hex digits)",
                    hash.0
                ))
            })?;
        }
        Ok(Wired { dep_hash, ..self })
    }

    /// Where timelines are kept.
    pub fn timelines(&self) -> &Path {
        self.store.root()
    }

    /// A run's record, such as its outcome.
    pub fn run_info(&self, run: &str) -> ToolResult<Run> {
        self.store.run_info(run)
    }

    /// The key of the snapshot `session`'s test starts from, if `world`
    /// names one for it: the build graph gives the setup function's hash.
    async fn snapshot_key(
        &self,
        session: &Session,
        world: Option<&World>,
    ) -> EngineResult<Option<SnapshotKey>> {
        let Some(world) = world::for_session(world, session.test.as_deref()) else {
            return Ok(None);
        };
        let Some(name) = world.snapshot.clone() else {
            return Ok(None);
        };
        let driver = self.driver.clone();
        let key = tokio::task::spawn_blocking(move || {
            driver.snapshot_key(
                &name,
                world.device.as_ref(),
                world.clock.as_ref(),
                world.seed,
                world.headers.as_ref(),
                world.cookies.as_ref(),
            )
        })
        .await
        .unwrap_or_else(|e| Err(ToolError::Internal(format!("build driver panicked: {e}"))))?;
        Ok(Some(key))
    }

    /// The hash of the inputs `session` runs on: the one its test script
    /// gave, else the one this engine was started on.
    fn dep_hash_of(&self, session: &Session) -> Option<Hash> {
        let given = session.dep_hash.clone().map(Hash);
        given.or_else(|| self.dep_hash.clone())
    }

    /// Notes what the run of `session`, which has started, leaves out.
    fn redacting(&self, session: &Session, redactor: Redactor) {
        let mut redactors = self.redactors.lock().expect("redactors lock");
        redactors.insert(session.run.clone(), redactor);
    }

    /// What `run` leaves out.
    fn redactor(&self, run: &str) -> ToolResult<Redactor> {
        let noted = self
            .redactors
            .lock()
            .expect("redactors lock")
            .get(run)
            .cloned();
        match noted {
            Some(redactor) => Ok(redactor),
            None => Ok(Redactor::of(self.world.now()?.as_ref())),
        }
    }

    /// Starts a browserless session's slice.
    async fn slice_started(&self, session: &Session) -> EngineResult<()> {
        let run = RunOptions {
            test: session.test.clone(),
            dep_hash: self.dep_hash_of(session),
            ..self.run_options().await
        };
        let world = self.world.now()?;
        let redactor = Redactor::of(world.as_ref());
        self.slices.start(&self.store, session, run, world).await?;
        self.redacting(session, redactor);
        Ok(())
    }

    /// How a run with no browser to wait for starts: now, at the commit checked out when no tracked
    /// file has changed (otherwise the run is changed from it).
    pub(crate) async fn run_options(&self) -> RunOptions {
        let code = self.code().await.unwrap_or_default();
        RunOptions {
            started_at: now_rfc3339(),
            commit: code.commit,
            changed_from: code.changed_from,
            ..RunOptions::default()
        }
    }

    /// Asks git, from now on in the background, what code is checked out.
    fn code(&self) -> tokio::task::JoinHandle<CheckedOut> {
        let git = spul_diverge::baseline::Git::new(self.root.clone());
        tokio::task::spawn_blocking(move || git.checked_out())
    }

    /// Runs `work` on the driver off the async threads, recording each item
    /// it reports under `run`. With `explain`, each failing item's reason
    /// also gets the first divergence of the run its test recorded meanwhile.
    async fn recorded<F>(&self, run: &str, explain: bool, work: F) -> EngineResult<Vec<RunItem>>
    where
        F: FnOnce(&Driver) -> ToolResult<Report> + Send + 'static,
    {
        let (driver, turn) = (self.driver.clone(), self.turn.clone());
        // Without a world that can be read there is no session, and so no
        // request that an item's reason could name.
        let world = self.world.now().ok().flatten();
        let writer = Redacted::new(
            self.store.create_run(run, self.run_options().await)?,
            Redactor::of(world.as_ref()),
        );
        let redactor = Redactor::of(world.as_ref());
        let (store, root) = (self.store.clone(), self.root.clone());
        let misses = self.misses.clone();
        let report = tokio::task::spawn_blocking(move || {
            let turn = turn.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            // Under the run turn, so another test run's runs are not
            // taken for this one's. Explaining is best effort: a store that
            // cannot be read leaves the report as the tests gave it.
            let before: Option<HashSet<String>> = explain
                .then(|| store.runs().ok())
                .flatten()
                .map(|runs| runs.into_iter().map(|r| r.id).collect());
            let mut report = work(&driver)?;
            if let (Some(before), Ok(all)) = (before, store.runs()) {
                let made: Vec<String> = all
                    .iter()
                    .map(|r| r.id.clone())
                    .filter(|id| !before.contains(id))
                    .collect();
                fail_sessions(&store, &report.items, &made);
                report.items =
                    first_divergences(&store, &root, &misses, report.items, &made, Some(&all));
            }
            for item in &mut report.items {
                redact(&redactor, item);
            }
            drop(turn);
            Ok(report)
        })
        .await
        .unwrap_or_else(|e| Err(ToolError::Internal(format!("build driver panicked: {e}"))));
        match report {
            Ok(report) => {
                for item in &report.items {
                    writer.append(
                        Stream::Log,
                        None,
                        json!({"item": item.name, "outcome": item.outcome, "reason": item.reason}),
                    )?;
                }
                // Match the daemon's verdict: a run that checked nothing
                // proves nothing, so it is a tool error, not a pass.
                writer.finish(match report.outcome {
                    Outcome::Fail => RunOutcome::Fail,
                    Outcome::Pass if !report.items.is_empty() => RunOutcome::Pass,
                    _ => RunOutcome::ToolError,
                })?;
                Ok(report.items)
            }
            Err(e) => {
                writer.append(Stream::Log, None, json!({"tool_error": e.to_string()}))?;
                writer.finish(RunOutcome::ToolError)?;
                Err(e.into())
            }
        }
    }

    /// Remounts each component a build rebuilt in the sessions whose page
    /// holds it from an older build, with the props it was mounted with,
    /// so a save under `spul watch` shows there at once. Best effort: a
    /// remount that fails is its session's, and says so in its run.
    async fn remount_built(&self, items: &[RunItem]) {
        let rebuilt = items.iter().filter_map(|i| {
            let name = i.name.strip_prefix(spul_build::components::PREFIX)?;
            (i.outcome == ItemOutcome::Pass).then(|| name.to_owned())
        });
        for name in rebuilt {
            // The build just wrote the page: take it as built at the
            // node's hash rather than build it again.
            let (pages, driver, adopted) = (self.pages.clone(), self.driver.clone(), name.clone());
            let _ = tokio::task::spawn_blocking(move || pages.adopt(&driver, &adopted)).await;
            let built = match components::built(
                self.pages.clone(),
                self.driver.clone(),
                name.clone(),
                None,
            )
            .await
            {
                Ok(built) => built,
                Err(_) => continue,
            };
            for (session, props) in self.browsers.stale_mounts(&name, &built.hash).await {
                let _ = self.browsers.remount(&session, props, &built).await;
            }
        }
    }

    /// Refuses a build of targets the repository does not have, naming the
    /// ones it does: that is the caller's mistake, not the tool's.
    async fn check_targets(&self, params: &BuildRunParams) -> EngineResult<()> {
        let Some(named) = params.targets.clone() else {
            return Ok(());
        };
        let driver = self.driver.clone();
        let known: Vec<String> = tokio::task::spawn_blocking(move || {
            driver
                .graph()
                .map(|g| g.nodes().flat_map(|n| n.members.clone()).collect())
        })
        .await
        .unwrap_or_else(|e| Err(ToolError::Internal(format!("build driver panicked: {e}"))))?;
        match named.iter().find(|t| !known.contains(t)) {
            None => Ok(()),
            Some(t) => Err(Error::new(
                ErrorKind::InvalidParams,
                format!("no target named {t:?}; targets: {}", known.join(", ")),
            )),
        }
    }
}

#[async_trait]
impl Engine for Wired {
    /// Stops what builds and tests run, the browsers and the services, and
    /// waits a moment for the run that was cut off to let go of the driver. Its
    /// timeline ends as a tool error, also when nobody is left to write
    /// more there.
    async fn shutdown(&self) {
        let (driver, turn) = (self.driver.clone(), self.turn.clone());
        let asking = self.asking.clone();
        let stopping = tokio::task::spawn_blocking(move || {
            driver.stop();
            drop(turn.lock());
            drop(asking.write());
        });
        // First, so that no session that starts waits for them.
        self.shared.databases.stop().await;
        self.browsers.shutdown().await;
        self.slices.shutdown().await;
        let _ = tokio::time::timeout(STOP_CEILING, stopping).await;
        timed::note_end();
    }

    /// Opens the session's browser. When the test's world names a
    /// snapshot, restores it if it has been saved; if not, the session only
    /// builds it, so its run is not recorded as a run of the test.
    ///
    /// A fork runs in its test's world and replays its tape, but its run
    /// is not the test's: the daemon replays the parent's snapshot.restore
    /// itself, and the fork's partial run must never stand as the test's
    /// baseline nor overwrite its tape.
    async fn session_started(&self, session: &Session) -> EngineResult<Option<SessionSnapshot>> {
        if let Some(fresh) = &self.fresh {
            fresh.call_once(|| snapshots::forget_recordings(&self.store));
        }
        if session.client == SessionClient::None {
            return self.slice_started(session).await.map(|()| None);
        }
        let world = self.world.now()?;
        let redactor = Redactor::of(world.as_ref());
        let forked = session.fork.is_some();
        let key = if forked {
            None
        } else {
            self.snapshot_key(session, world.as_ref()).await?
        };
        let saved = match &key {
            None => false,
            Some(key) => match snapshots::get(&self.store, self.browsers.tapes(), &key.id()) {
                Ok(_) => true,
                Err(e) if e.data.kind == ErrorKind::NotFound => false,
                Err(e) => return Err(e),
            },
        };
        let building = key.is_some() && !saved;
        // Git takes about as long as a warm browser does: neither waits for
        // the other. After the key, so that an edit made while that was
        // worked out leaves the run of no commit.
        let code = self.code();
        let run = RunOptions {
            test: if building || forked {
                None
            } else {
                session.test.clone()
            },
            dep_hash: self.dep_hash_of(session),
            started_at: now_rfc3339(),
            ..RunOptions::default()
        };
        // The session that builds a snapshot has the snapshot's own tape,
        // `<package>::snapshot <name>`, so the test's tape holds only the
        // test's requests.
        let tape = match (&key, session.test.as_deref()) {
            (Some(key), Some(test)) if building => {
                let package = test.split_once("::").map_or(test, |(p, _)| p);
                Some(format!("{package}::snapshot {}", key.name))
            }
            _ => session.test.clone(),
        };
        self.browsers
            .start(&self.store, session, run, code, world, tape.as_deref())
            .await?;
        self.redacting(session, redactor);
        let Some(key) = key else { return Ok(None) };
        if saved {
            let params = SnapshotRestoreParams {
                session: session.id.clone(),
                id: key.id(),
            };
            if let Err(e) = self
                .browsers
                .snapshot_restore(&self.store, session, params)
                .await
            {
                // The caller never learns this session: close it.
                self.redactors
                    .lock()
                    .expect("redactors lock")
                    .remove(&session.run);
                let _ = self.browsers.end(session).await;
                return Err(e);
            }
        }
        Ok(Some(SessionSnapshot::new(&key, saved)))
    }

    async fn session_ended(&self, session: &Session) -> EngineResult<()> {
        if session.client == SessionClient::None {
            return self.slices.end(session).await;
        }
        self.browsers.end(session).await
    }

    fn probe(&self, session: &Session) -> Option<ProbeAccess> {
        self.slices.probe(session)
    }

    async fn http_send(
        &self,
        session: &Session,
        params: HttpSendParams,
    ) -> EngineResult<HttpSendResult> {
        if session.client == SessionClient::Browser {
            return self.browsers.http_send(session, params).await;
        }
        self.slices.http_send(session, params).await
    }

    async fn app_open(
        &self,
        session: &Session,
        params: AppOpenParams,
    ) -> EngineResult<AppOpenResult> {
        self.browsers.open(session, params).await
    }

    async fn app_lifecycle(
        &self,
        session: &Session,
        params: AppLifecycleParams,
    ) -> EngineResult<AppLifecycleResult> {
        self.browsers.lifecycle(session, params).await
    }

    async fn act(
        &self,
        session: &Session,
        params: ActPerformParams,
    ) -> EngineResult<ActPerformResult> {
        let looked_for = params.clone();
        let result = self.browsers.act(session, params).await;
        if let Err(e) = &result {
            let drop = looked_for.to.as_ref();
            let all: Vec<&Locator> = looked_for.locator.iter().chain(drop).collect();
            self.misses.error(&session.run, &all, e);
        }
        result
    }

    async fn tree(&self, session: &Session) -> EngineResult<(u64, Node)> {
        self.browsers.tree(session).await
    }

    async fn assert_state(
        &self,
        session: &Session,
        params: AssertStateParams,
    ) -> EngineResult<AssertResult> {
        let looked_for = params.locator.clone();
        let result = self.browsers.assert_state(session, params).await;
        let all: Vec<&Locator> = looked_for.iter().collect();
        match &result {
            Ok(checked) => self.misses.check(&session.run, &all, checked),
            Err(e) => self.misses.error(&session.run, &all, e),
        }
        result
    }

    async fn assert_history(
        &self,
        session: &Session,
        params: AssertHistoryParams,
    ) -> EngineResult<AssertResult> {
        if session.client == SessionClient::None {
            return self
                .slices
                .assert_history(&self.store, session, params)
                .await;
        }
        self.browsers
            .assert_history(&self.store, session, params)
            .await
    }

    async fn contract_check(
        &self,
        params: ContractCheckParams,
    ) -> EngineResult<ContractCheckResult> {
        contracts::check(self, params).await
    }

    async fn clock_advance(
        &self,
        session: &Session,
        params: ClockAdvanceParams,
    ) -> EngineResult<ClockAdvanceResult> {
        if session.client == SessionClient::None {
            return self.slices.clock_advance(session, params).await;
        }
        self.browsers.clock_advance(session, params).await
    }

    async fn clock_now(&self, session: &Session) -> EngineResult<ClockState> {
        if session.client == SessionClient::None {
            return self.slices.clock_now(session).await;
        }
        self.browsers.clock_now(session).await
    }

    async fn component_mount(
        &self,
        session: &Session,
        params: ComponentMountParams,
    ) -> EngineResult<ComponentMountResult> {
        self.browsers.mountable(session).await?;
        let built = components::built(
            self.pages.clone(),
            self.driver.clone(),
            params.component.clone(),
            self.dep_hash_of(session),
        )
        .await?;
        self.browsers.component_mount(session, params, built).await
    }

    async fn keep_run(&self, run: &str, kept: &KeptRun) -> EngineResult<()> {
        let (store, run, mut kept) = (self.store.clone(), run.to_owned(), kept.clone());
        kept::redact(&mut kept.steps, &self.redactor(&run)?);
        self.redactors.lock().expect("redactors lock").remove(&run);
        tokio::task::spawn_blocking(move || kept::keep(&store, &run, &kept))
            .await
            .unwrap_or_else(|e| {
                Err(ToolError::Internal(format!("keeping a run panicked: {e}")).into())
            })
    }

    fn redact(&self, session: &Session, steps: &mut [Step]) -> EngineResult<()> {
        kept::redact(steps, &self.redactor(&session.run)?);
        Ok(())
    }

    async fn kept_run(&self, run: &str) -> EngineResult<Option<KeptRun>> {
        let (store, run) = (self.store.clone(), run.to_owned());
        tokio::task::spawn_blocking(move || kept::kept(&store, &run))
            .await
            .unwrap_or_else(|e| {
                Err(ToolError::Internal(format!("reading a kept run panicked: {e}")).into())
            })
    }

    async fn snapshot_save(
        &self,
        session: &Session,
        params: SnapshotSaveParams,
    ) -> EngineResult<SnapshotInfo> {
        if session.client == SessionClient::None {
            return Err(ToolError::NotImplemented("snapshots in a browserless session").into());
        }
        // A fork's state is a replay's: saved under its test's key, it
        // would replace the snapshot the test's own runs start from.
        if let Some(point) = &session.fork {
            return Err(Error::new(
                ErrorKind::InvalidParams,
                format!(
                    "session {:?} is a fork of run {:?}, so it cannot save snapshot {:?}: \
                     save snapshots from a session.new",
                    session.id, point.run, params.name
                ),
            ));
        }
        self.browsers
            .snapshot_save(&self.store, session, params)
            .await
    }

    async fn snapshot_restore(
        &self,
        session: &Session,
        params: SnapshotRestoreParams,
    ) -> EngineResult<SnapshotInfo> {
        if session.client == SessionClient::None {
            return Err(ToolError::NotImplemented("snapshots in a browserless session").into());
        }
        self.browsers
            .snapshot_restore(&self.store, session, params)
            .await
    }

    async fn requests(&self, params: &RequestListParams) -> EngineResult<Vec<Sent>> {
        let query = TimelineQueryParams {
            run: params.run.clone(),
            streams: Some(vec![Stream::Network]),
            from_seq: None,
            to_seq: None,
            max_bytes: None,
        };
        let events = self.events(&query).await?;
        let (blobs, params) = (self.store.blobs().clone(), params.clone());
        tokio::task::spawn_blocking(move || {
            let read = |hash: &str| blobs.get(&Hash(hash.to_owned()));
            Ok(requests::list(events, &params, read)?)
        })
        .await
        .unwrap_or_else(|e| Err(ToolError::Internal(format!("listing requests: {e}")).into()))
    }

    async fn blob(&self, hash: &str) -> EngineResult<Vec<u8>> {
        let none = Error::new(ErrorKind::NotFound, format!("no stored bytes {hash:?}"));
        let hash = spul_timeline::Hash(hash.to_owned());
        if hash.hex().is_err() {
            return Err(none);
        }
        let blobs = self.store.blobs().clone();
        tokio::task::spawn_blocking(move || {
            if !blobs.contains(&hash)? {
                return Err(none);
            }
            Ok(blobs.get(&hash)?)
        })
        .await
        .unwrap_or_else(|e| {
            Err(ToolError::Internal(format!("reading stored bytes panicked: {e}")).into())
        })
    }

    async fn events(&self, params: &TimelineQueryParams) -> EngineResult<Vec<Event>> {
        if self.store.run_info(&params.run).is_err() {
            return Err(
                Error::new(ErrorKind::NotFound, format!("no run {:?}", params.run)).with_next(
                    vec![NextCall {
                        method: Method::TestRun,
                        params: Some(json!({"selection": "affected"})),
                        why: None,
                    }],
                ),
            );
        }
        self.browsers.framed(&params.run).await;
        let query = Query {
            streams: params.streams.clone(),
            from_seq: params.from_seq,
            to_seq: params.to_seq,
            ..Query::default()
        };
        Ok(self.store.query(&params.run, &query)?.events)
    }

    async fn diverge(&self, params: &DivergeParams) -> EngineResult<DivergeResult> {
        for run in std::iter::once(&params.run).chain(&params.baseline) {
            self.browsers.framed(run).await;
        }
        let (store, root, params) = (self.store.clone(), self.root.clone(), params.clone());
        tokio::task::spawn_blocking(move || diverge(&store, &root, &params))
            .await
            .unwrap_or_else(|e| Err(ToolError::Internal(format!("diverge panicked: {e}")).into()))
    }

    async fn build(&self, run: &str, params: BuildRunParams) -> EngineResult<Vec<RunItem>> {
        self.check_targets(&params).await?;
        let items = self.recorded(run, false, move |d| d.build(&params)).await?;
        self.remount_built(&items).await;
        Ok(items)
    }

    async fn test(&self, run: &str, params: TestRunParams) -> EngineResult<Vec<RunItem>> {
        self.recorded(run, true, move |d| d.test(&params)).await
    }

    fn starts_empty(&self, test: Option<&str>) -> EngineResult<bool> {
        let world = world::for_session(self.world.now()?.as_ref(), test);
        Ok(world.map_or(true, |w| w.snapshot.is_none()))
    }

    /// A session whose app reached a pass-through host cannot be promoted:
    /// its test would need the real network, which no tape replays. Nor can
    /// one that asked its tape for what that did not record: the answer was to
    /// another request. Nor can one of a native app, whose requests nobody
    /// knows.
    async fn promote_to(
        &self,
        session: &Session,
        params: &SessionPromoteParams,
    ) -> EngineResult<PromoteTarget> {
        if self.browsers.is_native(session) {
            let what = "session.promote for a native app";
            return Err(ToolError::NotImplemented(what).into());
        }
        if self.browsers.passed_through(session) || self.slices.passed_through(session) {
            return Err(Error::new(
                ErrorKind::InvalidParams,
                "the session's app reached a pass-through host, so a test made from it would \
                 need the real network: start a session without the pass_through capability \
                 and repeat its steps",
            )
            .with_next(vec![NextCall {
                method: Method::SessionNew,
                params: Some({
                    let mut params = json!({
                        "capabilities": session
                            .capabilities
                            .iter()
                            .filter(|c| **c != Capability::PassThrough)
                            .collect::<Vec<_>>(),
                    });
                    if let Some(test) = &session.test {
                        params["test"] = json!(test);
                    }
                    params
                }),
                why: Some("a session whose requests are all fixtures or tape".into()),
            }]));
        }
        let mut unrecorded = self.browsers.unrecorded(session);
        unrecorded.extend(self.slices.unrecorded(session));
        if let Some(first) = unrecorded.first() {
            return Err(Error::new(
                ErrorKind::InvalidParams,
                format!(
                    "the session's tape answered {first}, a request it did not record, so a test \
                     made from it would hold an answer to another one: record the tape again, or \
                     undo what changed the request, and repeat the session's steps"
                ),
            ));
        }
        promote::target(&self.root, session, params)
    }

    async fn graph_gaps(
        &self,
        params: GraphGapsParams,
        ceiling: &[Capability],
    ) -> EngineResult<GraphGapsResult> {
        let (driver, store, root) = (self.driver.clone(), self.store.clone(), self.root.clone());
        let world = self.world.now()?;
        let (browser, native) = (self.browsers.finder(), self.browsers.native_apps());
        let ceiling = ceiling.to_vec();
        let asking = self.asking.clone();
        tokio::task::spawn_blocking(move || {
            let _asking = asking.read();
            let beside = beside::Beside {
                browser,
                native,
                ceiling: &ceiling,
            };
            let recorded = gaps::Recorded { store: &store };
            gaps::gaps(&driver, recorded, &beside, &root, world.as_ref(), &params)
        })
        .await
        .unwrap_or_else(|e| Err(ToolError::Internal(format!("graph.gaps panicked: {e}")).into()))
    }

    async fn write_test(
        &self,
        session: &Session,
        target: &PromoteTarget,
        code: &str,
    ) -> EngineResult<Written> {
        // The entries the session's requests and its services' calls were
        // answered from, which the promoted test replays under its own name.
        let used = match session.client {
            SessionClient::None => self.slices.tape_entries(session),
            SessionClient::Browser => self.browsers.tape_entries(session),
        };
        let Some(used) = used else {
            return Err(Error::new(
                ErrorKind::InvalidParams,
                format!(
                    "session {:?} records its tape from the real network, and the tape is \
                     written only when the session ends, so a promoted test would have none of \
                     its requests: promote a session on a daemon that replays tapes",
                    session.id
                ),
            ));
        };
        let (root, world, target, code) = (
            self.root.clone(),
            self.world.now()?,
            target.clone(),
            code.to_owned(),
        );
        tokio::task::spawn_blocking(move || {
            let tape = promote::tape(&root, world.as_ref(), &used, &target.test)?;
            // The tape first, never over one already there: a refusal
            // leaves nothing, and a test is never left without its tape.
            if let Some(tape) = &tape {
                promote::write_tape(tape)?;
            }
            if let Err(e) = promote::write(&root, &target, &code) {
                if let Some(tape) = &tape {
                    let _ = std::fs::remove_file(&tape.path);
                }
                return Err(e);
            }
            Ok(Written {
                tape: tape.map(|t| t.name),
                snapshot: None,
            })
        })
        .await
        .unwrap_or_else(|e| {
            Err(ToolError::Internal(format!("writing the test panicked: {e}")).into())
        })
    }
}

/// A run's record, or `not_found` when the store has no such run. Any
/// other failure to read it is the tool's.
fn known_run(store: &Store, run: &str) -> EngineResult<Run> {
    store.run_info(run).map_err(|e| match &e {
        ToolError::Internal(m) if m.starts_with("no run ") || m.starts_with("run id ") => {
            Error::new(ErrorKind::NotFound, format!("no run {run:?}"))
        }
        _ => e.into(),
    })
}

/// `timeline.diverge`, off the async threads: it reads whole timelines.
fn diverge(store: &Store, root: &Path, params: &DivergeParams) -> EngineResult<DivergeResult> {
    diverge_among(store, root, params, None)
}

/// [`diverge`], finding the baseline among `all` runs when given rather
/// than reading the store's.
fn diverge_among(
    store: &Store,
    root: &Path,
    params: &DivergeParams,
    all: Option<&[Run]>,
) -> EngineResult<DivergeResult> {
    let run = known_run(store, &params.run)?;
    let baseline = match &params.baseline {
        Some(id) => known_run(store, id)?,
        None => {
            let read;
            let runs = match all {
                Some(all) => all,
                None => {
                    read = store.runs()?;
                    &read
                }
            };
            let git = spul_diverge::baseline::Git::new(root);
            let found = spul_diverge::baseline::of(&run, runs, &git)?;
            found.cloned().ok_or_else(|| {
                Error::new(
                    ErrorKind::NotFound,
                    format!(
                        "no accepted baseline for run {:?}: {}",
                        run.id,
                        no_baseline(&run)
                    ),
                )
                .with_code(ErrorCode::NoBaseline)
            })?
        }
    };
    let all = Query::default();
    let events = store.query(&run.id, &all)?.events;
    let baseline_events = store.query(&baseline.id, &all)?.events;
    let blob = |hash: &str| store.blobs().get(&Hash(hash.to_string())).ok();
    let result = spul_diverge::compare_with(
        spul_diverge::Side {
            run: &run,
            events: &events,
        },
        spul_diverge::Side {
            run: &baseline,
            events: &baseline_events,
        },
        &spul_diverge::Options {
            periodic: Some(&world::periodic_work(root)),
            blob: Some(&blob),
        },
    );
    let max = params
        .max_bytes
        .unwrap_or(spul_daemon::bound::DEFAULT_MAX_BYTES);
    Ok(spul_diverge::fit(result, max, &mut |bytes| {
        store.blobs().put(bytes).map(|h| h.0)
    })?)
}

/// Why `run` has no accepted baseline.
fn no_baseline(run: &Run) -> String {
    match (&run.test, run.commit.as_ref().or(run.changed_from.as_ref())) {
        (None, _) => "it records no test".to_string(),
        (Some(test), None) => format!("no earlier passing run of {test:?}"),
        (Some(test), Some(_)) => format!(
            "no passing run of {test:?} at its commit or an ancestor, nor on files changed from one"
        ),
    }
}

/// See [`Wired::first_divergences`]. A failing item's run is the last of
/// `runs` that records its test, a failed one first. `all` is every run in
/// the store, when the caller has read them already.
fn first_divergences(
    store: &Store,
    root: &Path,
    misses: &misses::Misses,
    items: Vec<RunItem>,
    runs: &[String],
    all: Option<&[Run]>,
) -> Vec<RunItem> {
    let read;
    let all = match all {
        Some(all) => Some(all),
        None => {
            read = store.runs().ok();
            read.as_deref()
        }
    };
    let infos: Vec<Run> = runs
        .iter()
        .filter_map(|id| store.run_info(id).ok())
        .collect();
    // A suite that runs in stages reports a test once per stage; its
    // timeline changed only once.
    let mut told = std::collections::HashSet::new();
    items
        .into_iter()
        .map(|mut item| {
            if item.outcome == ItemOutcome::Pass {
                if told.contains(&item.name) {
                    return item;
                }
                let before = item.reason.clone();
                let item = changed_timeline(store, root, item, &infos, all);
                if item.reason != before {
                    told.insert(item.name.clone());
                }
                return item;
            }
            if item.outcome == ItemOutcome::Skipped {
                return item;
            }
            let of_test = || {
                infos
                    .iter()
                    .filter(|r| r.test.as_deref() == Some(&item.name))
            };
            let Some(run) = of_test()
                .rfind(|r| r.outcome == RunOutcome::Fail)
                .or_else(|| of_test().next_back())
            else {
                return item;
            };
            let mut details = item.details.take().unwrap_or_default();
            details.run = Some(run.id.clone());
            if item.outcome == ItemOutcome::ToolError {
                item.details = Some(details);
                return item;
            }
            if let Some(reason) = &item.reason {
                misses.tell(&run.id, reason, &mut details);
            }
            let params = DivergeParams {
                run: run.id.clone(),
                baseline: None,
                max_bytes: None,
            };
            let earlier = all.map(|all| before(all, &infos, run));
            // A test that fails on a check of its own has a run that did not.
            let has_passed =
                |r: &Run| r.id != run.id && r.test == run.test && r.outcome == RunOutcome::Pass;
            let compared = diverge_among(store, root, &params, earlier.as_deref());
            let note = match compared {
                Ok(result) => match result.first {
                    Some(first) => {
                        details.changed = Some(FirstChange {
                            baseline: result.baseline.clone(),
                            line: first.line.clone(),
                            now: first.now,
                            was: first.was,
                        });
                        let mut note = format!(
                            "first divergence from {} in run {}: {}",
                            result.baseline, run.id, first.line
                        );
                        if let Some(n) = result.nondeterminism {
                            note.push_str(
                                "; undeclared nondeterminism: same inputs, another outcome",
                            );
                            if let Some(escaped) = n.escaped {
                                note.push_str(&format!(", escaped: {escaped}"));
                            }
                        }
                        note
                    }
                    None => format!("run {} matches its baseline {}", run.id, result.baseline),
                },
                // A test that has never passed, as each is while it is written:
                // there is nothing to compare, and nobody thought there was.
                Err(e)
                    if e.data.kind == ErrorKind::NotFound
                        && !earlier.iter().flatten().any(has_passed) =>
                {
                    item.details = Some(details);
                    return item;
                }
                Err(e) if e.data.kind == ErrorKind::NotFound => {
                    format!(
                        "run {} has no accepted baseline: {}",
                        run.id,
                        no_baseline(run)
                    )
                }
                Err(e) => format!("cannot compare run {}: {}", run.id, e.message),
            };
            // Reasons are one line each in spul's report.
            let note = note.split_whitespace().collect::<Vec<_>>().join(" ");
            item.reason = Some(match item.reason.take() {
                Some(reason) => format!("{reason}; {note}"),
                None => note,
            });
            item.details = Some(details);
            item
        })
        .collect()
}

/// Takes what `redact` names out of the URLs that a test said or printed, as
/// out of every URL in its run.
fn redact(redactor: &Redactor, item: &mut RunItem) {
    let mut texts: Vec<&mut String> = item.reason.iter_mut().collect();
    if let Some(details) = &mut item.details {
        texts.extend(&mut details.message);
        texts.extend(&mut details.output);
        texts.extend(details.at.as_mut().and_then(|at| at.source.as_mut()));
    }
    for text in texts {
        let clean = redactor.urls(text).into_owned();
        *text = clean;
    }
}

/// Records as failed the runs among `made` that passed in a test that
/// failed. Spul sees only its own checks, so the session of a test that
/// failed on another, such as `node:assert`'s, ended as a pass: it would be
/// shown as one, and be the baseline of later runs. Nothing says which run
/// failed when the test also passed, as in a suite that runs in two
/// browsers, and a run that failed, or that a tool error ended, already says
/// what went wrong: those stay as they are. Best effort, as explaining is.
fn fail_sessions(store: &Store, items: &[RunItem], made: &[String]) {
    let named = |outcome| -> HashSet<&str> {
        let of = items.iter().filter(|item| item.outcome == outcome);
        of.map(|item| item.name.as_str()).collect()
    };
    let (failed, passed) = (named(ItemOutcome::Fail), named(ItemOutcome::Pass));
    let runs: Vec<Run> = made
        .iter()
        .filter_map(|id| store.run_info(id).ok())
        .collect();
    for test in failed.difference(&passed) {
        let of_test = || runs.iter().filter(|r| r.test.as_deref() == Some(*test));
        if of_test().all(|r| r.outcome == RunOutcome::Pass) {
            for run in of_test() {
                let _ = store.fail_passed(&run.id);
            }
        }
    }
}

/// The runs of `all` that `run` may be compared with: the baseline is an
/// earlier invocation's, as a test that opens several sessions makes runs
/// that differ from each other by design. `infos` are this invocation's.
fn before(all: &[Run], infos: &[Run], run: &Run) -> Vec<Run> {
    let other = |r: &&Run| r.id == run.id || !infos.iter().any(|i| i.id == r.id);
    all.iter().filter(other).cloned().collect()
}

/// `item`, a passing test, with a reason when its run's timeline differs
/// from its accepted baseline's on the same inputs: undeclared
/// nondeterminism that the outcome alone would hide. Left as it was when
/// there is no run, no baseline, other inputs or no difference.
fn changed_timeline(
    store: &Store,
    root: &Path,
    mut item: RunItem,
    infos: &[Run],
    all: Option<&[Run]>,
) -> RunItem {
    let Some(run) = infos
        .iter()
        .rfind(|r| r.test.as_deref() == Some(&item.name) && r.outcome == RunOutcome::Pass)
    else {
        return item;
    };
    // Without a dependency hash no two runs have the same inputs.
    if run.dep_hash.is_none() {
        return item;
    }
    let read;
    let all = match all {
        Some(all) => all,
        None => match store.runs() {
            Ok(runs) => {
                read = runs;
                &read
            }
            Err(_) => return item,
        },
    };
    let earlier = before(all, infos, run);
    let all = Some(earlier.as_slice());
    let params = DivergeParams {
        run: run.id.clone(),
        baseline: None,
        max_bytes: None,
    };
    let Ok(result) = diverge_among(store, root, &params, all) else {
        return item;
    };
    let (true, Some(first)) = (result.same_inputs, result.first) else {
        return item;
    };
    let note = format!(
        "undeclared nondeterminism: same inputs, another timeline; \
         first divergence from {} in run {}: {}",
        result.baseline, run.id, first.line
    );
    let note = note.split_whitespace().collect::<Vec<_>>().join(" ");
    item.reason = Some(match item.reason.take() {
        Some(reason) => format!("{reason}; {note}"),
        None => note,
    });
    item
}

/// The current UTC time as RFC 3339, to the second.
pub(crate) fn now_rfc3339() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (days, rem) = (secs / 86_400, secs % 86_400);
    let (y, m, d) = civil_from_days(days as i64);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// Days since 1970-01-01 to a proleptic Gregorian date (Howard Hinnant's
/// algorithm).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_convert_across_eras_and_leap_days() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(11_016), (2000, 2, 29));
        assert_eq!(civil_from_days(20_807), (2026, 12, 20));
    }
}
