//! On a virtual clock, whether the answer to a request comes in the frame
//! that asked for it or in a later one is the machine's doing.

mod common;

use common::{run, Log};
use serde_json::{json, Value};
use spul_diverge::{compare, Side};
use spul_protocol::{
    protocol::{DivergeOutcome, DivergeResult, DivergenceKind},
    timeline::{Origin, RunOutcome, Stream},
};

const FRAME: u64 = 16_666_748;
const SHOP: &str = "service:shop";
const TIERS: &str = "select percent from discounts where code = $1";

/// A page that opens on a virtual clock: every event has the same cause.
struct Page {
    log: Log,
    t: u64,
}

impl Page {
    fn new(run: &str) -> Page {
        let mut log = Log::new(run, 0);
        log.push(
            Stream::Clock,
            json!({"kind": "start", "mode": "virtual", "wall": "2026-01-01T09:00:00Z", "seed": 0}),
        );
        log.events[0].t = 0;
        log.events[0].cause = None;
        Page { log, t: 0 }
    }

    fn frame(&mut self) -> &mut Page {
        self.t += FRAME;
        self
    }

    fn push(&mut self, process: &str, stream: Stream, body: Value) -> &mut Page {
        self.log.push(stream, body);
        let e = self.log.events.last_mut().unwrap();
        e.t = self.t;
        e.cause = Some("open-1".into());
        e.origin = Some(Origin {
            trace_id: Some(format!("{}-trace", self.log.run)),
            ..Origin::process(process)
        });
        self
    }

    fn ask(&mut self, path: &str) -> &mut Page {
        let request = format!("{}{path}", self.log.run);
        self.push(
            "browser",
            Stream::Network,
            json!({"phase": "request", "request": request, "method": "GET",
                "url": format!("http://shop{path}")}),
        )
    }

    fn served(&mut self, phase: &str, path: &str) -> &mut Page {
        self.push(
            SHOP,
            Stream::Service,
            json!({"kind": "request", "phase": phase, "method": "GET", "path": path}),
        )
    }

    fn query(&mut self, rows: u64) -> &mut Page {
        self.push(
            SHOP,
            Stream::Service,
            json!({"kind": "query", "database": "shop", "statement": TIERS, "rows": rows}),
        )
    }

    fn answer(&mut self, path: &str, status: u16) -> &mut Page {
        let request = format!("{}{path}", self.log.run);
        self.push(
            "browser",
            Stream::Network,
            json!({"phase": "response", "request": request, "method": "GET",
                "url": format!("http://shop{path}"), "status": status}),
        )
    }

    fn log_line(&mut self, text: &str) -> &mut Page {
        self.push("browser", Stream::Log, json!({"text": text}))
    }
}

fn check(a: &Page, z: &Page) -> DivergeResult {
    let (r, b) = (run("r9", RunOutcome::Fail), run("r7", RunOutcome::Pass));
    compare(
        Side {
            run: &r,
            events: &a.log.events,
        },
        Side {
            run: &b,
            events: &z.log.events,
        },
    )
}

/// The order two real runs of one shop had: with `late`, the service is
/// asked for the first picture in the frame that shows it, and everything
/// else about the pictures comes one frame later.
fn pictures(run: &str, late: bool) -> Page {
    let mut p = Page::new(run);
    p.frame().ask("/beans.svg").ask("/mug.svg");
    p.served("received", "/beans.svg");
    if late {
        p.frame()
            .served("answered", "/beans.svg")
            .served("received", "/mug.svg")
            .served("answered", "/mug.svg")
            .answer("/beans.svg", 200)
            .answer("/mug.svg", 200);
    } else {
        p.served("answered", "/beans.svg")
            .served("received", "/mug.svg")
            .answer("/beans.svg", 200)
            .served("answered", "/mug.svg")
            .answer("/mug.svg", 200)
            .frame();
    }
    p.ask("/beans").served("received", "/beans");
    p.served("answered", "/beans").answer("/beans", 200);
    p
}

#[test]
fn an_answer_can_come_a_frame_later() {
    for (a, z) in [(false, true), (true, false)] {
        let (a, z) = (pictures("r9", a), pictures("r7", z));
        let result = check(&a, &z);
        assert_eq!(result.outcome, DivergeOutcome::Same, "{result:?}");
        assert_eq!(result.aligned, a.log.events.len() as u64);
    }
}

#[test]
fn an_answer_that_comes_alone_in_a_later_frame_is_the_same() {
    let build = |run: &str, late: bool| {
        let mut p = Page::new(run);
        p.ask("/a").log_line("shown");
        if late {
            p.frame();
        }
        p.answer("/a", 200);
        p
    };
    let result = check(&build("r9", true), &build("r7", false));
    assert_eq!(result.outcome, DivergeOutcome::Same, "{result:?}");
}

#[test]
fn what_differs_after_a_late_answer_is_what_is_reported() {
    let build = |run: &str, late: bool, rows: u64| {
        let mut p = pictures(run, late);
        p.frame().ask("/basket").served("received", "/basket");
        p.query(rows).served("answered", "/basket");
        p.answer("/basket", 200);
        p
    };
    let first = check(&build("r9", false, 2), &build("r7", true, 1))
        .first
        .unwrap();
    assert_eq!(first.kind, DivergenceKind::Changed, "{}", first.line);
    assert!(
        first.line.contains("rows is 2; the baseline r7 had 1"),
        "{}",
        first.line
    );
}

#[test]
fn a_late_answer_that_differs_is_reported_with_its_counterpart() {
    let build = |run: &str, late: bool, status: u16| {
        let mut p = Page::new(run);
        p.ask("/a").ask("/b");
        if late {
            p.frame();
        }
        p.answer("/a", 200).answer("/b", status);
        p
    };
    for late in [true, false] {
        let first = check(&build("r9", late, 500), &build("r7", !late, 200))
            .first
            .unwrap();
        assert_eq!(first.kind, DivergenceKind::Changed, "{}", first.line);
        assert!(first.line.contains("status is 500"), "{}", first.line);
        assert_eq!(first.event.map(|e| e.seq), Some(4));
        assert_eq!(first.counterpart.map(|e| e.seq), Some(4));
    }
}

#[test]
fn an_answer_that_never_comes_is_missing() {
    let mut a = Page::new("r9");
    a.ask("/a").ask("/b").frame().answer("/a", 200);
    let mut z = Page::new("r7");
    z.ask("/a").ask("/b").answer("/a", 200).answer("/b", 200);
    let first = check(&a, &z).first.unwrap();
    assert_eq!(first.kind, DivergenceKind::Missing, "{}", first.line);
    assert_eq!(first.counterpart.map(|e| e.seq), Some(4));
}

#[test]
fn the_order_of_requests_in_different_frames_still_counts() {
    let build = |run: &str, paths: [&str; 2]| {
        let mut p = Page::new(run);
        for path in paths {
            p.frame().ask(path).answer(path, 200);
        }
        p
    };
    let result = check(&build("r9", ["/a", "/b"]), &build("r7", ["/b", "/a"]));
    assert_eq!(result.outcome, DivergeOutcome::Diverged);
}

#[test]
fn a_service_that_does_more_once_all_is_answered_still_counts() {
    let build = |run: &str, again: bool| {
        let mut p = Page::new(run);
        p.ask("/a").query(1).answer("/a", 200);
        if !again {
            p.frame();
        }
        p.query(1).log_line("done");
        p
    };
    let result = check(&build("r9", true), &build("r7", false));
    assert_eq!(result.outcome, DivergeOutcome::Diverged);
}

#[test]
fn a_long_run_whose_every_answer_is_late_is_compared_quickly() {
    let build = |run: &str, late: bool| {
        let mut p = Page::new(run);
        for i in 0..4_000 {
            let path = format!("/{i}");
            p.ask(&path);
            if late {
                p.frame();
            }
            p.query(i).answer(&path, 200);
            if !late {
                p.frame();
            }
        }
        p
    };
    let (a, z) = (build("r9", true), build("r7", false));
    let from = std::time::Instant::now();
    let result = check(&a, &z);
    assert_eq!(result.outcome, DivergeOutcome::Same, "{:?}", result.first);
    let took = from.elapsed();
    assert!(took.as_secs() < 20, "took {took:?}");
}
