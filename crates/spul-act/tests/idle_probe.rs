//! The idle probe (`probe/web/generated/idle.js`) in a real browser (Chrome,
//! or Firefox with `SPUL_BROWSER=firefox`), driven only through Spul's own
//! WebDriver BiDi driver, settling the way the action pipeline does.
//!
//! These need that browser (see `LaunchOptions::try_from_env`). Without it
//! a test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as it
//! is in CI.

use std::time::Duration;

use serde_json::{json, Value};
use spul_act::{settle, SettleFrom};
use spul_browser::{
    browser::{Browser, LaunchOptions},
    BrowserSession,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::timeout,
};

const IDLE_PROBE: &str = include_str!("../../../probe/web/generated/idle.js");

/// The ceiling an action settles within.
const CEILING: Duration = Duration::from_secs(30);

async fn launch() -> Option<Browser> {
    let options = match LaunchOptions::try_from_env() {
        Ok(options) => options,
        Err(missing) => {
            assert!(
                std::env::var_os("SPUL_REQUIRE_BROWSER").is_none(),
                "SPUL_REQUIRE_BROWSER is set but {missing}"
            );
            eprintln!("skipped: {missing}");
            return None;
        }
    };
    let browser = within(Browser::launch(&options)).await.unwrap();
    // The idle probe in every document, frames included, the way the
    // daemon's preload installs it. `story` replies what the page's probe
    // has said, and what the page has heard from its frames, which it can
    // only listen for before the probe does.
    within(browser.add_preload_script(&format!(
        "(sent) => {{\n\
         const story = [];\n\
         const tell = (what, m) =>\n\
           story.push(`${{Math.round(performance.now())}}ms ${{what}} ${{JSON.stringify(m)}}`);\n\
         const send = (m) => {{ tell('said', m); sent(m); }};\n\
         if (window === top) addEventListener('message', (e) => tell('heard', e.data), true);\n\
         {IDLE_PROBE}\n\
         globalThis.__spulProbe ??= {{\n\
           handlers: {{ story: () => story.join('\\n') }},\n\
           call(command) {{ return this.handlers[command.type](command); }},\n\
         }};\n\
         __spulIdle.startIdle(window, send, () => 1);\n}}"
    )))
    .await
    .unwrap();
    Some(browser)
}

async fn within<T>(f: impl std::future::Future<Output = T>) -> T {
    timeout(Duration::from_secs(60), f)
        .await
        .expect("timed out")
}

/// Serves `html` for every request and returns the server's URL.
async fn serve(html: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = tcp.read(&mut buf).await;
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{html}",
                    html.len()
                );
                let _ = tcp.write_all(reply.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}/")
}

/// Opens the page and waits for its probe's first idle.
async fn open(browser: &Browser, html: &'static str) {
    let url = serve(html).await;
    within(browser.navigate(&url)).await.unwrap();
    within(settle(browser, SettleFrom::Load, CEILING))
        .await
        .unwrap();
}

fn click(x: i64, y: i64) -> Value {
    json!([{
        "type": "pointer", "id": "spul-mouse",
        "parameters": {"pointerType": "mouse"},
        "actions": [
            {"type": "pointerMove", "x": x, "y": y},
            {"type": "pointerDown", "button": 0},
            {"type": "pointerUp", "button": 0}
        ]
    }])
}

#[tokio::test]
async fn a_click_inside_a_frame_is_marked_and_settles() {
    let Some(browser) = launch().await else {
        return;
    };
    open(
        &browser,
        "<iframe style='position:fixed;left:0;top:0;width:400px;height:300px;border:0' \
         srcdoc=\"<button style='width:200px;height:100px'>Go</button>\"></iframe>",
    )
    .await;
    within(browser.perform_input(click(50, 50))).await.unwrap();
    within(settle(&browser, SettleFrom::Input { inputs: 1 }, CEILING))
        .await
        .unwrap();
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn a_click_inside_a_cross_origin_frame_is_marked_and_settles() {
    let Some(browser) = launch().await else {
        return;
    };
    // The page is on 127.0.0.1 and the frame on localhost: another origin,
    // and in Chrome another process.
    let frame = serve("<button style='width:200px;height:100px'>Go</button>")
        .await
        .replace("127.0.0.1", "localhost");
    let page: &'static str = Box::leak(
        format!(
            "<iframe style='position:fixed;left:0;top:0;width:400px;height:300px;border:0' \
             src='{frame}'></iframe>"
        )
        .into_boxed_str(),
    );
    open(&browser, page).await;
    within(browser.perform_input(click(50, 50))).await.unwrap();
    within(settle(&browser, SettleFrom::Input { inputs: 1 }, CEILING))
        .await
        .unwrap();
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn the_mark_command_lets_a_hover_settle() {
    let Some(browser) = launch().await else {
        return;
    };
    open(&browser, "<button>Hover me</button>").await;
    within(browser.perform_input(json!([{
        "type": "pointer", "id": "spul-mouse",
        "parameters": {"pointerType": "mouse"},
        "actions": [{"type": "pointerMove", "x": 10, "y": 10}]
    }])))
    .await
    .unwrap();
    let reply = within(browser.probe_call(json!({"type": "mark"})))
        .await
        .unwrap();
    assert_eq!(reply, Value::Null);
    within(settle(&browser, SettleFrom::Input { inputs: 1 }, CEILING))
        .await
        .unwrap();
    within(browser.close()).await.unwrap();
}

/// A frame whose button finishes its work 300ms after the click, then tells
/// the page, which records it where the probe can read it back. It tells of
/// the click too, for the page's story.
const LATE_FRAME: &str = "<button style='width:200px;height:100px' \
     onclick='parent.postMessage(\"clicked\", \"*\"); \
              setTimeout(() => parent.postMessage(\"done\", \"*\"), 300)'>Go</button>";

/// The page around a frame: `done` replies whether the frame has finished.
fn page_with_frame(frame_attr: &str) -> &'static str {
    Box::leak(
        format!(
            "<script>\
               __spulProbe.handlers.done = () => document.body.dataset.done === 'yes';\
               addEventListener('message', (e) => {{\
                 if (e.data === 'done') document.body.dataset.done = 'yes';\
               }});\
             </script>\
             <iframe style='position:fixed;left:0;top:0;width:400px;height:300px;border:0' \
             {frame_attr}></iframe>"
        )
        .into_boxed_str(),
    )
}

/// Checks that the frame has finished. If not, the page's story tells
/// whether the click was lost or the page went idle too soon.
async fn assert_done(browser: &Browser) {
    let done = within(browser.probe_call(json!({"type": "done"})))
        .await
        .unwrap();
    if done != json!(true) {
        let story = within(browser.probe_call(json!({"type": "story"})))
            .await
            .unwrap();
        panic!(
            "settled before the frame's timer ran:\n{}",
            story.as_str().unwrap_or_default()
        );
    }
}

#[tokio::test]
async fn work_a_click_starts_inside_a_frame_is_waited_for() {
    let Some(browser) = launch().await else {
        return;
    };
    let srcdoc = LATE_FRAME.replace('"', "&quot;");
    open(&browser, page_with_frame(&format!("srcdoc=\"{srcdoc}\""))).await;
    within(browser.perform_input(click(50, 50))).await.unwrap();
    within(settle(&browser, SettleFrom::Input { inputs: 1 }, CEILING))
        .await
        .unwrap();
    assert_done(&browser).await;
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn work_a_click_starts_inside_a_cross_origin_frame_is_waited_for() {
    let Some(browser) = launch().await else {
        return;
    };
    // The page is on 127.0.0.1 and the frame on localhost: another origin,
    // and in Chrome another process.
    let frame = serve(LATE_FRAME).await.replace("127.0.0.1", "localhost");
    open(&browser, page_with_frame(&format!("src='{frame}'"))).await;
    within(browser.perform_input(click(50, 50))).await.unwrap();
    within(settle(&browser, SettleFrom::Input { inputs: 1 }, CEILING))
        .await
        .unwrap();
    assert_done(&browser).await;
    within(browser.close()).await.unwrap();
}

/// Opens a page around this frame and waits for its load to settle.
async fn opens_and_settles(frame_attr: &str) {
    let Some(browser) = launch().await else {
        return;
    };
    let page = page_with_frame(frame_attr);
    open(&browser, page).await;
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn a_hidden_cross_origin_frame_does_not_keep_the_page_busy() {
    // Chrome runs no animation frames in a hidden cross-origin frame.
    let frame = serve("<p>Analytics</p>")
        .await
        .replace("127.0.0.1", "localhost");
    opens_and_settles(&format!("src='{frame}' hidden")).await;
}

#[tokio::test]
async fn a_frame_that_may_not_run_scripts_does_not_keep_the_page_busy() {
    // The probe starts in the frame, but the frame's own events never run.
    opens_and_settles("sandbox srcdoc='<p>Ad</p>'").await;
}

/// A 1x1 PNG.
const PIXEL: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0xf0,
    0x1f, 0x00, 0x05, 0x00, 0x01, 0xff, 0x89, 0x99, 0x3d, 0x1d, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45,
    0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

/// Serves `html`, and a PNG a second late for any path with `slow.png`.
async fn serve_slow_image(html: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = tcp.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                let (kind, body) = if head.lines().next().unwrap_or("").contains("slow.png") {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    ("image/png", PIXEL)
                } else {
                    ("text/html", html.as_bytes())
                };
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let _ = tcp.write_all(reply.as_bytes()).await;
                let _ = tcp.write_all(body).await;
            });
        }
    });
    format!("http://{addr}/")
}

/// An image a click adds is waited for: the page settles once it has
/// loaded, so a tree taken then has it laid out.
#[tokio::test]
async fn an_image_a_click_adds_is_waited_for() {
    let Some(browser) = launch().await else {
        return;
    };
    let url = serve_slow_image(
        "<script>\
           __spulProbe.handlers.done = () => {\
             const img = document.images[0];\
             return !!img && img.complete && img.naturalWidth === 1;\
           };\
         </script>\
         <button style='position:fixed;left:0;top:0;width:200px;height:100px' \
           onclick=\"const i = new Image(); i.src = '/slow.png'; document.body.append(i)\">Show</button>",
    )
    .await;
    within(browser.navigate(&url)).await.unwrap();
    within(settle(&browser, SettleFrom::Load, CEILING))
        .await
        .unwrap();
    within(browser.perform_input(click(50, 50))).await.unwrap();
    within(settle(&browser, SettleFrom::Input { inputs: 1 }, CEILING))
        .await
        .unwrap();
    let done = within(browser.probe_call(json!({"type": "done"})))
        .await
        .unwrap();
    assert_eq!(done, json!(true), "settled before the image loaded");
    within(browser.close()).await.unwrap();
}

/// A lazy image that is in view loads, whether it is there from the start, a
/// click adds it or a click scrolls to it: the page settles once it has. One
/// far out of view is not asked for, and holds nothing up.
#[tokio::test]
async fn a_lazy_image_is_waited_for_once_it_is_in_view() {
    let Some(browser) = launch().await else {
        return;
    };
    let url = serve_slow_image(
        "<!doctype html>\
         <script>\
           __spulProbe.handlers.done = () => [...document.images].map((i) => i.naturalWidth === 1);\
           const clicks = [\
             () => {\
               const i = new Image(9, 9);\
               i.loading = 'lazy';\
               i.src = '/slow.png?added';\
               document.querySelector('p').append(i);\
             },\
             () => document.querySelector('#far').scrollIntoView(),\
           ];\
         </script>\
         <button style='position:fixed;left:0;top:0;width:200px;height:100px' \
           onclick='clicks.shift()()'>Next</button>\
         <p style='margin-top:150px'>\
           <img loading=lazy width=9 height=9 src='/slow.png?first'></p>\
         <div style='height:50000px'></div>\
         <img id=far loading=lazy width=9 height=9 src='/slow.png?far'>",
    )
    .await;
    within(browser.navigate(&url)).await.unwrap();
    within(settle(&browser, SettleFrom::Load, CEILING))
        .await
        .unwrap();
    let done = async || {
        within(browser.probe_call(json!({"type": "done"})))
            .await
            .unwrap()
    };
    assert_eq!(done().await, json!([true, false]), "from the start");
    for (loaded, how) in [
        (json!([true, true, false]), "added"),
        (json!([true, true, true]), "scrolled to"),
    ] {
        within(browser.perform_input(click(50, 50))).await.unwrap();
        within(settle(&browser, SettleFrom::Input { inputs: 1 }, CEILING))
            .await
            .unwrap();
        assert_eq!(done().await, loaded, "{how}");
    }
    within(browser.close()).await.unwrap();
}

/// The next slide of a carousel touches the edge of what is in view, and one
/// may be clipped away whole. Chrome loads neither, though its observers call
/// both in view: they hold nothing up until they show.
#[tokio::test]
async fn a_lazy_image_that_only_touches_the_view_is_not_waited_for() {
    let Some(browser) = launch().await else {
        return;
    };
    let url = serve_slow_image(
        "<!doctype html>\
         <script>\
           __spulProbe.handlers.done = () => document.images[1].naturalWidth === 1;\
         </script>\
         <style>img { flex: 0 0 100%; height: 100px }</style>\
         <button style='position:fixed;left:0;top:0;width:200px;height:100px' \
           onclick=\"document.querySelector('#slides').style.marginLeft = '-100px'\">Next</button>\
         <div style='overflow:clip;width:400px;margin-top:150px'>\
           <div id=slides style='display:flex;width:400px'>\
             <img loading=lazy src='/slow.png?1'><img loading=lazy src='/slow.png?2'></div></div>\
         <img loading=lazy src='/slow.png?3' style='width:9px;height:9px;clip-path:inset(100%)'>",
    )
    .await;
    within(browser.navigate(&url)).await.unwrap();
    within(settle(&browser, SettleFrom::Load, CEILING))
        .await
        .unwrap();
    within(browser.perform_input(click(50, 50))).await.unwrap();
    within(settle(&browser, SettleFrom::Input { inputs: 1 }, CEILING))
        .await
        .unwrap();
    let done = within(browser.probe_call(json!({"type": "done"})))
        .await
        .unwrap();
    assert_eq!(
        done,
        json!(true),
        "settled before the slide that shows loaded"
    );
    within(browser.close()).await.unwrap();
}

/// A page can put its work off to tasks it posts itself on a MessageChannel,
/// as React's scheduler does: one to render, one to run the effects, one that
/// fetches. None is a timer, and the page settles only after the last.
#[tokio::test]
async fn tasks_a_page_posts_itself_are_waited_for() {
    let Some(browser) = launch().await else {
        return;
    };
    open(
        &browser,
        "<script>\
           let left = 200;\
           const { port1, port2 } = new MessageChannel();\
           port1.onmessage = () => {\
             const until = performance.now() + 2;\
             while (performance.now() < until);\
             if (--left > 0) port2.postMessage(null);\
           };\
           port2.postMessage(null);\
           __spulProbe.handlers.left = () => left;\
         </script>",
    )
    .await;
    let left = within(browser.probe_call(json!({"type": "left"})))
        .await
        .unwrap();
    assert_eq!(left, json!(0), "settled with tasks still to run");
    within(browser.close()).await.unwrap();
}

/// Tasks that never end, each on a channel of its own, and a port in a worker
/// hold no page: it settles as if they were not there, well before the ceiling.
#[tokio::test]
async fn tasks_without_end_do_not_keep_the_page_busy() {
    let Some(browser) = launch().await else {
        return;
    };
    open(
        &browser,
        "<script>\
           for (let i = 0; i < 20000; i++) new MessageChannel();\
           const worker = new Worker(URL.createObjectURL(new Blob(['onmessage = () => {}'])));\
           const { port1, port2 } = new MessageChannel();\
           worker.postMessage(port1, [port1]);\
           port2.postMessage('hello');\
           const again = () => {\
             const channel = new MessageChannel();\
             channel.port1.onmessage = again;\
             channel.port2.postMessage(null);\
           };\
           again();\
         </script>",
    )
    .await;
    within(browser.close()).await.unwrap();
}

/// Taps the button ten times, and settles each time. The page counts what it
/// has set off in `asked` and what has come in `came`.
async fn all_has_come_after_each_tap(html: &'static str) {
    let Some(browser) = launch().await else {
        return;
    };
    open(&browser, html).await;
    for tap in 1..=10 {
        within(browser.perform_input(click(50, 50))).await.unwrap();
        within(settle(&browser, SettleFrom::Input { inputs: 1 }, CEILING))
            .await
            .unwrap();
        let counts = within(browser.probe_call(json!({"type": "counts"})))
            .await
            .unwrap();
        assert_eq!(counts, json!([tap, tap]), "after tap {tap}");
    }
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn what_a_new_link_in_view_prefetches_is_waited_for() {
    // As Next.js and Nuxt prefetch the page behind each link in view.
    all_has_come_after_each_tap(
        "<!doctype html><button id=go style='position:fixed;left:0;top:0;\
           width:200px;height:100px'>Go</button>\
         <script>\
           let asked = 0, came = 0;\
           __spulProbe.handlers.counts = () => [asked, came];\
           const seen = new IntersectionObserver((entries) => {\
             for (const { isIntersecting, target } of entries) {\
               if (!isIntersecting) continue;\
               seen.unobserve(target);\
               asked++;\
               fetch(target.href).then((r) => r.text()).then(() => came++);\
             }\
           });\
           go.onclick = () => {\
             const link = document.createElement('a');\
             link.href = '/next';\
             link.textContent = 'Next';\
             document.body.replaceChildren(go, link);\
             seen.observe(link);\
           };\
         </script>",
    )
    .await;
}

#[tokio::test]
async fn what_comes_into_view_is_waited_for() {
    // A list that loads more once its end is in view, as it is each time
    // that the tap takes away what was above it.
    all_has_come_after_each_tap(
        "<!doctype html><button id=go style='position:fixed;left:0;top:0;\
           width:200px;height:100px'>Go</button>\
         <div id=above></div><p id=end>End</p>\
         <script>\
           let asked = 0, came = 0;\
           __spulProbe.handlers.counts = () => [asked, came];\
           const push = () => (above.style.height = '3000px');\
           push();\
           new IntersectionObserver(([entry]) => {\
             if (!entry.isIntersecting) return;\
             asked++;\
             fetch('/more').then((r) => r.text()).then(() => { came++; push(); });\
           }).observe(end);\
           go.onclick = () => (above.style.height = '0');\
         </script>",
    )
    .await;
}
