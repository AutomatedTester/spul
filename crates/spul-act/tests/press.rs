//! Pressing a key by itself, in a real browser (Chrome, or Firefox with
//! `SPUL_BROWSER=firefox`), through the whole action pipeline.

mod page;

use page::{by, Page};
use spul_protocol::protocol::{ActPerformParams, ErrorKind, Intent, Locator};

/// Its log says what the page hears of the keys and what they did, and
/// whether a script sent it.
const PAGE: &str = "<!doctype html><title>Orders</title>
  <p role=log id=log></p>
  <form><label>Search <input></label></form>
  <button id=show>Open</button> <button>Close</button>
  <dialog aria-label=Order id=order><button>Keep</button></dialog>
  <script>
    const say = (what, e) => { log.textContent += `${what}${e.isTrusted ? '' : ' by script'}, `; };
    addEventListener('keydown', (e) => {
      const held = ['ctrl', 'meta', 'alt', 'shift'].filter((k) => e[k + 'Key']);
      say([...held, e.key, 'on', e.target.localName].join(' '), e);
    }, true);
    addEventListener('click', (e) => { if (e.target.localName === 'button') say(`click ${e.target.textContent}`, e); }, true);
    document.forms[0].onsubmit = (e) => { e.preventDefault(); say('submit', e); };
    order.addEventListener('close', (e) => say('closed', e));
    show.onclick = () => order.showModal();
  </script>";

fn press(key: &str, on: Option<Locator>) -> ActPerformParams {
    ActPerformParams {
        intent: Intent::Press,
        key: Some(key.into()),
        locator: on,
        ..ActPerformParams::default()
    }
}

#[tokio::test]
async fn a_key_goes_to_what_has_the_focus() {
    let Some(page) = Page::open(PAGE).await else {
        return;
    };
    // A field is given the focus first, and then has it.
    page.act(press("Enter", Some(by("textbox", "Search"))))
        .await
        .unwrap();
    page.act(press("Enter", Some(by("textbox", "Search"))))
        .await
        .unwrap();
    let at = page.act(press("Tab", None)).await.unwrap();
    let root = page.root().await;
    let search = spul_semantic::matching(&root, &by("textbox", "Search")).unwrap();
    assert_eq!(at.received_by, search[0].0.id, "the field had the focus");

    page.act(press("Shift+Tab", None)).await.unwrap();
    page.act(press("ControlOrMeta+k", None)).await.unwrap();
    page.act(press("Tab", None)).await.unwrap();
    page.act(press("Enter", Some(by("button", "Open"))))
        .await
        .unwrap();
    // The dialog holds what has the focus.
    page.act(press("Escape", Some(by("dialog", "Order"))))
        .await
        .unwrap();
    let modifier = if cfg!(target_os = "macos") {
        ["meta Meta on input", "meta k on input"]
    } else {
        ["ctrl Control on input", "ctrl k on input"]
    };
    let mut expected = vec!["Enter on input", "submit", "Enter on input", "submit"];
    expected.extend([
        "Tab on input",
        "shift Shift on button",
        "shift Tab on button",
    ]);
    expected.extend(modifier);
    expected.extend(["Tab on input", "Enter on button", "click Open"]);
    expected.extend(["Escape on button", "closed"]);
    assert_eq!(page.log().await, expected);
    page.close().await;
}

#[tokio::test]
async fn a_key_for_what_does_not_have_the_focus_is_not_pressed() {
    let Some(page) = Page::open(PAGE).await else {
        return;
    };
    let failed = page
        .act(press("Enter", Some(by("button", "Close"))))
        .await
        .unwrap_err();
    assert_eq!(failed.data.kind, ErrorKind::NotActionable);
    assert!(
        failed.message.contains("does not have the focus"),
        "{failed:?}"
    );
    let failed = page.act(press("Esc", None)).await.unwrap_err();
    assert_eq!(failed.data.kind, ErrorKind::InvalidParams);
    assert_eq!(page.log().await, [""; 0]);

    // With the focus nowhere, the page itself hears of it.
    let at = page.act(press("Escape", None)).await.unwrap();
    assert_eq!(at.received_by, page.root().await.id);
    assert_eq!(page.log().await, ["Escape on body"]);
    page.close().await;
}

#[tokio::test]
async fn a_field_that_hands_the_focus_on_is_not_said_to_get_the_key() {
    let html = PAGE.replace(
        "</form>",
        "</form><label>First <input onfocus='second.focus()'></label><label>Second <input id=second></label>",
    );
    let Some(page) = Page::open(&html).await else {
        return;
    };
    let first = press("Enter", Some(by("textbox", "First")));
    let failed = page.act(first).await.unwrap_err();
    assert_eq!(failed.data.kind, ErrorKind::NotActionable);
    assert!(
        failed.message.contains("does not have the focus"),
        "{failed:?}"
    );
    assert_eq!(page.log().await, [""; 0]);
    page.close().await;
}

#[tokio::test]
async fn a_letter_after_shift_is_its_capital_as_on_a_keyboard() {
    let Some(page) = Page::open(PAGE).await else {
        return;
    };
    let search = by("textbox", "Search");
    page.act(press("Shift+a", Some(search.clone())))
        .await
        .unwrap();
    assert_eq!(
        page.log().await,
        ["shift Shift on input", "shift A on input"]
    );
    let root = page.root().await;
    let found = spul_semantic::matching(&root, &search).unwrap();
    assert_eq!(found[0].0.value.as_deref(), Some("A"));
    page.close().await;
}
