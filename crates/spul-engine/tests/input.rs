//! Input that a test sends an app, through the wired engine and in a real
//! browser (Chrome, or Firefox with `SPUL_BROWSER=firefox`).
//!
//! These need that browser (see `LaunchOptions::try_from_env`). Without it
//! a test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as in CI.

use std::time::Duration;

use serde_json::{json, Value};
use spul_browser::browser::LaunchOptions;
use spul_build::driver::Driver;
use spul_daemon::{Daemon, Dispatch};
use spul_engine::Wired;
use spul_protocol::protocol::Method;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

/// Sends the photo as it is picked, and says what the server got.
const PAGE: &str = "<!doctype html><title>Photos</title>\
    <button onclick='photo.click()'>Add a photo</button><input type=file id=photo hidden>\
    <h1></h1>\
    <script>photo.onchange = async () => {\
      const body = new FormData();\
      body.append('photo', photo.files[0]);\
      const got = await fetch('/photos', { method: 'POST', body });\
      document.querySelector('h1').textContent = await got.text();\
    }</script>";

/// Serves the page, and answers what is posted with the name of the file in it
/// and whether all of it came.
async fn serve() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut buf = [0u8; 4096];
                let done = |request: &str| {
                    request.contains("\r\n\r\n")
                        && (!request.starts_with("POST") || request.ends_with("--\r\n"))
                };
                while !done(&String::from_utf8_lossy(&request)) {
                    match tcp.read(&mut buf).await {
                        Ok(n) if n > 0 => request.extend(&buf[..n]),
                        _ => return,
                    }
                }
                let request = String::from_utf8_lossy(&request);
                let answer = if request.starts_with("POST") {
                    let name = request.split("filename=\"").nth(1).unwrap_or("none\"");
                    let name = name.split('"').next().unwrap();
                    let whole = request.contains("an oak board");
                    format!("Got {name}, {}", if whole { "whole" } else { "in part" })
                } else {
                    PAGE.to_owned()
                };
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{answer}",
                    answer.len()
                );
                let _ = tcp.write_all(reply.as_bytes()).await;
            });
        }
    });
    port
}

#[tokio::test]
async fn a_file_of_the_repository_reaches_the_server() {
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
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("photos")).unwrap();
    std::fs::write(dir.path().join("photos/oak.txt"), "an oak board").unwrap();
    let engine = Wired::new(Driver::new(dir.path()), dir.path().join("timelines"))
        .unwrap()
        .with_browser(Some(options));
    let daemon = Daemon::new(engine);
    let call = |method: Method, params: Value| {
        let daemon = &daemon;
        async move {
            let answer = daemon.call(method, params.clone());
            let answer = tokio::time::timeout(Duration::from_secs(60), answer).await;
            let answer = answer.expect("timed out");
            answer.unwrap_or_else(|e| panic!("{} {params}: {e:?}", method.as_str()))
        }
    };
    let new = call(Method::SessionNew, json!({})).await;
    let (session, run) = (&new["session"], &new["run"]);
    let url = format!("http://127.0.0.1:{}/", serve().await);
    call(Method::AppOpen, json!({"session": session, "url": url})).await;
    let button = json!({"role": "button", "name": "Add a photo"});
    call(
        Method::ActPerform,
        json!({"session": session, "intent": "upload", "locator": button, "files": ["photos/oak.txt"]}),
    )
    .await;
    let tree = call(Method::TreeGet, json!({"session": session})).await;
    assert!(tree.to_string().contains("Got oak.txt, whole"), "{tree}");

    let events = call(Method::TimelineQuery, json!({"run": run})).await;
    let events = events["events"].as_array().unwrap();
    let upload = events.iter().find(|e| e["body"]["intent"] == "upload");
    let files = &upload.unwrap()["body"]["files"];
    assert_eq!(files[0]["path"], "photos/oak.txt");
    assert_eq!(files[0]["bytes"], 12);
    call(Method::SessionEnd, json!({"session": session})).await;
}
