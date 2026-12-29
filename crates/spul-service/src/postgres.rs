//! The Postgres server a slice's databases live on (`spec/services.md`,
//! "The tables"): a fresh cluster in a temporary directory, on a free port
//! of the loopback, with each database built from its migrations or by its
//! project's own command. It is thrown away when it stops, so it trades durability
//! for speed. [`crate::Databases`] builds them once and copies the cluster.
//!
//! Postgres is found through `SPUL_POSTGRES_BIN` (its `bin` directory),
//! then `pg_config --bindir`, then `/usr/lib/postgresql/<version>/bin`, or
//! `PostgreSQL\<version>\bin` in Windows's `Program Files`, the newest
//! first. It refuses to run as root.

use std::env::consts::EXE_SUFFIX;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use spul_protocol::tool::{ToolError, ToolResult};
use tempfile::TempDir;
use tokio::process::Command;

mod clock;
#[cfg_attr(windows, path = "postgres/server_windows.rs")]
mod server;

pub use clock::DatabaseClock;
use server::{serve, Server};

/// How often a start is tried again on another port, when something else
/// took the free one first.
const PORT_TRIES: usize = 3;

/// How long a stopped server's directory has to be deleted. Windows deletes
/// no file that a process of the server's still has open as it ends.
const DELETE_GRACE: Duration = Duration::from_secs(if cfg!(windows) { 5 } else { 0 });
/// How often that is tried.
const DELETE_EVERY: Duration = Duration::from_millis(20);

/// A running server. Dropping it stops the server and deletes its data;
/// [`Postgres::stop`] does so without blocking the thread.
#[derive(Debug)]
pub struct Postgres {
    // Before `dir`, so a dropped server has stopped before its data goes.
    server: Server,
    bin: PathBuf,
    port: u16,
    dir: Directory,
}

fn internal(message: String) -> ToolError {
    ToolError::Internal(message)
}

impl Postgres {
    /// Starts a fresh server, with no databases yet. A machine without
    /// Postgres, or one it cannot run on, is a tool error that says so.
    pub async fn start() -> ToolResult<Postgres> {
        let bin = find().await?;
        let dir = directory()?;
        let mut initdb = Command::new(bin.join("initdb"));
        initdb.arg("--pgdata").arg(dir.path().join(DATA)).args([
            "--username=postgres",
            "--auth=trust",
            "--no-sync",
            "--encoding=UTF8",
            "--locale=C",
        ]);
        run(initdb, "initdb").await?;
        let postgres = Postgres::on(bin, dir).await?;
        // Every database is made from one of these two. The second takes no
        // connections unless told to.
        let connects = |yes: bool| format!("ALTER DATABASE template0 ALLOW_CONNECTIONS {yes}");
        postgres.query("postgres", &connects(true)).await?;
        for database in ["template1", "template0"] {
            let what = format!("database {database}: giving it Spul's functions for the time");
            let psql = postgres.psql(database);
            postgres.statement(psql, clock::INSTALL, &what).await?;
        }
        postgres.query("postgres", &connects(false)).await?;
        Ok(postgres)
    }

    /// Starts a server on the cluster in `dir`.
    async fn on(bin: PathBuf, dir: Directory) -> ToolResult<Postgres> {
        let data = dir.path().join(DATA);
        let mut last = None;
        for _ in 0..PORT_TRIES {
            let port = free_port("Postgres")?;
            match serve(&bin, dir.path(), &data, port).await {
                Ok(server) => {
                    return Ok(Postgres {
                        server,
                        bin,
                        port,
                        dir,
                    })
                }
                Err(e) => last = Some(e),
            }
        }
        Err(last.expect("at least one try"))
    }

    /// Stops the server and keeps its cluster, for others to start from.
    pub(crate) async fn into_template(mut self) -> ToolResult<Template> {
        // Before anything is taken out of it, so that a server that is cut
        // off here still stops before its data goes.
        self.server.finish().await?;
        let Postgres { bin, dir, .. } = self;
        Ok(Template { bin, dir })
    }

    /// The URL of `database` on this server, for `DATABASE_URL`.
    pub fn url(&self, database: &str) -> String {
        format!("postgres://postgres@127.0.0.1:{}/{database}", self.port)
    }

    /// The port it listens on.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The directory that holds its data, deleted when it stops.
    pub fn dir(&self) -> &Path {
        self.dir.path()
    }

    /// Creates `database` afresh, replacing one of that name, and applies
    /// each `.sql` file of `migrations` in name order, each in one
    /// transaction. A migration that fails is a tool error naming it.
    pub async fn create(&self, database: &str, migrations: &Path) -> ToolResult<()> {
        let files = sql_files(migrations).map_err(|e| unreadable(database, migrations, &e))?;
        self.create_empty(database).await?;
        for file in files {
            let mut psql = self.psql(database);
            psql.arg("--single-transaction").arg("--file").arg(&file);
            run(
                psql,
                &format!("database {database}: migration {}", file.display()),
            )
            .await?;
        }
        Ok(())
    }

    /// Creates `database` afresh, replacing one of that name, with nothing
    /// in it.
    pub async fn create_empty(&self, database: &str) -> ToolResult<()> {
        let name = database.replace('"', "\"\"");
        self.query(
            "postgres",
            &format!("DROP DATABASE IF EXISTS \"{name}\" WITH (FORCE)"),
        )
        .await?;
        self.query("postgres", &format!("CREATE DATABASE \"{name}\""))
            .await?;
        Ok(())
    }

    /// Runs one statement in `database` and returns what it answered,
    /// unaligned and without headers, one row to a line.
    pub async fn query(&self, database: &str, sql: &str) -> ToolResult<String> {
        let what = format!("database {database}: {sql}");
        self.statement(self.psql(database), sql, &what).await
    }

    /// The same through `psql`, saying `what` failed in an error.
    async fn statement(&self, mut psql: Command, sql: &str, what: &str) -> ToolResult<String> {
        psql.args(["--tuples-only", "--no-align", "--command", sql]);
        let out = run(psql, what).await?;
        let out = out.trim_end();
        // psql ends its lines so there.
        Ok(if cfg!(windows) {
            out.replace("\r\n", "\n")
        } else {
            out.to_owned()
        })
    }

    fn psql(&self, database: &str) -> Command {
        let mut psql = Command::new(self.bin.join("psql"));
        psql.args(["--no-psqlrc", "--quiet", "--set=ON_ERROR_STOP=1"])
            .arg("--dbname")
            .arg(self.url(database));
        psql
    }

    /// Stops the server, closing every connection at once, and deletes its
    /// data.
    pub async fn stop(mut self) -> ToolResult<()> {
        self.server.halt().await;
        self.dir.remove("Postgres").await
    }
}

/// Where a server's directory holds its cluster.
const DATA: &str = "data";

/// A server's temporary directory, deleted when dropped.
#[derive(Debug)]
pub(crate) struct Directory(TempDir);

impl Directory {
    /// A new one, whose name starts with `prefix`.
    pub(crate) fn new(prefix: &str) -> ToolResult<Directory> {
        tempfile::Builder::new()
            .prefix(prefix)
            .tempdir()
            .map(Directory)
            .map_err(|e| internal(format!("no directory for a database's server: {e}")))
    }

    pub(crate) fn path(&self) -> &Path {
        self.0.path()
    }

    /// Deletes what `server` kept there, without blocking the thread.
    pub(crate) async fn remove(self, server: &str) -> ToolResult<()> {
        let deleted = tokio::task::spawn_blocking(move || {
            self.delete()
                .map_err(|e| internal(format!("cannot delete {}: {e}", self.path().display())))
        });
        deleted
            .await
            .unwrap_or_else(|e| Err(internal(format!("deleting {server}'s data: {e}"))))
    }

    /// Deletes it, blocking the thread until that works or its time is up.
    fn delete(&self) -> std::io::Result<()> {
        let deadline = Instant::now() + DELETE_GRACE;
        loop {
            match std::fs::remove_dir_all(self.path()) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(_) if Instant::now() < deadline => std::thread::sleep(DELETE_EVERY),
                done => return done,
            }
        }
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = self.delete();
    }
}

fn directory() -> ToolResult<Directory> {
    Directory::new("spul-pg-")
}

/// The cluster of a server that has shut down, deleted when dropped.
#[derive(Debug)]
pub(crate) struct Template {
    bin: PathBuf,
    dir: Directory,
}

impl Template {
    #[cfg(test)]
    pub(crate) fn dir(&self) -> &Path {
        self.dir.path()
    }

    /// Starts a server on a copy of the cluster, which is all its own.
    pub(crate) async fn serve(self: Arc<Self>) -> ToolResult<Postgres> {
        let bin = self.bin.clone();
        let copied = tokio::task::spawn_blocking(move || {
            let dir = directory()?;
            copy(&self.dir.path().join(DATA), &dir.path().join(DATA))
                .map_err(|e| internal(format!("cannot copy the databases: {e}")))?;
            Ok(dir)
        });
        let dir = copied
            .await
            .unwrap_or_else(|e| Err(internal(format!("copying the databases: {e}"))))?;
        Postgres::on(bin, dir).await
    }
}

/// Copies the directory `from` to `to`, with the permissions Postgres
/// insists on.
fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let to = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy(&entry.path(), &to)?;
        } else {
            std::fs::copy(entry.path(), to)?;
        }
    }
    std::fs::set_permissions(to, std::fs::metadata(from)?.permissions())
}

/// Postgres's `bin` directory.
async fn find() -> ToolResult<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(given) = std::env::var_os("SPUL_POSTGRES_BIN").filter(|v| !v.is_empty()) {
        candidates.push(given.into());
    }
    let mut config = Command::new("pg_config");
    // Not Spul's own stdin, which Spul may be reading: on Windows a program
    // given it could wait for that read as it starts.
    config.arg("--bindir").stdin(Stdio::null());
    if let Ok(out) = config.output().await {
        if out.status.success() {
            candidates.push(String::from_utf8_lossy(&out.stdout).trim().into());
        }
    }
    let lib = if cfg!(windows) {
        PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_default()).join("PostgreSQL")
    } else {
        "/usr/lib/postgresql".into()
    };
    let mut versions: Vec<u32> = std::fs::read_dir(&lib)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok())
        .collect();
    versions.sort_unstable_by(|a, b| b.cmp(a));
    candidates.extend(versions.iter().map(|v| lib.join(v.to_string()).join("bin")));
    candidates
        .into_iter()
        .find(|dir| {
            ["initdb", "postgres"]
                .iter()
                .all(|p| dir.join(format!("{p}{EXE_SUFFIX}")).exists())
        })
        .ok_or_else(|| {
            internal(
                "no Postgres found for the slice's databases: install it, or set \
                 SPUL_POSTGRES_BIN to its bin directory"
                    .into(),
            )
        })
}

/// A port of the loopback nothing listens on right now.
pub(crate) fn free_port(server: &str) -> ToolResult<u16> {
    std::net::TcpListener::bind(("127.0.0.1", 0))
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .map_err(|e| internal(format!("no free port for {server}: {e}")))
}

pub(crate) fn unreadable(database: &str, migrations: &Path, e: &std::io::Error) -> ToolError {
    internal(format!(
        "cannot read database {database}'s migrations in {}: {e}",
        migrations.display()
    ))
}

/// The `.sql` files of a directory, by name.
pub(crate) fn sql_files(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "sql") {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

/// Runs a command to its end and returns its stdout; a failure is a tool
/// error saying `what` failed, with its stderr.
async fn run(mut command: Command, what: &str) -> ToolResult<String> {
    let out = command
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| internal(format!("{what}: {e}")))?;
    if !out.status.success() {
        return Err(internal(format!(
            "{what} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim_end()
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_server_given_up_as_it_starts_does_not_run() {
        let pg = match Postgres::start().await {
            Ok(pg) => pg,
            Err(e) if std::env::var("SPUL_REQUIRE_POSTGRES").as_deref() == Ok("1") => panic!("{e}"),
            Err(e) => return eprintln!("skipped: {e}"),
        };
        let cluster = pg.into_template().await.unwrap();
        let (dir, data) = (cluster.dir.path(), cluster.dir.path().join(DATA));
        for ms in [1, 30, 60, 100, 200] {
            let port = free_port("Postgres").unwrap();
            let start = serve(&cluster.bin, dir, &data, port);
            drop(tokio::time::timeout(Duration::from_millis(ms), start).await);
        }
        // One that went on would be up by now. It is asked for by its files:
        // its port is free again if it ended, and any program can have it.
        tokio::time::sleep(Duration::from_secs(2)).await;
        let mut status = Command::new(cluster.bin.join("pg_ctl"));
        status.args(["status", "--pgdata"]).arg(&data);
        let out = status.stdin(Stdio::null()).output().await.unwrap();
        // What pg_ctl exits with when no server runs on them.
        assert_eq!(out.status.code(), Some(3), "{out:?}");
        cluster.dir.delete().unwrap();
    }
}
