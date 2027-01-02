//! Two sessions in one browser, each in a user context of its own: each
//! gate answers what its own session's pages ask for, and nothing else.
//!
//! These need a browser; see `support::launch`.

mod support;

use std::{collections::BTreeMap, sync::Arc};

use serde_json::{json, Value};
use spul_browser::browser::{Browser, BrowserKind, Tab};
use spul_protocol::world::{
    Fixture, FixtureResponse, RequestMatch, Tape, TapeEntry, TapeRequest, TapeResponse, World,
};
use spul_world::{
    gate::Mode,
    network::{Interceptor, Options, Report},
};
use support::{launch, within};

/// The origin both sessions' apps have. Service workers need one that is
/// secure, as this machine's own is.
const APP: &str = "http://localhost:4999";

/// The browser, if sessions share one: Firefox stops the pages of every tab
/// but one, so each session has a Firefox to itself.
async fn shared() -> Option<Arc<Browser>> {
    let browser = launch().await?;
    if browser.kind() == BrowserKind::Firefox {
        eprintln!("skipped: sessions do not share a Firefox");
        return None;
    }
    Some(Arc::new(browser))
}

fn answer(path: &str, kind: &str, body: &str) -> (String, Fixture) {
    let response = FixtureResponse {
        headers: Some(BTreeMap::from([
            ("content-type".into(), kind.into()),
            // To be asked for each time all the same.
            ("cache-control".into(), "max-age=60".into()),
        ])),
        body: Some(body.into()),
        ..Default::default()
    };
    let matches = RequestMatch {
        method: None,
        url: format!("{APP}{path}"),
    };
    (path.to_owned(), Fixture { matches, response })
}

/// Asks `/who` and hands the answer to whoever listens.
const WORKER: &str = "const who = () => fetch('/who').then(r => r.text());
    onmessage = async () => postMessage(await who());
    onconnect = async (e) => e.ports[0].postMessage(await who());";

const SERVICE_WORKER: &str = "onmessage = async (e) =>
    e.source.postMessage(await (await fetch('/who')).text());";

/// Asks `/who` from everything a page can ask from.
const ASK: &str = "(async () => {
    const who = () => fetch('/who').then(r => r.text());
    const said = (of) => new Promise(done => of.onmessage = e => done(e.data));
    const worker = new Worker('/worker.js');
    const fromWorker = said(worker);
    worker.postMessage('');
    const fromShared = said(new SharedWorker('/worker.js').port);
    const service = await navigator.serviceWorker.register('/service.js');
    const active = service.active ?? await navigator.serviceWorker.ready.then(r => r.active);
    const answered = said(navigator.serviceWorker);
    active.postMessage('');
    const fromPopup = said(window);
    const popup = open('/popup');
    const opened = await fromPopup;
    popup.close();
    const post = await fetch('/post', { method: 'POST', body: document.title })
        .then(r => r.text());
    return JSON.stringify({
        page: await who(), worker: await fromWorker, shared: await fromShared,
        service: await answered, popup: opened, post,
    });
})()";

/// A session of its own, with a gate that answers `/who` with `name`.
struct Session {
    tab: Tab,
    gate: Interceptor,
    name: &'static str,
}

impl Session {
    async fn start(browser: &Arc<Browser>, name: &'static str) -> Self {
        let tab = within(browser.isolated()).await.unwrap();
        let popup = "<script>fetch('/who').then(r => r.text())
            .then(who => opener.postMessage(who))</script>";
        let world = World {
            fixtures: Some(BTreeMap::from([
                answer("/", "text/html", &format!("<title>{name}</title>")),
                answer("/who", "text/plain", name),
                answer("/worker.js", "text/javascript", WORKER),
                answer("/service.js", "text/javascript", SERVICE_WORKER),
                answer("/popup", "text/html", popup),
            ])),
            ..Default::default()
        };
        let request = TapeRequest {
            method: "POST".into(),
            url: format!("{APP}/post"),
            headers: None,
            body: Some(name.into()),
            encoding: None,
        };
        let response = TapeResponse {
            status: 200,
            headers: None,
            body: Some(name.into()),
            encoding: None,
        };
        let options = Options {
            world,
            mode: Mode::Replay,
            tape: Some(Tape {
                entries: vec![TapeEntry {
                    request,
                    response,
                    provenance: None,
                }],
                version: 1,
                test: name.into(),
                recorded_at: "2027-01-02T12:00:00Z".into(),
            }),
            tape_path: Some("e2e/tapes/shared.json".into()),
            root: std::env::temp_dir(),
            contexts: None,
            user_context: Some(tab.user_context().to_owned()),
        };
        let gate = within(Interceptor::start(browser.clone(), options))
            .await
            .unwrap();
        Session { tab, gate, name }
    }

    async fn eval(&self, expression: &str) -> String {
        let params = json!({
            "expression": expression,
            "target": {"context": self.tab.context()},
            "awaitPromise": true,
            "userActivation": true,
        });
        let said = within(self.tab.bidi().command("script.evaluate", params));
        let said = said.await.unwrap();
        assert_eq!(said["type"], "success", "{said}");
        said["result"]["value"].as_str().unwrap().to_owned()
    }

    async fn open(&self) {
        let params = json!({
            "context": self.tab.context(), "url": format!("{APP}/"), "wait": "complete",
        });
        let bidi = self.tab.bidi();
        within(bidi.command("browsingContext.navigate", params))
            .await
            .unwrap();
    }

    /// Opens the app and has all of it ask who answers.
    async fn ask(&self) {
        self.open().await;
        let who: Value = serde_json::from_str(&self.eval(ASK).await).unwrap();
        let name = self.name;
        assert_eq!(
            who,
            json!({"page": name, "worker": name, "shared": name,
                   "service": name, "popup": name, "post": name})
        );
    }

    async fn end(self) -> Report {
        let report = within(self.gate.stop()).await;
        within(self.tab.close()).await.unwrap();
        report
    }
}

/// Nothing went wrong, and nothing of another session's is on it.
fn assert_own(report: &Report, paths: &[&str]) {
    assert_eq!(report.tool_errors, Vec::<String>::new());
    let mut asked: Vec<_> = report.handled.iter().collect();
    asked.retain(|h| !h.url.ends_with("/favicon.ico"));
    for handled in &asked {
        assert_eq!(handled.differs, None, "{handled:?}");
        assert!(!handled.unread, "{handled:?}");
    }
    let mut asked: Vec<_> = asked
        .iter()
        .map(|h| h.url.strip_prefix(APP).unwrap())
        .collect();
    asked.sort_unstable();
    assert_eq!(asked, paths);
}

/// All that [`ASK`] asks for, once.
const ALL: [&str; 10] = [
    "/",
    "/popup",
    "/post",
    "/service.js",
    "/who",
    "/who",
    "/who",
    "/who",
    "/who",
    "/worker.js",
];

#[tokio::test]
async fn each_gate_answers_its_own_sessions_requests() {
    let Some(browser) = shared().await else {
        return;
    };
    let one = Session::start(&browser, "one").await;
    let two = Session::start(&browser, "two").await;
    let three = Session::start(&browser, "three").await;
    tokio::join!(one.ask(), two.ask(), three.ask());

    let mut all = ALL.to_vec();
    // The shared worker's own file.
    all.push("/worker.js");
    all.sort_unstable();
    for session in [one, two, three] {
        assert_own(&session.end().await, &all);
    }
    Arc::into_inner(browser).unwrap().close().await.unwrap();
}

#[tokio::test]
async fn a_gate_that_ends_leaves_the_others_as_they_were() {
    let Some(browser) = shared().await else {
        return;
    };
    let one = Session::start(&browser, "one").await;
    let two = Session::start(&browser, "two").await;
    one.open().await;
    two.open().await;
    assert_own(&one.end().await, &["/"]);

    // Nothing comes from the browser's cache: each is asked for again.
    let twice = "Promise.all([fetch('/who'), fetch('/who')]).then(() => fetch('/who'))
        .then(r => r.text())";
    assert_eq!(two.eval(twice).await, "two");
    assert_own(&two.end().await, &["/", "/who", "/who", "/who"]);
    Arc::into_inner(browser).unwrap().close().await.unwrap();
}
