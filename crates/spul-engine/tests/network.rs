//! The gated network through the wired engine: `spul.toml`'s `[world]`
//! decides what answers each request of a session's test, a refused
//! request fails the test by name, and record mode writes the test's tape.
//! Real Chrome, over WebDriver BiDi only, through Spul's own driver.
//!
//! These need chromedriver and a Chrome of the same major version
//! (`SPUL_CHROMEDRIVER`, `SPUL_CHROME`, `SPUL_CHROME_ARGS`). Without them
//! a test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as in CI.

use std::{path::Path, time::Duration};

use serde_json::{json, Value};
use spul_browser::browser::{BrowserKind, LaunchOptions};
use spul_build::driver::Driver;
use spul_daemon::{Daemon, Dispatch};
use spul_engine::Wired;
use spul_protocol::{
    protocol::{ErrorKind, Method},
    timeline::RunOutcome,
    world::{BodyEncoding, Tape},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

/// The app's page: it fetches `path` and shows what came back, or that
/// the fetch failed.
fn page(path: &str) -> String {
    format!(
        r#"<p id="out">waiting</p><script>
fetch({path:?}).then(r => r.json()).then(
  j => {{ document.getElementById('out').textContent = 'Got ' + j.value; }},
  () => {{ document.getElementById('out').textContent = 'Failed'; }});
</script>"#
    )
}

/// A workspace with one npm package, `@x/app` in `app/`, and `world` as
/// its `[world]` table.
fn repo(world: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let write = |path: &str, text: &str| {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        "package.json",
        r#"{"name":"root","private":true,"workspaces":["app"]}"#,
    );
    write("app/package.json", r#"{"name":"@x/app"}"#);
    write(
        "spul.toml",
        &format!("[world]\nclock = {{ mode = \"real\" }}\n{world}"),
    );
    dir
}

/// A `[world]` fixture that serves `html` at `url`.
fn page_fixture(name: &str, url: &str, html: &str) -> String {
    format!(
        "[world.fixtures.{name}]\nmatch = {{ url = {url:?} }}\n\
         response = {{ headers = {{ content-type = \"text/html\" }}, body = {html:?} }}\n"
    )
}

fn browser() -> Option<LaunchOptions> {
    let options = LaunchOptions::from_env();
    if options.is_none() {
        assert!(
            std::env::var_os("SPUL_REQUIRE_BROWSER").is_none(),
            "SPUL_REQUIRE_BROWSER is set but no chromedriver was found"
        );
        eprintln!("skipped: no chromedriver (set SPUL_CHROMEDRIVER)");
    }
    options
}

struct Client {
    daemon: Daemon,
    timelines: std::path::PathBuf,
}

impl Client {
    fn new(repo: &Path, options: LaunchOptions, record: bool) -> Client {
        let timelines = repo.join("timelines");
        let mut engine = Wired::new(Driver::new(repo), &timelines)
            .unwrap()
            .with_browser(Some(options));
        if record {
            engine = engine.recording_tapes();
        }
        Client {
            daemon: Daemon::new(engine),
            timelines,
        }
    }

    async fn ok(&self, method: Method, params: Value) -> Value {
        tokio::time::timeout(
            Duration::from_secs(60),
            self.daemon.call(method, params.clone()),
        )
        .await
        .expect("timed out")
        .unwrap_or_else(|e| panic!("{} {params}: {e:?}", method.as_str()))
    }

    /// Starts a session for `test` and opens `url` in it. Returns the
    /// session and its run.
    async fn open(&self, test: &str, url: &str) -> (String, String) {
        let new = self.ok(Method::SessionNew, json!({"test": test})).await;
        let s = new["session"].as_str().unwrap().to_owned();
        let run = new["run"].as_str().unwrap().to_owned();
        self.ok(Method::AppOpen, json!({"session": s, "url": url}))
            .await;
        (s, run)
    }

    /// Asserts the page says `text`, and returns the result.
    async fn says(&self, session: &str, text: &str) -> Value {
        self.ok(
            Method::AssertState,
            json!({"session": session, "locator": {"role": "text", "name": text}, "expect": {"visible": true}}),
        )
        .await
    }

    /// The page says that nothing it measured took long.
    async fn is_quick(&self, session: &str) {
        let seen = self.says(session, "Quick").await;
        if seen["outcome"] != "pass" {
            let tree = self
                .ok(Method::TreeGet, json!({"session": session}))
                .await
                .to_string();
            let said = tree
                .split('"')
                .find(|text| text.to_lowercase().contains("took "));
            panic!("{}", said.unwrap_or(&tree));
        }
    }

    async fn network(&self, run: &str) -> Vec<Value> {
        self.ok(
            Method::TimelineQuery,
            json!({"run": run, "streams": ["network"]}),
        )
        .await["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["body"].clone())
            .collect()
    }

    fn outcome(&self, run: &str) -> RunOutcome {
        spul_timeline::Store::open(&self.timelines)
            .unwrap()
            .run_info(run)
            .unwrap()
            .outcome
    }
}

/// The network events for `url` in the `phase` given.
fn steps<'a>(events: &'a [Value], phase: &str, url: &str) -> Vec<&'a Value> {
    events
        .iter()
        .filter(|e| e["phase"] == phase && e["url"] == url)
        .collect()
}

#[tokio::test]
async fn a_tests_tape_and_the_worlds_fixtures_answer_its_requests() {
    let Some(options) = browser() else { return };
    let dir = repo(&page_fixture(
        "page",
        "http://app.test/",
        &page("/api/data"),
    ));
    std::fs::create_dir_all(dir.path().join("app/tapes")).unwrap();
    std::fs::write(
        dir.path().join("app/tapes/shows-data.json"),
        serde_json::to_string(&json!({
            "version": 1,
            "test": "@x/app::shows data",
            "recorded_at": "2026-12-20T00:00:00Z",
            "entries": [{
                "request": {"method": "GET", "url": "http://app.test/api/data"},
                "response": {"status": 200, "headers": {"content-type": "application/json"},
                             "body": "{\"value\":42}"}
            }]
        }))
        .unwrap(),
    )
    .unwrap();
    let c = Client::new(dir.path(), options, false);
    let (s, run) = c.open("@x/app::shows data", "http://app.test/").await;
    let seen = c.says(&s, "Got 42").await;
    assert_eq!(seen["outcome"], "pass", "{seen}");
    c.ok(Method::SessionEnd, json!({"session": s})).await;

    let events = c.network(&run).await;
    let page = steps(&events, "response", "http://app.test/");
    assert_eq!(
        page.first().map(|e| &e["answered_by"]),
        Some(&json!({"kind": "fixture", "name": "page"})),
        "{events:#?}"
    );
    let data = steps(&events, "response", "http://app.test/api/data");
    assert_eq!(
        data.first().map(|e| &e["answered_by"]),
        Some(&json!({"kind": "tape", "tape": "app/tapes/shows-data.json", "entry": 0})),
        "{events:#?}"
    );
    assert_eq!(c.outcome(&run), RunOutcome::Pass);
}

#[tokio::test]
async fn a_session_runs_in_the_world_as_it_is_when_it_starts() {
    let Some(options) = browser() else { return };
    let dir = repo(&page_fixture(
        "page",
        "http://app.test/",
        &page("/api/data"),
    ));
    let c = Client::new(dir.path(), options, false);
    // The daemon is running when the fixture is added.
    let config = dir.path().join("spul.toml");
    let before = std::fs::read_to_string(&config).unwrap();
    let data = "\n[world.fixtures.data]\nmatch = { url = \"http://app.test/api/data\" }\n\
                response = { json = { value = 42 } }\n";
    std::fs::write(&config, before + data).unwrap();
    let (s, run) = c.open("@x/app::added", "http://app.test/").await;
    let seen = c.says(&s, "Got 42").await;
    assert_eq!(seen["outcome"], "pass", "{seen}");
    c.ok(Method::SessionEnd, json!({"session": s})).await;
    let by = json!({"kind": "fixture", "name": "data"});
    let events = events(&c, &run).await;
    assert!(
        events.iter().any(|e| e["body"]["answered_by"] == by),
        "{events:#?}"
    );
}

/// Once Spul could not answer a request, what the page shows says nothing of the
/// app: a check of it is neither passed nor failed, but Spul's error.
#[tokio::test]
async fn a_check_after_a_request_spul_could_not_answer_is_no_failure_of_the_apps() {
    let Some(options) = browser() else { return };
    // Which of the two answers cannot be told.
    let world = page_fixture("page", "http://app.test/", &page("/a/b"))
        + "[world.fixtures.one]\nmatch = { url = \"http://app.test/*/b\" }\n\
           response = { json = { value = 1 } }\n\
           [world.fixtures.two]\nmatch = { url = \"http://app.test/a/*\" }\n\
           response = { json = { value = 2 } }\n";
    let dir = repo(&world);
    let c = Client::new(dir.path(), options, false);
    let new = json!({"test": "@x/app::tie"});
    let new = c.ok(Method::SessionNew, new).await;
    let s = &new["session"];
    let open = json!({"session": s, "url": "http://app.test/"});
    // The page asks before or after this has opened it.
    let _ = c.daemon.call(Method::AppOpen, open).await;
    for text in ["Got 1", "Failed"] {
        let locator = json!({"role": "text", "name": text});
        let check = json!({"session": s, "locator": locator, "expect": {"visible": true}});
        let said = c.daemon.call(Method::AssertState, check).await;
        let error = said.expect_err(text);
        assert_eq!(error.data.kind, ErrorKind::ToolError, "{error:?}");
        assert!(error.message.contains("/a/b"), "{error:?}");
    }
    c.ok(Method::SessionEnd, json!({"session": s})).await;
    assert_eq!(
        c.outcome(new["run"].as_str().unwrap()),
        RunOutcome::ToolError
    );
}

#[tokio::test]
async fn an_undeclared_request_fails_the_test_by_name() {
    let Some(options) = browser() else { return };
    let dir = repo(&page_fixture(
        "page",
        "http://app.test/",
        &page("/api/missing"),
    ));
    let c = Client::new(dir.path(), options, false);
    let (s, run) = c.open("@x/app::asks for more", "http://app.test/").await;
    // The page hears its fetch fail, and no wait hangs on it.
    let failed = c.says(&s, "Failed").await;
    // The check itself held, but the test fails, naming the request.
    assert_eq!(failed["outcome"], "fail", "{failed}");
    let detail = failed["detail"].as_str().unwrap();
    assert!(
        detail.contains("GET http://app.test/api/missing"),
        "{detail}"
    );
    c.ok(Method::SessionEnd, json!({"session": s})).await;

    let events = c.network(&run).await;
    let url = "http://app.test/api/missing";
    assert_eq!(steps(&events, "refused", url).len(), 1, "{events:#?}");
    assert!(steps(&events, "error", url).is_empty(), "{events:#?}");
    assert_eq!(c.outcome(&run), RunOutcome::Fail);
}

/// Serves `html` at `/` and `{"value": 7}` at `/api/data` on a local port.
async fn serve(html: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let html = html.clone();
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
                let (kind, body) = if path == "/api/data" {
                    ("application/json", r#"{"value":7}"#.to_owned())
                } else {
                    ("text/html", html)
                };
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\ncontent-length: {}\r\n\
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
async fn record_mode_writes_the_tests_tape() {
    let Some(options) = browser() else { return };
    let origin = serve(page("/api/data")).await;
    let dir = repo("");
    let c = Client::new(dir.path(), options, true);
    let (s, run) = c.open("@x/app::shows data", &format!("{origin}/")).await;
    let seen = c.says(&s, "Got 7").await;
    assert_eq!(seen["outcome"], "pass", "{seen}");
    c.ok(Method::SessionEnd, json!({"session": s})).await;
    assert_eq!(c.outcome(&run), RunOutcome::Pass);

    let path = dir.path().join("app/tapes/shows-data.json");
    let tape: Tape = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(tape.test, "@x/app::shows data");
    let urls: Vec<_> = tape
        .entries
        .iter()
        .map(|e| (e.request.url.clone(), e.response.body.clone()))
        .collect();
    assert_eq!(
        urls,
        vec![
            ("{app}/".to_owned(), Some(page("/api/data"))),
            (
                "{app}/api/data".to_owned(),
                Some(r#"{"value":7}"#.to_owned())
            ),
        ]
    );

    // The tape replays the app on another origin, which nothing serves.
    let c = Client::new(dir.path(), browser().unwrap(), false);
    let (s, run) = c
        .open("@x/app::shows data", "http://replayed.test:8123/")
        .await;
    let seen = c.says(&s, "Got 7").await;
    assert_eq!(seen["outcome"], "pass", "{seen}");
    c.ok(Method::SessionEnd, json!({"session": s})).await;
    assert_eq!(c.outcome(&run), RunOutcome::Pass);
}

#[tokio::test]
async fn a_run_says_that_an_answer_it_replayed_is_provisional() {
    let Some(options) = browser() else { return };
    let dir = repo(&page_fixture(
        "page",
        "http://app.test/",
        &page("http://pricing/data"),
    ));
    std::fs::create_dir_all(dir.path().join("app/tapes")).unwrap();
    let said = "tape app/tapes/shows-data.json is provisional".to_owned();
    for status in ["provisional", "accepted"] {
        let tape = json!({
            "version": 1,
            "test": "@x/app::shows data",
            "recorded_at": "2026-12-20T00:00:00Z",
            "entries": [{
                "provenance": {"service": "pricing", "code": format!("sha256:{:064}", 1),
                               "status": status},
                "request": {"method": "GET", "url": "http://pricing/data"},
                "response": {"status": 200, "headers": {"content-type": "application/json",
                             "access-control-allow-origin": "*"}, "body": "{\"value\":42}"}
            }]
        });
        let path = dir.path().join("app/tapes/shows-data.json");
        std::fs::write(path, tape.to_string()).unwrap();
        let c = Client::new(dir.path(), options.clone(), false);
        let (s, run) = c.open("@x/app::shows data", "http://app.test/").await;
        let seen = c.says(&s, "Got 42").await;
        assert_eq!(seen["outcome"], "pass", "{seen}");
        c.ok(Method::SessionEnd, json!({"session": s})).await;
        let store = spul_timeline::Store::open(&c.timelines).unwrap();
        let said = store.run_info(&run).unwrap().nondeterminism.contains(&said);
        assert_eq!(said, status == "provisional");
    }
}

#[tokio::test]
async fn a_warm_browser_keeps_nothing_of_the_session_before() {
    let Some(options) = browser() else { return };
    let page = "<p id=\"o\"></p><script>\
        o.textContent = 'Saw ' + (localStorage.getItem('k') ?? 'nothing') + ' and ' + (document.cookie || 'no cookie');\
        localStorage.setItem('k', 'storage'); document.cookie = 'c=cookie';</script>";
    let dir = repo(&page_fixture("page", "http://app.test/", page));
    let timelines = dir.path().join("timelines");
    let engine = Wired::new(Driver::new(dir.path()), &timelines)
        .unwrap()
        .with_browser(Some(options))
        .keeping_browsers_warm();
    let launches = engine.launches();
    let c = Client {
        daemon: Daemon::new(engine),
        timelines,
    };
    for _ in 0..2 {
        let (s, _) = c.open("@x/app::remembers", "http://app.test/").await;
        let seen = c.says(&s, "Saw nothing and no cookie").await;
        assert_eq!(seen["outcome"], "pass", "{seen}");
        c.ok(Method::SessionEnd, json!({"session": s})).await;
    }
    assert_eq!(launches.count(), 1);
    c.daemon.shutdown().await;
}

/// The page can show its answer before the browser says that the request has
/// one.
#[tokio::test]
async fn what_a_page_sent_is_there_as_soon_as_the_action_answers() {
    let Some(options) = browser() else { return };
    let html = r#"<button>Send</button><p id="out">waiting</p><script>
let n = 0;
document.querySelector('button').onclick = async () => {
  const body = new URLSearchParams({ n: ++n, filler: 'x'.repeat(200000) });
  await fetch('/api/order', { method: 'POST', body });
  out.textContent = 'Sent';
};</script>"#;
    let dir = repo(&format!(
        "{}[world.fixtures.order]\nmatch = {{ url = \"http://app.test/api/order\" }}\n\
         response = {{ body = \"ok\" }}\n",
        page_fixture("page", "http://app.test/", html),
    ));
    let c = Client::new(dir.path(), options, false);
    let (s, run) = c.open("@x/app::sends", "http://app.test/").await;
    let locator = json!({"role": "button", "name": "Send"});
    for n in 1..=10 {
        let tap = json!({"session": s, "intent": "tap", "locator": locator});
        c.ok(Method::ActPerform, tap).await;
        let posts = json!({"run": run, "method": "POST"});
        let listed = c.ok(Method::RequestList, posts).await;
        let sent = listed["requests"].as_array().unwrap();
        assert_eq!(sent.len(), n);
        let last = &sent[n - 1];
        assert!(last["handle"].is_string(), "{n}: {last}");
    }
    c.ok(Method::SessionEnd, json!({"session": s})).await;
}

#[tokio::test]
async fn a_test_reads_what_its_page_sent() {
    let Some(options) = browser() else { return };
    let html = r#"<meta charset="utf-8"><button>Send</button><p id="out">waiting</p><script>
const post = (kind, body) => fetch('/api/' + kind, { method: 'POST', body });
document.querySelector('button').onclick = async () => {
  await post('order', JSON.stringify({ lines: [1], note: 'blåbær' }));
  await post('form', new URLSearchParams({ email: 'ada@example.com' }));
  await post('bytes', new Uint8Array([0, 159, 146, 150]));
  await post('nothing');
  await fetch('/api/read');
  await post('refused', 'hello').catch(() => {});
  out.textContent = 'Sent';
};</script>
<form action="/done" method="post"><input name="colour" value="red"><button>Save</button></form>"#;
    let dir = repo(&format!(
        "{}{}{}",
        page_fixture("page", "http://app.test/", html),
        page_fixture("done", "http://app.test/done", "<p>Done</p>"),
        ["order", "form", "bytes", "nothing", "read"]
            .map(|kind| format!(
                "[world.fixtures.{kind}]\nmatch = {{ url = \"http://app.test/api/{kind}\" }}\n\
                 response = {{ body = \"ok\" }}\n"
            ))
            .concat()
    ));
    let c = Client::new(dir.path(), options, false);
    let (s, run) = c.open("@x/app::sends", "http://app.test/").await;
    for (button, says) in [("Send", "Sent"), ("Save", "Done")] {
        let locator = json!({"role": "button", "name": button});
        let tap = json!({"session": s, "intent": "tap", "locator": locator});
        c.ok(Method::ActPerform, tap).await;
        c.ok(Method::TreeGet, json!({"session": s})).await;
        if button == "Save" {
            break;
        }
        // The refused one fails the next check, by name.
        let seen = c.says(&s, says).await;
        assert!(
            seen["detail"].to_string().contains("/api/refused"),
            "{seen}"
        );
    }
    let listed = c.ok(Method::RequestList, json!({"run": run})).await;
    let mut said = Vec::new();
    for sent in listed["requests"].as_array().unwrap() {
        let mut sent = sent.clone();
        if let Some(handle) = sent["handle"].as_str() {
            sent["handle"] =
                c.ok(Method::HandleRead, json!({"handle": handle})).await["value"].clone();
        }
        let body = ["json", "text", "handle", "unread"]
            .into_iter()
            .find_map(|field| Some((field, sent.get(field)?.clone())));
        let url = sent["url"].as_str().unwrap();
        said.push((
            url.replace("http://app.test", ""),
            sent["phase"].clone(),
            body,
        ));
    }
    let of = |path: &str, phase: &str, body| (path.to_owned(), json!(phase), body);
    assert_eq!(
        said,
        [
            of("/", "response", None),
            of(
                "/api/order",
                "response",
                Some(("json", json!({"lines": [1], "note": "blåbær"})))
            ),
            of(
                "/api/form",
                "response",
                Some(("text", json!("email=ada%40example.com")))
            ),
            of(
                "/api/bytes",
                "response",
                Some(("handle", json!("AJ+Slg==")))
            ),
            of("/api/nothing", "response", None),
            of("/api/read", "response", None),
            of("/api/refused", "refused", Some(("text", json!("hello")))),
            of("/done", "response", Some(("text", json!("colour=red")))),
        ]
    );
    c.ok(Method::SessionEnd, json!({"session": s})).await;
}

/// The run's events, whole.
async fn events(c: &Client, run: &str) -> Vec<Value> {
    c.ok(Method::TimelineQuery, json!({"run": run})).await["events"]
        .as_array()
        .unwrap()
        .clone()
}

#[tokio::test]
async fn what_an_action_leads_to_carries_its_trace() {
    let Some(options) = browser() else { return };
    let html = r#"<button onclick="fetch('/api/data').then(r => r.json()).then(
        j => { document.getElementById('out').textContent = 'Got ' + j.value; })">Load</button>
        <p id="out">waiting</p>"#;
    let dir = repo(&format!(
        "seed = 1234\n{}{}",
        page_fixture("page", "http://app.test/", html),
        "[world.fixtures.data]\nmatch = { url = \"http://app.test/api/data\" }\n\
         response = { body = '{\"value\":42}' }\n"
    ));
    let c = Client::new(dir.path(), options, false);
    let (s, run) = c.open("@x/app::loads", "http://app.test/").await;
    c.ok(
        Method::ActPerform,
        json!({"session": s, "intent": "tap", "locator": {"role": "button", "name": "Load"}}),
    )
    .await;
    let seen = c.says(&s, "Got 42").await;
    assert_eq!(seen["outcome"], "pass", "{seen}");
    c.ok(Method::SessionEnd, json!({"session": s})).await;

    let events = events(&c, &run).await;
    let find = |what: &str, is: &dyn Fn(&Value) -> bool| -> Value {
        let found = events.iter().find(|e| is(e));
        found
            .unwrap_or_else(|| panic!("no {what} in {events:#?}"))
            .clone()
    };
    let trace = |cause: &str| {
        let t = spul_protocol::timeline::trace_context(1234, cause);
        (json!(t.trace_id), json!(t.span_id))
    };
    // Opening the app is a cause of its own.
    let page = find("page request", &|e| e["body"]["url"] == "http://app.test/");
    assert_eq!(page["cause"], "open-1");
    assert_eq!(page["origin"]["process"], "browser");
    assert_eq!(page["origin"]["trace_id"], trace("open-1").0);

    let tap = find("tap", &|e| e["body"]["intent"] == "tap");
    let cause = tap["seq"].to_string();
    let (trace_id, span_id) = trace(&cause);
    assert_eq!(
        tap["origin"],
        json!({"process": "browser", "trace_id": trace_id, "span_id": span_id})
    );
    for phase in ["request", "response"] {
        let e = find(phase, &|e| {
            e["body"]["url"] == "http://app.test/api/data" && e["body"]["phase"] == phase
        });
        assert_eq!(e["cause"], json!(cause), "{e}");
        assert_eq!(e["origin"], tap["origin"], "{e}");
    }
    let tree = find("tree", &|e| {
        e["stream"] == "tree" && e["cause"] == json!(cause)
    });
    assert_eq!(tree["origin"]["trace_id"], trace_id);
    // Spul's own records say so.
    let frame = find("frame", &|e| e["stream"] == "frame");
    assert_eq!(frame["origin"]["process"], "spul");
    // Every event says where it happened.
    for e in &events {
        let e: spul_protocol::timeline::Event = serde_json::from_value(e.clone()).unwrap();
        assert!(e.origin.is_some(), "{e:?}");
    }
}

/// Serves `html` at `/` and nothing at every other path; `sent` hears the
/// path and the `traceparent` of each request the page makes. Firefox's own
/// for a favicon is not the page's, and is not on the timeline.
async fn heard(html: String, sent: tokio::sync::mpsc::UnboundedSender<(String, String)>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let (html, sent) = (html.clone(), sent.clone());
            tokio::spawn(async move {
                let mut got = Vec::new();
                let mut buf = [0; 4096];
                while !got.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buf).await {
                        Ok(n) if n > 0 => got.extend_from_slice(&buf[..n]),
                        _ => return,
                    }
                }
                let got = String::from_utf8_lossy(&got).into_owned();
                let path = got.split(' ').nth(1).unwrap_or_default().to_owned();
                let parent = got.lines().find_map(|l| l.strip_prefix("traceparent: "));
                let body = if path == "/" { html.as_str() } else { "" };
                if path != "/favicon.ico" {
                    let _ = sent.send((path, parent.unwrap_or("none").to_owned()));
                }
                let answer = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(answer.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    origin
}

/// While it records, Spul also holds responses, and Chrome then never says
/// that one Spul gave has completed.
#[tokio::test]
async fn code_on_demand_that_spul_serves_is_waited_for_while_recording_too() {
    let Some(options) = browser() else { return };
    let html = "<button onclick=\"import('/lazy.js')\">Load</button><p id=out></p>";
    let lazy = "[world.fixtures.lazy]\nmatch = { url = \"http://app.test/lazy.js\" }\n\
                response = { headers = { content-type = \"text/javascript\" }, \
                body = \"document.getElementById('out').textContent = 'Loaded'\" }\n";
    let dir = repo(&(page_fixture("page", "http://app.test/", html) + lazy));
    for record in [false, true] {
        let c = Client::new(dir.path(), options.clone(), record);
        let (s, run) = c.open("@x/app::lazy", "http://app.test/").await;
        let tap =
            json!({"session": s, "intent": "tap", "locator": {"role": "button", "name": "Load"}});
        c.ok(Method::ActPerform, tap).await;
        c.says(&s, "Loaded").await;
        c.ok(Method::SessionEnd, json!({"session": s})).await;
        assert_eq!(c.outcome(&run), RunOutcome::Pass, "recording: {record}");
    }
}

#[tokio::test]
async fn each_request_arrives_with_the_trace_its_event_has() {
    let Some(options) = browser() else { return };
    // Beacons keep going out after their tap has settled: nothing waits for
    // them, and the gate sends them on one at a time.
    let html = r#"<button onclick="for (let i = 0; i < 30; i++) navigator.sendBeacon('/beacon/' + i)">Many</button>
        <button onclick="fetch('/next')">Next</button>
        <button onmouseenter="fetch('/hovered')">Menu</button>
        <div style="height: 3000px"></div><button>Low</button>
        <script>addEventListener('scroll', () => fetch('/scrolled'), {once: true})</script>"#;
    let (sent, mut arrived) = tokio::sync::mpsc::unbounded_channel();
    let origin = heard(html.into(), sent).await;
    let dir = repo("pass_through = [\"127.0.0.1:*\"]\n");
    let c = Client::new(dir.path(), options, false);
    let new = c
        .ok(
            Method::SessionNew,
            json!({"test": "@x/app::traces", "capabilities": ["real_clock", "pass_through"]}),
        )
        .await;
    let (s, run) = (
        new["session"].clone(),
        new["run"].as_str().unwrap().to_owned(),
    );
    c.ok(
        Method::AppOpen,
        json!({"session": s, "url": format!("{origin}/")}),
    )
    .await;
    for (intent, name) in [
        ("tap", "Many"),
        ("tap", "Next"),
        ("hover", "Menu"),
        ("scroll", "Low"),
    ] {
        c.ok(
            Method::ActPerform,
            json!({"session": s, "intent": intent, "locator": {"role": "button", "name": name}}),
        )
        .await;
    }
    let mut parents = std::collections::HashMap::new();
    while parents.len() < 34 {
        let next = tokio::time::timeout(Duration::from_secs(20), arrived.recv()).await;
        let (path, parent) = next
            .unwrap_or_else(|_| panic!("only {parents:?} arrived"))
            .unwrap();
        parents.insert(path, parent);
    }
    c.ok(Method::SessionEnd, json!({"session": s})).await;

    let mut checked = 0;
    let mut hover = Value::Null;
    for e in events(&c, &run).await {
        if e["body"]["intent"] == "hover" {
            hover = e["seq"].to_string().into();
        }
        if e["stream"] != "network" || e["body"]["phase"] != "request" {
            continue;
        }
        let url = e["body"]["url"].as_str().unwrap();
        let Some(parent) = parents.get(url.trim_start_matches(&origin)) else {
            continue;
        };
        let of = &e["origin"];
        let named = format!(
            "00-{}-{}-01",
            of["trace_id"].as_str().unwrap_or("none"),
            of["span_id"].as_str().unwrap_or("none")
        );
        assert_eq!(*parent, named, "{e}");
        if url.ends_with("/hovered") {
            assert_eq!(e["cause"], hover, "a hover's requests name the hover");
        }
        checked += 1;
    }
    assert_eq!(checked, 34);
}

/// A page that sends `requests` (each `[method, path, body]` in JavaScript)
/// one after another, and then says so.
fn sender(requests: &str) -> String {
    format!(
        r#"<p id="out">waiting</p><script>
(async () => {{
  let got = '';
  for (const [method, path, body, headers] of [{requests}]) {{
    got += await (await fetch(path, {{method, body, headers}})).text();
  }}
  document.getElementById('out').textContent = 'Sent ' + got;
}})();
</script>"#
    )
}

/// The repository of [`sender`]'s page, whose test, sends, has a tape of
/// `taped`: each a method, a path, the request's body and its media type.
/// Each answer is its entry's index. `tapes` is the `[world]`'s.
fn sending(requests: &str, tapes: &str, taped: &[(&str, &str, &str, &str)]) -> tempfile::TempDir {
    with_tape(&sender(requests), tapes, taped)
}

/// A page whose test `sends` has a tape of these requests.
fn with_tape(html: &str, tapes: &str, taped: &[(&str, &str, &str, &str)]) -> tempfile::TempDir {
    let page = page_fixture("page", "http://app.test/", html);
    let dir = repo(&format!("{tapes}\n{page}"));
    let entries = taped.iter().enumerate();
    let entries: Vec<_> = entries
        .map(|(at, (method, path, body, kind))| {
            let mut request = json!({"method": method, "url": format!("http://app.test{path}")});
            if !body.is_empty() {
                request["body"] = json!(body);
                request["headers"] = json!({"content-type": kind});
            }
            json!({"request": request, "response": {"status": 200, "body": at.to_string()}})
        })
        .collect();
    let tape = json!({"version": 1, "test": "@x/app::sends", "entries": entries,
                      "recorded_at": "2026-12-20T00:00:00Z"});
    std::fs::create_dir_all(dir.path().join("app/tapes")).unwrap();
    std::fs::write(dir.path().join("app/tapes/sends.json"), tape.to_string()).unwrap();
    dir
}

const JSON: &str = "application/json";
const FORM: &str = "application/x-www-form-urlencoded;charset=UTF-8";
const TEXT: &str = "text/plain;charset=UTF-8";

impl Client {
    /// How each response of the run says its request differs, by path.
    async fn differences(&self, run: &str) -> Vec<(String, String)> {
        let events = self.network(run).await;
        let differ = events.iter().filter_map(|e| {
            let url = e["url"].as_str().unwrap().replace("http://app.test", "");
            Some((url, e["differs"].as_str()?.to_owned()))
        });
        differ.collect()
    }

    fn declared(&self, run: &str) -> Vec<String> {
        let store = spul_timeline::Store::open(&self.timelines).unwrap();
        let declared = store.run_info(run).unwrap().nondeterminism.into_iter();
        declared.filter(|d| d.starts_with("tape ")).collect()
    }
}

#[tokio::test]
async fn a_run_says_how_a_request_differs_from_the_taped_one() {
    let Some(options) = browser() else { return };
    let requests = r#"
      ['PUT', '/quantity', '{"sku":"MUG","quantity":5}'],
      ['PUT', '/order', '{"b":[1,{"c":2.0}],"a":1}'],
      ['POST', '/key', '{"a":1,"b":true}'],
      ['POST', '/lost', '{"a":1}'],
      ['POST', '/form', new URLSearchParams({a: 'x y', b: '2'})],
      ['POST', '/fields', new URLSearchParams({b: '2', a: '1'})],
      ['POST', '/text', 'hello'],
      ['POST', '/blob', new Blob(['{"n":1}'], {type: 'application/json'})],
      ['POST', '/bytes', new Uint8Array([255, 0, 254])],
      ['POST', '/none'],
      ['DELETE', '/both-none'],
      ['POST', '/file', (() => { const f = new FormData(); f.set('a', '1'); return f; })()],
      ['POST', '/self', JSON.stringify({back: location.origin + '/done'})],
      ['GET', '/page']"#;
    let taped = [
        ("PUT", "/quantity", r#"{"sku":"MUG","quantity":1}"#, JSON),
        ("PUT", "/order", r#"{"a":1,"b":[1,{"c":2}]}"#, JSON),
        ("POST", "/key", r#"{"a":1}"#, JSON),
        ("POST", "/lost", r#"{"a":1,"b":{"c":1}}"#, JSON),
        ("POST", "/form", "b=2&a=x%20z", FORM),
        ("POST", "/fields", "a=1&b=2", FORM),
        ("POST", "/text", "goodbye", TEXT),
        ("POST", "/blob", r#"{"n":2}"#, JSON),
        ("POST", "/bytes", "text", ""),
        ("POST", "/none", r#"{"a":1}"#, JSON),
        ("DELETE", "/both-none", "", ""),
        (
            "POST",
            "/file",
            "--x\r\n",
            "multipart/form-data; boundary=x",
        ),
        (
            "POST",
            "/self",
            r#"{"back":"http://127.0.0.1:41733/done"}"#,
            JSON,
        ),
        ("GET", "/page", "", ""),
    ];
    let dir = sending(requests, "", &taped);
    let c = Client::new(dir.path(), options, false);
    let (s, run) = c.open("@x/app::sends", "http://app.test/").await;
    let seen = c.says(&s, "Sent 012345678910111213").await;
    assert_eq!(seen["outcome"], "pass", "{seen}");
    c.ok(Method::SessionEnd, json!({"session": s})).await;

    let expected = [
        ("/quantity", "$.quantity is 5, was 1"),
        ("/key", "$.b is true, was missing"),
        ("/lost", "$.b is missing, was object"),
        ("/form", r#"$.a is "x y", was "x z""#),
        ("/text", "body differs"),
        ("/blob", "$.n is 1, was 2"),
        ("/bytes", "body differs"),
        ("/none", "$ is missing, was object"),
    ];
    let expected = expected.map(|(url, how)| (url.to_owned(), how.to_owned()));
    assert_eq!(c.differences(&run).await, expected);
    assert_eq!(c.outcome(&run), RunOutcome::Pass);
    let once = "tape app/tapes/sends.json answered a request it did not record";
    assert_eq!(c.declared(&run), [once]);
}

#[tokio::test]
async fn a_world_can_fail_a_test_for_a_request_its_tape_did_not_record() {
    let requests = r#"['PUT', '/item', '{"quantity":5,"sent":{"at":2},"card":{"nonce":"b"}}']"#;
    let taped = [(
        "PUT",
        "/item",
        r#"{"quantity":1,"sent":{"at":1},"card":{"nonce":"a"}}"#,
        JSON,
    )];
    for (varies, fails) in [
        (r#""at", "card.nonce""#, true),
        (r#""at", "card.nonce", "quantity""#, false),
    ] {
        let Some(options) = browser() else { return };
        // An override gives one, the table the other.
        let world = format!(
            "tapes = {{ varies = [{varies}] }}\n\
             overrides = [{{ tests = \"*sends\", tapes = {{ requests = \"fail\" }} }}]"
        );
        let dir = sending(requests, &world, &taped);
        let c = Client::new(dir.path(), options, false);
        let (s, run) = c.open("@x/app::sends", "http://app.test/").await;
        let seen = c.says(&s, "Sent 0").await;
        c.ok(Method::SessionEnd, json!({"session": s})).await;
        if fails {
            assert_eq!(seen["outcome"], "fail", "{seen}");
            let detail = seen["detail"].as_str().unwrap();
            let named = "PUT http://app.test/item ($.quantity is 5, was 1)";
            assert!(detail.contains(named), "{detail}");
            assert_eq!(c.outcome(&run), RunOutcome::Fail);
        } else {
            assert_eq!(seen["outcome"], "pass", "{seen}");
            assert_eq!(c.outcome(&run), RunOutcome::Pass);
        }
        assert_eq!(c.declared(&run), [""; 0]);
    }
}

#[tokio::test]
async fn requests_that_come_in_another_order_get_their_own_answers() {
    let Some(options) = browser() else { return };
    let requests = r#"['POST', '/item', '{"n":2}'], ['POST', '/item', '{"n":3}'],
                      ['POST', '/item', '{"n":1}']"#;
    let taped = [
        ("POST", "/item", r#"{"n":1}"#, JSON),
        ("POST", "/item", r#"{"n":2}"#, JSON),
        ("POST", "/item", r#"{"n":4}"#, JSON),
    ];
    let dir = sending(requests, "", &taped);
    let c = Client::new(dir.path(), options, false);
    let (s, run) = c.open("@x/app::sends", "http://app.test/").await;
    // The second is like none of them, so it has the first that is left.
    let seen = c.says(&s, "Sent 102").await;
    assert_eq!(seen["outcome"], "pass", "{seen}");
    let promote = json!({"session": s, "name": "again", "language": "typescript"});
    let refused = c.daemon.call(Method::SessionPromote, promote).await;
    let error = refused.unwrap_err();
    assert_eq!(error.data.kind, ErrorKind::InvalidParams, "{error:?}");
    let named = "POST http://app.test/item ($.n is 3, was 1)";
    assert!(error.message.contains(named), "{error:?}");
    c.ok(Method::SessionEnd, json!({"session": s})).await;
    let item = |how: &str| ("/item".to_owned(), how.to_owned());
    assert_eq!(
        c.differences(&run).await,
        [item("$.n is 3, was 1"), item("$.n is 1, was 4")]
    );
}

#[tokio::test]
async fn a_request_the_page_gives_up_on_at_once_still_says_how_it_differs() {
    let Some(options) = browser() else { return };
    let requests = r#"['POST', '/kept', '{"n":1}']"#;
    let taped = [
        ("POST", "/gone", r#"{"n":1}"#, JSON),
        ("POST", "/kept", r#"{"n":1}"#, JSON),
    ];
    let dir = sending(requests, "", &taped);
    let path = dir.path().join("spul.toml");
    let toml = std::fs::read_to_string(&path).unwrap();
    let gives_up = "let got = ''; const c = new AbortController(); \
                    fetch('/gone', {method: 'POST', body: '[]', signal: c.signal}).catch(() => {}); \
                    c.abort();";
    std::fs::write(&path, toml.replace("let got = '';", gives_up)).unwrap();
    let c = Client::new(dir.path(), options, false);
    let (s, run) = c.open("@x/app::sends", "http://app.test/").await;
    c.says(&s, "Sent 1").await;
    c.ok(Method::SessionEnd, json!({"session": s})).await;
    let events = c.network(&run).await;
    let gone = steps(&events, "error", "http://app.test/gone");
    assert_eq!(gone.len(), 1, "{events:#?}");
    if steps(&events, "request", "http://app.test/gone").is_empty() {
        // Then no gate ever held it, so there was nothing to compare.
        eprintln!("known difference: Chrome sent only the error of a request given up on at once");
        return;
    }
    assert_eq!(gone[0]["differs"], "$ is array, was object");
    assert_eq!(gone[0]["answered_by"]["entry"], 0);
}

#[tokio::test]
async fn a_recorded_body_that_is_not_text_replays_as_the_same() {
    let Some(options) = browser() else { return };
    let page = sender(r#"['POST', '/api/data', new Uint8Array([255, 0, 254])]"#);
    let origin = serve(page).await;
    let dir = repo("");
    let c = Client::new(dir.path(), options, true);
    let (s, _) = c.open("@x/app::sends", &format!("{origin}/")).await;
    c.says(&s, r#"Sent {"value":7}"#).await;
    c.ok(Method::SessionEnd, json!({"session": s})).await;
    let tape = std::fs::read_to_string(dir.path().join("app/tapes/sends.json")).unwrap();
    let tape: Tape = serde_json::from_str(&tape).unwrap();
    let sent = &tape.entries[1].request;
    assert_eq!(sent.body.as_deref(), Some("/wD+"));
    assert_eq!(sent.encoding, Some(BodyEncoding::Base64));

    let c = Client::new(dir.path(), browser().unwrap(), false);
    let (s, run) = c.open("@x/app::sends", "http://app.test/").await;
    c.says(&s, r#"Sent {"value":7}"#).await;
    c.ok(Method::SessionEnd, json!({"session": s})).await;
    assert_eq!(c.differences(&run).await, []);
    assert_eq!(c.outcome(&run), RunOutcome::Pass);
}

#[tokio::test]
async fn a_snapshot_s_build_follows_the_world_of_the_test_its_tape_is_named_after() {
    for (tests, outcome) in [
        ("@x/app::snapshot one", RunOutcome::Fail),
        ("@x/app::sends", RunOutcome::Pass),
    ] {
        let Some(options) = browser() else { return };
        let world = format!(
            "snapshots = {{ one = {{ setup = \"app/one.ts#one\" }} }}\n\
             overrides = [{{ tests = \"@x/app::sends\", snapshot = \"one\" }}, \
                          {{ tests = \"{tests}\", tapes = {{ requests = \"fail\" }} }}]"
        );
        let requests = r#"['POST', '/item', '{"n":2}']"#;
        let dir = sending(requests, &world, &[("POST", "/item", r#"{"n":1}"#, JSON)]);
        std::fs::write(dir.path().join("app/one.ts"), "export function one() {}").unwrap();
        let tapes = dir.path().join("app/tapes");
        std::fs::rename(tapes.join("sends.json"), tapes.join("snapshot-one.json")).unwrap();
        let c = Client::new(dir.path(), options, false);
        let (s, run) = c.open("@x/app::sends", "http://app.test/").await;
        c.says(&s, "Sent 0").await;
        c.ok(Method::SessionEnd, json!({"session": s})).await;
        assert_eq!(c.outcome(&run), outcome, "{tests}");
    }
}

/// A form without JavaScript: its request is for the next page. The gate
/// compares its body with the taped one, and the page becomes the answer.
#[tokio::test]
async fn a_form_the_page_posts_itself_is_answered_with_its_body_read() {
    let Some(options) = browser() else { return };
    let form = r#"<form method="post" action="/save"><input name="q" value="a b">
<button>Save</button></form>"#;
    let dir = repo(&page_fixture("form", "http://app.test/", form));
    let saved = json!({"status": 200, "headers": {"content-type": "text/html"},
        "body": "<p>Saved</p>"});
    let request = json!({"method": "POST", "url": "http://app.test/save",
        "headers": {"content-type": FORM}, "body": "q=b"});
    let entries = [json!({"request": request, "response": saved})];
    let tape = json!({"version": 1, "test": "@x/app::sends", "entries": entries,
        "recorded_at": "2026-01-01T00:00:00Z"});
    std::fs::create_dir_all(dir.path().join("app/tapes")).unwrap();
    std::fs::write(dir.path().join("app/tapes/sends.json"), tape.to_string()).unwrap();
    let c = Client::new(dir.path(), options, false);
    let (s, run) = c.open("@x/app::sends", "http://app.test/").await;
    let tap = json!({"session": s, "intent": "tap", "locator": {"role": "button", "name": "Save"}});
    let tapped = c.ok(Method::ActPerform, tap).await;
    assert_eq!(tapped["outcome"], "pass", "{tapped}");
    let seen = c.says(&s, "Saved").await;
    assert_eq!(seen["outcome"], "pass", "{seen}");
    c.ok(Method::SessionEnd, json!({"session": s})).await;
    let differs = ("/save".to_owned(), r#"$.q is "a b", was "b""#.to_owned());
    assert_eq!(c.differences(&run).await, [differs]);
    assert_eq!(c.outcome(&run), RunOutcome::Pass);
}

/// Chrome follows a redirect now and then without letting the gate hold the
/// next request. For a redirect to another origin that is about every second
/// time. The page gets the gate's answer all the same, and nobody can tell
/// from the run which ones it were.
#[tokio::test]
async fn a_redirect_the_browser_follows_past_the_gate_is_answered_as_any_other() {
    let Some(options) = browser() else { return };
    let firefox = options.browser == BrowserKind::Firefox;
    let html = r#"<button onclick="load()">Load</button><p id="out">Not loaded</p><script>
async function load() {
  let got = '';
  for (let i = 0; i < 8; i++) {
    try { got += await (await fetch('/moved')).text(); } catch { got += 'failed'; }
  }
  document.getElementById('out').textContent = got;
}
</script>"#;
    let answer = |name: &str, url: &str, response: &str| {
        format!(
            "[world.fixtures.{name}]\nmatch = {{ url = {url:?} }}\n\
             response = {{ {response} }}\n"
        )
    };
    let world = page_fixture("page", "http://app.test/", html)
        + &answer(
            "moved",
            "http://app.test/moved",
            "status = 302, headers = { location = \"http://new.test/a/../b{1}\", \
             access-control-allow-origin = \"*\" }",
        )
        + &answer(
            "new",
            "http://new.test/b*",
            "headers = { access-control-allow-origin = \"*\", \
             cache-control = \"max-age=3600\", \
             content-type = \"text/plain; charset=utf-8\" }, body = \"ok\"",
        );
    let repo = repo(&world);
    let c = Client::new(repo.path(), options, false);
    let (s, run) = c.open("@x/app::loads", "http://app.test/").await;
    let tap = json!({"session": s, "intent": "tap", "locator": {"role": "button", "name": "Load"}});
    let tapped = c.ok(Method::ActPerform, tap).await;
    assert_eq!(tapped["outcome"], "pass", "{tapped}");
    let all = "ok".repeat(8);
    let check = json!({"session": s, "locator": {"role": "text", "name": all}, "expect": {"visible": true}});
    let checked = c.ok(Method::AssertState, check).await;
    assert_eq!(checked["outcome"], "pass", "{checked}");
    c.ok(Method::SessionEnd, json!({"session": s})).await;
    assert_eq!(c.outcome(&run), RunOutcome::Pass);
    let events = c.network(&run).await;
    let told: Vec<Value> = events
        .iter()
        .filter(|e| e["url"] != "http://app.test/")
        .map(|e| {
            json!([
                e["phase"],
                e["redirect_count"],
                e["url"],
                e["status"],
                e["mime_type"],
                e["answered_by"]["name"]
            ])
        })
        .collect();
    eprintln!("{} caught", spul_browser::counts::caught_redirects());
    let mut each = vec![
        json!(["request", 0, "http://app.test/moved", null, null, null]),
        json!(["response", 0, "http://app.test/moved", 302, "", "moved"]),
        json!(["request", 1, "http://new.test/b%7B1%7D", null, null, null]),
        json!([
            "response",
            1,
            "http://new.test/b%7B1%7D",
            200,
            "text/plain",
            "new"
        ]),
    ];
    // Firefox tells of no response for a redirect that Spul gives:
    // https://bugzilla.mozilla.org/show_bug.cgi?id=2087477. Once it does,
    // this fails: take the line out then.
    if firefox {
        each.remove(1);
        // It also gives a response's type with its parameters.
        each[2][4] = json!("text/plain;charset=utf-8");
    }
    let all: Vec<Value> = each.iter().cycle().take(8 * each.len()).cloned().collect();
    assert_eq!(told, all);
}

/// A link that opens a tab with no link back to its page. Chrome answers
/// nothing more after it before version 160: then the tap says so, soon, and
/// the next session gets another browser.
#[tokio::test]
async fn a_link_that_opens_a_new_tab_never_hangs() {
    let Some(options) = browser() else { return };
    let html = r#"<a href="/help" target="_blank">Help</a>"#;
    let world = page_fixture("page", "http://app.test/", html)
        + &page_fixture("help", "http://app.test/help", "Opened");
    let repo = repo(&world);
    let c = Client::new(repo.path(), options, false);
    let (s, run) = c.open("@x/app::opens a tab", "http://app.test/").await;
    let locator = json!({"role": "link", "name": "Help"});
    let tap = json!({"session": s, "intent": "tap", "locator": locator});
    let tapped = tokio::time::timeout(
        Duration::from_secs(40),
        c.daemon.call(Method::ActPerform, tap),
    )
    .await
    .expect("the tap hangs");
    let answers = match tapped {
        Ok(tapped) => {
            assert_eq!(tapped["outcome"], "pass", "{tapped}");
            true
        }
        // Take this out once no Chrome before 160 runs these.
        Err(e) => {
            assert_eq!(e.data.kind, ErrorKind::ToolError, "{e:?}");
            assert!(e.message.contains("160 or later"), "{e:?}");
            false
        }
    };
    let _ = tokio::time::timeout(
        Duration::from_secs(40),
        c.daemon.call(Method::SessionEnd, json!({"session": s})),
    )
    .await
    .expect("ending the session hangs");
    if answers {
        assert_eq!(c.outcome(&run), RunOutcome::Pass);
    }
    let next = tokio::time::timeout(
        Duration::from_secs(40),
        c.open("@x/app::comes next", "http://app.test/"),
    );
    let (s, _) = next.await.expect("the next session hangs");
    c.ok(Method::SessionEnd, json!({"session": s})).await;
}

/// A page that does what `before` says, and then asks for `/first` and `/second` at once, twenty times over, and
/// gives up on the second once `then` has run, which the answer to the first
/// sets off. It shows how often the second's answer came all the same.
fn gives_up(before: &str, ask: &str, then: &str) -> String {
    format!(
        r#"<p id="out">waiting</p><script>
const ask = {ask};
const then = {then};
(async () => {{
  {before};
  let came = 0;
  for (let i = 0; i < 20; i++) {{
    const second = new AbortController();
    const first = ask('/first').then(() => then(() => second.abort()));
    const got = fetch('/second', {{ signal: second.signal }}).then((r) => r.json());
    await got.then(() => came++, () => {{}});
    await first;
  }}
  document.getElementById('out').textContent = `Came ${{came}} times`;
}})();
</script>"#
    )
}

const BY_FETCH: &str = "(url) => fetch(url).then((r) => r.json())";
/// As an effect does that React runs twice: it gives up on the first request
/// at once, and Chrome may tell of that one only then.
const TWICE: &str = "for (let i = 0; i < 5; i++) {
  const once = new AbortController();
  fetch('/first', { signal: once.signal }).catch(() => {});
  once.abort();
  await fetch('/first').then((r) => r.json());
}";
const BY_XHR: &str = "(url) => new Promise((done) => {
  const xhr = new XMLHttpRequest();
  xhr.open('GET', url);
  xhr.onload = () => done(JSON.parse(xhr.response));
  xhr.send();
})";
/// As a bundler gets the code of a page that is shown next.
const BY_SCRIPT: &str = "(url) => new Promise((done) => {
  const script = document.createElement('script');
  script.src = `${url}.js`;
  script.onload = done;
  document.head.append(script);
})";
const AT_ONCE: &str = "(run) => run()";
/// As React does it: one task draws, and a later one runs the effects.
const IN_AN_EFFECT: &str = "(run) => new Promise((done) => {
  const { port1, port2 } = new MessageChannel();
  let tasks = 0;
  port1.onmessage = () => {
    // Some milliseconds of work: the clock stands still.
    for (let i = 0; i < 5e6; i++) window.drawn = i;
    if (++tasks < 3) port2.postMessage(null);
    else done(run());
  };
  port2.postMessage(null);
})";

/// As a library does it that gathers what it has to say in a timer due now.
const IN_A_TIMER: &str = "(run) => new Promise((done) => {
  setTimeout(() => setTimeout(() => done(run()), 0), 0);
})";
/// It gives up on a request before it makes it, and then makes one like it.
const NEVER_MADE: &str = "fetch('/first', { signal: AbortSignal.abort() }).catch(() => {})";

/// Two requests are under way, and the page gives up on the second because of
/// the answer to the first. Whether the second's answer was ready by then is
/// chance, so it never comes.
#[tokio::test]
async fn a_page_acts_on_one_answer_before_it_is_given_the_next() {
    let Some(options) = browser() else { return };
    let pages = [
        ("fetch", gives_up("", BY_FETCH, AT_ONCE)),
        ("effect", gives_up("", BY_FETCH, IN_AN_EFFECT)),
        ("twice", gives_up(TWICE, BY_FETCH, IN_AN_EFFECT)),
        ("never", gives_up(NEVER_MADE, BY_FETCH, IN_AN_EFFECT)),
        ("xhr", gives_up("", BY_XHR, AT_ONCE)),
        ("timer", gives_up("", BY_FETCH, IN_A_TIMER)),
        ("script", gives_up("", BY_SCRIPT, AT_ONCE)),
        ("code", gives_up("", BY_SCRIPT, IN_AN_EFFECT)),
    ];
    let mut world = String::new();
    for (name, html) in &pages {
        let url = format!("http://app.test/{name}");
        world.push_str(&page_fixture(name, &url, html));
    }
    for name in ["first", "second"] {
        world.push_str(&format!(
            "[world.fixtures.{name}]\nmatch = {{ url = \"http://app.test/{name}\" }}\n\
             response = {{ json = {{ value = 1 }} }}\n"
        ));
    }
    world.push_str(
        "[world.fixtures.first_js]\nmatch = { url = \"http://app.test/first.js\" }\n\
         response = { headers = { content-type = \"text/javascript\" }, body = \"0\" }\n",
    );
    let dir = repo(&world);
    // Only a virtual clock says that a timer is due now.
    let virtual_clock = format!("[world]\nclock = {{ mode = \"virtual\" }}\n{world}");
    std::fs::write(dir.path().join("spul.toml"), virtual_clock).unwrap();
    let c = Client::new(dir.path(), options, false);
    let mut wrong = Vec::new();
    for (name, _) in &pages {
        let url = format!("http://app.test/{name}");
        let (s, run) = c.open(&format!("npm:@x/app::{name}"), &url).await;
        let tree = c.ok(Method::TreeGet, json!({"session": s})).await;
        let seconds = c.network(&run).await;
        let answers = seconds.iter().filter(|e| {
            e["phase"] == "response" && e["url"].as_str().is_some_and(|u| u.ends_with("/second"))
        });
        let answers = answers.count();
        if answers > 0 || !tree.to_string().contains("Came 0 times") {
            wrong.push(format!("{name}: {answers} answers, {tree}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A browser hands an answer to the page a few kilobytes at a time, and how
/// many a page finds when it looks is chance. In Firefox a quarter of these
/// come whole by themselves. What a page does with a part can differ from what
/// it does with the whole: React shows the rest of a page 300 ms later.
#[tokio::test]
async fn a_page_reads_an_answer_in_one_part() {
    let Some(options) = browser() else { return };
    let html = r#"<p id="out">waiting</p><script>
const sizes = async (stream) => {
  const reader = stream.getReader(), parts = [];
  for (let r; !(r = await reader.read()).done; ) parts.push(r.value.length);
  return parts.join('+');
};
const ways = [
  sizes,
  (stream) => sizes(stream.pipeThrough(new TextDecoderStream())),
  (stream) => sizes(stream.tee()[0]),
];
(async () => {
  const seen = new Set();
  for (let i = 0; i < 60; i++) seen.add(await ways[i % 3]((await fetch('/data')).body));
  document.getElementById('out').textContent = `Came as ${[...seen].join(' or ')}`;
})();
</script>"#;
    let world = format!(
        "{}[world.fixtures.data]\nmatch = {{ url = \"http://app.test/data\" }}\n\
         response = {{ body = \"{}\" }}\n",
        page_fixture("page", "http://app.test/page", html),
        "x".repeat(100_000),
    );
    let dir = repo(&world);
    let c = Client::new(dir.path(), options, false);
    let (s, _) = c.open("npm:@x/app::parts", "http://app.test/page").await;
    let tree = c.ok(Method::TreeGet, json!({"session": s})).await;
    assert!(tree.to_string().contains("Came as 100000\""), "{tree}");
}

/// An answer from outside can be a stream that goes on, such as a chat's. The
/// page shows it as it comes, and settles once it is over.
#[tokio::test]
async fn a_stream_from_outside_that_never_pauses_is_waited_for() {
    let Some(options) = browser() else { return };
    let html = r#"<p id="out">waiting</p><script>
(async () => {
  const reader = (await fetch('/talk', { method: 'POST' })).body.getReader();
  let words = 0, parts = 0;
  for (let r; !(r = await reader.read()).done; parts++) words += r.value.length / 5;
  document.getElementById('out').textContent = `${words} words, ${parts > 1 ? 'as they came' : 'at once'}`;
})();
</script>"#;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let read = stream.read(&mut buf).await.unwrap_or(0);
                let asks = String::from_utf8_lossy(&buf[..read]).into_owned();
                let head = |kind: &str| {
                    format!("HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\nconnection: close\r\n\r\n")
                };
                if !asks.starts_with("POST /talk") {
                    let page = head("text/html") + html;
                    let _ = stream.write_all(page.as_bytes()).await;
                    return;
                }
                let _ = stream.write_all(head("text/plain").as_bytes()).await;
                // Thinks first, for less time than makes a stream silent.
                tokio::time::sleep(Duration::from_millis(1500)).await;
                for _ in 0..20 {
                    let _ = stream.write_all(b"word ").await;
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            });
        }
    });
    let dir = repo("pass_through = [\"127.0.0.1:*\"]\n");
    let c = Client::new(dir.path(), options, false);
    let started = c
        .ok(
            Method::SessionNew,
            json!({"test": "@x/app::talk", "capabilities": ["real_clock", "pass_through"]}),
        )
        .await;
    let s = started["session"].as_str().unwrap().to_owned();
    c.ok(Method::AppOpen, json!({"session": s, "url": url}))
        .await;
    let tree = c.ok(Method::TreeGet, json!({"session": s})).await;
    assert!(
        tree.to_string().contains("20 words, as they came"),
        "{tree}"
    );
}

/// The page takes the answers it only looks at the status of, those of two
/// requests that are alike, one it copies, and those of a frame; what a worker
/// asks for, no probe sees. There are five of each kind: if Spul waited in vain
/// for one kind, that would take five seconds.
#[tokio::test]
async fn an_answer_goes_as_soon_as_the_page_has_done_with_the_one_before() {
    let Some(options) = browser() else { return };
    let html = r#"<p id="out">waiting</p><iframe src="/frame"></iframe><script>
const worker = new Worker(URL.createObjectURL(new Blob([`onmessage = async ({ data }) => {
  await fetch('http://app.test/value?worker' + data).catch(() => {});
  postMessage(data);
}`])));
(async () => {
  const from = performance.now();
  const asks = [];
  for (let i = 0; i < 5; i++) {
    asks.push(fetch('/value?status' + i).then((r) => r.ok));
    asks.push(fetch('/value').then((r) => r.json()));
    asks.push(fetch('/value?copy' + i).then((r) => r.clone().json()));
    asks.push(fetch('/none?' + i).then((r) => r.status));
  }
  await Promise.all(asks);
  // One at a time, and after the rest: a worker that is silent for two seconds
  // is waited for no longer.
  for (let i = 0; i < 5; i++) {
    const said = new Promise((done) => (worker.onmessage = done));
    worker.postMessage(i);
    await said;
  }
  const took = performance.now() - from;
  document.getElementById('out').textContent = took < 4000 ? 'Quick' : `Took ${took} ms`;
})();
</script>"#;
    let frame = "<script>for (let i = 0; i < 5; i++) fetch('/value?frame' + i);</script>";
    let mut world = page_fixture("page", "http://app.test/", html);
    world.push_str(&page_fixture("frame", "http://app.test/frame", frame));
    world.push_str(
        "[world.fixtures.value]\nmatch = { url = \"http://app.test/value*\" }\n\
         response = { headers = { access-control-allow-origin = \"*\" }, json = { value = 1 } }\n\
         [world.fixtures.none]\nmatch = { url = \"http://app.test/none*\" }\n\
         response = { status = 404, body = \"\" }\n",
    );
    let dir = repo(&world);
    let c = Client::new(dir.path(), options, false);
    let (s, _) = c.open("npm:@x/app::quick", "http://app.test/").await;
    c.is_quick(&s).await;
}

/// A page that a synchronous request holds up cannot say that it has taken the
/// answers before that one. Firefox still says that they have arrived, so Spul
/// waits for the page's word once. Chrome says nothing until the page goes on,
/// so Spul waits its second for each of the six.
#[tokio::test]
async fn a_page_that_is_held_up_costs_no_more_waits_than_it_has_to() {
    let Some(options) = browser() else { return };
    let firefox = options.browser == BrowserKind::Firefox;
    let html = r#"<p id="out">waiting</p><script>
const from = performance.now();
const asks = [];
for (let i = 0; i < 6; i++) asks.push(fetch('/value?' + i).then((r) => r.json()));
const xhr = new XMLHttpRequest();
xhr.open('GET', '/value?now', false);
xhr.send();
Promise.all(asks).then(() => {
  const took = performance.now() - from;
  document.getElementById('out').textContent = took < LIMIT ? 'Quick' : `Took ${took} ms`;
});
</script>"#
        .replace("LIMIT", if firefox { "4000" } else { "9000" });
    let mut world = page_fixture("page", "http://app.test/", &html);
    world.push_str(
        "[world.fixtures.value]\nmatch = { url = \"http://app.test/value*\" }\n\
         response = { json = { value = 1 } }\n",
    );
    let dir = repo(&world);
    let c = Client::new(dir.path(), options, false);
    let (s, _) = c.open("npm:@x/app::held-up", "http://app.test/").await;
    c.is_quick(&s).await;
}

/// A script can wait for what the gate answers only after it: a module for its
/// imports, one in the page's text for the style sheet before it. Others never
/// run, are asked for twice or come from a preload. If Spul waited in vain for
/// one kind, each time would take the gate's `RESPONSE_GRACE`, a second. Most
/// have to be quicker, as a busy machine can hold up any one of them.
#[tokio::test]
async fn no_kind_of_script_holds_up_the_answers_after_it() {
    let Some(options) = browser() else { return };
    let html = r#"<p id="out">waiting</p><link rel="stylesheet" href="/code/a.css">
<script src="/code/a.js"></script><script src="/code/b.js" defer></script>
<script src="/code/c.js" async></script>
<script type="module" src="/imports/0-1.js"></script><script type="module" src="/imports/0-2.js"></script>
<script type="module" src="/imports/0-3.js"></script><script>
const add = (props, parent = document.head) => new Promise((done) => {
  const script = Object.assign(document.createElement('script'), props);
  script.onload = script.onerror = () => done(script);
  parent.append(script);
});
const kinds = {
  plain: (i) => add({ src: `/code/plain.js?${i}` }),
  ordered: (i) => Promise.all([1, 2].map((n) => add({ src: `/code/o.js?${i}-${n}`, async: false }))),
  module: (i) => add({ src: `/imports/module-${i}.js`, type: 'module' }),
  import: (i) => import(`/imports/import-${i}.js`),
  failed: (i) => add({ src: `/none?${i}` }),
  alike: (i) => Promise.all([add({ src: `/code/alike.js?${i}` }), add({ src: `/code/alike.js?${i}` })]),
  moved: async (i) => document.body.append(await add({ src: `/code/moved.js?${i}` })),
  removed: (i) => { const over = add({ src: `/code/removed.js?${i}` }); document.head.lastChild.remove(); return over; },
  unknown: (i) => { add({ src: `/code/unknown.js?${i}`, type: 'text/template' }); },
  // Neither of these two runs, or is asked for, until the page makes it anew.
  inert: (i) => {
    const box = document.createElement('div');
    document.body.append(box);
    box.innerHTML = `<script async src="/code/inert.js?${i}"><\/script>`;
    return add({ src: box.firstChild.src });
  },
  cloned: async (i) => {
    const ran = await add({ src: `/code/cloned.js?${i}` });
    document.head.append(ran.cloneNode());
    await new Promise((done) => setTimeout(done, 0));
    return add({ src: ran.src });
  },
  preloaded: (i) => {
    const link = Object.assign(document.createElement('link'), { rel: 'preload', as: 'script', href: `/code/pre.js?${i}` });
    document.head.append(link);
    return add({ src: link.href });
  },
};
addEventListener('load', async () => {
  const slow = [];
  for (const [kind, run] of Object.entries(kinds)) {
    const took = [];
    for (let i = 1; i <= 5; i++) {
      const from = performance.now();
      await Promise.all([run(i), fetch(`/value?${kind}${i}`).then((r) => r.json())]);
      took.push(performance.now() - from);
    }
    if (took.toSorted((a, b) => a - b)[2] > 900) slow.push(`${kind} took ${took.join(', ')} ms`);
  }
  document.getElementById('out').textContent = slow.join(', ') || 'Quick';
});
</script>"#;
    let mut world = page_fixture("page", "http://app.test/", html);
    for (name, url, response) in [
        ("value", "/value*", "json = { value = 1 }"),
        ("none", "/none*", "status = 404"),
        (
            "css",
            "/code/a.css",
            "headers = { content-type = \"text/css\" }, body = \"p { color: red }\"",
        ),
        (
            "js",
            "/code/*",
            "headers = { content-type = \"text/javascript\" }, body = \"0\"",
        ),
    ] {
        world.push_str(&format!(
            "[world.fixtures.{name}]\nmatch = {{ url = \"http://app.test{url}\" }}\n\
             response = {{ {response} }}\n"
        ));
    }
    // Each needs a file of its own, which the gate answers after it.
    let one_each =
        ["0", "module", "import"].map(|kind| (1..=5).map(move |i| format!("{kind}-{i}")));
    for name in one_each.into_iter().flatten() {
        world.push_str(&format!(
            "[world.fixtures.imports_{name}]\nmatch = {{ url = \"http://app.test/imports/{name}.js\" }}\n\
             response = {{ headers = {{ content-type = \"text/javascript\" }}, \
             body = \"import '/code/needed-{name}.js';\" }}\n"
        ));
    }
    let dir = repo(&world);
    let c = Client::new(dir.path(), options, false);
    let (s, _) = c.open("npm:@x/app::scripts", "http://app.test/").await;
    c.is_quick(&s).await;
}

#[tokio::test]
async fn a_tape_with_a_redacted_url_answers_the_request_it_was_recorded_from() {
    let Some(options) = browser() else { return };
    let origin = serve(page("/api/data?token=hidden")).await;
    let dir = repo("[world.redact]\nquery = [\"token\"]\n");
    let c = Client::new(dir.path(), options, true);
    let (s, _) = c.open("@x/app::shows data", &format!("{origin}/")).await;
    // Answered with a page, which is no JSON.
    assert_eq!(c.says(&s, "Failed").await["outcome"], "pass");
    c.ok(Method::SessionEnd, json!({"session": s})).await;
    let tape = std::fs::read_to_string(dir.path().join("app/tapes/shows-data.json")).unwrap();
    assert!(
        tape.contains("{app}/api/data?token=spul:redacted"),
        "{tape}"
    );

    let c = Client::new(dir.path(), browser().unwrap(), false);
    let (s, run) = c
        .open("@x/app::shows data", "http://replayed.test:8123/")
        .await;
    c.ok(Method::SessionEnd, json!({"session": s})).await;
    assert_eq!(c.outcome(&run), RunOutcome::Pass);
    let urls = c.network(&run).await;
    let urls: Vec<_> = urls.iter().filter_map(|e| e["url"].as_str()).collect();
    let data = "http://replayed.test:8123/api/data?token=spul:redacted";
    assert!(urls.contains(&data), "{urls:?}");
}

#[tokio::test]
async fn what_a_page_sends_is_kept_without_what_the_world_redacts() {
    let Some(options) = browser() else { return };
    let html = r#"<form action="/done?token=hidden" method="post"><input name="user[password]" value="word">
<input name="colour" value="red"><button>Save</button></form><button onclick="order()">Send</button>
<p id="out">waiting</p><script>
const order = async () => {
  const body = JSON.stringify({ newPassword: 'word', card: 1, lines: [1] });
  await fetch('/api/order', { method: 'POST', body });
  out.textContent = 'Sent';
};</script>"#;
    let dir = repo(&format!(
        "[world.redact]\nquery = [\"token\"]\nfields = [\"card\"]\n{}{}\
         [world.fixtures.order]\nmatch = {{ url = \"http://app.test/api/order\" }}\n\
         response = {{ body = \"ok\" }}\n",
        page_fixture("page", "http://app.test/", html),
        page_fixture("done", "http://app.test/done*", "<p>Done</p>"),
    ));
    let c = Client::new(dir.path(), options, false);
    let (s, run) = c.open("@x/app::sends", "http://app.test/").await;
    for (button, says) in [("Send", "Sent"), ("Save", "Done")] {
        let locator = json!({"role": "button", "name": button});
        let tap = json!({"session": s, "intent": "tap", "locator": locator});
        c.ok(Method::ActPerform, tap).await;
        assert_eq!(c.says(&s, says).await["outcome"], "pass");
    }
    let posts = json!({"run": run, "method": "POST"});
    let listed = c.ok(Method::RequestList, posts.clone()).await;
    c.ok(Method::SessionEnd, json!({"session": s})).await;
    let kept = c.ok(Method::RequestList, posts).await;
    // The test reads what was sent, and the run does not have it. A password
    // needs no setting.
    let hidden = "spul:redacted";
    for (listed, word, card) in [(listed, "word", json!(1)), (kept, hidden, json!(hidden))] {
        let said = &listed["requests"];
        let order = json!({"newPassword": word, "card": card, "lines": [1]});
        assert_eq!(said[0]["json"], order, "{listed:#}");
        let form = format!("user%5Bpassword%5D={word}&colour=red");
        assert_eq!(said[1]["text"], form, "{listed:#}");
        assert_eq!(said[1]["url"], "http://app.test/done?token=spul:redacted");
    }
}

/// Chrome asks for a page's icon some time after the page has loaded, so one
/// run would have the request and the next not. What the page's own code
/// fetches from there is recorded.
#[tokio::test]
async fn the_icon_that_a_page_names_is_the_browsers_to_ask_for() {
    let Some(options) = browser() else { return };
    let html = "<link rel=icon href=/icon.svg>\
        <button onclick=\"fetch('/icon.svg').catch(() => {})\">Load</button>";
    let icon = "[world.fixtures.icon]\nmatch = { url = \"http://app.test/icon.svg\" }\n\
                response = { headers = { content-type = \"image/svg+xml\" }, body = \"<svg/>\" }\n";
    // Nothing answers the second one's, which is no failure of the app.
    for (more, taps) in [(icon, 1), ("", 0)] {
        let dir = repo(&(page_fixture("page", "http://app.test/", html) + more));
        let c = Client::new(dir.path(), options.clone(), false);
        for waits in [0, 1] {
            let (s, run) = c.open("@x/app::icon", "http://app.test/").await;
            // Nothing says when the browser has asked.
            tokio::time::sleep(Duration::from_secs(waits)).await;
            for _ in 0..taps {
                let tap = json!({
                    "session": s, "intent": "tap",
                    "locator": {"role": "button", "name": "Load"},
                });
                c.ok(Method::ActPerform, tap).await;
            }
            c.ok(Method::SessionEnd, json!({"session": s})).await;
            let network = c.network(&run).await;
            let asked = network.iter().filter(|e| {
                e["phase"] == "request" && e["url"].as_str().unwrap().ends_with("/icon.svg")
            });
            assert_eq!(asked.count(), taps, "after {waits} s: {network:?}");
            assert_eq!(c.outcome(&run), RunOutcome::Pass);
        }
    }
}

/// A tape has one answer for each time the page asked.
#[tokio::test]
async fn the_browsers_request_for_an_icon_leaves_the_tape_to_the_page() {
    let Some(options) = browser() else { return };
    let html = "<link rel=icon href=/icon.svg><p id=out></p><button onclick=\"\
        fetch('/icon.svg').then((r) => r.text()).then((text) => out.textContent = 'Got ' + text)\
        \">Load</button>";
    let dir = with_tape(html, "", &[("GET", "/icon.svg", "", "")]);
    let c = Client::new(dir.path(), options, false);
    let (s, run) = c.open("@x/app::sends", "http://app.test/").await;
    // Nothing says when the browser has asked.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let load =
        json!({"session": s, "intent": "tap", "locator": {"role": "button", "name": "Load"}});
    c.ok(Method::ActPerform, load).await;
    assert_eq!(c.says(&s, "Got 0").await["outcome"], "pass");
    c.ok(Method::SessionEnd, json!({"session": s})).await;
    assert_eq!(c.outcome(&run), RunOutcome::Pass);
}
