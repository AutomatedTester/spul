//! The cookies that `spul.toml`'s `[world]` gives a browser as the app opens,
//! through the wired engine and in a real browser (Chrome, or Firefox with
//! `SPUL_BROWSER=firefox`).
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

/// Says which cookies its script has. The button changes one.
const PAGE: &str = "<!doctype html><title>Shop</title>\
    <button onclick=\"document.cookie = 'consent=none; path=/'\">Refuse</button><p id=has></p>\
    <script>has.textContent = 'Has ' + (document.cookie || 'none');</script>";

/// Serves the page, with the cookies that came with the request for it.
async fn serve() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 8192];
                let n = tcp.read(&mut buf).await.unwrap_or(0);
                let asked = String::from_utf8_lossy(&buf[..n]).into_owned();
                let sent = asked.lines().find_map(|line| {
                    let (name, value) = line.split_once(": ")?;
                    name.eq_ignore_ascii_case("cookie").then_some(value)
                });
                let body = format!("{PAGE}<p>Sent {}</p>", sent.unwrap_or("none"));
                let length = body.len();
                let head = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {length}\r\n\
                     connection: close\r\n\r\n"
                );
                let _ = tcp.write_all((head + &body).as_bytes()).await;
            });
        }
    });
    origin
}

struct App {
    daemon: Daemon,
    session: String,
    _dir: tempfile::TempDir,
}

impl App {
    async fn new(world: &str, test: Option<&str>) -> Option<App> {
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
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("spul.toml"), world).unwrap();
        let engine = Wired::new(Driver::new(dir.path()), dir.path().join("timelines"))
            .unwrap()
            .with_browser(Some(options));
        let mut app = App {
            daemon: Daemon::new(engine),
            session: String::new(),
            _dir: dir,
        };
        let new = test.map_or(json!({}), |test| json!({"test": test}));
        let new = app.call(Method::SessionNew, new).await;
        app.session = new["session"].as_str().unwrap().to_owned();
        Some(app)
    }

    async fn call(&self, method: Method, params: Value) -> Value {
        let call = self.daemon.call(method, params);
        let done = tokio::time::timeout(Duration::from_secs(60), call).await;
        done.expect("timed out").unwrap()
    }

    /// Opens an address, and gives the page's tree as text.
    async fn open(&self, url: &str) -> String {
        let open = json!({"session": self.session, "url": url});
        self.call(Method::AppOpen, open).await;
        let look = json!({"session": self.session});
        self.call(Method::TreeGet, look).await.to_string()
    }
}

const WORLD: &str = r#"
[world]
network = "open"
[world.cookies]
consent = "all"
filter = '{"size":"m, l"}'

[[world.overrides]]
tests = "*asks for consent*"
cookies = { consent = "" }
"#;

#[tokio::test]
async fn the_app_starts_with_the_worlds_cookies() {
    let origin = serve().await;
    let Some(app) = App::new(WORLD, None).await else {
        return;
    };
    // One with no cookies does not use them up.
    app.open("about:blank").await;
    let tree = app.open(&format!("{origin}/deep/page?a=1")).await;
    for said in ["Has ", "Sent "] {
        let both = json!(format!(r#"{said}consent=all; filter={{"size":"m, l"}}"#)).to_string();
        assert!(tree.contains(both.trim_matches('"')), "{both} {tree}");
    }

    // From then on they are the app's.
    let refuse = json!({
        "session": app.session, "intent": "tap", "locator": {"role": "button", "name": "Refuse"},
    });
    app.call(Method::ActPerform, refuse).await;
    let tree = app.open(&format!("{origin}/")).await;
    let kept = tree.contains("consent=none") && !tree.contains("consent=all");
    assert!(kept && tree.contains("Sent "), "{tree}");

    // Another address of its own has none.
    let other = serve().await.replace("127.0.0.1", "localhost");
    let tree = app.open(&other).await;
    assert!(tree.contains("Sent none"), "{tree}");
}

#[tokio::test]
async fn a_tests_override_changes_a_cookie() {
    let origin = serve().await;
    let Some(app) = App::new(WORLD, Some("shop::asks for consent once")).await else {
        return;
    };
    let tree = app.open(&origin).await;
    assert!(tree.contains("Sent consent=; filter="), "{tree}");
}

/// Chrome does not set such a cookie at `http`, and Firefox does.
#[tokio::test]
async fn a_name_that_needs_https_is_refused_without_it() {
    let world = "[world]\nnetwork = \"open\"\ncookies = { __Host-flag = \"on\" }\n";
    let Some(app) = App::new(world, None).await else {
        return;
    };
    let open = json!({"session": app.session, "url": serve().await});
    let refused = app.daemon.call(Method::AppOpen, open).await.unwrap_err();
    assert!(
        refused.message.contains("needs an https address"),
        "{refused:?}"
    );
}

/// A name such as `__Host-` asks for one that only `https` has.
#[tokio::test]
async fn an_https_app_has_them_too() {
    let world = format!(
        "[world]\ncookies = {{ __Host-flag = \"on\" }}\n\
         [world.fixtures.page]\nmatch = {{ url = \"https://shop.test/\" }}\n\
         response = {{ headers = {{ content-type = \"text/html\" }}, body = {PAGE:?} }}\n"
    );
    let Some(app) = App::new(&world, None).await else {
        return;
    };
    let tree = app.open("https://shop.test/").await;
    assert!(tree.contains("Has __Host-flag=on"), "{tree}");
}
