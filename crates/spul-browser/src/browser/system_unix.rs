//! What driving a browser takes on every system but Windows: a process is
//! stopped with a signal, and found by its pid.

use std::{path::Path, process::Stdio, time::Duration};

use serde_json::Value;
use tokio::process::Child;

#[cfg_attr(target_os = "linux", path = "processes_linux.rs")]
#[cfg_attr(not(target_os = "linux"), path = "processes_macos.rs")]
mod processes;

use processes::looks_like_a_driven_browser;
pub(super) use processes::{end_processes_naming, is_alive, still_named};

/// More arguments for the Chrome of a session that Spul starts over BiDi.
///
/// None: chromedriver connects to a port that Chrome opens, and so says at
/// once that Chrome could not start. Over pipes, as on Windows, it takes a
/// minute to.
pub(super) const BIDI_ARGS: &[&str] = &[];

/// How long removing a profile is tried for. Its browser is waited for
/// first, and a file that one still has open can be removed here.
pub(super) const PROFILE_FREE: Duration = super::BROWSER_EXIT;

/// What uses a profile. Nothing holds it here: those processes are found by
/// the profile they name.
#[derive(Debug, Default)]
pub(super) struct Users {}

impl Users {
    pub(super) fn hold(&mut self, _process: &mut Child) {}

    pub(super) fn end(&mut self) {}
}

/// Sends a signal to a browser Spul drove, and to nothing else: a pid
/// that no longer names one (it exited and was reused) is left alone.
pub(super) fn signal(pid: u32, name: &str) {
    if looks_like_a_driven_browser(pid) {
        let _ = std::process::Command::new("kill")
            .args([format!("-{name}"), pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// Chromedriver makes Chrome's profile where TMPDIR says, which Spul sets.
pub(crate) fn keep_profile_in(_dir: &Path, _capabilities: &mut Value) {}
