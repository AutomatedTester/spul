//! What stops a program on Windows.

use tokio::signal::windows::{ctrl_break, ctrl_c, ctrl_close, CtrlBreak, CtrlC, CtrlClose};

/// Ctrl-C, Ctrl-Break, and the console being closed, listened for from when it
/// is made.
pub(crate) struct Signals(CtrlC, CtrlBreak, CtrlClose);

impl Signals {
    pub(crate) fn new() -> Self {
        let why = "a console event can be listened for";
        Self(
            ctrl_c().expect(why),
            ctrl_break().expect(why),
            ctrl_close().expect(why),
        )
    }

    /// Waits for one, and gives the exit code of a program it stopped.
    pub(crate) async fn next(&mut self) -> u8 {
        tokio::select! {
            _ = self.0.recv() => 130,
            _ = self.1.recv() => 143,
            _ = self.2.recv() => 129,
        }
    }
}
