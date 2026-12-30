//! The gated network on a real browser, over BiDi `network.addIntercept`.
//!
//! These tests drive the browser `SPUL_BROWSER` names (Chrome by default:
//! chromedriver and a Chrome of the same major version, or Firefox; see
//! `LaunchOptions::try_from_env`). Without it a test says so and passes,
//! unless `SPUL_REQUIRE_BROWSER` is set, as it is in CI.

use std::{collections::BTreeMap, future::Future, sync::Arc, time::Duration};

use serde_json::{json, Value};
use spul_browser::{
    browser::{Browser, BrowserKind, LaunchOptions},
    BrowserSession,
};
use spul_protocol::{
    protocol::{SnapshotOrigin, SnapshotState},
    timeline::AnsweredBy,
    world::{
        BodyEncoding, Fixture, FixtureResponse, HeaderValue, NetworkMode, RequestMatch, Tape,
        TapeEntry, TapeRequest, TapeResponse, World,
    },
};
use spul_world::{
    gate::Mode,
    network::{Handled, Interceptor, Options, Verdict},
};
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

/// Runs `fetch(url)` in the page and gives `{status, body}`, or
/// `{error}` when the fetch rejects.
async fn fetch(browser: &Browser, url: &str) -> Value {
    let expression = format!(
        "fetch({url:?}).then(async r => JSON.stringify({{status: r.status, body: await r.text()}}), \
         e => JSON.stringify({{error: String(e)}}))"
    );
    let result = within(browser.bidi().command(
        "script.evaluate",
        json!({
            "expression": expression,
            "target": {"context": browser.context()},
            "awaitPromise": true,
        }),
    ))
    .await
    .unwrap();
    let text = result["result"]["value"].as_str().unwrap();
    serde_json::from_str(text).unwrap()
}

/// Known difference: Chrome (seen on 159, under load) can follow a
/// redirect without ever reporting its next hop: no
/// `network.beforeRequestSent`, no `network.responseCompleted`. The hop
/// reached the network without the gate, so it is not on the tape, and the
/// gate must say so with a tool error naming it, never pass quietly.
/// Gives whether that happened to `hop`, a request's method and URL.
fn chrome_skipped_hop(browser: &Browser, tool_errors: &[String], hop: &str) -> bool {
    if tool_errors.is_empty() {
        return false;
    }
    assert_eq!(browser.kind(), BrowserKind::Chrome, "{tool_errors:?}");
    assert_eq!(
        tool_errors,
        [format!(
            "{hop} reached the network without passing the gate (a browser gap)"
        )]
    );
    eprintln!("known difference: Chrome followed a redirect to {hop} without reporting it");
    true
}

/// Waits until the page and everything it names has loaded.
async fn loaded(browser: &Browser) {
    within(browser.bidi().command(
        "script.evaluate",
        json!({
            "expression": "new Promise(done => document.readyState === 'complete' \
                           ? done() : addEventListener('load', () => done()))",
            "target": {"context": browser.context()},
            "awaitPromise": true,
        }),
    ))
    .await
    .unwrap();
}

/// The page's body text.
async fn page_text(browser: &Browser) -> String {
    let result = within(browser.bidi().command(
        "script.evaluate",
        json!({
            "expression": "document.body.textContent",
            "target": {"context": browser.context()},
            "awaitPromise": false,
        }),
    ))
    .await
    .unwrap();
    result["result"]["value"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

/// What the app asked for: everything but the browser's own favicon
/// request, which Firefox makes and Chrome headless does not.
fn app(handled: &[Handled]) -> Vec<&Handled> {
    handled
        .iter()
        .filter(|h| h.verdict != Verdict::BrowserFavicon)
        .collect()
}

fn fixture(url: &str, response: FixtureResponse) -> Fixture {
    Fixture {
        matches: RequestMatch {
            method: None,
            url: url.into(),
        },
        response,
    }
}

fn html(body: &str) -> FixtureResponse {
    FixtureResponse {
        headers: Some(BTreeMap::from([(
            "content-type".into(),
            "text/html".into(),
        )])),
        body: Some(body.into()),
        ..Default::default()
    }
}

fn options(world: World, mode: Mode, tape: Option<Tape>) -> Options {
    Options {
        world,
        mode,
        tape,
        tape_path: Some("e2e/tapes/suite/a/t.json".into()),
        root: std::env::temp_dir(),
        contexts: None,
    }
}

/// Serves `/` as a page and `/api` as `{"from":"server"}` (with CORS open),
/// counting requests; gives the origin and the count.
async fn serve() -> (String, Arc<std::sync::atomic::AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = hits.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let counter = counter.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let mut read = 0;
                while !buf[..read].windows(4).any(|w| w == b"\r\n\r\n") {
                    match socket.read(&mut buf[read..]).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => read += n,
                    }
                }
                let head = String::from_utf8_lossy(&buf[..read]);
                let path = head.split(' ').nth(1).unwrap_or("/").to_owned();
                // Counted once a request arrives: browsers open spare connections.
                // Named in the output a failing test shows, for when a count is off.
                eprintln!("served {path}");
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if path == "/redirect" {
                    let reply = "HTTP/1.1 302 Found\r\nlocation: /api\r\n\
                                 access-control-allow-origin: *\r\ncontent-length: 0\r\n\
                                 connection: close\r\n\r\n";
                    let _ = socket.write_all(reply.as_bytes()).await;
                    let _ = socket.shutdown().await;
                    return;
                }
                if path == "/redirect307" {
                    let reply = "HTTP/1.1 307 Temporary Redirect\r\nlocation: /api\r\n\
                                 access-control-allow-origin: *\r\ncontent-length: 0\r\n\
                                 connection: close\r\n\r\n";
                    let _ = socket.write_all(reply.as_bytes()).await;
                    let _ = socket.shutdown().await;
                    return;
                }
                if path == "/slow" {
                    // The headers now, the body a moment later.
                    let body = "late";
                    let head = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\n\
                         access-control-allow-origin: *\r\ncontent-length: {}\r\n\
                         connection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(head.as_bytes()).await;
                    let _ = socket.flush().await;
                    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                    let _ = socket.write_all(body.as_bytes()).await;
                    let _ = socket.shutdown().await;
                    return;
                }
                if path == "/missing" {
                    // Chunked and kept alive, as Node's http server sends it.
                    let reply = "HTTP/1.1 404 Not Found\r\ncache-control: no-store\r\n\
                                 access-control-allow-origin: *\r\n\
                                 connection: keep-alive\r\ntransfer-encoding: chunked\r\n\r\n\
                                 a\r\nnot found\n\r\n0\r\n\r\n";
                    let _ = socket.write_all(reply.as_bytes()).await;
                    let _ = socket.flush().await;
                    let _ = socket.read(&mut buf).await;
                    return;
                }
                if path == "/gzip" {
                    // "zipped text", gzipped.
                    let gz: &[u8] = &[
                        0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0xff, 0xab, 0xca,
                        0x2c, 0x28, 0x48, 0x4d, 0x51, 0x28, 0x49, 0xad, 0x28, 0x01, 0x00, 0xb5,
                        0xbf, 0xee, 0x97, 0x0b, 0x00, 0x00, 0x00,
                    ];
                    let head = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ncontent-encoding: gzip\r\n\
                         access-control-allow-origin: *\r\ncontent-length: {}\r\n\
                         connection: close\r\n\r\n",
                        gz.len()
                    );
                    let _ = socket.write_all(head.as_bytes()).await;
                    let _ = socket.write_all(gz).await;
                    let _ = socket.shutdown().await;
                    return;
                }
                let (kind, body) = if path == "/api" {
                    ("application/json", r#"{"from":"server"}"#.to_owned())
                } else {
                    ("text/html", "<p>served</p>".to_owned())
                };
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\naccess-control-allow-origin: *\r\n\
                     set-cookie: a=1\r\nset-cookie: b=2\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    (origin, hits)
}

#[tokio::test]
async fn fixtures_answer_pages_and_fetches() {
    let Some(browser) = launch().await else {
        return;
    };
    let world = World {
        fixtures: Some(BTreeMap::from([
            (
                "page".into(),
                fixture("http://app.test/", html("<p>fixture page</p>")),
            ),
            (
                "runs".into(),
                fixture(
                    "http://app.test/api/*",
                    FixtureResponse {
                        status: Some(201),
                        json: Some(json!({"runs": []})),
                        ..Default::default()
                    },
                ),
            ),
        ])),
        ..Default::default()
    };
    let gate = within(Interceptor::start(
        browser.clone(),
        options(world, Mode::Replay, None),
    ))
    .await
    .unwrap();
    within(browser.navigate("http://app.test/")).await.unwrap();
    assert_eq!(page_text(&browser).await, "fixture page");
    let got = fetch(&browser, "http://app.test/api/runs").await;
    assert_eq!(got, json!({"status": 201, "body": "{\"runs\":[]}"}));

    let report = within(gate.stop()).await;
    let answers: Vec<_> = app(&report.handled)
        .into_iter()
        .map(|h| (h.url.as_str(), h.verdict.clone()))
        .collect();
    assert_eq!(
        answers,
        vec![
            (
                "http://app.test/",
                Verdict::Answered(Some(AnsweredBy::Fixture {
                    name: "page".into()
                }))
            ),
            (
                "http://app.test/api/runs",
                Verdict::Answered(Some(AnsweredBy::Fixture {
                    name: "runs".into()
                }))
            ),
        ]
    );
}

#[tokio::test]
async fn fixtures_added_while_gating_answer_from_then_on() {
    let Some(browser) = launch().await else {
        return;
    };
    let world = World {
        fixtures: Some(BTreeMap::from([(
            "page".into(),
            fixture("http://app.test/", html("<p>page</p>")),
        )])),
        ..Default::default()
    };
    let gate = within(Interceptor::start(
        browser.clone(),
        options(world, Mode::Replay, None),
    ))
    .await
    .unwrap();
    within(browser.navigate("http://app.test/")).await.unwrap();
    let before = fetch(&browser, "http://app.test/late.js").await;
    assert!(before.get("error").is_some(), "{before}");

    let late = |body: &str| {
        fixture(
            "*/late.js",
            FixtureResponse {
                body: Some(body.into()),
                ..Default::default()
            },
        )
    };
    gate.add_fixtures([("late".to_owned(), late("first"))]);
    let got = fetch(&browser, "http://app.test/late.js").await;
    assert_eq!(got, json!({"status": 200, "body": "first"}));
    // A fixture of the same name replaces the one before it.
    gate.add_fixtures([("late".to_owned(), late("second"))]);
    let got = fetch(&browser, "http://app.test/late.js").await;
    assert_eq!(got, json!({"status": 200, "body": "second"}));

    let report = within(gate.stop()).await;
    let verdicts: Vec<_> = app(&report.handled)
        .into_iter()
        .filter(|h| h.url.ends_with("late.js"))
        .map(|h| h.verdict.clone())
        .collect();
    let late = Verdict::Answered(Some(AnsweredBy::Fixture {
        name: "late".into(),
    }));
    assert_eq!(verdicts, [Verdict::Refused, late.clone(), late]);
}

#[tokio::test]
async fn an_undeclared_request_is_refused_by_name() {
    let Some(browser) = launch().await else {
        return;
    };
    let world = World {
        fixtures: Some(BTreeMap::from([(
            "page".into(),
            fixture("http://app.test/", html("<p>page</p>")),
        )])),
        ..Default::default()
    };
    let gate = within(Interceptor::start(
        browser.clone(),
        options(world, Mode::Replay, None),
    ))
    .await
    .unwrap();
    within(browser.navigate("http://app.test/")).await.unwrap();
    let got = fetch(&browser, "http://app.test/undeclared?x=1").await;
    assert!(got.get("error").is_some(), "{got}");
    assert_eq!(
        gate.refused(),
        vec![(
            "GET".to_owned(),
            "http://app.test/undeclared?x=1".to_owned()
        )]
    );
    // A recorder looks each request's verdict up by id and redirect count,
    // and it is there once the browser has sent the request's last event.
    let verdicts = gate.verdicts();
    for h in gate.handled() {
        assert_eq!(verdicts.of(&h.request, h.redirect_count), Some(h));
    }
    assert_eq!(verdicts.of("no such request", 0), None);
    let report = within(gate.stop()).await;
    assert_eq!(report.handled.last().unwrap().verdict, Verdict::Refused);
    let last = report.handled.last().unwrap();
    assert_eq!(
        verdicts.of(&last.request, last.redirect_count).as_ref(),
        Some(last),
        "verdicts outlive stop"
    );
    assert!(report
        .handled
        .iter()
        .all(|h| h.verdict != Verdict::Refused || h.url.ends_with("x=1")));
}

#[tokio::test]
async fn pass_through_hosts_reach_the_real_network() {
    let Some(browser) = launch().await else {
        return;
    };
    let (origin, hits) = serve().await;
    let world = World {
        pass_through: Some(vec!["127.0.0.1:*".into()]),
        ..Default::default()
    };
    let gate = within(Interceptor::start(
        browser.clone(),
        options(world, Mode::Replay, None),
    ))
    .await
    .unwrap();
    within(browser.navigate(&format!("{origin}/")))
        .await
        .unwrap();
    assert_eq!(page_text(&browser).await, "served");
    let got = fetch(&browser, &format!("{origin}/api")).await;
    assert_eq!(got, json!({"status": 200, "body": "{\"from\":\"server\"}"}));
    assert!(hits.load(std::sync::atomic::Ordering::SeqCst) >= 2);
    let report = within(gate.stop()).await;
    assert!(app(&report.handled).iter().all(|h| h.verdict
        == Verdict::Answered(Some(AnsweredBy::PassThrough {
            host: "127.0.0.1:*".into()
        }))));
    assert!(report.recorded.is_empty());
}

fn entry(url: &str, kind: &str, body: &str) -> TapeEntry {
    TapeEntry {
        request: TapeRequest {
            method: "GET".into(),
            url: url.into(),
            headers: None,
            body: None,
            encoding: None,
        },
        response: TapeResponse {
            status: 200,
            headers: Some(BTreeMap::from([(
                "content-type".into(),
                HeaderValue::One(kind.into()),
            )])),
            body: Some(body.into()),
            encoding: None,
        },
        provenance: None,
    }
}

#[tokio::test]
async fn a_tape_answers_in_replay() {
    let Some(browser) = launch().await else {
        return;
    };
    let tape = Tape {
        version: 1,
        test: "t".into(),
        recorded_at: "2026-12-20T15:00:00Z".into(),
        entries: vec![
            entry("http://app.test/", "text/html", "<p>taped</p>"),
            entry("http://app.test/api", "application/json", "[1]"),
        ],
    };
    let gate = within(Interceptor::start(
        browser.clone(),
        options(World::default(), Mode::Replay, Some(tape)),
    ))
    .await
    .unwrap();
    within(browser.navigate("http://app.test/")).await.unwrap();
    assert_eq!(page_text(&browser).await, "taped");
    assert_eq!(
        fetch(&browser, "http://app.test/api").await,
        json!({"status": 200, "body": "[1]"})
    );
    // Each entry answers once.
    assert!(fetch(&browser, "http://app.test/api")
        .await
        .get("error")
        .is_some());
    let report = within(gate.stop()).await;
    let verdicts: Vec<_> = app(&report.handled)
        .into_iter()
        .map(|h| h.verdict.clone())
        .collect();
    let tape_entry = |entry| {
        Verdict::Answered(Some(AnsweredBy::Tape {
            tape: "e2e/tapes/suite/a/t.json".into(),
            entry,
        }))
    };
    assert_eq!(
        verdicts,
        vec![tape_entry(0), tape_entry(1), Verdict::Refused]
    );
}

/// Snapshot restore answers its own pages with its own intercept while the
/// gate is on: the gate leaves them alone and never refuses them.
#[tokio::test]
async fn the_gate_leaves_snapshot_restore_pages_to_restore() {
    let Some(browser) = launch().await else {
        return;
    };
    let gate = within(Interceptor::start(
        browser.clone(),
        options(World::default(), Mode::Replay, None),
    ))
    .await
    .unwrap();
    let state = SnapshotState {
        cookies: Vec::new(),
        origins: vec![SnapshotOrigin {
            origin: "http://restored.test:8123".into(),
            local_storage: BTreeMap::from([("runs".into(), "2".into())]),
            session_storage: BTreeMap::new(),
            indexed_db: Vec::new(),
        }],
    };
    within(spul_world::snapshot::restore(
        browser.bidi(),
        "default",
        browser.context(),
        &state,
    ))
    .await
    .unwrap();
    // Without restore, the app's own request for that path is gated.
    let page = format!(
        "fetch('http://restored.test:8123{}?q').then(r => 'answered', e => 'refused')",
        spul_world::snapshot::RESTORE_PATH
    );
    let fetched = within(browser.bidi().command(
        "script.evaluate",
        json!({
            "expression": page,
            "target": {"context": browser.context()},
            "awaitPromise": true,
        }),
    ))
    .await
    .unwrap();
    assert_eq!(fetched["result"]["value"], "refused", "{fetched}");
    let report = within(gate.stop()).await;
    assert!(report.tool_errors.is_empty(), "{:?}", report.tool_errors);
    let verdicts: Vec<_> = report
        .handled
        .iter()
        .filter(|h| h.url.contains(spul_world::snapshot::RESTORE_PATH))
        .map(|h| (h.url.clone(), h.verdict.clone()))
        .collect();
    assert_eq!(
        verdicts,
        vec![(
            format!(
                "http://restored.test:8123{}?q",
                spul_world::snapshot::RESTORE_PATH
            ),
            Verdict::Refused
        )]
    );
}

/// The app is served on a port chosen per run: its origin is taped as
/// `{app}`, and the tape replays on another origin with no server at all.
#[tokio::test]
async fn a_tape_replays_the_app_on_any_origin() {
    let Some(browser) = launch().await else {
        return;
    };
    let (origin, _) = serve().await;
    let gate = within(Interceptor::start(
        browser.clone(),
        options(World::default(), Mode::Record, None),
    ))
    .await
    .unwrap();
    gate.set_app_origin(&format!("{origin}/"));
    within(browser.navigate(&format!("{origin}/")))
        .await
        .unwrap();
    assert_eq!(
        fetch(&browser, &format!("{origin}/api")).await,
        json!({"status": 200, "body": "{\"from\":\"server\"}"})
    );
    let report = within(gate.stop()).await;
    assert!(report.tool_errors.is_empty(), "{:?}", report.tool_errors);
    let urls: Vec<_> = report
        .recorded
        .iter()
        .map(|e| e.request.url.clone())
        .collect();
    assert_eq!(urls, vec!["{app}/", "{app}/api"]);

    let tape = Tape {
        version: 1,
        test: "t".into(),
        recorded_at: "2026-12-20T15:00:00Z".into(),
        entries: report.recorded,
    };
    // A host nothing serves: only the tape can answer.
    let elsewhere = "http://replayed.test:8123";
    let gate = within(Interceptor::start(
        browser.clone(),
        options(World::default(), Mode::Replay, Some(tape)),
    ))
    .await
    .unwrap();
    gate.set_app_origin(&format!("{elsewhere}/"));
    within(browser.navigate(&format!("{elsewhere}/")))
        .await
        .unwrap();
    assert_eq!(page_text(&browser).await, "served");
    assert_eq!(
        fetch(&browser, &format!("{elsewhere}/api")).await,
        json!({"status": 200, "body": "{\"from\":\"server\"}"})
    );
    let report = within(gate.stop()).await;
    assert!(report.tool_errors.is_empty(), "{:?}", report.tool_errors);
    assert!(
        report
            .handled
            .iter()
            // Firefox also asks for the favicon itself.
            .filter(|h| h.verdict != Verdict::BrowserFavicon)
            .all(|h| matches!(h.verdict, Verdict::Answered(Some(AnsweredBy::Tape { .. })))),
        "{:?}",
        report.handled
    );
}

#[tokio::test]
async fn record_mode_writes_a_tape_that_replays_without_the_server() {
    let Some(browser) = launch().await else {
        return;
    };
    let (origin, hits) = serve().await;
    let gate = within(Interceptor::start(
        browser.clone(),
        options(World::default(), Mode::Record, None),
    ))
    .await
    .unwrap();
    within(browser.navigate(&format!("{origin}/")))
        .await
        .unwrap();
    assert_eq!(
        fetch(&browser, &format!("{origin}/api")).await,
        json!({"status": 200, "body": "{\"from\":\"server\"}"})
    );
    let report = within(gate.stop()).await;
    assert!(report.incomplete.is_empty(), "{:?}", report.incomplete);
    let urls: Vec<_> = report
        .recorded
        .iter()
        .map(|e| e.request.url.clone())
        .collect();
    assert_eq!(urls, vec![format!("{origin}/"), format!("{origin}/api")]);
    let api = &report.recorded[1].response;
    assert_eq!(api.status, 200);
    assert_eq!(api.body.as_deref(), Some("{\"from\":\"server\"}"));
    let headers = api.headers.as_ref().unwrap();
    assert_eq!(
        headers["content-type"],
        HeaderValue::One("application/json".into())
    );
    assert_eq!(
        headers["set-cookie"],
        HeaderValue::Many(vec!["a=1".into(), "b=2".into()])
    );

    // The tape answers on its own: the server sees no more requests.
    let tape = Tape {
        version: 1,
        test: "t".into(),
        recorded_at: "2026-12-20T15:00:00Z".into(),
        entries: report.recorded,
    };
    let served = hits.load(std::sync::atomic::Ordering::SeqCst);
    let gate = within(Interceptor::start(
        browser.clone(),
        options(World::default(), Mode::Replay, Some(tape)),
    ))
    .await
    .unwrap();
    within(browser.navigate(&format!("{origin}/")))
        .await
        .unwrap();
    assert_eq!(page_text(&browser).await, "served");
    assert_eq!(
        fetch(&browser, &format!("{origin}/api")).await,
        json!({"status": 200, "body": "{\"from\":\"server\"}"})
    );
    let report = within(gate.stop()).await;
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), served);
    assert!(app(&report.handled)
        .iter()
        .all(|h| matches!(h.verdict, Verdict::Answered(Some(AnsweredBy::Tape { .. })))));
}

#[tokio::test]
async fn an_open_world_intercepts_nothing() {
    let Some(browser) = launch().await else {
        return;
    };
    let (origin, _) = serve().await;
    let world = World {
        network: Some(NetworkMode::Open),
        ..Default::default()
    };
    let gate = within(Interceptor::start(
        browser.clone(),
        options(world, Mode::Replay, None),
    ))
    .await
    .unwrap();
    within(browser.navigate(&format!("{origin}/")))
        .await
        .unwrap();
    assert_eq!(page_text(&browser).await, "served");
    // Nothing decides a request here, so no error waits for a verdict.
    assert!(!gate.verdicts().deciding("any", 0));
    let report = within(gate.stop()).await;
    assert!(report.handled.is_empty());
}

#[tokio::test]
async fn record_mode_tapes_request_bodies() {
    let Some(browser) = launch().await else {
        return;
    };
    let (origin, _) = serve().await;
    let gate = within(Interceptor::start(
        browser.clone(),
        options(World::default(), Mode::Record, None),
    ))
    .await
    .unwrap();
    within(browser.navigate(&format!("{origin}/")))
        .await
        .unwrap();
    // A JSON body, then bytes that are not UTF-8.
    let expression = format!(
        "(async () => {{\
           await (await fetch({json:?}, {{method: 'POST', \
             headers: {{'content-type': 'application/json'}}, \
             body: JSON.stringify({{name: 'run', n: 1}})}})).text();\
           await (await fetch({bytes:?}, {{method: 'PUT', \
             body: new Uint8Array([0, 159, 146, 150])}})).text();\
           await (await fetch({moved:?}, {{method: 'POST', body: 'again'}})).text();\
           return 'done';\
         }})()",
        json = format!("{origin}/api"),
        bytes = format!("{origin}/api?bytes"),
        moved = format!("{origin}/redirect307"),
    );
    let done = within(browser.bidi().command(
        "script.evaluate",
        json!({
            "expression": expression,
            "target": {"context": browser.context()},
            "awaitPromise": true,
        }),
    ))
    .await
    .unwrap();
    assert_eq!(done["result"]["value"], "done", "{done}");
    let report = within(gate.stop()).await;
    let skipped = chrome_skipped_hop(&browser, &report.tool_errors, &format!("POST {origin}/api"));
    let bodies: Vec<_> = report
        .recorded
        .iter()
        .filter(|e| e.request.method != "GET")
        .map(|e| {
            (
                e.request.method.clone(),
                e.request.body.clone(),
                e.request.encoding,
            )
        })
        .collect();
    let mut expected = vec![
        (
            "POST".to_owned(),
            Some(r#"{"name":"run","n":1}"#.to_owned()),
            None,
        ),
        (
            "PUT".to_owned(),
            Some("AJ+Slg==".to_owned()),
            Some(BodyEncoding::Base64),
        ),
        // A 307 resends the body, and both hops are taped with it.
        ("POST".to_owned(), Some("again".to_owned()), None),
        ("POST".to_owned(), Some("again".to_owned()), None),
    ];
    if skipped {
        expected.pop();
        // When Chrome reported the hop's response on the first request,
        // neither hop is taped.
        if bodies.len() < expected.len() {
            expected.pop();
        }
    }
    assert_eq!(bodies, expected);
}

/// Posts a form into a frame, its fields encoded as `encoding` says: a request
/// of the page's own, whose body no script sees. Done once the frame has
/// loaded the answer.
fn post_form(action: &str, encoding: &str, fields: &str) -> String {
    format!(
        "(async () => {{\
           const frame = document.createElement('iframe'); frame.name = 'f';\
           const form = document.createElement('form');\
           Object.assign(form, {{action: {action:?}, method: 'post', target: 'f', \
             enctype: {encoding:?}, acceptCharset: 'utf-8', innerHTML: {fields:?}}});\
           document.body.append(frame, form);\
           const file = form.querySelector('[type=file]');\
           if (file) {{\
             const data = new DataTransfer();\
             data.items.add(new File([new Uint8Array([0, 255])], 'b.bin'));\
             file.files = data.files;\
           }}\
           const loaded = new Promise(done => frame.onload = done);\
           form.submit(); await loaded; frame.remove(); form.remove();\
           return 'done';\
         }})()"
    )
}

/// However a form encodes its fields, a tape keeps them, also when a redirect
/// answers it. In replay the body is read again, before the answer.
#[tokio::test]
async fn the_bodies_of_forms_are_taped_and_compared() {
    let Some(browser) = launch().await else {
        return;
    };
    let (origin, _) = serve().await;
    let url_encoded = "application/x-www-form-urlencoded";
    let field = "<input name=q value='caf\u{e9} b'>";
    let forms = [
        ("fields", url_encoded, field),
        ("text", "text/plain", field),
        ("empty", url_encoded, ""),
        ("redirect", url_encoded, field),
    ];
    let mut tape = None;
    for mode in [Mode::Record, Mode::Replay] {
        let gate = Interceptor::start(browser.clone(), options(World::default(), mode, tape));
        let gate = within(gate).await.unwrap();
        within(browser.navigate(&format!("{origin}/")))
            .await
            .unwrap();
        for (path, encoding, fields) in forms {
            let script = post_form(&format!("{origin}/{path}"), encoding, fields);
            assert_eq!(eval(&browser, &script).await["value"], "done", "{path}");
        }
        let report = within(gate.stop()).await;
        assert!(report.tool_errors.is_empty(), "{:?}", report.tool_errors);
        let posts: Vec<_> = report
            .handled
            .iter()
            .filter(|h| h.method == "POST")
            .map(|h| (&h.differs, h.unread))
            .collect();
        assert_eq!(posts, vec![(&None, false); 4]);
        if mode == Mode::Replay {
            break;
        }
        let bodies: Vec<_> = report
            .recorded
            .iter()
            .filter(|e| e.request.method == "POST")
            .map(|e| e.request.body.as_deref().unwrap_or_default())
            .collect();
        let encoded = "q=caf%C3%A9+b";
        assert_eq!(bodies, [encoded, "q=caf\u{e9} b\r\n", "", encoded]);
        tape = Some(Tape {
            version: 1,
            test: "t".into(),
            recorded_at: "2026-12-25T15:00:00Z".into(),
            entries: report.recorded,
        });
    }
}

/// Chrome leaves the file out of a form's body. The run says so, and does not
/// pass that off as what the page sent.
#[tokio::test]
async fn a_form_with_a_file_is_taped_whole_or_not_at_all() {
    let Some(browser) = launch().await else {
        return;
    };
    let (origin, _) = serve().await;
    let gate = Interceptor::start(
        browser.clone(),
        options(World::default(), Mode::Record, None),
    );
    let gate = within(gate).await.unwrap();
    within(browser.navigate(&format!("{origin}/")))
        .await
        .unwrap();
    let fields = "<input name=q value=a><input type=file name=f>";
    let script = post_form(&format!("{origin}/file"), "multipart/form-data", fields);
    assert_eq!(eval(&browser, &script).await["value"], "done");
    let report = within(gate.stop()).await;
    let told = report.tool_errors.iter().any(|e| e.contains("/file: "));
    // The file's bytes are no text, so with them the body is not either.
    let whole = report
        .recorded
        .iter()
        .any(|e| e.request.encoding == Some(BodyEncoding::Base64));
    assert!(told != whole, "{report:?}");
}

/// The browser can tell the page a response is done before it reports the
/// response completed; a response still arriving when the gate stops is
/// taped, not lost.
#[tokio::test]
async fn record_mode_tapes_a_response_that_completes_while_stopping() {
    let Some(browser) = launch().await else {
        return;
    };
    let (origin, _) = serve().await;
    let gate = within(Interceptor::start(
        browser.clone(),
        options(World::default(), Mode::Record, None),
    ))
    .await
    .unwrap();
    within(browser.navigate(&format!("{origin}/")))
        .await
        .unwrap();
    // Resolves on the response's headers; its body is still on the way.
    let started = within(browser.bidi().command(
        "script.evaluate",
        json!({
            "expression": format!("fetch({:?}).then(r => r.status)", format!("{origin}/slow")),
            "target": {"context": browser.context()},
            "awaitPromise": true,
        }),
    ))
    .await
    .unwrap();
    assert_eq!(started["result"]["value"], 200, "{started}");
    let report = within(gate.stop()).await;
    assert!(report.tool_errors.is_empty(), "{:?}", report.tool_errors);
    assert!(report.incomplete.is_empty(), "{:?}", report.incomplete);
    let slow: Vec<_> = report
        .recorded
        .iter()
        .filter(|e| e.request.url.ends_with("/slow"))
        .map(|e| e.response.body.clone())
        .collect();
    assert_eq!(slow, vec![Some("late".to_owned())]);
}

/// A redirect the page does not follow has no next hop to report.
#[tokio::test]
async fn a_redirect_the_page_does_not_follow_is_no_tool_error() {
    let Some(browser) = launch().await else {
        return;
    };
    let (origin, _) = serve().await;
    let gate = within(Interceptor::start(
        browser.clone(),
        options(World::default(), Mode::Record, None),
    ))
    .await
    .unwrap();
    within(browser.navigate(&format!("{origin}/")))
        .await
        .unwrap();
    let manual = within(browser.bidi().command(
        "script.evaluate",
        json!({
            "expression": format!("fetch({:?}, {{redirect: 'manual'}}).then(r => r.type)", format!("{origin}/redirect")),
            "target": {"context": browser.context()},
            "awaitPromise": true,
        }),
    ))
    .await
    .unwrap();
    assert_eq!(manual["result"]["value"], "opaqueredirect", "{manual}");
    let report = within(gate.stop()).await;
    assert!(report.tool_errors.is_empty(), "{:?}", report.tool_errors);
}

/// A page may look at a response's status and never read its body (a
/// missing optional file, say); the browser then never reports the response
/// complete. It is taped from its status and headers, not lost.
#[tokio::test]
async fn record_mode_tapes_a_response_whose_body_the_page_never_reads() {
    let Some(browser) = launch().await else {
        return;
    };
    let (origin, _) = serve().await;
    let gate = within(Interceptor::start(
        browser.clone(),
        options(World::default(), Mode::Record, None),
    ))
    .await
    .unwrap();
    within(browser.navigate(&format!("{origin}/")))
        .await
        .unwrap();
    let status = within(browser.bidi().command(
        "script.evaluate",
        json!({
            "expression": format!("fetch({:?}).then(r => r.status)", format!("{origin}/missing")),
            "target": {"context": browser.context()},
            "awaitPromise": true,
        }),
    ))
    .await
    .unwrap();
    assert_eq!(status["result"]["value"], 404, "{status}");
    let report = within(gate.stop()).await;
    assert!(report.tool_errors.is_empty(), "{:?}", report.tool_errors);
    assert!(report.incomplete.is_empty(), "{:?}", report.incomplete);
    let missing: Vec<_> = report
        .recorded
        .iter()
        .filter(|e| e.request.url.ends_with("/missing"))
        .map(|e| {
            let headers = e.response.headers.clone().unwrap_or_default();
            (e.response.status, headers.contains_key("cache-control"))
        })
        .collect();
    // Its body, never read, is either taped whole or left out.
    assert_eq!(missing, vec![(404, true)]);
}

#[tokio::test]
async fn record_mode_tapes_redirects_and_compressed_bodies() {
    let Some(browser) = launch().await else {
        return;
    };
    let (origin, hits) = serve().await;
    let gate = within(Interceptor::start(
        browser.clone(),
        options(World::default(), Mode::Record, None),
    ))
    .await
    .unwrap();
    within(browser.navigate(&format!("{origin}/")))
        .await
        .unwrap();
    assert_eq!(
        fetch(&browser, &format!("{origin}/redirect")).await,
        json!({"status": 200, "body": "{\"from\":\"server\"}"})
    );
    assert_eq!(
        fetch(&browser, &format!("{origin}/gzip")).await,
        json!({"status": 200, "body": "zipped text"})
    );
    let report = within(gate.stop()).await;
    let skipped = chrome_skipped_hop(&browser, &report.tool_errors, &format!("GET {origin}/api"));
    assert!(report.incomplete.is_empty(), "{:?}", report.incomplete);
    let statuses: Vec<_> = report
        .recorded
        .iter()
        .map(|e| (e.request.url.clone(), e.response.status))
        .collect();
    let mut expected = vec![
        (format!("{origin}/"), 200),
        (format!("{origin}/redirect"), 302),
        (format!("{origin}/api"), 200),
        (format!("{origin}/gzip"), 200),
    ];
    if skipped {
        // Nothing to replay: the tape lacks the hop. When Chrome reported
        // the hop's response on the first request, it lacks the 302 too.
        expected.remove(2);
        if statuses.len() < expected.len() {
            expected.remove(1);
        }
        assert_eq!(statuses, expected);
        return;
    }
    assert_eq!(statuses, expected);

    let tape = Tape {
        version: 1,
        test: "t".into(),
        recorded_at: "2026-12-20T15:00:00Z".into(),
        entries: report.recorded,
    };
    let served = hits.load(std::sync::atomic::Ordering::SeqCst);
    let gate = within(Interceptor::start(
        browser.clone(),
        options(World::default(), Mode::Replay, Some(tape)),
    ))
    .await
    .unwrap();
    within(browser.navigate(&format!("{origin}/")))
        .await
        .unwrap();
    assert_eq!(
        fetch(&browser, &format!("{origin}/redirect")).await,
        json!({"status": 200, "body": "{\"from\":\"server\"}"})
    );
    assert_eq!(
        fetch(&browser, &format!("{origin}/gzip")).await,
        json!({"status": 200, "body": "zipped text"})
    );
    let report = within(gate.stop()).await;
    let hit = hits.load(std::sync::atomic::Ordering::SeqCst);
    let gap =
        format!("GET {origin}/api reached the network without passing the gate (a browser gap)");
    if browser.kind() == BrowserKind::Chrome && report.tool_errors == [gap] {
        // Known difference: now and then Chrome follows a redirect without
        // announcing or blocking the next hop, so it reaches the server.
        // Spul can't stop it, but reports it as a tool error.
        eprintln!("known difference: Chrome let a redirect hop past the intercept");
        assert_eq!(hit, served + 1);
        return;
    }
    assert!(report.tool_errors.is_empty(), "{:?}", report.tool_errors);
    assert_eq!(hit, served);
}

#[tokio::test]
async fn a_response_the_browser_rejects_fails_the_request_as_a_tool_error() {
    let Some(browser) = launch().await else {
        return;
    };
    let world = World {
        fixtures: Some(BTreeMap::from([
            (
                "page".into(),
                fixture("http://app.test/", html("<p>page</p>")),
            ),
            (
                "bad".into(),
                fixture(
                    "http://app.test/bad",
                    FixtureResponse {
                        headers: Some(BTreeMap::from([("bad header".into(), "x\ny".into())])),
                        body: Some("x".into()),
                        ..Default::default()
                    },
                ),
            ),
        ])),
        ..Default::default()
    };
    let gate = within(Interceptor::start(
        browser.clone(),
        options(world, Mode::Replay, None),
    ))
    .await
    .unwrap();
    within(browser.navigate("http://app.test/")).await.unwrap();
    // The request fails rather than hangs, and it is Spul's failure.
    assert!(fetch(&browser, "http://app.test/bad")
        .await
        .get("error")
        .is_some());
    let report = within(gate.stop()).await;
    assert_eq!(report.tool_errors.len(), 1, "{:?}", report.tool_errors);
    assert!(report.tool_errors[0].contains("http://app.test/bad"));
    assert!(gate_refused(&report).is_empty());
}

fn gate_refused(report: &spul_world::network::Report) -> Vec<&Handled> {
    report
        .handled
        .iter()
        .filter(|h| h.verdict == Verdict::Refused)
        .collect()
}

#[tokio::test]
async fn a_dropped_interceptor_stops_gating() {
    let Some(browser) = launch().await else {
        return;
    };
    let (origin, _) = serve().await;
    let gate = within(Interceptor::start(
        browser.clone(),
        options(World::default(), Mode::Replay, None),
    ))
    .await
    .unwrap();
    drop(gate);
    // With nothing gating, the real server answers.
    within(browser.navigate(&format!("{origin}/")))
        .await
        .unwrap();
    assert_eq!(page_text(&browser).await, "served");
}

#[tokio::test]
async fn an_image_the_page_has_already_is_not_asked_of_the_gate() {
    let Some(browser) = launch().await else {
        return;
    };
    let logo = FixtureResponse {
        headers: Some(BTreeMap::from([(
            "content-type".into(),
            "image/svg+xml".into(),
        )])),
        body: Some("<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'/>".into()),
        ..Default::default()
    };
    let world = World {
        fixtures: Some(BTreeMap::from([
            (
                "page".into(),
                fixture("http://app.test/", html("<img src=/logo.svg alt=logo>")),
            ),
            ("logo".into(), fixture("http://app.test/logo.svg", logo)),
        ])),
        ..Default::default()
    };
    let gate = within(Interceptor::start(
        browser.clone(),
        options(world, Mode::Replay, None),
    ))
    .await
    .unwrap();
    within(browser.navigate("http://app.test/")).await.unwrap();
    // Firefox reports the second as a request, which nothing holds.
    for n in 0..2 {
        let show = format!(
            "new Promise((done) => {{\
                   const i = document.images[{n}] ?? document.body.appendChild(new Image());\
                   i.onload = () => done('shown'); i.onerror = () => done('broken');\
                   if (!i.src) i.src = '/logo.svg'; else if (i.complete) done('shown');\
                 }})"
        );
        assert_eq!(eval(&browser, &show).await["value"], "shown");
    }
    let report = within(gate.stop()).await;
    assert_eq!(report.tool_errors, Vec::<String>::new());
    let asked = app(&report.handled);
    let logos = asked.iter().filter(|h| h.url.ends_with("logo.svg"));
    assert_eq!(logos.count(), 1, "{asked:?}");
}

#[tokio::test]
async fn a_favicon_the_page_asks_for_is_the_apps() {
    let Some(browser) = launch().await else {
        return;
    };
    if browser.kind() == BrowserKind::Chrome {
        // Known difference: Chrome's BiDi sends no network.beforeRequestSent
        // for a request to /favicon.ico, yet holds it at the intercept, so
        // the page's own favicon request never completes while gated.
        eprintln!("known difference: Chrome hides /favicon.ico requests from BiDi");
        return;
    }
    let world = World {
        fixtures: Some(BTreeMap::from([(
            "page".into(),
            fixture(
                "http://app.test/",
                html("<link rel=icon href=/favicon.ico><img src=/favicon.ico alt=icon><p>page</p>"),
            ),
        )])),
        ..Default::default()
    };
    let gate = within(Interceptor::start(
        browser.clone(),
        options(world, Mode::Replay, None),
    ))
    .await
    .unwrap();
    within(browser.navigate("http://app.test/")).await.unwrap();
    // Wait for the <img> to be answered (refused, so it errors).
    within(browser.bidi().command(
        "script.evaluate",
        json!({
            "expression": "new Promise(r => { const i = document.images[0]; \
                           if (i.complete) r(); else i.onload = i.onerror = r; })",
            "target": {"context": browser.context()},
            "awaitPromise": true,
        }),
    ))
    .await
    .unwrap();
    let report = within(gate.stop()).await;
    let refused: Vec<_> = gate_refused(&report)
        .iter()
        .map(|h| h.url.clone())
        .collect();
    assert!(
        refused.contains(&"http://app.test/favicon.ico".to_owned()),
        "{:?}",
        report.handled
    );
}

/// Runs `expression` in the page, awaiting a promise, and gives its value.
async fn eval(browser: &Browser, expression: &str) -> Value {
    let result = within(browser.bidi().command(
        "script.evaluate",
        json!({
            "expression": expression,
            "target": {"context": browser.context()},
            "awaitPromise": true,
        }),
    ))
    .await
    .unwrap();
    result["result"].clone()
}

/// A world whose page is `http://app.test/`, whose `/a`, `/b` and `/c`
/// answer their own letter (`/a` with a large body after the letter, so
/// it takes the browser longest to deliver), and whose `/r` redirects to
/// `/c`.
fn letters() -> World {
    let mut fixtures = BTreeMap::from([(
        "page".into(),
        fixture("http://app.test/", html("<p>app</p>")),
    )]);
    for letter in ["a", "b", "c"] {
        let body = match letter {
            "a" => format!("a{}", " ".repeat(8 << 20)),
            _ => letter.into(),
        };
        fixtures.insert(
            letter.into(),
            fixture(
                &format!("http://app.test/{letter}"),
                FixtureResponse {
                    body: Some(body),
                    ..Default::default()
                },
            ),
        );
    }
    fixtures.insert(
        "r".into(),
        fixture(
            "http://app.test/r",
            FixtureResponse {
                status: Some(302),
                headers: Some(BTreeMap::from([("location".into(), "/c".into())])),
                ..Default::default()
            },
        ),
    );
    World {
        fixtures: Some(fixtures),
        ..Default::default()
    }
}

/// Starts fetches of `paths` in that order. Each, once the page has its
/// response (the body read, except for the paths in `unread`, whose
/// status alone is looked at), adds its path's letter to `window.order`; `window.done`
/// resolves to that order. Gives nothing back, so it never waits.
fn fetch_all(paths: &str, unread: &str) -> String {
    format!(
        "window.order = []; window.done = Promise.all({paths:?}.split('').map(\
         l => fetch('/' + l).then(r => {unread:?}.includes(l) ? r.status : r.text()).then(() => order.push(l))))\
         .then(() => order.join('')); 0"
    )
}

/// Watches the browser's `network.responseCompleted` events for
/// `http://app.test/<path>` URLs, for [`completions`].
fn watch_completions(
    browser: &Browser,
) -> tokio::sync::mpsc::UnboundedReceiver<spul_browser::bidi::BidiEvent> {
    browser
        .bidi()
        .events_where(|e| e.method == "network.responseCompleted")
}

/// The first `n` paths whose responses the browser finished delivering,
/// in that order. The browser can report a response finished after the
/// page has used it, so this waits for them.
async fn completions(
    events: &mut tokio::sync::mpsc::UnboundedReceiver<spul_browser::bidi::BidiEvent>,
    n: usize,
) -> String {
    let mut out = String::new();
    while out.len() < n {
        let Ok(event) = timeout(Duration::from_secs(60), events.recv()).await else {
            panic!("only {out:?} of {n} responses completed");
        };
        let event = event.expect("events end");
        let url = event.params["request"]["url"].as_str().unwrap_or_default();
        // Firefox fetches the favicon itself, and reports a redirect's
        // first hop only after its last.
        match url.strip_prefix("http://app.test/") {
            Some("favicon.ico" | "r") | None => {}
            Some(path) => out.push_str(path),
        }
    }
    out
}

async fn gated(browser: &Arc<Browser>) -> Interceptor {
    let gate = within(Interceptor::start(
        browser.clone(),
        options(letters(), Mode::Replay, None),
    ))
    .await
    .unwrap();
    within(browser.navigate("http://app.test/")).await.unwrap();
    gate
}

/// While an action's input is dispatched no response is released; once
/// release resumes, the responses reach the page one at a time in the
/// order the page asked for them, even one whose body it never reads and
/// one that takes long to deliver.
#[tokio::test]
async fn held_responses_reach_the_page_in_request_order() {
    let Some(browser) = launch().await else {
        return;
    };
    let gate = gated(&browser).await;
    let mut events = watch_completions(&browser);
    within(gate.hold_responses(true)).await;
    eval(&browser, &fetch_all("abc", "b")).await;
    within(gate.until_held(3)).await;
    // All three are decided, and none has reached the page.
    assert_eq!(eval(&browser, "order.join('')").await["value"], "");
    within(gate.hold_responses(false)).await;
    eval(&browser, "done").await;
    // `/a` is the slowest to deliver, yet it finished first. Read before
    // stopping: the gate's subscription is what brings these events.
    assert_eq!(completions(&mut events, 3).await, "abc");
    let report = within(gate.stop()).await;
    assert!(report.tool_errors.is_empty(), "{:?}", report.tool_errors);
}

/// A [`Holder`](spul_world::network::Holder) holds and resumes the
/// gate's responses without borrowing the interceptor, and a resume needs
/// no await (a drop guard's).
#[tokio::test]
async fn a_holder_holds_without_the_interceptor() {
    let Some(browser) = launch().await else {
        return;
    };
    let gate = gated(&browser).await;
    let holder = gate.holder();
    let mut events = watch_completions(&browser);
    within(holder.hold_responses(true)).await;
    eval(&browser, &fetch_all("abc", "b")).await;
    within(gate.until_held(3)).await;
    assert_eq!(eval(&browser, "order.join('')").await["value"], "");
    holder.resume_responses();
    eval(&browser, "done").await;
    assert_eq!(completions(&mut events, 3).await, "abc");
    let report = within(gate.stop()).await;
    assert!(report.tool_errors.is_empty(), "{:?}", report.tool_errors);
    // Once the gate has stopped, a holder kept from it holds nothing and
    // does not wait.
    let started = std::time::Instant::now();
    holder.hold_responses(true).await;
    holder.resume_responses();
    assert!(started.elapsed() < Duration::from_millis(500));
}

/// A redirect keeps its request's place: its next hop goes before the
/// requests the page made after it.
#[tokio::test]
async fn a_held_redirect_keeps_its_place() {
    let Some(browser) = launch().await else {
        return;
    };
    let gate = gated(&browser).await;
    let mut events = watch_completions(&browser);
    within(gate.hold_responses(true)).await;
    eval(&browser, &fetch_all("rab", "")).await;
    within(gate.until_held(3)).await;
    within(gate.hold_responses(false)).await;
    eval(&browser, "done").await;
    // Read before stopping: the gate's subscription is what brings these
    // events. When Chrome hides the hop, the requests behind it can wait
    // for their turn until the gate stops, so the wait is short and the
    // report says why.
    let order = timeout(Duration::from_secs(10), completions(&mut events, 3)).await;
    let report = within(gate.stop()).await;
    if chrome_skipped_hop(&browser, &report.tool_errors, "GET http://app.test/c") {
        return;
    }
    // `/r`'s next hop `/c` first, then the rest.
    assert_eq!(order.expect("the responses completed"), "cab");
}

/// A request the page gives up on while it waits its turn does not hold
/// up the ones after it, whether or not the browser reports it.
#[tokio::test]
async fn an_aborted_held_request_does_not_block_the_next() {
    let Some(browser) = launch().await else {
        return;
    };
    let gate = gated(&browser).await;
    within(gate.hold_responses(true)).await;
    eval(
        &browser,
        "window.stop = new AbortController(); \
         fetch('/a', {signal: stop.signal}).catch(() => {}); \
         window.b = fetch('/b').then(r => r.text()); 0",
    )
    .await;
    within(gate.until_held(2)).await;
    eval(&browser, "stop.abort(); 0").await;
    within(gate.hold_responses(false)).await;
    assert_eq!(eval(&browser, "b").await["value"], "b");
    let report = within(gate.stop()).await;
    assert!(report.tool_errors.is_empty(), "{:?}", report.tool_errors);
}

/// The browser can say that the page gave up on a request before the gate has
/// taken it up at all. Whoever records the error is told to wait, and then
/// when the verdict is there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_given_up_on_before_the_gate_takes_it_up_waits_for_its_verdict() {
    let Some(browser) = launch().await else {
        return;
    };
    if browser.kind() == BrowserKind::Firefox {
        eprintln!("known difference: Firefox sends no error for a request the gate holds");
        return;
    }
    let gate = gated(&browser).await;
    let verdicts = gate.verdicts();
    // Asked for each request the gate takes up: it is behind until `behind`
    // is dropped.
    let (behind, caught_up) = std::sync::mpsc::channel::<()>();
    let caught_up = std::sync::Mutex::new(caught_up);
    gate.trace_requests(move |_| {
        tokio::task::block_in_place(|| {
            let _ = caught_up
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(30));
        });
        None
    });
    let told = Arc::new(tokio::sync::Notify::new());
    let tells = told.clone();
    gate.on_decided(move || tells.notify_one());
    let events = |method: &'static str| browser.bidi().events_where(move |e| e.method == method);
    let mut sent = events("network.beforeRequestSent");
    let mut errors = events("network.fetchError");
    let fetch = "window.stop = new AbortController(); \
                 fetch('/b', {signal: stop.signal}).catch(() => {}); 0";
    eval(&browser, fetch).await;
    // Not before: Chrome never announces a request given up on at once.
    within(sent.recv()).await.expect("events end");
    eval(&browser, "stop.abort(); 0").await;
    let error = within(errors.recv()).await.expect("events end");
    let id = error.params["request"]["request"].as_str().unwrap();
    assert_eq!(verdicts.of(id, 0), None);
    assert!(verdicts.deciding(id, 0));

    drop(behind);
    within(told.notified()).await;
    assert!(!verdicts.deciding(id, 0));
    let by = AnsweredBy::Fixture { name: "b".into() };
    let verdict = verdicts.of(id, 0).map(|h| h.verdict);
    assert_eq!(verdict, Some(Verdict::Answered(Some(by))));
    let report = within(gate.stop()).await;
    assert!(report.tool_errors.is_empty(), "{:?}", report.tool_errors);
}

/// A navigation is never queued behind the responses of the page it
/// replaces.
#[tokio::test]
async fn a_navigation_is_not_held_behind_the_page_it_leaves() {
    let Some(browser) = launch().await else {
        return;
    };
    let gate = gated(&browser).await;
    within(gate.hold_responses(true)).await;
    eval(&browser, &fetch_all("ab", "")).await;
    within(gate.until_held(2)).await;
    within(browser.navigate("http://app.test/")).await.unwrap();
    assert_eq!(page_text(&browser).await, "app");
    within(gate.hold_responses(false)).await;
    let report = within(gate.stop()).await;
    assert!(report.tool_errors.is_empty(), "{:?}", report.tool_errors);
}

/// A response still held when the gate stops is released, never left
/// blocked.
#[tokio::test]
async fn a_held_response_is_released_when_the_gate_stops() {
    let Some(browser) = launch().await else {
        return;
    };
    let gate = gated(&browser).await;
    within(gate.hold_responses(true)).await;
    eval(&browser, &fetch_all("abc", "b")).await;
    within(gate.until_held(3)).await;
    let report = within(gate.stop()).await;
    assert!(report.tool_errors.is_empty(), "{:?}", report.tool_errors);
    // All at once: the order is no longer the gate's to keep.
    eval(&browser, "done").await;
    assert_eq!(
        eval(&browser, "order.slice().sort().join('')").await["value"],
        "abc"
    );
}

/// Serves `/` as a page and answers any other path with the request it got,
/// head and body, readable from any origin. A preflight is refused, so a
/// request that needs one fails.
async fn echo() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut got = Vec::new();
                let mut buf = [0u8; 8192];
                let text = loop {
                    match socket.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => got.extend_from_slice(&buf[..n]),
                    }
                    let text = String::from_utf8_lossy(&got).into_owned();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else {
                        continue;
                    };
                    let length = head.lines().find_map(|l| {
                        let (name, value) = l.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())?
                    });
                    if body.len() >= length.unwrap_or(0) {
                        break text;
                    }
                };
                let (status, cookie, body) = if text.starts_with("OPTIONS") {
                    ("403 Forbidden", "", String::new())
                } else if text.starts_with("GET / ") {
                    ("200 OK", "set-cookie: basket=7\r\n", "<p>served</p>".into())
                } else {
                    ("200 OK", "", text)
                };
                let kind = if body.starts_with('<') {
                    "html"
                } else {
                    "plain"
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: text/{kind}\r\n{cookie}\
                     access-control-allow-origin: *\r\ncontent-length: {}\r\n\
                     connection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    origin
}

#[tokio::test]
async fn requests_that_reach_the_network_carry_the_actions_trace() {
    let Some(browser) = launch().await else {
        return;
    };
    let (origin, other) = (echo().await, echo().await);
    let world = World {
        pass_through: Some(vec!["127.0.0.1:*".into()]),
        ..Default::default()
    };
    let gate = within(Interceptor::start(
        browser.clone(),
        options(world, Mode::Replay, None),
    ))
    .await
    .unwrap();
    within(browser.navigate(&format!("{origin}/")))
        .await
        .unwrap();
    let echoed = |got: Value| {
        assert_eq!(got["status"], 200, "{got}");
        got["body"].as_str().unwrap().to_lowercase()
    };
    let before = echoed(fetch(&browser, "/before").await);
    assert!(!before.contains("traceparent"), "{before}");

    let parent = "00-a21624277586e6a45bcb144877366f07-fa0a615d3301a694-01";
    gate.trace_requests(move |_| Some(parent.into()));
    let line = format!("traceparent: {parent}");
    let during = echoed(fetch(&browser, "/during").await);
    assert_eq!(during.matches(&line).count(), 1, "{during}");
    assert!(during.contains("basket=7"), "the cookie stays: {during}");
    assert!(during.contains("user-agent:"), "{during}");

    // A body and the page's own headers go with it.
    let posted = eval(
        &browser,
        "fetch('/post', {method: 'POST', headers: {'x-own': 'yes'}, body: 'hello'}).then(r => r.text())",
    )
    .await;
    let posted = posted["value"].as_str().unwrap().to_lowercase();
    assert!(posted.contains(&line), "{posted}");
    assert!(
        posted.contains("x-own: yes") && posted.ends_with("hello"),
        "{posted}"
    );

    // Another origin is asked for no permission the page did not need.
    let crossed = echoed(fetch(&browser, &format!("{other}/crossed")).await);
    assert!(crossed.contains(&line), "{crossed}");

    gate.trace_requests(|_| None);
    let after = echoed(fetch(&browser, "/after").await);
    assert!(!after.contains("traceparent"), "{after}");
    let report = within(gate.stop()).await;
    assert!(report.tool_errors.is_empty(), "{:?}", report.tool_errors);
}

#[tokio::test]
async fn a_tape_never_holds_the_trace() {
    let Some(browser) = launch().await else {
        return;
    };
    let origin = echo().await;
    let gate = within(Interceptor::start(
        browser.clone(),
        options(World::default(), Mode::Record, None),
    ))
    .await
    .unwrap();
    gate.trace_requests(|_| Some("00-a21624277586e6a45bcb144877366f07-fa0a615d3301a694-01".into()));
    within(browser.navigate(&format!("{origin}/")))
        .await
        .unwrap();
    let got = fetch(&browser, "/api").await;
    assert!(
        got["body"].as_str().unwrap().contains("traceparent"),
        "{got}"
    );
    let report = within(gate.stop()).await;
    let api = &report.recorded[1];
    let headers = serde_json::to_string(&api.request).unwrap();
    assert!(!headers.contains("traceparent"), "{headers}");
}

#[tokio::test]
async fn each_page_asks_once_for_a_file_that_may_be_kept() {
    let Some(browser) = launch().await else {
        return;
    };
    let page = || {
        html(
            "<link rel=preload as=style href=/site.css><link rel=stylesheet href=/site.css>\
             <link rel=modulepreload href=/site.js><script type=module src=/site.js></script>",
        )
    };
    let script = FixtureResponse {
        body: Some("document.body.textContent = 'ran'".into()),
        headers: Some(BTreeMap::from([(
            "content-type".into(),
            "text/javascript".into(),
        )])),
        ..Default::default()
    };
    let style = FixtureResponse {
        body: Some("p { color: rgb(0, 0, 255) }".into()),
        headers: Some(BTreeMap::from([
            ("content-type".into(), "text/css".into()),
            (
                "cache-control".into(),
                "public, max-age=31536000, immutable".into(),
            ),
        ])),
        ..Default::default()
    };
    let world = World {
        fixtures: Some(BTreeMap::from([
            ("one".into(), fixture("http://app.test/one", page())),
            ("two".into(), fixture("http://app.test/two", page())),
            ("three".into(), fixture("http://app.test/three", page())),
            ("style".into(), fixture("http://app.test/site.css", style)),
            ("script".into(), fixture("http://app.test/site.js", script)),
        ])),
        ..Default::default()
    };
    let gate = within(Interceptor::start(
        browser.clone(),
        options(world, Mode::Replay, None),
    ))
    .await
    .unwrap();
    for page in ["one", "two", "three"] {
        within(browser.navigate(&format!("http://app.test/{page}")))
            .await
            .unwrap();
        loaded(&browser).await;
    }

    let report = within(gate.stop()).await;
    assert!(report.tool_errors.is_empty(), "{:?}", report.tool_errors);
    let urls: Vec<_> = app(&report.handled)
        .into_iter()
        .map(|h| h.url.as_str())
        .collect();
    // Firefox asks for a stylesheet again after it preloaded it, whether it may
    // keep files or not. Each page still asks for as much as the last.
    let mut files = vec!["site.css", "site.js"];
    if browser.kind() == BrowserKind::Firefox {
        files.push("site.css");
    }
    let expected: Vec<_> = ["one", "two", "three"]
        .iter()
        .flat_map(|page| std::iter::once(page).chain(&files))
        .map(|path| format!("http://app.test/{path}"))
        .collect();
    assert_eq!(urls, expected);
}

/// Has a worker ask for `urls` all at once, 20 times over with a query of its
/// own, and gives what the gate says and the different answers it had. Its page
/// comes from the server at `origin`; a fixture answers `/one` with `1`.
async fn asked_by_a_worker(
    browser: &Arc<Browser>,
    origin: &str,
    pass_through: Option<Vec<String>>,
    mode: Mode,
    urls: &[String],
) -> (spul_world::network::Report, Value) {
    let script = format!(
        "onmessage = async () => {{
           const waits = new Set();
           const read = (url) => {{
             waits.add(url);
             postMessage({{ waits: [...waits] }});
             return fetch(url)
               .then((r) => r.text(), () => 'none')
               .finally(() => waits.delete(url));
           }};
           const said = new Set();
           for (let i = 0; i < 20; i++) {{
             said.add((await Promise.all({urls:?}.map((url) => read(url + i)))).join());
           }}
           postMessage([...said].join(' and '));
         }};"
    );
    let script = FixtureResponse {
        headers: Some(BTreeMap::from([(
            "content-type".into(),
            "text/javascript".into(),
        )])),
        body: Some(script),
        ..Default::default()
    };
    let world = World {
        fixtures: Some(BTreeMap::from([
            ("one".into(), fixture(&format!("{origin}/one*"), html("1"))),
            (
                "worker".into(),
                fixture(&format!("{origin}/worker.js"), script),
            ),
        ])),
        pass_through,
        ..Default::default()
    };
    let options = options(world, mode, None);
    let gate = within(Interceptor::start(browser.clone(), options)).await;
    let gate = gate.unwrap();
    within(browser.navigate(&format!("{origin}/")))
        .await
        .unwrap();
    let mut errors = browser
        .bidi()
        .events_where(|e| e.method == "network.fetchError");
    let make = if std::env::var_os("X_PAGE").is_some() {
        "await fetch('/worker.js').then((r) => r.text()).then((code) => {
           const w = { postMessage: () => self.onmessage() };
           const post = (data) => w.onmessage({ data });
           new Function('postMessage', code.replace('onmessage =', 'self.onmessage ='))(post);
           return w;
         })"
    } else {
        "new Worker('/worker.js')"
    };
    let said = eval(
        browser,
        &"new Promise(async (done) => {
           const worker = MAKE;
           let waits = [];
           worker.onmessage = (e) => (e.data.waits ? (waits = e.data.waits) : done(e.data));
           setTimeout(() => done('no answer to ' + waits), 45000);
           worker.postMessage('go');
         })"
        .replace("MAKE", make),
    )
    .await;
    while let Ok(e) = errors.try_recv() {
        let url = e.params["request"]["url"].as_str().unwrap_or_default();
        if !url.contains("undeclared") {
            eprintln!(
                "fetchError {url} {} blocked={}",
                e.params["errorText"], e.params["isBlocked"]
            );
        }
    }
    (within(gate.stop()).await, said["value"].clone())
}

/// What a worker asks for all at once is answered as what its page asks for is:
/// by a fixture, by the network, or not at all.
#[tokio::test]
async fn a_worker_that_asks_for_several_at_once_has_all_its_answers() {
    let Some(browser) = launch().await else {
        return;
    };
    let (origin, _) = serve().await;
    let urls = [
        "/one?a".to_owned(),
        "http://app.test/undeclared?".to_owned(),
        "/?".to_owned(),
        "/one?b".to_owned(),
    ];
    let through = Some(vec!["127.0.0.1:*".into()]);
    let (report, said) = asked_by_a_worker(&browser, &origin, through, Mode::Replay, &urls).await;
    assert_eq!(report.tool_errors, Vec::<String>::new());
    assert_eq!(said, "1,none,<p>served</p>,1");
    assert_eq!(app(&report.handled).len(), 2 + 20 * urls.len());
}

/// While a tape is recorded, the gate lets each response go on as well: that of
/// the network, for a fixture's is not held.
#[tokio::test]
async fn all_that_a_worker_asks_for_at_once_is_taped() {
    let Some(browser) = launch().await else {
        return;
    };
    let (origin, _) = serve().await;
    let urls = ["/?a", "/one?a", "/?b", "/one?b"].map(str::to_owned);
    let (report, said) = asked_by_a_worker(&browser, &origin, None, Mode::Record, &urls).await;
    assert_eq!(report.tool_errors, Vec::<String>::new());
    assert_eq!(said, "<p>served</p>,1,<p>served</p>,1");
    // The page as well, and nothing a fixture answered.
    assert_eq!(report.recorded.len(), 1 + 20 * 2);
}

/// What a worker gives up on needs no answer, and is no error of Spul's.
#[tokio::test]
async fn what_a_worker_gives_up_on_is_no_tool_error() {
    let Some(browser) = launch().await else {
        return;
    };
    let (origin, _) = serve().await;
    for mode in [Mode::Replay, Mode::Record] {
        let page = fixture(&format!("{origin}/one*"), html("1"));
        let world = World {
            fixtures: Some(BTreeMap::from([("one".into(), page)])),
            pass_through: (mode == Mode::Replay).then(|| vec!["127.0.0.1:*".into()]),
            ..Default::default()
        };
        let gate = within(Interceptor::start(
            browser.clone(),
            options(world, mode, None),
        ))
        .await
        .unwrap();
        within(browser.navigate(&format!("{origin}/")))
            .await
            .unwrap();
        let script = format!(
            "onmessage = async () => {{
               for (let i = 0; i < 40; i++) {{
                 const over = new AbortController();
                 const ask = (path) => fetch('{origin}' + path + i, {{ signal: over.signal }});
                 const asks = ['/one?a', '/?a', '/one?b', '/?b'].map((path) => ask(path));
                 setTimeout(() => over.abort(), i % 8);
                 await Promise.allSettled(asks);
               }}
               postMessage('done');
             }};"
        );
        let said = eval(
            &browser,
            &format!(
                "new Promise((done) => {{
                   const worker = new Worker(URL.createObjectURL(new Blob([{script:?}])));
                   worker.onmessage = (e) => done(e.data);
                   worker.postMessage('go');
                 }})"
            ),
        )
        .await;
        assert_eq!(said["value"], "done");
        let report = within(gate.stop()).await;
        assert_eq!(report.tool_errors, Vec::<String>::new(), "{mode:?}");
    }
}
