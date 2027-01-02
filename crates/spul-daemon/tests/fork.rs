//! `session.fork` (spec/agents.md, "Forking and promoting"): a new session
//! branched from a point in a finished run, by replaying the run's actions
//! up to that point, ready to be driven on and promoted.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use serde_json::{json, Value};
use spul_daemon::{
    engine::{Engine, EngineResult, ForkPoint, KeptRun, PromoteTarget, Session, Written},
    Daemon, Dispatch,
};
use spul_protocol::{
    protocol::{
        ActPerformParams, ActPerformResult, AppLifecycleParams, AppLifecycleResult, AppOpenParams,
        AppOpenResult, AssertResult, AssertStateParams, ComponentMountParams, ComponentMountResult,
        Error, ErrorKind, HttpOutcome, HttpSendParams, HttpSendResult, Lifecycle, Method, Outcome,
        SessionPromoteParams, SessionSnapshot, SnapshotInfo, SnapshotRestoreParams,
        TimelineQueryParams, TreeDiff,
    },
    timeline::{Event, Stream},
    validate::{errors, Schema},
};

/// Each call that acts appends one event to its run, so the seq of a
/// step's last event is known. In a forked session, an element named
/// "Gone" is no longer there, as after a code change.
#[derive(Default, Clone)]
struct App {
    events: Arc<Mutex<HashMap<String, Vec<String>>>>,
    started: Arc<Mutex<Vec<Session>>>,
    ended: Arc<Mutex<Vec<String>>>,
    /// Beside the runs, as an engine's store keeps it.
    kept: Arc<Mutex<HashMap<String, KeptRun>>>,
    /// The world of every test, and of none, names a snapshot.
    all_from_snapshot: bool,
}

impl App {
    fn log(&self, session: &Session, what: String) {
        self.events
            .lock()
            .unwrap()
            .entry(session.run.clone())
            .or_default()
            .push(what);
    }
}

#[async_trait]
impl Engine for App {
    /// The test "@x/app::cart" starts from a saved snapshot, which the
    /// engine restores itself; a fork leaves it to the daemon's replay. That
    /// of "@x/app::new cart" is not saved yet.
    async fn session_started(&self, s: &Session) -> EngineResult<Option<SessionSnapshot>> {
        self.started.lock().unwrap().push(s.clone());
        let restored = match s.test.as_deref() {
            _ if s.fork.is_some() => return Ok(None),
            Some("@x/app::cart") => true,
            Some("@x/app::new cart") => false,
            _ => return Ok(None),
        };
        if restored {
            self.log(s, format!("restore {}", snapshot_id()));
        }
        Ok(Some(SessionSnapshot {
            name: "cart".into(),
            setup: "setup".into(),
            inputs: format!("sha256:{}", "c".repeat(64)),
            id: snapshot_id(),
            restored,
            check: None,
        }))
    }

    fn starts_empty(&self, test: Option<&str>) -> EngineResult<bool> {
        Ok(!self.all_from_snapshot && !test.is_some_and(|t| t.ends_with("cart")))
    }

    async fn session_ended(&self, s: &Session) -> EngineResult<()> {
        self.ended.lock().unwrap().push(s.id.clone());
        Ok(())
    }

    async fn keep_run(&self, run: &str, kept: &KeptRun) -> EngineResult<()> {
        self.kept.lock().unwrap().insert(run.into(), kept.clone());
        Ok(())
    }

    async fn kept_run(&self, run: &str) -> EngineResult<Option<KeptRun>> {
        Ok(self.kept.lock().unwrap().get(run).cloned())
    }

    async fn app_open(&self, s: &Session, p: AppOpenParams) -> EngineResult<AppOpenResult> {
        self.log(s, format!("open {}", p.url));
        Ok(AppOpenResult { version: 1 })
    }

    async fn http_send(&self, s: &Session, p: HttpSendParams) -> EngineResult<HttpSendResult> {
        self.log(s, format!("send {} {} {}", p.service, p.method, p.path));
        Ok(HttpSendResult {
            outcome: HttpOutcome::Answered,
            status: Some(201),
            // Headers no small budget holds, so the answer cannot fit.
            headers: (p.path == "/big").then(|| {
                [("x-pad".to_string(), "x".repeat(500))]
                    .into_iter()
                    .collect()
            }),
            body: None,
            text: None,
            failure: None,
            seq: 0,
            bytes: 0,
            handles: vec![],
        })
    }

    async fn component_mount(
        &self,
        s: &Session,
        p: ComponentMountParams,
    ) -> EngineResult<ComponentMountResult> {
        self.log(s, format!("mount {}", p.component));
        if p.component == "Broken" {
            // The harness has opened its page, and the component throws.
            return Err(Error::new(
                ErrorKind::NotActionable,
                "the harness's mount threw: Broken is not defined",
            ));
        }
        Ok(ComponentMountResult {
            version: 1,
            url: format!("http://shop.test/__spul/components/{}", p.component),
            seq: 0,
        })
    }

    async fn app_lifecycle(
        &self,
        s: &Session,
        p: AppLifecycleParams,
    ) -> EngineResult<AppLifecycleResult> {
        self.log(s, format!("{:?}", p.event));
        if p.event == Lifecycle::Back {
            return Err(Error::new(
                ErrorKind::NotActionable,
                "there is no page to go back to in the app's history",
            ));
        }
        Ok(AppLifecycleResult { version: 1, seq: 0 })
    }

    async fn act(&self, s: &Session, p: ActPerformParams) -> EngineResult<ActPerformResult> {
        let name = p
            .locator
            .as_ref()
            .and_then(|l| l.name.clone())
            .unwrap_or_default();
        if s.fork.is_some() && name == "Gone" {
            return Err(Error::new(ErrorKind::NotFound, "no button \"Gone\""));
        }
        // One that is not checked by its press, and one that is not pressed.
        if name == "Stuck" {
            self.log(s, format!("check {name}"));
        }
        if name == "Stuck" || name == "Off" {
            return Err(Error::new(ErrorKind::NotActionable, "it is not checked"));
        }
        self.log(s, format!("tap {name}"));
        Ok(ActPerformResult {
            outcome: Outcome::Pass,
            received_by: "n1".into(),
            diff: TreeDiff {
                from_version: 1,
                to_version: 2,
                ops: vec![],
            },
            bytes: None,
            handles: None,
            downloads: None,
        })
    }

    async fn assert_state(&self, s: &Session, _: AssertStateParams) -> EngineResult<AssertResult> {
        self.log(s, "assert".into());
        Ok(AssertResult {
            outcome: Outcome::Pass,
            detail: "ok".into(),
            events: None,
            error_code: None,
        })
    }

    async fn snapshot_restore(
        &self,
        s: &Session,
        p: SnapshotRestoreParams,
    ) -> EngineResult<SnapshotInfo> {
        self.log(s, format!("restore {}", p.id));
        Ok(SnapshotInfo {
            id: p.id,
            name: "cart".into(),
            blob: format!("sha256:{}", "b".repeat(64)),
            bytes: 1,
            databases: None,
        })
    }

    async fn events(&self, q: &TimelineQueryParams) -> EngineResult<Vec<Event>> {
        let all = self.events.lock().unwrap();
        let Some(run) = all.get(&q.run) else {
            return Err(Error::new(ErrorKind::NotFound, "no run"));
        };
        Ok(run
            .iter()
            .enumerate()
            .skip(q.from_seq.unwrap_or(0) as usize)
            .map(|(seq, what)| Event {
                seq: seq as u64,
                t: seq as u64,
                stream: Stream::Action,
                run: q.run.clone(),
                cause: None,
                origin: None,
                body: match what.starts_with("check ") {
                    true => json!({ "what": what, "intent": "check" }),
                    false => json!({ "what": what }),
                },
            })
            .collect())
    }

    async fn promote_to(
        &self,
        _: &Session,
        p: &SessionPromoteParams,
    ) -> EngineResult<PromoteTarget> {
        Ok(PromoteTarget {
            path: format!("suite/{}.test.ts", p.name),
            test: p.name.clone(),
            client: "@spul/client".into(),
        })
    }

    async fn write_test(&self, _: &Session, _: &PromoteTarget, _: &str) -> EngineResult<Written> {
        Ok(Written::default())
    }
}

async fn call(daemon: &Daemon, method: Method, params: Value) -> Result<Value, Error> {
    daemon.call(method, params).await
}

fn snapshot_id() -> String {
    format!("sha256:{}", "a".repeat(64))
}

/// A finished run: restore (seq 0), open (1), tap Cart (2), assert (3),
/// tap Gone (4), tap Pay (5).
async fn finished_run(daemon: &Daemon) -> String {
    let r = call(daemon, Method::SessionNew, json!({})).await.unwrap();
    let s = r["session"].as_str().unwrap().to_string();
    let tap = |name: &str| json!({"session": s, "intent": "tap", "locator": {"role": "button", "name": name}});
    let steps = [
        (
            Method::SnapshotRestore,
            json!({"session": s, "id": snapshot_id()}),
        ),
        (
            Method::AppOpen,
            json!({"session": s, "url": "http://shop.test/"}),
        ),
        (Method::ActPerform, tap("Cart")),
        (
            Method::AssertState,
            json!({"session": s, "locator": {"role": "button", "name": "Cart"}, "expect": {"visible": true}}),
        ),
        (Method::ActPerform, tap("Gone")),
        (Method::ActPerform, tap("Pay")),
    ];
    for (method, params) in steps {
        call(daemon, method, params).await.unwrap();
    }
    call(daemon, Method::SessionEnd, json!({"session": s}))
        .await
        .unwrap();
    r["run"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn a_fork_replays_the_run_s_actions_up_to_its_point() {
    let engine = App::default();
    let daemon = Daemon::new(engine.clone());
    let run = finished_run(&daemon).await;
    let r = call(&daemon, Method::SessionFork, json!({"run": run, "seq": 3}))
        .await
        .unwrap();
    let problems = errors(Schema::Protocol, "SessionForkResult", &r);
    assert!(problems.is_empty(), "{problems:?}\n{r}");
    assert_eq!(r["from"], json!({"run": run, "seq": 3}));
    assert_eq!(
        r["replayed"], 3,
        "restore, open and tap Cart; assertions are not replayed"
    );
    assert_eq!(r["snapshot"], snapshot_id());
    let forked_run = r["run"].as_str().unwrap();
    assert_ne!(forked_run, run);
    let log = engine.events.lock().unwrap()[forked_run].clone();
    assert_eq!(
        log,
        [
            format!("restore {}", snapshot_id()),
            "open http://shop.test/".into(),
            "tap Cart".into()
        ]
    );
    // The engine knew the session was a fork, and of what.
    let started = engine.started.lock().unwrap();
    assert_eq!(
        started.last().unwrap().fork,
        Some(ForkPoint {
            run: run.clone(),
            seq: 3,
            snapshot: Some(snapshot_id()),
        })
    );
}

#[tokio::test]
async fn the_forked_session_can_be_driven_on_and_promoted() {
    let daemon = Daemon::new(App::default());
    let r = call(&daemon, Method::SessionNew, json!({})).await.unwrap();
    let s = &r["session"];
    for (method, params) in [
        (
            Method::AppOpen,
            json!({"session": s, "url": "http://shop.test/"}),
        ),
        (
            Method::ActPerform,
            json!({"session": s, "intent": "tap", "locator": {"role": "button", "name": "Cart"}}),
        ),
        (Method::SessionEnd, json!({"session": s})),
    ] {
        call(&daemon, method, params).await.unwrap();
    }
    let r = call(
        &daemon,
        Method::SessionFork,
        json!({"run": r["run"], "seq": 1}),
    )
    .await
    .unwrap();
    let s = r["session"].as_str().unwrap();
    call(
        &daemon,
        Method::ActPerform,
        json!({"session": s, "intent": "tap", "locator": {"role": "button", "name": "Checkout"}}),
    )
    .await
    .unwrap();
    let promoted = call(
        &daemon,
        Method::SessionPromote,
        json!({"session": s, "name": "checks out", "language": "typescript"}),
    )
    .await
    .unwrap();
    let code = promoted["code"].as_str().unwrap();
    let cart = code.find(r#"role("button", "Cart").tap()"#).expect(code);
    let checkout = code
        .find(r#"role("button", "Checkout").tap()"#)
        .expect(code);
    assert!(cart < checkout, "{code}");
}

#[tokio::test]
async fn a_session_restored_from_a_snapshot_is_not_promoted() {
    let daemon = Daemon::new(App::default());
    let run = finished_run(&daemon).await;
    // By its fork, as it started, and by a call of its own.
    let forked = call(&daemon, Method::SessionFork, json!({"run": run, "seq": 2}))
        .await
        .unwrap();
    let started = call(
        &daemon,
        Method::SessionNew,
        json!({"test": "@x/app::cart", "capabilities": ["promote"]}),
    )
    .await
    .unwrap();
    let restored = call(&daemon, Method::SessionNew, json!({})).await.unwrap();
    call(
        &daemon,
        Method::SnapshotRestore,
        json!({"session": restored["session"], "id": snapshot_id()}),
    )
    .await
    .unwrap();
    for r in [&forked, &started, &restored] {
        let e = call(
            &daemon,
            Method::SessionPromote,
            json!({"session": r["session"], "name": "checks out", "language": "typescript"}),
        )
        .await
        .unwrap_err();
        assert_eq!(e.data.kind, ErrorKind::InvalidParams, "{e:?}");
        assert!(e.message.contains(&snapshot_id()), "{}", e.message);
        let next = &e.data.next[0];
        assert_eq!(next.method, Method::SessionNew);
        assert_eq!(
            next.params.as_ref().unwrap()["capabilities"],
            r["capabilities"]
        );
        // The session for "@x/app::cart" would only be restored again.
        assert_eq!(next.params.as_ref().unwrap().get("test"), None);
    }
}

async fn promote(daemon: &Daemon, session: &Value, name: &str) -> Result<Value, Error> {
    let params = json!({"session": session, "name": name, "language": "typescript"});
    call(daemon, Method::SessionPromote, params).await
}

async fn restore(daemon: &Daemon, session: &Value) {
    let params = json!({"session": session, "id": snapshot_id()});
    call(daemon, Method::SnapshotRestore, params).await.unwrap();
}

#[tokio::test]
async fn the_session_to_start_instead_keeps_a_test_that_starts_empty() {
    let daemon = Daemon::new(App::default());
    let r = call(&daemon, Method::SessionNew, json!({"test": "@x/app::pays"}))
        .await
        .unwrap();
    restore(&daemon, &r["session"]).await;
    let e = promote(&daemon, &r["session"], "checks out")
        .await
        .unwrap_err();
    let next = e.data.next[0].params.as_ref().unwrap();
    assert_eq!(next["test"], "@x/app::pays");
}

#[tokio::test]
async fn no_session_is_suggested_where_all_start_from_a_snapshot() {
    let daemon = Daemon::new(App {
        all_from_snapshot: true,
        ..App::default()
    });
    let r = call(&daemon, Method::SessionNew, json!({"test": "@x/app::cart"}))
        .await
        .unwrap();
    let e = promote(&daemon, &r["session"], "checks out")
        .await
        .unwrap_err();
    assert!(e.data.next.is_empty(), "{e:?}");
    assert!(e.message.contains("by hand"), "{}", e.message);
}

#[tokio::test]
async fn a_restored_session_with_a_failed_mount_is_not_sent_to_a_fork() {
    // A fork replays the restore too, so it could not be promoted either.
    let daemon = Daemon::new(App::default());
    let r = call(&daemon, Method::SessionNew, json!({"test": "@x/app::cart"}))
        .await
        .unwrap();
    call(
        &daemon,
        Method::ComponentMount,
        json!({"session": r["session"], "component": "Broken"}),
    )
    .await
    .unwrap_err();
    let e = promote(&daemon, &r["session"], "checks out")
        .await
        .unwrap_err();
    assert_eq!(e.data.next[0].method, Method::SessionNew, "{e:?}");
}

#[tokio::test]
async fn a_session_that_builds_a_snapshot_is_promoted_to_a_test_that_starts_empty() {
    let daemon = Daemon::new(App::default());
    let r = call(
        &daemon,
        Method::SessionNew,
        json!({"test": "@x/app::new cart"}),
    )
    .await
    .unwrap();
    // The test would start from the snapshot and repeat the steps on it.
    let e = promote(&daemon, &r["session"], "fills the cart")
        .await
        .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::InvalidParams, "{e:?}");
    assert!(e.message.contains("fills the cart"), "{}", e.message);
    promote(&daemon, &r["session"], "checks out").await.unwrap();
}

#[tokio::test]
async fn a_fork_from_before_a_restore_is_promoted() {
    let daemon = Daemon::new(App::default());
    let r = call(
        &daemon,
        Method::SessionNew,
        json!({"capabilities": ["fork", "promote"]}),
    )
    .await
    .unwrap();
    call(
        &daemon,
        Method::AppOpen,
        json!({"session": r["session"], "url": "http://shop.test/"}),
    )
    .await
    .unwrap();
    restore(&daemon, &r["session"]).await;
    call(
        &daemon,
        Method::SessionEnd,
        json!({"session": r["session"]}),
    )
    .await
    .unwrap();
    let f = call(
        &daemon,
        Method::SessionFork,
        json!({"run": r["run"], "seq": 0}),
    )
    .await
    .unwrap();
    assert_eq!(f["replayed"], 1, "{f}");
    promote(&daemon, &f["session"], "opens").await.unwrap();
}

#[tokio::test]
async fn a_fork_whose_replay_cannot_find_an_element_is_not_found_and_points_to_divergence() {
    let engine = App::default();
    let daemon = Daemon::new(engine.clone());
    let run = finished_run(&daemon).await;
    let e = call(&daemon, Method::SessionFork, json!({"run": run, "seq": 5}))
        .await
        .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::NotFound);
    let next = &e.data.next[0];
    assert_eq!(next.method, Method::TimelineDiverge);
    let forked_run = next.params.as_ref().unwrap()["run"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(forked_run, run);
    // The half-replayed session was ended, not left open.
    let started = engine.started.lock().unwrap().last().unwrap().clone();
    assert_eq!(started.run, forked_run);
    assert!(engine.ended.lock().unwrap().contains(&started.id));
}

#[tokio::test]
async fn a_live_run_cannot_be_forked() {
    let daemon = Daemon::new(App::default());
    let r = call(&daemon, Method::SessionNew, json!({})).await.unwrap();
    let e = call(
        &daemon,
        Method::SessionFork,
        json!({"run": r["run"], "seq": 0}),
    )
    .await
    .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::InvalidParams);
    assert_eq!(e.data.next[0].method, Method::SessionEnd);
}

#[tokio::test]
async fn a_run_this_daemon_does_not_know_is_not_found() {
    let daemon = Daemon::new(App::default());
    let e = call(
        &daemon,
        Method::SessionFork,
        json!({"run": "r-elsewhere", "seq": 0}),
    )
    .await
    .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::NotFound);
    assert!(e.message.contains("r-elsewhere"), "{}", e.message);
}

#[tokio::test]
async fn a_fork_of_a_fork_replays_the_whole_chain() {
    let engine = App::default();
    let daemon = Daemon::new(engine.clone());
    let run = finished_run(&daemon).await;
    let first = call(&daemon, Method::SessionFork, json!({"run": run, "seq": 2}))
        .await
        .unwrap();
    let s = first["session"].as_str().unwrap();
    call(
        &daemon,
        Method::ActPerform,
        json!({"session": s, "intent": "tap", "locator": {"role": "button", "name": "More"}}),
    )
    .await
    .unwrap();
    call(&daemon, Method::SessionEnd, json!({"session": s}))
        .await
        .unwrap();
    let second = call(
        &daemon,
        Method::SessionFork,
        json!({"run": first["run"], "seq": 3}),
    )
    .await
    .unwrap();
    assert_eq!(second["replayed"], 4);
    let log = engine.events.lock().unwrap()[second["run"].as_str().unwrap()].clone();
    assert_eq!(log.last().unwrap(), "tap More");
}

#[tokio::test]
async fn a_fork_starts_at_the_nearest_snapshot_at_or_before_its_point() {
    let engine = App::default();
    let daemon = Daemon::new(engine.clone());
    let r = call(&daemon, Method::SessionNew, json!({})).await.unwrap();
    let s = r["session"].as_str().unwrap();
    let tap = |name: &str| json!({"session": s, "intent": "tap", "locator": {"role": "button", "name": name}});
    // tap Gone (0), restore (1), open (2), tap Cart (3)
    call(&daemon, Method::ActPerform, tap("Gone"))
        .await
        .unwrap();
    call(
        &daemon,
        Method::SnapshotRestore,
        json!({"session": s, "id": snapshot_id()}),
    )
    .await
    .unwrap();
    call(
        &daemon,
        Method::AppOpen,
        json!({"session": s, "url": "http://shop.test/"}),
    )
    .await
    .unwrap();
    call(&daemon, Method::ActPerform, tap("Cart"))
        .await
        .unwrap();
    call(&daemon, Method::SessionEnd, json!({"session": s}))
        .await
        .unwrap();
    let forked = call(
        &daemon,
        Method::SessionFork,
        json!({"run": r["run"], "seq": 3}),
    )
    .await
    .expect("what came before the snapshot is not replayed, so Gone does not matter");
    assert_eq!(forked["replayed"], 3);
    assert_eq!(forked["snapshot"], snapshot_id());
}

#[tokio::test]
async fn a_fork_point_inside_a_step_leaves_that_step_out() {
    let engine = App::default();
    let daemon = Daemon::new(engine.clone());
    let run = finished_run(&daemon).await;
    // tap Cart ends at seq 2; a point at 1 is inside nothing after open.
    let r = call(&daemon, Method::SessionFork, json!({"run": run, "seq": 1}))
        .await
        .unwrap();
    assert_eq!(r["replayed"], 2);
}

/// Records no events for app.open, as an engine might for a page that
/// was already open.
#[derive(Default, Clone)]
struct Quiet(App);

#[async_trait]
impl Engine for Quiet {
    async fn session_started(&self, s: &Session) -> EngineResult<Option<SessionSnapshot>> {
        self.0.session_started(s).await
    }
    async fn app_open(&self, _: &Session, _: AppOpenParams) -> EngineResult<AppOpenResult> {
        Ok(AppOpenResult { version: 1 })
    }
    async fn act(&self, s: &Session, p: ActPerformParams) -> EngineResult<ActPerformResult> {
        self.0.act(s, p).await
    }
    async fn events(&self, q: &TimelineQueryParams) -> EngineResult<Vec<Event>> {
        if !self.0.events.lock().unwrap().contains_key(&q.run) {
            return Ok(vec![]);
        }
        self.0.events(q).await
    }
}

#[tokio::test]
async fn a_step_that_recorded_nothing_still_replays() {
    let daemon = Daemon::new(Quiet::default());
    let r = call(&daemon, Method::SessionNew, json!({})).await.unwrap();
    let s = r["session"].as_str().unwrap();
    call(
        &daemon,
        Method::AppOpen,
        json!({"session": s, "url": "http://shop.test/"}),
    )
    .await
    .unwrap();
    call(
        &daemon,
        Method::ActPerform,
        json!({"session": s, "intent": "tap", "locator": {"role": "button", "name": "Cart"}}),
    )
    .await
    .unwrap();
    call(&daemon, Method::SessionEnd, json!({"session": s}))
        .await
        .unwrap();
    let forked = call(
        &daemon,
        Method::SessionFork,
        json!({"run": r["run"], "seq": 0}),
    )
    .await
    .unwrap();
    assert_eq!(forked["replayed"], 2);
}

/// Cannot read its timeline.
#[derive(Default, Clone)]
struct Blind;

#[async_trait]
impl Engine for Blind {
    async fn app_open(&self, _: &Session, _: AppOpenParams) -> EngineResult<AppOpenResult> {
        Ok(AppOpenResult { version: 1 })
    }
}

#[tokio::test]
async fn a_run_whose_steps_cannot_be_placed_is_a_tool_error_to_fork() {
    let daemon = Daemon::new(Blind);
    let r = call(&daemon, Method::SessionNew, json!({})).await.unwrap();
    let s = r["session"].as_str().unwrap();
    call(
        &daemon,
        Method::AppOpen,
        json!({"session": s, "url": "http://shop.test/"}),
    )
    .await
    .unwrap();
    call(&daemon, Method::SessionEnd, json!({"session": s}))
        .await
        .unwrap();
    let e = call(
        &daemon,
        Method::SessionFork,
        json!({"run": r["run"], "seq": 0}),
    )
    .await
    .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::ToolError);
}

/// Fails to end sessions.
#[derive(Default, Clone)]
struct EndFails(App);

#[async_trait]
impl Engine for EndFails {
    async fn session_ended(&self, _: &Session) -> EngineResult<()> {
        Err(Error::new(ErrorKind::ToolError, "browser would not close"))
    }
    async fn app_open(&self, s: &Session, p: AppOpenParams) -> EngineResult<AppOpenResult> {
        self.0.app_open(s, p).await
    }
    async fn events(&self, q: &TimelineQueryParams) -> EngineResult<Vec<Event>> {
        self.0.events(q).await
    }
}

#[tokio::test]
async fn a_run_whose_session_failed_to_close_can_still_be_forked() {
    let daemon = Daemon::new(EndFails::default());
    let r = call(&daemon, Method::SessionNew, json!({})).await.unwrap();
    let s = r["session"].as_str().unwrap();
    call(
        &daemon,
        Method::AppOpen,
        json!({"session": s, "url": "http://shop.test/"}),
    )
    .await
    .unwrap();
    call(&daemon, Method::SessionEnd, json!({"session": s}))
        .await
        .unwrap_err();
    let forked = call(
        &daemon,
        Method::SessionFork,
        json!({"run": r["run"], "seq": 0}),
    )
    .await
    .unwrap();
    assert_eq!(forked["replayed"], 1);
}

/// Fails every action in a forked session, as an app whose button is now
/// disabled would.
#[derive(Default, Clone)]
struct Disabled(App);

#[async_trait]
impl Engine for Disabled {
    async fn session_started(&self, s: &Session) -> EngineResult<Option<SessionSnapshot>> {
        self.0.session_started(s).await
    }
    async fn session_ended(&self, s: &Session) -> EngineResult<()> {
        self.0.session_ended(s).await
    }
    async fn app_open(&self, s: &Session, p: AppOpenParams) -> EngineResult<AppOpenResult> {
        self.0.app_open(s, p).await
    }
    async fn act(&self, s: &Session, p: ActPerformParams) -> EngineResult<ActPerformResult> {
        let mut r = self.0.act(s, p).await?;
        if s.fork.is_some() {
            r.outcome = Outcome::Fail;
        }
        Ok(r)
    }
    async fn events(&self, q: &TimelineQueryParams) -> EngineResult<Vec<Event>> {
        self.0.events(q).await
    }
}

#[tokio::test]
async fn a_replayed_action_that_fails_ends_the_fork_and_points_to_divergence() {
    let engine = Disabled::default();
    let daemon = Daemon::new(engine.clone());
    let r = call(&daemon, Method::SessionNew, json!({})).await.unwrap();
    let s = r["session"].as_str().unwrap();
    call(
        &daemon,
        Method::AppOpen,
        json!({"session": s, "url": "http://shop.test/"}),
    )
    .await
    .unwrap();
    call(
        &daemon,
        Method::ActPerform,
        json!({"session": s, "intent": "tap", "locator": {"role": "button", "name": "Pay"}}),
    )
    .await
    .unwrap();
    call(&daemon, Method::SessionEnd, json!({"session": s}))
        .await
        .unwrap();
    let e = call(
        &daemon,
        Method::SessionFork,
        json!({"run": r["run"], "seq": 1}),
    )
    .await
    .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::NotActionable, "{e:?}");
    assert!(e.message.contains("Pay"), "{}", e.message);
    assert_eq!(e.data.next[0].method, Method::TimelineDiverge);
    let started = engine.0.started.lock().unwrap().last().unwrap().id.clone();
    assert!(engine.0.ended.lock().unwrap().contains(&started));
}

#[tokio::test]
async fn a_fork_replays_requests_sent_and_components_mounted() {
    let engine = App::default();
    let daemon = Daemon::new(engine.clone());
    let r = call(&daemon, Method::SessionNew, json!({})).await.unwrap();
    let s = r["session"].as_str().unwrap();
    for (method, params) in [
        (
            Method::HttpSend,
            json!({"session": s, "service": "cart", "method": "POST", "path": "/items", "body": {"sku": "tea"}}),
        ),
        (
            Method::ComponentMount,
            json!({"session": s, "component": "Basket", "props": {"items": 1}}),
        ),
    ] {
        call(&daemon, method, params).await.unwrap();
    }
    call(&daemon, Method::SessionEnd, json!({"session": s}))
        .await
        .unwrap();
    let f = call(
        &daemon,
        Method::SessionFork,
        json!({"run": r["run"], "seq": 1}),
    )
    .await
    .unwrap();
    assert_eq!(f["replayed"], 2, "{f}");
    let log = engine.events.lock().unwrap()[f["run"].as_str().unwrap()].clone();
    assert_eq!(log, ["send cart POST /items", "mount Basket"]);
}

#[tokio::test]
async fn a_request_whose_answer_did_not_fit_was_still_sent_so_a_fork_sends_it() {
    let engine = App::default();
    let daemon = Daemon::new(engine.clone());
    let r = call(&daemon, Method::SessionNew, json!({})).await.unwrap();
    let s = r["session"].as_str().unwrap();
    let e = call(
        &daemon,
        Method::HttpSend,
        json!({"session": s, "service": "cart", "method": "POST", "path": "/big", "max_bytes": 100}),
    )
    .await
    .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::ToolError, "{e:?}");
    call(&daemon, Method::SessionEnd, json!({"session": s}))
        .await
        .unwrap();
    // Replayed without the run's max_bytes, the answer fits.
    let f = call(
        &daemon,
        Method::SessionFork,
        json!({"run": r["run"], "seq": 0}),
    )
    .await
    .unwrap();
    assert_eq!(f["replayed"], 1, "{f}");
    let log = engine.events.lock().unwrap()[f["run"].as_str().unwrap()].clone();
    assert_eq!(log, ["send cart POST /big"]);
}

#[tokio::test]
async fn a_fork_starts_in_its_run_s_test_so_it_gets_that_test_s_world_and_tape() {
    let engine = App::default();
    let daemon = Daemon::new(engine.clone());
    let r = call(&daemon, Method::SessionNew, json!({"test": "@x/app::pays"}))
        .await
        .unwrap();
    let s = r["session"].as_str().unwrap();
    call(
        &daemon,
        Method::AppOpen,
        json!({"session": s, "url": "http://shop.test/"}),
    )
    .await
    .unwrap();
    call(&daemon, Method::SessionEnd, json!({"session": s}))
        .await
        .unwrap();
    let run = r["run"].as_str().unwrap();
    let fork = call(&daemon, Method::SessionFork, json!({"run": run, "seq": 0}))
        .await
        .unwrap();
    let test = |n: usize| engine.started.lock().unwrap()[n].test.clone();
    assert_eq!(test(1).as_deref(), Some("@x/app::pays"));
    // And so does a fork of the fork.
    let f = fork["session"].as_str().unwrap();
    call(&daemon, Method::SessionEnd, json!({"session": f}))
        .await
        .unwrap();
    let forked_run = fork["run"].as_str().unwrap();
    call(
        &daemon,
        Method::SessionFork,
        json!({"run": forked_run, "seq": 0}),
    )
    .await
    .unwrap();
    assert_eq!(test(2).as_deref(), Some("@x/app::pays"));
}

#[tokio::test]
async fn a_fork_starts_from_the_snapshot_its_run_s_test_started_from() {
    let engine = App::default();
    let daemon = Daemon::new(engine.clone());
    let r = call(&daemon, Method::SessionNew, json!({"test": "@x/app::cart"}))
        .await
        .unwrap();
    let s = r["session"].as_str().unwrap();
    call(
        &daemon,
        Method::AppOpen,
        json!({"session": s, "url": "http://shop.test/"}),
    )
    .await
    .unwrap();
    call(
        &daemon,
        Method::ActPerform,
        json!({"session": s, "intent": "tap", "locator": {"role": "button", "name": "Pay"}}),
    )
    .await
    .unwrap();
    call(&daemon, Method::SessionEnd, json!({"session": s}))
        .await
        .unwrap();
    let run = r["run"].as_str().unwrap();
    let fork = call(&daemon, Method::SessionFork, json!({"run": run, "seq": 1}))
        .await
        .unwrap();
    assert_eq!(fork["snapshot"], snapshot_id(), "{fork}");
    let forked_run = fork["run"].as_str().unwrap();
    let log = engine.events.lock().unwrap()[forked_run].clone();
    assert_eq!(
        log,
        [
            format!("restore {}", snapshot_id()),
            "open http://shop.test/".into()
        ]
    );
}

#[tokio::test]
async fn another_daemon_on_the_same_store_can_fork_a_finished_run() {
    // A test script's own daemon ran the session; the agent's daemon,
    // sharing its store, forks it.
    let engine = App::default();
    let ran_it = Daemon::new(engine.clone());
    let run = finished_run(&ran_it).await;
    let agents = Daemon::new(engine.clone());
    let r = call(&agents, Method::SessionFork, json!({"run": run, "seq": 3}))
        .await
        .unwrap();
    assert_eq!(r["replayed"], 3, "{r}");
    assert_eq!(r["snapshot"], snapshot_id());
    let forked_run = r["run"].as_str().unwrap();
    assert_eq!(
        engine.events.lock().unwrap()[forked_run],
        [
            format!("restore {}", snapshot_id()),
            "open http://shop.test/".to_string(),
            "tap Cart".to_string()
        ]
    );
}

#[tokio::test]
async fn another_daemon_grants_a_fork_no_more_than_the_run_s_session_had() {
    let engine = App::default();
    let ran_it = Daemon::new(engine.clone());
    let r = call(
        &ran_it,
        Method::SessionNew,
        json!({"capabilities": ["promote"]}),
    )
    .await
    .unwrap();
    let s = r["session"].as_str().unwrap();
    call(&ran_it, Method::SessionEnd, json!({"session": s}))
        .await
        .unwrap();
    let agents = Daemon::new(engine.clone());
    let e = call(
        &agents,
        Method::SessionFork,
        json!({"run": r["run"], "seq": 0}),
    )
    .await
    .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::CapabilityDenied, "{e:?}");
}

#[tokio::test]
async fn a_step_back_that_was_not_there_is_replayed_but_not_promoted() {
    let engine = App::default();
    let daemon = Daemon::new(engine.clone());
    let new = json!({"capabilities": ["fork", "promote"]});
    let r = call(&daemon, Method::SessionNew, new).await.unwrap();
    let s = r["session"].as_str().unwrap();
    let open = json!({"session": s, "url": "http://shop.test/"});
    call(&daemon, Method::AppOpen, open).await.unwrap();
    let back = json!({"session": s, "event": "back"});
    let e = call(&daemon, Method::AppLifecycle, back).await.unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::NotActionable, "{e:?}");
    let forward = json!({"session": s, "event": "forward"});
    call(&daemon, Method::AppLifecycle, forward).await.unwrap();

    let promote = json!({"session": s, "name": "goes on", "language": "typescript"});
    let promoted = call(&daemon, Method::SessionPromote, promote)
        .await
        .unwrap();
    let code = promoted["code"].as_str().unwrap();
    assert!(
        code.contains(r#"lifecycle({ event: "forward" })"#),
        "{code}"
    );
    assert!(!code.contains("back"), "{code}");

    let end = json!({"session": s});
    call(&daemon, Method::SessionEnd, end).await.unwrap();
    let fork = json!({"run": r["run"], "seq": 2});
    let f = call(&daemon, Method::SessionFork, fork).await.unwrap();
    assert_eq!(f["replayed"], 3, "{f}");
    let log = engine.events.lock().unwrap()[f["run"].as_str().unwrap()].clone();
    assert_eq!(log, ["open http://shop.test/", "Back", "Forward"]);
}

#[tokio::test]
async fn a_mount_that_failed_still_changed_the_page_so_a_fork_replays_it() {
    let engine = App::default();
    let daemon = Daemon::new(engine.clone());
    let r = call(
        &daemon,
        Method::SessionNew,
        json!({"capabilities": ["fork", "promote"]}),
    )
    .await
    .unwrap();
    let s = r["session"].as_str().unwrap();
    let e = call(
        &daemon,
        Method::ComponentMount,
        json!({"session": s, "component": "Broken"}),
    )
    .await
    .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::NotActionable, "{e:?}");
    call(
        &daemon,
        Method::ActPerform,
        json!({"session": s, "intent": "tap", "locator": {"role": "button", "name": "Retry"}}),
    )
    .await
    .unwrap();
    // A test cannot repeat it: written, the mount would fail the test;
    // left out, the tap would act on a page the test never opened.
    let e = call(
        &daemon,
        Method::SessionPromote,
        json!({"session": s, "name": "retries", "language": "typescript"}),
    )
    .await
    .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::InvalidParams, "{e:?}");
    assert!(e.message.contains("Broken"), "{}", e.message);
    assert_eq!(e.data.next[0].method, Method::SessionFork, "{e:?}");
    call(&daemon, Method::SessionEnd, json!({"session": s}))
        .await
        .unwrap();
    // The fork mounts it again, failing again as the code has not changed,
    // and goes on: the tap after it acted on the page the mount left.
    let f = call(
        &daemon,
        Method::SessionFork,
        json!({"run": r["run"], "seq": 1}),
    )
    .await
    .unwrap();
    assert_eq!(f["replayed"], 2, "{f}");
    let log = engine.events.lock().unwrap()[f["run"].as_str().unwrap()].clone();
    assert_eq!(log, ["mount Broken", "tap Retry"]);
}

#[tokio::test]
async fn an_action_that_failed_after_its_press_is_replayed_and_not_promoted() {
    let engine = App::default();
    let daemon = Daemon::new(engine.clone());
    let r = call(
        &daemon,
        Method::SessionNew,
        json!({"capabilities": ["fork", "promote"]}),
    )
    .await
    .unwrap();
    let s = &r["session"];
    let act = |intent: &str, name: &str| {
        let locator = json!({"role": "checkbox", "name": name});
        let params = json!({"session": s, "intent": intent, "locator": locator});
        call(&daemon, Method::ActPerform, params)
    };
    // Nothing was pressed, so there is nothing to repeat.
    act("check", "Off").await.unwrap_err();
    act("tap", "Before").await.unwrap();
    promote(&daemon, s, "taps").await.unwrap();

    act("check", "Stuck").await.unwrap_err();
    act("tap", "After").await.unwrap();
    let e = promote(&daemon, s, "checks").await.unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::InvalidParams, "{e:?}");
    assert!(e.message.contains("check"), "{}", e.message);
    assert!(e.message.contains("Stuck"), "{}", e.message);
    call(&daemon, Method::SessionEnd, json!({"session": s}))
        .await
        .unwrap();

    let f = call(
        &daemon,
        Method::SessionFork,
        json!({"run": r["run"], "seq": 2}),
    )
    .await
    .unwrap();
    assert_eq!(f["replayed"], 3, "{f}");
    let log = engine.events.lock().unwrap()[f["run"].as_str().unwrap()].clone();
    assert_eq!(log, ["tap Before", "check Stuck", "tap After"]);
}
