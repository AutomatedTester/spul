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
    protocol::{Bounds, Error, ErrorKind, LogLevel, Method, Node, Owner, ProbeMessage},
    timeline::RunOutcome,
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

    fn version(&self) -> u64 {
        1 + self.said.len() as u64
    }
}

#[derive(Clone, Default)]
struct Fake(Arc<Mutex<Phone>>);

impl Fake {
    fn phone(&self) -> std::sync::MutexGuard<'_, Phone> {
        self.0.lock().unwrap()
    }
    fn log(&self) -> Vec<String> {
        self.phone().log.clone()
    }
}

#[async_trait]
impl NativeApps for Fake {
    async fn start(&self) -> ToolResult<Arc<dyn NativeApp>> {
        let mut phone = self.phone();
        phone.log.push("start".into());
        match phone.broken.clone() {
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
        Ok(())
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
        assert_eq!(command["type"], "mark", "{command}");
        self.phone().report("input", None);
        Ok(Value::Null)
    }
    async fn next_probe_message_from(&self) -> ToolResult<(Option<String>, ProbeMessage)> {
        let next = self.phone().messages.pop_front();
        let Some((mut message, says)) = next else {
            return std::future::pending().await;
        };
        let mut phone = self.phone();
        phone.said.extend(says.map(str::to_owned));
        if let ProbeMessage::Idle { version, .. } = &mut message {
            *version = phone.version();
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
            phone.report("input", Some("Paid"));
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
        let store = spul_timeline::Store::open(self.dir.path().join("timelines")).unwrap();
        store.run_info(run).unwrap().outcome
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
        (Method::ClockAdvance, json!({"ms": 1000})),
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

/// Nothing holds the app to a world yet: its requests would reach the real
/// network, on the real clock, in a run that says otherwise.
#[tokio::test]
async fn a_session_with_a_world_does_not_start() {
    let c = Client::new("[world]\nseed = 7\n");
    let error = c.call(Method::SessionNew, json!({})).await.unwrap_err();
    assert_eq!(error.data.kind, ErrorKind::NotImplemented, "{error:?}");
    assert!(error.message.contains("[world]"), "{error:?}");
    assert_eq!(c.phone.log(), [""; 0]);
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
    let store = spul_timeline::Store::open(c.dir.path().join("timelines")).unwrap();
    assert!(store.runs().unwrap().is_empty());
}

#[tokio::test]
async fn shutting_down_closes_the_app() {
    let c = Client::new("");
    let (_, run) = c.opened().await;
    c.daemon.shutdown().await;
    assert_eq!(c.phone.log().last().unwrap(), "close");
    assert_eq!(c.outcome(&run), RunOutcome::ToolError);
}
