//! What a test asks of a page (`assert.state`), through the wired engine and
//! in a real browser (Chrome, or Firefox with `SPUL_BROWSER=firefox`).
//!
//! These need that browser (see `LaunchOptions::try_from_env`). Without it
//! a test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as in CI.

use std::time::Duration;

use serde_json::{json, Value};
use spul_browser::browser::LaunchOptions;
use spul_build::driver::Driver;
use spul_daemon::{Daemon, Dispatch};
use spul_engine::Wired;
use spul_protocol::protocol::{Error, ErrorKind, Method};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

/// People in a table, whose rows the page does not name. One is hidden.
const PEOPLE: &str = "<!doctype html><title>People</title>\
    <table><thead><tr><th>Name</th><th>Email</th><th></th></tr></thead><tbody>\
    <tr><td>Ada Lovelace</td><td>ada@example.com</td><td><button>Delete</button></td></tr>\
    <tr><td>Grace Hopper</td><td>grace@example.com</td><td><button>Delete</button></td></tr>\
    <tr hidden><td>Alan Turing</td><td>alan@example.com</td><td><button>Delete</button></td></tr>\
    </tbody></table>\
    <script>\
    for (const button of document.querySelectorAll('button')) {\
      button.onclick = () => button.closest('tr').remove();\
    }\
    </script>";

async fn serve(page: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            tokio::spawn(async move {
                let _ = tcp.read(&mut [0u8; 4096]).await;
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{page}",
                    page.len()
                );
                let _ = tcp.write_all(reply.as_bytes()).await;
            });
        }
    });
    format!("http://127.0.0.1:{port}")
}

/// A session on a page, in an engine of its own.
struct App {
    daemon: Daemon,
    session: String,
    _dir: tempfile::TempDir,
}

impl App {
    async fn start(page: &'static str) -> Option<App> {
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
        let engine = Wired::new(Driver::new(dir.path()), dir.path().join("timelines"))
            .unwrap()
            .with_browser(Some(options));
        let mut app = App {
            daemon: Daemon::new(engine),
            session: String::new(),
            _dir: dir,
        };
        let new = app.call(Method::SessionNew, json!({})).await.unwrap();
        app.session = new["session"].as_str().unwrap().to_owned();
        let url = serve(page).await;
        app.call(Method::AppOpen, json!({"url": url}))
            .await
            .unwrap();
        Some(app)
    }

    async fn call(&self, method: Method, mut params: Value) -> Result<Value, Error> {
        if !self.session.is_empty() {
            params["session"] = json!(self.session);
        }
        tokio::time::timeout(Duration::from_secs(60), self.daemon.call(method, params))
            .await
            .expect("timed out")
    }

    async fn act(&self, intent: &str, locator: Value) -> Result<Value, Error> {
        let params = json!({"intent": intent, "locator": locator});
        self.call(Method::ActPerform, params).await
    }

    /// Checks that the check passes.
    async fn holds(&self, locator: &Value, expect: Value) {
        let params = json!({"locator": locator, "expect": expect});
        let got = self.call(Method::AssertState, params.clone()).await;
        let got = got.unwrap_or_else(|e| panic!("{params}: {e:?}"));
        assert_eq!(got["outcome"], "pass", "{params}: {got}");
    }

    /// Checks that the check fails, and what it says.
    async fn fails(&self, locator: &Value, expect: Value, says: &str) {
        let params = json!({"locator": locator, "expect": expect});
        let got = self.call(Method::AssertState, params.clone()).await;
        let got = got.unwrap_or_else(|e| panic!("{params}: {e:?}"));
        assert_eq!(got["outcome"], "fail", "{params}: {got}");
        let detail = got["detail"].as_str().unwrap();
        assert!(detail.contains(says), "{says} in {detail}");
    }

    async fn end(&self) {
        self.call(Method::SessionEnd, json!({})).await.unwrap();
    }
}

#[tokio::test]
async fn a_row_is_found_by_a_part_of_its_text_and_the_rows_are_counted() {
    let Some(app) = App::start(PEOPLE).await else {
        return;
    };
    let person = json!({"role": "row", "contains": "@example.com"});
    app.holds(&person, json!({"count": 2})).await;
    app.fails(&person, json!({"count": 3}), "found 2: row \"Ada")
        .await;

    // Both have the text, so neither is the one.
    let e = app.act("tap", person.clone()).await.unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::Ambiguous, "{e:?}");

    let ada = json!({"role": "row", "contains": "ada@example.com"});
    let delete = json!({"role": "button", "name": "Delete", "within": ada});
    let done = app.act("tap", delete).await.unwrap();
    assert_eq!(done["outcome"], "pass", "{done}");
    app.holds(&ada, json!({"count": 0})).await;
    app.holds(&person, json!({"count": 1})).await;
    app.end().await;
}
