//! Browser sessions through the wired engine, driven the way a client drives
//! the daemon: JSON-RPC calls on `spul_daemon::Daemon`. Real Chrome, over
//! WebDriver BiDi only, through Spul's own driver.
//!
//! These need chromedriver and a Chrome of the same major version
//! (`SPUL_CHROMEDRIVER`, `SPUL_CHROME`, `SPUL_CHROME_ARGS`). Without them
//! a test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as in CI.

use std::time::Duration;

use serde_json::{json, Value};
use spul_browser::browser::LaunchOptions;
use spul_build::driver::Driver;
use spul_daemon::{Daemon, Dispatch};
use spul_engine::Wired;
use spul_protocol::{
    protocol::{ErrorKind, Method},
    timeline::{RunOutcome, Stream},
};

/// A page whose button adds a paragraph a little later, so an action only
/// settles once the page's own timer has run.
const PAGE: &str = r#"<button onclick="setTimeout(() => {
  const p = document.createElement('p');
  p.textContent = 'Added';
  document.body.append(p);
}, 100)">Add</button>"#;

fn url(html: &str) -> String {
    let mut out = String::from("data:text/html;charset=utf-8,");
    for b in html.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn browser() -> Option<LaunchOptions> {
    let options = LaunchOptions::from_env();
    if options.is_none() {
        assert!(
            std::env::var_os("SPUL_REQUIRE_BROWSER").is_none(),
            "SPUL_REQUIRE_BROWSER is set but no chromedriver was found"
        );
        eprintln!("skipped: no chromedriver (set SPUL_CHROMEDRIVER)");
    }
    options
}

struct Client {
    daemon: Daemon,
    launches: spul_engine::Launches,
    engine_timelines: std::path::PathBuf,
    _dir: tempfile::TempDir,
}

impl Client {
    fn new(options: Option<LaunchOptions>) -> Client {
        Client::with(options, false)
    }

    /// A client whose engine keeps browsers warm between sessions.
    fn warm(options: Option<LaunchOptions>) -> Client {
        Client::with(options, true)
    }

    fn with(options: Option<LaunchOptions>, warm: bool) -> Client {
        let dir = tempfile::tempdir().unwrap();
        let timelines = dir.path().join("timelines");
        let mut engine = Wired::new(Driver::new(dir.path()), &timelines)
            .unwrap()
            .with_browser(options);
        if warm {
            engine = engine.keeping_browsers_warm();
        }
        Client {
            launches: engine.launches(),
            daemon: Daemon::new(engine),
            engine_timelines: timelines,
            _dir: dir,
        }
    }

    async fn call(
        &self,
        method: Method,
        params: Value,
    ) -> Result<Value, spul_protocol::protocol::Error> {
        tokio::time::timeout(Duration::from_secs(60), self.daemon.call(method, params))
            .await
            .expect("timed out")
    }

    async fn ok(&self, method: Method, params: Value) -> Value {
        self.call(method, params.clone())
            .await
            .unwrap_or_else(|e| panic!("{} {params}: {e:?}", method.as_str()))
    }

    /// A tree event's body as text: evidence snapshots are stored as JSON
    /// blobs, so that history matching never reads them.
    fn tree_body(&self, event: &Value) -> String {
        let body = &event["body"];
        assert_eq!(body["media_type"], "application/json", "{event}");
        let hash = spul_timeline::Hash(body["blob"].as_str().unwrap().to_string());
        let store = spul_timeline::Store::open(self.engine_timelines.clone()).unwrap();
        String::from_utf8(store.blobs().get(&hash).unwrap()).unwrap()
    }

    fn run(&self, run: &str) -> spul_protocol::timeline::Run {
        spul_timeline::Store::open(self.engine_timelines.clone())
            .unwrap()
            .run_info(run)
            .unwrap()
    }
}

#[tokio::test]
async fn a_session_opens_the_app_acts_on_it_and_checks_what_happened() {
    let Some(options) = browser() else { return };
    let kind = options.browser;
    let c = Client::new(Some(options));
    let new = c.ok(Method::SessionNew, json!({})).await;
    let (s, run) = (
        new["session"].as_str().unwrap(),
        new["run"].as_str().unwrap(),
    );

    let opened = c
        .ok(Method::AppOpen, json!({"session": s, "url": url(PAGE)}))
        .await;
    assert!(opened["version"].as_u64().unwrap() >= 1, "{opened}");

    let tree = c.ok(Method::TreeGet, json!({"session": s})).await;
    assert!(tree.to_string().contains(r#""name":"Add""#), "{tree}");

    let tapped = c
        .ok(
            Method::ActPerform,
            json!({"session": s, "intent": "tap", "locator": {"role": "button", "name": "Add"}}),
        )
        .await;
    assert_eq!(tapped["outcome"], "pass", "{tapped}");

    // The action settled after the page's timer, so the paragraph is there.
    let seen = c
        .ok(
            Method::AssertState,
            json!({"session": s, "locator": {"role": "text", "name": "Added"}, "expect": {"visible": true}}),
        )
        .await;
    assert_eq!(seen["outcome"], "pass", "{seen}");

    let once = c
        .ok(
            Method::AssertHistory,
            json!({"session": s, "predicate": "once", "subject": {"stream": "action", "locator": {"role": "button", "name": "Add"}}}),
        )
        .await;
    assert_eq!(once["outcome"], "pass", "{once}");

    c.ok(Method::SessionEnd, json!({"session": s})).await;

    let record = c.run(run);
    assert_eq!(record.outcome, RunOutcome::Pass);
    let ran_in = record.platform.expect("where it ran");
    assert_eq!(ran_in.name, spul_protocol::protocol::PlatformName::Web);
    assert_eq!(ran_in.browser.as_deref(), Some(kind.name()));
    let events = c.ok(Method::TimelineQuery, json!({"run": run})).await;
    let streams: Vec<&str> = events["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["stream"].as_str().unwrap())
        .collect();
    for want in [Stream::Tree, Stream::Action] {
        let name = serde_json::to_value(want).unwrap();
        assert!(
            streams.contains(&name.as_str().unwrap()),
            "no {name} event in {streams:?}"
        );
    }
}

#[tokio::test]
async fn a_failed_check_makes_the_session_run_fail() {
    let Some(options) = browser() else { return };
    let c = Client::new(Some(options));
    let new = c.ok(Method::SessionNew, json!({})).await;
    let (s, run) = (
        new["session"].as_str().unwrap(),
        new["run"].as_str().unwrap(),
    );
    c.ok(Method::AppOpen, json!({"session": s, "url": url(PAGE)}))
        .await;
    let seen = c
        .ok(
            Method::AssertState,
            json!({"session": s, "locator": {"role": "button", "name": "Add"}, "expect": {"enabled": false}}),
        )
        .await;
    assert_eq!(seen["outcome"], "fail", "{seen}");
    c.ok(Method::SessionEnd, json!({"session": s})).await;
    assert_eq!(c.run(run).outcome, RunOutcome::Fail);
}

/// A check of the test's own, which Spul did not see: the client says so.
#[tokio::test]
async fn a_session_whose_test_failed_has_a_run_that_failed() {
    let Some(options) = browser() else { return };
    let c = Client::new(Some(options));
    let new = c.ok(Method::SessionNew, json!({})).await;
    let (s, run) = (&new["session"], new["run"].as_str().unwrap());
    c.ok(Method::AppOpen, json!({"session": s, "url": url(PAGE)}))
        .await;
    c.ok(Method::SessionEnd, json!({"session": s, "failed": true}))
        .await;
    assert_eq!(c.run(run).outcome, RunOutcome::Fail);
}

/// The run's events, as JSON.
async fn events(c: &Client, run: &str) -> Vec<Value> {
    c.ok(Method::TimelineQuery, json!({"run": run})).await["events"]
        .as_array()
        .unwrap()
        .clone()
}

/// Checks `seq` is a frame event holding a PNG, and returns it.
fn png_frame(events: &[Value], seq: u64) -> &Value {
    let frame = events
        .iter()
        .find(|e| e["seq"] == seq)
        .unwrap_or_else(|| panic!("no event {seq}"));
    assert_eq!(frame["stream"], "frame", "{frame}");
    assert_eq!(frame["body"]["media_type"], "image/png", "{frame}");
    assert!(
        frame["body"]["blob"]
            .as_str()
            .unwrap()
            .starts_with("sha256:"),
        "{frame}"
    );
    frame
}

#[tokio::test]
async fn a_failed_check_names_the_frame_and_tree_it_failed_on() {
    let Some(options) = browser() else { return };
    let c = Client::new(Some(options));
    let new = c.ok(Method::SessionNew, json!({})).await;
    let (s, run) = (
        new["session"].as_str().unwrap(),
        new["run"].as_str().unwrap(),
    );
    c.ok(Method::AppOpen, json!({"session": s, "url": url(PAGE)}))
        .await;
    let seen = c
        .ok(
            Method::AssertState,
            json!({"session": s, "locator": {"role": "button", "name": "Add"}, "expect": {"enabled": false}}),
        )
        .await;
    assert_eq!(seen["outcome"], "fail", "{seen}");
    let named: Vec<u64> = seen["events"]
        .as_array()
        .unwrap_or_else(|| panic!("no events in {seen}"))
        .iter()
        .map(|e| e.as_u64().unwrap())
        .collect();
    let all = events(&c, run).await;
    let streams: Vec<&str> = named
        .iter()
        .map(|seq| {
            all.iter().find(|e| e["seq"] == *seq).unwrap()["stream"]
                .as_str()
                .unwrap()
        })
        .collect();
    assert_eq!(streams, ["frame", "tree"], "{seen}");
    png_frame(&all, named[0]);
    let tree = all.iter().find(|e| e["seq"] == named[1]).unwrap();
    assert!(c.tree_body(tree).contains(r#""name":"Add""#), "{tree}");

    // The evidence is not history: the page's nodes did not happen again.
    let once = c
        .ok(
            Method::AssertHistory,
            json!({"session": s, "predicate": "once", "subject": {"stream": "tree", "locator": {"role": "button", "name": "Add"}}}),
        )
        .await;
    assert_eq!(once["outcome"], "pass", "{once}");

    // No service runs behind it, so what one never did says nothing.
    let subject = json!({"stream": "service", "path": "/quote"});
    let params = json!({"session": s, "predicate": "never", "subject": subject});
    let error = c.call(Method::AssertHistory, params).await.unwrap_err();
    assert_eq!(error.data.kind, ErrorKind::NotImplemented, "{error:?}");
    c.ok(Method::SessionEnd, json!({"session": s})).await;
}

#[tokio::test]
async fn a_failed_action_leaves_its_frame_and_the_tree_after_it() {
    let Some(options) = browser() else { return };
    let c = Client::new(Some(options));
    let new = c.ok(Method::SessionNew, json!({})).await;
    let (s, run) = (
        new["session"].as_str().unwrap(),
        new["run"].as_str().unwrap(),
    );
    c.ok(Method::AppOpen, json!({"session": s, "url": url(PAGE)}))
        .await;
    let err = c
        .call(
            Method::ActPerform,
            json!({"session": s, "intent": "tap", "locator": {"role": "button", "name": "Remove"}}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.data.kind, ErrorKind::NotFound, "{err:?}");
    // The recorder may append network or log events alongside, so look
    // for the frame and the tree after it rather than at fixed places.
    let all = events(&c, run).await;
    let frame = all.iter().rposition(|e| e["stream"] == "frame").unwrap();
    png_frame(&all, all[frame]["seq"].as_u64().unwrap());
    let tree = all[frame..].iter().find(|e| e["stream"] == "tree");
    let tree = tree.unwrap_or_else(|| panic!("no tree after the frame: {all:?}"));
    assert!(c.tree_body(tree).contains(r#""name":"Add""#), "{tree}");
    c.ok(Method::SessionEnd, json!({"session": s})).await;
}

#[tokio::test]
async fn every_settled_action_leaves_a_frame_caused_by_it() {
    let Some(options) = browser() else { return };
    let c = Client::new(Some(options));
    let new = c.ok(Method::SessionNew, json!({})).await;
    let (s, run) = (
        new["session"].as_str().unwrap(),
        new["run"].as_str().unwrap(),
    );
    c.ok(Method::AppOpen, json!({"session": s, "url": url(PAGE)}))
        .await;
    c.ok(
        Method::ActPerform,
        json!({"session": s, "intent": "tap", "locator": {"role": "button", "name": "Add"}}),
    )
    .await;
    let all = events(&c, run).await;
    let action = all.iter().rfind(|e| e["stream"] == "action").unwrap();
    let cause = action["seq"].to_string();
    let frame = all
        .iter()
        .find(|e| e["stream"] == "frame" && e["cause"] == cause.as_str())
        .unwrap_or_else(|| panic!("no frame caused by action {cause}: {all:?}"));
    png_frame(&all, frame["seq"].as_u64().unwrap());
    c.ok(Method::SessionEnd, json!({"session": s})).await;
}

/// The browser takes a while to draw this page once its button is pressed,
/// though its tree is there at once. Not a long while: Firefox runs none of
/// the page's timers meanwhile, and an action gives up after ten seconds.
const SLOW_TO_DRAW: &str = r#"<style>
  .on div { position: fixed; inset: 0; backdrop-filter: blur(90px) invert(1); }
</style><button onclick="this.textContent = 'Done'; document.body.className = 'on'">Draw</button>
<script>for (let i = 0; i < 3; i++) document.body.append(document.createElement('div'))</script>
<style>button { position: relative; z-index: 1 }</style>"#;

#[tokio::test]
async fn an_action_replies_before_its_frame_and_no_later_call_misses_it() {
    let Some(options) = browser() else { return };
    let c = Client::new(Some(options));
    let new = c.ok(Method::SessionNew, json!({})).await;
    let (s, run) = (
        new["session"].as_str().unwrap(),
        new["run"].as_str().unwrap(),
    );
    c.ok(
        Method::AppOpen,
        json!({"session": s, "url": url(SLOW_TO_DRAW)}),
    )
    .await;
    let tap = |name: &'static str| json!({"session": s, "intent": "tap", "locator": {"role": "button", "name": name}});
    let store = spul_timeline::Store::open(c.engine_timelines.clone()).unwrap();
    let recorded = || {
        let all = store.query(run, &Default::default()).unwrap().events;
        all.into_iter().map(|e| e.stream).collect::<Vec<_>>()
    };

    c.ok(Method::ActPerform, tap("Draw")).await;
    assert!(!recorded().contains(&Stream::Frame), "{:?}", recorded());

    // Whoever asks for the run waits for the frame.
    let all = events(&c, run).await;
    assert!(all.iter().any(|e| e["stream"] == "frame"), "{all:?}");

    // So does whatever could change the page: each action's frame comes
    // before the next action, and the last one's before the session ends.
    c.ok(Method::ActPerform, tap("Done")).await;
    c.ok(Method::ActPerform, tap("Done")).await;
    c.ok(Method::SessionEnd, json!({"session": s})).await;
    let of_interest = [Stream::Action, Stream::Frame];
    let seen: Vec<_> = recorded()
        .into_iter()
        .filter(|s| of_interest.contains(s))
        .collect();
    assert_eq!(seen, of_interest.repeat(3));
}

#[tokio::test]
async fn without_a_browser_a_session_is_a_tool_error_that_says_what_is_missing() {
    let c = Client::new(None);
    let err = c.call(Method::SessionNew, json!({})).await.unwrap_err();
    assert_eq!(err.data.kind, ErrorKind::ToolError, "{err:?}");
    assert!(err.message.contains("SPUL_CHROMEDRIVER"), "{}", err.message);
}

#[tokio::test]
async fn opening_a_second_page_waits_for_that_page_not_the_last_one() {
    let Some(options) = browser() else { return };
    let c = Client::new(Some(options));
    let new = c.ok(Method::SessionNew, json!({})).await;
    let s = new["session"].as_str().unwrap();
    // The first page keeps doing small bits of work after it settles, so
    // its busy and idle signals are still arriving when the second opens.
    let restless = r#"<p>First</p><script>
      let n = 0;
      const tick = () => { if (++n < 20) setTimeout(tick, 10); };
      addEventListener("load", () => setTimeout(tick, 10));
    </script>"#;
    c.ok(Method::AppOpen, json!({"session": s, "url": url(restless)}))
        .await;
    let late = r#"<p>Second</p><script>
      setTimeout(() => document.body.append(Object.assign(document.createElement("p"), {textContent: "Ready"})), 300);
    </script>"#;
    c.ok(Method::AppOpen, json!({"session": s, "url": url(late)}))
        .await;
    let ready = c
        .ok(
            Method::AssertState,
            json!({"session": s, "locator": {"role": "text", "name": "Ready"}, "expect": {"visible": true}}),
        )
        .await;
    assert_eq!(ready["outcome"], "pass", "{ready}");
    c.ok(Method::SessionEnd, json!({"session": s})).await;
}

#[tokio::test]
async fn a_bad_request_is_the_callers_mistake_and_does_not_fail_the_run() {
    let Some(options) = browser() else { return };
    let c = Client::new(Some(options));
    let new = c.ok(Method::SessionNew, json!({})).await;
    let (s, run) = (
        new["session"].as_str().unwrap(),
        new["run"].as_str().unwrap(),
    );
    c.ok(Method::AppOpen, json!({"session": s, "url": url(PAGE)}))
        .await;
    let err = c
        .call(
            Method::ActPerform,
            json!({"session": s, "intent": "type", "locator": {"role": "button", "name": "Add"}}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.data.kind, ErrorKind::InvalidParams, "{err:?}");
    c.ok(Method::SessionEnd, json!({"session": s})).await;
    assert_eq!(c.run(run).outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn a_session_that_could_not_start_leaves_no_run_behind() {
    let c = Client::new(None);
    c.call(Method::SessionNew, json!({})).await.unwrap_err();
    let runs = spul_timeline::Store::open(c.engine_timelines.clone())
        .unwrap()
        .runs()
        .unwrap();
    assert!(runs.is_empty(), "{runs:?}");
}

#[tokio::test]
async fn a_session_records_the_test_it_checks_on_its_run() {
    let Some(options) = browser() else { return };
    let c = Client::new(Some(options));
    let named = c
        .ok(
            Method::SessionNew,
            json!({"test": "@spul/e2e::shows a failed run"}),
        )
        .await;
    let unnamed = c.ok(Method::SessionNew, json!({})).await;
    for new in [&named, &unnamed] {
        c.ok(Method::SessionEnd, json!({"session": new["session"]}))
            .await;
    }
    assert_eq!(
        c.run(named["run"].as_str().unwrap()).test.as_deref(),
        Some("@spul/e2e::shows a failed run")
    );
    assert_eq!(c.run(unnamed["run"].as_str().unwrap()).test, None);
}

#[tokio::test]
async fn a_session_records_the_inputs_its_test_ran_on() {
    let Some(options) = browser() else { return };
    let dir = tempfile::tempdir().unwrap();
    let timelines = dir.path().join("timelines");
    let hash = format!("sha256:{}", "a".repeat(64));
    let engine = Wired::new(Driver::new(dir.path()), &timelines)
        .unwrap()
        .with_browser(Some(options))
        .with_dep_hash(Some(spul_timeline::Hash(hash.clone())))
        .unwrap();
    let daemon = Daemon::new(engine);
    let new = daemon
        .call(Method::SessionNew, json!({"test": "@x/a::t"}))
        .await
        .unwrap();
    daemon
        .call(Method::SessionEnd, json!({"session": new["session"]}))
        .await
        .unwrap();
    let run = spul_timeline::Store::open(&timelines)
        .unwrap()
        .run_info(new["run"].as_str().unwrap())
        .unwrap();
    assert_eq!(run.dep_hash, Some(hash));
}

#[tokio::test]
async fn a_sessions_run_is_of_the_commit_checked_out_while_nothing_has_changed() {
    let Some(options) = browser() else { return };
    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir.path())
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    std::fs::write(dir.path().join("a.txt"), "one").unwrap();
    git(&["add", "a.txt"]);
    git(&["commit", "-q", "-m", "one"]);
    let head = git(&["rev-parse", "HEAD"]);

    let timelines = dir.path().join("timelines");
    let engine = Wired::new(Driver::new(dir.path()), &timelines)
        .unwrap()
        .with_browser(Some(options));
    let daemon = Daemon::new(engine);
    let commit = || async {
        let new = daemon.call(Method::SessionNew, json!({})).await.unwrap();
        let session = json!({"session": new["session"]});
        daemon.call(Method::SessionEnd, session).await.unwrap();
        let store = spul_timeline::Store::open(&timelines).unwrap();
        store.run_info(new["run"].as_str().unwrap()).unwrap().commit
    };
    assert_eq!(commit().await, Some(head));
    std::fs::write(dir.path().join("a.txt"), "two").unwrap();
    assert_eq!(commit().await, None);
}

#[test]
fn a_dependency_hash_that_is_not_one_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Wired::new(Driver::new(dir.path()), dir.path().join("timelines")).unwrap();
    let Err(e) = engine.with_dep_hash(Some(spul_timeline::Hash("nope".into()))) else {
        panic!("an engine took \"nope\" for a dependency hash");
    };
    assert!(e.to_string().contains("nope"), "{e}");
}

#[tokio::test]
async fn an_ended_sessions_browser_is_kept_warm_for_the_next_one() {
    let Some(options) = browser() else { return };
    let c = Client::warm(Some(options));
    let start = || async {
        let new = c.ok(Method::SessionNew, json!({})).await;
        let s = new["session"].as_str().unwrap().to_owned();
        c.ok(Method::AppOpen, json!({"session": s, "url": url(PAGE)}))
            .await;
        s
    };
    let c = &c;
    let end = |s: String| async move {
        c.ok(Method::SessionEnd, json!({"session": s})).await;
    };

    let first = start().await;
    end(first).await;
    // The next session takes the first one's browser, warm.
    let second = start().await;
    assert_eq!(c.launches.count(), 1);
    // A session never shares a browser with one still running.
    let third = start().await;
    assert_eq!(c.launches.count(), 2);
    end(second).await;
    end(third).await;
    let fourth = start().await;
    end(fourth).await;
    assert_eq!(c.launches.count(), 2);

    // Shut down, the engine closes the browsers it kept warm, and starts
    // no more sessions.
    c.daemon.shutdown().await;
    let after = c.call(Method::SessionNew, json!({})).await.unwrap_err();
    assert_eq!(after.data.kind, ErrorKind::ToolError, "{after:?}");
    assert!(after.message.contains("shutting down"), "{after:?}");
    assert_eq!(c.launches.count(), 2);
}

#[tokio::test]
async fn a_session_still_running_at_shutdown_ends_as_a_tool_error() {
    let Some(options) = browser() else { return };
    let c = Client::warm(Some(options));
    let new = c.ok(Method::SessionNew, json!({})).await;
    let run = new["run"].as_str().unwrap().to_owned();
    c.ok(
        Method::AppOpen,
        json!({"session": new["session"], "url": url(PAGE)}),
    )
    .await;
    c.daemon.shutdown().await;
    assert_eq!(c.run(&run).outcome, RunOutcome::ToolError);
}

/// The engine's own wait: shutting down takes no turn on the session.
#[tokio::test]
async fn shutting_down_right_after_an_action_keeps_its_frame() {
    let Some(options) = browser() else { return };
    let c = Client::warm(Some(options));
    let new = c.ok(Method::SessionNew, json!({})).await;
    let (s, run) = (&new["session"], new["run"].as_str().unwrap());
    c.ok(
        Method::AppOpen,
        json!({"session": s, "url": url(SLOW_TO_DRAW)}),
    )
    .await;
    let tap = json!({"session": s, "intent": "tap", "locator": {"role": "button", "name": "Draw"}});
    c.ok(Method::ActPerform, tap).await;
    c.daemon.shutdown().await;
    let store = spul_timeline::Store::open(c.engine_timelines.clone()).unwrap();
    let all = store.query(run, &Default::default()).unwrap().events;
    assert!(all.iter().any(|e| e.stream == Stream::Frame), "{all:?}");
}

#[tokio::test]
async fn unless_asked_to_keep_browsers_warm_each_session_closes_its_own() {
    let Some(options) = browser() else { return };
    let c = Client::new(Some(options));
    for _ in 0..2 {
        let new = c.ok(Method::SessionNew, json!({})).await;
        c.ok(Method::SessionEnd, json!({"session": new["session"]}))
            .await;
    }
    assert_eq!(c.launches.count(), 2);
}
