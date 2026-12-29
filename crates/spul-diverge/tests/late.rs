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

/// Both ways round, the two runs are the same.
fn same(what: &str, build: impl Fn(&str, bool) -> Page) {
    for way in [true, false] {
        let result = check(&build("r9", way), &build("r7", !way));
        let line = result.first.map(|f| f.line);
        assert_eq!(result.outcome, DivergeOutcome::Same, "{what}: {line:?}");
    }
}

/// Gives the last event another cause, as what a later action did has.
fn of_tap(p: &mut Page) {
    p.log.events.last_mut().unwrap().cause = Some("tap-2".into());
}

/// Makes the last event a service's own work, which nothing asked for.
fn own_work(p: &mut Page) {
    let e = p.log.events.last_mut().unwrap();
    e.cause = None;
    e.origin = Some(Origin::process(SHOP));
}

#[test]
fn an_answer_can_be_late_in_both_runs() {
    same("a log line between", |run, early| {
        let mut p = Page::new(run);
        p.ask("/a").frame();
        if early {
            p.answer("/a", 200).log_line("tick");
        } else {
            p.log_line("tick").frame().answer("/a", 200);
        }
        p.log_line("done");
        p
    });
    same("an action between", |run, early| {
        let mut p = Page::new(run);
        p.ask("/a").frame();
        if early {
            p.answer("/a", 200);
        }
        p.push("browser", Stream::Action, json!({"intent": "tap"}));
        of_tap(&mut p);
        p.ask("/c");
        of_tap(&mut p);
        if !early {
            p.answer("/a", 200);
        }
        p
    });
    same("a service's own work between", |run, early| {
        let mut p = Page::new(run);
        p.ask("/a").frame();
        if early {
            p.answer("/a", 200).frame();
        }
        p.query(0);
        own_work(&mut p);
        if !early {
            p.frame().answer("/a", 200);
        }
        p
    });
    same("another request between", |run, early| {
        let mut p = Page::new(run);
        p.ask("/a").frame();
        if early {
            p.answer("/a", 200).frame();
        }
        p.ask("/c").answer("/c", 200);
        if !early {
            p.frame().answer("/a", 200);
        }
        p
    });
    same("in the group of another request", |run, early| {
        let mut p = Page::new(run);
        p.ask("/a").frame();
        if early {
            p.answer("/a", 200).frame();
        }
        p.ask("/c");
        if !early {
            p.answer("/a", 200);
        }
        p.answer("/c", 200);
        p
    });
}

#[test]
fn what_a_service_asks_of_another_can_be_late_too() {
    same("a call between services", |run, early| {
        let mut p = Page::new(run);
        p.ask("/a").served("received", "/a");
        if !early {
            p.frame();
        }
        for phase in ["request", "response"] {
            let body = json!({"phase": phase, "request": format!("{run}-call"), "method": "GET",
                "url": "http://pricing/p"});
            p.push(SHOP, Stream::Network, body);
        }
        p.served("answered", "/a").answer("/a", 200);
        p
    });
}

#[test]
fn a_redirect_can_be_late_with_what_follows_it() {
    same("a redirect", |run, early| {
        let mut p = Page::new(run);
        p.ask("/old");
        if !early {
            p.frame();
        }
        p.answer("/old", 302).ask("/new").answer("/new", 200);
        for (e, times) in p.log.events[2..].iter_mut().zip([0, 1, 1]) {
            e.body["request"] = json!(format!("{run}/old"));
            e.body["redirect_count"] = json!(times);
        }
        p
    });
}

#[test]
fn a_slow_request_that_only_one_run_makes_is_extra_or_missing() {
    let build = |run: &str, slow: bool| {
        let mut p = Page::new(run);
        if slow {
            p.ask("/x").frame();
        }
        p.ask("/b").served("received", "/b").query(1);
        p.served("answered", "/b").answer("/b", 200);
        if slow {
            p.frame().answer("/x", 200);
        }
        p.log_line("done");
        p
    };
    let first = check(&build("r9", true), &build("r7", false))
        .first
        .unwrap();
    assert_eq!(first.kind, DivergenceKind::Extra, "{}", first.line);
    assert_eq!(first.event.map(|e| e.seq), Some(1), "{}", first.line);
    let first = check(&build("r9", false), &build("r7", true))
        .first
        .unwrap();
    assert_eq!(first.kind, DivergenceKind::Missing, "{}", first.line);
    assert_eq!(first.counterpart.map(|e| e.seq), Some(1), "{}", first.line);
}

#[test]
fn an_event_that_both_runs_have_later_is_not_taken_for_one_that_is_extra() {
    // The later query is the same in both runs, whatever it returns, and the
    // stream never ends.
    for rows in [1, 5] {
        let build = |run: &str, twice: bool| {
            let mut p = Page::new(run);
            p.ask("/stream");
            if twice {
                p.query(1);
            }
            p.log_line("open").frame().query(rows).log_line("done");
            p
        };
        let first = check(&build("r9", true), &build("r7", false))
            .first
            .unwrap();
        assert_eq!(first.kind, DivergenceKind::Extra, "{}", first.line);
        assert_eq!(first.event.map(|e| e.seq), Some(2), "{}", first.line);
        let first = check(&build("r9", false), &build("r7", true))
            .first
            .unwrap();
        assert_eq!(first.kind, DivergenceKind::Missing, "{}", first.line);
        assert_eq!(first.counterpart.map(|e| e.seq), Some(2));
    }
}

#[test]
fn a_new_request_beside_a_late_answer_is_what_is_reported() {
    let mut a = Page::new("r9");
    a.ask("/a").answer("/a", 200).ask("/z").log_line("done");
    let mut z = Page::new("r7");
    z.ask("/a").log_line("done").frame().answer("/a", 200);
    let first = check(&a, &z).first.unwrap();
    assert_eq!(first.kind, DivergenceKind::Extra, "{}", first.line);
    assert_eq!(first.event.map(|e| e.seq), Some(3), "{}", first.line);
}

#[test]
fn one_large_group_that_is_late_is_compared_quickly() {
    let build = |run: &str, late: bool| {
        let mut p = Page::new(run);
        p.ask("/a");
        if late {
            p.frame();
        }
        for i in 0..8_000 {
            p.query(i);
        }
        p.answer("/a", 200);
        p
    };
    let (a, z) = (build("r9", true), build("r7", false));
    let from = std::time::Instant::now();
    assert_eq!(check(&a, &z).outcome, DivergeOutcome::Same);
    let took = from.elapsed();
    assert!(took.as_secs() < 5, "took {took:?}");
}

/// Numbers that look random and are the same each time.
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: u64) -> u64 {
        let next = self.0.wrapping_mul(6_364_136_223_846_793_005);
        self.0 = next.wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % n
    }
}

/// A page that asks for something in each of several frames. What the
/// service does for a request comes `delays` frames after it, and `without`
/// leaves out one event, by its number.
fn delayed(run: &str, delays: &[u64], without: Option<usize>) -> Page {
    // Each event with its frame, whether it can be late, and what it is.
    let mut all: Vec<(u64, bool, usize, usize)> = vec![];
    for (i, delay) in delays.iter().enumerate() {
        let frame = i as u64;
        all.push((frame, false, i, 0));
        all.extend((1..5).map(|step| (frame + delay, true, i, step)));
        all.push((frame, true, i, 5));
    }
    // The numbers are those of a run without delays.
    let mut all: Vec<_> = all.into_iter().enumerate().collect();
    all.retain(|(n, _)| Some(*n) != without);
    all.sort_by_key(|(n, (frame, _, _, step))| (*frame, *step == 5, *n));
    let mut p = Page::new(run);
    for (_, (frame, _, i, step)) in all {
        p.t = frame * FRAME;
        // Some are asked for twice, and some queries are alike.
        let path = format!("/{}", i % 3);
        match step {
            0 => p.ask(&path),
            1 => p.served("received", &path),
            2 => p.query(i as u64 % 2),
            3 => p.served("answered", &path),
            4 => p.answer(&path, 200),
            _ => p.log_line(&format!("frame {i}")),
        };
        if step == 0 || step == 4 {
            let e = p.log.events.last_mut().unwrap();
            e.body["request"] = json!(format!("{run}-{i}"));
        }
    }
    p
}

#[test]
fn however_late_the_answers_are_it_is_the_same_run() {
    let mut dice = Dice(1);
    for round in 0..500 {
        let mut delays = || -> Vec<u64> { (0..6).map(|_| dice.below(4)).collect() };
        let (a, z) = (delays(), delays());
        let result = check(&delayed("r9", &a, None), &delayed("r7", &z, None));
        let line = result.first.map(|f| f.line);
        let seen = format!("{round}: {a:?} {z:?} {line:?}");
        assert_eq!(result.outcome, DivergeOutcome::Same, "{seen}");
    }
}

#[test]
fn an_event_that_only_one_run_has_is_found_however_late_the_answers_are() {
    let mut dice = Dice(2);
    for round in 0..500 {
        let mut delays = || -> Vec<u64> { (0..6).map(|_| dice.below(4)).collect() };
        let (a, z) = (delays(), delays());
        let without = dice.below(36) as usize;
        let (a, z) = (delayed("r9", &a, None), delayed("r7", &z, Some(without)));
        let gone = |p: &Page| -> Vec<String> {
            let bodies = p.log.events.iter().map(|e| {
                let mut body = e.body.clone();
                body.as_object_mut().unwrap().remove("request");
                body.to_string()
            });
            bodies.collect()
        };
        let mut only = gone(&a);
        for body in gone(&z) {
            only.remove(only.iter().position(|b| *b == body).unwrap());
        }
        for (x, y) in [(&a, &z), (&z, &a)] {
            let first = check(x, y).first.expect("a divergence");
            let e = first.event.or(first.counterpart).unwrap();
            let mut body = e.body.clone();
            body.as_object_mut().unwrap().remove("request");
            assert_eq!(
                only,
                [body.to_string()],
                "{round}: {without} {}",
                first.line
            );
        }
    }
}
