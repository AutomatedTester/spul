//! The clock probe (`probe/web/generated/clock.js`) in a real browser
//! (Chrome, or Firefox with `SPUL_BROWSER=firefox`), with the idle probe
//! beside it, driven only through Spul's own WebDriver BiDi driver.
//!
//! These need that browser (see `LaunchOptions::try_from_env`). Without it
//! a test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as it
//! is in CI.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use spul_act::{settle, SettleFrom, VirtualClock};
use spul_browser::{
    browser::{Browser, LaunchOptions},
    BrowserSession,
};
use spul_protocol::{
    protocol::{ClockAdvanceParams, ProbeMessage},
    timeline::{Origin, RunOutcome, Stream},
    tool::ToolResult,
};
use spul_timeline::{Hash, TimelineWriter};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::timeout,
};

const IDLE_PROBE: &str = include_str!("../../../probe/web/generated/idle.js");
const CLOCK_PROBE: &str = include_str!("../../../probe/web/generated/clock.js");

/// 2000-01-01T00:00:00Z, the virtual clock's default start.
const START_MS: u64 = 946_684_800_000;

const CEILING: Duration = Duration::from_secs(30);

/// Which probe's preload script runs first. The daemon replaces the
/// clock's each time the clock moves, so on later pages it runs second.
#[derive(Clone, Copy, Debug)]
enum Order {
    ClockFirst,
    IdleFirst,
}

fn clock_preload(seed: u32) -> String {
    format!(
        "(send) => {{\n{CLOCK_PROBE}\n__spulClock.installClock(send, {{\"now_ms\": {START_MS}, \"seed\": {seed}}});\n}}"
    )
}

fn idle_preload() -> String {
    format!(
        "(send) => {{\n{IDLE_PROBE}\n\
         globalThis.__spulProbe ??= {{\n\
           handlers: {{}},\n\
           call(command) {{ return this.handlers[command.type](command); }},\n\
         }};\n\
         __spulIdle.startIdle(window, send, () => 1);\n}}"
    )
}

async fn launch(order: Order, seed: u32) -> Option<Browser> {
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
    let browser = within(Browser::launch(&options)).await.unwrap();
    let scripts = match order {
        Order::ClockFirst => [clock_preload(seed), idle_preload()],
        Order::IdleFirst => [idle_preload(), clock_preload(seed)],
    };
    for script in scripts {
        within(browser.add_preload_script(&script)).await.unwrap();
    }
    Some(browser)
}

async fn within<T>(f: impl std::future::Future<Output = T>) -> T {
    timeout(Duration::from_secs(60), f)
        .await
        .expect("timed out")
}

/// Serves `html` for every request and returns the server's URL.
async fn serve(html: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = tcp.read(&mut buf).await;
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

/// Serves `html` for every request, but answers `/slow` half a second
/// late, and returns the server's URL.
async fn serve_slow(html: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = tcp.read(&mut buf).await.unwrap_or(0);
                let slow = buf[..n].starts_with(b"GET /slow ");
                if slow {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
                let body = if slow { "slow" } else { html };
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = tcp.write_all(reply.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}/")
}

/// Opens the page and waits for its probe's first idle.
async fn open(browser: &Browser, html: &'static str) {
    let url = serve(html).await;
    within(browser.navigate(&url)).await.unwrap();
    within(settle(browser, SettleFrom::Load, CEILING))
        .await
        .unwrap();
}

async fn call(browser: &Browser, command: Value) -> Value {
    within(browser.probe_call(command)).await.unwrap()
}

/// A page that keeps a log the test reads back with the `log` command.
const LOG: &str = "<script>\
     window.log = [];\
     __spulProbe.handlers.log = () => window.log;\
     </script>";

fn page(body: &str) -> &'static str {
    Box::leak(format!("{LOG}{body}").into_boxed_str())
}

#[tokio::test]
async fn a_thirty_second_timeout_fires_on_advance_in_milliseconds() {
    for order in [Order::ClockFirst, Order::IdleFirst] {
        let Some(browser) = launch(order, 0).await else {
            return;
        };
        // A 30s timeout, a running animation-frame loop and a 1s interval:
        // none of them keeps the page from settling.
        open(
            &browser,
            page(
                "<script>\
                 log.push(['start', Date.now(), performance.now()]);\
                 setTimeout(() => log.push(['timeout', Date.now()]), 30000);\
                 setInterval(() => {}, 1000);\
                 const loop = () => requestAnimationFrame(loop); loop();\
                 </script>",
            ),
        )
        .await;
        assert_eq!(
            call(&browser, json!({"type": "log"})).await,
            json!([["start", START_MS, 0]]),
            "{order:?}"
        );

        let began = Instant::now();
        let state = call(
            &browser,
            json!({"type": "clock.advance", "to_ms": START_MS + 30_000}),
        )
        .await;
        assert!(began.elapsed() < Duration::from_secs(5), "{order:?}");
        assert_eq!(state["now_ms"], json!(START_MS + 30_000), "{order:?}");
        // 30 interval runs, the timeout and about 1800 frames.
        let fired = state["fired"].as_u64().unwrap();
        assert!((1820..=1840).contains(&fired), "{order:?}: fired {fired}");
        assert_eq!(
            call(&browser, json!({"type": "log"})).await,
            json!([["start", START_MS, 0], ["timeout", START_MS + 30_000]]),
            "{order:?}"
        );
        within(browser.close()).await.unwrap();
    }
}

#[tokio::test]
async fn a_timer_due_now_runs_without_the_clock_moving_and_the_page_settles() {
    for order in [Order::ClockFirst, Order::IdleFirst] {
        let Some(browser) = launch(order, 0).await else {
            return;
        };
        open(
            &browser,
            page("<script>setTimeout(() => log.push(Date.now()), 0);</script>"),
        )
        .await;
        assert_eq!(
            call(&browser, json!({"type": "log"})).await,
            json!([START_MS]),
            "{order:?}"
        );
        let now = call(&browser, json!({"type": "clock.now"})).await;
        assert_eq!(
            now,
            json!({"now_ms": START_MS, "fired": 0, "pending": 0, "next_due_ms": null}),
            "{order:?}"
        );
        within(browser.close()).await.unwrap();
    }
}

#[tokio::test]
async fn random_numbers_repeat_for_the_same_seed() {
    let mut runs = Vec::new();
    for seed in [7, 7, 8] {
        let Some(browser) = launch(Order::ClockFirst, seed).await else {
            return;
        };
        open(
            &browser,
            page(
                "<script>\
                 log.push(Math.random(), Array.from(crypto.getRandomValues(new Uint8Array(4))));\
                 </script>",
            ),
        )
        .await;
        runs.push(call(&browser, json!({"type": "log"})).await);
        within(browser.close()).await.unwrap();
    }
    assert_eq!(runs[0], runs[1]);
    assert_ne!(runs[0], runs[2]);
}

#[tokio::test]
async fn a_css_animation_moves_only_with_the_clock() {
    let Some(browser) = launch(Order::IdleFirst, 0).await else {
        return;
    };
    open(
        &browser,
        page(
            "<style>@keyframes grow { from { width: 0 } to { width: 100px } }</style>\
             <div id=bar style='height:10px;background:red;animation:grow 10s linear forwards'></div>\
             <script>__spulProbe.handlers.width = () => document.getElementById('bar').getBoundingClientRect().width;\
             addEventListener('animationend', () => log.push(['end', Date.now()]));</script>",
        ),
    )
    .await;
    let width = |v: Value| v.as_f64().unwrap();
    assert!(width(call(&browser, json!({"type": "width"})).await) < 5.0);
    call(
        &browser,
        json!({"type": "clock.advance", "to_ms": START_MS + 5_000}),
    )
    .await;
    let half = width(call(&browser, json!({"type": "width"})).await);
    // It starts from 0 at the clock's position, however late the probe saw it.
    assert!((49.5..=50.5).contains(&half), "width {half}");
    call(
        &browser,
        json!({"type": "clock.advance", "to_ms": START_MS + 10_000}),
    )
    .await;
    assert_eq!(width(call(&browser, json!({"type": "width"})).await), 100.0);
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn a_worker_is_reported_as_escaping_the_clock() {
    let Some(browser) = launch(Order::ClockFirst, 0).await else {
        return;
    };
    let url = serve(page(
        "<script>new Worker(URL.createObjectURL(new Blob(['setTimeout(() => {}, 10)'])));</script>",
    ))
    .await;
    within(browser.navigate(&url)).await.unwrap();
    let mut escaped = None;
    while escaped.is_none() {
        if let ProbeMessage::ClockEscaped { api, .. } =
            within(browser.next_probe_message()).await.unwrap()
        {
            escaped = Some(api);
        }
    }
    assert_eq!(escaped.as_deref(), Some("Worker"));
    within(browser.close()).await.unwrap();
}

/// A timeline that keeps nothing: these tests read the page, not the run.
struct Discard;

impl TimelineWriter for Discard {
    fn run(&self) -> &str {
        "clock-probe"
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

#[tokio::test]
async fn a_frames_timer_fires_when_the_page_is_advanced() {
    for order in [Order::ClockFirst, Order::IdleFirst] {
        let Some(browser) = launch(order, 0).await else {
            return;
        };
        open(
            &browser,
            page(
                "<iframe srcdoc=\"<script>\
                 setTimeout(() => parent.log.push(['frame', Date.now()]), 30000);\
                 </script>\"></iframe>",
            ),
        )
        .await;
        let clock = VirtualClock::new(START_MS as f64, 0);
        let now = within(clock.now(&browser)).await.unwrap();
        assert_eq!(now.pending, 1, "{order:?}: {now:?}");
        let params = ClockAdvanceParams {
            session: "s1".into(),
            ms: Some(30_000.0),
            to: None,
        };
        let moved = within(clock.advance(&browser, &Discard, &params, CEILING))
            .await
            .unwrap();
        assert_eq!((moved.fired, moved.pending), (1, 0), "{order:?}: {moved:?}");
        assert_eq!(
            call(&browser, json!({"type": "log"})).await,
            json!([["frame", START_MS + 30_000]]),
            "{order:?}"
        );
        within(browser.close()).await.unwrap();
    }
}

#[tokio::test]
async fn an_advance_settles_after_the_work_a_frames_timer_started() {
    for order in [Order::ClockFirst, Order::IdleFirst] {
        for _ in 0..5 {
            let Some(browser) = launch(order, 0).await else {
                return;
            };
            let url = serve_slow(page(
                "<iframe srcdoc=\"<script>\
                 setTimeout(() => fetch('/slow').then(() => parent.log.push('fetched')), 30000);\
                 </script>\"></iframe>",
            ))
            .await;
            within(browser.navigate(&url)).await.unwrap();
            within(settle(&browser, SettleFrom::Load, CEILING))
                .await
                .unwrap();
            let clock = VirtualClock::new(START_MS as f64, 0);
            let params = ClockAdvanceParams {
                session: "s1".into(),
                ms: Some(30_000.0),
                to: None,
            };
            within(clock.advance(&browser, &Discard, &params, CEILING))
                .await
                .unwrap();
            assert_eq!(
                call(&browser, json!({"type": "log"})).await,
                json!(["fetched"]),
                "{order:?}"
            );
            within(browser.close()).await.unwrap();
        }
    }
}
