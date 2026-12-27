//! Harness pages built by a project's own Angular build
//! (`spec/components.md`): what such a page is built from, and building it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;
use serde_json::Value;
use spul_protocol::tool::{ToolError, ToolResult};

use crate::components::extends;
use crate::vite::{self, Reads};
use crate::world::normalize;
use crate::{files, Commands};

/// The file that says how an Angular workspace is built.
const WORKSPACE: &str = "angular.json";

/// The build options that name files a page is built from.
const NAMING: &[&str] = &["styles", "scripts", "polyfills", "tsConfig", "index"];

/// The `angular.json` over the package in `package`: a library has its own
/// `package.json` in the workspace's `projects`.
pub(crate) fn workspace(root: &Path, package: &Path) -> Option<PathBuf> {
    let above = package.ancestors().take_while(|dir| dir.starts_with(root));
    above.map(|dir| dir.join(WORKSPACE)).find(|f| f.is_file())
}

/// The project of a workspace that a component is in.
pub(crate) struct Project {
    /// The workspace's file.
    file: PathBuf,
    /// Where the workspace is.
    dir: PathBuf,
    /// Where the project is in it.
    at: PathBuf,
    pub name: String,
    /// Its `build` target.
    target: Value,
    /// The page of its app, when no option names another.
    index: PathBuf,
}

impl Project {
    /// The project of the workspace in `file` that has `module`: the one
    /// whose directory is the nearest above it.
    pub(crate) fn of(root: &Path, file: &Path, module: &Path) -> ToolResult<Project> {
        let shown = file.strip_prefix(root).unwrap_or(file).display();
        let dir = file.parent().unwrap_or(root).to_path_buf();
        let text = std::fs::read_to_string(file).map_err(|e| files::io(file, e))?;
        let workspace: Value = serde_json::from_str(&vite::plain_json(&text))
            .map_err(|e| ToolError::Internal(format!("bad {shown}: {e}")))?;
        let projects = workspace["projects"].as_object().into_iter().flatten();
        let under =
            |p: &Value, key: &str| normalize(&dir.join(p[key].as_str().unwrap_or_default()));
        // Apps can share the workspace's root, each with sources of its own.
        let nearest = projects
            .filter(|(_, p)| module.starts_with(under(p, "root")) && !target(p).is_null())
            .max_by_key(|(_, p)| {
                let sources =
                    p["sourceRoot"].is_string() && module.starts_with(under(p, "sourceRoot"));
                (under(p, "root").components().count(), sources)
            });
        let Some((name, project)) = nearest else {
            return Err(ToolError::Internal(format!(
                "{shown} has no project with a build target over {}",
                module.strip_prefix(root).unwrap_or(module).display()
            )));
        };
        let source = project["sourceRoot"].as_str().unwrap_or("src");
        Ok(Project {
            at: under(project, "root"),
            index: normalize(&dir.join(source).join("index.html")),
            name: name.clone(),
            target: target(project).clone(),
            file: file.to_path_buf(),
            dir,
        })
    }

    /// The files its build options name, whichever configuration is built.
    fn named(&self) -> ToolResult<BTreeSet<PathBuf>> {
        let configurations = self.target["configurations"].as_object().into_iter();
        let configurations = configurations.flat_map(|c| c.values());
        let mut found: BTreeSet<_> = [&self.index]
            .into_iter()
            .filter(|f| f.is_file())
            .cloned()
            .collect();
        for options in configurations.chain([&self.target["options"]]) {
            let mut names = Vec::new();
            for option in NAMING {
                strings(&options[option], &mut names);
            }
            for replacement in options["fileReplacements"].as_array().into_iter().flatten() {
                names.extend(replacement["with"].as_str());
            }
            for asset in options["assets"].as_array().into_iter().flatten() {
                let input = asset.as_str().or(asset["input"].as_str());
                match asset["glob"].as_str() {
                    // One file of a directory that may have much else.
                    Some(glob) if !glob.contains(['*', '{', '[', '?', '!', '(']) => {
                        let dir = input.unwrap_or_default();
                        found.extend(self.file(&format!("{dir}/{glob}")));
                    }
                    _ => {
                        let at = normalize(&self.dir.join(input.unwrap_or_default()));
                        // The lockfile answers for a package's files.
                        let installed = at.components().any(|c| c.as_os_str() == "node_modules");
                        if at.is_dir() && at.starts_with(&self.dir) && !installed {
                            // With a package in it, it has what tools write.
                            let all = if at.join("package.json").is_file() {
                                files::walk_code(&at)?
                            } else {
                                files::walk_all(&at)?
                            };
                            let direct = asset["glob"]
                                .as_str()
                                .is_some_and(|g| !g.contains(['/', '{']) && !g.contains("**"));
                            found.extend(
                                all.into_iter()
                                    .filter(|f| !direct || f.parent() == Some(&at)),
                            );
                        } else {
                            found.extend(input.and_then(|i| self.file(i)));
                        }
                    }
                }
            }
            found.extend(names.into_iter().filter_map(|n| self.file(n)));
        }
        Ok(found)
    }

    fn file(&self, name: &str) -> Option<PathBuf> {
        Some(normalize(&self.dir.join(name))).filter(|f| f.is_file())
    }
}

/// A project's `build` target, which older workspaces keep in `architect`.
fn target(project: &Value) -> &Value {
    let targets = project.get("targets").or(project.get("architect"));
    targets.map_or(&Value::Null, |t| &t["build"])
}

fn strings<'a>(value: &'a Value, out: &mut Vec<&'a str>) {
    match value {
        Value::String(s) => out.push(s),
        Value::Array(all) => all.iter().for_each(|v| strings(v, out)),
        Value::Object(all) => all.values().for_each(|v| strings(v, out)),
        _ => {}
    }
}

/// The Angular build that the workspace in `dir` runs, as
/// `angular <version>`.
pub(crate) fn version(root: &Path, project: &Project) -> String {
    let above = project
        .dir
        .ancestors()
        .take_while(|dir| dir.starts_with(root));
    let found = above
        .flat_map(|dir| {
            ["build", "core"].map(|p| dir.join(format!("node_modules/@angular/{p}/package.json")))
        })
        .filter_map(|manifest| std::fs::read_to_string(manifest).ok())
        .filter_map(|text| serde_json::from_str::<Value>(&text).ok())
        .filter_map(|manifest| manifest["version"].as_str().map(str::to_owned));
    let found: Vec<_> = found.take(2).collect();
    if found.is_empty() {
        return "angular not installed".into();
    }
    format!("angular {}", found.join(", "))
}

/// What the Angular build reads for a page made from `entries`, all in the
/// repository at `root`. As for Vite, code that names something that cannot
/// be found makes all the code of the workspace count.
pub(crate) fn reads(root: &Path, project: &Project, entries: &[PathBuf]) -> ToolResult<Reads> {
    let mut entries = entries.to_vec();
    entries.extend(project.named()?);
    entries.extend(vite::settings(&project.at)?);
    entries.extend(vite::settings(&project.dir)?);
    entries.extend(Some(project.at.join("ng-package.json")).filter(|f| f.is_file()));
    entries.extend(extended(&entries));
    // Types that no import names: Angular takes them from the tsconfig.
    let code = files::walk_code(&project.dir)?;
    let types = |f: &&PathBuf| {
        let name = f.to_string_lossy();
        [".d.ts", ".d.mts", ".d.cts"]
            .iter()
            .any(|e| name.ends_with(e))
    };
    entries.extend(code.iter().filter(types).cloned());
    loop {
        let mut read = vite::reads(root, &project.dir, Some(&project.file), &entries)?;
        // `templateUrl: "card.html"` names a file beside the component, with
        // nothing in the name to say that it is one.
        let beside: Vec<_> = read
            .files
            .iter()
            .filter(|f| f.extension().is_some_and(|e| e == "ts"))
            .flat_map(|f| beside(f))
            .filter(|f| !read.files.contains(f))
            .collect();
        if beside.is_empty() {
            // Angular looks for the module that declares it in all the code.
            if read.files.iter().any(|f| in_a_module(f)) {
                read.files.extend(code);
            }
            return Ok(read);
        }
        entries.extend(beside);
    }
}

/// Whether the module `file` has something that an `NgModule` declares.
fn in_a_module(file: &Path) -> bool {
    if file.extension() != Some("ts".as_ref()) {
        return false;
    }
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let mut said = text.match_indices("standalone");
    said.any(|(at, word)| {
        let value = text[at + word.len()..].trim_start().strip_prefix(':');
        value.is_some_and(|v| v.trim_start().starts_with("false"))
    })
}

/// The files that the `tsconfig` files among `files` extend, and those that
/// these do.
fn extended(files: &[PathBuf]) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    let mut todo: Vec<_> = files.to_vec();
    todo.retain(|f| f.extension().is_some_and(|e| e == "json"));
    while let Some(file) = todo.pop() {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        for name in extends(&text) {
            let named = normalize(&file.with_file_name("").join(&name));
            let with = PathBuf::from(format!("{}.json", named.display()));
            let there = [named, with].into_iter().find(|f| f.is_file());
            if let Some(there) = there.filter(|f| !found.contains(f)) {
                found.push(there.clone());
                todo.push(there);
            }
        }
    }
    found
}

/// The files beside the module `file` that its components name as their
/// template or styles.
fn beside(file: &Path) -> Vec<PathBuf> {
    const RESOURCES: &[&str] = &[".html", ".svg", ".css", ".scss", ".sass", ".less"];
    let text = std::fs::read_to_string(file).unwrap_or_default();
    if !text.contains("templateUrl") && !text.contains("styleUrl") {
        return Vec::new();
    }
    text.split(['"', '\'', '`'])
        .filter(|s| !s.contains(['/', '\n']) && RESOURCES.iter().any(|e| s.ends_with(e)))
        .map(|s| normalize(&file.with_file_name(s)))
        .filter(|f| f.is_file())
        .collect()
}

/// What to build a page from.
pub(crate) struct Order<'a> {
    pub root: &'a Path,
    pub project: &'a Project,
    /// The page, without what the build puts in it.
    pub page: &'a Path,
    /// Where the build writes, which is there: what is served goes in
    /// `site`.
    pub out: &'a Path,
    /// The path the page's code and stylesheets are served below.
    pub assets: &'a str,
    /// The page's own module.
    pub entry: &'a str,
    /// The files that the entry's specifiers name.
    pub modules: BTreeMap<String, PathBuf>,
    /// The text of those Spul has.
    pub sources: BTreeMap<&'a str, &'a str>,
    /// The stylesheets to load after the project's own.
    pub css: &'a [PathBuf],
}

/// What the Angular build made.
#[derive(Debug, Deserialize)]
pub(crate) struct Built {
    /// The base of the project's app, where its assets are.
    pub base: String,
    /// The files made from code, relative to `site`. The others are assets.
    pub code: BTreeSet<String>,
    /// Those of them that an app loads while it runs, from its base.
    pub later: BTreeSet<String>,
}

const BUILD: &str = include_str!("harness/angular.mjs");

/// Builds a page. `Err` is Spul's own failure or an Angular build that is not
/// there; `Ok(Err(why))` is the project's.
pub(crate) fn build(commands: &Commands, order: &Order<'_>) -> ToolResult<Result<Built, String>> {
    let internal = |why: String| ToolError::Internal(why);
    let input = serde_json::to_vec(&serde_json::json!({
        "root": order.root,
        "out": order.out,
        "page": order.page,
        "assets": order.assets,
        "entry": order.entry,
        "modules": order.modules,
        "sources": order.sources,
        "css": order.css,
        "workspace": order.project.file,
        "project": order.project.name,
    }))
    .map_err(|e| internal(e.to_string()))?;
    let mut cmd = Command::new("node");
    cmd.args(["--input-type=module", "-e", BUILD])
        .current_dir(&order.project.dir)
        // As `ng build` runs, whatever Spul itself runs under.
        .env_remove("NODE_ENV");
    let what = "node (build a harness page with angular)";
    let done = crate::timing::noted(commands, what, &mut cmd, Some(&input))
        .map_err(|e| internal(format!("cannot run node: {e}")))?;
    let why = String::from_utf8_lossy(&done.stderr).trim().to_owned();
    match done.status.code() {
        Some(0) => {
            let text = std::fs::read_to_string(order.out.join("built.json")).unwrap_or_default();
            serde_json::from_str(&text).map(Ok).map_err(|e| {
                internal(format!(
                    "the Angular build did not say what it built: {e}: {why}"
                ))
            })
        }
        Some(2) => Ok(Err(why)),
        _ => Err(internal(format!(
            "Angular could not build the harness page: {why}"
        ))),
    }
}
