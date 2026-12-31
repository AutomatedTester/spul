//! The processes of a browser on macOS, and any other Unix without Linux's
//! `/proc`: only their pids are known.

use std::{path::Path, process::Stdio};

/// Whether a process is still running: `kill -0` succeeds. Orphans are
/// reaped by launchd, so a zombie does not linger.
pub(in super::super) fn is_alive(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// The command line is not looked at here.
pub(super) fn looks_like_a_driven_browser(_pid: u32) -> bool {
    true
}

/// Those that outlive the browser are not looked for here.
pub(in super::super) fn end_processes_naming(_path: &Path) {}

pub(in super::super) fn still_named(_path: &Path) -> bool {
    false
}
