//! What a command started, on Windows: a job object holds it all, as there are
//! no process groups to signal, and no signal that asks.

use std::{
    collections::{BTreeMap, BTreeSet},
    os::windows::io::AsRawHandle,
    process::{Child, Command},
    sync::Arc,
    time::{Duration, Instant},
};

use super::{Commands, KILL_GRACE};

/// Each command that runs with all it started, by its number.
#[derive(Debug, Default)]
pub(super) struct Held(BTreeMap<u32, Arc<spul_process::Family>>);

impl Held {
    /// Holds `child`, just started, and what it starts.
    pub(super) fn hold(&mut self, child: &mut Child) {
        match spul_process::Family::of(child.as_raw_handle()) {
            Ok(family) => {
                self.0.insert(child.id(), Arc::new(family));
            }
            // One that has ended cannot be held any more.
            Err(e) if matches!(child.try_wait(), Ok(None)) => {
                eprintln!("spul: what a command starts may run on after it: {e}");
            }
            Err(_) => {}
        }
    }

    /// Holds the command `id`, which has ended, no more. What it left running
    /// ends, unless it `goes_on`, as it does on other systems, but here only
    /// until Spul ends.
    pub(super) fn release(&mut self, id: u32, goes_on: bool) {
        if let Some(family) = self.0.remove(&id) {
            if goes_on {
                family.let_go();
            }
        }
    }
}

/// [`Held::hold`] does this, once it has started.
pub(super) fn with_all_it_starts(_cmd: &mut Command) {}

/// What it started is held already.
pub(super) fn look_for_started(_: &Child, _: &mut BTreeSet<u32>, _: &mut Instant) {}

impl Commands {
    /// Ends `child` and all it started at once.
    pub(super) fn end(&self, child: &mut Child, _: &mut BTreeSet<u32>) {
        let family = self.lock().held.0.get(&child.id()).cloned();
        if let Some(family) = family {
            family.end(KILL_GRACE);
        }
    }

    pub(super) fn stop_within(&self, _: Duration) {
        let families = {
            let mut running = self.lock();
            running.stopped = true;
            running.held.0.clone()
        };
        for family in families.values() {
            family.end(KILL_GRACE);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{io, path::Path};

    use super::super::*;

    /// Writes `run.bat`, which does `script`, and `child.bat`, which makes
    /// the file `late` two seconds after it starts. The command that runs
    /// the first.
    fn bat(dir: &Path, script: &str) -> Command {
        let child = "@ping -n 3 127.0.0.1 >nul\r\n@echo x> \"%~dp0late\"\r\n";
        std::fs::write(dir.join("child.bat"), child).unwrap();
        let script = format!("@echo off\r\n{}\r\n", script.replace('\n', "\r\n"));
        std::fs::write(dir.join("run.bat"), script).unwrap();
        let mut cmd = Command::new(dir.join("run.bat"));
        cmd.current_dir(dir);
        cmd
    }

    const START: &str = "start /b cmd /c \"%~dp0child.bat\"";
    const LATE: Duration = Duration::from_secs(4);

    #[test]
    fn a_command_past_its_limit_ends_with_all_it_started() {
        let dir = tempfile::tempdir().unwrap();
        let commands = Commands::default();
        let limited = commands.limit(Duration::from_secs(1));
        let script = format!("{START}\nping -n 60 127.0.0.1 >nul");
        let start = Instant::now();
        let err = commands
            .output(&mut bat(dir.path(), &script), None)
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() < Duration::from_secs(20));
        assert!(limited.stopped());
        std::thread::sleep(LATE);
        assert!(!dir.path().join("late").exists());
    }

    #[test]
    fn what_a_command_leaves_running_ends_with_it_only_if_it_had_a_limit() {
        let commands = Commands::default();
        // PowerShell starts one that does not hold its output open.
        let script = "powershell -NoProfile -Command \"Start-Process -WindowStyle Hidden \
                      -FilePath '%~dp0child.bat'\"\necho ok";
        for limit in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let limited = limit.then(|| commands.limit(Duration::from_secs(60)));
            let out = commands.output(&mut bat(dir.path(), script), None).unwrap();
            assert_eq!(out.stdout, b"ok\r\n");
            drop(limited);
            std::thread::sleep(LATE);
            assert_eq!(dir.path().join("late").exists(), !limit);
        }
    }

    #[test]
    fn a_stop_ends_what_runs_with_all_it_started_and_lets_nothing_start() {
        let dir = tempfile::tempdir().unwrap();
        let commands = Commands::default();
        let running = commands.clone();
        let script = format!("{START}\necho x> up\nping -n 60 127.0.0.1 >nul");
        let mut cmd = bat(dir.path(), &script);
        let run = std::thread::spawn(move || running.output(&mut cmd, None));
        while !dir.path().join("up").exists() {
            std::thread::sleep(Duration::from_millis(5));
        }
        commands.stop();
        let cut_off = run.join().unwrap().unwrap_err();
        assert_eq!(cut_off.to_string(), "Spul is shutting down");
        assert!(commands.output(&mut bat(dir.path(), ""), None).is_err());
        std::thread::sleep(LATE);
        assert!(!dir.path().join("late").exists());
    }
}
