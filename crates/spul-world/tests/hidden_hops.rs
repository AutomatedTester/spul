//! Redirects the browser follows past the gate, as Chrome 159 reports them:
//! no `network.beforeRequestSent` for the next hop, only how it ended.
//!
//! Chrome does it now and then, so a scripted remote end sends the events
//! here, each sequence as Chrome sent it.

use std::{collections::BTreeMap, future::Future, sync::Arc, time::Duration};

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use spul_browser::bidi::BidiClient;
use spul_protocol::world::World;
use spul_world::{
    gate::Mode,
    network::{Interceptor, Options},
    services::{self, Service, ServiceGate, Step},
};
use tokio::{net::TcpListener, sync::mpsc, time::timeout};
use tokio_tungstenite::tungstenite::Message;

async fn within<T>(f: impl Future<Output = T>) -> T {
    timeout(Duration::from_secs(20), f)
        .await
        .expect("timed out")
}

/// A browser that answers every command and sends the events it is given.
/// The commands it was sent come out of `heard`.
struct Scripted {
    client: Arc<BidiClient>,
    events: mpsc::UnboundedSender<Value>,
    heard: mpsc::UnboundedReceiver<Value>,
}

impl Scripted {
    async fn new() -> Scripted {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let (events, mut to_send) = mpsc::unbounded_channel::<Value>();
        let (tell, heard) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let socket = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let (mut sink, mut source) = socket.split();
            loop {
                let reply = tokio::select! {
                    message = source.next() => match message {
                        Some(Ok(Message::Text(text))) => {
                            let command: Value = serde_json::from_str(&text).unwrap();
                            let result = match command["method"].as_str().unwrap() {
                                "session.subscribe" => json!({"subscription": "s"}),
                                "network.addIntercept" => json!({"intercept": "gate"}),
                                "network.addDataCollector" => json!({"collector": "c"}),
                                _ => json!({}),
                            };
                            let id = command["id"].clone();
                            let _ = tell.send(command);
                            json!({"type": "success", "id": id, "result": result})
                        }
                        Some(Ok(_)) => continue,
                        _ => return,
                    },
                    Some(event) = to_send.recv() => event,
                };
                if sink
                    .send(Message::Text(reply.to_string().into()))
                    .await
                    .is_err()
                {
                    return;
                }
            }
        });
        Scripted {
            client: Arc::new(within(BidiClient::connect(&url)).await.unwrap()),
            events,
            heard,
        }
    }

    /// Sends the event `network.<name>` for one hop of the request `r1`.
    fn event(&self, name: &str, hop: u64, method: &str, url: &str, more: Value) {
        let mut params = json!({
            "context": "tab", "navigation": null, "timestamp": 0,
            "isBlocked": false, "redirectCount": hop,
            "request": {
                "request": "r1", "method": method, "url": url, "headers": [],
                "cookies": [], "headersSize": 0, "bodySize": 0, "timings": {},
            },
        });
        for (key, value) in more.as_object().unwrap() {
            params[key] = value.clone();
        }
        let event = json!({"type": "event", "method": format!("network.{name}"), "params": params});
        self.events.send(event).unwrap();
    }

    /// The page asks for `url`, and the gate holds the request.
    fn asks(&self, method: &str, url: &str) {
        let held = json!({"isBlocked": true, "intercepts": ["gate"]});
        self.event("beforeRequestSent", 0, method, url, held);
    }

    /// The redirect that answers it arrives. Its request's URL is by now
    /// `named`: its target's, when the browser has followed it unannounced.
    fn redirected(&self, method: &str, named: &str, target: &str) {
        let headers = json!([{"name": "Location", "value": {"type": "string", "value": target}}]);
        let response = json!({"url": named, "status": 302, "headers": headers});
        let more = json!({"response": response});
        self.event("responseCompleted", 0, method, named, more);
    }

    fn fails(&self, hop: u64, url: &str, why: &str) {
        self.event("fetchError", hop, "GET", url, json!({"errorText": why}));
    }

    /// Returns once the gate has heard every event sent so far: it answers
    /// this last one, a page's, which waits for no turn.
    async fn caught_up(&mut self) {
        let held = json!({
            "isBlocked": true, "intercepts": ["gate"], "navigation": "n",
            "request": {
                "request": "r2", "method": "GET", "url": "http://app.test/", "headers": [],
                "bodySize": 0,
            },
        });
        self.event("beforeRequestSent", 0, "GET", "", held);
        while within(self.heard.recv()).await.unwrap()["params"]["request"] != "r2" {}
    }
}

/// `fine.test` is a pass-through host, and fixtures answer for `app.test`.
fn world(network: &str) -> World {
    let answer = |url: &str, response: Value| json!({"match": {"url": url}, "response": response});
    let moved = json!({"status": 302, "headers": {"location": "/new"}});
    let world = json!({
        "network": network,
        "pass_through": ["fine.test"],
        "fixtures": {
            "home": answer("http://app.test/", json!({"body": "home"})),
            "moved": answer("http://app.test/moved", moved),
            "new": answer("http://app.test/new", json!({"body": "new"})),
        },
    });
    serde_json::from_value(world).unwrap()
}

fn options(world: World) -> Options {
    Options {
        world,
        mode: Mode::Replay,
        tape: None,
        tape_path: None,
        root: std::env::temp_dir(),
        contexts: None,
    }
}

async fn gated(browser: &Scripted) -> Interceptor {
    let options = options(world("gated"));
    within(Interceptor::start(browser.client.clone(), options))
        .await
        .unwrap()
}

fn escape(hop: &str) -> String {
    format!("{hop} reached the network without passing the gate (a browser gap)")
}

const UNKNOWN_NAME: &str = "net::ERR_NAME_NOT_RESOLVED";

/// Nothing on the network answers for a name only Spul knows, so the hop
/// fails there. The page then shows an error that is not the app's: the
/// gate knows as soon as the browser says so, not only when it stops.
#[tokio::test]
async fn a_hidden_hop_that_fails_reached_the_network() {
    let mut browser = Scripted::new().await;
    let gate = gated(&browser).await;
    browser.asks("POST", "http://app.test/moved");
    browser.redirected("POST", "http://app.test/new", "/new");
    browser.fails(1, "http://app.test/new", UNKNOWN_NAME);
    browser.caught_up().await;
    let expected = [escape("GET http://app.test/new")];
    assert_eq!(gate.escaped(), expected);
    assert_eq!(within(gate.stop()).await.tool_errors, expected);
}

/// The browser can say nothing at all of the hop, however it ended.
#[tokio::test]
async fn a_hidden_hop_that_says_nothing_reached_the_network() {
    let mut browser = Scripted::new().await;
    let gate = gated(&browser).await;
    browser.asks("GET", "http://app.test/moved");
    browser.redirected("GET", "http://app.test/new", "/new");
    browser.caught_up().await;
    assert_eq!(gate.escaped(), [escape("GET http://app.test/new")]);
}

/// A form sent to the address it leads back to: the redirect's own event
/// names the same URL either way, and only the error tells.
#[tokio::test]
async fn a_hidden_hop_back_to_the_same_address_reached_the_network() {
    let mut browser = Scripted::new().await;
    let gate = gated(&browser).await;
    browser.asks("POST", "http://app.test/moved");
    browser.redirected("POST", "http://app.test/moved", "/moved");
    browser.fails(1, "http://app.test/moved", UNKNOWN_NAME);
    browser.caught_up().await;
    let expected = [escape("GET http://app.test/moved")];
    assert_eq!(gate.escaped(), expected);
    assert_eq!(within(gate.stop()).await.tool_errors, expected);
}

/// `fetch` with `redirect: "manual"`: Chrome names the next hop in an error,
/// though it never asked for it.
#[tokio::test]
async fn a_redirect_the_page_did_not_follow_is_no_escape() {
    let mut browser = Scripted::new().await;
    let gate = gated(&browser).await;
    browser.asks("GET", "http://app.test/moved");
    browser.redirected("GET", "http://app.test/moved", "/new");
    browser.fails(1, "http://app.test/new", "net::ERR_ABORTED");
    browser.caught_up().await;
    assert_eq!(gate.escaped(), [""; 0]);
    assert_eq!(within(gate.stop()).await.tool_errors, [""; 0]);
}

/// The gate would have let it go to the network as well.
#[tokio::test]
async fn a_hidden_hop_to_a_pass_through_host_is_no_escape() {
    let mut browser = Scripted::new().await;
    let gate = gated(&browser).await;
    browser.asks("GET", "http://app.test/moved");
    browser.redirected("GET", "http://fine.test/new", "http://fine.test/new");
    browser.fails(1, "http://fine.test/new", UNKNOWN_NAME);
    browser.caught_up().await;
    assert_eq!(gate.escaped(), [""; 0]);
    assert_eq!(within(gate.stop()).await.tool_errors, [""; 0]);
}

/// While recording, the gate would have sent the hop to the network too, and
/// a request that fails there is not for the tape.
#[tokio::test]
async fn a_hidden_hop_that_fails_while_recording_is_no_escape() {
    let mut browser = Scripted::new().await;
    let options = Options {
        mode: Mode::Record,
        ..options(world("gated"))
    };
    let gate = Interceptor::start(browser.client.clone(), options);
    let gate = within(gate).await.unwrap();
    browser.asks("GET", "http://app.test/moved");
    browser.redirected("GET", "http://gone.test/", "http://gone.test/");
    browser.fails(1, "http://gone.test/", UNKNOWN_NAME);
    browser.caught_up().await;
    assert_eq!(gate.escaped(), [""; 0]);
    assert_eq!(within(gate.stop()).await.tool_errors, [""; 0]);
}

/// A directory's fallback answers for a page the app's own code routes, and
/// for nothing else: a missed page has to be judged as a page.
#[tokio::test]
async fn a_hidden_page_that_a_directory_answers_reached_the_network_while_recording() {
    let built = tempfile::tempdir().unwrap();
    std::fs::write(built.path().join("index.html"), "built").unwrap();
    let mut browser = Scripted::new().await;
    let mut world = serde_json::to_value(world("gated")).unwrap();
    world["fixtures"]["built"] = json!({
        "match": {"url": "http://built.test/**"},
        "response": {"dir": ".", "fallback": "index.html"},
    });
    let options = Options {
        mode: Mode::Record,
        root: built.path().into(),
        ..options(serde_json::from_value(world).unwrap())
    };
    let gate = Interceptor::start(browser.client.clone(), options);
    let gate = within(gate).await.unwrap();
    let page = json!({"isBlocked": true, "intercepts": ["gate"], "navigation": "n"});
    browser.event("beforeRequestSent", 0, "GET", "http://app.test/moved", page);
    let deep = "http://built.test/orders/7";
    let failed = json!({"errorText": UNKNOWN_NAME, "navigation": "n"});
    browser.event("fetchError", 1, "GET", deep, failed);
    browser.caught_up().await;
    let expected = [escape("GET http://built.test/orders/7")];
    assert_eq!(gate.escaped(), expected);
    assert_eq!(within(gate.stop()).await.tool_errors, expected);
}

/// In front of services, a hop to one of them goes to that service, also
/// when the network is open.
#[tokio::test]
async fn a_hidden_hop_to_a_service_reached_the_network() {
    let mut browser = Scripted::new().await;
    let world = world("open");
    let service = Service {
        port: 1,
        in_slice: true,
    };
    let services = services::Options {
        world: world.clone(),
        mode: Mode::Replay,
        tape: None,
        tape_path: None,
        root: std::env::temp_dir(),
        services: BTreeMap::from([("shop".into(), service)]),
        code: None,
        now_ms: Some(0.0),
        outside: None,
    };
    let services = ServiceGate::start(services, Arc::new(|_: Step| {})).await;
    let services = Arc::new(services.unwrap());
    let gate = Interceptor::before(browser.client.clone(), options(world), services);
    let gate = within(gate).await.unwrap();
    browser.asks("GET", "http://app.test/moved");
    browser.redirected("GET", "http://shop/basket", "http://shop/basket");
    browser.fails(1, "http://shop/basket", UNKNOWN_NAME);
    browser.caught_up().await;
    let expected = [escape("GET http://shop/basket")];
    assert_eq!(gate.escaped(), expected);
    assert_eq!(within(gate.stop()).await.tool_errors, expected);
}
