//! A fixture that serves the directory a bundler wrote, in a real browser:
//! the app opens at any of its addresses, and asks its API past it.

mod support;

use std::{path::Path, sync::Arc};

use serde_json::{json, Value};
use spul_browser::browser::Browser;
use spul_protocol::world::{Tape, World};
use spul_world::{
    gate::Mode,
    network::{Interceptor, Options, Report, Verdict},
};
use support::{eval, launch, navigate, within};

const PAGE: &str = r#"<!doctype html><title>Shop</title><link rel="stylesheet" href="/assets/app-1a.css">
<h1></h1><script type="module" src="/assets/app-1a.js"></script>"#;

/// What a bundler writes for a small app.
fn built() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in [
        ("dist/index.html", PAGE),
        ("dist/assets/app-1a.css", "h1 { color: rgb(1, 2, 3) }"),
        (
            "dist/assets/app-1a.js",
            "document.querySelector('h1').textContent = 'At ' + location.pathname;",
        ),
        ("dist/assets/orders-2b.js", "export const name = 'Orders';"),
        ("dist/guide/index.html", "<h1>The guide</h1>"),
        ("dist/caf\u{e9} menu.txt", "flat white"),
        ("secret.txt", "not served"),
    ] {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    dir
}

struct Shop {
    browser: Arc<Browser>,
    interceptor: Interceptor,
}

/// The shop's gate over `root`, with one answer of its API on the tape.
async fn shop(root: &Path, response: Value) -> Option<Shop> {
    let browser = Arc::new(launch().await?);
    let world: World = serde_json::from_value(json!({"fixtures": {
        "shop": {"match": {"url": "http://shop.test/*"}, "response": response},
    }}))
    .unwrap();
    let tape: Tape = serde_json::from_value(json!({
        "version": 1, "test": "t", "recorded_at": "2026-12-25T10:00:00Z",
        "entries": [{
            "request": {"method": "GET", "url": "http://shop.test/api/products"},
            "response": {"status": 200, "body": "four products"},
        }],
    }))
    .unwrap();
    let options = Options {
        world,
        mode: Mode::Replay,
        tape: Some(tape),
        tape_path: Some("tapes/t.json".into()),
        root: root.to_path_buf(),
        contexts: None,
        user_context: None,
    };
    let interceptor = Interceptor::start(browser.clone(), options).await.unwrap();
    Some(Shop {
        browser,
        interceptor,
    })
}

impl Shop {
    async fn open(&self, url: &str) {
        within(navigate(self.browser.bidi(), self.browser.context(), url)).await;
    }

    async fn eval(&self, js: &str) -> Value {
        eval(self.browser.bidi(), self.browser.context(), js).await
    }

    async fn stop(self) -> Report {
        self.interceptor.stop().await
    }
}

fn refused(report: &Report) -> Vec<String> {
    let refused = report.handled.iter();
    let refused = refused.filter(|h| h.verdict == Verdict::Refused);
    refused.map(|h| format!("{} {}", h.method, h.url)).collect()
}

#[tokio::test]
async fn a_built_app_opens_at_any_of_its_addresses() {
    let dir = built();
    let response = json!({"dir": "dist", "fallback": "index.html", "except": ["/api/*"]});
    let Some(shop) = shop(dir.path(), response).await else {
        return;
    };
    let heading = "document.querySelector('h1').textContent";
    for at in ["/", "/products/enamel-mug", "/orders/1001?from=mail"] {
        shop.open(&format!("http://shop.test{at}")).await;
        let path = at.split('?').next().unwrap();
        assert_eq!(shop.eval(heading).await, format!("At {path}"));
    }
    let color = "getComputedStyle(document.querySelector('h1')).color";
    assert_eq!(shop.eval(color).await, "rgb(1, 2, 3)");
    // A deep link in a frame is a page load too.
    let frame = "new Promise((done) => { const f = document.createElement('iframe'); \
                 f.src = '/basket'; f.onload = () => done(f.contentDocument.title); \
                 document.body.append(f); })";
    assert_eq!(shop.eval(frame).await, "Shop");
    // A directory answers with its own page.
    shop.open("http://shop.test/guide/").await;
    assert_eq!(shop.eval(heading).await, "The guide");

    let report = shop.stop().await;
    assert_eq!(report.tool_errors, Vec::<String>::new());
    assert_eq!(refused(&report), Vec::<String>::new());
}

#[tokio::test]
async fn a_built_app_answers_only_for_the_files_it_has() {
    let dir = built();
    let response = json!({
        "dir": "dist", "fallback": "index.html", "except": ["/api/*"],
        "headers": {"Content-Type": "text/javascript", "x-served-by": "shop"},
    });
    let Some(shop) = shop(dir.path(), response).await else {
        return;
    };
    // `headers` replaces the type a file's extension gives it.
    shop.open("http://shop.test/assets/app-1a.css").await;
    assert_eq!(shop.eval("document.contentType").await, "text/javascript");
    let kind = "fetch('/caf%C3%A9%20menu.txt?v=1').then(async (r) => \
                [await r.text(), r.headers.get('content-type'), r.headers.get('x-served-by')].join())";
    assert_eq!(shop.eval(kind).await, "flat white,text/javascript,shop");
    let chunk = "import('/assets/orders-2b.js').then((m) => m.name)";
    assert_eq!(shop.eval(chunk).await, "Orders");

    // As a static host answers it: how long the file is, and none of it.
    let head = "fetch('/assets/orders-2b.js', {method: 'HEAD'}).then(async (r) => \
                `${r.headers.get('content-length')} ${(await r.text()).length}`)";
    assert_eq!(shop.eval(head).await, "29 0");

    // Its API is the tape's to answer.
    let api = "fetch('/api/products').then((r) => r.text())";
    assert_eq!(shop.eval(api).await, "four products");

    // No page of HTML in place of a chunk that is gone, or of an answer.
    let gone = |js: &str| format!("{js}.then(() => 'answered', () => 'refused')");
    for js in [
        "import('/assets/orders-0f.js')",
        "fetch('/api/orders')",
        "fetch('/basket')",
        "fetch('/index.html', {method: 'POST'})",
        "fetch('/..%2fsecret.txt')",
    ] {
        assert_eq!(shop.eval(&gone(js)).await, "refused", "{js}");
    }
    let report = shop.stop().await;
    assert_eq!(report.tool_errors, Vec::<String>::new());
    assert_eq!(
        refused(&report),
        [
            "GET http://shop.test/assets/orders-0f.js",
            "GET http://shop.test/api/orders",
            "GET http://shop.test/basket",
            "POST http://shop.test/index.html",
            "GET http://shop.test/..%2fsecret.txt",
        ]
    );
}

#[tokio::test]
async fn a_built_app_that_is_not_there_is_a_tool_error() {
    let dir = tempfile::tempdir().unwrap();
    let response = json!({"dir": "dist", "fallback": "index.html"});
    let Some(shop) = shop(dir.path(), response).await else {
        return;
    };
    let _ = shop
        .browser
        .bidi()
        .command(
            "browsingContext.navigate",
            json!({"context": shop.browser.context(), "url": "http://shop.test/", "wait": "complete"}),
        )
        .await;
    let report = shop.stop().await;
    let [error] = &report.tool_errors[..] else {
        panic!("{:?}", report.tool_errors);
    };
    assert!(
        error.contains("fixture shop") && error.contains("dist"),
        "{error}"
    );
}
