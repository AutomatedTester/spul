//! Code a page loads on demand.
//!
//! A page cannot watch its own `import()`, so its idle probe has to be told
//! when it asks for code and when that has come (`import.started` and
//! `import.ended` in `spec/probe.md`). The browser says so in its network
//! events, and [`Imports`] picks those out, with the document each is of: by
//! the time that one is told it may be gone, and the page after it has
//! nothing to do with the code.
//!
//! The browser is slower to say that a page asked for a script than the
//! page is to say that it is idle: by a millisecond, or by ten on a busy
//! machine. So the word of a page that has asked for any code is kept
//! ([`Imports::hold`]) until the page has answered a call that asks nothing,
//! then the browser: Chrome's cookie store, which is where requests go too, or
//! Firefox once it has told of a request made since ([`Lane`]). And then
//! the page once more if any was told something in the meantime. It has said
//! more by then, if there was more. These round trips are not among [`counts`](crate::counts), as
//! how often a page goes quiet on its way varies from run to run.

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Duration,
};

use futures_util::{stream::FuturesUnordered, StreamExt as _};
use serde_json::{json, Value};
use spul_protocol::{protocol::ProbeCommand, tool::ToolResult};
use tokio::sync::{mpsc, oneshot};

use crate::{
    bidi::{Awaited, BidiClient, BidiEvent, Correct},
    browser::{message_type, user_context_of, BrowserKind, PROBE_CHANNEL, REALM_CREATED},
};

const REQUEST: &str = "network.beforeRequestSent";
const STARTED: &str = "network.responseStarted";
const COMPLETED: &str = "network.responseCompleted";
const FAILED: &str = "network.fetchError";

/// Chrome's own event for a request, which its BiDi passes on as it comes.
///
/// A way around <https://issues.chromium.org/issues/411437610>: its
/// [`REQUEST`] waits until Chrome has connected to the server, by when the
/// page can have said that it is idle. Once that is fixed, this and
/// [`in_bidi_words`] can go, and [`request_event`] is [`REQUEST`] for both, if
/// that then tells a worker's requests from the page's: while requests are
/// intercepted it names the page for both, and a worker's code must not run
/// in the page. An intercept makes it come at once too, but with one Chrome
/// now and then stops answering for a frame of another origin.
const CHROME_REQUEST: &str = "goog:cdp.Network.requestWillBeSent";

/// The event that says that a page asked for something.
fn request_event(kind: BrowserKind) -> &'static str {
    match kind {
        BrowserKind::Chrome | BrowserKind::Edge => CHROME_REQUEST,
        BrowserKind::Firefox => REQUEST,
    }
}

/// The events that say that a page asked for something, and that it came.
pub(crate) fn events(kind: BrowserKind) -> [&'static str; 3] {
    [request_event(kind), COMPLETED, FAILED]
}

/// What [`CHROME_REQUEST`] says, as far as it is needed here, in the words of
/// [`REQUEST`]. `None` for one of no page: a worker's.
fn in_bidi_words(params: &Value) -> Option<Value> {
    let said = &params["params"];
    let (request, initiator) = (&said["request"], &said["initiator"]);
    let destination = match said["type"].as_str() {
        Some("Script") => "script",
        Some("Stylesheet") => "style",
        _ => "",
    };
    let headers = request["headers"].as_object().into_iter().flatten();
    let headers: Vec<_> = headers
        .map(|(name, value)| json!({"name": name, "value": {"type": "string", "value": value}}))
        .collect();
    let fragment = request["urlFragment"].as_str().unwrap_or_default();
    Some(json!({
        "context": said["frameId"].as_str()?,
        "initiator": {"type": initiator["type"], "stackTrace": initiator["stack"]},
        "request": {
            "request": said["requestId"],
            "url": format!("{}{fragment}", request["url"].as_str()?),
            "destination": destination,
            "initiatorType": null,
            "headers": headers,
        },
    }))
}

/// Whether a request is for code of the page, whatever asked for it.
///
/// What the document's own HTML named keeps it from its `load` event, which
/// its probe waits for. Only Chrome tells those apart. A worker's requests
/// name no page in Chrome, and no initiator in Firefox.
fn is_code(params: &Value) -> bool {
    let request = &params["request"];
    let kind = request["initiatorType"].as_str();
    let initiator = params["initiator"]["type"].as_str();
    matches!(
        request["destination"].as_str(),
        Some("script" | "style" | "json")
    ) && initiator != Some("parser")
        && (kind.is_some() || initiator == Some("script"))
}

/// Whether a page called `import()` for a request. `quiet` says that all the
/// code it asked for before has run.
///
/// Chrome gives an `import()` the stack of its caller, which what a module
/// needs has not. An element that a script made has one as well: a module
/// names its origin, a classic script does not, and the probe knows the
/// elements of its page.
///
/// Firefox says the same of both. But a module's needs are asked for as it
/// comes, so what is asked for once all is quiet was called for. The one
/// exception is the first need of an inline module that a script added, which
/// the probe sees being added.
fn is_called(params: &Value, quiet: bool) -> bool {
    let request = &params["request"];
    if request["destination"] != "script" {
        return false;
    }
    match request["initiatorType"].as_str() {
        None => {
            params["initiator"]["stackTrace"].is_object() && header(request, "origin").is_some()
        }
        Some("script") => quiet && header(request, "sec-fetch-mode") != Some("no-cors"),
        Some(_) => false,
    }
}

/// Whether an event is a page's word that it is idle.
fn is_idle(event: &BidiEvent) -> bool {
    event.method == "script.message"
        && event.params["channel"] == PROBE_CHANNEL
        && message_type(&event.params["data"]) == Some("idle")
}

/// Whether a response is all there as it starts.
///
/// One that Spul's gate gives is. While the gate also holds responses, as it
/// does to record them, Chrome never says that such a one completed:
/// <https://issues.chromium.org/issues/600803217>. Once the Chrome versions
/// that Spul supports have the fix, remove this, [`STARTED`] and their use in
/// `Pages::hear`: [`COMPLETED`] is enough then.
fn has_ended(params: &Value) -> bool {
    let ended = params["request"]["timings"]["responseEnd"].as_f64();
    params["isBlocked"] == true && ended.is_some_and(|at| at > 0.0)
}

/// Whether a response brought code of the kind it was asked for. A page that
/// answers for one that is not there, say, is none.
fn is_loaded(params: &Value) -> bool {
    let (request, response) = (&params["request"], &params["response"]);
    let status = response["status"].as_u64().unwrap_or(0);
    let kind = response["mimeType"].as_str().unwrap_or_default();
    let kind = kind.to_ascii_lowercase();
    let code: &[&str] = match request["destination"].as_str() {
        Some("style") => &["css"],
        Some("json") => &["json"],
        _ => &["javascript", "ecmascript", "wasm"],
    };
    matches!(status, 200..=299 | 304)
        && code.iter().any(|c| kind.contains(c))
        && !is_refused(params)
}

/// Whether another origin has not let the page have its answer. Firefox
/// reports one as if it had come, not as a `network.fetchError`:
/// <https://bugzilla.mozilla.org/show_bug.cgi?id=2110234>. Once the Firefox
/// versions that Spul supports have the fix, remove this and its use in
/// [`is_loaded`].
fn is_refused(params: &Value) -> bool {
    let (request, response) = (&params["request"], &params["response"]);
    let mode = header(request, "sec-fetch-mode");
    let Some(origin) = header(request, "origin").filter(|_| mode != Some("no-cors")) else {
        return false;
    };
    let url = response["url"].as_str().unwrap_or_default();
    let own = url
        .strip_prefix(origin)
        .is_some_and(|rest| rest.starts_with('/'));
    let allowed = header(response, "access-control-allow-origin");
    !own && !allowed.is_some_and(|to| to == "*" || to == origin)
}

/// A header of a request or a response.
fn header<'a>(of: &'a Value, name: &str) -> Option<&'a str> {
    let mut headers = of["headers"].as_array().into_iter().flatten();
    headers.find_map(|h| {
        let named = h["name"].as_str()?.eq_ignore_ascii_case(name);
        named.then(|| h["value"]["value"].as_str())?
    })
}

/// Something to tell a document of the code it asked for.
#[derive(Debug, PartialEq)]
pub(crate) struct News {
    /// The document's window.
    pub(crate) realm: String,
    /// The probe's command.
    pub(crate) command: Value,
}

/// The code asked for by the pages of a user context.
#[derive(Debug)]
pub(crate) struct Imports {
    news: mpsc::UnboundedReceiver<News>,
    pages: Arc<Mutex<Pages>>,
    /// The connection's side of it, which goes with this.
    _tap: mpsc::UnboundedReceiver<BidiEvent>,
    telling: FuturesUnordered<Awaited>,
    /// The page's word that it is idle, until all it asked for before that
    /// has been told: it may yet say otherwise.
    held: Option<BidiEvent>,
    /// Whether the browser has been asked since.
    past_browser: bool,
    /// Whether a page has been told something since the last time that the
    /// one Spul drives was asked, or had not replied by then: a frame tells
    /// that one of its work.
    told_more: bool,
}

impl Imports {
    pub(crate) fn of(bidi: &BidiClient, kind: BrowserKind, user_context: &str) -> Self {
        let (tx, news) = mpsc::unbounded_channel();
        let pages = Arc::new(Mutex::new(Pages::default()));
        let hearing = pages.clone();
        let user_context = user_context.to_owned();
        let tap = bidi.events_where(move |event| {
            let mut pages = hearing.lock().expect("pages lock");
            let event = match event.method.as_str() {
                CHROME_REQUEST => match in_bidi_words(&event.params) {
                    Some(params) => Cow::Owned(BidiEvent {
                        method: REQUEST.to_owned(),
                        params,
                    }),
                    None => return false,
                },
                // The network gate listens to it, and so hears it here too.
                REQUEST if request_event(kind) != REQUEST => return false,
                _ => Cow::Borrowed(event),
            };
            if let Some(heard) = pages.hear(&event, &user_context) {
                let _ = tx.send(heard);
            }
            false
        });
        Imports {
            news,
            pages,
            _tap: tap,
            telling: FuturesUnordered::new(),
            held: None,
            past_browser: false,
            told_more: false,
        }
    }

    /// What there is to tell since the last time.
    pub(crate) fn news(&mut self) -> Option<News> {
        self.news.try_recv().ok()
    }

    /// Whether any page so far has asked for code. One that has not may
    /// still import something, in a script of its own text: the first time,
    /// Spul can take it for idle too soon.
    pub(crate) fn load_code(&self) -> bool {
        self.pages.lock().expect("pages lock").load_code
    }

    /// Notes that a page is being told, until it has replied.
    pub(crate) fn telling(&mut self, reply: Awaited) {
        self.told_more = true;
        self.asking(reply);
    }

    /// Notes that something else is being asked, until it has replied.
    pub(crate) fn asking(&mut self, reply: Awaited) {
        self.telling.push(reply);
    }

    /// Whether every page that was told has replied.
    pub(crate) fn told(&self) -> bool {
        self.telling.is_empty()
    }

    /// Waits for a page's reply, or for news. Cancel-safe.
    pub(crate) async fn progress(&mut self) -> Option<News> {
        tokio::select! {
            Some(news) = self.news.recv() => Some(news),
            // One that failed told a page that is gone, or has no probe.
            Some(_) = self.telling.next() => None,
            else => std::future::pending().await,
        }
    }

    /// Keeps the page's word that it is idle until every page has replied,
    /// or drops it: it has said something else since.
    pub(crate) fn hold(&mut self, idle: Option<BidiEvent>) {
        self.held = idle;
        self.past_browser = false;
        // The page is asked now, but what a frame says once it is told can
        // come to the page after that.
        self.told_more = !self.told();
    }

    /// What to ask next while it is kept, or `None` once its word counts.
    pub(crate) fn next_round(&mut self) -> Option<Round> {
        if !std::mem::replace(&mut self.past_browser, true) {
            Some(Round::Browser)
        } else if std::mem::take(&mut self.told_more) {
            Some(Round::Page)
        } else {
            None
        }
    }

    pub(crate) fn take_held(&mut self) -> Option<BidiEvent> {
        self.held.take()
    }

    pub(crate) fn holds(&self) -> bool {
        self.held.is_some()
    }
}

/// Who is asked next, while the page's word that it is idle is kept.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Round {
    /// The browser itself: its cookie store, or its [`Lane`].
    Browser,
    /// The page that Spul drives.
    Page,
}

/// Where a [`Lane`]'s page is, and what that asks for. These addresses are
/// kept for documentation, and no machine has them. Nothing gets as far as the
/// network.
const LANE_PAGE: &str = "http://192.0.2.1/";
const LANE: &str = "http://198.51.100.1/";

/// How long Firefox may take over a [`Lane`]'s request. After that the page's
/// word counts, though it may have asked for something not told of yet.
const LANE_CEILING: Duration = Duration::from_secs(5);

/// The way that Firefox's requests take, one after the other.
///
/// Firefox tells of a request only once it knows which proxy it goes
/// through, and whether it is for a tracker. It looks up each on a thread of
/// its own: it asks the system for the proxy, or runs the script of its
/// settings, and reads its lists of trackers. That can take longer than any
/// number of its other answers. But it looks up one request at a time, so
/// once it has told of a request that was made after the page's, it has told of
/// the page's.
///
/// It only looks for trackers in what a page of the web asks for, and in more
/// lists when that is from another site. So the request is made by a page with
/// an address, for another.
///
/// A way around <https://bugzilla.mozilla.org/show_bug.cgi?id=2111362>. Once
/// Firefox tells of a request as the page makes it, this can go, and
/// [`Round::Browser`] asks the cookie store in Firefox too.
///
/// The browser's first tab shows that page, so no other sees the request.
/// Spul stops it as Firefox tells of it, and leaves it out of the events that
/// anyone else hears: no recording has it, and no gate answers it.
pub(crate) struct Lane {
    /// The browser's first tab.
    tab: String,
    laps: Arc<Mutex<Laps>>,
    _leaves_out: Arc<Correct>,
}

impl std::fmt::Debug for Lane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Lane { tab, laps, .. } = self;
        let mut f = f.debug_struct("Lane");
        f.field("tab", tab).field("laps", laps).finish()
    }
}

#[derive(Debug, Default)]
struct Laps {
    count: u64,
    /// Who waits for which, by its URL.
    waiting: HashMap<String, oneshot::Sender<()>>,
    /// Those that Firefox has told of and holds, by their ids, and whether
    /// each is for the lane's page.
    held: Vec<(String, bool)>,
}

impl Laps {
    /// Firefox has told of a request.
    fn told(&mut self, request: &Value) {
        let text = |key: &str| request[key].as_str().unwrap_or_default().to_owned();
        let url = text("url");
        self.held.push((text("request"), url == LANE_PAGE));
        if let Some(waits) = self.waiting.remove(&url) {
            let _ = waits.send(());
        }
    }
}

impl Lane {
    /// The lane that `tab` uses, whose requests have to be told of.
    pub(crate) async fn open(bidi: &BidiClient, tab: &str) -> ToolResult<Self> {
        let laps = Arc::new(Mutex::new(Laps::default()));
        let (heard, of) = (laps.clone(), tab.to_owned());
        let leaves_out: Arc<Correct> = Arc::new(move |event| {
            let request = &event.params["request"];
            let url = request["url"].as_str().unwrap_or_default();
            let its = [LANE, LANE_PAGE].iter().any(|at| url.starts_with(at))
                && event.params["context"] == *of;
            if its && event.method == REQUEST {
                heard.lock().expect("laps lock").told(request);
            }
            !its
        });
        bidi.correct(&leaves_out);
        bidi.command(
            "network.addIntercept",
            json!({
                "phases": ["beforeRequestSent"],
                "contexts": [tab],
                "urlPatterns": [
                    {"type": "pattern", "protocol": "http", "hostname": "192.0.2.1"},
                    {"type": "pattern", "protocol": "http", "hostname": "198.51.100.1"},
                ],
            }),
        )
        .await?;
        let lane = Lane {
            tab: tab.to_owned(),
            laps,
            _leaves_out: leaves_out,
        };
        lane.show_page(bidi).await?;
        Ok(lane)
    }

    /// Opens the lane's page, which Spul answers for itself. Without it
    /// Firefox can be behind with a page's request once it has told of the
    /// lane's. That is no reason to have no browser: one that takes too long
    /// to ask for it gets the page when the lane is next used.
    ///
    /// Once it has the page, this waits until that has loaded, as long as any
    /// command may take. A page left loading would say so to whoever drives the
    /// first tab next, who takes it for the word of a page of their own. A
    /// Firefox that cannot load it in that time fails to start.
    async fn show_page(&self, bidi: &BidiClient) -> ToolResult<()> {
        let (tell, told) = oneshot::channel();
        {
            let mut laps = self.laps.lock().expect("laps lock");
            laps.waiting.insert(LANE_PAGE.to_owned(), tell);
        }
        let mut opened = std::pin::pin!(bidi.command(
            "browsingContext.navigate",
            json!({"context": self.tab, "url": LANE_PAGE, "wait": "complete"}),
        ));
        tokio::select! {
            biased;
            opened = &mut opened => return opened.map(drop).map_err(Into::into),
            told = tokio::time::timeout(LANE_CEILING, told) => match told {
                Ok(Ok(())) => self.answer_held(bidi),
                _ => return Ok(()),
            },
        }
        opened.await.map(drop).map_err(Into::into)
    }

    /// Gives the lane's page to whoever asked for it, and nothing to the rest.
    fn answer_held(&self, bidi: &BidiClient) {
        let held = std::mem::take(&mut self.laps.lock().expect("laps lock").held);
        for (request, for_page) in held {
            if !for_page {
                bidi.send_and_forget("network.failRequest", json!({"request": request}));
                continue;
            }
            let html = json!({"type": "string", "value": "text/html"});
            bidi.send_and_forget(
                "network.provideResponse",
                json!({
                    "request": request,
                    "statusCode": 200,
                    "reasonPhrase": "OK",
                    "headers": [{"name": "content-type", "value": html}],
                    "body": {"type": "string", "value": "<!doctype html><title>Spul</title>"},
                }),
            );
        }
    }

    /// Has the first tab make a request, and gives what waits until Firefox
    /// tells of it. If it cannot, or never does, that ends all the same.
    pub(crate) fn ask(&self, bidi: &BidiClient) -> Awaited {
        let (tell, told) = oneshot::channel();
        self.answer_held(bidi);
        let url = {
            let mut laps = self.laps.lock().expect("laps lock");
            laps.waiting.retain(|_, waits| !waits.is_closed());
            laps.count += 1;
            let url = format!("{LANE}{}", laps.count);
            laps.waiting.insert(url.clone(), tell);
            url
        };
        let made = bidi.send(
            "script.callFunction",
            json!({
                "functionDeclaration": "(url) => void fetch(url, {mode: 'no-cors'}).catch(() => {})",
                "arguments": [{"type": "string", "value": url}],
                "target": {"context": self.tab},
                "awaitPromise": false,
            }),
        );
        let (reply, awaited) = oneshot::channel();
        tokio::spawn(async move {
            let heard = async {
                if matches!(made.await, Ok(Ok(_))) {
                    let _ = told.await;
                }
            };
            let _ = tokio::time::timeout(LANE_CEILING, heard).await;
            let _ = reply.send(Ok(Value::Null));
        });
        awaited
    }
}

/// The pages of a user context.
#[derive(Debug, Default)]
struct Pages {
    /// The window each browsing context shows.
    realms: HashMap<String, String>,
    /// Whether any has asked for code. Not kept for each: a browser can
    /// ask for a page's first ones before it says that there is a new page.
    load_code: bool,
    /// The requests under way, by their ids: the window that asked, and for
    /// what.
    asked: HashMap<String, (String, String)>,
    /// The windows that have said that they are idle since they last asked
    /// for code, or it came.
    quiet: HashSet<String>,
}

impl Pages {
    fn hear(&mut self, event: &BidiEvent, user_context: &str) -> Option<News> {
        let params = &event.params;
        if is_idle(event) {
            let realm = params["source"]["realm"].as_str()?;
            let known = self.realms.values().any(|of| of == realm);
            if known && !self.asked.values().any(|(of, _)| of == realm) {
                self.quiet.insert(realm.to_owned());
            }
            return None;
        }
        let context = params["context"].as_str()?;
        if event.method == REALM_CREATED {
            // A sandbox shares the page, not its globals.
            if params["sandbox"].is_null() && user_context_of(params) == user_context {
                let realm = params["realm"].as_str()?;
                let before = self.realms.insert(context.to_owned(), realm.to_owned());
                self.quiet.retain(|quiet| Some(quiet) != before.as_ref());
            }
            return None;
        }
        let request = &params["request"];
        let id = request["request"].as_str()?;
        if event.method == REQUEST {
            // A redirect goes on as what the page asked for.
            if self.asked.contains_key(id) {
                return None;
            }
            let realm = self.realms.get(context)?.clone();
            let url = request["url"].as_str()?.to_owned();
            self.load_code |= request["destination"] == "script" || is_code(params);
            if !is_code(params) {
                return None;
            }
            let quiet = self.quiet.remove(&realm);
            let called = is_called(params, quiet);
            let asked = (realm.clone(), url.clone());
            self.asked.insert(id.to_owned(), asked);
            return Some(News {
                realm,
                command: json!(ProbeCommand::ImportStarted { url, called }),
            });
        }
        let response = &params["response"];
        let redirects = matches!(
            response["status"].as_u64(),
            Some(301 | 302 | 303 | 307 | 308)
        );
        let came = match event.method.as_str() {
            COMPLETED => true,
            STARTED => has_ended(params),
            _ => false,
        };
        if came && redirects || !came && event.method != FAILED {
            return None;
        }
        let (realm, url) = self.asked.remove(id)?;
        let loaded = came && is_loaded(params);
        Some(News {
            realm,
            command: json!(ProbeCommand::ImportEnded { url, loaded }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A request as Chrome reports it (`stack`) or Firefox (`kind`).
    fn request(destination: &str, kind: Value, initiator: &str, stack: bool) -> Value {
        let mut params = json!({
            "context": "tab",
            "redirectCount": 0,
            "initiator": {"type": initiator},
            "request": {
                "request": "1",
                "url": "http://a.test/page.js",
                "destination": destination,
                "initiatorType": kind,
                "headers": [{"name": "Origin", "value": {"type": "string", "value": "http://a.test"}}],
            },
        });
        if stack {
            params["initiator"]["stackTrace"] = json!({"callFrames": []});
        }
        params
    }

    #[test]
    fn code_is_told_but_for_what_the_html_names_and_a_worker_s() {
        let (none, script, link) = (Value::Null, json!("script"), json!("link"));
        // Called for, needed by a module, and of an element, a link or JSON.
        for (params, called) in [
            (request("script", none.clone(), "script", true), true),
            (request("script", none.clone(), "script", false), false),
            (request("style", none.clone(), "script", true), false),
            (request("script", script.clone(), "other", false), false),
            (request("script", link, "other", false), false),
            (request("json", script.clone(), "other", false), false),
        ] {
            assert!(is_code(&params), "{params}");
            assert_eq!(is_called(&params, false), called, "{params}");
        }
        for params in [
            request("script", script.clone(), "parser", false),
            request("script", none.clone(), "other", false),
            request("image", script, "other", false),
        ] {
            assert!(!is_code(&params), "{params}");
        }
        // A classic script's element.
        let mut classic = request("script", none, "script", true);
        classic["request"]["headers"] = json!([]);
        assert!(is_code(&classic) && !is_called(&classic, false));
    }

    #[test]
    fn in_firefox_what_is_asked_for_once_all_is_quiet_was_called_for() {
        let mut params = request("script", json!("script"), "other", false);
        for (mode, quiet, called) in [
            ("cors", true, true),
            ("cors", false, false),
            ("no-cors", true, false),
        ] {
            let mode = json!({"type": "string", "value": mode});
            params["request"]["headers"] = json!([{"name": "Sec-Fetch-Mode", "value": mode}]);
            assert_eq!(is_called(&params, quiet), called, "{mode} {quiet}");
        }
    }

    #[test]
    fn a_held_response_that_is_all_there_has_ended() {
        let mut params = json!({"isBlocked": true, "request": {"timings": {"responseEnd": 4.5}}});
        assert!(has_ended(&params));
        params["request"]["timings"]["responseEnd"] = json!(0);
        assert!(!has_ended(&params));
    }

    #[test]
    fn code_is_what_came_whole_and_is_what_was_asked_for() {
        let of = |destination: &str, status: u64, kind: &str| {
            let response = json!({"status": status, "mimeType": kind});
            is_loaded(&json!({"request": {"destination": destination}, "response": response}))
        };
        assert!(of("script", 200, "text/javascript"));
        assert!(of("script", 304, "application/x-javascript"));
        assert!(of("style", 200, "text/css") && of("json", 200, "application/json"));
        assert!(!of("script", 404, "text/javascript") && !of("script", 204, ""));
        assert!(!of("script", 200, "text/html") && !of("script", 200, "text/css"));
    }

    #[test]
    fn an_answer_another_origin_keeps_is_no_code() {
        let of = |url: &str, allowed: Option<&str>| {
            let named = |name: &str, value: &str| json!([{"name": name, "value": {"type": "string", "value": value}}]);
            let allowed = allowed.map(|to| named("Access-Control-Allow-Origin", to));
            is_loaded(&json!({
                "request": {"destination": "script", "headers": named("Origin", "http://a.test")},
                "response": {
                    "url": url, "status": 200, "mimeType": "text/javascript", "headers": allowed,
                },
            }))
        };
        assert!(of("http://a.test/x.js", None) && !of("http://a.test.b/x.js", None));
        assert!(of("http://b.test/x.js", Some("*")));
        assert!(of("http://b.test/x.js", Some("http://a.test")));
        assert!(!of("http://b.test/x.js", Some("http://c.test")));
    }

    /// Whoever drives the first tab next would take what the lane's page says
    /// of its load for the word of its own page.
    #[tokio::test]
    async fn the_lane_s_page_has_loaded_before_the_tab_is_anyone_else_s() {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/session", listener.local_addr().unwrap());
        let opening = tokio::spawn(async move {
            let bidi = BidiClient::connect(&url).await.unwrap();
            Lane::open(&bidi, "tab").await.map(drop)
        });
        // Firefox is slow to ask for the page, and slow to load it.
        let still_opening = |when: &'static str| {
            let opening = &opening;
            async move {
                tokio::time::pause();
                tokio::time::advance(2 * LANE_CEILING).await;
                for _ in 0..10 {
                    tokio::task::yield_now().await;
                }
                assert!(!opening.is_finished(), "{when}");
                tokio::time::resume();
            }
        };
        let (stream, _) = listener.accept().await.unwrap();
        let mut client = tokio_tungstenite::accept_async(stream).await.unwrap();
        let text = |message: Value| Message::Text(message.to_string().into());
        let mut navigation = Value::Null;
        loop {
            let asked = client.next().await.unwrap().unwrap().into_text().unwrap();
            let asked: Value = serde_json::from_str(&asked).unwrap();
            let reply = json!({"type": "success", "id": asked["id"], "result": {}});
            match asked["method"].as_str().unwrap() {
                "browsingContext.navigate" => {
                    navigation = reply;
                    still_opening("the page was still to be asked for").await;
                    let request = json!({"request": "1", "url": LANE_PAGE});
                    let params = json!({"context": "tab", "request": request});
                    let event = json!({"type": "event", "method": REQUEST, "params": params});
                    client.send(text(event)).await.unwrap();
                }
                "network.provideResponse" => break,
                _ => client.send(text(reply)).await.unwrap(),
            }
        }
        still_opening("the page was still loading").await;
        client.send(text(navigation)).await.unwrap();
        opening.await.unwrap().unwrap();
    }

    fn event(method: &str, params: Value) -> BidiEvent {
        BidiEvent {
            method: method.into(),
            params,
        }
    }

    #[test]
    fn chromes_own_event_says_what_bidis_does() {
        let said = json!({"event": "Network.requestWillBeSent", "session": "S", "params": {
            "requestId": "7.1", "frameId": "tab", "type": "Script",
            "request": {
                "url": "http://a.test/x.js", "urlFragment": "#y",
                "headers": {"Origin": "http://a.test"},
            },
            "initiator": {"type": "script", "stack": {"callFrames": []}},
        }});
        let asked = in_bidi_words(&said).unwrap();
        assert!(is_code(&asked) && is_called(&asked, false));
        assert_eq!(asked["context"], "tab");
        assert_eq!(asked["request"]["request"], "7.1");
        assert_eq!(asked["request"]["url"], "http://a.test/x.js#y");
        let mut workers = said;
        workers["params"]["frameId"] = Value::Null;
        assert_eq!(in_bidi_words(&workers), None);
    }

    #[tokio::test]
    async fn the_page_is_asked_again_if_a_frame_was_being_told_as_it_went_idle() {
        let (news, tap) = (mpsc::unbounded_channel().1, mpsc::unbounded_channel().1);
        let mut imports = Imports {
            news,
            pages: Arc::default(),
            _tap: tap,
            telling: FuturesUnordered::new(),
            held: None,
            past_browser: false,
            told_more: false,
        };
        let idle = || Some(event("script.message", Value::Null));
        // The frame's report can come to the page behind the first question.
        imports.telling(tokio::sync::oneshot::channel().1);
        imports.hold(idle());
        imports.asking(tokio::sync::oneshot::channel().1);
        while !imports.told() {
            imports.progress().await;
        }
        assert_eq!(imports.next_round(), Some(Round::Browser));
        assert_eq!(imports.next_round(), Some(Round::Page));
        assert_eq!(imports.next_round(), None);
        // A frame that had replied by then had reported.
        imports.telling(tokio::sync::oneshot::channel().1);
        imports.progress().await;
        imports.hold(idle());
        assert_eq!(imports.next_round(), Some(Round::Browser));
        assert_eq!(imports.next_round(), None);
    }

    #[test]
    fn a_page_that_loads_only_styles_or_json_loads_code() {
        for destination in ["style", "json"] {
            let mut pages = Pages::default();
            let realm = json!({"context": "tab", "realm": "1", "userContext": "mine"});
            pages.hear(&event(REALM_CREATED, realm), "mine");
            assert!(!pages.load_code);
            let asked = request(destination, json!("link"), "other", false);
            assert!(pages.hear(&event(REQUEST, asked), "mine").is_some());
            assert!(pages.load_code, "{destination}");
        }
    }

    #[test]
    fn code_is_of_the_document_that_was_there_when_it_was_asked_for() {
        let mut pages = Pages::default();
        let realm = |context: &str, realm: &str, user: &str, sandbox: Value| {
            let params = json!({
                "context": context, "realm": realm, "userContext": user, "sandbox": sandbox,
            });
            event(REALM_CREATED, params)
        };
        let asked = event(REQUEST, request("script", Value::Null, "script", true));
        let mut come = request("script", Value::Null, "script", true);
        come["response"] = json!({"status": 200, "mimeType": "text/javascript"});
        let mut moved = come.clone();
        moved["response"]["status"] = json!(302);
        let (come, moved) = (event(COMPLETED, come), event(COMPLETED, moved));
        let mut hear = |event: &BidiEvent| {
            let news = pages.hear(event, "mine");
            news.map(|n| (n.realm, n.command["type"].as_str().unwrap().to_owned()))
        };
        let news = |realm: &str, what: &str| Some((realm.to_owned(), what.to_owned()));
        // Another user context's tab is not ours to tell.
        assert_eq!(hear(&realm("tab", "0", "other", Value::Null)), None);
        assert_eq!(hear(&asked), None);
        assert_eq!(hear(&realm("tab", "1", "mine", Value::Null)), None);
        assert_eq!(hear(&asked), news("1", "import.started"));
        hear(&realm("tab", "2", "mine", json!("tools")));
        hear(&realm("frame", "3", "mine", Value::Null));
        // A redirect goes on, and a page that has gone hears of its own.
        assert_eq!(hear(&moved), None);
        assert_eq!(hear(&asked), None);
        hear(&realm("tab", "4", "mine", Value::Null));
        assert_eq!(hear(&come), news("1", "import.ended"));
        assert_eq!(hear(&come), None);
        assert_eq!(hear(&asked), news("4", "import.started"));
        assert!(pages.load_code);
        // Quiet is what a page says once nothing it asked for is on its way.
        let idle = |realm: &str| {
            let data =
                json!({"type": "object", "value": [["type", {"type": "string", "value": "idle"}]]});
            let params =
                json!({"channel": PROBE_CHANNEL, "data": data, "source": {"realm": realm}});
            event("script.message", params)
        };
        pages.hear(&idle("4"), "mine");
        assert!(pages.quiet.is_empty());
        pages.hear(&come, "mine");
        pages.hear(&idle("4"), "mine");
        assert!(pages.quiet.contains("4"));
        pages.hear(&asked, "mine");
        assert!(pages.quiet.is_empty());
    }
}
