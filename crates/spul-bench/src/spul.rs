//! The `spul` being measured: its daemon, driven over the protocol as any
//! client drives it, and what it noted in its timings file.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use spul_protocol::protocol::{Method, Response, JSONRPC};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    net::TcpStream,
    process::{Child, Command},
};
use tokio_tungstenite::{tungstenite::Message, MaybeTlsStream, WebSocketStream};

use crate::system;

/// How long a daemon gets to close its browsers when it is stopped.
const STOPPING: Duration = Duration::from_secs(20);

/// The binary to measure, and the browser it is to drive.
#[derive(Debug, Clone)]
pub struct Spul {
    pub binary: PathBuf,
    /// The checkout it was built from, whose service probes it uses.
    pub checkout: PathBuf,
    /// Chrome or Firefox, by the name SPUL_BROWSER takes; none for a
    /// measurement that opens no app.
    pub browser: Option<String>,
}

impl Spul {
    /// `spul` with `args` in `repo`, held to nothing by a daemon above it.
    pub fn command(&self, repo: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(&self.binary);
        command
            .args(args)
            .current_dir(repo)
            .env("SPUL_BIN", &self.binary)
            .env(
                "SPUL_PROBE_NODE",
                self.checkout.join("probe/node/dist/probe.js"),
            )
            .env("SPUL_PROBE_PYTHON", self.checkout.join("probe/python/src"))
            .env("SPUL_PROBE_RUBY", self.checkout.join("probe/ruby/lib"))
            .kill_on_drop(true);
        for name in [
            "SPUL_URL",
            "SPUL_DAEMON",
            "SPUL_CAPABILITIES",
            "SPUL_RECORD_TAPES",
            "SPUL_DEP_HASH",
            "SPUL_TIMINGS",
            "SPUL_TIMINGS_FILE",
            "NODE_TEST_CONTEXT",
        ] {
            command.env_remove(name);
        }
        if let Some(browser) = &self.browser {
            command.env("SPUL_BROWSER", browser);
        }
        command
    }

    /// Starts a daemon in `repo` and connects to it.
    pub async fn up(&self, repo: &Path) -> Result<Daemon, String> {
        let notes = tempfile::NamedTempFile::new()
            .map_err(|e| format!("cannot make a timings file: {e}"))?;
        let mut command = self.command(repo, &["up", "--listen", "127.0.0.1:0"]);
        system::can_be_stopped(&mut command);
        let mut process = command
            .env("SPUL_TIMINGS_FILE", notes.path())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot start {}: {e}", self.binary.display()))?;
        let mut lines = BufReader::new(process.stdout.take().expect("stdout is piped")).lines();
        let url = loop {
            match lines.next_line().await {
                Ok(Some(line)) => {
                    if let Some((_, url)) = line.split_once("listening on ") {
                        break url.trim().to_owned();
                    }
                }
                _ => return Err("spul up ended before it listened".to_owned()),
            }
        };
        tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
        let (socket, _) = tokio_tungstenite::connect_async(&url)
            .await
            .map_err(|e| format!("cannot reach the daemon at {url}: {e}"))?;
        Ok(Daemon {
            process,
            socket,
            notes,
            next_id: 1,
        })
    }
}

/// A running `spul up`.
pub struct Daemon {
    process: Child,
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    notes: tempfile::NamedTempFile,
    next_id: u64,
}

impl Daemon {
    pub async fn call(&mut self, method: Method, params: Value) -> Result<Value, String> {
        let name = method.as_str();
        let lost = |e: &dyn std::fmt::Display| format!("{name}: lost the daemon: {e}");
        let id = self.next_id;
        self.next_id += 1;
        let request = json!({"jsonrpc": JSONRPC, "id": id, "method": name, "params": params});
        self.socket
            .send(Message::Text(request.to_string().into()))
            .await
            .map_err(|e| lost(&e))?;
        loop {
            let text = match self.socket.next().await {
                Some(Ok(Message::Text(text))) => text,
                Some(Ok(_)) => continue,
                Some(Err(e)) => return Err(lost(&e)),
                None => return Err(lost(&"the connection closed")),
            };
            match serde_json::from_str(&text).map_err(|e| lost(&e))? {
                Response::Ok(ok) if ok.id == id => return Ok(ok.result),
                Response::Err(err) if err.id.is_none() || err.id == Some(id) => {
                    return Err(format!("{name}: {}", err.error.message))
                }
                _ => continue,
            }
        }
    }

    /// The daemon's round trips to the browser before and after the last
    /// answered `method`. A call is noted before it is answered, so its line is
    /// there.
    pub fn round_trips(&self, method: Method) -> Result<[u64; 2], String> {
        let notes = std::fs::read_to_string(self.notes.path())
            .map_err(|e| format!("cannot read the timings file: {e}"))?;
        round_trips(&notes, method)
    }
}

impl Daemon {
    /// Stops the daemon, and gives what it and every daemon the tests it ran
    /// started asked of the browser: `browser_starts` or `round_trips`.
    pub async fn asked_in_all(mut self, what: &str) -> Result<u64, String> {
        self.stop();
        let asked = Instant::now();
        loop {
            let notes = std::fs::read_to_string(self.notes.path())
                .map_err(|e| format!("cannot read the timings file: {e}"))?;
            // A suite stops the daemon it started and does not wait for it.
            match asked_in_all(&notes, what) {
                Err(_) if asked.elapsed() < STOPPING => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                all => return all,
            }
        }
    }

    /// The memory the daemon and all it started hold, in bytes. What
    /// processes share, as a browser's do, is counted once between them on
    /// Linux. Windows does not say how many share it, so there it is left out.
    pub fn memory(&self) -> Result<u64, String> {
        let root = self.process.id().ok_or("the daemon has ended")?;
        system::memory_of(root)
    }
}

/// The total of each process's last `end` line, once every daemon that noted
/// a call has one.
fn asked_in_all(notes: &str, what: &str) -> Result<u64, String> {
    let mut ends: BTreeMap<u64, Option<u64>> = BTreeMap::new();
    for line in notes.lines() {
        let line: Value =
            serde_json::from_str(line).map_err(|e| format!("a timings line is not JSON: {e}"))?;
        let pid = line["pid"].as_u64().ok_or("a timings line has no pid")?;
        let end = ends.entry(pid).or_default();
        if line["end"] == true {
            *end = line[what][1].as_u64();
        }
    }
    let known: Vec<u64> = ends.values().flatten().copied().collect();
    if known.is_empty() || known.len() < ends.len() {
        return Err("a daemon has not noted what it asked of the browser in all".to_owned());
    }
    Ok(known.iter().sum())
}

/// Stops the daemon as Ctrl-C does, or on Windows by closing its input, so that it closes its browsers and ends
/// the commands it runs, however the measuring ended. Killed outright, it
/// would leave them behind, to slow what is measured next.
impl Drop for Daemon {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Daemon {
    fn stop(&mut self) {
        let Some(pid) = self.process.id() else {
            return;
        };
        system::ask_to_stop(&mut self.process, pid);
        let asked = Instant::now();
        while asked.elapsed() < STOPPING {
            if !matches!(self.process.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        eprintln!("spul-bench: a daemon did not stop, so it is killed");
    }
}

fn round_trips(notes: &str, method: Method) -> Result<[u64; 2], String> {
    let noted: Value = notes
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|line| line["call"] == method.as_str())
        .ok_or_else(|| format!("this spul noted no {}", method.as_str()))?;
    let at = |i: usize| noted["round_trips"][i].as_u64();
    match (at(0), at(1)) {
        (Some(before), Some(after)) => Ok([before, after]),
        _ => Err(format!(
            "this spul noted no round trips for {}",
            method.as_str()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_total_waits_for_each_daemon_to_say_it_ended() {
        let call = |pid| format!("{{\"pid\":{pid},\"call\":\"session.new\"}}\n");
        let end = |pid, n| format!("{{\"pid\":{pid},\"end\":true,\"browser_starts\":[0,{n}]}}\n");
        let notes = call(1) + &call(2) + &end(2, 1);
        assert!(asked_in_all(&notes, "browser_starts").is_err());
        assert_eq!(asked_in_all(&(notes + &end(1, 3)), "browser_starts"), Ok(4));
        assert!(asked_in_all("", "browser_starts").is_err());
    }

    #[test]
    fn round_trips_are_those_of_the_last_call_of_the_method() {
        let notes = "{\"call\":\"act.perform\",\"round_trips\":[3,12]}\n\
                     {\"call\":\"act.perform\",\"round_trips\":[12,20]}\n\
                     {\"command\":\"npm test\"}\n\
                     {\"call\":\"tree.get\",\"round_trips\":[20,21]}\n";
        assert_eq!(round_trips(notes, Method::ActPerform), Ok([12, 20]));
        assert!(round_trips(notes, Method::SessionNew).is_err());
    }
}
