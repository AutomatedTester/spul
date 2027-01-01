//! The databases of slices, built once. Creating a cluster and applying the
//! migrations takes most of the time a slice takes to start. So the first
//! server of some databases is shut down once they are built, and each slice
//! gets a server of its own on a copy of that cluster. Slices share nothing,
//! roles and settings included.
//!
//! Migrations whose result may differ the next time, because they read
//! another file or write the time, are applied for each slice. What a
//! column's default gives the rows they insert is not looked for: such a row
//! has the time, or the random id, of when the databases were built.
//!
//! A database that its project's own command builds is kept until the
//! command or one of its declared inputs changes, whatever else it reads.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sha2::{Digest, Sha256};
use spul_protocol::services::{unbuilt, BuiltBy, Database};
use spul_protocol::tool::{ToolError, ToolResult};
use tokio::sync::{watch, RwLock};

use crate::postgres::{sql_files, unreadable, DatabaseClock, Postgres, Template};
use crate::refs;
use crate::run::{is_withheld, Process};

/// How long a project's command has to build its databases.
const MIGRATE_TIMEOUT: Duration = Duration::from_secs(300);

/// Builds each set of databases once, and keeps it until it is dropped or
/// their migrations change. Clones share what they keep.
#[derive(Debug, Clone, Default)]
pub struct Databases {
    slots: Arc<Mutex<HashMap<Vec<String>, Arc<Slot>>>>,
    led: Arc<BTreeMap<String, String>>,
    shuts: Shuts,
    /// Held to read by each call that builds or copies them.
    under_way: Arc<RwLock<()>>,
    /// Whether they are to be built no more.
    stopping: Arc<watch::Sender<bool>>,
}

/// What keeps a command that builds databases from other hosts.
pub struct Shut {
    /// The variables that send its requests to what refuses them.
    pub vars: BTreeMap<String, String>,
    /// What was refused so far, each named `METHOD url`. Refusing ends when
    /// this is dropped.
    pub refused: Box<dyn Fn() -> Vec<String> + Send + Sync>,
}

type Shutting = Pin<Box<dyn Future<Output = ToolResult<Shut>> + Send>>;

/// Makes one for each command, or none.
#[derive(Clone, Default)]
struct Shuts(Option<Arc<dyn Fn() -> Shutting + Send + Sync>>);

impl std::fmt::Debug for Shuts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Shuts").field(&self.0.is_some()).finish()
    }
}

/// How one database is built, with those beside it.
#[derive(Debug, Clone, PartialEq)]
pub struct Recipe {
    how: How,
    /// The variable that carries its URL.
    variable: String,
    /// The databases beside it, by the variable that carries each one's URL.
    also: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq)]
enum How {
    /// The `.sql` files of a directory, in name order.
    Files(PathBuf),
    /// The project's own command.
    Command {
        command: Vec<String>,
        dir: PathBuf,
        env: BTreeMap<String, String>,
        /// The files and directories that decide what it writes.
        inputs: Vec<PathBuf>,
    },
}

/// The name on the server of the database `other` beside `database`.
pub(crate) fn beside(database: &str, other: &str) -> String {
    format!("{database}_{other}")
}

impl Recipe {
    /// How `database`, called `name`, is built. `root` is the directory of
    /// `spul.toml`.
    pub fn new(name: &str, database: &Database, root: &Path) -> ToolResult<Recipe> {
        let how = match database.built_by() {
            Some(BuiltBy::Files(dir)) => How::Files(root.join(dir)),
            Some(BuiltBy::Command(migrate)) => How::Command {
                command: migrate.command.clone(),
                dir: root.join(migrate.dir.as_deref().unwrap_or_default()),
                env: migrate.env.clone().unwrap_or_default(),
                inputs: migrate.inputs.iter().map(|i| root.join(i)).collect(),
            },
            None => return Err(ToolError::Internal(unbuilt(name))),
        };
        let also = database.also.clone().unwrap_or_default();
        let variable = database.url_variable().to_owned();
        Ok(Recipe {
            how,
            variable,
            also,
        })
    }

    /// The variables that carry the URLs of this database, called `name`, and
    /// of those beside it, on `postgres`.
    pub fn urls(&self, name: &str, postgres: &Postgres) -> BTreeMap<String, String> {
        let also = self.also.iter();
        let also = also.map(|(var, other)| (var.clone(), postgres.url(&beside(name, other))));
        also.chain([(self.variable.clone(), postgres.url(name))])
            .collect()
    }

    /// The databases it makes on the server: `name`, and those beside it.
    fn databases(&self, name: &str) -> BTreeSet<String> {
        let others = self.also.values().map(|other| beside(name, other));
        others.chain([name.to_owned()]).collect()
    }

    async fn build(
        &self,
        name: &str,
        postgres: &Postgres,
        led: &BTreeMap<String, String>,
        shuts: &Shuts,
    ) -> ToolResult<()> {
        let others: BTreeSet<&String> = self.also.values().collect();
        for other in others {
            postgres.create_empty(&beside(name, other)).await?;
        }
        let (command, dir, env) = match &self.how {
            How::Files(migrations) => return postgres.create(name, migrations).await,
            How::Command {
                command, dir, env, ..
            } => (command, dir, env),
        };
        postgres.create_empty(name).await?;
        let mut vars = led.clone();
        vars.retain(|var, _| !is_withheld(var));
        let own = postgres.url(name);
        // Checked to be its own before anything started.
        let give = |_, _: &str, part: &str| refs::part(&own, part);
        vars.extend(refs::expand_all(&format!("database {name}"), env, give)?);
        let shut = match &shuts.0 {
            Some(shut) => Some(shut().await?),
            None => None,
        };
        vars.extend(shut.iter().flat_map(|shut| shut.vars.clone()));
        vars.extend(self.urls(name, postgres));
        let what = format!("the command that builds database {name}");
        let process = Process::spawn(what, command, dir, &vars)?;
        let ended = process.succeed(MIGRATE_TIMEOUT).await;
        let refused = shut.map(|shut| (shut.refused)()).unwrap_or_default();
        match ended {
            Err(ToolError::Internal(why)) if !refused.is_empty() => {
                Err(ToolError::Internal(format!(
                    "{why}\nSpul let nothing it asked of other hosts through: {}",
                    refused.join(", ")
                )))
            }
            ended => ended,
        }
    }
}

/// One set of databases.
#[derive(Debug, Default)]
struct Slot {
    /// Locked while they are built, so that slices starting together build
    /// them once.
    kept: tokio::sync::Mutex<Kept>,
    /// How many builds of them have failed.
    failures: AtomicU64,
}

/// What is kept of one set of databases: the last build, or why it failed,
/// with the hash of what it was from.
#[derive(Debug, Default)]
struct Kept {
    built: Option<Built>,
    failed: Option<([u8; 32], ToolError)>,
}

#[derive(Debug)]
struct Built {
    /// The hash of the migrations it was built from.
    from: [u8; 32],
    template: Arc<Template>,
}

impl Postgres {
    /// The clock of the databases that `recipes` built here. They keep real
    /// time until it is first set.
    pub fn clock(&self, recipes: &BTreeMap<String, Recipe>) -> DatabaseClock {
        let databases = recipes.iter().flat_map(|(name, r)| r.databases(name));
        DatabaseClock::new(self, databases)
    }
}

impl Databases {
    /// Gives each project's command the variables of `led`, as its services
    /// have them (`Driver::led` in `spul-build`).
    pub fn led(led: BTreeMap<String, String>) -> Databases {
        Databases {
            led: Arc::new(led),
            ..Databases::default()
        }
    }

    /// Keeps each project's command from other hosts with what `shut` makes.
    pub fn shut_in(self, shut: impl Fn() -> Shutting + Send + Sync + 'static) -> Databases {
        Databases {
            shuts: Shuts(Some(Arc::new(shut))),
            ..self
        }
    }

    /// Starts a server with `databases`, each as its recipe leaves it. A
    /// migration or a command that fails is a tool error that names it.
    pub async fn serve(&self, databases: &BTreeMap<String, Recipe>) -> ToolResult<Postgres> {
        let _under_way = self.under_way.read().await;
        let mut stopping = self.stopping.subscribe();
        // Dropping the build ends its command and its server.
        tokio::select! {
            biased;
            _ = stopping.wait_for(|stopping| *stopping) => Err(ToolError::Internal(
                "Spul is shutting down: it builds no more databases".into(),
            )),
            served = self.built(databases) => served,
        }
    }

    async fn built(&self, databases: &BTreeMap<String, Recipe>) -> ToolResult<Postgres> {
        let Some(from) = hash(databases)? else {
            return self.build(databases).await;
        };
        let slot = self.slot(databases);
        let came = slot.failures.load(Ordering::SeqCst);
        let mut kept = slot.kept.lock().await;
        // A build that failed while this waited is not tried again at once.
        // One that hangs would otherwise take its whole time for each.
        if slot.failures.load(Ordering::SeqCst) != came {
            if let Some((_, why)) = kept.failed.as_ref().filter(|(of, _)| *of == from) {
                return Err(why.clone());
            }
        }
        if let Some(built) = kept.built.as_ref().filter(|built| built.from == from) {
            let template = built.template.clone();
            drop(kept);
            if let Ok(postgres) = template.clone().serve().await {
                return Ok(postgres);
            }
            // Something cleaned up temporary files, or moved Postgres: they
            // are built again, unless another slice has done so by now.
            kept = slot.kept.lock().await;
            if let Some(built) = kept.built.as_ref().filter(|b| b.from == from) {
                if !Arc::ptr_eq(&built.template, &template) {
                    let template = built.template.clone();
                    drop(kept);
                    return template.serve().await;
                }
            }
        }
        *kept = Kept::default();
        let template = match self.template(databases).await {
            Ok(template) => template,
            Err(why) => {
                kept.failed = Some((from, why.clone()));
                slot.failures.fetch_add(1, Ordering::SeqCst);
                return Err(why);
            }
        };
        // A migration saved while they were built may be in them or not, so
        // they are for this slice alone.
        if hash(databases)? == Some(from) {
            let template = template.clone();
            kept.built = Some(Built { from, template });
        }
        drop(kept);
        template.serve().await
    }

    async fn template(&self, databases: &BTreeMap<String, Recipe>) -> ToolResult<Arc<Template>> {
        let postgres = self.build(databases).await?;
        Ok(Arc::new(postgres.into_template().await?))
    }

    async fn build(&self, databases: &BTreeMap<String, Recipe>) -> ToolResult<Postgres> {
        let postgres = Postgres::start().await?;
        for (name, recipe) in databases {
            let built = async {
                recipe
                    .build(name, &postgres, &self.led, &self.shuts)
                    .await?;
                for database in recipe.databases(name) {
                    postgres.follow_the_clock(&database).await?;
                }
                Ok(())
            };
            if let Err(e) = built.await {
                let _ = postgres.stop().await;
                return Err(e);
            }
        }
        Ok(postgres)
    }

    fn slot(&self, databases: &BTreeMap<String, Recipe>) -> Arc<Slot> {
        let names = databases.keys().cloned().collect();
        let mut slots = self.slots.lock().expect("databases lock");
        slots.entry(names).or_default().clone()
    }

    /// Ends what is being built, waits until that has gone, and deletes what
    /// it keeps. It builds no more. Servers already started go on.
    pub async fn stop(&self) {
        self.stopping.send_replace(true);
        drop(self.under_way.write().await);
        self.slots.lock().expect("databases lock").clear();
    }
}

/// The hash of all that builds the databases, or `None` when a migration may
/// do something else the next time, though it is the same.
fn hash(databases: &BTreeMap<String, Recipe>) -> ToolResult<Option<[u8; 32]>> {
    let mut hasher = Sha256::new();
    let mut add = |bytes: &[u8]| {
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    };
    for (name, recipe) in databases {
        add(format!("{:?}", recipe.also).as_bytes());
        let dir = match &recipe.how {
            How::Files(dir) => dir,
            how @ How::Command { inputs, .. } => {
                add(name.as_bytes());
                add(format!("{how:?}").as_bytes());
                add(recipe.variable.as_bytes());
                for input in inputs {
                    hash_input(input, &mut add).map_err(|(path, e)| {
                        ToolError::Internal(format!(
                            "cannot read {}, an input of the command that builds database \
                             {name}: {e}",
                            path.display()
                        ))
                    })?;
                }
                continue;
            }
        };
        let unreadable = |e| unreadable(name, dir, &e);
        let files = sql_files(dir).map_err(unreadable)?;
        add(name.as_bytes());
        add(&(files.len() as u64).to_le_bytes());
        for file in files {
            let sql = std::fs::read(&file).map_err(unreadable)?;
            let text = String::from_utf8_lossy(&sql).to_lowercase();
            if reads_elsewhere(&text) || writes_the_time(&text) {
                return Ok(None);
            }
            add(file.file_name().unwrap_or_default().as_encoded_bytes());
            add(&sql);
        }
    }
    Ok(Some(hasher.finalize().into()))
}

/// Adds a file, or every file under a directory by name, but what tools write
/// there: hidden directories, Python's caches and installed packages. What the
/// build graph leaves out besides, such as build output, only has them built
/// again more often. An error comes with the path it is about.
fn hash_input(input: &Path, add: &mut impl FnMut(&[u8])) -> Result<(), (PathBuf, std::io::Error)> {
    let at = |path: &Path| {
        let path = path.to_path_buf();
        move |e| (path, e)
    };
    if !std::fs::metadata(input).map_err(at(input))?.is_dir() {
        add(&std::fs::read(input).map_err(at(input))?);
        return Ok(());
    }
    let entries = std::fs::read_dir(input).map_err(at(input))?;
    let entries = entries.collect::<Result<Vec<_>, _>>();
    let mut entries = entries.map_err(at(input))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let (path, name) = (entry.path(), entry.file_name());
        let text = name.to_string_lossy();
        if entry.file_type().map_err(at(&path))?.is_dir() {
            if text.starts_with('.') || matches!(&*text, "node_modules" | "__pycache__") {
                continue;
            }
        } else if !std::fs::metadata(&path).is_ok_and(|file| file.is_file()) {
            // Not a link to a directory, which may lead back here, nor a
            // server's socket or pipe, which nothing can be read from.
            continue;
        }
        add(name.as_encoded_bytes());
        hash_input(&path, add)?;
    }
    add(b"");
    Ok(())
}

/// Whether a migration may read more than itself: another file, a command's
/// output, another server or the environment. `sql` is in lower case. Text
/// that only looks like it costs speed.
fn reads_elsewhere(sql: &str) -> bool {
    // psql's own commands: \i and \ir, \copy, \!, \set and \getenv.
    let commands = ["\\i", "\\copy", "\\!", "\\set", "\\getenv"];
    // The server's: functions such as pg_read_file, and foreign tables.
    let server = [
        "pg_read_",
        "pg_ls_",
        "pg_stat_file",
        "lo_import",
        "foreign table",
        "foreign schema",
        "dblink",
    ];
    if commands.iter().chain(&server).any(|c| sql.contains(c)) {
        return true;
    }
    // COPY from a file or a program, not the rows that follow it.
    sql.split(';').any(|statement| {
        let words: Vec<&str> = statement.split_whitespace().collect();
        let from = |w: &[&str]| w[0] == "from" && (w[1].contains('\'') || w[1] == "program");
        words.contains(&"copy")
            && (words.windows(2).any(from) || words.iter().any(|w| w.starts_with("from'")))
    })
}

/// Whether a migration, in lower case, may write the time it runs at. A
/// column's default, or a function it only defines, does not.
fn writes_the_time(sql: &str) -> bool {
    let times = [
        "now()",
        "current_date",
        "current_time",
        "localtime",
        "_timestamp()",
        "timeofday",
        "'now'",
        "'today'",
        "'tomorrow'",
        "'yesterday'",
    ];
    let mut run = String::new();
    for line in sql.lines().filter(|l| !l.trim_start().starts_with("--")) {
        run.push_str(line);
        run.push('\n');
    }
    // The body of a function is between a pair of $$, as a DO block's is.
    let mut kept = String::new();
    for (i, part) in run.split("$$").enumerate() {
        let before = kept.rsplit(';').next().unwrap_or_default();
        let defined = before.contains("function") || before.contains("procedure");
        if i % 2 == 0 || !defined {
            kept.push_str(part);
        }
    }
    kept.split(';').any(|statement| {
        let start = statement.trim_start();
        let shapes = start.starts_with("create table") || start.starts_with("alter table");
        let defines = shapes && !statement.contains("select");
        !defines && times.iter().any(|time| statement.contains(time))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_migration_that_reads_more_than_itself_is_told_apart() {
        for sql in [
            "\\i seed.sql",
            "SELECT 1; \\ir ../seed.sql",
            "\\copy t from 'rows.csv'",
            "\\set today `date`",
            "COPY t (a, b)\n  FROM '/srv/rows.csv' WITH (FORMAT csv);",
            "copy t from program 'curl x';",
            "INSERT INTO t VALUES (pg_read_file('/etc/hostname'));",
            "COPY t FROM'/srv/rows.csv'",
            "CREATE FOREIGN TABLE f (n int) SERVER files;",
        ] {
            assert!(reads_elsewhere(&sql.to_lowercase()), "{sql}");
        }
        for sql in [
            "CREATE TABLE copies (n int);",
            "COPY t (a) FROM stdin;\n1\n\\.\n",
            "\\restrict abc\nSELECT 1;",
            "INSERT INTO t SELECT a FROM u;",
        ] {
            assert!(!reads_elsewhere(&sql.to_lowercase()), "{sql}");
        }
    }

    #[test]
    fn a_migration_that_writes_the_time_is_told_apart() {
        for sql in [
            "INSERT INTO t VALUES (now() + interval '1 hour');",
            "CREATE TABLE t AS SELECT CURRENT_DATE AS day;",
            "DO $$ BEGIN UPDATE t SET at = now(); END $$;",
            "INSERT INTO t VALUES ('today');",
        ] {
            assert!(writes_the_time(&sql.to_lowercase()), "{sql}");
        }
        for sql in [
            "-- Orders.\nCREATE TABLE t (at timestamptz DEFAULT now());",
            "ALTER TABLE t ADD at timestamptz DEFAULT CURRENT_TIMESTAMP;",
            "CREATE FUNCTION touch() RETURNS trigger AS $$ BEGIN NEW.at = now(); \
             RETURN NEW; END $$ LANGUAGE plpgsql;",
            "INSERT INTO t VALUES ('2026-01-01');",
        ] {
            assert!(!writes_the_time(&sql.to_lowercase()), "{sql}");
        }
    }

    #[tokio::test]
    async fn databases_whose_files_went_are_built_again() {
        let databases = Databases::default();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("1.sql"), "CREATE TABLE t (n int);").unwrap();
        let recipe = Recipe {
            how: How::Files(dir.path().to_path_buf()),
            variable: "DATABASE_URL".into(),
            also: BTreeMap::new(),
        };
        let from = BTreeMap::from([("cart".to_owned(), recipe)]);
        match databases.serve(&from).await {
            Ok(pg) => pg.stop().await.unwrap(),
            Err(e) if std::env::var("SPUL_REQUIRE_POSTGRES").as_deref() == Ok("1") => panic!("{e}"),
            Err(e) => return eprintln!("skipped: {e}"),
        }
        // As a cleaner of temporary files does.
        let slot = databases.slot(&from);
        let kept = slot
            .kept
            .lock()
            .await
            .built
            .as_ref()
            .unwrap()
            .template
            .clone();
        std::fs::remove_dir_all(kept.dir()).unwrap();
        let pg = databases.serve(&from).await.unwrap();
        pg.query("cart", "SELECT n FROM t").await.unwrap();
        pg.stop().await.unwrap();
    }
}
