//! Which files of a JavaScript package its own tools write. They are not
//! what it is made of: were they in its hash, building it would change it.
//!
//! They are the directories its framework is known to write, and the
//! directories its `.gitignore` files name, which hold whatever else its
//! configuration has a tool write (`/build`, `/out/`, `src/generated`): what is
//! in one is on no other machine until something makes it there. Ignored
//! *files* count as part of the package, since `.env.local` changes a build,
//! but for those known to be written.

use std::path::{Path, PathBuf};

use crate::files;
use crate::world::normalize;

/// What frameworks and their tools write at the top of a package, beside
/// [`files::SKIP_DIRS`].
const DIRS: &[&str] = &[
    ".angular",
    ".astro",
    ".cache",
    ".next",
    ".nitro",
    ".nuxt",
    ".output",
    ".parcel-cache",
    ".react-router",
    ".svelte-kit",
    ".turbo",
    ".vercel",
    ".vite",
    "coverage",
    "storybook-static",
];

/// Files that tools write among the sources. Next.js writes `next-env.d.ts`
/// again, not the same, each time it goes from building to serving.
const FILES: &[&str] = &[".eslintcache", "next-env.d.ts"];

/// Whether tools write a file of this name, wherever it is.
pub(crate) fn is_by_tools(name: &str) -> bool {
    FILES.contains(&name) || name.ends_with(".tsbuildinfo")
}

/// What tools write in a package that is not its build's result, from its
/// top: they change without a build, and are no loss when they go.
const KEPT_BY_TOOLS: &[&str] = &[
    ".angular/cache",
    ".cache",
    ".next/cache",
    ".next/dev",
    ".turbo",
    ".vite",
    "coverage",
];

/// Whether `path` in the package at `dir` is a tool's cache or its report.
pub(crate) fn is_cache(dir: &Path, path: &Path) -> bool {
    KEPT_BY_TOOLS.iter().any(|c| path == dir.join(c))
}

/// What is written in one package.
#[derive(Debug)]
pub(crate) struct Written {
    dir: PathBuf,
    /// What each line says. Of those that fit a path, the last decides.
    rules: Vec<Rule>,
}

/// One line of a `.gitignore`.
#[derive(Debug)]
struct Rule {
    what: What,
    /// All that is in it, but not itself: `/build/*`, which lets a later
    /// line take back some of it.
    inside: bool,
    /// Taken back, by a `!`.
    keep: bool,
}

#[derive(Debug)]
enum What {
    /// Anywhere.
    Named(String),
    At(PathBuf),
}

impl What {
    fn is(&self, path: &Path) -> bool {
        match self {
            What::Named(name) => path.file_name().is_some_and(|n| n == name.as_str()),
            What::At(at) => path == at,
        }
    }
}

impl Written {
    /// Of the package at `dir`, in the repository at `root`.
    pub(crate) fn of(root: &Path, dir: &Path) -> Written {
        let (root, dir) = (normalize(root), normalize(dir));
        let known = files::SKIP_DIRS.iter().chain(DIRS);
        let known = known.filter(|d| **d != "node_modules").map(|d| Rule {
            what: What::At(dir.join(d)),
            inside: false,
            keep: false,
        });
        let mut rules: Vec<Rule> = known.collect();
        // The outermost first, as a nearer one can take back what it says.
        let above: Vec<&Path> = dir
            .ancestors()
            .take_while(|d| d.starts_with(&root))
            .collect();
        for at in above.into_iter().rev() {
            let text = std::fs::read_to_string(at.join(".gitignore")).unwrap_or_default();
            rules.extend(text.lines().filter_map(|line| Rule::read(at, line)));
        }
        Written { dir, rules }
    }

    /// Whether what is at `path` is written, going by its own name.
    fn is(&self, path: &Path, is_dir: bool) -> bool {
        let fits = |rule: &&Rule| {
            if rule.inside {
                return path.parent().is_some_and(|parent| rule.what.is(parent));
            }
            // An ignored file counts as part of the package.
            (is_dir || rule.keep) && rule.what.is(path)
        };
        let last = self.rules.iter().rev().find(fits);
        last.is_some_and(|rule| !rule.keep)
    }

    /// Whether `path`, in a directory that is not written, is.
    pub(crate) fn skips(&self, path: &Path, is_dir: bool) -> bool {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        (!is_dir && is_by_tools(&name)) || self.is(&normalize(path), is_dir)
    }

    /// Whether `path` is in a directory of the package that is written, or
    /// is one.
    pub(crate) fn holds(&self, path: &Path) -> bool {
        let path = normalize(path);
        let mut within = path.ancestors().take_while(|p| *p != self.dir);
        path.starts_with(&self.dir)
            && path != self.dir
            && (within.any(|p| self.is(p, true)) || self.is(&path.join("*"), true))
    }
}

impl Rule {
    /// The rule on one line of the `.gitignore` in `at`: a name or a path,
    /// but not a pattern.
    fn read(at: &Path, line: &str) -> Option<Rule> {
        let line = line.trim();
        let (keep, line) = match line.strip_prefix('!') {
            Some(line) => (true, line),
            None => (false, line),
        };
        // `**/build` is `build`, and `build/**` is `build/*`.
        let (anywhere, line) = match line.strip_prefix("**/") {
            Some(line) => (true, line),
            None => (false, line),
        };
        let all = ["/**", "/*"].iter().find_map(|end| line.strip_suffix(end));
        let name = all.unwrap_or(line).trim_end_matches('/');
        let pattern = name.contains(['*', '?', '[', '\\']);
        // Packages in `node_modules` count, by their installer's record.
        if name.is_empty() || name.starts_with('#') || pattern || name.ends_with("node_modules") {
            return None;
        }
        let what = if anywhere && !name.contains('/') {
            What::Named(name.to_string())
        } else if anywhere {
            return None;
        } else if name.contains('/') || all.is_some() {
            What::At(normalize(&at.join(name.trim_start_matches('/'))))
        } else {
            What::Named(name.to_string())
        };
        Some(Rule {
            what,
            inside: all.is_some(),
            keep,
        })
    }
}
