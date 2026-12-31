//! The BiDi endpoint: rung 1 of the adoption ladder.
//!
//! An existing WebDriver BiDi client connects to Spul instead of to a
//! browser. A client that starts its session over classic WebDriver HTTP,
//! as WebdriverIO does, is served on the same port (see `classic.rs`).
//! A client that speaks only BiDi connects to `ws://<addr>/session`. Each connection gets its own daemon-owned browser; the client's
//! commands and the browser's replies and events pass through unchanged,
//! and the session is recorded as a timeline run:
//!
//! - each client command is an action event,
//!   `{source: "bidi", command, id, params}`, and its reply another,
//!   `{source: "bidi", reply_to, ok}` (plus `error` and `message` when it
//!   failed). Events that follow carry the cause `bidi-<id>`;
//! - network and log events, through [`crate::record::Recorder`], whether
//!   or not the client subscribed to them. The client only receives the
//!   events it subscribed to;
//! - a frame after each command that changes what is on screen
//!   (navigate, reload, history traversal, input).
//!
//! Only clients on this machine are served: requests with a non-local
//! `Origin` or `Host` are refused, so a web page cannot start a browser.
//!
//! Runs through the endpoint have no probe, so they declare `wall-clock`
//! and `no-probe` nondeterminism.

use std::{
    collections::HashMap,
    convert::Infallible,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

use hyper::{body::Incoming, header, upgrade::Upgraded, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use tokio_tungstenite::{
    tungstenite::{handshake::derive_accept_key, protocol::Role},
    WebSocketStream,
};

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use spul_protocol::{timeline::Stream, tool::ToolResult};
use spul_timeline::TimelineWriter;
use tokio::{
    net::TcpListener,
    sync::{broadcast, mpsc},
    task::{JoinHandle, JoinSet},
    time::timeout,
};
use tokio_tungstenite::tungstenite::Message;

use crate::{
    bidi::{BidiClient, BidiError, BidiEvent},
    browser::{
        first_tab, internal, start_bidi_server, with_a_named_tab, BidiServer, BrowserGuard,
        BrowserKind, LaunchOptions, SESSION_START,
    },
    classic::{json_response, session_id, Body, Classic},
    record::{self, Recorder},
    server::Browsers,
};

/// A client's WebSocket, after the HTTP upgrade.
pub(crate) type Socket = WebSocketStream<TokioIo<Upgraded>>;

/// Makes the timeline writer for each new session.
pub type Timelines = Arc<dyn Fn() -> ToolResult<Arc<dyn TimelineWriter>> + Send + Sync>;

/// Commands after whose success the endpoint records a frame.
const CHANGES_SCREEN: [&str; 4] = [
    "browsingContext.navigate",
    "browsingContext.reload",
    "browsingContext.traverseHistory",
    "input.performActions",
];

/// How long a frame may take; an open dialog can stall a screenshot.
const FRAME: Duration = Duration::from_secs(5);
/// How long ending an abandoned session may take before the browser is killed.
const SESSION_END: Duration = Duration::from_secs(10);

/// Said to a client that asks for a session too late.
pub(crate) const CLOSING: &str = "Spul is stopping";

/// Events Spul follows to know the browsing context tree, so that the
/// client's context-scoped subscriptions also cover child frames.
const TREE_EVENTS: [&str; 2] = [
    "browsingContext.contextCreated",
    "browsingContext.contextDestroyed",
];

/// How long a classic WebDriver session may sit idle before Spul ends
/// it, by default. Selenium Grid's session timeout has the same default.
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(300);

/// How an [`Endpoint`] treats its sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndpointConfig {
    /// A classic WebDriver session with no HTTP command in flight and no
    /// open BiDi socket is ended once it has been idle this long, as if
    /// its client had sent DELETE. Clients that leave without one would
    /// otherwise keep the browser running. `None` never ends idle sessions.
    /// Values under [`MIN_IDLE_TIMEOUT`] are raised to it.
    pub idle_timeout: Option<Duration>,
}

/// The shortest idle timeout, so a session is not ended between two
/// commands that a client sends one after the other.
pub const MIN_IDLE_TIMEOUT: Duration = Duration::from_millis(500);

impl Default for EndpointConfig {
    fn default() -> Self {
        Self {
            idle_timeout: Some(DEFAULT_IDLE_TIMEOUT),
        }
    }
}

/// A listening BiDi endpoint. Dropping it stops accepting connections;
/// sessions already running carry on until their client leaves or, for
/// classic sessions, until they have been idle for the idle timeout.
pub struct Endpoint {
    addr: SocketAddr,
    finished: tokio::sync::Mutex<mpsc::UnboundedReceiver<ToolResult<()>>>,
    accept: JoinHandle<()>,
    shared: Arc<Shared>,
}

/// What became of an endpoint's sessions: see [`Endpoint::close`].
#[derive(Debug, Default)]
pub struct Closed {
    /// How each session's recording went, but for those that
    /// [`Endpoint::next_finished`] gave already.
    pub ended: Vec<ToolResult<()>>,
    /// Why each session asked for over HTTP that could not start did not. One
    /// asked for over BiDi has a recording by then, so it is in `ended`.
    pub refused: Vec<String>,
}

/// Whether new sessions may start, and what has to be over before every
/// session is known to have ended.
#[derive(Debug, Default)]
pub(crate) struct Open {
    closing: tokio::sync::watch::Sender<bool>,
    /// Read for as long as a session is starting or ending, or is one of a
    /// client that speaks only BiDi.
    busy: Arc<tokio::sync::RwLock<()>>,
    refused: Mutex<Vec<String>>,
}

pub(crate) type Working = tokio::sync::OwnedRwLockReadGuard<()>;

impl Open {
    /// Held while a session starts. `None` once the endpoint is closing.
    pub(crate) async fn start(&self) -> Option<Working> {
        let working = self.end().await;
        (!*self.closing.borrow()).then_some(working)
    }

    /// Held while a session ends.
    pub(crate) async fn end(&self) -> Working {
        Arc::clone(&self.busy).read_owned().await
    }

    pub(crate) fn refused(&self, why: String) {
        let mut refused = self.refused.lock().unwrap_or_else(|e| e.into_inner());
        refused.push(why);
    }

    pub(crate) async fn closing(&self) {
        let _ = self.closing.subscribe().wait_for(|closing| *closing).await;
    }
}

impl std::fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Endpoint")
            .field("addr", &self.addr)
            .finish_non_exhaustive()
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        self.accept.abort();
    }
}

impl Endpoint {
    /// Listens on `addr`, such as `127.0.0.1:0`, with the default
    /// [`EndpointConfig`].
    pub async fn bind(
        addr: &str,
        browsers: impl Into<Browsers>,
        timelines: Timelines,
    ) -> ToolResult<Self> {
        Self::bind_with(addr, browsers, timelines, EndpointConfig::default()).await
    }

    /// Like [`Endpoint::bind`], with its configuration.
    pub async fn bind_with(
        addr: &str,
        browsers: impl Into<Browsers>,
        timelines: Timelines,
        config: EndpointConfig,
    ) -> ToolResult<Self> {
        let browsers = browsers.into();
        let listener = TcpListener::bind(addr).await.map_err(internal)?;
        let addr = listener.local_addr().map_err(internal)?;
        let (report, finished) = mpsc::unbounded_channel();
        let open = Arc::new(Open::default());
        let shared = Arc::new(Shared {
            classic: Arc::new(Classic::new(
                browsers.clone(),
                Arc::clone(&timelines),
                addr,
                report.clone(),
                config.idle_timeout.map(|t| t.max(MIN_IDLE_TIMEOUT)),
                Arc::clone(&open),
            )),
            open,
            browsers,
            timelines,
            report,
        });
        let serving = Arc::clone(&shared);
        let accept = tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let shared = Arc::clone(&serving);
                tokio::spawn(async move {
                    let service = hyper::service::service_fn(move |request| {
                        let shared = Arc::clone(&shared);
                        async move { Ok::<_, Infallible>(route(shared, request).await) }
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        // Without it, a request is dropped unseen if its client
                        // left before it was read.
                        .half_close(true)
                        .serve_connection(TokioIo::new(tcp), service)
                        .with_upgrades()
                        .await;
                });
            }
        });
        Ok(Self {
            addr,
            finished: tokio::sync::Mutex::new(finished),
            accept,
            shared,
        })
    }

    /// The address it listens on.
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// The URL a BiDi client connects to: `ws://<addr>/session`.
    pub fn url(&self) -> String {
        format!("ws://{}/session", self.local_addr())
    }

    /// Starts no more sessions and ends those there are, also the ones that are
    /// just starting, as if their clients had left.
    pub async fn close(self) -> Closed {
        let open = &self.shared.open;
        open.closing.send_replace(true);
        // Whatever is starting is in the table by then, or was refused.
        drop(open.busy.write().await);
        self.shared.classic.end_all().await;
        // One that its client had begun to end is over by then too.
        drop(open.busy.write().await);
        let mut finished = self.finished.lock().await;
        let ended = std::iter::from_fn(|| finished.try_recv().ok()).collect();
        let refused = std::mem::take(&mut *open.refused.lock().unwrap_or_else(|e| e.into_inner()));
        Closed { ended, refused }
    }

    /// Waits for the next client session to end and its recording to be
    /// written, and returns how that went.
    pub async fn next_finished(&self) -> ToolResult<()> {
        self.finished
            .lock()
            .await
            .recv()
            .await
            .unwrap_or_else(|| Err(internal("the endpoint stopped")))
    }
}

/// What every connection shares.
struct Shared {
    browsers: Browsers,
    timelines: Timelines,
    report: mpsc::UnboundedSender<ToolResult<()>>,
    classic: Arc<Classic>,
    open: Arc<Open>,
}

/// Sends WebSocket upgrades to the BiDi side and everything else to the
/// classic side.
async fn route(shared: Arc<Shared>, request: Request<Incoming>) -> Response<Body> {
    if let Err(why) = from_this_machine(&request) {
        return refuse(StatusCode::FORBIDDEN, "unknown error", &why);
    }
    let upgrade = request
        .headers()
        .get(header::UPGRADE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("websocket"));
    if !upgrade {
        return shared.classic.handle(request).await;
    }
    let version_13 = request
        .headers()
        .get(header::SEC_WEBSOCKET_VERSION)
        .is_some_and(|v| v.as_bytes() == b"13");
    let key = request.headers().get(header::SEC_WEBSOCKET_KEY).cloned();
    let (Some(key), true, true) = (key, version_13, request.method() == hyper::Method::GET) else {
        return refuse(
            StatusCode::BAD_REQUEST,
            "invalid argument",
            "a WebSocket upgrade needs GET, Sec-WebSocket-Version 13 and a key",
        );
    };
    let path = request.uri().path().to_owned();
    let classic_id = session_id(&path).map(str::to_owned);
    // Claimed before the upgrade, so it cannot be reaped before the
    // socket is attached.
    let claimed = match &classic_id {
        Some(id) => match shared.classic.claim(id) {
            Some(busy) => Some(busy),
            None => {
                return refuse(
                    StatusCode::NOT_FOUND,
                    "invalid session id",
                    "no such session",
                )
            }
        },
        None => None,
    };
    if classic_id.is_none() && path != "/session" {
        return json_response(
            StatusCode::NOT_FOUND,
            json!({"value": {"error": "unknown command", "message": format!("no BiDi endpoint at {path}"), "stacktrace": ""}}),
        );
    }
    tokio::spawn(async move {
        let Ok(upgraded) = hyper::upgrade::on(request).await else {
            return;
        };
        let socket =
            WebSocketStream::from_raw_socket(TokioIo::new(upgraded), Role::Server, None).await;
        match classic_id.zip(claimed) {
            Some((id, busy)) => shared.classic.bidi(busy, &id, socket).await,
            None => {
                if let Some((outcome, _working)) = connection(
                    socket,
                    shared.browsers.clone(),
                    Arc::clone(&shared.timelines),
                    &shared.open,
                )
                .await
                {
                    let _ = shared.report.send(outcome);
                }
            }
        }
    });
    Response::builder()
        .status(StatusCode::SWITCHING_PROTOCOLS)
        .header(header::CONNECTION, "Upgrade")
        .header(header::UPGRADE, "websocket")
        .header(
            header::SEC_WEBSOCKET_ACCEPT,
            derive_accept_key(key.as_bytes()),
        )
        .body(Body::default())
        .expect("a valid response")
}

fn refuse(status: StatusCode, error: &str, message: &str) -> Response<Body> {
    json_response(
        status,
        json!({"value": {"error": error, "message": message, "stacktrace": ""}}),
    )
}

/// Spul starts browsers and runs whatever browser it is told to, so only
/// clients on this machine may use it. A web page can reach a local port
/// too: refuse any request from another origin, and any request whose Host
/// is not this machine, which is what a DNS rebinding page would send.
fn from_this_machine(request: &Request<Incoming>) -> Result<(), String> {
    fn local(host: &str) -> bool {
        let host = host.trim();
        let name = if let Some(rest) = host.strip_prefix('[') {
            rest.split(']').next().unwrap_or_default()
        } else {
            host.rsplit_once(':').map_or(host, |(name, port)| {
                if port.chars().all(|c| c.is_ascii_digit()) {
                    name
                } else {
                    host
                }
            })
        };
        name.eq_ignore_ascii_case("localhost")
            || name
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    }
    let header = |name| {
        request
            .headers()
            .get(name)
            .map(|v| v.to_str().unwrap_or("\u{0}").to_owned())
    };
    if let Some(origin) = header(header::ORIGIN) {
        let host = origin
            .split_once("://")
            .map_or(origin.as_str(), |(_, rest)| rest);
        if !local(host) {
            return Err(format!("requests from {origin} are not allowed"));
        }
    }
    if let Some(host) = header(header::HOST) {
        if !local(&host) {
            return Err(format!("requests for host {host} are not allowed"));
        }
    }
    Ok(())
}

/// A BiDi error reply, as the spec shapes it.
fn error_reply(id: Option<u64>, error: &str, message: &str) -> Message {
    text(json!({"type": "error", "id": id, "error": error, "message": message}))
}

fn text(value: Value) -> Message {
    Message::Text(value.to_string().into())
}

/// One command from the client.
struct Command {
    id: u64,
    method: String,
    params: Value,
}

/// Parses a client message, or says what error to send back.
fn parse(text: &str) -> Result<Command, Message> {
    let value: Value = serde_json::from_str(text)
        .map_err(|e| error_reply(None, "invalid argument", &format!("not JSON: {e}")))?;
    let id = value["id"].as_u64();
    let method = value["method"].as_str();
    match (id, method) {
        (Some(id), Some(method)) => Ok(Command {
            id,
            method: method.to_owned(),
            params: if value["params"].is_null() {
                json!({})
            } else {
                value["params"].clone()
            },
        }),
        _ => Err(error_reply(
            id,
            "invalid argument",
            "a command needs an integer id and a method",
        )),
    }
}

/// Serves one client connection. Returns the session's outcome if one was
/// started, and what to hold until that is reported.
async fn connection(
    socket: Socket,
    browsers: Browsers,
    timelines: Timelines,
    open: &Open,
) -> Option<(ToolResult<()>, Working)> {
    let (mut sink, mut incoming) = socket.split();
    let (to_client, mut outgoing) = mpsc::unbounded_channel::<Message>();
    tokio::spawn(async move {
        while let Some(message) = outgoing.recv().await {
            if sink.send(message).await.is_err() {
                break;
            }
        }
        let _ = sink.close().await;
    });

    // Until the client asks for a session there is no browser.
    let first = loop {
        let message = match incoming.next().await? {
            Ok(Message::Text(message)) => message,
            Ok(Message::Close(_)) | Err(_) => return None,
            Ok(_) => continue,
        };
        match parse(&message) {
            Ok(command) if command.method == "session.new" && command.params.is_object() => {
                break command
            }
            Ok(command) if command.method == "session.new" => {
                let _ = to_client.send(error_reply(
                    Some(command.id),
                    "invalid argument",
                    "session.new params must be an object",
                ));
            }
            Ok(command) if command.method == "session.status" => {
                let _ = to_client.send(text(json!({
                    "type": "success", "id": command.id,
                    "result": {"ready": true, "message": "Spul starts a browser on session.new"},
                })));
            }
            Ok(command) => {
                let _ = to_client.send(error_reply(
                    Some(command.id),
                    "invalid session id",
                    "there is no session yet: send session.new first",
                ));
            }
            Err(reply) => {
                let _ = to_client.send(reply);
            }
        }
    };

    let working = match open.start().await {
        Some(working) => working,
        None => {
            let _ = to_client.send(error_reply(Some(first.id), "session not created", CLOSING));
            return None;
        }
    };
    let Browsers::Here(options) = browsers else {
        let why = "a Grid starts no session over BiDi alone, only over HTTP";
        open.refused(why.into());
        let _ = to_client.send(error_reply(Some(first.id), "session not created", why));
        return None;
    };
    let session = match Session::start(&options, &timelines, &first, &to_client).await {
        Ok(session) => session,
        Err(Failed::Refused { error, message }) => {
            let _ = to_client.send(error_reply(Some(first.id), &error, &message));
            let why = format!("session.new failed with {error}: {message}");
            return Some((Err(internal(why)), working));
        }
        Err(Failed::Tool(e)) => {
            let _ = to_client.send(error_reply(
                Some(first.id),
                "session not created",
                &e.to_string(),
            ));
            return Some((Err(e), working));
        }
    };
    Some((session.run(incoming, open).await, working))
}

/// Why a session could not start: the browser refused it (passed to the client
/// as is) or Spul failed.
enum Failed {
    Refused { error: String, message: String },
    Tool(spul_protocol::tool::ToolError),
}

impl From<spul_protocol::tool::ToolError> for Failed {
    fn from(e: spul_protocol::tool::ToolError) -> Self {
        Failed::Tool(e)
    }
}

impl From<BidiError> for Failed {
    fn from(e: BidiError) -> Self {
        match e {
            BidiError::Command { error, message, .. } => Failed::Refused { error, message },
            e => Failed::Tool(e.into()),
        }
    }
}

/// Spul's own subscriptions: what it records, and the context tree.
async fn subscribe_spul(bidi: &BidiClient) -> Result<(), BidiError> {
    record::subscribe_everywhere(bidi)
        .await
        .map_err(|e| BidiError::Transport(e.to_string()))?;
    bidi.command("session.subscribe", json!({"events": TREE_EVENTS}))
        .await?;
    Ok(())
}

/// A client's BiDi session and the browser behind it.
struct Session {
    bidi: Arc<BidiClient>,
    recorder: Arc<Recorder>,
    subscriptions: Arc<Mutex<Subscriptions>>,
    /// Replies to the client, sent in order with the events before them.
    replies: mpsc::UnboundedSender<Message>,
    forward: JoinHandle<()>,
    // Field order matters: the browser is stopped before its driver.
    browser: BrowserGuard,
    server: BidiServer,
}

/// A browser that has answered `session.new`, before the client hears of it.
struct Started {
    bidi: Arc<BidiClient>,
    /// What it tells the client, and the recorder, from before it was asked.
    events: broadcast::Receiver<BidiEvent>,
    recorded: broadcast::Receiver<BidiEvent>,
    /// The answer.
    result: Result<Value, BidiError>,
    // Field order matters: the browser is stopped before its driver.
    browser: BrowserGuard,
    server: BidiServer,
}

impl Started {
    /// Starts a browser and passes `new` on to it. `None`, with the browser
    /// stopped again, for a Firefox whose tab has no id: see [`first_tab`].
    async fn once(options: &LaunchOptions, new: &Command) -> Result<Option<Self>, Failed> {
        let mut server = start_bidi_server(options).await?;
        let bidi = Arc::new(BidiClient::connect(&server.url).await?);
        let events = bidi.events();
        let recorded = bidi.events();

        let mut params = new.params.clone();
        options.apply(&mut params["capabilities"]);
        server.keep_profile(&mut params["capabilities"]);
        let result = timeout(SESSION_START, bidi.command_unbounded("session.new", params))
            .await
            .unwrap_or_else(|_| {
                Err(BidiError::Transport(format!(
                    "{} did not start in time",
                    options.browser
                )))
            });
        let browser =
            BrowserGuard::for_session_on(&server, result.as_ref().unwrap_or(&Value::Null));
        // Only Firefox does this, so no other browser is asked. What else may
        // be wrong with the tab is for the client to see.
        let named = options.browser != BrowserKind::Firefox
            || result.is_err()
            || !matches!(first_tab(&bidi, options.browser).await, Ok(None));
        if !named {
            browser.stop().await;
            server.stop().await;
            return Ok(None);
        }
        Ok(Some(Self {
            bidi,
            events,
            recorded,
            result,
            browser,
            server,
        }))
    }
}

impl Session {
    async fn start(
        options: &LaunchOptions,
        timelines: &Timelines,
        new: &Command,
        to_client: &mpsc::UnboundedSender<Message>,
    ) -> Result<Self, Failed> {
        let writer = timelines()?;
        writer.declare_nondeterminism("wall-clock")?;
        writer.declare_nondeterminism("no-probe")?;
        // The client asks once and is answered once, however many browsers
        // that takes, so this is recorded here and not for each browser.
        let by = cause(new.id);
        let record = |body| writer.append(Stream::Action, Some(&by), body);
        record(
            json!({"source": "bidi", "command": new.method, "id": new.id, "params": new.params}),
        )?;
        let started = with_a_named_tab(options.browser, || Started::once(options, new)).await;
        if let Err(Failed::Tool(e)) = &started {
            record(reply_body(
                new.id,
                &Err(BidiError::Transport(e.to_string())),
            ))?;
        }
        // The server comes first here: what comes last is dropped first, and
        // that has to be the browser.
        let Started {
            server,
            browser,
            bidi,
            events,
            recorded,
            result,
        } = started?;
        record(reply_body(new.id, &result))?;
        let mut result = result?;
        let recorder = Recorder::start(recorded, writer);
        recorder.set_cause(Some(by)).await;
        timeout(SESSION_START, subscribe_spul(&bidi))
            .await
            .unwrap_or_else(|_| Err(BidiError::Transport("subscribing took too long".into())))?;
        // The browser's own socket would let the client bypass Spul.
        if let Some(caps) = result["capabilities"].as_object_mut() {
            caps.remove("webSocketUrl");
        }
        let _ = to_client.send(text(
            json!({"type": "success", "id": new.id, "result": result}),
        ));

        let subscriptions = Arc::new(Mutex::new(Subscriptions::default()));
        let (replies, ordered) = mpsc::unbounded_channel();
        let forward = tokio::spawn(forward(
            events,
            ordered,
            Arc::clone(&subscriptions),
            to_client.clone(),
        ));
        Ok(Self {
            bidi,
            recorder: Arc::new(recorder),
            subscriptions,
            replies,
            forward,
            browser,
            server,
        })
    }

    /// Passes commands through until the client ends the session or
    /// leaves, or the browser goes away, then finishes the recording.
    async fn run(
        mut self,
        mut incoming: futures_util::stream::SplitStream<Socket>,
        open: &Open,
    ) -> ToolResult<()> {
        let mut commands = JoinSet::new();
        let mut ended = false;
        loop {
            let message = tokio::select! {
                message = incoming.next() => message,
                _ = self.bidi.closed() => break,
                () = open.closing() => break,
            };
            let text = match message {
                Some(Ok(Message::Text(text))) => text,
                Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                Some(Ok(_)) => continue,
            };
            let command = match parse(&text) {
                Ok(command) => command,
                Err(reply) => {
                    let _ = self.replies.send(reply);
                    continue;
                }
            };
            self.recorder.set_cause(Some(cause(command.id))).await;
            self.recorder
                .action(json!({
                    "source": "bidi", "command": command.method,
                    "id": command.id, "params": command.params,
                }))
                .await?;
            let ending = command.method == "session.end";
            commands.spawn(pass_through(
                command,
                Arc::clone(&self.bidi),
                Arc::clone(&self.recorder),
                Arc::clone(&self.subscriptions),
                self.replies.clone(),
            ));
            if ending {
                // Wait for every reply, including session.end's, then stop.
                while let Some(done) = commands.join_next().await {
                    ended |= done.unwrap_or(false);
                }
                break;
            }
        }
        if !ended {
            // The client left, or the browser went away, without ending the
            // session. Commands still in flight may never finish.
            ended = matches!(
                timeout(SESSION_END, self.bidi.command("session.end", json!({}))).await,
                Ok(Ok(_))
            );
            commands.abort_all();
        }
        while commands.join_next().await.is_some() {}
        if ended {
            self.browser.disarm();
        }
        self.server.stop().await;
        // Closing the reply channel lets the forwarder flush and close the
        // client's socket.
        drop(self.replies);
        let _ = (&mut self.forward).await;
        self.recorder.stop().await
    }
}

/// Sends one command upstream, records its reply, takes a frame if it
/// changed the screen, and queues the reply for the client. Returns
/// whether it ended the session.
async fn pass_through(
    command: Command,
    bidi: Arc<BidiClient>,
    recorder: Arc<Recorder>,
    subscriptions: Arc<Mutex<Subscriptions>>,
    replies: mpsc::UnboundedSender<Message>,
) -> bool {
    let result = bidi
        .command_unbounded(&command.method, command.params.clone())
        .await;
    if let Ok(result) = &result {
        let unsubscribed = {
            let mut subs = subscriptions.lock().unwrap_or_else(|e| e.into_inner());
            match command.method.as_str() {
                "session.subscribe" => subs.add(&command.params, result),
                "session.unsubscribe" => subs.remove(&command.params),
                _ => {}
            }
            command.method == "session.unsubscribe"
        };
        if unsubscribed {
            // The client and Spul share one upstream session, so the
            // client's unsubscribe may have removed what Spul records.
            let _ = subscribe_spul(&bidi).await;
        }
    }
    let _ = recorder
        .action_caused_by(reply_body(command.id, &result), Some(cause(command.id)))
        .await;

    // Take the frame before replying, so that the client cannot end the
    // session or change the page first. Bounded, since a dialog can stall
    // a screenshot.
    if result.is_ok() && CHANGES_SCREEN.contains(&command.method.as_str()) {
        if let Some(context) = command.params["context"].as_str() {
            let shot = timeout(
                FRAME,
                bidi.command(
                    "browsingContext.captureScreenshot",
                    json!({"context": context}),
                ),
            )
            .await;
            if let Some(png) = shot
                .ok()
                .and_then(Result::ok)
                .and_then(|r| r["data"].as_str().map(str::to_owned))
                .and_then(|data| {
                    use base64::Engine as _;
                    base64::engine::general_purpose::STANDARD.decode(data).ok()
                })
            {
                let _ = recorder
                    .frame_caused_by(&png, Some(cause(command.id)))
                    .await;
            }
        }
    }

    let reply = match &result {
        Ok(result) => text(json!({"type": "success", "id": command.id, "result": result})),
        Err(BidiError::Command { error, message, .. }) => {
            error_reply(Some(command.id), error, message)
        }
        Err(e) => error_reply(Some(command.id), "unknown error", &e.to_string()),
    };
    let _ = replies.send(reply);
    command.method == "session.end" && result.is_ok()
}

fn cause(id: u64) -> String {
    format!("bidi-{id}")
}

fn reply_body(id: u64, result: &Result<Value, BidiError>) -> Value {
    match result {
        Ok(_) => json!({"source": "bidi", "reply_to": id, "ok": true}),
        Err(BidiError::Command { error, message, .. }) => {
            json!({"source": "bidi", "reply_to": id, "ok": false, "error": error, "message": message})
        }
        Err(e) => {
            json!({"source": "bidi", "reply_to": id, "ok": false, "error": "unknown error", "message": e.to_string()})
        }
    }
}

/// Sends the client the events it subscribed to, and no others, and its
/// replies. Before a reply it sends every event received before it, so the
/// client sees them in the order the browser sent them.
async fn forward(
    mut events: broadcast::Receiver<BidiEvent>,
    mut replies: mpsc::UnboundedReceiver<Message>,
    subscriptions: Arc<Mutex<Subscriptions>>,
    to_client: mpsc::UnboundedSender<Message>,
) {
    let pass = |event: BidiEvent| {
        let mut subs = subscriptions.lock().unwrap_or_else(|e| e.into_inner());
        subs.observe(&event);
        if subs.wants(&event) {
            let _ = to_client.send(text(
                json!({"type": "event", "method": event.method, "params": event.params}),
            ));
        }
    };
    loop {
        tokio::select! {
            reply = replies.recv() => {
                while let Ok(event) = events.try_recv() {
                    pass(event);
                }
                match reply {
                    Some(reply) => {
                        let _ = to_client.send(reply);
                    }
                    None => return,
                }
            }
            event = events.recv() => match event {
                Ok(event) => pass(event),
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => {
                    while let Some(reply) = replies.recv().await {
                        let _ = to_client.send(reply);
                    }
                    return;
                }
            },
        }
    }
}

/// What the client subscribed to, so that Spul's own subscriptions for
/// recording do not leak events to it.
#[derive(Debug, Default)]
struct Subscriptions {
    subs: Vec<Subscription>,
    /// Each known context's parent and user context.
    tree: HashMap<String, (Option<String>, Option<String>)>,
}

#[derive(Debug)]
struct Subscription {
    id: Option<String>,
    /// Event names, or module names such as `log`.
    events: Vec<String>,
    /// Events of a subscribed module that were unsubscribed one by one.
    excluded: Vec<String>,
    /// Top-level contexts; `None` means every context.
    contexts: Option<Vec<String>>,
    user_contexts: Option<Vec<String>>,
}

fn strings(value: &Value) -> Option<Vec<String>> {
    value.as_array().map(|items| {
        items
            .iter()
            .filter_map(|i| i.as_str().map(str::to_owned))
            .collect()
    })
}

fn module(event: &str) -> &str {
    event.split('.').next().unwrap_or_default()
}

impl Subscriptions {
    fn add(&mut self, params: &Value, result: &Value) {
        self.subs.push(Subscription {
            id: result["subscription"].as_str().map(str::to_owned),
            events: strings(&params["events"]).unwrap_or_default(),
            excluded: Vec::new(),
            contexts: strings(&params["contexts"]),
            user_contexts: strings(&params["userContexts"]),
        });
    }

    fn remove(&mut self, params: &Value) {
        if let Some(ids) = strings(&params["subscriptions"]) {
            self.subs
                .retain(|s| !s.id.as_ref().is_some_and(|id| ids.contains(id)));
        }
        if let Some(events) = strings(&params["events"]) {
            for sub in &mut self.subs {
                for event in &events {
                    if sub.events.contains(event) {
                        sub.events.retain(|e| e != event);
                    } else if sub.events.iter().any(|e| e == module(event)) {
                        sub.excluded.push(event.clone());
                    }
                }
            }
            self.subs.retain(|s| !s.events.is_empty());
        }
    }

    /// Follows the browsing context tree from Spul's own events.
    fn observe(&mut self, event: &BidiEvent) {
        let p = &event.params;
        let Some(context) = p["context"].as_str() else {
            return;
        };
        match event.method.as_str() {
            "browsingContext.contextCreated" => {
                let parent = p["parent"].as_str().map(str::to_owned);
                let user = p["userContext"].as_str().map(str::to_owned);
                self.tree.insert(context.to_owned(), (parent, user));
            }
            "browsingContext.contextDestroyed" => {
                self.tree.remove(context);
            }
            _ => {}
        }
    }

    /// The top-level context a context belongs to.
    fn top<'a>(&'a self, mut context: &'a str) -> &'a str {
        for _ in 0..64 {
            match self
                .tree
                .get(context)
                .and_then(|(parent, _)| parent.as_deref())
            {
                Some(parent) => context = parent,
                None => break,
            }
        }
        context
    }

    fn wants(&self, event: &BidiEvent) -> bool {
        let context = event.params["context"]
            .as_str()
            .or_else(|| event.params["source"]["context"].as_str());
        let top = context.map(|c| self.top(c));
        let user = top
            .and_then(|t| self.tree.get(t))
            .and_then(|(_, u)| u.as_deref());
        self.subs.iter().any(|sub| {
            let named = sub
                .events
                .iter()
                .any(|e| *e == event.method || e == module(&event.method))
                && !sub.excluded.contains(&event.method);
            let in_context = match &sub.contexts {
                None => true,
                Some(contexts) => top.is_some_and(|t| contexts.iter().any(|c| c == t)),
            };
            let in_user_context = match &sub.user_contexts {
                None => true,
                Some(users) => user.is_some_and(|u| users.iter().any(|c| c == u)),
            };
            named && in_context && in_user_context
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(method: &str, params: Value) -> BidiEvent {
        BidiEvent {
            method: method.into(),
            params,
        }
    }

    #[test]
    fn the_client_gets_events_by_name_or_module_and_context() {
        let mut subs = Subscriptions::default();
        subs.add(&json!({"events": ["log"]}), &json!({"subscription": "s1"}));
        subs.add(
            &json!({"events": ["browsingContext.load"], "contexts": ["c1"]}),
            &json!({}),
        );
        assert!(subs.wants(&event(
            "log.entryAdded",
            json!({"source": {"context": "c9"}})
        )));
        assert!(subs.wants(&event("browsingContext.load", json!({"context": "c1"}))));
        assert!(!subs.wants(&event("browsingContext.load", json!({"context": "c2"}))));
        assert!(!subs.wants(&event(
            "network.beforeRequestSent",
            json!({"context": "c1"})
        )));

        subs.remove(&json!({"subscriptions": ["s1"]}));
        assert!(!subs.wants(&event("log.entryAdded", json!({}))));
        subs.remove(&json!({"events": ["browsingContext.load"]}));
        assert!(!subs.wants(&event("browsingContext.load", json!({"context": "c1"}))));
    }

    #[test]
    fn malformed_commands_get_spec_errors() {
        let Err(Message::Text(reply)) = parse("{\"method\": \"x\"}") else {
            panic!("accepted a command without an id")
        };
        let reply: Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(reply["error"], "invalid argument");
        assert_eq!(reply["id"], Value::Null);
    }

    #[test]
    fn unsubscribing_one_event_of_a_subscribed_module_stops_only_that_event() {
        let mut subs = Subscriptions::default();
        subs.add(&json!({"events": ["network"]}), &json!({}));
        subs.remove(&json!({"events": ["network.beforeRequestSent"]}));
        assert!(!subs.wants(&event("network.beforeRequestSent", json!({"context": "c"}))));
        assert!(subs.wants(&event("network.responseCompleted", json!({"context": "c"}))));
    }

    #[test]
    fn a_context_subscription_covers_its_child_frames_but_not_global_events() {
        let mut subs = Subscriptions::default();
        subs.observe(&event(
            "browsingContext.contextCreated",
            json!({"context": "frame", "parent": "top", "userContext": "default"}),
        ));
        subs.add(&json!({"events": ["log"], "contexts": ["top"]}), &json!({}));
        assert!(subs.wants(&event(
            "log.entryAdded",
            json!({"source": {"context": "frame"}})
        )));
        assert!(!subs.wants(&event(
            "log.entryAdded",
            json!({"source": {"context": "other"}})
        )));
        assert!(!subs.wants(&event("log.entryAdded", json!({"source": {}}))));
    }

    #[test]
    fn a_user_context_subscription_only_gets_that_user_contexts_events() {
        let mut subs = Subscriptions::default();
        for (context, user) in [("a", "u1"), ("b", "u2")] {
            subs.observe(&event(
                "browsingContext.contextCreated",
                json!({"context": context, "parent": null, "userContext": user}),
            ));
        }
        subs.add(
            &json!({"events": ["log"], "userContexts": ["u1"]}),
            &json!({}),
        );
        assert!(subs.wants(&event(
            "log.entryAdded",
            json!({"source": {"context": "a"}})
        )));
        assert!(!subs.wants(&event(
            "log.entryAdded",
            json!({"source": {"context": "b"}})
        )));
    }
}
