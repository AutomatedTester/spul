//! The gated network on a real browser, over WebDriver BiDi.
//!
//! An [`Interceptor`] adds a `network.addIntercept` at `beforeRequestSent`
//! for the whole session (pages, workers and service workers alike) and
//! answers each blocked request as its test's [`Gate`] decides:
//!
//! | Decision | BiDi command |
//! | --- | --- |
//! | fixture, tape entry | `network.provideResponse` with the canned response |
//! | pass-through, record | `network.continueRequest` |
//! | refused, or a tool error | `network.failRequest` |
//!
//! In record mode a `network.addDataCollector` keeps request and response
//! bodies, and
//! each recorded exchange is written once its `network.responseCompleted`
//! arrives. In replay one keeps the bodies of requests, for the gate to compare
//! with the taped ones. An open world (`network = "open"`) intercepts nothing.
//!
//! In replay the responses the gate gives itself (fixtures, tapes) are
//! held and released one at a time in request order, and none while
//! [`Interceptor::hold_responses`] is on (spec/world.md, "Holding
//! responses").
//!
//! In front of a slice ([`Interceptor::before`]), a request to one of its
//! services goes to the service, body and cookies included, and the page is
//! given its answer in the same order.
//!
//! The interceptor reports what answered each request ([`Handled`]) and
//! the tape it recorded ([`Report`]); writing them to the timeline and to
//! disk is the engine's job.

use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex},
};

use base64::Engine as _;
use futures_util::FutureExt as _;
use hyper::{
    body::Bytes,
    header::{HeaderMap, HeaderName, HeaderValue as HttpValue},
    Response,
};
use serde_json::{json, Value};
use spul_browser::{
    bidi::{is_browser_favicon, BidiClient, BidiError, BidiEvent, Correct},
    browser::Browser,
    counts,
};
use spul_protocol::{
    protocol::ProbeCommand,
    timeline::{AnsweredBy, FaultRef},
    tool::{ToolError, ToolResult},
    world::{
        BodyEncoding, Fixture, HeaderValue, NetworkMode, Tape, TapeEntry, TapeHeaders, TapeRequest,
        TapeResponse, World,
    },
};
use tokio::{
    sync::{mpsc, oneshot, Notify},
    task::{JoinHandle, JoinSet},
};

use crate::{
    catcher::{
        self, leads_to, next_method, redirects, Catcher, Caught, Delivered, Hop, Missed, Reply,
        Told,
    },
    faults::Applied,
    gate::{Decision, Gate, Mode},
    paused::{Paused, PAUSED},
    redact::Redactor,
    services::{self, Answer, PageRequest, SendError, ServiceGate, BROWSER},
    tape,
};

/// Response headers a tape leaves out: record mode tapes the decoded body,
/// so the wire's encoding and length no longer describe it, and the rest
/// belong to one connection.
const UNTAPED_HEADERS: [&str; 6] = [
    "content-encoding",
    "content-length",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "upgrade",
];

/// The largest response body record mode keeps, in bytes.
pub const MAX_RECORDED_BODY: u64 = 16 * 1024 * 1024;

/// How long the browser has to say that it refuses the page an answer it did
/// not hold the request of. It takes a few milliseconds.
const REFUSAL_GRACE: std::time::Duration = std::time::Duration::from_millis(250);

/// How long [`Interceptor::stop`] waits for redirect hops still due.
/// Chrome can follow a redirect without announcing the next hop, and the
/// page can read that hop's response before the browser sends
/// `network.responseCompleted` for it, so a test that stops right after a
/// fetch would otherwise lose the hop from its tape. A redirect the page
/// asked not to follow (`redirect: "manual"`) costs this wait once.
const STRAGGLER_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

/// How long stop waits, after the last network event, for requests that
/// are still waiting for their response. The browser can tell the page a
/// response is done before it sends `network.responseCompleted`; a
/// request still open after this quiet spell (a stream, a long poll) is
/// reported incomplete. Such requests are waited for no longer than
/// [`RESPONSE_GRACE`] in all, even on a page whose other traffic never
/// goes quiet.
const RESPONSE_QUIET: std::time::Duration = std::time::Duration::from_millis(500);
const RESPONSE_GRACE: std::time::Duration = std::time::Duration::from_secs(1);

/// How long the browser has to hand over the body of a request it holds.
const REQUEST_BODY_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
/// How long after the answer to a command the one to another that went out
/// just before it may come.
const BESIDE_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// How long stop asks for the body of a response the page never read.
const UNREAD_BODY_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

/// Asks a document whether it has taken an answer (`answer.taken` in
/// `spec/probe.md`). One with no probe has nothing to say.
const TAKEN: &str = "(command) => \
    globalThis.__spulProbe?.handlers?.['answer.taken']?.(JSON.parse(command)) ?? null";

/// Anything that owns a BiDi connection the interceptor can use.
pub trait HasBidi: Send + Sync + 'static {
    fn bidi(&self) -> &BidiClient;
}

impl HasBidi for Browser {
    fn bidi(&self) -> &BidiClient {
        Browser::bidi(self)
    }
}

impl HasBidi for BidiClient {
    fn bidi(&self) -> &BidiClient {
        self
    }
}

/// What one test's gated network needs.
#[derive(Debug, Clone)]
pub struct Options {
    /// The test's world, after overrides (see [`crate::overrides::for_test`]).
    pub world: World,
    pub mode: Mode,
    /// In replay, the test's tape, if it has one.
    pub tape: Option<Tape>,
    /// The tape's path from the repository root, as events name it.
    pub tape_path: Option<String>,
    /// The directory of `spul.toml`, which fixture `file`s are relative to.
    pub root: PathBuf,
    /// The top-level browsing contexts to gate; `None` gates the whole
    /// session, workers included.
    pub contexts: Option<Vec<String>>,
}

/// How one request was answered.
#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    /// Answered. `None` when a service of the slice answers it, and in
    /// record mode, where the real network answered a request that goes on
    /// the tape.
    Answered(Option<AnsweredBy>),
    /// Nothing declared answers it: the test fails with its name.
    Refused,
    /// The browser's own request for a page's icon, which nothing declared
    /// answers: answered 404, never taped and never refused.
    BrowserFavicon,
    /// The world could not decide (such as a fixture tie, or a fixture file
    /// that cannot be read): a tool error, never a pass or a fail.
    ToolError(String),
}

/// One request the interceptor saw, in the order they arrived.
#[derive(Debug, Clone, PartialEq)]
pub struct Handled {
    /// The BiDi request id, the same on each of its redirects.
    pub request: String,
    pub redirect_count: u64,
    pub method: String,
    pub url: String,
    pub verdict: Verdict,
    /// True when it matched a declared poll.
    pub periodic: bool,
    /// How it differs from the taped request whose answer it was given.
    pub differs: Option<String>,
    /// Whether a tape answered it though its body could not be read, so the
    /// two were not compared.
    pub unread: bool,
    /// What it sent, empty for nothing: `None` while that is not known, or
    /// when the browser would not say. No run may keep it: see `kept`.
    pub body: Option<Bytes>,
    /// The same as a run keeps it, without passwords and what the world
    /// redacts.
    pub kept: Option<Bytes>,
    /// The faults it met.
    pub faults: Vec<FaultRef>,
}

impl Handled {
    /// The request and how it differs from the taped one, if it does.
    fn unrecorded(&self) -> Option<String> {
        let how = self.differs.as_ref()?;
        Some(format!("{} {} ({how})", self.method, self.url))
    }
}

/// What the interceptor did, once stopped.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    pub handled: Vec<Handled>,
    /// In record mode, the exchanges in the order their requests were sent.
    pub recorded: Vec<TapeEntry>,
    /// In record mode, requests sent to the real network whose response
    /// never completed (such as an open event stream), by method and URL.
    pub incomplete: Vec<(String, String)>,
    /// In record mode, why each request to be taped failed, in the browser's
    /// words (`net::ERR_CONNECTION_REFUSED`), empty where it gave none, in
    /// the order they did.
    pub failed: Vec<String>,
    /// Spul's own failures while gating: a request the world could not
    /// decide, a command the browser rejected, a lost connection. Any one
    /// makes the test a tool error, never a pass or a fail.
    pub tool_errors: Vec<String>,
}

#[derive(Debug, Default)]
struct State {
    handled: Vec<Handled>,
    /// Why each request to be taped failed, in the browser's words.
    untaped: Vec<String>,
    /// The app's origin, from the session's first `app.open`: tapes write
    /// it as `{app}`.
    app_origin: Option<String>,
    /// Names the trace of each request that goes to the network.
    tracer: Option<Tracer>,
    /// The requests, by id and redirect count, whose bodies are being read to
    /// decide what answers them.
    reading: HashSet<(String, u64)>,
    /// The requests, by id and redirect count, that the task has heard fail.
    /// It hears of a request before its error, so each of these has its
    /// verdict if the gate held it. `None` until the task starts: an open
    /// world has none.
    failed: Option<HashSet<(String, u64)>>,
    /// Told each time one is added to those, and once the task ends.
    decided: Option<Decided>,
    /// Fixtures added while gating, for the task to hand its gate before
    /// it decides the next request.
    added: Vec<(String, Fixture)>,
    /// Whether the app has no network: see [`Interceptor::set_offline`].
    offline: bool,
    /// Record mode: one slot per request sent, filled when it completes.
    slots: Vec<Option<TapeEntry>>,
    /// In front of services, each slot's place on their recording.
    places: Vec<u64>,
    waiting: HashMap<(String, u64), (usize, TapeRequest)>,
    /// Redirect hops due next, by request and redirect count: each is
    /// settled once the browser announces the hop, sends its response, or
    /// the request fails.
    next_hops: HashMap<(String, u64), Option<String>>,
    /// Record mode: the response of each waiting request whose headers
    /// have arrived (`network.responseStarted`).
    started: HashMap<(String, u64), Value>,
    /// Whether release of held responses is paused (an action's input is
    /// being dispatched).
    holding: bool,
    /// Whether every held response is to go now, in no particular order:
    /// the gate is stopping.
    flushing: bool,
    /// How many responses are held, waiting their turn.
    held: usize,
    /// How many of those are still at their services.
    pending: usize,
    /// The requests of the others, each `METHOD url`.
    ready: Vec<String>,
    /// Asks the task to let the others go ahead of those.
    let_by: bool,
    /// Whether the task is telling the browser a released response.
    sending: bool,
    /// Whether a released response is still on its way to the page.
    delivering: bool,
    /// Whether the task has ended (stopped, lost its connection or
    /// panicked): nothing is sent or delivered any more.
    ended: bool,
    tool_errors: Vec<String>,
    /// Those of them that name a request the gate never held, though it
    /// reached the network: see [`Interceptor::escaped`].
    escaped: Vec<String>,
    /// Those of them that say why Spul kept an answer from a page: see
    /// [`Interceptor::unanswered`].
    unanswered: Vec<String>,
    /// Whether a catcher sees the requests the browser does not hold.
    catching: bool,
    /// Those of them that it stopped, each `METHOD url`: nothing said what
    /// led to them.
    stopped: HashSet<String>,
    /// The requests the browser never held, caught and answered all the same,
    /// each `METHOD url`.
    caught: Vec<String>,
}

impl State {
    /// A page did not get what the world answers, which `error` says.
    fn unanswered(&mut self, error: String) {
        self.unanswered.push(error.clone());
        self.tool_errors.push(error);
    }

    /// `hop`, a request's `METHOD url`, reached the network and not the gate.
    fn escaped(&mut self, hop: &str) {
        let error = escape(hop);
        self.escaped.push(error.clone());
        self.tool_errors.push(error);
    }

    /// The browser says that a redirect led it to `hop`, and the gate never
    /// held it.
    fn hidden(&mut self, hop: &str) {
        if let Some(error) = self.of_hidden(hop) {
            self.escaped.push(error.clone());
            self.tool_errors.push(error);
        }
    }

    /// What is wrong about such a request, if anything. A catcher sees each
    /// that the browser sends, so one it has not seen went nowhere.
    fn of_hidden(&self, hop: &str) -> Option<String> {
        let url = hop.split_once(' ').map_or(hop, |(_, url)| url);
        if !self.catching || !catcher::is_catchable(url) {
            return Some(escape(hop));
        }
        let stopped = self.stopped.contains(hop);
        stopped.then(|| format!("{hop} did not pass the gate, so Spul stopped it (a browser gap)"))
    }

    /// The gate cannot answer `hop`, a request's `METHOD url`, and nor can
    /// anything else.
    fn lost(&mut self, hop: &str) {
        let error = format!(
            "{hop} waits for an answer the browser does not take, after a redirect it did not \
             report (a browser gap)"
        );
        self.escaped.push(error.clone());
        self.tool_errors.push(error);
    }
}

fn escape(hop: &str) -> String {
    format!("{hop} reached the network without passing the gate (a browser gap)")
}

/// What the gate decided for each request, for a recorder that writes the
/// browser's network events: see [`Interceptor::verdicts`].
#[derive(Clone)]
pub struct Verdicts(Arc<Mutex<State>>);

/// The `traceparent` for a request, by its id: see
/// [`Interceptor::trace_requests`].
#[derive(Clone)]
struct Tracer(Arc<TraceOf>);

/// See [`Interceptor::on_decided`].
#[derive(Clone)]
struct Decided(Arc<dyn Fn() + Send + Sync>);

impl std::fmt::Debug for Decided {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Decided")
    }
}

type TraceOf = dyn Fn(&str) -> Option<String> + Send + Sync;

impl std::fmt::Debug for Tracer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Tracer")
    }
}

impl Verdicts {
    /// The gate's decision for a request, by its id and redirect count.
    /// A decision is in place before the browser is told it, so once the
    /// browser sends a response for a request it holds, its verdict is here.
    /// So it is for an error, unless the page gave up on the request: see
    /// [`Verdicts::deciding`]. `None` for a request the gate never held.
    pub fn of(&self, request: &str, redirect_count: u64) -> Option<Handled> {
        lock(&self.0)
            .handled
            .iter()
            .rev()
            .find(|h| h.request == request && h.redirect_count == redirect_count)
            .cloned()
    }

    /// What each request so far sent, by its id and redirect count, empty for
    /// nothing: those the gate does not know it of are left out. The gate has
    /// it before the page is answered, and the run only once the browser has
    /// said that it was, and without passwords and what the world redacts.
    pub fn sent(&self) -> HashMap<(String, u64), Bytes> {
        let state = lock(&self.0);
        let sent = state.handled.iter().filter_map(|h| {
            let body = h.body.clone()?;
            has_request_body(&h.method).then(|| ((h.request.clone(), h.redirect_count), body))
        });
        sent.collect()
    }

    /// Whether a request whose error the browser has sent may still get a
    /// verdict. The page can give up on a request while the gate reads its
    /// body, or before the gate has taken it up at all, so its error can come
    /// first: see [`Interceptor::on_decided`].
    pub fn deciding(&self, request: &str, redirect_count: u64) -> bool {
        if self.of(request, redirect_count).is_some() {
            return false;
        }
        let key = (request.to_owned(), redirect_count);
        let state = lock(&self.0);
        !state.ended && state.failed.as_ref().is_some_and(|f| !f.contains(&key))
    }

    /// The requests so far that differ from the taped ones whose answers they
    /// were given, each `METHOD url (how)`.
    pub fn unrecorded(&self) -> Vec<String> {
        let state = lock(&self.0);
        state
            .handled
            .iter()
            .filter_map(Handled::unrecorded)
            .collect()
    }

    /// Whether a tape answered a request so far whose body could not be read.
    pub fn unread(&self) -> bool {
        lock(&self.0).handled.iter().any(|h| h.unread)
    }
}

/// Holds and resumes one gate's responses (spec/world.md, "Holding
/// responses"); from [`Interceptor::holder`].
#[derive(Clone)]
pub struct Holder {
    state: Arc<Mutex<State>>,
    progress: Arc<Notify>,
    resume: Arc<Notify>,
}

impl Holder {
    /// Holds, or resumes releasing, the responses the gate gives.
    /// While held, no response is released; on resuming they go one at a
    /// time in request order. Only replay holds: responses from the real
    /// network are never held.
    ///
    /// Holding returns once nothing is on its way to the page: no response
    /// is being sent, and the last one released has been delivered (or
    /// [`RESPONSE_GRACE`] has passed).
    pub async fn hold_responses(&self, hold: bool) {
        if !hold {
            self.resume_responses();
            return;
        }
        lock(&self.state).holding = true;
        self.delivered().await;
    }

    /// Returns once nothing is on its way to the page, as
    /// [`Holder::hold_responses`] does. The page can have read an answer
    /// before the browser says that it arrived.
    pub async fn delivered(&self) {
        let deadline = tokio::time::Instant::now() + RESPONSE_GRACE;
        loop {
            let progress = self.progress.notified();
            tokio::pin!(progress);
            progress.as_mut().enable();
            {
                let state = lock(&self.state);
                if state.flushing || state.ended || (!state.sending && !state.delivering) {
                    return;
                }
            }
            if tokio::time::timeout_at(deadline, progress).await.is_err() {
                return;
            }
        }
    }

    /// Lets the responses the gate has go ahead of those it still waits
    /// for: call it when the services those are at wait for the clock.
    /// Returns once each has been delivered (or [`RESPONSE_GRACE`] has
    /// passed).
    pub async fn let_by(&self) {
        lock(&self.state).let_by = true;
        self.resume.notify_one();
        let deadline = tokio::time::Instant::now() + RESPONSE_GRACE;
        loop {
            let progress = self.progress.notified();
            tokio::pin!(progress);
            progress.as_mut().enable();
            {
                let state = lock(&self.state);
                let ready = state.held > state.pending;
                let going = state.let_by || ready || state.sending || state.delivering;
                if state.ended || !going {
                    return;
                }
            }
            if tokio::time::timeout_at(deadline, progress).await.is_err() {
                return;
            }
        }
    }

    /// The requests whose answers the gate has and holds, each
    /// `METHOD url`: their turn has not come.
    pub fn ready(&self) -> Vec<String> {
        lock(&self.state).ready.clone()
    }

    /// Notified each time the gate has done something, such as take in an
    /// answer.
    pub fn progress(&self) -> &Notify {
        &self.progress
    }

    /// Resumes releasing held responses: `hold_responses(false)`, callable
    /// where nothing can be awaited (a drop guard, say).
    pub fn resume_responses(&self) {
        lock(&self.state).holding = false;
        self.resume.notify_one();
    }
}

/// Waits, up to [`RESPONSE_GRACE`], until the services have answered what the
/// page asked them. Gives what one of them never got to hear, which no tape
/// would otherwise miss.
async fn answered(services: &ServiceGate) -> Vec<String> {
    let mut changes = services.changes();
    let of_page = || {
        let calls = services.open_calls().into_iter();
        calls.filter(|c| c.from == BROWSER && !c.periodic)
    };
    let all = async { while of_page().next().is_some() && changes.changed().await.is_ok() {} };
    let _ = tokio::time::timeout(RESPONSE_GRACE, all).await;
    let unheard = of_page().filter(|c| c.queued && !c.given_up);
    unheard
        .map(|c| {
            format!(
                "{} {} was still waiting its turn when the session ended, so it is not on the \
                 tape",
                c.method, c.url
            )
        })
        .collect()
}

/// Gates one test's network until [`Interceptor::stop`].
pub struct Interceptor {
    owner: Arc<dyn HasBidi>,
    state: Arc<Mutex<State>>,
    /// Signalled each time the task has handled an event.
    progress: Arc<Notify>,
    /// Wakes the task when releasing may resume.
    resume: Arc<Notify>,
    /// What a catcher tells the task, from [`Interceptor::catch`] on.
    caught: Option<mpsc::UnboundedSender<Caught>>,
    told: Arc<Told>,
    correct: Mutex<Option<Arc<Correct>>>,
    intercept: Option<String>,
    collector: Option<String>,
    subscriptions: Vec<String>,
    /// The parameters that let the browser use its cache again.
    cache: Option<Value>,
    task: Option<JoinHandle<()>>,
    stop: Option<oneshot::Sender<()>>,
    /// The slice the page is in front of.
    services: Option<Arc<ServiceGate>>,
    recording: bool,
}

fn lock(state: &Mutex<State>) -> std::sync::MutexGuard<'_, State> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

fn is_network_event(event: &BidiEvent) -> bool {
    matches!(
        event.method.as_str(),
        "network.beforeRequestSent"
            | "network.responseStarted"
            | "network.responseCompleted"
            | "network.fetchError"
            | "browsingContext.downloadWillBegin"
    )
}

impl Interceptor {
    /// Starts gating. Returns once the intercept is in place, so every
    /// request sent after this is answered by the world.
    pub async fn start<B: HasBidi>(owner: Arc<B>, options: Options) -> ToolResult<Self> {
        Self::begin(owner, options, None).await
    }

    /// Starts gating in front of a slice: a request that names one of its
    /// services ([`ServiceGate::names`]) is answered by the service, before
    /// any fixture or tape. In record mode everything the page asked is on the
    /// services' own recording once this has stopped
    /// ([`ServiceGate::take_recorded`]), so the tape has one order.
    pub async fn before<B: HasBidi>(
        owner: Arc<B>,
        options: Options,
        services: Arc<ServiceGate>,
    ) -> ToolResult<Self> {
        Self::begin(owner, options, Some(services)).await
    }

    async fn begin(
        owner: Arc<dyn HasBidi>,
        options: Options,
        services: Option<Arc<ServiceGate>>,
    ) -> ToolResult<Self> {
        let state = Arc::new(Mutex::new(State::default()));
        let mut me = Self {
            owner: owner.clone(),
            state: state.clone(),
            progress: Arc::new(Notify::new()),
            resume: Arc::new(Notify::new()),
            caught: None,
            told: Arc::default(),
            correct: Mutex::new(None),
            intercept: None,
            collector: None,
            subscriptions: Vec::new(),
            cache: None,
            task: None,
            stop: None,
            services: services.clone(),
            recording: options.mode == Mode::Record,
        };
        if options.world.network == Some(NetworkMode::Open) && services.is_none() {
            return Ok(me);
        }
        let gate = Gate::new(&options.world, options.mode, options.tape.as_ref())?
            .in_repository(&options.root);
        let bidi = owner.bidi();
        let paused = Paused::default();
        let hearing = paused.clone();
        let events = bidi.events_where(move |event| {
            hearing.hear(event);
            is_network_event(event)
        });
        let scope = |mut params: Value| {
            if let Some(contexts) = &options.contexts {
                params["contexts"] = json!(contexts);
            }
            params
        };
        // Responses too, in replay as well: a redirect hop the browser never
        // announced shows up only as its response (see `Task::unseen`).
        let wanted = vec![
            "network.beforeRequestSent",
            "network.responseCompleted",
            "network.fetchError",
        ];
        let mut wanted = wanted;
        let mut phases = vec!["beforeRequestSent"];
        let mut request_bodies = false;
        if options.mode == Mode::Record {
            // A response the page never reads may never complete; its
            // headers still say what it was (see `Interceptor::unread`).
            wanted.push("network.responseStarted");
            // Held there too: Chrome reports a response's headers only once
            // it has sniffed its type, which needs a body the page may
            // never read; held, they come first.
            phases.push("responseStarted");
            let collect = |types: Value| {
                bidi.command(
                    "network.addDataCollector",
                    scope(json!({
                        "dataTypes": types,
                        "maxEncodedDataSize": MAX_RECORDED_BODY,
                    })),
                )
            };
            // A browser that can't keep request data still tapes responses.
            let collector = match collect(json!(["request", "response"])).await {
                Ok(collector) => {
                    request_bodies = true;
                    collector
                }
                // What a page sends to a service has to be handed on.
                Err(e) if services.is_some() => return Err(e.into()),
                Err(_) => collect(json!(["response"])).await?,
            };
            me.collector = collector["collector"].as_str().map(str::to_owned);
        }
        // What a page sends to a service has to be handed on, what a tape
        // answers is compared with what the tape recorded, and the run says
        // what the page sent.
        let mut asked = None;
        if options.mode != Mode::Record {
            let requests = scope(json!({
                "dataTypes": ["request"],
                "maxEncodedDataSize": MAX_RECORDED_BODY,
            }));
            let add = "network.addDataCollector";
            if services.is_some() {
                let collector = bidi.command(add, requests).await?;
                request_bodies = true;
                me.collector = collector["collector"].as_str().map(str::to_owned);
            } else {
                // Every session has one, so it goes out with the
                // subscription, for no round trip of its own.
                asked = Some(bidi.ask(add, requests));
            }
        }
        // Of its own, since only Chrome knows the event. Firefox refuses it,
        // and has no need of it.
        let holds = bidi.ask("session.subscribe", scope(json!({"events": [PAUSED]})));
        let subscribed = bidi
            .command("session.subscribe", scope(json!({"events": wanted})))
            .await;
        if let Some(asked) = asked {
            // Refused, the run says that bodies could not be read.
            if let Some(collector) = beside(asked).await {
                request_bodies = true;
                me.collector = collector["collector"].as_str().map(str::to_owned);
            }
        }
        let subscribed = subscribed?;
        let holds = holds.await.unwrap_or_default();
        me.subscriptions = [subscribed, holds]
            .iter()
            .filter_map(|s| s["subscription"].as_str().map(str::to_owned))
            .collect();
        let intercept = bidi
            .command("network.addIntercept", scope(json!({"phases": phases})))
            .await?;
        me.intercept = Some(
            intercept["intercept"]
                .as_str()
                .ok_or_else(|| ToolError::Internal(format!("addIntercept answered {intercept}")))?
                .to_owned(),
        );
        // What the browser kept from an earlier page it gives the next one
        // without asking the gate, and for only as long as its memory allows:
        // the same test would ask for a stylesheet twice on some runs. Chrome
        // then also asks for permission (OPTIONS) before each request that
        // needs it, which it kept for a few seconds of real time before. In
        // place before any page asked for after this, so no answer is awaited:
        // a browser that refuses still has each such file reported.
        bidi.send_and_forget(
            "network.setCacheBehavior",
            scope(json!({"cacheBehavior": "bypass"})),
        );
        me.cache = Some(scope(json!({"cacheBehavior": "default"})));
        let (answers, answered) = mpsc::unbounded_channel();
        let (caught, catches) = mpsc::unbounded_channel();
        me.caught = Some(caught.clone());
        let task = Task {
            redactor: Redactor::of_sent(Some(&options.world)),
            owner,
            services: services.clone(),
            answers,
            asking: JoinSet::new(),
            asked: HashSet::new(),
            documents: HashSet::new(),
            state,
            progress: me.progress.clone(),
            resume: me.resume.clone(),
            holds: options.mode == Mode::Replay || services.is_some(),
            recording: options.mode == Mode::Record,
            queue: VecDeque::new(),
            released: None,
            taken: HashMap::new(),
            silent: false,
            taking: JoinSet::new(),
            gate,
            intercept: me.intercept.clone(),
            collector: me.collector.clone(),
            request_bodies,
            fixtures: Fixtures { root: options.root },
            headers: options.world.headers.unwrap_or_default(),
            carries: HashSet::new(),
            bodies: JoinSet::new(),
            seen: HashMap::new(),
            sizes: HashMap::new(),
            done: HashSet::new(),
            at_hand: HashMap::new(),
            tape: options.tape,
            tape_path: options.tape_path,
            told: me.told.clone(),
            paused,
            asked_by: HashMap::new(),
            redirected: HashMap::new(),
            caught: HashMap::new(),
            catches: caught,
            files: HashMap::new(),
        };
        lock(&me.state).failed = Some(HashSet::new());
        let (stop, stopped) = oneshot::channel();
        me.stop = Some(stop);
        let ended = Ended {
            state: me.state.clone(),
            progress: me.progress.clone(),
        };
        me.task = Some(tokio::spawn(async move {
            let _ended = ended;
            task.run(events, answered, catches, stopped).await;
        }));
        Ok(me)
    }

    /// Answers the requests that the browser does not hold, too: `catcher` is
    /// the proxy of its page. Call it before the page opens.
    pub fn catch(&self, catcher: &Catcher) {
        // An open world lets everything by.
        let Some(caught) = &self.caught else { return };
        let correct = self.told.correct(self.owner.bidi());
        *self.correct.lock().unwrap_or_else(|e| e.into_inner()) = Some(correct);
        lock(&self.state).catching = true;
        catcher.ask(caught.clone());
    }

    /// The requests that the browser did not hold and that were answered all
    /// the same, each `METHOD url`: see [`Interceptor::catch`].
    pub fn caught(&self) -> Vec<String> {
        lock(&self.state).caught.clone()
    }

    /// Sets the app's origin from `url`, the URL the session opens the app
    /// at (spec/world.md, "Tapes"). Call it before navigating there. The
    /// first URL with a network origin sets it, and later calls change
    /// nothing; one with none, such as `about:blank`, sets nothing.
    pub fn set_app_origin(&self, url: &str) {
        let app = {
            let mut state = lock(&self.state);
            if state.app_origin.is_none() {
                state.app_origin = tape::app_origin(url);
            }
            state.app_origin.clone()
        };
        if let (Some(services), Some(app)) = (&self.services, app) {
            services.set_app_origin(&app);
        }
    }

    /// Adds fixtures to the world being gated, each replacing any fixture
    /// of its name. They answer the requests the browser sends after this
    /// returns, as the world's own fixtures do: Spul serves pages of its
    /// own this way, such as a component's harness page. In an open world
    /// they answer nothing.
    pub fn add_fixtures(&self, fixtures: impl IntoIterator<Item = (String, Fixture)>) {
        lock(&self.state).added.extend(fixtures);
    }

    /// Fails each request the browser sends from now on, whatever would have
    /// answered it, or answers them again. A browser that is offline still
    /// takes an answer from the gate.
    pub fn set_offline(&self, offline: bool) {
        lock(&self.state).offline = offline;
    }

    /// Holds, or resumes releasing, the responses the gate gives: see
    /// [`Holder::hold_responses`].
    pub async fn hold_responses(&self, hold: bool) {
        self.holder().hold_responses(hold).await;
    }

    /// Resumes releasing held responses: see [`Holder::resume_responses`].
    pub fn resume_responses(&self) {
        self.holder().resume_responses();
    }

    /// Sends with each request the gate lets through to the network the
    /// `traceparent` (a W3C Trace Context header's value) that `of` answers
    /// for its id, if any. It is asked once per hop, in the order requests
    /// are sent on, which can be after their action has ended. A request
    /// answered from a fixture or a tape goes nowhere, and a tape never
    /// records the header.
    pub fn trace_requests(&self, of: impl Fn(&str) -> Option<String> + Send + Sync + 'static) {
        lock(&self.state).tracer = Some(Tracer(Arc::new(of)));
    }

    /// Calls `then` each time a request that was [`Verdicts::deciding`] no
    /// longer is: it has its verdict, or will not get one.
    pub fn on_decided(&self, then: impl Fn() + Send + Sync + 'static) {
        lock(&self.state).decided = Some(Decided(Arc::new(then)));
    }

    /// Waits until the gate is reading no request's body to decide what
    /// answers it.
    pub async fn decided(&self) {
        loop {
            let progress = self.progress.notified();
            tokio::pin!(progress);
            progress.as_mut().enable();
            {
                let state = lock(&self.state);
                if state.reading.is_empty() || state.ended {
                    return;
                }
            }
            progress.await;
        }
    }

    /// A handle that holds and resumes this gate's responses, usable
    /// without the interceptor (while another task stops it, say).
    pub fn holder(&self) -> Holder {
        Holder {
            state: self.state.clone(),
            progress: self.progress.clone(),
            resume: self.resume.clone(),
        }
    }

    /// Waits until at least `n` responses are held, waiting their turn.
    pub async fn until_held(&self, n: usize) {
        loop {
            let progress = self.progress.notified();
            tokio::pin!(progress);
            progress.as_mut().enable();
            if lock(&self.state).held >= n || self.task.as_ref().map_or(true, |t| t.is_finished()) {
                return;
            }
            progress.await;
        }
    }

    /// The requests refused so far, by method and URL: each fails the test.
    pub fn refused(&self) -> Vec<(String, String)> {
        lock(&self.state)
            .handled
            .iter()
            .filter(|h| h.verdict == Verdict::Refused)
            .map(|h| (h.method.clone(), h.url.clone()))
            .collect()
    }

    /// The requests so far that reached the network without passing the
    /// gate, each a tool error naming it. What the page has shown since the
    /// first of them says nothing about the app.
    pub fn escaped(&self) -> Vec<String> {
        let state = lock(&self.state);
        // Record mode can still tape such a hop, once its response completes.
        let hidden = state.next_hops.values().flatten();
        let hidden = hidden
            .filter(|_| !self.recording)
            .filter_map(|hop| state.of_hidden(hop));
        state.escaped.iter().cloned().chain(hidden).collect()
    }

    /// Why each request that Spul could not answer went without, each a tool
    /// error naming it. What the page has shown since says nothing about the
    /// app.
    pub fn unanswered(&self) -> Vec<String> {
        lock(&self.state).unanswered.clone()
    }

    /// Every request handled so far.
    pub fn handled(&self) -> Vec<Handled> {
        lock(&self.state).handled.clone()
    }

    /// A handle that looks up what the gate decided for a request, and
    /// outlives [`Interceptor::stop`].
    pub fn verdicts(&self) -> Verdicts {
        Verdicts(self.state.clone())
    }

    /// Stops gating and reports what happened. Every request blocked
    /// before this call is answered first.
    pub async fn stop(mut self) -> Report {
        let mut tool_errors = Vec::new();
        let owner = self.owner.clone();
        let bidi = owner.bidi();
        if let Some(services) = self.services.as_ref().filter(|_| self.recording) {
            tool_errors.extend(answered(services).await);
        }
        self.flush().await;
        self.wait_for_stragglers().await;
        // Barrier: every event sent before this reply is already queued,
        // and the task handles queued events before it ends.
        if let Some(intercept) = self.intercept.take() {
            if let Err(e) = bidi
                .command("network.removeIntercept", json!({"intercept": intercept}))
                .await
            {
                tool_errors.push(format!("removing the network intercept: {e}"));
            }
        }
        if let (Some(task), Some(stop)) = (self.task.take(), self.stop.take()) {
            let _ = stop.send(());
            let _ = task.await;
        }
        self.unread().await;
        // All at once: each is waited for, and none waits for another.
        let mut cleanup = self.cleanup();
        let last = cleanup.pop();
        let asked: Vec<_> = cleanup
            .into_iter()
            .map(|(method, params)| (method, bidi.ask(method, params)))
            .collect();
        if let Some((method, params)) = last {
            if let Err(e) = bidi.command(method, params).await {
                tool_errors.push(format!("{method}: {e}"));
            }
        }
        for (method, done) in asked {
            if beside(done).await.is_none() {
                tool_errors.push(format!("{method}: the browser did not do it"));
            }
        }
        let mut state = lock(&self.state);
        // A hop the browser followed but never reported reached the
        // network without the gate (a Chrome gap): never a quiet pass.
        let mut skipped: Vec<_> = state.next_hops.drain().filter_map(|(_, hop)| hop).collect();
        skipped.sort();
        for hop in skipped {
            state.hidden(&hop);
        }
        let mut waiting = BTreeMap::new();
        for (slot, request) in state.waiting.values() {
            waiting.insert(*slot, request.clone());
        }
        let mut slots = std::mem::take(&mut state.slots);
        let places = std::mem::take(&mut state.places);
        tool_errors.splice(0..0, std::mem::take(&mut state.tool_errors));
        let handled = state.handled.clone();
        let failed = std::mem::take(&mut state.untaped);
        // The services' gate asks this state for verdicts with its own
        // locked, so the two are never locked the other way round.
        drop(state);
        if let Some(services) = &self.services {
            let page = places.into_iter().zip(slots.drain(..)).enumerate();
            let page = page.filter_map(|(slot, (place, entry))| {
                let asked = match &entry {
                    Some(entry) => entry.request.clone(),
                    None => waiting.remove(&slot)?,
                };
                Some((place, asked, entry))
            });
            services.tape(page.collect());
        }
        let incomplete = waiting.into_values().map(|r| (r.method, r.url));
        Report {
            // Kept, not taken: `Verdicts` still answers after stop.
            handled,
            recorded: slots.into_iter().flatten().collect(),
            incomplete: incomplete.collect(),
            failed,
            tool_errors,
        }
    }

    /// Tapes each request still waiting whose response started but never
    /// completed: the page looked at the status and never read the body (a
    /// missing optional file, say), so the browser never reported it
    /// complete. The body is taped when the browser can give it whole;
    /// otherwise an error status (not 2xx) is taped with no body, which is
    /// what the page saw. A successful response whose body is still coming
    /// (a stream) stays incomplete.
    async fn unread(&self) {
        let started: Vec<_> = {
            let state = lock(&self.state);
            state
                .waiting
                .keys()
                .filter_map(|key| state.started.get(key).map(|r| (key.clone(), r.clone())))
                .collect()
        };
        let bidi = self.owner.bidi();
        // Each asks for the body whole; all share one deadline.
        let asks = started.iter().map(|((id, _), response)| {
            let mut data = json!({"dataType": "response", "request": id});
            if let Some(collector) = &self.collector {
                data["collector"] = json!(collector);
                data["disown"] = json!(true);
            }
            // A redirect's body is never shown, and asking for it can wait
            // for the final response.
            let redirect = header(&response["headers"], "location").is_some()
                && (300..400).contains(&response["status"].as_u64().unwrap_or(0));
            async move {
                if redirect {
                    return None;
                }
                tokio::time::timeout(UNREAD_BODY_WAIT, bidi.command("network.getData", data))
                    .await
                    .ok()
                    .and_then(Result::ok)
            }
        });
        let bodies = futures_util::future::join_all(asks).await;
        let mut state = lock(&self.state);
        for (((id, redirect_count), response), got) in started.into_iter().zip(bodies) {
            let status = response["status"].as_u64().unwrap_or(0) as u16;
            let success = (200..300).contains(&status);
            // A stream is never whole, whatever the browser hands over.
            let stream = header(&response["headers"], "content-type")
                .is_some_and(|t| t.to_ascii_lowercase().starts_with("text/event-stream"));
            let (body, encoding) = match got {
                Some(got) if !stream => tape_body(&got["bytes"]),
                _ if !success => (None, None),
                _ => continue,
            };
            let Some((slot, request)) = state.waiting.remove(&(id, redirect_count)) else {
                continue;
            };
            let headers = tape_headers(&response["headers"]).map(|mut h| {
                h.retain(|k, _| !UNTAPED_HEADERS.contains(&k.as_str()));
                h
            });
            let body = body.filter(|b| !b.is_empty());
            state.slots[slot] = Some(TapeEntry {
                request,
                response: TapeResponse {
                    status,
                    headers: headers.filter(|h| !h.is_empty()),
                    encoding: body.as_ref().and(encoding),
                    body,
                },
                provenance: None,
            });
        }
    }

    /// Releases every held response, so none is left blocked when the
    /// intercept goes, and waits until the task has sent them.
    async fn flush(&self) {
        lock(&self.state).flushing = true;
        self.resume.notify_one();
        loop {
            let progress = self.progress.notified();
            tokio::pin!(progress);
            progress.as_mut().enable();
            if lock(&self.state).held == 0 || self.task.as_ref().map_or(true, |t| t.is_finished()) {
                return;
            }
            if tokio::time::timeout(STRAGGLER_GRACE, progress)
                .await
                .is_err()
            {
                return;
            }
        }
    }

    /// Waits, up to [`STRAGGLER_GRACE`] in all, until no redirect is
    /// waiting for its next hop and no request is waiting for its
    /// response. A request waiting for its response is waited for only
    /// until [`RESPONSE_QUIET`] passes with no network event, and for no
    /// more than [`RESPONSE_GRACE`]: it may never end (a stream, a long
    /// poll), and is then reported incomplete. Nothing is waited for once
    /// the event task has ended.
    async fn wait_for_stragglers(&self) {
        let start = tokio::time::Instant::now();
        let deadline = start + STRAGGLER_GRACE;
        let responses_deadline = start + RESPONSE_GRACE;
        loop {
            if self.task.as_ref().map_or(true, |t| t.is_finished()) {
                return;
            }
            let progress = self.progress.notified();
            tokio::pin!(progress);
            progress.as_mut().enable();
            let until = {
                let state = lock(&self.state);
                if !state.next_hops.is_empty() {
                    deadline
                } else if !state.waiting.is_empty() {
                    responses_deadline.min(tokio::time::Instant::now() + RESPONSE_QUIET)
                } else {
                    return;
                }
            };
            if tokio::time::timeout_at(until, progress).await.is_err() {
                return;
            }
        }
    }

    /// The commands that undo what [`Interceptor::start`] set up, other
    /// than the intercept itself.
    fn cleanup(&mut self) -> Vec<(&'static str, Value)> {
        let mut commands = Vec::new();
        if let Some(collector) = self.collector.take() {
            commands.push((
                "network.removeDataCollector",
                json!({"collector": collector}),
            ));
        }
        if let Some(cache) = self.cache.take() {
            self.owner
                .bidi()
                .send_and_forget("network.setCacheBehavior", cache);
        }
        let subscriptions = std::mem::take(&mut self.subscriptions);
        if !subscriptions.is_empty() {
            commands.push((
                "session.unsubscribe",
                json!({"subscriptions": subscriptions}),
            ));
        }
        commands
    }
}

impl Drop for Interceptor {
    /// Dropped without [`Interceptor::stop`] (a panic, a cancelled test):
    /// remove the intercept anyway, or every later request in the session
    /// would stay blocked. The commands are queued on the connection now,
    /// ahead of anything sent after the drop; their replies are not
    /// awaited. The task answers what it already received, then ends.
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        let mut commands = Vec::new();
        if let Some(intercept) = self.intercept.take() {
            commands.push(("network.removeIntercept", json!({"intercept": intercept})));
        }
        commands.extend(self.cleanup());
        for (method, params) in commands {
            // The first poll sends the command; the reply is not needed.
            let _ = self.owner.bidi().command(method, params).now_or_never();
        }
    }
}

struct Fixtures {
    root: PathBuf,
}

impl Fixtures {
    /// A fixture's response as `network.provideResponse` params.
    fn response(&self, request: &str, method: &str, fixture: &Fixture) -> Result<Value, String> {
        let r = &fixture.response;
        if let Some(problem) = r.problem() {
            return Err(problem.into());
        }
        let mut headers: Vec<(String, String)> = r
            .headers
            .iter()
            .flatten()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let has = |headers: &[(String, String)], name: &str| {
            headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(name))
        };
        let body = if let Some(json) = &r.json {
            if !has(&headers, "content-type") {
                headers.push(("content-type".into(), "application/json".into()));
            }
            Some(("string", json.to_string()))
        } else if let Some(file) = &r.file {
            let path = self.root.join(file);
            let bytes = std::fs::read(&path)
                .map_err(|e| format!("fixture file {}: {e}", path.display()))?;
            if method.eq_ignore_ascii_case("HEAD") && !has(&headers, "content-length") {
                headers.push(("content-length".into(), bytes.len().to_string()));
            }
            Some((
                "base64",
                base64::engine::general_purpose::STANDARD.encode(bytes),
            ))
        } else {
            r.body.clone().map(|b| ("string", b))
        };
        let body = body.filter(|_| !method.eq_ignore_ascii_case("HEAD"));
        Ok(provide(request, r.status.unwrap_or(200), &headers, body))
    }
}

/// The parameters that let `request` go on to the network, in the trace
/// `traceparent` names. Headers given to `network.continueRequest` replace
/// all of the request's, so its own go along.
///
/// `changed` says whether `headers` differ from those the browser has.
fn continue_with(
    request: &str,
    headers: &Value,
    changed: bool,
    traceparent: Option<&str>,
) -> Value {
    if !headers.is_array() || (traceparent.is_none() && !changed) {
        return json!({"request": request});
    }
    let mut headers = headers.clone();
    if let Some(traceparent) = traceparent {
        set_header(&mut headers, "traceparent", traceparent);
    }
    json!({"request": request, "headers": headers})
}

/// Gives a request the header `name`, in place of its own of that name.
/// `headers` are as BiDi has them.
fn set_header(headers: &mut Value, name: &str, value: &str) {
    let Some(headers) = headers.as_array_mut() else {
        return;
    };
    headers.retain(|h| !is_named(h, name));
    headers.push(json!({"name": name, "value": {"type": "string", "value": value}}));
}

fn is_named(header: &Value, name: &str) -> bool {
    let its = header["name"].as_str().unwrap_or_default();
    its.eq_ignore_ascii_case(name)
}

/// Whether `url` is of the app's origin, if it has one yet.
fn is_of(url: &str, app: Option<&str>) -> bool {
    app.is_some() && tape::app_origin(url).as_deref() == app
}

/// Whether a `network.beforeRequestSent` is a network request that no
/// intercept held: it reached the real network ungated.
fn escaped(params: &Value) -> bool {
    let url = params["request"]["url"].as_str().unwrap_or_default();
    on_the_network(url) && params["isBlocked"].as_bool() != Some(true)
}

/// Whether such a request may be for an image the page has already.
///
/// Showing one again asks nobody, as HTML has it (its "list of available
/// images"). Firefox still reports a request, which nothing can hold, and a
/// response that says where it came from.
fn may_be_at_hand(params: &Value) -> bool {
    params["request"]["destination"] == "image"
}

/// The answer to a command that went out just before one that was waited for,
/// `None` if the browser refused it or does not answer.
async fn beside(asked: impl std::future::Future<Output = Option<Value>>) -> Option<Value> {
    tokio::time::timeout(BESIDE_WAIT, asked).await.ok()?
}

/// Whether `network.getData` failed because the request has no body: each
/// browser says so in its own way.
fn has_no_body(e: &BidiError) -> bool {
    matches!(e, BidiError::Command { error, message, .. }
        if error == "no such network data" || message.contains("No post data available"))
}

/// The value of a BiDi header list's first header named `name`, as text.
fn header<'a>(headers: &'a Value, name: &str) -> Option<&'a str> {
    headers.as_array()?.iter().find_map(|h| {
        h["name"]
            .as_str()
            .is_some_and(|n| n.eq_ignore_ascii_case(name))
            .then(|| h["value"]["value"].as_str())
            .flatten()
    })
}

/// Whether a request is for a snapshot restore page
/// ([`crate::snapshot::RESTORE_PATH`] on any origin), which
/// [`crate::snapshot::restore`] answers itself: the gate leaves it alone.
fn is_restore_page(params: &Value) -> bool {
    let url = params["request"]["url"].as_str().unwrap_or_default();
    let before_query = url.split(['?', '#']).next().unwrap_or_default();
    on_the_network(url) && before_query.ends_with(crate::snapshot::RESTORE_PATH)
}

/// Whether the browser asks on its own account whether the page may send a
/// request to another origin. Only Chrome tells of it, so the world's faults
/// are for the request itself: they would otherwise count two calls in one
/// browser and one in the other.
fn is_preflight(method: &str, headers: &Value) -> bool {
    method == "OPTIONS" && header(headers, "access-control-request-method").is_some()
}

/// Whether an event's request is a navigation, of the tab or of a frame.
fn loads_page(params: &Value) -> bool {
    params["navigation"].is_string()
}

/// Whether a request for `url` goes to the network, where the gate applies.
fn on_the_network(url: &str) -> bool {
    ["http://", "https://", "ws://", "wss://"]
        .iter()
        .any(|scheme| url.len() >= scheme.len() && url[..scheme.len()].eq_ignore_ascii_case(scheme))
}

/// `network.provideResponse` params.
fn provide(
    request: &str,
    status: u16,
    headers: &[(String, String)],
    body: Option<(&str, String)>,
) -> Value {
    let headers: Vec<Value> = headers
        .iter()
        .map(|(name, value)| json!({"name": name, "value": {"type": "string", "value": value}}))
        .collect();
    let mut params = json!({
        "request": request,
        "statusCode": status,
        "reasonPhrase": reason(status),
        "headers": headers,
    });
    if let Some((kind, value)) = body {
        params["body"] = json!({"type": kind, "value": value});
    }
    params
}

/// The standard reason phrase, which some browsers require: Chrome refuses
/// `network.provideResponse` with an empty one. A status with no standard
/// phrase gets its class's name.
fn reason(status: u16) -> &'static str {
    standard_reason(status).unwrap_or(match status {
        100..=199 => "Informational",
        200..=299 => "Success",
        300..=399 => "Redirection",
        400..=499 => "Client Error",
        _ => "Server Error",
    })
}

fn standard_reason(status: u16) -> Option<&'static str> {
    Some(match status {
        100 => "Continue",
        101 => "Switching Protocols",
        102 => "Processing",
        103 => "Early Hints",
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        203 => "Non-Authoritative Information",
        204 => "No Content",
        205 => "Reset Content",
        206 => "Partial Content",
        207 => "Multi-Status",
        208 => "Already Reported",
        226 => "IM Used",
        300 => "Multiple Choices",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        305 => "Use Proxy",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        402 => "Payment Required",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        406 => "Not Acceptable",
        407 => "Proxy Authentication Required",
        408 => "Request Timeout",
        409 => "Conflict",
        410 => "Gone",
        411 => "Length Required",
        412 => "Precondition Failed",
        413 => "Content Too Large",
        414 => "URI Too Long",
        415 => "Unsupported Media Type",
        416 => "Range Not Satisfiable",
        417 => "Expectation Failed",
        418 => "I'm a teapot",
        421 => "Misdirected Request",
        422 => "Unprocessable Content",
        423 => "Locked",
        424 => "Failed Dependency",
        425 => "Too Early",
        426 => "Upgrade Required",
        428 => "Precondition Required",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        451 => "Unavailable For Legal Reasons",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        505 => "HTTP Version Not Supported",
        506 => "Variant Also Negotiates",
        507 => "Insufficient Storage",
        508 => "Loop Detected",
        510 => "Not Extended",
        511 => "Network Authentication Required",
        _ => return None,
    })
}

/// A tape entry's response as `network.provideResponse` params.
fn from_tape(request: &str, entry: &TapeEntry) -> Value {
    let r = &entry.response;
    let headers: Vec<(String, String)> = r
        .headers
        .iter()
        .flatten()
        .flat_map(|(name, value)| match value {
            HeaderValue::One(v) => vec![(name.clone(), v.clone())],
            HeaderValue::Many(vs) => vs.iter().map(|v| (name.clone(), v.clone())).collect(),
        })
        .collect();
    let body = r.body.clone().map(|b| match r.encoding {
        Some(BodyEncoding::Base64) => ("base64", b),
        _ => ("string", b),
    });
    provide(request, r.status, &headers, body)
}

/// The request headers a recorded tape keeps: only what shapes the
/// answer, so cookies and the like stay out.
fn recorded_request_headers(headers: &Value) -> Option<TapeHeaders> {
    tape_headers(headers)
        .map(|mut h| {
            h.retain(|k, _| k == "content-type" || k == "accept");
            h
        })
        .filter(|h| !h.is_empty())
}

/// BiDi headers (`[{name, value: {type, value}}]`) as tape headers.
fn tape_headers(headers: &Value) -> Option<TapeHeaders> {
    let mut out: TapeHeaders = BTreeMap::new();
    for h in headers.as_array()? {
        let (Some(name), Some(value)) = (h["name"].as_str(), bytes_text(&h["value"])) else {
            continue;
        };
        let name = name.to_ascii_lowercase();
        // Chrome joins a header sent more than once with newlines, which
        // cannot appear in one value; Firefox sends each on its own.
        for value in value.split('\n') {
            let value = value.to_owned();
            match out.remove(&name) {
                None => out.insert(name.clone(), HeaderValue::One(value)),
                Some(HeaderValue::One(first)) => {
                    out.insert(name.clone(), HeaderValue::Many(vec![first, value]))
                }
                Some(HeaderValue::Many(mut all)) => {
                    all.push(value);
                    out.insert(name.clone(), HeaderValue::Many(all))
                }
            };
        }
    }
    (!out.is_empty()).then_some(out)
}

/// A BiDi `BytesValue` as text, when it is text.
fn bytes_text(v: &Value) -> Option<String> {
    let value = v["value"].as_str()?;
    match v["type"].as_str()? {
        "string" => Some(value.to_owned()),
        "base64" => base64::engine::general_purpose::STANDARD
            .decode(value)
            .ok()
            .and_then(|b| String::from_utf8(b).ok()),
        _ => None,
    }
}

/// Whether a request with this method can carry a body worth taping.
pub fn has_request_body(method: &str) -> bool {
    !["GET", "HEAD", "OPTIONS"]
        .iter()
        .any(|m| m.eq_ignore_ascii_case(method))
}

/// A BiDi `BytesValue` as a tape body: UTF-8 text when it is, else base64.
fn tape_body(v: &Value) -> (Option<String>, Option<BodyEncoding>) {
    let Some(value) = v["value"].as_str() else {
        return (None, None);
    };
    match v["type"].as_str() {
        Some("base64") => {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(value)
                .unwrap_or_default();
            match String::from_utf8(bytes) {
                Ok(text) => (Some(text), None),
                Err(_) => (Some(value.to_owned()), Some(BodyEncoding::Base64)),
            }
        }
        _ => (Some(value.to_owned()), None),
    }
}

/// A request passed on to its service, once that has answered.
struct Answered {
    key: (String, u64),
    answer: Result<Answer, SendError>,
    /// Its place in `State::handled`.
    index: usize,
}

/// What Firefox says of a request that the page gave up as it got its answer,
/// as BiDi says it. Firefox says that the response is held, though the request
/// is gone, and then every answer to it fails with `NS_ERROR_UNEXPECTED`.
///
/// A way around <https://bugzilla.mozilla.org/show_bug.cgi?id=2112446>: once
/// the Firefox versions that Spul supports have the fix, remove this and its
/// use.
fn given_up(e: BidiError) -> BidiError {
    match e {
        BidiError::Command {
            method,
            error,
            message,
        } if error == "unknown error" && message.contains("(NS_ERROR_UNEXPECTED)") => {
            BidiError::Command {
                method,
                error: "no such request".into(),
                message,
            }
        }
        other => other,
    }
}

/// The redirect that `args`, for `network.provideResponse`, gives the request
/// in `asked`, if a caught request can come of it.
fn redirect(asked: Value, args: &Value) -> Option<Redirect> {
    let status = args["statusCode"].as_u64().filter(|s| redirects(*s))?;
    let request = &asked["request"];
    let location = header(&args["headers"], "location")?;
    let url = leads_to(request["url"].as_str()?, location)?;
    let method = next_method(status, request["method"].as_str()?).to_owned();
    Some(Redirect {
        status: status as u16,
        headers: args["headers"].clone(),
        next: (method, url),
        asked,
    })
}

/// The answer in `args`, for `network.provideResponse`, as HTTP.
fn response(args: &Value) -> Option<Response<Bytes>> {
    let body = args["body"]["value"].as_str().unwrap_or_default();
    let body = match args["body"]["type"].as_str() {
        Some("base64") => {
            let engine = base64::engine::general_purpose::STANDARD;
            engine.decode(body).ok()?.into()
        }
        _ => Bytes::copy_from_slice(body.as_bytes()),
    };
    let status = u16::try_from(args["statusCode"].as_u64()?).ok()?;
    let mut response = Response::builder().status(status).body(body).ok()?;
    *response.headers_mut() = http_headers(&args["headers"]);
    for name in UNTAPED_HEADERS {
        response.headers_mut().remove(name);
    }
    // The browser keeps no answer that the gate gives it: a kept one would
    // answer the next request that nobody sees.
    let no_store = HttpValue::from_static("no-store");
    response.headers_mut().append("cache-control", no_store);
    Some(response)
}

/// Whether the browser lets the page that asked for `asked` read an answer
/// with these headers. When it does not, it says itself that the request
/// failed.
fn readable(asked: &Value, headers: &HeaderMap) -> bool {
    let request = &asked["request"];
    let Some(origin) = header(&request["headers"], "origin") else {
        return true;
    };
    let url = request["url"].as_str().unwrap_or_default();
    let own = url.strip_prefix(origin);
    if asked["navigation"].is_string() || own.is_some_and(|rest| rest.starts_with('/')) {
        return true;
    }
    let allowed = headers.get("access-control-allow-origin");
    allowed.is_some_and(|a| a == "*" || a.as_bytes() == origin.as_bytes())
}

/// The headers of a caught request that a browser tells of one it holds: the
/// others it adds on the way to the network.
fn announced_headers(headers: &HeaderMap) -> Value {
    let on_the_way = [
        "host",
        "accept-encoding",
        "accept-language",
        "content-length",
    ];
    let told = headers
        .iter()
        .filter(|(name, _)| !on_the_way.contains(&name.as_str()));
    told.map(|(name, value)| {
        let value = String::from_utf8_lossy(value.as_bytes());
        json!({"name": name.as_str(), "value": {"type": "string", "value": value}})
    })
    .collect()
}

/// BiDi headers as HTTP has them.
fn http_headers(headers: &Value) -> HeaderMap {
    let mut out = HeaderMap::new();
    for header in headers.as_array().into_iter().flatten() {
        let name = header["name"].as_str().map(str::to_ascii_lowercase);
        let name = name.and_then(|n| HeaderName::try_from(n).ok());
        let value = bytes_text(&header["value"]).and_then(|v| HttpValue::from_str(&v).ok());
        if let (Some(name), Some(value)) = (name, value) {
            out.append(name, value);
        }
    }
    out
}

/// `network.continueRequest`'s headers, as an HTTP request to a service
/// carries them.
fn page_headers(headers: &Value, url: &str, traceparent: Option<&str>) -> HeaderMap {
    let mut out = http_headers(headers);
    let mut set = |name: &'static str, value: Option<&str>| {
        if let Some(value) = value.and_then(|v| HttpValue::from_str(v).ok()) {
            out.insert(name, value);
        }
    };
    let host = url.split_once("://").map(|(_, rest)| rest);
    set("host", host.and_then(|h| h.split(['/', '?', '#']).next()));
    set("traceparent", traceparent);
    out
}

/// A request's body from `network.getData`'s `bytes`. `size` is what the
/// browser says it weighs, 0 when it does not know (Chrome, for a blob).
///
/// Chrome calls every body a string, and gives one that is not text in
/// base64 all the same, so that has to be told from the size, or from how a
/// form starts. `None` when neither says.
fn page_body(bytes: &Value, size: usize, content_type: &str) -> Option<Bytes> {
    let value = bytes["value"].as_str()?;
    let decoded = base64::engine::general_purpose::STANDARD.decode(value);
    if bytes["type"] == "base64" {
        return decoded.ok().map(Bytes::from);
    }
    let text = || Some(Bytes::from(value.to_owned()));
    let decoded = match decoded {
        // Bytes that are text would have been given as text.
        Ok(decoded) if std::str::from_utf8(&decoded).is_err() => decoded,
        _ => return text(),
    };
    if size == value.len() {
        text()
    } else if size == decoded.len() {
        Some(decoded.into())
    } else if content_type.starts_with("multipart/") {
        if decoded.starts_with(b"--") {
            Some(decoded.into())
        } else {
            text()
        }
    } else {
        None
    }
}

/// A page's request as a tape would keep it, for the gate to compare.
fn taped(request: &Value, method: &str, url: &str, body: &Bytes) -> TapeRequest {
    let (body, encoding) = services::tape_body(body);
    TapeRequest {
        method: method.to_owned(),
        url: url.to_owned(),
        headers: recorded_request_headers(&request["headers"]),
        body,
        encoding,
    }
}

/// The body that Chrome's own events carry with a request, if it is whole.
///
/// This gets around a bug in chromium-bidi, the WebDriver BiDi layer in
/// chromedriver (seen on Chrome 159 and 162). It asks Chrome for a body only
/// when `network.getData` asks for it. Chrome does not answer that while it
/// holds a request that loads a page, a form's. And once a redirect has
/// answered a request, its body is gone. Without the bug, `network.getData`
/// is enough: <https://issues.chromium.org/issues/600808126>.
///
/// `None` when the event does not have all of it, as for a form with a file,
/// and in other browsers. The catcher reads a form with a file for a
/// service instead, for the same bug, unless the page names the service by its
/// port on this machine, which takes no proxy: see [`Task::fetch_file`].
fn told_body(request: &Value) -> Option<Bytes> {
    let size = request["bodySize"].as_u64()?;
    if size > MAX_RECORDED_BODY {
        return None;
    }
    match request["goog:postData"].as_str() {
        // Bytes that are not text would be replaced, or left out.
        Some(body) if body.len() as u64 == size && !body.contains('\u{fffd}') => {
            Some(Bytes::from(body.to_owned()))
        }
        // A form with no fields. One with a file looks the same, but for its
        // encoding: no other can hold a file.
        None if size == 0 && request["goog:resourceType"] == "Document" => {
            (!posts_file(request)).then(Bytes::new)
        }
        _ => None,
    }
}

/// Whether a page posts a form with a file in it, as far as Chrome tells.
/// Chrome gives such a body without the file, and does not say so.
fn posts_file(request: &Value) -> bool {
    request["goog:resourceType"] == "Document"
        && request["bodySize"] == 0
        && header(&request["headers"], "content-type")
            .is_some_and(|kind| kind.starts_with("multipart/"))
}

/// What tells the browser a service's answer: the command and its
/// arguments.
fn from_service(request: &str, answer: Result<Answer, SendError>) -> (&'static str, Value) {
    let Ok(answer) = answer else {
        return ("network.failRequest", json!({"request": request}));
    };
    let headers: Vec<(String, String)> = answer
        .headers
        .iter()
        .filter(|(name, _)| !UNTAPED_HEADERS.contains(&name.as_str()))
        .map(|(name, value)| {
            let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
            (name.to_string(), value)
        })
        .collect();
    let body = (!answer.body.is_empty()).then(|| {
        let text = base64::engine::general_purpose::STANDARD.encode(&answer.body);
        ("base64", text)
    });
    let args = provide(request, answer.status, &headers, body);
    ("network.provideResponse", args)
}

/// What a page's request gets because of the faults it met.
enum ByFault {
    /// The browser is told this, in its turn.
    Now(&'static str, Value),
    /// The fault's answer, once it has been held for as long as the others
    /// say.
    Later,
    /// Spul cannot do it yet: a tool error, as the test would otherwise run
    /// without a fault it names.
    Cannot(String),
}

/// See [`ByFault`]; `None` when its service answers it, met by faults or
/// not. `at_service` says whether one does.
fn by_fault(
    (id, method): (&str, &str),
    services: &ServiceGate,
    faults: &Applied,
    at_service: bool,
    navigation: bool,
) -> Option<ByFault> {
    if faults.ending.is_some() {
        return Some(ByFault::Now("network.failRequest", json!({"request": id})));
    }
    let cannot = |what: &str| Some(ByFault::Cannot(format!("{what} is not implemented yet")));
    if faults.reorder.is_some() {
        return cannot("a reorder fault on a request the browser makes");
    }
    if faults.held() && navigation {
        // The page would never come, and with it nothing to move its clock.
        return cannot("a latency fault on the document of a page");
    }
    if faults.answer.is_some() && faults.held() {
        return Some(ByFault::Later);
    }
    if let Some(answer) = services.fault_answer(method, faults) {
        return Some(match answer {
            Ok(answer) => {
                let (command, args) = from_service(id, Ok(answer));
                ByFault::Now(command, args)
            }
            Err(why) => ByFault::Cannot(why),
        });
    }
    if faults.held() && !at_service {
        return cannot("a latency fault on a request that no service of the slice answers");
    }
    None
}

/// A response the gate gave and holds until its turn.
struct Held {
    key: (String, u64),
    /// How to tell the browser; `None` until its service answers.
    tell: Option<(&'static str, Value)>,
    /// Whether it holds nothing else up while it is at its service: it
    /// answers a declared poll, or was let by (see [`Holder::let_by`]).
    aside: bool,
    what: String,
    /// Its place in `State::handled`.
    index: usize,
}

/// A response on its way to the page.
struct Released {
    key: (String, u64),
    at: tokio::time::Instant,
    /// Whether the browser is done with it.
    delivered: bool,
}

/// What a page says of the answer to a `fetch` or an `XMLHttpRequest`.
#[derive(Clone, Copy, PartialEq)]
enum Taken {
    /// Nothing so far.
    NotYet,
    /// It has taken it, or cannot say.
    Yes,
    /// It has given up on the request.
    GivenUp,
}

struct Task {
    /// For the bodies that the run keeps.
    redactor: Redactor,
    owner: Arc<dyn HasBidi>,
    /// The slice the page is in front of.
    services: Option<Arc<ServiceGate>>,
    answers: mpsc::UnboundedSender<Answered>,
    /// The requests at their services now, without those the
    /// page gave up on.
    asking: JoinSet<()>,
    asked: HashSet<(String, u64)>,
    /// Those of them that are for a document, whose answer is not held.
    documents: HashSet<(String, u64)>,
    state: Arc<Mutex<State>>,
    progress: Arc<Notify>,
    resume: Arc<Notify>,
    /// Whether responses the gate gives are held: in replay, and in front
    /// of services.
    holds: bool,
    recording: bool,
    /// Held responses, in the order their requests were sent.
    queue: VecDeque<Held>,
    /// The released response the browser is still delivering, or the page
    /// has yet to take.
    released: Option<Released>,
    /// What the pages say of the answers to their requests, by the request's
    /// id. One that is not there was not asked about.
    taken: HashMap<String, Taken>,
    /// Whether a page has let a second pass without a word, and none has said
    /// anything since: a synchronous request may hold it up, or a dialog. The
    /// browser's word is enough until then.
    silent: bool,
    /// The pages being asked.
    taking: JoinSet<(String, Taken)>,
    gate: Gate,
    intercept: Option<String>,
    collector: Option<String>,
    /// Whether the collector keeps request data.
    request_bodies: bool,
    fixtures: Fixtures,
    /// What the app's own servers get with each request, by name.
    headers: BTreeMap<String, String>,
    /// The requests that have been given those, by id.
    carries: HashSet<String>,
    /// Record mode: response bodies being fetched, off the event path so a
    /// slow `network.getData` never holds up answering a request.
    bodies: JoinSet<()>,
    tape: Option<Tape>,
    tape_path: Option<String>,
    /// Every request and redirect hop the browser announced with
    /// `network.beforeRequestSent`, ours or not, with its method and URL.
    seen: HashMap<(String, u64), (String, String)>,
    /// What each request's body weighs, by its id: Chrome says so only as the
    /// request is sent.
    sizes: HashMap<String, usize>,
    /// Every request and redirect hop whose response completed.
    done: HashSet<(String, u64)>,
    told: Arc<Told>,
    paused: Paused,
    /// The `network.beforeRequestSent` of each request the gate has yet to
    /// answer.
    asked_by: HashMap<Hop, Value>,
    /// The redirects given to the browser whose next request has not come.
    redirected: HashMap<Hop, Redirect>,
    /// The requests caught, until the browser is done with them.
    caught: HashMap<Hop, CaughtHop>,
    catches: mpsc::UnboundedSender<Caught>,
    /// The forms with a file that the browser sends to the catcher, until
    /// they are answered: see [`Task::fetch_file`].
    files: HashMap<Hop, WithFile>,
    /// The method and URL of each image that nothing held, by its request's
    /// id: an escape, unless its response says that the page had it already.
    at_hand: HashMap<String, String>,
}

/// A redirect the gate gave.
struct Redirect {
    /// The `network.beforeRequestSent` of the request it answered.
    asked: Value,
    /// As `network.provideResponse` has them.
    status: u16,
    headers: Value,
    /// The method and URL of the request it leads to.
    next: (String, String),
}

/// A request the catcher holds.
struct CaughtHop {
    /// The `network.beforeRequestSent` announced for it.
    asked: Value,
    body: Bytes,
    /// Gone once the gate has answered.
    reply: Option<oneshot::Sender<Reply>>,
    /// The answer's status and headers.
    answer: Option<(u16, Value)>,
    /// Whether the browser may refuse the page the answer. It then says that
    /// the request failed.
    refusable: bool,
}

/// Whether the browser refused a command because the page that made the request
/// has gone. Chrome has a word of its own for one held as the page left.
fn is_gone(e: &BidiError) -> bool {
    matches!(e, BidiError::Command { error, message, .. }
        if error == "no such request" || message.contains("Invalid InterceptionId"))
}

/// A form with a file, which the gate let the browser send to the catcher.
enum WithFile {
    /// Its service is asked once the catcher has its body.
    OnItsWay {
        services: Arc<ServiceGate>,
        asked: Box<PageRequest>,
        index: usize,
    },
    /// The catcher holds it for its service's answer.
    Held(oneshot::Sender<Reply>),
}

/// Marks the task ended when dropped, even by a panic, and wakes whoever
/// waits on it.
struct Ended {
    state: Arc<Mutex<State>>,
    progress: Arc<Notify>,
}

impl Drop for Ended {
    fn drop(&mut self) {
        let decided = {
            let mut state = lock(&self.state);
            state.ended = true;
            state.decided.clone()
        };
        if let Some(decided) = decided {
            (decided.0)();
        }
        self.progress.notify_waiters();
    }
}

impl Task {
    /// Handles events until told to stop, then handles every event already
    /// queued (everything the remote end sent before the reply that came
    /// before the stop) and ends.
    async fn run(
        mut self,
        mut events: mpsc::UnboundedReceiver<BidiEvent>,
        mut answered: mpsc::UnboundedReceiver<Answered>,
        mut catches: mpsc::UnboundedReceiver<Caught>,
        mut stop: oneshot::Receiver<()>,
    ) {
        loop {
            let event = tokio::select! {
                biased;
                event = events.recv() => match event {
                    Some(event) => event,
                    None => return,
                },
                Some(answer) = answered.recv() => {
                    self.answered(answer).await;
                    self.progress.notify_waiters();
                    continue;
                }
                Some(caught) = catches.recv() => {
                    self.catch(caught);
                    continue;
                }
                Some(_) = self.asking.join_next() => continue,
                Some(said) = self.taking.join_next() => {
                    if let Ok((id, taken)) = said {
                        self.silent = false;
                        self.taken.insert(id, taken);
                        self.go_on();
                        self.release().await;
                    }
                    self.progress.notify_waiters();
                    continue;
                }
                // A released response the browser never reports finished
                // (Firefox says nothing for a request the page gave up
                // on): the next goes anyway.
                _ = async {
                    match self.released.as_ref() {
                        Some(r) => tokio::time::sleep_until(r.at + RESPONSE_GRACE).await,
                        None => std::future::pending().await,
                    }
                } => {
                    self.silent = self.released.as_ref().is_some_and(|r| r.delivered);
                    self.set_released(None);
                    self.release().await;
                    self.progress.notify_waiters();
                    continue;
                }
                _ = self.resume.notified() => {
                    self.release().await;
                    self.progress.notify_waiters();
                    continue;
                }
                _ = &mut stop => {
                    while let Ok(caught) = catches.try_recv() {
                        self.catch(caught);
                    }
                    let answered: Vec<Hop> = self.caught.keys().cloned().collect();
                    for hop in &answered {
                        self.settled(hop);
                    }
                    while let Ok(event) = events.try_recv() {
                        self.handle(event).await;
                    }
                    lock(&self.state).flushing = true;
                    self.release().await;
                    self.asking.shutdown().await;
                    for (id, _) in std::mem::take(&mut self.documents) {
                        let _ = self
                            .answer("network.failRequest", json!({"request": id}))
                            .await;
                    }
                    while self.bodies.join_next().await.is_some() {}
                    for (_, hop) in self.at_hand.drain() {
                        lock(&self.state).escaped(&hop);
                    }
                    return;
                }
            };
            self.handle(event).await;
        }
    }

    async fn handle(&mut self, event: BidiEvent) {
        {
            let result = match event.method.as_str() {
                "browsingContext.downloadWillBegin" => {
                    self.download(&event.params);
                    Ok(())
                }
                "network.beforeRequestSent" => self.before_request(&event.params).await,
                "network.responseCompleted" => {
                    self.was_at_hand(&event.params);
                    self.delivered(&event.params).await;
                    self.completed(&event.params).await
                }
                "network.responseStarted" => self.started(&event.params).await,
                "network.fetchError" => {
                    self.was_at_hand(&event.params);
                    // Chrome may first tell of a request as the page has
                    // given up on it.
                    let id = event.params["request"]["request"].as_str();
                    if !id.is_some_and(|id| self.taken.contains_key(id)) {
                        self.ask_page(&event.params);
                    }
                    self.failed(&event.params);
                    let hop = catcher::hop(&event.params);
                    self.redirected.retain(|(id, _), _| *id != hop.0);
                    self.caught.remove(&hop);
                    self.delivered(&event.params).await;
                    Ok(())
                }
                _ => Ok(()),
            };
            if let Err(e) = result {
                lock(&self.state).tool_errors.push(e.to_string());
            }
        }
        self.progress.notify_waiters();
    }

    /// Reports an image that nothing held, now that it has ended, unless the
    /// page had it already.
    fn was_at_hand(&mut self, params: &Value) {
        let id = params["request"]["request"].as_str().unwrap_or_default();
        let Some(hop) = self.at_hand.remove(id) else {
            return;
        };
        if params["response"]["fromCache"] != true {
            lock(&self.state).escaped(&hop);
        }
    }

    fn ours(&self, params: &Value) -> bool {
        let Some(mine) = &self.intercept else {
            return false;
        };
        params["isBlocked"].as_bool() == Some(true)
            && params["intercepts"]
                .as_array()
                .is_some_and(|ids| ids.iter().any(|id| id.as_str() == Some(mine)))
    }

    /// Whether another intercept, besides the gate's, holds the request.
    fn held_by_another(&self, params: &Value) -> bool {
        params["intercepts"].as_array().is_some_and(|ids| {
            ids.iter()
                .any(|id| id.as_str().is_some() && id.as_str() != self.intercept.as_deref())
        })
    }

    /// The headers a request goes on with, given its own, and whether they are
    /// others. One `to_app`, to the app's own servers, gets the world's. The
    /// browser may take those along to where a redirect leads, and they are
    /// for no one else.
    fn with_the_worlds(&mut self, id: &str, own: &Value, to_app: bool) -> (Value, bool) {
        let mut headers = own.clone();
        if self.headers.is_empty() {
            return (headers, false);
        }
        if to_app {
            for (name, value) in &self.headers {
                set_header(&mut headers, name, value);
            }
            self.carries.insert(id.to_owned());
            return (headers, true);
        }
        let (true, Some(all)) = (self.carries.contains(id), headers.as_array_mut()) else {
            return (headers, false);
        };
        let before = all.len();
        all.retain(|h| {
            let value = bytes_text(&h["value"]);
            let ours = |(name, ours): (&String, &String)| {
                is_named(h, name) && value.as_deref() == Some(ours)
            };
            !self.headers.iter().any(ours)
        });
        let changed = all.len() != before;
        (headers, changed)
    }

    async fn before_request(&mut self, params: &Value) -> ToolResult<()> {
        let hop = (
            params["request"]["request"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            params["redirectCount"].as_u64().unwrap_or(0),
        );
        lock(&self.state).next_hops.remove(&hop);
        if hop.1 > 0 {
            self.redirected.remove(&(hop.0.clone(), hop.1 - 1));
        }
        let size = params["request"]["bodySize"].as_u64().unwrap_or(0) as usize;
        if size > 0 {
            self.sizes.insert(hop.0.clone(), size);
        }
        self.ask_page(params);
        self.seen.insert(
            hop,
            (
                params["request"]["method"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                params["request"]["url"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            ),
        );
        if escaped(params) {
            let request = &params["request"];
            let hop = format!(
                "{} {}",
                request["method"].as_str().unwrap_or_default(),
                request["url"].as_str().unwrap_or_default(),
            );
            if may_be_at_hand(params) {
                let id = request["request"].as_str().unwrap_or_default();
                self.at_hand.insert(id.to_owned(), hop);
            } else {
                lock(&self.state).escaped(&hop);
            }
            return Ok(());
        }
        // Snapshot restore answers its own pages with its own intercept;
        // one that no other intercept holds is the gate's to answer.
        if !self.ours(params) || (is_restore_page(params) && self.held_by_another(params)) {
            return Ok(());
        }
        let request = &params["request"];
        let id = request["request"].as_str().unwrap_or_default().to_owned();
        let method = request["method"].as_str().unwrap_or_default().to_owned();
        let url = request["url"].as_str().unwrap_or_default().to_owned();
        let redirect_count = params["redirectCount"].as_u64().unwrap_or(0);
        let periodic = self.gate.is_poll(&method, &url);
        let (app, added, tracer, offline) = {
            let mut state = lock(&self.state);
            let added = std::mem::take(&mut state.added);
            (
                state.app_origin.clone(),
                added,
                state.tracer.clone(),
                state.offline,
            )
        };
        // Asked with the state unlocked: it may wait on another lock.
        let traceparent = tracer.and_then(|t| (t.0)(&id));
        if let (Some(app), None) = (&app, self.gate.app_origin()) {
            self.gate.set_app_origin(app);
        }
        for (name, fixture) in added {
            self.gate.add_fixture(name, fixture);
        }
        let navigation = loads_page(params);
        // The browser's own request for an icon is no part of the page.
        let icon = is_browser_favicon(params);
        let services = self.services.clone().filter(|_| !offline && !icon);
        let from_file = self.gate.serves_file(&method, &url, navigation);
        let faults = services
            .as_ref()
            .filter(|_| !is_preflight(&method, &request["headers"]))
            .map(|s| s.page_meets(&method, &url, from_file))
            .unwrap_or_default();
        let service = services
            .clone()
            // A built app's files stand in front of the service that is its
            // API.
            .filter(|_| !from_file)
            .and_then(|s| s.names(&url).map(|named| (s, named)));
        let by_fault = services
            .as_ref()
            .and_then(|s| by_fault((&id, &method), s, &faults, service.is_some(), navigation));
        let by_fault = if offline {
            Some(ByFault::Now("network.failRequest", json!({"request": id})))
        } else {
            by_fault
        };
        let service = match (&by_fault, services) {
            (None, _) => service,
            // The gate keeps the answer, and shows what waits for it.
            (Some(ByFault::Later), Some(s)) => {
                let named = s.place_of(&url);
                Some((s, named))
            }
            (Some(_), _) => None,
        };
        // One for a service is read as it is passed on.
        let body = match &service {
            Some(_) => None,
            None => {
                let key = (id.clone(), redirect_count);
                lock(&self.state).reading.insert(key);
                self.page_sent(params, &method).await
            }
        };
        let to_app = service.is_some() || is_of(&url, app.as_deref());
        let (headers, changed) = self.with_the_worlds(&id, &request["headers"], to_app);
        let onwards = || continue_with(&id, &headers, changed, traceparent.as_deref());
        let (mut differs, mut unread) = (None, false);
        let decision = match &service {
            // Nothing else answers for it.
            Some(_) => Ok(Decision::Open),
            None if by_fault.is_some() => Ok(Decision::Open),
            None if icon => self.gate.decide_icon(&method, &url),
            None if self.gate.asks_tape(&method, &url, navigation) => {
                let sent = body.as_ref().map(|b| taped(request, &method, &url, b));
                unread = sent.is_none();
                self.gate
                    .decide_sent(&method, &url, navigation, sent.as_ref())
            }
            None => self.gate.decide_sent(&method, &url, navigation, None),
        };
        let of_a_service = || {
            self.services
                .as_ref()
                .is_some_and(|s| s.names(&url).is_some())
        };
        let unanswered = icon
            && match &decision {
                Ok(Decision::Refused | Decision::Record) => true,
                Ok(Decision::Open) => by_fault.is_none() && of_a_service(),
                _ => false,
            };
        let told_by_fault = matches!(by_fault, Some(ByFault::Now(..)));
        let (verdict, command, args) = match decision {
            _ if by_fault.is_some() => match by_fault {
                Some(ByFault::Now(command, args)) => (Verdict::Answered(None), command, args),
                Some(ByFault::Cannot(why)) => (
                    Verdict::ToolError(why),
                    "network.failRequest",
                    json!({"request": id}),
                ),
                // Told once the gate has let it go.
                _ => (
                    Verdict::Answered(None),
                    "network.continueRequest",
                    onwards(),
                ),
            },
            _ if unanswered => (
                Verdict::BrowserFavicon,
                "network.provideResponse",
                provide(&id, 404, &[], None),
            ),
            Ok(Decision::Fixture { name, fixture }) => {
                match self.fixtures.response(&id, &method, &fixture) {
                    Ok(params) => (
                        Verdict::Answered(Some(AnsweredBy::Fixture { name })),
                        "network.provideResponse",
                        params,
                    ),
                    Err(e) => (
                        Verdict::ToolError(e),
                        "network.failRequest",
                        json!({"request": id}),
                    ),
                }
            }
            Ok(Decision::Tape {
                entry,
                differs: how,
            }) => {
                differs = how;
                let tape = self.tape.as_ref().expect("a tape decision has a tape");
                (
                    Verdict::Answered(Some(AnsweredBy::Tape {
                        tape: self.tape_path.clone().unwrap_or_default(),
                        entry: entry as u64,
                    })),
                    "network.provideResponse",
                    from_tape(&id, &tape.entries[entry]),
                )
            }
            Ok(Decision::PassThrough { host }) => (
                Verdict::Answered(Some(AnsweredBy::PassThrough { host })),
                "network.continueRequest",
                onwards(),
            ),
            Ok(Decision::Open) => (
                Verdict::Answered(None),
                "network.continueRequest",
                onwards(),
            ),
            Ok(Decision::Record) => {
                let place = self.services.as_ref().map(|s| s.place());
                let mut state = lock(&self.state);
                let slot = state.slots.len();
                state.slots.push(None);
                state.places.extend(place);
                let headers = recorded_request_headers(&headers);
                if posts_file(request) {
                    state.tool_errors.push(format!(
                        "{method} {url}: its request body could not be taped, as the \
                         browser leaves out the file in it"
                    ));
                }
                // Taken now: the response to a redirect does not tell it.
                let body =
                    told_body(request).filter(|b| has_request_body(&method) && !b.is_empty());
                let (body, encoding) = body.map_or((None, None), |b| services::tape_body(&b));
                state.waiting.insert(
                    (id.clone(), redirect_count),
                    (
                        slot,
                        TapeRequest {
                            method: method.clone(),
                            url: tape::to_taped(&url, app.as_deref()),
                            headers,
                            body,
                            encoding,
                        },
                    ),
                );
                (
                    Verdict::Answered(None),
                    "network.continueRequest",
                    onwards(),
                )
            }
            Ok(Decision::Refused) => (
                Verdict::Refused,
                "network.failRequest",
                json!({"request": id}),
            ),
            Err(e) => (
                Verdict::ToolError(e.to_string()),
                "network.failRequest",
                json!({"request": id}),
            ),
        };
        self.asked_by
            .insert((id.clone(), redirect_count), params.clone());
        let what = format!("{method} {url}");
        let asked = (method.clone(), url.clone());
        let kind = header(&request["headers"], "content-type");
        let handled = Handled {
            request: id.clone(),
            redirect_count,
            method,
            url,
            verdict,
            periodic,
            differs,
            unread,
            kept: body.as_ref().map(|b| self.redactor.bytes(b, kind)),
            body,
            faults: faults.refs.clone(),
        };
        // In place before the browser hears it, so a recorder that sees the
        // request's response or error finds it (see `Verdicts::of`).
        let index = {
            let mut state = lock(&self.state);
            if let Verdict::ToolError(e) = &handled.verdict {
                state.unanswered(format!("{what}: {e}"));
            }
            let key = (handled.request.clone(), redirect_count);
            state.reading.remove(&key);
            state.handled.push(handled);
            state.handled.len() - 1
        };
        let given = told_by_fault
            || matches!(
                &lock(&self.state).handled[index].verdict,
                Verdict::Answered(Some(AnsweredBy::Fixture { .. } | AnsweredBy::Tape { .. }))
            );
        // A redirect's next hop: the browser is done with the hop before
        // (Firefox reports that hop's response only after the last one).
        let continues = self
            .released
            .as_ref()
            .is_some_and(|r| r.key.0 == id && r.key.1 < redirect_count);
        if continues {
            self.set_released(None);
        }
        // A document's own response is never queued: a navigation replaces
        // the page the queue was for.
        let key = (id, redirect_count);
        if let Some((services, named)) = service.clone() {
            if navigation {
                self.documents.insert(key.clone());
            }
            // One a fixture answers in replay is not for the tape.
            let taped = self.recording
                && match self.gate.decide_sent(&asked.0, &asked.1, navigation, None) {
                    Ok(decision) => decision == Decision::Record,
                    Err(e) => {
                        let e = format!("{what}: {e}");
                        lock(&self.state).tool_errors.push(e);
                        false
                    }
                };
            let asked = PageRequest {
                key: key.clone(),
                service: named.0,
                path: named.1,
                redirected: redirect_count > 0,
                headers: page_headers(&headers, &asked.1, traceparent.as_deref()),
                body: Bytes::new(),
                taped_as: taped.then(|| tape::to_taped(&asked.1, app.as_deref())),
                method: asked.0,
                faults,
            };
            self.pass_on(services, asked, params, key.clone(), index)
                .await;
            if navigation {
                if continues {
                    self.release().await;
                }
                return Ok(());
            }
        }
        if self.holds && (given || service.is_some()) && !navigation {
            let held = Held {
                key,
                tell: service.is_none().then_some((command, args)),
                aside: periodic,
                what,
                index,
            };
            // A redirect keeps its request's place in line.
            if continues {
                self.queue.push_front(held);
            } else {
                self.queue.push_back(held);
            }
            self.count();
            self.release().await;
            return Ok(());
        }
        self.send(command, args, &what, index, key).await;
        if continues {
            self.release().await;
        }
        Ok(())
    }

    /// Passes a request the browser holds on to the service it names, with
    /// its body. Its answer comes back as [`Answered`].
    async fn pass_on(
        &mut self,
        services: Arc<ServiceGate>,
        mut asked: PageRequest,
        params: &Value,
        key: (String, u64),
        index: usize,
    ) {
        self.asked.insert(key.clone());
        let request = &params["request"];
        let url = request["url"].as_str().unwrap_or_default();
        let catching = lock(&self.state).catching && !self.caught.contains_key(&key);
        if catching && posts_file(request) && catcher::is_catchable(url) {
            self.fetch_file(services, asked, key, index).await;
            return;
        }
        let kind = asked.headers.get("content-type");
        let kind = kind.and_then(|k| k.to_str().ok()).unwrap_or_default();
        let body = self.request_body(params, &asked.method, kind);
        match body.await {
            Ok(body) => {
                self.know(index, &body, Some(kind));
                asked.body = body;
            }
            Err(why) => {
                let method = &asked.method;
                let e = format!("{method} {url}: {why}");
                {
                    let mut state = lock(&self.state);
                    state.unanswered(e.clone());
                    state.handled[index].verdict = Verdict::ToolError(e.clone());
                }
                let answer = Err(SendError::Spul(e));
                let _ = self.answers.send(Answered { key, answer, index });
                return;
            }
        }
        self.ask(services, asked, key, index);
    }

    /// Has the browser send a form with a file, whose body it does not tell
    /// while it holds it (see [`told_body`]). It goes no further than the
    /// catcher, which has all of it, and holds it until its service answers.
    async fn fetch_file(
        &mut self,
        services: Arc<ServiceGate>,
        asked: PageRequest,
        key: Hop,
        index: usize,
    ) {
        let asked = Box::new(asked);
        let on_its_way = WithFile::OnItsWay {
            services,
            asked,
            index,
        };
        self.files.insert(key.clone(), on_its_way);
        let go = json!({"request": key.0});
        match self.answer("network.continueRequest", go).await {
            Ok(_) => {}
            // The page went away: nothing waits for it.
            Err(e) if is_gone(&e) => {
                // Or Chrome takes no answer for it: see `send`.
                if self.told.is_mixed_up(&key) {
                    let mut state = lock(&self.state);
                    let handled = &state.handled[index];
                    let what = format!("{} {}", handled.method, handled.url);
                    state.lost(&what);
                }
                self.give_up(&key);
            }
            Err(e) => {
                self.files.remove(&key);
                let why = format!("its file could not be read: {e}");
                let answer = Err(SendError::Spul(why));
                let _ = self.answers.send(Answered { key, answer, index });
            }
        }
    }

    /// Chrome tells nothing of the request for the file of a link with a
    /// `download` attribute, and holds none. Nothing but the network or a
    /// service can answer it, then: a catcher stops one to another host that
    /// it can read.
    fn download(&self, params: &Value) {
        let url = params["url"].as_str().unwrap_or_default();
        let told = params["navigation"].is_string();
        if told || !on_the_network(url) {
            return;
        }
        if self
            .services
            .as_ref()
            .is_some_and(|s| s.names(url).is_some())
        {
            return;
        }
        let decision = self.gate.clone().decide_sent("GET", url, false, None);
        if !matches!(decision, Ok(Decision::Open | Decision::PassThrough { .. })) {
            let why = format!(
                "GET {url}: Chrome asks for the file of a link with a download attribute without \
                 saying so, and Spul could not answer it (a browser gap)"
            );
            let mut state = lock(&self.state);
            state.escaped.push(why.clone());
            state.tool_errors.push(why);
        }
    }

    /// Passes `missed` on to its service if it is a form with a file that is
    /// on its way here. Gives it back if it is not.
    fn file_came(&mut self, missed: Missed) -> Option<Missed> {
        // Its type names what parts its fields, which is another for each
        // form sent.
        let kind = missed.headers.get("content-type");
        let is_it = |index: usize, asked: &PageRequest| {
            let state = lock(&self.state);
            let handled = &state.handled[index];
            kind == asked.headers.get("content-type")
                && handled.method == missed.method
                // Only the browser knows of a fragment.
                && handled.url.split('#').next() == Some(&*missed.url)
        };
        let key = self.files.iter().find_map(|(key, file)| match file {
            WithFile::OnItsWay { asked, index, .. } => is_it(*index, asked).then(|| key.clone()),
            WithFile::Held(_) => None,
        });
        let Some(key) = key else { return Some(missed) };
        let held = WithFile::Held(missed.reply);
        if let Some(WithFile::OnItsWay {
            services,
            mut asked,
            index,
        }) = self.files.insert(key.clone(), held)
        {
            let kind = asked.headers.get("content-type");
            let kind = kind.and_then(|k| k.to_str().ok());
            self.know(index, &missed.body, kind);
            asked.body = missed.body;
            self.ask(services, *asked, key, index);
        }
        None
    }

    /// Notes what the page's request at `index` sent.
    fn know(&self, index: usize, body: &Bytes, kind: Option<&str>) {
        let kept = self.redactor.bytes(body, kind);
        let handled = &mut lock(&self.state).handled[index];
        (handled.body, handled.kept) = (Some(body.clone()), Some(kept));
    }

    /// Asks the service. Its answer comes back as [`Answered`].
    fn ask(&mut self, services: Arc<ServiceGate>, asked: PageRequest, key: Hop, index: usize) {
        let answers = self.answers.clone();
        let mut asking = Box::pin(async move {
            if let Some(answer) = services.ask(asked).await {
                let _ = answers.send(Answered { key, answer, index });
            }
        });
        // Begun here, so services are asked in the order the page asked. Only a
        // form with a file is asked later, once it is here.
        if asking.as_mut().now_or_never().is_none() {
            self.asking.spawn(asking);
        }
    }

    /// The body of a request the browser holds and no service answers: `None`
    /// when it cannot be read.
    async fn page_sent(&self, params: &Value, method: &str) -> Option<Bytes> {
        let request = &params["request"];
        let caught = self.caught.contains_key(&catcher::hop(params));
        // Asked for a form's file, Chrome would not answer while it holds the
        // form: see `told_body`.
        let kept = self.request_bodies && !posts_file(request);
        if has_request_body(method) && !kept && !caught {
            return None;
        }
        let kind = header(&request["headers"], "content-type");
        let body = self.request_body(params, method, kind.unwrap_or_default());
        body.await.ok()
    }

    /// The body of a request the browser holds, or why it cannot be had.
    async fn request_body(
        &self,
        params: &Value,
        method: &str,
        content_type: &str,
    ) -> Result<Bytes, String> {
        if !has_request_body(method) {
            return Ok(Bytes::new());
        }
        if let Some(caught) = self.caught.get(&catcher::hop(params)) {
            return Ok(caught.body.clone());
        }
        let request = &params["request"];
        if let Some(body) = told_body(request) {
            return Ok(body);
        }
        let size = request["bodySize"].as_u64().unwrap_or(0) as usize;
        let mut data = json!({"dataType": "request", "request": request["request"]});
        if let Some(collector) = &self.collector {
            data["collector"] = json!(collector);
        }
        let got = self.owner.bidi().command("network.getData", data);
        match tokio::time::timeout(REQUEST_BODY_WAIT, got).await {
            Ok(Ok(got)) => page_body(&got["bytes"], size, content_type)
                .ok_or_else(|| "the browser does not say how it encoded the body".into()),
            // A request without a body has no data to get.
            Ok(Err(e)) if size == 0 && has_no_body(&e) => Ok(Bytes::new()),
            Ok(Err(e)) => Err(format!("its body could not be read: {e}")),
            Err(_) => Err("the browser did not hand over its body".into()),
        }
    }

    /// A service has answered: the page is given the answer in its turn, a
    /// document's own at once.
    async fn answered(&mut self, Answered { key, answer, index }: Answered) {
        if !self.asked.remove(&key) {
            // The page gave up on it.
            return;
        }
        if let Err(SendError::Spul(e)) = &answer {
            // One the gate or this task reports is told once.
            let mut state = lock(&self.state);
            if !state.unanswered.contains(e) {
                let asked = &state.handled[index];
                let named = format!("{} {}: {e}", asked.method, asked.url);
                state.unanswered.push(named);
            }
            state.handled[index].verdict = Verdict::ToolError(e.clone());
        }
        let (command, args) = from_service(&key.0, answer);
        if let Some(held) = self.queue.iter_mut().find(|h| h.key == key) {
            held.tell = Some((command, args));
            self.count();
        } else if self.documents.remove(&key) {
            let what = {
                let state = lock(&self.state);
                let handled = &state.handled[index];
                format!("{} {}", handled.method, handled.url)
            };
            self.send(command, args, &what, index, key).await;
        }
        self.release().await;
    }

    /// The browser gave up on a request: see [`ServiceGate::ask`].
    fn give_up(&mut self, key: &(String, u64)) {
        self.documents.remove(key);
        self.asked_by.remove(key);
        self.files.remove(key);
        if let (true, Some(services)) = (self.asked.remove(key), &self.services) {
            services.give_up(key);
        }
    }

    /// Releases held responses: the next in request order once the one
    /// before has been delivered, unless an action's input is being
    /// dispatched; all of them when the gate is stopping.
    async fn release(&mut self) {
        if std::mem::take(&mut lock(&self.state).let_by) {
            let pending = self.queue.iter_mut().filter(|h| h.tell.is_none());
            pending.for_each(|h| h.aside = true);
        }
        loop {
            let held = {
                let mut state = lock(&self.state);
                if !state.flushing && (state.holding || self.released.is_some()) {
                    return;
                }
                // One still at its service holds up those after it, except
                // a poll. When the gate stops, none is waited for.
                let ready = |h: &Held| h.tell.is_some() || state.flushing;
                let next = self.queue.iter().position(|h| ready(h) || !h.aside);
                let Some(held) = next
                    .filter(|&at| ready(&self.queue[at]))
                    .and_then(|at| self.queue.remove(at))
                else {
                    return;
                };
                self.count_in(&mut state);
                // Under the same lock as the check: `hold_responses` waits
                // for this send.
                state.sending = true;
                held
            };
            self.set_released(Some(held.key.clone()));
            let (command, args) = held.tell.unwrap_or_else(|| {
                self.give_up(&held.key);
                ("network.failRequest", json!({"request": held.key.0}))
            });
            let delivered = self
                .send(command, args, &held.what, held.index, held.key)
                .await;
            lock(&self.state).sending = false;
            if !delivered {
                self.set_released(None);
            }
            self.go_on();
            self.progress.notify_waiters();
        }
    }

    /// The browser has finished with a request: if it was the released
    /// response, the next may go; if it was still held (the page gave up
    /// on it), it no longer waits its turn.
    async fn delivered(&mut self, params: &Value) {
        let key = (
            params["request"]["request"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            params["redirectCount"].as_u64().unwrap_or(0),
        );
        // A redirect the browser follows is not done until its next hop
        // arrives, which takes the redirect's place in line (see
        // `before_request`); a hop that never comes waits out the grace.
        if !leads_on(&params["response"]) {
            if let Some(released) = self.released.as_mut().filter(|r| r.key == key) {
                released.delivered = true;
            }
            self.go_on();
        }
        self.give_up(&key);
        let before = self.queue.len();
        self.queue.retain(|h| h.key != key);
        if self.queue.len() != before {
            self.count();
        }
        self.release().await;
    }

    /// Asks the page that makes a request to say when it has taken the answer,
    /// if a `fetch`, an `XMLHttpRequest` or a script element gets it: what the
    /// page does with it can decide what becomes of the next. The page tells its requests apart
    /// by their order, so it is asked about each, held or not.
    fn ask_page(&mut self, params: &Value) {
        let request = &params["request"];
        let text = |key: &str| request[key].as_str().map(str::to_owned);
        let tells = matches!(
            request["destination"].as_str(),
            Some("" | "empty" | "script")
        );
        // A page follows a redirect as part of the same request, and a
        // worker's has no context, and no probe.
        let first = params["redirectCount"].as_u64().unwrap_or(0) == 0;
        let context = params["context"].as_str();
        let (true, Some(context), Some(id), Some(method), Some(url)) = (
            self.holds && tells && first,
            context,
            text("request"),
            text("method"),
            text("url"),
        ) else {
            return;
        };
        let command = json!(ProbeCommand::AnswerTaken { method, url });
        // Sent now, to be in the order of the requests.
        let said = self.owner.bidi().ask(
            "script.callFunction",
            json!({
                "functionDeclaration": TAKEN,
                "arguments": [{"type": "string", "value": command.to_string()}],
                "target": {"context": context},
                "awaitPromise": true,
            }),
        );
        self.taken.insert(id.clone(), Taken::NotYet);
        self.taking.spawn(async move {
            // A page that has gone, or has no probe, says nothing.
            let gave_up = said
                .await
                .is_some_and(|said| said["result"]["value"] == false);
            (id, if gave_up { Taken::GivenUp } else { Taken::Yes })
        });
    }

    /// Lets the next response go if the browser is done with the one released
    /// last and the page has taken it. Firefox says nothing more of one that
    /// the page gave up on.
    fn go_on(&mut self) {
        let Some(released) = &self.released else {
            return;
        };
        let over = match self.taken.get(&released.key.0) {
            Some(Taken::NotYet) => self.silent && released.delivered,
            Some(Taken::GivenUp) => true,
            Some(Taken::Yes) | None => released.delivered,
        };
        if over {
            self.set_released(None);
        }
    }

    /// Says how many responses are held.
    fn count(&self) {
        self.count_in(&mut lock(&self.state));
    }

    fn count_in(&self, state: &mut State) {
        let (ready, pending): (Vec<_>, Vec<_>) = self.queue.iter().partition(|h| h.tell.is_some());
        state.held = self.queue.len();
        state.pending = pending.len();
        state.ready = ready.into_iter().map(|h| h.what.clone()).collect();
    }

    fn set_released(&mut self, key: Option<(String, u64)>) {
        lock(&self.state).delivering = key.is_some();
        self.released = key.map(|key| Released {
            key,
            at: tokio::time::Instant::now(),
            delivered: false,
        });
    }

    /// Sends a command that answers a request the browser holds.
    async fn answer(&self, command: &str, args: Value) -> Result<Value, BidiError> {
        let bidi = self.owner.bidi();
        let done = self.paused.command(bidi, command, args).await;
        done.map_err(given_up)
    }

    /// Tells the browser the answer for a blocked request. Gives whether
    /// the browser took it.
    async fn send(
        &mut self,
        command: &str,
        args: Value,
        what: &str,
        index: usize,
        (id, redirect_count): (String, u64),
    ) -> bool {
        let hop = (id.clone(), redirect_count);
        let asked = self.asked_by.remove(&hop);
        let redirect = asked.and_then(|asked| redirect(asked, &args));
        if self.caught.contains_key(&hop) {
            return self.answer_caught(hop, command, &args, redirect);
        }
        if let Some(WithFile::Held(reply)) = self.files.remove(&hop) {
            let answer = self.reply(&hop, command, &args);
            if matches!(answer, Reply::Drop) {
                self.told.refused(hop.clone());
            }
            self.redirected.extend(redirect.map(|r| (hop, r)));
            return reply.send(answer).is_ok();
        }
        match self.answer(command, args).await {
            Ok(_) => {
                self.redirected.extend(redirect.map(|r| (hop.clone(), r)));
                true
            }
            // The page went away while we decided: nothing waits for it.
            Err(BidiError::Command { error, .. }) if error == "no such request" => {
                // Or Chrome mixes it up with the request before, which it
                // did not tell of: it holds this one and takes no answer.
                if self.told.is_mixed_up(&hop) {
                    lock(&self.state).lost(what);
                }
                false
            }
            // Chrome's word for a request whose page has gone (held while
            // the page navigated away).
            Err(BidiError::Command { message, .. })
                if message.contains("Invalid InterceptionId") =>
            {
                false
            }
            Err(e) => {
                // Said first, so that no check of the page can come between.
                let e = format!("{what}: the browser refused {command}: {e}");
                {
                    let mut state = lock(&self.state);
                    state.unanswered(e.clone());
                    state.handled[index].verdict = Verdict::ToolError(e);
                    let hop = (id.clone(), redirect_count);
                    if let Some((slot, _)) = state.waiting.remove(&hop) {
                        state.slots[slot] = None;
                    }
                }
                // Never leave the request blocked: fail it, and the failure
                // is Spul's, not the app's.
                let _ = self
                    .answer("network.failRequest", json!({"request": id}))
                    .await;
                false
            }
        }
    }

    /// A request has reached the catcher, or its answer the browser.
    fn catch(&mut self, caught: Caught) {
        let missed = match caught {
            Caught::Request(missed) => missed,
            Caught::Delivered(hop) => {
                let refusable = self.caught.get(&hop).is_some_and(|c| c.refusable);
                if refusable {
                    let catches = self.catches.clone();
                    self.asking.spawn(async move {
                        tokio::time::sleep(REFUSAL_GRACE).await;
                        let _ = catches.send(Caught::Settled(hop));
                    });
                } else {
                    self.settled(&hop);
                }
                return;
            }
            Caught::Settled(hop) => {
                self.settled(&hop);
                return;
            }
        };
        let Some(missed) = self.file_came(missed) else {
            return;
        };
        let Missed {
            method,
            url,
            headers,
            body,
            reply,
        } = missed;
        // Nothing says whether it loads a page, so it is stopped if it would
        // be as one: a directory may answer it.
        let asked = json!({"request": {"method": method, "url": url}, "navigation": ""});
        if self.held_back(&method, &url, true).is_none() || self.to_record(&asked) {
            // It has gone past the point where it would get them.
            let mut state = lock(&self.state);
            if !self.headers.is_empty() && is_of(&url, state.app_origin.as_deref()) {
                state.tool_errors.push(format!(
                    "{method} {url} reached the app without the world's headers (a browser gap)"
                ));
            }
            let _ = reply.send(Reply::Forward);
            return;
        }
        let from = self.redirected.iter();
        let mut from = from.filter(|(_, r)| r.next.0 == method && r.next.1 == url);
        // Of two that lead to one address, nothing says which this is. It
        // fails then, and the gate hears of a request it never held.
        let (Some((hop, _)), None) = (from.next(), from.next()) else {
            lock(&self.state).stopped.insert(format!("{method} {url}"));
            let _ = reply.send(Reply::Drop);
            return;
        };
        let hop = hop.clone();
        let Some(redirect) = self.redirected.remove(&hop) else {
            return;
        };
        {
            let mut state = lock(&self.state);
            state.caught.push(format!("{method} {url}"));
        }
        counts::caught_redirect();
        let bidi = self.owner.bidi();
        self.told
            .completed(bidi, &redirect.asked, redirect.status, &redirect.headers);
        let mut asked = redirect.asked;
        asked["redirectCount"] = json!(hop.1 + 1);
        asked["isBlocked"] = json!(true);
        asked["intercepts"] = json!([self.intercept]);
        asked["initiator"] = json!({"type": "other"});
        asked["request"]["method"] = json!(method);
        asked["request"]["url"] = json!(url);
        asked["request"]["headers"] = announced_headers(&headers);
        asked["request"]["bodySize"] = json!(body.len());
        let caught = CaughtHop {
            asked: asked.clone(),
            body,
            reply: Some(reply),
            answer: None,
            refusable: false,
        };
        self.caught.insert((hop.0, hop.1 + 1), caught);
        // The gate hears it as everyone does, and answers it.
        self.told.sent(bidi, asked);
    }

    /// The browser is done with a caught request, and does not say so.
    fn settled(&mut self, hop: &Hop) {
        let Some(caught) = self.caught.remove(hop) else {
            return;
        };
        if let Some((status, headers)) = caught.answer {
            let bidi = self.owner.bidi();
            self.told.completed(bidi, &caught.asked, status, &headers);
        }
    }

    /// What the catcher does with a request it holds, as `command` and its
    /// `args` tell the browser of one that the browser holds.
    fn reply(&self, hop: &Hop, command: &str, args: &Value) -> Reply {
        match command {
            "network.provideResponse" => match response(args) {
                Some(response) => {
                    let delivered = Delivered {
                        hop: hop.clone(),
                        tell: self.catches.clone(),
                    };
                    Reply::Answer(response, delivered)
                }
                None => Reply::Drop,
            },
            "network.continueRequest" => Reply::Forward,
            _ => Reply::Drop,
        }
    }

    /// Gives the browser the answer to a caught request. Gives whether it is
    /// still there to take it.
    fn answer_caught(
        &mut self,
        hop: Hop,
        command: &str,
        args: &Value,
        redirect: Option<Redirect>,
    ) -> bool {
        let answer = self.reply(&hop, command, args);
        let Some(caught) = self.caught.get_mut(&hop) else {
            return false;
        };
        let Some(reply) = caught.reply.take() else {
            return false;
        };
        if let Reply::Answer(response, _) = &answer {
            let status = response.status().as_u16();
            if let Some(redirect) = redirect {
                // Told first: the browser may ask for the next at once.
                let bidi = self.owner.bidi();
                self.told
                    .completed(bidi, &redirect.asked, status, &redirect.headers);
                self.redirected.insert(hop.clone(), redirect);
            } else {
                caught.refusable = !readable(&caught.asked, response.headers());
                caught.answer = Some((status, args["headers"].clone()));
            }
        } else if matches!(answer, Reply::Drop) {
            self.told.refused(hop.clone());
        }
        let taken = reply.send(answer).is_ok();
        if !taken {
            // The browser gave up on it, and says so.
            self.caught.remove(&hop);
        }
        taken
    }

    async fn completed(&mut self, params: &Value) -> ToolResult<()> {
        let id = params["request"]["request"].as_str().unwrap_or_default();
        let redirect_count = params["redirectCount"].as_u64().unwrap_or(0);
        let waiting = {
            let mut state = lock(&self.state);
            state.next_hops.remove(&(id.to_owned(), redirect_count));
            let response = &params["response"];
            let hop = (id.to_owned(), redirect_count + 1);
            // Only the statuses a browser follows.
            let redirects = matches!(
                response["status"].as_u64(),
                Some(301 | 302 | 303 | 307 | 308)
            ) && !self.seen.contains_key(&hop)
                && !self.done.contains(&hop)
                && response["headers"].as_array().is_some_and(|headers| {
                    headers.iter().any(|h| {
                        h["name"]
                            .as_str()
                            .is_some_and(|n| n.eq_ignore_ascii_case("location"))
                    })
                });
            if redirects {
                let hidden = self.hidden_hop(id, redirect_count, params);
                let due = state.next_hops.entry(hop).or_insert(None);
                if due.is_none() {
                    *due = hidden;
                }
            }
            state.started.remove(&(id.to_owned(), redirect_count));
            state.waiting.remove(&(id.to_owned(), redirect_count))
        };
        // A response that is not its request's (Chrome, now and then,
        // reports a redirect's final response on the first request, with
        // neither the 3xx nor the next hop): the hop reached the network
        // without the gate, and taping it as the first request's would
        // write a wrong tape quietly.
        if let Some((slot, request)) = &waiting {
            let announced = self
                .seen
                .get(&(id.to_owned(), redirect_count))
                .map(|(_, url)| url.as_str());
            if announced.is_some_and(|url| answered_elsewhere(url, &params["response"])) {
                let mut state = lock(&self.state);
                state.slots[*slot] = None;
                state.escaped(&format!(
                    "{} {}",
                    request.method,
                    params["response"]["url"].as_str().unwrap_or_default(),
                ));
                drop(state);
                self.done.insert((id.to_owned(), redirect_count));
                return Ok(());
            }
        }
        let taped = waiting.or_else(|| self.unseen(params));
        self.done.insert((id.to_owned(), redirect_count));
        let Some((slot, request)) = taped else {
            return Ok(());
        };
        let response = &params["response"];
        let status = response["status"].as_u64().unwrap_or(0) as u16;
        let headers = tape_headers(&response["headers"]).map(|mut h| {
            h.retain(|k, _| !UNTAPED_HEADERS.contains(&k.as_str()));
            h
        });
        let mut entry = TapeEntry {
            request,
            response: TapeResponse {
                status,
                headers: headers.filter(|h| !h.is_empty()),
                body: None,
                encoding: None,
            },
            provenance: None,
        };
        // A redirect's body is never shown, and on Firefox asking for it
        // waits for the final response, which is blocked behind us.
        let redirect = (300..400).contains(&status)
            && entry
                .response
                .headers
                .as_ref()
                .is_some_and(|h| h.contains_key("location"));
        // Request data is kept, not disowned: every hop of a redirect that
        // resends its body (307, 308) shares the request's id. Removing the
        // collector at stop frees it.
        let data = |data_type: &str, disown: bool| {
            let mut data = json!({"dataType": data_type, "request": id});
            if let Some(collector) = &self.collector {
                data["collector"] = json!(collector);
                data["disown"] = json!(disown);
            }
            data
        };
        // Only a request that carries a body has request data.
        let body_size = self.sizes.get(id).copied().unwrap_or(0);
        let kind = header(&params["request"]["headers"], "content-type");
        let kind = kind.unwrap_or_default().to_owned();
        let ask = self.request_bodies
            && entry.request.body.is_none()
            && has_request_body(&entry.request.method);
        let request_data = ask.then(|| data("request", false));
        let response_data = (!redirect).then(|| data("response", true));
        let what = format!("{} {}", entry.request.method, entry.request.url);
        let owner = self.owner.clone();
        let state = self.state.clone();
        self.bodies.spawn(async move {
            // An empty body has no data to get, so a failed getData is one.
            let get = |data: Value| {
                let owner = owner.clone();
                async move {
                    let got = owner.bidi().command("network.getData", data).await;
                    got.ok().map(|got| got["bytes"].clone())
                }
            };
            if let Some(data) = request_data {
                if let Some(bytes) = get(data).await {
                    // One whose encoding the browser does not tell is taped as
                    // it gave it.
                    (entry.request.body, entry.request.encoding) =
                        match page_body(&bytes, body_size, &kind) {
                            Some(body) => services::tape_body(&body),
                            None => tape_body(&bytes),
                        };
                }
                if entry.request.body.is_none() {
                    // Too big to keep, or gone: a replay would send no body.
                    if body_size > 0 {
                        lock(&state).tool_errors.push(format!(
                            "{what}: its {body_size}-byte request body could not be taped"
                        ));
                    }
                }
            }
            if let Some(data) = response_data {
                let (body, encoding) = get(data).await.map_or((None, None), |b| tape_body(&b));
                (entry.response.body, entry.response.encoding) = (body, encoding);
                if entry.response.body.as_ref().is_some_and(|b| b.is_empty()) {
                    entry.response.body = None;
                }
                if entry.response.body.is_none() {
                    entry.response.encoding = None;
                }
            }
            lock(&state).slots[slot] = Some(entry);
        });
        Ok(())
    }

    /// The name of a redirect's next hop that the browser followed without
    /// reporting it, when the gate would have held it: `None` when it
    /// cannot tell, or the hop is not the gate's to answer.
    ///
    /// Chrome (seen on 159) can follow a redirect and send no event for the
    /// next hop; its `network.responseCompleted` for the redirect then names
    /// the target as the request's URL. That is how a hidden hop is told
    /// from a redirect the page did not follow (`fetch` with `redirect:
    /// "manual"`), whose URL stays the one the browser announced.
    fn hidden_hop(&self, id: &str, redirect_count: u64, params: &Value) -> Option<String> {
        let (method, announced) = self.seen.get(&(id.to_owned(), redirect_count))?;
        let bare = |url: &str| url.split('#').next().unwrap_or(url).to_owned();
        // Put right where a catcher is (see `Told`), the request has its own
        // URL, and the response still has the target's.
        let named = [&params["request"]["url"], &params["response"]["url"]];
        let mut named = named.into_iter().filter_map(|url| url.as_str());
        let target = named.find(|url| !url.is_empty() && bare(url) != bare(announced))?;
        let status = params["response"]["status"].as_u64()?;
        self.held_back(next_method(status, method), target, loads_page(params))
    }

    /// `METHOD url`, unless the gate would have let that request go to the
    /// network too. `page` says whether it loads a page.
    fn held_back(&self, method: &str, url: &str, page: bool) -> Option<String> {
        if !on_the_network(url) {
            return None;
        }
        let service = self.services.as_ref().and_then(|s| s.names(url));
        // A copy, so asking uses up no tape entry.
        let decision = self.gate.clone().decide_sent(method, url, page, None);
        let open = matches!(decision, Ok(Decision::Open | Decision::PassThrough { .. }));
        (service.is_some() || !open).then(|| format!("{method} {url}"))
    }

    /// Whether the gate records the request of an event, from the network.
    fn to_record(&self, params: &Value) -> bool {
        let request = &params["request"];
        let (Some(method), Some(url)) = (request["method"].as_str(), request["url"].as_str())
        else {
            return false;
        };
        let service = self.services.as_ref().and_then(|s| s.names(url));
        let mut gate = self.gate.clone();
        let decision = gate.decide_sent(method, url, loads_page(params), None);
        service.is_none() && matches!(decision, Ok(Decision::Record))
    }

    /// The name of a redirect's next hop that the browser never announced
    /// and that failed, when the gate would have held it.
    ///
    /// Chrome names the next hop in an error too when the page did not follow
    /// the redirect (`fetch` with `redirect: "manual"`). It is aborted then,
    /// so an abort alone does not say that the hop was ever sent.
    fn hidden_failure(&self, key: &(String, u64), params: &Value) -> Option<String> {
        let aborted = params["errorText"]
            .as_str()
            .is_some_and(|why| why.contains("ABORT"));
        if aborted {
            return None;
        }
        self.unannounced(key, params)
    }

    /// The name of a redirect hop that an event tells of but which the
    /// browser never announced, when the gate would have held it.
    fn unannounced(&self, key: &(String, u64), params: &Value) -> Option<String> {
        let (id, redirect_count) = key;
        let follows_announced =
            *redirect_count > 0 && self.seen.contains_key(&(id.clone(), redirect_count - 1));
        if !follows_announced || self.seen.contains_key(key) {
            return None;
        }
        let request = &params["request"];
        self.held_back(
            request["method"].as_str()?,
            request["url"].as_str()?,
            loads_page(params),
        )
    }

    /// A response to a request the gate never saw. Chrome sometimes
    /// follows a redirect without sending `network.beforeRequestSent` for
    /// the next hop, and without blocking it. If the gate would have sent
    /// that request to the network and the tape, nothing was lost and the
    /// exchange is taped (the returned slot); if it would have let it
    /// through to a pass-through host, nothing is taped; otherwise the
    /// request escaped the gate, and that is a tool error. The hop's slot
    /// is taken when its response completes, so on a busy page it can land
    /// after requests sent later.
    fn unseen(&mut self, params: &Value) -> Option<(usize, TapeRequest)> {
        let request = &params["request"];
        let id = request["request"].as_str().unwrap_or_default();
        let method = request["method"].as_str().unwrap_or_default().to_owned();
        let url = request["url"].as_str().unwrap_or_default().to_owned();
        let redirect_count = params["redirectCount"].as_u64().unwrap_or(0);
        // Only a redirect hop whose previous hop the browser announced: a
        // request already in flight when the gate started is not ours.
        let follows_announced =
            redirect_count > 0 && self.seen.contains_key(&(id.to_owned(), redirect_count - 1));
        if !follows_announced
            || self.seen.contains_key(&(id.to_owned(), redirect_count))
            || !on_the_network(&url)
        {
            return None;
        }
        // Before the state is locked: the services' gate locks both the
        // other way round.
        let place = self.services.as_ref().map(|s| s.place());
        let mut state = lock(&self.state);
        let taped_url = tape::to_taped(&url, state.app_origin.as_deref());
        // A copy, so asking uses up no tape entry.
        let decision = match &self.services {
            // It went there without its services knowing.
            Some(services) if services.names(&url).is_some() => Ok(Decision::Refused),
            _ => self
                .gate
                .clone()
                .decide_sent(&method, &url, loads_page(params), None),
        };
        match decision {
            // The gate would have sent it to the network as well.
            Ok(Decision::Open | Decision::PassThrough { .. }) => None,
            Ok(Decision::Record) => {
                let slot = state.slots.len();
                state.slots.push(None);
                state.places.extend(place);
                Some((
                    slot,
                    TapeRequest {
                        method,
                        url: taped_url,
                        headers: recorded_request_headers(&request["headers"]),
                        body: None,
                        encoding: None,
                    },
                ))
            }
            _ => {
                state.escaped(&format!("{method} {url}"));
                None
            }
        }
    }

    /// Keeps the response of a waiting request whose headers arrived, and
    /// lets it go on. A response already gone (the page went away, or the
    /// gate answered it itself) needs nothing; one the browser will not let
    /// go on is failed, never left blocked, and is Spul's failure.
    async fn started(&mut self, params: &Value) -> ToolResult<()> {
        let id = params["request"]["request"].as_str().unwrap_or_default();
        let redirect_count = params["redirectCount"].as_u64().unwrap_or(0);
        let key = (id.to_owned(), redirect_count);
        // A redirect hop the browser never announced, held here: unless its
        // response completes, it reached the network without the gate.
        let hidden = self.unannounced(&key, params);
        {
            let mut state = lock(&self.state);
            if let Some(hop) = hidden {
                state.next_hops.insert(key.clone(), Some(hop));
            }
            if state.waiting.contains_key(&key) {
                state
                    .started
                    .insert(key.clone(), params["response"].clone());
            }
        }
        if !self.ours(params) {
            return Ok(());
        }
        match self
            .answer("network.continueResponse", json!({"request": id}))
            .await
        {
            Ok(_) => {}
            // Gone: the page went away, or the gate answered it itself.
            Err(BidiError::Command { error, .. }) if error == "no such request" => {}
            // The same, in Chrome's words (see `send`).
            Err(BidiError::Command { message, .. })
                if message.contains("Invalid InterceptionId") => {}
            Err(e) => {
                let url = params["request"]["url"].as_str().unwrap_or_default();
                {
                    let mut state = lock(&self.state);
                    state.waiting.remove(&key);
                    state.unanswered(format!(
                        "{url}: the browser refused network.continueResponse: {e}"
                    ));
                }
                // Never leave the response blocked: fail it, and the
                // failure is Spul's, not the app's.
                let _ = self
                    .answer("network.failRequest", json!({"request": id}))
                    .await;
            }
        }
        Ok(())
    }

    fn failed(&mut self, params: &Value) {
        let id = params["request"]["request"].as_str().unwrap_or_default();
        let redirect_count = params["redirectCount"].as_u64().unwrap_or(0);
        // A request that failed on the real network has nothing to tape,
        // and no next hop.
        let key = (id.to_owned(), redirect_count);
        let hidden = self.hidden_failure(&key, params);
        let to_record = self.to_record(params);
        let decided = {
            let mut state = lock(&self.state);
            if state.waiting.remove(&key).is_some() {
                let why = params["errorText"].as_str().unwrap_or_default();
                state.untaped.push(why.to_owned());
            }
            state.started.remove(&key);
            // Unless the browser followed a redirect to one unannounced: that
            // hop reached the network, however it ended. While recording,
            // that is where the gate would have sent it.
            let mut followed = None;
            state.next_hops.retain(|(request, _), hop| {
                if request == id {
                    followed = followed.take().or(hop.take());
                }
                request != id
            });
            if let Some(hop) = followed.or(hidden).filter(|_| !to_record) {
                state.hidden(&hop);
            }
            if let Some(failed) = &mut state.failed {
                failed.insert(key);
            }
            state.decided.clone()
        };
        // Told with the state unlocked: it asks for verdicts.
        if let Some(decided) = decided {
            (decided.0)();
        }
    }
}

/// Whether a response is a redirect that a browser follows, unless it was
/// asked not to.
fn leads_on(response: &Value) -> bool {
    let status = response["status"].as_u64();
    matches!(status, Some(301 | 302 | 303 | 307 | 308))
        && header(&response["headers"], "location").is_some()
}

/// Whether `response` answers another URL than `announced`, the one its
/// request was announced with. A redirect's response is its request's
/// even when the browser names its target; fragments never reach the
/// network; a response with no URL gives nothing to go by.
fn answered_elsewhere(announced: &str, response: &Value) -> bool {
    let Some(url) = response["url"].as_str().filter(|u| !u.is_empty()) else {
        return false;
    };
    if matches!(
        response["status"].as_u64(),
        Some(301 | 302 | 303 | 307 | 308)
    ) {
        return false;
    }
    let bare = |u: &str| u.split('#').next().unwrap_or(u).to_owned();
    bare(url) != bare(announced)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_body_is_taken_from_the_event_only_when_it_is_whole() {
        let told = |size: u64, body: Value, resource: &str, kind: &str| {
            let mut request = json!({
                "bodySize": size,
                "goog:hasPostData": true,
                "goog:resourceType": resource,
                "headers": [{"name": "Content-Type", "value": {"type": "string", "value": kind}}],
            });
            if body.is_string() {
                request["goog:postData"] = body;
            }
            told_body(&request)
        };
        let form = "application/x-www-form-urlencoded";
        let parts = "multipart/form-data; boundary=b";
        let whole = |body: &'static str| Some(Bytes::from(body));
        assert_eq!(told(3, json!("q=1"), "Document", form), whole("q=1"));
        assert_eq!(
            told(5, json!("caf\u{e9}"), "Fetch", form),
            whole("caf\u{e9}")
        );
        // Cut short, bytes that are no text, and more than a tape may hold.
        assert_eq!(told(9, json!("q=1"), "Document", form), None);
        assert_eq!(told(3, json!("\u{fffd}"), "Fetch", form), None);
        assert_eq!(told(MAX_RECORDED_BODY + 1, json!("q"), "Fetch", form), None);
        // No fields; a file; a blob that a script sends.
        assert_eq!(told(0, json!(null), "Document", form), whole(""));
        assert_eq!(told(0, json!(null), "Document", parts), None);
        assert_eq!(told(0, json!(null), "Fetch", form), None);
        // Another browser tells no body.
        assert_eq!(told_body(&json!({"bodySize": 3})), None);
    }

    #[test]
    fn every_status_gets_a_reason_phrase() {
        // Chrome refuses network.provideResponse with an empty reason
        // phrase ("Invalid http status code"), so a tape's 402 never
        // reached the page.
        assert_eq!(reason(402), "Payment Required");
        assert_eq!(reason(410), "Gone");
        assert_eq!(reason(504), "Gateway Timeout");
        for status in 100..=599 {
            assert!(!reason(status).is_empty(), "{status} has no reason phrase");
        }
    }

    #[test]
    fn a_network_request_the_intercept_did_not_hold_escaped_the_gate() {
        let event = |url: &str, blocked: bool| json!({"isBlocked": blocked, "intercepts": [], "request": {"url": url}});
        assert!(escaped(&event("http://app.test/api", false)));
        assert!(escaped(&event("wss://app.test/live", false)));
        assert!(!escaped(&event("http://app.test/api", true)));
        assert!(!escaped(&event("data:text/plain,hi", false)));
        assert!(!escaped(&event("blob:http://app.test/1", false)));
    }

    #[test]
    fn a_response_for_another_url_was_answered_elsewhere() {
        // Chrome, now and then: a redirect's final response reported on the
        // first request, with neither the 3xx nor the next hop.
        assert!(answered_elsewhere(
            "http://127.0.0.1:1/redirect",
            &json!({"status": 200, "url": "http://127.0.0.1:1/api"})
        ));
        assert!(!answered_elsewhere(
            "http://127.0.0.1:1/api",
            &json!({"status": 200, "url": "http://127.0.0.1:1/api"})
        ));
        // A fragment never reaches the network.
        assert!(!answered_elsewhere(
            "http://127.0.0.1:1/#run=1",
            &json!({"status": 200, "url": "http://127.0.0.1:1/"})
        ));
        // No URL to go by.
        assert!(!answered_elsewhere(
            "http://127.0.0.1:1/api",
            &json!({"status": 200})
        ));
        // A redirect is its own request's: Chrome can name its target.
        assert!(!answered_elsewhere(
            "http://127.0.0.1:1/redirect",
            &json!({"status": 302, "url": "http://127.0.0.1:1/api"})
        ));
    }

    #[test]
    fn chrome_joins_repeated_headers_with_newlines() {
        let headers = json!([
            {"name": "Set-Cookie", "value": {"type": "string", "value": "a=1\nb=2"}},
            {"name": "set-cookie", "value": {"type": "string", "value": "c=3"}},
            {"name": "Content-Type", "value": {"type": "string", "value": "text/plain"}},
        ]);
        let got = tape_headers(&headers).unwrap();
        assert_eq!(
            got["set-cookie"],
            HeaderValue::Many(vec!["a=1".into(), "b=2".into(), "c=3".into()])
        );
        assert_eq!(got["content-type"], HeaderValue::One("text/plain".into()));
    }

    #[test]
    fn bodies_stay_text_when_they_are() {
        assert_eq!(
            tape_body(&json!({"type": "base64", "value": "aGk="})),
            (Some("hi".into()), None)
        );
        assert_eq!(
            tape_body(&json!({"type": "base64", "value": "/w=="})),
            (Some("/w==".into()), Some(BodyEncoding::Base64))
        );
    }

    /// The words are Firefox 162's.
    #[test]
    fn what_a_page_gave_up_in_firefox_is_no_such_request() {
        let refused = |error: &str, message: &str| BidiError::Command {
            method: "network.continueResponse".into(),
            error: error.into(),
            message: message.into(),
        };
        let kind = |e| match given_up(e) {
            BidiError::Command { error, .. } => error,
            other => panic!("{other:?}"),
        };
        let unexpected = "[Exception... \"Unexpected error\"  nsresult: \"0x8000ffff \
                          (NS_ERROR_UNEXPECTED)\"  location: \"JS frame :: network.sys.mjs :: \
                          continueResponse :: line 1074\"  data: no]";
        assert_eq!(
            kind(refused("unknown error", unexpected)),
            "no such request"
        );
        // Any other error stays what it is.
        assert_eq!(
            kind(refused("unknown error", "[Exception... ]")),
            "unknown error"
        );
        assert_eq!(
            kind(refused("invalid argument", unexpected)),
            "invalid argument"
        );
    }
}
