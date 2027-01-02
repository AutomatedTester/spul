//! The gate between services (`spec/world.md`, "Services in the world"):
//! every call one service makes to another passes through it, whatever
//! language either is written in and whether or not either has a probe.
//!
//! Each caller has a listener of its own for each service it can call, and
//! its `SPUL_SERVICE_<NAME>_URL` names that listener, so the gate knows
//! who is calling whom. A call to a service in the slice goes on to it. Any
//! other is answered as a browser's request is ([`crate::gate`]): by a
//! fixture, a pass-through host or the test's tape, and otherwise refused.
//!
//! Calls are named `http://<service>/<path>`, in events, tapes and the
//! globs of `[world]` alike: ports are the machine's business.
//!
//! A request a service makes to any other host comes through a proxy that
//! the gate runs for it ([`outside`]), and is answered in the same way,
//! by its own URL.
//!
//! The gate tells its [`Observer`] each step of each call, in order; writing
//! them to the timeline is the engine's job. Bodies are read whole before
//! they go on, so a streamed response reaches its caller only once it is
//! complete.

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, HashMap},
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use async_trait::async_trait;
use base64::Engine as _;
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    body::Incoming,
    header::{Entry, HeaderMap, HeaderName, HeaderValue as HttpValue},
    service::service_fn,
    Request, Response, StatusCode,
};
use hyper_util::rt::TokioIo;
use spul_protocol::{
    timeline::{AnsweredBy, FaultRef, NetworkPhase, Origin, TraceContext},
    tool::{ToolError, ToolResult},
    world::{
        BodyEncoding, Fault, Fixture, HeaderValue, Tape, TapeEntry, TapeHeaders, TapeProvenance,
        TapeRequest, TapeResponse, TapeStatus, World,
    },
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{oneshot, watch},
    task::JoinHandle,
};

use crate::{
    addresses::Addresses,
    cookies,
    faults::{self, Applied, Faults},
    gate::{Decision, Gate, Mode},
    internet::{Host, Io},
    proxy::{self, Closed},
    redact::Redactor,
};

mod outside;

pub use outside::{connection_url, Outside};

/// How long a service may go on with a request that the page gave up on, if
/// it does not settle: it may be one that never ends.
const GIVEN_UP_GRACE: Duration = Duration::from_secs(1);

/// The largest request or response body the gate carries, in bytes.
pub const MAX_BODY: usize = 16 * 1024 * 1024;

/// The process name of the requests Spul itself sends in at the edge.
pub const EDGE: &str = "spul";

/// The process name of the page a slice runs behind.
pub const BROWSER: &str = "browser";

/// Headers that belong to one connection, or that the gate writes itself.
const HOP_HEADERS: [&str; 10] = [
    "connection",
    "keep-alive",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "host",
    "content-length",
];

/// A declared service, as the gate sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Service {
    /// The port it listens on, on the loopback, or 0 where it has none.
    pub port: u16,
    /// Whether the port is one that Spul gave it for this session. What other
    /// services and a test send it then has its name as the `Host`, which is
    /// the same in the next.
    pub given: bool,
    /// Whether the test's slice runs it.
    pub in_slice: bool,
}

/// What one session's gate needs.
#[derive(Debug, Clone)]
pub struct Options {
    /// The test's world, after overrides.
    pub world: World,
    pub mode: Mode,
    /// In replay, the test's tape, if it has one.
    pub tape: Option<Tape>,
    /// The tape's path from the repository root, as events name it.
    pub tape_path: Option<String>,
    /// The directory of `spul.toml`, which fixture `file`s are relative to.
    pub root: PathBuf,
    /// Every declared service, by name.
    pub services: BTreeMap<String, Service>,
    /// The dependency hash of the slice's code, for the provenance of what
    /// is taped.
    pub code: Option<String>,
    /// Where the world's virtual clock stands, in ms, or `None` on real
    /// time. A `latency` holds an answer until [`ServiceGate::set_now`] and
    /// [`ServiceGate::release_due`] reach its time.
    pub now_ms: Option<f64>,
    /// The services that keep real time all the same: those with no probe.
    pub real_time: BTreeSet<String>,
    /// What answers for other hosts, and reaches them. With `None` the
    /// services have no proxy, and what they ask of other hosts is not
    /// seen.
    pub outside: Option<Arc<Outside>>,
    /// Where the services are, with what this session chose for them so far.
    /// The gate adds the addresses at which it listens for them.
    pub addresses: Addresses,
}

/// One step of one call.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub phase: NetworkPhase,
    /// The call's id, the same on each of its steps.
    pub request: String,
    /// The caller's process and the call's trace.
    pub origin: Origin,
    pub method: String,
    pub url: String,
    pub status: Option<u16>,
    pub mime_type: Option<String>,
    /// For [`NetworkPhase::Error`]: what went wrong.
    pub error: Option<String>,
    /// What the world answered a response with; `None` when a service did.
    pub answered_by: Option<AnsweredBy>,
    /// On the step that ends a call the tape answered: how it differs from
    /// the taped one.
    pub differs: Option<String>,
    /// Whether it matched a declared poll.
    pub periodic: bool,
    /// The declared faults applied to it, in list order.
    pub faults: Vec<FaultRef>,
    /// The request's body on its request step and the response's on its
    /// response step, when not empty, without what the world redacts.
    pub body: Option<Bytes>,
}

/// Hears what the gate does. A closure that takes each [`Step`] is one.
#[async_trait]
pub trait Observer: Send + Sync {
    /// Hears each step, in order. It is called with the gate's state
    /// locked, so it must not call the gate.
    fn step(&self, step: Step);

    /// Before the request step of a call `service` makes: the time to hear
    /// what the service did before it called.
    async fn calling(&self, _service: &str) {}

    /// Before a page's request reaches its service: the time for what the
    /// page asked for before it to settle, so that services hear a page's
    /// requests one after another, in the order it sent them.
    async fn asking(&self) {}

    /// Once a page has given up on a request: the time for what its service
    /// does at once to be done, or to wait for the clock.
    async fn letting_go(&self) {}

    /// Before the step that ends a call `service` was asked: the time to
    /// hear what it did to answer. `open` counts the calls to it that are
    /// still open, this one included.
    async fn answering(&self, _service: &str, _open: usize) {}

    /// After that, if the connection to `service` closed before a whole
    /// answer came: the time for the service to have gone, if it is dying.
    async fn lost(&self, _service: &str) {}
}

impl<F: Fn(Step) + Send + Sync> Observer for F {
    fn step(&self, step: Step) {
        self(step);
    }
}

/// Who hears the gate's steps.
pub type Sink = Arc<dyn Observer>;

/// A call that has not been answered yet.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenCall {
    pub request: String,
    /// The calling service, [`BROWSER`] or [`EDGE`].
    pub from: String,
    /// The service asked, or another host with its port.
    pub to: String,
    pub method: String,
    pub url: String,
    pub periodic: bool,
    /// The trace it belongs to, when its caller said.
    pub trace_id: Option<String>,
    /// What its answer waits for, when a fault holds it.
    pub held: Option<Held>,
    /// Whether it is a page's, and still waits for those before it (see
    /// [`Observer::asking`]).
    pub queued: bool,
    /// Whether it is a page's, and follows a redirect: the page knows it by
    /// the URL it asked for first.
    pub redirected: bool,
    /// The browser's name for it, when it is a page's.
    pub key: Option<PageKey>,
    /// Whether it is a page's, which has given up on it (see
    /// [`ServiceGate::ask`]).
    pub given_up: bool,
}

/// The browser's id for a request, and how many redirects led to it.
pub type PageKey = (String, u64);

/// What a held answer waits for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Held {
    /// The virtual clock, until this time in ms.
    Until(f64),
    /// Its turn among the answers the `reorder` at this index holds.
    Turn(usize),
}

/// A request Spul sends in at the edge of the slice (`http.send`).
#[derive(Debug, Clone)]
pub struct Outgoing {
    pub service: String,
    pub method: String,
    /// The path and query, from `/`.
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub trace: TraceContext,
}

/// A request a page in the browser makes to a service of the slice.
#[derive(Debug, Clone)]
pub struct PageRequest {
    pub key: PageKey,
    pub service: String,
    pub method: String,
    /// The path and query, from `/`.
    pub path: String,
    /// Whether the browser follows a redirect with it.
    pub redirected: bool,
    /// As the browser sends them, `host` included.
    pub headers: HeaderMap,
    pub body: Bytes,
    /// In record mode, the URL to tape the request under; `None` when the
    /// tape is not to hold it.
    pub taped_as: Option<String>,
    /// The faults it meets (see [`ServiceGate::page_meets`]).
    pub faults: Applied,
}

/// A service's whole answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl Answer {
    /// The answer as a tape keeps it.
    pub fn taped(&self) -> TapeResponse {
        taped_response(self)
    }
}

/// How a service could not be asked: its failure, never Spul's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// Nothing accepted the connection.
    Refused,
    /// The connection closed before a whole answer came.
    Reset,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Failure::Refused => "connection refused",
            Failure::Reset => "connection reset",
        })
    }
}

/// Why a request sent in at the edge has no answer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SendError {
    /// The service's failure.
    #[error("{0}")]
    Service(Failure),
    /// The slice does not run this service.
    #[error("the slice runs no service {0}")]
    NotInSlice(String),
    /// Not a request HTTP can carry: the caller's mistake.
    #[error("{0}")]
    BadRequest(String),
    /// Spul's own failure.
    #[error("{0}")]
    Spul(String),
}

/// Why a call that went on to its service came back without an answer.
enum Trouble {
    Service(Failure),
    /// Another host's, or that of the way to it.
    Outside(String),
    Spul(String),
}

/// What a gate in record mode saw answered.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Recorded {
    /// The exchanges, in the order their requests came.
    pub entries: Vec<TapeEntry>,
    /// Calls with no answer yet, by method and URL.
    pub incomplete: Vec<(String, String)>,
}

/// What the gate did, once stopped.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    /// Each refused call, named `METHOD url`: each fails the test.
    pub refused: Vec<String>,
    /// In record mode, the exchanges in the order their requests came,
    /// unless [`ServiceGate::take_recorded`] gave them already.
    pub recorded: Vec<TapeEntry>,
    /// In record mode, calls with no answer when the gate stopped, by
    /// method and URL.
    pub incomplete: Vec<(String, String)>,
    /// Spul's own failures: each makes the run a tool error.
    pub tool_errors: Vec<String>,
}

/// An entry of the tape, given to a call.
struct FromTape {
    entry: usize,
    /// What the call asked.
    request: TapeRequest,
    /// How that differs from the entry's request.
    differs: Option<String>,
}

struct State {
    gate: Gate,
    calls: u64,
    open: BTreeMap<u64, OpenCall>,
    /// The tunnels to other hosts with no request in them yet, and how many
    /// there have been.
    tunnels: BTreeMap<u64, OpenCall>,
    tunnelled: u64,
    report: Report,
    /// See [`ServiceGate::unanswered`].
    unanswered: Vec<String>,
    /// Record mode: each taped request by its call's number, with its entry
    /// once it is answered. One that failed is taken out.
    slots: BTreeMap<u64, (TapeRequest, Option<TapeEntry>)>,
    /// Set once the recording was taken: later calls are not on it.
    taken: bool,
    /// The tape's entries given to a call so far, whether or not the call
    /// has heard its answer.
    from_tape: Vec<FromTape>,
    faults: Faults,
    now_ms: Option<f64>,
    /// The held calls, each with what it asked and what lets it go on.
    holding: BTreeMap<u64, (String, oneshot::Sender<()>)>,
    /// The held calls a `reorder` is releasing, the next one last, and how
    /// many batches it has drawn.
    releasing: Vec<u64>,
    rounds: u64,
}

impl State {
    fn take_recorded(&mut self) -> Recorded {
        self.taken = true;
        let mut recorded = Recorded::default();
        for (request, entry) in std::mem::take(&mut self.slots).into_values() {
            match entry {
                Some(entry) => recorded.entries.push(entry),
                None => recorded.incomplete.push((request.method, request.url)),
            }
        }
        recorded
    }

    /// Lets a held call go on to its caller.
    fn release(&mut self, id: u64) {
        if let Some(call) = self.open.get_mut(&id) {
            call.held = None;
        }
        if let Some((_, go)) = self.holding.remove(&id) {
            let _ = go.send(());
        }
    }

    /// The `reorder` whose answers go next, by its index, and all it holds:
    /// the first whose window is full, or else the first that holds any.
    fn turns(&self) -> Option<(usize, Vec<u64>)> {
        let mut turns = BTreeMap::<usize, Vec<u64>>::new();
        for (id, call) in &self.open {
            if let Some(Held::Turn(index)) = call.held {
                turns.entry(index).or_default().push(*id);
            }
        }
        let full = turns
            .iter()
            .find(|(index, held)| held.len() >= self.faults.window(**index));
        let next = *full.or_else(|| turns.iter().next())?.0;
        turns.remove_entry(&next)
    }

    /// The held calls that wait for the clock, soonest first. Those due
    /// together go by what they asked, not by which happened to come first.
    fn waiting(&self) -> Vec<(f64, &str, u64)> {
        let mut waiting: Vec<_> = self
            .open
            .iter()
            .filter_map(|(id, call)| match call.held {
                Some(Held::Until(due)) => Some((due, &*self.holding.get(id)?.0, *id)),
                _ => None,
            })
            .collect();
        waiting.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(b.1)).then(a.2.cmp(&b.2)));
        waiting
    }
}

struct Shared {
    options: Options,
    /// For the bodies the sink hears: a run keeps them.
    redactor: Redactor,
    state: Mutex<State>,
    sink: Sink,
    changed: watch::Sender<u64>,
    /// Held by the page's request whose turn is next.
    turn: tokio::sync::Mutex<()>,
}

impl Shared {
    /// Has the cookies that `service` gives the browser last as long as it
    /// means, by its virtual clock. A tape keeps them so: when it is played,
    /// nothing says what that clock was.
    fn lasting(&self, service: &str, headers: &mut HeaderMap) {
        let virtual_time = self.in_slice(service) && !self.options.real_time.contains(service);
        let Some(now_ms) = self.lock().now_ms.filter(|_| virtual_time) else {
            return;
        };
        let Entry::Occupied(mut set) = headers.entry("set-cookie") else {
            return;
        };
        for value in set.iter_mut() {
            let lasts = value.to_str().map(|v| cookies::lasting(v, now_ms));
            if let Some(lasts) = lasts.ok().and_then(|v| HttpValue::from_str(&v).ok()) {
                *value = lasts;
            }
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Tells the sink a step, unless the browser records it itself.
    fn tell(&self, step: Step) {
        if step.origin.process != BROWSER {
            self.sink.step(step);
        }
    }

    /// A body as a run keeps it, when it is not empty.
    fn kept(&self, body: &Bytes, headers: &HeaderMap) -> Option<Bytes> {
        let kind = headers.get("content-type").and_then(|v| v.to_str().ok());
        (!body.is_empty()).then(|| self.redactor.bytes(body, kind))
    }

    fn notify(&self) {
        self.changed.send_modify(|n| *n += 1);
    }
}

/// One session's gate between services. Dropping it stops its listeners.
pub struct ServiceGate {
    shared: Arc<Shared>,
    urls: HashMap<(String, String), String>,
    /// The proxy each service of the slice has for other hosts.
    proxies: HashMap<String, String>,
    listeners: Vec<JoinHandle<()>>,
    /// Set to stop the listeners, each with its calls under way.
    stopping: watch::Sender<bool>,
}

impl Drop for ServiceGate {
    fn drop(&mut self) {
        for listener in &self.listeners {
            listener.abort();
        }
    }
}

impl ServiceGate {
    /// Starts a listener for each pair of services, so that every service
    /// can call every other through the world.
    pub async fn start(options: Options, sink: Sink) -> ToolResult<ServiceGate> {
        check_faults(&options)?;
        let gate = Gate::new(&options.world, options.mode, options.tape.as_ref())?
            .between_services()
            .naming(&options.addresses);
        let (changed, _) = watch::channel(0);
        let faults = options.world.faults.clone().unwrap_or_default();
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                gate,
                calls: 0,
                open: BTreeMap::new(),
                tunnels: BTreeMap::new(),
                tunnelled: 0,
                report: Report::default(),
                unanswered: Vec::new(),
                slots: BTreeMap::new(),
                taken: false,
                from_tape: Vec::new(),
                faults: Faults::new(faults),
                now_ms: options.now_ms,
                holding: BTreeMap::new(),
                releasing: Vec::new(),
                rounds: 0,
            }),
            redactor: Redactor::of(Some(&options.world)).naming(&options.addresses),
            options,
            sink,
            changed,
            turn: tokio::sync::Mutex::new(()),
        });
        let mut me = ServiceGate {
            shared: shared.clone(),
            urls: HashMap::new(),
            proxies: HashMap::new(),
            listeners: Vec::new(),
            stopping: watch::channel(false).0,
        };
        let at = |port: u16| format!("http://127.0.0.1:{port}");
        let names: Vec<&String> = shared.options.services.keys().collect();
        // Only a service the slice runs calls anything.
        let callers = shared.options.services.iter().filter(|(_, s)| s.in_slice);
        for (from, _) in callers {
            for to in names.iter().filter(|to| **to != from) {
                let pair = (from.clone(), (*to).clone());
                let shared = shared.clone();
                let port = me.listen(move |stream| called(shared.clone(), stream, pair.clone()));
                let port = port.await?;
                me.addresses().insert(port, to);
                me.urls.insert((from.clone(), (*to).clone()), at(port));
            }
            if shared.options.outside.is_some() {
                let answers = Arc::new(outside::Proxy {
                    shared: shared.clone(),
                    from: from.clone(),
                });
                let serve = move |stream| proxy::serve(answers.clone(), stream);
                let port = me.listen(serve).await?;
                me.proxies.insert(from.clone(), at(port));
            }
        }
        Ok(me)
    }

    /// Serves each connection to a new address with `serve`, until the gate
    /// stops. It gives the port of this machine that it is at.
    async fn listen<S>(
        &mut self,
        serve: impl Fn(TcpStream) -> S + Send + 'static,
    ) -> ToolResult<u16>
    where
        S: std::future::Future<Output = ()> + Send + 'static,
    {
        let unlistened = |e: std::io::Error| ToolError::Internal(format!("the service gate: {e}"));
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await;
        let listener = listener.map_err(unlistened)?;
        let port = listener.local_addr().map_err(unlistened)?.port();
        let stopping = self.stopping.subscribe();
        self.listeners
            .push(tokio::spawn(accept(listener, serve, stopping)));
        Ok(port)
    }

    /// The URL `from` reaches `to` at, for its `SPUL_SERVICE_<TO>_URL`.
    /// `None` when `from` is not in the slice or `to` is not declared.
    pub fn url(&self, from: &str, to: &str) -> Option<String> {
        self.urls.get(&(from.to_owned(), to.to_owned())).cloned()
    }

    fn named(&self, mut answer: Answer) -> Answer {
        let addresses = self.addresses();
        if let Cow::Owned(named) = addresses.named_body(&answer.body) {
            answer.body = named.into();
        }
        for value in answer.headers.values_mut() {
            if let Cow::Owned(named) = addresses.named(value.as_bytes()) {
                if let Ok(named) = HttpValue::from_bytes(&named) {
                    *value = named;
                }
            }
        }
        answer
    }

    /// Where the services are, for what the session writes.
    pub(crate) fn addresses(&self) -> &Addresses {
        &self.shared.options.addresses
    }

    /// Sends one request in at the edge of the slice, straight to its
    /// service: no fixture or tape answers it, and it is never taped. A test
    /// reads the answer as the run has it, with names in place of addresses.
    pub async fn send(&self, out: Outgoing) -> Result<Answer, SendError> {
        if !self.shared.in_slice(&out.service) {
            return Err(SendError::NotInSlice(out.service));
        }
        let mut headers =
            check_request(&out.method, &out.path, &out.headers).map_err(SendError::BadRequest)?;
        if let Ok(value) = HttpValue::from_str(&out.trace.traceparent()) {
            headers.insert("traceparent", value);
        }
        let origin = Origin {
            trace_id: Some(out.trace.trace_id),
            span_id: Some(out.trace.span_id),
            ..Origin::process(EDGE)
        };
        let call = Call::open(
            &self.shared,
            EDGE,
            &out.service,
            &out.method,
            Target::service(&out.service).url(&out.path),
            origin,
        );
        let asked = Asked {
            outside: None,
            host: None,
            to: out.service,
            method: out.method,
            path: out.path,
            headers,
            body: out.body.into(),
        };
        self.ended(call, asked, None).await
    }

    /// Asks the service itself, and ends the call with what came of it. In
    /// record mode the tape keeps it under the URL `taped_as`.
    async fn ended(
        &self,
        mut call: Call<'_>,
        asked: Asked,
        taped_as: Option<String>,
    ) -> Result<Answer, SendError> {
        let recording = self.shared.options.mode == Mode::Record && taped_as.is_some();
        let _ = call.asked(&asked, taped_as, |gate| {
            let kept = recording && !gate.is_open();
            Ok(if kept {
                Decision::Record
            } else {
                Decision::Open
            })
        });
        if let Some(ending) = call.faults.ending {
            call.failed(&ending.to_string());
            return Err(SendError::Service(Failure::Reset));
        }
        let answer = match call.given(&asked.method) {
            Some(given) => given.map_err(Trouble::Spul),
            None => {
                let answer = self.shared.forward(&asked).await;
                self.shared.answering(&asked.to, &answer).await;
                answer
            }
        };
        match answer {
            Ok(mut answer) => {
                call.hold(&asked).await;
                if call.base.origin.process == BROWSER {
                    self.shared.lasting(&asked.to, &mut answer.headers);
                }
                call.answered(&answer, None);
                Ok(self.named(answer))
            }
            Err(Trouble::Service(failure)) => {
                call.failed(&failure.to_string());
                Err(SendError::Service(failure))
            }
            Err(Trouble::Outside(why)) => {
                call.failed(&why);
                Err(SendError::Spul(why))
            }
            Err(Trouble::Spul(why)) => {
                call.tool_error(&why);
                Err(SendError::Spul(why))
            }
        }
    }

    /// The service of the slice that `url` names, and the path asked of it:
    /// `http://<service>/...`, as services know each other, or its port on
    /// this machine.
    pub fn names(&self, url: &str) -> Option<(String, String)> {
        self.declared(url)
            .filter(|(name, _)| self.shared.in_slice(name))
    }

    /// The same of any service that is declared, in the slice or not.
    fn declared(&self, url: &str) -> Option<(String, String)> {
        let uri: hyper::Uri = url.split('#').next()?.parse().ok()?;
        if uri.scheme_str() != Some("http") {
            return None;
        }
        let (host, port) = (uri.host()?, uri.port_u16().unwrap_or(80));
        let local = matches!(host, "localhost" | "127.0.0.1" | "[::1]");
        let mut services = self.shared.options.services.iter();
        let (name, _) = services.find(|(name, service)| {
            let named = port == 80 && name.eq_ignore_ascii_case(host);
            named || (local && service.port == port)
        })?;
        let path = uri.path_and_query().map_or("/", |p| p.as_str());
        Some((name.clone(), path.to_owned()))
    }

    /// The faults that a request of a page meets. `from_file` says whether a
    /// built app's file answers it, which is then no call to the service it
    /// stands in front of. Counts it, so ask once, in the order the page
    /// sends them.
    pub fn page_meets(&self, method: &str, url: &str, from_file: bool) -> Applied {
        let (to, path) = self.place_of(url);
        // As the page writes it, and as a service would.
        let named = Target::service(&to).url(&path);
        let to = if from_file { "" } else { &to };
        let mut state = self.shared.lock();
        state.faults.apply(BROWSER, to, method, &[url, &named])
    }

    /// The service that `url` names, or another host, and the path asked of
    /// it.
    pub(crate) fn place_of(&self, url: &str) -> (String, String) {
        self.declared(url).unwrap_or_else(|| {
            let uri = url.parse::<hyper::Uri>().unwrap_or_default();
            let host = uri.authority().map(ToString::to_string);
            let path = uri.path_and_query().map_or("/", |p| p.as_str());
            (host.unwrap_or_default(), path.to_owned())
        })
    }

    /// The answer that a request's faults give it, or why they cannot.
    pub fn fault_answer(&self, method: &str, faults: &Applied) -> Option<Result<Answer, String>> {
        given_by(&self.shared.lock().faults, faults, method)
    }

    /// Passes a page's request to its service, and gives its answer. The
    /// call is open from when this is first polled. Its steps are not told:
    /// the browser reports its own requests.
    ///
    /// Nothing comes back when the page gives up on it ([`Self::give_up`]).
    /// Its service hears it all the same: outside Spul it would be on its way
    /// by then, and the order in which the page's requests go is Spul's. So
    /// the service's connection closes only once it has done what it does at
    /// once, and not in the middle of that in one run and before it in the
    /// next. A poll's closes there and then.
    pub async fn ask(&self, request: PageRequest) -> Option<Result<Answer, SendError>> {
        let (method, path) = (&request.method, &request.path);
        let traced = request.headers.get("traceparent");
        let (trace_id, span_id) = traced.and_then(trace_and_span).unzip();
        let origin = Origin {
            trace_id,
            span_id,
            ..Origin::process(BROWSER)
        };
        let mut call = Call::open(
            &self.shared,
            BROWSER,
            &request.service,
            method,
            Target::service(&request.service).url(path),
            origin,
        );
        if let Some(open) = self.shared.lock().open.get_mut(&call.id) {
            open.redirected = request.redirected;
            open.key = Some(request.key);
        }
        call.base.faults.clone_from(&request.faults.refs);
        call.faults = request.faults;
        let mut headers = request.headers;
        // So that answers come as text.
        headers.remove("accept-encoding");
        let asked = Asked {
            outside: None,
            host: headers.get("host").cloned(),
            to: request.service,
            method: request.method,
            path: request.path,
            headers,
            body: request.body,
        };
        // A poll's place among the rest says nothing.
        let (id, periodic) = (call.id, call.base.periodic);
        if !periodic {
            let _turn = self.shared.turn.lock().await;
            self.shared.sink.asking().await;
            if let Some(open) = self.shared.lock().open.get_mut(&call.id) {
                open.queued = false;
            }
            self.shared.notify();
        }
        let let_go = async {
            let mut changes = self.changes();
            let given_up = || self.shared.lock().open.get(&id).is_some_and(|c| c.given_up);
            while !given_up() {
                let _ = changes.changed().await;
            }
            if !periodic {
                let settled = self.shared.sink.letting_go();
                let _ = tokio::time::timeout(GIVEN_UP_GRACE, settled).await;
            }
        };
        tokio::select! {
            biased;
            answer = self.ended(call, asked, request.taped_as) => Some(answer),
            () = let_go => None,
        }
    }

    /// The page gave up on the request it knows by `key`.
    pub fn give_up(&self, key: &PageKey) {
        let mut state = self.shared.lock();
        let mut open = state.open.values_mut();
        if let Some(call) = open.find(|c| c.key.as_ref() == Some(key)) {
            call.given_up = true;
        }
        drop(state);
        self.shared.notify();
    }

    /// The calls not answered yet, in the order they came, and then the
    /// tunnels to other hosts whose first request is yet to come.
    pub fn open_calls(&self) -> Vec<OpenCall> {
        let state = self.shared.lock();
        let all = state.open.values().chain(state.tunnels.values());
        all.cloned().collect()
    }

    /// Injects all of the world's faults from here on: call it once the slice
    /// is ready. Until then its services meet only those declared from the
    /// start, and use up none of what another counts.
    pub fn begin_faults(&self) {
        self.shared.lock().faults.begin();
    }

    /// Says where the virtual clock now stands, before anything happens
    /// there: an answer that comes from then on is late from then on.
    pub fn set_now(&self, now_ms: f64) {
        let mut state = self.shared.lock();
        if state.now_ms.is_some() {
            state.now_ms = Some(now_ms);
        }
    }

    /// When the next answer held for the clock is due, in ms.
    pub fn next_due(&self) -> Option<f64> {
        let state = self.shared.lock();
        let first = state.waiting().first().map(|(due, ..)| *due);
        first
    }

    /// How many answers wait for the clock.
    pub fn held(&self) -> usize {
        self.shared.lock().waiting().len()
    }

    /// Lets the next answer due by `now_ms` go, if there is one. One at a
    /// time, so that what each sets off can settle before the next.
    pub fn release_due(&self, now_ms: f64) -> bool {
        let mut state = self.shared.lock();
        let next = state.waiting().first().copied();
        let Some(id) = next.filter(|(due, ..)| *due <= now_ms).map(|(.., id)| id) else {
            return false;
        };
        state.release(id);
        drop(state);
        self.shared.notify();
        true
    }

    /// Whether the next answer [`Self::release_reordered`] would let go is
    /// one of fewer than its `reorder` holds at once. Any more that come
    /// first change the order.
    pub fn reorder_short(&self) -> bool {
        let state = self.shared.lock();
        if state
            .releasing
            .iter()
            .any(|id| state.holding.contains_key(id))
        {
            return false;
        }
        let turns = state.turns();
        turns.is_some_and(|(index, held)| held.len() < state.faults.window(index))
    }

    /// Lets the next answer a `reorder` holds go, if there is one. Call it
    /// once the world has otherwise settled: of each `reorder` in turn, those
    /// with a full window first, up to its window go, in an order drawn from the seed. Which go first is
    /// drawn too, never which came first.
    pub fn release_reordered(&self) -> bool {
        let seed = self.shared.options.world.seed.unwrap_or(0);
        let mut state = self.shared.lock();
        let id = loop {
            if let Some(id) = state.releasing.pop() {
                // One whose caller has gone has nothing left to release.
                if state.holding.contains_key(&id) {
                    break id;
                }
                continue;
            }
            let Some((index, mut batch)) = state.turns() else {
                return false;
            };
            let window = state.faults.window(index);
            let round = state.rounds;
            state.rounds += 1;
            batch.sort_by_cached_key(|id| {
                let call = state.holding.get(id).map_or("", |(call, _)| call);
                (faults::draw(seed, index, round, call), *id)
            });
            batch.truncate(window);
            batch.reverse();
            state.releasing = batch;
        };
        state.release(id);
        drop(state);
        self.shared.notify();
        true
    }

    /// Ticks whenever a call opens, is held, goes on or ends.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.shared.changed.subscribe()
    }

    /// The calls refused so far, each named `METHOD url`.
    pub fn refused(&self) -> Vec<String> {
        self.shared.lock().report.refused.clone()
    }

    /// The entries of the test's tape that calls were given so far.
    pub fn from_tape(&self) -> Vec<usize> {
        let state = self.shared.lock();
        state.from_tape.iter().map(|given| given.entry).collect()
    }

    /// The calls so far that differ from the taped ones whose answers they
    /// were given, each `METHOD url (how)`.
    pub fn unrecorded(&self) -> Vec<String> {
        let state = self.shared.lock();
        let differ = state.from_tape.iter().filter_map(|given| {
            let (request, how) = (&given.request, given.differs.as_ref()?);
            Some(format!("{} {} ({how})", request.method, request.url))
        });
        differ.collect()
    }

    /// Sets the origin of the app whose page this runs behind: a taped call
    /// that named it is compared as if it named this one.
    pub(crate) fn set_app_origin(&self, app: &str) {
        self.shared.lock().gate.set_app_origin(app);
    }

    /// The same after the first `seen`, each with what its call asked.
    pub fn asked_of_tape(&self, seen: usize) -> Vec<(usize, TapeRequest)> {
        let state = self.shared.lock();
        let given = state.from_tape.iter().skip(seen);
        let named = |mut request: TapeRequest| {
            let addresses = self.addresses();
            let name = |text: &mut String| {
                if let Cow::Owned(named) = addresses.named_text(text) {
                    *text = named;
                }
            };
            name(&mut request.url);
            if request.encoding.is_none() {
                request.body.iter_mut().for_each(name);
            }
            for value in request.headers.iter_mut().flat_map(|h| h.values_mut()) {
                match value {
                    HeaderValue::One(one) => name(one),
                    HeaderValue::Many(many) => many.iter_mut().for_each(name),
                }
            }
            request
        };
        given.map(|g| (g.entry, named(g.request.clone()))).collect()
    }

    /// The place on the tape of a request asked now, among the calls this
    /// gate tapes.
    pub(crate) fn place(&self) -> u64 {
        let mut state = self.shared.lock();
        state.calls += 1;
        state.calls
    }

    /// Adds what a page asked of others than the slice to the recording,
    /// each at the place it was given.
    pub(crate) fn tape(&self, page: Vec<(u64, TapeRequest, Option<TapeEntry>)>) {
        let mut state = self.shared.lock();
        if !state.taken {
            let slots = page
                .into_iter()
                .map(|(at, asked, entry)| (at, (asked, entry)));
            state.slots.extend(slots);
        }
    }

    /// In record mode, ends the recording and gives it: what the services
    /// ask as they are told to stop is not on it. `None` when Spul failed
    /// one of the calls, so the recording lacks what the test needed.
    pub fn take_recorded(&self) -> Option<Recorded> {
        let mut state = self.shared.lock();
        let recorded = state.take_recorded();
        state.report.tool_errors.is_empty().then_some(recorded)
    }

    /// Spul's own failures so far.
    pub fn tool_errors(&self) -> Vec<String> {
        self.shared.lock().report.tool_errors.clone()
    }

    /// Those of them that say why a call went without its answer, each named
    /// `METHOD url`. What the app has done since says nothing about it.
    pub fn unanswered(&self) -> Vec<String> {
        self.shared.lock().unanswered.clone()
    }

    /// Stops the gate, ending the calls still under way, and says what it
    /// did. No step is told after it returns. Stop the services first: a
    /// call made after this finds nothing listening.
    pub async fn stop(mut self) -> Report {
        self.stopping.send_replace(true);
        for listener in self.listeners.drain(..) {
            let _ = listener.await;
        }
        let mut state = self.shared.lock();
        let recorded = state.take_recorded();
        let mut report = std::mem::take(&mut state.report);
        report.recorded = recorded.entries;
        report.incomplete = recorded.incomplete;
        report
    }
}

/// Refuses a fault that names a side nothing declares: it would never
/// happen, and the test would pass without it.
fn check_faults(options: &Options) -> ToolResult<()> {
    for (index, fault) in options.world.faults.iter().flatten().enumerate() {
        let sides: Vec<&String> = match fault {
            Fault::Partition { between, .. } => between.iter().collect(),
            Fault::Latency { matches, .. }
            | Fault::Answer { matches, .. }
            | Fault::Drop { matches, .. }
            | Fault::Reorder { matches, .. } => matches.from.iter().collect(),
        };
        let known = |side: &str| side == BROWSER || options.services.contains_key(side);
        if let Some(problem) = fault.problem() {
            return Err(ToolError::Internal(format!(
                "spul.toml: fault {index} of the test's world: {problem}"
            )));
        }
        if let Some(side) = sides.into_iter().find(|side| !known(side)) {
            return Err(ToolError::Internal(format!(
                "spul.toml: fault {index} of the test's world names {side:?}, which is neither \
                 browser nor a service in [services]"
            )));
        }
    }
    Ok(())
}

/// Checks that HTTP can carry a request, and returns its headers as it
/// does. What is wrong with it is the caller's mistake.
pub fn check_request(
    method: &str,
    path: &str,
    headers: &[(String, String)],
) -> Result<HeaderMap, String> {
    let bad = |what: String| format!("{what} is not one HTTP can carry");
    if path.parse::<hyper::Uri>().is_err() || !path.starts_with('/') {
        return Err(bad(format!("the path {path:?}")));
    }
    if hyper::Method::from_bytes(method.as_bytes()).is_err() {
        return Err(bad(format!("the method {method:?}")));
    }
    let mut out = HeaderMap::new();
    for (name, value) in headers {
        let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HttpValue::from_str(value),
        ) else {
            return Err(bad(format!("the header {name:?}: {value:?}")));
        };
        out.append(name, value);
    }
    Ok(out)
}

/// Serves each connection with `serve` until told to stop, and then ends
/// those under way.
async fn accept<S>(
    listener: TcpListener,
    serve: impl Fn(TcpStream) -> S,
    mut stopping: watch::Receiver<bool>,
) where
    S: std::future::Future<Output = ()> + Send + 'static,
{
    let mut calls = tokio::task::JoinSet::new();
    loop {
        let stream = tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => stream,
                // Out of file descriptors, say: try again shortly.
                Err(_) => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            },
            Some(_) = calls.join_next() => continue,
            // The guard it gives must not live across an await.
            () = async { drop(stopping.wait_for(|stop| *stop).await) } => break,
        };
        calls.spawn(serve(stream));
    }
    // Waits until each has ended, so its last step is told by then.
    calls.shutdown().await;
}

/// Serves one connection of a service to another.
async fn called(shared: Arc<Shared>, stream: TcpStream, (from, to): (String, String)) {
    let service = service_fn(|request: Request<Incoming>| {
        let (shared, from, to) = (shared.clone(), from.clone(), Target::service(&to));
        async move { shared.serve(request, from, to, None).await }
    });
    // One call per connection: a client that keeps connections takes a
    // dropped one for a stale one, and tries again by itself, so a test
    // would not see the failure.
    let _ = hyper::server::conn::http1::Builder::new()
        .keep_alive(false)
        .serve_connection(TokioIo::new(stream), service)
        .await;
}

/// The body of each answer.
type Body = Full<Bytes>;

/// What a call is to.
struct Target {
    /// The service, or another host with its port.
    to: String,
    /// The start of the URLs its calls are named by.
    base: String,
    /// Set for another host.
    outside: Option<Host>,
}

impl Target {
    fn service(name: &str) -> Target {
        Target {
            to: name.to_owned(),
            base: format!("http://{name}"),
            outside: None,
        }
    }

    fn url(&self, path: &str) -> String {
        // `OPTIONS *` asks of no path.
        let slash = if path.starts_with('/') { "" } else { "/" };
        format!("{}{slash}{path}", self.base)
    }
}

/// One request, as the gate passes it on.
struct Asked {
    /// The host it is for, when that is no service.
    outside: Option<Host>,
    /// The `Host` its service hears; its own address when `None`.
    host: Option<HttpValue>,
    to: String,
    method: String,
    path: String,
    headers: HeaderMap,
    body: Bytes,
}

impl Shared {
    fn in_slice(&self, service: &str) -> bool {
        self.options
            .services
            .get(service)
            .is_some_and(|s| s.in_slice)
    }

    async fn serve(
        &self,
        request: Request<Incoming>,
        from: String,
        target: Target,
        opening: Option<outside::Opening>,
    ) -> Result<Response<Body>, Closed> {
        let (parts, body) = request.into_parts();
        let path = parts
            .uri
            .path_and_query()
            .map_or("/", |p| p.as_str())
            .to_owned();
        let method = parts.method.as_str().to_owned();
        let origin = called_by(&from, &parts.headers);
        let socket = target.outside.is_some() && wants_websocket(&parts.headers);
        let mut url = target.url(&path);
        if socket {
            // As a browser names one.
            url = url.replacen("http", "ws", 1);
        }
        // Open from its first byte, so settling waits for a slow upload.
        let mut call = Call::open(self, &from, &target.to, &method, url, origin);
        drop(opening);
        let (body, too_long) = match Limited::new(body, MAX_BODY).collect().await {
            Ok(body) => (body.to_bytes(), false),
            Err(e) if e.is::<http_body_util::LengthLimitError>() => (Bytes::new(), true),
            // A caller that left before its request was whole asked nothing.
            Err(_) => return Err(Closed),
        };
        let mut headers = parts.headers;
        // So that answers are recorded, and taped, as text.
        headers.remove("accept-encoding");
        let outside = target.outside.is_some();
        let asked = Asked {
            host: headers.get("host").cloned().filter(|_| outside),
            outside: target.outside,
            to: target.to,
            method,
            path,
            headers,
            body,
        };
        if too_long {
            let _ = call.asked(&asked, None, |_| Ok(Decision::Open));
            call.tool_error(&format!("the request's body is over {MAX_BODY} bytes"));
            return Err(Closed);
        }
        self.sink.calling(&from).await;
        let in_slice = self.in_slice(&asked.to);
        let recording = self.options.mode == Mode::Record;
        let url = call.base.url.clone();
        let decision = call.asked(&asked, None, |gate| {
            if socket && !gate.is_open() {
                return Ok(Decision::Refused);
            }
            if !in_slice {
                let sent = taped_request(&asked, &url);
                return gate.decide_sent(&asked.method, &url, false, Some(&sent));
            }
            // It answers for itself, and the tape keeps the answer, unless
            // something else gives it in replay.
            let kept = recording && gate.decide(&asked.method, &url)? == Decision::Record;
            Ok(if kept {
                Decision::Record
            } else {
                Decision::Open
            })
        });
        if let Some(ending) = call.faults.ending {
            // Nothing went wrong with Spul or the service: the test asked.
            call.failed(&ending.to_string());
            return Err(Closed);
        }
        let decision = match decision {
            Ok(decision) => decision,
            Err(e) => {
                call.tool_error(&e.to_string());
                return Err(Closed);
            }
        };
        let given = |answer: Result<Answer, String>| answer.map_err(Trouble::Spul);
        let by_fault = call.given(&asked.method).map(given);
        let faulted = by_fault.is_some();
        let (answer, by) = match (by_fault, decision) {
            (Some(answer), _) => (answer, None),
            (None, Decision::Refused) => {
                call.refused();
                return Err(Closed);
            }
            (None, Decision::Fixture { name, fixture }) => (
                given(fixture_answer(&self.options.root, &fixture)),
                Some(AnsweredBy::Fixture { name }),
            ),
            (None, Decision::Tape { entry, differs }) => {
                let by = AnsweredBy::Tape {
                    tape: self.options.tape_path.clone().unwrap_or_default(),
                    entry: entry as u64,
                };
                call.differs = differs.clone().map(|how| (by.clone(), how));
                self.lock().from_tape.push(FromTape {
                    entry,
                    request: taped_request(&asked, &url),
                    differs,
                });
                let tape = self.options.tape.as_ref().expect("a tape decision has one");
                (given(taped_answer(&tape.entries[entry])), Some(by))
            }
            (None, Decision::PassThrough { host }) => (
                self.forward(&asked).await,
                Some(AnsweredBy::PassThrough { host }),
            ),
            (None, Decision::Record) if !in_slice && !outside => {
                call.tool_error(&format!(
                    "the slice does not run {}, so nothing says which code answers: record the \
                     tape in a slice that runs it",
                    asked.to
                ));
                return Err(Closed);
            }
            (None, Decision::Open | Decision::Record) => (self.forward(&asked).await, None),
        };
        if in_slice && !faulted {
            self.answering(&asked.to, &answer).await;
        }
        match answer {
            Ok(answer) => {
                call.hold(&asked).await;
                call.answered(&answer, by);
                Ok(respond(&asked.method, answer))
            }
            Err(Trouble::Service(failure)) => {
                call.failed(&failure.to_string());
                Err(Closed)
            }
            Err(Trouble::Outside(why)) => {
                call.failed(&why);
                Err(Closed)
            }
            Err(Trouble::Spul(why)) => {
                call.tool_error(&why);
                Err(Closed)
            }
        }
    }

    /// Lets the sink hear what `service` did before a call to it ends.
    async fn answering(&self, service: &str, answer: &Result<Answer, Trouble>) {
        let open = {
            let state = self.lock();
            // One held was answered already, and the service has yet to
            // hear one that waits its turn.
            let open = state.open.values();
            let open = open.filter(|c| c.held.is_none() && !c.queued);
            open.filter(|c| c.to == service).count()
        };
        self.sink.answering(service, open).await;
        if matches!(answer, Err(Trouble::Service(Failure::Reset))) {
            self.sink.lost(service).await;
        }
    }

    /// Asks the real service, on its port, or the real host.
    async fn forward(&self, asked: &Asked) -> Result<Answer, Trouble> {
        if let Some(host) = &asked.outside {
            return self.outside().forward(asked, host).await;
        }
        const REFUSED: Trouble = Trouble::Service(Failure::Refused);
        let service = self.options.services.get(&asked.to).ok_or(REFUSED)?;
        let port = service.port;
        let stream = connect(port).await.ok_or(REFUSED)?;
        let mut headers = HeaderMap::new();
        let own = || match service.given {
            true => HttpValue::from_str(&asked.to).ok(),
            false => HttpValue::from_str(&format!("localhost:{port}")).ok(),
        };
        if let Some(host) = asked.host.clone().or_else(own) {
            headers.insert("host", host);
        }
        let reset = |_| Trouble::Service(Failure::Reset);
        exchange(stream, asked, &asked.path, headers, reset).await
    }
}

/// Sends a request over `stream` and reads its whole answer. `headers` go
/// with the request's own, and `failed` says what an error of the
/// connection is.
async fn exchange(
    stream: impl Io + 'static,
    asked: &Asked,
    uri: &str,
    headers: HeaderMap,
    failed: impl Fn(hyper::Error) -> Trouble,
) -> Result<Answer, Trouble> {
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(&failed)?;
    // Ends with the call: dropped, it closes the connection.
    let _connection = AbortOnDrop(tokio::spawn(async move {
        let _ = connection.await;
    }));
    let mut request = Request::builder()
        .method(asked.method.as_str())
        .uri(uri)
        .body(Full::new(asked.body.clone()))
        .map_err(|e| Trouble::Spul(format!("cannot pass the request on: {e}")))?;
    let sent = request.headers_mut();
    for (name, value) in &asked.headers {
        if !HOP_HEADERS.contains(&name.as_str()) {
            sent.append(name.clone(), value.clone());
        }
    }
    sent.extend(headers);
    sent.insert("connection", HttpValue::from_static("close"));
    let response = sender.send_request(request).await.map_err(&failed)?;
    let (parts, body) = response.into_parts();
    let body = match Limited::new(body, MAX_BODY).collect().await {
        Ok(body) => body.to_bytes(),
        Err(e) if e.is::<http_body_util::LengthLimitError>() => {
            return Err(Trouble::Spul(format!(
                "the response's body is over {MAX_BODY} bytes"
            )))
        }
        Err(e) => {
            return Err(match e.downcast::<hyper::Error>() {
                Ok(e) => failed(*e),
                Err(e) => Trouble::Spul(format!("cannot read the response: {e}")),
            })
        }
    };
    Ok(Answer {
        status: parts.status.as_u16(),
        headers: parts.headers,
        body,
    })
}

/// Who makes a call: the service `from`, in the trace its headers name.
fn called_by(from: &str, headers: &HeaderMap) -> Origin {
    let traced = headers.get("traceparent").and_then(trace_and_span);
    let (trace_id, span_id) = traced.unzip();
    Origin {
        trace_id,
        span_id,
        ..Origin::process(format!("service:{from}"))
    }
}

/// Whether a request asks to go on as a WebSocket.
fn wants_websocket(headers: &HeaderMap) -> bool {
    let upgrade = headers.get("upgrade").and_then(|v| v.to_str().ok());
    upgrade.is_some_and(|to| to.eq_ignore_ascii_case("websocket"))
}

struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// A connection to `port` on the loopback, IPv4 or IPv6.
async fn connect(port: u16) -> Option<TcpStream> {
    for host in [
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
    ] {
        if let Ok(stream) = TcpStream::connect((host, port)).await {
            return Some(stream);
        }
    }
    None
}

/// A call under way: open until it is ended. Dropped before that, its
/// caller went away without waiting for the answer.
struct Call<'a> {
    shared: &'a Shared,
    id: u64,
    /// The step's fields that every step of the call repeats.
    base: Step,
    to: String,
    faults: Applied,
    /// The entry of the tape that answers it and how it differs from that
    /// one's request, if it does.
    differs: Option<(AnsweredBy, String)>,
    /// Whether its request step has been told.
    asked: bool,
    ended: bool,
}

impl<'a> Call<'a> {
    /// Opens a call, once its caller has begun to ask.
    fn open(
        shared: &'a Shared,
        from: &str,
        to: &str,
        method: &str,
        url: String,
        origin: Origin,
    ) -> Call<'a> {
        let mut state = shared.lock();
        state.calls += 1;
        let id = state.calls;
        let base = Step {
            phase: NetworkPhase::Request,
            request: format!("w{id}"),
            origin,
            method: method.to_owned(),
            url: url.clone(),
            status: None,
            mime_type: None,
            error: None,
            answered_by: None,
            differs: None,
            periodic: state.gate.is_poll(method, &url),
            faults: Vec::new(),
            body: None,
        };
        let open = OpenCall {
            request: base.request.clone(),
            from: from.to_owned(),
            to: to.to_owned(),
            method: method.to_owned(),
            url,
            periodic: base.periodic,
            trace_id: base.origin.trace_id.clone(),
            held: None,
            queued: from == BROWSER && !base.periodic,
            redirected: false,
            key: None,
            given_up: false,
        };
        state.open.insert(id, open);
        drop(state);
        shared.notify();
        Call {
            shared,
            id,
            base,
            to: to.to_owned(),
            faults: Applied::default(),
            differs: None,
            asked: false,
            ended: false,
        }
    }

    /// Its whole request is here: tells the request step and decides what
    /// answers it, at once, so that calls are recorded and answered from
    /// the tape in one order. It is taped under its own URL, or `taped_as`.
    fn asked(
        &mut self,
        asked: &Asked,
        taped_as: Option<String>,
        decide: impl FnOnce(&mut Gate) -> Result<Decision, crate::WorldError>,
    ) -> Result<Decision, crate::WorldError> {
        self.asked = true;
        let mut state = self.shared.lock();
        let from = state.open.get(&self.id).map(|c| c.from.clone());
        // Faults are between services: a request a test sends in meets none,
        // and a page's has met its own (see `ServiceGate::page_meets`).
        if let Some(from) = from.filter(|from| from != EDGE && from != BROWSER) {
            let (method, url) = (&self.base.method, &self.base.url);
            self.faults = state.faults.apply(&from, &self.to, method, &[url]);
            self.base.faults.clone_from(&self.faults.refs);
        }
        self.shared.tell(Step {
            body: self.shared.kept(&asked.body, &asked.headers),
            ..self.base.clone()
        });
        if self.faults.ending.is_some() || self.faults.answer.is_some() {
            // It never reaches what would answer it, so it uses up no entry
            // of the tape and is not refused.
            return Ok(Decision::Open);
        }
        let decision = decide(&mut state.gate)?;
        // A tape keeps what the services do, not what a test did to them.
        if decision == Decision::Record && self.base.faults.is_empty() && !state.taken {
            let url = taped_as.as_ref().unwrap_or(&self.base.url);
            let request = taped_request(asked, url);
            state.slots.insert(self.id, (request, None));
        }
        Ok(decision)
    }

    /// The answer its faults give it, if they do.
    fn given(&self, method: &str) -> Option<Result<Answer, String>> {
        given_by(&self.shared.lock().faults, &self.faults, method)
    }

    /// Keeps the answer back for as long as the call's faults say.
    async fn hold(&self, asked: &Asked) {
        let latency = self.faults.latency_ms;
        if latency > 0 {
            let now = self.shared.lock().now_ms;
            match now {
                Some(now) => self.wait(asked, Held::Until(now + latency as f64)).await,
                None => tokio::time::sleep(Duration::from_millis(latency)).await,
            }
        }
        if let Some(index) = self.faults.reorder {
            self.wait(asked, Held::Turn(index)).await;
        }
    }

    async fn wait(&self, asked: &Asked, held: Held) {
        let (go, going) = oneshot::channel();
        let body = base64::engine::general_purpose::STANDARD.encode(&asked.body);
        let from = &self.base.origin.process;
        let what = format!("{from} {} {} {body}", self.base.method, self.base.url);
        {
            let mut state = self.shared.lock();
            state.holding.insert(self.id, (what, go));
            if let Some(call) = state.open.get_mut(&self.id) {
                call.held = Some(held);
            }
        }
        self.shared.notify();
        let _ = going.await;
    }

    fn end(&mut self, step: Step, then: impl FnOnce(&mut State)) {
        self.ended = true;
        let mut state = self.shared.lock();
        state.open.remove(&self.id);
        state.holding.remove(&self.id);
        self.shared.tell(step);
        then(&mut state);
        drop(state);
        self.shared.notify();
    }

    fn answered(mut self, answer: &Answer, by: Option<AnsweredBy>) {
        let by_service = by.is_none();
        let step = Step {
            phase: NetworkPhase::Response,
            status: Some(answer.status),
            mime_type: answer
                .headers
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .map(|v| v.split(';').next().unwrap_or_default().trim().to_owned()),
            answered_by: by,
            differs: self.differs.take().map(|(_, how)| how),
            body: self.shared.kept(&answer.body, &answer.headers),
            ..self.base.clone()
        };
        // Only the slice's code is known: an answer from a service outside
        // it cannot say which code gave it.
        let options = &self.shared.options;
        let live = by_service && self.shared.in_slice(&self.to);
        let provenance = options
            .code
            .as_ref()
            .filter(|_| live)
            .map(|code| TapeProvenance {
                service: self.to.clone(),
                code: code.clone(),
                status: TapeStatus::Provisional,
                accepted_by: None,
            });
        let unknown = live && options.code.is_none();
        let name = format!("{} {}", self.base.method, self.base.url);
        let id = self.id;
        self.end(step, |state| {
            if let Some((request, entry)) = state.slots.get_mut(&id) {
                *entry = Some(TapeEntry {
                    provenance,
                    request: request.clone(),
                    response: taped_response(answer),
                });
                if unknown {
                    state.report.tool_errors.push(format!(
                        "{name}: taped without the hash of the code that answered it"
                    ));
                }
            }
        });
    }

    /// Tells the request step of one that is only a connection, which
    /// nothing answers, delays or tapes.
    fn told_request(&mut self) {
        self.asked = true;
        self.shared.tell(self.base.clone());
    }

    /// Ends such a one that was let through, once its answer begins.
    fn opened(mut self, status: u16) {
        let step = Step {
            phase: NetworkPhase::Response,
            status: Some(status),
            ..self.base.clone()
        };
        self.end(step, |_| {});
    }

    fn failed(mut self, why: &str) {
        let step = Step {
            phase: NetworkPhase::Error,
            error: Some(why.to_owned()),
            ..self.base.clone()
        };
        let id = self.id;
        // Not an exchange a tape can replay.
        self.end(step, |state| {
            state.slots.remove(&id);
        });
    }

    fn refused(mut self) {
        let step = Step {
            phase: NetworkPhase::Refused,
            ..self.base.clone()
        };
        let name = format!("{} {}", self.base.method, self.base.url);
        self.end(step, |state| state.report.refused.push(name));
    }

    fn tool_error(mut self, why: &str) {
        let step = Step {
            phase: NetworkPhase::Error,
            error: Some(why.to_owned()),
            ..self.base.clone()
        };
        let error = format!("{} {}: {why}", self.base.method, self.base.url);
        let id = self.id;
        self.end(step, |state| {
            state.slots.remove(&id);
            state.unanswered.push(error.clone());
            state.report.tool_errors.push(error);
        });
    }
}

impl Drop for Call<'_> {
    fn drop(&mut self) {
        if self.ended {
            return;
        }
        if !self.asked {
            self.shared.lock().open.remove(&self.id);
            self.shared.notify();
            return;
        }
        let (answered_by, differs) = self.differs.take().unzip();
        let step = Step {
            phase: NetworkPhase::Error,
            error: Some("the caller gave up waiting for the answer".into()),
            answered_by,
            differs,
            ..self.base.clone()
        };
        self.end(step, |_| {});
    }
}

/// The trace and span ids of a `traceparent` header, when it is a valid one.
fn trace_and_span(header: &HttpValue) -> Option<(String, String)> {
    let text = header.to_str().ok()?.trim().to_ascii_lowercase();
    let mut parts = text.split('-');
    let (version, trace, span) = (parts.next()?, parts.next()?, parts.next()?);
    let hex = |s: &str, len: usize| s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit());
    let valid = hex(version, 2)
        && version != "ff"
        && hex(trace, 32)
        && hex(span, 16)
        && trace.bytes().any(|b| b != b'0');
    valid.then(|| (trace.to_owned(), span.to_owned()))
}

/// The answer that one of `declared` gives a call that met `faults`.
fn given_by(declared: &Faults, faults: &Applied, method: &str) -> Option<Result<Answer, String>> {
    let Fault::Answer {
        status,
        headers,
        body,
        json,
        ..
    } = declared.get(faults.answer?)?
    else {
        return None;
    };
    let pairs = headers.iter().flatten();
    let headers = header_map(pairs.map(|(k, v)| (k.as_str(), v.as_str())));
    Some(headers.map(|mut headers| {
        let body = match json {
            Some(json) => {
                headers
                    .entry("content-type")
                    .or_insert(HttpValue::from_static("application/json"));
                json.to_string()
            }
            None => body.clone().unwrap_or_default(),
        };
        let body = if method.eq_ignore_ascii_case("HEAD") {
            String::new()
        } else {
            body
        };
        Answer {
            status: *status,
            headers,
            body: body.into(),
        }
    }))
}

/// `answer` as the gate gives it to the caller.
fn respond(method: &str, answer: Answer) -> Response<Body> {
    let status = StatusCode::from_u16(answer.status).unwrap_or(StatusCode::BAD_GATEWAY);
    // These say how long a body would be that is not sent.
    let bodiless = method == "HEAD" || answer.status == 304;
    let mut response = Response::new(Full::new(answer.body));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    for (name, value) in &answer.headers {
        if !HOP_HEADERS.contains(&name.as_str()) || (bodiless && name == "content-length") {
            headers.append(name.clone(), value.clone());
        }
    }
    response
}

/// A fixture's response.
fn fixture_answer(root: &Path, fixture: &Fixture) -> Result<Answer, String> {
    let r = &fixture.response;
    if let Some(problem) = r.problem() {
        return Err(problem.into());
    }
    let pairs = r.headers.iter().flatten();
    let mut headers = header_map(pairs.map(|(k, v)| (k.as_str(), v.as_str())))?;
    let body = if let Some(json) = &r.json {
        headers
            .entry("content-type")
            .or_insert(HttpValue::from_static("application/json"));
        Bytes::from(json.to_string())
    } else if let Some(file) = &r.file {
        let path = root.join(file);
        std::fs::read(&path)
            .map_err(|e| format!("fixture file {}: {e}", path.display()))?
            .into()
    } else {
        Bytes::from(r.body.clone().unwrap_or_default())
    };
    Ok(Answer {
        status: r.status.unwrap_or(200),
        headers,
        body,
    })
}

/// A tape entry's response. One that cannot be read is the tape's fault,
/// so Spul's.
fn taped_answer(entry: &TapeEntry) -> Result<Answer, String> {
    let r = &entry.response;
    let pairs = r.headers.iter().flatten().flat_map(|(name, value)| {
        let values = match value {
            HeaderValue::One(v) => std::slice::from_ref(v),
            HeaderValue::Many(vs) => vs,
        };
        values.iter().map(move |v| (name.as_str(), v.as_str()))
    });
    let headers = header_map(pairs)?;
    let body = crate::tape::body(r.body.as_deref(), r.encoding)?.into();
    Ok(Answer {
        status: r.status,
        headers,
        body,
    })
}

fn header_map<'h>(pairs: impl Iterator<Item = (&'h str, &'h str)>) -> Result<HeaderMap, String> {
    let mut headers = HeaderMap::new();
    for (name, value) in pairs {
        match (
            HeaderName::from_bytes(name.as_bytes()),
            HttpValue::from_str(value),
        ) {
            (Ok(name), Ok(value)) => headers.append(name, value),
            _ => return Err(format!("{name:?}: {value:?} is not a header")),
        };
    }
    Ok(headers)
}

/// A request as a tape keeps it: of its headers, only what shapes the
/// answer.
fn taped_request(asked: &Asked, url: &str) -> TapeRequest {
    let headers = tape_headers(&asked.headers, |k| k == "content-type" || k == "accept");
    let (body, encoding) = tape_body(&asked.body);
    TapeRequest {
        method: asked.method.clone(),
        url: url.to_owned(),
        headers,
        body,
        encoding,
    }
}

fn taped_response(answer: &Answer) -> TapeResponse {
    let headers = tape_headers(&answer.headers, |k| !HOP_HEADERS.contains(&k));
    let (body, encoding) = tape_body(&answer.body);
    TapeResponse {
        status: answer.status,
        headers,
        body,
        encoding,
    }
}

fn tape_headers(headers: &HeaderMap, keep: impl Fn(&str) -> bool) -> Option<TapeHeaders> {
    let mut out = TapeHeaders::new();
    for (name, value) in headers.iter().filter(|(k, _)| keep(k.as_str())) {
        let name = name.as_str();
        // A tape is JSON text, so a value in another encoding is read as
        // UTF-8 as far as it goes.
        let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
        let all = match out.remove(name) {
            None => HeaderValue::One(value),
            Some(HeaderValue::One(first)) => HeaderValue::Many(vec![first, value]),
            Some(HeaderValue::Many(mut all)) => {
                all.push(value);
                HeaderValue::Many(all)
            }
        };
        out.insert(name.to_owned(), all);
    }
    (!out.is_empty()).then_some(out)
}

/// A body as a tape keeps it: UTF-8 text when it is, else base64.
pub(crate) fn tape_body(body: &Bytes) -> (Option<String>, Option<BodyEncoding>) {
    if body.is_empty() {
        return (None, None);
    }
    match std::str::from_utf8(body) {
        Ok(text) => (Some(text.to_owned()), None),
        Err(_) => (
            Some(base64::engine::general_purpose::STANDARD.encode(body)),
            Some(BodyEncoding::Base64),
        ),
    }
}
