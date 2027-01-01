//! The browser session against a real headless browser (Chrome or Firefox).
//!
//! These need a browser; see `support::launch`.

mod support;

use std::time::Duration;

use serde_json::json;
#[cfg(unix)]
use spul_browser::browser::Browser;
use spul_browser::browser::BrowserKind;
use spul_browser::BrowserSession;
use spul_protocol::{
    protocol::{LogLevel, ProbeMessage},
    tool::ToolError,
};
#[cfg(unix)]
use support::options;
use support::{launch, serve, within};
use tokio::net::TcpListener;

#[tokio::test]
async fn navigate_loads_the_page_in_the_sessions_context() {
    let Some(browser) = launch().await else {
        return;
    };
    let url = serve("<title>hello</title><p>hello</p>").await;
    within(browser.navigate(&url)).await.unwrap();
    let tree = within(browser.bidi().command(
        "browsingContext.getTree",
        json!({"root": browser.context()}),
    ))
    .await
    .unwrap();
    assert_eq!(tree["contexts"][0]["url"], url.as_str());
    within(browser.close()).await.unwrap();
}

/// As one that lacks a library does. On Windows this takes a minute.
#[cfg(unix)]
#[tokio::test]
async fn a_chrome_that_ends_as_it_starts_is_said_to_at_once() {
    let Some(mut options) = options() else {
        return;
    };
    if options.browser != BrowserKind::Chrome {
        return;
    }
    options.binary = Some("/usr/bin/false".into());
    let started = std::time::Instant::now();
    let err = within(Browser::launch(&options)).await.unwrap_err();
    assert!(err.to_string().contains("exited"), "{err}");
    assert!(started.elapsed() < Duration::from_secs(20), "{err}");
}

#[tokio::test]
async fn a_failed_navigation_is_a_tool_error() {
    let Some(browser) = launch().await else {
        return;
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let err = within(browser.navigate(&format!("http://{addr}/")))
        .await
        .unwrap_err();
    assert!(matches!(err, ToolError::Internal(_)), "{err:?}");
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn the_preload_script_runs_first_and_its_messages_reach_the_daemon() {
    let Some(browser) = launch().await else {
        return;
    };
    within(browser.add_preload_script(
        "(send) => send({type: 'log', level: 'info', text: 'page ran first: ' + (globalThis.pageRan === true)})",
    ))
    .await
    .unwrap();
    let url = serve("<script>globalThis.pageRan = true</script>").await;
    within(browser.navigate(&url)).await.unwrap();
    let message = within(browser.next_probe_message()).await.unwrap();
    assert_eq!(
        message,
        ProbeMessage::Log {
            level: LogLevel::Info,
            text: "page ran first: false".into()
        }
    );
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn each_load_is_its_own_document_and_its_messages_name_it() {
    let Some(browser) = launch().await else {
        return;
    };
    within(
        browser.add_preload_script(
            "(send) => send({type: 'log', level: 'info', text: location.href})",
        ),
    )
    .await
    .unwrap();
    let url = serve("<h1>Same page</h1>").await;
    let mut documents = Vec::new();
    for _ in 0..2 {
        within(browser.navigate(&url)).await.unwrap();
        let document = within(browser.document()).await.unwrap();
        assert!(document.is_some());
        assert_eq!(document, within(browser.document()).await.unwrap());
        // Firefox runs the script in the empty page a tab opens with too.
        let sender = loop {
            let (sender, message) = within(browser.next_probe_message_from()).await.unwrap();
            if matches!(message, ProbeMessage::Log { text, .. } if text == url) {
                break sender;
            }
            assert_ne!(sender, document);
        };
        assert_eq!(sender, document);
        documents.push(document);
    }
    assert_ne!(documents[0], documents[1]);
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn a_message_that_is_not_a_probe_message_is_a_tool_error() {
    let Some(browser) = launch().await else {
        return;
    };
    within(browser.add_preload_script("(send) => send({type: 'nonsense'})"))
        .await
        .unwrap();
    within(browser.navigate(&serve("<p>x</p>").await))
        .await
        .unwrap();
    let err = within(browser.next_probe_message()).await.unwrap_err();
    assert!(matches!(err, ToolError::Internal(_)), "{err:?}");
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn probe_call_reaches_the_probe_hook_and_returns_its_reply() {
    let Some(browser) = launch().await else {
        return;
    };
    within(browser.add_preload_script(
        "() => { globalThis.__spulProbe = { call: async (c) => ({ echo: c, depth: { a: [1, { b: 2 }] } }) } }",
    ))
    .await
    .unwrap();
    within(browser.navigate(&serve("<p>x</p>").await))
        .await
        .unwrap();
    let reply = within(browser.probe_call(json!({"type": "hitTest", "x": 1.5, "y": 2})))
        .await
        .unwrap();
    assert_eq!(
        reply,
        json!({"echo": {"type": "hitTest", "x": 1.5, "y": 2}, "depth": {"a": [1, {"b": 2}]}})
    );
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn probe_call_returns_a_reply_where_the_page_has_promises_of_its_own() {
    let Some(browser) = launch().await else {
        return;
    };
    within(
        browser.add_preload_script("() => { globalThis.__spulProbe = { call: async (c) => c } }"),
    )
    .await
    .unwrap();
    // As zone.js does, which an Angular app of before version 21 goes by:
    // the browser takes neither for a promise it can wait for.
    let page = "<script>\
        const native = Promise;\
        const then = native.prototype.then;\
        globalThis.Promise = class Mine {\
          constructor(run) { this.inner = new native(run); }\
          then(ok = (value) => value, no) {\
            return new Mine((done, failed) => {\
              const run = (value) => { try { done(ok(value)); } catch (e) { failed(e); } };\
              then.call(this.inner, run, no ?? failed);\
            });\
          }\
          static resolve(value) { return new Mine((done) => done(value)); }\
        };\
        native.prototype.then = function (...on) {\
          return new Promise((done, failed) => { then.call(this, done, failed); }).then(...on);\
        };\
        </script>";
    within(browser.navigate(&serve(page).await)).await.unwrap();
    let reply = within(browser.probe_call(json!({"type": "clock.now"})))
        .await
        .unwrap();
    assert_eq!(reply, json!({"type": "clock.now"}));
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn perform_input_dispatches_pointer_actions_to_the_page() {
    let Some(browser) = launch().await else {
        return;
    };
    within(browser.add_preload_script("(send) => { globalThis.__send = send }"))
        .await
        .unwrap();
    let url = serve(
        "<button style='position:fixed;left:0;top:0;width:200px;height:200px' \
         onclick=\"__send({type:'log',level:'info',text:'clicked'})\">Go</button>",
    )
    .await;
    within(browser.navigate(&url)).await.unwrap();
    within(browser.perform_input(json!([{
        "type": "pointer", "id": "mouse",
        "actions": [
            {"type": "pointerMove", "x": 50, "y": 50},
            {"type": "pointerDown", "button": 0},
            {"type": "pointerUp", "button": 0}
        ]
    }])))
    .await
    .unwrap();
    let message = within(browser.next_probe_message()).await.unwrap();
    assert_eq!(
        message,
        ProbeMessage::Log {
            level: LogLevel::Info,
            text: "clicked".into()
        }
    );
    within(browser.close()).await.unwrap();
}

/// The probe message a log line sends, the way the test frames report.
fn log(text: &str) -> ProbeMessage {
    ProbeMessage::Log {
        level: LogLevel::Info,
        text: text.into(),
    }
}

/// A page on 127.0.0.1 holding a frame on localhost (another origin, and
/// in Firefox another process) whose content box starts at (42, 52). Waits
/// for the frame to say it is ready.
async fn open_cross_origin_frame(browser: &impl BrowserSession, frame: &'static str) {
    within(browser.add_preload_script("(send) => { globalThis.__send = send }"))
        .await
        .unwrap();
    let frame = serve(frame).await.replace("127.0.0.1", "localhost");
    let page = format!(
        "<body style='margin:0'><iframe style='position:absolute;left:30px;top:40px;\
         border:5px solid;padding:7px;width:300px;height:200px' src='{frame}'></iframe></body>"
    );
    let url = serve(Box::leak(page.into_boxed_str())).await;
    within(browser.navigate(&url)).await.unwrap();
    assert_eq!(
        within(browser.next_probe_message()).await.unwrap(),
        log("ready")
    );
}

fn click_at(x: f64, y: f64) -> serde_json::Value {
    json!([{
        "type": "pointer", "id": "mouse",
        "actions": [
            {"type": "pointerMove", "x": x, "y": y},
            {"type": "pointerDown", "button": 0},
            {"type": "pointerUp", "button": 0}
        ]
    }])
}

#[tokio::test]
async fn a_click_reaches_a_button_inside_a_cross_origin_frame() {
    let Some(browser) = launch().await else {
        return;
    };
    open_cross_origin_frame(
        &browser,
        "<body style='margin:0'><button style='width:200px;height:100px' \
         onclick=\"__send({type:'log',level:'info',text:`clicked ${event.clientX},${event.clientY}`})\">\
         Go</button><script>__send({type:'log',level:'info',text:'ready'})</script></body>",
    )
    .await;
    within(browser.perform_input(click_at(92.0, 102.0)))
        .await
        .unwrap();
    assert_eq!(
        within(browser.next_probe_message()).await.unwrap(),
        log("clicked 50,50")
    );
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn a_press_after_a_separate_move_reaches_the_frame_the_pointer_is_in() {
    let Some(browser) = launch().await else {
        return;
    };
    open_cross_origin_frame(
        &browser,
        "<body style='margin:0'><button style='width:200px;height:100px' \
         onclick=\"__send({type:'log',level:'info',text:`clicked ${event.clientX},${event.clientY}`})\">\
         Go</button><script>__send({type:'log',level:'info',text:'ready'})</script></body>",
    )
    .await;
    // The action pipeline aims first and presses in a later call.
    within(browser.perform_input(json!([{
        "type": "pointer", "id": "mouse",
        "actions": [{"type": "pointerMove", "x": 92.0, "y": 102.0}]
    }])))
    .await
    .unwrap();
    within(browser.perform_input(json!([{
        "type": "pointer", "id": "mouse",
        "actions": [
            {"type": "pointerDown", "button": 0},
            {"type": "pointerUp", "button": 0}
        ]
    }])))
    .await
    .unwrap();
    assert_eq!(
        within(browser.next_probe_message()).await.unwrap(),
        log("clicked 50,50")
    );
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn a_wheel_over_a_frame_that_cannot_scroll_scrolls_the_page() {
    let Some(browser) = launch().await else {
        return;
    };
    // The page's scroll offset once it has moved, or after two seconds if
    // it never does.
    within(browser.add_preload_script(
        "(send) => { globalThis.__spulProbe = { call: () => scrollY > 0 ? scrollY : \
         new Promise((r) => { addEventListener('scroll', () => r(scrollY), {once: true}); \
         setTimeout(() => r(scrollY), 2000); }) } }",
    ))
    .await
    .unwrap();
    let frame = serve("<p>ad</p>").await.replace("127.0.0.1", "localhost");
    let page = format!(
        "<body style='margin:0;height:5000px'><iframe style='width:300px;height:200px;border:0' \
         src='{frame}'></iframe></body>"
    );
    let url = serve(Box::leak(page.into_boxed_str())).await;
    within(browser.navigate(&url)).await.unwrap();
    within(browser.perform_input(json!([{
        "type": "wheel", "id": "wheel",
        "actions": [{"type": "scroll", "x": 100, "y": 100, "deltaX": 0, "deltaY": 300}]
    }])))
    .await
    .unwrap();
    let scrolled = within(browser.probe_call(json!({"type": "scrollY"})))
        .await
        .unwrap();
    assert!(
        scrolled.as_f64().is_some_and(|y| y > 0.0),
        "the page did not scroll: scrollY {scrolled}"
    );
    within(browser.close()).await.unwrap();
}

/// As a frame is while it loads, for a moment.
#[tokio::test]
async fn a_wheel_over_a_frame_with_nothing_in_it_yet_scrolls_the_page() {
    let Some(browser) = launch().await else {
        return;
    };
    within(browser.add_preload_script(
        "(send) => { globalThis.__spulProbe = { call: () => scrollY > 0 ? scrollY : \
         new Promise((r) => { addEventListener('scroll', () => r(scrollY), {once: true}); \
         setTimeout(() => r(scrollY), 2000); }) } }",
    ))
    .await
    .unwrap();
    let url = serve(
        "<body style='margin:0;height:5000px'><iframe style='width:300px;height:200px;border:0' \
         srcdoc='<script>document.documentElement.remove()</script>'></iframe></body>",
    )
    .await;
    within(browser.navigate(&url)).await.unwrap();
    within(browser.perform_input(json!([{
        "type": "wheel", "id": "wheel",
        "actions": [{"type": "scroll", "x": 100, "y": 100, "deltaX": 0, "deltaY": 300}]
    }])))
    .await
    .unwrap();
    let scrolled = within(browser.probe_call(json!({"type": "scrollY"})))
        .await
        .unwrap();
    assert!(scrolled.as_f64().is_some_and(|y| y > 0.0), "{scrolled}");
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn keys_reach_a_field_focused_inside_a_cross_origin_frame() {
    let Some(browser) = launch().await else {
        return;
    };
    open_cross_origin_frame(
        &browser,
        "<body style='margin:0'><input style='width:200px;height:40px' \
         oninput=\"__send({type:'log',level:'info',text:'typed '+this.value})\">\
         <script>__send({type:'log',level:'info',text:'ready'})</script></body>",
    )
    .await;
    within(browser.perform_input(click_at(92.0, 72.0)))
        .await
        .unwrap();
    within(browser.perform_input(json!([{
        "type": "key", "id": "keyboard",
        "actions": [{"type": "keyDown", "value": "x"}, {"type": "keyUp", "value": "x"}]
    }])))
    .await
    .unwrap();
    assert_eq!(
        within(browser.next_probe_message()).await.unwrap(),
        log("typed x")
    );
    within(browser.close()).await.unwrap();
}

/// Spul looks for the frame under the pointer only in a page that has had
/// one, so it has to hear of a frame before it aims at it.
#[tokio::test]
async fn a_click_reaches_a_frame_the_page_added_a_moment_ago() {
    let Some(browser) = launch().await else {
        return;
    };
    within(browser.add_preload_script(
        "(send) => { if (window !== top) return; \
         globalThis.__spulProbe = { call: () => { \
           const frame = document.createElement('iframe'); \
           frame.style = 'position:absolute;left:0;top:0;width:300px;height:200px;border:0'; \
           document.body.append(frame); \
           frame.contentWindow.addEventListener('click', (e) => \
             send({type:'log',level:'info',text:`frame ${e.clientX},${e.clientY}`})); \
         } }; \
         addEventListener('click', () => send({type:'log',level:'info',text:'page'})) }",
    ))
    .await
    .unwrap();
    for _ in 0..20 {
        // A page of its own each time, with no frame yet.
        let url = serve("<body style='margin:0'></body>").await;
        within(browser.navigate(&url)).await.unwrap();
        within(browser.probe_call(json!({"type": "add"})))
            .await
            .unwrap();
        within(browser.perform_input(click_at(50.0, 60.0)))
            .await
            .unwrap();
        assert_eq!(
            within(browser.next_probe_message()).await.unwrap(),
            log("frame 50,60")
        );
    }
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn capture_frame_returns_a_png() {
    let Some(browser) = launch().await else {
        return;
    };
    within(browser.navigate(&serve("<p>frame</p>").await))
        .await
        .unwrap();
    let png = within(browser.capture_frame()).await.unwrap();
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    within(browser.close()).await.unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn dropping_the_session_without_closing_still_stops_the_browser() {
    let Some(browser) = launch().await else {
        return;
    };
    let pid = browser
        .browser_pid()
        .expect("the session reports the browser's pid");
    drop(browser);
    // The browser exits asynchronously; bound the wait rather than sleep.
    within(async {
        while is_running(pid) {
            tokio::task::yield_now().await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
}

#[tokio::test]
async fn closing_the_browser_removes_its_profile() {
    let Some(browser) = launch().await else {
        return;
    };
    let profile = browser
        .profile_dir()
        .expect("the browser has a profile directory")
        .to_owned();
    assert!(profile.exists());
    within(browser.close()).await.unwrap();
    assert!(!profile.exists(), "{}", profile.display());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn dropping_the_browser_removes_its_profile_once_it_exits() {
    let Some(browser) = launch().await else {
        return;
    };
    let profile = browser
        .profile_dir()
        .expect("the browser has a profile directory")
        .to_owned();
    drop(browser);
    wait_until_removed(&profile).await;
}

/// Waits for a dropped browser's profile to be removed, which a thread
/// does once the browser has exited. If it is still there after 30s, fails
/// with what is left in it and which processes still name it.
#[cfg(target_os = "linux")]
async fn wait_until_removed(profile: &std::path::Path) {
    for _ in 0..600 {
        if !profile.exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let left: Vec<_> = std::fs::read_dir(profile)
        .map(|dir| dir.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    let mut holders = Vec::new();
    for entry in std::fs::read_dir("/proc").unwrap().flatten() {
        let Ok(cmdline) = std::fs::read(entry.path().join("cmdline")) else {
            continue;
        };
        let cmdline = String::from_utf8_lossy(&cmdline).replace('\0', " ");
        if cmdline.contains(&*profile.to_string_lossy()) {
            let stat = std::fs::read_to_string(entry.path().join("stat")).unwrap_or_default();
            holders.push(format!("{stat:.60} :: {cmdline:.300}"));
        }
    }
    panic!(
        "the profile is still there after 30s: {}\nleft: {left:#?}\nprocesses naming it: {holders:#?}",
        profile.display()
    );
}

/// Kills the browser outright, as a crash would, and waits until it is gone.
#[cfg(target_os = "linux")]
async fn crash(browser: &spul_browser::browser::Browser) {
    let pid = browser
        .browser_pid()
        .expect("the session reports the browser's pid");
    let killed = std::process::Command::new("kill")
        .args(["-KILL", &pid.to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
    within(async {
        while is_running(pid) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn closing_a_crashed_browser_removes_its_profile() {
    let Some(browser) = launch().await else {
        return;
    };
    let profile = browser
        .profile_dir()
        .expect("the browser has a profile directory")
        .to_owned();
    crash(&browser).await;
    // Firefox's BiDi connection is gone, so closing fails there; chromedriver
    // still ends the session. Either way the profile goes.
    let _ = within(browser.close()).await;
    assert!(!profile.exists(), "{}", profile.display());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn dropping_a_crashed_browser_removes_its_profile() {
    let Some(browser) = launch().await else {
        return;
    };
    let profile = browser
        .profile_dir()
        .expect("the browser has a profile directory")
        .to_owned();
    crash(&browser).await;
    drop(browser);
    wait_until_removed(&profile).await;
}

#[cfg(target_os = "linux")]
fn is_running(pid: u32) -> bool {
    // A zombie has exited; it only waits for its parent to reap it.
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .map(|stat| {
            let state = stat.rsplit(')').next().unwrap_or("").trim_start();
            !state.starts_with('Z')
        })
        .unwrap_or(false)
}

#[tokio::test]
async fn probe_messages_survive_a_flood_of_other_browser_events() {
    let Some(browser) = launch().await else {
        return;
    };
    // A recorder listens to console output on the same connection; a page
    // that logs a lot must not crowd out the probe's messages.
    within(browser.bidi().command(
        "session.subscribe",
        json!({"events": ["log.entryAdded"], "contexts": [browser.context()]}),
    ))
    .await
    .unwrap();
    within(browser.add_preload_script(
        "(send) => send({type: 'log', level: 'info', text: 'before the flood'})",
    ))
    .await
    .unwrap();
    let url = serve("<script>for (let i = 0; i < 20000; i++) console.log(i)</script>").await;
    within(browser.navigate(&url)).await.unwrap();
    // BiDi keeps order on a connection: this reply comes after every
    // console event the page's script raised.
    within(browser.bidi().command(
        "script.evaluate",
        json!({"expression": "1", "target": {"context": browser.context()}, "awaitPromise": false}),
    ))
    .await
    .unwrap();
    let message = within(browser.next_probe_message()).await.unwrap();
    assert_eq!(
        message,
        ProbeMessage::Log {
            level: LogLevel::Info,
            text: "before the flood".into()
        }
    );
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn firefox_asks_for_no_icon_of_a_page() {
    let Some(browser) = launch().await else {
        return;
    };
    if browser.kind() != BrowserKind::Firefox {
        return within(browser.close()).await.unwrap();
    }
    let mut events = browser.bidi().events();
    within(browser.bidi().command(
        "session.subscribe",
        json!({"events": ["network.beforeRequestSent"], "contexts": [browser.context()]}),
    ))
    .await
    .unwrap();
    // Its event for what the SVG uses has all that an icon's would have.
    let url =
        serve(r##"<link rel=icon href=/icon.svg><svg><use href="/shapes.svg#a"/></svg>"##).await;
    within(browser.navigate(&url)).await.unwrap();
    // Firefox would ask a moment after the page has loaded.
    let later = "new Promise((done) => setTimeout(done, 1000))";
    within(browser.bidi().command(
        "script.evaluate",
        json!({"expression": later, "target": {"context": browser.context()}, "awaitPromise": true}),
    ))
    .await
    .unwrap();
    let mut asked = std::collections::BTreeSet::new();
    while let Ok(event) = events.try_recv() {
        if event.method == "network.beforeRequestSent" {
            let sent = event.params["request"]["url"].as_str().unwrap();
            asked.insert(sent.replace(&url, "/"));
        }
    }
    assert_eq!(asked.into_iter().collect::<Vec<_>>(), ["/", "/shapes.svg"]);
    within(browser.close()).await.unwrap();
}

/// A `mailto:` link would open the mail program of whoever runs the tests.
/// Here that program is a script, which leaves a file when it is started.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn firefox_starts_no_mail_program() {
    use std::os::unix::fs::PermissionsExt;

    let Some(mut options) = options() else {
        return;
    };
    if options.browser != BrowserKind::Firefox {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let at = |name: &str| home.path().join(name).display().to_string();
    let script = |name: &str, body: String| {
        std::fs::write(at(name), format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(at(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    script("mail", format!("echo \"$1\" > '{}'", at("started")));
    std::fs::create_dir(at("applications")).unwrap();
    std::fs::write(
        at("applications/mail.desktop"),
        format!(
            "[Desktop Entry]\nType=Application\nName=Mail\nExec={} %u\n\
             MimeType=x-scheme-handler/mailto;\n",
            at("mail")
        ),
    )
    .unwrap();
    std::fs::write(
        at("mimeapps.list"),
        "[Default Applications]\nx-scheme-handler/mailto=mail.desktop\n",
    )
    .unwrap();
    let firefox = options.binary.take().unwrap();
    script(
        "firefox",
        format!(
            "export XDG_CONFIG_HOME='{0}' XDG_DATA_HOME='{0}'\nexec '{1}' \"$@\"",
            home.path().display(),
            firefox.display()
        ),
    );
    options.binary = Some(at("firefox").into());

    let browser = Browser::launch(&options).await.unwrap();
    let url = serve(
        "<title>Contact</title><a href='mailto:shop@a.test' \
         style='position:fixed;left:0;top:0;width:200px;height:200px'>Mail</a>",
    )
    .await;
    within(browser.navigate(&url)).await.unwrap();
    within(browser.perform_input(click_at(50.0, 50.0)))
        .await
        .unwrap();
    let title = within(browser.bidi().command(
        "script.evaluate",
        json!({
            "expression": "document.title",
            "target": {"context": browser.context()},
            "awaitPromise": false,
        }),
    ))
    .await
    .unwrap();
    assert_eq!(title["result"]["value"], "Contact");
    // Firefox starts the program before it exits.
    within(browser.close()).await.unwrap();
    let started = std::fs::read_to_string(at("started")).ok();
    assert_eq!(started, None, "the mail program was started");
}

#[tokio::test]
async fn a_removed_preload_script_no_longer_runs_on_new_pages() {
    let Some(browser) = launch().await else {
        return;
    };
    let old = within(
        browser.add_preload_script("(send) => send({type: 'log', level: 'info', text: 'old'})"),
    )
    .await
    .unwrap();
    within(browser.remove_preload_script(&old)).await.unwrap();
    within(browser.add_preload_script("(send) => send({type: 'log', level: 'info', text: 'new'})"))
        .await
        .unwrap();
    within(browser.navigate(&serve("<p>x</p>").await))
        .await
        .unwrap();
    assert_eq!(
        within(browser.next_probe_message()).await.unwrap(),
        log("new")
    );
    // Removing it twice is a tool error.
    let err = within(browser.remove_preload_script(&old))
        .await
        .unwrap_err();
    assert!(matches!(err, ToolError::Internal(_)), "{err:?}");
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn a_document_without_a_probe_says_so() {
    let Some(browser) = launch().await else {
        return;
    };
    within(browser.navigate(&serve("<p>x</p>").await))
        .await
        .unwrap();
    let err = within(browser.probe_call(json!({"type": "clock.now"})))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("no probe"), "{err}");
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn probe_call_in_every_document_goes_top_first_then_frames_in_document_order() {
    let Some(browser) = launch().await else {
        return;
    };
    // Every document's probe answers with its own name.
    within(browser.add_preload_script(
        "() => { globalThis.__spulProbe = { call: (c) => ({ doc: document.title || location.hash, c }) } }",
    ))
    .await
    .unwrap();
    let cross = serve("<title>cross</title>")
        .await
        .replace("127.0.0.1", "localhost");
    // The cross-origin frame comes first in the page; the script adds a
    // frame before both, created last but first in document order.
    let page = format!(
        "<title>top</title>\
         <iframe src='{cross}'></iframe>\
         <iframe srcdoc=\"<title>a</title><iframe srcdoc='<title>a1</title>'></iframe>\"></iframe>\
         <script>addEventListener('load', () => {{\
           const f = document.createElement('iframe');\
           f.srcdoc = '<title>dyn</title>';\
           document.body.insertBefore(f, document.body.firstChild);\
         }});</script>"
    );
    let url = serve(Box::leak(page.into_boxed_str())).await;
    within(browser.navigate(&url)).await.unwrap();
    // The frames load after DOMContentLoaded: wait until all five answer.
    let command = json!({"type": "clock.now"});
    let mut docs = Vec::new();
    for _ in 0..100 {
        let replies = within(browser.probe_call_documents(command.clone()))
            .await
            .unwrap();
        docs = replies
            .iter()
            .map(|r| r.as_ref().map_or(json!(null), |v| v["doc"].clone()))
            .collect();
        if docs.len() == 5 && docs.iter().all(|d| !d.is_null() && d != "") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        docs,
        [
            json!("top"),
            json!("dyn"),
            json!("cross"),
            json!("a"),
            json!("a1")
        ]
    );
    // The frames alone, in the same order, without the top document.
    let frames: Vec<serde_json::Value> = within(browser.probe_call_frames(command.clone()))
        .await
        .unwrap()
        .into_iter()
        .map(|r| r.unwrap()["doc"].clone())
        .collect();
    assert_eq!(frames, docs[1..]);
    within(browser.close()).await.unwrap();
}
