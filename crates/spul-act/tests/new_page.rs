//! An action whose page gives way to another on the way, in a real browser
//! (Chrome, or Firefox with `SPUL_BROWSER=firefox`), through the whole
//! action pipeline.
//!
//! The new page can take the old one's place at any moment between aiming
//! and the last input. [`Slow`] holds the pipeline until it has, so each moment is
//! tested every time and not by luck.
//!
//! These need that browser (see `LaunchOptions::try_from_env`). Without it
//! a test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as it
//! is in CI.

use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

use async_trait::async_trait;
use serde_json::{json, Value};
use spul_act::{settle, ActResult, Actor, SettleFrom};
use spul_browser::{
    browser::{Browser, LaunchOptions},
    BrowserSession,
};
use spul_protocol::{
    protocol::{
        ActPerformParams, ActPerformResult, ErrorKind, Intent, Locator, Node, ProbeMessage, TreeOp,
    },
    timeline::{Origin, RunOutcome, Stream},
    tool::{ToolError, ToolResult},
};
use spul_semantic::{web::WebTree, Look, TreeSource};
use spul_timeline::{Hash, TimelineWriter};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::timeout,
};

const IDLE_PROBE: &str = include_str!("../../../probe/web/generated/idle.js");

/// The ceiling an action settles within.
const CEILING: Duration = Duration::from_secs(30);

/// Where both pages have their button.
const STYLE: &str = "<style>button { position: fixed; left: 40px; top: 40px; \
                     width: 200px; height: 80px }</style>";

/// Makes a page send itself key presses all the time, as no user does: they
/// must not be taken for the pipeline's own input.
const NOISE: &str = "<script>setInterval(() => { \
                     for (const type of ['keydown', 'keyup']) \
                     document.dispatchEvent(new KeyboardEvent(type, {bubbles: true})) \
                     }, 5)</script>";

/// A timeline that keeps nothing: these tests read the page, not the run.
struct Discard;

impl TimelineWriter for Discard {
    fn run(&self) -> &str {
        "new-page"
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

/// When the new page has taken over.
#[derive(Clone, Copy, PartialEq)]
enum Arrives {
    /// Loaded by the pointer moving over the button, before the pipeline
    /// looks again.
    AfterTheMove,
    /// Loaded by the page itself during that look, which then fails.
    DuringTheLook,
    /// Loaded by the page itself after that look, right before the press.
    BeforeThePress,
    /// Loaded by the press itself, before the page settles.
    FromThePress,
    /// Loaded by the page itself once it settled, right before the keys.
    BeforeTheKeys,
    /// Loaded by the page itself after half of the keys.
    AmongTheKeys,
}

/// The browser, waiting at one point of the pipeline for the new page.
struct Slow {
    browser: Arc<Browser>,
    arrives: Arrives,
    /// The new page.
    next: String,
}

impl Slow {
    async fn new_page(&self) {
        let on_new_page = async {
            loop {
                // Between two pages there may be no probe to answer.
                let reply = self.browser.probe_call(json!({"type": "snapshot"})).await;
                if reply.is_ok_and(|r| r["root"]["name"] == "Next") {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        within(on_new_page).await;
    }
}

/// The page's tree, read through [`Slow`]'s browser.
struct Looks<'a> {
    tree: &'a WebTree,
    slow: &'a Slow,
    taken: AtomicUsize,
}

#[async_trait]
impl TreeSource for Looks<'_> {
    async fn look(&self) -> ToolResult<Look> {
        let look = self.taken.fetch_add(1, Ordering::Relaxed);
        if look == 1 && self.slow.arrives == Arrives::DuringTheLook {
            self.slow.browser.navigate(&self.slow.next).await?;
            return Err(ToolError::Internal("the page went".into()));
        }
        self.tree.look().await
    }
    async fn hit_test(&self, x: f64, y: f64) -> ToolResult<Option<String>> {
        self.tree.hit_test(x, y).await
    }
}

#[async_trait]
impl BrowserSession for Slow {
    async fn navigate(&self, url: &str) -> ToolResult<()> {
        self.browser.navigate(url).await
    }
    async fn add_preload_script(&self, source: &str) -> ToolResult<String> {
        self.browser.add_preload_script(source).await
    }
    async fn probe_call(&self, command: Value) -> ToolResult<Value> {
        self.browser.probe_call(command).await
    }
    async fn probe_call_from(&self, command: Value) -> ToolResult<(Option<String>, Value)> {
        self.browser.probe_call_from(command).await
    }
    async fn next_probe_message(&self) -> ToolResult<ProbeMessage> {
        self.browser.next_probe_message().await
    }
    async fn document(&self) -> ToolResult<Option<String>> {
        self.browser.document().await
    }
    async fn next_probe_message_from(&self) -> ToolResult<(Option<String>, ProbeMessage)> {
        self.browser.next_probe_message_from().await
    }
    async fn show(&self) -> ToolResult<bool> {
        self.browser.show().await
    }
    async fn perform_input(&self, actions: Value) -> ToolResult<()> {
        let kind = actions[0]["actions"][0]["type"].clone();
        if kind == "pointerDown" && self.arrives == Arrives::BeforeThePress {
            self.browser.navigate(&self.next).await?;
        }
        if kind == "keyDown" && self.arrives == Arrives::BeforeTheKeys {
            self.browser.navigate(&self.next).await?;
        }
        if kind == "keyDown" && self.arrives == Arrives::AmongTheKeys {
            let mut first = actions.clone();
            let keys = first[0]["actions"].as_array_mut().unwrap();
            // Each key is a keyDown and a keyUp, after the four that select
            // all: split between two keys.
            let rest = keys.split_off(4 + (keys.len() - 4) / 4 * 2);
            let mut second = actions;
            second[0]["actions"] = Value::Array(rest);
            self.browser.perform_input(first).await?;
            self.browser.navigate(&self.next).await?;
            return self.browser.perform_input(second).await;
        }
        let mut actions = actions;
        if kind == "pointerDown" && self.arrives == Arrives::FromThePress {
            // The button is released about when the old page has gone and
            // the new one is not up, where Firefox fails the input.
            let press = actions[0]["actions"].as_array_mut().unwrap();
            press.insert(1, json!({"type": "pause", "duration": 12}));
        }
        let performed = self.browser.perform_input(actions).await;
        let leaves = match self.arrives {
            Arrives::AfterTheMove => kind == "pointerMove",
            Arrives::FromThePress => kind == "pointerDown",
            _ => false,
        };
        if leaves {
            self.new_page().await;
        }
        performed
    }
    async fn capture_frame(&self) -> ToolResult<Vec<u8>> {
        self.browser.capture_frame().await
    }
}

async fn within<T>(f: impl std::future::Future<Output = T>) -> T {
    timeout(Duration::from_secs(60), f)
        .await
        .expect("timed out")
}

/// Serves a page with a "Pay" button and a "Card" field, and at `/next` a page
/// that has, at the same place, a button named `next` that says so when it is
/// pressed, and a "Note" field with the focus. At `/leaves`, moving the
/// pointer over "Pay" or pressing "Card" goes to `/next`.
async fn serve(next: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = tcp.read(&mut buf).await.unwrap_or(0);
                let html = if buf[..n].starts_with(b"GET /next") {
                    format!(
                        "<!doctype html><title>Next</title>{STYLE}\
                         <button onclick=\"document.querySelector('h1').textContent = \
                         'Pressed'\">{next}</button><h1>Untouched</h1>\
                         <input aria-label=Note autofocus>"
                    )
                } else {
                    let leave = if buf[..n].starts_with(b"GET /leaves") {
                        "location.href = '/next'"
                    } else {
                        ""
                    };
                    format!(
                        "<!doctype html><title>First</title>{STYLE}{NOISE}\
                         <button onmouseover=\"{leave}\">Pay</button>\
                         <input aria-label=Card onpointerdown=\"{leave}\">"
                    )
                };
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{html}",
                    html.len()
                );
                let _ = tcp.write_all(reply.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}/")
}

/// What the action replied, and what the new page shows after it.
struct Acted {
    reply: ActResult<ActPerformResult>,
    heading: String,
    /// What the "Note" field holds.
    note: String,
}

/// Taps "Pay", whose page gives way to one with a button named `next`.
async fn tap_pay(next: &'static str, arrives: Arrives) -> Option<Acted> {
    act(Intent::Tap, "button", "Pay", None, next, arrives).await
}

/// Types into "Card", whose page gives way to one with another field.
async fn type_card(arrives: Arrives) -> Option<Acted> {
    let text = Some("4242".to_owned());
    act(Intent::Type, "textbox", "Card", text, "Go", arrives).await
}

async fn act(
    intent: Intent,
    role: &str,
    name: &str,
    text: Option<String>,
    next: &'static str,
    arrives: Arrives,
) -> Option<Acted> {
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
    let browser = Arc::new(within(Browser::launch(&options)).await.unwrap());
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
    let site = serve(next).await;
    let first = match arrives {
        Arrives::AfterTheMove | Arrives::FromThePress => format!("{site}leaves"),
        _ => site.clone(),
    };
    within(browser.navigate(&first)).await.unwrap();
    within(settle(browser.as_ref(), SettleFrom::Load, CEILING))
        .await
        .unwrap();

    let slow = Slow {
        browser: browser.clone(),
        arrives,
        next: format!("{site}next"),
    };
    let looks = Looks {
        tree: &tree,
        slow: &slow,
        taken: AtomicUsize::new(0),
    };
    let mut actor = Actor::new(&slow, &looks, &Discard);
    actor.config.idle_ceiling = CEILING;
    let reply = within(actor.perform(&ActPerformParams {
        session: "s".into(),
        intent,
        locator: Some(Locator {
            role: Some(role.into()),
            name: Some(name.into()),
            ..Locator::default()
        }),
        text,
        ..ActPerformParams::default()
    }))
    .await;
    if arrives == Arrives::FromThePress {
        // The button is no longer down: the new page's own takes a press.
        let mut actor = Actor::new(browser.as_ref(), &tree, &Discard);
        actor.config.idle_ceiling = CEILING;
        within(actor.perform(&ActPerformParams {
            session: "s".into(),
            intent: Intent::Tap,
            locator: Some(Locator {
                role: Some("button".into()),
                name: Some(next.into()),
                ..Locator::default()
            }),
            ..ActPerformParams::default()
        }))
        .await
        .unwrap();
    }
    let (_, root) = within(tree.snapshot()).await.unwrap();
    let find = |role| find(&root, role).expect("the new page has a heading and a field");
    let heading = find("heading").name.clone();
    let note = find("textbox").value.clone().unwrap_or_default();

    drop((slow, tree));
    let browser = Arc::try_unwrap(browser).unwrap_or_else(|_| panic!("browser still shared"));
    within(browser.close()).await.unwrap();
    Some(Acted {
        reply,
        heading,
        note,
    })
}

fn find<'t>(node: &'t Node, role: &str) -> Option<&'t Node> {
    if node.role == role {
        return Some(node);
    }
    node.children.iter().find_map(|c| find(c, role))
}

#[tokio::test]
async fn a_page_that_arrives_after_the_move_is_not_pressed_in_the_old_ones_place() {
    let Some(tapped) = tap_pay("Delete account", Arrives::AfterTheMove).await else {
        return;
    };
    assert_eq!(tapped.heading, "Untouched");
    let err = tapped.reply.unwrap_err();
    assert_eq!(err.data.kind, ErrorKind::NotFound, "{err:?}");
}

#[tokio::test]
async fn a_page_that_arrives_while_the_last_one_is_read_is_not_a_tool_error() {
    let Some(tapped) = tap_pay("Delete account", Arrives::DuringTheLook).await else {
        return;
    };
    assert_eq!(tapped.heading, "Untouched");
    let err = tapped.reply.unwrap_err();
    assert_eq!(err.data.kind, ErrorKind::NotFound, "{err:?}");
}

#[tokio::test]
async fn a_new_page_with_the_same_button_is_aimed_at_afresh() {
    let Some(tapped) = tap_pay("Pay", Arrives::AfterTheMove).await else {
        return;
    };
    assert_eq!(tapped.heading, "Pressed");
    let reply = tapped.reply.unwrap();
    // The last page's nodes have nothing to do with this one's.
    assert!(
        matches!(reply.diff.ops.as_slice(), [TreeOp::Root { .. }]),
        "{:?}",
        reply.diff
    );
}

#[tokio::test]
async fn a_press_that_lands_on_a_new_page_is_not_a_pass() {
    let Some(tapped) = tap_pay("Delete account", Arrives::BeforeThePress).await else {
        return;
    };
    let err = tapped.reply.unwrap_err();
    assert_eq!(err.data.kind, ErrorKind::NotActionable, "{err:?}");
    assert!(err.message.contains("new page"), "{err:?}");
}

#[tokio::test]
async fn nothing_is_typed_into_a_page_that_pressing_the_field_loaded() {
    let Some(typed) = type_card(Arrives::FromThePress).await else {
        return;
    };
    assert_eq!(typed.note, "");
    assert_eq!(typed.heading, "Pressed");
    let err = typed.reply.unwrap_err();
    assert_eq!(err.data.kind, ErrorKind::NotActionable, "{err:?}");
    assert!(err.message.contains("new page"), "{err:?}");
}

#[tokio::test]
async fn keys_that_land_on_a_new_page_are_not_a_pass() {
    for arrives in [Arrives::AmongTheKeys, Arrives::BeforeTheKeys] {
        let Some(typed) = type_card(arrives).await else {
            return;
        };
        let err = typed.reply.unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotActionable, "{err:?}");
        assert!(err.message.contains("new page"), "{err:?}");
    }
}
