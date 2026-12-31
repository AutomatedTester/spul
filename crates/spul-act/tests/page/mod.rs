//! A page in a real browser (Chrome, or Firefox with `SPUL_BROWSER=firefox`),
//! with Spul's probes in it, to act on through the whole action pipeline.
//!
//! These tests need that browser (see `LaunchOptions::try_from_env`). Without
//! it a test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as it
//! is in CI.

use std::{sync::Arc, time::Duration};

use serde_json::Value;
use spul_act::{settle, ActResult, Actor, SettleFrom};
use spul_browser::{
    browser::{Browser, LaunchOptions, Tab},
    BrowserSession,
};
use spul_protocol::{
    protocol::{ActPerformParams, ActPerformResult, Locator, Node},
    timeline::{Origin, RunOutcome, Stream},
    tool::ToolResult,
};
use spul_semantic::{web::WebTree, TreeSource};
use spul_timeline::{Hash, TimelineWriter};
use tokio::time::timeout;

const IDLE_PROBE: &str = include_str!("../../../../probe/web/generated/idle.js");

/// The ceiling an action settles within.
pub const CEILING: Duration = Duration::from_secs(30);

/// A timeline that keeps nothing: these tests read the page, not the run.
struct Discard;

impl TimelineWriter for Discard {
    fn run(&self) -> &str {
        "page"
    }
    fn append_from(
        &self,
        _: Stream,
        _: Option<&str>,
        _: Option<&Origin>,
        _: Value,
    ) -> ToolResult<u64> {
        Ok(0)
    }
    fn put_blob(&self, _: &[u8]) -> ToolResult<Hash> {
        Ok(Hash(format!("sha256:{:064x}", 0)))
    }
    fn declare_nondeterminism(&self, _: &str) -> ToolResult<()> {
        Ok(())
    }
    fn finish(&self, _: RunOutcome) -> ToolResult<()> {
        Ok(())
    }
}

pub async fn within<T>(f: impl std::future::Future<Output = T>) -> T {
    timeout(Duration::from_secs(60), f)
        .await
        .expect("timed out")
}

fn data_url(html: &str) -> String {
    let mut out = String::from("data:text/html;charset=utf-8,");
    for b in html.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Locates by role and name.
pub fn by(role: &str, name: &str) -> Locator {
    Locator {
        role: Some(role.into()),
        name: Some(name.into()),
        ..Locator::default()
    }
}

/// The text of a node and what is inside it.
fn text(node: &Node) -> String {
    let inside = node.children.iter().map(text);
    inside.fold(node.name.clone(), |a, b| a + &b)
}

pub struct Page {
    whole: Arc<Browser>,
    pub browser: Arc<Tab>,
    pub tree: WebTree,
}

impl Page {
    /// The page in the browser that the environment names, if it names one.
    pub async fn open(html: &str) -> Option<Page> {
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
        let whole = Arc::new(within(Browser::launch(&options)).await.unwrap());
        // A tab of its own, as each session has. Firefox never gives its first
        // tab the focus.
        let browser = Arc::new(within(whole.isolated()).await.unwrap());
        let tree = within(WebTree::install(browser.clone())).await.unwrap();
        within(browser.add_preload_script(&format!(
            "(send) => {{\n{IDLE_PROBE}\n\
             const spul = (globalThis.__spulProbe ??= {{\n\
               handlers: {{}},\n\
               call(command) {{ return this.handlers[command.type](command); }},\n\
             }});\n\
             __spulIdle.startIdle(window, send, () => spul.version ?? 1);\n}}"
        )))
        .await
        .unwrap();
        let page = Page {
            whole,
            browser,
            tree,
        };
        page.show(html).await;
        Some(page)
    }

    /// Shows another page in its place.
    pub async fn show(&self, html: &str) {
        let browser = self.browser.as_ref();
        within(browser.navigate(&data_url(html))).await.unwrap();
        within(settle(browser, SettleFrom::Load, CEILING))
            .await
            .unwrap();
    }

    /// Performs an action, whose session need not be named.
    pub async fn act(&self, params: ActPerformParams) -> ActResult<ActPerformResult> {
        let mut actor = Actor::new(self.browser.as_ref(), &self.tree, &Discard)
            .in_repository(std::path::Path::new(env!("CARGO_MANIFEST_DIR")));
        actor.config.idle_ceiling = CEILING;
        let params = ActPerformParams {
            session: "s".into(),
            ..params
        };
        within(actor.perform(&params)).await
    }

    /// The page's tree.
    pub async fn root(&self) -> Node {
        within(self.tree.snapshot()).await.unwrap().1
    }

    /// What the page's log says, an entry for each comma. The log is at the
    /// top of the page.
    pub async fn log(&self) -> Vec<String> {
        let root = self.root().await;
        let log = text(root.children.iter().find(|n| n.role == "log").unwrap());
        let entries = log.split(',').map(|e| e.trim().to_owned());
        entries.filter(|e| !e.is_empty()).collect()
    }

    pub async fn close(self) {
        drop(self.tree);
        let tab = Arc::try_unwrap(self.browser).unwrap_or_else(|_| panic!("tab still shared"));
        within(tab.close()).await.unwrap();
        let whole = Arc::try_unwrap(self.whole).unwrap_or_else(|_| panic!("browser still shared"));
        within(whole.close()).await.unwrap();
    }
}
