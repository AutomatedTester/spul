//! Answers for the requests that Chrome's BiDi holds and takes no answer for.
//!
//! Chrome holds a worker's request on its page's session, and tells of it on
//! the worker's. Its BiDi sends the answer to whichever of the two spoke last,
//! and a worker's session knows no such command: "'Fetch.fulfillRequest' wasn't
//! found". So [`Paused`] notes which session holds each request, and gives the
//! answer there itself.
//!
//! A way around <https://issues.chromium.org/issues/601468950>: once the Chrome
//! versions that Spul supports have the fix, remove this module and its use in
//! [`crate::network`].

use std::{
    collections::{HashMap, HashSet},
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

/// What Chrome said of the requests it holds.
#[derive(Debug, Default)]
struct Holds {
    /// Where it holds each, by the request's id, until the request ends.
    places: HashMap<String, Place>,
    /// Whether it said anything of the kind, ever.
    heard: bool,
    /// The requests that got their response from here. Chrome's BiDi thinks
    /// that they wait for one until they end.
    given: HashSet<String>,
}

/// Where Chrome holds each request.
#[derive(Debug, Clone, Default)]
pub(crate) struct Paused(Arc<Mutex<Holds>>);

impl Paused {
    fn holds(&self) -> std::sync::MutexGuard<'_, Holds> {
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
                    let mut holds = self.holds();
                    holds.heard = true;
                    holds.places.insert(id.to_owned(), place);
                }
            }
            "network.responseCompleted" | "network.fetchError" => {
                if let Some(id) = params["request"]["request"].as_str() {
                    let mut holds = self.holds();
                    holds.places.remove(id);
                    holds.given.remove(id);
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
        let id = params["request"].as_str().unwrap_or_default().to_owned();
        let refused = match bidi.command(method, params.clone()).await {
            Err(e) if is_misdirected(&e) => e,
            // Nothing holds a response that was given: there is none to let go.
            Err(BidiError::Command { error, .. })
                if error == "invalid argument"
                    && method == "network.continueResponse"
                    && self.holds().given.contains(&id) =>
            {
                return Ok(Value::Null)
            }
            done => return done,
        };
        let (place, heard) = {
            let holds = self.holds();
            (holds.places.get(&id).cloned(), holds.heard)
        };
        let Some(place) = place else {
            // It has ended: the page gave up on it.
            return Err(if heard { gone(refused) } else { refused });
        };
        let Some((own, params)) = in_chromes_words(method, &params) else {
            return Err(refused);
        };
        let done = bidi
            .command("goog:cdp.sendCommand", place.command(own, params))
            .await?;
        if method == "network.provideResponse" {
            self.holds().given.insert(id);
        }
        Ok(done)
    }
}

/// `refused` as BiDi says it of a request that is no more.
fn gone(refused: BidiError) -> BidiError {
    match refused {
        BidiError::Command {
            method, message, ..
        } => BidiError::Command {
            method,
            error: "no such request".to_owned(),
            message,
        },
        other => other,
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
