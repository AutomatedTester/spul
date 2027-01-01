//! Fakes of the neighbouring crates, so the pipeline is tested without
//! a browser: a page that is both the browser session and the tree source,
//! a resolver, and an in-memory timeline.

use std::collections::VecDeque;
use std::sync::Mutex;

use async_trait::async_trait;
use serde_json::Value;
use spul_browser::BrowserSession;
use spul_protocol::{
    protocol::{Bounds, Candidate, HistoryPredicate, Locator, Node, ProbeAttributes, ProbeMessage},
    timeline::{Event, Origin, RunOutcome, Stream},
    tool::{ToolError, ToolResult},
};
use spul_semantic::{Look, Resolution, TreeSource};
use spul_timeline::{Hash, Query, TimelineReader, TimelineWriter};

/// Builds a node with no children.
pub fn node(id: &str, role: &str, name: &str, b: (f64, f64, f64, f64)) -> Node {
    Node {
        id: id.into(),
        role: role.into(),
        name: name.into(),
        value: None,
        states: vec![],
        actions: if matches!(role, "button" | "link" | "option") {
            vec!["press".into()]
        } else if role == "textbox" {
            vec!["type".into()]
        } else {
            vec![]
        },
        bounds: Bounds {
            x: b.0,
            y: b.1,
            width: b.2,
            height: b.3,
        },
        owner: None,
        children: vec![],
    }
}

/// An 800x600 document holding these children.
pub fn page(children: Vec<Node>) -> Node {
    let mut root = node("root", "document", "", (0.0, 0.0, 800.0, 600.0));
    root.children = children;
    root
}

pub fn by_role_name(role: &str, name: &str) -> Locator {
    Locator {
        role: Some(role.into()),
        name: Some(name.into()),
        ..Locator::default()
    }
}

/// Matches role and name exactly, the way `spul-semantic`'s resolver does
/// for these simple trees.
pub fn resolve(tree: &Node, locator: &Locator) -> ToolResult<Resolution> {
    fn walk<'a>(n: &'a Node, l: &Locator, out: &mut Vec<&'a Node>) {
        let role_ok = l.role.as_deref().map_or(true, |r| r == n.role);
        let name_ok = spul_semantic::name_matches(l, &n.name);
        let handle_ok = l.handle.as_deref().map_or(true, |h| h == n.id);
        if role_ok && name_ok && handle_ok {
            out.push(n);
        }
        for c in &n.children {
            walk(c, l, out);
        }
    }
    let mut found = vec![];
    walk(tree, locator, &mut found);
    Ok(match found.as_slice() {
        [] => Resolution::None,
        [one] => Resolution::One(one.id.clone()),
        many => Resolution::Ambiguous(
            many.iter()
                .map(|n| Candidate {
                    node: n.id.clone(),
                    locator: Locator {
                        handle: Some(n.id.clone()),
                        ..Locator::default()
                    },
                })
                .collect(),
        ),
    })
}

/// What the page does when input arrives.
type Reaction = Box<dyn FnOnce(&mut PageState) + Send>;

pub struct PageState {
    pub version: u64,
    pub root: Node,
    /// The page's document, for a session that can tell.
    pub document: Option<String>,
    pub messages: VecDeque<ProbeMessage>,
    /// Every `input.performActions` payload, in order.
    pub inputs: Vec<Value>,
    /// Run in order, one per input call, before the probe reports.
    pub reactions: VecDeque<Reaction>,
    /// Run on every snapshot, in order, one per call (to change the tree
    /// between aiming and pressing).
    pub on_snapshot: VecDeque<Reaction>,
    /// Run before attributes are read.
    pub on_attributes: Option<Reaction>,
    /// When set, the probe reports busy with these reasons and never idle.
    pub stuck: Option<Vec<String>>,
    /// Work a `mark` probe call finds pending before the page goes idle.
    pub after_mark: Option<Vec<String>>,
    /// Every probe call, in order.
    pub probe_calls: Vec<Value>,
    /// Set by a reaction: the input loads a new page, so after its mark the
    /// old probe reports leaving and the new one its load.
    pub navigates: bool,
    /// Set by a reaction: the browser reports that the input failed, though
    /// the page saw it.
    pub input_error: Option<ToolError>,
    pub snapshots: usize,
    /// The page's virtual clock, when the clock probe is installed.
    pub clock: Option<FakeClock>,
    /// The page's frames' clocks, in document order; `None` for a frame
    /// with no probe. A frame's advance runs what fell due and sends
    /// nothing: frames never mark.
    pub frames: Vec<Option<FakeClock>>,
}

/// A clock probe, like probe/web's: timers wait for `clock.advance`, which
/// marks busy ["clock"] at once and goes idle once what fell due has run.
#[derive(Debug, Clone, Default)]
pub struct FakeClock {
    pub now_ms: f64,
    /// When each pending timer is due.
    pub due: Vec<f64>,
    /// Those of them that are soon.
    pub soon: Vec<f64>,
    /// Work the timers start, pending before the page goes idle.
    pub after_advance: Option<Vec<String>>,
    /// Sent before the mark, as a page may between two calls.
    pub escaped: Vec<(String, Option<String>)>,
}

impl FakeClock {
    fn state(&self, fired: u64) -> Value {
        let next = self
            .due
            .iter()
            .copied()
            .fold(None, |m: Option<f64>, d| Some(m.map_or(d, |m| m.min(d))));
        serde_json::json!({
            "now_ms": self.now_ms,
            "fired": fired,
            "pending": self.due.len(),
            "next_due_ms": next,
        })
    }
}

impl PageState {
    /// The idle the probe reports now.
    fn idle(&self) -> ProbeMessage {
        let soon = self.clock.iter().flat_map(|c| {
            let waiting = c.soon.iter().filter(|due| **due > c.now_ms);
            waiting.copied()
        });
        ProbeMessage::Idle {
            version: self.version,
            soon_due_ms: soon.reduce(f64::min),
        }
    }

    /// Replaces the tree and bumps the version, as a re-render would.
    pub fn rerender(&mut self, root: Node) {
        self.root = root;
        self.version += 1;
    }
}

/// A page: the browser session and the tree source in one, with a probe
/// that reports busy then idle after every committing input, as
/// `probe/web` does.
pub struct FakePage {
    pub state: Mutex<PageState>,
}

impl FakePage {
    pub fn new(root: Node) -> Self {
        FakePage {
            state: Mutex::new(PageState {
                version: 1,
                root,
                document: None,
                messages: VecDeque::new(),
                inputs: vec![],
                reactions: VecDeque::new(),
                on_snapshot: VecDeque::new(),
                on_attributes: None,
                stuck: None,
                after_mark: None,
                probe_calls: vec![],
                navigates: false,
                input_error: None,
                snapshots: 0,
                clock: None,
                frames: Vec::new(),
            }),
        }
    }

    pub fn on_input(&self, f: impl FnOnce(&mut PageState) + Send + 'static) {
        self.state.lock().unwrap().reactions.push_back(Box::new(f));
    }

    /// The next input does nothing to the page.
    pub fn skip_input(&self) {
        self.on_input(|_| {});
    }

    pub fn on_snapshot(&self, f: impl FnOnce(&mut PageState) + Send + 'static) {
        self.state
            .lock()
            .unwrap()
            .on_snapshot
            .push_back(Box::new(f));
    }

    pub fn probe_calls(&self) -> Vec<Value> {
        self.state.lock().unwrap().probe_calls.clone()
    }

    pub fn inputs(&self) -> Vec<Value> {
        self.state.lock().unwrap().inputs.clone()
    }

    /// The flattened list of primitive actions sent, as `type` strings
    /// (`pointerMove`, `pointerDown`, `keyDown`, `scroll`, ...).
    pub fn primitive_kinds(&self) -> Vec<String> {
        self.inputs()
            .iter()
            .flat_map(|payload| payload.as_array().cloned().unwrap_or_default())
            .flat_map(|source| source["actions"].as_array().cloned().unwrap_or_default())
            .filter_map(|a| a["type"].as_str().map(str::to_owned))
            .filter(|t| t != "pause")
            .collect()
    }
}

/// Answers `clock.now` and `clock.advance` in a frame.
fn frame_clock_call(frame: &mut Option<FakeClock>, command: &Value) -> ToolResult<Value> {
    let Some(clock) = frame.as_mut() else {
        return Err(ToolError::Internal(
            "there is no probe in this document".into(),
        ));
    };
    match command["type"].as_str() {
        Some("clock.now") => Ok(clock.state(0)),
        Some("clock.advance") => {
            let to = command["to_ms"].as_f64().unwrap_or(f64::NAN);
            if to.is_nan() || to < clock.now_ms {
                return Err(ToolError::Internal(format!(
                    "the probe threw: cannot move the clock to {to}"
                )));
            }
            let before = clock.due.len();
            clock.due.retain(|d| *d > to);
            clock.now_ms = to;
            Ok(clock.state((before - clock.due.len()) as u64))
        }
        _ => Err(ToolError::Internal(
            "the probe threw: not a clock command".into(),
        )),
    }
}

/// Answers `clock.now` and `clock.advance` when the page has a clock.
fn clock_call(s: &mut PageState, command: &Value) -> Option<ToolResult<Value>> {
    let kind = command["type"].as_str()?;
    if !kind.starts_with("clock.") {
        return None;
    }
    let stuck = s.stuck.clone();
    let Some(clock) = s.clock.as_mut() else {
        return Some(Err(ToolError::Internal(
            "the probe has no handler for clock commands".into(),
        )));
    };
    if kind == "clock.now" {
        return Some(Ok(clock.state(0)));
    }
    let to = command["to_ms"].as_f64().unwrap_or(f64::NAN);
    if to.is_nan() || to < clock.now_ms {
        return Some(Err(ToolError::Internal(format!(
            "the probe threw: cannot move the clock to {to}"
        ))));
    }
    let before = clock.due.len();
    clock.due.retain(|d| *d > to);
    let fired = (before - clock.due.len()) as u64;
    clock.now_ms = to;
    let reply = clock.state(fired);
    let escaped = std::mem::take(&mut clock.escaped);
    let after = clock.after_advance.take();
    for (api, detail) in escaped {
        s.messages
            .push_back(ProbeMessage::ClockEscaped { api, detail });
    }
    s.messages.push_back(ProbeMessage::Busy {
        reasons: vec![spul_protocol::protocol::BUSY_CLOCK.into()],
        soon_due_ms: None,
    });
    if let Some(reasons) = after {
        s.messages.push_back(ProbeMessage::Busy {
            reasons,
            soon_due_ms: None,
        });
    }
    match stuck {
        Some(reasons) => s.messages.push_back(ProbeMessage::Busy {
            reasons,
            soon_due_ms: None,
        }),
        None => {
            let idle = s.idle();
            s.messages.push_back(idle);
        }
    }
    Some(Ok(reply))
}

fn contains(b: &Bounds, x: f64, y: f64) -> bool {
    x >= b.x && y >= b.y && x < b.x + b.width && y < b.y + b.height
}

/// The deepest, last-painted node at a point: later siblings paint over
/// earlier ones, children over parents.
fn hit(n: &Node, x: f64, y: f64) -> Option<String> {
    if n.states.iter().any(|s| s == "hidden") || !contains(&n.bounds, x, y) {
        return None;
    }
    for c in n.children.iter().rev() {
        if let Some(id) = hit(c, x, y) {
            return Some(id);
        }
    }
    Some(n.id.clone())
}

#[async_trait]
impl BrowserSession for FakePage {
    async fn navigate(&self, _: &str) -> ToolResult<()> {
        Ok(())
    }
    async fn add_preload_script(&self, _: &str) -> ToolResult<String> {
        Ok("preload-1".into())
    }
    async fn probe_call_frames(&self, command: Value) -> ToolResult<Vec<ToolResult<Value>>> {
        let mut s = self.state.lock().unwrap();
        let mut replies = Vec::new();
        for i in 0..s.frames.len() {
            let mut call = command.clone();
            call["frame"] = serde_json::json!(i);
            s.probe_calls.push(call);
            replies.push(frame_clock_call(&mut s.frames[i], &command));
        }
        Ok(replies)
    }
    /// Like probe/web: `mark` reports busy ["input"] at once, then busy
    /// with any work the input started, then idle (or stays busy if stuck).
    async fn probe_call(&self, command: Value) -> ToolResult<Value> {
        let mut s = self.state.lock().unwrap();
        s.probe_calls.push(command.clone());
        if let Some(reply) = clock_call(&mut s, &command) {
            return reply;
        }
        if command != serde_json::json!({"type": "mark"}) {
            return Err(ToolError::Internal(format!(
                "the fake page takes no probe call {command}"
            )));
        }
        s.messages.push_back(ProbeMessage::Busy {
            reasons: vec!["input".into()],
            soon_due_ms: None,
        });
        if let Some(reasons) = s.after_mark.take() {
            s.messages.push_back(ProbeMessage::Busy {
                reasons,
                soon_due_ms: None,
            });
        }
        match s.stuck.clone() {
            Some(reasons) => s.messages.push_back(ProbeMessage::Busy {
                reasons,
                soon_due_ms: None,
            }),
            None => {
                let idle = s.idle();
                s.messages.push_back(idle);
            }
        }
        Ok(Value::Null)
    }
    async fn next_probe_message(&self) -> ToolResult<ProbeMessage> {
        let next = self.state.lock().unwrap().messages.pop_front();
        match next {
            Some(m) => Ok(m),
            // A quiet page: nothing more will ever arrive.
            None => std::future::pending().await,
        }
    }
    async fn document(&self) -> ToolResult<Option<String>> {
        Ok(self.state.lock().unwrap().document.clone())
    }
    async fn show(&self) -> ToolResult<bool> {
        Ok(false)
    }
    async fn perform_input(&self, actions: Value) -> ToolResult<()> {
        let mut s = self.state.lock().unwrap();
        s.inputs.push(actions);
        if let Some(r) = s.reactions.pop_front() {
            r(&mut s);
        }
        // Like probe/web: each committing input (press, key, wheel turn) is
        // marked with busy ["input"], and the probe goes idle after each
        // one, as it may when a frame passes between them. A bare pointer
        // move is not marked.
        let payload = s.inputs.last().cloned().unwrap_or_default();
        let marks = payload
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|source| source["actions"].as_array().cloned().unwrap_or_default())
            .filter(|a| {
                matches!(
                    a["type"].as_str(),
                    Some("pointerDown" | "keyDown" | "scroll")
                )
            })
            .count();
        for i in 0..marks {
            s.messages.push_back(ProbeMessage::Busy {
                reasons: vec!["input".into()],
                soon_due_ms: None,
            });
            if std::mem::take(&mut s.navigates) {
                s.messages.extend([
                    ProbeMessage::Busy {
                        reasons: vec!["navigation".into()],
                        soon_due_ms: None,
                    },
                    ProbeMessage::Busy {
                        reasons: vec!["load".into()],
                        soon_due_ms: None,
                    },
                ]);
            }
            match s.stuck.clone() {
                Some(reasons) if i + 1 == marks => s.messages.push_back(ProbeMessage::Busy {
                    reasons,
                    soon_due_ms: None,
                }),
                _ => {
                    let idle = s.idle();
                    s.messages.push_back(idle);
                }
            }
        }
        s.input_error.take().map_or(Ok(()), Err)
    }
    async fn capture_frame(&self) -> ToolResult<Vec<u8>> {
        Ok(vec![0x89, b'P', b'N', b'G'])
    }
}

#[async_trait]
impl TreeSource for FakePage {
    async fn look(&self) -> ToolResult<Look> {
        let mut s = self.state.lock().unwrap();
        s.snapshots += 1;
        if let Some(r) = s.on_snapshot.pop_front() {
            r(&mut s);
        }
        Ok(Look {
            document: s.document.clone(),
            version: s.version,
            root: s.root.clone(),
        })
    }
    async fn hit_test(&self, x: f64, y: f64) -> ToolResult<Option<String>> {
        Ok(hit(&self.state.lock().unwrap().root, x, y))
    }
    /// Each one is there and empty.
    async fn attributes(
        &self,
        _node: &str,
        names: Vec<String>,
    ) -> ToolResult<Option<ProbeAttributes>> {
        let mut s = self.state.lock().unwrap();
        if let Some(r) = s.on_attributes.take() {
            r(&mut s);
        }
        let empty = |name| (name, Some(String::new()));
        Ok(Some(names.into_iter().map(empty).collect()))
    }
}

/// An in-memory timeline for one run.
#[derive(Default)]
pub struct FakeTimeline {
    pub events: Mutex<Vec<Event>>,
    pub declared: Mutex<Vec<String>>,
}

impl FakeTimeline {
    pub fn with(events: Vec<(Stream, Value)>) -> Self {
        let t = FakeTimeline::default();
        for (stream, body) in events {
            t.append(stream, None, body).unwrap();
        }
        t
    }

    pub fn declared(&self) -> Vec<String> {
        self.declared.lock().unwrap().clone()
    }

    pub fn streams(&self) -> Vec<Stream> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .map(|e| e.stream)
            .collect()
    }
}

impl TimelineWriter for FakeTimeline {
    fn run(&self) -> &str {
        "r1"
    }
    fn append_from(
        &self,
        stream: Stream,
        cause: Option<&str>,
        origin: Option<&Origin>,
        body: Value,
    ) -> ToolResult<u64> {
        let mut events = self.events.lock().unwrap();
        let seq = events.len() as u64;
        events.push(Event {
            seq,
            t: seq * 1000,
            stream,
            run: "r1".into(),
            cause: cause.map(str::to_owned),
            origin: origin.cloned(),
            body,
        });
        Ok(seq)
    }
    fn put_blob(&self, _: &[u8]) -> ToolResult<Hash> {
        Ok(Hash(format!("sha256:{}", "0".repeat(64))))
    }
    fn declare_nondeterminism(&self, what: &str) -> ToolResult<()> {
        self.declared.lock().unwrap().push(what.to_owned());
        Ok(())
    }
    fn finish(&self, _: RunOutcome) -> ToolResult<()> {
        Ok(())
    }
}

impl TimelineReader for FakeTimeline {
    fn events(&self, _: &str, _: &Query) -> ToolResult<Vec<Event>> {
        Ok(self.events.lock().unwrap().clone())
    }
    fn blob(&self, _: &Hash) -> ToolResult<Vec<u8>> {
        Ok(vec![])
    }
    fn history(
        &self,
        _: &str,
        predicate: HistoryPredicate,
        subject: &dyn Fn(&Event) -> bool,
        other: Option<&dyn Fn(&Event) -> bool>,
    ) -> ToolResult<(bool, Vec<u64>)> {
        let events = self.events.lock().unwrap();
        let hits: Vec<u64> = events
            .iter()
            .filter(|e| subject(e))
            .map(|e| e.seq)
            .collect();
        Ok(match predicate {
            HistoryPredicate::Once => (hits.len() == 1, hits),
            HistoryPredicate::Never => (hits.is_empty(), hits),
            HistoryPredicate::Before => {
                let other = other.expect("before needs another matcher");
                let first_other = events.iter().find(|e| other(e)).map(|e| e.seq);
                match (hits.first(), first_other) {
                    (Some(&s), Some(o)) => (s < o, vec![s, o]),
                    (s, o) => (false, s.copied().into_iter().chain(o).collect()),
                }
            }
        })
    }
}
