//! Scrolling to an element can reveal another that matches the same locator,
//! as a header that shows once the page has scrolled does. The action stays
//! on the element it chose, in a real browser (Chrome, or Firefox with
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
        "revealed"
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

/// Serves a page with a "Basket" button far below, and another in a header
/// that stays at the top and shows only once the page has scrolled.
async fn serve() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = tcp.read(&mut buf).await;
                let html = "<!doctype html><title>Shop</title>\
                    <header style=\"position:fixed;top:0;left:0;opacity:0\">\
                    <button onclick=\"said.textContent += 'header '\">Basket</button></header>\
                    <p id=said style=\"margin-top:100px\"></p>\
                    <div style=\"height:3000px\"></div>\
                    <button onclick=\"said.textContent += 'footer '\">Basket</button>\
                    <div style=\"height:3000px\"></div>\
                    <script>addEventListener('scroll', () => {\
                    document.querySelector('header').style.opacity = 1 })</script>";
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

#[tokio::test]
async fn a_tap_stays_on_the_element_it_chose_when_scrolling_reveals_another() {
    let options = match LaunchOptions::try_from_env() {
        Ok(options) => options,
        Err(missing) => {
            assert!(
                std::env::var_os("SPUL_REQUIRE_BROWSER").is_none(),
                "SPUL_REQUIRE_BROWSER is set but {missing}"
            );
            eprintln!("skipped: {missing}");
            return;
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
    within(browser.navigate(&serve().await)).await.unwrap();
    within(settle(browser.as_ref(), SettleFrom::Load, CEILING))
        .await
        .unwrap();

    let mut actor = Actor::new(browser.as_ref(), &tree, &Discard);
    actor.config.idle_ceiling = CEILING;
    let basket = ActPerformParams {
        session: "s".into(),
        intent: Intent::Tap,
        locator: Locator {
            role: Some("button".into()),
            name: Some("Basket".into()),
            ..Locator::default()
        },
        text: None,
        max_bytes: None,
    };
    within(actor.perform(&basket)).await.unwrap();
    let said = within(browser.bidi().command(
        "script.evaluate",
        json!({
            "expression": "said.textContent",
            "target": {"context": browser.context()},
            "awaitPromise": false,
        }),
    ))
    .await
    .unwrap();
    assert_eq!(said["result"]["value"], "footer ");

    // Both are in sight now, so the next tap has to say which it means.
    let err = within(actor.perform(&basket)).await.unwrap_err();
    assert_eq!(err.data.kind, ErrorKind::Ambiguous);

    drop(tree);
    let browser = Arc::try_unwrap(browser).unwrap_or_else(|_| panic!("browser still shared"));
    within(browser.close()).await.unwrap();
}
