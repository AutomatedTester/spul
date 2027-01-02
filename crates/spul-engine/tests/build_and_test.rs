//! `build.run` and `test.run` go through the build driver, and every run
//! leaves a timeline that `timeline.query` reads back.

use std::sync::{Arc, Mutex};

use spul_build::{BuildAdapter, Target, TargetKind};
use spul_daemon::engine::Engine;
use spul_engine::Wired;
use spul_protocol::{
    protocol::{
        BuildRunParams, ErrorKind, ItemDetails, ItemOutcome, Place, RunItem, Selection,
        TestRunParams, TimelineQueryParams,
    },
    timeline::{RunOutcome, Stream},
    tool::{ToolError, ToolResult},
};
use spul_timeline::{RunOptions, Store, TimelineWriter};

/// One library and its test target, with outcomes the test chooses.
#[derive(Clone, Default)]
struct Fake {
    test_outcome: Arc<Mutex<Option<ItemOutcome>>>,
    broken: bool,
    /// What its tests report, in place of an item for each target.
    said: Option<RunItem>,
    /// How many test calls were running at once, at most.
    max_overlap: Arc<std::sync::atomic::AtomicUsize>,
    running: Arc<std::sync::atomic::AtomicUsize>,
    /// Sessions that a test call opens: the run's id, the test it names and
    /// how the run ends.
    sessions: Vec<(&'static str, &'static str, RunOutcome)>,
    timelines: std::path::PathBuf,
    /// The outcomes each target's test is reported with, in place of the
    /// one in `test_outcome`.
    outcomes: Vec<ItemOutcome>,
}

impl BuildAdapter for Fake {
    fn name(&self) -> &str {
        "fake"
    }
    fn targets(&self) -> ToolResult<Vec<Target>> {
        if self.broken {
            return Err(ToolError::Internal(
                "fake adapter cannot list targets".into(),
            ));
        }
        Ok(vec![
            Target {
                id: "fake:lib".into(),
                kind: TargetKind::Library,
                inputs: vec![],
                deps: vec![],
                stamps: vec![],
            },
            Target {
                id: "fake:lib-tests".into(),
                kind: TargetKind::Test,
                inputs: vec![],
                deps: vec!["fake:lib".into()],
                stamps: vec![],
            },
        ])
    }
    fn build(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        Ok(targets
            .iter()
            .map(|t| RunItem {
                name: t.clone(),
                outcome: ItemOutcome::Pass,
                reason: None,
                error_code: None,
                details: None,
            })
            .collect())
    }
    fn test(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        use std::sync::atomic::Ordering::SeqCst;
        let now = self.running.fetch_add(1, SeqCst) + 1;
        self.max_overlap.fetch_max(now, SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(20));
        self.running.fetch_sub(1, SeqCst);
        if let Some(said) = &self.said {
            return Ok(vec![said.clone()]);
        }
        let sessions = match targets.iter().any(|t| t == "fake:lib-tests") {
            true => &self.sessions[..],
            false => &[],
        };
        for (id, test, outcome) in sessions {
            let options = RunOptions {
                test: Some(test.to_string()),
                ..RunOptions::default()
            };
            let run = Store::open(&self.timelines)?.create_run(id, options)?;
            run.finish(*outcome)?;
        }
        let outcome = self
            .test_outcome
            .lock()
            .unwrap()
            .unwrap_or(ItemOutcome::Pass);
        let outcomes = match &self.outcomes[..] {
            [] => &[outcome],
            several => several,
        };
        Ok(targets
            .iter()
            .flat_map(|t| outcomes.iter().map(move |outcome| (t, *outcome)))
            .map(|(t, outcome)| RunItem {
                name: t.clone(),
                outcome,
                reason: Some("fake".into()),
                error_code: None,
                details: None,
            })
            .collect())
    }
}

fn engine(dir: &tempfile::TempDir, fake: Fake) -> Wired {
    let driver = spul_build::driver::Driver::new(dir.path()).with_adapter(fake);
    Wired::new(driver, dir.path().join("timelines")).unwrap()
}

fn query(run: &str) -> TimelineQueryParams {
    TimelineQueryParams {
        run: run.into(),
        streams: None,
        from_seq: None,
        to_seq: None,
        max_bytes: None,
    }
}

#[tokio::test]
async fn a_test_run_is_recorded_item_by_item_with_its_outcome() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::default();
    *fake.test_outcome.lock().unwrap() = Some(ItemOutcome::Fail);
    let e = engine(&dir, fake);

    let items = e
        .test(
            "r-1",
            TestRunParams {
                selection: Selection::All,
                filter: None,
                max_bytes: None,
            },
        )
        .await
        .unwrap();
    assert!(!items.is_empty());
    assert!(
        items.iter().all(|i| i.outcome == ItemOutcome::Fail),
        "{items:#?}"
    );

    let events = e.events(&query("r-1")).await.unwrap();
    let logged: Vec<_> = events
        .iter()
        .filter(|ev| ev.stream == Stream::Log)
        .collect();
    assert_eq!(logged.len(), items.len(), "one event per item: {events:#?}");
    for (event, item) in logged.iter().zip(&items) {
        assert_eq!(event.body["item"], item.name.as_str());
        assert_eq!(event.body["outcome"], "fail");
    }
    assert_eq!(e.run_info("r-1").unwrap().outcome, RunOutcome::Fail);
}

/// Spul sees only its own checks: a test that fails on one of its own, such
/// as node:assert's, leaves a session where all went well.
#[tokio::test]
async fn the_sessions_of_a_failed_test_did_not_pass() {
    use RunOutcome::{Fail, Pass};
    for (of_test, expected) in [(ItemOutcome::Fail, Fail), (ItemOutcome::Pass, Pass)] {
        let dir = tempfile::tempdir().unwrap();
        let e = engine(
            &dir,
            Fake {
                test_outcome: Arc::new(Mutex::new(Some(of_test))),
                sessions: vec![
                    ("s-1", "fake:lib-tests", Pass),
                    ("s-2", "another test", Pass),
                ],
                timelines: dir.path().join("timelines"),
                ..Fake::default()
            },
        );
        let earlier = RunOptions {
            test: Some("fake:lib-tests".into()),
            ..RunOptions::default()
        };
        let store = Store::open(dir.path().join("timelines")).unwrap();
        let earlier = store.create_run("s-0", earlier).unwrap();
        earlier.finish(Pass).unwrap();

        let all = TestRunParams {
            selection: Selection::All,
            filter: None,
            max_bytes: None,
        };
        e.test("r-1", all).await.unwrap();
        let outcome = |id: &str| e.run_info(id).unwrap().outcome;
        assert_eq!(outcome("s-1"), expected, "{of_test:?}");
        // What is not this test's stays, and so does what is not this test
        // run's.
        assert_eq!(outcome("s-2"), Pass);
        assert_eq!(outcome("s-0"), Pass);
    }
}

/// A suite that runs in two browsers reports a test once for each, and a run
/// that did not pass has said what went wrong.
#[tokio::test]
async fn a_pass_is_kept_where_the_failure_was_another_runs() {
    use RunOutcome::{Fail, Pass, ToolError};
    let (name, twice) = ("fake:lib-tests", [ItemOutcome::Pass, ItemOutcome::Fail]);
    for (items, sessions) in [
        (&twice[..], vec![("s-1", name, Pass), ("s-2", name, Pass)]),
        (&twice[1..], vec![("s-1", name, Pass), ("s-2", name, Fail)]),
        (
            &twice[1..],
            vec![("s-1", name, Pass), ("s-2", name, ToolError)],
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let e = engine(
            &dir,
            Fake {
                outcomes: items.to_vec(),
                sessions: sessions.clone(),
                timelines: dir.path().join("timelines"),
                ..Fake::default()
            },
        );
        let all = TestRunParams {
            selection: Selection::All,
            filter: None,
            max_bytes: None,
        };
        let reported = e.test("r-1", all).await.unwrap();
        // The failure is explained by the run that went wrong.
        let failed = reported.iter().rfind(|i| i.name == name).unwrap();
        let details = failed.details.as_ref().unwrap();
        assert_eq!(details.run.as_deref(), Some("s-2"), "{failed:?}");
        for (id, _, outcome) in sessions {
            assert_eq!(
                e.run_info(id).unwrap().outcome,
                outcome,
                "{id} of {items:?}"
            );
        }
    }
}

#[tokio::test]
async fn what_a_failed_test_said_and_printed_is_redacted() {
    let dir = tempfile::tempdir().unwrap();
    let redact = "[world.redact]\nquery = [\"token\"]\n";
    std::fs::write(dir.path().join("spul.toml"), redact).unwrap();
    let text = |of: &str| format!("{of} http://shop.test/a?token=SECRET&b=1");
    let fake = Fake {
        said: Some(RunItem {
            name: "t".into(),
            outcome: ItemOutcome::Fail,
            reason: Some(text("reason")),
            error_code: None,
            details: Some(Box::new(ItemDetails {
                message: Some(text("message")),
                output: Some(text("output")),
                at: Some(Place {
                    file: "a.js".into(),
                    line: 1,
                    source: Some(text("source")),
                }),
                ..ItemDetails::default()
            })),
        }),
        ..Fake::default()
    };
    let params = TestRunParams {
        selection: Selection::All,
        filter: None,
        max_bytes: None,
    };
    let items = engine(&dir, fake).test("r-1", params).await.unwrap();
    let said = serde_json::to_string(&items).unwrap();
    assert!(!said.contains("SECRET"), "{said}");
    for of in ["reason", "message", "output", "source"] {
        let clean = format!("{of} http://shop.test/a?token=spul:redacted&b=1");
        assert!(said.contains(&clean), "{said}");
    }
}

#[tokio::test]
async fn a_build_run_passes_and_is_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(&dir, Fake::default());
    let items = e.build("r-2", BuildRunParams::default()).await.unwrap();
    assert!(
        items.iter().all(|i| i.outcome == ItemOutcome::Pass),
        "{items:#?}"
    );
    assert_eq!(e.events(&query("r-2")).await.unwrap().len(), items.len());
    assert_eq!(e.run_info("r-2").unwrap().outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn a_driver_failure_is_a_tool_error_and_the_run_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(
        &dir,
        Fake {
            broken: true,
            ..Fake::default()
        },
    );
    let err = e.build("r-3", BuildRunParams::default()).await.unwrap_err();
    assert_eq!(err.data.kind, ErrorKind::ToolError);
    assert_eq!(e.run_info("r-3").unwrap().outcome, RunOutcome::ToolError);
}

#[tokio::test]
async fn querying_a_run_that_does_not_exist_is_not_found() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(&dir, Fake::default());
    let err = e.events(&query("r-nope")).await.unwrap_err();
    assert_eq!(err.data.kind, ErrorKind::NotFound);
}

#[tokio::test]
async fn a_run_with_nothing_in_it_is_recorded_as_a_tool_error() {
    // No adapters: nothing was built, so nothing was checked.
    let dir = tempfile::tempdir().unwrap();
    let e = Wired::new(
        spul_build::driver::Driver::new(dir.path()),
        dir.path().join("t"),
    )
    .unwrap();
    let items = e.build("r-4", BuildRunParams::default()).await.unwrap();
    assert!(items.is_empty());
    assert_eq!(e.run_info("r-4").unwrap().outcome, RunOutcome::ToolError);
}

#[tokio::test]
async fn building_a_target_that_does_not_exist_is_a_bad_request_naming_the_real_ones() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(&dir, Fake::default());
    let err = e
        .build(
            "r-5",
            BuildRunParams {
                targets: Some(vec!["fake:typo".into()]),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.data.kind, ErrorKind::InvalidParams);
    assert!(err.message.contains("fake:lib"), "{}", err.message);
}

#[tokio::test]
async fn runs_on_one_engine_take_turns_on_the_driver() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::default();
    let e = std::sync::Arc::new(engine(&dir, fake.clone()));
    let (a, b) = (e.clone(), e.clone());
    let all = || TestRunParams {
        selection: Selection::All,
        filter: None,
        max_bytes: None,
    };
    let (x, y) = tokio::join!(
        tokio::spawn(async move { a.test("r-6", all()).await }),
        tokio::spawn(async move { b.test("r-7", all()).await }),
    );
    x.unwrap().unwrap();
    y.unwrap().unwrap();
    assert_eq!(
        fake.max_overlap.load(std::sync::atomic::Ordering::SeqCst),
        1
    );
}

/// An adapter whose test run says it has started, then waits to be let go.
struct Held {
    started: std::sync::mpsc::Sender<()>,
    release: Mutex<std::sync::mpsc::Receiver<()>>,
}

impl BuildAdapter for Held {
    fn name(&self) -> &str {
        "fake"
    }
    fn targets(&self) -> ToolResult<Vec<Target>> {
        Fake::default().targets()
    }
    fn build(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        Fake::default().build(targets)
    }
    fn test(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        let _ = self.started.send(());
        let _ = self.release.lock().unwrap().recv();
        Fake::default().test(targets)
    }
}

#[tokio::test]
async fn a_session_starts_while_a_test_run_is_running() {
    // The e2e suite opens sessions on the daemon whose test.run runs it, so
    // working out a session's snapshot must not wait for the run.
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("snap")).unwrap();
    std::fs::write(dir.path().join("snap/s.ts"), "export default 1;\n").unwrap();
    std::fs::write(
        dir.path().join("spul.toml"),
        "[world]\nsnapshot = \"s\"\n\n[world.snapshots.s]\nsetup = \"snap/s.ts\"\n",
    )
    .unwrap();
    let (started_tx, started) = std::sync::mpsc::channel();
    let (release, release_rx) = std::sync::mpsc::channel();
    let held = Held {
        started: started_tx,
        release: Mutex::new(release_rx),
    };
    let driver = spul_build::driver::Driver::new(dir.path()).with_adapter(held);
    let e = Arc::new(Wired::new(driver, dir.path().join("timelines")).unwrap());
    let running = e.clone();
    let run = tokio::spawn(async move {
        running
            .test(
                "r-held",
                TestRunParams {
                    selection: Selection::All,
                    filter: None,
                    max_bytes: None,
                },
            )
            .await
    });
    tokio::task::spawn_blocking(move || {
        started
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("the test run never started")
    })
    .await
    .unwrap();
    let session = spul_daemon::engine::Session {
        capabilities: spul_protocol::protocol::Capability::ALL.to_vec(),
        id: "s-1".into(),
        run: "r-1".into(),
        client: spul_protocol::protocol::SessionClient::Browser,
        test: Some("fake:lib-tests".into()),
        fork: None,
        dep_hash: None,
    };
    // No browser is configured, so the session fails, but only after its
    // snapshot's key is known; it must not wait for the run to finish.
    let started_session = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        e.session_started(&session),
    )
    .await;
    // Dropping the sender lets every waiting test call go on.
    drop(release);
    run.await.unwrap().unwrap();
    let err = started_session
        .expect("session.new waited for the test run")
        .unwrap_err();
    assert!(err.message.contains("no browser"), "{err:?}");
}

/// Whether a process runs, as opposed to having ended and not been reaped.
#[cfg(unix)]
fn runs(pid: &str) -> bool {
    let ps = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", pid])
        .output()
        .unwrap();
    let stat = String::from_utf8_lossy(&ps.stdout).trim().to_owned();
    !stat.is_empty() && !stat.starts_with('Z')
}

#[cfg(unix)]
#[tokio::test]
async fn a_shutdown_stops_the_tests_it_interrupts_and_all_they_started() {
    let dir = tempfile::tempdir().unwrap();
    let write = |path: &str, text: &str| {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write("package.json", r#"{"workspaces": ["app"]}"#);
    write(
        "app/package.json",
        r#"{"name": "app", "version": "1.0.0", "scripts": {"test": "node hang.js"}}"#,
    );
    // The child it starts is in a group of its own.
    write(
        "app/hang.js",
        r#"const { spawn } = require("node:child_process");
const { writeFileSync } = require("node:fs");
const child = "console.log('up'); setInterval(() => {}, 1000)";
const started = spawn(process.execPath, ["-e", child], { detached: true, stdio: ["ignore", "pipe", "inherit"] });
started.stdout.once("data", () => writeFileSync("pids", `${process.pid} ${started.pid} .`));
"#,
    );
    let driver = spul_build::driver::Driver::for_repo(dir.path());
    let engine = Arc::new(Wired::new(driver, dir.path().join("timelines")).unwrap());
    let testing = engine.clone();
    let run = tokio::spawn(async move {
        let params = TestRunParams {
            selection: Selection::All,
            filter: None,
            max_bytes: None,
        };
        testing.test("r1", params).await
    });
    let pids = tokio::time::timeout(std::time::Duration::from_secs(60), async {
        loop {
            let text = std::fs::read_to_string(dir.path().join("app/pids")).unwrap_or_default();
            if let Some(pids) = text.strip_suffix(" .") {
                break pids.to_owned();
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    });
    let pids = pids.await.expect("the test started");

    engine.shutdown().await;
    let left: Vec<_> = pids.split(' ').filter(|pid| runs(pid)).collect();
    for pid in &left {
        let _ = std::process::Command::new("kill")
            .args(["-KILL", pid])
            .status();
    }
    assert!(left.is_empty(), "{left:?} of {pids} still run");
    // It says so, and the test it cut off did not fail.
    let run = tokio::time::timeout(std::time::Duration::from_secs(5), run);
    let items = run.await.expect("the run ends").unwrap();
    let said = match items {
        Ok(items) => {
            assert!(
                items.iter().all(|i| i.outcome == ItemOutcome::ToolError),
                "{items:?}"
            );
            format!("{items:?}")
        }
        Err(e) => e.message,
    };
    assert!(said.contains("shutting down"), "{said}");
    let store = spul_timeline::Store::open(dir.path().join("timelines")).unwrap();
    assert_eq!(store.run_info("r1").unwrap().outcome, RunOutcome::ToolError);
}
