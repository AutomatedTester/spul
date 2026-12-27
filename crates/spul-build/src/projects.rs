//! Where the JavaScript packages of a repository are, and which package
//! manager runs their scripts.
//!
//! - A *project* is what one `npm install` (or pnpm's, or Yarn's) sets up:
//!   the directory with the lockfile. The repository's root is one when it
//!   has a `package.json`, and so is any directory below it with a
//!   `package.json` and a lockfile of its own.
//! - A project that names workspaces, in its `package.json` or in
//!   `pnpm-workspace.yaml`, is those packages, and its own root only when it
//!   lists `.`: a root's `build` script, more often than not, builds the
//!   packages Spul builds itself. Any other project is one package.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::Value;
use spul_protocol::tool::{ToolError, ToolResult};

use crate::components::LOCKFILES;
use crate::files;

/// Directories below the root where no project is looked for: build output,
/// what is installed, and the sample projects tests read.
const NO_PROJECTS: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    "fixtures",
    "__fixtures__",
    "testdata",
];

const PNPM_WORKSPACE: &str = "pnpm-workspace.yaml";

/// What runs a project's scripts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Manager {
    Npm,
    Pnpm,
    Yarn,
}

impl Manager {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Manager::Npm => "npm",
            Manager::Pnpm => "pnpm",
            Manager::Yarn => "yarn",
        }
    }

    /// Its program: on Windows each is a script that starts node.
    pub(crate) fn program(self) -> String {
        let name = self.name();
        if cfg!(windows) {
            format!("{name}.cmd")
        } else {
            name.to_string()
        }
    }

    /// The one a project uses: the one its manifest names, as Corepack reads
    /// it, else the one whose lockfile it has, else npm.
    fn of(dir: &Path, manifest: &Manifest) -> Manager {
        let named = manifest.package_manager.as_deref();
        match named.and_then(|m| m.split('@').next()) {
            Some("npm") => return Manager::Npm,
            Some("pnpm") => return Manager::Pnpm,
            Some("yarn") => return Manager::Yarn,
            _ => {}
        }
        let has = |file: &str| dir.join(file).is_file();
        if has("package-lock.json") || has("npm-shrinkwrap.json") {
            Manager::Npm
        } else if has("pnpm-lock.yaml") || has(PNPM_WORKSPACE) {
            Manager::Pnpm
        } else if has("yarn.lock") {
            Manager::Yarn
        } else {
            Manager::Npm
        }
    }
}

/// A package whose scripts Spul runs.
#[derive(Debug)]
pub(crate) struct Package {
    pub(crate) name: String,
    pub(crate) dir: PathBuf,
    pub(crate) manifest: Manifest,
    /// Why its manifest cannot be read, when it cannot: its scripts cannot run
    /// then, and nothing else is the worse for it.
    pub(crate) unreadable: Option<String>,
    /// The directory of the project it is installed with: its own, unless it
    /// is in a workspace.
    pub(crate) project: PathBuf,
    pub(crate) manager: Manager,
}

impl Package {
    /// The command that installs its project, when the project has a lockfile
    /// to install from and has nothing installed that it needs.
    pub(crate) fn install(&self) -> Option<&'static [&'static str]> {
        let has = |file: &str| self.project.join(file).exists();
        let needs = self.dir != self.project || self.manifest.declared().next().is_some();
        if !needs || has("node_modules") || has(".pnp.cjs") {
            return None;
        }
        match self.manager {
            Manager::Npm => {
                let locked = has("package-lock.json") || has("npm-shrinkwrap.json");
                locked.then_some(&["ci"])
            }
            Manager::Pnpm => has("pnpm-lock.yaml").then_some(&["install", "--frozen-lockfile"]),
            Manager::Yarn => {
                let lock = std::fs::read_to_string(self.project.join("yarn.lock")).ok()?;
                // Yarn 1 and those since call it by different names.
                Some(if lock.contains("__metadata:") {
                    &["install", "--immutable"]
                } else {
                    &["install", "--frozen-lockfile"]
                })
            }
        }
    }
}

/// What Spul reads of a `package.json`. What else is in it, or is not as npm
/// would have it, is not Spul's to judge.
#[derive(Debug, Default)]
pub(crate) struct Manifest {
    pub(crate) name: Option<String>,
    workspaces: Vec<String>,
    package_manager: Option<String>,
    pub(crate) scripts: BTreeMap<String, String>,
    pub(crate) bin: bool,
    /// Every package it asks for, with the version or place.
    declared: Vec<(String, String)>,
}

impl Manifest {
    fn new(read: &Value) -> Manifest {
        let text = |value: &Value| {
            let text = value.as_str().filter(|text| !text.is_empty());
            text.map(str::to_string)
        };
        let table = |key: &str| {
            let entries = read[key].as_object().into_iter().flatten();
            entries.filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
        };
        let workspaces = &read["workspaces"];
        let workspaces = workspaces.as_array().or(workspaces["packages"].as_array());
        Manifest {
            name: text(&read["name"]),
            workspaces: workspaces.into_iter().flatten().filter_map(text).collect(),
            package_manager: text(&read["packageManager"]),
            scripts: table("scripts").collect(),
            bin: !read["bin"].is_null(),
            declared: [
                "dependencies",
                "devDependencies",
                "peerDependencies",
                "optionalDependencies",
            ]
            .into_iter()
            .flat_map(table)
            .collect(),
        }
    }

    /// The packages it declares, each with the version or place it asks for.
    pub(crate) fn declared(&self) -> impl Iterator<Item = (&str, &str)> {
        let declared = self.declared.iter();
        declared.map(|(name, wanted)| (name.as_str(), wanted.as_str()))
    }

    /// The first of the scripts `names` that it has.
    pub(crate) fn script<'n>(&self, names: &[&'n str]) -> Option<&'n str> {
        let mut names = names.iter().copied();
        names.find(|n| self.scripts.contains_key(*n))
    }
}

/// Reads a manifest: `Ok(Err(..))` says why it is none.
fn read_manifest(path: &Path) -> ToolResult<Result<Manifest, String>> {
    let text = std::fs::read_to_string(path).map_err(|e| files::io(path, e))?;
    let read = serde_json::from_str(text.trim_start_matches('\u{feff}'));
    Ok(match read {
        Ok(read) => Ok(Manifest::new(&read)),
        Err(e) => Err(format!("bad {}: {e}", path.display())),
    })
}

/// Whether the manifest at `path` is a template that a generator fills in.
fn is_template(path: &Path) -> bool {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    ["{{", "<%"].iter().any(|open| text.contains(open))
}

/// Whether there is any project at or below `root`. A directory that cannot
/// be read counts, so that its error is reported, not ignored.
pub(crate) fn any(root: &Path) -> bool {
    has_manifest(root) || below(root).map_or(true, |found| !found.is_empty())
}

/// Every package of every project at or below `root`, sorted by directory.
pub(crate) fn packages(root: &Path) -> ToolResult<Vec<Package>> {
    let mut found = at_the_root(root)?;
    let mut projects = below(root)?;
    // The outer ones first: a package of a workspace is not a project of its
    // own, whatever lockfile was left in it.
    projects.sort_by_key(|dir| dir.components().count());
    for dir in projects {
        if !found.iter().any(|p| p.dir == dir) {
            found.extend(project(&dir)?);
        }
    }
    found.sort_by(|a, b| a.dir.cmp(&b.dir));
    // Samples made by one starter often have one name. Those below the root
    // are then called by their place as well.
    let mut called: BTreeMap<String, usize> = BTreeMap::new();
    for p in &found {
        *called.entry(p.name.clone()).or_default() += 1;
    }
    for p in &mut found {
        if called[&p.name] > 1 && p.project != root {
            let place = p.dir.strip_prefix(root).unwrap_or(&p.dir);
            let place = place.to_string_lossy().replace('\\', "/");
            p.name = format!("{}@{place}", p.name);
        }
    }
    let mut seen: BTreeMap<&str, &Path> = BTreeMap::new();
    for p in &found {
        if let Some(other) = seen.insert(&p.name, &p.dir) {
            return Err(internal(format!(
                "two JavaScript packages are called {}: {} and {}",
                p.name,
                other.display(),
                p.dir.display()
            )));
        }
    }
    Ok(found)
}

/// The packages of the project at the repository's root, if there is one.
pub(crate) fn at_the_root(root: &Path) -> ToolResult<Vec<Package>> {
    if has_manifest(root) {
        project(root)
    } else {
        Ok(Vec::new())
    }
}

fn has_manifest(dir: &Path) -> bool {
    dir.join("package.json").is_file()
}

/// The directories below `root` with a manifest and a lockfile.
fn below(root: &Path) -> ToolResult<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut todo = directories(root)?;
    while let Some(dir) = todo.pop() {
        let manifest = dir.join("package.json");
        if has_manifest(&dir)
            && LOCKFILES.iter().any(|l| dir.join(l).is_file())
            && !(is_template(&manifest) && read_manifest(&manifest)?.is_err())
        {
            found.push(dir.clone());
        }
        todo.extend(directories(&dir)?);
    }
    Ok(found)
}

/// The directories in `dir` that can hold a project.
fn directories(dir: &Path) -> ToolResult<Vec<PathBuf>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|e| files::io(dir, e))? {
        let entry = entry.map_err(|e| files::io(dir, e))?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let path = entry.path();
        if entry
            .file_type()
            .map_err(|e| files::io(&path, e))?
            .is_dir()
            && !name.starts_with('.')
            && !NO_PROJECTS.contains(&name.as_ref())
            && !files::SKIP_ALWAYS.contains(&name.as_ref())
            // A Python environment, whatever it is called.
            && !path.join("pyvenv.cfg").is_file()
        {
            out.push(path);
        }
    }
    Ok(out)
}

/// The packages of the project at `dir`.
fn project(dir: &Path) -> ToolResult<Vec<Package>> {
    let read = |at: &Path| -> ToolResult<(Manifest, Option<String>)> {
        Ok(match read_manifest(&at.join("package.json"))? {
            Ok(manifest) => (manifest, None),
            Err(why) => (Manifest::default(), Some(why)),
        })
    };
    let (manifest, unreadable) = read(dir)?;
    let manager = Manager::of(dir, &manifest);
    let package = |at: PathBuf, manifest: Manifest, unreadable| -> ToolResult<Package> {
        Ok(Package {
            // npm calls one with no name by its directory too.
            name: match &manifest.name {
                Some(name) => name.clone(),
                None => directory_name(&at)?,
            },
            dir: at,
            manifest,
            unreadable,
            project: dir.to_path_buf(),
            manager,
        })
    };
    let patterns = workspaces(dir, &manifest, manager)?;
    if patterns.is_empty() {
        return Ok(vec![package(dir.to_path_buf(), manifest, unreadable)?]);
    }
    let mut dirs = BTreeSet::new();
    for pattern in &patterns {
        match pattern.strip_prefix('!') {
            Some(not) => {
                let not = segments(not);
                dirs.retain(|d: &PathBuf| !matches(&not, &below_path(dir, d)));
            }
            None => expand(dir, &segments(pattern), &mut dirs)?,
        }
    }
    let mut out = Vec::new();
    for at in dirs {
        // pnpm looks for none in a package's tests.
        let of_tests = |part: &String| ["test", "tests"].contains(&part.as_str());
        if manager == Manager::Pnpm && below_path(dir, &at).iter().any(of_tests) {
            continue;
        }
        let (manifest, unreadable) = read(&at)?;
        // One that says only what kind its modules are, as builds write, is
        // no package.
        let says_nothing = manifest.name.is_none() && manifest.scripts.is_empty();
        if says_nothing && unreadable.is_none() {
            continue;
        }
        out.push(package(at, manifest, unreadable)?);
    }
    Ok(out)
}

fn directory_name(dir: &Path) -> ToolResult<String> {
    let real = dir.canonicalize().map_err(|e| files::io(dir, e))?;
    let name = real.file_name().map(|n| n.to_string_lossy().into_owned());
    name.ok_or_else(|| {
        internal(format!(
            "{} has no name",
            dir.join("package.json").display()
        ))
    })
}

/// The patterns that say where the packages of the project at `dir` are.
fn workspaces(dir: &Path, manifest: &Manifest, manager: Manager) -> ToolResult<Vec<String>> {
    if manager == Manager::Pnpm {
        let file = dir.join(PNPM_WORKSPACE);
        if file.is_file() {
            let text = std::fs::read_to_string(&file).map_err(|e| files::io(&file, e))?;
            // Many have none: the file also holds pnpm's settings.
            let found = pnpm_packages(&text);
            if !found.is_empty() {
                return Ok(found);
            }
        }
    }
    Ok(manifest.workspaces.clone())
}

/// The `packages` list of a `pnpm-workspace.yaml`, one to a line or in
/// brackets.
fn pnpm_packages(text: &str) -> Vec<String> {
    let mut lines = text.lines().map(uncommented);
    let first = lines.find_map(|l| l.strip_prefix("packages:").map(str::trim));
    let Some(first) = first else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(list) = first.strip_prefix('[') {
        let mut list = list.to_string();
        while !list.contains(']') {
            let Some(more) = lines.next() else { break };
            list.push_str(more);
        }
        let list = list.split(']').next().unwrap_or_default();
        out.extend(list.split(',').map(unquoted));
    } else {
        for line in lines.filter(|l| !l.trim().is_empty()) {
            match line.trim_start().strip_prefix('-') {
                Some(item) => out.push(unquoted(item)),
                None => break,
            }
        }
    }
    out.retain(|p| !p.is_empty());
    out
}

/// A line of YAML without its comment, which starts at a `#` that is first or
/// after a space, and not in quotes.
fn uncommented(line: &str) -> &str {
    let (mut quote, mut before) = (None, ' ');
    for (at, c) in line.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '#' && before.is_whitespace() => return line[..at].trim_end(),
            None => {}
        }
        before = c;
    }
    line.trim_end()
}

fn unquoted(text: &str) -> String {
    text.trim()
        .trim_matches(|c| c == '"' || c == '\'')
        .to_string()
}

fn segments(pattern: &str) -> Vec<String> {
    let parts = pattern.split('/').filter(|s| !s.is_empty() && *s != ".");
    parts.map(str::to_string).collect()
}

/// `path` from `dir`, in its parts.
fn below_path(dir: &Path, path: &Path) -> Vec<String> {
    let rest = path.strip_prefix(dir).unwrap_or(path);
    let parts = rest.components();
    parts
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect()
}

/// Adds the packages at `pattern` from `dir`: a path, whose package has to be
/// there, or one with `*` for any part of a name and `**` for any
/// directories.
fn expand(dir: &Path, pattern: &[String], out: &mut BTreeSet<PathBuf>) -> ToolResult<()> {
    if let Some(odd) = pattern.iter().find(|s| s.contains(['{', '[', '?', '('])) {
        return Err(internal(format!(
            "unsupported workspaces pattern {}: {odd} is more than names, * and **",
            pattern.join("/")
        )));
    }
    let plain = pattern.iter().take_while(|s| !s.contains('*')).count();
    let from = pattern[..plain].iter().fold(dir.to_path_buf(), |d, s| {
        if s == ".." {
            d.parent().map(Path::to_path_buf).unwrap_or(d)
        } else {
            d.join(s)
        }
    });
    if plain == pattern.len() {
        out.insert(from);
        return Ok(());
    }
    if !from.is_dir() {
        return Ok(());
    }
    let pattern = &pattern[plain..];
    let deep = pattern.iter().any(|s| s == "**");
    let mut todo = vec![from.clone()];
    while let Some(at) = todo.pop() {
        let parts = below_path(&from, &at);
        if has_manifest(&at) && matches(pattern, &parts) {
            out.insert(at.clone());
        }
        if !deep && parts.len() >= pattern.len() {
            continue;
        }
        for entry in std::fs::read_dir(&at).map_err(|e| files::io(&at, e))? {
            let path = entry.map_err(|e| files::io(&at, e))?.path();
            // What a package builds can have manifests in it.
            let skipped = |name: &&str| path.ends_with(name);
            if path.is_dir() && ![".git"].iter().chain(files::SKIP_DIRS).any(skipped) {
                // A link could lead back up.
                if !deep || !path.is_symlink() {
                    todo.push(path);
                }
            }
        }
    }
    Ok(())
}

/// Whether the parts of a path are what `pattern` says.
fn matches(pattern: &[String], path: &[String]) -> bool {
    match (pattern.split_first(), path.split_first()) {
        (None, None) => true,
        (Some((p, rest)), _) if p == "**" => {
            matches(rest, path) || (!path.is_empty() && matches(pattern, &path[1..]))
        }
        (Some((p, rest)), Some((name, below))) => named(p, name) && matches(rest, below),
        _ => false,
    }
}

/// Whether `name` is what `pattern` says, where `*` is any text.
fn named(pattern: &str, name: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == name,
        Some((start, rest)) => name.strip_prefix(start).is_some_and(|name| {
            name.char_indices()
                .map(|(at, _)| at)
                .chain([name.len()])
                .any(|at| named(rest, &name[at..]))
        }),
    }
}

fn internal(msg: impl Into<String>) -> ToolError {
    ToolError::Internal(msg.into())
}
