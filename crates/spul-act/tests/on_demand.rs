//! Code a page loads on demand, in a real browser (Chrome, or Firefox with
//! `SPUL_BROWSER=firefox`): the page has settled once that code has run or
//! failed, however slow the server, and following it changes nothing the
//! app does.
//!
//! These need that browser (see `LaunchOptions::try_from_env`). Without it
//! a test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as it
//! is in CI.

use std::{
    collections::HashSet,
    net::Ipv4Addr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use serde_json::{json, Value};
use spul_act::{settle, SettleFrom};
use spul_browser::{
    bidi::BidiClient,
    browser::{Browser, BrowserKind, LaunchOptions, Tab},
    BrowserSession,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::watch,
    time::timeout,
};

const IDLE_PROBE: &str = include_str!("../../../probe/web/generated/idle.js");

/// The ceiling an action settles within.
const CEILING: Duration = Duration::from_secs(30);

async fn within<T>(f: impl std::future::Future<Output = T>) -> T {
    timeout(Duration::from_secs(60), f)
        .await
        .expect("timed out")
}

/// A server that says what it was asked for.
struct Site {
    url: String,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Site {
    /// Serves these files, each `(path, body)`, after the delay a path's
    /// query names (`/chunk.js?300`), or a while after another path has been
    /// answered (`/chunk.js?after=/gone.js`), and 404 for the rest and for
    /// the first request of a path that starts with `/flaky`. `headers` go
    /// with the page at `/`.
    async fn serve(headers: &'static str, files: &'static [(&'static str, &'static str)]) -> Site {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        let answered = Arc::new(watch::Sender::new(HashSet::new()));
        tokio::spawn(async move {
            while let Ok((mut tcp, _)) = listener.accept().await {
                let log = log.clone();
                let answered = answered.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = tcp.read(&mut buf).await.unwrap_or(0);
                    let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                    let target = request.split(' ').nth(1).unwrap_or("/");
                    let (path, delay) = target.split_once('?').unwrap_or((target, "0"));
                    let first = {
                        let mut log = log.lock().unwrap();
                        log.push(path.to_owned());
                        log.iter().filter(|p| *p == path).count() == 1
                    };
                    let delay = if let Some(other) = delay.strip_prefix("after=") {
                        let mut answered = answered.subscribe();
                        let _ = answered.wait_for(|all| all.contains(other)).await;
                        100
                    } else {
                        delay.parse().unwrap_or(0)
                    };
                    tokio::time::sleep(Duration::from_millis(delay)).await;
                    let body = files.iter().find(|(at, _)| *at == path).map(|(_, b)| *b);
                    let body = body.filter(|_| !(first && path.starts_with("/flaky")));
                    let body = body.or((path == "/log.js").then_some("window.log = [];"));
                    let status = if body.is_some() {
                        "200 OK"
                    } else {
                        "404 Not Found"
                    };
                    let body = body.unwrap_or_default();
                    let (kind, more) = match path.rsplit_once('.') {
                        Some((_, "js")) => ("text/javascript", ""),
                        Some((_, "css")) => ("text/css", ""),
                        _ => ("text/html", headers),
                    };
                    let reply = format!(
                        "HTTP/1.1 {status}\r\ncontent-type: {kind}\r\n{more}content-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = tcp.write_all(reply.as_bytes()).await;
                    answered.send_modify(|all| {
                        all.insert(path.to_owned());
                    });
                });
            }
        });
        Site {
            url: format!("http://{addr}/"),
            asked,
        }
    }

    /// How many times this path was asked for.
    fn asked(&self, path: &str) -> usize {
        let asked = self.asked.lock().unwrap();
        asked.iter().filter(|p| *p == path).count()
    }
}

/// A browser's tab with the idle probe in every document, as the daemon's
/// preload installs it.
async fn launch() -> Option<Tab> {
    launch_through(None).await
}

/// The same, through this proxy.
async fn launch_through(proxy: Option<Value>) -> Option<Tab> {
    let mut options = match LaunchOptions::try_from_env() {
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
    options.proxy = proxy;
    let browser = Arc::new(within(Browser::launch(&options)).await.unwrap());
    let browser = within(browser.isolated()).await.unwrap();
    let probe =
        format!("(send) => {{\n{IDLE_PROBE}\n__spulIdle.startIdle(window, send, () => 1);\n}}");
    within(browser.add_preload_script(&probe)).await.unwrap();
    Some(browser)
}

async fn open(browser: &Tab, site: &Site) {
    within(browser.navigate(&site.url)).await.unwrap();
    within(settle(browser, SettleFrom::Load, CEILING))
        .await
        .unwrap();
}

/// Presses the button, which fills the top left corner, and settles.
async fn press(browser: &Tab) {
    let press = json!([{
        "type": "pointer", "id": "spul-mouse",
        "parameters": {"pointerType": "mouse"},
        "actions": [
            {"type": "pointerMove", "x": 20, "y": 20},
            {"type": "pointerDown", "button": 0},
            {"type": "pointerUp", "button": 0}
        ]
    }]);
    within(browser.perform_input(press)).await.unwrap();
    within(settle(browser, SettleFrom::Input { inputs: 1 }, CEILING))
        .await
        .unwrap();
}

/// Waits until the page has logged this many things. What a worker does is
/// not the page's to wait for, and a busy machine starts one slowly.
async fn logged(browser: &Tab, site: &Site, count: usize) {
    let until = Instant::now() + Duration::from_secs(30);
    while read(browser, &format!("log.length >= {count}")).await != "true" {
        if Instant::now() > until {
            let log = read(browser, "log").await;
            let asked = site.asked.lock().unwrap();
            panic!("logged only {log:?} of {count}, and asked for {asked:?}");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// What a JavaScript expression gives in the page, as text, now.
async fn read(browser: &Tab, expression: &str) -> String {
    let result = within(browser.bidi().command(
        "script.evaluate",
        json!({
            "expression": format!("String({expression})"),
            "target": {"context": browser.context()},
            "awaitPromise": false,
        }),
    ))
    .await
    .unwrap();
    match &result["result"]["value"] {
        Value::String(text) => text.clone(),
        _ => panic!("{expression}: {result}"),
    }
}

/// A SOCKS 5 proxy that takes this long to connect, as a server far away
/// does, and finds every host under `.test` on this machine. Gives its port.
async fn far_away(delay: Duration) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let connect = move |mut client: TcpStream| async move {
        let mut buf = [0u8; 256];
        // How to sign in: not at all.
        client.read_exact(&mut buf[..2]).await?;
        let ways = usize::from(buf[1]);
        client.read_exact(&mut buf[..ways]).await?;
        client.write_all(&[5, 0]).await?;
        // Where to: both browsers give a host as text.
        client.read_exact(&mut buf[..5]).await?;
        let host = usize::from(buf[4]);
        client.read_exact(&mut buf[..host + 2]).await?;
        let port = u16::from_be_bytes([buf[host], buf[host + 1]]);
        // The browser's own errands go nowhere.
        if !buf[..host].ends_with(b".test") {
            return Ok(());
        }
        tokio::time::sleep(delay).await;
        let mut server = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
        client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        tokio::io::copy_bidirectional(&mut client, &mut server).await?;
        std::io::Result::Ok(())
    };
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            tokio::spawn(connect(client));
        }
    });
    port
}

/// Opens a page with a button, presses it, and gives what `log`, an array
/// of the page's, holds once it has settled.
async fn pressed(
    headers: &'static str,
    files: &'static [(&'static str, &'static str)],
) -> Option<(Tab, Site, String)> {
    let browser = launch().await?;
    let site = Site::serve(headers, files).await;
    open(&browser, &site).await;
    press(&browser).await;
    let log = read(&browser, "log").await;
    Some((browser, site, log))
}

async fn close(tab: Tab) {
    let browser = tab.browser().clone();
    within(tab.close()).await.unwrap();
    let browser = Arc::into_inner(browser).unwrap();
    within(browser.close()).await.unwrap();
}

/// The start of every page: a button at the top left, and a script.
macro_rules! page {
    ($rest:expr) => {
        concat!(
            "<!doctype html><title>App</title>\
             <button id=go style='position:fixed;left:0;top:0;width:200px;height:100px'>Go</button>\
             <script src=/log.js></script>",
            $rest
        )
    };
}

#[tokio::test]
async fn an_import_is_waited_for_with_all_it_needs() {
    // The module's own import comes later than it does, and so does what it
    // awaits before it is done.
    let Some((browser, site, log)) = pressed(
        "",
        &[
            ("/", page!("<script type=module src=/app.js></script>")),
            (
                "/app.js",
                "go.onclick = async () => {\
                   const page = await import('/page.js?150');\
                   log.push(page.title);\
                 };",
            ),
            (
                "/page.js",
                "import { name } from '/shared.js?300';\
                 log.push('page');\
                 await new Promise((done) => setInterval(done, 200));\
                 export const title = name;",
            ),
            (
                "/shared.js",
                "log.push('shared'); export const name = 'Orders';",
            ),
        ],
    )
    .await
    else {
        return;
    };
    assert_eq!(log, "shared,page,Orders");
    assert_eq!((site.asked("/page.js"), site.asked("/shared.js")), (1, 1));
    close(browser).await;
}

#[tokio::test]
async fn imports_run_in_the_order_they_would_have() {
    // The second to arrive has to wait for the first: a page that asked for
    // it itself would run it out of turn.
    let Some((browser, site, log)) = pressed(
        "",
        &[
            (
                "/",
                page!(
                    "<script type=module>\
                         import '/first.js?200'; import '/second.js'; log.length = 0;\
                         go.onclick = () => import('/page.js');\
                         addEventListener('load', () => log.push(window.order));\
                       </script>"
                ),
            ),
            ("/first.js", "window.order = 'first';"),
            ("/second.js", "window.order += ' second';"),
            (
                "/page.js",
                "import '/slow.js?200'; import '/quick.js'; log.push('page');",
            ),
            ("/slow.js", "log.push('slow');"),
            ("/quick.js", "log.push('quick');"),
        ],
    )
    .await
    else {
        return;
    };
    assert_eq!(log, "first second,slow,quick,page");
    assert_eq!(site.asked("/quick.js"), 1);
    close(browser).await;
}

#[tokio::test]
async fn nothing_that_failed_is_asked_for_again() {
    // Each would run if it were: the server has it the second time. One of
    // the page's own load, and one that a slower import comes before.
    let Some((browser, site, log)) = pressed(
        "",
        &[
            (
                "/",
                page!(
                    "<script type=module>\
                         import('/early.js').catch(() => log.push('failed'));\
                         go.onclick = () => {\
                           import('/slow.js?after=/flaky2.js').then(() => log.push('shown'));\
                           import('/late.js').catch(() => log.push('failed'));\
                         };\
                       </script><img src='/none.png?400' alt=''>"
                ),
            ),
            ("/early.js", "import '/flaky1.js'; log.push('early');"),
            ("/late.js", "import '/flaky2.js'; log.push('late');"),
            ("/slow.js", "log.push('slow');"),
            ("/flaky1.js", "log.push('flaky');"),
            ("/flaky2.js", "log.push('flaky');"),
        ],
    )
    .await
    else {
        return;
    };
    // On a busy machine the page can hear of the failure last.
    let mut log: Vec<_> = log.split(',').collect();
    log.sort_unstable();
    assert_eq!(log, ["failed", "failed", "shown", "slow"]);
    assert_eq!((site.asked("/flaky1.js"), site.asked("/flaky2.js")), (1, 1));
    close(browser).await;
}

#[tokio::test]
async fn one_failure_does_not_end_the_wait_for_the_rest() {
    let Some((browser, _, log)) = pressed(
        "",
        &[
            (
                "/",
                page!(
                    "<script type=module>go.onclick = () => {\
                         import('/gone.js').catch(() => log.push('gone'));\
                         import('/broken.js?after=/gone.js').catch(() => log.push('broken'));\
                         import('/page.js?after=/broken.js').then(() => log.push('shown'));\
                       }</script>"
                ),
            ),
            ("/broken.js", "throw new Error('broken');"),
            ("/page.js", "log.push('page');"),
        ],
    )
    .await
    else {
        return;
    };
    let mut log: Vec<_> = log.split(',').collect();
    log.sort_unstable();
    assert_eq!(log, ["broken", "gone", "page", "shown"]);
    close(browser).await;
}

#[tokio::test]
async fn a_page_given_for_a_chunk_is_asked_for_once() {
    // What a host that answers unknown addresses with the app does once a
    // new version has replaced the chunk.
    let Some((browser, site, log)) = pressed(
        "",
        &[
            (
                "/",
                page!(
                    "<script type=module>\
                         go.onclick = () => import('/old').catch(() => log.push('failed'));\
                       </script>"
                ),
            ),
            ("/old", "<!doctype html><title>App</title>"),
        ],
    )
    .await
    else {
        return;
    };
    assert_eq!(log, "failed");
    for _ in 0..5 {
        let before = site.asked("/old");
        press(&browser).await;
        assert_eq!(site.asked("/old"), before + 1);
    }
    close(browser).await;
}

#[tokio::test]
async fn what_a_module_that_cannot_run_needs_does_not_run() {
    let Some((browser, _, log)) = pressed(
        "",
        &[
            (
                "/",
                page!(
                    "<script type=module>import '/fine.js'; import '/gone.js';</script>\
                       <script>go.onclick = () => {\
                         const s = document.createElement('script');\
                         s.type = 'module';\
                         s.textContent = \"import '/fine.js'; import '/gone.js?100'\";\
                         document.head.append(s);\
                       }</script>"
                ),
            ),
            ("/fine.js", "log.push('ran');"),
        ],
    )
    .await
    else {
        return;
    };
    assert_eq!(log, "");
    close(browser).await;
}

#[tokio::test]
async fn a_script_runs_once_however_it_was_added() {
    let Some((browser, site, log)) = pressed(
        "",
        &[
            (
                "/",
                page!("<div id=box><template shadowrootmode=open></template></div>\
                       <script>go.onclick = () => {\
                         const script = () => document.createElement('script');\
                         const late = document.head.appendChild(script());\
                         queueMicrotask(() => queueMicrotask(() => { late.src = '/one.js'; }));\
                         const old = Object.assign(script(), {type: 'text/javascript1.5', src: '/two.js'});\
                         document.head.append(old);\
                         box.shadowRoot.append(Object.assign(script(), {src: '/three.js'}));\
                         const ns = 'http://www.w3.org/2000/svg';\
                         const svg = document.createElementNS(ns, 'script');\
                         svg.setAttribute('href', '/four.js');\
                         document.body.appendChild(document.createElementNS(ns, 'svg')).append(svg);\
                       }</script>"),
            ),
            ("/one.js", "log.push('1');"),
            ("/two.js", "log.push('2');"),
            ("/three.js", "log.push('3');"),
            ("/four.js", "log.push('4');"),
        ],
    )
    .await
    else {
        return;
    };
    let mut log: Vec<_> = log.split(',').collect();
    log.sort_unstable();
    assert_eq!(log, ["1", "2", "3", "4"]);
    for path in ["/one.js", "/two.js", "/three.js", "/four.js"] {
        assert_eq!(site.asked(path), 1, "{path}");
    }
    close(browser).await;
}

#[tokio::test]
async fn links_that_load_nothing_hold_nothing_up() {
    let Some((browser, _, log)) = pressed(
        "content-security-policy: script-src 'self' 'unsafe-inline'\r\n",
        &[
            (
                "/",
                page!("<script>go.onclick = () => {\
                         for (const link of [\
                           {rel: 'preload', as: 'script', media: 'print', href: '/a.js'},\
                           {rel: 'modulepreload', media: 'print', href: '/b.js'},\
                           {rel: 'preload', as: 'script', type: 'text/x', href: '/c.js'},\
                           {rel: 'preload', as: 'script', href: 'http://other.test/d.js'},\
                           {rel: 'stylesheet', href: '/e.css?200'},\
                         ]) document.head.append(Object.assign(document.createElement('link'), link));\
                         document.head.lastChild.disabled = true;\
                         log.push('added');\
                       }</script>"),
            ),
            ("/e.css", ""),
        ],
    )
    .await
    else {
        return;
    };
    assert_eq!(log, "added");
    close(browser).await;
}

#[tokio::test]
async fn what_a_preloaded_module_needs_is_waited_for() {
    let Some((browser, _, log)) = pressed(
        "",
        &[
            (
                "/",
                page!("<link rel=modulepreload href=/page.js>\
                       <script>go.onclick = () => import('/page.js').then(() => log.push('shown'));</script>"),
            ),
            ("/page.js", "import '/part.js?300'; log.push('page');"),
            ("/part.js", "log.push('part');"),
        ],
    )
    .await
    else {
        return;
    };
    assert_eq!(log, "part,page,shown");
    close(browser).await;
}

#[tokio::test]
async fn what_the_html_preloads_is_waited_for() {
    // It holds up no load event, and an import of it asks for nothing.
    let Some((browser, site, log)) = pressed(
        "",
        &[
            (
                "/",
                page!("<link rel=modulepreload href='/page.js?500'>\
                       <script>go.onclick = () => import('/page.js?500').then(() => log.push('shown'));</script>"),
            ),
            ("/page.js", "log.push('page');"),
        ],
    )
    .await
    else {
        return;
    };
    assert_eq!(log, "page,shown");
    assert_eq!(site.asked("/page.js"), 1);
    close(browser).await;
}

#[tokio::test]
async fn a_bundlers_preloads_are_waited_for() {
    // What Vite makes of import(): it asks for the chunk and its style
    // sheet, and imports the chunk, which is there by then, once the sheet
    // is.
    let Some((browser, site, log)) = pressed(
        "",
        &[
            (
                "/",
                page!(
                    "<script type=module>\
                         const link = (rel, href) => new Promise((done, fail) => {\
                           const l = document.createElement('link');\
                           Object.assign(l, {rel, href, onload: done, onerror: fail});\
                           document.head.append(l);\
                         });\
                         go.onclick = async () => {\
                           link('modulepreload', '/page.js');\
                           await link('stylesheet', '/page.css?400');\
                           await import('/page.js');\
                           log.push(getComputedStyle(go).color);\
                         };\
                       </script>"
                ),
            ),
            ("/page.js", "log.push('page');"),
            ("/page.css", "button { color: rgb(1, 2, 3) }"),
        ],
    )
    .await
    else {
        return;
    };
    assert_eq!(log, "page,rgb(1, 2, 3)");
    assert_eq!(site.asked("/page.js"), 1);
    close(browser).await;
}

#[tokio::test]
async fn a_chunk_vite_preloads_is_waited_for_until_it_has_run() {
    // The links that Vite's build makes for a chunk and what it needs, just
    // before it imports the chunk, which takes many frames to run.
    let Some((browser, site, log)) = pressed(
        "",
        &[
            (
                "/",
                page!(
                    "<script type=module>\
                         const lazy = (...files) => {\
                           for (const file of files) {\
                             const l = document.createElement('link');\
                             l.rel = 'modulepreload'; l.as = 'script'; l.crossOrigin = '';\
                             l.href = file;\
                             document.head.appendChild(l);\
                           }\
                           return Promise.resolve().then(() => import(files[0]));\
                         };\
                         go.onclick = () => lazy('/page.js', '/part.js?100')\
                           .then(() => log.push('shown'));\
                       </script>"
                ),
            ),
            (
                "/page.js",
                "import '/part.js?100';\
                 const until = performance.now() + 100;\
                 while (performance.now() < until)\
                   await crypto.subtle.digest('SHA-1', new Uint8Array(9));\
                 log.push('page');",
            ),
            ("/part.js", "log.push('part');"),
        ],
    )
    .await
    else {
        return;
    };
    assert_eq!(log, "part,page,shown");
    assert_eq!((site.asked("/page.js"), site.asked("/part.js")), (1, 1));
    close(browser).await;
}

#[tokio::test]
async fn a_page_that_opens_with_a_chunk_vite_preloads_settles() {
    // A router asks for the first page's chunk as soon as the app runs, just
    // before the page's load event.
    let Some((browser, site, log)) = pressed(
        "",
        &[
            (
                "/",
                page!(
                    "<script type=module>\
                         const l = document.createElement('link');\
                         l.rel = 'modulepreload'; l.as = 'script'; l.crossOrigin = '';\
                         l.href = '/page.js?600';\
                         document.head.appendChild(l);\
                         import('/page.js?600').then(() => log.push('shown'));\
                         go.onclick = () => log.push('pressed');\
                       </script>"
                ),
            ),
            ("/page.js", "log.push('page');"),
        ],
    )
    .await
    else {
        return;
    };
    assert_eq!(log, "page,shown,pressed");
    assert_eq!(site.asked("/page.js"), 1);
    close(browser).await;
}

#[tokio::test]
async fn a_chunk_vite_preloads_runs_once_its_style_sheets_are_there() {
    // And not at all if one never is. No event tells of what a sheet needs.
    let files: &[_] = &[
        (
            "/",
            page!(
                "<script type=module>\
                     const link = (rel, href) => new Promise((done, fail) => {\
                       const l = document.createElement('link');\
                       l.rel = rel;\
                       if (rel !== 'stylesheet') l.as = 'script';\
                       l.crossOrigin = '';\
                       l.href = href;\
                       document.head.appendChild(l);\
                       if (rel !== 'stylesheet') return done();\
                       l.addEventListener('load', done);\
                       l.addEventListener('error', fail);\
                     });\
                     const lazy = (js, css) =>\
                       Promise.all([link('modulepreload', js), link('stylesheet', css)])\
                         .then(() => import(js));\
                     let presses = 0;\
                     go.onclick = () => (presses++ === 0\
                       ? lazy('/page.js', '/page.css') : lazy('/other.js', '/gone.css?100'))\
                       .then(() => log.push('shown'), () => log.push('failed'));\
                   </script>"
            ),
        ),
        ("/page.js", "log.push(getComputedStyle(go).color);"),
        ("/page.css", "@import '/more.css?700';"),
        ("/more.css", "button { color: rgb(1, 2, 3) }"),
        ("/other.js", "log.push('ran');"),
    ];
    let Some((browser, _, log)) = pressed("", files).await else {
        return;
    };
    assert_eq!(log, "rgb(1, 2, 3),shown");
    press(&browser).await;
    assert_eq!(read(&browser, "log").await, "rgb(1, 2, 3),shown,failed");
    close(browser).await;
}

#[tokio::test]
async fn a_chunk_being_preloaded_is_waited_for() {
    let Some((browser, _, log)) = pressed(
        "",
        &[
            (
                "/",
                page!(
                    "<script type=module>go.onclick = () => {\
                         const l = document.createElement('link');\
                         Object.assign(l, {rel: 'modulepreload', href: '/page.js?300'});\
                         document.head.append(l);\
                         import('/page.js?300').then(() => log.push('shown'));\
                       }</script>"
                ),
            ),
            ("/page.js", "log.push('page');"),
        ],
    )
    .await
    else {
        return;
    };
    assert_eq!(log, "page,shown");
    close(browser).await;
}

#[tokio::test]
async fn a_module_that_is_only_preloaded_does_not_run() {
    let Some((browser, _, log)) = pressed(
        "",
        &[
            (
                "/",
                page!(
                    "<script type=module>go.onclick = () => {\
                         const l = document.createElement('link');\
                         Object.assign(l, {rel: 'modulepreload', href: '/next.js?100'});\
                         l.onload = () => log.push('there');\
                         document.head.append(l);\
                       }</script>"
                ),
            ),
            ("/next.js", "log.push('ran');"),
        ],
    )
    .await
    else {
        return;
    };
    assert_eq!(log, "there");
    close(browser).await;
}

#[tokio::test]
async fn a_chunk_in_a_script_element_is_waited_for_and_runs_once() {
    // What webpack makes of import(). One in a shadow root is as good.
    let Some((browser, site, log)) = pressed(
        "",
        &[
            (
                "/",
                page!(
                    "<script>go.onclick = () => {\
                         const box = document.body.appendChild(document.createElement('div'));\
                         const to = [document.head, box.attachShadow({mode: 'open'})];\
                         to.forEach((at, n) => {\
                           const s = document.createElement('script');\
                           s.src = '/chunk' + n + '.js?' + (100 + 200 * n);\
                           s.onload = () => { s.remove(); log.push('loaded'); };\
                           at.append(s);\
                         });\
                       }</script>"
                ),
            ),
            ("/chunk0.js", "log.push('zero');"),
            ("/chunk1.js", "log.push('one');"),
        ],
    )
    .await
    else {
        return;
    };
    assert_eq!(log, "zero,loaded,one,loaded");
    assert_eq!(site.asked("/chunk1.js"), 1);
    close(browser).await;
}

#[tokio::test]
async fn a_script_that_never_loads_holds_nothing_up() {
    let Some((browser, site, log)) = pressed(
        "",
        &[(
            "/",
            page!(
                "<script>go.onclick = () => {\
                     const box = document.createElement('div');\
                     box.innerHTML = '<script src=/no.js><\\/script>\
                       <script type=text/template src=/no.js><\\/script>\
                       <link rel=stylesheet><link rel=stylesheet type=text/less href=/no.css>';\
                     document.body.append(box);\
                     log.push('added');\
                   }</script>"
            ),
        )],
    )
    .await
    else {
        return;
    };
    assert_eq!(log, "added");
    assert_eq!(site.asked("/no.js"), 0);
    close(browser).await;
}

#[tokio::test]
async fn code_that_fails_ends_the_wait_and_is_asked_for_once() {
    let Some((browser, site, log)) = pressed(
        "",
        &[
            (
                "/",
                page!(
                    "<script type=module>go.onclick = async () => {\
                         for (const url of ['/gone.js?100', '/broken.js?100'])\
                           await import(url).catch(() => log.push(url));\
                       }</script>"
                ),
            ),
            (
                "/broken.js",
                "import '/fine.js'; throw new Error('broken');",
            ),
            ("/fine.js", "log.push('fine');"),
        ],
    )
    .await
    else {
        return;
    };
    assert_eq!(log, "/gone.js?100,fine,/broken.js?100");
    assert_eq!((site.asked("/gone.js"), site.asked("/broken.js")), (1, 1));
    // A second try asks the server again, and is waited for again.
    press(&browser).await;
    let log = read(&browser, "log.length").await;
    assert_eq!(log, "5");
    assert_eq!(site.asked("/gone.js"), 2);
    close(browser).await;
}

#[tokio::test]
async fn a_page_with_a_content_security_policy_is_followed_unseen() {
    let Some((browser, site, log)) = pressed(
        "content-security-policy: script-src 'nonce-a1' 'strict-dynamic'\r\n",
        &[
            (
                "/",
                "<!doctype html><title>App</title>\
                 <button id=go style='position:fixed;left:0;top:0;width:200px;height:100px'>Go</button>\
                 <script src=/log.js nonce=a1></script>\
                 <script type=module nonce=a1>\
                   addEventListener('securitypolicyviolation', (e) => log.push(e.blockedURI));\
                   go.onclick = () => import('/page.js?200').then(() => log.push('shown'));\
                 </script>",
            ),
            ("/page.js", "log.push('page');"),
        ],
    )
    .await
    else {
        return;
    };
    assert_eq!(log, "page,shown");
    assert_eq!(site.asked("/page.js"), 1);
    close(browser).await;
}

#[tokio::test]
async fn a_workers_code_does_not_run_in_the_page() {
    let Some((browser, site, log)) = pressed(
        "",
        &[
            (
                "/",
                page!(
                    "<script>go.onclick = () => new Promise((done) => {\
                         const w = new Worker('/worker.js', {type: 'module'});\
                         w.onmessage = (e) => log.push(e.data);\
                       })</script>"
                ),
            ),
            (
                "/worker.js",
                "import('/part.js?50').then(() => postMessage('worker'));",
            ),
            ("/part.js", "globalThis.log?.push('page');"),
        ],
    )
    .await
    else {
        return;
    };
    // The worker's own work is not the page's to wait for: a load later,
    // all it asked for has come.
    let _ = log;
    logged(&browser, &site, 1).await;
    assert_eq!(read(&browser, "log").await, "worker");
    assert_eq!(site.asked("/part.js"), 1);
    close(browser).await;
}

#[tokio::test]
async fn code_a_worker_runs_in_any_way_stays_there() {
    // Each asks for a part of its own, which says where it ran.
    let Some(browser) = launch().await else {
        return;
    };
    let site = Site::serve(
        "",
        &[
            (
                "/",
                page!(
                    "<script>go.onclick = () => {\
                       go.onclick = null;\
                       const text = `importScripts('${location.origin}/loaded.js')`;\
                       const blob = URL.createObjectURL(new Blob([text]));\
                       for (const url of [blob, '/eval.js', '/mapped.js']) {\
                         const worker = new Worker(url);\
                         worker.onmessage = (e) => log.push(e.data);\
                         worker.onerror = (e) => log.push(`${url}: ${e.message}`);\
                       }\
                     }</script>"
                ),
            ),
            (
                "/loaded.js",
                "import(self.origin + '/one.js').then(() => postMessage('one'), (e) => postMessage(`one: ${e}`));",
            ),
            (
                "/eval.js",
                "eval(\"import('/two.js')\").then(() => postMessage('two'), (e) => postMessage(`two: ${e}`));",
            ),
            (
                "/mapped.js",
                "import('/three.js').then(() => postMessage('three'), (e) => postMessage(`three: ${e}`));\n\
                 //# sourceURL=webpack:///./src/worker.js",
            ),
            ("/one.js", "globalThis.log?.push('page');"),
            ("/two.js", "globalThis.log?.push('page');"),
            ("/three.js", "globalThis.log?.push('page');"),
        ],
    )
    .await;
    // As the network gate does: Chrome's BiDi then names the page for what
    // a worker asks for.
    let bidi = browser.bidi();
    let events = json!({"events": ["network.beforeRequestSent", "network.authRequired"]});
    within(bidi.command("session.subscribe", events))
        .await
        .unwrap();
    let phases = json!({"phases": ["authRequired"]});
    within(bidi.command("network.addIntercept", phases))
        .await
        .unwrap();
    open(&browser, &site).await;
    press(&browser).await;
    logged(&browser, &site, 3).await;
    // What the page would ask for again, it would by now.
    press(&browser).await;
    assert_eq!(read(&browser, "log.sort()").await, "one,three,two");
    let asked = ["/one.js", "/two.js", "/three.js"].map(|path| site.asked(path));
    assert_eq!(asked, [1, 1, 1]);
    close(browser).await;
}

#[tokio::test]
async fn an_import_is_waited_for_in_code_that_a_worker_runs_too() {
    let Some((browser, _, log)) = pressed(
        "",
        &[
            ("/", page!("<script src=/app.js></script>")),
            (
                "/app.js",
                "if (globalThis.document) {\
                   new Worker('/app.js');\
                   go.onclick = () => import('/page.js?300').then(() => log.push('shown'));\
                 }",
            ),
            ("/page.js", "log.push('page');"),
        ],
    )
    .await
    else {
        return;
    };
    assert_eq!(log, "page,shown");
    close(browser).await;
}

#[tokio::test]
async fn an_import_in_a_frame_is_waited_for() {
    let Some((browser, _, log)) = pressed(
        "",
        &[
            (
                "/",
                "<!doctype html><title>App</title><script src=/log.js></script>\
                 <iframe src=/frame style='position:fixed;left:0;top:0;border:0'></iframe>",
            ),
            (
                "/frame",
                "<button style='width:200px;height:100px'\
                   onclick=\"import('/page.js?300').then(() => parent.log.push('shown'))\">Go</button>",
            ),
            ("/page.js", "parent.log.push('page');"),
        ],
    )
    .await
    else {
        return;
    };
    assert_eq!(log, "page,shown");
    close(browser).await;
}

#[tokio::test]
async fn an_import_is_waited_for_while_the_browser_connects() {
    let port = far_away(Duration::from_millis(100)).await;
    let proxy = json!({
        "proxyType": "manual", "socksProxy": format!("127.0.0.1:{port}"), "socksVersion": 5,
    });
    let Some(browser) = launch_through(Some(proxy)).await else {
        return;
    };
    let mut site = Site::serve(
        "",
        &[
            ("/", page!("<script type=module src=/app.js></script>")),
            (
                "/app.js",
                "go.onclick = () => import('/page.js').then(() => log.push('shown'));",
            ),
            ("/page.js", "import '/shared.js'; log.push('page');"),
            ("/shared.js", "log.push('shared');"),
        ],
    )
    .await;
    // No browser goes to its own machine by way of a proxy.
    site.url = site.url.replace("127.0.0.1", "shop.test");
    open(&browser, &site).await;
    press(&browser).await;
    assert_eq!(read(&browser, "log").await, "shared,page,shown");
    close(browser).await;
}

#[tokio::test]
async fn an_import_is_waited_for_while_the_browser_looks_up_its_proxy() {
    let port = far_away(Duration::ZERO).await;
    // A script is told the host alone. This one's server lets no other origin
    // have its module.
    let script = format!(
        "function FindProxyForURL(url, host) {{\
           const until = Date.now() + (host == 'far.test' ? 400 : 0);\
           while (Date.now() < until);\
           return 'SOCKS5 127.0.0.1:{port}';\
         }}"
    );
    let encoded: String = script.bytes().map(|b| format!("%{b:02x}")).collect();
    let proxy = json!({
        "proxyType": "pac",
        "proxyAutoconfigUrl": format!("data:application/x-ns-proxy-autoconfig,{encoded}"),
    });
    let Some(browser) = launch_through(Some(proxy)).await else {
        return;
    };
    let mut site = Site::serve(
        "",
        &[
            (
                "/",
                page!(
                    "<script>go.onclick = () =>\
                       import(location.href.replace('shop', 'far') + 'page.js')\
                         .catch(() => log.push('failed'));</script>"
                ),
            ),
            ("/page.js", "log.push('page');"),
        ],
    )
    .await;
    site.url = site.url.replace("127.0.0.1", "shop.test");
    let mut told = browser.browser().bidi().events_where(|event| {
        let url = event.params["request"]["url"].as_str();
        url.is_some_and(|url| !url.contains(".test:"))
    });
    let mut failed = browser.browser().bidi().events_where(|event| {
        let url = event.params["request"]["url"].as_str();
        event.method == "network.fetchError" && url.is_some_and(|url| url.ends_with("/page.js"))
    });
    open(&browser, &site).await;
    press(&browser).await;
    assert_eq!(read(&browser, "log").await, "failed");
    // One that never got there failed on its way, and the browser says how.
    let why = failed.try_recv().map(|e| e.params["errorText"].clone());
    assert_eq!(site.asked("/page.js"), 1, "the browser says {why:?}");
    // What Spul itself asks for on the way is no part of what happened.
    let others = std::iter::from_fn(|| told.try_recv().ok());
    assert_eq!(others.collect::<Vec<_>>(), []);
    close(browser).await;
}

/// Changes a setting of a Firefox that runs, which only a script of its own
/// can.
async fn set_firefox(bidi: &BidiClient, name: &str, value: &str) {
    let tree = json!({"moz:scope": "chrome"});
    let tree = within(bidi.command("browsingContext.getTree", tree)).await;
    let set = json!({
        "functionDeclaration": "(name, value) => Services.prefs.setStringPref(name, value)",
        "arguments": [{"type": "string", "value": name}, {"type": "string", "value": value}],
        "target": {"context": tree.unwrap()["contexts"][0]["context"]},
        "awaitPromise": false,
    });
    let set = within(bidi.command("script.callFunction", set)).await;
    assert_eq!(set.unwrap()["type"], "success");
}

/// Firefox looks each request up in its lists of trackers, one after the
/// other. So many lists take it some hundred ms, as a few do on a busy machine.
#[tokio::test]
async fn an_import_is_waited_for_while_firefox_looks_for_trackers() {
    // For whichever Firefox starts from now on: the others make no use of it.
    std::env::set_var("MOZ_REMOTE_ALLOW_SYSTEM_ACCESS", "1");
    let Some(browser) = launch().await else {
        return;
    };
    if browser.browser().kind() != BrowserKind::Firefox {
        return close(browser).await;
    }
    let site = Site::serve(
        "",
        &[
            (
                "/",
                page!(
                    "<script>go.onclick = () =>\
                       import(location.href.replace('127.0.0.1', 'localhost') + 'page.js')\
                         .catch(() => log.push('failed'));</script>"
                ),
            ),
            ("/page.js", "log.push('page');"),
        ],
    )
    .await;
    open(&browser, &site).await;
    let lists: Vec<_> = (0..4000).map(|n| format!("n{n}-track-simple")).collect();
    let bidi = browser.browser().bidi();
    set_firefox(
        bidi,
        "urlclassifier.trackingAnnotationTable",
        &lists.join(","),
    )
    .await;
    press(&browser).await;
    assert_eq!(read(&browser, "log").await, "failed");
    close(browser).await;
}

#[tokio::test]
async fn an_element_that_is_gone_is_no_import() {
    // Bundlers take a script out once it has loaded, some at once. With
    // `crossorigin` its request looks like an `import()`'s.
    let Some((browser, site, log)) = pressed(
        "",
        &[
            (
                "/",
                page!(
                    "<script>go.onclick = () => {\
                       const add = (name, more) => {\
                         const e = Object.assign(document.createElement(name), more);\
                         e.crossOrigin = 'anonymous';\
                         e.onload = () => { e.remove(); log.push('loaded'); };\
                         return document.head.appendChild(e);\
                       };\
                       add('script', {src: '/chunk.js?50'});\
                       add('link', {rel: 'preload', as: 'script', href: '/there.js?50'});\
                       add('script', {src: '/gone.js?50', async: false}).remove();\
                     }</script>"
                ),
            ),
            ("/chunk.js", "log.push('chunk');"),
            ("/there.js", "log.push('there');"),
            ("/gone.js", "log.push('gone');"),
        ],
    )
    .await
    else {
        return;
    };
    let mut log: Vec<&str> = log.split(',').collect();
    log.sort_unstable();
    assert_eq!(log, ["chunk", "gone", "loaded", "loaded", "loaded"]);
    for path in ["/chunk.js", "/there.js", "/gone.js"] {
        assert_eq!(site.asked(path), 1, "{path}");
    }
    close(browser).await;
}

#[tokio::test]
async fn a_modules_url_is_all_of_it() {
    // Another fragment is another module, and a map gives a name another URL.
    let Some((browser, site, log)) = pressed(
        "",
        &[
            (
                "/",
                page!(
                    "<script type=importmap>\
                       {\"imports\": {\"/a.js\": \"/b.js\", \"/b.js\": \"/c.js\"}}</script>\
                     <script>go.onclick = async () => {\
                       await import('/page.js?100#one');\
                       await import('/a.js');\
                     }</script>"
                ),
            ),
            (
                "/page.js",
                "log.push('page' + new URL(import.meta.url).hash);",
            ),
            ("/b.js", "log.push('b');"),
            ("/c.js", "log.push('c');"),
        ],
    )
    .await
    else {
        return;
    };
    assert_eq!(log, "page#one,b");
    assert_eq!((site.asked("/page.js"), site.asked("/c.js")), (1, 0));
    close(browser).await;
}

#[tokio::test]
async fn an_import_that_brings_no_module_is_asked_for_once() {
    // A style sheet, and a module that its server keeps to its own origin.
    const FILES: &[(&str, &str)] = &[
        (
            "/",
            page!(
                "<script>go.onclick = () => {\
                   const other = location.href.replace('127.0.0.1', 'localhost');\
                   const url = window.sheet ? '/sheet.css' : other + 'elsewhere.js';\
                   import(url).catch(() => log.push('failed'));\
                 }</script>"
            ),
        ),
        ("/sheet.css", "a { color: red }"),
        ("/elsewhere.js", "log.push('ran');"),
    ];
    let Some((browser, site, log)) = pressed("", FILES).await else {
        return;
    };
    assert_eq!(log, "failed");
    read(&browser, "window.sheet = true").await;
    press(&browser).await;
    assert_eq!(read(&browser, "log").await, "failed,failed");
    for path in ["/sheet.css", "/elsewhere.js"] {
        assert_eq!(site.asked(path), 1, "{path}");
    }
    close(browser).await;
}

#[tokio::test]
async fn what_an_inline_module_cannot_link_to_does_not_run() {
    let Some((browser, site, log)) = pressed(
        "",
        &[
            (
                "/",
                page!(
                    "<script>go.onclick = () => {\
                       const s = document.createElement('script');\
                       s.type = 'module';\
                       s.textContent = \"import {nope} from '/a.js?50'\";\
                       document.head.append(s);\
                     }</script>"
                ),
            ),
            ("/a.js", "log.push('ran');"),
        ],
    )
    .await
    else {
        return;
    };
    assert_eq!((log.as_str(), site.asked("/a.js")), ("", 1));
    close(browser).await;
}
