//! What stops a program on every system but Windows.

use tokio::signal::unix::{signal, Signal, SignalKind};

/// The signals that stop a program, listened for from when it is made.
pub(crate) struct Signals([(Signal, u8); 3]);

impl Signals {
    pub(crate) fn new() -> Self {
        let of = |kind, code| {
            let signal = signal(kind).expect("a signal can be listened for");
            (signal, code)
        };
        Self([
            of(SignalKind::interrupt(), 130),
            of(SignalKind::terminate(), 143),
            of(SignalKind::hangup(), 129),
        ])
    }

    /// Waits for one, and gives the exit code of a program it stopped.
    pub(crate) async fn next(&mut self) -> u8 {
        let [(int, a), (term, b), (hup, c)] = &mut self.0;
        tokio::select! {
            _ = int.recv() => *a,
            _ = term.recv() => *b,
            _ = hup.recv() => *c,
        }
    }
}
