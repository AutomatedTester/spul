//! Components a test mounts alone, from `spul.toml`'s `[components]`
//! table (see `spec/components.md`).
//!
//! Each component is a node, `component:<name>`. Its inputs are the
//! component's module, its harness, its css, its test files and every
//! module they import by relative path; it depends on the workspace
//! packages they import by name. The tapes of its tests are inputs too
//! (see [`Components::package_dir`]). So an unchanged component skips its
//! tests, and a change reruns only the tests of the components it reaches.
//!
//! Building the node writes the component's harness page under
//! `target/spul/components/<name>`: a page that loads the css, imports
//! the harness and the component, and waits for Spul to mount. A package
//! that Vite builds has its page built by its own Vite, with its own
//! configuration ([`crate::vite`]), and one in an Angular workspace by that
//! workspace's own Angular build ([`crate::angular`]). Any other is compiled here: with
//! esbuild in the repository's `node_modules`, the harness and the
//! component are bundled by it, so packages, JSX, imported stylesheets
//! and the files they name (pictures, fonts) all load; the node then also
//! hashes the lockfile, the `tsconfig.json` files over its inputs and
//! esbuild's version. Without a bundler each module it reaches is
//! compiled for the browser as an ES module (TypeScript types stripped),
//! and an import the page cannot serve as written (a package, or a
//! specifier only a bundler would resolve) fails the build, naming it.
//! [`Page`] lists what the page serves at which path below [`page_url`],
//! for the engine to answer. When the project a component is in has a
//! lockfile and nothing installed, its packages are installed first.
//!
//! Testing the node builds its page, then runs its test files with node's
//! test runner, with `SPUL_DEP_HASH` set to the node's hash so the runs
//! their sessions record say which inputs they ran on.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use spul_protocol::{
    components::{Bundler, Component, ComponentsConfig, Framework, HarnessKind},
    protocol::{ItemOutcome, RunItem},
    tool::{ToolError, ToolResult},
    world::TapesDecl,
};

use crate::driver::Config;
use crate::npm::{Npm, Reports};
use crate::pick::{covers_too_little, Pick};
use crate::world::{closure, normalize};
use crate::{
    angular, files, junit, vite, workers, BuildAdapter, Commands, Target, TargetKind, Timed,
};

/// The id prefix of a component's node.
pub const PREFIX: &str = "component:";

/// What the harness page is, as a stamp: a change to how pages are
/// written rebuilds them all.
const GENERATOR: &str = "harness page 3";

/// The file in a page's directory that lists what the page serves.
const MANIFEST: &str = "page.json";

/// The file beside it that says what a test run built the page from.
const BUILT_AT: &str = "built-at";

/// The id of the element the harness mounts into.
pub const ROOT_ID: &str = "spul-root";

/// Whether `file`, in a tapes directory at the root of a repository with no
/// `package.json` there, is a tape: only components keep theirs there, and
/// other files can have a directory of that name.
pub fn is_root_tape(file: &Path) -> bool {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let of_component = name.starts_with("component-") || name.starts_with(SNAPSHOT_TAPE);
    of_component && name.ends_with(".json")
}

/// How the names of the tapes that a package's snapshots are built from
/// begin.
const SNAPSHOT_TAPE: &str = "snapshot-";

/// The path, on the app's origin, at which component `name`'s harness
/// page is served.
pub fn page_url(name: &str) -> String {
    format!("/__spul/components/{name}")
}

/// Where component `name`'s harness page is written.
pub fn page_dir(root: &Path, name: &str) -> PathBuf {
    root.join("target")
        .join("spul")
        .join("components")
        .join(name)
}

/// The hash of the component's node that a test run built the page in `dir`
/// at. A page that a build wrote says nothing: only a test run looks
/// whether its inputs changed while it ran.
pub fn built_at(dir: &Path) -> Option<String> {
    std::fs::read_to_string(dir.join(BUILT_AT)).ok()
}

/// What a built harness page serves.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Page {
    /// Each URL path the page serves, with the file that answers it: the
    /// page itself at [`page_url`], and the rest below it, but for the files
    /// that a project built by Vite keeps for the root of its app.
    pub files: BTreeMap<String, Served>,
}

/// One file a harness page serves.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Served {
    /// The file, relative to the page's directory.
    pub file: PathBuf,
    pub content_type: String,
}

impl Page {
    /// The page built in `dir`.
    pub fn read(dir: &Path) -> ToolResult<Page> {
        let path = dir.join(MANIFEST);
        let text = std::fs::read_to_string(&path)
            .map_err(|e| internal(format!("cannot read {}: {e}", path.display())))?;
        serde_json::from_str(&text).map_err(|e| internal(format!("bad {}: {e}", path.display())))
    }

    /// The file that answers a request for `path` (without query or
    /// fragment), if the page serves it. The page itself answers with or
    /// without a trailing slash.
    pub fn lookup(&self, path: &str) -> Option<&Served> {
        self.files
            .get(path)
            .or_else(|| self.files.get(path.strip_suffix('/')?))
    }
}

const HTML: &str = "text/html; charset=utf-8";
const JS: &str = "text/javascript; charset=utf-8";
const CSS: &str = "text/css; charset=utf-8";

/// Builds and tests the components `spul.toml` declares.
#[derive(Debug, Clone)]
pub struct Components {
    root: PathBuf,
    commands: Commands,
    /// Where the package managers are, when not on the `PATH`.
    managers: Option<PathBuf>,
    /// How many test files run at once.
    workers: usize,
    /// How many a run said to run at once instead.
    asked: workers::Asked,
}

impl Components {
    pub fn new(root: impl Into<PathBuf>) -> Components {
        Components {
            root: root.into(),
            commands: Commands::default(),
            managers: None,
            workers: workers::by_default(),
            asked: workers::Asked::default(),
        }
    }

    /// Runs `workers` test files at once, and no fewer than one.
    pub fn with_workers(mut self, workers: usize) -> Components {
        self.workers = workers.max(1);
        self
    }

    /// Takes npm, pnpm and Yarn from `dir` instead of the `PATH`.
    pub fn with_managers_in(mut self, dir: impl Into<PathBuf>) -> Components {
        self.managers = Some(dir.into());
        self
    }

    /// Installs the packages `c` is built with when nothing is installed yet:
    /// its own package's, and for esbuild those of the repository. The
    /// component does not depend on that package's node, which would run its
    /// tests again for any change in the package.
    fn install(&self, c: &Component) -> ToolResult<()> {
        let mut npm = Npm::new(&self.root);
        npm.run_among(self.commands.clone());
        if let Some(dir) = &self.managers {
            npm = npm.with_managers_in(dir);
        }
        if self.bundler(c)? == Bundler::Esbuild {
            npm.install_at(&self.root)?;
        }
        npm.install_at(&self.package_of(c))
    }

    /// The `[components]` table, by name.
    pub fn config(&self) -> ToolResult<BTreeMap<String, Component>> {
        let path = self.root.join("spul.toml");
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
            Err(e) => return Err(internal(format!("cannot read spul.toml: {e}"))),
        };
        let table: toml::Table =
            toml::from_str(&text).map_err(|e| internal(format!("bad spul.toml: {e}")))?;
        let Some(components) = table.get("components") else {
            return Ok(BTreeMap::new());
        };
        let mut only = toml::Table::new();
        only.insert("components".into(), components.clone());
        let config: ComponentsConfig = only
            .try_into()
            .map_err(|e| internal(format!("spul.toml: bad [components] table: {e}")))?;
        let components = config.components.unwrap_or_default();
        for name in components.keys() {
            let valid = name.starts_with(|c: char| c.is_ascii_lowercase())
                && name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
            if !valid {
                return Err(internal(format!(
                    "spul.toml: component name {name:?} must be lowercase letters, digits, - and _, starting with a letter"
                )));
            }
        }
        Ok(components)
    }

    /// The directory that keeps the tapes of component `name`'s tests, in
    /// its tapes directory: that of the npm package its module is in, the
    /// nearest `package.json` at or above it, or else the repository's.
    /// `None` when the table does not name it.
    pub fn package_dir(&self, name: &str) -> ToolResult<Option<PathBuf>> {
        let components = self.config()?;
        Ok(components.get(name).map(|c| self.package_of(c)))
    }

    fn package_of(&self, c: &Component) -> PathBuf {
        let root = normalize(&self.root);
        let module = normalize(&root.join(&c.module));
        let above = module.ancestors().skip(1);
        above
            .take_while(|dir| dir.starts_with(&root))
            .find(|dir| dir.join("package.json").is_file())
            .map_or_else(|| root.clone(), Path::to_path_buf)
    }

    /// The tapes of component `name`'s tests: the files named after it in
    /// each tapes directory `[world]` gives its package, and those of the
    /// package's snapshots.
    fn tapes(&self, name: &str, c: &Component, dirs: &BTreeSet<String>) -> Vec<PathBuf> {
        let package = self.package_of(c);
        // As the test `component:<name>::...` reads as a file name.
        let prefix = format!("component-{name}--");
        let files = |dir: &String| std::fs::read_dir(package.join(dir)).into_iter().flatten();
        dirs.iter()
            .flat_map(files)
            .flatten()
            .filter(|f| {
                let name = f.file_name();
                let name = name.to_string_lossy();
                name.starts_with(&prefix) || name.starts_with(SNAPSHOT_TAPE)
            })
            .map(|f| f.path())
            .collect()
    }

    /// Every tapes directory `[world]` names, for all tests or some. A table
    /// that does not parse names none: the driver says what is wrong with it.
    fn tape_dirs(&self) -> BTreeSet<String> {
        let text = std::fs::read_to_string(self.root.join("spul.toml")).unwrap_or_default();
        let config: Config = toml::from_str(&text).unwrap_or_default();
        let world = config.world.unwrap_or_default();
        let overrides = world.overrides.into_iter().flatten().map(|o| o.tapes);
        let dir = |tapes: Option<TapesDecl>| tapes.and_then(|t| t.dir);
        let most = dir(world.tapes).unwrap_or_else(|| "tapes".into());
        overrides.filter_map(dir).chain([most]).collect()
    }

    fn component(&self, target: &str) -> ToolResult<(String, Component)> {
        let name = target
            .strip_prefix(PREFIX)
            .ok_or_else(|| internal(format!("{target} is not a component target")))?;
        let component = self.config()?.remove(name).ok_or_else(|| {
            internal(format!(
                "spul.toml: [components] declares no component {name}"
            ))
        })?;
        Ok((name.to_string(), component))
    }

    /// The file `path` (from `spul.toml`) names, which must exist inside
    /// the repository.
    fn file(&self, name: &str, key: &str, path: &str) -> ToolResult<PathBuf> {
        let root = normalize(&self.root);
        let file = normalize(&root.join(path));
        if !file.starts_with(&root) {
            return Err(internal(format!(
                "spul.toml: the {key} of component {name}, {path}, is outside the repository"
            )));
        }
        if !file.is_file() {
            return Err(internal(format!(
                "spul.toml: the {key} of component {name}, {path}, does not exist"
            )));
        }
        let real = |p: &Path| std::fs::canonicalize(p).map_err(|e| io(p, e));
        if !real(&file)?.starts_with(real(&root)?) {
            return Err(internal(format!(
                "spul.toml: the {key} of component {name}, {path}, links outside the repository"
            )));
        }
        Ok(file)
    }

    /// Builds component `name`'s harness page. `Err` is the tool's
    /// failure; `Ok(Err(why))` is the component's own: an import the page
    /// cannot serve, or a module node cannot compile. The page keeps `hash`,
    /// its node's in a test run, for [`built_at`].
    fn write_page(
        &self,
        name: &str,
        c: &Component,
        hash: Option<&str>,
    ) -> ToolResult<Result<(), String>> {
        let root = normalize(&self.root);
        let bundler = self.bundler(c)?;
        let parts = Parts {
            module: self.file(name, "module", &c.module)?,
            harness: match c.harness() {
                HarnessKind::Named(framework) => Harness::Spul(framework),
                HarnessKind::Module(path) => Harness::Project(self.file(name, "harness", path)?),
            },
            wrapper: c
                .wrapper
                .as_ref()
                .map(|w| self.file(name, "wrapper", w))
                .transpose()?,
        };
        let css: Vec<PathBuf> = c
            .css
            .iter()
            .flatten()
            .map(|p| self.file(name, "css", p))
            .collect::<ToolResult<_>>()?;

        // Written beside the page and swapped in whole, so a page being
        // served never has half its files.
        let page = page_dir(&self.root, name);
        let parent = page.parent().expect("a page has a parent directory");
        std::fs::create_dir_all(parent)
            .map_err(|e| internal(format!("cannot create {}: {e}", parent.display())))?;
        let dir = parent.join(format!(".{name}.{}.building", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)
            .map_err(|e| internal(format!("cannot create {}: {e}", dir.display())))?;
        let written = match bundler {
            Bundler::Vite => self.write_vite_page(&root, name, c, &parts, &css, &dir),
            Bundler::Angular => self.write_angular_page(&root, name, c, &parts, &css, &dir),
            Bundler::Esbuild => self.write_page_into(&root, name, c, &parts, &css, &dir),
        };
        match written {
            Ok(Ok(())) => {
                if let Some(hash) = hash {
                    write(&dir.join(BUILT_AT), hash.as_bytes())?;
                }
                let old = parent.join(format!(".{name}.{}.old", std::process::id()));
                let _ = std::fs::remove_dir_all(&old);
                let moved = std::fs::rename(&page, &old).is_ok();
                let swapped = std::fs::rename(&dir, &page)
                    .map_err(|e| internal(format!("cannot write {}: {e}", page.display())));
                if moved {
                    let _ = std::fs::remove_dir_all(&old);
                }
                swapped.map(Ok)
            }
            other => {
                let _ = std::fs::remove_dir_all(&dir);
                other
            }
        }
    }

    /// Writes component `name`'s harness page into `dir`.
    fn write_page_into(
        &self,
        root: &Path,
        name: &str,
        c: &Component,
        parts: &Parts,
        css: &[PathBuf],
        dir: &Path,
    ) -> ToolResult<Result<(), String>> {
        let base = page_url(name);
        let url_of = |file: &Path| format!("{base}/{}", encode(&rel(root, file)));
        let mut files = BTreeMap::new();
        let compiled = match compile(&self.commands, root, dir, &base, &self.package_of(c), parts)?
        {
            Ok(compiled) => compiled,
            Err(why) => return Ok(Err(why)),
        };
        // The modules the entry imports, and the stylesheets the bundle
        // made from what they import.
        let (specifiers, bundled_css) = match &compiled {
            Compiled::Bundle { css, .. } => {
                let at = |entry: &str| format!("{base}/{BUNDLE}/{entry}.js");
                let specifiers = Specifiers {
                    harness: at("harness"),
                    module: at("component"),
                    wrapper: parts.wrapper.as_ref().map(|_| at("wrapper")),
                };
                let css = css.iter().map(|r| format!("{base}/{}", encode(r)));
                (specifiers, css.collect())
            }
            // Only a harness of the project's, with no wrapper, gets here.
            Compiled::Modules(_) => {
                let specifiers = Specifiers {
                    harness: parts.harness.file().map(url_of).unwrap_or_default(),
                    module: url_of(&parts.module),
                    wrapper: None,
                };
                (specifiers, Vec::new())
            }
        };
        let (Compiled::Bundle { files: written, .. } | Compiled::Modules(written)) = &compiled;
        for r in written {
            let url = format!("{base}/{}", encode(r));
            // Without a bundler every file written is a module, compiled
            // to JavaScript at its source's path.
            let content_type = match compiled {
                Compiled::Bundle { .. } => content_type(r),
                Compiled::Modules(_) => JS,
            };
            files.insert(
                url,
                Served {
                    file: PathBuf::from(r),
                    content_type: content_type.into(),
                },
            );
        }
        for file in css {
            let r = rel(root, file);
            let to = dir.join(&r);
            write(&to, &std::fs::read(file).map_err(|e| io(file, e))?)?;
            files.insert(
                url_of(file),
                Served {
                    file: PathBuf::from(&r),
                    content_type: CSS.into(),
                },
            );
        }

        let entry = entry(root, name, c, &parts.module, &specifiers);
        let entry_file = PathBuf::from("__spul").join("mount.js");
        write(&dir.join(&entry_file), entry.as_bytes())?;
        files.insert(
            format!("{base}/__spul/mount.js"),
            Served {
                file: entry_file,
                content_type: JS.into(),
            },
        );

        // The declared stylesheets first, then what the modules import.
        let links: Vec<String> = css.iter().map(|f| url_of(f)).chain(bundled_css).collect();
        let mount = format!("{base}/__spul/mount.js");
        write_html(name, &links, &mount, dir, &mut files)?;
        write_manifest(files, dir)?;
        Ok(Ok(()))
    }

    /// Writes component `name`'s harness page into `dir`, built by its
    /// package's own Vite.
    fn write_vite_page(
        &self,
        root: &Path,
        name: &str,
        c: &Component,
        parts: &Parts,
        css: &[PathBuf],
        dir: &Path,
    ) -> ToolResult<Result<(), String>> {
        let package = self.package_of(c);
        let config = c.config.as_ref().map(|f| self.file(name, "config", f));
        let config = config.transpose()?;
        let mut modules = BTreeMap::from([("spul:component".to_owned(), parts.module.clone())]);
        let mut sources = BTreeMap::new();
        let harness = "spul:harness.js".to_owned();
        match &parts.harness {
            Harness::Project(file) => {
                modules.insert(harness.clone(), file.clone());
            }
            Harness::Spul(framework) => sources.extend(harness_sources(*framework)),
        }
        let wrapper = parts.wrapper.as_ref().map(|file| {
            let specifier = "spul:wrapper".to_owned();
            modules.insert(specifier.clone(), file.clone());
            specifier
        });
        // The declared stylesheets come before all that the modules import.
        let mut code = String::new();
        for (n, file) in css.iter().enumerate() {
            let specifier = format!("spul:css{n}");
            code.push_str(&format!("import \"{specifier}\";\n"));
            modules.insert(specifier, file.clone());
        }
        let specifiers = Specifiers {
            harness,
            module: "spul:component".into(),
            wrapper,
        };
        code.push_str(&entry(root, name, c, &parts.module, &specifiers));

        // Apart from what Spul writes: the project names files here too.
        let site = dir.join("site");
        std::fs::create_dir_all(&site)
            .map_err(|e| internal(format!("cannot create {}: {e}", site.display())))?;
        let assets = page_url(name);
        let order = vite::Order {
            scratch: dir,
            root,
            package: &package,
            config: config.as_deref(),
            out: &site,
            assets: assets.trim_start_matches('/'),
            entry: &code,
            modules,
            sources,
        };
        let built = match vite::build(&self.commands, &order)? {
            Ok(built) => built,
            Err(why) => return Ok(Err(why)),
        };
        let base = at_root(&built.base);
        let url_of = |file: &str| format!("{}/{}", base.trim_end_matches('/'), encode(file));
        let mut files = BTreeMap::new();
        for file in files::walk_all(&site)? {
            let served = rel(&site, &file);
            files.insert(
                url_of(&served),
                Served {
                    file: Path::new("site").join(&served),
                    content_type: content_type(&served).into(),
                },
            );
        }
        let links: Vec<String> = built.css.iter().map(|f| url_of(f)).collect();
        write_html(name, &links, &url_of(&built.entry), dir, &mut files)?;
        write_manifest(files, dir)?;
        Ok(Ok(()))
    }

    /// Writes component `name`'s harness page into `dir`, built by its
    /// workspace's own Angular build.
    fn write_angular_page(
        &self,
        root: &Path,
        name: &str,
        c: &Component,
        parts: &Parts,
        css: &[PathBuf],
        dir: &Path,
    ) -> ToolResult<Result<(), String>> {
        let project = self.angular_project(name, c, &parts.module)?;
        let mut modules = BTreeMap::from([("spul:component".to_owned(), parts.module.clone())]);
        let mut sources = BTreeMap::new();
        let harness = "spul:harness.js".to_owned();
        match &parts.harness {
            Harness::Project(file) => {
                modules.insert(harness.clone(), file.clone());
            }
            Harness::Spul(framework) => sources.extend(harness_sources(*framework)),
        }
        let wrapper = parts.wrapper.as_ref().map(|file| {
            let specifier = "spul:wrapper".to_owned();
            modules.insert(specifier.clone(), file.clone());
            specifier
        });
        let specifiers = Specifiers {
            harness,
            module: "spul:component".into(),
            wrapper,
        };
        let code = entry(root, name, c, &parts.module, &specifiers);
        // The build adds its scripts and stylesheets to it.
        let page = dir.join("page.html");
        write(&page, html(name, "").as_bytes())?;
        let own = page_url(name);
        let order = angular::Order {
            root,
            project: &project,
            page: &page,
            out: dir,
            assets: &own,
            entry: &code,
            modules,
            sources,
            css,
        };
        let built = match angular::build(&self.commands, &order)? {
            Ok(built) => built,
            Err(why) => return Ok(Err(why)),
        };
        let site = dir.join("site");
        let base = at_root(&built.base).trim_end_matches('/');
        let mut files = BTreeMap::new();
        for file in files::walk_all(&site)? {
            let served = rel(&site, &file);
            let url = if served == "index.html" {
                own.clone()
            } else if built.code.contains(&served) {
                format!("{own}/{}", encode(&served))
            } else {
                format!("{base}/{}", encode(&served))
            };
            let answer = Served {
                file: Path::new("site").join(&served),
                content_type: content_type(&served).into(),
            };
            if built.later.contains(&served) {
                files.insert(format!("{base}/{}", encode(&served)), answer.clone());
            }
            files.insert(url, answer);
        }
        write_manifest(files, dir)?;
        Ok(Ok(()))
    }

    /// The Angular project that component `name` is in.
    fn angular_project(
        &self,
        name: &str,
        c: &Component,
        module: &Path,
    ) -> ToolResult<angular::Project> {
        let root = normalize(&self.root);
        let file = match &c.config {
            Some(config) => self.file(name, "config", config)?,
            None => angular::workspace(&root, &self.package_of(c)).ok_or_else(|| {
                internal(format!(
                    "spul.toml: there is no angular.json over component {name}, {}",
                    c.module
                ))
            })?,
        };
        angular::Project::of(&root, &file, module)
    }

    /// What builds component `c`'s page.
    fn bundler(&self, c: &Component) -> ToolResult<Bundler> {
        let package = self.package_of(c);
        let bundler = c.bundler.unwrap_or_else(|| {
            if package.join("angular.json").is_file() {
                Bundler::Angular
            } else if vite::builds(&package) {
                Bundler::Vite
            } else if matches!(c.harness(), HarnessKind::Named(Framework::Angular)) {
                // A library's package, in a workspace's `projects`.
                Bundler::Angular
            } else {
                Bundler::Esbuild
            }
        });
        if c.wrapper.is_some() && matches!(c.harness(), HarnessKind::Module(_)) {
            return Err(internal(format!(
                "spul.toml: a component mounted by {} cannot have a wrapper: its harness can wrap it",
                c.harness
            )));
        }
        match bundler {
            Bundler::Esbuild if c.config.is_some() => Err(internal(format!(
                "spul.toml: esbuild reads no configuration, so the component in {} cannot have a config",
                c.module
            ))),
            _ => Ok(bundler),
        }
    }

    /// Runs component `name`'s test files, if it has any: `at_once` of them at
    /// a time.
    fn run_tests(
        &self,
        target: &str,
        c: &Component,
        dep_hash: Option<&str>,
        at_once: usize,
        pick: Option<&Pick>,
    ) -> ToolResult<Vec<RunItem>> {
        let root = normalize(&self.root);
        let mut tests = c.tests.clone().unwrap_or_default();
        tests.retain(|t| pick.map_or(true, |p| p.keeps_file(&normalize(&root.join(t)))));
        if tests.is_empty() {
            return Ok(Vec::new());
        }
        let name = target.strip_prefix(PREFIX).unwrap_or(target);
        for t in &tests {
            self.file(name, "test", t)?;
        }
        let reports = Reports::new()?;
        let mut cmd = Command::new("node");
        cmd.arg("--test");
        // A test that another makes runs only if that one does, so each name's
        // outermost suite or test is asked for.
        let pattern = pick.and_then(|p| p.outermost(target).or_else(|| p.pattern(target)));
        if let Some(pattern) = pattern {
            cmd.arg(format!("--test-name-pattern=/{pattern}/"));
        }
        cmd.arg(format!("--test-reporter={}", reports.reporter_url()))
            .arg("--test-reporter-destination=stdout")
            .arg(format!("--test-concurrency={at_once}"))
            .args(&tests)
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .env(crate::npm::PACKAGE, target)
            .env_remove("SPUL_DEP_HASH");
        if let Some(hash) = dep_hash {
            cmd.env("SPUL_DEP_HASH", hash);
        }
        let out = crate::timing::output(&self.commands, "node", &mut cmd, None)
            .map_err(|e| internal(format!("cannot run node: {e}")))?;
        let mut found = Vec::new();
        for xml in reports.read() {
            found.extend(junit::parse_named(&xml, |case| {
                let mut parts = case.suites.to_vec();
                parts.push(case.name);
                format!("{target}::{}", parts.join(" > "))
            })?);
        }
        if let Some(pick) = pick {
            // One that is not picked can have run too, and failed.
            let told = found.iter().any(|i| i.outcome == ItemOutcome::Fail);
            found.retain(|i| pick.keeps(i, &root));
            if !out.status.success() && !told && !covers_too_little(&out) {
                found.push(item(target, ItemOutcome::Fail, Some(failure(&out))));
            }
        } else if found.is_empty() {
            found.push(if out.status.success() {
                item(target, ItemOutcome::Pass, None)
            } else {
                item(target, ItemOutcome::Fail, Some(failure(&out)))
            });
        } else if !out.status.success() && found.iter().all(|i| i.outcome != ItemOutcome::Fail) {
            found.push(item(target, ItemOutcome::Fail, Some(failure(&out))));
        }
        found.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(found)
    }

    /// Has the page of `target` built for its tests to mount, and gives the
    /// component: `None` if it has no tests, and what to report if there is
    /// nothing to mount.
    fn prepared(
        &self,
        target: &str,
        dep_hash: Option<&str>,
    ) -> ToolResult<Option<Result<Component, RunItem>>> {
        let (name, c) = self.component(target)?;
        if !c.tests.as_ref().is_some_and(|t| !t.is_empty()) {
            return Ok(None);
        }
        let failed = |outcome, why| Ok(Some(Err(item(target, outcome, Some(why)))));
        if let Err(e) = self.install(&c) {
            return failed(ItemOutcome::ToolError, e.to_string());
        }
        if let Err(why) = self.write_page(&name, &c, dep_hash)? {
            let why = format!("the harness page did not build: {why}");
            return failed(ItemOutcome::Fail, why);
        }
        Ok(Some(Ok(c)))
    }

    /// Builds the pages one after the other, as they can share what they are
    /// built from, and then runs the tests side by side. Each node's time is
    /// that of its own page and tests.
    fn test_all(&self, nodes: &[(&[String], Option<&str>)], pick: Option<&Pick>) -> Vec<Timed> {
        let (mut pages, mut mounted) = (Vec::new(), 0);
        for (targets, hash) in nodes {
            let start = Instant::now();
            let prepared = targets
                .iter()
                .filter_map(|t| Some(self.prepared(t, *hash).transpose()?.map(|c| (t, c))))
                .collect::<ToolResult<Vec<_>>>();
            let any = |all: &Vec<(_, Result<_, _>)>| all.iter().any(|(_, c)| c.is_ok());
            mounted += usize::from(prepared.as_ref().is_ok_and(any));
            pages.push((prepared, start.elapsed()));
        }
        let workers = self.asked.get().map_or(self.workers, |n| n.get());
        // What is left of them when each component has one goes to its files.
        let at_once = workers / mounted.clamp(1, workers);
        workers::side_by_side(workers, pages.len(), |i| {
            let (prepared, building) = &pages[i];
            let start = Instant::now();
            let ran = prepared.as_ref().map_err(Clone::clone).and_then(|all| {
                let mut items = Vec::new();
                for (target, c) in all {
                    match c {
                        Ok(c) => {
                            items.extend(self.run_tests(target, c, nodes[i].1, at_once, pick)?)
                        }
                        Err(why) => items.push(why.clone()),
                    }
                }
                Ok(items)
            });
            (ran, Some(*building + start.elapsed()))
        })
    }
}

impl BuildAdapter for Components {
    fn name(&self) -> &str {
        "components"
    }

    fn run_among(&mut self, commands: Commands) {
        self.commands = commands;
    }

    fn set_workers(&self, workers: Option<NonZeroUsize>) {
        self.asked.set(workers);
    }

    fn targets(&self) -> ToolResult<Vec<Target>> {
        let components = self.config()?;
        if components.is_empty() {
            return Ok(Vec::new());
        }
        let root = normalize(&self.root);
        // The packages the repository keeps, which are nodes of their own.
        let own = Npm::new(&self.root).package_names()?;
        let mut node = Command::new("node");
        node.arg("--version").current_dir(&self.root);
        let node = crate::timing::noted(&self.commands, "node --version", &mut node, None)
            .map_err(|e| internal(format!("cannot run node: {e}")))?;
        let node = format!("node {}", String::from_utf8_lossy(&node.stdout).trim());
        let esbuild = bundler(&root);
        let tape_dirs = self.tape_dirs();
        let mut out = Vec::new();
        for (name, c) in &components {
            let by = self.bundler(c)?;
            let package = self.package_of(c);
            let mut inputs = BTreeSet::new();
            let mut packages = BTreeSet::new();
            let mut built = vec![self.file(name, "module", &c.module)?];
            if let HarnessKind::Module(path) = c.harness() {
                built.push(self.file(name, "harness", path)?);
            }
            if let Some(wrapper) = &c.wrapper {
                built.push(self.file(name, "wrapper", wrapper)?);
            }
            let mut css = Vec::new();
            for file in c.css.iter().flatten() {
                css.push(self.file(name, "css", file)?);
            }
            // The tests run in node, whatever builds the page.
            let mut in_node = Vec::new();
            for t in c.tests.iter().flatten() {
                in_node.push(self.file(name, "test", t)?);
            }
            let mut stamp = None;
            if by != Bundler::Esbuild {
                let read = if by == Bundler::Angular {
                    let project = self.angular_project(name, c, &built[0])?;
                    stamp = Some(angular::version(&root, &project));
                    built.extend(css);
                    angular::reads(&root, &project, &built)?
                } else {
                    let config = c.config.as_ref().map(|f| self.file(name, "config", f));
                    stamp = Some(vite::version(&root, &package));
                    built.extend(css);
                    vite::reads(&root, &package, config.transpose()?.as_deref(), &built)?
                };
                packages.extend(read.packages);
                let (over, _) = read_by_esbuild(&root, &read.files);
                inputs.extend(read.files);
                inputs.extend(over);
            } else {
                in_node.extend(built);
                inputs.extend(css);
            }
            for entry in in_node {
                let (files, imported) = closure(&root, [entry]);
                inputs.extend(files);
                packages.extend(imported);
            }
            if esbuild.is_some() && by == Bundler::Esbuild {
                // What the bundle depends on beyond the modules it reaches:
                // what stylesheets name, how JSX compiles, and which
                // versions of packages it takes.
                let (read, names_packages) = read_by_esbuild(&root, &inputs);
                inputs.extend(read);
                if names_packages || !packages.is_empty() {
                    inputs.extend(
                        LOCKFILES
                            .iter()
                            .map(|l| root.join(l))
                            .filter(|l| l.is_file()),
                    );
                }
            }
            inputs.extend(self.tapes(name, c, &tape_dirs));
            let mut deps = Vec::new();
            for package in packages {
                // Only the workspace's own packages are nodes; a repo
                // without an npm workspace has none.
                if own.contains(&package) {
                    deps.push(format!("npm:{package}"));
                }
            }
            let decl = serde_json::to_string(c).map_err(|e| internal(e.to_string()))?;
            out.push(Target {
                id: format!("{PREFIX}{name}"),
                kind: if c.tests.as_ref().is_some_and(|t| !t.is_empty()) {
                    TargetKind::Test
                } else {
                    TargetKind::Library
                },
                inputs: inputs.into_iter().collect(),
                deps,
                stamps: vec![
                    format!("component {decl}"),
                    GENERATOR.to_string(),
                    node.clone(),
                    stamp
                        .or_else(|| esbuild.clone())
                        .unwrap_or_else(|| "no bundler".into()),
                ],
            });
        }
        Ok(out)
    }

    fn build(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        targets
            .iter()
            .map(|t| {
                let (name, c) = self.component(t)?;
                if let Err(e) = self.install(&c) {
                    return Ok(item(t, ItemOutcome::ToolError, Some(e.to_string())));
                }
                Ok(match self.write_page(&name, &c, None)? {
                    Ok(()) => item(t, ItemOutcome::Pass, None),
                    Err(why) => item(t, ItemOutcome::Fail, Some(why)),
                })
            })
            .collect()
    }

    fn test(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        let mut ran = self.test_all(&[(targets, None)], None);
        ran.remove(0).0
    }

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
        let hashes = hashes.iter().map(|hash| Some(*hash));
        let nodes: Vec<_> = nodes.iter().copied().zip(hashes).collect();
        self.test_all(&nodes, None)
    }

    /// Each component's test files, which can be among those of a package.
    fn places(&self) -> ToolResult<Vec<(String, PathBuf)>> {
        let root = normalize(&self.root);
        let config = self.config()?;
        let tests = config.iter().flat_map(|(name, c)| {
            let files = c.tests.iter().flatten();
            files.map(move |t| (format!("{PREFIX}{name}"), t))
        });
        Ok(tests
            .map(|(id, t)| (id, normalize(&root.join(t))))
            .collect())
    }

    fn test_picked(&self, targets: &[String], hash: &str, pick: &Pick) -> ToolResult<Vec<RunItem>> {
        let mut ran = self.test_all(&[(targets, Some(hash))], Some(pick));
        ran.remove(0).0
    }
}

/// A component's own files.
struct Parts {
    module: PathBuf,
    harness: Harness,
    wrapper: Option<PathBuf>,
}

/// What mounts a component.
enum Harness {
    /// One Spul has.
    Spul(Framework),
    /// A module of the project's.
    Project(PathBuf),
}

impl Harness {
    fn file(&self) -> Option<&Path> {
        match self {
            Harness::Project(file) => Some(file),
            Harness::Spul(_) => None,
        }
    }
}

/// The modules of the harness Spul has for `framework`, by the names they are
/// imported under: the first is the harness.
fn harness_sources(framework: Framework) -> Vec<(&'static str, &'static str)> {
    const HARNESS: &str = "spul:harness.js";
    match framework {
        Framework::React => vec![(HARNESS, include_str!("harness/react.js"))],
        Framework::Vue => vec![(HARNESS, include_str!("harness/vue.js"))],
        Framework::Svelte => vec![
            (HARNESS, include_str!("harness/svelte.js")),
            (
                "spul:harness.svelte",
                include_str!("harness/harness.svelte"),
            ),
        ],
        Framework::Angular => vec![(HARNESS, include_str!("harness/angular.js"))],
    }
}

/// How the page's own module names the modules it loads.
struct Specifiers {
    harness: String,
    module: String,
    wrapper: Option<String>,
}

/// The page's own module, which mounts component `name` when Spul asks.
fn entry(root: &Path, name: &str, c: &Component, module: &Path, specifiers: &Specifiers) -> String {
    let quote = |s: &str| serde_json::to_string(s).expect("a string serializes");
    let import = |s: &String| format!("import({})", quote(s));
    let mut imports = vec![import(&specifiers.harness), import(&specifiers.module)];
    imports.extend(specifiers.wrapper.as_ref().map(import));
    let no_wrapper = quote(&format!(
        "{} has no default export",
        c.wrapper.as_deref().unwrap_or_default()
    ));
    let wrapped = match specifiers.wrapper {
        Some(_) => format!(
            "  if (wrapper.default === undefined) throw new Error({no_wrapper});\n\
             \x20 await harness.mount(root, component, props, wrapper.default);\n"
        ),
        None => "  await harness.mount(root, component, props);\n".to_owned(),
    };
    // The modules load lazily, so one that throws as it loads fails
    // the mount, naming its error, rather than leaving a page with no
    // way to mount.
    format!(
        "// Written by Spul: mounts component {name} when Spul asks.\n\
         const ready = Promise.all([{imports}]);\n\
         ready.catch(() => {{}});\n\
         const root = document.getElementById({root_id});\n\
         let mounted = false;\n\
         async function mount(props) {{\n\
         \x20 let harness, exports, wrapper;\n\
         \x20 try {{\n\
         \x20   [harness, exports, wrapper] = await ready;\n\
         \x20 }} catch (e) {{\n\
         \x20   throw new Error(`the component's modules did not load: ${{e instanceof Error ? e.message : String(e)}}`);\n\
         \x20 }}\n\
         \x20 const component = exports[{export}];\n\
         \x20 if (component === undefined) throw new Error({no_export});\n\
         \x20 if (mounted) {{\n\
         \x20   if (typeof harness.unmount === \"function\") await harness.unmount(root);\n\
         \x20   else root.replaceChildren();\n\
         \x20 }}\n\
         \x20 mounted = true;\n\
         {wrapped}\
         }}\n\
         Object.defineProperty(globalThis, \"__spulMount\", {{ value: mount }});\n",
        imports = imports.join(", "),
        root_id = quote(ROOT_ID),
        export = quote(c.export_name()),
        no_export = quote(&format!(
            "{} has no export {}",
            rel(root, module),
            c.export_name()
        )),
    )
}

fn attr(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
}

/// The page itself, with `loads` in its head.
fn html(name: &str, loads: &str) -> String {
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <title>{title}</title>\n{loads}\
         </head>\n<body>\n<div id=\"{ROOT_ID}\"></div>\n</body>\n</html>\n",
        title = attr(name),
    )
}

/// Writes the page itself, which loads `links` and then `mount`.
fn write_html(
    name: &str,
    links: &[String],
    mount: &str,
    dir: &Path,
    files: &mut BTreeMap<String, Served>,
) -> ToolResult<()> {
    let links: String = links
        .iter()
        .map(|url| format!("<link rel=\"stylesheet\" href=\"{}\">\n", attr(url)))
        .collect();
    let script = format!(
        "<script type=\"module\" src=\"{}\"></script>\n",
        attr(mount)
    );
    let html = html(name, &(links + &script));
    write(&dir.join("index.html"), html.as_bytes())?;
    files.insert(
        page_url(name),
        Served {
            file: PathBuf::from("index.html"),
            content_type: HTML.into(),
        },
    );
    Ok(())
}

fn write_manifest(files: BTreeMap<String, Served>, dir: &Path) -> ToolResult<()> {
    let manifest = serde_json::to_vec_pretty(&Page { files })
        .map_err(|e| internal(format!("cannot write the page manifest: {e}")))?;
    write(&dir.join(MANIFEST), &manifest)
}

/// Compiles the modules the page loads into `out`. Node does it.
///
/// With esbuild in the repository's `node_modules` (the app's own
/// esbuild, as its build uses it),
/// the harness and the component are bundled as ES modules, split so the
/// modules they share load once: packages, JSX (as the nearest
/// `tsconfig.json` says), stylesheets they import and files they name
/// (pictures, fonts) all go in. Everything is written below
/// `__spul/bundle`, and the bundle names files by their URL below
/// `base`, the harness's stylesheet linked before the component's. A
/// module outside the repository fails the build.
///
/// Without esbuild, node walks from the entries through each module's
/// static imports as its own parser reads them: TypeScript has its types
/// stripped (node's `stripTypeScriptTypes`), JavaScript is copied as it
/// is, and each is written at its path from `root`, for the browser to
/// load as written. So a relative import must name the file itself; a
/// package, JSX or a stylesheet fails the build, saying esbuild would
/// bundle it.
///
/// Either way, the component's own failure is named in `Ok(Err(..))`; an
/// esbuild that does not load or fails without naming a file is the
/// tool's.
const COMPILE: &str = r#"
import { createRequire, stripTypeScriptTypes } from "node:module";
import { SourceTextModule } from "node:vm";
import { readFileSync, writeFileSync, mkdirSync, statSync, realpathSync } from "node:fs";
import { dirname, join, relative, resolve, sep } from "node:path";
import { pathToFileURL } from "node:url";
const { root, out, base, package: home, module, harness, sources, wrapper } = JSON.parse(readFileSync(0, "utf8"));
const rel = (file) => relative(root, file).split(sep).join("/");
const fail = (why) => {
  process.stderr.write(why);
  process.exit(2);
};
const isFile = (file) => {
  try {
    return statSync(file).isFile();
  } catch {
    return false;
  }
};
const outside = (file) => {
  if (relative(root, file).startsWith("..")) return true;
  try {
    return relative(realpathSync(root), realpathSync(file)).startsWith("..");
  } catch {
    return false;
  }
};

// The tool's own failure, not the component's: Spul reports it as such.
const broken = (why) => {
  process.stderr.write(why);
  process.exit(1);
};

// Only the repository's own esbuild: packages it bundles come from its
// node_modules, and its lockfile pins them.
let esbuild = null;
if (isFile(join(root, "node_modules", "esbuild", "package.json"))) {
  try {
    const found = createRequire(join(root, "package.json")).resolve("esbuild");
    esbuild = await import(pathToFileURL(found).href);
  } catch (e) {
    broken(`the repository's esbuild does not load: ${e.message}`);
  }
}

if (esbuild) {
  // esbuild names files from the real path of its working directory, so
  // resolve both ends through any symlink.
  const cwd = realpathSync(root);
  mkdirSync(out, { recursive: true });
  const real = realpathSync(out);
  const outdir = resolve(real, "__spul", "bundle");
  const assets = [".png", ".jpg", ".jpeg", ".gif", ".webp", ".avif", ".svg", ".ico", ".woff", ".woff2", ".ttf", ".otf"];
  // The harness Spul has takes the framework from the component's package.
  const ours = {
    name: "spul:harness",
    setup(build) {
      build.onResolve({ filter: /^spul:/ }, ({ path }) => ({ path, namespace: "spul" }));
      build.onLoad({ filter: /./, namespace: "spul" }, ({ path }) => ({ contents: sources[path], loader: "js", resolveDir: home }));
    },
  };
  let result;
  try {
    result = await esbuild.build({
      absWorkingDir: cwd,
      entryPoints: { harness: harness ?? "spul:harness.js", component: module, ...(wrapper && { wrapper }) },
      plugins: [ours],
      bundle: true,
      splitting: true,
      format: "esm",
      platform: "browser",
      target: "es2022",
      outdir,
      entryNames: "[name]",
      chunkNames: "chunks/[name]-[hash]",
      assetNames: "files/[name]-[hash]",
      publicPath: `${base}/__spul/bundle`,
      loader: Object.fromEntries(assets.map((ext) => [ext, "file"])),
      define: { "process.env.NODE_ENV": JSON.stringify("development") },
      sourcemap: "inline",
      metafile: true,
      logLevel: "silent",
    });
  } catch (e) {
    const named = (e.errors ?? []).slice(0, 5).map((m) =>
      m.location ? `${m.location.file}:${m.location.line}:${m.location.column}: ${m.text}` : m.text,
    );
    if (named.length === 0) broken(`esbuild failed: ${e.message ?? e}`);
    fail(named.join("; "));
  }
  for (const input of Object.keys(result.metafile.inputs)) {
    if (input.includes(":")) continue;
    let file = resolve(cwd, input);
    try {
      file = realpathSync(file);
    } catch {}
    if (relative(cwd, file).startsWith("..")) fail(`the page reaches ${input}, which is outside the repository`);
  }
  const page = (o) => relative(real, resolve(cwd, o)).split(sep).join("/");
  const outputs = result.metafile.outputs;
  const files = Object.keys(outputs).map(page).sort();
  // Each entry's stylesheet, the harness's first so the component's
  // rules win where both say something.
  const css = ["harness", "wrapper", "component"]
    .map((entry) => Object.entries(outputs).find(([o]) => page(o) === `__spul/bundle/${entry}.js`))
    .map((found) => found?.[1].cssBundle)
    .filter(Boolean)
    .map(page);
  process.stdout.write(JSON.stringify({ bundle: { files, css } }));
  process.exit(0);
}

const hint = "; add esbuild to the repository's devDependencies, and the harness page bundles it";
if (!harness) fail(`the harness page has no bundler to build it with${hint}`);
const seen = new Set();
const todo = [module, harness];
while (todo.length > 0) {
  const file = todo.pop();
  if (seen.has(file)) continue;
  seen.add(file);
  if (/\.[jt]sx$/.test(file)) fail(`${rel(file)} is JSX, which the harness page cannot compile without a bundler${hint}`);
  if (!/\.([mc]?[jt]s)$/.test(file)) fail(`${rel(file)} is not a JavaScript or TypeScript module`);
  let code = readFileSync(file, "utf8");
  if (/\.[mc]?ts$/.test(file)) {
    try {
      code = stripTypeScriptTypes(code, { mode: "strip" });
    } catch (e) {
      fail(`${rel(file)} does not compile: ${e.message}`);
    }
  }
  let specifiers;
  try {
    specifiers = new SourceTextModule(code, { identifier: file }).dependencySpecifiers;
  } catch (e) {
    fail(`${rel(file)} does not parse as a module: ${e.message}`);
  }
  for (const spec of specifiers) {
    if (!spec.startsWith("./") && !spec.startsWith("../")) {
      fail(`${rel(file)} imports ${JSON.stringify(spec)}, which the harness page cannot serve without a bundler: only the repository's own modules, imported by relative path${hint}`);
    }
    const target = resolve(dirname(file), spec);
    if (!isFile(target)) {
      fail(`${rel(file)} imports ${JSON.stringify(spec)}, which names no file: without a bundler the harness page serves modules as written, so name the file with its extension${hint}`);
    }
    if (outside(target)) {
      fail(`${rel(file)} imports ${JSON.stringify(spec)}, which is outside the repository`);
    }
    if (!/\.([mc]?[jt]sx?)$/.test(target)) {
      fail(`${rel(file)} imports ${JSON.stringify(spec)}, which the harness page cannot load as a module without a bundler: list stylesheets under css${hint}`);
    }
    todo.push(target);
  }
  const to = resolve(out, rel(file));
  mkdirSync(dirname(to), { recursive: true });
  writeFileSync(to, code);
}
process.stdout.write(JSON.stringify({ modules: [...seen].map(rel).sort() }));
"#;

/// What [`COMPILE`] wrote, each path relative to the page's directory.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Compiled {
    /// esbuild's output below `__spul/bundle`: `harness.js`,
    /// `component.js`, their stylesheets, shared chunks and files.
    Bundle {
        /// Every file written.
        files: Vec<String>,
        /// The harness's stylesheet and then the component's, those of
        /// them the bundle made.
        css: Vec<String>,
    },
    /// Each module at its path from the repository root.
    Modules(Vec<String>),
}

/// Where the bundle is written in a page's directory.
const BUNDLE: &str = "__spul/bundle";

fn compile(
    commands: &Commands,
    root: &Path,
    out: &Path,
    base: &str,
    package: &Path,
    parts: &Parts,
) -> ToolResult<Result<Compiled, String>> {
    let sources = match parts.harness {
        Harness::Spul(framework) => harness_sources(framework).into_iter().collect(),
        Harness::Project(_) => BTreeMap::new(),
    };
    let input = serde_json::to_vec(&serde_json::json!({
        "root": root,
        "out": out,
        "base": base,
        "package": package,
        "module": parts.module,
        "harness": parts.harness.file(),
        "sources": sources,
        "wrapper": parts.wrapper,
    }))
    .map_err(|e| internal(e.to_string()))?;
    let mut cmd = Command::new("node");
    cmd.args([
        "--experimental-vm-modules",
        "--no-warnings",
        "--input-type=module",
        "-e",
        COMPILE,
    ])
    .current_dir(root);
    let done = crate::timing::noted(
        commands,
        "node (compile a harness page)",
        &mut cmd,
        Some(&input),
    )
    .map_err(|e| internal(format!("cannot run node: {e}")))?;
    match done.status.code() {
        Some(0) => serde_json::from_slice(&done.stdout)
            .map(Ok)
            .map_err(|e| internal(format!("node gave no list of the page's modules: {e}"))),
        // The component's own failure, already in words.
        Some(2) => Ok(Err(String::from_utf8_lossy(&done.stderr)
            .trim()
            .to_string())),
        _ => Err(internal(format!(
            "node could not compile the harness page: {}",
            String::from_utf8_lossy(&done.stderr).trim()
        ))),
    }
}

/// The lockfiles that pin the packages a bundle takes.
pub(crate) const LOCKFILES: &[&str] = &[
    "package-lock.json",
    "npm-shrinkwrap.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "bun.lock",
];

/// The repository's own esbuild, as `esbuild <version>`: the one in
/// `root`'s `node_modules`, so the packages it bundles come from there
/// too, pinned by `root`'s lockfile.
fn bundler(root: &Path) -> Option<String> {
    let text = std::fs::read_to_string(root.join("node_modules/esbuild/package.json")).ok()?;
    let manifest: serde_json::Value = serde_json::from_str(&text).ok()?;
    Some(format!(
        "esbuild {}",
        manifest["version"].as_str().unwrap_or("unknown")
    ))
}

/// What esbuild reads for a bundle beyond the modules `inputs` holds: what
/// their stylesheets `@import` and name with `url()`, the nearest
/// `package.json` over each file (its `sideEffects` decides what is
/// kept), and the `tsconfig.json` and `jsconfig.json` files over them
/// with what those extend. Also whether any of that names a package.
fn read_by_esbuild(root: &Path, inputs: &BTreeSet<PathBuf>) -> (BTreeSet<PathBuf>, bool) {
    let mut found = BTreeSet::new();
    let mut packages = false;
    let mut todo: Vec<PathBuf> = inputs.iter().cloned().collect();
    let mut seen = BTreeSet::new();
    while let Some(file) = todo.pop() {
        if !seen.insert(file.clone()) {
            continue;
        }
        let dir = file.parent().unwrap_or(root).to_path_buf();
        if file.extension().is_some_and(|e| e == "css") {
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            for (spec, import) in css_references(&text) {
                let target = normalize(&dir.join(&spec));
                if target.is_file() && target.starts_with(root) {
                    found.insert(target.clone());
                    todo.push(target);
                } else if import && !spec.starts_with('.') && !spec.starts_with('/') {
                    packages = true;
                }
            }
        }
        if let Some(manifest) = dir
            .ancestors()
            .take_while(|d| d.starts_with(root))
            .map(|d| d.join("package.json"))
            .find(|m| m.is_file())
        {
            found.insert(manifest);
        }
        let mut configs: Vec<PathBuf> = dir
            .ancestors()
            .take_while(|d| d.starts_with(root))
            .flat_map(|d| ["tsconfig.json", "jsconfig.json"].map(|c| d.join(c)))
            .filter(|c| c.is_file())
            .collect();
        while let Some(config) = configs.pop() {
            if !found.insert(config.clone()) {
                continue;
            }
            let text = std::fs::read_to_string(&config).unwrap_or_default();
            let base = config.parent().unwrap_or(root);
            for extended in extends(&text) {
                if !extended.starts_with('.') {
                    packages = true;
                    continue;
                }
                let mut target = normalize(&base.join(&extended));
                if !target.is_file() {
                    target = normalize(&base.join(format!("{extended}.json")));
                }
                if target.is_file() && target.starts_with(root) {
                    configs.push(target);
                }
            }
        }
    }
    (found, packages)
}

/// What a stylesheet refers to: each `url(...)`, and each `@import`
/// (marked `true`), but not data, remote or fragment URLs. Comments are
/// skipped; queries and fragments are cut off.
pub(crate) fn css_references(text: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut rest = text;
    let quoted = |s: &str| -> Option<(String, usize)> {
        let q = s.chars().next()?;
        if q != '"' && q != '\'' {
            return None;
        }
        let end = s[1..].find(q)?;
        Some((s[1..=end].to_string(), end + 2))
    };
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("/*") {
            rest = after.find("*/").map_or("", |e| &after[e + 2..]);
            continue;
        }
        let lower = rest.get(..7).unwrap_or("").to_ascii_lowercase();
        if lower == "@import" {
            let after = rest[7..].trim_start();
            if let Some((spec, n)) = quoted(after) {
                out.push((spec, true));
                rest = &after[n..];
                continue;
            }
        }
        if lower.starts_with("url(") {
            let after = rest[4..].trim_start();
            let (spec, n) = match quoted(after) {
                Some(found) => found,
                None => {
                    let end = after.find(')').unwrap_or(after.len());
                    (after[..end].trim().to_string(), end)
                }
            };
            out.push((spec, false));
            rest = &after[n..];
            continue;
        }
        let step = rest.chars().next().map_or(1, char::len_utf8);
        rest = &rest[step..];
    }
    out.into_iter()
        .map(|(spec, import)| {
            let cut = spec.find(['?', '#']).unwrap_or(spec.len());
            (spec[..cut].to_string(), import)
        })
        .filter(|(spec, _)| !spec.is_empty() && !spec.contains(':') && !spec.starts_with("//"))
        .collect()
}

/// What a `tsconfig.json` extends: a string, or a list of them. tsconfig
/// allows comments and trailing commas, so this reads only that one key.
pub(crate) fn extends(text: &str) -> Vec<String> {
    let Some(at) = text.find("\"extends\"") else {
        return Vec::new();
    };
    let after = text[at + 9..].trim_start();
    let Some(after) = after.strip_prefix(':') else {
        return Vec::new();
    };
    let after = after.trim_start();
    let list = if after.starts_with('[') {
        &after[1..after.find(']').unwrap_or(after.len())]
    } else {
        after
    };
    let mut out = Vec::new();
    let mut parts = list.split('"');
    parts.next();
    while let Some(value) = parts.next() {
        out.push(value.to_string());
        if !after.starts_with('[') {
            break;
        }
        parts.next();
    }
    out
}

/// What a file the page serves is, by its extension.
fn content_type(path: &str) -> &'static str {
    let ext = path.rsplit_once('.').map_or("", |(_, e)| e);
    match ext.to_ascii_lowercase().as_str() {
        "js" | "mjs" => JS,
        "css" => CSS,
        "html" => HTML,
        "json" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        _ => "application/octet-stream",
    }
}

/// A path from the repository as a URL path: each segment percent-encoded
/// but for what a URL path never misreads, so the browser asks for the
/// file by exactly this path.
fn encode(path: &str) -> String {
    let mut out = String::new();
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Where on its host a project's `base` is: code finds what it loads under
/// it, and it can be on another host, or relative to the code.
fn at_root(base: &str) -> &str {
    let base = base
        .split_once("://")
        .map_or(base, |(_, r)| r.find('/').map_or("/", |at| &r[at..]));
    Some(base).filter(|b| b.starts_with('/')).unwrap_or("/")
}

/// `file` relative to `root`, with `/` separators.
fn rel(root: &Path, file: &Path) -> String {
    file.strip_prefix(root)
        .unwrap_or(file)
        .to_string_lossy()
        .replace('\\', "/")
}

fn write(path: &Path, bytes: &[u8]) -> ToolResult<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| io(dir, e))?;
    }
    std::fs::write(path, bytes).map_err(|e| io(path, e))
}

fn io(path: &Path, e: std::io::Error) -> ToolError {
    internal(format!("cannot write {}: {e}", path.display()))
}

fn item(name: &str, outcome: ItemOutcome, reason: Option<String>) -> RunItem {
    RunItem {
        name: name.to_string(),
        outcome,
        reason,
        error_code: None,
    }
}

/// The last lines of a failed command's output.
fn failure(out: &Output) -> String {
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let tail = &lines[lines.len().saturating_sub(5)..];
    format!("exit {}: {}", out.status, tail.join(" | "))
}

fn internal(msg: impl Into<String>) -> ToolError {
    ToolError::Internal(msg.into())
}
