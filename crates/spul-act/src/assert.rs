//! State assertions read the settled tree once; history assertions ask the
//! timeline. Neither retries.

use std::{
    cell::Cell,
    collections::{BTreeMap, HashSet},
};

use serde::Serialize;
use serde_json::Value;
use spul_protocol::{
    protocol::{
        AssertHistoryParams, AssertResult, AssertStateParams, AttributeExpectation, Candidate,
        Error, ErrorKind, EventMatcher, HistoryPredicate, Locator, Node, Outcome, ServiceEventKind,
        ServiceEventPhase, StateExpectation, TextExpectation,
    },
    timeline::{Event, Stream},
    tool::ToolError,
};
use spul_semantic::{normalize, Look, Resolution};
use spul_timeline::{Query, TimelineReader};

use crate::{
    pipeline::{
        describe, describe_locator, find, has_state, look_at_tree, still_shown, visible, InFrame,
    },
    tick, ActResult, Actor,
};

pub(crate) async fn assert_state(
    actor: &Actor<'_>,
    params: &AssertStateParams,
) -> ActResult<AssertResult> {
    let e = &params.expect;
    if e.url.is_some() {
        return Err(ToolError::NotImplemented("checking the address of this app").into());
    }
    let Some(locator) = &params.locator else {
        return Err(Error::new(
            ErrorKind::InvalidParams,
            "a check of an element needs a locator",
        ));
    };
    let blank = |want: &TextExpectation| match want {
        TextExpectation::Whole(_) => false,
        TextExpectation::Part(part) => part.contains.trim().is_empty(),
    };
    if e.text.iter().chain(e.texts.iter().flatten()).any(blank) {
        // Every text would have it.
        return Err(Error::new(
            ErrorKind::InvalidParams,
            "a part of a text cannot be blank",
        ));
    }
    let Look { document, root, .. } = actor.tree.look().await?;
    let wanted = describe_locator(locator);
    let result = |outcome, detail: String| AssertResult {
        outcome,
        detail,
        events: None,
        error_code: None,
    };
    if let Some(want) = e.count {
        let alone = StateExpectation {
            count: e.count,
            ..StateExpectation::default()
        };
        if *e != alone {
            return Err(Error::new(
                ErrorKind::InvalidParams,
                "count is of every match, so it cannot go with a check of one element",
            ));
        }
        let (outcome, detail) = count(&root, locator, want)?;
        return Ok(result(outcome, detail));
    }
    if let Some(want) = &e.texts {
        let alone = StateExpectation {
            texts: e.texts.clone(),
            ..StateExpectation::default()
        };
        if *e != alone {
            return Err(Error::new(
                ErrorKind::InvalidParams,
                "texts are of every match, so they cannot go with a check of one element",
            ));
        }
        if want.is_empty() {
            return Err(Error::new(
                ErrorKind::InvalidParams,
                "no texts say nothing to check: for none of them, check that the count is 0",
            ));
        }
        let (outcome, detail) = in_order(actor, &document, &root, locator, want).await?;
        return Ok(result(outcome, detail));
    }
    match (actor.resolve)(&root, locator)? {
        Resolution::None => {
            let only_hidden = params.expect
                == StateExpectation {
                    visible: Some(false),
                    ..StateExpectation::default()
                };
            Ok(if only_hidden {
                result(
                    Outcome::Pass,
                    format!("nothing matches {wanted}, so it is not visible"),
                )
            } else {
                result(Outcome::Fail, format!("nothing matches {wanted}"))
            })
        }
        Resolution::Ambiguous(candidates) => Err(ambiguous(locator, candidates, &params.session)),
        Resolution::One(id) => {
            let node = find(&root, &id).ok_or_else(|| {
                Error::new(
                    ErrorKind::ToolError,
                    format!("the resolver chose {id}, which is not in the tree"),
                )
            })?;
            let mut misses = mismatches(node, e);
            if let Some(want) = &e.attributes {
                let shown = Shown::around(actor, &document, &[node]);
                misses.extend(attributes(actor, node, want).await?);
                shown.still(actor, locator).await?;
            }
            if let Some(want) = &e.text {
                let shown = Shown::around(actor, &document, &[node]);
                let said = &texts(actor, &[node]).await?[0];
                shown.still(actor, locator).await?;
                misses.extend(text_mismatch(node, want, said));
            }
            if let Some(other) = &e.before {
                misses.extend(not_before(actor, &root, node, other, &params.session)?);
            }
            Ok(if misses.is_empty() {
                result(Outcome::Pass, format!("{} is as expected", describe(node)))
            } else {
                result(
                    Outcome::Fail,
                    format!("{}: {}", describe(node), misses.join("; ")),
                )
            })
        }
    }
}

fn ambiguous(locator: &Locator, candidates: Vec<Candidate>, session: &str) -> Error {
    let wanted = describe_locator(locator);
    Error::new(
        ErrorKind::Ambiguous,
        format!("{wanted} matches {} nodes", candidates.len()),
    )
    .with_candidates(candidates)
    .with_next(look_at_tree(session))
}

/// Checks what each match that a person can see says, one after the other.
async fn in_order(
    actor: &Actor<'_>,
    document: &Option<String>,
    root: &Node,
    locator: &Locator,
    want: &[TextExpectation],
) -> ActResult<(Outcome, String)> {
    /// Enough to see what is there, without a page of text.
    const LISTED: usize = 10;
    let wanted = describe_locator(locator);
    let matches = spul_semantic::matching(root, locator)?;
    let nodes: Vec<&Node> = matches.iter().map(|(n, _)| *n).collect();
    let seen: Vec<&Node> = nodes.into_iter().filter(|n| visible(n)).collect();
    if seen.is_empty() {
        let detail = format!("expected {} of {wanted}, found none", want.len());
        return Ok((Outcome::Fail, detail));
    }
    let shown = Shown::around(actor, document, &seen);
    let said = texts(actor, &seen).await?;
    shown.still(actor, locator).await?;
    let differs = |(at, (want, said)): (usize, (&TextExpectation, &String))| {
        let (want, said) = (describe_text(want), shortened(said));
        format!(
            "expected number {} of {wanted} to say {want}, found {said:?}",
            at + 1
        )
    };
    let what = if want.len() == said.len() {
        let mut pairs = want.iter().zip(&said).enumerate();
        match pairs.find(|(_, (want, said))| !text_agrees(want, said)) {
            None => {
                return Ok((
                    Outcome::Pass,
                    format!("all {} of {wanted} are as expected", said.len()),
                ))
            }
            Some(pair) => differs(pair),
        }
    } else {
        format!("expected {} of {wanted}, found {}", want.len(), said.len())
    };
    let mut list: Vec<_> = said
        .iter()
        .take(LISTED)
        .map(|s| format!("{:?}", shortened(s)))
        .collect();
    if said.len() > LISTED {
        list.push(format!("and {} more", said.len() - LISTED));
    }
    Ok((
        Outcome::Fail,
        format!("{what}. They say: {}", list.join(", ")),
    ))
}

/// Why `node` does not come before the one that `other` finds.
fn not_before(
    actor: &Actor<'_>,
    root: &Node,
    node: &Node,
    other: &Locator,
    session: &str,
) -> ActResult<Option<String>> {
    let expected = |what: String| {
        Some(format!(
            "expected to come before {}, but {what}",
            describe_locator(other)
        ))
    };
    let id = match (actor.resolve)(root, other)? {
        Resolution::One(id) => id,
        Resolution::None => return Ok(expected("nothing matches that".into())),
        Resolution::Ambiguous(candidates) => return Err(ambiguous(other, candidates, session)),
    };
    if id == node.id {
        return Ok(expected("it is the same element".into()));
    }
    if find(node, &id).is_some() {
        return Ok(expected("that is in it".into()));
    }
    let after = find(root, &id).ok_or_else(|| {
        Error::new(
            ErrorKind::ToolError,
            format!("the resolver chose {id}, which is not in the tree"),
        )
    })?;
    if find(after, &node.id).is_some() {
        return Ok(expected("it is in that".into()));
    }
    Ok(if first_of(root, [&node.id, &id]) == Some(&node.id) {
        None
    } else {
        expected("it comes after it".into())
    })
}

/// Which of these ids the tree has first.
fn first_of<'a>(n: &'a Node, ids: [&str; 2]) -> Option<&'a String> {
    if ids.contains(&n.id.as_str()) {
        return Some(&n.id);
    }
    n.children.iter().find_map(|c| first_of(c, ids))
}

/// Counts the matches a person can see.
fn count(root: &Node, locator: &Locator, want: u64) -> ActResult<(Outcome, String)> {
    /// Enough to see what is there, without a page of names.
    const NAMED: usize = 10;
    let wanted = describe_locator(locator);
    let matches = spul_semantic::matching(root, locator)?;
    let seen: Vec<&Node> = matches
        .iter()
        .map(|(n, _)| *n)
        .filter(|n| visible(n))
        .collect();
    let hidden = matches.len() - seen.len();
    if seen.len() as u64 == want {
        return Ok((Outcome::Pass, format!("found {want} of {wanted}")));
    }
    let mut detail = format!("expected {want} of {wanted}, found {}", seen.len());
    if !seen.is_empty() {
        let mut names: Vec<_> = seen.iter().take(NAMED).map(|n| describe(n)).collect();
        if seen.len() > NAMED {
            names.push(format!("and {} more", seen.len() - NAMED));
        }
        detail.push_str(&format!(": {}", names.join(", ")));
    }
    if hidden > 0 {
        detail.push_str(&format!("; {hidden} more hidden"));
    }
    Ok((Outcome::Fail, detail))
}

/// The page that some nodes are on, and the frames that show them, as they
/// were looked at.
struct Shown<'a> {
    document: &'a Option<String>,
    frames: Vec<InFrame>,
}

impl<'a> Shown<'a> {
    fn around(actor: &Actor<'_>, document: &'a Option<String>, nodes: &[&Node]) -> Shown<'a> {
        let mut frames: Vec<InFrame> = Vec::new();
        for n in nodes {
            let frame = InFrame::of(&actor.tree.place(&n.id));
            frames.extend(frame.filter(|f| !frames.contains(f)));
        }
        Shown { document, frames }
    }

    /// Refuses what was read of them if another page is there by now: that
    /// one counts its nodes from the start again, so its node of an id is
    /// another.
    async fn still(&self, actor: &Actor<'_>, locator: &Locator) -> ActResult<()> {
        let mut same = still_shown(actor, self.document.as_ref(), None).await?;
        for frame in &self.frames {
            same = same && still_shown(actor, self.document.as_ref(), Some(frame)).await?;
        }
        if same {
            return Ok(());
        }
        let wanted = describe_locator(locator);
        Err(Error::new(
            ErrorKind::ToolError,
            format!("another page loaded as {wanted} was read"),
        ))
    }
}

/// Everything that each node says, white space collapsed.
async fn texts(actor: &Actor<'_>, nodes: &[&Node]) -> ActResult<Vec<String>> {
    let ids = nodes.iter().map(|n| n.id.clone()).collect();
    let said = actor.tree.texts(ids).await?;
    let gone = |n: &Node| {
        Error::new(
            ErrorKind::ToolError,
            format!("the page took {} away as it was read", describe(n)),
        )
    };
    let mut said = said.into_iter();
    let text = |n: &&Node| match (n.role.as_str(), said.next().flatten()) {
        // Texts side by side are one node here and several in the page.
        ("text", _) => Ok(normalize(&n.name)),
        (_, Some(text)) => Ok(normalize(&text)),
        (_, None) => Err(gone(n)),
    };
    nodes.iter().map(text).collect()
}

/// How what `n` says differs from what it should say.
fn text_mismatch(n: &Node, want: &TextExpectation, said: &str) -> Option<String> {
    if text_agrees(want, said) {
        return None;
    }
    // A person reads what is in a field, but it is not text of the page's.
    let value = n.value.as_ref().filter(|v| !v.is_empty());
    let value = value.map_or(String::new(), |v| format!(" (its value is {v:?})"));
    let (want, found) = (describe_text(want), shortened(said));
    Some(format!("expected text {want}, found {found:?}{value}"))
}

fn text_agrees(want: &TextExpectation, said: &str) -> bool {
    match want {
        TextExpectation::Whole(text) => normalize(text) == said,
        TextExpectation::Part(part) => said.contains(&normalize(&part.contains)),
    }
}

fn describe_text(want: &TextExpectation) -> String {
    match want {
        TextExpectation::Whole(text) => format!("{:?}", normalize(text)),
        TextExpectation::Part(part) => format!("with {:?} in it", normalize(&part.contains)),
    }
}

/// Enough of a text to see what it is about: a page can say a lot.
fn shortened(text: &str) -> String {
    const ENOUGH: usize = 400;
    match text.char_indices().nth(ENOUGH) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

/// Reads the attributes that are asked about, and says which differ.
async fn attributes(
    actor: &Actor<'_>,
    n: &Node,
    want: &BTreeMap<String, AttributeExpectation>,
) -> ActResult<Vec<String>> {
    use AttributeExpectation::{Part, There, Value};
    let names = want.keys().cloned().collect();
    let found = actor.tree.attributes(&n.id, names).await?.ok_or_else(|| {
        Error::new(
            ErrorKind::ToolError,
            format!("the page took {} away as it was read", describe(n)),
        )
    })?;
    if found.is_empty() {
        return Ok(vec![format!(
            "{} has no attributes: ask the element around it",
            n.role
        )]);
    }
    let differs = |(name, want): (&String, &AttributeExpectation)| {
        let found = found.get(name).and_then(Option::as_deref);
        match (want, found) {
            (There(false), Some(it)) => Some(format!("expected no {name}, found {it:?}")),
            (There(true), None) => Some(format!("expected {name}, but it has none")),
            (Value(v), None) => Some(format!("expected {name} {v:?}, but it has none")),
            (Value(v), Some(it)) if v != it => Some(format!("expected {name} {v:?}, found {it:?}")),
            (Part(p), None) => Some(format!(
                "expected {name} with {:?} in it, but it has none",
                p.contains
            )),
            (Part(p), Some(it)) if !it.contains(&p.contains) => Some(format!(
                "expected {name} with {:?} in it, found {it:?}",
                p.contains
            )),
            _ => None,
        }
    };
    Ok(want.iter().filter_map(differs).collect())
}

fn mismatches(n: &Node, e: &StateExpectation) -> Vec<String> {
    let mut out = Vec::new();
    let word = |b: bool, yes: &str, no: &str| if b { yes.to_owned() } else { no.to_owned() };
    if let Some(want) = e.visible {
        if visible(n) != want {
            out.push(format!(
                "expected {}, but it is {}",
                word(want, "visible", "not visible"),
                word(!want, "visible", "not visible")
            ));
        }
    }
    if let Some(want) = e.enabled {
        let enabled = !has_state(n, "disabled");
        if enabled != want {
            out.push(format!(
                "expected {}, but it is {}",
                word(want, "enabled", "disabled"),
                word(enabled, "enabled", "disabled")
            ));
        }
    }
    let current = Ok(has_state(n, "current"));
    for (want, is, state) in [
        (e.checked, tick::checked(n), "checked"),
        (e.selected, tick::selected(n), "selected"),
        (e.current, current, "current"),
    ] {
        let Some(want) = want else { continue };
        let not = |b: bool| if b { "" } else { "not " };
        let found = match is {
            Ok(is) if is == want => continue,
            Ok(is) => format!("it is {}{state}", not(is)),
            Err(why) => why,
        };
        out.push(format!("expected {}{state}, but {found}", not(want)));
    }
    if let Some(want) = &e.value {
        let found = n.value.as_deref().unwrap_or_default();
        if found != want {
            out.push(format!("expected value {want:?}, found {found:?}"));
        }
    }
    if let Some(want) = &e.name {
        if &n.name != want {
            out.push(format!("expected name {want:?}, found {:?}", n.name));
        }
    }
    out
}

/// Evaluates a history predicate over one run's timeline.
pub fn assert_history(
    timeline: &dyn TimelineReader,
    run: &str,
    params: &AssertHistoryParams,
) -> ActResult<AssertResult> {
    for m in std::iter::once(&params.subject).chain(&params.other) {
        if let Some(locator) = &m.locator {
            // No event could match one that makes no sense, so its never
            // would always pass.
            spul_semantic::check(locator)
                .map_err(|e| Error::new(ErrorKind::InvalidParams, e.to_string()))?;
        }
        let within = m.locator.as_ref().is_some_and(|l| l.within.is_some());
        if within && m.stream != Stream::Action {
            // A diff names an added node's parent only by id, so what is
            // around it cannot be told from the event alone.
            return Err(Error::new(
                ErrorKind::InvalidParams,
                "within is only supported on action matchers",
            ));
        }
        check_matcher(m)?;
    }
    let other = match (params.predicate, &params.other) {
        (HistoryPredicate::Before, None) => {
            return Err(Error::new(
                ErrorKind::InvalidParams,
                "before needs another event matcher in other",
            ))
        }
        (HistoryPredicate::Before, Some(o)) => Some(o),
        _ => None,
    };
    let network = std::iter::once(&params.subject)
        .chain(other)
        .any(|m| m.stream == Stream::Network);
    let later = if network {
        later_steps(timeline, run)?
    } else {
        HashSet::new()
    };
    // Set by an event that would match, were it known whose it is.
    let unknown = Cell::new(false);
    let test = |m: &EventMatcher, e: &Event| {
        let agrees = matches(m, e) && !later.contains(&e.seq);
        unknown.set(unknown.get() || agrees && m.process.is_some() && e.origin.is_none());
        agrees && from_process(m, e)
    };
    let subject = |e: &Event| test(&params.subject, e);
    let other_fn = other.map(|o| move |e: &Event| test(o, e));
    let (held, events) = timeline.history(
        run,
        params.predicate,
        &subject,
        other_fn.as_ref().map(|f| f as &dyn Fn(&Event) -> bool),
    )?;
    if unknown.get() {
        return Err(Error::new(
            ErrorKind::NotImplemented,
            "an event that agrees with the rest of the matcher does not say which process it \
             came from, so process cannot be checked on it",
        ));
    }
    let seqs = events
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let detail = match params.predicate {
        HistoryPredicate::Once if held => format!("happened once, at event {seqs}"),
        HistoryPredicate::Once if events.is_empty() => "never happened".to_owned(),
        HistoryPredicate::Once => format!("happened {} times, at events {seqs}", events.len()),
        HistoryPredicate::Never if held => "never happened".to_owned(),
        HistoryPredicate::Never => format!("happened {} times, at events {seqs}", events.len()),
        HistoryPredicate::Before if held => format!("happened first, at events {seqs}"),
        HistoryPredicate::Before => format!("did not happen first; events {seqs}"),
    };
    Ok(AssertResult {
        outcome: if held { Outcome::Pass } else { Outcome::Fail },
        detail,
        events: Some(events),
        error_code: None,
    })
}

/// The network events that are not the first step of their request, by their
/// places. Each hop of a redirect has its request's id and is one of its own.
fn later_steps(timeline: &dyn TimelineReader, run: &str) -> ActResult<HashSet<u64>> {
    let query = Query {
        streams: Some(vec![Stream::Network]),
        ..Query::default()
    };
    let mut begun = HashSet::new();
    let mut later = HashSet::new();
    for e in timeline.events(run, &query)? {
        let Some(request) = e.body["request"].as_str() else {
            continue;
        };
        let hop = e.body["redirect_count"].as_u64().unwrap_or(0);
        if !begun.insert((request.to_owned(), hop)) {
            later.insert(e.seq);
        }
    }
    Ok(later)
}

/// Refuses a matcher that no event could match, whose `never` would always
/// pass: a field that events of its stream do not have, or fields of
/// service events of different kinds.
fn check_matcher(m: &EventMatcher) -> ActResult<()> {
    use ServiceEventKind::{Job, Query, Request};
    let refuse = |why: String| Err(Error::new(ErrorKind::InvalidParams, why));
    if m.stream == Stream::Span {
        return refuse("the span stream cannot be matched: spans are sampled detail".into());
    }
    // Each field given that only service events have, with the kind that
    // has it (`kind` itself first, so the others are held against it).
    let mut fields: Vec<(&str, ServiceEventKind)> = Vec::new();
    fields.extend(m.kind.map(|k| ("kind", k)));
    fields.extend(m.phase.map(|p| {
        let request = matches!(p, ServiceEventPhase::Received | ServiceEventPhase::Answered);
        ("phase", if request { Request } else { Job })
    }));
    fields.extend(m.path.as_ref().map(|_| ("path", Request)));
    fields.extend(m.job.as_ref().map(|_| ("job", Job)));
    fields.extend(m.database.as_ref().map(|_| ("database", Query)));
    if m.stream != Stream::Service {
        if let Some((field, _)) = fields.first() {
            return refuse(format!("{field} is only supported on service matchers"));
        }
        let requests = matches!(m.stream, Stream::Network | Stream::Action);
        for (field, set) in [("method", m.method.is_some()), ("url", m.url.is_some())] {
            if set && !requests {
                return refuse(format!(
                    "{field} is not supported on {:?} matchers: no event there has one",
                    m.stream
                ));
            }
        }
        return Ok(());
    }
    if let Some(process) = m.process.as_deref() {
        if process != "test" && !process.starts_with("service:") {
            return refuse(format!(
                "service events come from service:<name> or test, never from {process}"
            ));
        }
    }
    fields.extend(m.method.as_ref().map(|_| ("method", Request)));
    for (field, set) in [("locator", m.locator.is_some()), ("url", m.url.is_some())] {
        if set {
            return refuse(format!("{field} is not supported on service matchers"));
        }
    }
    match fields.first() {
        Some(&(first, kind)) => match fields.iter().find(|(_, k)| *k != kind) {
            Some((field, _)) => refuse(format!(
                "no service event has both that {first} and that {field}: they are of \
                 different kinds"
            )),
            None => Ok(()),
        },
        None => Ok(()),
    }
}

/// Whether an event matches: same stream, and every field the matcher
/// sets agrees with the event's body. [`from_process`] checks `process`.
fn matches(m: &EventMatcher, e: &Event) -> bool {
    let field = |want: &Option<String>, key: &str| agrees(want, e.body.get(key));
    e.stream == m.stream
        && field(&m.method, "method")
        && field(&m.url, "url")
        && names(m.kind, e.body.get("kind"))
        && names(m.phase, e.body.get("phase"))
        && field(&m.job, "job")
        && field(&m.database, "database")
        && m.path.as_deref().map_or(true, |glob| {
            let path = e.body.get("path").and_then(Value::as_str);
            path.is_some_and(|p| spul_world::glob::matches(glob, p))
        })
        && m.locator.as_ref().map_or(true, |l| mentions(&e.body, l))
}

/// Whether an event came from the process the matcher names, if it does.
fn from_process(m: &EventMatcher, e: &Event) -> bool {
    let process = e.origin.as_ref().map(|o| o.process.as_str());
    m.process
        .as_deref()
        .map_or(true, |want| process == Some(want))
}

/// An unset expectation agrees with anything; a set one needs an equal value.
fn agrees(want: &Option<String>, found: Option<&Value>) -> bool {
    want.as_deref()
        .map_or(true, |w| found.and_then(Value::as_str) == Some(w))
}

/// Whether an unset or set `kind` or `phase` agrees with the body's.
fn names(want: Option<impl Serialize>, found: Option<&Value>) -> bool {
    want.map_or(true, |w| serde_json::to_value(w).ok().as_ref() == found)
}

/// Whether a body mentions a node the locator describes: any object with a
/// `role`, anywhere in it, whose role, name and id (`id`, or `node` in an
/// action record) agree. A `within` must agree with a node around it: one
/// whose `children` hold it, or one in its `ancestors` (an action record
/// lists its target's, nearest first). An action's own `locator` says how a
/// test found the node, not what it reached, and its `ancestors` are not
/// what it reached either, so neither is searched.
fn mentions(body: &Value, l: &Locator) -> bool {
    search(body, l, &[])
}

type Obj = serde_json::Map<String, Value>;

/// `around` holds the nodes enclosing `v` in the body, nearest first.
fn search(v: &Value, l: &Locator, around: &[&Obj]) -> bool {
    match v {
        Value::Object(obj) => {
            let is_node = obj.get("role").is_some_and(Value::is_string);
            if is_node && describes(obj, l) {
                let listed = obj.get("ancestors").and_then(Value::as_array);
                let chain: Vec<&Obj> = around
                    .iter()
                    .copied()
                    .chain(listed.into_iter().flatten().filter_map(Value::as_object))
                    .collect();
                if inside(l.within.as_deref(), &chain) {
                    return true;
                }
            }
            let mut inner = Vec::with_capacity(around.len() + 1);
            inner.push(obj);
            inner.extend_from_slice(around);
            obj.iter().any(|(key, v)| match key.as_str() {
                "locator" | "ancestors" => false,
                "children" if is_node => search(v, l, &inner),
                _ => search(v, l, around),
            })
        }
        Value::Array(items) => items.iter().any(|v| search(v, l, around)),
        _ => false,
    }
}

/// Whether a node object's role, name and id agree with the locator's.
fn describes(obj: &Obj, l: &Locator) -> bool {
    let id = obj.get("id").or_else(|| obj.get("node"));
    obj.get("role").is_some_and(Value::is_string)
        && agrees(&l.role, obj.get("role"))
        && match obj.get("name").and_then(Value::as_str) {
            Some(name) => spul_semantic::name_matches(l, name),
            None => l.name.is_none() && l.contains.is_none(),
        }
        && agrees(&l.handle, id)
}

/// Whether some node in `chain` (nearest first) agrees with `within`, with
/// its own `within` agreeing further out: what `within` means to the
/// resolver (`spul_semantic::resolve`), kept in step with it. Action
/// records written before they listed ancestors match no `within`.
fn inside(within: Option<&Locator>, chain: &[&Obj]) -> bool {
    let Some(w) = within else { return true };
    (0..chain.len()).any(|i| describes(chain[i], w) && inside(w.within.as_deref(), &chain[i + 1..]))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::fake::{self, by_role_name, node, page, FakePage, FakeTimeline};
    use crate::ActConfig;
    use serde_json::json;
    use spul_protocol::{
        protocol::{ErrorKind, EventMatcher, HistoryPredicate, Locator, Outcome, StateExpectation},
        timeline::{Origin, Stream},
    };

    fn actor<'a>(p: &'a FakePage, t: &'a FakeTimeline) -> Actor<'a> {
        Actor {
            app: p,
            tree: p,
            timeline: t,
            resolve: fake::resolve,
            config: ActConfig {
                idle_ceiling: Duration::from_millis(50),
                max_attempts: 3,
            },
            soon: None,
            beside: None,
        }
    }

    fn expect(locator: Locator, expect: StateExpectation) -> AssertStateParams {
        AssertStateParams {
            session: "s1".into(),
            locator: Some(locator),
            expect,
        }
    }

    fn checkout_page() -> FakePage {
        let mut total = node("t1", "textbox", "Total", (0.0, 0.0, 100.0, 20.0));
        total.value = Some("£42".into());
        let mut pay = node("b1", "button", "Pay", (0.0, 40.0, 80.0, 30.0));
        pay.states = vec!["disabled".into()];
        FakePage::new(page(vec![total, pay]))
    }

    async fn check(p: &FakePage, params: AssertStateParams) -> ActResult<AssertResult> {
        let t = FakeTimeline::default();
        actor(p, &t).assert_state(&params).await
    }

    #[tokio::test]
    async fn a_matching_state_passes_after_one_read() {
        let p = checkout_page();
        let r = check(
            &p,
            expect(
                by_role_name("textbox", "Total"),
                StateExpectation {
                    visible: Some(true),
                    enabled: Some(true),
                    value: Some("£42".into()),
                    name: Some("Total".into()),
                    ..StateExpectation::default()
                },
            ),
        )
        .await
        .unwrap();
        assert_eq!(r.outcome, Outcome::Pass, "{}", r.detail);
        assert_eq!(p.state.lock().unwrap().snapshots, 1);
        assert!(p.inputs().is_empty());
    }

    #[tokio::test]
    async fn a_mismatch_fails_and_says_what_differed() {
        let p = checkout_page();
        let r = check(
            &p,
            expect(
                by_role_name("button", "Pay"),
                StateExpectation {
                    enabled: Some(true),
                    ..StateExpectation::default()
                },
            ),
        )
        .await
        .unwrap();
        assert_eq!(r.outcome, Outcome::Fail);
        assert!(r.detail.contains("enabled"), "{}", r.detail);
        assert!(r.detail.contains("disabled"), "{}", r.detail);
    }

    #[tokio::test]
    async fn a_wrong_value_fails_naming_both_values() {
        let p = checkout_page();
        let r = check(
            &p,
            expect(
                by_role_name("textbox", "Total"),
                StateExpectation {
                    value: Some("£40".into()),
                    ..StateExpectation::default()
                },
            ),
        )
        .await
        .unwrap();
        assert_eq!(r.outcome, Outcome::Fail);
        assert!(
            r.detail.contains("£40") && r.detail.contains("£42"),
            "{}",
            r.detail
        );
    }

    #[tokio::test]
    async fn an_absent_node_passes_an_expectation_of_not_visible() {
        let p = checkout_page();
        let r = check(
            &p,
            expect(
                by_role_name("alert", "Card declined"),
                StateExpectation {
                    visible: Some(false),
                    ..StateExpectation::default()
                },
            ),
        )
        .await
        .unwrap();
        assert_eq!(r.outcome, Outcome::Pass, "{}", r.detail);
    }

    #[tokio::test]
    async fn an_absent_node_fails_any_other_expectation() {
        let p = checkout_page();
        let r = check(
            &p,
            expect(
                by_role_name("alert", "Card declined"),
                StateExpectation {
                    visible: Some(true),
                    ..StateExpectation::default()
                },
            ),
        )
        .await
        .unwrap();
        assert_eq!(r.outcome, Outcome::Fail);
        assert!(r.detail.contains("Card declined"), "{}", r.detail);
    }

    #[tokio::test]
    async fn an_ambiguous_locator_is_an_error_not_a_verdict() {
        let p = FakePage::new(page(vec![
            node("b1", "button", "Pay", (0.0, 0.0, 10.0, 10.0)),
            node("b2", "button", "Pay", (20.0, 0.0, 10.0, 10.0)),
        ]));
        let err = check(
            &p,
            expect(by_role_name("button", "Pay"), StateExpectation::default()),
        )
        .await
        .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::Ambiguous);
        assert_eq!(err.data.candidates.len(), 2);
    }

    /// The words of the failed check, or none if it passes.
    async fn state(role: &str, states: &[&str], expect: StateExpectation) -> Option<String> {
        let mut it = node("n", role, "It", (0.0, 0.0, 10.0, 10.0));
        it.states = states.iter().map(|s| (*s).to_owned()).collect();
        let p = FakePage::new(page(vec![it]));
        let params = self::expect(by_role_name(role, "It"), expect);
        let r = check(&p, params).await.unwrap();
        (r.outcome == Outcome::Fail).then_some(r.detail)
    }

    #[tokio::test]
    async fn a_box_is_ticked_or_not_or_neither() {
        let checked = |want| StateExpectation {
            checked: Some(want),
            ..StateExpectation::default()
        };
        assert_eq!(state("checkbox", &["checked"], checked(true)).await, None);
        assert_eq!(state("radio", &[], checked(false)).await, None);
        for (role, states, want, says) in [
            (
                "checkbox",
                &[][..],
                true,
                "expected checked, but it is not checked",
            ),
            (
                "switch",
                &["checked"],
                false,
                "expected not checked, but it is checked",
            ),
            ("checkbox", &["mixed"], true, "partly checked"),
            ("checkbox", &["mixed"], false, "partly checked"),
            ("heading", &[], false, "a heading is never checked"),
        ] {
            let found = state(role, states, checked(want)).await.expect(says);
            assert!(found.contains(says), "{says} in {found}");
        }
    }

    #[tokio::test]
    async fn an_element_is_selected_or_current_or_not() {
        let selected = |want| StateExpectation {
            selected: Some(want),
            ..StateExpectation::default()
        };
        assert_eq!(state("tab", &["selected"], selected(true)).await, None);
        assert_eq!(state("option", &[], selected(false)).await, None);
        let found = state("tab", &[], selected(true)).await.unwrap();
        assert!(found.contains("but it is not selected"), "{found}");
        let found = state("checkbox", &[], selected(false)).await.unwrap();
        assert!(found.contains("a checkbox is never selected"), "{found}");

        let current = |want| StateExpectation {
            current: Some(want),
            ..StateExpectation::default()
        };
        assert_eq!(state("link", &["current"], current(true)).await, None);
        assert_eq!(state("link", &[], current(false)).await, None);
        let found = state("link", &["current"], current(false)).await.unwrap();
        assert!(
            found.contains("expected not current, but it is current"),
            "{found}"
        );
    }

    #[tokio::test]
    async fn attributes_of_a_page_that_took_this_ones_place_say_nothing() {
        let wanted = || StateExpectation {
            attributes: Some([("download".to_owned(), AttributeExpectation::There(true))].into()),
            ..StateExpectation::default()
        };
        let p = checkout_page();
        let r = check(&p, expect(by_role_name("button", "Pay"), wanted())).await;
        assert_eq!(r.unwrap().outcome, Outcome::Pass);
        p.state.lock().unwrap().on_attributes =
            Some(Box::new(|page| page.document = Some("the next".into())));
        let r = check(&p, expect(by_role_name("button", "Pay"), wanted())).await;
        assert_eq!(r.unwrap_err().data.kind, ErrorKind::ToolError);
    }

    /// A basket of three, one of them hidden, and one with no area.
    async fn counted(contains: Option<&str>, count: u64) -> AssertResult {
        let item =
            |id: &str, name: &str, width| node(id, "listitem", name, (0.0, 0.0, width, 10.0));
        let mut hidden = item("i3", "Oak lamp", 10.0);
        hidden.states = vec!["hidden".into()];
        let p = FakePage::new(page(vec![
            item("i1", "Oak board", 10.0),
            item("i2", "Ash board", 10.0),
            hidden,
            item("i4", "Oak chair", 0.0),
        ]));
        let locator = Locator {
            role: Some("listitem".into()),
            contains: contains.map(str::to_owned),
            ..Locator::default()
        };
        let count = StateExpectation {
            count: Some(count),
            ..StateExpectation::default()
        };
        check(&p, expect(locator, count)).await.unwrap()
    }

    #[tokio::test]
    async fn a_count_is_of_what_a_person_can_see() {
        for (contains, count) in [
            (None, 2),
            (Some("board"), 2),
            (Some("Oak"), 1),
            (Some("Elm"), 0),
        ] {
            let r = counted(contains, count).await;
            assert_eq!(r.outcome, Outcome::Pass, "{contains:?}: {}", r.detail);
        }
    }

    #[tokio::test]
    async fn a_wrong_count_says_what_was_found() {
        let r = counted(None, 3).await;
        assert_eq!(r.outcome, Outcome::Fail);
        for part in [
            "expected 3",
            "found 2",
            "Oak board",
            "Ash board",
            "2 more hidden",
        ] {
            assert!(r.detail.contains(part), "{part} in {}", r.detail);
        }
        assert!(!r.detail.contains("lamp"), "{}", r.detail);
    }

    #[tokio::test]
    async fn a_count_goes_alone_and_needs_a_locator() {
        let p = checkout_page();
        let mut params = expect(
            by_role_name("button", "Pay"),
            StateExpectation {
                count: Some(1),
                visible: Some(true),
                ..StateExpectation::default()
            },
        );
        let err = check(&p, params.clone()).await.unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::InvalidParams);
        params.expect.visible = None;
        params.locator = None;
        let err = check(&p, params).await.unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::InvalidParams);
    }

    fn history(
        predicate: HistoryPredicate,
        subject: EventMatcher,
        other: Option<EventMatcher>,
    ) -> AssertHistoryParams {
        AssertHistoryParams {
            session: "s1".into(),
            predicate,
            subject,
            other,
        }
    }

    fn on(stream: Stream) -> EventMatcher {
        EventMatcher {
            stream,
            locator: None,
            method: None,
            url: None,
            process: None,
            kind: None,
            phase: None,
            path: None,
            job: None,
            database: None,
        }
    }

    fn checkout_run() -> FakeTimeline {
        FakeTimeline::with(vec![
            (
                Stream::Action,
                json!({"intent": "tap", "locator": {"role": "button", "name": "Pay"},
                       "node": "b1", "role": "button", "name": "Pay"}),
            ),
            (
                Stream::Network,
                json!({"method": "POST", "url": "/api/pay", "status": 200}),
            ),
            (
                Stream::Tree,
                json!({"diff": {"from_version": 1, "to_version": 2, "ops": [
                    {"op": "add", "parent": "root", "index": 0, "node":
                        {"id": "a1", "role": "alert", "name": "Paid", "states": [], "actions": [],
                         "bounds": {"x": 0, "y": 0, "width": 10, "height": 10}, "children": []}}
                ]}}),
            ),
        ])
    }

    #[test]
    fn once_passes_for_a_single_matching_action() {
        let mut tap = on(Stream::Action);
        tap.locator = Some(by_role_name("button", "Pay"));
        let r = assert_history(
            &checkout_run(),
            "r1",
            &history(HistoryPredicate::Once, tap, None),
        )
        .unwrap();
        assert_eq!(r.outcome, Outcome::Pass, "{}", r.detail);
        assert_eq!(r.events, Some(vec![0]));
    }

    #[test]
    fn never_fails_when_an_alert_appeared_and_cites_the_event() {
        let mut alert = on(Stream::Tree);
        alert.locator = Some(Locator {
            role: Some("alert".into()),
            ..Locator::default()
        });
        let r = assert_history(
            &checkout_run(),
            "r1",
            &history(HistoryPredicate::Never, alert, None),
        )
        .unwrap();
        assert_eq!(r.outcome, Outcome::Fail);
        assert_eq!(r.events, Some(vec![2]));
    }

    #[test]
    fn network_matchers_use_method_and_url() {
        let mut get = on(Stream::Network);
        get.method = Some("GET".into());
        get.url = Some("/api/pay".into());
        let r = assert_history(
            &checkout_run(),
            "r1",
            &history(HistoryPredicate::Never, get, None),
        )
        .unwrap();
        assert_eq!(r.outcome, Outcome::Pass, "{}", r.detail);

        let mut post = on(Stream::Network);
        post.method = Some("POST".into());
        let r = assert_history(
            &checkout_run(),
            "r1",
            &history(HistoryPredicate::Once, post, None),
        )
        .unwrap();
        assert_eq!(r.outcome, Outcome::Pass, "{}", r.detail);
    }

    #[test]
    fn before_compares_the_first_of_each() {
        let r = assert_history(
            &checkout_run(),
            "r1",
            &history(
                HistoryPredicate::Before,
                on(Stream::Action),
                Some(on(Stream::Network)),
            ),
        )
        .unwrap();
        assert_eq!(r.outcome, Outcome::Pass, "{}", r.detail);

        let r = assert_history(
            &checkout_run(),
            "r1",
            &history(
                HistoryPredicate::Before,
                on(Stream::Network),
                Some(on(Stream::Action)),
            ),
        )
        .unwrap();
        assert_eq!(r.outcome, Outcome::Fail);
    }

    #[test]
    fn before_without_another_matcher_is_invalid_params() {
        let err = assert_history(
            &checkout_run(),
            "r1",
            &history(HistoryPredicate::Before, on(Stream::Action), None),
        )
        .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::InvalidParams);
    }

    fn tapped_by_handle_within_a_dialog() -> FakeTimeline {
        FakeTimeline::with(vec![(
            Stream::Action,
            json!({
                "intent": "tap",
                "locator": {"handle": "b1", "within": {"role": "dialog"}},
                "node": "b1", "role": "button", "name": "Pay"
            }),
        )])
    }

    #[test]
    fn actions_match_on_the_node_they_reached_not_how_it_was_found() {
        let run = tapped_by_handle_within_a_dialog();
        let mut by_name = on(Stream::Action);
        by_name.locator = Some(by_role_name("button", "Pay"));
        let r =
            assert_history(&run, "r1", &history(HistoryPredicate::Once, by_name, None)).unwrap();
        assert_eq!(r.outcome, Outcome::Pass, "{}", r.detail);

        let mut by_handle = on(Stream::Action);
        by_handle.locator = Some(Locator {
            handle: Some("b1".into()),
            ..Locator::default()
        });
        let r = assert_history(
            &checkout_run_with_node_names(),
            "r1",
            &history(HistoryPredicate::Once, by_handle, None),
        )
        .unwrap();
        assert_eq!(r.outcome, Outcome::Pass, "{}", r.detail);
    }

    #[test]
    fn the_locator_used_is_not_mistaken_for_a_node_tapped() {
        let mut dialog = on(Stream::Action);
        dialog.locator = Some(Locator {
            role: Some("dialog".into()),
            ..Locator::default()
        });
        let r = assert_history(
            &tapped_by_handle_within_a_dialog(),
            "r1",
            &history(HistoryPredicate::Never, dialog, None),
        )
        .unwrap();
        assert_eq!(r.outcome, Outcome::Pass, "{}", r.detail);
    }

    /// Button "a" tapped in the Runs list of the Live view.
    fn tapped_in_runs() -> FakeTimeline {
        FakeTimeline::with(vec![(
            Stream::Action,
            json!({
                "intent": "tap",
                "locator": {"role": "button", "name": "a"},
                "node": "b1", "role": "button", "name": "a",
                "ancestors": [
                    {"node": "l1", "role": "list", "name": "Runs"},
                    {"node": "m1", "role": "main", "name": "Live view"},
                    {"node": "root", "role": "document", "name": ""}
                ]
            }),
        )])
    }

    fn within(inner: Locator, outer: Locator) -> Locator {
        Locator {
            within: Some(Box::new(outer)),
            ..inner
        }
    }

    fn tapped(locator: Locator, predicate: HistoryPredicate) -> Outcome {
        let mut m = on(Stream::Action);
        m.locator = Some(locator);
        assert_history(&tapped_in_runs(), "r1", &history(predicate, m, None))
            .unwrap()
            .outcome
    }

    #[test]
    fn a_within_locator_matches_an_action_inside_that_ancestor() {
        let runs = by_role_name("list", "Runs");
        let in_runs = within(by_role_name("button", "a"), runs.clone());
        assert_eq!(tapped(in_runs, HistoryPredicate::Once), Outcome::Pass);

        // Nested withins match ancestors further out, in order.
        let main = by_role_name("main", "Live view");
        let nested = within(by_role_name("button", "a"), within(runs, main));
        assert_eq!(tapped(nested, HistoryPredicate::Once), Outcome::Pass);
    }

    #[test]
    fn a_within_locator_does_not_match_outside_that_ancestor() {
        let events = by_role_name("table", "Events");
        let in_events = within(by_role_name("button", "a"), events);
        assert_eq!(tapped(in_events, HistoryPredicate::Never), Outcome::Pass);

        // Order matters: the main is around the list, not inside it.
        let upside_down = within(
            by_role_name("button", "a"),
            within(
                by_role_name("main", "Live view"),
                by_role_name("list", "Runs"),
            ),
        );
        assert_eq!(tapped(upside_down, HistoryPredicate::Never), Outcome::Pass);
    }

    #[test]
    fn a_part_of_a_name_matches_an_action_and_what_is_around_it() {
        let part = |role: &str, contains: &str| Locator {
            role: Some(role.into()),
            contains: Some(contains.into()),
            ..Locator::default()
        };
        let in_runs = within(by_role_name("button", "a"), part("list", "un"));
        assert_eq!(tapped(in_runs, HistoryPredicate::Once), Outcome::Pass);
        let elsewhere = within(part("button", "a"), part("list", "Events"));
        assert_eq!(tapped(elsewhere, HistoryPredicate::Never), Outcome::Pass);
        let other = part("button", "b");
        assert_eq!(tapped(other, HistoryPredicate::Never), Outcome::Pass);
    }

    #[test]
    fn a_history_locator_that_makes_no_sense_is_refused() {
        // Its never would pass whatever happened.
        let mut m = on(Stream::Action);
        m.locator = Some(Locator {
            contains: Some("Pay".into()),
            ..by_role_name("button", "Pay")
        });
        let never = history(HistoryPredicate::Never, m, None);
        let err = assert_history(&tapped_in_runs(), "r1", &never).unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::InvalidParams);
    }

    #[test]
    fn an_actions_ancestors_are_not_mistaken_for_nodes_tapped() {
        let runs = by_role_name("list", "Runs");
        assert_eq!(tapped(runs, HistoryPredicate::Never), Outcome::Pass);
    }

    #[test]
    fn within_on_anything_but_actions_is_invalid_params() {
        // A diff names an added node's parent only by id, so what is around
        // it cannot be told from the event alone.
        let mut m = on(Stream::Tree);
        m.locator = Some(within(
            by_role_name("alert", "Declined"),
            by_role_name("dialog", "Payment"),
        ));
        let err = assert_history(
            &tapped_in_runs(),
            "r1",
            &history(HistoryPredicate::Never, m, None),
        )
        .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::InvalidParams);
        assert!(err.message.contains("within"), "{}", err.message);
    }

    #[test]
    fn names_compare_with_whitespace_collapsed_as_the_resolver_does() {
        let runs = by_role_name("list", "  Runs ");
        let in_runs = within(by_role_name("button", "a\n"), runs);
        assert_eq!(tapped(in_runs, HistoryPredicate::Once), Outcome::Pass);
    }

    /// The cart asks pricing twice and queues an email, and pricing reads
    /// its database once.
    fn services_run() -> FakeTimeline {
        let cart = "service:cart";
        let pricing = "service:pricing";
        let service = |process: &str, body| (Stream::Service, process.to_owned(), body);
        let quote = |phase: &str, path: &str| {
            let mut body =
                json!({"kind": "request", "phase": phase, "method": "POST", "path": path});
            if phase == "answered" {
                body["status"] = json!(200);
            }
            service(pricing, body)
        };
        let events = vec![
            service(
                cart,
                json!({"kind": "request", "phase": "received", "method": "POST", "path": "/orders"}),
            ),
            quote("received", "/quote?cart=1"),
            service(
                pricing,
                json!({"kind": "query", "database": "pricing", "statement": "SELECT 1", "rows": 1}),
            ),
            quote("answered", "/quote?cart=1"),
            quote("received", "/tiers"),
            service(
                cart,
                json!({"kind": "job", "phase": "queued", "queue": "jobs", "job": "order-email",
                       "id": "1"}),
            ),
        ];
        let timeline = FakeTimeline::with(
            events
                .iter()
                .map(|(stream, _, body)| (*stream, body.clone()))
                .collect(),
        );
        for (event, (_, process, _)) in timeline.events.lock().unwrap().iter_mut().zip(events) {
            event.origin = Some(Origin::process(process));
        }
        timeline
    }

    fn service() -> EventMatcher {
        on(Stream::Service)
    }

    fn seen(subject: EventMatcher) -> Vec<u64> {
        let params = history(HistoryPredicate::Once, subject, None);
        assert_history(&services_run(), "r1", &params)
            .unwrap()
            .events
            .unwrap()
    }

    #[test]
    fn a_service_request_matches_on_its_process_phase_method_and_path() {
        let quote = EventMatcher {
            process: Some("service:pricing".into()),
            kind: Some(ServiceEventKind::Request),
            phase: Some(ServiceEventPhase::Received),
            path: Some("/quote*".into()),
            ..service()
        };
        assert_eq!(seen(quote), [1]);
        let to_pricing = EventMatcher {
            process: Some("service:pricing".into()),
            phase: Some(ServiceEventPhase::Received),
            ..service()
        };
        assert_eq!(seen(to_pricing.clone()), [1, 4]);
        let whole_path = EventMatcher {
            path: Some("/quote".into()),
            ..service()
        };
        assert!(seen(whole_path).is_empty(), "a path without * is the whole");
        let get = EventMatcher {
            method: Some("GET".into()),
            ..to_pricing
        };
        assert!(seen(get).is_empty());
    }

    #[test]
    fn a_job_matches_on_its_kind_and_a_query_on_its_database() {
        let email = EventMatcher {
            job: Some("order-email".into()),
            phase: Some(ServiceEventPhase::Queued),
            ..service()
        };
        assert_eq!(seen(email), [5]);
        let query = EventMatcher {
            database: Some("pricing".into()),
            ..service()
        };
        assert_eq!(seen(query), [2]);
        let queries = EventMatcher {
            kind: Some(ServiceEventKind::Query),
            ..service()
        };
        assert_eq!(seen(queries), [2]);
        let other = EventMatcher {
            database: Some("cart".into()),
            ..service()
        };
        assert!(seen(other).is_empty());
    }

    /// `never` would pass for a matcher that nothing can match.
    #[test]
    fn a_process_the_run_did_not_record_is_not_implemented_never_a_verdict() {
        // Written by a stream that does not say which process it is from.
        let run = checkout_run();
        let from = |process: &str, method: &str| EventMatcher {
            process: Some(process.into()),
            method: Some(method.into()),
            ..on(Stream::Network)
        };
        for predicate in [HistoryPredicate::Never, HistoryPredicate::Once] {
            let params = history(predicate, from("browser", "POST"), None);
            let error = assert_history(&run, "r1", &params).unwrap_err();
            assert_eq!(error.data.kind, ErrorKind::NotImplemented);
        }
        // No event agrees with the rest, so whose they are does not matter.
        let params = history(HistoryPredicate::Never, from("browser", "PATCH"), None);
        let result = assert_history(&run, "r1", &params).unwrap();
        assert_eq!(result.outcome, Outcome::Pass);
    }

    #[test]
    fn a_field_or_process_its_stream_never_has_is_invalid_params() {
        let run = services_run();
        let bad = [
            EventMatcher {
                process: Some("browser".into()),
                ..service()
            },
            EventMatcher {
                url: Some("http://pricing/quote".into()),
                ..on(Stream::Log)
            },
            EventMatcher {
                method: Some("GET".into()),
                ..on(Stream::Tree)
            },
        ];
        for matcher in bad {
            let params = history(HistoryPredicate::Never, matcher.clone(), None);
            let error = assert_history(&run, "r1", &params).unwrap_err();
            assert_eq!(error.data.kind, ErrorKind::InvalidParams, "{matcher:?}");
        }
        let runner = EventMatcher {
            process: Some("test".into()),
            ..service()
        };
        let params = history(HistoryPredicate::Never, runner, None);
        let result = assert_history(&run, "r1", &params).unwrap();
        assert_eq!(result.outcome, Outcome::Pass);
    }

    #[test]
    fn a_matcher_nothing_can_match_is_invalid_params() {
        let kind = |kind, m| EventMatcher {
            kind: Some(kind),
            ..m
        };
        let phase = |phase, m| EventMatcher {
            phase: Some(phase),
            ..m
        };
        let path = EventMatcher {
            path: Some("/quote".into()),
            ..service()
        };
        let locator = EventMatcher {
            locator: Some(by_role_name("button", "Pay")),
            ..service()
        };
        let url = EventMatcher {
            url: Some("/api/pay".into()),
            ..service()
        };
        for (matcher, names) in [
            (on(Stream::Span), "span"),
            (kind(ServiceEventKind::Request, on(Stream::Network)), "kind"),
            (phase(ServiceEventPhase::Queued, on(Stream::Log)), "phase"),
            (kind(ServiceEventKind::Query, path.clone()), "path"),
            (phase(ServiceEventPhase::Finished, path), "path"),
            (
                phase(
                    ServiceEventPhase::Received,
                    kind(ServiceEventKind::Query, service()),
                ),
                "phase",
            ),
            (locator, "locator"),
            (url, "url"),
        ] {
            let error = assert_history(
                &services_run(),
                "r1",
                &history(HistoryPredicate::Never, matcher.clone(), None),
            )
            .unwrap_err();
            assert_eq!(error.data.kind, ErrorKind::InvalidParams, "{matcher:?}");
            assert!(error.message.contains(names), "{}", error.message);
            let as_other = history(HistoryPredicate::Before, service(), Some(matcher));
            assert!(assert_history(&services_run(), "r1", &as_other).is_err());
        }
    }

    /// One step of the request `id`, at its `hop`th redirect.
    fn step(id: &str, hop: u64, phase: &str, method: &str) -> (Stream, Value) {
        let mut body = json!({"phase": phase, "request": id, "method": method, "url": "/api/pay"});
        if hop > 0 {
            body["redirect_count"] = hop.into();
        }
        (Stream::Network, body)
    }

    fn pay(predicate: HistoryPredicate, run: Vec<(Stream, Value)>) -> AssertResult {
        let mut post = on(Stream::Network);
        post.method = Some("POST".into());
        post.url = Some("/api/pay".into());
        let other = (predicate == HistoryPredicate::Before).then(|| on(Stream::Log));
        let params = history(predicate, post, other);
        assert_history(&FakeTimeline::with(run), "r1", &params).unwrap()
    }

    #[test]
    fn a_network_request_counts_once_at_its_first_step() {
        for last in ["response", "error", "refused"] {
            let run = vec![step("1", 0, "request", "POST"), step("1", 0, last, "POST")];
            let r = pay(HistoryPredicate::Once, run);
            assert_eq!(r.outcome, Outcome::Pass, "{last}: {}", r.detail);
            assert_eq!(r.events, Some(vec![0]), "{last}");
        }
        // One the gate refused may have no other step.
        let r = pay(
            HistoryPredicate::Once,
            vec![step("1", 0, "refused", "POST")],
        );
        assert_eq!(r.outcome, Outcome::Pass, "{}", r.detail);
        let r = pay(
            HistoryPredicate::Never,
            vec![step("1", 0, "refused", "POST")],
        );
        assert_eq!(r.outcome, Outcome::Fail, "{}", r.detail);
    }

    #[test]
    fn requests_and_the_hops_of_a_redirect_count_apart() {
        // Side by side, so the steps of one are among those of the other.
        let two = vec![
            step("1", 0, "request", "POST"),
            step("2", 0, "request", "POST"),
            step("1", 0, "response", "POST"),
            step("2", 0, "response", "POST"),
        ];
        let r = pay(HistoryPredicate::Once, two);
        assert_eq!(r.outcome, Outcome::Fail, "{}", r.detail);
        assert_eq!(r.events, Some(vec![0, 1]));

        let redirected = vec![
            step("1", 0, "request", "POST"),
            step("1", 0, "response", "POST"),
            step("1", 1, "request", "POST"),
            step("1", 1, "response", "POST"),
        ];
        let r = pay(HistoryPredicate::Once, redirected);
        assert_eq!(r.outcome, Outcome::Fail, "{}", r.detail);
        assert_eq!(r.events, Some(vec![0, 2]));
    }

    #[test]
    fn before_compares_a_request_by_its_first_step() {
        let log = || (Stream::Log, json!({"text": "paid"}));
        let r = pay(
            HistoryPredicate::Before,
            vec![
                step("1", 0, "request", "POST"),
                log(),
                step("1", 0, "response", "POST"),
            ],
        );
        assert_eq!(r.outcome, Outcome::Pass, "{}", r.detail);
        assert_eq!(r.events, Some(vec![0, 1]));
    }

    fn checkout_run_with_node_names() -> FakeTimeline {
        FakeTimeline::with(vec![(
            Stream::Action,
            json!({"intent": "tap", "locator": {"role": "button", "name": "Pay"},
                   "node": "b1", "role": "button", "name": "Pay"}),
        )])
    }
}
