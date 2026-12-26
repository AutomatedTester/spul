//! Tape drift on a real browser: `drift::replay` sends each taped request
//! to the real source through the browser `SPUL_BROWSER` names and
//! compares the shapes. Without that browser a test says so and passes,
//! unless `SPUL_REQUIRE_BROWSER` is set, as it is in CI.

use std::{collections::BTreeMap, future::Future, sync::Arc, time::Duration};

use spul_browser::browser::{Browser, LaunchOptions};
use spul_protocol::world::{HeaderValue, Tape, TapeEntry, TapeRequest, TapeResponse};
use spul_world::drift::{left_out, replay, Change};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::timeout,
};

async fn launch() -> Option<Arc<Browser>> {
    match LaunchOptions::try_from_env() {
        Ok(options) => Some(Arc::new(within(Browser::launch(&options)).await.unwrap())),
        Err(missing) => {
            assert!(
                std::env::var_os("SPUL_REQUIRE_BROWSER").is_none(),
                "SPUL_REQUIRE_BROWSER is set but {missing}"
            );
            eprintln!("skipped: {missing}");
            None
        }
    }
}

async fn within<T>(f: impl Future<Output = T>) -> T {
    timeout(Duration::from_secs(60), f)
        .await
        .expect("timed out")
}

/// Answers `GET /runs` with JSON, and `GET /json` with its content type
/// when it is asked in one; gives the origin. A request that a source may
/// act on ends the server, so what is asked next finds nobody.
async fn serve() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let (acted, mut acting) = tokio::sync::mpsc::unbounded_channel::<()>();
    tokio::spawn(async move {
        loop {
            let (mut socket, _) = tokio::select! {
                Ok(taken) = listener.accept() => taken,
                _ = acting.recv() => return,
            };
            let acted = acted.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let mut read = 0;
                let head_end = loop {
                    if let Some(i) = buf[..read].windows(4).position(|w| w == b"\r\n\r\n") {
                        break i + 4;
                    }
                    match socket.read(&mut buf[read..]).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => read += n,
                    }
                };
                let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                if !head.starts_with("GET ") && !head.starts_with("HEAD ") {
                    let _ = acted.send(());
                    return;
                }
                let path = head.split(' ').nth(1).unwrap_or("/");
                let content_type = head
                    .lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("content-type")
                            .then(|| v.trim().to_owned())
                    })
                    .unwrap_or_default();
                let body = match path {
                    "/runs" => r#"{"runs":[{"id":"r7","n":3}]}"#.to_owned(),
                    // Like a real API: it is asked for JSON, or gives a 415.
                    "/json" if content_type != "application/json" => {
                        let reply = "HTTP/1.1 415 Unsupported Media Type\r\n\
                                     content-length: 0\r\nconnection: close\r\n\r\n";
                        let _ = socket.write_all(reply.as_bytes()).await;
                        return;
                    }
                    "/json" => format!(r#"{{"got":{content_type:?}}}"#),
                    _ => r#"{"error":"nope"}"#.to_owned(),
                };
                let status = if path == "/gone" {
                    "404 Not Found"
                } else {
                    "200 OK"
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    origin
}

fn entry(method: &str, url: String, response: &str) -> TapeEntry {
    TapeEntry {
        request: TapeRequest {
            method: method.into(),
            url,
            headers: None,
            body: None,
            encoding: None,
        },
        response: TapeResponse {
            status: 200,
            headers: Some(BTreeMap::from([(
                "content-type".into(),
                HeaderValue::One("application/json".into()),
            )])),
            body: Some(response.into()),
            encoding: None,
        },
        provenance: None,
    }
}

#[tokio::test]
async fn a_tape_whose_source_still_answers_the_same_shape_has_no_drift() {
    let Some(browser) = launch().await else {
        return;
    };
    let origin = serve().await;
    let tape = Tape {
        version: 1,
        test: "t".into(),
        recorded_at: "2026-12-20T15:00:00Z".into(),
        entries: vec![
            entry("HEAD", format!("{origin}/runs"), ""),
            entry(
                "GET",
                format!("{origin}/runs"),
                r#"{"runs":[{"id":"r1","n":1}]}"#,
            ),
        ],
    };
    let drifted = within(replay(browser.clone(), browser.context(), &tape))
        .await
        .unwrap();
    assert_eq!(drifted, vec![]);
}

#[tokio::test]
async fn a_request_its_source_may_act_on_is_left_out_and_named() {
    let Some(browser) = launch().await else {
        return;
    };
    let origin = serve().await;
    let app = "{app}/cart".to_owned();
    let tape = Tape {
        version: 1,
        test: "t".into(),
        recorded_at: "2026-12-20T15:00:00Z".into(),
        entries: vec![
            entry("POST", format!("{origin}/email"), "{}"),
            entry("DELETE", format!("{origin}/runs"), "{}"),
            entry("POST", app, "{}"),
            entry("get", format!("{origin}/runs"), r#"{"runs":[]}"#),
        ],
    };
    let drifted = within(replay(browser.clone(), browser.context(), &tape))
        .await
        .unwrap();
    assert_eq!(drifted, vec![]);
    let named: Vec<_> = left_out(&tape)
        .map(|(i, request)| (i, request.method.as_str()))
        .collect();
    assert_eq!(named, [(0, "POST"), (1, "DELETE")]);
}

#[tokio::test]
async fn a_changed_shape_or_a_dead_source_is_drift() {
    let Some(browser) = launch().await else {
        return;
    };
    let origin = serve().await;
    let dead = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", l.local_addr().unwrap())
    };
    let tape = Tape {
        version: 1,
        test: "t".into(),
        recorded_at: "2026-12-20T15:00:00Z".into(),
        entries: vec![
            entry(
                "GET",
                format!("{origin}/runs"),
                r#"{"runs":[{"id":1}],"total":1}"#,
            ),
            entry("GET", format!("{origin}/gone"), r#"{"error":"x"}"#),
            entry("GET", format!("{dead}/runs"), "{}"),
        ],
    };
    let drifted = within(replay(browser.clone(), browser.context(), &tape))
        .await
        .unwrap();
    let changes: Vec<_> = drifted
        .iter()
        .map(|d| (d.entry, d.changes.clone()))
        .collect();
    assert_eq!(changes.len(), 3, "{drifted:?}");
    assert_eq!(
        changes[0],
        (
            0,
            vec![
                Change::Type {
                    path: "$.runs[].id".into(),
                    taped: "number".into(),
                    live: "string".into()
                },
                Change::Added {
                    path: "$.runs[].n".into()
                },
                Change::Removed {
                    path: "$.total".into()
                },
            ]
        )
    );
    assert_eq!(
        changes[1],
        (
            1,
            vec![Change::Status {
                taped: 200,
                live: 404
            }]
        )
    );
    assert_eq!(changes[2].0, 2);
    // In the browser's words: a page is only told "Failed to fetch".
    let why = match changes[2].1.as_slice() {
        [Change::Unreachable(why)] => why,
        other => panic!("{other:?}"),
    };
    assert!(why.contains("CONNECTION_REFUSED"), "{why}");
}

#[tokio::test]
async fn taped_request_headers_and_url_forms_are_replayed() {
    let Some(browser) = launch().await else {
        return;
    };
    let origin = serve().await;
    let mut json = entry("GET", format!("{origin}/json"), r#"{"got":"x"}"#);
    json.request.headers = Some(BTreeMap::from([(
        "content-type".into(),
        HeaderValue::One("application/json".into()),
    )]));
    // As a person might write it: the browser's form has no explicit
    // default port and a lower-case host.
    let port = origin.rsplit(':').next().unwrap().to_owned();
    let odd = entry(
        "GET",
        format!("HTTP://LOCALHOST:{port}/runs#top"),
        r#"{"runs":[]}"#,
    );
    let tape = Tape {
        version: 1,
        test: "t".into(),
        recorded_at: "2026-12-20T15:00:00Z".into(),
        entries: vec![json, odd],
    };
    let drifted = within(replay(browser.clone(), browser.context(), &tape))
        .await
        .unwrap();
    assert_eq!(drifted, vec![]);
}
