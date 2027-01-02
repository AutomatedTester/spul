//! The TypeScript adapter: the packages of every JavaScript project in the
//! repository (`projects.rs` finds them), with edges from their declared
//! dependencies and from the imports in their sources. Builds run each
//! package's `build` script (its own `tsc`) with the package manager the
//! project uses: npm, pnpm or Yarn. Tests run its `test` script, where
//! `node:test`, Vitest and Jest report each test.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

use spul_protocol::{
    protocol::{ItemOutcome, RunItem},
    tool::{ToolError, ToolResult},
};

use crate::built::{Built, Files};
use crate::driver::{tool_error, Config};
use crate::output::Written;
use crate::pick::{covers_too_little, Pick};
use crate::projects::{self, Manager, Package};
use crate::world::{self, normalize, resolve, Modules};
use crate::{files, junit, one_by_one, runners, BuildAdapter, Commands, Target, TargetKind, Timed};

/// Files at a project's root that feed the hash of each of its packages:
/// what is installed, how, and what their compilers share.
pub const ROOT_INPUTS: &[&str] = &[
    "package.json",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "pnpm-workspace.yaml",
    ".pnpmfile.cjs",
    "yarn.lock",
    ".yarnrc.yml",
    ".npmrc",
    "tsconfig.base.json",
    "tsconfig.json",
];

/// The scripts that run a package's tests, the first it has: some starters,
/// such as Vue's, leave `test` for the person to choose.
const TEST: &[&str] = &["test", "test:unit"];

/// The packages a test that uses Spul imports from: the one people install, and
/// the client it is made of.
const CLIENTS: &[&str] = &["@spul/test", "@spul/client"];

/// The names starters give the script that checks types.
const TYPECHECK: &[&str] = &["typecheck", "type-check", "check-types"];

/// Source extensions scanned for imports.
pub const SOURCE_EXTENSIONS: &[&str] = &[
    "ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs", "vue", "svelte", "astro",
];

#[derive(Debug, Clone)]
pub struct Npm {
    root: PathBuf,
    commands: Commands,
    built: Built,
    /// Where the package managers are, when not on the `PATH`.
    managers: Option<PathBuf>,
}

impl Npm {
    pub fn new(root: impl Into<PathBuf>) -> Npm {
        let root = root.into();
        Npm {
            built: Built::new(root.join("target/spul/npm-built.json")),
            root,
            commands: Commands::default(),
            managers: None,
        }
    }

    /// Takes npm, pnpm and Yarn from `dir` instead of the `PATH`.
    pub fn with_managers_in(mut self, dir: impl Into<PathBuf>) -> Npm {
        self.managers = Some(dir.into());
        self
    }
}

impl BuildAdapter for Npm {
    fn name(&self) -> &str {
        "npm"
    }

    fn run_among(&mut self, commands: Commands) {
        self.commands = commands;
    }

    fn targets(&self) -> ToolResult<Vec<Target>> {
        let packages = self.packages()?;
        let mut node = Command::new("node");
        node.arg("--version").current_dir(&self.root);
        // Without node, it is these packages' scripts that cannot run: a
        // repository's other tests still can.
        let node = crate::timing::noted(&self.commands, "node --version", &mut node, None)
            .map_or_else(
                |_| "no node".to_string(),
                |node| format!("node {}", String::from_utf8_lossy(&node.stdout).trim()),
            );
        let tree = Tree::new(&self.root, &packages);
        let read = packages.iter().map(|p| tree.reads(p));
        let read = read.collect::<ToolResult<Vec<_>>>()?;
        let ids = packages.iter().map(|p| format!("{PREFIX}{}", p.name));
        let using = using_spul(&ids.zip(&read).collect());
        packages
            .iter()
            .zip(read)
            .map(|(p, read)| {
                let Reads {
                    files: mut inputs,
                    mut deps,
                    ..
                } = read;
                let id = format!("{PREFIX}{}", p.name);
                if using.contains(&id) && p.manifest.script(TEST).is_some() {
                    deps.insert(world::TABLE.into());
                }
                let shared = ROOT_INPUTS.iter().map(|f| p.project.join(f));
                inputs.extend(shared.filter(|f| f.is_file()));
                inputs.sort();
                inputs.dedup();
                Ok(Target {
                    id,
                    kind: if p.manifest.bin {
                        TargetKind::Binary
                    } else {
                        TargetKind::Library
                    },
                    inputs,
                    deps: deps.into_iter().collect(),
                    stamps: vec![node.clone()],
                })
            })
            .collect()
    }

    fn build(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        self.build_at(targets, |_| None)
    }

    /// Skips each package that is as its last build left it.
    fn build_hashed(&self, targets: &[String], hashes: &[&str]) -> ToolResult<Vec<RunItem>> {
        let hashes: BTreeMap<&str, &str> = targets
            .iter()
            .map(String::as_str)
            .zip(hashes.iter().copied())
            .collect();
        self.build_at(targets, |t| hashes.get(t).copied())
    }

    fn leaves_output(&self) -> bool {
        true
    }

    fn build_again(&self, targets: &[String]) {
        targets.iter().for_each(|t| self.built.forget(t));
    }

    fn test(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        self.test_at(targets, None, None, &self.plan()?)
    }

    fn places(&self) -> ToolResult<Vec<(String, PathBuf)>> {
        let packages = self.packages()?;
        let place = |p: &Package| (format!("{PREFIX}{}", p.name), normalize(&p.dir));
        let tested = packages
            .iter()
            .filter(|p| p.manifest.script(TEST).is_some());
        Ok(tested.map(place).collect())
    }

    fn test_picked(&self, targets: &[String], hash: &str, pick: &Pick) -> ToolResult<Vec<RunItem>> {
        self.test_at(targets, Some(hash), Some(pick), &self.plan()?)
    }

    /// Each node's tests, with `SPUL_DEP_HASH` set to its hash.
    fn test_hashed_nodes(
        &self,
        nodes: &[&[String]],
        hashes: &[&str],
    ) -> Vec<ToolResult<Vec<RunItem>>> {
        self.test_timed_nodes(nodes, hashes)
            .into_iter()
            .map(|(ran, _)| ran)
            .collect()
    }

    fn test_timed_nodes(&self, nodes: &[&[String]], hashes: &[&str]) -> Vec<Timed> {
        // What depends on what is worked out once for them all.
        let plan = self.plan();
        one_by_one(nodes, hashes, |targets, hash| {
            let plan = plan.as_ref().map_err(Clone::clone)?;
            self.test_at(targets, Some(hash), None, plan)
        })
    }

    /// Each package's `typecheck` script, where it has one.
    fn check_targets(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        let packages = self.packages()?;
        let mut items = Vec::new();
        for target in targets {
            let p = find(&packages, target)?;
            let Some(script) = p.manifest.script(TYPECHECK) else {
                continue;
            };
            let name = format!("check: npm typecheck {}", p.name);
            let out = self.script(script, p, None)?;
            items.push(if out.status.success() {
                item(&name, ItemOutcome::Pass, None)
            } else {
                // tsc writes its errors to stdout; npm echoes the script
                // after `>`.
                let stdout = String::from_utf8_lossy(&out.stdout);
                let why = stdout
                    .lines()
                    .map(str::trim)
                    .find(|l| !l.starts_with('>') && l.contains("error"))
                    .map_or_else(|| failure(&out), str::to_string);
                item(&name, ItemOutcome::Fail, Some(why))
            });
        }
        Ok(items)
    }
}

pub(crate) const PREFIX: &str = "npm:";

/// Whether the build of the package at `dir`, in the repository at `root`,
/// writes `path`, which need not be there yet.
pub(crate) fn writes(root: &Path, dir: &Path, path: &Path) -> bool {
    Written::of(root, dir).holds(path)
}

/// What a package reads.
struct Reads {
    files: Vec<PathBuf>,
    /// The targets it depends on.
    deps: BTreeSet<String>,
    /// Whether it has Spul's client, by its manifest or its imports.
    spul: bool,
    /// Whether code of it that is no test imports the client, and so may open
    /// the app for the tests of other packages.
    helps: bool,
}

/// Whether the file at `path` in the package at `dir` is a test, or there for
/// its tests, by its name or its directory's.
fn is_for_tests(dir: &Path, path: &Path) -> bool {
    let path = path.strip_prefix(dir).unwrap_or(path);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let marks = [".test.", ".spec.", ".component."];
    let dirs = ["test", "tests", "__tests__", "spec", "e2e"];
    let mut above = path.parent().into_iter().flat_map(Path::components);
    marks.iter().any(|mark| name.contains(mark))
        || above.any(|part| dirs.iter().any(|d| part.as_os_str() == *d))
}

/// Those of the targets whose tests can use Spul: they have its client, or
/// depend on a package of helpers that does.
fn using_spul(read: &BTreeMap<String, &Reads>) -> BTreeSet<String> {
    let ids = |of: fn(&Reads) -> bool| {
        let found = read.iter().filter(move |(_, r)| of(r));
        found.map(|(id, _)| id.clone()).collect::<BTreeSet<_>>()
    };
    let mut helped = ids(|r| r.helps);
    loop {
        let more = read.iter().filter(|(id, r)| {
            !helped.contains(*id) && r.deps.iter().any(|dep| helped.contains(dep))
        });
        let more: Vec<String> = more.map(|(id, _)| id.clone()).collect();
        if more.is_empty() {
            return &helped | &ids(|r| r.spul);
        }
        helped.extend(more);
    }
}

/// The packages of a repository, to say what each reads. What is found out
/// for one is used again for the next.
struct Tree<'p> {
    root: PathBuf,
    packages: &'p [Package],
    /// Each package's place among them, by its directory.
    at: BTreeMap<PathBuf, usize>,
    modules: Modules,
    /// By the package's directory.
    written: RefCell<BTreeMap<PathBuf, Rc<Written>>>,
}

impl<'p> Tree<'p> {
    fn new(root: &Path, packages: &'p [Package]) -> Tree<'p> {
        let dirs = packages.iter().map(|p| normalize(&p.dir));
        Tree {
            root: normalize(root),
            packages,
            at: dirs.zip(0..).collect(),
            modules: Modules::new(&normalize(root)),
            written: RefCell::default(),
        }
    }

    /// The package `path` is in, the innermost of them.
    fn holding(&self, path: &Path) -> Option<&'p Package> {
        let at = path.ancestors().find_map(|dir| self.at.get(dir))?;
        Some(&self.packages[*at])
    }

    /// What the tools of `p` write.
    fn written(&self, p: &Package) -> Rc<Written> {
        let mut known = self.written.borrow_mut();
        let known = known.entry(p.dir.clone());
        let read = || Rc::new(Written::of(&self.root, &p.dir));
        known.or_insert_with(read).clone()
    }

    /// The files of `p`, those elsewhere in the repository that it takes by
    /// their path, and the targets that it declares or its sources import.
    fn reads(&self, p: &Package) -> ToolResult<Reads> {
        // Those installed with it are linked to it by name. Any other package
        // of a name here comes from the registry.
        let beside = self.packages.iter().filter(|b| b.project == p.project);
        let names: BTreeMap<&str, String> = beside
            .filter_map(|b| Some((b.manifest.name.as_deref()?, format!("{PREFIX}{}", b.name))))
            .collect();

        // A Python project inside a package is the Python adapter's, and a
        // package inside it is that package's. Any other directory with a
        // manifest, such as one that says its modules are CommonJS, is part
        // of this one.
        let output = self.written(p);
        let skip = |path: &Path, dir: bool| {
            (dir && self.at.contains_key(&normalize(path))) || output.skips(path, dir)
        };
        let mut files = files::walk_but(&p.dir, &["pyproject.toml"], &skip)?;
        let mut deps: BTreeSet<String> = p
            .manifest
            .declared()
            .filter_map(|(name, _)| names.get(name).cloned())
            .collect();
        // It may go by another name here.
        let mut spul = p.manifest.declared().any(|(name, wanted)| {
            let real = wanted.strip_prefix("npm:").and_then(package_version);
            CLIENTS.contains(&real.unwrap_or(name))
        });
        let mut helps = false;
        // What its manifest takes from a directory, whatever it is called.
        for (_, wanted) in p.manifest.declared() {
            let kinds = ["file:", "link:", "portal:"];
            let Some(path) = kinds.iter().find_map(|kind| wanted.strip_prefix(kind)) else {
                continue;
            };
            let path = normalize(&p.dir.join(path));
            if !path.starts_with(&self.root) {
                continue;
            }
            if let Some(at) = self.at.get(&path) {
                deps.insert(format!("{PREFIX}{}", self.packages[*at].name));
            } else if path.is_dir() {
                files.extend(files::walk(&path, &[])?);
            } else if path.is_file() {
                files.push(path);
            }
        }
        let own: BTreeSet<PathBuf> = files.iter().map(|f| normalize(f)).collect();
        let mut outside = BTreeSet::new();
        for f in own.iter().filter(|f| is_source(f)) {
            let text = std::fs::read_to_string(f).unwrap_or_default();
            let dir = f.parent().unwrap_or(&self.root);
            for spec in imports(&text) {
                // By name it is the package as built, wherever an editor is
                // told to look for its sources.
                if let Some(name) = package_of(&spec) {
                    if CLIENTS.contains(&name) {
                        spul = true;
                        helps |= !is_for_tests(&normalize(&p.dir), f);
                    }
                    deps.extend(names.get(name).cloned());
                }
                let mut paths = self.modules.aliases.paths(dir, &spec);
                if spec.starts_with('.') {
                    let path = normalize(&dir.join(bare(&spec)));
                    // Most are of its own files, which are inputs already.
                    let near = |path| self.holding(path).is_some_and(|of| of.dir == p.dir);
                    if spec.starts_with("..") || !near(&path) {
                        paths.push(path);
                    }
                }
                paths.retain(|path| path.starts_with(&self.root));
                for path in &paths {
                    let of = self.holding(path);
                    let mine = of.is_some_and(|of| of.dir == p.dir);
                    if mine && output.holds(path) {
                        break;
                    }
                    if let Some(built) = of.filter(|of| !mine && self.written(of).holds(path)) {
                        deps.insert(format!("{PREFIX}{}", built.name));
                        break;
                    }
                    if let Some(file) = resolve(path) {
                        if !own.contains(&file) {
                            outside.insert(file);
                        }
                        break;
                    }
                }
            }
        }
        // Code it takes from elsewhere in the repository by its path.
        if !outside.is_empty() {
            let (read, imported) = self.modules.closure(outside);
            files.extend(read);
            if CLIENTS.iter().any(|client| imported.contains(*client)) {
                (spul, helps) = (true, true);
            }
            let imported = imported.iter();
            deps.extend(imported.filter_map(|name| names.get(name.as_str()).cloned()));
        }
        deps.remove(&format!("{PREFIX}{}", p.name));
        Ok(Reads {
            files,
            deps,
            spul,
            helps,
        })
    }
}

impl Npm {
    /// Whether there is any JavaScript project in the repository. A directory
    /// that cannot be read counts, so that its error is reported, not ignored.
    pub fn has_projects(&self) -> bool {
        projects::any(&self.root)
    }

    /// The directory of the package called `name`, or `None` when no package
    /// has that name.
    pub fn package_dir(&self, name: &str) -> ToolResult<Option<PathBuf>> {
        let named = |all: Vec<Package>| all.into_iter().find(|p| p.name == name).map(|p| p.dir);
        // Most are the root project's, and finding the others reads every
        // directory.
        match named(projects::at_the_root(&self.root)?) {
            Some(dir) => Ok(Some(dir)),
            None => Ok(named(self.packages()?)),
        }
    }

    /// The name of the package in `dir`, a path from the root, or `None` when
    /// Spul runs no package there.
    pub fn package_in(&self, dir: &str) -> ToolResult<Option<String>> {
        let dir = normalize(&self.root.join(dir));
        let found = self.packages()?;
        let mut found = found.into_iter().filter(|p| normalize(&p.dir) == dir);
        Ok(found.next().map(|p| p.name))
    }

    /// The names of all packages. Finding them reads every directory, so to
    /// look for more than one name, ask once.
    pub(crate) fn package_names(&self) -> ToolResult<BTreeSet<String>> {
        Ok(self.packages()?.into_iter().map(|p| p.name).collect())
    }

    fn packages(&self) -> ToolResult<Vec<Package>> {
        projects::packages(&self.root)
    }

    /// Runs the script `name` of `p` with its package manager; with `test`,
    /// its test runners report into those reports and see the dependency hash,
    /// if any.
    fn script(
        &self,
        name: &str,
        p: &Package,
        test: Option<(&Reports, Option<&str>)>,
    ) -> ToolResult<Output> {
        self.install(p)?;
        let mut cmd = self.manager(p);
        cmd.args(["run", name]);
        cmd.current_dir(&p.dir);
        if p.manager == Manager::Npm && p.dir != p.project {
            // npm takes a directory for every package in it, and a name for a
            // directory if there is one.
            let name = p.manifest.name.as_ref();
            match name.filter(|name| !p.project.join(name).exists()) {
                Some(name) => cmd
                    .arg(format!("--workspace={name}"))
                    .current_dir(&p.project),
                None => cmd.arg("--no-workspaces"),
            };
        }
        // Only the node being tested names a hash; one Spul inherited
        // from a script that ran it would be another node's.
        cmd.env_remove("SPUL_DEP_HASH");
        cmd.env_remove(PACKAGE);
        if let Some((reports, dep_hash)) = test {
            cmd.env(PACKAGE, &p.name);
            if let Some(hash) = dep_hash {
                cmd.env("SPUL_DEP_HASH", hash);
            }
            let mut options = std::env::var_os("NODE_OPTIONS").unwrap_or_default();
            if !options.is_empty() {
                options.push(" ");
            }
            options.push("\"--import=");
            options.push(reports.url("ask.mjs"));
            options.push("\" \"--test-reporter=");
            options.push(reports.reporter_url());
            options.push("\" --test-reporter-destination=stdout");
            options.push(&reports.options);
            cmd.env("NODE_OPTIONS", options);
        }
        self.run(p, &mut cmd)
    }

    /// Installs the project that what is in `dir` takes its packages from,
    /// as [`Npm::install`] does: the nearest at or above it, if any.
    pub(crate) fn install_at(&self, dir: &Path) -> ToolResult<()> {
        let dir = normalize(dir);
        let packages = self.packages()?;
        let at = |place: &Path| {
            // The root of a workspace need not be a package of it.
            let mut all = packages.iter();
            all.find(|p| normalize(&p.dir) == place || normalize(&p.project) == place)
        };
        dir.ancestors()
            .find_map(at)
            .map_or(Ok(()), |p| self.install(p))
    }

    /// Installs what the lockfile of the project of `p` says, when nothing is
    /// installed yet: a project fresh from its repository builds as it is.
    /// Later changes to the lockfile are the person's to install.
    fn install(&self, p: &Package) -> ToolResult<()> {
        // There while an install runs, so still there after one that Spul did
        // not live to see the end of.
        let place = p.project.strip_prefix(&self.root).unwrap_or(&p.project);
        let place = place.to_string_lossy().replace(['/', '\\'], "+");
        let place = if place.is_empty() { "root" } else { &place };
        let installs = self.root.join("target/spul/installs");
        let begun = installs.join(place);
        if !begun.exists() && p.install().is_none() {
            return Ok(());
        }
        let lock = installs.join(format!("{place}.lock"));
        let failed = |e| internal(format!("cannot write in {}: {e}", installs.display()));
        let _held = crate::lock::hold(&lock).map_err(failed)?;
        let packages = p.project.join("node_modules");
        // Unless someone has installed them since.
        if begun.exists() && !files::recorded(&packages) {
            remove(&packages)?;
        }
        let Some(args) = p.install() else {
            return remove(&begun);
        };
        std::fs::write(&begun, "").map_err(failed)?;
        let mut cmd = self.manager(p);
        cmd.args(args).current_dir(&p.project);
        let out = self.run(p, &mut cmd);
        let whole = out.as_ref().is_ok_and(|out| out.status.success());
        if !whole {
            // A cut-off install must not pass for a whole one.
            remove(&packages)?;
        }
        remove(&begun)?;
        let out = out?;
        if whole {
            return Ok(());
        }
        Err(internal(format!(
            "cannot install the packages of {}: {} {} {}",
            p.project.display(),
            p.manager.name(),
            args.join(" "),
            failure(&out)
        )))
    }

    /// The package manager of `p`, with nothing asked of it yet.
    fn manager(&self, p: &Package) -> Command {
        let mut cmd = Command::new(match &self.managers {
            Some(dir) => dir.join(p.manager.program()),
            None => p.manager.program().into(),
        });
        cmd.stdin(Stdio::null());
        cmd
    }

    fn run(&self, p: &Package, cmd: &mut Command) -> ToolResult<Output> {
        let tool = p.manager.name();
        // Windows starts a script by its path with a shell, whose failure to
        // find it would pass for the script's own.
        let program = Path::new(cmd.get_program());
        let ran = if program.is_absolute() && !program.is_file() {
            Err(std::io::ErrorKind::NotFound.into())
        } else {
            crate::timing::output(&self.commands, tool, cmd, None)
        };
        ran.map_err(|e| {
            let hint = match (p.manager, e.kind()) {
                (Manager::Npm, _) => "",
                (_, std::io::ErrorKind::NotFound) => {
                    ": install it, or turn on the one Node.js brings with `corepack enable`"
                }
                _ => "",
            };
            internal(format!("cannot run {tool} for {}: {e}{hint}", p.name))
        })
    }
}

/// Removes a file, or a directory and all in it, that need not be there.
fn remove(path: &Path) -> ToolResult<()> {
    let removed = if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    match removed {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(internal(format!("cannot remove {}: {e}", path.display())))
        }
        _ => Ok(()),
    }
}

/// Every package, and all that each one's target depends on.
type Plan = (Vec<Package>, BTreeMap<String, BTreeSet<String>>);

/// How a package's build went.
enum Build {
    Done,
    /// It is as its last build, from the same inputs, left it.
    Unchanged,
    Failed(String),
}

impl Npm {
    fn build_at<'h>(
        &self,
        targets: &[String],
        hash: impl Fn(&str) -> Option<&'h str>,
    ) -> ToolResult<Vec<RunItem>> {
        let packages = self.packages()?;
        let below = self.below(&packages)?;
        targets
            .iter()
            .map(|t| {
                let p = find(&packages, t)?;
                if let Some(why) = &p.unreadable {
                    return Ok(item(t, ItemOutcome::ToolError, Some(why.clone())));
                }
                let hash = hash(t);
                let skipped = |why| item(t, ItemOutcome::Skipped, Some(why));
                if !p.manifest.scripts.contains_key("build") {
                    return Ok(skipped("no build script".into()));
                }
                let built = match self.build_package(t, p, hash, &packages, &below) {
                    Ok(built) => built,
                    // It says nothing of the others.
                    Err(e) => return Ok(tool_error(t, &e)),
                };
                Ok(match built {
                    Build::Done => item(t, ItemOutcome::Pass, None),
                    Build::Unchanged => skipped(format!(
                        "unchanged at {}; built before",
                        hash.unwrap_or_default()
                    )),
                    Build::Failed(why) => item(t, ItemOutcome::Fail, Some(why)),
                })
            })
            .collect()
    }

    fn plan(&self) -> ToolResult<Plan> {
        let packages = self.packages()?;
        let below = self.below(&packages)?;
        Ok((packages, below))
    }

    /// Each package's target, with every target it depends on, directly or
    /// not, by its manifest, its imports or `spul.toml`.
    fn below(&self, packages: &[Package]) -> ToolResult<BTreeMap<String, BTreeSet<String>>> {
        let config = Config::read(&self.root)?;
        let tree = Tree::new(&self.root, packages);
        let mut direct = BTreeMap::new();
        for p in packages {
            let id = format!("{PREFIX}{}", p.name);
            let mut deps = tree.reads(p)?.deps;
            deps.extend(config.deps_of(&id).iter().cloned());
            direct.insert(id, deps);
        }
        let all = |id: &String| {
            let mut found = BTreeSet::new();
            let mut todo: Vec<&String> = direct[id].iter().collect();
            while let Some(dep) = todo.pop() {
                if found.insert(dep.clone()) {
                    todo.extend(direct.get(dep).into_iter().flatten());
                }
            }
            found
        };
        Ok(direct.keys().map(|id| (id.clone(), all(id))).collect())
    }

    /// Runs package `p`'s build script, unless it built these inputs, whose
    /// hash is `hash`, and nothing in the package or in those it depends on
    /// has changed since. It always runs with no hash, and when it depends
    /// on a target of another adapter, whose output Spul does not know.
    fn build_package(
        &self,
        target: &str,
        p: &Package,
        hash: Option<&str>,
        packages: &[Package],
        below: &BTreeMap<String, BTreeSet<String>>,
    ) -> ToolResult<Build> {
        let below = &below[target];
        let hash = hash.filter(|_| below.iter().all(|t| t.starts_with(PREFIX)));
        let mut read = vec![p.dir.as_path()];
        for dep in below
            .iter()
            .filter(|t| *t != target && t.starts_with(PREFIX))
        {
            read.push(&find(packages, dep)?.dir);
        }
        // Nor is what Spul keeps, when the package is the repository's root.
        let kept = self.root.join("target/spul");
        let dirs = packages.iter().map(|p| p.dir.as_path());
        let dirs = dirs.chain([kept.as_path()]).collect();
        let files = || Files::of(&read, &dirs);
        let before = files()?;
        if hash.is_some_and(|h| self.built.has(target, h, &before)) {
            return Ok(Build::Unchanged);
        }
        // Until it has built, nothing is: it may be cut off.
        self.built.forget(target);
        let out = self.script("build", p, None)?;
        if !out.status.success() {
            return Ok(Build::Failed(failure(&out)));
        }
        if let Some(hash) = hash {
            self.built.add(target, hash, &before, files()?);
        }
        Ok(Build::Done)
    }

    /// Runs the named targets' test scripts, or only the tests of them that
    /// `pick` is for; with `dep_hash`, each script sees it as `SPUL_DEP_HASH`.
    fn test_at(
        &self,
        targets: &[String],
        dep_hash: Option<&str>,
        pick: Option<&Pick>,
        (packages, below): &Plan,
    ) -> ToolResult<Vec<RunItem>> {
        let mut items = Vec::new();
        for t in targets {
            let p = find(packages, t)?;
            if let Some(why) = &p.unreadable {
                items.push(item(t, ItemOutcome::ToolError, Some(why.clone())));
                continue;
            }
            let Some(script) = p.manifest.script(TEST) else {
                continue;
            };
            // Tests import the package's build output, so build it first.
            if p.manifest.scripts.contains_key("build") {
                if let Build::Failed(why) = self.build_package(t, p, dep_hash, packages, below)? {
                    let why = format!("build failed: {why}");
                    items.push(item(t, ItemOutcome::Fail, Some(why)));
                    continue;
                }
            }
            let asked = pick.map(|k| (k, k.pattern(&p.name)));
            let mut asked = asked.as_ref().map(|(k, names)| (*k, names.as_deref()));
            let (mut reports, mut out, mut found) = self.run_tests(script, p, dep_hash, asked)?;
            if let Some(pick) = pick {
                // A test that another made has not run, as that one's name
                // is not asked for.
                let wider = pick.outermost(&p.name);
                if let Some(wider) = wider.filter(|_| !pick.is_found(&found, &p.dir)) {
                    asked = Some((pick, Some(&wider)));
                    (reports, out, found) = self.run_tests(script, p, dep_hash, asked)?;
                }
                let failed = !out.status.success();
                if found.is_empty() && !reports.any() && !failed {
                    return Err(ToolError::NotImplemented(
                        "running some of the tests of a package whose `test` script starts \
                         none of Node.js's test runner, Vitest and Jest",
                    ));
                }
                // One that is not picked can have run too, and failed.
                let told = found
                    .iter()
                    .any(|i| matches!(i.outcome, ItemOutcome::Fail | ItemOutcome::ToolError));
                found.retain(|i| pick.keeps(i, &p.dir));
                if failed && !told && !covers_too_little(&out) {
                    found.push(item(t, ItemOutcome::Fail, Some(failure(&out))));
                }
            } else if found.is_empty() {
                // No report: the script's exit status is the result.
                found.push(if out.status.success() {
                    item(t, ItemOutcome::Pass, None)
                } else {
                    item(t, ItemOutcome::Fail, Some(failure(&out)))
                });
            } else if !out.status.success() && found.iter().all(|i| i.outcome != ItemOutcome::Fail)
            {
                found.push(item(t, ItemOutcome::Fail, Some(failure(&out))));
            }
            found.sort_by(|a, b| a.name.cmp(&b.name));
            items.extend(found);
        }
        Ok(items)
    }

    /// Runs `p`'s test script, and reads what its runners reported.
    fn run_tests(
        &self,
        script: &str,
        p: &Package,
        dep_hash: Option<&str>,
        pick: Option<(&Pick, Option<&str>)>,
    ) -> ToolResult<(Reports, Output, Vec<RunItem>)> {
        let reports = Reports::picking(pick)?;
        let out = self.script(script, p, Some((&reports, dep_hash)))?;
        let mut found = Vec::new();
        for xml in reports.read() {
            found.extend(junit::parse_named(&xml, |case| {
                let mut parts = case.suites.to_vec();
                parts.push(case.name);
                format!("{}::{}", p.name, parts.join(" > "))
            })?);
        }
        for json in reports.read_all("json") {
            found.extend(runners::parse(&json, &p.name, &p.dir)?);
        }
        Ok((reports, out, found))
    }
}

fn find<'a>(packages: &'a [Package], target: &str) -> ToolResult<&'a Package> {
    let name = target
        .strip_prefix(PREFIX)
        .ok_or_else(|| internal(format!("{target} is not an npm target")))?;
    packages
        .iter()
        .find(|p| p.name == name)
        .ok_or_else(|| internal(format!("no JavaScript package named {name}")))
}

/// Where a test script's JUnit reports go. A script can start node's test
/// runner more than once (`node --test a && node --test b`), and every run
/// sees the same NODE_OPTIONS, so a shared destination file would keep only
/// the last run. Instead each run's reporter writes its own file into this
/// directory, and all of them are read.
pub(crate) struct Reports {
    dir: PathBuf,
    /// What has node's own runner run only the tests picked, as it goes at
    /// the end of `NODE_OPTIONS`.
    options: String,
}

/// `report`, with each quotation mark escaped once. Before version 26 Node.js
/// escapes them twice in an attribute, so `"` reads as `&quot;`. Such a report
/// has none that is escaped once, but in its comments, which hold what tests
/// log as it is.
fn quotes_once(report: String) -> String {
    let mut parts = report.split("<!--");
    let first = parts.next().unwrap_or_default();
    let after = parts.map(|p| p.split_once("-->").map_or("", |(_, rest)| rest));
    if std::iter::once(first)
        .chain(after)
        .any(|p| p.contains("&quot;"))
    {
        return report;
    }
    report.replace("&amp;quot;", "&quot;")
}

/// A node:test reporter that writes the JUnit report of its run to a file of
/// its own in `DIR`, and nothing to its destination. Of a test that a hook
/// failed, node's message says only which hook, so the hook's reason is added.
///
/// Of a file that failed as a whole, as one that does not load, node's message
/// is only "test failed". Why is in what its process wrote to stderr as it
/// ended, or, for an error thrown while the file has tests, in a diagnostic.
/// Either can come after the failure, so the report is made at the end.
const REPORTER: &str = r#"import { junit } from "node:test/reporters";
import { randomUUID } from "node:crypto";
import { createWriteStream } from "node:fs";
import { isAbsolute, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { inspect, stripVTControlCharacters } from "node:util";
const DIR = __DIR__;
const oneLine = (said) => said.trim().replace(/\s*\n\s*/g, " ");
// Anything can be thrown, also what is no text and can't be made into it.
const text = (thrown) => oneLine([thrown, thrown?.message].find((t) => typeof t === "string" && t) ?? inspect(thrown));

// `place`, a file's path or URL and a line, from the package's directory, or
// nothing when it is not the project's own code.
const where = (place) => {
  const [, file, line] = /^(.*):(\d+)$/.exec(place) ?? [];
  try {
    const path = file.startsWith("file:") ? fileURLToPath(file) : file;
    if (!isAbsolute(path) || /[\\/]node_modules[\\/]/.test(path)) return undefined;
    return `${relative(process.cwd(), path).replaceAll("\\", "/")}:${line}`;
  } catch {
    return undefined;
  }
};

const PLACE = /^(file:|node:|evalmachine\.|<|\/(?!\/)|[a-z]:[\\/]).*:\d+$/i;
const POINTS = /^\s*\^+\s*$/;
const FRAME = /^ {4}at .*(:\d+:\d+\)?|\((<anonymous>|native|index \d+)\))( \{)?$/;
const FRAME_PLACE = /(?: at |\()(?:async )?((?:file:|\/|[a-z]:[\\/]).*:\d+):\d+/i;

// The error that ended a process, the last thing it wrote. Node writes the
// place, its code with a line that points into it, the error with its stack,
// and its own version. Of TypeScript it can't load, more code follows the line
// that points.
const fatal = (stderr) => {
  const lines = stripVTControlCharacters(stderr).trimEnd().split(/\r?\n/);
  if (!/^Node\.js v\d/.test(lines.pop())) return undefined;
  const points = (at) => {
    const next = lines.findIndex((l, i) => i > at && (POINTS.test(l) || FRAME.test(l)));
    return next > 0 && POINTS.test(lines[next]) ? next : undefined;
  };
  // Backwards, and no further than it takes: a file can write a lot.
  let at = lines.length - 1;
  while (at >= 0 && !(PLACE.test(lines[at]) && points(at))) at--;
  if (at < 0) return undefined;
  const rest = lines.slice(points(at) + 1);
  const stack = rest.findIndex((l) => FRAME.test(l));
  const above = (stack < 0 ? rest : rest.slice(0, stack)).filter((l) => !l.startsWith("(Use `node --trace-uncaught"));
  const said = above.slice(Math.max(0, above.findIndex((l) => /^[\w$.]*(Error|Exception)\b/.test(l))));
  const message = oneLine(said.join("\n"));
  if (!message) return undefined;
  const frames = stack < 0 ? [] : rest.slice(stack).map((l) => FRAME_PLACE.exec(l)?.[1] ?? "");
  const place = [lines[at], ...frames].map(where).find(Boolean);
  return place ? `${message} (${place})` : message;
};

// Why the process of a test file failed.
const ended = ({ exitCode, signal }, stderr, diagnostics) => {
  for (const said of diagnostics) {
    const thrown = /created the error "(.*)" (?:which|and would have) (?:.* )?triggered an /s.exec(said)?.[1];
    if (thrown) return oneLine(thrown);
  }
  // With another exit code, what is on stderr is of a program it started.
  const error = [1, 7].includes(exitCode) && fatal(stderr);
  if (error) return error;
  if (signal) return `ended by ${signal}`;
  const hangs = exitCode === 13 && /^Warning: Detected unsettled top-level await.*/m.exec(stderr)?.[0];
  return `exited with code ${exitCode}${hangs ? `: ${hangs.trim()}` : ""}`;
};

async function* withReasons(source) {
  const events = [];
  const stderr = new Map();
  const diagnostics = new Map();
  for await (const event of source) {
    events.push(event);
    const { file, message } = event.data ?? {};
    if (!file) continue;
    const path = resolve(file);
    if (event.type === "test:stderr") stderr.set(path, (stderr.get(path) ?? "") + message);
    if (event.type === "test:diagnostic") diagnostics.set(path, [...(diagnostics.get(path) ?? []), message]);
  }
  for (const event of events) {
    const error = event.type === "test:fail" ? event.data.details?.error : undefined;
    if (error?.failureType === "hookFailed" && error.cause) {
      // Tests that one hook failed can share its error.
      const why = `: ${text(error.cause)}`;
      if (!error.message.endsWith(why)) error.message += why;
    }
    // Only the error of a file's process has an exit code.
    if (error?.message === "test failed" && error.exitCode !== undefined) {
      const path = resolve(event.data.name);
      error.message = ended(error, stderr.get(path) ?? "", diagnostics.get(path) ?? []);
    }
    yield event;
  }
}
export default async function* spulJunit(source) {
  const out = createWriteStream(join(DIR, `${process.pid}-${randomUUID()}.xml`));
  for await (const chunk of junit(withReasons(source))) out.write(chunk);
  await new Promise((done, fail) => out.end((e) => (e ? fail(e) : done())));
}
"#;

/// Has node's own runner run only the tests picked.
const PICK: &str = include_str!("pick.cjs");

/// What a test script is told that its tests' results are named after, so
/// that the client's `test` can name its runs as `<it>::<test>` too.
pub(crate) const PACKAGE: &str = "SPUL_PACKAGE";

impl Reports {
    pub(crate) fn new() -> ToolResult<Self> {
        Reports::picking(None)
    }

    /// For a run of the tests `pick` is for, with the pattern of the names to
    /// ask for.
    fn picking(pick: Option<(&Pick, Option<&str>)>) -> ToolResult<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("spul-junit-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let files = pick.map(|(pick, _)| pick.files.as_slice());
        let files: Vec<_> = files
            .unwrap_or_default()
            .iter()
            .map(|f| f.to_string_lossy())
            .collect();
        let pattern = pick.and_then(|(_, pattern)| pattern);
        let asked =
            pick.map(|_| serde_json::json!({ "files": files, "pattern": pattern.unwrap_or("") }));
        let asked = serde_json::to_value(asked).unwrap_or_default();
        let mut options = String::new();
        if pick.is_some() {
            let quoted = |text: &str| text.replace('\\', "\\\\").replace('"', "\\\"");
            let path = dir.join("pick.cjs");
            options += &format!(" \"--require={}\"", quoted(&path.to_string_lossy()));
            if let Some(pattern) = pattern {
                options += &format!(" \"--test-name-pattern=/{}/\"", quoted(pattern));
            }
        }
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(&dir)?;
            let quoted =
                serde_json::to_string(&dir.to_string_lossy()).map_err(std::io::Error::other)?;
            std::fs::write(
                dir.join("reporter.mjs"),
                REPORTER.replace("__DIR__", &quoted),
            )?;
            std::fs::write(
                dir.join("ask.mjs"),
                runners::ASK
                    .replace("__DIR__", &quoted)
                    .replace("__PICK__", &asked.to_string()),
            )?;
            let node = serde_json::json!({ "files": files, "options": options });
            std::fs::write(
                dir.join("pick.cjs"),
                PICK.replace("__DIR__", &quoted)
                    .replace("__PICK__", &node.to_string()),
            )
        };
        write().map_err(|e| {
            internal(format!(
                "cannot set up JUnit reports in {}: {e}",
                dir.display()
            ))
        })?;
        Ok(Reports { dir, options })
    }

    /// The reporter module, as a percent-encoded file URL node accepts on
    /// any platform.
    pub(crate) fn reporter_url(&self) -> String {
        self.url("reporter.mjs")
    }

    fn url(&self, file: &str) -> String {
        let path = self.dir.join(file);
        let path = path.to_string_lossy().replace('\\', "/");
        let mut url = String::from(if path.starts_with('/') {
            "file://"
        } else {
            "file:///"
        });
        for b in path.bytes() {
            if b.is_ascii_alphanumeric() || b"/-_.~:".contains(&b) {
                url.push(char::from(b));
            } else {
                url.push_str(&format!("%{b:02X}"));
            }
        }
        url
    }

    /// Every non-empty JUnit report the script's runs wrote, oldest first.
    pub(crate) fn read(&self) -> Vec<String> {
        self.read_all("xml").into_iter().map(quotes_once).collect()
    }

    /// Whether a runner that reports here ran, also if it had no tests.
    fn any(&self) -> bool {
        ["xml", "json", "none"]
            .iter()
            .any(|kind| !self.read_all(kind).is_empty())
    }

    /// Those of the files ending in `kind`.
    fn read_all(&self, kind: &str) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut files: Vec<_> = entries
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == kind))
            .map(|e| {
                let modified = e.metadata().and_then(|m| m.modified()).ok();
                (modified, e.path())
            })
            .collect();
        files.sort();
        files
            .into_iter()
            .filter_map(|(_, path)| std::fs::read_to_string(path).ok())
            .filter(|text| !text.trim().is_empty())
            .collect()
    }
}

impl Drop for Reports {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn is_source(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| SOURCE_EXTENSIONS.contains(&e))
}

fn item(name: &str, outcome: ItemOutcome, reason: Option<String>) -> RunItem {
    RunItem {
        name: name.to_string(),
        outcome,
        reason,
        error_code: None,
    }
}

/// What a package manager writes around what a script says.
const ECHOED: &[&str] = &[
    ">",
    "$ ",
    "npm warn",
    "npm notice",
    "npm error code",
    "npm error Lifecycle",
    "ELIFECYCLE",
    "error Command failed with exit code",
    "info Visit",
];

/// How a failed script ended, and the first line that says what was wrong:
/// one that speaks of an error, on either output, or else the first on
/// stderr. A line that ends in a colon brings the two after it.
fn failure(out: &Output) -> String {
    let code = out
        .status
        .code()
        .map_or("a signal".to_string(), |c| format!("code {c}"));
    let said = |bytes: &[u8]| -> Vec<String> {
        let text = runners::uncoloured(&String::from_utf8_lossy(bytes));
        let lines = text.lines().map(str::trim);
        let lines = lines.filter(|l| !l.is_empty() && *l != "npm error");
        lines
            .filter(|l| !ECHOED.iter().any(|e| l.starts_with(e)))
            .map(str::to_string)
            .collect()
    };
    let (stderr, stdout) = (said(&out.stderr), said(&out.stdout));
    let wrong = |lines: &[String]| {
        let at = lines.iter().position(|l| {
            let mut words = l.split(|c: char| !c.is_ascii_alphanumeric());
            words.any(|w| w == "ERR" || w.to_ascii_lowercase().ends_with("error"))
        })?;
        let more = if lines[at].ends_with(':') { 3 } else { 1 };
        let lines = lines[at..].iter().take(more);
        let lines: Vec<&str> = lines
            .map(String::as_str)
            .take_while(|l| !l.starts_with("at "))
            .collect();
        Some(lines.join(" "))
    };
    let line = wrong(&stderr)
        .or_else(|| wrong(&stdout))
        .or_else(|| stderr.first().cloned());
    match line {
        Some(l) => format!("exited with {code}: {l}"),
        None => format!("exited with {code}"),
    }
}

fn internal(msg: impl Into<String>) -> ToolError {
    ToolError::Internal(msg.into())
}

/// The module specifiers a source file imports, re-exports or requires, in
/// order of appearance.
pub fn imports(source: &str) -> Vec<String> {
    let bytes = source.as_bytes();
    let ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$';
    let mut found = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let keyword = ["import", "from", "require"]
            .into_iter()
            .find(|k| bytes[i..].starts_with(k.as_bytes()));
        let Some(keyword) = keyword else {
            i += 1;
            continue;
        };
        let start = i;
        i += keyword.len();
        let bounded_before = start == 0 || !(ident(bytes[start - 1]) || bytes[start - 1] == b'.');
        let bounded_after = i >= bytes.len() || !ident(bytes[i]);
        if !(bounded_before && bounded_after) {
            continue;
        }
        let mut j = i;
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if keyword != "from" && j < bytes.len() && bytes[j] == b'(' {
            j += 1;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
        }
        if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
            let quote = bytes[j];
            if let Some(len) = bytes[j + 1..]
                .iter()
                .position(|&b| b == quote || b == b'\n')
            {
                if bytes[j + 1 + len] == quote {
                    found.push(source[j + 1..j + 1 + len].to_string());
                    i = j + 2 + len;
                }
            }
        }
    }
    found
}

/// A specifier without what a bundler is told after it, such as Vite's `?raw`.
pub(crate) fn bare(specifier: &str) -> &str {
    specifier.split('?').next().unwrap_or(specifier)
}

/// The package in `name@version`, as a manifest asks for one by another name.
fn package_version(wanted: &str) -> Option<&str> {
    let end = wanted.get(1..)?.find('@').map_or(wanted.len(), |at| at + 1);
    Some(&wanted[..end])
}

/// The package a bare specifier names: `@scope/name` or `name`, without any
/// subpath. `None` for relative and absolute specifiers.
pub fn package_of(specifier: &str) -> Option<&str> {
    if specifier.starts_with('.') || specifier.starts_with('/') || specifier.contains(':') {
        return None;
    }
    let mut parts = specifier.splitn(3, '/');
    let first = parts.next()?;
    if first.is_empty() {
        return None;
    }
    if first.starts_with('@') {
        let second = parts.next().filter(|s| !s.is_empty())?;
        Some(&specifier[..first.len() + 1 + second.len()])
    } else {
        Some(first)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::Driver;
    use spul_protocol::protocol::{BuildRunParams, Selection, TestRunParams};
    use std::fs;

    fn write(root: &Path, p: &str, c: &str) {
        let p = root.join(p);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, c).unwrap();
    }

    #[test]
    fn a_package_name_finds_its_directory() {
        let t = workspace();
        let npm = Npm::new(t.path());
        assert_eq!(
            npm.package_dir("@x/a").unwrap(),
            Some(t.path().join("packages/a"))
        );
        assert_eq!(
            npm.package_dir("cli").unwrap(),
            Some(t.path().join("tools/cli"))
        );
        assert_eq!(npm.package_dir("@x/none").unwrap(), None);
    }

    /// `@x/a` with tests; `@x/b` imports `@x/a` without declaring it;
    /// `cli` declares `@x/b` and has no scripts.
    fn workspace() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        write(
            r,
            "package.json",
            r#"{"name":"root","private":true,"workspaces":["packages/*","tools/cli"]}"#,
        );
        write(r, "tsconfig.base.json", "{}");
        write(
            r,
            "packages/a/package.json",
            r#"{"name":"@x/a","type":"module","scripts":{"build":"node -e \"\"","test":"node --test"}}"#,
        );
        write(r, "packages/a/src/index.ts", "export const a = 1;\n");
        write(
            r,
            "packages/a/test/a.test.mjs",
            "import test from 'node:test';\nimport assert from 'node:assert';\n\
             test('adds', () => assert.equal(1 + 1, 2));\n\
             test('breaks', () => assert.equal(1, 2));\n",
        );
        write(r, "packages/a/node_modules/dep/index.js", "junk");
        write(r, "packages/a/dist/index.js", "built");
        write(
            r,
            "packages/b/package.json",
            r#"{"name":"@x/b","scripts":{"build":"node -e \"process.exit(3)\""}}"#,
        );
        write(
            r,
            "packages/b/src/index.ts",
            "import { a } from \"@x/a/deep\";\nimport fs from 'node:fs';\nexport const b = a;\n",
        );
        write(
            r,
            "tools/cli/package.json",
            r#"{"name":"cli","bin":{"cli":"cli.js"},"dependencies":{"@x/b":"*","left-pad":"1"}}"#,
        );
        write(r, "tools/cli/cli.js", "");
        t
    }

    fn sorted_targets(root: &Path) -> Vec<Target> {
        let mut t = Npm::new(root).targets().unwrap();
        t.sort_by(|a, b| a.id.cmp(&b.id));
        t
    }

    fn rel(root: &Path, p: &Path) -> String {
        p.strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/")
    }

    #[test]
    fn reads_packages_edges_and_inputs_from_the_workspace() {
        let t = workspace();
        let targets = sorted_targets(t.path());
        let ids: Vec<_> = targets.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["npm:@x/a", "npm:@x/b", "npm:cli"]);

        let (a, b, cli) = (&targets[0], &targets[1], &targets[2]);
        assert!(a.deps.is_empty());
        assert_eq!(b.deps, ["npm:@x/a"], "import edge");
        assert_eq!(cli.deps, ["npm:@x/b"], "declared edge");
        assert_eq!(a.kind, TargetKind::Library);
        assert_eq!(cli.kind, TargetKind::Binary);

        let inputs: Vec<_> = a.inputs.iter().map(|p| rel(t.path(), p)).collect();
        assert_eq!(
            inputs,
            [
                "package.json",
                "packages/a/package.json",
                "packages/a/src/index.ts",
                "packages/a/test/a.test.mjs",
                "tsconfig.base.json",
            ]
        );
    }

    #[test]
    fn a_python_project_inside_a_package_is_not_its_input() {
        // The Python adapter owns it, and its environment and caches
        // change on every build.
        let t = workspace();
        let r = t.path();
        write(
            r,
            "packages/a/pricing/pyproject.toml",
            "[project]\nname = \"pricing\"\n",
        );
        write(r, "packages/a/pricing/app.py", "");
        write(r, "packages/a/pricing/.venv/pyvenv.cfg", "");
        write(r, "packages/a/scripts/__pycache__/x.pyc", "");
        write(r, "packages/a/scripts/.pytest_cache/v", "");
        let a = sorted_targets(r).remove(0);
        let inputs: Vec<_> = a.inputs.iter().map(|p| rel(r, p)).collect();
        assert!(
            !inputs
                .iter()
                .any(|i| i.contains("pricing") || i.contains("cache")),
            "{inputs:?}"
        );
    }

    #[test]
    fn import_cycles_are_kept_for_the_graph_to_collapse() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        write(r, "package.json", r#"{"workspaces":["p/*"]}"#);
        write(r, "p/a/package.json", r#"{"name":"a"}"#);
        write(r, "p/a/index.js", "require('b')");
        write(r, "p/b/package.json", r#"{"name":"b"}"#);
        write(r, "p/b/index.js", "export * from 'a';");
        let targets = sorted_targets(r);
        assert_eq!(targets[0].deps, ["npm:b"]);
        assert_eq!(targets[1].deps, ["npm:a"]);
        let g = crate::graph::Graph::new(r, &targets).unwrap();
        assert_eq!(g.node_of("npm:a").unwrap().id, "npm:a+npm:b");
    }

    #[test]
    fn finds_every_kind_of_import() {
        let src = r#"
            import a from "a";
            import { b } from 'b/sub';
            import 'side-effect';
            export * from "@s/c";
            export { d } from '@s/d/deep/x.js';
            const e = await import('e');
            const f = require ( "f" );
            import type { G } from "g";
            const notAnImport = "from";
            myimport("nope");
            import x from './local';
        "#;
        assert_eq!(
            imports(src),
            [
                "a",
                "b/sub",
                "side-effect",
                "@s/c",
                "@s/d/deep/x.js",
                "e",
                "f",
                "g",
                "./local",
            ]
        );
    }

    #[test]
    fn names_the_package_of_a_specifier() {
        assert_eq!(package_of("a"), Some("a"));
        assert_eq!(package_of("a/b/c"), Some("a"));
        assert_eq!(package_of("@s/n"), Some("@s/n"));
        assert_eq!(package_of("@s/n/deep"), Some("@s/n"));
        assert_eq!(package_of("./x"), None);
        assert_eq!(package_of("../x"), None);
        assert_eq!(package_of("/abs"), None);
        assert_eq!(package_of("@broken"), None);
    }

    #[test]
    fn reads_the_spul_repo_itself() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let root = root.canonicalize().unwrap();
        let ids: Vec<_> = sorted_targets(&root).into_iter().map(|t| t.id).collect();
        for id in [
            "npm:@spul/client",
            "npm:@spul/liveview",
            "npm:@spul/probe-web",
        ] {
            assert!(ids.contains(&id.to_string()), "{id} in {ids:?}");
        }
    }

    #[test]
    fn tests_report_each_node_test_case() {
        let t = workspace();
        let items = Npm::new(t.path()).test(&["npm:@x/a".into()]).unwrap();
        let got: Vec<_> = items.iter().map(|i| (i.name.as_str(), i.outcome)).collect();
        assert_eq!(
            got,
            [
                ("@x/a::adds", ItemOutcome::Pass),
                ("@x/a::breaks", ItemOutcome::Fail)
            ]
        );
        assert!(items[1].reason.is_some());
    }

    #[test]
    fn test_names_include_their_describe_blocks() {
        let t = workspace();
        write(
            t.path(),
            "packages/a/test/a.test.mjs",
            "import { describe, it } from 'node:test';\n\
             describe('X', () => it('same', () => {}));\n\
             describe('Y', () => it('same', () => {}));\n",
        );
        let items = Npm::new(t.path()).test(&["npm:@x/a".into()]).unwrap();
        let names: Vec<_> = items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["@x/a::X > same", "@x/a::Y > same"]);
    }

    #[test]
    fn quotation_marks_in_names_and_reasons_are_read_as_written() {
        let t = workspace();
        write(
            t.path(),
            "packages/a/test/a.test.mjs",
            "import { test } from 'node:test';\n\
             test('says \"hi\" & <b>', () => { throw new Error('no \"Pay\" & <b>'); });\n",
        );
        let items = Npm::new(t.path()).test(&["npm:@x/a".into()]).unwrap();
        assert_eq!(items[0].name, "@x/a::says \"hi\" & <b>");
        assert_eq!(items[0].reason.as_deref(), Some("no \"Pay\" & <b>"));
    }

    /// Node.js 26 escapes each quotation mark once, as XML has it.
    #[test]
    fn a_report_that_escapes_quotation_marks_once_is_left_alone() {
        let once = r#"<testcase name="a &quot;b&quot; &amp;quot;"/>"#;
        assert_eq!(quotes_once(once.into()), once);
        let twice = r#"<testcase name="a &amp;quot;b&amp;quot; &amp; c"/>"#;
        assert_eq!(
            quotes_once(twice.into()),
            r#"<testcase name="a &quot;b&quot; &amp; c"/>"#
        );
    }

    /// Node.js writes what a test logs into comments, as it is.
    #[test]
    fn what_a_test_logs_does_not_say_how_a_report_escapes() {
        let logged = r#"<a name="&amp;quot;b"/><!-- &quot; --><!-- <i> -->"#;
        assert_eq!(
            quotes_once(logged.into()),
            r#"<a name="&quot;b"/><!-- &quot; --><!-- <i> -->"#
        );
        let once = r#"<!-- x --><a name="&quot;b &amp;quot;"/>"#;
        assert_eq!(quotes_once(once.into()), once);
    }

    #[test]
    fn a_hook_that_fails_a_test_is_named_with_its_own_reason() {
        let t = workspace();
        write(
            t.path(),
            "packages/a/test/a.test.mjs",
            "import { before, test } from 'node:test';\n\
             before(() => { throw new Error('port 4001 is taken'); });\n\
             test('at the top', () => {});\n\
             test('after it', () => {});\n",
        );
        write(
            t.path(),
            "packages/a/test/b.test.mjs",
            "import { beforeEach, describe, test } from 'node:test';\n\
             describe('Y', () => {\n\
               beforeEach(() => { throw 'no database\\n  at all'; });\n\
               test('inside', () => {});\n\
             });\n\
             describe('Z', () => {\n\
               beforeEach(() => { throw Symbol('odd'); });\n\
               test('inside', () => {});\n\
             });\n",
        );
        let items = Npm::new(t.path()).test(&["npm:@x/a".into()]).unwrap();
        let why = |name: &str| {
            let item = items.iter().find(|i| i.name == name).unwrap();
            item.reason.clone().unwrap()
        };
        for name in ["@x/a::at the top", "@x/a::after it"] {
            assert_eq!(why(name), "failed running before hook: port 4001 is taken");
        }
        assert_eq!(
            why("@x/a::Y > inside"),
            "failed running beforeEach hook: no database at all"
        );
        assert_eq!(
            why("@x/a::Z > inside"),
            "failed running beforeEach hook: Symbol(odd)"
        );
    }

    /// What `items` say of each failed file in `test` of `@x/a`, by its name.
    fn reasons_of_files(files: &[(&str, &str)]) -> BTreeMap<String, String> {
        let t = workspace();
        std::fs::remove_file(t.path().join("packages/a/test/a.test.mjs")).unwrap();
        for (file, text) in files {
            write(t.path(), &format!("packages/a/{file}"), text);
        }
        let items = Npm::new(t.path()).test(&["npm:@x/a".into()]).unwrap();
        let failed = items.into_iter().filter(|i| i.outcome == ItemOutcome::Fail);
        failed
            .map(|i| {
                let name = i.name.strip_prefix("@x/a::").unwrap().replace('\\', "/");
                let name = name.rsplit('/').next().unwrap().to_string();
                (name, i.reason.unwrap())
            })
            .collect()
    }

    #[test]
    fn a_test_file_that_does_not_load_says_why_and_where() {
        let why = reasons_of_files(&[
            ("pages/cart.ts", "export class Cart {}\n"),
            (
                "pages/pay.ts",
                "export class Pay {\n  constructor(private page: string) {}\n}\n",
            ),
            ("test/import.test.ts", "import '../pages/cart';\n"),
            ("test/syntax.test.ts", "import '../pages/pay.ts';\n"),
            (
                "test/name.test.ts",
                "import { Till } from '../pages/cart.ts';\nnew Till();\n",
            ),
            (
                "test/throws.test.ts",
                "console.error('Error: only logged');\nthrow new Error('no shop\\n  at all');\n",
            ),
        ]);
        let import = &why["import.test.ts"];
        assert!(
            import.starts_with("Error [ERR_MODULE_NOT_FOUND]: Cannot find module '"),
            "{import}"
        );
        assert!(import.contains("cart' imported from "), "{import}");
        let syntax = &why["syntax.test.ts"];
        assert!(
            syntax.contains("TypeScript parameter property is not supported in strip-only mode"),
            "{syntax}"
        );
        assert!(syntax.ends_with(" (pages/pay.ts:2)"), "{syntax}");
        let name = &why["name.test.ts"];
        assert!(
            name.contains("does not provide an export named 'Till'"),
            "{name}"
        );
        assert!(name.ends_with(" (test/name.test.ts:1)"), "{name}");
        assert_eq!(
            why["throws.test.ts"],
            "Error: no shop at all (test/throws.test.ts:2)"
        );
    }

    /// Node.js 22 and 24 say what a file throws once it has loaded `node:test`
    /// in different places.
    #[test]
    fn a_test_file_that_fails_outside_its_tests_says_why() {
        let with_test = |then: &str| {
            format!("import test from 'node:test';\ntest('passes', () => {{}});\n{then}\n")
        };
        let (throws, late) = (
            with_test("throw new Error('no shop\\n  at all');"),
            with_test("setTimeout(() => { throw new Error('too late'); }, 50);"),
        );
        let (exits, hangs) = (
            with_test("process.exit(3);"),
            with_test("await new Promise(() => {});"),
        );
        let why = reasons_of_files(&[
            ("test/throws.test.mjs", &throws),
            ("test/late.test.mjs", &late),
            ("test/exits.test.mjs", &exits),
            ("test/hangs.test.mjs", &hangs),
        ]);
        let throws = &why["throws.test.mjs"];
        assert!(throws.starts_with("Error: no shop at all"), "{throws}");
        assert_eq!(why["late.test.mjs"], "Error: too late");
        assert_eq!(why["exits.test.mjs"], "exited with code 3");
        let hangs = &why["hangs.test.mjs"];
        assert!(
            hangs.starts_with("exited with code 13: Warning: Detected unsettled top-level await"),
            "{hangs}"
        );
    }

    #[test]
    fn what_ended_a_test_file_is_not_taken_from_elsewhere() {
        let why = reasons_of_files(&[
            // After its test has ended, which Node.js words another way.
            (
                "test/leak.test.mjs",
                "import test from 'node:test';\n\
                 test('a', () => { setTimeout(() => { throw new Error('leak'); }, 20); });\n\
                 test('b', () => new Promise((done) => setTimeout(done, 200)));\n",
            ),
            // A program that it started crashed, and that is not why.
            ("server.mjs", "throw new Error('bad config');\n"),
            (
                "test/child.test.mjs",
                "import { spawnSync } from 'node:child_process';\n\
                 spawnSync(process.execPath, ['server.mjs'], { stdio: 'inherit' });\n\
                 process.exit(3);\n",
            ),
            // Messages and code that read like what Node.js puts around them.
            (
                "test/caret.test.mjs",
                "throw new Error('bad map:\\na: {b\\n   ^\\n');\n",
            ),
            (
                "test/port.test.mjs",
                "throw new Error('refused'); // it is at localhost:5432\n",
            ),
            (
                "test/at.test.mjs",
                "throw new Error('needs:\\n    at least one shop');\n",
            ),
            // Raised in code that is not the project's.
            ("test/json.test.mjs", "\nJSON.parse('{x');\n"),
            (
                "node_modules/lib/index.js",
                "module.exports = () => { throw new Error('no key'); };\n",
            ),
            ("test/lib.test.mjs", "import lib from 'lib';\nlib();\n"),
        ]);
        assert_eq!(why["leak.test.mjs"], "Error: leak");
        assert_eq!(why["child.test.mjs"], "exited with code 3");
        assert_eq!(
            why["caret.test.mjs"],
            "Error: bad map: a: {b ^ (test/caret.test.mjs:1)"
        );
        assert_eq!(
            why["port.test.mjs"],
            "Error: refused (test/port.test.mjs:1)"
        );
        assert_eq!(
            why["at.test.mjs"],
            "Error: needs: at least one shop (test/at.test.mjs:1)"
        );
        let json = &why["json.test.mjs"];
        assert!(json.starts_with("SyntaxError: "), "{json}");
        assert!(json.ends_with(" (test/json.test.mjs:2)"), "{json}");
        assert_eq!(why["lib.test.mjs"], "Error: no key (test/lib.test.mjs:2)");
    }

    #[test]
    fn a_test_script_that_runs_node_test_twice_reports_both_runs() {
        let t = workspace();
        write(
            t.path(),
            "packages/a/package.json",
            r#"{"name":"@x/a","type":"module","scripts":{"test":"node --test test/a.test.mjs && node --test test/b.test.mjs"}}"#,
        );
        write(
            t.path(),
            "packages/a/test/a.test.mjs",
            "import test from 'node:test';\ntest('first run', () => {});\n",
        );
        write(
            t.path(),
            "packages/a/test/b.test.mjs",
            "import test from 'node:test';\ntest('second run', () => {});\n",
        );
        let items = Npm::new(t.path()).test(&["npm:@x/a".into()]).unwrap();
        let names: Vec<_> = items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["@x/a::first run", "@x/a::second run"]);
    }

    #[test]
    fn the_reporter_url_escapes_what_a_url_would_misread() {
        let reports = Reports {
            dir: PathBuf::from("/tmp/p q%r#s"),
            options: String::new(),
        };
        assert_eq!(
            reports.reporter_url(),
            "file:///tmp/p%20q%25r%23s/reporter.mjs"
        );
        std::mem::forget(reports);
    }

    #[test]
    fn a_test_script_sees_its_node_dependency_hash() {
        // A test script that starts a daemon hands the hash on, so the runs
        // its tests record say which inputs they ran on.
        let t = workspace();
        write(
            t.path(),
            "packages/a/package.json",
            r#"{"name":"@x/a","type":"module","scripts":{"test":"node -e \"require('fs').writeFileSync('hash.txt', process.env.SPUL_DEP_HASH ?? 'none')\""}}"#,
        );
        let driver = crate::driver::Driver::new(t.path()).with_adapter(Npm::new(t.path()));
        let params = spul_protocol::protocol::TestRunParams {
            selection: spul_protocol::protocol::Selection::All,
            filter: Some("npm:@x/a".into()),
            ..Default::default()
        };
        // The script's own output is one of the package's inputs, so read
        // the hash before it runs.
        let graph = driver.graph().unwrap();
        let node = graph.node_of("npm:@x/a").unwrap();
        driver.test(&params).unwrap();
        let seen = fs::read_to_string(t.path().join("packages/a/hash.txt")).unwrap();
        assert_eq!(seen, node.hash);
    }

    /// The client's `test` names its runs by it, as the results are named.
    #[test]
    fn a_test_script_sees_what_its_results_are_named_after() {
        let t = workspace();
        write(
            t.path(),
            "packages/a/package.json",
            r#"{"name":"@x/a","type":"module","scripts":{"test":"node -e \"require('fs').writeFileSync('of.txt', process.env.SPUL_PACKAGE ?? 'none')\""}}"#,
        );
        Npm::new(t.path()).test(&["npm:@x/a".into()]).unwrap();
        let seen = fs::read_to_string(t.path().join("packages/a/of.txt")).unwrap();
        assert_eq!(seen, "@x/a");
    }

    #[test]
    fn tests_run_against_a_fresh_build() {
        let t = workspace();
        write(
            t.path(),
            "packages/a/package.json",
            r#"{"name":"@x/a","type":"module","scripts":{"build":"node -e \"require('fs').writeFileSync('built.txt','v2')\"","test":"node --test"}}"#,
        );
        write(
            t.path(),
            "packages/a/test/a.test.mjs",
            "import test from 'node:test';\nimport assert from 'node:assert';\nimport fs from 'node:fs';\n\
             test('sees the build', () => assert.equal(fs.readFileSync('built.txt', 'utf8'), 'v2'));\n",
        );
        let items = Npm::new(t.path()).test(&["npm:@x/a".into()]).unwrap();
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].outcome, ItemOutcome::Pass, "{items:?}");
    }

    #[test]
    fn a_failed_build_fails_the_tests_without_running_them() {
        let t = workspace();
        write(
            t.path(),
            "packages/b/package.json",
            r#"{"name":"@x/b","scripts":{"build":"node -e \"process.exit(3)\"","test":"node -e \"process.exit(0)\""}}"#,
        );
        let items = Npm::new(t.path()).test(&["npm:@x/b".into()]).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "npm:@x/b");
        assert_eq!(items[0].outcome, ItemOutcome::Fail);
        assert!(
            items[0].reason.as_deref().unwrap().contains("build"),
            "{items:?}"
        );
    }

    #[test]
    fn every_package_is_stamped_with_the_node_version() {
        let t = workspace();
        for target in sorted_targets(t.path()) {
            assert!(
                target.stamps.iter().any(|s| s.starts_with("node v")),
                "{:?}",
                target.stamps
            );
        }
    }

    #[test]
    fn a_package_without_a_test_script_has_no_tests() {
        let t = workspace();
        let items = Npm::new(t.path()).test(&["npm:cli".into()]).unwrap();
        assert!(items.is_empty(), "{items:?}");
    }

    #[test]
    fn builds_run_the_build_script() {
        let t = workspace();
        let npm = Npm::new(t.path());
        let items = npm
            .build(&["npm:@x/a".into(), "npm:@x/b".into(), "npm:cli".into()])
            .unwrap();
        let got: Vec<_> = items.iter().map(|i| (i.name.as_str(), i.outcome)).collect();
        assert_eq!(
            got,
            [
                ("npm:@x/a", ItemOutcome::Pass),
                ("npm:@x/b", ItemOutcome::Fail),
                ("npm:cli", ItemOutcome::Skipped),
            ]
        );
    }

    /// `@x/lib`, whose build adds a line to `packages/lib/dist/log` and to
    /// `log` at the root, and `@x/quiet`, whose build writes nothing.
    fn built_workspace() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let w = |p: &str, c: &str| write(t.path(), p, c);
        w(
            "package.json",
            r#"{"name":"root","private":true,"workspaces":["packages/*"]}"#,
        );
        w(
            "packages/lib/package.json",
            r#"{"name":"@x/lib","type":"module","scripts":{"build":"node build.js","test":"node --test"}}"#,
        );
        w(
            "packages/lib/build.js",
            "import { appendFileSync, mkdirSync } from 'node:fs';\nmkdirSync('dist', { recursive: true });\n\
             appendFileSync('dist/log', 'built\\n');\nappendFileSync('../../log', 'lib\\n');\n",
        );
        w(
            "packages/lib/a.test.js",
            "import { test } from 'node:test';\ntest('one', () => {});\n",
        );
        w(
            "packages/quiet/package.json",
            r#"{"name":"@x/quiet","type":"module","scripts":{"build":"node -e \"require('fs').appendFileSync('../../log', 'quiet\\n')\""}}"#,
        );
        t
    }

    fn built(root: &Path, name: &str) -> usize {
        let log = fs::read_to_string(root.join("log")).unwrap_or_default();
        log.lines().filter(|l| *l == name).count()
    }

    fn build(root: &Path, target: &str) -> RunItem {
        let driver = Driver::for_repo(root);
        let params = BuildRunParams {
            targets: Some(vec![target.into()]),
            ..Default::default()
        };
        driver.build(&params).unwrap().items.remove(0)
    }

    fn test_lib(root: &Path, selection: Selection) -> ItemOutcome {
        let params = TestRunParams {
            selection,
            filter: Some("npm:@x/lib".into()),
            ..Default::default()
        };
        let report = Driver::for_repo(root).test(&params).unwrap();
        report.items[0].outcome
    }

    #[test]
    fn an_unchanged_package_is_not_built_again() {
        let t = built_workspace();
        assert_eq!(build(t.path(), "npm:@x/lib").outcome, ItemOutcome::Pass);
        let again = build(t.path(), "npm:@x/lib");
        assert_eq!(again.outcome, ItemOutcome::Skipped);
        let why = again.reason.unwrap();
        assert!(why.starts_with("unchanged at sha256:"), "{why}");
        assert_eq!(built(t.path(), "lib"), 1);
    }

    #[test]
    fn the_tests_of_a_package_just_built_do_not_build_it_again() {
        let t = built_workspace();
        build(t.path(), "npm:@x/lib");
        assert_eq!(test_lib(t.path(), Selection::Affected), ItemOutcome::Pass);
        assert_eq!(built(t.path(), "lib"), 1);
        // The check before a merge takes nothing as read.
        assert_eq!(test_lib(t.path(), Selection::All), ItemOutcome::Pass);
        assert_eq!(built(t.path(), "lib"), 2);
    }

    #[test]
    fn a_package_is_built_again_when_its_code_or_its_output_changed() {
        let t = built_workspace();
        let lib = |p: &str| t.path().join("packages/lib").join(p);
        let mut times = 1;
        build(t.path(), "npm:@x/lib");
        let mut again = |what: &str| {
            assert_eq!(
                build(t.path(), "npm:@x/lib").outcome,
                ItemOutcome::Pass,
                "{what}"
            );
            times += 1;
            assert_eq!(built(t.path(), "lib"), times, "{what}");
        };
        fs::write(lib("new.js"), "").unwrap();
        again("a new source");
        fs::write(lib("dist/log"), "by hand").unwrap();
        again("an output edited by hand");
        fs::remove_dir_all(lib("dist")).unwrap();
        again("no output");
        // Back to the code of a build whose output was since overwritten.
        fs::write(lib("new.js"), "// changed").unwrap();
        again("changed code");
        fs::write(lib("new.js"), "").unwrap();
        again("code put back");
    }

    /// `@x/app`, whose build copies what `@x/dep`'s wrote, `how` it is said
    /// to depend on it: in its manifest, or only in spul.toml.
    fn app_on_dep(declared: bool) -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let w = |p: &str, c: &str| write(t.path(), p, c);
        w(
            "package.json",
            r#"{"name":"root","private":true,"workspaces":["packages/*"]}"#,
        );
        let copies = "import { cpSync, mkdirSync } from 'node:fs';\nmkdirSync('dist', { recursive: true });\n";
        w(
            "packages/dep/package.json",
            r#"{"name":"@x/dep","type":"module","scripts":{"build":"node build.js"}}"#,
        );
        w(
            "packages/dep/build.js",
            &format!("{copies}cpSync('src.txt', 'dist/out.txt');\n"),
        );
        w("packages/dep/src.txt", "old");
        let deps = if declared {
            r#","dependencies":{"@x/dep":"*"}"#
        } else {
            ""
        };
        w(
            "packages/app/package.json",
            &format!(
                r#"{{"name":"@x/app","type":"module","scripts":{{"build":"node build.js"}}{deps}}}"#
            ),
        );
        w(
            "packages/app/build.js",
            &format!("{copies}cpSync('../dep/dist/out.txt', 'dist/out.txt');\n"),
        );
        if !declared {
            w(
                "spul.toml",
                "[build.targets.\"npm:@x/app\"]\ndeps = [\"npm:@x/dep\"]\n",
            );
        }
        t
    }

    #[test]
    fn a_package_built_on_the_old_output_of_another_is_built_again_on_the_new() {
        for declared in [true, false] {
            let t = app_on_dep(declared);
            let root = t.path();
            build(root, "npm:@x/dep");
            build(root, "npm:@x/app");
            assert_eq!(build(root, "npm:@x/app").outcome, ItemOutcome::Skipped);
            fs::write(root.join("packages/dep/src.txt"), "new").unwrap();
            // Built alone, on what is there of the other: the old.
            build(root, "npm:@x/app");
            build(root, "npm:@x/dep");
            assert_eq!(build(root, "npm:@x/app").outcome, ItemOutcome::Pass);
            let out = fs::read_to_string(root.join("packages/app/dist/out.txt"));
            assert_eq!(out.unwrap(), "new", "declared: {declared}");
        }
    }

    #[test]
    fn output_with_a_manifest_of_its_own_is_seen_to_be_gone() {
        // As packages that ship both kinds of module have.
        let t = built_workspace();
        let lib = t.path().join("packages/lib");
        let script = fs::read_to_string(lib.join("build.js")).unwrap();
        let more = "mkdirSync('lib/cjs', { recursive: true });\nappendFileSync('lib/cjs/package.json', '');\n";
        fs::write(lib.join("build.js"), script + more).unwrap();
        build(t.path(), "npm:@x/lib");
        fs::remove_dir_all(lib.join("lib")).unwrap();
        assert_eq!(build(t.path(), "npm:@x/lib").outcome, ItemOutcome::Pass);
    }

    #[test]
    fn a_package_that_depends_on_another_tool_s_target_is_always_built() {
        // Spul does not know what cargo wrote for it, or whether it has yet.
        let t = built_workspace();
        write(
            t.path(),
            "spul.toml",
            "[build.targets.\"npm:@x/lib\"]\ndeps = [\"cargo:core\"]\n",
        );
        write(
            t.path(),
            "Cargo.toml",
            "[workspace]\nmembers = [\"core\"]\n",
        );
        write(
            t.path(),
            "core/Cargo.toml",
            "[package]\nname = \"core\"\nversion = \"0.1.0\"\n",
        );
        write(t.path(), "core/src/lib.rs", "");
        for _ in 0..2 {
            assert_eq!(build(t.path(), "npm:@x/lib").outcome, ItemOutcome::Pass);
        }
    }

    #[test]
    fn a_failed_build_runs_again() {
        let t = built_workspace();
        let ok = fs::read_to_string(t.path().join("packages/lib/build.js")).unwrap();
        let bad = format!("{ok}process.exit(1);\n");
        fs::write(t.path().join("packages/lib/build.js"), bad).unwrap();
        for times in 1..=2 {
            assert_eq!(build(t.path(), "npm:@x/lib").outcome, ItemOutcome::Fail);
            assert_eq!(built(t.path(), "lib"), times);
        }
    }

    #[test]
    fn a_build_that_writes_nothing_in_its_package_always_runs() {
        // What it wrote elsewhere may be gone, and Spul could not tell.
        let t = built_workspace();
        for times in 1..=2 {
            assert_eq!(build(t.path(), "npm:@x/quiet").outcome, ItemOutcome::Pass);
            assert_eq!(built(t.path(), "quiet"), times);
        }
    }

    #[test]
    fn an_unknown_package_is_a_tool_error() {
        let t = workspace();
        assert!(Npm::new(t.path()).test(&["npm:ghost".into()]).is_err());
        assert!(Npm::new(t.path()).test(&["cargo:core".into()]).is_err());
    }

    #[test]
    fn checks_run_each_package_typecheck_script() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        write(
            r,
            "package.json",
            r#"{"name":"root","private":true,"workspaces":["packages/*"]}"#,
        );
        write(
            r,
            "packages/a/package.json",
            r#"{"name":"@x/a","scripts":{"typecheck":"node -e \"\""}}"#,
        );
        write(
            r,
            "packages/b/package.json",
            r#"{"name":"@x/b","scripts":{"typecheck":"node -e \"console.log('src/b.ts(1,7): error TS2322: no'); process.exit(2)\""}}"#,
        );
        write(r, "packages/c/package.json", r#"{"name":"@x/c"}"#);
        let both = ["npm:@x/a".to_string(), "npm:@x/b".to_string()];
        let one = Npm::new(r).check_targets(&both[..1]).unwrap();
        assert_eq!(one.len(), 1, "only the packages asked for: {one:?}");
        let items = Npm::new(r).check_targets(&both).unwrap();
        let got: Vec<_> = items.iter().map(|i| (i.name.as_str(), i.outcome)).collect();
        assert_eq!(
            got,
            [
                ("check: npm typecheck @x/a", ItemOutcome::Pass),
                ("check: npm typecheck @x/b", ItemOutcome::Fail),
            ]
        );
        let reason = items[1].reason.as_deref().unwrap();
        assert!(reason.contains("error TS2322"), "{reason:?}");
    }
}
