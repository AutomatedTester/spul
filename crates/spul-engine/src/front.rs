//! A page in front of a slice (`spec/services.md`): the two settle as one
//! and run on one clock.
//!
//! A page is busy while a request of its waits for an answer. When the
//! service it asked waits for the virtual clock, no answer comes until the
//! clock moves, so the page has settled as far as it can: [`Front`] tells
//! the settle it is idle then. The probe goes on saying what it waits for,
//! so the next settle finds out the same way.

use std::sync::{Arc, Mutex};

use serde_json::Value;
use spul_act::{ActResult, Beside};
use spul_browser::{record::Recorder, BrowserSession};
use spul_protocol::{
    protocol::{Error, ErrorKind, ProbeMessage},
    tool::{ToolError, ToolResult},
};
use spul_world::{network::Holder, services::OpenCall};

use crate::slice::{self, Standing};

/// A session's page, with the slice it is in front of.
pub(crate) struct Front<'a> {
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
        page: &'a dyn BrowserSession,
        slice: Arc<slice::Live>,
        holder: Holder,
        recorder: &'a Recorder,
    ) -> Front<'a> {
        Front {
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

    /// Whether the page is busy, and only with requests its services have
    /// yet to answer, or whose answers are `ready` (each `METHOD url`).
    /// There may be more of those than it waits for: the settle has no part
    /// in a background image, say.
    fn at_services(&self, mut ready: Vec<String>) -> bool {
        let seen = self.seen.lock().expect("seen lock");
        let mut open = self.slice.asked_by_page();
        !seen.reasons.is_empty()
            && seen.reasons.iter().all(|reason| {
                // Its own if it is there, else one a redirect led to.
                let its = |c: &OpenCall| is_for(reason, &c.method, &c.url);
                let at = open.iter().position(its).or_else(|| {
                    let led = open.iter().position(|c| c.redirected);
                    led.filter(|_| is_request(reason))
                });
                if let Some(at) = at {
                    open.swap_remove(at);
                    return true;
                }
                let its = |r: &String| r.split_once(' ').is_some_and(|(m, u)| is_for(reason, m, u));
                let at = ready.iter().position(its);
                at.map(|at| ready.swap_remove(at)).is_some()
            })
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

    /// Names what the services were at when the page did not settle.
    pub(crate) fn explain(&self, mut error: Error) -> Error {
        if let (ErrorKind::NotIdle, Standing::Busy(what)) = (error.data.kind, self.slice.standing())
        {
            let services = format!("; its services were at {}", what.join(", "));
            error.message.push_str(&services);
        }
        error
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
            if self.at_services(self.holder.ready()) && self.settled().await? {
                // What was asked after them has its answer: the page may go
                // on with that, and say so.
                self.holder.let_by().await;
                if changes.has_changed().unwrap_or(false) {
                    continue;
                }
                let settled = !matches!(self.slice.standing(), Standing::Busy(_));
                if settled && self.at_services(Vec::new()) {
                    let seen = self.seen.lock().expect("seen lock");
                    return Ok(ProbeMessage::Idle {
                        version: seen.version,
                        soon_due_ms: seen.soon_due_ms,
                    });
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

/// The method and URL of a busy reason that is a request waiting for its
/// response (`probe/web/src/idle.ts`), in the page or in a frame. The URL
/// is as the page wrote it, and a long one of an image or a frame is cut,
/// with `…`.
fn request(reason: &str) -> Option<(&str, &str)> {
    let reason = reason.trim_start_matches("frame ");
    for its in ["image ", "iframe "] {
        if let Some(url) = reason.strip_prefix(its) {
            return Some(("GET", url));
        }
    }
    let asked = reason.strip_prefix("fetch ");
    asked
        .or_else(|| reason.strip_prefix("xhr "))?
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
        // The clock moves next. What the page was answered until now is on
        // the timeline before it does, at the time it was answered.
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
}
