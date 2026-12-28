//! A page that reads an answer as a stream settles once it has read all of
//! it, and is not held for ever by one that never ends, in a real browser
//! (Chrome, or Firefox with `SPUL_BROWSER=firefox`).
//!
//! It needs that browser (see `LaunchOptions::try_from_env`). Without it the
//! tests say so and pass, unless `SPUL_REQUIRE_BROWSER` is set, as it is in
//! CI.

use std::{future::Future, time::Duration};

use serde_json::json;
use spul_act::{settle, SettleFrom};
use spul_browser::{
    browser::{Browser, LaunchOptions},
    BrowserSession,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::{sleep, timeout},
};

const IDLE_PROBE: &str = include_str!("../../../probe/web/generated/idle.js");

/// How long after its first part `/late` sends its second.
const LATE: Duration = Duration::from_millis(600);

/// The longest that settling may take.
const CEILING: Duration = Duration::from_secs(10);

async fn within<T>(f: impl Future<Output = T>) -> T {
    timeout(Duration::from_secs(60), f)
        .await
        .expect("timed out")
}

async fn answer(mut tcp: TcpStream, page: String) -> std::io::Result<()> {
    let mut buf = [0u8; 4096];
    let n = tcp.read(&mut buf).await?;
    let request = String::from_utf8_lossy(&buf[..n]).into_owned();
    let path = request.split(' ').nth(1).unwrap_or("/");
    let kind = match path {
        "/" => "text/html",
        _ => "text/x-component",
    };
    let head = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\ncache-control: no-store\r\n\
         transfer-encoding: chunked\r\nconnection: close\r\n\r\n"
    );
    tcp.write_all(head.as_bytes()).await?;
    let mut send = async |part: &str| {
        let chunk = format!("{:x}\r\n{part}\r\n", part.len());
        tcp.write_all(chunk.as_bytes()).await
    };
    match path {
        "/" => send(&page).await?,
        "/late" => {
            send("one ").await?;
            sleep(LATE).await;
            send("two ").await?;
        }
        // One part, and then no more.
        "/silent" => {
            send("one ").await?;
            sleep(Duration::from_secs(60)).await;
        }
        // A part now and then, for ever.
        _ => loop {
            send("tick ").await?;
            sleep(Duration::from_millis(500)).await;
        },
    }
    tcp.write_all(b"0\r\n\r\n").await
}

/// Opens a page that runs `script` once it has loaded, waits until it has
/// settled, and gives what it logged by then. `None` if there is no browser.
async fn settled(script: &str) -> Option<String> {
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
           const read = async (stream) => {{\
             const reader = stream.getReader();\
             for (;;) {{\
               const {{ done, value }} = await reader.read();\
               if (done) break;\
               log += typeof value === 'string' ? value : new TextDecoder().decode(value);\
             }}\
             log += 'end';\
           }};\
           onload = async () => {{ {script} }};\
         </script>"
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            tokio::spawn(answer(tcp, page.clone()));
        }
    });
    let browser = within(Browser::launch(&options)).await.unwrap();
    within(browser.add_preload_script(&format!(
        "(send) => {{\n{IDLE_PROBE}\n__spulIdle.startIdle(window, send, () => 1);\n}}"
    )))
    .await
    .unwrap();
    within(browser.navigate(&format!("http://{addr}/")))
        .await
        .unwrap();
    within(settle(&browser, SettleFrom::Load, CEILING))
        .await
        .unwrap();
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
    Some(log["result"]["value"].as_str().unwrap().to_owned())
}

#[tokio::test]
async fn an_answer_read_as_a_stream_is_waited_for_until_its_end() {
    for script in [
        "read((await fetch('/late')).body)",
        "read((await fetch('/late')).body.pipeThrough(new TextDecoderStream()))",
        "read((await fetch('/late')).body.tee()[1])",
        "const answer = await fetch('/late');\
         if (answer.body) answer.clone().text();\
         read(answer.body)",
        "for await (const part of (await fetch('/late')).body) {\
           log += new TextDecoder().decode(part);\
         }\
         log += 'end'",
        "(await fetch('/late')).body.pipeTo(new WritableStream({\
           write(part) { log += new TextDecoder().decode(part); },\
           close() { log += 'end'; },\
         }))",
    ] {
        let Some(log) = settled(script).await else {
            return;
        };
        assert_eq!(log, "one two end", "{script}");
    }
}

#[tokio::test]
async fn an_answer_that_never_ends_does_not_hold_the_page() {
    for path in ["/silent", "/ticks"] {
        let Some(log) = settled(&format!("read((await fetch('{path}')).body)")).await else {
            return;
        };
        assert!(!log.is_empty() && !log.contains("end"), "{path}: {log}");
    }
}
