//! Choosing an option by its name, in a real browser (Chrome, or Firefox with
//! `SPUL_BROWSER=firefox`), through the whole action pipeline: in the list
//! that the browser draws for a `<select>`, and in one that the page draws.
//!
//! These need that browser (see `LaunchOptions::try_from_env`). Without it
//! a test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as it
//! is in CI.

use std::{sync::Arc, time::Duration};

use serde_json::Value;
use spul_act::{settle, ActResult, Actor, SettleFrom};
use spul_browser::{
    browser::{Browser, LaunchOptions, Tab},
    BrowserSession,
};
use spul_protocol::{
    protocol::{ActPerformParams, ActPerformResult, Error, ErrorKind, Intent, Locator, Node},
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
        "choose"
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

/// A shop's settings. The status says each event that a list was told of, and
/// whether a script sent it.
const PAGE: &str = "<!doctype html><title>Settings</title>
  <p role=status id=said></p>
  <label>Theme <select>
    <option>Auto<option>Light<option>Dark<option disabled>Sepia<option hidden>Neon
    <optgroup label=Old disabled><option>Paper</optgroup>
  </select></label>
  <label>Paper <select><option>Small<option>Small<option>Large</select></label>
  <label>Locked <select disabled><option>One<option>Two</select></label>
  <label>Toppings <select multiple size=4><option>Ham<option>Olives<option>Figs</select></label>
  <div role=listbox aria-label=Card tabindex=0>
    <div role=option onclick='this.ariaSelected = true'>Visa</div>
    <div role=option aria-disabled=true>Amex</div>
  </div>
  <label>Size <select>
    <option disabled>S<option>S<option>M
    <optgroup label=Tall><option>L</optgroup><optgroup label=Wide><option>L</optgroup>
  </select></label>
  <label>Postcode <input id=postcode></label>
  <label>Delivery <select id=delivery><option>Standard<option>Express</select></label>
  <label>Shop <select onfocus='refill(this)'><option>Leeds<option>York</select></label>
  <input role=combobox aria-label=City aria-expanded=false>
  <script>
    const told = (e) => {
      if (!e.target.matches('select')) return;
      const by = e.isTrusted ? '' : ' by script';
      said.textContent += `${e.type} ${e.target.selectedOptions[0]?.text}${by}. `;
    };
    // Lists that are filled again as they get the focus, or drawn anew.
    const refill = (list) => list.replaceChildren(...[...list.options].map((o) => new Option(o.text)));
    postcode.onchange = () => {
      const anew = delivery.cloneNode(true);
      delivery.replaceWith(anew);
    };
    for (const type of ['input', 'change']) document.addEventListener(type, told);
  </script>";

/// More kinds of list. The log says all that the page hears of the lists, and
/// whether a script sent it.
const LISTS: &str = "<!doctype html><title>Lists</title>
  <style>#own, #own::picker(select), #due, #due::picker(select), #half { appearance: base-select }</style>
  <form><label>Plain <select><option>None<option>Some<option>All</select></label></form>
  <label>Own <select id=own><option>One<option>Two<option disabled>Three<option>Four</select></label>
  <label>Shut <select id=shut><option>One<option>Two<option>Three</select></label>
  <label>Year <select id=year></select></label>
  <label>Day <select><option>Mon<option>Tue<option disabled selected>Pick<option>Wed</select></label>
  <label>Due <select id=due><option>Mon<option>Tue<option disabled selected>Pick<option>Wed</select></label>
  <label>Half <select id=half><option hidden selected>Pick<option>Mon<option>Tue<option>Wed</select></label>
  <label>Anew <select id=anew><option>One<option>Two<option>Three<option>Four</select></label>
  <label>Held <select id=held><option>One<option>Two<option>Three<option>Four</select></label>
  <label>Left <select dir=rtl><option>One<option>Two<option>Three</select></label>
  <p role=log id=log></p>
  <script>
    // The page keeps the browser's list shut, to draw its own.
    shut.onmousedown = (e) => e.preventDefault();
    // Pages that draw the list again, or put back what was chosen, as a key goes down.
    anew.onkeydown = () => anew.replaceChildren(...[...anew.options].map((o) => new Option(o.text)));
    let kept = 'One';
    held.onkeydown = () => { held.value = kept; };
    held.onchange = () => { kept = held.value; };
    for (const list of [anew, held]) list.onmousedown = (e) => e.preventDefault();
    for (let i = 2026; i > 1826; i--) year.add(new Option(i));
    const all = ['pointerdown', 'mousedown', 'mouseup', 'click', 'focus', 'blur', 'keydown', 'keyup', 'input', 'change', 'submit'];
    for (const type of all) addEventListener(type, (e) => {
      if (!e.target.closest?.('select, form')) return;
      const what = type === 'change' ? ` ${e.target.value}` : '';
      log.textContent += `${e.isTrusted ? '' : 'script '}${type}${what}, `;
    }, true);
  </script>";

/// The text of the node at the top of the page with this role.
fn text_of(root: &Node, role: &str) -> String {
    fn text(node: &Node) -> String {
        let inside = node.children.iter().map(text);
        inside.fold(node.name.clone(), |a, b| a + &b)
    }
    text(root.children.iter().find(|n| n.role == role).unwrap())
}

struct Settings {
    whole: Arc<Browser>,
    browser: Arc<Tab>,
    tree: WebTree,
}

impl Settings {
    /// The page in the browser that the environment names, if it names one.
    async fn open() -> Option<Settings> {
        Self::open_page(PAGE).await
    }

    async fn open_page(html: &str) -> Option<Settings> {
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
        within(browser.navigate(&data_url(html))).await.unwrap();
        within(settle(browser.as_ref(), SettleFrom::Load, CEILING))
            .await
            .unwrap();
        Some(Settings {
            whole,
            browser,
            tree,
        })
    }

    async fn choose(
        &self,
        role: &str,
        name: &str,
        option: Option<&str>,
    ) -> ActResult<ActPerformResult> {
        let locator = Locator {
            role: Some(role.into()),
            name: Some(name.into()),
            ..Locator::default()
        };
        self.act(Intent::Choose, locator, option).await
    }

    async fn act(
        &self,
        intent: Intent,
        locator: Locator,
        text: Option<&str>,
    ) -> ActResult<ActPerformResult> {
        let mut actor = Actor::new(self.browser.as_ref(), &self.tree, &Discard);
        actor.config.idle_ceiling = CEILING;
        within(actor.perform(&ActPerformParams {
            session: "s".into(),
            intent,
            locator: Some(locator),
            text: text.map(str::to_owned),
            ..ActPerformParams::default()
        }))
        .await
    }

    /// Choosing this has to fail, and to leave the page as it was.
    async fn cannot_choose(&self, role: &str, name: &str, option: Option<&str>) -> Error {
        let before = self.chosen().await;
        let failed = self.choose(role, name, option).await;
        let failed = failed.expect_err("nothing could be chosen");
        assert_eq!(self.chosen().await, before, "{failed:?}");
        failed
    }

    /// The names of the options selected, and what the page was told.
    async fn chosen(&self) -> (Vec<String>, String) {
        fn walk(node: &Node, chosen: &mut Vec<String>) {
            if node.role == "option" && node.states.iter().any(|s| s == "selected") {
                chosen.push(node.name.clone());
            }
            node.children.iter().for_each(|c| walk(c, chosen));
        }
        let (_, root) = within(self.tree.snapshot()).await.unwrap();
        let mut chosen = Vec::new();
        walk(&root, &mut chosen);
        (chosen, text_of(&root, "status"))
    }

    async fn close(self) {
        drop(self.tree);
        let tab = Arc::try_unwrap(self.browser).unwrap_or_else(|_| panic!("tab still shared"));
        within(tab.close()).await.unwrap();
        let whole = Arc::try_unwrap(self.whole).unwrap_or_else(|_| panic!("browser still shared"));
        within(whole.close()).await.unwrap();
    }
}

#[tokio::test]
async fn an_option_is_chosen_by_its_name() {
    let Some(page) = Settings::open().await else {
        return;
    };
    let (chosen, _) = page.chosen().await;
    assert_eq!(chosen, ["Auto", "Small", "One", "S", "Standard", "Leeds"]);
    page.choose("combobox", "Theme", Some("Dark"))
        .await
        .unwrap();
    let (chosen, said) = page.chosen().await;
    assert_eq!(chosen, ["Dark", "Small", "One", "S", "Standard", "Leeds"]);
    assert_eq!(said.trim(), "input Dark. change Dark.");
    // It is chosen already: the page is told nothing, as with a person.
    page.choose("combobox", "Theme", Some("Dark"))
        .await
        .unwrap();
    assert_eq!(page.chosen().await, (chosen, said));

    // In lists that are part of the page.
    page.choose("listbox", "Toppings", Some("Olives"))
        .await
        .unwrap();
    page.choose("listbox", "Card", Some("Visa")).await.unwrap();
    page.choose("option", "Figs", None).await.unwrap();
    let (chosen, _) = page.chosen().await;
    assert_eq!(
        chosen,
        ["Dark", "Small", "One", "Figs", "Visa", "S", "Standard", "Leeds"]
    );
    page.close().await;
}

/// What the page heard since the last look at its log.
async fn heard(page: &Settings, before: &mut String) -> String {
    let (_, root) = within(page.tree.snapshot()).await.unwrap();
    let all = text_of(&root, "log");
    let new = all.strip_prefix(before.as_str()).unwrap().to_owned();
    *before = all;
    new.trim_matches([',', ' ']).to_owned()
}

#[tokio::test]
async fn the_page_hears_of_a_choice_from_the_browser_alone() {
    let Some(page) = Settings::open_page(LISTS).await else {
        return;
    };
    page.choose("combobox", "Plain", Some("All")).await.unwrap();
    let opened = "pointerdown, mousedown, focus, mouseup, click";
    let chosen = match std::env::var("SPUL_BROWSER").as_deref() {
        // Its list hears no key of WebDriver's, so the <select> gets one.
        Ok("firefox") => "keydown, input, change All, keyup",
        // Neither does this one, and Chrome ends the press again as it shuts.
        _ if cfg!(target_os = "macos") => "mouseup, keydown, input, change All, keyup",
        // The browser's list sends a click of its own once Enter is down.
        _ => "input, change All, click, keyup",
    };
    let heard = heard(&page, &mut String::new()).await;
    assert_eq!(heard, format!("{opened}, {chosen}"));
    page.close().await;
}

#[tokio::test]
async fn an_option_is_chosen_in_any_kind_of_select() {
    let Some(page) = Settings::open_page(LISTS).await else {
        return;
    };
    let mut before = String::new();
    for (list, option, changes) in [
        ("Own", "Four", true),
        ("Own", "One", true),
        ("Own", "One", false),
        ("Shut", "Three", true),
        ("Shut", "One", true),
        ("Year", "1827", true),
        ("Year", "2026", true),
        ("Plain", "None", false),
        ("Plain", "All", true),
        ("Plain", "Some", true),
        // Up and down from one that cannot be chosen.
        ("Day", "Tue", true),
        ("Day", "Wed", true),
        ("Due", "Tue", true),
        ("Due", "Wed", true),
        ("Half", "Tue", true),
        ("Half", "Wed", true),
        ("Anew", "Four", true),
        ("Held", "Four", true),
        ("Held", "Two", true),
        ("Left", "Three", true),
        ("Left", "Two", true),
        // The first letter of both is the same.
        ("Left", "Three", true),
        // One right after the other.
        ("Year", "2025", true),
        ("Year", "2024", true),
    ] {
        page.choose("combobox", list, Some(option)).await.unwrap();
        let heard = heard(&page, &mut before).await;
        let told: Vec<_> = heard
            .split(", ")
            .filter(|e| e.starts_with("change"))
            .collect();
        let change = format!("change {option}");
        let expected = if changes {
            vec![change.as_str()]
        } else {
            vec![]
        };
        assert_eq!(told, expected, "{list}: {heard}");
        assert!(!heard.contains("script"), "{list}: {heard}");
        assert!(!heard.contains("submit"), "{list}: {heard}");
    }
    page.close().await;
}

#[tokio::test]
async fn an_option_is_found_again_in_a_list_the_page_fills_as_it_gets_the_focus() {
    let Some(page) = Settings::open().await else {
        return;
    };
    let postcode = Locator {
        role: Some("textbox".into()),
        name: Some("Postcode".into()),
        ..Locator::default()
    };
    page.act(Intent::Type, postcode, Some("LS1")).await.unwrap();
    page.choose("combobox", "Delivery", Some("Express"))
        .await
        .unwrap();
    page.choose("combobox", "Shop", Some("York")).await.unwrap();
    let (chosen, said) = page.chosen().await;
    assert!(
        chosen.ends_with(&["Express".into(), "York".into()]),
        "{chosen:?}"
    );
    let told = "input Express. change Express. input York. change York.";
    assert_eq!(said.trim(), told);
    page.close().await;
}

#[tokio::test]
async fn an_option_that_shares_its_name_is_chosen_by_a_candidate() {
    let Some(page) = Settings::open().await else {
        return;
    };
    let two = page.cannot_choose("combobox", "Size", Some("L")).await;
    assert_eq!(two.data.kind, ErrorKind::Ambiguous, "{two:?}");
    assert_eq!(two.data.candidates.len(), 2, "{two:?}");
    let wide = two.data.candidates[1].locator.clone();
    page.act(Intent::Choose, wide, Some("L")).await.unwrap();
    assert_eq!(page.chosen().await.0[3], "L");
    // Of the two called S, one is disabled.
    page.choose("combobox", "Size", Some("S")).await.unwrap();
    assert_eq!(page.chosen().await.0[3], "S");
    page.close().await;
}

#[tokio::test]
async fn choosing_never_passes_with_nothing_chosen() {
    let Some(page) = Settings::open().await else {
        return;
    };
    let missing = page.cannot_choose("combobox", "Theme", Some("Drak")).await;
    assert_eq!(missing.data.kind, ErrorKind::NotFound, "{missing:?}");
    assert!(missing.message.contains("Drak"), "{missing:?}");
    let choices = missing.data.choices.unwrap();
    assert_eq!(choices[0].value, "Dark", "{choices:?}");
    assert!(choices.iter().all(|c| c.value != "Sepia"), "{choices:?}");
    // A hidden option is not there for a person.
    for (role, list, option) in [("listbox", "Card", "Diners"), ("combobox", "Theme", "Neon")] {
        let missing = page.cannot_choose(role, list, Some(option)).await;
        assert_eq!(missing.data.kind, ErrorKind::NotFound, "{missing:?}");
    }

    let two = page.cannot_choose("combobox", "Paper", Some("Small")).await;
    assert_eq!(two.data.kind, ErrorKind::Ambiguous, "{two:?}");

    for (role, list, option) in [
        ("combobox", "Theme", "Sepia"),
        ("combobox", "Theme", "Paper"),
        ("combobox", "Locked", "Two"),
        ("listbox", "Card", "Amex"),
        // The page draws its options elsewhere, once it is open.
        ("combobox", "City", "Rome"),
    ] {
        let failed = page.cannot_choose(role, list, Some(option)).await;
        assert_eq!(failed.data.kind, ErrorKind::NotActionable, "{failed:?}");
    }
    let nameless = page.cannot_choose("combobox", "Theme", None).await;
    assert_eq!(nameless.data.kind, ErrorKind::InvalidParams, "{nameless:?}");
    let other = page.cannot_choose("option", "Ham", Some("Figs")).await;
    assert_eq!(other.data.kind, ErrorKind::InvalidParams, "{other:?}");
    page.close().await;
}
