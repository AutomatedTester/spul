//! Follows a Cypress suite that drives the browser through the endpoint.
//!
//! Cypress runs its tests inside a page, so nothing of them passes through
//! WebDriver. That page tells of each command instead, and each becomes an
//! action:
//! `{source: "cypress", id, command, args, test}` and then
//! `{source: "cypress", reply_to, ok}`, with `error` for one that failed. A
//! failure between two commands has no `reply_to`.

use std::{collections::HashMap, sync::Arc, time::Duration};

use serde_json::{json, Map, Value};
use spul_protocol::tool::ToolResult;
use tokio::time::timeout;

use crate::{
    bidi::{BidiClient, BidiEvent},
    record::Recorder,
};

/// What tells Spul of the commands, in the page.
const SCRIPT: &str = include_str!("cypress.js");
const CHANNEL: &str = "spul-cypress";
/// Tells the page that what it said has been recorded.
const ANSWER: &str = "(id) => window[Symbol.for('spul.answer')](id)";

/// Whether a BiDi command opens the page in which Cypress runs a spec file.
pub(crate) fn opens_a_spec(method: &str, params: &Value) -> bool {
    let url = params["url"].as_str().unwrap_or_default();
    method == "browsingContext.navigate" && url.contains("#/specs/runner?file=")
}

/// Whether what was recorded is Cypress running itself: a request for its own
/// files, or a message about one.
pub(crate) fn is_its_own(body: &Value) -> bool {
    let about = |key: &str| body[key].as_str().unwrap_or_default();
    let (url, text) = (about("url"), about("text"));
    let path = url.split_once("://").map_or(url, |(_, rest)| rest);
    let path = path.split_once('/').map_or("", |(_, path)| path);
    let page = path.split(['?', '#']).next() == Some("__/");
    let file = ["__/assets/", "__cypress/", "__socket"]
        .iter()
        .any(|own| path.starts_with(own));
    page || file || text.contains("/__/assets/")
}

/// Records the commands of every spec file that opens from now on.
pub(crate) async fn follow(bidi: &Arc<BidiClient>, recorder: &Arc<Recorder>) -> ToolResult<()> {
    let mut said = bidi.events_where(|e| {
        e.method == "script.message" && e.params["channel"].as_str() == Some(CHANNEL)
    });
    recorder.leave_out(is_its_own).await;
    let events = json!({"events": ["script.message"]});
    bidi.command("session.subscribe", events).await?;
    let script = json!({
        "functionDeclaration": SCRIPT,
        "arguments": [{"type": "channel", "value": {"channel": CHANNEL}}],
    });
    bidi.command("script.addPreloadScript", script).await?;
    let (bidi, recorder) = (Arc::clone(bidi), Arc::clone(recorder));
    tokio::spawn(async move {
        let mut steps = Steps::default();
        while let Some(message) = said.recv().await {
            hear(&bidi, &recorder, &message, &mut steps).await;
        }
    });
    Ok(())
}

/// The commands so far. Each spec file has a page of its own, which counts
/// from 1 again.
#[derive(Default)]
struct Steps {
    last: u64,
    /// By the page's own number, the recording's.
    ids: HashMap<u64, u64>,
}

/// Records what the page said, and answers it: the page waits.
async fn hear(bidi: &BidiClient, recorder: &Recorder, message: &BidiEvent, steps: &mut Steps) {
    let context = &message.params["source"]["context"];
    let said = message.params["data"]["value"].as_str().unwrap_or_default();
    let Ok(Value::Object(mut said)) = serde_json::from_str(said) else {
        return;
    };
    let asked = said.remove("asked");
    // How long the page holds the next command for a picture.
    let patience = said.remove("patience").and_then(|ms| ms.as_f64());
    let patience = Duration::from_millis(patience.unwrap_or_default() as u64);
    said.insert("source".into(), json!("cypress"));
    let number = |said: &Map<String, Value>, key| said.get(key).and_then(Value::as_u64);
    if let Some(id) = number(&said, "id") {
        steps.last += 1;
        steps.ids.insert(id, steps.last);
        said.insert("id".into(), json!(steps.last));
        let cause = format!("cypress-{}", steps.last);
        recorder.set_cause(Some(cause)).await;
        let _ = recorder.action(Value::Object(said)).await;
    } else {
        if let Some(step) = number(&said, "reply_to").and_then(|id| steps.ids.get(&id)) {
            said.insert("reply_to".into(), json!(step));
        }
        let _ = recorder.action(Value::Object(said)).await;
        let shot = bidi.command(
            "browsingContext.captureScreenshot",
            json!({ "context": context }),
        );
        let shot = timeout(patience, shot).await.ok().and_then(Result::ok);
        let png = shot.and_then(|shot| {
            use base64::Engine as _;
            let data = shot["data"].as_str()?;
            base64::engine::general_purpose::STANDARD.decode(data).ok()
        });
        if let Some(png) = png {
            let _ = recorder.frame(&png).await;
        }
    }
    bidi.send_and_forget(
        "script.callFunction",
        json!({
            "functionDeclaration": ANSWER,
            "arguments": [{"type": "number", "value": asked}],
            "target": {"context": context},
            "awaitPromise": false,
        }),
    );
}
