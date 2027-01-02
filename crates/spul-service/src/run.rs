//! Starting a service and waiting until it is ready, then stopping it. A
//! service is ready when its `ready` path answers `GET` with 2xx or,
//! without one, when its port accepts connections (`spec/services.md`).
//! Its output is kept, so a service that fails to start says why.
//!
//! Its workers start beside it, and nothing says when one is ready.
//!
//! Each starts in a process group of its own (on Unix), so stopping
//! it stops what it started too, as a server under `npm start` is: first
//! with SIGTERM, then, after a grace period, SIGKILL. Windows has no signal
//! that asks, so there they are all ended at once.

use std::collections::{BTreeMap, VecDeque};
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use spul_protocol::tool::{ToolError, ToolResult};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::process::{Child, Command};
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout, timeout_at, Instant};

use crate::otlp;
use crate::plan::{Member, Planned};
use crate::system::CONNECT;
use crate::wrong_port::WrongPort;

#[cfg_attr(windows, path = "run/group_windows.rs")]
#[cfg_attr(not(windows), path = "run/group_unix.rs")]
mod group;
#[cfg_attr(windows, path = "run/program_windows.rs")]
#[cfg_attr(not(windows), path = "run/program_unix.rs")]
mod program;

use group::Group;

/// The trace of the requests that ask whether a service is ready. How many
/// there are depends on how fast it starts, so what carries this trace is no
/// part of what the service did.
pub const READY_TRACE_ID: &str = "706c756d6220726561647920706f6c6c";

/// How long a service has to become ready. One that exits is reported at
/// once; this is for one that still runs, on a machine that may be busy: on
/// GitHub's Windows machines a small service has taken more than 30 s.
pub const READY_TIMEOUT: Duration = Duration::from_secs(60);
/// How long a service has to exit after SIGTERM before it is killed.
pub const STOP_GRACE: Duration = Duration::from_secs(5);
/// How many of its last output lines a service keeps.
const KEEP_LINES: usize = 100;
/// The longest output line kept; longer lines are cut.
const LINE_BYTES: usize = 4096;
/// How often readiness is checked while a service starts.
const READY_EVERY: Duration = Duration::from_millis(25);
/// How long the output readers have to catch up once the service exits.
const DRAIN: Duration = Duration::from_millis(500);

type Output = Arc<Mutex<VecDeque<String>>>;

/// A started service, or one of its workers.
#[derive(Debug)]
pub struct Running {
    pub member: Member,
    process: Process,
}

impl Running {
    /// The process id, while it runs.
    pub fn pid(&self) -> Option<u32> {
        self.process.child.id()
    }

    /// How the process Spul started exited, or `None` while it runs.
    pub fn exited(&mut self) -> Option<ExitStatus> {
        self.process.exited()
    }

    /// Whether it has exited and its port has closed, which on Windows can
    /// come a moment later: until then the port still takes connections.
    pub fn has_gone(&mut self) -> bool {
        self.exited().is_some() && self.process.group.is_closed()
    }

    /// If it has exited, that it did so (`when`), quoting its output.
    pub async fn why_exited(&mut self, when: &str) -> Option<ToolError> {
        self.process.why_exited(when).await
    }

    /// If it has exited, that it did so, quoting what is known of its output.
    pub fn how_exited(&mut self) -> Option<ToolError> {
        let status = self.exited()?;
        Some(failed(&self.process, &format!("exited ({status})")))
    }

    /// The last lines it wrote so far, stdout and stderr together.
    pub fn output(&self) -> Vec<String> {
        lines(&self.process.output)
    }

    /// Stops it and everything it started, and waits until they have gone.
    pub async fn stop(mut self) -> ToolResult<()> {
        self.process.halt().await
    }

    /// Stops it, and returns all it wrote.
    pub async fn stop_and_output(mut self) -> Vec<String> {
        let _ = self.process.halt().await;
        self.process.drain().await;
        self.output()
    }
}

/// A command Spul started, with what it started in turn.
#[derive(Debug)]
pub(crate) struct Process {
    /// What it is, for errors.
    what: String,
    child: Child,
    /// It and what it started. After `child`, so that it is dropped later.
    group: Group,
    output: Output,
    readers: Vec<JoinHandle<()>>,
}

impl Process {
    /// Waits up to `limit` until it exits, then ends whatever it left
    /// running. Anything but success is a tool error that quotes its output.
    pub(crate) async fn succeed(mut self, limit: Duration) -> ToolResult<()> {
        let ended = timeout(limit, self.child.wait()).await;
        let failure = match ended {
            Ok(Ok(status)) if status.success() => None,
            Ok(Ok(status)) => Some(format!("exited ({status})")),
            Ok(Err(e)) => Some(format!("could not be waited for ({e})")),
            Err(_) => Some(format!("did not end within {} s", limit.as_secs_f32())),
        };
        let stopped = self.halt().await;
        self.drain().await;
        match failure {
            Some(what) => Err(failed(&self, &what)),
            None => stopped,
        }
    }

    pub(crate) fn exited(&mut self) -> Option<ExitStatus> {
        self.child.try_wait().ok().flatten()
    }

    async fn why_exited(&mut self, when: &str) -> Option<ToolError> {
        let status = self.exited()?;
        self.drain().await;
        Some(failed(self, &format!("exited ({status}) {when}")))
    }

    async fn halt(&mut self) -> ToolResult<()> {
        self.end(STOP_GRACE).await
    }

    /// Ends it and what it started, after `grace` to do so by themselves.
    pub(crate) async fn end(&mut self, grace: Duration) -> ToolResult<()> {
        self.group.end(&mut self.child, grace).await;
        let stopped = if self.child.try_wait().ok().flatten().is_some() {
            Ok(())
        } else {
            self.child
                .kill()
                .await
                .map_err(|e| ToolError::Internal(format!("cannot stop {}: {e}", self.what)))
        };
        self.group.closed().await;
        stopped
    }

    /// Lets the output readers finish what the service wrote.
    pub(crate) async fn drain(&mut self) {
        for reader in self.readers.drain(..) {
            let _ = timeout(DRAIN, reader).await;
        }
    }
}

fn lines(output: &Output) -> Vec<String> {
    output
        .lock()
        .expect("output lock")
        .iter()
        .cloned()
        .collect()
}

/// Whether a service, or a worker of it, is not given the variable `name` that Spul has.
pub fn is_withheld(name: &str) -> bool {
    name == "PORT"
        || name == "DATABASE_URL"
        || name == "REDIS_URL"
        || name == "MONGODB_URI"
        || name.starts_with("SPUL_")
        // It would send past Spul's proxy what the others do not name.
        || name.eq_ignore_ascii_case("ALL_PROXY")
        // The same, for Node.js's `global-agent` package, which reads no others.
        || name == "GLOBAL_AGENT_HTTP_PROXY"
        || name == "GLOBAL_AGENT_HTTPS_PROXY"
        || otlp::OVERRIDES.contains(&name)
}

/// Starts `planned` with `vars` added to Spul's own environment, less what
/// [`is_withheld`]: `PORT`, `DATABASE_URL`, `REDIS_URL`, `MONGODB_URI`, the
/// variables that name a proxy past Spul's, every `SPUL_` variable Spul itself has and those
/// that would keep its spans from Spul ([`otlp::OVERRIDES`]). It waits up to
/// `limit` for it to be ready. A port already taken, a service that exits
/// first or one not ready in time (which is stopped) is a tool error that
/// quotes its output.
pub async fn start(
    planned: &Planned,
    vars: &BTreeMap<String, String>,
    limit: Duration,
) -> ToolResult<Running> {
    let service = &planned.service;
    let port = planned.port()?;
    // One that Spul gave it was free a moment ago.
    if service.port.is_some() && accepts(port).await.is_some() {
        return Err(ToolError::Internal(format!(
            "service {0}: port {port} is already taken by another process, such as the app on its \
             own or another Spul: stop it, or take the port out of [services.{0}] if the app can \
             listen on the one that PORT names",
            planned.name
        )));
    }
    let member = Member::start(&planned.name);
    let process = Process::spawn(
        member.to_string(),
        &planned.with_port(&service.start)?,
        &planned.dir,
        vars,
    )?;
    let mut running = Running { member, process };
    running.process.group.listens_on(port);
    let deadline = Instant::now() + limit;
    let mut wrong = WrongPort::of(planned, port, vars, limit / 4);
    loop {
        if let Some(why) = running.why_exited("before it was ready").await {
            return Err(match wrong.taken(&running.output()) {
                Some(taken) => failed(&running.process, &format!("exited: it {taken}")),
                None => why,
            });
        }
        let ready = timeout_at(deadline, is_ready(port, service.ready.as_deref())).await;
        if ready == Ok(true) {
            return Ok(running);
        }
        if let Some(wrong) = wrong.look(&running.output()).await {
            let _ = running.process.halt().await;
            running.process.drain().await;
            return Err(failed(&running.process, &wrong));
        }
        if Instant::now() >= deadline {
            let elsewhere = wrong.at_last(&running.output()).await;
            let _ = running.process.halt().await;
            running.process.drain().await;
            let late = format!("was not ready within {} s", limit.as_secs_f32());
            return Err(failed(
                &running.process,
                &elsewhere.map_or(late.clone(), |e| format!("{late}: it {e}")),
            ));
        }
        sleep(READY_EVERY).await;
    }
}

/// Starts `planned`'s worker of this place as [`start`] does its service,
/// with `vars`, and does not wait for it.
pub fn start_worker(
    planned: &Planned,
    worker: usize,
    vars: &BTreeMap<String, String>,
) -> ToolResult<Running> {
    let member = Member::worker(&planned.name, worker);
    let command = planned.workers().get(worker);
    let command = command.map(Vec::as_slice).unwrap_or_default();
    let command = planned.with_port(command)?;
    let process = Process::spawn(member.to_string(), &command, &planned.dir, vars)?;
    Ok(Running { member, process })
}

impl Process {
    /// Starts a command in `dir`, with `vars` added to Spul's own environment
    /// less what [`is_withheld`]. `what` names it in errors.
    pub(crate) fn spawn(
        what: String,
        command: &[String],
        dir: &Path,
        vars: &BTreeMap<String, String>,
    ) -> ToolResult<Process> {
        let (program, args) = command
            .split_first()
            .ok_or_else(|| ToolError::Internal(format!("{what} has no command")))?;
        Process::start(what.clone(), program, args, dir, vars).map_err(|e| {
            ToolError::Internal(format!(
                "cannot start {what} ({program} in {}): {e}",
                dir.display()
            ))
        })
    }

    /// As [`Process::spawn`], for a caller that says itself why it cannot.
    pub(crate) fn start(
        what: String,
        program: &str,
        args: &[String],
        dir: &Path,
        vars: &BTreeMap<String, String>,
    ) -> std::io::Result<Process> {
        let mut command = Command::new(program::found(program, dir, vars));
        command
            .args(args)
            .current_dir(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for (name, _) in std::env::vars_os() {
            let name = name.to_string_lossy();
            if is_withheld(&name) {
                command.env_remove(name.as_ref());
            }
        }
        // So that tools do not ask for news of themselves in a test.
        for (name, value) in [
            ("npm_config_update_notifier", "false"),
            ("NO_UPDATE_NOTIFIER", "1"),
        ] {
            if std::env::var_os(name).is_none() {
                command.env(name, value);
            }
        }
        command.envs(vars);
        group::start_in_one(&mut command);
        let mut child = command.spawn()?;
        let group = Group::of(&mut child, &what);
        let output: Output = Arc::new(Mutex::new(VecDeque::new()));
        let mut readers = Vec::new();
        if let Some(out) = child.stdout.take() {
            readers.push(keep(out, output.clone()));
        }
        if let Some(err) = child.stderr.take() {
            readers.push(keep(err, output.clone()));
        }
        Ok(Process {
            what,
            child,
            group,
            output,
            readers,
        })
    }
}

pub(crate) fn failed(process: &Process, what: &str) -> ToolError {
    failed_saying(process, what, |_| true)
}

/// The same, quoting only the lines that `tells` picks, or all of them if it
/// picks none.
pub(crate) fn failed_saying(
    process: &Process,
    what: &str,
    tells: impl Fn(&str) -> bool,
) -> ToolError {
    let mut lines = lines(&process.output);
    if lines.iter().any(|line| tells(line)) {
        lines.retain(|line| tells(line));
    }
    let tail = if lines.is_empty() {
        "(no output)".to_string()
    } else {
        lines.join("\n")
    };
    ToolError::Internal(format!("{} {what}; its output:\n{tail}", process.what))
}

/// Reads a stream to its end, keeping its last lines, whatever bytes they
/// hold: a reader that stopped would leave the service writing to a closed
/// pipe.
fn keep(stream: impl AsyncRead + Unpin + Send + 'static, output: Output) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut reader = BufReader::new(stream);
        let mut line = Vec::new();
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            while line.last().is_some_and(|b| *b == b'\n' || *b == b'\r') {
                line.pop();
            }
            line.truncate(LINE_BYTES);
            let text = String::from_utf8_lossy(&line).into_owned();
            let mut kept = output.lock().expect("output lock");
            if kept.len() == KEEP_LINES {
                kept.pop_front();
            }
            kept.push_back(text);
        }
    })
}

/// A connection to `port` on the loopback, IPv4 or IPv6, if it accepts one.
pub(crate) async fn accepts(port: u16) -> Option<TcpStream> {
    for host in ["127.0.0.1", "::1"] {
        if let Ok(Ok(stream)) = timeout(CONNECT, TcpStream::connect((host, port))).await {
            return Some(stream);
        }
    }
    None
}

/// Whether the service on `port` is ready: its `ready` path answers 2xx,
/// or, without one, its port accepts a connection.
async fn is_ready(port: u16, ready: Option<&str>) -> bool {
    let Some(mut stream) = accepts(port).await else {
        return false;
    };
    let Some(path) = ready else { return true };
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: localhost:{port}\r\n\
         traceparent: 00-{READY_TRACE_ID}-706c756d62000001-01\r\nConnection: close\r\n\r\n"
    );
    if stream.write_all(request.as_bytes()).await.is_err() {
        return false;
    }
    let mut head = [0u8; 12];
    match timeout(Duration::from_secs(5), stream.read_exact(&mut head)).await {
        Ok(Ok(_)) => {
            let status = String::from_utf8_lossy(&head);
            status.starts_with("HTTP/1.") && status.as_bytes().get(9) == Some(&b'2')
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::is_withheld;

    #[test]
    fn a_service_is_not_told_of_the_machines_own_proxy() {
        for name in [
            "ALL_PROXY",
            "all_proxy",
            "GLOBAL_AGENT_HTTP_PROXY",
            "GLOBAL_AGENT_HTTPS_PROXY",
        ] {
            assert!(is_withheld(name), "{name}");
        }
        assert!(!is_withheld("GLOBAL_AGENT_FORCE_GLOBAL_AGENT"));
    }
}
