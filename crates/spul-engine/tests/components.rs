//! `component.mount` through the wired engine (`spec/components.md`): a
//! component from `spul.toml`'s `[components]` table, mounted alone with
//! props in its harness page, served by the session's world on the app's
//! origin, in real Chrome over WebDriver BiDi through Spul's own driver.
//!
//! These need chromedriver and a Chrome of the same major version
//! (`SPUL_CHROMEDRIVER`, `SPUL_CHROME`, `SPUL_CHROME_ARGS`). Without them
//! a test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as in CI.

use std::{fs, path::Path, time::Duration};

use serde_json::{json, Value};
use spul_browser::chromium::LaunchOptions;
use spul_build::{components::Components, driver::Driver};
use spul_daemon::{Daemon, Dispatch};
use spul_engine::Wired;
use spul_protocol::{
    protocol::{ErrorKind, Method, Outcome},
    timeline::RunOutcome,
};

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// The badge: a status named by its outcome, and how many times this copy
/// of the module has mounted it, so a test can tell a remount from a
/// reload.
fn badge(label: &str) -> String {
    format!(
        "import {{ count }} from \"./count.ts\";\n\
         export interface Props {{ outcome: string }}\n\
         export function Badge(props: Props): string[] {{\n\
         \x20 return [`{label}: ${{props.outcome}}`, `mount ${{count()}}`];\n}}\n"
    )
}

/// A repo whose world serves nothing of its own, with one component.
fn repo(world: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let r = dir.path();
    write(
        r,
        "spul.toml",
        &format!(
            "[world]\nclock = {{ mode = \"real\" }}\n{world}\n\
             [components.badge]\nmodule = \"web/badge.ts\"\nexport = \"Badge\"\n\
             harness = \"web/harness.ts\"\ncss = [\"web/badge.css\"]\n"
        ),
    );
    write(r, "web/badge.ts", &badge("Outcome"));
    write(
        r,
        "web/count.ts",
        "let mounts = 0;\nexport const count = (): number => ++mounts;\n",
    );
    write(
        r,
        "web/harness.ts",
        "export function mount(root: HTMLElement, component: unknown, props: Record<string, unknown>): void {\n\
         \x20 if (props[\"throw\"]) throw new Error(\"the badge cannot show that\");\n\
         \x20 const [label, note] = (component as (p: unknown) => string[])(props);\n\
         \x20 const status = document.createElement(\"p\");\n\
         \x20 status.setAttribute(\"role\", \"status\");\n\
         \x20 status.setAttribute(\"aria-label\", label!);\n\
         \x20 status.textContent = label!;\n\
         \x20 const p = document.createElement(\"p\");\n\
         \x20 p.textContent = note!;\n\
         \x20 root.append(status, p);\n}\n",
    );
    write(r, "web/badge.css", "p { margin: 0 }\n");
    dir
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

struct Client {
    daemon: Daemon,
}

impl Client {
    fn new(repo: &Path, options: LaunchOptions) -> Client {
        let driver = Driver::new(repo).with_adapter(Components::new(repo));
        let engine = Wired::new(driver, repo.join("timelines"))
            .unwrap()
            .with_browser(Some(options));
        Client {
            daemon: Daemon::new(engine),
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

    async fn session(&self, test: &str) -> (String, String) {
        let new = self.ok(Method::SessionNew, json!({"test": test})).await;
        (
            new["session"].as_str().unwrap().to_owned(),
            new["run"].as_str().unwrap().to_owned(),
        )
    }

    async fn mount(
        &self,
        session: &str,
        props: Value,
    ) -> Result<Value, spul_protocol::protocol::Error> {
        self.call(
            Method::ComponentMount,
            json!({"session": session, "component": "badge", "props": props}),
        )
        .await
    }

    /// Whether the page shows `name`, as a status or as text.
    async fn shows(&self, session: &str, role: &str, name: &str) -> bool {
        let result = self
            .ok(
                Method::AssertState,
                json!({"session": session, "locator": {"role": role, "name": name}, "expect": {"visible": true}}),
            )
            .await;
        result["outcome"] == "pass"
    }

    async fn events(&self, run: &str, stream: &str) -> Vec<Value> {
        self.ok(
            Method::TimelineQuery,
            json!({"run": run, "streams": [stream]}),
        )
        .await["events"]
            .as_array()
            .unwrap()
            .clone()
    }
}

#[tokio::test]
async fn a_component_mounts_alone_with_its_props_and_remounts_in_place() {
    let Some(options) = browser() else { return };
    let dir = repo("");
    let c = Client::new(dir.path(), options);
    let (s, run) = c.session("@x/web::badge").await;

    let first = c.mount(&s, json!({"outcome": "fail"})).await.unwrap();
    assert_eq!(
        first["url"], "http://components.test/__spul/components/badge",
        "{first}"
    );
    assert!(c.shows(&s, "status", "Outcome: fail").await);
    assert!(c.shows(&s, "text", "mount 1").await);

    // Mounting again unmounts what is there and mounts the new props, in
    // the same page: the module's count goes on.
    let second = c.mount(&s, json!({"outcome": "pass"})).await.unwrap();
    assert!(second["seq"].as_u64() > first["seq"].as_u64());
    assert!(c.shows(&s, "status", "Outcome: pass").await);
    assert!(c.shows(&s, "text", "mount 2").await);
    let gone = c
        .call(
            Method::AssertState,
            json!({"session": s, "locator": {"role": "status", "name": "Outcome: fail"}, "expect": {"visible": true}}),
        )
        .await;
    assert!(
        gone.as_ref().map_or(true, |r| r["outcome"] == "fail"),
        "the first mount is gone: {gone:?}"
    );
    c.ok(Method::SessionEnd, json!({"session": s})).await;

    // Each mount is an action, recorded before the harness ran it.
    let mounts: Vec<Value> = c
        .events(&run, "action")
        .await
        .into_iter()
        .filter(|e| e["body"]["event"] == "component.mounted")
        .collect();
    assert_eq!(mounts.len(), 2, "{mounts:#?}");
    assert_eq!(mounts[0]["seq"], first["seq"]);
    assert_eq!(
        mounts[0]["body"],
        json!({"source": "spul", "event": "component.mounted", "component": "badge", "props": {"outcome": "fail"}})
    );
    // The page and its modules were the world's to answer. The favicon that
    // Firefox asks for on its own is not recorded.
    let network = c.events(&run, "network").await;
    let answered: Vec<&Value> = network
        .iter()
        .filter(|e| e["body"]["phase"] == "response")
        .map(|e| &e["body"]["answered_by"]["kind"])
        .collect();
    assert!(!answered.is_empty());
    assert!(answered.iter().all(|k| *k == "fixture"), "{network:#?}");
}

#[tokio::test]
async fn a_component_is_mounted_afresh_after_its_page_is_loaded_again() {
    let Some(options) = browser() else { return };
    let dir = repo("");
    let c = Client::new(dir.path(), options);
    let (s, _) = c.session("@x/web::badge").await;
    c.mount(&s, json!({"outcome": "fail"})).await.unwrap();
    let reload = json!({"session": s, "event": "reload"});
    c.ok(Method::AppLifecycle, reload).await;
    assert!(!c.shows(&s, "status", "Outcome: fail").await);
    c.mount(&s, json!({"outcome": "pass"})).await.unwrap();
    assert!(c.shows(&s, "status", "Outcome: pass").await);
    assert!(c.shows(&s, "text", "mount 1").await);
    c.ok(Method::SessionEnd, json!({"session": s})).await;
}

#[tokio::test]
async fn a_rebuilt_component_is_mounted_in_a_fresh_page() {
    let Some(options) = browser() else { return };
    let dir = repo("");
    let c = Client::new(dir.path(), options);
    let (s, _) = c.session("@x/web::rebuilt").await;
    c.mount(&s, json!({"outcome": "fail"})).await.unwrap();
    assert!(c.shows(&s, "text", "mount 1").await);

    // A save, as spul watch sees it: the next mount runs the new code.
    write(dir.path(), "web/badge.ts", &badge("Result"));
    c.mount(&s, json!({"outcome": "fail"})).await.unwrap();
    assert!(c.shows(&s, "status", "Result: fail").await);
    assert!(c.shows(&s, "text", "mount 1").await, "a fresh page");
    c.ok(Method::SessionEnd, json!({"session": s})).await;
}

/// Tests the badge, which writes its page, and answers with the hash that
/// the tests ran at.
fn tested(root: &Path) -> String {
    write(root, "web/badge.test.mjs", "");
    let table = fs::read_to_string(root.join("spul.toml")).unwrap();
    let table = format!("{table}tests = [\"web/badge.test.mjs\"]\n");
    write(root, "spul.toml", &table);
    let driver = Driver::new(root).with_adapter(Components::new(root));
    let params = json!({"selection": "all"});
    let report = driver.test(&serde_json::from_value(params).unwrap());
    let report = report.unwrap();
    assert_eq!(report.outcome, Outcome::Pass, "{:?}", report.items);
    let graph = driver.graph().unwrap();
    graph.node_of("component:badge").unwrap().hash.clone()
}

#[tokio::test]
async fn a_test_mounts_the_page_built_from_what_its_run_is_recorded_against() {
    let Some(options) = browser() else { return };
    let dir = repo("");
    let hash = tested(dir.path());
    // A save while the test runs.
    write(dir.path(), "web/badge.ts", &badge("Result"));

    let c = Client::new(dir.path(), options);
    let new = c
        .ok(
            Method::SessionNew,
            json!({"test": "@x/web::tested", "dep_hash": hash}),
        )
        .await;
    let test = new["session"].as_str().unwrap();
    c.mount(test, json!({"outcome": "pass"})).await.unwrap();
    assert!(c.shows(test, "status", "Outcome: pass").await);
    c.ok(Method::SessionEnd, json!({"session": test})).await;

    // A session that says nothing of what it tests has the code as it is.
    let (s, _) = c.session("@x/web::now").await;
    c.mount(&s, json!({"outcome": "pass"})).await.unwrap();
    assert!(c.shows(&s, "status", "Result: pass").await);
    c.ok(Method::SessionEnd, json!({"session": s})).await;
}

#[tokio::test]
async fn the_harness_page_opens_on_the_apps_origin() {
    let Some(options) = browser() else { return };
    let dir = repo(
        "[world.fixtures.app]\nmatch = { url = \"http://app.test/\" }\n\
         response = { headers = { content-type = \"text/html\" }, body = \"<p>app</p>\" }\n",
    );
    let c = Client::new(dir.path(), options);
    let (s, _) = c.session("@x/web::origin").await;
    c.ok(
        Method::AppOpen,
        json!({"session": s, "url": "http://app.test/"}),
    )
    .await;
    let mounted = c.mount(&s, json!({"outcome": "pass"})).await.unwrap();
    assert_eq!(mounted["url"], "http://app.test/__spul/components/badge");
    assert!(c.shows(&s, "status", "Outcome: pass").await);
    c.ok(Method::SessionEnd, json!({"session": s})).await;
}

/// The badge, saying the status that what it fetches from `url` answered.
fn fetching(url: &str) -> String {
    format!(
        "const status = await fetch({url:?}).then((r) => r.text(), () => \"no answer\");\n\
         export const Badge = (): string[] => [`Outcome: ${{status}}`, \"\"];\n"
    )
}

#[tokio::test]
async fn a_component_may_ask_for_the_location_that_the_world_gives() {
    let Some(options) = browser() else { return };
    let dir = repo("device = { location = { latitude = 51.5, longitude = -0.12 } }\n");
    let badge = "const at = await new Promise<string>((done) => navigator.geolocation.getCurrentPosition(\n\
         \x20 (at) => done(`${at.coords.latitude} ${at.coords.longitude}`), (e) => done(`nowhere ${e.code}`)));\n\
         export const Badge = (): string[] => [`Outcome: ${at}`, \"\"];\n";
    write(dir.path(), "web/badge.ts", badge);
    let c = Client::new(dir.path(), options);
    let (s, _) = c.session("@x/web::where").await;
    c.mount(&s, json!({})).await.unwrap();
    assert!(c.shows(&s, "status", "Outcome: 51.5 -0.12").await);
    c.ok(Method::SessionEnd, json!({"session": s})).await;
}

#[tokio::test]
async fn a_components_fetches_are_answered_from_its_tests_tape() {
    let Some(options) = browser() else { return };
    // With the package's directory, and in a repository without one.
    for package in [Some("web/package.json"), None] {
        let dir = repo("");
        if let Some(package) = package {
            write(dir.path(), "package.json", r#"{"workspaces":["web"]}"#);
            write(dir.path(), package, r#"{"name":"@x/web"}"#);
        }
        write(dir.path(), "web/badge.ts", &fetching("/api/outcome"));
        let tapes = if package.is_some() {
            "web/tapes"
        } else {
            "tapes"
        };
        let test = "component:badge::shows what the api says";
        let tape = json!({"version": 1, "test": test, "recorded_at": "2026-01-01T00:00:00Z", "entries": [{
            "request": {"method": "GET", "url": "http://components.test/api/outcome"},
            "response": {"status": 200, "headers": {"content-type": "text/plain"}, "body": "taped"},
        }]});
        let path = format!("{tapes}/component-badge--shows-what-the-api-says.json");
        write(dir.path(), &path, &tape.to_string());
        let c = Client::new(dir.path(), options.clone());
        let (s, run) = c.session(test).await;
        c.mount(&s, json!({})).await.unwrap();
        assert!(c.shows(&s, "status", "Outcome: taped").await);
        c.ok(Method::SessionEnd, json!({"session": s})).await;
        let network = c.events(&run, "network").await;
        let by = json!({"kind": "tape", "tape": path, "entry": 0});
        assert!(
            network.iter().any(|e| e["body"]["answered_by"] == by),
            "{network:#?}"
        );
    }
}

#[tokio::test]
async fn a_component_test_records_its_tape_in_its_package() {
    let Some(options) = browser() else { return };
    let real = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let app = format!("http://{}/", real.local_addr().unwrap());
    tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        while let Ok((mut stream, _)) = real.accept().await {
            let _ = stream.read(&mut [0; 4096]).await;
            let answer = "HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ncontent-length: 4\r\n\
                          connection: close\r\n\r\nreal";
            let _ = stream.write_all(answer.as_bytes()).await;
        }
    });
    let dir = repo("");
    write(dir.path(), "web/badge.ts", &fetching("/outcome"));
    let driver = Driver::new(dir.path()).with_adapter(Components::new(dir.path()));
    let engine = Wired::new(driver, dir.path().join("timelines"))
        .unwrap()
        .with_browser(Some(options))
        .recording_tapes();
    let c = Client {
        daemon: Daemon::new(engine),
    };
    let (s, _) = c.session("component:badge::records").await;
    // The component's page is on the origin of the app open before it.
    c.ok(Method::AppOpen, json!({"session": s, "url": app}))
        .await;
    c.mount(&s, json!({})).await.unwrap();
    assert!(c.shows(&s, "status", "Outcome: real").await);
    c.ok(Method::SessionEnd, json!({"session": s})).await;
    let tape = std::fs::read_to_string(dir.path().join("tapes/component-badge--records.json"));
    let tape: Value = serde_json::from_str(&tape.unwrap()).unwrap();
    let entries = tape["entries"].as_array().unwrap().iter();
    let urls: Vec<_> = entries.map(|e| &e["request"]["url"]).collect();
    assert!(urls.contains(&&json!("{app}/outcome")), "{tape:#}");
    // The harness page is Spul's own.
    assert!(!tape.to_string().contains("__spul"), "{tape:#}");
}

#[tokio::test]
async fn a_component_the_table_does_not_name_is_not_found_with_the_choices() {
    let Some(options) = browser() else { return };
    let dir = repo("");
    let c = Client::new(dir.path(), options);
    let (s, _) = c.session("@x/web::unknown").await;
    let e = c
        .call(
            Method::ComponentMount,
            json!({"session": s, "component": "badges"}),
        )
        .await
        .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::NotFound, "{e:?}");
    let choices: Vec<String> = e
        .data
        .choices
        .unwrap_or_default()
        .into_iter()
        .map(|c| c.value)
        .collect();
    assert_eq!(choices, ["badge"]);
    c.ok(Method::SessionEnd, json!({"session": s})).await;
}

#[tokio::test]
async fn a_harness_that_throws_fails_the_test_with_its_error_on_the_log() {
    let Some(options) = browser() else { return };
    let dir = repo("");
    let c = Client::new(dir.path(), options);
    let (s, run) = c.session("@x/web::throws").await;
    let e = c.mount(&s, json!({"throw": true})).await.unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::NotActionable, "{e:?}");
    assert!(e.message.contains("the badge cannot show that"), "{e:?}");
    c.ok(Method::SessionEnd, json!({"session": s})).await;
    let logs = c.events(&run, "log").await;
    assert!(
        logs.iter().any(|l| l["body"]["text"]
            .as_str()
            .is_some_and(|t| t.contains("the badge cannot show that"))),
        "{logs:#?}"
    );
    let outcome = spul_timeline::Store::open(dir.path().join("timelines"))
        .unwrap()
        .run_info(&run)
        .unwrap()
        .outcome;
    assert_eq!(outcome, RunOutcome::Fail);
}

#[tokio::test]
async fn a_harness_page_that_does_not_build_is_a_tool_error() {
    let Some(options) = browser() else { return };
    let dir = repo("");
    write(
        dir.path(),
        "web/badge.ts",
        "import { thing } from \"some-package\";\nexport const Badge = thing;\n",
    );
    let c = Client::new(dir.path(), options);
    let (s, _) = c.session("@x/web::unbuilt").await;
    let e = c.mount(&s, json!({})).await.unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::ToolError, "{e:?}");
    assert!(e.message.contains("some-package"), "{e:?}");
    c.ok(Method::SessionEnd, json!({"session": s})).await;
}

#[tokio::test]
async fn building_a_mounted_component_remounts_it_in_place_with_its_props() {
    let Some(options) = browser() else { return };
    let dir = repo("");
    let c = Client::new(dir.path(), options);
    let (s, run) = c.session("@x/web::hot").await;
    c.mount(&s, json!({"outcome": "running"})).await.unwrap();
    assert!(c.shows(&s, "status", "Outcome: running").await);

    // A save under spul watch: it builds what changed, and the open
    // session shows the new code with the props it was mounted with.
    write(dir.path(), "web/badge.ts", &badge("Result"));
    let built = c
        .ok(Method::BuildRun, json!({"targets": ["component:badge"]}))
        .await;
    assert_eq!(built["outcome"], "pass", "{built}");
    assert!(c.shows(&s, "status", "Result: running").await);
    c.ok(Method::SessionEnd, json!({"session": s})).await;

    let mounts: Vec<Value> = c
        .events(&run, "action")
        .await
        .into_iter()
        .filter(|e| e["body"]["event"] == "component.mounted")
        .map(|e| e["body"]["props"].clone())
        .collect();
    assert_eq!(
        mounts,
        [json!({"outcome": "running"}), json!({"outcome": "running"})]
    );
}

#[tokio::test]
async fn building_something_else_leaves_a_mounted_component_alone() {
    let Some(options) = browser() else { return };
    let dir = repo("");
    let c = Client::new(dir.path(), options);
    let (s, run) = c.session("@x/web::cold").await;
    c.mount(&s, json!({"outcome": "pass"})).await.unwrap();
    // Unchanged: building it again does not remount it.
    c.ok(Method::BuildRun, json!({"targets": ["component:badge"]}))
        .await;
    assert!(c.shows(&s, "text", "mount 1").await);
    c.ok(Method::SessionEnd, json!({"session": s})).await;
    let mounts = c
        .events(&run, "action")
        .await
        .into_iter()
        .filter(|e| e["body"]["event"] == "component.mounted")
        .count();
    assert_eq!(mounts, 1);
}

#[tokio::test]
async fn mounting_before_the_app_opens_leaves_the_app_its_origin() {
    let Some(options) = browser() else { return };
    let dir = repo(
        "[world.fixtures.app]\nmatch = { url = \"http://app.test/\" }\n\
         response = { headers = { content-type = \"text/html\" }, body = \"<p id=out>waiting</p><script>fetch('/api/data').then(r => r.json()).then(j => { out.textContent = 'Got ' + j.value; }, () => { out.textContent = 'Failed'; });</script>\" }\n",
    );
    let r = dir.path();
    write(
        r,
        "package.json",
        r#"{"name":"root","private":true,"workspaces":["web"]}"#,
    );
    write(r, "web/package.json", r#"{"name":"@x/web"}"#);
    // The tape names the app's origin as {app}: it answers only once the
    // app's own origin, not the harness page's, is the app's.
    write(
        r,
        "web/tapes/late.json",
        &serde_json::to_string(&json!({
            "version": 1,
            "test": "@x/web::late",
            "recorded_at": "2026-12-20T00:00:00Z",
            "entries": [{
                "request": {"method": "GET", "url": "{app}/api/data"},
                "response": {"status": 200, "headers": {"content-type": "application/json"},
                             "body": "{\"value\":42}"}
            }]
        }))
        .unwrap(),
    );
    let c = Client::new(r, options);
    let (s, _) = c.session("@x/web::late").await;
    c.mount(&s, json!({"outcome": "pass"})).await.unwrap();
    c.ok(
        Method::AppOpen,
        json!({"session": s, "url": "http://app.test/"}),
    )
    .await;
    assert!(c.shows(&s, "text", "Got 42").await);
    c.ok(Method::SessionEnd, json!({"session": s})).await;
}

#[tokio::test]
async fn a_module_that_throws_as_it_loads_fails_the_mount_naming_it() {
    let Some(options) = browser() else { return };
    let dir = repo("");
    write(
        dir.path(),
        "web/count.ts",
        "throw new Error(\"count is broken\");\nexport const count = (): number => 1;\n",
    );
    let c = Client::new(dir.path(), options);
    let (s, _) = c.session("@x/web::broken").await;
    let e = c.mount(&s, json!({"outcome": "pass"})).await.unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::NotActionable, "{e:?}");
    assert!(e.message.contains("count is broken"), "{e:?}");
    c.ok(Method::SessionEnd, json!({"session": s})).await;
}

/// `component.mount` serves the page through the session's gated world;
/// a session with none, or an open one, is told so before anything builds.
#[tokio::test]
async fn without_a_gated_world_a_mount_is_a_tool_error_that_builds_nothing() {
    let Some(options) = browser() else { return };
    for world in ["", "[world]\nnetwork = \"open\"\n"] {
        let dir = repo("");
        let toml = std::fs::read_to_string(dir.path().join("spul.toml")).unwrap();
        let toml = toml.replace("[world]\nclock = { mode = \"real\" }\n", world);
        write(dir.path(), "spul.toml", &toml);
        let c = Client::new(dir.path(), options.clone());
        let (s, _) = c.session("@x/web::ungated").await;
        let e = c.mount(&s, json!({})).await.unwrap_err();
        assert_eq!(e.data.kind, ErrorKind::ToolError, "{world}: {e:?}");
        assert!(e.message.contains("[world]"), "{world}: {e:?}");
        assert!(
            !spul_build::components::page_dir(dir.path(), "badge").exists(),
            "{world}: nothing was built"
        );
        c.ok(Method::SessionEnd, json!({"session": s})).await;
    }
}

/// A repository with the product card of `framework`, a sample of
/// `spul-build`'s tests, as `[components.card]` with `wrapper`.
fn card(framework: &str, module: &str, wrapper: Option<&str>) -> tempfile::TempDir {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let t = tempfile::tempdir().unwrap();
    let shop = t.path().join("shop");
    copy_dir(
        &here.join("../spul-build/tests/samples").join(framework),
        &shop,
    );
    let export = [".tsx", ".ts"]
        .iter()
        .any(|e| module.ends_with(e))
        .then_some("export = \"ProductCard\"\n");
    let tests = if framework == "angular" {
        "testing"
    } else {
        "test"
    };
    let wrapper = wrapper.map(|w| format!("wrapper = \"shop/src/{tests}/{w}\"\n"));
    write(
        t.path(),
        "spul.toml",
        &format!(
            "[world]\nclock = {{ mode = \"real\" }}\n[components.card]\n\
             module = \"shop/src/{module}\"\nharness = \"{framework}\"\n\
             {}{}{}",
            // Angular's are in its own configuration.
            match framework {
                "angular" => "",
                _ => "css = [\"shop/src/index.css\"]\n",
            },
            export.unwrap_or_default(),
            wrapper.unwrap_or_default(),
        ),
    );
    write(
        t.path(),
        "shop/package.json",
        r#"{"name": "shop", "type": "module", "dependencies": {"react": "19", "react-dom": "19",
            "vue": "3", "svelte": "5"}, "devDependencies": {"vite": "8", "@vitejs/plugin-react": "6",
            "@vitejs/plugin-vue": "6", "@sveltejs/vite-plugin-svelte": "7"}}"#,
    );
    if framework == "angular" {
        let own = here.join("../spul-build/tests/samples/angular/node_modules");
        for package in [
            "build",
            "common",
            "compiler",
            "compiler-cli",
            "core",
            "platform-browser",
        ]
        .map(|p| format!("@angular/{p}"))
        .into_iter()
        .chain(["rxjs", "tslib", "typescript"].map(str::to_owned))
        {
            let installed = own.join(&package).canonicalize();
            let installed =
                installed.expect("run npm ci --prefix crates/spul-build/tests/samples/angular");
            let at = shop.join("node_modules").join(&package);
            fs::create_dir_all(at.parent().unwrap()).unwrap();
            make_link(installed, at).unwrap();
        }
        return t;
    }
    let ours = here.join("../../node_modules");
    let packages = [
        "vite",
        "react",
        "react-dom",
        "vue",
        "svelte",
        "@vitejs",
        "@sveltejs",
    ];
    fs::create_dir_all(shop.join("node_modules")).unwrap();
    for package in packages {
        let installed = ours.join(package).canonicalize();
        let installed = installed.expect("run npm ci at the repository root");
        make_link(installed, shop.join("node_modules").join(package)).unwrap();
    }
    t
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if entry.file_name() == "node_modules" {
            continue;
        }
        let kind = entry.file_type().unwrap();
        if kind.is_symlink() {
            make_link(fs::read_link(&path).unwrap(), to.join(entry.file_name())).unwrap();
        } else if kind.is_dir() {
            copy_dir(&path, &to.join(entry.file_name()));
        } else {
            fs::copy(&path, to.join(entry.file_name())).unwrap();
        }
    }
}

/// A link to a file or a directory, on any system.
fn make_link(target: impl AsRef<Path>, at: impl AsRef<Path>) -> std::io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, at);
    #[cfg(windows)]
    {
        let (target, at) = (target.as_ref(), at.as_ref());
        if at.parent().unwrap().join(target).is_dir() {
            std::os::windows::fs::symlink_dir(target, at)
        } else {
            std::os::windows::fs::symlink_file(target, at)
        }
    }
}

#[tokio::test]
async fn a_component_of_a_framework_mounts_as_its_app_mounts_it() {
    let Some(options) = browser() else { return };
    for (framework, module, wrapper) in [
        ("react", "ProductCard.tsx", "Providers.tsx"),
        ("vue", "ProductCard.vue", "plugins.ts"),
        ("vue", "ProductCard.vue", "Around.vue"),
        ("svelte", "ProductCard.svelte", "Providers.svelte"),
        ("angular", "app/product-card.ts", "app.config.ts"),
    ] {
        eprintln!("{framework} in {wrapper}");
        let dir = card(framework, module, Some(wrapper));
        let c = Client::new(dir.path(), options.clone());
        let (s, run) = c.session("component:card::adds").await;
        let mount = |name: &str| {
            c.ok(
                Method::ComponentMount,
                json!({"session": s, "component": "card", "props": {"name": name, "pence": 1200}}),
            )
        };
        mount("Enamel mug").await;
        assert!(c.shows(&s, "article", "Enamel mug").await);
        assert!(c.shows(&s, "img", "Sam's shop").await);
        assert!(c.shows(&s, "text", "£12.00").await);
        let button = json!({"role": "button", "name": "Add to basket"});
        let press = json!({"session": s, "intent": "tap", "locator": button});
        c.ok(Method::ActPerform, press).await;
        assert!(c.shows(&s, "text", "1 in your basket").await);
        // Mounted again, it starts afresh.
        mount("Hand grinder").await;
        assert!(c.shows(&s, "article", "Hand grinder").await);
        assert!(c.shows(&s, "text", "0 in your basket").await);
        c.ok(Method::SessionEnd, json!({"session": s})).await;
        // The picture came from the project's public files.
        let network = c.events(&run, "network").await;
        let failed = |e: &&Value| matches!(e["body"]["phase"].as_str(), Some("error" | "refused"));
        assert_eq!(network.iter().filter(failed).count(), 0, "{network:#?}");
    }
}

#[tokio::test]
async fn a_component_that_throws_as_it_mounts_fails_the_mount() {
    let Some(options) = browser() else { return };
    for (framework, module) in [
        ("react", "ProductCard.tsx"),
        ("vue", "ProductCard.vue"),
        ("svelte", "ProductCard.svelte"),
        ("angular", "app/product-card.ts"),
    ] {
        // With nothing around it that gives it a cart.
        let dir = card(framework, module, None);
        let c = Client::new(dir.path(), options.clone());
        let (s, _) = c.session("component:card::throws").await;
        let mounted = c
            .call(
                Method::ComponentMount,
                json!({"session": s, "component": "card", "props": {"name": "Mug", "pence": 1}}),
            )
            .await;
        let e = mounted.expect_err(framework);
        assert_eq!(e.data.kind, ErrorKind::NotActionable, "{framework}: {e:?}");
        assert!(format!("{e:?}").contains("useCart needs"), "{e:?}");
        c.ok(Method::SessionEnd, json!({"session": s})).await;
    }
}

#[tokio::test]
async fn an_angular_component_is_given_only_inputs_it_has() {
    let Some(options) = browser() else { return };
    let dir = card("angular", "app/product-card.ts", Some("app.config.ts"));
    let c = Client::new(dir.path(), options);
    let (s, _) = c.session("component:card::inputs").await;
    // A template that did either of these would not compile.
    for (props, why) in [
        (json!({"name": "Mug", "price": 1}), "has no input price"),
        (json!({"pence": 1}), "NG0950"),
    ] {
        let mount = json!({"session": s, "component": "card", "props": props});
        let e = c.call(Method::ComponentMount, mount).await.unwrap_err();
        assert_eq!(e.data.kind, ErrorKind::NotActionable, "{e:?}");
        assert!(format!("{e:?}").contains(why), "{e:?}");
    }
    c.ok(Method::SessionEnd, json!({"session": s})).await;
}
