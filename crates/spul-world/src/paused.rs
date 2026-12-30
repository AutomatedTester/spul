//! Answers for the requests that Chrome's BiDi holds and takes no answer for.
//!
//! Chrome holds a worker's request on its page's session, and tells of it on
//! the worker's. Its BiDi sends the answer to whichever of the two spoke last,
//! and a worker's session knows no such command: "'Fetch.fulfillRequest' wasn't
//! found". So [`Paused`] notes which session holds each request, and gives the
//! answer there itself.
//!
//! TODO: link the Chromium bug. Once the Chrome versions that Spul supports
//! have the fix, remove this module and its use in [`crate::network`].

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
};

use base64::Engine as _;
use serde_json::{json, Value};
use spul_browser::bidi::{BidiClient, BidiError, BidiEvent};

/// Chrome's own event for a request that it holds.
pub(crate) const PAUSED: &str = "goog:cdp.Fetch.requestPaused";

/// Where Chrome holds a request.
#[derive(Debug, Clone, PartialEq)]
struct Place {
    session: Value,
    /// Chrome's name for the hold: not the request's own id.
    hold: Value,
}

/// Where Chrome holds each request, by the request's id.
#[derive(Debug, Clone, Default)]
pub(crate) struct Paused(Arc<Mutex<HashMap<String, Place>>>);

impl Paused {
    fn places(&self) -> std::sync::MutexGuard<'_, HashMap<String, Place>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes what an event says. Call it as the event comes, so that all Chrome
    /// said before it refused an answer is known by then.
    pub(crate) fn hear(&self, event: &BidiEvent) {
        let params = &event.params;
        match event.method.as_str() {
            PAUSED => {
                let said = &params["params"];
                if let Some(id) = said["networkId"].as_str() {
                    let place = Place {
                        session: params["session"].clone(),
                        hold: said["requestId"].clone(),
                    };
                    self.places().insert(id.to_owned(), place);
                }
            }
            "network.responseCompleted" | "network.fetchError" => {
                if let Some(id) = params["request"]["request"].as_str() {
                    self.places().remove(id);
                }
            }
            _ => {}
        }
    }

    /// Sends a command that answers a request, and once more to where Chrome
    /// holds the request if it looked for it in the wrong place.
    pub(crate) async fn command(
        &self,
        bidi: &BidiClient,
        method: &str,
        params: Value,
    ) -> Result<Value, BidiError> {
        let refused = match bidi.command(method, params.clone()).await {
            Err(e) if is_misdirected(&e) => e,
            done => return done,
        };
        let id = params["request"].as_str().unwrap_or_default();
        let place = self.places().get(id).cloned();
        let Some((place, (method, params))) = place.zip(in_chromes_words(method, &params)) else {
            return Err(refused);
        };
        bidi.command("goog:cdp.sendCommand", place.command(method, params))
            .await
    }
}

impl Place {
    fn command(self, method: &str, mut params: Value) -> Value {
        params["requestId"] = self.hold;
        json!({"method": method, "params": params, "session": self.session})
    }
}

/// Whether Chrome's BiDi sent an answer to a session that takes none.
fn is_misdirected(e: &BidiError) -> bool {
    matches!(e, BidiError::Command { message, .. }
        if message.contains("'Fetch.") && message.contains("wasn't found"))
}

/// A BiDi command that answers a request, as Chrome's own.
fn in_chromes_words(method: &str, params: &Value) -> Option<(&'static str, Value)> {
    Some(match method {
        "network.provideResponse" => {
            let mut own = json!({
                "responseCode": params["statusCode"],
                "responsePhrase": params["reasonPhrase"],
                "responseHeaders": headers(&params["headers"])?,
            });
            if params["body"].is_object() {
                own["body"] = in_base64(&params["body"])?;
            }
            ("Fetch.fulfillRequest", own)
        }
        "network.continueRequest" => {
            let mut own = json!({});
            if params["headers"].is_array() {
                own["headers"] = headers(&params["headers"])?;
            }
            ("Fetch.continueRequest", own)
        }
        "network.continueResponse" => ("Fetch.continueResponse", json!({})),
        "network.failRequest" => ("Fetch.failRequest", json!({"errorReason": "Failed"})),
        _ => return None,
    })
}

/// BiDi headers as Chrome's own. `None` if one is not text, which Chrome's
/// have to be.
fn headers(headers: &Value) -> Option<Value> {
    let headers = headers.as_array()?.iter().map(|h| {
        let value = &h["value"];
        (value["type"] == "string").then(|| json!({"name": h["name"], "value": value["value"]}))
    });
    headers.collect::<Option<Vec<_>>>().map(Value::from)
}

/// A BiDi body in base64.
fn in_base64(body: &Value) -> Option<Value> {
    let value = body["value"].as_str()?;
    Some(match body["type"].as_str()? {
        "base64" => json!(value),
        _ => json!(base64::engine::general_purpose::STANDARD.encode(value)),
    })
}
