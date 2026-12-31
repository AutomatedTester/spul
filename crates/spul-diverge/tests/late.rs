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

/// Makes what is pushed next a tap's, or the page's own again.
fn tap(p: &mut Page) {
    p.push("browser", Stream::Action, json!({"intent": "tap"}));
    of_tap(p);
}

#[test]
fn an_answer_in_the_middle_of_another_action_does_not_split_it() {
    same("a tap", |run, early| {
        let mut p = Page::new(run);
        p.ask("/pic").frame();
        tap(&mut p);
        if early {
            p.answer("/pic", 200);
        }
        p.ask("/cart");
        of_tap(&mut p);
        p.answer("/cart", 200);
        of_tap(&mut p);
        if !early {
            p.frame().answer("/pic", 200);
        }
        p
    });
}

#[test]
fn two_actions_that_ask_for_the_same_are_told_apart() {
    same("the same picture twice", |run, early| {
        let mut p = Page::new(run);
        p.ask("/a").frame();
        tap(&mut p);
        p.push(
            "browser",
            Stream::Network,
            json!({"phase": "request", "request": format!("{run}-2"), "method": "GET",
                "url": "http://shop/a"}),
        );
        of_tap(&mut p);
        let second = |p: &mut Page| {
            p.answer("/a", 200);
            of_tap(p);
            p.log.events.last_mut().unwrap().body["request"] = json!(format!("{}-2", p.log.run));
        };
        p.frame();
        if early {
            p.answer("/a", 200).frame().log_line("shown").frame();
            second(&mut p);
        } else {
            second(&mut p);
            p.frame().answer("/a", 200).frame().log_line("shown");
        }
        p
    });
}

#[test]
fn a_new_event_before_polls_that_repeat_is_extra() {
    let build = |run: &str, new: bool| {
        let mut p = Page::new(run);
        p.log_line("start").frame();
        if new {
            p.log_line("new").frame();
        }
        for (i, status) in [202, 200].into_iter().enumerate() {
            p.ask("/s").answer("/s", status).frame();
            let n = p.log.events.len();
            for e in &mut p.log.events[n - 2..] {
                e.body["request"] = json!(format!("{run}-{i}"));
            }
        }
        p
    };
    let first = check(&build("r9", true), &build("r7", false))
        .first
        .unwrap();
    assert_eq!(first.kind, DivergenceKind::Extra, "{}", first.line);
    let first = check(&build("r9", false), &build("r7", true))
        .first
        .unwrap();
    assert_eq!(first.kind, DivergenceKind::Missing, "{}", first.line);
}

#[test]
fn an_answer_that_differs_has_its_counterpart_when_both_are_late() {
    let build = |run: &str, early: bool, status: u16| {
        let mut p = Page::new(run);
        p.ask("/a").frame();
        if early {
            p.answer("/a", status).frame();
        }
        p.log_line("x").log_line("y");
        if !early {
            p.frame().answer("/a", status);
        }
        p
    };
    for early in [true, false] {
        let first = check(&build("r9", early, 500), &build("r7", !early, 200))
            .first
            .unwrap();
        assert_eq!(first.kind, DivergenceKind::Changed, "{}", first.line);
        assert!(first.line.contains("status is 500"), "{}", first.line);
        assert!(first.line.contains("had 200"), "{}", first.line);
    }
}

#[test]
fn a_service_can_say_that_it_answered_after_the_page_has_the_answer() {
    same("the service's end of it", |run, early| {
        let mut p = Page::new(run);
        p.ask("/a").served("received", "/a").answer("/a", 200);
        if !early {
            p.frame();
        }
        p.served("answered", "/a").log_line("done");
        p
    });
}

/// A page and two taps, one frame after another. What each asks for is
/// answered some frames later, anywhere among that frame's other events.
fn taps(run: &str, dice: &mut Dice) -> Page {
    let mut all: Vec<(u64, u64, usize, usize)> = vec![];
    for i in 0..6 {
        let (frame, delay) = (i as u64, dice.below(4));
        // What the page and the user do is in order, first in each frame.
        all.extend((0..3).map(|step| (frame, 100 * step as u64, i, step)));
        // What the service does is in order, from anywhere among them on.
        let first = if delay == 0 { 101 } else { 0 };
        let mut places: Vec<u64> = (0..4).map(|_| first + dice.below(300)).collect();
        places.sort_unstable();
        all.extend((3..7).map(|step| (frame + delay, places[step - 3], i, step)));
    }
    all.sort_unstable_by_key(|(frame, place, i, step)| (*frame, *place, *step < 3, *i, *step));
    let mut p = Page::new(run);
    for (frame, _, i, step) in all {
        p.t = frame * FRAME;
        let path = format!("/{}", i % 2);
        match step {
            0 => p.push("browser", Stream::Action, json!({"intent": "tap"})),
            1 => p.ask(&path),
            2 => p.log_line(&format!("frame {i}")),
            3 => p.served("received", &path),
            4 => p.query(i as u64 % 2),
            5 => p.served("answered", &path),
            _ => p.answer(&path, 200),
        };
        let e = p.log.events.last_mut().unwrap();
        e.cause = Some(format!("{run}-{}", i / 2));
        if step == 1 || step == 6 {
            e.body["request"] = json!(format!("{run}-{i}"));
        }
    }
    p
}

#[test]
fn late_answers_of_several_actions_are_the_same_run() {
    let mut dice = Dice(3);
    for round in 0..1_000 {
        let (a, z) = (taps("r9", &mut dice), taps("r7", &mut dice));
        let result = check(&a, &z);
        let line = result.first.map(|f| f.line);
        assert_eq!(result.outcome, DivergeOutcome::Same, "{round}: {line:?}");
        assert_eq!(result.aligned, a.log.events.len() as u64);
    }
}

#[test]
fn all_that_a_service_did_can_be_late_and_its_end_later_still() {
    same("the service's start and end", |run, early| {
        let mut p = Page::new(run);
        p.ask("/a");
        if !early {
            p.frame();
        }
        p.served("received", "/a").query(1).answer("/a", 200);
        if !early {
            p.frame();
        }
        p.served("answered", "/a").log_line("done");
        p
    });
}

impl Page {
    fn fail(&mut self, path: &str, error: &str) -> &mut Page {
        let request = format!("{}{path}", self.log.run);
        self.push(
            "browser",
            Stream::Network,
            json!({"phase": "error", "request": request, "method": "GET",
                "url": format!("http://shop{path}"), "error": error}),
        )
    }

    fn tree(&mut self, total: &str) -> &mut Page {
        self.push(
            "browser",
            Stream::Tree,
            json!({"root": {"id": "n0", "role": "document", "name": total}}),
        )
    }
}

const CANCELLED: [&str; 2] = ["NS_BINDING_ABORTED", "net::ERR_ABORTED"];

/// A page that asks for its basket and shows it without the answer, which it
/// no longer wants. `error` is what the browser says of that, if anything.
fn unwanted(run: &str, error: Option<&str>, rows: u64) -> Page {
    let mut p = Page::new(run);
    p.frame().ask("/cart").served("received", "/cart");
    p.served("answered", "/cart").tree("Basket");
    if let Some(error) = error {
        p.fail("/cart", error);
    }
    p.tree("Basket, 3 items");
    p.frame().ask("/code").served("received", "/code");
    p.query(rows).served("answered", "/code");
    p.answer("/code", 200);
    p
}

#[test]
fn a_browser_may_not_say_that_a_request_was_cancelled() {
    for error in CANCELLED {
        for (a, z) in [(Some(error), None), (None, Some(error))] {
            let result = check(&unwanted("r9", a, 2), &unwanted("r7", z, 2));
            assert_eq!(result.outcome, DivergeOutcome::Same, "{result:?}");
        }
    }
}

#[test]
fn what_differs_after_a_cancelled_request_is_the_first_difference() {
    for (a, z) in [(Some(CANCELLED[0]), None), (None, Some(CANCELLED[0]))] {
        let result = check(&unwanted("r9", a, 1), &unwanted("r7", z, 2));
        let line = result.first.expect("a query differs").line;
        assert!(line.contains("rows is 1; the baseline r7 had 2"), "{line}");
    }
}

#[test]
fn a_request_that_failed_is_not_one_that_was_cancelled() {
    let refused = Some("NS_ERROR_CONNECTION_REFUSED");
    for (a, z) in [(refused, None), (None, refused)] {
        let result = check(&unwanted("r9", a, 2), &unwanted("r7", z, 2));
        let line = result.first.expect("the failure differs").line;
        assert!(line.contains("CONNECTION_REFUSED"), "{line}");
    }
}

#[test]
fn a_request_cancelled_in_one_run_and_answered_in_the_other_differs() {
    // Each run asks twice, and it is the same one of the two that counts.
    let page = |run: &str, cancelled: bool| {
        let mut p = Page::new(run);
        p.frame().ask("/cart");
        if cancelled {
            p.fail("/cart", CANCELLED[0]);
        } else {
            p.answer("/cart", 200);
        }
        p.frame().ask("/cart");
        let again = json!(format!("{run}/cart again"));
        p.log.events.last_mut().unwrap().body["request"] = again;
        p
    };
    for cancelled in [true, false] {
        let result = check(&page("r9", cancelled), &page("r7", !cancelled));
        let line = result.first.expect("the answer differs").line;
        assert!(line.contains("/cart"), "{line}");
    }
}

#[test]
fn a_request_can_be_cancelled_after_a_redirect() {
    let page = |run: &str, told: bool| {
        let mut p = Page::new(run);
        p.frame().ask("/old").answer("/old", 302);
        let request = p.log.events.last().unwrap().body["request"].clone();
        let next = |p: &mut Page| {
            let body = &mut p.log.events.last_mut().unwrap().body;
            body["request"] = request.clone();
            body["redirect_count"] = json!(1);
        };
        next(p.ask("/new"));
        if told {
            next(p.fail("/new", CANCELLED[0]));
        }
        p
    };
    for told in [true, false] {
        let result = check(&page("r9", told), &page("r7", !told));
        assert_eq!(result.outcome, DivergeOutcome::Same, "{result:?}");
    }
}

#[test]
fn a_cancelled_request_that_only_one_run_made_differs() {
    let page = |run: &str, asks: bool| {
        let mut p = Page::new(run);
        p.frame().ask("/beans").answer("/beans", 200);
        if asks {
            p.ask("/cart").fail("/cart", CANCELLED[0]);
        }
        p
    };
    for asks in [true, false] {
        let result = check(&page("r9", asks), &page("r7", !asks));
        let line = result.first.expect("a request differs").line;
        assert!(line.contains("/cart"), "{line}");
    }
}
