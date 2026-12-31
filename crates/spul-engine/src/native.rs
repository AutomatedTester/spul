//! Apps that are not in a browser, as a session holds them: what a platform
//! has to offer beside the app that actions and settling drive.

use std::sync::Arc;

use async_trait::async_trait;
use spul_act::App;
use spul_protocol::{protocol::ProbeClockConfig, tool::ToolResult};
use spul_semantic::TreeSource;

/// Starts the app of each session, in place of a browser.
#[async_trait]
pub trait NativeApps: Send + Sync {
    /// An app that no other session has, with nothing left in it of an
    /// earlier one's. One that fails, or is dropped before it is done, has
    /// to end what it started: nothing else will. The engine drops it when it
    /// shuts down, and the process may exit right after.
    async fn start(&self) -> ToolResult<Arc<dyn NativeApp>>;
}

/// One session's app.
///
/// Calls on [`app`](Self::app) and [`tree`](Self::tree) have to fail by
/// themselves when the app does not answer: the engine puts a limit only on
/// the calls here, on starting it and on waits for it to settle. An app that
/// is dropped without [`close`](Self::close), or whose close was cut short,
/// still has to end.
#[async_trait]
pub trait NativeApp: Send + Sync {
    /// The app as actions and settling drive it.
    fn app(&self) -> &dyn App;
    /// What it shows, at the versions its probe reports.
    fn tree(&self) -> &dyn TreeSource;
    /// Opens it at `url`, for `app.open`: what the client gave, unchecked. A
    /// session can open it again. Its probe then sends a `busy` with
    /// the reason `load` among its own, and an `idle` once the app is there.
    async fn open(&self, url: &str) -> ToolResult<()>;
    /// Has time in the app stand still at `config` from when it next opens,
    /// with its random numbers seeded: the clock probe of `spec/probe.md`.
    /// The app that is open now does not change by it: its probe's
    /// `clock.advance` moves that one.
    ///
    /// Asked before the first [`open`](Self::open), then with every new
    /// position: just before the open app is moved to a timer that is soon,
    /// and after each `clock.advance`, also one that failed. The last one
    /// counts. Never asked when time is real. One that takes too long is
    /// dropped, and fails the call it was for. A platform that cannot take
    /// over the clock has to fail.
    async fn start_clock(&self, config: &ProbeClockConfig) -> ToolResult<()>;
    /// The screen, as a PNG. It has to be asked for when this is first
    /// polled: the call it shows the end of may answer before it is there.
    async fn capture_frame(&self) -> ToolResult<Vec<u8>>;
    /// Ends it, as its session does. Called once. When the engine shuts down
    /// it may come during another call, which then has to fail.
    async fn close(&self) -> ToolResult<()>;
}
