//! A slice of services behind a real browser: the gate passes the page's
//! requests to the service they name, and gives the page its answers.

mod support;

use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::{json, Value};
use spul_browser::browser::{Browser, BrowserKind};
use spul_protocol::world::World;
use spul_world::{
    addresses::Addresses,
    gate::Mode,
    network::{Interceptor, Options, Verdict},
    services::{self, Observer, Service, ServiceGate, Step},
};
use support::{eval, launch, navigate, within};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::{Notify, Semaphore},
};

/// A service that answers with the request it was sent. `/slow` takes its
/// time, `/cut` closes the connection, `/never` never answers and `/away`
/// redirects. `/remember` sets a cookie for an hour of the clock the gate
/// starts at, 1 January 1970, and `/forget` one that is over.
async fn echo() -> u16 {
    echo_to(Arc::default()).await
}

/// The same, which adds the path of each request to `heard` as it comes.
async fn echo_to(heard: Arc<Mutex<Vec<String>>>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            let heard = heard.clone();
            tokio::spawn(async move {
                let mut got = Vec::new();
                let mut buf = [0u8; 65536];
                let (head, length) = loop {
                    let n = tcp.read(&mut buf).await.unwrap_or(0);
                    got.extend_from_slice(&buf[..n]);
                    if let Some(at) = got.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&got[..at]).to_ascii_lowercase();
                        let length = head.lines().find_map(|l| {
                            l.strip_prefix("content-length: ")
                                .and_then(|l| l.parse::<usize>().ok())
                        });
                        break (at + 4, length.unwrap_or(0));
                    }
                    if n == 0 {
                        return;
                    }
                };
                while got.len() < head + length {
                    let n = tcp.read(&mut buf).await.unwrap_or(0);
                    got.extend_from_slice(&buf[..n]);
                }
                let asked = String::from_utf8_lossy(&got[..head]).into_owned();
                let path = asked.split(' ').nth(1).unwrap_or("/").to_owned();
                heard.lock().unwrap().push(path.clone());
                match path.as_str() {
                    "/slow" => tokio::time::sleep(Duration::from_millis(300)).await,
                    "/cut" => return,
                    p if p.starts_with("/never") => std::future::pending().await,
                    _ => {}
                }
                let body = json!({"head": asked, "body": got[head..].to_vec()}).to_string();
                let (status, more) = match path.as_str() {
                    "/away" => ("302 Found", "location: /home\r\n"),
                    "/lead" => ("302 Found", "location: /never?led\r\n"),
                    "/" => ("200 OK", "set-cookie: who=sam; HttpOnly\r\n"),
                    "/remember" => (
                        "200 OK",
                        "set-cookie: sid=ada; Path=/; Expires=Thu, 01 Jan 1970 01:00:00 GMT\r\n",
                    ),
                    "/forget" => (
                        "200 OK",
                        "set-cookie: sid=; Path=/; Expires=Thu, 01 Jan 1970 00:00:00 GMT\r\n",
                    ),
                    _ => ("200 OK", ""),
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: text/plain\r\n{more}content-length: {}\r\n\
                     connection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = tcp.write_all(reply.as_bytes()).await;
            });
        }
    });
    port
}

struct Behind {
    browser: Arc<Browser>,
    gate: Arc<ServiceGate>,
    steps: Arc<Mutex<Vec<Step>>>,
    interceptor: Interceptor,
    port: u16,
    /// The paths the service was asked for.
    heard: Arc<Mutex<Vec<String>>>,
}

/// The echo service as `cart`, in the slice, behind a page of its own.
async fn behind(world: Value) -> Option<Behind> {
    let steps = Arc::new(Mutex::new(Vec::new()));
    let told = steps.clone();
    let observer = Arc::new(move |step: Step| told.lock().unwrap().push(step));
    behind_with(world, steps, observer, Mode::Replay).await
}

/// The same, recording.
async fn recorded(world: Value) -> Option<Behind> {
    behind_with(world, Arc::default(), Arc::new(|_| {}), Mode::Record).await
}

async fn behind_with(
    world: Value,
    steps: Arc<Mutex<Vec<Step>>>,
    observer: Arc<dyn Observer>,
    mode: Mode,
) -> Option<Behind> {
    let browser = Arc::new(launch().await?);
    let heard = Arc::default();
    let port = echo_to(Arc::clone(&heard)).await;
    let world: World = serde_json::from_value(world).unwrap();
    let service = |port, in_slice| Service {
        port,
        given: false,
        in_slice,
    };
    let gate = ServiceGate::start(
        services::Options {
            world: world.clone(),
            mode,
            tape: None,
            tape_path: None,
            root: PathBuf::from("."),
            services: BTreeMap::from([
                ("cart".into(), service(port, true)),
                ("pricing".into(), service(1, false)),
                ("clockless".into(), service(port, true)),
            ]),
            code: (mode == Mode::Record).then(|| "sha256:c0de".into()),
            now_ms: Some(0.0),
            real_time: ["clockless".to_owned()].into(),
            outside: None,
            addresses: Addresses::default(),
        },
        observer,
    )
    .await
    .unwrap();
    let gate = Arc::new(gate);
    let options = Options {
        world,
        mode,
        tape: None,
        tape_path: None,
        root: PathBuf::from("."),
        contexts: None,
    };
    let interceptor = Interceptor::before(browser.clone(), options, gate.clone())
        .await
        .unwrap();
    interceptor.trace_requests(|_| Some(TRACE.into()));
    within(navigate(browser.bidi(), browser.context(), "http://cart/")).await;
    Some(Behind {
        browser,
        gate,
        steps,
        interceptor,
        port,
        heard,
    })
}

const TRACE: &str = "00-a21624277586e6a45bcb144877366f07-fa0a615d3301a694-01";

impl Behind {
    /// Waits until the page has a request open to `url`.
    async fn until_open(&self, url: &str) {
        within(async {
            while !self.gate.open_calls().iter().any(|c| c.url == url) {
                tokio::task::yield_now().await;
            }
        })
        .await;
    }

    async fn eval(&self, js: &str) -> Value {
        let value = eval(self.browser.bidi(), self.browser.context(), js).await;
        serde_json::from_str(value.as_str().unwrap()).unwrap()
    }
}

#[tokio::test]
async fn the_page_s_requests_reach_the_service_they_name_as_it_sent_them() {
    let Some(b) = behind(json!({})).await else {
        return;
    };
    let got = b
        .eval(
            "fetch('/items?n=1', {method: 'POST', headers: {'content-type': 'application/json'}, \
             body: JSON.stringify({name: 'mug \u{e9}'})}).then(r => r.text())",
        )
        .await;
    let head = got["head"].as_str().unwrap().to_ascii_lowercase();
    assert!(head.starts_with("post /items?n=1 http/1.1"), "{head}");
    for line in [
        "host: cart",
        "origin: http://cart",
        "cookie: who=sam",
        "content-type: application/json",
        &format!("traceparent: {TRACE}"),
    ] {
        assert!(head.lines().any(|l| l == line), "{line} in {head}");
    }
    let sent = json!({"name": "mug \u{e9}"}).to_string().into_bytes();
    assert_eq!(got["body"], json!(sent));

    // Bytes that are no text arrive as they are too.
    let got = b
        .eval("fetch('/raw', {method: 'PUT', body: new Uint8Array([0, 255, 200])}).then(r => r.text())")
        .await;
    assert_eq!(got["body"], json!([0, 255, 200]));

    // Its declared port reaches it as well.
    let port = b.port;
    let got = b
        .eval(&format!(
            "fetch('http://localhost:{port}/x', {{mode: 'no-cors'}})\
             .then(() => fetch('/home')).then(r => r.text())"
        ))
        .await;
    assert!(got["head"].as_str().unwrap().starts_with("GET /home "));

    // The browser's own events record these: the gate tells no steps.
    assert!(b.steps.lock().unwrap().is_empty());
    assert!(b.gate.open_calls().is_empty());
    let report = b.interceptor.stop().await;
    assert_eq!(report.tool_errors, Vec::<String>::new());
    let refused = |h: &&spul_world::network::Handled| h.verdict == Verdict::Refused;
    assert_eq!(report.handled.iter().filter(refused).count(), 0);
}

#[tokio::test]
async fn a_cookie_lasts_until_its_service_s_clock_says_it_is_over() {
    let Some(b) = behind(json!({})).await else {
        return;
    };
    let after = |path| format!("fetch('{path}').then(() => fetch('/home')).then(r => r.text())");
    let signed_in = |got: &Value| {
        let head = got["head"].as_str().unwrap().to_ascii_lowercase();
        let cookies = head.lines().find_map(|l| l.strip_prefix("cookie: "));
        cookies.is_some_and(|c| c.split("; ").any(|c| c == "sid=ada"))
    };
    let got = b.eval(&after("/remember")).await;
    assert!(signed_in(&got), "{got}");
    let got = b.eval(&after("/forget")).await;
    assert!(!signed_in(&got), "{got}");

    // The same answer once its hour has gone by on that clock.
    b.gate.set_now(3_600_000.0);
    let got = b.eval(&after("/remember")).await;
    assert!(!signed_in(&got), "{got}");
    b.interceptor.stop().await;
}

#[tokio::test]
async fn a_tape_has_how_long_a_cookie_lasts_as_no_clock_is_there_to_say_it_later() {
    let Some(b) = recorded(json!({})).await else {
        return;
    };
    b.eval("fetch('/remember').then(r => r.text())").await;
    b.interceptor.stop().await;
    let taped = b.gate.take_recorded().unwrap();
    let headers = taped.entries.last().unwrap().response.headers.clone();
    let set = json!(headers.unwrap()["set-cookie"]);
    let set = set.as_str().unwrap();
    assert!(set.ends_with("01:00:00 GMT; Max-Age=3600"), "{set}");
}

#[tokio::test]
async fn a_service_with_no_probe_dates_its_cookies_by_real_time() {
    let Some(b) = behind(json!({})).await else {
        return;
    };
    within(navigate(
        b.browser.bidi(),
        b.browser.context(),
        "http://clockless/",
    ))
    .await;
    let got = b
        .eval("fetch('/remember').then(() => fetch('/home')).then(r => r.text())")
        .await;
    assert!(!got.to_string().contains("sid=ada"), "{got}");
    b.interceptor.stop().await;
}

#[tokio::test]
async fn a_service_outside_the_slice_is_answered_as_any_host_is() {
    let world = json!({"fixtures": {
        "price": {"match": {"url": "http://pricing/price"},
            "response": {"json": 7, "headers": {"access-control-allow-origin": "*"}}},
        "never": {"match": {"url": "http://cart/*"}, "response": {"status": 500}},
    }});
    let Some(b) = behind(world).await else { return };
    let got = b
        .eval("fetch('http://pricing/price').then(r => r.text())")
        .await;
    assert_eq!(got, 7);
    let got = b
        .eval("fetch('http://pricing/other').then(() => '1', () => '0')")
        .await;
    assert_eq!(got, 0);
    let refused = [("GET".to_owned(), "http://pricing/other".to_owned())];
    assert_eq!(b.interceptor.refused(), refused);
}

/// The app a bundler built, in front of the service that is its API.
#[tokio::test]
async fn a_built_app_stands_in_front_of_the_service_at_its_origin() {
    let dist = tempfile::tempdir().unwrap();
    let page = "<title>Shop</title>";
    std::fs::write(dist.path().join("index.html"), page).unwrap();
    let world = json!({"fixtures": {"shop": {
        "match": {"url": "http://cart/*"},
        "response": {"dir": dist.path(), "fallback": "index.html", "except": ["/api/*"]},
    }}});
    let Some(b) = behind(world).await else { return };
    let title = "JSON.stringify(document.title)";
    assert_eq!(b.eval(title).await, "Shop");
    let deep = "http://cart/products/enamel-mug";
    within(navigate(b.browser.bidi(), b.browser.context(), deep)).await;
    assert_eq!(b.eval(title).await, "Shop");
    let got = b.eval("fetch('/api/carts').then(r => r.text())").await;
    let head = got["head"].as_str().unwrap();
    assert!(head.starts_with("GET /api/carts "), "{head}");
    let report = b.interceptor.stop().await;
    assert_eq!(report.tool_errors, Vec::<String>::new());
}

#[tokio::test]
async fn recording_tapes_a_built_app_s_api_and_none_of_its_files() {
    let dist = tempfile::tempdir().unwrap();
    std::fs::write(dist.path().join("index.html"), "<title>Shop</title>").unwrap();
    let world = json!({"fixtures": {"shop": {
        "match": {"url": "http://cart/*"},
        "response": {"dir": dist.path(), "fallback": "index.html", "except": ["/api/*"]},
    }}});
    let Some(b) = recorded(world).await else {
        return;
    };
    b.eval("fetch('/api/carts').then(r => r.text())").await;
    let report = b.interceptor.stop().await;
    assert_eq!(report.tool_errors, Vec::<String>::new());
    let taped = b.gate.take_recorded().unwrap();
    let taped: Vec<_> = taped.entries.iter().map(|e| &*e.request.url).collect();
    assert_eq!(taped, ["http://cart/api/carts"]);
}

#[tokio::test]
async fn answers_reach_the_page_in_the_order_it_asked() {
    let Some(b) = behind(json!({"polls": [{"url": "http://cart/never"}]})).await else {
        return;
    };
    let order = b
        .eval(
            "(async () => { const order = [];\
             fetch('/never');\
             await Promise.all(['/slow', '/quick', '/quick2'].map(async p => {\
               await fetch(p); order.push(p); }));\
             return JSON.stringify(order); })()",
        )
        .await;
    assert_eq!(order, json!(["/slow", "/quick", "/quick2"]));
    // A declared poll still waits, and holds up neither them nor the end.
    assert_eq!(b.gate.open_calls().len(), 1);
    let report = within(b.interceptor.stop()).await;
    assert_eq!(report.tool_errors, Vec::<String>::new());
    assert!(b.gate.open_calls().is_empty());
}

/// Lets the page's requests through one permit at a time, and hears how
/// many calls are open to the service that answers. One the page gave up on
/// ends once it is told to.
struct Turns(Semaphore, Mutex<Vec<usize>>, Notify);

#[async_trait::async_trait]
impl Observer for Turns {
    fn step(&self, _: Step) {}
    async fn asking(&self) {
        self.0.acquire().await.unwrap().forget();
    }
    async fn letting_go(&self) {
        self.2.notified().await;
    }
    async fn answering(&self, _: &str, open: usize) {
        self.1.lock().unwrap().push(open);
    }
}

#[tokio::test]
async fn services_hear_the_page_s_requests_one_after_another() {
    // The first is the page itself.
    let turns = Arc::new(Turns(Semaphore::new(1), Mutex::default(), Notify::new()));
    let world = json!({"polls": [{"url": "http://cart/never?poll"}]});
    let Some(b) = behind_with(world, Arc::default(), turns.clone(), Mode::Replay).await else {
        return;
    };
    b.eval("(fetch('/never?poll'), ['a', 'b', 'c'].forEach(n => fetch('/never?' + n)), '1')")
        .await;
    let waiting = |n: usize| {
        let open = b.gate.open_calls();
        let mut queued = open.iter().filter(|c| c.queued);
        open.len() == 4 && queued.clone().count() == n && queued.all(|c| !c.periodic)
    };
    for left in [3, 2, 1, 0] {
        within(async {
            while !waiting(left) {
                tokio::task::yield_now().await;
            }
        })
        .await;
        turns.0.add_permits(1);
    }
    let report = within(b.interceptor.stop()).await;
    assert_eq!(report.tool_errors, Vec::<String>::new());
}

/// As a page does that has loaded something again by the time an answer comes.
#[tokio::test]
async fn a_service_hears_a_request_that_the_page_gave_up_on_before_its_turn() {
    // The first is the page itself.
    let turns = Arc::new(Turns(Semaphore::new(1), Mutex::default(), Notify::new()));
    let Some(b) = behind_with(json!({}), Arc::default(), turns.clone(), Mode::Replay).await else {
        return;
    };
    let page = "(window.its = new AbortController(),\
                 fetch('/never?given-up', {signal: its.signal}).catch(() => {}), '1')";
    b.eval(page).await;
    b.until_open("http://cart/never?given-up").await;
    b.eval("(its.abort(), '1')").await;
    // The gate hears of this one after it hears of that.
    b.eval("(fetch('/next'), '1')").await;
    b.until_open("http://cart/next").await;
    turns.0.add_permits(1);
    within(async {
        while !b.heard.lock().unwrap().contains(&"/never?given-up".into()) {
            tokio::task::yield_now().await;
        }
    })
    .await;
    if b.browser.kind() == BrowserKind::Firefox {
        // As in `a_connection_a_service_cuts_fails_the_page_s_request...`.
        eprintln!("known difference: Firefox does not say that a page aborted a held request");
        turns.0.add_permits(1);
        b.interceptor.stop().await;
        return;
    }
    let mut open = b.gate.open_calls().into_iter();
    assert!(open.next().unwrap().given_up);
    // Its service is let go once the rest has settled.
    turns.2.notify_one();
    turns.0.add_permits(1);
    within(async {
        while !b.gate.open_calls().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await;
    assert_eq!(*b.heard.lock().unwrap(), ["/", "/never?given-up", "/next"]);
    let report = within(b.interceptor.stop()).await;
    assert_eq!(report.tool_errors, Vec::<String>::new());
}

#[tokio::test]
async fn a_request_its_service_has_not_heard_does_not_count_as_open_to_it() {
    let turns = Arc::new(Turns(Semaphore::new(2), Mutex::default(), Notify::new()));
    let Some(b) = behind_with(json!({}), Arc::default(), turns.clone(), Mode::Replay).await else {
        return;
    };
    let page = "(fetch('/slow'), fetch('/next'), fetch('/next2'), '1')";
    b.eval(page).await;
    within(async {
        while turns.1.lock().unwrap().len() < 2 {
            tokio::task::yield_now().await;
        }
    })
    .await;
    assert_eq!(*turns.1.lock().unwrap(), [1, 1]);
    turns.0.add_permits(2);
    b.interceptor.stop().await;
}

#[tokio::test]
async fn a_redirect_s_target_says_what_led_to_it() {
    let Some(b) = behind(json!({})).await else {
        return;
    };
    // Known difference: now and then Chrome follows a redirect without
    // holding the next hop, so it reaches no service, and the request
    // fails. The page asks again.
    let away = "(async () => { for (;;) try { return await (await fetch('/away')).text(); } \
                catch {} })()";
    let got = b.eval(away).await;
    assert!(got["head"].as_str().unwrap().starts_with("GET /home "));
    b.eval("((async () => { for (;;) try { await fetch('/lead'); } catch {} })(), '1')")
        .await;
    b.until_open("http://cart/never?led").await;
    b.eval("(fetch('/never'), '1')").await;
    b.until_open("http://cart/never").await;
    let open = b.gate.open_calls();
    let mut open: Vec<_> = open.iter().map(|c| (&*c.url, c.redirected)).collect();
    open.sort();
    assert_eq!(
        open,
        [
            ("http://cart/never", false),
            ("http://cart/never?led", true)
        ]
    );
    b.interceptor.stop().await;
}

#[tokio::test]
async fn recording_tapes_what_the_page_asked_its_services_and_others_in_order() {
    let fixture =
        json!({"match": {"method": "GET", "url": "http://*/pic"}, "response": {"body": "x"}});
    let Some(b) = recorded(json!({"fixtures": {"pic": fixture}})).await else {
        return;
    };
    b.interceptor.set_app_origin("http://cart/");
    b.eval(
        "(async () => {
           const headers = {'content-type': 'text/plain'};
           await fetch('/one', {method: 'POST', body: 'mugs', headers});
           await fetch('/pic');
           return '1';
         })()",
    )
    .await;
    let outside = format!("http://localhost:{}/two", echo().await);
    for url in [&*outside, "http://cart/home"] {
        within(navigate(b.browser.bidi(), b.browser.context(), url)).await;
    }
    let report = b.interceptor.stop().await;
    assert_eq!(report.tool_errors, Vec::<String>::new());
    assert!(report.recorded.is_empty(), "the services' gate has them");
    let recorded = b.gate.take_recorded().unwrap();
    assert!(recorded.incomplete.is_empty(), "{:?}", recorded.incomplete);
    let entries = &recorded.entries;
    let urls: Vec<_> = entries.iter().map(|e| &*e.request.url).collect();
    let wanted = ["http://cart/", "{app}/one", &*outside, "{app}/home"];
    assert_eq!(urls, wanted);
    for entry in entries {
        let by = entry.provenance.as_ref().map(|p| (&*p.service, &*p.code));
        let cart = entry.request.url != outside;
        assert_eq!(by, cart.then_some(("cart", "sha256:c0de")));
    }
    assert_eq!(entries[1].request.body.as_deref(), Some("mugs"));
}

#[tokio::test]
async fn answers_can_be_let_by_one_whose_service_waits() {
    let Some(b) = behind(json!({})).await else {
        return;
    };
    b.eval(
        "(fetch('/never'), window.quick = fetch('/quick').then(() => 'answered'),\
         window.later = fetch('/slow').then(() => 'answered'), '1')",
    )
    .await;
    within(b.interceptor.until_held(3)).await;
    within(async {
        while b.gate.open_calls().len() > 1 {
            tokio::task::yield_now().await;
        }
    })
    .await;
    let state = "Promise.race([window.later, new Promise(r => setTimeout(r, 100, 'held'))])\
                 .then(JSON.stringify)";
    assert_eq!(b.eval(state).await, "held");
    within(b.interceptor.holder().let_by()).await;
    assert_eq!(b.eval(state).await, "answered");
    assert_eq!(b.gate.open_calls().len(), 1);
    b.interceptor.stop().await;
}

#[tokio::test]
async fn a_connection_a_service_cuts_fails_the_page_s_request_and_nothing_else() {
    let Some(b) = behind(json!({})).await else {
        return;
    };
    let got = b
        .eval(
            "Promise.all([fetch('/cut').then(() => 'answered', () => 'failed'), \
             fetch('/next').then(() => 'answered')]).then(JSON.stringify)",
        )
        .await;
    assert_eq!(got, json!(["failed", "answered"]));
    if b.browser.kind() == BrowserKind::Firefox {
        // Known difference: Firefox (seen on 162) sends no event when a page
        // aborts a request it holds, and goes on taking commands for it. So
        // the gate goes on asking, and what the page asked next waits.
        eprintln!("known difference: Firefox does not say that a page aborted a held request");
        b.interceptor.stop().await;
        return;
    }
    // One the page gives up on is given up on at the service.
    let got = b
        .eval(
            "(async () => { const c = new AbortController();\
             const gone = fetch('/never', {signal: c.signal}).catch(() => 'aborted');\
             const next = fetch('/next').then(() => 'answered');\
             setTimeout(() => c.abort(), 50);\
             return JSON.stringify([await gone, await next]); })()",
        )
        .await;
    assert_eq!(got, json!(["aborted", "answered"]));
    assert!(b.gate.open_calls().is_empty());
    let report = b.interceptor.stop().await;
    assert_eq!(report.tool_errors, Vec::<String>::new());
}

#[tokio::test]
async fn a_file_reaches_the_service_whole_or_the_test_is_told() {
    let Some(b) = behind(json!({})).await else {
        return;
    };
    for (file, sent) in [
        ("'text'", b"text".to_vec()),
        ("new Uint8Array([0, 255, 200, 1])", vec![0, 255, 200, 1]),
    ] {
        let got = b
            .eval(&format!(
                "(async () => {{ const form = new FormData();\
                 form.set('file', new Blob([{file}]), 'name.txt');\
                 return (await fetch('/up', {{method: 'POST', body: form}})).text(); }})()"
            ))
            .await;
        let body: Vec<u8> = serde_json::from_value(got["body"].clone()).unwrap();
        assert!(body.windows(sent.len()).any(|w| w == sent), "{body:?}");
        assert!(
            body.starts_with(b"--") && body.ends_with(b"--\r\n"),
            "{body:?}"
        );
    }
    // Chrome gives neither the size nor the encoding of a bare blob.
    let got = b
        .eval(
            "fetch('/raw', {method: 'POST', body: new Blob([new Uint8Array([0, 255, 200])])})\
             .then(r => r.text(), () => JSON.stringify('failed'))",
        )
        .await;
    let report = b.interceptor.stop().await;
    if got == json!("failed") {
        assert!(
            report.tool_errors[0].contains("POST http://cart/raw"),
            "{report:?}"
        );
    } else {
        assert_eq!(got["body"], json!([0, 255, 200]));
        assert_eq!(report.tool_errors, Vec::<String>::new());
    }
}
