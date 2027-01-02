//! The tabs of a session, and which of them is in front (`spec/platforms.md`,
//! "Tabs"): the one the app opened last, until it closes.

use serde_json::Value;
use tokio::sync::mpsc;

use crate::{
    bidi::{BidiClient, BidiEvent},
    browser::{user_context_of, CONTEXT_CREATED},
    stand_in::StandIns,
};

/// The event that says a tab, a window or a frame is gone.
pub(crate) const CONTEXT_DESTROYED: &str = "browsingContext.contextDestroyed";

/// The tab in front, and those it was opened from.
#[derive(Debug)]
pub(crate) struct Tabs {
    events: tokio::sync::Mutex<mpsc::UnboundedReceiver<BidiEvent>>,
    state: std::sync::Mutex<State>,
    stand_ins: Option<StandIns>,
}

#[derive(Debug, Default)]
struct State {
    front: String,
    /// The tabs behind it, the app's first one first, each opened from the
    /// one before.
    behind: Vec<Behind>,
    /// Those opened since, which have not come to the front.
    opened: Vec<String>,
    /// Those that never came to the front, as another opened after them.
    aside: Vec<String>,
    /// Those whose first page ran scripts before the probe came.
    unwatched: Vec<String>,
    /// Those that have closed since this was last asked for.
    gone: Vec<String>,
    /// The tab that closed last while it was in front.
    closed: Option<String>,
    /// The one in front has come back, and not been heard to since: what it
    /// said before is still to be read.
    came_back: bool,
}

/// A tab behind the one in front.
#[derive(Debug)]
pub(crate) struct Behind {
    pub(crate) context: String,
    /// How many entries its history had before the app's first page.
    pub(crate) history_before: u64,
}

/// What happened to the tabs.
#[derive(Debug, PartialEq)]
pub(crate) enum News {
    /// The page or frame `by` opened one.
    Opened { by: Option<String> },
    /// The one in front has gone.
    FrontGone,
}

impl Tabs {
    /// The tabs of a user context, whose events are to be asked for.
    pub(crate) fn of(bidi: &BidiClient, user_context: &str) -> Self {
        let user_context = user_context.to_owned();
        let events = bidi.events_where(move |e| {
            [CONTEXT_CREATED, CONTEXT_DESTROYED].contains(&e.method.as_str())
                && e.params["parent"].is_null()
                && user_context_of(&e.params) == user_context
        });
        Tabs {
            events: tokio::sync::Mutex::new(events),
            state: std::sync::Mutex::default(),
            stand_ins: None,
        }
    }

    /// Has the first page of a tab without an opener wait for the preload
    /// scripts: see [`StandIns`].
    pub(crate) fn with_stand_ins(mut self, bidi: &BidiClient, user_context: &str) -> Self {
        self.stand_ins = Some(StandIns::of(bidi, user_context));
        self
    }

    /// Whether what a tab shows is Spul's, and its page is on its way.
    pub(crate) fn awaits_page(&self, context: &str) -> bool {
        let stand_ins = self.stand_ins.as_ref();
        stand_ins.is_some_and(|s| s.stands_in(context))
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The tab in front.
    pub(crate) fn front(&self) -> String {
        self.state().front.clone()
    }

    /// Notes that the first page of a tab ran scripts before the probe came.
    pub(crate) fn arrived_unwatched(&self, context: &str) {
        self.state().unwatched.push(context.to_owned());
    }

    pub(crate) fn came_unwatched(&self, context: &str) -> bool {
        self.state().unwatched.iter().any(|c| c == context)
    }

    /// Names the session's first tab.
    pub(crate) fn starts_at(&self, context: &str) {
        self.state().front = context.to_owned();
    }

    /// The next thing that happens to the tabs. Cancel-safe.
    pub(crate) async fn news(&self) -> News {
        let mut events = self.events.lock().await;
        loop {
            match events.recv().await {
                Some(event) => {
                    if let Some(news) = self.state().read(&event) {
                        return news;
                    }
                }
                // The connection closed; the probe's queue says so.
                None => std::future::pending().await,
            }
        }
    }

    /// What has happened to them that no one has read.
    pub(crate) async fn news_so_far(&self) -> Vec<News> {
        let mut events = self.events.lock().await;
        let mut news = Vec::new();
        while let Ok(event) = events.try_recv() {
            news.extend(self.state().read(&event));
        }
        news
    }

    /// Brings the tab the app opened last to the front, and says whether there
    /// was one. `history_before` is that of the tab it was opened from.
    pub(crate) fn bring_opened(&self, history_before: u64) -> bool {
        let mut state = self.state();
        let Some(opened) = state.opened.pop() else {
            return false;
        };
        let passed_over = std::mem::take(&mut state.opened);
        state.aside.extend(passed_over);
        let context = std::mem::replace(&mut state.front, opened);
        state.came_back = false;
        state.behind.push(Behind {
            context,
            history_before,
        });
        true
    }

    /// Whether there is a tab to go back to.
    pub(crate) fn any_behind(&self) -> bool {
        !self.state().behind.is_empty()
    }

    /// Brings the tab that the one in front was opened from to the front
    /// again. `None`, with nothing done, if there is none.
    pub(crate) fn go_back(&self) -> Option<Behind> {
        let mut state = self.state();
        let behind = state.behind.pop()?;
        let gone = std::mem::replace(&mut state.front, behind.context.clone());
        state.closed = Some(gone);
        state.came_back = true;
        Some(behind)
    }

    /// The tabs that have closed since this was last asked.
    pub(crate) fn take_gone(&self) -> Vec<String> {
        std::mem::take(&mut self.state().gone)
    }

    /// Every tab but the one in front.
    pub(crate) fn others(&self) -> Vec<String> {
        let state = self.state();
        let behind = state.behind.iter().map(|b| &b.context);
        let others = behind.chain(&state.opened).chain(&state.aside);
        others.cloned().collect()
    }

    /// Whether what this probe message says goes for the session. How a page
    /// behind the one in front stands does not; what it logs does. An input
    /// that closed its own tab was marked there.
    pub(crate) fn hears(&self, source: &Value, message: &Value) -> bool {
        let kind = message["type"].as_str();
        if !matches!(kind, Some("busy" | "idle" | "version" | "tree.diff")) {
            return true;
        }
        let mut state = self.state();
        let Some(from) = source["context"].as_str() else {
            return true;
        };
        let only = |reason: &str| message["reasons"] == serde_json::json!([reason]);
        if from != state.front {
            return state.closed.as_deref() == Some(from) && only("input");
        }
        // Its mark, or another page's.
        state.came_back &= !only("lifecycle") && !only("load");
        !state.came_back
    }
}

impl State {
    fn read(&mut self, event: &BidiEvent) -> Option<News> {
        let context = event.params["context"].as_str()?;
        if event.method == CONTEXT_CREATED {
            // The session's first tab, or one it knows.
            let by = event.params["originalOpener"].as_str();
            if self.front.is_empty() || self.front == context || by.is_none() {
                return None;
            }
            self.opened.push(context.to_owned());
            return Some(News::Opened {
                by: by.map(str::to_owned),
            });
        }
        self.gone.push(context.to_owned());
        self.opened.retain(|c| c != context);
        self.aside.retain(|c| c != context);
        self.behind.retain(|b| b.context != context);
        (self.front == context).then_some(News::FrontGone)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn event(method: &str, context: &str, opener: Option<&str>) -> BidiEvent {
        BidiEvent {
            method: method.into(),
            params: json!({"context": context, "parent": null, "originalOpener": opener}),
        }
    }

    fn tabs() -> Tabs {
        let (_, events) = mpsc::unbounded_channel();
        let tabs = Tabs {
            events: tokio::sync::Mutex::new(events),
            state: std::sync::Mutex::default(),
            stand_ins: None,
        };
        tabs.starts_at("one");
        tabs
    }

    fn opens(tabs: &Tabs, context: &str, by: &str) -> Option<News> {
        tabs.state()
            .read(&event(CONTEXT_CREATED, context, Some(by)))
    }

    fn closes(tabs: &Tabs, context: &str) -> Option<News> {
        tabs.state().read(&event(CONTEXT_DESTROYED, context, None))
    }

    #[test]
    fn the_tab_opened_last_is_in_front_until_it_closes() {
        let tabs = tabs();
        assert!(!tabs.bring_opened(1));
        let by = Some("one".to_owned());
        assert_eq!(opens(&tabs, "two", "one"), Some(News::Opened { by }));
        assert_eq!(tabs.front(), "one");
        assert!(tabs.bring_opened(7));
        assert_eq!(tabs.front(), "two");
        assert_eq!(closes(&tabs, "two"), Some(News::FrontGone));
        assert_eq!(tabs.go_back().unwrap().history_before, 7);
        assert_eq!(tabs.front(), "one");
        assert!(tabs.go_back().is_none());
    }

    #[test]
    fn one_that_closes_at_once_never_comes_to_the_front() {
        let tabs = tabs();
        opens(&tabs, "download", "one");
        assert_eq!(closes(&tabs, "download"), None);
        assert!(!tabs.bring_opened(0));
    }

    #[test]
    fn what_a_tab_opened_as_it_closed_comes_next() {
        let tabs = tabs();
        opens(&tabs, "two", "one");
        tabs.bring_opened(0);
        opens(&tabs, "three", "two");
        assert_eq!(closes(&tabs, "two"), Some(News::FrontGone));
        tabs.go_back();
        assert!(tabs.bring_opened(0));
        assert_eq!(tabs.front(), "three");
    }

    #[test]
    fn one_that_another_opened_after_stays_open() {
        let tabs = tabs();
        opens(&tabs, "two", "one");
        opens(&tabs, "three", "one");
        tabs.bring_opened(0);
        assert_eq!(tabs.front(), "three");
        assert_eq!(tabs.others(), ["one", "two"]);
        closes(&tabs, "two");
        assert_eq!(tabs.others(), ["one"]);
    }

    #[test]
    fn one_that_closes_behind_is_not_gone_back_to() {
        let tabs = tabs();
        for (context, by) in [("two", "one"), ("three", "two")] {
            opens(&tabs, context, by);
            tabs.bring_opened(0);
        }
        assert_eq!(closes(&tabs, "two"), None);
        tabs.go_back();
        assert_eq!(tabs.front(), "one");
    }

    #[test]
    fn only_the_tab_in_front_says_how_the_page_stands() {
        let tabs = tabs();
        opens(&tabs, "two", "one");
        tabs.bring_opened(0);
        let from = |context: &str| json!({"context": context, "realm": "r"});
        let idle = json!({"type": "idle", "version": 1});
        assert!(tabs.hears(&from("two"), &idle));
        assert!(!tabs.hears(&from("one"), &idle));
        assert!(tabs.hears(&from("one"), &json!({"type": "log"})));
        tabs.go_back();
        assert!(!tabs.hears(&from("one"), &idle), "from before");
        assert!(tabs.hears(
            &from("one"),
            &json!({"type": "busy", "reasons": ["lifecycle"]})
        ));
        assert!(tabs.hears(&from("one"), &idle));
        assert!(tabs.hears(&from("two"), &json!({"type": "busy", "reasons": ["input"]})));
        assert!(!tabs.hears(&from("two"), &json!({"type": "busy", "reasons": ["load"]})));
    }
}
