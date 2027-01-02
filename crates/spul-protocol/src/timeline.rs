//! The timeline event format: one append-only log per run.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stream {
    Action,
    Tree,
    Network,
    Log,
    Clock,
    Frame,
    /// What a service did, as its probe records it: [`ServiceBody`].
    Service,
    /// Spans a service exported over OTLP: [`SpanBody`]. Shown, never
    /// compared.
    Span,
}

/// One thing that happened during a run. Large bodies are stored once in
/// the blob store and referenced as `{"blob": "sha256:..."}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub seq: u64,
    /// Nanoseconds since the run started, on the run clock.
    pub t: u64,
    pub stream: Stream,
    pub run: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
    /// The process the event happened in and the trace it belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
    pub body: Value,
}

/// Where an event happened and which trace it belongs to. The ids are W3C
/// Trace Context ids in lowercase hex. Divergence compares `process` and
/// leaves the ids out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Origin {
    /// `browser`, `spul` or `service:<name>`.
    pub process: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_span_id: Option<String>,
}

impl Origin {
    /// An origin with a process and no trace.
    pub fn process(process: impl Into<String>) -> Self {
        Origin {
            process: process.into(),
            trace_id: None,
            span_id: None,
            parent_span_id: None,
        }
    }
}

/// The trace ids of one user action, derived from the world's seed and the
/// action's cause so that replays carry the same ids. See
/// `spec/services.md`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceContext {
    /// 32 lowercase hex digits.
    pub trace_id: String,
    /// The action's own span: 16 lowercase hex digits.
    pub span_id: String,
}

impl TraceContext {
    /// The `traceparent` header the world adds to the action's requests.
    pub fn traceparent(&self) -> String {
        format!("00-{}-{}-01", self.trace_id, self.span_id)
    }
}

/// The trace ids of the action `cause` in a world seeded with `seed`: the
/// first 32 and 16 hex digits of the SHA-256 of
/// `spul.trace.v1\n<seed>\n<cause>` and `spul.span.v1\n<seed>\n<cause>`.
pub fn trace_context(seed: u32, cause: &str) -> TraceContext {
    use sha2::{Digest, Sha256};
    let hex = |tag: &str, len: usize| -> String {
        let digest = Sha256::digest(format!("{tag}\n{seed}\n{cause}").as_bytes());
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        hex[..len].to_string()
    };
    TraceContext {
        trace_id: hex("spul.trace.v1", 32),
        span_id: hex("spul.span.v1", 16),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunOutcome {
    Pass,
    Fail,
    ToolError,
    Running,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Run {
    pub id: String,
    /// RFC 3339 timestamp of when the run started.
    pub started_at: String,
    pub outcome: RunOutcome,
    /// Every declared source of nondeterminism. Empty means fully controlled.
    pub nondeterminism: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dep_hash: Option<String>,
    /// The test this run checked, as `RunItem::name` gives it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test: Option<String>,
    /// The git commit the run was built from, in full.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The git commit checked out when the run started, in full, where
    /// tracked files differed from it. Never beside `commit`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_from: Option<String>,
    /// What drove the run's app; a browser when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<crate::protocol::SessionClient>,
    /// Where the run's app ran; absent means web.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<crate::protocol::Platform>,
}

/// Which step of a request a [`NetworkBody`] records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkPhase {
    /// The browser sent it.
    Request,
    /// It was answered.
    Response,
    /// It failed in the browser or on the network.
    Error,
    /// The world is gated and nothing declared answers it: the test fails
    /// with its name.
    Refused,
}

/// The body of an event on the network stream: one step of one request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkBody {
    pub phase: NetworkPhase,
    /// The request's id, the same on each of its steps.
    pub request: String,
    pub method: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redirect_count: Option<u64>,
    /// Required for [`NetworkPhase::Response`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_cache: Option<bool>,
    /// Required for [`NetworkPhase::Error`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// From the request step to this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<f64>,
    /// What answered it, when the world is gated. Never on a refused request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_by: Option<AnsweredBy>,
    /// True when the request matched a declared poll.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub periodic: Option<bool>,
    /// The declared faults the world applied to this call, in list order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub faults: Option<Vec<FaultRef>>,
    /// The first way the request differs from the taped one that answered
    /// it. Only on the last step of a request a tape answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub differs: Option<String>,
    /// The blob hash of the request body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_body: Option<String>,
    /// The blob hash of the response body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_body: Option<String>,
}

/// A declared fault, by its kind and its index in the test's faults list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FaultRef {
    pub kind: FaultKind,
    pub index: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FaultKind {
    Latency,
    Drop,
    Reorder,
    Partition,
    Answer,
}

/// What answered a request in a gated world.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AnsweredBy {
    /// A fixture, by its name in `[world]`.
    Fixture { name: String },
    /// An entry of a tape: its path from the repository root and its index.
    Tape { tape: String, entry: u64 },
    /// A pass-through host, by the pattern that matched.
    PassThrough { host: String },
}

/// Whether the run clock is virtual or wall time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClockMode {
    Virtual,
    Real,
}

/// Why the virtual clock moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdvanceReason {
    /// `clock.advance` by a duration.
    Duration,
    /// `clock.advance` to the next due timer.
    NextTimer,
    /// An action ran the page's timers that fell due soon, as it settled.
    Settle,
}

/// The body of an event on the clock stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ClockBody {
    /// The run's first clock event.
    Start {
        mode: ClockMode,
        /// RFC 3339 wall time the clock starts at.
        wall: String,
        /// The random seed; absent when random numbers are not seeded.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed: Option<u32>,
    },
    /// The virtual clock moved. `from` and `to` are nanoseconds on the run
    /// clock, the space of [`Event::t`].
    Advance {
        from: u64,
        to: u64,
        reason: AdvanceReason,
        fired: u64,
    },
    /// A timer or time source the probe could not take over: it runs on
    /// real time and is declared as nondeterminism.
    Escaped {
        api: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
}

/// Which step of a request a service handled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestPhase {
    Received,
    Answered,
}

/// Which step of a job a [`ServiceBody::Job`] records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobPhase {
    Queued,
    Started,
    Finished,
    Failed,
    /// Taken off the queue before it started.
    Cancelled,
}

/// The body of an event on the service stream: one thing a service did, as
/// its probe records it. A call from one service to another is on the
/// network stream instead, where the world sees it. The schema's rules that
/// tie `status` and `error` to a phase are not checked here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ServiceBody {
    /// A request the service received or answered. `status` is present
    /// exactly when it was answered.
    Request {
        phase: RequestPhase,
        method: String,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<f64>,
    },
    /// A database query. `statement` has each literal replaced by `$1`,
    /// `$2` and so on; `rows` counts the rows returned or changed.
    Query {
        database: String,
        statement: String,
        rows: u64,
        /// The blob holding the rows returned, when the probe keeps them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<f64>,
    },
    /// A step of a job on a queue. `error` is present exactly when it
    /// failed.
    Job {
        phase: JobPhase,
        queue: String,
        job: String,
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        /// When a job queued for later falls due, as a `Date.now` value.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        due_ms: Option<f64>,
    },
}

/// Spul's record, on the action stream, that a run's browser state was
/// restored from a snapshot before the app opened. `name` and `id` are the
/// snapshot's, `state` the blob holding its `SnapshotState`, `bytes` that
/// blob's size. Serialized with `source: "spul"` and
/// `event: "snapshot.restored"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotRestoredBody {
    pub source: SpulSource,
    pub event: SnapshotRestoredEvent,
    pub name: String,
    pub id: String,
    pub state: String,
    pub bytes: u64,
    /// The names of the databases the session started with from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub databases: Option<Vec<String>>,
}

/// Spul's record, on the action stream, of a lifecycle event it sent the
/// app (`app.lifecycle`). Serialized with `source: "spul"` and
/// `event: "lifecycle"`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LifecycleBody {
    pub source: SpulSource,
    pub event: LifecycleEvent,
    pub kind: crate::protocol::Lifecycle,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<serde_json::Map<String, serde_json::Value>>,
}

/// The `event` of a [`LifecycleBody`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LifecycleEvent {
    Lifecycle,
}

/// An OpenTelemetry span a service exported over OTLP, imported as detail.
/// Divergence skips it and nothing settles on it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpanBody {
    pub name: String,
    pub kind: SpanKind,
    /// Real-time bounds, as OTLP's fixed64 in decimal.
    pub start_unix_nano: String,
    pub end_unix_nano: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<SpanStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attributes: Option<serde_json::Map<String, serde_json::Value>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpanKind {
    Internal,
    Server,
    Client,
    Producer,
    Consumer,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpanStatus {
    pub code: SpanStatusCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpanStatusCode {
    Unset,
    Ok,
    Error,
}

/// Spul's record, on the action stream, of a request it sent in at a
/// slice's edge (`http.send`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HttpSentBody {
    pub source: SpulSource,
    pub event: HttpSentEvent,
    pub service: String,
    pub method: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<std::collections::BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// The `event` of an [`HttpSentBody`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HttpSentEvent {
    #[serde(rename = "http.sent")]
    HttpSent,
}

/// Spul's record, on the action stream, of a component it mounted
/// (`component.mount`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentMountedBody {
    pub source: SpulSource,
    pub event: ComponentMountedEvent,
    pub component: String,
    pub props: serde_json::Map<String, serde_json::Value>,
}

/// The `event` of a [`ComponentMountedBody`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ComponentMountedEvent {
    #[serde(rename = "component.mounted")]
    ComponentMounted,
}

/// The `source` of a record Spul writes itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpulSource {
    Spul,
}

/// The `event` of a [`SnapshotRestoredBody`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SnapshotRestoredEvent {
    #[serde(rename = "snapshot.restored")]
    SnapshotRestored,
}

impl SnapshotRestoredBody {
    /// The record for a restored snapshot.
    pub fn new(
        name: impl Into<String>,
        id: impl Into<String>,
        state: impl Into<String>,
        bytes: u64,
    ) -> Self {
        Self {
            source: SpulSource::Spul,
            event: SnapshotRestoredEvent::SnapshotRestored,
            name: name.into(),
            id: id.into(),
            state: state.into(),
            bytes,
            databases: None,
        }
    }
}
