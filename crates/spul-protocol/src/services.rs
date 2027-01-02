//! The `[services]`, `[slices]` and `[databases]` tables of `spul.toml`,
//! mirroring `spec/services.schema.json`. See `spec/services.md`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The three tables, as they sit side by side in `spul.toml`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServicesConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub services: Option<BTreeMap<String, Service>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slices: Option<BTreeMap<String, Slice>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub databases: Option<BTreeMap<String, Database>>,
}

/// One service: how Spul starts it, what it runs on and what it needs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Service {
    /// The program and its arguments, run without a shell in `dir`.
    pub start: Vec<String>,
    /// Relative to `spul.toml`; its directory when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    pub runtime: Runtime,
    /// Processes of the service that run beside `start`, such as a job
    /// runner: each a program and its arguments, run as `start` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workers: Option<Vec<Vec<String>>>,
    /// The one port it can listen on (1 or more). When absent, each session
    /// gives it a free one, as `PORT` and wherever its table has `${port}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// A path Spul polls with `GET` until it answers 2xx, for a service
    /// without a probe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready: Option<String>,
    /// Extra variables. A value can hold where Spul runs a service or a
    /// database, as `${services.pricing.url}` or `${databases.shop.host}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<BTreeMap<String, String>>,
    /// The databases it uses; see [`Service::databases`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<DatabaseNames>,
    /// Whether Spul loads its service probe; see [`Service::has_probe`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub periodic: Option<Vec<PeriodicWork>>,
}

impl Service {
    /// Whether Spul loads a probe into it: never when its runtime has no
    /// probe, otherwise unless `probe` is false.
    pub fn has_probe(&self) -> bool {
        self.runtime.has_probe() && self.probe.unwrap_or(true)
    }

    /// The keys of `[databases]` it names. Spul sets the variable of each.
    pub fn databases(&self) -> &[String] {
        match &self.database {
            None => &[],
            Some(DatabaseNames::One(name)) => std::slice::from_ref(name),
            Some(DatabaseNames::Several(names)) => names,
        }
    }
}

/// One database a service uses, or a list of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DatabaseNames {
    One(String),
    Several(Vec<String>),
}

/// What a service runs on, which says which probe Spul loads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Runtime {
    /// Node.js, probed through `--import`.
    Node,
    /// Python, probed through a `.pth` hook.
    Python,
    /// Ruby, probed through `-r` in `RUBYOPT`.
    Ruby,
    /// Anything else, with no probe yet.
    Other,
}

impl Runtime {
    pub fn has_probe(self) -> bool {
        !matches!(self, Runtime::Other)
    }
}

/// Work a service does on a schedule. Settling never waits for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeriodicWork {
    /// The name the probe reports it under.
    pub name: String,
    /// How often it runs, on the world's clock.
    pub every_ms: u64,
}

/// Services that run for real in a test. Calls to any other service are
/// answered by the world.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slice {
    pub services: Vec<String>,
}

/// A database Spul runs for the services that name it. A Postgres, a MySQL or
/// a MariaDB one is built by one of `migrations` and `migrate`; a Redis one starts empty and
/// has no field but `engine` and `variable`; a MongoDB one can have `migrate`
/// too. A SQLite one is a file, built as a Postgres one is or by nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Database {
    pub engine: DatabaseEngine,
    /// The variable that carries its URL; see [`Database::url_variable`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variable: Option<String>,
    /// The form of its URL, for MySQL, MariaDB and SQLite; see [`Database::url_form`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// A directory of files applied in name order, relative to `spul.toml`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migrations: Option<String>,
    /// The project's own command that builds it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migrate: Option<Migrate>,
    /// Further databases that belong to this one, such as a framework's
    /// cache or queue: each a name, by the variable that carries its URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub also: Option<BTreeMap<String, String>>,
    /// The function that fills it after the migrations: a module path
    /// relative to `spul.toml`, optionally `#name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<String>,
}

impl Database {
    /// The variable that carries its URL to the services that name it.
    pub fn url_variable(&self) -> &str {
        self.variable.as_deref().unwrap_or(match self.engine {
            DatabaseEngine::Postgres
            | DatabaseEngine::Mysql
            | DatabaseEngine::Mariadb
            | DatabaseEngine::Sqlite => "DATABASE_URL",
            DatabaseEngine::Redis => "REDIS_URL",
            DatabaseEngine::Mongodb => "MONGODB_URI",
        })
    }

    /// The form of its URL, with `{host}`, `{port}`, `{user}` and
    /// `{database}` where those go, or, for SQLite, `{path}`. `None` for an
    /// engine that has but one.
    pub fn url_form(&self) -> Option<&str> {
        match self.engine {
            DatabaseEngine::Mysql | DatabaseEngine::Mariadb => {
                let usual = "mysql://{user}@{host}:{port}/{database}";
                Some(self.url.as_deref().unwrap_or(usual))
            }
            DatabaseEngine::Sqlite => Some(self.url.as_deref().unwrap_or("sqlite:///{path}")),
            DatabaseEngine::Postgres | DatabaseEngine::Redis | DatabaseEngine::Mongodb => None,
        }
    }

    /// What builds it, or `None` when it names neither way or both, which
    /// the schema rejects for an engine that [`DatabaseEngine::is_sql`]. Nothing builds a Redis database, and
    /// a MongoDB or a SQLite one need not be built.
    pub fn built_by(&self) -> Option<BuiltBy<'_>> {
        match (&self.migrations, &self.migrate) {
            (Some(dir), None) => Some(BuiltBy::Files(dir)),
            (None, Some(migrate)) => Some(BuiltBy::Command(migrate)),
            _ => None,
        }
    }
}

/// What is wrong with a database for which [`Database::built_by`] is `None`.
pub fn unbuilt(name: &str) -> String {
    format!("database {name} needs migrations or migrate, and not both")
}

/// How a [`Database`] is built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltBy<'a> {
    /// The files of this directory, in name order.
    Files(&'a str),
    Command(&'a Migrate),
}

/// The command that builds a database, as the project itself runs it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Migrate {
    /// The program and its arguments, run without a shell in `dir`, with
    /// `DATABASE_URL`, or the variable of its database, naming an empty database.
    pub command: Vec<String>,
    /// Relative to `spul.toml`; its directory when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<BTreeMap<String, String>>,
    /// The files and directories that decide what it writes, relative to
    /// `spul.toml`.
    pub inputs: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DatabaseEngine {
    Postgres,
    Redis,
    Mongodb,
    Mysql,
    Mariadb,
    Sqlite,
}

impl DatabaseEngine {
    /// Its name in `spul.toml`.
    pub fn name(self) -> &'static str {
        match self {
            DatabaseEngine::Postgres => "postgres",
            DatabaseEngine::Redis => "redis",
            DatabaseEngine::Mongodb => "mongodb",
            DatabaseEngine::Mysql => "mysql",
            DatabaseEngine::Mariadb => "mariadb",
            DatabaseEngine::Sqlite => "sqlite",
        }
    }

    /// Whether its databases are built by `migrations` or `migrate`, one of
    /// which each needs, and can have others beside them.
    pub fn is_sql(self) -> bool {
        use DatabaseEngine::{Mariadb, Mysql, Postgres};
        matches!(self, Postgres | Mysql | Mariadb)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_service_has_a_probe_unless_its_runtime_has_none_or_it_says_so() {
        let mut service = Service {
            start: vec!["node".into(), "s.js".into()],
            dir: None,
            runtime: Runtime::Node,
            workers: None,
            port: Some(4001),
            ready: None,
            env: None,
            database: None,
            probe: None,
            periodic: None,
        };
        assert!(service.has_probe());
        service.probe = Some(false);
        assert!(!service.has_probe());
        service.probe = None;
        service.runtime = Runtime::Other;
        assert!(!service.has_probe());
        service.probe = Some(true);
        assert!(!service.has_probe(), "other has no probe to load");
        service.runtime = Runtime::Ruby;
        assert!(service.has_probe());
    }

    #[test]
    fn a_service_names_one_database_or_several() {
        let named = |database: serde_json::Value| {
            let service = serde_json::json!({
                "start": ["s"], "runtime": "other", "port": 1, "database": database
            });
            let service: Service = serde_json::from_value(service).unwrap();
            service.databases().to_vec()
        };
        assert_eq!(named(serde_json::json!("shop")), ["shop"]);
        assert_eq!(named(serde_json::json!(["shop", "jobs"])), ["shop", "jobs"]);
        assert!(named(serde_json::Value::Null).is_empty());
    }

    #[test]
    fn a_databases_url_goes_in_its_engines_variable_unless_it_names_one() {
        let variable = |fields: &str| {
            let database: Database = serde_json::from_str(fields).unwrap();
            database.url_variable().to_owned()
        };
        assert_eq!(variable(r#"{"engine":"postgres"}"#), "DATABASE_URL");
        assert_eq!(variable(r#"{"engine":"redis"}"#), "REDIS_URL");
        assert_eq!(variable(r#"{"engine":"mongodb"}"#), "MONGODB_URI");
        assert_eq!(variable(r#"{"engine":"mysql"}"#), "DATABASE_URL");
        assert_eq!(variable(r#"{"engine":"mariadb"}"#), "DATABASE_URL");
        assert_eq!(
            variable(r#"{"engine":"redis","variable":"CACHE_URL"}"#),
            "CACHE_URL"
        );
    }

    #[test]
    fn a_mysql_or_mariadb_database_has_the_usual_url_unless_it_gives_a_form() {
        let form = |fields: &str| {
            let database: Database = serde_json::from_str(fields).unwrap();
            database.url_form().map(str::to_owned)
        };
        let usual = Some("mysql://{user}@{host}:{port}/{database}".to_owned());
        assert_eq!(form(r#"{"engine":"mysql"}"#), usual);
        assert_eq!(form(r#"{"engine":"mariadb"}"#), usual);
        let own = r#"{"engine":"mysql","url":"mysql2://{host}:{port}/{database}"}"#;
        assert_eq!(form(own).unwrap(), "mysql2://{host}:{port}/{database}");
        assert_eq!(form(r#"{"engine":"postgres"}"#), None);
    }

    #[test]
    fn a_sqlite_database_has_the_path_of_its_file_in_its_url() {
        let form = |fields: &str| {
            let database: Database = serde_json::from_str(fields).unwrap();
            assert_eq!(database.url_variable(), "DATABASE_URL");
            database.url_form().map(str::to_owned)
        };
        let usual = form(r#"{"engine":"sqlite"}"#);
        assert_eq!(usual.as_deref(), Some("sqlite:///{path}"));
        let own = form(r#"{"engine":"sqlite","url":"file:{path}"}"#);
        assert_eq!(own.as_deref(), Some("file:{path}"));
    }

    #[test]
    fn a_database_is_built_by_files_or_by_a_command_and_never_both() {
        let migrate = Migrate {
            command: vec!["bin/rails".into(), "db:prepare".into()],
            dir: None,
            env: None,
            inputs: vec!["db".into()],
        };
        let mut database = Database {
            engine: DatabaseEngine::Postgres,
            variable: None,
            url: None,
            migrations: Some("db".into()),
            migrate: None,
            also: None,
            seed: None,
        };
        assert_eq!(database.built_by(), Some(BuiltBy::Files("db")));
        database.migrate = Some(migrate.clone());
        assert_eq!(database.built_by(), None);
        database.migrations = None;
        assert_eq!(database.built_by(), Some(BuiltBy::Command(&migrate)));
        database.migrate = None;
        assert_eq!(database.built_by(), None);
    }
}
