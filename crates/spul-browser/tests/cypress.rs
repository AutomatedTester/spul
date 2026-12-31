//! A Cypress suite's steps, recorded from Cypress's own page.
//!
//! The page here stands in for Cypress: it runs commands as Cypress does and
//! tells of them as Cypress does.

mod support;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use spul_protocol::timeline::Stream;
use support::{endpoint, http, serve, within, FakeTimeline};
use tokio_tungstenite::tungstenite::Message;

/// Runs three commands, of which the last fails, and then says so.
const RUNNER: &str = r#"<body><script>
// The tests are in a frame, and so is what they give to a command.
const Frame = document.body.appendChild(document.createElement("iframe")).contentWindow.Object;
const heard = {};
const emit = async (event, ...args) => { for (const on of heard[event] ?? []) await on(...args); };
const command = (attributes) => ({ get: (name) => attributes[name] });
window.Cypress = {
  on: (event, handler) => (heard[event] ??= []).push(handler),
  currentTest: { titlePath: ["shop", "pays"] },
};
(async () => {
  fetch("/__/assets/runner.js");
  await fetch("/api/basket");
  await emit("command:start:async", command({ name: "visit", args: ["/"] }));
  document.body.style.background = "red";
  await emit("command:end", command({ name: "visit" }));
  const click = { name: "click", args: [Frame.assign(new Frame(), { force: true }), document.body, () => 1] };
  await emit("command:start:async", command(click));
  document.body.style.background = "blue";
  await emit("command:end", command(click));
  // Cypress adds commands of its own to a test's.
  const own = command({ name: "end-logGroup", args: [] });
  await emit("command:start:async", own);
  await emit("command:end", own);
  // What the app does between two commands can fail a test, too.
  await emit("command:failed", click, new Error("the app broke"));
  const endless = [];
  endless.push(endless);
  const odd = { get trap() { throw new Error("no"); } };
  const wrap = command({ name: "wrap", args: ["\ud83d", endless, odd, /pa[iy]d/] });
  await emit("command:start:async", wrap);
  await emit("command:end", wrap);
  const contains = command({ name: "contains", args: ["Paid"] });
  await emit("command:start:async", contains);
  await emit("command:failed", contains, new Error("never found it"));
  await emit("test:after:run:async");
  document.title = "done";
})();
</script>"#;

fn bodies(timeline: &FakeTimeline, stream: Stream) -> Vec<Value> {
    let events = timeline.events();
    let kept = events.iter().filter(|e| e.stream == stream);
    kept.map(|e| e.body.clone()).collect()
}

#[tokio::test]
async fn each_command_of_cypress_is_a_step_with_a_picture() {
    let Some((endpoint, timeline)) = endpoint().await else {
        return;
    };
    let addr = endpoint.local_addr();
    let caps = json!({"capabilities": {"alwaysMatch": {"webSocketUrl": true}}});
    let (_, created) = within(http(addr, "POST", "/session", Some(caps))).await;
    let created = &created["value"];
    let socket = created["capabilities"]["webSocketUrl"].as_str().unwrap();
    let (mut bidi, _) = tokio_tungstenite::connect_async(socket).await.unwrap();
    let mut id = 0;
    let mut send = async |method: &str, params: Value| {
        id += 1;
        let command = json!({"id": id, "method": method, "params": params});
        bidi.send(Message::Text(command.to_string().into()))
            .await
            .unwrap();
        loop {
            let message = within(bidi.next()).await.unwrap().unwrap();
            let message: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
            if message["id"] == id {
                assert_eq!(message["type"], "success", "{message}");
                return message["result"].clone();
            }
        }
    };
    let tree = send("browsingContext.getTree", json!({})).await;
    let context = &tree["contexts"][0]["context"];
    let url = format!("{}#/specs/runner?file=a.cy.js", serve(RUNNER).await);
    let load = json!({"context": context, "url": url, "wait": "complete"});
    send("browsingContext.navigate", load).await;
    let done = json!({
        "expression": "new Promise((done) => { const look = () => \
            document.title === 'done' ? done() : requestAnimationFrame(look); look(); })",
        "target": {"context": context},
        "awaitPromise": true,
    });
    send("script.evaluate", done).await;

    let actions = bodies(&timeline, Stream::Action);
    let steps: Vec<&Value> = actions
        .iter()
        .filter(|a| a["source"] == "cypress")
        .collect();
    let test = "shop > pays";
    assert_eq!(
        steps,
        [
            &json!({"source": "cypress", "id": 1, "command": "visit", "args": ["/"], "test": test}),
            &json!({"source": "cypress", "reply_to": 1, "ok": true}),
            &json!({"source": "cypress", "id": 2, "command": "click",
                "args": [{"force": true}, "<body>", "function"], "test": test}),
            &json!({"source": "cypress", "reply_to": 2, "ok": true}),
            &json!({"source": "cypress", "ok": false, "error": "the app broke"}),
            &json!({"source": "cypress", "id": 3, "command": "wrap",
                "args": ["\u{fffd}", [["object"]], {"trap": "unreadable"}, "/pa[iy]d/"], "test": test}),
            &json!({"source": "cypress", "reply_to": 3, "ok": true}),
            &json!({"source": "cypress", "id": 4, "command": "contains",
                "args": ["Paid"], "test": test}),
            &json!({"source": "cypress", "reply_to": 4, "ok": false, "error": "never found it"}),
        ]
    );
    // Red, and then blue four times.
    let pictures: Vec<Value> = bodies(&timeline, Stream::Frame);
    assert_eq!(pictures.len(), 5, "{pictures:?}");
    assert_ne!(pictures[0], pictures[1]);
    // What Cypress does to run itself is not the test's.
    let told = json!([actions, bodies(&timeline, Stream::Network)]).to_string();
    assert!(told.contains("/api/basket"), "{told}");
    for own in ["/__/assets", "script.evaluate", "browsingContext.navigate"] {
        assert!(!told.contains(own), "{own}: {told}");
    }
}
