//! Which services a slice runs, checked against the tables: a slice or
//! service that names a service or database not declared is a tool error,
//! as are two names that read the same in an environment variable.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use spul_protocol::services::{unbuilt, Service, ServicesConfig};
use spul_protocol::tool::{ToolError, ToolResult};

use crate::databases::beside;
use crate::env::env_name;

/// One service the slice runs: its name, its table and its directory.
#[derive(Debug, Clone, PartialEq)]
pub struct Planned {
    pub name: String,
    pub service: Service,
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
            if let Some(db) = &service.database {
                if !databases.is_some_and(|d| d.contains_key(db)) {
                    return Err(bad(format!(
                        "service {name} names database {db}, which [databases] does not declare"
                    )));
                }
            }
            let dir = match &service.dir {
                Some(dir) => root.join(dir),
                None => root.to_path_buf(),
            };
            Ok(Planned {
                name,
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

/// Checks the databases: how each is built, the variables their tables set,
/// and that no two have one name on the server.
fn check_databases(config: &ServicesConfig) -> ToolResult<()> {
    let services = || config.services.iter().flatten();
    let mut on_server: BTreeMap<String, &str> = BTreeMap::new();
    for (name, database) in config.databases.iter().flatten() {
        if database.built_by().is_none() {
            return Err(bad(unbuilt(name)));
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
            let on_it = services().filter(|(_, s)| s.database.as_ref() == Some(name));
            let sets = |s: &Service| s.env.as_ref().is_some_and(|e| e.contains_key(var));
            if let Some((service, _)) = on_it.clone().find(|(_, s)| sets(s)) {
                return Err(bad(format!(
                    "service {service}: env cannot set {var}, which database {name} sets"
                )));
            }
        }
        let others: BTreeSet<String> = also().map(|(_, other)| beside(name, other)).collect();
        for named in others.into_iter().chain([name.clone()]) {
            if let Some(other) = on_server.insert(named.clone(), name) {
                return Err(bad(format!(
                    "databases {other} and {name} both have one called {named} on the server"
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
    for (name, service) in services {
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
