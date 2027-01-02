//! The MySQL or MariaDB server a slice's databases live on
//! (`spec/services.md`, "MySQL and MariaDB"): one of its own in a temporary
//! directory, on a free port of the loopback. As for Postgres, it is thrown
//! away when it stops, so it trades durability for speed.
//!
//! The two are one kind of server with other programs, which
//! `SPUL_MYSQL_BIN` or `SPUL_MARIADB_BIN` may name the directory of. Neither
//! runs as root.

use std::any::Any;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use spul_protocol::tool::{ToolError, ToolResult};
use tokio::process::{Child, Command};
use tokio::time::{sleep, timeout, Instant};

use crate::directory::{copy, free_port, Directory};
use crate::engine::{self, Server};
use crate::run::Process;

mod migrations;
mod programs;
#[cfg_attr(windows, path = "mysql/system_windows.rs")]
#[cfg_attr(not(windows), path = "mysql/system_unix.rs")]
mod system;

use programs::Programs;

/// How often a start is tried again on another port, when something else
/// took the free one first.
const PORT_TRIES: usize = 3;
/// How long creating a server's data may take: on a busy Windows machine, four
/// at once have taken more than 120 s.
const CREATE_TIMEOUT: Duration = Duration::from_secs(240);
/// How long the server has to accept connections once started.
const START_TIMEOUT: Duration = Duration::from_secs(60);
/// How often that is checked.
const START_EVERY: Duration = Duration::from_millis(5);
/// How long it has to stop when its data is kept, which it writes out first.
const FINISH_GRACE: Duration = Duration::from_secs(60);
/// How long a killed server has to be gone.
const KILL_GRACE: Duration = Duration::from_secs(5);

/// The user that services connect as, who has no password.
const USER: &str = "spul";
/// Where a server's directory holds its data.
const DATA: &str = "data";

/// How each server runs. An option that starts with `loose-` is passed over
/// by a server that does not have it. The time is UTC on every machine, and
/// `SYSDATE()` is what `NOW()` is, which a probe can set.
const OPTIONS: [&str; 20] = [
    "--bind-address=127.0.0.1",
    "--skip-name-resolve",
    "--character-set-server=utf8mb4",
    "--default-time-zone=+00:00",
    "--sysdate-is-now",
    "--event-scheduler=OFF",
    "--innodb-flush-log-at-trx-commit=0",
    "--innodb-doublewrite=OFF",
    "--innodb-buffer-pool-size=32M",
    "--performance-schema=OFF",
    "--skip-log-bin",
    "--sync-binlog=0",
    // MySQL's alone.
    "--loose-mysqlx=OFF",
    "--loose-innodb-redo-log-capacity=64M",
    "--loose-auto-generate-certs=OFF",
    "--loose-sha256-password-auto-generate-rsa-keys=OFF",
    "--loose-caching-sha2-password-auto-generate-rsa-keys=OFF",
    // MariaDB's alone.
    "--loose-aria-log-file-size=8M",
    "--loose-feedback=OFF",
    "--loose-innodb-buffer-pool-dump-at-shutdown=OFF",
];

fn internal(message: String) -> ToolError {
    ToolError::Internal(message)
}

/// Which of the two servers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flavour {
    Mysql,
    Mariadb,
}

impl Flavour {
    /// What it is called in what a person reads.
    fn called(self) -> &'static str {
        match self {
            Flavour::Mysql => "MySQL",
            Flavour::Mariadb => "MariaDB",
        }
    }
}

/// A running server. Dropping it stops the server and deletes its data;
/// [`Mysql::stop`] does so without blocking the thread.
#[derive(Debug)]
pub struct Mysql {
    // Before `dir`, so a dropped server has stopped before its data goes.
    process: Running,
    programs: Programs,
    port: u16,
    dir: Directory,
}

impl Mysql {
    /// Starts a fresh server, with no databases yet. A machine without it, or
    /// one it cannot run on, is a tool error that says so.
    pub async fn start(flavour: Flavour) -> ToolResult<Mysql> {
        let programs = Programs::find(flavour).await?;
        let dir = directory()?;
        create_data(&programs, dir.path()).await?;
        // Its own administrator may sign in only by a socket, which Windows
        // does not have.
        let users = dir.path().join("users.sql");
        let sql = format!(
            "CREATE USER '{USER}'@'%';\nGRANT ALL ON *.* TO '{USER}'@'%' WITH GRANT OPTION;\n"
        );
        std::fs::write(&users, sql)
            .map_err(|e| internal(format!("cannot write {}: {e}", users.display())))?;
        Mysql::on(programs, dir, Some(&users)).await
    }

    /// Starts a server on the data in `dir`, which first runs the statements
    /// in the file `first`.
    async fn on(programs: Programs, dir: Directory, first: Option<&Path>) -> ToolResult<Mysql> {
        let mut last = None;
        for _ in 0..PORT_TRIES {
            let port = free_port(programs.flavour.called())?;
            match serve(&programs, dir.path(), port, first).await {
                Ok(process) => {
                    return Ok(Mysql {
                        process,
                        programs,
                        port,
                        dir,
                    })
                }
                Err(e) => last = Some(e),
            }
        }
        Err(last.expect("at least one try"))
    }

    /// Stops the server and keeps its data, for others to start from.
    async fn into_template(mut self) -> ToolResult<Template> {
        let called = self.programs.flavour.called();
        self.query("", "SHUTDOWN").await?;
        let ended = timeout(FINISH_GRACE, self.process.0.wait()).await;
        let why = match ended {
            Ok(Ok(status)) if status.success() => {
                let Mysql { programs, dir, .. } = self;
                return Ok(Template { programs, dir });
            }
            Ok(Ok(status)) => status.to_string(),
            Ok(Err(e)) => e.to_string(),
            Err(_) => format!("it still ran after {FINISH_GRACE:?}"),
        };
        Err(internal(format!("{called} did not shut down: {why}")))
    }

    /// The port it listens on.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The directory that holds its data, deleted when it stops.
    pub fn dir(&self) -> &Path {
        self.dir.path()
    }

    /// Runs one statement in `database`, or in none if that is empty, and
    /// returns what it answered: one row to a line, with a tab between
    /// columns.
    pub async fn query(&self, database: &str, sql: &str) -> ToolResult<String> {
        let mut client = self.programs.client(self.port, database);
        client.args(["--execute", sql]);
        let what = match database {
            "" => format!("{}: {sql}", self.programs.flavour.called()),
            _ => format!("database {database}: {sql}"),
        };
        let out = run(client, &what).await?;
        Ok(out.trim_end().replace("\r\n", "\n"))
    }

    /// Stops the server, closing every connection at once, and deletes its
    /// data.
    pub async fn stop(mut self) -> ToolResult<()> {
        self.process.kill().await;
        self.dir.remove(self.programs.flavour.called()).await
    }
}

/// MySQL or MariaDB, as what builds databases.
#[derive(Debug)]
pub struct Engine(pub Flavour);

#[async_trait]
impl engine::Engine for Engine {
    fn name(&self) -> &'static str {
        match self.0 {
            Flavour::Mysql => "mysql",
            Flavour::Mariadb => "mariadb",
        }
    }

    async fn start(&self) -> ToolResult<Box<dyn Server>> {
        Ok(Box::new(Mysql::start(self.0).await?))
    }

    fn may_differ(&self, migration: &str) -> bool {
        migrations::reads_elsewhere(migration) || migrations::writes_the_time(migration)
    }
}

/// The form of a URL when a database gives none.
const URL: &str = "mysql://{user}@{host}:{port}/{database}";

#[async_trait]
impl Server for Mysql {
    fn url(&self, database: &str) -> String {
        self.url_in(URL, database)
    }

    fn url_in(&self, form: &str, database: &str) -> String {
        form.replace("{user}", USER)
            .replace("{host}", "127.0.0.1")
            .replace("{port}", &self.port.to_string())
            .replace("{database}", database)
    }

    async fn create_empty(&self, database: &str) -> ToolResult<()> {
        let name = database.replace('`', "``");
        let sql = format!("DROP DATABASE IF EXISTS `{name}`; CREATE DATABASE `{name}`");
        self.query("", &sql).await.map(drop)
    }

    async fn apply(&self, database: &str, migration: &Path) -> ToolResult<()> {
        let what = format!("database {database}: migration {}", migration.display());
        let sql = std::fs::File::open(migration).map_err(|e| internal(format!("{what}: {e}")))?;
        let client = self.programs.client(self.port, database);
        run_on(client, sql.into(), &what).await.map(drop)
    }

    async fn keep(self: Box<Self>) -> ToolResult<Arc<dyn engine::Template>> {
        Ok(Arc::new(self.into_template().await?))
    }

    async fn stop(self: Box<Self>) -> ToolResult<()> {
        Mysql::stop(*self).await
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

/// Makes the data of a server that has none, in `dir`. MariaDB does it with a
/// script that starts the server, so all of it ends when this is given up.
async fn create_data(programs: &Programs, dir: &Path) -> ToolResult<()> {
    let command = programs.initialize(&dir.join(DATA), dir)?;
    let command = command.as_std();
    let text = |s: &std::ffi::OsStr| s.to_string_lossy().into_owned();
    let args: Vec<String> = command.get_args().map(text).collect();
    // For the programs that take no option for it.
    let scratch = ["TMPDIR", "TMP", "TEMP"].map(|name| (name.to_owned(), text(dir.as_ref())));
    let what = format!("creating a {} server's data", programs.flavour.called());
    Process::start(
        what.clone(),
        &text(command.get_program()),
        &args,
        dir,
        &scratch.into(),
    )
    .map_err(|e| internal(format!("{what}: {e}")))?
    .succeed(CREATE_TIMEOUT)
    .await
}

fn directory() -> ToolResult<Directory> {
    Directory::new("spul-my-")
}

/// The data of a server that has shut down, deleted when dropped.
#[derive(Debug)]
struct Template {
    programs: Programs,
    dir: Directory,
}

#[async_trait]
impl engine::Template for Template {
    async fn serve(self: Arc<Self>) -> ToolResult<Box<dyn Server>> {
        let programs = self.programs.clone();
        let copied = tokio::task::spawn_blocking(move || {
            let dir = directory()?;
            copy(&self.dir.path().join(DATA), &dir.path().join(DATA), &[])
                .map_err(|e| internal(format!("cannot copy the databases: {e}")))?;
            Ok(dir)
        });
        let dir = copied
            .await
            .unwrap_or_else(|e| Err(internal(format!("copying the databases: {e}"))))?;
        Ok(Box::new(Mysql::on(programs, dir, None).await?))
    }
}

/// Starts the server on `port` and waits until it accepts connections.
async fn serve(
    programs: &Programs,
    dir: &Path,
    port: u16,
    first: Option<&Path>,
) -> ToolResult<Running> {
    let called = programs.flavour.called();
    // MySQL gives the name an ending of its own if it has none.
    let (log, said) = (dir.join("log.err"), dir.join("stderr"));
    // Added to by the server, so an earlier try's goes first.
    let _ = std::fs::remove_file(&log);
    let stderr = std::fs::File::create(&said)
        .map_err(|e| internal(format!("cannot write {}: {e}", said.display())))?;
    let mut server = programs.server();
    server
        .args(OPTIONS)
        .args(system::options(programs.flavour))
        .arg(format!("--port={port}"))
        .arg(option("datadir", &dir.join(DATA)))
        // In its data: the whole path may be longer than a socket's can be.
        .arg("--socket=sock")
        .arg(option("pid-file", &dir.join("pid")))
        .arg(option("tmpdir", dir))
        .arg(option("log-error", &log));
    if let Some(first) = first {
        server.arg(option("init-file", first));
    }
    let server = server
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr)
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| internal(format!("cannot start {called}: {e}")))?;
    let mut server = Running(server);
    let deadline = Instant::now() + START_TIMEOUT;
    let read = |path: &Path| {
        let text = std::fs::read(path).unwrap_or_default();
        String::from_utf8_lossy(&text).trim().to_owned()
    };
    let why = loop {
        // In its own log: another server may have taken the port, and would
        // answer there.
        if read(&log).contains("ready for connections") {
            return Ok(server);
        }
        if let Some(status) = server.0.try_wait().ok().flatten() {
            break format!("exited ({status}) before it accepted connections");
        }
        if Instant::now() >= deadline {
            server.kill().await;
            break format!("did not accept connections in {START_TIMEOUT:?}");
        }
        sleep(START_EVERY).await;
    };
    Err(internal(format!(
        "{called} {why}; its log:\n{}\n{}",
        read(&log),
        read(&said)
    )))
}

/// `--<name>=<path>`.
fn option(name: &str, path: &Path) -> std::ffi::OsString {
    let mut option = std::ffi::OsString::from(format!("--{name}="));
    option.push(path);
    option
}

/// The server's process. It leaves nothing but its directory behind, so it
/// is killed when its data is not kept.
#[derive(Debug)]
struct Running(Child);

impl Running {
    async fn kill(&mut self) {
        let _ = timeout(KILL_GRACE, self.0.kill()).await;
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.start_kill();
        let deadline = std::time::Instant::now() + KILL_GRACE;
        while matches!(self.0.try_wait(), Ok(None)) && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// Runs a command to its end and returns its stdout; a failure is a tool
/// error saying `what` failed, with its stderr.
async fn run(command: Command, what: &str) -> ToolResult<String> {
    run_on(command, Stdio::null(), what).await
}

async fn run_on(mut command: Command, stdin: Stdio, what: &str) -> ToolResult<String> {
    let out = command
        .stdin(stdin)
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| internal(format!("{what}: {e}")))?;
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim_end().to_owned();
    if !out.status.success() {
        return Err(internal(format!("{what} failed: {}", text(&out.stderr))));
    }
    Ok(text(&out.stdout))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many bytes are in `dir`.
    fn size(dir: &Path) -> u64 {
        let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
        // By its path: a listing on Windows can have an older size.
        let sizes = entries.map(|entry| match std::fs::metadata(entry.path()) {
            Ok(meta) if meta.is_dir() => size(&entry.path()),
            Ok(meta) => meta.len(),
            Err(_) => 0,
        });
        sizes.sum()
    }

    #[tokio::test]
    async fn a_server_given_up_as_its_data_is_created_writes_no_more_of_it() {
        for flavour in [Flavour::Mysql, Flavour::Mariadb] {
            let programs = match Programs::find(flavour).await {
                Ok(programs) => programs,
                Err(e) => {
                    eprintln!("skipped: {e}");
                    continue;
                }
            };
            for ms in [30, 100, 200] {
                let dir = directory().unwrap();
                let create = create_data(&programs, dir.path());
                drop(timeout(Duration::from_millis(ms), create).await);
                // Each makes this schema among the last of its data.
                let last = dir.path().join(DATA).join("sys");
                let (had, mut left) = (last.exists(), None);
                // A busy machine takes a while to end it.
                while left != Some(size(dir.path())) {
                    left = Some(size(dir.path()));
                    sleep(Duration::from_secs(1)).await;
                }
                assert_eq!(last.exists(), had, "{flavour:?} after {ms} ms");
            }
        }
    }
}
