//! Records what the browser does into a run's timeline.
//!
//! A [`Recorder`] turns BiDi network and log events into timeline events as
//! they arrive, and stores frames it is handed as content-addressed blobs.
//!
//! | BiDi event | Stream | Body |
//! | --- | --- | --- |
//! | `network.beforeRequestSent` | network | `{phase: "request", request, redirect_count, method, url}` |
//! | `network.responseCompleted` | network | `{phase: "response", request, redirect_count, method, url, status, mime_type, from_cache}` |
//! | `network.fetchError` | network | `{phase: "error", request, redirect_count, method, url, error}` |
//! | `browsingContext.userPromptOpened` | log | `{level, text, source}`: what the dialog says, and which it is, such as `confirm` |
//! | `log.entryAdded` | log | `{level, text, source}`, plus `method` for console entries |
//!
//! A redirect keeps the request id and raises `redirect_count`. `source` is
//! the BiDi log entry type, usually `console` or `javascript`.
//!
//! The browser's own request for `/favicon.ico`, which no page asked for, is
//! left out: Firefox makes it in its own time, so it would come at another
//! place in each run of the same test, or not at all.
//!
//! Frames are `{blob, media_type: "image/png"}` on the frame stream. Every
//! event carries the cause set with [`Recorder::set_cause`], if any.

use std::sync::Arc;

use serde_json::{json, Value};
use spul_protocol::{
    timeline::Stream,
    tool::{ToolError, ToolResult},
};
use spul_timeline::TimelineWriter;
use tokio::sync::{broadcast, mpsc, oneshot};

use crate::{
    bidi::{is_browser_favicon, BidiClient, BidiEvent},
    prompts::PROMPT_OPENED,
};

/// The BiDi events a recorder needs. Subscribe to them with
/// [`subscribe`] after handing the event stream to [`Recorder::start`].
pub const EVENTS: [&str; 5] = [
    "network.beforeRequestSent",
    "network.responseCompleted",
    "network.fetchError",
    "log.entryAdded",
    PROMPT_OPENED,
];

/// Asks the remote end to send [`EVENTS`] for every browsing context.
pub async fn subscribe_everywhere(bidi: &BidiClient) -> ToolResult<()> {
    bidi.command("session.subscribe", json!({"events": EVENTS}))
        .await?;
    Ok(())
}

/// Asks the remote end to send [`EVENTS`] for one browsing context, and
/// gives what it answered, which names the subscription.
pub async fn subscribe(bidi: &BidiClient, context: &str) -> ToolResult<Value> {
    let events = json!({"events": EVENTS, "contexts": [context]});
    Ok(bidi.command("session.subscribe", events).await?)
}

/// What the caller asks the recorder's task to do. Each one is handled
/// only after every event already received, so it lands in order.
enum Op {
    Cause(Option<String>, oneshot::Sender<()>),
    /// A frame, with the cause to use instead of the current one, if any.
    Frame(Vec<u8>, Option<String>, oneshot::Sender<ToolResult<u64>>),
    Action(Value, Option<String>, oneshot::Sender<ToolResult<u64>>),
    /// Records nothing of the browser that this is true for.
    LeaveOut(fn(&Value) -> bool, oneshot::Sender<()>),
    Stop(oneshot::Sender<Option<ToolError>>),
}

/// The recorder's task state.
struct Task {
    writer: Arc<dyn TimelineWriter>,
    events: broadcast::Receiver<BidiEvent>,
    cause: Option<String>,
    failure: Option<ToolError>,
    leaves_out: fn(&Value) -> bool,
}

impl Task {
    fn fail(&mut self, error: ToolError) {
        self.failure.get_or_insert(error);
    }

    fn missed(&mut self, n: u64) {
        self.fail(ToolError::Internal(format!(
            "the recorder missed {n} browser events"
        )));
    }

    fn record(&mut self, event: &BidiEvent) {
        let Some((stream, body)) = to_timeline(event) else {
            return;
        };
        if (self.leaves_out)(&body) {
            return;
        }
        if let Err(e) = self.writer.append(stream, self.cause.as_deref(), body) {
            self.fail(e);
        }
    }

    /// Records every event already received.
    fn catch_up(&mut self) {
        loop {
            match self.events.try_recv() {
                Ok(event) => self.record(&event),
                Err(broadcast::error::TryRecvError::Lagged(n)) => self.missed(n),
                Err(_) => break,
            }
        }
    }

    fn frame(&mut self, png: &[u8], cause: Option<&str>) -> ToolResult<u64> {
        let hash = self.writer.put_blob(png)?;
        self.writer.append(
            Stream::Frame,
            cause.or(self.cause.as_deref()),
            json!({"blob": hash.0, "media_type": "image/png"}),
        )
    }

    async fn run(mut self, mut ops: mpsc::UnboundedReceiver<Op>) {
        let mut events_open = true;
        loop {
            tokio::select! {
                op = ops.recv() => {
                    self.catch_up();
                    match op {
                        Some(Op::Cause(cause, done)) => {
                            self.cause = cause;
                            let _ = done.send(());
                        }
                        Some(Op::Frame(png, cause, done)) => {
                            let _ = done.send(self.frame(&png, cause.as_deref()));
                        }
                        Some(Op::Action(body, cause, done)) => {
                            let cause = cause.as_deref().or(self.cause.as_deref());
                            let _ = done.send(self.writer.append(Stream::Action, cause, body));
                        }
                        Some(Op::LeaveOut(which, done)) => {
                            self.leaves_out = which;
                            let _ = done.send(());
                        }
                        Some(Op::Stop(done)) => {
                            let _ = done.send(self.failure.take());
                            return;
                        }
                        None => return,
                    }
                }
                received = self.events.recv(), if events_open => match received {
                    Ok(event) => self.record(&event),
                    Err(broadcast::error::RecvError::Lagged(n)) => self.missed(n),
                    Err(broadcast::error::RecvError::Closed) => events_open = false,
                },
            }
        }
    }
}

/// Writes browser events into a timeline until stopped.
///
/// One task writes everything, so a frame or a cause change takes effect
/// after every event the recorder had already received. An event the
/// browser sent before a cause change but that was still in flight gets
/// the new cause.
///
/// Timeline writes are synchronous and run on that task.
#[derive(Debug)]
pub struct Recorder {
    ops: mpsc::UnboundedSender<Op>,
}

fn stopped() -> ToolError {
    ToolError::Internal("the recorder has stopped".into())
}

impl Recorder {
    /// Starts recording from `events`. Take the receiver before asking the
    /// remote end to send events, so none are missed.
    pub fn start(events: broadcast::Receiver<BidiEvent>, writer: Arc<dyn TimelineWriter>) -> Self {
        let (ops, queue) = mpsc::unbounded_channel();
        let task = Task {
            writer,
            events,
            cause: None,
            failure: None,
            leaves_out: |_| false,
        };
        tokio::spawn(task.run(queue));
        Self { ops }
    }

    /// Attributes every following event to this action, or to none.
    pub async fn set_cause(&self, cause: Option<String>) {
        let (done, wait) = oneshot::channel();
        if self.ops.send(Op::Cause(cause, done)).is_ok() {
            let _ = wait.await;
        }
    }

    /// Records nothing from now on of what the browser does and `which` is
    /// true for.
    pub(crate) async fn leave_out(&self, which: fn(&Value) -> bool) {
        let (done, wait) = oneshot::channel();
        if self.ops.send(Op::LeaveOut(which, done)).is_ok() {
            let _ = wait.await;
        }
    }

    /// Stores a PNG frame and appends it to the frame stream. Returns its
    /// sequence number.
    pub async fn frame(&self, png: &[u8]) -> ToolResult<u64> {
        self.frame_caused_by(png, None).await
    }

    /// Like [`Recorder::frame`], but caused by `cause` rather than the
    /// current cause, for a frame taken after the cause moved on.
    pub async fn frame_caused_by(&self, png: &[u8], cause: Option<String>) -> ToolResult<u64> {
        let (done, wait) = oneshot::channel();
        self.ops
            .send(Op::Frame(png.to_vec(), cause, done))
            .map_err(|_| stopped())?;
        wait.await.map_err(|_| stopped())?
    }

    /// Appends an action event, with the current cause, after every event
    /// already received.
    pub async fn action(&self, body: Value) -> ToolResult<u64> {
        self.action_caused_by(body, None).await
    }

    /// Like [`Recorder::action`], but caused by `cause` rather than the
    /// current cause, for a reply that arrives after the cause moved on.
    pub async fn action_caused_by(&self, body: Value, cause: Option<String>) -> ToolResult<u64> {
        let (done, wait) = oneshot::channel();
        self.ops
            .send(Op::Action(body, cause, done))
            .map_err(|_| stopped())?;
        wait.await.map_err(|_| stopped())?
    }

    /// Records every event already received, then stops. Returns the first
    /// failure to write, if any.
    /// Stopping twice is a tool error.
    pub async fn stop(&self) -> ToolResult<()> {
        let (done, wait) = oneshot::channel();
        self.ops.send(Op::Stop(done)).map_err(|_| stopped())?;
        match wait.await.map_err(|_| stopped())? {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

/// Maps one BiDi event to a timeline stream and body, or `None` for events
/// the recorder does not keep.
fn to_timeline(event: &BidiEvent) -> Option<(Stream, Value)> {
    let p = &event.params;
    if is_browser_favicon(p) {
        return None;
    }
    let request = &p["request"];
    let network = |phase: &str| {
        json!({
            "phase": phase,
            "request": request["request"],
            "redirect_count": p["redirectCount"],
            "method": request["method"],
            "url": request["url"],
        })
    };
    let body = match event.method.as_str() {
        "network.beforeRequestSent" => (Stream::Network, network("request")),
        "network.responseCompleted" => {
            let mut body = network("response");
            body["status"] = p["response"]["status"].clone();
            body["mime_type"] = p["response"]["mimeType"].clone();
            body["from_cache"] = p["response"]["fromCache"].clone();
            (Stream::Network, body)
        }
        "network.fetchError" => {
            let mut body = network("error");
            body["error"] = p["errorText"].clone();
            (Stream::Network, body)
        }
        "log.entryAdded" => {
            let mut body = json!({"level": p["level"], "text": p["text"], "source": p["type"]});
            if let Some(method) = p["method"].as_str() {
                body["method"] = json!(method);
            }
            (Stream::Log, body)
        }
        PROMPT_OPENED => {
            let what = json!({"level": "info", "text": p["message"], "source": p["type"]});
            (Stream::Log, what)
        }
        _ => return None,
    };
    Some(body)
}
