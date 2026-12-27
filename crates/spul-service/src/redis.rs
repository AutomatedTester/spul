//! The Redis server of one of a slice's databases (`spec/services.md`,
//! "Redis"): empty, on a free port of the loopback, and keeping nothing on
//! disk. Each database has a server of its own, thrown away when it stops.
//!
//! It is the `redis-server` on the `PATH`, or the program that
//! `SPUL_REDIS_SERVER` names. Redis has no build of its own for Windows, where
//! a server that works alike will do.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use spul_protocol::tool::{ToolError, ToolResult};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::{sleep, timeout, Instant};

use crate::postgres::{free_port, Directory};
use crate::run::{failed, Process};

/// How often a start is tried again on another port, when something else
/// took the free one first.
const PORT_TRIES: usize = 3;
/// How long the server has to answer once started.
const START_TIMEOUT: Duration = Duration::from_secs(30);
/// How often that is checked, and how long one try may take.
const START_EVERY: Duration = Duration::from_millis(5);
const ANSWER: Duration = Duration::from_secs(1);

/// A running server. Dropping it stops the server.
#[derive(Debug)]
pub struct Redis {
    // Before its directory, so that it has stopped when that goes.
    server: Process,
    port: u16,
    dir: Directory,
}

fn internal(message: String) -> ToolError {
    ToolError::Internal(message)
}

impl Redis {
    /// Starts an empty server for the database `name`. A machine without
    /// Redis is a tool error that says so.
    pub async fn start(name: &str) -> ToolResult<Redis> {
        let program = program()?;
        let mut last = None;
        for _ in 0..PORT_TRIES {
            match Redis::on(name, &program, free_port("Redis")?, START_TIMEOUT).await {
                Ok(redis) => return Ok(redis),
                Err(Failed::Exited(e)) => last = Some(e),
                Err(Failed::Otherwise(e)) => return Err(e),
            }
        }
        Err(last.expect("at least one try"))
    }

    /// Runs `program` on `port`, which has `limit` to answer.
    async fn on(name: &str, program: &Path, port: u16, limit: Duration) -> Result<Redis, Failed> {
        let dir = Directory::new("spul-redis-")?;
        let port_arg = port.to_string();
        let args = ["--port", &port_arg, "--bind", "127.0.0.1"];
        let args = args.into_iter().chain(["--save", "", "--appendonly", "no"]);
        let args: Vec<String> = args.map(str::to_owned).collect();
        let what = format!("the Redis server of database {name}");
        let command = program.to_string_lossy();
        // In a group of its own, as a service is: whatever a launcher starts
        // stops with it, and a Ctrl-C in the terminal leaves it to Spul.
        let server = Process::start(what, &command, &args, dir.path(), &BTreeMap::new())
            .map_err(|e| cannot_start(name, program, &e))?;
        let mut redis = Redis { server, port, dir };
        let deadline = Instant::now() + limit;
        let mut said = String::new();
        loop {
            if let Some(status) = redis.server.exited() {
                redis.server.drain().await;
                let why = format!("exited ({status}) before it answered");
                return Err(Failed::Exited(failed(&redis.server, &why)));
            }
            match timeout(ANSWER, redis.answers()).await {
                Ok(Ok(None)) => return Ok(redis),
                Ok(Ok(Some(other))) => said = format!(", but said {other:?}"),
                _ => {}
            }
            if Instant::now() >= deadline {
                let why = format!("did not say where it runs in {limit:?}{said}");
                return Err(Failed::Otherwise(failed(&redis.server, &why)));
            }
            sleep(START_EVERY).await;
        }
    }

    /// Asks what answers on the port for the directory it runs in, as another
    /// server may have taken the port. `None` if it is this one, or else what
    /// it said.
    async fn answers(&self) -> std::io::Result<Option<String>> {
        let mut server = TcpStream::connect(("127.0.0.1", self.port)).await?;
        server.write_all(b"CONFIG GET dir\r\n").await?;
        let own = self.dir.path().file_name().unwrap_or_default();
        let own = own.to_string_lossy();
        let mut answer = Vec::new();
        loop {
            let ended = server.read_buf(&mut answer).await? == 0;
            let text = String::from_utf8_lossy(&answer);
            if text.contains(&*own) {
                return Ok(None);
            }
            // An error is one line; its answer is five.
            let lines = if text.starts_with('-') { 1 } else { 5 };
            if ended || text.matches("\r\n").count() >= lines {
                return Ok(Some(text.trim_end().to_owned()));
            }
        }
    }

    /// The URL of the server, for `REDIS_URL`.
    pub fn url(&self) -> String {
        format!("redis://{}", self.address())
    }

    /// The server as a probe names it: its host and port.
    pub fn address(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    /// The directory it runs in, deleted when it stops.
    pub fn dir(&self) -> &Path {
        self.dir.path()
    }

    /// Stops the server, closing every connection at once. It has nothing to
    /// save.
    pub async fn stop(mut self) -> ToolResult<()> {
        self.server.end(Duration::ZERO).await?;
        self.dir.remove("Redis").await
    }
}

/// Why there is no server.
#[derive(Debug)]
enum Failed {
    /// It ended, as it does when its port is taken: another may do.
    Exited(ToolError),
    Otherwise(ToolError),
}

impl From<ToolError> for Failed {
    fn from(e: ToolError) -> Failed {
        Failed::Otherwise(e)
    }
}

/// The program to start. A path is taken from where Spul runs, not from the
/// server's own directory.
fn program() -> ToolResult<PathBuf> {
    let given = std::env::var_os("SPUL_REDIS_SERVER").filter(|v| !v.is_empty());
    let program = given.map_or_else(|| "redis-server".into(), PathBuf::from);
    if program.components().count() == 1 {
        return Ok(program);
    }
    std::path::absolute(&program)
        .map_err(|e| internal(format!("SPUL_REDIS_SERVER {}: {e}", program.display())))
}

fn cannot_start(name: &str, program: &Path, e: &std::io::Error) -> ToolError {
    if e.kind() != ErrorKind::NotFound {
        let program = program.display();
        return internal(format!("cannot start {program} for database {name}: {e}"));
    }
    let windows = if cfg!(windows) {
        " Redis has no build of its own for Windows: a compatible server works."
    } else {
        ""
    };
    internal(format!(
        "no Redis found for database {name}: put redis-server on the PATH, or set \
         SPUL_REDIS_SERVER to it.{windows}"
    ))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A program that starts Redis with `more` and stays, as a launcher does.
    fn launcher(dir: &Path, more: &str) -> PathBuf {
        let program = dir.join("launcher");
        let script = format!("#!/bin/sh\nredis-server \"$@\" {more}\nexit $?\n");
        std::fs::write(&program, script).unwrap();
        let mode = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(&program, mode).unwrap();
        program
    }

    /// Whether this machine has Redis, or need not.
    fn missing() -> bool {
        let found = std::process::Command::new("redis-server")
            .arg("--version")
            .output();
        let required = std::env::var("SPUL_REQUIRE_REDIS").as_deref() == Ok("1");
        assert!(found.is_ok() || !required, "no redis-server");
        found.is_err()
    }

    async fn gone(port: u16) {
        let until = Instant::now() + Duration::from_secs(5);
        while TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
            assert!(Instant::now() < until, "it still answers");
            sleep(Duration::from_millis(20)).await;
        }
    }

    #[tokio::test]
    async fn a_server_that_a_launcher_started_stops_too() {
        if missing() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let program = launcher(dir.path(), "");
        for stopped in [true, false] {
            let port = free_port("Redis").unwrap();
            let redis = Redis::on("jobs", &program, port, START_TIMEOUT).await;
            let redis = redis.unwrap();
            if stopped {
                redis.stop().await.unwrap();
            } else {
                drop(redis);
            }
            gone(port).await;
        }
    }

    #[tokio::test]
    async fn a_server_that_refuses_is_quoted_and_not_tried_again() {
        if missing() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let program = launcher(dir.path(), "--requirepass secret");
        let port = free_port("Redis").unwrap();
        let limit = Duration::from_secs(2);
        match Redis::on("jobs", &program, port, limit).await {
            Err(Failed::Otherwise(e)) => assert!(e.to_string().contains("NOAUTH"), "{e}"),
            other => panic!("{other:?}"),
        }
        gone(port).await;
    }

    #[tokio::test]
    async fn a_port_that_another_server_took_is_not_its_own() {
        if missing() {
            return;
        }
        let first = Redis::start("jobs").await.unwrap();
        let program = Path::new("redis-server");
        match Redis::on("cache", program, first.port, START_TIMEOUT).await {
            Err(Failed::Exited(e)) => assert!(e.to_string().contains("in use"), "{e}"),
            other => panic!("{other:?}"),
        }
        first.stop().await.unwrap();
    }
}
