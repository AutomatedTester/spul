//! What a person answers the browser's own `confirm` and `prompt`, in a real
//! browser (Chrome, or Firefox with `SPUL_BROWSER=firefox`), through the whole
//! action pipeline.

mod page;

use std::time::Duration;

use page::{by, Page};
use spul_protocol::protocol::{ActPerformParams, Answer, ErrorKind, Intent};

/// Its log says what each dialog gave the page.
const PAGE: &str = "<!doctype html><title>Orders</title>
  <p role=log id=log style='height: 9em'></p>
  <button onclick='say(confirm(`Delete Oak?`))'>Delete</button>
  <button onclick='say(prompt(`Name?`, `Oak`)); say(confirm(`Sure?`))'>Rename</button>
  <div role=group aria-label=List tabindex=0 style='height: 50px; overflow: auto'
    onscroll='this.onscroll = null; say(confirm(`More?`))'>
    <p style='height: 300px'></p><button>Far</button></div>
  <button onclick='setTimeout(() => say(confirm(`Slow?`)), 2000)'>Slow</button>
  <button onclick='alert(`Saved`); say(`saved`)'>Save</button>
  <button onclick='setTimeout(() => say(confirm(`Late?`)), 50)'>Later</button>
  <button onclick='if (confirm(`Leave?`)) location.href = `about:blank`'>Leave</button>
  <script>
    const say = (what) => { log.textContent += `${what}, `; };
  </script>";

fn tap(name: &str, answers: Vec<Answer>) -> ActPerformParams {
    ActPerformParams {
        locator: Some(by("button", name)),
        answers: Some(answers).filter(|a| !a.is_empty()),
        ..ActPerformParams::default()
    }
}

fn text(text: &str) -> Answer {
    Answer::Text(text.into())
}

const OK: Answer = Answer::Ok(true);
const CANCEL: Answer = Answer::Ok(false);

#[tokio::test]
async fn each_dialog_gets_the_answer_the_action_says() {
    let Some(page) = Page::open(PAGE).await else {
        return;
    };
    for (name, answers) in [
        ("Delete", vec![OK]),
        ("Delete", vec![CANCEL]),
        ("Delete", vec![]),
        ("Rename", vec![text("Ash"), OK]),
        ("Rename", vec![OK]),
        ("Rename", vec![CANCEL]),
        ("Later", vec![OK]),
        ("Save", vec![]),
    ] {
        page.act(tap(name, answers)).await.unwrap();
    }
    let heard = [
        "true", "false", "false", "Ash", "true", "Oak", "false", "null", "false", "true", "saved",
    ];
    assert_eq!(page.log().await, heard);
    page.act(tap("Leave", vec![OK])).await.unwrap();
    assert!(page.root().await.children.is_empty(), "the next page");
    page.close().await;
}

#[tokio::test]
async fn an_answer_that_nothing_asked_for_fails_the_action() {
    let Some(page) = Page::open(PAGE).await else {
        return;
    };
    for (name, answers, why) in [
        ("Save", vec![OK], "opened no dialog"),
        ("Delete", vec![OK, OK], "only confirm \"Delete Oak?\""),
        ("Delete", vec![text("Oak")], "takes no text"),
    ] {
        let failed = page.act(tap(name, answers)).await.unwrap_err();
        assert_eq!(failed.data.kind, ErrorKind::NotActionable, "{failed:?}");
        assert!(failed.message.contains(why), "{}", failed.message);
    }
    // What was left over is not for the next action's dialog.
    page.act(tap("Delete", vec![])).await.unwrap();
    assert_eq!(page.log().await, ["saved", "true", "false", "false"]);
    page.close().await;
}

#[tokio::test]
async fn a_scroll_answers_too() {
    let Some(page) = Page::open(PAGE).await else {
        return;
    };
    let scroll = ActPerformParams {
        intent: Intent::Scroll,
        ..tap("Far", vec![OK])
    };
    page.act(scroll).await.unwrap();
    assert_eq!(page.log().await, ["true"]);
    page.close().await;
}

/// As when the program that asked for it is stopped.
#[tokio::test]
async fn an_action_that_is_broken_off_leaves_no_answers() {
    let Some(page) = Page::open(PAGE).await else {
        return;
    };
    let action = page.act(tap("Slow", vec![OK, OK]));
    let cut = tokio::time::timeout(Duration::from_millis(1000), action).await;
    assert!(cut.is_err(), "it was over before it was cut");
    page.act(tap("Delete", vec![])).await.unwrap();
    let log = page.log().await;
    assert!(!log.contains(&"true".to_owned()), "{log:?}");
    page.close().await;
}
