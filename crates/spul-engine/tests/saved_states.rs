//! Snapshots of a slice (`spec/world.md`): a session starts from what the
//! databases and the browser of another held, and a check says whether it
//! works. Skipped where the machine has no Postgres or no Redis, unless
//! `SPUL_REQUIRE_POSTGRES` or `SPUL_REQUIRE_REDIS` is `1`.

use std::{path::Path, sync::Arc, time::Duration};

use common::free_port;
use serde_json::{json, Value};
use spul_browser::browser::LaunchOptions;
use spul_build::driver::Driver;
use spul_daemon::{Daemon, Dispatch};
use spul_engine::Wired;
use spul_protocol::{
    protocol::{Error, ErrorKind, Method},
    timeline::Stream,
    validate::{errors, Schema},
};
use spul_timeline::{Query, Store, TimelineReader};

mod common;

/// A site to sign in to. It keeps who did in Redis, and each time they did in
/// Postgres. With `FORGETS` it keeps who did in its own memory.
const APP: &str = r#"
import http.server, json, os, socket, subprocess, time, urllib.parse

memory = {}

def redis(*words):
    at = urllib.parse.urlsplit(os.environ["REDIS_URL"])
    with socket.create_connection((at.hostname, at.port)) as server:
        said = "".join(f"${len(word)}\r\n{word}\r\n" for word in words)
        server.sendall(f"*{len(words)}\r\n{said}".encode())
        return server.recv(999).decode().split("\r\n")

def sql(text):
    ask = [os.environ["PSQL"], "-XAtq", "-c", text, os.environ["DATABASE_URL"]]
    return subprocess.run(ask, capture_output=True, text=True, check=True, stdin=subprocess.DEVNULL).stdout.strip()

PAGE = """<title>Shop</title><button onclick="fetch('/sign-in', { method: 'POST' }).then(() => location.reload())">Sign in</button><h1>%s</h1>"""

class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args): pass
    def answer(self, body, kind="application/json", cookie=None):
        self.send_response(200)
        self.send_header("content-type", kind)
        self.send_header("content-length", str(len(body)))
        if cookie:
            self.send_header("set-cookie", cookie)
        self.end_headers()
        self.wfile.write(body.encode())
    def name(self):
        sid = (self.headers["cookie"] or "").partition("sid=")[2]
        if "FORGETS" in os.environ:
            return memory.get(sid)
        said = redis("GET", "session:" + sid)
        return said[1] if len(said) > 2 else None
    def do_GET(self):
        if self.path == "/me":
            visits = sql("SELECT coalesce(string_agg(extract(epoch FROM at)::bigint::text, ' ' ORDER BY id), '') FROM visits")
            return self.answer(json.dumps({"name": self.name(), "visits": visits}))
        self.answer(PAGE % ("Hello " + self.name() if self.name() else "Signed out"), "text/html")
    def do_POST(self):
        memory["one"] = "ada"
        redis("SET", "session:one", "ada", "PX", "3600000")
        sql("INSERT INTO visits DEFAULT VALUES")
        self.answer("{}", cookie="sid=one; Path=/; HttpOnly; Max-Age=3600")

http.server.ThreadingHTTPServer(("127.0.0.1", int(os.environ["PORT"])), Handler).serve_forever()
"#;

const TEST: &str = "@acme/shop::orders";

/// A repository with that site, whose tests start from the snapshot
/// `signed-in`. Its table goes on with `snapshot`, and the site's with `env`.
fn repo(snapshot: &str, env: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let bin = std::env::var_os("SPUL_POSTGRES_BIN").unwrap_or_default();
    let toml = format!(
        r#"
[services.shop]
start = ["python3", "app.py"]
dir = "shop"
runtime = "python"
port = {port}
database = ["visits", "sessions"]
env = {{ PSQL = '{psql}'{env} }}

[databases.visits]
engine = "postgres"
migrations = "db"

[databases.sessions]
engine = "redis"

[slices.shop]
services = ["shop"]

[world]
slice = "shop"
snapshot = "signed-in"
clock = {{ start = "2026-01-01T00:00:00Z" }}

[world.snapshots.signed-in]
setup = "snap/in.ts"
{snapshot}
"#,
        port = free_port(),
        psql = Path::new(&bin).join("psql").display(),
    );
    let visits = "CREATE TABLE visits (id serial, at timestamptz DEFAULT now());";
    for (path, text) in [
        ("spul.toml", &*toml),
        ("shop/app.py", APP),
        ("db/1.sql", visits),
        ("snap/in.ts", "export default 1;\n"),
        ("snap/check.ts", "export default 1;\n"),
    ] {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    dir
}

const CHECKED: &str = "check = \"snap/check.ts#works\"";

struct Api {
    daemon: Arc<Daemon>,
    store: Store,
    client: &'static str,
}

fn engine(dir: &Path) -> Wired {
    Wired::new(Driver::new(dir), dir.join(".spul/timelines")).unwrap()
}

impl Api {
    fn on(engine: Wired, dir: &Path, client: &'static str) -> Api {
        Api {
            daemon: Arc::new(Daemon::new(engine)),
            store: Store::open(dir.join(".spul/timelines")).unwrap(),
            client,
        }
    }

    async fn call(&self, method: Method, params: Value) -> Result<Value, Error> {
        let what = format!("{method:?} {params}");
        let limit = Duration::from_secs(120);
        tokio::time::timeout(limit, self.daemon.call(method, params))
            .await
            .unwrap_or_else(|_| panic!("no answer in {limit:?}: {what}"))
    }

    async fn new_session(&self) -> Result<Value, Error> {
        let params = json!({"client": self.client, "test": TEST});
        let new = self.call(Method::SessionNew, params).await?;
        let problems = errors(Schema::Protocol, "SessionNewResult", &new);
        assert!(problems.is_empty(), "{problems:?}\n{new:#}");
        Ok(new)
    }

    /// The first session, which builds the snapshot, or `None` where this
    /// machine cannot run its databases.
    async fn first(&self) -> Option<Value> {
        let error = match self.new_session().await {
            Ok(new) => {
                assert_eq!(new["snapshot"]["restored"], false, "{new:#}");
                return Some(new);
            }
            Err(e) => e.message,
        };
        let postgres = ["no Postgres found", "run as root"];
        let var = match postgres.iter().any(|why| error.contains(why)) {
            true => "SPUL_REQUIRE_POSTGRES",
            false => "SPUL_REQUIRE_REDIS",
        };
        let cannot = var == "SPUL_REQUIRE_POSTGRES" || error.contains("no Redis found");
        let required = std::env::var(var).as_deref() == Ok("1");
        assert!(cannot && !required, "{error}");
        eprintln!("skipped: {error}");
        None
    }

    async fn in_session(&self, new: &Value, method: Method, more: Value) -> Result<Value, Error> {
        let mut params = more;
        params["session"] = new["session"].clone();
        self.call(method, params).await
    }

    /// What the shop answers to one whose cookie says they signed in.
    async fn me(&self, new: &Value) -> Value {
        let ask = json!({"service": "shop", "method": "GET", "path": "/me",
                         "headers": {"cookie": "sid=one"}});
        let reply = self.in_session(new, Method::HttpSend, ask).await.unwrap();
        reply["body"].clone()
    }

    async fn sign_in(&self, new: &Value) {
        let ask = json!({"service": "shop", "method": "POST", "path": "/sign-in"});
        self.in_session(new, Method::HttpSend, ask).await.unwrap();
    }

    async fn advance(&self, new: &Value, ms: u64) {
        let by = json!({ "ms": ms });
        self.in_session(new, Method::ClockAdvance, by)
            .await
            .unwrap();
    }

    async fn save(&self, new: &Value) -> Result<Value, Error> {
        let key = &new["snapshot"];
        let key = json!({"name": key["name"], "setup": key["setup"], "inputs": key["inputs"]});
        self.in_session(new, Method::SnapshotSave, key).await
    }

    async fn report(&self, new: &Value, more: Value) {
        let said = self.in_session(new, Method::SnapshotReport, more).await;
        assert_eq!(said.unwrap(), json!({}));
    }

    async fn end(&self, new: &Value) {
        self.in_session(new, Method::SessionEnd, json!({}))
            .await
            .unwrap();
    }

    /// The test that `new`'s run is a run of.
    fn test_of(&self, new: &Value) -> Option<String> {
        let run = new["run"].as_str().unwrap();
        self.store.run_info(run).unwrap().test
    }

    fn restored(&self, new: &Value) -> Vec<Value> {
        let query = Query {
            streams: Some(vec![Stream::Action]),
            ..Query::default()
        };
        let run = new["run"].as_str().unwrap();
        let events = self.store.events(run, &query).unwrap().into_iter();
        let bodies = events.map(|e| e.body);
        bodies
            .filter(|body| body["event"] == "snapshot.restored")
            .collect()
    }

    async fn heading(&self, new: &Value) -> String {
        let open = json!({"url": "http://shop/"});
        self.in_session(new, Method::AppOpen, open).await.unwrap();
        self.says(new).await
    }

    async fn says(&self, new: &Value) -> String {
        let tree = self.in_session(new, Method::TreeGet, json!({})).await;
        let tree = tree.unwrap();
        let nodes = tree["root"]["children"].as_array().unwrap().iter();
        let heading = nodes.clone().find(|node| node["role"] == "heading");
        heading.unwrap()["name"].as_str().unwrap().to_owned()
    }
}

#[tokio::test]
async fn a_browserless_session_starts_from_what_another_left_in_its_databases() {
    let dir = repo("", "");
    let api = Api::on(engine(dir.path()), dir.path(), "none");
    let Some(builds) = api.first().await else {
        return;
    };
    assert_eq!(api.me(&builds).await, json!({"name": null, "visits": ""}));
    api.advance(&builds, 60_000).await;
    api.sign_in(&builds).await;
    let saved = api.save(&builds).await.unwrap();
    assert_eq!(saved["id"], builds["snapshot"]["id"]);
    assert_eq!(saved["databases"], json!(["sessions", "visits"]));
    // Its services have stopped.
    for method in [Method::SnapshotSave, Method::ClockNow] {
        let error = match method {
            Method::SnapshotSave => api.save(&builds).await,
            _ => api.in_session(&builds, method, json!({})).await,
        };
        let error = error.unwrap_err();
        assert_eq!(error.data.kind, ErrorKind::InvalidParams, "{error:?}");
    }
    api.end(&builds).await;
    assert_eq!(api.test_of(&builds), None, "it is no run of the test");

    // 1767225660 is a minute after the clock's start.
    let mut last = Value::Null;
    for _ in 0..2 {
        let new = api.new_session().await.unwrap();
        assert_eq!(new["snapshot"]["restored"], true);
        assert_eq!(new["snapshot"]["check"], Value::Null);
        let me = json!({"name": "ada", "visits": "1767225660"});
        assert_eq!(api.me(&new).await, me);
        api.advance(&new, 1000).await;
        api.sign_in(&new).await;
        let me = json!({"name": "ada", "visits": "1767225660 1767225661"});
        assert_eq!(api.me(&new).await, me);
        api.end(&new).await;
        assert_eq!(api.test_of(&new).as_deref(), Some(TEST));
        let restored = api.restored(&new);
        assert_eq!(restored.len(), 1);
        assert_eq!(restored[0]["id"], saved["id"]);
        assert_eq!(restored[0]["databases"], saved["databases"]);
        last = new;
    }

    // A fork starts from it too, and replays what the test did.
    let fork = json!({"run": last["run"], "seq": 1_000_000});
    let fork = api.call(Method::SessionFork, fork).await.unwrap();
    assert_eq!(fork["snapshot"], saved["id"]);
    let me = json!({"name": "ada", "visits": "1767225660 1767225661"});
    assert_eq!(api.me(&fork).await, me);
    api.end(&fork).await;

    // A service that changed may keep other things.
    std::fs::write(dir.path().join("shop/app.py"), format!("{APP}\n# changed")).unwrap();
    let new = api.new_session().await.unwrap();
    assert_eq!(new["snapshot"]["restored"], false);
    assert_eq!(api.me(&new).await, json!({"name": null, "visits": ""}));
    api.end(&new).await;

    // It is gone with its daemon.
    let (run, dir) = (last["run"].clone(), dir.path());
    std::fs::write(dir.join("shop/app.py"), APP).unwrap();
    api.daemon.shutdown().await;
    let api = Api::on(engine(dir), dir, "none");
    let fork = json!({"run": run, "seq": 1_000_000});
    let error = api.call(Method::SessionFork, fork).await.unwrap_err();
    assert_eq!(error.data.kind, ErrorKind::NotFound, "{error:?}");
    let new = api.new_session().await.unwrap();
    assert_eq!(new["snapshot"]["restored"], false);
    api.end(&new).await;
}

#[tokio::test]
async fn a_page_starts_signed_in_once_a_check_has_passed() {
    let Some(options) = LaunchOptions::from_env() else {
        assert!(std::env::var_os("SPUL_REQUIRE_BROWSER").is_none());
        return eprintln!("skipped: no chromedriver (set SPUL_CHROMEDRIVER)");
    };
    let dir = repo(CHECKED, "");
    let engine = engine(dir.path()).with_browser(Some(options));
    let api = Api::on(engine, dir.path(), "browser");
    let Some(builds) = api.first().await else {
        return;
    };
    assert_eq!(api.heading(&builds).await, "Signed out");
    let tap = json!({"intent": "tap", "locator": {"role": "button", "name": "Sign in"}});
    let tapped = api.in_session(&builds, Method::ActPerform, tap).await;
    tapped.unwrap();
    assert_eq!(api.says(&builds).await, "Hello ada");
    let saved = api.save(&builds).await.unwrap();
    let open = json!({"url": "http://shop/"});
    let error = api.in_session(&builds, Method::AppOpen, open).await;
    assert_eq!(error.unwrap_err().data.kind, ErrorKind::InvalidParams);
    api.end(&builds).await;

    let checks = api.new_session().await.unwrap();
    assert_eq!(checks["snapshot"]["restored"], true);
    assert_eq!(checks["snapshot"]["check"], "snap/check.ts#works");
    assert_eq!(api.heading(&checks).await, "Hello ada");
    api.report(&checks, json!({})).await;
    api.end(&checks).await;
    assert_eq!(api.test_of(&checks), None, "it is no run of the test");

    for _ in 0..2 {
        let new = api.new_session().await.unwrap();
        assert_eq!(new["snapshot"]["restored"], true);
        assert_eq!(new["snapshot"]["check"], Value::Null);
        // Only the snapshot it started from goes into its browser.
        let other = json!({"id": format!("sha256:{}", "ab".repeat(32))});
        let error = api.in_session(&new, Method::SnapshotRestore, other).await;
        assert_eq!(error.unwrap_err().data.kind, ErrorKind::NotImplemented);
        assert_eq!(api.heading(&new).await, "Hello ada");
        api.end(&new).await;
        assert_eq!(api.test_of(&new).as_deref(), Some(TEST));
        assert_eq!(api.restored(&new)[0]["databases"], saved["databases"]);

        let fork = json!({"run": new["run"], "seq": 1_000_000});
        let fork = api.call(Method::SessionFork, fork).await.unwrap();
        assert_eq!(api.says(&fork).await, "Hello ada");
        api.end(&fork).await;
    }
}

#[tokio::test]
async fn a_sign_in_the_service_only_remembers_fails_its_check_for_all_that_wait() {
    let dir = repo(CHECKED, ", FORGETS = \"1\"");
    let api = Arc::new(Api::on(engine(dir.path()), dir.path(), "none"));
    let Some(builds) = api.first().await else {
        return;
    };
    api.sign_in(&builds).await;
    assert_eq!(api.me(&builds).await["name"], "ada");
    api.save(&builds).await.unwrap();
    api.end(&builds).await;

    let checks = api.new_session().await.unwrap();
    assert_eq!(checks["snapshot"]["check"], "snap/check.ts#works");
    assert_eq!(api.me(&checks).await["name"], Value::Null);
    let waiting = {
        let api = api.clone();
        tokio::spawn(async move { api.new_session().await })
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!waiting.is_finished());
    api.report(&checks, json!({"failed": "no one is signed in"}))
        .await;
    api.end(&checks).await;
    let error = waiting.await.unwrap().unwrap_err();
    assert_eq!(error.data.kind, ErrorKind::NotFound, "{error:?}");
    assert_eq!(
        error.message,
        "snapshot signed-in was not saved: its check failed: no one is signed in"
    );

    // The next builds it again. Only its key is what it may save.
    let builds = api.new_session().await.unwrap();
    assert_eq!(builds["snapshot"]["restored"], false);
    let mut other = builds.clone();
    other["snapshot"]["name"] = json!("other");
    let error = api.save(&other).await.unwrap_err();
    assert_eq!(error.data.kind, ErrorKind::InvalidParams, "{error:?}");
    api.report(&builds, json!({"failed": "no such button"}))
        .await;
    api.end(&builds).await;
}
