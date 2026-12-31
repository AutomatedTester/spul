//! Requests that a page no longer wanted, of which a browser may or may not
//! tell the end. See "What is compared" in `spec/diverge.md`.

use std::collections::{HashMap, HashSet};

use serde_json::Value;
use spul_protocol::timeline::{Event, Stream};

use crate::{causes, key};

/// What browsers call the end of a request that was cancelled.
const CANCELLED: [&str; 2] = ["NS_BINDING_ABORTED", "net::ERR_ABORTED"];

enum End {
    Untold,
    /// The browser said that it was cancelled, in the event with this `seq`.
    Cancelled(u64),
    Told,
}

/// How each request of a run's pages ended: by its method and URL, in the
/// order they were made.
fn ends(events: &[&Event], origin: Option<&str>) -> HashMap<String, Vec<End>> {
    let mut ends: HashMap<String, Vec<End>> = HashMap::new();
    // Where in `ends` each request is, by the browser's id. A redirect is
    // still the request that was made first.
    let mut asked: HashMap<&str, (String, usize)> = HashMap::new();
    for e in events {
        if e.stream != Stream::Network || causes::service(e).is_some() {
            continue;
        }
        let text = |field: &str| e.body.get(field).and_then(Value::as_str);
        let Some(id) = text("request") else {
            continue;
        };
        if text("phase") == Some("request") {
            if let Some((what, n)) = asked.get(id) {
                // The redirect was not its end.
                if let Some(end) = ends.get_mut(what).and_then(|same| same.get_mut(*n)) {
                    *end = End::Untold;
                }
                continue;
            }
            let (_, _, body) = key(e, origin);
            let what = format!("{} {}", body["method"], body["url"]);
            let same = ends.entry(what.clone()).or_default();
            same.push(End::Untold);
            asked.insert(id, (what, same.len() - 1));
        } else if let Some((what, n)) = asked.get(id) {
            let cancelled = text("error").is_some_and(|error| CANCELLED.contains(&error));
            if let Some(end) = ends.get_mut(what).and_then(|same| same.get_mut(*n)) {
                *end = if cancelled {
                    End::Cancelled(e.seq)
                } else {
                    End::Told
                };
            }
        }
    }
    ends
}

/// The events that say a request was cancelled where the other run's browser
/// never said how the same request ended, by `seq`, in each run.
pub(crate) fn told_once(
    run: (&[&Event], Option<&str>),
    baseline: (&[&Event], Option<&str>),
) -> (HashSet<u64>, HashSet<u64>) {
    let (a, b) = (ends(run.0, run.1), ends(baseline.0, baseline.1));
    let (mut in_run, mut in_baseline) = (HashSet::new(), HashSet::new());
    for (what, ours) in &a {
        for pair in ours.iter().zip(b.get(what).into_iter().flatten()) {
            match pair {
                (End::Cancelled(seq), End::Untold) => in_run.insert(*seq),
                (End::Untold, End::Cancelled(seq)) => in_baseline.insert(*seq),
                _ => false,
            };
        }
    }
    (in_run, in_baseline)
}
