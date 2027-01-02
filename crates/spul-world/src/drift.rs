//! Tape drift: whether the real source still answers a taped request the
//! way the tape says (spec/world.md, "Tapes"). The nightly drift job
//! replays each tape's requests and compares each live response with the
//! taped one by shape, not by value: the status, the content type, and for
//! JSON the keys and the type at each path. Values are expected to change.

use std::sync::Arc;

use spul_protocol::{
    tool::{ToolError, ToolResult},
    world::{
        BodyEncoding, Fixture, FixtureResponse, HeaderValue, RequestMatch, Tape, TapeEntry,
        TapeRequest, TapeResponse, World, REDACTED,
    },
};

use crate::{
    gate::Mode,
    network::{HasBidi, Interceptor, Options},
};
use std::collections::{BTreeMap, BTreeSet};

use base64::Engine as _;
use serde_json::{json, Value};

/// One way a live response's shape differs from its tape's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Status {
        taped: u16,
        live: u16,
    },
    ContentType {
        taped: String,
        live: String,
    },
    /// A JSON value at `path` (such as `$.runs[].id`) changed type.
    Type {
        path: String,
        taped: String,
        live: String,
    },
    /// A key the tape has is gone.
    Removed {
        path: String,
    },
    /// A key the tape lacks is new.
    Added {
        path: String,
    },
    /// The request failed: the source is gone or refused it.
    Unreachable(String),
    /// The source wants a key, which a check does not have. That says
    /// nothing of its shape, so it is no drift.
    NeedsKey {
        live: u16,
    },
}

impl std::fmt::Display for Change {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Change::Status { taped, live } => write!(f, "status was {taped}, now {live}"),
            Change::ContentType { taped, live } => {
                let none = |t: &str| {
                    if t.is_empty() {
                        "(none)".to_owned()
                    } else {
                        t.to_owned()
                    }
                };
                write!(f, "content type was {}, now {}", none(taped), none(live))
            }
            Change::Type { path, taped, live } => write!(f, "{path} was {taped}, now {live}"),
            Change::Removed { path } => write!(f, "{path} is gone"),
            Change::Added { path } => write!(f, "{path} is new"),
            Change::Unreachable(why) => write!(f, "the request failed: {why}"),
            Change::NeedsKey { live } => {
                write!(f, "could not be checked: it needs a key (status {live})")
            }
        }
    }
}

/// How `live` drifted from `taped`; empty when the shape still holds.
///
/// JSON is compared as shapes: each path has the kinds of value seen there
/// (null fits any kind), an array's elements merge into one shape whatever
/// their order, and an object's keys are required (in every object seen
/// there) or optional. Drift is a kind the tape never had, a required key
/// that is gone, or a new key that is always there.
pub fn compare(taped: &TapeResponse, live: &TapeResponse) -> Vec<Change> {
    let mut changes = Vec::new();
    if taped.status != live.status {
        changes.push(Change::Status {
            taped: taped.status,
            live: live.status,
        });
    }
    let (taped_kind, live_kind) = (content_type(taped), content_type(live));
    if taped_kind != live_kind {
        changes.push(Change::ContentType {
            taped: taped_kind.clone(),
            live: live_kind.clone(),
        });
    }
    // A changed content type says it all; bodies compare only as JSON.
    if is_json(&taped_kind) && taped_kind == live_kind {
        if let Some(Ok(taped_value)) = json_body(taped.body.as_deref(), taped.encoding) {
            let taped_shape = Shape::of(&taped_value);
            match json_body(live.body.as_deref(), live.encoding) {
                Some(Ok(live_value)) => {
                    taped_shape.diff("$", &Shape::of(&live_value), &mut changes)
                }
                found => changes.push(Change::Type {
                    path: "$".into(),
                    taped: taped_shape.kinds_text(),
                    live: if found.is_none() {
                        "no body"
                    } else {
                        "not JSON"
                    }
                    .into(),
                }),
            }
        }
    }
    changes
}

/// The first way `now` breaks the contract `recorded` stands for, if it
/// does (spec/services.md, "Contracts between services"): another status, a
/// key that is gone or a value of another JSON type. New keys are allowed,
/// null matches any type, the items of an array are held to the shape of
/// the first one recorded, and a redacted value equals any. A body that is
/// not JSON is held to its media type.
pub fn broken(recorded: &TapeResponse, now: &TapeResponse) -> Option<Change> {
    if recorded.status != now.status {
        return Some(Change::Status {
            taped: recorded.status,
            live: now.status,
        });
    }
    let (taped, live) = (content_type(recorded), content_type(now));
    let was = match json_body(recorded.body.as_deref(), recorded.encoding) {
        // An object or array is JSON whatever its service calls it.
        Some(Ok(was)) if is_json(&taped) || was.is_object() || was.is_array() => was,
        // No body promises no more than its status.
        None => return None,
        _ => return (taped != live).then_some(Change::ContentType { taped, live }),
    };
    let not_json = |live: &str| Change::Type {
        path: "$".into(),
        taped: Shape::of(&was).kinds_text(),
        live: live.into(),
    };
    match json_body(now.body.as_deref(), now.encoding) {
        Some(Ok(now)) => first_broken("$", &was, &now),
        Some(Err(())) => Some(not_json("not JSON")),
        None => Some(not_json("no body")),
    }
}

/// The first way the request `now` breaks the contract `recorded` stands
/// for: as [`broken`] says it of responses, but for the status.
pub fn broken_request(recorded: &TapeRequest, now: &TapeRequest) -> Option<Change> {
    let body = |request: &TapeRequest| TapeResponse {
        status: 200,
        headers: request.headers.clone(),
        body: request.body.clone(),
        encoding: request.encoding,
    };
    broken(&body(recorded), &body(now))
}

/// Whether `recorded` shows that a request like `now` was made before: it
/// breaks no contract of `recorded`'s, and has nothing that `recorded` is
/// silent on, such as a key it lacks or the items of an array it has empty.
pub fn shows(recorded: &TapeRequest, now: &TapeRequest) -> bool {
    if broken_request(recorded, now).is_some() {
        return false;
    }
    let body = |request: &TapeRequest| json_body(request.body.as_deref(), request.encoding);
    match (body(recorded), body(now)) {
        (Some(Ok(was)), Some(Ok(now))) => covers(&was, &now),
        (was, now) => was.is_some() || now.is_none(),
    }
}

fn covers(was: &Value, now: &Value) -> bool {
    if now.is_null() || now == REDACTED || was == REDACTED {
        return true;
    }
    match (was, now) {
        (Value::Null, _) => false,
        (Value::Object(was), Value::Object(now)) => now
            .iter()
            .all(|(key, now)| was.get(key).is_some_and(|was| covers(was, now))),
        (Value::Array(was), Value::Array(now)) => {
            let first = was.first();
            now.iter()
                .all(|now| first.is_some_and(|was| covers(was, now)))
        }
        _ => true,
    }
}

fn first_broken(path: &str, was: &Value, now: &Value) -> Option<Change> {
    let any = |v: &Value| v.is_null() || v == REDACTED;
    if any(was) || any(now) {
        return None;
    }
    match (was, now) {
        (Value::Object(was), Value::Object(now)) => was.iter().find_map(|(key, was)| {
            let path = format!("{path}.{key}");
            match now.get(key) {
                Some(now) => first_broken(&path, was, now),
                None => Some(Change::Removed { path }),
            }
        }),
        (Value::Array(was), Value::Array(now)) => {
            let (path, was) = (format!("{path}[]"), was.first()?);
            now.iter().find_map(|now| first_broken(&path, was, now))
        }
        _ => {
            let (taped, live) = (Shape::of(was).kinds_text(), Shape::of(now).kinds_text());
            (taped != live).then(|| Change::Type {
                path: path.to_owned(),
                taped,
                live,
            })
        }
    }
}

/// The media type, lower case, without parameters; empty when absent.
fn content_type(r: &TapeResponse) -> String {
    let value = match r.headers.as_ref().and_then(|h| h.get("content-type")) {
        Some(HeaderValue::One(v)) => v.as_str(),
        Some(HeaderValue::Many(vs)) => vs.first().map_or("", String::as_str),
        None => "",
    };
    value
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

fn is_json(media_type: &str) -> bool {
    matches!(media_type, "application/json" | "text/json") || media_type.ends_with("+json")
}

/// The body parsed as JSON: `None` without a body, `Some(Err)` when it is
/// not JSON. Base64 bodies are decoded first.
fn json_body(body: Option<&str>, encoding: Option<BodyEncoding>) -> Option<Result<Value, ()>> {
    let body = body.filter(|b| !b.is_empty())?;
    let text = match encoding {
        Some(BodyEncoding::Base64) => {
            match base64::engine::general_purpose::STANDARD
                .decode(body)
                .ok()
                .and_then(|b| String::from_utf8(b).ok())
            {
                Some(text) => text,
                None => return Some(Err(())),
            }
        }
        _ => body.to_owned(),
    };
    Some(serde_json::from_str(&text).map_err(|_| ()))
}

/// The kinds of JSON value, other than null.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Array,
    Boolean,
    Number,
    Object,
    String,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Array => "array",
            Kind::Boolean => "boolean",
            Kind::Number => "number",
            Kind::Object => "object",
            Kind::String => "string",
        }
    }
}

/// What every value seen at one path has in common.
#[derive(Debug, Clone, Default)]
struct Shape {
    /// The kinds seen; null is left out, since it fits any kind.
    kinds: BTreeSet<Kind>,
    /// Object keys, each with its shape and whether every object had it.
    fields: BTreeMap<String, (Shape, bool)>,
    /// The merged shape of every array element, if any array had one.
    items: Option<Box<Shape>>,
}

impl Shape {
    fn of(v: &Value) -> Shape {
        let mut shape = Shape::default();
        match v {
            Value::Null => {}
            Value::Bool(_) => {
                shape.kinds.insert(Kind::Boolean);
            }
            Value::Number(_) => {
                shape.kinds.insert(Kind::Number);
            }
            Value::String(_) => {
                shape.kinds.insert(Kind::String);
            }
            Value::Array(items) => {
                shape.kinds.insert(Kind::Array);
                shape.items = items
                    .iter()
                    .map(Shape::of)
                    .reduce(Shape::merge)
                    .map(Box::new);
            }
            Value::Object(map) => {
                shape.kinds.insert(Kind::Object);
                shape.fields = map
                    .iter()
                    .map(|(k, v)| (k.clone(), (Shape::of(v), true)))
                    .collect();
            }
        }
        shape
    }

    /// One shape for the values of both. A key that one side's objects
    /// lack is optional.
    fn merge(self, other: Shape) -> Shape {
        let mine = self.kinds.contains(&Kind::Object);
        let theirs = other.kinds.contains(&Kind::Object);
        let Shape {
            mut kinds,
            fields: mine_fields,
            items,
        } = self;
        let Shape {
            kinds: other_kinds,
            fields: mut other_fields,
            items: other_items,
        } = other;
        let mut fields = BTreeMap::new();
        for (key, (shape, always)) in mine_fields {
            let merged = match other_fields.remove(&key) {
                Some((o, other_always)) => (shape.merge(o), always && other_always),
                None => (shape, always && !theirs),
            };
            fields.insert(key, merged);
        }
        for (key, (shape, always)) in other_fields {
            fields.insert(key, (shape, always && !mine));
        }
        kinds.extend(other_kinds);
        let items = match (items, other_items) {
            (Some(a), Some(b)) => Some(Box::new(a.merge(*b))),
            (a, b) => a.or(b),
        };
        Shape {
            kinds,
            fields,
            items,
        }
    }

    fn kinds_text(&self) -> String {
        if self.kinds.is_empty() {
            return "null".into();
        }
        self.kinds
            .iter()
            .map(|k| k.name())
            .collect::<Vec<_>>()
            .join(" or ")
    }

    /// Writes how `live` drifted from this shape, by path, in key order.
    fn diff(&self, path: &str, live: &Shape, changes: &mut Vec<Change>) {
        // Only null seen on either side says nothing about the kind.
        if !self.kinds.is_empty() && !live.kinds.is_empty() && !live.kinds.is_subset(&self.kinds) {
            changes.push(Change::Type {
                path: path.to_owned(),
                taped: self.kinds_text(),
                live: live.kinds_text(),
            });
            return;
        }
        if self.kinds.contains(&Kind::Object) && live.kinds.contains(&Kind::Object) {
            let keys: BTreeSet<&String> = self.fields.keys().chain(live.fields.keys()).collect();
            for key in keys {
                let at = format!("{path}.{key}");
                match (self.fields.get(key), live.fields.get(key)) {
                    (Some((x, _)), Some((y, _))) => x.diff(&at, y, changes),
                    (Some((_, true)), None) => changes.push(Change::Removed { path: at }),
                    (None, Some((_, true))) => changes.push(Change::Added { path: at }),
                    _ => {}
                }
            }
        }
        if let (Some(x), Some(y)) = (&self.items, &live.items) {
            x.diff(&format!("{path}[]"), y, changes);
        }
    }
}

/// One entry of a tape whose response drifted, or that could not be checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drifted {
    pub entry: usize,
    pub method: String,
    pub url: String,
    pub changes: Vec<Change>,
}

impl Drifted {
    /// Whether it only needs a key, so that nobody knows whether it drifted.
    pub fn needs_key(&self) -> bool {
        matches!(self.changes[..], [Change::NeedsKey { .. }])
    }
}

/// Compares each live response with its tape entry, in order. `live` gives
/// the response for entry `i`, or an error saying why the request failed,
/// which counts as drift. The app's own entries (`{app}`) and those its
/// own services gave are the code under test, not a source that drifts,
/// and are skipped, as are those [`left_out`] names.
pub fn check(
    tape: &Tape,
    mut live: impl FnMut(usize) -> Result<TapeResponse, String>,
) -> Vec<Drifted> {
    tape.entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| is_sent_again(entry))
        .filter_map(|(i, entry)| {
            let changes = match live(i) {
                Ok(TapeResponse {
                    status: live @ (401 | 403),
                    ..
                }) if (200..300).contains(&entry.response.status) => {
                    vec![Change::NeedsKey { live }]
                }
                Ok(response) => compare(&entry.response, &response),
                Err(why) => vec![Change::Unreachable(why)],
            };
            (!changes.is_empty()).then(|| Drifted {
                entry: i,
                method: entry.request.method.clone(),
                url: entry.request.url.clone(),
                changes,
            })
        })
        .collect()
}

/// Whether an entry came from a source outside the repository.
fn has_source(entry: &TapeEntry) -> bool {
    entry.provenance.is_none() && !crate::tape::is_app_url(&entry.request.url)
}

/// Whether an entry's request only asks its source for something. Another,
/// such as a `POST` to a payment or mail provider, would charge or write to
/// someone each time the tape is checked.
fn is_sent_again(entry: &TapeEntry) -> bool {
    let method = entry.request.method.to_ascii_uppercase();
    has_source(entry) && matches!(method.as_str(), "GET" | "HEAD")
}

/// The requests to an outside source that [`replay`] does not send again,
/// each with the number of its entry: all but `GET` and `HEAD`.
pub fn left_out(tape: &Tape) -> impl Iterator<Item = (usize, &TapeRequest)> {
    let entries = tape.entries.iter().enumerate();
    entries
        .filter(|(_, entry)| has_source(entry) && !is_sent_again(entry))
        .map(|(i, entry)| (i, &entry.request))
}

/// Sends each `GET` and `HEAD` of a tape to the real source through the
/// browser, in `context`, and reports the entries whose responses drifted.
/// [`left_out`] names the others.
pub async fn replay<B: HasBidi>(
    owner: Arc<B>,
    context: &str,
    tape: &Tape,
) -> ToolResult<Vec<Drifted>> {
    let mut live = Vec::with_capacity(tape.entries.len());
    for entry in tape.entries.iter().filter(|entry| is_sent_again(entry)) {
        live.push(replay_one(owner.clone(), context, &entry.request).await?);
    }
    let mut live = live.into_iter();
    Ok(check(tape, |_| live.next().expect("one answer per entry")))
}

/// The path of the empty page replay opens on each source's origin, so
/// its requests are same-origin. A fixture answers it: the source never
/// sees it.
const REPLAY_PAGE: &str = "/__spul_replay__";

/// The origin of an absolute URL as the browser writes it: lower-case
/// scheme and host, no user info, and no port when it is the scheme's
/// default.
pub(crate) fn origin(url: &str) -> Option<String> {
    let (scheme, _) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let (host, port) = crate::host::host_and_port(url)?;
    let default = match scheme.as_str() {
        "http" | "ws" => Some(80),
        "https" | "wss" => Some(443),
        _ => None,
    };
    Some(match port {
        Some(p) if Some(p) != default => format!("{scheme}://{host}:{p}"),
        _ => format!("{scheme}://{host}"),
    })
}

/// How long one replayed request may take, body included.
const REPLAY_TIMEOUT_MS: u64 = 30_000;

/// Sends one taped request from a page on its own origin, with the gate
/// in record mode to read the response.
async fn replay_one<B: HasBidi>(
    owner: Arc<B>,
    context: &str,
    request: &TapeRequest,
) -> ToolResult<Result<TapeResponse, String>> {
    let method = request.method.to_ascii_uppercase();
    let Some(origin) = origin(&request.url) else {
        return Ok(Err(format!(
            "{} has no origin to replay it from",
            request.url
        )));
    };
    let page = format!("{origin}{REPLAY_PAGE}");
    let world = World {
        fixtures: Some(std::collections::BTreeMap::from([(
            "replay-page".to_owned(),
            Fixture {
                matches: RequestMatch {
                    method: Some("GET".into()),
                    url: page.clone(),
                },
                response: FixtureResponse {
                    headers: Some(std::collections::BTreeMap::from([(
                        "content-type".to_owned(),
                        "text/html".to_owned(),
                    )])),
                    body: Some("<!doctype html><title>replay</title>".into()),
                    ..Default::default()
                },
            },
        )])),
        ..Default::default()
    };
    let options = Options {
        world,
        mode: Mode::Record,
        tape: None,
        tape_path: None,
        root: std::path::PathBuf::from("."),
        contexts: Some(vec![context.to_owned()]),
        user_context: None,
    };
    let gate = Interceptor::start(owner.clone(), options).await?;
    let opened = owner
        .bidi()
        .command(
            "browsingContext.navigate",
            json!({"context": context, "url": page, "wait": "interactive"}),
        )
        .await;
    if let Err(e) = opened {
        gate.stop().await;
        return Err(e.into());
    }
    // The taped headers that shape the answer, such as content-type.
    let headers: serde_json::Map<String, Value> = request
        .headers
        .iter()
        .flatten()
        .map(|(name, value)| {
            let value = match value {
                HeaderValue::One(v) => v.clone(),
                HeaderValue::Many(vs) => vs.join(", "),
            };
            (name.clone(), Value::from(value))
        })
        .collect();
    let expression = format!(
        "(async () => {{ \
           const init = {{method: {method}, headers: {headers}, credentials: 'omit', \
                          cache: 'no-store', redirect: 'follow', \
                          signal: AbortSignal.timeout({REPLAY_TIMEOUT_MS})}}; \
           try {{ const r = await fetch({url}, init); await r.arrayBuffer(); return ''; }} \
           catch (e) {{ return String(e); }} \
         }})()",
        method = Value::from(method.as_str()),
        headers = Value::Object(headers),
        url = Value::from(request.url.as_str()),
    );
    let fetched = owner
        .bidi()
        .command(
            "script.evaluate",
            json!({
                "expression": expression,
                "target": {"context": context},
                "awaitPromise": true,
            }),
        )
        .await;
    let report = gate.stop().await;
    let fetched = fetched?;
    if let Some(e) = report.tool_errors.first() {
        return Err(ToolError::Internal(e.clone()));
    }
    // The gate saw this one fetch (the page is a fixture's, and never
    // taped), so its first recorded exchange is the request's first hop,
    // whatever form the tape wrote the URL in.
    let found = report.recorded.into_iter().next();
    Ok(match found {
        Some(entry) => Ok(entry.response),
        None => Err(why_failed(
            &report.failed,
            fetched["result"]["value"].as_str(),
        )),
    })
}

/// Why a request failed. The page is only told that it did ("Failed to
/// fetch"), and the browser says why; but of one that took too long, the
/// page knows why it was aborted.
fn why_failed(browser: &[String], page: Option<&str>) -> String {
    let aborted = ["net::ERR_ABORTED", "NS_BINDING_ABORTED"];
    let browser = browser.iter().map(String::as_str);
    let mut why = browser.filter(|why| !aborted.contains(why)).chain(page);
    let why = why.find(|why| !why.is_empty());
    why.unwrap_or("no response").to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use spul_protocol::world::{TapeProvenance, TapeStatus};
    use std::collections::BTreeMap;

    #[test]
    fn the_browser_says_why_a_request_failed_and_the_page_why_it_gave_up() {
        let failed = |why: &str| [why.to_owned()];
        let (vague, late) = (
            "TypeError: Failed to fetch",
            "TimeoutError: signal timed out",
        );
        let reset = "net::ERR_CONNECTION_ABORTED";
        assert_eq!(why_failed(&failed(reset), Some(vague)), reset);
        for aborted in ["net::ERR_ABORTED", "NS_BINDING_ABORTED", ""] {
            assert_eq!(why_failed(&failed(aborted), Some(late)), late);
        }
        assert_eq!(why_failed(&[], Some("")), "no response");
    }

    fn response(status: u16, kind: Option<&str>, body: &str) -> TapeResponse {
        TapeResponse {
            status,
            headers: kind
                .map(|k| BTreeMap::from([("content-type".to_owned(), HeaderValue::One(k.into()))])),
            body: (!body.is_empty()).then(|| body.to_owned()),
            encoding: None,
        }
    }

    fn json(body: &str) -> TapeResponse {
        response(200, Some("application/json; charset=utf-8"), body)
    }

    #[test]
    fn a_source_that_wants_a_key_has_not_drifted() {
        let entry = |status| TapeEntry {
            request: TapeRequest {
                method: "GET".into(),
                url: "https://api.pay.test/v1/charges".into(),
                headers: None,
                body: None,
                encoding: None,
            },
            response: response(status, None, ""),
            provenance: None,
        };
        let tape = Tape {
            version: 1,
            test: "t".into(),
            recorded_at: "2026-12-20T15:00:00Z".into(),
            entries: vec![entry(200), entry(200), entry(404), entry(401)],
        };
        let now = [401, 403, 401, 401];
        let found = check(&tape, |i| Ok(response(now[i], None, "")));
        let found: Vec<_> = found.iter().map(|d| (d.entry, d.needs_key())).collect();
        // One that was not there before, and one taped without a key.
        assert_eq!(found, [(0, true), (1, true), (2, false)]);
    }

    #[test]
    fn a_contract_is_the_shape_of_what_was_recorded() {
        let broken = |was: &Value, now: &Value| {
            let broken = broken(&json(&was.to_string()), &json(&now.to_string()));
            broken.map(|change| change.to_string())
        };
        for (was, now) in [
            (
                serde_json::json!({"a": 1}),
                serde_json::json!({"a": 2.5, "b": 3}),
            ),
            (
                serde_json::json!({"a": null}),
                serde_json::json!({"a": "x"}),
            ),
            (
                serde_json::json!({"a": "x"}),
                serde_json::json!({"a": null}),
            ),
            (serde_json::json!([]), serde_json::json!([1])),
            (serde_json::json!([{"a": 1}, 2]), serde_json::json!([])),
            // Only the first item's shape is promised.
            (serde_json::json!([1, "x"]), serde_json::json!([2, 3])),
            (
                serde_json::json!({"a": "spul:redacted"}),
                serde_json::json!({"a": 7}),
            ),
        ] {
            assert_eq!(broken(&was, &now), None, "{was} {now}");
        }
        for (was, now, line) in [
            (
                serde_json::json!({"a": 1}),
                serde_json::json!({"b": 1}),
                "$.a is gone",
            ),
            (
                serde_json::json!([{"a": 1}]),
                serde_json::json!([{"a": 1}, {}]),
                "$[].a is gone",
            ),
            (
                serde_json::json!([1, "x"]),
                serde_json::json!([2, "x"]),
                "$[] was number, now string",
            ),
            (
                serde_json::json!({"a": {}}),
                serde_json::json!({"a": []}),
                "$.a was object, now array",
            ),
        ] {
            assert_eq!(broken(&was, &now).as_deref(), Some(line), "{was} {now}");
        }
    }

    #[test]
    fn what_is_no_json_promises_its_status_and_media_type() {
        let text = |kind: &str, body: &str| response(200, Some(kind), body);
        let page = text("text/html", "<p>");
        assert_eq!(
            broken(&page, &text("text/html; charset=utf-8", "<b>")),
            None
        );
        let broken = |was: &TapeResponse, now: &TapeResponse| broken(was, now).unwrap().to_string();
        assert_eq!(
            broken(&page, &text("text/plain", "<p>")),
            "content type was text/html, now text/plain"
        );
        assert_eq!(
            broken(&text("application/json", "{}"), &page),
            "$ was object, now not JSON"
        );
        assert_eq!(
            broken(
                &response(200, None, r#"{"a":1}"#),
                &response(200, None, "{}")
            ),
            "$.a is gone"
        );
        assert_eq!(
            broken(
                &text("application/json", "{}"),
                &text("application/json", "<p>")
            ),
            "$ was object, now not JSON"
        );
        assert_eq!(
            broken(&response(204, None, ""), &response(500, None, "")),
            "status was 204, now 500"
        );
    }

    #[test]
    fn new_values_of_the_same_shape_are_not_drift() {
        assert_eq!(
            compare(
                &json(r#"{"runs":[{"id":"r1","n":1,"ok":true,"tag":null}]}"#),
                &json(
                    r#"{"runs":[{"id":"r9","n":7,"ok":false,"tag":null},{"id":"r2","n":2,"ok":true,"tag":null}]}"#
                ),
            ),
            vec![]
        );
        assert_eq!(
            compare(
                &response(200, Some("text/html"), "<p>a</p>"),
                &response(200, Some("text/html"), "<p>b</p>")
            ),
            vec![]
        );
    }

    #[test]
    fn a_changed_status_or_content_type_is_drift() {
        assert_eq!(
            compare(
                &json("{}"),
                &response(404, Some("text/html"), "<p>gone</p>")
            ),
            vec![
                Change::Status {
                    taped: 200,
                    live: 404
                },
                Change::ContentType {
                    taped: "application/json".into(),
                    live: "text/html".into()
                },
            ]
        );
    }

    #[test]
    fn json_keys_and_types_are_compared_by_path() {
        let changes = compare(
            &json(r#"{"runs":[{"id":"r1","n":1}],"total":1,"next":null}"#),
            &json(r#"{"runs":[{"id":2,"name":"x"}],"next":"abc"}"#),
        );
        assert_eq!(
            changes,
            vec![
                Change::Type {
                    path: "$.runs[].id".into(),
                    taped: "string".into(),
                    live: "number".into()
                },
                Change::Removed {
                    path: "$.runs[].n".into()
                },
                Change::Added {
                    path: "$.runs[].name".into()
                },
                Change::Removed {
                    path: "$.total".into()
                },
            ]
        );
        assert_eq!(changes[0].to_string(), "$.runs[].id was string, now number");
        assert_eq!(changes[1].to_string(), "$.runs[].n is gone");
        assert_eq!(changes[2].to_string(), "$.runs[].name is new");
    }

    #[test]
    fn an_empty_array_says_nothing_about_its_elements() {
        assert_eq!(
            compare(&json(r#"{"a":[]}"#), &json(r#"{"a":[{"x":1}]}"#)),
            vec![]
        );
        assert_eq!(compare(&json(r#"{"a":[1]}"#), &json(r#"{"a":[]}"#)), vec![]);
    }

    #[test]
    fn json_that_no_longer_parses_is_drift() {
        assert_eq!(
            compare(&json(r#"{"a":1}"#), &json("not json")),
            vec![Change::Type {
                path: "$".into(),
                taped: "object".into(),
                live: "not JSON".into()
            }]
        );
    }

    #[test]
    fn check_reports_each_drifted_entry_and_failed_requests() {
        let entry = |url: &str, r: TapeResponse| TapeEntry {
            request: TapeRequest {
                method: "GET".into(),
                url: url.into(),
                headers: None,
                body: None,
                encoding: None,
            },
            response: r,
            provenance: None,
        };
        let tape = Tape {
            version: 1,
            test: "t".into(),
            recorded_at: "2026-12-20T15:00:00Z".into(),
            entries: vec![
                entry("https://a.test/same", json(r#"{"a":1}"#)),
                entry("https://a.test/status", json(r#"{"a":1}"#)),
                entry("https://a.test/down", json(r#"{"a":1}"#)),
            ],
        };
        let drifted = check(&tape, |i| match i {
            0 => Ok(json(r#"{"a":2}"#)),
            1 => Ok(response(500, Some("application/json"), r#"{"a":1}"#)),
            _ => Err("connection refused".into()),
        });
        assert_eq!(
            drifted,
            vec![
                Drifted {
                    entry: 1,
                    method: "GET".into(),
                    url: "https://a.test/status".into(),
                    changes: vec![Change::Status {
                        taped: 200,
                        live: 500
                    }],
                },
                Drifted {
                    entry: 2,
                    method: "GET".into(),
                    url: "https://a.test/down".into(),
                    changes: vec![Change::Unreachable("connection refused".into())],
                },
            ]
        );
    }

    #[test]
    fn the_apps_own_entries_are_not_checked() {
        let entry = |url: &str| TapeEntry {
            request: TapeRequest {
                method: "GET".into(),
                url: url.into(),
                headers: None,
                body: None,
                encoding: None,
            },
            response: json(r#"{"a":1}"#),
            provenance: None,
        };
        let own_service = TapeEntry {
            provenance: Some(TapeProvenance {
                service: "pricing".into(),
                code: format!("sha256:{}", "ab".repeat(32)),
                status: TapeStatus::Provisional,
                accepted_by: None,
            }),
            ..entry("http://pricing/quote")
        };
        let tape = Tape {
            version: 1,
            test: "t".into(),
            recorded_at: "2026-12-20T15:00:00Z".into(),
            entries: vec![
                entry("{app}/index.json"),
                own_service,
                entry("https://a.test/down"),
            ],
        };
        let mut asked = Vec::new();
        let drifted = check(&tape, |i| {
            asked.push(i);
            Err("connection refused".into())
        });
        assert_eq!(asked, vec![2]);
        assert_eq!(drifted.len(), 1);
        assert_eq!(drifted[0].entry, 2);
    }

    #[test]
    fn the_order_of_array_elements_never_matters() {
        let same = |a: &str, b: &str| assert_eq!(compare(&json(a), &json(b)), vec![], "{a} vs {b}");
        same(
            r#"[{"m":{"a":1}},{"m":{"b":2}}]"#,
            r#"[{"m":{"b":2}},{"m":{"a":1}}]"#,
        );
        same(r#"[null,{"x":1}]"#, r#"[{"x":1}]"#);
        same(r#"[1,"a"]"#, r#"["a",1]"#);
        same(r#"[[1],[]]"#, r#"[[],[2]]"#);
    }

    #[test]
    fn a_kind_the_tape_never_had_is_drift_and_a_narrower_one_is_not() {
        assert_eq!(
            compare(&json(r#"[{"a":1},{"a":"s"}]"#), &json(r#"[{"a":2}]"#)),
            vec![]
        );
        assert_eq!(
            compare(&json(r#"[{"a":1}]"#), &json(r#"[{"a":1},{"a":true}]"#)),
            vec![Change::Type {
                path: "$[].a".into(),
                taped: "number".into(),
                live: "boolean or number".into()
            }]
        );
    }

    #[test]
    fn null_fits_any_kind() {
        assert_eq!(
            compare(&json(r#"{"a":null}"#), &json(r#"{"a":"x"}"#)),
            vec![]
        );
        assert_eq!(
            compare(&json(r#"{"a":"x"}"#), &json(r#"{"a":null}"#)),
            vec![]
        );
    }

    #[test]
    fn keys_only_some_elements_carry_are_optional() {
        // `tag` was optional in the tape and is still optional, or absent.
        assert_eq!(
            compare(
                &json(r#"[{"id":1,"tag":"x"},{"id":2}]"#),
                &json(r#"[{"id":3},{"id":4}]"#)
            ),
            vec![]
        );
        assert_eq!(
            compare(
                &json(r#"[{"id":1},{"id":2}]"#),
                &json(r#"[{"id":3,"tag":"y"},{"id":4}]"#)
            ),
            vec![]
        );
        // `id` was in every element and is in none now.
        assert_eq!(
            compare(&json(r#"[{"id":1},{"id":2}]"#), &json(r#"[{"key":1}]"#)),
            vec![
                Change::Removed {
                    path: "$[].id".into()
                },
                Change::Added {
                    path: "$[].key".into()
                },
            ]
        );
    }

    #[test]
    fn base64_json_bodies_compare_as_json() {
        let mut taped = json(r#"{"a":1}"#);
        taped.body = Some("eyJhIjoxfQ==".into()); // {"a":1}
        taped.encoding = Some(BodyEncoding::Base64);
        assert_eq!(compare(&taped, &json(r#"{"a":2}"#)), vec![]);
        assert_eq!(compare(&json(r#"{"a":2}"#), &taped), vec![]);
    }

    #[test]
    fn a_body_that_vanished_is_drift() {
        assert_eq!(
            compare(
                &json(r#"{"a":1}"#),
                &response(200, Some("application/json"), "")
            ),
            vec![Change::Type {
                path: "$".into(),
                taped: "object".into(),
                live: "no body".into()
            }]
        );
    }

    #[test]
    fn legacy_json_types_count_and_a_missing_type_reads_as_none() {
        assert_eq!(
            compare(
                &response(200, Some("text/json"), r#"{"a":1}"#),
                &response(200, Some("text/json"), r#"{"b":1}"#)
            )
            .len(),
            2
        );
        let change = &compare(
            &response(200, None, "x"),
            &response(200, Some("text/html"), "x"),
        )[0];
        assert_eq!(change.to_string(), "content type was (none), now text/html");
    }
}
