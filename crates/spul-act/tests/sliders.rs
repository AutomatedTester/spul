//! Setting a slider, in a real browser (Chrome, or Firefox with
//! `SPUL_BROWSER=firefox`), through the whole action pipeline.

mod page;

use page::{by, Page};
use spul_protocol::protocol::{ActPerformParams, ErrorKind, Intent};

/// Its log says each value that the page hears of, and whether a script sent it.
const PAGE: &str = "<!doctype html><title>Player</title>
  <p role=log id=log></p>
  <label>Volume <input type=range value=20></label>
  <label>Price <input type=range min=0 max=1000 step=5 value=0></label>
  <label>Zoom <input type=range min=0.5 max=3 step=0.1 value=1></label>
  <label>Balance <input type=range min=-10 max=0 value=-5></label>
  <label>Odd <input type=range min=3 max=50 step=4></label>
  <label>Backwards <input type=range dir=rtl></label>
  <label>Upright <input type=range style='writing-mode: vertical-lr; direction: rtl'></label>
  <label>First <input type=range step=4 value=2></label>
  <label>Seconds <input type=range min=1700000000 max=1700000100 step=5></label>
  <label>Shy <input type=range onmousedown='event.preventDefault()' value=80></label>
  <label>Money <input type=range max=1000000></label>
  <label>Stuck <input type=range onkeydown='event.preventDefault()'></label>
  <div role=slider tabindex=0 aria-label=Drawn aria-valuenow=3 aria-valuemin=0 aria-valuemax=9>3</div>
  <script>
    addEventListener('change', (e) => { log.textContent += `${e.target.value}${e.isTrusted ? '' : ' by script'}, `; });
  </script>";

fn set(name: &str, text: &str) -> ActPerformParams {
    ActPerformParams {
        session: String::new(),
        intent: Intent::Type,
        locator: Some(by("slider", name)),
        text: Some(text.into()),
        key: None,
        files: None,
        to: None,
        max_bytes: None,
    }
}

async fn value_of(page: &Page, name: &str) -> String {
    let root = page.root().await;
    let found = spul_semantic::matching(&root, &by("slider", name)).unwrap();
    found[0].0.value.clone().unwrap_or_default()
}

#[tokio::test]
async fn a_slider_is_set_to_the_value_that_is_typed() {
    let Some(page) = Page::open(PAGE).await else {
        return;
    };
    for (name, value) in [
        ("Volume", "73"),
        ("Volume", "0"),
        ("Volume", "100"),
        // Where a press leaves it.
        ("Volume", "50"),
        ("Price", "345"),
        ("Zoom", "2.3"),
        ("Balance", "-2"),
        ("Odd", "43"),
        ("Backwards", "31"),
        ("Upright", "88"),
        ("First", "14"),
        ("First", "74"),
        ("Seconds", "1700000005"),
        ("Money", "100000"),
    ] {
        let done = page.act(set(name, value)).await;
        done.unwrap_or_else(|e| panic!("{name} {value}: {e:?}"));
        assert_eq!(value_of(&page, name).await, value, "{name}");
    }
    let log = page.log().await;
    assert!(
        !log.is_empty() && log.iter().all(|entry| !entry.contains("script")),
        "{log:?}"
    );
    page.close().await;
}

#[tokio::test]
async fn what_a_slider_does_not_take_is_no_pass() {
    let Some(page) = Page::open(PAGE).await else {
        return;
    };
    for (name, text, kind, why) in [
        ("Volume", "101", ErrorKind::InvalidParams, "such as 100"),
        ("Volume", "loud", ErrorKind::InvalidParams, "such as 50"),
        ("Volume", "", ErrorKind::InvalidParams, "such as 50"),
        ("Volume", "70\n", ErrorKind::InvalidParams, "such as"),
        ("Volume", "0x10", ErrorKind::InvalidParams, "such as"),
        (
            "Seconds",
            "1700000001",
            ErrorKind::InvalidParams,
            "1700000000",
        ),
        // The one before has the focus still.
        ("Shy", "70", ErrorKind::ToolError, "the focus"),
        ("Price", "12", ErrorKind::InvalidParams, "such as 10"),
        ("Money", "455000", ErrorKind::ToolError, "\"Money\""),
        ("Stuck", "70", ErrorKind::ToolError, "kept the keys"),
        ("Drawn", "7", ErrorKind::NotActionable, "no \"type\" action"),
    ] {
        let failed = page.act(set(name, text)).await.unwrap_err();
        assert_eq!(failed.data.kind, kind, "{name}: {failed:?}");
        assert!(failed.message.contains(why), "{}", failed.message);
    }
    page.close().await;
}

/// A press would move it before the key does.
#[tokio::test]
async fn a_key_for_a_slider_waits_for_the_focus() {
    let Some(page) = Page::open(PAGE).await else {
        return;
    };
    let press = ActPerformParams {
        intent: Intent::Press,
        text: None,
        key: Some("ArrowUp".into()),
        ..set("Volume", "")
    };
    let failed = page.act(press.clone()).await.unwrap_err();
    assert_eq!(failed.data.kind, ErrorKind::NotActionable, "{failed:?}");
    assert_eq!(value_of(&page, "Volume").await, "20");
    page.act(set("Volume", "30")).await.unwrap();
    page.act(press).await.unwrap();
    assert_eq!(value_of(&page, "Volume").await, "31");
    page.close().await;
}
