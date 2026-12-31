//! An unchanged BiDi client driving Chrome through Spul's endpoint.

mod support;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use spul_browser::browser::BrowserKind;
use spul_protocol::timeline::Stream;
use support::{endpoint, http, serve, within};
use tokio::net::TcpStream;
use tokio_tungstenite::{tungstenite::Message, MaybeTlsStream, WebSocketStream};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// A minimal BiDi client, as an external suite would be.
struct Client {
    socket: Socket,
    next_id: u64,
    /// Everything received, in order.
    seen: Vec<Value>,
}

impl Client {
    async fn connect(url: &str) -> Self {
        let (socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
        Self {
            socket,
            next_id: 1,
            seen: Vec::new(),
        }
    }

    async fn send_raw(&mut self, text: &str) {
        self.socket
            .send(Message::Text(text.to_owned().into()))
            .await
            .unwrap();
    }

    async fn recv(&mut self) -> Value {
        loop {
            match self.socket.next().await.expect("endpoint hung up").unwrap() {
                Message::Text(t) => {
                    let v: Value = serde_json::from_str(&t).unwrap();
                    self.seen.push(v.clone());
                    return v;
                }
                Message::Close(_) => panic!("endpoint closed"),
                _ => continue,
            }
        }
    }

    /// Sends a command and returns its reply, keeping events seen meanwhile.
    async fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send_raw(&json!({"id": id, "method": method, "params": params}).to_string())
            .await;
        loop {
            let message = within(self.recv()).await;
            if message["id"] == id {
                return message;
            }
        }
    }

    /// Waits for an event, keeping everything seen meanwhile.
    async fn event(&mut self, method: &str) -> Value {
        if let Some(e) = self.seen.iter().find(|m| m["method"] == method) {
            return e.clone();
        }
        loop {
            let message = within(self.recv()).await;
            if message["method"] == method {
                return message;
            }
        }
    }
}

#[tokio::test]
async fn a_bidi_client_drives_the_browser_through_spul_and_the_session_is_recorded() {
    let Some((endpoint, timeline)) = endpoint().await else {
        return;
    };
    let mut client = Client::connect(&endpoint.url()).await;

    let new = client
        .call("session.new", json!({"capabilities": {}}))
        .await;
    assert_eq!(new["type"], "success", "{new}");
    let configured = support::options().unwrap().browser;
    let name = new["result"]["capabilities"]["browserName"].as_str();
    assert_eq!(
        name.and_then(BrowserKind::from_name),
        Some(configured),
        "{new}"
    );

    let tree = client
        .call("browsingContext.getTree", json!({"maxDepth": 0}))
        .await;
    let context = tree["result"]["contexts"][0]["context"].clone();

    let subscribed = client
        .call("session.subscribe", json!({"events": ["log.entryAdded"]}))
        .await;
    assert_eq!(subscribed["type"], "success", "{subscribed}");

    let url = serve("<script>console.log('through spul')</script>").await;
    let navigated = client
        .call(
            "browsingContext.navigate",
            json!({"context": context, "url": url, "wait": "complete"}),
        )
        .await;
    assert_eq!(navigated["type"], "success", "{navigated}");
    let log = client.event("log.entryAdded").await;
    assert_eq!(log["params"]["text"], "through spul");

    let ended = client.call("session.end", json!({})).await;
    assert_eq!(ended["type"], "success", "{ended}");
    within(endpoint.next_finished()).await.unwrap();

    // The client only got what it subscribed to.
    assert!(
        !client.seen.iter().any(|m| m["method"]
            .as_str()
            .is_some_and(|m| m.starts_with("network."))),
        "network events leaked to the client: {:?}",
        client.seen
    );

    let events = timeline.events();
    let commands: Vec<_> = events
        .iter()
        .filter(|e| e.stream == Stream::Action && e.body["command"].is_string())
        .map(|e| e.body["command"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        commands,
        [
            "session.new",
            "browsingContext.getTree",
            "session.subscribe",
            "browsingContext.navigate",
            "session.end"
        ]
    );
    let navigate = events
        .iter()
        .position(|e| e.body["command"] == "browsingContext.navigate")
        .unwrap();
    assert_eq!(events[navigate].body["source"], "bidi");
    assert_eq!(events[navigate].body["params"]["url"], url.as_str());
    let cause = events[navigate]
        .cause
        .clone()
        .expect("commands carry a cause");
    assert!(
        events.iter().any(|e| e.stream == Stream::Action
            && e.body["reply_to"] == events[navigate].body["id"]
            && e.body["ok"] == true),
        "{events:?}"
    );
    assert!(
        events.iter().any(|e| e.stream == Stream::Network
            && e.body["url"] == url.as_str()
            && e.body["phase"] == "request"),
        "{events:?}"
    );
    assert!(
        events
            .iter()
            .any(|e| e.stream == Stream::Log && e.body["text"] == "through spul"),
        "{events:?}"
    );
    assert!(
        events[navigate..]
            .iter()
            .any(|e| e.stream == Stream::Frame && e.cause.as_ref() == Some(&cause)),
        "no frame after navigate: {events:?}"
    );
    let declared = timeline.nondeterminism.lock().unwrap().clone();
    assert!(declared.contains(&"wall-clock".to_owned()), "{declared:?}");
    assert!(declared.contains(&"no-probe".to_owned()), "{declared:?}");
}

#[tokio::test]
async fn a_command_before_session_new_is_refused_without_starting_a_browser() {
    let Some((endpoint, timeline)) = endpoint().await else {
        return;
    };
    let mut client = Client::connect(&endpoint.url()).await;
    let refused = client.call("browsingContext.getTree", json!({})).await;
    assert_eq!(refused["type"], "error");
    assert_eq!(refused["error"], "invalid session id");
    assert!(timeline.events().is_empty());
}

#[tokio::test]
async fn text_that_is_not_a_command_gets_an_error_without_an_id() {
    let Some((endpoint, _)) = endpoint().await else {
        return;
    };
    let mut client = Client::connect(&endpoint.url()).await;
    client.send_raw("this is not json").await;
    let reply = within(client.recv()).await;
    assert_eq!(reply["type"], "error");
    assert_eq!(reply["id"], Value::Null);
    assert_eq!(reply["error"], "invalid argument");
}

#[tokio::test]
async fn session_status_works_before_a_session_exists() {
    let Some((endpoint, _)) = endpoint().await else {
        return;
    };
    let mut client = Client::connect(&endpoint.url()).await;
    let status = client.call("session.status", json!({})).await;
    assert_eq!(status["type"], "success", "{status}");
    assert!(status["result"]["ready"].is_boolean(), "{status}");
}

#[tokio::test]
async fn session_new_with_params_that_are_not_an_object_is_an_error_not_a_crash() {
    let Some((endpoint, _)) = endpoint().await else {
        return;
    };
    let mut client = Client::connect(&endpoint.url()).await;
    client
        .send_raw(r#"{"id": 1, "method": "session.new", "params": "nonsense"}"#)
        .await;
    let reply = within(client.recv()).await;
    assert_eq!(reply["type"], "error", "{reply}");
    assert_eq!(reply["id"], 1);
}

#[tokio::test]
async fn pipelined_commands_keep_their_own_causes() {
    let Some((endpoint, timeline)) = endpoint().await else {
        return;
    };
    let mut client = Client::connect(&endpoint.url()).await;
    client
        .call("session.new", json!({"capabilities": {}}))
        .await;
    for id in [10, 11, 12] {
        client
            .send_raw(
                &json!({"id": id, "method": "browsingContext.getTree", "params": {}}).to_string(),
            )
            .await;
    }
    for _ in 0..3 {
        within(client.recv()).await;
    }
    client.call("session.end", json!({})).await;
    within(endpoint.next_finished()).await.unwrap();
    for event in timeline.events() {
        if let Some(id) = event.body["reply_to"].as_u64() {
            assert_eq!(event.cause, Some(format!("bidi-{id}")), "{event:?}");
        }
    }
}

#[tokio::test]
async fn unsubscribing_the_client_does_not_stop_the_recording() {
    let Some((endpoint, timeline)) = endpoint().await else {
        return;
    };
    let mut client = Client::connect(&endpoint.url()).await;
    client
        .call("session.new", json!({"capabilities": {}}))
        .await;
    let tree = client.call("browsingContext.getTree", json!({})).await;
    let context = tree["result"]["contexts"][0]["context"].clone();
    client
        .call("session.subscribe", json!({"events": ["log.entryAdded"]}))
        .await;
    let gone = client
        .call("session.unsubscribe", json!({"events": ["log.entryAdded"]}))
        .await;
    assert_eq!(gone["type"], "success", "{gone}");
    let url = serve("<script>console.log('still recorded')</script>").await;
    client
        .call(
            "browsingContext.navigate",
            json!({"context": context, "url": url, "wait": "complete"}),
        )
        .await;
    client.call("session.end", json!({})).await;
    within(endpoint.next_finished()).await.unwrap();
    assert!(
        !client.seen.iter().any(|m| m["method"] == "log.entryAdded"),
        "{:?}",
        client.seen
    );
    assert!(
        timeline
            .events()
            .iter()
            .any(|e| e.stream == Stream::Log && e.body["text"] == "still recorded"),
        "{:?}",
        timeline.events()
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_client_that_leaves_without_ending_its_session_does_not_leave_the_browser_running() {
    let Some((endpoint, _)) = endpoint().await else {
        return;
    };
    let mut client = Client::connect(&endpoint.url()).await;
    let new = client
        .call("session.new", json!({"capabilities": {}}))
        .await;
    let caps = &new["result"]["capabilities"];
    let pid = caps["goog:processID"]
        .as_u64()
        .or_else(|| caps["moz:processID"].as_u64())
        .expect("the session reports the browser's pid");
    let tree = client.call("browsingContext.getTree", json!({})).await;
    let context = tree["result"]["contexts"][0]["context"].clone();
    // A command that never finishes is still in flight when the client goes.
    client
        .send_raw(
            &json!({"id": 99, "method": "script.evaluate", "params": {
                "expression": "new Promise(() => {})", "awaitPromise": true,
                "target": {"context": context}
            }})
            .to_string(),
        )
        .await;
    drop(client);
    within(endpoint.next_finished()).await.unwrap();
    within(async {
        while std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .map(|stat| {
                !stat
                    .rsplit(')')
                    .next()
                    .unwrap_or("")
                    .trim_start()
                    .starts_with('Z')
            })
            .unwrap_or(false)
        {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await;
}

/// Starts an endpoint whose browser is a stand-in for Firefox, which gives the
/// tab of its nth start the nth of these ids. Also gives the file with the
/// process ids of the stand-ins.
#[cfg(unix)]
async fn endpoint_with_first_tabs(
    ids: &'static [Option<&str>],
) -> (
    spul_browser::endpoint::Endpoint,
    std::sync::Arc<support::FakeTimeline>,
    tempfile::NamedTempFile,
) {
    use spul_browser::browser::LaunchOptions;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        for id in ids {
            let (stream, _) = listener.accept().await.unwrap();
            let mut client = tokio_tungstenite::accept_async(stream).await.unwrap();
            tokio::spawn(async move {
                while let Some(Ok(Message::Text(asked))) = client.next().await {
                    let asked: Value = serde_json::from_str(&asked).unwrap();
                    let result = match asked["method"].as_str().unwrap() {
                        "session.new" => json!({"sessionId": "one", "capabilities": {}}),
                        "browsingContext.getTree" => json!({"contexts": [{"context": id}]}),
                        _ => json!({}),
                    };
                    let reply = json!({"type": "success", "id": asked["id"], "result": result});
                    let reply = Message::Text(reply.to_string().into());
                    if client.send(reply).await.is_err() {
                        break;
                    }
                }
            });
        }
    });
    let pids = tempfile::NamedTempFile::new().unwrap();
    let mut options = LaunchOptions::firefox(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/support/firefox-stand-in.sh"
    ));
    options.args = vec![
        format!("--pids={}", pids.path().display()),
        format!("--answers-at={url}"),
    ];
    let (endpoint, timeline) = support::endpoint_of(options, Default::default()).await;
    (endpoint, timeline, pids)
}

/// How often the recording has the client's first command, `session.new`, and
/// how often an answer to it.
#[cfg(unix)]
fn asked_and_answered(timeline: &support::FakeTimeline) -> (usize, usize) {
    let actions = timeline.events();
    let count = |key: &str| {
        let of = actions.iter().filter(|e| e.stream == Stream::Action);
        of.filter(|e| e.body[key] == 1).count()
    };
    (count("id"), count("reply_to"))
}

#[cfg(unix)]
#[tokio::test]
async fn a_firefox_whose_tab_has_no_id_is_replaced_before_the_client_has_its_session() {
    let (endpoint, timeline, pids) = endpoint_with_first_tabs(&[None, Some("tab")]).await;
    let mut client = Client::connect(&endpoint.url()).await;
    let new = client
        .call("session.new", json!({"capabilities": {}}))
        .await;
    assert_eq!(new["type"], "success", "{new}");
    let tree = client.call("browsingContext.getTree", json!({})).await;
    assert_eq!(tree["result"]["contexts"][0]["context"], "tab", "{tree}");

    let pids = std::fs::read_to_string(pids.path()).unwrap();
    let runs: Vec<_> = pids
        .lines()
        .map(|pid| {
            let mut asks = std::process::Command::new("kill");
            asks.args(["-0", pid]).output().unwrap().status.success()
        })
        .collect();
    assert_eq!(
        runs,
        [false, true],
        "the first was stopped, the second runs"
    );

    client.call("session.end", json!({})).await;
    within(endpoint.next_finished()).await.unwrap();
    // The client asked once and was answered once, so the recording says so.
    assert_eq!(asked_and_answered(&timeline), (1, 1));
}

#[cfg(unix)]
#[tokio::test]
async fn a_firefox_whose_tab_never_has_an_id_gives_the_client_no_session() {
    let (endpoint, timeline, _pids) = endpoint_with_first_tabs(&[None; 3]).await;
    let mut client = Client::connect(&endpoint.url()).await;
    let new = client
        .call("session.new", json!({"capabilities": {}}))
        .await;
    assert_eq!(new["error"], "session not created", "{new}");
    let message = new["message"].as_str().unwrap();
    assert!(message.contains("gave its first tab no id"), "{message}");
    within(endpoint.next_finished()).await.unwrap_err();
    assert_eq!(asked_and_answered(&timeline), (1, 1));
}

/// A browser that speaks BiDi dismisses a dialog as it opens, unless it is
/// told not to: the client did not ask for BiDi, so it does not know.
#[tokio::test]
async fn a_dialog_stays_open_for_the_client_to_answer() {
    let Some((endpoint, timeline)) = endpoint().await else {
        return;
    };
    let addr = endpoint.local_addr();
    let send = |method: &'static str, path: String, body: Option<Value>| async move {
        let (status, body) = within(http(addr, method, &path, body)).await;
        assert_eq!(status, 200, "{path}: {body}");
        body["value"].clone()
    };
    let session = send("POST", "/session".into(), Some(json!({"capabilities": {}}))).await;
    let session = format!("/session/{}", session["sessionId"].as_str().unwrap());
    let url = serve("<button onclick=\"document.title = confirm('Pay?')\">Pay</button>").await;
    send(
        "POST",
        format!("{session}/url"),
        Some(json!({ "url": url })),
    )
    .await;
    let css = json!({"using": "css selector", "value": "button"});
    let button = send("POST", format!("{session}/element"), Some(css)).await;
    let button = button.as_object().unwrap().values().next().unwrap().clone();
    let click = format!("{session}/element/{}/click", button.as_str().unwrap());
    send("POST", click, Some(json!({}))).await;
    send("POST", format!("{session}/alert/accept"), Some(json!({}))).await;
    assert_eq!(send("GET", format!("{session}/title"), None).await, "true");
    // The page before the click has its frame; the dialog's has none.
    let events = timeline.events();
    let frames = events.iter().filter(|e| e.stream == Stream::Frame);
    assert_eq!(frames.count(), 1);
    let said: Vec<_> = events.iter().filter(|e| e.stream == Stream::Log).collect();
    let pay = json!({"level": "info", "text": "Pay?", "source": "confirm"});
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(said[0].body, pay);
}

/// One that asked for BiDi gets what a browser does with dialogs over BiDi.
#[tokio::test]
async fn a_client_that_asks_for_bidi_has_its_dialogs_dismissed() {
    let Some((endpoint, _)) = endpoint().await else {
        return;
    };
    let caps = json!({"capabilities": {"alwaysMatch": {"webSocketUrl": true}}});
    let created = http(endpoint.local_addr(), "POST", "/session", Some(caps));
    let (_, created) = within(created).await;
    let prompts = &created["value"]["capabilities"]["unhandledPromptBehavior"];
    assert_eq!(prompts, "dismiss and notify");
}
