//! What the daemon delegates to: the browser, semantic model, actions,
//! timeline and build driver, behind one trait.
//!
//! The daemon itself owns sessions, run ids, params decoding, byte budgets,
//! handles and `handle.read`, and error shaping. An [`Engine`] only does the work. Every method has a
//! default that answers `not_implemented`, so an engine can be wired up one
//! method at a time and [`Unwired`] is a valid engine on its own.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use spul_protocol::{
    protocol::{
        ActPerformParams, ActPerformResult, AppLifecycleParams, AppLifecycleResult, AppOpenParams,
        AppOpenResult, AssertHistoryParams, AssertResult, AssertStateParams, BuildRunParams,
        Capability, ClockAdvanceParams, ClockAdvanceResult, ClockState, ComponentMountParams,
        ComponentMountResult, ContractCheckParams, ContractCheckResult, DivergeParams,
        DivergeResult, Error, GraphGapsParams, GraphGapsResult, HttpSendParams, HttpSendResult,
        Node, ProbeAccess, RequestListParams, RunItem, SessionClient, SessionPromoteParams,
        SessionSnapshot, SnapshotInfo, SnapshotReportParams, SnapshotRestoreParams,
        SnapshotSaveParams, TestRunParams, TimelineQueryParams,
    },
    timeline::{AnsweredBy, Event, NetworkPhase},
    tool::ToolError,
};

use crate::promote::Step;

/// What `session.fork` needs of a finished run, which the daemon gives
/// the engine to keep beside the run ([`Engine::keep_run`]), so a daemon
/// that did not run it, such as the one a test script started, can fork it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeptRun {
    /// The test the run checked, whose world and tape a fork starts in.
    pub test: Option<String>,
    /// The snapshot the engine restored as the session started.
    pub start: Option<String>,
    /// What the session that made the run was granted: no fork of it may
    /// have more.
    pub capabilities: Vec<Capability>,
    /// The calls the session made, in order, that a fork replays.
    pub steps: Vec<Step>,
    /// Whether the session was browserless, as its forks are then.
    #[serde(default)]
    pub browserless: bool,
}

/// An engine answers with a protocol [`Error`], so it can say `not_found` or
/// `ambiguous` as well as fail. A [`ToolError`] converts with `?` or `.into()`.
pub type EngineResult<T> = Result<T, Error>;

/// One open session, as the daemon tracks it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub id: String,
    /// The run this session's events are recorded under.
    pub run: String,
    /// The test this session checks, as `RunItem::name` gives it, if the
    /// client said (`session.new`'s `test`).
    pub test: Option<String>,
    /// What drives the session's app. A browserless one always has a test
    /// or a fork, whose run's test names its slice.
    pub client: SessionClient,
    /// What the session was granted (`session.new`'s `capabilities`, under
    /// the daemon's ceiling), in [`Capability::ALL`]'s order. An engine
    /// refuses a world that needs one it lacks with
    /// [`crate::capability_denied`].
    pub capabilities: Vec<Capability>,
    /// Where the session was forked from (`session.fork`), if it was. The
    /// engine runs it in that run's world, its network answered from that
    /// run's tapes, before the daemon replays the run's actions into it.
    pub fork: Option<ForkPoint>,
    /// The dependency hash of the code the session's test runs on
    /// (`session.new`'s `dep_hash`), recorded as its run's; the engine's
    /// own when absent.
    pub dep_hash: Option<String>,
}

/// A point in a finished run that a session was forked from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForkPoint {
    pub run: String,
    pub seq: u64,
}

/// Where a promoted test goes, as [`Engine::promote_to`] decides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromoteTarget {
    /// The file, relative to spul.toml.
    pub path: String,
    /// The test's name as `RunItem::name` will give it.
    pub test: String,
    /// The module the test imports client/ts from: a path, or `spul`.
    pub client: String,
}

/// What [`Engine::write_test`] wrote beside the test.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Written {
    /// The tape the test replays, when the session recorded any.
    pub tape: Option<String>,
    /// The snapshot the test's `[world]` override names, when it starts
    /// from one.
    pub snapshot: Option<String>,
}

/// One request of a run, as [`Engine::requests`] gives it: a
/// [`SentRequest`](spul_protocol::protocol::SentRequest) before the daemon
/// says how its body is read.
#[derive(Debug, Clone, PartialEq)]
pub struct Sent {
    pub seq: u64,
    pub process: Option<String>,
    pub method: String,
    pub url: String,
    pub phase: NetworkPhase,
    pub status: Option<u16>,
    pub answered_by: Option<AnsweredBy>,
    /// What it sent, if anything.
    pub body: Option<Vec<u8>>,
    /// Whether it may have sent a body that the run does not have.
    pub unread: bool,
}

fn ni<T>(what: &'static str) -> EngineResult<T> {
    Err(ToolError::NotImplemented(what).into())
}

#[async_trait]
pub trait Engine: Send + Sync + 'static {
    /// A session was created. Engines open browsers and timelines here,
    /// and say which snapshot the session's test starts from, if any.
    async fn session_started(&self, _session: &Session) -> EngineResult<Option<SessionSnapshot>> {
        Ok(None)
    }

    /// For a browserless session that has started: where a test runner's
    /// own process loads the service probe.
    fn probe(&self, _session: &Session) -> Option<ProbeAccess> {
        None
    }

    /// The test of a session that is about to end failed, by its client's
    /// account: on a check of its own, perhaps, which no call showed.
    async fn session_failed(&self, _session: &Session) -> EngineResult<()> {
        Ok(())
    }

    /// A session was ended. Engines release what they opened.
    async fn session_ended(&self, _session: &Session) -> EngineResult<()> {
        Ok(())
    }

    /// Keeps what forking `run` needs beside it, once its session ended.
    /// An engine that keeps nothing leaves its runs forkable only by the
    /// daemon that ran them.
    async fn keep_run(&self, _run: &str, _kept: &KeptRun) -> EngineResult<()> {
        Ok(())
    }

    /// What [`Engine::keep_run`] kept for `run`, if anything.
    async fn kept_run(&self, _run: &str) -> EngineResult<Option<KeptRun>> {
        Ok(None)
    }

    /// The daemon is stopping. Engines close what they keep warm between
    /// sessions, such as browsers, while there is still time to do it
    /// cleanly.
    async fn shutdown(&self) {}

    async fn app_open(&self, _: &Session, _: AppOpenParams) -> EngineResult<AppOpenResult> {
        ni("app.open")
    }

    async fn act(&self, _: &Session, _: ActPerformParams) -> EngineResult<ActPerformResult> {
        ni("act.perform")
    }

    /// The whole current tree and its version. The daemon cuts it to fit.
    async fn tree(&self, _: &Session) -> EngineResult<(u64, Node)> {
        ni("tree.get")
    }

    async fn assert_state(&self, _: &Session, _: AssertStateParams) -> EngineResult<AssertResult> {
        ni("assert.state")
    }

    async fn assert_history(
        &self,
        _: &Session,
        _: AssertHistoryParams,
    ) -> EngineResult<AssertResult> {
        ni("assert.history")
    }

    /// Events of a run, filtered by run, streams and sequence range, in
    /// sequence order. The daemon applies `max_bytes`.
    async fn events(&self, _: &TimelineQueryParams) -> EngineResult<Vec<Event>> {
        ni("timeline.query")
    }

    /// The HTTP requests of a run that fit, in the order they were sent, each
    /// with its whole body. The daemon applies `max_bytes`.
    async fn requests(&self, _: &RequestListParams) -> EngineResult<Vec<Sent>> {
        ni("request.list")
    }

    /// The bytes stored under `hash` in the blob store, such as a frame's
    /// image: `not_found` when there are none.
    async fn blob(&self, _hash: &str) -> EngineResult<Vec<u8>> {
        ni("reading stored bytes")
    }

    /// Builds under a run id the daemon allocated.
    async fn build(&self, _run: &str, _: BuildRunParams) -> EngineResult<Vec<RunItem>> {
        ni("build.run")
    }

    /// Runs tests under a run id the daemon allocated.
    async fn test(&self, _run: &str, _: TestRunParams) -> EngineResult<Vec<RunItem>> {
        ni("test.run")
    }

    async fn clock_advance(
        &self,
        _: &Session,
        _: ClockAdvanceParams,
    ) -> EngineResult<ClockAdvanceResult> {
        ni("clock.advance")
    }

    async fn clock_now(&self, _: &Session) -> EngineResult<ClockState> {
        ni("clock.now")
    }

    async fn snapshot_save(
        &self,
        _: &Session,
        _: SnapshotSaveParams,
    ) -> EngineResult<SnapshotInfo> {
        ni("snapshot.save")
    }

    /// Compares a run with its baseline. The daemon passes `max_bytes` on;
    /// the engine cuts the reply to fit.
    async fn diverge(&self, _: &DivergeParams) -> EngineResult<DivergeResult> {
        ni("timeline.diverge")
    }

    async fn snapshot_restore(
        &self,
        _: &Session,
        _: SnapshotRestoreParams,
    ) -> EngineResult<SnapshotInfo> {
        ni("snapshot.restore")
    }

    /// How the session's check of its test's snapshot went, or that the
    /// setup function that builds it failed.
    async fn snapshot_report(&self, _: &Session, _: SnapshotReportParams) -> EngineResult<()> {
        ni("snapshot.report")
    }

    /// Sends the app a lifecycle event and answers once it settles.
    async fn app_lifecycle(
        &self,
        _: &Session,
        _: AppLifecycleParams,
    ) -> EngineResult<AppLifecycleResult> {
        ni("app.lifecycle")
    }

    /// Sends one request in at the edge of the session's slice.
    async fn http_send(&self, _: &Session, _: HttpSendParams) -> EngineResult<HttpSendResult> {
        ni("http.send")
    }

    /// Mounts one component alone in its harness page.
    async fn component_mount(
        &self,
        _: &Session,
        _: ComponentMountParams,
    ) -> EngineResult<ComponentMountResult> {
        ni("component.mount")
    }

    /// Checks a service's contracts with the services around it.
    async fn contract_check(&self, _: ContractCheckParams) -> EngineResult<ContractCheckResult> {
        ni("contract.check")
    }

    /// Whether a browser session for `test`, or for no test, starts empty:
    /// spul.toml's `[world]` names no snapshot for it to start from.
    fn starts_empty(&self, _test: Option<&str>) -> EngineResult<bool> {
        Ok(true)
    }

    /// Where `session.promote` writes a session's test: its path relative
    /// to spul.toml (`params.path` when given, else one beside the
    /// package's other suites), its name as `RunItem::name` will give it,
    /// and how the test imports client/ts. The daemon writes the code.
    ///
    /// The engine refuses, with `invalid_params`, a session whose app used
    /// pass-through network, since its test could not replay.
    async fn promote_to(
        &self,
        _: &Session,
        _: &SessionPromoteParams,
    ) -> EngineResult<PromoteTarget> {
        ni("session.promote")
    }

    /// Takes what the world redacts out of the steps of a promoted test,
    /// whose code people commit.
    fn redact(&self, _: &Session, _: &mut [Step]) -> EngineResult<()> {
        Ok(())
    }

    /// Writes a promoted test's code at its target, with the tape and
    /// snapshot it needs beside it.
    async fn write_test(
        &self,
        _: &Session,
        _: &PromoteTarget,
        _code: &str,
    ) -> EngineResult<Written> {
        ni("session.promote")
    }

    /// What a change leaves untested. No session a test it runs opens may
    /// be granted more than `ceiling`, the daemon's.
    async fn graph_gaps(
        &self,
        _: GraphGapsParams,
        _ceiling: &[Capability],
    ) -> EngineResult<GraphGapsResult> {
        ni("graph.gaps")
    }
}

/// An engine with nothing wired in: every call is `not_implemented`.
#[derive(Debug, Default, Clone, Copy)]
pub struct Unwired;

impl Engine for Unwired {}
