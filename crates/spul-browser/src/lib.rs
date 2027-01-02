//! The browser the daemon owns, driven over WebDriver BiDi.
//!
//! This crate implements [`BrowserSession`] for headless Chrome, Edge
//! and Firefox ([`browser::Browser`]) and the BiDi endpoint that lets existing
//! suites connect through Spul. [`Unimplemented`] answers every call with a
//! tool error, for callers with no browser.

pub mod bidi;
pub mod browser;
pub mod chromium;
mod classic;
pub mod counts;
mod cypress;
pub mod endpoint;
mod files;
pub mod finder;
mod history;
mod input;
mod leaving;
mod offline;
mod on_demand;
pub mod record;
pub mod server;
mod stand_in;
mod tabs;

pub use files::FileDialog;
pub use history::{HistoryStep, Traversed};

use std::{path::PathBuf, time::Duration};

use async_trait::async_trait;
use serde_json::{json, Value};
use spul_protocol::{
    protocol::{ProbeCommand, ProbeMessage},
    tool::{ToolError, ToolResult},
};

/// What a document's probe says of its tree.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// The document, named as [`BrowserSession::document`] does.
    pub document: Option<String>,
    /// The probe's reply (`ProbeSnapshot`).
    pub reply: Value,
    /// The browsing contexts of the reply's `frames`, in the same order;
    /// `None` for one that has gone.
    pub frames: Vec<Option<String>>,
}

/// One browsing context in a daemon-owned browser.
#[async_trait]
pub trait BrowserSession: Send + Sync {
    /// Loads a URL and waits until the new document is interactive
    /// (DOMContentLoaded). Settling beyond that is the probe's job.
    async fn navigate(&self, url: &str) -> ToolResult<()>;
    /// Registers a script that runs before any page script on every load.
    /// This is how the probe gets into the page.
    async fn add_preload_script(&self, source: &str) -> ToolResult<String>;
    /// Sends a probe command to the page and returns its reply.
    async fn probe_call(&self, command: Value) -> ToolResult<Value>;
    /// Like [`probe_call`](Self::probe_call), with the document that
    /// replied, named as [`document`](Self::document) does. By default it
    /// asks for the document first, in a call of its own.
    async fn probe_call_from(&self, command: Value) -> ToolResult<(Option<String>, Value)> {
        let document = self.document().await?;
        Ok((document, self.probe_call(command).await?))
    }
    /// Asks the probe of a frame, named by its browsing context, or of the
    /// page for its tree, with the frames that are in it. `None` if no probe
    /// is there: the frame is gone, or shows what has none. By default a page
    /// has no frame that it can name.
    async fn probe_snapshot(&self, frame: Option<&str>) -> ToolResult<Option<Snapshot>> {
        if frame.is_some() {
            return Err(ToolError::NotImplemented("a frame's tree"));
        }
        let command = json!(ProbeCommand::Snapshot);
        let (document, reply) = self.probe_call_from(command).await?;
        Ok(Some(Snapshot {
            document,
            reply,
            frames: Vec::new(),
        }))
    }
    /// Sends a probe command to a frame, named by its browsing context.
    /// `None` if no probe is there, as in
    /// [`probe_snapshot`](Self::probe_snapshot).
    async fn probe_call_frame(&self, _frame: &str, _command: Value) -> ToolResult<Option<Value>> {
        Err(ToolError::NotImplemented("a frame's probe"))
    }
    /// Names the document a frame shows, as [`document`](Self::document) does
    /// the page's. `None` if the frame is gone.
    async fn frame_document(&self, _frame: &str) -> ToolResult<Option<String>> {
        Err(ToolError::NotImplemented("a frame's document"))
    }
    /// Unregisters a script [`add_preload_script`](Self::add_preload_script)
    /// returned the id of. Pages already loaded keep it; new ones do not
    /// run it.
    async fn remove_preload_script(&self, _id: &str) -> ToolResult<()> {
        Err(ToolError::NotImplemented("remove_preload_script"))
    }
    /// Sends a probe command to every document of the page: the top-level
    /// document first, then its frames in document order, depth first.
    /// One reply per document, an error for a document whose probe did
    /// not answer. By default, the top-level document only.
    async fn probe_call_documents(&self, command: Value) -> ToolResult<Vec<ToolResult<Value>>> {
        Ok(vec![self.probe_call(command).await])
    }
    /// Like [`probe_call_documents`](Self::probe_call_documents) without
    /// the top-level document: every frame, in document order, depth
    /// first. One reply per frame, an error for a frame whose probe did
    /// not answer. By default, none.
    async fn probe_call_frames(&self, _command: Value) -> ToolResult<Vec<ToolResult<Value>>> {
        Ok(Vec::new())
    }
    /// The next message the probe sent on its channel.
    async fn next_probe_message(&self) -> ToolResult<ProbeMessage>;
    /// Names the page's current top-level document: another load, of the
    /// same URL too, has another name. By default `None`, for a session
    /// that cannot tell.
    async fn document(&self) -> ToolResult<Option<String>> {
        Ok(None)
    }
    /// Like [`next_probe_message`](Self::next_probe_message), with the
    /// document that sent it, named as [`document`](Self::document) does.
    async fn next_probe_message_from(&self) -> ToolResult<(Option<String>, ProbeMessage)> {
        Ok((None, self.next_probe_message().await?))
    }
    /// Shows the page if another tab hides it or has just opened, as a
    /// person has to before they can use it, and says whether it did. The
    /// page hears of it (`visibilitychange`) and may change, so settle
    /// before aiming at it. Chrome holds each pointer move to a hidden page
    /// for 5 seconds.
    async fn show(&self) -> ToolResult<bool>;
    /// Brings a tab that the app has opened to the front, or the one before it
    /// if the app has closed the one in front, and says whether another page
    /// is in front now. That page is there, and may not have settled. By
    /// default a session stays where it is.
    async fn follow(&self) -> ToolResult<bool> {
        Ok(false)
    }
    /// Fails if the page in front may have run scripts before the probe came:
    /// what they set off is unseen, so nothing tells when it has settled.
    async fn watched(&self) -> ToolResult<()> {
        Ok(())
    }
    /// Closes the tab in front, and brings the one it was opened from to the
    /// front again, which is marked with a `lifecycle` busy: settle from
    /// there. Says whether there was one; without one nothing is done.
    async fn close_tab(&self) -> ToolResult<bool> {
        Err(ToolError::NotImplemented("close_tab"))
    }
    /// Names the tab in front, which can change with each input.
    fn in_front(&self) -> Option<String> {
        None
    }
    /// Whether a person presses here with a finger and not with a mouse.
    fn touch(&self) -> bool {
        false
    }
    /// The language the browser draws its own controls in, such as `en-GB`,
    /// whatever the page is told. Empty if it does not say, and `None` if this
    /// is no browser.
    async fn language(&self) -> ToolResult<Option<String>> {
        Ok(None)
    }
    /// Goes one step back or forward in the tab's history, as the browser's
    /// own buttons do. The page that is there afterwards is marked with a
    /// `lifecycle` busy, or marks itself with `load` if it is another one,
    /// so settle from either unless there was no step.
    async fn traverse_history(&self, _step: HistoryStep) -> ToolResult<Traversed> {
        Err(ToolError::NotImplemented("traverse_history"))
    }
    /// Dispatches primitive input as BiDi `input.performActions` sources.
    async fn perform_input(&self, actions: Value) -> ToolResult<()>;
    /// Whether the mouse's button is down: input pressed it, and none has
    /// released it.
    fn button_down(&self) -> bool {
        false
    }
    /// Whether the mouse, pressed in the frame that it is in, can be moved out
    /// of it to this point of the viewport. The page in the frame hears that.
    fn drags_out_to(&self, _to: (f64, f64)) -> bool {
        true
    }
    /// The next dialog for picking files that the page opened, one it opened
    /// before this was asked too, or `None` if none does `within` that time.
    async fn file_dialog(&self, _within: Duration) -> ToolResult<Option<FileDialog>> {
        Err(ToolError::NotImplemented("file_dialog"))
    }
    /// Picks files in that dialog, by their absolute paths. The page hears
    /// `input` and `change` before this returns.
    async fn pick_files(&self, _dialog: &FileDialog, _files: &[PathBuf]) -> ToolResult<()> {
        Err(ToolError::NotImplemented("pick_files"))
    }
    /// Captures the current frame as PNG bytes.
    async fn capture_frame(&self) -> ToolResult<Vec<u8>>;
}

/// The stub for callers with no browser.
#[derive(Debug, Default)]
pub struct Unimplemented;

const NI: ToolError = ToolError::NotImplemented("browser");

#[async_trait]
impl BrowserSession for Unimplemented {
    async fn navigate(&self, _: &str) -> ToolResult<()> {
        Err(NI)
    }
    async fn add_preload_script(&self, _: &str) -> ToolResult<String> {
        Err(NI)
    }
    async fn probe_call(&self, _: Value) -> ToolResult<Value> {
        Err(NI)
    }
    async fn next_probe_message(&self) -> ToolResult<ProbeMessage> {
        Err(NI)
    }
    async fn show(&self) -> ToolResult<bool> {
        Err(NI)
    }
    async fn perform_input(&self, _: Value) -> ToolResult<()> {
        Err(NI)
    }
    async fn capture_frame(&self) -> ToolResult<Vec<u8>> {
        Err(NI)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_stub_reports_a_tool_error() {
        let b: Box<dyn BrowserSession> = Box::new(Unimplemented);
        assert_eq!(b.navigate("about:blank").await, Err(NI));
        assert_eq!(b.capture_frame().await, Err(NI));
    }
}
