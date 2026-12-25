//! The Redis server of one of a slice's databases (`spec/services.md`,
//! "Redis"): empty, on a free port of the loopback, and keeping nothing on
//! disk. Each database has a server of its own, thrown away when it stops.
//!
//! It is the `redis-server` on the `PATH`, or the program that
//! `SPUL_REDIS_SERVER` names. Redis has no build of its own for Windows, where
//! a server that works alike will do.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use spul_protocol::tool::{ToolError, ToolResult};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::process::{Child, Command};
use tokio::time::{sleep, timeout, Instant};

use crate::postgres::{free_port, Directory};
use crate::program::on_windows;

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
    server: Child,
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
        let mut last = None;
        for _ in 0..PORT_TRIES {
            match Redis::on(name, free_port("Redis")?).await {
                Ok(redis) => return Ok(redis),
                Err(Failed::ToStart(e)) => return Err(e),
                Err(Failed::ToAnswer(e)) => last = Some(e),
            }
        }
        Err(last.expect("at least one try"))
    }

    async fn on(name: &str, port: u16) -> Result<Redis, Failed> {
        let dir = Directory::new("spul-redis-").map_err(Failed::ToStart)?;
        let program = program();
        let log = dir.path().join("log");
        let written = std::fs::File::create(&log).and_then(|f| Ok((f.try_clone()?, f)));
        let (out, err) = written.map_err(|e| {
            Failed::ToStart(internal(format!("cannot write {}: {e}", log.display())))
        })?;
        let server = Command::new(&program)
            .args(["--port", &port.to_string()])
            .args(["--bind", "127.0.0.1"])
            .args(["--save", ""])
            .args(["--appendonly", "no"])
            .current_dir(dir.path())
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err)
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| Failed::ToStart(cannot_start(name, &program, &e)))?;
        let mut redis = Redis { server, port, dir };
        let deadline = Instant::now() + START_TIMEOUT;
        let why = loop {
            if let Some(status) = redis.server.try_wait().ok().flatten() {
                break format!("exited ({status}) before it answered");
            }
            if matches!(timeout(ANSWER, redis.answers()).await, Ok(Ok(true))) {
                return Ok(redis);
            }
            if Instant::now() >= deadline {
                break format!("did not answer in {START_TIMEOUT:?}");
            }
            sleep(START_EVERY).await;
        };
        let log = std::fs::read_to_string(&log).unwrap_or_default();
        Err(Failed::ToAnswer(internal(format!(
            "the Redis server of database {name} {why}; its log:\n{}",
            log.trim_end()
        ))))
    }

    /// Whether this server answers on its port. Another one may have taken
    /// the port, so it is asked for the directory it runs in.
    async fn answers(&self) -> std::io::Result<bool> {
        let mut server = TcpStream::connect(("127.0.0.1", self.port)).await?;
        server.write_all(b"CONFIG GET dir\r\n").await?;
        let own = self.dir.path().file_name().unwrap_or_default();
        let own = own.to_string_lossy();
        let mut answer = Vec::new();
        loop {
            // An error, as it gives while it loads, or its directory's name.
            let text = String::from_utf8_lossy(&answer);
            if text.contains(&*own) {
                return Ok(true);
            }
            if text.starts_with('-') || text.matches("\r\n").count() > 4 {
                return Ok(false);
            }
            if server.read_buf(&mut answer).await? == 0 {
                return Ok(false);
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
        let killed = self.server.kill().await;
        killed.map_err(|e| internal(format!("cannot stop Redis: {e}")))?;
        let dir = self.dir;
        dir.remove("Redis").await
    }
}

/// Why there is no server.
enum Failed {
    /// It cannot run here at all.
    ToStart(ToolError),
    /// It did not get as far as answering, which another port may help.
    ToAnswer(ToolError),
}

/// The program to start.
fn program() -> PathBuf {
    let given = std::env::var_os("SPUL_REDIS_SERVER").filter(|v| !v.is_empty());
    match given {
        Some(program) => program.into(),
        None if cfg!(windows) => {
            let path = std::env::var_os("PATH");
            on_windows("redis-server", Path::new("."), path.as_deref())
        }
        None => "redis-server".into(),
    }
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
