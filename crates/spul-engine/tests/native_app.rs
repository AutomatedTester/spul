//! Sessions whose app is not in a browser, through the wired engine, driven
//! the way a client drives the daemon. The app is a fake of a phone's
//! checkout screen, and the engine is given no browser: one that is asked
//! for would be a tool error.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use serde_json::{json, Value};
use spul_act::{App, Input};
use spul_build::driver::Driver;
use spul_daemon::{Daemon, Dispatch};
use spul_engine::{NativeApp, NativeApps, Wired};
use spul_protocol::{
    protocol::{
        Bounds, Error, ErrorKind, LogLevel, Method, Node, Owner, ProbeClockConfig, ProbeMessage,
    },
    timeline::{Run, RunOutcome},
    tool::{ToolError, ToolResult},
};
use spul_semantic::{Look, TreeSource};

/// What the app has shown and been asked, which outlives it.
#[derive(Default)]
struct Phone {
    said: Vec<String>,
    messages: VecDeque<(ProbeMessage, Option<&'static str>)>,
    /// What was done to it from outside, in order.
    log: Vec<String>,
    /// Why it does not start.
    broken: Option<String>,
    /// Why it cannot be closed.
    stays: Option<String>,
    /// Whether closing it never ends.
    hangs: bool,
    /// What it does not get done with until it is told to: `start`,
    /// `start_clock` or `close`.
    slow_to: Option<&'static str>,
    /// The clock it is to start with, when that is not the phone's own.
    clock: Option<ProbeClockConfig>,
    /// Why its clock cannot be set.
    timeless: Option<String>,
    now_ms: f64,
    /// Its timers: when each is due, and what it says then.
    timers: Vec<(f64, &'static str)>,
    /// When the timer set by a press is due, which is soon.
    soon_due_ms: Option<f64>,
}

impl Phone {
    /// Reports `mark`, then the idle by which `says` is there to see.
    fn report(&mut self, mark: &str, says: Option<&'static str>) {
        let reasons = vec![mark.into()];
        let busy = ProbeMessage::Busy {
            reasons,
            soon_due_ms: None,
        };
        let idle = ProbeMessage::Idle {
            version: 0,
            soon_due_ms: None,
        };
        self.messages.extend([(busy, None), (idle, says)]);
    }

    /// Moves the app's clock, and gives what its probe answers to that.
    fn at(&mut self, to_ms: Option<f64>) -> Value {
        let mut fired = 0;
        if let Some(to_ms) = to_ms {
            self.now_ms = to_ms;
            let due = |t: &&(f64, &str)| t.0 <= to_ms;
            let says = self.timers.iter().find(due).map(|t| t.1);
            fired = self.timers.iter().filter(due).count();
            self.timers.retain(|t| t.0 > to_ms);
            self.soon_due_ms = self.soon_due_ms.filter(|due| *due > to_ms);
            self.report("clock", says);
        }
        let due = self.timers.iter().map(|t| t.0);
        json!({
            "now_ms": self.now_ms,
            "fired": fired,
            "pending": self.timers.len(),
            "next_due_ms": due.reduce(f64::min),
        })
    }

    fn version(&self) -> u64 {
        1 + self.said.len() as u64
    }
}

#[derive(Clone, Default)]
struct Fake(Arc<Mutex<Phone>>, Arc<Slow>);

/// What is said about the step the phone is slow to do.
#[derive(Default)]
struct Slow {
    begun: tokio::sync::Notify,
    go_on: tokio::sync::Notify,
}

/// A start under way. Dropped, it ends what it started.
struct Starting(Fake);

impl Drop for Starting {
    fn drop(&mut self) {
        self.0.phone().log.push("start given up".into());
    }
}

impl Fake {
    fn phone(&self) -> std::sync::MutexGuard<'_, Phone> {
        self.0.lock().unwrap()
    }
    fn log(&self) -> Vec<String> {
        self.phone().log.clone()
    }
    async fn slowly(&self, step: &str) {
        let slow = self.phone().slow_to == Some(step);
        if slow {
            self.1.begun.notify_one();
            self.1.go_on.notified().await;
        }
    }
}

#[async_trait]
impl NativeApps for Fake {
    async fn start(&self) -> ToolResult<Arc<dyn NativeApp>> {
        self.phone().log.push("start".into());
        let starting = Starting(self.clone());
        self.slowly("start").await;
        std::mem::forget(starting);
        let broken = self.phone().broken.clone();
        match broken {
            Some(why) => Err(ToolError::Internal(why)),
            None => Ok(Arc::new(self.clone())),
        }
    }
}

#[async_trait]
impl NativeApp for Fake {
    fn app(&self) -> &dyn App {
        self
    }
    fn tree(&self) -> &dyn TreeSource {
        self
    }
    async fn open(&self, url: &str) -> ToolResult<()> {
        let mut phone = self.phone();
        phone.log.push(format!("open {url}"));
        let log = ProbeMessage::Log {
            level: LogLevel::Warn,
            text: "no saved card".into(),
        };
        phone.messages.push_back((log, None));
        phone.report("load", Some("Your basket"));
        if let Some(clock) = &phone.clock {
            let now_ms = clock.now_ms;
            phone.now_ms = now_ms;
            phone.timers = vec![(now_ms + 30_000.0, "The offer has ended")];
        }
        Ok(())
    }
    async fn start_clock(&self, config: &ProbeClockConfig) -> ToolResult<()> {
        self.slowly("start_clock").await;
        let mut phone = self.phone();
        phone.clock = Some(config.clone());
        phone
            .timeless
            .clone()
            .map_or(Ok(()), |why| Err(ToolError::Internal(why)))
    }
    async fn capture_frame(&self) -> ToolResult<Vec<u8>> {
        // It takes a while, as one of a phone does.
        tokio::task::yield_now().await;
        Ok(b"a picture of the screen".to_vec())
    }
    async fn close(&self) -> ToolResult<()> {
        self.phone().log.push("close".into());
        let hangs = self.phone().hangs;
        if hangs {
            std::future::pending::<()>().await;
        }
        self.slowly("close").await;
        let phone = self.phone();
        phone
            .stays
            .clone()
            .map_or(Ok(()), |why| Err(ToolError::Internal(why)))
    }
}

#[async_trait]
impl App for Fake {
    async fn probe_call(&self, command: Value) -> ToolResult<Value> {
        let mut phone = self.phone();
        match command["type"].as_str() {
            Some("mark") => {
                phone.report("input", None);
                Ok(Value::Null)
            }
            Some("clock.now") => Ok(phone.at(None)),
            Some("clock.advance") => Ok(phone.at(command["to_ms"].as_f64())),
            _ => panic!("no handler for {command}"),
        }
    }
    async fn next_probe_message_from(&self) -> ToolResult<(Option<String>, ProbeMessage)> {
        let next = self.phone().messages.pop_front();
        let Some((mut message, says)) = next else {
            return std::future::pending().await;
        };
        let mut phone = self.phone();
        phone.said.extend(says.map(str::to_owned));
        if let ProbeMessage::Idle {
            version,
            soon_due_ms,
        } = &mut message
        {
            *version = phone.version();
            *soon_due_ms = phone.soon_due_ms;
        }
        Ok((None, message))
    }
    async fn show(&self) -> ToolResult<bool> {
        Ok(false)
    }
    async fn input(&self, input: Input) -> ToolResult<()> {
        if let Input::Press { .. } = input {
            let mut phone = self.phone();
            phone.log.push("press".into());
            // On a clock it pays a moment later.
            let soon = phone.clock.as_ref().and_then(|c| c.soon_ms);
            let soon = soon.map(|ms| phone.now_ms + f64::from(ms));
            phone.soon_due_ms = soon;
            phone.timers.extend(soon.map(|due| (due, "Paid")));
            phone.report("input", soon.is_none().then_some("Paid"));
        }
        Ok(())
    }
    fn marks(&self, _: &Input) -> usize {
        1
    }
}

fn node(id: &str, role: &str, name: &str, y: f64, height: f64) -> Node {
    Node {
        id: id.into(),
        role: role.into(),
        name: name.into(),
        value: None,
        states: vec![],
        actions: vec!["press".into()],
        bounds: Bounds {
            x: 0.0,
            y,
            width: 390.0,
            height,
        },
        owner: None,
        children: vec![],
    }
}

#[async_trait]
impl TreeSource for Fake {
    async fn look(&self) -> ToolResult<Look> {
        let phone = self.phone();
        let mut root = node("screen", "document", "Checkout", 0.0, 844.0);
        root.owner = Some(Owner::App);
        root.children = vec![node("pay", "button", "Pay", 100.0, 44.0)];
        for (i, said) in phone.said.iter().enumerate() {
            let y = 200.0 + 50.0 * i as f64;
            root.children
                .push(node(&format!("said{i}"), "text", said, y, 44.0));
        }
        Ok(Look {
            document: None,
            version: phone.version(),
            root,
        })
    }
    async fn hit_test(&self, _: f64, y: f64) -> ToolResult<Option<String>> {
        let on_pay = (100.0..144.0).contains(&y);
        Ok(Some(if on_pay { "pay" } else { "screen" }.into()))
    }
}

struct Client {
    daemon: Daemon,
    phone: Fake,
    launches: spul_engine::Launches,
    dir: tempfile::TempDir,
}

impl Client {
    /// A client of an engine for a repository whose `spul.toml` is `toml`.
    fn new(toml: &str) -> Client {
        let (dir, phone) = (tempfile::tempdir().unwrap(), Fake::default());
        if !toml.is_empty() {
            std::fs::write(dir.path().join("spul.toml"), toml).unwrap();
        }
        let engine = Wired::new(Driver::new(dir.path()), dir.path().join("timelines"))
            .unwrap()
            .with_native_apps(Arc::new(phone.clone()));
        Client {
            launches: engine.launches(),
            daemon: Daemon::new(engine),
            phone,
            dir,
        }
    }

    async fn call(&self, method: Method, params: Value) -> Result<Value, Error> {
        tokio::time::timeout(Duration::from_secs(60), self.daemon.call(method, params))
            .await
            .expect("timed out")
    }

    async fn ok(&self, method: Method, params: Value) -> Value {
        let called = self.call(method, params.clone()).await;
        called.unwrap_or_else(|e| panic!("{} {params}: {e:?}", method.as_str()))
    }

    /// A session with the app open, and its run.
    async fn opened(&self) -> (String, String) {
        let new = self.ok(Method::SessionNew, json!({})).await;
        let its = |what: &str| new[what].as_str().unwrap().to_owned();
        let (session, run) = (its("session"), its("run"));
        let params = json!({"session": session, "url": "checkout://basket"});
        self.ok(Method::AppOpen, params).await;
        (session, run)
    }

    async fn check(&self, session: &str, said: &str) -> Value {
        let params = json!({
            "session": session,
            "locator": {"role": "text", "name": said},
            "expect": {"visible": true},
        });
        self.ok(Method::AssertState, params).await
    }

    async fn end(&self, session: &str) -> Result<Value, Error> {
        self.call(Method::SessionEnd, json!({"session": session}))
            .await
    }

    fn outcome(&self, run: &str) -> RunOutcome {
        self.info(run).outcome
    }

    fn info(&self, run: &str) -> Run {
        self.store().run_info(run).unwrap()
    }

    fn store(&self) -> spul_timeline::Store {
        spul_timeline::Store::open(self.dir.path().join("timelines")).unwrap()
    }
}

#[tokio::test]
async fn a_session_drives_a_native_app_and_records_it_with_no_browser() {
    let c = Client::new("");
    let (s, run) = c.opened().await;
    assert_eq!(c.check(&s, "Your basket").await["outcome"], "pass");

    let pay = json!({"role": "button", "name": "Pay"});
    let tap = json!({"session": s, "intent": "tap", "locator": pay});
    let tapped = c.ok(Method::ActPerform, tap).await;
    assert_eq!(tapped["outcome"], "pass", "{tapped}");
    assert_eq!(c.check(&s, "Paid").await["outcome"], "pass");
    let subject = json!({"stream": "action", "locator": pay});
    let once = json!({"session": s, "predicate": "once", "subject": subject});
    let once = c.ok(Method::AssertHistory, once).await;
    assert_eq!(once["outcome"], "pass", "{once}");
    c.end(&s).await.unwrap();

    assert_eq!(c.outcome(&run), RunOutcome::Pass);
    let log = ["start", "open checkout://basket", "press", "close"];
    assert_eq!(c.phone.log(), log);
    assert_eq!(c.launches.count(), 0);
    let events = c.ok(Method::TimelineQuery, json!({"run": run})).await;
    let events = events["events"].as_array().unwrap();
    let of = |stream: &str| events.iter().filter(|e| e["stream"] == stream).count();
    assert_eq!((of("action"), of("frame")), (1, 1), "{events:?}");
    let logged = events.iter().any(|e| e["body"]["text"] == "no saved card");
    assert!(logged, "{events:?}");
}

#[tokio::test]
async fn a_failed_check_names_the_frame_and_the_tree_it_failed_on() {
    let c = Client::new("");
    let (s, run) = c.opened().await;
    let seen = c.check(&s, "Paid").await;
    assert_eq!(seen["outcome"], "fail", "{seen}");

    let events = c.ok(Method::TimelineQuery, json!({"run": run})).await;
    let events = events["events"].as_array().unwrap();
    let named = seen["events"].as_array().unwrap().iter();
    let streams: Vec<&Value> = named
        .filter_map(|seq| events.iter().find(|e| e["seq"] == *seq))
        .map(|e| &e["stream"])
        .collect();
    assert!(
        streams.ends_with(&[&json!("frame"), &json!("tree")]),
        "{seen}"
    );
    c.end(&s).await.unwrap();
    assert_eq!(c.outcome(&run), RunOutcome::Fail);
}

fn never(stream: &str) -> Value {
    json!({"predicate": "never", "subject": {"stream": stream}})
}

#[tokio::test]
async fn what_only_a_browser_has_is_not_implemented_and_never_a_pass() {
    let calls = [
        (Method::AppLifecycle, json!({"event": "back"})),
        (Method::AppLifecycle, json!({"event": "install_over"})),
        (
            Method::SnapshotSave,
            json!({"name": "paid", "setup": "sha256:00", "inputs": "sha256:00"}),
        ),
        (Method::SnapshotRestore, json!({"id": "sha256:00"})),
        (Method::ComponentMount, json!({"component": "Pay"})),
        (
            Method::HttpSend,
            json!({"method": "GET", "service": "pricing", "path": "/quote"}),
        ),
        // What the app asked for and most of what it logged is not recorded,
        // so that it never did says nothing.
        (Method::AssertHistory, never("network")),
        (Method::AssertHistory, never("log")),
        (Method::AssertHistory, never("service")),
    ];
    for (method, mut params) in calls {
        let c = Client::new("");
        let (s, run) = c.opened().await;
        params["session"] = json!(s);
        let error = c.call(method, params.clone()).await.unwrap_err();
        assert_eq!(
            error.data.kind,
            ErrorKind::NotImplemented,
            "{params}: {error:?}"
        );
        assert!(error.message.contains("native app"), "{error:?}");
        c.end(&s).await.unwrap();
        assert_eq!(c.outcome(&run), RunOutcome::ToolError, "{params}");
    }
}

/// Nothing holds the app to these parts of a world yet: its requests would
/// reach the real network, say, in a run that says otherwise.
#[tokio::test]
async fn a_world_the_app_would_not_be_held_to_starts_no_session() {
    let worlds = [
        ("seed = 7", "network"),
        ("network = \"gated\"", "network"),
        ("network = \"open\"\nslice = \"shop\"", "slice"),
        (
            "network = \"open\"\ndevice = { locale = \"en-GB\" }",
            "device",
        ),
        (
            "network = \"open\"\nfaults = [{ kind = \"drop\", match = { url = \"*\" } }]",
            "faults",
        ),
    ];
    for (world, named) in worlds {
        let c = Client::new(&format!("[world]\n{world}\n"));
        let error = c.call(Method::SessionNew, json!({})).await.unwrap_err();
        assert_eq!(error.data.kind, ErrorKind::NotImplemented, "{error:?}");
        assert!(error.message.contains(named), "{named}: {error:?}");
        assert!(error.message.contains("native app"), "{error:?}");
        assert_eq!(c.phone.log(), [""; 0]);
    }
}

/// A world that leaves the network alone, on a virtual clock.
const ON_A_CLOCK: &str = "[world]\nnetwork = \"open\"\nseed = 7\n";

#[tokio::test]
async fn time_in_the_app_moves_only_when_the_clock_does() {
    let c = Client::new(ON_A_CLOCK);
    let (s, run) = c.opened().await;
    let now = c.ok(Method::ClockNow, json!({"session": s})).await;
    assert_eq!((&now["mode"], &now["t"]), (&json!("virtual"), &json!(0)));
    assert_eq!(now["next_due"], 30_000_000_000u64, "{now}");

    let by = json!({"session": s, "ms": 10_000});
    let moved = c.ok(Method::ClockAdvance, by).await;
    assert_eq!((&moved["fired"], &moved["pending"]), (&json!(0), &json!(1)));
    assert_eq!(c.check(&s, "Your basket").await["outcome"], "pass");
    let next = json!({"session": s, "to": "next_timer"});
    let moved = c.ok(Method::ClockAdvance, next).await;
    assert_eq!(moved["to"], 30_000_000_000u64, "{moved}");
    assert_eq!(moved["fired"], 1, "{moved}");
    assert_eq!(c.check(&s, "The offer has ended").await["outcome"], "pass");
    c.end(&s).await.unwrap();

    let events = c.ok(Method::TimelineQuery, json!({"run": run})).await;
    let events = events["events"].as_array().unwrap();
    let clock = events.iter().filter(|e| e["stream"] == "clock");
    let kinds: Vec<&Value> = clock.map(|e| &e["body"]["kind"]).collect();
    assert_eq!(kinds, ["start", "advance", "advance"]);
    // Events have the clock's time, and only the network is the world's own.
    assert_eq!(events.last().unwrap()["t"], 30_000_000_000u64);
    let info = c.info(&run);
    assert_eq!(info.outcome, RunOutcome::Pass);
    assert_eq!(
        info.nondeterminism,
        ["network: a native app's is not gated"]
    );
}

#[tokio::test]
async fn an_action_runs_the_timers_that_are_soon() {
    let c = Client::new(ON_A_CLOCK);
    let (s, run) = c.opened().await;
    let pay = json!({"role": "button", "name": "Pay"});
    let tap = json!({"session": s, "intent": "tap", "locator": pay});
    let tapped = c.ok(Method::ActPerform, tap).await;
    assert!(tapped["diff"].to_string().contains("Paid"), "{tapped}");
    // Opened again, it would start where that left the clock.
    let (now, starts) = {
        let phone = c.phone.phone();
        (phone.now_ms, phone.clock.clone().unwrap())
    };
    assert_eq!(starts.now_ms, now);
    c.end(&s).await.unwrap();

    let events = c.ok(Method::TimelineQuery, json!({"run": run})).await;
    let events = events["events"].as_array().unwrap();
    let moved = events.iter().find(|e| e["body"]["kind"] == "advance");
    assert_eq!(moved.unwrap()["body"]["reason"], "settle", "{events:?}");
}

#[tokio::test]
async fn an_app_opened_again_starts_where_the_clock_is() {
    let c = Client::new(ON_A_CLOCK);
    let (s, _) = c.opened().await;
    let first = c.phone.phone().clock.clone().unwrap();
    assert_eq!(first.seed, 7);
    let by = json!({"session": s, "ms": 10_000});
    c.ok(Method::ClockAdvance, by).await;
    let again = json!({"session": s, "url": "checkout://basket"});
    c.ok(Method::AppOpen, again).await;

    assert_eq!(c.phone.phone().now_ms, first.now_ms + 10_000.0);
    let now = c.ok(Method::ClockNow, json!({"session": s})).await;
    assert_eq!(now["next_due"], 40_000_000_000u64, "{now}");
    c.end(&s).await.unwrap();
}

#[tokio::test]
async fn a_real_clock_is_not_moved() {
    for (world, said) in [
        ("", false),
        (
            "[world]\nnetwork = \"open\"\nclock = { mode = \"real\" }\n",
            true,
        ),
    ] {
        let c = Client::new(world);
        let (s, run) = c.opened().await;
        let by = json!({"session": s, "ms": 1000});
        let error = c.call(Method::ClockAdvance, by).await.unwrap_err();
        assert_eq!(error.data.kind, ErrorKind::InvalidParams, "{error:?}");
        assert!(error.message.contains("network = "), "{error:?}");
        assert_eq!(c.phone.phone().clock, None);
        c.end(&s).await.unwrap();
        let events = c.ok(Method::TimelineQuery, json!({"run": run})).await;
        let events = events["events"].as_array().unwrap();
        let real = events.iter().any(|e| e["body"]["mode"] == "real");
        assert_eq!(real, said, "{events:?}");
    }
}

/// The app that is open has moved, but would start at the wrong time.
#[tokio::test]
async fn an_advance_the_next_start_does_not_hear_of_is_a_tool_error() {
    let c = Client::new(ON_A_CLOCK);
    let (s, run) = c.opened().await;
    c.phone.phone().timeless = Some("the phone is gone".into());
    let by = json!({"session": s, "ms": 1000});
    let error = c.call(Method::ClockAdvance, by).await.unwrap_err();
    assert!(error.message.contains("the phone is gone"), "{error:?}");
    c.end(&s).await.unwrap();
    assert_eq!(c.outcome(&run), RunOutcome::ToolError);
}

/// Its test would need the real network, and nobody knows for what.
#[tokio::test]
async fn a_session_of_a_native_app_is_not_promoted() {
    for world in ["", ON_A_CLOCK] {
        let c = Client::new(world);
        let (s, _) = c.opened().await;
        let params = json!({"session": s, "name": "pays", "language": "typescript"});
        let error = c.call(Method::SessionPromote, params).await.unwrap_err();
        assert_eq!(error.data.kind, ErrorKind::NotImplemented, "{error:?}");
        assert!(error.message.contains("native app"), "{error:?}");
    }
}

#[tokio::test]
async fn an_app_whose_clock_cannot_be_set_is_closed_and_leaves_no_run() {
    let c = Client::new(ON_A_CLOCK);
    c.phone.phone().timeless = Some("its clock is its own".into());
    let error = c.call(Method::SessionNew, json!({})).await.unwrap_err();
    assert!(error.message.contains("its clock is its own"), "{error:?}");
    assert_eq!(c.phone.log(), ["start", "close"]);
    assert!(c.store().runs().unwrap().is_empty());
}

#[tokio::test]
async fn an_app_that_does_not_close_makes_its_run_a_tool_error() {
    let c = Client::new("");
    let (s, run) = c.opened().await;
    c.phone.phone().stays = Some("the phone is gone".into());
    let error = c.end(&s).await.unwrap_err();
    assert!(error.message.contains("the phone is gone"), "{error:?}");
    assert_eq!(c.outcome(&run), RunOutcome::ToolError);
}

#[tokio::test(start_paused = true)]
async fn an_app_that_never_closes_does_not_hold_up_the_end_of_its_session() {
    let c = Client::new("");
    let (s, run) = c.opened().await;
    c.phone.phone().hangs = true;
    let error = c.end(&s).await.unwrap_err();
    assert!(
        error.message.contains("closing the native app"),
        "{error:?}"
    );
    assert_eq!(c.outcome(&run), RunOutcome::ToolError);
}

#[tokio::test]
async fn an_app_that_does_not_start_leaves_no_run() {
    let c = Client::new("");
    c.phone.phone().broken = Some("no phone is free".into());
    let error = c.call(Method::SessionNew, json!({})).await.unwrap_err();
    assert!(error.message.contains("no phone is free"), "{error:?}");
    assert!(c.store().runs().unwrap().is_empty());
}

#[tokio::test]
async fn shutting_down_closes_the_app() {
    let c = Client::new("");
    let (_, run) = c.opened().await;
    c.daemon.shutdown().await;
    assert_eq!(c.phone.log().last().unwrap(), "close");
    assert_eq!(c.outcome(&run), RunOutcome::ToolError);
}

/// Shuts the daemon down once the phone is busy with what it is slow to do,
/// and gives what had been done to the phone by the time that was over.
async fn shut_down_meanwhile(c: &Client) -> Vec<String> {
    c.phone.1.begun.notified().await;
    c.daemon.shutdown().await;
    c.phone.log()
}

#[tokio::test(start_paused = true)]
async fn shutting_down_gives_up_an_app_that_is_starting() {
    let c = Client::new("");
    c.phone.phone().slow_to = Some("start");
    let new = c.call(Method::SessionNew, json!({}));
    let (new, log) = tokio::join!(new, shut_down_meanwhile(&c));
    assert_eq!(log, ["start", "start given up"]);
    let error = new.unwrap_err();
    assert_eq!(error.data.kind, ErrorKind::ToolError);
    assert!(error.message.contains("shutting down"), "{error:?}");
    assert!(c.store().runs().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn shutting_down_closes_an_app_whose_clock_is_being_set() {
    let c = Client::new(ON_A_CLOCK);
    c.phone.phone().slow_to = Some("start_clock");
    let new = c.call(Method::SessionNew, json!({}));
    let (new, log) = tokio::join!(new, shut_down_meanwhile(&c));
    assert_eq!(log, ["start", "close"]);
    let error = new.unwrap_err();
    assert_eq!(error.data.kind, ErrorKind::ToolError);
    assert!(error.message.contains("shutting down"), "{error:?}");
    assert!(c.store().runs().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn shutting_down_waits_for_an_app_that_is_closing() {
    let c = Client::new("");
    let (s, run) = c.opened().await;
    c.phone.phone().slow_to = Some("close");
    let (ended, ()) = tokio::join!(c.end(&s), async {
        c.phone.1.begun.notified().await;
        let mut shutdown = std::pin::pin!(c.daemon.shutdown());
        let early = tokio::time::timeout(Duration::from_secs(1), &mut shutdown).await;
        assert!(early.is_err(), "it did not wait for the app to close");
        c.phone.1.go_on.notify_one();
        shutdown.await;
    });
    ended.unwrap();
    assert_eq!(c.outcome(&run), RunOutcome::Pass);
}
