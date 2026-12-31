mod common;

use common::{hash, run, Log};
use serde_json::json;
use spul_diverge::{compare, Side};
use spul_protocol::{
    protocol::{DivergeOutcome, DivergenceKind, FrameRef},
    timeline::{Run, RunOutcome, Stream},
};

fn sides<'a>(r: &'a Run, a: &'a Log, b: &'a Run, z: &'a Log) -> (Side<'a>, Side<'a>) {
    (
        Side {
            run: r,
            events: &a.events,
        },
        Side {
            run: b,
            events: &z.events,
        },
    )
}

fn pair() -> (Run, Run) {
    (run("r9", RunOutcome::Fail), run("r7", RunOutcome::Pass))
}

#[test]
fn equal_timelines_are_the_same_apart_from_seq_t_run_and_cause() {
    let (r, b) = pair();
    let mut a = Log::new("r9", 7);
    a.action("Save")
        .tree("saved")
        .response("17", "https://x.test/api", 200);
    let mut z = Log::new("r7", 99);
    z.action("Save")
        .tree("saved")
        .response("4", "https://x.test/api", 200);
    // A different request id, duration and cache flag still match.
    z.events[2].body["duration_ms"] = json!(1.0);
    z.events[2].body["from_cache"] = json!(true);
    let (x, y) = sides(&r, &a, &b, &z);
    let result = compare(x, y);
    assert_eq!(result.run, "r9");
    assert_eq!(result.baseline, "r7");
    assert_eq!(result.outcome, DivergeOutcome::Same);
    assert_eq!(result.aligned, 3);
    assert_eq!(result.first, None);
    assert_eq!(result.nondeterminism, None);
}

#[test]
fn frames_periodic_polls_and_escaped_clocks_take_no_part() {
    let (r, b) = pair();
    let mut a = Log::new("r9", 0);
    a.frame(&hash('1'))
        .action("Save")
        .push(
            Stream::Network,
            json!({"phase": "request", "request": "1", "method": "GET",
                "url": "https://x.test/poll", "periodic": true}),
        )
        .push(
            Stream::Clock,
            json!({"kind": "escaped", "api": "Worker setTimeout"}),
        )
        .tree("saved");
    let mut z = Log::new("r7", 0);
    z.action("Save").frame(&hash('2')).tree("saved");
    let (x, y) = sides(&r, &a, &b, &z);
    let result = compare(x, y);
    assert_eq!(result.outcome, DivergeOutcome::Same);
    assert_eq!(result.aligned, 2);
}

#[test]
fn a_changed_event_is_named_with_its_counterpart_and_the_frames_around_it() {
    let (r, b) = pair();
    let mut a = Log::new("r9", 0);
    a.action("Save")
        .frame(&hash('1'))
        .tree("passed")
        .frame(&hash('2'))
        .action("Close");
    let mut z = Log::new("r7", 0);
    z.action("Save")
        .frame(&hash('1'))
        .tree("failed")
        .frame(&hash('3'))
        .action("Close");
    let (x, y) = sides(&r, &a, &b, &z);
    let result = compare(x, y);
    assert_eq!(result.outcome, DivergeOutcome::Diverged);
    assert_eq!(result.aligned, 1);
    let first = result.first.expect("a divergence");
    assert_eq!(first.kind, DivergenceKind::Changed);
    assert_eq!(first.event.as_ref().map(|e| e.seq), Some(2));
    assert_eq!(first.event.as_ref().map(|e| e.run.as_str()), Some("r9"));
    assert_eq!(
        first.counterpart.as_ref().map(|e| e.run.as_str()),
        Some("r7")
    );
    let f = |run: &str, seq, c| {
        Some(FrameRef {
            run: run.into(),
            seq,
            blob: hash(c),
            handle: None,
        })
    };
    assert_eq!(first.frames.before, f("r9", 1, '1'));
    assert_eq!(first.frames.after, f("r9", 3, '2'));
    assert_eq!(first.frames.baseline_before, f("r7", 1, '1'));
    assert_eq!(first.frames.baseline_after, f("r7", 3, '3'));
    assert_eq!(
        first.line,
        "event 2 (tree): diff.ops[0].fields.name is \"passed\"; \
         the baseline r7 had \"failed\" at event 2"
    );
}

#[test]
fn a_changed_response_names_its_request_and_the_field_that_differs() {
    let (r, b) = pair();
    let mut a = Log::new("r9", 0);
    a.response("3", "https://x.test/api/runs", 500);
    let mut z = Log::new("r7", 0);
    z.response("8", "https://x.test/api/runs", 200);
    let (x, y) = sides(&r, &a, &b, &z);
    let first = compare(x, y).first.expect("a divergence");
    assert_eq!(first.kind, DivergenceKind::Changed);
    assert_eq!(
        first.line,
        "event 0 (network): GET https://x.test/api/runs: status is 500; \
         the baseline r7 had 200 at event 0"
    );
}

#[test]
fn a_changed_blob_hash_is_a_changed_event() {
    let (r, b) = pair();
    let mut a = Log::new("r9", 0);
    a.push(
        Stream::Tree,
        json!({"blob": hash('a'), "media_type": "application/json"}),
    );
    let mut z = Log::new("r7", 0);
    z.push(
        Stream::Tree,
        json!({"blob": hash('b'), "media_type": "application/json"}),
    );
    let (x, y) = sides(&r, &a, &b, &z);
    let first = compare(x, y).first.expect("a divergence");
    assert_eq!(first.kind, DivergenceKind::Changed);
}

#[test]
fn an_event_only_this_run_has_is_extra_and_the_walk_resyncs_after_it() {
    let (r, b) = pair();
    let mut a = Log::new("r9", 0);
    a.action("Save")
        .push(
            Stream::Network,
            json!({"phase": "refused", "request": "31", "method": "GET",
                "url": "https://api.example.com/v1/me"}),
        )
        .tree("saved");
    let mut z = Log::new("r7", 0);
    z.action("Save").tree("saved");
    let (x, y) = sides(&r, &a, &b, &z);
    let result = compare(x, y);
    assert_eq!(result.aligned, 1);
    let first = result.first.expect("a divergence");
    assert_eq!(first.kind, DivergenceKind::Extra);
    assert_eq!(first.event.as_ref().map(|e| e.seq), Some(1));
    assert_eq!(first.counterpart, None);
    assert_eq!(
        first.line,
        "event 1 (network): GET https://api.example.com/v1/me was refused; \
         the baseline r7 never made it"
    );
}

#[test]
fn a_line_says_which_key_was_pressed() {
    let (r, b) = pair();
    let mut a = Log::new("r9", 0);
    a.action("Save");
    let mut z = Log::new("r7", 0);
    z.action("Save").push(
        Stream::Action,
        json!({"intent": "press", "key": "Enter", "role": "textbox", "name": "Search"}),
    );
    let (x, y) = sides(&r, &a, &b, &z);
    let first = compare(x, y).first.expect("a divergence");
    assert!(
        first.line.ends_with("press Enter on textbox \"Search\""),
        "{}",
        first.line
    );
}

#[test]
fn a_line_says_how_something_was_tapped() {
    let (r, b) = pair();
    let mut a = Log::new("r9", 0);
    a.action("Save");
    let mut z = Log::new("r7", 0);
    z.action("Save").push(
        Stream::Action,
        json!({"intent": "tap", "role": "row", "name": "Oak",
            "times": 2, "button": "right", "holding": ["Control", "Shift"],
            "answers": ["Elm", true, false]}),
    );
    let (x, y) = sides(&r, &a, &b, &z);
    let first = compare(x, y).first.expect("a divergence");
    let said = "tap row \"Oak\" twice with the right button holding Control+Shift \
                answering \"Elm\", OK, Cancel";
    assert!(first.line.ends_with(said), "{}", first.line);
}

#[test]
fn a_line_says_where_something_was_dragged() {
    let (r, b) = pair();
    let mut a = Log::new("r9", 0);
    a.action("Save");
    let mut z = Log::new("r7", 0);
    z.action("Save").push(
        Stream::Action,
        json!({"intent": "drag", "role": "listitem", "name": "Write",
            "to": {"role": "list", "name": "Done"}}),
    );
    let (x, y) = sides(&r, &a, &b, &z);
    let first = compare(x, y).first.expect("a divergence");
    assert!(
        first
            .line
            .ends_with("drag listitem \"Write\" to list \"Done\""),
        "{}",
        first.line
    );
}

#[test]
fn an_event_only_the_baseline_has_is_missing() {
    let (r, b) = pair();
    let mut a = Log::new("r9", 0);
    a.action("Save").tree("saved");
    let mut z = Log::new("r7", 0);
    z.action("Save").action("Confirm").tree("saved");
    let (x, y) = sides(&r, &a, &b, &z);
    let first = compare(x, y).first.expect("a divergence");
    assert_eq!(first.kind, DivergenceKind::Missing);
    assert_eq!(first.event, None);
    assert_eq!(first.counterpart.as_ref().map(|e| e.seq), Some(1));
    assert_eq!(
        first.line,
        "r9 never had the baseline r7's event 1 (action): tap button \"Confirm\""
    );
}

#[test]
fn a_run_that_stops_early_is_missing_the_rest_and_one_that_goes_on_is_extra() {
    let (r, b) = pair();
    let mut short = Log::new("r9", 0);
    short.action("Save").frame(&hash('1'));
    let mut long = Log::new("r7", 0);
    long.action("Save").action("Close").frame(&hash('2'));
    let (x, y) = sides(&r, &short, &b, &long);
    let first = compare(x, y).first.expect("a divergence");
    assert_eq!(first.kind, DivergenceKind::Missing);
    // Nothing comes after the end of the run.
    assert_eq!(first.frames.before.map(|f| f.seq), Some(1));
    assert_eq!(first.frames.after, None);
    assert_eq!(first.frames.baseline_after.map(|f| f.seq), Some(2));

    let mut short = Log::new("r7", 0);
    short.action("Save");
    let mut long = Log::new("r9", 0);
    long.action("Save").action("Close");
    let (x, y) = sides(&r, &long, &b, &short);
    let result = compare(x, y);
    assert_eq!(result.aligned, 1);
    assert_eq!(result.first.map(|f| f.kind), Some(DivergenceKind::Extra));
}

#[test]
fn same_inputs_needs_both_dep_hashes_and_equal_ones() {
    let (mut r, mut b) = pair();
    let (a, z) = (Log::new("r9", 0), Log::new("r7", 0));
    assert!(!compare(sides(&r, &a, &b, &z).0, sides(&r, &a, &b, &z).1).same_inputs);
    r.dep_hash = Some(hash('d'));
    assert!(!compare(sides(&r, &a, &b, &z).0, sides(&r, &a, &b, &z).1).same_inputs);
    b.dep_hash = Some(hash('e'));
    assert!(!compare(sides(&r, &a, &b, &z).0, sides(&r, &a, &b, &z).1).same_inputs);
    b.dep_hash = Some(hash('d'));
    assert!(compare(sides(&r, &a, &b, &z).0, sides(&r, &a, &b, &z).1).same_inputs);
}

fn flaky(r: &mut Run, b: &mut Run) {
    r.dep_hash = Some(hash('d'));
    b.dep_hash = Some(hash('d'));
}

#[test]
fn same_inputs_with_another_outcome_names_a_differing_request_as_escaped() {
    let (mut r, mut b) = pair();
    flaky(&mut r, &mut b);
    let mut a = Log::new("r9", 0);
    a.action("Save").push(
        Stream::Network,
        json!({"phase": "refused", "request": "31", "method": "GET",
            "url": "https://api.example.com/v1/me"}),
    );
    let mut z = Log::new("r7", 0);
    z.action("Save");
    let (x, y) = sides(&r, &a, &b, &z);
    let result = compare(x, y);
    assert!(result.same_inputs);
    assert_eq!(
        result.nondeterminism.and_then(|n| n.escaped).as_deref(),
        Some("network GET https://api.example.com/v1/me")
    );
}

/// The world gave the answer, so nothing escaped there.
#[test]
fn an_answer_that_a_fault_gave_did_not_escape() {
    let (mut r, mut b) = pair();
    flaky(&mut r, &mut b);
    let given = |run: &str, status: u16| {
        let mut log = Log::new(run, 0);
        log.action("Save").push(
            Stream::Network,
            json!({"phase": "response", "request": "31", "method": "GET",
                "url": "http://cart/1", "status": status,
                "faults": [{"kind": "answer", "index": 0}]}),
        );
        log
    };
    let (a, z) = (given("r9", 503), given("r7", 502));
    let (x, y) = sides(&r, &a, &b, &z);
    let result = compare(x, y);
    assert!(result.same_inputs);
    assert_eq!(result.nondeterminism.and_then(|n| n.escaped), None);
}

#[test]
fn same_inputs_with_another_outcome_names_an_escaped_clock_source() {
    let (mut r, mut b) = pair();
    flaky(&mut r, &mut b);
    let mut a = Log::new("r9", 0);
    a.push(
        Stream::Clock,
        json!({"kind": "escaped", "api": "Worker setTimeout"}),
    )
    .tree("failed");
    let mut z = Log::new("r7", 0);
    z.tree("passed");
    let (x, y) = sides(&r, &a, &b, &z);
    let result = compare(x, y);
    assert_eq!(
        result.nondeterminism.and_then(|n| n.escaped).as_deref(),
        Some("clock Worker setTimeout")
    );
}

#[test]
fn same_inputs_with_another_outcome_names_a_pass_through_request() {
    let (mut r, mut b) = pair();
    flaky(&mut r, &mut b);
    let mut a = Log::new("r9", 0);
    a.push(
        Stream::Network,
        json!({"phase": "response", "request": "2", "method": "POST",
            "url": "https://live.test/rpc", "status": 200,
            "answered_by": {"kind": "pass_through", "host": "live.test"}}),
    )
    .tree("failed");
    let mut z = Log::new("r7", 0);
    z.push(Stream::Network, a.events[0].body.clone())
        .tree("passed");
    let (x, y) = sides(&r, &a, &b, &z);
    let result = compare(x, y);
    assert_eq!(
        result.nondeterminism.and_then(|n| n.escaped).as_deref(),
        Some("network POST https://live.test/rpc")
    );
}

#[test]
fn same_inputs_with_another_outcome_and_no_known_source_still_says_so() {
    let (mut r, mut b) = pair();
    flaky(&mut r, &mut b);
    let mut a = Log::new("r9", 0);
    a.tree("failed");
    let mut z = Log::new("r7", 0);
    z.tree("passed");
    let (x, y) = sides(&r, &a, &b, &z);
    let result = compare(x, y);
    let n = result.nondeterminism.expect("nondeterminism");
    assert_eq!(n.escaped, None);
}

#[test]
fn no_nondeterminism_without_same_inputs_or_without_another_outcome() {
    let (mut r, mut b) = pair();
    let mut a = Log::new("r9", 0);
    a.tree("failed");
    let mut z = Log::new("r7", 0);
    z.tree("passed");
    // Different inputs: the change explains the difference.
    let (x, y) = sides(&r, &a, &b, &z);
    assert_eq!(compare(x, y).nondeterminism, None);
    // Same inputs, same outcome: nothing to explain.
    flaky(&mut r, &mut b);
    r.outcome = RunOutcome::Pass;
    let (x, y) = sides(&r, &a, &b, &z);
    assert_eq!(compare(x, y).nondeterminism, None);
}

#[test]
fn long_values_are_cut_so_the_line_stays_one_short_line() {
    let (r, b) = pair();
    let mut a = Log::new("r9", 0);
    a.push(Stream::Log, json!({"text": "x".repeat(5000)}));
    let mut z = Log::new("r7", 0);
    z.push(Stream::Log, json!({"text": "y\n".repeat(5000)}));
    let (x, y) = sides(&r, &a, &b, &z);
    let line = compare(x, y).first.expect("a divergence").line;
    assert!(line.len() < 400, "{line}");
    assert!(!line.contains('\n'), "{line}");
}

#[test]
fn long_urls_and_deep_paths_are_cut_too() {
    let (r, b) = pair();
    let url = format!("https://x.test/{}", "é".repeat(10_000));
    let mut a = Log::new("r9", 0);
    a.response("1", &url, 500);
    let mut z = Log::new("r7", 0);
    z.response("2", &url, 200);
    let (x, y) = sides(&r, &a, &b, &z);
    let line = compare(x, y).first.expect("a divergence").line;
    assert!(line.chars().count() <= 300, "{line}");

    let deep = |leaf: &str| {
        let mut v = json!(leaf);
        for _ in 0..500 {
            v = json!({ "k".repeat(20): v });
        }
        v
    };
    let mut a = Log::new("r9", 0);
    a.push(Stream::Log, deep("a"));
    let mut z = Log::new("r7", 0);
    z.push(Stream::Log, deep("b"));
    let (x, y) = sides(&r, &a, &b, &z);
    let line = compare(x, y).first.expect("a divergence").line;
    assert!(line.chars().count() <= 300, "{line}");
}

#[test]
fn a_changed_response_body_hash_is_a_changed_event() {
    let (r, b) = pair();
    let mut a = Log::new("r9", 0);
    a.response("1", "https://x.test/api", 200);
    a.events[0].body["response_body"] = json!(hash('a'));
    let mut z = Log::new("r7", 0);
    z.response("2", "https://x.test/api", 200);
    z.events[0].body["response_body"] = json!(hash('b'));
    let (x, y) = sides(&r, &a, &b, &z);
    let first = compare(x, y).first.expect("a divergence");
    assert_eq!(first.kind, DivergenceKind::Changed);
    assert!(first.line.contains("response_body is"), "{}", first.line);
}

#[test]
fn several_extra_events_in_a_row_are_extra_not_changed() {
    let (r, b) = pair();
    let mut a = Log::new("r9", 0);
    a.action("A").action("X").action("Y").action("B");
    let mut z = Log::new("r7", 0);
    z.action("A").action("B");
    let (x, y) = sides(&r, &a, &b, &z);
    let first = compare(x, y).first.expect("a divergence");
    assert_eq!(first.kind, DivergenceKind::Extra);
    assert_eq!(first.event.map(|e| e.seq), Some(1));

    let (x, y) = sides(&r, &z, &b, &a);
    let first = compare(x, y).first.expect("a divergence");
    assert_eq!(first.kind, DivergenceKind::Missing);
}

#[test]
fn events_are_walked_in_seq_order_whatever_order_they_come_in() {
    let (r, b) = pair();
    let mut a = Log::new("r9", 0);
    a.action("Save")
        .frame(&hash('1'))
        .tree("passed")
        .frame(&hash('2'));
    a.events.reverse();
    let mut z = Log::new("r7", 0);
    z.action("Save").frame(&hash('1')).tree("failed");
    let (x, y) = sides(&r, &a, &b, &z);
    let result = compare(x, y);
    assert_eq!(result.aligned, 1);
    let first = result.first.expect("a divergence");
    assert_eq!(first.kind, DivergenceKind::Changed);
    assert_eq!(first.frames.before.map(|f| f.seq), Some(1));
    assert_eq!(first.frames.after.map(|f| f.seq), Some(3));
}

#[test]
fn a_real_clock_start_matches_whatever_its_wall_time() {
    let (r, b) = pair();
    let start = |wall: &str, mode: &str| json!({"kind": "start", "mode": mode, "wall": wall});
    let mut a = Log::new("r9", 0);
    a.push(Stream::Clock, start("2026-12-20T10:00:00Z", "real"));
    let mut z = Log::new("r7", 0);
    z.push(Stream::Clock, start("2026-12-20T11:30:00Z", "real"));
    let (x, y) = sides(&r, &a, &b, &z);
    assert_eq!(compare(x, y).outcome, DivergeOutcome::Same);

    // A virtual clock's start is pinned, so a different one is a change.
    let mut a = Log::new("r9", 0);
    a.push(Stream::Clock, start("2000-01-01T00:00:00Z", "virtual"));
    let mut z = Log::new("r7", 0);
    z.push(Stream::Clock, start("2000-01-02T00:00:00Z", "virtual"));
    let (x, y) = sides(&r, &a, &b, &z);
    assert_eq!(compare(x, y).outcome, DivergeOutcome::Diverged);
}

#[test]
fn how_many_timers_fired_on_the_way_does_not_count() {
    let (r, b) = pair();
    let advance = |run: &str, to: u64, fired: u64| {
        let mut log = Log::new(run, 0);
        log.push(
            Stream::Clock,
            json!({"kind": "advance", "reason": "settle", "from": 0, "to": to, "fired": fired}),
        );
        log
    };
    let a = advance("r9", 16_666_748, 3);
    let same = advance("r7", 16_666_748, 2);
    let (x, y) = sides(&r, &a, &b, &same);
    assert_eq!(compare(x, y).outcome, DivergeOutcome::Same);
    // How far the clock went does.
    let other = advance("r7", 33_333_496, 3);
    let (x, y) = sides(&r, &a, &b, &other);
    assert_eq!(compare(x, y).outcome, DivergeOutcome::Diverged);
}

// ------------------------------------------------- concurrent network events

/// A run on a virtual clock: its clock starts, then one action fetches
/// `urls` (with their statuses), all landing at virtual time 0 in this order.
fn fetches(run: &str, mode: &str, urls: &[(&str, u16)]) -> Log {
    let mut log = Log::new(run, 0);
    log.push(
        Stream::Clock,
        json!({"kind": "start", "mode": mode, "wall": "2000-01-01T00:00:00Z"}),
    );
    log.action("Open");
    for (i, (url, status)) in urls.iter().enumerate() {
        log.response(&format!("{run}-{i}"), url, *status);
    }
    if mode == "virtual" {
        for e in log.events.iter_mut().skip(2) {
            e.t = 0;
            e.cause = Some(format!("{run}-open"));
        }
    }
    log.action("Close");
    log
}

#[test]
fn concurrent_fetches_on_a_virtual_clock_match_in_any_order() {
    let (r, b) = pair();
    let a = fetches(
        "r9",
        "virtual",
        &[("/app.js", 200), ("/dom.js", 200), ("/run.json", 200)],
    );
    let z = fetches(
        "r7",
        "virtual",
        &[("/run.json", 200), ("/app.js", 200), ("/dom.js", 200)],
    );
    let (x, y) = sides(&r, &a, &b, &z);
    let result = compare(x, y);
    assert_eq!(result.outcome, DivergeOutcome::Same, "{:?}", result.first);
    assert_eq!(result.aligned, 6);
}

#[test]
fn a_concurrent_fetch_that_differs_is_named_with_its_own_counterpart() {
    let (r, b) = pair();
    let a = fetches(
        "r9",
        "virtual",
        &[("/app.js", 200), ("/run.json", 500), ("/dom.js", 200)],
    );
    let z = fetches(
        "r7",
        "virtual",
        &[("/dom.js", 200), ("/app.js", 200), ("/run.json", 200)],
    );
    let (x, y) = sides(&r, &a, &b, &z);
    let result = compare(x, y);
    // The clock start, the action, and app.js and dom.js in the group.
    assert_eq!(result.aligned, 4);
    let first = result.first.expect("a divergence");
    assert_eq!(first.kind, DivergenceKind::Changed);
    assert_eq!(first.event.as_ref().map(|e| e.seq), Some(3));
    assert_eq!(first.counterpart.as_ref().map(|e| e.seq), Some(4));
    assert!(first.line.contains("status is 500"), "{}", first.line);
}

#[test]
fn a_concurrent_fetch_only_one_run_made_is_extra_or_missing() {
    let (r, b) = pair();
    let three = fetches(
        "r9",
        "virtual",
        &[("/app.js", 200), ("/run.json", 200), ("/dom.js", 200)],
    );
    let two = fetches("r7", "virtual", &[("/dom.js", 200), ("/app.js", 200)]);
    let (x, y) = sides(&r, &three, &b, &two);
    let result = compare(x, y);
    assert_eq!(result.aligned, 4);
    let first = result.first.expect("a divergence");
    assert_eq!(first.kind, DivergenceKind::Extra);
    assert_eq!(first.event.as_ref().map(|e| e.seq), Some(3));

    let three = fetches(
        "r7",
        "virtual",
        &[("/app.js", 200), ("/run.json", 200), ("/dom.js", 200)],
    );
    let two = fetches("r9", "virtual", &[("/dom.js", 200), ("/app.js", 200)]);
    let (x, y) = sides(&r, &two, &b, &three);
    let first = compare(x, y).first.expect("a divergence");
    assert_eq!(first.kind, DivergenceKind::Missing);
    assert_eq!(first.counterpart.as_ref().map(|e| e.seq), Some(3));
}

#[test]
fn on_a_real_clock_order_still_counts() {
    let (r, b) = pair();
    let a = fetches("r9", "real", &[("/app.js", 200), ("/dom.js", 200)]);
    let z = fetches("r7", "real", &[("/dom.js", 200), ("/app.js", 200)]);
    let (x, y) = sides(&r, &a, &b, &z);
    assert_eq!(compare(x, y).outcome, DivergeOutcome::Diverged);
}

// ---------------------------------------------------------- the app origin

/// A run that opens the app at `origin`, then fetches `paths` from it and
/// `other` from elsewhere.
fn opens(run: &str, origin: &str, paths: &[&str], other: &str) -> Log {
    let mut log = Log::new(run, 0);
    log.push(
        Stream::Network,
        json!({"phase": "request", "request": "0", "method": "GET", "url": format!("{origin}/")}),
    );
    for (i, p) in paths.iter().enumerate() {
        log.response(&i.to_string(), &format!("{origin}{p}"), 200);
    }
    log.response("x", other, 200);
    log
}

#[test]
fn each_runs_app_origin_reads_as_the_same() {
    let (r, b) = pair();
    let a = opens(
        "r9",
        "http://127.0.0.1:4001",
        &["/app.js", "/run.json"],
        "https://cdn.test/x.js",
    );
    let z = opens(
        "r7",
        "http://127.0.0.1:4777",
        &["/app.js", "/run.json"],
        "https://cdn.test/x.js",
    );
    let (x, y) = sides(&r, &a, &b, &z);
    let result = compare(x, y);
    assert_eq!(result.outcome, DivergeOutcome::Same, "{:?}", result.first);
}

#[test]
fn only_the_app_origin_is_replaced() {
    let (r, b) = pair();
    // Another host at another port is still a different request.
    let a = opens(
        "r9",
        "http://127.0.0.1:4001",
        &["/app.js"],
        "http://127.0.0.1:9001/x.js",
    );
    let z = opens(
        "r7",
        "http://127.0.0.1:4777",
        &["/app.js"],
        "http://127.0.0.1:9002/x.js",
    );
    let (x, y) = sides(&r, &a, &b, &z);
    let first = compare(x, y).first.expect("a divergence");
    assert_eq!(first.event.map(|e| e.seq), Some(2));
    // A path that merely starts like the origin is not the origin.
    let a = opens(
        "r9",
        "http://127.0.0.1:4001",
        &["/app.js"],
        "http://127.0.0.1:40011/x.js",
    );
    let z = opens(
        "r7",
        "http://127.0.0.1:4777",
        &["/app.js"],
        "http://127.0.0.1:47771/x.js",
    );
    let (x, y) = sides(&r, &a, &b, &z);
    assert_eq!(compare(x, y).outcome, DivergeOutcome::Diverged);
}

// ------------------------------------------------------- from the review

/// Sets `t` and `cause` on events `from..` of `log`.
fn at(log: &mut Log, from: usize, t: u64, cause: Option<&str>) {
    for e in log.events.iter_mut().skip(from) {
        e.t = t;
        e.cause = cause.map(str::to_string);
    }
}

fn virtual_start(log: &mut Log) {
    log.push(
        Stream::Clock,
        json!({"kind": "start", "mode": "virtual", "wall": "2000-01-01T00:00:00Z"}),
    );
}

#[test]
fn a_log_line_between_concurrent_fetches_does_not_split_them() {
    let (r, b) = pair();
    let mut a = Log::new("r9", 0);
    virtual_start(&mut a);
    a.response("1", "/a", 200)
        .push(Stream::Log, json!({"text": "loaded"}))
        .response("2", "/b", 200);
    at(&mut a, 1, 0, Some("r9-open"));
    let mut z = Log::new("r7", 0);
    virtual_start(&mut z);
    z.response("1", "/b", 200)
        .response("2", "/a", 200)
        .push(Stream::Log, json!({"text": "loaded"}));
    at(&mut z, 1, 0, Some("r7-open"));
    let (x, y) = sides(&r, &a, &b, &z);
    let result = compare(x, y);
    assert_eq!(result.outcome, DivergeOutcome::Same, "{:?}", result.first);
}

#[test]
fn concurrent_fetches_with_no_cause_group_too() {
    let (r, b) = pair();
    let mut a = Log::new("r9", 0);
    virtual_start(&mut a);
    a.response("1", "/a", 200).response("2", "/b", 200);
    at(&mut a, 1, 5, None);
    let mut z = Log::new("r7", 0);
    virtual_start(&mut z);
    z.response("1", "/b", 200).response("2", "/a", 200);
    at(&mut z, 1, 5, None);
    let (x, y) = sides(&r, &a, &b, &z);
    assert_eq!(compare(x, y).outcome, DivergeOutcome::Same);
}

#[test]
fn only_one_run_on_a_virtual_clock_groups_nothing() {
    let (r, b) = pair();
    let a = fetches("r9", "virtual", &[("/a", 200), ("/b", 200)]);
    let mut z = fetches("r7", "virtual", &[("/b", 200), ("/a", 200)]);
    z.events[0].body["mode"] = json!("real");
    let (x, y) = sides(&r, &a, &b, &z);
    assert_eq!(compare(x, y).outcome, DivergeOutcome::Diverged);
}

#[test]
fn two_equal_fetches_in_a_group_where_one_differs() {
    let (r, b) = pair();
    let a = fetches("r9", "virtual", &[("/a", 200), ("/a", 500), ("/b", 200)]);
    let z = fetches("r7", "virtual", &[("/b", 200), ("/a", 200), ("/a", 200)]);
    let (x, y) = sides(&r, &a, &b, &z);
    let first = compare(x, y).first.expect("a divergence");
    assert_eq!(first.kind, DivergenceKind::Changed);
    assert_eq!(first.event.map(|e| e.seq), Some(3));
}

#[test]
fn the_app_origin_is_the_first_web_request_without_its_userinfo() {
    let (r, b) = pair();
    let run = |id: &str, origin: &str| {
        let mut log = Log::new(id, 0);
        log.response("0", "data:text/plain,hi", 200)
            .response("1", &format!("http://user:pw@{origin}/"), 200)
            .response("2", &format!("http://{origin}/app.js"), 200)
            .response("3", &format!("http://{origin}?q=1"), 200);
        log
    };
    let (a, z) = (run("r9", "127.0.0.1:4001"), run("r7", "127.0.0.1:4777"));
    let (x, y) = sides(&r, &a, &b, &z);
    let result = compare(x, y);
    assert_eq!(result.outcome, DivergeOutcome::Same, "{:?}", result.first);
}

#[test]
fn a_changed_app_url_is_reported_as_the_app() {
    let (r, b) = pair();
    let a = opens(
        "r9",
        "http://127.0.0.1:4001",
        &["/app.js"],
        "https://cdn.test/x.js",
    );
    let z = opens(
        "r7",
        "http://127.0.0.1:4777",
        &["/main.js"],
        "https://cdn.test/x.js",
    );
    let (x, y) = sides(&r, &a, &b, &z);
    let first = compare(x, y).first.expect("a divergence");
    assert_eq!(first.event.as_ref().map(|e| e.seq), Some(1));
    assert!(
        first.line.contains("url is \"{app}/app.js\""),
        "{}",
        first.line
    );
}

#[test]
fn frames_around_a_difference_inside_a_group_come_after_the_whole_group() {
    let (r, b) = pair();
    let a = fetches("r9", "virtual", &[("/a", 200), ("/b", 200), ("/c", 200)]);
    let mut z = Log::new("r7", 0);
    virtual_start(&mut z);
    z.action("Open")
        .response("r7-0", "/a", 200)
        .frame(&hash('2'))
        .response("r7-1", "/c", 200);
    at(&mut z, 2, 0, Some("r7-open"));
    z.action("Close");
    let (x, y) = sides(&r, &a, &b, &z);
    let first = compare(x, y).first.expect("a divergence");
    assert_eq!(first.kind, DivergenceKind::Extra);
    // The baseline has no event there; its whole group matched, so its
    // difference sits after the group, past the frame taken inside it.
    let frame = z.events.iter().find(|e| e.stream == Stream::Frame).unwrap();
    assert_eq!(first.frames.baseline_before.map(|f| f.seq), Some(frame.seq));
    assert_eq!(first.frames.baseline_after, None);
}
