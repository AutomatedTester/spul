//! What measuring takes on every system but Windows.

use std::{ffi::OsStr, process::Stdio};

use tokio::process::{Child, Command};

#[cfg_attr(target_os = "macos", path = "system_macos.rs")]
#[cfg_attr(not(target_os = "macos"), path = "system_linux.rs")]
mod own;

pub(crate) use own::{describe, memory_of};

/// Has the daemon that `command` starts stop when it is asked to: a signal
/// does.
pub(crate) fn can_be_stopped(command: &mut Command) {
    command.stdin(Stdio::null());
}

pub(crate) fn ask_to_stop(_daemon: &mut Child, pid: u32) {
    // Without unsafe code, only a command can send a signal.
    let _ = std::process::Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .status();
}

/// What the browser at `binary` says its version is.
pub(crate) async fn version_of(binary: &OsStr) -> Result<String, String> {
    let out = Command::new(binary)
        .arg("--version")
        .output()
        .await
        .map_err(|e| format!("cannot run {binary:?} for its version: {e}"))?;
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}
