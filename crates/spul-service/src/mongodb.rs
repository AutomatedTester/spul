//! The MongoDB server of one of a slice's databases (`spec/services.md`,
//! "MongoDB"): a replica set of one, which transactions and change streams
//! need, on a free port of the loopback, thrown away when it stops.
//!
//! It is the `mongod` on the `PATH`, or the program that `SPUL_MONGOD` names.
//!
//! A replica set keeps its own address in its data, so a copy could not run
//! on another port. What is kept of the server that databases were built on
//! has its replica set taken out, and each copy starts one anew.

use std::any::Any;
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use bson::{doc, Document};
use spul_protocol::tool::{ToolError, ToolResult};
use tokio::time::{sleep, timeout, Instant};

use crate::directory::{copy, delete, free_port, Directory};
use crate::engine::{self, Server};
use crate::run::{failed_saying, Process};
use crate::system;

mod wire;

/// How often a server that exits before it answers is started, each time on
/// another port: something else may have taken the free one first.
const TRIES: usize = 3;
/// How long the server has to answer, and then to take writes.
const START_TIMEOUT: Duration = Duration::from_secs(60);
/// How often that is checked.
const START_EVERY: Duration = Duration::from_millis(5);
/// How long it has for one command.
const ANSWER: Duration = Duration::from_secs(30);
/// How long it has to stop when its data is kept, which it then writes out
/// first.
const FINISH_GRACE: Duration = Duration::from_secs(30);
/// The oldest version Spul runs.
const OLDEST: u32 = 7;

/// Where a server's directory holds its data.
const DATA: &str = "data";
/// What a copy of the data does without: the journal of a server that has
/// stopped, a few hundred megabytes with nothing left to do, and its lock.
const LEFT_OUT: [&str; 2] = ["journal", "mongod.lock"];
/// The name of the replica set.
const SET: &str = "spul";
/// The database that holds all that is one server's own.
const LOCAL: &str = "local";

/// MongoDB, as what builds databases.
#[derive(Debug)]
pub struct Engine;

/// A running server. Dropping it stops the server and deletes its data.
#[derive(Debug)]
pub struct Mongodb {
    // Before its directory, so that it has stopped when that goes.
    server: Process,
    program: PathBuf,
    port: u16,
    dir: Directory,
}

/// The data of a server that has stopped, deleted when dropped.
#[derive(Debug)]
struct Template {
    program: PathBuf,
    dir: Directory,
}

/// What a server starts on.
#[derive(Clone)]
enum Data {
    /// What its directory holds already.
    Kept,
    Empty,
    CopyOf(Arc<Template>),
}

impl Data {
    /// Puts it in `dir`, in place of what a server that died left there.
    /// MongoDB 8 and 9 crash on a copy that was still to be made a replica
    /// set when its server died.
    async fn put(&self, dir: &Path) -> ToolResult<()> {
        let (data, to) = (self.clone(), dir.join(DATA));
        let put = tokio::task::spawn_blocking(move || {
            if !matches!(data, Data::Kept) {
                delete(&to)?;
            }
            match data {
                Data::Kept => Ok(()),
                Data::Empty => std::fs::create_dir(&to),
                Data::CopyOf(template) => copy(&template.dir.path().join(DATA), &to, &LEFT_OUT),
            }
        });
        put.await
            .unwrap_or_else(|e| Err(std::io::Error::other(e)))
            .map_err(|e| internal(format!("cannot prepare MongoDB's data: {e}")))
    }
}

fn internal(message: String) -> ToolError {
    ToolError::Internal(message)
}

impl Mongodb {
    /// Starts a server on `data`, in `dir`, that takes writes, in a replica
    /// set of its own if `in_set`. If that fails, the first try says why: the
    /// later ones may fail of something else.
    async fn on(program: PathBuf, dir: Directory, data: Data, in_set: bool) -> ToolResult<Mongodb> {
        let mut first: Option<ToolError> = None;
        for _ in 0..TRIES {
            match answering(&program, dir.path(), &data, in_set).await {
                Ok((server, port)) => {
                    let mut server = Mongodb {
                        server,
                        program,
                        port,
                        dir,
                    };
                    if in_set {
                        server.initiate().await?;
                    }
                    return Ok(server);
                }
                Err(Failed::Exited(e)) => {
                    first.get_or_insert(e);
                }
                Err(Failed::Otherwise(e)) => {
                    return Err(match first {
                        Some(first) => internal(format!("{first}\nStarted again: {e}")),
                        None => e,
                    });
                }
            }
        }
        Err(first.expect("at least one try"))
    }

    /// Makes it a replica set of one, and waits until it takes writes.
    async fn initiate(&mut self) -> ToolResult<()> {
        let host = format!("127.0.0.1:{}", self.port);
        let config = doc! {"_id": SET, "members": [{"_id": 0, "host": host}]};
        let mut said = self.ask("admin", doc! {"replSetInitiate": config}).await;
        let deadline = Instant::now() + START_TIMEOUT;
        // A server closes connections as it becomes the one that takes
        // writes, that of this command among them, so what it says after is
        // what counts.
        loop {
            if let Some(status) = self.server.exited() {
                self.server.drain().await;
                let why = format!("exited ({status}) as it became a replica set");
                return Err(failed(&self.server, &why));
            }
            let hello = self.ask("admin", doc! {"hello": 1}).await;
            match hello.map(|hello| hello.get_bool("isWritablePrimary")) {
                Ok(Ok(true)) => return Ok(()),
                Ok(_) => {}
                Err(e) => said = Err(e),
            }
            if Instant::now() >= deadline {
                let said = said.err().map(|e| format!(": {e}")).unwrap_or_default();
                let why = format!("took no writes within {} s{said}", START_TIMEOUT.as_secs());
                return Err(failed(&self.server, &why));
            }
            sleep(START_EVERY).await;
        }
    }

    /// Runs one command about `database`, and returns what it answered. One
    /// that fails is a tool error.
    pub async fn ask(&self, database: &str, command: Document) -> ToolResult<Document> {
        let what = command.keys().next().cloned().unwrap_or_default();
        let why = match timeout(ANSWER, wire::ask(self.port, database, command)).await {
            Ok(Ok(answer)) => match refused(&answer) {
                Some(why) => why,
                None => return Ok(answer),
            },
            Ok(Err(e)) => e.to_string(),
            Err(_) => format!("no answer in {} s", ANSWER.as_secs()),
        };
        Err(internal(format!(
            "MongoDB database {database}: {what} failed: {why}"
        )))
    }

    /// Stops it once it has written all its data.
    async fn finish(self) -> ToolResult<(PathBuf, Directory)> {
        // It may close the connection before it answers. Whether it stops is
        // looked at below.
        let shutdown = doc! {"shutdown": 1, "force": true, "timeoutSecs": 0};
        let _ = self.ask("admin", shutdown).await;
        let Mongodb {
            server,
            program,
            dir,
            ..
        } = self;
        server.succeed(FINISH_GRACE).await?;
        Ok((program, dir))
    }

    /// The port it listens on.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The directory that holds its data, deleted when it stops.
    pub fn dir(&self) -> &Path {
        self.dir.path()
    }

    /// Stops the server, closing every connection at once, and deletes its
    /// data.
    pub async fn stop(mut self) -> ToolResult<()> {
        self.server.end(Duration::ZERO).await?;
        self.dir.remove("MongoDB").await
    }
}

#[async_trait]
impl engine::Engine for Engine {
    fn name(&self) -> &'static str {
        "mongodb"
    }

    fn shares_a_server(&self) -> bool {
        false
    }

    async fn start(&self) -> ToolResult<Box<dyn Server>> {
        let program = program()?;
        let dir = Directory::new("spul-mongodb-")?;
        let server = Mongodb::on(program, dir, Data::Empty, true).await?;
        let about = server.ask("admin", doc! {"buildInfo": 1}).await?;
        let version = about.get_str("version").unwrap_or_default();
        let major = version.split('.').next().and_then(|n| n.parse().ok());
        if major.is_some_and(|major: u32| major < OLDEST) {
            return Err(internal(format!(
                "{} is MongoDB {version}: Spul needs {OLDEST}.0 or later",
                server.program.display()
            )));
        }
        Ok(Box::new(server))
    }

    fn may_differ(&self, _migration: &str) -> bool {
        false
    }
}

#[async_trait]
impl Server for Mongodb {
    fn url(&self, database: &str) -> String {
        format!("mongodb://127.0.0.1:{}/{database}", self.port)
    }

    async fn create_empty(&self, database: &str) -> ToolResult<()> {
        self.ask(database, doc! {"dropDatabase": 1}).await.map(drop)
    }

    async fn apply(&self, database: &str, migration: &Path) -> ToolResult<()> {
        Err(internal(format!(
            "database {database}: MongoDB cannot apply {}",
            migration.display()
        )))
    }

    async fn keep(self: Box<Self>) -> ToolResult<Arc<dyn engine::Template>> {
        let (program, dir) = self.finish().await?;
        let stopped = second();
        let alone = Mongodb::on(program, dir, Data::Kept, false).await?;
        alone.ask(LOCAL, doc! {"dropDatabase": 1}).await?;
        let (program, dir) = alone.finish().await?;
        // Its data goes up to a second, and a number within that. A new
        // replica set starts at the first number of the second it is made
        // in, and MongoDB 9 aborts if its data is later than that.
        while second() == stopped {
            sleep(START_EVERY).await;
        }
        Ok(Arc::new(Template { program, dir }))
    }

    async fn time_is_real(&self) -> ToolResult<()> {
        let expire = doc! {"setParameter": 1, "ttlMonitorEnabled": true};
        self.ask("admin", expire).await.map(drop)
    }

    async fn stop(self: Box<Self>) -> ToolResult<()> {
        Mongodb::stop(*self).await
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

#[async_trait]
impl engine::Template for Template {
    async fn serve(self: Arc<Self>) -> ToolResult<Box<dyn Server>> {
        let dir = Directory::new("spul-mongodb-")?;
        let program = self.program.clone();
        let server = Mongodb::on(program, dir, Data::CopyOf(self), true).await?;
        Ok(Box::new(server))
    }
}

/// Why the server did not do all that a command asks. A write that fails is
/// in a list of its own, in an answer that says that all is well.
fn refused(answer: &Document) -> Option<String> {
    let writes = answer.get_array("writeErrors").ok();
    let write = writes.and_then(|writes| writes.first()?.as_document());
    let concern = answer.get_document("writeConcernError").ok();
    let why = [Some(answer), write, concern].into_iter().flatten();
    let mut why = why.filter_map(|of| of.get_str("errmsg").ok());
    why.next().map(str::to_owned)
}

/// Why there is no server.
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

/// A server on `data`, in `dir`, that answers on the port it is returned with.
async fn answering(
    program: &Path,
    dir: &Path,
    data: &Data,
    in_set: bool,
) -> Result<(Process, u16), Failed> {
    data.put(dir).await?;
    let port = free_port("MongoDB")?;
    let mut server = spawn(program, dir, port, in_set)?;
    up(&mut server, dir, port).await?;
    Ok((server, port))
}

/// That `server` failed, quoting what it said was wrong.
fn failed(server: &Process, what: &str) -> ToolError {
    failed_saying(server, what, tells)
}

/// Whether a line of the server's output says what is wrong: one that is no
/// part of its log, an error there, or where it crashed. Its log is JSON,
/// most of it on what goes well.
fn tells(line: &str) -> bool {
    !line.starts_with('{')
        || [r#""s":"E""#, r#""s":"F""#, r#""msg":"Frame""#]
            .iter()
            .any(|s| line.contains(s))
}

/// Starts `program` on `port` and the data in `dir`. No document expires
/// there yet: MongoDB goes by the machine's clock, which may be years from
/// the session's.
fn spawn(program: &Path, dir: &Path, port: u16, in_set: bool) -> ToolResult<Process> {
    let (data, port) = (dir.join(DATA), port.to_string());
    let data = data.to_string_lossy();
    let mut args = vec!["--dbpath", &data, "--port", &port, "--bind_ip", "127.0.0.1"];
    args.extend(["--quiet", "--wiredTigerCacheSizeGB", "0.25"]);
    args.extend(["--setParameter", "ttlMonitorEnabled=false"]);
    // Its own notes on how it runs, which nobody reads.
    args.extend(["--setParameter", "diagnosticDataCollectionEnabled=false"]);
    args.extend(system::MONGOD);
    if in_set {
        args.extend(["--replSet", SET]);
    }
    let args: Vec<String> = args.into_iter().map(str::to_owned).collect();
    let what = "the MongoDB server of a slice's database".to_owned();
    let command = program.to_string_lossy();
    Process::start(what, &command, &args, dir, &BTreeMap::new()).map_err(|e| {
        if e.kind() == ErrorKind::NotFound {
            return internal(
                "no MongoDB found for the slice's databases: put mongod on the PATH, or set \
                 SPUL_MONGOD to it"
                    .into(),
            );
        }
        internal(format!("cannot start {command}: {e}"))
    })
}

/// Waits until `server` answers on `port`. It is asked for its directory, as
/// another server may have taken the port.
async fn up(server: &mut Process, dir: &Path, port: u16) -> Result<(), Failed> {
    let deadline = Instant::now() + START_TIMEOUT;
    let own = dir.join(DATA);
    loop {
        if let Some(status) = server.exited() {
            server.drain().await;
            let why = format!("exited ({status}) before it answered");
            return Err(Failed::Exited(failed(server, &why)));
        }
        let asked = wire::ask(port, "admin", doc! {"getCmdLineOpts": 1});
        if let Ok(Ok(options)) = timeout(ANSWER, asked).await {
            let storage = |options: &Document| {
                let storage = options.get_document("parsed").ok()?.get_document("storage");
                Some(storage.ok()?.get_str("dbPath").ok()?.to_owned())
            };
            if storage(&options).is_some_and(|path| Path::new(&path) == own) {
                return Ok(());
            }
        }
        if Instant::now() >= deadline {
            let why = format!("did not answer within {} s", START_TIMEOUT.as_secs());
            return Err(Failed::Otherwise(failed(server, &why)));
        }
        sleep(START_EVERY).await;
    }
}

/// The second it is, by the machine's clock.
fn second() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map(|since| since.as_secs()).unwrap_or_default()
}

/// The program to start. A path is taken from where Spul runs, not from the
/// server's own directory.
fn program() -> ToolResult<PathBuf> {
    let given = std::env::var_os("SPUL_MONGOD").filter(|v| !v.is_empty());
    let program = given.map_or_else(|| "mongod".into(), PathBuf::from);
    if program.components().count() == 1 {
        return Ok(program);
    }
    std::path::absolute(&program)
        .map_err(|e| internal(format!("SPUL_MONGOD {}: {e}", program.display())))
}

#[cfg(all(test, unix))]
mod tests_unix;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_quotes_what_went_wrong_and_not_the_rest_of_the_log() {
        assert!(tells("mongod: error while loading shared libraries"));
        assert!(tells(r#"{"s":"E",  "msg":"Address already in use"}"#));
        assert!(tells(r#"{"s":"F",  "msg":"aborting"}"#));
        assert!(!tells(r#"{"s":"I",  "msg":"Shutting down"}"#));
        // Where it crashed, which it does not call an error.
        let frame = r#"{"s":"I",  "msg":"Frame","attr":{"frame":{"s":"main"}}}"#;
        assert!(tells(frame));
    }
}
