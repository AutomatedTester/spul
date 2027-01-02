//! The device `spul.toml`'s `[world]` declares, through the wired engine:
//! each session runs in a user context of its own, with the locale, time
//! zone and viewport its test's world gives. Real Chrome or Firefox, over
//! WebDriver BiDi only, through Spul's own driver.
//!
//! These need a browser (`SPUL_BROWSER` and its variables). Without one a
//! test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as in CI.

mod common;

use std::time::Duration;

use serde_json::{json, Value};
use spul_browser::browser::LaunchOptions;
use spul_build::driver::Driver;
use spul_daemon::{Daemon, Dispatch};
use spul_engine::Wired;
use spul_protocol::protocol::{ErrorKind, Method};

const WORLD: &str = r#"
[world]
clock = { mode = "real" }
device = { locale = "fr-FR", timezone = "Asia/Tokyo", viewport = { width = 500, height = 400 } }

[[world.overrides]]
tests = "@spul/e2e::mobile *"
device = { locale = "de-DE", viewport = { width = 390, height = 300 } }
"#;

/// A page that says what device it runs on.
const PAGE: &str = r#"<script>
addEventListener('DOMContentLoaded', () => {
  for (const text of [
    'Locale ' + navigator.language,
    'Zone ' + Intl.DateTimeFormat().resolvedOptions().timeZone,
    'Width ' + innerWidth,
    'Height ' + innerHeight,
  ]) {
    const p = document.createElement('p');
    p.textContent = text;
    document.body.append(p);
  }
});
</script>"#;

fn url(html: &str) -> String {
    let mut out = String::from("data:text/html;charset=utf-8,");
    for b in html.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn browser() -> Option<LaunchOptions> {
    let options = LaunchOptions::from_env();
    if options.is_none() {
        assert!(
            std::env::var_os("SPUL_REQUIRE_BROWSER").is_none(),
            "SPUL_REQUIRE_BROWSER is set but no browser was found"
        );
        eprintln!("skipped: no browser (set SPUL_BROWSER and its variables)");
    }
    options
}

struct Client {
    daemon: Daemon,
    _dir: tempfile::TempDir,
}

impl Client {
    fn new(toml: &str, options: LaunchOptions) -> Client {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("spul.toml"), toml).unwrap();
        let engine = Wired::new(Driver::new(dir.path()), dir.path().join("timelines"))
            .unwrap()
            .with_browser(Some(options));
        Client {
            daemon: Daemon::new(engine),
            _dir: dir,
        }
    }

    async fn call(
        &self,
        method: Method,
        params: Value,
    ) -> Result<Value, spul_protocol::protocol::Error> {
        tokio::time::timeout(Duration::from_secs(60), self.daemon.call(method, params))
            .await
            .expect("timed out")
    }

    async fn ok(&self, method: Method, params: Value) -> Value {
        self.call(method, params.clone())
            .await
            .unwrap_or_else(|e| panic!("{} {params}: {e:?}", method.as_str()))
    }

    /// What the page says about its device, in a session for `test`.
    async fn device(&self, test: Option<&str>) -> Vec<String> {
        let params = match test {
            Some(test) => json!({"test": test}),
            None => json!({}),
        };
        let new = self.ok(Method::SessionNew, params).await;
        let s = new["session"].as_str().unwrap();
        self.ok(Method::AppOpen, json!({"session": s, "url": url(PAGE)}))
            .await;
        let tree = self.ok(Method::TreeGet, json!({"session": s})).await;
        self.ok(Method::SessionEnd, json!({"session": s})).await;
        let mut out = Vec::new();
        collect(&tree, &mut out);
        out
    }
}

fn collect(node: &Value, out: &mut Vec<String>) {
    match node {
        Value::Object(map) => {
            if let Some(Value::String(name)) = map.get("name") {
                let said = ["Locale ", "Zone ", "Width ", "Height "]
                    .iter()
                    .any(|p| name.starts_with(p));
                if said && !out.contains(name) {
                    out.push(name.clone());
                }
            }
            map.values().for_each(|v| collect(v, out));
        }
        Value::Array(items) => items.iter().for_each(|v| collect(v, out)),
        _ => {}
    }
}

#[tokio::test]
async fn a_session_runs_on_the_device_its_world_declares() {
    let Some(options) = browser() else { return };
    let c = Client::new(WORLD, options);
    assert_eq!(
        c.device(None).await,
        ["Locale fr-FR", "Zone Asia/Tokyo", "Width 500", "Height 400"]
    );
    assert_eq!(
        c.device(Some("@spul/e2e::shows a failed run")).await,
        ["Locale fr-FR", "Zone Asia/Tokyo", "Width 500", "Height 400"]
    );
}

#[tokio::test]
async fn a_tests_override_changes_its_device_field_by_field() {
    let Some(options) = browser() else { return };
    let c = Client::new(WORLD, options);
    assert_eq!(
        c.device(Some("@spul/e2e::mobile menu opens")).await,
        ["Locale de-DE", "Zone Asia/Tokyo", "Width 390", "Height 300"]
    );
}

#[tokio::test]
async fn a_device_the_browser_refuses_is_a_tool_error_naming_it() {
    let Some(options) = browser() else { return };
    let c = Client::new(
        "[world]\ndevice = { timezone = \"Nowhere/Atlantis\" }\n",
        options,
    );
    let err = c.call(Method::SessionNew, json!({})).await.unwrap_err();
    assert_eq!(
        err.data.kind,
        spul_protocol::protocol::ErrorKind::ToolError,
        "{err:?}"
    );
    assert!(err.message.contains("Nowhere/Atlantis"), "{err:?}");
    // A session that could not start leaves no run behind.
    let runs = spul_timeline::Store::open(c._dir.path().join("timelines"))
        .unwrap()
        .runs()
        .unwrap();
    assert!(runs.is_empty(), "{runs:?}");
}

/// A page that says what it is told of the machine and the person, and what
/// comes of a tap.
const PERSON: &str = "<!doctype html><title>Person</title><button>Go</button><main></main><script>\
    const says = (text) => {\
      document.querySelector('main').appendChild(document.createElement('p')).textContent = text;\
    };\
    says('Agent ' + navigator.userAgent);\
    says('Dark ' + matchMedia('(prefers-color-scheme: dark)').matches);\
    says('Still ' + matchMedia('(prefers-reduced-motion: reduce)').matches);\
    says('Fingers ' + (navigator.maxTouchPoints > 0) + ' ' + matchMedia('(pointer: coarse)').matches);\
    says('Trusted ' + isSecureContext);\
    says('Notes ' + (globalThis.Notification?.permission ?? 'none'));\
    navigator.geolocation?.getCurrentPosition(\
      (at) => says(`At ${at.coords.latitude} ${at.coords.longitude} ${at.coords.accuracy}`),\
      (e) => says('Nowhere ' + e.code));\
    let heard = '';\
    for (const type of ['mousemove', 'pointerdown', 'touchstart', 'click']) {\
      addEventListener(type, (e) => { heard += ` ${type}:${e.pointerType ?? ''}:${e.isTrusted}`; });\
    }\
    document.querySelector('button').onclick = () => setTimeout(() => says('Heard' + heard), 0);\
    </script>";

/// A session on `url`, where the world has `world` and answers with [`PERSON`].
struct Person {
    client: Client,
    session: String,
}

impl Person {
    async fn at(url: &str, world: &str, options: LaunchOptions) -> Person {
        let answers = format!(
            "[world.fixtures.page]\nmatch = {{ url = \"http://*/\" }}\n\
             response = {{ headers = {{ content-type = \"text/html\" }}, body = {} }}\n",
            json!(PERSON)
        );
        let client = Client::new(&format!("[world]\n{world}\n{answers}"), options);
        let new = client.ok(Method::SessionNew, json!({})).await;
        let session = new["session"].as_str().unwrap().to_owned();
        let params = json!({"session": session, "url": url});
        client.ok(Method::AppOpen, params).await;
        Person { client, session }
    }

    /// The texts of the page.
    async fn told(&self) -> Vec<String> {
        fn texts(node: &Value, out: &mut Vec<String>) {
            if node["role"] == "text" {
                out.push(node["name"].as_str().unwrap().to_owned());
            }
            let children = node["children"].as_array().unwrap();
            children.iter().for_each(|child| texts(child, out));
        }
        let params = json!({"session": self.session});
        let tree = self.client.ok(Method::TreeGet, params).await;
        let mut out = Vec::new();
        texts(&tree["root"], &mut out);
        out
    }

    async fn hears(&self, text: &str) {
        let told = self.told().await;
        assert!(told.iter().any(|t| t == text), "{text} in {told:?}");
    }
}

fn firefox(options: &LaunchOptions) -> bool {
    options.browser == spul_browser::browser::BrowserKind::Firefox
}

#[tokio::test]
async fn a_page_is_told_the_scheme_the_user_agent_and_the_location() {
    let Some(options) = browser() else { return };
    let world = "device = { color_scheme = \"dark\", user_agent = \"Spul/1.0 (Phone)\", \
                 location = { latitude = 51.5, longitude = -0.12 } }";
    let person = Person::at("http://localhost/", world, options.clone()).await;
    person.hears("Dark true").await;
    person.hears("Agent Spul/1.0 (Phone)").await;
    person.hears("At 51.5 -0.12 1").await;

    // Light is asked for too, whatever the machine prefers.
    let world = "device = { color_scheme = \"light\" }";
    let person = Person::at("http://localhost/", world, options).await;
    person.hears("Dark false").await;
}

#[tokio::test]
async fn the_person_answers_as_the_world_says() {
    let Some(options) = browser() else { return };
    let world = "device = { location = { latitude = 51.5, longitude = -0.12, accuracy = 20 }, \
                 permissions = { geolocation = \"denied\", notifications = \"granted\" } }";
    let person = Person::at("http://localhost/", world, options.clone()).await;
    person.hears("Nowhere 1").await;
    person.hears("Notes granted").await;

    let c = Client::new(
        "[world]\ndevice = { permissions = { telepathy = \"granted\" } }\n",
        options,
    );
    let new = c.ok(Method::SessionNew, json!({})).await;
    let open = json!({"session": new["session"], "url": "http://localhost/"});
    let err = c.call(Method::AppOpen, open).await.unwrap_err();
    assert!(err.message.contains("telepathy"), "{err:?}");
}

#[tokio::test]
async fn less_motion_and_a_touch_screen_are_given_or_refused() {
    let Some(options) = browser() else { return };
    if firefox(&options) {
        for device in ["reduced_motion = true", "touch = true"] {
            let toml = format!("[world]\ndevice = {{ {device} }}\n");
            let c = Client::new(&toml, options.clone());
            let err = c.call(Method::SessionNew, json!({})).await.unwrap_err();
            assert_eq!(err.data.kind, ErrorKind::NotImplemented, "{err:?}");
        }
        return;
    }
    let world = "device = { reduced_motion = true, touch = true }";
    let person = Person::at("http://localhost/", world, options.clone()).await;
    person.hears("Still true").await;
    person.hears("Fingers true true").await;
    let tap = |person: &Person| json!({"session": person.session, "intent": "tap", "locator": {"role": "button", "name": "Go"}});
    let done = person.client.ok(Method::ActPerform, tap(&person)).await;
    assert_eq!(done["outcome"], "pass", "{done}");
    // The browser itself follows a finger with a mouse, for pages that know no other.
    let told = person.told().await;
    let heard = told.iter().find(|t| t.starts_with("Heard")).unwrap();
    assert!(
        heard.starts_with("Heard pointerdown:touch:true touchstart::true"),
        "{heard}"
    );
    assert!(heard.ends_with("click:touch:true"), "{heard}");
    assert_eq!(heard.matches("click").count(), 1, "{heard}");
    for (more, what) in [
        ("button", json!("right")),
        ("times", json!(2)),
        ("holding", json!(["Shift"])),
    ] {
        let mut tap = tap(&person);
        tap[more] = what;
        let err = person.client.call(Method::ActPerform, tap).await;
        let kind = err.unwrap_err().data.kind;
        assert_eq!(kind, ErrorKind::NotImplemented, "{more}");
    }

    let person = Person::at("http://localhost/", "seed = 0", options).await;
    person.client.ok(Method::ActPerform, tap(&person)).await;
    let told = person.told().await;
    let heard = told.iter().find(|t| t.starts_with("Heard")).unwrap();
    assert!(heard.contains("pointerdown:mouse:true"), "{heard}");
}

/// Answers with the page, and what it was sent.
const SERVER: &str = r#"
import http.server, json, os
class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        page = os.environ["PAGE"].replace("<main>", "<main><p>Sent " + str(self.headers["x-tenant"]) + "</p>")
        self.send_response(200)
        self.send_header("content-type", "text/html")
        self.send_header("content-length", str(len(page.encode())))
        self.end_headers()
        self.wfile.write(page.encode())
    def log_message(self, *args): pass
http.server.HTTPServer(("127.0.0.1", int(os.environ["PORT"])), Handler).serve_forever()
"#;

fn with_service(world: &str, options: LaunchOptions) -> Client {
    let port = common::free_port();
    let toml = format!(
        "[services.shop]\nstart = [\"python3\", \"app.py\"]\nruntime = \"python\"\n\
         port = {port}\nenv = {{ PAGE = {} }}\n\
         [slices.shop]\nservices = [\"shop\"]\n[world]\nslice = \"shop\"\n{world}\n",
        json!(PERSON)
    );
    let c = Client::new(&toml, options);
    std::fs::write(c._dir.path().join("app.py"), SERVER).unwrap();
    c
}

async fn at_service(client: Client) -> Person {
    let new = client.ok(Method::SessionNew, json!({})).await;
    let session = new["session"].as_str().unwrap().to_owned();
    let params = json!({"session": session, "url": "http://shop/"});
    client.ok(Method::AppOpen, params).await;
    Person { client, session }
}

#[tokio::test]
async fn a_services_page_may_ask_for_the_location_as_it_may_once_deployed() {
    let Some(options) = browser() else { return };
    let world = "device = { location = { latitude = 51.5, longitude = -0.12 } }";
    let person = at_service(with_service(world, options.clone())).await;
    person.hears("Trusted true").await;
    person.hears("At 51.5 -0.12 1").await;
    let end = json!({"session": person.session});
    person.client.ok(Method::SessionEnd, end).await;

    // Nothing else changes for a world that asks for none of it.
    let person = at_service(with_service("", options)).await;
    person.hears("Trusted false").await;
    person.hears("Sent None").await;
}

#[tokio::test]
async fn the_worlds_headers_reach_the_service() {
    let Some(options) = browser() else { return };
    let world = "headers = { x-tenant = \"acme\" }";
    let person = at_service(with_service(world, options)).await;
    person.hears("Sent acme").await;
}

/// Answers `/` with a page that asks for `/api`, and `/api` with the
/// `x-tenant` it was sent, on two ports of this machine. The page asks the
/// other's too, and `/go`, which sends it there.
async fn two_origins() -> (u16, u16) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    async fn answer(mut stream: tokio::net::TcpStream, other: u16) {
        let mut asked = Vec::new();
        let mut part = [0; 4096];
        while !asked.windows(4).any(|w| w == b"\r\n\r\n") {
            match stream.read(&mut part).await {
                Ok(0) | Err(_) => return,
                Ok(n) => asked.extend(&part[..n]),
            }
        }
        let asked = String::from_utf8_lossy(&asked).to_lowercase();
        let tenant = asked.lines().find_map(|l| l.strip_prefix("x-tenant: "));
        let there = format!("http://127.0.0.1:{other}/api");
        let (status, more, body) = if asked.starts_with("get /api") {
            let tenant = tenant.unwrap_or("nobody").to_owned();
            ("200 OK", String::new(), tenant)
        } else if asked.starts_with("get /go") {
            ("302 Found", format!("location: {there}\r\n"), String::new())
        } else if asked.starts_with("get / ") {
            let page = format!(
                "<!doctype html><title>Two</title><main></main><script>\
                 for (const [what, url] of [['Here', '/api'], ['There', '{there}'], ['Sent on', '/go']])\
                   fetch(url).then((r) => r.text(), (e) => String(e)).then((text) => {{\
                     document.querySelector('main').appendChild(document.createElement('p'))\
                       .textContent = what + ' ' + text;\
                   }});</script>"
            );
            ("200 OK", "content-type: text/html\r\n".into(), page)
        } else {
            // Nor does it know what to say of a preflight.
            ("404 Not Found", String::new(), String::new())
        };
        let allowed = match status {
            "404 Not Found" => "",
            _ => "access-control-allow-origin: *\r\n",
        };
        let head = format!(
            "HTTP/1.1 {status}\r\n{allowed}{more}content-length: {}\r\nconnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all((head + &body).as_bytes()).await;
        let _ = stream.shutdown().await;
    }
    let a = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let b = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ports = [&a, &b].map(|l| l.local_addr().unwrap().port());
    for (listener, other) in [(a, ports[1]), (b, ports[0])] {
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(answer(stream, other));
            }
        });
    }
    (ports[0], ports[1])
}

#[tokio::test]
async fn the_worlds_headers_reach_the_apps_own_origin_and_no_other() {
    let Some(options) = browser() else { return };
    let (app, _) = two_origins().await;
    let world = "[world]\npass_through = [\"127.0.0.1:*\"]\nheaders = { X-Tenant = \"acme\" }\n";
    let client = Client::new(world, options);
    let new = client.ok(Method::SessionNew, json!({})).await;
    let session = new["session"].as_str().unwrap().to_owned();
    let url = format!("http://127.0.0.1:{app}/");
    let params = json!({"session": session, "url": url});
    client.ok(Method::AppOpen, params).await;
    let person = Person { client, session };
    person.hears("Here acme").await;
    person.hears("There nobody").await;
    person.hears("Sent on nobody").await;
}

#[tokio::test]
async fn headers_that_nothing_could_add_are_a_tool_error() {
    let Some(options) = browser() else { return };
    let toml = "[world]\nnetwork = \"open\"\nheaders = { x-tenant = \"acme\" }\n";
    let c = Client::new(toml, options);
    let err = c.call(Method::SessionNew, json!({})).await.unwrap_err();
    let kind = spul_protocol::protocol::ErrorKind::NotImplemented;
    assert_eq!(err.data.kind, kind, "{err:?}");
}
