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
           `${{e.composedPath()[0].textContent}} ${{e.isTrusted}} ${{scrollY > 0}}`) }})</script>"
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
        // As a row of columns does it in its container.
        (
            "wider than what holds it",
            format!("<div style=\"width:300px;overflow:hidden\"><div style=\"margin:0 -15px;height:120px;overflow:auto\">{}</div></div>{tall}", items.replace("display:block", "display:block;width:100%")),
            false,
        ),
        (
            "partly cut off",
            format!("<div style=\"height:200px;overflow:auto\"><div style=\"height:180px\">Top</div><div style=\"height:120px;overflow:auto\">{items}</div></div>{tall}"),
            false,
        ),
        (
            "filled by another",
            format!("<div style=\"height:300px;width:200px;overflow:auto;scrollbar-width:none\"><div style=\"height:300px;overflow:auto;scrollbar-width:none\">{items}</div><div style=\"height:900px\"></div></div>{tall}"),
            false,
        ),
        (
            "chat log",
            format!("<div style=\"height:120px;overflow:auto;display:flex;flex-direction:column-reverse\">{}</div>{tall}", items.replace("display:block", "flex:none")),
            false,
        ),
        (
            "zoomed",
            format!("<div style=\"height:120px;width:200px;overflow:auto;transform:scale(2);transform-origin:0 0\">{items}</div>{tall}"),
            false,
        ),
        (
            "zoomed out",
            format!("<div style=\"height:240px;width:200px;overflow:auto;transform:scale(.5);transform-origin:0 0\">{items}</div>{tall}"),
            false,
        ),
        // It keeps the wheel for itself, as a map does.
        (
            "around a map",
            format!("<div style=\"height:200px;overflow:auto\"><nav aria-label=Sizes style=\"padding-bottom:200px\">{items}</nav><div id=map style=\"position:sticky;bottom:60px;height:80px;width:100%;background:#eee\"></div></div>{tall}<script>map.addEventListener('wheel', (e) => e.preventDefault(), {{passive: false}})</script>"),
            false,
        ),
        // The page does not scroll: its body does.
        (
            "below the fold of a body that scrolls",
            format!("<style>html,body{{height:100%;overflow-x:hidden}}</style><div style=\"height:2000px\"></div><div style=\"height:120px;overflow:auto\">{items}</div>{tall}"),
            false,
        ),
        (
            "shadow root",
            format!("<x-menu></x-menu>{tall}<script>document.querySelector('x-menu').attachShadow({{mode: 'open'}}).innerHTML = '<div style=\"height:120px;overflow:auto\">{items}</div>'</script>"),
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
        let expected = [14, 40, 2]
            .map(|item| format!("Item {item} true {scrolls}"))
            .join(",");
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
        // Folded in with a clip, and with a border around it.
        format!("<div style=\"height:120px;overflow:auto;clip-path:inset(0 0 100% 0)\">{items}</div>"),
        format!("<div style=\"height:0;overflow:hidden;border:1px solid\"><div style=\"height:120px;overflow:auto\">{items}</div></div>"),
        // No wheel turns over it, and another panel lies over it.
        format!("<div style=\"height:120px;overflow:auto;pointer-events:none\">{items}</div>"),
        format!("<div style=\"height:120px;overflow:auto\">{items}</div><div style=\"position:absolute;inset:0;background:#fff;overflow:auto\"><div style=\"height:3000px\"></div></div>"),
        // In a panel that scrolls, but which is cut away itself.
        format!("<div style=\"height:100px;overflow:hidden\"><div style=\"height:200px\"></div><div style=\"height:120px;overflow:auto\">{items}</div></div>"),
    ];
    let url = serve(pages.iter().map(|html| page(html)).collect()).await;
    for i in 0..pages.len() {
        open(&browser, &format!("{url}{i}")).await;
        for intent in [Intent::Tap, Intent::Scroll] {
            let (kind, why) = act(&browser, &tree, intent, "Item 40").await.unwrap_err();
            assert_eq!(kind, ErrorKind::NotActionable, "{i}: {why}");
            assert!(why.contains("not visible"), "{i}: {why}");
        }
        let turned = "[...document.querySelectorAll('div')].some((e) => e.scrollTop !== 0)";
        assert_eq!(eval(&browser, turned).await, false, "{i}");
    }
}

/// A dialog has a button of its own with the name of one behind it.
#[tokio::test]
async fn what_a_dialog_covers_in_a_panel_is_not_taken_for_what_is_in_it() {
    let Some((browser, tree)) = start().await else {
        return;
    };
    let html = format!(
        "<div style=\"height:120px;overflow:auto\">{}</div>\
         <dialog><p>Sizes</p><button>Item 40</button></dialog>\
         <script>document.querySelector('dialog').showModal()</script>",
        items()
    );
    let url = serve(vec![page(&html)]).await;
    open(&browser, &format!("{url}0")).await;
    act(&browser, &tree, Intent::Tap, "Item 40").await.unwrap();
    let said = eval(&browser, "document.activeElement.parentElement.localName").await;
    assert_eq!(said, "dialog");
}

/// A button that stays in the window whatever its panel does.
#[tokio::test]
async fn what_can_be_seen_past_its_panels_edge_needs_no_wheel() {
    let Some((browser, tree)) = start().await else {
        return;
    };
    let html = format!(
        "<div id=menu style=\"height:120px;overflow:auto\">{}\
         <button style=\"position:fixed;top:112px;left:200px;height:40px\">Help</button></div>",
        items()
    );
    let url = serve(vec![page(&html)]).await;
    open(&browser, &format!("{url}0")).await;
    for intent in [Intent::Scroll, Intent::Tap] {
        act(&browser, &tree, intent, "Help").await.unwrap();
    }
    assert_eq!(eval(&browser, "menu.scrollTop").await, 0);
}

/// A text has a box of its own, which is not that of the element it is in.
#[tokio::test]
async fn a_scroll_to_a_text_in_a_panel_brings_the_text_into_view() {
    let Some((browser, tree)) = start().await else {
        return;
    };
    let lines: String = (0..40).map(|i| format!("Line {i}<br>")).collect();
    let pages = [
        format!("<div id=menu style=\"height:100px;overflow:auto\"><div>{lines}</div></div>"),
        format!("<div id=menu style=\"height:100px;overflow:auto\">{lines}</div>"),
    ];
    let url = serve(pages.iter().map(|html| page(html)).collect()).await;
    for i in 0..pages.len() {
        open(&browser, &format!("{url}{i}")).await;
        for line in [8, 39, 1] {
            let mut actor = Actor::new(browser.as_ref(), &tree, &Discard);
            actor.config.idle_ceiling = CEILING;
            let params = ActPerformParams {
                session: "s".into(),
                intent: Intent::Scroll,
                locator: Locator {
                    role: Some("text".into()),
                    name: Some(format!("Line {line}")),
                    ..Locator::default()
                },
                text: None,
                max_bytes: None,
            };
            within(actor.perform(&params)).await.unwrap();
            let shown = format!(
                "(() => {{ const range = document.createRange(); \
                 const texts = document.createTreeWalker(menu, NodeFilter.SHOW_TEXT); \
                 while (texts.nextNode().data !== 'Line {line}'); \
                 range.selectNodeContents(texts.currentNode); \
                 const a = range.getBoundingClientRect(), b = menu.getBoundingClientRect(); \
                 const middle = (a.top + a.bottom) / 2; \
                 return middle > b.top && middle < b.bottom; }})()"
            );
            assert_eq!(eval(&browser, &shown).await, true, "{i}: Line {line}");
        }
    }
}

/// Something can start just where a panel's border or scrollbar does.
#[tokio::test]
async fn what_lies_under_a_panels_own_edge_is_brought_into_view() {
    let Some((browser, tree)) = start().await else {
        return;
    };
    let items = items();
    let pages = [
        format!("<div style=\"height:120px;border:1px solid;overflow:auto\">{items}</div>"),
        format!("<div style=\"height:120px;border:12px solid;overflow:scroll\">{items}</div>"),
    ];
    let url = serve(pages.iter().map(|html| page(html)).collect()).await;
    for i in 0..pages.len() {
        for item in 1..=8 {
            open(&browser, &format!("{url}{i}")).await;
            let item = format!("Item {item}");
            let done = act(&browser, &tree, Intent::Tap, &item).await;
            assert!(done.is_ok(), "{i}, {item}: {done:?}");
            let said = eval(&browser, "window.taps.join()").await;
            assert_eq!(said, format!("{item} true false"), "{i}");
        }
    }
}

/// A panel only moves what lies in its own flow.
#[tokio::test]
async fn a_closed_sheet_inside_a_panel_stays_hidden() {
    let Some((browser, tree)) = start().await else {
        return;
    };
    let main = "<main style=\"height:100vh;overflow:auto\"><button>Item 40</button><div style=\"height:2000px\"></div>";
    let sheet = "<button>Item 40</button><button>Item 2</button></div></main>";
    let pages = [
        format!("{main}<div style=\"position:fixed;left:0;right:0;bottom:0;height:200px;transform:translateY(100%)\">{sheet}"),
        format!("{main}<div style=\"position:fixed;top:100%;height:200px\">{sheet}"),
        format!("{main}<div style=\"position:absolute;top:100%;height:200px\">{sheet}"),
    ];
    let url = serve(pages.iter().map(|html| page(html)).collect()).await;
    for i in 0..pages.len() {
        open(&browser, &format!("{url}{i}")).await;
        let (kind, why) = act(&browser, &tree, Intent::Tap, "Item 2")
            .await
            .unwrap_err();
        assert_eq!(kind, ErrorKind::NotActionable, "{i}: {why}");
        assert!(why.contains("not visible"), "{i}: {why}");
        let top = "document.querySelector('main').scrollTop";
        assert_eq!(eval(&browser, top).await, 0, "{i}");
        let done = act(&browser, &tree, Intent::Tap, "Item 40").await;
        assert!(done.is_ok(), "{i}: {done:?}");
    }
}

/// It is not in the window, so no hit-test says what covers it.
#[tokio::test]
async fn a_dialog_covers_a_panel_below_the_fold_too() {
    let Some((browser, tree)) = start().await else {
        return;
    };
    let html = format!(
        "<div style=\"height:2000px\"></div><div style=\"height:120px;overflow:auto\">{}</div>\
         <dialog><p>Sizes</p><button>Item 40</button></dialog>\
         <script>document.querySelector('dialog').showModal()</script>",
        items()
    );
    let url = serve(vec![page(&html)]).await;
    open(&browser, &format!("{url}0")).await;
    act(&browser, &tree, Intent::Tap, "Item 40").await.unwrap();
}

/// What a panel can be scrolled to can still be cut off by what holds the panel.
#[tokio::test]
async fn the_end_of_a_panel_that_is_cut_off_for_good_stays_hidden() {
    let Some((browser, tree)) = start().await else {
        return;
    };
    let items = items();
    let html = format!(
        "<div style=\"height:300px;overflow:hidden\"><div style=\"height:60px\"></div>\
         <div id=menu style=\"height:300px;overflow:auto\">{items}<button style=\"display:block;height:30px\">End</button></div></div>"
    );
    let url = serve(vec![page(&html)]).await;
    open(&browser, &format!("{url}0")).await;
    let (_, why) = act(&browser, &tree, Intent::Tap, "End").await.unwrap_err();
    assert!(why.contains("not visible"), "{why}");
    assert_eq!(eval(&browser, "menu.scrollTop").await, 0);
    act(&browser, &tree, Intent::Tap, "Item 20").await.unwrap();
}

/// A list is often longer than the window, and what it scrolls in a little
/// taller than what is left of it under a header.
#[tokio::test]
async fn a_scroll_to_something_longer_than_its_panel_goes_to_its_middle() {
    let Some((browser, tree)) = start().await else {
        return;
    };
    let rows = "<button style=\"display:block;height:30px\">Row</button>".repeat(300);
    let html = format!(
        "<header style=\"height:60px\">Shop</header>\
         <main style=\"height:100vh;overflow:auto\"><button style=\"display:block;width:200px;height:9000px\">Item 1</button>{rows}</main>"
    );
    let url = serve(vec![page(&html)]).await;
    for intent in [Intent::Scroll, Intent::Hover] {
        open(&browser, &format!("{url}0")).await;
        let done = act(&browser, &tree, intent, "Item 1").await;
        assert!(done.is_ok(), "{done:?}");
    }
    let top = eval(&browser, "document.querySelector('main').scrollTop").await;
    assert!(top.as_f64().unwrap() > 3000.0, "{top}");
}

/// A carousel can keep the wheel, and half of a card is in view.
#[tokio::test]
async fn a_scroll_to_what_shows_in_part_passes_if_no_wheel_moves_it() {
    let Some((browser, tree)) = start().await else {
        return;
    };
    let cards: String = (1..=5)
        .map(|i| format!("<button style=\"flex:0 0 200px;height:100px\">Item {i}</button>"))
        .collect();
    let html = format!(
        "<div id=menu style=\"width:290px;overflow-x:auto;display:flex\">{cards}</div>\
         <script>menu.addEventListener('wheel', (e) => e.preventDefault(), {{passive: false}})</script>"
    );
    let url = serve(vec![page(&html)]).await;
    open(&browser, &format!("{url}0")).await;
    act(&browser, &tree, Intent::Scroll, "Item 2")
        .await
        .unwrap();
    // Nothing of this one shows.
    let (_, why) = act(&browser, &tree, Intent::Scroll, "Item 4")
        .await
        .unwrap_err();
    assert!(why.contains("could not scroll"), "{why}");
}
