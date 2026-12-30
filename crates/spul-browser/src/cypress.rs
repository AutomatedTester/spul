//! Follows a Cypress suite that drives the browser through the endpoint.
//!
//! Cypress runs its tests inside a page, so nothing of them passes through
//! WebDriver. That page tells of each command instead, and each becomes an
//! action:
//! `{source: "cypress", id, command, args, test}` and then
//! `{source: "cypress", reply_to, ok}`, with `error` for one that failed.

use std::{sync::Arc, time::Duration};

use serde_json::{json, Value};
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

/// Whether Cypress made a request to run itself: the app did not.
pub(crate) fn is_its_own(url: &str) -> bool {
    let path = url.split_once("://").map_or(url, |(_, rest)| rest);
    let path = path.split_once('/').map_or("", |(_, path)| path);
    ["__/", "__cypress/", "__socket"]
        .iter()
        .any(|own| path.starts_with(own))
}

/// Records the commands of every spec file that opens from now on. A picture
/// may take `frame`.
pub(crate) async fn follow(
    bidi: &Arc<BidiClient>,
    recorder: &Arc<Recorder>,
    frame: Duration,
) -> ToolResult<()> {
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
        let mut step = 0;
        while let Some(message) = said.recv().await {
            hear(&bidi, &recorder, &message, &mut step, frame).await;
        }
    });
    Ok(())
}

/// Records what the page said, and answers it: the page waits.
async fn hear(
    bidi: &BidiClient,
    recorder: &Recorder,
    message: &BidiEvent,
    step: &mut u64,
    frame: Duration,
) {
    let context = &message.params["source"]["context"];
    let said = message.params["data"]["value"].as_str().unwrap_or_default();
    let Ok(Value::Object(mut said)) = serde_json::from_str(said) else {
        return;
    };
    let asked = said.remove("id");
    said.insert("source".into(), json!("cypress"));
    if said.contains_key("command") {
        *step += 1;
        said.insert("id".into(), json!(step));
        recorder.set_cause(Some(format!("cypress-{step}"))).await;
        let _ = recorder.action(Value::Object(said)).await;
    } else {
        said.insert("reply_to".into(), json!(step));
        let _ = recorder.action(Value::Object(said)).await;
        let shot = bidi.command(
            "browsingContext.captureScreenshot",
            json!({ "context": context }),
        );
        let shot = timeout(frame, shot).await.ok().and_then(Result::ok);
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
