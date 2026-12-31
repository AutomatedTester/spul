//! The one-line report CI prints for a failing test.

use std::collections::HashSet;

use serde_json::{json, Value};
use spul_protocol::{
    protocol::{Cause, DivergenceKind},
    timeline::{Event, Stream},
};

/// The longest a value runs in the line before it is cut.
const MAX_VALUE: usize = 80;
/// The longest a path, URL or name runs before it is cut.
const MAX_PART: usize = 100;
/// The longest the whole line runs.
const MAX_LINE: usize = 440;
/// The longest a cause runs.
const MAX_CAUSE: usize = 360;
/// How much of a long text is shown before the place where it differs, and
/// the longest that this part runs.
const BEFORE_DIFFERENCE: usize = 25;
const MAX_AROUND: usize = 60;
/// The longest a request's path runs after the query it was for.
const MAX_PATH: usize = 60;
/// The longest the line runs before its causes.
const MAX_BEFORE_CAUSES: usize = 360;
/// The longest the whole line runs with its causes.
const MAX_WITH_CAUSES: usize = 700;

/// `s` cut to `max` characters, ending in `…` when cut.
fn cut(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let kept: String = s.chars().take(max.saturating_sub(1)).collect();
    format!("{kept}…")
}

fn stream(s: Stream) -> &'static str {
    match s {
        Stream::Action => "action",
        Stream::Tree => "tree",
        Stream::Network => "network",
        Stream::Log => "log",
        Stream::Clock => "clock",
        Stream::Frame => "frame",
        Stream::Service => "service",
        Stream::Span => "span",
    }
}

/// A value as compact JSON on one line, cut to [`MAX_VALUE`] characters.
fn value(v: Option<&Value>) -> String {
    let Some(v) = v else {
        return "absent".into();
    };
    cut(&v.to_string(), MAX_VALUE)
}

/// The two sides of a difference, each as [`value`]. Of long texts that
/// would read the same once cut, the part around the difference.
fn values(x: Option<&Value>, y: Option<&Value>) -> (String, String) {
    let whole = (value(x), value(y));
    let (Some(Value::String(a)), Some(Value::String(b))) = (x, y) else {
        return whole;
    };
    let same = a.chars().zip(b.chars()).take_while(|(a, b)| a == b).count();
    let before: String = a.chars().take(same).collect();
    let before = json!(before).to_string().chars().count();
    if before + BEFORE_DIFFERENCE <= MAX_VALUE || same <= BEFORE_DIFFERENCE {
        return whole;
    }
    let around = |s: &str| {
        let part: String = s.chars().skip(same - BEFORE_DIFFERENCE).collect();
        cut(&json!(format!("…{part}")).to_string(), MAX_AROUND)
    };
    (around(a), around(b))
}

/// A string field, cut to [`MAX_PART`].
fn text(body: &Value, field: &str) -> Option<String> {
    Some(cut(body.get(field)?.as_str()?, MAX_PART))
}

/// What the person answers a dialog, as its button says it or as it is typed.
fn answer(answer: &Value) -> String {
    match answer {
        Value::Bool(true) => "OK".into(),
        Value::Bool(false) => "Cancel".into(),
        text => text.to_string(),
    }
}

/// What the event is about, when its stream says: `GET <url>` for a
/// request, `tap button "Save"` for an action.
fn subject(e: &Event) -> Option<String> {
    let b = &e.body;
    match e.stream {
        Stream::Network => Some(format!("{} {}", text(b, "method")?, text(b, "url")?)),
        Stream::Action => {
            let mut s = text(b, "intent")?;
            if let Some(key) = text(b, "key") {
                s = format!("{s} {key} on");
            }
            if let Some(role) = text(b, "role") {
                s = format!("{s} {role}");
            }
            if b.get("name").is_some() {
                s = format!("{s} {}", value(b.get("name")));
            }
            if b.get("times") == Some(&Value::from(2)) {
                s.push_str(" twice");
            }
            if let Some(button) = text(b, "button") {
                s = format!("{s} with the {button} button");
            }
            if let Some(keys) = b.get("holding").and_then(Value::as_array) {
                let keys: Vec<_> = keys.iter().filter_map(Value::as_str).collect();
                s = format!("{s} holding {}", keys.join("+"));
            }
            if let Some(answers) = b.get("answers").and_then(Value::as_array) {
                let answers: Vec<_> = answers.iter().map(answer).collect();
                s = format!("{s} answering {}", answers.join(", "));
            }
            if let Some(to) = b.get("to") {
                let role = text(to, "role").unwrap_or_default();
                s = format!("{s} to {role} {}", value(to.get("name")));
            }
            Some(s)
        }
        Stream::Service => {
            let process = &e.origin.as_ref()?.process;
            Some(match text(b, "kind")?.as_str() {
                "query" => format!("{process}'s query {}", text(b, "statement")?),
                "job" => format!("{process}'s job {}", text(b, "job")?),
                _ => format!("{process}'s {} {}", text(b, "method")?, text(b, "path")?),
            })
        }
        _ => None,
    }
}

/// The whole event in a few words.
fn describe(e: &Event) -> String {
    let b = &e.body;
    let what = match e.stream {
        Stream::Network => subject(e).map(|s| match text(b, "phase").as_deref() {
            Some("request") => format!("{s} was sent"),
            Some("response") => format!("{s} was answered {}", value(b.get("status"))),
            Some("error") => format!("{s} failed: {}", value(b.get("error"))),
            Some("refused") => format!("{s} was refused"),
            _ => s,
        }),
        Stream::Action => subject(e),
        Stream::Service => subject(e).map(|s| {
            if let Some(rows) = b.get("rows") {
                let plural = if rows == 1 { "" } else { "s" };
                return format!("{s} returning {rows} row{plural}");
            }
            let status = b.get("status").map(|s| format!(" {s}"));
            let phase = text(b, "phase").unwrap_or_default();
            format!("{s} {phase}{}", status.unwrap_or_default())
        }),
        Stream::Clock => match text(b, "kind").as_deref() {
            Some("start") => Some(format!("the clock started, {}", value(b.get("mode")))),
            Some("advance") => Some(format!(
                "the clock advanced from {} to {}",
                value(b.get("from")),
                value(b.get("to"))
            )),
            _ => None,
        },
        _ => None,
    };
    what.unwrap_or_else(|| value(Some(b)))
}

/// A path and the value on each side there.
type Difference<'a> = (String, Option<&'a Value>, Option<&'a Value>);

/// The first place where two compared bodies differ. In a tree, what a
/// node is comes before where it is: a changed name usually moves its
/// bounds too, and the name says more.
fn first_difference<'a>(a: &'a Value, b: &'a Value) -> Option<Difference<'a>> {
    let whole = |skip| differs(String::new(), Some(a), Some(b), skip);
    if a.get("tree").is_some() {
        return whole(Some("bounds")).or_else(|| whole(None));
    }
    whole(None)
}

/// The first place, in document order, where two values differ, leaving
/// out fields named `skip`. A node's children come after its own fields.
fn differs<'a>(
    path: String,
    a: Option<&'a Value>,
    b: Option<&'a Value>,
    skip: Option<&str>,
) -> Option<Difference<'a>> {
    match (a, b) {
        (Some(Value::Object(x)), Some(Value::Object(y))) => {
            let mut keys: Vec<&String> = x.keys().collect();
            keys.extend(y.keys().filter(|k| !x.contains_key(*k)));
            if skip.is_some() {
                keys.retain(|k| skip != Some(k.as_str()));
                keys.sort_by_key(|k| *k == "children");
            }
            keys.into_iter().find_map(|k| {
                let p = if path.is_empty() {
                    k.clone()
                } else {
                    format!("{path}.{k}")
                };
                differs(p, x.get(k), y.get(k), skip)
            })
        }
        (Some(Value::Array(x)), Some(Value::Array(y))) => (0..x.len().max(y.len()))
            .find_map(|i| differs(format!("{path}[{i}]"), x.get(i), y.get(i), skip)),
        _ if a == b => None,
        _ => Some((path, a, b)),
    }
}

fn one_line(s: String) -> String {
    cut(&s.replace(['\n', '\r'], " "), MAX_LINE)
}

/// The request that a service was answering when `e`, one of its queries,
/// ran. All that an action asks of a service has one trace and one span, so
/// where the service was at several requests of the trace, none is named.
pub(crate) fn request_of<'a>(e: &Event, events: &[&'a Event]) -> Option<&'a Event> {
    let of = |e: &Event| {
        let origin = e.origin.as_ref()?;
        Some((origin.process.clone(), origin.trace_id.clone()?))
    };
    let own = of(e)?;
    // With its query: two pages of a list are two requests.
    let whole = |r: &Event| (r.body["method"].clone(), r.body["path"].clone());
    if e.stream != Stream::Service || e.body["kind"] != "query" {
        return None;
    }
    let mut open: Vec<&Event> = vec![];
    for &r in events.iter().take_while(|r| r.seq < e.seq) {
        if r.stream != Stream::Service
            || r.body["kind"] != "request"
            || of(r).as_ref() != Some(&own)
        {
            continue;
        }
        if r.body["phase"] == "received" {
            open.push(r);
        } else if let Some(at) = open.iter().position(|o| whole(o) == whole(r)) {
            open.remove(at);
        }
    }
    match open[..] {
        [one] => Some(one),
        _ => None,
    }
}

/// What a request asked for: its method and its path, without its query.
/// The browser's side of a request and the service's read the same.
pub(crate) fn asked(e: &Event) -> Option<(&str, &str)> {
    let field = |name: &str| e.body.get(name)?.as_str();
    let whole = field("path").or_else(|| Some(crate::web_origin(field("url")?)?.1))?;
    let end = whole.find(['?', '#']).unwrap_or(whole.len());
    Some((field("method")?, &whole[..end]))
}

/// Which request a query was for, to say after it.
fn during(request: Option<&Event>) -> String {
    request.map_or(String::new(), |r| {
        let part = |field| text(&r.body, field).unwrap_or_default();
        let path = cut(&part("path"), MAX_PATH);
        format!(" while it answered {} {path}", part("method"))
    })
}

/// A cause in one line: `service:pricing's query SELECT ...: rows is 2, was
/// 1`. Each side is an event with what the comparison compared of it.
/// `request` is the one a query was for, when no other cause names it.
pub(crate) fn cause(
    request: Option<&Event>,
    event: Option<(&Event, &Value)>,
    counterpart: Option<(&Event, &Value)>,
) -> String {
    let during = during(request);
    let named = |e: &Event, words: String| match (e.stream, &e.origin) {
        // A service event's words name its process already.
        (Stream::Service, _) | (_, None) => words + &during,
        (_, Some(o)) => format!("{}'s {words}", o.process),
    };
    let line = match (event, counterpart) {
        (Some((e, x)), Some((_, y))) => {
            let lead = named(e, subject(e).unwrap_or_else(|| stream(e.stream).into()));
            match first_difference(x, y) {
                Some((path, x, y)) => {
                    let path = cut(&path, MAX_PART);
                    let (x, y) = values(x, y);
                    format!("{lead}: {path} is {x}, was {y}")
                }
                None => format!("{lead} differs"),
            }
        }
        (Some((e, _)), None) => format!("{} is new", named(e, describe(e))),
        (None, Some((c, _))) => format!("{} never happened", named(c, describe(c))),
        (None, None) => String::new(),
    };
    cut(&line.replace(['\n', '\r'], " "), MAX_CAUSE)
}

/// The report followed by its causes, each after `because`: the deepest
/// always, then as many of the nearest as fit. One in the same words as
/// another, such as a call a service repeats, is said once.
/// `left_out` more were not listed at all.
pub(crate) fn with_causes(line: String, causes: &[Cause], left_out: usize) -> String {
    let Some((deepest, nearer)) = causes.split_last() else {
        return line;
    };
    let words = |c: &Cause| format!(", because {}", c.line);
    let mut out = cut(&line, MAX_BEFORE_CAUSES);
    let last = words(deepest);
    // Room for the deepest and for saying how many were left out.
    let room = MAX_WITH_CAUSES - last.chars().count() - 24;
    let mut said = HashSet::from([deepest.line.as_str()]);
    let nearer: Vec<&Cause> = nearer.iter().filter(|c| said.insert(&c.line)).collect();
    let mut left = nearer.len() + left_out;
    for c in nearer {
        let next = words(c);
        if out.chars().count() + next.chars().count() > room {
            break;
        }
        out.push_str(&next);
        left -= 1;
    }
    if left > 0 {
        out.push_str(&format!(", and {left} more"));
    }
    out + &last
}

/// The difference in one line. `request` is the one that a query was for.
pub(crate) fn report(
    kind: DivergenceKind,
    request: Option<&Event>,
    run: &str,
    baseline: &str,
    event: Option<(&Event, &Value)>,
    counterpart: Option<(&Event, &Value)>,
) -> String {
    // Each event with what the comparison compared of it, so the line names
    // the field that broke the match.
    let (event, compared_e) = (event.map(|(e, _)| e), event.map(|(_, v)| v));
    let (counterpart, compared_c) = (counterpart.map(|(c, _)| c), counterpart.map(|(_, v)| v));
    let during = during(request);
    let whole = |e: &Event| describe(e) + &during;
    let line = match (kind, event, counterpart) {
        (DivergenceKind::Changed, Some(e), Some(c)) => {
            let at = format!("event {} ({})", e.seq, stream(e.stream));
            let (ea, ca) = (
                compared_e.cloned().unwrap_or_default(),
                compared_c.cloned().unwrap_or_default(),
            );
            let diff = (e.stream == c.stream)
                .then(|| first_difference(&ea, &ca))
                .flatten()
                .filter(|(path, _, _)| !path.is_empty());
            match diff {
                Some((path, x, y)) => {
                    let path = cut(&path, MAX_PART);
                    let lead = subject(e).map_or(String::new(), |s| format!("{s}{during}: "));
                    let (x, y) = values(x, y);
                    format!(
                        "{at}: {lead}{path} is {x}; the baseline {baseline} had {y} at event {}",
                        c.seq
                    )
                }
                None => format!(
                    "{at}: {}; the baseline {baseline} had event {} ({}): {}",
                    whole(e),
                    c.seq,
                    stream(c.stream),
                    describe(c)
                ),
            }
        }
        (DivergenceKind::Extra, Some(e), _) => {
            let never = if e.stream == Stream::Network {
                "never made it"
            } else {
                "had no such event"
            };
            format!(
                "event {} ({}): {}; the baseline {baseline} {never}",
                e.seq,
                stream(e.stream),
                whole(e)
            )
        }
        (DivergenceKind::Missing, _, Some(c)) => format!(
            "{run} never had the baseline {baseline}'s event {} ({}): {}",
            c.seq,
            stream(c.stream),
            whole(c)
        ),
        _ => format!("{run} differs from the baseline {baseline}"),
    };
    one_line(line)
}
