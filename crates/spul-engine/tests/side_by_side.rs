//! Sessions that run at the same time, through the wired engine and in a real
//! browser: in Chrome they share one, and each has its own network, clock,
//! downloads, files, dialogs and keyboard all the same.
//!
//! These need that browser (see `LaunchOptions::try_from_env`). Without it
//! a test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as in CI.

use std::{future::Future, time::Duration};

use base64::Engine as _;
use futures_util::future::join_all;
use serde_json::{json, Value};
use spul_browser::browser::{BrowserKind, LaunchOptions};
use spul_build::driver::Driver;
use spul_daemon::{Daemon, Dispatch};
use spul_engine::{Launches, Wired};
use spul_protocol::protocol::{Error, Method};

/// How many sessions run together. More than one pair, so that each has
/// another that came before it and one that came after.
const SESSIONS: usize = 4;

/// Does what a browser could do once for all its tabs, and says what came of
/// it. `?name` is what this session calls itself.
const PAGE: &str = "<!doctype html><title>Desk</title><h1>Ready</h1>\
    <label>Name <input id=name></label><input type=file aria-label=Photo>\
    <button onclick=save()>Save</button><button onclick=ask()>Ask</button>\
    <button onclick='say(`Sure ` + confirm(`Sure?`))'>Confirm</button>\
    <button onclick='setTimeout(() => say(`Later`), 60000)'>Later</button>\
    <button onclick=\"window.open('/popup' + location.search)\">Window</button>\
    <script>\
    const mine = location.search.slice(1);\
    const say = (what) => { document.querySelector('h1').textContent = what; };\
    const save = () => Object.assign(document.createElement('a'),\
      { download: 'mine.txt', href: URL.createObjectURL(new Blob([mine])) }).click();\
    const ask = () => fetch('/stock').then(r => r.text()).then(t => say('Stock ' + t), () => say('Lost'));\
    const typed = document.querySelector('#name');\
    typed.oninput = () => say('Typed ' + typed.value);\
    const photo = document.querySelector('[type=file]');\
    photo.onchange = () => photo.files[0].text().then(t => say('Photo ' + t));\
    </script>";

struct Desk {
    daemon: Daemon,
    launches: Launches,
    kind: BrowserKind,
    _dir: tempfile::TempDir,
}

/// One session, named by its number.
struct Session<'a> {
    desk: &'a Desk,
    number: usize,
    id: Value,
    run: Value,
}

impl Desk {
    fn new() -> Option<Desk> {
        let options = match LaunchOptions::try_from_env() {
            Ok(options) => options,
            Err(missing) => {
                assert!(
                    std::env::var_os("SPUL_REQUIRE_BROWSER").is_none(),
                    "SPUL_REQUIRE_BROWSER is set but {missing}"
                );
                eprintln!("skipped: {missing}");
                return None;
            }
        };
        let kind = options.browser;
        let dir = tempfile::tempdir().unwrap();
        let html = json!({"content-type": "text/html"});
        let fixture = |path: &str, body: &str| {
            format!(
                "[world.fixtures.\"{path}\"]\nmatch = {{ url = \"http://desk.test{path}*\" }}\n\
                 response = {{ headers = {{ content-type = {} }}, body = {} }}\n",
                html["content-type"],
                json!(body)
            )
        };
        let mut world = "[world]\nclock = { mode = \"virtual\" }\n".to_owned();
        world += &fixture("/page", PAGE);
        world += &fixture("/popup", "<title>Popup</title><h1>Popup</h1>");
        world += &fixture("/stock", "three");
        world += "[[world.overrides]]\ntests = \"pastes\"\n\
                  device = { permissions = { \"clipboard-read\" = \"granted\" } }\n";
        std::fs::write(dir.path().join("spul.toml"), world).unwrap();
        for number in 0..SESSIONS {
            std::fs::write(
                dir.path().join(format!("{number}.txt")),
                format!("of {number}"),
            )
            .unwrap();
        }
        let engine = Wired::new(Driver::new(dir.path()), dir.path().join("timelines"))
            .unwrap()
            .with_browser(Some(options))
            .keeping_browsers_warm();
        Some(Desk {
            launches: engine.launches(),
            daemon: Daemon::new(engine),
            kind,
            _dir: dir,
        })
    }

    async fn call(&self, method: Method, params: Value) -> Result<Value, Error> {
        tokio::time::timeout(Duration::from_secs(60), self.daemon.call(method, params))
            .await
            .expect("timed out")
    }

    async fn session(&self, number: usize) -> Session<'_> {
        let new = self.call(Method::SessionNew, json!({})).await.unwrap();
        let session = Session {
            desk: self,
            number,
            id: new["session"].clone(),
            run: new["run"].clone(),
        };
        let url = format!("http://desk.test/page?{number}");
        session.ok(Method::AppOpen, json!({ "url": url })).await;
        session
    }

    async fn sessions(&self) -> Vec<Session<'_>> {
        join_all((0..SESSIONS).map(|number| self.session(number))).await
    }

    /// The browsers `sessions` at once take.
    fn browsers(&self, sessions: usize) -> usize {
        match self.kind {
            BrowserKind::Chrome | BrowserKind::Edge => 1,
            BrowserKind::Firefox => sessions,
        }
    }
}

impl Session<'_> {
    async fn ok(&self, method: Method, mut params: Value) -> Value {
        params["session"] = self.id.clone();
        let answer = self.desk.call(method, params.clone()).await;
        answer.unwrap_or_else(|e| panic!("{} {params}: {e:?}", method.as_str()))
    }

    async fn act(&self, mut act: Value, role: &str, name: &str) -> Value {
        act["locator"] = json!({"role": role, "name": name});
        let done = self.ok(Method::ActPerform, act).await;
        assert_eq!(done["outcome"], "pass", "{done}");
        done
    }

    async fn tap(&self, name: &str) -> Value {
        self.act(json!({"intent": "tap"}), "button", name).await
    }

    async fn says(&self, heading: &str) {
        let tree = self.ok(Method::TreeGet, json!({})).await.to_string();
        let heading = json!(heading).to_string();
        assert!(
            tree.contains(&heading),
            "{}: {heading} in {tree}",
            self.number
        );
    }

    async fn end(self) {
        self.ok(Method::SessionEnd, json!({})).await;
    }
}

/// Runs `test` in each session at once, then ends them.
async fn each<'a, F: Future<Output = Session<'a>>>(
    sessions: Vec<Session<'a>>,
    test: impl Fn(Session<'a>) -> F,
) {
    for session in join_all(sessions.into_iter().map(test)).await {
        session.end().await;
    }
}

#[tokio::test]
async fn sessions_share_a_browser_and_its_next_ones_do_too() {
    let Some(desk) = Desk::new() else { return };
    for _ in 0..2 {
        each(desk.sessions().await, |s| async {
            s.tap("Ask").await;
            s.says("Stock three").await;
            s
        })
        .await;
        assert_eq!(desk.launches.count(), desk.browsers(SESSIONS));
    }
    desk.daemon.shutdown().await;
}

/// The clipboard is one for the whole browser.
#[tokio::test]
async fn a_session_that_may_read_the_clipboard_has_a_browser_to_itself() {
    let Some(desk) = Desk::new() else { return };
    let pastes = json!({ "test": "pastes" });
    for _ in 0..2 {
        let new = desk.call(Method::SessionNew, pastes.clone()).await;
        new.unwrap();
    }
    assert_eq!(desk.launches.count(), 2);
}

#[tokio::test]
async fn each_session_downloads_its_own_file() {
    let Some(desk) = Desk::new() else { return };
    each(desk.sessions().await, |s| async {
        let done = s.tap("Save").await;
        let files = done["downloads"].as_array().unwrap();
        assert_eq!(files.len(), 1, "{done}");
        assert_eq!(files[0]["name"], "mine.txt");
        let file = json!({"handle": files[0]["handle"]});
        let read = s.desk.call(Method::HandleRead, file).await.unwrap();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(read["value"].as_str().unwrap())
            .unwrap();
        assert_eq!(bytes, s.number.to_string().as_bytes());
        s
    })
    .await;
    desk.daemon.shutdown().await;
}

#[tokio::test]
async fn one_session_is_offline_while_the_others_are_not() {
    let Some(desk) = Desk::new() else { return };
    each(desk.sessions().await, |s| async {
        let offline = s.number % 2 == 1;
        if offline {
            s.ok(Method::AppLifecycle, json!({"event": "offline"}))
                .await;
        }
        s.tap("Ask").await;
        s.says(if offline { "Lost" } else { "Stock three" }).await;
        if offline {
            s.ok(Method::AppLifecycle, json!({"event": "online"})).await;
            s.tap("Ask").await;
            s.says("Stock three").await;
        }
        s
    })
    .await;
    desk.daemon.shutdown().await;
}

#[tokio::test]
async fn each_session_gives_its_own_file() {
    let Some(desk) = Desk::new() else { return };
    each(desk.sessions().await, |s| async {
        let files = json!({"intent": "upload", "files": [format!("{}.txt", s.number)]});
        s.act(files, "button", "Photo").await;
        s.says(&format!("Photo of {}", s.number)).await;
        s
    })
    .await;
    desk.daemon.shutdown().await;
}

#[tokio::test]
async fn a_dialog_in_one_session_holds_up_no_other() {
    let Some(desk) = Desk::new() else { return };
    each(desk.sessions().await, |s| async {
        for _ in 0..3 {
            if s.number % 2 == 1 {
                s.tap("Confirm").await;
                s.says("Sure false").await;
            } else {
                s.tap("Ask").await;
                s.says("Stock three").await;
            }
        }
        s
    })
    .await;
    desk.daemon.shutdown().await;
}

#[tokio::test]
async fn each_session_types_has_its_own_clock_and_opens_its_own_window() {
    let Some(desk) = Desk::new() else { return };
    each(desk.sessions().await, |s| async {
        let text = format!("person {}", s.number);
        let typed = json!({"intent": "type", "text": text});
        s.act(typed, "textbox", "Name").await;
        s.says(&format!("Typed {text}")).await;
        s.tap("Later").await;
        if s.number % 2 == 1 {
            s.ok(Method::ClockAdvance, json!({"ms": 60000})).await;
            s.says("Later").await;
        } else {
            s.says(&format!("Typed {text}")).await;
        }
        s.tap("Window").await;
        let events = json!({"run": s.run});
        let events = s.desk.call(Method::TimelineQuery, events).await.unwrap();
        // Each page is asked for with the session's own number.
        let events = events["events"].as_array().unwrap();
        let asked = events.iter().filter(|e| e["body"]["phase"] == "request");
        let asked: Vec<_> = asked.filter_map(|e| e["body"]["url"].as_str()).collect();
        let own = |path: &str| format!("http://desk.test/{path}?{}", s.number);
        assert_eq!(asked, [own("page"), own("popup")]);
        s
    })
    .await;
    desk.daemon.shutdown().await;
}
