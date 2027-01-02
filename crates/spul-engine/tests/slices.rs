//! Browserless sessions (`spec/services.md`, "Browserless sessions and API
//! tests"): the daemon's methods over a slice of real services, in the
//! world, with the Python probe in those that carry one.

use std::{path::Path, time::Duration};

use common::free_port;
use serde_json::{json, Value};
use spul_browser::browser::{BrowserKind, LaunchOptions};
use spul_build::driver::Driver;
use spul_daemon::{
    engine::{Engine, ForkPoint, Session},
    Daemon, Dispatch,
};
use spul_engine::Wired;
use spul_protocol::{
    protocol::{Capability, Error, ErrorKind, Method, SessionClient},
    timeline::{trace_context, Event, Run, RunOutcome, Stream},
    validate::{errors, Schema},
};
use spul_timeline::{Query, Store, TimelineReader};

mod common;

/// A service of the standard library alone. The shop asks pricing for each
/// quote; pricing's `/slow` answers a second later on its own clock.
const APP: &str = r#"
import asyncio, http.client, http.server, json, os, signal, socket, struct, subprocess, sys, threading, time, urllib.parse, urllib.request

# The first request would build this, which takes most of a second on
# Windows. Spul cannot see a request that a thread has yet to send, so it
# could let one answer a reorder holds go before the others are asked for.
urllib.request.install_opener(urllib.request.build_opener())

loop = asyncio.new_event_loop()
threading.Thread(target=loop.run_forever, daemon=True).start()
news = asyncio.Event()
if "LISTENS_LATE" in os.environ:
    os.system("sleep 2")

PAGE = b"""<title>Shop</title><script>
const say = (text) => {
  const p = document.createElement('p');
  p.textContent = text;
  document.body.append(p);
};
const at = () => Date.now() - Date.parse('2026-01-01T00:00:00Z');
const order = async () => {
  const r = await fetch('/orders', { method: 'POST', body: JSON.stringify({ lines: [1] }) });
  say('Total ' + (await r.json()).total + ' at ' + at());
};
const wait = () => {
  fetch('/slow').then(() => say('Waited until ' + at()));
  fetch('/quick').then(() => say('Quick at ' + at()));
};
const hang = () => {
  wait();
  for (let i = 0; i < 3e8; i++) window.last = i;
};
const later = () => setTimeout(order, 500);
const soon = () => {
  wait();
  setTimeout(() => {
    say('Soon at ' + at());
    order();
  }, 5);
};
const leave = () => {
  fetch('/after/10').then(() => { location.href = '/next'; });
  fetch('/after/20');
  setTimeout(() => {}, 30);
};
const work = () => fetch('/work').then(() => say('Worked at ' + at()));
const picture = () => {
  document.body.append(Object.assign(new Image(), { src: '/slow', alt: '' }));
  document.body.style.background = 'url(/slow?background)';
};
const embed = () => document.body.append(Object.assign(document.createElement('iframe'), { src: '/slow' }));
const listen = async () => {
  await fetch('/news');
  await fetch('/work');
  say('News at ' + at());
};
const load = (url) => import(url).then(() => say('Loaded at ' + at()));
const refresh = () => {
  const old = new AbortController();
  order().then(() => old.abort());
  fetch('/slow', { signal: old.signal }).catch(() => say('Given up at ' + at()));
};
const asks = () => { fetch('/ask'); fetch('/ask/quick'); };
const both = () => { order(); fetch('/remind'); };
</script><body>
<button onclick="order()">Order</button> <button onclick="wait()">Wait</button>
<button onclick="soon()">Soon</button> <button onclick="leave()">Leave</button>
<button onclick="later()">Later</button> <button onclick="both()">Both</button>
<button onclick="asks()">Ask twice</button> <button onclick="refresh()">Refresh</button>
<button onclick="fetch('/ask')">Ask</button> <button onclick="work()">Work</button>
<button onclick="fetch('/minute')">Minute</button>
<button onclick="setInterval(() => {}, 16)">Tick</button>
<button onclick="picture()">Picture</button> <button onclick="embed()">Embed</button> <button onclick="listen()">Listen</button>
<button onclick="fetch('/away')">Away</button> <button onclick="hang()">Hang</button>
<button onclick="load('/chunk.js')">Chunk</button> <button onclick="load('/page.js')">Page</button>
<button onclick="load('/asks.js')">Data</button>"""

SCRIPTS = {
    "/chunk.js": b"say('Has chunk at ' + at())",
    "/page.js": b"import '/chunk.js'; say('Has page at ' + at())",
    "/asks.js": b"say('Asking at ' + at()); await fetch('/slow'); say('Has data at ' + at())",
}

NEXT = PAGE.split(b"</script>")[0] + b"""</script><body><script>
say('Next at ' + at());
setTimeout(() => say('Next ran at ' + at()), 15);
</script>"""

def on_loop(call, *args):
    """Calls this on the loop. It is done once this returns, so before the answer."""
    async def do(): call(*args)
    asyncio.run_coroutine_threadsafe(do(), loop).result()

class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args): pass
    def answer(self, status, body, kind="application/json"):
        data = body if isinstance(body, bytes) else json.dumps(body).encode()
        self.send_response(status)
        self.send_header("content-type", kind)
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
    def pricing(self, path, body=None):
        url = os.environ["SPUL_SERVICE_PRICING_URL"] + path
        with urllib.request.urlopen(url, body) as answer:
            return json.loads(answer.read())
    worker = None
    async def later(self):
        await asyncio.sleep(1)
        self.shop("/up")
    def shop(self, path):
        urllib.request.urlopen(os.environ["SPUL_SERVICE_SHOP_URL"] + path).close()
    def export(self):
        """A server span for this request, as an OpenTelemetry SDK sends it."""
        _, trace, parent, _ = self.headers["traceparent"].split("-")
        endpoint = os.environ["OTEL_EXPORTER_OTLP_ENDPOINT"]
        span = {"traceId": trace, "spanId": "00f067aa0ba902b7", "parentSpanId": parent,
                "name": self.command + " " + self.path, "kind": 2,
                "startTimeUnixNano": "1", "endTimeUnixNano": "2",
                "attributes": [{"key": "sent.to", "value": {"stringValue": endpoint}}]}
        body = json.dumps({"resourceSpans": [{"scopeSpans": [{"spans": [span]}]}]}).encode()
        kind = {"content-type": "application/json"}
        urllib.request.urlopen(urllib.request.Request(endpoint + "/v1/traces", body, kind)).close()
    def do_GET(self):
        if "EXPORTS" in os.environ:
            self.export()
        if self.path == "/":
            return self.answer(200, PAGE, "text/html")
        if self.path == "/healthz":
            if "NEEDS_SHOP" in os.environ:
                self.shop("/up")
            if "PEEKS" in os.environ:
                try:
                    self.shop("/up")
                except Exception:
                    pass
            if "LAZY" in os.environ and not Handler.worker:
                Handler.worker = asyncio.run_coroutine_threadsafe(self.later(), loop)
            return self.answer(200, {})
        if self.path in ("/up", "/count", "/recount"):
            return self.answer(200, {})
        if self.path == "/databases":
            named = {k: v.rsplit("/", 1)[1] for k, v in os.environ.items() if k.endswith("DATABASE_URL")}
            return self.answer(200, named)
        if self.path == "/expires":
            # Whether MongoDB deletes, by its own clock, what has expired.
            ask = b"\x10getParameter\0\1\0\0\0\x10ttlMonitorEnabled\0\1\0\0\0\x02$db\0\6\0\0\0admin\0\0"
            ask = bytes(5) + struct.pack("<i", len(ask) + 4) + ask
            to = urllib.parse.urlsplit(os.environ["SHOP_DATABASE_URL"])
            with socket.create_connection((to.hostname, to.port)) as mongo:
                mongo.sendall(struct.pack("<4i", len(ask) + 16, 1, 0, 2013) + ask)
                said = mongo.recv(4096).split(b"ttlMonitorEnabled\0")[1]
                return self.answer(200, {"expires": said[0] == 1})
        if self.path == "/ping":
            # Whether each of its databases answers: Postgres, then Redis.
            read = subprocess.run([os.environ["PSQL"], "-XAt", "-c", "SELECT 1", os.environ["DATABASE_URL"]], capture_output=True, text=True, stdin=subprocess.DEVNULL)
            queue = urllib.parse.urlsplit(os.environ["QUEUE_URL"])
            with socket.create_connection((queue.hostname, queue.port)) as redis:
                redis.sendall(b"PING\r\n")
                return self.answer(200, {"orders": read.stdout.strip() or read.stderr, "queue": redis.recv(99).decode().strip()})
        if self.path == "/orders":
            # What a timer due in a second finds in its database.
            asyncio.run_coroutine_threadsafe(asyncio.sleep(1), loop).result()
            ask = "SELECT extract(epoch FROM now())::float8"
            ask = [os.environ["PSQL"], "-XAt", "-c", ask, os.environ["DATABASE_URL"]]
            read = subprocess.run(ask, capture_output=True, text=True, stdin=subprocess.DEVNULL)
            return self.answer(200, {"app": time.time(), "database": read.stdout.strip() or read.stderr})
        if self.path == "/minute":
            asyncio.run_coroutine_threadsafe(asyncio.sleep(60), loop).result()
            return self.answer(200, {})
        if self.path == "/news":
            asyncio.run_coroutine_threadsafe(asyncio.wait_for(news.wait(), 60), loop).result()
            return self.answer(200, {})
        if self.path == "/next":
            return self.answer(200, NEXT, "text/html")
        if self.path.startswith("/after/"):
            ms = int(self.path.split("/")[-1])
            asyncio.run_coroutine_threadsafe(asyncio.sleep(ms / 1000), loop).result()
            return self.answer(200, {})
        if self.path == "/away":
            self.send_response(302)
            self.send_header("location", "/slow")
            self.send_header("content-length", "0")
            return self.end_headers()
        if self.path in SCRIPTS:
            if self.path == "/chunk.js":
                asyncio.run_coroutine_threadsafe(asyncio.sleep(1), loop).result()
            return self.answer(200, SCRIPTS[self.path], "text/javascript")
        if self.path.startswith("/slow"):
            asyncio.run_coroutine_threadsafe(asyncio.sleep(1), loop).result()
            return self.answer(200, {"now": time.time()})
        if self.path == "/hangup":
            asyncio.run_coroutine_threadsafe(asyncio.sleep(1), loop).result()
            return self.connection.shutdown(socket.SHUT_RDWR)
        if self.path == "/binary":
            return self.answer(200, b"\xff\x00\xfe", "application/octet-stream")
        if self.path == "/crash":
            os._exit(3)
        if self.path == "/crumble":
            # As Windows does it by itself: its port last, where a connection
            # is still taken, and closed.
            if os.name == "nt":
                os._exit(3)
            self.server.verify_request = lambda *_: False
            port = self.server.fileno()
            os.closerange(3, port)
            os.closerange(port + 1, 1000)
            time.sleep(0.3)
            os._exit(3)
        if self.path == "/doom":
            on_loop(loop.call_later, 1, os._exit, 3)
            return self.answer(200, {})
        if self.path == "/fade":
            # As a loaded machine does it: its connections first.
            def fade():
                os.closerange(3, 1000)
                time.sleep(0.3)
                os._exit(3)
            on_loop(loop.call_later, 1, fade)
            return self.answer(200, {})
        if self.path == "/remind":
            on_loop(loop.call_later, 600, print, "reminded")
            return self.answer(200, {})
        if self.path == "/quick":
            return self.answer(200, {})
        if self.path == "/work":
            # Real time that no probe reports. Not a child process: on a
            # busy machine one can take seconds to start, and after three
            # Spul takes this for waiting on the clock.
            threading.Event().wait(0.6)
            return self.answer(200, {"done": True})
        if self.path == "/poll":
            # Asked before this answers, so that it is under way by then.
            url = urllib.parse.urlsplit(os.environ["SPUL_SERVICE_PRICING_URL"])
            asked = http.client.HTTPConnection(url.netloc)
            asked.request("GET", "/slow")
            threading.Thread(target=lambda: asked.getresponse().read(), daemon=True).start()
            return self.answer(200, {})
        if self.path == "/both":
            got = []
            def ask(path):
                self.pricing(path)
                got.append(path)
            asks = [threading.Thread(target=ask, args=[path]) for path in ("/work", "/healthz", "/quick")]
            for one in asks: one.start()
            for one in asks: one.join()
            return self.answer(200, got)
        if self.path == "/late":
            def late():
                # Nothing tells Spul that this thread is about to ask.
                threading.Event().wait(0.25)
                self.pricing("/quick")
            asks = [threading.Thread(target=self.pricing, args=["/healthz"]), threading.Thread(target=late)]
            for one in asks: one.start()
            for one in asks: one.join()
            return self.answer(200, {})
        if self.path == "/stock":
            try:
                self.shop("/count")
            except Exception:
                pass
            return self.answer(200, {"stock": 1})
        if self.path == "/restock":
            return self.answer(200, self.pricing("/stock"))
        if self.path == "/mail":
            # By its own name, as a library for it does.
            mail = urllib.request.Request("https://api.mail.test/email", b"{}")
            try:
                with urllib.request.urlopen(mail) as answer:
                    return self.answer(200, json.loads(answer.read()))
            except Exception as e:
                return self.answer(502, {"error": type(e).__name__})
        if self.path == "/ask/quick":
            return self.answer(200, self.pricing("/quick"))
        if self.path == "/ask":
            return self.answer(200, self.pricing("/healthz"))
        self.answer(404, {})
    def do_POST(self):
        if "EXPORTS" in os.environ:
            self.export()
        body = self.rfile.read(int(self.headers["content-length"]))
        if self.path == "/orders":
            try:
                return self.answer(201, {"total": self.pricing("/quote", body)["total"]})
            except Exception as e:
                return self.answer(502, {"error": type(e).__name__})
        if self.path == "/publish":
            on_loop(news.set)
        self.answer(200, {"total": 40})

def stopping(*args):
    try:
        urllib.request.urlopen(os.environ["SPUL_SERVICE_SHOP_URL"] + "/goodbye")
    finally:
        os._exit(0)

def poll():
    while True:
        threading.Event().wait(0.2)
        try:
            urllib.request.urlopen(os.environ["SPUL_SERVICE_SHOP_URL"] + "/up").close()
        except Exception:
            pass

if "POLLS" in os.environ:
    threading.Thread(target=poll, daemon=True).start()

if "SAYS_GOODBYE" in os.environ:
    signal.signal(signal.SIGTERM, stopping)

http.server.ThreadingHTTPServer(("127.0.0.1", int(os.environ["PORT"])), Handler).serve_forever()
"#;

/// A repository with a shop and a pricing service, whose `[world]` table
/// goes on with `world`. Pricing's table goes on with `pricing`.
fn repo(world: &str, pricing: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("app.py"), APP).unwrap();
    std::fs::write(
        dir.path().join("spul.toml"),
        format!(
            r#"
[services.shop]
start = ["python3", "app.py"]
runtime = "python"
port = {}
ready = "/healthz"

[services.pricing]
start = ["python3", "app.py"]
runtime = "python"
port = {}
ready = "/healthz"
{pricing}

[slices.both]
services = ["shop", "pricing"]

[slices.shop]
services = ["shop"]

[slices.pricing]
services = ["pricing"]

[world]
{world}
"#,
            free_port(),
            free_port()
        ),
    )
    .unwrap();
    dir
}

const BOTH: &str = "slice = \"both\"";

struct Api {
    daemon: Daemon,
    session: String,
    run: String,
    reply: Value,
    store: Store,
}

fn daemon(dir: &Path) -> Daemon {
    Daemon::new(Wired::new(Driver::new(dir), dir.join(".spul/timelines")).unwrap())
}

const LIMIT: Duration = Duration::from_secs(180);

/// Asks the daemon. The limit only keeps a call that hangs from holding up the
/// suite: GitHub's Windows machines can stand nearly still for most of a
/// minute, while a session starts a whole Postgres server.
async fn call(daemon: &Daemon, method: Method, params: Value) -> Result<Value, Error> {
    let what = format!("{method:?} {params}");
    tokio::time::timeout(LIMIT, daemon.call(method, params))
        .await
        .unwrap_or_else(|_| panic!("no answer in {LIMIT:?}: {what}"))
}

#[tokio::test]
async fn a_running_daemon_sees_a_changed_world() {
    let dir = repo(BOTH, "");
    let config = dir.path().join("spul.toml");
    let whole = std::fs::read_to_string(&config).unwrap();
    std::fs::write(&config, whole.replace(BOTH, "")).unwrap();
    let daemon = daemon(dir.path());
    let params = json!({"test": "@acme/shop::orders", "client": "none"});
    let started = || call(&daemon, Method::SessionNew, params.clone());
    let error = started().await.unwrap_err();
    assert!(error.message.contains("names none"), "{}", error.message);
    // Saved half way, a session has no world to gate it.
    for half in [&format!("{whole}\n[world"), "", "# Spul\n", "[serv"] {
        std::fs::write(&config, half).unwrap();
        let error = started().await.unwrap_err();
        assert_eq!(error.data.kind, ErrorKind::ToolError, "{half:?}");
        assert!(error.message.contains("spul.toml"), "{}", error.message);
    }
    std::fs::remove_file(&config).unwrap();
    let error = started().await.unwrap_err();
    assert_eq!(error.data.kind, ErrorKind::ToolError);
    std::fs::write(&config, &whole).unwrap();
    let new = started().await.unwrap();
    let params = json!({"session": new["session"]});
    call(&daemon, Method::SessionEnd, params).await.unwrap();
}

async fn start(dir: &Path) -> Result<Api, Error> {
    start_on(daemon(dir), dir).await
}

async fn start_on(daemon: Daemon, dir: &Path) -> Result<Api, Error> {
    let params = json!({"client": "none", "test": "@acme/shop::orders"});
    let reply = call(&daemon, Method::SessionNew, params).await?;
    Ok(Api {
        daemon,
        session: reply["session"].as_str().unwrap().into(),
        run: reply["run"].as_str().unwrap().into(),
        reply,
        store: Store::open(dir.join(".spul/timelines")).unwrap(),
    })
}

impl Api {
    async fn call(&self, method: Method, params: Value) -> Result<Value, Error> {
        let mut params = params;
        params["session"] = json!(self.session);
        call(&self.daemon, method, params).await
    }

    async fn send(&self, service: &str, method: &str, path: &str) -> Value {
        let mut params = json!({"service": service, "method": method, "path": path});
        if method == "POST" {
            params["body"] = json!({"lines": [1]});
        }
        let reply = self.call(Method::HttpSend, params).await.unwrap();
        let problems = errors(Schema::Protocol, "HttpSendResult", &reply);
        assert!(problems.is_empty(), "{problems:?}\n{reply:#}");
        reply
    }

    async fn once(&self, subject: Value) -> Value {
        let params = json!({"predicate": "once", "subject": subject});
        self.call(Method::AssertHistory, params).await.unwrap()
    }

    async fn end(&self) -> Run {
        self.call(Method::SessionEnd, json!({})).await.unwrap();
        self.store.run_info(&self.run).unwrap()
    }

    fn events(&self, stream: Stream) -> Vec<Event> {
        let query = Query {
            streams: Some(vec![stream]),
            ..Query::default()
        };
        self.store.events(&self.run, &query).unwrap()
    }

    /// The URLs a reorder held, in the order it let their answers go.
    fn reordered(&self) -> Vec<String> {
        let held = |e: &Event| {
            let mut faults = e.body["faults"].as_array().into_iter().flatten();
            faults.any(|fault| fault["kind"] == "reorder")
        };
        let answers = self.events(Stream::Network).into_iter();
        let answers = answers.filter(|e| e.body["phase"] == "response" && held(e));
        answers
            .map(|e| e.body["url"].as_str().unwrap().into())
            .collect()
    }
}

/// Each service event as `<process> <phase> <path>`.
fn service_events(api: &Api) -> Vec<String> {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    api.events(Stream::Service)
        .iter()
        .map(|e| {
            let process = &e.origin.as_ref().unwrap().process;
            format!(
                "{process} {} {}",
                text(&e.body["phase"]),
                text(&e.body["path"])
            )
        })
        .collect()
}

#[tokio::test]
async fn a_request_runs_the_whole_slice_and_its_history_can_be_checked() {
    let dir = repo(BOTH, "");
    let api = start(dir.path()).await.unwrap();
    assert_eq!(api.reply["client"], "none");
    assert!(api.reply["probe"]["url"]
        .as_str()
        .unwrap()
        .starts_with("ws://"));

    let reply = api.send("shop", "POST", "/orders").await;
    assert_eq!(reply["outcome"], "answered", "{reply:#}");
    assert_eq!(reply["status"], 201);
    assert_eq!(reply["body"], json!({"total": 40}));
    assert_eq!(reply["headers"]["content-type"], "application/json");

    // Spul's own readiness checks are no part of the run.
    assert_eq!(
        service_events(&api),
        [
            "service:shop received /orders",
            "service:pricing received /quote",
            "service:pricing answered /quote",
            "service:shop answered /orders",
        ]
    );
    let quoted = json!({"stream": "service", "process": "service:pricing", "kind": "request",
                        "phase": "received", "path": "/quote*"});
    assert_eq!(api.once(quoted).await["outcome"], "pass");

    // Everything the request led to names it as its cause and is in its
    // trace.
    let sent = &api.events(Stream::Action)[0];
    assert_eq!(sent.seq, reply["seq"].as_u64().unwrap());
    let problems = errors(Schema::Timeline, "HttpSentBody", &sent.body);
    assert!(problems.is_empty(), "{problems:?}");
    let cause = sent.cause.clone().unwrap();
    let trace = trace_context(0, &cause).trace_id;
    for stream in [Stream::Action, Stream::Network, Stream::Service] {
        for event in api.events(stream) {
            assert_eq!(event.cause.as_deref(), Some(&*cause), "{event:?}");
            let origin = event.origin.unwrap();
            assert_eq!(origin.trace_id.as_deref(), Some(&*trace));
        }
    }
    let network = api.events(Stream::Network);
    let calls: Vec<_> = network
        .iter()
        .map(|e| {
            let problems = errors(Schema::Timeline, "NetworkBody", &e.body);
            assert!(problems.is_empty(), "{problems:?}");
            (e.origin.clone().unwrap().process, e.body["url"].clone())
        })
        .collect();
    assert_eq!(calls[0], ("spul".into(), json!("http://shop/orders")));
    assert_eq!(
        calls[1],
        ("service:shop".into(), json!("http://pricing/quote"))
    );
    assert_eq!(calls.len(), 4);
    let blob = spul_timeline::Hash(network[2].body["response_body"].as_str().unwrap().into());
    assert_eq!(api.store.blob(&blob).unwrap(), br#"{"total": 40}"#);

    let run = api.end().await;
    assert_eq!(run.outcome, RunOutcome::Pass);
    assert_eq!(run.client, Some(SessionClient::None));
    assert!(run.nondeterminism.is_empty(), "{:?}", run.nondeterminism);
}

#[tokio::test]
async fn a_response_that_waits_on_the_clock_comes_when_the_clock_moves() {
    let dir = repo(
        &format!("{BOTH}\nclock = {{ start = \"2026-01-01T00:00:00Z\" }}"),
        "",
    );
    let api = start(dir.path()).await.unwrap();
    let reply = api.send("pricing", "GET", "/slow").await;
    assert_eq!(reply["outcome"], "pending", "{reply:#}");
    let now = api.call(Method::ClockNow, json!({})).await.unwrap();
    assert_eq!((&now["mode"], &now["t"]), (&json!("virtual"), &json!(0)));
    assert_eq!(now["next_due"], json!(1_000_000_000));

    let params = json!({"to": "next_timer"});
    let moved = api.call(Method::ClockAdvance, params).await.unwrap();
    assert_eq!(
        (&moved["from"], &moved["to"]),
        (&json!(0), &json!(1_000_000_000))
    );
    assert_eq!(moved["wall_ms"], json!(1_767_225_601_000.0));
    let answered = api.events(Stream::Network).pop().unwrap();
    assert_eq!(answered.body["phase"], "response");
    assert_eq!(answered.t, 1_000_000_000);
    assert_eq!(answered.cause, api.events(Stream::Action)[0].cause);

    // No timer is left: the clock stays.
    let params = json!({"to": "next_timer"});
    let stayed = api.call(Method::ClockAdvance, params).await.unwrap();
    assert_eq!(stayed["to"], json!(1_000_000_000));
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn a_service_outside_the_slice_is_answered_by_the_world_or_fails_the_test() {
    let world = "slice = \"shop\"\n[world.fixtures.quote]\n\
                 match = { method = \"POST\", url = \"http://pricing/quote\" }\n\
                 response = { json = { total = 7 } }";
    let dir = repo(world, "");
    let api = start(dir.path()).await.unwrap();
    let reply = api.send("shop", "POST", "/orders").await;
    assert_eq!(reply["body"], json!({"total": 7}));
    let error = api
        .call(
            Method::HttpSend,
            json!({"service": "pricing", "method": "GET", "path": "/"}),
        )
        .await
        .unwrap_err();
    assert_eq!(error.data.kind, ErrorKind::NotFound);
    assert_eq!(error.data.choices.unwrap()[0].value, "shop");

    // Nothing in the world answers this one, so the next check fails with
    // its name, and so does the test.
    api.send("shop", "GET", "/ask").await;
    let checked = api
        .once(
            json!({"stream": "service", "process": "service:shop", "phase": "received",
                     "path": "/ask"}),
        )
        .await;
    assert_eq!(checked["outcome"], "fail");
    let detail = checked["detail"].as_str().unwrap();
    assert!(detail.contains("GET http://pricing/healthz"), "{detail}");
    assert_eq!(api.end().await.outcome, RunOutcome::Fail);
}

const MAIL: &str = "slice = \"both\"\n[world.fixtures.mail]\n\
                    match = { method = \"POST\", url = \"https://api.mail.test/email\" }\n\
                    response = { json = { id = 7 } }";

#[tokio::test]
async fn another_host_is_answered_by_the_world_with_no_word_of_it_in_the_app() {
    // With a probe and without.
    let dir = repo(MAIL, "probe = false");
    let api = start(dir.path()).await.unwrap();
    for service in ["shop", "pricing"] {
        let reply = api.send(service, "GET", "/mail").await;
        assert_eq!(reply["body"], json!({"id": 7}), "{service}");
    }
    let run = api.end().await;
    assert_eq!(run.outcome, RunOutcome::Pass);
    let calls = api.events(Stream::Network).into_iter();
    let calls = calls.filter(|e| e.body["url"] == "https://api.mail.test/email");
    let calls: Vec<_> = calls
        .map(|e| {
            let origin = e.origin.unwrap();
            let traced = origin.trace_id.is_some();
            (origin.process, e.body["phase"].clone(), traced)
        })
        .collect();
    let call =
        |service: &str, phase: &str, traced| (format!("service:{service}"), json!(phase), traced);
    assert_eq!(
        calls,
        [
            call("shop", "request", true),
            call("shop", "response", true),
            call("pricing", "request", false),
            call("pricing", "response", false)
        ]
    );
}

#[tokio::test]
async fn a_request_to_another_host_that_nothing_answers_fails_the_test() {
    let dir = repo(BOTH, "");
    let api = start(dir.path()).await.unwrap();
    let reply = api.send("shop", "GET", "/mail").await;
    assert_eq!(reply["status"], 502);
    let received = json!({"stream": "service", "process": "service:shop", "phase": "received",
                          "path": "/mail"});
    let checked = api.once(received).await;
    assert_eq!(checked["outcome"], "fail");
    let detail = checked["detail"].as_str().unwrap();
    let named = "POST https://api.mail.test/email";
    assert!(detail.contains(named), "{detail}");
    assert_eq!(api.end().await.outcome, RunOutcome::Fail);
}

impl Api {
    /// The requests of the session's run that `which` asks for.
    async fn requests(&self, which: Value) -> Vec<Value> {
        let mut params = which;
        params["run"] = json!(self.run);
        let listed = call(&self.daemon, Method::RequestList, params).await;
        let listed = listed.unwrap();
        let problems = errors(Schema::Protocol, "RequestListResult", &listed);
        assert!(problems.is_empty(), "{problems:?}\n{listed:#}");
        listed["requests"].as_array().unwrap().clone()
    }
}

#[tokio::test]
async fn a_test_reads_what_its_services_sent() {
    let dir = repo(MAIL, "");
    // A mail with a link in it, as a library would send it.
    let app = dir.path().join("app.py");
    let code = std::fs::read_to_string(&app).unwrap();
    let link = r#"b'{"to": "ada@example.com", "link": "http://shop/reset?token=t1"}'"#;
    let code = code.replacen(
        "\"https://api.mail.test/email\", b\"{}\"",
        &format!("\"https://api.mail.test/email\", {link}"),
        1,
    );
    assert!(code.contains("token=t1"));
    std::fs::write(&app, code).unwrap();
    let api = start(dir.path()).await.unwrap();
    assert_eq!(api.requests(json!({})).await, Vec::<Value>::new());
    api.send("shop", "GET", "/mail").await;
    api.send("shop", "POST", "/orders").await;

    // While the session lives, and from its run once it has ended.
    let mail = json!({"url": "https://api.mail.test/*", "method": "post"});
    let sent = api.requests(mail.clone()).await;
    assert_eq!(sent.len(), 1, "{sent:#?}");
    let seq = sent[0]["seq"].clone();
    let want = json!({
        "seq": seq, "process": "service:shop", "method": "POST",
        "url": "https://api.mail.test/email", "phase": "response", "status": 200,
        "answered_by": {"kind": "fixture", "name": "mail"},
        "json": {"to": "ada@example.com", "link": "http://shop/reset?token=t1"}
    });
    assert_eq!(sent[0], want);
    let all: Vec<_> = api.requests(json!({})).await;
    let all: Vec<_> = all
        .iter()
        .map(|r| (r["process"].clone(), r["url"].clone(), r["json"].clone()))
        .collect();
    let lines = json!({"lines": [1]});
    let want = [
        ("spul", "http://shop/mail", Value::Null),
        (
            "service:shop",
            "https://api.mail.test/email",
            sent[0]["json"].clone(),
        ),
        ("spul", "http://shop/orders", lines.clone()),
        ("service:shop", "http://pricing/quote", lines),
    ];
    assert_eq!(
        all,
        want.map(|(from, url, body)| (json!(from), json!(url), body))
    );
    assert_eq!(
        api.requests(json!({"method": "DELETE"})).await,
        Vec::<Value>::new()
    );
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
    assert_eq!(api.requests(mail).await, sent);

    let none = call(&api.daemon, Method::RequestList, json!({"run": "r-none"})).await;
    assert_eq!(none.unwrap_err().data.kind, ErrorKind::NotFound);
}

#[tokio::test]
async fn a_refused_request_is_listed_with_what_it_sent() {
    let dir = repo(BOTH, "");
    let api = start(dir.path()).await.unwrap();
    api.send("shop", "GET", "/mail").await;
    let sent = api.requests(json!({"url": "https://*"})).await;
    assert_eq!(sent.len(), 1, "{sent:#?}");
    assert_eq!(
        (&sent[0]["phase"], &sent[0]["json"]),
        (&json!("refused"), &json!({}))
    );
    api.end().await;
}

/// A shop in Node.js that sends its mail as a library with its own agent
/// does, and falls back to SMTP where it is told to.
const NODE_SHOP: &str = r#"
import http from "node:http";
import https from "node:https";
import net from "node:net";

const agent = new https.Agent({ keepAlive: true });
const mail = (done) =>
  https
    .request("https://api.mail.test/email", { method: "POST", agent }, (up) => {
      up.resume();
      done(up.statusCode);
    })
    .on("error", () => done(502))
    .end("{}");
const smtp = (done) =>
  net
    .connect(587, "smtp.mail.test")
    .on("connect", () => done(200))
    .on("error", () => done(502));

http
  .createServer((req, res) => {
    if (req.url === "/healthz") return res.end();
    (req.url === "/smtp" ? smtp : mail)((status) => res.writeHead(status).end());
  })
  .listen(Number(process.env.PORT), "127.0.0.1");
"#;

#[tokio::test]
async fn a_connection_past_the_proxy_is_refused_and_fails_the_test() {
    let dir = repo(MAIL, "");
    std::fs::write(dir.path().join("shop.mjs"), NODE_SHOP).unwrap();
    let python = "start = [\"python3\", \"app.py\"]\nruntime = \"python\"";
    let config = dir.path().join("spul.toml");
    let whole = std::fs::read_to_string(&config).unwrap();
    let node = "start = [\"node\", \"shop.mjs\"]\nruntime = \"node\"";
    std::fs::write(&config, whole.replacen(python, node, 1)).unwrap();
    let api = start(dir.path()).await.unwrap();
    assert_eq!(api.send("shop", "GET", "/mail").await["status"], 200);
    let received = |path: &str| {
        json!({"stream": "service", "process": "service:shop", "phase": "received",
               "path": path})
    };
    assert_eq!(api.once(received("/mail")).await["outcome"], "pass");
    assert_eq!(api.send("shop", "GET", "/smtp").await["status"], 502);
    let checked = api.once(received("/smtp")).await;
    assert_eq!(checked["outcome"], "fail");
    let detail = checked["detail"].as_str().unwrap();
    let named = "CONNECT tcp://smtp.mail.test:587";
    assert!(detail.contains(named), "{detail}");
    assert_eq!(api.end().await.outcome, RunOutcome::Fail);
    let refused = api.events(Stream::Network).into_iter();
    let refused: Vec<_> = refused.filter(|e| e.body["phase"] == "refused").collect();
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0].body["url"], "tcp://smtp.mail.test:587");
    assert_eq!(refused[0].origin.as_ref().unwrap().process, "service:shop");
}

#[tokio::test]
async fn a_service_without_a_probe_runs_and_is_declared() {
    let dir = repo(BOTH, "probe = false");
    let api = start(dir.path()).await.unwrap();
    let reply = api.send("shop", "POST", "/orders").await;
    assert_eq!(reply["body"], json!({"total": 40}));
    // It answers on real time, a second later, and settling waits for it.
    let reply = api.send("pricing", "GET", "/slow").await;
    assert_eq!(reply["outcome"], "answered");
    let run = api.end().await;
    assert_eq!(run.outcome, RunOutcome::Pass);
    assert_eq!(run.nondeterminism, ["service:pricing has no probe"]);
}

#[tokio::test]
async fn a_service_that_dies_fails_the_request_and_the_test_and_not_spul() {
    let dir = repo(BOTH, "");
    for way in ["/crash", "/crumble"] {
        let api = start(dir.path()).await.unwrap();
        let reply = api.send("pricing", "GET", way).await;
        assert_eq!(
            (&reply["outcome"], &reply["failure"]),
            (&json!("failed"), &json!("reset"))
        );
        let reply = api.send("pricing", "GET", "/healthz").await;
        assert_eq!(reply["failure"], "refused", "{way}");
        let reply = api.send("shop", "POST", "/orders").await;
        assert_eq!(reply["status"], 502);
        assert_eq!(api.end().await.outcome, RunOutcome::Fail);
    }
}

#[tokio::test]
async fn a_binary_body_is_read_through_a_handle() {
    let dir = repo(BOTH, "");
    let api = start(dir.path()).await.unwrap();
    let reply = api.send("pricing", "GET", "/binary").await;
    assert_eq!((reply.get("body"), reply.get("text")), (None, None));
    let handle = reply["handles"][0].clone();
    let read = call(&api.daemon, Method::HandleRead, json!({"handle": handle}))
        .await
        .unwrap();
    assert!(read.to_string().contains("response_body"), "{read:#}");
    api.end().await;
}

#[tokio::test]
async fn a_request_http_cannot_carry_or_that_sets_spuls_headers_is_invalid_params() {
    let dir = repo(BOTH, "");
    let api = start(dir.path()).await.unwrap();
    for request in [
        json!({"path": "/a b"}),
        json!({"path": "/", "headers": {"traceparent": "x"}}),
        json!({"path": "/", "headers": {"Host": "x"}}),
        json!({"path": "/", "headers": {"x y": "1"}}),
        json!({"path": "/", "headers": {"Content-Type": "text/plain"}, "body": {}}),
    ] {
        let mut params = json!({"service": "shop", "method": "POST"});
        params
            .as_object_mut()
            .unwrap()
            .extend(request.as_object().unwrap().clone());
        let error = api
            .call(Method::HttpSend, params.clone())
            .await
            .unwrap_err();
        assert_eq!(
            error.data.kind,
            ErrorKind::InvalidParams,
            "{params}: {error:?}"
        );
    }
    // Nothing was sent, so nothing was recorded.
    assert!(api.events(Stream::Action).is_empty());
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn a_session_that_cannot_run_its_slice_says_why() {
    let no_slice = repo("", "");
    let error = start(no_slice.path()).await.err().unwrap();
    assert_eq!(error.data.kind, ErrorKind::InvalidParams, "{error:?}");
    assert!(error.message.contains("slice"), "{}", error.message);

    let undeclared = repo("slice = \"nope\"", "");
    let error = start(undeclared.path()).await.err().unwrap();
    assert_eq!(error.data.kind, ErrorKind::ToolError);
    assert!(error.message.contains("nope"), "{}", error.message);

    let broken = repo(BOTH, "env = { PYTHONHOME = \"/nowhere\" }");
    let error = start(broken.path()).await.err().unwrap();
    assert_eq!(error.data.kind, ErrorKind::ToolError);
    assert!(error.message.contains("pricing"), "{}", error.message);
}

#[tokio::test]
async fn an_ended_session_leaves_its_ports_free_for_the_next() {
    let dir = repo(BOTH, "");
    for _ in 0..2 {
        let api = start(dir.path()).await.unwrap();
        api.send("shop", "POST", "/orders").await;
        assert_eq!(api.end().await.outcome, RunOutcome::Pass);
    }
}

#[tokio::test]
async fn two_runs_on_the_same_inputs_record_the_same_timeline() {
    let dir = repo(BOTH, "");
    let mut runs = Vec::new();
    for _ in 0..2 {
        let api = start(dir.path()).await.unwrap();
        api.send("shop", "POST", "/orders").await;
        api.send("pricing", "GET", "/slow").await;
        let params = json!({"ms": 5000});
        api.call(Method::ClockAdvance, params).await.unwrap();
        api.end().await;
        let run = api.store.run_info(&api.run).unwrap();
        let events = api.store.events(&api.run, &Query::default()).unwrap();
        runs.push((run, events));
    }
    let side = |i: usize| spul_diverge::Side {
        run: &runs[i].0,
        events: &runs[i].1,
    };
    let result = spul_diverge::compare(side(0), side(1));
    assert!(result.first.is_none(), "{result:?}");
}

#[tokio::test]
async fn a_service_that_dies_between_requests_fails_the_test_and_the_run_says_how() {
    let dir = repo(BOTH, "");
    for way in ["/doom", "/fade"] {
        let api = start(dir.path()).await.unwrap();
        let sent = api.send("pricing", "GET", way).await;
        assert_eq!(sent["outcome"], "answered");
        let params = json!({"ms": 5000});
        api.call(Method::ClockAdvance, params).await.unwrap();
        assert_eq!(api.end().await.outcome, RunOutcome::Fail, "{way}");
        let said = api.events(Stream::Log).pop().unwrap();
        assert_eq!(said.origin.unwrap().process, "service:pricing");
        let text = said.body["text"].as_str().unwrap();
        assert!(text.contains("exited") && text.contains('3'), "{text}");
    }
}

/// Passes over a test, once it is clear that this machine cannot run
/// Postgres.
fn cannot_run_postgres(e: &Error) {
    let cannot = ["no Postgres found", "run as root"];
    let cannot = cannot.iter().any(|why| e.message.contains(why));
    let required = std::env::var("SPUL_REQUIRE_POSTGRES").as_deref() == Ok("1");
    assert!(cannot && !required, "{}", e.message);
    eprintln!("skipped: {}", e.message);
}

#[tokio::test]
async fn a_service_runs_on_the_databases_its_projects_command_built() {
    let dir = repo(
        BOTH,
        "database = \"prices\"\n\n[databases.prices]\nengine = \"postgres\"\n\
         also = { QUEUE_DATABASE_URL = \"queue\" }\n\
         migrate = { command = [\"python3\", \"migrate.py\"], inputs = [\"migrate.py\"] }",
    );
    let tool = "import os\nassert os.environ['QUEUE_DATABASE_URL']\n\
                open('ran', 'a').write(os.environ['DATABASE_URL'][:8])\n";
    std::fs::write(dir.path().join("migrate.py"), tool).unwrap();
    let daemon = daemon(dir.path());
    let test = json!({"client": "none", "test": "@acme/shop::orders"});
    for _ in 0..2 {
        let new = match call(&daemon, Method::SessionNew, test.clone()).await {
            Ok(new) => new,
            Err(e) => return cannot_run_postgres(&e),
        };
        let session = json!({"session": new["session"]});
        let mut ask = json!({"service": "pricing", "method": "GET", "path": "/databases"});
        ask["session"] = new["session"].clone();
        let reply = call(&daemon, Method::HttpSend, ask).await.unwrap();
        let wanted = json!({"DATABASE_URL": "prices", "QUEUE_DATABASE_URL": "prices_queue"});
        assert_eq!(reply["body"], wanted);
        call(&daemon, Method::SessionEnd, session).await.unwrap();
    }
    // Built once for both.
    let ran = std::fs::read_to_string(dir.path().join("ran")).unwrap();
    assert_eq!(ran, "postgres");
}

#[tokio::test]
async fn a_command_that_builds_databases_reaches_no_other_host() {
    let dir = repo(
        BOTH,
        "database = \"prices\"\n\n[databases.prices]\nengine = \"postgres\"\n\
         migrate = { command = [\"python3\", \"migrate.py\"], inputs = [\"migrate.py\"] }",
    );
    // One that asks for news of itself does its work all the same.
    let ask = "import urllib.request\n\
               try: urllib.request.urlopen('https://news.test/latest')\n\
               except OSError: pass\n";
    let tool = dir.path().join("migrate.py");
    std::fs::write(&tool, ask).unwrap();
    match start(dir.path()).await {
        Ok(api) => assert_eq!(api.end().await.outcome, RunOutcome::Pass),
        Err(e) => {
            let cannot = ["no Postgres found", "run as root"];
            let cannot = cannot.iter().any(|why| e.message.contains(why));
            let required = std::env::var("SPUL_REQUIRE_POSTGRES").as_deref() == Ok("1");
            assert!(cannot && !required, "{}", e.message);
            return eprintln!("skipped: {}", e.message);
        }
    }
    std::fs::write(&tool, format!("{ask}raise SystemExit('no news')\n")).unwrap();
    let failed = start(dir.path()).await.err().unwrap().message;
    assert!(failed.contains("no news"), "{failed}");
    assert!(failed.contains("GET https://news.test/latest"), "{failed}");
}

#[tokio::test]
async fn a_timer_finds_the_database_at_the_time_it_is_due() {
    let bin = std::env::var_os("SPUL_POSTGRES_BIN").unwrap_or_default();
    let psql = Path::new(&bin).join("psql");
    let more = format!(
        "database = \"prices\"\nenv = {{ PSQL = '{}' }}\n\n[databases.prices]\n\
         engine = \"postgres\"\nmigrations = \"db\"",
        psql.display()
    );
    let dir = repo(BOTH, &more);
    std::fs::create_dir(dir.path().join("db")).unwrap();
    let api = match start(dir.path()).await {
        Ok(api) => api,
        Err(e) => return cannot_run_postgres(&e),
    };
    let reply = api.send("pricing", "GET", "/orders").await;
    assert_eq!(reply["outcome"], "pending", "{reply:#}");
    let began = api.call(Method::ClockNow, json!({})).await.unwrap();
    let due = began["wall_ms"].as_f64().unwrap() / 1000.0 + 1.0;
    // Past the timer: the clock stops there on its way.
    let further = json!({"ms": 5000});
    api.call(Method::ClockAdvance, further).await.unwrap();
    let answered = api.events(Stream::Network).pop().unwrap();
    let blob = answered.body["response_body"].as_str().unwrap().into();
    let answer = api.store.blob(&spul_timeline::Hash(blob)).unwrap();
    let answer: Value = serde_json::from_slice(&answer).unwrap();
    assert_eq!(answer, json!({"app": due, "database": due.to_string()}));
    api.end().await;
}

/// The shop queues a job in a file for each `/order/<id>`, and its worker
/// looks for one over and over on real time, as a queue's library does. The
/// job asks pricing something. `BEATS` gives the shop's processes timers of
/// their own: a heartbeat in the worker, a reminder for each order.
const QUEUE: &str = r#"
import asyncio, http.server, os, pathlib, sys, threading, urllib.request
from spul_probe import job

QUEUE = pathlib.Path("queue")
QUEUE.mkdir(exist_ok=True)
loop = asyncio.new_event_loop()
threading.Thread(target=loop.run_forever, daemon=True).start()

def beat():
    if "BEATS" in os.environ:
        loop.call_soon_threadsafe(loop.call_later, 30, print, "beat")

class Web(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args): pass
    def do_GET(self):
        if self.path.startswith("/order/"):
            id = self.path.split("/")[2]
            (QUEUE / (id + ".new")).touch()
            # Told first, or a quick worker could start it before it is queued.
            job("mail", "receipt", id).queued()
            (QUEUE / (id + ".new")).rename(QUEUE / id)
            # Last: a request that has set a timer and then says nothing for
            # a tenth of a second is taken to wait for it.
            beat()
        self.send_response(200)
        self.send_header("content-length", "0")
        self.end_headers()

def work():
    while True:
        threading.Event().wait(float(os.environ.get("EVERY", "0.4")))
        for file in sorted(QUEUE.glob("[0-9]")):
            if "LOSES" in os.environ:
                print("lost the queue", flush=True)
                os._exit(5)
            file.unlink()
            with job("mail", "receipt", file.name).run():
                # Work no probe sees; beside a timer set for it, it would
                # look like waiting.
                threading.Event().wait(0.3)
                path = os.environ.get("ASKS", "/up")
                urllib.request.urlopen(os.environ["SPUL_SERVICE_PRICING_URL"] + path).close()

if "PORT" in os.environ:
    http.server.ThreadingHTTPServer(("127.0.0.1", int(os.environ["PORT"])), Web).serve_forever()
beat()
loop.call_soon_threadsafe(pathlib.Path("beats").touch)
threading.Thread(target=work).start()
"#;

/// A repository whose shop queues jobs, and whose shop's table goes on with
/// `shop`.
fn queueing(shop: &str) -> tempfile::TempDir {
    let dir = repo(BOTH, "");
    let start = "start = [\"python3\", \"app.py\"]\nruntime = \"python\"";
    let queue = format!(
        "start = [\"python3\", \"queue_app.py\"]\nruntime = \"python\"\n\
         workers = [[\"python3\", \"queue_app.py\"]]\n{shop}"
    );
    std::fs::write(dir.path().join("queue_app.py"), QUEUE).unwrap();
    let toml = std::fs::read_to_string(dir.path().join("spul.toml")).unwrap();
    std::fs::write(
        dir.path().join("spul.toml"),
        toml.replacen(start, &queue, 1),
    )
    .unwrap();
    dir
}

/// The phases recorded of the shop's jobs.
fn job_steps(api: &Api) -> Vec<String> {
    let events = api.events(Stream::Service).into_iter();
    let steps = events.filter(|e| e.body["kind"] == "job");
    steps
        .map(|e| e.body["phase"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn a_request_settles_once_the_job_it_queued_has_run_in_a_worker() {
    let dir = queueing("");
    let api = start(dir.path()).await.unwrap();
    // A timer somewhere in the slice does not make the job look as if it
    // waits for the clock.
    api.send("pricing", "GET", "/remind").await;
    api.send("shop", "GET", "/order/1").await;
    assert_eq!(job_steps(&api), ["queued", "started", "finished"]);
    let asked = json!({"stream": "service", "process": "service:pricing", "path": "/up", "phase": "answered"});
    assert_eq!(api.once(asked).await["outcome"], "pass");
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn timers_of_the_worker_do_not_say_that_a_job_waits_for_the_clock() {
    let dir = queueing("env = { BEATS = \"1\", EVERY = \"1.5\" }");
    let api = start(dir.path()).await.unwrap();
    // The worker's heartbeat was set before the job came, as in one that
    // has run for a while.
    let beats = dir.path().join("beats");
    while !beats.exists() {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    api.send("shop", "GET", "/").await;
    api.send("shop", "GET", "/order/1").await;
    assert_eq!(job_steps(&api), ["queued", "started", "finished"]);
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn a_job_behind_one_that_waits_for_the_clock_waits_for_it_too() {
    let dir = queueing("env = { ASKS = \"/slow\" }");
    let api = start(dir.path()).await.unwrap();
    api.send("shop", "GET", "/order/1").await;
    api.send("shop", "GET", "/order/2").await;
    assert_eq!(job_steps(&api), ["queued", "started", "queued"]);
    // The second job then asks for a second of its own.
    for _ in 0..2 {
        api.call(Method::ClockAdvance, json!({"ms": 1000}))
            .await
            .unwrap();
    }
    let all = [
        "queued", "started", "queued", "finished", "started", "finished",
    ];
    assert_eq!(job_steps(&api), all);
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn a_job_whose_worker_has_gone_is_not_waited_for() {
    let dir = queueing("env = { LOSES = \"1\" }");
    let api = start(dir.path()).await.unwrap();
    let asked = std::time::Instant::now();
    let params = json!({"service": "shop", "method": "GET", "path": "/order/1"});
    let error = api.call(Method::HttpSend, params).await.unwrap_err();
    assert_eq!(error.data.kind, ErrorKind::NotIdle);
    for part in [
        "worker 1 of service shop exited",
        "lost the queue",
        "receipt",
    ] {
        assert!(error.message.contains(part), "{}", error.message);
    }
    assert!(asked.elapsed() < Duration::from_secs(20), "waited in vain");
    assert_eq!(api.end().await.outcome, RunOutcome::Fail);
}

/// The shop of the probe conformance suite, whose web server and worker share
/// pg-boss queues, on the Node.js probe.
fn shop_on_pg_boss() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let shop =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../probe/conformance/fixtures/pg-boss");
    std::fs::create_dir(dir.path().join("db")).unwrap();
    let tables = "CREATE TABLE orders (id serial PRIMARY KEY, email text NOT NULL,\n  \
                  receipt_sent boolean NOT NULL DEFAULT false);\n\
                  CREATE TABLE undelivered (email text);\n";
    std::fs::write(dir.path().join("db/001_orders.sql"), tables).unwrap();
    let toml = format!(
        r#"
[services.shop]
start = ["node", '{}']
workers = [["node", '{}']]
runtime = "node"
port = {}
database = "shop"

[databases.shop]
engine = "postgres"
migrations = "db"

[slices.shop]
services = ["shop"]

[world]
slice = "shop"
"#,
        shop.join("web.mjs").display(),
        shop.join("worker.mjs").display(),
        free_port(),
    );
    std::fs::write(dir.path().join("spul.toml"), toml).unwrap();
    dir
}

/// What the shop's queues did, such as `queued receipt`, and the time of each
/// in seconds since the first.
fn on_queues(api: &Api) -> Vec<(String, u64)> {
    let events = api.events(Stream::Service).into_iter();
    let steps: Vec<_> = events.filter(|e| e.body["kind"] == "job").collect();
    let began = steps.first().map_or(0, |e| e.t);
    let said = |e: &Event| {
        let word = |key: &str| e.body[key].as_str().unwrap().to_owned();
        format!("{} {}", word("phase"), word("queue"))
    };
    let steps = steps
        .iter()
        .map(|e| (said(e), (e.t - began) / 1_000_000_000));
    steps.collect()
}

impl Api {
    async fn post(&self, path: &str, body: Value) -> Value {
        let params = json!({"service": "shop", "method": "POST", "path": path, "body": body});
        self.call(Method::HttpSend, params).await.unwrap()["body"].clone()
    }
}

#[tokio::test]
async fn a_request_settles_once_its_pg_boss_job_has_run_in_a_worker() {
    let dir = shop_on_pg_boss();
    let api = match start(dir.path()).await {
        Ok(api) => api,
        Err(e) => return cannot_run_postgres(&e),
    };
    api.post("/orders", json!({"email": "ada@example.com"}))
        .await;
    let done = ["queued receipt", "started receipt", "finished receipt"];
    let steps = |api: &Api| on_queues(api).into_iter().map(|(step, _)| step);
    assert_eq!(steps(&api).collect::<Vec<_>>(), done);
    // Tried again at once, and given up.
    api.post("/orders", json!({"email": "bounces@example.com"}))
        .await;
    let last = steps(&api).next_back().unwrap();
    assert_eq!(last, "finished undelivered");
    // One that was never sent is not waited for.
    let before = steps(&api).count();
    let declined = json!({"email": "ada@example.com", "declined": true});
    let refused = api.post("/orders", declined).await;
    assert!(
        refused.to_string().contains("the card was declined"),
        "{refused}"
    );
    assert_eq!(steps(&api).count(), before);
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn a_pg_boss_job_queued_again_by_its_id_is_waited_for_again() {
    let dir = shop_on_pg_boss();
    let api = match start(dir.path()).await {
        Ok(api) => api,
        Err(e) => return cannot_run_postgres(&e),
    };
    // The web server hears nothing of the first run, which was a worker's.
    let done = ["queued receipt", "started receipt", "finished receipt"];
    let copy = json!({"id": "5b2b8a3e-51c1-4f8e-9d0a-0c6d5f1f7a11", "email": "ada@example.com"});
    for times in 1..=3 {
        api.post("/receipts/copy", copy.clone()).await;
        let steps = on_queues(&api).into_iter().map(|(step, _)| step);
        assert_eq!(steps.collect::<Vec<_>>(), done.repeat(times));
    }
    // pg-boss takes no second job of an id that it still has.
    let kept = json!({"id": copy["id"], "email": "ada@example.com", "keep": true});
    api.post("/receipts/copy", kept).await;
    assert_eq!(on_queues(&api).len(), done.len() * 3);
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn a_pg_boss_job_refused_as_it_waits_for_later_holds_nothing_up() {
    let dir = shop_on_pg_boss();
    let api = match start(dir.path()).await {
        Ok(api) => api,
        Err(e) => return cannot_run_postgres(&e),
    };
    let steps = |api: &Api| on_queues(api).into_iter().map(|(step, _)| step);
    // It has failed in the worker, and is tried again in ten minutes.
    let failed = json!({"id": "5b2b8a3e-51c1-4f8e-9d0a-0c6d5f1f7a12", "email": "ada@example.com"});
    // It is for later from the start.
    let later = json!({"id": "5b2b8a3e-51c1-4f8e-9d0a-0c6d5f1f7a13", "email": "ada@example.com", "hours": 1});
    for reminder in [failed, later] {
        let job = api.post("/reminders/once", reminder.clone()).await["job"].clone();
        assert_eq!(job, reminder["id"]);
        let before = steps(&api).count();
        let refused = api.post("/reminders/once", reminder).await;
        assert_eq!(refused, json!({ "job": null }));
        assert_eq!(steps(&api).count(), before);
    }
    let pair = json!({"id": "5b2b8a3e-51c1-4f8e-9d0a-0c6d5f1f7a12", "email": "ada@example.com"});
    let refused = api.post("/reminders/pair", pair).await;
    assert!(refused["error"].is_string(), "{refused}");
    // Each runs when it is due: the last a second time, ten minutes on.
    let params = json!({"ms": 7_200_000});
    api.call(Method::ClockAdvance, params).await.unwrap();
    let started = steps(&api).filter(|step| step == "started reminder");
    assert_eq!(started.count(), 4);
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn two_runs_with_pg_boss_jobs_record_the_same_timeline() {
    let dir = shop_on_pg_boss();
    let mut runs = Vec::new();
    for _ in 0..2 {
        let api = match start(dir.path()).await {
            Ok(api) => api,
            Err(e) => return cannot_run_postgres(&e),
        };
        for email in ["ada@example.com", "bounces@example.com"] {
            api.post("/orders", json!({ "email": email })).await;
        }
        let ada = json!({"email": "ada@example.com", "hours": 1});
        api.post("/reminders", ada).await;
        let params = json!({"ms": 7_200_000});
        api.call(Method::ClockAdvance, params).await.unwrap();
        api.end().await;
        let run = api.store.run_info(&api.run).unwrap();
        let events = api.store.events(&api.run, &Query::default()).unwrap();
        runs.push((run, events));
    }
    let side = |i: usize| spul_diverge::Side {
        run: &runs[i].0,
        events: &runs[i].1,
    };
    let result = spul_diverge::compare(side(0), side(1));
    assert!(result.first.is_none(), "{result:?}");
}

#[tokio::test]
async fn a_pg_boss_job_for_later_runs_when_the_clock_gets_there() {
    let dir = shop_on_pg_boss();
    let api = match start(dir.path()).await {
        Ok(api) => api,
        Err(e) => return cannot_run_postgres(&e),
    };
    let hour = 3_600_000;
    let ada = |hours: u32| json!({"email": "ada@example.com", "hours": hours});
    let sent = api.post("/reminders", ada(2)).await;
    let clock = api.call(Method::ClockNow, json!({})).await.unwrap();
    let due = clock["next_due"].as_u64().unwrap() - clock["t"].as_u64().unwrap();
    assert_eq!(due / 1_000_000_000, 7200, "{clock:#}");
    let advance = |ms: u64| api.call(Method::ClockAdvance, json!({"ms": ms}));
    advance(hour).await.unwrap();
    assert_eq!(on_queues(&api).len(), 1);
    // The worker's mail server is down: it tries again ten minutes later.
    advance(2 * hour).await.unwrap();
    let step = |step: &str, at: u64| (format!("{step} reminder"), at);
    let twice = [
        step("queued", 0),
        step("started", 7200),
        step("failed", 7200),
        step("queued", 7200),
        step("started", 7800),
        step("failed", 7800),
    ];
    assert_eq!(on_queues(&api), twice);
    // Cancelled, one is no reason to stop the clock.
    assert!(sent["job"].is_string());
    let sent = api.post("/reminders", ada(2)).await;
    api.post("/reminders/cancel", sent).await;
    let clock = api.call(Method::ClockNow, json!({})).await.unwrap();
    assert!(clock["next_due"].is_null(), "{clock:#}");
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

/// A shop whose jobs are in Redis, through BullMQ, and whose orders are in
/// Postgres. It and its worker know nothing of Spul.
fn shop_on_bullmq() -> tempfile::TempDir {
    let dir = shop_on_pg_boss();
    let shop =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../probe/conformance/fixtures/bullmq");
    let toml = std::fs::read_to_string(dir.path().join("spul.toml")).unwrap();
    let toml = toml
        .replace("database = \"shop\"", "database = \"jobs\"")
        .replace(
            "[databases.shop]\nengine = \"postgres\"\nmigrations = \"db\"",
            "[databases.jobs]\nengine = \"redis\"",
        )
        .replace("fixtures/pg-boss", "fixtures/bullmq");
    assert!(
        toml.contains(&*shop.join("web.mjs").to_string_lossy()),
        "{toml}"
    );
    std::fs::write(dir.path().join("spul.toml"), toml).unwrap();
    dir
}

/// Passes over a test, once it is clear that this machine has no Redis.
fn cannot_run_redis(e: &Error) {
    let required = std::env::var("SPUL_REQUIRE_REDIS").as_deref() == Ok("1");
    let cannot = e.message.contains("no Redis found");
    assert!(cannot && !required, "{}", e.message);
    eprintln!("skipped: {}", e.message);
}

#[tokio::test]
async fn a_bullmq_job_runs_before_its_request_settles_or_when_the_clock_gets_there() {
    let dir = shop_on_bullmq();
    let api = match start(dir.path()).await {
        Ok(api) => api,
        Err(e) => return cannot_run_redis(&e),
    };
    let done = |step: &str| (format!("{step} mail"), 0);
    let now = [done("queued"), done("started"), done("finished")];
    let ada = json!({"email": "ada@example.com"});
    let first = api.post("/orders", ada.clone()).await;
    assert_eq!(on_queues(&api), now);

    let later = json!({"email": "ada@example.com", "hours": 2});
    api.post("/reminders", later).await;
    assert_eq!(on_queues(&api).len(), 4);
    let clock = api.call(Method::ClockNow, json!({})).await.unwrap();
    let due = clock["next_due"].as_u64().unwrap() - clock["t"].as_u64().unwrap();
    assert_eq!(due / 1_000_000_000, 7200, "{clock:#}");
    let params = json!({"ms": 3 * 3_600_000});
    api.call(Method::ClockAdvance, params).await.unwrap();
    let step = |step: &str, at: u64| (format!("{step} mail"), at);
    let then = [
        step("queued", 0),
        step("started", 7200),
        step("finished", 7200),
    ];
    assert_eq!(on_queues(&api)[3..], then);

    // Another session has a server of its own, which is empty: its first job
    // is the first there is.
    let dir = shop_on_bullmq();
    let other = start(dir.path()).await.unwrap();
    assert_eq!(other.post("/orders", ada).await, first);
    assert_eq!(other.end().await.outcome, RunOutcome::Pass);
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn a_bullmq_job_is_recorded_queued_first_when_its_worker_is_quicker() {
    let dir = shop_on_bullmq();
    let api = match start(dir.path()).await {
        Ok(api) => api,
        Err(e) => return cannot_run_redis(&e),
    };
    // What each job did, by its queue and its id.
    let jobs = || {
        let mut jobs = std::collections::BTreeMap::<String, Vec<String>>::new();
        for e in api.events(Stream::Service) {
            if e.body["kind"] == "job" {
                let word = |key: &str| e.body[key].as_str().unwrap().to_owned();
                let job = format!("{} {}", word("queue"), word("id"));
                jobs.entry(job).or_default().push(word("phase"));
            }
        }
        jobs
    };
    let done = ["queued", "started", "finished"];
    let ada = json!({"email": "ada@example.com"});
    api.post("/orders/slow", ada).await;
    let both = json!({"emails": ["ada@example.com", "bob@example.com"]});
    api.post("/newsletters/slow", both).await;
    // Those below another job, which is queued once they are done.
    let parts = json!({"parts": ["cup", "saucer"]});
    api.post("/packages/slow", parts).await;
    let all = jobs();
    assert_eq!(all.len(), 6, "{all:?}");
    assert!(all.values().all(|steps| *steps == done), "{all:?}");
    // One that failed and was tried again before the shop heard its id.
    let failed = json!({"email": "bounces@example.com"});
    let failed = api.post("/orders/slow", failed).await;
    let job = format!("mail {}", failed["job"].as_str().unwrap());
    let twice = ["queued", "started", "failed"].repeat(2);
    assert_eq!(jobs()[&job], twice);
    // One that failed, tried again by hand.
    let failed = json!({"email": "bounces@example.com"});
    let failed = api.post("/orders", failed).await;
    let job = format!("mail {}", failed["job"].as_str().unwrap());
    let before = jobs()[&job].len();
    api.post("/failures/retry/slow", failed).await;
    assert_eq!(jobs()[&job][before..], ["queued", "started", "failed"]);
    // One that has an id of the shop's own, and ran before.
    for times in 1..=2 {
        api.post("/payments/slow", json!({"order": 1})).await;
        assert_eq!(jobs()["mail payment-1"], done.repeat(times));
    }
    // One for later, that is wanted now.
    let later = json!({"email": "ada@example.com", "hours": 1});
    let later = api.post("/reminders", later).await;
    api.post("/reminders/now/slow", later).await;
    let steps = &jobs()["mail reminder-ada@example.com"];
    assert_eq!(steps[..2], ["queued", "cancelled"]);
    assert_eq!(steps[2..], done);
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn a_shops_own_commands_to_redis_are_recorded_and_wait_by_the_clock() {
    let dir = shop_on_bullmq();
    let config = dir.path().join("spul.toml");
    let toml = std::fs::read_to_string(&config).unwrap();
    let toml = toml
        .replace("fixtures/bullmq", "fixtures/redis")
        .replace("web.mjs", "ioredis.mjs");
    let toml: Vec<&str> = toml.lines().filter(|l| !l.contains("workers")).collect();
    std::fs::write(&config, toml.join("\n")).unwrap();
    let mut runs = Vec::new();
    for _ in 0..2 {
        let api = match start(dir.path()).await {
            Ok(api) => api,
            Err(e) => return cannot_run_redis(&e),
        };
        api.post("/carts", json!({"cart": 1, "items": {"cup": 2}}))
            .await;
        api.post("/checkout", json!({"cart": 1})).await;
        api.post("/parcels/wait", json!({"seconds": 90})).await;
        let params = json!({"ms": 90_000});
        api.call(Method::ClockAdvance, params).await.unwrap();
        let events = api.events(Stream::Service);
        let asked = events.iter().filter(|e| e.body["kind"] == "query");
        let asked: Vec<_> = asked
            .map(|e| {
                let [database, statement] = ["database", "statement"].map(|it| &e.body[it]);
                format!("{database} {statement} {}", e.body["rows"]).replace('"', "")
            })
            .collect();
        let wanted = [
            "jobs HSET cart:1 1",
            "jobs HGETALL cart:1 2",
            "jobs WATCH cart:1 1",
            "jobs RPUSH orders 1",
            "jobs DEL cart:1 1",
            "jobs BLPOP parcels 0",
        ];
        assert_eq!(asked, wanted);
        assert_eq!(api.end().await.outcome, RunOutcome::Pass);
        let run = api.store.run_info(&api.run).unwrap();
        runs.push((run, api.store.events(&api.run, &Query::default()).unwrap()));
    }
    let side = |i: usize| spul_diverge::Side {
        run: &runs[i].0,
        events: &runs[i].1,
    };
    let result = spul_diverge::compare(side(0), side(1));
    assert!(result.first.is_none(), "{result:?}");
}

/// A small Ruby shop whose receipts are sent by Sidekiq, neither of which
/// knows of Spul. Sending one takes real time, in another program.
const SIDEKIQ_JOBS: &str = r##"
require "sidekiq"

class Receipt
  include Sidekiq::Job
  sidekiq_retry_in { 3600 }

  def perform(email)
    system("sleep", "0.5", exception: true)
    raise "mailbox full" if email == "full" && Sidekiq.redis { |redis| redis.call("INCR", "tries") } == 1

    Sidekiq.redis { |redis| redis.call("RPUSH", "sent", email) }
  end
end
"##;

const SIDEKIQ_SHOP: &str = r##"
require "puma"
require "puma/server"
require_relative "jobs"

PAGE = <<~HTML
  <!doctype html><title>Shop</title>
  <button onclick="ask('POST', '/orders/ada')">Order</button>
  <button onclick="ask('POST', '/orders/full')">Order to a full mailbox</button>
  <button onclick="ask('POST', '/reminders/bo')">Remind me</button>
  <button onclick="ask('GET', '/sent')">Look</button><p id="said"></p>
  <script>
  const ask = async (method, path) => {
    document.getElementById("said").textContent = await (await fetch(path, { method })).text();
  };
  </script>
HTML

app = lambda do |env|
  _, what, who = env["PATH_INFO"].split("/")
  said =
    case what
    when "orders" then Receipt.perform_async(who) && "Taken at once: #{who}"
    when "reminders" then Receipt.perform_in(6 * 3600, who) && "Kept until later: #{who}"
    when "sent" then "Sent at last: #{Sidekiq.redis { |redis| redis.call("LRANGE", "sent", 0, -1) }.join(" ")}"
    end
  [200, { "content-type" => what ? "text/plain" : "text/html" }, [said || PAGE]]
end
server = Puma::Server.new(app)
server.add_tcp_listener("127.0.0.1", Integer(ENV.fetch("PORT")))
server.run.join
"##;

/// The Ruby to run, or `None` where it or the gems of the probe's own tests
/// are missing.
fn ruby_with_sidekiq(gemfile: &Path) -> Option<String> {
    let ruby = std::env::var("SPUL_RUBY").unwrap_or_else(|_| "ruby".into());
    let has = "require 'bundler/setup'; exit((RUBY_VERSION.split('.').first(2).map(&:to_i) <=> [3, 3]) >= 0)";
    let found = std::process::Command::new(&ruby)
        .args(["-e", has])
        .env("BUNDLE_GEMFILE", gemfile)
        .output();
    if found.is_ok_and(|o| o.status.success()) {
        return Some(ruby);
    }
    let required = std::env::var("SPUL_REQUIRE_RUBY").as_deref() == Ok("1");
    assert!(!required, "{ruby} lacks the gems of {}", gemfile.display());
    eprintln!("skipped: {ruby} lacks the gems of {}", gemfile.display());
    None
}

#[tokio::test]
async fn a_tap_settles_once_its_sidekiq_job_has_run_and_later_ones_wait_for_the_clock() {
    let gemfile = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../probe/ruby/Gemfile");
    let Some(ruby) = ruby_with_sidekiq(&gemfile) else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("jobs.rb"), SIDEKIQ_JOBS).unwrap();
    std::fs::write(dir.path().join("web.rb"), SIDEKIQ_SHOP).unwrap();
    let port = free_port();
    let toml = format!(
        r#"
[services.shop]
start = ['{ruby}', "-rbundler/setup", "web.rb"]
workers = [['{ruby}', "-S", "bundle", "exec", "sidekiq", "-r", "./jobs.rb", "-c", "2"]]
runtime = "ruby"
port = {port}
database = "jobs"
env = {{ BUNDLE_GEMFILE = '{gemfile}' }}

[databases.jobs]
engine = "redis"

[slices.shop]
services = ["shop"]

[world]
slice = "shop"
"#,
        gemfile = gemfile.display()
    );
    std::fs::write(dir.path().join("spul.toml"), toml).unwrap();
    match start(dir.path()).await {
        Ok(api) => api.end().await,
        Err(e) => return cannot_run_redis(&e),
    };
    let hours = 3_600_000;
    let mut runs = Vec::new();
    for _ in 0..2 {
        let Some(api) = behind(dir.path()).await else {
            return;
        };
        let steps = |from: usize| -> Vec<String> {
            let steps = on_queues(&api).into_iter().skip(from);
            steps
                .map(|(step, at)| format!("{step} {}h", at / 3600))
                .collect()
        };
        api.tap("Order").await;
        let ran = [
            "queued default 0h",
            "started default 0h",
            "finished default 0h",
        ];
        assert_eq!(steps(0), ran);
        api.tap("Remind me").await;
        assert_eq!(steps(3), ["queued default 0h"]);
        api.tap("Order to a full mailbox").await;
        let failed = [
            "queued default 0h",
            "started default 0h",
            "failed default 0h",
            "queued default 0h",
        ];
        assert_eq!(steps(4), failed);
        api.tap("Look").await;
        assert_eq!(api.says().await, ["Sent at last: ada"]);

        api.advance(2 * hours).await;
        assert_eq!(steps(8), ["started default 1h", "finished default 1h"]);
        api.advance(3 * hours).await;
        assert_eq!(steps(10), Vec::<String>::new(), "not yet");
        api.advance(hours).await;
        assert_eq!(steps(10), ["started default 6h", "finished default 6h"]);
        api.tap("Look").await;
        assert_eq!(api.says().await, ["Sent at last: ada full bo"]);

        // All of a job in the trace of the tap that led to it.
        let jobs = api.events(Stream::Service).into_iter();
        let jobs: Vec<_> = jobs.filter(|e| e.body["kind"] == "job").collect();
        let trace =
            |at: usize| serde_json::to_value(&jobs[at]).unwrap()["origin"]["trace_id"].clone();
        assert!(trace(0).is_string());
        for taps in [&[0, 1, 2][..], &[3, 10, 11], &[4, 5, 6, 7, 8, 9]] {
            assert!(taps.iter().all(|&at| trace(at) == trace(taps[0])));
        }
        let run = api.end().await;
        assert_eq!(run.outcome, RunOutcome::Pass);
        assert_eq!(run.nondeterminism, Vec::<String>::new());
        runs.push((run, api.store.events(&api.run, &Query::default()).unwrap()));
    }
    let side = |i: usize| spul_diverge::Side {
        run: &runs[i].0,
        events: &runs[i].1,
    };
    let result = spul_diverge::compare(side(0), side(1));
    assert!(result.first.is_none(), "{result:?}");
}

#[tokio::test]
async fn a_service_has_databases_on_postgres_and_redis_at_once() {
    let bin = std::env::var_os("SPUL_POSTGRES_BIN").unwrap_or_default();
    let psql = Path::new(&bin).join("psql");
    let psql = psql.display();
    let dir = repo(
        BOTH,
        &format!(
            "database = [\"orders\", \"queue\"]\nenv = {{ PSQL = '{psql}' }}\n\n\
             [databases.orders]\nengine = \"postgres\"\nmigrations = \"db\"\n\n\
             [databases.queue]\nengine = \"redis\"\nvariable = \"QUEUE_URL\""
        ),
    );
    std::fs::create_dir(dir.path().join("db")).unwrap();
    let api = match start(dir.path()).await {
        Ok(api) => api,
        Err(e) if e.message.contains("no Redis found") => return cannot_run_redis(&e),
        Err(e) => return cannot_run_postgres(&e),
    };
    let reply = api.send("pricing", "GET", "/ping").await;
    assert_eq!(reply["body"], json!({"orders": "1", "queue": "+PONG"}));
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn a_service_has_two_mongodb_databases_on_a_virtual_clock_or_in_real_time() {
    let databases = "database = [\"shop\", \"stock\"]\n\n\
                     [databases.shop]\nengine = \"mongodb\"\nvariable = \"SHOP_DATABASE_URL\"\n\n\
                     [databases.stock]\nengine = \"mongodb\"\nvariable = \"STOCK_DATABASE_URL\"";
    for (clock, expires) in [("", false), ("\nclock = { mode = \"real\" }", true)] {
        let dir = repo(&format!("{BOTH}{clock}"), databases);
        let api = match start(dir.path()).await {
            Ok(api) => api,
            Err(e) => {
                let required = std::env::var("SPUL_REQUIRE_MONGODB").as_deref() == Ok("1");
                let cannot = e.message.contains("no MongoDB found");
                assert!(cannot && !required, "{}", e.message);
                return eprintln!("skipped: {}", e.message);
            }
        };
        let reply = api.send("pricing", "GET", "/databases").await;
        let wanted = json!({"SHOP_DATABASE_URL": "shop", "STOCK_DATABASE_URL": "stock"});
        assert_eq!(reply["body"], wanted);
        let reply = api.send("pricing", "GET", "/expires").await;
        assert_eq!(reply["body"], json!({"expires": expires}));
        assert_eq!(api.end().await.outcome, RunOutcome::Pass);
    }
}

#[tokio::test]
async fn two_runs_with_bullmq_jobs_record_the_same_timeline() {
    let dir = shop_on_bullmq();
    let mut runs = Vec::new();
    for _ in 0..2 {
        let api = match start(dir.path()).await {
            Ok(api) => api,
            Err(e) => return cannot_run_redis(&e),
        };
        for email in ["ada@example.com", "bounces@example.com"] {
            api.post("/orders", json!({ "email": email })).await;
        }
        api.post("/packages", json!({"parts": ["cup", "saucer"]}))
            .await;
        let ada = json!({"email": "ada@example.com", "hours": 1});
        api.post("/reminders", ada).await;
        let params = json!({"ms": 7_200_000});
        api.call(Method::ClockAdvance, params).await.unwrap();
        assert_eq!(api.end().await.outcome, RunOutcome::Pass);
        let run = api.store.run_info(&api.run).unwrap();
        let events = api.store.events(&api.run, &Query::default()).unwrap();
        runs.push((run, events));
    }
    let side = |i: usize| spul_diverge::Side {
        run: &runs[i].0,
        events: &runs[i].1,
    };
    let result = spul_diverge::compare(side(0), side(1));
    assert!(result.first.is_none(), "{result:?}");
}

/// A shop that asks a queue of pricing's for messages all the while, which
/// holds each request for 20 seconds, and does work that no probe reports.
const ASKS_A_QUEUE: &str = r#"
import { execFile } from "node:child_process";
import http from "node:http";

http.createServer((req, res) => {
  if (req.url === "/queue") return setTimeout(() => res.end("[]"), 20_000);
  if (req.url === "/work") return execFile("sleep", ["0.5"], () => res.end("done"));
  if (req.url === "/wait") return setTimeout(() => res.end("waited"), 1_000);
  res.end("{}");
}).listen(Number(process.env.PORT));

const pricing = process.env.SPUL_SERVICE_PRICING_URL;
if (process.env.SPUL_SERVICE === "shop") {
  // The two start together.
  while (!(await fetch(`${pricing}/healthz`).catch(() => {}))) await new Promise(setImmediate);
  for (;;) await (await fetch(`${pricing}/queue`)).text();
}
"#;

#[tokio::test]
async fn a_request_is_waited_for_beside_one_that_waits_for_the_clock_all_the_while() {
    let polls = "[[world.polls]]\nurl = \"http://pricing/queue\"";
    for declared in ["", polls] {
        let dir = repo(&format!("{TIMED}\n{declared}"), "");
        let config = dir.path().join("spul.toml");
        let node = std::fs::read_to_string(&config)
            .unwrap()
            .replace("\"python3\", \"app.py\"", "\"node\", \"app.mjs\"")
            .replace("runtime = \"python\"", "runtime = \"node\"");
        std::fs::write(config, node).unwrap();
        std::fs::write(dir.path().join("app.mjs"), ASKS_A_QUEUE).unwrap();
        let api = start(dir.path()).await.unwrap();
        for _ in 0..2 {
            let reply = api.send("shop", "GET", "/work").await;
            assert_eq!(reply["outcome"], "answered", "{declared}: {reply}");
            api.call(Method::ClockAdvance, json!({"ms": 30_000}))
                .await
                .unwrap();
        }
        let waits = api.send("shop", "GET", "/wait").await;
        assert_eq!(waits["outcome"], "pending", "{declared}: {waits}");
        assert_eq!(api.end().await.outcome, RunOutcome::Pass);
    }
}

/// What pricing's worker does: tells the shop that it is up, then asks it
/// something a second later on its own clock, or ends if it is told to.
const WORKER: &str = r#"
import asyncio, os, sys, urllib.request

def ask(path):
    urllib.request.urlopen(os.environ["SPUL_SERVICE_SHOP_URL"] + path).close()

async def work():
    later = asyncio.create_task(asyncio.sleep(1))
    await asyncio.sleep(0)
    ask("/count")
    await later
    if "ENDS" in os.environ:
        print("no such queue", flush=True)
        os._exit(4)
    ask("/up")
    await asyncio.Event().wait()

if "PORT" in os.environ or "FAILS" in os.environ:
    sys.exit("the queue is not there")
asyncio.run(work())
"#;

/// A small Django site whose receipts are sent by Celery, neither of which
/// knows of Spul. Sending one takes real time, in another program.
const DJANGO: &str = r#"
import os, subprocess, sys
from celery import Celery
from celery.schedules import crontab
from django.http import HttpResponse
from django.urls import path

DEBUG, SECRET_KEY, ALLOWED_HOSTS, ROOT_URLCONF, USE_TZ = True, "x", ["*"], "site_app", True

app = Celery("shop", broker=os.environ["REDIS_URL"], backend=os.environ["REDIS_URL"])
app.conf.beat_schedule = {"report": {"task": "report", "schedule": crontab(hour=4, minute=0)}}
sent = app.backend.client

@app.task(name="report")
def report():
    sent.rpush("sent", "report")

@app.task(name="receipt", bind=True)
def receipt(self, email):
    subprocess.run([sys.executable, "-SE", "-c", "import time; time.sleep(0.5)"], check=True)
    if email.startswith("full") and not self.request.retries:
        raise self.retry(countdown=6 * 3600)
    sent.rpush("sent", email)

PAGE = """<!doctype html><title>Shop</title>
<button onclick="order('ada')">Order</button>
<button onclick="order('full')">Order to a full mailbox</button>
<button onclick="look()">Look</button><p id="said"></p>
<script>
const say = async (answer) => { document.getElementById("said").textContent = await (await answer).text(); };
const order = (who) => say(fetch("/orders/" + who, { method: "POST" }));
const look = () => say(fetch("/sent"));
</script>"""

def order(request, who):
    receipt.delay(who)
    return HttpResponse("Taken at once: " + who)

def look(request):
    return HttpResponse("Sent at last: " + b" ".join(sent.lrange("sent", 0, -1)).decode())

urlpatterns = [
    path("", lambda request: HttpResponse(PAGE)),
    path("orders/<who>", order),
    path("sent", look),
]
"#;

/// The Python of the probe's own environment, or `None` where it has no
/// Celery, as on Windows, which Celery does not support.
fn python_with_celery() -> Option<String> {
    let python = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../probe/python/.venv/bin/python");
    let found = std::process::Command::new(&python)
        .args(["-c", "import celery, django, redis"])
        .output();
    if found.is_ok_and(|o| o.status.success()) {
        return Some(python.display().to_string());
    }
    let required = std::env::var("SPUL_REQUIRE_CELERY").as_deref() == Ok("1");
    assert!(!required, "{} has no Celery", python.display());
    eprintln!("skipped: {} has no Celery", python.display());
    None
}

/// That site with these Celery commands beside it, or `None` where there is
/// no Celery.
fn django_with(commands: &[&str]) -> Option<tempfile::TempDir> {
    let python = python_with_celery()?;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("site_app.py"), DJANGO).unwrap();
    let port = free_port();
    let celery = |command: &&str| {
        let args: String = command.split(' ').map(|a| format!(", \"{a}\"")).collect();
        format!("['{python}', \"-m\", \"celery\", \"-A\", \"site_app\"{args}]")
    };
    let workers: Vec<_> = commands.iter().map(celery).collect();
    let toml = format!(
        r#"
[services.shop]
start = ['{python}', "-m", "django", "runserver", "--noreload", "127.0.0.1:{port}"]
workers = [{}]
runtime = "python"
port = {port}
database = "jobs"
env = {{ DJANGO_SETTINGS_MODULE = "site_app" }}

[databases.jobs]
engine = "redis"

[slices.shop]
services = ["shop"]

[world]
slice = "shop"
"#,
        workers.join(", ")
    );
    std::fs::write(dir.path().join("spul.toml"), toml).unwrap();
    Some(dir)
}

#[tokio::test]
async fn a_tap_settles_once_its_celery_task_has_run_and_a_retry_waits_for_the_clock() {
    let Some(dir) = django_with(&["worker --concurrency=2"]) else {
        return;
    };
    match start(dir.path()).await {
        Ok(api) => api.end().await,
        Err(e) => return cannot_run_redis(&e),
    };
    let Some(api) = behind(dir.path()).await else {
        return;
    };
    let step = |step: &str, at: u64| (format!("{step} celery"), at);
    api.tap("Order").await;
    let now = [step("queued", 0), step("started", 0), step("finished", 0)];
    assert_eq!(on_queues(&api), now);

    api.tap("Order to a full mailbox").await;
    let failed = [
        step("queued", 0),
        step("started", 0),
        step("failed", 0),
        step("queued", 0),
    ];
    assert_eq!(on_queues(&api)[3..], failed);
    api.tap("Look").await;
    assert_eq!(api.says().await, ["Sent at last: ada"]);
    let hours = 3_600_000;
    api.advance(5 * hours).await;
    assert_eq!(on_queues(&api).len(), 7, "not yet");
    api.advance(hours).await;
    let again = [step("started", 21_600), step("finished", 21_600)];
    assert_eq!(on_queues(&api)[7..], again);
    api.tap("Look").await;
    assert_eq!(api.says().await, ["Sent at last: ada full"]);

    // All of it in the trace of the tap that led to it.
    let jobs = api.events(Stream::Service).into_iter();
    let jobs: Vec<_> = jobs.filter(|e| e.body["kind"] == "job").collect();
    let trace = |e: &Event| serde_json::to_value(e).unwrap()["origin"]["trace_id"].clone();
    assert!(trace(&jobs[0]).is_string());
    assert!(jobs[..3].iter().all(|e| trace(e) == trace(&jobs[0])));
    assert!(jobs[3..].iter().all(|e| trace(e) == trace(&jobs[3])));
    let run = api.end().await;
    assert_eq!(run.outcome, RunOutcome::Pass);
    assert_eq!(run.nondeterminism, Vec::<String>::new());
}

#[tokio::test]
async fn a_task_of_celery_s_schedule_runs_in_the_move_of_the_clock_that_passes_its_time() {
    let Some(dir) = django_with(&["worker --concurrency=2", "beat"]) else {
        return;
    };
    let mut runs = Vec::new();
    for _ in 0..2 {
        let api = match start(dir.path()).await {
            Ok(api) => api,
            Err(e) => return cannot_run_redis(&e),
        };
        let clock = api.call(Method::ClockNow, json!({})).await.unwrap();
        assert!(clock["next_due"].is_null(), "{clock:#}");
        let hours = 3_600_000;
        // The world begins at midnight.
        api.advance(3 * hours).await;
        assert_eq!(on_queues(&api), []);
        api.advance(2 * hours).await;
        assert_eq!(on_queues(&api).len(), 3, "it has run by now");
        api.advance(24 * hours).await;
        let day = 24 * 3600;
        let step = |step: &str, at: u64| (format!("{step} celery"), at);
        let nightly = |at| {
            [
                step("finished", at),
                step("queued", at),
                step("started", at),
            ]
        };
        // Beat and the worker each say what they did, over connections of
        // their own, so either can be heard first.
        let mut steps = on_queues(&api);
        steps.sort_by_key(|(step, at)| (*at, step.clone()));
        assert_eq!(steps, [nightly(0), nightly(day)].concat());
        let run = api.end().await;
        assert_eq!(run.outcome, RunOutcome::Pass);
        runs.push((run.clone(), api.events(Stream::Service)));
    }
    let side = |i: usize| spul_diverge::Side {
        run: &runs[i].0,
        events: &runs[i].1,
    };
    let result = spul_diverge::compare(side(0), side(1));
    assert!(result.first.is_none(), "{result:?}");
}

/// A repository whose pricing service has a worker, and a table that goes on
/// with `pricing`.
fn with_worker(pricing: &str) -> tempfile::TempDir {
    let dir = repo(
        BOTH,
        &format!("workers = [[\"python3\", \"worker.py\"]]\n{pricing}"),
    );
    std::fs::write(dir.path().join("worker.py"), WORKER).unwrap();
    dir
}

/// Waits until the services and workers have made this many calls that were
/// answered. A session does not wait for a worker's own code to run.
async fn answered(api: &Api, calls: usize) {
    let done = || {
        let events = api.events(Stream::Network).into_iter();
        events.filter(|e| e.body["phase"] == "response").count()
    };
    let all = async {
        while done() < calls {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let all = tokio::time::timeout(Duration::from_secs(30), all);
    all.await.expect("the calls are answered");
}

#[tokio::test]
async fn a_worker_runs_beside_its_service_on_the_worlds_clock() {
    let dir = with_worker("");
    let api = start(dir.path()).await.unwrap();
    answered(&api, 1).await;
    let params = json!({"ms": 1000});
    api.call(Method::ClockAdvance, params).await.unwrap();
    let shops = [
        "received /count",
        "answered /count",
        "received /up",
        "answered /up",
    ];
    assert_eq!(
        service_events(&api),
        shops.map(|e| format!("service:shop {e}"))
    );
    let calls = api.events(Stream::Network);
    assert_eq!(calls[0].origin.as_ref().unwrap().process, "service:pricing");
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn a_worker_finds_the_other_services_ready_too() {
    let dir = with_worker("");
    // The shop, which pricing's worker asks at once, is ready a second later.
    let slow = "import runpy, threading\nthreading.Event().wait(1)\n\
                runpy.run_path('app.py', run_name='__main__')\n";
    std::fs::write(dir.path().join("slow.py"), slow).unwrap();
    let shop = |program: &str| format!("[services.shop]\nstart = [\"python3\", \"{program}\"]");
    rewrite(dir.path(), "spul.toml", &shop("app.py"), &shop("slow.py"));
    let api = start(dir.path()).await.unwrap();
    answered(&api, 1).await;
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn a_worker_that_does_not_start_is_a_tool_error_with_its_output() {
    let dir = with_worker("env = { FAILS = \"1\" }");
    // Python loads no probe with -S, so nothing connects before it exits.
    rewrite(
        dir.path(),
        "spul.toml",
        "\"worker.py",
        "\"-S\", \"worker.py",
    );
    let error = start(dir.path()).await.err().unwrap();
    assert_eq!(error.data.kind, ErrorKind::ToolError);
    for part in ["worker 1 of service pricing", "the queue is not there"] {
        assert!(error.message.contains(part), "{}", error.message);
    }
    // Its service stopped too, and left its port free.
    rewrite(dir.path(), "spul.toml", "\"-S\", ", "");
    rewrite(dir.path(), "spul.toml", "FAILS", "WORKS");
    let api = start(dir.path()).await.unwrap();
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn a_service_that_exits_while_its_worker_is_awaited_says_why() {
    // The worker's program loads its probe only a while after it started.
    let slow = "import subprocess, sys, time\ntime.sleep(20)\n\
                subprocess.call([sys.executable, 'worker.py'])\n";
    let dir = with_worker("env = { FADES = \"1\" }");
    std::fs::write(dir.path().join("slow.py"), slow).unwrap();
    rewrite(dir.path(), "spul.toml", "\"worker.py", "\"-S\", \"slow.py");
    let fades = "if \"FADES\" in os.environ:\n    def fade():\n        \
                 threading.Event().wait(0.5)\n        print('lost the database', flush=True)\n        \
                 os._exit(3)\n    threading.Thread(target=fade).start()\n\n\
                 http.server.ThreadingHTTPServer((";
    rewrite(
        dir.path(),
        "app.py",
        "http.server.ThreadingHTTPServer((",
        fades,
    );
    let error = start(dir.path()).await.err().unwrap();
    for part in ["service pricing exited", "3", "lost the database"] {
        assert!(error.message.contains(part), "{}", error.message);
    }
}

#[tokio::test]
async fn a_worker_without_a_probe_runs_too() {
    let dir = with_worker("probe = false");
    let api = start(dir.path()).await.unwrap();
    // On real time, which nothing here waits for.
    answered(&api, 2).await;
    api.send("shop", "GET", "/up").await;
    let run = api.end().await;
    assert_eq!(run.outcome, RunOutcome::Pass);
    assert_eq!(run.nondeterminism, ["service:pricing has no probe"]);
}

#[tokio::test]
async fn a_worker_that_exits_fails_the_test_and_the_run_says_which() {
    let dir = with_worker("env = { ENDS = \"1\" }");
    let api = start(dir.path()).await.unwrap();
    answered(&api, 1).await;
    let params = json!({"ms": 1000});
    api.call(Method::ClockAdvance, params).await.unwrap();
    assert_eq!(api.end().await.outcome, RunOutcome::Fail);
    let said = api.events(Stream::Log).pop().unwrap();
    assert_eq!(said.origin.unwrap().process, "service:pricing");
    let text = said.body["text"].as_str().unwrap();
    for part in ["worker 1", "4", "no such queue"] {
        assert!(text.contains(part), "{text}");
    }
}

#[tokio::test]
async fn a_request_doing_real_work_is_waited_for_whatever_timers_are_set() {
    let dir = repo(BOTH, "");
    let api = start(dir.path()).await.unwrap();
    // A timer of nobody's, as a service's own interval is.
    api.send("pricing", "GET", "/remind").await;
    let reply = api.send("pricing", "GET", "/work").await;
    assert_eq!(reply["body"], json!({"done": true}), "{reply:#}");
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn a_declared_poll_waiting_on_the_clock_is_not_waited_for() {
    let world = format!("{BOTH}\npolls = [{{ method = \"GET\", url = \"http://pricing/slow\" }}]");
    let dir = repo(&world, "");
    let api = start(dir.path()).await.unwrap();
    api.send("shop", "GET", "/poll").await;
    let reply = api.send("shop", "POST", "/orders").await;
    assert_eq!(reply["body"], json!({"total": 40}), "{reply:#}");
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn what_a_service_does_as_it_is_stopped_is_no_part_of_the_run() {
    let dir = repo("slice = \"pricing\"", "env = { SAYS_GOODBYE = \"1\" }");
    let api = start(dir.path()).await.unwrap();
    api.send("pricing", "GET", "/healthz").await;
    // The shop is outside the slice and nothing answers for it.
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
    let calls = api.events(Stream::Network);
    assert_eq!(calls.len(), 2, "{calls:#?}");
}

/// A service that asks two queues for messages, over and over. Each holds the
/// request for 20 seconds when it has none, as SQS does.
const QUEUES: &str = r#"
import http from "node:http";

http.createServer((req, res) => {
  if (req.url.startsWith("/queue/")) return setTimeout(() => res.end("[]"), 20_000);
  res.end("{}");
}).listen(Number(process.env.PORT));

const pricing = process.env.SPUL_SERVICE_PRICING_URL;
async function poll(queue) {
  // The two start together.
  while (!(await fetch(`${pricing}/healthz`).catch(() => {}))) await new Promise(setImmediate);
  for (;;) {
    const answer = await fetch(`${pricing}/queue/${queue}`);
    await answer.json();
  }
}
if (process.env.SPUL_SERVICE === "shop") for (const queue of ["orders", "returns"]) poll(queue);
"#;

/// [`repo`] with both services in Node.js, running this.
fn repo_in_node(world: &str, app: &str) -> tempfile::TempDir {
    let dir = repo(world, "");
    let config = dir.path().join("spul.toml");
    let python = std::fs::read_to_string(&config).unwrap();
    let node = python
        .replace("\"python3\", \"app.py\"", "\"node\", \"app.mjs\"")
        .replace("runtime = \"python\"", "runtime = \"node\"");
    std::fs::write(config, node).unwrap();
    std::fs::write(dir.path().join("app.mjs"), app).unwrap();
    dir
}

#[tokio::test]
async fn a_clock_moves_on_by_hours_while_a_service_asks_queues_for_messages() {
    let dir = repo_in_node(TIMED, QUEUES);
    let api = start(dir.path()).await.unwrap();
    let hours = 7;
    let params = json!({"ms": hours * 3_600_000});
    let moved = api.call(Method::ClockAdvance, params).await.unwrap();
    assert_eq!(moved["fired"], json!(hours * 3600 / 20 * 2), "{moved}");
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

/// A service that tries something five times, a second apart, and then does
/// 40 ms of work that no probe sees, which it gives ten seconds.
const TRIES_AGAIN: &str = r#"
import http from "node:http";

http.createServer(async (req, res) => {
  if (req.url !== "/work") return res.end("{}");
  for (let i = 0; i < 5; i++) await new Promise((next) => setTimeout(next, 1000));
  const guard = setTimeout(() => res.end("gave up"), 10_000);
  // The real time, whatever the clock says.
  await Atomics.waitAsync(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 40).value;
  clearTimeout(guard);
  res.end("done");
}).listen(Number(process.env.PORT));
"#;

#[tokio::test]
async fn work_that_follows_the_same_wait_again_and_again_is_not_taken_for_one_more() {
    let dir = repo_in_node(TIMED, TRIES_AGAIN);
    let api = start(dir.path()).await.unwrap();
    api.send("shop", "GET", "/work").await;
    let params = json!({"ms": 20_000});
    api.call(Method::ClockAdvance, params).await.unwrap();
    let answered = api.events(Stream::Service).pop().unwrap();
    assert_eq!(answered.t, 5_000_000_000, "{answered:?}");
    api.end().await;
}

/// A shop like a web server with a library or two, whose pages come late.
const COMES_LATE: &str = r#"
import http from "node:http";

const time = (ms) => new Promise((next) => setTimeout(next, ms));
// The real time, whatever the clock says. No probe sees it.
const unseen = (ms) => Atomics.waitAsync(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms).value;
let noisy = false;
let gaveUp = "";
const noise = async () => {
  // As a client does that cannot reach its server, and logs that.
  for (noisy = true; ; await unseen(400)) setImmediate(() => {});
};
const tick = () => setTimeout(tick, 499);
const ask = async () => (await fetch(process.env.SPUL_SERVICE_PRICING_URL + "/queue")).text();
// As a pool does with a connection nobody uses.
let resting;
const rest = () => (resting = setTimeout(() => {}, 10_000));

const pages = {
  "/": () => {},
  "/healthz": () => {},
  // What they leave behind for the next page.
  "/noisy": () => void (noisy || noise()),
  "/beats": () => void setInterval(() => {}, 20_000),
  // At the very time the next page's wait is over.
  "/beat": () => void setInterval(() => {}, 1000),
  "/polls": async () => void (async () => {
    for (;;) {
      await time(700);
      await unseen(20);
    }
  })(),
  "/once": () => void setTimeout(() => {}, 500),
  // Asks the other service for what the page after it asks for too.
  "/queue": () => time(900),
  "/warms": () => void ask(),
  "/reads": () => time(500).then(ask),
  "/pool": () => void rest(),
  "/left": () => [499, 20_000].forEach((ms) => void setTimeout(() => {}, ms)),
  "/ticks": tick,
  "/all": () => (noise(), tick(), void setTimeout(() => {}, 400)),
  "/later": () => time(1000),
  "/late": () => time(8000),
  "/tries": async () => {
    for (const s of [1, 2, 3]) await time(s * 1000);
  },
  "/works": async () => {
    await time(1000);
    await unseen(4500);
  },
  "/pooled": async () => {
    clearTimeout(resting);
    await time(1000);
    rest();
  },
  // For longer than a page is watched when nothing else happens.
  "/ponders": async () => {
    const guard = setTimeout(() => (gaveUp = " gave up"), 1000);
    await unseen(3500);
    clearTimeout(guard);
  },
  // Work of the length that each wait had, with a timer that gives up on it.
  "/guards": async () => {
    for (let i = 0; i < 3; i++) await time(1000);
    const guard = setTimeout(() => (gaveUp = " gave up"), 1000);
    await unseen(300);
    clearTimeout(guard);
  },
};
http.createServer(async (req, res) => {
  await pages[req.url]?.();
  res.setHeader("content-type", "text/html");
  res.end(`<!doctype html><meta charset=utf-8><body><a href=/later>Later</a>
<a href=/late>Late</a><a href=/tries>Tries</a><a href=/works>Works</a>
<a href=/guards>Guards</a><a href=/pooled>Pooled</a><a href=/ponders>Ponders</a>
<a href=/reads>Reads</a>
<button onclick="fetch('/late', { keepalive: true })">Ask</button>
<button id=time>Time</button><h1></h1><script>
document.querySelector('#time').onclick = () =>
  document.querySelector('h1').textContent =
    location.pathname + '${gaveUp} at ' + (Date.now() - Date.parse('2026-01-01T00:00:00Z'));
</script>`);
}).listen(Number(process.env.PORT));
"#;

/// Where the link leads from a page that left something behind, and when.
async fn came_late(from: &str, link: &str) -> Option<String> {
    let dir = repo_in_node(TIMED, COMES_LATE);
    let api = behind(dir.path()).await?;
    api.open(from).await.unwrap();
    api.follow(link).await.unwrap();
    let time = api.time().await;
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
    Some(time)
}

#[tokio::test]
async fn a_page_that_waits_is_waited_for_beside_a_service_that_is_never_quiet() {
    let Some(time) = came_late("/noisy", "Later").await else {
        return;
    };
    assert_eq!(time, "/later at 1000");
}

#[tokio::test]
async fn a_page_that_waits_is_waited_for_past_a_timer_from_before() {
    let Some(time) = came_late("/left", "Later").await else {
        return;
    };
    assert_eq!(time, "/later at 1000");
}

#[tokio::test]
async fn a_page_that_waits_long_is_waited_for_past_a_timer_that_ticks() {
    let Some(time) = came_late("/ticks", "Late").await else {
        return;
    };
    assert_eq!(time, "/late at 8000");
}

#[tokio::test]
async fn a_page_that_waits_again_and_again_is_waited_for_beside_all_of_that() {
    let Some(time) = came_late("/all", "Tries").await else {
        return;
    };
    assert_eq!(time, "/tries at 6000");
}

#[tokio::test]
async fn a_page_that_is_worked_on_after_its_wait_comes_when_that_ended() {
    let Some(time) = came_late("/beats", "Works").await else {
        return;
    };
    assert_eq!(time, "/works at 1000");
}

#[tokio::test]
async fn a_page_that_is_worked_on_stays_when_a_heartbeat_ran_with_its_wait() {
    let Some(time) = came_late("/beat", "Works").await else {
        return;
    };
    assert_eq!(time, "/works at 1000");
}

#[tokio::test]
async fn a_page_that_is_worked_on_stays_beside_a_loop_that_works_between_its_waits() {
    let Some(time) = came_late("/polls", "Works").await else {
        return;
    };
    assert_eq!(time, "/works at 1000");
}

#[tokio::test]
async fn a_page_that_is_worked_on_stays_while_its_service_asks_another_again_and_again() {
    let asks = r#"if (process.env.SPUL_SERVICE === "shop") (async () => {
  const queue = process.env.SPUL_SERVICE_PRICING_URL;
  while (!(await fetch(`${queue}/healthz`).catch(() => {}))) await new Promise(setImmediate);
  for (let n = 0; ; n++) await (await fetch(`${queue}/queue?after=${n}`)).text();
})();
http.createServer("#;
    let app = COMES_LATE
        .replace("http.createServer(", asks)
        .replace("pages[req.url]", "pages[req.url.split('?')[0]]");
    let dir = repo_in_node(TIMED, &app);
    let Some(api) = behind(dir.path()).await else {
        return;
    };
    api.follow("Works").await.unwrap();
    assert_eq!(api.time().await, "/works at 1000");
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn a_page_that_waits_for_what_an_earlier_one_asked_for_is_waited_for() {
    let Some(time) = came_late("/warms", "Reads").await else {
        return;
    };
    assert_eq!(time, "/reads at 1400");
}

#[tokio::test]
async fn a_page_that_waits_is_waited_for_after_a_timer_that_ran_as_the_clock_moved() {
    let dir = repo_in_node(TIMED, COMES_LATE);
    let Some(api) = behind(dir.path()).await else {
        return;
    };
    api.open("/once").await.unwrap();
    // It is still under way when the next page is asked for.
    api.tap("Ask").await;
    api.advance(1000).await;
    api.follow("Later").await.unwrap();
    assert_eq!(api.time().await, "/later at 2000");
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn a_page_that_waits_is_waited_for_when_it_put_an_earlier_timer_off() {
    let Some(time) = came_late("/pool", "Pooled").await else {
        return;
    };
    assert_eq!(time, "/pooled at 1000");
}

#[tokio::test]
async fn a_page_that_is_worked_on_beside_a_service_that_is_never_quiet_is_watched_for_longer() {
    let Some(time) = came_late("/noisy", "Ponders").await else {
        return;
    };
    assert_eq!(time, "/ponders at 0");
}

#[tokio::test]
async fn work_after_waits_of_the_same_length_is_not_taken_for_one_more_by_a_page() {
    let Some(time) = came_late("/", "Guards").await else {
        return;
    };
    assert_eq!(time, "/guards at 3000");
}

#[tokio::test]
async fn on_real_time_the_clock_reads_what_events_are_stamped_with() {
    let dir = repo(&format!("{BOTH}\nclock = {{ mode = \"real\" }}"), "");
    let api = start(dir.path()).await.unwrap();
    api.send("shop", "POST", "/orders").await;
    let last = api.events(Stream::Network).pop().unwrap().t;
    let now = api.call(Method::ClockNow, json!({})).await.unwrap();
    assert!(now["t"].as_u64().unwrap() >= last, "{now} after {last}");
    api.end().await;
}

#[tokio::test]
async fn a_check_on_a_service_that_records_nothing_is_refused_not_passed() {
    let dir = repo(BOTH, "probe = false");
    let api = start(dir.path()).await.unwrap();
    api.send("shop", "POST", "/orders").await;
    for (process, why) in [("service:pricing", "probe"), ("service:nope", "slice")] {
        let subject = json!({"stream": "service", "process": process, "path": "/quote"});
        let params = json!({"predicate": "never", "subject": subject});
        let error = api.call(Method::AssertHistory, params).await.unwrap_err();
        assert_eq!(error.data.kind, ErrorKind::InvalidParams, "{error:?}");
        assert!(error.message.contains(why), "{}", error.message);
    }
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn what_spul_s_ready_polls_cause_is_no_part_of_the_run() {
    let dir = repo(BOTH, "env = { NEEDS_SHOP = \"1\" }");
    let api = start(dir.path()).await.unwrap();
    // How often it asks depends on how fast the services start.
    assert!(
        service_events(&api).is_empty(),
        "{:?}",
        service_events(&api)
    );
    assert!(api.events(Stream::Network).is_empty());
    api.send("pricing", "GET", "/healthz").await;
    assert_eq!(service_events(&api).len(), 4, "only a test's own request");
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn a_worker_that_a_ready_poll_started_is_part_of_the_run() {
    let dir = repo(BOTH, "env = { LAZY = \"1\" }");
    let api = start(dir.path()).await.unwrap();
    assert!(service_events(&api).is_empty());
    let params = json!({"ms": 1000});
    api.call(Method::ClockAdvance, params).await.unwrap();
    assert_eq!(
        service_events(&api),
        ["service:shop received /up", "service:shop answered /up"]
    );
    let calls = api.events(Stream::Network);
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].origin.as_ref().unwrap().trace_id, None);
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn a_call_refused_while_a_service_starts_is_on_the_timeline_it_fails() {
    let dir = repo("slice = \"pricing\"", "env = { PEEKS = \"1\" }");
    let api = start(dir.path()).await.unwrap();
    let refused = api.events(Stream::Network).pop().unwrap();
    assert_eq!(refused.body["phase"], "refused");
    assert_eq!(refused.body["url"], "http://shop/up");
    assert_eq!(api.end().await.outcome, RunOutcome::Fail);
}

#[tokio::test]
async fn a_check_that_names_no_process_is_refused_when_a_service_has_no_probe() {
    let dir = repo(BOTH, "probe = false");
    let api = start(dir.path()).await.unwrap();
    let subject = json!({"stream": "service", "path": "/quote"});
    let params = json!({"predicate": "never", "subject": subject});
    let error = api.call(Method::AssertHistory, params).await.unwrap_err();
    assert_eq!(error.data.kind, ErrorKind::InvalidParams, "{error:?}");
    assert!(error.message.contains("pricing"), "{}", error.message);
    api.end().await;
}

#[tokio::test]
async fn a_service_that_drops_a_request_left_waiting_fails_the_test() {
    let dir = repo(BOTH, "");
    let api = start(dir.path()).await.unwrap();
    let reply = api.send("pricing", "GET", "/hangup").await;
    assert_eq!(reply["outcome"], "pending");
    let params = json!({"ms": 1000});
    api.call(Method::ClockAdvance, params).await.unwrap();
    assert_eq!(api.end().await.outcome, RunOutcome::Fail);
}

fn faulty(faults: &str) -> tempfile::TempDir {
    repo(&format!("{BOTH}\nfaults = [{faults}]"), "")
}

/// Runs `test` twice in `dir`, and checks both recorded the same timeline.
async fn same_twice<F: std::future::Future<Output = Api>>(test: impl Fn() -> F) -> Vec<Event> {
    let mut runs = Vec::new();
    for _ in 0..2 {
        let api = test().await;
        api.end().await;
        let run = api.store.run_info(&api.run).unwrap();
        runs.push((run, api.store.events(&api.run, &Query::default()).unwrap()));
    }
    let side = |i: usize| spul_diverge::Side {
        run: &runs[i].0,
        events: &runs[i].1,
    };
    let result = spul_diverge::compare(side(0), side(1));
    assert!(result.first.is_none(), "{result:?}");
    runs.pop().unwrap().1
}

#[tokio::test]
async fn a_partition_between_two_services_replays_the_same_timeline() {
    let dir = faulty(r#"{ kind = "partition", between = ["shop", "pricing"] }"#);
    let events = same_twice(|| async {
        let api = start(dir.path()).await.unwrap();
        let reply = api.send("shop", "POST", "/orders").await;
        assert_eq!(reply["status"], 502, "{reply:#}");
        let quoted = json!({"stream": "service", "process": "service:pricing"});
        let params = json!({"predicate": "never", "subject": quoted});
        let never = api.call(Method::AssertHistory, params).await.unwrap();
        assert_eq!(never["outcome"], "pass", "{never:#}");
        // The test may still reach either side itself.
        assert_eq!(
            api.send("pricing", "GET", "/healthz").await["status"],
            json!(200)
        );
        api
    })
    .await;
    let failed = events.iter().find(|e| e.body["phase"] == "error").unwrap();
    assert_eq!(failed.body["error"], "unreachable");
    assert_eq!(
        failed.body["faults"],
        json!([{"kind": "partition", "index": 0}])
    );
    let problems = errors(Schema::Timeline, "NetworkBody", &failed.body);
    assert!(problems.is_empty(), "{problems:?}");
}

#[tokio::test]
async fn a_late_answer_is_a_timer_on_the_world_s_clock() {
    let dir = faulty(r#"{ kind = "latency", ms = 2000, match = { url = "http://pricing/*" } }"#);
    same_twice(|| async {
        let api = start(dir.path()).await.unwrap();
        let reply = api.send("shop", "POST", "/orders").await;
        assert_eq!(reply["outcome"], "pending");
        let now = api.call(Method::ClockNow, json!({})).await.unwrap();
        assert_eq!(now["next_due"], json!(2_000_000_000));
        assert_eq!(now["pending"], 1);
        let params = json!({"to": "next_timer"});
        let moved = api.call(Method::ClockAdvance, params).await.unwrap();
        assert_eq!(
            (&moved["to"], &moved["fired"]),
            (&now["next_due"], &json!(1))
        );
        let answers = api.events(Stream::Network);
        let answers: Vec<_> = answers
            .iter()
            .filter(|e| e.body["phase"] == "response")
            .collect();
        assert_eq!(answers.len(), 2, "pricing's, then the shop's");
        assert!(answers.iter().all(|e| e.t == 2_000_000_000));
        assert_eq!(answers[0].body["faults"][0]["kind"], "latency");
        api
    })
    .await;
}

#[tokio::test]
async fn answers_a_world_reorders_come_in_the_order_its_seed_draws() {
    let mut orders = std::collections::BTreeSet::new();
    for seed in 0..3 {
        let dir = repo(
            &format!(
                "{BOTH}\nseed = {seed}\nfaults = [{{ kind = \"reorder\", window = 3, \
                 match = {{ url = \"http://pricing/*\" }} }}]"
            ),
            "",
        );
        // The shop asks from three threads at once, so its requests may
        // come in any order; what the seed fixes is the answers'.
        let mut got = Vec::new();
        for _ in 0..2 {
            let api = start(dir.path()).await.unwrap();
            let reply = api.send("shop", "GET", "/both").await;
            let answered = api.events(Stream::Network).into_iter().filter(|e| {
                e.body["phase"] == "response" && e.origin.as_ref().unwrap().process != "spul"
            });
            let urls: Vec<_> = answered.map(|e| e.body["url"].clone()).collect();
            got.push(format!("{} {urls:?}", reply["body"]));
            api.end().await;
        }
        assert_eq!(got[0], got[1], "seed {seed}");
        orders.insert(got.remove(0));
    }
    assert!(orders.len() > 1, "{orders:?}");
}

#[tokio::test]
async fn an_answer_a_reorder_holds_waits_for_one_that_comes_late() {
    // This seed draws /quick first, which is asked for last.
    let world = "seed = 0\nfaults = [{ kind = \"reorder\", window = 2, \
                 match = { url = \"http://pricing/*\" } }]";
    let dir = repo(&format!("{BOTH}\n{world}"), "");
    let api = start(dir.path()).await.unwrap();
    api.send("shop", "GET", "/late").await;
    assert_eq!(
        api.reordered(),
        ["http://pricing/quick", "http://pricing/healthz"]
    );
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn late_answers_due_together_are_reordered_too() {
    // This seed draws /quick, then /healthz, then /work.
    let world = "seed = 0\nclock = { start = \"2026-01-01T00:00:00Z\" }\nfaults = [\
                 { kind = \"latency\", ms = 50, match = { url = \"http://pricing/*\" } }, \
                 { kind = \"reorder\", window = 3, match = { url = \"http://pricing/*\" } }]";
    let dir = repo(&format!("{BOTH}\n{world}"), "");
    let api = start(dir.path()).await.unwrap();
    api.send("shop", "GET", "/both").await;
    let params = json!({"to": "next_timer"});
    api.call(Method::ClockAdvance, params).await.unwrap();
    let paths = ["quick", "healthz", "work"];
    assert_eq!(
        api.reordered(),
        paths.map(|p| format!("http://pricing/{p}"))
    );
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn a_poll_does_not_keep_an_answer_a_reorder_holds_from_going() {
    let world = "polls = [{ method = \"GET\", url = \"http://shop/up\" }]\nfaults = [\
                 { kind = \"reorder\", window = 2, match = { url = \"http://pricing/*\" } }]";
    let dir = repo(&format!("{BOTH}\n{world}"), "env = { POLLS = \"1\" }");
    let engine = Wired::new(Driver::new(dir.path()), dir.path().join(".spul/timelines")).unwrap();
    let engine = engine.settling_services_within(Duration::from_secs(5));
    let api = start_on(Daemon::new(engine), dir.path()).await.unwrap();
    let reply = api.send("shop", "GET", "/ask/quick").await;
    assert_eq!(reply["status"], 200, "{reply:#}");
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn a_reorder_waits_for_what_the_page_s_next_request_leads_to() {
    // This seed draws /quick first, which is asked for last.
    let world = "seed = 0\nfaults = [{ kind = \"reorder\", window = 2, \
                 match = { from = \"shop\", url = \"http://pricing/*\" } }]";
    let dir = repo(&format!("{BOTH}\n{world}"), "");
    let Some(api) = behind(dir.path()).await else {
        return;
    };
    api.tap("Ask twice").await;
    assert_eq!(
        api.reordered(),
        ["http://pricing/quick", "http://pricing/healthz"]
    );
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn a_service_that_asks_another_whether_it_is_ready_starts_whatever_the_faults() {
    let world = "faults = [{ kind = \"latency\", ms = 50, match = { url = \"http://shop/up\" } }]";
    let dir = repo(&format!("{BOTH}\n{world}"), "env = { NEEDS_SHOP = \"1\" }");
    let api = start(dir.path()).await.unwrap();
    let reply = api.send("pricing", "GET", "/healthz").await;
    assert_eq!(reply["outcome"], "pending", "the test's own meets it");
    api.end().await;
}

#[tokio::test]
async fn a_poll_whose_answer_is_held_hides_no_other_work() {
    let world = format!(
        "{BOTH}\npolls = [{{ method = \"GET\", url = \"http://pricing/healthz\" }}]\n\
         faults = [{{ kind = \"latency\", ms = 9000, match = {{ url = \"http://pricing/healthz\" }} }}]"
    );
    let dir = repo(&world, "");
    let api = start(dir.path()).await.unwrap();
    api.send("shop", "GET", "/ask").await;
    let reply = api.send("pricing", "GET", "/slow").await;
    assert_eq!(reply["outcome"], "pending");
    // Ended with an answer still held.
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

/// A shop that asks pricing for something as it starts, `ASK` at a time, and is
/// ready once it has the answers, whatever they are. It tells them at `/`, and
/// asks again at `/again`.
const ASKS_AS_IT_STARTS: &str = r#"
import http.server, json, os, threading, urllib.error, urllib.request

AT_ONCE = 1
said = []
pricing = os.environ.get("SPUL_SERVICE_PRICING_URL")
def up():
    try:
        return urllib.request.urlopen(pricing + "/healthz")
    except OSError:
        return None
def ask():
    try:
        said.append(urllib.request.urlopen(pricing + "/rate", timeout=5).status)
    except urllib.error.HTTPError as e:
        said.append(e.code)
    except OSError:
        os._exit(1)

class Web(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args): pass
    def do_GET(self):
        if self.path == "/again": ask()
        body = json.dumps(said).encode()
        self.send_response(200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

if os.environ["SPUL_SERVICE"] == "shop":
    while not up(): pass
    for _ in range(2 // AT_ONCE):
        asking = [threading.Thread(target=ask) for _ in range(AT_ONCE)]
        for one in asking: one.start()
        for one in asking: one.join()
http.server.ThreadingHTTPServer(("127.0.0.1", int(os.environ["PORT"])), Web).serve_forever()
"#;

#[tokio::test]
async fn a_fault_meets_what_a_service_asks_as_it_starts_if_it_says_so() {
    // One count covers the start and the test.
    for (from_start, heard) in [
        ("", [200, 200, 503, 503, 503, 200]),
        (", from_start = true", [503, 503, 503, 200, 200, 200]),
    ] {
        let fault = format!(
            r#"{{ kind = "answer", status = 503, times = 3,
                 match = {{ url = "http://pricing/rate" }}{from_start} }}"#
        )
        .replace('\n', " ");
        let dir = repo(&format!("{TIMED}\nfaults = [{fault}]"), "");
        std::fs::write(dir.path().join("app.py"), ASKS_AS_IT_STARTS).unwrap();
        let api = start(dir.path()).await.unwrap();
        let reply = api.send("shop", "GET", "/").await;
        assert_eq!(reply["body"], json!(heard[..2]), "{reply}");
        for asked in 3..=heard.len() {
            let reply = api.send("shop", "GET", "/again").await;
            assert_eq!(reply["body"], json!(heard[..asked]), "{reply}");
        }
        let met = |e: &&Event| e.body["faults"][0]["kind"] == "answer" && e.body["status"] == 503;
        let events = api.events(Stream::Network);
        assert_eq!(events.iter().filter(met).count(), 3);
        assert_eq!(api.end().await.outcome, RunOutcome::Pass);
    }
}

/// A `reorder` of the calls [`ASKS_AS_IT_STARTS`] makes, from the start.
fn reordering_from_the_start(window: u64) -> tempfile::TempDir {
    let fault = format!(
        r#"faults = [{{ kind = "reorder", window = {window}, from_start = true, match = {{ url = "http://pricing/rate" }} }}]"#
    );
    let dir = repo(&format!("{TIMED}\n{fault}"), "");
    let app = ASKS_AS_IT_STARTS.replace("AT_ONCE = 1", "AT_ONCE = 2");
    std::fs::write(dir.path().join("app.py"), app).unwrap();
    dir
}

#[tokio::test]
async fn a_reorder_lets_a_full_window_go_while_the_services_start() {
    let dir = reordering_from_the_start(2);
    let api = start(dir.path()).await.unwrap();
    let reply = api.send("shop", "GET", "/").await;
    assert_eq!(reply["body"], json!([200, 200]), "{reply}");
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn a_service_that_waits_for_an_answer_a_fault_holds_says_so_as_it_fails_to_start() {
    let dir = reordering_from_the_start(3);
    let error = start(dir.path()).await.err().unwrap();
    let wanted = "a fault holds the answer to GET http://pricing/rate";
    assert!(error.message.contains(wanted), "{error:?}");
}

#[tokio::test]
async fn a_fault_answers_a_call_in_place_of_the_service() {
    let dir = faulty(
        r#"{ kind = "answer", match = { url = "http://pricing/*" }, status = 200, json = { total = 7 }, times = 1 }"#,
    );
    let api = start(dir.path()).await.unwrap();
    let total = |reply: Value| reply["body"]["total"].clone();
    assert_eq!(total(api.send("shop", "POST", "/orders").await), 7);
    assert_eq!(total(api.send("shop", "POST", "/orders").await), 40);
    let quoted = service_events(&api);
    let quoted = quoted.iter().filter(|e| e.contains("/quote")).count();
    assert_eq!(quoted, 2, "only the second call reached it");
    let calls = api.events(Stream::Network).into_iter().map(|e| e.body);
    let quotes = calls.filter(|b| b["url"] == "http://pricing/quote");
    let steps: Vec<_> = quotes.collect();
    let met = json!([{"kind": "answer", "index": 0}]);
    assert_eq!((&steps[0]["faults"], &steps[1]["faults"]), (&met, &met));
    assert_eq!(steps[1]["status"], 200);
    assert!(steps[1].get("answered_by").is_none());
    assert!(steps[3].get("faults").is_none());
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

/// Nothing stands between such a page and its network to break it.
#[tokio::test]
async fn faults_on_a_browser_with_no_slice_behind_its_page_are_refused() {
    let dir = repo(r#"faults = [{ kind = "drop", match = { url = "*" } }]"#, "");
    let params = json!({"test": "@acme/shop::orders"});
    let refused = call(&daemon(dir.path()), Method::SessionNew, params).await;
    let error = refused.unwrap_err();
    assert_eq!(error.data.kind, ErrorKind::NotImplemented, "{error:?}");
    assert!(error.message.contains("faults"), "{}", error.message);
}

fn browser() -> Option<LaunchOptions> {
    let options = LaunchOptions::from_env();
    if options.is_none() {
        assert!(
            std::env::var_os("SPUL_REQUIRE_BROWSER").is_none(),
            "SPUL_REQUIRE_BROWSER is set but no chromedriver was found"
        );
        eprintln!("skipped: no chromedriver (set SPUL_CHROMEDRIVER)");
    }
    options
}

/// The tape of the tests' one test, and an engine that records it.
fn recording(dir: &Path) -> (std::path::PathBuf, Daemon) {
    let (tape, engine) = recorder(dir);
    (tape, Daemon::new(engine))
}

fn recorder(dir: &Path) -> (std::path::PathBuf, Wired) {
    for (path, text) in [
        ("package.json", r#"{"workspaces": ["web"]}"#),
        ("web/package.json", r#"{"name": "@acme/shop"}"#),
    ] {
        std::fs::create_dir_all(dir.join(path).parent().unwrap()).unwrap();
        std::fs::write(dir.join(path), text).unwrap();
    }
    let engine = Wired::new(Driver::new(dir), dir.join(".spul/timelines")).unwrap();
    (dir.join("web/tapes/orders.json"), engine.recording_tapes())
}

async fn record(dir: &Path, path: &str) -> Value {
    let (tape, daemon) = recording(dir);
    let api = start_on(daemon, dir).await.unwrap();
    api.send("shop", if path == "/orders" { "POST" } else { "GET" }, path)
        .await;
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
    serde_json::from_str(&std::fs::read_to_string(tape).unwrap()).unwrap()
}

#[tokio::test]
async fn a_recorded_tape_names_the_code_behind_each_answer() {
    let dir = repo(BOTH, "");
    let tape = record(dir.path(), "/orders").await;
    let problems = errors(Schema::World, "Tape", &tape);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(tape["test"], "@acme/shop::orders");
    // The request the test sent is its own, and no service's.
    let entries = tape["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{tape:#}");
    assert_eq!(entries[0]["request"]["url"], "http://pricing/quote");
    let code = Driver::for_repo(dir.path()).slice_code("both").unwrap();
    let provenance = json!({"service": "pricing", "code": code, "status": "provisional"});
    assert_eq!(entries[0]["provenance"], provenance);

    // It answers for pricing in a slice without it.
    let toml = std::fs::read_to_string(dir.path().join("spul.toml")).unwrap();
    let alone = toml.replace(BOTH, "slice = \"shop\"");
    std::fs::write(dir.path().join("spul.toml"), alone).unwrap();
    let api = start(dir.path()).await.unwrap();
    let reply = api.send("shop", "POST", "/orders").await;
    assert_eq!(reply["body"], json!({"total": 40}), "{reply:#}");
    let run = api.end().await;
    assert_eq!(run.outcome, RunOutcome::Pass);
    // The code it runs now is not in question, but nobody accepted that.
    let said = "tape web/tapes/orders.json is provisional".to_owned();
    assert!(
        run.nondeterminism.contains(&said),
        "{:?}",
        run.nondeterminism
    );
}

#[tokio::test]
async fn recording_again_keeps_what_a_person_accepted_of_the_same_code() {
    let dir = repo(BOTH, "");
    let mut tape = record(dir.path(), "/orders").await;
    let accepted = json!({"service": "pricing", "code": tape["entries"][0]["provenance"]["code"],
                          "status": "accepted", "accepted_by": "sam"});
    tape["entries"][0]["provenance"] = accepted.clone();
    let path = dir.path().join("web/tapes/orders.json");
    std::fs::write(&path, tape.to_string()).unwrap();
    let again = record(dir.path(), "/orders").await;
    assert_eq!(again["entries"][0]["provenance"], accepted);

    // Nobody has accepted what changed code answers.
    let app = std::fs::read_to_string(dir.path().join("app.py")).unwrap();
    std::fs::write(dir.path().join("app.py"), format!("{app}\n# changed\n")).unwrap();
    let again = record(dir.path(), "/orders").await;
    let provenance = &again["entries"][0]["provenance"];
    assert_eq!(provenance["status"], "provisional");
    assert_ne!(provenance["code"], accepted["code"]);
}

#[tokio::test]
async fn a_recording_that_did_not_work_leaves_the_tape_as_it_was() {
    let dir = repo(BOTH, "");
    record(dir.path(), "/orders").await;
    let path = dir.path().join("web/tapes/orders.json");
    let before = std::fs::read_to_string(&path).unwrap();

    // The daemon stops before the test is done.
    let (_, daemon) = recording(dir.path());
    let api = start_on(daemon, dir.path()).await.unwrap();
    api.daemon.shutdown().await;
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before);

    // The slice lacks a service the test needs.
    let toml = std::fs::read_to_string(dir.path().join("spul.toml")).unwrap();
    let alone = toml.replace(BOTH, "slice = \"shop\"");
    std::fs::write(dir.path().join("spul.toml"), alone).unwrap();
    let (_, daemon) = recording(dir.path());
    let api = start_on(daemon, dir.path()).await.unwrap();
    api.send("shop", "POST", "/orders").await;
    assert_eq!(api.end().await.outcome, RunOutcome::ToolError);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before);

    // A service does not start.
    std::fs::write(dir.path().join("spul.toml"), toml).unwrap();
    std::fs::write(dir.path().join("app.py"), "raise SystemExit(1)").unwrap();
    let (_, daemon) = recording(dir.path());
    assert!(start_on(daemon, dir.path()).await.is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
}

#[tokio::test]
async fn a_test_whose_services_call_nobody_has_no_tape_to_keep() {
    // Nor is what one asks as it is told to stop for the tape.
    let dir = repo(BOTH, "env = { SAYS_GOODBYE = \"1\" }");
    let (tape, daemon) = recording(dir.path());
    let api = start_on(daemon, dir.path()).await.unwrap();
    api.send("shop", "GET", "/quick").await;
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
    assert!(!tape.exists());
}

/// `contract.check` of a service, as the daemon answers it.
async fn check(dir: &Path, params: Value) -> Result<Value, Error> {
    checked(&daemon(dir), params).await
}

/// The same, for services that never answer: Spul gives up on them sooner.
async fn check_briefly(dir: &Path, params: Value) -> Result<Value, Error> {
    let engine = Wired::new(Driver::new(dir), dir.join(".spul/timelines")).unwrap();
    let engine = engine.settling_services_within(Duration::from_secs(5));
    checked(&Daemon::new(engine), params).await
}

async fn checked(daemon: &Daemon, params: Value) -> Result<Value, Error> {
    let result = call(daemon, Method::ContractCheck, params).await?;
    let problems = errors(Schema::Protocol, "ContractCheckResult", &result);
    assert!(problems.is_empty(), "{problems:?}\n{result:#}");
    Ok(result)
}

fn pricing() -> Value {
    json!({"service": "pricing", "direction": "receiver"})
}

fn shop() -> Value {
    json!({"service": "shop", "direction": "sender"})
}

/// Records an order, on a tape that holds what a page asks the shop too.
async fn ordered(dir: &Path) {
    let mut tape = record(dir, "/orders").await;
    let mut order = tape["entries"][0].clone();
    order["provenance"]["service"] = json!("shop");
    order["request"]["url"] = json!("{app}/orders");
    order["request"]["body"] = json!("{\"lines\": [1], \"code\": null}");
    order["response"]["status"] = json!(201);
    let quote = &mut tape["entries"][0];
    quote["request"]["body"] = order["request"]["body"].clone();
    tape["entries"].as_array_mut().unwrap().insert(0, order);
    std::fs::write(dir.join("web/tapes/orders.json"), tape.to_string()).unwrap();
}

#[tokio::test]
async fn a_service_that_calls_another_with_another_shape_breaks_its_contract() {
    for (path, body, broken) in [
        ("/quote", "body", None),
        (
            "/quote",
            "b'{\"lines\": [2, 3], \"code\": \"X\", \"more\": 1}'",
            None,
        ),
        (
            "/quote",
            "b'{\"lines\": [\"MUG\"], \"code\": null}'",
            Some((
                1,
                "POST http://pricing/quote: $.lines[] was number, now string",
            )),
        ),
        (
            "/quote",
            "b'{\"code\": null}'",
            Some((1, "POST http://pricing/quote: $.lines is gone")),
        ),
        (
            "/quotes",
            "body",
            Some((
                0,
                "POST /orders: it calls POST http://pricing/quotes, which the tape has no answer \
                 left for",
            )),
        ),
    ] {
        let dir = repo(BOTH, "");
        ordered(dir.path()).await;
        let app = std::fs::read_to_string(dir.path().join("app.py")).unwrap();
        let (was, now) = (
            "self.pricing(\"/quote\", body)",
            format!("self.pricing({path:?}, {body})"),
        );
        assert!(app.contains(was));
        std::fs::write(dir.path().join("app.py"), app.replace(was, &now)).unwrap();
        let result = check(dir.path(), shop()).await.unwrap();
        let Some((entry, line)) = broken else {
            assert_eq!(
                (&result["outcome"], &result["checked"]),
                (&json!("pass"), &json!(1)),
                "{result:#}"
            );
            continue;
        };
        assert_eq!(result["outcome"], "fail", "{result:#}");
        let findings = result["findings"].as_array().unwrap();
        assert_eq!(findings.len(), 1, "{findings:?}");
        let finding = &findings[0];
        assert_eq!(finding["line"], line);
        assert_eq!(
            (&finding["entry"], &finding["side"]),
            (&json!(entry), &json!("request"))
        );
        // The bodies, when there are two to compare.
        assert_eq!(finding["recorded"].is_string(), entry == 1, "{finding}");
        assert_eq!(finding["actual"].is_string(), entry == 1, "{finding}");
    }
}

/// Replaces text of a file of the repository, which holds it.
fn rewrite(dir: &Path, file: &str, was: &str, now: &str) {
    let text = std::fs::read_to_string(dir.join(file)).unwrap();
    assert!(text.contains(was), "{file} has no {was}");
    std::fs::write(dir.join(file), text.replace(was, now)).unwrap();
}

#[tokio::test]
async fn a_call_keeps_the_contract_of_any_recorded_call_like_it() {
    let dir = repo(BOTH, "");
    ordered(dir.path()).await;
    // The shop used to ask for another quote first, and no longer does: its
    // one call is answered as that one was.
    let path = dir.path().join("web/tapes/orders.json");
    let mut tape: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let mut other = tape["entries"][1].clone();
    other["request"]["body"] = json!("{\"code\": \"X\", \"customer\": 1}");
    tape["entries"].as_array_mut().unwrap().insert(1, other);
    std::fs::write(&path, tape.to_string()).unwrap();
    let result = check(dir.path(), shop()).await.unwrap();
    assert_eq!(
        (&result["outcome"], &result["checked"]),
        (&json!("pass"), &json!(1)),
        "{result:#}"
    );
}

#[tokio::test]
async fn a_recorded_call_that_shows_less_excuses_no_other() {
    // With no lines there is nothing to say of a line, without a code
    // nothing of a code, and null is of no type.
    for less in [
        json!({"lines": [], "code": "X"}),
        json!({"lines": null, "code": "X"}),
        json!({"code": "X"}),
        Value::Null,
    ] {
        let dir = repo(BOTH, "");
        ordered(dir.path()).await;
        let path = dir.path().join("web/tapes/orders.json");
        let mut tape: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let mut other = tape["entries"][1].clone();
        let request = other["request"].as_object_mut().unwrap();
        if less.is_null() {
            request.remove("body");
        } else {
            request.insert("body".into(), json!(less.to_string()));
        }
        tape["entries"].as_array_mut().unwrap().push(other);
        std::fs::write(&path, tape.to_string()).unwrap();
        let body = "b'{\"lines\": [\"MUG\"], \"code\": null}'";
        rewrite(
            dir.path(),
            "app.py",
            "self.pricing(\"/quote\", body)",
            &format!("self.pricing(\"/quote\", {body})"),
        );
        let result = check(dir.path(), shop()).await.unwrap();
        assert_eq!(result["outcome"], "fail", "{less}: {result:#}");
        assert_eq!(
            result["findings"][0]["line"],
            "POST http://pricing/quote: $.lines[] was number, now string"
        );
    }
}

#[tokio::test]
async fn a_call_a_service_makes_as_it_starts_is_not_blamed_on_a_request() {
    let dir = repo(BOTH, "");
    ordered(dir.path()).await;
    let ready = "        if self.path == \"/healthz\":\n";
    let asks = "            try: self.pricing(\"/up\")\n            except Exception: pass\n";
    rewrite(dir.path(), "app.py", ready, &format!("{ready}{asks}"));
    let result = check(dir.path(), shop()).await.unwrap();
    assert_eq!(result["outcome"], "fail", "{result:#}");
    let line =
        "as it starts: it calls GET http://pricing/up, which the tape has no answer left for";
    assert_eq!(result["findings"][0]["line"], line);
    assert_eq!(result["findings"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn a_call_a_fault_kept_off_the_tape_breaks_no_contract() {
    let dir = repo(BOTH, "");
    ordered(dir.path()).await;
    let path = dir.path().join("web/tapes/orders.json");
    let mut tape: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    tape["entries"].as_array_mut().unwrap().pop();
    std::fs::write(&path, tape.to_string()).unwrap();
    let late = "faults = [{ kind = \"latency\", ms = 50, match = { url = \"http://pricing/*\" } }]";
    rewrite(dir.path(), "spul.toml", BOTH, &format!("{BOTH}\n{late}"));
    let error = check(dir.path(), shop()).await.unwrap_err();
    assert_eq!(error.data.kind, ErrorKind::ToolError);
    assert!(error.message.contains("faults"), "{}", error.message);
}

#[tokio::test]
async fn a_service_that_no_longer_answers_cannot_have_its_calls_checked() {
    let dir = repo(BOTH, "");
    ordered(dir.path()).await;
    let app = std::fs::read_to_string(dir.path().join("app.py")).unwrap();
    let hangs = app.replace(
        "        if self.path == \"/orders\":\n",
        "        if self.path == \"/orders\":\n            threading.Event().wait()\n",
    );
    assert_ne!(app, hangs);
    std::fs::write(dir.path().join("app.py"), hangs).unwrap();
    let error = check_briefly(dir.path(), shop()).await.unwrap_err();
    assert_eq!(error.data.kind, ErrorKind::ToolError);
    assert!(error.message.contains("POST /orders"), "{}", error.message);
}

#[tokio::test]
async fn contracts_are_on_a_components_tapes_at_the_root_too() {
    let dir = repo(BOTH, "");
    record(dir.path(), "/orders").await;
    let _ = std::fs::remove_file(dir.path().join("package.json"));
    std::fs::create_dir(dir.path().join("tapes")).unwrap();
    let (from, to) = ("web/tapes/orders.json", "tapes/component-order--sends.json");
    std::fs::rename(dir.path().join(from), dir.path().join(to)).unwrap();
    // Not every file there is a tape.
    std::fs::write(dir.path().join("tapes/other.json"), "[]").unwrap();
    let result = check(dir.path(), pricing()).await.unwrap();
    assert_eq!(
        (&result["outcome"], &result["checked"]),
        (&json!("pass"), &json!(1)),
        "{result:#}"
    );
}

/// Pricing's answer to a quote, from now on.
fn answers(dir: &Path, quote: &str) {
    let app = std::fs::read_to_string(dir.join("app.py")).unwrap();
    let app = app.replace("self.answer(200, {\"total\": 40})", quote);
    std::fs::write(dir.join("app.py"), app).unwrap();
}

#[tokio::test]
async fn a_service_that_answers_another_shape_breaks_its_contract() {
    for (quote, broken) in [
        ("self.answer(200, {\"total\": 41, \"tax\": 1})", None),
        (
            "self.answer(200, {\"total\": \"40\"})",
            Some("POST /quote: $.total was number, now string"),
        ),
        ("self.answer(200, {})", Some("POST /quote: $.total is gone")),
        (
            "self.answer(404, {\"total\": 40})",
            Some("POST /quote: status was 200, now 404"),
        ),
        (
            "self.connection.shutdown(socket.SHUT_RDWR)",
            Some("POST /quote: no answer: connection reset"),
        ),
    ] {
        let dir = repo(BOTH, "");
        record(dir.path(), "/orders").await;
        answers(dir.path(), quote);
        let result = check(dir.path(), pricing()).await.unwrap();
        assert_eq!(result["checked"], 1, "{result:#}");
        let Some(line) = broken else {
            assert_eq!(result["outcome"], "pass", "{result:#}");
            continue;
        };
        assert_eq!(result["outcome"], "fail", "{result:#}");
        let findings = result["findings"].as_array().unwrap();
        assert_eq!(findings.len(), 1);
        let finding = &findings[0];
        assert_eq!(finding["tape"], "web/tapes/orders.json");
        assert_eq!(
            (&finding["entry"], &finding["side"]),
            (&json!(0), &json!("response"))
        );
        assert_eq!(finding["line"], line);
        let store = Store::open(dir.path().join(".spul/timelines")).unwrap();
        let blob = |name: &str| {
            let hash = finding[name].as_str()?;
            Some(
                store
                    .blobs()
                    .get(&spul_timeline::Hash(hash.into()))
                    .unwrap(),
            )
        };
        assert_eq!(blob("recorded").unwrap(), b"{\"total\": 40}");
        assert_eq!(blob("actual").is_none(), line.contains("no answer"));

        // Its run says the same, and names the run of the tape.
        let run = result["run"].as_str().unwrap();
        assert_eq!(store.run_info(run).unwrap().outcome, RunOutcome::Fail);
        let events = store.events(run, &Query::default()).unwrap();
        let item = events.iter().find(|e| e.body["item"].is_string()).unwrap();
        assert_eq!(item.body["outcome"], "fail");
        let of = store.run_info(item.body["run"].as_str().unwrap()).unwrap();
        assert_eq!((of.outcome, of.test), (RunOutcome::Fail, None));
    }
}

#[tokio::test]
async fn a_checked_service_runs_alone_and_its_own_calls_come_from_the_tape() {
    let dir = repo(BOTH, "");
    let tape = record(dir.path(), "/restock").await;
    let services = tape["entries"].as_array().unwrap().iter();
    let services: Vec<_> = services.map(|e| &e["provenance"]["service"]).collect();
    assert!(services.contains(&&json!("shop")), "{tape:#}");
    let result = check(dir.path(), pricing()).await.unwrap();
    assert_eq!(
        (&result["outcome"], &result["checked"]),
        (&json!("pass"), &json!(1))
    );
    let store = Store::open(dir.path().join(".spul/timelines")).unwrap();
    let run = result["run"].as_str().unwrap();
    let events = store.events(run, &Query::default()).unwrap();
    let item = events.iter().find(|e| e.body["item"].is_string()).unwrap();
    let events = store
        .events(item.body["run"].as_str().unwrap(), &Query::default())
        .unwrap();
    let answered: Vec<_> = events
        .iter()
        .filter(|e| e.body["phase"] == "response" && e.body["url"] == "http://shop/count")
        .map(|e| &e.body["answered_by"]["kind"])
        .collect();
    assert_eq!(answered, [&json!("tape")]);

    // One it did not make then has no answer, and pricing hides that.
    let app = std::fs::read_to_string(dir.path().join("app.py")).unwrap();
    let app = app.replace("self.shop(\"/count\")", "self.shop(\"/recount\")");
    std::fs::write(dir.path().join("app.py"), app).unwrap();
    let error = check(dir.path(), pricing()).await.unwrap_err();
    assert_eq!(error.data.kind, ErrorKind::ToolError);
    assert!(error.message.contains("http://shop/recount"), "{error:?}");
}

#[tokio::test]
async fn a_service_that_hangs_breaks_its_contract() {
    let dir = repo(BOTH, "");
    record(dir.path(), "/orders").await;
    answers(dir.path(), "threading.Event().wait()");
    let result = check_briefly(dir.path(), pricing()).await.unwrap();
    assert_eq!(result["outcome"], "fail", "{result:#}");
    let line = &result["findings"][0]["line"];
    assert_eq!(line, "POST /quote: no answer while Spul waited");
}

#[tokio::test]
async fn a_daemon_that_stops_ends_the_check_and_its_run() {
    let dir = repo(BOTH, "");
    record(dir.path(), "/orders").await;
    answers(dir.path(), "threading.Event().wait()");
    let daemon = std::sync::Arc::new(daemon(dir.path()));
    let checking = tokio::spawn({
        let daemon = daemon.clone();
        async move { daemon.call(Method::ContractCheck, pricing()).await }
    });
    let store = Store::open(dir.path().join(".spul/timelines")).unwrap();
    let begun = || {
        let mut runs = store.runs().unwrap().into_iter();
        // The check's own is `contract-<at>-<n>`.
        runs.find(|r| r.id.starts_with("contract-") && r.id.matches('-').count() == 3)
    };
    for _ in 0..1000 {
        if begun().is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(begun().is_some());
    daemon.shutdown().await;
    let ended = store.runs().unwrap().into_iter();
    let ended = ended.filter(|r| r.id.starts_with("contract-"));
    let ended: Vec<_> = ended.map(|r| r.outcome).collect();
    assert_eq!(ended, [RunOutcome::ToolError; 2]);
    assert!(checking.await.unwrap().is_err());
}

#[tokio::test]
async fn an_answer_that_waited_for_the_clock_still_does() {
    let dir = repo(BOTH, "");
    let (_, daemon) = recording(dir.path());
    let api = start_on(daemon, dir.path()).await.unwrap();
    api.send("shop", "GET", "/poll").await;
    api.call(Method::ClockAdvance, json!({"ms": 1000}))
        .await
        .unwrap();
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
    let result = check(dir.path(), pricing()).await.unwrap();
    assert_eq!(
        (&result["outcome"], &result["checked"]),
        (&json!("pass"), &json!(1))
    );
}

#[tokio::test]
async fn a_contract_check_that_checks_nothing_is_no_pass() {
    let dir = repo(BOTH, "");
    let refused = |params| async {
        let error = check(dir.path(), params).await.unwrap_err();
        (error.data.kind, error.message, error.data.choices)
    };
    let (kind, why, _) = refused(pricing()).await;
    assert_eq!(kind, ErrorKind::ToolError);
    assert!(
        why.contains("no tape holds an answer of pricing's"),
        "{why}"
    );
    record(dir.path(), "/orders").await;

    let (kind, _, choices) = refused(json!({"service": "price", "direction": "receiver"})).await;
    assert_eq!(kind, ErrorKind::NotFound);
    let choices: Vec<_> = choices.unwrap().into_iter().map(|c| c.value).collect();
    assert_eq!(choices, ["pricing", "shop"]);

    let mut one = pricing();
    one["tapes"] = json!(["web/tapes/order.json"]);
    let (kind, why, _) = refused(one.clone()).await;
    assert_eq!(kind, ErrorKind::NotFound);
    assert!(why.contains("web/tapes/order.json"), "{why}");
    one["tapes"] = json!(["../orders.json"]);
    assert_eq!(refused(one.clone()).await.0, ErrorKind::InvalidParams);
    one["tapes"] = json!(["web/tapes/orders.json"]);
    assert_eq!(
        check(dir.path(), one.clone()).await.unwrap()["outcome"],
        "pass"
    );

    one["service"] = json!("shop");
    assert_eq!(refused(one).await.0, ErrorKind::InvalidParams);

    // Nothing makes pricing call another service.
    let (kind, why, _) = refused(json!({"service": "pricing", "direction": "sender"})).await;
    assert_eq!(kind, ErrorKind::ToolError);
    assert!(why.contains("pricing made no call"), "{why}");
    // The test sent the shop its request, so no tape holds it.
    let (kind, why, _) = refused(shop()).await;
    assert_eq!(kind, ErrorKind::ToolError);
    assert!(why.contains("no tape holds an answer of shop's"), "{why}");

    // The state the test starts from cannot be had yet.
    let toml = std::fs::read_to_string(dir.path().join("spul.toml")).unwrap();
    let from = format!("{BOTH}\nsnapshot = \"full\"\nsnapshots.full.setup = \"full.ts\"");
    std::fs::write(dir.path().join("spul.toml"), toml.replace(BOTH, &from)).unwrap();
    assert_eq!(refused(pricing()).await.0, ErrorKind::NotImplemented);
    std::fs::write(dir.path().join("spul.toml"), toml).unwrap();

    // One that does not start answers nothing.
    std::fs::write(dir.path().join("app.py"), "raise SystemExit(1)").unwrap();
    let (kind, why, _) = refused(pricing()).await;
    assert_eq!(kind, ErrorKind::ToolError);
    assert!(why.contains("web/tapes/orders.json"), "{why}");
}

/// A session with a page of the shop's, in front of the services, or `None`
/// without a browser.
async fn behind(dir: &Path) -> Option<Api> {
    let engine = Wired::new(Driver::new(dir), dir.join(".spul/timelines")).unwrap();
    behind_on(engine, dir).await
}

async fn behind_on(engine: Wired, dir: &Path) -> Option<Api> {
    let daemon = Daemon::new(engine.with_browser(Some(browser()?)));
    let params = json!({"test": "@acme/shop::orders"});
    let reply = call(&daemon, Method::SessionNew, params).await.unwrap();
    let api = Api {
        daemon,
        session: reply["session"].as_str().unwrap().into(),
        run: reply["run"].as_str().unwrap().into(),
        reply,
        store: Store::open(dir.join(".spul/timelines")).unwrap(),
    };
    let params = json!({"url": "http://shop/"});
    api.call(Method::AppOpen, params).await.unwrap();
    Some(api)
}

impl Api {
    async fn tap(&self, button: &str) -> Value {
        let locator = json!({"role": "button", "name": button});
        let params = json!({"intent": "tap", "locator": locator});
        self.call(Method::ActPerform, params).await.unwrap()
    }

    /// What the page says, below its buttons.
    async fn says(&self) -> Vec<String> {
        let tree = self.call(Method::TreeGet, json!({})).await.unwrap();
        let mut out = Vec::new();
        said(&tree, &mut out);
        out
    }

    async fn advance(&self, ms: u64) -> Value {
        let params = json!({"ms": ms});
        self.call(Method::ClockAdvance, params).await.unwrap()
    }
}

fn said(node: &Value, out: &mut Vec<String>) {
    match node {
        Value::Object(map) => {
            let name = node["name"].as_str().unwrap_or_default();
            if name.contains(" at ") || name.contains(" until ") {
                out.push(name.into());
            }
            map.values().for_each(|v| said(v, out));
        }
        Value::Array(all) => all.iter().for_each(|v| said(v, out)),
        _ => {}
    }
}

const TIMED: &str = "slice = \"both\"\nclock = { start = \"2026-01-01T00:00:00Z\" }";

#[tokio::test]
async fn a_page_that_waits_for_a_service_that_waits_for_the_clock_still_runs_its_soon_timers() {
    let dir = repo(TIMED, "");
    let Some(api) = behind(dir.path()).await else {
        return;
    };
    let done = api.tap("Soon").await;
    assert_eq!(done["outcome"], "pass", "{done:#}");
    assert_eq!(
        api.says().await,
        ["Quick at 0", "Soon at 5", "Total 40 at 5"]
    );
    // The service's own timer is left to the clock: it is due where it was.
    let moved = api.advance(995).await;
    assert_eq!(moved["to"], 1_000_000_000u64, "{moved:#}");
    assert_eq!(api.says().await.last().unwrap(), "Waited until 1000");
    // The services moved with the page.
    let answered = api.events(Stream::Service).pop().unwrap();
    assert_eq!(answered.body["path"], "/slow", "{answered:?}");
    assert_eq!(answered.t, 1_000_000_000);
    api.end().await;
}

/// A list further down asks for more as it comes into view. The shop answers
/// that at once, and goes on asking pricing.
#[tokio::test]
async fn what_a_scroll_to_the_target_set_going_ends_before_the_action_is_recorded() {
    for world in [BOTH, TIMED] {
        let dir = repo(world, "");
        let page = APP
            .replace(
                "<button onclick=\"load('/asks.js')\">Data</button>",
                "<div style=\"height: 3000px\"></div><button>Far</button><script>
new IntersectionObserver(([far]) => { if (far.isIntersecting) fetch('/more'); })
  .observe(document.querySelector('button:last-of-type'));
</script>",
            )
            .replace(
                "        if self.path == \"/work\":",
                "        if self.path == \"/more\":
            # Asked before this answers, so that it is under way by then.
            url = urllib.parse.urlsplit(os.environ[\"SPUL_SERVICE_PRICING_URL\"])
            asked = http.client.HTTPConnection(url.netloc)
            asked.request(\"GET\", \"/work\")
            threading.Thread(target=lambda: asked.getresponse().read()).start()
            return self.answer(200, {})
        if self.path == \"/work\":",
            );
        assert_eq!(page.matches("/more").count(), 2);
        std::fs::write(dir.path().join("app.py"), page).unwrap();
        let Some(api) = behind(dir.path()).await else {
            return;
        };
        api.tap("Far").await;
        let tapped = api.events(Stream::Action).pop().unwrap().seq;
        let services = api.events(Stream::Service);
        let last = services.last().unwrap();
        assert_eq!(last.body["path"], "/work", "{last:?}");
        assert_eq!(last.body["phase"], "answered", "{last:?}");
        assert!(last.seq < tapped, "{} after {tapped}: {last:?}", last.seq);
        assert_eq!(api.end().await.outcome, RunOutcome::Pass);
    }
}

/// The second request waits for the first at the gate, and the page gives up
/// on it at the first one's answer.
#[tokio::test]
async fn a_request_the_page_gives_up_on_reaches_its_service_and_ends_within_the_action() {
    let dir = repo(TIMED, "");
    let Some(api) = behind(dir.path()).await else {
        return;
    };
    let done = api.tap("Refresh").await;
    assert_eq!(done["outcome"], "pass", "{done:#}");
    assert_eq!(api.says().await, ["Total 40 at 0", "Given up at 0"]);
    let heard = service_events(&api);
    let heard: Vec<_> = heard.iter().skip(2).map(|e| &**e).collect();
    let [.., answered, last] = heard[..] else {
        panic!("{heard:?}");
    };
    assert_eq!(answered, "service:shop answered /orders");
    assert_eq!(last, "service:shop received /slow");
    // Nothing waits for the service, which waits for the clock.
    let moved = api.advance(1000).await;
    assert_eq!(moved["to"], 1_000_000_000u64, "{moved:#}");
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn a_page_opened_on_the_way_to_a_soon_timer_starts_where_the_clock_is() {
    let dir = repo(TIMED, "");
    let Some(api) = behind(dir.path()).await else {
        return;
    };
    // The page leaves when a service answers, before its own timer is due.
    let done = api.tap("Leave").await;
    assert_eq!(done["outcome"], "pass", "{done:#}");
    assert_eq!(api.says().await, ["Next at 10", "Next ran at 25"]);
    // The move went on to where it was going, and the new page with it.
    let moved = api.advance(1).await;
    assert_eq!(moved["to"], 31_000_000, "{moved:#}");
    api.end().await;
}

#[tokio::test]
async fn a_tap_reaches_every_service_behind_the_page_in_one_trace() {
    let dir = repo(TIMED, "env = { EXPORTS = \"1\" }");
    let Some(api) = behind(dir.path()).await else {
        return;
    };
    let opened = service_events(&api);
    assert_eq!(
        opened,
        ["service:shop received /", "service:shop answered /"]
    );
    let done = api.tap("Order").await;
    assert_eq!(done["outcome"], "pass", "{done:#}");
    assert_eq!(api.says().await, ["Total 40 at 0"]);

    let action = api.events(Stream::Action).pop().unwrap();
    let cause = action.seq.to_string();
    let trace = trace_context(0, &cause).trace_id;
    let mut steps = Vec::new();
    for event in api.events(Stream::Service).into_iter().skip(2) {
        assert_eq!(event.cause.as_deref(), Some(&*cause), "{event:?}");
        let origin = event.origin.unwrap();
        assert_eq!(origin.trace_id.as_deref(), Some(&*trace));
        steps.push((origin.process, event.body["path"].clone()));
    }
    let shop = ("service:shop".to_owned(), json!("/orders"));
    let pricing = ("service:pricing".to_owned(), json!("/quote"));
    assert_eq!(steps, [shop.clone(), pricing.clone(), pricing, shop]);
    let spans = api.events(Stream::Span);
    let of_span = |e: &Event| (e.cause.clone(), e.body["name"].clone());
    let spans: Vec<_> = spans.iter().map(of_span).collect();
    assert_eq!(spans, [(Some(cause.clone()), json!("POST /quote"))]);
    // The page's own request is told once, by the browser.
    let calls = api.events(Stream::Network);
    let calls: Vec<_> = calls
        .iter()
        .filter(|e| e.cause.as_deref() == Some(&*cause))
        .map(|e| {
            assert!(e.body.get("answered_by").is_none());
            let process = e.origin.clone().unwrap().process;
            (process, e.body["phase"].clone(), e.body["url"].clone())
        })
        .collect();
    let step =
        |process: &str, phase: &str, url: &str| (process.to_owned(), json!(phase), json!(url));
    let (order, quote) = ("http://shop/orders", "http://pricing/quote");
    assert_eq!(
        calls,
        [
            step("browser", "request", order),
            step("service:shop", "request", quote),
            step("service:shop", "response", quote),
            step("browser", "response", order),
        ]
    );
    let quoted = json!({"stream": "service", "process": "service:pricing", "kind": "request",
                        "phase": "received", "path": "/quote"});
    assert_eq!(api.once(quoted).await["outcome"], "pass");
    // A request can be sent in from outside it as well.
    let sent = api.send("shop", "POST", "/orders").await;
    assert_eq!(sent["body"], json!({"total": 40}));
    let run = api.end().await;
    assert_eq!(run.outcome, RunOutcome::Pass);
    assert!(run.nondeterminism.is_empty(), "{:?}", run.nondeterminism);
}

/// A shop that answers at once at `/`, and elsewhere a second later, as one
/// does that tries a failed call again.
const WAITS_TO_ANSWER: &str = r#"
import http.server, os, subprocess, sys, threading, time

PAGE = """<!doctype html><meta charset=utf-8><body><a href=/later>Go</a>
<form method=post action=/sent><button>Send</button></form>
<button id=time>Time</button><button id=soon>Soon</button><a href=/hour>Hour</a>
<h1></h1><p id=saved>Saved it</p><script>
setTimeout(() => document.querySelector('#saved').remove(), 3000);
document.querySelector('#soon').onclick = () =>
  setTimeout(() => location.assign('/twice'), 5000);
document.querySelector('#time').onclick = () =>
  document.querySelector('h1').textContent =
    location.pathname + ' at ' + (Date.now() - Date.parse('2026-01-01T00:00:00Z'));
</script>"""

def work(seconds):
    # No probe hears of it.
    subprocess.run([sys.executable, "-S", "-c", f"import time; time.sleep({seconds})"],
                   env={k: v for k, v in os.environ.items() if not k.startswith(("PYTHON", "SPUL"))})

seen = set()
threading.Thread(target=lambda: time.sleep(3600), daemon=True).start()

class Web(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args): pass
    def do_GET(self):
        waits = {"/": [], "/healthz": [], "/twice": [1, 2], "/hour": [3600], "/slow": [],
                 "/guarded": [], "/broken": [1], "/again": [2] if "/again" in seen else []}
        seen.add(self.path)
        for s in waits.get(self.path, [1]):
            time.sleep(s)
        if self.path == "/slow": work(4)
        if self.path == "/guarded":
            guard = threading.Timer(10, lambda: None)
            guard.start()
            work(0.5)
            guard.cancel()
        if self.path == "/broken": return self.connection.close()
        # Chrome asks for a page again on the way back unless it got a 200,
        # and Firefox when it may not store it.
        status = 203 if self.path == "/again" else 200
        self.rfile.read(int(self.headers.get("content-length", 0)))
        self.send_response(status)
        self.send_header("content-type", "text/html")
        if status == 203: self.send_header("cache-control", "no-store")
        self.send_header("content-length", str(len(PAGE)))
        self.end_headers()
        self.wfile.write(PAGE.encode())
    do_POST = do_GET

http.server.ThreadingHTTPServer(("127.0.0.1", int(os.environ["PORT"])), Web).serve_forever()
"#;

/// A session with a page of it.
async fn waiting_to_answer() -> Option<(tempfile::TempDir, Api)> {
    let dir = repo(TIMED, "");
    std::fs::write(dir.path().join("app.py"), WAITS_TO_ANSWER).unwrap();
    let api = behind(dir.path()).await?;
    Some((dir, api))
}

impl Api {
    async fn open(&self, path: &str) -> Result<Value, Error> {
        let params = json!({"url": format!("http://shop{path}")});
        self.call(Method::AppOpen, params).await
    }

    async fn follow(&self, link: &str) -> Result<Value, Error> {
        let locator = json!({"role": "link", "name": link});
        let params = json!({"intent": "tap", "locator": locator});
        self.call(Method::ActPerform, params).await
    }

    /// Where the page is and what it has for the time.
    async fn time(&self) -> String {
        self.tap("Time").await;
        self.says().await.pop().unwrap()
    }

    async fn shows(&self, text: &str) -> bool {
        let tree = self.call(Method::TreeGet, json!({})).await.unwrap();
        tree.to_string().contains(text)
    }
}

#[tokio::test]
async fn a_service_that_waits_before_it_answers_a_page_gets_the_time() {
    let Some((_dir, api)) = waiting_to_answer().await else {
        return;
    };
    api.open("/first").await.unwrap();
    assert_eq!(api.time().await, "/first at 1000");
    let gone = api.follow("Go").await.unwrap();
    assert_eq!(gone["outcome"], "pass", "{gone}");
    assert_eq!(api.time().await, "/later at 2000");
    api.tap("Send").await;
    assert_eq!(api.time().await, "/sent at 3000");
    // What the page set as it loaded has as long to go as it said.
    assert!(api.shows("Saved it").await);
    api.advance(2999).await;
    assert!(api.shows("Saved it").await);
    api.advance(1).await;
    assert!(!api.shows("Saved it").await);
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn going_back_to_a_page_that_waits_ends_once_it_is_there() {
    let Some((_dir, api)) = waiting_to_answer().await else {
        return;
    };
    api.open("/again").await.unwrap();
    api.follow("Go").await.unwrap();
    assert_eq!(api.time().await, "/later at 1000");
    let back = json!({"event": "back"});
    api.call(Method::AppLifecycle, back).await.unwrap();
    assert_eq!(api.time().await, "/again at 3000");
    // A page that the browser kept stood still meanwhile, and so did its timers.
    api.open("/kept").await.unwrap();
    api.advance(1000).await;
    api.follow("Go").await.unwrap();
    assert_eq!(api.time().await, "/later at 6000");
    let back = json!({"event": "back"});
    api.call(Method::AppLifecycle, back).await.unwrap();
    assert_eq!(api.time().await, "/kept at 6000");
    api.advance(1999).await;
    assert!(api.shows("Saved it").await);
    api.advance(1).await;
    assert!(!api.shows("Saved it").await);
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn an_advance_that_leads_to_a_page_that_waits_ends_once_it_is_there() {
    let Some((_dir, api)) = waiting_to_answer().await else {
        return;
    };
    api.tap("Soon").await;
    let moved = api.advance(5000).await;
    assert_eq!(moved["to"], 8_000_000_000_u64, "{moved}");
    assert_eq!(api.time().await, "/twice at 8000");
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn a_page_whose_service_is_at_work_leaves_the_clock_where_it_is() {
    let Some((_dir, api)) = waiting_to_answer().await else {
        return;
    };
    for path in ["/slow", "/guarded"] {
        api.open(path).await.unwrap();
        assert_eq!(api.time().await, format!("{path} at 0"));
    }
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn a_page_opened_after_one_that_never_came_has_the_time() {
    let Some((_dir, api)) = waiting_to_answer().await else {
        return;
    };
    api.open("/broken").await.unwrap_err();
    api.open("/").await.unwrap();
    assert_eq!(api.time().await, "/ at 1000");
    api.end().await;
}

#[tokio::test]
async fn a_page_that_waits_for_an_hour_has_not_settled() {
    let Some((_dir, api)) = waiting_to_answer().await else {
        return;
    };
    let error = api.follow("Hour").await.unwrap_err();
    assert_eq!(error.data.kind, ErrorKind::NotIdle, "{error:?}");
    let wanted = "the next page waits for the session's services";
    assert!(error.message.contains(wanted), "{error:?}");
}

/// A form without JavaScript sends its file as it loads the next page. Chrome
/// does not tell a file's bytes of a request that it holds.
#[tokio::test]
async fn a_form_the_page_posts_itself_brings_its_file_to_the_service() {
    let dir = repo(TIMED, "");
    let page = APP
        .replace(
            "<button onclick=\"load('/asks.js')\">Data</button>",
            "<form method=post enctype=multipart/form-data><input type=file name=photo aria-label=Photo>
<button formaction=/sent#top>Send</button> <button formaction=/moved>Move</button> <button formaction=/kept>Keep</button>
<button formaction=/broken>Break</button></form><script>
const photo = new DataTransfer();
photo.items.add(new File([new Uint8Array(300000).map((_, i) => i * 7)], 'mug.png'));
document.querySelector('input').files = photo.files;
</script>",
        )
        .replace(
            "        if self.path == \"/orders\":
            try:",
            "        if self.path == \"/broken\":
            return self.connection.shutdown(socket.SHUT_RDWR)
        if self.path == \"/moved\":
            self.send_response(307)
            self.send_header(\"location\", \"/sent\")
            self.send_header(\"content-length\", \"0\")
            return self.end_headers()
        if self.path in (\"/sent\", \"/kept\"):
            photo = bytes(i * 7 % 256 for i in range(300000))
            whole = b'filename=\"mug.png\"' in body and photo in body
            if self.path == \"/sent\":
                return self.answer(200, b\"<h1>Sent whole at 0</h1>\" if whole else b\"Cut\", \"text/html\")
            self.send_response(303)
            self.send_header(\"location\", \"/done\" if whole else \"/cut\")
            self.send_header(\"content-length\", \"0\")
            return self.end_headers()
        if self.path == \"/orders\":
            try:",
        )
        .replace(
            "        if self.path == \"/next\":",
            "        if self.path == \"/done\":
            return self.answer(200, b\"<h1>Kept whole at 0</h1>\", \"text/html\")
        if self.path == \"/next\":",
        );
    assert_eq!(page.matches("/done").count(), 2);
    assert_eq!(page.matches("formaction").count(), 4);
    std::fs::write(dir.path().join("app.py"), page).unwrap();
    for (button, says, steps) in [
        (
            "Send",
            "Sent whole at 0",
            &[
                ("POST", "/sent", Value::Null),
                ("POST", "/sent", json!(200)),
            ][..],
        ),
        (
            "Move",
            "Sent whole at 0",
            &[
                ("POST", "/moved", Value::Null),
                ("POST", "/moved", json!(307)),
                ("POST", "/sent", Value::Null),
                ("POST", "/sent", json!(200)),
            ],
        ),
        (
            "Keep",
            "Kept whole at 0",
            &[
                ("POST", "/kept", Value::Null),
                ("POST", "/kept", json!(303)),
                ("GET", "/done", Value::Null),
                ("GET", "/done", json!(200)),
            ],
        ),
    ] {
        let Some(api) = behind(dir.path()).await else {
            return;
        };
        let done = api.tap(button).await;
        assert_eq!(done["outcome"], "pass", "{done:#}");
        assert_eq!(api.says().await, [says]);
        let tapped = api.events(Stream::Action).pop().unwrap().seq.to_string();
        let calls = api.events(Stream::Network);
        let calls: Vec<_> = calls
            .iter()
            .filter(|e| e.cause.as_deref() == Some(&*tapped))
            .map(|e| {
                let url = e.body["url"].as_str().unwrap();
                let path = url.strip_prefix("http://shop").unwrap();
                let path = path.trim_end_matches("#top");
                (
                    e.body["method"].as_str().unwrap(),
                    path,
                    e.body["status"].clone(),
                )
            })
            .collect();
        // Firefox does not tell of a redirect it was given:
        // <https://bugzilla.mozilla.org/show_bug.cgi?id=2087477>.
        let firefox = browser().is_some_and(|b| b.browser == BrowserKind::Firefox);
        let steps = steps
            .iter()
            .filter(|s| !firefox || (s.2 != 303 && s.2 != 307));
        assert_eq!(calls, steps.cloned().collect::<Vec<_>>());
        let run = api.end().await;
        assert_eq!(run.outcome, RunOutcome::Pass);
        assert!(run.nondeterminism.is_empty(), "{:?}", run.nondeterminism);
    }
    // A service that hangs up fails the request, as it does any other.
    let Some(api) = behind(dir.path()).await else {
        return;
    };
    api.tap("Break").await;
    let calls = api.events(Stream::Network);
    let failed = calls.iter().find(|e| e.body["phase"] == "error").unwrap();
    assert_eq!(failed.body["url"], "http://shop/broken");
    assert!(
        ["net::ERR_FAILED", "NS_ERROR_ABORT"].contains(&failed.body["error"].as_str().unwrap()),
        "{failed:?}"
    );
    api.end().await;
}

/// The page's gate has no say over a call between services, so its error is
/// written at once, and as the caller's.
#[tokio::test]
async fn a_call_that_fails_behind_the_page_is_told_as_its_services() {
    let fault = r#"faults = [{ kind = "partition", between = ["shop", "pricing"] }]"#;
    let dir = repo(&format!("{TIMED}\n{fault}"), "");
    let Some(api) = behind(dir.path()).await else {
        return;
    };
    api.tap("Order").await;
    let calls = api.events(Stream::Network);
    let failed: Vec<_> = calls
        .iter()
        .filter(|e| e.body["phase"] == "error")
        .map(|e| (e.origin.clone().unwrap().process, e.body["url"].clone()))
        .collect();
    let quote = json!("http://pricing/quote");
    assert_eq!(failed, [("service:shop".to_owned(), quote)]);
    api.end().await;
}

/// A world on the clock with these faults.
fn timed(faults: &str) -> tempfile::TempDir {
    repo(&format!("{TIMED}\nfaults = [{faults}]"), "")
}

/// The phase, status and faults of each step of the page's own requests to
/// `path`.
fn page_steps(api: &Api, path: &str) -> Vec<(Value, Value, Vec<String>)> {
    let url = format!("http://shop{path}");
    let steps = api.events(Stream::Network).into_iter();
    let steps = steps.filter(|e| e.body["url"] == *url);
    steps
        .map(|e| {
            let faults = e.body["faults"].as_array().into_iter().flatten();
            let faults = faults.map(|f| f["kind"].as_str().unwrap().to_owned());
            assert!(e.body.get("answered_by").is_none());
            let status = e.body.get("status").cloned().unwrap_or_default();
            (e.body["phase"].clone(), status, faults.collect())
        })
        .collect()
}

#[tokio::test]
async fn a_fault_answers_what_the_page_asks_once_the_clock_says_so() {
    let dir = timed(
        r#"{ kind = "latency", match = { url = "http://shop/orders", from = "browser" }, ms = 2000 },
           { kind = "answer", match = { url = "http://shop/orders", from = "browser" },
             status = 201, json = { total = 7 }, times = 1 }"#,
    );
    let Some(api) = behind(dir.path()).await else {
        return;
    };
    api.tap("Order").await;
    assert_eq!(api.says().await, [""; 0]);
    let now = api.call(Method::ClockNow, json!({})).await.unwrap();
    assert_eq!(now["next_due"], json!(2_000_000_000));
    api.advance(2000).await;
    assert_eq!(api.says().await, ["Total 7 at 2000"]);
    let asked = |api: &Api| {
        let events = service_events(api);
        events.iter().filter(|e| e.contains("/orders")).count()
    };
    assert_eq!(asked(&api), 0, "the shop never had it");
    // The next one is only late: the shop answers it.
    api.tap("Order").await;
    api.advance(2000).await;
    assert_eq!(api.says().await, ["Total 7 at 2000", "Total 40 at 4000"]);
    assert_eq!(asked(&api), 2);
    let both = vec!["latency".to_owned(), "answer".to_owned()];
    let late = vec!["latency".to_owned()];
    assert_eq!(
        page_steps(&api, "/orders"),
        [
            (json!("request"), json!(null), vec![]),
            (json!("response"), json!(201), both),
            (json!("request"), json!(null), vec![]),
            (json!("response"), json!(201), late),
        ]
    );
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn a_fault_answers_or_drops_what_the_page_asks_at_once() {
    let dir = timed(
        r#"{ kind = "answer", match = { url = "http://shop/orders" }, status = 200, json = { total = 7 }, times = 1 },
           { kind = "drop", match = { url = "http://shop/work" } }"#,
    );
    let Some(api) = behind(dir.path()).await else {
        return;
    };
    api.tap("Order").await;
    api.tap("Work").await;
    assert_eq!(api.says().await, ["Total 7 at 0"]);
    let steps = page_steps(&api, "/orders");
    assert_eq!(steps[1].2, ["answer"]);
    let steps = page_steps(&api, "/work");
    let phases: Vec<_> = steps.iter().map(|s| s.0.clone()).collect();
    assert_eq!(phases, [json!("request"), json!("error")]);
    assert_eq!(steps[1].2, ["drop"]);
    let opened = ["service:shop received /", "service:shop answered /"];
    assert_eq!(service_events(&api), opened);
    api.end().await;
}

/// Chrome tells of the question it asks first, and Firefox does not.
#[tokio::test]
async fn a_fault_on_another_origin_is_not_used_up_by_the_browser_s_own_question() {
    let dir = timed(
        r#"{ kind = "latency", match = { url = "http://pricing/quote" }, ms = 1000 },
           { kind = "answer", match = { url = "http://pricing/quote" }, status = 200, times = 1,
             headers = { "access-control-allow-origin" = "*" }, json = { total = 7 } }"#,
    );
    let app = dir.path().join("app.py");
    let page = APP
        .replace(
            "fetch('/orders', { method: 'POST',",
            "fetch('http://pricing/quote', { method: 'POST', headers: { 'content-type': 'application/json' },",
        )
        .replace(
            "    def do_POST(self):",
            "    def do_OPTIONS(self):
        self.send_response(204)
        self.send_header('access-control-allow-origin', '*')
        self.send_header('access-control-allow-headers', 'content-type')
        self.end_headers()
    def do_POST(self):",
        );
    std::fs::write(app, page).unwrap();
    let Some(api) = behind(dir.path()).await else {
        return;
    };
    api.tap("Order").await;
    assert_eq!(api.says().await, [""; 0]);
    api.advance(1000).await;
    assert_eq!(api.says().await, ["Total 7 at 1000"]);
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

/// The test would otherwise run, and pass, without the fault.
#[tokio::test]
async fn a_fault_the_page_s_request_cannot_meet_yet_is_a_tool_error() {
    let dir = timed(r#"{ kind = "reorder", match = { url = "http://shop/orders" }, window = 2 }"#);
    let Some(api) = behind(dir.path()).await else {
        return;
    };
    let params = json!({"intent": "tap", "locator": {"role": "button", "name": "Order"}});
    let error = api.call(Method::ActPerform, params).await.unwrap_err();
    assert_eq!(error.data.kind, ErrorKind::ToolError);
    assert!(error.message.contains("a reorder fault"), "{error:?}");
    assert_eq!(api.end().await.outcome, RunOutcome::ToolError);
    let logged = api.events(Stream::Log);
    let says = |e: &Event| e.body.to_string().contains("a reorder fault");
    assert!(logged.iter().any(says), "{logged:?}");
}

#[tokio::test]
async fn a_page_settles_while_a_service_it_asked_waits_for_the_clock() {
    let dir = repo(TIMED, "");
    let Some(api) = behind(dir.path()).await else {
        return;
    };
    api.tap("Wait").await;
    assert_eq!(api.says().await, ["Quick at 0"]);
    // It goes on being usable.
    api.tap("Order").await;
    assert_eq!(api.says().await, ["Quick at 0", "Total 40 at 0"]);
    let now = api.call(Method::ClockNow, json!({})).await.unwrap();
    assert_eq!(now["next_due"], json!(1_000_000_000));
    let moved = api.advance(400).await;
    assert_eq!((&moved["fired"], &moved["pending"]), (&json!(0), &json!(1)));
    let params = json!({"to": "next_timer"});
    let moved = api.call(Method::ClockAdvance, params).await.unwrap();
    assert_eq!(moved["to"], json!(1_000_000_000));
    assert_eq!(
        api.says().await,
        ["Quick at 0", "Total 40 at 0", "Waited until 1000"]
    );
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

/// The page is kept from saying what it waits for until its services have
/// answered all they can.
#[tokio::test]
async fn a_page_settles_when_it_says_what_it_waits_for_late() {
    let dir = repo(TIMED, "");
    let Some(api) = behind(dir.path()).await else {
        return;
    };
    api.tap("Hang").await;
    assert_eq!(api.says().await, ["Quick at 0"]);
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn the_page_and_its_services_move_through_an_advance_together() {
    let dir = repo(TIMED, "");
    let Some(api) = behind(dir.path()).await else {
        return;
    };
    api.tap("Later").await;
    api.tap("Wait").await;
    let moved = api.advance(5000).await;
    assert_eq!(moved["to"], json!(5_000_000_000_u64));
    assert_eq!(moved["fired"], json!(2));
    assert_eq!(
        api.says().await,
        ["Quick at 0", "Total 40 at 500", "Waited until 1000"]
    );
    // One move, however many timers it stopped at.
    let clocks = api.events(Stream::Clock);
    assert_eq!(clocks.len(), 2, "{clocks:?}");
    let quoted = api.events(Stream::Service);
    let quoted = quoted.iter().find(|e| e.body["path"] == "/quote").unwrap();
    assert_eq!(quoted.t, 500_000_000);
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn work_is_waited_for_while_an_earlier_request_waits_for_the_clock() {
    let dir = repo(TIMED, "");
    let Some(api) = behind(dir.path()).await else {
        return;
    };
    api.tap("Wait").await;
    api.tap("Work").await;
    assert_eq!(api.says().await, ["Quick at 0", "Worked at 0"]);
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

/// Two hundred and fifty stops: waiting to be sure at each that the service
/// stands still would take longer than a call may.
#[tokio::test]
async fn a_page_that_ticks_moves_on_while_a_service_waits() {
    let dir = repo(TIMED, "");
    let Some(api) = behind(dir.path()).await else {
        return;
    };
    api.tap("Minute").await;
    api.tap("Tick").await;
    let moved = api.advance(4000).await;
    assert_eq!(moved["fired"], json!(250));
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn whatever_waits_for_an_answer_can_wait_for_the_clock() {
    let dir = repo(TIMED, "");
    let Some(api) = behind(dir.path()).await else {
        return;
    };
    // An image, beside a background the page does not wait for.
    api.tap("Picture").await;
    api.tap("Embed").await;
    // The page knows a redirect by where it began.
    api.tap("Away").await;
    api.tap("Order").await;
    assert_eq!(api.says().await, ["Total 40 at 0"]);
    api.advance(1000).await;
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

/// The code itself, what it needs, or what it awaits before it is done.
#[tokio::test]
async fn code_on_demand_can_wait_for_the_clock() {
    let dir = repo(TIMED, "");
    for (button, before, after) in [
        (
            "Chunk",
            &[][..],
            &["Has chunk at 1000", "Loaded at 1000"][..],
        ),
        (
            "Page",
            &[],
            &["Has chunk at 1000", "Has page at 1000", "Loaded at 1000"],
        ),
        (
            "Data",
            &["Asking at 0"],
            &["Asking at 0", "Has data at 1000", "Loaded at 1000"],
        ),
    ] {
        let Some(api) = behind(dir.path()).await else {
            return;
        };
        api.tap(button).await;
        assert_eq!(api.says().await, before, "{button}");
        api.advance(1000).await;
        assert_eq!(api.says().await, after, "{button}");
        assert_eq!(api.end().await.outcome, RunOutcome::Pass);
    }
}

#[tokio::test]
async fn a_request_sent_in_settles_the_page_too() {
    let dir = repo(TIMED, "");
    let Some(api) = behind(dir.path()).await else {
        return;
    };
    api.tap("Listen").await;
    api.send("shop", "POST", "/publish").await;
    assert_eq!(api.says().await, ["News at 0"]);
    // What the page does about it follows from it.
    let service = api.events(Stream::Service);
    let worked = service.iter().find(|e| e.body["path"] == "/work").unwrap();
    assert_eq!(worked.cause.as_deref(), Some("send-1"));
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn snapshots_in_front_of_services_are_refused() {
    let dir = repo(TIMED, "");
    let Some(api) = behind(dir.path()).await else {
        return;
    };
    let saved = api.call(
        Method::SnapshotSave,
        json!({"name": "a", "setup": "a", "inputs": "0"}),
    );
    let error = saved.await.unwrap_err();
    assert_eq!(error.data.kind, ErrorKind::NotImplemented, "{error:?}");
    let restored = api.call(Method::SnapshotRestore, json!({"id": "0"}));
    let error = restored.await.unwrap_err();
    assert_eq!(error.data.kind, ErrorKind::NotImplemented, "{error:?}");
}

#[tokio::test]
async fn a_shutdown_as_a_session_starts_stops_its_services() {
    let Some(options) = browser() else { return };
    let dir = repo(TIMED, "env = { LISTENS_LATE = \"1\" }");
    let engine = Wired::new(Driver::new(dir.path()), dir.path().join(".spul/timelines")).unwrap();
    let daemon = std::sync::Arc::new(Daemon::new(engine.with_browser(Some(options))));
    let starting = daemon.clone();
    let params = json!({"test": "@acme/shop::orders"});
    let started = tokio::spawn(async move { call(&starting, Method::SessionNew, params).await });
    let config = std::fs::read_to_string(dir.path().join("spul.toml")).unwrap();
    let port = config.lines().find_map(|l| l.strip_prefix("port = "));
    let shop = ("127.0.0.1", port.unwrap().parse::<u16>().unwrap());
    // The shop listens, and pricing does not yet.
    while std::net::TcpStream::connect(shop).is_err() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    daemon.shutdown().await;
    let error = started.await.unwrap().unwrap_err();
    assert!(error.message.contains("shut"), "{error:?}");
    assert!(std::net::TcpStream::connect(shop).is_err());
}

#[tokio::test]
async fn a_page_in_front_of_services_plays_the_same_twice() {
    let dir = repo(TIMED, "");
    if behind(dir.path()).await.map(drop).is_none() {
        return;
    }
    same_twice(|| async {
        let api = behind(dir.path()).await.unwrap();
        api.tap("Order").await;
        api.tap("Wait").await;
        api.tap("Both").await;
        api.advance(2000).await;
        api
    })
    .await;
}

#[tokio::test]
async fn a_service_that_calls_what_nothing_answers_fails_the_page_s_next_check() {
    let dir = repo("slice = \"shop\"", "");
    let Some(api) = behind(dir.path()).await else {
        return;
    };
    api.tap("Ask").await;
    let received = json!({"stream": "service", "process": "service:shop", "phase": "received",
                          "path": "/ask"});
    let checked = api.once(received).await;
    assert_eq!(checked["outcome"], "fail");
    let detail = checked["detail"].as_str().unwrap();
    assert!(detail.contains("GET http://pricing/healthz"), "{detail}");
    assert_eq!(api.end().await.outcome, RunOutcome::Fail);
}

/// Once Spul could not answer a service, what the app does says nothing of it: a
/// check that would fail gives Spul's error, with a page and without.
#[tokio::test]
async fn a_check_after_a_call_spul_could_not_answer_is_no_failure_of_the_apps() {
    // Which of the two answers cannot be told.
    let world = "slice = \"shop\"\n\
                 [world.fixtures.one]\nmatch = { url = \"http://pricing/*z\" }\n\
                 response = { json = { total = 1 } }\n\
                 [world.fixtures.two]\nmatch = { url = \"http://pricing/h*\" }\n\
                 response = { json = { total = 2 } }";
    let dir = repo(world, "");
    let never = json!({"stream": "service", "process": "service:shop", "phase": "received",
                       "path": "/never"});
    let history = json!({"predicate": "once", "subject": never});
    let heading = json!({"role": "heading", "name": "Priced"});
    let state = json!({"locator": heading, "expect": {"visible": true}});
    let could_not_tell = |checked: Result<Value, Error>| {
        let error = checked.unwrap_err();
        assert_eq!(error.data.kind, ErrorKind::ToolError, "{error:?}");
        assert!(
            error.message.contains("GET http://pricing/healthz"),
            "{error:?}"
        );
    };

    let api = start(dir.path()).await.unwrap();
    // The shop hangs up, for want of its answer.
    let ask = json!({"service": "shop", "method": "GET", "path": "/ask"});
    could_not_tell(api.call(Method::HttpSend, ask).await);
    could_not_tell(api.call(Method::AssertHistory, history.clone()).await);
    assert_eq!(api.end().await.outcome, RunOutcome::ToolError);

    let Some(api) = behind(dir.path()).await else {
        return;
    };
    let ask = json!({"intent": "tap", "locator": {"role": "button", "name": "Ask"}});
    could_not_tell(api.call(Method::ActPerform, ask).await);
    could_not_tell(api.call(Method::AssertState, state).await);
    could_not_tell(api.call(Method::AssertHistory, history).await);
    assert_eq!(api.end().await.outcome, RunOutcome::ToolError);
}

const TAPED: &str = "tapes = { slice = \"both\" }\nclock = { start = \"2026-01-01T00:00:00Z\" }";

/// Replays the shop's page from its tape, orders, and gives what the run
/// depends on.
async fn replayed(dir: &Path) -> Vec<String> {
    let api = behind(dir).await.unwrap();
    api.tap("Order").await;
    assert_eq!(api.says().await, ["Total 40 at 0"]);
    // No service ran.
    assert_eq!(service_events(&api), [""; 0]);
    let run = api.end().await;
    assert_eq!(run.outcome, RunOutcome::Pass);
    let tape = run.nondeterminism.into_iter();
    tape.filter(|n| n.starts_with("tape ")).collect()
}

#[tokio::test]
async fn a_page_s_tape_is_recorded_from_its_slice_and_replays_without_it() {
    let dir = repo(TAPED, "");
    let (path, engine) = recorder(dir.path());
    let Some(api) = behind_on(engine, dir.path()).await else {
        return;
    };
    api.tap("Order").await;
    assert_eq!(api.says().await, ["Total 40 at 0"]);
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);

    let mut tape: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let problems = errors(Schema::World, "Tape", &tape);
    assert!(problems.is_empty(), "{problems:?}");
    let entries = tape["entries"].as_array().unwrap();
    let asked: Vec<_> = entries
        .iter()
        .map(|e| (e["request"]["url"].as_str().unwrap(), &e["provenance"]))
        .collect();
    let code = Driver::for_repo(dir.path()).slice_code("both").unwrap();
    let by = |service| json!({"service": service, "code": code, "status": "provisional"});
    let (shop, pricing) = (by("shop"), by("pricing"));
    assert_eq!(
        asked,
        [
            ("{app}/", &shop),
            ("{app}/orders", &shop),
            ("http://pricing/quote", &pricing),
        ]
    );

    let provisional = "tape web/tapes/orders.json is provisional";
    let stale = "tape web/tapes/orders.json is stale";
    assert_eq!(replayed(dir.path()).await, [provisional]);

    // A person accepts it, and then a service changes.
    for entry in tape["entries"].as_array_mut().unwrap() {
        entry["provenance"]["status"] = json!("accepted");
        entry["provenance"]["accepted_by"] = json!("sam");
    }
    std::fs::write(&path, tape.to_string()).unwrap();
    assert_eq!(replayed(dir.path()).await, [""; 0]);
    let app = std::fs::read_to_string(dir.path().join("app.py")).unwrap();
    std::fs::write(dir.path().join("app.py"), format!("{app}\n# changed\n")).unwrap();
    assert_eq!(replayed(dir.path()).await, [stale]);

    // Nothing says which code answers now.
    std::fs::write(dir.path().join("app.py"), app).unwrap();
    let toml = std::fs::read_to_string(dir.path().join("spul.toml")).unwrap();
    let none = toml.replace("tapes = { slice = \"both\" }", "");
    std::fs::write(dir.path().join("spul.toml"), none).unwrap();
    assert_eq!(replayed(dir.path()).await, [stale]);
}

#[tokio::test]
async fn a_browserless_session_s_run_records_the_dep_hash_it_was_given() {
    let dir = repo("slice = \"both\"", "");
    let engine = Wired::for_repo(dir.path()).unwrap();
    let hash = format!("sha256:{}", "a".repeat(64));
    let session = Session {
        id: "s-api".into(),
        run: "r-api".into(),
        test: Some("@acme/shop::orders".into()),
        capabilities: Vec::new(),
        fork: None,
        dep_hash: Some(hash.clone()),
        client: SessionClient::None,
    };
    engine.session_started(&session).await.unwrap();
    engine.session_ended(&session).await.unwrap();
    assert_eq!(engine.run_info("r-api").unwrap().dep_hash, Some(hash));
}

#[tokio::test]
async fn a_fork_s_page_and_its_services_leave_the_test_s_tape_alone() {
    let Some(options) = browser() else { return };
    let dir = repo("slice = \"both\"", "");
    // A recording daemon: a fork replays on it too.
    let (path, engine) = recorder(dir.path());
    let engine = engine.with_browser(Some(options));
    let session = Session {
        id: "s-fork".into(),
        run: "r-fork".into(),
        test: Some("@acme/shop::orders".into()),
        capabilities: vec![Capability::Fork],
        fork: Some(ForkPoint {
            run: "r-parent".into(),
            seq: 3,
        }),
        dep_hash: None,
        client: SessionClient::Browser,
    };
    engine.session_started(&session).await.unwrap();
    let params = json!({"session": "s-fork", "url": "http://shop/"});
    let params = serde_json::from_value(params).unwrap();
    engine.app_open(&session, params).await.unwrap();
    engine.session_ended(&session).await.unwrap();
    assert!(!path.exists(), "a fork wrote its test's tape");
}

#[tokio::test]
async fn a_service_s_own_calls_are_replayed_from_a_stale_tape_and_say_so() {
    // Recorded from both, and replayed with pricing taped.
    let world = "slice = \"shop\"\ntapes = { slice = \"both\" }";
    let dir = repo(world, "");
    record(dir.path(), "/orders").await;
    let app = std::fs::read_to_string(dir.path().join("app.py")).unwrap();
    std::fs::write(dir.path().join("app.py"), format!("{app}\n# changed\n")).unwrap();
    let api = start(dir.path()).await.unwrap();
    api.send("shop", "POST", "/orders").await;
    let run = api.end().await;
    assert_eq!(run.outcome, RunOutcome::Pass);
    for what in ["provisional", "stale"] {
        let said = format!("tape web/tapes/orders.json is {what}");
        assert!(run.nondeterminism.contains(&said), "{said}: {run:?}");
    }
}

#[tokio::test]
async fn a_tape_s_slice_that_is_not_declared_is_a_tool_error_in_replay_too() {
    let dir = repo("slice = \"shop\"\ntapes = { slice = \"most\" }", "");
    let error = start(dir.path()).await.err().unwrap();
    assert_eq!(error.data.kind, ErrorKind::ToolError);
    assert!(error.message.contains("most"), "{}", error.message);
}

#[tokio::test]
async fn a_page_s_recording_that_did_not_work_leaves_the_tape_as_it_was() {
    let dir = repo(TAPED, "");
    let (path, engine) = recorder(dir.path());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "before").unwrap();
    let Some(api) = behind_on(engine, dir.path()).await else {
        return;
    };
    api.daemon.shutdown().await;
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "before");

    // It ends with a request unanswered, whatever its checks came to.
    let (_, engine) = recorder(dir.path());
    let api = behind_on(engine, dir.path()).await.unwrap();
    api.tap("Wait").await;
    let locator = json!({"role": "button", "name": "Nothing"});
    let missing = json!({"locator": locator, "expect": {"visible": true}});
    let checked = api.call(Method::AssertState, missing).await;
    assert_ne!(
        checked.map(|r| r["outcome"].clone()).ok(),
        Some(json!("pass"))
    );
    assert_eq!(api.end().await.outcome, RunOutcome::Fail);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "before");
}

#[tokio::test]
async fn the_spans_a_service_exports_are_in_its_run_under_the_request_that_led_to_them() {
    let dir = repo(BOTH, "env = { EXPORTS = \"1\" }");
    let api = start(dir.path()).await.unwrap();
    api.send("shop", "GET", "/ask").await;
    api.send("pricing", "GET", "/quick").await;
    let run = api.end().await;
    assert_eq!(run.outcome, RunOutcome::Pass);
    assert!(run.nondeterminism.is_empty(), "{:?}", run.nondeterminism);

    // Not those of the polls that found it ready.
    let spans = api.events(Stream::Span);
    let names: Vec<_> = spans.iter().map(|e| &e.body["name"]).collect();
    assert_eq!(names, ["GET /healthz", "GET /quick"], "{spans:#?}");
    let causes: Vec<_> = spans.iter().map(|e| e.cause.as_deref()).collect();
    assert_eq!(causes, [Some("send-1"), Some("send-2")]);
    let to = spans[0].body["attributes"]["sent.to"].as_str().unwrap();
    assert!(to.ends_with(&format!("/otlp/{}/pricing", api.run)), "{to}");

    let calls = api.events(Stream::Network);
    let call = calls
        .iter()
        .find(|e| e.body["url"].as_str().unwrap().ends_with("/healthz"))
        .unwrap();
    let (span, call) = (spans[0].origin.as_ref(), call.origin.as_ref());
    let (span, call) = (span.unwrap(), call.unwrap());
    assert_eq!(span.process, "service:pricing");
    assert_eq!(span.span_id.as_deref(), Some("00f067aa0ba902b7"));
    assert_eq!(span.trace_id, call.trace_id);
    assert_eq!(span.parent_span_id, call.span_id);
    // The export itself is Spul's, not a call the service makes.
    let exported = |e: &&Event| e.body.to_string().contains("/v1/traces");
    let all = api.store.events(&api.run, &Query::default()).unwrap();
    assert!(!all.iter().any(|e| exported(&e) && e.stream != Stream::Span));
}

/// A repository whose shop runs alone, on a tape of what pricing answered.
async fn taped_shop(world: &str) -> tempfile::TempDir {
    let dir = repo(BOTH, "");
    record(dir.path(), "/orders").await;
    let path = dir.path().join("spul.toml");
    let toml = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, toml.replace(BOTH, world)).unwrap();
    dir
}

#[tokio::test]
async fn a_promoted_test_has_the_answers_its_services_replayed() {
    let dir = taped_shop("slice = \"shop\"").await;
    let api = start(dir.path()).await.unwrap();
    api.send("shop", "POST", "/orders").await;
    let promote = json!({"name": "orders again", "language": "typescript"});
    let promoted = api.call(Method::SessionPromote, promote).await.unwrap();
    assert_eq!(promoted["tape"], "web/tapes/orders-again.json");
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);

    let params = json!({"client": "none", "test": promoted["test"]});
    let daemon = daemon(dir.path());
    let new = call(&daemon, Method::SessionNew, params).await.unwrap();
    let send = json!({"session": new["session"], "service": "shop", "method": "POST",
                      "path": "/orders", "body": {"lines": [1]}});
    let reply = call(&daemon, Method::HttpSend, send).await.unwrap();
    assert_eq!(reply["body"], json!({"total": 40}), "{reply:#}");
    let end = json!({"session": new["session"]});
    call(&daemon, Method::SessionEnd, end).await.unwrap();
}

#[tokio::test]
async fn a_promoted_test_has_an_answer_that_is_still_held_back() {
    let world = "slice = \"shop\"\nclock = { start = \"2026-01-01T00:00:00Z\" }\n\
                 faults = [{ kind = \"latency\", ms = 2000, match = { url = \"http://pricing/*\" } }]";
    let dir = taped_shop(world).await;
    let api = start(dir.path()).await.unwrap();
    let reply = api.send("shop", "POST", "/orders").await;
    assert_eq!(reply["outcome"], "pending", "{reply:#}");
    let promote = json!({"name": "orders again", "language": "typescript"});
    let promoted = api.call(Method::SessionPromote, promote).await.unwrap();
    assert_eq!(promoted["tape"], "web/tapes/orders-again.json");
    // Nor does the run hide that it was given an answer nobody accepted.
    let run = api.end().await;
    let said = "tape web/tapes/orders.json is provisional".to_owned();
    assert!(
        run.nondeterminism.contains(&said),
        "{:?}",
        run.nondeterminism
    );
}

#[tokio::test]
async fn a_promoted_page_has_the_answers_the_services_behind_it_replayed() {
    let dir = taped_shop("slice = \"shop\"\nclock = { start = \"2026-01-01T00:00:00Z\" }").await;
    let Some(api) = behind(dir.path()).await else {
        return;
    };
    api.tap("Order").await;
    let promote = json!({"name": "orders again", "language": "typescript"});
    let promoted = api.call(Method::SessionPromote, promote).await.unwrap();
    assert_eq!(promoted["tape"], "web/tapes/orders-again.json");
    let tape = std::fs::read_to_string(dir.path().join("web/tapes/orders-again.json")).unwrap();
    let tape: Value = serde_json::from_str(&tape).unwrap();
    assert_eq!(tape["entries"][0]["request"]["url"], "http://pricing/quote");
    api.end().await;
}

#[tokio::test]
async fn a_session_that_records_its_services_cannot_be_promoted() {
    let dir = repo(BOTH, "");
    let (_, daemon) = recording(dir.path());
    let api = start_on(daemon, dir.path()).await.unwrap();
    api.send("shop", "POST", "/orders").await;
    let promote = json!({"name": "orders again", "language": "typescript"});
    let error = api.call(Method::SessionPromote, promote).await.unwrap_err();
    assert_eq!(error.data.kind, ErrorKind::InvalidParams, "{error:?}");
    assert!(error.message.contains("records its tape"), "{error:?}");
    api.end().await;
}

/// Has the tape of the tests' one test say that pricing was asked for
/// `lines`.
fn retape(dir: &Path, lines: Value) {
    let path = dir.join("web/tapes/orders.json");
    let mut tape: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let request = &mut tape["entries"][0]["request"];
    assert_eq!(request["url"], "http://pricing/quote");
    request["body"] = json!(json!({"lines": lines}).to_string());
    std::fs::write(&path, tape.to_string()).unwrap();
}

#[tokio::test]
async fn a_run_says_how_a_service_s_call_differs_from_the_taped_one() {
    let dir = taped_shop("slice = \"shop\"").await;
    let api = start(dir.path()).await.unwrap();
    api.send("shop", "POST", "/orders").await;
    let declared = api.end().await.nondeterminism;
    let said = "tape web/tapes/orders.json answered a request it did not record".to_owned();
    assert!(!declared.contains(&said), "{declared:?}");

    retape(dir.path(), json!([1, 2]));
    let api = start(dir.path()).await.unwrap();
    api.send("shop", "POST", "/orders").await;
    let promote = json!({"name": "orders again", "language": "typescript"});
    let error = api.call(Method::SessionPromote, promote).await.unwrap_err();
    assert_eq!(error.data.kind, ErrorKind::InvalidParams, "{error:?}");
    let how = "$.lines[1] is missing, was 2";
    assert!(error.message.contains(how), "{error:?}");
    let run = api.end().await;
    assert_eq!(run.outcome, RunOutcome::Pass);
    assert!(
        run.nondeterminism.contains(&said),
        "{:?}",
        run.nondeterminism
    );
    let calls = api.events(Stream::Network);
    let steps: Vec<_> = calls
        .iter()
        .filter(|e| e.body["url"] == "http://pricing/quote")
        .map(|e| (e.body["phase"].as_str().unwrap(), e.body["differs"].clone()))
        .collect();
    assert_eq!(steps, [("request", Value::Null), ("response", json!(how))]);
}

#[tokio::test]
async fn a_service_s_call_its_tape_did_not_record_can_fail_the_test() {
    let world = "slice = \"shop\"\ntapes = { slice = \"both\", requests = \"fail\" }";
    let dir = taped_shop(world).await;
    retape(dir.path(), json!([2]));
    let api = start(dir.path()).await.unwrap();
    api.send("shop", "POST", "/orders").await;
    let received = json!({"stream": "service", "process": "service:shop", "phase": "received"});
    let checked = api.once(received).await;
    assert_eq!(checked["outcome"], "fail", "{checked}");
    let detail = checked["detail"].as_str().unwrap();
    let named = "POST http://pricing/quote ($.lines[0] is 1, was 2)";
    assert!(detail.contains(named), "{detail}");
    assert_eq!(api.end().await.outcome, RunOutcome::Fail);
}

#[tokio::test]
async fn a_contract_holds_whatever_values_a_call_has() {
    let world = "slice = \"both\"\ntapes = { requests = \"fail\" }";
    let dir = repo(world, "");
    ordered(dir.path()).await;
    let path = dir.path().join("web/tapes/orders.json");
    let mut tape: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    tape["entries"][1]["request"]["body"] = json!(r#"{"lines":[2]}"#);
    std::fs::write(&path, tape.to_string()).unwrap();
    let checked = check(dir.path(), shop()).await.unwrap();
    assert_eq!(checked["outcome"], "pass", "{checked}");
}

/// Every file under `dir`, as text.
fn files(dir: &Path) -> Vec<(std::path::PathBuf, String)> {
    let mut all = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            all.extend(files(&path));
        } else {
            let text = String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned();
            all.push((path, text));
        }
    }
    all
}

const SECRETS: &str = r#"
[world.redact]
headers = ["x-key"]
query = ["token"]
fields = ["password", "total"]
"#;

#[tokio::test]
async fn what_the_world_redacts_is_in_no_run_and_on_no_tape() {
    let dir = repo(&format!("{BOTH}\n{SECRETS}"), "");
    let (tape, daemon) = recording(dir.path());
    let api = start_on(daemon, dir.path()).await.unwrap();
    let ask = |method: &str, path: &str, body: Value| {
        let headers = json!({"x-key": "hidden-key"});
        let mut params =
            json!({"service": "shop", "method": method, "path": path, "headers": headers});
        if !body.is_null() {
            params["body"] = body;
        }
        api.call(Method::HttpSend, params)
    };
    let body = json!({"lines": [1], "user": {"password": "hidden-word"}});
    // The services and the test see what was sent.
    let reply = ask("POST", "/orders", body).await.unwrap();
    assert_eq!(reply["body"], json!({"total": 40}), "{reply:#}");
    ask("GET", "/slow?token=hidden-token", Value::Null)
        .await
        .unwrap();
    assert_eq!(api.end().await.outcome, RunOutcome::Pass);

    let kept = files(&dir.path().join(".spul/timelines"));
    let all = kept.iter().map(|(path, text)| (path.clone(), text.clone()));
    let taped = std::fs::read_to_string(&tape).unwrap();
    for (path, text) in all.chain([(tape, taped.clone())]) {
        for secret in ["hidden", r#""total":40"#, r#""total": 40"#] {
            assert!(!text.contains(secret), "{}: {text}", path.display());
        }
    }
    // What is not named is there.
    let asked = r#"{"lines":[1],"user":{"password":"spul:redacted"}}"#;
    assert!(kept.iter().any(|(_, text)| text == asked), "{kept:?}");
    let sent = api.events(Stream::Action);
    assert_eq!(sent[0].body["headers"]["x-key"], "spul:redacted");
    assert_eq!(sent[0].body["body"]["user"]["password"], "spul:redacted");
    assert_eq!(sent[1].body["path"], "/slow?token=spul:redacted");
    let taped: Value = serde_json::from_str(&taped).unwrap();
    assert_eq!(taped["entries"][0]["request"]["body"], asked);
}

/// A shop and a tape for it, recorded with secrets on it, in a repository
/// whose world now redacts them.
async fn redacting() -> tempfile::TempDir {
    let dir = repo(BOTH, "");
    record(dir.path(), "/orders").await;
    let config = dir.path().join("spul.toml");
    let toml = std::fs::read_to_string(&config).unwrap();
    std::fs::write(&config, format!("{toml}\n{SECRETS}")).unwrap();
    dir
}

#[tokio::test]
async fn a_promoted_test_has_nothing_the_world_redacts() {
    let dir = redacting().await;
    let api = start(dir.path()).await.unwrap();
    let send = json!({"service": "shop", "method": "POST", "path": "/orders?token=hidden",
        "headers": {"x-key": "hidden"}, "body": {"password": "hidden", "lines": [1]}});
    api.call(Method::HttpSend, send).await.unwrap();
    let promote = json!({"name": "orders again", "language": "typescript"});
    let promoted = api.call(Method::SessionPromote, promote).await.unwrap();
    api.end().await;
    let code = promoted["code"].as_str().unwrap();
    assert!(!code.contains("hidden"), "{code}");
    assert!(code.contains("spul:redacted"), "{code}");
}

#[tokio::test]
async fn an_answer_stays_accepted_when_the_world_starts_to_redact() {
    let dir = redacting().await;
    let path = dir.path().join("web/tapes/orders.json");
    let mut tape: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    tape["entries"][0]["provenance"]["status"] = json!("accepted");
    tape["entries"][0]["provenance"]["accepted_by"] = json!("sam");
    std::fs::write(&path, tape.to_string()).unwrap();
    let again = record(dir.path(), "/orders").await;
    let entry = &again["entries"][0];
    assert_eq!(entry["provenance"]["accepted_by"], "sam", "{entry:#}");
    assert_eq!(entry["response"]["body"], r#"{"total": "spul:redacted"}"#);
}

#[tokio::test]
async fn a_run_is_kept_as_its_session_s_world_says() {
    let dir = redacting().await;
    let api = start(dir.path()).await.unwrap();
    let send = json!({"service": "shop", "method": "GET", "path": "/up?token=hidden?token=b"});
    api.call(Method::HttpSend, send).await.unwrap();
    // An editor is half way through saving it.
    std::fs::write(dir.path().join("spul.toml"), "[world").unwrap();
    api.end().await;
    let kept = dir.path().join(".spul/timelines/forks");
    let kept = std::fs::read_to_string(kept.join(format!("{}.json", api.run))).unwrap();
    assert!(kept.contains("/up?token=spul:redacted"), "{kept}");
}

#[tokio::test]
async fn a_broken_contract_is_shown_without_what_the_world_redacts() {
    let dir = redacting().await;
    let gone = r#"{\"total\""#;
    let with = r#"{\"gone\": 1, \"total\""#;
    rewrite(dir.path(), "web/tapes/orders.json", gone, with);
    let result = check(dir.path(), pricing()).await.unwrap();
    let store = Store::open(dir.path().join(".spul/timelines")).unwrap();
    for side in ["recorded", "actual"] {
        let hash = result["findings"][0][side].as_str().unwrap();
        let body = store
            .blobs()
            .get(&spul_timeline::Hash(hash.into()))
            .unwrap();
        let body = String::from_utf8(body).unwrap();
        assert!(body.contains(r#""total": "spul:redacted""#), "{body}");
    }
}
