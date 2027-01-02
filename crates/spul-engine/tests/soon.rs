//! Timers that fall due soon (`spec/probe.md`, "Due soon"), through the
//! wired engine and a real browser: whatever waits for the page to settle
//! runs them, and nothing else that waits for the clock.
//!
//! These need that browser (see `LaunchOptions::from_env`). Without it a
//! test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as in CI.

use std::time::Duration;

use serde_json::{json, Value};
use spul_browser::browser::LaunchOptions;
use spul_build::driver::Driver;
use spul_daemon::{Daemon, Dispatch};
use spul_engine::Wired;
use spul_protocol::protocol::{Error, Method};

/// What every page here starts with: `say` adds a line with the time, in
/// ms since the world's start.
const SAY: &str = r#"<script>
window.say = (what) => {
  const p = document.createElement('p');
  p.textContent = what + ' at ' + Math.floor(Date.now() - Date.parse('2026-01-01T00:00:00Z'));
  document.body.append(p);
};
</script><body>"#;

struct App {
    daemon: Daemon,
    session: String,
    run: String,
    _dir: tempfile::TempDir,
}

/// A session with `pages[0]` open; each page is served at its path. `None`
/// without a browser.
async fn app(clock: &str, pages: &[(&str, &str)]) -> Option<App> {
    let app = unopened(clock, pages).await?;
    app.open(pages[0].0).await.unwrap();
    Some(app)
}

async fn unopened(clock: &str, pages: &[(&str, &str)]) -> Option<App> {
    let Some(options) = LaunchOptions::from_env() else {
        assert!(
            std::env::var_os("SPUL_REQUIRE_BROWSER").is_none(),
            "SPUL_REQUIRE_BROWSER is set but no driver was found"
        );
        eprintln!("skipped: no driver (set SPUL_CHROMEDRIVER)");
        return None;
    };
    let dir = tempfile::tempdir().unwrap();
    let mut toml = format!("[world]\nclock = {{ start = \"2026-01-01T00:00:00Z\"{clock} }}\n");
    for (i, (path, html)) in pages.iter().enumerate() {
        let html = format!("{SAY}{html}");
        let url = match path.starts_with('/') {
            true => format!("http://app.test{path}"),
            false => (*path).to_owned(),
        };
        toml.push_str(&format!(
            "[world.fixtures.page{i}]\nmatch = {{ url = \"{url}\" }}\n\
             response = {{ headers = {{ content-type = \"text/html\" }}, body = {html:?} }}\n"
        ));
    }
    std::fs::write(dir.path().join("spul.toml"), &toml).unwrap();
    toml.push_str(
        "[world.fixtures.none]\nmatch = { url = \"http://app.test/none\" }\nresponse = { status = 204 }\n\
         [world.fixtures.file]\nmatch = { url = \"http://app.test/file\" }\n\
         response = { headers = { content-type = \"text/csv\", content-disposition = \"attachment\" }, body = \"a\" }\n",
    );
    std::fs::write(dir.path().join("spul.toml"), &toml).unwrap();
    let engine = Wired::new(Driver::new(dir.path()), dir.path().join("timelines"))
        .unwrap()
        .with_browser(Some(options));
    let daemon = Daemon::new(engine);
    let new = daemon.call(Method::SessionNew, json!({})).await.unwrap();
    Some(App {
        daemon,
        session: new["session"].as_str().unwrap().into(),
        run: new["run"].as_str().unwrap().into(),
        _dir: dir,
    })
}

impl App {
    async fn call(&self, method: Method, mut params: Value) -> Result<Value, Error> {
        params["session"] = json!(self.session);
        tokio::time::timeout(Duration::from_secs(60), self.daemon.call(method, params))
            .await
            .expect("timed out")
    }

    async fn open(&self, path: &str) -> Result<Value, Error> {
        let params = json!({"url": format!("http://app.test{path}")});
        self.call(Method::AppOpen, params).await
    }

    async fn act(&self, intent: &str, role: &str, name: &str, text: Option<&str>) -> Value {
        let mut params = json!({"intent": intent, "locator": {"role": role, "name": name}});
        if let Some(text) = text {
            params["text"] = json!(text);
        }
        self.call(Method::ActPerform, params).await.unwrap()
    }

    async fn tap(&self, button: &str) -> Value {
        self.act("tap", "button", button, None).await
    }

    /// The lines the page has said, in order.
    async fn says(&self) -> Vec<String> {
        fn said(node: &Value, out: &mut Vec<String>) {
            let name = node["name"].as_str().unwrap_or_default();
            if name.contains(" at ") && !out.iter().any(|line| line == name) {
                out.push(name.into());
            }
            for child in node["children"].as_array().into_iter().flatten() {
                said(child, out);
            }
        }
        let tree = self.call(Method::TreeGet, json!({})).await.unwrap();
        let mut out = Vec::new();
        said(&tree["root"], &mut out);
        out
    }

    /// Where the clock stands, in ms since the world's start.
    async fn at(&self) -> f64 {
        let now = self.call(Method::ClockNow, json!({})).await.unwrap();
        now["t"].as_f64().unwrap() / 1e6
    }

    async fn events(&self, stream: &str) -> Vec<Value> {
        let params = json!({"run": self.run, "streams": [stream]});
        let reply = self.daemon.call(Method::TimelineQuery, params).await;
        reply.unwrap()["events"].as_array().unwrap().clone()
    }

    /// The moves of the clock: from and to in ms, and why.
    async fn moves(&self) -> Vec<(f64, f64, String)> {
        let events = self.events("clock").await;
        let moves = events.iter().map(|e| &e["body"]);
        moves
            .filter(|b| b["kind"] == "advance")
            .map(|b| {
                let ms = |at: &str| b[at].as_f64().unwrap() / 1e6;
                (ms("from"), ms("to"), b["reason"].as_str().unwrap().into())
            })
            .collect()
    }

    async fn end(self) {
        self.call(Method::SessionEnd, json!({})).await.unwrap();
    }
}

fn settle(from: f64, to: f64) -> (f64, f64, String) {
    (from, to, "settle".into())
}

const CHAIN: &str = r#"<button onclick="
  setTimeout(() => { say('Checked'); setTimeout(() => say('Sent'), 20); }, 5);
  setTimeout(() => say('Reminded'), 301);
">Pay</button>"#;

#[tokio::test]
async fn a_tap_runs_the_timers_it_set_that_fall_due_soon_and_says_so_once() {
    let Some(app) = app("", &[("/", CHAIN)]).await else {
        return;
    };
    let done = app.tap("Pay").await;
    assert_eq!(done["outcome"], "pass", "{done}");
    assert!(done["diff"].to_string().contains("Sent at 25"), "{done}");
    assert_eq!(app.says().await, ["Checked at 5", "Sent at 25"]);
    assert_eq!(app.moves().await, [settle(0.0, 25.0)]);
    // It is the action's doing.
    let action = app.events("action").await.pop().unwrap();
    let moved = app.events("clock").await.pop().unwrap();
    assert_eq!(moved["cause"], json!(action["seq"].to_string()), "{moved}");
    // The page's two, and any the probes set to follow what those changed.
    assert!(moved["body"]["fired"].as_u64().unwrap() >= 2, "{moved}");

    // The last waits for the clock, which goes just as far as it is asked.
    let params = json!({"ms": 275});
    app.call(Method::ClockAdvance, params).await.unwrap();
    assert_eq!(app.says().await.len(), 2);
    app.call(Method::ClockAdvance, json!({"ms": 1}))
        .await
        .unwrap();
    assert_eq!(app.says().await.last().unwrap(), "Reminded at 301");
    app.end().await;
}

#[tokio::test]
async fn soon_ms_says_how_soon_and_0_turns_it_off() {
    for (soon, said) in [(0, vec![]), (10, vec!["Checked at 5"])] {
        let Some(app) = app(&format!(", soon_ms = {soon}"), &[("/", CHAIN)]).await else {
            return;
        };
        app.tap("Pay").await;
        assert_eq!(app.says().await, said, "{soon}");
        app.end().await;
    }
}

#[tokio::test]
async fn a_page_that_loads_runs_its_soon_timers_also_in_a_frame() {
    // The frame says its own time: its clock moves before the page's does.
    let page = r#"<iframe srcdoc="<script>
      setTimeout(() => parent.say('Framed ' + Date.now() % 1000), 20);
      setTimeout(() => parent.say('Late'), 400);
    </script>"></iframe><script>setTimeout(() => say('Loaded'), 30)</script>"#;
    let Some(app) = app("", &[("/", page)]).await else {
        return;
    };
    assert_eq!(app.says().await, ["Framed 20 at 0", "Loaded at 30"]);
    assert_eq!(app.moves().await, [settle(0.0, 30.0)]);
    app.end().await;
}

#[tokio::test]
async fn an_animation_that_never_ends_moves_the_clock_for_no_tap_after_it_began() {
    let page = r#"<button onclick="say('Tapped')">Tap</button>
      <button onclick="requestAnimationFrame(() => say('Drawn'))">Draw</button><script>
      const loop = () => requestAnimationFrame(loop); loop();
      setInterval(() => {}, 5);
      </script>"#;
    let Some(app) = app("", &[("/", page)]).await else {
        return;
    };
    assert_eq!(app.at().await, 300.0);
    for _ in 0..3 {
        app.tap("Tap").await;
    }
    assert_eq!(app.at().await, 300.0);
    // A tap that asks for a frame of its own gets it.
    app.tap("Draw").await;
    assert_eq!(app.says().await, ["Tapped at 300", "Drawn at 316"]);
    assert_eq!(app.moves().await.len(), 2);
    app.end().await;
}

/// A page with no script waits for work this way: it asks the server again
/// every few seconds. That is the browser's own timer, on real time.
#[tokio::test]
async fn a_page_s_own_refresh_waits_for_the_clock() {
    let refresh = |content: &str, says: &str| {
        format!("<meta http-equiv=refresh content=\"{content}\"><script>say('{says}')</script>")
    };
    // One that says how often it has loaded: its name outlives a reload.
    let again = refresh("1", "Waiting ' + (name = +name + 1) + '");
    let pages = [
        ("/", again),
        ("/to", refresh("1; URL='/done'", "Leaving")),
        ("/done", "<script>say('Done')</script>".into()),
        ("/gone", refresh("0;url=/done", "Moved")),
    ];
    let pages: Vec<_> = pages.iter().map(|(at, html)| (*at, &**html)).collect();
    let Some(app) = app("", &pages).await else {
        return;
    };
    let advance = |ms: u64| app.call(Method::ClockAdvance, json!({ "ms": ms }));
    // Longer than the browser would have waited.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(app.says().await, ["Waiting 1 at 0"]);
    advance(999).await.unwrap();
    assert_eq!(app.says().await, ["Waiting 1 at 0"]);
    advance(1).await.unwrap();
    assert_eq!(app.says().await, ["Waiting 2 at 1000"]);
    app.open("/to").await.unwrap();
    assert_eq!(app.says().await, ["Leaving at 1000"]);
    advance(1000).await.unwrap();
    assert_eq!(app.says().await, ["Done at 2000"]);
    // One that waits for nothing is followed at once.
    app.open("/gone").await.unwrap();
    assert_eq!(app.says().await, ["Done at 2000"]);
    app.end().await;
}

#[tokio::test]
async fn a_page_a_soon_timer_opens_starts_where_the_clock_is() {
    let first = r#"<button onclick="setTimeout(() => location.href = '/next', 30)">Go</button>"#;
    let next = r#"<h1>Next</h1><script>say('Opened'); setTimeout(() => say('Ready'), 10);
      setTimeout(() => say('Later'), 400);</script>"#;
    let Some(app) = app("", &[("/", first), ("/next", next)]).await else {
        return;
    };
    let done = app.tap("Go").await;
    // The reply is the new page, whole.
    assert_eq!(done["diff"]["ops"][0]["op"], "root", "{done}");
    assert_eq!(app.says().await, ["Opened at 30", "Ready at 40"]);
    assert_eq!(app.moves().await.len(), 1);
    assert_eq!(app.at().await, 40.0);
    app.end().await;
}

#[tokio::test]
async fn typing_waits_out_a_debounce_that_is_an_interval_cleared_when_it_runs() {
    // As RxJS's debounceTime does, in any Angular search box.
    let page = r#"<label>Name <input oninput="
        clearInterval(window.wait);
        window.wait = setInterval(() => {
          clearInterval(window.wait);
          say('Checked ' + this.value);
        }, 30);
      "></label><script>setInterval(() => {}, 250)</script>"#;
    let Some(app) = app("", &[("/", page)]).await else {
        return;
    };
    // One that goes on running is waited for once, and never again.
    assert_eq!(app.at().await, 250.0);
    app.act("type", "textbox", "Name", Some("Sam")).await;
    assert_eq!(app.says().await, ["Checked Sam at 280"]);
    assert_eq!(app.at().await, 280.0);
    app.end().await;
}

#[tokio::test]
async fn typing_waits_out_a_short_debounce_and_leaves_a_long_one_to_the_clock() {
    let page = r#"<label>Name <input oninput="
        clearTimeout(window.short); clearTimeout(window.long);
        window.short = setTimeout(() => say('Checked ' + this.value), 30);
        window.long = setTimeout(() => say('Searched ' + this.value), 400);
      "></label>"#;
    let Some(app) = app("", &[("/", page)]).await else {
        return;
    };
    app.act("type", "textbox", "Name", Some("Sam")).await;
    assert_eq!(app.says().await, ["Checked Sam at 30"]);
    app.call(Method::ClockAdvance, json!({"ms": 370}))
        .await
        .unwrap();
    assert_eq!(
        app.says().await,
        ["Checked Sam at 30", "Searched Sam at 400"]
    );
    app.end().await;
}

#[tokio::test]
async fn a_page_whose_answers_set_new_timers_cannot_keep_an_action_going() {
    let page = r#"<button onclick="again()">Go</button><button>Other</button><script>
      let n = 0;
      const again = () => fetch('/').then((r) => r.text()).then(() => {
        say('Asked ' + ++n);
        setTimeout(again, 250);
      });
      </script>"#;
    let Some(app) = app("", &[("/", page)]).await else {
        return;
    };
    app.tap("Go").await;
    assert_eq!(
        app.says().await,
        [
            "Asked 1 at 0",
            "Asked 2 at 250",
            "Asked 3 at 500",
            "Asked 4 at 750",
            "Asked 5 at 1000"
        ]
    );
    assert_eq!(app.at().await, 1000.0);
    // Its second is over, so the next tap leaves it where it is.
    app.tap("Other").await;
    assert_eq!(app.at().await, 1000.0);
    app.end().await;
}

#[tokio::test]
async fn a_tap_waits_for_the_frame_it_adds_and_runs_its_soon_timers() {
    let framed = "<script>setTimeout(() => {}, 20)</script>";
    let page = r#"<script>
      const add = (of) => document.body.append(Object.assign(document.createElement('iframe'), of));
      const code = "<script>setTimeout(() => parent.say('Written ' + Date.now() % 1000), 20)<" + "/script>";
      </script>
      <button onclick="add({ srcdoc: code })">Write</button>
      <button onclick="add({ src: '/framed' })">Same</button>
      <button onclick="add({ src: 'http://other.test/framed' })">Other</button>
      <button onclick="add({})">Empty</button>
      <button onclick="add({ src: '/framed', sandbox: '' })">Still</button>
      <button onclick="add({ src: '/framed' }); document.querySelector('iframe').remove()">Gone</button>
      <button onclick="add({ src: 'http://nowhere.test/' })">Broken</button>
      <button onclick="add({ src: '/none' })">None</button>
      <button onclick="add({ src: '/file' })">File</button>
      <button onclick="add({ src: 'http://other.test/within' })">Within</button>
      <button onclick="add({ src: '/seen' })">Seen</button>
      <button onclick="add({ src: 'http://other.test/seen' })">Seen elsewhere</button>
      <button onclick="add({ src: '/later' })">Later</button>"#;
    // Work that begins some tasks after the frame's load event.
    let seen = "<p>Seen</p><script>onload = () => new IntersectionObserver((_, o) => {
      o.disconnect();
      setTimeout(() => {}, 20);
      }).observe(document.querySelector('p'))</script>";
    let later = "<script>onload = () => {
      const { port1, port2 } = new MessageChannel();
      let left = 3;
      port1.onmessage = () => --left ? port2.postMessage(0) : setTimeout(() => {}, 20);
      port2.postMessage(0);
      }</script>";
    let pages = [
        ("/", page),
        ("/framed", framed),
        ("http://other.test/framed", framed),
        ("/seen", seen),
        ("http://other.test/seen", seen),
        ("/later", later),
        (
            "http://other.test/within",
            "<iframe src='http://app.test/none'></iframe>",
        ),
    ];
    for (button, at) in [
        ("Write", 20.0),
        ("Same", 20.0),
        ("Other", 20.0),
        ("Seen", 20.0),
        ("Seen elsewhere", 20.0),
        ("Later", 20.0),
        // A frame that says nothing, or never loads, holds nothing up.
        ("Empty", 0.0),
        ("Still", 0.0),
        ("Gone", 0.0),
        ("Broken", 0.0),
        ("None", 0.0),
        ("File", 0.0),
        ("Within", 0.0),
    ] {
        let Some(app) = app("", &pages).await else {
            return;
        };
        let done = app.tap(button).await;
        assert_eq!(done["outcome"], "pass", "{button}: {done}");
        assert_eq!(app.at().await, at, "{button}");
        assert_eq!(app.says().await.len(), usize::from(button == "Write"));
        app.end().await;
    }
}

#[tokio::test]
async fn a_frame_that_a_page_writes_hears_nothing_from_spul() {
    let page = r#"<button onclick="fill()">Write</button><script>
      function fill() {
        const { contentDocument: d } = document.body.appendChild(document.createElement('iframe'));
        d.open();
        d.write("<script>addEventListener('message', (e) => parent.say(JSON.stringify(e.data)));" +
          "setTimeout(() => parent.say('Written'), 20)<" + "/script>");
        d.close();
      }
      </script>"#;
    let Some(app) = app("", &[("/", page)]).await else {
        return;
    };
    app.tap("Write").await;
    // The page's own clock follows its frames'.
    assert_eq!(app.says().await, ["Written at 0"]);
    assert_eq!(app.at().await, 20.0);
    app.end().await;
}

#[tokio::test]
async fn a_poll_that_the_page_cancels_does_not_keep_later_timers_from_running() {
    for (ask, cancel) in [
        (
            "x = new XMLHttpRequest(); x.open('GET', '/'); x.onload = next; x.send();",
            "x.abort();",
        ),
        (
            "x = new AbortController(); fetch('/', { signal: x.signal }).then(next, () => {});",
            "x.abort(); await 0; await 0; await 0; await 0;",
        ),
        (
            "x = new AbortController(); \
             fetch(new Request('/', { signal: x.signal })).then(next, () => {});",
            "x.abort(); await 0; await 0; await 0; await 0;",
        ),
    ] {
        let page = format!(
            r#"<button onclick="again()">Poll</button>
              <button onclick="setTimeout(save, 250)">Save</button><script>
              let x;
              const next = () => setTimeout(again, 200);
              function again() {{ {ask} }}
              async function save() {{ {cancel} setTimeout(() => say('Saved'), 100); }}
              </script>"#
        );
        let Some(app) = app("", &[("/", &page)]).await else {
            return;
        };
        app.tap("Poll").await;
        app.tap("Save").await;
        assert_eq!(app.says().await, ["Saved at 1350"], "{cancel}");
        app.end().await;
    }
}

#[tokio::test]
async fn an_answer_that_no_soon_timer_asked_for_joins_no_other_answers_chain() {
    // The poll's answer keeps the page busy until the other is there too: an
    // event's time is real.
    let page = r#"<button onclick="again()">Poll</button>
      <button onclick="setTimeout(load, 500)">Load</button><button>Other</button><script>
      const real = () => new Event('now').timeStamp;
      const again = () => fetch('/').then(() => {
        setTimeout(again, 250);
        for (const end = real() + 100; real() < end; );
      });
      const load = () => fetch('/').then(() => setTimeout(() => say('Shown'), 100));
      </script>"#;
    let Some(app) = app("", &[("/", page)]).await else {
        return;
    };
    app.tap("Poll").await;
    app.tap("Load").await;
    app.call(Method::ClockAdvance, json!({"ms": 500}))
        .await
        .unwrap();
    app.tap("Other").await;
    assert_eq!(app.says().await, ["Shown at 1600"]);
    app.end().await;
}

#[tokio::test]
async fn an_endless_poll_moves_the_clock_for_one_tap() {
    for ask in [
        "fetch('/').then((r) => r.json()).catch(() => {}).then(next)",
        "fetch('/').then(next)",
        "fetch('http://nowhere.test/').catch(next)",
        "{ const x = new XMLHttpRequest(); x.open('GET', '/'); x.onload = next; x.send(); }",
        "{ const x = new XMLHttpRequest(); x.open('GET', '/'); \
           x.onreadystatechange = () => x.readyState === 4 && next(); x.send(); }",
    ] {
        let page = format!(
            r#"<button onclick="again()">Go</button><button>Other</button><script>
              const next = () => setTimeout(again, 200);
              function again() {{ {ask} }}
              </script>"#
        );
        let Some(app) = app("", &[("/", &page)]).await else {
            return;
        };
        app.tap("Go").await;
        assert_eq!(app.at().await, 1000.0, "{ask}");
        app.tap("Other").await;
        assert_eq!(app.at().await, 1000.0, "{ask}");
        app.end().await;
    }
}
