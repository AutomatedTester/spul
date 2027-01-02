//! The services' nodes in the build graph, from `spul.toml`'s
//! `[services]`, `[databases]` and `[slices]` tables (see
//! `spec/services.md`).
//!
//! - `service:<name>` stands for a service's code: the files of its `dir`,
//!   the nearest package manifest and lockfile, what its modules import by
//!   relative path from elsewhere, the files of the workspace's packages it
//!   needs, and how it is started. It depends on its database. Files outside
//!   its `dir` that it reads in another way are not seen: name them in
//!   `[build.targets."service:<name>"]`, as `inputs`.
//! - `database:<name>` stands for a database as each test finds it: its
//!   migrations, or the command that builds it with that command's inputs,
//!   and its seed module with what that imports.
//! - `slice:<name>` stands for the services that run in it. Its hash is
//!   what a tape's provenance names as the `code` that answered, since an
//!   answer can depend on each of them.
//!
//! That hash is kept in tapes, which are committed. So it is the same on
//! every machine, whatever versions of Node.js or Python run the code, and
//! recording a tape does not move it: tapes are left out, and the files of
//! a package count here rather than its target, whose hash has both.
//!
//! A target whose tests run in the world depends on each slice its tests
//! can name, as it does on snapshots (see [`world`](crate::world)). These
//! nodes are never built or tested themselves.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use spul_protocol::{
    services::{
        unbuilt, BuiltBy, Database, DatabaseEngine, Runtime, Service, ServicesConfig, Slice,
    },
    tool::{ToolError, ToolResult},
    world::{TapesDecl, World},
};

use crate::world::{
    building_package, closure, manifest_at, normalize, package_at, reaches, setup_module,
};
use crate::{components::is_root_tape, files, Target, TargetKind};

/// The id prefix of a service's node.
pub const SERVICE: &str = "service:";
/// The id prefix of a database's node.
pub const DATABASE: &str = "database:";
/// The id prefix of a slice's node.
pub const SLICE: &str = "slice:";

/// The lockfiles that pin what each kind of package takes, by manifest.
const LOCKFILES: &[(&str, &[&str])] = &[
    ("package.json", crate::components::LOCKFILES),
    (
        "pyproject.toml",
        &["uv.lock", "poetry.lock", "pdm.lock", "pylock.toml"],
    ),
    ("Cargo.toml", &["Cargo.lock"]),
    ("Gemfile", &["Gemfile.lock"]),
];

/// What the nodes are made from.
struct Repo<'a> {
    root: PathBuf,
    /// The adapters' targets, by id: the packages a service can need.
    built: BTreeMap<&'a str, &'a Target>,
    /// Where a package's tapes are, from its directory.
    tapes: BTreeSet<PathBuf>,
}

/// The nodes of the three tables, sorted by id. `built` are the adapters'
/// targets, whose files a service's code can need.
pub fn targets(
    root: &Path,
    config: &ServicesConfig,
    world: Option<&World>,
    built: &[Target],
) -> ToolResult<Vec<Target>> {
    let overrides = world.iter().flat_map(|w| w.overrides.iter().flatten());
    let tapes = overrides.map(|o| o.tapes.as_ref());
    let tapes = tapes.chain([world.and_then(|w| w.tapes.as_ref())]);
    let dir = |t: Option<&TapesDecl>| t.and_then(|t| t.dir.clone()).unwrap_or("tapes".into());
    let repo = &Repo {
        root: normalize(root),
        built: built.iter().map(|t| (t.id.as_str(), t)).collect(),
        tapes: tapes.map(|t| normalize(Path::new(&dir(t)))).collect(),
    };
    let mut out = Vec::new();
    for (name, database) in config.databases.iter().flatten() {
        out.push(database_node(repo, name, database)?);
    }
    for (name, service) in config.services.iter().flatten() {
        for wanted in service.databases() {
            if !declares(&config.databases, wanted) {
                return Err(internal(format!(
                    "spul.toml: service {name} uses database {wanted}, which [databases] does \
                     not declare"
                )));
            }
        }
        out.push(service_node(repo, name, service, &config.databases)?);
    }
    for (name, slice) in config.slices.iter().flatten() {
        for service in &slice.services {
            if !declares(&config.services, service) {
                return Err(internal(format!(
                    "spul.toml: slice {name} runs service {service}, which [services] does not \
                     declare"
                )));
            }
        }
        let services = slice.services.iter().map(|s| format!("{SERVICE}{s}"));
        out.push(node(
            format!("{SLICE}{name}"),
            BTreeSet::new(),
            services.collect(),
            Vec::new(),
        ));
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

/// The slices that the tests of `target` can name, to run or to record their
/// tapes from, sorted.
pub fn used_by(world: &World, config: &ServicesConfig, target: &str) -> ToolResult<Vec<String>> {
    let overrides = world.overrides.iter().flatten();
    let named = overrides.filter(|o| reaches(&o.tests, target));
    let named = named.map(|o| (&o.slice, &o.tapes));
    let named: BTreeSet<&String> = named
        .chain([(&world.slice, &world.tapes)])
        .flat_map(|(slice, tapes)| {
            let taped = tapes.as_ref().and_then(|t| t.slice.as_ref());
            slice.iter().chain(taped)
        })
        .collect();
    named
        .into_iter()
        .map(|name| {
            if declares(&config.slices, name) {
                return Ok(format!("{SLICE}{name}"));
            }
            Err(internal(format!(
                "spul.toml: [world] names slice {name} for its tests, which [slices] does not \
                 declare"
            )))
        })
        .collect()
}

/// The npm package that a service is part of.
pub(crate) enum Package {
    /// The service can run what it builds.
    Built(String),
    /// The service runs its sources, with what the packages it depends on
    /// build.
    Source(String),
}

/// The packages that the services of `slices` are part of.
pub(crate) fn packages(
    root: &Path,
    config: &ServicesConfig,
    slices: &[String],
    known: &BTreeSet<String>,
) -> Vec<Package> {
    let root = normalize(root);
    let named = slices.iter().filter_map(|slice| {
        let name = slice.strip_prefix(SLICE)?;
        Some(&config.slices.as_ref()?.get(name)?.services)
    });
    let services = named
        .flatten()
        .filter_map(|name| config.services.as_ref()?.get(name));
    services
        .filter_map(|service| {
            let dir = normalize(&root.join(service.dir.as_deref().unwrap_or(".")));
            // It may be written by the build, and not be there yet.
            if let Some(package) = building_package(&root, &dir.join("built"), known) {
                return Some(Package::Built(package));
            }
            let mut above = dir.ancestors().take_while(|d| d.starts_with(&root));
            let at = above.find(|d| d.join("package.json").is_file())?;
            // One in another language can have a package of its own for its
            // styles and scripts. One further up is some other project's.
            if service.runtime != Runtime::Node && at != dir {
                return None;
            }
            let package = package_at(&root, at, &manifest_at(at)?, known)?;
            // As `next dev` and `npm run dev` do.
            let develops = service.start.iter().any(|arg| arg == "dev");
            Some(if develops {
                Package::Source(package)
            } else {
                Package::Built(package)
            })
        })
        .collect()
}

fn declares<T>(table: &Option<BTreeMap<String, T>>, name: &str) -> bool {
    table.as_ref().is_some_and(|t| t.contains_key(name))
}

impl Repo<'_> {
    /// The files of packages `ids` and of those they need, without the
    /// tapes of their tests.
    fn packages(&self, ids: impl IntoIterator<Item = String>, own: Option<&str>) -> Vec<PathBuf> {
        let mut seen = BTreeSet::new();
        let mut files = Vec::new();
        let mut todo: Vec<String> = ids.into_iter().collect();
        while let Some(id) = todo.pop() {
            let Some(package) = self.built.get(id.as_str()) else {
                continue;
            };
            if own != Some(id.as_str()) && seen.insert(id) {
                files.extend(package.inputs.iter().map(|f| normalize(f)));
                todo.extend(package.deps.iter().cloned());
            }
        }
        files.retain(|f| !self.is_tape(f));
        files
    }

    /// Whether `file` is under the tapes directory of an npm package, which
    /// are the packages that have tapes, or is a component's at the root.
    fn is_tape(&self, file: &Path) -> bool {
        let above = file.ancestors().skip(1);
        above
            .take_while(|dir| dir.starts_with(&self.root))
            .filter(|dir| self.tapes.iter().any(|t| file.starts_with(dir.join(t))))
            .any(|dir| {
                dir.join("package.json").is_file() || (dir == self.root && is_root_tape(file))
            })
    }

    /// The manifests of the package that `dir` is in.
    fn manifests(&self, dir: &Path) -> Vec<PathBuf> {
        self.up_from(dir, files::MANIFESTS)
    }

    /// Those of `names` that are in the first directory, from `dir` up to
    /// the root, that has any of them.
    fn up_from(&self, dir: &Path, names: &[&str]) -> Vec<PathBuf> {
        dir.ancestors()
            .take_while(|d| d.starts_with(&self.root))
            .map(|d| names.iter().map(|n| d.join(n)).filter(|f| f.is_file()))
            .map(|found| found.collect::<Vec<_>>())
            .find(|found| !found.is_empty())
            .unwrap_or_default()
    }

    /// The package that builds `path`, if it is build output.
    fn builds(&self, path: &Path) -> Option<String> {
        let known = self.built.keys().map(|id| id.to_string()).collect();
        building_package(&self.root, path, &known)
    }
}

/// What of a service's table can change an answer it gives: not where it
/// listens, nor how Spul asks whether it is ready.
fn answering(service: &Service) -> Service {
    Service {
        port: Some(1),
        ready: None,
        ..service.clone()
    }
}

/// The nodes of `now` whose own table is not the same in `then`, with the
/// table.
pub(crate) fn changed(now: &ServicesConfig, then: &ServicesConfig) -> Vec<(String, String)> {
    fn differ<T>(
        (prefix, table): (&str, &str),
        now: &Option<BTreeMap<String, T>>,
        then: &Option<BTreeMap<String, T>>,
        same: impl Fn(&T, &T) -> bool,
    ) -> Vec<(String, String)> {
        let then = |name: &String| then.as_ref().and_then(|t| t.get(name));
        now.iter()
            .flatten()
            .filter(|(name, decl)| !then(name).is_some_and(|t| same(decl, t)))
            .map(|(name, _)| {
                (
                    format!("{prefix}{name}"),
                    format!("spul.toml [{table}.{name}]"),
                )
            })
            .collect()
    }
    let mut out = differ(
        (SERVICE, "services"),
        &now.services,
        &then.services,
        |a, b| answering(a) == answering(b),
    );
    out.extend(differ(
        (DATABASE, "databases"),
        &now.databases,
        &then.databases,
        |a, b| a == b,
    ));
    out.extend(differ(
        (SLICE, "slices"),
        &now.slices,
        &then.slices,
        |a, b| {
            let services = |s: &Slice| s.services.iter().cloned().collect::<BTreeSet<_>>();
            services(a) == services(b)
        },
    ));
    out
}

/// Whether a service can have a file of this name at the root as the
/// manifest or the lockfile of the package it is in, wherever its code is.
pub(crate) fn is_package_file(name: &str) -> bool {
    files::MANIFESTS.contains(&name) || LOCKFILES.iter().any(|(_, locks)| locks.contains(&name))
}

fn service_node(
    repo: &Repo,
    name: &str,
    service: &Service,
    databases: &Option<BTreeMap<String, Database>>,
) -> ToolResult<Target> {
    let what = format!("the directory of service {name}");
    let named = service.dir.as_deref().unwrap_or(".");
    let dir = inside(&repo.root, named, &what)?;
    let manifests = repo.manifests(&dir);
    let mut inputs: BTreeSet<PathBuf> = BTreeSet::new();
    if let Some(package) = repo.builds(&dir.join("built")) {
        // Built from that package's files, and perhaps not built yet.
        inputs.extend(repo.packages([package], None));
    } else {
        if !dir.is_dir() {
            return Err(missing(&what, named));
        }
        let (reached, imported) = closure(&repo.root, files::walk_code(&dir)?);
        inputs.extend(reached);
        // The package it is part of. Its other files are its tests, more
        // often than not. (Every npm package has the root's manifest.)
        let own = repo.built.values().find(|p| {
            let has = |m: &&PathBuf| m.parent() != Some(&repo.root) && p.inputs.contains(*m);
            manifests.iter().any(|m| has(&m))
        });
        let mut needs: Vec<String> = imported.into_iter().map(|p| format!("npm:{p}")).collect();
        // What it says it needs counts too, unless it is only a part of an
        // npm package, where its imports say which of them it takes.
        let whole = manifests.iter().any(|m| m.parent() == Some(&dir));
        if let Some(own) = own.filter(|p| whole || !p.id.starts_with("npm:")) {
            needs.extend(own.deps.iter().cloned());
        }
        inputs.extend(repo.packages(needs, own.map(|p| p.id.as_str())));
    }
    for (manifest, locks) in LOCKFILES {
        if manifests.iter().any(|m| m.ends_with(manifest)) {
            inputs.extend(repo.up_from(&dir, locks));
        }
    }
    inputs.extend(manifests);
    inputs.retain(|file| !repo.is_tape(file));
    // What matters of it is below, and in the database's node.
    inputs.remove(&repo.root.join("spul.toml"));
    let deps = service.databases().iter().map(|d| format!("{DATABASE}{d}"));
    let deps = deps.collect();
    let how = serde_json::to_string(&answering(service)).map_err(|e| internal(e.to_string()))?;
    let mut stamps = vec![format!("service {how}")];
    // Only where one is named, so that other hashes, which tapes hold, stay.
    for db in service.databases() {
        let declared = databases.as_ref().and_then(|all| all.get(db));
        if let Some(variable) = declared.and_then(|d| d.variable.as_ref()) {
            stamps.push(format!("variable {db} {variable}"));
        }
        if let Some(url) = declared.and_then(|d| d.url.as_ref()) {
            stamps.push(format!("url {db} {url}"));
        }
    }
    Ok(node(format!("{SERVICE}{name}"), inputs, deps, stamps))
}

fn database_node(repo: &Repo, name: &str, database: &Database) -> ToolResult<Target> {
    let may_be_empty = matches!(
        database.engine,
        DatabaseEngine::Mongodb | DatabaseEngine::Sqlite
    );
    let empty = may_be_empty && database.migrations.is_none() && database.migrate.is_none();
    if database.engine == DatabaseEngine::Redis || empty {
        // It starts empty, so nothing else decides what is in it. The service
        // is told where those beside it are.
        let mut stamps = vec![format!("engine {:?}", database.engine)];
        stamps.extend(database.also.as_ref().map(|also| format!("also {also:?}")));
        let id = format!("{DATABASE}{name}");
        return Ok(node(id, BTreeSet::new(), BTreeSet::new(), stamps));
    }
    let mut inputs: BTreeSet<PathBuf> = BTreeSet::new();
    let mut stamps = vec![format!("engine {:?}", database.engine)];
    match database.built_by() {
        Some(BuiltBy::Files(migrations)) => {
            let what = format!("the migrations of database {name}");
            let dir = inside(&repo.root, migrations, &what)?;
            if !dir.is_dir() {
                return Err(missing(&what, migrations));
            }
            inputs.extend(files::walk_code(&dir)?);
        }
        Some(BuiltBy::Command(migrate)) => {
            for named in &migrate.inputs {
                let what = format!("an input of database {name}");
                let input = inside(&repo.root, named, &what)?;
                if input.is_dir() {
                    inputs.extend(files::walk_code(&input)?);
                } else if input.is_file() {
                    inputs.insert(input);
                } else {
                    return Err(missing(&what, named));
                }
            }
            let how = serde_json::to_string(migrate).map_err(|e| internal(e.to_string()))?;
            stamps.push(format!("migrate {how}"));
            // The command finds the database in it.
            if let Some(variable) = &database.variable {
                stamps.push(format!("variable {variable}"));
            }
            if let Some(url) = &database.url {
                stamps.push(format!("url {url}"));
            }
        }
        None => return Err(internal(format!("spul.toml: {}", unbuilt(name)))),
    }
    // Only where there are some, so that the hash of a database without any,
    // which tapes hold, stays as it was.
    if let Some(also) = &database.also {
        stamps.push(format!("also {also:?}"));
    }
    if let Some(seed) = &database.seed {
        let what = format!("the seed module of database {name}");
        let module = inside(&repo.root, setup_module(seed), &what)?;
        if !module.is_file() {
            return Err(missing(&what, setup_module(seed)));
        }
        let (reached, packages) = closure(&repo.root, [module]);
        inputs.extend(reached);
        let packages = packages.into_iter().map(|p| format!("npm:{p}"));
        inputs.extend(repo.packages(packages, None));
        stamps.push(format!("seed {seed}"));
    }
    Ok(node(
        format!("{DATABASE}{name}"),
        inputs,
        BTreeSet::new(),
        stamps,
    ))
}

fn node(
    id: String,
    inputs: BTreeSet<PathBuf>,
    deps: BTreeSet<String>,
    stamps: Vec<String>,
) -> Target {
    Target {
        id,
        kind: TargetKind::Library,
        inputs: inputs.into_iter().collect(),
        deps: deps.into_iter().collect(),
        stamps,
    }
}

/// `path` from the repository root, which it must not leave.
fn inside(root: &Path, path: &str, what: &str) -> ToolResult<PathBuf> {
    let full = normalize(&root.join(path));
    if full.starts_with(root) {
        return Ok(full);
    }
    Err(internal(format!(
        "spul.toml: {what}, {path}, is outside the repository"
    )))
}

fn missing(what: &str, path: &str) -> ToolError {
    internal(format!("spul.toml: {what}, {path}, does not exist"))
}

fn internal(msg: impl Into<String>) -> ToolError {
    ToolError::Internal(msg.into())
}
