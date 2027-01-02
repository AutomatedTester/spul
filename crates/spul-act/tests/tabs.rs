//! Following the app into the tabs it opens, in a real browser (Chrome, or
//! Firefox with `SPUL_BROWSER=firefox`), through the whole action pipeline.
//! Most links here have `rel=opener`, as Chrome can run the scripts of a tab
//! without an opener before Spul's: `Tab::follow` and the last test say more.
//! The page is on `127.0.0.1`, and `SITE` stands for the same server on
//! `localhost`, which browsers treat as another site.
//!
//! These need that browser (see `LaunchOptions::try_from_env`). Without it
//! a test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as it
//! is in CI.

use std::{sync::Arc, time::Duration};

use serde_json::{json, Value};
use spul_act::{settle, Actor, SettleFrom};
use spul_browser::{
    browser::{Browser, LaunchOptions, Tab},
    BrowserSession,
};
use spul_protocol::{
    protocol::{ActPerformParams, Error, ErrorKind, Intent, Locator},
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

/// The ceiling an action settles within.
const CEILING: Duration = Duration::from_secs(30);

/// A timeline that keeps nothing: these tests read the page, not the run.
struct Discard;

impl TimelineWriter for Discard {
    fn run(&self) -> &str {
        "tabs"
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

const HOME: &str = "<title>Home</title>\
    <a href=/next target=_blank rel=opener>Plain</a>\
    <a href=/slow target=_blank rel=opener>Slow</a>\
    <a href=SITE/next target=_blank rel=opener>Elsewhere</a>\
    <a href=/next target=_blank>Alone</a>\
    <a href=/next target=help>Named</a>\
    <a href=/next target=_blank onclick='event.preventDefault()'>Kept</a>\
    <form action=/next target=_blank rel=opener><button>Send</button></form>\
    <button onclick=\"window.open('/next', '', 'noopener')\">Cut off</button>\
    <button onclick=\"window.open('/next').close()\">Brief</button>\
    <button onclick=\"this.textContent = 'Pressed ' + event.isTrusted\">Press</button>\
    <iframe src=/card title=Here></iframe><iframe src=SITE/card title=There></iframe>";

const CARD: &str =
    "<title>Card</title><a target=_blank rel=opener id=a>x</a><button id=b>x</button>\
    <script>const at = location.hostname; a.href = '/next'; a.textContent = `Link ${at}`;\
      b.textContent = `Script ${at}`; b.onclick = () => { window.open('/next') }</script>";

const NEXT: &str = "<title>Next</title><p id=p>Waiting</p>\
    <button onclick=\"this.textContent = 'Taken ' + event.isTrusted\">Take</button>\
    <script>setTimeout(() => p.textContent = 'Ready', 50)</script>";

/// Serves the pages, `/slow` after half a second.
async fn serve() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = tcp.read(&mut buf).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                let path = request.split(' ').nth(1).unwrap_or("/");
                let html = match path.trim_end_matches('?') {
                    "/home" => HOME.replace("SITE", &format!("http://localhost:{port}")),
                    "/card" => CARD.to_owned(),
                    "/next" => NEXT.to_owned(),
                    "/slow" => {
                        tokio::time::sleep(Duration::from_millis(500)).await;
                        NEXT.to_owned()
                    }
                    _ => String::new(),
                };
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{html}",
                    html.len()
                );
                let _ = tcp.write_all(reply.as_bytes()).await;
            });
        }
    });
    format!("http://127.0.0.1:{port}/home")
}

struct App {
    browser: Arc<Browser>,
    tab: Arc<Tab>,
    tree: WebTree,
}

impl App {
    /// The browser the environment names, if it names one, at the home page.
    async fn open() -> Option<App> {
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
        let browser = Arc::new(within(Browser::launch(&options)).await.unwrap());
        let tab = Arc::new(within(browser.isolated()).await.unwrap());
        let tree = within(WebTree::install(tab.clone())).await.unwrap();
        within(tab.add_preload_script(&format!(
            "(send) => {{\n{IDLE_PROBE}\n\
             const spul = (globalThis.__spulProbe ??= {{\n\
               handlers: {{}},\n\
               call(command) {{ return this.handlers[command.type](command); }},\n\
             }});\n\
             __spulIdle.startIdle(window, send, () => spul.version ?? 1);\n}}"
        )))
        .await
        .unwrap();
        within(tab.navigate(&serve().await)).await.unwrap();
        within(settle(tab.as_ref(), SettleFrom::Load, CEILING))
            .await
            .unwrap();
        Some(App { browser, tab, tree })
    }

    async fn tap(&self, role: &str, name: &str) {
        let tapped = self.try_tap(role, name).await;
        tapped.unwrap_or_else(|e| panic!("{name}: {e:?}"));
    }

    async fn try_tap(&self, role: &str, name: &str) -> Result<(), Error> {
        let mut actor = Actor::new(self.tab.as_ref(), &self.tree, &Discard);
        actor.config.idle_ceiling = CEILING;
        within(actor.perform(&ActPerformParams {
            session: "s".into(),
            intent: Intent::Tap,
            locator: Some(Locator {
                role: Some(role.into()),
                name: Some(name.into()),
                ..Locator::default()
            }),
            text: None,
            ..ActPerformParams::default()
        }))
        .await
        .map(|_| ())
    }

    /// The page in front, and all it shows.
    async fn page(&self) -> (String, String) {
        let root = within(self.tree.snapshot()).await.unwrap().1;
        (root.name.clone(), serde_json::to_string(&root).unwrap())
    }

    /// How often each of the page's documents was told that its tab is there.
    async fn told(&self) -> Vec<Value> {
        let tree = json!({"root": self.tab.context()});
        let tree = self.browser.bidi().command("browsingContext.getTree", tree);
        let tree = within(tree).await.unwrap()["contexts"][0].clone();
        let frames = tree["children"].as_array().unwrap().iter();
        let mut told = Vec::new();
        for document in std::iter::once(&tree).chain(frames) {
            let ask = json!({
                "expression": "(() => {
                   const was = globalThis.told;
                   if (was === undefined) {
                     const { handlers } = __spulProbe, tell = handlers['tab.opened'];
                     handlers['tab.opened'] = (c) => { told++; return tell(c); };
                   }
                   globalThis.told = 0;
                   return was ?? 0;
                 })()",
                "target": {"context": document["context"]},
                "awaitPromise": false,
            });
            let said = within(self.browser.bidi().command("script.evaluate", ask));
            told.push(said.await.unwrap()["result"]["value"].clone());
        }
        told
    }

    async fn close_tab(&self) {
        assert!(within(self.tab.close_tab()).await.unwrap());
        within(settle(self.tab.as_ref(), SettleFrom::Lifecycle, CEILING))
            .await
            .unwrap();
    }

    async fn close(self) {
        drop(self.tree);
        let tab = Arc::into_inner(self.tab).expect("tab still shared");
        within(tab.close()).await.unwrap();
        let browser = Arc::into_inner(self.browser).expect("browser still shared");
        within(browser.close()).await.unwrap();
    }

    /// Taps what opens a tab, uses the page there, and comes back.
    async fn goes_and_comes_back(&self, role: &str, name: &str) {
        self.tap(role, name).await;
        let (at, tree) = self.page().await;
        assert_eq!(at, "Next", "{name}: {tree}");
        assert!(tree.contains("Ready"), "{name}: {tree}");
        self.tap("button", "Take").await;
        let (_, tree) = self.page().await;
        assert!(tree.contains("Taken true"), "{name}: {tree}");
        self.close_tab().await;
        assert_eq!(self.page().await.0, "Home", "{name}");
    }
}

#[tokio::test]
async fn whatever_opens_a_tab_leads_into_it() {
    let Some(app) = App::open().await else {
        return;
    };
    for (role, name) in [
        ("link", "Plain"),
        ("link", "Slow"),
        ("link", "Elsewhere"),
        ("link", "Named"),
        ("button", "Send"),
    ] {
        app.goes_and_comes_back(role, name).await;
    }
    app.close().await;
}

#[tokio::test]
async fn what_opens_a_tab_from_a_frame_leads_into_it_too() {
    let Some(app) = App::open().await else {
        return;
    };
    for site in ["127.0.0.1", "localhost"] {
        app.goes_and_comes_back("link", &format!("Link {site}"))
            .await;
        app.goes_and_comes_back("button", &format!("Script {site}"))
            .await;
    }
    app.close().await;
}

#[tokio::test]
async fn a_tab_that_does_not_open_or_is_gone_at_once_leads_nowhere() {
    let Some(app) = App::open().await else {
        return;
    };
    for (role, name) in [("link", "Kept"), ("button", "Brief")] {
        app.tap(role, name).await;
        assert_eq!(app.page().await.0, "Home", "{name}");
    }
    app.tap("button", "Press").await;
    assert!(app.page().await.1.contains("Pressed true"));
    assert!(!within(app.tab.close_tab()).await.unwrap());
    app.close().await;
}

#[tokio::test]
async fn the_document_that_opened_a_tab_is_told_that_it_is_there() {
    let Some(app) = App::open().await else {
        return;
    };
    assert_eq!(app.told().await, [0, 0, 0]);
    for (role, name, told) in [
        ("link", "Plain", [1, 0, 0]),
        ("link", "Link 127.0.0.1", [0, 1, 0]),
        ("button", "Script localhost", [0, 0, 1]),
    ] {
        app.goes_and_comes_back(role, name).await;
        assert_eq!(app.told().await, told, "{name}");
    }
    app.close().await;
}

/// Chrome can run the scripts of a tab without an opener before Spul's. What
/// they set off is then unseen, and that is an error of Spul's, never a page
/// taken as settled.
#[tokio::test]
async fn a_tab_without_an_opener_is_never_taken_as_settled_unwatched() {
    let Some(app) = App::open().await else {
        return;
    };
    let firefox = std::env::var("SPUL_BROWSER").is_ok_and(|b| b == "firefox");
    for (role, name) in [("link", "Alone"), ("button", "Cut off")].repeat(5) {
        match app.try_tap(role, name).await {
            Ok(()) => {
                let (at, tree) = app.page().await;
                assert_eq!(at, "Next", "{name}: {tree}");
                assert!(tree.contains("Ready"), "{name}: {tree}");
            }
            Err(e) => {
                assert!(!firefox, "{name}: {e:?}");
                assert_eq!(e.data.kind, ErrorKind::ToolError, "{name}: {e:?}");
                assert!(e.message.contains("rel=opener"), "{name}: {e:?}");
                // Nor by whatever comes next there.
                let next = app.try_tap("button", "Take").await.unwrap_err();
                assert_eq!(next.message, e.message, "{name}");
            }
        }
        app.close_tab().await;
        assert_eq!(app.page().await.0, "Home", "{name}");
    }
    app.close().await;
}
