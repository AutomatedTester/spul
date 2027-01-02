//! Redirects the browser follows past the gate, as Chrome 159 reports them:
//! no `network.beforeRequestSent` for the next hop, only how it ended.
//!
//! Chrome does it now and then, so a scripted remote end sends the events
//! here, each sequence as Chrome sent it.

use std::{collections::BTreeMap, future::Future, sync::Arc, time::Duration};

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use spul_browser::bidi::{BidiClient, BidiEvent};
use spul_protocol::world::World;
use spul_world::{
    addresses::Addresses,
    catcher::Catcher,
    gate::Mode,
    network::{Interceptor, Options},
    services::{self, Service, ServiceGate, Step},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    time::timeout,
};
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
                            // As Chrome says it of a request it mixed up.
                            let lost = command["params"]["statusCode"] == 410;
                            let _ = tell.send(command);
                            if lost {
                                let error = json!({"type": "error", "id": id,
                                    "error": "no such request", "message": "none"});
                                let _ = sink.send(Message::Text(error.to_string().into())).await;
                                continue;
                            }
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

    /// The browser follows a redirect and holds the next request, `hop` by
    /// its count.
    fn follows(&self, hop: u64, method: &str, url: &str) {
        let held = json!({"isBlocked": true, "intercepts": ["gate"]});
        self.event("beforeRequestSent", hop, method, url, held);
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

/// The slice of one service, `shop`, at `port`.
async fn services(world: &World, port: u16) -> Arc<ServiceGate> {
    let service = Service {
        port,
        given: false,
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
        real_time: Default::default(),
        outside: None,
        addresses: Addresses::default(),
    };
    let services = ServiceGate::start(services, Arc::new(|_: Step| {})).await;
    Arc::new(services.unwrap())
}

const SERVED: &str = "HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nserved";

/// A server that answers one request, and what that was.
async fn server(answer: &'static str) -> (u16, tokio::task::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let served = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut heard = String::new();
        loop {
            let mut some = [0; 4096];
            let n = stream.read(&mut some).await.unwrap();
            heard += std::str::from_utf8(&some[..n]).unwrap();
            let Some((head, body)) = heard.split_once("\r\n\r\n") else {
                continue;
            };
            let length = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length: "));
            if body.len() >= length.map_or(0, |l| l.parse().unwrap()) {
                break;
            }
        }
        stream.write_all(answer.as_bytes()).await.unwrap();
        heard
    });
    (port, served)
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
    let services = services(&world, 1).await;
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

/// The gate with its catcher, and what everyone hears of the browser.
struct Catching {
    browser: Scripted,
    gate: Interceptor,
    catcher: Catcher,
    told: tokio::sync::broadcast::Receiver<BidiEvent>,
}

impl Catching {
    async fn new(world: World, services: Option<Arc<ServiceGate>>) -> Catching {
        Catching::with(options(world), services).await
    }

    async fn with(options: Options, services: Option<Arc<ServiceGate>>) -> Catching {
        let browser = Scripted::new().await;
        let client = browser.client.clone();
        let gate = match services {
            Some(services) => within(Interceptor::before(client, options, services)).await,
            None => within(Interceptor::start(client, options)).await,
        };
        let gate = gate.unwrap();
        let catcher = Catcher::start().await.unwrap();
        gate.catch(&catcher);
        let told = browser.client.events();
        Catching {
            browser,
            gate,
            catcher,
            told,
        }
    }

    /// The page asks for `url`, and the gate has answered.
    async fn answered(&mut self, method: &str, url: &str) {
        self.browser.asks(method, url);
        while within(self.browser.heard.recv()).await.unwrap()["method"]
            != "network.provideResponse"
        {}
    }

    /// What the proxy gives the browser for a request it did not hold.
    /// Nothing when the proxy closes the connection.
    async fn asked(&self, method: &str, url: &str, headers: &str, body: &str) -> String {
        let mut stream = TcpStream::connect(self.catcher.address()).await.unwrap();
        let host = url.split('/').nth(2).unwrap();
        let length = body.len();
        let request = format!(
            "{method} {url} HTTP/1.1\r\nHost: {host}\r\nProxy-Connection: keep-alive\r\n\
             Accept-Encoding: gzip\r\n{headers}Content-Length: {length}\r\n\r\n{body}"
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut answer = Vec::new();
        let _ = within(stream.read_to_end(&mut answer)).await;
        String::from_utf8(answer).unwrap()
    }

    /// What was told so far of `r1`: each event's name, count, URL and status.
    async fn told(&mut self) -> Vec<String> {
        self.browser.caught_up().await;
        let mut told = Vec::new();
        while let Ok(BidiEvent { method, params }) = self.told.try_recv() {
            if params["request"]["request"] == "r1" {
                let method = method.strip_prefix("network.").unwrap();
                let url = params["request"]["url"].as_str().unwrap();
                let status = &params["response"]["status"];
                told.push(format!(
                    "{method} {} {url} {status}",
                    params["redirectCount"]
                ));
            }
        }
        told
    }
}

/// `/moved` leads to `/new`, and that to `/gone`, to which the browser takes
/// no answer.
fn chained() -> World {
    let mut world = world("gated");
    let fixtures = world.fixtures.as_mut().unwrap();
    for (name, url, response) in [
        (
            "new",
            "http://app.test/new",
            json!({"status": 302, "headers": {"location": "/gone"}}),
        ),
        ("gone", "http://app.test/gone", json!({"status": 410})),
    ] {
        let fixture = json!({"match": {"url": url}, "response": response});
        fixtures.insert(name.into(), serde_json::from_value(fixture).unwrap());
    }
    world
}

const AS_USUAL: [&str; 4] = [
    "beforeRequestSent 0 http://app.test/moved null",
    "responseCompleted 0 http://app.test/moved 302",
    "beforeRequestSent 1 http://app.test/new null",
    "responseCompleted 1 http://app.test/new 200",
];

/// Chrome sends the request it does not hold first, and then tells of the
/// redirect in the next request's name. Whoever listens hears neither slip.
#[tokio::test]
async fn a_caught_request_is_answered_and_told_as_any_other() {
    let mut c = Catching::new(world("gated"), None).await;
    c.answered("POST", "http://app.test/moved").await;
    let answer = c.asked("GET", "http://app.test/new", "", "").await;
    assert!(answer.starts_with("HTTP/1.1 200 "), "{answer}");
    assert!(answer.ends_with("\r\n\r\nnew"), "{answer}");
    c.browser.redirected("POST", "http://app.test/new", "/new");
    assert_eq!(c.told().await, AS_USUAL);
    assert_eq!(c.gate.caught(), ["GET http://app.test/new"]);
    let report = within(c.gate.stop()).await;
    assert_eq!(report.tool_errors, [""; 0]);
    let handled: Vec<_> = report
        .handled
        .iter()
        .map(|h| (&*h.url, h.redirect_count))
        .collect();
    assert_eq!(
        handled[..2],
        [("http://app.test/moved", 0), ("http://app.test/new", 1)]
    );
}

/// Or it tells of the redirect first.
#[tokio::test]
async fn a_caught_request_can_come_after_the_redirect() {
    let mut c = Catching::new(world("gated"), None).await;
    c.answered("POST", "http://app.test/moved").await;
    c.browser.redirected("POST", "http://app.test/new", "/new");
    c.browser.caught_up().await;
    let answer = c.asked("GET", "http://app.test/new", "", "").await;
    assert!(answer.ends_with("\r\n\r\nnew"), "{answer}");
    assert_eq!(c.told().await, AS_USUAL);
    assert_eq!(within(c.gate.stop()).await.tool_errors, [""; 0]);
}

/// The browser refuses the page an answer from another origin that does not
/// allow it, and says so itself.
#[tokio::test]
async fn an_answer_the_page_may_not_read_fails_as_the_browser_says() {
    let mut c = Catching::new(world("gated"), None).await;
    c.answered("GET", "http://app.test/moved").await;
    let origin = "Origin: http://other.test\r\n";
    c.asked("GET", "http://app.test/new", origin, "").await;
    c.browser.fails(1, "http://app.test/new", "net::ERR_FAILED");
    let told = c.told().await;
    assert_eq!(told[..3], AS_USUAL[..3]);
    assert_eq!(told[3..], ["fetchError 1 http://app.test/new null"]);
    assert_eq!(within(c.gate.stop()).await.tool_errors, [""; 0]);
}

/// It lets the page have what it cannot read (`fetch` with `mode: "no-cors"`),
/// and then says nothing.
#[tokio::test]
async fn an_answer_the_page_only_gets_unread_ends_the_request_too() {
    let mut c = Catching::new(world("gated"), None).await;
    c.answered("GET", "http://app.test/moved").await;
    let origin = "Origin: http://other.test\r\n";
    c.asked("GET", "http://app.test/new", origin, "").await;
    let ended = async {
        loop {
            let BidiEvent { method, params } = c.told.recv().await.unwrap();
            if method == "network.responseCompleted" && params["redirectCount"] == 1 {
                return params["response"]["status"].clone();
            }
        }
    };
    assert_eq!(within(ended).await, 200);
}

/// Nothing says what led to a request that no redirect names: it does not
/// reach the network.
#[tokio::test]
async fn a_request_that_no_redirect_leads_to_goes_nowhere() {
    let mut c = Catching::new(world("gated"), None).await;
    c.answered("GET", "http://app.test/moved").await;
    assert_eq!(c.asked("GET", "http://app.test/", "", "").await, "");
    assert_eq!(c.asked("POST", "http://app.test/new", "", "").await, "");
    assert_eq!(c.gate.caught(), [""; 0]);
    c.browser.caught_up().await;
    assert_eq!(c.gate.escaped(), [""; 0]);
}

/// When the browser says that a redirect led to it, the run cannot tell.
#[tokio::test]
async fn a_stopped_request_that_a_redirect_led_to_is_a_tool_error() {
    let mut c = Catching::new(world("gated"), None).await;
    c.browser.asks("GET", "http://app.test/moved");
    c.browser.caught_up().await;
    c.browser
        .fails(0, "http://app.test/moved", "net::ERR_ABORTED");
    c.browser.caught_up().await;
    assert_eq!(c.asked("GET", "http://app.test/new", "", "").await, "");
    c.browser
        .fails(1, "http://app.test/new", "net::ERR_EMPTY_RESPONSE");
    c.browser.caught_up().await;
    let expected =
        "GET http://app.test/new did not pass the gate, so Spul stopped it (a browser gap)";
    assert_eq!(c.gate.escaped(), [expected]);
}

/// The page left after the redirect, and never asked for what it leads to.
#[tokio::test]
async fn a_redirect_that_nothing_followed_is_no_escape() {
    let mut c = Catching::new(world("gated"), None).await;
    c.answered("GET", "http://app.test/moved").await;
    c.browser.redirected("GET", "http://app.test/new", "/new");
    c.browser.caught_up().await;
    assert_eq!(c.gate.escaped(), [""; 0]);
    c.browser
        .fails(1, "http://app.test/new", "net::ERR_ABORTED");
    c.browser.caught_up().await;
    assert_eq!(c.gate.escaped(), [""; 0]);
    assert_eq!(within(c.gate.stop()).await.tool_errors, [""; 0]);
}

/// What the gate lets by passes through, and is not counted.
#[tokio::test]
async fn a_request_to_a_pass_through_host_passes() {
    let mut open = world("gated");
    open.pass_through = Some(vec!["127.0.0.1:*".into()]);
    let c = Catching::new(open, None).await;
    let (port, served) = server(SERVED).await;
    let url = format!("http://127.0.0.1:{port}/a?b=1");
    let answer = c.asked("POST", &url, "X-Mine: 1\r\n", "sent").await;
    assert!(answer.ends_with("\r\n\r\nserved"), "{answer}");
    let served = served.await.unwrap();
    assert!(served.starts_with("POST /a?b=1 HTTP/1.1\r\n"), "{served}");
    assert!(served.contains("x-mine: 1\r\n"), "{served}");
    assert!(!served.contains("proxy-connection"), "{served}");
    assert!(served.ends_with("\r\n\r\nsent"), "{served}");
    assert_eq!(c.gate.caught(), [""; 0]);
}

/// While recording, a request that nothing declares goes to the network, and
/// one that a fixture answers does not.
#[tokio::test]
async fn a_request_to_record_passes() {
    let recording = Options {
        mode: Mode::Record,
        ..options(world("gated"))
    };
    let mut c = Catching::with(recording, None).await;
    let (port, served) = server(SERVED).await;
    c.answered("GET", "http://app.test/moved").await;
    let url = format!("http://127.0.0.1:{port}/new");
    let answer = c.asked("GET", &url, "", "").await;
    assert!(answer.ends_with("\r\n\r\nserved"), "{answer}");
    let served = served.await.unwrap();
    assert!(served.starts_with("GET /new HTTP/1.1\r\n"), "{served}");
    assert_eq!(c.gate.caught(), [""; 0]);
    let answer = c.asked("GET", "http://app.test/new", "", "").await;
    assert!(answer.ends_with("\r\n\r\nnew"), "{answer}");
    assert_eq!(c.gate.caught(), ["GET http://app.test/new"]);
}

/// A 304 says how long the answer is that the browser kept, and brings none.
#[tokio::test]
async fn an_answer_without_its_body_passes() {
    let mut open = world("gated");
    open.pass_through = Some(vec!["127.0.0.1:*".into()]);
    let c = Catching::new(open, None).await;
    let kept = "HTTP/1.1 304 Not Modified\r\nContent-Length: 6\r\nConnection: close\r\n\r\n";
    let (port, _served) = server(kept).await;
    let url = format!("http://127.0.0.1:{port}/");
    let answer = c.asked("GET", &url, "", "").await;
    assert!(answer.starts_with("HTTP/1.1 304 "), "{answer}");
}

/// A 307 sends the body again, and the service has to get it.
#[tokio::test]
async fn a_caught_request_to_a_service_brings_its_body() {
    let (port, served) = server(SERVED).await;
    let mut world = world("gated");
    let moved = json!({
        "match": {"url": "http://app.test/moved"},
        "response": {"status": 307, "headers": {"location": "http://shop/basket"}},
    });
    let fixtures = world.fixtures.as_mut().unwrap();
    fixtures.insert("moved".into(), serde_json::from_value(moved).unwrap());
    let services = services(&world, port).await;
    let mut c = Catching::new(world, Some(services)).await;
    c.answered("POST", "http://app.test/moved").await;
    let answer = c.asked("POST", "http://shop/basket", "", "one pear").await;
    assert!(answer.ends_with("\r\n\r\nserved"), "{answer}");
    let served = served.await.unwrap();
    assert!(served.starts_with("POST /basket HTTP/1.1\r\n"), "{served}");
    assert!(served.ends_with("\r\n\r\none pear"), "{served}");
    assert!(!served.contains("accept-encoding"), "{served}");
}

/// It mostly does not, and then the page can still leave.
#[tokio::test]
async fn a_page_that_leaves_after_a_caught_redirect_is_no_tool_error() {
    let mut c = Catching::new(chained(), None).await;
    c.answered("GET", "http://app.test/moved").await;
    c.asked("GET", "http://app.test/new", "", "").await;
    c.browser.follows(2, "GET", "http://app.test/gone");
    c.browser.caught_up().await;
    assert_eq!(c.gate.escaped(), [""; 0]);
}

/// Chrome can mix up the request after a caught one with it: it gives it the
/// same count, holds it and then takes no answer to it.
#[tokio::test]
async fn a_request_the_browser_mixes_up_is_a_tool_error() {
    let mut c = Catching::new(chained(), None).await;
    c.answered("GET", "http://app.test/moved").await;
    let answer = c.asked("GET", "http://app.test/new", "", "").await;
    assert!(answer.starts_with("HTTP/1.1 302 "), "{answer}");
    c.browser.follows(1, "GET", "http://app.test/gone");
    let told = c.told().await;
    assert_eq!(
        told[3..],
        [
            "responseCompleted 1 http://app.test/new 302",
            "beforeRequestSent 2 http://app.test/gone null"
        ]
    );
    let expected = "GET http://app.test/gone waits for an answer the browser does not take, \
                    after a redirect it did not report (a browser gap)";
    assert_eq!(c.gate.escaped(), [expected]);
}
