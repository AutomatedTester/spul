//! Harness pages built by a project's own Vite (`spec/components.md`): what
//! such a page is built from, and building it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;
use spul_protocol::tool::{ToolError, ToolResult};

use crate::components::{css_references, extends, LOCKFILES};
use crate::npm::{imports, package_of, SOURCE_EXTENSIONS};
use crate::world::normalize;
use crate::{files, Commands};

/// The names Vite finds its configuration under, in its order.
const CONFIGS: &[&str] = &[
    "vite.config.js",
    "vite.config.mjs",
    "vite.config.ts",
    "vite.config.cjs",
    "vite.config.mts",
    "vite.config.cts",
];

/// The files Vite reads the environment of a production build from.
const ENVIRONMENT: &[&str] = &[
    ".env",
    ".env.local",
    ".env.production",
    ".env.production.local",
];

/// Files that hold a component of a framework, with its script and styles.
const COMPONENTS: &[&str] = &["vue", "svelte"];

const STYLES: &[&str] = &["css", "scss", "sass", "less", "styl", "pcss", "postcss"];

/// What a Vite configuration can import without changing which files a page is
/// built from, other than by the imports in them.
const PLAIN: &[&str] = &[
    "@sveltejs/vite-plugin-svelte",
    "autoprefixer",
    "rollup-plugin-visualizer",
    "vite",
    "vite-plugin-checker",
    "vite-plugin-svgr",
    "vite-plugin-vue-devtools",
    "vite-tsconfig-paths",
    "vitest",
];

/// Node's own modules that a configuration imports, as they may be written.
const BUILTIN: &[&str] = &[
    "child_process",
    "crypto",
    "fs",
    "fs/promises",
    "http",
    "https",
    "module",
    "os",
    "path",
    "process",
    "url",
    "util",
];

/// What shows that a configuration has a plugin of its own that finds or
/// writes modules, or adds to each stylesheet.
const MAKES_CODE: &[&str] = &[
    "resolveId",
    "load(",
    "transform",
    "additionalData",
    "tailwind",
];

/// Where a manifest names the packages its code can import.
const DEPENDENCIES: &[&str] = &[
    "dependencies",
    "devDependencies",
    "peerDependencies",
    "optionalDependencies",
];

/// Whether the package in `dir` is built by Vite: it depends on it, or has a
/// configuration for it.
pub(crate) fn builds(dir: &Path) -> bool {
    CONFIGS.iter().any(|c| dir.join(c).is_file()) || declared(dir).contains("vite")
}

/// The Vite that the package in `package` runs, as `vite <version>`.
pub(crate) fn version(root: &Path, package: &Path) -> String {
    let above = package.ancestors().take_while(|dir| dir.starts_with(root));
    let found = above
        .map(|dir| dir.join("node_modules/vite/package.json"))
        .find_map(|manifest| std::fs::read_to_string(manifest).ok());
    let version = found.and_then(|text| {
        let manifest: serde_json::Value = serde_json::from_str(&text).ok()?;
        Some(manifest["version"].as_str()?.to_owned())
    });
    format!("vite {}", version.as_deref().unwrap_or("not installed"))
}

/// The packages the manifest in `dir` depends on.
fn declared(dir: &Path) -> BTreeSet<String> {
    let text = std::fs::read_to_string(dir.join("package.json")).unwrap_or_default();
    let manifest: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    let tables = DEPENDENCIES.iter().filter_map(|t| manifest[t].as_object());
    tables.flat_map(|t| t.keys().cloned()).collect()
}

/// What a page is built from.
#[derive(Debug, Default)]
pub(crate) struct Reads {
    pub files: BTreeSet<PathBuf>,
    /// Those whose own imports are in here as well.
    followed: BTreeSet<PathBuf>,
    /// The packages its code imports by name.
    pub packages: BTreeSet<String>,
}

/// The files of a package's own directory, `dir`, that say how its code is
/// compiled.
pub(crate) fn settings(dir: &Path) -> ToolResult<Vec<PathBuf>> {
    let mut found = vec![];
    for entry in std::fs::read_dir(dir).map_err(|e| files::io(dir, e))? {
        let path = entry.map_err(|e| files::io(dir, e))?.path();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let settings = name.contains(".config.")
            || (name.starts_with('.') && name.contains("rc"))
            || (name.starts_with("tsconfig") && name.ends_with(".json"))
            || ENVIRONMENT.contains(&&*name);
        if settings && path.is_file() {
            found.push(path);
        }
    }
    Ok(found)
}

/// What Vite reads to build a page from `entries`, all in the repository at
/// `root`, for a component of the package in `package`.
///
/// Aliases, globs and modules that plugins make up are Vite's to resolve, and
/// asking it takes longer than the rest of the graph. So this follows the
/// imports it can resolve as Vite does, with the `paths` a `tsconfig.json`
/// gives an alias. When something in the code names a module it cannot find,
/// or the configuration has a plugin that may bring in files nothing names,
/// all the code of the package counts. So does all of a package of the
/// repository it uses, and of a directory elsewhere in the repository that
/// the configuration names.
pub(crate) fn reads(
    root: &Path,
    package: &Path,
    config: Option<&Path>,
    entries: &[PathBuf],
) -> ToolResult<Reads> {
    let mut reads = Reads::default();
    // What decides how the code is compiled, wherever it is imported from.
    let mut vite: Vec<PathBuf> = config.map(Path::to_path_buf).into_iter().collect();
    let mut others = vec![];
    for path in list(package)? {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if CONFIGS.contains(&&*name) {
            vite.push(path);
        } else if name.contains(".config.")
            || (name.starts_with('.') && name.contains("rc"))
            || (name.starts_with("tsconfig") && name.ends_with(".json"))
        {
            others.push(path);
        }
    }
    let above = || package.ancestors().take_while(|dir| dir.starts_with(root));
    for dir in above() {
        let locks = LOCKFILES.iter().map(|lock| dir.join(lock));
        reads.files.extend(locks.filter(|lock| lock.is_file()));
    }
    // These two are looked for further up as well.
    for dir in above().skip(1) {
        others.extend(list(dir)?.into_iter().filter(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            ["postcss.config.", ".postcssrc", ".browserslistrc"]
                .iter()
                .any(|n| name.starts_with(n))
        }));
    }

    let mut project = Project::of(root, package);
    let mut settings = Reads::default();
    let mut whole = false;
    for file in vite {
        whole |= project.follow(file, &mut settings);
    }
    whole |= settings
        .packages
        .iter()
        .any(|p| !p.starts_with("@vitejs/") && !PLAIN.contains(&&**p));
    // What the rest import is read, but cannot make the whole package count:
    // they often name packages in ways of their own.
    let mut rest = Reads::default();
    for file in others {
        project.follow(file, &mut rest);
    }
    let texts = |files: &BTreeSet<PathBuf>| -> Vec<(PathBuf, String)> {
        let code = files
            .iter()
            .filter(|f| f.extension().is_some_and(|e| e != "json"));
        code.map(|f| (f.clone(), std::fs::read_to_string(f).unwrap_or_default()))
            .collect()
    };
    whole |= texts(&rest.files)
        .iter()
        .any(|(_, text)| text.contains("tailwind"));
    let mut entries = entries.to_vec();
    for (file, text) in texts(&settings.files) {
        whole |= MAKES_CODE.iter().any(|sign| text.contains(sign));
        project.place(&file, &text);
        entries.extend(project.elsewhere(&file, &text)?);
        // Styles that it adds to each stylesheet.
        let text = text.replace("\\\"", "\"");
        for used in style_uses(&text) {
            if let Named::Files(files) = project.find(&package.join("x"), &used, true) {
                entries.extend(files);
            }
        }
    }
    // Served as they are, at the root of the app.
    for public in project.publics.iter().filter(|dir| dir.is_dir()) {
        reads.files.extend(files::walk_all(public)?);
    }
    let env = project
        .roots
        .iter()
        .chain(&project.envs)
        .flat_map(|dir| ENVIRONMENT.iter().map(move |e| dir.join(e)));
    reads.files.extend(env.filter(|file| file.is_file()));

    for entry in entries {
        whole |= project.follow(entry, &mut reads);
    }
    for configured in [settings, rest] {
        reads.files.extend(configured.files);
        reads.packages.extend(configured.packages);
    }
    // It looks through all the code for the names of its classes.
    whole |= reads.packages.contains("tailwindcss");
    if whole {
        for file in files::walk_code(package)? {
            project.follow(file, &mut reads);
        }
    }
    let mut todo: Vec<_> = reads
        .packages
        .iter()
        .map(|name| (package.to_path_buf(), name.clone()))
        .collect();
    let mut seen = BTreeSet::from([package.to_path_buf()]);
    while let Some((from, name)) = todo.pop() {
        let Some(dir) = linked(root, &from, &name) else {
            continue;
        };
        if seen.insert(dir.clone()) {
            for file in files::walk_code(&dir)? {
                project.follow(file, &mut reads);
            }
            todo.extend(declared(&dir).into_iter().map(|name| (dir.clone(), name)));
        }
    }
    Ok(reads)
}

/// Whether a directory is at `path`, which can be any text. Windows says that one
/// is at `src/ `, as it leaves out a space or a dot at the end of a name, but
/// cannot list it.
fn is_listed(path: &Path) -> bool {
    let missing = |e: std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
    path.is_dir() && !std::fs::read_dir(path).is_err_and(missing)
}

/// The files directly in `dir`.
fn list(dir: &Path) -> ToolResult<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|e| files::io(dir, e))? {
        let path = entry.map_err(|e| files::io(dir, e))?.path();
        if path.is_file() {
            found.push(path);
        }
    }
    found.sort();
    Ok(found)
}

/// Where the repository keeps the package that code in `from` imports as
/// `name`, if it is one of its own: package managers link to those.
fn linked(root: &Path, from: &Path, name: &str) -> Option<PathBuf> {
    let above = from.ancestors().take_while(|dir| dir.starts_with(root));
    let installed = above.map(|dir| dir.join("node_modules").join(name));
    let real = installed.filter_map(|dir| dir.canonicalize().ok()).next()?;
    let within = real.strip_prefix(root.canonicalize().ok()?).ok()?;
    let own = !within.iter().any(|part| part == "node_modules");
    own.then(|| root.join(within))
}

/// A specifier, as code or a stylesheet writes it.
enum Named {
    /// Files it is found at.
    Files(Vec<PathBuf>),
    Package(String),
    /// Nothing in the repository's code.
    Elsewhere,
    Unknown,
}

struct Project<'a> {
    root: &'a Path,
    package: &'a Path,
    /// What a path from the root of the app can start at: the package, and
    /// the `root` its configuration gives it.
    roots: Vec<PathBuf>,
    /// The directories served as they are.
    publics: Vec<PathBuf>,
    /// Where else it reads the environment from.
    envs: Vec<PathBuf>,
    aliases: Vec<Alias>,
}

/// One entry of `compilerOptions.paths`: `@/*` and what it stands for.
struct Alias {
    before: String,
    /// What follows the `*`, or `None` when the entry has none.
    after: Option<String>,
    targets: Vec<PathBuf>,
}

impl Project<'_> {
    fn of<'a>(root: &'a Path, package: &'a Path) -> Project<'a> {
        let mut aliases = Vec::new();
        let entries = std::fs::read_dir(package).into_iter().flatten().flatten();
        let mut configs: Vec<_> = entries.map(|e| e.path()).collect();
        configs.sort();
        for path in configs {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if name.starts_with("tsconfig") && name.ends_with(".json") || name == "jsconfig.json" {
                aliases.extend(paths_of(&path));
            }
        }
        Project {
            root,
            package,
            roots: vec![package.to_path_buf()],
            publics: vec![package.join("public")],
            envs: Vec::new(),
            aliases,
        }
    }

    /// Notes the `root`, `publicDir` and `envDir` that a configuration gives,
    /// in place or as a constant of that name.
    fn place(&mut self, file: &Path, text: &str) {
        let dir = file.parent().unwrap_or(self.root).to_path_buf();
        // The others start at the root.
        for setting in ["root", "publicDir", "envDir"] {
            for (at, _) in text.match_indices(setting) {
                let part = |c: char| c.is_alphanumeric() || "_$.".contains(c);
                let value = text[at + setting.len()..].trim_start();
                let value = value
                    .strip_prefix([':', '='])
                    .and_then(|v| v.lines().next());
                let Some(value) = value.filter(|_| !text[..at].ends_with(part)) else {
                    continue;
                };
                for path in paths_in(value).into_iter().take(1) {
                    let mut from = vec![dir.clone()];
                    if setting != "root" {
                        from.extend(self.roots.clone());
                    }
                    let found = from.iter().map(|base| normalize(&base.join(&path)));
                    let found = found.filter(|f| f.starts_with(self.root) && is_listed(f));
                    for found in found.collect::<Vec<_>>() {
                        match setting {
                            "root" => {
                                self.publics.push(found.join("public"));
                                self.roots.push(found);
                            }
                            "publicDir" => self.publics.push(found),
                            _ => self.envs.push(found),
                        }
                    }
                }
            }
        }
    }

    /// The files that a configuration names, and the code in the directories
    /// outside the package that it does, for an alias say. A path in it can
    /// start at its own directory or, by way of a constant, at one above.
    fn elsewhere(&self, file: &Path, text: &str) -> ToolResult<Vec<PathBuf>> {
        let dir = file.parent().unwrap_or(self.root);
        let above = || dir.ancestors().take_while(|dir| dir.starts_with(self.root));
        let mut dirs = BTreeSet::new();
        let mut found = Vec::new();
        for path in text.lines().flat_map(paths_in) {
            for base in above() {
                let named = normalize(&base.join(&path));
                if !named.starts_with(self.root) || named.iter().any(|p| p == "node_modules") {
                    continue;
                }
                let apart = !named.starts_with(self.package) && !self.package.starts_with(&named);
                if apart && is_listed(&named) {
                    dirs.insert(named);
                } else if named.is_file() {
                    found.push(named);
                }
            }
        }
        for dir in dirs {
            found.extend(files::walk_code(&dir)?);
        }
        Ok(found)
    }

    /// Adds `file` and all it reaches to `reads`. Gives whether something in
    /// it names what cannot be found.
    fn follow(&self, file: PathBuf, reads: &mut Reads) -> bool {
        let mut unknown = false;
        let mut todo = vec![file];
        while let Some(file) = todo.pop() {
            let file = normalize(&file);
            if !file.starts_with(self.root) || !reads.followed.insert(file.clone()) {
                continue;
            }
            reads.files.insert(file.clone());
            let extension = file.extension().and_then(|e| e.to_str()).unwrap_or("");
            let component = COMPONENTS.contains(&extension);
            let code = component || SOURCE_EXTENSIONS.contains(&extension);
            let style = component || STYLES.contains(&extension);
            if !code && !style {
                continue;
            }
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            // An Angular component can have its styles in its own module.
            let style = style || (text.contains("@Component") && text.contains("styles"));
            let mut named = Vec::new();
            if code {
                // A component's styles are in here as well.
                let script = text.replace("@import", "@");
                named.extend(imports(&script).iter().map(|s| self.find(&file, s, false)));
                // Which files these are is worked out as they are built.
                unknown |= text.contains("import.meta.glob") || names_by_value(&text);
                // `new URL("mug.png", import.meta.url)` is beside the file.
                let urls = calls(&text, "new URL(").filter_map(|rest| quoted(rest));
                let urls = urls.map(|(url, _)| self.find(&file, &format!("./{url}"), false));
                named.extend(urls.filter(|found| matches!(found, Named::Files(_))));
            }
            if style {
                let (imported, shown): (Vec<_>, Vec<_>) = css_references(&text)
                    .into_iter()
                    .partition(|(_, import)| *import);
                let imported = imported.into_iter().map(|(s, _)| s);
                let imported = imported.chain(style_uses(&text));
                named.extend(imported.map(|s| self.find(&file, &s, true)));
                // One that is not there stays as it is.
                let shown = shown.iter().map(|(s, _)| self.find(&file, s, true));
                named.extend(shown.filter(|found| matches!(found, Named::Files(_))));
            }
            for found in named {
                match found {
                    Named::Files(files) => todo.extend(files),
                    Named::Package(name) => {
                        reads.packages.insert(name);
                    }
                    Named::Elsewhere => {}
                    Named::Unknown => unknown = true,
                }
            }
            // A picture in a template, `new URL("./worker.ts", ...)`, the
            // `url()` of a style: whatever else names a file that is there.
            for literal in literals(&text) {
                if let Named::Files(files) = self.find(&file, literal, false) {
                    todo.extend(files);
                }
            }
        }
        unknown
    }

    /// What `spec` in `file` names.
    fn find(&self, file: &Path, spec: &str, style: bool) -> Named {
        let spec = spec.split(['?', '#']).next().filter(|s| !s.is_empty());
        // `#name`: a package's own `imports`.
        let Some(spec) = spec else {
            return Named::Unknown;
        };
        if spec.starts_with("node:")
            || BUILTIN.contains(&spec)
            || spec.contains("://")
            || spec.starts_with("sass:")
        {
            return Named::Elsewhere;
        }
        let dir = file.parent().unwrap_or(self.root);
        let is = |path: PathBuf| resolve(&path, style);
        let at_root = spec.strip_prefix('/');
        let beside = spec.starts_with('.') || (style && at_root.is_none());
        if let Some(found) = beside.then(|| is(dir.join(spec))).flatten() {
            return Named::Files(vec![found]);
        }
        if let Some(spec) = at_root {
            let mut roots = self.roots.iter().chain(&self.publics);
            return match roots.find_map(|dir| is(dir.join(spec))) {
                Some(found) => Named::Files(vec![found]),
                None => Named::Unknown,
            };
        }
        for alias in &self.aliases {
            let targets = alias.of(spec);
            let found: Vec<_> = targets.iter().cloned().filter_map(is).collect();
            if !found.is_empty() {
                return Named::Files(found);
            }
            // A library as it is built, whose manifest says which file it is.
            let built = targets.iter().filter(|t| t.join("package.json").is_file());
            let built: Vec<_> = built.flat_map(|t| files::walk_all(t)).flatten().collect();
            if !built.is_empty() {
                return Named::Files(built);
            }
        }
        let above = self.package.ancestors();
        let mut above = above.take_while(|dir| dir.starts_with(self.root));
        // Sass writes some with a `~`.
        match package_of(spec.strip_prefix('~').unwrap_or(spec)) {
            Some(name) if above.any(|dir| declared(dir).contains(name)) => {
                Named::Package(name.to_owned())
            }
            _ => Named::Unknown,
        }
    }
}

impl Alias {
    /// The paths that `spec` can stand for.
    fn of(&self, spec: &str) -> Vec<PathBuf> {
        let Some(after) = &self.after else {
            let same = spec == self.before;
            return self.targets.iter().filter(|_| same).cloned().collect();
        };
        let star = spec.strip_prefix(&*self.before);
        let star = star.and_then(|rest| rest.strip_suffix(&**after));
        let Some(star) = star else { return Vec::new() };
        let filled = |t: &PathBuf| PathBuf::from(t.to_string_lossy().replacen('*', star, 1));
        self.targets.iter().map(filled).collect()
    }
}

/// The `compilerOptions.paths` of the `tsconfig.json` at `path`, then those of
/// the files it extends.
fn paths_of(path: &Path) -> Vec<Alias> {
    let mut found = Vec::new();
    let mut todo = vec![path.to_path_buf()];
    let mut seen = BTreeSet::new();
    while let Some(path) = todo.pop() {
        if !seen.insert(path.clone()) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        found.extend(own_paths(&path, &text));
        let base = path.parent().unwrap_or(Path::new(""));
        for extended in extends(&text).into_iter().filter(|e| e.starts_with('.')) {
            todo.push(normalize(&base.join(&extended)));
            todo.push(normalize(&base.join(format!("{extended}.json"))));
        }
    }
    found
}

fn own_paths(path: &Path, text: &str) -> Vec<Alias> {
    let config: serde_json::Value = serde_json::from_str(&plain_json(text)).unwrap_or_default();
    let options = &config["compilerOptions"];
    let base = path.parent().unwrap_or(Path::new(""));
    let base = base.join(options["baseUrl"].as_str().unwrap_or("."));
    let paths = options["paths"].as_object().into_iter().flatten();
    paths
        .map(|(alias, targets)| {
            let (before, after) = match alias.split_once('*') {
                Some((before, after)) => (before, Some(after.to_owned())),
                None => (&**alias, None),
            };
            let targets = targets.as_array().into_iter().flatten();
            Alias {
                before: before.to_owned(),
                after,
                targets: targets
                    .filter_map(|t| Some(base.join(t.as_str()?)))
                    .collect(),
            }
        })
        .collect()
}

/// A `tsconfig.json` without the comments and trailing commas that JSON does
/// not allow.
pub(crate) fn plain_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        match c {
            '\\' if quoted => {
                out.push(c);
                out.extend(chars.next());
                continue;
            }
            '"' => quoted = !quoted,
            '/' if !quoted && chars.peek() == Some(&'/') => {
                while chars.next_if(|c| *c != '\n').is_some() {}
                continue;
            }
            '/' if !quoted && chars.peek() == Some(&'*') => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
                continue;
            }
            ']' | '}' if !quoted && out.trim_end().ends_with(',') => {
                out.truncate(out.trim_end().len() - 1);
            }
            _ => {}
        }
        out.push(c);
    }
    out
}

/// The file `path` names: as written, with an extension that code or a
/// stylesheet may leave out, as a Sass partial, or as a directory's index.
fn resolve(path: &Path, style: bool) -> Option<PathBuf> {
    let path = normalize(path);
    if path.is_file() {
        return Some(path);
    }
    if !style {
        return crate::world::resolve(&path);
    }
    let name = path.file_name()?.to_string_lossy().into_owned();
    let names = [name.clone(), format!("_{name}")];
    let named = names.iter().map(|name| path.with_file_name(name));
    let index = ["index", "_index"].iter().map(|name| path.join(name));
    named
        .chain(index)
        .flat_map(|path| {
            let with = |ext: &&str| PathBuf::from(format!("{}.{ext}", path.display()));
            let mut all = vec![path.clone()];
            all.extend(STYLES.iter().map(with));
            all
        })
        .find(|path| path.is_file())
}

/// What the rules of a stylesheet name that plain CSS has not: `@use` and the
/// like, Less's `@import (reference) "x"`, and Sass's lists, quoted or not.
fn style_uses(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for rule in [
        "@use",
        "@forward",
        "@reference",
        "@require",
        "@plugin",
        "@import",
    ] {
        for rest in calls(text, rule) {
            let mut rest = rest.trim_start();
            if let Some(options) = rest.strip_prefix('(') {
                rest = options.split_once(')').map_or("", |(_, r)| r.trim_start());
            }
            if rule == "@import" && !rest.starts_with(['"', '\'', 'u']) {
                let line = rest.lines().next().unwrap_or("");
                let names = line.trim_end_matches([';', '}']).split(',').map(str::trim);
                out.extend(names.filter(|n| is_bare_path(n)).map(str::to_owned));
                continue;
            }
            while let Some((named, after)) = quoted(rest) {
                out.push(named.to_owned());
                rest = after
                    .trim_start()
                    .strip_prefix(',')
                    .unwrap_or("")
                    .trim_start();
            }
        }
    }
    out
}

fn is_bare_path(name: &str) -> bool {
    let part = |c: char| c.is_alphanumeric() || "/-_.".contains(c);
    !name.is_empty() && name.chars().all(part)
}

/// What follows each `start` in the text.
fn calls<'a>(text: &'a str, start: &'a str) -> impl Iterator<Item = &'a str> {
    text.match_indices(start)
        .map(|(at, _)| &text[at + start.len()..])
}

/// The text between the quotes that `text` starts with, and what follows.
fn quoted(text: &str) -> Option<(&str, &str)> {
    let quote = text.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    text[1..].split_once(quote)
}

/// Whether the code has an `import()` or a `new URL()` of its own files that
/// it puts together as it runs, or as it is built.
fn names_by_value(text: &str) -> bool {
    let whole = |rest: &str| {
        let mut rest = rest.trim_start();
        while let Some(comment) = rest.strip_prefix("/*") {
            rest = comment.split_once("*/").map_or("", |(_, r)| r.trim_start());
        }
        quoted(rest).is_some_and(|(_, after)| after.trim_start().starts_with([',', ')']))
    };
    let own = |rest: &&str| {
        let near: String = rest.chars().take(200).collect();
        near.split(';')
            .next()
            .is_some_and(|call| call.contains("import.meta.url"))
    };
    calls(text, "import(").any(|rest| !whole(rest))
        || calls(text, "new URL(").filter(own).any(|rest| !whole(rest))
}

/// The paths that a line of a configuration names: what is between quotes,
/// joined where only a comma is between two, as `path.resolve` takes them.
/// One that goes on from a value starts after it.
fn paths_in(line: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut joins = false;
    let mut rest = line;
    while let Some(at) = rest.find(['"', '\'', '`']) {
        let quote = &rest[at..=at];
        let Some((path, after)) = rest[at + 1..].split_once(quote) else {
            break;
        };
        joins &= rest[..at].trim() == ",";
        match found.last_mut().filter(|_| joins) {
            Some(last) => *last = format!("{last}/{path}"),
            None => found.push(path.to_owned()),
        }
        joins = true;
        rest = after;
    }
    let after_value = |path: String| {
        let path = path
            .strip_prefix("${")
            .and_then(|p| p.split_once('}'))
            .map_or(&*path, |(_, r)| r);
        path.trim_start_matches('/').to_owned()
    };
    let found = found.into_iter().map(after_value);
    found.filter(|path| !path.is_empty()).collect()
}

/// What is between quotes, or between the brackets of a `url()`, on one line
/// and with a `/` in it. One with a space has to look like a path.
fn literals(text: &str) -> impl Iterator<Item = &str> {
    let parts = text
        .lines()
        .flat_map(|line| line.split(['"', '\'', '`', '(', ')']));
    let is_path = |part: &&str| {
        let known = part.starts_with(['.', '/', '@', '~']) && !part.ends_with(char::is_whitespace);
        part.contains('/') && (known || !part.contains(char::is_whitespace))
    };
    parts.filter(is_path)
}

/// What to build a page from.
pub(crate) struct Order<'a> {
    pub root: &'a Path,
    /// The component's package, which Vite runs in.
    pub package: &'a Path,
    pub config: Option<&'a Path>,
    /// Where Vite writes, which is there and empty.
    pub out: &'a Path,
    /// Where to write the script that builds and what it built. Not in `out`.
    pub scratch: &'a Path,
    /// The directory below `out` for what the page loads, with `/`.
    pub assets: &'a str,
    /// The page's own module.
    pub entry: &'a str,
    /// The files that the entry's specifiers name.
    pub modules: BTreeMap<String, PathBuf>,
    /// The text of those Spul has.
    pub sources: BTreeMap<&'a str, &'a str>,
}

/// What Vite built.
#[derive(Debug, Deserialize)]
pub(crate) struct Built {
    /// The project's `base`, which its code finds what it loads under: a
    /// path, or relative to the code.
    pub base: String,
    /// The entry's file, relative to where Vite wrote.
    pub entry: String,
    /// The stylesheets to load before it.
    pub css: Vec<String>,
}

const BUILD: &str = include_str!("harness/vite.mjs");

/// Builds a page. `Err` is Spul's own failure or a Vite that is not there;
/// `Ok(Err(why))` is the project's.
pub(crate) fn build(commands: &Commands, order: &Order<'_>) -> ToolResult<Result<Built, String>> {
    let internal = |why: String| ToolError::Internal(why);
    // From a file: the workers that Vite starts take over the options of its
    // node, and could not run with a script that is one.
    let script = order.scratch.join("vite.mjs");
    let report = order.scratch.join("vite.json");
    std::fs::write(&script, BUILD).map_err(|e| files::io(&script, e))?;
    let input = serde_json::to_vec(&serde_json::json!({
        "root": order.root,
        "out": order.out,
        "report": report,
        "assets": order.assets,
        "entry": order.entry,
        "modules": order.modules,
        "sources": order.sources,
        "config": order.config,
    }))
    .map_err(|e| internal(e.to_string()))?;
    let mut cmd = Command::new("node");
    cmd.arg(&script)
        .current_dir(order.package)
        // As `vite build` sets it, whatever Spul itself runs under.
        .env_remove("NODE_ENV");
    let what = "node (build a harness page with vite)";
    let done = crate::timing::noted(commands, what, &mut cmd, Some(&input))
        .map_err(|e| internal(format!("cannot run node: {e}")))?;
    let why = String::from_utf8_lossy(&done.stderr).trim().to_owned();
    match done.status.code() {
        Some(0) => {
            let text = std::fs::read_to_string(&report).unwrap_or_default();
            serde_json::from_str(&text)
                .map(Ok)
                .map_err(|e| internal(format!("Vite did not say what it built: {e}: {why}")))
        }
        Some(2) => Ok(Err(why)),
        _ => Err(internal(format!(
            "Vite could not build the harness page: {why}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, files: &[(&str, &str)]) {
        for (path, text) in files {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
    }

    fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        write(
            t.path(),
            &[
                ("package-lock.json", "{}"),
                (
                    "shop/package.json",
                    r#"{"dependencies": {"vue": "3", "@fontsource/inter": "5"}, "devDependencies": {"vite": "8"}}"#,
                ),
                ("shop/vite.config.ts", "import { alias } from './build/alias';"),
                ("shop/build/alias.ts", "export const alias = {};"),
                (
                    "shop/tsconfig.app.json",
                    "{ // Vite's own\n \"compilerOptions\": { \"paths\": { \"@/*\": [\"./src/*\"], }, /* and */ } }",
                ),
                ("shop/public/logo.svg", "<svg/>"),
                ("shop/src/unrelated.ts", "export {};"),
            ],
        );
        write(t.path(), files);
        t
    }

    /// What a page of `shop/src/A.vue` reads, but for what each page does.
    fn read(t: &tempfile::TempDir) -> (Vec<String>, Vec<String>) {
        let root = t.path();
        let entry = [root.join("shop/src/A.vue")];
        let found = reads(root, &root.join("shop"), None, &entry).unwrap();
        let mut files: Vec<_> = found
            .files
            .iter()
            .map(|f| f.strip_prefix(root).unwrap().to_string_lossy())
            .map(|f| f.replace('\\', "/"))
            .collect();
        for always in [
            "package-lock.json",
            "shop/build/alias.ts",
            "shop/public/logo.svg",
            "shop/tsconfig.app.json",
            "shop/vite.config.ts",
        ] {
            assert!(files.iter().any(|f| f == always), "{always}: {files:?}");
            files.retain(|f| f != always);
        }
        (files, found.packages.into_iter().collect())
    }

    #[test]
    fn a_page_reads_what_its_components_name() {
        let t = project(&[
            (
                "shop/src/A.vue",
                "<script setup lang=\"ts\">\nimport { ref } from 'vue';\n\
                 import B from '@/parts/B.vue';\nimport icon from './icon.svg?raw';\n\
                 const w = new Worker(new URL('./w.ts', import.meta.url));\n</script>\n\
                 <template><img src=\"@/assets/mug.png\"><img src=\"/logo.svg\"></template>\n\
                 <style lang=\"scss\">\n@use 'colors' as c;\n@import '@fontsource/inter/400.css';\n</style>",
            ),
            ("shop/src/parts/B.vue", "<style src=\"./b.css\"></style>"),
            ("shop/src/parts/b.css", "a { background: url(../assets/dot.png) }"),
            ("shop/src/icon.svg", ""),
            ("shop/src/w.ts", "import './w2';"),
            ("shop/src/w2.ts", ""),
            ("shop/src/_colors.scss", "@forward 'sass:math';"),
            ("shop/src/assets/mug.png", ""),
            ("shop/src/assets/dot.png", ""),
        ]);
        let (files, packages) = read(&t);
        assert_eq!(
            files,
            [
                "shop/src/A.vue",
                "shop/src/_colors.scss",
                "shop/src/assets/dot.png",
                "shop/src/assets/mug.png",
                "shop/src/icon.svg",
                "shop/src/parts/B.vue",
                "shop/src/parts/b.css",
                "shop/src/w.ts",
                "shop/src/w2.ts",
            ]
        );
        assert_eq!(packages, ["@fontsource/inter", "vue"]);
    }

    /// Whether a page of a component that imports nothing reads `file`.
    fn is_read(files: &[(&str, &str)], file: &str) -> bool {
        let t = project(&[("shop/src/A.vue", "<template/>")]);
        write(t.path(), files);
        read(&t).0.iter().any(|f| f == file)
    }

    #[test]
    fn a_configuration_can_bring_in_files_that_no_code_names() {
        let unrelated = "shop/src/unrelated.ts";
        assert!(!is_read(&[], unrelated));
        for config in [
            "import components from 'unplugin-vue-components/vite';",
            "export default { plugins: [{ name: 'icons', resolveId(id) {} }] };",
            "export default { css: { preprocessorOptions: { scss: { additionalData: x } } } };",
        ] {
            let config = format!("import './build/alias';\n{config}");
            assert!(
                is_read(&[("shop/vite.config.ts", &config)], unrelated),
                "{config}"
            );
        }
        for plain in [
            "import vue from '@vitejs/plugin-vue';",
            "import path from 'path';",
            // What create-vue sets up: it does nothing in a build.
            "import vueDevTools from 'vite-plugin-vue-devtools';",
        ] {
            let config = format!("import './build/alias';\n{plain}");
            let manifest = r#"{"devDependencies": {"vite": "8", "@vitejs/plugin-vue": "6",
                "vite-plugin-vue-devtools": "8"}}"#;
            let files = [
                ("shop/vite.config.ts", &*config),
                ("shop/package.json", manifest),
            ];
            assert!(!is_read(&files, unrelated), "{plain}");
        }
        let tailwind = (
            "postcss.config.mjs",
            "export default { plugins: { tailwindcss: {} } };",
        );
        assert!(is_read(&[tailwind], unrelated) && is_read(&[tailwind], tailwind.0));
    }

    #[test]
    fn a_configuration_can_name_places_outside_the_package() {
        let file = ("shared/ui/tokens.ts", "");
        for alias in [
            "path.resolve(__dirname, '../shared')",
            "path.resolve(__dirname, '..', 'shared/ui')",
            "new URL('../shared/ui', import.meta.url).pathname",
        ] {
            let config = format!("import './build/alias';\nexport default {{ resolve: {{ alias: {{ '#ui': {alias} }} }} }};");
            assert!(
                is_read(&[file, ("shop/vite.config.ts", &config)], file.0),
                "{alias}"
            );
        }
        for alias in [
            "`${__dirname}/../shared/ui`",
            "__dirname + '/../shared/ui'",
            "path.join(repo, 'shared/ui')",
        ] {
            let config = format!("import './build/alias';\nconst ui = {alias};");
            let config = ("shop/vite.config.ts", &*config);
            assert!(is_read(&[file, config], file.0), "{alias}");
            // With what its files import in turn.
            let uses = (file.0, "import '../../theme/teal';");
            let teal = ("theme/teal.ts", "");
            assert!(is_read(&[uses, teal, config], teal.0), "{alias}");
        }
        for (config, file) in [
            ("export default { envDir: '..' };", ".env"),
            (
                "export default { envDir: './env' };",
                "shop/env/.env.production",
            ),
            (
                "const root = resolve(__dirname, 'web'); export default { root };",
                "shop/web/public/a.txt",
            ),
            (
                "const publicDir = 'static'; export default { publicDir };",
                "shop/static/a.txt",
            ),
            ("const version = readFileSync('VERSION');", "shop/VERSION"),
        ] {
            let text = format!("import './build/alias';\n{config}");
            assert!(
                is_read(&[("shop/vite.config.ts", &text), (file, "")], file),
                "{config}"
            );
        }
        let config =
            "import './build/alias';\nexport default { root: 'web', publicDir: '../static' };";
        let config = ("shop/vite.config.ts", config);
        for file in ["shop/static/robots.txt", "shop/web/.env"] {
            assert!(
                is_read(&[config, (file, ""), ("shop/web/index.html", "")], file),
                "{file}"
            );
        }
    }

    /// To Windows `' '` in the root is the root, as it leaves out a space at the
    /// end of a name, but it cannot be listed.
    #[test]
    fn text_that_only_windows_finds_a_directory_for_is_no_path() {
        let files = [("shop/VERSION", ""), ("ui/a.ts", "")];
        for text in [
            "say(names.join(' ')); say('VERSION');",
            "say('...', 'a '); say('VERSION');",
            "export default { publicDir: ' ' }; say('VERSION');",
        ] {
            let text = format!("import './build/alias';\n{}", text.replace("; ", ";\n"));
            let config = ("shop/vite.config.ts", &*text);
            assert!(is_read(&[config, files[0]], "shop/VERSION"), "{text}");
        }
        // One before a real path takes nothing from it.
        for before in [" ", "Loading..."] {
            let text = format!("import './build/alias';\nsay('{before}', '../ui');");
            let config = ("shop/vite.config.ts", &*text);
            assert!(is_read(&[config, files[1]], "ui/a.ts"), "{text}");
        }
    }

    #[test]
    fn a_path_can_come_from_a_configuration_that_another_extends() {
        let t = project(&[
            (
                "tsconfig.base.json",
                r#"{"compilerOptions": {"paths": {"~ui/*": ["./ui/*"]}}}"#,
            ),
            ("shop/tsconfig.json", r#"{"extends": "../tsconfig.base"}"#),
            ("ui/Mug.vue", ""),
            (
                "shop/src/A.vue",
                "<script>import Mug from '~ui/Mug.vue';</script>",
            ),
        ]);
        let (files, _) = read(&t);
        assert!(files.iter().any(|f| f == "ui/Mug.vue"), "{files:?}");
        assert!(
            !files.iter().any(|f| f == "shop/src/unrelated.ts"),
            "{files:?}"
        );
    }

    #[test]
    fn a_style_reads_what_it_names_in_any_way() {
        let t = project(&[
            (
                "shop/src/A.vue",
                "<style lang=\"less\">@import (reference) 'mixins'; a { background: url(dot.png) }</style>",
            ),
            ("shop/src/mixins.less", ""),
            ("shop/src/dot.png", ""),
        ]);
        let found = ["shop/src/A.vue", "shop/src/dot.png", "shop/src/mixins.less"];
        assert_eq!(read(&t).0, found);
    }

    #[test]
    fn code_reads_what_it_names_in_any_way() {
        let t = project(&[
            (
                "shop/src/A.vue",
                "<script>import './a';</script><template><img src=\"./my mug.png\"></template>\n\
                 <style lang=\"scss\">@import 'one', 'two';</style>",
            ),
            (
                "shop/src/a.ts",
                "new URL('b.png', import.meta.url); import './c.sass';",
            ),
            ("shop/src/c.sass", "@import three\n"),
            ("shop/src/b.png", ""),
            ("shop/src/my mug.png", ""),
            ("shop/src/_one.scss", ""),
            ("shop/src/_two.scss", ""),
            ("shop/src/_three.sass", ""),
        ]);
        let found = [
            "A.vue",
            "_one.scss",
            "_three.sass",
            "_two.scss",
            "a.ts",
            "b.png",
            "c.sass",
            "my mug.png",
        ];
        assert_eq!(read(&t).0, found.map(|name| format!("shop/src/{name}")));
    }

    #[test]
    fn with_the_whole_package_comes_what_its_files_import() {
        let t = project(&[
            (
                "shop/src/A.vue",
                "<script>import B from '$lib/B.vue';</script>",
            ),
            (
                "shop/lib/B.vue",
                "<script>import '../../shared/money';</script>",
            ),
            ("shared/money.ts", ""),
        ]);
        let (files, _) = read(&t);
        assert!(files.iter().any(|f| f == "shared/money.ts"), "{files:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_package_of_the_repository_counts_with_those_it_uses() {
        let t = project(&[
            (
                "shop/package.json",
                r#"{"dependencies": {"@acme/ui": "workspace:*", "vite": "8"}}"#,
            ),
            (
                "shop/src/A.vue",
                "<script>import { Mug } from '@acme/ui';</script>",
            ),
            (
                "ui/package.json",
                r#"{"dependencies": {"@acme/colors": "workspace:*"}}"#,
            ),
            ("ui/src/mug.ts", ""),
            ("colors/teal.ts", ""),
            ("node_modules/.pnpm/left/index.js", ""),
        ]);
        let link = |from: &str, to: &str| {
            let from = t.path().join(from);
            std::fs::create_dir_all(from.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(t.path().join(to), from).unwrap();
        };
        link("shop/node_modules/@acme/ui", "ui");
        link("shop/node_modules/vite", "node_modules/.pnpm/left");
        link("ui/node_modules/@acme/colors", "colors");
        let (files, _) = read(&t);
        let found = [
            "colors/teal.ts",
            "shop/src/A.vue",
            "ui/package.json",
            "ui/src/mug.ts",
        ];
        assert_eq!(files, found);
    }

    #[test]
    fn what_only_vite_can_resolve_makes_the_whole_package_count() {
        for code in [
            "import x from '~icons/mug';",
            "import x from 'virtual:pages';",
            "import x from '#shared/x';",
            "import x from './gone';",
            "const all = import.meta.glob('./parts/*.vue');",
            "const one = (n) => import(`./parts/${n}.vue`);",
            "const one = (n) => import(\n  /* @vite-ignore */ './parts/' + n);",
            "const url = new URL(`./img/${n}.png`, import.meta.url);",
        ] {
            let t = project(&[("shop/src/A.vue", &format!("<script>{code}</script>"))]);
            let (files, _) = read(&t);
            assert!(files.iter().any(|f| f == "shop/src/unrelated.ts"), "{code}");
        }
    }

    #[test]
    fn a_package_is_vite_s_by_its_manifest_or_its_configuration() {
        let t = project(&[("lib/package.json", "{}"), ("old/vite.config.mjs", "")]);
        assert!(builds(&t.path().join("shop")));
        assert!(builds(&t.path().join("old")));
        assert!(!builds(&t.path().join("lib")));
    }
}
