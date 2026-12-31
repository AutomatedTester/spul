//! Sessions on a Selenium Grid that does not do as it should. No browser is
//! needed: the Grid here is a few answers, and has none.

mod support;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use spul_browser::{
    endpoint::{Endpoint, EndpointConfig},
    server::Grid,
};
use support::{endpoint_of, http, within};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::mpsc::{unbounded_channel, UnboundedReceiver},
};
use tokio_tungstenite::tungstenite::Message;

/// What the Grid does with the WebSocket that a session is recorded over.
#[derive(Clone, Copy)]
enum Socket {
    /// Never answers the one who opens it.
    Silent,
    /// Closes it once Spul has subscribed.
    Dropped,
    Kept,
}

/// An endpoint for the sessions of a Grid, and each request the Grid gets, as
/// `POST /session`. An opened WebSocket is a request too.
async fn on_a_grid(socket: Socket) -> (Endpoint, UnboundedReceiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (asked, requests) = unbounded_channel();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let asked = asked.clone();
            tokio::spawn(async move {
                let line = first_line(&tcp).await;
                let _ = asked.send(line.clone());
                if line.ends_with("/se/bidi") {
                    bidi(tcp, socket).await;
                } else {
                    answer(tcp, &line).await;
                }
            });
        }
    });
    let grid: Grid = format!("http://{addr}").parse().unwrap();
    let (endpoint, _) = endpoint_of(grid, EndpointConfig { idle_timeout: None }).await;
    (endpoint, requests)
}

/// The method and path of a request, which is left to be read.
async fn first_line(tcp: &TcpStream) -> String {
    let mut head = [0; 1024];
    let n = tcp.peek(&mut head).await.unwrap();
    let head = String::from_utf8_lossy(&head[..n]).into_owned();
    let mut words = head.split(' ');
    format!("{} {}", words.next().unwrap(), words.next().unwrap())
}

async fn answer(mut tcp: TcpStream, line: &str) {
    let (status, body) = match line {
        "POST /session" => (
            "200 OK",
            json!({"value": {"sessionId": "1", "capabilities": {
                "webSocketUrl": "ws://inside:4444/session/1/se/bidi",
            }}})
            .to_string(),
        ),
        "GET /session/1/title" => (
            "502 Bad Gateway",
            "<html>no upstream here</html>".to_owned(),
        ),
        _ => ("200 OK", json!({"value": null}).to_string()),
    };
    let mut request = [0; 4096];
    let _ = tcp.read(&mut request).await;
    let length = body.len();
    let reply =
        format!("HTTP/1.1 {status}\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n{body}");
    let _ = tcp.write_all(reply.as_bytes()).await;
}

async fn bidi(tcp: TcpStream, does: Socket) {
    if matches!(does, Socket::Silent) {
        let _tcp = tcp;
        return std::future::pending().await;
    }
    let mut socket = tokio_tungstenite::accept_async(tcp).await.unwrap();
    while let Some(Ok(message)) = socket.next().await {
        let Message::Text(text) = message else {
            continue;
        };
        let command: Value = serde_json::from_str(&text).unwrap();
        let reply = json!({"type": "success", "id": command["id"], "result": {}});
        let reply = Message::Text(reply.to_string().into());
        let _ = socket.send(reply).await;
        if matches!(does, Socket::Dropped) {
            return;
        }
    }
}

const NEW: &str = r#"{"capabilities": {}}"#;

async fn new_session(endpoint: &Endpoint) {
    let new = serde_json::from_str(NEW).unwrap();
    let (status, body) = within(http(endpoint.local_addr(), "POST", "/session", Some(new))).await;
    assert_eq!(status, 200, "{body}");
}

/// Waits for the Grid to be asked for `wanted`, and gives what it was asked
/// before that.
async fn asked_for(requests: &mut UnboundedReceiver<String>, wanted: &str) -> Vec<String> {
    let mut before = Vec::new();
    loop {
        let request = within(requests.recv()).await.unwrap();
        if request == wanted {
            return before;
        }
        before.push(request);
    }
}

#[tokio::test]
async fn a_session_that_cannot_be_recorded_is_deleted_on_the_grid_when_the_suite_has_ended() {
    let (endpoint, mut requests) = on_a_grid(Socket::Silent).await;
    let addr = endpoint.local_addr();
    let new = serde_json::from_str(NEW).unwrap();
    let asking = tokio::spawn(async move { http(addr, "POST", "/session", Some(new)).await });
    asked_for(&mut requests, "GET /session/1/se/bidi").await;
    let closed = within(endpoint.close()).await;
    asked_for(&mut requests, "DELETE /session/1").await;
    assert_eq!(closed.refused.len(), 1, "{closed:?}");
    let (status, body) = within(asking).await.unwrap();
    assert_eq!(status, 500, "{body}");
}

/// A proxy on the way may close it. The suite needs its session all the same.
#[tokio::test]
async fn a_session_goes_on_without_the_connection_it_is_recorded_over() {
    let (endpoint, mut requests) = on_a_grid(Socket::Dropped).await;
    new_session(&endpoint).await;
    let lost = within(endpoint.next_finished()).await.unwrap_err();
    assert!(
        lost.to_string().contains("connection to the Grid"),
        "{lost}"
    );
    let (status, _) = http(endpoint.local_addr(), "POST", "/session/1/refresh", None).await;
    assert_eq!(status, 200);
    let before = asked_for(&mut requests, "POST /session/1/refresh").await;
    assert!(
        !before.contains(&"DELETE /session/1".to_owned()),
        "{before:?}"
    );
    within(endpoint.close()).await;
    asked_for(&mut requests, "DELETE /session/1").await;
}

#[tokio::test]
async fn an_answer_that_is_not_the_grids_is_an_error_of_webdriver() {
    let (endpoint, _requests) = on_a_grid(Socket::Kept).await;
    new_session(&endpoint).await;
    let (status, body) = http(endpoint.local_addr(), "GET", "/session/1/title", None).await;
    assert_eq!(status, 502);
    assert_eq!(body["value"]["error"], "unknown error", "{body}");
    let message = body["value"]["message"].as_str().unwrap();
    assert!(message.contains("502 Bad Gateway"), "{message}");
}
