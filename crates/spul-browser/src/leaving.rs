//! Navigations that bring no page.
//!
//! The idle probe keeps a page busy from the moment it sets off for another
//! one (see "Leaving the page" in `spec/probe.md`), and the page never hears
//! that none is coming: a download, a 204 or a failure. The browser says so
//! in its navigation events, and [`Navigations`] picks those out. A page
//! waits for the frames it adds too, and hears as little of one that gets no
//! page.

use std::{
    collections::{HashMap, HashSet},
    sync::Mutex,
};

use tokio::sync::mpsc;

use crate::{
    bidi::{BidiClient, BidiEvent},
    browser::{BrowserKind, CONTEXT_CREATED},
};

/// The event that says a page set off.
pub(crate) const STARTED: &str = "browsingContext.navigationStarted";

/// The events that say a page set off, or that it is staying.
///
/// Chrome reports `navigationFailed` whenever no page comes. Firefox reports
/// a download, and tells of the rest only in its network events.
pub(crate) fn events(kind: BrowserKind) -> &'static [&'static str] {
    match kind {
        BrowserKind::Chrome | BrowserKind::Edge => &[
            STARTED,
            "browsingContext.navigationFailed",
            "browsingContext.navigationAborted",
        ],
        BrowserKind::Firefox => &[
            STARTED,
            "browsingContext.navigationFailed",
            "browsingContext.downloadWillBegin",
            "network.responseStarted",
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
    /// Those that ended without a page, as `(context, url)`.
    ended: Vec<(String, String)>,
}

/// A navigation that brought no page.
#[derive(Debug, PartialEq)]
pub(crate) struct Stayed {
    /// The contexts whose pages wait for it: the one that set off, and the
    /// one it is in if it is a frame.
    pub(crate) contexts: Vec<String>,
    pub(crate) url: String,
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
            ended: Vec::new(),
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
                    let ours = |(of, _): &(String, String)| self.page_of(of) == page;
                    if let Some(at) = self.ended.iter().rposition(ours) {
                        let (of, url) = self.ended.remove(at);
                        let around = self.frames.get(&of).cloned();
                        let contexts = std::iter::once(of).chain(around).collect();
                        return Stayed { contexts, url };
                    }
                    match self.events.recv().await {
                        Some(event) => event,
                        // The connection closed; the probe's queue says so.
                        None => std::future::pending().await,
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

    fn read(&mut self, event: &BidiEvent) {
        if let Some((frame, parent)) = frame_made(event) {
            self.frames.insert(frame.to_owned(), parent.to_owned());
            return;
        }
        let Some(context) = event.params["context"].as_str() else {
            return;
        };
        let Some(id) = event.params["navigation"].as_str() else {
            return;
        };
        if event.method == STARTED {
            let url = event.params["url"].as_str().unwrap_or_default();
            let latest = (id.to_owned(), url.to_owned());
            self.latest.insert(context.to_owned(), latest);
            self.ended.retain(|(of, _)| of != context);
        } else if brings_no_page(event)
            && self
                .latest
                .get(context)
                .is_some_and(|(latest, _)| latest == id)
        {
            let ended = self.latest.remove(context);
            self.ended
                .extend(ended.map(|(_, url)| (context.to_owned(), url)));
        }
    }
}

/// Whether an event of a navigation, not its start, says it brings no page.
pub(crate) fn brings_no_page(event: &BidiEvent) -> bool {
    match event.method.as_str() {
        // When a second navigation replaces the first, Firefox reports the
        // first one's request as aborted, under the second one's id.
        "network.fetchError" => return event.params["errorText"] != "NS_BINDING_ABORTED",
        "network.responseStarted" => {}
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
        tokio::time::timeout(
            std::time::Duration::from_millis(20),
            navigations.stayed("tab"),
        )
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
        assert!(!about(BrowserKind::Chrome, "tab")(&response()));
        // Its frames' are its own, once the browser has told of them.
        assert!(!keeps(&of("frame", response())));
        assert!(keeps(&made("frame", Some("tab"))) && keeps(&made("inner", Some("frame"))));
        assert!(keeps(&of("frame", response())) && keeps(&of("inner", response())));
        assert!(!keeps(&made("another", None)));
        assert!(!keeps(&made("theirs", Some("another"))));
        assert!(!keeps(&of("theirs", response())));
    }

    #[tokio::test]
    async fn a_failed_navigation_names_the_url_it_started_for() {
        let url = after(vec![started("1", "http://a.test/x"), failed("1")]).await;
        assert_eq!(url.as_deref(), Some("http://a.test/x"));
    }

    #[tokio::test]
    async fn a_navigation_another_replaced_says_nothing() {
        let replaced = vec![started("1", "/x"), failed("1"), started("2", "/x")];
        assert_eq!(after(replaced).await, None);
        let replaced = vec![started("1", "/x"), started("2", "/x"), failed("1")];
        assert_eq!(after(replaced).await, None);
    }

    #[tokio::test]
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

    #[tokio::test]
    async fn a_request_that_fails_brings_no_page_unless_another_replaced_it() {
        let failed = |why: &str| event("network.fetchError", "1", json!({"errorText": why}));
        let events = vec![started("1", "/x"), failed("NS_ERROR_NET_RESET")];
        assert_eq!(after(events).await.as_deref(), Some("/x"));
        let events = vec![started("1", "/x"), failed("NS_BINDING_ABORTED")];
        assert_eq!(after(events).await, None);
    }

    #[tokio::test]
    async fn a_frames_navigation_is_told_to_it_and_to_the_page_it_is_in() {
        let gone = |frame: &str| [of(frame, started("1", "/x")), of(frame, failed("1"))];
        for (frame, parent) in [("frame", "tab"), ("inner", "frame")] {
            let mut events = vec![made("frame", Some("tab")), made("inner", Some("frame"))];
            events.extend(gone(frame));
            let told = Stayed {
                contexts: vec![frame.into(), parent.into()],
                url: "/x".into(),
            };
            assert_eq!(stayed(events).await, Some(told));
        }
        // One in another tab is nothing to this one.
        let mut events = vec![made("theirs", Some("another"))];
        events.extend(gone("theirs"));
        assert_eq!(stayed(events).await, None);
    }

    #[tokio::test]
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
}
