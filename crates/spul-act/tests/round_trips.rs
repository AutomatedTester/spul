//! What one tap asks of a real browser (Chrome, or Firefox with
//! `SPUL_BROWSER=firefox`). Each round trip adds to every action, so a tap
//! that needs another one has to say why here.
//!
//! The count is of the whole process, so this file has one test.
//!
//! It needs that browser (see `LaunchOptions::try_from_env`). Without it the
//! test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as it is in
//! CI.

use std::{future::Future, sync::Arc, time::Duration};

use serde_json::Value;
use spul_act::{settle, Actor, SettleFrom};
use spul_browser::{
    browser::{Browser, LaunchOptions},
    counts, BrowserSession,
};
use spul_protocol::{
    protocol::{ActPerformParams, Intent, Locator},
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

/// The tree, the hit-test, the move, the tree again, the press, and the tree
/// it left.
const ONE_TAP: u64 = 6;

/// The same with a frame in the page: its own tree for each of the three, and
/// the pointer's frame looked up.
const ONE_TAP_WITH_A_FRAME: u64 = ONE_TAP + 3 + 1;

/// A tap that adds a frame, which only the last tree has.
const ONE_TAP_ADDING_A_FRAME: u64 = ONE_TAP + 1;

/// A timeline that keeps nothing.
struct Discard;

impl TimelineWriter for Discard {
    fn run(&self) -> &str {
        "round-trips"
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

/// Serves a page whose button "Add" counts its presses, and whose button
/// "Frame" adds a frame.
async fn serve() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = tcp.read(&mut buf).await;
                let html = "<!doctype html><title>Cart</title>\
                    <button onclick=\"n.textContent = +n.textContent + 1\">Add</button>\
                    <button onclick=\"document.body.append(document.createElement('iframe'))\">\
                    Frame</button><p id=n>0</p>";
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
async fn a_tap_makes_no_more_round_trips_than_it_needs() {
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

    let tap = |name: &'static str| {
        let (browser, tree) = (&browser, &tree);
        async move {
            let before = counts::round_trips();
            let mut actor = Actor::new(browser.as_ref(), tree, &Discard);
            actor.config.idle_ceiling = CEILING;
            within(actor.perform(&ActPerformParams {
                session: "s".into(),
                intent: Intent::Tap,
                locator: Locator {
                    role: Some("button".into()),
                    name: Some(name.into()),
                    ..Locator::default()
                },
                text: None,
                max_bytes: None,
            }))
            .await
            .unwrap();
            counts::round_trips() - before
        }
    };
    assert_eq!(tap("Add").await, ONE_TAP);
    assert_eq!(tap("Frame").await, ONE_TAP_ADDING_A_FRAME);
    assert_eq!(tap("Add").await, ONE_TAP_WITH_A_FRAME);

    drop(tree);
    let browser = Arc::try_unwrap(browser).unwrap_or_else(|_| panic!("browser still shared"));
    within(browser.close()).await.unwrap();
}
