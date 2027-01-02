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
use spul_protocol::services::{unbuilt, BuiltBy, Database, DatabaseEngine};
use spul_protocol::tool::{ToolError, ToolResult};
use tokio::sync::{watch, RwLock};

use crate::engine::{self, Clock, Engine, Server, Template};
use crate::refs::{self, DatabaseUrl};
use crate::run::{is_withheld, Process};

/// How long a project's command has to build its databases.
const MIGRATE_TIMEOUT: Duration = Duration::from_secs(300);

/// Builds each set of databases once, and keeps it until it is dropped or
/// their migrations change. Clones share what they keep.
#[derive(Debug, Clone, Default)]
pub struct Databases {
    slots: Arc<Mutex<HashMap<Set, Arc<Slot>>>>,
    led: Arc<BTreeMap<String, String>>,
    shuts: Shuts,
    /// Held to read by each call that builds or copies them.
    under_way: Arc<RwLock<()>>,
    /// Whether they are to be built no more.
    stopping: Arc<watch::Sender<bool>>,
}

/// The name of an engine, and those of some databases of it.
type Set = (&'static str, Vec<String>);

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
    engine: DatabaseEngine,
    how: How,
    /// The variable that carries its URL.
    variable: String,
    /// The form of that URL, where its engine has more than one.
    url: Option<String>,
    /// The databases beside it, by the variable that carries each one's URL.
    also: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq)]
enum How {
    /// Nothing does: it starts empty.
    Empty,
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
            None if database.engine == DatabaseEngine::Mongodb => How::Empty,
            None => return Err(ToolError::Internal(unbuilt(name))),
        };
        let also = database.also.clone().unwrap_or_default();
        let variable = database.url_variable().to_owned();
        Ok(Recipe {
            engine: database.engine,
            how,
            variable,
            url: database.url_form().map(str::to_owned),
            also,
        })
    }

    /// The variables that carry the URLs of this database, called `name`, and
    /// of those beside it, on `server`.
    pub fn urls(&self, name: &str, server: &dyn Server) -> BTreeMap<String, String> {
        let url = |database: &str| self.url(database, server);
        let also = self.also.iter();
        let also = also.map(|(var, other)| (var.clone(), url(&beside(name, other))));
        also.chain([(self.variable.clone(), url(name))]).collect()
    }

    /// What carries the URL of `database`, this one or one beside it.
    fn url(&self, database: &str, server: &dyn Server) -> String {
        match &self.url {
            Some(form) => server.url_in(form, database),
            None => server.url(database),
        }
    }

    /// The URL of this database, called `name`, for a reference to it.
    fn referred(&self, name: &str, server: &dyn Server) -> DatabaseUrl {
        DatabaseUrl {
            given: self.url(name, server),
            usual: server.url(name),
        }
    }

    /// The databases it makes on the server: `name`, and those beside it.
    fn databases(&self, name: &str) -> BTreeSet<String> {
        let others = self.also.values().map(|other| beside(name, other));
        others.chain([name.to_owned()]).collect()
    }

    async fn build(
        &self,
        name: &str,
        server: &dyn Server,
        led: &BTreeMap<String, String>,
        shuts: &Shuts,
    ) -> ToolResult<()> {
        let others: BTreeSet<&String> = self.also.values().collect();
        for other in others {
            server.create_empty(&beside(name, other)).await?;
        }
        let (command, dir, env) = match &self.how {
            How::Empty => return server.create_empty(name).await,
            How::Files(migrations) => return create(server, name, migrations).await,
            How::Command {
                command, dir, env, ..
            } => (command, dir, env),
        };
        server.create_empty(name).await?;
        let mut vars = led.clone();
        vars.retain(|var, _| !is_withheld(var));
        let own = self.referred(name, server);
        // Checked to be its own before anything started.
        let give = |_, _: &str, part: &str| own.part(part);
        vars.extend(refs::expand_all(&format!("database {name}"), env, give)?);
        let shut = match &shuts.0 {
            Some(shut) => Some(shut().await?),
            None => None,
        };
        vars.extend(shut.iter().flat_map(|shut| shut.vars.clone()));
        vars.extend(self.urls(name, server));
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

/// Creates `database` afresh on `server`, replacing one of that name, and
/// applies each `.sql` file of `migrations` in name order. A migration that
/// fails is a tool error naming it.
pub async fn create(server: &dyn Server, database: &str, migrations: &Path) -> ToolResult<()> {
    let files = sql_files(migrations).map_err(|e| unreadable(database, migrations, &e))?;
    server.create_empty(database).await?;
    for file in files {
        server.apply(database, &file).await?;
    }
    Ok(())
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
    template: Arc<dyn Template>,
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

    /// Starts the servers of `databases`: one for each engine, or for each
    /// database where they do not share one. They have what `saved` holds, or
    /// else what their recipes leave (see [`Databases::serve`]).
    pub async fn servers(
        &self,
        databases: BTreeMap<String, Recipe>,
        saved: Option<&Saved>,
    ) -> ToolResult<Servers> {
        self.servers_of(databases, engine::of, saved).await
    }

    async fn servers_of(
        &self,
        databases: BTreeMap<String, Recipe>,
        of: impl Fn(DatabaseEngine) -> ToolResult<&'static dyn Engine>,
        saved: Option<&Saved>,
    ) -> ToolResult<Servers> {
        let mut engines = BTreeMap::new();
        for (name, recipe) in databases {
            let engine = of(recipe.engine)?;
            let alone = (!engine.shares_a_server()).then(|| name.clone());
            let (_, its) = engines
                .entry((engine.name(), alone))
                .or_insert_with(|| (engine, BTreeMap::new()));
            its.insert(name, recipe);
        }
        let starting = engines.into_values().map(|(engine, recipes)| async move {
            let server = match saved {
                Some(saved) => saved.of(engine.name(), &recipes)?.serve().await?,
                None => self.serve(engine, &recipes).await?,
            };
            Ok::<_, ToolError>(Serving {
                engine: engine.name(),
                server,
                recipes,
            })
        });
        futures_util::future::try_join_all(starting)
            .await
            .map(Servers)
    }

    /// Starts a server of `engine` with `databases`, each as its recipe
    /// leaves it. A migration or a command that fails is a tool error that
    /// names it.
    pub async fn serve(
        &self,
        engine: &dyn Engine,
        databases: &BTreeMap<String, Recipe>,
    ) -> ToolResult<Box<dyn Server>> {
        let _under_way = self.under_way.read().await;
        let mut stopping = self.stopping.subscribe();
        // Dropping the build ends its command and its server.
        tokio::select! {
            biased;
            _ = stopping.wait_for(|stopping| *stopping) => Err(ToolError::Internal(
                "Spul is shutting down: it builds no more databases".into(),
            )),
            served = self.built(engine, databases) => served,
        }
    }

    async fn built(
        &self,
        engine: &dyn Engine,
        databases: &BTreeMap<String, Recipe>,
    ) -> ToolResult<Box<dyn Server>> {
        let Some(from) = hash(engine, databases)? else {
            return self.build(engine, databases).await;
        };
        let slot = self.slot(engine, databases);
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
            if let Ok(server) = template.clone().serve().await {
                return Ok(server);
            }
            // Something cleaned up temporary files, or moved the server's
            // program: they are built again, unless another slice has done so
            // by now.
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
        let template = match self.template(engine, databases).await {
            Ok(template) => template,
            Err(why) => {
                kept.failed = Some((from, why.clone()));
                slot.failures.fetch_add(1, Ordering::SeqCst);
                return Err(why);
            }
        };
        // A migration saved while they were built may be in them or not, so
        // they are for this slice alone.
        if hash(engine, databases)? == Some(from) {
            let template = template.clone();
            kept.built = Some(Built { from, template });
        }
        drop(kept);
        template.serve().await
    }

    async fn template(
        &self,
        engine: &dyn Engine,
        databases: &BTreeMap<String, Recipe>,
    ) -> ToolResult<Arc<dyn Template>> {
        let server = self.build(engine, databases).await?;
        server.keep().await
    }

    async fn build(
        &self,
        engine: &dyn Engine,
        databases: &BTreeMap<String, Recipe>,
    ) -> ToolResult<Box<dyn Server>> {
        let server = engine.start().await?;
        for (name, recipe) in databases {
            let built = async {
                recipe.build(name, &*server, &self.led, &self.shuts).await?;
                for database in recipe.databases(name) {
                    server.built(&database).await?;
                }
                Ok(())
            };
            if let Err(e) = built.await {
                let _ = server.stop().await;
                return Err(e);
            }
        }
        Ok(server)
    }

    fn slot(&self, engine: &dyn Engine, databases: &BTreeMap<String, Recipe>) -> Arc<Slot> {
        let names = (engine.name(), databases.keys().cloned().collect());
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

/// The servers of a slice's databases.
/// Dropping it stops them.
#[derive(Debug, Default)]
pub struct Servers(Vec<Serving>);

/// What the databases of a slice held when it ended, for others to start
/// from. Deleted when dropped.
#[derive(Debug, Default)]
pub struct Saved(HashMap<Set, Arc<dyn Template>>);

impl Saved {
    fn of(
        &self,
        engine: &'static str,
        databases: &BTreeMap<String, Recipe>,
    ) -> ToolResult<Arc<dyn Template>> {
        let set = (engine, databases.keys().cloned().collect());
        self.0.get(&set).cloned().ok_or_else(|| {
            let names = set.1.join(", ");
            ToolError::Internal(format!("what was saved does not hold {engine}'s {names}"))
        })
    }
}

/// A server, and how the databases on it were built.
#[derive(Debug)]
struct Serving {
    engine: &'static str,
    server: Box<dyn Server>,
    recipes: BTreeMap<String, Recipe>,
}

impl Servers {
    /// The variables that carry the URLs of each database and of those beside
    /// it, by the database's name.
    pub fn urls(&self) -> BTreeMap<String, BTreeMap<String, String>> {
        let of = |serving: &Serving| {
            let recipes = serving.recipes.iter();
            let urls = recipes.map(|(name, r)| (name.clone(), r.urls(name, &*serving.server)));
            urls.collect::<Vec<_>>()
        };
        self.0.iter().flat_map(of).collect()
    }

    /// The URL of each database, by its name, for what refers to it.
    pub fn referred(&self) -> BTreeMap<String, DatabaseUrl> {
        let of = |serving: &Serving| {
            let recipes = serving.recipes.iter();
            let urls = recipes.map(|(name, r)| (name.clone(), r.referred(name, &*serving.server)));
            urls.collect::<Vec<_>>()
        };
        self.0.iter().flat_map(of).collect()
    }

    /// The clock of all the databases. They keep real time until it is first
    /// set.
    pub fn clock(&self) -> Clocks {
        let of = |serving: &Serving| {
            let recipes = serving.recipes.iter();
            let databases = recipes.flat_map(|(name, r)| r.databases(name));
            serving.server.clock(databases.collect())
        };
        Clocks(self.0.iter().filter_map(of).collect())
    }

    /// Says that the session has no clock of its own.
    pub async fn time_is_real(&self) -> ToolResult<()> {
        let told = self.0.iter().map(|serving| serving.server.time_is_real());
        futures_util::future::try_join_all(told).await.map(drop)
    }

    /// Stops them all and keeps what they hold, for others to start from.
    /// Nothing may still use them.
    pub async fn keep(self) -> ToolResult<Saved> {
        let keeping = self.0.into_iter().map(|serving| async move {
            let names = serving.recipes.into_keys().collect();
            Ok::<_, ToolError>(((serving.engine, names), serving.server.keep().await?))
        });
        let kept = futures_util::future::try_join_all(keeping).await?;
        Ok(Saved(kept.into_iter().collect()))
    }

    /// Stops them all, and gives what went wrong.
    pub async fn stop(self) -> Vec<ToolError> {
        let stopping = self.0.into_iter().map(|serving| serving.server.stop());
        let stopped = futures_util::future::join_all(stopping).await;
        stopped.into_iter().filter_map(Result::err).collect()
    }
}

/// What sets the time that a slice's databases read.
#[derive(Debug)]
pub struct Clocks(Vec<Box<dyn Clock>>);

impl Clocks {
    /// Sets the time, in milliseconds since 1970. A database that does not
    /// take it is a tool error.
    pub async fn set(&mut self, now_ms: f64) -> ToolResult<()> {
        let set = self.0.iter_mut().map(|clock| clock.set(now_ms));
        let set = futures_util::future::join_all(set).await;
        set.into_iter().collect()
    }

    /// Lets go of the databases, so that an app may drop or copy one.
    pub fn rest(&mut self) {
        for clock in &mut self.0 {
            clock.rest();
        }
    }
}

/// The hash of all that builds the databases, or `None` when a migration may
/// do something else the next time, though it is the same.
fn hash(engine: &dyn Engine, databases: &BTreeMap<String, Recipe>) -> ToolResult<Option<[u8; 32]>> {
    let mut hasher = Sha256::new();
    let mut add = |bytes: &[u8]| {
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    };
    for (name, recipe) in databases {
        add(format!("{:?}", recipe.also).as_bytes());
        let dir = match &recipe.how {
            How::Empty => {
                add(name.as_bytes());
                continue;
            }
            How::Files(dir) => dir,
            how @ How::Command { inputs, .. } => {
                add(name.as_bytes());
                add(format!("{how:?}").as_bytes());
                add(recipe.variable.as_bytes());
                add(recipe.url.as_deref().unwrap_or_default().as_bytes());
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
            if engine.may_differ(&text) {
                return Ok(None);
            }
            add(file.file_name().unwrap_or_default().as_encoded_bytes());
            add(&sql);
        }
    }
    Ok(Some(hasher.finalize().into()))
}

fn unreadable(database: &str, migrations: &Path, e: &std::io::Error) -> ToolError {
    ToolError::Internal(format!(
        "cannot read database {database}'s migrations in {}: {e}",
        migrations.display()
    ))
}

/// The `.sql` files of a directory, by name.
fn sql_files(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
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

#[cfg(test)]
mod tests {
    use std::any::Any;

    use async_trait::async_trait;

    use super::*;

    /// An engine that is only files: its server is a directory, and each
    /// database a file with its migrations one after another.
    #[derive(Debug, Default)]
    struct Files {
        /// Where each server that databases were built on is.
        built: Mutex<Vec<PathBuf>>,
        /// Whether each database has a server of its own.
        apart: bool,
    }

    #[derive(Debug)]
    struct Kept(tempfile::TempDir);

    #[async_trait]
    impl Engine for Files {
        fn name(&self) -> &'static str {
            "files"
        }
        fn shares_a_server(&self) -> bool {
            !self.apart
        }
        async fn start(&self) -> ToolResult<Box<dyn Server>> {
            let dir = tempfile::tempdir().unwrap();
            self.built.lock().unwrap().push(dir.path().to_path_buf());
            Ok(Box::new(Kept(dir)))
        }
        fn may_differ(&self, migration: &str) -> bool {
            migration.contains("random")
        }
    }

    #[async_trait]
    impl Server for Kept {
        fn url(&self, database: &str) -> String {
            format!("file:{}", self.0.path().join(database).display())
        }
        async fn create_empty(&self, database: &str) -> ToolResult<()> {
            std::fs::write(self.0.path().join(database), "").unwrap();
            Ok(())
        }
        async fn apply(&self, database: &str, migration: &Path) -> ToolResult<()> {
            let file = self.0.path().join(database);
            let was = std::fs::read_to_string(&file).unwrap();
            let more = std::fs::read_to_string(migration).unwrap();
            std::fs::write(file, was + &more).unwrap();
            Ok(())
        }
        async fn keep(self: Box<Self>) -> ToolResult<Arc<dyn Template>> {
            Ok(Arc::new(*self))
        }
        async fn stop(self: Box<Self>) -> ToolResult<()> {
            Ok(())
        }
        fn into_any(self: Box<Self>) -> Box<dyn Any> {
            self
        }
    }

    #[async_trait]
    impl Template for Kept {
        async fn serve(self: Arc<Self>) -> ToolResult<Box<dyn Server>> {
            let dir = tempfile::tempdir().unwrap();
            crate::directory::copy(self.0.path(), &dir.path().join("copy"), &[])
                .map_err(|e| ToolError::Internal(e.to_string()))?;
            for file in std::fs::read_dir(dir.path().join("copy")).unwrap() {
                let file = file.unwrap();
                std::fs::rename(file.path(), dir.path().join(file.file_name())).unwrap();
            }
            std::fs::remove_dir(dir.path().join("copy")).unwrap();
            Ok(Box::new(Kept(dir)))
        }
    }

    fn from(migration: &str) -> (tempfile::TempDir, BTreeMap<String, Recipe>) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("1.sql"), migration).unwrap();
        let recipe = Recipe {
            engine: DatabaseEngine::Postgres,
            how: How::Files(dir.path().to_path_buf()),
            variable: "DATABASE_URL".into(),
            url: None,
            also: BTreeMap::from([("QUEUE_URL".into(), "queue".into())]),
        };
        (dir, BTreeMap::from([("cart".to_owned(), recipe)]))
    }

    fn read(server: &dyn Server, database: &str) -> String {
        let url = server.url(database);
        std::fs::read_to_string(url.strip_prefix("file:").unwrap()).unwrap()
    }

    #[tokio::test]
    async fn an_engine_that_is_only_files_is_built_once_and_copied() {
        let (databases, files) = (Databases::default(), Files::default());
        let (dir, recipes) = from("one");
        let first = databases.serve(&files, &recipes).await.unwrap();
        let second = databases.serve(&files, &recipes).await.unwrap();
        for server in [&first, &second] {
            assert_eq!(read(&**server, "cart"), "one");
            assert_eq!(read(&**server, "cart_queue"), "");
        }
        assert_ne!(first.url("cart"), second.url("cart"));
        assert_eq!(files.built.lock().unwrap().len(), 1);
        assert!(first.clock(BTreeSet::new()).is_none());

        // What may differ the next time is built for each.
        std::fs::write(dir.path().join("1.sql"), "RANDOM").unwrap();
        for _ in 0..2 {
            let server = databases.serve(&files, &recipes).await.unwrap();
            assert_eq!(read(&*server, "cart"), "RANDOM");
        }
        assert_eq!(files.built.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn databases_share_a_server_unless_their_engine_keeps_them_apart() {
        for (apart, servers) in [(false, 1), (true, 2)] {
            let files = Files {
                apart,
                ..Files::default()
            };
            let files: &'static Files = Box::leak(Box::new(files));
            let (_dir, mut recipes) = from("one");
            recipes.insert("stock".into(), recipes["cart"].clone());
            let databases = Databases::default();
            let served = databases.servers_of(recipes, |_| Ok(files), None);
            let served = served.await.unwrap();
            assert_eq!(files.built.lock().unwrap().len(), servers);
            let urls = served.urls();
            for name in ["cart", "stock"] {
                let url = &urls[name]["DATABASE_URL"];
                assert!(url.ends_with(name), "{url}");
                assert!(urls[name]["QUEUE_URL"].ends_with(&format!("{name}_queue")));
            }
            assert!(served.stop().await.is_empty());
        }
    }

    #[tokio::test]
    async fn a_slice_starts_from_what_another_left_in_its_databases() {
        for apart in [false, true] {
            let files: &'static Files = Box::leak(Box::new(Files {
                apart,
                ..Files::default()
            }));
            let (_dir, mut recipes) = from("one");
            recipes.insert("stock".into(), recipes["cart"].clone());
            let databases = Databases::default();
            let start = |saved| databases.servers_of(recipes.clone(), |_| Ok(files), saved);
            let write = |servers: &Servers, text: &str| {
                for (name, urls) in servers.urls() {
                    let file = urls["QUEUE_URL"].strip_prefix("file:").unwrap().to_owned();
                    std::fs::write(file, format!("{name} {text}")).unwrap();
                }
            };
            let read = |servers: &Servers| {
                let urls = servers.urls().into_values();
                let files = urls.map(|urls| urls["QUEUE_URL"].clone());
                let text = files.map(|f| std::fs::read_to_string(&f["file:".len()..]).unwrap());
                text.collect::<Vec<_>>()
            };
            let first = start(None).await.unwrap();
            write(&first, "signed in");
            let saved = first.keep().await.unwrap();
            let built = files.built.lock().unwrap().len();

            // Twice, as the first changes only its own.
            for _ in 0..2 {
                let next = start(Some(&saved)).await.unwrap();
                assert_eq!(read(&next), ["cart signed in", "stock signed in"]);
                write(&next, "changed");
            }
            assert_eq!(files.built.lock().unwrap().len(), built);
            assert_eq!(read(&start(None).await.unwrap()), ["", ""]);

            // Never a start from half of it.
            recipes.insert("later".into(), recipes["cart"].clone());
            let start = databases.servers_of(recipes.clone(), |_| Ok(files), Some(&saved));
            let why = start.await.unwrap_err().to_string();
            assert!(why.contains("later"), "{why}");
        }
    }

    #[tokio::test]
    async fn databases_whose_files_went_are_built_again() {
        let (databases, files) = (Databases::default(), Files::default());
        let (_dir, recipes) = from("one");
        databases.serve(&files, &recipes).await.unwrap();
        // As a cleaner of temporary files does.
        let built = files.built.lock().unwrap()[0].clone();
        std::fs::remove_dir_all(built).unwrap();
        let server = databases.serve(&files, &recipes).await.unwrap();
        assert_eq!(read(&*server, "cart"), "one");
        assert_eq!(files.built.lock().unwrap().len(), 2);
    }
}
