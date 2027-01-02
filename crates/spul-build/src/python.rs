//! The Python adapter: every `pyproject.toml` project in the repo, built and
//! tested the way a Python project is, with no npm in between.
//!
//! - A project is a directory whose `pyproject.toml` has a `[project]`
//!   table. Edges come from its declared requirements (dependencies,
//!   optional dependencies and dependency groups) that name another project
//!   in the repo.
//! - Building a project creates its virtual environment at `.venv` if there
//!   is none, and installs into it with pip: the project itself, editable,
//!   with its test extras when it declares a `[build-system]`, else only its
//!   requirements (a project with no build system is an application, not a
//!   package, as uv treats it). Local projects it requires are installed
//!   editable too. The install is skipped while what it installs is
//!   unchanged.
//! - A project with a `uv.lock` beside its `pyproject.toml` is uv's: `uv
//!   sync --locked` makes its environment and installs exactly what is
//!   locked, with the same test extras and groups. uv chooses the
//!   interpreter (the project's `.python-version`), unless `SPUL_PYTHON`
//!   does.
//! - Tests run in that environment with pytest, which also runs
//!   `unittest`-style tests; it is installed there when the project does
//!   not require it itself. A Django project (`manage.py` beside its
//!   `pyproject.toml`) that does not require pytest is tested with
//!   `manage.py test`. Each test case is one item.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde::Deserialize;
use sha2::{Digest, Sha256};
use spul_protocol::{
    protocol::{ItemOutcome, RunItem},
    tool::{ToolError, ToolResult},
};

use crate::pick::{covers_too_little, Language, Pick};
use crate::world::normalize as lexical;
use crate::{files, junit, one_by_one, system, BuildAdapter, Commands, Target, TargetKind, Timed};

const PREFIX: &str = "py:";

/// Where a project's virtual environment lives, as uv and most editors
/// expect it.
pub const VENV: &str = ".venv";

/// In the environment, a hash of what pip installed there.
const INSTALLED: &str = "spul-installed";

/// Extras and dependency groups installed for a project's tests.
pub const TEST_EXTRAS: &[&str] = &["test", "tests", "testing", "dev"];

/// Directories skipped at the top of a project: build output and
/// dependencies.
pub const SKIP_DIRS: &[&str] = &["node_modules", "target", "dist", "build"];

/// Directories skipped at any depth: caches Python writes. Hidden
/// directories (`.venv`, `.tox`, `.pytest_cache`), `*.egg-info` and any
/// directory holding a `pyvenv.cfg` (an environment by another name) are
/// skipped too.
pub const SKIP_ALWAYS: &[&str] = &["__pycache__"];

/// The runner `manage.py test` is given, which reports each test.
const DJANGO_RUNNER: &str = include_str!("django_runner.py");

/// Has pytest run only the tests of some names.
const PYTEST_PICK: &str = include_str!("pytest_pick.py");

#[derive(Debug, Clone)]
pub struct Python {
    root: PathBuf,
    python: OsString,
    /// Whether `python` was asked for, which uv is then told too.
    chosen: bool,
    uv: OsString,
    commands: Commands,
}

impl Python {
    /// The adapter for the projects under `root`, using `SPUL_PYTHON`, or
    /// else `python3` (`python` on Windows), to create environments.
    pub fn new(root: impl Into<PathBuf>) -> Python {
        let asked = std::env::var_os("SPUL_PYTHON").filter(|p| !p.is_empty());
        let chosen = asked.is_some();
        let python = asked.unwrap_or_else(|| system::PYTHON.into());
        Python {
            root: root.into(),
            python,
            chosen,
            uv: "uv".into(),
            commands: Commands::default(),
        }
    }

    /// Whether any project lives under the root. A `pyproject.toml` that
    /// cannot be read counts, so that its error is reported, not ignored.
    pub fn has_projects(&self) -> bool {
        let mut dirs = Vec::new();
        if discover(&self.root, &mut dirs).is_err() {
            return true;
        }
        dirs.iter().any(|d| {
            read_pyproject(&d.join("pyproject.toml")).map_or(true, |m| m.project.is_some())
        })
    }

    /// The directory of the project called `name`, or `None` when no
    /// project has that name. Names compare normalized, as pip compares them.
    pub fn project_dir(&self, name: &str) -> ToolResult<Option<PathBuf>> {
        let name = normalize(name);
        Ok(self
            .projects()?
            .into_iter()
            .find(|p| p.name == name)
            .map(|p| p.dir))
    }
}

impl BuildAdapter for Python {
    fn name(&self) -> &str {
        "python"
    }

    fn run_among(&mut self, commands: Commands) {
        self.commands = commands;
    }

    fn targets(&self) -> ToolResult<Vec<Target>> {
        let projects = self.projects()?;
        // uv brings a Python of its own: there may be no other.
        let version = match projects.iter().all(Project::locked_by_uv) {
            true => String::new(),
            false => self.version()?,
        };
        let names: BTreeSet<&str> = projects.iter().map(|p| p.name.as_str()).collect();
        projects
            .iter()
            .map(|p| {
                let deps: BTreeSet<String> = p
                    .requirements()
                    .filter_map(requirement_name)
                    .filter(|d| names.contains(d.as_str()) && *d != p.name)
                    .map(|d| format!("{PREFIX}{d}"))
                    .collect();
                Ok(Target {
                    id: format!("{PREFIX}{}", p.name),
                    kind: if p.manifest.scripts().is_empty() {
                        TargetKind::Library
                    } else {
                        TargetKind::Binary
                    },
                    inputs: inputs(&p.dir, &p.nested)?,
                    deps: deps.into_iter().collect(),
                    stamps: vec![if p.locked_by_uv() {
                        self.uv_version(p)
                    } else {
                        version.clone()
                    }],
                })
            })
            .collect()
    }

    fn build(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        let projects = self.projects()?;
        targets
            .iter()
            .map(|t| {
                let p = find(&projects, t)?;
                Ok(match self.install(&projects, p) {
                    Ok(()) => item(t, ItemOutcome::Pass, None),
                    Err(NotInstalled::Project(why)) => item(t, ItemOutcome::Fail, Some(why)),
                    Err(NotInstalled::Tool(e)) => return Err(e),
                })
            })
            .collect()
    }

    fn test(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        self.test_at(targets, None, None)
    }

    fn places(&self) -> ToolResult<Vec<(String, PathBuf)>> {
        let projects = self.projects()?;
        let place = |p: &Project| (format!("{PREFIX}{}", p.name), lexical(&p.dir));
        Ok(projects.iter().map(place).collect())
    }

    fn language(&self) -> Language {
        Language::Python
    }

    fn test_picked(&self, targets: &[String], hash: &str, pick: &Pick) -> ToolResult<Vec<RunItem>> {
        self.test_at(targets, Some(hash), Some(pick))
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
        one_by_one(nodes, hashes, |targets, hash| {
            self.test_at(targets, Some(hash), None)
        })
    }

    /// Each project's sources compile: `python -m compileall` over the
    /// `.py` files among its inputs.
    fn check_targets(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        let projects = self.projects()?;
        let mut items = Vec::new();
        for target in targets {
            let p = find(&projects, target)?;
            let name = format!("check: python compileall {}", p.name);
            let sources: Vec<PathBuf> = inputs(&p.dir, &p.nested)?
                .into_iter()
                .filter(|f| f.extension().is_some_and(|e| e == "py"))
                .collect();
            if sources.is_empty() {
                items.push(item(&name, ItemOutcome::Pass, None));
                continue;
            }
            // uv's project may need a newer Python than the one Spul has.
            let own = p.venv_python();
            let mut cmd = if p.locked_by_uv() && own.is_file() {
                Command::new(own)
            } else {
                Command::new(&self.python)
            };
            cmd.args(["-m", "compileall", "-q"])
                .args(&sources)
                .current_dir(&p.dir)
                .stdin(Stdio::null());
            let out = run(&self.commands, &mut cmd)?;
            items.push(if out.status.success() {
                item(&name, ItemOutcome::Pass, None)
            } else {
                // compileall reports each error on stdout.
                let stdout = String::from_utf8_lossy(&out.stdout);
                let lines: Vec<&str> = stdout.lines().map(str::trim).collect();
                let why = lines
                    .iter()
                    .position(|l| l.starts_with("***"))
                    .and_then(|i| lines[i + 1..].iter().find(|l| l.contains("Error")))
                    .map_or_else(|| failure(&out), |l| l.to_string());
                item(&name, ItemOutcome::Fail, Some(why))
            });
        }
        Ok(items)
    }
}

struct Project {
    /// The normalized name.
    name: String,
    dir: PathBuf,
    manifest: PyProject,
    /// The directories of the projects inside this one, which are not its
    /// own sources or tests.
    nested: Vec<PathBuf>,
}

#[derive(Deserialize, Default)]
struct PyProject {
    #[serde(default)]
    project: Option<ProjectTable>,
    #[serde(default, rename = "build-system")]
    build_system: Option<toml::Table>,
    #[serde(default, rename = "dependency-groups")]
    groups: BTreeMap<String, Vec<toml::Value>>,
    #[serde(default)]
    tool: toml::Table,
}

#[derive(Deserialize, Default)]
struct ProjectTable {
    name: String,
    #[serde(default)]
    dependencies: Vec<String>,
    #[serde(default, rename = "optional-dependencies")]
    optional: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    scripts: BTreeMap<String, String>,
    #[serde(default, rename = "gui-scripts")]
    gui_scripts: BTreeMap<String, String>,
}

impl PyProject {
    fn table(&self) -> &ProjectTable {
        self.project
            .as_ref()
            .expect("a project has a [project] table")
    }

    fn scripts(&self) -> Vec<&str> {
        let t = self.table();
        t.scripts
            .keys()
            .chain(t.gui_scripts.keys())
            .map(String::as_str)
            .collect()
    }

    /// The extras installed for tests.
    fn test_extras(&self) -> Vec<&str> {
        let optional = &self.table().optional;
        TEST_EXTRAS
            .iter()
            .copied()
            .filter(|e| optional.contains_key(*e))
            .collect()
    }

    /// The dependency groups installed for tests.
    fn test_groups(&self) -> Vec<&str> {
        TEST_EXTRAS
            .iter()
            .copied()
            .filter(|g| self.groups.contains_key(*g))
            .collect()
    }

    /// The requirements of the dependency groups installed for tests,
    /// following `include-group`.
    fn test_group_requirements(&self) -> Vec<&str> {
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        let mut todo = self.test_groups();
        while let Some(g) = todo.pop() {
            if !seen.insert(g) {
                continue;
            }
            for v in self.groups.get(g).into_iter().flatten() {
                match v {
                    toml::Value::String(r) => out.push(r.as_str()),
                    toml::Value::Table(t) => {
                        if let Some(toml::Value::String(inc)) = t.get("include-group") {
                            todo.push(inc);
                        }
                    }
                    _ => {}
                }
            }
        }
        out
    }
}

impl Project {
    /// Every requirement the project declares, in any extra or group.
    fn requirements(&self) -> impl Iterator<Item = &str> {
        let t = self.manifest.table();
        let groups = self
            .manifest
            .groups
            .values()
            .flatten()
            .filter_map(|v| v.as_str());
        t.dependencies
            .iter()
            .chain(t.optional.values().flatten())
            .map(String::as_str)
            .chain(groups)
    }

    /// The requirements a test environment needs: its dependencies, test
    /// extras and test groups.
    fn test_requirements(&self) -> Vec<&str> {
        let t = self.manifest.table();
        let mut out: Vec<&str> = t.dependencies.iter().map(String::as_str).collect();
        for e in self.manifest.test_extras() {
            out.extend(t.optional[e].iter().map(String::as_str));
        }
        out.extend(self.manifest.test_group_requirements());
        out
    }

    fn packaged(&self) -> bool {
        self.manifest.build_system.is_some()
    }

    /// Whether the project's test environment brings pytest itself.
    fn declares_pytest(&self) -> bool {
        self.test_requirements()
            .into_iter()
            .filter_map(requirement_name)
            .any(|n| n == "pytest")
    }

    fn locked_by_uv(&self) -> bool {
        self.dir.join("uv.lock").is_file()
    }

    /// Whether its tests are Django's: run by `manage.py test`, unless the
    /// project uses pytest, whose Django plugin then finds them.
    fn tested_by_django(&self) -> bool {
        // Flask projects and others have a manage.py too.
        let manage = std::fs::read_to_string(self.dir.join("manage.py"));
        manage.is_ok_and(|text| text.contains("django")) && !self.uses_pytest()
    }

    /// Whether the project requires pytest or a plugin of it, or configures
    /// it: its requirements may be where Spul does not look.
    fn uses_pytest(&self) -> bool {
        let pytest = |n: String| n == "pytest" || n.starts_with("pytest-");
        let sets = |name: &str, section: &str| {
            std::fs::read_to_string(self.dir.join(name))
                .is_ok_and(|t| t.lines().any(|l| l.trim() == section))
        };
        // Where uv kept what is only for development before there were groups.
        let uv = self.manifest.tool.get("uv");
        let dev = uv.and_then(|uv| uv.get("dev-dependencies")?.as_array());
        let dev = dev.into_iter().flatten().filter_map(|r| r.as_str());
        self.requirements()
            .chain(dev)
            .filter_map(requirement_name)
            .any(pytest)
            || self.manifest.tool.contains_key("pytest")
            || ["pytest.ini", ".pytest.ini", "conftest.py"]
                .into_iter()
                .any(|name| self.dir.join(name).is_file())
            || sets("setup.cfg", "[tool:pytest]")
            || sets("tox.ini", "[pytest]")
    }

    fn venv_python(&self) -> PathBuf {
        let bin = self.dir.join(VENV).join(system::VENV_BIN);
        bin.join(format!("python{}", std::env::consts::EXE_SUFFIX))
    }
}

fn read_pyproject(path: &Path) -> ToolResult<PyProject> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| internal(format!("cannot read {}: {e}", path.display())))?;
    toml::from_str(&text).map_err(|e| internal(format!("bad {}: {e}", path.display())))
}

impl Python {
    fn projects(&self) -> ToolResult<Vec<Project>> {
        let mut dirs = Vec::new();
        discover(&self.root, &mut dirs)?;
        dirs.sort();
        let mut projects = Vec::new();
        for dir in dirs {
            let manifest = read_pyproject(&dir.join("pyproject.toml"))?;
            // A pyproject.toml with no [project] table only configures tools.
            let Some(table) = &manifest.project else {
                continue;
            };
            if table.name.is_empty() {
                return Err(internal(format!(
                    "{} has an empty project name",
                    dir.join("pyproject.toml").display()
                )));
            }
            projects.push(Project {
                name: normalize(&table.name),
                dir,
                manifest,
                nested: Vec::new(),
            });
        }
        let dirs: Vec<PathBuf> = projects.iter().map(|p| p.dir.clone()).collect();
        for p in &mut projects {
            p.nested = dirs
                .iter()
                .filter(|d| **d != p.dir && d.starts_with(&p.dir))
                .cloned()
                .collect();
        }
        let mut seen = BTreeMap::new();
        for p in &projects {
            if let Some(other) = seen.insert(p.name.as_str(), &p.dir) {
                return Err(internal(format!(
                    "two Python projects are called {}: {} and {}",
                    p.name,
                    other.display(),
                    p.dir.display()
                )));
            }
        }
        Ok(projects)
    }

    /// The interpreter's version, such as `python 3.13.1`.
    fn version(&self) -> ToolResult<String> {
        let mut cmd = Command::new(&self.python);
        cmd.arg("--version").current_dir(&self.root);
        let out = crate::timing::noted(&self.commands, "python --version", &mut cmd, None)
            .map_err(|e| internal(format!("cannot run {}: {e}", self.python.to_string_lossy())))?;
        // Python 2 printed its version to stderr.
        let text = String::from_utf8_lossy(&out.stdout).to_string()
            + &String::from_utf8_lossy(&out.stderr);
        Ok(text.trim().to_lowercase())
    }

    /// The version of the interpreter uv runs the project with, such as
    /// `python 3.13.1`: the environment's, or the one it would make it with.
    /// Without uv, building or testing the project says so, and nothing else
    /// has to.
    fn uv_version(&self, p: &Project) -> String {
        let mut cmd = self.uv(p);
        cmd.args(["python", "find", "--show-version"]);
        if self.chosen {
            cmd.arg(&self.python);
        }
        let Ok(out) = self.run_uv(p, &mut cmd) else {
            return "no uv".to_string();
        };
        // None may be installed yet that fits: uv downloads one to build.
        let version = String::from_utf8_lossy(&out.stdout);
        match out.status.success() {
            true => format!("python {}", version.trim()),
            false => "python uv installs".to_string(),
        }
    }

    fn uv(&self, p: &Project) -> Command {
        let mut cmd = Command::new(&self.uv);
        cmd.current_dir(&p.dir)
            .stdin(Stdio::null())
            // The project's own environment, whichever one Spul runs in.
            .env_remove("VIRTUAL_ENV")
            // Often set in CI and images; it contradicts --locked.
            .env_remove("UV_FROZEN")
            .env("UV_PROJECT_ENVIRONMENT", p.dir.join(VENV));
        cmd
    }

    fn run_uv(&self, p: &Project, cmd: &mut Command) -> ToolResult<Output> {
        run(&self.commands, cmd).map_err(|e| {
            let lock = p.dir.join("uv.lock");
            internal(format!(
                "{e} (it is needed for {}: https://docs.astral.sh/uv/)",
                lock.display()
            ))
        })
    }

    /// Installs what `uv.lock` holds for the project and its tests. uv
    /// itself sees at once that there is nothing to do.
    fn sync(&self, p: &Project) -> Result<(), NotInstalled> {
        let mut cmd = self.uv(p);
        cmd.args(["sync", "--locked", "--quiet"]);
        for extra in p.manifest.test_extras() {
            cmd.args(["--extra", extra]);
        }
        for group in p.manifest.test_groups() {
            cmd.args(["--group", group]);
        }
        if self.chosen {
            cmd.arg("--python").arg(&self.python);
        }
        // uv copies a local project that is not editable, and copies it again
        // only when its manifest changes.
        for name in copied(&p.dir.join("uv.lock")) {
            cmd.arg("--reinstall-package").arg(name);
        }
        // pip's record of what it installed is no longer so.
        let _ = std::fs::remove_file(p.dir.join(VENV).join(INSTALLED));
        let out = self.run_uv(p, &mut cmd)?;
        if !out.status.success() {
            return Err(format!("uv sync failed: {}", failure(&out)).into());
        }
        if !p.declares_pytest() && !p.tested_by_django() {
            // The sync has removed it, as it is not locked.
            let mut cmd = self.uv(p);
            cmd.args(["pip", "install", "--quiet", "--python"])
                .arg(p.venv_python())
                .arg("pytest");
            let out = self.run_uv(p, &mut cmd)?;
            if !out.status.success() {
                return Err(format!("uv pip install failed: {}", failure(&out)).into());
            }
        }
        Ok(())
    }

    /// Creates the project's environment if it has none, and installs into
    /// it what its tests need, unless that is already installed.
    fn install(&self, projects: &[Project], p: &Project) -> Result<(), NotInstalled> {
        if p.locked_by_uv() {
            return self.sync(p);
        }
        let venv = p.dir.join(VENV);
        let python = p.venv_python();
        let version = self.version()?;
        // An environment made by another interpreter, or another version,
        // is made again.
        // So is one uv made, which has no pip.
        let made_by = std::fs::read_to_string(venv.join("pyvenv.cfg"))
            .ok()
            .filter(|cfg| {
                !cfg.lines()
                    .any(|l| l.split('=').next().unwrap().trim() == "uv")
            })
            .and_then(|cfg| {
                cfg.lines().find_map(|l| {
                    let (k, v) = l.split_once('=')?;
                    matches!(k.trim(), "version" | "version_info").then(|| v.trim().to_string())
                })
            });
        let current = made_by.is_some_and(|v| version.strip_prefix("python ") == Some(v.as_str()));
        if !current || !python.is_file() {
            let mut cmd = Command::new(&self.python);
            cmd.args(["-m", "venv", "--clear"])
                .arg(&venv)
                .current_dir(&p.dir)
                .stdin(Stdio::null());
            let made = run(&self.commands, &mut cmd);
            if !made.as_ref().is_ok_and(|out| out.status.success()) {
                // Python writes this first and installs pip last: with it,
                // half an environment would pass for a whole one.
                let _ = std::fs::remove_file(venv.join("pyvenv.cfg"));
            }
            let out = made?;
            if !out.status.success() {
                return Err(format!("cannot create {VENV}: {}", failure(&out)).into());
            }
        }
        let (args, manifests) = install_args(projects, p)?;
        let mut stamp = Sha256::new();
        stamp.update(&version);
        for a in &args {
            stamp.update([0]);
            stamp.update(a.to_string_lossy().as_bytes());
        }
        for m in &manifests {
            stamp.update([1]);
            stamp.update(std::fs::read(m).unwrap_or_default());
        }
        let stamp = crate::graph::hex(&stamp.finalize());
        let stamp_file = venv.join(INSTALLED);
        if std::fs::read_to_string(&stamp_file).is_ok_and(|s| s.trim() == stamp) {
            return Ok(());
        }
        // What is installed is about to change, and may be cut off half way.
        let _ = std::fs::remove_file(&stamp_file);
        if !args.is_empty() {
            let mut cmd = Command::new(&python);
            cmd.args([
                "-m",
                "pip",
                "install",
                "--quiet",
                "--disable-pip-version-check",
            ])
            .args(&args)
            .current_dir(&p.dir)
            .stdin(Stdio::null());
            let out = run(&self.commands, &mut cmd)?;
            if !out.status.success() {
                return Err(format!("pip install failed: {}", failure(&out)).into());
            }
        }
        std::fs::write(&stamp_file, stamp)
            .map_err(|e| format!("cannot write {}: {e}", stamp_file.display()))?;
        Ok(())
    }

    /// Runs the named targets' tests, or those that `pick` is for; with
    /// `dep_hash`, they see it as `SPUL_DEP_HASH`.
    fn test_at(
        &self,
        targets: &[String],
        dep_hash: Option<&str>,
        pick: Option<&Pick>,
    ) -> ToolResult<Vec<RunItem>> {
        let projects = self.projects()?;
        let mut items = Vec::new();
        for t in targets {
            let p = find(&projects, t)?;
            // Tests import what is installed, so install it first.
            match self.install(&projects, p) {
                Ok(()) => {}
                Err(NotInstalled::Project(why)) => {
                    let why = format!("build failed: {why}");
                    items.push(item(t, ItemOutcome::Fail, Some(why)));
                    continue;
                }
                Err(NotInstalled::Tool(e)) => return Err(e),
            }
            let mut found = if p.tested_by_django() {
                self.manage_test(p, dep_hash, pick)?
            } else {
                self.pytest(p, dep_hash, pick)?
            };
            found.sort_by(|a, b| a.name.cmp(&b.name));
            items.extend(found);
        }
        Ok(items)
    }

    /// A command run with the project's environment active.
    fn in_venv(&self, p: &Project, dep_hash: Option<&str>) -> Command {
        let mut cmd = Command::new(p.venv_python());
        let venv = p.dir.join(VENV);
        let bin = p
            .venv_python()
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let rest = std::env::var_os("PATH").unwrap_or_default();
        let dirs = std::iter::once(bin).chain(std::env::split_paths(&rest));
        let path = std::env::join_paths(dirs).unwrap_or(rest);
        cmd.current_dir(&p.dir)
            .stdin(Stdio::null())
            .env("VIRTUAL_ENV", &venv)
            .env("PATH", path)
            .env_remove("PYTHONHOME")
            // Only the node being tested names a hash; one Spul inherited
            // from a script that ran it would be another node's.
            .env_remove("SPUL_DEP_HASH");
        if let Some(hash) = dep_hash {
            cmd.env("SPUL_DEP_HASH", hash);
        }
        cmd
    }

    fn pytest(
        &self,
        p: &Project,
        dep_hash: Option<&str>,
        pick: Option<&Pick>,
    ) -> ToolResult<Vec<RunItem>> {
        let dir = Scratch::new()?;
        let report = dir.0.join("report.xml");
        let mut cmd = self.in_venv(p, dep_hash);
        cmd.args(["-m", "pytest", "-q", "-p", "no:cacheprovider"])
            .arg(format!("--junitxml={}", report.display()));
        // A nested project's tests are its own.
        for n in &p.nested {
            cmd.arg(format!("--ignore={}", n.display()));
        }
        if let Some(pick) = pick {
            if let Some(pattern) = pick.pattern_to(&p.name, r"(?:\.|$)") {
                let plugin = dir.0.join("spul_pytest_pick.py");
                std::fs::write(&plugin, PYTEST_PICK)
                    .map_err(|e| internal(format!("cannot write {}: {e}", plugin.display())))?;
                // A file that does not load is no reason not to run another's.
                cmd.args(["-p", "spul_pytest_pick", "--continue-on-collection-errors"])
                    .env("PYTHONPATH", python_path(&dir.0)?)
                    .env("SPUL_PICK", pattern);
            }
            cmd.args(pick.files.iter().map(|f| from(&p.dir, f)));
        }
        let out = run(&self.commands, &mut cmd)?;
        // Exit code 5: no tests were collected.
        if out.status.code() == Some(5) {
            return Ok(Vec::new());
        }
        reported(p, &report, &out, pick)
    }

    /// The project's tests as Django runs them, with the project's own test
    /// runner under the one that reports each test.
    fn manage_test(
        &self,
        p: &Project,
        dep_hash: Option<&str>,
        pick: Option<&Pick>,
    ) -> ToolResult<Vec<RunItem>> {
        let dir = Scratch::new()?;
        let runner = dir.0.join("spul_django_runner.py");
        std::fs::write(&runner, DJANGO_RUNNER)
            .map_err(|e| internal(format!("cannot write {}: {e}", runner.display())))?;
        let report = dir.0.join("report.xml");
        let mut cmd = self.in_venv(p, dep_hash);
        cmd.args(["manage.py", "test", "--noinput"])
            .arg("--testrunner=spul_django_runner.Runner")
            .env("PYTHONPATH", python_path(&dir.0)?)
            .env("SPUL_JUNIT", &report);
        if let Some(pick) = pick {
            for wanted in pick.wanted(&p.name).into_iter().flatten() {
                cmd.arg("-k").arg(wanted.glob());
            }
            // A module goes by its name, and a directory by its path.
            cmd.args(pick.files.iter().map(|f| {
                let path = from(&p.dir, f).to_string_lossy().replace('\\', "/");
                match path.strip_suffix(".py") {
                    Some(module) => module.replace('/', "."),
                    None => format!("./{path}"),
                }
            }));
        }
        let out = run(&self.commands, &mut cmd)?;
        if out.status.success() && !report.is_file() {
            // Its test runner is one that runs tests in a way of its own.
            return Err(internal(format!(
                "manage.py test in {} did not report its tests",
                p.dir.display()
            )));
        }
        reported(p, &report, &out, pick)
    }
}

/// `PYTHONPATH` with `dir` before what it has.
fn python_path(dir: &Path) -> ToolResult<OsString> {
    let path = std::env::var_os("PYTHONPATH").unwrap_or_default();
    let path = std::iter::once(dir.to_owned())
        .chain(std::env::split_paths(&path).filter(|d| !d.as_os_str().is_empty()));
    std::env::join_paths(path).map_err(|e| internal(format!("cannot add to PYTHONPATH: {e}")))
}

/// `file` from the directory `dir`, if it is in it: `.` when it is that
/// directory or one above, all of whose tests are then meant.
fn from(dir: &Path, file: &Path) -> PathBuf {
    let dir = lexical(dir);
    match file.strip_prefix(&dir) {
        Ok(rest) if !rest.as_os_str().is_empty() => rest.to_owned(),
        _ => ".".into(),
    }
}

/// The items a run of `p`'s tests reported, and one for the project when the
/// run failed and no test says so. With a `pick`, only what it is for, and that they
/// cover too little of the code is no failure.
fn reported(
    p: &Project,
    report: &Path,
    out: &Output,
    pick: Option<&Pick>,
) -> ToolResult<Vec<RunItem>> {
    let xml = std::fs::read_to_string(report).unwrap_or_default();
    // pytest gives a file that did not load no class.
    let unloaded = RefCell::new(BTreeSet::new());
    let mut found = if xml.trim().is_empty() {
        Vec::new()
    } else {
        junit::parse_named(&xml, |case| match case.class {
            Some(class) if !class.is_empty() => format!("{}::{class}.{}", p.name, case.name),
            _ => {
                let name = format!("{}::{}", p.name, case.name);
                unloaded.borrow_mut().insert(name.clone());
                name
            }
        })?
    };
    let failed = !out.status.success() && !(pick.is_some() && covers_too_little(out));
    if failed && found.iter().all(|i| i.outcome != ItemOutcome::Fail) {
        found.push(item(
            &format!("{PREFIX}{}", p.name),
            ItemOutcome::Fail,
            Some(failure(out)),
        ));
    }
    if let Some(pick) = pick {
        let unloaded = unloaded.into_inner();
        found.retain(|i| {
            let whole = i.outcome == ItemOutcome::Fail && unloaded.contains(&i.name);
            pick.keeps(i, &p.dir) || whole && pick.can_be_in(&i.name)
        });
    }
    Ok(found)
}

/// A temporary directory, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> ToolResult<Scratch> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("spul-python-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)
            .map_err(|e| internal(format!("cannot create {}: {e}", dir.display())))?;
        Ok(Scratch(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The local projects a `uv.lock` has uv install a copy of.
fn copied(lock: &Path) -> Vec<String> {
    #[derive(Deserialize)]
    struct Lock {
        #[serde(default)]
        package: Vec<Package>,
    }
    #[derive(Deserialize)]
    struct Package {
        name: String,
        #[serde(default)]
        source: toml::Table,
    }
    let text = std::fs::read_to_string(lock).unwrap_or_default();
    // uv itself says what is wrong with one that cannot be read.
    let lock: Lock = toml::from_str(&text).unwrap_or(Lock { package: vec![] });
    let copied = |p: &Package| p.source.contains_key("directory");
    let packages = lock.package.into_iter().filter(copied);
    packages.map(|p| p.name).collect()
}

/// What pip installs for `p`'s tests, and the manifests that decide it.
fn install_args(
    projects: &[Project],
    p: &Project,
) -> Result<(Vec<OsString>, Vec<PathBuf>), String> {
    let by_name: BTreeMap<&str, &Project> = projects.iter().map(|q| (q.name.as_str(), q)).collect();
    let mut args = Vec::new();
    let mut manifests = vec![p.dir.join("pyproject.toml")];
    // The local projects `p` needs, transitively, with the extras asked
    // of each: each is installed editable and its own requirements come
    // with it.
    let local_name = |r: &str| {
        requirement_name(r)
            .and_then(|n| by_name.get(n.as_str()).map(|q| q.name.as_str()))
            .filter(|n| *n != p.name)
    };
    let mut local: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    let mut todo: Vec<(&str, &str)> = p
        .test_requirements()
        .into_iter()
        .filter_map(|r| Some((local_name(r)?, r)))
        .collect();
    // Who requires each local project, for the error below.
    let mut required_by: BTreeMap<&str, &str> = BTreeMap::new();
    for (n, _) in &todo {
        required_by.entry(n).or_insert(p.name.as_str());
    }
    while let Some((n, r)) = todo.pop() {
        let extras = requirement_extras(r);
        let seen = local.contains_key(n);
        let asked = local.entry(n).or_default();
        let new: Vec<String> = extras
            .into_iter()
            .filter(|e| asked.insert(e.clone()))
            .collect();
        if seen && new.is_empty() {
            continue;
        }
        let t = by_name[n].manifest.table();
        let mut reqs: Vec<&str> = if seen {
            Vec::new()
        } else {
            t.dependencies.iter().map(String::as_str).collect()
        };
        for e in &new {
            reqs.extend(t.optional.get(e).into_iter().flatten().map(String::as_str));
        }
        for r in reqs {
            if let Some(d) = local_name(r) {
                required_by.entry(d).or_insert(n);
                todo.push((d, r));
            }
        }
    }
    let mut remote: BTreeSet<&str> = BTreeSet::new();
    for (n, extras) in &local {
        let q = by_name[n];
        manifests.push(q.dir.join("pyproject.toml"));
        if q.packaged() {
            let mut spec = q.dir.clone().into_os_string();
            if !extras.is_empty() {
                let extras: Vec<&str> = extras.iter().map(String::as_str).collect();
                spec.push(format!("[{}]", extras.join(",")));
            }
            args.push("-e".into());
            args.push(spec);
        } else if by_name[required_by[n]].packaged() {
            // pip would look for it on the package index.
            return Err(format!(
                "{} requires {n}, a local project with no [build-system], which pip cannot install",
                required_by[n]
            ));
        } else {
            remote.extend(q.manifest.table().dependencies.iter().map(String::as_str));
        }
    }
    if p.packaged() {
        let extras = p.manifest.test_extras();
        let mut spec = OsString::from(".");
        if !extras.is_empty() {
            spec.push(format!("[{}]", extras.join(",")));
        }
        args.push("-e".into());
        args.push(spec);
        remote.extend(p.manifest.test_group_requirements());
    } else {
        remote.extend(p.test_requirements());
    }
    // pytest runs every project's tests, unittest-style ones included, but
    // a Django project's when it has not asked for that.
    if !p.declares_pytest() && !p.tested_by_django() {
        remote.insert("pytest");
    }
    let is_local = |r: &&str| requirement_name(r).is_some_and(|n| by_name.contains_key(n.as_str()));
    args.extend(
        remote
            .into_iter()
            .filter(|r| !is_local(r))
            .map(OsString::from),
    );
    manifests.sort();
    manifests.dedup();
    Ok((args, manifests))
}

/// The directories under `dir` holding a `pyproject.toml`.
fn discover(dir: &Path, out: &mut Vec<PathBuf>) -> ToolResult<()> {
    if dir.join("pyproject.toml").is_file() {
        out.push(dir.to_path_buf());
    }
    let entries = std::fs::read_dir(dir).map_err(|e| io(dir, e))?;
    for entry in entries {
        let entry = entry.map_err(|e| io(dir, e))?;
        let path = entry.path();
        if entry.file_type().map_err(|e| io(&path, e))?.is_dir() && !skipped(&path, true) {
            discover(&path, out)?;
        }
    }
    Ok(())
}

/// Whether a directory holds no sources; `top` when it is directly under a
/// project (or anywhere, when looking for projects).
fn skipped(dir: &Path, top: bool) -> bool {
    let name = dir
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    name.starts_with('.')
        || (top && SKIP_DIRS.contains(&name.as_ref()))
        || SKIP_ALWAYS.contains(&name.as_ref())
        || files::SKIP_ALWAYS.contains(&name.as_ref())
        || name.ends_with(".egg-info")
        || dir.join("pyvenv.cfg").is_file()
}

/// Every file of the project under `dir`, sorted: its sources, tests and
/// manifest, without environments, caches, build output or nested
/// projects. npm packages installed below it count as the record of what is
/// installed.
fn inputs(dir: &Path, nested: &[PathBuf]) -> ToolResult<Vec<PathBuf>> {
    let mut out = Vec::new();
    visit(dir, nested, true, &mut out)?;
    out.sort();
    Ok(out)
}

fn visit(dir: &Path, nested: &[PathBuf], top: bool, out: &mut Vec<PathBuf>) -> ToolResult<()> {
    let entries = std::fs::read_dir(dir).map_err(|e| io(dir, e))?;
    for entry in entries {
        let entry = entry.map_err(|e| io(dir, e))?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| io(&path, e))?;
        if kind.is_dir() {
            if skipped(&path, top) || nested.contains(&path) {
                continue;
            }
            let records = files::installed(&path);
            if records.is_empty() {
                visit(&path, nested, false, out)?;
            } else {
                out.extend(records);
            }
        } else if kind.is_file() || std::fs::metadata(&path).is_ok_and(|m| m.is_file()) {
            out.push(path);
        }
    }
    Ok(())
}

/// The normalized name a requirement string names (PEP 508), such as
/// `aiohttp` for `aiohttp[speedups]>=3.9; python_version >= "3.10"`.
pub fn requirement_name(requirement: &str) -> Option<String> {
    let r = requirement.trim_start();
    let end = r
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.'))
        .unwrap_or(r.len());
    let name = &r[..end];
    (!name.is_empty()).then(|| normalize(name))
}

/// The extras a requirement string asks for, such as `speedups` for
/// `aiohttp[speedups]>=3.9`, normalized.
pub fn requirement_extras(requirement: &str) -> Vec<String> {
    let r = requirement.trim_start();
    let end = r
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.'))
        .unwrap_or(r.len());
    let rest = r[end..].trim_start();
    let Some(inner) = rest.strip_prefix('[').and_then(|x| x.split_once(']')) else {
        return Vec::new();
    };
    inner
        .0
        .split(',')
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .map(normalize)
        .collect()
}

/// A project name as pip compares it (PEP 503): lower case, with each run
/// of `-`, `_` and `.` as one `-`.
pub fn normalize(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut sep = false;
    for c in name.chars() {
        if matches!(c, '-' | '_' | '.') {
            sep = true;
        } else {
            if sep && !out.is_empty() {
                out.push('-');
            }
            sep = false;
            out.push(c.to_ascii_lowercase());
        }
    }
    out
}

fn find<'a>(projects: &'a [Project], target: &str) -> ToolResult<&'a Project> {
    let name = target
        .strip_prefix(PREFIX)
        .ok_or_else(|| internal(format!("{target} is not a Python target")))?;
    projects
        .iter()
        .find(|p| p.name == name)
        .ok_or_else(|| internal(format!("no Python project named {name}")))
}

/// Why a project's environment is not ready.
enum NotInstalled {
    /// Something in the project: its build failed.
    Project(String),
    /// A command could not run, or was cut off, which says nothing of it.
    Tool(ToolError),
}

impl From<String> for NotInstalled {
    fn from(why: String) -> NotInstalled {
        NotInstalled::Project(why)
    }
}

impl From<ToolError> for NotInstalled {
    fn from(e: ToolError) -> NotInstalled {
        NotInstalled::Tool(e)
    }
}

fn run(commands: &Commands, cmd: &mut Command) -> ToolResult<Output> {
    let program = cmd.get_program().to_string_lossy().to_string();
    crate::timing::output(commands, "python", cmd, None)
        .map_err(|e| internal(format!("cannot run {program}: {e}")))
}

fn item(name: &str, outcome: ItemOutcome, reason: Option<String>) -> RunItem {
    RunItem {
        name: name.to_string(),
        outcome,
        reason,
        error_code: None,
    }
}

/// The error line of a failed run, else its first line of output.
fn failure(out: &Output) -> String {
    let code = out
        .status
        .code()
        .map_or("a signal".to_string(), |c| format!("code {c}"));
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = stderr
        .lines()
        .chain(stdout.lines())
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("[notice]"))
        .collect();
    let line = lines
        .iter()
        .find(|l| l.starts_with("ERROR") || l.starts_with("error:") || l.contains("Error"))
        .or(lines.first());
    match line {
        Some(l) => format!("exited with {code}: {l}"),
        None => format!("exited with {code}"),
    }
}

fn io(path: &Path, e: std::io::Error) -> ToolError {
    internal(format!("cannot read {}: {e}", path.display()))
}

fn internal(msg: impl Into<String>) -> ToolError {
    ToolError::Internal(msg.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pick::Names;
    use std::fs;

    fn write(root: &Path, p: &str, c: &str) {
        let p = root.join(p);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, c).unwrap();
    }

    fn rel(root: &Path, p: &Path) -> String {
        p.strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/")
    }

    fn sorted_targets(root: &Path) -> Vec<Target> {
        let mut t = Python::new(root).targets().unwrap();
        t.sort_by(|a, b| a.id.cmp(&b.id));
        t
    }

    /// `core` (a package), `Web_App` (an application) requiring `core` in
    /// a test extra and `Helpers` in a dependency group, `helpers` with a
    /// console script, and a pyproject.toml that only configures tools.
    fn repo() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        write(
            r,
            "libs/core/pyproject.toml",
            "[build-system]\nrequires = [\"hatchling\"]\nbuild-backend = \"hatchling.build\"\n\n\
             [project]\nname = \"core\"\nversion = \"0.1.0\"\n",
        );
        write(r, "libs/core/src/core/__init__.py", "");
        write(r, "libs/core/src/core/__pycache__/x.pyc", "junk");
        write(r, "libs/core/src/core.egg-info/PKG-INFO", "junk");
        write(r, "libs/core/.venv/pyvenv.cfg", "");
        write(r, "libs/core/.venv/lib/site.py", "");
        write(r, "libs/core/env/pyvenv.cfg", "");
        write(r, "libs/core/build/lib/core.py", "");
        write(r, "libs/core/src/core/build/steps.py", "");
        write(r, "libs/core/tests/test_core.py", "");
        write(
            r,
            "libs/core/nested/pyproject.toml",
            "[project]\nname = \"nested\"\n",
        );
        write(
            r,
            "services/web/pyproject.toml",
            "[project]\nname = \"Web_App\"\ndependencies = [\"aiohttp>=3\"]\n\n\
             [project.optional-dependencies]\ntest = [\"core[extra] ; python_version >= '3.10'\"]\n\n\
             [dependency-groups]\ndev = [\"helpers>=1\"]\n",
        );
        write(r, "services/web/app.py", "");
        write(
            r,
            "tools/helpers/pyproject.toml",
            "[project]\nname = \"helpers\"\n[project.scripts]\nhelp = \"helpers:main\"\n",
        );
        write(
            r,
            "tools/lint/pyproject.toml",
            "[tool.ruff]\nline-length = 100\n",
        );
        write(
            r,
            "node_modules/x/pyproject.toml",
            "[project]\nname = \"ghost\"\n",
        );
        t
    }

    #[test]
    fn reads_projects_edges_and_inputs_from_every_pyproject() {
        let t = repo();
        let targets = sorted_targets(t.path());
        let ids: Vec<_> = targets.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["py:core", "py:helpers", "py:nested", "py:web-app"]);
        let (core, helpers, web) = (&targets[0], &targets[1], &targets[3]);
        assert!(core.deps.is_empty());
        assert_eq!(web.deps, ["py:core", "py:helpers"], "extra and group edges");
        assert_eq!(core.kind, TargetKind::Library);
        assert_eq!(helpers.kind, TargetKind::Binary);
        let inputs: Vec<_> = core.inputs.iter().map(|p| rel(t.path(), p)).collect();
        assert_eq!(
            inputs,
            [
                "libs/core/pyproject.toml",
                "libs/core/src/core/__init__.py",
                "libs/core/src/core/build/steps.py",
                "libs/core/tests/test_core.py",
            ]
        );
        assert!(
            core.stamps.iter().all(|s| s.starts_with("python 3.")),
            "{:?}",
            core.stamps
        );
    }

    #[test]
    fn packages_installed_below_a_project_count_as_their_record() {
        let t = repo();
        let packages = "libs/core/tests/web/node_modules";
        write(t.path(), &format!("{packages}/.package-lock.json"), "{}");
        write(t.path(), &format!("{packages}/dep/index.js"), "");
        let core = sorted_targets(t.path()).remove(0);
        let inputs: Vec<_> = core.inputs.iter().map(|p| rel(t.path(), p)).collect();
        assert!(inputs.contains(&format!("{packages}/.package-lock.json")));
        assert!(!inputs.contains(&format!("{packages}/dep/index.js")));
    }

    #[test]
    fn a_project_name_finds_its_directory() {
        let t = repo();
        let py = Python::new(t.path());
        assert_eq!(
            py.project_dir("web.app").unwrap(),
            Some(t.path().join("services/web"))
        );
        assert_eq!(py.project_dir("ghost").unwrap(), None);
        assert!(py.has_projects());
        assert!(!Python::new(t.path().join("tools/lint")).has_projects());
    }

    #[test]
    fn two_projects_with_one_name_are_a_tool_error() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "a/pyproject.toml", "[project]\nname = \"x-y\"\n");
        write(t.path(), "b/pyproject.toml", "[project]\nname = \"X_Y\"\n");
        assert!(matches!(
            Python::new(t.path()).targets(),
            Err(ToolError::Internal(m)) if m.contains("two Python projects")
        ));
    }

    #[test]
    fn names_compare_as_pip_compares_them() {
        assert_eq!(normalize("Web__App.x"), "web-app-x");
        assert_eq!(
            requirement_name("aiohttp[speedups]>=3.9; python_version >= '3.10'"),
            Some("aiohttp".into())
        );
        assert_eq!(
            requirement_name("spul_probe @ file:///x"),
            Some("spul-probe".into())
        );
        assert_eq!(
            requirement_name(" Zope.Interface==6"),
            Some("zope-interface".into())
        );
        assert_eq!(requirement_name(">=1"), None);
    }

    #[test]
    fn an_install_brings_local_projects_editable_and_pytest_once() {
        let t = repo();
        let py = Python::new(t.path());
        let projects = py.projects().unwrap();
        let web = find(&projects, "py:web-app").unwrap();
        let (args, manifests) = install_args(&projects, web).unwrap();
        let args: Vec<_> = args
            .iter()
            .map(|a| {
                a.to_string_lossy()
                    .replace(&*t.path().to_string_lossy(), "R")
                    .replace('\\', "/")
            })
            .collect();
        // core is a package, installed editable; helpers is an application,
        // so only its requirements come; web is one too.
        assert_eq!(args, ["-e", "R/libs/core[extra]", "aiohttp>=3", "pytest"]);
        assert_eq!(manifests.len(), 3);
        let core = find(&projects, "py:core").unwrap();
        let (args, _) = install_args(&projects, core).unwrap();
        assert_eq!(args, ["-e", ".", "pytest"]);
    }

    #[test]
    fn a_project_that_requires_pytest_gets_its_own() {
        let t = tempfile::tempdir().unwrap();
        write(
            t.path(),
            "pyproject.toml",
            "[build-system]\nrequires = [\"hatchling\"]\nbuild-backend = \"hatchling.build\"\n\
             [project]\nname = \"a\"\n[project.optional-dependencies]\ntest = [\"pytest==8.4.2\"]\n",
        );
        let py = Python::new(t.path());
        let projects = py.projects().unwrap();
        let (args, _) = install_args(&projects, &projects[0]).unwrap();
        assert_eq!(args, ["-e", ".[test]"]);
    }

    /// A packaged project in src layout with pytest and unittest-style
    /// tests, requiring a local package.
    fn tested() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        let hatch =
            "[build-system]\nrequires = [\"hatchling\"]\nbuild-backend = \"hatchling.build\"\n";
        write(
            r,
            "base/pyproject.toml",
            &format!("{hatch}[project]\nname = \"base\"\nversion = \"1\"\n[tool.hatch.build.targets.wheel]\npackages = [\"src/base\"]\n"),
        );
        write(r, "base/src/base/__init__.py", "ONE = 1\n");
        write(
            r,
            "app/pyproject.toml",
            &format!("{hatch}[project]\nname = \"app\"\nversion = \"1\"\ndependencies = [\"base\"]\n[tool.hatch.build.targets.wheel]\npackages = [\"src/app\"]\n"),
        );
        write(
            r,
            "app/src/app/__init__.py",
            "from base import ONE\nTWO = ONE + 1\n",
        );
        write(
            r,
            "app/tests/test_app.py",
            "import os\nimport unittest\nimport pytest\nfrom app import TWO\n\n\
             def test_adds():\n    assert TWO == 2\n\n\
             def test_breaks():\n    assert TWO == 3\n\n\
             @pytest.mark.skip(reason='later')\ndef test_later():\n    pass\n\n\
             class Old(unittest.TestCase):\n    def test_hash(self):\n        \
             open('hash.txt', 'w').write(os.environ.get('SPUL_DEP_HASH', 'none'))\n",
        );
        t
    }

    #[test]
    fn tests_run_with_pytest_in_the_projects_own_environment() {
        let t = tested();
        let items = Python::new(t.path()).test(&["py:app".into()]).unwrap();
        let got: Vec<_> = items.iter().map(|i| (i.name.as_str(), i.outcome)).collect();
        assert_eq!(
            got,
            [
                ("app::tests.test_app.Old.test_hash", ItemOutcome::Pass),
                ("app::tests.test_app.test_adds", ItemOutcome::Pass),
                ("app::tests.test_app.test_breaks", ItemOutcome::Fail),
                ("app::tests.test_app.test_later", ItemOutcome::Skipped),
            ]
        );
        let why = items[2].reason.as_deref().unwrap();
        assert!(why.contains("assert 2 == 3"), "{why:?}");
        assert!(t.path().join("app/.venv/pyvenv.cfg").is_file());
        assert_eq!(
            fs::read_to_string(t.path().join("app/hash.txt")).unwrap(),
            "none"
        );
    }

    /// uv: the one on `PATH`, or else one installed for these tests.
    fn uv() -> &'static OsString {
        static UV: std::sync::OnceLock<OsString> = std::sync::OnceLock::new();
        UV.get_or_init(|| {
            if Command::new("uv").arg("--version").output().is_ok() {
                return "uv".into();
            }
            let version = "0.11.32";
            let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
            let program = format!("uv-{version}-for-tests{}", std::env::consts::EXE_SUFFIX);
            let uv = target.join(program);
            if uv.is_file() {
                return uv.into();
            }
            // Spul runs each test in a process of its own, some at once: each
            // installs into a directory of its own, and the first to finish
            // leaves the program, which needs nothing beside it, for the rest.
            fs::create_dir_all(&target).unwrap();
            let own = tempfile::tempdir_in(&target).unwrap();
            let bin = own.path().join(system::VENV_BIN);
            let python = std::env::var_os("SPUL_PYTHON").unwrap_or_else(|| system::PYTHON.into());
            let made = Command::new(python)
                .args(["-m", "venv"])
                .arg(own.path())
                .status();
            assert!(made.unwrap().success());
            let done = Command::new(bin.join("python"))
                .args(["-m", "pip", "install", "--quiet"])
                .arg(format!("uv=={version}"))
                .status();
            assert!(done.unwrap().success());
            let installed = bin.join(format!("uv{}", std::env::consts::EXE_SUFFIX));
            // Windows does not replace a program that runs.
            if let Err(e) = fs::rename(installed, &uv) {
                assert!(uv.is_file(), "{e}");
            }
            uv.into()
        })
    }

    /// A project uv locked, whose tests see which packages are installed.
    fn locked(manifest: &str) -> (tempfile::TempDir, Python) {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "pyproject.toml", manifest);
        write(
            t.path(),
            "test_app.py",
            "from importlib.util import find_spec\n\n\
             def test_locked():\n    import idna\n    assert idna.__version__ == '3.9'\n\n\
             def test_groups():\n    assert find_spec('iniconfig') and find_spec('six')\n\n\
             def test_others():\n    assert not find_spec('attr')\n",
        );
        let mut py = Python::new(t.path());
        py.uv = uv().clone();
        lock(t.path());
        (t, py)
    }

    fn lock(dir: &Path) {
        let mut cmd = Command::new(uv());
        cmd.args(["lock", "--quiet"]).current_dir(dir);
        assert!(cmd.status().unwrap().success());
    }

    const LOCKED: &str =
        "[project]\nname = \"app\"\nversion = \"1\"\nrequires-python = \">=3.10\"\n\
         dependencies = [\"idna<=3.9\"]\n\
         [project.optional-dependencies]\ntest = [\"six\"]\nweb = [\"attrs\"]\n";

    #[test]
    fn a_locked_project_is_installed_with_uv_as_it_is_locked() {
        let manifest = format!("{LOCKED}[dependency-groups]\ntests = [\"pytest\"]\n");
        let (t, py) = locked(&manifest);
        let before = py.targets().unwrap();
        assert!(
            before[0].stamps[0].starts_with("python 3."),
            "{:?}",
            before[0].stamps
        );
        let items = py.test(&["py:app".into()]).unwrap();
        assert_eq!(items.len(), 3, "{items:?}");
        assert!(
            items.iter().all(|i| i.outcome == ItemOutcome::Pass),
            "{items:?}"
        );
        assert!(t.path().join("uv.lock").is_file());
        let inputs = &before[0].inputs;
        assert!(inputs.contains(&t.path().join("uv.lock")), "{inputs:?}");
        assert_eq!(*inputs, py.targets().unwrap()[0].inputs);

        // A requirement that is not in the lockfile yet.
        let more = manifest.replace("idna<=3.9", "idna<=3.8");
        write(t.path(), "pyproject.toml", &more);
        let items = py.build(&["py:app".into()]).unwrap();
        assert_eq!(items[0].outcome, ItemOutcome::Fail);
        let why = items[0].reason.as_deref().unwrap();
        assert!(why.contains("lockfile"), "{why}");
    }

    #[test]
    fn a_locked_project_without_pytest_is_given_it_beside_what_is_locked() {
        let (t, py) = locked(LOCKED);
        for _ in 0..2 {
            let items = py.test(&["py:app".into()]).unwrap();
            assert_eq!(items.len(), 3, "{items:?}");
            assert!(
                items.iter().all(|i| i.outcome == ItemOutcome::Pass),
                "{items:?}"
            );
        }
        let lock = fs::read_to_string(t.path().join("uv.lock")).unwrap();
        assert!(!lock.contains("pytest"));
    }

    #[test]
    fn a_locked_project_is_tested_with_a_local_one_as_it_is_now() {
        let manifest = "[project]\nname = \"app\"\nversion = \"1\"\nrequires-python = \">=3.10\"\n\
             dependencies = [\"core\"]\n[dependency-groups]\ndev = [\"pytest\"]\n\
             [tool.uv.sources]\ncore = { path = \"libs/core\" }\n";
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "pyproject.toml", manifest);
        write(
            t.path(),
            "libs/core/pyproject.toml",
            "[build-system]\nrequires = [\"hatchling\"]\nbuild-backend = \"hatchling.build\"\n\
             [project]\nname = \"core\"\nversion = \"1\"\n",
        );
        write(t.path(), "libs/core/core/__init__.py", "ONE = 1\n");
        write(
            t.path(),
            "test_app.py",
            "import core\ndef test_one():\n    assert core.ONE == 1\n",
        );
        lock(t.path());
        let mut py = Python::new(t.path());
        py.uv = uv().clone();
        let outcome = || py.test(&["py:app".into()]).unwrap()[0].outcome;
        assert_eq!(outcome(), ItemOutcome::Pass);
        write(t.path(), "libs/core/core/__init__.py", "ONE = 2\n");
        assert_eq!(outcome(), ItemOutcome::Fail);
    }

    #[test]
    fn a_project_moves_between_uv_and_pip() {
        let (t, mut py) = locked(LOCKED);
        py.python = Python::new(t.path()).python;
        let passes = || {
            let items = py.test(&["py:app".into()]).unwrap();
            assert!(
                items.len() == 3 && items.iter().all(|i| i.outcome == ItemOutcome::Pass),
                "{items:?}"
            );
        };
        let locked = fs::read(t.path().join("uv.lock")).unwrap();
        for _ in 0..2 {
            fs::write(t.path().join("uv.lock"), &locked).unwrap();
            passes();
            fs::remove_file(t.path().join("uv.lock")).unwrap();
            // idna 3.9 is the newest that is allowed, with or without uv.
            passes();
        }
    }

    /// On a machine that has uv, there may be no `python3` at all.
    #[test]
    fn a_locked_project_needs_no_python_but_uv_s() {
        let (_t, mut py) = locked(LOCKED);
        py.python = "no-python".into();
        assert!(py.targets().is_ok());
        assert_eq!(
            py.build(&["py:app".into()]).unwrap()[0].outcome,
            ItemOutcome::Pass
        );
    }

    #[test]
    fn without_uv_only_a_locked_project_is_a_tool_error_that_says_what_to_install() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "shop/pyproject.toml", LOCKED);
        write(t.path(), "shop/uv.lock", "");
        write(
            t.path(),
            "lib/pyproject.toml",
            "[project]\nname = \"lib\"\nversion = \"1\"\n",
        );
        let mut py = Python::new(t.path());
        py.uv = t.path().join("no-uv").into();
        // The rest of the repository is there to build and test.
        let targets = py.targets().unwrap();
        let app = targets.iter().find(|t| t.id == "py:app").unwrap();
        assert_eq!(app.stamps, ["no uv"]);
        let built = py.build(&["py:lib".into()]).unwrap();
        assert_eq!(built[0].outcome, ItemOutcome::Pass);
        let app = ["py:app".to_string()];
        for e in [py.build(&app).unwrap_err(), py.test(&app).unwrap_err()] {
            let e = e.to_string();
            assert!(e.contains("no-uv") && e.contains("uv.lock"), "{e}");
        }
    }

    /// A Django project: settings, an app, and tests that end each way a
    /// test can.
    /// The names of the items of a run of `target`'s tests that `pick` is for.
    fn picked(root: &Path, target: &str, files: &[&str], names: Names) -> Vec<String> {
        let files = files.iter().map(|f| root.join(f)).collect();
        let pick = Pick {
            files,
            names,
            ..Default::default()
        };
        let items = Python::new(root).test_picked(&[target.into()], "abc", &pick);
        items.unwrap().into_iter().map(|i| i.name).collect()
    }

    fn containing(text: &str) -> Names {
        Names::Containing(text.into())
    }

    #[test]
    fn pytest_runs_the_picked_tests_only() {
        let t = tested();
        let other = "import pytest\n@pytest.mark.parametrize('n', ['a b', 'c'])\n\
                     def test_adds(n):\n    open('other.txt', 'w')\n";
        write(t.path(), "app/tests/more/test_other.py", other);
        write(t.path(), "app/tests/test_torn.py", "import gone\n");
        let of = |files: &[&str], names| picked(t.path(), "py:app", files, names);
        let adds = "app::tests.test_app.test_adds";
        assert_eq!(of(&[], containing(adds)), [adds]);
        assert_eq!(
            of(&["app/tests/test_app.py"], containing("test adds")),
            [adds]
        );
        assert!(!t.path().join("app/other.txt").exists());
        assert!(!t.path().join("app/hash.txt").exists());
        let others = [
            "app::tests.more.test_other.test_adds[a b]",
            "app::tests.more.test_other.test_adds[c]",
        ];
        assert_eq!(of(&["app/tests/more"], Names::Any), others);
        let exactly = Names::Exactly(vec![others[1].into()]);
        assert_eq!(of(&[], exactly), others[1..]);
        // A file that does not load can have any test, but for another's.
        let torn = "app::tests.test_torn";
        assert!(of(&[], containing("adds")).contains(&torn.into()));
        let was = Names::Exactly(vec![format!("{torn}.test_now")]);
        assert_eq!(of(&[], was), [torn]);
        // One that did not load, and now does.
        let torn = Names::Exactly(vec![torn.into()]);
        write(t.path(), "app/tests/test_torn.py", "def test_now(): pass\n");
        assert_eq!(of(&[], torn), ["app::tests.test_torn.test_now"]);
    }

    #[test]
    fn a_picked_run_of_pytest_that_fails_outside_its_tests_fails() {
        let t = tested();
        let conftest = |said: &str| {
            let text = format!(
                "import os\ndef pytest_sessionstart(session):\n    \
                 # As pytest-xdist starts the processes that collect.\n    \
                 assert os.environ['SPUL_PICK']\n\
                 def pytest_runtest_setup(item):\n    assert 'SPUL_PICK' not in os.environ\n\
                 def pytest_sessionfinish(session):\n    \
                 print({said:?})\n    session.exitstatus = 1\n"
            );
            write(t.path(), "app/tests/conftest.py", &text);
        };
        let adds = "app::tests.test_app.test_adds";
        let of = || picked(t.path(), "py:app", &[], containing(adds));
        conftest("a thread was left");
        assert_eq!(of(), [adds, "py:app"]);
        // That is of all the tests.
        conftest("FAIL Required test coverage of 80% not reached.");
        assert_eq!(of(), [adds]);
    }

    #[test]
    fn a_django_project_runs_the_picked_tests_only() {
        let t = django();
        let more = "from django.test import SimpleTestCase\n\
                    class More(SimpleTestCase):\n    def test_adds(self): pass\n";
        write(t.path(), "shop/test_more.py", more);
        let of = |files: &[&str], names| picked(t.path(), "py:shop", files, names);
        let (adds, more) = (
            "shop::shop.tests.Items.test_adds",
            "shop::shop.test_more.More.test_adds",
        );
        assert_eq!(of(&[], containing(adds)), [adds]);
        assert_eq!(of(&["shop/test_more.py"], Names::Any), [more]);
        assert_eq!(of(&["shop"], containing("More.test adds")), [more]);
    }

    fn django() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        let manage = r#"import os, sys
os.environ.setdefault("DJANGO_SETTINGS_MODULE", "settings")
from django.core.management import execute_from_command_line
execute_from_command_line(sys.argv)
"#;
        let settings = r#"SECRET_KEY = "x"
INSTALLED_APPS = ["shop"]
DATABASES = {"default": {"ENGINE": "django.db.backends.sqlite3", "NAME": "db.sqlite3"}}
TEST_RUNNER = "runner.Own"
"#;
        let runner = r#"import os
from django.test.runner import DiscoverRunner
class Own(DiscoverRunner):
    def setup_test_environment(self, **kwargs):
        super().setup_test_environment(**kwargs)
        os.environ["OWN_RUNNER"] = "1"
"#;
        let tests = r#"import os, unittest
from django.test import TestCase, SimpleTestCase
from shop.models import Item
class Items(TestCase):
    def test_adds(self):
        Item.objects.create(name="mug")
        self.assertEqual(Item.objects.count(), 1)
        self.assertEqual(os.environ["OWN_RUNNER"], "1")
    def test_counts(self):
        self.assertEqual(Item.objects.count(), 2)
    def test_each(self):
        for n in (1, 2, 3):
            with self.subTest(n=n):
                self.assertEqual(n, 1)
    @unittest.skip("not yet")
    def test_later(self): pass
    @unittest.expectedFailure
    def test_known(self): self.fail()
    def test_skips_one(self):
        with self.subTest(n=1):
            self.skipTest("no till")
class Unspeakable(Exception):
    def __str__(self): raise RuntimeError
class Errors(SimpleTestCase):
    def test_says_nothing(self): raise Unspeakable
class Broken(SimpleTestCase):
    @classmethod
    def setUpClass(cls):
        super().setUpClass()
        raise ValueError("no such till")
    def test_never(self): pass
"#;
        write(
            r,
            "pyproject.toml",
            "[project]\nname = \"shop\"\ndependencies = [\"django\"]\n",
        );
        write(r, "manage.py", manage);
        write(r, "settings.py", settings);
        write(r, "runner.py", runner);
        write(r, "shop/__init__.py", "");
        write(
            r,
            "shop/models.py",
            "from django.db import models\nclass Item(models.Model):\n    name = models.TextField()\n",
        );
        write(r, "shop/tests.py", tests);
        t
    }

    #[test]
    fn a_django_project_is_tested_with_manage_py() {
        let t = django();
        let py = Python::new(t.path());
        let items = py.test(&["py:shop".into()]).unwrap();
        let found: Vec<_> = items
            .iter()
            .map(|i| (i.name.as_str(), i.outcome, i.reason.as_deref()))
            .collect();
        use ItemOutcome::{Fail, Pass, Skipped};
        assert_eq!(
            found,
            [
                (
                    "shop::setUpClass (shop.tests.Broken)",
                    Fail,
                    Some("ValueError: no such till")
                ),
                (
                    "shop::shop.tests.Errors.test_says_nothing",
                    Fail,
                    Some("Unspeakable")
                ),
                ("shop::shop.tests.Items.test_adds", Pass, None),
                (
                    "shop::shop.tests.Items.test_counts",
                    Fail,
                    Some("AssertionError: 0 != 2")
                ),
                (
                    "shop::shop.tests.Items.test_each",
                    Fail,
                    Some("AssertionError: 2 != 1")
                ),
                ("shop::shop.tests.Items.test_known", Pass, None),
                (
                    "shop::shop.tests.Items.test_later",
                    Skipped,
                    Some("not yet")
                ),
                (
                    "shop::shop.tests.Items.test_skips_one",
                    Skipped,
                    Some("no till")
                ),
            ]
        );
        assert!(!has_pytest(t.path()), "it did not ask for pytest");

        // One that cannot start says why, as the project's own failure.
        write(t.path(), "settings.py", "import nowhere\n");
        let items = py.test(&["py:shop".into()]).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "py:shop");
        let why = items[0].reason.as_deref().unwrap();
        assert!(why.contains("No module named 'nowhere'"), "{why}");
    }

    /// Runners often used make results of their own.
    #[test]
    fn a_django_project_s_own_runner_reports_or_is_a_tool_error() {
        let t = django();
        let settings = fs::read_to_string(t.path().join("settings.py")).unwrap();
        let with = |runner: &str| settings.replace("runner.Own", runner);
        write(
            t.path(),
            "pyproject.toml",
            "[project]\nname = \"shop\"\ndependencies = [\"django\", \"unittest-xml-reporting\"]\n",
        );
        let theirs = with("xmlrunner.extra.djangotestrunner.XMLTestRunner");
        write(t.path(), "settings.py", &theirs);
        write(
            t.path(),
            "shop/tests.py",
            "from django.test import SimpleTestCase\nclass T(SimpleTestCase):\n    \
             def test_a(self): pass\n    def test_b(self): self.fail(\"no\")\n",
        );
        let py = Python::new(t.path());
        let items = py.test(&["py:shop".into()]).unwrap();
        let found: Vec<_> = items.iter().map(|i| (i.name.as_str(), i.outcome)).collect();
        assert_eq!(
            found,
            [
                ("shop::shop.tests.T.test_a", ItemOutcome::Pass),
                ("shop::shop.tests.T.test_b", ItemOutcome::Fail),
            ]
        );

        write(t.path(), "settings.py", &with("runner.Silent"));
        write(
            t.path(),
            "runner.py",
            "from django.test.runner import DiscoverRunner\nclass Silent(DiscoverRunner):\n    \
             def run_tests(self, *args, **kwargs): return 0\n",
        );
        let e = py.test(&["py:shop".into()]).unwrap_err();
        assert!(e.to_string().contains("did not report its tests"), "{e}");
    }

    #[test]
    fn only_a_django_project_without_pytest_is_tested_with_manage_py() {
        let t = django();
        let by_django = || Python::new(t.path()).projects().unwrap()[0].tested_by_django();
        assert!(by_django());
        let manifest = "[project]\nname = \"shop\"\n";
        for uses in [
            "[dependency-groups]\ndev = [\"pytest-django\"]\n",
            "[dependency-groups]\nqa = [\"pytest\"]\n",
            "[tool.uv]\ndev-dependencies = [\"pytest-django\"]\n",
            "[tool.pytest.ini_options]\npythonpath = [\".\"]\n",
        ] {
            write(t.path(), "pyproject.toml", &format!("{manifest}{uses}"));
            assert!(!by_django(), "{uses}");
        }
        write(t.path(), "pyproject.toml", manifest);
        for (file, text) in [("conftest.py", ""), ("setup.cfg", "[tool:pytest]\n")] {
            assert!(by_django());
            write(t.path(), file, text);
            assert!(!by_django(), "{file}");
            fs::remove_file(t.path().join(file)).unwrap();
        }
        write(
            t.path(),
            "manage.py",
            "from flask.cli import main\nmain()\n",
        );
        assert!(!by_django(), "Flask's");
    }

    fn has_pytest(project: &Path) -> bool {
        let python = Python::new(project).projects().unwrap()[0].venv_python();
        let mut cmd = Command::new(python);
        cmd.args(["-c", "import pytest"]).stderr(Stdio::null());
        cmd.status().unwrap().success()
    }

    #[test]
    fn a_test_sees_its_node_dependency_hash() {
        let t = tested();
        let driver = crate::driver::Driver::new(t.path()).with_adapter(Python::new(t.path()));
        let params = spul_protocol::protocol::TestRunParams {
            selection: spul_protocol::protocol::Selection::All,
            filter: Some("py:app".into()),
            ..Default::default()
        };
        // The test's own output is one of the project's inputs, so read
        // the hash before it runs.
        let node = driver.graph().unwrap().node_of("py:app").unwrap().clone();
        driver.test(&params).unwrap();
        let seen = fs::read_to_string(t.path().join("app/hash.txt")).unwrap();
        assert_eq!(seen, node.hash);
    }

    #[test]
    fn an_unchanged_install_is_not_repeated_and_leaves_the_hash_alone() {
        let t = tested();
        let py = Python::new(t.path());
        let before = py.targets().unwrap();
        let items = py.build(&["py:app".into(), "py:base".into()]).unwrap();
        assert!(
            items.iter().all(|i| i.outcome == ItemOutcome::Pass),
            "{items:?}"
        );
        // The environment is not an input.
        assert_eq!(py.targets().unwrap(), before);
        let stamp = t.path().join("app/.venv/spul-installed");
        let first = fs::metadata(&stamp).unwrap().modified().unwrap();
        py.build(&["py:app".into()]).unwrap();
        assert_eq!(fs::metadata(&stamp).unwrap().modified().unwrap(), first);
        // A changed manifest installs again.
        let manifest = t.path().join("app/pyproject.toml");
        let text = fs::read_to_string(&manifest).unwrap();
        fs::write(
            &manifest,
            text.replace("version = \"1\"", "version = \"2\""),
        )
        .unwrap();
        py.build(&["py:app".into()]).unwrap();
        assert_ne!(fs::metadata(&stamp).unwrap().modified().unwrap(), first);
    }

    #[test]
    fn a_failed_install_fails_the_build_and_the_tests() {
        let t = tempfile::tempdir().unwrap();
        write(
            t.path(),
            "pyproject.toml",
            "[project]\nname = \"a\"\ndependencies = [\"spul-no-such-package-anywhere==0.0.0\"]\n",
        );
        let py = Python::new(t.path());
        let built = py.build(&["py:a".into()]).unwrap();
        assert_eq!(built[0].outcome, ItemOutcome::Fail);
        assert!(
            built[0].reason.as_deref().unwrap().contains("pip install"),
            "{built:?}"
        );
        let tested = py.test(&["py:a".into()]).unwrap();
        assert_eq!(tested.len(), 1);
        assert_eq!(tested[0].name, "py:a");
        assert!(tested[0]
            .reason
            .as_deref()
            .unwrap()
            .starts_with("build failed"));
    }

    #[test]
    fn checks_compile_every_project() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "a/pyproject.toml", "[project]\nname = \"a\"\n");
        write(t.path(), "a/ok.py", "x = 1\n");
        write(t.path(), "a/.venv/broken.py", "def (\n");
        write(t.path(), "b/pyproject.toml", "[project]\nname = \"b\"\n");
        write(t.path(), "b/pkg/bad.py", "def f(:\n    pass\n");
        let items = Python::new(t.path())
            .check_targets(&["py:a".into(), "py:b".into()])
            .unwrap();
        let got: Vec<_> = items.iter().map(|i| (i.name.as_str(), i.outcome)).collect();
        assert_eq!(
            got,
            [
                ("check: python compileall a", ItemOutcome::Pass),
                ("check: python compileall b", ItemOutcome::Fail),
            ]
        );
        let why = items[1].reason.as_deref().unwrap();
        assert!(why.contains("SyntaxError"), "{why:?}");
    }

    #[test]
    fn an_unknown_project_is_a_tool_error() {
        let t = repo();
        let py = Python::new(t.path());
        assert!(py.test(&["py:ghost".into()]).is_err());
        assert!(py.build(&["npm:core".into()]).is_err());
    }

    #[test]
    fn a_projects_tests_leave_out_nested_projects() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        write(r, "pyproject.toml", "[project]\nname = \"outer\"\n");
        write(r, "test_outer.py", "def test_outer():\n    pass\n");
        write(r, "inner/pyproject.toml", "[project]\nname = \"inner\"\n");
        write(r, "inner/test_inner.py", "def test_inner():\n    pass\n");
        let items = Python::new(r).test(&["py:outer".into()]).unwrap();
        let names: Vec<_> = items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["outer::test_outer.test_outer"]);
    }

    #[test]
    fn a_folder_that_only_configures_tools_stays_an_input() {
        let t = repo();
        write(t.path(), "libs/core/docs/pyproject.toml", "[tool.x]\n");
        write(t.path(), "libs/core/docs/conf.py", "");
        let core = sorted_targets(t.path()).remove(0);
        let inputs: Vec<_> = core.inputs.iter().map(|p| rel(t.path(), p)).collect();
        assert!(
            inputs.contains(&"libs/core/docs/conf.py".to_string()),
            "{inputs:?}"
        );
        assert!(
            !inputs.iter().any(|i| i.starts_with("libs/core/nested")),
            "{inputs:?}"
        );
    }

    #[test]
    fn checks_leave_out_environments_by_any_name() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "pyproject.toml", "[project]\nname = \"a\"\n");
        write(t.path(), "ok.py", "x = 1\n");
        write(t.path(), "env/pyvenv.cfg", "");
        write(t.path(), "env/lib/broken.py", "def (\n");
        let items = Python::new(t.path())
            .check_targets(&["py:a".into()])
            .unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].outcome, ItemOutcome::Pass, "{items:?}");
    }

    #[test]
    fn a_broken_pyproject_is_reported_not_ignored() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "a/pyproject.toml", "[project\nname = \"a\"\n");
        assert!(Python::new(t.path()).has_projects());
        assert!(Python::new(t.path()).targets().is_err());
    }

    #[test]
    fn a_local_requirement_keeps_its_extras() {
        let t = tempfile::tempdir().unwrap();
        let hatch =
            "[build-system]\nrequires = [\"hatchling\"]\nbuild-backend = \"hatchling.build\"\n";
        write(
            t.path(),
            "lib/pyproject.toml",
            &format!("{hatch}[project]\nname = \"lib\"\n"),
        );
        write(
            t.path(),
            "app/pyproject.toml",
            "[project]\nname = \"app\"\ndependencies = [\"lib[fast]>=1\"]\n",
        );
        let py = Python::new(t.path());
        let projects = py.projects().unwrap();
        let app = find(&projects, "py:app").unwrap();
        let (args, _) = install_args(&projects, app).unwrap();
        let args: Vec<_> = args
            .iter()
            .map(|a| {
                a.to_string_lossy()
                    .replace(&*t.path().to_string_lossy(), "R")
                    .replace('\\', "/")
            })
            .collect();
        assert_eq!(args, ["-e", "R/lib[fast]", "pytest"]);
    }

    #[test]
    fn a_package_cannot_require_a_local_application() {
        let t = tempfile::tempdir().unwrap();
        let hatch =
            "[build-system]\nrequires = [\"hatchling\"]\nbuild-backend = \"hatchling.build\"\n";
        write(
            t.path(),
            "tool/pyproject.toml",
            "[project]\nname = \"tool\"\n",
        );
        write(
            t.path(),
            "lib/pyproject.toml",
            &format!("{hatch}[project]\nname = \"lib\"\ndependencies = [\"tool\"]\n"),
        );
        let py = Python::new(t.path());
        let built = py.build(&["py:lib".into()]).unwrap();
        assert_eq!(built[0].outcome, ItemOutcome::Fail);
        let why = built[0].reason.as_deref().unwrap();
        assert!(
            why.contains("tool") && why.contains("[build-system]"),
            "{why:?}"
        );
    }

    #[test]
    fn an_environment_from_another_interpreter_is_made_again() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "pyproject.toml", "[project]\nname = \"a\"\n");
        let py = Python::new(t.path());
        py.build(&["py:a".into()]).unwrap();
        let cfg = t.path().join(".venv/pyvenv.cfg");
        let text = fs::read_to_string(&cfg).unwrap();
        let old: String = text
            .lines()
            .map(|l| {
                if l.starts_with("version") {
                    "version = 0.0.1"
                } else {
                    l
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(&cfg, old).unwrap();
        let built = py.build(&["py:a".into()]).unwrap();
        assert_eq!(built[0].outcome, ItemOutcome::Pass, "{built:?}");
        assert!(!fs::read_to_string(&cfg).unwrap().contains("0.0.1"));
    }

    /// Being cut off says nothing about the project, and what was half made
    /// is made again.
    #[cfg(unix)]
    #[test]
    fn an_install_that_is_cut_off_is_a_tool_error_and_starts_over() {
        use std::os::unix::fs::PermissionsExt as _;
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "pyproject.toml", "[project]\nname = \"app\"\n");
        // Makes an environment as Python does: pip comes last, and slowly.
        let python = t.path().join("python.sh");
        let script = r#"#!/bin/sh
[ "$1" = --version ] && echo "Python 3.13.1" && exit
mkdir -p "$4/bin" && touch "$4/bin/python"
echo "version = 3.13.1" > "$4/pyvenv.cfg"
touch half-made
sleep 600
"#;
        write(t.path(), "python.sh", script);
        fs::set_permissions(&python, fs::Permissions::from_mode(0o755)).unwrap();
        let mut adapter = Python::new(t.path());
        adapter.python = python.into();
        let commands = Commands::default();
        adapter.run_among(commands.clone());
        let run = std::thread::spawn(move || adapter.test(&["py:app".into()]));
        while !t.path().join("half-made").exists() {
            assert!(!run.is_finished(), "{:?}", run.join());
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        commands.stop();
        let e = run.join().unwrap().unwrap_err();
        assert!(e.to_string().contains("shutting down"), "{e}");
        assert!(!t.path().join(".venv/pyvenv.cfg").exists());
    }
}
