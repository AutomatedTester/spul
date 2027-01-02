//! Running some of a package's tests: those in some files, those of some
//! names, or both.
//!
//! An adapter asks its project's own test runner for them, which may run more:
//! a runner that is told a name can take it for a part of one. What is
//! reported is then held to the pick, by [`Pick::keeps`].

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Output;

use spul_protocol::protocol::{ItemOutcome, RunItem};

/// The tests of a target that a run is for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pick {
    /// The test files, and the directories of test files, they are in, by
    /// their whole paths. Any, when empty.
    pub files: Vec<PathBuf>,
    pub names: Names,
    /// The part of those files that is this machine's. All, when absent.
    pub part: Option<Part>,
}

/// One of several parts of a target's test files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    /// Which, from 0.
    pub index: usize,
    pub of: usize,
}

/// What a picked test is called.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Names {
    #[default]
    Any,
    /// Its name contains this.
    Containing(String),
    /// Its item has one of these names.
    Exactly(Vec<String>),
}

/// What the tests of an adapter's targets are written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Language {
    JavaScript,
    Python,
    Ruby,
}

impl Language {
    /// Whether `path` can hold tests in it: a directory, or a file that is
    /// not another's.
    pub(crate) fn can_be(self, path: &Path) -> bool {
        let of = match path.extension().and_then(|e| e.to_str()) {
            _ if path.is_dir() => return true,
            Some("py") => Language::Python,
            Some("rb") => Language::Ruby,
            _ => Language::JavaScript,
        };
        of == self
    }
}

/// Whether what the test command `out` is of says is that its tests cover too little of
/// the code, in the words of c8, nyc, Node.js, Vitest, Jest, pytest-cov or
/// SimpleCov. That is of all the tests, and says nothing of those picked.
pub(crate) fn covers_too_little(out: &Output) -> bool {
    let said = [&out.stdout, &out.stderr].map(|text| String::from_utf8_lossy(text));
    let mut lines = said.iter().flat_map(|text| text.lines());
    lines.any(|line| {
        let line = line.to_lowercase();
        line.contains("coverage")
            && ["threshold", "not reached", "expected minimum"]
                .iter()
                .any(|short| line.contains(short))
    })
}

/// More names than this are not asked for one by one: a command line has a
/// longest length, 32 KB on Windows.
const MOST: usize = 8_000;

impl Pick {
    /// Whether it is for a part of the files, whatever they have.
    pub(crate) fn is_part_only(&self) -> bool {
        self.part.is_some() && self.files.is_empty() && self.names == Names::Any
    }

    /// Whether a test in `file` can be one of them.
    pub fn keeps_file(&self, file: &Path) -> bool {
        self.files.is_empty() || self.files.iter().any(|f| file.starts_with(f))
    }

    /// Whether the run is for what `item` says, in a target whose directory
    /// is `dir`. An item can be of a file as a whole, which then failed
    /// outside its tests or has none, or of the whole target.
    pub(crate) fn keeps(&self, item: &RunItem, dir: &Path) -> bool {
        let name = Name::of(&item.name);
        if name.package.is_none() {
            return true;
        }
        if name.file.is_some_and(|f| !self.keeps_file(&dir.join(f))) {
            return false;
        }
        if is_whole(&item.name) && self.names != Names::Any {
            return matches!(item.outcome, ItemOutcome::Fail | ItemOutcome::ToolError);
        }
        self.names.fit(&item.name)
    }

    /// Whether the run is for what `module` can have, a file of Python that
    /// did not load: any test, but for one whose whole name is of another.
    pub(crate) fn can_be_in(&self, module: &str) -> bool {
        let has = |name: &str| {
            let rest = name.strip_prefix(module);
            rest.is_some_and(|r| r.is_empty() || r.starts_with('.'))
        };
        match &self.names {
            Names::Any => true,
            Names::Containing(text) => !text.contains("::") || has(text),
            Names::Exactly(names) => names.iter().any(|n| has(n)),
        }
    }

    /// Whether `found`, of a target in `dir`, has a test for each name it is
    /// for, or for the part of one.
    pub(crate) fn is_found(&self, found: &[RunItem], dir: &Path) -> bool {
        match &self.names {
            Names::Exactly(names) => names.iter().all(|n| found.iter().any(|i| i.name == *n)),
            _ => {
                let mut tests = found.iter().filter(|i| !is_whole(&i.name));
                tests.any(|i| self.keeps(i, dir))
            }
        }
    }

    /// The names of tests of `package` to ask for, each from its outermost
    /// suite, without the package and the file; `None` for all of them.
    /// Whether each is a whole name, or a part of one, comes with them.
    pub(crate) fn wanted(&self, package: &str) -> Option<Vec<Wanted>> {
        let of = |text: &str, whole: bool| {
            let name = Name::within(text, package);
            let start = whole || name.package.is_some() || name.file.is_some();
            (!name.test.is_empty()).then(|| Wanted {
                text: name.test.to_owned(),
                start,
                end: whole,
            })
        };
        let wanted: Vec<Wanted> = match &self.names {
            Names::Any => return None,
            Names::Containing(text) => vec![of(text, false)?],
            Names::Exactly(names) => names.iter().map(|n| of(n, true)).collect::<Option<_>>()?,
        };
        let long: usize = wanted.iter().map(|w| w.text.len()).sum();
        (long <= MOST).then_some(wanted)
    }

    /// A regular expression, as JavaScript and Ruby read it, for those names,
    /// with what is between a suite and its test being a space or `>`.
    pub(crate) fn pattern(&self, package: &str) -> Option<String> {
        self.pattern_to(package, "$")
    }

    /// [`pattern`](Self::pattern), with `end` after each whole name.
    pub(crate) fn pattern_to(&self, package: &str, end: &str) -> Option<String> {
        let wanted = self.wanted(package)?;
        let all: BTreeSet<String> = wanted.iter().map(|w| w.pattern(end)).collect();
        Some(all.into_iter().collect::<Vec<_>>().join("|"))
    }

    /// [`pattern`](Self::pattern), for the outermost suite or test of each
    /// name. `None` when that is no wider. Node's runner does not start a
    /// test to see whether another inside it, made by `t.test`, has the name.
    pub(crate) fn outermost(&self, package: &str) -> Option<String> {
        let wanted = self.wanted(package)?;
        if !wanted.iter().any(|w| w.text.contains(SUITE)) {
            return None;
        }
        let mut all = BTreeSet::new();
        for w in &wanted {
            let Some((first, _)) = w.text.split_once(SUITE) else {
                all.insert(w.pattern("$"));
                continue;
            };
            all.insert(
                Wanted {
                    text: first.to_owned(),
                    ..w.clone()
                }
                .pattern("$"),
            );
        }
        Some(all.into_iter().collect::<Vec<_>>().join("|"))
    }
}

impl Names {
    /// Whether the test of an item called `name` is one of them.
    pub(crate) fn fit(&self, name: &str) -> bool {
        match self {
            Names::Any => true,
            // pytest names a file that does not load as it does a class, and
            // its tests are then all to run.
            Names::Exactly(names) => names.iter().any(|n| {
                let rest = name.strip_prefix(n.as_str());
                rest.is_some_and(|r| r.is_empty() || r.starts_with('.'))
            }),
            Names::Containing(text) => {
                let item = Name::of(name);
                let wanted = Name::within(text, item.package.unwrap_or_default());
                let (given, is) = (plain(wanted.test), plain(item.test));
                wanted.file.map_or(true, |f| item.file == Some(f))
                    && if wanted.package.is_some() || wanted.file.is_some() {
                        is.starts_with(&given)
                    } else {
                        is.contains(&given)
                    }
            }
        }
    }
}

/// A name to ask a test runner for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Wanted {
    pub(crate) text: String,
    /// Whether a test's name starts with it, or has it anywhere.
    start: bool,
    end: bool,
}

impl Wanted {
    fn pattern(&self, end: &str) -> String {
        let mut out = String::from(if self.start { "^" } else { "" });
        for (at, suite) in self.text.split(SUITE).enumerate() {
            if at > 0 {
                out.push_str("(?: > | )");
            }
            let mut gap = false;
            for c in suite.chars() {
                if c.is_whitespace() || c == '_' {
                    if !gap {
                        out.push_str(r"[\s_]+");
                    }
                    gap = true;
                    continue;
                }
                gap = false;
                if c.is_ascii() && !c.is_ascii_alphanumeric() {
                    out.push('\\');
                }
                out.push(c);
            }
        }
        if self.end {
            out.push_str(end);
        }
        out
    }

    /// The same as a pattern of Python's `unittest`, which has it anywhere in
    /// a name when it has no `*`.
    pub(crate) fn glob(&self) -> String {
        let mut out = String::new();
        for c in self.text.chars() {
            match c {
                '[' | '*' | '?' => out.extend(['[', c, ']']),
                ' ' | '_' => out.push('?'),
                c => out.push(c),
            }
        }
        out
    }
}

/// What is between a suite and what is in it, in an item's name.
const SUITE: &str = " > ";

/// The parts of an item's name: `<package>::<file> > <suite> > <test>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Name<'a> {
    package: Option<&'a str>,
    file: Option<&'a str>,
    test: &'a str,
}

impl<'a> Name<'a> {
    fn of(item: &'a str) -> Name<'a> {
        match item.split_once("::") {
            Some((package, rest)) => Name {
                package: Some(package),
                ..Name::after(rest)
            },
            None => Name::after(item),
        }
    }

    /// What someone wrote, which is an item of `package` where it starts as
    /// one.
    fn within(text: &'a str, package: &str) -> Name<'a> {
        match text.split_once("::") {
            Some((of, _)) if of == package => Name::of(text),
            // One word can be of a test that is about a file.
            _ if !text.contains([' ', '/']) => Name {
                package: None,
                file: None,
                test: text,
            },
            _ => Name::after(text),
        }
    }

    fn after(rest: &'a str) -> Name<'a> {
        let (first, test) = rest.split_once(SUITE).unwrap_or((rest, ""));
        let (file, test) = match is_script(first) {
            true => (Some(first), test),
            false => (None, rest),
        };
        Name {
            package: None,
            file,
            test,
        }
    }
}

/// Whether `text` is a JavaScript file's path, which only those runners put
/// in a test's name.
fn is_script(text: &str) -> bool {
    let of = |ext: &str| {
        let ext = ext.strip_prefix(['c', 'm']).unwrap_or(ext);
        ["js", "ts", "jsx", "tsx"].contains(&ext)
    };
    // A file, and not a test named after one, as `reads config.js` is.
    !text.contains(' ') && text.rsplit_once('.').is_some_and(|(_, ext)| of(ext))
}

/// `name` with one space between its words, as `test_adds_a_mug` and "adds a
/// mug" are the same to who reads them.
fn plain(name: &str) -> String {
    let name = name.replace(SUITE, " ").replace('_', " ");
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether an item called `name` is of a target, a test file or a class of
/// tests as a whole.
pub(crate) fn is_whole(name: &str) -> bool {
    /// What Python's `unittest` calls a module that does not load, and a class
    /// or module that is not set up.
    const UNITTEST: [&str; 5] = [
        "unittest.loader._FailedTest.",
        "setUpClass (",
        "tearDownClass (",
        "setUpModule (",
        "tearDownModule (",
    ];
    let name = Name::of(name);
    let test = name.test;
    name.package.is_none() || test.is_empty() || UNITTEST.iter().any(|u| test.starts_with(u))
}

/// Up to three of `known` that are most like `name`: they have most of its
/// words, in any case.
pub(crate) fn near<'a>(name: &str, known: impl Iterator<Item = &'a str>) -> Vec<String> {
    let words = plain(name).to_lowercase();
    let words: Vec<&str> = words.split(' ').collect();
    let mut found: Vec<(usize, &str)> = known
        .filter(|k| !is_whole(k))
        .map(|k| {
            let has = plain(k).to_lowercase();
            (words.iter().filter(|w| has.contains(**w)).count(), k)
        })
        .filter(|(has, _)| has * 2 >= words.len().max(1) && *has > 0)
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
    found.dedup();
    let found = found.into_iter().take(3);
    found.map(|(_, k)| format!("{k:?}")).collect()
}

/// Of `places`, a target and where its tests are, those that `path` is for:
/// the nearest at or above it, as a project can hold another, and all below.
pub(crate) fn at<'a>(places: &'a [(String, PathBuf)], path: &Path) -> BTreeSet<&'a str> {
    let over = places.iter().filter(|(_, place)| path.starts_with(place));
    let nearest = over.clone().map(|(_, p)| p.components().count()).max();
    let nearest = over.filter(|(_, p)| Some(p.components().count()) == nearest);
    let below = places.iter().filter(|(_, place)| place.starts_with(path));
    nearest.chain(below).map(|(id, _)| id.as_str()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn containing(text: &str) -> Pick {
        Pick {
            files: vec![],
            names: Names::Containing(text.into()),
            ..Default::default()
        }
    }

    #[test]
    fn a_name_is_a_part_of_an_item_s_or_all_of_it() {
        for (text, item, fits) in [
            ("a mug", "shop::cart > adds a mug", true),
            ("cart > adds", "shop::cart > adds a mug", true),
            ("cart adds", "shop::cart > adds a mug", true),
            ("shop::cart > adds a mug", "shop::cart > adds a mug", true),
            ("shop::adds", "shop::cart > adds a mug", false),
            ("other::cart > adds a mug", "shop::cart > adds a mug", false),
            ("adds a mug", "shop::CartTest#test_adds_a_mug", true),
            // A file's name is not a test's.
            ("mug", "shop::src/mug.test.ts > cart > adds", false),
            (
                "src/mug.test.ts > cart",
                "shop::src/mug.test.ts > cart > adds",
                true,
            ),
            (
                "src/mug.test.ts > cart",
                "shop::src/cup.test.ts > cart > adds",
                false,
            ),
            ("config.js", "shop::reads config.js", true),
        ] {
            let names = Names::Containing(text.into());
            assert_eq!(names.fit(item), fits, "{text} in {item}");
        }
    }

    #[test]
    fn a_runner_is_asked_for_the_name_without_its_package_and_file() {
        for (text, pattern) in [
            ("a mug", r"a[\s_]+mug"),
            ("shop::cart > adds (1)", r"^cart(?: > | )adds[\s_]+\(1\)"),
            ("src/a.test.ts > adds", "^adds"),
            ("other::adds", r"other\:\:adds"),
        ] {
            assert_eq!(containing(text).pattern("shop").as_deref(), Some(pattern));
        }
        assert_eq!(containing("shop::src/a.test.ts").pattern("shop"), None);
        let exactly = Pick {
            files: vec![],
            names: Names::Exactly(vec!["shop::b > c".into(), "shop::a".into()]),
            ..Default::default()
        };
        assert_eq!(
            exactly.pattern("shop").as_deref(),
            Some("^a$|^b(?: > | )c$")
        );
    }

    #[test]
    fn a_path_is_for_the_nearest_project_and_for_all_below_it() {
        let places = [("root", "/r"), ("web", "/r/web"), ("one", "/r/web/a.ts")];
        let places = places.map(|(id, p)| (id.to_string(), PathBuf::from(p)));
        let of = |p: &str| at(&places, Path::new(p)).into_iter().collect::<Vec<_>>();
        assert_eq!(of("/r/web/b.ts"), ["web"]);
        assert_eq!(of("/r/web/a.ts"), ["one"]);
        assert_eq!(of("/r/web"), ["one", "web"]);
        assert_eq!(of("/r/e2e/x.ts"), ["root"]);
        assert!(of("/other").is_empty());
    }
}
