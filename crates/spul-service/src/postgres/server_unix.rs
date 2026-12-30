//! The server as Spul's own child, which signals stop.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use spul_protocol::tool::ToolResult;
use tokio::process::{Child, Command};
use tokio::time::{sleep, timeout, Instant};

use super::internal;

/// How long the server has to accept connections once started.
const START_TIMEOUT: Duration = Duration::from_secs(30);
/// How often that is checked.
const START_EVERY: Duration = Duration::from_millis(5);
/// How long the server has to stop before it is killed.
const STOP_GRACE: Duration = Duration::from_secs(5);
/// How long it has when its data is kept, which it then writes out first.
const FINISH_GRACE: Duration = Duration::from_secs(30);
/// How long dropping a server waits for it to stop before it is killed.
const DROP_GRACE: Duration = Duration::from_secs(1);

/// How long a stopped server's directory has to be deleted: once is enough.
pub(super) const DELETE_GRACE: Duration = Duration::ZERO;

/// Where each version of Postgres is installed, by its number.
pub(super) fn installed() -> PathBuf {
    "/usr/lib/postgresql".into()
}

/// What `psql` said, as it is.
pub(super) fn lines(said: &str) -> String {
    said.to_owned()
}

/// Starts the server on `port` and waits until it accepts connections.
pub(super) async fn serve(bin: &Path, dir: &Path, data: &Path, port: u16) -> ToolResult<Server> {
    let path = dir.join("log");
    let log = std::fs::File::create(&path)
        .map_err(|e| internal(format!("cannot write {}: {e}", path.display())))?;
    let server = Command::new(bin.join("postgres"))
        .arg("-D")
        .arg(data)
        .arg("-k")
        .arg(dir)
        .args(["-p", &port.to_string()])
        .args(["-c", "listen_addresses=127.0.0.1"])
        .args(["-c", "fsync=off"])
        .args(["-c", "synchronous_commit=off"])
        .args(["-c", "full_page_writes=off"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| internal(format!("cannot start Postgres: {e}")))?;
    let mut server = Server(server);
    let deadline = Instant::now() + START_TIMEOUT;
    let why = loop {
        if let Some(status) = server.0.try_wait().ok().flatten() {
            break format!("exited ({status}) before it accepted connections");
        }
        // What `pg_ctl` waits for too. It is in this server's own directory:
        // another one may have taken the port, and would answer there.
        let status = std::fs::read_to_string(data.join("postmaster.pid"));
        if status.is_ok_and(|s| s.lines().nth(7).is_some_and(|l| l.trim() == "ready")) {
            return Ok(server);
        }
        if Instant::now() >= deadline {
            server.halt().await;
            break format!("did not accept connections in {START_TIMEOUT:?}");
        }
        sleep(START_EVERY).await;
    };
    let log = std::fs::read_to_string(&path).unwrap_or_default();
    Err(internal(format!(
        "Postgres {why}; its log:\n{}",
        log.trim_end()
    )))
}

/// The server's process, stopped by SIGQUIT, Postgres's immediate shutdown:
/// it does not wait for clients, and unlike a kill it frees the server's
/// shared memory, which outlives the process.
#[derive(Debug)]
pub(super) struct Server(Child);

impl Server {
    /// Shuts the server down cleanly, so that its data is whole on disk.
    pub(super) async fn finish(&mut self) -> ToolResult<()> {
        self.signal("INT");
        match timeout(FINISH_GRACE, self.0.wait()).await {
            Ok(Ok(status)) if status.success() => Ok(()),
            Ok(Ok(status)) => Err(internal(format!("Postgres did not shut down: {status}"))),
            Ok(Err(e)) => Err(internal(format!("Postgres did not shut down: {e}"))),
            Err(_) => Err(internal(format!(
                "Postgres did not shut down in {FINISH_GRACE:?}"
            ))),
        }
    }

    pub(super) async fn halt(&mut self) {
        self.quit();
        if timeout(STOP_GRACE, self.0.wait()).await.is_err() {
            let _ = self.0.kill().await;
        }
    }

    fn quit(&self) {
        self.signal("QUIT");
    }

    fn signal(&self, signal: &str) {
        // No id once it has been waited for, so no other process is hit.
        if let Some(pid) = self.0.id() {
            let _ = std::process::Command::new("kill")
                .args([&format!("-{signal}"), &pid.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.quit();
        let deadline = std::time::Instant::now() + DROP_GRACE;
        while matches!(self.0.try_wait(), Ok(None)) {
            if std::time::Instant::now() >= deadline {
                let _ = self.0.start_kill();
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
