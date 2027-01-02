//! The world's nodes in the build graph, from `spul.toml`'s `[world]`
//! table (see `spec/world.md`).
//!
//! - `world:snapshot:<name>` stands for a snapshot's setup function: its
//!   inputs are the setup module and every module it imports by relative
//!   path, and it depends on the packages it imports by name. Its hash is
//!   the setup hash that [`snapshot_inputs`] folds into the snapshot's key,
//!   so a changed setup function gives a new snapshot id. An imported
//!   workspace package counts as a whole, through its own node: a change
//!   anywhere in it (or in the Node version the npm adapter stamps) gives
//!   new snapshot ids, which is safe but not minimal.
//! - `world:snapshot-check:<name>` stands for its check function, if it has
//!   one, in the same way.
//! - `world:fixture:<name>` stands for a fixture whose response is a file, or
//!   any file of a directory.
//! - `world:table` stands for the `[world]` table itself, so a changed
//!   device, clock, seed or inline fixture changes it.
//!
//! A target whose tests run in the world says so in its `[build]` entry
//! (`world = true`). It then depends on `world:table`, every file fixture,
//! and each snapshot its tests can start from: the default `snapshot`, and
//! the `snapshot` of each override whose `tests` glob can match one of its
//! tests. So a changed setup function reruns exactly the targets that can
//! use it. World nodes are never built or tested themselves.
//!
//! [`snapshot_inputs`]: spul_protocol::world::snapshot_inputs

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use spul_protocol::{
    codes::ErrorCode,
    tool::{ToolError, ToolResult},
    world::{Fault, Fixture, World},
};

use crate::aliases::Aliases;
use crate::npm::{bare, imports, package_of, writes, SOURCE_EXTENSIONS};
use crate::{Target, TargetKind};

/// The id prefix of a snapshot's node.
pub const SNAPSHOT: &str = "world:snapshot:";
/// The id prefix of the node of a snapshot's check.
pub const SNAPSHOT_CHECK: &str = "world:snapshot-check:";
/// The id prefix of the node of a fixture that answers from files.
pub const FIXTURE: &str = "world:fixture:";
/// The id of the `[world]` table's node.
pub const TABLE: &str = "world:table";

/// Whether a target id names a world node.
pub fn is_world(id: &str) -> bool {
    let named = [SNAPSHOT, SNAPSHOT_CHECK, FIXTURE];
    id == TABLE || named.iter().any(|prefix| id.starts_with(prefix))
}

/// The world's nodes, sorted by id. `known` are the adapters' target ids,
/// which a setup module's package imports are matched against (as
/// `npm:<name>`).
pub fn targets(root: &Path, world: &World, known: &BTreeSet<String>) -> ToolResult<Vec<Target>> {
    let snapshots = world.snapshots.clone().unwrap_or_default();
    let named = world.snapshot.iter().chain(
        world
            .overrides
            .iter()
            .flatten()
            .filter_map(|o| o.snapshot.as_ref()),
    );
    for name in named {
        if !snapshots.contains_key(name) {
            return Err(internal(format!(
                "spul.toml: [world] starts tests from snapshot {name}, which [world.snapshots] does not declare"
            )));
        }
    }

    let mut out = Vec::new();
    let functions = snapshots.iter().flat_map(|(name, decl)| {
        let check = decl
            .check
            .iter()
            .map(|check| (SNAPSHOT_CHECK, "check", check));
        let all = [(SNAPSHOT, "setup", &decl.setup)].into_iter().chain(check);
        all.map(move |(prefix, what, function)| (name, prefix, what, function))
    });
    for (name, prefix, what, function) in functions {
        let module = setup_module(function);
        let entry = normalize(&root.join(module));
        if !entry.starts_with(normalize(root)) {
            return Err(internal(format!(
                "spul.toml: the {what} module of snapshot {name}, {module}, is outside the repository"
            )));
        }
        if !entry.is_file() {
            return Err(internal(format!(
                "spul.toml: the {what} module of snapshot {name}, {module}, does not exist"
            )));
        }
        let (inputs, packages) = closure(&normalize(root), [entry]);
        out.push(Target {
            id: format!("{prefix}{name}"),
            kind: TargetKind::Library,
            inputs,
            deps: packages
                .into_iter()
                .map(|p| format!("npm:{p}"))
                .filter(|id| known.contains(id))
                .collect(),
            stamps: vec![format!("{what} {function}")],
        });
    }

    for (name, fixture) in fixtures(world) {
        if let Some(problem) = fixture.response.problem() {
            return Err(internal(format!("spul.toml: fixture {name}: {problem}")));
        }
    }
    for fault in faults(world) {
        if let Some(problem) = fault.problem() {
            return Err(internal(format!("spul.toml: a fault: {problem}")));
        }
    }
    for (name, sources) in fixture_sources(world) {
        let mut inputs = Vec::new();
        let mut deps = Vec::new();
        for source in sources {
            let (Source::File(from) | Source::Directory(from)) = source;
            let path = root.join(from);
            // What is in a package's built dist/, or the dist/ itself, is that package's output:
            // gitignored, so it may not exist yet, and hashed through the
            // package's sources. (`spul ci` and `spul build` build the
            // package before the tests that use the fixture run.)
            if let Some(package) = building_package(root, &path, known) {
                if !deps.contains(&package) {
                    deps.push(package);
                }
                continue;
            }
            match source {
                Source::File(_) if path.is_file() => inputs.push(path),
                Source::Directory(_) if path.is_dir() => {
                    inputs.extend(crate::files::walk_all(&path)?);
                }
                Source::File(file) => {
                    return Err(missing(format!("response file of fixture {name}, {file}")));
                }
                Source::Directory(dir) => {
                    return Err(missing(format!("directory fixture {name} serves, {dir}")));
                }
            }
        }
        out.push(Target {
            id: format!("{FIXTURE}{name}"),
            kind: TargetKind::Library,
            inputs,
            deps,
            stamps: Vec::new(),
        });
    }

    let table = serde_json::to_string(world).map_err(|e| internal(e.to_string()))?;
    out.push(Target {
        id: TABLE.to_string(),
        kind: TargetKind::Library,
        inputs: Vec::new(),
        deps: Vec::new(),
        stamps: vec![format!("world {table}")],
    });
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

/// The world nodes that the tests of `target` can use, sorted. Always
/// includes `world:table`.
pub fn used_by(world: &World, target: &str) -> Vec<String> {
    let mut out = BTreeSet::from([TABLE.to_string()]);
    let snapshot = |name: &String| {
        let decl = world.snapshots.as_ref().and_then(|all| all.get(name));
        let check = decl.is_some_and(|decl| decl.check.is_some());
        let check = check.then(|| format!("{SNAPSHOT_CHECK}{name}"));
        [format!("{SNAPSHOT}{name}")].into_iter().chain(check)
    };
    out.extend(world.snapshot.iter().flat_map(snapshot));
    for o in world.overrides.iter().flatten() {
        if let Some(name) = &o.snapshot {
            if reaches(&o.tests, target) {
                out.extend(snapshot(name));
            }
        }
    }
    let base: BTreeSet<&String> = world.fixtures.iter().flatten().map(|(n, _)| n).collect();
    for (name, _) in fixture_sources(world) {
        // A fixture only an override declares reaches the tests it can
        // match; one in the table reaches every test.
        let reaches = base.contains(name)
            || world.overrides.iter().flatten().any(|o| {
                o.fixtures.as_ref().is_some_and(|f| f.contains_key(name))
                    && reaches(&o.tests, target)
            });
        if reaches {
            out.insert(format!("{FIXTURE}{name}"));
        }
    }
    out.into_iter().collect()
}

/// The known npm target (`npm:<name>`) whose package builds `path`: the
/// nearest package directory above it whose build writes `path`, such as
/// its `dist/`, or a file in it.
pub(crate) fn building_package(
    root: &Path,
    path: &Path,
    known: &BTreeSet<String>,
) -> Option<String> {
    let root = normalize(root);
    let path = normalize(path);
    let above = path.ancestors().skip(1);
    let above = above.take_while(|dir| dir.starts_with(&root));
    // What is built can hold a manifest too, which is no package's.
    let dir = above
        .filter(|dir| dir.join("package.json").is_file())
        .find(|dir| writes(&root, dir, &path))?;
    let text = std::fs::read_to_string(dir.join("package.json")).ok()?;
    let manifest: serde_json::Value =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let name = manifest["name"].as_str().filter(|name| !name.is_empty());
    let name = name.map(str::to_owned).or_else(|| {
        let name = dir.file_name()?;
        Some(name.to_string_lossy().into_owned())
    })?;
    // One of several of its name is called by its place as well.
    let place = dir.strip_prefix(&root).unwrap_or(dir);
    let place = place.to_string_lossy().replace('\\', "/");
    let ids = [format!("npm:{name}@{place}"), format!("npm:{name}")];
    ids.into_iter().find(|id| known.contains(id))
}

/// The fixtures of the table and of its overrides.
fn fixtures(world: &World) -> impl Iterator<Item = (&String, &Fixture)> {
    let overrides = world.overrides.iter().flatten();
    let overridden = overrides.filter_map(|o| o.fixtures.as_ref());
    world.fixtures.iter().chain(overridden).flatten()
}

/// The table's faults, then each override's list, which replaces it.
fn faults(world: &World) -> impl Iterator<Item = &Fault> {
    let overrides = world.overrides.iter().flatten();
    let overridden = overrides.filter_map(|o| o.faults.as_ref());
    world.faults.iter().chain(overridden).flatten()
}

/// Where a fixture's answers come from, relative to `spul.toml`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Source<'a> {
    File(&'a str),
    Directory(&'a str),
}

/// Each fixture answered from files, by name, with every file and directory
/// the table and its overrides give it.
fn fixture_sources(world: &World) -> BTreeMap<&String, BTreeSet<Source<'_>>> {
    let mut out: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
    for (name, f) in fixtures(world) {
        let file = f.response.file.as_deref().map(Source::File);
        let dir = f.response.dir.as_deref().map(Source::Directory);
        if let Some(source) = file.or(dir) {
            out.entry(name).or_default().insert(source);
        }
    }
    out
}

/// The module path of a `setup` declaration, without its `#export`.
pub fn setup_module(setup: &str) -> &str {
    setup.split_once('#').map_or(setup, |(module, _)| module)
}

/// Whether a test of `target` can match an override's `tests` glob. Its
/// tests go by the target's name, with or without its ecosystem's prefix.
pub(crate) fn reaches(tests: &str, target: &str) -> bool {
    let name = target.split_once(':').map_or(target, |(_, name)| name);
    [target, name]
        .iter()
        .any(|t| could_match_prefix(tests, &format!("{t}::")))
}

/// Whether some string that starts with `prefix` matches `glob`, where `*`
/// matches any run of characters and nothing else is special.
pub fn could_match_prefix(glob: &str, prefix: &str) -> bool {
    match glob.split_once('*') {
        // The text before the first `*` must agree with the prefix as far
        // as both go; the `*` can then take whatever the prefix has left.
        Some((literal, _)) => literal.starts_with(prefix) || prefix.starts_with(literal),
        None => glob.starts_with(prefix),
    }
}

/// Every file under `root` the `entries` reach through relative imports and
/// the project's own aliases, themselves included, sorted, with the files that
/// say what those aliases are, and the packages they import by name. Files
/// outside the repository are left out, so no hash depends on where it is
/// checked out.
pub(crate) fn closure(
    root: &Path,
    entries: impl IntoIterator<Item = PathBuf>,
) -> (Vec<PathBuf>, BTreeSet<String>) {
    Modules::new(root).closure(entries)
}

/// The modules under a root, each read once however many closures it is in.
pub(crate) struct Modules {
    root: PathBuf,
    pub(crate) aliases: Aliases,
    known: RefCell<HashMap<PathBuf, Rc<Module>>>,
}

/// What one module imports.
#[derive(Default)]
struct Module {
    /// Files, with those that say what the aliases it uses are.
    files: BTreeSet<PathBuf>,
    packages: BTreeSet<String>,
}

impl Modules {
    pub(crate) fn new(root: &Path) -> Modules {
        Modules {
            root: root.to_path_buf(),
            aliases: Aliases::new(root),
            known: RefCell::default(),
        }
    }

    /// The same as the function of this name.
    pub(crate) fn closure(
        &self,
        entries: impl IntoIterator<Item = PathBuf>,
    ) -> (Vec<PathBuf>, BTreeSet<String>) {
        let mut todo: Vec<PathBuf> = entries.into_iter().map(|e| normalize(&e)).collect();
        let mut seen: HashSet<PathBuf> = todo.iter().cloned().collect();
        let mut packages = BTreeSet::new();
        while let Some(file) = todo.pop() {
            let module = self.module(&file);
            for found in &module.files {
                if !seen.contains(found) {
                    seen.insert(found.clone());
                    todo.push(found.clone());
                }
            }
            packages.extend(module.packages.iter().cloned());
        }
        let mut files: Vec<PathBuf> = seen.into_iter().collect();
        files.sort();
        (files, packages)
    }

    fn module(&self, file: &Path) -> Rc<Module> {
        if let Some(module) = self.known.borrow().get(file) {
            return module.clone();
        }
        let module = Rc::new(self.read(file));
        let mut known = self.known.borrow_mut();
        known.insert(file.to_path_buf(), module.clone());
        module
    }

    fn read(&self, file: &Path) -> Module {
        let mut module = Module::default();
        if !is_source(file) {
            return module;
        }
        let text = std::fs::read_to_string(file).unwrap_or_default();
        let dir = file.parent().unwrap_or(Path::new(""));
        for spec in imports(&text) {
            let spec = bare(&spec);
            let named = self.aliases.paths(dir, spec);
            if let Some(found) = named.iter().find_map(|p| resolve(p)) {
                module.files.insert(found);
                module.files.extend(self.aliases.said_in(dir));
            } else if let Some(name) = package_of(spec) {
                module.packages.insert(name.to_string());
            } else if spec.starts_with('.') {
                let found = resolve(&dir.join(spec));
                module
                    .files
                    .extend(found.filter(|f| f.starts_with(&self.root)));
            }
        }
        module
    }
}

/// The file a relative specifier names: as written, with a source
/// extension added, with TypeScript's `.js` for `.ts` swap, or as a
/// directory's `index`.
pub(crate) fn resolve(path: &Path) -> Option<PathBuf> {
    let path = normalize(path);
    if path.is_file() {
        return Some(path);
    }
    let with = |base: &Path, ext: &str| {
        let mut s = base.as_os_str().to_owned();
        s.push(".");
        s.push(ext);
        PathBuf::from(s)
    };
    let swaps: &[(&str, &[&str])] = &[
        ("js", &["ts", "tsx"]),
        ("jsx", &["tsx"]),
        ("mjs", &["mts"]),
        ("cjs", &["cts"]),
    ];
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        if let Some((_, to)) = swaps.iter().find(|(from, _)| *from == ext) {
            for to in *to {
                let p = path.with_extension(to);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    SOURCE_EXTENSIONS
        .iter()
        .map(|ext| with(&path, ext))
        .chain(
            SOURCE_EXTENSIONS
                .iter()
                .map(|ext| with(&path.join("index"), ext)),
        )
        .find(|p| p.is_file())
}

/// Drops `.` and folds `..` without touching the file system, so a module
/// reached two ways is one file.
pub(crate) fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other),
        }
    }
    out
}

fn is_source(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| SOURCE_EXTENSIONS.contains(&e))
}

/// What a fixture answers with is not there.
fn missing(what: String) -> ToolError {
    ToolError::known(
        ErrorCode::MissingFixture,
        format!("spul.toml: the {what}, does not exist"),
    )
}

fn internal(msg: impl Into<String>) -> ToolError {
    ToolError::Internal(msg.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(root: &Path, path: &str, content: &str) {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn world(toml_text: &str) -> World {
        #[derive(serde::Deserialize)]
        struct Doc {
            world: World,
        }
        toml::from_str::<Doc>(toml_text).unwrap().world
    }

    fn known(ids: &[&str]) -> BTreeSet<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    fn rel(root: &Path, t: &Target) -> Vec<String> {
        t.inputs
            .iter()
            .map(|p| {
                p.strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect()
    }

    #[test]
    fn a_snapshot_node_covers_its_setup_module_and_what_it_imports() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        write(
            root,
            "e2e/snapshots/runs.ts",
            "import { make } from './make.js';\n\
             import { client } from '@spul/client';\n\
             import lodash from 'lodash';\n\
             import * as lib from '../lib';\n\
             export function twoRunsOneFailed() {}\n",
        );
        write(
            root,
            "e2e/snapshots/make.ts",
            "import '../shared/data.json';\n",
        );
        write(root, "e2e/shared/data.json", "{}");
        write(root, "e2e/lib/index.ts", "export const x = 1;\n");
        write(root, "e2e/snapshots/unrelated.ts", "export {};\n");
        let w = world(
            r#"[world.snapshots.two-runs-one-failed]
               setup = "e2e/snapshots/runs.ts#twoRunsOneFailed""#,
        );
        let found = targets(root, &w, &known(&["npm:@spul/client", "npm:@spul/e2e"])).unwrap();
        let snap = found
            .iter()
            .find(|t| t.id == "world:snapshot:two-runs-one-failed")
            .unwrap();
        assert_eq!(
            rel(root, snap),
            [
                "e2e/lib/index.ts",
                "e2e/shared/data.json",
                "e2e/snapshots/make.ts",
                "e2e/snapshots/runs.ts",
            ]
        );
        assert_eq!(snap.deps, ["npm:@spul/client"]);
        assert_eq!(snap.kind, TargetKind::Library);
    }

    #[test]
    fn a_missing_setup_module_is_a_tool_error() {
        let t = tempfile::tempdir().unwrap();
        let w = world(
            r#"[world.snapshots.empty]
               setup = "e2e/snapshots/nothing.ts""#,
        );
        let err = targets(t.path(), &w, &known(&[])).unwrap_err();
        assert!(
            matches!(&err, ToolError::Internal(m) if m.contains("empty") && m.contains("e2e/snapshots/nothing.ts")),
            "{err:?}"
        );
    }

    #[test]
    fn a_setup_module_outside_the_repo_is_a_tool_error() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("repo");
        write(t.path(), "outside.ts", "export {};\n");
        fs::create_dir_all(&root).unwrap();
        let abs = t.path().join("outside.ts");
        for setup in ["../outside.ts".to_string(), abs.display().to_string()] {
            let w = world(&format!("[world.snapshots.out]\nsetup = {setup:?}"));
            let err = targets(&root, &w, &known(&[])).unwrap_err();
            assert!(
                matches!(&err, ToolError::Internal(m) if m.contains("out") && m.contains("outside")),
                "{setup}: {err:?}"
            );
        }
    }

    #[test]
    fn imports_that_leave_the_repo_are_not_hashed() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("repo");
        write(t.path(), "elsewhere.ts", "export {};\n");
        write(&root, "s/a.ts", "import '../../elsewhere';\n");
        let w = world("[world.snapshots.s]\nsetup = \"s/a.ts\"");
        let found = targets(&root, &w, &known(&[])).unwrap();
        let snap = found.iter().find(|t| t.id == "world:snapshot:s").unwrap();
        assert_eq!(rel(&root, snap), ["s/a.ts"]);
    }

    #[test]
    fn an_import_cycle_between_setup_modules_ends() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "s/a.ts", "import './b';\n");
        write(t.path(), "s/b.ts", "import './a';\n");
        let w = world("[world.snapshots.s]\nsetup = \"s/a.ts\"");
        let found = targets(t.path(), &w, &known(&[])).unwrap();
        let snap = found.iter().find(|t| t.id == "world:snapshot:s").unwrap();
        assert_eq!(rel(t.path(), snap), ["s/a.ts", "s/b.ts"]);
    }

    #[test]
    fn file_fixtures_and_the_table_are_nodes() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "fixtures/index.json", "{}");
        write(t.path(), "fixtures/other.json", "[]");
        let w = world(
            r#"[world]
               seed = 3
               [world.fixtures.index]
               match = { url = "http://x/index.json" }
               response = { file = "fixtures/index.json" }
               [world.fixtures.inline]
               match = { url = "http://x/inline" }
               response = { body = "hi" }
               [[world.overrides]]
               tests = "npm:@spul/e2e::*"
               [world.overrides.fixtures.other]
               match = { url = "http://x/other" }
               response = { file = "fixtures/other.json" }"#,
        );
        let found = targets(t.path(), &w, &known(&[])).unwrap();
        let ids: Vec<&str> = found.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(
            ids,
            ["world:fixture:index", "world:fixture:other", "world:table"]
        );
        assert_eq!(rel(t.path(), &found[0]), ["fixtures/index.json"]);
        assert!(found[2].inputs.is_empty());
        assert_eq!(found[2].stamps.len(), 1);
        assert!(
            found[2].stamps[0].contains("\"seed\":3"),
            "{:?}",
            found[2].stamps
        );
    }

    #[test]
    fn a_fixture_file_a_package_builds_depends_on_that_package() {
        let t = tempfile::tempdir().unwrap();
        fs::create_dir_all(t.path().join("view/src")).unwrap();
        fs::write(t.path().join("view/package.json"), r#"{"name":"@x/view"}"#).unwrap();
        let w = world(
            r#"[world.fixtures.page]
               match = { url = "http://x/" }
               response = { file = "view/dist/index.html" }"#,
        );
        // Not built yet, as on a fresh checkout: the package's build makes it.
        let found = targets(t.path(), &w, &known(&["npm:@x/view"])).unwrap();
        let page = found.iter().find(|n| n.id == "world:fixture:page").unwrap();
        assert_eq!(page.deps, vec!["npm:@x/view".to_owned()]);
        assert!(page.inputs.is_empty(), "{:?}", page.inputs);
        // Built, it is still the package's output, hashed through it.
        fs::create_dir_all(t.path().join("view/dist")).unwrap();
        fs::write(t.path().join("view/dist/index.html"), "<p>").unwrap();
        let found = targets(t.path(), &w, &known(&["npm:@x/view"])).unwrap();
        let page = found.iter().find(|n| n.id == "world:fixture:page").unwrap();
        assert_eq!(page.deps, vec!["npm:@x/view".to_owned()]);
        assert!(page.inputs.is_empty(), "{:?}", page.inputs);
    }

    #[test]
    fn a_fixture_directory_is_hashed_whole() {
        let t = tempfile::tempdir().unwrap();
        for file in [
            "index.html",
            "dist/a.js",
            "node_modules/b.js",
            ".well-known/c",
        ] {
            write(t.path(), &format!("site/{file}"), "x");
        }
        let w = world(
            r#"[world.fixtures.site]
               match = { url = "http://x/*" }
               response = { dir = "site" }"#,
        );
        let found = targets(t.path(), &w, &known(&[])).unwrap();
        assert_eq!(found[0].id, "world:fixture:site");
        assert_eq!(
            rel(t.path(), &found[0]),
            [
                "site/.well-known/c",
                "site/dist/a.js",
                "site/index.html",
                "site/node_modules/b.js",
            ]
        );
        assert_eq!(used_by(&w, "npm:x"), ["world:fixture:site", "world:table"]);
    }

    #[cfg(unix)]
    #[test]
    fn what_a_link_in_a_fixture_directory_leads_to_is_hashed_once() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "site/index.html", "x");
        write(t.path(), "shared/logo.svg", "x");
        let link = |to: &str, at: &str| {
            std::os::unix::fs::symlink(t.path().join(to), t.path().join(at)).unwrap();
        };
        link("shared", "site/shared");
        link("site", "shared/back");
        let w = world(
            r#"[world.fixtures.site]
               match = { url = "http://x/*" }
               response = { dir = "site" }"#,
        );
        let found = targets(t.path(), &w, &known(&[])).unwrap();
        assert_eq!(
            rel(t.path(), &found[0]),
            ["site/index.html", "site/shared/logo.svg"]
        );
    }

    #[test]
    fn a_fixture_directory_a_package_builds_depends_on_that_package() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "shop/package.json", r#"{"name":"@x/shop"}"#);
        for dir in ["shop/dist", "shop/dist/", "./shop/dist/client"] {
            let w = world(&format!(
                r#"[world.fixtures.shop]
                   match = {{ url = "http://x/*" }}
                   response = {{ dir = "{dir}", fallback = "index.html" }}"#
            ));
            // Not built yet, and no error.
            let found = targets(t.path(), &w, &known(&["npm:@x/shop"])).unwrap();
            assert_eq!(found[0].deps, ["npm:@x/shop"], "{dir}");
            assert!(found[0].inputs.is_empty(), "{dir}");
        }
    }

    #[test]
    fn a_missing_fixture_directory_is_a_tool_error() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "site", "a file");
        for dir in ["site", "gone"] {
            let w = world(&format!(
                r#"[world.fixtures.shop]
                   match = {{ url = "http://x/*" }}
                   response = {{ dir = "{dir}" }}"#
            ));
            let err = targets(t.path(), &w, &known(&[])).unwrap_err();
            assert!(
                matches!(&err, ToolError::Known { code: ErrorCode::MissingFixture, message: m } if m.contains("shop") && m.contains(dir)),
                "{err:?}"
            );
        }
    }

    #[test]
    fn a_missing_source_file_in_a_package_is_still_a_tool_error() {
        let t = tempfile::tempdir().unwrap();
        fs::create_dir_all(t.path().join("view/src")).unwrap();
        fs::write(t.path().join("view/package.json"), r#"{"name":"@x/view"}"#).unwrap();
        let w = world(
            r#"[world.fixtures.typo]
               match = { url = "http://x/" }
               response = { file = "view/src/indx.json" }"#,
        );
        let err = targets(t.path(), &w, &known(&["npm:@x/view"])).unwrap_err();
        assert!(
            matches!(&err, ToolError::Known { code: ErrorCode::MissingFixture, message: m } if m.contains("indx.json")),
            "{err:?}"
        );
    }

    #[test]
    fn a_missing_fixture_file_is_a_tool_error() {
        let t = tempfile::tempdir().unwrap();
        let w = world(
            r#"[world.fixtures.gone]
               match = { url = "http://x/" }
               response = { file = "fixtures/gone.json" }"#,
        );
        let err = targets(t.path(), &w, &known(&[])).unwrap_err();
        assert!(
            matches!(&err, ToolError::Known { code: ErrorCode::MissingFixture, message: m } if m.contains("gone")),
            "{err:?}"
        );
    }

    #[test]
    fn a_snapshots_check_has_a_node_that_its_tests_use_too() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        write(root, "s/setup.ts", "export {};\n");
        write(root, "s/check.ts", "import './orders.ts';\n");
        write(root, "s/orders.ts", "export {};\n");
        let toml = "[world]\nsnapshot = \"in\"\n[world.snapshots.in]\nsetup = \"s/setup.ts\"\n";
        let w = world(&format!("{toml}check = \"s/check.ts#signedIn\""));
        let found = targets(root, &w, &known(&[])).unwrap();
        let of = |id: &str| rel(root, found.iter().find(|t| t.id == id).unwrap());
        assert_eq!(of("world:snapshot:in"), ["s/setup.ts"]);
        assert_eq!(of("world:snapshot-check:in"), ["s/check.ts", "s/orders.ts"]);
        let checked = "world:snapshot-check:in";
        assert!(is_world(checked));
        assert!(used_by(&w, "npm:app").contains(&checked.to_string()));

        let w = world(&format!("{toml}check = \"s/gone.ts\""));
        let err = targets(root, &w, &known(&[])).unwrap_err().to_string();
        assert!(
            err.contains("check module") && err.contains("s/gone.ts"),
            "{err}"
        );
    }

    #[test]
    fn naming_an_undeclared_snapshot_is_a_tool_error() {
        let t = tempfile::tempdir().unwrap();
        for text in [
            "[world]\nsnapshot = \"ghost\"",
            "[[world.overrides]]\ntests = \"*\"\nsnapshot = \"ghost\"",
        ] {
            let err = targets(t.path(), &world(text), &known(&[])).unwrap_err();
            assert!(
                matches!(&err, ToolError::Internal(m) if m.contains("ghost")),
                "{err:?}"
            );
        }
    }

    #[test]
    fn a_target_uses_the_default_snapshot_and_overrides_that_can_reach_it() {
        let w = world(
            r#"[world]
               snapshot = "base"
               [world.snapshots.base]
               setup = "s/base.ts"
               [world.snapshots.mobile]
               setup = "s/mobile.ts"
               [world.snapshots.unused]
               setup = "s/unused.ts"
               [world.fixtures.f]
               match = { url = "http://x/" }
               response = { file = "f.json" }
               [world.fixtures.inline]
               match = { url = "http://x/i" }
               response = { body = "" }
               [[world.overrides]]
               tests = "npm:@spul/e2e::mobile *"
               snapshot = "mobile""#,
        );
        assert_eq!(
            used_by(&w, "npm:@spul/e2e"),
            [
                "world:fixture:f",
                "world:snapshot:base",
                "world:snapshot:mobile",
                "world:table",
            ]
        );
        assert_eq!(
            used_by(&w, "npm:@spul/client"),
            ["world:fixture:f", "world:snapshot:base", "world:table"]
        );
        assert!(used_by(&World::default(), "npm:@spul/e2e") == ["world:table"]);
    }

    #[test]
    fn an_override_reaches_a_target_by_the_name_its_tests_go_by() {
        let w = world(
            r#"[world.snapshots.mobile]
               setup = "s/mobile.ts"
               [[world.overrides]]
               tests = "@spul/e2e::mobile *"
               snapshot = "mobile""#,
        );
        let mobile = ["world:snapshot:mobile", "world:table"];
        assert_eq!(used_by(&w, "npm:@spul/e2e"), mobile);
        assert_eq!(used_by(&w, "npm:@spul/client"), ["world:table"]);
    }

    #[test]
    fn prefix_matching() {
        assert!(could_match_prefix("*", "npm:a::"));
        assert!(could_match_prefix("npm:a::x*", "npm:a::"));
        assert!(could_match_prefix("npm:a*", "npm:a::"));
        assert!(could_match_prefix("npm:a::exact", "npm:a::"));
        assert!(!could_match_prefix("npm:ab::*", "npm:a::"));
        assert!(!could_match_prefix("npm:a", "npm:a::"));
        assert!(could_match_prefix("*::mobile*", "npm:a::"));
    }

    #[test]
    fn setup_module_drops_the_export() {
        assert_eq!(setup_module("e2e/s.ts#make"), "e2e/s.ts");
        assert_eq!(setup_module("e2e/s.ts"), "e2e/s.ts");
    }

    #[test]
    fn world_ids() {
        assert!(is_world("world:table"));
        assert!(is_world("world:snapshot:x"));
        assert!(is_world("world:fixture:x"));
        assert!(!is_world("npm:world"));
    }
}
