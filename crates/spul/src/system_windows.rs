//! What the command does on Windows.

use std::{
    ffi::OsStr,
    future::Future,
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
};

use tokio::{
    process::{Child, Command},
    signal::windows::{ctrl_break, ctrl_c, ctrl_close, CtrlBreak, CtrlC, CtrlClose},
};

/// Whether a window can be opened: Windows always has somewhere to put one.
pub(crate) fn has_screen() -> bool {
    true
}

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

/// Nothing: [`end`] finds what a command started.
pub(crate) fn start_to_be_ended(_command: &mut Command) {}

/// Kills `child` and what it started, whether or not `now` has resolved:
/// Windows has no signal that asks a program to stop.
pub(crate) async fn end(child: &mut Child, _now: impl Future<Output = ()>) {
    if let Some(id) = child.id() {
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &id.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
    }
    let _ = child.kill().await;
}

/// A command's exit code. Windows has larger ones than Spul can give.
pub(crate) fn exit_code(status: ExitStatus) -> Option<u8> {
    u8::try_from(status.code()?).ok()
}

/// The name of the file that holds the program `name`.
pub(crate) fn file(name: &str) -> String {
    format!("{name}.exe")
}

/// Has the program at `from` be at `to` as well. A link to a file takes a
/// right that few have on Windows.
pub(crate) fn also_at(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::hard_link(from, to).or_else(|_| std::fs::copy(from, to).map(drop))
}

/// `name` as the system starts it. Windows finds a script, such as `npx.cmd`,
/// only by its whole name.
pub(crate) fn program(name: &str) -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    found(name, &path)
}

fn found(name: &str, path: &OsStr) -> PathBuf {
    // A name with no ending beside `npx.cmd` is a script for other systems.
    let lower = name.to_ascii_lowercase();
    if ENDINGS.iter().any(|ending| lower.ends_with(ending)) {
        return name.into();
    }
    let dirs: Vec<PathBuf> = match name.contains(['/', '\\']) {
        true => vec![PathBuf::new()],
        false => std::env::split_paths(path).collect(),
    };
    let ended = |dir: PathBuf| ENDINGS.map(|ending| dir.join(format!("{name}{ending}")));
    let mut files = dirs.into_iter().flat_map(ended);
    let file = files.find(|file| file.is_file());
    file.unwrap_or_else(|| name.into())
}

/// What a program's name may leave out, the first that is there being it.
const ENDINGS: [&str; 4] = [".exe", ".com", ".cmd", ".bat"];

/// A path inside the repository, spelled the same on every system.
pub(crate) fn slashed(path: String) -> String {
    path.replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_is_found_by_its_name_alone() {
        let dir = tempfile::tempdir().unwrap();
        for file in ["npx", "npx.cmd", "node.exe"] {
            std::fs::write(dir.path().join(file), "").unwrap();
        }
        let find = |name| found(name, dir.path().as_os_str());
        assert_eq!(find("npx"), dir.path().join("npx.cmd"));
        assert_eq!(find("node"), dir.path().join("node.exe"));
        assert_eq!(find("node.exe"), PathBuf::from("node.exe"));
        let whole = dir.path().join("npx");
        assert_eq!(find(whole.to_str().unwrap()), dir.path().join("npx.cmd"));
        assert_eq!(find("no-such-suite"), PathBuf::from("no-such-suite"));
    }
}
