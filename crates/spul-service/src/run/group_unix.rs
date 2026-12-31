//! A service and what it started, on every system but Windows: they are in one
//! process group, and signals end them.

use std::process::Stdio;
use std::time::Duration;

use tokio::process::{Child, Command};
use tokio::time::{sleep, Instant};

use super::{Process, STOP_GRACE};

/// Has `command` start in a process group of its own.
pub(super) fn start_in_one(command: &mut Command) {
    command.process_group(0);
}

/// The process group: its leader's pid.
#[derive(Debug)]
pub(super) struct Group(Option<u32>);

impl Group {
    /// That of `child`, just started.
    pub(super) fn of(child: &mut Child, _what: &str) -> Group {
        Group(child.id())
    }

    pub(super) fn listens_on(&mut self, _port: u16) {}

    /// Ends what is in it, after `grace` to do so by themselves.
    pub(super) async fn end(&mut self, child: &mut Child, grace: Duration) {
        // The group's id is the leader's pid, whether or not it still runs.
        let group = self.0;
        if let Some(group) = group {
            if grace.is_zero() || signal_group(group, "TERM").await {
                let deadline = Instant::now() + grace;
                while alive(child, group).await && Instant::now() < deadline {
                    sleep(Duration::from_millis(20)).await;
                }
                signal_group(group, "KILL").await;
                while alive(child, group).await && Instant::now() < deadline + STOP_GRACE {
                    sleep(Duration::from_millis(20)).await;
                }
            }
        }
        self.0 = None;
    }

    /// Nothing they had open outlives them.
    pub(super) async fn closed(&self) {}

    /// Whether that is so by now.
    pub(super) fn is_closed(&self) -> bool {
        true
    }
}

/// Whether the group has a process left. Reaps the leader first: an exited
/// leader that is not waited for stays in the group as a zombie.
async fn alive(child: &mut Child, group: u32) -> bool {
    let _ = child.try_wait();
    signal_group(group, "0").await
}

impl Drop for Process {
    /// Ends what still runs of it at once, where nothing has stopped it.
    fn drop(&mut self) {
        if let Some(group) = self.group.0.take() {
            let mut kill = std::process::Command::new("kill");
            kill.args(["-KILL", "--", &format!("-{group}")]);
            let _ = kill.stdout(Stdio::null()).stderr(Stdio::null()).status();
        }
    }
}

/// Sends a signal to a process group with the system's `kill`
/// (the workspace allows no `unsafe`). `0` sends none and only asks whether
/// the group has a process left. Whether it reached one.
async fn signal_group(group: u32, signal: &str) -> bool {
    Command::new("kill")
        .args([&format!("-{signal}"), "--", &format!("-{group}")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .is_ok_and(|s| s.success())
}
