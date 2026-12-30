//! Classic WebDriver sessions that their client abandons without a DELETE
//! are ended once they have been idle for the endpoint's idle timeout, so
//! Chrome does not run forever and the session's recording is finished.

mod support;

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use spul_browser::endpoint::{EndpointConfig, DEFAULT_IDLE_TIMEOUT};
use spul_protocol::timeline::Stream;
use support::{endpoint_with, http, within};
use tokio_tungstenite::tungstenite::Message;

fn idle_after(seconds: f64) -> EndpointConfig {
    EndpointConfig {
        idle_timeout: Some(Duration::from_secs_f64(seconds)),
    }
}

async fn new_session(addr: std::net::SocketAddr, bidi: bool) -> (String, Value) {
    let caps = if bidi {
        json!({"capabilities": {"alwaysMatch": {"webSocketUrl": true}, "firstMatch": [{}]}})
    } else {
        json!({"capabilities": {"firstMatch": [{}]}})
    };
    let (status, body) = within(http(addr, "POST", "/session", Some(caps))).await;
    assert_eq!(status, 200, "{body}");
    let id = body["value"]["sessionId"].as_str().unwrap().to_owned();
    (id, body)
}

#[test]
fn the_default_idle_timeout_is_five_minutes() {
    assert_eq!(DEFAULT_IDLE_TIMEOUT, Duration::from_secs(300));
    assert_eq!(
        EndpointConfig::default().idle_timeout,
        Some(DEFAULT_IDLE_TIMEOUT)
    );
}

#[tokio::test]
async fn an_abandoned_classic_session_is_ended_and_recorded_as_reaped() {
    let Some((endpoint, timeline)) = endpoint_with(idle_after(1.0)).await else {
        return;
    };
    let addr = endpoint.local_addr();
    let (id, _) = new_session(addr, false).await;
    // The client goes away without a DELETE.
    within(endpoint.next_finished()).await.unwrap();
    let (status, body) = within(http(addr, "GET", &format!("/session/{id}/title"), None)).await;
    assert_eq!(status, 404, "{body}");
    assert_eq!(body["value"]["error"], "invalid session id", "{body}");
    let reaped: Vec<_> = timeline
        .events()
        .into_iter()
        .filter(|e| e.stream == Stream::Action && e.body["event"] == "session.reaped")
        .collect();
    assert_eq!(reaped.len(), 1, "{:#?}", timeline.events());
    assert_eq!(reaped[0].body["source"], "spul");
    assert!(reaped[0].body["idle_ms"].as_u64().unwrap() >= 1000);
}

/// The profile directory the driver made for a session's browser, as its
/// capabilities report it.
fn profile_dir(created: &Value) -> std::path::PathBuf {
    let caps = &created["value"]["capabilities"];
    caps["moz:profile"]
        .as_str()
        .or_else(|| caps["chrome"]["userDataDir"].as_str())
        .unwrap_or_else(|| panic!("no profile directory in {caps}"))
        .into()
}

#[tokio::test]
async fn an_abandoned_session_leaves_no_browser_profile_behind() {
    let Some((endpoint, _)) = endpoint_with(idle_after(1.0)).await else {
        return;
    };
    let (_, created) = new_session(endpoint.local_addr(), false).await;
    let profile = profile_dir(&created);
    assert!(profile.exists(), "{}", profile.display());
    // The client goes away without a DELETE.
    within(endpoint.next_finished()).await.unwrap();
    assert!(
        !profile.exists(),
        "the session's profile is still there: {}",
        profile.display()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_session_whose_browser_dies_leaves_no_browser_profile_behind() {
    let Some((endpoint, _)) = endpoint_with(idle_after(300.0)).await else {
        return;
    };
    let (_, created) = new_session(endpoint.local_addr(), true).await;
    let profile = profile_dir(&created);
    let caps = &created["value"]["capabilities"];
    let pid = caps["moz:processID"]
        .as_u64()
        .or_else(|| caps["goog:processID"].as_u64())
        .unwrap_or_else(|| panic!("no browser pid in {caps}"));
    // The browser goes away without a DELETE.
    let killed = std::process::Command::new("kill")
        .args(["-KILL", &pid.to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
    within(endpoint.next_finished()).await.unwrap();
    assert!(
        !profile.exists(),
        "the session's profile is still there: {}",
        profile.display()
    );
}

#[tokio::test]
async fn a_session_whose_client_keeps_talking_is_not_reaped() {
    let Some((endpoint, _)) = endpoint_with(idle_after(2.0)).await else {
        return;
    };
    let addr = endpoint.local_addr();
    let (id, _) = new_session(addr, false).await;
    // Longer than the timeout in all, never idle for as long as it.
    for _ in 0..8 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let (status, body) = within(http(addr, "GET", &format!("/session/{id}/title"), None)).await;
        assert_eq!(status, 200, "{body}");
    }
    let (status, body) = within(http(addr, "DELETE", &format!("/session/{id}"), None)).await;
    assert_eq!(status, 200, "{body}");
    within(endpoint.next_finished()).await.unwrap();
}

#[tokio::test]
async fn an_open_bidi_socket_keeps_its_session_until_it_closes() {
    let Some((endpoint, _)) = endpoint_with(idle_after(3.0)).await else {
        return;
    };
    let addr = endpoint.local_addr();
    let (_, body) = new_session(addr, true).await;
    let url = body["value"]["capabilities"]["webSocketUrl"]
        .as_str()
        .unwrap()
        .to_owned();
    let (mut socket, _) = within(tokio_tungstenite::connect_async(&url))
        .await
        .unwrap();
    // A quiet socket is still a client that is there.
    tokio::time::sleep(Duration::from_secs(5)).await;
    socket
        .send(Message::Text(
            json!({"id": 1, "method": "session.status", "params": {}})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let reply = within(async {
        loop {
            if let Some(Ok(Message::Text(text))) = socket.next().await {
                let value: Value = serde_json::from_str(&text).unwrap();
                if value["id"] == 1 {
                    return value;
                }
            } else {
                panic!("the socket closed");
            }
        }
    })
    .await;
    assert_eq!(reply["type"], "success", "{reply}");
    drop(socket);
    within(endpoint.next_finished()).await.unwrap();
}

/// The browser processes that use `profile`. Linux alone tells.
#[cfg(target_os = "linux")]
fn using(profile: &std::path::Path) -> Vec<String> {
    let mut found = Vec::new();
    for process in std::fs::read_dir("/proc").unwrap().flatten() {
        let command = std::fs::read(process.path().join("cmdline")).unwrap_or_default();
        let command = String::from_utf8_lossy(&command).into_owned();
        if command.contains(profile.to_str().unwrap()) {
            found.push(command);
        }
    }
    found
}

/// Sends a request and hangs up without waiting for its answer. On a runtime of
/// one thread, the endpoint finds the request and the end behind it at once.
async fn send_and_leave(addr: std::net::SocketAddr, method: &str, path: &str, body: &str) {
    drop(send(addr, method, path, body).await);
}

async fn send(
    addr: std::net::SocketAddr,
    method: &str,
    path: &str,
    body: &str,
) -> std::net::TcpStream {
    use std::io::Write;
    let mut tcp = std::net::TcpStream::connect(addr).unwrap();
    // It has been accepted once a later connection is answered.
    within(http(addr, "GET", "/status", None)).await;
    let head = format!("host: {addr}\r\ncontent-length: {}\r\n", body.len());
    let request = format!("{method} {path} HTTP/1.1\r\n{head}\r\n{body}");
    tcp.write_all(request.as_bytes()).unwrap();
    tcp
}

#[tokio::test]
async fn closing_the_endpoint_ends_the_sessions_that_are_open() {
    let Some((endpoint, _)) = endpoint_with(EndpointConfig { idle_timeout: None }).await else {
        return;
    };
    let addr = endpoint.local_addr();
    let (_, first) = new_session(addr, false).await;
    let (_, second) = new_session(addr, true).await;
    let (mut bidi, _) = tokio_tungstenite::connect_async(endpoint.url())
        .await
        .unwrap();
    let new = json!({"id": 1, "method": "session.new", "params": {"capabilities": {}}});
    bidi.send(Message::Text(new.to_string().into()))
        .await
        .unwrap();
    let answer = within(bidi.next()).await.unwrap().unwrap();
    assert!(answer.to_text().unwrap().contains("success"), "{answer}");
    let closed = within(endpoint.close()).await;
    assert_eq!(closed.ended, [Ok(()), Ok(()), Ok(())]);
    assert_eq!(closed.refused, Vec::<String>::new());
    for created in [first, second] {
        let profile = profile_dir(&created);
        assert!(!profile.exists(), "{}", profile.display());
    }
}

/// The client is gone before it hears of its session, so nobody else ends it.
#[tokio::test]
async fn closing_the_endpoint_ends_a_session_that_is_just_starting() {
    let Some((endpoint, timeline)) = endpoint_with(EndpointConfig { idle_timeout: None }).await
    else {
        return;
    };
    let addr = endpoint.local_addr();
    send_and_leave(addr, "POST", "/session", r#"{"capabilities": {}}"#).await;
    // The connection has been read once another on it has been answered.
    within(http(addr, "GET", "/status", None)).await;
    let closed = within(endpoint.close()).await;
    if timeline.events().is_empty() {
        // It was refused: closing came first.
        assert_eq!(closed.ended, []);
        return;
    }
    assert_eq!(closed.ended, [Ok(())]);
}

#[tokio::test]
async fn a_client_that_leaves_before_its_delete_is_answered_has_its_recording_finished() {
    let Some((endpoint, _)) = endpoint_with(EndpointConfig { idle_timeout: None }).await else {
        return;
    };
    let addr = endpoint.local_addr();
    let (id, created) = new_session(addr, false).await;
    send_and_leave(addr, "DELETE", &format!("/session/{id}"), "").await;
    within(endpoint.next_finished()).await.unwrap();
    let profile = profile_dir(&created);
    assert!(!profile.exists(), "{}", profile.display());
    #[cfg(target_os = "linux")]
    assert_eq!(using(&profile), Vec::<String>::new());
}

/// Its connection breaks before the browser has been told of the command, as
/// when the client is killed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_delete_is_carried_out_although_its_connection_breaks() {
    let Some((endpoint, timeline)) = endpoint_with(EndpointConfig { idle_timeout: None }).await
    else {
        return;
    };
    let addr = endpoint.local_addr();
    let (id, _) = new_session(addr, false).await;
    // A command is recorded before the browser is told of it.
    let (let_go, held) = std::sync::mpsc::channel();
    *timeline.held.lock().unwrap() = Some(held);
    let tcp = send(addr, "DELETE", &format!("/session/{id}"), "").await;
    // Each step has reached the endpoint once a later connection is answered.
    within(http(addr, "GET", "/status", None)).await;
    tcp.set_nonblocking(true).unwrap();
    let tcp = tokio::net::TcpStream::from_std(tcp).unwrap();
    tcp.set_zero_linger().unwrap();
    drop(tcp);
    within(http(addr, "GET", "/status", None)).await;
    let_go.send(()).unwrap();
    within(endpoint.next_finished()).await.unwrap();
}

#[tokio::test]
async fn a_closed_endpoint_says_which_sessions_the_browser_refused() {
    let Some((endpoint, _)) = endpoint_with(EndpointConfig { idle_timeout: None }).await else {
        return;
    };
    let caps = json!({"capabilities": {"alwaysMatch": {"browserName": "netscape"}}});
    let (status, _) = within(http(endpoint.local_addr(), "POST", "/session", Some(caps))).await;
    assert_ne!(status, 200);
    let closed = within(endpoint.close()).await;
    assert_eq!(closed.ended, []);
    assert_eq!(closed.refused.len(), 1, "{:?}", closed.refused);
}

#[tokio::test]
async fn typing_is_followed_by_a_frame() {
    let Some((endpoint, timeline)) = endpoint_with(EndpointConfig::default()).await else {
        return;
    };
    let addr = endpoint.local_addr();
    let (id, _) = new_session(addr, false).await;
    let url = support::serve("<input autofocus>").await;
    let post = |path: String, body: Value| async move {
        let (status, body) = within(http(addr, "POST", &path, Some(body))).await;
        assert_eq!(status, 200, "{path}: {body}");
        body["value"].clone()
    };
    post(format!("/session/{id}/url"), json!({ "url": url })).await;
    let css = json!({"using": "css selector", "value": "input"});
    let input = post(format!("/session/{id}/element"), css).await;
    let input = input.as_object().unwrap().values().next().unwrap();
    let input = format!("/session/{id}/element/{}", input.as_str().unwrap());
    for (path, body) in [("value", json!({"text": "ada"})), ("clear", json!({}))] {
        let before = frames(&timeline);
        post(format!("{input}/{path}"), body).await;
        assert_eq!(frames(&timeline), before + 1, "{path}");
    }
}

fn frames(timeline: &support::FakeTimeline) -> usize {
    let events = timeline.events();
    events.iter().filter(|e| e.stream == Stream::Frame).count()
}
