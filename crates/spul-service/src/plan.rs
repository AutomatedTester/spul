//! Which services a slice runs, checked against the tables: a slice or
//! service that names a service or database not declared is a tool error,
//! as are two names that read the same in an environment variable.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use spul_protocol::services::{unbuilt, Database, DatabaseEngine, Service, ServicesConfig};
use spul_protocol::tool::{ToolError, ToolResult};

use crate::databases::beside;
use crate::env::env_name;
use crate::refs::{self, Kind, PORT};

/// One service the slice runs: its name, its table and its directory.
#[derive(Debug, Clone, PartialEq)]
pub struct Planned {
    pub name: String,
    pub service: Service,
    /// The port it listens on in this session: its table's, or the one that
    /// [`crate::ports::give`] gives it.
    pub port: Option<u16>,
    /// `dir` resolved against the directory of `spul.toml`.
    pub dir: PathBuf,
}

/// One of the commands a service runs: its `start`, or one of its
/// `workers`. Each has a probe token of its own.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Member {
    pub service: String,
    /// The worker's place in the service's `workers`, or `None` for `start`.
    pub worker: Option<usize>,
}

impl Member {
    pub fn start(service: impl Into<String>) -> Member {
        Member {
            service: service.into(),
            worker: None,
        }
    }

    pub fn worker(service: impl Into<String>, worker: usize) -> Member {
        Member {
            service: service.into(),
            worker: Some(worker),
        }
    }
}

impl std::fmt::Display for Member {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(worker) = self.worker {
            write!(f, "worker {} of ", worker + 1)?;
        }
        write!(f, "service {}", self.service)
    }
}

impl Planned {
    /// The port it listens on.
    pub(crate) fn port(&self) -> ToolResult<u16> {
        self.port
            .ok_or_else(|| bad(format!("service {} was given no port", self.name)))
    }

    /// `command` with the port in place of each `${port}`.
    pub(crate) fn with_port(&self, command: &[String]) -> ToolResult<Vec<String>> {
        let port = self.port()?.to_string();
        let given = |argument: &String| argument.replace(PORT, &port);
        Ok(command.iter().map(given).collect())
    }

    /// Its workers, in the order the table has them.
    pub fn workers(&self) -> &[Vec<String>] {
        self.service.workers.as_deref().unwrap_or_default()
    }

    /// Everything it runs: its `start`, then its workers.
    pub fn members(&self) -> impl Iterator<Item = Member> + '_ {
        let workers = 0..self.workers().len();
        let workers = workers.map(|worker| Member::worker(&self.name, worker));
        std::iter::once(Member::start(&self.name)).chain(workers)
    }
}

fn bad(message: String) -> ToolError {
    ToolError::Internal(message)
}

/// The services `slice` runs, in the slice's order, or every declared
/// service, by name, when `slice` is `None`. `root` is the directory of
/// `spul.toml`.
pub fn plan(config: &ServicesConfig, slice: Option<&str>, root: &Path) -> ToolResult<Vec<Planned>> {
    let empty = BTreeMap::new();
    let services = config.services.as_ref().unwrap_or(&empty);
    let databases = config.databases.as_ref();
    check(config)?;
    let names: Vec<String> = match slice {
        None => services.keys().cloned().collect(),
        Some(name) => {
            let slices = config.slices.as_ref();
            let slice = slices
                .and_then(|s| s.get(name))
                .ok_or_else(|| bad(format!("no slice called {name} in [slices]")))?;
            slice.services.clone()
        }
    };
    names
        .into_iter()
        .map(|name| {
            let service = services
                .get(&name)
                .ok_or_else(|| bad(format!("no service called {name} in [services]")))?;
            for db in service.databases() {
                let Some(database) = databases.and_then(|d| d.get(db)) else {
                    return Err(bad(format!(
                        "service {name} names database {db}, which [databases] does not declare"
                    )));
                };
                match database.engine {
                    DatabaseEngine::Sqlite => {
                        return Err(ToolError::NotImplemented("SQLite databases"));
                    }
                    DatabaseEngine::Postgres
                    | DatabaseEngine::Redis
                    | DatabaseEngine::Mysql
                    | DatabaseEngine::Mariadb => {}
                    DatabaseEngine::Mongodb => {}
                }
            }
            let dir = match &service.dir {
                Some(dir) => root.join(dir),
                None => root.to_path_buf(),
            };
            Ok(Planned {
                name,
                port: service.port,
                service: service.clone(),
                dir,
            })
        })
        .collect()
}

/// The variables Spul sets, besides every `SPUL_` name, and those that
/// would undo them.
const RESERVED: [&str; 31] = [
    "PORT",
    "DATABASE_URL",
    "NODE_OPTIONS",
    "PYTHONPATH",
    "RUBYOPT",
    "RUBYLIB",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
    "NODE_USE_ENV_PROXY",
    "NODE_EXTRA_CA_CERTS",
    "SSL_CERT_FILE",
    "REQUESTS_CA_BUNDLE",
    "CURL_CA_BUNDLE",
    "OTEL_EXPORTER_OTLP_ENDPOINT",
    "OTEL_EXPORTER_OTLP_PROTOCOL",
    "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT",
    "OTEL_EXPORTER_OTLP_TRACES_PROTOCOL",
    "OTEL_TRACES_EXPORTER",
    "OTEL_TRACES_SAMPLER",
    "OTEL_TRACES_SAMPLER_ARG",
    "OTEL_SDK_DISABLED",
    "OTEL_BSP_SCHEDULE_DELAY",
    "OTEL_BSP_MAX_EXPORT_BATCH_SIZE",
    "OTEL_METRICS_EXPORTER",
    "OTEL_LOGS_EXPORTER",
];

/// A name of a service, slice or database: lower-case letters, digits, `_`
/// and `-`, starting with a letter, and not `browser` or `spul`, which
/// name Spul's own processes.
fn check_name(name: &str) -> ToolResult<()> {
    let mut chars = name.chars();
    let ok = chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
        && name != "browser"
        && name != "spul";
    if ok {
        Ok(())
    } else {
        Err(bad(format!("{name:?} cannot name a service, slice or database: use a-z, 0-9, _ and -, starting with a letter, and not browser or spul")))
    }
}

/// Whether Spul sets the variable `name` itself.
fn reserved(name: &str) -> bool {
    RESERVED.contains(&name) || name.starts_with("SPUL_")
}

/// Checks what the `env` of services and of `migrate` commands refer to. What
/// a URL lacks is known only once there is one.
fn check_references(config: &ServicesConfig) -> ToolResult<()> {
    let declared = |name: &str| config.services.iter().any(|all| all.contains_key(name));
    for (name, service) in config.services.iter().flatten() {
        let give = |kind, to: &str, part: &str| {
            match kind {
                Kind::Port => {}
                Kind::Service if to == name => {
                    return Err("that is the service itself".into());
                }
                Kind::Service if !declared(to) => {
                    return Err(format!("there is no service called {to}"));
                }
                Kind::Database if !service.databases().iter().any(|db| db == to) => {
                    return Err(format!("the service does not name database {to}"));
                }
                _ => refs::check_part(kind, part)?,
            }
            Ok(String::new())
        };
        let env = service.env.iter().flatten();
        for (var, value) in env {
            refs::expand(&format!("service {name}"), var, value, give)?;
        }
    }
    for (name, database) in config.databases.iter().flatten() {
        let give = |kind, to: &str, part: &str| {
            if kind != Kind::Database || to != name {
                return Err("the command of a database can refer only to itself".into());
            }
            refs::check_part(kind, part).map(|()| String::new())
        };
        let env = database.migrate.iter().flat_map(|m| m.env.iter().flatten());
        for (var, value) in env {
            refs::expand(&format!("database {name}"), var, value, give)?;
        }
    }
    Ok(())
}

/// The databases that a MySQL or a MariaDB server keeps for itself.
const MYSQLS_OWN: [&str; 4] = ["mysql", "sys", "information_schema", "performance_schema"];

/// Whether every brace in `url` is that of one of `parts`, as in `{port}`.
fn is_form(url: &str, parts: &[&str]) -> bool {
    let mut rest = url;
    while let Some(at) = rest.find(['{', '}']) {
        let part = rest[at..].strip_prefix('{');
        match part.and_then(|part| part.split_once('}')) {
            Some((part, after)) if parts.contains(&part) => rest = after,
            _ => return false,
        }
    }
    true
}

/// Checks the databases: how each is built, the variables their tables set,
/// and that no two have one name on the server.
fn check_databases(config: &ServicesConfig) -> ToolResult<()> {
    let mut on_server: BTreeMap<String, &str> = BTreeMap::new();
    for (name, database) in config.databases.iter().flatten() {
        if database.engine.is_sql() && database.built_by().is_none() {
            return Err(bad(unbuilt(name)));
        }
        if database.migrations.is_some() && database.migrate.is_some() {
            return Err(bad(format!(
                "database {name} can have migrations or migrate, and not both"
            )));
        }
        let env = database.migrate.iter().flat_map(|m| m.env.iter().flatten());
        let env = || env.clone().map(|(var, _)| var);
        let also = || database.also.iter().flatten();
        if let Some(var) = env().chain(also().map(|(v, _)| v)).find(|v| reserved(v)) {
            return Err(bad(format!(
                "database {name} cannot set {var}, which is Spul's to set"
            )));
        }
        for (var, other) in also() {
            check_name(other)?;
            if env().any(|v| v == var) {
                return Err(bad(format!(
                    "database {name}: both also and migrate's env set {var}"
                )));
            }
        }
        if let Some(var) = env().find(|var| *var == database.url_variable()) {
            return Err(bad(format!(
                "database {name}: its URL and migrate's env both set {var}: give it another \
                 variable"
            )));
        }
        if let Some((var, _)) = also().find(|(var, _)| *var == database.url_variable()) {
            return Err(bad(format!(
                "database {name}: its URL and also both set {var}: give it another variable"
            )));
        }
        // It has a server of its own. A SQLite one is a file beside the others.
        if !database.engine.is_sql() && database.engine != DatabaseEngine::Sqlite {
            continue;
        }
        let others: BTreeSet<String> = also().map(|(_, other)| beside(name, other)).collect();
        let mysql = matches!(
            database.engine,
            DatabaseEngine::Mysql | DatabaseEngine::Mariadb
        );
        // A name on two servers is refused as well: what a query's record
        // says of its database is the name alone.
        for named in others.into_iter().chain([name.clone()]) {
            if mysql && MYSQLS_OWN.contains(&named.as_str()) {
                return Err(bad(format!(
                    "database {name}: the server keeps a database of its own called {named}: \
                     give this one another name"
                )));
            }
            if let Some(other) = on_server.insert(named.clone(), name) {
                return Err(bad(format!(
                    "databases {other} and {name} both have one called {named}"
                )));
            }
        }
    }
    let services = config.services.iter().flatten();
    services.into_iter().try_for_each(|(name, service)| {
        let sets = |db: &String| config.databases.as_ref()?.get(db).map(|d| (db.clone(), d));
        check_variables(name, service, service.databases().iter().filter_map(sets))
    })
}

/// Checks that no two of a service's databases, nor one and the service
/// itself, set the same variable.
fn check_variables<'a>(
    name: &str,
    service: &Service,
    databases: impl Iterator<Item = (String, &'a Database)>,
) -> ToolResult<()> {
    let own = service.env.iter().flat_map(|env| env.keys());
    let own = own.map(|var| (var.as_str(), "its env".to_owned()));
    let mut set: BTreeMap<&str, String> = own.collect();
    for (db, database) in databases {
        let also = database.also.iter().flat_map(|also| also.keys());
        let vars = also.map(String::as_str).chain([database.url_variable()]);
        for var in vars {
            if let Some(other) = set.insert(var, format!("database {db}")) {
                return Err(bad(format!(
                    "service {name}: both {other} and database {db} set {var}: give a database \
                     another variable"
                )));
            }
        }
    }
    Ok(())
}

/// Checks what the schema checks too, for tables read without it, and what
/// it cannot: names that collide once upper-cased,
/// slices naming undeclared services, and `probe = true` on a runtime with
/// no probe.
fn check(config: &ServicesConfig) -> ToolResult<()> {
    let empty = BTreeMap::new();
    let services = config.services.as_ref().unwrap_or(&empty);
    let mut seen: BTreeMap<String, &str> = BTreeMap::new();
    let names = services
        .keys()
        .chain(config.slices.iter().flat_map(|s| s.keys()))
        .chain(config.databases.iter().flat_map(|d| d.keys()));
    for name in names {
        check_name(name)?;
    }
    for (name, database) in config.databases.iter().flatten() {
        let Database {
            engine,
            variable,
            url,
            migrations,
            migrate,
            also,
            seed,
        } = database;
        let sqlite = *engine == DatabaseEngine::Sqlite;
        if sqlite && seed.is_some() {
            return Err(bad(format!(
                "database {name}: a SQLite database is built by migrations or migrate, so it has \
                 no seed"
            )));
        }
        if let Some(url) = url.as_ref().filter(|_| sqlite) {
            if url.matches("{path}").count() != 1 || !is_form(url, &["path"]) {
                return Err(bad(format!(
                    "database {name}: url needs {{path}} once, and nothing else in braces, not \
                     {url:?}"
                )));
            }
        }
        let mysql = matches!(engine, DatabaseEngine::Mysql | DatabaseEngine::Mariadb);
        if let Some(url) = url.as_ref().filter(|_| !sqlite) {
            if !mysql {
                return Err(bad(format!(
                    "database {name}: only a MySQL, a MariaDB or a SQLite database has a url"
                )));
            }
            let lacks = ["{port}", "{database}"].iter().any(|p| !url.contains(p));
            if lacks || !is_form(url, &["host", "port", "user", "database"]) {
                return Err(bad(format!(
                    "database {name}: url needs {{port}} and {{database}}, can have {{host}} and \
                     {{user}}, and nothing else in braces, not {url:?}"
                )));
            }
        }
        let built = migrations.is_some() || migrate.is_some() || also.is_some() || seed.is_some();
        if *engine == DatabaseEngine::Redis && built {
            return Err(bad(format!(
                "database {name}: a Redis database starts empty, so it has no migrations, \
                 migrate, also or seed"
            )));
        }
        if *engine == DatabaseEngine::Mongodb {
            if migrations.is_some() || also.is_some() || seed.is_some() {
                return Err(bad(format!(
                    "database {name}: a MongoDB database starts empty or is built by migrate, so \
                     it has no migrations, also or seed"
                )));
            }
            if ["admin", "config", "local"].contains(&name.as_str()) {
                return Err(bad(format!(
                    "database {name}: MongoDB keeps a database of its own called {name}: give this \
                     one another name"
                )));
            }
        }
        let own = |var: &String| RESERVED.contains(&var.as_str()) || var.starts_with("SPUL_");
        if let Some(var) = variable.as_ref().filter(|var| own(var)) {
            return Err(bad(format!(
                "database {name}: variable cannot be {var}, which is Spul's to set"
            )));
        }
    }
    for (name, service) in services {
        let names = service.databases();
        let twice = (1..names.len()).any(|i| names[..i].contains(&names[i]));
        if twice || (service.database.is_some() && names.is_empty()) {
            return Err(bad(format!(
                "service {name}: database names one database or more, each once"
            )));
        }
        for var in service.env.iter().flat_map(|e| e.keys()) {
            if reserved(var) {
                return Err(bad(format!(
                    "service {name}: env cannot set {var}, which is Spul's to set"
                )));
            }
        }
        if let Some(ready) = &service.ready {
            if !ready.starts_with('/') || ready.chars().any(|c| c.is_whitespace() || c.is_control())
            {
                return Err(bad(format!(
                    "service {name}: ready must be one path starting with /, not {ready:?}"
                )));
            }
        }
        if let Some(other) = seen.insert(env_name(name), name) {
            return Err(bad(format!(
                "services {other} and {name} have the same environment name, SPUL_SERVICE_{}_URL",
                env_name(name)
            )));
        }
        if service.probe == Some(true) && !service.runtime.has_probe() {
            return Err(bad(format!(
                "service {name}: runtime other has no probe to load"
            )));
        }
        if service.start.is_empty() {
            return Err(bad(format!("service {name} has no start command")));
        }
        let mut workers = service.workers.iter().flatten();
        if let Some(empty) = workers.position(|command| command.is_empty()) {
            let worker = Member::worker(name, empty);
            return Err(bad(format!("{worker} has no command")));
        }
    }
    check_databases(config)?;
    check_references(config)?;
    for (slice, s) in config.slices.iter().flatten() {
        for name in &s.services {
            if !services.contains_key(name) {
                return Err(bad(format!(
                    "slice {slice} names service {name}, which [services] does not declare"
                )));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    /// Why this database, and a service that names `names`, are refused.
    fn refused(database: Value, names: Value) -> String {
        let config = json!({
            "services": {"shop": {
                "start": ["s"], "runtime": "other", "port": 1, "database": names
            }},
            "databases": {"jobs": database},
        });
        let config: ServicesConfig = serde_json::from_value(config).unwrap();
        plan(&config, None, Path::new("/repo"))
            .unwrap_err()
            .to_string()
    }

    #[test]
    fn a_mongodb_database_has_no_migrations() {
        let files = json!({"engine": "mongodb", "migrations": "db"});
        let files = refused(files, json!("jobs"));
        assert!(files.contains("no migrations"), "{files}");
    }

    #[test]
    fn a_mysql_or_mariadb_database_is_built_and_its_url_checked() {
        for engine in ["mysql", "mariadb"] {
            let built = json!({"engine": engine, "migrations": "db", "url": "mysql+pymysql://{user}@{host}:{port}/{database}"});
            let config = json!({
                "services": {"shop": {
                    "start": ["s"], "runtime": "other", "port": 1, "database": "jobs"
                }},
                "databases": {"jobs": built},
            });
            let config: ServicesConfig = serde_json::from_value(config).unwrap();
            assert_eq!(plan(&config, None, Path::new("/repo")).unwrap().len(), 1);
            let unbuilt = refused(json!({"engine": engine}), json!("jobs"));
            assert!(unbuilt.contains("needs migrations or migrate"), "{unbuilt}");
            for url in [
                "mysql://{host}/{database}",
                "mysql://{port}/{database}/{token}",
                "mysql://{po{host}rt}:{port}/{database}",
            ] {
                let url = json!({"engine": engine, "migrations": "db", "url": url});
                let url = refused(url, json!("jobs"));
                assert!(url.contains("needs {port} and {database}"), "{url}");
            }
        }
        let postgres = json!({"engine": "postgres", "migrations": "db", "url": "postgresql"});
        let postgres = refused(postgres, json!("jobs"));
        assert!(postgres.contains("has a url"), "{postgres}");
    }

    #[test]
    fn a_sqlite_database_is_checked_and_said_to_be_missing() {
        let sqlite = |more: serde_json::Value| {
            let mut database = json!({"engine": "sqlite"});
            let fields = database.as_object_mut().unwrap();
            fields.extend(more.as_object().unwrap().clone());
            refused(database, json!("jobs"))
        };
        for good in [
            json!({}),
            json!({"migrations": "db", "url": "file:{path}", "also": {"QUEUE_URL": "queue"}}),
        ] {
            let good = sqlite(good);
            assert!(good.contains("SQLite databases"), "{good}");
        }
        for url in ["file:shop.db", "{path}{path}", "{path}?{mode}"] {
            let url = sqlite(json!({"url": url}));
            assert!(url.contains("needs {path} once"), "{url}");
        }
        let seed = sqlite(json!({"seed": "seed.ts"}));
        assert!(seed.contains("no seed"), "{seed}");
        let migrate = json!({"command": ["m"], "inputs": ["db"]});
        let both = sqlite(json!({"migrations": "db", "migrate": migrate}));
        assert!(both.contains("and not both"), "{both}");
    }

    #[test]
    fn a_mysql_database_has_no_name_of_the_servers_own_or_of_another_database() {
        let planned = |databases: serde_json::Value| {
            let config = json!({
                "services": {"shop": {"start": ["s"], "runtime": "other", "port": 1}},
                "databases": databases,
            });
            let config: ServicesConfig = serde_json::from_value(config).unwrap();
            plan(&config, None, Path::new("/repo"))
        };
        let sys = planned(json!({"sys": {"engine": "mysql", "migrations": "db"}}));
        let sys = sys.unwrap_err().to_string();
        assert!(sys.contains("called sys"), "{sys}");
        let beside = |other: &str| {
            planned(json!({
                "shop": {"engine": "mysql", "migrations": "db", "also": {"QUEUE_URL": "queue"}},
                "shop_queue": {"engine": other, "migrations": "db"},
            }))
        };
        for engine in ["mysql", "postgres"] {
            let same = beside(engine).unwrap_err().to_string();
            assert!(same.contains("both have one called shop_queue"), "{same}");
        }
        let composed = planned(json!({"information": {
            "engine": "mariadb", "migrations": "db", "also": {"X_URL": "schema"}
        }}));
        let composed = composed.unwrap_err().to_string();
        assert!(composed.contains("called information_schema"), "{composed}");
    }

    #[test]
    fn a_mongodb_database_is_not_called_as_one_of_mongodbs_own() {
        let planned = |name: &str| {
            let config = json!({
                "services": {"shop": {
                    "start": ["s"], "runtime": "other", "port": 1, "database": name,
                }},
                "databases": {name: {"engine": "mongodb"}},
            });
            let config: ServicesConfig = serde_json::from_value(config).unwrap();
            plan(&config, None, Path::new("/repo"))
        };
        assert_eq!(planned("shop").unwrap().len(), 1);
        let own = planned("admin").unwrap_err().to_string();
        assert!(own.contains("called admin"), "{own}");
    }

    #[test]
    fn a_table_the_schema_would_refuse_is_refused_here_too() {
        let redis = json!({"engine": "redis"});
        let twice = refused(redis.clone(), json!(["jobs", "jobs"]));
        assert!(twice.contains("each once"), "{twice}");
        let none = refused(redis, json!([]));
        assert!(none.contains("one database or more"), "{none}");
        let built = refused(
            json!({"engine": "redis", "migrations": "db"}),
            json!("jobs"),
        );
        assert!(built.contains("starts empty"), "{built}");
        let own = refused(
            json!({"engine": "redis", "variable": "PORT"}),
            json!("jobs"),
        );
        assert!(own.contains("cannot be PORT"), "{own}");
    }
}
