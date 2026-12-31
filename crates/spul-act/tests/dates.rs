//! Typing into date and time inputs, in a real browser (Chrome, or Firefox with
//! `SPUL_BROWSER=firefox`), through the whole action pipeline.

mod page;

use page::{by, Page};
use serde_json::json;
use spul_protocol::protocol::{ActPerformParams, ErrorKind, Intent};

/// Its log says each value that the page hears of, and whether a script sent it.
const PAGE: &str = "<!doctype html><title>Booking</title>
  <p role=log id=log></p>
  <label>Day <input type=date></label>
  <label>Leaving <input type=date value=2020-02-29></label>
  <label>Time <input type=time value=10:11></label>
  <label>Exact <input type=time step=1></label>
  <label>Finest <input type=time step=0.001></label>
  <label>Start <input type=datetime-local></label>
  <label>Month <input type=month></label>
  <label>Week <input type=week value=2020-W11></label>
  <label>This year <input type=date min=2026-01-01 max=2026-12-31></label>
  <label>This month <input type=date min=2026-12-01 max=2026-12-31></label>
  <label>From now <input type=date min=2026-12-31></label>
  <label>Next stay <input type=datetime-local min=2026-12-01T10:00 max=2026-12-31T18:00></label>
  <label>Hour <input type=time step=3600></label>
  <label>Quarter <input type=time step=900></label>
  <label>Shift <input type=time min=09:00 max=11:30></label>
  <label>Lesson <input type=time min=09:00 max=09:45></label>
  <label>Night <input type=time min=22:00 max=05:00></label>
  <label>Term <input type=week min=2026-W02 max=2026-W20></label>
  <label>Since <input type=time min=09:00:30></label>
  <label>Landing <input type=datetime-local value=1969-07-20T20:17:40></label>
  <label>Picker <input type=date onfocus='this.showPicker()'></label>
  <label>Pressed <input type=time value=10:11 onclick='this.showPicker()'></label>
  <div role=textbox aria-label=Wrap tabindex=-1 onclick='this.firstChild.focus()'><input type=date aria-label=Inner></div>
  <label>Colour <input type=color></label>
  <label>Shut <input type=date readonly></label>
  <script>
    addEventListener('input', (e) => { log.textContent += `${e.target.value}${e.isTrusted ? '' : ' by script'}, `; });
  </script>";

fn type_into(name: &str, text: &str) -> ActPerformParams {
    ActPerformParams {
        session: String::new(),
        intent: Intent::Type,
        locator: Some(by("textbox", name)),
        text: Some(text.into()),
        key: None,
        files: None,
        to: None,
        max_bytes: None,
    }
}

async fn value_of(page: &Page, name: &str) -> String {
    let root = page.root().await;
    let found = spul_semantic::matching(&root, &by("textbox", name)).unwrap();
    found[0].0.value.clone().unwrap_or_default()
}

#[tokio::test]
async fn a_date_or_time_is_typed_as_its_value() {
    let Some(page) = Page::open(PAGE).await else {
        return;
    };
    for (name, text, value) in [
        ("Day", "2026-12-31", "2026-12-31"),
        // One that is there gives way, to a day that its month has not.
        ("Day", "2024-02-29", "2024-02-29"),
        ("Leaving", "2027-01-05", "2027-01-05"),
        ("Leaving", "", ""),
        ("Time", "14:30", "14:30"),
        ("Time", "00:05", "00:05"),
        ("Time", "12:00", "12:00"),
        ("Time", "09:07", "09:07"),
        ("Time", "23:59", "23:59"),
        ("Exact", "14:30:15", "14:30:15"),
        ("Exact", "08:00", "08:00:00"),
        ("Finest", "14:30:15.025", "14:30:15.025"),
        ("Start", "2026-12-31T14:30", "2026-12-31T14:30"),
        ("Start", "2026-01-02T00:00", "2026-01-02T00:00"),
        // Firefox has no parts for these, and takes them as a text.
        ("Month", "2026-12", "2026-12"),
        ("Week", "2026-W53", "2026-W53"),
        ("This year", "2026-03-04", "2026-03-04"),
        ("This year", "2027-03-04", "2027-03-04"),
        ("This month", "2026-12-24", "2026-12-24"),
        ("From now", "2027-02-03", "2027-02-03"),
        ("Next stay", "2026-12-24T12:15", "2026-12-24T12:15"),
        ("Hour", "15:00", "15:00"),
        ("Hour", "15:10", "15:10"),
        ("Quarter", "15:45", "15:45"),
        ("Shift", "10:20", "10:20"),
        ("Shift", "13:20", "13:20"),
        ("Lesson", "09:30", "09:30"),
        ("Night", "23:30", "23:30"),
        ("Term", "2026-W07", "2026-W07"),
        ("Since", "14:30:30", "14:30:30"),
        ("Landing", "1969-07-21T02:56:15", "1969-07-21T02:56:15"),
        ("Picker", "2026-12-31", "2026-12-31"),
        ("Pressed", "14:30", "14:30"),
    ] {
        let typed = page.act(type_into(name, text)).await;
        typed.unwrap_or_else(|e| panic!("{name} {text}: {e:?}"));
        let has = value_of(&page, name).await;
        assert_eq!(has.trim_end_matches(":00.000"), value, "{name}");
    }
    let log = page.log().await;
    assert!(
        !log.is_empty() && log.iter().all(|entry| !entry.contains("script")),
        "{log:?}"
    );
    page.close().await;
}

#[tokio::test]
async fn what_a_field_does_not_take_is_no_pass() {
    let Some(page) = Page::open(PAGE).await else {
        return;
    };
    for (name, text, kind, why) in [
        ("Day", "31/12/2026", ErrorKind::InvalidParams, "2026-12-31"),
        ("Day", "2026-02-30", ErrorKind::InvalidParams, "2026-12-31"),
        ("Time", "half past two", ErrorKind::InvalidParams, "14:30"),
        ("Time", "14:30:15", ErrorKind::InvalidParams, "14:30"),
        ("Colour", "#ff0000", ErrorKind::ToolError, "no keys set it"),
        ("Shut", "2026-12-31", ErrorKind::ToolError, "\"Shut\""),
    ] {
        let failed = page.act(type_into(name, text)).await.unwrap_err();
        assert_eq!(failed.data.kind, kind, "{name}: {failed:?}");
        assert!(failed.message.contains(why), "{}", failed.message);
    }
    assert_eq!(page.log().await, [""; 0]);
    page.close().await;
}

/// The keys go to what has the focus, whatever was pressed.
#[tokio::test]
async fn a_date_goes_to_the_field_that_has_the_focus() {
    let Some(page) = Page::open(PAGE).await else {
        return;
    };
    page.act(type_into("Wrap", "2026-12-31")).await.unwrap();
    assert_eq!(value_of(&page, "Inner").await, "2026-12-31");
    page.close().await;

    let html = "<!doctype html><p role=log></p>
      <label>Day <input type=date value=2026-12-31 onfocus='other.focus()'></label>
      <label>Other <input id=other></label>";
    let page = Page::open(html).await.unwrap();
    let failed = page.act(type_into("Day", "2026-12-31")).await.unwrap_err();
    assert_eq!(failed.data.kind, ErrorKind::ToolError, "{failed:?}");
    assert_eq!(value_of(&page, "Other").await, "");
    page.close().await;
}

/// The first digit of the 31st makes the 3rd.
#[tokio::test]
async fn a_page_that_leaves_with_part_of_the_date_is_no_pass() {
    let html = "<!doctype html><title>Search</title><p role=log></p>
      <label>Day <input type=date
        onchange='if (!window.gone && this.value) { gone = 1; location = \"about:blank\"; }'></label>";
    let Some(page) = Page::open(html).await else {
        return;
    };
    let typed = page.act(type_into("Day", "2026-12-31")).await;
    // Firefox tells the page of the change once the date is whole.
    if std::env::var("SPUL_BROWSER").as_deref() != Ok("firefox") {
        let failed = typed.unwrap_err();
        assert_eq!(failed.data.kind, ErrorKind::NotActionable, "{failed:?}");
    } else {
        typed.unwrap();
    }
    page.close().await;
}

/// The page is told the language of the test's device. The browser's own
/// controls keep theirs.
#[tokio::test]
async fn a_device_with_another_language_changes_nothing() {
    let Some(page) = Page::open(PAGE).await else {
        return;
    };
    let japanese = json!({"locale": "ja-JP", "contexts": [page.browser.context()]});
    let bidi = page.browser.bidi();
    bidi.command("emulation.setLocaleOverride", japanese)
        .await
        .unwrap();
    page.act(type_into("Day", "2026-12-31")).await.unwrap();
    assert_eq!(value_of(&page, "Day").await, "2026-12-31");
    page.close().await;
}
