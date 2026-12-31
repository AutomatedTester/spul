//! Typing into a field that already holds text, in real Chrome, through the
//! whole action pipeline: the tree probe and the idle probe in the
//! page, driven only through Spul's own WebDriver BiDi driver.
//!
//! Typing selects what is in the field first, with Control+A, or Command+A
//! on a Mac. Run on a Mac, these tests are what show the Command path works.
//!
//! These need chromedriver and a Chrome of the same major version (see
//! `LaunchOptions::from_env`). Without them a test says so and passes,
//! unless `SPUL_REQUIRE_BROWSER` is set. CI sets it on its Linux runner;
//! set it on a Mac too, or a missing chromedriver hides the Mac result.

use std::{sync::Arc, time::Duration};

use serde_json::Value;
use spul_act::{settle, Actor, SettleFrom};
use spul_browser::{
    chromium::{Chromium, LaunchOptions},
    BrowserSession,
};
use spul_protocol::{
    protocol::{ActPerformParams, Intent, Locator, Node},
    timeline::{Origin, RunOutcome, Stream},
    tool::ToolResult,
};
use spul_semantic::{web::WebTree, TreeSource};
use spul_timeline::{Hash, TimelineWriter};
use tokio::time::timeout;

const IDLE_PROBE: &str = include_str!("../../../probe/web/generated/idle.js");

/// The ceiling an action settles within.
const CEILING: Duration = Duration::from_secs(30);

/// A timeline that keeps nothing: these tests read the page, not the run.
struct Discard;

impl TimelineWriter for Discard {
    fn run(&self) -> &str {
        "type-text"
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

async fn within<T>(f: impl std::future::Future<Output = T>) -> T {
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

/// Chrome with both probes in every page, showing `html` and settled.
async fn open(html: &str) -> Option<(Arc<Chromium>, WebTree)> {
    let Some(options) = LaunchOptions::from_env() else {
        assert!(
            std::env::var_os("SPUL_REQUIRE_BROWSER").is_none(),
            "SPUL_REQUIRE_BROWSER is set but no chromedriver was found"
        );
        eprintln!("skipped: no chromedriver (set SPUL_CHROMEDRIVER)");
        return None;
    };
    let browser = Arc::new(within(Chromium::launch(&options)).await.unwrap());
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
    within(browser.navigate(&data_url(html))).await.unwrap();
    within(settle(browser.as_ref(), SettleFrom::Load, CEILING))
        .await
        .unwrap();
    Some((browser, tree))
}

async fn close(browser: Arc<Chromium>, tree: WebTree) {
    drop(tree);
    let browser = Arc::try_unwrap(browser).unwrap_or_else(|_| panic!("browser still shared"));
    within(browser.close()).await.unwrap();
}

/// Types `text` into the field with this role and name.
async fn type_into(browser: &Chromium, tree: &WebTree, role: &str, name: &str, text: &str) {
    let mut actor = Actor::new(browser, tree, &Discard);
    actor.config.idle_ceiling = CEILING;
    within(actor.perform(&ActPerformParams {
        session: "s".into(),
        intent: Intent::Type,
        locator: Some(Locator {
            role: Some(role.into()),
            name: Some(name.into()),
            ..Locator::default()
        }),
        text: Some(text.into()),
        ..ActPerformParams::default()
    }))
    .await
    .unwrap();
}

/// The value of the only node with this role and name, as the tree has it.
async fn value_of(tree: &WebTree, role: &str, name: &str) -> Option<String> {
    fn find<'a>(node: &'a Node, role: &str, name: &str) -> Option<&'a Node> {
        if node.role == role && node.name == name {
            return Some(node);
        }
        node.children.iter().find_map(|c| find(c, role, name))
    }
    let (_, root) = within(tree.snapshot()).await.unwrap();
    let node = find(&root, role, name).expect("the field is in the tree");
    node.value.clone()
}

#[tokio::test]
async fn typing_replaces_the_text_already_in_a_field() {
    let Some((browser, tree)) = open("<label>Card number <input value='1111 2222'></label>").await
    else {
        return;
    };
    assert_eq!(
        value_of(&tree, "textbox", "Card number").await.as_deref(),
        Some("1111 2222")
    );
    type_into(&browser, &tree, "textbox", "Card number", "42").await;
    assert_eq!(
        value_of(&tree, "textbox", "Card number").await.as_deref(),
        Some("42")
    );
    close(browser, tree).await;
}

#[tokio::test]
async fn typing_replaces_every_line_of_a_text_area() {
    let Some((browser, tree)) =
        open("<label>Notes <textarea>first line\nsecond line</textarea></label>").await
    else {
        return;
    };
    assert_eq!(
        value_of(&tree, "textbox", "Notes").await.as_deref(),
        Some("first line\nsecond line")
    );
    type_into(&browser, &tree, "textbox", "Notes", "new").await;
    assert_eq!(
        value_of(&tree, "textbox", "Notes").await.as_deref(),
        Some("new")
    );
    close(browser, tree).await;
}

#[tokio::test]
async fn typing_nothing_clears_the_field() {
    let Some((browser, tree)) = open("<label>Name <input value='Ada'></label>").await else {
        return;
    };
    assert_eq!(
        value_of(&tree, "textbox", "Name").await.as_deref(),
        Some("Ada")
    );
    type_into(&browser, &tree, "textbox", "Name", "").await;
    assert_eq!(
        value_of(&tree, "textbox", "Name").await.as_deref(),
        Some("")
    );
    close(browser, tree).await;
}
