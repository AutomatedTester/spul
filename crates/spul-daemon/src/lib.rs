//! The daemon's protocol front: JSON-RPC 2.0 over WebSocket.
//!
//! [`serve`] owns the transport, request parsing, params validation against
//! the spec, and error shaping. What each method does is up to a
//! [`Dispatch`] implementation: [`Daemon`] in front of an
//! [`engine::Engine`], or [`mock::Mock`] for building clients. Keeping the
//! two apart means every client sees the same errors whichever dispatcher
//! answers.
//!
//! Each connection serves its requests concurrently, so a long `test.run`
//! does not hold up a `timeline.query`. Calls on one session still run one
//! at a time. Closing a connection cancels every call it has in flight.

pub mod bound;
mod caller;
mod daemon;
pub mod engine;
pub mod handle;
pub mod mock;
pub mod promote;

pub use daemon::Daemon;

use std::sync::Arc;

use async_trait::async_trait;
use std::panic::AssertUnwindSafe;

use futures_util::{FutureExt, SinkExt, StreamExt};
use serde_json::Value;
use spul_protocol::{
    protocol::{Capability, Choice, Error, ErrorKind, Method, NextCall, Request, Response},
    validate::{errors, Schema},
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{mpsc, Semaphore},
    task::JoinSet,
};
use tokio_tungstenite::tungstenite::Message;

/// Answers one method call. Params have already been checked against the
/// method's schema definition.
#[async_trait]
pub trait Dispatch: Send + Sync + 'static {
    async fn call(&self, method: Method, params: Value) -> Result<Value, Error>;
}

/// The error for a call that needs capabilities the session was not
/// granted: `needed` are those it lacks, `granted` what it has, and `what`
/// says, in a few words, what needed them. The error lists `needed` as its
/// choices, and its next call starts a session granted both.
pub fn capability_denied(needed: &[Capability], granted: &[Capability], what: &str) -> Error {
    let name = |c: &Capability| {
        serde_json::to_value(c)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default()
    };
    let listed: Vec<String> = needed.iter().map(name).collect();
    let both: Vec<String> = Capability::ALL
        .iter()
        .filter(|c| needed.contains(c) || granted.contains(c))
        .map(name)
        .collect();
    let mut error = Error::new(
        ErrorKind::CapabilityDenied,
        format!(
            "{what}, which needs {}; the session was not granted {}",
            listed.join(" and "),
            if listed.len() == 1 { "it" } else { "them" }
        ),
    )
    .with_next(vec![NextCall {
        method: Method::SessionNew,
        params: Some(serde_json::json!({ "capabilities": both })),
        why: Some(format!("start a session granted {}", listed.join(" and "))),
    }]);
    error.data.choices = Some(
        listed
            .into_iter()
            .map(|value| Choice {
                value,
                detail: None,
            })
            .collect(),
    );
    error
}

/// Calls one connection may have in flight. Past this, the daemon stops
/// reading from the connection until a call finishes, and a client that
/// stops reading replies stops the daemon reading its requests.
pub const MAX_CALLS_PER_CONNECTION: usize = 64;

/// Accepts WebSocket connections for as long as the process runs. Each
/// connection is served on its own task. A failed accept, such as running
/// out of file descriptors, is reported and retried rather than ending
/// every session. A web page is refused unless this machine serves it (`caller.rs`).
pub async fn serve(listener: TcpListener, dispatch: Arc<dyn Dispatch>) -> std::io::Result<()> {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                tokio::spawn(connection(stream, dispatch.clone()));
            }
            Err(e) => {
                eprintln!("spul: cannot accept a connection: {e}");
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        }
    }
}

async fn connection(stream: TcpStream, dispatch: Arc<dyn Dispatch>) {
    let Ok(socket) = tokio_tungstenite::accept_hdr_async(stream, caller::check).await else {
        return;
    };
    let (mut sink, mut source) = socket.split();
    let (replies, mut outbox) = mpsc::channel::<String>(MAX_CALLS_PER_CONNECTION);
    let writer = tokio::spawn(async move {
        while let Some(json) = outbox.recv().await {
            if sink.send(Message::Text(json.into())).await.is_err() {
                break;
            }
        }
    });

    let slots = Arc::new(Semaphore::new(MAX_CALLS_PER_CONNECTION));
    let mut calls = JoinSet::new();
    loop {
        tokio::select! {
            message = source.next() => {
                let reply_to = |response: Response| {
                    serde_json::to_string(&response).expect("responses always serialize")
                };
                let text = match message {
                    Some(Ok(Message::Text(text))) => text,
                    Some(Ok(Message::Binary(_))) => {
                        let error = Error::new(
                            ErrorKind::InvalidRequest,
                            "requests are JSON text frames, not binary",
                        );
                        if replies.send(reply_to(Response::err(None, error))).await.is_err() {
                            break;
                        }
                        continue;
                    }
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                    Some(Ok(_)) => continue,
                };
                let Ok(slot) = slots.clone().acquire_owned().await else {
                    break;
                };
                let dispatch = dispatch.clone();
                let replies = replies.clone();
                calls.spawn(async move {
                    let reply = AssertUnwindSafe(handle(&text, dispatch.as_ref()))
                        .catch_unwind()
                        .await
                        .unwrap_or_else(|_| {
                            let id = serde_json::from_str::<Value>(&text)
                                .ok()
                                .and_then(|v| v.get("id").and_then(Value::as_u64));
                            Response::err(
                                id,
                                Error::new(
                                    ErrorKind::ToolError,
                                    "the daemon failed while answering this call",
                                ),
                            )
                        });
                    let _ = replies.send(reply_to(reply)).await;
                    drop(slot);
                });
            }
            Some(_) = calls.join_next(), if !calls.is_empty() => {}
        }
    }
    // The client is gone: nobody is left to read these replies.
    calls.shutdown().await;
    drop(replies);
    writer.abort();
}

/// Turns one request text into one response. Public so other transports
/// (a Unix socket, stdio for agents) can reuse it.
pub async fn handle(text: &str, dispatch: &dyn Dispatch) -> Response {
    let value: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => {
            return Response::err(
                None,
                Error::new(ErrorKind::ParseError, format!("not JSON: {e}")),
            )
        }
    };
    let id = value.get("id").and_then(Value::as_u64);

    if let Some(name) = value.get("method").and_then(Value::as_str) {
        if serde_json::from_value::<Method>(Value::from(name)).is_err() {
            let next = Method::ALL
                .iter()
                .map(|&method| NextCall {
                    method,
                    params: None,
                    why: None,
                })
                .collect();
            let error = Error::new(
                ErrorKind::MethodNotFound,
                format!("no method named {name:?}"),
            )
            .with_next(next);
            return Response::err(id, error);
        }
    }

    let request: Request = match serde_json::from_value(value) {
        Ok(r) => r,
        Err(e) => {
            return Response::err(
                id,
                Error::new(
                    ErrorKind::InvalidRequest,
                    format!("not a JSON-RPC request: {e}"),
                ),
            )
        }
    };
    let params = request
        .params
        .unwrap_or_else(|| Value::Object(Default::default()));
    if let Err(error) = check_params(request.method, &params) {
        return Response::err(Some(request.id), error);
    }

    match dispatch.call(request.method, params).await {
        Ok(result) => Response::ok(request.id, result),
        Err(error) => Response::err(Some(request.id), error),
    }
}

/// `invalid_params` naming every way `params` breaks `method`'s schema.
pub(crate) fn check_params(method: Method, params: &Value) -> Result<(), Error> {
    let Some(def) = method.params_def() else {
        return Ok(());
    };
    let problems = errors(Schema::Protocol, def, params);
    if problems.is_empty() {
        return Ok(());
    }
    let message = format!(
        "invalid params for {}: {}",
        method.as_str(),
        problems.join("; ")
    );
    Err(Error::new(ErrorKind::InvalidParams, message))
}
