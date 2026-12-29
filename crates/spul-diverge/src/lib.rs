//! First divergence: align a run's timeline with a
//! baseline's, event by event, and name the first event that differs in one
//! line. `spec/diverge.md` is the contract.
//!
//! Everything here is pure over runs and events, so the engine decides
//! where they come from: [`compare`] walks two timelines, [`fit`] cuts the
//! reply to a byte budget, and [`baseline::accepted`] picks the run to
//! compare with when the caller names none.

pub mod baseline;
mod causes;
mod line;

use serde_json::{json, Value};
use spul_protocol::{
    protocol::{
        Cause, DivergeOutcome, DivergeResult, Divergence, DivergenceFrames, DivergenceKind,
        FrameRef, Nondeterminism,
    },
    protocol::{Node, TreeDiff, TreeOp},
    timeline::{Event, Run, RunOutcome, Stream},
    tool::{ToolError, ToolResult},
};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use causes::{Compared, Found};

/// One side of a comparison: a run's record and its events in `seq` order.
#[derive(Debug, Clone, Copy)]
pub struct Side<'a> {
    pub run: &'a Run,
    pub events: &'a [Event],
}

/// Reads a stored blob by its hash.
pub type ReadBlob<'a> = dyn Fn(&str) -> Option<Vec<u8>> + 'a;

/// What a comparison needs besides the two timelines. Everything is
/// optional.
#[derive(Default, Clone, Copy)]
pub struct Options<'a> {
    /// Each service's declared periodic work, by name, which takes no part.
    pub periodic: Option<&'a BTreeMap<String, Vec<String>>>,
    /// Reads a stored blob by its hash, so the report can name where two
    /// JSON bodies differ.
    pub blob: Option<&'a ReadBlob<'a>>,
}

/// Fields of a network body that differ between any two runs.
const NETWORK_NOISE: [&str; 3] = ["request", "duration_ms", "from_cache"];

/// Whether an event takes part in the comparison: frames are evidence,
/// spans are detail, declared polls and jobs are periodic, and escaped
/// clocks are reported as nondeterminism. A body stored whole as a blob
/// cannot be looked into, so it always takes part and compares by its hash.
fn takes_part(e: &Event, options: &Options) -> bool {
    match e.stream {
        Stream::Frame | Stream::Span => false,
        Stream::Network => e.body.get("periodic") != Some(&Value::Bool(true)),
        Stream::Clock => e.body.get("kind").and_then(Value::as_str) != Some("escaped"),
        Stream::Service => {
            let names = causes::service(e).and_then(|s| options.periodic?.get(s));
            let job = e.body.get("job").and_then(Value::as_str);
            !matches!((names, job), (Some(names), Some(job)) if names.iter().any(|n| n == job))
        }
        _ => true,
    }
}

/// What an event compares by: its stream, the process it happened in when
/// that is not the client or Spul, and its body.
pub(crate) type Key = (Stream, Option<String>, Value);

/// The process an event compares by. The client's events and Spul's own
/// read as events with no origin: their stream tells them apart, and runs
/// recorded before they had one still compare.
fn process(e: &Event) -> Option<String> {
    let process = &e.origin.as_ref()?.process;
    (!matches!(process.as_str(), "browser" | "spul")).then(|| process.clone())
}

/// What two events must share to match: their stream, their process and
/// their body without
/// the fields that differ between any two runs, including a real clock's
/// start time, and with the run's own app origin in network URLs read as
/// [`APP`]. `seq`, `t`, `run`, `cause` and trace ids are never part of it.
pub(crate) fn key(e: &Event, origin: Option<&str>) -> Key {
    let mut body = e.body.clone();
    if let Some(obj) = body.as_object_mut() {
        match e.stream {
            Stream::Network => {
                for field in NETWORK_NOISE {
                    obj.remove(field);
                }
                if let (Some(origin), Some(Value::String(url))) = (origin, obj.get_mut("url")) {
                    if let Some((own, rest)) = web_origin(url) {
                        if own == origin {
                            *url = format!("{APP}{rest}");
                        }
                    }
                }
            }
            Stream::Service => {
                obj.remove("duration_ms");
                // A queue numbers its jobs as it likes.
                if obj.get("kind") == Some(&json!("job")) {
                    obj.remove("id");
                }
            }
            // Frameworks set timers for themselves, and whether one is set
            // before the clock moves or after is the machine's doing. What
            // one did is among the other events.
            Stream::Clock if obj.get("kind") == Some(&json!("advance")) => {
                obj.remove("fired");
            }
            // A real clock starts at whatever the wall time was; a virtual
            // one is pinned, so its start still counts.
            Stream::Clock if obj.get("mode") == Some(&json!("real")) => {
                obj.remove("wall");
            }
            _ => {}
        }
    }
    (e.stream, process(e), body)
}

/// How a run's app origin reads in a compared URL, as in tapes.
pub const APP: &str = "{app}";

/// The origin of an `http` or `https` URL, lowercased and without its
/// userinfo, and the rest of the URL after it. Other URLs (`data:`,
/// `about:`, `blob:`) have no origin to replace.
fn web_origin(url: &str) -> Option<(String, &str)> {
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, rest) = rest.split_at(end);
    let host = authority.rsplit('@').next().unwrap_or(authority);
    (!host.is_empty()).then(|| (format!("{scheme}://{}", host.to_ascii_lowercase()), rest))
}

/// A run's app origin: the origin of its first web request, which is the
/// page its first `app.open` loaded. A service's own calls say nothing
/// about it.
fn app_origin(events: &[&Event]) -> Option<String> {
    let network = || {
        events
            .iter()
            .filter(|e| e.stream == Stream::Network && causes::service(e).is_none())
    };
    let origin = |e: &&&Event| Some(web_origin(e.body.get("url")?.as_str()?)?.0);
    network()
        .filter(|e| e.body.get("phase") == Some(&json!("request")))
        .find_map(|e| origin(&e))
        .or_else(|| network().find_map(|e| origin(&e)))
}

/// How a run's tree events compare: by the tree each cause leaves behind,
/// not by the probe's version counters or by how it split the changes into
/// diffs, which follow real frame timing.
#[derive(Default)]
struct Trees {
    /// Tree events followed at once by another of the same cause: only the
    /// last of such a row is compared.
    skip: HashSet<u64>,
    /// The body each other tree event compares by.
    bodies: HashMap<u64, Value>,
}

/// What a tree event did to the tree that [`follow`] keeps.
enum Step<'a> {
    /// The tree is known after it.
    Known,
    /// A diff that could not be applied: the tree is unknown after it.
    Unknown(&'a Value),
    /// A body stored as a blob (an evidence snapshot): the tree is as it
    /// was.
    Opaque,
}

/// Takes `tree` past one tree event: a full snapshot replaces it, a diff
/// applies to it, and a diff that starts with a `root` op starts it afresh.
fn follow<'a>(tree: &mut Option<Node>, e: &'a Event) -> Step<'a> {
    if let Some(root) = e.body.get("root") {
        *tree = serde_json::from_value(root.clone()).ok();
        return if tree.is_some() {
            Step::Known
        } else {
            Step::Opaque
        };
    }
    let Some(raw) = e.body.get("diff") else {
        return Step::Opaque;
    };
    let ops = raw.get("ops").unwrap_or(&Value::Null);
    let before = tree.take();
    *tree = serde_json::from_value::<TreeDiff>(raw.clone())
        .ok()
        .and_then(|d| {
            let (mut root, rest) = match (before, d.ops.split_first()) {
                (_, Some((TreeOp::Root { node }, rest))) => (node.clone(), rest),
                (Some(root), _) => (root, d.ops.as_slice()),
                (None, _) => return None,
            };
            spul_timeline::tree::apply(&mut root, rest).ok()?;
            Some(root)
        });
    if tree.is_some() {
        Step::Known
    } else {
        Step::Unknown(ops)
    }
}

/// The tree, without node ids, as JSON: probes number nodes as they meet
/// them, so the same tree can carry other ids in another run.
fn tree_json(root: &Node) -> Value {
    fn strip(node: &mut Value) {
        if let Some(obj) = node.as_object_mut() {
            obj.remove("id");
            if let Some(Value::Array(children)) = obj.get_mut("children") {
                children.iter_mut().for_each(strip);
            }
        }
    }
    let mut v = serde_json::to_value(root).unwrap_or(Value::Null);
    strip(&mut v);
    v
}

/// Follows a run's tree through `all`, the events that take part, in `seq`
/// order. A tree event whose next event is another tree event with the same
/// cause, both leaving a known tree, is skipped: the probe split one change
/// into diffs by frame timing. Where the tree is known after an event, the
/// event compares by a digest of the whole tree without node ids; where it
/// is not (no root yet, an op that does not apply), a diff compares by its
/// ops alone. A body stored as a blob compares by its hash and leaves the
/// tree as it was.
///
/// On a virtual clock (`group`), a service's event between two trees of the
/// same moment and cause does not keep them apart, and nor does its
/// [`own_work`]: where they stand is the operating system's doing.
fn trees(all: &[&Event], group: bool) -> Trees {
    let mut out = Trees::default();
    // Which events leave a known tree, first, so that the trees of skipped
    // events are never serialized.
    let mut tree = None;
    let known: Vec<bool> = all
        .iter()
        .map(|e| e.stream == Stream::Tree && matches!(follow(&mut tree, e), Step::Known))
        .collect();
    for (i, e) in all.iter().enumerate().filter(|(i, _)| known[*i]) {
        let concurrent = |next: &Event| {
            let same = next.stream == Stream::Service && next.cause == e.cause;
            group && next.t == e.t && (same || own_work(next))
        };
        let next = (i + 1..all.len()).find(|&j| !concurrent(all[j]));
        if next.is_some_and(|j| known[j] && all[j].cause == e.cause) {
            out.skip.insert(e.seq);
        }
    }
    let mut tree = None;
    for e in all.iter().filter(|e| e.stream == Stream::Tree) {
        let step = follow(&mut tree, e);
        if out.skip.contains(&e.seq) {
            continue;
        }
        let body = match (step, tree.as_ref()) {
            (Step::Known, Some(root)) => {
                let text = serde_json::to_string(&tree_json(root)).unwrap_or_default();
                json!({ "tree": digest(text.as_bytes()) })
            }
            (Step::Unknown(ops), _) => json!({"diff": {"ops": ops}}),
            _ => continue,
        };
        out.bodies.insert(e.seq, body);
    }
    out
}

/// The whole tree after the event at `seq`, as [`trees`] compares it, for
/// the report: the comparison itself keeps only a digest.
fn tree_at(all: &[&Event], seq: u64) -> Option<Value> {
    let mut tree = None;
    for e in all
        .iter()
        .filter(|e| e.stream == Stream::Tree && e.seq <= seq)
    {
        follow(&mut tree, e);
    }
    Some(json!({ "tree": tree_json(tree.as_ref()?) }))
}

fn digest(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut s = String::from("sha256:");
    for b in Sha256::digest(bytes) {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// Whether a run's clock is virtual, by its first `clock` `start` event.
fn on_virtual_clock(events: &[&Event]) -> bool {
    events
        .iter()
        .find(|e| e.stream == Stream::Clock && e.body.get("kind") == Some(&json!("start")))
        .is_some_and(|e| e.body.get("mode") == Some(&json!("virtual")))
}

/// Whether this is a query, a job or a request that a service made by
/// itself: no action caused it and it belongs
/// to no trace, such as a queue's look for lost jobs or a query made while
/// the service starts.
fn own_work(e: &Event) -> bool {
    let traced = e.origin.as_ref().is_some_and(|o| o.trace_id.is_some());
    matches!(e.stream, Stream::Network | Stream::Service)
        && causes::service(e).is_some()
        && e.cause.is_none()
        && !traced
}

/// Positions of events compared as a whole, in `seq` order.
type Unit = Vec<usize>;

/// Splits events into units compared as a whole. On a virtual clock, the
/// network and service events of a block of events in a row with the same
/// `t` and `cause` (none counts as the same) are one unit, since their order
/// is the browser's and the operating system's; it comes first, then the
/// block's other events one by one. What services did by themselves
/// ([`own_work`]) can stand anywhere in its moment, so it ends no block, and
/// is one unit after everything else with its `t`. Every other event is its
/// own unit.
fn units(events: &[&Event], group: bool) -> Vec<Unit> {
    if !group {
        return (0..events.len()).map(|i| vec![i]).collect();
    }
    let all: Unit = (0..events.len()).collect();
    let mut out = vec![];
    for moment in all.chunk_by(|&i, &j| events[i].t == events[j].t) {
        let (own, rest): (Unit, Unit) = moment.iter().partition(|&&i| own_work(events[i]));
        for block in rest.chunk_by(|&i, &j| events[i].cause == events[j].cause) {
            let (concurrent, other): (Unit, Unit) = block
                .iter()
                .partition(|&&i| matches!(events[i].stream, Stream::Network | Stream::Service));
            if !concurrent.is_empty() {
                out.push(concurrent);
            }
            out.extend(other.into_iter().map(|i| vec![i]));
        }
        if !own.is_empty() {
            out.push(own);
        }
    }
    out
}

/// One run's units as the walk goes over them.
struct Walk<'a> {
    events: &'a [&'a Event],
    keys: &'a [Key],
    /// Each event's key as text.
    texts: &'a [String],
    /// A unit whose events were all brought back is left empty.
    units: Vec<Unit>,
    /// Each unit's keys as text, sorted, so two units match, in any order,
    /// when these are equal.
    sorted: Vec<Vec<&'a str>>,
    /// The unit each event is in now, when it is in one.
    unit_of: Vec<Option<usize>>,
    /// The events with each text, in `seq` order. Those the walk has passed
    /// are dropped from the front.
    alike: HashMap<&'a str, VecDeque<usize>>,
    /// The unit the walk is at.
    at: usize,
    /// The requests without an answer up to the end of that unit, by cause.
    open: HashMap<Option<&'a str>, HashSet<&'a str>>,
}

impl<'a> Walk<'a> {
    fn new(
        events: &'a [&'a Event],
        keys: &'a [Key],
        texts: &'a [String],
        units: Vec<Unit>,
    ) -> Walk<'a> {
        let mut unit_of = vec![None; events.len()];
        for (n, unit) in units.iter().enumerate() {
            for &i in unit {
                unit_of[i] = Some(n);
            }
        }
        let mut alike: HashMap<&str, VecDeque<usize>> = HashMap::new();
        for (i, text) in texts.iter().enumerate() {
            alike.entry(text).or_default().push_back(i);
        }
        let mut walk = Walk {
            events,
            keys,
            texts,
            units,
            sorted: vec![],
            unit_of,
            alike,
            at: 0,
            open: HashMap::new(),
        };
        walk.sorted = walk.units.iter().map(|u| walk.sort(u)).collect();
        walk.arrive();
        walk
    }

    fn sort(&self, unit: &Unit) -> Vec<&'a str> {
        let mut v: Vec<&str> = unit.iter().map(|&i| self.texts[i].as_str()).collect();
        v.sort_unstable();
        v
    }

    /// The unit the walk is at; `None` at the end.
    fn unit(&self) -> Option<&Unit> {
        self.units.get(self.at)
    }

    /// Goes past the unit the walk is at.
    fn step(&mut self) {
        self.at += 1;
        self.arrive();
    }

    /// Goes past empty units, and notes what the unit after them asks for
    /// and answers.
    fn arrive(&mut self) {
        while self.unit().is_some_and(|u| u.is_empty()) {
            self.at += 1;
        }
        for i in self.unit().cloned().unwrap_or_default() {
            self.note(i);
        }
    }

    fn note(&mut self, i: usize) {
        let e = self.events[i];
        if e.stream != Stream::Network {
            return;
        }
        let Some(id) = request_id(e) else { return };
        let open = self.open.entry(e.cause.as_deref()).or_default();
        if asks(e) {
            open.insert(id);
        } else {
            open.remove(id);
        }
    }

    /// The cause of the unit the walk is at and its requests without an
    /// answer, when the unit is a group of what one cause's requests did.
    fn waits(&self) -> Option<(Option<&'a str>, HashSet<&'a str>)> {
        let e = self.events[*self.unit()?.first()?];
        let group = matches!(e.stream, Stream::Network | Stream::Service) && !own_work(e);
        let cause = e.cause.as_deref();
        let open = self.open.get(&cause).filter(|open| !open.is_empty());
        group.then(|| (cause, open.cloned().unwrap_or_default()))
    }

    /// Whether event `i` came late to the unit the walk is at: it is the
    /// answer to one of the `open` requests of `cause`, or what a service
    /// did for that cause while there were any.
    fn late(&self, i: usize, cause: Option<&str>, open: &HashSet<&str>) -> bool {
        let e = self.events[i];
        self.unit_of[i].is_some_and(|n| n > self.at)
            && !open.is_empty()
            && e.cause.as_deref() == cause
            && match e.stream {
                Stream::Network => !asks(e) && request_id(e).is_some_and(|id| open.contains(id)),
                Stream::Service => !own_work(e),
                _ => false,
            }
    }

    /// Moves events into the unit the walk is at.
    fn bring_back(&mut self, moved: &[usize]) {
        for &i in moved {
            if let Some(n) = self.unit_of[i].replace(self.at) {
                self.units[n].retain(|&j| j != i);
                self.sorted[n] = self.sort(&self.units[n]);
            }
            self.units[self.at].push(i);
            self.note(i);
        }
        self.units[self.at].sort_unstable();
        self.sorted[self.at] = self.sort(&self.units[self.at]);
    }

    /// Brings back what came late and equals one of `wanted`.
    fn bring_back_equal(&mut self, wanted: &[&'a str]) -> bool {
        let Some((cause, open)) = self.waits() else {
            return false;
        };
        let mut moved = vec![];
        for text in wanted {
            let Some(mut alike) = self.alike.remove(text) else {
                continue;
            };
            let passed = |i: &usize| !self.unit_of[*i].is_some_and(|n| n > self.at);
            while alike.front().is_some_and(passed) {
                alike.pop_front();
            }
            if let Some(k) = alike.iter().position(|&i| self.late(i, cause, &open)) {
                moved.extend(alike.remove(k));
            }
            self.alike.insert(text, alike);
        }
        self.bring_back(&moved);
        !moved.is_empty()
    }

    /// Brings back what came late and is about the same thing as one of
    /// `wanted`.
    fn bring_back_about(&mut self, wanted: &[String]) {
        let Some((cause, open)) = self.waits().filter(|_| !wanted.is_empty()) else {
            return;
        };
        let mut about: HashMap<String, VecDeque<usize>> = HashMap::new();
        for i in (0..self.events.len()).filter(|&i| self.late(i, cause, &open)) {
            let subject = causes::subject(&self.keys[i], true);
            about.entry(subject).or_default().push_back(i);
        }
        let moved: Vec<usize> = wanted
            .iter()
            .filter_map(|s| about.get_mut(s)?.pop_front())
            .collect();
        self.bring_back(&moved);
    }

    /// The units that still have events, with their keys.
    fn left(self) -> (Vec<Unit>, Vec<Vec<&'a str>>) {
        let both = self.units.into_iter().zip(self.sorted);
        both.filter(|(u, _)| !u.is_empty()).unzip()
    }
}

/// The id of the request that a network event is of.
fn request_id(e: &Event) -> Option<&str> {
    e.body.get("request")?.as_str()
}

/// Whether a network event is a request, and not its end.
fn asks(e: &Event) -> bool {
    e.body.get("phase") == Some(&json!("request"))
}

/// How many units match from the start. On a virtual clock (`group`), an
/// answer can come in a later moment than the request it is for, so at a
/// group that does not match, what came late to it in either run is brought
/// back to it, and the walk goes on when it then matches.
fn matching<'a>(a: &mut Walk<'a>, b: &mut Walk<'a>, group: bool) -> usize {
    let mut n = 0;
    while a.unit().is_some() && b.unit().is_some() {
        if a.sorted[a.at] != b.sorted[b.at] {
            if !group || a.waits().is_none() || b.waits().is_none() {
                break;
            }
            let (left, right) = alone(a, b);
            let texts = |w: &Walk<'a>, at: &[usize]| -> Vec<&'a str> {
                at.iter().map(|&i| w.texts[i].as_str()).collect()
            };
            let (for_a, for_b) = (texts(b, &right), texts(a, &left));
            let moved = a.bring_back_equal(&for_a) | b.bring_back_equal(&for_b);
            if !moved || a.sorted[a.at] != b.sorted[b.at] {
                let (left, right) = alone(a, b);
                let subjects = |w: &Walk, at: &[usize]| -> Vec<String> {
                    at.iter()
                        .map(|&i| causes::subject(&w.keys[i], true))
                        .collect()
                };
                let (for_a, for_b) = (subjects(b, &right), subjects(a, &left));
                a.bring_back_about(&for_a);
                b.bring_back_about(&for_b);
                break;
            }
        }
        n += 1;
        a.step();
        b.step();
    }
    n
}

/// The events without a match in the units the two walks are at.
fn alone(a: &Walk, b: &Walk) -> (Vec<usize>, Vec<usize>) {
    let (Some(x), Some(y)) = (a.unit(), b.unit()) else {
        return (vec![], vec![]);
    };
    let texts = |w: &Walk, u: &Unit| u.iter().map(|&i| w.texts[i].clone()).collect::<Vec<_>>();
    let (left, right) = pair_up(&texts(a, x), &texts(b, y));
    (
        left.into_iter().map(|i| x[i]).collect(),
        right.into_iter().map(|j| y[j]).collect(),
    )
}

/// Pairs the events of two units, each with an equal one, in `seq` order.
/// Returns the unmatched positions on each side.
fn pair_up(a: &[String], b: &[String]) -> (Vec<usize>, Vec<usize>) {
    let (mut pairs_a, mut pairs_b) = (vec![None; a.len()], vec![None; b.len()]);
    causes::pair_equal(a, b, &mut pairs_a, &mut pairs_b);
    let left = |pairs: &[Option<usize>]| {
        let alone = pairs.iter().enumerate().filter(|(_, p)| p.is_none());
        alone.map(|(i, _)| i).collect()
    };
    (left(&pairs_a), left(&pairs_b))
}

/// `events` by reference, in `seq` order.
fn in_order(events: &[Event]) -> Vec<&Event> {
    let mut v: Vec<&Event> = events.iter().collect();
    v.sort_by_key(|e| e.seq);
    v
}

/// How far past the first mismatch the walk looks for the two timelines to
/// line up again, to tell inserted or dropped events from changed ones.
const LOOKAHEAD: usize = 8;

/// Walks `run` against `baseline` and reports the first event that differs.
/// `bytes` is left at 0; [`fit`] sets it.
///
/// On a virtual clock, network and service events in a row with the same `t` and
/// `cause` are compared as one group, in any order, and so is what services
/// did by themselves at one `t`. An answer can come at a later `t` than
/// what it answers (see `spec/diverge.md`).
///
/// At the first mismatch, the difference is `changed` when the timelines
/// line up again just after it; `extra` when this run's next few events
/// (up to [`LOOKAHEAD`]) lead back to the baseline's, as when it made a
/// request the baseline never made; `missing` when the baseline's do; and
/// `changed` otherwise. In a group, it is the first event left unmatched.
///
/// A difference in a service is reported from what the test saw of it, with
/// the events behind it in its trace as causes.
pub fn compare(run: Side<'_>, baseline: Side<'_>) -> DivergeResult {
    compare_with(run, baseline, &Options::default())
}

/// [`compare`], knowing the services' periodic work and the stored blobs.
pub fn compare_with(run: Side<'_>, baseline: Side<'_>, options: &Options) -> DivergeResult {
    let (all_a, all_b) = (in_order(run.events), in_order(baseline.events));
    let part = |all: &[&'_ Event]| -> Vec<usize> {
        (0..all.len())
            .filter(|&i| takes_part(all[i], options))
            .collect()
    };
    let a: Vec<&Event> = part(&all_a).into_iter().map(|i| all_a[i]).collect();
    let b: Vec<&Event> = part(&all_b).into_iter().map(|i| all_b[i]).collect();
    let group = on_virtual_clock(&all_a) && on_virtual_clock(&all_b);
    let (tra, trb) = (trees(&a, group), trees(&b, group));
    let (oa, ob) = (app_origin(&all_a), app_origin(&all_b));
    let keys = |side: &[&Event], tr: &Trees, origin: Option<&str>| -> Vec<Key> {
        side.iter()
            .map(|e| match tr.bodies.get(&e.seq) {
                Some(body) => (Stream::Tree, process(e), body.clone()),
                None => key(e, origin),
            })
            .collect()
    };
    let (ka, kb) = (keys(&a, &tra, oa.as_deref()), keys(&b, &trb, ob.as_deref()));
    // Skipped tree events stand alone, so dropping their units after
    // grouping leaves every other unit as it was.
    let skipped = |side: &[&Event], tr: &Trees, units: Vec<Unit>| -> Vec<Unit> {
        units
            .into_iter()
            .filter(|u| !u.iter().all(|&i| tr.skip.contains(&side[i].seq)))
            .collect()
    };
    let (ua, ub) = (
        skipped(&a, &tra, units(&a, group)),
        skipped(&b, &trb, units(&b, group)),
    );
    let text = |k: &Key| serde_json::to_string(k).unwrap_or_default();
    let (ta, tb): (Vec<String>, Vec<String>) =
        (ka.iter().map(text).collect(), kb.iter().map(text).collect());
    let (mut wa, mut wb) = (Walk::new(&a, &ka, &ta, ua), Walk::new(&b, &kb, &tb, ub));
    let n = matching(&mut wa, &mut wb, group);
    let ((ua, sa), (ub, sb)) = (wa.left(), wb.left());
    let same = |i: usize, j: usize| sa[i] == sb[j];
    let same_inputs = matches!(
        (&run.run.dep_hash, &baseline.run.dep_hash),
        (Some(x), Some(y)) if x == y
    );
    let mut result = DivergeResult {
        run: run.run.id.clone(),
        baseline: baseline.run.id.clone(),
        outcome: DivergeOutcome::Same,
        aligned: ua[..n].iter().map(|u| u.len() as u64).sum(),
        same_inputs,
        first: None,
        nondeterminism: None,
        bytes: 0,
        handles: None,
    };
    if n == ua.len() && n == ub.len() {
        return result;
    }

    // Both walks resume together at units (i, j): both ended, or the
    // units there match.
    let resumes = |i: usize, j: usize| {
        (i == ua.len() && j == ub.len()) || (i < ua.len() && j < ub.len() && same(i, j))
    };
    let unit_kind = if n == ua.len() {
        DivergenceKind::Missing
    } else if n == ub.len() {
        DivergenceKind::Extra
    } else if resumes(n + 1, n + 1) {
        DivergenceKind::Changed
    } else {
        (1..=LOOKAHEAD)
            .find_map(|k| {
                if resumes(n + k, n) {
                    Some(DivergenceKind::Extra)
                } else if resumes(n, n + k) {
                    Some(DivergenceKind::Missing)
                } else {
                    None
                }
            })
            .unwrap_or(DivergenceKind::Changed)
    };
    // The differing event in each run, as positions in `a` and `b`.
    // With them, every event there without a match.
    let (kind, at_a, at_b, alone_a, alone_b) = match unit_kind {
        DivergenceKind::Extra => (unit_kind, Some(ua[n][0]), None, ua[n].clone(), vec![]),
        DivergenceKind::Missing => (unit_kind, None, Some(ub[n][0]), vec![], ub[n].clone()),
        DivergenceKind::Changed => {
            let (ra, rb) = (&ua[n], &ub[n]);
            let pick = |u: &Unit, texts: &[String]| -> Vec<String> {
                u.iter().map(|&i| texts[i].clone()).collect()
            };
            let (left, right) = pair_up(&pick(ra, &ta), &pick(rb, &tb));
            result.aligned += (ra.len() - left.len()) as u64;
            let left: Unit = left.into_iter().map(|i| ra[i]).collect();
            let right: Unit = right.into_iter().map(|j| rb[j]).collect();
            let (x, y) = (left.first().copied(), right.first().copied());
            let kind = match (x, y) {
                (Some(_), Some(_)) => DivergenceKind::Changed,
                (Some(_), None) => DivergenceKind::Extra,
                _ => DivergenceKind::Missing,
            };
            (kind, x, y, left, right)
        }
    };
    let outcomes_differ = matches!(
        (run.run.outcome, baseline.run.outcome),
        (RunOutcome::Pass, RunOutcome::Fail) | (RunOutcome::Fail, RunOutcome::Pass)
    );
    if same_inputs && outcomes_differ {
        // From where the trouble started, whatever the report starts from.
        let differing = [at_a.map(|i| a[i]), at_b.map(|j| b[j])];
        result.nondeterminism = Some(Nondeterminism {
            escaped: escaped(differing, &all_a, &all_b),
        });
    }

    // Where the difference sits in each run: at its event; where the run
    // has none, after its whole group when the difference is inside one,
    // else just before its next unit (or at its end).
    let here = |side: &[&Event], units: &[Unit], own: Option<usize>| match own {
        Some(i) => side[i].seq,
        None if unit_kind == DivergenceKind::Changed => units[n]
            .iter()
            .map(|&i| side[i].seq)
            .max()
            .unwrap_or(u64::MAX),
        // What services did by themselves stands after the rest of its
        // moment in the walk, wherever it happened.
        None => units[n.min(units.len())..]
            .iter()
            .find(|u| !(group && own_work(side[u[0]])))
            .and_then(|u| u.iter().map(|&i| side[i].seq).min())
            .unwrap_or(u64::MAX),
    };

    let (skip_a, skip_b) = (
        |e: &Event| tra.skip.contains(&e.seq),
        |e: &Event| trb.skip.contains(&e.seq),
    );
    let followed = causes::follow(
        &Compared {
            events: &a,
            keys: &ka,
            texts: &ta,
            skipped: &skip_a,
        },
        &Compared {
            events: &b,
            keys: &kb,
            texts: &tb,
            skipped: &skip_b,
        },
        &Found {
            kind: unit_kind,
            run: &alone_a,
            baseline: &alone_b,
            grouped: group,
        },
    );
    let (kind, at_a, at_b, place, behind, left_out) = match followed {
        Some(f) => {
            let (lead, kind) = (f.lead, f.lead.kind());
            (kind, lead.run, lead.baseline, f.place, f.causes, f.left_out)
        }
        None => (kind, at_a, at_b, None, vec![], 0),
    };
    let event = at_a.map(|i| a[i].clone());
    let counterpart = at_b.map(|j| b[j].clone());
    let place = |side: &[&Event], units: &[Unit], own: Option<usize>| match (own, place) {
        (None, Some(seq)) => seq,
        _ => here(side, units, own),
    };
    let (run_at, base_at) = (place(&a, &ua, at_a), place(&b, &ub, at_b));
    let (before, after) = frames_around(&all_a, run_at);
    let (baseline_before, baseline_after) = frames_around(&all_b, base_at);

    // A tree compares by its digest and a stored body by its hash; the
    // report shows where they differ.
    let shown = |side: &[&Event], tr: &Trees, keys: &[Key], at: Option<usize>| {
        at.map(|i| match tr.bodies.get(&side[i].seq) {
            Some(body) if body.get("tree").is_some() => {
                tree_at(side, side[i].seq).unwrap_or_else(|| keys[i].2.clone())
            }
            _ => keys[i].2.clone(),
        })
    };
    let show = |at_a: Option<usize>, at_b: Option<usize>| {
        let mut both = (shown(&a, &tra, &ka, at_a), shown(&b, &trb, &kb, at_b));
        if let (Some(x), Some(y), Some(blob)) = (&mut both.0, &mut both.1, options.blob) {
            open_bodies(x, y, blob);
        }
        both
    };
    // What the requests among the differences, and their answers, asked for.
    let differing = behind.iter().map(|d| (d.run, d.baseline));
    let requests: HashSet<(&str, &str)> = differing
        .chain([(at_a, at_b)])
        .flat_map(|(i, j)| [i.map(|i| a[i]), j.map(|j| b[j])])
        .flatten()
        .filter(|e| e.stream == Stream::Network || e.body["kind"] == "request")
        .filter_map(line::asked)
        .collect();
    let request = |e: &Event, events: &[&Event]| {
        let request = line::request_of(e, events)?;
        (!requests.contains(&line::asked(request)?)).then(|| request.clone())
    };
    let asked = |at_a: Option<usize>, at_b: Option<usize>| match (at_a, at_b) {
        (Some(i), _) => request(a[i], &a),
        (None, j) => j.and_then(|j| request(b[j], &b)),
    };
    let causes: Vec<Cause> = behind
        .iter()
        .map(|d| {
            let (x, y) = show(d.run, d.baseline);
            let (e, c) = (d.run.map(|i| a[i]), d.baseline.map(|j| b[j]));
            let request = asked(d.run, d.baseline);
            let of = e.or(c).and_then(|e| e.origin.as_ref());
            Cause {
                process: of.map_or_else(String::new, |o| o.process.clone()),
                line: line::cause(request.as_ref(), e.zip(x.as_ref()), c.zip(y.as_ref())),
                seq: e.map(|e| e.seq),
                baseline_seq: c.map(|c| c.seq),
            }
        })
        .collect();
    let (shown_a, shown_b) = show(at_a, at_b);
    let line = line::report(
        kind,
        asked(at_a, at_b).as_ref(),
        &run.run.id,
        &baseline.run.id,
        event.as_ref().zip(shown_a.as_ref()),
        counterpart.as_ref().zip(shown_b.as_ref()),
    );
    let origin = event.as_ref().or(counterpart.as_ref());
    result.outcome = DivergeOutcome::Diverged;
    result.first = Some(Divergence {
        kind,
        line: line::with_causes(line, &causes, left_out),
        process: origin
            .and_then(|e| e.origin.as_ref())
            .map(|o| o.process.clone()),
        event,
        counterpart,
        frames: DivergenceFrames {
            before,
            after,
            baseline_before,
            baseline_after,
        },
        causes: (!causes.is_empty()).then_some(causes),
    });
    result
}

/// The fields of a body that name a stored blob.
const STORED: [&str; 3] = ["request_body", "response_body", "result"];

/// Puts the stored bodies two events name in place of their hashes, where
/// the hashes differ and both bodies are JSON.
fn open_bodies(x: &mut Value, y: &mut Value, blob: &ReadBlob) {
    let read = |body: &Value, field: &str| -> Option<Value> {
        serde_json::from_slice(&blob(body.get(field)?.as_str()?)?).ok()
    };
    for field in STORED {
        if x.get(field) == y.get(field) {
            continue;
        }
        if let (Some(p), Some(q)) = (read(x, field), read(y, field)) {
            // The same JSON written differently: the hashes say more.
            if p != q {
                x[field] = p;
                y[field] = q;
            }
        }
    }
}

/// The frame events just before and just after `seq`, of events in `seq`
/// order.
fn frames_around(events: &[&Event], seq: u64) -> (Option<FrameRef>, Option<FrameRef>) {
    let frame = |e: &Event| {
        let blob = e.body.get("blob")?.as_str()?;
        (e.stream == Stream::Frame).then(|| FrameRef {
            run: e.run.clone(),
            seq: e.seq,
            blob: blob.to_string(),
            handle: None,
        })
    };
    let before = events
        .iter()
        .rev()
        .filter(|e| e.seq < seq)
        .find_map(|e| frame(e));
    let after = events.iter().filter(|e| e.seq > seq).find_map(|e| frame(e));
    (before, after)
}

/// The dependency that escaped, where Spul can tell: the differing
/// request when it was not answered by a fixture or a tape, then an escaped
/// clock source, then a pass-through request, in either run.
///
/// A refused request counts: the world refused it in one run and not the
/// other, so what the run asked for escaped its declarations.
fn escaped(differing: [Option<&Event>; 2], run: &[&Event], baseline: &[&Event]) -> Option<String> {
    let network = |e: &Event| {
        Some(format!(
            "network {} {}",
            e.body.get("method")?.as_str()?,
            e.body.get("url")?.as_str()?
        ))
    };
    let answered_by = |e: &Event| {
        e.body
            .get("answered_by")
            .and_then(|a| a.get("kind"))
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    let by_fault = |e: &Event| {
        let mut faults = e.body["faults"].as_array().into_iter().flatten();
        faults.any(|f| f["kind"] == "answer")
    };
    let controlled =
        |e: &Event| matches!(answered_by(e).as_deref(), Some("fixture" | "tape")) || by_fault(e);
    let from_differing = differing
        .into_iter()
        .flatten()
        .filter(|e| e.stream == Stream::Network && !controlled(e))
        .find_map(network);
    let both = || run.iter().chain(baseline).copied();
    from_differing
        .or_else(|| {
            both().find_map(|e| {
                let clock = e.stream == Stream::Clock
                    && e.body.get("kind").and_then(Value::as_str) == Some("escaped");
                clock
                    .then(|| {
                        e.body
                            .get("api")?
                            .as_str()
                            .map(|api| format!("clock {api}"))
                    })
                    .flatten()
            })
        })
        .or_else(|| {
            both()
                .filter(|e| {
                    e.stream == Stream::Network && answered_by(e).as_deref() == Some("pass_through")
                })
                .find_map(network)
        })
}

fn size(result: &DivergeResult) -> ToolResult<u64> {
    serde_json::to_vec(result)
        .map(|v| v.len() as u64)
        .map_err(|e| ToolError::Internal(format!("measure divergence: {e}")))
}

/// Sets `bytes` to the size of the reply that carries it. The number's own
/// digits count, so settle on a value that measures itself.
fn measured(mut result: DivergeResult) -> ToolResult<DivergeResult> {
    for _ in 0..4 {
        let bytes = size(&result)?;
        if bytes == result.bytes {
            break;
        }
        result.bytes = bytes;
    }
    Ok(result)
}

/// A body no bigger than this gains nothing from becoming a `BlobRef`.
const SMALL_BODY: usize = 160;

/// Cuts a reply to `max_bytes`: an event body that does not fit is stored
/// with `put_blob`, which returns its hash, and replaced by its `BlobRef`,
/// the larger body first, until the reply fits. No event names such a blob,
/// so the store prunes it once it is older than its window: fetch it soon. Sets `bytes` to the size of
/// the reply. This is best effort: a reply whose bodies are already blob
/// refs is returned as it is, even over the budget.
pub fn fit(
    result: DivergeResult,
    max_bytes: u64,
    put_blob: &mut dyn FnMut(&[u8]) -> ToolResult<String>,
) -> ToolResult<DivergeResult> {
    let mut result = measured(result)?;
    while result.bytes > max_bytes {
        let Some(first) = result.first.as_mut() else {
            break;
        };
        let mut bodies: Vec<(Vec<u8>, &mut Event)> = vec![];
        for event in [first.event.as_mut(), first.counterpart.as_mut()]
            .into_iter()
            .flatten()
        {
            if event.body.get("blob").is_some() {
                continue;
            }
            let bytes = serde_json::to_vec(&event.body)
                .map_err(|e| ToolError::Internal(format!("encode event body: {e}")))?;
            if bytes.len() > SMALL_BODY {
                bodies.push((bytes, event));
            }
        }
        // On a tie, this run's event goes first (max_by_key keeps the last).
        let Some((bytes, event)) = bodies.into_iter().rev().max_by_key(|(b, _)| b.len()) else {
            break;
        };
        let hash = put_blob(&bytes)?;
        event.body = json!({"blob": hash, "media_type": "application/json"});
        result = measured(result)?;
    }
    Ok(result)
}
