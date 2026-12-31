//! What a page hears as Spul taps and types comes from the browser, as it does
//! for a person (`isTrusted`), and never from a script. In a real browser
//! (Chrome, or Firefox with `SPUL_BROWSER=firefox`).
//!
//! These need that browser (see `LaunchOptions::try_from_env`). Without it
//! a test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as it
//! is in CI.

use std::{sync::Arc, time::Duration};

use serde_json::Value;
use spul_act::{settle, Actor, SettleFrom};
use spul_browser::{
    browser::{Browser, LaunchOptions},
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
        "trusted"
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

/// Its log says each event of the field and the button, and whether a script
/// sent it.
const PAGE: &str = "<!doctype html><title>Search</title>
  <label>Search <input></label><button>Go</button>
  <p role=log id=log></p>
  <script>
    const all = ['pointerdown', 'mousedown', 'pointerup', 'mouseup', 'click',
      'keydown', 'beforeinput', 'input', 'keyup', 'change', 'focus', 'blur'];
    for (const type of all) addEventListener(type, (e) => {
      if (!e.target.matches('input, button')) return;
      log.textContent += `${e.target.localName} ${type}${e.isTrusted ? '' : ' by script'}, `;
    }, true);
  </script>";

/// All the page heard, one event an entry.
async fn heard(tree: &WebTree) -> Vec<String> {
    fn text(node: &Node) -> String {
        let inside = node.children.iter().map(text);
        inside.fold(node.name.clone(), |a, b| a + &b)
    }
    let (_, root) = within(tree.snapshot()).await.unwrap();
    let log = root.children.iter().find(|n| n.role == "log").unwrap();
    let all = text(log);
    let events = all.split(',').map(|e| e.trim().to_owned());
    events.filter(|e| !e.is_empty()).collect()
}

#[tokio::test]
async fn a_page_hears_taps_and_typing_from_the_browser() {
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
    let whole = Arc::new(within(Browser::launch(&options)).await.unwrap());
    // A tab of its own, as each session has. Firefox never gives its first tab
    // the focus.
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
    within(browser.navigate(&data_url(PAGE))).await.unwrap();
    within(settle(browser.as_ref(), SettleFrom::Load, CEILING))
        .await
        .unwrap();

    for (intent, role, name, text) in [
        (Intent::Type, "textbox", "Search", Some("tea")),
        (Intent::Tap, "button", "Go", None),
    ] {
        let mut actor = Actor::new(browser.as_ref(), &tree, &Discard);
        actor.config.idle_ceiling = CEILING;
        within(actor.perform(&ActPerformParams {
            session: "s".into(),
            intent,
            locator: Some(Locator {
                role: Some(role.into()),
                name: Some(name.into()),
                ..Locator::default()
            }),
            text: text.map(str::to_owned),
            ..ActPerformParams::default()
        }))
        .await
        .unwrap();
    }

    let heard = heard(&tree).await;
    let press = ["pointerdown", "mousedown", "pointerup", "mouseup", "click"];
    let typed = [
        "keydown",
        "beforeinput",
        "input",
        "keyup",
        "change",
        "focus",
        "blur",
    ];
    let expected = press.iter().chain(&typed).map(|e| format!("input {e}"));
    for event in expected.chain(press.iter().map(|e| format!("button {e}"))) {
        assert!(heard.contains(&event), "no {event}: {heard:?}");
    }
    let by_script: Vec<_> = heard.iter().filter(|e| e.ends_with("by script")).collect();
    assert!(by_script.is_empty(), "{by_script:?}");

    drop(tree);
    let tab = Arc::try_unwrap(browser).unwrap_or_else(|_| panic!("tab still shared"));
    within(tab.close()).await.unwrap();
    let whole = Arc::try_unwrap(whole).unwrap_or_else(|_| panic!("browser still shared"));
    within(whole.close()).await.unwrap();
}
