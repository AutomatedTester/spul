//! A difference that starts in a service is reported from what the test
//! saw, with the events behind it in its trace as causes.

mod common;

use std::collections::BTreeMap;

use common::{run, Log};
use serde_json::{json, Value};
use spul_diverge::{compare, compare_with, Options, Side};
use spul_protocol::{
    protocol::{DivergeOutcome, DivergeResult, DivergenceKind, FrameRef},
    timeline::{Origin, RunOutcome, Stream},
};

const QUOTE: &str = "http://127.0.0.1:4002/quote";
const RULES: &str = "SELECT percent FROM discount_tiers WHERE code = $1";

/// A run on a virtual clock whose events share a moment and a cause for
/// each action, as an action's do.
struct Trace {
    log: Log,
    trace: String,
    cause: String,
    t: u64,
}

impl Trace {
    fn new(run: &str) -> Trace {
        let mut log = Log::new(run, 0);
        log.push(
            Stream::Clock,
            json!({"kind": "start", "mode": "virtual", "wall": "2026-12-21T09:00:00Z", "seed": 0}),
        );
        log.events[0].t = 0;
        log.events[0].cause = None;
        Trace {
            log,
            trace: String::new(),
            cause: String::new(),
            t: 0,
        }
    }

    /// Starts an action, with trace ids no other run has.
    fn tap(&mut self, name: &str) -> &mut Trace {
        self.t += 1_000;
        self.cause = format!("{}-{}", self.log.run, self.log.events.len());
        self.trace = format!("{}-{name}", self.log.run);
        self.push(
            "browser",
            Stream::Action,
            json!({"intent": "tap", "role": "button", "name": name}),
        )
    }

    fn push(&mut self, process: &str, stream: Stream, body: Value) -> &mut Trace {
        self.log.push(stream, body);
        let e = self.log.events.last_mut().unwrap();
        e.t = self.t;
        e.cause = Some(self.cause.clone());
        e.origin = Some(Origin {
            trace_id: Some(self.trace.clone()),
            ..Origin::process(process)
        });
        self
    }

    fn query(&mut self, statement: &str, rows: u64) -> &mut Trace {
        self.push(
            "service:pricing",
            Stream::Service,
            json!({"kind": "query", "database": "pricing", "statement": statement, "rows": rows,
                "duration_ms": self.log.run.len()}),
        )
    }

    fn answer(&mut self, process: &str, method: &str, url: &str, body: &str) -> &mut Trace {
        self.push(
            process,
            Stream::Network,
            json!({"phase": "response", "request": format!("{}-1", self.log.run), "method": method,
                "url": url, "status": 200, "response_body": body}),
        )
    }

    fn screen(&mut self, total: &str) -> &mut Trace {
        self.push(
            "browser",
            Stream::Tree,
            json!({"diff": {"from_version": 1, "to_version": 2, "ops": [{"op": "root", "node": {
                "id": "n0", "role": "main", "name": "", "states": [], "actions": [],
                "bounds": {"x": 0.0, "y": 0.0, "width": 10.0, "height": 10.0},
                "children": [{"id": "n1", "role": "status", "name": total, "states": [],
                    "actions": [], "children": [],
                    "bounds": {"x": 0.0, "y": 0.0, "width": 5.0, "height": 5.0}}]}}]}}),
        )
    }
}

fn blobs(hash: &str) -> Option<Vec<u8>> {
    let total = match hash {
        "sha256:a" => 4200,
        "sha256:b" => 4000,
        _ => return None,
    };
    Some(
        json!({"currency": "GBP", "total_cents": total})
            .to_string()
            .into_bytes(),
    )
}

fn diverge(a: &Trace, z: &Trace, periodic: &BTreeMap<String, Vec<String>>) -> DivergeResult {
    let (r, b) = (run("r9", RunOutcome::Fail), run("r7", RunOutcome::Pass));
    compare_with(
        Side {
            run: &r,
            events: &a.log.events,
        },
        Side {
            run: &b,
            events: &z.log.events,
        },
        &Options {
            periodic: Some(periodic),
            blob: Some(&blobs),
        },
    )
}

fn check(a: &Trace, z: &Trace) -> DivergeResult {
    diverge(a, z, &BTreeMap::new())
}

/// The checkout applying a discount code: the query, the pricing service's
/// answer, the cart's answer, the total on screen.
fn checkout(run: &str, rows: u64, body: &str, total: &str) -> Trace {
    let mut t = Trace::new(run);
    t.tap("Apply")
        .query(RULES, rows)
        .answer("service:cart", "POST", QUOTE, body)
        .answer("browser", "PUT", "http://shop.test/api/carts/1/code", body)
        .screen(total);
    t
}

#[test]
fn a_changed_total_names_the_service_call_and_the_query_behind_it() {
    let a = checkout("r9", 2, "sha256:a", "Total £42.00");
    let z = checkout("r7", 1, "sha256:b", "Total £40.00");
    let result = check(&a, &z);
    assert_eq!(result.outcome, DivergeOutcome::Diverged);
    // A moment's concurrent events are compared before its tap.
    assert_eq!(result.aligned, 1, "the clock");
    let first = result.first.unwrap();
    assert_eq!(first.kind, DivergenceKind::Changed);
    assert_eq!(first.process.as_deref(), Some("browser"));
    assert_eq!(first.event.unwrap().seq, 5);
    assert_eq!(first.counterpart.unwrap().seq, 5);
    let causes = first.causes.unwrap();
    let seqs: Vec<_> = causes
        .iter()
        .map(|c| (c.process.as_str(), c.seq, c.baseline_seq))
        .collect();
    assert_eq!(
        seqs,
        [
            ("browser", Some(4), Some(4)),
            ("service:cart", Some(3), Some(3)),
            ("service:pricing", Some(2), Some(2)),
        ]
    );
    assert_eq!(
        causes[1].line,
        format!("service:cart's POST {QUOTE}: response_body.total_cents is 4200, was 4000")
    );
    assert_eq!(
        causes[2].line,
        format!("service:pricing's query {RULES}: rows is 2, was 1")
    );
    assert!(
        first.line.starts_with("event 5 (tree): ") && first.line.contains("Total £42.00"),
        "{}",
        first.line
    );
    assert!(
        first
            .line
            .ends_with(&format!(" because {}", causes[2].line)),
        "{}",
        first.line
    );
    assert!(
        first.line.contains(&format!(" because {}", causes[1].line)),
        "{}",
        first.line
    );
}

#[test]
fn with_nothing_on_screen_the_report_starts_from_the_answer_the_client_got() {
    let build = |run: &str, rows, body: &str| {
        let mut t = Trace::new(run);
        t.tap("Apply").query(RULES, rows).answer(
            "spul",
            "POST",
            "http://127.0.0.1:4001/api/carts",
            body,
        );
        t
    };
    let first = check(&build("r9", 2, "sha256:a"), &build("r7", 1, "sha256:b"))
        .first
        .unwrap();
    assert_eq!(first.process.as_deref(), Some("spul"));
    assert_eq!(first.causes.unwrap().len(), 1);
}

#[test]
fn a_difference_that_stays_in_a_service_is_reported_itself() {
    let build = |run: &str, rows| {
        let mut t = Trace::new(run);
        t.tap("Apply").query(RULES, rows).screen("Total £40.00");
        t
    };
    let first = check(&build("r9", 2), &build("r7", 1)).first.unwrap();
    assert_eq!(first.process.as_deref(), Some("service:pricing"));
    assert_eq!(first.causes, None);
    assert_eq!(
        first.line,
        format!("event 2 (service): service:pricing's query {RULES}: rows is 2; the baseline r7 had 1 at event 2")
    );
}

#[test]
fn an_extra_call_and_a_missing_one_are_causes_too() {
    let mut a = Trace::new("r9");
    a.tap("Apply")
        .answer("service:cart", "POST", QUOTE, "sha256:a")
        .screen("Total £42.00");
    let mut z = Trace::new("r7");
    z.tap("Apply")
        .query(RULES, 1)
        .answer("service:cart", "POST", QUOTE, "sha256:b")
        .screen("Total £40.00");
    let causes = check(&a, &z).first.unwrap().causes.unwrap();
    assert_eq!(causes.len(), 2, "{causes:?}");
    assert_eq!((causes[1].seq, causes[1].baseline_seq), (None, Some(2)));
    assert_eq!(
        causes[1].line,
        format!("service:pricing's query {RULES} returning 1 row never happened")
    );
    let causes = check(&z, &a).first.unwrap().causes.unwrap();
    assert_eq!((causes[1].seq, causes[1].baseline_seq), (Some(2), None));
    assert_eq!(
        causes[1].line,
        format!("service:pricing's query {RULES} returning 1 row is new")
    );
}

#[test]
fn a_query_whose_text_changed_is_one_change() {
    let build = |run: &str, statement: &str, body: &str, total: &str| {
        let mut t = Trace::new(run);
        t.tap("Apply")
            .query(statement, 1)
            .answer("service:cart", "POST", QUOTE, body)
            .screen(total);
        t
    };
    let causes = check(
        &build("r9", "SELECT max(percent) FROM t", "sha256:a", "42"),
        &build("r7", "SELECT min(percent) FROM t", "sha256:b", "40"),
    )
    .first
    .unwrap()
    .causes
    .unwrap();
    assert_eq!(causes.len(), 2, "{causes:?}");
    assert_eq!((causes[1].seq, causes[1].baseline_seq), (Some(2), Some(2)));
}

#[test]
fn services_that_interleave_differently_are_the_same() {
    let mut a = Trace::new("r9");
    a.tap("Apply")
        .query("SELECT 1", 1)
        .query("SELECT 2", 1)
        .screen("40");
    let mut z = Trace::new("r7");
    z.tap("Apply")
        .query("SELECT 2", 1)
        .query("SELECT 1", 1)
        .screen("40");
    assert_eq!(check(&a, &z).outcome, DivergeOutcome::Same);
}

#[test]
fn an_earlier_action_that_matched_is_not_a_cause() {
    let build = |run: &str, rows, body: &str, total: &str| {
        let mut t = checkout(run, 1, "sha256:b", "Total £40.00");
        t.tap("Remove").query(RULES, rows).answer(
            "browser",
            "DELETE",
            "http://shop.test/api/carts/1/code",
            body,
        );
        t.screen(total);
        t
    };
    let first = check(
        &build("r9", 2, "sha256:a", "Total £42.00"),
        &build("r7", 1, "sha256:b", "Total £41.00"),
    )
    .first
    .unwrap();
    let causes = first.causes.unwrap();
    assert_eq!(
        causes.iter().map(|c| c.seq).collect::<Vec<_>>(),
        [Some(8), Some(7)]
    );
}

#[test]
fn spans_job_ids_durations_and_declared_periodic_jobs_take_no_part() {
    let job = |t: &mut Trace, name: &str, id: &str| {
        t.push(
            "service:cart",
            Stream::Service,
            json!({"kind": "job", "phase": "started", "queue": "jobs", "job": name, "id": id}),
        );
    };
    let mut a = Trace::new("r9");
    a.tap("Pay");
    job(&mut a, "order-email", "7");
    job(&mut a, "order-email-retry", "8");
    a.push(
        "service:pricing",
        Stream::Span,
        json!({"name": "SELECT", "kind": "client", "start_unix_nano": "1", "end_unix_nano": "2"}),
    );
    let mut z = Trace::new("r7");
    z.tap("Pay");
    job(&mut z, "order-email", "1");
    let names = |service: &str| {
        BTreeMap::from([(service.to_string(), vec!["order-email-retry".to_string()])])
    };
    assert_eq!(
        diverge(&a, &z, &names("cart")).outcome,
        DivergeOutcome::Same
    );
    // Another service's periodic work is not this one's.
    assert_eq!(
        diverge(&a, &z, &names("pricing")).outcome,
        DivergeOutcome::Diverged
    );
}

#[test]
fn a_run_from_before_events_had_origins_still_compares() {
    let mut a = Trace::new("r9");
    a.tap("Apply").screen("40");
    let mut z = Trace::new("r7");
    z.tap("Apply").screen("40");
    for e in &mut z.log.events {
        e.origin = None;
    }
    assert_eq!(check(&a, &z).outcome, DivergeOutcome::Same);
    // The process a service event happened in does count.
    let mut a = Trace::new("r9");
    a.tap("Apply").query("SELECT 1", 1);
    let mut z = Trace::new("r7");
    z.tap("Apply").query("SELECT 1", 1);
    z.log.events[2].origin = Some(Origin::process("service:cart"));
    assert_eq!(check(&a, &z).outcome, DivergeOutcome::Diverged);
}

#[test]
fn a_service_call_first_in_the_run_is_not_the_apps_origin() {
    let build = |run: &str, app: &str| {
        let mut t = Trace::new(run);
        t.tap("Apply")
            .answer("service:cart", "POST", QUOTE, "sha256:a")
            .answer("browser", "GET", &format!("{app}/api"), "sha256:a");
        t
    };
    assert_eq!(
        check(
            &build("r9", "http://127.0.0.1:5000"),
            &build("r7", "http://127.0.0.1:6000")
        )
        .outcome,
        DivergeOutcome::Same
    );
}

#[test]
fn many_causes_are_capped_and_the_line_keeps_the_deepest() {
    let build = |run: &str, rows, total: &str| {
        let mut t = Trace::new(run);
        t.tap("Apply");
        for i in 0..100 {
            t.query(&format!("SELECT {i} FROM a_table_with_a_long_name"), rows);
        }
        t.screen(total);
        t
    };
    let first = check(&build("r9", 2, "42"), &build("r7", 1, "40"))
        .first
        .unwrap();
    let causes = first.causes.unwrap();
    assert_eq!(causes.len(), 32);
    assert_eq!(causes[0].seq, Some(101));
    assert_eq!(causes[31].seq, Some(2));
    assert!(first.line.chars().count() <= 700, "{}", first.line);
    assert!(first.line.ends_with(&causes[31].line), "{}", first.line);
    assert!(first.line.contains(" more, "), "{}", first.line);
}

#[test]
fn a_browser_event_that_differs_first_is_reported_as_before() {
    let mut a = Trace::new("r9");
    a.tap("Apply").screen("42").query(RULES, 1);
    let mut z = Trace::new("r7");
    z.tap("Apply").screen("40").query(RULES, 1);
    let (r, b) = (run("r9", RunOutcome::Fail), run("r7", RunOutcome::Pass));
    let first = compare(
        Side {
            run: &r,
            events: &a.log.events,
        },
        Side {
            run: &b,
            events: &z.log.events,
        },
    )
    .first
    .unwrap();
    assert_eq!(first.event.unwrap().seq, 2);
    assert_eq!(first.process.as_deref(), Some("browser"));
    assert_eq!(first.causes, None);
    assert!(!first.line.contains("because"), "{}", first.line);
}

/// Taps `name` and shows `total`, with the query the pricing service runs.
fn step(t: &mut Trace, name: &str, statement: &str, total: &str) {
    t.tap(name).query(statement, 1).screen(total);
}

#[test]
fn an_action_only_one_run_has_is_reported_itself() {
    let mut a = Trace::new("r9");
    step(&mut a, "A", "SELECT a", "a");
    step(&mut a, "B", "SELECT b", "b");
    step(&mut a, "C", "SELECT c", "c");
    let mut z = Trace::new("r7");
    step(&mut z, "A", "SELECT a", "a");
    step(&mut z, "C", "SELECT c", "c");
    let first = check(&a, &z).first.unwrap();
    assert_eq!(first.kind, DivergenceKind::Extra, "{}", first.line);
    assert_eq!(first.event.unwrap().body["name"], "B");
    assert_eq!((first.counterpart, first.causes), (None, None));
    let first = check(&z, &a).first.unwrap();
    assert_eq!(first.kind, DivergenceKind::Missing, "{}", first.line);
    assert_eq!(first.counterpart.unwrap().body["name"], "B");
    assert_eq!((first.event, first.causes), (None, None));
}

#[test]
fn a_query_that_never_happened_is_followed_from_the_run_that_lacks_it() {
    let build = |run: &str, queried: bool, body: &str, total: &str| {
        let mut t = Trace::new(run);
        t.tap("Apply");
        if queried {
            t.query(RULES, 1);
        }
        t.answer("browser", "PUT", "http://shop.test/api/code", body)
            .screen(total);
        t
    };
    let (with, without) = (
        build("r7", true, "sha256:b", "40"),
        build("r9", false, "sha256:a", "42"),
    );
    for (run, baseline) in [(&without, &with), (&with, &without)] {
        let first = check(run, baseline).first.unwrap();
        assert_eq!(first.kind, DivergenceKind::Changed, "{}", first.line);
        let causes = first.causes.unwrap();
        assert_eq!(causes.len(), 2, "{causes:?}");
        assert_eq!(causes[1].process, "service:pricing");
    }
}

#[test]
fn a_query_recorded_after_the_answer_it_led_to_is_still_a_cause() {
    let build = |run: &str, rows, body: &str, screen: Option<&str>| {
        let mut t = Trace::new(run);
        t.tap("Apply")
            .answer("browser", "PUT", "http://shop.test/api/code", body);
        t.query(RULES, rows);
        if let Some(total) = screen {
            t.screen(total);
        }
        t
    };
    for (now, before, seqs) in [
        (Some("42"), Some("40"), vec![Some(3), Some(2)]),
        (None, None, vec![Some(3)]),
    ] {
        let first = check(
            &build("r9", 2, "sha256:a", now),
            &build("r7", 1, "sha256:b", before),
        )
        .first
        .unwrap();
        let causes = first.causes.unwrap();
        assert_eq!(causes.iter().map(|c| c.seq).collect::<Vec<_>>(), seqs);
    }
}

#[test]
fn a_service_event_between_two_trees_of_a_moment_does_not_count() {
    let mut a = Trace::new("r9");
    a.tap("Apply")
        .screen("Loading")
        .query(RULES, 1)
        .screen("40");
    let mut z = Trace::new("r7");
    z.tap("Apply")
        .query(RULES, 1)
        .screen("Loading")
        .screen("40");
    let result = check(&a, &z);
    assert_eq!(result.outcome, DivergeOutcome::Same, "{:?}", result.first);
}

#[test]
fn frames_are_those_around_the_reported_event_in_both_runs() {
    let build = |run: &str, rows, toast: bool| {
        let mut t = Trace::new(run);
        t.tap("Apply").query(RULES, rows);
        t.push(
            "browser",
            Stream::Frame,
            json!({"blob": "sha256:early", "media_type": "image/png"}),
        );
        t.t += 5;
        t.answer("browser", "GET", "http://shop.test/api/toast", "sha256:x");
        t.push(
            "browser",
            Stream::Frame,
            json!({"blob": "sha256:late", "media_type": "image/png"}),
        );
        if toast {
            t.screen("Saved");
        }
        t
    };
    let first = check(&build("r9", 2, false), &build("r7", 1, true))
        .first
        .unwrap();
    assert_eq!(first.kind, DivergenceKind::Missing);
    let blob = |f: Option<spul_protocol::protocol::FrameRef>| f.map(|f| f.blob);
    assert_eq!(blob(first.frames.after).as_deref(), Some("sha256:late"));
    assert_eq!(
        blob(first.frames.baseline_before).as_deref(),
        Some("sha256:late")
    );
}

#[test]
fn a_long_trace_that_differs_throughout_is_followed_quickly() {
    let build = |run: &str, rows| {
        let mut t = Trace::new(run);
        t.tap("Apply");
        for i in 0..20_000 {
            t.query(&format!("SELECT {i}"), rows);
        }
        t.screen(run);
        t
    };
    let (a, z) = (build("r9", 2), build("r7", 1));
    let started = std::time::Instant::now();
    let first = check(&a, &z).first.unwrap();
    assert!(
        started.elapsed().as_secs() < 10,
        "took {:?}",
        started.elapsed()
    );
    assert!(first.line.contains(" and 19"), "{}", first.line);
}

#[test]
fn a_node_that_changed_is_named_by_what_it_is_before_where_it_is() {
    let build = |run: &str, name: &str, width: f64| {
        let mut t = Trace::new(run);
        t.tap("Pay").screen(name);
        let node = &mut t.log.events[2].body["diff"]["ops"][0]["node"]["children"][0];
        node["bounds"]["width"] = json!(width);
        t
    };
    let line = |a: &Trace, z: &Trace| check(a, z).first.unwrap().line;
    let paid = build("r7", "Paid", 28.5);
    assert_eq!(
        line(&build("r9", "Declined", 57.75), &paid),
        "event 2 (tree): tree.children[0].name is \"Declined\"; \
         the baseline r7 had \"Paid\" at event 2"
    );
    // Only its place changed.
    assert_eq!(
        line(&build("r9", "Paid", 30.0), &paid),
        "event 2 (tree): tree.children[0].bounds.width is 30.0; \
         the baseline r7 had 28.5 at event 2"
    );
}

#[test]
fn the_line_says_a_cause_that_happened_twice_only_once() {
    // The cart asks pricing for the quote twice while it applies the code.
    let twice = |run: &str, rows: u64, body: &str, total: &str| {
        let mut t = Trace::new(run);
        t.tap("Apply");
        for _ in 0..2 {
            t.query(RULES, rows)
                .answer("service:cart", "POST", QUOTE, body);
        }
        t.screen(total);
        t
    };
    let a = twice("r9", 2, "sha256:a", "Total £42.00");
    let z = twice("r7", 1, "sha256:b", "Total £40.00");
    let first = check(&a, &z).first.unwrap();
    let causes = first.causes.unwrap();
    assert_eq!(causes.len(), 4, "each is still listed");
    assert_eq!(causes[0].line, causes[2].line);
    assert!(
        first.line.ends_with(&format!(
            ", because {}, because {}",
            causes[0].line, causes[1].line
        )),
        "{}",
        first.line
    );
    assert_eq!(first.line.matches(", because ").count(), 2);
}

/// A step of a request that the pricing service is asked.
fn asked(t: &mut Trace, phase: &str, method: &str, path: &str) {
    let body = json!({"kind": "request", "phase": phase, "method": method, "path": path});
    t.push("service:pricing", Stream::Service, body);
}

/// Gives every event of the run the span of its action, as each request
/// that an action makes has.
fn in_one_span(t: &mut Trace) {
    for e in &mut t.log.events {
        if let Some(origin) = &mut e.origin {
            origin.span_id = Some(format!("{}-span", t.log.run));
        }
    }
}

/// A shop whose one server answers the page: only its query differs.
fn basket(run: &str, statement: &str, rows: u64, total: &str) -> Trace {
    let mut t = Trace::new(run);
    t.tap("Apply");
    asked(&mut t, "received", "POST", "/basket");
    asked(&mut t, "received", "GET", "/logo.svg");
    asked(&mut t, "answered", "GET", "/logo.svg");
    t.query(statement, rows);
    asked(&mut t, "answered", "POST", "/basket");
    t.screen(total);
    in_one_span(&mut t);
    t
}

#[test]
fn a_query_says_which_request_it_was_for() {
    let a = basket("r9", RULES, 2, "Total £42.00");
    let z = basket("r7", RULES, 1, "Total £40.00");
    let causes = check(&a, &z).first.unwrap().causes.unwrap();
    assert_eq!(causes.len(), 1, "{causes:?}");
    assert_eq!(
        causes[0].line,
        format!("service:pricing's query {RULES} while it answered POST /basket: rows is 2, was 1")
    );
}

#[test]
fn a_request_among_the_causes_is_not_said_again_by_its_query() {
    let build = |run: &str, rows: u64, body: &str, total: &str| {
        let mut t = basket(run, RULES, rows, total);
        let screen = t.log.events.pop().unwrap();
        t.answer("browser", "POST", "http://pricing/basket", body);
        t.push("browser", Stream::Tree, screen.body);
        in_one_span(&mut t);
        t
    };
    let a = build("r9", 2, "sha256:a", "Total £42.00");
    let z = build("r7", 1, "sha256:b", "Total £40.00");
    let causes = check(&a, &z).first.unwrap().causes.unwrap();
    assert_eq!(causes.len(), 2, "{causes:?}");
    assert_eq!(
        causes[1].line,
        format!("service:pricing's query {RULES}: rows is 2, was 1")
    );
}

#[test]
fn a_long_text_is_shown_where_it_differs() {
    let ordered = |by: &str| {
        let columns =
            r#""discounts"."id", "discounts"."code", "discounts"."minimum", "discounts"."percent""#;
        format!(
            r#"SELECT {columns} FROM "discounts" WHERE "discounts"."code" = $1 ORDER BY "discounts"."minimum" {by} LIMIT $2"#
        )
    };
    let a = basket("r9", &ordered("ASC"), 1, "Total £42.00");
    let z = basket("r7", &ordered("DESC"), 1, "Total £40.00");
    let causes = check(&a, &z).first.unwrap().causes.unwrap();
    let line = &causes[0].line;
    assert!(
        line.contains("while it answered POST /basket: statement is \"…")
            && line.contains("ASC LIMIT $2\", was \"…")
            && line.ends_with("DESC LIMIT $2\""),
        "{line}"
    );

    // The screen can be the same: then the query is what differs first.
    let z = basket("r7", &ordered("DESC"), 1, "Total £42.00");
    let line = check(&a, &z).first.unwrap().line;
    assert!(
        line.starts_with("event 5 (service): service:pricing's query SELECT ")
            && line.contains("… while it answered POST /basket: statement is \"…")
            && line.contains("ASC LIMIT $2\"; the baseline r7 had \"…")
            && line.ends_with("DESC LIMIT $2\" at event 5"),
        "{line}"
    );
}

#[test]
fn a_text_with_many_quotes_is_shown_where_it_differs() {
    let ordered = |by: &str| {
        format!(r#"SELECT "a"."b","a"."c","a"."d","a"."e","a"."f","a"."g","a"."h" {by}"#)
    };
    let a = basket("r9", &ordered("ASC"), 1, "Total £42.00");
    let z = basket("r7", &ordered("DESC"), 1, "Total £40.00");
    let line = check(&a, &z).first.unwrap().line;
    assert!(line.contains(" ASC\", was "), "{line}");
    assert!(line.ends_with(" DESC\""), "{line}");
}

#[test]
fn a_query_made_while_two_requests_are_answered_names_neither() {
    let build = |run: &str, rows: u64, total: &str| {
        let mut t = Trace::new(run);
        t.tap("Apply");
        asked(&mut t, "received", "POST", "/basket");
        asked(&mut t, "received", "GET", "/banner");
        t.query(RULES, rows);
        asked(&mut t, "answered", "GET", "/banner");
        asked(&mut t, "answered", "POST", "/basket");
        t.screen(total);
        in_one_span(&mut t);
        t
    };
    let a = build("r9", 2, "Total £42.00");
    let z = build("r7", 1, "Total £40.00");
    let causes = check(&a, &z).first.unwrap().causes.unwrap();
    assert_eq!(
        causes[0].line,
        format!("service:pricing's query {RULES}: rows is 2, was 1")
    );
}

#[test]
fn another_request_that_differs_does_not_silence_a_query() {
    let build = |run: &str, rows: u64, body: &str, total: &str| {
        let mut t = basket(run, RULES, rows, total);
        let screen = t.log.events.pop().unwrap();
        t.answer("browser", "GET", "http://pricing/banner", body);
        t.push("browser", Stream::Tree, screen.body);
        in_one_span(&mut t);
        t
    };
    let a = build("r9", 2, "sha256:a", "Total £42.00");
    let z = build("r7", 1, "sha256:b", "Total £40.00");
    let line = check(&a, &z).first.unwrap().line;
    assert!(line.contains(" while it answered POST /basket: "), "{line}");
}

#[test]
fn two_requests_that_differ_in_their_query_are_told_apart() {
    let build = |run: &str, rows: u64, total: &str| {
        let mut t = Trace::new(run);
        t.tap("Apply");
        asked(&mut t, "received", "GET", "/items?page=1");
        asked(&mut t, "received", "GET", "/items?page=2");
        asked(&mut t, "answered", "GET", "/items?page=2");
        t.query(RULES, rows);
        asked(&mut t, "answered", "GET", "/items?page=1");
        t.screen(total);
        in_one_span(&mut t);
        t
    };
    let a = build("r9", 2, "Total £42.00");
    let z = build("r7", 1, "Total £40.00");
    let line = check(&a, &z).first.unwrap().line;
    assert!(
        line.contains(" while it answered GET /items?page=1: "),
        "{line}"
    );
}

/// A service's own work, such as a queue's look for lost jobs, which no
/// action asked for.
fn background(t: &mut Trace, statement: &str, rows: u64) {
    t.query(statement, rows);
    let e = t.log.events.last_mut().unwrap();
    e.cause = None;
    e.origin = Some(Origin::process("service:pricing"));
}

/// One tap, with a service's own query standing after as many of the four
/// other events as `at` says.
fn tap_with_background(run: &str, at: usize, statement: &str, total: &str) -> Trace {
    let mut t = Trace::new(run);
    t.tap("Apply");
    for step in 0..=4 {
        if step == at {
            background(&mut t, statement, 0);
        }
        match step {
            0 => t.query("SELECT 1", 1),
            1 => t.query("SELECT 2", 1),
            2 => t.screen("Working"),
            3 => t.screen(total),
            _ => &mut t,
        };
    }
    t
}

const LOST_JOBS: &str = "SELECT id FROM jobs WHERE lost";

#[test]
fn a_services_own_work_can_stand_anywhere_in_a_moment() {
    let a = tap_with_background("r9", 1, LOST_JOBS, "40");
    for at in 0..=4 {
        let z = tap_with_background("r7", at, LOST_JOBS, "40");
        let result = check(&a, &z);
        assert_eq!(result.outcome, DivergeOutcome::Same, "{at}: {result:?}");
    }
}

#[test]
fn what_an_action_did_is_reported_before_a_services_own_work() {
    // Nothing but the screen and the service's own query differ, so no trace
    // leads from the one to the other.
    let build = |run: &str, own: &str, total: &str| {
        let mut t = Trace::new(run);
        t.tap("Apply");
        background(&mut t, own, 0);
        t.screen(total);
        t
    };
    let a = build("r9", "SELECT id FROM jobs", "42");
    let z = build("r7", LOST_JOBS, "40");
    let first = check(&a, &z).first.expect("a divergence");
    assert_eq!(first.process.as_deref(), Some("browser"), "{first:?}");
}

#[test]
fn a_services_own_call_keeps_no_two_trees_apart() {
    let build = |run: &str, early: bool| {
        let mut t = Trace::new(run);
        t.tap("Apply");
        for screen in ["Working", "40"] {
            if (screen == "Working") == early {
                t.answer("service:pricing", "GET", "http://hook.test/", "sha256:a");
                let e = t.log.events.last_mut().unwrap();
                e.cause = None;
                e.origin = Some(Origin::process("service:pricing"));
            }
            t.screen(screen);
        }
        t
    };
    let result = check(&build("r9", false), &build("r7", true));
    assert_eq!(result.outcome, DivergeOutcome::Same, "{result:?}");
}

#[test]
fn a_services_own_work_does_not_move_the_frames() {
    let build = |run: &str, last: bool| {
        let mut t = Trace::new(run);
        t.tap("Apply");
        background(&mut t, LOST_JOBS, 0);
        t.push("spul", Stream::Frame, json!({"blob": "sha256:early"}));
        t.query("SELECT 1", 1);
        t.screen("40");
        t.push("spul", Stream::Frame, json!({"blob": "sha256:late"}));
        if last {
            t.push("browser", Stream::Log, json!({"text": "done"}));
        }
        t
    };
    let first = check(&build("r9", false), &build("r7", true))
        .first
        .unwrap();
    let blob = |f: Option<FrameRef>| f.map(|f| f.blob);
    assert_eq!(
        blob(first.frames.before).as_deref(),
        Some("sha256:late"),
        "{:?}",
        first.line
    );
    assert_eq!(blob(first.frames.after), None);
}

#[test]
fn a_services_own_work_still_counts() {
    let a = tap_with_background("r9", 0, "SELECT id FROM jobs", "40");
    let z = tap_with_background("r7", 3, LOST_JOBS, "40");
    let first = check(&a, &z).first.expect("a divergence");
    assert_eq!(first.process.as_deref(), Some("service:pricing"));
    assert_eq!(first.event.map(|e| e.seq), Some(2));

    // At another moment, it is another event.
    let mut a = Trace::new("r9");
    a.tap("Apply").screen("40");
    background(&mut a, LOST_JOBS, 0);
    a.tap("Pay").screen("Paid");
    let mut z = Trace::new("r7");
    z.tap("Apply").screen("40");
    z.tap("Pay").screen("Paid");
    background(&mut z, LOST_JOBS, 0);
    assert_eq!(check(&a, &z).outcome, DivergeOutcome::Diverged);
}
