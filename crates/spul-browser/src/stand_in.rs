//! A stand-in for the first page of a tab without an opener.
//!
//! In such a tab Chrome (seen up to 162) often runs the page's scripts before
//! the preload scripts, so the probe misses what they set off:
//! <https://issues.chromium.org/issues/601933383>. Its next page is always in
//! time. So where Spul's gate holds the tab's first request, an empty page
//! answers it, and the tab then loads its address again, as a browser's reload
//! button does. That keeps the referrer and the length of the history, and the
//! gate is asked once.
//!
//! What the browser says of the stand-in is left out of what anyone hears.
//!
//! A tab with an opener needs none: its window is there, with the probe in it,
//! before it asks for a page. Nor does a form that posts get one, as loading
//! that again would ask the person; the probe may be late there. Once the bug is
//! fixed in every Chrome that Spul supports, this module can go.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use base64::Engine as _;
use serde_json::{json, Value};

use crate::{
    bidi::{BidiClient, BidiEvent, Correct, Sender},
    browser::{user_context_of, CONTEXT_CREATED, REALM_CREATED},
    leaving::STARTED,
    tabs::CONTEXT_DESTROYED,
};

const LOAD: &str = "browsingContext.load";
const DOWNLOAD: &str = "browsingContext.downloadWillBegin";
const NO_PAGE: &str = "browsingContext.navigationFailed";

/// The events it needs beside those of a session.
pub(crate) const EVENTS: [&str; 2] = [LOAD, DOWNLOAD];

/// Without an icon of its own, the browser would ask for the site's.
const PAGE: &str = "<!doctype html><link rel=icon href=data:,>";

/// Puts stand-ins into the tabs of a user context, until dropped.
pub(crate) struct StandIns {
    tabs: Arc<Mutex<Tabs>>,
    _corrects: Arc<Correct>,
}

impl std::fmt::Debug for StandIns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StandIns")
            .field("tabs", &self.tabs)
            .finish()
    }
}

type Tabs = HashMap<String, Tab>;

#[derive(Debug)]
enum Tab {
    /// It has no window yet, and has asked for nothing.
    New,
    Shows(StandIn),
    /// The page that belongs there is on its way.
    Loads(StandIn),
    /// It got no page from `url`, and stays empty. If that was for a download,
    /// the browser would have closed the tab, had nothing been shown in it.
    Empty {
        url: String,
    },
}

#[derive(Clone, Debug)]
struct StandIn {
    /// What the tab asked for last: a redirect leads on.
    url: String,
    request: Value,
    navigation: Value,
    /// Its window, once the browser has told of it.
    realm: Option<Value>,
}

impl StandIns {
    pub(crate) fn of(bidi: &BidiClient, user_context: &str) -> Self {
        let tabs = Arc::new(Mutex::new(Tabs::new()));
        let (knows, sender) = (tabs.clone(), bidi.sender());
        let user_context = user_context.to_owned();
        let corrects: Arc<Correct> = Arc::new(move |event| {
            let mut tabs = knows.lock().unwrap_or_else(|e| e.into_inner());
            hear(&mut tabs, event, &user_context, &sender)
        });
        bidi.correct(&corrects);
        StandIns {
            tabs,
            _corrects: corrects,
        }
    }

    /// Whether the tab shows a stand-in, and its own page is still to come.
    pub(crate) fn stands_in(&self, tab: &str) -> bool {
        let tabs = self.tabs.lock().unwrap_or_else(|e| e.into_inner());
        matches!(tabs.get(tab), Some(Tab::Shows(_) | Tab::Loads(_)))
    }
}

/// Acts on an event, and says whether others are to hear it.
fn hear(tabs: &mut Tabs, event: &BidiEvent, user_context: &str, browser: &Sender) -> bool {
    let params = &event.params;
    let method = event.method.as_str();
    if method == DOWNLOAD {
        // The page that opened the tab tells of it, once the tab got no page.
        let by_another =
            params["userContext"].is_string() && user_context_of(params) != user_context;
        let emptied = tabs.iter().find_map(|(context, tab)| match tab {
            Tab::Empty { url } if !by_another && params["url"] == *url => Some(context.clone()),
            _ => None,
        });
        if let Some(context) = emptied {
            tabs.remove(&context);
            browser.send_and_forget("browsingContext.close", json!({"context": context}));
        }
        return true;
    }
    let source = &params["source"];
    let context = params["context"].as_str().or(source["context"].as_str());
    let Some(context) = context else { return true };
    if method == CONTEXT_CREATED {
        let opened = params["parent"].is_null() && params["originalOpener"].is_string();
        if opened && user_context_of(params) == user_context {
            tabs.entry(context.to_owned()).or_insert(Tab::New);
        }
        return true;
    }
    let Some(tab) = tabs.get_mut(context) else {
        return true;
    };
    if method == CONTEXT_DESTROYED {
        tabs.remove(context);
        return true;
    }
    match tab {
        Tab::New => {
            if method == REALM_CREATED {
                tabs.remove(context);
                return true;
            }
            let request = &params["request"];
            if method != "network.beforeRequestSent" || !params["navigation"].is_string() {
                return true;
            }
            if params["isBlocked"] != true || request["method"] != "GET" {
                tabs.remove(context);
                return true;
            }
            *tab = Tab::Shows(StandIn {
                url: request["url"].as_str().unwrap_or_default().to_owned(),
                request: request["request"].clone(),
                navigation: params["navigation"].clone(),
                realm: None,
            });
            browser.send_and_forget("network.provideResponse", answer(&request["request"]));
            false
        }
        Tab::Shows(stand_in) => {
            if !stand_in.is_told_of_by(event) {
                return true;
            }
            if method == LOAD {
                *tab = Tab::Loads(stand_in.clone());
                let again = json!({"context": context, "wait": "none"});
                browser.send_and_forget("browsingContext.reload", again);
            } else if method == NO_PAGE {
                // It never came, so the tab is as the browser left it.
                tabs.remove(context);
            }
            false
        }
        Tab::Loads(stand_in) => {
            if stand_in.is_told_of_by(event) {
                return false;
            }
            if method == NO_PAGE {
                // The stand-in is the tab's page from here on, and is heard.
                *tab = Tab::Empty {
                    url: stand_in.url.clone(),
                };
            } else if method == "network.beforeRequestSent" && params["navigation"].is_string() {
                let url = params["request"]["url"].as_str().unwrap_or_default();
                stand_in.url = url.to_owned();
            } else if method == LOAD || method == REALM_CREATED {
                tabs.remove(context);
            }
            true
        }
        Tab::Empty { .. } => {
            if method == STARTED {
                tabs.remove(context);
            }
            true
        }
    }
}

impl StandIn {
    /// Whether an event of its tab is about it. Its window is the first that
    /// the tab tells of.
    fn is_told_of_by(&mut self, event: &BidiEvent) -> bool {
        let params = &event.params;
        if event.method == REALM_CREATED && params["sandbox"].is_null() && self.realm.is_none() {
            self.realm = Some(params["realm"].clone());
            return true;
        }
        let realm = [&params["realm"], &params["source"]["realm"]];
        let its_own = |id: &Value, mine: &Value| id.is_string() && id == mine;
        its_own(&params["navigation"], &self.navigation)
            || its_own(&params["request"]["request"], &self.request)
            || (self.realm.iter()).any(|mine| realm.iter().any(|id| its_own(id, mine)))
    }
}

fn answer(request: &Value) -> Value {
    let header = |name: &str, value: &str| json!({"name": name, "value": {"type": "string", "value": value}});
    let page = base64::engine::general_purpose::STANDARD.encode(PAGE);
    json!({
        "request": request,
        "statusCode": 200,
        "reasonPhrase": "OK",
        "headers": [header("content-type", "text/html"), header("cache-control", "no-store")],
        "body": {"type": "base64", "value": page},
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(method: &str, params: Value) -> BidiEvent {
        let method = method.into();
        BidiEvent { method, params }
    }

    /// What is heard of each event, and whether a stand-in then shows.
    fn after(events: &[BidiEvent]) -> (Vec<bool>, bool) {
        let mut tabs = Tabs::new();
        let hears = |e| hear(&mut tabs, e, "u", &Sender::to_nobody());
        let heard = events.iter().map(hears).collect();
        (heard, matches!(tabs.get("t"), Some(Tab::Shows(_))))
    }

    fn opened() -> BidiEvent {
        let tab =
            json!({"context": "t", "parent": null, "originalOpener": "o", "userContext": "u"});
        event(CONTEXT_CREATED, tab)
    }

    fn asks(method: &str, blocked: bool) -> BidiEvent {
        let request = json!({"request": "r", "method": method, "url": "http://a.test/"});
        let asked =
            json!({"context": "t", "navigation": "n", "isBlocked": blocked, "request": request});
        event("network.beforeRequestSent", asked)
    }

    #[test]
    fn only_a_page_that_the_gate_holds_and_no_window_awaits_gets_a_stand_in() {
        assert_eq!(
            after(&[opened(), asks("GET", true)]),
            (vec![true, false], true)
        );
        assert_eq!(
            after(&[opened(), asks("GET", false)]),
            (vec![true, true], false)
        );
        assert_eq!(
            after(&[opened(), asks("POST", true)]),
            (vec![true, true], false)
        );
        assert_eq!(
            after(&[asks("GET", true)]),
            (vec![true], false),
            "the first tab"
        );
        let window = event(REALM_CREATED, json!({"context": "t", "realm": "w"}));
        let with_opener = [opened(), window, asks("GET", true)];
        assert_eq!(after(&with_opener), (vec![true; 3], false));
    }
}
