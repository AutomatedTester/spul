//! The BiDi client against a scripted fake remote end.

use std::{future::Future, sync::Arc, time::Duration};

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use spul_browser::bidi::{BidiClient, BidiError, BidiEvent, Correct};
use tokio::{
    net::{TcpListener, TcpStream},
    task::JoinHandle,
    time::timeout,
};
use tokio_tungstenite::{tungstenite::Message, WebSocketStream};

/// The remote end of one connection, driven by a test script.
struct Peer(WebSocketStream<TcpStream>);

impl Peer {
    async fn recv(&mut self) -> Value {
        loop {
            match self.0.next().await.expect("client hung up").unwrap() {
                Message::Text(t) => return serde_json::from_str(&t).unwrap(),
                Message::Close(_) => panic!("client closed"),
                _ => continue,
            }
        }
    }
    /// Waits for the client to go away, by Close frame or hang-up, and
    /// returns whether it sent a Close frame first.
    async fn closed(mut self) -> bool {
        while let Some(message) = self.0.next().await {
            match message {
                Ok(Message::Close(_)) => return true,
                Ok(_) => continue,
                Err(_) => return false,
            }
        }
        false
    }
    async fn send(&mut self, v: Value) {
        self.0
            .send(Message::Text(v.to_string().into()))
            .await
            .unwrap();
    }
}

/// A fake remote end. Await [`Fake::done`] at the end of a test so that a
/// failed assertion in the script fails the test.
struct Fake {
    url: String,
    script: JoinHandle<()>,
}

impl Fake {
    async fn done(self) {
        within(self.script).await.expect("the fake's script failed");
    }
}

/// Fails the test instead of hanging CI when something never completes.
async fn within<T>(f: impl Future<Output = T>) -> T {
    timeout(Duration::from_secs(10), f)
        .await
        .expect("timed out")
}

/// Starts a fake remote end that runs `script` on the first connection.
async fn fake<F, Fut>(script: F) -> Fake
where
    F: FnOnce(Peer) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let script = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        script(Peer(ws)).await;
    });
    Fake {
        url: format!("ws://{addr}/session"),
        script,
    }
}

#[tokio::test]
async fn a_command_returns_its_result() {
    let fake = fake(|mut p| async move {
        let cmd = p.recv().await;
        assert_eq!(cmd["method"], "browsingContext.getTree");
        assert_eq!(cmd["params"], json!({"maxDepth": 0}));
        p.send(json!({"type": "success", "id": cmd["id"], "result": {"contexts": []}}))
            .await;
        p.closed().await;
    })
    .await;
    let client = BidiClient::connect(&fake.url).await.unwrap();
    let result = within(client.command("browsingContext.getTree", json!({"maxDepth": 0}))).await;
    assert_eq!(result.unwrap(), json!({"contexts": []}));
    drop(client);
    fake.done().await;
}

#[tokio::test]
async fn replies_are_matched_to_commands_by_id_in_any_order() {
    let fake = fake(|mut p| async move {
        let first = p.recv().await;
        let second = p.recv().await;
        assert_ne!(first["id"], second["id"]);
        for cmd in [second, first] {
            p.send(json!({"type": "success", "id": cmd["id"], "result": {"echo": cmd["method"]}}))
                .await;
        }
        p.closed().await;
    })
    .await;
    let client = BidiClient::connect(&fake.url).await.unwrap();
    let (a, b) = within(async {
        tokio::join!(
            client.command("a.one", json!({})),
            client.command("b.two", json!({}))
        )
    })
    .await;
    assert_eq!(a.unwrap(), json!({"echo": "a.one"}));
    assert_eq!(b.unwrap(), json!({"echo": "b.two"}));
    drop(client);
    fake.done().await;
}

#[tokio::test]
async fn an_error_reply_names_the_command_and_the_bidi_error() {
    let fake = fake(|mut p| async move {
        let cmd = p.recv().await;
        p.send(json!({
            "type": "error", "id": cmd["id"],
            "error": "no such frame", "message": "Context abc not found"
        }))
        .await;
        p.closed().await;
    })
    .await;
    let client = BidiClient::connect(&fake.url).await.unwrap();
    let err = within(client.command("browsingContext.navigate", json!({"context": "abc"}))).await;
    assert_eq!(
        err,
        Err(BidiError::Command {
            method: "browsingContext.navigate".into(),
            error: "no such frame".into(),
            message: "Context abc not found".into(),
        })
    );
    drop(client);
    fake.done().await;
}

#[tokio::test]
async fn an_error_reply_without_an_id_fails_the_waiting_commands() {
    // The spec answers a command it cannot parse with `"id": null`, so the
    // reply cannot be matched. Waiting forever would hang the caller.
    let fake = fake(|mut p| async move {
        p.recv().await;
        p.send(json!({
            "type": "error", "id": null,
            "error": "invalid argument", "message": "bad command"
        }))
        .await;
        p.closed().await;
    })
    .await;
    let client = BidiClient::connect(&fake.url).await.unwrap();
    let err = within(client.command("session.status", json!({}))).await;
    assert_eq!(
        err,
        Err(BidiError::Protocol(
            "invalid argument: bad command (reply has no id)".into()
        ))
    );
    drop(client);
    fake.done().await;
}

#[tokio::test]
async fn events_reach_every_subscriber() {
    let fake = fake(|mut p| async move {
        let cmd = p.recv().await;
        p.send(json!({"type": "event", "method": "log.entryAdded", "params": {"text": "hi"}}))
            .await;
        p.send(json!({"type": "success", "id": cmd["id"], "result": {}}))
            .await;
        p.closed().await;
    })
    .await;
    let client = BidiClient::connect(&fake.url).await.unwrap();
    let mut one = client.events();
    let mut two = client.events();
    within(client.command("session.subscribe", json!({"events": ["log"]})))
        .await
        .unwrap();
    let expected = BidiEvent {
        method: "log.entryAdded".into(),
        params: json!({"text": "hi"}),
    };
    assert_eq!(within(one.recv()).await.unwrap(), expected);
    assert_eq!(within(two.recv()).await.unwrap(), expected);
    drop(client);
    fake.done().await;
}

/// A correction sees each event before anyone else does, and what is
/// announced comes in its place among them. Neither outlives its owner.
#[tokio::test]
async fn events_are_corrected_and_announced_to_every_subscriber() {
    let fake = fake(|mut peer| async move {
        for _ in 0..2 {
            let command = peer.recv().await;
            for n in 0..3 {
                peer.send(json!({"type": "event", "method": "a.b", "params": {"n": n}}))
                    .await;
            }
            peer.send(json!({"type": "success", "id": command["id"], "result": {}}))
                .await;
        }
    })
    .await;
    let client = within(BidiClient::connect(&fake.url)).await.unwrap();
    let mut all = client.events();
    let mut some = client.events_where(|e| e.method == "a.b");
    let correct: Arc<Correct> = Arc::new(|event| {
        let n = event.params["n"].as_u64().unwrap();
        event.params["n"] = json!(n + 10);
        n != 1
    });
    client.correct(&correct);
    within(client.command("x", json!({}))).await.unwrap();
    client.announce(|| {
        vec![BidiEvent {
            method: "a.b".into(),
            params: json!({"n": 99}),
        }]
    });
    drop(correct);
    within(client.command("x", json!({}))).await.unwrap();
    for expected in [10, 12, 99, 0, 1, 2] {
        assert_eq!(within(all.recv()).await.unwrap().params["n"], expected);
        assert_eq!(within(some.recv()).await.unwrap().params["n"], expected);
    }
    drop(client);
    fake.done().await;
}

#[tokio::test]
async fn a_pending_command_fails_when_the_connection_drops() {
    let fake = fake(|mut p| async move {
        p.recv().await;
        drop(p);
    })
    .await;
    let client = BidiClient::connect(&fake.url).await.unwrap();
    let err = within(client.command("session.status", json!({}))).await;
    assert_eq!(err, Err(BidiError::Closed));
    let after = within(client.command("session.status", json!({}))).await;
    assert_eq!(after, Err(BidiError::Closed));
    fake.done().await;
}

#[tokio::test]
async fn dropping_the_client_sends_a_close_frame() {
    let fake = fake(|p| async move {
        assert!(p.closed().await, "the client hung up without a Close frame");
    })
    .await;
    let client = BidiClient::connect(&fake.url).await.unwrap();
    drop(client);
    fake.done().await;
}

#[tokio::test]
async fn connecting_to_nothing_is_a_transport_error() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let err = BidiClient::connect(&format!("ws://{addr}/session"))
        .await
        .unwrap_err();
    assert!(matches!(err, BidiError::Transport(_)), "{err:?}");
}

#[tokio::test]
async fn bidi_errors_become_tool_errors_not_verdicts() {
    let e: spul_protocol::tool::ToolError = BidiError::Closed.into();
    assert_eq!(
        e,
        spul_protocol::tool::ToolError::Internal("the BiDi connection closed".into())
    );
}

#[tokio::test]
async fn a_command_the_remote_end_never_answers_fails_naming_it() {
    let fake = fake(|mut p| async move {
        let stuck = p.recv().await;
        assert_eq!(stuck["method"], "script.callFunction");
        // It still answers other commands, so the connection is kept.
        let asked = p.recv().await;
        assert_eq!(asked["method"], "browsingContext.getTree");
        p.send(json!({"type": "success", "id": asked["id"], "result": {}}))
            .await;
        // The answer comes too late, and the connection still works.
        let next = p.recv().await;
        p.send(json!({"type": "success", "id": stuck["id"], "result": {"late": true}}))
            .await;
        p.send(json!({"type": "success", "id": next["id"], "result": {"ok": true}}))
            .await;
        p.closed().await;
    })
    .await;
    let client = BidiClient::connect(&fake.url)
        .await
        .unwrap()
        .with_command_ceiling(Duration::from_millis(200));
    let err = within(client.command("script.callFunction", json!({}))).await;
    assert_eq!(
        err,
        Err(BidiError::Unanswered {
            method: "script.callFunction".into(),
            after_ms: 200,
        })
    );
    let msg = spul_protocol::tool::ToolError::from(err.unwrap_err()).to_string();
    assert!(msg.contains("script.callFunction"), "{msg}");
    let ok = within(client.command("session.status", json!({}))).await;
    assert_eq!(ok, Ok(json!({"ok": true})));
    drop(client);
    fake.done().await;
}

/// Each later command would wait as long as the first, and so would each test
/// that gets this browser next.
#[tokio::test]
async fn a_remote_end_that_answers_nothing_any_more_is_given_up() {
    let fake = fake(|mut p| async move {
        p.recv().await;
        assert!(p.closed().await, "the client kept the connection");
    })
    .await;
    let client = BidiClient::connect(&fake.url)
        .await
        .unwrap()
        .with_command_ceiling(Duration::from_millis(200));
    let mut events = client.events_where(|_| true);
    let first = within(client.command("input.performActions", json!({}))).await;
    assert_eq!(
        first,
        Err(BidiError::Unanswered {
            method: "input.performActions".into(),
            after_ms: 200,
        })
    );
    within(client.closed()).await;
    assert_eq!(within(events.recv()).await, None);
    let next = within(client.command("session.status", json!({}))).await;
    assert_eq!(next, Err(BidiError::Closed));
    fake.done().await;
}

#[tokio::test]
async fn a_forwarded_command_waits_as_long_as_its_client_does() {
    let fake = fake(|mut p| async move {
        let cmd = p.recv().await;
        tokio::time::sleep(Duration::from_millis(400)).await;
        p.send(json!({"type": "success", "id": cmd["id"], "result": {"done": true}}))
            .await;
        p.closed().await;
    })
    .await;
    let client = BidiClient::connect(&fake.url)
        .await
        .unwrap()
        .with_command_ceiling(Duration::from_millis(100));
    let result = within(client.command_unbounded("script.evaluate", json!({}))).await;
    assert_eq!(result, Ok(json!({"done": true})));
    drop(client);
    fake.done().await;
}

#[tokio::test]
async fn each_command_sent_counts_as_a_round_trip() {
    let fake = fake(|mut peer| async move {
        for _ in 0..2 {
            let sent = peer.recv().await;
            peer.send(json!({"type": "success", "id": sent["id"], "result": {}}))
                .await;
        }
    })
    .await;
    let client = BidiClient::connect(&fake.url).await.unwrap();
    // Tests may share the process, and so the count.
    let before = spul_browser::counts::round_trips();
    for _ in 0..2 {
        within(client.command("session.status", json!({})))
            .await
            .unwrap();
    }
    assert!(spul_browser::counts::round_trips() >= before + 2);
    fake.done().await;
}
