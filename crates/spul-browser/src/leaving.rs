//! Navigations that bring no page.
//!
//! The idle probe keeps a page busy from the moment it sets off for another
//! one (see "Leaving the page" in `spec/probe.md`), and the page never hears
//! that none is coming: a download, which is over once the browser has the file,
//! a 204 or a failure. The browser says so in its navigation events, and
//! [`Navigations`] picks those out. A page waits for the frames it adds too, and
//! hears as little of one that gets no page.

use std::{
    collections::{HashMap, HashSet},
    sync::Mutex,
    time::Duration,
};

use tokio::{sync::mpsc, time::Instant};

use crate::{
    bidi::{BidiClient, BidiEvent},
    browser::{BrowserKind, CONTEXT_CREATED},
};

/// The event that says a page set off.
pub(crate) const STARTED: &str = "browsingContext.navigationStarted";

/// The events that say that a file comes in place of a page, and that it is
/// all there or was given up. A link with a `download` attribute has these
/// alone in Chrome.
pub(crate) const DOWNLOAD_BEGAN: &str = "browsingContext.downloadWillBegin";
pub(crate) const DOWNLOAD_ENDED: &str = "browsingContext.downloadEnd";

/// The event that says that an answer came.
const ANSWERED: &str = "network.responseStarted";

/// How long after Chrome says that a navigation failed a download can begin
/// for it, where no answer was seen to come. It says no more of why, and tells
/// of the download a moment later.
const DOWNLOAD_BEGINS_WITHIN: Duration = Duration::from_millis(250);

/// The same where an answer with content did come. That is a file, but for a
/// page that may not be shown in a frame ([`is_a_file`]), so the download is on its way however
/// slow the machine is: the first one in a browser can take long to begin.
const FILE_BEGINS_WITHIN: Duration = Duration::from_secs(10);

/// The events that say a page set off, or that it is staying.
///
/// Chrome reports `navigationFailed` whenever no page comes, and its network
/// events tell whether an answer did. Firefox tells of both only in those.
pub(crate) fn events(kind: BrowserKind) -> &'static [&'static str] {
    match kind {
        BrowserKind::Chrome | BrowserKind::Edge => &[
            STARTED,
            "browsingContext.navigationFailed",
            "browsingContext.navigationAborted",
            DOWNLOAD_BEGAN,
            DOWNLOAD_ENDED,
            ANSWERED,
        ],
        BrowserKind::Firefox => &[
            STARTED,
            "browsingContext.navigationFailed",
            DOWNLOAD_BEGAN,
            DOWNLOAD_ENDED,
            ANSWERED,
            "network.fetchError",
        ],
    }
}

/// Whether `event` is one of [`events`], or tells of a new frame.
fn is_one(event: &BidiEvent, kind: BrowserKind) -> bool {
    frame_made(event).is_some() || events(kind).contains(&event.method.as_str())
}

/// The frame an event says was made, and the context it is in.
fn frame_made(event: &BidiEvent) -> Option<(&str, &str)> {
    let made = event.method == CONTEXT_CREATED;
    let name = |of: &str| event.params[of].as_str().filter(|_| made);
    Some((name("context")?, name("parent")?))
}

/// Picks the events of one context and of the frames in it.
fn about(kind: BrowserKind, context: &str) -> impl Fn(&BidiEvent) -> bool + Send + Sync {
    let contexts = Mutex::new(HashSet::from([context.to_owned()]));
    move |event| {
        if !is_one(event, kind) {
            return false;
        }
        let mut contexts = contexts.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((frame, parent)) = frame_made(event) {
            return contexts.contains(parent) && contexts.insert(frame.to_owned());
        }
        let context = event.params["context"].as_str();
        context.is_some_and(|c| contexts.contains(c))
    }
}

/// The navigation events of a connection, and each context's latest
/// navigation, in every tab.
#[derive(Debug)]
pub(crate) struct Navigations {
    events: mpsc::UnboundedReceiver<BidiEvent>,
    /// The frames, each with the context it is in.
    frames: HashMap<String, String>,
    /// The navigation that started last in each, as `(id, url)`.
    latest: HashMap<String, (String, String)>,
    /// The latest navigations, by context, that an answer with content came for.
    answered: HashSet<String>,
    /// Those that ended without a page, as `(context, url)`.
    ended: Vec<(String, String)>,
    /// Those that a download may yet begin for, as `(context, id, url)`, and
    /// until when.
    aborted: Vec<(String, String, String, Instant)>,
    /// What a page may wait for that is over, whatever has set off since: a
    /// download, or a request that failed and may have been for one.
    over: Vec<Stayed>,
    /// Firefox's requests that were redirected, as the request and the URL it
    /// was first for.
    redirected: HashMap<String, String>,
    /// Where those URLs led, as the last one's and the first one's.
    led: HashMap<String, String>,
    /// The URLs that the pages set off for, for the downloads that began under
    /// another.
    began: HashMap<String, String>,
    /// The downloads under way, each with the tab it is from.
    under_way: HashMap<String, String>,
    /// The page that each tab set off for, if an answer came, and until when a
    /// download can begin for it.
    may_begin: HashMap<String, (String, Instant)>,
}

/// A navigation that brought no page.
#[derive(Debug, PartialEq)]
pub(crate) struct Stayed {
    /// The contexts whose pages wait for it: the one that set off, and the
    /// one it is in if it is a frame.
    pub(crate) contexts: Vec<String>,
    pub(crate) url: String,
    /// Whether it was for a file.
    pub(crate) download: bool,
}

impl Navigations {
    pub(crate) fn of(bidi: &BidiClient, kind: BrowserKind) -> Self {
        Self::reading(bidi.events_where(move |e| is_one(e, kind)))
    }

    /// Those of one context alone, and of its frames. A browser whose own
    /// page nobody drives never reads them, and would keep every other tab's
    /// until it closed.
    pub(crate) fn of_context(bidi: &BidiClient, kind: BrowserKind, context: &str) -> Self {
        Self::reading(bidi.events_where(about(kind, context)))
    }

    fn reading(events: mpsc::UnboundedReceiver<BidiEvent>) -> Self {
        Navigations {
            events,
            frames: HashMap::new(),
            latest: HashMap::new(),
            answered: HashSet::new(),
            ended: Vec::new(),
            aborted: Vec::new(),
            over: Vec::new(),
            redirected: HashMap::new(),
            led: HashMap::new(),
            began: HashMap::new(),
            under_way: HashMap::new(),
            may_begin: HashMap::new(),
        }
    }

    /// Waits until the latest navigation of the context, or of a frame in
    /// it, ended without a page. Cancel-safe.
    pub(crate) async fn stayed(&mut self, page: &str) -> Stayed {
        loop {
            // A navigation that another replaced fails as that one starts,
            // so all there is to know is read before saying that none came.
            let event = match self.events.try_recv() {
                Ok(event) => event,
                Err(_) => {
                    let over = |s: &Stayed| self.page_of(&s.contexts[0]) == page;
                    if let Some(at) = self.over.iter().rposition(over) {
                        return self.over.remove(at);
                    }
                    self.no_download_began();
                    let ours = |(of, _): &(String, String)| self.page_of(of) == page;
                    if let Some(at) = self.ended.iter().rposition(ours) {
                        let (of, url) = self.ended.remove(at);
                        return Stayed {
                            contexts: self.waiting(&of),
                            url,
                            download: false,
                        };
                    }
                    let until = self.aborted.iter().map(|(.., until)| *until).min();
                    let waited = async {
                        match until {
                            Some(until) => tokio::time::sleep_until(until).await,
                            None => std::future::pending().await,
                        }
                    };
                    tokio::select! {
                        event = self.events.recv() => match event {
                            Some(event) => event,
                            // The connection closed; the probe's queue says so.
                            None => std::future::pending().await,
                        },
                        () = waited => continue,
                    }
                }
            };
            self.read(&event);
        }
    }

    /// The tab that a context is in, or is.
    fn page_of<'a>(&'a self, mut context: &'a str) -> &'a str {
        while let Some(parent) = self.frames.get(context) {
            context = parent;
        }
        context
    }

    /// Whether the context has set off for a page and has not been said to
    /// stay. One that is there counts too.
    pub(crate) fn sets_off(&mut self, context: &str) -> bool {
        while let Ok(event) = self.events.try_recv() {
            self.read(&event);
        }
        let latest = self.latest.get(context);
        latest.is_some_and(|(_, url)| url != "about:blank")
    }

    /// Whether a file from this tab is on its way. Its page cannot wait for
    /// one: the browser closes the tab as the file comes in place of a page.
    /// `closed` says that it has, so that one may yet begin.
    pub(crate) fn file_comes(&mut self, tab: &str, closed: bool) -> bool {
        while let Ok(event) = self.events.try_recv() {
            self.read(&event);
        }
        let now = Instant::now();
        let begins = |(_, until): &(String, Instant)| closed && *until > now;
        let failed =
            |(of, .., until): &(String, String, String, Instant)| of == tab && *until > now;
        self.under_way.values().any(|from| from == tab)
            || self.aborted.iter().any(failed)
            || self.may_begin.get(tab).is_some_and(begins)
    }

    /// Notes that an answer came for the page that the context set off for.
    fn answer_came(&mut self, event: &BidiEvent, context: &str) {
        let Some((_, url)) = self.latest.get(context) else {
            return;
        };
        let within = match is_attached(event) || !is_shown(event) {
            true => FILE_BEGINS_WITHIN,
            false => DOWNLOAD_BEGINS_WITHIN,
        };
        let may_begin = (url.clone(), Instant::now() + within);
        self.may_begin.insert(context.to_owned(), may_begin);
    }

    /// Ends the navigations that no download has begun for in time.
    fn no_download_began(&mut self) {
        let now = Instant::now();
        let ended = &mut self.ended;
        self.aborted.retain(|(context, _, url, until)| {
            let waits = *until > now;
            if !waits {
                ended.push((context.clone(), url.clone()));
            }
            waits
        });
    }

    /// The contexts whose pages wait for a navigation of `context`.
    fn waiting(&self, context: &str) -> Vec<String> {
        let around = self.frames.get(context).cloned();
        std::iter::once(context.to_owned()).chain(around).collect()
    }

    /// Tells the document that asked for `url`, and the one a frame that did is
    /// in, that it is over.
    fn over(&mut self, context: &str, url: &str, download: bool) {
        self.over.push(Stayed {
            contexts: self.waiting(context),
            url: url.to_owned(),
            download,
        });
    }

    /// The URL that a request of Firefox's was first for, before redirects.
    fn first_url(&mut self, event: &BidiEvent, url: &str) -> String {
        let request = event.params["request"]["request"].as_str();
        let request = request.unwrap_or_default();
        let first = self.redirected.remove(request);
        let status = event.params["response"]["status"].as_u64();
        if matches!(status, Some(300..=399)) {
            let first = first.unwrap_or_else(|| url.to_owned());
            self.redirected.insert(request.to_owned(), first.clone());
            return first;
        }
        let Some(first) = first else {
            self.led.remove(url);
            return url.to_owned();
        };
        self.led.insert(url.to_owned(), first.clone());
        first
    }

    /// Notes the URL that the page set off for, if a redirect led to another.
    fn download_began(&mut self, event: &BidiEvent, context: &str) {
        let url = event.params["url"].as_str().unwrap_or_default();
        let mut set_off = self.led.remove(url);
        if let Some(id) = event.params["navigation"].as_str() {
            // Chrome says first that the navigation failed.
            if let Some(at) = self.aborted.iter().position(|(_, a, ..)| a == id) {
                set_off = Some(self.aborted.remove(at).2);
            }
            if self.latest.get(context).is_some_and(|(l, _)| l == id) {
                self.latest.remove(context);
            }
        }
        // The browser takes one that was for a new tab as its opener's.
        let asked = set_off.as_deref().unwrap_or(url);
        let others = self.may_begin.iter().filter(|(of, (to, _))| {
            *of != context && to == asked && !self.frames.contains_key(*of)
        });
        let from = match others.max_by_key(|(_, (_, until))| *until) {
            Some((tab, _)) => tab.clone(),
            None => self.page_of(context).to_owned(),
        };
        self.may_begin.remove(&from);
        self.under_way.insert(download_of(event).to_owned(), from);
        if let Some(set_off) = set_off {
            self.began.insert(download_of(event).to_owned(), set_off);
        }
    }

    fn read(&mut self, event: &BidiEvent) {
        if let Some((frame, parent)) = frame_made(event) {
            self.frames.insert(frame.to_owned(), parent.to_owned());
            return;
        }
        let Some(context) = event.params["context"].as_str() else {
            return;
        };
        if event.method == DOWNLOAD_BEGAN {
            self.download_began(event, context);
            return;
        }
        if event.method == DOWNLOAD_ENDED {
            let url = event.params["url"].as_str().unwrap_or_default();
            let began = self.began.remove(download_of(event));
            self.under_way.remove(download_of(event));
            self.over(context, began.as_deref().unwrap_or(url), true);
            return;
        }
        let Some(id) = event.params["navigation"].as_str() else {
            return;
        };
        // Firefox gives a download's request, and that of a navigation like
        // the last one, the id of an earlier navigation: go by its URL.
        if let Some(url) = event.params["request"]["url"].as_str() {
            let first = self.first_url(event, url);
            if brings_no_page(event) {
                self.over(context, &first, false);
                if self.latest.get(context).is_some_and(|(l, _)| l == id) {
                    self.latest.remove(context);
                }
            } else if event.method == ANSWERED
                && is_a_file(event, self.frames.contains_key(context))
                && self.latest.get(context).is_some_and(|(l, _)| l == id)
            {
                self.answered.insert(context.to_owned());
                self.answer_came(event, context);
            }
            return;
        }
        if event.method == STARTED {
            let url = event.params["url"].as_str().unwrap_or_default();
            let latest = (id.to_owned(), url.to_owned());
            self.latest.insert(context.to_owned(), latest);
            self.answered.remove(context);
            self.may_begin.remove(context);
            self.ended.retain(|(of, _)| of != context);
            self.aborted.retain(|(of, ..)| of != context);
        } else if brings_no_page(event)
            && self
                .latest
                .get(context)
                .is_some_and(|(latest, _)| latest == id)
        {
            let Some((id, url)) = self.latest.remove(context) else {
                return;
            };
            if event.method == "browsingContext.navigationFailed" {
                let within = match self.answered.remove(context) {
                    true => FILE_BEGINS_WITHIN,
                    false => DOWNLOAD_BEGINS_WITHIN,
                };
                let until = Instant::now() + within;
                self.aborted.push((context.to_owned(), id, url, until));
            } else {
                self.ended.push((context.to_owned(), url));
            }
        }
    }
}

/// Which download an event is of.
pub(crate) fn download_of(event: &BidiEvent) -> &str {
    // An older browser has no id for one.
    let id = event.params["download"].as_str();
    id.or(event.params["url"].as_str()).unwrap_or_default()
}

/// Whether an answer that brought no page was a file: it has content, and is
/// not a page that may not be shown in the frame (`in_frame`) it came for.
fn is_a_file(event: &BidiEvent, in_frame: bool) -> bool {
    let has = |name: &str| has_header(event, name, "");
    let guarded = in_frame && (has("x-frame-options") || has("content-security-policy"));
    matches!(event.params["response"]["status"].as_u64(), Some(200..=299))
        && (!guarded || is_attached(event))
}

/// Whether an answer says that it is a file to keep, not a page.
fn is_attached(event: &BidiEvent) -> bool {
    has_header(event, "content-disposition", "attachment")
}

/// Whether an answer is of a kind that browsers show, or does not say.
fn is_shown(event: &BidiEvent) -> bool {
    let shown = [
        "text/html",
        "text/plain",
        "text/css",
        "text/javascript",
        "text/xml",
        "application/xhtml",
        "application/xml",
        "application/json",
        "application/javascript",
        "application/pdf",
        "image/",
        "audio/",
        "video/",
    ];
    let has = |kind: &str| has_header(event, "content-type", kind);
    !has("") || shown.into_iter().any(has)
}

/// Whether an answer has a header whose value starts with `value`.
fn has_header(event: &BidiEvent, name: &str, value: &str) -> bool {
    let headers = event.params["response"]["headers"].as_array();
    headers.into_iter().flatten().any(|h| {
        let is = h["name"]
            .as_str()
            .is_some_and(|n| n.eq_ignore_ascii_case(name));
        let said = h["value"]["value"].as_str().unwrap_or_default();
        is && said.trim_start().to_ascii_lowercase().starts_with(value)
    })
}

/// Whether an event of a navigation, not its start, says it brings no page.
pub(crate) fn brings_no_page(event: &BidiEvent) -> bool {
    match event.method.as_str() {
        // When a second navigation replaces the first, Firefox reports the
        // first one's request as aborted, under the second one's id.
        "network.fetchError" => return event.params["errorText"] != "NS_BINDING_ABORTED",
        ANSWERED => {}
        _ => return true,
    }
    let response = &event.params["response"];
    let status = response["status"].as_u64();
    if matches!(status, Some(204 | 205)) {
        return true;
    }
    // Firefox says nothing more once a redirect hands over to another
    // program, such as `mailto:`.
    let redirects = matches!(status, Some(300..=399));
    let headers = response["headers"].as_array().into_iter().flatten();
    let is_location = |name: &str| name.eq_ignore_ascii_case("location");
    redirects
        && headers
            .filter(|h| h["name"].as_str().is_some_and(is_location))
            .filter_map(|h| h["value"]["value"].as_str())
            .any(leaves_the_browser)
}

/// Whether a redirect's target is an absolute URL the browser hands to
/// another program. A relative one stays on the server.
fn leaves_the_browser(location: &str) -> bool {
    let Some((scheme, _)) = location.trim().split_once(':') else {
        return false;
    };
    let is_scheme = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
    is_scheme && !["http", "https"].contains(&scheme.to_ascii_lowercase().as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn event(method: &str, id: &str, more: Value) -> BidiEvent {
        let mut params = json!({"context": "tab", "navigation": id});
        if let (Value::Object(p), Value::Object(more)) = (&mut params, more) {
            p.extend(more);
        }
        BidiEvent {
            method: method.into(),
            params,
        }
    }

    /// What `stayed` says after these events, or `None` if it goes on
    /// waiting.
    async fn after(events: Vec<BidiEvent>) -> Option<String> {
        let stayed = stayed(events).await?;
        assert_eq!(stayed.contexts, ["tab"]);
        Some(stayed.url)
    }

    async fn stayed(events: Vec<BidiEvent>) -> Option<Stayed> {
        let (tx, rx) = mpsc::unbounded_channel();
        for event in events {
            tx.send(event).unwrap();
        }
        let mut navigations = Navigations::reading(rx);
        tokio::time::timeout(DOWNLOAD_BEGINS_WITHIN * 2, navigations.stayed("tab"))
            .await
            .ok()
    }

    fn started(id: &str, url: &str) -> BidiEvent {
        event("browsingContext.navigationStarted", id, json!({"url": url}))
    }

    fn failed(id: &str) -> BidiEvent {
        event("browsingContext.navigationFailed", id, json!({}))
    }

    /// The same event, of another context.
    fn of(context: &str, mut event: BidiEvent) -> BidiEvent {
        event.params["context"] = json!(context);
        event
    }

    fn made(frame: &str, parent: Option<&str>) -> BidiEvent {
        BidiEvent {
            method: CONTEXT_CREATED.into(),
            params: json!({"context": frame, "parent": parent}),
        }
    }

    #[test]
    fn a_page_keeps_no_other_tabs_events() {
        let response = || event("network.responseStarted", "1", json!({}));
        let keeps = about(BrowserKind::Firefox, "tab");
        assert!(keeps(&response()));
        assert!(!keeps(&of("another", response())));
        let failed = event("network.fetchError", "1", json!({}));
        assert!(keeps(&failed) && !about(BrowserKind::Chrome, "tab")(&failed));
        // Its frames' are its own, once the browser has told of them.
        assert!(!keeps(&of("frame", response())));
        assert!(keeps(&made("frame", Some("tab"))) && keeps(&made("inner", Some("frame"))));
        assert!(keeps(&of("frame", response())) && keeps(&of("inner", response())));
        assert!(!keeps(&made("another", None)));
        assert!(!keeps(&made("theirs", Some("another"))));
        assert!(!keeps(&of("theirs", response())));
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_navigation_names_the_url_it_started_for() {
        let url = after(vec![started("1", "http://a.test/x"), failed("1")]).await;
        assert_eq!(url.as_deref(), Some("http://a.test/x"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_navigation_another_replaced_says_nothing() {
        let replaced = vec![started("1", "/x"), failed("1"), started("2", "/x")];
        assert_eq!(after(replaced).await, None);
        let replaced = vec![started("1", "/x"), started("2", "/x"), failed("1")];
        assert_eq!(after(replaced).await, None);
    }

    #[tokio::test(start_paused = true)]
    async fn only_no_content_or_a_redirect_out_of_the_browser_brings_no_page() {
        let response = |status: u64, location: &str| {
            let location =
                json!({"name": "Location", "value": {"type": "string", "value": location}});
            event(
                "network.responseStarted",
                "1",
                json!({"response": {"status": status, "headers": [location]}}),
            )
        };
        for (status, location) in [
            (200, "mailto:a@b.test"),
            (302, "http://a.test/"),
            (302, "HTTPS://a.test/"),
            (302, "/at/10:30"),
            (302, "next?at=10:30"),
        ] {
            let events = vec![started("1", "/x"), response(status, location)];
            assert_eq!(after(events).await, None, "{status} {location}");
        }
        for (status, location) in [(204, ""), (205, ""), (302, "mailto:a@b.test")] {
            let events = vec![started("1", "/x"), response(status, location)];
            let url = after(events).await;
            assert_eq!(url.as_deref(), Some("/x"), "{status} {location}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_that_fails_brings_no_page_unless_another_replaced_it() {
        let failed = |why: &str| event("network.fetchError", "1", json!({"errorText": why}));
        let events = vec![started("1", "/x"), failed("NS_ERROR_NET_RESET")];
        assert_eq!(after(events).await.as_deref(), Some("/x"));
        let events = vec![started("1", "/x"), failed("NS_BINDING_ABORTED")];
        assert_eq!(after(events).await, None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_frames_navigation_is_told_to_it_and_to_the_page_it_is_in() {
        let gone = |frame: &str| [of(frame, started("1", "/x")), of(frame, failed("1"))];
        for (frame, parent) in [("frame", "tab"), ("inner", "frame")] {
            let mut events = vec![made("frame", Some("tab")), made("inner", Some("frame"))];
            events.extend(gone(frame));
            let told = Stayed {
                contexts: vec![frame.into(), parent.into()],
                url: "/x".into(),
                download: false,
            };
            assert_eq!(stayed(events).await, Some(told));
        }
        // One in another tab is nothing to this one.
        let mut events = vec![made("theirs", Some("another"))];
        events.extend(gone("theirs"));
        assert_eq!(stayed(events).await, None);
    }

    #[tokio::test(start_paused = true)]
    async fn each_frame_has_a_latest_navigation_of_its_own() {
        let events = vec![
            made("a", Some("tab")),
            made("b", Some("tab")),
            of("a", started("1", "/a")),
            of("b", started("2", "/b")),
            of("a", failed("1")),
        ];
        assert_eq!(stayed(events).await.map(|s| s.url).as_deref(), Some("/a"));
    }

    fn download(what: &str, id: Option<&str>, url: &str) -> BidiEvent {
        event(what, "", json!({"navigation": id, "url": url}))
    }

    #[tokio::test(start_paused = true)]
    async fn a_download_is_over_once_the_browser_has_the_file() {
        // As Chrome tells of a page that turns out to be a file.
        let mut events = vec![started("1", "/file"), failed("1")];
        events.push(download(DOWNLOAD_BEGAN, Some("1"), "/file"));
        assert_eq!(after(events.clone()).await, None);
        events.push(download(DOWNLOAD_ENDED, Some("1"), "/file"));
        assert_eq!(after(events).await.as_deref(), Some("/file"));
        // And of a link that says it downloads.
        let events = [DOWNLOAD_BEGAN, DOWNLOAD_ENDED].map(|what| download(what, None, "/file"));
        assert_eq!(after(events.to_vec()).await.as_deref(), Some("/file"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_redirected_file_is_told_of_by_the_url_the_page_set_off_for() {
        // Chrome's, which names both URLs under one navigation.
        let mut chrome = vec![started("1", "/moved"), failed("1")];
        chrome.extend(
            [DOWNLOAD_BEGAN, DOWNLOAD_ENDED].map(|what| download(what, Some("1"), "/file")),
        );
        assert_eq!(after(chrome).await.as_deref(), Some("/moved"));
        // Firefox's, whose navigation can be an earlier one's.
        let response = |url: &str, status: u64| {
            let request = json!({"request": "7", "url": url});
            let more = json!({"request": request, "response": {"status": status}});
            event("network.responseStarted", "0", more)
        };
        let mut firefox = vec![response("/moved", 302), response("/file", 200)];
        firefox.extend(
            [DOWNLOAD_BEGAN, DOWNLOAD_ENDED].map(|what| download(what, Some("0"), "/file")),
        );
        assert_eq!(after(firefox).await.as_deref(), Some("/moved"));
        // One that brings nothing, though no navigation is known to have begun.
        let nothing = vec![response("/nothing", 204)];
        assert_eq!(after(nothing).await.as_deref(), Some("/nothing"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_navigation_waits_a_moment_for_a_download_to_begin() {
        let (tx, rx) = mpsc::unbounded_channel();
        for event in [started("1", "/nothing"), failed("1")] {
            tx.send(event).unwrap();
        }
        let mut navigations = Navigations::reading(rx);
        let from = Instant::now();
        let stayed = navigations.stayed("tab").await;
        assert_eq!(stayed.url, "/nothing");
        assert!(from.elapsed() >= DOWNLOAD_BEGINS_WITHIN);
    }

    /// What `stayed` says of a navigation that Chrome said had failed after an
    /// answer with `status`, when a download begins for it `later`.
    async fn begun_after(later: Duration, status: u64) -> Stayed {
        let (tx, rx) = mpsc::unbounded_channel();
        let request = json!({"request": "7", "url": "/file"});
        let answer = json!({"request": request, "response": {"status": status}});
        let answer = event("network.responseStarted", "1", answer);
        for event in [started("1", "/file"), answer, failed("1")] {
            tx.send(event).unwrap();
        }
        let mut navigations = Navigations::reading(rx);
        let begins = async {
            tokio::time::sleep(later).await;
            for what in [DOWNLOAD_BEGAN, DOWNLOAD_ENDED] {
                let _ = tx.send(download(what, Some("1"), "/file"));
            }
            std::future::pending::<()>().await;
        };
        tokio::select! {
            stayed = navigations.stayed("tab") => stayed,
            () = begins => unreachable!(),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_file_that_has_come_is_waited_for_on_a_slow_machine() {
        assert!(begun_after(Duration::from_secs(2), 200).await.download);
        // Nothing comes of an answer without content, and it is over at once.
        let from = Instant::now();
        assert!(!begun_after(Duration::from_secs(2), 204).await.download);
        assert_eq!(from.elapsed(), Duration::ZERO);
    }

    #[test]
    fn a_page_that_a_frame_may_not_show_is_no_file() {
        let answer = |headers: &[(&str, &str)]| {
            let headers: Vec<Value> = headers
                .iter()
                .map(|(name, value)| json!({"name": name, "value": {"value": value}}))
                .collect();
            let response = json!({"response": {"status": 200, "headers": headers}});
            event(ANSWERED, "1", response)
        };
        let (denied, file) = (
            ("X-Frame-Options", "DENY"),
            ("Content-Disposition", "Attachment; filename=a.csv"),
        );
        assert!(is_a_file(&answer(&[]), true));
        assert!(!is_a_file(&answer(&[denied]), true));
        assert!(is_a_file(&answer(&[denied]), false));
        assert!(is_a_file(&answer(&[denied, file]), true));
    }

    #[test]
    fn chrome_tells_that_an_answer_came() {
        assert!(events(BrowserKind::Chrome).contains(&"network.responseStarted"));
    }

    /// Both browsers go on in the opener with what was for a new tab.
    #[tokio::test(start_paused = true)]
    async fn a_file_for_a_tab_that_closed_is_on_its_way_until_it_is_there() {
        let (tx, events) = mpsc::unbounded_channel();
        let mut navigations = Navigations::reading(events);
        let url = "http://shop.test/file";
        let answer = |headers: Value| {
            let more = json!({
                "request": {"request": "r", "url": url},
                "response": {"status": 200, "headers": headers},
            });
            of("tab", event(ANSWERED, "1", more))
        };
        let header = |name: &str, value: &str| json!([{"name": name, "value": {"value": value}}]);
        let attached = header("Content-Disposition", "attachment");

        tx.send(of("tab", started("1", url))).unwrap();
        assert!(!navigations.file_comes("tab", true), "no answer");
        tx.send(answer(json!([]))).unwrap();
        assert!(!navigations.file_comes("tab", false), "a page can come");
        assert!(navigations.file_comes("tab", true));
        tokio::time::advance(DOWNLOAD_BEGINS_WITHIN).await;
        assert!(!navigations.file_comes("tab", true), "it was a page");

        // Chrome says that no page came for it.
        tx.send(answer(json!([]))).unwrap();
        tx.send(of("tab", failed("1"))).unwrap();
        tokio::time::advance(DOWNLOAD_BEGINS_WITHIN).await;
        assert!(navigations.file_comes("tab", false));

        tx.send(of("tab", started("1", url))).unwrap();
        tx.send(answer(header("content-type", "application/zip")))
            .unwrap();
        tokio::time::advance(DOWNLOAD_BEGINS_WITHIN).await;
        assert!(navigations.file_comes("tab", true), "no page is a zip");

        tx.send(answer(attached)).unwrap();
        tokio::time::advance(DOWNLOAD_BEGINS_WITHIN).await;
        assert!(navigations.file_comes("tab", true), "a slow machine");
        tx.send(of("tab", failed("1"))).unwrap();
        tx.send(started("1", url)).unwrap();
        tx.send(download(DOWNLOAD_BEGAN, Some("1"), url)).unwrap();
        tokio::time::advance(FILE_BEGINS_WITHIN).await;
        assert!(navigations.file_comes("tab", false), "it is under way");
        tx.send(download(DOWNLOAD_ENDED, Some("1"), url)).unwrap();
        assert!(!navigations.file_comes("tab", true));
    }
}
