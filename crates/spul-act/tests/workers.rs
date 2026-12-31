//! A page that asks a web worker for something settles once it has the
//! answer, and is not held for ever by a worker that gives none, in a real
//! browser (Chrome, or Firefox with `SPUL_BROWSER=firefox`).
//!
//! It needs that browser (see `LaunchOptions::try_from_env`). Without it the
//! tests say so and pass, unless `SPUL_REQUIRE_BROWSER` is set, as it is in
//! CI.

use std::{
    future::Future,
    time::{Duration, Instant},
};

use serde_json::json;
use spul_act::{settle, SettleFrom};
use spul_browser::{
    browser::{Browser, LaunchOptions},
    BrowserSession,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::timeout,
};

const IDLE_PROBE: &str = include_str!("../../../probe/web/generated/idle.js");

/// The longest that settling may take.
const CEILING: Duration = Duration::from_secs(30);

/// Answers each `[ms, text]` with the text, that much later. With no text it
/// says nothing.
const WORKER: &str = "\
    const hear = (port) => (e) => {\
      const [ms, text] = e.data;\
      if (text) setTimeout(() => port.postMessage(text), ms);\
    };\
    onmessage = hear(self);\
    onconnect = (e) => { e.ports[0].onmessage = hear(e.ports[0]); };";

async fn within<T>(f: impl Future<Output = T>) -> T {
    timeout(Duration::from_secs(60), f)
        .await
        .expect("timed out")
}

/// How long `/slow/worker.js` takes to come: longer than a worker may say
/// nothing.
const SLOW: Duration = Duration::from_secs(3);

/// Opens a page that runs `script` once it has loaded, waits until it has
/// settled, and gives what it logged by then and how long that took. `None`
/// if there is no browser.
async fn settled(script: &str) -> Option<(String, Duration)> {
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
    let page = format!(
        "<!doctype html><title>App</title><script>\
           let log = '';\
           const heard = (e) => {{ log += e.data; }};\
           onload = () => {{ {script} }};\
         </script>"
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            let page = page.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = tcp.read(&mut buf).await.unwrap_or(0);
                let slow = buf[..n].starts_with(b"GET /slow/worker.js");
                let script = slow || buf[..n].starts_with(b"GET /worker.js");
                if slow {
                    tokio::time::sleep(SLOW).await;
                }
                let (kind, body) = if script {
                    ("text/javascript", WORKER)
                } else {
                    ("text/html", page.as_str())
                };
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\ncontent-length: {}\r\n\
                     connection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = tcp.write_all(reply.as_bytes()).await;
            });
        }
    });
    let browser = within(Browser::launch(&options)).await.unwrap();
    within(browser.add_preload_script(&format!(
        "(send) => {{\n{IDLE_PROBE}\n__spulIdle.startIdle(window, send, () => 1);\n}}"
    )))
    .await
    .unwrap();
    let from = Instant::now();
    within(browser.navigate(&format!("http://{addr}/")))
        .await
        .unwrap();
    within(settle(&browser, SettleFrom::Load, CEILING))
        .await
        .unwrap();
    let took = from.elapsed();
    let log = within(browser.bidi().command(
        "script.evaluate",
        json!({
            "expression": "log",
            "target": {"context": browser.context()},
            "awaitPromise": false,
        }),
    ))
    .await
    .unwrap();
    within(browser.close()).await.unwrap();
    Some((log["result"]["value"].as_str().unwrap().to_owned(), took))
}

#[tokio::test]
async fn a_page_waits_for_what_it_asked_a_worker() {
    for (script, logged) in [
        (
            "const w = new Worker('/worker.js');\
             w.onmessage = heard;\
             w.postMessage([600, 'one ']);\
             w.postMessage([900, 'two ']);",
            "one two ",
        ),
        // What it does with an answer can be to ask for more.
        (
            "const w = new Worker('/worker.js');\
             w.addEventListener('message', (e) => {\
               heard(e);\
               if (log === 'one ') w.postMessage([600, 'two ']);\
             });\
             w.postMessage([300, 'one ']);",
            "one two ",
        ),
        (
            "const w = new SharedWorker('/worker.js');\
             w.port.onmessage = heard;\
             w.port.postMessage([600, 'one ']);",
            "one ",
        ),
        // A page can have a kind of worker of its own.
        (
            "class Mine extends Worker {\
               #heard = [];\
               addEventListener(type, then) {\
                 this.#heard.push(type);\
                 super.addEventListener(type, then);\
               }\
             }\
             const w = new Mine('/worker.js');\
             w.addEventListener('message', heard);\
             w.postMessage([600, 'one ']);",
            "one ",
        ),
        // It says nothing while its script is on the way.
        (
            "const w = new Worker('/slow/worker.js#it');\
             w.onmessage = heard;\
             w.postMessage([5, 'one ']);",
            "one ",
        ),
    ] {
        let Some((log, _)) = settled(script).await else {
            return;
        };
        assert_eq!(log, logged, "{script}");
    }
}

#[tokio::test]
async fn a_worker_with_no_answer_does_not_hold_the_page() {
    for script in [
        // One that says nothing.
        "const w = new Worker('/worker.js');\
         w.postMessage([0]);",
        // One that is stopped, and one that answers far too late.
        "const w = new Worker('/worker.js');\
         w.postMessage([60000, 'late ']);\
         w.terminate();",
        "new Worker('/worker.js?').postMessage([60000, 'late ']);",
        // One the page never stops talking to.
        "const w = new Worker('/worker.js');\
         w.onmessage = () => w.postMessage([5, 'more ']);\
         w.postMessage([5, 'more ']);",
        "const w = new Worker('/worker.js');\
         const ask = () => w.postMessage([20, 'more ']);\
         w.onmessage = () => setTimeout(ask, 50);\
         ask();",
        // One that answers at once, so the page is never still for a frame.
        "const w = new Worker('/worker.js');\
         const ask = () => w.postMessage([0, 'more ']);\
         w.onmessage = () => setTimeout(ask, 50);\
         ask();",
        "const w = new Worker('/worker.js');\
         const ask = () => w.postMessage([0, 'more ']);\
         w.onmessage = () => requestAnimationFrame(() => setTimeout(ask, 200));\
         ask();",
    ] {
        let Some((log, took)) = settled(script).await else {
            return;
        };
        assert_eq!(log, "", "{script}");
        assert!(took < Duration::from_secs(15), "{took:?}: {script}");
    }
}
