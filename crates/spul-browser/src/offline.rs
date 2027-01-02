//! An app without a network, through BiDi emulation (`spec/platforms.md`,
//! `offline`).

use std::time::Duration;

use serde_json::json;
use spul_protocol::tool::ToolResult;
use tokio::sync::mpsc;

use crate::{
    bidi::{BidiClient, BidiError, BidiEvent},
    browser::BrowserKind,
};

/// How long to wait for the page to hear of it. It never does if the machine
/// that is to be online again has no network itself.
const HEARD_WITHIN: Duration = Duration::from_secs(1);

/// Takes the network away from the pages of `user_context`, those open now and
/// those opened later, or gives it back.
///
/// It returns once the page in `context` has had its `offline` or `online`
/// event: the browser answers before that.
pub(crate) async fn set_offline(
    bidi: &BidiClient,
    user_context: &str,
    context: &str,
    offline: bool,
) -> ToolResult<()> {
    let conditions = offline.then(|| json!({"type": "offline"}));
    let params = json!({"networkConditions": conditions, "userContexts": [user_context]});
    bidi.command("emulation.setNetworkConditions", params)
        .await?;
    // In a world of its own, where the app has replaced nothing. The event is
    // on its way when `onLine` changes, and comes before a timer set then.
    let heard = json!({
        "functionDeclaration": "(online) => new Promise((heard) => {
            const changed = () => setTimeout(heard);
            if (navigator.onLine === online) changed();
            else addEventListener(online ? 'online' : 'offline', changed, { once: true });
        })",
        "arguments": [{"type": "boolean", "value": !offline}],
        "awaitPromise": true,
        "target": {"context": context, "sandbox": "spul-network"},
    });
    // A page that goes meanwhile has nothing to hear.
    let heard = bidi.command("script.callFunction", heard);
    let _ = tokio::time::timeout(HEARD_WITHIN, heard).await;
    Ok(())
}

/// Chrome's own event for a worker that starts, which its BiDi passes on.
const ATTACHED: &str = "goog:cdp.Target.attachedToTarget";

/// The workers that the pages of a user context have started in Chrome.
///
/// From 160.0.8186 on, what Chrome is told of a page's network is not for the
/// workers it has: each is to be told for itself
/// (<https://chromium-review.googlesource.com/c/chromium/src/+/8856320>). Its
/// BiDi does so for a worker that starts, but not when the network of one that
/// runs changes, either way. So Spul does, by Chrome's own command, as BiDi has
/// none for a worker. An intercept would not do: Chrome's BiDi now and then
/// lets go of a worker's request without a word
/// (<https://issues.chromium.org/issues/600788949>). Once its BiDi tells those
/// that run (<https://issues.chromium.org/issues/601968430>), this can go.
#[derive(Debug)]
pub(crate) struct Workers {
    started: mpsc::UnboundedReceiver<BidiEvent>,
    /// Chrome's session with each.
    sessions: Vec<String>,
}

impl Workers {
    /// The events to subscribe to for this.
    pub(crate) fn events(kind: BrowserKind) -> &'static [&'static str] {
        match kind {
            BrowserKind::Chrome | BrowserKind::Edge => &[ATTACHED],
            BrowserKind::Firefox => &[],
        }
    }

    /// Those that start in `user_context` from now on.
    pub(crate) fn of(bidi: &BidiClient, user_context: &str) -> Self {
        let user_context = user_context.to_owned();
        let started = bidi.events_where(move |e| {
            let target = &e.params["params"]["targetInfo"];
            e.method == ATTACHED
                && target["type"] == "worker"
                && target["browserContextId"] == *user_context
        });
        Self {
            started,
            sessions: Vec::new(),
        }
    }

    /// Takes the network away from each of them, or gives it back.
    pub(crate) async fn set_offline(&mut self, bidi: &BidiClient, offline: bool) -> ToolResult<()> {
        while let Ok(event) = self.started.try_recv() {
            let session = event.params["params"]["sessionId"].as_str();
            self.sessions.extend(session.map(str::to_owned));
        }
        let told = self.sessions.iter().map(|session| async move {
            let params = tell(session, offline);
            match bidi.command("goog:cdp.sendCommand", params).await {
                Ok(_) => Ok(Some(session.clone())),
                // It has ended.
                Err(BidiError::Command { .. }) => Ok(None),
                Err(e) => Err(e),
            }
        });
        let told = futures_util::future::try_join_all(told).await?;
        self.sessions = told.into_iter().flatten().collect();
        Ok(())
    }
}

/// Chrome's command that takes the network from the worker of `session`, or
/// gives it back.
fn tell(session: &str, offline: bool) -> serde_json::Value {
    let every = json!({
        "urlPattern": "", "latency": 0, "downloadThroughput": -1, "uploadThroughput": -1,
    });
    let matched = if offline { vec![every] } else { vec![] };
    json!({
        "method": "Network.emulateNetworkConditionsByRule",
        "params": {"offline": offline, "matchedNetworkConditions": matched},
        "session": session,
    })
}
