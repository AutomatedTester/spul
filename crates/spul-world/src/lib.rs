//! The world a test runs in, controlled.
//!
//! Spul gates every request the browser makes and gives each test its own
//! browser state and device. `spec/world.md` is the contract; the shapes
//! are in `spul_protocol::world`.
//!
//! The parts that need no browser: matching requests to the `[world]`
//! table ([`gate`]), URL globs ([`glob`]), pass-through hosts ([`host`]),
//! per-test overrides ([`overrides`]), tape files ([`tape`]), how a request
//! differs from the taped one that answers it ([`requests`]) and how a live
//! response's shape drifted from its tape's ([`drift`]).
//!
//! The parts that drive a test's BiDi user context: its device
//! ([`device`]), the snapshots of its browser state ([`snapshot`]) and the
//! proxy that catches the requests its browser does not hold ([`catcher`]).
//!
//! The part between services: the gate each of their calls to one another
//! passes through ([`services`]), and the faults it injects ([`faults`]).

pub mod addresses;
pub mod authority;
mod built;
pub mod catcher;
pub mod cookies;
pub mod device;
pub mod drift;
pub mod faults;
pub mod gate;
pub mod glob;
pub mod host;
pub mod internet;
pub mod network;
pub mod overrides;
mod paused;
mod proxy;
pub mod quiet;
pub mod redact;
pub mod requests;
pub mod services;
pub mod snapshot;
pub mod tape;

use spul_protocol::tool::ToolError;

/// A `[world]` table or tape Spul cannot use. Each is a tool error: the
/// test neither passes nor fails.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WorldError {
    /// Two fixtures fit a request equally well.
    #[error("fixtures {} both answer {method} {url} equally well; make one's url glob more specific", .fixtures.join(" and "))]
    FixtureTie {
        fixtures: Vec<String>,
        method: String,
        url: String,
    },
    /// The directory a fixture serves is not there.
    #[error(
        "fixture {fixture} serves the directory {dir}, which is not there: build the app first"
    )]
    NoDirectory { fixture: String, dir: String },
    /// A `pass_through` entry is not a host pattern.
    #[error("pass_through entry {0:?} is not a host pattern (spec/world.md)")]
    BadHost(String),
    /// A tape path would leave its package: `tapes.dir` or the suite path
    /// is absolute or has a `..` part.
    #[error("tape path {0:?} must stay inside its package: no absolute path and no ..")]
    BadTapePath(String),
    /// A tape file that cannot be read or is not a version 1 tape.
    #[error("tape {path}: {why}")]
    BadTape { path: String, why: String },
    /// Two tests of one suite would record to the same tape.
    #[error("tests {first:?} and {second:?} would both record to {path}")]
    TapeClash {
        first: String,
        second: String,
        path: String,
    },
}

impl From<WorldError> for ToolError {
    fn from(e: WorldError) -> Self {
        ToolError::Internal(e.to_string())
    }
}
