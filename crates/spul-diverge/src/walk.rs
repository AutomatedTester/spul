//! Walking two runs' units side by side, up to the first that differ, with
//! what came late to a request brought to where the other run has it
//! (`spec/diverge.md`, "What is compared").

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use serde_json::json;
use spul_protocol::{
    protocol::DivergenceKind,
    timeline::{Event, Stream},
};

use crate::{causes, own_work, Key, Unit};

/// One run's events that take part, with what each compares by.
pub(crate) struct Side<'a> {
    pub events: &'a [&'a Event],
    pub keys: &'a [Key],
    pub texts: &'a [String],
    pub units: Vec<Unit>,
}

/// What numbers stand for in both runs, so that events compare by them.
#[derive(Default)]
struct Names<'a> {
    texts: HashMap<&'a str, usize>,
    /// A cause, by its place among its run's, and a text.
    of_cause: HashMap<(usize, usize), usize>,
}

pub(crate) struct Walk<'a> {
    events: &'a [&'a Event],
    keys: &'a [Key],
    /// The number of each event's text.
    text: Vec<usize>,
    /// The number of each event's cause and text.
    name: Vec<usize>,
    /// Each event's cause, by its place among the run's; 0 is none.
    cause: Vec<usize>,
    /// The units matched so far.
    done: Vec<Unit>,
    units: Vec<Unit>,
    /// The unit the walk is at.
    at: usize,
    /// The unit each event is in, when it is in one that is left.
    unit_of: Vec<Option<usize>>,
    /// The events of each name, in `seq` order, but for those the walk has
    /// dropped as passed.
    named: HashMap<usize, VecDeque<usize>>,
    /// How many events of each name stand after the unit the walk is at.
    ahead: HashMap<usize, usize>,
    /// The first unit that each event could have come in, had nothing been
    /// late: that of the request it answers, or for what a service did, of
    /// the oldest request of its cause that still had no answer when its own
    /// unit began. `None` when nothing was waiting for it.
    since: Vec<Option<usize>>,
}

/// The id of the request that a network event is of.
fn request_id(e: &Event) -> Option<&str> {
    e.body.get("request")?.as_str()
}

fn asks(e: &Event) -> bool {
    e.body.get("phase") == Some(&json!("request"))
}

/// For a request that a service was asked: which one, and whether this is its
/// start.
fn part_of_request(e: &Event) -> Option<(String, bool)> {
    let field = |name: &str| e.body.get(name).and_then(|v| v.as_str());
    if e.stream != Stream::Service || field("kind") != Some("request") {
        return None;
    }
    let what = [causes::service(e), field("method"), field("path")];
    let what = what.map(Option::unwrap_or_default).join(" ");
    Some((what, field("phase") == Some("received")))
}

/// Whether when this happened is the machine's doing: the answer to a
/// page's request, the next step of a redirect, or what a service did for an
/// action.
pub(crate) fn floats(e: &Event) -> bool {
    let redirected = || e.body.get("redirect_count").and_then(|n| n.as_u64()) > Some(0);
    match e.stream {
        Stream::Service => !own_work(e),
        Stream::Network if causes::service(e).is_some() => !own_work(e),
        Stream::Network => request_id(e).is_some() && (!asks(e) || redirected()),
        _ => false,
    }
}

impl<'a> Walk<'a> {
    fn new(side: Side<'a>, names: &mut Names<'a>) -> Walk<'a> {
        let mut causes: HashMap<&str, usize> = HashMap::new();
        let mut walk = Walk {
            events: side.events,
            keys: side.keys,
            text: vec![],
            name: vec![],
            cause: vec![],
            done: vec![],
            units: side.units,
            at: 0,
            unit_of: vec![None; side.events.len()],
            named: HashMap::new(),
            ahead: HashMap::new(),
            since: vec![None; side.events.len()],
        };
        for (i, (e, text)) in side.events.iter().zip(side.texts).enumerate() {
            let next = causes.len() + 1;
            let cause = e.cause.as_deref();
            let cause = cause.map_or(0, |c| *causes.entry(c).or_insert(next));
            let next = names.texts.len();
            let text = *names.texts.entry(text).or_insert(next);
            let next = names.of_cause.len();
            let name = *names.of_cause.entry((cause, text)).or_insert(next);
            walk.cause.push(cause);
            walk.text.push(text);
            walk.name.push(name);
            walk.named.entry(name).or_default().push_back(i);
        }
        for (n, unit) in walk.units.iter().enumerate() {
            for &i in unit {
                walk.unit_of[i] = Some(n);
                *walk.ahead.entry(walk.name[i]).or_default() += 1;
            }
        }
        walk.look_for_late();
        walk.arrive();
        walk
    }

    /// Fills in `since`.
    fn look_for_late(&mut self) {
        // The unit each request was made in, and by cause those without an
        // answer.
        let mut asked: HashMap<&str, usize> = HashMap::new();
        let mut open: HashMap<usize, BTreeSet<(usize, &str)>> = HashMap::new();
        // The unit in which a service was last asked for each thing.
        let mut received: HashMap<(usize, String), usize> = HashMap::new();
        for (n, unit) in self.units.iter().enumerate() {
            for &i in unit {
                let e = self.events[i];
                if !floats(e) {
                    continue;
                }
                self.since[i] = match causes::service(e) {
                    Some(_) => {
                        let open = open.get(&self.cause[i]);
                        let open = open.and_then(|open| open.first()).map(|(n, _)| *n);
                        // That it answered can come after the answer itself.
                        let part = part_of_request(e).map(|(what, starts)| {
                            let what = (self.cause[i], what);
                            if starts {
                                // This can itself be late.
                                received.insert(what, open.unwrap_or(n));
                                n
                            } else {
                                received.remove(&what).unwrap_or(n)
                            }
                        });
                        let part = part.filter(|&asked| asked < n);
                        open.into_iter().chain(part).min()
                    }
                    None => request_id(e).and_then(|id| asked.get(id)).copied(),
                };
            }
            for &i in unit {
                let e = self.events[i];
                let Some(id) = request_id(e).filter(|_| e.stream == Stream::Network) else {
                    continue;
                };
                // A redirect is still the request that was made first.
                let since = *asked.entry(id).or_insert(n);
                let open = open.entry(self.cause[i]).or_default();
                if asks(e) {
                    open.insert((since, id));
                } else {
                    open.remove(&(since, id));
                }
            }
        }
    }

    /// The unit the walk is at, with nothing in it at the end.
    fn unit(&self) -> &[usize] {
        self.units.get(self.at).map_or(&[], Vec::as_slice)
    }

    /// Goes past units that have nothing left, to the next one.
    fn arrive(&mut self) {
        while self.units.get(self.at).is_some_and(Vec::is_empty) {
            self.at += 1;
        }
        for i in self.unit().to_vec() {
            self.no_longer_ahead(i);
        }
    }

    fn no_longer_ahead(&mut self, i: usize) {
        if let Some(n) = self.ahead.get_mut(&self.name[i]) {
            *n -= 1;
        }
    }

    /// Puts `unit`, which matches the other run's, behind the walk.
    fn pass(&mut self, unit: Unit) {
        for &i in &unit {
            self.unit_of[i] = None;
        }
        self.done.push(unit);
    }

    /// Passes the unit the walk is at, and goes to the next.
    fn step(&mut self) {
        let unit = std::mem::take(&mut self.units[self.at]);
        self.pass(unit);
        self.arrive();
    }

    /// The cause of the unit the walk is at, when it is a group of what an
    /// action's requests did.
    fn group(&self) -> Option<usize> {
        let &i = self.unit().first()?;
        let e = self.events[i];
        let concurrent = matches!(e.stream, Stream::Network | Stream::Service);
        (concurrent && !own_work(e)).then(|| self.cause[i])
    }

    /// Whether event `i` is still to come and could have come in the unit the
    /// walk is at or, with `apart`, before it.
    fn late(&self, i: usize, apart: bool) -> bool {
        let (Some(n), Some(since)) = (self.unit_of[i], self.since[i]) else {
            return false;
        };
        if apart {
            since < self.at
        } else {
            since <= self.at && n > self.at
        }
    }

    /// How many more events of a name this run has ahead than `other`. With
    /// `apart`, what is in the unit this walk is at counts as ahead.
    fn surplus(&self, other: &Walk, name: usize, apart: bool) -> usize {
        let ahead = |w: &Walk| w.ahead.get(&name).copied().unwrap_or(0);
        let unit = if apart { self.unit() } else { &[] };
        let here = unit.iter().filter(|&&i| self.name[i] == name).count();
        (ahead(self) + here).saturating_sub(ahead(other))
    }

    /// What this run has late that equals `wanted`, events of the other
    /// run that have no match where this run is: only what the other run
    /// does not have ahead as well, since that has its match there. With
    /// `apart`, what is in the unit the walk is at counts as late too.
    fn late_equal(&mut self, other: &Walk, wanted: &[usize], apart: bool) -> Vec<usize> {
        let mut found = vec![];
        let mut names: BTreeMap<usize, usize> = BTreeMap::new();
        for &j in wanted {
            *names.entry(other.name[j]).or_default() += 1;
        }
        let mut lists: Vec<(usize, VecDeque<usize>)> = names
            .keys()
            .filter_map(|&name| Some((name, self.named.remove(&name)?)))
            .collect();
        for (name, list) in &mut lists {
            while list.front().is_some_and(|&i| self.unit_of[i].is_none()) {
                list.pop_front();
            }
            let room = self.surplus(other, *name, apart);
            let late = list.iter().filter(|&&i| self.late(i, apart));
            found.extend(late.take(names[name].min(room)).copied());
        }
        self.named.extend(lists);
        found.sort_unstable();
        found
    }

    /// Takes events out of the units they are in.
    fn take(&mut self, moved: &[usize]) {
        let from: HashSet<usize> = moved.iter().filter_map(|&i| self.unit_of[i]).collect();
        for &i in moved {
            if self.unit_of[i] != Some(self.at) {
                self.no_longer_ahead(i);
            }
            self.unit_of[i] = None;
        }
        for n in from {
            let unit_of = &self.unit_of;
            self.units[n].retain(|&i| unit_of[i].is_some());
        }
    }

    /// Brings events into the unit the walk is at.
    fn bring(&mut self, moved: &[usize]) {
        self.take(moved);
        for &i in moved {
            self.unit_of[i] = Some(self.at);
        }
        self.units[self.at].extend(moved);
        self.units[self.at].sort_unstable();
    }

    /// How many units have matched.
    pub fn matched(&self) -> usize {
        self.done.len()
    }

    /// The units, those that matched first.
    pub fn units(&self) -> Vec<Unit> {
        let left = self.units.iter().filter(|u| !u.is_empty());
        self.done.iter().chain(left).cloned().collect()
    }
}

/// The events without a match in the units the two walks are at. What can be
/// late matches an equal of another cause only when the other run has none
/// of its own cause to come.
fn alone(a: &Walk, b: &Walk) -> (Unit, Unit) {
    let mut left: Unit = a.unit().to_vec();
    let mut right: Unit = b.unit().to_vec();
    for by_cause in [true, false] {
        let of = |w: &Walk, i: usize| if by_cause { w.name[i] } else { w.text[i] };
        let to_come = |w: &Walk, name: usize| w.ahead.get(&name).is_some_and(|n| *n > 0);
        let may = |w: &Walk, i: usize, other: &Walk| {
            by_cause || !floats(w.events[i]) || !to_come(other, w.name[i])
        };
        let mut free: HashMap<usize, VecDeque<usize>> = HashMap::new();
        let mut rest: Unit = vec![];
        for &j in &right {
            if may(b, j, a) {
                free.entry(of(b, j)).or_default().push_back(j);
            } else {
                rest.push(j);
            }
        }
        left.retain(|&i| {
            let pair = free.get_mut(&of(a, i)).filter(|_| may(a, i, b));
            pair.and_then(VecDeque::pop_front).is_none()
        });
        rest.extend(free.into_values().flatten());
        rest.sort_unstable();
        right = rest;
        if left.is_empty() && right.is_empty() {
            break;
        }
    }
    (left, right)
}

/// Whether `a` is at a group with nothing but what floats, and `b` has all
/// of it late: it is then passed in both, wherever `b` is.
fn pass_late(a: &mut Walk, b: &mut Walk) -> bool {
    let unit = a.unit().to_vec();
    if a.group().is_none() || !unit.iter().all(|&i| floats(a.events[i])) {
        return false;
    }
    let late = b.late_equal(a, &unit, true);
    if late.len() < unit.len() {
        return false;
    }
    let at = b.at;
    b.take(&late);
    b.pass(late);
    if b.units.get(at).is_some_and(Vec::is_empty) {
        b.arrive();
    }
    a.step();
    true
}

/// Whether the groups the two walks are at match once each has what came
/// late to it. A request that only one of them has is a difference, and then
/// nothing is brought.
fn bring_late(a: &mut Walk, b: &mut Walk) -> bool {
    if a.group().is_none() || a.group() != b.group() {
        return false;
    }
    let (left, right) = alone(a, b);
    let floating = |w: &Walk, at: &[usize]| at.iter().all(|&i| floats(w.events[i]));
    if !floating(a, &left) || !floating(b, &right) {
        return false;
    }
    let (for_a, for_b) = (
        a.late_equal(b, &right, false),
        b.late_equal(a, &left, false),
    );
    if for_a.len() < right.len() || for_b.len() < left.len() {
        return false;
    }
    a.bring(&for_a);
    b.bring(&for_b);
    true
}

/// Walks both runs to the first units that differ. With `group`, on a
/// virtual clock, whether an answer comes in the moment that asked for it or
/// in a later one does not count.
pub(crate) fn walk<'a>(a: Side<'a>, b: Side<'a>, group: bool) -> (Walk<'a>, Walk<'a>) {
    let mut names = Names::default();
    let (mut a, mut b) = (Walk::new(a, &mut names), Walk::new(b, &mut names));
    while !a.unit().is_empty() && !b.unit().is_empty() {
        let same = {
            let (left, right) = alone(&a, &b);
            left.is_empty() && right.is_empty()
        };
        if same || (group && bring_late(&mut a, &mut b)) {
            a.step();
            b.step();
        } else if !(group && (pass_late(&mut a, &mut b) || pass_late(&mut b, &mut a))) {
            break;
        }
    }
    (a, b)
}

/// At two groups that differ, brings to each what came late to it and has
/// its match there, and then what is about the same thing as what has none.
/// Answers the events of each without a match.
pub(crate) fn gather(a: &mut Walk, b: &mut Walk, group: bool) -> (Unit, Unit) {
    if !group || a.group().is_none() || a.group() != b.group() {
        return alone(a, b);
    }
    let (left, right) = alone(a, b);
    let float =
        |w: &Walk, at: Unit| -> Unit { at.into_iter().filter(|&i| floats(w.events[i])).collect() };
    let (left, right) = (float(a, left), float(b, right));
    let (for_a, for_b) = (
        a.late_equal(b, &right, false),
        b.late_equal(a, &left, false),
    );
    a.bring(&for_a);
    b.bring(&for_b);

    let (left, right) = alone(a, b);
    let (for_a, for_b) = (
        late_about(a, b, &right, false),
        late_about(b, a, &left, false),
    );
    a.bring(&for_a);
    b.bring(&for_b);
    alone(a, b)
}

/// What `mine` has late that is about the same thing as `wanted`, events of
/// one cause that `other` has without a match.
fn late_about(mine: &Walk, other: &Walk, wanted: &[usize], apart: bool) -> Unit {
    let Some(&first) = wanted.first() else {
        return vec![];
    };
    let cause = other.cause[first];
    let mut room: HashMap<usize, usize> = HashMap::new();
    let mut late: HashMap<String, VecDeque<usize>> = HashMap::new();
    for i in 0..mine.events.len() {
        if mine.cause[i] != cause || !floats(mine.events[i]) || !mine.late(i, apart) {
            continue;
        }
        let name = mine.name[i];
        let surplus = || mine.surplus(other, name, apart);
        let room = room.entry(name).or_insert_with(surplus);
        if *room > 0 {
            *room -= 1;
            let subject = causes::subject(&mine.keys[i], true);
            late.entry(subject).or_default().push_back(i);
        }
    }
    let wanted = wanted.iter().filter(|&&j| floats(other.events[j]));
    let subjects = wanted.map(|&j| causes::subject(&other.keys[j], true));
    subjects
        .filter_map(|subject| late.get_mut(&subject)?.pop_front())
        .collect()
}

/// What `mine` has late in place of the first of `only`, events that only
/// `other` has where it is: the same answer or query, with other content.
pub(crate) fn about(mine: &Walk, other: &Walk, only: &[usize], group: bool) -> Option<usize> {
    let first = &only[..1];
    if !group || other.group().is_none() {
        return None;
    }
    late_about(mine, other, first, true).first().copied()
}

/// The kind of a difference after which the runs do not line up: `changed`,
/// but for a run that is at nothing but what can be late, when the other
/// is not at a group of the same cause. That run has something more.
pub(crate) fn apart(a: &Walk, b: &Walk, group: bool) -> DivergenceKind {
    let more = |w: &Walk| w.group().is_some() && w.unit().iter().all(|&i| floats(w.events[i]));
    if !group || (a.group() == b.group() && a.group().is_some()) {
        DivergenceKind::Changed
    } else if more(a) {
        DivergenceKind::Extra
    } else if more(b) {
        DivergenceKind::Missing
    } else {
        DivergenceKind::Changed
    }
}

/// The unit `a` is at, without what `b` has late: what is left is what only
/// `a` has there.
pub(crate) fn only(a: &Walk, b: &mut Walk, group: bool) -> Unit {
    let unit = a.unit().to_vec();
    if !group || a.group().is_none() {
        return unit;
    }
    let mut late: HashMap<usize, usize> = HashMap::new();
    for i in b.late_equal(a, &unit, true) {
        *late.entry(b.name[i]).or_default() += 1;
    }
    let left = unit
        .iter()
        .copied()
        .filter(|&i| match late.get_mut(&a.name[i]) {
            Some(n) if *n > 0 && floats(a.events[i]) => {
                *n -= 1;
                false
            }
            _ => true,
        });
    let left: Unit = left.collect();
    if left.is_empty() {
        unit
    } else {
        left
    }
}
