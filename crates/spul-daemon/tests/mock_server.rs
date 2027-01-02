//! The mock protocol server answers every method with a canned, schema-valid
//! reply, so clients (the TS client, the live view, e2e tests) can be built
//! before the real daemon exists. The same server code later fronts the real
//! dispatcher, so these tests also pin down transport and error behaviour.

use std::sync::Arc;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use spul_protocol::{
    protocol::{ErrorKind, Method, Response},
    validate::{errors, Schema},
};
use tokio::net::TcpListener;
use tokio_tungstenite::{connect_async, tungstenite::Message};

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn start_mock() -> Socket {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(spul_daemon::serve(
        listener,
        Arc::new(spul_daemon::mock::Mock),
    ));
    let (socket, _) = connect_async(format!("ws://{addr}")).await.unwrap();
    socket
}

async fn call(socket: &mut Socket, text: String) -> Response {
    socket.send(Message::Text(text.into())).await.unwrap();
    loop {
        match socket.next().await.expect("server closed").unwrap() {
            Message::Text(reply) => {
                return serde_json::from_str(&reply).expect("reply is a Response")
            }
            Message::Ping(_) | Message::Pong(_) => continue,
            other => panic!("unexpected frame {other:?}"),
        }
    }
}

fn valid_params(method: Method) -> Value {
    let locator = json!({"role": "button", "name": "Pay"});
    match method {
        Method::SessionNew => json!({}),
        Method::SessionEnd | Method::SnapshotReport => json!({"session": "s1"}),
        Method::AppOpen => json!({"session": "s1", "url": "http://localhost:4000/"}),
        Method::ActPerform => json!({"session": "s1", "intent": "tap", "locator": locator}),
        Method::TreeGet => json!({"session": "s1"}),
        Method::AssertState => {
            json!({"session": "s1", "locator": locator, "expect": {"visible": true}})
        }
        Method::AssertHistory => {
            json!({"session": "s1", "predicate": "never", "subject": {"stream": "tree", "locator": {"role": "alert"}}})
        }
        Method::TimelineQuery => json!({"run": "r1"}),
        Method::RequestList => json!({"run": "r1"}),
        Method::BuildRun => json!({}),
        Method::TestRun => json!({"selection": "all"}),
        Method::ClockAdvance => json!({"session": "s1", "ms": 1000}),
        Method::ClockNow => json!({"session": "s1"}),
        Method::SnapshotSave => json!({
            "session": "s1", "name": "empty", "setup": "e2e/snapshots/empty.ts",
            "inputs": format!("sha256:{}", "ab".repeat(32))
        }),
        Method::TimelineDiverge => json!({"run": "r1"}),
        Method::ContractCheck => json!({"service": "pricing", "direction": "receiver"}),
        Method::HandleRead => json!({"handle": "h:r1.items"}),
        Method::SessionFork => json!({"run": "r1", "seq": 0}),
        Method::SessionPromote => json!({"session": "s1", "name": "t", "language": "typescript"}),
        Method::GraphGaps => json!({}),
        Method::AppLifecycle => json!({"session": "s1", "event": "background"}),
        Method::HttpSend => {
            json!({"session": "s1", "service": "cart", "method": "GET", "path": "/"})
        }
        Method::ComponentMount => json!({"session": "s1", "component": "badge"}),
        Method::SnapshotRestore => {
            json!({"session": "s1", "id": format!("sha256:{}", "cd".repeat(32))})
        }
    }
}

#[tokio::test]
async fn every_method_gets_a_schema_valid_reply() {
    let mut socket = start_mock().await;
    for (i, method) in Method::ALL.into_iter().enumerate() {
        let id = i as u64 + 1;
        let request = json!({"jsonrpc": "2.0", "id": id, "method": method.as_str(), "params": valid_params(method)});
        let reply = call(&mut socket, request.to_string()).await;
        let Response::Ok(ok) = reply else {
            panic!("{} returned {reply:?}", method.as_str())
        };
        assert_eq!(ok.id, id);
        match method.result_def() {
            Some(def) => {
                let errs = errors(Schema::Protocol, def, &ok.result);
                assert!(
                    errs.is_empty(),
                    "{} result invalid: {errs:#?}",
                    method.as_str()
                );
            }
            None => assert_eq!(ok.result, json!({})),
        }
    }
}

#[tokio::test]
async fn an_unknown_method_lists_the_valid_ones() {
    let mut socket = start_mock().await;
    let reply = call(
        &mut socket,
        json!({"jsonrpc": "2.0", "id": 9, "method": "sleep", "params": {"ms": 500}}).to_string(),
    )
    .await;
    let Response::Err(err) = reply else {
        panic!("expected an error, got {reply:?}")
    };
    assert_eq!(err.id, Some(9));
    assert_eq!(err.error.data.kind, ErrorKind::MethodNotFound);
    let next: Vec<Method> = err.error.data.next.iter().map(|n| n.method).collect();
    assert_eq!(next, Method::ALL.to_vec());
}

#[tokio::test]
async fn malformed_json_is_a_parse_error_with_no_id() {
    let mut socket = start_mock().await;
    let reply = call(&mut socket, "{not json".into()).await;
    let Response::Err(err) = reply else {
        panic!("expected an error, got {reply:?}")
    };
    assert_eq!(err.id, None);
    assert_eq!(err.error.data.kind, ErrorKind::ParseError);
}

#[tokio::test]
async fn params_that_break_the_schema_are_rejected_with_the_path() {
    let mut socket = start_mock().await;
    let request = json!({"jsonrpc": "2.0", "id": 4, "method": "act.perform",
        "params": {"session": "s1", "intent": "tap", "locator": {"role": "button", "nth": 2}}});
    let reply = call(&mut socket, request.to_string()).await;
    let Response::Err(err) = reply else {
        panic!("expected an error, got {reply:?}")
    };
    assert_eq!(err.error.data.kind, ErrorKind::InvalidParams);
    assert!(
        err.error.message.contains("/locator"),
        "message should name the bad field: {}",
        err.error.message
    );
}

#[tokio::test]
async fn every_reply_is_valid_against_the_response_schema() {
    let mut socket = start_mock().await;
    for text in [
        json!({"jsonrpc": "2.0", "id": 1, "method": "session.new", "params": {}}).to_string(),
        json!({"jsonrpc": "2.0", "id": 2, "method": "nope"}).to_string(),
        "[]".to_string(),
    ] {
        let reply = call(&mut socket, text).await;
        let value = serde_json::to_value(&reply).unwrap();
        let errs = errors(Schema::Protocol, "Response", &value);
        assert!(
            errs.is_empty(),
            "{value} is not a valid Response: {errs:#?}"
        );
    }
}
