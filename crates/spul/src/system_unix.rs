//! What the command does on every system but Windows.

use std::{
    future::Future,
    os::unix::process::ExitStatusExt,
    path::Path,
    process::{ExitStatus, Stdio},
    time::Duration,
};

use tokio::{
    process::{Child, Command},
    signal::unix::{signal, Signal, SignalKind},
};

/// The signals that stop Spul, listened for from when it is made. Each
/// is listened for on its own, so one that cannot be leaves the others.
pub(crate) struct Signals {
    term: Option<Signal>,
    int: Option<Signal>,
    hup: Option<Signal>,
}

impl Signals {
    pub(crate) fn new() -> Self {
        let hup = if hangups_may_stop_us() {
            signal(SignalKind::hangup()).ok()
        } else {
            None
        };
        Self {
            term: signal(SignalKind::terminate()).ok(),
            int: signal(SignalKind::interrupt()).ok(),
            hup,
        }
    }

    /// The next signal's exit code.
    pub(crate) async fn next(&mut self) -> u8 {
        let Signals { term, int, hup } = self;
        if term.is_none() && int.is_none() && hup.is_none() {
            // Without signal handlers, only an outright kill stops it.
            return std::future::pending().await;
        }
        tokio::select! {
            Some(()) = async { term.as_mut()?.recv().await } => 143,
            Some(()) = async { int.as_mut()?.recv().await } => 130,
            Some(()) = async { hup.as_mut()?.recv().await } => 129,
        }
    }
}

/// Whether a window can be opened. A Mac always has somewhere to put one; on
/// the others a variable says where the screen is.
pub(crate) fn has_screen() -> bool {
    let set = |name| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    cfg!(target_os = "macos") || set("DISPLAY") || set("WAYLAND_DISPLAY")
}

/// Whether a hangup would stop this process: false when it was started
/// with hangups ignored (`nohup`), which listening for them would undo.
/// Read from the kernel's view of the process where there is one (Linux);
/// elsewhere Spul cannot tell, so it leaves hangups as they were.
fn hangups_may_stop_us() -> bool {
    let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
        return false;
    };
    status
        .lines()
        .find_map(|line| line.strip_prefix("SigIgn:"))
        .and_then(|mask| u64::from_str_radix(mask.trim(), 16).ok())
        // SIGHUP is signal 1, the mask's lowest bit.
        .is_some_and(|mask| mask & 1 == 0)
}

/// Nothing: only Windows has a job object that does this. Elsewhere Spul ends
/// what it started when it stops.
pub(crate) fn end_all_with_this_process() {}

/// How long a command that is told to stop has to do so by itself.
const GRACE: Duration = Duration::from_secs(10);

/// Has `command` start so that [`end`] reaches all that it starts too: in a
/// process group of its own.
pub(crate) fn start_to_be_ended(command: &mut Command) {
    command.process_group(0);
}

/// Asks `child` and what it started to stop, and kills what is left once
/// `now` resolves, or after a while.
pub(crate) async fn end(child: &mut Child, now: impl Future<Output = ()>) {
    let Some(group) = child.id() else { return };
    if signal_group(group, "TERM").await {
        let ended = async {
            // An exited leader stays in its group until it is waited for.
            while child.try_wait().is_ok() && signal_group(group, "0").await {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        tokio::select! {
            () = ended => {}
            () = now => {}
            () = tokio::time::sleep(GRACE) => {}
        }
        signal_group(group, "KILL").await;
    }
    // Where there is no `kill` to run, this ends the command alone.
    let _ = child.kill().await;
}

/// Sends a signal by the system's `kill`: the workspace allows no `unsafe`.
/// `0` only asks whether the group has a process left. Whether it has.
async fn signal_group(group: u32, signal: &str) -> bool {
    Command::new("kill")
        .args([&format!("-{signal}"), "--", &format!("-{group}")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .is_ok_and(|status| status.success())
}

/// A command's exit code, as a shell gives it: one that a signal ended has
/// 128 and the signal's number.
pub(crate) fn exit_code(status: ExitStatus) -> Option<u8> {
    let code = status.code().or_else(|| Some(128 + status.signal()?));
    u8::try_from(code?).ok()
}

/// The name of the file that holds the program `name`.
pub(crate) fn file(name: &str) -> String {
    name.to_owned()
}

/// Has the program at `from` be at `to` as well.
pub(crate) fn also_at(from: &Path, to: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(from, to)
}

/// `name` as the system starts it.
pub(crate) fn program(name: &str) -> std::path::PathBuf {
    name.into()
}

/// A path inside the repository, spelled the same on every system.
pub(crate) fn slashed(path: String) -> String {
    path
}
