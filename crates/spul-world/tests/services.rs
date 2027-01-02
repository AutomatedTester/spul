//! The gate between services: every call passes through it, traced and
//! recorded, answered by the service when it is in the slice and by the
//! world when it is not.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use serde_json::json;
use spul_protocol::{
    timeline::{trace_context, AnsweredBy, NetworkPhase},
    world::{
        BodyEncoding, Fixture, FixtureResponse, NetworkMode, RequestMatch, Tape, TapeEntry,
        TapeRequest, TapeResponse, TapeStatus, World,
    },
};
use spul_world::{
    addresses::Addresses,
    gate::Mode,
    services::{Failure, Options, Outgoing, SendError, Service, ServiceGate, Step},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

const CART: &str = "cart";
const PRICING: &str = "pricing";

/// A service that answers every request with `body` and keeps the requests
/// it got.
async fn service(body: &'static str) -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let got = Arc::new(Mutex::new(Vec::new()));
    let seen = got.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let seen = seen.clone();
            tokio::spawn(async move {
                let text = read_message(&mut stream).await;
                seen.lock().unwrap().push(text);
                let answer = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nset-cookie: a=1\r\n\
                     set-cookie: b=2\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(answer.as_bytes()).await.unwrap();
            });
        }
    });
    (port, got)
}

/// One HTTP message with an optional `content-length` body.
async fn read_message(stream: &mut TcpStream) -> String {
    let mut text = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = stream.read(&mut chunk).await.unwrap();
        text.extend_from_slice(&chunk[..n]);
        let so_far = String::from_utf8_lossy(&text).to_lowercase();
        if let Some(end) = so_far.find("\r\n\r\n") {
            let length: usize = so_far
                .split("content-length: ")
                .nth(1)
                .and_then(|r| r.split("\r\n").next()?.parse().ok())
                .unwrap_or(0);
            if text.len() >= end + 4 + length {
                break;
            }
        }
        if n == 0 {
            break;
        }
    }
    String::from_utf8(text).unwrap()
}

/// What a caller got: the whole response, or an empty string when the
/// connection closed without one.
async fn call(url: &str, method: &str, path: &str, headers: &str, body: &str) -> String {
    let addr = url.strip_prefix("http://").unwrap().trim_end_matches('/');
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let request = format!(
        "{method} {path} HTTP/1.1\r\nhost: {addr}\r\n{headers}content-length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut out = String::new();
    let _ = stream.read_to_string(&mut out).await;
    out
}

type Steps = Arc<Mutex<Vec<Step>>>;

/// A gate over cart (in the slice) and pricing (as given).
async fn gate(
    world: World,
    mode: Mode,
    tape: Option<Tape>,
    pricing: Service,
) -> (ServiceGate, Steps) {
    let steps: Steps = Arc::default();
    let sink = steps.clone();
    let options = options(world, mode, tape, pricing);
    let gate = ServiceGate::start(
        options,
        Arc::new(move |step: Step| sink.lock().unwrap().push(step)),
    )
    .await
    .unwrap();
    (gate, steps)
}

fn options(world: World, mode: Mode, tape: Option<Tape>, pricing: Service) -> Options {
    Options {
        world,
        mode,
        tape,
        tape_path: Some("app/tapes/t.json".into()),
        root: std::env::temp_dir(),
        services: BTreeMap::from([
            (
                CART.into(),
                Service {
                    port: 1,
                    given: false,
                    in_slice: true,
                },
            ),
            (PRICING.into(), pricing),
        ]),
        code: Some(format!("sha256:{}", "ab".repeat(32))),
        now_ms: None,
        real_time: Default::default(),
        outside: None,
        addresses: Addresses::default(),
    }
}

fn entry(method: &str, url: &str, body: &str) -> TapeEntry {
    TapeEntry {
        provenance: None,
        request: TapeRequest {
            method: method.into(),
            url: url.into(),
            headers: None,
            body: None,
            encoding: None,
        },
        response: TapeResponse {
            status: 200,
            headers: None,
            body: Some(body.into()),
            encoding: None,
        },
    }
}

#[tokio::test]
async fn a_call_to_a_service_in_the_slice_reaches_it_and_is_recorded_in_its_trace() {
    let (port, got) = service(r#"{"total":40}"#).await;
    let live = Service {
        port,
        given: false,
        in_slice: true,
    };
    let (gate, steps) = gate(World::default(), Mode::Replay, None, live).await;
    let trace = trace_context(0, "a1");
    let answer = call(
        &gate.url(CART, PRICING).unwrap(),
        "POST",
        "/quote?x=1",
        &format!(
            "traceparent: {}\r\ncontent-type: application/json\r\n",
            trace.traceparent()
        ),
        r#"{"lines":[]}"#,
    )
    .await;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(answer.ends_with(r#"{"total":40}"#), "{answer}");
    assert_eq!(answer.matches("set-cookie:").count(), 2, "{answer}");

    let request = got.lock().unwrap()[0].clone();
    assert!(request.starts_with("POST /quote?x=1 HTTP/1.1"), "{request}");
    assert!(
        request.contains(&format!("traceparent: {}", trace.traceparent())),
        "{request}"
    );
    assert!(
        request.contains(&format!("host: localhost:{port}")),
        "{request}"
    );
    assert!(request.ends_with(r#"{"lines":[]}"#), "{request}");

    let steps = steps.lock().unwrap().clone();
    assert_eq!(steps.len(), 2, "{steps:?}");
    for step in &steps {
        assert_eq!(step.origin.process, "service:cart");
        assert_eq!(step.origin.trace_id.as_deref(), Some(&*trace.trace_id));
        assert_eq!(step.origin.span_id.as_deref(), Some(&*trace.span_id));
        assert_eq!(step.request, "w1");
        assert_eq!(step.url, "http://pricing/quote?x=1");
        assert_eq!(step.method, "POST");
        assert_eq!(step.answered_by, None);
    }
    assert_eq!(steps[0].phase, NetworkPhase::Request);
    assert_eq!(steps[0].body.as_deref(), Some(&br#"{"lines":[]}"#[..]));
    assert_eq!(steps[1].phase, NetworkPhase::Response);
    assert_eq!(steps[1].status, Some(200));
    assert_eq!(steps[1].mime_type.as_deref(), Some("application/json"));
    assert_eq!(steps[1].body.as_deref(), Some(&br#"{"total":40}"#[..]));
    assert!(gate.open_calls().is_empty());
    let report = gate.stop().await;
    assert!(report.recorded.is_empty() && report.refused.is_empty());
}

#[tokio::test]
async fn a_call_to_a_service_outside_the_slice_is_answered_by_the_world_or_refused() {
    let world = World {
        fixtures: Some(BTreeMap::from([(
            "products".into(),
            Fixture {
                matches: RequestMatch {
                    method: None,
                    url: "http://pricing/products".into(),
                },
                response: FixtureResponse {
                    status: Some(203),
                    json: Some(json!({"products": []})),
                    ..Default::default()
                },
            },
        )])),
        ..Default::default()
    };
    let tape = Tape {
        version: 1,
        test: "t".into(),
        recorded_at: "2026-12-21T10:00:00Z".into(),
        entries: vec![entry("POST", "http://pricing/quote", "taped")],
    };
    let away = Service {
        port: 1,
        given: false,
        in_slice: false,
    };
    let (gate, steps) = gate(world, Mode::Replay, Some(tape), away).await;
    let url = gate.url(CART, PRICING).unwrap();
    let answer = call(&url, "GET", "/products", "", "").await;
    assert!(
        answer.starts_with("HTTP/1.1 203") && answer.ends_with(r#"{"products":[]}"#),
        "{answer}"
    );
    assert!(
        answer.contains("content-type: application/json"),
        "{answer}"
    );
    let answer = call(&url, "POST", "/quote", "", "{}").await;
    assert!(
        answer.starts_with("HTTP/1.1 200") && answer.ends_with("taped"),
        "{answer}"
    );
    // The tape's one entry is used up: nothing answers the second.
    assert_eq!(call(&url, "POST", "/quote", "", "{}").await, "");

    let steps = steps.lock().unwrap().clone();
    let phases: Vec<_> = steps
        .iter()
        .map(|s| (s.request.as_str(), s.phase))
        .collect();
    assert_eq!(
        phases,
        [
            ("w1", NetworkPhase::Request),
            ("w1", NetworkPhase::Response),
            ("w2", NetworkPhase::Request),
            ("w2", NetworkPhase::Response),
            ("w3", NetworkPhase::Request),
            ("w3", NetworkPhase::Refused),
        ]
    );
    assert_eq!(
        steps[1].answered_by,
        Some(AnsweredBy::Fixture {
            name: "products".into()
        })
    );
    assert_eq!(
        steps[3].answered_by,
        Some(AnsweredBy::Tape {
            tape: "app/tapes/t.json".into(),
            entry: 0
        })
    );
    // A call with no traceparent has a process and no trace.
    assert_eq!(steps[0].origin.trace_id, None);
    let report = gate.stop().await;
    assert_eq!(report.refused, ["POST http://pricing/quote"]);
    assert!(report.tool_errors.is_empty(), "{report:?}");
}

#[tokio::test]
async fn recording_tapes_each_answer_with_the_service_that_gave_it() {
    let (port, _) = service("{}").await;
    let live = Service {
        port,
        given: false,
        in_slice: true,
    };
    let (gate, steps) = gate(World::default(), Mode::Record, None, live).await;
    let url = gate.url(CART, PRICING).unwrap();
    call(
        &url,
        "POST",
        "/quote",
        "content-type: application/json\r\nauthorization: x\r\n",
        "{\"a\":1}",
    )
    .await;
    let report = gate.stop().await;
    assert_eq!(report.recorded.len(), 1);
    let entry = &report.recorded[0];
    assert_eq!(entry.request.url, "http://pricing/quote");
    assert_eq!(entry.request.body.as_deref(), Some("{\"a\":1}"));
    let headers: Vec<_> = entry.request.headers.as_ref().unwrap().keys().collect();
    assert_eq!(headers, ["content-type"]);
    assert_eq!(entry.response.body.as_deref(), Some("{}"));
    let headers = entry.response.headers.as_ref().unwrap();
    assert!(headers.contains_key("set-cookie") && !headers.contains_key("content-length"));
    let provenance = entry.provenance.as_ref().unwrap();
    assert_eq!(provenance.service, PRICING);
    assert_eq!(provenance.status, TapeStatus::Provisional);
    assert_eq!(steps.lock().unwrap()[1].answered_by, None);
}

#[tokio::test]
async fn what_a_fixture_answers_in_replay_is_not_taped() {
    let (port, _) = service("{}").await;
    let live = Service {
        port,
        given: false,
        in_slice: true,
    };
    let fixture = serde_json::json!({"fixtures": {"quote": {
        "match": {"method": "GET", "url": "http://pricing/quote"}, "response": {"body": "mine"}}}});
    let world = serde_json::from_value(fixture).unwrap();
    let (gate, _) = gate(world, Mode::Record, None, live).await;
    let url = gate.url(CART, PRICING).unwrap();
    let answer = call(&url, "GET", "/quote", "", "").await;
    assert!(!answer.contains("mine"), "the service answers: {answer}");
    call(&url, "GET", "/stock", "", "").await;
    let recorded = gate.stop().await.recorded;
    let urls: Vec<_> = recorded.iter().map(|e| &*e.request.url).collect();
    assert_eq!(urls, ["http://pricing/stock"]);
}

#[tokio::test]
async fn a_service_is_never_answered_from_a_built_app() {
    let dist = tempfile::tempdir().unwrap();
    std::fs::write(dist.path().join("index.html"), "the app").unwrap();
    // One directory there and one not: neither is a service's to ask.
    for dir in [dist.path().to_owned(), dist.path().join("gone")] {
        let fixture = serde_json::json!({"fixtures": {"app": {
            "match": {"url": "http://pricing/*"}, "response": {"dir": dir}}}});
        let world: World = serde_json::from_value(fixture).unwrap();
        let away = Service {
            port: 1,
            given: false,
            in_slice: false,
        };
        let (gate, steps) = gate(world.clone(), Mode::Replay, None, away).await;
        let url = gate.url(CART, PRICING).unwrap();
        assert_eq!(call(&url, "GET", "/", "", "").await, "");
        let refused = steps.lock().unwrap()[1].phase == NetworkPhase::Refused;
        assert!(refused, "{:?}", steps.lock().unwrap());
        assert!(gate.stop().await.tool_errors.is_empty());

        let (port, _) = service("{}").await;
        let live = Service {
            port,
            given: false,
            in_slice: true,
        };
        let (gate, _) = self::gate(world, Mode::Record, None, live).await;
        let url = gate.url(CART, PRICING).unwrap();
        assert!(call(&url, "GET", "/", "", "").await.contains("{}"));
        let recorded = gate.stop().await.recorded;
        assert_eq!(recorded.len(), 1, "taped, since nothing else answers it");
    }
}

#[tokio::test]
async fn a_service_that_cannot_be_reached_fails_the_call() {
    let gone = Service {
        port: 1,
        given: false,
        in_slice: true,
    };
    let (gate, steps) = gate(World::default(), Mode::Record, None, gone).await;
    assert_eq!(
        call(&gate.url(CART, PRICING).unwrap(), "GET", "/quote", "", "").await,
        ""
    );
    let steps = steps.lock().unwrap().clone();
    assert_eq!(steps[1].phase, NetworkPhase::Error);
    assert!(
        steps[1].error.as_deref().unwrap().contains("refused"),
        "{steps:?}"
    );
    // The service's failure, not Spul's.
    let report = gate.stop().await;
    assert!(report.tool_errors.is_empty() && report.incomplete.is_empty());
}

#[tokio::test]
async fn spul_sends_a_request_in_at_the_edge() {
    let (port, got) = service("[1]").await;
    let live = Service {
        port,
        given: false,
        in_slice: true,
    };
    // A fixture that fits is not asked: the request is for the service.
    let world = World {
        fixtures: Some(BTreeMap::from([(
            "all".into(),
            Fixture {
                matches: RequestMatch {
                    method: None,
                    url: "http://*".into(),
                },
                response: FixtureResponse::default(),
            },
        )])),
        ..Default::default()
    };
    let (gate, steps) = gate(world, Mode::Record, None, live).await;
    let trace = trace_context(0, "a1");
    let send = |service: &str| Outgoing {
        service: service.into(),
        method: "POST".into(),
        path: "/quote".into(),
        headers: vec![("x-one".into(), "1".into())],
        body: b"{}".to_vec(),
        trace: trace.clone(),
    };
    let answer = gate.send(send(PRICING)).await.unwrap();
    assert_eq!((answer.status, &answer.body[..]), (200, &b"[1]"[..]));
    assert_eq!(answer.headers.get_all("set-cookie").iter().count(), 2);
    let request = got.lock().unwrap()[0].clone();
    assert!(
        request.contains(&format!("traceparent: {}", trace.traceparent())),
        "{request}"
    );
    assert!(request.contains("x-one: 1"), "{request}");
    assert_eq!(
        gate.send(send(CART)).await.unwrap_err(),
        SendError::Service(Failure::Refused)
    );
    assert_eq!(
        gate.send(send("stock")).await.unwrap_err(),
        SendError::NotInSlice("stock".into())
    );
    let mut bad_path = send(PRICING);
    bad_path.path = "quote".into();
    let mut bad_header = send(PRICING);
    bad_header.headers = vec![("x one".into(), "1".into())];
    for bad in [bad_path, bad_header] {
        let error = gate.send(bad).await.unwrap_err();
        assert!(matches!(error, SendError::BadRequest(_)), "{error}");
    }
    let steps = steps.lock().unwrap().clone();
    assert_eq!(steps[0].origin.process, "spul");
    assert_eq!(steps[0].origin.span_id.as_deref(), Some(&*trace.span_id));
    assert_eq!(steps.len(), 4);
    // Never taped, even while recording.
    assert!(gate.stop().await.recorded.is_empty());
}

#[tokio::test]
async fn a_call_is_open_until_it_is_answered_or_its_caller_goes_away() {
    // A service that accepts and never answers.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let live = Service {
        port: listener.local_addr().unwrap().port(),
        given: false,
        in_slice: true,
    };
    let (gate, steps) = gate(World::default(), Mode::Replay, None, live).await;
    let mut changes = gate.changes();
    let url = gate.url(CART, PRICING).unwrap();
    let trace = trace_context(0, "a1");
    let header = format!("traceparent: {}\r\n", trace.traceparent());
    let calling = tokio::spawn(async move { call(&url, "GET", "/quote", &header, "").await });
    let open = loop {
        let open = gate.open_calls();
        if !open.is_empty() {
            break open;
        }
        changes.changed().await.unwrap();
    };
    assert_eq!(
        (open[0].from.as_str(), open[0].to.as_str()),
        (CART, PRICING)
    );
    assert_eq!(open[0].url, "http://pricing/quote");
    assert_eq!(open[0].trace_id, Some(trace.trace_id));
    calling.abort();
    while !gate.open_calls().is_empty() {
        changes.changed().await.unwrap();
    }
    let steps = steps.lock().unwrap().clone();
    assert_eq!(steps[1].phase, NetworkPhase::Error, "{steps:?}");
    assert!(steps[1].error.as_deref().unwrap().contains("gave up"));
}

#[tokio::test]
async fn an_answer_from_outside_the_slice_is_not_taped() {
    let (port, _) = service("{}").await;
    let away = Service {
        port,
        given: false,
        in_slice: false,
    };
    let (gate, _) = gate(World::default(), Mode::Record, None, away).await;
    call(&gate.url(CART, PRICING).unwrap(), "GET", "/quote", "", "").await;
    let report = gate.stop().await;
    assert!(report.recorded.is_empty() && report.incomplete.is_empty());
    let errors = &report.tool_errors;
    assert!(
        errors.len() == 1 && errors[0].contains("the slice does not run pricing"),
        "{errors:?}"
    );
}

#[tokio::test]
async fn a_recording_ends_when_it_is_taken() {
    let (port, _) = service("{}").await;
    let live = Service {
        port,
        given: false,
        in_slice: true,
    };
    let (gate, _) = gate(World::default(), Mode::Record, None, live).await;
    let url = gate.url(CART, PRICING).unwrap();
    call(&url, "GET", "/quote", "", "").await;
    let recorded = gate.take_recorded().unwrap();
    let urls: Vec<_> = recorded.entries.iter().map(|e| &*e.request.url).collect();
    assert_eq!(urls, ["http://pricing/quote"]);
    assert!(recorded.incomplete.is_empty());
    call(&url, "GET", "/goodbye", "", "").await;
    assert!(gate.stop().await.recorded.is_empty());
}

#[tokio::test]
async fn an_open_world_is_never_taped() {
    for in_slice in [true, false] {
        let (port, _) = service("{}").await;
        let world = World {
            network: Some(NetworkMode::Open),
            ..Default::default()
        };
        let (gate, _) = gate(
            world,
            Mode::Record,
            None,
            Service {
                port,
                given: false,
                in_slice,
            },
        )
        .await;
        let answer = call(&gate.url(CART, PRICING).unwrap(), "GET", "/quote", "", "").await;
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        assert!(gate.stop().await.recorded.is_empty());
    }
}

#[tokio::test]
async fn stopping_ends_the_calls_under_way_and_tells_their_last_step_first() {
    // A service that accepts and never answers.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let live = Service {
        port: listener.local_addr().unwrap().port(),
        given: false,
        in_slice: true,
    };
    let (gate, steps) = gate(World::default(), Mode::Record, None, live).await;
    let url = gate.url(CART, PRICING).unwrap();
    let calling = tokio::spawn(async move { call(&url, "GET", "/quote", "", "").await });
    let _held = listener.accept().await.unwrap();
    let report = gate.stop().await;
    assert_eq!(steps.lock().unwrap().len(), 2);
    assert_eq!(
        report.incomplete,
        [("GET".to_owned(), "http://pricing/quote".to_owned())]
    );
    assert!(report.recorded.is_empty());
    assert_eq!(calling.await.unwrap(), "");
}

#[tokio::test]
async fn an_answer_the_world_cannot_give_is_spuls_failure() {
    let missing = World {
        fixtures: Some(BTreeMap::from([(
            "gone".into(),
            Fixture {
                matches: RequestMatch {
                    method: None,
                    url: "http://pricing/file".into(),
                },
                response: FixtureResponse {
                    file: Some("no-such-file.json".into()),
                    ..Default::default()
                },
            },
        )])),
        ..Default::default()
    };
    let mut corrupt = entry("GET", "http://pricing/quote", "not base64!");
    corrupt.response.encoding = Some(BodyEncoding::Base64);
    let tape = Tape {
        version: 1,
        test: "t".into(),
        recorded_at: "2026-12-21T10:00:00Z".into(),
        entries: vec![corrupt],
    };
    let away = Service {
        port: 1,
        given: false,
        in_slice: false,
    };
    let (gate, _) = gate(missing, Mode::Replay, Some(tape), away).await;
    let url = gate.url(CART, PRICING).unwrap();
    assert_eq!(call(&url, "GET", "/file", "", "").await, "");
    assert_eq!(call(&url, "GET", "/quote", "", "").await, "");
    let report = gate.stop().await;
    assert_eq!(report.tool_errors.len(), 2, "{report:?}");
    assert!(report.refused.is_empty());
}

/// Hears what each service did only once the gate says to wait for it.
#[derive(Default)]
struct Waits(Mutex<Vec<String>>);

#[async_trait::async_trait]
impl spul_world::services::Observer for Waits {
    fn step(&self, step: Step) {
        self.0.lock().unwrap().push(format!("{:?}", step.phase));
    }
    async fn calling(&self, service: &str) {
        tokio::task::yield_now().await;
        self.0.lock().unwrap().push(format!("{service} calls"));
    }
    async fn answering(&self, service: &str, open: usize) {
        tokio::task::yield_now().await;
        let told = format!("{service} answers {open}");
        self.0.lock().unwrap().push(told);
    }
    async fn lost(&self, service: &str) {
        tokio::task::yield_now().await;
        self.0.lock().unwrap().push(format!("{service} is lost"));
    }
}

#[tokio::test]
async fn the_observer_can_hear_what_a_service_did_before_each_step() {
    let (port, _) = service("{}").await;
    let live = Service {
        port,
        given: false,
        in_slice: true,
    };
    let waits = Arc::new(Waits::default());
    let options = options(World::default(), Mode::Replay, None, live);
    let gate = ServiceGate::start(options, waits.clone()).await.unwrap();
    call(&gate.url(CART, PRICING).unwrap(), "GET", "/quote", "", "").await;
    assert_eq!(
        *waits.0.lock().unwrap(),
        ["cart calls", "Request", "pricing answers 1", "Response"]
    );
}

#[tokio::test]
async fn the_observer_hears_of_a_service_that_took_a_call_and_hung_up() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let live = Service {
        port: listener.local_addr().unwrap().port(),
        given: false,
        in_slice: true,
    };
    let waits = Arc::new(Waits::default());
    let options = options(World::default(), Mode::Replay, None, live);
    let gate = ServiceGate::start(options, waits.clone()).await.unwrap();
    let url = gate.url(CART, PRICING).unwrap();
    // It takes one call and is gone. Then nothing takes any.
    let dies = async { drop(listener.accept().await.unwrap()) };
    tokio::join!(call(&url, "GET", "/quote", "", ""), dies);
    drop(listener);
    call(&url, "GET", "/quote", "", "").await;
    let mut lost = ["cart calls", "Request", "pricing answers 1", "Error"].to_vec();
    let refused = lost.clone();
    lost.insert(3, "pricing is lost");
    assert_eq!(*waits.0.lock().unwrap(), [lost, refused].concat());
}

fn with_faults(faults: serde_json::Value) -> World {
    serde_json::from_value(json!({"seed": 7, "faults": faults})).unwrap()
}

/// A gate over a live pricing on a virtual clock at 1000 ms.
async fn faulty(faults: serde_json::Value) -> (Arc<ServiceGate>, Steps, Arc<Mutex<Vec<String>>>) {
    let (port, got) = service("{}").await;
    let live = Service {
        port,
        given: false,
        in_slice: true,
    };
    let steps: Steps = Arc::default();
    let sink = steps.clone();
    let options = Options {
        now_ms: Some(1000.0),
        real_time: Default::default(),
        outside: None,
        addresses: Addresses::default(),
        ..options(with_faults(faults), Mode::Replay, None, live)
    };
    let gate = ServiceGate::start(
        options,
        Arc::new(move |step: Step| sink.lock().unwrap().push(step)),
    )
    .await
    .unwrap();
    gate.begin_faults();
    (Arc::new(gate), steps, got)
}

/// Starts a call in the background and waits until its answer is held.
async fn held(gate: &Arc<ServiceGate>, path: &'static str) -> tokio::task::JoinHandle<String> {
    let url = gate.url(CART, PRICING).unwrap();
    let mut changes = gate.changes();
    let task = tokio::spawn(async move { call(&url, "GET", path, "", "").await });
    let holds = |gate: &ServiceGate| {
        let wanted = format!("http://pricing{path}");
        let open = gate.open_calls();
        open.iter().any(|c| c.url == wanted && c.held.is_some())
    };
    while !holds(gate) {
        changes.changed().await.unwrap();
    }
    task
}

#[tokio::test]
async fn a_partition_and_a_drop_end_a_call_before_it_reaches_its_service() {
    let (gate, steps, got) = faulty(json!([
        {"kind": "drop", "times": 1, "match": {"url": "http://pricing/quote"}}
    ]))
    .await;
    let url = gate.url(CART, PRICING).unwrap();
    assert_eq!(call(&url, "GET", "/quote", "", "").await, "");
    assert!(got.lock().unwrap().is_empty());
    assert!(!call(&url, "GET", "/quote", "", "").await.is_empty());
    let steps = steps.lock().unwrap().clone();
    let phases: Vec<_> = steps.iter().map(|s| (s.phase, s.faults.len())).collect();
    assert_eq!(
        phases,
        [
            (NetworkPhase::Request, 1),
            (NetworkPhase::Error, 1),
            (NetworkPhase::Request, 0),
            (NetworkPhase::Response, 0)
        ]
    );
    assert_eq!(steps[1].error.as_deref(), Some("connection reset"));

    let split = json!([{"kind": "partition", "between": [PRICING, CART]}]);
    let (gate, steps, got) = faulty(split).await;
    let url = gate.url(CART, PRICING).unwrap();
    assert_eq!(call(&url, "GET", "/quote", "", "").await, "");
    assert!(got.lock().unwrap().is_empty());
    let error = steps.lock().unwrap()[1].error.clone();
    assert_eq!(error.as_deref(), Some("unreachable"));
    // A request a test sends in is no call between the two.
    let out = Outgoing {
        service: PRICING.into(),
        method: "GET".into(),
        path: "/quote".into(),
        headers: Vec::new(),
        body: Vec::new(),
        trace: trace_context(0, "a1"),
    };
    assert_eq!(gate.send(out).await.unwrap().status, 200);
}

#[tokio::test]
async fn a_fault_s_answer_is_held_back_and_uses_up_no_tape_entry() {
    let answer = json!({"kind": "answer", "match": {"url": "*"}, "status": 503,
                        "headers": {"retry-after": "5"}, "body": "full", "times": 1});
    let late = json!({"kind": "latency", "ms": 250, "match": {"url": "*"}});
    let (gate, steps, got) = faulty(json!([answer, late])).await;
    let task = held(&gate, "/quote").await;
    assert!(got.lock().unwrap().is_empty(), "its service never had it");
    gate.set_now(1250.0);
    assert!(gate.release_due(1250.0));
    let said = task.await.unwrap();
    assert!(said.starts_with("HTTP/1.1 503"), "{said}");
    assert!(
        said.contains("retry-after: 5") && said.ends_with("full"),
        "{said}"
    );
    let step = steps.lock().unwrap()[1].clone();
    assert_eq!((step.status, step.faults.len()), (Some(503), 2));
    assert!(step.answered_by.is_none());

    // One that the browser asks, which nothing answers but the fault.
    let on_page = json!({"kind": "answer", "status": 200, "json": {"a": 1},
                         "match": {"url": "https://else.test/*", "from": "browser"}});
    let (gate, _, _) = faulty(json!([on_page])).await;
    let met = gate.page_meets("GET", "https://else.test/a", false);
    let given = gate.fault_answer("GET", &met).unwrap().unwrap();
    assert_eq!(given.headers["content-type"], "application/json");
    assert_eq!(&given.body[..], b"{\"a\":1}");
    let head = gate.fault_answer("HEAD", &met).unwrap().unwrap();
    assert!(head.body.is_empty());
    let other = gate.page_meets("GET", "http://pricing/a", false);
    assert!(other.refs.is_empty());
}

#[tokio::test]
async fn a_page_s_request_meets_a_fault_by_either_name_of_its_service() {
    let split = json!({"kind": "partition", "between": ["browser", PRICING]});
    let (parted, _, _) = faulty(json!([split])).await;
    let ended = |url: &str, file| parted.page_meets("GET", url, file).ending.is_some();
    assert!(ended("http://pricing/a", false));
    assert!(!ended("http://pricing/a.js", true), "a file of a built app");

    let (port, _) = service("{}").await;
    let live = Service {
        port,
        given: false,
        in_slice: true,
    };
    for url in [
        format!("http://127.0.0.1:{port}/a"),
        "http://pricing/a".into(),
    ] {
        let drop = json!([{"kind": "drop", "times": 1, "match": {"url": url}}]);
        let (gate, _) = gate(with_faults(drop), Mode::Replay, None, live).await;
        gate.begin_faults();
        let asked = format!("http://127.0.0.1:{port}/a");
        assert!(gate.page_meets("GET", &asked, false).ending.is_some());
        assert!(gate.page_meets("GET", &asked, false).ending.is_none());
    }
}

#[tokio::test]
async fn a_late_answer_waits_for_the_virtual_clock() {
    let slow = json!([{"kind": "latency", "ms": 250, "match": {"url": "*"}}]);
    let (gate, steps, got) = faulty(slow).await;
    let task = held(&gate, "/quote").await;
    assert_eq!(got.lock().unwrap().len(), 1, "the service answered");
    assert_eq!(
        steps.lock().unwrap().len(),
        1,
        "but its caller has not heard"
    );
    assert_eq!(gate.next_due(), Some(1250.0));
    assert!(!gate.release_due(1249.0));
    gate.set_now(1250.0);
    assert!(gate.release_due(1250.0));
    assert!(task.await.unwrap().ends_with("{}"));
    assert_eq!(gate.next_due(), None);
}

#[tokio::test]
async fn reordered_answers_go_out_one_by_one_in_an_order_the_seed_draws() {
    // More of them than the window: which go out first is drawn too.
    let mut orders = Vec::new();
    for paths in [["/a", "/b", "/c"], ["/c", "/a", "/b"], ["/b", "/c", "/a"]] {
        let mix = json!([{"kind": "reorder", "window": 2, "match": {"url": "*"}}]);
        let (gate, steps, _) = faulty(mix).await;
        let mut tasks = Vec::new();
        for path in paths {
            tasks.push(held(&gate, path).await);
        }
        let mut changes = gate.changes();
        for left in (0..3).rev() {
            assert!(gate.release_reordered());
            while gate.open_calls().len() > left {
                changes.changed().await.unwrap();
            }
        }
        assert!(!gate.release_reordered());
        for task in tasks {
            assert!(!task.await.unwrap().is_empty());
        }
        let steps = steps.lock().unwrap();
        let answered = steps.iter().filter(|s| s.phase == NetworkPhase::Response);
        orders.push(answered.map(|s| s.url.clone()).collect::<Vec<_>>());
    }
    assert_eq!(orders[0], orders[1]);
    assert_eq!(orders[0], orders[2]);
}

#[tokio::test]
async fn a_reorder_with_its_window_full_goes_before_one_that_is_short() {
    let on = |url: &str| json!({"kind": "reorder", "window": 2, "match": {"url": url}});
    let (gate, steps, _) = faulty(json!([on("*/a*"), on("*/b*")])).await;
    let mut tasks = Vec::new();
    for path in ["/a1", "/b1", "/b2"] {
        tasks.push(held(&gate, path).await);
    }
    let mut changes = gate.changes();
    for (left, short) in [(2, false), (1, false), (0, true)] {
        assert_eq!(gate.reorder_short(), short, "{left} left after it");
        assert!(gate.release_reordered());
        while gate.open_calls().len() > left {
            changes.changed().await.unwrap();
        }
    }
    assert!(!gate.reorder_short());
    for task in tasks {
        assert!(!task.await.unwrap().is_empty());
    }
    let steps = steps.lock().unwrap();
    let last = steps.last().unwrap();
    assert!(last.url.ends_with("/a1"), "{}", last.url);
}

#[tokio::test]
async fn a_faulted_call_is_never_taped() {
    let (port, _) = service("{}").await;
    let live = Service {
        port,
        given: false,
        in_slice: true,
    };
    let once = json!([{"kind": "latency", "ms": 1, "match": {"url": "*/slow"}}]);
    let (gate, _) = gate(with_faults(once), Mode::Record, None, live).await;
    gate.begin_faults();
    let url = gate.url(CART, PRICING).unwrap();
    // On real time it is only late.
    assert!(!call(&url, "GET", "/slow", "", "").await.is_empty());
    assert!(!call(&url, "GET", "/quote", "", "").await.is_empty());
    let report = gate.stop().await;
    let taped: Vec<_> = report.recorded.iter().map(|e| &*e.request.url).collect();
    assert_eq!(taped, ["http://pricing/quote"]);
    assert!(report.incomplete.is_empty() && report.tool_errors.is_empty());
}

#[tokio::test]
async fn faults_begin_when_told_so_that_services_can_start() {
    let (port, _) = service("{}").await;
    let live = Service {
        port,
        given: false,
        in_slice: true,
    };
    let first = json!([{"kind": "drop", "times": 1, "match": {"url": "*"}}]);
    let (gate, _) = gate(with_faults(first), Mode::Replay, None, live).await;
    let url = gate.url(CART, PRICING).unwrap();
    assert!(!call(&url, "GET", "/healthz", "", "").await.is_empty());
    gate.begin_faults();
    assert_eq!(call(&url, "GET", "/quote", "", "").await, "");
}

#[tokio::test]
async fn a_fault_that_names_no_declared_service_is_a_tool_error() {
    let away = Service {
        port: 1,
        given: false,
        in_slice: false,
    };
    for fault in [
        json!({"kind": "partition", "between": [CART, "pricng"]}),
        json!({"kind": "drop", "match": {"url": "*", "from": "pricng"}}),
    ] {
        let options = options(with_faults(json!([fault])), Mode::Replay, None, away);
        let started = ServiceGate::start(options, Arc::new(|_: Step| {})).await;
        let error = started.err().unwrap().to_string();
        assert!(error.contains("pricng"), "{error}");
    }
}

#[tokio::test]
async fn answers_due_together_go_by_what_was_asked_and_a_caller_that_leaves_is_forgotten() {
    let slow = json!([{"kind": "latency", "ms": 10, "match": {"url": "*"}}]);
    let (gate, steps, _) = faulty(slow).await;
    let (b, a) = (held(&gate, "/b").await, held(&gate, "/a").await);
    let gone = held(&gate, "/c").await;
    let mut changes = gate.changes();
    gone.abort();
    while gate.held() == 3 {
        changes.changed().await.unwrap();
    }
    gate.set_now(1010.0);
    for left in [1, 0] {
        assert!(gate.release_due(1010.0));
        while gate.open_calls().len() > left {
            changes.changed().await.unwrap();
        }
    }
    assert!(!a.await.unwrap().is_empty() && !b.await.unwrap().is_empty());
    let steps = steps.lock().unwrap();
    let ends = steps.iter().filter(|s| s.phase != NetworkPhase::Request);
    let ends: Vec<_> = ends.map(|s| (s.phase, &s.url[14..])).collect();
    assert_eq!(
        ends,
        [
            (NetworkPhase::Error, "/c"),
            (NetworkPhase::Response, "/a"),
            (NetworkPhase::Response, "/b")
        ]
    );
}
