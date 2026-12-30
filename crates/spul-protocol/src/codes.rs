//! The problems that have a code of their own. `docs/errors` explains each,
//! and says how to add one.

use std::fmt;

/// One problem that a person can fix. A released code is never used for
/// another problem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorCode {
    NoBrowser,
    NoProbe,
    NoTests,
    MissingFixture,
    NoDaemon,
    NoBaseline,
}

impl ErrorCode {
    pub const ALL: [ErrorCode; 6] = [
        ErrorCode::NoBrowser,
        ErrorCode::NoProbe,
        ErrorCode::NoTests,
        ErrorCode::MissingFixture,
        ErrorCode::NoDaemon,
        ErrorCode::NoBaseline,
    ];

    /// The code as the protocol carries it, in `error_code`.
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::NoBrowser => "no-browser",
            ErrorCode::NoProbe => "no-probe",
            ErrorCode::NoTests => "no-tests",
            ErrorCode::MissingFixture => "missing-fixture",
            ErrorCode::NoDaemon => "no-daemon",
            ErrorCode::NoBaseline => "no-baseline",
        }
    }

    /// The code `text` is, if Spul has it.
    pub fn of(text: &str) -> Option<ErrorCode> {
        Self::ALL.into_iter().find(|c| c.as_str() == text)
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
