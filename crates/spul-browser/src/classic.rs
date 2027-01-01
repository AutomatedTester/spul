//! The endpoint's classic WebDriver side.
//!
//! WebdriverIO and most other clients create their session over classic
//! WebDriver HTTP with `webSocketUrl: true`, then open the BiDi socket that
//! the new session names, and keep sending some commands over HTTP. Spul
//! starts a driver (chromedriver or geckodriver) and a browser for each such session, passes every
//! HTTP request and BiDi message through, hands the client a
//! `webSocketUrl` that points back at Spul, and records the session:
//!
//! - each HTTP command is an action event,
//!   `{source: "webdriver", id, method, path, body}`, and its response
//!   another, `{source: "webdriver", reply_to, status}`, with cause
//!   `webdriver-<id>`;
//! - each BiDi command on the client's socket and its reply, as in
//!   [`crate::endpoint`];
//! - network and log events, through Spul's own BiDi connection to the
//!   session (the browser sends each connection only the events it
//!   subscribed to, so nothing leaks to the client);
//! - a frame after each HTTP or BiDi command that changes what is on
//!   screen, before the response goes back.
//!
//! A session ends when its client deletes it, when the browser or its driver
//! goes away, or when it has been idle for the endpoint's idle timeout:
//! no HTTP command in flight and no BiDi socket open. Spul then deletes
//! the session in the driver, records an action
//! `{source: "spul", event: "session.reaped", idle_ms}` and finishes the
//! recording.

use std::{
    collections::HashMap,
    error::Error as _,
    net::SocketAddr,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use http_body_util::{BodyExt, Full};
use hyper::{body::Incoming, header, Method, Request, Response, StatusCode};
use hyper_util::{
    client::legacy::{connect::HttpConnector, Client},
    rt::TokioExecutor,
};
use serde_json::{json, Value};
use spul_protocol::tool::ToolResult;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;

use crate::{
    bidi::{open_socket, BidiClient},
    browser::{
        internal, keep_profile_in, remove_profile, start_driver, BrowserGuard, BrowserKind, Driver,
        Profile, Served,
    },
    cypress,
    endpoint::{Open, Socket, Timelines, CLOSING},
    record::{self, Recorder},
    server::{self, Browsers, Server},
};

/// HTTP commands after whose success the endpoint records a frame.
const CHANGES_SCREEN: [&str; 8] = [
    "/url", "/back", "/forward", "/refresh", "/click", "/value", "/clear", "/actions",
];
/// BiDi commands after whose success the endpoint records a frame.
const BIDI_CHANGES_SCREEN: [&str; 4] = [
    "browsingContext.navigate",
    "browsingContext.reload",
    "browsingContext.traverseHistory",
    "input.performActions",
];
/// How long a frame may take; an open dialog can stall a screenshot.
const FRAME: Duration = Duration::from_secs(5);
/// How long deleting an idle session may take before the browser is killed.
const SESSION_END: Duration = Duration::from_secs(10);

/// How often Spul pings a Grid, so that no proxy on the way closes a quiet
/// connection: many do after a minute.
const PING: Duration = Duration::from_secs(20);

pub(crate) type Body = Full<Bytes>;

/// Classic sessions by id, and how to start new ones.
pub(crate) struct Classic {
    browsers: Browsers,
    timelines: Timelines,
    /// Where the endpoint listens, for `webSocketUrl` without a Host.
    addr: SocketAddr,
    ends: Ends,
    idle_timeout: Option<Duration>,
}

/// What ending a session needs, shared with the task that notices the
/// browser going away.
#[derive(Clone)]
struct Ends {
    sessions: Arc<Mutex<HashMap<String, Arc<Session>>>>,
    finished: tokio::sync::mpsc::UnboundedSender<ToolResult<()>>,
    open: Arc<Open>,
    http: Client<HttpConnector, Body>,
}

impl Ends {
    /// Ends a session, if it has not ended already. `deleted` says the
    /// client deleted it, so the browser has already closed.
    async fn end(&self, id: &str, deleted: bool) {
        // On a task of its own: a client that leaves drops what answers it.
        let (ends, id) = (self.clone(), id.to_owned());
        let ending = tokio::spawn(async move {
            // Before it is out of the table, where closing looks for it.
            let _working = ends.open.end().await;
            let session = {
                let mut sessions = ends.sessions.lock().unwrap_or_else(|e| e.into_inner());
                sessions.remove(&id)
            };
            if let Some(session) = session {
                ends.finish(&id, &session, deleted).await;
            }
        });
        let _ = ending.await;
    }

    /// Ends a session whose browser went away, unless its client is
    /// deleting it: the DELETE then ends it once the driver answers.
    async fn browser_gone(&self, id: &str) {
        let session = self
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .map(Arc::clone);
        let Some(session) = session else {
            return;
        };
        if session.deleting.load(Ordering::SeqCst) {
            return;
        }
        if session.on_a_grid && self.still_there(&session.server, id).await {
            // Only the connection went away. The client needs the session.
            let why = "the connection to the Grid that a session is recorded over was closed";
            let _ = self.finished.send(Err(internal(why)));
            return;
        }
        self.end(id, false).await;
    }

    /// Whether a session's browser still answers.
    async fn still_there(&self, server: &Server, id: &str) -> bool {
        let path = format!("/session/{id}/window/handles");
        let asking = forward(&self.http, server, Method::GET, &path, Bytes::new());
        matches!(timeout(SESSION_END, asking).await, Ok(Ok((status, _))) if status.is_success())
    }

    /// Takes a session that has been idle for at least `timeout` out of
    /// the table, or says how long to wait before asking again. `None`
    /// means the session has ended. Checked under the table's lock, which
    /// [`Classic::session`] marks a session busy under, so no command can
    /// start on a session that is being taken.
    fn take_if_idle(&self, id: &str, timeout: Duration) -> Option<Idle> {
        let mut sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        let session = sessions.get(id)?;
        let activity = session.activity.lock().unwrap_or_else(|e| e.into_inner());
        if activity.open > 0 {
            return Some(Idle::InUse(Arc::clone(session)));
        }
        let idle = activity.last.elapsed();
        if idle < timeout {
            return Some(Idle::For(timeout - idle));
        }
        drop(activity);
        let session = sessions.remove(id)?;
        Some(Idle::Taken(session, idle))
    }

    /// Deletes a session in its driver or on its Grid, so that the browser
    /// closes. Says whether that is known to have worked.
    async fn delete(&self, server: &Server, id: &str) -> bool {
        let path = format!("/session/{id}");
        let deleting = forward(&self.http, server, Method::DELETE, &path, Bytes::new());
        matches!(timeout(SESSION_END, deleting).await, Ok(Ok((status, _))) if status.is_success())
    }

    /// Finishes a session's recording and stops its driver.
    async fn finish(&self, id: &str, session: &Session, deleted: bool) {
        if deleted {
            session
                .browser
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .disarm();
        }
        let browser = session
            .browser
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pid();
        match &mut *session.driver.lock().await {
            Some(driver) => driver.kill_but(browser).await,
            // On a Grid there is no process of Spul's to stop.
            None if !deleted => {
                self.delete(&session.server, id).await;
            }
            None => {}
        }
        // A killed driver leaves the browser's profile behind: stop the
        // browser, if the client did not, then remove it.
        let browser = std::mem::replace(
            &mut *session.browser.lock().unwrap_or_else(|e| e.into_inner()),
            BrowserGuard::none(),
        );
        browser.stop().await;
        let scratch = session
            .scratch
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        // Removing a whole profile is blocking file work.
        if let Some(scratch) = scratch {
            let _ = tokio::task::spawn_blocking(move || remove_profile(scratch)).await;
        }
        let _ = self.finished.send(session.recorder.stop().await);
    }
}

/// Marks a session's DELETE as with the driver until dropped.
struct Deleting<'a>(&'a AtomicBool);

impl<'a> Deleting<'a> {
    fn start(flag: &'a AtomicBool) -> Self {
        flag.store(true, Ordering::SeqCst);
        Self(flag)
    }
}

impl Drop for Deleting<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// The largest request body Spul accepts.
const MAX_BODY: usize = 64 << 20;

/// What the reaper finds when it looks at a session.
enum Idle {
    /// A command or socket is using it: wait until they end.
    InUse(Arc<Session>),
    /// Not idle for long enough yet: look again after this long.
    For(Duration),
    /// Idle for this long, and taken out of the table.
    Taken(Arc<Session>, Duration),
}

/// When a session was last used, and how many commands and BiDi sockets
/// are using it now.
struct Activity {
    last: Instant,
    open: usize,
}

/// Marks a session in use until dropped.
pub(crate) struct Busy(Arc<Session>);

impl Busy {
    fn new(session: Arc<Session>) -> Self {
        session
            .activity
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .open += 1;
        Self(session)
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        let mut activity = self.0.activity.lock().unwrap_or_else(|e| e.into_inner());
        activity.open -= 1;
        activity.last = Instant::now();
        if activity.open == 0 {
            // Stores a permit if the reaper is not waiting yet.
            self.0.unused.notify_one();
        }
    }
}

/// One classic session and the browser behind it.
struct Session {
    server: Server,
    on_a_grid: bool,
    activity: Mutex<Activity>,
    /// Signalled when the last command or socket using the session ends.
    unused: tokio::sync::Notify,
    recorder: Arc<Recorder>,
    next_id: AtomicU64,
    /// Set while the client's DELETE is with the driver. Firefox closes
    /// its BiDi socket before geckodriver answers the DELETE, and that
    /// must not stop geckodriver mid-reply.
    deleting: AtomicBool,
    /// Spul's own BiDi connection, for recording.
    bidi: Arc<BidiClient>,
    /// The browser's BiDi socket for this session, as the driver gave it:
    /// chromedriver serves it on its own port, Firefox on another.
    upstream: Request<()>,
    // Field order matters: the browser is stopped before its driver.
    browser: Mutex<BrowserGuard>,
    /// The driver Spul started. A Grid has its own.
    driver: tokio::sync::Mutex<Option<Served>>,
    /// The driver's temp directory, holding the browser's profile, removed
    /// once both have stopped.
    scratch: Mutex<Option<Profile>>,
}

pub(crate) fn json_response(status: StatusCode, value: Value) -> Response<Body> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Full::new(Bytes::from(value.to_string())))
        .expect("a valid response")
}

/// A WebDriver error response.
fn error(status: StatusCode, error: &str, message: &str) -> Response<Body> {
    json_response(
        status,
        json!({"value": {"error": error, "message": message, "stacktrace": ""}}),
    )
}

/// The session id in `/session/<id>[/...]`.
pub(crate) fn session_id(path: &str) -> Option<&str> {
    path.strip_prefix("/session/")?
        .split('/')
        .next()
        .filter(|id| !id.is_empty())
}

impl Classic {
    pub(crate) fn new(
        browsers: Browsers,
        timelines: Timelines,
        addr: SocketAddr,
        finished: tokio::sync::mpsc::UnboundedSender<ToolResult<()>>,
        idle_timeout: Option<Duration>,
        open: Arc<Open>,
    ) -> Self {
        // geckodriver closes each connection after its reply, so a
        // pooled connection would fail the next request.
        let idle = match &browsers {
            Browsers::Here(options) if options.browser == BrowserKind::Firefox => 0,
            _ => usize::MAX,
        };
        Self {
            browsers,
            timelines,
            addr,
            ends: Ends {
                sessions: Arc::new(Mutex::new(HashMap::new())),
                finished,
                open,
                http: Client::builder(TokioExecutor::new())
                    .pool_max_idle_per_host(idle)
                    .build_http(),
            },
            idle_timeout,
        }
    }

    /// Ends every session that is open.
    pub(crate) async fn end_all(&self) {
        let open: Vec<String> = {
            let sessions = self.ends.sessions.lock();
            let sessions = sessions.unwrap_or_else(|e| e.into_inner());
            sessions.keys().cloned().collect()
        };
        let all = open.iter().map(|id| self.ends.end(id, false));
        futures_util::future::join_all(all).await;
    }

    /// A session, marked busy until the guard drops, so it cannot be
    /// reaped while it is in use. `None` if there is no such session.
    pub(crate) fn claim(&self, id: &str) -> Option<Busy> {
        self.ends
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .cloned()
            .map(Busy::new)
    }

    /// Answers one classic HTTP request.
    pub(crate) async fn handle(self: &Arc<Self>, request: Request<Incoming>) -> Response<Body> {
        let method = request.method().clone();
        // Forwarded with its query, matched without.
        let target = request
            .uri()
            .path_and_query()
            .map_or_else(|| "/".to_owned(), |p| p.as_str().to_owned());
        let path = request.uri().path().to_owned();
        let host = request
            .headers()
            .get(header::HOST)
            .and_then(|h| h.to_str().ok())
            .map(str::to_owned);
        // Claimed before the body is read, so a slow upload is not idle.
        let claimed = session_id(&path).map(|id| (id.to_owned(), self.claim(id)));
        let body = match http_body_util::Limited::new(request.into_body(), MAX_BODY)
            .collect()
            .await
        {
            Ok(body) => body.to_bytes(),
            Err(e) => return error(StatusCode::BAD_REQUEST, "invalid argument", &e.to_string()),
        };
        match (&method, path.as_str()) {
            (&Method::GET, "/status") => json_response(
                StatusCode::OK,
                json!({"value": {"ready": true, "message": "Spul starts a browser for each new session"}}),
            ),
            (&Method::POST, "/session") => {
                let classic = Arc::clone(self);
                // On a task of its own, so that the browser which is starting
                // is known, and can be stopped, also when the client leaves.
                let starting =
                    tokio::spawn(async move { classic.start(&body, host.as_deref()).await });
                starting
                    .await
                    .unwrap_or_else(|e| not_created(&e.to_string()))
            }
            _ => match claimed {
                None => error(
                    StatusCode::NOT_FOUND,
                    "unknown command",
                    &format!("{method} {path} is not a WebDriver command"),
                ),
                Some((id, Some(busy))) => {
                    self.command(&id, &busy.0, method, &path, &target, body)
                        .await
                }
                Some((_, None)) => error(
                    StatusCode::NOT_FOUND,
                    "invalid session id",
                    "no such session",
                ),
            },
        }
    }

    /// Sends a request to a session's driver and returns its status
    /// and JSON body.
    async fn forward(
        &self,
        server: &Server,
        method: Method,
        path: &str,
        body: Bytes,
    ) -> ToolResult<(StatusCode, Value)> {
        forward(&self.ends.http, server, method, path, body).await
    }

    async fn start(&self, body: &Bytes, host: Option<&str>) -> Response<Body> {
        let Some(_working) = self.ends.open.start().await else {
            return not_created(CLOSING);
        };
        self.new_session(body, host).await.unwrap_or_else(|e| {
            self.ends.open.refused(e.to_string());
            not_created(&e.to_string())
        })
    }

    async fn new_session(&self, body: &Bytes, host: Option<&str>) -> ToolResult<Response<Body>> {
        let mut request: Value = match serde_json::from_slice(body) {
            Ok(value @ Value::Object(_)) => value,
            _ => {
                return Ok(error(
                    StatusCode::BAD_REQUEST,
                    "invalid argument",
                    "the new session request must be a JSON object",
                ))
            }
        };
        let caps = &mut request["capabilities"];
        let wants_bidi = caps["alwaysMatch"]["webSocketUrl"] == true
            || caps["firstMatch"]
                .as_array()
                .is_some_and(|all| all.iter().any(|c| c["webSocketUrl"] == true));
        if let Browsers::Here(options) = &self.browsers {
            // The driver would only say that nothing matched.
            let wanted = caps["alwaysMatch"]["browserName"].as_str();
            let driven = options.browser;
            if let Some(wanted) = wanted.and_then(BrowserKind::from_name) {
                if wanted != driven {
                    return Err(internal(format!(
                        "it asks for {wanted}, and Spul drives {driven}: set SPUL_BROWSER={wanted}",
                        wanted = wanted.name(),
                        driven = driven.name(),
                    )));
                }
            }
            options.apply_for_driver(caps);
        }
        // Spul records over BiDi whether or not the client asked for it.
        // A key may not be in both alwaysMatch and firstMatch.
        // `get_mut`, not indexing: indexing a missing key adds it as null,
        // which the drivers refuse.
        let first_match = caps.get_mut("firstMatch").and_then(Value::as_array_mut);
        for entry in first_match.into_iter().flatten() {
            if let Some(entry) = entry.as_object_mut() {
                entry.remove("webSocketUrl");
            }
        }
        if !caps["alwaysMatch"].is_object() {
            caps["alwaysMatch"] = json!({});
        }
        caps["alwaysMatch"]["webSocketUrl"] = json!(true);
        // Over BiDi a browser dismisses each dialog as it opens, unless told
        // otherwise. A client that did not ask for BiDi would find none when
        // it is about to answer one.
        const PROMPTS: &str = "unhandledPromptBehavior";
        let first_match = caps["firstMatch"].as_array();
        let says = |entry: &Value| entry.get(PROMPTS).is_some();
        if !wants_bidi
            && !says(&caps["alwaysMatch"])
            && !first_match.is_some_and(|all| all.iter().any(says))
        {
            caps["alwaysMatch"][PROMPTS] = json!("ignore");
        }

        // Until the session is stored, a failure kills the driver and the
        // browser on drop, and no timeline has been started.
        let (server, driver) = match &self.browsers {
            Browsers::Here(options) => {
                let driver = start_driver(options).await?;
                if options.browser != BrowserKind::Firefox {
                    keep_profile_in(driver.scratch.path(), &mut request["capabilities"]);
                }
                (Server::driver(driver.port), Some(driver))
            }
            Browsers::On(grid) => (grid.server(), None),
        };
        let asked = Bytes::from(request.to_string());
        let (status, mut value) = tokio::select! {
            answer = self.forward(&server, Method::POST, "/session", asked) => answer?,
            // A Grid keeps a client waiting for minutes until a browser is free.
            () = self.closed_for(SESSION_END), if driver.is_none() => {
                return Err(internal(format!("{CLOSING}, and the Grid had no browser free")));
            }
        };
        if status != StatusCode::OK {
            let Some(why) = value["value"]["message"].as_str() else {
                return Err(internal(format!("{} answered {status}", self.name())));
            };
            self.ends.open.refused(why.to_owned());
            return Ok(json_response(status, value));
        }
        let created = &mut value["value"];
        let id = created["sessionId"]
            .as_str()
            .ok_or_else(|| internal(format!("{} gave no session id: {created}", self.name())))?
            .to_owned();
        let host = wants_bidi.then(|| host.map_or_else(|| self.addr.to_string(), str::to_owned));
        let on_a_grid = driver.is_none();
        let followed = tokio::select! {
            biased;
            followed = self.follow(&id, server.clone(), driver, created, body, host) => followed,
            // Nobody waits for the session any more, and a Grid may not answer.
            () = self.ends.open.closing(), if on_a_grid => Err(internal(CLOSING)),
        };
        if on_a_grid && followed.is_err() {
            // A browser that Spul started has stopped by now.
            self.ends.delete(&server, &id).await;
        }
        followed?;
        Ok(json_response(StatusCode::OK, value))
    }

    /// Waits until the endpoint has been closing for `time`.
    async fn closed_for(&self, time: Duration) {
        self.ends.open.closing().await;
        tokio::time::sleep(time).await;
    }

    /// The name of what starts the browsers.
    fn name(&self) -> &'static str {
        match &self.browsers {
            Browsers::Here(options) => options.browser.driver_name(),
            Browsers::On(_) => "the Grid",
        }
    }

    /// Records the session that `server` has just created, from the request in
    /// `body`, and changes what the client is told of it. `host` is where a
    /// client that asked for BiDi reached Spul.
    async fn follow(
        &self,
        id: &str,
        server: Server,
        driver: Option<Driver>,
        created: &mut Value,
        body: &Bytes,
        host: Option<String>,
    ) -> ToolResult<()> {
        // The process that a Grid names is on another machine.
        let browser = match &driver {
            Some(_) => BrowserGuard::from_session(created),
            None => BrowserGuard::none(),
        };
        let upstream = created["capabilities"]["webSocketUrl"]
            .as_str()
            .ok_or_else(|| {
                internal(format!(
                    "{} gave no webSocketUrl, so this browser has no BiDi to record it over",
                    self.name()
                ))
            })?;
        let (upstream, ping) = match &self.browsers {
            Browsers::Here(_) => (server::socket(upstream)?, None),
            Browsers::On(grid) => (grid.socket(upstream)?, Some(PING)),
        };
        let bidi = Arc::new(BidiClient::connect_as(upstream.clone(), ping).await?);
        let events = bidi.events();
        record::subscribe_everywhere(&bidi).await?;
        let writer = (self.timelines)()?;
        writer.declare_nondeterminism("wall-clock")?;
        writer.declare_nondeterminism("no-probe")?;
        let recorder = Arc::new(Recorder::start(events, writer));

        let wd = cause(0);
        recorder.set_cause(Some(wd.clone())).await;
        recorder
            .action(
                json!({"source": "webdriver", "id": 0, "method": "POST", "path": "/session",
                           "body": shortened(serde_json::from_slice(body).unwrap_or(Value::Null))}),
            )
            .await?;
        recorder
            .action_caused_by(
                json!({"source": "webdriver", "reply_to": 0, "status": 200}),
                Some(wd),
            )
            .await?;

        if let Some(host) = host {
            created["capabilities"]["webSocketUrl"] = json!(format!("ws://{host}/session/{id}"));
        } else if let Some(caps) = created["capabilities"].as_object_mut() {
            caps.remove("webSocketUrl");
        }
        let (driver, scratch) = driver
            .map(|driver| (driver.process, driver.scratch))
            .unzip();
        self.ends
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                id.to_owned(),
                Arc::new(Session {
                    server,
                    on_a_grid: driver.is_none(),
                    activity: Mutex::new(Activity {
                        last: Instant::now(),
                        open: 0,
                    }),
                    unused: tokio::sync::Notify::new(),
                    recorder,
                    next_id: AtomicU64::new(1),
                    deleting: AtomicBool::new(false),
                    bidi: Arc::clone(&bidi),
                    upstream,
                    browser: Mutex::new(browser),
                    driver: tokio::sync::Mutex::new(driver),
                    scratch: Mutex::new(scratch),
                }),
            );
        // If the browser or its driver goes away without a DELETE, end the
        // session so its recording is finished.
        let ends = self.ends.clone();
        let closed = id.to_owned();
        tokio::spawn(async move {
            bidi.closed().await;
            ends.browser_gone(&closed).await;
        });
        // A client that just stops talking loses its session once it has
        // been idle for the timeout.
        if let Some(timeout) = self.idle_timeout {
            tokio::spawn(reap(self.ends.clone(), id.to_owned(), timeout));
        }
        Ok(())
    }

    async fn command(
        &self,
        id: &str,
        session: &Session,
        method: Method,
        path: &str,
        target: &str,
        body: Bytes,
    ) -> Response<Body> {
        let n = session.next_id.fetch_add(1, Ordering::Relaxed);
        let caused = cause(n);
        session.recorder.set_cause(Some(caused.clone())).await;
        let mut sent = serde_json::from_slice(&body).unwrap_or(Value::Null);
        // A file for the machine that the browser is on, whole.
        if path.ends_with("/file") {
            sent = shortened(sent);
        }
        let _ = session
            .recorder
            .action(json!({
                "source": "webdriver", "id": n, "method": method.as_str(), "path": path,
                "body": sent,
            }))
            .await;
        let deleting =
            method == Method::DELETE && path.trim_end_matches('/') == format!("/session/{id}");
        let _deleting = deleting.then(|| Deleting::start(&session.deleting));
        let result = self
            .forward(&session.server, method.clone(), target, body)
            .await;
        let status = result
            .as_ref()
            .map_or(StatusCode::INTERNAL_SERVER_ERROR, |(s, _)| *s);
        let _ = session
            .recorder
            .action_caused_by(
                json!({"source": "webdriver", "reply_to": n, "status": status.as_u16()}),
                Some(caused.clone()),
            )
            .await;

        if status.is_success()
            && method == Method::POST
            && CHANGES_SCREEN.iter().any(|end| path.ends_with(end))
        {
            self.frame(id, session, caused).await;
        }
        if deleting {
            self.ends.end(id, status.is_success()).await;
        }
        match result {
            Ok((status, Value::Null)) if !status.is_success() => {
                let why = format!("{} answered {status}", self.name());
                error(status, "unknown error", &why)
            }
            Ok((status, value)) => json_response(status, value),
            Err(e) => error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "unknown error",
                &e.to_string(),
            ),
        }
    }

    /// Records a frame through classic `screenshot`, bounded in time.
    async fn frame(&self, id: &str, session: &Session, cause: String) {
        let path = format!("/session/{id}/screenshot");
        let Ok(Ok((StatusCode::OK, shot))) = timeout(
            FRAME,
            self.forward(&session.server, Method::GET, &path, Bytes::new()),
        )
        .await
        else {
            return;
        };
        let png = shot["value"].as_str().and_then(|data| {
            use base64::Engine as _;
            base64::engine::general_purpose::STANDARD.decode(data).ok()
        });
        if let Some(png) = png {
            let _ = session.recorder.frame_caused_by(&png, Some(cause)).await;
        }
    }

    /// Passes a client's BiDi socket for a classic session through to
    /// the browser's, recording commands and replies.
    /// The socket was claimed before the upgrade, so the session cannot
    /// be reaped between the upgrade and this call.
    pub(crate) async fn bidi(&self, busy: Busy, id: &str, client: Socket) {
        let session = Arc::clone(&busy.0);
        let Ok(upstream) = open_socket(session.upstream.clone()).await else {
            return;
        };
        let (mut up_sink, mut up_stream) = upstream.split();
        let (mut client_sink, mut client_stream) = client.split();
        let recorder = Arc::clone(&session.recorder);
        // Commands sent and not yet answered that change the screen.
        let changing = Mutex::new(std::collections::HashSet::<u64>::new());
        // Whether the client is Cypress. What it sends is how it runs its
        // tests, and not what they do.
        let cypress = AtomicBool::new(false);
        let to_browser = async {
            while let Some(Ok(message)) = client_stream.next().await {
                if let Message::Text(text) = &message {
                    if let Ok(command) = serde_json::from_str::<Value>(text) {
                        if let (Some(n), Some(method)) =
                            (command["id"].as_u64(), command["method"].as_str())
                        {
                            if !cypress.load(Ordering::Relaxed)
                                && cypress::opens_a_spec(method, &command["params"])
                            {
                                let follows = cypress::follow(&session.bidi, &recorder).await;
                                cypress.store(follows.is_ok(), Ordering::Relaxed);
                            }
                            if !cypress.load(Ordering::Relaxed) {
                                if BIDI_CHANGES_SCREEN.contains(&method) {
                                    changing.lock().unwrap_or_else(|e| e.into_inner()).insert(n);
                                }
                                recorder.set_cause(Some(bidi_cause(n))).await;
                                let _ = recorder
                                    .action(json!({"source": "bidi", "command": method, "id": n, "params": command["params"]}))
                                    .await;
                            }
                        }
                    }
                }
                let closing = matches!(message, Message::Close(_));
                if up_sink.send(message).await.is_err() || closing {
                    break;
                }
            }
        };
        let to_client = async {
            while let Some(Ok(message)) = up_stream.next().await {
                if let Message::Text(text) = &message {
                    if let Ok(reply) = serde_json::from_str::<Value>(text) {
                        let recorded = !cypress.load(Ordering::Relaxed);
                        if let Some(n) = reply["id"].as_u64().filter(|_| recorded) {
                            let mut body = json!({"source": "bidi", "reply_to": n, "ok": reply["type"] == "success"});
                            if reply["type"] == "error" {
                                body["error"] = reply["error"].clone();
                                body["message"] = reply["message"].clone();
                            }
                            let _ = recorder.action_caused_by(body, Some(bidi_cause(n))).await;
                            let changed = changing
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .remove(&n);
                            if changed && reply["type"] == "success" {
                                // Before the reply, so the client cannot
                                // end the session first.
                                self.frame(id, &session, bidi_cause(n)).await;
                            }
                        }
                    }
                }
                let closing = matches!(message, Message::Close(_));
                if client_sink.send(message).await.is_err() || closing {
                    break;
                }
            }
        };
        tokio::select! {
            () = to_browser => {}
            () = to_client => {}
        }
    }
}

/// Sends a request to the driver or the Grid and returns its status and
/// JSON body.
async fn forward(
    http: &Client<HttpConnector, Body>,
    server: &Server,
    method: Method,
    path: &str,
    body: Bytes,
) -> ToolResult<(StatusCode, Value)> {
    let request = server
        .request(method, path)
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .body(Full::new(body))
        .map_err(internal)?;
    let response = http.request(request).await.map_err(|e| {
        let why = e.source().map_or_else(|| e.to_string(), chain);
        internal(format!("cannot reach {}: {why}", server.authority))
    })?;
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .map_err(internal)?
        .to_bytes();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        match serde_json::from_slice(&bytes) {
            Ok(value) => value,
            Err(e) if status.is_success() => return Err(internal(e)),
            // Not from WebDriver, but from what is in front of it.
            Err(_) => Value::Null,
        }
    };
    Ok((status, value))
}

/// An error and what caused it.
fn chain(e: &(dyn std::error::Error + 'static)) -> String {
    let all = std::iter::successors(Some(e), |&e| e.source());
    all.map(ToString::to_string).collect::<Vec<_>>().join(": ")
}

fn not_created(why: &str) -> Response<Body> {
    error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "session not created",
        why,
    )
}

/// `value` without the long texts in it: a client can send a whole browser
/// profile among its capabilities, which says nothing to a reader.
fn shortened(value: Value) -> Value {
    const LONGEST: usize = 1000;
    match value {
        Value::String(text) if text.len() > LONGEST => {
            json!(format!("({} bytes, left out)", text.len()))
        }
        Value::Array(all) => all.into_iter().map(shortened).collect(),
        Value::Object(all) => all.into_iter().map(|(k, v)| (k, shortened(v))).collect(),
        other => other,
    }
}

/// Ends a session once it has been idle for `timeout`: deletes it in
/// the driver, so the browser closes, records why, and finishes the
/// recording. Returns when the session has ended, however it ended.
async fn reap(ends: Ends, id: String, timeout: Duration) {
    let (session, idle, _working) = loop {
        let working = ends.open.end().await;
        match ends.take_if_idle(&id, timeout) {
            None => return,
            Some(Idle::Taken(session, idle)) => break (session, idle, working),
            Some(Idle::For(wait)) => {
                drop(working);
                tokio::time::sleep(wait).await;
            }
            // Every user holds a `Busy`, whose drop wakes this.
            Some(Idle::InUse(session)) => {
                drop(working);
                session.unused.notified().await;
            }
        }
    };
    session.recorder.set_cause(None).await;
    let _ = session
        .recorder
        .action(json!({
            "source": "spul", "event": "session.reaped",
            "idle_ms": u64::try_from(idle.as_millis()).unwrap_or(u64::MAX),
        }))
        .await;
    let deleted = ends.delete(&session.server, &id).await;
    ends.finish(&id, &session, deleted).await;
}

fn cause(n: u64) -> String {
    format!("webdriver-{n}")
}

fn bidi_cause(n: u64) -> String {
    format!("bidi-{n}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profile_among_the_capabilities_is_not_recorded() {
        let options = |profile: &str| json!({"alwaysMatch": {"moz:firefoxOptions": {"args": ["-headless"], "profile": profile}}});
        assert_eq!(
            shortened(options(&"UEsDB".repeat(1000))),
            options("(5000 bytes, left out)")
        );
        assert_eq!(shortened(options("UEsDB")), options("UEsDB"));
    }
}
