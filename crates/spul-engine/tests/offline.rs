//! An app that goes offline and comes back (`app.lifecycle`), through the
//! wired engine and in a real browser (Chrome, or Firefox with
//! `SPUL_BROWSER=firefox`), whether or not Spul answers its requests.
//!
//! These need that browser (see `LaunchOptions::try_from_env`). Without it
//! a test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as in CI.

use std::{sync::Arc, time::Duration};

use serde_json::{json, Value};
use spul_browser::browser::LaunchOptions;
use spul_build::driver::Driver;
use spul_daemon::{Daemon, Dispatch};
use spul_engine::Wired;
use spul_protocol::protocol::{Error, ErrorKind, Method};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::Semaphore,
};

/// Says whether it is online, a while after it hears so, and asks for its
/// stock at a press.
const PAGE: &str = "<!doctype html><title>Shop</title>\
    <h1>Online</h1><h2>None</h2><button onclick=ask()>Ask</button><a href=/next>Next</a>\
    <button onclick='document.body.append(Object.assign(document.createElement(`iframe`), { src: `/frame` }))'>Frame</button>\
    <button onclick='worker.postMessage(1)'>Work</button><button onclick='hire()'>Hire</button>\
    <script>\
    const say = (tag, what) => { document.querySelector(tag).textContent = what; };\
    for (const [event, says] of [['offline', 'Offline'], ['online', 'Online again']])\
      addEventListener(event, () => setTimeout(() => say('h1', navigator.onLine + ' ' + says), 300));\
    let worker;\
    const hire = () => {\
      worker = new Worker(URL.createObjectURL(new Blob([`onmessage = () =>\
        fetch('${location.origin}/stock').then((r) => r.text()).then(postMessage, () => postMessage('Lost'))`])));\
      worker.onmessage = (e) => say('h2', e.data);\
    };\
    hire();\
    if (location.search) addEventListener('online', () => location.reload());\
    const ask = () => fetch('/stock').then((r) => r.text()).then((t) => say('h2', t), () => say('h2', 'Failed'));\
    </script>";

/// Has a service worker that answers for it from the next load on, with or
/// without a network. Its own request ends once the worker is active, so that
/// it has settled by then.
const WORKING: &str = "<!doctype html><title>Shop</title><h1>Sent</h1><h2>None</h2>\
    <script>\
    fetch('/active');\
    navigator.serviceWorker.register('/worker.js');\
    </script>";
const WORKER: &str = "\
    addEventListener('install', () => skipWaiting());\
    addEventListener('activate', (e) => e.waitUntil(fetch('/activated')));\
    addEventListener('fetch', (e) => e.respondWith(new Response('<h1>Kept</h1><h2>None</h2>',\
      { headers: { 'content-type': 'text/html' } })));";

/// Serves the page, and what is in stock.
async fn serve() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let activated = Arc::new(Semaphore::new(0));
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            let activated = activated.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = tcp.read(&mut buf).await.unwrap_or(0);
                let asked = String::from_utf8_lossy(&buf[..n]).into_owned();
                if asked.starts_with("GET /activated") {
                    activated.add_permits(1);
                } else if asked.starts_with("GET /active") {
                    drop(activated.acquire().await);
                }
                let (kind, body) = match asked.split(' ').nth(1) {
                    Some("/stock") => ("text/html", "Three"),
                    Some("/working") => ("text/html", WORKING),
                    Some("/worker.js") => ("text/javascript", WORKER),
                    _ => ("text/html", PAGE),
                };
                let head =
                    format!("HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\nconnection: close\r\n");
                let reply = format!("{head}content-length: {}\r\n\r\n{body}", body.len());
                let _ = tcp.write_all(reply.as_bytes()).await;
            });
        }
    });
    origin
}

struct App {
    daemon: Daemon,
    session: String,
    run: String,
    _dir: tempfile::TempDir,
}

impl App {
    async fn start(world: &str) -> Option<App> {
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
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("spul.toml"), world).unwrap();
        let engine = Wired::new(Driver::new(dir.path()), dir.path().join("timelines"))
            .unwrap()
            .with_browser(Some(options));
        let mut app = App {
            daemon: Daemon::new(engine),
            session: String::new(),
            run: String::new(),
            _dir: dir,
        };
        let new = app.call(Method::SessionNew, json!({})).await.unwrap();
        app.session = new["session"].as_str().unwrap().to_owned();
        app.run = new["run"].as_str().unwrap().to_owned();
        Some(app)
    }

    async fn call(&self, method: Method, mut params: Value) -> Result<Value, Error> {
        if !self.session.is_empty() && method != Method::TimelineQuery {
            params["session"] = json!(self.session);
        }
        tokio::time::timeout(Duration::from_secs(60), self.daemon.call(method, params))
            .await
            .expect("timed out")
    }

    async fn open(&self, url: &str) -> Result<Value, Error> {
        self.call(Method::AppOpen, json!({ "url": url })).await
    }

    async fn goes(&self, event: &str) {
        let went = self.call(Method::AppLifecycle, json!({ "event": event }));
        went.await.unwrap_or_else(|e| panic!("{event}: {e:?}"));
    }

    async fn tap(&self, role: &str, name: &str) -> Result<Value, Error> {
        let locator = json!({"role": role, "name": name});
        let tap = json!({"intent": "tap", "locator": locator});
        self.call(Method::ActPerform, tap).await
    }

    async fn shows(&self, headings: [&str; 2]) {
        let tree = self.call(Method::TreeGet, json!({})).await.unwrap();
        let tree = tree.to_string();
        for heading in headings {
            assert!(tree.contains(&format!(r#""{heading}""#)), "{tree}");
        }
    }
}

/// Goes offline and back with the app at `url`.
async fn comes_and_goes(app: &App, url: &str) {
    app.open(url).await.unwrap();
    app.tap("button", "Ask").await.unwrap();
    app.shows(["Online", "Three"]).await;
    app.goes("offline").await;
    app.shows(["false Offline", "Three"]).await;
    app.tap("button", "Ask").await.unwrap();
    app.shows(["false Offline", "Failed"]).await;
    app.tap("button", "Frame").await.unwrap();
    // Once more changes nothing.
    app.goes("offline").await;
    app.goes("online").await;
    app.shows(["true Online again", "Failed"]).await;
    app.tap("button", "Ask").await.unwrap();
    app.shows(["true Online again", "Three"]).await;
}

#[tokio::test]
async fn an_app_loses_its_network_and_gets_it_back() {
    let Some(app) = App::start("").await else {
        return;
    };
    let origin = serve().await;
    comes_and_goes(&app, &origin).await;

    app.goes("offline").await;
    app.tap("button", "Work").await.unwrap();
    app.shows(["false Offline", "Lost"]).await;
    app.goes("online").await;
    app.tap("button", "Work").await.unwrap();
    app.shows(["true Online again", "Three"]).await;

    let query = json!({"run": app.run});
    let got = app.call(Method::TimelineQuery, query).await.unwrap();
    let events = got["events"].as_array().unwrap();
    let went = events.iter().filter(|e| e["body"]["event"] == "lifecycle");
    let kinds: Vec<_> = went.map(|e| e["body"]["kind"].clone()).collect();
    assert_eq!(kinds, ["offline", "offline", "online", "offline", "online"]);
}

/// Which comes back online with the app, as those do that ran before.
#[tokio::test]
async fn a_worker_may_start_while_the_app_is_offline() {
    let Some(app) = App::start("").await else {
        return;
    };
    app.open(&serve().await).await.unwrap();
    for _ in 0..2 {
        app.goes("offline").await;
        app.tap("button", "Work").await.unwrap();
        app.shows(["false Offline", "Lost"]).await;
        app.tap("button", "Hire").await.unwrap();
        app.goes("online").await;
        app.tap("button", "Work").await.unwrap();
        app.shows(["true Online again", "Three"]).await;
    }
}

/// Though that needs no network.
#[tokio::test]
async fn no_fixture_answers_an_app_that_is_offline() {
    let world = format!(
        "[world]\n\
         [world.fixtures.page]\nmatch = {{ url = \"https://shop.test/\" }}\n\
         response = {{ headers = {{ content-type = \"text/html\" }}, body = {PAGE:?} }}\n\
         [world.fixtures.stock]\nmatch = {{ url = \"https://shop.test/stock\" }}\n\
         response = {{ body = \"Three\" }}\n"
    );
    let Some(app) = App::start(&world).await else {
        return;
    };
    comes_and_goes(&app, "https://shop.test/").await;
    if std::env::var("SPUL_BROWSER").as_deref() == Ok("firefox") {
        // There such a request never ends: see docs/limits.md.
        return;
    }
    app.goes("offline").await;
    app.tap("button", "Work").await.unwrap();
    app.shows(["false Offline", "Lost"]).await;
}

#[tokio::test]
async fn an_app_does_not_open_without_a_network() {
    let Some(app) = App::start("").await else {
        return;
    };
    let early = app.call(Method::AppLifecycle, json!({"event": "offline"}));
    let early = early.await.unwrap_err();
    assert_eq!(early.data.kind, ErrorKind::NotActionable, "{early:?}");
    let origin = serve().await;
    app.open(&origin).await.unwrap();
    app.goes("offline").await;
    let gone = app.open(&origin).await.unwrap_err();
    assert_eq!(gone.data.kind, ErrorKind::NotActionable, "{gone:?}");
    assert!(gone.message.contains("offline"), "{}", gone.message);
    app.goes("online").await;
    app.open(&origin).await.unwrap();
    app.goes("offline").await;
    app.tap("link", "Next").await.unwrap();
    app.goes("online").await;
    app.goes("back").await;
    app.shows(["true Online again", "None"]).await;
}

#[tokio::test]
async fn an_app_may_load_again_once_it_is_online() {
    let Some(app) = App::start("").await else {
        return;
    };
    app.open(&format!("{}/?reload", serve().await))
        .await
        .unwrap();
    for _ in 0..3 {
        app.goes("offline").await;
        app.shows(["false Offline", "None"]).await;
        app.goes("online").await;
        app.shows(["Online", "None"]).await;
    }
}

#[tokio::test]
async fn an_app_that_is_offline_does_not_load_again() {
    let Some(app) = App::start("").await else {
        return;
    };
    app.open(&serve().await).await.unwrap();
    app.tap("button", "Ask").await.unwrap();
    app.goes("offline").await;
    let gone = app.call(Method::AppLifecycle, json!({"event": "reload"}));
    let gone = gone.await.unwrap_err();
    assert_eq!(gone.data.kind, ErrorKind::NotActionable, "{gone:?}");
    assert!(gone.message.contains("offline"), "{}", gone.message);
    app.goes("online").await;
    app.goes("reload").await;
    app.shows(["Online", "None"]).await;
}

/// Firefox would load it past its worker, and then Spul cannot tell.
#[tokio::test]
async fn an_app_with_a_service_worker_may_load_again_offline() {
    for loads_again_first in [false, true] {
        let Some(app) = App::start("").await else {
            return;
        };
        let url = format!("{}/working", serve().await);
        app.open(&url).await.unwrap();
        app.shows(["Sent", "None"]).await;
        if loads_again_first {
            app.goes("reload").await;
        }
        app.goes("offline").await;
        let again = app.call(Method::AppLifecycle, json!({"event": "reload"}));
        let again = again.await;
        if std::env::var("SPUL_BROWSER").as_deref() == Ok("firefox") {
            let refused = again.unwrap_err();
            assert_eq!(refused.data.kind, ErrorKind::NotImplemented, "{refused:?}");
        } else {
            again.unwrap();
            app.shows(["Kept", "None"]).await;
        }
    }
}
