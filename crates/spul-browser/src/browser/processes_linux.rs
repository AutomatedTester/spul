//! The processes of a browser, as Linux lists them in `/proc`.

use std::{path::Path, process::Stdio, time::Duration};

use super::super::BROWSER_EXIT;

/// Whether a process is still running (a zombie has exited).
pub(in super::super) fn is_alive(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .map(|stat| {
            let state = stat.rsplit(')').next().unwrap_or("").trim_start();
            !state.starts_with('Z')
        })
        .unwrap_or(false)
}

/// The pid and the parent's of every process that runs.
pub(super) fn parents() -> Vec<(u32, u32)> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let parent = |pid: u32| {
        let stat = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
        // After the name, which can hold anything, in brackets: the state,
        // then the parent.
        let stat = String::from_utf8_lossy(&stat);
        let fields = stat.rsplit(')').next()?;
        fields.split_whitespace().nth(1)?.parse().ok()
    };
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .filter_map(|pid| Some((pid, parent(pid)?)))
        .collect()
}

/// Guards against killing an unrelated process that reused the browser's
/// pid after the browser died.
pub(super) fn looks_like_a_driven_browser(pid: u32) -> bool {
    std::fs::read(format!("/proc/{pid}/cmdline"))
        .map(|cmdline| is_driven_browser(&String::from_utf8_lossy(&cmdline)))
        .unwrap_or(false)
}

/// Whether a command line is a Chrome or an Edge started by its driver, or a Firefox
/// started by geckodriver or by Spul.
fn is_driven_browser(cmdline: &str) -> bool {
    ((cmdline.contains("chrom") || cmdline.contains("msedge"))
        && cmdline.contains("--test-type=webdriver"))
        || (cmdline.contains("firefox")
            && (cmdline.contains("-marionette") || cmdline.contains("--remote-debugging-port")))
}

/// Stops every process whose command line names `path`, waiting for them
/// to exit and killing any still running after [`BROWSER_EXIT`]. Chrome's
/// helpers (zygotes, renderers, the GPU, network and storage services) all
/// name the profile, and they can outlive the browser process for a while
/// on a busy machine, writing the profile back after it is removed. The
/// path is a fresh temp directory, so nothing else names it. Blocking.
pub(in super::super) fn end_processes_naming(path: &Path) {
    let users = processes_naming(path);
    if users.is_empty() {
        return;
    }
    signal_all(path, &users, "TERM");
    if wait_for(|| processes_naming(path).is_empty(), BROWSER_EXIT) {
        return;
    }
    signal_all(path, &processes_naming(path), "KILL");
    // A killed process is gone in moments.
    wait_for(|| processes_naming(path).is_empty(), Duration::from_secs(1));
}

/// Whether a running process still names `path`, or `path` is back.
pub(in super::super) fn still_named(path: &Path) -> bool {
    path.exists() || !processes_naming(path).is_empty()
}

/// The running processes, other than this one, whose command line names
/// `path`.
fn processes_naming(path: &Path) -> Vec<u32> {
    let wanted = path.as_os_str().as_encoded_bytes();
    let me = std::process::id();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
        .filter(|&pid| pid != me && names(pid, wanted) && is_alive(pid))
        .collect()
}

/// Whether a process's command line holds `wanted`.
fn names(pid: u32, wanted: &[u8]) -> bool {
    std::fs::read(format!("/proc/{pid}/cmdline"))
        .is_ok_and(|cmdline| cmdline.windows(wanted.len()).any(|w| w == wanted))
}

/// Signals the processes in `pids` that still name `path`, checked just
/// before, so a pid that exited and was reused is left alone.
fn signal_all(path: &Path, pids: &[u32], name: &str) {
    let wanted = path.as_os_str().as_encoded_bytes();
    let pids: Vec<String> = pids
        .iter()
        .filter(|&&pid| names(pid, wanted))
        .map(u32::to_string)
        .collect();
    if pids.is_empty() {
        return;
    }
    let _ = std::process::Command::new("kill")
        .arg(format!("-{name}"))
        .args(pids)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Whether `done` held within `limit`. Blocking.
fn wait_for(done: impl Fn() -> bool, limit: Duration) -> bool {
    let deadline = std::time::Instant::now() + limit;
    while !done() {
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::{
        super::super::{remove_profile, Profile},
        *,
    };

    /// A browser's helper processes can outlive it and keep writing into
    /// its profile, putting back what a removal took away. Removing the
    /// profile must stop every process that still names it first.
    #[test]
    fn removing_a_profile_stops_the_processes_still_writing_to_it() {
        let profile = Profile::new("spul-test-profile-").unwrap();
        let path = profile.path().to_owned();
        // Like Chrome's helpers, it names the profile on its command line.
        let mut writer = std::process::Command::new("sh")
            .args([
                "-c",
                "while :; do mkdir -p \"$0/Default\"; touch \"$0/Default/x\"; done",
            ])
            .arg(&path)
            .spawn()
            .unwrap();
        let started = std::time::Instant::now();
        while !path.join("Default/x").exists() {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "the writer never wrote"
            );
            std::thread::yield_now();
        }
        remove_profile(profile);
        let stopped = writer.try_wait().unwrap();
        if stopped.is_none() {
            let _ = writer.kill();
            let _ = writer.wait();
            let _ = std::fs::remove_dir_all(&path);
            panic!("the process writing to the profile still runs");
        }
        assert!(!path.exists(), "{}", path.display());
    }

    #[test]
    fn only_driven_browsers_are_killed() {
        assert!(is_driven_browser("/opt/chrome\0--test-type=webdriver"));
        assert!(is_driven_browser(
            "/opt/microsoft/msedge/msedge\0--test-type=webdriver"
        ));
        assert!(is_driven_browser("/opt/firefox/firefox\0-marionette"));
        assert!(is_driven_browser(
            "/opt/firefox/firefox\0--remote-debugging-port=0"
        ));
        assert!(!is_driven_browser("/usr/bin/firefox\0https://example.com"));
        assert!(!is_driven_browser("/bin/sleep\0forever"));
    }
}
