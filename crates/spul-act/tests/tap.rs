//! Taps that are more than one press of the left button, in a real browser
//! (Chrome, or Firefox with `SPUL_BROWSER=firefox`), through the whole action
//! pipeline.

mod page;

use page::{by, Page};
use spul_protocol::protocol::{ActPerformParams, Button, ErrorKind, Intent, Modifier, TreeOp};

/// Its log says what the page hears of the mouse, and whether a script sent it.
const PAGE: &str = "<!doctype html><title>Orders</title>
  <p role=log id=log style=\"height: 9em\"></p>
  <button>Oak</button> <button id=ash>Ash</button>
  <script>
    const say = (what, e) => { log.textContent += `${what}${e.isTrusted ? '' : ' by script'}, `; };
    for (const type of ['click', 'dblclick', 'contextmenu', 'auxclick']) {
      addEventListener(type, (e) => {
        const held = ['ctrl', 'meta', 'alt', 'shift'].filter((k) => e[k + 'Key']);
        say([...held, type, e.target.textContent].join(' '), e);
      });
    }
    ash.addEventListener('contextmenu', (e) => {
      e.preventDefault();
      const menu = document.body.appendChild(document.createElement('div'));
      menu.setAttribute('role', 'menu');
      menu.innerHTML = '<button role=menuitem>Delete</button>';
      menu.firstChild.onclick = () => menu.remove();
    });
  </script>";

fn tap(name: &str) -> ActPerformParams {
    ActPerformParams {
        intent: Intent::Tap,
        locator: Some(by("button", name)),
        ..ActPerformParams::default()
    }
}

#[tokio::test]
async fn two_taps_in_one_are_a_double_click() {
    let Some(page) = Page::open(PAGE).await else {
        return;
    };
    let twice = ActPerformParams {
        times: Some(2),
        ..tap("Oak")
    };
    page.act(twice).await.unwrap();
    let double = ["click Oak", "click Oak", "dblclick Oak"];
    assert_eq!(page.log().await, double);

    let once = ActPerformParams {
        times: Some(1),
        ..tap("Ash")
    };
    page.act(once).await.unwrap();
    assert_eq!(page.log().await[3..], ["click Ash"]);
    page.close().await;
}

#[tokio::test]
async fn the_right_button_opens_the_pages_menu() {
    let Some(page) = Page::open(PAGE).await else {
        return;
    };
    let right = |name| ActPerformParams {
        button: Some(Button::Right),
        ..tap(name)
    };
    // The page leaves this one to the browser, whose menu is not in the way.
    page.act(right("Oak")).await.unwrap();
    page.act(right("Ash")).await.unwrap();
    let delete = ActPerformParams {
        locator: Some(by("menuitem", "Delete")),
        ..tap("Delete")
    };
    page.act(delete).await.unwrap();
    page.act(tap("Oak")).await.unwrap();
    let mut heard = page.log().await;
    // Not every system tells the page of both in the same order.
    heard[..4].sort();
    let expected = [
        "auxclick Ash",
        "auxclick Oak",
        "contextmenu Ash",
        "contextmenu Oak",
        "click Delete",
        "click Oak",
    ];
    assert_eq!(heard, expected);
    page.close().await;
}

#[tokio::test]
async fn keys_are_down_for_the_tap_alone() {
    let Some(page) = Page::open(PAGE).await else {
        return;
    };
    let holding = |keys: &[Modifier]| ActPerformParams {
        holding: Some(keys.to_vec()),
        ..tap("Oak")
    };
    page.act(holding(&[Modifier::Shift])).await.unwrap();
    page.act(holding(&[Modifier::Alt, Modifier::Shift]))
        .await
        .unwrap();
    let both = ActPerformParams {
        times: Some(2),
        ..holding(&[Modifier::ControlOrMeta])
    };
    page.act(both).await.unwrap();
    page.act(tap("Oak")).await.unwrap();
    let command = if cfg!(target_os = "macos") {
        "meta"
    } else {
        "ctrl"
    };
    let click = format!("{command} click Oak");
    let expected = [
        "shift click Oak",
        "alt shift click Oak",
        &click,
        &click,
        &format!("{command} dblclick Oak"),
        "click Oak",
    ];
    assert_eq!(page.log().await, expected);
    page.close().await;
}

#[tokio::test]
async fn a_key_is_not_left_down_when_the_tap_leads_to_another_page() {
    let away = "<script>addEventListener('mousedown', (e) => {\
                  if (e.shiftKey) location.href = 'about:blank';\
                });\
                </script>";
    let Some(page) = Page::open(&format!("{PAGE}{away}")).await else {
        return;
    };
    let shift = ActPerformParams {
        holding: Some(vec![Modifier::Shift]),
        ..tap("Oak")
    };
    let done = page.act(shift).await.unwrap();
    let whole = matches!(done.diff.ops[..], [TreeOp::Root { .. }]);
    assert!(whole, "another page came: {:?}", done.diff);
    page.show(PAGE).await;
    page.act(tap("Oak")).await.unwrap();
    assert_eq!(page.log().await, ["click Oak"]);
    page.close().await;
}

#[tokio::test]
async fn a_double_click_can_lead_to_another_page() {
    for on in ["mousedown", "click", "dblclick"] {
        let away =
            format!("<script>addEventListener('{on}', () => {{ location.href = 'about:blank'; }});</script>");
        let Some(page) = Page::open(&format!("{PAGE}{away}")).await else {
            return;
        };
        let twice = ActPerformParams {
            times: Some(2),
            ..tap("Oak")
        };
        let done = page
            .act(twice)
            .await
            .unwrap_or_else(|e| panic!("{on}: {e:?}"));
        let whole = matches!(done.diff.ops[..], [TreeOp::Root { .. }]);
        assert!(whole, "{on}: another page came: {:?}", done.diff);
        page.close().await;
    }
}

#[tokio::test]
async fn keys_are_down_wherever_the_focus_is() {
    let frame = "<iframe srcdoc='<input autofocus onfocus=&quot;parent.say(`focus`, event)&quot;>'></iframe>\
                 <script>globalThis.say = say</script>";
    let Some(page) = Page::open(&format!("{PAGE}{frame}")).await else {
        return;
    };
    let shift = ActPerformParams {
        holding: Some(vec![Modifier::Shift]),
        ..tap("Oak")
    };
    page.act(shift).await.unwrap();
    assert_eq!(page.log().await, ["focus", "shift click Oak"]);
    page.close().await;
}

#[tokio::test]
async fn only_a_tap_is_told_how_to_press() {
    let Some(page) = Page::open(PAGE).await else {
        return;
    };
    let hover = ActPerformParams {
        intent: Intent::Hover,
        times: Some(2),
        ..tap("Oak")
    };
    let thrice = ActPerformParams {
        times: Some(3),
        ..tap("Oak")
    };
    for wrong in [hover, thrice] {
        let failed = page.act(wrong).await.unwrap_err();
        assert_eq!(failed.data.kind, ErrorKind::InvalidParams);
    }
    assert_eq!(page.log().await, [""; 0]);
    page.close().await;
}
