//! What the command does on Windows.

use tokio::signal::windows::{ctrl_break, ctrl_c, ctrl_close, CtrlBreak, CtrlC, CtrlClose};

/// The signals that stop Spul, listened for from when it is made. Each
/// is listened for on its own, so one that cannot be leaves the others.
pub(crate) struct Signals {
    int: Option<CtrlC>,
    /// Ctrl-Break, the one a program can send.
    stop: Option<CtrlBreak>,
    /// The console window closed.
    close: Option<CtrlClose>,
}

impl Signals {
    pub(crate) fn new() -> Self {
        Self {
            int: ctrl_c().ok(),
            stop: ctrl_break().ok(),
            close: ctrl_close().ok(),
        }
    }

    /// The next signal's exit code.
    pub(crate) async fn next(&mut self) -> u8 {
        let Signals { int, stop, close } = self;
        tokio::select! {
            Some(()) = async { int.as_mut()?.recv().await } => 130,
            Some(()) = async { stop.as_mut()?.recv().await } => 143,
            Some(()) = async { close.as_mut()?.recv().await } => 129,
            else => std::future::pending().await,
        }
    }
}

/// Has what Spul starts end with it, also when it is killed.
pub(crate) fn end_all_with_this_process() {
    if let Err(e) = spul_process::end_all_with_this_process() {
        eprintln!("spul: what it starts may run on after it: {e}");
    }
}

/// A path inside the repository, spelled the same on every system.
pub(crate) fn slashed(path: String) -> String {
    path.replace('\\', "/")
}
