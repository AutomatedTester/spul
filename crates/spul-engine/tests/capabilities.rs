//! What a session may do beyond driving its app, as the wired engine
//! enforces it (spec/agents.md, "Capabilities"), and where it writes a
//! promoted test.
//!
//! The pass-through test needs chromedriver and a Chrome of the same
//! major version (`SPUL_CHROMEDRIVER`, `SPUL_CHROME`,
//! `SPUL_CHROME_ARGS`). Without them it says so and passes, unless
//! `SPUL_REQUIRE_BROWSER` is set, as in CI. The others start no browser.

use std::{path::Path, time::Duration};

use serde_json::{json, Value};
use spul_browser::chromium::LaunchOptions;
use spul_build::driver::Driver;
use spul_daemon::{
    engine::{Engine, ForkPoint, Session},
    Daemon, Dispatch,
};
use spul_engine::Wired;
use spul_protocol::protocol::{
    Capability, Error, ErrorKind, Method, SessionPromoteParams, TestLanguage,
};
use tokio::{io::AsyncWriteExt, net::TcpListener};

/// A workspace with one npm package, `@x/app` in `app/`, and `toml` as
/// its spul.toml.
fn repo(toml: &str) -> tempfile::TempDir {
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
    write("spul.toml", toml);
    dir
}

const VIRTUAL: &str = "[world]\n";
const REAL: &str = "[world]\nclock = { mode = \"real\" }\n";

fn engine(dir: &Path, browser: Option<LaunchOptions>) -> Wired {
    Wired::new(Driver::new(dir), dir.join("timelines"))
        .unwrap()
        .with_browser(browser)
}

async fn new_session(daemon: &Daemon, params: Value) -> Result<Value, Error> {
    tokio::time::timeout(
        Duration::from_secs(60),
        daemon.call(Method::SessionNew, params),
    )
    .await
    .expect("timed out")
}

#[track_caller]
fn denied(e: &Error, needed: &str) {
    denied_all(e, &[needed]);
}

#[track_caller]
fn denied_all(e: &Error, needed: &[&str]) {
    assert_eq!(e.data.kind, ErrorKind::CapabilityDenied, "{e:?}");
    let choices: Vec<&str> = e
        .data
        .choices
        .iter()
        .flatten()
        .map(|c| c.value.as_str())
        .collect();
    assert_eq!(choices, needed, "{e:?}");
}

#[tokio::test]
async fn a_world_on_a_real_clock_needs_real_clock() {
    let dir = repo(REAL);
    let daemon = Daemon::new(engine(dir.path(), None));
    let e = new_session(&daemon, json!({"capabilities": ["promote"]}))
        .await
        .unwrap_err();
    denied(&e, "real_clock");
    assert!(e.message.contains("real clock"), "{}", e.message);
}

#[tokio::test]
async fn no_world_at_all_runs_on_a_real_clock_and_the_real_network() {
    let dir = repo("");
    let daemon = Daemon::new(engine(dir.path(), None));
    let e = new_session(&daemon, json!({"capabilities": []}))
        .await
        .unwrap_err();
    denied_all(&e, &["pass_through", "real_clock"]);
    assert!(e.message.contains("no [world]"), "{}", e.message);
    // The real clock alone is not enough: every request still goes to the
    // real network.
    let e = new_session(&daemon, json!({"capabilities": ["real_clock"]}))
        .await
        .unwrap_err();
    denied(&e, "pass_through");
    assert!(e.message.contains("no [world]"), "{}", e.message);
    // Granted both, it gets past the check to the browser it lacks.
    let e = new_session(
        &daemon,
        json!({"capabilities": ["pass_through", "real_clock"]}),
    )
    .await
    .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::ToolError, "{e:?}");
}

#[tokio::test]
async fn a_virtual_clock_needs_no_capability() {
    // Past the capability check, the session needs a browser this engine
    // was not given: Spul's failure, not a denial.
    let dir = repo(VIRTUAL);
    let daemon = Daemon::new(engine(dir.path(), None));
    let e = new_session(&daemon, json!({"capabilities": []}))
        .await
        .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::ToolError, "{e:?}");
}

#[tokio::test]
async fn an_open_network_needs_pass_through() {
    // Every request of an open world goes to the real network.
    let dir = repo("[world]\nnetwork = \"open\"\n");
    let daemon = Daemon::new(engine(dir.path(), None));
    let e = new_session(&daemon, json!({"capabilities": ["real_clock", "record"]}))
        .await
        .unwrap_err();
    denied(&e, "pass_through");
    assert!(e.message.contains("open"), "{}", e.message);
    // Granted, it gets past the check to the browser it lacks.
    let e = new_session(&daemon, json!({"capabilities": ["pass_through"]}))
        .await
        .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::ToolError, "{e:?}");
}

#[tokio::test]
async fn one_denial_names_everything_an_uncontrolled_world_lacks() {
    // An open world on a real clock, on a daemon that records tapes.
    let dir = repo(&format!("{REAL}network = \"open\"\n"));
    let daemon = Daemon::new(engine(dir.path(), None).recording_tapes());
    let e = new_session(&daemon, json!({"capabilities": ["promote"]}))
        .await
        .unwrap_err();
    denied_all(&e, &["pass_through", "record", "real_clock"]);
    for why in ["real clock", "open", "records tapes"] {
        assert!(e.message.contains(why), "{why}: {}", e.message);
    }
    // The message names only what is lacking.
    let e = new_session(&daemon, json!({"capabilities": ["real_clock", "record"]}))
        .await
        .unwrap_err();
    denied(&e, "pass_through");
    assert!(!e.message.contains("real clock"), "{}", e.message);
    assert!(!e.message.contains("records tapes"), "{}", e.message);
}

#[tokio::test]
async fn recording_without_a_world_needs_no_record() {
    // Nothing is gated, so nothing is recorded: past the check, the
    // session needs a browser this engine was not given.
    let dir = repo("");
    let daemon = Daemon::new(engine(dir.path(), None).recording_tapes());
    let e = new_session(
        &daemon,
        json!({"capabilities": ["pass_through", "real_clock"]}),
    )
    .await
    .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::ToolError, "{e:?}");
}

#[tokio::test]
async fn recording_tapes_needs_record() {
    let dir = repo(VIRTUAL);
    let daemon = Daemon::new(engine(dir.path(), None).recording_tapes());
    let e = new_session(&daemon, json!({"capabilities": ["fork"]}))
        .await
        .unwrap_err();
    denied(&e, "record");
}

// ---------------------------------------------------------------- forks

fn fork(test: &str, capabilities: &[Capability]) -> Session {
    Session {
        id: "s-fork".into(),
        run: "r-fork".into(),
        test: Some(test.into()),
        capabilities: capabilities.to_vec(),
        fork: Some(ForkPoint {
            run: "r-parent".into(),
            seq: 3,
            snapshot: None,
        }),
        dep_hash: None,
        client: spul_protocol::protocol::SessionClient::Browser,
    }
}

#[tokio::test]
async fn a_fork_on_a_recording_daemon_replays_and_needs_no_record() {
    // A fork answers from its test's tape and never writes it: past the
    // check, it needs a browser this engine was not given.
    let dir = repo(VIRTUAL);
    let wired = engine(dir.path(), None).recording_tapes();
    let e = wired
        .session_started(&fork("@x/app::pays", &[Capability::Fork]))
        .await
        .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::ToolError, "{e:?}");
}

#[tokio::test]
async fn a_fork_cannot_save_over_its_test_s_snapshot() {
    let dir = repo(VIRTUAL);
    let wired = engine(dir.path(), None);
    let e = wired
        .snapshot_save(
            &fork("@x/app::pays", &Capability::ALL),
            serde_json::from_value(json!({"session": "s-fork", "name": "cart",
                "setup": "setup", "inputs": format!("sha256:{}", "c".repeat(64))}))
            .unwrap(),
        )
        .await
        .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::InvalidParams, "{e:?}");
    assert!(e.message.contains("fork"), "{}", e.message);
}

// ---------------------------------------------------------------- promotion

fn session(test: Option<&str>) -> Session {
    Session {
        client: spul_protocol::protocol::SessionClient::Browser,
        id: "s-1".into(),
        run: "r-1".into(),
        test: test.map(str::to_string),
        capabilities: Capability::ALL.to_vec(),
        fork: None,
        dep_hash: None,
    }
}

fn promote(name: &str, path: Option<&str>) -> SessionPromoteParams {
    SessionPromoteParams {
        session: "s-1".into(),
        name: name.into(),
        language: TestLanguage::Typescript,
        path: path.map(str::to_string),
    }
}

#[tokio::test]
async fn a_promoted_test_goes_where_it_was_asked_and_is_named_by_its_package() {
    let dir = repo(VIRTUAL);
    let engine = engine(dir.path(), None);
    let target = engine
        .promote_to(
            &session(None),
            &promote("pays", Some("app/suite/pays.test.ts")),
        )
        .await
        .unwrap();
    assert_eq!(target.path, "app/suite/pays.test.ts");
    assert_eq!(target.test, "@x/app::pays");
    assert_eq!(target.client, "@spul/test");
    engine
        .write_test(&session(None), &target, "// code\n")
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("app/suite/pays.test.ts")).unwrap(),
        "// code\n"
    );
}

#[tokio::test]
async fn without_a_path_a_promoted_test_goes_beside_its_package_s_other_tests() {
    let dir = repo(VIRTUAL);
    let engine = engine(dir.path(), None);
    let target = engine
        .promote_to(
            &session(Some("@x/app::shows data")),
            &promote("pays by card", None),
        )
        .await
        .unwrap();
    assert_eq!(target.path, "app/promoted/pays-by-card.test.ts");
    assert_eq!(target.test, "@x/app::pays by card");
}

#[tokio::test]
async fn a_promoted_test_in_the_spul_repository_imports_the_client_by_path() {
    let dir = repo(VIRTUAL);
    std::fs::create_dir_all(dir.path().join("client/ts/src")).unwrap();
    std::fs::write(dir.path().join("client/ts/src/index.ts"), "").unwrap();
    std::fs::write(
        dir.path().join("client/ts/package.json"),
        r#"{"name":"@spul/client"}"#,
    )
    .unwrap();
    let engine = engine(dir.path(), None);
    for (path, client, at) in [
        (
            "app/suite/pays.test.ts",
            "../../client/ts/src/index.ts",
            "app/suite/pays.test.ts",
        ),
        (
            "./app/pays.test.ts",
            "../client/ts/src/index.ts",
            "app/pays.test.ts",
        ),
        ("pays.test.ts", "./client/ts/src/index.ts", "pays.test.ts"),
    ] {
        let target = engine
            .promote_to(&session(None), &promote("pays", Some(path)))
            .await
            .unwrap();
        assert_eq!(target.client, client, "{path}");
        assert_eq!(target.path, at, "{path}");
    }
}

#[tokio::test]
async fn another_repository_with_a_client_directory_imports_the_package() {
    let dir = repo(VIRTUAL);
    std::fs::create_dir_all(dir.path().join("client/ts/src")).unwrap();
    std::fs::write(dir.path().join("client/ts/src/index.ts"), "").unwrap();
    let engine = engine(dir.path(), None);
    let target = engine
        .promote_to(&session(None), &promote("pays", Some("app/pays.test.ts")))
        .await
        .unwrap();
    assert_eq!(target.client, "@spul/test");
}

#[tokio::test]
async fn a_promoted_test_goes_where_its_package_s_test_script_runs_suites() {
    let dir = repo(VIRTUAL);
    std::fs::write(
        dir.path().join("app/package.json"),
        r#"{"name":"@x/app","scripts":{"test":"node --test \"suite/**/*.e2e.ts\""}}"#,
    )
    .unwrap();
    let engine = engine(dir.path(), None);
    let target = engine
        .promote_to(
            &session(Some("@x/app::shows data")),
            &promote("pays by card", None),
        )
        .await
        .unwrap();
    assert_eq!(target.path, "app/suite/promoted/pays-by-card.e2e.ts");
    // A path its test script would not run is refused, naming the ending.
    let e = engine
        .promote_to(&session(None), &promote("pays", Some("app/pays.test.ts")))
        .await
        .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::InvalidParams);
    assert!(e.message.contains(".e2e.ts"), "{}", e.message);
}

#[tokio::test]
async fn a_package_outside_the_workspace_does_not_name_the_test() {
    let dir = repo(VIRTUAL);
    std::fs::create_dir_all(dir.path().join("tools")).unwrap();
    std::fs::write(dir.path().join("tools/package.json"), r#"{"name":"tools"}"#).unwrap();
    let engine = engine(dir.path(), None);
    let target = engine
        .promote_to(&session(None), &promote("pays", Some("tools/pays.test.ts")))
        .await
        .unwrap();
    assert_eq!(target.test, "pays");
}

#[tokio::test]
async fn a_promoted_test_never_replaces_a_file() {
    let dir = repo(VIRTUAL);
    std::fs::write(dir.path().join("app/old.test.ts"), "// mine\n").unwrap();
    let engine = engine(dir.path(), None);
    for path in ["app/old.test.ts", "spul.toml", "app/package.json"] {
        let e = engine
            .promote_to(&session(None), &promote("pays", Some(path)))
            .await
            .unwrap_err();
        assert_eq!(e.data.kind, ErrorKind::InvalidParams, "{path}");
    }
    // Nor one written between deciding and writing.
    let target = engine
        .promote_to(&session(None), &promote("pays", Some("app/new.test.ts")))
        .await
        .unwrap();
    std::fs::write(dir.path().join("app/new.test.ts"), "// mine\n").unwrap();
    let e = engine
        .write_test(&session(None), &target, "// code\n")
        .await
        .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::InvalidParams);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("app/new.test.ts")).unwrap(),
        "// mine\n"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_symbolic_link_cannot_carry_a_promoted_test_out_of_the_repository() {
    let dir = repo(VIRTUAL);
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("app/out")).unwrap();
    let engine = engine(dir.path(), None);
    let target = engine
        .promote_to(
            &session(None),
            &promote("pays", Some("app/out/pays.test.ts")),
        )
        .await
        .unwrap();
    let e = engine
        .write_test(&session(None), &target, "// code\n")
        .await
        .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::InvalidParams);
    assert!(!outside.path().join("pays.test.ts").exists());
}

#[tokio::test]
async fn a_promoted_test_needs_a_path_when_its_package_is_unknown() {
    let dir = repo(VIRTUAL);
    let engine = engine(dir.path(), None);
    let e = engine
        .promote_to(&session(None), &promote("pays", None))
        .await
        .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::InvalidParams);
    assert_eq!(e.data.next[0].method, Method::SessionPromote);
    assert!(e.data.next[0].params.as_ref().unwrap()["path"].is_string());
}

#[tokio::test]
async fn a_promoted_test_stays_inside_the_repository() {
    let dir = repo(VIRTUAL);
    let engine = engine(dir.path(), None);
    for path in [
        "../out.test.ts",
        "/tmp/out.test.ts",
        "app/../../out.test.ts",
        "..\\..\\out.test.ts",
        ".git/hooks/pre-commit.test.ts",
        "app/node_modules/x/a.test.ts",
        "",
    ] {
        let e = engine
            .promote_to(&session(None), &promote("pays", Some(path)))
            .await
            .unwrap_err();
        assert_eq!(e.data.kind, ErrorKind::InvalidParams, "{path}");
    }
}

// ---------------------------------------------------------------- pass-through, in a browser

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

/// Serves `{"value": 7}` at `/api/data` to any origin.
async fn serve() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let mut read = 0;
                while !buf[..read].windows(4).any(|w| w == b"\r\n\r\n") {
                    match tokio::io::AsyncReadExt::read(&mut socket, &mut buf[read..]).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => read += n,
                    }
                }
                let body = r#"{"value":7}"#;
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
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

async fn ok(daemon: &Daemon, method: Method, params: Value) -> Value {
    tokio::time::timeout(Duration::from_secs(60), daemon.call(method, params.clone()))
        .await
        .expect("timed out")
        .unwrap_or_else(|e| panic!("{} {params}: {e:?}", method.as_str()))
}

#[tokio::test]
async fn a_pass_through_request_from_a_session_without_pass_through_is_refused_by_name() {
    let Some(options) = browser() else { return };
    let origin = serve().await;
    // The page is a fixture on the pass-through host's own origin (Chrome
    // keeps a public page from reaching a loopback address); only its
    // fetch goes to the host.
    let page = r#"<p id="out">waiting</p><script>
fetch("/api/data").then(r => r.json()).then(
  j => { document.getElementById('out').textContent = 'Got ' + j.value; },
  () => { document.getElementById('out').textContent = 'Failed'; });
</script>"#;
    let dir = repo(&format!(
        "{REAL}pass_through = [\"127.0.0.1:*\"]\n\
         [world.fixtures.page]\nmatch = {{ url = \"{origin}/\" }}\n\
         response = {{ headers = {{ content-type = \"text/html\" }}, body = {page:?} }}\n"
    ));
    let daemon = Daemon::new(engine(dir.path(), Some(options)));

    for (granted, text, outcome) in [
        (
            json!(["real_clock", "pass_through", "promote"]),
            "Got 7",
            "pass",
        ),
        (json!(["real_clock"]), "Failed", "fail"),
    ] {
        let new = ok(
            &daemon,
            Method::SessionNew,
            json!({"test": "@x/app::reads", "capabilities": granted}),
        )
        .await;
        let s = new["session"].as_str().unwrap();
        ok(
            &daemon,
            Method::AppOpen,
            json!({"session": s, "url": format!("{origin}/")}),
        )
        .await;
        let seen = ok(
            &daemon,
            Method::AssertState,
            json!({"session": s, "locator": {"role": "text", "name": text}, "expect": {"visible": true}}),
        )
        .await;
        assert_eq!(seen["outcome"], outcome, "{granted}: {seen}");
        if outcome == "pass" {
            // Its test would need the real network, which no tape replays.
            let e = daemon
                .call(
                    Method::SessionPromote,
                    json!({"session": s, "name": "reads", "language": "typescript",
                           "path": "app/reads.test.ts"}),
                )
                .await
                .unwrap_err();
            assert_eq!(e.data.kind, ErrorKind::InvalidParams, "{e:?}");
            assert!(e.message.contains("pass-through"), "{}", e.message);
            assert!(!dir.path().join("app/reads.test.ts").exists());
        }
        if outcome == "fail" {
            let detail = seen["detail"].as_str().unwrap();
            assert!(
                detail.contains(&format!("GET {origin}/api/data")),
                "{detail}"
            );
            let logs = ok(
                &daemon,
                Method::TimelineQuery,
                json!({"run": new["run"], "streams": ["log"]}),
            )
            .await;
            assert!(
                logs.to_string().contains("pass_through"),
                "the run says why its pass-through hosts were closed: {logs}"
            );
        }
        ok(&daemon, Method::SessionEnd, json!({"session": s})).await;
    }
}

// ---------------------------------------------------------------- stored bytes

#[tokio::test]
async fn stored_bytes_are_read_from_the_blob_store_by_hash() {
    let dir = repo(VIRTUAL);
    let store = spul_timeline::Store::open(dir.path().join("timelines")).unwrap();
    let png = b"\x89PNG\r\n\x1a\nnot really an image".to_vec();
    let hash = store.blobs().put(&png).unwrap();
    let wired = engine(dir.path(), None);
    assert_eq!(wired.blob(&hash.0).await.unwrap(), png);
    for missing in [
        format!("sha256:{}", "0".repeat(64)),
        "sha256:../x".to_string(),
    ] {
        let e = wired.blob(&missing).await.unwrap_err();
        assert_eq!(e.data.kind, ErrorKind::NotFound, "{missing}: {e:?}");
    }
}

// ---------------------------------------------------------------- forks from elsewhere

#[tokio::test]
async fn what_forking_a_run_needs_is_kept_beside_it_in_the_store() {
    use spul_daemon::{engine::KeptRun, promote::Step};
    let dir = repo(VIRTUAL);
    let kept = KeptRun {
        test: Some("@x/app::pays".into()),
        start: None,
        capabilities: vec![Capability::Fork, Capability::Promote],
        steps: vec![Step {
            method: Method::AppOpen,
            params: json!({"url": "http://app.test/"}),
            end: Some(0),
            failed: false,
        }],
        browserless: false,
    };
    engine(dir.path(), None)
        .keep_run("r-1", &kept)
        .await
        .unwrap();
    // Another engine on the same store, as a test script's daemon and an
    // agent's share one.
    let other = engine(dir.path(), None);
    assert_eq!(other.kept_run("r-1").await.unwrap(), Some(kept));
    assert_eq!(other.kept_run("r-2").await.unwrap(), None);
    // A run id is never a path, and no run has one.
    assert_eq!(other.kept_run("../r-1").await.unwrap(), None);
}

#[tokio::test]
async fn a_run_still_running_elsewhere_cannot_be_forked_yet() {
    let dir = repo(VIRTUAL);
    let store = spul_timeline::Store::open(dir.path().join("timelines")).unwrap();
    let _running = store
        .create_run("r-live", spul_timeline::RunOptions::default())
        .unwrap();
    let e = engine(dir.path(), None)
        .kept_run("r-live")
        .await
        .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::InvalidParams, "{e:?}");
}

#[tokio::test]
async fn pruning_forgets_what_runs_no_longer_in_the_store_kept() {
    use spul_daemon::engine::KeptRun;
    let dir = repo(VIRTUAL);
    let kept = KeptRun {
        test: None,
        start: None,
        capabilities: vec![Capability::Fork],
        steps: vec![],
        browserless: false,
    };
    let wired = engine(dir.path(), None);
    // Kept by a daemon whose store lost the run before it could forget it.
    wired.keep_run("r-gone", &kept).await.unwrap();
    wired.prune(Duration::from_secs(3600)).unwrap();
    assert_eq!(wired.kept_run("r-gone").await.unwrap(), None);
}

#[tokio::test]
async fn a_fork_runs_in_its_test_s_world_but_is_not_a_run_of_that_test() {
    let Some(options) = browser() else { return };
    // The page is a fixture only the test's override serves.
    let page = "<p>Checkout</p>";
    let dir = repo(&format!(
        "[world]\n[[world.overrides]]\ntests = \"@x/app::*\"\n\
         [world.overrides.fixtures.page]\nmatch = {{ url = \"http://app.test/\" }}\n\
         response = {{ headers = {{ content-type = \"text/html\" }}, body = {page:?} }}\n"
    ));
    // A recording daemon: the fork must still leave the test's tape alone.
    let wired = engine(dir.path(), Some(options)).recording_tapes();
    let session = fork("@x/app::pays", &Capability::ALL);
    wired.session_started(&session).await.unwrap();
    wired
        .app_open(
            &session,
            serde_json::from_value(json!({"session": "s-fork", "url": "http://app.test/"}))
                .unwrap(),
        )
        .await
        .unwrap();
    let seen = wired
        .assert_state(
            &session,
            serde_json::from_value(json!({"session": "s-fork",
                "locator": {"role": "text", "name": "Checkout"}, "expect": {"visible": true}}))
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        seen.outcome,
        spul_protocol::protocol::Outcome::Pass,
        "{seen:?}"
    );
    wired.session_ended(&session).await.unwrap();
    assert_eq!(wired.run_info("r-fork").unwrap().test, None);
    let tapes: Vec<_> = walk(dir.path())
        .into_iter()
        .filter(|p| {
            p.extension().is_some_and(|e| e == "json") && p.to_string_lossy().contains("tapes")
        })
        .collect();
    assert!(tapes.is_empty(), "a fork wrote {tapes:?}");
}

fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(walk(&path));
        } else {
            found.push(path);
        }
    }
    found
}

#[tokio::test]
async fn a_promoted_test_gets_the_tape_entries_its_session_replayed() {
    let Some(options) = browser() else { return };
    let page = r#"<p id="out">waiting</p><script>
fetch("/api/data").then(r => r.json()).then(a =>
  fetch("/api/data").then(r => r.json()).then(b => {
    document.getElementById('out').textContent = 'Got ' + a.value + b.value; }),
  () => { document.getElementById('out').textContent = 'Failed'; });
</script>"#;
    let dir = repo(&format!(
        "[world]\n[world.fixtures.page]\nmatch = {{ url = \"http://app.test/\" }}\n\
         response = {{ headers = {{ content-type = \"text/html\" }}, body = {page:?} }}\n"
    ));
    let entry = json!({
        "request": {"method": "GET", "url": "{app}/api/data"},
        "response": {"status": 200, "headers": {"content-type": "application/json"},
                     "body": "{\"value\":7}"}
    });
    let second = json!({
        "request": {"method": "GET", "url": "{app}/api/data"},
        "response": {"status": 200, "headers": {"content-type": "application/json"},
                     "body": "{\"value\":8}"}
    });
    let unused = json!({
        "request": {"method": "GET", "url": "{app}/api/other"},
        "response": {"status": 200, "body": "no"}
    });
    std::fs::create_dir_all(dir.path().join("app/tapes")).unwrap();
    std::fs::write(
        dir.path().join("app/tapes/pays.json"),
        serde_json::to_string_pretty(&json!({
            "version": 1, "test": "@x/app::pays", "recorded_at": "2026-12-21T00:00:00Z",
            "entries": [unused, entry, second]
        }))
        .unwrap(),
    )
    .unwrap();
    let daemon = Daemon::new(engine(dir.path(), Some(options)));
    let new = ok(&daemon, Method::SessionNew, json!({"test": "@x/app::pays"})).await;
    let s = new["session"].as_str().unwrap();
    ok(
        &daemon,
        Method::AppOpen,
        json!({"session": s, "url": "http://app.test/"}),
    )
    .await;
    let seen = ok(
        &daemon,
        Method::AssertState,
        json!({"session": s, "locator": {"role": "text", "name": "Got 78"}, "expect": {"visible": true}}),
    )
    .await;
    assert_eq!(seen["outcome"], "pass", "{seen}");
    let promoted = ok(
        &daemon,
        Method::SessionPromote,
        json!({"session": s, "name": "replays", "language": "typescript"}),
    )
    .await;
    assert_eq!(promoted["test"], "@x/app::replays", "{promoted}");
    assert_eq!(promoted["tape"], "app/tapes/replays.json", "{promoted}");
    let tape: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.path().join("app/tapes/replays.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(tape["test"], "@x/app::replays");
    assert_eq!(
        tape["entries"],
        json!([entry, second]),
        "only what the session used, in the order it used them"
    );
    ok(&daemon, Method::SessionEnd, json!({"session": s})).await;
}

#[tokio::test]
async fn a_recording_session_cannot_be_promoted() {
    // Its requests went to the real network, and its tape is written only
    // when it ends: a promoted test would have none of them.
    let Some(options) = browser() else { return };
    let dir = repo(
        "[world]\n[world.fixtures.page]\nmatch = { url = \"http://app.test/\" }\n\
         response = { headers = { content-type = \"text/html\" }, body = \"<p>Hi</p>\" }\n",
    );
    let daemon = Daemon::new(engine(dir.path(), Some(options)).recording_tapes());
    let new = ok(&daemon, Method::SessionNew, json!({"test": "@x/app::pays"})).await;
    let s = new["session"].as_str().unwrap();
    ok(
        &daemon,
        Method::AppOpen,
        json!({"session": s, "url": "http://app.test/"}),
    )
    .await;
    let e = daemon
        .call(
            Method::SessionPromote,
            json!({"session": s, "name": "records", "language": "typescript"}),
        )
        .await
        .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::InvalidParams, "{e:?}");
    assert!(e.message.contains("record"), "{}", e.message);
    assert!(!dir.path().join("app/promoted").exists());
    ok(&daemon, Method::SessionEnd, json!({"session": s})).await;
}

#[tokio::test]
async fn a_session_s_run_records_the_dep_hash_it_was_given() {
    let Some(options) = browser() else { return };
    let dir = repo(VIRTUAL);
    let wired = engine(dir.path(), Some(options));
    let hash = format!("sha256:{}", "a".repeat(64));
    let session = Session {
        dep_hash: Some(hash.clone()),
        ..session(Some("@x/app::pays"))
    };
    wired.session_started(&session).await.unwrap();
    wired.session_ended(&session).await.unwrap();
    assert_eq!(wired.run_info("r-1").unwrap().dep_hash, Some(hash));
}

#[tokio::test]
async fn a_session_starts_empty_unless_its_world_names_a_snapshot() {
    let one = "[world]\n[[world.overrides]]\ntests = \"@x/app::cart*\"\nsnapshot = \"full\"\n[world.snapshots.full]\nsetup = \"full.ts\"\n";
    let all = "[world]\nsnapshot = \"full\"\n[world.snapshots.full]\nsetup = \"full.ts\"\n";
    for (toml, cart, pays, none) in [
        ("", true, true, true),
        (one, false, true, true),
        (all, false, false, false),
    ] {
        let dir = repo(toml);
        let engine = engine(dir.path(), None);
        assert_eq!(
            engine.starts_empty(Some("@x/app::cart opens")).unwrap(),
            cart
        );
        assert_eq!(engine.starts_empty(Some("@x/app::pays")).unwrap(), pays);
        assert_eq!(engine.starts_empty(None).unwrap(), none);
    }
}
