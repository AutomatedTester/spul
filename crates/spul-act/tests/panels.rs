//! Something further down a panel that scrolls, such as a long side menu, a
//! dialog's list or a dropdown, is brought into view with the wheel over that
//! panel, as a person does it, in a real browser (Chrome, or Firefox with
//! `SPUL_BROWSER=firefox`).
//!
//! It needs that browser (see `LaunchOptions::try_from_env`). Without it the
//! test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as it is in
//! CI.

use std::{future::Future, sync::Arc, time::Duration};

use serde_json::{json, Value};
use spul_act::{settle, Actor, SettleFrom};
use spul_browser::{
    browser::{Browser, LaunchOptions},
    BrowserSession,
};
use spul_protocol::{
    protocol::{ActPerformParams, ErrorKind, Intent, Locator},
    timeline::{Origin, RunOutcome, Stream},
    tool::ToolResult,
};
use spul_semantic::web::WebTree;
use spul_timeline::{Hash, TimelineWriter};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::timeout,
};

const IDLE_PROBE: &str = include_str!("../../../probe/web/generated/idle.js");

/// A timeline that keeps nothing.
struct Discard;

impl TimelineWriter for Discard {
    fn run(&self) -> &str {
        "panels"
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
/// The ceiling an action settles within.
const CEILING: Duration = Duration::from_secs(30);

async fn within<T>(f: impl Future<Output = T>) -> T {
    timeout(Duration::from_secs(60), f)
        .await
        .expect("timed out")
}

/// Serves each page at its place in the list.
async fn serve(pages: Vec<String>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let pages = Arc::new(pages);
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            let pages = pages.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = tcp.read(&mut buf).await.unwrap_or(0);
                let asked = String::from_utf8_lossy(&buf[..n]);
                let index = asked.split(['/', ' ']).nth(2).and_then(|i| i.parse().ok());
                let html = index
                    .and_then(|i: usize| pages.get(i))
                    .map_or("", String::as_str);
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{html}",
                    html.len()
                );
                let _ = tcp.write_all(reply.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}/")
}

/// Forty buttons, "Item 1" to "Item 40", each 30 pixels high.
fn items() -> String {
    (1..=40)
        .map(|i| format!("<button style=\"display:block;height:30px\">Item {i}</button>"))
        .collect()
}

/// A page that shows what was tapped, whether a person's input did it, and
/// how far the page itself has scrolled.
fn page(html: &str) -> String {
    format!(
        "<!doctype html><title>Shop</title><style>body {{ margin: 0 }}</style>{html}<script>\
         addEventListener('click', (e) => {{ (window.taps ??= []).push(\
           `${{e.target.textContent}} ${{e.isTrusted}} ${{scrollY > 0}}`) }})</script>"
    )
}

/// The browser, its tree and the pages, or nothing without a browser.
async fn start() -> Option<(Arc<Browser>, WebTree)> {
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
    Some((browser, tree))
}

async fn open(browser: &Browser, url: &str) {
    within(browser.navigate(url)).await.unwrap();
    within(settle(browser, SettleFrom::Load, CEILING))
        .await
        .unwrap();
}

/// Does something to the button with this name.
async fn act(
    browser: &Browser,
    tree: &WebTree,
    intent: Intent,
    name: &str,
) -> Result<(), (ErrorKind, String)> {
    let mut actor = Actor::new(browser, tree, &Discard);
    actor.config.idle_ceiling = CEILING;
    let params = ActPerformParams {
        session: "s".into(),
        intent,
        locator: Locator {
            role: Some("button".into()),
            name: Some(name.into()),
            ..Locator::default()
        },
        text: None,
        max_bytes: None,
    };
    let done = within(actor.perform(&params)).await;
    done.map(|_| ()).map_err(|e| (e.data.kind, e.message))
}

async fn eval(browser: &Browser, expression: &str) -> Value {
    let context = browser.context().to_owned();
    let said = within(browser.bidi().command(
        "script.evaluate",
        json!({"expression": expression, "target": {"context": context}, "awaitPromise": false}),
    ))
    .await
    .unwrap();
    said["result"]["value"].clone()
}

#[tokio::test]
async fn what_is_further_down_a_panel_is_tapped_as_a_person_does_it() {
    let Some((browser, tree)) = start().await else {
        return;
    };
    let items = items();
    let tall = "<div style=\"height:3000px\"></div>";
    let cases = [
        // The menu stays where it is as the page beside it scrolls.
        (
            "side menu",
            format!("<nav aria-label=Main style=\"position:fixed;top:0;bottom:0;width:200px;overflow:auto\">{items}</nav>{tall}"),
            false,
        ),
        // It ends well above the window's end, so "Item 14" is in the window.
        (
            "dropdown",
            format!("<div style=\"height:120px;width:200px;overflow-y:auto\">{items}</div>{tall}"),
            false,
        ),
        (
            "dialog",
            format!("{tall}<dialog aria-label=Sizes><p>Sizes</p><div style=\"max-height:200px;overflow:auto\"><ul>{items}</ul></div></dialog><script>document.querySelector('dialog').showModal()</script>"),
            false,
        ),
        (
            "further down",
            format!("{tall}<div style=\"height:120px;overflow:scroll\">{items}</div>{tall}"),
            true,
        ),
        (
            "nested",
            format!("<div style=\"height:300px;overflow:auto\"><div style=\"height:900px\">Top</div><div style=\"height:120px;overflow:auto\">{items}</div><div style=\"height:900px\"></div></div>{tall}"),
            false,
        ),
        // A table that scrolls itself lies in the middle of the panel.
        (
            "around another",
            format!("<div style=\"height:300px;overflow:auto\"><div style=\"height:290px;overflow:auto\"><div style=\"height:2000px\">Table</div></div>{items}</div>{tall}"),
            false,
        ),
        (
            "sideways",
            format!("<div style=\"width:300px;overflow-x:auto;display:flex\">{}</div>{tall}", items.replace("display:block", "flex:0 0 100px")),
            false,
        ),
        (
            "right to left",
            format!("<div dir=rtl style=\"width:300px;overflow-x:auto;display:flex\">{}</div>{tall}", items.replace("display:block", "flex:0 0 100px")),
            false,
        ),
        (
            "shadow root",
            format!("<x-menu></x-menu>{tall}<script>document.querySelector('x-menu').attachShadow({{mode: 'open'}}).innerHTML = '<div style=\"height:120px;overflow:auto\">{items}</div>'; document.querySelector('x-menu').shadowRoot.addEventListener('click', (e) => (window.inner = e.target.textContent), true)</script>"),
            false,
        ),
    ];
    let url = serve(cases.iter().map(|(_, html, _)| page(html)).collect()).await;
    let mut wrong = Vec::new();
    for (i, (name, _, scrolls)) in cases.iter().enumerate() {
        open(&browser, &format!("{url}{i}")).await;
        // Down, down to the end, and back up.
        for item in ["Item 14", "Item 40", "Item 2"] {
            if let Err((kind, why)) = act(&browser, &tree, Intent::Tap, item).await {
                wrong.push(format!("{name}, {item}: {kind:?} {why}"));
            }
        }
        let said = eval(&browser, "(window.taps ?? []).join()").await;
        let said = said.as_str().unwrap_or_default().to_owned();
        let expected = if *name == "shadow root" {
            // The page hears of the host alone.
            [""; 3].map(|_| format!(" true {scrolls}")).join(",")
        } else {
            [14, 40, 2]
                .map(|item| format!("Item {item} true {scrolls}"))
                .join(",")
        };
        if said != expected {
            wrong.push(format!("{name}: {said}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Scrolling to something in a panel is an action of its own.
#[tokio::test]
async fn a_scroll_to_something_in_a_panel_brings_it_into_view() {
    let Some((browser, tree)) = start().await else {
        return;
    };
    let html = format!(
        "<div id=menu style=\"height:120px;overflow:auto\">{}</div>",
        items()
    );
    let url = serve(vec![page(&html)]).await;
    open(&browser, &format!("{url}0")).await;
    // Within the window, but past the panel's end.
    act(&browser, &tree, Intent::Scroll, "Item 14")
        .await
        .unwrap();
    let shown = "(() => { const a = menu.children[13].getBoundingClientRect(), b = menu.getBoundingClientRect(); return a.top >= b.top && a.bottom <= b.bottom; })()";
    assert_eq!(eval(&browser, shown).await, true);
}

/// Nothing but a script can bring these into view.
#[tokio::test]
async fn what_no_wheel_can_reach_is_still_hidden() {
    let Some((browser, tree)) = start().await else {
        return;
    };
    let items = items();
    let pages = [
        format!("<div style=\"height:120px;overflow:hidden\">{items}</div>"),
        // A menu that is folded in.
        format!("<div style=\"max-height:0;overflow:auto\">{items}</div>"),
        // Before the start of what scrolls.
        "<div style=\"height:120px;overflow:auto;position:relative\"><button style=\"position:absolute;top:-200px\">Item 40</button><div style=\"height:900px\"></div></div>".into(),
        // In a panel that scrolls, but which is cut away itself.
        format!("<div style=\"height:100px;overflow:hidden\"><div style=\"height:200px\"></div><div style=\"height:120px;overflow:auto\">{items}</div></div>"),
    ];
    let url = serve(pages.iter().map(|html| page(html)).collect()).await;
    for i in 0..pages.len() {
        open(&browser, &format!("{url}{i}")).await;
        let (kind, why) = act(&browser, &tree, Intent::Tap, "Item 40")
            .await
            .unwrap_err();
        assert_eq!(kind, ErrorKind::NotActionable, "{i}: {why}");
        assert!(why.contains("not visible"), "{i}: {why}");
    }
}
