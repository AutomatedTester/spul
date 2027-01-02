//! The Redis server of one of a slice's databases (`spec/services.md`,
//! "Redis"): empty, on a free port of the loopback, and keeping nothing on
//! disk. Each database has a server of its own, thrown away when it stops,
//! unless what it holds is kept for others to start from.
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

use crate::directory::{free_port, Directory};
use crate::run::{failed, Process};
use crate::system;

mod wire;

use wire::{Answer, Connection};

/// How often a start is tried again on another port, when something else
/// took the free one first.
const PORT_TRIES: usize = 3;
/// How long the server has to answer once started.
const START_TIMEOUT: Duration = Duration::from_secs(30);
/// How often that is checked, and how long one try may take.
const START_EVERY: Duration = Duration::from_millis(5);
const ANSWER: Duration = Duration::from_secs(1);
/// How long it has to write out, or read in, all that it holds.
const WRITTEN: Duration = Duration::from_secs(60);

/// The file it writes what it holds to, and reads as it starts.
const HELD: &str = "dump.rdb";
/// Takes the end off each key of a database, and gives the keys with the
/// milliseconds each had left.
const TAKE_ENDS: &str = "
local ends = {}
for _, key in ipairs(redis.call('KEYS', '*')) do
  local left = redis.call('PTTL', key)
  if left >= 0 then
    redis.call('PERSIST', key)
    ends[#ends + 1] = key
    ends[#ends + 1] = tostring(left)
  end
end
return ends";
/// Gives each of the keys such a time again.
const GIVE_ENDS: &str = "
for i, key in ipairs(KEYS) do redis.call('PEXPIRE', key, ARGV[i]) end";
/// How many keys that is done for at once.
const ENDS_AT_ONCE: usize = 1000;

/// A running server. Dropping it stops the server.
#[derive(Debug)]
pub struct Redis {
    // Before its directory, so that it has stopped when that goes.
    server: Process,
    port: u16,
    dir: Directory,
}

/// By the number of a database on a server, its keys that end, and the
/// milliseconds each had left. What a server writes out has the time of day a
/// key ends instead, which may be over before another starts.
type Ends = BTreeMap<String, Vec<(Vec<u8>, Vec<u8>)>>;

/// What a server that has stopped held, deleted when dropped.
#[derive(Debug)]
pub struct Saved {
    dir: Directory,
    ends: Ends,
}

fn internal(message: String) -> ToolError {
    ToolError::Internal(message)
}

impl Redis {
    /// Starts an empty server for the database `name`. A machine without
    /// Redis is a tool error that says so.
    pub async fn start(name: &str) -> ToolResult<Redis> {
        Redis::start_on(name, None).await
    }

    /// Starts a server for the database `name` with all that `saved` holds.
    /// Each key that ends has the time it had left when that was kept.
    pub async fn start_from(name: &str, saved: &Saved) -> ToolResult<Redis> {
        let redis = Redis::start_on(name, Some(saved)).await?;
        match timeout(WRITTEN, redis.give_ends(&saved.ends)).await {
            Ok(Ok(())) => Ok(redis),
            Ok(Err(e)) => Err(failed(
                &redis.server,
                &format!("did not take its data: {e}"),
            )),
            Err(_) => {
                let why = format!("did not take its data in {WRITTEN:?}");
                Err(failed(&redis.server, &why))
            }
        }
    }

    async fn start_on(name: &str, saved: Option<&Saved>) -> ToolResult<Redis> {
        let program = program()?;
        let mut last = None;
        for _ in 0..PORT_TRIES {
            let port = free_port("Redis")?;
            match Redis::on(name, &program, port, START_TIMEOUT, saved).await {
                Ok(redis) => return Ok(redis),
                Err(Failed::Exited(e)) => last = Some(e),
                Err(Failed::Otherwise(e)) => return Err(e),
            }
        }
        Err(last.expect("at least one try"))
    }

    /// Runs `program` on `port`, which has `limit` to answer.
    async fn on(
        name: &str,
        program: &Path,
        port: u16,
        limit: Duration,
        saved: Option<&Saved>,
    ) -> Result<Redis, Failed> {
        let dir = Directory::new("spul-redis-")?;
        if let Some(saved) = saved {
            let (from, to) = (saved.dir.path().join(HELD), dir.path().join(HELD));
            let copied = tokio::task::spawn_blocking(move || std::fs::copy(from, to)).await;
            copied
                .unwrap_or_else(|e| Err(std::io::Error::other(e)))
                .map_err(|e| internal(format!("cannot copy what database {name} held: {e}")))?;
        }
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

    /// Gives the keys that `ends` names the time they had left, once the
    /// server has read its data.
    async fn give_ends(&self, ends: &Ends) -> std::io::Result<()> {
        let mut server = Connection::to(self.port).await?;
        while let Err(e) = server.ask(&[b"DBSIZE"]).await {
            if !e.to_string().starts_with("LOADING") {
                return Err(e);
            }
            sleep(START_EVERY).await;
        }
        for (database, ends) in ends {
            server.ask(&[b"SELECT", database.as_bytes()]).await?;
            for ends in ends.chunks(ENDS_AT_ONCE) {
                let count = ends.len().to_string();
                let mut command: Vec<&[u8]> = vec![b"EVAL", GIVE_ENDS.as_bytes()];
                command.push(count.as_bytes());
                command.extend(ends.iter().map(|(key, _)| &**key));
                command.extend(ends.iter().map(|(_, left)| &**left));
                server.ask(&command).await?;
            }
        }
        Ok(())
    }

    /// Writes all it holds to its directory, and gives the keys that end.
    async fn write(&self) -> std::io::Result<Ends> {
        let mut server = Connection::to(self.port).await?;
        let Answer::Bytes(Some(info)) = server.ask(&[b"INFO", b"keyspace"]).await? else {
            return Err(ErrorKind::InvalidData.into());
        };
        let info = String::from_utf8_lossy(&info);
        let mut ends = BTreeMap::new();
        // Such as `db0:keys=3,expires=1,avg_ttl=0`.
        let databases = info.lines().filter_map(|line| line.strip_prefix("db"));
        for database in databases.filter_map(|line| Some(line.split_once(':')?.0)) {
            server.ask(&[b"SELECT", database.as_bytes()]).await?;
            let taken = server.ask(&[b"EVAL", TAKE_ENDS.as_bytes(), b"0"]).await?;
            let Answer::List(taken) = taken else {
                return Err(ErrorKind::InvalidData.into());
            };
            let mut taken = taken.into_iter().map(|answer| match answer {
                Answer::Bytes(bytes) => bytes.unwrap_or_default(),
                _ => Vec::new(),
            });
            let pairs = std::iter::from_fn(|| Some((taken.next()?, taken.next()?)));
            ends.insert(database.to_owned(), pairs.collect());
        }
        server.ask(&[b"SAVE"]).await?;
        Ok(ends)
    }

    /// Stops the server and keeps what it holds, for others to start from.
    /// Nothing may still use it.
    pub async fn keep(mut self) -> ToolResult<Saved> {
        let why = match timeout(WRITTEN, self.write()).await {
            Ok(Ok(ends)) => {
                self.server.end(Duration::ZERO).await?;
                let Redis { dir, .. } = self;
                return Ok(Saved { dir, ends });
            }
            Ok(Err(e)) => format!("did not write out its data: {e}"),
            Err(_) => format!("did not write out its data in {WRITTEN:?}"),
        };
        Err(failed(&self.server, &why))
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
    let more = system::NO_REDIS;
    internal(format!(
        "no Redis found for database {name}: put redis-server on the PATH, or set \
         SPUL_REDIS_SERVER to it.{more}"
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
            let redis = Redis::on("jobs", &program, port, START_TIMEOUT, None).await;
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
        match Redis::on("jobs", &program, port, limit, None).await {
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
        match Redis::on("cache", program, first.port, START_TIMEOUT, None).await {
            Err(Failed::Exited(e)) => assert!(e.to_string().contains("in use"), "{e}"),
            other => panic!("{other:?}"),
        }
        first.stop().await.unwrap();
    }
}
