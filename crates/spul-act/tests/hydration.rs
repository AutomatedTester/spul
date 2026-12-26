//! A page rendered on a server, in a real browser (Chrome, or Firefox with
//! `SPUL_BROWSER=firefox`): it has settled once the framework that hydrates
//! it has made all of it live. React does so itself here (`hydration/`).
//!
//! These need that browser (see `LaunchOptions::try_from_env`), and node with
//! the packages of the repository's root. Without the browser a test says so
//! and passes, unless `SPUL_REQUIRE_BROWSER` is set, as it is in CI.

use std::{process::Stdio, time::Duration};

use serde_json::{json, Value};
use spul_act::{settle, SettleFrom, Settled};
use spul_browser::{
    browser::{Browser, LaunchOptions},
    BrowserSession,
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::{Child, Command},
    time::timeout,
};

const IDLE_PROBE: &str = include_str!("../../../probe/web/generated/idle.js");

/// The ceiling an action settles within.
const CEILING: Duration = Duration::from_secs(10);

async fn within<T>(f: impl std::future::Future<Output = T>) -> T {
    timeout(Duration::from_secs(60), f)
        .await
        .expect("timed out")
}

/// The server of `hydration/`, which ends with this, and a browser with the
/// idle probe in every document, as the daemon's preload installs it.
struct Shop {
    browser: Browser,
    url: String,
    _server: Child,
}

impl Shop {
    async fn start() -> Option<Shop> {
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
        let mut server = Command::new("node")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/hydration/server.mjs"
            ))
            .env("NODE_ENV", "production")
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("run node");
        let mut said = BufReader::new(server.stdout.take().unwrap()).lines();
        let url = within(said.next_line()).await.unwrap();
        let url = url.expect("the server starts: run npm ci at the repository root");
        let browser = within(Browser::launch(&options)).await.unwrap();
        let probe =
            format!("(send) => {{\n{IDLE_PROBE}\n__spulIdle.startIdle(window, send, () => 1);\n}}");
        within(browser.add_preload_script(&probe)).await.unwrap();
        Some(Shop {
            browser,
            url,
            _server: server,
        })
    }

    async fn open(&self, path: &str) -> Settled {
        let url = format!("{}/{path}", self.url);
        within(self.browser.navigate(&url)).await.unwrap();
        within(settle(&self.browser, SettleFrom::Load, CEILING))
            .await
            .unwrap()
    }

    /// Clicks every button there is at once, and gives their texts after.
    async fn click_all(&self) -> Vec<String> {
        let script = "(async () => {\
              for (const button of document.querySelectorAll('button')) button.click();\
              await new Promise((done) => setTimeout(done, 100));\
              return [...document.querySelectorAll('button')].map((b) => b.textContent).join();\
            })()";
        let params = json!({
            "expression": script,
            "target": {"context": self.browser.context()},
            "awaitPromise": true,
        });
        let result = within(self.browser.bidi().command("script.evaluate", params)).await;
        let result = result.unwrap();
        let Value::String(text) = &result["result"]["value"] else {
            panic!("{result}");
        };
        text.split(',').map(str::to_owned).collect()
    }

    async fn close(self) {
        within(self.browser.close()).await.unwrap();
    }
}

#[tokio::test]
async fn a_page_react_hydrates_has_settled_once_every_part_is_live() {
    let Some(shop) = Shop::start().await else {
        return;
    };
    for path in ["", "", "long"] {
        let settled = shop.open(path).await;
        assert_eq!(settled.logs, [], "{path}");
        assert_eq!(
            shop.click_all().await,
            ["Basket 1", "Reviews 4.5 1", "Related 1", "Last 1"]
        );
    }
    shop.close().await;
}

#[tokio::test]
async fn a_page_has_settled_once_what_its_framework_sets_says_so() {
    let Some(shop) = Shop::start().await else {
        return;
    };
    for framework in ["nuxt", "sveltekit", "angular", "widget", "astro"] {
        let settled = shop.open(framework).await;
        assert_eq!(shop.click_all().await, ["Basket 1"], "{framework}");
        let logs: Vec<&str> = settled.logs.iter().map(|(_, text)| &**text).collect();
        if framework == "astro" {
            // The one no input can bring to life. That further down, one can.
            let [late] = logs[..] else { panic!("{logs:?}") };
            assert!(
                late.contains(r#"client:media="(max-width: 1px)""#),
                "{late}"
            );
        } else {
            assert!(logs.is_empty(), "{framework}: {logs:?}");
        }
    }
    let settled = shop.open("solid").await;
    let [(_, unknown)] = &settled.logs[..] else {
        panic!("{:?}", settled.logs);
    };
    assert!(unknown.contains("cannot tell when solid"), "{unknown}");
    shop.close().await;
}

#[tokio::test]
async fn a_page_that_stays_dead_ends_the_wait_with_a_warning() {
    let Some(shop) = Shop::start().await else {
        return;
    };
    for (path, why, live) in [
        ("broken", "has not started", "Basket 0"),
        ("never", "1 part", "Basket 1"),
    ] {
        let settled = shop.open(path).await;
        let [(_, text)] = &settled.logs[..] else {
            panic!("{path}: {:?}", settled.logs);
        };
        assert!(text.contains(why) && text.contains("React"), "{text}");
        assert_eq!(shop.click_all().await[0], live);
    }
    assert_eq!(shop.open("plain").await.logs, []);
    shop.close().await;
}
