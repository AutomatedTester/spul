//! The faults a test's world declares (`spec/world.md`, "Faults"): which of
//! them a call meets, and the order held responses go out in.

use sha2::{Digest, Sha256};
use spul_protocol::{
    timeline::{FaultKind, FaultRef},
    world::{Fault, FaultMatch},
};

use crate::glob;

/// How a fault ends a call before it reaches its receiver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    /// The two sides cannot reach each other.
    Unreachable,
    /// The connection was reset.
    Dropped,
}

impl std::fmt::Display for Ending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Ending::Unreachable => "unreachable",
            Ending::Dropped => "connection reset",
        })
    }
}

/// What the declared faults do to one call.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Applied {
    /// Every fault applied, in list order.
    pub refs: Vec<FaultRef>,
    pub ending: Option<Ending>,
    /// How much later its response comes, in ms.
    pub latency_ms: u64,
    /// The index of the `reorder` that then holds its response.
    pub reorder: Option<usize>,
    /// The index of the `answer` that answers it in its receiver's place.
    pub answer: Option<usize>,
}

impl Applied {
    /// Whether its response is held back.
    pub fn held(&self) -> bool {
        self.latency_ms > 0 || self.reorder.is_some()
    }
}

/// One test's faults, and how many calls each `drop` has dropped and each
/// `answer` has answered.
#[derive(Debug)]
pub struct Faults {
    list: Vec<Fault>,
    counts: Vec<u64>,
    /// Whether the slice is ready. Until then a call meets only those
    /// declared from the start.
    begun: bool,
}

impl Faults {
    /// The faults of a slice that starts.
    pub fn new(list: Vec<Fault>) -> Self {
        Faults {
            counts: vec![0; list.len()],
            list,
            begun: false,
        }
    }

    /// Says that the slice is ready, so that a call meets all of them.
    pub fn begin(&mut self) {
        self.begun = true;
    }

    /// The faults a call from `from` to `to` meets, whose URL can be written
    /// in each of the ways `urls` has. Counts it against the
    /// `drop` that ends it or the `answer` that answers it.
    pub fn apply(&mut self, from: &str, to: &str, method: &str, urls: &[&str]) -> Applied {
        let meets = |m: &FaultMatch| {
            m.from.as_deref().map_or(true, |f| f == from)
                && m.method
                    .as_deref()
                    .map_or(true, |m| m.eq_ignore_ascii_case(method))
                && urls.iter().any(|url| glob::matches(&m.url, url))
        };
        let begun = self.begun;
        let now = |(_, fault): &(usize, &Fault)| begun || fault.from_start();
        let counts = &mut self.counts;
        let mut left = |index: usize, times: Option<u64>| {
            let left = times.map_or(true, |t| counts[index] < t);
            counts[index] += u64::from(left);
            left
        };
        let applies = |kind, index| FaultRef {
            kind,
            index: index as u64,
        };
        // The first that ends it, wherever it is in the list: it never gets
        // as far as an answer, or one to hold.
        for (index, fault) in self.list.iter().enumerate().filter(now) {
            let (kind, ending) = match fault {
                Fault::Partition {
                    between: [a, b], ..
                } if (a == from && b == to) || (b == from && a == to) => {
                    (FaultKind::Partition, Ending::Unreachable)
                }
                Fault::Drop { matches, times, .. } if meets(matches) && left(index, *times) => {
                    (FaultKind::Drop, Ending::Dropped)
                }
                Fault::Partition { .. }
                | Fault::Drop { .. }
                | Fault::Latency { .. }
                | Fault::Answer { .. }
                | Fault::Reorder { .. } => continue,
            };
            return Applied {
                refs: vec![applies(kind, index)],
                ending: Some(ending),
                ..Applied::default()
            };
        }
        let mut applied = Applied::default();
        for (index, fault) in self.list.iter().enumerate().filter(now) {
            let kind = match fault {
                Fault::Latency { matches, ms, .. } if meets(matches) => {
                    applied.latency_ms = applied.latency_ms.saturating_add(*ms);
                    FaultKind::Latency
                }
                Fault::Answer { matches, times, .. }
                    if applied.answer.is_none() && meets(matches) && left(index, *times) =>
                {
                    applied.answer = Some(index);
                    FaultKind::Answer
                }
                // One hold is enough to give it a place in an order.
                Fault::Reorder { matches, .. } if applied.reorder.is_none() && meets(matches) => {
                    applied.reorder = Some(index);
                    FaultKind::Reorder
                }
                Fault::Partition { .. }
                | Fault::Drop { .. }
                | Fault::Latency { .. }
                | Fault::Answer { .. }
                | Fault::Reorder { .. } => continue,
            };
            applied.refs.push(applies(kind, index));
        }
        applied
    }

    /// The fault at `index`.
    pub fn get(&self, index: usize) -> Option<&Fault> {
        self.list.get(index)
    }

    /// How many responses the `reorder` at `index` holds at once.
    pub fn window(&self, index: usize) -> usize {
        match self.list.get(index) {
            Some(Fault::Reorder { window, .. }) => usize::try_from(*window).unwrap_or(usize::MAX),
            _ => 1,
        }
        .max(1)
    }
}

/// Where a held response falls among those held with it: an order drawn
/// from the seed and from what each call asked, so it does not depend on
/// which of them happened to come first. `round` tells apart the batches one
/// `reorder` holds.
pub fn draw(seed: u32, index: usize, round: u64, call: &str) -> [u8; 32] {
    Sha256::digest(format!("spul.reorder.v1\n{seed}\n{index}\n{round}\n{call}").as_bytes()).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn faults(list: serde_json::Value) -> Faults {
        let mut faults = Faults::new(serde_json::from_value(list).unwrap());
        faults.begin();
        faults
    }

    fn quote(f: &mut Faults, from: &str) -> Applied {
        f.apply(from, "pricing", "POST", &["http://pricing/quote"])
    }

    #[test]
    fn a_partition_ends_calls_both_ways_and_no_others() {
        let mut f = faults(json!([{"kind": "partition", "between": ["cart", "pricing"]}]));
        let ended = quote(&mut f, "cart");
        assert_eq!(ended.ending, Some(Ending::Unreachable));
        assert_eq!(ended.refs.len(), 1);
        let back = f.apply("pricing", "cart", "GET", &["http://cart/"]);
        assert_eq!(back.ending, Some(Ending::Unreachable));
        assert_eq!(quote(&mut f, "mail"), Applied::default());
    }

    #[test]
    fn a_drop_counts_the_calls_it_drops() {
        let mut f = faults(json!([
            {"kind": "drop", "times": 2, "match": {"method": "post", "url": "http://pricing/*"}}
        ]));
        let other = f.apply("cart", "pricing", "GET", &["http://pricing/quote"]);
        assert_eq!(other, Applied::default(), "another method");
        assert_eq!(quote(&mut f, "cart").ending, Some(Ending::Dropped));
        assert_eq!(quote(&mut f, "cart").ending, Some(Ending::Dropped));
        assert_eq!(quote(&mut f, "cart"), Applied::default());
    }

    #[test]
    fn delays_add_up_and_an_ending_leaves_no_other_fault() {
        let any = json!({"url": "*"});
        let list = json!([
            {"kind": "latency", "ms": 100, "match": any},
            {"kind": "reorder", "window": 2, "match": any},
            {"kind": "latency", "ms": 50, "match": {"url": "*", "from": "cart"}},
            {"kind": "drop", "match": {"url": "*", "from": "web"}},
        ]);
        let mut f = faults(list);
        let slow = quote(&mut f, "cart");
        assert_eq!((slow.latency_ms, slow.reorder), (150, Some(1)));
        let indexes: Vec<u64> = slow.refs.iter().map(|r| r.index).collect();
        assert_eq!(indexes, [0, 1, 2]);
        let dropped = quote(&mut f, "web");
        assert_eq!((dropped.latency_ms, dropped.reorder), (0, None));
        assert_eq!(dropped.refs[0].index, 3);
        assert_eq!(f.window(1), 2);
    }

    #[test]
    fn an_answer_stands_in_for_the_receiver_and_is_held_like_any_other() {
        let any = json!({"url": "*"});
        let refusal = |status: u16| json!({"kind": "answer", "status": status, "match": any});
        let mut once = refusal(503);
        once["times"] = json!(1);
        let mut f = faults(json!([
            once,
            refusal(502),
            {"kind": "latency", "ms": 100, "match": any},
            {"kind": "drop", "times": 1, "match": {"url": "*", "from": "web"}},
        ]));
        // The drop wins, and the answer before it has not been used up.
        let dropped = quote(&mut f, "web");
        assert_eq!(dropped.ending, Some(Ending::Dropped));
        assert_eq!((dropped.answer, dropped.refs.len()), (None, 1));
        for answer in [0, 1, 1] {
            let answered = quote(&mut f, "cart");
            assert_eq!((answered.answer, answered.latency_ms), (Some(answer), 100));
            let indexes: Vec<u64> = answered.refs.iter().map(|r| r.index).collect();
            assert_eq!(indexes, [answer as u64, 2]);
        }
    }

    #[test]
    fn an_order_follows_the_seed_and_the_calls_alone() {
        let order = |seed: u32, calls: [&str; 3]| {
            let mut calls = calls.to_vec();
            calls.sort_by_key(|c| draw(seed, 0, 0, c));
            calls.join("")
        };
        assert_eq!(order(1, ["a", "b", "c"]), order(1, ["c", "a", "b"]));
        let orders: std::collections::BTreeSet<String> =
            (0..20).map(|seed| order(seed, ["a", "b", "c"])).collect();
        assert!(orders.len() > 2, "{orders:?}");
    }
}
