//! What driving a browser takes on every system but Windows: a process is
//! stopped with a signal, and found by its pid.

use std::{path::Path, process::Stdio, time::Duration};

use serde_json::Value;
use tokio::process::Child;

#[cfg_attr(target_os = "linux", path = "processes_linux.rs")]
#[cfg_attr(not(target_os = "linux"), path = "processes_macos.rs")]
mod processes;

pub(super) use processes::{end_processes_naming, is_alive, still_named};
use processes::{looks_like_a_driven_browser, parents};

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

/// Kills all that `process` started, and what those did in turn: a driver can
/// be a program that starts the real one, as npm's `chromedriver` is, and
/// that one would run on. Called while `process` still runs, as afterwards
/// nothing says who started them. The process `but`, and what it started, are
/// left to run.
pub(super) fn end_started_by(process: &Child, but: Option<u32>) {
    // None once it has been waited for: another process can have its pid.
    let Some(pid) = process.id() else {
        return;
    };
    let mut parents = parents();
    parents.retain(|(pid, _)| Some(*pid) != but);
    let started = started_by(pid, &parents);
    if !started.is_empty() {
        let _ = std::process::Command::new("kill")
            .arg("-KILL")
            .args(started.iter().map(u32::to_string))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// The processes that descend from `pid`, given each one's pid and parent.
fn started_by(pid: u32, parents: &[(u32, u32)]) -> Vec<u32> {
    let mut found = vec![pid];
    let mut next = 0;
    while let Some(&parent) = found.get(next) {
        for (child, _) in parents.iter().filter(|(_, p)| *p == parent) {
            // The list is not of one moment, and pids are used again.
            if !found.contains(child) {
                found.push(*child);
            }
        }
        next += 1;
    }
    found.split_off(1)
}

/// Chromedriver makes Chrome's profile where TMPDIR says, which Spul sets.
pub(crate) fn keep_profile_in(_dir: &Path, _capabilities: &mut Value) {}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::super::{start_bidi_server, start_driver, wait_for_exit, LaunchOptions};

    /// Options for a driver that another program starts, as npm's
    /// `chromedriver` does.
    fn wrapped() -> LaunchOptions {
        let dir = env!("CARGO_MANIFEST_DIR");
        LaunchOptions::chrome(format!("{dir}/tests/support/wrapped-driver.sh"))
    }

    /// The pid of the driver itself, which it leaves in `dir`.
    fn driver_in(dir: &std::path::Path) -> u32 {
        let pid = std::fs::read_to_string(dir.join("pid")).unwrap();
        pid.trim().parse().unwrap()
    }

    #[tokio::test]
    async fn a_driver_that_another_program_started_is_stopped_with_it() {
        let mut server = start_bidi_server(&wrapped()).await.unwrap();
        let driver = driver_in(server.profile.as_ref().unwrap().path());
        server.stop().await;
        assert!(wait_for_exit(driver, Duration::from_secs(5)));
    }

    #[test]
    fn what_a_process_started_is_found_however_far_down() {
        // The last two are of a list that was not of one moment.
        let parents = [(4, 3), (3, 2), (2, 1), (5, 1), (6, 2), (7, 8), (8, 7)];
        assert_eq!(super::started_by(2, &parents), [3, 6, 4]);
        assert_eq!(super::started_by(7, &parents), [8]);
    }

    #[tokio::test]
    async fn a_browser_is_left_to_stop_by_itself_when_its_driver_is_killed() {
        let mut server = start_driver(&wrapped()).await.unwrap();
        // It stands for the browser here: what the process started.
        let browser = driver_in(server.scratch.path());
        server.process.kill_but(Some(browser)).await;
        assert!(!wait_for_exit(browser, Duration::from_millis(200)));
        let pid = browser.to_string();
        let killed = std::process::Command::new("kill").arg(&pid).status();
        assert!(killed.unwrap().success());
    }

    #[tokio::test]
    async fn a_driver_that_another_program_started_goes_when_it_is_dropped() {
        let server = start_driver(&wrapped()).await.unwrap();
        let driver = driver_in(server.scratch.path());
        drop(server);
        assert!(wait_for_exit(driver, Duration::from_secs(5)));
    }
}
