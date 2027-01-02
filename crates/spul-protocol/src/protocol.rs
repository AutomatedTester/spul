//! JSON-RPC messages, the semantic tree and the probe channel.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::codes::ErrorCode;
use crate::timeline::{AnsweredBy, ClockMode, Event, NetworkPhase, Origin, ServiceBody, Stream};

/// A field that must be present but may be `null`: unlike a plain
/// `Option`, a missing field is an error, as in the schema.
fn nullable<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d)
}

/// A field that may be `null` when present: present-and-null is
/// `Some(Value::Null)`, unlike a plain `Option`, and absent (with
/// `#[serde(default)]`) is `None`.
fn present<'de, D>(d: D) -> Result<Option<Value>, D::Error>
where
    D: Deserializer<'de>,
{
    Value::deserialize(d).map(Some)
}

/// The protocol's version marker, always `"2.0"`.
pub const JSONRPC: &str = "2.0";

/// Every method the daemon answers. Adding one means adding it to
/// `spec/protocol.schema.json` first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Method {
    #[serde(rename = "session.new")]
    SessionNew,
    #[serde(rename = "session.end")]
    SessionEnd,
    #[serde(rename = "app.open")]
    AppOpen,
    #[serde(rename = "act.perform")]
    ActPerform,
    #[serde(rename = "tree.get")]
    TreeGet,
    #[serde(rename = "assert.state")]
    AssertState,
    #[serde(rename = "assert.history")]
    AssertHistory,
    #[serde(rename = "timeline.query")]
    TimelineQuery,
    #[serde(rename = "build.run")]
    BuildRun,
    #[serde(rename = "test.run")]
    TestRun,
    #[serde(rename = "clock.advance")]
    ClockAdvance,
    #[serde(rename = "clock.now")]
    ClockNow,
    #[serde(rename = "snapshot.save")]
    SnapshotSave,
    #[serde(rename = "snapshot.restore")]
    SnapshotRestore,
    #[serde(rename = "snapshot.report")]
    SnapshotReport,
    #[serde(rename = "timeline.diverge")]
    TimelineDiverge,
    #[serde(rename = "contract.check")]
    ContractCheck,
    #[serde(rename = "handle.read")]
    HandleRead,
    #[serde(rename = "session.fork")]
    SessionFork,
    #[serde(rename = "session.promote")]
    SessionPromote,
    #[serde(rename = "graph.gaps")]
    GraphGaps,
    #[serde(rename = "app.lifecycle")]
    AppLifecycle,
    #[serde(rename = "http.send")]
    HttpSend,
    #[serde(rename = "component.mount")]
    ComponentMount,
    #[serde(rename = "request.list")]
    RequestList,
}

impl Method {
    pub const ALL: [Method; 25] = [
        Method::SessionNew,
        Method::SessionEnd,
        Method::AppOpen,
        Method::ActPerform,
        Method::TreeGet,
        Method::AssertState,
        Method::AssertHistory,
        Method::TimelineQuery,
        Method::BuildRun,
        Method::TestRun,
        Method::ClockAdvance,
        Method::ClockNow,
        Method::SnapshotSave,
        Method::SnapshotRestore,
        Method::SnapshotReport,
        Method::TimelineDiverge,
        Method::ContractCheck,
        Method::HandleRead,
        Method::SessionFork,
        Method::SessionPromote,
        Method::GraphGaps,
        Method::AppLifecycle,
        Method::HttpSend,
        Method::ComponentMount,
        Method::RequestList,
    ];

    /// The `$defs` entry in `protocol.schema.json` that describes this
    /// method's params, if it takes any.
    pub fn params_def(self) -> Option<&'static str> {
        match self {
            Method::SessionNew => Some("SessionNewParams"),
            Method::SessionEnd => Some("SessionRef"),
            Method::AppOpen => Some("AppOpenParams"),
            Method::ActPerform => Some("ActPerformParams"),
            Method::TreeGet => Some("TreeGetParams"),
            Method::AssertState => Some("AssertStateParams"),
            Method::AssertHistory => Some("AssertHistoryParams"),
            Method::TimelineQuery => Some("TimelineQueryParams"),
            Method::BuildRun => Some("BuildRunParams"),
            Method::TestRun => Some("TestRunParams"),
            Method::ClockAdvance => Some("ClockAdvanceParams"),
            Method::ClockNow => Some("SessionRef"),
            Method::SnapshotSave => Some("SnapshotSaveParams"),
            Method::SnapshotRestore => Some("SnapshotRestoreParams"),
            Method::SnapshotReport => Some("SnapshotReportParams"),
            Method::TimelineDiverge => Some("DivergeParams"),
            Method::ContractCheck => Some("ContractCheckParams"),
            Method::HandleRead => Some("HandleReadParams"),
            Method::SessionFork => Some("SessionForkParams"),
            Method::SessionPromote => Some("SessionPromoteParams"),
            Method::GraphGaps => Some("GraphGapsParams"),
            Method::AppLifecycle => Some("AppLifecycleParams"),
            Method::HttpSend => Some("HttpSendParams"),
            Method::ComponentMount => Some("ComponentMountParams"),
            Method::RequestList => Some("RequestListParams"),
        }
    }

    /// The `$defs` entry in `protocol.schema.json` that describes this
    /// method's result. `None` means the result is an empty object.
    pub fn result_def(self) -> Option<&'static str> {
        match self {
            Method::SessionNew => Some("SessionNewResult"),
            Method::SessionEnd | Method::SnapshotReport => None,
            Method::AppOpen => Some("AppOpenResult"),
            Method::ActPerform => Some("ActPerformResult"),
            Method::TreeGet => Some("TreeGetResult"),
            Method::AssertState | Method::AssertHistory => Some("AssertResult"),
            Method::TimelineQuery => Some("TimelineQueryResult"),
            Method::BuildRun | Method::TestRun => Some("RunResult"),
            Method::ClockAdvance => Some("ClockAdvanceResult"),
            Method::ClockNow => Some("ClockState"),
            Method::SnapshotSave | Method::SnapshotRestore => Some("SnapshotInfo"),
            Method::TimelineDiverge => Some("DivergeResult"),
            Method::ContractCheck => Some("ContractCheckResult"),
            Method::HandleRead => Some("HandleReadResult"),
            Method::SessionFork => Some("SessionForkResult"),
            Method::SessionPromote => Some("SessionPromoteResult"),
            Method::GraphGaps => Some("GraphGapsResult"),
            Method::AppLifecycle => Some("AppLifecycleResult"),
            Method::HttpSend => Some("HttpSendResult"),
            Method::ComponentMount => Some("ComponentMountResult"),
            Method::RequestList => Some("RequestListResult"),
        }
    }

    /// The method's wire name, such as `"session.new"`.
    pub fn as_str(self) -> &'static str {
        match self {
            Method::SessionNew => "session.new",
            Method::SessionEnd => "session.end",
            Method::AppOpen => "app.open",
            Method::ActPerform => "act.perform",
            Method::TreeGet => "tree.get",
            Method::AssertState => "assert.state",
            Method::AssertHistory => "assert.history",
            Method::TimelineQuery => "timeline.query",
            Method::BuildRun => "build.run",
            Method::TestRun => "test.run",
            Method::ClockAdvance => "clock.advance",
            Method::ClockNow => "clock.now",
            Method::SnapshotSave => "snapshot.save",
            Method::SnapshotRestore => "snapshot.restore",
            Method::SnapshotReport => "snapshot.report",
            Method::TimelineDiverge => "timeline.diverge",
            Method::ContractCheck => "contract.check",
            Method::HandleRead => "handle.read",
            Method::SessionFork => "session.fork",
            Method::SessionPromote => "session.promote",
            Method::GraphGaps => "graph.gaps",
            Method::AppLifecycle => "app.lifecycle",
            Method::HttpSend => "http.send",
            Method::ComponentMount => "component.mount",
            Method::RequestList => "request.list",
        }
    }

    /// The MCP tool that serves this method: its name with each `.` read
    /// as `_`, such as `session_new`. See `spec/agents.md`.
    pub fn mcp_tool(self) -> String {
        self.as_str().replace('.', "_")
    }

    /// The method an MCP tool serves, if any.
    pub fn from_mcp_tool(tool: &str) -> Option<Method> {
        Method::ALL.into_iter().find(|m| m.mcp_tool() == tool)
    }

    /// The CLI command for this method, after `spul`: its name split at
    /// the `.`, such as `["session", "new"]`.
    pub fn cli_command(self) -> [&'static str; 2] {
        let (noun, verb) = self
            .as_str()
            .split_once('.')
            .expect("every method is noun.verb");
        [noun, verb]
    }

    /// Whether the reply can grow, so the method takes `max_bytes` and its
    /// reply reports `bytes` and `handles`.
    pub fn is_bounded(self) -> bool {
        matches!(
            self,
            Method::ActPerform
                | Method::HttpSend
                | Method::TreeGet
                | Method::TimelineQuery
                | Method::TimelineDiverge
                | Method::ContractCheck
                | Method::BuildRun
                | Method::TestRun
                | Method::HandleRead
                | Method::GraphGaps
                | Method::RequestList
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub jsonrpc: String,
    pub id: u64,
    pub method: Method,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Response {
    Ok(OkResponse),
    Err(ErrResponse),
}

impl Response {
    pub fn ok(id: u64, result: Value) -> Self {
        Response::Ok(OkResponse {
            jsonrpc: JSONRPC.into(),
            id,
            result,
        })
    }

    pub fn err(id: Option<u64>, error: Error) -> Self {
        Response::Err(ErrResponse {
            jsonrpc: JSONRPC.into(),
            id,
            error,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OkResponse {
    pub jsonrpc: String,
    pub id: u64,
    pub result: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ErrResponse {
    pub jsonrpc: String,
    pub id: Option<u64>,
    pub error: Error,
}

/// An actionable error: its kind, any candidates, and the valid next calls.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Error {
    pub code: i64,
    pub message: String,
    /// Boxed, so that a `Result` with this error in it stays small.
    pub data: Box<ErrorData>,
}

impl Error {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Error {
            code: kind.code(),
            message: message.into(),
            data: Box::new(ErrorData {
                kind,
                error_code: None,
                candidates: Vec::new(),
                choices: None,
                next: Vec::new(),
            }),
        }
    }

    /// Says which problem this is, so that `spul explain` can tell more.
    pub fn with_code(mut self, code: ErrorCode) -> Self {
        self.data.error_code = Some(code.as_str().to_string());
        self
    }

    pub fn with_next(mut self, next: Vec<NextCall>) -> Self {
        self.data.next = next;
        self
    }

    pub fn with_candidates(mut self, candidates: Vec<Candidate>) -> Self {
        self.data.candidates = candidates;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ErrorData {
    pub kind: ErrorKind,
    /// The problem, in words, such as `no-browser`, when it has a code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    pub candidates: Vec<Candidate>,
    /// For a value that named nothing: the values that would have,
    /// closest first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<Choice>>,
    pub next: Vec<NextCall>,
}

/// A value that would have named something, with what it names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    ParseError,
    InvalidRequest,
    MethodNotFound,
    InvalidParams,
    NotFound,
    Ambiguous,
    NotActionable,
    NotIdle,
    NotImplemented,
    ToolError,
    /// The session was not granted a capability the call needs.
    CapabilityDenied,
}

impl ErrorKind {
    /// The JSON-RPC error code. Standard codes where JSON-RPC defines one,
    /// Spul's own range (-32000 to -32099) otherwise.
    pub fn code(self) -> i64 {
        match self {
            ErrorKind::ParseError => -32700,
            ErrorKind::InvalidRequest => -32600,
            ErrorKind::MethodNotFound => -32601,
            ErrorKind::InvalidParams => -32602,
            ErrorKind::ToolError => -32000,
            ErrorKind::NotImplemented => -32001,
            ErrorKind::NotFound => -32011,
            ErrorKind::Ambiguous => -32010,
            ErrorKind::NotActionable => -32012,
            ErrorKind::NotIdle => -32013,
            ErrorKind::CapabilityDenied => -32014,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Candidate {
    pub node: String,
    pub locator: Locator,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NextCall {
    pub method: Method,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
    /// What the call would do about the error, in one line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

/// What a session may do beyond driving its app in its world. See
/// `spec/agents.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    PassThrough,
    Record,
    RealClock,
    Promote,
    Fork,
}

impl Capability {
    pub const ALL: [Capability; 5] = [
        Capability::PassThrough,
        Capability::Record,
        Capability::RealClock,
        Capability::Promote,
        Capability::Fork,
    ];
}

/// Pass, fail, or a failure of Spul itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Pass,
    Fail,
    ToolError,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Finds an element by meaning, never by structure or position.
/// When several elements match and exactly one of them is not hidden, it is
/// that one; otherwise several matches are ambiguous.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Locator {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// The whole accessible name. Runs of whitespace count as one space, here
    /// and in `contains`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// A part of the accessible name, in place of `name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contains: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub within: Option<Box<Locator>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
}

/// One element of the semantic tree, as a user perceives it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub id: String,
    pub role: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    pub states: Vec<String>,
    pub actions: Vec<String>,
    pub bounds: Bounds,
    /// Which layer drew this subtree; absent means its parent's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<Owner>,
    pub children: Vec<Node>,
}

/// Which layer drew a subtree. See `spec/platforms.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Owner {
    /// A web page's DOM, in a browser.
    Page,
    /// A native app's own views.
    App,
    /// A web page embedded in a native app.
    WebView,
    /// The operating system's UI over the app.
    System,
    /// What surrounds the app and is not the app's, such as browser dialogs.
    Host,
}

impl Owner {
    pub const ALL: [Owner; 5] = [
        Owner::Page,
        Owner::App,
        Owner::WebView,
        Owner::System,
        Owner::Host,
    ];
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TreeDiff {
    pub from_version: u64,
    pub to_version: u64,
    pub ops: Vec<TreeOp>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum TreeOp {
    Add {
        parent: String,
        index: u64,
        node: Node,
    },
    Remove {
        id: String,
    },
    /// The root itself was replaced, as by a navigation: `node` is the
    /// whole new tree. It is the only op in its diff.
    Root {
        node: Node,
    },
    Change {
        id: String,
        fields: NodeFields,
    },
}

/// The fields of a node that changed. Absent means unchanged.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeFields {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub states: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<Bounds>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

/// From the in-page probe to the daemon.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum ProbeMessage {
    #[serde(rename = "tree.diff")]
    TreeDiff { diff: TreeDiff },
    #[serde(rename = "idle")]
    Idle {
        version: u64,
        /// When the page's next soon timer falls due, as a `Date.now`
        /// value; see "Due soon" in `spec/probe.md`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        soon_due_ms: Option<f64>,
    },
    #[serde(rename = "busy")]
    Busy {
        reasons: Vec<String>,
        /// As on `Idle`. The message is sent again when this changes.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        soon_due_ms: Option<f64>,
    },
    #[serde(rename = "version")]
    Version { version: u64 },
    #[serde(rename = "log")]
    Log { level: LogLevel, text: String },
    /// A timer or time source the clock probe could not take over. It runs
    /// on real time; the daemon records it as an escaped clock event.
    #[serde(rename = "clock.escaped")]
    ClockEscaped {
        api: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// The server's markup is one this framework will hydrate, and the
    /// probe cannot tell when it has. Settling does not wait for it.
    #[serde(rename = "hydration.unknown")]
    HydrationUnknown {
        framework: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
}

/// The BiDi channel the in-page probe sends [`ProbeMessage`]s on: the
/// preload function's one argument posts on it. See `spec/probe.md`.
pub const PROBE_CHANNEL: &str = "spul.probe";

/// The property of `globalThis` that holds the probe hook,
/// `{ handlers, call, version }`. The daemon calls
/// `globalThis.__spulProbe.call(command)` with a [`ProbeCommand`].
pub const PROBE_GLOBAL: &str = "__spulProbe";

/// The busy reason a fresh probe reports until its page's load event.
pub const BUSY_LOAD: &str = "load";

/// The busy reason for an input the page has not finished handling.
pub const BUSY_INPUT: &str = "input";

/// The busy reason for a timer due at or before the clock's position that
/// has not finished running.
pub const BUSY_TIMER: &str = "timer";

/// The busy reason that marks a move of the virtual clock: each
/// `clock.advance` produces exactly one busy with only this reason.
pub const BUSY_CLOCK: &str = "clock";

/// The busy reason that marks a lifecycle event: each `app.lifecycle`
/// produces exactly one busy with only this reason.
pub const BUSY_LIFECYCLE: &str = "lifecycle";

/// The busy reason while markup the server sent is not live yet, because
/// the framework that will take it over has not.
pub const BUSY_HYDRATION: &str = "hydration";

/// From the daemon to the in-page probe. The reply is a [`ProbeSnapshot`]
/// for `snapshot`, a [`ProbeHitTest`] for `hitTest`, a [`ProbeWheel`] or
/// `null` for `wheel`, a [`ProbeChoice`] or `null` for `choose`, a
/// [`ProbeFilling`] or `null` for `fill`, `true` or `false` for `chosen`,
/// `filled` and `drag.ended`, a [`ProbeClockState`] for `clock.advance`,
/// `clock.set` and `clock.now`, `true`, `false` or `null` for `answer.taken`, and `null` for
/// `register`, `mark`, `drag.held`, `drag.released`, `navigation.ended`,
/// `tab.opened`, `import.started` and `import.ended`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum ProbeCommand {
    #[serde(rename = "snapshot")]
    Snapshot,
    #[serde(rename = "hitTest")]
    HitTest { x: f64, y: f64 },
    /// Asks how to scroll the node `node` into view if a panel, not the page,
    /// cuts it off. Replies with the next turn of the wheel, or null if no
    /// panel does, none can be reached or there is no such node.
    #[serde(rename = "wheel")]
    Wheel {
        node: String,
        /// The part of the node to bring into view, in viewport CSS pixels,
        /// as when it is a frame and what matters is something in it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bounds: Option<Bounds>,
    },
    /// Gets the `<select>` of the option `node` ready for the keys that choose
    /// it, once a click has opened its list. Marks an input as the browser says
    /// that it is chosen, before the page hears of it. Replies a [`ProbeChoice`] with
    /// those keys, or null, with nothing done, if there is no such option any
    /// more, or it is disabled or hidden.
    #[serde(rename = "choose")]
    Choose { node: String },
    /// Ends the last `choose`, once its keys are pressed or will not be, and
    /// closes the list. Replies whether the option was chosen.
    #[serde(rename = "chosen")]
    Chosen,
    /// Asks how to type `text` into the field `node`, which has the focus, where
    /// the browser gives the field parts of its own, such as a date input.
    /// `locale` is the language of the browser itself, which orders those parts.
    /// Replies a [`ProbeFilling`], or null for any other field.
    #[serde(rename = "fill")]
    Fill {
        node: String,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        locale: Option<String>,
    },
    /// Ends the last `fill`, once its keys are pressed or will not be. Replies
    /// whether the field took the text.
    #[serde(rename = "filled")]
    Filled,
    /// The daemon holds the mouse button down to drag something, and has just
    /// pressed it or moved the mouse. Marks an input. Until the button is
    /// released, that it is down keeps the page busy no more. Replies null.
    #[serde(rename = "drag.held")]
    DragHeld,
    /// The daemon has released the button. Marks an input, and keeps the page
    /// busy until a drag that the browser carries by itself (of a `draggable`
    /// element) has ended. Replies null.
    #[serde(rename = "drag.released")]
    DragReleased,
    /// Asks, once the page has settled after
    /// [`DragReleased`](Self::DragReleased), whether the drag ended. Replies
    /// false if the browser still carries the element.
    #[serde(rename = "drag.ended")]
    DragEnded,
    #[serde(rename = "register")]
    Register { work: String, periodic: bool },
    /// Marks what the page may not have been told of: an input (a hover) or
    /// a step in the tab's history. The probe reports busy with the single
    /// `reason`, "input" without one, then idle or busy as usual. Replies
    /// null.
    #[serde(rename = "mark")]
    Mark {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<MarkReason>,
    },
    /// Moves the page's virtual clock to `to_ms` (a `Date.now` value),
    /// running each timer and animation frame due on the way, in due order.
    #[serde(rename = "clock.advance")]
    ClockAdvance { to_ms: f64 },
    /// Puts the virtual clock of a page that began at an earlier time at
    /// `to_ms`, as if it had begun that much later: nothing runs, and each
    /// pending timer has as long to go as before.
    #[serde(rename = "clock.set")]
    ClockSet { to_ms: f64 },
    /// Reads the page's virtual clock.
    #[serde(rename = "clock.now")]
    ClockNow,
    /// The page's navigation to `url` ended and brought no new page (a
    /// download, an answer with no content, a failure): the probe stops
    /// waiting for one. `download` says that it was for a file, which the
    /// browser has or gave up on: that ends one wait, not all for `url`, and
    /// the first one for any file if none is for `url`. Replies null.
    #[serde(rename = "navigation.ended")]
    NavigationEnded {
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        download: Option<bool>,
    },
    /// The page has opened a tab, which the daemon knows of now: the probe
    /// stops waiting for it. Replies null.
    #[serde(rename = "tab.opened")]
    TabOpened,
    /// The document asked for `url`, a script, a style sheet or a preload
    /// that its HTML did not name: the probe reports the page busy until
    /// [`ImportEnded`](Self::ImportEnded), and then until the code has run.
    /// `called` says that it is a call to `import()`, as far as the browser
    /// can tell. Replies null.
    #[serde(rename = "import.started")]
    ImportStarted { url: String, called: bool },
    /// The request that [`ImportStarted`](Self::ImportStarted) named is
    /// over. `loaded` says that it brought the code. Replies null.
    #[serde(rename = "import.ended")]
    ImportEnded { url: String, loaded: bool },
    /// Asks what becomes of the document's `fetch`, `XMLHttpRequest` or script
    /// element that runs as soon as it comes, of this method and URL (the
    /// first one, if it is redirected). Replies true once the page has taken
    /// the answer: read its body, or run the script or heard that it failed,
    /// and run the tasks that this set off. Replies false if the page gave up
    /// on the request, and null if it knows of none that it was not asked
    /// about before.
    #[serde(rename = "answer.taken")]
    AnswerTaken { method: String, url: String },
}

/// The probe's reply to [`ProbeCommand::Snapshot`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProbeSnapshot {
    pub version: u64,
    pub root: Node,
    /// The frames in this document's tree, in document order.
    /// `globalThis.__spulProbe.frames` has their windows, in the same order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frames: Vec<ProbeFrame>,
}

/// Where a frame shows its page. A point `x`, `y` of the frame's viewport is
/// at `left + x * scale`, `top + y * scale` of its parent's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProbeFrame {
    /// The id of the frame's own node in its parent's tree.
    pub node: String,
    pub left: f64,
    pub top: f64,
    pub scale: f64,
}

/// The probe's reply to [`ProbeCommand::HitTest`]: the id of the node at
/// the point, or `None` when no node is there.
pub type ProbeHitTest = Option<String>;

/// The probe's reply to [`ProbeCommand::Wheel`]: turn the wheel at `x` and
/// `y`, viewport CSS pixels, by `dx` and `dy`, to the right and down.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProbeWheel {
    pub x: f64,
    pub y: f64,
    pub dx: f64,
    pub dy: f64,
}

/// The reply to `fill`. Without `keys` nothing was done: the text is not
/// written as `takes` shows, or without `takes` either, no keys can set the
/// field: none do, or it does not have the focus.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProbeFilling {
    /// The keys to press and release one after the other, each as WebDriver
    /// writes it. The probe marks an input for each.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keys: Option<Vec<String>>,
    /// How a text for the field is written, such as `2026-12-31`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub takes: Option<String>,
}

/// The reply to `choose`: what chooses the option.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProbeChoice {
    /// The keys to press and release one after the other, each as WebDriver
    /// writes it. If the option is chosen already they close the list, or
    /// there are none.
    pub keys: Vec<String>,
    /// How many inputs the probe marks as they are pressed: each key that the
    /// page hears, and the choice unless the option is chosen already.
    pub marks: usize,
}

/// The clock probe's reply to `clock.advance` and `clock.now`. Times are
/// `Date.now` values.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProbeClockState {
    pub now_ms: f64,
    /// Timers and animation frames this command ran (0 for `clock.now`).
    pub fired: u64,
    pub pending: u64,
    /// When the earliest pending timer is due; `None` (null) when none is.
    #[serde(deserialize_with = "nullable")]
    pub next_due_ms: Option<f64>,
}

/// What the clock probe starts from in a new document. The daemon writes
/// it into the clock probe's preload function and replaces that preload
/// script whenever the clock moves.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProbeClockConfig {
    /// The virtual clock's position, a `Date.now` value.
    pub now_ms: f64,
    pub seed: u32,
    /// The world's `clock.soon_ms`. Without it the probe reports no soon
    /// timers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soon_ms: Option<u32>,
}

/// The variables Spul sets in a service that carries a probe: the
/// daemon's WebSocket URL for service probes, the token that admits this
/// one, and the service's name. See `spec/probe.md`.
pub const SERVICE_PROBE_ENV: [&str; 3] = ["SPUL_PROBE_URL", "SPUL_PROBE_TOKEN", "SPUL_SERVICE"];

/// From a service probe to the daemon, one per WebSocket text frame. The
/// first is `hello`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ServiceProbeMessage {
    /// Opens the connection with the token the probe was given.
    Hello {
        /// Always 1.
        protocol: u64,
        service: String,
        /// The runtime and its version, such as `python 3.12.4`.
        runtime_version: String,
        pid: u64,
        token: String,
        /// The probe's name and version.
        probe: String,
    },
    /// The service's pending work, whenever it changes. Idle when `items`
    /// is empty.
    Work {
        items: Vec<ServiceWork>,
        /// When the earliest timer not yet due falls due (a `Date.now`
        /// value); `None` (null) when none is waiting.
        #[serde(deserialize_with = "nullable")]
        next_due_ms: Option<f64>,
    },
    /// A time source, thread or native extension the probe could not take
    /// over. It runs on real time.
    Escaped {
        api: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// The probe refused a connection to another machine that did not go
    /// through Spul's proxy.
    Blocked {
        host: String,
        port: u16,
    },
    Log {
        level: LogLevel,
        text: String,
    },
    /// Something the service did, for the timeline's service stream.
    Record {
        origin: Origin,
        body: ServiceBody,
    },
    /// The answer to the command with the same id: exactly one of
    /// `result` and `error`. A `result` of `null` is `Some(Value::Null)`.
    Reply {
        id: u64,
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        result: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
}

/// What kind of pending work a [`ServiceWork`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkKind {
    Request,
    Job,
    Timer,
    Message,
    Other,
}

/// One piece of a service's pending work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceWork {
    pub kind: WorkKind,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Declared periodic work, which settling never waits for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub periodic: Option<bool>,
    /// A job that waits to run, here or in another process of the service, or
    /// a message that queues jobs which have no id yet and is named after the
    /// queue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_id: Option<String>,
}

/// From the daemon to a service probe. `welcome` answers `hello`; every
/// other command is answered by a [`ServiceProbeMessage::Reply`] with its
/// id: `clock.advance` and `clock.now` with a [`ProbeClockState`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum ServiceProbeCommand {
    /// Admits the probe and tells it the world's clock and seed.
    #[serde(rename = "welcome")]
    Welcome {
        session: String,
        clock: ClockMode,
        now_ms: f64,
        seed: u32,
        /// The service's declared periodic work.
        periodic: Vec<crate::services::PeriodicWork>,
    },
    #[serde(rename = "clock.advance")]
    ClockAdvance { id: u64, to_ms: f64 },
    #[serde(rename = "clock.now")]
    ClockNow { id: u64 },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionNewParams {
    /// The capabilities to grant; all of them when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Vec<Capability>>,
    /// The test this session checks, as `RunItem::name` gives it; the
    /// daemon records it as the session's run's test.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test: Option<String>,
    /// What drives the app; a browser when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<SessionClient>,
    /// The dependency hash of the code the session's test runs on,
    /// recorded as its run's `dep_hash`; the daemon's own when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dep_hash: Option<String>,
}

/// Where a test runner's process loads the service probe, as `SPUL_PROBE_URL`
/// and `SPUL_PROBE_TOKEN`, with `SPUL_SERVICE` set to `test`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProbeAccess {
    pub url: String,
    pub token: String,
}

/// What drives a session's app. See `spec/services.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionClient {
    Browser,
    /// A browserless session: the slice runs and `http.send` drives it.
    None,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionNewResult {
    pub session: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// Where the session's app runs; absent means web.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<Platform>,
    /// What drives the app; a browser when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<SessionClient>,
    /// For a browserless session: where a test runner's own process loads
    /// the service probe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<ProbeAccess>,
    /// The capabilities granted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Vec<Capability>>,
    /// The snapshot the session's test starts from, when its world names
    /// one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<SessionSnapshot>,
}

/// The snapshot a session's test starts from: its key, its id, and whether
/// the session was restored from it before `session.new` answered. When
/// `restored` is false nothing has saved that id yet, and this session only
/// builds it (its run is not recorded as a run of the test): the client
/// builds the state with the setup function in this session, saves it with
/// `snapshot.save` and this key, ends this session, and starts a new
/// session for the test, which is restored from it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionSnapshot {
    pub name: String,
    pub setup: String,
    pub inputs: String,
    pub id: String,
    pub restored: bool,
    /// The snapshot's check function, when this session only runs it: the
    /// client calls it, and says how it went with `snapshot.report`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
}

impl SessionSnapshot {
    /// The snapshot `key` names, restored or not.
    pub fn new(key: &SnapshotKey, restored: bool) -> Self {
        SessionSnapshot {
            name: key.name.clone(),
            setup: key.setup.clone(),
            inputs: key.inputs.clone(),
            id: key.id(),
            restored,
            check: None,
        }
    }

    /// Its key, as `snapshot.save` takes it.
    pub fn key(&self) -> SnapshotKey {
        SnapshotKey {
            name: self.name.clone(),
            setup: self.setup.clone(),
            inputs: self.inputs.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionRef {
    pub session: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppOpenParams {
    pub session: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppOpenResult {
    pub version: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Intent {
    #[default]
    Tap,
    Type,
    Choose,
    Scroll,
    Hover,
    Press,
    Upload,
    Drag,
    /// Ticks a checkbox or the like, or picks a radio button. It is pressed
    /// only if it is not ticked yet.
    Check,
    /// Takes the tick away, pressing only if there is one.
    Uncheck,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActPerformParams {
    pub session: String,
    pub intent: Intent,
    /// What to act on. Only `press` goes without: its key then goes to
    /// whatever has the focus.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locator: Option<Locator>,
    /// What to type, or the accessible name of the option to choose in the
    /// `<select>` or the listbox that `locator` finds. `choose` needs none if
    /// `locator` finds the option itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// What `press` presses: a character or the name of a key, after the
    /// modifiers held with it, as in `Shift+Tab`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// The files that `upload` picks, by their paths from the root of the
    /// repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<String>>,
    /// Where `drag` lets go of what `locator` finds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<Locator>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
}

impl ActPerformParams {
    /// What to act on, or an error that says the intent needs it.
    pub fn locator(&self) -> Result<&Locator, Error> {
        self.locator.as_ref().ok_or_else(|| {
            let intent = serde_json::to_value(self.intent).unwrap_or_default();
            Error::new(
                ErrorKind::InvalidParams,
                format!(
                    "{} needs a locator",
                    intent.as_str().unwrap_or("the intent")
                ),
            )
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActPerformResult {
    pub outcome: Outcome,
    pub received_by: String,
    pub diff: TreeDiff,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    /// When the diff was cut to fit `max_bytes`: handles for the rest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handles: Option<Vec<String>>,
    /// The files the browser saved because of the action.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub downloads: Option<Vec<Download>>,
}

/// A file the browser saved for the person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Download {
    /// The name the browser suggested.
    pub name: String,
    pub bytes: u64,
    /// Reads what is in it (`handle.read`).
    pub handle: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TreeGetParams {
    pub session: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TreeGetResult {
    pub version: u64,
    pub root: Node,
    pub bytes: u64,
    pub handles: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateExpectation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Whether it is ticked; one partly ticked is neither.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected: Option<bool>,
    /// Whether it says it is the current one of its set (`aria-current`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<bool>,
    /// How many elements the locator finds that are not hidden. Goes alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u64>,
    /// The page's address, where `*` matches any run of characters. One that
    /// starts with `/` is compared with what comes after the origin. Goes
    /// alone, without a locator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// With a `locator`, `expect` is about what it finds. Without one it is `url`,
/// about the page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssertStateParams {
    pub session: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locator: Option<Locator>,
    pub expect: StateExpectation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryPredicate {
    Once,
    Never,
    Before,
}

/// Which events a history assertion counts: those on `stream` that match
/// every field given. A network request counts once, at its first step, and
/// each hop of a redirect is one of its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventMatcher {
    pub stream: Stream,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locator: Option<Locator>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The event's origin process, such as `service:pricing`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ServiceEventKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<ServiceEventPhase>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<String>,
}

/// The kind of a service event an [`EventMatcher`] names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceEventKind {
    Request,
    Query,
    Job,
}

/// The phase of a service request or job an [`EventMatcher`] names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceEventPhase {
    Received,
    Answered,
    Queued,
    Started,
    Finished,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssertHistoryParams {
    pub session: String,
    pub predicate: HistoryPredicate,
    pub subject: EventMatcher,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other: Option<EventMatcher>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssertResult {
    pub outcome: Outcome,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub events: Option<Vec<u64>>,
    /// The problem, in words, such as `request-not-answered`, when it has a
    /// code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    /// When nothing matches the locator: what is closest to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidates: Option<Vec<Candidate>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimelineQueryParams {
    pub run: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub streams: Option<Vec<Stream>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimelineQueryResult {
    pub events: Vec<Event>,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handles: Option<Vec<String>>,
}

/// Which of a run's HTTP requests to list: those that match both `url` and
/// `method`, where given.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestListParams {
    pub run: String,
    /// The whole URL, where `*` matches any run of characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Compared without regard to case.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestListResult {
    pub requests: Vec<SentRequest>,
    pub bytes: u64,
    pub handles: Vec<String>,
}

/// One request the app sent, and how it ended. At most one of `json`, `text`
/// and `handle` is there; with none, it sent no body, unless it is `unread`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SentRequest {
    /// The seq of its first event.
    pub seq: u64,
    /// Where it came from, such as `service:orders` or `browser`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<String>,
    pub method: String,
    pub url: String,
    /// The last step the run has of it.
    pub phase: NetworkPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_by: Option<AnsweredBy>,
    /// What it sent, when that is a JSON object or array.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub json: Option<Value>,
    /// What it sent, when that is other text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Reads what it sent (`handle.read`), when that is not text or is too long
    /// to be here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    /// `true` when it may have sent a body that the run does not have.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unread: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildRunParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub targets: Option<Vec<String>>,
    /// Builds only the targets it keeps, of `targets` or of all, and
    /// everything they depend on. Read as `test.run`'s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Selection {
    All,
    Affected,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestRunParams {
    pub selection: Selection,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemOutcome {
    Pass,
    Fail,
    ToolError,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunItem {
    pub name: String,
    pub outcome: ItemOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The problem, in words, such as `no-browser`, when it has a code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    /// What is known of one that did not pass, beside the line of `reason`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<Box<ItemDetails>>,
}

/// What is known of a test that did not pass, in parts.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemDetails {
    /// What the test's own error said, with its line breaks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The line of the test that failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<Place>,
    /// The locator that did not find one element.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub looked_for: Option<Locator>,
    /// How many it matched: 0, or 2 and up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched: Option<u64>,
    /// What the test can look for instead, closest first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidates: Option<Vec<Suggestion>>,
    /// The run the test's own session recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed: Option<FirstChange>,
    /// What the test printed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
}

/// A line of the project's own code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Place {
    /// From the repository's root, `/`-separated.
    pub file: String,
    pub line: u64,
    /// The line itself, without its indent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// An element a test can look for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Suggestion {
    pub locator: Locator,
    /// As a test written with the client says it, from the app on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

/// The first difference between a failing test's run and the last that
/// passed, as `timeline.diverge` gives it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FirstChange {
    pub baseline: String,
    pub line: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunResult {
    pub outcome: Outcome,
    pub run: String,
    pub items: Vec<RunItem>,
    /// Why the run came out as it did, when no item says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The code of the problem `reason` describes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    /// When items were cut to fit `max_bytes`: handles for the rest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handles: Option<Vec<String>>,
}

/// Where `clock.advance` moves the clock to, besides a duration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClockTarget {
    NextTimer,
}

/// Exactly one of `ms` and `to`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClockAdvanceParams {
    pub session: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<ClockTarget>,
}

/// The session's clock. `t` and `next_due` are nanoseconds on the run
/// clock, the space of [`Event::t`]; `wall_ms` is what `Date.now` returns.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClockState {
    pub mode: ClockMode,
    pub t: u64,
    pub wall_ms: f64,
    pub pending: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_due: Option<u64>,
}

/// Where the clock moved, how many timers fired, and the clock afterwards.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClockAdvanceResult {
    pub from: u64,
    pub to: u64,
    pub fired: u64,
    pub wall_ms: f64,
    pub pending: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_due: Option<u64>,
}

/// What a snapshot is built from. Its [`id`](SnapshotKey::id) is a hash of
/// these three, so a changed setup function or device gives a new snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotKey {
    pub name: String,
    /// The setup function: a module path relative to `spul.toml`,
    /// optionally `#export`.
    pub setup: String,
    /// The dependency hash of the setup function and the device settings.
    pub inputs: String,
}

impl SnapshotKey {
    /// `sha256:<hex>` of `spul.snapshot.v1\n<name>\n<setup>\n<inputs>`.
    pub fn id(&self) -> String {
        use sha2::{Digest, Sha256};
        let text = format!(
            "spul.snapshot.v1\n{}\n{}\n{}",
            self.name, self.setup, self.inputs
        );
        let digest = Sha256::digest(text.as_bytes());
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        format!("sha256:{hex}")
    }
}

/// Saves the browser state of the session's user context as the snapshot
/// for this key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotSaveParams {
    pub session: String,
    pub name: String,
    pub setup: String,
    pub inputs: String,
}

/// Which way `contract.check` checks a service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContractDirection {
    /// Replay recorded requests to the service against it as it is now.
    Receiver,
    /// Replay the same requests, and compare the calls the service makes
    /// to answer them with the recorded ones.
    Sender,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContractCheckParams {
    pub service: String,
    pub direction: ContractDirection,
    /// Narrows the tapes checked, by path from the repository root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tapes: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContractCheckResult {
    pub outcome: Outcome,
    pub run: String,
    /// Exchanges compared.
    pub checked: u64,
    pub findings: Vec<ContractFinding>,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handles: Option<Vec<String>>,
}

/// Which side of an exchange broke its contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExchangeSide {
    Request,
    Response,
}

/// One exchange that broke its contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContractFinding {
    pub tape: String,
    pub entry: u64,
    pub side: ExchangeSide,
    /// The first place the shapes differ, in one line.
    pub line: String,
    /// The blob holding the recorded body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded: Option<String>,
    /// The blob holding the new body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual: Option<String>,
}

impl SnapshotSaveParams {
    pub fn key(&self) -> SnapshotKey {
        SnapshotKey {
            name: self.name.clone(),
            setup: self.setup.clone(),
            inputs: self.inputs.clone(),
        }
    }
}

/// Replaces the session's browser state with a saved snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotRestoreParams {
    pub session: String,
    pub id: String,
}

/// How a session's work on its test's snapshot went: its check passed, or
/// its check or the setup function failed, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotReportParams {
    pub session: String,
    /// The reason, in one line. Absent when the check passed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
}

/// A saved snapshot and the blob that holds its [`SnapshotState`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotInfo {
    pub id: String,
    pub name: String,
    pub blob: String,
    pub bytes: u64,
    /// The names of the databases saved with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub databases: Option<Vec<String>>,
}

/// The browser state a snapshot holds.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotState {
    pub cookies: Vec<SnapshotCookie>,
    pub origins: Vec<SnapshotOrigin>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SameSite {
    Strict,
    Lax,
    None,
    /// The browser's default, for a cookie set without the attribute.
    Default,
}

/// A cookie, as BiDi's `network.Cookie` gives it, except for its expiry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotCookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    pub http_only: bool,
    pub secure: bool,
    pub same_site: SameSite,
    /// How `value` is written: UTF-8 text when absent, or base64 bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<crate::world::BodyEncoding>,
    /// Seconds from when the snapshot was saved until the cookie expires,
    /// so a snapshot restored later still has the cookie for that long;
    /// `None` for a session cookie.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_in: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotOrigin {
    pub origin: String,
    pub local_storage: std::collections::BTreeMap<String, String>,
    pub session_storage: std::collections::BTreeMap<String, String>,
    pub indexed_db: Vec<SnapshotDatabase>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotDatabase {
    pub name: String,
    pub version: u64,
    pub stores: Vec<SnapshotStore>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotStore {
    pub name: String,
    /// `None` (null) for out-of-line keys.
    #[serde(deserialize_with = "nullable")]
    pub key_path: Option<KeyPath>,
    pub auto_increment: bool,
    pub indexes: Vec<SnapshotIndex>,
    pub records: Vec<SnapshotRecord>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotIndex {
    pub name: String,
    #[serde(deserialize_with = "nullable")]
    pub key_path: Option<KeyPath>,
    pub unique: bool,
    pub multi_entry: bool,
}

/// An IndexedDB key path: one path or several.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum KeyPath {
    One(String),
    Many(Vec<String>),
}

/// One IndexedDB record. Keys and values are JSON.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotRecord {
    pub key: Value,
    pub value: Value,
}

/// Compares a run's timeline with a baseline's. `baseline` defaults to the
/// last passing run of the same test at the nearest ancestor commit, or for
/// a run on changed files an earlier pass on such files (`spec/diverge.md`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DivergeParams {
    pub run: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DivergeOutcome {
    Same,
    Diverged,
}

/// The reply to `timeline.diverge`. `first` is present exactly when the
/// outcome is [`DivergeOutcome::Diverged`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DivergeResult {
    pub run: String,
    pub baseline: String,
    pub outcome: DivergeOutcome,
    /// Events matched before the first difference, or in all.
    pub aligned: u64,
    /// Both runs have the same `dep_hash`.
    pub same_inputs: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first: Option<Divergence>,
    /// Present when the same inputs gave different outcomes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nondeterminism: Option<Nondeterminism>,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handles: Option<Vec<String>>,
}

/// Undeclared nondeterminism: the dependency that escaped, where Spul can
/// tell.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Nondeterminism {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escaped: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DivergenceKind {
    /// Both runs have an event here and they differ.
    Changed,
    /// The baseline has an event this run lacks.
    Missing,
    /// This run has an event the baseline lacks.
    Extra,
}

/// The first difference between two timelines.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Divergence {
    pub kind: DivergenceKind,
    /// The one-line report CI prints.
    pub line: String,
    /// The value that differs, in this run and in the baseline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<String>,
    /// This run's event; absent when the kind is `missing`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<Event>,
    /// The baseline's event; absent when the kind is `extra`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counterpart: Option<Event>,
    /// The process the differing event happened in, when it has an origin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<String>,
    /// The earlier events in the same trace that differ too, from the
    /// nearest cause to the deepest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub causes: Option<Vec<Cause>>,
    pub frames: DivergenceFrames,
}

/// One link in a divergence's chain of causes: an earlier event in the
/// same trace that differs. At least one of `seq` and `baseline_seq`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cause {
    pub process: String,
    pub line: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_seq: Option<u64>,
}

/// The frames just before and after the difference, in each run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DivergenceFrames {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<FrameRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<FrameRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_before: Option<FrameRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_after: Option<FrameRef>,
}

/// Reads a part a bounded reply cut, by its handle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandleReadParams {
    pub handle: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
}

/// The part, in the shape it would have had in place.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandleReadResult {
    /// The part; for stored bytes (a frame's image), the bytes in base64.
    pub value: Value,
    /// The format of stored bytes the handle read, such as `image/png`;
    /// absent for any other part.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
    pub bytes: u64,
    pub handles: Vec<String>,
}

/// Branches a new session from a point (`seq`) in a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionForkParams {
    pub run: String,
    pub seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Vec<Capability>>,
}

/// A point in a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunPoint {
    pub run: String,
    pub seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionForkResult {
    pub session: String,
    pub run: String,
    pub from: RunPoint,
    /// The snapshot it was restored from; absent when it started empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<String>,
    /// Actions replayed to reach the point.
    pub replayed: u64,
    pub capabilities: Vec<Capability>,
}

/// The language `session.promote` writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestLanguage {
    Typescript,
}

/// Writes a session's actions and assertions as a test.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionPromoteParams {
    pub session: String,
    pub name: String,
    pub language: TestLanguage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionPromoteResult {
    pub path: String,
    pub test: String,
    pub run: String,
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tape: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<String>,
}

/// One of the lists `graph.gaps` returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GapList {
    Run,
    Unexercised,
    Unverified,
    Blocked,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphGapsParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lists: Option<Vec<GapList>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphGapsResult {
    pub base: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<Vec<GapFinding>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unexercised: Option<Vec<GapFinding>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unverified: Option<Vec<GapFinding>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked: Option<Vec<GapFinding>>,
    pub bytes: u64,
    pub handles: Vec<String>,
}

/// One finding: what it is about, a one-line report, the tests involved
/// and the calls that act on it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GapFinding {
    pub id: String,
    pub target: String,
    pub line: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tests: Option<Vec<String>>,
    pub next: Vec<NextCall>,
}

/// A frame event: its run, its seq and the blob holding the image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameRef {
    pub run: String,
    pub seq: u64,
    pub blob: String,
    /// Reads the image through `handle.read`, where the daemon gives one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
}

/// Where a session's app runs, as a fact. See `spec/platforms.md`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Platform {
    pub name: PlatformName,
    /// For web only, the browser.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser: Option<String>,
    /// The browser's version for web, the operating system's otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form: Option<Form>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlatformName {
    Web,
    Android,
    Ios,
}

impl PlatformName {
    pub const ALL: [PlatformName; 3] =
        [PlatformName::Web, PlatformName::Android, PlatformName::Ios];
}

/// A device's form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Form {
    Desktop,
    Tablet,
    Phone,
}

impl Form {
    pub const ALL: [Form; 3] = [Form::Desktop, Form::Tablet, Form::Phone];
}

/// Something the platform does to the app. See `spec/platforms.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lifecycle {
    Background,
    Foreground,
    Terminate,
    OpenLink,
    Push,
    InstallOver,
    Back,
    Forward,
    Reload,
    CloseTab,
    Offline,
    Online,
}

impl Lifecycle {
    pub const ALL: [Lifecycle; 12] = [
        Lifecycle::Background,
        Lifecycle::Foreground,
        Lifecycle::Terminate,
        Lifecycle::OpenLink,
        Lifecycle::Push,
        Lifecycle::InstallOver,
        Lifecycle::Back,
        Lifecycle::Forward,
        Lifecycle::Reload,
        Lifecycle::CloseTab,
        Lifecycle::Offline,
        Lifecycle::Online,
    ];
}

/// What the probe's `mark` marks: a busy reason ([`BUSY_INPUT`] or
/// [`BUSY_LIFECYCLE`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkReason {
    Input,
    Lifecycle,
}

/// `app.lifecycle`: `url` goes with `open_link` and `payload` with `push`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppLifecycleParams {
    pub session: String,
    pub event: Lifecycle,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<serde_json::Map<String, Value>>,
}

/// The tree version once the app settled, and the seq of the event's record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppLifecycleResult {
    pub version: u64,
    pub seq: u64,
}

/// `http.send`: one request in at the edge of the session's slice. At most
/// one of `body` (sent as JSON) and `text`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HttpSendParams {
    pub session: String,
    pub service: String,
    pub method: String,
    /// The path and query, from `/`.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<std::collections::BTreeMap<String, String>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub body: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
}

/// How an `http.send` request ended, once the slice has settled.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HttpSendResult {
    pub outcome: HttpOutcome,
    /// For `answered`: the response's status and headers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<std::collections::BTreeMap<String, String>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub body: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// For `failed`: how the connection failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<HttpFailure>,
    /// The request's record on the action stream.
    pub seq: u64,
    pub bytes: u64,
    pub handles: Vec<String>,
}

/// How an `http.send` request ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HttpOutcome {
    Answered,
    /// The slice settled before the service answered: it waits on the clock.
    Pending,
    Failed,
}

/// How a connection failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HttpFailure {
    Refused,
    Reset,
}

/// `component.mount`: one component, alone, with props, in its harness page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentMountParams {
    pub session: String,
    /// A key of the `[components]` table.
    pub component: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub props: Option<serde_json::Map<String, Value>>,
}

/// The tree version once the mounted component settled, the harness page's
/// URL and the seq of the mount's record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentMountResult {
    pub version: u64,
    pub url: String,
    pub seq: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_snapshot_carries_its_keys_id_and_gives_the_key_back() {
        let key = SnapshotKey {
            name: "two-runs-one-failed".into(),
            setup: "e2e/snapshots/runs.ts#twoRunsOneFailed".into(),
            inputs: format!("sha256:{}", "ab".repeat(32)),
        };
        let snapshot = SessionSnapshot::new(&key, true);
        assert_eq!(snapshot.id, key.id());
        assert!(snapshot.restored);
        assert_eq!(snapshot.key(), key);
    }
}
