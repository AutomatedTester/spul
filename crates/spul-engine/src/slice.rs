//! Browserless sessions (`spec/services.md`, "Browserless sessions and API
//! tests"): the slice a test's world names, run for real. Its services
//! start in the world, on databases built from their migrations, with
//! their probes on the session's clock; `http.send` drives them from the
//! edge; and what each does is written to the session's run.
//!
//! The same slice runs behind a browser session ([`Prepared`]): the page's
//! requests reach it through the session's gate, and what it does is
//! written to the session's own run.
//!
//! A call answers once the whole slice has settled: every probe idle and
//! no call between services open, or nothing left but work that waits for
//! the virtual clock.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex, OnceLock, Weak,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use serde_json::{json, Value};
use spul_build::driver::Driver;
use spul_daemon::{
    engine::{EngineResult, Session},
    handle::Handle,
};
use spul_protocol::{
    codes::ErrorCode,
    protocol::{
        AssertHistoryParams, AssertResult, Choice, ClockAdvanceParams, ClockAdvanceResult,
        ClockState, ClockTarget, Error, ErrorKind, HttpFailure, HttpOutcome, HttpSendParams,
        HttpSendResult, Outcome, ProbeAccess, ProbeClockState, ServiceWork, SessionClient,
        WorkKind,
    },
    services::{DatabaseEngine, ServicesConfig},
    timeline::{
        trace_context, AdvanceReason, AnsweredBy, ClockBody, ClockMode, HttpSentBody,
        HttpSentEvent, NetworkBody, NetworkPhase, Origin, RunOutcome, SpulSource, Stream,
    },
    tool::{ToolError, ToolResult},
    world::{NetworkMode, Tape, TapeRequest, World},
};
use spul_service::{
    env::{Environment, ProbeLoad},
    hub::{Admits, Hub, HubEvent, Listener, SessionClock as HubClock},
    otlp,
    plan::{plan, Member, Planned},
    run::{start, start_worker, Running, READY_TIMEOUT, READY_TRACE_ID},
    token::TokenKey,
    Clocks, Recipe, Redis, Servers,
};
use spul_timeline::{RunOptions, Store, TimelineWriter};
use spul_world::{
    gate::Mode,
    redact::Redactor,
    services::{
        Answer, Failure, Held, Observer, OpenCall, Options, Outgoing, Outside, SendError, Service,
        ServiceGate, Step, BROWSER, EDGE,
    },
};
use tokio::{
    sync::{mpsc::UnboundedReceiver, oneshot},
    task::{JoinHandle, JoinSet},
};

use crate::{
    gate, quiet,
    redact::Redacted,
    shared::Shared,
    verdict::{self, Verdict},
    world::{self, Admitted, SessionClock},
};

/// How long a slice may take to settle before a call fails, unless
/// [`crate::Wired::settling_services_within`] says otherwise.
pub(crate) const SETTLE_CEILING: Duration = Duration::from_secs(30);

/// How long work that looks as if it waits for the clock must stay as it
/// is before Spul believes it.
const STILL: Duration = Duration::from_millis(100);

/// The same, when no timer was set since the request it waits on began: the
/// request is more likely at work that no probe reports (a file, a child
/// process, a long computation) than waiting for a timer set before it.
/// Work of that kind that takes longer than this is taken for waiting. So is
/// a job no worker has taken in this time, when a worker has a timer or a job
/// under way.
const STILL_UNSURE: Duration = Duration::from_secs(3);

/// The same as [`STILL`], on the way through a `clock.advance`, once the same
/// work has stayed as it was for all of it [`STOOD`] times. A service that asks
/// a queue every 20 seconds does so 180 times an hour.
const STILL_AGAIN: Duration = Duration::from_millis(10);

/// How many times in a row the same work has to have stayed as it was.
const STOOD: u32 = 3;

/// How much longer a page on its way is watched when something came and went
/// meanwhile, since that may have been work on the page.
const STILL_NOISY: Duration = Duration::from_secs(1);

/// The same, before a `reorder` that holds fewer answers than its window
/// lets one go. No probe says that a thread is about to make the call it
/// lacks, so one that takes longer changes the order. Not more than this,
/// since each call that comes alone waits so long, in real time.
const STILL_SHORT: Duration = Duration::from_millis(500);

/// How long a request already answered has to say so.
const ANSWER_CEILING: Duration = Duration::from_secs(5);

/// How long a ready service's probe has to connect: it does so before the
/// service binds its port, so only its hello can still be on its way.
const PROBE_GRACE: Duration = Duration::from_secs(5);

/// How long a worker's probe has to connect. Nothing says when a worker is
/// ready, so it may only just have been started.
const WORKER_GRACE: Duration = READY_TIMEOUT;

/// How often what a session starts is looked at, to see if it exited, while
/// a probe is awaited.
const RUNS_EVERY: Duration = Duration::from_millis(50);

/// How long a service whose probe has gone has to exit.
const EXIT_GRACE: Duration = Duration::from_secs(1);

/// How long one `clock.advance` may take, on real time.
const ADVANCE_CEILING: Duration = Duration::from_secs(300);

/// How many timers one `clock.advance` stops at, at most.
const MAX_STEPS: usize = 100_000;

/// The service name a test runner's own process connects its probe as.
const RUNNER: &str = "test";

/// The headers Spul sets on the requests it sends in.
pub(crate) const SPULS_HEADERS: [&str; 4] = ["traceparent", "tracestate", "host", "content-length"];

fn internal(message: impl Into<String>) -> ToolError {
    ToolError::Internal(message.into())
}

fn invalid(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidParams, message)
}

/// Where a session's virtual clock stands, a `Date.now` value.
pub(crate) struct Position {
    start_ms: f64,
    now_ms: Mutex<f64>,
}

impl Position {
    pub(crate) fn new(start_ms: f64) -> Position {
        Position {
            start_ms,
            now_ms: Mutex::new(start_ms),
        }
    }

    fn now(&self) -> f64 {
        *self.now_ms.lock().expect("clock lock")
    }

    fn set(&self, to_ms: f64) {
        *self.now_ms.lock().expect("clock lock") = to_ms;
    }

    /// `ms` on the run clock: nanoseconds since the clock's start.
    fn t(&self, ms: f64) -> u64 {
        ((ms - self.start_ms).max(0.0) * 1e6).round() as u64
    }
}

/// The run clock under a virtual clock: where the clock stands.
struct RunClock(Arc<Position>);

impl spul_timeline::Clock for RunClock {
    fn now(&self) -> u64 {
        self.0.t(self.0.now())
    }
}

/// Writes what the slice does to the session's run.
struct Scribe {
    writer: Arc<dyn TimelineWriter>,
    /// For what a test sends in: see [`Redactor::sent`].
    redactor: Redactor,
    /// The cause a trace of the page's stands for.
    page: Option<Causes>,
    /// Each request sent in, by its trace.
    sent: Mutex<HashMap<String, Sent>>,
    /// Whether a pass-through host answered a call.
    passed_through: AtomicBool,
    /// Set once the slice is ready and has settled.
    ready: AtomicBool,
    /// Set when the services are told to stop: what they do from then on
    /// is no part of the run.
    closed: AtomicBool,
    /// The first event that could not be written.
    lost: Mutex<Option<String>>,
    /// The connections that the services' probes refused, each named
    /// `CONNECT url`.
    blocked: Mutex<Vec<String>>,
    verdict: Verdict,
}

/// What a page's traces come from, by trace id.
pub(crate) type Causes = Box<dyn Fn(&str) -> Option<String> + Send + Sync>;

struct Sent {
    /// The request's action, which everything in its trace names.
    cause: String,
    /// The seq of its response's event, once it is answered.
    answered: Option<u64>,
}

impl Scribe {
    fn write(
        &self,
        stream: Stream,
        cause: Option<&str>,
        origin: &Origin,
        body: Value,
    ) -> Option<u64> {
        match self.writer.append_from(stream, cause, Some(origin), body) {
            Ok(seq) => Some(seq),
            Err(e) => {
                self.lose(e.to_string());
                None
            }
        }
    }

    fn lose(&self, why: String) {
        self.lost.lock().expect("lost lock").get_or_insert(why);
    }

    fn cause(&self, origin: &Origin) -> Option<String> {
        let trace = origin.trace_id.as_deref()?;
        let sent = self.sent.lock().expect("sent lock");
        let cause = sent.get(trace).map(|s| s.cause.clone());
        cause.or_else(|| self.page.as_ref()?(trace))
    }

    /// One step of a call between services, or of one Spul sent in.
    fn step(&self, mut step: Step) {
        // A refused call fails the test, so the run always says which.
        let refused = step.phase == NetworkPhase::Refused;
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        if matches!(step.answered_by, Some(AnsweredBy::PassThrough { .. })) {
            self.passed_through.store(true, Ordering::SeqCst);
        }
        if !refused && self.starting(&step.origin) {
            return;
        }
        step.origin = without_ready_trace(step.origin);
        let blob = step.body.as_ref().and_then(|b| {
            let stored = self.writer.put_blob(b);
            stored.map_err(|e| self.lose(e.to_string())).ok()
        });
        let (request_body, response_body) = match step.phase {
            NetworkPhase::Request => (blob, None),
            _ => (None, blob),
        };
        let body = NetworkBody {
            phase: step.phase,
            request: step.request,
            method: step.method,
            url: step.url,
            redirect_count: None,
            status: step.status,
            mime_type: step.mime_type,
            from_cache: None,
            error: step.error,
            duration_ms: None,
            answered_by: step.answered_by,
            periodic: step.periodic.then_some(true),
            faults: (!step.faults.is_empty()).then_some(step.faults),
            differs: step.differs,
            request_body: request_body.map(|h| h.0),
            response_body: response_body.map(|h| h.0),
        };
        let cause = self.cause(&step.origin);
        let seq = self.write(Stream::Network, cause.as_deref(), &step.origin, json!(body));
        if step.phase == NetworkPhase::Response && step.origin.process == EDGE {
            let mut sent = self.sent.lock().expect("sent lock");
            let trace = step.origin.trace_id.as_deref().unwrap_or_default();
            if let Some(sent) = sent.get_mut(trace) {
                sent.answered = seq;
            }
        }
    }

    /// Whether something happened only because Spul asked if a service was
    /// ready: no part of the run. What such a poll started and left running
    /// (a worker, say) is part of it from when the slice is ready.
    fn starting(&self, origin: &Origin) -> bool {
        polls_ready(origin) && !self.ready.load(Ordering::SeqCst)
    }

    /// Something a probe reported.
    fn heard(&self, event: HubEvent) {
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        match event {
            HubEvent::Record { origin, body, .. } => {
                if self.starting(&origin) {
                    return;
                }
                let origin = without_ready_trace(origin);
                let cause = self.cause(&origin);
                self.write(Stream::Service, cause.as_deref(), &origin, json!(body));
            }
            HubEvent::Escaped {
                service,
                api,
                detail,
                ..
            } => {
                let what = format!("clock: {api} in service:{service}");
                let body = ClockBody::Escaped { api, detail };
                self.write(Stream::Clock, None, &of(&service), json!(body));
                if let Err(e) = self.writer.declare_nondeterminism(&what) {
                    self.lose(e.to_string());
                }
            }
            HubEvent::Log {
                service,
                level,
                text,
                ..
            } => {
                let body = json!({"level": level, "text": text});
                self.write(Stream::Log, None, &of(&service), body);
            }
            HubEvent::Blocked {
                service,
                host,
                port,
                ..
            } => self.blocked(&service, &host, port),
            HubEvent::Connected { .. } | HubEvent::Disconnected { .. } => {}
        }
    }

    /// A connection to another machine that did not come to the gate, and
    /// that the service's probe refused.
    fn blocked(&self, service: &str, host: &str, port: u16) {
        let url = spul_world::services::connection_url(host, port);
        let nth = {
            let mut blocked = self.blocked.lock().expect("blocked lock");
            blocked.push(format!("CONNECT {url}"));
            blocked.len()
        };
        let base = Step {
            phase: NetworkPhase::Request,
            request: format!("b{nth}"),
            origin: of(service),
            method: "CONNECT".into(),
            url,
            status: None,
            mime_type: None,
            error: None,
            answered_by: None,
            differs: None,
            periodic: false,
            faults: Vec::new(),
            body: None,
        };
        self.step(base.clone());
        self.step(Step {
            phase: NetworkPhase::Refused,
            ..base
        });
    }

    /// A span a service exported. One of a ready poll can come once the
    /// slice is ready, since a span leaves after what it describes, so
    /// none of that trace is kept. That leaves out, too, what a worker that
    /// a poll started does later, which its probe still records.
    fn span(&self, span: otlp::Span) {
        if self.closed.load(Ordering::SeqCst) || polls_ready(&span.origin) {
            return;
        }
        let cause = self.cause(&span.origin);
        self.write(
            Stream::Span,
            cause.as_deref(),
            &span.origin,
            json!(span.body),
        );
    }

    fn tool_error(&self, why: &str) {
        self.verdict.tool_error();
        let _ = self
            .writer
            .append(Stream::Log, None, json!({"tool_error": why}));
    }
}

fn polls_ready(origin: &Origin) -> bool {
    origin.trace_id.as_deref() == Some(READY_TRACE_ID)
}

/// `origin`, without the trace of Spul's ready polls: no action made it.
fn without_ready_trace(origin: Origin) -> Origin {
    if polls_ready(&origin) {
        Origin::process(origin.process)
    } else {
        origin
    }
}

fn of(service: &str) -> Origin {
    Origin::process(format!("service:{service}"))
}

/// What the probes report, written in the order it came, whether a call
/// or the background task gets to it first.
struct Reports {
    /// The spans the services export, which come when they come: a span's
    /// place is given by its trace.
    spans: Mutex<UnboundedReceiver<otlp::Span>>,
    rx: Mutex<UnboundedReceiver<HubEvent>>,
    scribe: Arc<Scribe>,
}

impl Reports {
    /// Writes everything already here.
    fn drain(&self) {
        let mut rx = self.rx.lock().expect("reports lock");
        while let Ok(event) = rx.try_recv() {
            self.scribe.heard(event);
        }
        let mut spans = self.spans.lock().expect("spans lock");
        while let Ok(span) = spans.try_recv() {
            self.scribe.span(span);
        }
    }

    /// Writes each report as it comes, until the hub is gone.
    async fn pump(self: Arc<Self>) {
        std::future::poll_fn(|cx| {
            let mut spans = self.spans.lock().expect("spans lock");
            while let std::task::Poll::Ready(Some(span)) = spans.poll_recv(cx) {
                self.scribe.span(span);
            }
            drop(spans);
            let mut rx = self.rx.lock().expect("reports lock");
            loop {
                match rx.poll_recv(cx) {
                    std::task::Poll::Ready(Some(event)) => self.scribe.heard(event),
                    std::task::Poll::Ready(None) => return std::task::Poll::Ready(()),
                    std::task::Poll::Pending => return std::task::Poll::Pending,
                }
            }
        })
        .await;
    }
}

/// How long a call between services is held to hear what a service did
/// before it. Past that the call goes on, and the run may have what the
/// two did in another order.
const HEAR_CEILING: Duration = Duration::from_secs(1);

/// How long a page's request is held for what the page asked before it to
/// settle. Past that it goes on: the earlier one may wait for it.
const TURN_CEILING: Duration = Duration::from_secs(5);

/// Writes the gate's steps among what the probes report, in the order
/// things happened: the two reach Spul on connections of their own, so
/// before each step it waits for the reports that go first.
struct Steps {
    session: String,
    hub: Hub,
    reports: Arc<Reports>,
    /// The slice, once it is ready.
    live: Arc<OnceLock<Weak<Live>>>,
}

#[async_trait]
impl Observer for Steps {
    fn step(&self, step: Step) {
        self.reports.drain();
        self.reports.scribe.step(step);
    }

    async fn calling(&self, service: &str) {
        let heard = self.hub.caught_up(&self.session, service);
        let _ = tokio::time::timeout(HEAR_CEILING, heard).await;
    }

    async fn asking(&self) {
        let Some(live) = self.live.get().and_then(Weak::upgrade) else {
            return;
        };
        // One that does not settle fails the call that waits for it.
        let _ = tokio::time::timeout(TURN_CEILING, live.settle_for(Next::Request)).await;
    }

    async fn letting_go(&self) {
        if let Some(live) = self.live.get().and_then(Weak::upgrade) {
            let _ = live.settle_for(Next::LetGo).await;
        }
    }

    /// The answer can come before the probe says the request is answered,
    /// so it waits until the service handles fewer requests than there are
    /// calls to it.
    async fn answering(&self, service: &str, open: usize) {
        let mut changes = self.hub.changes();
        let heard = async {
            loop {
                changes.borrow_and_update();
                let _ = self.hub.caught_up(&self.session, service).await;
                let handling = self.hub.busy(&self.session);
                let handling = handling
                    .iter()
                    .filter(|(s, w)| s == service && w.kind == WorkKind::Request);
                if handling.count() < open || changes.changed().await.is_err() {
                    break;
                }
            }
        };
        let _ = tokio::time::timeout(HEAR_CEILING, heard).await;
    }

    /// Its probe has answered by now, or gone. So what the next request
    /// meets does not depend on how soon it comes.
    async fn lost(&self, service: &str) {
        if let Some(live) = self.live.get().and_then(Weak::upgrade) {
            live.see_exits(Some(service)).await;
        }
    }
}

/// Stops a task when dropped.
struct Task(JoinHandle<()>);

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// How the slice stands.
#[derive(Debug, PartialEq)]
pub(crate) enum Standing {
    Idle,
    /// What is left waits for the virtual clock to move.
    Waiting,
    /// Work Spul waits for, named.
    Busy(Vec<String>),
}

/// What the caller lets happen once the slice has settled.
#[derive(Clone, Copy, PartialEq)]
enum Next {
    Nothing,
    /// A page's request that waits to go: see [`Live::under_way`].
    Request,
    /// The end of a request the page gave up on.
    LetGo,
    /// The answers that faults hold and are due by this time.
    Due(f64),
}

impl Next {
    /// Whether it does not wait for the page's requests that are yet to go.
    fn is_turn(self) -> bool {
        matches!(self, Next::Request | Next::LetGo)
    }
}

/// Whether it is what a service was asked to do, rather than a message on its
/// way or a timer.
fn is_work(work: &ServiceWork) -> bool {
    matches!(
        work.kind,
        WorkKind::Request | WorkKind::Job | WorkKind::Other
    )
}

/// One running slice.
pub(crate) struct Live {
    session: String,
    scribe: Arc<Scribe>,
    reports: Arc<Reports>,
    _pump: Task,
    hub: Hub,
    _listener: Listener,
    /// Where the services export their spans, and this run's place there.
    _receiver: (otlp::Receiver, otlp::OpenRun),
    probe: ProbeAccess,
    gate: Arc<ServiceGate>,
    running: Mutex<Vec<Running>>,
    /// The slice's services, and those of them with a probe.
    services: Vec<String>,
    probed: BTreeSet<String>,
    /// What each service with a probe runs, every one of which loads it.
    probes: BTreeSet<Member>,
    databases: Servers,
    redis: Vec<Redis>,
    /// What sets the time its databases read, unless time is real.
    database_clock: tokio::sync::Mutex<Option<Clocks>>,
    /// `None` when time is real.
    clock: Option<Arc<Position>>,
    seed: u32,
    started: Instant,
    settle_within: Duration,
    /// The tape to write when it ends, in record mode.
    recording: Option<gate::Recording>,
    reliance: gate::Reliance,
    /// Requests sent in that may still be waiting for their answer.
    sending: Mutex<JoinSet<()>>,
    sends: AtomicU64,
    /// Which calls that fail the test a check has already named.
    told: verdict::Told,
    turn: Arc<tokio::sync::Mutex<()>>,
    /// How many timers each process had set when its service last stood still
    /// with no request or job under way. What sets them is no request: one may
    /// ask a queue for messages all the while.
    idle_timers: Mutex<BTreeMap<(String, u64), IdleTimers>>,
    /// The calls each service had open then.
    idle_calls: Mutex<IdleCalls>,
    /// What the hub's and the gate's changes read when the slice was last
    /// sure to stand still. Until one moves on, or a timer runs, it still
    /// does.
    still_at: Mutex<Option<(u64, u64)>>,
    /// How many times in a row each set of work and timers turned out to wait
    /// for the clock, when it was watched for as long as that takes.
    stood: Mutex<HashMap<Shape, u32>>,
}

/// The timers a process had set when its service last stood idle.
struct IdleTimers {
    /// How many, without one that has run since and was not set again.
    set: u64,
    /// When the first of them was due, until it has run.
    next_due_ms: Option<f64>,
}

impl IdleTimers {
    /// How many of those it has now were set since. One that is due before
    /// any it had then is, even when it put another of them off. One that is
    /// due later, and put another off, is not counted: an idle timer that was
    /// only put off looks the same.
    fn set_since(&self, now: &ProbeClockState) -> u64 {
        let sooner = matches!((now.next_due_ms, self.next_due_ms), (Some(a), Some(b)) if a < b);
        now.pending.saturating_sub(self.set).max(sooner.into())
    }
}

/// The calls that services had open when they last stood idle. One that asks
/// another service again and again has a new call each time: that one takes the
/// place of the one before it, so that it is not taken for a request's.
#[derive(Default)]
struct IdleCalls {
    places: Vec<Place>,
    /// Every call that was open when this last looked.
    seen: HashSet<String>,
}

struct Place {
    from: String,
    method: String,
    /// The URL without its query, where a poll says what it has already.
    url: String,
    /// The call, by request, and `None` from when it ends until the next.
    request: Option<String>,
}

impl Place {
    fn of(call: &OpenCall) -> Place {
        Place {
            from: call.from.clone(),
            method: call.method.clone(),
            url: address(call).to_owned(),
            request: Some(call.request.clone()),
        }
    }
}

fn address(call: &OpenCall) -> &str {
    call.url.split('?').next().unwrap_or_default()
}

impl IdleCalls {
    /// Gives the place of each call that ended to one that began since. One
    /// that was open beside it is another's.
    fn follow(&mut self, open: &[OpenCall]) {
        for place in &mut self.places {
            let ended = |request: &String| !open.iter().any(|c| c.request == *request);
            place.request.take_if(|request| ended(request));
        }
        for call in open.iter().filter(|c| !self.seen.contains(&c.request)) {
            let next = self.places.iter_mut().find(|place| {
                place.request.is_none()
                    && place.from == call.from
                    && place.method == call.method
                    && place.url == address(call)
            });
            if let Some(place) = next {
                place.request = Some(call.request.clone());
            }
        }
        self.seen = open.iter().map(|c| c.request.clone()).collect();
    }

    fn has(&self, call: &OpenCall) -> bool {
        let mut requests = self.places.iter().filter_map(|p| p.request.as_ref());
        requests.any(|request| *request == call.request)
    }
}

/// What is under way in a slice, by the names this run of it has: the work
/// and the calls, and when the next timer is due.
type Scene = (Vec<(String, String)>, Vec<String>, Option<u64>);

/// What is under way in a slice, but for the names each run of it has: the
/// work, the calls, how many timers each process has, and in how many ms the
/// next one is due. A timer of another length is not the same wait again.
type Shape = (
    Vec<(String, String, Option<String>)>,
    Vec<(String, String, String)>,
    Vec<(String, u64, u64, Option<i64>)>,
);

impl Live {
    /// The work under way in the services and the calls open between them,
    /// without the declared polls and the work each one is at both ends:
    /// settling never waits for those. Nor does a page's request that is
    /// next to go (`turn`) wait for itself and those behind it.
    fn under_way(&self, turn: bool) -> (Vec<(String, ServiceWork)>, Vec<OpenCall>) {
        let mut busy = self.hub.busy(&self.session);
        let open = self.gate.open_calls();
        self.idle_calls.lock().expect("calls lock").follow(&open);
        let (polls, calls): (Vec<_>, Vec<_>) = open
            .into_iter()
            .filter(|c| !(turn && c.queued))
            .partition(|c| c.periodic);
        for poll in &polls {
            // One whose answer a fault holds is no work at its service.
            let asked = poll.held.is_none().then_some((&poll.to, WorkKind::Request));
            let ends = [(&poll.from, WorkKind::Message)];
            for (service, kind) in ends.into_iter().chain(asked) {
                let its = |(s, w): &(String, ServiceWork)| s == service && w.kind == kind;
                if let Some(at) = busy.iter().position(its) {
                    busy.remove(at);
                }
            }
        }
        (busy, calls)
    }

    /// Whether each service has had as many timers set since it last stood
    /// idle as it has requests, jobs and pieces of declared work under
    /// way that wait for no other service, in a call made since then: one of them each, as far as Spul
    /// can tell. The same goes for the jobs a process runs and the timers set
    /// in it: one that the web server set for a request is none that the job
    /// it queued waits for in a worker.
    fn timers_set(&self, states: &[(String, u64, ProbeClockState)], turn: bool) -> bool {
        let (busy, calls) = self.under_way(turn);
        let before = self.idle_timers.lock().expect("timers lock");
        let sets = states.iter().map(|(service, pid, state)| {
            let process = (service.clone(), *pid);
            let idle = before.get(&process);
            let since = idle.map_or(state.pending, |idle| idle.set_since(state));
            (process, since as usize)
        });
        let sets: BTreeMap<_, _> = sets.collect();
        let set = |service: &str| {
            let its = sets.iter().filter(|((name, _), _)| name == service);
            its.map(|(_, set)| set).sum::<usize>()
        };
        let idle_calls = self.idle_calls.lock().expect("calls lock");
        let asking = |service: &str| {
            let its = calls.iter().filter(|c| c.from == service);
            its.filter(|c| !idle_calls.has(c)).count()
        };
        let mut work: BTreeMap<&str, usize> = BTreeMap::new();
        for (service, w) in &busy {
            if is_work(w) {
                *work.entry(service).or_default() += 1;
            }
        }
        let all = work
            .into_iter()
            .all(|(service, work)| set(service) >= work.saturating_sub(asking(service)));
        let mut jobs = self.hub.running_jobs(&self.session).into_iter();
        all && jobs.all(|(process, running)| {
            let set = sets.get(&process).copied().unwrap_or(0);
            set >= running.saturating_sub(asking(&process.0))
        })
    }

    /// Notes the timers and calls of each service that has no work under way.
    fn note_idle(&self, states: Vec<(String, u64, ProbeClockState)>) {
        let (busy, calls) = self.under_way(false);
        let works = |service: &str| busy.iter().any(|(of, w)| of == service && is_work(w));
        let mut timers = self.idle_timers.lock().expect("timers lock");
        for (service, pid, state) in states {
            if !works(&service) {
                let (set, next_due_ms) = (state.pending, state.next_due_ms);
                timers.insert((service, pid), IdleTimers { set, next_due_ms });
            }
        }
        let mut idle = self.idle_calls.lock().expect("calls lock");
        idle.places.retain(|place| works(&place.from));
        let its = calls.iter().filter(|c| !works(&c.from));
        idle.places.extend(its.map(Place::of));
    }

    pub(crate) fn standing(&self) -> Standing {
        self.standing_for(Next::Nothing)
    }

    fn standing_for(&self, next: Next) -> Standing {
        let (busy, calls) = self.under_way(next.is_turn());
        if busy.is_empty() && calls.is_empty() {
            return Standing::Idle;
        }
        let names = || {
            let work = busy
                .iter()
                .map(|(service, w)| format!("{service}: {}", w.detail.as_deref().unwrap_or(&w.id)));
            let open = calls
                .iter()
                .map(|c| format!("{} {} from {}", c.method, c.url, c.from));
            work.chain(open).collect()
        };
        let later = match (&self.clock, self.next_due()) {
            (Some(clock), Some(due)) => due > clock.now(),
            _ => false,
        };
        // An answer a fault holds is Spul's to release, now or later.
        let held = calls.iter().any(|c| c.held.is_some());
        // One the page gave up on is about to end, whatever it waits for.
        let ending = next != Next::LetGo && calls.iter().any(|c| c.given_up);
        // Work that real time ends, not the clock: a query, a call that
        // left the gate's sight, or one to a service that has no probe or
        // has not yet said it received it.
        let real = busy.iter().any(|(service, w)| match w.kind {
            // A worker takes it on real time, unless it may wait for the
            // clock as well.
            WorkKind::Job if w.queued == Some(true) && self.has_workers(service) => {
                !self.job_may_wait_for_the_clock(service, &busy)
            }
            WorkKind::Timer => true,
            WorkKind::Message => {
                let through_the_gate = calls.iter().filter(|c| c.from == *service).count();
                let messages = busy
                    .iter()
                    .filter(|(s, w)| s == service && w.kind == WorkKind::Message);
                messages.count() > through_the_gate
            }
            WorkKind::Other => w.id == "first work report",
            WorkKind::Request | WorkKind::Job => false,
        }) || calls.iter().filter(|c| c.held.is_none()).any(|c| {
            // As many calls as it says it handles, and none on its way.
            let asked = calls.iter().filter(|o| o.to == c.to && o.held.is_none());
            let handling = busy
                .iter()
                .filter(|(service, w)| *service == c.to && w.kind == WorkKind::Request);
            c.queued || asked.count() > handling.count()
        });
        if (later || held) && !real && !ending {
            Standing::Waiting
        } else {
            Standing::Busy(names())
        }
    }

    /// Whether the clock may be what a waiting job of `service` needs: its
    /// worker looks for jobs on a timer, or is at one that waits itself.
    /// Neither is sure, as the timer may be a heartbeat and another worker
    /// may be free, so [`Live::settle_for`] looks for longer.
    fn job_may_wait_for_the_clock(&self, service: &str, busy: &[(String, ServiceWork)]) -> bool {
        let running = |(of, w): &(String, ServiceWork)| {
            of == service && w.kind == WorkKind::Job && w.queued != Some(true)
        };
        busy.iter().any(running) || self.hub.worker_has_timer(&self.session, service)
    }

    /// Whether a job waits that a worker is to run.
    fn jobs_wait(&self, turn: bool) -> bool {
        let (busy, _) = self.under_way(turn);
        let mut jobs = busy.iter().filter(|(_, w)| w.kind == WorkKind::Job);
        jobs.any(|(service, w)| w.queued == Some(true) && self.has_workers(service))
    }

    /// Whether a service with a probe runs workers beside it.
    fn has_workers(&self, service: &str) -> bool {
        let mut members = self.probes.iter();
        members.any(|m| m.service == service && m.worker.is_some())
    }

    /// A service with a job that waits, when all its workers have exited.
    fn abandoned(&self, turn: bool) -> Option<String> {
        let (busy, _) = self.under_way(turn);
        let waiting = |w: &ServiceWork| w.kind == WorkKind::Job && w.queued == Some(true);
        let mut waiting = busy.into_iter().filter(|(_, w)| waiting(w));
        let mut running = self.running.lock().expect("running lock");
        let mut gone = |service: &str| {
            let mut its = running
                .iter_mut()
                .filter(|r| r.member.service == service && r.member.worker.is_some());
            its.all(|r| r.exited().is_some())
        };
        let found = waiting.find(|(service, _)| self.has_workers(service) && gone(service));
        found.map(|(service, _)| service)
    }

    /// How each of a service's workers that has exited did.
    fn why_workers_exited(&self, service: &str) -> String {
        let mut running = self.running.lock().expect("running lock");
        let its = running
            .iter_mut()
            .filter(|r| r.member.service == service && r.member.worker.is_some());
        let whys = its.filter_map(|r| r.how_exited().map(|e| e.to_string()));
        whys.collect::<Vec<_>>().join("\n")
    }

    /// What is under way now, and the timers of each process.
    fn shape(&self, states: &[(String, u64, ProbeClockState)]) -> Shape {
        let (busy, calls) = self.under_way(false);
        let busy = busy.into_iter();
        let mut busy: Vec<_> = busy
            .map(|(service, w)| (service, format!("{:?} {:?}", w.kind, w.queued), w.detail))
            .collect();
        let calls = calls.into_iter();
        let mut calls: Vec<_> = calls.map(|c| (c.from, c.method, c.url)).collect();
        let timers = states.iter();
        let mut timers: Vec<_> = timers
            .map(|(s, pid, c)| {
                let next = c.next_due_ms.map(|due| (due - c.now_ms).round() as i64);
                (s.clone(), *pid, c.pending, next)
            })
            .collect();
        busy.sort();
        calls.sort();
        timers.sort();
        (busy, calls, timers)
    }

    fn scene(&self) -> Scene {
        let (busy, calls) = self.under_way(false);
        let mut busy: Vec<_> = busy.into_iter().map(|(s, w)| (s, w.id)).collect();
        let mut calls: Vec<_> = calls.into_iter().map(|c| c.request).collect();
        busy.sort();
        calls.sort();
        (busy, calls, self.next_due().map(f64::to_bits))
    }

    /// The calls whose answers a `reorder` holds.
    fn reordered(&self) -> Vec<String> {
        let calls = self.gate.open_calls().into_iter();
        let held = calls.filter(|c| matches!(c.held, Some(Held::Turn(_))));
        held.map(|c| c.request).collect()
    }

    /// When the next timer in a service, or answer a fault holds, is due.
    pub(crate) fn next_due(&self) -> Option<f64> {
        let timers = self.hub.next_due(&self.session).into_iter();
        timers.chain(self.gate.next_due()).reduce(f64::min)
    }

    /// Waits until the slice is idle, or waits for nothing but the clock.
    /// Each answer a `reorder` holds goes out on the way, one at a time,
    /// whenever the rest has settled.
    pub(crate) async fn settle(&self) -> EngineResult<()> {
        self.settle_for(Next::Nothing).await
    }

    /// The same, before the caller lets `next` happen. That may lead to the
    /// calls a `reorder` lacks, so one short of its window keeps its answers.
    async fn settle_for(&self, next: Next) -> EngineResult<()> {
        self.settle_past(next, false).await
    }

    /// The same. With `flickers`, what comes and goes, such as a callback that
    /// a client sets each time it cannot reach its server, does not begin the
    /// wait for [`STILL_UNSURE`] anew.
    async fn settle_past(&self, next: Next, flickers: bool) -> EngineResult<()> {
        let turn = next.is_turn();
        let deadline = tokio::time::Instant::now() + self.settle_within;
        let (mut work, mut calls) = (self.hub.changes(), self.gate.changes());
        // The answers a `reorder` short of its window holds, and since when.
        let mut lone = (Vec::new(), tokio::time::Instant::now());
        // What was under way when it last stood still, and since when.
        let mut same: Option<(Scene, tokio::time::Instant)> = None;
        loop {
            // Seen from here on: any later change wakes the waits below.
            let seen = (*work.borrow_and_update(), *calls.borrow_and_update());
            let changed = async {
                tokio::select! {
                    _ = work.changed() => {}
                    _ = calls.changed() => {}
                }
            };
            let was_still = *self.still_at.lock().expect("still lock") == Some(seen);
            let standing = self.standing_for(next);
            if let Standing::Busy(what) = &standing {
                let left = deadline.saturating_duration_since(tokio::time::Instant::now());
                if self.abandoned(turn).is_some() {
                    // What it did and wrote last may still be on its way.
                    tokio::time::sleep(RUNS_EVERY).await;
                    let Some(service) = self.abandoned(turn) else {
                        continue;
                    };
                    return Err(Error::new(
                        ErrorKind::NotIdle,
                        format!(
                            "nothing is left to run what waits ({}): {}",
                            what.join(", "),
                            self.why_workers_exited(&service)
                        ),
                    ));
                }
                let look = left.min(RUNS_EVERY);
                let changed = tokio::time::timeout(look, changed).await;
                if changed.is_err() && look == left {
                    return Err(Error::new(
                        ErrorKind::NotIdle,
                        format!(
                            "the slice did not settle in {:?}: {}",
                            self.settle_within,
                            what.join(", ")
                        ),
                    ));
                }
                continue;
            }
            // Every report a probe had on its way is here once it answers.
            let asked = tokio::time::timeout_at(deadline, self.hub.now(&self.session)).await;
            let states =
                asked.map_err(|_| internal("the services' probes stopped answering"))??;
            let short = self.gate.reorder_short();
            let more = short
                && match next {
                    Next::Nothing => false,
                    Next::Request | Next::LetGo => true,
                    Next::Due(now) => self.gate.next_due().is_some_and(|due| due <= now),
                };
            let held = if short { self.reordered() } else { Vec::new() };
            if held != lone.0 {
                lone = (held, tokio::time::Instant::now());
            }
            let still = match standing {
                Standing::Waiting if was_still => Duration::ZERO,
                Standing::Waiting if !self.timers_set(&states, turn) || self.jobs_wait(turn) => {
                    let scene = flickers.then(|| self.scene());
                    if same.as_ref().map(|(was, _)| was) != scene.as_ref() {
                        same = scene.map(|scene| (scene, tokio::time::Instant::now()));
                    }
                    let stood = same.as_ref().map_or(Duration::ZERO, |(_, at)| at.elapsed());
                    STILL_UNSURE.saturating_sub(stood).max(STILL)
                }
                // Counted from when it last held another, as a poll may
                // change something more often than this.
                Standing::Waiting if short && !more => {
                    STILL_SHORT.saturating_sub(lone.1.elapsed()).max(STILL)
                }
                Standing::Waiting => STILL,
                _ => Duration::ZERO,
            };
            // Only what stood still for as long as it takes, again and again,
            // is believed sooner; once it did not, it starts anew.
            let shape = (matches!(next, Next::Due(_)) && !short && still >= STILL)
                .then(|| self.shape(&states));
            let stood = |shape: &Shape| self.stood.lock().expect("stood lock").get(shape).copied();
            let stood = shape.as_ref().and_then(stood).unwrap_or(0);
            let watch = match still {
                _ if stood < STOOD => still,
                STILL => STILL_AGAIN,
                _ => STILL,
            };
            let changed = tokio::select! {
                biased;
                () = changed => true,
                () = quiet::passes(watch) => false,
            };
            if let Some(shape) = shape {
                let times = if changed { 0 } else { STOOD.min(stood + 1) };
                self.stood.lock().expect("stood lock").insert(shape, times);
            }
            if changed {
                continue;
            }
            self.reports.drain();
            if more {
                return Ok(());
            }
            if self.gate.release_reordered() {
                continue;
            }
            self.note_idle(states);
            *self.still_at.lock().expect("still lock") = Some(seen);
            return Ok(());
        }
    }

    /// Reads the clock of every process, as one.
    fn combined(&self, states: &[(String, u64, ProbeClockState)]) -> (u64, u64, Option<f64>) {
        let fired = states.iter().map(|(_, _, s)| s.fired).sum();
        let pending: u64 = states.iter().map(|(_, _, s)| s.pending).sum();
        // An answer a fault holds is a timer of the world's own, and a job
        // queued for later one of its service's.
        let ours = self.gate.held() + self.hub.jobs_for_later(&self.session);
        (fired, pending + ours as u64, self.next_due())
    }

    async fn clock_now(&self) -> EngineResult<ClockState> {
        let Some(clock) = &self.clock else {
            return Ok(ClockState {
                mode: ClockMode::Real,
                t: u64::try_from(self.started.elapsed().as_nanos()).unwrap_or(u64::MAX),
                wall_ms: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0.0, |d| d.as_secs_f64() * 1000.0),
                pending: 0,
                next_due: None,
            });
        };
        let states = self.hub.now(&self.session).await?;
        let (_, pending, next_due) = self.combined(&states);
        Ok(ClockState {
            mode: ClockMode::Virtual,
            t: clock.t(clock.now()),
            wall_ms: clock.now(),
            pending,
            next_due: next_due.map(|d| clock.t(d)),
        })
    }

    /// What ticks whenever the services' work, or the calls between them,
    /// change.
    pub(crate) fn changes(
        &self,
    ) -> (
        tokio::sync::watch::Receiver<u64>,
        tokio::sync::watch::Receiver<u64>,
    ) {
        (self.hub.changes(), self.gate.changes())
    }

    /// When the next timer is due, if the slice waits for one that was set for
    /// what is under way, or for an answer a fault holds, and the same has been
    /// under way for `watch`. `None` if it does not. What comes and goes, such
    /// as a callback of a client that cannot reach its server, only makes that
    /// [`STILL_NOISY`] longer.
    pub(crate) async fn waits_for_timer(&self, watch: Duration) -> EngineResult<Option<f64>> {
        let (mut work, mut calls) = self.changes();
        let mut same: Option<(Scene, tokio::time::Instant)> = None;
        let mut noisy = false;
        loop {
            work.borrow_and_update();
            calls.borrow_and_update();
            match self.settle_past(Next::Nothing, true).await {
                Ok(()) => {}
                Err(e) if e.data.kind == ErrorKind::NotIdle => return Ok(None),
                Err(e) => return Err(e),
            }
            if self.standing() != Standing::Waiting {
                return Ok(None);
            }
            let states = self.hub.now(&self.session).await?;
            let held = self.gate.open_calls().into_iter();
            let mut held = held.filter_map(|c| c.held);
            if !held.any(|h| matches!(h, Held::Until(_))) && !self.timers_set(&states, false) {
                return Ok(None);
            }
            let scene = self.scene();
            if same.as_ref().map(|(was, _)| was) != Some(&scene) {
                same = Some((scene, tokio::time::Instant::now()));
                noisy = false;
            }
            let stood = same.as_ref().map_or(Duration::ZERO, |(_, at)| at.elapsed());
            let noise = if noisy { STILL_NOISY } else { Duration::ZERO };
            let watch = (watch + noise).saturating_sub(stood);
            tokio::select! {
                biased;
                _ = work.changed() => noisy = true,
                _ = calls.changed() => noisy = true,
                () = quiet::passes(watch) => return Ok(self.next_due()),
            }
        }
    }

    /// Moves every service's clock to `stop`, the next time one has a timer
    /// due or before it, and lets the slice settle there. Gives how many
    /// timers ran.
    pub(crate) async fn step_to(&self, stop: f64) -> EngineResult<u64> {
        self.step_past(stop, false).await
    }

    /// The same, for a page on its way.
    pub(crate) async fn step_ahead(&self, stop: f64) -> EngineResult<u64> {
        self.step_past(stop, true).await
    }

    /// How many timers each process has whose first one, of those it had when
    /// its service last stood idle, is due at `stop`.
    async fn idle_timers_due(&self, stop: f64) -> EngineResult<BTreeMap<(String, u64), u64>> {
        let due: BTreeSet<_> = {
            let mut idle = self.idle_timers.lock().expect("timers lock");
            let due = idle.iter_mut().filter_map(|(process, idle)| {
                let due = idle.next_due_ms.take_if(|due| *due <= stop)?;
                // One that was due before was cleared.
                (due == stop).then(|| process.clone())
            });
            due.collect()
        };
        if due.is_empty() {
            return Ok(BTreeMap::new());
        }
        let states = self.hub.now(&self.session).await?.into_iter();
        let pending = states.map(|(service, pid, state)| ((service, pid), state.pending));
        Ok(pending
            .filter(|(process, _)| due.contains(process))
            .collect())
    }

    /// Takes each of those off that ran and was not set again, now that what
    /// it started has settled: the next timer that is set is one more. `had`
    /// is how many timers its process had before.
    async fn forget_idle_timers(&self, had: BTreeMap<(String, u64), u64>) -> EngineResult<()> {
        if had.is_empty() {
            return Ok(());
        }
        // Asked for again: no report says that a timer was set which is not
        // the next one due.
        let states = self.hub.now(&self.session).await?;
        let mut idle = self.idle_timers.lock().expect("timers lock");
        for (service, pid, now) in states {
            let process = (service, pid);
            let fewer = had.get(&process).is_some_and(|had| now.pending < *had);
            // With a next one, its service has stood idle again since.
            let idle = idle.get_mut(&process);
            if let Some(idle) = idle.filter(|idle| fewer && idle.next_due_ms.is_none()) {
                idle.set = idle.set.saturating_sub(1);
            }
        }
        Ok(())
    }

    async fn step_past(&self, stop: f64, ahead: bool) -> EngineResult<u64> {
        // First of all, so that a timer that runs finds its database there.
        if let Some(databases) = self.database_clock.lock().await.as_mut() {
            databases.set(stop).await?;
        }
        // Before the probes: what their timers do happens at `stop`.
        if let Some(clock) = &self.clock {
            clock.set(stop);
        }
        self.gate.set_now(stop);
        let mut had = self.idle_timers_due(stop).await?;
        let states = self.hub.advance(&self.session, stop).await?;
        // Of two that ran, nothing says which was set again. So one that ran
        // for good beside the request's own stays counted, and a page that
        // waits again after that ends in `not_idle`, rather than be moved past
        // real work beside a heartbeat.
        let alone = states.iter().filter(|(.., state)| state.fired == 1);
        let alone: BTreeSet<_> = alone.map(|(s, pid, _)| (s.clone(), *pid)).collect();
        had.retain(|process, _| alone.contains(process));
        let mut fired = self.combined(&states).0;
        if fired > 0 {
            *self.still_at.lock().expect("still lock") = None;
        }
        self.settle_past(Next::Due(stop), ahead).await?;
        self.forget_idle_timers(had).await?;
        // Then each answer due by now, once what came before it settled.
        while self.gate.release_due(stop) {
            fired += 1;
            self.settle_past(Next::Due(stop), ahead).await?;
        }
        Ok(fired)
    }

    /// Lets go of the services' databases once the clock has moved, so that
    /// an app may drop or copy one.
    pub(crate) fn clock_rests(&self) {
        // The next advance finds out for itself what waits for the clock.
        self.stood.lock().expect("stood lock").clear();
        // One that is being set is in use, and rests after that.
        if let Ok(mut databases) = self.database_clock.try_lock() {
            databases.iter_mut().for_each(Clocks::rest);
        }
    }

    /// How many timers wait for the clock, and when the next is due.
    pub(crate) async fn timers(&self) -> EngineResult<(u64, Option<f64>)> {
        let states = self.hub.now(&self.session).await?;
        let (_, pending, next_due) = self.combined(&states);
        Ok((pending, next_due))
    }

    /// Moves every service's clock together, stopping at each timer on the
    /// way to let the slice settle, so what one service's timer starts in
    /// another happens at the time it was due.
    async fn clock_advance(&self, params: &ClockAdvanceParams) -> EngineResult<ClockAdvanceResult> {
        let clock = self.clock.as_ref().ok_or_else(|| {
            invalid(
                "this session's clock is real; a [world] table in spul.toml runs sessions on a \
                 virtual clock",
            )
        })?;
        // The next timer is the one that is next once the slice settled.
        self.settle().await?;
        let from_ms = clock.now();
        let due = || self.next_due();
        let (to_ms, reason) = match (params.ms, params.to) {
            (Some(ms), None) if ms.is_finite() && ms >= 0.0 => {
                (from_ms + ms, AdvanceReason::Duration)
            }
            (None, Some(ClockTarget::NextTimer)) => (
                due().map_or(from_ms, |d| d.max(from_ms)),
                AdvanceReason::NextTimer,
            ),
            _ => {
                return Err(invalid(
                    "clock.advance takes exactly one of ms (a duration of 0 or more) and to",
                ))
            }
        };
        if to_ms > MAX_WALL_MS {
            return Err(invalid(format!(
                "cannot move the clock to {to_ms}: past the latest time Date can hold"
            )));
        }
        let mut fired = 0;
        let mut moved = Ok(());
        let begun = Instant::now();
        for step in 1.. {
            let stop = due().map_or(to_ms, |d| d.clamp(clock.now(), to_ms));
            if step > MAX_STEPS {
                moved = Err(internal(format!(
                    "the services had more than {MAX_STEPS} timers due in one clock.advance"
                ))
                .into());
                break;
            }
            match self.step_to(stop).await {
                Ok(ran) => fired += ran,
                Err(e) => {
                    moved = Err(e);
                    break;
                }
            }
            if stop >= to_ms && due().map_or(true, |d| d > to_ms) {
                break;
            }
            if begun.elapsed() > ADVANCE_CEILING {
                moved = Err(Error::new(
                    ErrorKind::NotIdle,
                    format!(
                        "clock.advance took over {ADVANCE_CEILING:?} for {step} of the timers on \
                         its way: advance less at a time"
                    ),
                ));
                break;
            }
        }
        self.clock_rests();
        // The clock moved, whether or not the slice then settled.
        let (from, to) = (clock.t(from_ms), clock.t(clock.now()));
        let body = ClockBody::Advance {
            from,
            to,
            reason,
            fired,
        };
        self.scribe
            .writer
            .append(Stream::Clock, None, json!(body))?;
        moved?;
        let states = self.hub.now(&self.session).await?;
        let (_, pending, next_due) = self.combined(&states);
        Ok(ClockAdvanceResult {
            from,
            to,
            fired,
            wall_ms: clock.now(),
            pending,
            next_due: next_due.map(|d| clock.t(d)),
        })
    }

    /// `http.send`: records the request, sends it in, and answers once the
    /// slice has settled.
    async fn send(&self, params: HttpSendParams) -> EngineResult<HttpSendResult> {
        let (headers, body) = self.checked(&params)?;
        let mut asked = self.ask(params, headers, body)?;
        let answer = self.answer(&mut asked).await?;
        self.sent(answer, asked.seq, &asked.trace_id)
    }

    /// Sends a request in and waits for its answer, moving a virtual clock
    /// to the slice's next timer for as long as the answer waits for one.
    /// `None` when that does not bring it. `headers` and `body` are what is
    /// sent, and `params` what the run says of it.
    async fn exchange(
        &self,
        params: HttpSendParams,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
        stopping: &AtomicBool,
    ) -> EngineResult<Option<Result<Answer, SendError>>> {
        // It hangs, at work that never ends or that no timer ends.
        let given_up = |e: Error| match e.data.kind {
            ErrorKind::NotIdle => Ok(None),
            _ => Err(e),
        };
        let _turn = self.turn.lock().await;
        let mut asked = self.ask(params, headers, body)?;
        let begun = Instant::now();
        loop {
            match self.answer(&mut asked).await {
                Ok(None) => {}
                Ok(answer) => return Ok(answer),
                Err(e) => return given_up(e),
            }
            if stopping.load(Ordering::SeqCst) {
                return Err(internal("the engine is shutting down").into());
            }
            if self.next_due().is_none() || begun.elapsed() > ADVANCE_CEILING {
                return Ok(None);
            }
            let next = ClockAdvanceParams {
                session: self.session.clone(),
                ms: None,
                to: Some(ClockTarget::NextTimer),
            };
            if let Err(e) = self.clock_advance(&next).await {
                return given_up(e);
            }
        }
    }

    /// Records a request and sends it in.
    fn ask(
        &self,
        params: HttpSendParams,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    ) -> EngineResult<Asked> {
        let cause = format!("send-{}", self.sends.fetch_add(1, Ordering::SeqCst) + 1);
        let trace = trace_context(self.seed, &cause);
        self.scribe.sent.lock().expect("sent lock").insert(
            trace.trace_id.clone(),
            Sent {
                cause: cause.clone(),
                answered: None,
            },
        );
        let origin = Origin {
            trace_id: Some(trace.trace_id.clone()),
            span_id: Some(trace.span_id.clone()),
            ..Origin::process(EDGE)
        };
        let record = HttpSentBody {
            source: SpulSource::Spul,
            event: HttpSentEvent::HttpSent,
            service: params.service.clone(),
            method: params.method.clone(),
            path: params.path.clone(),
            headers: params.headers,
            body: params.body,
            text: params.text,
        };
        let mut record = json!(record);
        self.scribe.redactor.sent(&mut record);
        let writer = &self.scribe.writer;
        let seq = writer.append_from(Stream::Action, Some(&cause), Some(&origin), record)?;
        let out = Outgoing {
            service: params.service,
            method: params.method,
            path: params.path,
            headers,
            body,
            trace: trace.clone(),
        };
        // On a task of its own: a caller that goes away does not cut it
        // short, and one left waiting for the clock goes on.
        let (done, answer) = oneshot::channel();
        let gate = self.gate.clone();
        let scribe = self.scribe.clone();
        let opened = self.gate.changes();
        self.sending
            .lock()
            .expect("sending lock")
            .spawn(async move {
                let answer = gate.send(out).await;
                // A service that Spul left without an answer may fail of it.
                let failed =
                    matches!(&answer, Err(SendError::Service(_))) && gate.unanswered().is_empty();
                // Here, as the caller may have left with it still waiting.
                if failed && !scribe.closed.load(Ordering::SeqCst) {
                    scribe.verdict.fail();
                }
                let _ = done.send(answer);
            });
        Ok(Asked {
            seq,
            trace_id: trace.trace_id,
            answer,
            opened,
        })
    }

    /// The answer to a request sent in, once the slice has settled: `None`
    /// while it waits for the clock.
    async fn answer(&self, asked: &mut Asked) -> EngineResult<Option<Result<Answer, SendError>>> {
        let Asked {
            trace_id,
            answer,
            opened,
            ..
        } = asked;
        let open = || {
            let mut calls = self.gate.open_calls().into_iter();
            calls.any(|c| c.from == EDGE && c.trace_id.as_ref() == Some(trace_id))
        };
        // Once it is under way, settling waits for it.
        let mut early = None;
        while early.is_none() && !open() {
            tokio::select! {
                _ = opened.changed() => {}
                answer = &mut *answer => early = Some(answer.ok()),
            }
        }
        self.settle().await?;
        let answer = match early {
            Some(answer) => answer,
            None if open() => return Ok(None),
            None => {
                let answer = tokio::time::timeout(ANSWER_CEILING, answer).await;
                answer
                    .map_err(|_| internal("the request ended without an answer"))?
                    .ok()
            }
        };
        let dropped = || internal("the request was dropped before its answer").into();
        answer.map(Some).ok_or_else(dropped)
    }

    /// `http.send`, with how it went noted on the run.
    pub(crate) async fn http_send(&self, params: HttpSendParams) -> EngineResult<HttpSendResult> {
        let mut result = self.send(params).await;
        if matches!(&result, Ok(r) if r.outcome == HttpOutcome::Failed) {
            if let Some(why) = self.unanswered() {
                result = Err(internal(why).into());
            }
        }
        // A service not in the slice is the caller's mistake, not the
        // app's; so is a request HTTP cannot carry.
        if !matches!(&result, Err(e) if e.data.kind == ErrorKind::NotFound) {
            // A connection refused or reset is the service's failure.
            self.scribe.verdict.note(&result, |r| match r.outcome {
                HttpOutcome::Failed => Outcome::Fail,
                HttpOutcome::Answered | HttpOutcome::Pending => Outcome::Pass,
            });
        }
        result
    }

    /// Fails a passing check when a service made a call that fails the test,
    /// such as one nothing answers, since the last check that said so.
    pub(crate) fn with_refusals(&self, assert: &mut AssertResult) {
        let unrecorded = match self.reliance.fails() {
            true => self.gate.unrecorded(),
            false => Vec::new(),
        };
        self.told.fail(assert, &self.refused(), &unrecorded);
    }

    /// Why the first call that Spul could not answer went without, if any.
    pub(crate) fn unanswered(&self) -> Option<String> {
        self.gate.unanswered().into_iter().next()
    }

    /// What the services asked so far that nothing answers, each named
    /// `METHOD url`.
    fn refused(&self) -> Vec<String> {
        let mut refused = self.gate.refused();
        refused.extend(self.scribe.blocked.lock().expect("blocked lock").clone());
        refused
    }

    /// The services' calls so far that the tape did not record, each named
    /// with how it differs from the one whose answer it was given.
    pub(crate) fn unrecorded(&self) -> Vec<String> {
        self.gate.unrecorded()
    }

    /// Refuses a check on what a service did when it records nothing here:
    /// its `never` would pass whatever it did.
    pub(crate) fn records(&self, params: &AssertHistoryParams) -> EngineResult<()> {
        let matchers = std::iter::once(&params.subject).chain(&params.other);
        for matcher in matchers.filter(|m| m.stream == Stream::Service) {
            let process = matcher.process.as_deref().unwrap_or_default();
            let Some(name) = process.strip_prefix("service:") else {
                let unseen = self.services.iter().find(|s| !self.probed.contains(*s));
                if let (true, Some(name)) = (process.is_empty(), unseen) {
                    return Err(invalid(format!(
                        "service {name} runs without a probe, so nothing records what it does: \
                         name the process to check, or match calls on the network stream"
                    )));
                }
                continue;
            };
            if !self.services.iter().any(|s| s == name) {
                return Err(invalid(format!(
                    "the session's slice runs no service {name:?}: match its calls on the \
                     network stream instead"
                )));
            }
            if !self.probed.contains(name) {
                return Err(invalid(format!(
                    "service {name} runs without a probe, so nothing records what it does: match \
                     its calls on the network stream instead"
                )));
            }
        }
        Ok(())
    }

    /// The headers and body to send, or why the request is refused.
    #[allow(clippy::type_complexity)]
    fn checked(&self, params: &HttpSendParams) -> EngineResult<(Vec<(String, String)>, Vec<u8>)> {
        if !self.services.contains(&params.service) {
            let mut error = Error::new(
                ErrorKind::NotFound,
                format!("the session's slice runs no service {:?}", params.service),
            );
            let choices = self.services.iter().map(|s| Choice {
                value: s.clone(),
                detail: None,
            });
            error.data.choices = Some(choices.collect());
            return Err(error);
        }
        let mut headers: Vec<(String, String)> =
            params.headers.clone().into_iter().flatten().collect();
        let named = |headers: &[(String, String)], wanted: &str| {
            let found = headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(wanted));
            found.map(|(_, value)| value.clone())
        };
        if let Some(name) = SPULS_HEADERS.iter().find(|n| named(&headers, n).is_some()) {
            return Err(invalid(format!("Spul sets {name} itself: leave it out")));
        }
        let body = match (&params.body, &params.text) {
            (Some(_), Some(_)) => {
                return Err(invalid("http.send takes at most one of body and text"))
            }
            (Some(json), None) => {
                match named(&headers, "content-type") {
                    None => headers.push(("content-type".into(), "application/json".into())),
                    Some(kind) if is_json(&kind) => {}
                    Some(kind) => {
                        return Err(invalid(format!(
                            "body is sent as JSON, but content-type is {kind}: send it as text"
                        )))
                    }
                }
                json.to_string().into_bytes()
            }
            (None, Some(text)) => text.clone().into_bytes(),
            (None, None) => Vec::new(),
        };
        // Before it is recorded, so a request never sent leaves no record.
        spul_world::services::check_request(&params.method, &params.path, &headers)
            .map_err(|e| invalid(e.to_string()))?;
        Ok((headers, body))
    }

    /// The result of a request: its answer, or `None` while it waits.
    fn sent(
        &self,
        answer: Option<Result<Answer, SendError>>,
        seq: u64,
        trace: &str,
    ) -> EngineResult<HttpSendResult> {
        let mut result = HttpSendResult {
            outcome: HttpOutcome::Pending,
            status: None,
            headers: None,
            body: None,
            text: None,
            failure: None,
            seq,
            bytes: 0,
            handles: Vec::new(),
        };
        let answer = match answer {
            None => return Ok(result),
            Some(Ok(answer)) => answer,
            Some(Err(SendError::Service(failure))) => {
                result.outcome = HttpOutcome::Failed;
                result.failure = Some(match failure {
                    Failure::Refused => HttpFailure::Refused,
                    Failure::Reset => HttpFailure::Reset,
                });
                return Ok(result);
            }
            Some(Err(SendError::BadRequest(why))) => return Err(invalid(why)),
            Some(Err(e)) => return Err(internal(e.to_string()).into()),
        };
        let mut headers: BTreeMap<String, String> = BTreeMap::new();
        for (name, value) in &answer.headers {
            let value = String::from_utf8_lossy(value.as_bytes());
            let joined = headers.entry(name.to_string());
            joined
                .and_modify(|all| {
                    *all += if name == "set-cookie" { "\n" } else { ", " };
                    *all += &value;
                })
                .or_insert_with(|| value.clone().into_owned());
        }
        result.outcome = HttpOutcome::Answered;
        result.status = Some(answer.status);
        let json = headers.get("content-type").is_some_and(|k| is_json(k));
        result.headers = Some(headers);
        if answer.body.is_empty() {
            return Ok(result);
        }
        if json {
            result.body = serde_json::from_slice(&answer.body).ok();
        }
        if result.body.is_none() {
            match String::from_utf8(answer.body.to_vec()) {
                Ok(text) => result.text = Some(text),
                Err(_) => {
                    // Its response's event names the blob that holds it.
                    let sent = self.scribe.sent.lock().expect("sent lock");
                    let event = sent.get(trace).and_then(|s| s.answered);
                    result.handles.extend(event.map(|seq| {
                        Handle::Events {
                            run: self.scribe.writer.run().to_owned(),
                            from: seq,
                            to: Some(seq),
                            streams: Some(vec![Stream::Network]),
                        }
                        .render()
                    }));
                }
            }
        }
        Ok(result)
    }

    /// The page's requests its services have yet to answer.
    pub(crate) fn asked_by_page(&self) -> Vec<OpenCall> {
        let mut calls = self.gate.open_calls();
        calls.retain(|c| c.from == BROWSER);
        calls
    }

    /// The cause of what the next request sent in leads to.
    pub(crate) fn next_send(&self) -> String {
        format!("send-{}", self.sends.load(Ordering::SeqCst) + 1)
    }

    /// The gate its calls pass through.
    pub(crate) fn gate(&self) -> Arc<ServiceGate> {
        self.gate.clone()
    }

    pub(crate) fn probe(&self) -> ProbeAccess {
        self.probe.clone()
    }

    /// The tape entries given to the services' calls so far, by tape and
    /// index: `None` when the session records its tape.
    pub(crate) fn tape_entries(&self) -> Option<Vec<(String, u64)>> {
        if self.recording.is_some() {
            return None;
        }
        let used = self.gate.from_tape().into_iter();
        let entry = |entry| (self.reliance.path().to_owned(), entry as u64);
        Some(used.map(entry).collect())
    }

    pub(crate) fn passed_through(&self) -> bool {
        self.scribe.passed_through.load(Ordering::SeqCst)
    }

    /// Waits for each service and worker whose probe is gone, or only for
    /// `service` itself, to have gone too: the probe's connection closes a
    /// moment before the process can be seen to have exited.
    async fn see_exits(&self, service: Option<&str>) {
        let going = || {
            let connected = self.hub.connected(&self.session);
            let gone = |member: &Member| {
                service.map_or(true, |only| *member == Member::start(only))
                    && self.probes.contains(member)
                    && !connected.contains(member)
            };
            let mut running = self.running.lock().expect("running lock");
            let mut gone = running.iter_mut().filter(|s| gone(&s.member));
            gone.any(|s| !s.has_gone())
        };
        let deadline = tokio::time::Instant::now() + EXIT_GRACE;
        while going() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// Ends the run's record of the slice: what its services do from now
    /// on, as they lose their callers and stop, is no part of it.
    pub(crate) async fn close(&self) {
        if self.scribe.closed.load(Ordering::SeqCst) {
            return;
        }
        self.see_exits(None).await;
        self.reports.drain();
        let mut exited = Vec::new();
        {
            let mut running = self.running.lock().expect("running lock");
            for mut service in std::mem::take(&mut *running) {
                match service.exited() {
                    Some(_) => exited.push(service),
                    None => running.push(service),
                }
            }
        }
        for gone in &mut exited {
            // Nothing but the service itself ends it while the run goes on.
            if let Some(why) = gone.why_exited("while the test ran").await {
                let body = json!({"level": "error", "text": why.to_string()});
                let origin = of(&gone.member.service);
                self.scribe.write(Stream::Log, None, &origin, body);
                self.scribe.verdict.fail();
            }
        }
        let unrecorded = self.reliance.fails() && !self.gate.unrecorded().is_empty();
        if unrecorded || !self.refused().is_empty() {
            self.scribe.verdict.fail();
        }
        self.scribe.closed.store(true, Ordering::SeqCst);
        for gone in exited {
            // What it started may still run.
            if let Err(e) = gone.stop().await {
                self.scribe.tool_error(&e.to_string());
            }
        }
    }

    /// Ends the slice: its probes, its services, then the calls between
    /// them, then its databases. Gives how its part of the run went.
    pub(crate) async fn stop(self) -> RunOutcome {
        self.close().await;
        let used = self.gate.from_tape();
        let unrecorded = !self.gate.unrecorded().is_empty();
        self.hub.close(&self.session);
        let running = self.running.into_inner().expect("running lock");
        let mut stopping = JoinSet::new();
        for service in running {
            stopping.spawn(service.stop());
        }
        while let Some(stopped) = stopping.join_next().await {
            if let Ok(Err(e)) = stopped {
                self.scribe.tool_error(&e.to_string());
            }
        }
        let mut sending = self.sending.into_inner().expect("sending lock");
        sending.shutdown().await;
        match Arc::try_unwrap(self.gate) {
            Ok(gate) => {
                let report = gate.stop().await;
                for e in &report.tool_errors {
                    self.scribe.tool_error(e);
                }
            }
            Err(_) => self
                .scribe
                .tool_error("a call was still using the services' gate when the session ended"),
        }
        for e in self.databases.stop().await {
            self.scribe.tool_error(&e.to_string());
        }
        for redis in self.redis {
            if let Err(e) = redis.stop().await {
                self.scribe.tool_error(&e.to_string());
            }
        }
        for what in self.reliance.among(&used, unrecorded, false).await {
            if let Err(e) = self.scribe.writer.declare_nondeterminism(&what) {
                self.scribe.lose(e.to_string());
            }
        }
        let lost = self.scribe.lost.lock().expect("lost lock").take();
        if let Some(why) = lost {
            self.scribe
                .tool_error(&format!("part of the run is missing: {why}"));
        }
        self.scribe.verdict.outcome()
    }

    /// Writes the test's tape, in record mode: once the test is done, before
    /// its services are told to stop. A session that did not get there, or
    /// that lacks an answer it needed, leaves the tape there is as it was.
    pub(crate) async fn keep_tape(&self) {
        let Some(recording) = &self.recording else {
            return;
        };
        self.close().await;
        let Some(recorded) = self.gate.take_recorded() else {
            return;
        };
        // Services that call nobody need no tape.
        let none = recorded.entries.is_empty() && recorded.incomplete.is_empty();
        if none && !recording.exists() {
            return;
        }
        for e in recording.write_whole(recorded) {
            self.scribe.tool_error(&e);
        }
    }

    /// Ends a browserless session's slice, and its run.
    async fn finish(self) -> EngineResult<()> {
        let writer = self.scribe.writer.clone();
        let outcome = self.stop().await;
        writer.finish(outcome).map_err(Into::into)
    }
}

/// A request sent in to a service.
struct Asked {
    /// The seq of its action's event.
    seq: u64,
    trace_id: String,
    answer: oneshot::Receiver<Result<Answer, SendError>>,
    /// Ticks when it is under way.
    opened: tokio::sync::watch::Receiver<u64>,
}

/// What a browserless session runs.
#[derive(Clone, Copy)]
enum Part<'a> {
    /// A slice, for a test, whose tape answers for the services it does
    /// not run.
    Slice(&'a str, Option<&'a str>),
    /// One service, with the rest answered from a tape, by its path.
    Service(&'a str, &'a Tape, &'a str),
}

/// The latest time `Date` can hold, in ms.
const MAX_WALL_MS: f64 = 8.64e15;

/// Whether a content type is JSON: `application/json` or any `+json`.
fn is_json(content_type: &str) -> bool {
    let kind = content_type.split(';').next().unwrap_or_default().trim();
    let kind = kind.to_ascii_lowercase();
    kind == "application/json" || kind.ends_with("+json")
}

/// The slices an engine has running, one to a browserless session.
pub(crate) struct Slices {
    root: PathBuf,
    /// See [`Driver::led`].
    led: BTreeMap<String, String>,
    /// How long each may take to settle.
    pub(crate) settle_within: Duration,
    tapes: Mode,
    live: Mutex<HashMap<String, Arc<Live>>>,
    /// The test whose world each run was in, for the forks of it: a fork's
    /// own run names no test.
    tests: Mutex<HashMap<String, String>>,
    shared: Shared,
    stopping: AtomicBool,
    /// Held while contracts are checked.
    pub(crate) checking: tokio::sync::Mutex<()>,
}

impl Slices {
    pub(crate) fn new(root: PathBuf, led: BTreeMap<String, String>, shared: Shared) -> Self {
        Slices {
            root,
            led,
            settle_within: SETTLE_CEILING,
            tapes: Mode::Replay,
            live: Mutex::new(HashMap::new()),
            tests: Mutex::new(HashMap::new()),
            shared,
            stopping: AtomicBool::new(false),
            checking: tokio::sync::Mutex::new(()),
        }
    }

    pub(crate) fn recording_tapes(self) -> Self {
        Slices {
            tapes: Mode::Record,
            ..self
        }
    }

    /// Starts the slice `world` names for the session's test, and its run. A
    /// forked session runs in the world of the run it was forked from.
    pub(crate) async fn start(
        &self,
        store: &Store,
        session: &Session,
        run: RunOptions,
        world: Option<World>,
    ) -> EngineResult<()> {
        let test = match &session.fork {
            Some(fork) => self
                .tests
                .lock()
                .expect("tests lock")
                .get(&fork.run)
                .cloned(),
            None => session.test.clone(),
        };
        let test = test.as_deref();
        let world = world::for_session(world.as_ref(), test);
        let admitted = world::admit(session, world, self.tapes)?;
        let world = admitted.world.clone().unwrap_or_default();
        world::check_recorded_from(&self.root, &world)?;
        let slice = world.slice.as_deref().ok_or_else(|| {
            invalid(
                "a browserless session runs its test's slice, and the test's world names none: \
                 set slice in [world] or in one of its overrides",
            )
        })?;
        if world.snapshot.is_some() {
            return Err(SNAPSHOTS.into());
        }
        if self.stopping.load(Ordering::SeqCst) {
            return Err(internal("the engine is shutting down: it starts no more sessions").into());
        }
        let part = Part::Slice(slice, test);
        let live = begin(
            (&self.root, &self.led, self.settle_within, &self.shared),
            store,
            session,
            run,
            part,
            &world,
            &admitted,
        )
        .await?;
        if let Some(test) = test {
            let mut tests = self.tests.lock().expect("tests lock");
            tests.insert(session.run.clone(), test.to_owned());
        }
        self.keep(session, live).await
    }

    /// Starts one service on its own, in `world`, with `tape`, by its path,
    /// answering what it asks of others.
    pub(crate) async fn start_alone(
        &self,
        store: &Store,
        session: &Session,
        run: RunOptions,
        service: &str,
        (tape, path): (&Tape, &str),
        world: Option<World>,
    ) -> EngineResult<()> {
        if world.as_ref().is_some_and(|w| w.snapshot.is_some()) {
            return Err(SNAPSHOTS.into());
        }
        // Nothing but the tape and the world's fixtures answers it.
        let world = world.map(|world| World {
            network: None,
            pass_through: None,
            ..world
        });
        let admitted = Admitted {
            clock: world::clock(world.as_ref())?,
            closed: Vec::new(),
            recording: false,
            open: false,
            world: Some(world.unwrap_or_default()),
        };
        if self.stopping.load(Ordering::SeqCst) {
            return Err(internal("the engine is shutting down: it starts no more services").into());
        }
        let world = admitted.world.clone().unwrap_or_default();
        let part = Part::Service(service, tape, path);
        let live = begin(
            (&self.root, &self.led, self.settle_within, &self.shared),
            store,
            session,
            run,
            part,
            &world,
            &admitted,
        )
        .await?;
        self.keep(session, live).await
    }

    /// The running slice of `session`.
    async fn keep(&self, session: &Session, live: Arc<Live>) -> EngineResult<()> {
        let late = {
            let mut all = self.live.lock().expect("slices lock");
            // Looked at again under the lock shutdown takes its slices
            // under: one it did not see is ended here.
            let late = self.stopping.load(Ordering::SeqCst);
            if !late {
                all.insert(session.id.clone(), live.clone());
            }
            late
        };
        if late {
            let why = "the engine shut down as the session started";
            live.scribe.tool_error(why);
            let _ = end(live).await;
            return Err(internal(why).into());
        }
        Ok(())
    }

    fn live_of(&self, session: &Session) -> EngineResult<Arc<Live>> {
        let live = self.live.lock().expect("slices lock");
        live.get(&session.id).cloned().ok_or_else(|| {
            internal(format!(
                "the engine has no slice for session {}",
                session.id
            ))
            .into()
        })
    }

    /// [`Live::exchange`], when nothing but the service can be why it
    /// answers as it does: a call of its own that its tape does not answer,
    /// or that Spul fails, is a tool error.
    pub(crate) async fn exchange(
        &self,
        session: &Session,
        params: HttpSendParams,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    ) -> EngineResult<Option<Result<Answer, SendError>>> {
        let live = self.live_of(session)?;
        let answer = live.exchange(params, headers, body, &self.stopping).await?;
        match live.gate.tool_errors().into_iter().next() {
            Some(why) => Err(internal(why).into()),
            None => Ok(answer),
        }
    }

    /// The first of the services' own calls that nothing answered, named
    /// `METHOD url`.
    pub(crate) fn refused(&self, session: &Session) -> EngineResult<Option<String>> {
        let refused = self.live_of(session)?.refused();
        Ok(refused.into_iter().next())
    }

    /// The services' own calls that the tape answered, after the first
    /// `seen`: each entry, and what the call asked.
    pub(crate) fn asked_of_tape(
        &self,
        session: &Session,
        seen: usize,
    ) -> EngineResult<Vec<(usize, TapeRequest)>> {
        Ok(self.live_of(session)?.gate.asked_of_tape(seen))
    }

    /// Fails the session's run, for what its caller found.
    pub(crate) fn failed(&self, session: &Session) {
        if let Ok(live) = self.live_of(session) {
            live.scribe.verdict.fail();
        }
    }

    /// Makes the session's run a tool error, for what its caller could not
    /// do.
    pub(crate) fn tool_error(&self, session: &Session, why: &str) {
        if let Ok(live) = self.live_of(session) {
            live.scribe.tool_error(why);
        }
    }

    pub(crate) fn probe(&self, session: &Session) -> Option<ProbeAccess> {
        self.live_of(session).ok().map(|live| live.probe())
    }

    pub(crate) fn passed_through(&self, session: &Session) -> bool {
        let live = self.live_of(session);
        live.is_ok_and(|l| l.passed_through())
    }

    /// [`Live::unrecorded`]; empty for a session with no slice of its own.
    pub(crate) fn unrecorded(&self, session: &Session) -> Vec<String> {
        let live = self.live_of(session);
        live.map(|l| l.unrecorded()).unwrap_or_default()
    }

    /// [`Live::tape_entries`]; empty for a session with no slice of its own.
    pub(crate) fn tape_entries(&self, session: &Session) -> Option<Vec<(String, u64)>> {
        match self.live_of(session) {
            Ok(live) => live.tape_entries(),
            Err(_) => Some(Vec::new()),
        }
    }

    pub(crate) async fn end(&self, session: &Session) -> EngineResult<()> {
        let live = self.live.lock().expect("slices lock").remove(&session.id);
        match live {
            Some(live) => {
                let live = alone(live).await?;
                live.keep_tape().await;
                live.finish().await
            }
            None => Ok(()),
        }
    }

    /// Ends every slice still running as a tool error, and starts no more.
    pub(crate) async fn shutdown(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        let running: Vec<_> = self.live.lock().expect("slices lock").drain().collect();
        for (_, live) in running {
            live.scribe
                .tool_error("the engine shut down before the session ended");
            let _ = end(live).await;
        }
        // It starts no more services, and finishes its run.
        drop(self.checking.lock().await);
    }

    pub(crate) async fn http_send(
        &self,
        session: &Session,
        params: HttpSendParams,
    ) -> EngineResult<HttpSendResult> {
        let live = self.live_of(session)?;
        let _turn = live.turn.lock().await;
        live.http_send(params).await
    }

    pub(crate) async fn assert_history(
        &self,
        store: &Store,
        session: &Session,
        params: AssertHistoryParams,
    ) -> EngineResult<AssertResult> {
        let live = self.live_of(session)?;
        let _turn = live.turn.lock().await;
        let mut result = live
            .records(&params)
            .and_then(|()| spul_act::assert_history(store, &session.run, &params));
        if let Ok(assert) = &mut result {
            live.with_refusals(assert);
        }
        if let Some(why) = live.unanswered() {
            // What the services did since says nothing about them.
            result = Err(internal(why).into());
        }
        live.scribe.verdict.note(&result, |r| r.outcome);
        result
    }

    pub(crate) async fn clock_advance(
        &self,
        session: &Session,
        params: ClockAdvanceParams,
    ) -> EngineResult<ClockAdvanceResult> {
        let live = self.live_of(session)?;
        let _turn = live.turn.lock().await;
        let result = live.clock_advance(&params).await;
        live.scribe.verdict.note(&result, |_| Outcome::Pass);
        result
    }

    pub(crate) async fn clock_now(&self, session: &Session) -> EngineResult<ClockState> {
        let live = self.live_of(session)?;
        let _turn = live.turn.lock().await;
        let result = live.clock_now().await;
        live.scribe.verdict.note(&result, |_| Outcome::Pass);
        result
    }
}

/// Waits for the call in flight, if any, and finishes the slice.
async fn end(live: Arc<Live>) -> EngineResult<()> {
    alone(live).await?.finish().await
}

/// The slice, once the call in flight, if any, has let go of it.
pub(crate) async fn alone(live: Arc<Live>) -> EngineResult<Live> {
    drop(live.turn.clone().lock_owned().await);
    let mut live = live;
    // That call gives up its turn just before the slice itself.
    for _ in 0..100 {
        match Arc::try_unwrap(live) {
            Ok(live) => return Ok(live),
            Err(shared) => live = shared,
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    Err(internal("the slice was still in use when its session ended").into())
}

/// What a session that runs a slice cannot do yet.
pub(crate) const SNAPSHOTS: ToolError =
    ToolError::NotImplemented("snapshots in a session that runs services");

/// Starts a browserless session's run, and its slice.
async fn begin(
    (root, led, settle_within, shared): (&Path, &BTreeMap<String, String>, Duration, &Shared),
    store: &Store,
    session: &Session,
    mut run: RunOptions,
    part: Part<'_>,
    world: &World,
    admitted: &Admitted,
) -> EngineResult<Arc<Live>> {
    let started_at = run.started_at.clone();
    // A fork is not a run of its test, so it records nothing for it.
    // An open world's requests are never taped.
    let open = world.network == Some(NetworkMode::Open);
    let recording = admitted.recording && session.fork.is_none() && !open;
    let recording = recording.then_some(&*started_at);
    let prepared = match part {
        Part::Slice(slice, test) => {
            Prepared::new((root, shared), slice, test, world, recording).await?
        }
        Part::Service(service, tape, path) => {
            Prepared::alone((root, shared), service, (tape, path), world).await?
        }
    };
    let (clock, start_body) = match &admitted.clock {
        SessionClock::Virtual(config) => {
            let position = Arc::new(Position::new(config.start_ms));
            run.clock = Some(Box::new(RunClock(position.clone())));
            let start = ClockBody::Start {
                mode: ClockMode::Virtual,
                wall: config.wall.clone(),
                seed: Some(config.seed),
            };
            (Some(position), start)
        }
        _ => {
            let start = ClockBody::Start {
                mode: ClockMode::Real,
                wall: started_at.clone(),
                seed: None,
            };
            (None, start)
        }
    };
    run.client = Some(SessionClient::None);
    // Just before the run's own clock starts, so the two agree.
    let started = Instant::now();
    let writer = Redacted::new(
        store.create_run(&session.run, run)?,
        Redactor::of(Some(world)),
    );
    let writer: Arc<dyn TimelineWriter> = Arc::new(writer);
    let live = async {
        writer.append(Stream::Clock, None, json!(start_body))?;
        if !admitted.closed.is_empty() {
            let note = world::closed_hosts(&admitted.closed, recording.is_some());
            writer.append(Stream::Log, None, note)?;
        }
        let behind = Behind {
            session: &session.id,
            writer: writer.clone(),
            causes: None,
            clock,
            open: admitted.world.is_none(),
            led,
            started,
            settle_within,
        };
        prepared.raise(behind).await
    };
    let live: EngineResult<Arc<Live>> = live.await;
    if let Err(e) = &live {
        // The caller never learns this run.
        let _ = writer.append(Stream::Log, None, json!({"tool_error": e.message}));
        let _ = writer.finish(RunOutcome::ToolError);
    }
    live
}

/// The dependency hash of the code of `slice`, which its answers are taped
/// with. It reads every source file, so off the async threads.
pub(crate) async fn code_of(root: &Path, slice: &str) -> EngineResult<String> {
    let (root, slice) = (root.to_path_buf(), slice.to_owned());
    let code = move || Driver::for_repo(root).slice_code(&slice);
    tokio::task::spawn_blocking(code)
        .await
        .unwrap_or_else(|e| Err(internal(format!("hashing the slice's code: {e}"))))
        .map_err(Into::into)
}

/// A slice ready to start: its tables read, its probes found and its
/// databases built, so that what is wrong with them is said before the
/// session has a run.
pub(crate) struct Prepared {
    /// Answers for other hosts.
    outside: Arc<Outside>,
    root: PathBuf,
    world: World,
    config: ServicesConfig,
    planned: Vec<Planned>,
    tape: Option<Tape>,
    tape_path: Option<String>,
    reliance: gate::Reliance,
    /// The tape to record, and the hash of the code it is recorded from.
    recording: Option<(gate::Recording, String)>,
    load: ProbeLoad,
    /// The servers of all databases but Redis's.
    databases: Servers,
    /// The Redis databases, by name, with the variable of each.
    redis: BTreeMap<String, (String, Redis)>,
}

/// The session a slice runs in.
pub(crate) struct Behind<'a> {
    pub(crate) session: &'a str,
    /// The session's run, which has started: it holds the clock's start.
    pub(crate) writer: Arc<dyn TimelineWriter>,
    /// What the traces of the page's requests come from.
    pub(crate) causes: Option<Causes>,
    /// `None` when time is real.
    pub(crate) clock: Option<Arc<Position>>,
    /// Whether nothing gates the session, for want of a `[world]`.
    pub(crate) open: bool,
    /// See [`Driver::led`].
    pub(crate) led: &'a BTreeMap<String, String>,
    pub(crate) started: Instant,
    /// How long it may take to settle.
    pub(crate) settle_within: Duration,
}

impl Prepared {
    /// `test` finds the tape that answers for the services the slice does
    /// not run. With `recording`, when the session started, it is the one
    /// to record instead.
    pub(crate) async fn new(
        (root, shared): (&Path, &Shared),
        slice: &str,
        test: Option<&str>,
        world: &World,
        recording: Option<&str>,
    ) -> EngineResult<Prepared> {
        let config = world::services(root)?;
        let planned = plan(&config, Some(slice), root)?;
        let recording = match recording {
            Some(started_at) => {
                let recording = gate::Recording::new(root, world, test, started_at)?;
                Some((recording, code_of(root, slice).await?))
            }
            None => None,
        };
        let (tape, tape_path) = match test {
            Some(test) if recording.is_none() => gate::replayed(root, world, test)?,
            _ => (None, None),
        };
        let path = tape_path.as_deref().unwrap_or_default();
        let reliance = gate::Reliance::on(root, world, tape.as_ref(), path);
        let tape = (tape, tape_path, reliance);
        Prepared::with((root, shared), world, config, planned, tape, recording).await
    }

    /// One service alone, with a tape that answers for the others.
    async fn alone(
        (root, shared): (&Path, &Shared),
        service: &str,
        (tape, path): (&Tape, &str),
        world: &World,
    ) -> EngineResult<Prepared> {
        let config = world::services(root)?;
        let mut planned = plan(&config, None, root)?;
        planned.retain(|p| p.name == service);
        let reliance = gate::Reliance::on_checked(Some(tape), path);
        let tape = (Some(tape.clone()), Some(path.to_owned()), reliance);
        Prepared::with((root, shared), world, config, planned, tape, None).await
    }

    async fn with(
        (root, shared): (&Path, &Shared),
        world: &World,
        config: ServicesConfig,
        planned: Vec<Planned>,
        (tape, tape_path, reliance): (Option<Tape>, Option<String>, gate::Reliance),
        recording: Option<(gate::Recording, String)>,
    ) -> EngineResult<Prepared> {
        let load = probes(root, &planned)?;
        let recipes = recipes(root, &config, &planned)?;
        let databases = shared.databases.servers(recipes);
        let (databases, redis) = tokio::try_join!(databases, redis(&config, &planned))?;
        Ok(Prepared {
            outside: shared.outside()?,
            root: root.to_path_buf(),
            world: world.clone(),
            config,
            planned,
            tape,
            tape_path,
            reliance,
            recording,
            load,
            databases,
            redis,
        })
    }

    /// Starts the services, and waits until they are ready and have
    /// settled. On an error nothing is left running.
    pub(crate) async fn raise(self, behind: Behind<'_>) -> EngineResult<Arc<Live>> {
        let Prepared {
            outside,
            root,
            world,
            config,
            planned,
            tape,
            tape_path,
            reliance,
            recording,
            load,
            databases,
            redis,
        } = self;
        let (recording, code) = recording.unzip();
        let Behind {
            session,
            writer,
            causes,
            clock,
            open,
            led,
            started,
            settle_within,
        } = behind;
        let seed = world.seed.unwrap_or(0);
        let mode = match clock {
            Some(_) => ClockMode::Virtual,
            None => ClockMode::Real,
        };
        let scribe = Arc::new(Scribe {
            writer,
            redactor: Redactor::of(Some(&world)),
            page: causes,
            sent: Mutex::new(HashMap::new()),
            passed_through: AtomicBool::new(false),
            ready: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            lost: Mutex::new(None),
            blocked: Mutex::new(Vec::new()),
            verdict: Verdict::default(),
        });
        let probed: BTreeSet<String> = planned
            .iter()
            .filter(|p| p.service.has_probe())
            .map(|p| p.name.clone())
            .collect();
        for name in planned
            .iter()
            .map(|p| &p.name)
            .filter(|n| !probed.contains(*n))
        {
            let what = format!("service:{name} has no probe");
            scribe.writer.declare_nondeterminism(&what)?;
        }

        let run = scribe.writer.run().to_owned();
        let receiver = otlp::Receiver::start().await?;
        let (open_run, spans) = receiver.open(&run);
        let (hub, events) = Hub::new(TokenKey::generate());
        let reports = Arc::new(Reports {
            spans: Mutex::new(spans),
            rx: Mutex::new(events),
            scribe: scribe.clone(),
        });
        let pump = Task(tokio::spawn(reports.clone().pump()));
        let (url, listener) = hub
            .listen(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .await
            .map_err(|e| internal(format!("the service hub: {e}")))?;
        let now_ms = match &clock {
            Some(clock) => clock.now(),
            None => 0.0,
        };
        let hub_clock = HubClock {
            clock: mode,
            now_ms,
            seed,
        };
        let with_probe = || planned.iter().filter(|p| p.service.has_probe());
        let probes = with_probe().flat_map(Planned::members).collect();
        let mut connecting: BTreeMap<String, _> = with_probe()
            .map(|p| {
                let admits = Admits {
                    periodic: p.service.periodic.clone().unwrap_or_default(),
                    workers: p.workers().len(),
                };
                (p.name.clone(), admits)
            })
            .collect();
        connecting.insert(RUNNER.into(), Admits::default());
        hub.open(session, hub_clock, connecting);
        let named = redis.iter();
        let named = named.map(|(name, (_, redis))| (redis.address(), name.clone()));
        hub.name_databases(session, named.collect());
        let probe = ProbeAccess {
            url: url.clone(),
            token: hub.key().sign(session, &Member::start(RUNNER)),
        };

        let mut gated = world.clone();
        if open {
            // Nothing gates a repository with no [world].
            gated.network = Some(NetworkMode::Open);
        }
        let declared = config.services.iter().flatten();
        let services = declared.map(|(name, service)| {
            let service = Service {
                port: service.port,
                in_slice: planned.iter().any(|p| p.name == *name),
            };
            (name.clone(), service)
        });
        let itself = Arc::new(OnceLock::new());
        let steps = Steps {
            session: session.to_owned(),
            hub: hub.clone(),
            reports: reports.clone(),
            live: itself.clone(),
        };
        let gate = ServiceGate::start(
            Options {
                world: gated,
                mode: match &recording {
                    Some(_) => Mode::Record,
                    None => Mode::Replay,
                },
                tape,
                tape_path,
                root,
                services: services.collect(),
                code,
                now_ms: clock.as_ref().map(|c| c.now()),
                outside: Some(outside),
            },
            Arc::new(steps),
        )
        .await?;

        // Before the services start, which may write to them as they do.
        let database_clock = match &clock {
            Some(clock) => {
                let mut databases = databases.clock();
                databases.set(clock.now()).await?;
                databases.rest();
                Some(databases)
            }
            None => {
                databases.time_is_real().await?;
                None
            }
        };
        let environment = Environment {
            databases: {
                let redis = redis.iter().map(|(name, (variable, redis))| {
                    (name.clone(), [(variable.clone(), redis.url())].into())
                });
                databases.urls().into_iter().chain(redis).collect()
            },
            inherited: spul_service::INHERITED
                .iter()
                .filter_map(|name| {
                    let led = led.get(*name).cloned();
                    Some((
                        (*name).to_owned(),
                        led.or_else(|| std::env::var(name).ok())?,
                    ))
                })
                .collect(),
            ..Environment::default()
        };
        let load = ProbeLoad { url, ..load };
        let environment = environment.with_probe(load, hub.key().clone(), session);
        let mut starting = JoinSet::new();
        for (order, planned) in planned.iter().cloned().enumerate() {
            let callees = config.services.iter().flatten().map(|(name, _)| name);
            let environment = Environment {
                outside: gate.outside(&planned.name)?.unwrap_or_default(),
                service_urls: callees
                    .filter_map(|to| Some((to.clone(), gate.url(&planned.name, to)?)))
                    .collect(),
                ..environment.clone()
            };
            let with_shared = |own: BTreeMap<String, String>| {
                let mut vars = led.clone();
                vars.retain(|name, _| !spul_service::is_withheld(name));
                vars.extend(own);
                vars.extend(receiver.variables(&run, &planned.name));
                vars
            };
            let vars = with_shared(environment.for_service(&planned)?);
            let workers = 0..planned.workers().len();
            let workers = workers.map(|n| environment.for_worker(&planned, n).map(with_shared));
            let workers = workers.collect::<ToolResult<Vec<_>>>()?;
            starting.spawn(async move {
                let service = start(&planned, &vars, READY_TIMEOUT).await;
                (order, service, planned, workers)
            });
        }
        let mut ready = Vec::new();
        let mut failed = None;
        let mut holding = Holding::default();
        let mut calls = gate.changes();
        loop {
            calls.borrow_and_update();
            holding.look(&gate).await;
            let started = tokio::select! {
                started = starting.join_next() => started,
                Ok(()) = calls.changed() => continue,
            };
            let Some(started) = started else { break };
            let started = started.map_err(|e| internal(format!("starting a service: {e}")));
            let (order, service, planned, workers) = started?;
            match service {
                Ok(service) => ready.push((order, service, planned, workers)),
                Err(e) => failed = failed.or_else(|| Some(holding.explain(e))),
            }
        }
        ready.sort_by_key(|(order, ..)| *order);
        let mut running = Vec::new();
        for (_, service, planned, workers) in ready {
            running.push(service);
            // Only now, with every service ready: a worker may ask any of
            // them as soon as it runs.
            for (worker, vars) in workers.iter().enumerate() {
                if failed.is_some() {
                    break;
                }
                match start_worker(&planned, worker, vars) {
                    Ok(worker) => running.push(worker),
                    Err(e) => failed = Some(e),
                }
            }
        }
        let live = Live {
            session: session.to_owned(),
            scribe,
            reports,
            _pump: pump,
            hub,
            _listener: listener,
            _receiver: (receiver, open_run),
            probe,
            gate: Arc::new(gate),
            running: Mutex::new(running),
            services: planned.iter().map(|p| p.name.clone()).collect(),
            probed,
            probes,
            databases,
            redis: redis.into_values().map(|(_, redis)| redis).collect(),
            database_clock: tokio::sync::Mutex::new(database_clock),
            clock,
            seed,
            started,
            settle_within,
            sending: Mutex::new(JoinSet::new()),
            sends: AtomicU64::new(0),
            told: verdict::Told::default(),
            turn: Arc::new(tokio::sync::Mutex::new(())),
            idle_timers: Mutex::new(BTreeMap::new()),
            idle_calls: Mutex::default(),
            still_at: Mutex::new(None),
            stood: Mutex::default(),
            recording,
            reliance,
        };
        let ready = match failed {
            Some(e) => Err(e.into()),
            None => live.ready().await,
        };
        match ready {
            Ok(()) => {
                let live = Arc::new(live);
                let _ = itself.set(Arc::downgrade(&live));
                Ok(live)
            }
            Err(e) => {
                live.stop().await;
                Err(e)
            }
        }
    }
}

impl Live {
    /// Waits until every probe is connected and the services have settled
    /// from starting: from here on, what they do is the test's.
    async fn ready(&self) -> EngineResult<()> {
        let began = Instant::now();
        // Those whose probe has connected, if only for a while: one that
        // runs `exec` connects again.
        let mut seen = BTreeSet::new();
        loop {
            self.all_in(began, &mut seen).await?;
            self.settle().await?;
            self.see_exits(None).await;
            self.all_run().await?;
            if self.missing().is_empty() {
                break;
            }
        }
        self.scribe.ready.store(true, Ordering::SeqCst);
        self.gate.begin_faults();
        Ok(())
    }
}

impl Live {
    /// The services and workers whose probe is not connected, though each
    /// loads one, services first.
    fn missing(&self) -> Vec<&Member> {
        let connected = self.hub.connected(&self.session);
        let missing = self.probes.iter().filter(|m| !connected.contains(m));
        let mut missing: Vec<_> = missing.collect();
        missing.sort_by_key(|member| member.worker);
        missing
    }

    /// Waits until every probe is connected, or one has had its time.
    async fn all_in(&self, began: Instant, seen: &mut BTreeSet<Member>) -> EngineResult<()> {
        let mut changes = self.hub.changes();
        loop {
            changes.borrow_and_update();
            seen.extend(self.hub.connected(&self.session));
            self.all_run().await?;
            let missing = self.missing();
            if missing.is_empty() {
                return Ok(());
            }
            for member in missing {
                let new = !seen.contains(member);
                let (grace, state) = match member.worker {
                    Some(_) => (WORKER_GRACE, "started"),
                    None if new => (PROBE_GRACE, "is ready"),
                    None => (WORKER_GRACE, "is ready"),
                };
                if began.elapsed() > grace {
                    let what = match new {
                        true => "its probe never connected",
                        false => "its probe did not connect again",
                    };
                    return Err(internal(format!(
                        "{member} {state} but {what}: run the service without one (probe = \
                         false in [services.{}]), or see its output:\n{}",
                        member.service,
                        self.output(member)
                    ))
                    .into());
                }
            }
            let _ = tokio::time::timeout(RUNS_EVERY, changes.changed()).await;
        }
    }

    /// What one of them has written, or that it wrote nothing.
    fn output(&self, member: &Member) -> String {
        let running = self.running.lock().expect("running lock");
        let its = running.iter().find(|r| r.member == *member);
        let lines = its.map(Running::output).unwrap_or_default();
        match lines.is_empty() {
            true => "(no output)".to_owned(),
            false => lines.join("\n"),
        }
    }

    /// Fails if a service or a worker has exited, with what it wrote.
    async fn all_run(&self) -> EngineResult<()> {
        let exited = {
            let mut running = self.running.lock().expect("running lock");
            let exited = running.iter_mut().position(|r| r.exited().is_some());
            exited.map(|at| running.remove(at))
        };
        let Some(mut gone) = exited else {
            return Ok(());
        };
        let why = gone.why_exited("as the session started").await;
        // Whatever it started may still run.
        let _ = gone.stop().await;
        why.map_or(Ok(()), |why| Err(why.into()))
    }
}

/// The answers that faults hold while a slice's services start.
#[derive(Default)]
struct Holding(BTreeSet<String>);

impl Holding {
    /// Lets the answers of a `reorder` with a full window go, and notes what
    /// is held still. Of a call that its service gave up on, it keeps the
    /// note: that is why the service did not start.
    async fn look(&mut self, gate: &ServiceGate) {
        while !gate.reorder_short() && gate.release_reordered() {
            self.0.clear();
            // Whoever asked has it before the next one goes.
            tokio::time::sleep(STILL).await;
        }
        let calls = gate.open_calls().into_iter();
        let held = calls.filter(|c| c.held.is_some());
        self.0
            .extend(held.map(|c| format!("{} {}", c.method, c.url)));
    }

    /// Says so of a service that did not start.
    fn explain(&self, error: ToolError) -> ToolError {
        if self.0.is_empty() {
            return error;
        }
        let held: Vec<_> = self.0.iter().map(String::as_str).collect();
        let why = format!(
            "{error}\na fault holds the answer to {}, which waits for the clock or for more \
             answers, and the clock stands still while the services start",
            held.join(", ")
        );
        match error.code() {
            Some(code) => ToolError::known(code, why),
            None => ToolError::Internal(why),
        }
    }
}

/// The databases the slice's services use, each once.
fn names(planned: &[Planned]) -> impl Iterator<Item = &String> {
    let names: BTreeSet<&String> = planned.iter().flat_map(|p| p.service.databases()).collect();
    names.into_iter()
}

/// A server for each Redis database among them, with its variable.
async fn redis(
    config: &ServicesConfig,
    planned: &[Planned],
) -> ToolResult<BTreeMap<String, (String, Redis)>> {
    let declared = config.databases.iter().flatten();
    let used: BTreeSet<&String> = names(planned).collect();
    let used =
        declared.filter(|(name, d)| d.engine == DatabaseEngine::Redis && used.contains(name));
    let mut starting = JoinSet::new();
    for (name, database) in used {
        let (name, variable) = (name.clone(), database.url_variable().to_owned());
        starting.spawn(async move { (Redis::start(&name).await, name, variable) });
    }
    let mut started = BTreeMap::new();
    while let Some(server) = starting.join_next().await {
        let server = server.map_err(|e| ToolError::Internal(format!("starting Redis: {e}")))?;
        let (redis, name, variable) = server;
        started.insert(name, (variable, redis?));
    }
    Ok(started)
}

/// How each database among them is built, but Redis's, which start empty.
fn recipes(
    root: &Path,
    config: &ServicesConfig,
    planned: &[Planned],
) -> ToolResult<BTreeMap<String, Recipe>> {
    // `plan` has checked that each is declared.
    let declared = names(planned)
        .filter_map(|name| Some((name, config.databases.as_ref().and_then(|d| d.get(name))?)));
    declared
        .filter(|(_, database)| database.engine != DatabaseEngine::Redis)
        .map(|(name, database)| Ok((name.clone(), Recipe::new(name, database, root)?)))
        .collect()
}

/// Where the probes the slice loads are: the paths `SPUL_PROBE_NODE`,
/// `SPUL_PROBE_PYTHON` and `SPUL_PROBE_RUBY` give, or else where Spul's own
/// files are (see [`crate::home`]). One that is needed and not there is a tool
/// error that says so.
fn probes(root: &Path, planned: &[Planned]) -> ToolResult<ProbeLoad> {
    use spul_protocol::services::Runtime;
    let homes = crate::home::homes(root);
    let find = |runtime: Runtime, var: &str, paths: &[&str], what: &str| {
        let needed = planned
            .iter()
            .find(|p| p.service.runtime == runtime && p.service.has_probe());
        if let Some(given) = std::env::var_os(var).filter(|v| !v.is_empty()) {
            // From `spul.toml`, wherever each service runs.
            let given = root.join(given);
            return match needed {
                Some(service) if !given.exists() => Err(ToolError::known(
                    ErrorCode::NoProbe,
                    format!(
                        "service {} needs the {what}, and {var} names {}, which does not exist",
                        service.name,
                        given.display()
                    ),
                )),
                _ => Ok(given),
            };
        }
        let found = homes
            .iter()
            .flat_map(|dir| paths.iter().map(|p| dir.join(p)))
            .find(|p| p.exists());
        match (found, needed) {
            (Some(path), _) => Ok(path.canonicalize().unwrap_or(path)),
            (None, None) => Ok(PathBuf::new()),
            (None, Some(service)) => Err(ToolError::known(
                ErrorCode::NoProbe,
                format!(
                    "service {} needs the {what}, which is not here: set {var} to it",
                    service.name
                ),
            )),
        }
    };
    Ok(ProbeLoad {
        url: String::new(),
        node: find(
            Runtime::Node,
            "SPUL_PROBE_NODE",
            &[
                "node_modules/@spul/probe-node/dist/probe.js",
                "probe/node/dist/probe.js",
            ],
            "Node.js probe (its built dist/probe.js)",
        )?,
        python: find(
            Runtime::Python,
            "SPUL_PROBE_PYTHON",
            &["probe/python/src"],
            "Python probe (the directory that holds spul_probe)",
        )?,
        ruby: find(
            Runtime::Ruby,
            "SPUL_PROBE_RUBY",
            &["probe/ruby/lib"],
            "Ruby probe (the directory that holds spul_probe.rb)",
        )?,
    })
}
