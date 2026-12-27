//! The names a project gives its own files, so that `@/cart` in a module is
//! `src/cart.ts` and not a package.
//!
//! They are read where editors read them: `paths` and `baseUrl` in the
//! nearest `tsconfig.json` or `jsconfig.json`, with what it extends and the
//! projects it refers to, and `imports` in the nearest `package.json`.
//! `$lib` is SvelteKit's, which no file says. An alias that only a bundler's
//! configuration has is code, and is not seen.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde_json::Value;

use crate::world::normalize;

/// The aliases of the directories under a root, each read once.
pub(crate) struct Aliases {
    root: PathBuf,
    known: RefCell<BTreeMap<PathBuf, Rc<Names>>>,
}

/// The aliases that hold in one directory.
#[derive(Default)]
struct Names {
    /// Each pattern, with at most one `*`, and what it can stand for.
    patterns: Vec<(String, Vec<PathBuf>)>,
    /// Where any name at all is looked for first.
    bases: Vec<PathBuf>,
    /// The files that say so.
    said_in: BTreeSet<PathBuf>,
}

impl Aliases {
    pub(crate) fn new(root: &Path) -> Aliases {
        Aliases {
            root: normalize(root),
            known: RefCell::default(),
        }
    }

    /// The paths `specifier` can stand for in a module in `dir`, the likeliest
    /// first, as a relative import would name them: without an extension, more
    /// often than not. None when it is no alias, or a package's.
    pub(crate) fn paths(&self, dir: &Path, specifier: &str) -> Vec<PathBuf> {
        if specifier.starts_with(['.', '/']) || specifier.contains(':') {
            return Vec::new();
        }
        let specifier = crate::npm::bare(specifier);
        let names = self.of(dir);
        let mut found: Vec<(usize, PathBuf)> = Vec::new();
        for (pattern, targets) in &names.patterns {
            let (rank, star) = match pattern.split_once('*') {
                None if pattern == specifier => (usize::MAX, ""),
                None => continue,
                Some((start, end)) => {
                    let star = specifier.strip_prefix(start);
                    let Some(star) = star.and_then(|s| s.strip_suffix(end)) else {
                        continue;
                    };
                    (start.len(), star)
                }
            };
            for target in targets {
                let path = target.to_string_lossy().replacen('*', star, 1);
                found.push((rank, normalize(Path::new(&path))));
            }
        }
        // The longest start wins, and the sort keeps the order written.
        found.sort_by_key(|(rank, _)| std::cmp::Reverse(*rank));
        let bases = names.bases.iter().map(|b| normalize(&b.join(specifier)));
        let mut paths: Vec<PathBuf> = found.into_iter().map(|(_, p)| p).chain(bases).collect();
        // Nuxt names packages this way too.
        paths.retain(|p| {
            p.starts_with(&self.root) && !p.components().any(|c| c.as_os_str() == "node_modules")
        });
        paths
    }

    /// The files that say what the aliases in `dir` are.
    pub(crate) fn said_in(&self, dir: &Path) -> BTreeSet<PathBuf> {
        self.of(dir).said_in.clone()
    }

    fn of(&self, dir: &Path) -> Rc<Names> {
        if let Some(names) = self.known.borrow().get(dir) {
            return names.clone();
        }
        let names = Rc::new(self.read(dir));
        let mut known = self.known.borrow_mut();
        known.insert(dir.to_path_buf(), names.clone());
        names
    }

    fn read(&self, dir: &Path) -> Names {
        let mut names = Names::default();
        let nearest = |files: &[&str]| {
            dir.ancestors()
                .take_while(|d| d.starts_with(&self.root))
                .flat_map(|d| files.iter().map(|f| d.join(f)))
                .find(|f| f.is_file())
        };
        if let Some(config) = nearest(&["tsconfig.json", "jsconfig.json"]) {
            self.config(&config, &mut names);
        }
        if let Some(manifest) = nearest(&["package.json"]) {
            let package = manifest.parent().unwrap_or(&self.root);
            let read = std::fs::read_to_string(&manifest).ok();
            let read = read.and_then(|t| serde_json::from_str::<Value>(&t).ok());
            let imports = read.as_ref().and_then(|m| m["imports"].as_object());
            for (name, to) in imports.into_iter().flatten() {
                let mut targets = Vec::new();
                conditions(to, &mut targets);
                let targets = targets.into_iter().map(|t| package.join(t)).collect();
                names.patterns.push((name.clone(), targets));
                names.said_in.insert(manifest.clone());
            }
            let lib = package.join("src/lib");
            if ["svelte.config.js", "svelte.config.ts", "src/app.html"]
                .iter()
                .any(|f| package.join(f).is_file())
                && lib.is_dir()
            {
                names.patterns.push(("$lib".into(), vec![lib.clone()]));
                names.patterns.push(("$lib/*".into(), vec![lib.join("*")]));
            }
        }
        names
    }

    /// Adds the aliases of the TypeScript configuration `first`, and of the
    /// projects it refers to: one that only refers is how several starters
    /// keep the app's options from the tools'.
    fn config(&self, first: &Path, names: &mut Names) {
        let mut todo = vec![first.to_path_buf()];
        let mut seen = BTreeSet::new();
        while let Some(file) = todo.pop() {
            if !seen.insert(file.clone()) {
                continue;
            }
            // The nearest of a configuration and those it extends that sets
            // an option decides it.
            let (mut paths, mut base) = (None, None);
            let mut chain = vec![file];
            let mut visited = BTreeSet::new();
            let mut read = BTreeSet::new();
            while !chain.is_empty() {
                let at = chain.remove(0);
                let Some(value) = json_with_comments(&at).filter(|_| visited.insert(at.clone()))
                else {
                    continue;
                };
                let dir = at.parent().unwrap_or(&self.root).to_path_buf();
                let options = &value["compilerOptions"];
                if let (None, Some(url)) = (&base, options["baseUrl"].as_str()) {
                    base = Some(normalize(&dir.join(url)));
                }
                if let (None, Some(set)) = (&paths, options["paths"].as_object()) {
                    paths = Some((dir.clone(), set.clone()));
                }
                let extended = match &value["extends"] {
                    // Of a list, the last wins.
                    Value::Array(list) => list.iter().rev().filter_map(Value::as_str).collect(),
                    one => one.as_str().into_iter().collect::<Vec<_>>(),
                };
                // A package's has no alias for this project's files.
                let own = extended.into_iter().filter(|e| e.starts_with('.'));
                chain.extend(own.map(|e| configuration(&dir.join(e))));
                if read.is_empty() {
                    let refers = value["references"].as_array().into_iter().flatten();
                    let refers = refers.filter_map(|r| r["path"].as_str());
                    todo.extend(refers.map(|r| configuration(&dir.join(r))));
                }
                read.insert(at);
            }
            if paths.is_none() && base.is_none() {
                continue;
            }
            names.said_in.extend(read);
            if let Some((dir, set)) = paths {
                let from = base.as_ref().unwrap_or(&dir);
                for (name, targets) in set {
                    let targets = targets.as_array().into_iter().flatten();
                    let targets = targets.filter_map(Value::as_str).map(|t| from.join(t));
                    names.patterns.push((name, targets.collect()));
                }
            }
            names.bases.extend(base);
        }
    }
}

/// The file a configuration names another by: a directory's is its
/// `tsconfig.json`, and `.json` can be left out.
fn configuration(path: &Path) -> PathBuf {
    let path = normalize(path);
    if path.is_dir() {
        return path.join("tsconfig.json");
    }
    if path.is_file() {
        return path;
    }
    let mut named = path.into_os_string();
    named.push(".json");
    named.into()
}

/// Every path an entry of `imports` can lead to, under any condition.
fn conditions(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(path) if path.starts_with("./") => out.push(path.clone()),
        Value::Array(any) => any.iter().for_each(|v| conditions(v, out)),
        Value::Object(when) => when.values().for_each(|v| conditions(v, out)),
        _ => {}
    }
}

/// A `tsconfig.json`: JSON with comments and commas at the end of lists.
fn json_with_comments(file: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(file).ok()?;
    let mut plain = String::with_capacity(text.len());
    let mut rest = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = rest.next() {
        match (c, rest.peek()) {
            ('"', _) => {
                plain.push(c);
                while let Some(c) = rest.next() {
                    plain.push(c);
                    match c {
                        '\\' => plain.extend(rest.next()),
                        '"' => break,
                        _ => {}
                    }
                }
            }
            ('/', Some('/')) => while rest.next_if(|c| *c != '\n').is_some() {},
            ('/', Some('*')) => {
                rest.next();
                let mut last = ' ';
                for c in rest.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
            }
            (']' | '}', _) => {
                let kept = plain.trim_end();
                let kept = kept.strip_suffix(',').unwrap_or(kept).len();
                plain.truncate(kept);
                plain.push(c);
            }
            _ => plain.push(c),
        }
    }
    serde_json::from_str(&plain).ok()
}
