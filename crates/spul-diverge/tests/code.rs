//! "An app's own code" in `spec/diverge.md`: the files a changed app is built
//! into are reported only when nothing else differs.

mod common;

use common::{hash, run, Log};
use serde_json::{json, Value};
use spul_diverge::{compare, Side};
use spul_protocol::{
    protocol::{DivergeOutcome, DivergeResult},
    timeline::{Origin, RunOutcome, Stream},
};

const APP: &str = "http://127.0.0.1:4001";

/// One request of a page and its answer: `body` names its blob.
fn fetch(log: &mut Log, id: &str, url: &str, mime: &str, status: u16, body: char) {
    log.push(
        Stream::Network,
        json!({"phase": "request", "request": id, "method": "GET", "url": url}),
    );
    log.push(
        Stream::Network,
        json!({"phase": "response", "request": id, "method": "GET", "url": url,
            "status": status, "mime_type": mime, "response_body": hash(body)}),
    );
}

/// A run that opens a built app whose script is `script`, and taps a button
/// after which the page says `says`.
fn built(id: &str, script: &str, body: char, says: &str) -> Log {
    let mut log = Log::new(id, 0);
    fetch(&mut log, "1", &format!("{APP}/"), "text/html", 200, body);
    let url = format!("{APP}/assets/{script}");
    fetch(
        &mut log,
        "2",
        &url,
        "text/javascript; charset=utf-8",
        200,
        body,
    );
    let url = format!("{APP}/assets/{script}.css");
    fetch(&mut log, "3", &url, "text/css", 200, body);
    log.action("Count").tree(says);
    log
}

fn compared(a: &Log, z: &Log, inputs: (&str, &str)) -> DivergeResult {
    let mut r = run("r9", RunOutcome::Fail);
    let mut b = run("r7", RunOutcome::Pass);
    r.dep_hash = Some(inputs.0.into());
    b.dep_hash = Some(inputs.1.into());
    let side = |run, log: &Log| Side {
        run,
        events: Box::leak(log.events.clone().into_boxed_slice()),
    };
    compare(side(&r, a), side(&b, z))
}

fn line(result: &DivergeResult) -> &str {
    &result.first.as_ref().expect("a divergence").line
}

#[test]
fn a_changed_app_is_reported_by_what_its_page_shows() {
    let a = built("r9", "index-b.js", 'b', "Count is 2");
    let z = built("r7", "index-a.js", 'a', "Count is 1");
    let result = compared(&a, &z, ("new", "old"));
    assert!(line(&result).contains("Count is 2"), "{}", line(&result));
    // The page's own two events, though not its body, and the tap.
    assert_eq!(result.aligned, 3);
}

#[test]
fn on_the_same_inputs_the_files_count() {
    let a = built("r9", "index-b.js", 'b', "Count is 2");
    let z = built("r7", "index-a.js", 'a', "Count is 1");
    let result = compared(&a, &z, ("same", "same"));
    assert!(line(&result).contains("response_body"), "{}", line(&result));
}

#[test]
fn files_that_are_all_that_differs_are_reported() {
    let a = built("r9", "index-b.js", 'b', "Count is 1");
    let z = built("r7", "index-a.js", 'b', "Count is 1");
    let result = compared(&a, &z, ("new", "old"));
    assert_eq!(result.outcome, DivergeOutcome::Diverged);
    assert!(line(&result).contains("index-b.js"), "{}", line(&result));
}

/// Two runs that load the same page, then `mine` or `theirs`, then show
/// something else.
fn after(mine: (&str, &str, u16), theirs: (&str, &str, u16)) -> DivergeResult {
    let log = |id, (url, mime, status): (&str, &str, u16), says| {
        let mut log = Log::new(id, 0);
        fetch(&mut log, "1", &format!("{APP}/"), "text/html", 200, 'a');
        fetch(&mut log, "2", url, mime, status, 'a');
        log.tree(says);
        log
    };
    let (a, z) = (log("r9", mine, "Error"), log("r7", theirs, "Shown"));
    compared(&a, &z, ("new", "old"))
}

#[test]
fn a_script_that_is_not_there_is_what_the_change_did() {
    let (b, a) = (format!("{APP}/b.js"), format!("{APP}/a.js"));
    let js = "text/javascript";
    let result = after((&b, "text/html", 404), (&a, js, 200));
    assert!(line(&result).contains("b.js"), "{}", line(&result));
    // One the browser still had is not missing.
    let result = after((&b, js, 304), (&a, js, 200));
    assert!(line(&result).contains("Error"), "{}", line(&result));
}

#[test]
fn data_pictures_and_other_hosts_scripts_always_count() {
    let js = "text/javascript";
    let of = |url: &str, mime: &str| {
        let (b, a) = (format!("{url}?b"), format!("{url}?a"));
        let result = after((&b, mime, 200), (&a, mime, 200));
        line(&result).contains("?b")
    };
    assert!(of(&format!("{APP}/api/cart"), "application/json"));
    assert!(of(&format!("{APP}/logo.png"), "image/png"));
    assert!(of("https://cdn.test/x.js", js));
    assert!(!of(&format!("{APP}/x.js"), js));
    assert!(!of(&format!("{APP}/x.woff2"), "font/woff2"));
    assert!(!of(&format!("{APP}/x.wasm"), "application/wasm"));
    assert!(!of(&format!("{APP}/x.js.map"), "application/json"));
}

#[test]
fn a_page_that_answers_otherwise_is_reported() {
    let page = |id, status| {
        let mut log = Log::new(id, 0);
        fetch(&mut log, "1", &format!("{APP}/"), "text/html", status, 'a');
        log.tree(id);
        log
    };
    let result = compared(&page("r9", 203), &page("r7", 200), ("new", "old"));
    assert!(line(&result).contains("status"), "{}", line(&result));
}

#[test]
fn the_service_that_hands_the_files_out_says_nothing_new() {
    let served = |id: &str, script: &str, says: &str| {
        let mut log = Log::new(id, 0);
        fetch(&mut log, "1", &format!("{APP}/"), "text/html", 200, 'a');
        let path = format!("/{script}");
        fetch(
            &mut log,
            "2",
            &format!("{APP}{path}"),
            "text/javascript",
            200,
            'a',
        );
        for (phase, status) in [("received", Value::Null), ("answered", json!(200))] {
            let mut body =
                json!({"kind": "request", "phase": phase, "method": "GET", "path": path});
            if !status.is_null() {
                body["status"] = status;
            }
            log.push(Stream::Service, body);
            log.events.last_mut().unwrap().origin = Some(Origin::process("service:shop"));
        }
        log.tree(says);
        log
    };
    let (a, z) = (
        served("r9", "b.js", "Count is 2"),
        served("r7", "a.js", "Count is 1"),
    );
    let result = compared(&a, &z, ("new", "old"));
    assert!(line(&result).contains("Count is 2"), "{}", line(&result));
}

/// `path` answered with `status` and `mime`, by `GET`, in a run that then
/// shows `says`.
fn asks(id: &str, path: &str, mime: &str, status: u16, says: &str) -> Log {
    let mut log = Log::new(id, 0);
    fetch(&mut log, "1", &format!("{APP}/"), "text/html", 200, 'a');
    fetch(&mut log, "2", &format!("{APP}{path}"), mime, status, 'a');
    log.tree(says);
    log
}

#[test]
fn a_file_that_one_run_had_and_the_other_did_not_is_compared_in_both() {
    let z = asks("r7", "/app.js", "text/javascript", 200, "Shown");
    // Not there, or a single-page app's server answers with its page.
    for (status, mime) in [(404, "text/plain"), (200, "text/html")] {
        let a = asks("r9", "/app.js", mime, status, "Empty");
        let result = compared(&a, &z, ("new", "old"));
        let line = line(&result);
        assert!(
            line.contains("/app.js") && !line.contains("was sent"),
            "{line}"
        );
        assert_eq!(
            result.first.as_ref().unwrap().event.as_ref().unwrap().seq,
            3
        );
    }
    // Asked for, and never answered.
    let mut a = asks("r9", "/app.js", "", 200, "Empty");
    a.events.remove(3);
    let result = compared(&a, &z, ("new", "old"));
    assert_eq!(result.aligned, 3, "{}", line(&result));
}

#[test]
fn a_script_that_answers_an_action_is_no_file() {
    let run = |id: &str, sends: bool| {
        let mut log = asks(id, "/app.js", "text/javascript", 200, "Shop");
        log.action("Add");
        if sends {
            let url = format!("{APP}/cart/items");
            fetch(&mut log, "3", &url, "text/javascript", 200, 'a');
            let n = log.events.len();
            for e in &mut log.events[n - 2..] {
                e.body["method"] = json!("POST");
            }
        }
        log.tree(if sends { "1 item" } else { "Empty" });
        log
    };
    let result = compared(&run("r9", false), &run("r7", true), ("new", "old"));
    assert!(line(&result).contains("/cart/items"), "{}", line(&result));
}

#[test]
fn what_shows_while_a_file_loads_is_compared() {
    let run = |id: &str, script: &str, first: &str, then: &str| {
        let tree = |log: &mut Log, says: &str| {
            let root = json!({"id": "n1", "role": "document", "name": says});
            log.push(Stream::Tree, json!({"version": 1, "root": root}));
            log.events.last_mut().unwrap().cause = Some("a1".into());
        };
        let mut log = asks(id, "/app.js", "text/javascript", 200, "Shop");
        tree(&mut log, first);
        fetch(
            &mut log,
            "3",
            &format!("{APP}/{script}"),
            "text/javascript",
            200,
            'a',
        );
        tree(&mut log, then);
        log
    };
    let a = run("r9", "b.js", "Something went wrong", "Two");
    let z = run("r7", "a.js", "Loading", "One");
    let result = compared(&a, &z, ("new", "old"));
    assert!(
        line(&result).contains("Something went wrong"),
        "{}",
        line(&result)
    );
}

#[test]
fn what_a_test_sends_for_by_itself_is_no_page() {
    let run = |id: &str, body: char| {
        let mut log = Log::new(id, 0);
        fetch(&mut log, "1", &format!("{APP}/"), "text/html", 200, body);
        for e in &mut log.events {
            e.origin = Some(Origin::process("spul"));
        }
        log.tree(id);
        log
    };
    let result = compared(&run("r9", 'b'), &run("r7", 'a'), ("new", "old"));
    assert!(line(&result).contains("response_body"), "{}", line(&result));
}

#[test]
fn of_a_redirect_only_the_step_to_the_file_is_left_out() {
    let run = |id: &str, host: &str| {
        let mut log = asks(id, "/app.js", "text/javascript", 200, "Shop");
        let url = format!("https://{host}/q");
        fetch(&mut log, "3", &url, "", 302, 'a');
        let n = log.events.len();
        fetch(
            &mut log,
            "3",
            &format!("{APP}/x.js"),
            "text/javascript",
            200,
            'a',
        );
        for e in &mut log.events[n..] {
            e.body["redirect_count"] = json!(1);
        }
        log.tree(id);
        log
    };
    let result = compared(&run("r9", "b.test"), &run("r7", "a.test"), ("new", "old"));
    assert!(line(&result).contains("b.test"), "{}", line(&result));
}

#[test]
fn on_a_virtual_clock_the_files_leave_their_group() {
    let run = |id: &str, script: &str, says: &str| {
        let mut log = Log::new(id, 0);
        log.push(
            Stream::Clock,
            json!({"kind": "start", "mode": "virtual", "wall": "2026-12-21T09:00:00Z"}),
        );
        fetch(&mut log, "1", &format!("{APP}/"), "text/html", 200, 'a');
        fetch(
            &mut log,
            "2",
            &format!("{APP}/{script}"),
            "text/javascript",
            200,
            'a',
        );
        fetch(
            &mut log,
            "3",
            &format!("{APP}/api"),
            "application/json",
            200,
            'a',
        );
        log.tree(says);
        for e in &mut log.events {
            (e.t, e.cause) = (0, Some("a1".into()));
        }
        log
    };
    let result = compared(
        &run("r9", "b.js", "Two"),
        &run("r7", "a.js", "One"),
        ("new", "old"),
    );
    assert!(line(&result).contains("Two"), "{}", line(&result));
    assert_eq!(result.aligned, 5);
}
