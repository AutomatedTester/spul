//! A WebDriver BiDi client over WebSocket.
//!
//! [`BidiClient`] sends commands, matches each reply to its command by id
//! (replies may arrive in any order), and fans events out to every
//! subscriber. It knows nothing about Chromium: any BiDi remote end works.
//!
//! Spul's own commands are bounded ([`COMMAND_CEILING`]): a remote end
//! that never answers one fails it as [`BidiError::Unanswered`], naming the
//! command, instead of hanging whatever waits on it. One that then answers
//! nothing else either is given up, as if it had closed the connection, so that
//! no later command waits as long. Commands forwarded for
//! a client wait as long as that client does ([`BidiClient::command_unbounded`]).

use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, Weak,
    },
    time::Duration,
};

use futures_util::{SinkExt, StreamExt};
use hyper::Request;
use serde_json::{json, Value};
use spul_protocol::tool::ToolError;
use tokio::{
    net::TcpStream,
    sync::{broadcast, mpsc, oneshot, watch},
    task::JoinHandle,
};
use tokio_tungstenite::{
    tungstenite::{client::IntoClientRequest, Message},
    MaybeTlsStream, WebSocketStream,
};

/// How long Spul waits for the answer to one of its own commands. Well
/// above any wait Spul asks of the browser (a page load may take 30
/// seconds), and below the minutes a test runner allows a test.
pub const COMMAND_CEILING: Duration = Duration::from_secs(60);

/// How long a remote end that left a command unanswered has to answer another.
const STILL_THERE: Duration = Duration::from_secs(5);

/// How many events a slow subscriber may fall behind before it misses some.
const EVENT_BUFFER: usize = 4096;

/// An event the remote end sent, such as `log.entryAdded`.
#[derive(Debug, Clone, PartialEq)]
pub struct BidiEvent {
    pub method: String,
    pub params: Value,
}

impl BidiEvent {
    /// The user context it is about, if it names one: a request's, a page's
    /// or a script's.
    pub fn user_context(&self) -> Option<&str> {
        let of = [&self.params, &self.params["source"]];
        of.iter().find_map(|of| of["userContext"].as_str())
    }

    /// Whether it may be about `user_context`: it is about no other.
    pub fn may_be_of(&self, user_context: &str) -> bool {
        self.user_context().map_or(true, |of| of == user_context)
    }
}

/// Whether a network event is of the browser's own request for a page's icon,
/// which it makes when it likes: one for `/favicon.ico` that no element, script
/// or navigation started, or Chrome's for the icon that the page names.
pub fn is_browser_favicon(params: &Value) -> bool {
    let request = &params["request"];
    let url = request["url"].as_str().unwrap_or_default();
    let path = url
        .split_once("://")
        .and_then(|(_, rest)| rest.find('/').map(|i| &rest[i..]))
        .unwrap_or_default();
    let has_no_source = request["initiatorType"].is_null() && params["navigation"].is_null();
    let of_an_image = request["destination"].as_str() == Some("image");
    has_no_source && (path == "/favicon.ico" && of_an_image || is_chromes_icon(request, url))
}

/// Whether Chrome made this request, which nothing in the page started, for
/// the page's icon. It says so of no request, and this is all that tells one
/// from others: it takes images, but is no image's. A `<use>` in an SVG that a
/// script adds can look the same, but for the part of the file it names.
fn is_chromes_icon(request: &Value, url: &str) -> bool {
    let headers = request["headers"].as_array().into_iter().flatten();
    let takes_images = || {
        headers
            .filter(|h| {
                h["name"]
                    .as_str()
                    .is_some_and(|n| n.eq_ignore_ascii_case("accept"))
            })
            .filter_map(|h| h["value"]["value"].as_str())
            .any(|accept| accept.starts_with("image/"))
    };
    request["goog:resourceType"] == "Other"
        && request["goog:resourceInitiator"]["type"] == "other"
        && request["destination"] == ""
        && !url.contains('#')
        && takes_images()
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum BidiError {
    /// The socket could not be opened, or failed while in use.
    #[error("BiDi transport failed: {0}")]
    Transport(String),
    /// The remote end answered the command with an error.
    #[error("BiDi command {method} failed with {error}: {message}")]
    Command {
        method: String,
        error: String,
        message: String,
    },
    /// The connection closed before the reply arrived.
    #[error("the BiDi connection closed")]
    Closed,
    /// The remote end did not answer the command within the ceiling.
    #[error("BiDi command {method} had no answer after {after_ms} ms")]
    Unanswered { method: String, after_ms: u64 },
    /// The remote end sent something that is not BiDi.
    #[error("unexpected BiDi message: {0}")]
    Protocol(String),
}

impl From<BidiError> for ToolError {
    fn from(e: BidiError) -> Self {
        ToolError::Internal(e.to_string())
    }
}

type Reply = Result<Value, BidiError>;

/// What waits for the answer to a command: see [`BidiClient::send`].
pub(crate) type Awaited = oneshot::Receiver<Reply>;

/// Commands sent and not yet answered. Once the connection closes, `open`
/// is false and every new command fails at once.
#[derive(Debug)]
struct Pending {
    open: bool,
    waiting: HashMap<u64, (String, oneshot::Sender<Reply>)>,
}

impl Pending {
    fn close(&mut self) {
        self.open = false;
        for (_, (_, tx)) in self.waiting.drain() {
            let _ = tx.send(Err(BidiError::Closed));
        }
    }
}

/// One BiDi connection. Dropping it sends a Close frame and stops reading.
///
/// [`BidiClient::command`] waits at most the client's ceiling
/// ([`COMMAND_CEILING`] unless changed) for an answer;
/// [`BidiClient::command_unbounded`] waits as long as the remote end takes.
/// A call cancelled either way cleans up after itself.
#[derive(Debug)]
pub struct BidiClient {
    next_id: AtomicU64,
    pending: Arc<Mutex<Pending>>,
    outgoing: mpsc::UnboundedSender<Message>,
    events: broadcast::Sender<BidiEvent>,
    taps: Arc<Mutex<Vec<Tap>>>,
    corrections: Arc<Corrections>,
    /// How many want each setting of the whole browser now.
    settings: Mutex<HashMap<&'static str, usize>>,
    reader: JoinHandle<()>,
    closed: Arc<watch::Sender<bool>>,
    /// How long [`BidiClient::command`] waits for an answer.
    ceiling: Duration,
}

impl Drop for BidiClient {
    fn drop(&mut self) {
        // The writer sends this, then ends when `outgoing` is dropped.
        let _ = self.outgoing.send(Message::Close(None));
        self.reader.abort();
    }
}

/// A filtered, unbounded copy of the event stream: see
/// [`BidiClient::events_where`].
type Tap = (Keep, mpsc::UnboundedSender<BidiEvent>);

/// Puts right an event of the remote end, or says `false` to leave it out:
/// see [`BidiClient::correct`].
pub type Correct = dyn Fn(&mut BidiEvent) -> bool + Send + Sync;

/// Which events a tap keeps.
struct Keep(Box<dyn Fn(&BidiEvent) -> bool + Send + Sync>);

impl std::fmt::Debug for Keep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Keep(..)")
    }
}

/// What the remote end's events pass before anyone hears them. Locked while
/// an event is told, so that everyone hears events in one order.
#[derive(Default)]
struct Corrections(Mutex<Vec<Weak<Correct>>>);

impl std::fmt::Debug for Corrections {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Corrections")
    }
}

impl Corrections {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Weak<Correct>>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Waits for `time`, or for ever without one.
async fn quiet_for(time: Option<Duration>) {
    match time {
        Some(time) => tokio::time::sleep(time).await,
        None => std::future::pending().await,
    }
}

/// Opens the WebSocket that `request` asks for, waiting for it no longer than
/// for a command.
pub(crate) async fn open_socket(
    request: Request<()>,
) -> Result<WebSocketStream<MaybeTlsStream<TcpStream>>, BidiError> {
    let url = request.uri().clone();
    let failed = |why: String| BidiError::Transport(format!("{url}: {why}"));
    match tokio::time::timeout(COMMAND_CEILING, tokio_tungstenite::connect_async(request)).await {
        Ok(Ok((socket, _))) => Ok(socket),
        Ok(Err(e)) => Err(failed(e.to_string())),
        Err(_) => Err(failed("no answer".into())),
    }
}

/// Forgets a command's entry if its caller stops waiting for the reply.
struct Forget<'a> {
    pending: &'a Mutex<Pending>,
    id: u64,
}

impl Drop for Forget<'_> {
    fn drop(&mut self) {
        lock(self.pending).waiting.remove(&self.id);
    }
}

impl BidiClient {
    /// Opens a WebSocket to a BiDi remote end, such as
    /// `ws://127.0.0.1:9515/session`.
    pub async fn connect(url: &str) -> Result<Self, BidiError> {
        let failed = |e| BidiError::Transport(format!("{url}: {e}"));
        Self::connect_as(url.into_client_request().map_err(failed)?, None).await
    }

    /// Like [`BidiClient::connect`], with the headers of `request`, and a
    /// ping every `ping`, for what closes a connection that is quiet.
    pub(crate) async fn connect_as(
        request: Request<()>,
        ping: Option<Duration>,
    ) -> Result<Self, BidiError> {
        let (mut sink, mut stream) = open_socket(request).await?.split();
        let pending = Arc::new(Mutex::new(Pending {
            open: true,
            waiting: HashMap::new(),
        }));
        let (events, _) = broadcast::channel(EVENT_BUFFER);
        let taps: Arc<Mutex<Vec<Tap>>> = Arc::new(Mutex::new(Vec::new()));
        let corrections = Arc::new(Corrections::default());
        let (outgoing, mut queue) = mpsc::unbounded_channel::<Message>();
        let closed = Arc::new(watch::Sender::new(false));

        {
            let pending = Arc::clone(&pending);
            let closed = Arc::clone(&closed);
            tokio::spawn(async move {
                loop {
                    let message = tokio::select! {
                        message = queue.recv() => message,
                        () = quiet_for(ping) => Some(Message::Ping(Vec::new().into())),
                    };
                    let Some(message) = message else {
                        break;
                    };
                    let closing = matches!(message, Message::Close(_));
                    if sink.send(message).await.is_err() || closing {
                        break;
                    }
                }
                let _ = sink.close().await;
                // Whatever was queued or in flight will never be answered.
                lock(&pending).close();
                closed.send_replace(true);
            });
        }

        let reader = {
            let pending = Arc::clone(&pending);
            let closed = Arc::clone(&closed);
            let events = events.clone();
            let taps = Arc::clone(&taps);
            let corrections = Arc::clone(&corrections);
            tokio::spawn(async move {
                while let Some(Ok(message)) = stream.next().await {
                    let text = match message {
                        Message::Text(text) => text,
                        Message::Close(_) => break,
                        _ => continue,
                    };
                    let Ok(value) = serde_json::from_str::<Value>(&text) else {
                        continue;
                    };
                    dispatch(value, &pending, &events, &taps, &corrections);
                }
                // Ending the taps tells their readers the connection closed.
                taps.lock().unwrap_or_else(|e| e.into_inner()).clear();
                lock(&pending).close();
                closed.send_replace(true);
            })
        };

        Ok(Self {
            next_id: AtomicU64::new(1),
            pending,
            outgoing,
            events,
            taps,
            corrections,
            settings: Mutex::default(),
            reader,
            closed,
            ceiling: COMMAND_CEILING,
        })
    }

    /// The same client, waiting `ceiling` for the answer to each command
    /// instead of [`COMMAND_CEILING`].
    pub fn with_command_ceiling(mut self, ceiling: Duration) -> Self {
        self.ceiling = ceiling;
        self
    }

    /// Sends a command and waits for its reply's `result`, at most the
    /// client's ceiling: a command with no answer by then fails as
    /// [`BidiError::Unanswered`], and its answer, if it comes, is dropped. If
    /// the remote end answers nothing else by then either, the connection
    /// closes.
    pub async fn command(&self, method: &str, params: Value) -> Result<Value, BidiError> {
        let reply = self.command_within(self.ceiling, method, params).await;
        if matches!(reply, Err(BidiError::Unanswered { .. })) {
            self.still_there(self.ceiling.min(STILL_THERE)).await;
        }
        reply
    }

    /// Whether the remote end still answers, `within` this long. If not, the
    /// connection closes.
    pub async fn still_there(&self, within: Duration) -> bool {
        let asked = self.command_within(within, "browsingContext.getTree", json!({"maxDepth": 0}));
        let there = !matches!(
            asked.await,
            Err(BidiError::Unanswered { .. } | BidiError::Closed)
        );
        if !there {
            self.give_up();
        }
        there
    }

    /// Ends the connection for all who use it, at once.
    fn give_up(&self) {
        let _ = self.outgoing.send(Message::Close(None));
        self.reader.abort();
        self.taps.lock().unwrap_or_else(|e| e.into_inner()).clear();
        lock(&self.pending).close();
        self.closed.send_replace(true);
    }

    /// [`BidiClient::command`], waiting `ceiling` for the answer.
    pub(crate) async fn command_within(
        &self,
        ceiling: Duration,
        method: &str,
        params: Value,
    ) -> Result<Value, BidiError> {
        match tokio::time::timeout(ceiling, self.command_unbounded(method, params)).await {
            Ok(reply) => reply,
            Err(_) => Err(BidiError::Unanswered {
                method: method.to_owned(),
                after_ms: ceiling.as_millis() as u64,
            }),
        }
    }

    /// Sends a command and waits for its reply's `result` for as long as it
    /// takes: for a client's own commands passed through, which may wait on
    /// the page as long as that client chooses.
    pub async fn command_unbounded(&self, method: &str, params: Value) -> Result<Value, BidiError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        {
            let mut pending = lock(&self.pending);
            if !pending.open {
                return Err(BidiError::Closed);
            }
            pending.waiting.insert(id, (method.to_owned(), tx));
        }
        let _forget = Forget {
            pending: &self.pending,
            id,
        };
        let text = json!({"id": id, "method": method, "params": params}).to_string();
        if self.outgoing.send(Message::Text(text.into())).is_err() {
            return Err(BidiError::Closed);
        }
        // Counted as it is sent: how long its answer takes, and whether
        // anyone still waits for it by then, vary from run to run.
        crate::counts::sent();
        rx.await.unwrap_or(Err(BidiError::Closed))
    }

    /// Sends a command without waiting for, or keeping, its reply: for
    /// clean-up where nobody is left to wait, such as in `Drop`.
    pub fn send_and_forget(&self, method: &str, params: Value) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let text = json!({"id": id, "method": method, "params": params}).to_string();
        let _ = self.outgoing.send(Message::Text(text.into()));
    }

    /// Sends a command at once, before any other that is sent after this, and
    /// gives what waits for its result: `None` if it failed. It is not among
    /// [`counts`](crate::counts).
    pub fn ask(
        &self,
        method: &str,
        params: Value,
    ) -> impl std::future::Future<Output = Option<Value>> + Send + 'static {
        let reply = self.send(method, params);
        async move { reply.await.ok()?.ok() }
    }

    /// Sends a command at once, and gives what waits for its answer. It is
    /// not among [`counts`](crate::counts).
    pub(crate) fn send(&self, method: &str, params: Value) -> Awaited {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        {
            let mut pending = lock(&self.pending);
            // A closed connection answers by dropping `tx`.
            if pending.open {
                pending.waiting.insert(id, (method.to_owned(), tx));
            }
        }
        let text = json!({"id": id, "method": method, "params": params}).to_string();
        let _ = self.outgoing.send(Message::Text(text.into()));
        rx
    }

    /// Resolves once the connection has closed, for whatever reason.
    pub async fn closed(&self) {
        let mut closed = self.closed.subscribe();
        let _ = closed.wait_for(|closed| *closed).await;
    }

    /// Has each event of the remote end put right by `correct` before anyone
    /// hears it, for as long as `correct` lives.
    pub fn correct(&self, correct: &Arc<Correct>) {
        self.corrections.lock().push(Arc::downgrade(correct));
    }

    /// Tells the events that `make` gives to all who listen, as if the remote
    /// end had sent them: for what it did and does not say. None of its own
    /// is told, or corrected, while `make` runs.
    pub fn announce(&self, make: impl FnOnce() -> Vec<BidiEvent>) {
        let _in_turn = self.corrections.lock();
        for event in make() {
            tell(event, &self.events, &self.taps);
        }
    }

    /// Has the browser do what the command `method` says with `on`, for as
    /// long as anyone wants it: the setting is the whole browser's, which
    /// several may share. Each call needs one of [`BidiClient::unset`].
    /// Neither waits for an answer.
    pub fn set(&self, method: &'static str, on: Value) {
        let mut settings = self.settings.lock().unwrap_or_else(|e| e.into_inner());
        let wanted = settings.entry(method).or_default();
        *wanted += 1;
        // Sent in the lock, so that the browser hears them in turn.
        if *wanted == 1 {
            self.send_and_forget(method, on);
        }
    }

    /// Says that one who called [`BidiClient::set`] wants it no more. The
    /// last has the browser go back to `off`.
    pub fn unset(&self, method: &'static str, off: Value) {
        let mut settings = self.settings.lock().unwrap_or_else(|e| e.into_inner());
        let Some(wanted) = settings.get_mut(method) else {
            return;
        };
        *wanted -= 1;
        if *wanted == 0 {
            settings.remove(method);
            self.send_and_forget(method, off);
        }
    }

    /// Every event sent after this call.
    pub fn events(&self) -> broadcast::Receiver<BidiEvent> {
        self.events.subscribe()
    }

    /// Every event sent after this call that `keep` accepts, on a queue of
    /// its own that never drops any, however busy the connection. An event
    /// is queued before the reply to any command the remote end answered
    /// after sending it, so a command's reply is a barrier: everything sent
    /// before it is already in the queue. The queue ends when the
    /// connection closes.
    /// Dropping the receiver removes the queue.
    pub fn events_where(
        &self,
        keep: impl Fn(&BidiEvent) -> bool + Send + Sync + 'static,
    ) -> mpsc::UnboundedReceiver<BidiEvent> {
        let (tx, rx) = mpsc::unbounded_channel();
        self.taps
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((Keep(Box::new(keep)), tx));
        rx
    }
}

fn lock(pending: &Mutex<Pending>) -> std::sync::MutexGuard<'_, Pending> {
    // A panic while holding the lock leaves the map consistent, so keep going.
    pending.lock().unwrap_or_else(|e| e.into_inner())
}

fn tell(event: BidiEvent, events: &broadcast::Sender<BidiEvent>, taps: &Mutex<Vec<Tap>>) {
    let mut taps = taps.lock().unwrap_or_else(|e| e.into_inner());
    taps.retain(|(keep, tx)| {
        !tx.is_closed() && (!(keep.0)(&event) || tx.send(event.clone()).is_ok())
    });
    let _ = events.send(event);
}

/// Routes one message from the remote end: a reply to its waiting command,
/// an event to the subscribers. Anything else is ignored.
fn dispatch(
    message: Value,
    pending: &Mutex<Pending>,
    events: &broadcast::Sender<BidiEvent>,
    taps: &Mutex<Vec<Tap>>,
    corrections: &Corrections,
) {
    let kind = message["type"].as_str().unwrap_or_default();
    if kind == "event" {
        let Some(method) = message["method"].as_str() else {
            return;
        };
        let mut event = BidiEvent {
            method: method.to_owned(),
            params: message["params"].clone(),
        };
        let mut corrections = corrections.lock();
        corrections.retain(|correct| correct.strong_count() > 0);
        let mut all = corrections.iter().filter_map(Weak::upgrade);
        if all.all(|correct| correct(&mut event)) {
            tell(event, events, taps);
        }
        return;
    }
    let Some(id) = message["id"].as_u64() else {
        if kind == "error" {
            // The remote end could not tell which command this answers, so
            // fail every waiting command rather than leave one hanging.
            let what = format!(
                "{}: {} (reply has no id)",
                message["error"].as_str().unwrap_or("unknown error"),
                message["message"].as_str().unwrap_or_default()
            );
            for (_, (_, tx)) in lock(pending).waiting.drain() {
                let _ = tx.send(Err(BidiError::Protocol(what.clone())));
            }
        }
        return;
    };
    let Some((method, tx)) = lock(pending).waiting.remove(&id) else {
        return;
    };
    let reply = match kind {
        "success" => Ok(message["result"].clone()),
        "error" => Err(BidiError::Command {
            method,
            error: message["error"]
                .as_str()
                .unwrap_or("unknown error")
                .to_owned(),
            message: message["message"].as_str().unwrap_or_default().to_owned(),
        }),
        other => Err(BidiError::Protocol(format!(
            "reply {id} has type {other:?}"
        ))),
    };
    let _ = tx.send(reply);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_quiet_connection_is_pinged() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let other = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            tokio_tungstenite::accept_async(tcp).await.unwrap()
        });
        let request = url.into_client_request().unwrap();
        let _client = BidiClient::connect_as(request, Some(Duration::from_secs(20)))
            .await
            .unwrap();
        let mut other = other.await.unwrap();
        // Time now passes by itself when there is nothing to do.
        tokio::time::pause();
        let message = other.next().await.unwrap().unwrap();
        assert!(matches!(message, Message::Ping(_)), "{message:?}");
    }

    #[test]
    fn a_tap_whose_queue_is_gone_is_dropped_even_if_nothing_matches_it() {
        let pending = Mutex::new(Pending {
            open: true,
            waiting: HashMap::new(),
        });
        let (events, _) = broadcast::channel(4);
        let taps: Mutex<Vec<Tap>> = Mutex::new(Vec::new());
        let (tx, rx) = mpsc::unbounded_channel();
        taps.lock()
            .unwrap()
            .push((Keep(Box::new(|e| e.method == "never.sent")), tx));
        drop(rx);
        dispatch(
            json!({"type": "event", "method": "log.entryAdded", "params": {}}),
            &pending,
            &events,
            &taps,
            &Corrections::default(),
        );
        assert!(taps.lock().unwrap().is_empty());
    }

    fn favicon_event(url: &str, initiator_type: Value) -> Value {
        json!({
            "navigation": null,
            "request": {"url": url, "destination": "image", "initiatorType": initiator_type},
        })
    }

    #[test]
    fn the_browsers_own_favicon_request_is_recognised() {
        assert!(is_browser_favicon(&favicon_event(
            "http://app.test/favicon.ico",
            Value::Null
        )));
        // An <img> the page asked for is the app's.
        assert!(!is_browser_favicon(&favicon_event(
            "http://app.test/favicon.ico",
            json!("img")
        )));
        assert!(!is_browser_favicon(&favicon_event(
            "http://app.test/a/favicon.ico",
            Value::Null
        )));
        assert!(!is_browser_favicon(&favicon_event(
            "http://app.test/favicon.ico?v=2",
            Value::Null
        )));
    }

    /// A request with an address of its own, as Chrome tells of an icon's.
    fn icon_event(initiator: &str, accept: &str, url: &str) -> Value {
        json!({
            "navigation": null,
            "request": {
                "url": url,
                "destination": "",
                "initiatorType": null,
                "goog:resourceType": "Other",
                "goog:resourceInitiator": {"type": initiator},
                "headers": [{"name": "Accept", "value": {"type": "string", "value": accept}}],
            },
        })
    }

    #[test]
    fn the_icon_that_chrome_asks_for_is_recognised() {
        let (icon, images) = ("http://app.test/icon.svg", "image/avif,image/*,*/*;q=0.8");
        assert!(is_browser_favicon(&icon_event("other", images, icon)));
        // `<use href>`, written in the page and added by a script without one.
        assert!(!is_browser_favicon(&icon_event("parser", images, icon)));
        let part = "http://app.test/icons.svg#cart";
        assert!(!is_browser_favicon(&icon_event("other", images, part)));
        // A prefetch takes pages too.
        let pages = "text/html,image/avif,*/*;q=0.8";
        assert!(!is_browser_favicon(&icon_event("other", pages, icon)));
        let mut image = icon_event("other", images, icon);
        image["request"]["goog:resourceType"] = json!("Image");
        assert!(!is_browser_favicon(&image));
        let mut fetched = icon_event("other", images, icon);
        fetched["request"]["initiatorType"] = json!("fetch");
        assert!(!is_browser_favicon(&fetched));
    }
}
