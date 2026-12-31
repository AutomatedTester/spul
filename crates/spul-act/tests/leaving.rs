//! Actions that send the page to another one, in a real browser (Chrome, or
//! Firefox with `SPUL_BROWSER=firefox`), through the whole action pipeline:
//! each settles on the page it leads to, however slow the server, and on the
//! same page when no other comes.
//!
//! These need that browser (see `LaunchOptions::try_from_env`). Without it
//! a test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as it
//! is in CI.

use std::{sync::Arc, time::Duration};

use serde_json::{json, Value};
use spul_act::{settle, Actor, SettleFrom};
use spul_browser::{
    browser::{Browser, BrowserKind, LaunchOptions},
    BrowserSession,
};
use spul_protocol::{
    protocol::{ActPerformParams, Intent, Locator},
    timeline::{Origin, RunOutcome, Stream},
    tool::ToolResult,
};
use spul_semantic::{web::WebTree, TreeSource};
use spul_timeline::{Hash, TimelineWriter};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::timeout,
};

const IDLE_PROBE: &str = include_str!("../../../probe/web/generated/idle.js");

const CLOCK_PROBE: &str = include_str!("../../../probe/web/generated/clock.js");

/// The ceiling an action settles within.
const CEILING: Duration = Duration::from_secs(30);

/// How long the server thinks before it answers: not at all, about as long
/// as a page takes to go quiet, and far longer.
const DELAYS_MS: [u64; 4] = [0, 20, 60, 500];

/// A timeline that keeps nothing: these tests read the page, not the run.
struct Discard;

impl TimelineWriter for Discard {
    fn run(&self) -> &str {
        "leaving"
    }
    fn append_from(
        &self,
        _: Stream,
        _: Option<&str>,
        _: Option<&Origin>,
        _: Value,
    ) -> ToolResult<u64> {
        Ok(0)
    }
    fn put_blob(&self, _: &[u8]) -> ToolResult<Hash> {
        Ok(Hash(format!("sha256:{:064x}", 0)))
    }
    fn declare_nondeterminism(&self, _: &str) -> ToolResult<()> {
        Ok(())
    }
    fn finish(&self, _: RunOutcome) -> ToolResult<()> {
        Ok(())
    }
}

async fn within<T>(f: impl std::future::Future<Output = T>) -> T {
    timeout(Duration::from_secs(60), f)
        .await
        .expect("timed out")
}

/// Serves, after the delay its path names (`/receipt/60`), a receipt, a
/// download or no content; and at `/` a page that leads to each.
async fn serve() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = tcp.read(&mut buf).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                let path = request.split(' ').nth(1).unwrap_or("/");
                let mut parts = path.trim_start_matches('/').split(['/', '?']);
                let what = parts.next().unwrap_or_default();
                let delay = parts.next().and_then(|d| d.parse().ok()).unwrap_or(0);
                tokio::time::sleep(Duration::from_millis(delay)).await;
                let (status, more, html) = match what {
                    "receipt" => (
                        "200 OK",
                        "",
                        "<!doctype html><title>Receipt</title>\
                         <button onclick='history.back()'>Back</button>\
                         <button onclick='navigation.back()'>Return</button>"
                            .to_owned(),
                    ),
                    "fresh" => (
                        "200 OK",
                        "cache-control: no-store\r\n",
                        "<!doctype html><title>Fresh</title><a href='/receipt/0'>On</a>".to_owned(),
                    ),
                    "file" => (
                        "200 OK",
                        "content-disposition: attachment; filename=receipt.txt\r\n",
                        "Paid".to_owned(),
                    ),
                    "nothing" => ("204 No Content", "", String::new()),
                    "mail" => (
                        "302 Found",
                        "location: mailto:shop@a.test\r\n",
                        String::new(),
                    ),
                    // Chrome refuses to start a program for this one.
                    "program" => (
                        "302 Found",
                        "location: vnd.ms.radio:shop\r\n",
                        String::new(),
                    ),
                    _ => ("200 OK", "", home()),
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: text/html\r\n{more}content-length: {}\r\nconnection: close\r\n\r\n{html}",
                    html.len()
                );
                let _ = tcp.write_all(reply.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}/")
}

/// A page with a link, a script's button and a form for each delay, and
/// actions that bring no page here.
fn home() -> String {
    let mut html = "<!doctype html><title>Home</title>\
                    <a href='/file/60'>Download</a> <a href='/nothing/60'>Ping</a>\
                    <a href='/mail/60'>Mail</a> <a href='/program/60'>Program</a>\
                    <a href='data:text/html,x'>Blocked</a>\
                    <a href='/refused'>Refused</a> <a href='/routed'>Routed</a>\
                    <a href='/called'>Called</a>\
                    <form action='/receipt/60' target=_blank><button>New tab</button></form>\
                    <script>navigation.addEventListener('navigate', (e) => {\
                      if (e.destination.url.endsWith('/routed'))\
                        e.intercept({handler: () => new Promise(() => {})});\
                      if (e.destination.url.endsWith('/called'))\
                        NavigateEvent.prototype.intercept.call(e, {handler: () => new Promise(() => {})});\
                    })</script>\
                    <button onclick='this.title = \"Pressed\"'>Press</button>\
                    <button onclick='history.forward()'>Nowhere</button>"
        .to_owned();
    for delay in DELAYS_MS {
        html += &format!(
            "<p><a href='/receipt/{delay}'>Link {delay}</a>\
             <button onclick=\"location.href = '/receipt/{delay}'\">Script {delay}</button>\
             <button onclick=\"location.href = '/other/{delay}'; \
             location.href = '/receipt/{delay}'\">Twice {delay}</button>\
             <button onclick=\"location.href = '/receipt/{delay}'; \
             setTimeout(() => location.href = '/receipt/{delay}', 10)\">Again {delay}</button>\
             <form action='/receipt/{delay}'><input name=q aria-label='Form {delay}'></form>\
             <select aria-label='List {delay}' onchange='location.href = this.value'>\
             <option value=''>Stay<option value='/receipt/{delay}'>Go</select>"
        );
    }
    html
}

/// Launches the browser the environment names, if it names one.
async fn launch() -> Option<Arc<Browser>> {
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
    Some(Arc::new(within(Browser::launch(&options)).await.unwrap()))
}

/// A browser, or a tab in a user context of its own, with both probes in
/// every page.
struct App<S = Browser> {
    browser: Arc<S>,
    tree: WebTree,
    url: String,
}

impl<S: BrowserSession + 'static> App<S> {
    /// Installs the probes, and a virtual clock too, if given what starts
    /// it.
    async fn install(browser: Arc<S>, clock: Option<&str>, url: String) -> App<S> {
        let tree = within(WebTree::install(browser.clone())).await.unwrap();
        if let Some(config) = clock {
            let start = format!(
                "(send) => {{\n{CLOCK_PROBE}\n__spulClock.installClock(send, {config});\n}}"
            );
            within(browser.add_preload_script(&start)).await.unwrap();
        }
        within(browser.add_preload_script(&format!(
            "(send) => {{\n{IDLE_PROBE}\n\
             const spul = (globalThis.__spulProbe ??= {{\n\
               handlers: {{}},\n\
               call(command) {{ return this.handlers[command.type](command); }},\n\
             }});\n\
             __spulIdle.startIdle(window, send, () => spul.version ?? 1);\n}}"
        )))
        .await
        .unwrap();
        App { browser, tree, url }
    }

    async fn open(&self) {
        within(self.browser.navigate(&self.url)).await.unwrap();
        within(settle(self.browser.as_ref(), SettleFrom::Load, CEILING))
            .await
            .unwrap();
    }

    /// Performs an action, which must pass, and says which page it settled
    /// on.
    async fn act(&self, intent: Intent, role: &str, name: &str, text: Option<&str>) -> String {
        let mut actor = Actor::new(self.browser.as_ref(), &self.tree, &Discard);
        actor.config.idle_ceiling = CEILING;
        within(actor.perform(&ActPerformParams {
            session: "s".into(),
            intent,
            locator: Some(Locator {
                role: Some(role.into()),
                name: Some(name.into()),
                ..Locator::default()
            }),
            text: text.map(str::to_owned),
            ..ActPerformParams::default()
        }))
        .await
        .unwrap_or_else(|e| panic!("{intent:?} {name}: {e:?}"));
        within(self.tree.snapshot()).await.unwrap().1.name
    }
}

impl App {
    async fn launch() -> Option<App> {
        Self::launch_with(None).await
    }

    /// Launches with a virtual clock too, if given what starts it.
    async fn launch_with(clock: Option<&str>) -> Option<App> {
        Some(Self::install(launch().await?, clock, serve().await).await)
    }

    /// Refuses requests for a path, as a gated world does.
    async fn refuse(&self, path: &str) {
        let (browser, path) = (Arc::clone(&self.browser), path.to_owned());
        let bidi = browser.bidi();
        let mut requests = bidi.events_where(|e| e.method == "network.beforeRequestSent");
        let events = json!({"events": ["network.beforeRequestSent"]});
        within(bidi.command("session.subscribe", events))
            .await
            .unwrap();
        let pattern = json!({"type": "pattern", "pathname": path});
        let intercept = json!({"phases": ["beforeRequestSent"], "urlPatterns": [pattern]});
        within(bidi.command("network.addIntercept", intercept))
            .await
            .unwrap();
        let browser = Arc::downgrade(&browser);
        tokio::spawn(async move {
            while let Some(request) = requests.recv().await {
                let Some(browser) = browser.upgrade() else {
                    return;
                };
                if request.params["isBlocked"] == true {
                    let id = &request.params["request"]["request"];
                    browser
                        .bidi()
                        .send_and_forget("network.failRequest", json!({"request": id}));
                }
            }
        });
    }

    /// When the page was loaded, which a page shown again keeps.
    async fn loaded_at(&self) -> Value {
        self.run("performance.timeOrigin").await
    }

    /// Runs a script in the page, behind the actions' back.
    async fn run(&self, script: &str) -> Value {
        let params = json!({
            "functionDeclaration": format!("() => {script}"),
            "target": {"context": self.browser.context()},
            "awaitPromise": false,
        });
        let bidi = self.browser.bidi();
        let reply = within(bidi.command("script.callFunction", params)).await;
        // Between two pages there may be nothing to run it in.
        reply.map_or(Value::Null, |r| r["result"]["value"].clone())
    }

    async fn close(self) {
        drop(self.tree);
        let browser =
            Arc::try_unwrap(self.browser).unwrap_or_else(|_| panic!("browser still shared"));
        within(browser.close()).await.unwrap();
    }
}

#[tokio::test]
async fn an_action_that_leads_to_another_page_settles_there() {
    let Some(app) = App::launch().await else {
        return;
    };
    for delay in DELAYS_MS {
        app.open().await;
        let page = app
            .act(Intent::Tap, "link", &format!("Link {delay}"), None)
            .await;
        assert_eq!(page, "Receipt", "link, {delay} ms");

        for script in ["Script", "Twice", "Again"] {
            app.open().await;
            let page = app
                .act(Intent::Tap, "button", &format!("{script} {delay}"), None)
                .await;
            assert_eq!(page, "Receipt", "{script}, {delay} ms");
        }

        app.open().await;
        let field = format!("Form {delay}");
        let page = app
            .act(Intent::Type, "textbox", &field, Some("tea\n"))
            .await;
        assert_eq!(page, "Receipt", "form, {delay} ms");

        app.open().await;
        let list = format!("List {delay}");
        let page = app.act(Intent::Choose, "combobox", &list, Some("Go")).await;
        assert_eq!(page, "Receipt", "list, {delay} ms");
    }
    app.close().await;
}

#[tokio::test]
async fn an_action_on_a_page_a_new_tab_hid_settles_on_the_page_it_leads_to() {
    let Some(app) = App::launch().await else {
        return;
    };
    app.open().await;
    app.act(Intent::Tap, "button", "New tab", None).await;
    for delay in DELAYS_MS {
        app.open().await;
        let page = app
            .act(Intent::Tap, "link", &format!("Link {delay}"), None)
            .await;
        assert_eq!(page, "Receipt", "{delay} ms");
    }
    app.close().await;
}

/// Firefox shows one page at a time, so all but one of these are hidden.
#[tokio::test]
async fn actions_in_several_user_contexts_at_once_each_settle_on_their_own_page() {
    let Some(browser) = launch().await else {
        return;
    };
    let url = serve().await;
    let mut contexts = tokio::task::JoinSet::new();
    for n in 0..3 {
        let tab = Arc::new(within(browser.isolated()).await.unwrap());
        let app = App::install(tab, None, url.clone()).await;
        contexts.spawn(async move {
            for delay in DELAYS_MS {
                for (role, kind) in [("link", "Link"), ("button", "Script")] {
                    app.open().await;
                    let page = app
                        .act(Intent::Tap, role, &format!("{kind} {delay}"), None)
                        .await;
                    assert_eq!(page, "Receipt", "context {n}: {kind}, {delay} ms");
                }
            }
            app.open().await;
            // Last, as the new tab comes to the front of this context.
            let page = app.act(Intent::Tap, "button", "New tab", None).await;
            assert_eq!(page, "Receipt", "context {n}: new tab");
        });
    }
    while let Some(done) = contexts.join_next().await {
        done.unwrap();
    }
    let browser = Arc::try_unwrap(browser).unwrap_or_else(|_| panic!("browser still shared"));
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn an_action_whose_navigation_brings_no_page_settles_where_it_is() {
    let Some(app) = App::launch().await else {
        return;
    };
    app.refuse("/refused").await;
    for (role, name) in [
        ("link", "Download"),
        ("link", "Ping"),
        ("link", "Mail"),
        ("link", "Program"),
        ("link", "Blocked"),
        ("link", "Refused"),
        ("link", "Routed"),
        ("link", "Called"),
        ("button", "New tab"),
        ("button", "Nowhere"),
    ] {
        // Chrome would open the mail program of whoever runs the test. Spul
        // starts Firefox so that it does not.
        if name == "Mail" && app.browser.kind() != BrowserKind::Firefox {
            continue;
        }
        app.open().await;
        let page = app.act(Intent::Tap, role, name, None).await;
        if name == "Refused" && page != "Home" {
            continue; // Chrome shows an error page instead.
        }
        assert_eq!(page, "Home", "{name}");
        // The page still settles after the next action.
        assert_eq!(app.act(Intent::Tap, "button", "Press", None).await, "Home");
    }
    app.close().await;
}

/// A browser can put the page it leaves aside and show it again, as it was,
/// instead of loading it.
#[tokio::test]
async fn a_page_come_back_to_settles_and_takes_the_next_actions() {
    let Some(app) = App::launch().await else {
        return;
    };
    let mut shown_again = Vec::new();
    for back in ["Back", "Return"] {
        for (intent, role, name, text) in [
            (Intent::Tap, "link", "Link 0", None),
            // The Enter that leaves is released on the next page, not here.
            (Intent::Type, "textbox", "Form 0", Some("tea\n")),
        ] {
            app.open().await;
            for _ in 0..2 {
                let loaded_at = app.loaded_at().await;
                assert_eq!(app.act(intent, role, name, text).await, "Receipt");
                assert_eq!(app.act(Intent::Tap, "button", back, None).await, "Home");
                shown_again.push(app.loaded_at().await == loaded_at);
                app.act(Intent::Tap, "button", "Press", None).await;
            }
        }
    }
    eprintln!("shown again: {shown_again:?}");
    // Chrome can choose to load a page again.
    assert!(shown_again.contains(&true), "no page was put aside");
    app.close().await;
}

#[tokio::test]
async fn going_back_settles_there_when_the_browser_is_slow_to_set_off() {
    let Some(browser) = launch().await else {
        return;
    };
    // Below the probe, so to it the browser itself is slow.
    let slow = "() => {
        const [back, later] = [History.prototype.back, setTimeout];
        History.prototype.back = function () { later(() => back.call(this), 300); };
    }";
    within(browser.add_preload_script(slow)).await.unwrap();
    let app = App::install(browser, None, serve().await).await;
    app.open().await;
    app.act(Intent::Tap, "link", "Link 0", None).await;
    assert_eq!(app.act(Intent::Tap, "button", "Back", None).await, "Home");
    app.close().await;
}

#[tokio::test]
async fn going_back_settles_on_a_page_that_loads_again() {
    let Some(app) = App::launch().await else {
        return;
    };
    within(app.browser.navigate(&format!("{}fresh", app.url)))
        .await
        .unwrap();
    within(settle(app.browser.as_ref(), SettleFrom::Load, CEILING))
        .await
        .unwrap();
    assert_eq!(app.act(Intent::Tap, "link", "On", None).await, "Receipt");
    assert_eq!(app.act(Intent::Tap, "button", "Back", None).await, "Fresh");
    assert_eq!(app.act(Intent::Tap, "link", "On", None).await, "Receipt");
    app.close().await;
}

/// Firefox drops a message that a page has posted to itself and not had yet
/// when it puts the page aside, and the probes queue their work with those.
#[tokio::test]
async fn work_queued_as_the_page_goes_is_done_when_it_is_shown_again() {
    let clock = json!({"now_ms": 1_767_225_600_000_u64, "seed": 0}).to_string();
    let Some(app) = App::launch_with(Some(&clock)).await else {
        return;
    };
    app.open().await;
    assert_eq!(app.run("Date.now()").await, 1_767_225_600_000_u64);
    app.run("addEventListener('pagehide', () => setTimeout(() => {}, 0))")
        .await;
    assert_eq!(
        app.act(Intent::Tap, "link", "Link 0", None).await,
        "Receipt"
    );
    assert_eq!(app.act(Intent::Tap, "button", "Back", None).await, "Home");
    assert_eq!(app.act(Intent::Tap, "button", "Press", None).await, "Home");
    app.close().await;
}

#[tokio::test]
async fn an_action_on_a_page_shown_again_since_the_last_one_settles() {
    let Some(app) = App::launch().await else {
        return;
    };
    app.open().await;
    assert_eq!(
        app.act(Intent::Tap, "link", "Link 0", None).await,
        "Receipt"
    );
    app.run("void history.back()").await;
    let home = async {
        while app.run("document.title").await != "Home" {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    within(home).await;
    assert_eq!(
        app.act(Intent::Tap, "link", "Link 0", None).await,
        "Receipt"
    );
    app.close().await;
}

/// Chrome runs no more frames in a page that a new tab hides, not even the
/// one the probe waits for, or the page itself.
#[tokio::test]
async fn a_press_that_opens_a_tab_settles_with_a_frame_still_to_come() {
    let Some(app) = App::launch().await else {
        return;
    };
    for before in [
        "",
        "requestAnimationFrame(() => {})",
        "this.animate([{opacity: 0}, {opacity: 1}], 400)",
    ] {
        app.open().await;
        app.run(&format!(
            "void [...document.querySelectorAll('button')]\
               .find((b) => b.textContent === 'Nowhere')\
               .addEventListener('pointerdown', function () {{\
                 {before};\
                 open('/receipt/0');\
                 const start = performance.now();\
                 while (performance.now() - start < 150);\
               }})"
        ))
        .await;
        let page = app.act(Intent::Tap, "button", "Nowhere", None).await;
        assert_eq!(page, "Home", "{before}");
    }
    app.close().await;
}

/// A page with a link that opens a tab, named or not, and a button. What
/// happened to it is in `log`.
fn with_a_tab(target: &str, when_shown: &str) -> String {
    format!(
        r#"{{
          document.body.innerHTML = `<div></div>
            <button style="display: block; width: 200px; height: 40px"
              onclick="log.push('pay')">Pay</button>
            <a href="about:blank" target="{target}"
              style="position: fixed; top: 300px; left: 0">Help</a>`;
          window.log = [];
          document.addEventListener('visibilitychange', () => {{
            if (!document.hidden) {{ {when_shown} }}
          }});
          addEventListener('pointerdown', () => document.hidden && log.push('hidden'), true);
        }}"#
    )
}

#[tokio::test]
async fn a_page_that_refreshes_when_shown_again_is_aimed_at_once_it_has() {
    let Some(app) = App::launch().await else {
        return;
    };
    for delay in [0, 15, 30, 150] {
        app.open().await;
        // The refresh puts another button where the first one was.
        let refresh = format!(
            r#"setTimeout(() => {{
              log.push('refresh');
              document.querySelector('div').innerHTML = `<button
                style="display: block; width: 200px; height: 40px"
                onclick="log.push('delete')">Delete</button>`;
            }}, {delay});"#
        );
        app.run(&with_a_tab("_blank", &refresh)).await;
        app.act(Intent::Tap, "link", "Help", None).await;
        // Firefox opens the tab a little later. An action that comes first
        // keeps the page in front, and then nothing tells it to refresh.
        within(async { while app.run("document.hidden").await != true {} }).await;
        app.act(Intent::Tap, "button", "Pay", None).await;
        assert_eq!(app.run("log.join()").await, "refresh,pay", "{delay} ms");
    }
    app.close().await;
}

/// Chrome holds each pointer move to a hidden page for 5 seconds.
#[tokio::test]
async fn a_page_that_a_tab_hides_again_is_shown_for_each_action() {
    let Some(app) = App::launch().await else {
        return;
    };
    app.open().await;
    app.run(&with_a_tab("help", "")).await;
    for _ in 0..3 {
        app.act(Intent::Tap, "link", "Help", None).await;
        app.act(Intent::Tap, "button", "Pay", None).await;
    }
    assert_eq!(app.run("log.join()").await, "pay,pay,pay");
    app.close().await;
}
