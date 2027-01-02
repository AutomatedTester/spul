//! What services ask of other hosts (`spec/services.md`, "Requests to the
//! outside"): through the proxy the gate runs for each, from clients that
//! speak to it as HTTP libraries do, and on to stand-ins for the real hosts.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use hyper_util::client::proxy::matcher::Matcher;
use rustls::{
    pki_types::{CertificateDer, ServerName, UnixTime},
    time_provider::TimeProvider,
    ClientConfig, RootCertStore,
};
use spul_protocol::{
    timeline::AnsweredBy,
    world::{Fixture, FixtureResponse, NetworkMode, RequestMatch, Tape, World},
};
use spul_world::{
    addresses::Addresses,
    authority::Authority,
    gate::Mode,
    internet::Internet,
    services::{connection_url, Options, Outside, Service, ServiceGate, Step},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_rustls::TlsConnector;

const SHOP: &str = "shop";
const MAIL: &str = "https://api.mail.test/email";

type Steps = Arc<Mutex<Vec<Step>>>;

struct Setup {
    gate: ServiceGate,
    steps: Steps,
    authority: Arc<Authority>,
}

/// A gate for one service, whose way to real hosts is the proxy `through`,
/// on a machine that trusts nobody.
async fn setup(world: World, mode: Mode, tape: Option<Tape>, through: &str) -> Setup {
    let nobody = Authority::new().unwrap();
    trusts(world, mode, tape, through, &nobody).await
}

/// The same on one that trusts `trusted`.
async fn trusts(
    world: World,
    mode: Mode,
    tape: Option<Tape>,
    through: &str,
    trusted: &Authority,
) -> Setup {
    let authority = Arc::new(Authority::new().unwrap());
    let proxies = Matcher::builder().all(through).build();
    let internet = Internet::new(proxies, [trusted.certificate()]);
    let steps = Steps::default();
    let sink = steps.clone();
    let service = |port| Service {
        port,
        given: false,
        in_slice: port == 1,
    };
    let options = Options {
        world,
        mode,
        tape,
        tape_path: Some("shop/tapes/t.json".into()),
        root: std::env::temp_dir(),
        services: BTreeMap::from([(SHOP.into(), service(1)), ("pricing".into(), service(2))]),
        code: None,
        now_ms: None,
        real_time: Default::default(),
        outside: Some(Arc::new(Outside::with(authority.clone(), internet))),
        addresses: Addresses::default(),
    };
    let sink = Arc::new(move |step: Step| sink.lock().unwrap().push(step));
    let gate = ServiceGate::start(options, sink).await.unwrap();
    Setup {
        gate,
        steps,
        authority,
    }
}

async fn replay(world: World) -> Setup {
    setup(world, Mode::Replay, None, "http://127.0.0.1:9").await
}

fn mail_fixture() -> World {
    mail_at(MAIL)
}

fn mail_at(url: &str) -> World {
    let fixture = Fixture {
        matches: RequestMatch {
            method: Some("POST".into()),
            url: url.into(),
        },
        response: FixtureResponse {
            body: Some("sent".into()),
            ..Default::default()
        },
    };
    World {
        fixtures: Some(BTreeMap::from([("mail".into(), fixture)])),
        ..Default::default()
    }
}

impl Setup {
    fn vars(&self) -> BTreeMap<String, String> {
        self.gate.outside(SHOP).unwrap().unwrap()
    }

    async fn proxy(&self) -> TcpStream {
        let vars = self.vars();
        let address = vars["HTTPS_PROXY"].strip_prefix("http://").unwrap();
        TcpStream::connect(address).await.unwrap()
    }

    /// Asks for a tunnel, which the proxy always gives.
    async fn tunnel(&self, to: &str) -> TcpStream {
        let mut stream = self.proxy().await;
        let (status, _) = connect(&mut stream, to).await;
        assert!(status.starts_with("HTTP/1.1 200"), "{status}");
        stream
    }

    /// A tunnel with TLS in it, as a client that trusts `trusted` has.
    async fn secured(
        &self,
        to: &str,
        name: &str,
        trusted: &CertificateDer<'static>,
        protocol: &[u8],
    ) -> std::io::Result<impl AsyncRead + AsyncWrite + Unpin> {
        secure(self.tunnel(to).await, name, trusted, protocol).await
    }

    async fn https(&self, request: &str) -> String {
        let its = self.authority.certificate();
        let stream = self
            .secured("api.mail.test:443", "api.mail.test", its, b"http/1.1")
            .await;
        ask(stream.unwrap(), request).await
    }

    fn told(&self) -> Vec<String> {
        let steps = self.steps.lock().unwrap();
        let told = steps.iter().map(|s| {
            assert_eq!(s.origin.process, "service:shop");
            format!("{:?} {} {}", s.phase, s.method, s.url)
        });
        told.collect()
    }

    /// Waits until nothing is under way.
    async fn at_rest(&self) {
        let mut changes = self.gate.changes();
        let rest = async {
            while !self.gate.open_calls().is_empty() {
                changes.changed().await.unwrap();
            }
        };
        let rest = tokio::time::timeout(Duration::from_secs(10), rest).await;
        rest.unwrap_or_else(|_| panic!("still open: {:?}", self.gate.open_calls()));
    }
}

/// The time a virtual clock shows.
#[derive(Debug)]
struct Shows(u64);

impl TimeProvider for Shows {
    fn current_time(&self) -> Option<UnixTime> {
        Some(UnixTime::since_unix_epoch(Duration::from_secs(self.0)))
    }
}

fn trusting(
    certificate: &CertificateDer<'static>,
    at: Option<u64>,
    protocol: &[u8],
) -> Arc<ClientConfig> {
    let mut roots = RootCertStore::empty();
    roots.add(certificate.clone()).unwrap();
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = match at {
        Some(at) => ClientConfig::builder_with_details(provider, Arc::new(Shows(at))),
        None => ClientConfig::builder_with_provider(provider),
    };
    let config = config.with_safe_default_protocol_versions().unwrap();
    let mut config = config.with_root_certificates(roots).with_no_client_auth();
    config.alpn_protocols = vec![protocol.to_vec()];
    Arc::new(config)
}

async fn connect(stream: &mut TcpStream, to: &str) -> (String, String) {
    let request = format!("CONNECT {to} HTTP/1.1\r\nhost: {to}\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(stream.read_u8().await.unwrap());
    }
    let head = String::from_utf8(head).unwrap();
    let (status, headers) = head.split_once("\r\n").unwrap();
    (status.to_owned(), headers.to_owned())
}

async fn secure(
    tunnel: TcpStream,
    name: &str,
    trusted: &CertificateDer<'static>,
    protocol: &[u8],
) -> std::io::Result<impl AsyncRead + AsyncWrite + Unpin> {
    let config = trusting(trusted, None, protocol);
    let name = ServerName::try_from(name.to_owned()).unwrap();
    TlsConnector::from(config).connect(name, tunnel).await
}

/// The whole answer, or nothing when the connection closed without one.
async fn ask(mut stream: impl AsyncRead + AsyncWrite + Unpin, request: &str) -> String {
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer).await;
    String::from_utf8(answer).unwrap()
}

fn post(headers: &str) -> String {
    format!("POST /email HTTP/1.1\r\nhost: api.mail.test\r\n{headers}content-length: 2\r\n\r\n{{}}")
}

/// Stands in for the machine's own proxy and for every host behind it. It
/// answers each request with `answer`, and keeps what it heard.
async fn internet(authority: Option<Arc<Authority>>, answer: &'static str) -> (String, Heard) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://me:secret@{}", listener.local_addr().unwrap());
    let heard = Heard::default();
    let all = heard.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let (all, authority) = (all.clone(), authority.clone());
            tokio::spawn(async move {
                let head = head(&mut stream).await;
                let tunnel = head.starts_with("CONNECT");
                all.lock().unwrap().push(head);
                let answer = format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{answer}",
                    answer.len()
                );
                if !tunnel {
                    let _ = stream.write_all(answer.as_bytes()).await;
                    return;
                }
                let open = b"HTTP/1.1 200 OK\r\n\r\n";
                stream.write_all(open).await.unwrap();
                let Some(authority) = authority else {
                    let _ = stream.write_all(b"220 ready\r\n").await;
                    return;
                };
                let as_host = authority.answers_as("api.mail.test").unwrap();
                let secured = tokio_rustls::TlsAcceptor::from(as_host);
                if let Ok(mut stream) = secured.accept(stream).await {
                    let head = self::head(&mut stream).await;
                    all.lock().unwrap().push(head);
                    let _ = stream.write_all(answer.as_bytes()).await;
                    let _ = stream.shutdown().await;
                }
            });
        }
    });
    (url, heard)
}

type Heard = Arc<Mutex<Vec<String>>>;

async fn head(stream: &mut (impl AsyncRead + Unpin)) -> String {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        match stream.read_u8().await {
            Ok(byte) => head.push(byte),
            Err(_) => break,
        }
    }
    String::from_utf8(head).unwrap()
}

#[tokio::test]
async fn a_service_is_told_of_its_proxy_and_of_what_to_trust() {
    let its = replay(World::default()).await;
    let vars = its.vars();
    assert!(vars["HTTP_PROXY"].starts_with("http://127.0.0.1:"));
    for name in ["HTTPS_PROXY", "http_proxy", "https_proxy"] {
        assert_eq!(vars[name], vars["HTTP_PROXY"], "{name}");
    }
    assert_eq!(vars["NO_PROXY"], "localhost,127.0.0.1,::1,[::1]");
    assert_eq!(vars["no_proxy"], vars["NO_PROXY"]);
    assert_eq!(vars["NODE_USE_ENV_PROXY"], "1");
    let file = its.authority.file().unwrap();
    for name in [
        "NODE_EXTRA_CA_CERTS",
        "SSL_CERT_FILE",
        "REQUESTS_CA_BUNDLE",
        "CURL_CA_BUNDLE",
    ] {
        assert_eq!(vars[name], file.to_string_lossy(), "{name}");
    }
    assert!(!vars.contains_key("SPUL_OUTSIDE"));
    // Only what the slice runs asks anything.
    assert_eq!(its.gate.outside("pricing").unwrap(), None);
}

#[tokio::test]
async fn a_fixture_answers_an_https_host_by_its_own_url() {
    let its = replay(mail_fixture()).await;
    let trace = format!(
        "traceparent: 00-{}-{}-01\r\n",
        "ab".repeat(16),
        "cd".repeat(8)
    );
    let answer = its.https(&post(&trace)).await;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(answer.ends_with("sent"), "{answer}");
    assert_eq!(
        its.told(),
        [
            format!("Request POST {MAIL}"),
            format!("Response POST {MAIL}")
        ]
    );
    let steps = its.steps.lock().unwrap().clone();
    let name = "mail".to_owned();
    assert_eq!(steps[1].answered_by, Some(AnsweredBy::Fixture { name }));
    assert_eq!(steps[0].origin.trace_id, Some("ab".repeat(16)));
    assert_eq!(steps[0].body.as_deref(), Some(&b"{}"[..]));
    its.at_rest().await;
}

#[tokio::test]
async fn an_http_host_is_answered_in_a_tunnel_and_by_whole_url() {
    let url = "http://api.mail.test:8025/email";
    let mut world = mail_fixture();
    let fixture = world.fixtures.as_mut().unwrap().get_mut("mail").unwrap();
    fixture.matches.url = url.into();
    let its = replay(world).await;
    let tunnel = its.tunnel("api.mail.test:8025").await;
    let answer = ask(tunnel, &post("")).await;
    assert!(answer.ends_with("sent"), "{answer}");
    let whole = post("").replace("/email", url);
    let answer = ask(its.proxy().await, &whole).await;
    assert!(answer.ends_with("sent"), "{answer}");
    let told = [
        format!("Request POST {url}"),
        format!("Response POST {url}"),
    ];
    assert_eq!(its.told(), [told.clone(), told].concat());
}

#[tokio::test]
async fn a_client_can_say_that_it_leaves_once_it_is_answered() {
    let mut world = mail_fixture();
    let fixture = world.fixtures.as_mut().unwrap().get_mut("mail").unwrap();
    fixture.matches.url = "http://api.mail.test:8025/email".into();
    let its = replay(world).await;
    let mut tunnel = its.tunnel("api.mail.test:8025").await;
    let answer = ask(&mut tunnel, &post("")).await;
    assert!(answer.ends_with("sent"), "{answer}");
    // As TLS does. A proxy that has gone by then has the connection reset,
    // and on Windows what its client has yet to read is lost with it.
    for _ in 0..2 {
        tunnel.write_all(b"bye").await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(tunnel.read(&mut [0]).await.unwrap(), 0);
}

#[tokio::test]
async fn what_nothing_answers_is_refused_once_it_is_read() {
    let its = replay(World::default()).await;
    assert_eq!(its.https(&post("")).await, "");
    assert_eq!(
        its.told(),
        [
            format!("Request POST {MAIL}"),
            format!("Refused POST {MAIL}")
        ]
    );
    assert_eq!(its.gate.refused(), [format!("POST {MAIL}")]);
    its.at_rest().await;
}

#[tokio::test]
async fn a_tunnel_is_work_until_its_first_request_is_answered() {
    let its = replay(mail_fixture()).await;
    let mut tunnel = its.tunnel("api.mail.test:80").await;
    let open = its.gate.open_calls();
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!((&*open[0].from, &*open[0].method), (SHOP, "CONNECT"));
    // Half a request is a call, and no longer a tunnel.
    let request = post("");
    let (first, rest) = request.split_at(request.len() - 1);
    let mut changes = its.gate.changes();
    tunnel.write_all(first.as_bytes()).await.unwrap();
    while its.gate.open_calls().iter().any(|c| c.method == "CONNECT") {
        changes.changed().await.unwrap();
    }
    assert_eq!(its.gate.open_calls().len(), 1);
    ask(tunnel, rest).await;
    its.at_rest().await;

    // One that is closed unused asked nothing.
    let unused = its.tunnel("api.mail.test:443").await;
    drop(unused);
    its.at_rest().await;
    assert_eq!(its.gate.refused(), ["POST http://api.mail.test/email"]);
}

#[tokio::test]
async fn a_tape_answers_and_is_recorded_from_the_real_host() {
    let theirs = Arc::new(Authority::new().unwrap());
    let (through, heard) = internet(Some(theirs.clone()), "real").await;
    let its = trusts(World::default(), Mode::Record, None, &through, &theirs).await;
    let answer = its.https(&post("authorization: key\r\n")).await;
    assert!(answer.ends_with("real"), "{answer}");
    let recorded = its.gate.take_recorded().unwrap();
    assert_eq!(recorded.incomplete, []);
    let entry = &recorded.entries[0];
    assert_eq!(
        (&*entry.request.method, &*entry.request.url),
        ("POST", MAIL)
    );
    assert_eq!(entry.request.headers, None, "a key is not for a tape");
    assert_eq!(entry.response.body.as_deref(), Some("real"));
    assert_eq!(entry.provenance, None);
    let heard = heard.lock().unwrap().clone();
    // Through the machine's proxy, which hears its own password, and the
    // host its own header.
    assert!(heard[0].starts_with("CONNECT api.mail.test:443 HTTP/1.1"));
    assert!(heard[0].contains("proxy-authorization: Basic bWU6c2VjcmV0"));
    assert!(heard[1].starts_with("POST /email HTTP/1.1"), "{}", heard[1]);
    assert!(heard[1].contains("host: api.mail.test\r\n"), "{}", heard[1]);
    assert!(heard[1].contains("authorization: key"), "{}", heard[1]);
    assert!(!heard[1].contains("proxy-"), "{}", heard[1]);

    // A real host whose certificate the machine does not trust.
    let its = setup(World::default(), Mode::Record, None, &through).await;
    assert_eq!(its.https(&post("")).await, "");
    assert_eq!(its.told()[1], format!("Error POST {MAIL}"));
    let why = its.steps.lock().unwrap()[1].error.clone().unwrap();
    assert!(why.contains("certificate"), "{why}");
    assert_eq!(its.gate.take_recorded().unwrap().entries, []);

    let tape = Tape {
        version: 1,
        test: "t".into(),
        recorded_at: "2026-12-20T15:00:00Z".into(),
        entries: recorded.entries,
    };
    let its = setup(
        World::default(),
        Mode::Replay,
        Some(tape),
        "http://127.0.0.1:9",
    )
    .await;
    let answer = its.https(&post("")).await;
    assert!(answer.ends_with("real"), "{answer}");
    // Each entry answers once.
    assert_eq!(its.https(&post("")).await, "");
}

#[tokio::test]
async fn a_host_that_passes_through_is_asked_through_the_machines_proxy() {
    let (through, heard) = internet(None, "real").await;
    let world = World {
        pass_through: Some(vec!["cdn.test".into()]),
        ..Default::default()
    };
    let its = setup(world, Mode::Replay, None, &through).await;
    let request = "GET http://cdn.test/a?b=c HTTP/1.1\r\nhost: cdn.test\r\n\r\n";
    let answer = ask(its.proxy().await, request).await;
    assert!(answer.ends_with("real"), "{answer}");
    let heard = heard.lock().unwrap()[0].clone();
    assert!(
        heard.starts_with("GET http://cdn.test/a?b=c HTTP/1.1"),
        "{heard}"
    );
    assert!(heard.contains("proxy-authorization: Basic"), "{heard}");
    let host = "cdn.test".to_owned();
    let by = its.steps.lock().unwrap()[1].answered_by.clone();
    assert_eq!(by, Some(AnsweredBy::PassThrough { host }));
}

#[tokio::test]
async fn a_tunnel_with_nothing_to_read_in_it_is_refused() {
    let refused = "CONNECT tcp://api.mail.test:443";
    let unknown = Authority::new().unwrap();
    let its = replay(mail_fixture()).await;
    let ours = its.authority.certificate().clone();
    // A client with its own list of whom to trust, and one that speaks only
    // HTTP/2.
    for (trusted, protocol) in [
        (unknown.certificate(), &b"http/1.1"[..]),
        (&ours, &b"h2"[..]),
    ] {
        let before = its.gate.refused().len();
        let to = "api.mail.test:443";
        let secured = its.secured(to, "api.mail.test", trusted, protocol).await;
        drop(secured.err().expect("no connection"));
        its.at_rest().await;
        assert_eq!(its.gate.refused()[before..], [refused]);
    }
    // One that looks at the certificate only once TLS is done, as Node.js
    // does, and leaves without a word.
    let before = its.gate.refused().len();
    let to = "api.mail.test:443";
    let secured = its.secured(to, "api.mail.test", &ours, b"http/1.1").await;
    drop(secured.unwrap());
    its.at_rest().await;
    assert_eq!(its.gate.refused()[before..], [refused]);
    // Neither HTTP nor TLS.
    let tunnel = its.tunnel("api.mail.test:5000").await;
    ask(tunnel, "PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n").await;
    its.at_rest().await;
    let last = its.gate.refused().pop().unwrap();
    assert_eq!(last, "CONNECT tcp://api.mail.test:5000");
    assert_eq!(
        connection_url("SMTP.mail.test", 587),
        "tcp://smtp.mail.test:587"
    );
    assert_eq!(connection_url("2001:db8::7", 25), "tcp://[2001:db8::7]:25");
    assert_eq!(its.told().last().unwrap(), &format!("Refused {last}"));
}

#[tokio::test]
async fn a_client_that_waits_for_its_host_to_speak_is_refused() {
    let its = replay(mail_fixture()).await;
    let mut plain = its.tunnel("smtp.mail.test:587").await;
    let ours = its.authority.certificate();
    let secured = its.secured("smtp.mail.test:2465", "smtp.mail.test", ours, b"http/1.1");
    let mut secured = secured.await.unwrap();
    let (mut one, mut other) = (Vec::new(), Vec::new());
    let _ = tokio::join!(plain.read_to_end(&mut one), secured.read_to_end(&mut other));
    assert_eq!((one, other), (vec![], vec![]));
    its.at_rest().await;
    let mut refused = its.gate.refused();
    refused.sort();
    assert_eq!(
        refused,
        [
            "CONNECT tcp://smtp.mail.test:2465",
            "CONNECT tcp://smtp.mail.test:587"
        ]
    );
}

/// The machine stands still, as a busy host's virtual machines do for
/// seconds: nothing runs, neither here nor at the proxy. It takes the client
/// a moment then to go on.
async fn the_machine_stands_still() {
    std::thread::sleep(Duration::from_secs(6));
    tokio::time::sleep(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn a_client_on_a_machine_that_stood_still_is_still_heard() {
    // At a port that does not say who speaks first.
    let to = "api.mail.test:8443";
    let its = replay(mail_at("https://api.mail.test:8443/email")).await;
    let ours = its.authority.certificate();
    // Before the first word of TLS, and before the request.
    let tunnel = its.tunnel(to).await;
    the_machine_stands_still().await;
    let early = secure(tunnel, "api.mail.test", ours, b"http/1.1").await;
    let answer = ask(early.unwrap(), &post("")).await;
    assert!(answer.ends_with("sent"), "{answer}");
    let late = its.secured(to, "api.mail.test", ours, b"http/1.1").await;
    // The proxy is done with TLS by then, and waits for the request.
    tokio::time::sleep(Duration::from_millis(200)).await;
    the_machine_stands_still().await;
    let answer = ask(late.unwrap(), &post("")).await;
    assert!(answer.ends_with("sent"), "{answer}");
    assert_eq!(its.gate.refused(), Vec::<String>::new());
}

#[tokio::test]
async fn a_client_of_the_web_may_be_slow_to_speak() {
    let its = replay(mail_fixture()).await;
    let to = "api.mail.test:443";
    let ours = its.authority.certificate();
    // One that reads whom it trusts only once it has its tunnel, as urllib3
    // does, and one that is slow to ask.
    let slow = || tokio::time::sleep(Duration::from_secs(6));
    let early = async {
        let tunnel = its.tunnel(to).await;
        slow().await;
        let secured = secure(tunnel, "api.mail.test", ours, b"http/1.1").await;
        ask(secured.unwrap(), &post("")).await
    };
    let late = async {
        let secured = its.secured(to, "api.mail.test", ours, b"http/1.1").await;
        slow().await;
        ask(secured.unwrap(), &post("")).await
    };
    let (early, late) = tokio::join!(early, late);
    assert!(early.ends_with("sent"), "{early}");
    assert!(late.ends_with("sent"), "{late}");
    assert_eq!(its.gate.refused(), Vec::<String>::new());
}

#[tokio::test]
async fn a_host_reached_by_address_goes_by_the_name_its_client_means() {
    let its = replay(mail_fixture()).await;
    let ours = its.authority.certificate();
    let secured = its.secured("203.0.113.7:443", "api.mail.test", ours, b"http/1.1");
    let answer = ask(secured.await.unwrap(), &post("")).await;
    assert!(answer.ends_with("sent"), "{answer}");
}

#[tokio::test]
async fn a_request_of_no_path_has_a_url() {
    let its = replay(World::default()).await;
    its.https("OPTIONS * HTTP/1.1\r\nhost: api.mail.test\r\n\r\n")
        .await;
    assert_eq!(its.gate.refused(), ["OPTIONS https://api.mail.test/*"]);
}

#[tokio::test]
async fn an_open_world_passes_a_whole_url_on_as_it_comes() {
    // The machine's proxy, which gives one event of a stream, and goes on
    // in another protocol where it is asked to.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let through = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let head = head(&mut stream).await;
                let answer = if head.contains("upgrade: websocket") {
                    "HTTP/1.1 101 Switching Protocols\r\nconnection: upgrade\r\n\
                     upgrade: websocket\r\n\r\n"
                } else {
                    "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\ndata: 1\n\n"
                };
                stream.write_all(answer.as_bytes()).await.unwrap();
                // What the client says from there on comes back.
                let (mut read, mut write) = stream.split();
                let _ = tokio::io::copy(&mut read, &mut write).await;
            });
        }
    });
    let world = World {
        network: Some(NetworkMode::Open),
        ..Default::default()
    };
    let its = setup(world, Mode::Replay, None, &through).await;

    let mut events = its.proxy().await;
    let request = "GET http://live.test/events HTTP/1.1\r\nhost: live.test\r\n\r\n";
    events.write_all(request.as_bytes()).await.unwrap();
    head(&mut events).await;
    let mut first = [0; 12];
    events.read_exact(&mut first).await.unwrap();
    // As one chunk of eleven bytes.
    assert!(first.starts_with(b"9\r\ndata: 1"), "{first:?}");
    its.at_rest().await;

    let mut socket = its.proxy().await;
    let request = "GET http://live.test/chat HTTP/1.1\r\nhost: live.test\r\n\
                   connection: upgrade\r\nupgrade: websocket\r\n\r\n";
    socket.write_all(request.as_bytes()).await.unwrap();
    let answer = head(&mut socket).await;
    assert!(answer.starts_with("HTTP/1.1 101"), "{answer}");
    socket.write_all(b"hello").await.unwrap();
    let mut echo = [0; 5];
    socket.read_exact(&mut echo).await.unwrap();
    assert_eq!(&echo, b"hello");
    assert_eq!(
        its.told(),
        [
            "Request GET http://live.test/events",
            "Response GET http://live.test/events",
            "Request GET ws://live.test/chat",
            "Response GET ws://live.test/chat"
        ]
    );
    its.at_rest().await;
}

#[tokio::test]
async fn a_websocket_to_the_outside_is_refused() {
    let world = World {
        pass_through: Some(vec!["api.mail.test".into()]),
        ..Default::default()
    };
    let its = replay(world).await;
    let request = "GET /live HTTP/1.1\r\nhost: api.mail.test\r\nconnection: upgrade\r\n\
                   upgrade: websocket\r\n\r\n";
    assert_eq!(its.https(request).await, "");
    assert_eq!(its.gate.refused(), ["GET wss://api.mail.test/live"]);
}

#[tokio::test]
async fn an_open_world_passes_every_tunnel_on_unread() {
    let (through, heard) = internet(None, "real").await;
    let world = World {
        network: Some(NetworkMode::Open),
        ..Default::default()
    };
    let its = setup(world, Mode::Replay, None, &through).await;
    let vars = its.vars();
    assert_eq!(vars["SPUL_OUTSIDE"], "open");
    // Whom a client trusts is no matter of Spul's then.
    assert!(!vars.contains_key("SSL_CERT_FILE"));
    // A server that speaks first, as one for mail does.
    let mut tunnel = its.tunnel("smtp.mail.test:587").await;
    let mut greeting = [0; 11];
    tunnel.read_exact(&mut greeting).await.unwrap();
    assert_eq!(&greeting, b"220 ready\r\n");
    let request = "GET http://cdn.test/ HTTP/1.1\r\nhost: cdn.test\r\n\r\n";
    let answer = ask(its.proxy().await, request).await;
    assert!(answer.ends_with("real"), "{answer}");
    assert_eq!(heard.lock().unwrap().len(), 2);
    let mail = "CONNECT tcp://smtp.mail.test:587";
    assert_eq!(
        its.told(),
        [
            format!("Request {mail}"),
            format!("Response {mail}"),
            "Request GET http://cdn.test/".into(),
            "Response GET http://cdn.test/".into()
        ]
    );
    // One kept open is no work.
    its.at_rest().await;
    drop(tunnel);
}

#[tokio::test]
async fn this_machine_is_reached_unseen_all_the_same() {
    let (local, _) = internet(None, "here").await;
    let port = local.rsplit_once(':').unwrap().1;
    let its = replay(World::default()).await;
    let request = format!("GET http://localhost:{port}/ HTTP/1.1\r\nhost: localhost\r\n\r\n");
    let answer = ask(its.proxy().await, &request).await;
    assert!(answer.ends_with("here"), "{answer}");
    let tunnel = its.tunnel(&format!("127.0.0.1:{port}")).await;
    let answer = ask(tunnel, "GET / HTTP/1.1\r\nhost: localhost\r\n\r\n").await;
    assert!(answer.ends_with("here"), "{answer}");
    assert_eq!(its.told(), [""; 0]);
}

#[tokio::test]
async fn a_service_named_through_the_proxy_is_a_service() {
    let mut world = mail_fixture();
    let fixture = world.fixtures.as_mut().unwrap().get_mut("mail").unwrap();
    fixture.matches.url = "http://pricing/email".into();
    let its = replay(world).await;
    let whole = post("").replace("/email", "http://pricing/email");
    let answer = ask(its.proxy().await, &whole).await;
    assert!(answer.ends_with("sent"), "{answer}");
}

#[tokio::test]
async fn its_certificates_hold_at_any_time_a_clock_shows() {
    let its = replay(mail_fixture()).await;
    for year in [1971, 2026, 9998] {
        let at = (year - 1970) * 365 * 24 * 3600;
        let config = trusting(its.authority.certificate(), Some(at), b"http/1.1");
        // Reached by address, and by the name the client means.
        let tunnel = its.tunnel("203.0.113.7:443").await;
        let name = ServerName::try_from("api.mail.test").unwrap();
        let connected = TlsConnector::from(config.clone()).connect(name, tunnel);
        connected.await.unwrap_or_else(|e| panic!("{year}: {e}"));
        let tunnel = its.tunnel("[2001:db8::7]:443").await;
        let name = ServerName::try_from("2001:db8::7").unwrap();
        let connected = TlsConnector::from(config).connect(name, tunnel);
        connected.await.unwrap_or_else(|e| panic!("{year}: {e}"));
    }
}
