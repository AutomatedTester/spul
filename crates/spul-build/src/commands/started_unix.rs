//! What a command started, on every system but Windows: it is found by its
//! process group and its parent, and ended with signals.

use std::{
    collections::{BTreeMap, BTreeSet},
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use super::{Commands, KILL_GRACE, LOOK_EVERY};

/// How long a command past its limit, or what one left running, has to end
/// by itself: a test may have a database or files of its own to clear up.
const LIMIT_GRACE: Duration = Duration::from_secs(1);
/// How often to look for what a command with a limit has started.
const LOOK_FOR_STARTED: Duration = Duration::from_millis(100);

/// Nothing: process groups hold them.
#[derive(Debug, Default)]
pub(super) struct Held {}

impl Held {
    pub(super) fn hold(&mut self, _child: &mut Child) {}

    pub(super) fn release(&mut self, _id: u32, _goes_on: bool) {}
}

/// Has `cmd` start in a process group of its own.
pub(super) fn with_all_it_starts(cmd: &mut Command) {
    cmd.process_group(0);
}

/// Adds to `groups` those of what `child` has started since it was last
/// `looked` for, every now and then.
pub(super) fn look_for_started(child: &Child, groups: &mut BTreeSet<u32>, looked: &mut Instant) {
    if looked.elapsed() >= LOOK_FOR_STARTED {
        // While each still has its parent. Those that have gone are
        // forgotten: another process can get their number.
        *groups = find_started(groups);
        groups.insert(child.id());
        *looked = Instant::now();
    }
}

impl Commands {
    /// Ends what runs in `groups`: asks, and kills what is left soon after.
    pub(super) fn end(&self, child: &mut Child, groups: &mut BTreeSet<u32>) {
        let deadline = Instant::now() + LIMIT_GRACE;
        let own = child.id();
        let mut told = BTreeSet::new();
        loop {
            // Asked after, `child` is gone once it has ended.
            let _ = child.try_wait();
            let left = find_started(groups);
            // Those that have gone are forgotten here too.
            groups.clone_from(&left);
            {
                // A stop has to reach these as well.
                let mut running = self.lock();
                running.groups.retain(|g| *g == own || !told.contains(g));
                running.groups.extend(&left);
            }
            if left.is_empty() {
                return;
            }
            if Instant::now() >= deadline {
                signal(&left, "KILL");
                self.lock()
                    .groups
                    .retain(|g| *g == own || !left.contains(g));
                return;
            }
            let new: BTreeSet<u32> = left.difference(&told).copied().collect();
            if !new.is_empty() {
                signal(&new, "TERM");
                // One stopped at the terminal has to go on to hear it.
                signal(&new, "CONT");
                told.extend(new);
            }
            std::thread::sleep(LOOK_EVERY);
        }
    }

    pub(super) fn stop_within(&self, grace: Duration) {
        let asked = {
            let mut running = self.lock();
            running.stopped = true;
            running.groups.clone()
        };
        if asked.is_empty() {
            return;
        }
        // What they started may be in groups of its own, and may outlive
        // whatever would have stopped it: a test runner, or a Spul. Look
        // before asking, while each process still has its parent.
        let mut groups = asked.clone();
        find_started(&mut groups);
        signal(&asked, "TERM");
        // One stopped at the terminal has to go on to hear it.
        signal(&asked, "CONT");
        let deadline = Instant::now() + grace;
        let mut told = asked.clone();
        loop {
            let left = find_started(&mut groups);
            if left.is_empty() {
                return;
            }
            if told.is_disjoint(&left) {
                // Whoever would have stopped these has gone.
                signal(&left, "TERM");
                told.extend(left);
            }
            if Instant::now() >= deadline {
                signal(&groups, "KILL");
                let deadline = Instant::now() + KILL_GRACE;
                while !find_started(&mut groups).is_empty() && Instant::now() < deadline {
                    std::thread::sleep(LOOK_EVERY);
                }
                return;
            }
            std::thread::sleep(LOOK_EVERY);
        }
    }
}

/// Adds to `groups` those of every process that one in them started.
/// Gives those of them in which a process still runs; one that ended and
/// that its parent has not asked after does not.
fn find_started(groups: &mut BTreeSet<u32>) -> BTreeSet<u32> {
    let Some(running) = in_proc().or_else(in_ps) else {
        let reached = |g: &&u32| signal(&BTreeSet::from([**g]), "0");
        return groups.iter().filter(reached).copied().collect();
    };
    let group_of: BTreeMap<u32, u32> = running.iter().map(|(pid, _, g)| (*pid, *g)).collect();
    loop {
        let before = groups.len();
        for (_, parent, group) in &running {
            if group_of.get(parent).is_some_and(|g| groups.contains(g)) {
                groups.insert(*group);
            }
        }
        if groups.len() == before {
            break;
        }
    }
    let left = running.iter().map(|(_, _, group)| *group);
    left.filter(|group| groups.contains(group)).collect()
}

/// The number, parent and group of each process that runs, from Linux's
/// `/proc`: some containers have no `ps`.
fn in_proc() -> Option<Vec<(u32, u32, u32)>> {
    let mut running = Vec::new();
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse().ok()) else {
            continue;
        };
        // One that has ended since has none.
        let Ok(stat) = std::fs::read(entry.path().join("stat")) else {
            continue;
        };
        // After the name, which can hold anything, in brackets.
        let stat = String::from_utf8_lossy(&stat);
        let mut fields = stat.rsplit(')').next()?.split_whitespace();
        let ended = matches!(fields.next()?, "Z" | "X");
        let (parent, group) = (fields.next()?.parse().ok()?, fields.next()?.parse().ok()?);
        if !ended {
            running.push((pid, parent, group));
        }
    }
    (!running.is_empty()).then_some(running)
}

/// The same from `ps`.
fn in_ps() -> Option<Vec<(u32, u32, u32)>> {
    let ps = Command::new("ps")
        .args(["-A", "-o", "pid=,ppid=,pgid=,stat="])
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|ps| ps.status.success())?;
    let process = |line: &str| {
        let mut fields = line.split_whitespace();
        let mut number = || fields.next()?.parse::<u32>().ok();
        let process = (number()?, number()?, number()?);
        (!fields.next()?.starts_with('Z')).then_some(process)
    };
    let said = String::from_utf8_lossy(&ps.stdout);
    Some(said.lines().filter_map(process).collect())
}

/// Sends a signal to process groups with the shell's `kill` (the workspace
/// allows no `unsafe`, and some containers have no other `kill`). `0` sends
/// none and only asks. Whether it reached every one of them.
fn signal(groups: &BTreeSet<u32>, name: &str) -> bool {
    Command::new("sh")
        .args(["-c", r#"kill -s "$0" -- "$@""#, name])
        .args(groups.iter().map(|group| format!("-{group}")))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::{super::*, *};

    fn sh(script: &str) -> Command {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", script]);
        cmd
    }

    #[test]
    fn a_command_reads_its_input_and_leaves_nothing_registered() {
        let commands = Commands::default();
        let out = commands.output(&mut sh("cat; exit 3"), Some(b"hi"));
        let out = out.unwrap();
        assert_eq!((out.stdout, out.status.code()), (b"hi".to_vec(), Some(3)));
        assert!(commands.lock().groups.is_empty());
    }

    #[test]
    fn a_stop_ends_what_runs_and_lets_nothing_start() {
        let commands = Commands::default();
        let running = commands.clone();
        // The shell leaves a child that holds its output open.
        let run = std::thread::spawn(move || running.output(&mut sh("sleep 600 & wait"), None));
        while commands.lock().groups.is_empty() {
            std::thread::sleep(Duration::from_millis(5));
        }
        commands.stop();
        let cut_off = run.join().unwrap().unwrap_err();
        assert_eq!(cut_off.to_string(), "Spul is shutting down");
        assert!(commands.output(&mut sh("true"), None).is_err());
        // A second stop has nothing to wait for.
        commands.stop();
    }

    #[test]
    fn a_command_past_its_limit_is_killed_with_all_it_started() {
        let dir = tempfile::tempdir().unwrap();
        let commands = Commands::default();
        let run = |script: &str| commands.output(sh(script).current_dir(dir.path()), None);
        let start = Instant::now();
        let limited = commands.limit(Duration::from_millis(300));
        // Those it started would write the files well after the limit; the
        // second has a group of its own.
        let err = run(&format!(
            "(sleep 2; touch late) & {} & wait",
            alone("sleep 2; touch later")
        ))
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() < Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(2200));
        assert!(!dir.path().join("late").exists());
        assert!(!dir.path().join("later").exists());
        assert!(limited.stopped());
        drop(limited);
        assert_eq!(run("printf ok").unwrap().stdout, b"ok");
        let limited = commands.limit(Duration::from_secs(60));
        // What it leaves running is stopped too, and is not waited for.
        let start = Instant::now();
        let out = run("(sleep 2; touch left) & printf ok").unwrap();
        assert_eq!(out.stdout, b"ok");
        assert!(start.elapsed() < Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(2200));
        assert!(!dir.path().join("left").exists());
        assert!(!limited.stopped());
    }

    #[test]
    fn a_command_past_its_limit_can_clear_up_but_not_go_on() {
        let dir = tempfile::tempdir().unwrap();
        let commands = Commands::default();
        let run = |script: &str| commands.output(sh(script).current_dir(dir.path()), None);
        let short = commands.limit(Duration::from_secs(1));
        run("trap 'touch cleared; exit' TERM; while :; do sleep 0.05; done").unwrap_err();
        assert!(dir.path().join("cleared").exists());
        let start = Instant::now();
        run("trap '' TERM; while :; do sleep 0.05; done").unwrap_err();
        assert!(start.elapsed() < Duration::from_secs(5));
        drop(short);
        let _limited = commands.limit(Duration::from_secs(60));
        // Nor does what it leaves running, which can clear up too.
        run("sh -c 'trap \"touch left; exit\" TERM; touch up; while :; do sleep 0.05; done' & while [ ! -e up ]; do sleep 0.01; done").unwrap();
        assert!(dir.path().join("left").exists());
    }

    #[test]
    fn a_command_with_a_limit_that_prints_without_end_is_kept_in_part() {
        let commands = Commands::default();
        let limited = commands.limit(Duration::from_secs(60));
        let out = commands
            .output(
                &mut sh("echo first; yes | head -c 50000000; echo last"),
                None,
            )
            .unwrap()
            .stdout;
        assert!(out.len() < MOST_KEPT + 100, "{}", out.len());
        assert!(out.starts_with(b"first\n") && out.ends_with(b"last\n"));
        assert!(String::from_utf8_lossy(&out).contains("[Spul left out"));
        drop(limited);
        // One without a limit is to be read whole.
        let out = commands.output(&mut sh("yes | head -c 50000000"), None);
        assert_eq!(out.unwrap().stdout.len(), 50_000_000);
    }

    #[test]
    fn what_got_away_cannot_print_for_ever() {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().join("pid");
        let commands = Commands::default();
        let _limited = commands.limit(Duration::from_secs(60));
        let yes = alone(&format!("echo $$ > {}; exec yes", at.display()));
        // It leaves its group and its parent at once.
        let script = format!(
            "({yes} &); while [ ! -s {} ]; do sleep 0.01; done",
            at.display()
        );
        commands.output(&mut sh(&script), None).unwrap();
        let start = Instant::now();
        while runs(&at) {
            assert!(start.elapsed() < Duration::from_secs(5), "it still prints");
            std::thread::sleep(LOOK_EVERY);
        }
    }

    #[test]
    fn a_stop_reaches_what_a_command_with_a_limit_left_running() {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().join("pid");
        let commands = Commands::default();
        let limited = commands.limit(Duration::from_secs(60));
        let running = commands.clone();
        let stubborn = alone(&format!(
            "trap \"\" TERM; echo $$ > {}; while :; do sleep 0.05; done",
            at.display()
        ));
        // Seen while its parent runs, which then ends.
        let script = format!("{stubborn} & sleep 1");
        let run = std::thread::spawn(move || running.output(&mut sh(&script), None));
        while commands.lock().groups.len() < 2 {
            std::thread::sleep(Duration::from_millis(5));
        }
        commands.stop_within(Duration::from_millis(100));
        assert!(!runs(&at));
        assert!(run.join().unwrap().is_err());
        assert!(commands.lock().groups.is_empty());
        drop(limited);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn processes_are_found_with_and_without_ps() {
        let mut child = sh("sleep 20").spawn().unwrap();
        for all in [in_proc(), in_ps()] {
            let mut all = all.unwrap().into_iter();
            let (_, parent, _) = all.find(|(pid, ..)| *pid == child.id()).unwrap();
            assert_eq!(parent, std::process::id());
        }
        child.kill().unwrap();
        // Ended, though nobody has asked after it.
        while in_proc()
            .unwrap()
            .iter()
            .any(|(pid, ..)| *pid == child.id())
        {
            std::thread::sleep(Duration::from_millis(5));
        }
        child.wait().unwrap();
    }

    /// A command that runs `script` in a group of its own.
    fn alone(script: &str) -> String {
        let python = "import os, sys; os.setpgid(0, 0); os.execvp('sh', ['sh', '-c', sys.argv[1]])";
        format!("python3 -c \"{python}\" '{script}'")
    }

    #[test]
    fn what_left_the_group_of_a_command_with_a_limit_is_killed_as_it_ends() {
        let dir = tempfile::tempdir().unwrap();
        let commands = Commands::default();
        let _limited = commands.limit(Duration::from_secs(60));
        let script = format!("{} & sleep 1; printf ok", alone("sleep 3; touch left"));
        let out = commands.output(sh(&script).current_dir(dir.path()), None);
        assert_eq!(out.unwrap().stdout, b"ok");
        std::thread::sleep(Duration::from_millis(2500));
        assert!(!dir.path().join("left").exists());
    }

    #[test]
    fn what_a_command_with_a_limit_said_is_kept_though_something_holds_its_output() {
        let commands = Commands::default();
        let _limited = commands.limit(Duration::from_secs(60));
        // Gone from its group and its parent at once, so nothing finds it.
        let script = format!("({} &); echo said; sleep 0.05; exit 3", alone("sleep 4"));
        let out = commands.output(&mut sh(&script), None).unwrap();
        assert_eq!((&*out.stdout, out.status.code()), (&b"said\n"[..], Some(3)));
    }

    #[test]
    fn a_limit_holds_for_a_command_that_never_reads_its_input() {
        let commands = Commands::default();
        let limited = commands.limit(Duration::from_millis(300));
        let start = Instant::now();
        let input = vec![b'x'; 1 << 20];
        let err = commands.output(&mut sh("sleep 4"), Some(&input));
        assert_eq!(err.unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert!(limited.stopped() && start.elapsed() < Duration::from_secs(3));
    }

    /// Whether the process a script named in the file `at` still runs.
    fn runs(at: &std::path::Path) -> bool {
        let pid = std::fs::read_to_string(at).unwrap();
        let ps = Command::new("ps")
            .args(["-o", "stat=", "-p", pid.trim()])
            .output()
            .unwrap();
        let stat = String::from_utf8_lossy(&ps.stdout).trim().to_owned();
        !stat.is_empty() && !stat.starts_with('Z')
    }

    #[test]
    fn a_stop_reaches_what_a_command_started_in_another_group() {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().join("pid");
        let commands = Commands::default();
        let running = commands.clone();
        // Under `set -m` a background job has a group of its own. This one
        // ignores being asked, and holds the output open.
        let script = format!(
            "set -m; sh -c 'trap \"\" TERM; echo $$ > {0}.new; mv {0}.new {0}; while :; do sleep 1; done' & wait",
            at.display()
        );
        let run = std::thread::spawn(move || running.output(&mut sh(&script), None));
        while !at.exists() {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(runs(&at));
        commands.stop_within(Duration::from_millis(200));
        assert!(!runs(&at));
        assert!(run.join().unwrap().is_err());
    }
}
