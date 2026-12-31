//! An app without a network, through BiDi emulation (`spec/platforms.md`,
//! `offline`).

use std::time::Duration;

use serde_json::json;
use spul_protocol::tool::ToolResult;

use crate::bidi::BidiClient;

/// How long to wait for the page to hear of it. It never does if the machine
/// that is to be online again has no network itself.
const HEARD_WITHIN: Duration = Duration::from_secs(1);

/// Takes the network away from the pages of `user_context`, those open now and
/// those opened later, or gives it back.
///
/// It returns once the page in `context` has had its `offline` or `online`
/// event: the browser answers before that. The answer is whether that page is
/// one that can settle. Firefox's own page for one that did not load is not: it
/// has no `load` event.
pub(crate) async fn set_offline(
    bidi: &BidiClient,
    user_context: &str,
    context: &str,
    offline: bool,
) -> ToolResult<bool> {
    let conditions = offline.then(|| json!({"type": "offline"}));
    let params = json!({"networkConditions": conditions, "userContexts": [user_context]});
    bidi.command("emulation.setNetworkConditions", params)
        .await?;
    // In a world of its own, where the app has replaced nothing. The event is
    // on its way when `onLine` changes, and comes before a timer set then.
    let heard = json!({
        "functionDeclaration": "(online) => new Promise((heard) => {
            const loads = !document.documentURI.startsWith('about:neterror');
            const changed = () => setTimeout(() => heard(loads));
            if (navigator.onLine === online) changed();
            else addEventListener(online ? 'online' : 'offline', changed, { once: true });
        })",
        "arguments": [{"type": "boolean", "value": !offline}],
        "awaitPromise": true,
        "target": {"context": context, "sandbox": "spul-network"},
    });
    // A page that goes meanwhile has nothing to hear.
    let heard = bidi.command("script.callFunction", heard);
    let heard = tokio::time::timeout(HEARD_WITHIN, heard).await;
    Ok(!matches!(heard, Ok(Ok(heard)) if heard["result"]["value"] == false))
}
