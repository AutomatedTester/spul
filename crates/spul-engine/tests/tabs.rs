//! Tabs that the app opens (`spec/platforms.md`, "Tabs"), through the wired
//! engine and in a real browser (Chrome, or Firefox with
//! `SPUL_BROWSER=firefox`): the session goes into each, and comes back when
//! it closes.
//!
//! These need that browser (see `LaunchOptions::from_env`). Without it a
//! test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as in CI.
//!
//! The links here have `rel=opener`, but for those of the tests about tabs
//! without one: chromedriver before 160 answers nothing more once a page
//! behind Spul's gate opens such a tab.

use std::time::Duration;

use serde_json::{json, Value};
use spul_browser::browser::{BrowserKind, LaunchOptions};
use spul_build::driver::Driver;
use spul_daemon::{Daemon, Dispatch};
use spul_engine::Wired;
use spul_protocol::protocol::{Error, ErrorKind, Method};

const SHOP: &str = "<title>Shop</title><h1>Shop</h1>\
    <a href='/terms' target=_blank rel=opener>Terms</a>\
    <a href='http://bank.test/pay' target=_blank rel=opener>Bank</a>\
    <a href='/file' target=_blank rel=opener>Invoice</a>\
    <form action='/terms' target=_blank rel=opener><button>Read</button></form>\
    <button onclick=\"window.open('/terms')\">Script</button>\
    <button onclick=\"window.open('')\">Empty</button>\
    <button onclick=\"setTimeout(() => window.open('/terms'), 5000)\">Later</button>\
    <button onclick=\"window.open('/sign-in', 'in', 'width=300,height=300')\">Sign in</button>\
    <button onclick=\"this.textContent = 'Tapped ' + event.isTrusted\">Tap</button>\
    <button onclick=\"setTimeout(() => toast.textContent = 'Opened', 300); window.open('/drawn')\">Toast</button>\
    <button onclick=\"window.open('/hands-over')\">Hand over</button>\
    <button onclick=\"window.open('/known')\">Known</button>\
    <button onclick=\"window.open('/closes?100')\">Soon</button>\
    <button onclick=\"window.open('/closes?2000')\">Two seconds</button>\
    <button onclick=\"window.open('/pin')\">Pin</button>\
    <a href='/paper' target=_blank rel=opener>Paper</a>\
    <a href='/alone' target=_blank>Alone</a>\
    <a href='/file' target=_blank>Receipt</a>\
    <a href='/to-file' target=_blank>Statement</a>\
    <a href='/nothing' target=_blank>Nothing</a>\
    <button onclick=\"window.open('/alone', '', 'noopener')\">Cut off</button>\
    <p id=toast></p><p id=user>Nobody</p><p id=clock></p>\
    <script>addEventListener('message', (e) => user.textContent = e.data);\
      setInterval(() => clock.textContent = 'Second ' + Math.round(performance.now() / 1000), 1000)</script>";

const TERMS: &str = "<title>Terms</title><h1>Terms</h1><p id=got>Asking</p>\
    <button onclick=\"this.textContent = 'Agreed ' + event.isTrusted\">Agree</button>\
    <a href='/more'>More</a> <a href='/more' target=_blank rel=opener>Another</a>\
    <script>fetch('/data').then((r) => r.text()).then((text) => got.textContent = text)</script>";

const SIGN_IN: &str = "<title>Sign in</title><input aria-label=Name>\
    <button onclick=\"opener.postMessage('Hello ' + document.querySelector('input').value, '*'); window.close()\">Go</button>";

/// Draws itself from a short timer.
const DRAWN: &str = "<title>Drawn</title><p id=p></p>\
    <script>setTimeout(() => setTimeout(() => p.textContent = 'Drawn', 50), 50)</script>";

/// Starts its work at once, and says how it was opened.
const ALONE: &str = "<title>Alone</title><p id=p></p><script>\
    const from = [document.referrer, `${opener}`, history.length].join(' ');\
    setTimeout(() => fetch('/data').then((r) => r.text())\
      .then((text) => p.textContent = `${text} from ${from}.`), 50)</script>\
    <button onclick=\"this.textContent = 'Agreed ' + event.isTrusted\">Agree</button>";

/// Opens another as it closes.
const HANDS_OVER: &str = "<title>Hands over</title>\
    <button onclick=\"window.open('/more'); window.close()\">On</button>";

/// Closes by itself: at once, or once a timer says so.
const KNOWN: &str = "<title>Known</title><script>addEventListener('load', () => {\
    opener.postMessage('Hello again', '*'); window.close() })</script>";
const CLOSES: &str = "<title>Closes</title><script>setTimeout(() => {\
    opener.postMessage('Bye', '*'); window.close() }, +location.search.slice(1))</script>";

/// Closes as the last key goes down.
const PIN: &str =
    "<title>Pin</title><input aria-label=Pin onkeydown=\"if (this.value.length === 2) {\
    opener.postMessage('Pinned', '*'); window.close() }\">";

const PAPER: &str = "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n\
    2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n\
    3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]>>endobj\n\
    trailer<</Root 1 0 R>>\n%%EOF";

struct App {
    daemon: Daemon,
    session: Value,
    run: Value,
    _dir: tempfile::TempDir,
}

impl App {
    /// A session at the shop, or `None` without a browser.
    async fn open() -> Option<App> {
        let Some(options) = LaunchOptions::from_env() else {
            assert!(
                std::env::var_os("SPUL_REQUIRE_BROWSER").is_none(),
                "SPUL_REQUIRE_BROWSER is set but no driver was found"
            );
            eprintln!("skipped: no driver (set SPUL_CHROMEDRIVER)");
            return None;
        };
        let dir = tempfile::tempdir().unwrap();
        let mut toml = "[world]\nclock = { start = \"2026-01-01T00:00:00Z\" }\n".to_owned();
        for (name, url, more, body) in [
            ("shop", "http://shop.test/", "", SHOP),
            ("terms", "http://shop.test/terms", "", TERMS),
            ("formed", "http://shop.test/terms?", "", TERMS),
            ("data", "http://shop.test/data", "", "Loaded"),
            (
                "more",
                "http://shop.test/more",
                "",
                "<title>More</title><h1>More</h1>",
            ),
            ("in", "http://shop.test/sign-in", "", SIGN_IN),
            ("drawn", "http://shop.test/drawn", "", DRAWN),
            ("alone", "http://shop.test/alone", "", ALONE),
            ("hands", "http://shop.test/hands-over", "", HANDS_OVER),
            ("known", "http://shop.test/known", "", KNOWN),
            ("soon", "http://shop.test/closes?100", "", CLOSES),
            ("closes", "http://shop.test/closes?2000", "", CLOSES),
            ("paper", "http://shop.test/paper", "", PAPER),
            ("pin", "http://shop.test/pin", "", PIN),
            (
                "bank",
                "http://bank.test/pay",
                "",
                "<title>Bank</title><h1>Bank</h1><button>Pay</button>",
            ),
            (
                "file",
                "http://shop.test/file",
                ", content-disposition = \"attachment\"",
                "Paid",
            ),
        ] {
            let kind = match name {
                "paper" => "application/pdf",
                _ => "text/html",
            };
            toml.push_str(&format!(
                "[world.fixtures.{name}]\nmatch = {{ url = \"{url}\" }}\n\
                 response = {{ headers = {{ content-type = \"{kind}\"{more} }}, body = {body:?} }}\n"
            ));
        }
        toml.push_str(
            "[world.fixtures.to-file]\nmatch = { url = \"http://shop.test/to-file\" }\n\
             response = { status = 302, headers = { location = \"/file\" } }\n\
             [world.fixtures.nothing]\nmatch = { url = \"http://shop.test/nothing\" }\n\
             response = { status = 204 }\n",
        );
        std::fs::write(dir.path().join("spul.toml"), toml).unwrap();
        let engine = Wired::new(Driver::new(dir.path()), dir.path().join("timelines"))
            .unwrap()
            .with_browser(Some(options));
        let daemon = Daemon::new(engine);
        let new = daemon.call(Method::SessionNew, json!({})).await.unwrap();
        let app = App {
            daemon,
            session: new["session"].clone(),
            run: new["run"].clone(),
            _dir: dir,
        };
        app.ok(Method::AppOpen, json!({"url": "http://shop.test/"}))
            .await;
        Some(app)
    }

    async fn call(&self, method: Method, mut params: Value) -> Result<Value, Error> {
        params["session"] = self.session.clone();
        tokio::time::timeout(Duration::from_secs(60), self.daemon.call(method, params))
            .await
            .expect("timed out")
    }

    async fn ok(&self, method: Method, params: Value) -> Value {
        self.call(method, params.clone())
            .await
            .unwrap_or_else(|e| panic!("{method:?} {params}: {e:?}"))
    }

    async fn act(&self, intent: &str, role: &str, name: &str, text: Option<&str>) {
        let mut params = json!({"intent": intent, "locator": {"role": role, "name": name}});
        if let Some(text) = text {
            params["text"] = json!(text);
        }
        self.ok(Method::ActPerform, params).await;
    }

    async fn tap(&self, role: &str, name: &str) {
        self.act("tap", role, name, None).await;
    }

    async fn close_tab(&self) -> Result<Value, Error> {
        self.call(Method::AppLifecycle, json!({"event": "close_tab"}))
            .await
    }

    async fn go(&self, event: &str) -> Result<Value, Error> {
        self.call(Method::AppLifecycle, json!({"event": event}))
            .await
    }

    /// The title of the page in front, and its tree.
    async fn page(&self) -> (String, String) {
        let tree = self.ok(Method::TreeGet, json!({})).await;
        let title = tree["root"]["name"].as_str().unwrap().to_owned();
        (title, tree.to_string())
    }

    async fn is_at(&self, title: &str) -> String {
        let (at, tree) = self.page().await;
        assert_eq!(at, title, "{tree}");
        tree
    }

    async fn end(self) {
        self.ok(Method::SessionEnd, json!({})).await;
    }
}

#[tokio::test]
async fn a_link_a_form_and_a_script_each_lead_into_their_tab() {
    let Some(app) = App::open().await else {
        return;
    };
    for (role, name) in [("link", "Terms"), ("button", "Read"), ("button", "Script")] {
        app.tap(role, name).await;
        // The page has settled: what it asked for is there.
        let tree = app.is_at("Terms").await;
        assert!(tree.contains("Loaded"), "{name}: {tree}");
        app.tap("button", "Agree").await;
        assert!(app.is_at("Terms").await.contains("Agreed true"), "{name}");
        app.close_tab().await.unwrap();
        app.is_at("Shop").await;
    }
    app.tap("link", "Bank").await;
    app.is_at("Bank").await;
    app.tap("button", "Pay").await;
    app.close_tab().await.unwrap();
    app.tap("button", "Tap").await;
    assert!(app.is_at("Shop").await.contains("Tapped true"));
    app.end().await;
}

#[tokio::test]
async fn a_tab_opened_from_a_tab_closes_first() {
    let Some(app) = App::open().await else {
        return;
    };
    app.tap("link", "Terms").await;
    app.tap("link", "Another").await;
    app.is_at("More").await;
    app.close_tab().await.unwrap();
    app.is_at("Terms").await;
    app.close_tab().await.unwrap();
    app.is_at("Shop").await;
    let e = app.close_tab().await.unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::NotActionable, "{e:?}");
    app.is_at("Shop").await;
    app.end().await;
}

#[tokio::test]
async fn a_window_that_closes_itself_leads_back() {
    let Some(app) = App::open().await else {
        return;
    };
    app.tap("button", "Sign in").await;
    app.is_at("Sign in").await;
    app.act("type", "textbox", "Name", Some("Ada")).await;
    app.tap("button", "Go").await;
    assert!(app.is_at("Shop").await.contains("Hello Ada"));
    app.tap("button", "Tap").await;
    assert!(app.is_at("Shop").await.contains("Tapped true"));
    app.end().await;
}

#[tokio::test]
async fn a_tab_has_a_history_of_its_own() {
    let Some(app) = App::open().await else {
        return;
    };
    app.tap("link", "Terms").await;
    let e = app.go("back").await.unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::NotActionable, "{e:?}");
    app.is_at("Terms").await;
    app.tap("link", "More").await;
    app.is_at("More").await;
    app.go("back").await.unwrap();
    app.is_at("Terms").await;
    app.close_tab().await.unwrap();
    app.is_at("Shop").await;
    let e = app.go("back").await.unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::NotActionable, "{e:?}");
    app.is_at("Shop").await;
    app.end().await;
}

#[tokio::test]
async fn a_tab_for_a_download_does_not_lead_anywhere() {
    let Some(app) = App::open().await else {
        return;
    };
    app.tap("link", "Invoice").await;
    let (at, tree) = app.page().await;
    // Firefox leaves the empty tab open.
    if at != "Shop" {
        assert_eq!(at, "", "{tree}");
        app.close_tab().await.unwrap();
    }
    app.tap("button", "Tap").await;
    assert!(app.is_at("Shop").await.contains("Tapped true"));
    app.end().await;
}

/// Whether the browser goes on once a page opens a tab without an opener.
/// Take this out once no Chrome before 160 runs these.
async fn goes_on(app: &App, name: &str) -> bool {
    let role = if name == "Cut off" { "button" } else { "link" };
    let tap = json!({"intent": "tap", "locator": {"role": role, "name": name}});
    match app.call(Method::ActPerform, tap).await {
        Ok(_) => true,
        Err(e) if e.message.contains("160 or later") => false,
        Err(e) => panic!("{name}: {e:?}"),
    }
}

/// Chrome often runs the scripts of such a tab before Spul's.
#[tokio::test]
async fn a_tab_without_an_opener_is_watched_from_the_start() {
    let Some(app) = App::open().await else {
        return;
    };
    let names = ["Alone", "Cut off"].repeat(5);
    for name in &names {
        if !goes_on(&app, name).await {
            return;
        }
        let tree = app.is_at("Alone").await;
        let said = "Loaded from http://shop.test/ null 1.";
        assert!(tree.contains(said), "{name}: {tree}");
        app.tap("button", "Agree").await;
        assert!(app.is_at("Alone").await.contains("Agreed true"), "{name}");
        let e = app.go("back").await.unwrap_err();
        assert_eq!(e.data.kind, ErrorKind::NotActionable, "{name}: {e:?}");
        app.close_tab().await.unwrap();
        app.is_at("Shop").await;
    }
    // The run has what the page asked for, and nothing of Spul's.
    let query = json!({"run": app.run, "streams": ["network"]});
    let events = app.daemon.call(Method::TimelineQuery, query).await.unwrap();
    let events = events["events"].as_array().unwrap();
    let count = |phase: &str, url: &str| {
        let of = |e: &&Value| e["body"]["phase"] == phase && e.to_string().contains(url);
        events.iter().filter(of).count()
    };
    for url in ["shop.test/alone\"", "shop.test/data\""] {
        assert_eq!(count("request", url), names.len(), "{url}: {events:?}");
        assert_eq!(count("response", url), names.len(), "{url}: {events:?}");
    }
    app.end().await;
}

#[tokio::test]
async fn a_download_in_a_tab_without_an_opener_does_not_lead_anywhere() {
    let Some(app) = App::open().await else {
        return;
    };
    for name in ["Receipt", "Statement"].repeat(3) {
        if !goes_on(&app, name).await {
            return;
        }
        let (at, tree) = app.page().await;
        // Firefox leaves the empty tab open.
        if at != "Shop" {
            assert_eq!(at, "", "{tree}");
            let browser = std::env::var("SPUL_BROWSER");
            assert_eq!(browser.as_deref(), Ok("firefox"), "{name}");
            app.close_tab().await.unwrap();
        }
    }
    app.tap("button", "Tap").await;
    assert!(app.is_at("Shop").await.contains("Tapped true"));
    app.end().await;
}

#[tokio::test]
async fn a_tab_without_an_opener_that_gets_no_page_is_empty() {
    let Some(app) = App::open().await else {
        return;
    };
    // In Firefox such a tab has no probe in it, and Spul says so.
    let firefox = std::env::var("SPUL_BROWSER").is_ok_and(|b| b == "firefox");
    if firefox || !goes_on(&app, "Nothing").await {
        return;
    }
    app.is_at("").await;
    app.close_tab().await.unwrap();
    app.tap("button", "Tap").await;
    assert!(app.is_at("Shop").await.contains("Tapped true"));
    app.end().await;
}

#[tokio::test]
async fn an_empty_tab_is_a_tab() {
    let Some(app) = App::open().await else {
        return;
    };
    app.tap("button", "Empty").await;
    app.is_at("").await;
    app.close_tab().await.unwrap();
    app.is_at("Shop").await;
    app.end().await;
}

#[tokio::test]
async fn the_clock_of_a_tab_behind_goes_on_and_a_tab_it_opens_comes_next() {
    let Some(app) = App::open().await else {
        return;
    };
    app.tap("link", "Terms").await;
    app.ok(Method::ClockAdvance, json!({"ms": 3000})).await;
    app.close_tab().await.unwrap();
    assert!(app.is_at("Shop").await.contains("Second 3"));
    app.tap("button", "Later").await;
    app.is_at("Shop").await;
    app.ok(Method::ClockAdvance, json!({"ms": 5000})).await;
    let tree = app.is_at("Terms").await;
    assert!(tree.contains("Loaded"), "{tree}");
    app.close_tab().await.unwrap();
    app.is_at("Shop").await;
    app.end().await;
}

#[tokio::test]
async fn a_run_has_what_happened_in_a_tab_and_is_forked_and_promoted_with_it() {
    let Some(app) = App::open().await else {
        return;
    };
    app.tap("link", "Terms").await;
    app.tap("button", "Agree").await;
    let closed = app.close_tab().await.unwrap()["seq"].clone();
    let query = json!({"run": app.run, "streams": ["network", "action", "tree", "frame"]});
    let events = app.daemon.call(Method::TimelineQuery, query).await.unwrap();
    let last = events["events"].as_array().unwrap().last().unwrap()["seq"].clone();
    let events = events["events"].to_string();
    assert!(events.contains("http://shop.test/data"), "{events}");
    assert!(events.contains("\"kind\":\"close_tab\""), "{events}");
    let promoted = app.ok(
        Method::SessionPromote,
        json!({"name": "reads the terms", "language": "typescript", "path": "terms.test.ts"}),
    );
    let promoted = promoted.await.to_string();
    assert!(promoted.contains("close_tab"), "{promoted}");

    // Up to the tab's closing, and then with it.
    app.ok(Method::SessionEnd, json!({})).await;
    let closed = closed.as_u64().unwrap();
    for (seq, title) in [(closed - 1, "Terms"), (last.as_u64().unwrap(), "Shop")] {
        let from = json!({"run": app.run, "seq": seq});
        let fork = app.daemon.call(Method::SessionFork, from).await.unwrap();
        let session = json!({"session": fork["session"]});
        let tree = app
            .daemon
            .call(Method::TreeGet, session.clone())
            .await
            .unwrap();
        assert_eq!(tree["root"]["name"], title, "{tree}");
        app.daemon.call(Method::SessionEnd, session).await.unwrap();
    }
}

#[tokio::test]
async fn a_tab_that_draws_itself_from_a_timer_is_drawn_whatever_its_opener_waited_for() {
    let Some(app) = App::open().await else {
        return;
    };
    app.tap("button", "Toast").await;
    let tree = app.is_at("Drawn").await;
    assert_eq!(tree.matches("Drawn").count(), 2, "{tree}");
    app.close_tab().await.unwrap();
    assert!(app.is_at("Shop").await.contains("Opened"));
    app.end().await;
}

#[tokio::test]
async fn a_tab_that_opens_another_as_it_closes_leads_there() {
    let Some(app) = App::open().await else {
        return;
    };
    app.tap("button", "Hand over").await;
    app.is_at("Hands over").await;
    app.tap("button", "On").await;
    app.is_at("More").await;
    app.close_tab().await.unwrap();
    app.is_at("Shop").await;
    app.end().await;
}

#[tokio::test]
async fn a_tab_that_closes_by_itself_leads_back() {
    let Some(app) = App::open().await else {
        return;
    };
    for (name, says) in [("Known", "Hello again"), ("Soon", "Bye")] {
        app.tap("button", name).await;
        assert!(app.is_at("Shop").await.contains(says), "{name}");
    }
    app.tap("button", "Tap").await;
    app.tap("button", "Two seconds").await;
    app.is_at("Closes").await;
    app.ok(Method::ClockAdvance, json!({"ms": 3000})).await;
    assert!(app.is_at("Shop").await.contains("Bye"));
    app.tap("button", "Pin").await;
    app.act("type", "textbox", "Pin", Some("123")).await;
    assert!(app.is_at("Shop").await.contains("Pinned"));
    app.end().await;
}

/// Firefox shows a PDF in a page of its own, which Spul takes for one that is
/// still loading, in the same tab too.
#[tokio::test]
async fn a_tab_with_a_pdf_can_be_closed() {
    if LaunchOptions::from_env().is_some_and(|o| o.browser == BrowserKind::Firefox) {
        return;
    }
    let Some(app) = App::open().await else {
        return;
    };
    app.tap("link", "Paper").await;
    let (at, _) = app.page().await;
    if at != "Shop" {
        app.close_tab().await.unwrap();
    }
    app.tap("button", "Tap").await;
    assert!(app.is_at("Shop").await.contains("Tapped true"));
    app.end().await;
}

#[tokio::test]
async fn a_new_tab_is_offline_as_the_first_one_is() {
    let Some(app) = App::open().await else {
        return;
    };
    app.go("offline").await.unwrap();
    let start = std::time::Instant::now();
    app.tap("link", "Terms").await;
    assert_ne!(app.page().await.0, "Shop");
    // The browser's own error page never finishes loading in Firefox.
    assert!(start.elapsed() < Duration::from_secs(15));
    app.close_tab().await.unwrap();
    app.is_at("Shop").await;
    app.go("online").await.unwrap();
    app.tap("link", "Terms").await;
    assert!(app.is_at("Terms").await.contains("Loaded"));
    app.end().await;
}

#[tokio::test]
async fn the_address_and_a_reload_are_those_of_the_tab_in_front() {
    let Some(app) = App::open().await else {
        return;
    };
    let is_at = |url: &str| json!({"expect": {"url": url}});
    app.tap("link", "Terms").await;
    app.tap("button", "Agree").await;
    for event in ["reload", "close_tab"] {
        let here = app
            .ok(Method::AssertState, is_at("http://shop.test/terms"))
            .await;
        assert_eq!(here["outcome"], "pass", "before {event}: {here}");
        app.go(event).await.unwrap();
        if event == "reload" {
            let tree = app.is_at("Terms").await;
            assert!(
                tree.contains("Loaded") && !tree.contains("Agreed"),
                "{tree}"
            );
        }
    }
    let back = app
        .ok(Method::AssertState, is_at("http://shop.test/"))
        .await;
    assert_eq!(back["outcome"], "pass", "{back}");
    app.is_at("Shop").await;
    app.end().await;
}
