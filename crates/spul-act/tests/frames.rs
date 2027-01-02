//! Finding and acting on what a frame shows, in a real browser (Chrome, or
//! Firefox with `SPUL_BROWSER=firefox`), through the whole action pipeline.
//! The page is on `127.0.0.1` and its frames on `localhost`, which browsers
//! treat as another site, except where a test says otherwise.
//!
//! These need that browser (see `LaunchOptions::try_from_env`). Without it
//! a test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as it
//! is in CI.

use std::{collections::HashMap, sync::Arc, time::Duration};

use serde_json::{json, Value};
use spul_act::{settle, ActResult, Actor, SettleFrom};
use spul_browser::{
    browser::{Browser, LaunchOptions, Tab},
    BrowserSession,
};
use spul_protocol::{
    protocol::{ActPerformParams, ErrorKind, Intent, Locator, Node},
    timeline::{Origin, RunOutcome, Stream},
    tool::ToolResult,
};
use spul_semantic::{resolve, web::WebTree, Resolution, TreeSource};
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
        "frames"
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

/// A form that says what reached it, and whether a person could have done it.
const CARD: &str = "<!doctype html><title>Card</title>\
    <label>Number <input id=number></label>\
    <label>Kind <select id=kind><option>Debit<option>Credit</select></label>\
    <button id=pay>Pay</button><p id=log></p>\
    <script>for (const [id, type] of [['number', 'input'], ['kind', 'change'], ['pay', 'click']])\
      document.getElementById(id).addEventListener(type, (e) => {\
        log.textContent = `${type} ${e.isTrusted} ${e.target.value}`; })</script>";

/// Serves each page at its name, on any host. `SITE` in one stands for this
/// server at `localhost`, and `PORT` for its port. One whose name starts with `slow` takes a second,
/// and one that is `none` brings no page.
async fn serve(pages: &[(&'static str, &str)]) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let site = format!("http://localhost:{port}");
    let pages: Arc<HashMap<String, String>> = Arc::new(
        pages
            .iter()
            .chain(&[("card", CARD)])
            .map(|(name, html)| {
                let html = html.replace("SITE", &site);
                (format!("/{name}"), html.replace("PORT", &port.to_string()))
            })
            .collect(),
    );
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            let pages = Arc::clone(&pages);
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = tcp.read(&mut buf).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                let path = request.split(' ').nth(1).unwrap_or("/");
                let html = pages.get(path).map(String::as_str).unwrap_or_default();
                if path.starts_with("/slow") {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                let status = if html == "none" {
                    "204 No Content"
                } else {
                    "200 OK"
                };
                let html = html.trim_start_matches("none");
                let reply = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: text/html\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{html}",
                    html.len()
                );
                let _ = tcp.write_all(reply.as_bytes()).await;
            });
        }
    });
    format!("http://127.0.0.1:{port}/page")
}

struct App {
    whole: Arc<Browser>,
    browser: Arc<Tab>,
    tree: WebTree,
}

impl App {
    /// The browser the environment names, if it names one, at the page
    /// called `page`.
    async fn open(pages: &[(&'static str, &str)]) -> Option<App> {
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
        let whole = Arc::new(within(Browser::launch(&options)).await.unwrap());
        // A tab of its own, as each session has. Firefox never gives its first
        // tab the focus.
        let browser = Arc::new(within(whole.isolated()).await.unwrap());
        let tree = within(WebTree::install(browser.clone())).await.unwrap();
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
        let app = App {
            whole,
            browser,
            tree,
        };
        within(app.browser.navigate(&serve(pages).await))
            .await
            .unwrap();
        within(settle(app.browser.as_ref(), SettleFrom::Load, CEILING))
            .await
            .unwrap();
        Some(app)
    }

    async fn try_act(
        &self,
        intent: Intent,
        role: &str,
        name: &str,
        text: Option<&str>,
    ) -> ActResult<()> {
        let mut actor = Actor::new(self.browser.as_ref(), &self.tree, &Discard);
        actor.config.idle_ceiling = CEILING;
        within(actor.perform(&ActPerformParams {
            session: "s".into(),
            intent,
            locator: Some(locator(role, name)),
            text: text.map(str::to_owned),
            ..ActPerformParams::default()
        }))
        .await
        .map(|_| ())
    }

    async fn act(&self, intent: Intent, role: &str, name: &str, text: Option<&str>) {
        self.try_act(intent, role, name, text)
            .await
            .unwrap_or_else(|e| panic!("{intent:?} {name}: {e:?}"));
    }

    /// Presses a key, in what has the focus if nothing is named.
    async fn press(&self, key: &str, on: Option<Locator>) {
        let mut actor = Actor::new(self.browser.as_ref(), &self.tree, &Discard);
        actor.config.idle_ceiling = CEILING;
        within(actor.perform(&ActPerformParams {
            intent: Intent::Press,
            key: Some(key.into()),
            locator: on,
            ..ActPerformParams::default()
        }))
        .await
        .unwrap_or_else(|e| panic!("{key}: {e:?}"));
    }

    async fn root(&self) -> Node {
        within(self.tree.snapshot()).await.unwrap().1
    }

    /// The node with this role and name.
    async fn find(&self, role: &str, name: &str) -> Node {
        let root = self.root().await;
        match resolve(&root, &locator(role, name)) {
            Ok(Resolution::One(id)) => node(&root, &id).unwrap().clone(),
            other => panic!("{role} {name}: {other:?} in\n{}", outline(&root, 0)),
        }
    }

    /// Whether the tree has this text.
    async fn says(&self, text: &str) {
        let root = self.root().await;
        assert!(has(&root, text), "no {text:?} in\n{}", outline(&root, 0));
    }

    /// Runs a script in the page.
    async fn run(&self, script: &str) -> Value {
        let params = json!({
            "functionDeclaration": format!("async () => {{ {script} }}"),
            "target": {"context": self.browser.context()},
            "awaitPromise": true,
        });
        let reply = within(self.browser.bidi().command("script.callFunction", params))
            .await
            .unwrap();
        assert_eq!(reply["type"], "success", "{reply}");
        reply["result"]["value"].clone()
    }

    async fn close(self) {
        drop(self.tree);
        let tab = Arc::try_unwrap(self.browser).unwrap_or_else(|_| panic!("tab still shared"));
        within(tab.close()).await.unwrap();
        let whole = Arc::try_unwrap(self.whole).unwrap_or_else(|_| panic!("browser still shared"));
        within(whole.close()).await.unwrap();
    }
}

fn locator(role: &str, name: &str) -> Locator {
    Locator {
        role: Some(role.into()),
        name: Some(name.into()),
        ..Locator::default()
    }
}

fn node<'a>(tree: &'a Node, id: &str) -> Option<&'a Node> {
    if tree.id == id {
        return Some(tree);
    }
    tree.children.iter().find_map(|c| node(c, id))
}

fn has(node: &Node, text: &str) -> bool {
    node.name == text || node.children.iter().any(|c| has(c, text))
}

fn outline(node: &Node, depth: usize) -> String {
    let own = format!(
        "{:indent$}{} {} {:?} {:?}\n",
        "",
        node.id,
        node.role,
        node.name,
        node.states,
        indent = depth * 2
    );
    node.children
        .iter()
        .fold(own, |out, c| out + &outline(c, depth + 1))
}

/// Fills in the card form, wherever it is, as a person does.
async fn pay(app: &App) {
    app.act(Intent::Type, "textbox", "Number", Some("4242"))
        .await;
    app.says("input true 4242").await;
    app.act(Intent::Choose, "combobox", "Kind", Some("Credit"))
        .await;
    app.says("change true Credit").await;
    app.act(Intent::Tap, "button", "Pay", None).await;
    app.says("click true").await;
}

#[tokio::test]
async fn a_form_in_a_frame_of_another_site_is_filled_in() {
    let page = "<!doctype html><h1>Shop</h1>\
        <iframe title=Payment src='SITE/card' style='border:7px solid;padding:9px'></iframe>";
    let Some(app) = App::open(&[("page", page)]).await else {
        return;
    };
    pay(&app).await;
    app.close().await;
}

#[tokio::test]
async fn a_form_in_a_frame_in_a_frame_is_filled_in() {
    let page = "<!doctype html><p>Shop</p><iframe src='SITE/outer' width=500 height=300></iframe>";
    let outer = "<!doctype html><p>Bank</p><iframe src='/card'></iframe>";
    let Some(app) = App::open(&[("page", page), ("outer", outer)]).await else {
        return;
    };
    pay(&app).await;
    app.close().await;
}

#[tokio::test]
async fn a_form_in_a_frame_of_the_same_site_is_filled_in() {
    let page = "<!doctype html><iframe role=presentation src='/card'></iframe>";
    let Some(app) = App::open(&[("page", page)]).await else {
        return;
    };
    pay(&app).await;
    app.close().await;
}

#[tokio::test]
async fn a_form_in_a_scaled_frame_in_a_shadow_root_is_filled_in() {
    let page = "<!doctype html><div id=host></div><script>\
        host.attachShadow({mode: 'open'}).innerHTML = `<iframe src='SITE/card' width=600 \
        style='border:8px solid;transform:scale(.5);transform-origin:40px 20px'></iframe>`</script>";
    let Some(app) = App::open(&[("page", page)]).await else {
        return;
    };
    pay(&app).await;
    app.close().await;
}

/// How a page shows a frame larger than it is.
const LARGER: &str = "style='width:300px;height:200px;margin:9px;transform:scale(1.5);\
    transform-origin:0 0'";

#[tokio::test]
async fn a_form_in_a_scaled_frame_of_the_same_site_is_filled_in() {
    let page = format!("<!doctype html><iframe src='/card' {LARGER}></iframe>");
    let Some(app) = App::open(&[("page", &page)]).await else {
        return;
    };
    pay(&app).await;
    app.close().await;
}

#[tokio::test]
async fn a_form_in_a_zoomed_frame_of_the_same_site_is_filled_in() {
    let page = "<!doctype html><iframe src='/card' style='zoom:1.5;margin:9px'></iframe>";
    let Some(app) = App::open(&[("page", page)]).await else {
        return;
    };
    pay(&app).await;
    app.close().await;
}

#[tokio::test]
async fn a_form_in_a_scaled_frame_below_what_may_be_the_same_site_is_filled_in() {
    let page = "<!doctype html><iframe src='http://shop.test.localhost:PORT/outer' width=600 \
        height=450></iframe>";
    let outer = "<!doctype html><iframe src='http://pay.test.localhost:PORT/bank' width=560 \
        height=400></iframe>";
    let bank = format!("<!doctype html><iframe src='/card' {LARGER}></iframe>");
    let Some(app) = App::open(&[("page", page), ("outer", outer), ("bank", &bank)]).await else {
        return;
    };
    pay(&app).await;
    app.close().await;
}

#[tokio::test]
async fn a_form_in_scaled_frames_of_two_sites_is_filled_in() {
    let page = format!("<!doctype html><iframe src='/middle' {LARGER}></iframe>");
    let middle = format!("<!doctype html><iframe src='SITE/outer' {LARGER}></iframe>");
    let outer = "<!doctype html><iframe src='/card' style='zoom:.8;border:5px solid'></iframe>";
    let pages = [("page", &*page), ("middle", &middle), ("outer", outer)];
    let Some(app) = App::open(&pages).await else {
        return;
    };
    pay(&app).await;
    app.close().await;
}

#[tokio::test]
async fn a_scaled_frame_of_the_same_site_is_scrolled() {
    let page = format!("<!doctype html><iframe src='/long' {LARGER}></iframe>");
    let long = "<!doctype html><div style='height:900px'>Terms</div><button>Agree</button>\
        <p id=log></p><script>document.querySelector('button').onclick = (e) => {\
          log.textContent = `agreed ${e.isTrusted}`; }</script>";
    let Some(app) = App::open(&[("page", &page), ("long", long)]).await else {
        return;
    };
    app.act(Intent::Tap, "button", "Agree", None).await;
    app.says("agreed true").await;
    app.close().await;
}

/// The browsers know whether these are one site, and do not say.
#[tokio::test]
async fn a_tap_in_a_scaled_frame_of_what_may_be_the_same_site_is_a_tool_error() {
    let page = "<!doctype html><iframe src='http://shop.test.localhost:PORT/outer' width=600 \
        height=400></iframe>";
    let frame = |style| {
        format!(
            "<!doctype html><iframe src='http://pay.test.localhost:PORT/card' {style}></iframe>"
        )
    };
    let Some(app) = App::open(&[("page", page), ("outer", &frame(LARGER))]).await else {
        return;
    };
    let error = app.try_act(Intent::Tap, "button", "Pay", None).await;
    let error = error.unwrap_err();
    assert_eq!(error.data.kind, ErrorKind::ToolError);
    assert!(error.message.contains("pay.test.localhost"), "{error:?}");
    app.close().await;
    // One that is as large as it says needs no answer.
    let pages = [("page", page), ("outer", &*frame(""))];
    let app = App::open(&pages).await.unwrap();
    pay(&app).await;
    app.close().await;
}

#[tokio::test]
async fn a_frame_below_the_fold_is_scrolled_to_and_then_scrolled() {
    let page = "<!doctype html><div style='height:3000px'>Shop</div>\
        <iframe title=Terms src='SITE/terms' height=200></iframe><div style='height:3000px'></div>";
    let terms = "<!doctype html><div style='height:2000px'>Terms</div>\
        <button onclick='this.textContent = `Agreed ${event.isTrusted}`'>Agree</button>\
        <div style='height:900px'></div>";
    let Some(app) = App::open(&[("page", page), ("terms", terms)]).await else {
        return;
    };
    app.act(Intent::Tap, "button", "Agree", None).await;
    app.says("Agreed true").await;
    // The frame scrolled, not the page past it.
    let frame = app.find("iframe", "Terms").await;
    let height = app.root().await.bounds.height;
    assert!(
        frame.bounds.y >= 0.0 && frame.bounds.y < height,
        "{:?}",
        frame.bounds
    );
    app.close().await;
}

#[tokio::test]
async fn what_a_frame_shows_is_told_from_the_page_around_it() {
    let page = "<!doctype html><button>Pay</button>\
        <iframe title=Card src='SITE/card'></iframe>\
        <iframe title=Box sandbox srcdoc='<h2>Boxed</h2>'></iframe>\
        <iframe title=Gone style='opacity:0' srcdoc='<h2>Unseen</h2>'></iframe>\
        <iframe title=Out style='display:none' srcdoc='<h2>Undrawn</h2>'></iframe>";
    let Some(app) = App::open(&[("page", page)]).await else {
        return;
    };
    let root = app.root().await;
    // The page's own button and the card's are both there.
    assert!(matches!(
        resolve(&root, &locator("button", "Pay")),
        Ok(Resolution::Ambiguous(_))
    ));
    app.find("heading", "Boxed").await;
    let unseen = app.find("heading", "Unseen").await;
    assert_eq!(unseen.states, ["hidden"]);
    assert!(!has(&root, "Undrawn"));
    // Boxes are in the page's viewport.
    let frame = app.find("iframe", "Card").await;
    let field = app.find("textbox", "Number").await;
    assert!(
        field.bounds.y > frame.bounds.y
            && field.bounds.y + field.bounds.height < frame.bounds.y + frame.bounds.height
    );
    app.close().await;
}

#[tokio::test]
async fn a_dialog_over_a_frame_keeps_a_tap_out_of_it() {
    let page = "<!doctype html><iframe title=Card src='SITE/low'></iframe>\
        <div role=dialog aria-label=Offer style='position:fixed;inset:85px 0 0;background:white'>Hi</div>";
    let low = "<!doctype html><div style='height:90px'>Card</div><button>Pay</button>";
    let Some(app) = App::open(&[("page", page), ("low", low)]).await else {
        return;
    };
    let refused = app.try_act(Intent::Tap, "button", "Pay", None).await;
    let refused = format!("{:?}", refused.expect_err("covered"));
    assert!(refused.contains("Offer"), "{refused}");
    app.close().await;
}

#[tokio::test]
async fn a_link_in_a_frame_changes_only_the_frame() {
    let page = "<!doctype html><h1>Shop</h1><iframe title=Card src='SITE/first'></iframe>";
    let first = "<!doctype html><a href='/second'>Next</a>";
    let second = "<!doctype html><button onclick='this.textContent = `Done ${event.isTrusted}`'>\
        Finish</button>";
    let Some(app) = App::open(&[("page", page), ("first", first), ("second", second)]).await else {
        return;
    };
    let shop = app.find("heading", "Shop").await;
    let next = app.find("link", "Next").await;
    app.act(Intent::Tap, "link", "Next", None).await;
    let finish = app.find("button", "Finish").await;
    assert_eq!(app.find("heading", "Shop").await.id, shop.id);
    assert_ne!(finish.id, next.id);
    app.act(Intent::Tap, "button", "Finish", None).await;
    app.says("Done true").await;
    app.close().await;
}

#[tokio::test]
async fn a_frame_on_its_way_to_a_slow_page_is_waited_for() {
    let page = "<!doctype html><h1>Shop</h1><iframe title=Card src='SITE/first'></iframe>";
    let first = "<!doctype html><button onclick='location = `/slow`'>Leave</button>\
        <a href='/slow-link'>Next</a><a href='/slow-none'>File</a>";
    let pages = [
        ("page", page),
        ("first", first),
        (
            "slow",
            "<!doctype html><h2>Left</h2><a href='/slow-link'>Next</a>",
        ),
        (
            "slow-link",
            "<!doctype html><h2>Followed</h2><a href='/slow-none'>File</a>",
        ),
        ("slow-none", "none"),
    ];
    let Some(app) = App::open(&pages).await else {
        return;
    };
    app.act(Intent::Tap, "button", "Leave", None).await;
    app.find("heading", "Left").await;
    app.act(Intent::Tap, "link", "Next", None).await;
    app.find("heading", "Followed").await;
    // No page comes, which only the browser hears.
    app.act(Intent::Tap, "link", "File", None).await;
    app.find("heading", "Followed").await;
    app.close().await;
}

#[tokio::test]
async fn a_change_in_a_frame_alone_is_a_new_version_of_the_tree() {
    let page = "<!doctype html><iframe src='/card'></iframe>";
    let Some(app) = App::open(&[("page", page)]).await else {
        return;
    };
    let (before, tree) = within(app.tree.snapshot()).await.unwrap();
    let (same, _) = within(app.tree.snapshot()).await.unwrap();
    assert_eq!(same, before);
    app.run("frames[0].document.getElementById('log').textContent = 'Changed'")
        .await;
    let (after, changed) = within(app.tree.snapshot()).await.unwrap();
    assert!(after > before, "{after} after {before}");
    assert_ne!(tree, changed);
    app.close().await;
}

/// A page with a wide frame over its middle and a button far below.
async fn below_a_frame(attributes: &str, inside: &'static str) {
    let page = format!(
        "<!doctype html><body style='margin:0'><div style='height:150px'>Top</div>\
         <iframe title=Middle src='SITE/inside' {attributes} \
           style='width:100%;height:300px;border:0;display:block'></iframe>\
         <div style='height:2500px'></div><button onclick='this.textContent = `Pressed`'>Below</button>\
         <div style='height:1500px'></div>"
    );
    let Some(app) = App::open(&[("page", page.as_str()), ("inside", inside)]).await else {
        return;
    };
    app.act(Intent::Tap, "button", "Below", None).await;
    app.says("Pressed").await;
    app.close().await;
}

#[tokio::test]
async fn a_frame_in_the_middle_does_not_keep_the_page_from_scrolling() {
    let tall = "<!doctype html><div style='height:9000px'>Tall</div>";
    below_a_frame("", tall).await;
    below_a_frame("scrolling=no", tall).await;
    let still =
        "<!doctype html><body style='overflow:hidden'><div style='height:9000px'>Tall</div>";
    below_a_frame("", still).await;
}

#[tokio::test]
async fn a_frame_that_never_holds_still_leaves_the_rest_of_the_page_alone() {
    let page = "<!doctype html><button onclick='this.textContent = `Bought`'>Buy</button>\
        <iframe title=Ad src='SITE/ad'></iframe>";
    let ad = "<!doctype html><style>@keyframes slide { to { transform: translateX(90px) } }\
        p { animation: slide 1s linear infinite alternate }</style><p>Sale</p><b id=n>0</b>\
        <script>setInterval(() => n.textContent = +n.textContent + 1, 20)</script>";
    let Some(app) = App::open(&[("page", page), ("ad", ad)]).await else {
        return;
    };
    app.act(Intent::Tap, "button", "Buy", None).await;
    app.says("Bought").await;
    app.close().await;
}

#[tokio::test]
async fn what_a_busy_frame_shows_is_not_said_to_be_missing() {
    let page = "<!doctype html><button onclick='this.textContent = `Bought`'>Buy</button>\
        <iframe title=Ad src='SITE/ad'></iframe>";
    let ad = "<!doctype html><button>Close</button><script>\
        onmessage = () => { const end = Date.now() + 15000; while (Date.now() < end); }</script>";
    let Some(app) = App::open(&[("page", page), ("ad", ad)]).await else {
        return;
    };
    app.run("frames[0].postMessage('go', '*')").await;
    let start = std::time::Instant::now();
    app.act(Intent::Tap, "button", "Buy", None).await;
    app.says("Bought").await;
    let e = app.try_act(Intent::Tap, "button", "Close", None).await;
    assert_eq!(e.unwrap_err().data.kind, ErrorKind::ToolError);
    // Each look waiting for it would take longer.
    assert!(
        start.elapsed() < Duration::from_secs(12),
        "{:?}",
        start.elapsed()
    );
    app.close().await;
}

#[tokio::test]
async fn a_frame_whose_probe_fails_is_a_tool_error() {
    let page = "<!doctype html><button>Buy</button><iframe src='SITE/broken'></iframe>";
    let broken = "<!doctype html><button>Pay</button>\
        <script>document.createRange = () => { throw new Error('no') }</script>";
    let Some(app) = App::open(&[("page", page), ("broken", broken)]).await else {
        return;
    };
    let e = app.try_act(Intent::Tap, "button", "Pay", None).await;
    assert_eq!(e.unwrap_err().data.kind, ErrorKind::ToolError);
    app.act(Intent::Tap, "button", "Buy", None).await;
    app.close().await;
}

#[tokio::test]
async fn a_frame_that_goes_on_to_another_page_is_found_out() {
    let page = "<!doctype html><h1>Shop</h1><iframe src='SITE/form'></iframe>";
    let form = "<!doctype html><input aria-label=Leave onclick='location = `/done`'>\
        <select aria-label=Go onchange='location = `/done`'><option>Here<option>There</select>";
    let done = "<!doctype html><h2>Done</h2>";
    let pages = [("page", page), ("form", form), ("done", done)];
    let Some(app) = App::open(&pages).await else {
        return;
    };
    let e = app
        .try_act(Intent::Type, "textbox", "Leave", Some("text"))
        .await;
    let e = e.unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::NotActionable);
    assert!(e.message.contains("nothing was typed"), "{e:?}");
    app.close().await;

    let app = App::open(&pages).await.unwrap();
    app.act(Intent::Choose, "combobox", "Go", Some("There"))
        .await;
    app.find("heading", "Done").await;
    app.close().await;
}

#[tokio::test]
async fn a_frame_of_a_fractional_width_is_not_scaled() {
    let page = "<!doctype html><body style='margin:0'>\
        <iframe src='SITE/tall' style='width:320.5px;height:4000px;border:0;display:block'></iframe>";
    let tall = "<!doctype html><body style='margin:0'><div style='height:3900px'></div><button>Pay</button>";
    let Some(app) = App::open(&[("page", page), ("tall", tall)]).await else {
        return;
    };
    let y = app.find("button", "Pay").await.bounds.y;
    assert!((3899.0..3902.0).contains(&y), "{y}");
    app.close().await;
}

/// A panel to scroll, with the form at its end.
fn form_in_a_panel(height: u32) -> String {
    format!(
        "<!doctype html><title>Panel</title><style>body{{margin:0}}\
         #panel{{height:{height}px;overflow:auto}}#space{{height:900px}}</style>\
         <div id=panel><div id=space>Terms</div>{}</div>",
        CARD.trim_start_matches("<!doctype html><title>Card</title>")
    )
}

#[tokio::test]
async fn what_is_down_a_panel_in_a_frame_is_scrolled_to() {
    let inside = form_in_a_panel(200);
    let page = "<!doctype html><title>Shop</title><h1>Shop</h1>\
        <iframe src='SITE/inside' width=400 height=250></iframe>";
    let Some(app) = App::open(&[("page", page), ("inside", &inside)]).await else {
        return;
    };
    pay(&app).await;
    app.close().await;
}

#[tokio::test]
async fn what_is_in_a_frame_down_a_panel_is_scrolled_to() {
    let page = "<!doctype html><title>Shop</title><h1>Shop</h1>\
        <div style='height:300px;width:500px;overflow:auto'><div style='height:900px'>Terms</div>\
        <iframe src='SITE/card' width=400 height=250></iframe></div>";
    let Some(app) = App::open(&[("page", page)]).await else {
        return;
    };
    pay(&app).await;
    app.close().await;
}

#[tokio::test]
async fn a_panel_in_a_frame_that_reaches_over_the_windows_edge_is_scrolled_to() {
    // The panel is as high as the frame, whose middle is below the fold.
    let inside = form_in_a_panel(1500);
    let page = "<!doctype html><title>Shop</title><h1>Shop</h1>\
        <div style='height:300px'>Offers</div>\
        <iframe src='SITE/inside' width=400 height=1500></iframe>";
    let inside = inside.replace("900px", "2500px");
    let Some(app) = App::open(&[("page", page), ("inside", &inside)]).await else {
        return;
    };
    pay(&app).await;
    app.close().await;
}

/// A frame as high as this, that shows the form at its end.
fn form_down_a_frame(height: u32) -> String {
    CARD.replace(
        "<label>Number",
        &format!("<div style='height:{height}px'>Terms</div><label>Number"),
    )
}

#[tokio::test]
async fn a_frame_higher_than_the_panel_around_it_is_scrolled_to_what_matters() {
    let page = "<!doctype html><title>Shop</title><h1>Shop</h1>\
        <div style='height:200px;width:500px;overflow:auto'>\
        <iframe src='SITE/inside' width=400 height=500 style='border:0'></iframe></div>";
    let inside = form_down_a_frame(400);
    let Some(app) = App::open(&[("page", page), ("inside", &inside)]).await else {
        return;
    };
    pay(&app).await;
    // What shows already stays where it is.
    app.act(Intent::Scroll, "button", "Pay", None).await;
    app.act(Intent::Tap, "button", "Pay", None).await;
    app.close().await;
}

#[tokio::test]
async fn a_scroll_brings_what_a_panel_hides_of_a_high_frame_into_view() {
    let page = "<!doctype html><title>Shop</title><h1>Shop</h1>\
        <div id=panel style='height:200px;width:500px;overflow:auto'>\
        <iframe src='SITE/inside' width=400 height=500 style='border:0'></iframe></div>";
    let inside = form_down_a_frame(400);
    let Some(app) = App::open(&[("page", page), ("inside", &inside)]).await else {
        return;
    };
    app.act(Intent::Scroll, "button", "Pay", None).await;
    let pay = app.find("button", "Pay").await.bounds;
    let panel = app
        .run("const b = panel.getBoundingClientRect(); return b.bottom")
        .await;
    let bottom = panel.as_f64().unwrap();
    assert!(pay.y + pay.height / 2.0 < bottom, "{pay:?} {bottom}");
    app.close().await;
}

#[tokio::test]
async fn a_panel_where_the_frame_around_it_is_cut_off_is_scrolled_to() {
    // The inner frame's panel is below what the outer frame shows of it.
    let page = "<!doctype html><title>Shop</title><h1>Shop</h1>\
        <iframe src='SITE/outer' width=500 height=200></iframe><div style='height:3000px'></div>";
    let outer = "<!doctype html><iframe src='/inner' width=400 height=600></iframe>";
    let inner = form_in_a_panel(200).replace(
        "<div id=panel>",
        "<div style='height:300px'>Offers</div><div id=panel>",
    );
    let pages = [("page", page), ("outer", outer), ("inner", &inner)];
    let Some(app) = App::open(&pages).await else {
        return;
    };
    pay(&app).await;
    app.close().await;
}

#[tokio::test]
async fn a_key_goes_to_what_has_the_focus_in_a_frame() {
    let page = "<!doctype html><title>Shop</title><h1>Shop</h1>\
        <iframe src='SITE/keys'></iframe>";
    let keys = "<!doctype html><label>Search <input></label><button>Go</button><p id=log></p>\
        <script>addEventListener('keydown', (e) => {\
          log.textContent += `${e.key} on ${e.target.localName} ${e.isTrusted}, `; })</script>";
    let Some(app) = App::open(&[("page", page), ("keys", keys)]).await else {
        return;
    };
    app.press("Escape", Some(locator("textbox", "Search")))
        .await;
    app.says("Escape on input true,").await;
    app.press("Tab", None).await;
    app.press("ArrowDown", None).await;
    app.says("Escape on input true, Tab on input true, ArrowDown on button true,")
        .await;
    app.close().await;
}

#[tokio::test]
async fn a_date_in_a_frame_of_another_site_is_typed_as_its_value() {
    let page = "<!doctype html><title>Shop</title><h1>Shop</h1>\
        <iframe src='SITE/stay'></iframe>";
    let stay = "<!doctype html><label>Day <input type=date></label><p id=log></p>\
        <script>addEventListener('input', (e) => {\
          if (e.target.value) log.textContent = `${e.target.value} ${e.isTrusted}`; })</script>";
    let Some(app) = App::open(&[("page", page), ("stay", stay)]).await else {
        return;
    };
    app.act(Intent::Type, "textbox", "Day", Some("2026-12-31"))
        .await;
    app.says("2026-12-31 true").await;
    let wrong = app.try_act(Intent::Type, "textbox", "Day", Some("New year"));
    assert_eq!(wrong.await.unwrap_err().data.kind, ErrorKind::InvalidParams);
    app.close().await;
}

/// The frame reads the file as it hears of it, which the page around the
/// frame has to wait for.
#[tokio::test]
async fn a_file_is_picked_in_a_frame_of_another_site() {
    let page = "<!doctype html><title>Shop</title><h1>Shop</h1>\
        <iframe src='SITE/photo'></iframe>";
    let photo = "<!doctype html><button onclick='file.click()'>Add photo</button>\
        <input id=file type=file hidden><p id=log></p>\
        <script>file.onchange = async (e) => {\
          const [photo] = file.files;\
          for (let i = 0; i < 50; i++) await photo.text();\
          log.textContent = `${photo.name} ${photo.size} ${e.isTrusted}`; }</script>";
    let Some(app) = App::open(&[("page", page), ("photo", photo)]).await else {
        return;
    };
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut actor = Actor::new(app.browser.as_ref(), &app.tree, &Discard);
    actor.config.idle_ceiling = CEILING;
    actor.repository = Some(root);
    within(actor.perform(&ActPerformParams {
        intent: Intent::Upload,
        files: Some(vec!["Cargo.toml".into()]),
        locator: Some(locator("button", "Add photo")),
        ..ActPerformParams::default()
    }))
    .await
    .unwrap();
    let size = std::fs::metadata(root.join("Cargo.toml")).unwrap().len();
    app.says(&format!("Cargo.toml {size} true")).await;
    app.close().await;
}

#[tokio::test]
async fn what_a_frame_does_on_a_hover_is_waited_for() {
    let hovered = "<!doctype html><button onmouseover=\"setTimeout(async () => {\
        tip.textContent = await (await fetch('/slow-tip')).text() }, 20)\">Help</button><p id=tip></p>";
    for src in ["SITE/hovered", "/hovered"] {
        let page = format!("<!doctype html><h1>Shop</h1><iframe src='{src}'></iframe>");
        let pages = [
            ("page", page.as_str()),
            ("hovered", hovered),
            ("slow-tip", "Ask us"),
        ];
        let Some(app) = App::open(&pages).await else {
            return;
        };
        app.act(Intent::Hover, "button", "Help", None).await;
        app.says("Ask us").await;
        app.close().await;
    }
}

/// Its probe can look at nothing later, such as what it has pending.
#[tokio::test]
async fn a_hover_in_a_frame_without_scripts_settles() {
    let page = "<!doctype html><h1>Shop</h1>\
        <iframe sandbox srcdoc='<style>a:hover{color:red}</style><a href=x>Offer</a>'></iframe>";
    let Some(app) = App::open(&[("page", page)]).await else {
        return;
    };
    app.act(Intent::Hover, "link", "Offer", None).await;
    app.close().await;
}

/// A list that sorts itself by the mouse, and a box that takes what the browser
/// drags. Both are lower in the frame than it shows.
const BOARD: &str = "<!doctype html><div style='height: 500px'></div>\
    <style>p { margin: 0; height: 40px; width: 200px; user-select: none }</style>\
    <p role=button id=one>One</p><p role=button>Two</p><p role=button id=three>Three</p>\
    <p role=button id=carried draggable=true>Carried</p>\
    <div role=button id=box style='height: 60px; width: 200px'>Box</div><h2 id=log></h2>\
    <script>\
      let held;\
      one.onpointerdown = () => { held = true; };\
      onpointerup = (e) => {\
        if (held) log.textContent = `One on ${document.elementFromPoint(e.clientX, e.clientY)?.textContent}`;\
        held = false; };\
      carried.ondragstart = (e) => e.dataTransfer.setData('text/plain', 'x');\
      box.ondragover = (e) => e.preventDefault();\
      box.ondrop = (e) => { e.preventDefault(); log.textContent = 'Carried to the box'; };\
    </script>";

#[tokio::test]
async fn what_a_frame_shows_is_dragged_in_it() {
    let firefox = std::env::var("SPUL_BROWSER").as_deref() == Ok("firefox");
    let scaled =
        "style='width: 300px; height: 200px; transform: scale(1.5); transform-origin: 0 0'";
    for (src, attributes) in [
        ("board", "width=300 height=200"),
        ("SITE/board", "width=300 height=200"),
        ("board", scaled),
        ("SITE/board", scaled),
    ] {
        let page = format!(
            "<!doctype html><title>Shop</title><div style='height: 900px'></div>\
             <iframe src='{src}' {attributes}></iframe><div style='height: 900px'></div>"
        );
        let Some(app) = App::open(&[("page", &page), ("board", BOARD)]).await else {
            return;
        };
        drag(&app, "One", "Three").await.unwrap();
        app.says("One on Three").await;
        let carried = drag(&app, "Carried", "Box").await;
        // What a browser drags by itself, it does not always drop.
        if firefox || src != "board" {
            assert_eq!(carried.unwrap_err().data.kind, ErrorKind::ToolError);
        } else {
            carried.unwrap();
            app.says("Carried to the box").await;
        }
        // The button is up, and what comes next goes where it is aimed.
        drag(&app, "One", "Three").await.unwrap();
        app.says("One on Three").await;
        app.close().await;
    }
}

/// As Chrome on a Mac never ends a drag in a frame of another site, the probe
/// calls it off. The page says here that it is on one.
#[tokio::test]
async fn a_drag_that_would_never_end_is_called_off_once_the_page_had_its_turn() {
    if std::env::var("SPUL_BROWSER").as_deref() == Ok("firefox") {
        return;
    }
    for (listeners, carries) in [
        ("", false),
        // The page stops the event, so nothing above hears of it.
        ("on(carried, (e) => e.stopPropagation())", false),
        ("on(carried, (e) => { e.cancelBubble = true; })", false),
        ("on(carried, (e) => e.stopImmediatePropagation())", false),
        ("on(document, (e) => e.stopPropagation(), true)", false),
        // The page cancels it, to carry it out by itself.
        ("carried.ondragstart = () => false", true),
        ("on(window, (e) => e.preventDefault())", true),
        (
            "on(carried, (e) => e.stopPropagation()); on(carried, (e) => e.preventDefault())",
            true,
        ),
    ] {
        let board = BOARD.replace(
            "</script>",
            &format!(
                "Object.defineProperty(navigator, 'platform', {{ value: 'MacIntel' }});\
                 const on = (at, cb, capture) => at.addEventListener('dragstart', cb, capture);\
                 on(window, (e) => setTimeout(() => {{\
                   log.textContent = `Cancelled: ${{e.defaultPrevented}}`; }}), true);\
                 {listeners}; </script>"
            ),
        );
        let page = "<!doctype html><title>Shop</title>\
            <iframe src='SITE/board' width=300 height=800></iframe>";
        let Some(app) = App::open(&[("page", page), ("board", &board)]).await else {
            return;
        };
        let carried = drag(&app, "Carried", "Box").await;
        let kind = carried.err().map(|e| e.data.kind);
        let expected = (!carries).then_some(ErrorKind::ToolError);
        assert_eq!(kind, expected, "{listeners}");
        app.says("Cancelled: true").await;
        drag(&app, "One", "Three").await.unwrap();
        app.says("One on Three").await;
        app.close().await;
    }
}

async fn drag(app: &App, from: &str, to: &str) -> ActResult<()> {
    let mut actor = Actor::new(app.browser.as_ref(), &app.tree, &Discard);
    actor.config.idle_ceiling = CEILING;
    within(actor.perform(&ActPerformParams {
        intent: Intent::Drag,
        locator: Some(locator("button", from)),
        to: Some(locator("button", to)),
        ..ActPerformParams::default()
    }))
    .await
    .map(|_| ())
}

#[tokio::test]
async fn a_frame_that_goes_during_a_drag_leaves_no_button_down() {
    for src in ["board", "SITE/board"] {
        let page = format!(
            "<!doctype html><title>Shop</title><iframe id=frame src='{src}' height=800></iframe>\
             <button onclick='log.textContent = `tapped ${{event.isTrusted}}`'>After</button>\
             <p id=log></p><script>onmessage = () => frame.remove();</script>"
        );
        let board = BOARD.replace(
            "let held;",
            "let held, moves = 0;\
             onpointermove = () => { if (held && ++moves === 2) parent.postMessage('', '*'); };",
        );
        let Some(app) = App::open(&[("page", &page), ("board", &board)]).await else {
            return;
        };
        let failed = drag(&app, "One", "Three").await.unwrap_err();
        assert_eq!(failed.data.kind, ErrorKind::NotActionable, "{failed:?}");
        app.act(Intent::Tap, "button", "After", None).await;
        app.says("tapped true").await;
        app.close().await;
    }
}

#[tokio::test]
async fn a_drag_out_of_a_frame_is_heard_by_the_frame_or_never_starts() {
    let firefox = std::env::var("SPUL_BROWSER").as_deref() == Ok("firefox");
    let board = BOARD
        .replace("height: 500px", "height: 0")
        .replace("held = true;", "held = true; log.textContent = 'pressed';")
        .replace(
            "document.elementFromPoint(e.clientX, e.clientY)?.textContent",
            "e.clientY > innerHeight && 'what is below'",
        );
    for src in ["board", "SITE/board"] {
        let page = format!(
            "<!doctype html><title>Shop</title><button>Above</button><br>\
             <iframe src='{src}' width=300 height=300></iframe><br><button>Below</button>"
        );
        let Some(app) = App::open(&[("page", &page), ("board", &board)]).await else {
            return;
        };
        for to in ["Above", "Below"] {
            let dragged = drag(&app, "One", to).await;
            if !firefox && to == "Below" {
                dragged.unwrap();
                app.says("One on what is below").await;
                continue;
            }
            let failed = dragged.unwrap_err();
            assert_eq!(failed.data.kind, ErrorKind::ToolError, "{failed:?}");
            assert!(failed.message.contains("out of a frame"), "{failed:?}");
            let root = app.root().await;
            assert!(!has(&root, "pressed"), "{}", outline(&root, 0));
        }
        app.close().await;
    }
}

/// The page that drags does not hear of the drop in the other.
#[tokio::test]
async fn a_drop_that_only_a_frame_of_another_site_hears_is_not_denied() {
    let page = "<!doctype html><title>Shop</title><style>p { margin: 0; width: 200px }</style>\
        <p role=button id=mine draggable=true>Mine</p>\
        <iframe src='SITE/board' width=300 height=300></iframe>\
        <script>mine.ondragstart = (e) => e.dataTransfer.setData('text/plain', 'x');</script>";
    let board = BOARD.replace("height: 500px", "height: 0");
    let Some(app) = App::open(&[("page", page), ("board", &board)]).await else {
        return;
    };
    let failed = drag(&app, "Mine", "Box").await.unwrap_err();
    assert_eq!(failed.data.kind, ErrorKind::ToolError, "{failed:?}");
    assert!(failed.message.contains("cannot tell"), "{failed:?}");
    app.close().await;
}

#[tokio::test]
async fn zz_kinds() {
    let size = "width=300 height=700";
    let nested = format!("<!doctype html><iframe src='http://127.0.0.1:PORT/board' {size}></iframe>");
    for off in [false] {
        let board = if off {
            BOARD.replace("</script>", "Object.defineProperty(navigator, 'platform', { value: 'none' });</script>")
        } else { BOARD.to_owned() };
        let data = format!("data:text/html;base64,{}", {
            const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let mut out = String::new();
            for c in board.as_bytes().chunks(3) {
                let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
                for i in 0..4 { out.push(if i <= c.len() { T[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' }); }
            }
            out
        });
        let srcdoc = board.replace('&', "&amp;").replace('"', "&quot;");
        let srcdoc_in = format!("<!doctype html><iframe srcdoc=\"{srcdoc}\" {size}></iframe>");
        for (kind, frame) in [
            ("same site", format!("<iframe src='board' {size}></iframe>")),
            ("other site", format!("<iframe src='SITE/board' {size}></iframe>")),
            ("ours in other", format!("<iframe src='SITE/nested' width=400 height=750></iframe>")),
            ("sandboxed, same site", format!("<iframe sandbox='allow-scripts' src='board' {size}></iframe>")),
            ("data", format!("<iframe src='{data}' {size}></iframe>")),
            ("srcdoc", format!("<iframe srcdoc=\"{srcdoc}\" {size}></iframe>")),
            ("srcdoc in other", format!("<iframe src='SITE/srcdocin' width=400 height=750></iframe>")),
        ] {
            let page = format!("<!doctype html><title>Shop</title>{frame}");
            let Some(app) = App::open(&[("page", &page), ("board", &board), ("nested", &nested), ("srcdocin", &srcdoc_in)]).await else { return; };
            let say = |r: ActResult<()>| r.map_err(|e| format!("{:?} {}", e.data.kind, e.message.chars().take(60).collect::<String>()));
            for (from, to) in [("One", "Three"), ("Carried", "Box"), ("One", "Three")] {
                let t = std::time::Instant::now();
                let r = say(drag(&app, from, to).await);
                println!("LOOK off={off} {kind}: {from} {r:?} {:?}", t.elapsed());
            }
            app.close().await;
        }
    }
}
