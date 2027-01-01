//! A page in front of a slice (`spec/services.md`): the two settle as one
//! and run on one clock.
//!
//! A page is busy while a request of its waits for an answer. When the
//! service it asked waits for the virtual clock, no answer comes until the
//! clock moves, so the page has settled as far as it can: [`Front`] tells
//! the settle it is idle then. The probe goes on saying what it waits for,
//! so the next settle finds out the same way.
//!
//! A page on its way to the next one is the exception. Until the answer
//! comes, Chrome runs no script in its tab, so nothing can be asked of it and
//! no clock in it moved. Whoever waits for it moves the clock of the services
//! until they answer ([`Beside::awaits_next_page`]).

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::Value;
use spul_act::{ActResult, Beside};
use spul_browser::{record::Recorder, BrowserSession};
use spul_protocol::{
    protocol::{Error, ErrorKind, ProbeMessage},
    tool::{ToolError, ToolResult},
};
use spul_world::{network::Holder, services::OpenCall};

use crate::{
    quiet,
    slice::{self, Standing},
};

/// How long a page may say nothing new before the answers it waits for are
/// taken to hold up the rest it is busy with (see [`At::HeldUp`]).
const QUIET: Duration = Duration::from_millis(500);

/// What a page is busy with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum At {
    /// Nothing, or something of its own.
    Itself,
    /// Only requests its services have yet to answer.
    Services,
    /// The same, and code or markup that one of those answers may hold up: a
    /// module that needs another, or awaits what it asked for, and a page
    /// that cannot be live before it has run.
    HeldUp,
}

/// A session's page, with the slice it is in front of.
pub(crate) struct Front<'a> {
    /// The page's tab, by the browser's name for it.
    context: &'a str,
    page: &'a dyn BrowserSession,
    slice: Arc<slice::Live>,
    holder: Holder,
    recorder: &'a Recorder,
    seen: Mutex<Seen>,
}

/// What the page's probe said last.
#[derive(Default)]
struct Seen {
    /// Why it is busy; empty when it is not.
    reasons: Vec<String>,
    /// The latest version of its tree.
    version: u64,
    /// When its next soon timer falls due.
    soon_due_ms: Option<f64>,
}

impl<'a> Front<'a> {
    pub(crate) fn new(
        context: &'a str,
        page: &'a dyn BrowserSession,
        slice: Arc<slice::Live>,
        holder: Holder,
        recorder: &'a Recorder,
    ) -> Front<'a> {
        Front {
            context,
            page,
            slice,
            holder,
            recorder,
            seen: Mutex::default(),
        }
    }

    fn note(&self, message: &ProbeMessage) {
        let mut seen = self.seen.lock().expect("seen lock");
        match message {
            ProbeMessage::Busy {
                reasons,
                soon_due_ms,
            } => {
                seen.reasons.clone_from(reasons);
                seen.soon_due_ms = *soon_due_ms;
            }
            ProbeMessage::Idle {
                version,
                soon_due_ms,
            } => {
                seen.reasons.clear();
                seen.version = *version;
                seen.soon_due_ms = *soon_due_ms;
            }
            ProbeMessage::Version { version } => seen.version = *version,
            ProbeMessage::TreeDiff { diff } => seen.version = diff.to_version,
            ProbeMessage::Log { .. }
            | ProbeMessage::ClockEscaped { .. }
            | ProbeMessage::HydrationUnknown { .. } => {}
        }
    }

    /// What the page is busy with. The requests it waits for are those its
    /// services have yet to answer, and those whose answers are `ready` (each
    /// `METHOD url`). There may be more of them than it waits for: the settle
    /// has no part in a background image, say.
    fn at(&self, ready: Vec<String>) -> At {
        let seen = self.seen.lock().expect("seen lock");
        busy_with(
            &seen.reasons,
            self.context,
            self.slice.asked_by_page(),
            ready,
        )
    }

    /// Whether the services settle. That they do not is for the page's own
    /// settle to say, with [`Front::explain`].
    async fn settled(&self) -> ToolResult<bool> {
        match self.slice.settle().await {
            Ok(()) => Ok(true),
            Err(e) if e.data.kind == ErrorKind::NotIdle => Ok(false),
            Err(e) => Err(ToolError::Internal(e.message)),
        }
    }

    /// Whether the tab has asked for its next page and has no answer.
    fn is_asking(&self) -> bool {
        let asked = self.slice.asked_by_page();
        asked
            .iter()
            .any(|c| c.document.as_deref() == Some(self.context))
    }

    /// Names what the services were at when the page did not settle.
    pub(crate) fn explain(&self, mut error: Error) -> Error {
        if let (ErrorKind::NotIdle, Standing::Busy(what)) = (error.data.kind, self.slice.standing())
        {
            let services = format!("; its services were at {}", what.join(", "));
            error.message.push_str(&services);
        }
        error
    }

    /// The idle that stands for what the page last said.
    fn idle(&self) -> ProbeMessage {
        let seen = self.seen.lock().expect("seen lock");
        ProbeMessage::Idle {
            version: seen.version,
            soon_due_ms: seen.soon_due_ms,
        }
    }

    /// Ends once all the page waits for is answers that wait for the clock
    /// (or that a declared poll waits for), and never otherwise. Gives the
    /// idle that stands for, or why Spul lost the services.
    async fn waits(&self) -> ToolResult<ProbeMessage> {
        let gate = self.slice.gate();
        let mut changes = gate.changes();
        loop {
            changes.borrow_and_update();
            let progress = self.holder.progress().notified();
            tokio::pin!(progress);
            progress.as_mut().enable();
            // One the slice has no part in is the page's own to wait for.
            // The page may say what it waits for after some of it has been
            // answered: those answers wait for the ones before them.
            if self.at(self.holder.ready()) != At::Itself && self.settled().await? {
                // What was asked after them has its answer: the page may go
                // on with that, and say so.
                self.holder.let_by().await;
                if changes.has_changed().unwrap_or(false) {
                    continue;
                }
                let settled = !matches!(self.slice.standing(), Standing::Busy(_));
                match self.at(Vec::new()) {
                    At::Services if settled => return Ok(self.idle()),
                    // Whatever the page says starts this wait again. Letting
                    // answers by was progress itself, so only what comes
                    // after it counts.
                    At::HeldUp if settled => tokio::select! {
                        () = quiet::passes(QUIET) => return Ok(self.idle()),
                        Ok(()) = changes.changed() => continue,
                        () = self.holder.progress().notified() => continue,
                    },
                    _ => {}
                }
            }
            tokio::select! {
                changed = changes.changed() => if changed.is_err() {
                    std::future::pending::<()>().await;
                },
                () = progress => {}
            }
        }
    }
}

/// What a page with these busy reasons is at: see [`Front::at`].
/// `tab` is what shows the page.
fn busy_with(reasons: &[String], tab: &str, mut open: Vec<OpenCall>, mut ready: Vec<String>) -> At {
    let (mut requests, mut held_up) = (0, 0);
    // Last, so that a frame's own request is not taken for the next page's.
    let (leaving, others): (Vec<_>, Vec<_>) = reasons.iter().partition(|r| is_leaving(r));
    for reason in others.into_iter().chain(leaving) {
        if is_leaving(reason) {
            let framed = reason.starts_with("frame ");
            let its = |c: &OpenCall| c.document.as_ref().is_some_and(|d| (d != tab) == framed);
            let Some(at) = open.iter().position(its) else {
                return At::Itself;
            };
            open.swap_remove(at);
            requests += 1;
            continue;
        }
        // Its own if it is there, else one a redirect led to.
        let its = |c: &OpenCall| is_for(reason, &c.method, &c.url);
        let at = open.iter().position(its).or_else(|| {
            let led = open.iter().position(|c| c.redirected);
            led.filter(|_| is_request(reason) && !can_be_held_up(reason))
        });
        if let Some(at) = at {
            open.swap_remove(at);
            requests += 1;
            continue;
        }
        let its = |r: &String| r.split_once(' ').is_some_and(|(m, u)| is_for(reason, m, u));
        if let Some(at) = ready.iter().position(its) {
            ready.swap_remove(at);
            requests += 1;
        } else if can_be_held_up(reason) {
            held_up += 1;
        } else {
            return At::Itself;
        }
    }
    // A module says nothing of the ones it needs, whose answers may be what
    // holds it up.
    let others = !open.is_empty() || !ready.is_empty();
    match (requests, held_up) {
        (0, 0) => At::Itself,
        (_, 0) => At::Services,
        (0, _) if !others => At::Itself,
        _ => At::HeldUp,
    }
}

/// Whether a busy reason says that the page, or a frame in it, is on its way to
/// another. It stays as it is until the service it asked has answered.
fn is_leaving(reason: &str) -> bool {
    let reason = reason.trim_start_matches("frame ");
    reason == "navigation" || reason == "leaving"
}

/// Whether a busy reason that is no request of its own may be waiting for
/// one: code that has yet to run, or markup that has yet to be live.
fn can_be_held_up(reason: &str) -> bool {
    let reason = reason.trim_start_matches("frame ");
    reason == "hydration" || reason.starts_with("import ")
}

/// The method and URL of a busy reason that is a request waiting for its
/// response (`probe/web/src/idle.ts`), in the page or in a frame. The URL
/// is as the page wrote it, and a long one of an image or a frame is cut,
/// with `…`.
fn request(reason: &str) -> Option<(&str, &str)> {
    let reason = reason.trim_start_matches("frame ");
    for its in ["image ", "stylesheet ", "iframe "] {
        if let Some(url) = reason.strip_prefix(its) {
            return Some(("GET", url));
        }
    }
    ["fetch ", "xhr ", "import "]
        .iter()
        .find_map(|of| reason.strip_prefix(of))?
        .split_once(' ')
}

fn is_request(reason: &str) -> bool {
    request(reason).is_some()
}

/// Whether a busy reason is the request `made` with a method, for a URL.
fn is_for(reason: &str, made: &str, to: &str) -> bool {
    let Some((method, url)) = request(reason) else {
        return false;
    };
    let url = url.split('#').next().unwrap_or_default();
    // Past the origin: a service has more than one name.
    let path = |url: &str| {
        let after = url.split_once("://").map(|(_, rest)| rest.to_owned());
        after.map(|rest| {
            rest.find('/')
                .map_or("/".into(), |at| rest[at..].to_owned())
        })
    };
    let asked = path(to).unwrap_or_default();
    let same = match (path(url), url.strip_suffix('…')) {
        (Some(_), Some(cut)) => path(cut).is_some_and(|cut| asked.starts_with(&cut)),
        (Some(whole), None) => asked == whole,
        // Relative to a page Spul does not know the place of: the part
        // that goes up from there says nothing.
        (None, _) => asked.ends_with(url.trim_start_matches("../").trim_start_matches("./")),
    };
    method == made && same
}

#[async_trait::async_trait]
impl BrowserSession for Front<'_> {
    async fn navigate(&self, url: &str) -> ToolResult<()> {
        self.page.navigate(url).await
    }
    async fn add_preload_script(&self, source: &str) -> ToolResult<String> {
        self.page.add_preload_script(source).await
    }
    /// A page told to move its clock has the time its services have: what
    /// they answered on the way there may reach it.
    async fn probe_call(&self, command: Value) -> ToolResult<Value> {
        Ok(self.probe_call_from(command).await?.1)
    }
    async fn probe_call_from(&self, command: Value) -> ToolResult<(Option<String>, Value)> {
        let moves = command["type"] == "clock.advance";
        let reply = self.page.probe_call_from(command).await;
        if moves {
            self.holder.resume_responses();
        }
        reply
    }
    async fn probe_snapshot(
        &self,
        frame: Option<&str>,
    ) -> ToolResult<Option<spul_browser::Snapshot>> {
        self.page.probe_snapshot(frame).await
    }
    async fn probe_call_frame(&self, frame: &str, command: Value) -> ToolResult<Option<Value>> {
        self.page.probe_call_frame(frame, command).await
    }
    async fn frame_document(&self, frame: &str) -> ToolResult<Option<String>> {
        self.page.frame_document(frame).await
    }
    async fn remove_preload_script(&self, id: &str) -> ToolResult<()> {
        self.page.remove_preload_script(id).await
    }
    async fn probe_call_documents(&self, command: Value) -> ToolResult<Vec<ToolResult<Value>>> {
        self.page.probe_call_documents(command).await
    }
    async fn probe_call_frames(&self, command: Value) -> ToolResult<Vec<ToolResult<Value>>> {
        self.page.probe_call_frames(command).await
    }
    async fn next_probe_message(&self) -> ToolResult<ProbeMessage> {
        Ok(self.next_probe_message_from().await?.1)
    }
    async fn document(&self) -> ToolResult<Option<String>> {
        self.page.document().await
    }
    async fn next_probe_message_from(&self) -> ToolResult<(Option<String>, ProbeMessage)> {
        tokio::select! {
            biased;
            message = self.page.next_probe_message_from() => {
                let (document, message) = message?;
                self.note(&message);
                Ok((document, message))
            }
            idle = self.waits() => Ok((None, idle?)),
        }
    }
    async fn show(&self) -> ToolResult<bool> {
        self.page.show().await
    }
    async fn language(&self) -> ToolResult<Option<String>> {
        self.page.language().await
    }
    async fn traverse_history(
        &self,
        step: spul_browser::HistoryStep,
    ) -> ToolResult<spul_browser::Traversed> {
        self.page.traverse_history(step).await
    }
    async fn perform_input(&self, actions: Value) -> ToolResult<()> {
        self.page.perform_input(actions).await
    }
    async fn capture_frame(&self) -> ToolResult<Vec<u8>> {
        self.page.capture_frame().await
    }
}

/// The slice, as an advance of the page's clock moves it along.
#[async_trait::async_trait]
impl Beside for Front<'_> {
    async fn settle(&self) -> ActResult<()> {
        self.slice.settle().await?;
        // The clock moves next, or an action is recorded. What the page was
        // answered until now is on the timeline first, at the time it was
        // answered.
        self.holder.delivered().await;
        self.recorder.set_cause(None).await;
        Ok(())
    }
    async fn timers(&self) -> ActResult<(u64, Option<f64>)> {
        self.slice.timers().await
    }
    /// The page is still at the time before, so it hears no answer until it
    /// has moved too.
    async fn step_to(&self, to_ms: f64) -> ActResult<u64> {
        self.holder.hold_responses(true).await;
        self.slice.step_to(to_ms).await
    }
    async fn awaits_next_page(&self) -> ActResult<bool> {
        let leaves = {
            let seen = self.seen.lock().expect("seen lock");
            seen.reasons
                .iter()
                .any(|r| is_leaving(r) && !r.starts_with("frame "))
        };
        Ok(leaves && self.is_asking())
    }
    /// Asks nothing of the page, so it serves while one is being opened.
    async fn until_next_page_waits(&self) -> ActResult<()> {
        let gate = self.slice.gate();
        let mut changes = gate.changes();
        loop {
            changes.borrow_and_update();
            if self.is_asking()
                && self.settled().await?
                && self.is_asking()
                && !matches!(self.slice.standing(), Standing::Busy(_))
            {
                return Ok(());
            }
            if changes.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    }
    async fn step_ahead(&self, to_ms: f64) -> ActResult<u64> {
        self.slice.step_to(to_ms).await
    }
}

impl Drop for Front<'_> {
    /// Whatever became of the advance, the page hears its answers again.
    fn drop(&mut self) {
        self.holder.resume_responses();
        self.slice.clock_rests();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_busy_reason_names_its_request() {
        let slow = "http://shop/a/slow?n=1";
        for reason in [
            "fetch GET /a/slow?n=1",
            "fetch GET http://shop/a/slow?n=1#part",
            "xhr GET http://localhost:4001/a/slow?n=1",
            "fetch GET ../slow?n=1",
            "frame image http://shop/a/slow?n=1",
            "image http://shop/a/sl…",
            "import GET http://shop/a/slow?n=1",
            "stylesheet http://shop/a/slow?n=1",
            "iframe http://shop/a/slow?n=1",
        ] {
            assert!(is_for(reason, "GET", slow), "{reason}");
        }
        for reason in [
            "fetch POST /a/slow?n=1",
            "fetch GET /a/slow",
            "fetch GET http://shop/slow?n=1",
            "read GET /a/slow?n=1",
            "load",
        ] {
            assert!(!is_for(reason, "GET", slow), "{reason}");
        }
    }

    #[test]
    fn a_page_on_its_way_waits_for_the_next_one_and_for_no_other_request() {
        let call = |url: &str, document: Option<&str>| OpenCall {
            request: url.into(),
            from: "browser".into(),
            to: "shop".into(),
            method: "GET".into(),
            url: url.into(),
            periodic: false,
            trace_id: None,
            held: None,
            queued: false,
            redirected: false,
            document: document.map(str::to_owned),
            key: None,
            given_up: false,
        };
        let at = |reasons: &[&str], open: Vec<OpenCall>| {
            let reasons: Vec<_> = reasons.iter().map(|r| r.to_string()).collect();
            busy_with(&reasons, "tab", open, Vec::new())
        };
        let (page, data) = ("http://shop/next", "http://shop/data");
        assert_eq!(
            at(&["navigation"], vec![call(page, Some("tab"))]),
            At::Services
        );
        assert_eq!(at(&["navigation"], vec![call(data, None)]), At::Itself);
        let both = vec![call(data, None), call(page, Some("tab"))];
        let reasons = ["navigation", "fetch GET http://shop/data"];
        assert_eq!(at(&reasons, both.clone()), At::Services);
        assert_eq!(at(&["navigation", "timer"], both), At::Itself);
        let framed = || vec![call(page, Some("frame"))];
        assert_eq!(at(&["navigation"], framed()), At::Itself);
        assert_eq!(at(&["frame navigation"], framed()), At::Services);
        let framed = ["navigation", "iframe http://shop/next"];
        assert_eq!(at(&framed, vec![call(page, Some("tab"))]), At::Itself);
    }

    #[test]
    fn code_and_markup_can_wait_for_a_request_but_nothing_else_can() {
        let at = |reasons: &[&str], ready: &[&str]| {
            let texts = |list: &[&str]| list.iter().map(|r| r.to_string()).collect::<Vec<_>>();
            busy_with(&texts(reasons), "tab", Vec::new(), texts(ready))
        };
        let (page, part) = ("import GET http://shop/page.js", "GET http://shop/part.js");
        let needs = "import GET http://shop/part.js";
        assert_eq!(at(&[], &[]), At::Itself);
        assert_eq!(at(&[needs], &[part]), At::Services);
        assert_eq!(at(&[page, needs], &[part]), At::HeldUp);
        assert_eq!(at(&["frame hydration", needs], &[part]), At::HeldUp);
        // Chrome does not say that the page needs the part.
        assert_eq!(at(&[page], &[part]), At::HeldUp);
        // Nothing it asked for holds it up.
        assert_eq!(at(&[page], &[]), At::Itself);
        assert_eq!(at(&["hydration"], &[]), At::Itself);
        assert_eq!(at(&["timer", needs], &[part]), At::Itself);
    }
}
