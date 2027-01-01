//! How long each tool command takes. With `SPUL_TIMINGS` set (CI sets
//! it), every cargo, npm, Python and Ruby command Spul runs is logged to stderr
//! with its time, so a slow run says where the time went. With
//! `SPUL_LOG_DIR` set, each command's output is also kept there, one file
//! per command, so CI can show what a test printed after the run. The file
//! fills as the command runs, so a run that is stopped leaves what it said.
//!
//! With `SPUL_TIMINGS_FILE` set, each command and each call a daemon answers
//! is also a line of JSON at the end of that file, written when it ends:
//!
//! ```json
//! {"at":1798063965123.4,"ms":84.1,"pid":4211,"call":"act.perform","round_trips":[120,129],"browser_starts":[1,1]}
//! {"at":1798063966001.0,"ms":912.7,"pid":4211,"command":"npm run test"}
//! {"at":1798063967444.2,"ms":0.0,"pid":4211,"end":true,"round_trips":[0,140],"browser_starts":[0,1]}
//! ```
//!
//! `at` is when it started, in milliseconds since 1970, and `pid` the `spul`
//! that ran it: a test can start a daemon of its own, which writes to the
//! same file. The two counts are those of the whole process before and after
//! the call, so calls that overlap share what either asked of the browser, and
//! `test.run` includes what its tests asked of the same daemon. What a process
//! asked in all is on its last `end` line, written when its engine has shut
//! down. A call whose client left before the answer has `"unanswered":true`.
//! Only daemons are counted: a cargo test that starts a browser itself is not.
//! Keep the file out of the sources, where a package's hash would cover it.

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::Commands;

/// Runs `cmd` like [`Command::output`], among `commands` and with `input` on
/// its stdin, logging its time when `SPUL_TIMINGS` is set.
pub(crate) fn output(
    commands: &Commands,
    tool: &str,
    cmd: &mut Command,
    input: Option<&[u8]>,
) -> io::Result<Output> {
    let dir = std::env::var_os("SPUL_LOG_DIR").filter(|dir| !dir.is_empty());
    logged(commands, tool, cmd, input, dir.as_deref().map(Path::new))
}

/// What [`output`] does, with the command's log in `dir`, if there is one.
fn logged(
    commands: &Commands,
    tool: &str,
    cmd: &mut Command,
    input: Option<&[u8]>,
    dir: Option<&Path>,
) -> io::Result<Output> {
    let start = Instant::now();
    let label = std::iter::once(tool.to_owned())
        .chain(cmd.get_args().map(|a| a.to_string_lossy().into_owned()))
        .collect::<Vec<_>>()
        .join(" ");
    let cannot = |e: io::Error| eprintln!("spul: cannot keep the {tool} log in {dir:?}: {e}");
    let log = dir.and_then(|dir| {
        let log = Log::new(dir, tool, cmd.get_args()).map_err(cannot).ok()?;
        Some(Arc::new(log))
    });
    let out = timed(commands, &label, cmd, input, log.clone());
    if std::env::var_os("SPUL_TIMINGS").is_some_and(|v| !v.is_empty()) {
        eprintln!("{}", line(tool, cmd.get_args(), start.elapsed()));
    }
    if let (Some(log), Ok(out)) = (log, &out) {
        if let Err(e) = log.done(out) {
            cannot(e);
        }
    }
    out
}

/// Runs `cmd` like [`output`], noting its time under `label` in the timings
/// file alone: for the small commands Spul runs to find things out, and those
/// whose arguments say little.
pub(crate) fn noted(
    commands: &Commands,
    label: &str,
    cmd: &mut Command,
    input: Option<&[u8]>,
) -> io::Result<Output> {
    timed(commands, label, cmd, input, None)
}

fn timed(
    commands: &Commands,
    label: &str,
    cmd: &mut Command,
    input: Option<&[u8]>,
    log: Option<Arc<Log>>,
) -> io::Result<Output> {
    let (at, start) = (SystemTime::now(), Instant::now());
    let out = commands.output_to(cmd, input, log);
    note(at, start.elapsed(), json!({ "command": label }));
    out
}

/// The file `SPUL_TIMINGS_FILE` names, if it names one.
pub fn file() -> Option<PathBuf> {
    std::env::var_os("SPUL_TIMINGS_FILE")
        .filter(|file| !file.is_empty())
        .map(PathBuf::from)
}

/// Adds a line to the timings file, if there is one: `what`, an object, with
/// when it started and how long it took. A line that cannot be written is
/// reported and lost; the work it is about goes on.
pub fn note(at: SystemTime, took: Duration, what: Value) {
    let Some(file) = file() else { return };
    let at = at.duration_since(UNIX_EPOCH).unwrap_or_default();
    let mut line = json!({
        "at": at.as_secs_f64() * 1000.0,
        "ms": took.as_secs_f64() * 1000.0,
        "pid": std::process::id(),
    });
    if let (Value::Object(line), Value::Object(what)) = (&mut line, what) {
        line.extend(what);
    }
    // One write to a file open for appending, so lines of several processes
    // do not mix.
    let written = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&file)
        .and_then(|mut f| f.write_all(format!("{line}\n").as_bytes()));
    if let Err(e) = written {
        eprintln!("spul: cannot note a time in {}: {e}", file.display());
    }
}

/// The log line for one command: `spul: <secs>s <tool> <args>`.
pub(crate) fn line<'a>(
    tool: &str,
    args: impl IntoIterator<Item = &'a OsStr>,
    took: Duration,
) -> String {
    let mut line = format!("spul: {:>6.1}s {tool}", took.as_secs_f64());
    for a in args {
        line.push(' ');
        line.push_str(&a.to_string_lossy());
    }
    line
}

/// The file that keeps what one command says.
#[derive(Debug)]
pub(crate) struct Log {
    file: File,
    /// The command line, which the file starts with.
    command: String,
    /// How much was added while it runs.
    added: AtomicUsize,
}

/// The most a log takes while its command runs: broken code can print without
/// end, and nothing shortens the log of a command that is stopped for that.
const MOST_ADDED: usize = 32 << 20;

impl Log {
    /// A new file in `dir`, named after the command and numbered so a rerun
    /// keeps its own.
    fn new<'a>(
        dir: &Path,
        tool: &str,
        args: impl IntoIterator<Item = &'a OsStr>,
    ) -> io::Result<Log> {
        let args: Vec<String> = args
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let mut slug: String = std::iter::once(tool.to_string())
            .chain(args.iter().cloned())
            .collect::<Vec<_>>()
            .join("-")
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        slug.truncate(120);
        std::fs::create_dir_all(dir)?;
        let command = format!("$ {tool} {}\n", args.join(" "));
        for n in 1.. {
            let path = dir.join(format!("{n:04}-{slug}.log"));
            match File::options().write(true).create_new(true).open(&path) {
                Ok(mut file) => {
                    file.write_all(command.as_bytes())?;
                    return Ok(Log {
                        file,
                        command,
                        added: AtomicUsize::new(0),
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        unreachable!("some number is free")
    }

    /// Adds what the command said on either output. Should that fail, so does
    /// [`Log::done`], which says it.
    pub(crate) fn add(&self, part: &[u8]) {
        let before = self.added.fetch_add(part.len(), Ordering::Relaxed);
        if before < MOST_ADDED {
            let _ = (&self.file).write_all(part);
            if before + part.len() >= MOST_ADDED {
                let _ = (&self.file).write_all(b"\n[Spul left out what came after this]\n");
            }
        }
    }

    /// Puts all it said there instead, now that it has ended: its stdout,
    /// then its stderr.
    fn done(&self, out: &Output) -> io::Result<()> {
        let mut text = self.command.clone().into_bytes();
        text.extend_from_slice(b"--- stdout\n");
        text.extend_from_slice(&out.stdout);
        text.extend_from_slice(b"\n--- stderr\n");
        text.extend_from_slice(&out.stderr);
        let mut file = &self.file;
        file.seek(SeekFrom::Start(0))?;
        file.set_len(0)?;
        file.write_all(&text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_log_holds_the_command_and_both_streams_under_a_new_name() {
        let dir = tempfile::tempdir().unwrap();
        let out = Output {
            status: Command::new("true").status().unwrap(),
            stdout: b"ok 1 - a test\n".to_vec(),
            stderr: b"spul daemon listening\n".to_vec(),
        };
        let args = ["test", "--workspace=@spul/e2e"].map(OsStr::new);
        for _ in 0..2 {
            let log = Log::new(dir.path(), "npm", args).unwrap();
            log.add(b"what it said as it ran\n");
            log.done(&out).unwrap();
        }
        let logs = std::fs::read_dir(dir.path()).unwrap();
        let logs: Vec<_> = logs.map(|f| f.unwrap().path()).collect();
        assert_eq!(logs.len(), 2, "a rerun keeps its own log");
        let first = &logs[0];
        let name = first.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.ends_with("npm-test---workspace--spul-e2e.log"),
            "{name}"
        );
        let text = std::fs::read_to_string(first).unwrap();
        assert!(
            text.starts_with("$ npm test --workspace=@spul/e2e\n"),
            "{text}"
        );
        assert!(text.contains("ok 1 - a test"), "{text}");
        assert!(text.contains("spul daemon listening"), "{text}");
        // In order now, and not twice.
        assert!(!text.contains("as it ran"), "{text}");
    }

    /// A run on CI that takes too long is stopped with its Spul, and the log is
    /// all there is to say how far it got.
    #[cfg(unix)]
    #[test]
    fn a_log_has_what_a_command_said_while_it_still_runs() {
        let dir = tempfile::tempdir().unwrap();
        // It ends once its log has both lines. The script never has them in one
        // piece, as the log starts with the script.
        let script = "printf 'on %s\\n' stdout; printf 'on %s\\n' stderr >&2
            until grep -q 'on std''out' *.log && grep -q 'on std''err' *.log; do :; done";
        let mut cmd = Command::new("sh");
        cmd.args(["-c", script]).current_dir(dir.path());
        let commands = Commands::default();
        let _limit = commands.limit(Duration::from_secs(20));
        logged(&commands, "sh", &mut cmd, None, Some(dir.path())).unwrap();
    }

    #[test]
    fn a_log_of_a_command_that_prints_without_end_stops_growing() {
        let dir = tempfile::tempdir().unwrap();
        let log = Log::new(dir.path(), "yes", []).unwrap();
        let part = vec![b'y'; 1 << 20];
        for _ in 0..40 {
            log.add(&part);
        }
        let size = log.file.metadata().unwrap().len();
        assert!((32 << 20..33 << 20).contains(&size), "{size}");
    }

    #[test]
    fn a_line_names_the_command_and_its_time_in_seconds() {
        let args = ["nextest", "run", "-p", "spul-build"].map(OsStr::new);
        assert_eq!(
            line("cargo", args, Duration::from_millis(12_345)),
            "spul:   12.3s cargo nextest run -p spul-build"
        );
        assert_eq!(
            line("npm", [OsStr::new("test")], Duration::from_millis(400)),
            "spul:    0.4s npm test"
        );
    }
}
