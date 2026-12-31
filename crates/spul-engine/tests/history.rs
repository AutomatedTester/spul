//! One step back or forward in the browser's history, and loading a page
//! again (`app.lifecycle`),
//! through the wired engine and in a real browser (Chrome, or Firefox with
//! `SPUL_BROWSER=firefox`): each settles where it led, however slow the
//! server, and fails as the app's failure when there is no such step.
//!
//! These need that browser (see `LaunchOptions::try_from_env`). Without it
//! a test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as in CI.

use std::{sync::Arc, time::Duration};

use serde_json::{json, Value};
use spul_browser::browser::LaunchOptions;
use spul_build::driver::Driver;
use spul_daemon::{Daemon, Dispatch};
use spul_engine::Wired;
use spul_protocol::{
    protocol::{Error, ErrorKind, Method},
    timeline::RunOutcome,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::Notify,
};

/// A single-page app: each screen asks the server for its name, and says so
/// a little later.
const APP: &str = "<!doctype html><title>App</title><main></main>\
    <button onclick=\"history.pushState(null, '', '/app?basket'); show()\">Basket</button>\
    <script>\
    async function show() {\
      const name = await (await fetch('/name' + location.search)).text();\
      document.querySelector('main').innerHTML = `<h1>${name}</h1>`;\
    }\
    addEventListener('popstate', show);\
    show();\
    </script>";

/// Refuses each move in the history.
const STUBBORN: &str = "<!doctype html><title>Stubborn</title>\
    <button onclick=\"history.pushState(null, '', '/stubborn?on')\">On</button>\
    <script>navigation.addEventListener('navigate', (e) => {\
      if (e.navigationType === 'traverse') e.preventDefault();\
    })</script>";

/// Shows the title of the page in its frame, which is of another origin if
/// the query names one. The button leads the frame on, and asks
/// the server for things until the frame is there.
const FRAMED: &str = "<!doctype html><title>Framed</title><h1></h1>\
    <button onclick='turn()'>Turn</button><iframe></iframe>\
    <script>\
    const [heading] = document.getElementsByTagName('h1');\
    const page = (title) => `${location.search.slice(1)}/page/${title}`;\
    addEventListener('message', (e) => { heading.textContent = e.data; });\
    document.querySelector('iframe').src = page('First');\
    async function turn() {\
      frames[0].location = page('Second');\
      while (heading.textContent !== 'Second') await fetch('/name');\
    }\
    </script>";

/// Answers a step back by going elsewhere, as an app does whose person has
/// signed out.
const GUARDED: &str = "<!doctype html><title>Guarded</title>\
    <button onclick=\"history.pushState(null, '', '/guarded?on')\">On</button>\
    <script>addEventListener('popstate', () => location.replace('/slow/Login'))</script>";

/// Loads its second screen again by itself, once the server says so, which
/// no wait of Spul's is for (see `Restless`).
const RESTLESS: &str = "<!doctype html><title>Restless</title><h1></h1>\
    <button onclick=\"history.pushState(null, '', '/restless?on'); show()\">On</button>\
    <script>\
    const reloaded = performance.getEntriesByType('navigation')[0].type === 'reload';\
    const show = async () => {\
      await fetch('/slow/name');\
      document.querySelector('h1').textContent = location.search ? 'Second' : 'First';\
      if (reloaded) fetch('/restless/again');\
    };\
    addEventListener('popstate', show);\
    show();\
    if (!reloaded) new EventSource('/restless/turn').onmessage = () => location.reload();\
    </script>";

/// A frame of its own history, busy enough to hear of a step late.
const SCREENS: &str = "<!doctype html><title>Screens</title><script>\
    const show = async () => {\
      await fetch('/name');\
      top.postMessage(location.search ? 'Second' : 'First', '*');\
    };\
    addEventListener('popstate', show);\
    addEventListener('message', () => { history.pushState(null, '', '?on'); show(); });\
    show();\
    setInterval(() => {\
      const end = performance.now() + 75;\
      while (performance.now() < end);\
    }, 80);\
    </script>";

/// Serves the pages above, and `/page/<title>`, whose link leads to the URL
/// in its query. It takes `/slow/<title>` a
/// while to come, also when it is gone back to: a page with an `unload`
/// handler is not put aside to be shown again.
async fn serve() -> u16 {
    serve_with(Arc::default()).await
}

/// When the page of `RESTLESS` is to load again, and when it has.
#[derive(Default)]
struct Restless {
    turn: Notify,
    again: Notify,
}

async fn serve_with(restless: Arc<Restless>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            let restless = restless.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = tcp.read(&mut buf).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                let url = request.split(' ').nth(1).unwrap_or("/");
                let (path, query) = url.split_once('?').unwrap_or((url, ""));
                let mut parts = path.trim_start_matches('/').split('/');
                let (what, title) = (parts.next().unwrap(), parts.next().unwrap_or_default());
                match (what, title) {
                    ("restless", "turn") => {
                        let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n";
                        let _ = tcp.write_all(head.as_bytes()).await;
                        restless.turn.notified().await;
                        let _ = tcp.write_all(b"data: turn\n\n").await;
                        return;
                    }
                    ("restless", "again") => restless.again.notify_one(),
                    _ => {}
                }
                let html = match what {
                    "app" => APP.to_owned(),
                    "stubborn" => STUBBORN.to_owned(),
                    "framed" => FRAMED.to_owned(),
                    "guarded" => GUARDED.to_owned(),
                    "restless" => RESTLESS.to_owned(),
                    "screens" => SCREENS.to_owned(),
                    "around" => format!(
                        "<!doctype html><title>Around</title>\
                         <button onclick='on()'>On</button><h1></h1>\
                         <script>\
                         const [heading] = document.getElementsByTagName('h1');\
                         addEventListener('message', (e) => {{ heading.textContent = e.data; }});\
                         async function on() {{\
                           while (!heading.textContent) await fetch('/name');\
                           frames[0].postMessage('on', '*');\
                           while (heading.textContent !== 'Second') await fetch('/name');\
                         }}\
                         </script>\
                         <iframe src='{query}/screens'></iframe>"
                    ),
                    "name" if query.is_empty() => "Catalogue".to_owned(),
                    "name" => "Basket".to_owned(),
                    _ => format!(
                        "<!doctype html><title>{title}</title><h1>{title}</h1>\
                         <a href='{query}'>On</a>\
                         <script>top === self || top.postMessage(document.title, '*')</script>"
                    ),
                };
                let more = if what == "slow" {
                    tokio::time::sleep(Duration::from_millis(1500)).await;
                    "cache-control: no-store\r\n"
                } else {
                    ""
                };
                let unload = if what == "slow" {
                    "<script>addEventListener('unload', () => {})</script>"
                } else {
                    ""
                };
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\n{more}content-length: {}\r\nconnection: close\r\n\r\n{html}{unload}",
                    html.len() + unload.len()
                );
                let _ = tcp.write_all(reply.as_bytes()).await;
            });
        }
    });
    port
}

/// A session on an app, in an engine of its own.
struct App {
    daemon: Daemon,
    session: String,
    run: String,
    _dir: tempfile::TempDir,
    timelines: std::path::PathBuf,
}

impl App {
    async fn start() -> Option<App> {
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
        let timelines = dir.path().join("timelines");
        let engine = Wired::new(Driver::new(dir.path()), &timelines)
            .unwrap()
            .with_browser(Some(options));
        let mut app = App {
            daemon: Daemon::new(engine),
            session: String::new(),
            run: String::new(),
            _dir: dir,
            timelines,
        };
        let new = app.ok(Method::SessionNew, json!({})).await;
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

    async fn ok(&self, method: Method, params: Value) -> Value {
        self.call(method, params.clone())
            .await
            .unwrap_or_else(|e| panic!("{} {params}: {e:?}", method.as_str()))
    }

    async fn open(&self, url: &str) {
        self.ok(Method::AppOpen, json!({"url": url})).await;
    }

    async fn tap(&self, role: &str, name: &str) {
        let locator = json!({"role": role, "name": name});
        let done = self
            .ok(
                Method::ActPerform,
                json!({"intent": "tap", "locator": locator}),
            )
            .await;
        assert_eq!(done["outcome"], "pass", "{done}");
    }

    async fn go(&self, event: &str) -> Result<Value, Error> {
        self.call(Method::AppLifecycle, json!({"event": event}))
            .await
    }

    /// Goes back or forward, and checks that it settled where `heading` is
    /// shown.
    async fn goes(&self, event: &str, heading: &str) {
        let went = self.go(event).await;
        let went = went.unwrap_or_else(|e| panic!("{event} to {heading}: {e:?}"));
        self.shows(heading).await;
        assert!(went["version"].as_u64().unwrap() >= 1, "{went}");
    }

    async fn shows(&self, heading: &str) {
        let tree = self.ok(Method::TreeGet, json!({})).await.to_string();
        assert!(tree.contains(&format!(r#""{heading}""#)), "{tree}");
    }

    /// Goes where there is no step to, which is the app's failure.
    async fn goes_nowhere(&self, event: &str) {
        let e = self.go(event).await.unwrap_err();
        assert_eq!(e.data.kind, ErrorKind::NotActionable, "{event}: {e:?}");
        assert!(e.message.contains(event), "{}", e.message);
    }

    async fn events(&self) -> Vec<Value> {
        let got = self
            .ok(Method::TimelineQuery, json!({"run": self.run}))
            .await;
        got["events"].as_array().unwrap().clone()
    }

    async fn end(&self) -> RunOutcome {
        self.ok(Method::SessionEnd, json!({})).await;
        let store = spul_timeline::Store::open(self.timelines.clone()).unwrap();
        store.run_info(&self.run).unwrap().outcome
    }
}

#[tokio::test]
async fn back_and_forward_move_between_the_screens_of_a_single_page_app() {
    let Some(app) = App::start().await else {
        return;
    };
    let port = serve().await;
    app.open(&format!("http://127.0.0.1:{port}/app")).await;
    app.shows("Catalogue").await;
    app.tap("button", "Basket").await;
    app.shows("Basket").await;
    app.goes("back", "Catalogue").await;
    app.goes("forward", "Basket").await;
    app.goes("back", "Catalogue").await;

    // Each is an action of the run, and what the app did follows from it.
    let events = app.events().await;
    let seq = |kind: &str| {
        let is = |e: &&Value| {
            e["stream"] == "action"
                && e["body"] == json!({"source": "spul", "event": "lifecycle", "kind": kind})
        };
        events.iter().find(is).expect(kind)["seq"].to_string()
    };
    for (kind, asked) in [("back", "/name"), ("forward", "/name?basket")] {
        let cause = seq(kind);
        let from_it: Vec<&Value> = events.iter().filter(|e| e["cause"] == cause).collect();
        assert!(
            from_it.iter().any(|e| {
                e["body"]["url"]
                    .as_str()
                    .is_some_and(|url| url.ends_with(asked))
            }),
            "{kind}: {from_it:?}"
        );
        assert!(
            from_it.iter().any(|e| e["stream"] == "tree"),
            "{kind}: {from_it:?}"
        );
    }
    assert_eq!(app.end().await, RunOutcome::Pass);
}

#[tokio::test]
async fn back_and_forward_settle_on_another_page_however_slow_it_is() {
    let Some(app) = App::start().await else {
        return;
    };
    let port = serve().await;
    let other = format!("http://localhost:{port}");
    for what in ["page", "slow"] {
        // Another page of the same origin, then one of another origin.
        app.open(&format!("http://127.0.0.1:{port}/{what}/One"))
            .await;
        app.open(&format!(
            "http://127.0.0.1:{port}/page/Two?{other}/{what}/Three"
        ))
        .await;
        app.tap("link", "On").await;
        app.shows("Three").await;
        app.goes("back", "Two").await;
        app.goes("back", "One").await;
        app.goes("forward", "Two").await;
        app.goes("forward", "Three").await;
    }
    assert_eq!(app.end().await, RunOutcome::Pass);
}

#[tokio::test]
async fn a_step_can_move_only_a_frame() {
    let Some(app) = App::start().await else {
        return;
    };
    let port = serve().await;
    for origin in [String::new(), format!("http://localhost:{port}")] {
        app.open(&format!("http://127.0.0.1:{port}/framed?{origin}"))
            .await;
        app.shows("First").await;
        app.tap("button", "Turn").await;
        app.shows("Second").await;
        app.goes("back", "First").await;
        app.goes("forward", "Second").await;
        app.goes("back", "First").await;
    }
    app.end().await;
}

/// A page with frames is asked for its frames' history too, so it need not
/// go and see, which would lose what was done on it.
#[tokio::test]
async fn a_first_page_whose_frame_has_moved_stays_as_it_is() {
    let Some(app) = App::start().await else {
        return;
    };
    let port = serve().await;
    app.open(&format!("http://127.0.0.1:{port}/framed?")).await;
    app.tap("button", "Turn").await;
    app.goes("back", "First").await;
    let pages = |events: Vec<Value>| {
        let asked = |e: &&Value| {
            let url = e["body"]["url"].as_str().unwrap_or_default();
            e["body"]["phase"] == "request" && url.ends_with("/framed?")
        };
        events.iter().filter(asked).count()
    };
    app.goes_nowhere("back").await;
    assert_eq!(pages(app.events().await), 1, "the page was loaded again");
    app.goes("forward", "Second").await;
    app.end().await;
}

#[tokio::test]
async fn a_step_within_a_frame_of_another_site_settles_once_the_frame_has_made_it() {
    let Some(app) = App::start().await else {
        return;
    };
    let port = serve().await;
    app.open(&format!(
        "http://127.0.0.1:{port}/around?http://localhost:{port}"
    ))
    .await;
    app.tap("button", "On").await;
    for _ in 0..5 {
        app.goes("back", "First").await;
        app.goes("forward", "Second").await;
    }
    app.end().await;
}

#[tokio::test]
async fn a_step_the_app_answers_by_going_elsewhere_settles_there() {
    let Some(app) = App::start().await else {
        return;
    };
    let port = serve().await;
    app.open(&format!("http://127.0.0.1:{port}/guarded")).await;
    app.tap("button", "On").await;
    app.goes("back", "Login").await;
    assert_eq!(app.end().await, RunOutcome::Pass);
}

#[tokio::test]
async fn a_page_that_loaded_again_by_itself_does_not_pass_for_the_step() {
    let Some(app) = App::start().await else {
        return;
    };
    let restless = Arc::new(Restless::default());
    let port = serve_with(restless.clone()).await;
    app.open(&format!("http://127.0.0.1:{port}/restless")).await;
    app.tap("button", "On").await;
    app.shows("Second").await;
    // The page loads again, behind the test's back.
    restless.turn.notify_one();
    let again = tokio::time::timeout(Duration::from_secs(60), restless.again.notified());
    again.await.expect("the page did not load again");
    // And until it has told Spul that it is idle. Too short a time here could
    // only hide the fault this looks for.
    tokio::time::sleep(Duration::from_secs(1)).await;
    app.goes("back", "First").await;
    assert_eq!(app.end().await, RunOutcome::Pass);
}

#[tokio::test]
async fn an_app_that_refuses_to_go_stays_where_it_is() {
    let Some(app) = App::start().await else {
        return;
    };
    let port = serve().await;
    app.open(&format!("http://127.0.0.1:{port}/stubborn")).await;
    // The browser lets a page refuse only after a person has used it.
    app.tap("button", "On").await;
    app.goes("back", "On").await;
    let events = app.events().await;
    let last = events.iter().rfind(|e| e["stream"] == "tree");
    assert!(last.unwrap().to_string().contains("Stubborn"), "{events:?}");
    assert_eq!(app.end().await, RunOutcome::Pass);
}

#[tokio::test]
async fn with_no_step_to_go_to_the_app_has_failed_and_the_page_stays() {
    let Some(app) = App::start().await else {
        return;
    };
    let port = serve().await;
    // Nothing is open: the tab's own empty page is no place to go from.
    app.goes_nowhere("back").await;
    app.open(&format!("http://127.0.0.1:{port}/page/One")).await;
    let asked = |events: Vec<Value>| {
        let requests = events.iter().filter(|e| e["body"]["phase"] == "request");
        requests.count()
    };
    let before = asked(app.events().await);
    for event in ["back", "forward", "back"] {
        app.goes_nowhere(event).await;
        app.shows("One").await;
    }
    assert_eq!(
        asked(app.events().await),
        before,
        "the page was loaded again"
    );
    assert_eq!(app.end().await, RunOutcome::Fail);
}

/// The page's own history says nothing of another origin's pages, so it
/// cannot tell that this one is the first.
#[tokio::test]
async fn the_first_page_is_the_end_also_after_coming_back_from_another_origin() {
    let Some(app) = App::start().await else {
        return;
    };
    let port = serve().await;
    app.open(&format!(
        "http://127.0.0.1:{port}/page/One?http://localhost:{port}/page/Two"
    ))
    .await;
    app.tap("link", "On").await;
    app.goes("back", "One").await;
    app.goes_nowhere("back").await;
    app.shows("One").await;
    // It is still an app one can use.
    app.goes("forward", "Two").await;
    app.end().await;
}

#[tokio::test]
async fn what_spul_cannot_send_is_never_the_apps_failure() {
    let Some(app) = App::start().await else {
        return;
    };
    let port = serve().await;
    app.open(&format!("http://127.0.0.1:{port}/page/One")).await;
    let e = app.go("background").await.unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::NotImplemented, "{e:?}");
    let e = app.go("install_over").await.unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::InvalidParams, "{e:?}");
    let choices = e.data.choices.unwrap();
    let choices: Vec<&str> = choices.iter().map(|c| c.value.as_str()).collect();
    assert!(choices.contains(&"back"), "{choices:?}");
    assert!(!choices.contains(&"install_over"), "{choices:?}");
    app.end().await;
}

#[tokio::test]
async fn a_reload_keeps_the_address_and_loses_what_the_page_had_in_memory() {
    let Some(app) = App::start().await else {
        return;
    };
    let port = serve().await;
    app.open(&format!("http://127.0.0.1:{port}/app")).await;
    app.tap("button", "Basket").await;
    app.shows("Basket").await;
    let loads = |events: &[Value]| {
        let page = |e: &&Value| {
            let url = e["body"]["url"].as_str();
            e["body"]["phase"] == "request" && url.is_some_and(|url| url.contains("/app"))
        };
        events.iter().filter(page).count()
    };
    assert_eq!(loads(&app.events().await), 1);
    app.goes("reload", "Basket").await;

    let events = app.events().await;
    assert_eq!(loads(&events), 2, "{events:#?}");
    let reload = json!({"source": "spul", "event": "lifecycle", "kind": "reload"});
    let is = |e: &&Value| e["stream"] == "action" && e["body"] == reload;
    let seq = events.iter().find(is).expect("reload")["seq"].to_string();
    let tree = |e: &Value| e["stream"] == "tree" && e["cause"] == seq;
    assert!(events.iter().any(tree), "{events:#?}");
    // It is no step in the history.
    app.goes("back", "Catalogue").await;
    assert_eq!(app.end().await, RunOutcome::Pass);
}

#[tokio::test]
async fn a_reload_settles_on_the_new_page_however_slow_it_is() {
    let Some(app) = App::start().await else {
        return;
    };
    let restless = Arc::new(Restless::default());
    let port = serve_with(restless.clone()).await;
    app.open(&format!("http://127.0.0.1:{port}/slow/One")).await;
    app.goes("reload", "One").await;

    // One that has just loaded again by itself does not pass for it.
    app.open(&format!("http://127.0.0.1:{port}/restless")).await;
    restless.turn.notify_one();
    restless.again.notified().await;
    app.goes("reload", "First").await;
    app.end().await;
}

#[tokio::test]
async fn with_no_page_open_there_is_none_to_reload() {
    let Some(app) = App::start().await else {
        return;
    };
    let e = app.go("reload").await.unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::NotActionable, "{e:?}");
    assert!(e.message.contains("no page"), "{}", e.message);
    app.end().await;
}
