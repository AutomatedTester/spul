//! How a session's run is going: the worst of what its calls found, which
//! is the run's outcome when the session ends.

use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

use spul_daemon::engine::EngineResult;
use spul_protocol::{
    codes::ErrorCode,
    protocol::{AssertResult, ErrorKind, Outcome},
    timeline::RunOutcome,
};

/// 0 is a pass. Ranked so the worst is the largest: a fail outranks a tool
/// error, since the app was shown to be wrong.
const TOOL_ERROR: u8 = 1;
const FAIL: u8 = 2;

/// The worst outcome so far, raised without a lock.
#[derive(Debug, Default)]
pub(crate) struct Verdict(AtomicU8);

impl Verdict {
    /// The app was shown to be wrong.
    pub(crate) fn fail(&self) {
        self.0.fetch_max(FAIL, Ordering::SeqCst);
    }

    /// Spul failed, so it could not tell.
    pub(crate) fn tool_error(&self) {
        self.0.fetch_max(TOOL_ERROR, Ordering::SeqCst);
    }

    /// Counts in how another part of the run went.
    pub(crate) fn and(&self, other: RunOutcome) {
        match other {
            RunOutcome::Pass => {}
            RunOutcome::Fail => self.fail(),
            _ => self.tool_error(),
        }
    }

    /// Notes how a call went. A failed check fails the run; an error that
    /// is the tool's makes it a tool error, unless something already
    /// failed.
    pub(crate) fn note<T>(&self, result: &EngineResult<T>, outcome: impl Fn(&T) -> Outcome) {
        match result {
            Ok(value) => match outcome(value) {
                Outcome::Pass => {}
                Outcome::Fail => self.fail(),
                Outcome::ToolError => self.tool_error(),
            },
            Err(e) => match e.data.kind {
                // The app's: the element is not there, or not usable.
                ErrorKind::NotFound | ErrorKind::Ambiguous | ErrorKind::NotActionable => {
                    self.fail()
                }
                // Spul's: it could not tell.
                ErrorKind::ToolError | ErrorKind::NotImplemented | ErrorKind::NotIdle => {
                    self.tool_error()
                }
                // The caller's mistake says nothing about the app.
                _ => {}
            },
        }
    }

    /// The outcome of a run that ended now.
    pub(crate) fn outcome(&self) -> RunOutcome {
        match self.0.load(Ordering::SeqCst) {
            FAIL => RunOutcome::Fail,
            TOOL_ERROR => RunOutcome::ToolError,
            _ => RunOutcome::Pass,
        }
    }
}

/// How many of the requests that fail a session's test its checks have
/// already named.
#[derive(Debug, Default)]
pub(crate) struct Told {
    refused: AtomicUsize,
    unrecorded: AtomicUsize,
}

impl Told {
    /// Fails a passing check for each request since the last check that
    /// nothing in `[world]` answers (`refused`), or that is not the one its
    /// tape recorded (`unrecorded`), and names them (`spec/world.md`). Each
    /// list has all of the session's so far.
    pub(crate) fn fail(
        &self,
        assert: &mut AssertResult,
        refused: &[String],
        unrecorded: &[String],
    ) {
        let new = |told: &AtomicUsize, all: &[String]| {
            let told = told.swap(all.len(), Ordering::SeqCst);
            all.get(told..).unwrap_or_default().join(", ")
        };
        for (names, why, code) in [
            (
                new(&self.refused, refused),
                "nothing in [world] answers",
                Some(ErrorCode::RequestNotAnswered),
            ),
            (
                new(&self.unrecorded, unrecorded),
                "the test's tape did not record",
                None,
            ),
        ] {
            if names.is_empty() {
                continue;
            }
            assert.detail = if assert.outcome != Outcome::Pass {
                format!("{}; and {why} {names}", assert.detail)
            } else {
                format!("{why} {names}")
            };
            assert.outcome = Outcome::Fail;
            if let Some(code) = code {
                assert.error_code = Some(code.to_string());
            }
        }
    }
}
