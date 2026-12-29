//! Following a difference's trace: which of its events differ between the
//! two runs, which of them the report starts from, and which are behind it
//! (`spec/diverge.md`, "Following the cause").

use std::collections::{BTreeSet, HashMap, VecDeque};

use serde_json::Value;
use spul_protocol::{
    protocol::DivergenceKind,
    timeline::{Event, Stream},
};

use crate::Key;

/// The most causes a reply lists.
pub(crate) const MAX_CAUSES: usize = 32;

/// The service an event happened in, when it happened in one.
pub(crate) fn service(e: &Event) -> Option<&str> {
    e.origin.as_ref()?.process.strip_prefix("service:")
}

pub(crate) fn trace(e: &Event) -> Option<&str> {
    e.origin.as_ref()?.trace_id.as_deref()
}

/// One run's events that take part, with what each compares by.
pub(crate) struct Compared<'a> {
    pub events: &'a [&'a Event],
    pub keys: &'a [Key],
    pub texts: &'a [String],
    /// Tree events that are not compared.
    pub skipped: &'a dyn Fn(&Event) -> bool,
}

impl<'a> Compared<'a> {
    /// The run's traces, in the order their first events come.
    fn traces(&self) -> Vec<&'a str> {
        let mut seen = BTreeSet::new();
        let ids = self.events.iter().filter_map(|e| trace(e));
        ids.filter(|id| seen.insert(*id)).collect()
    }

    /// The compared events of `trace`, as positions in `events`.
    fn of_trace(&self, id: Option<&str>) -> Vec<usize> {
        let Some(id) = id else { return vec![] };
        (0..self.events.len())
            .filter(|&i| trace(self.events[i]) == Some(id) && !(self.skipped)(self.events[i]))
            .collect()
    }
}

/// An event that differs, by its position in this run's events, the
/// baseline's, or both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Differing {
    pub run: Option<usize>,
    pub baseline: Option<usize>,
}

impl Differing {
    pub fn kind(self) -> DivergenceKind {
        match (self.run, self.baseline) {
            (Some(_), Some(_)) => DivergenceKind::Changed,
            (Some(_), None) => DivergenceKind::Extra,
            _ => DivergenceKind::Missing,
        }
    }
}

/// What an event is about: two events that differ but share it are one
/// change. `closely` tells apart what `!closely` only groups by kind.
pub(crate) fn subject(key: &Key, closely: bool) -> String {
    let (stream, process, body) = key;
    let field = |name: &str| body.get(name).and_then(Value::as_str).unwrap_or_default();
    let mut parts = vec![
        format!("{stream:?}"),
        process.clone().unwrap_or_default(),
        field("kind").to_string(),
    ];
    match stream {
        Stream::Network => {
            // A request pairs with a request, and its end with an end,
            // whether that was a response or a failure.
            parts.push((field("phase") == "request").to_string());
            if closely {
                parts.push(field("method").into());
                parts.push(field("url").into());
            }
        }
        Stream::Service => {
            let ended = matches!(field("phase"), "finished" | "failed");
            let phase = if ended { "ended" } else { field("phase") };
            parts.push(phase.into());
            if closely {
                for name in ["method", "path", "database", "statement", "queue", "job"] {
                    parts.push(field(name).into());
                }
            }
        }
        _ => {}
    }
    parts.join("\n")
}

/// The report's event and the ones behind it.
pub(crate) struct Followed {
    pub lead: Differing,
    /// Where a run that has no such event stands when the other has it: the
    /// `seq` of the nearest earlier event with a pair.
    pub place: Option<u64>,
    /// From the nearest cause to the deepest.
    pub causes: Vec<Differing>,
    /// How many causes past [`MAX_CAUSES`] were left out.
    pub left_out: usize,
}

/// What the walk found: the kind of its first difference, and the events
/// there without a match in each run.
pub(crate) struct Found<'a> {
    pub kind: DivergenceKind,
    pub run: &'a [usize],
    pub baseline: &'a [usize],
    /// Whether both runs are on a virtual clock, so events that share a
    /// time and a cause are concurrent.
    pub grouped: bool,
}

/// Pairs what is equal in `a` and `b`, in order, leaving alone what has a
/// pair in `pairs_a` or `pairs_b` already.
pub(crate) fn pair_equal(
    a: &[String],
    b: &[String],
    pairs_a: &mut [Option<usize>],
    pairs_b: &mut [Option<usize>],
) {
    let mut free: HashMap<&str, VecDeque<usize>> = HashMap::new();
    for (j, y) in b.iter().enumerate() {
        if pairs_b[j].is_none() {
            free.entry(y).or_default().push_back(j);
        }
    }
    for (i, x) in a.iter().enumerate() {
        if pairs_a[i].is_some() {
            continue;
        }
        if let Some(j) = free.get_mut(x.as_str()).and_then(VecDeque::pop_front) {
            pairs_a[i] = Some(j);
            pairs_b[j] = Some(i);
        }
    }
}

/// Follows the trace of a first difference that happened in a service.
/// `None` when no service's event with a trace is part of it, or nothing
/// the test saw differs in its trace: the first difference is then reported
/// itself.
pub(crate) fn follow(a: &Compared, b: &Compared, found: &Found) -> Option<Followed> {
    let of_service = |side: &Compared, at: &[usize]| {
        let mut events = at.iter().map(|&i| side.events[i]);
        let e = events.find(|e| service(e).is_some() && trace(e).is_some())?;
        let id = trace(e)?;
        side.traces().iter().position(|t| *t == id)
    };
    // All before the first difference matched, so the trace is at the same
    // place in both runs.
    let place = of_service(a, found.run).or_else(|| of_service(b, found.baseline))?;
    let (ta, tb) = (
        a.of_trace(a.traces().get(place).copied()),
        b.of_trace(b.traces().get(place).copied()),
    );

    // Unless it is an action only one run has.
    if found.kind != DivergenceKind::Changed {
        let action = |side: &Compared, t: &[usize]| {
            let mut t = t.iter().copied();
            t.find(|&i| side.events[i].stream == Stream::Action)
        };
        let (x, y) = (action(a, &ta), action(b, &tb));
        let other_missing = ta.is_empty() || tb.is_empty();
        let differ = matches!((x, y), (Some(x), Some(y)) if a.texts[x] != b.texts[y]);
        if other_missing || differ {
            let lead = match found.kind {
                DivergenceKind::Extra => Differing {
                    run: Some(x?),
                    baseline: None,
                },
                _ => Differing {
                    run: None,
                    baseline: Some(y?),
                },
            };
            return Some(Followed {
                lead,
                place: None,
                causes: vec![],
                left_out: 0,
            });
        }
    }

    // Each event's pair in the other run, in three rounds.
    let mut pair_a: Vec<Option<usize>> = vec![None; ta.len()];
    let mut pair_b: Vec<Option<usize>> = vec![None; tb.len()];
    let texts = |c: &Compared, t: &[usize]| -> Vec<String> {
        t.iter().map(|&i| c.texts[i].clone()).collect()
    };
    pair_equal(&texts(a, &ta), &texts(b, &tb), &mut pair_a, &mut pair_b);
    let equal: Vec<bool> = pair_a.iter().map(Option::is_some).collect();
    let subjects = |c: &Compared, t: &[usize], closely| -> Vec<String> {
        t.iter().map(|&i| subject(&c.keys[i], closely)).collect()
    };
    for closely in [true, false] {
        pair_equal(
            &subjects(a, &ta, closely),
            &subjects(b, &tb, closely),
            &mut pair_a,
            &mut pair_b,
        );
    }

    // In this run's order; what only the baseline has comes just after the
    // nearest event before it that has a pair.
    let mut differing: Vec<((usize, usize), Differing, Option<u64>)> = vec![];
    let mut before = None;
    for (i, pair) in pair_a.iter().enumerate() {
        if !equal[i] {
            let d = Differing {
                run: Some(ta[i]),
                baseline: pair.map(|j| tb[j]),
            };
            differing.push(((i + 1, 0), d, before));
        }
        before = pair.map(|j| b.events[tb[j]].seq).or(before);
    }
    let mut after = 0;
    for (j, pair) in pair_b.iter().enumerate() {
        match pair {
            Some(i) => after = i + 1,
            None => {
                let d = Differing {
                    run: None,
                    baseline: Some(tb[j]),
                };
                let before = after.checked_sub(1).map(|i| a.events[ta[i]].seq);
                differing.push(((after, j + 1), d, before));
            }
        }
    }
    differing.sort_by_key(|(place, ..)| *place);

    let event = |d: &Differing| match (d.run, d.baseline) {
        (Some(i), _) => a.events[i],
        (None, j) => b.events[j.unwrap_or_default()],
    };
    let at = differing
        .iter()
        .position(|(_, d, _)| event(d).stream == Stream::Tree)
        .or_else(|| {
            let mut all = differing.iter();
            all.position(|(_, d, _)| service(event(d)).is_none())
        })?;
    let (_, lead, place) = differing[at];
    // A service's event that shares the lead's moment stands where the
    // operating system put it, so one after the lead can be behind it.
    let concurrent = |e: &Event| {
        let lead = event(&lead);
        found.grouped && service(e).is_some() && (e.t, &e.cause) == (lead.t, &lead.cause)
    };
    let nearer = differing[..at].iter().rev();
    let later = differing[at + 1..].iter();
    let mut causes: Vec<Differing> = nearer
        .chain(later.filter(|(_, d, _)| concurrent(event(d))))
        .map(|(_, d, _)| *d)
        .collect();
    let left_out = causes.len().saturating_sub(MAX_CAUSES);
    let half = MAX_CAUSES / 2;
    if left_out > 0 {
        causes.drain(half..half + left_out);
    }
    Some(Followed {
        lead,
        place,
        causes,
        left_out,
    })
}
