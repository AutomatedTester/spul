//! Changed code no test would notice breaking.
//!
//! Each changed function is corrupted on its own, in a copy of the
//! repository: what it returns comes out wrong, or, when it returns nothing,
//! it does nothing. Then the tests the change reaches run there, cheapest
//! first, until one fails. If none does, no test checks what the function
//! does.
//!
//! Only functions are corrupted, in Python, Ruby, JavaScript and TypeScript:
//! not code outside functions, and not constructors, which come out as unknown.
//! A Vue or Svelte component counts as a function that shows its template.
//! Rust is not corrupted yet, and a caller can say so with [`is_rust`].
//!
//! The copy is what makes this safe, and what can make it wrong: a test
//! that reads the original, or an old build, never sees the corruption, and
//! seems not to notice it. So what the tests read is built again after each
//! change, and the copy leads nowhere back (see [`copy`]). A test of wrong
//! code can leave something behind that makes the next fail too, and a
//! linter among the tests can fail on any change. So a failure counts only
//! if the same tests then pass on code that is written differently and does
//! the same.
//!
//! A test that can no longer tell, because Spul failed it, is not one that
//! passes. A promoted test needs a daemon, and one that serves the copy: the
//! caller brings it (see [`Opened`]).
//!
//! A returned value nothing reads, as a web framework ignores a handler's,
//! can be wrong and harm nobody. So when no test notices one, the function
//! gives nothing instead: if they do not notice that either, what counts is
//! whether they notice it doing nothing at all.

pub mod copy;
pub mod corrupt;

use std::{
    collections::BTreeMap,
    path::Path,
    time::{Duration, Instant},
};

use copy::Copy;
use corrupt::{Function, Language};
use spul_build::{
    driver::{Driver, NO_DAEMON},
    impact::Reached,
};
use spul_protocol::{
    protocol::{ItemOutcome, RunItem},
    tool::{ToolError, ToolResult},
};

/// A changed file of the repository, and where it changed.
#[derive(Debug, Clone)]
pub struct Changed {
    /// Relative to the repository's root.
    pub path: String,
    /// The first and last line of each change, from 1, as the file is now.
    /// Where lines only went, the line after them and then the one before.
    pub lines: Vec<(usize, usize)>,
}

/// A changed function, and what its tests made of it when it went wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    pub path: String,
    pub name: String,
    pub line: usize,
    /// Whether it returns a value, so that is what was wrong; otherwise it
    /// did nothing.
    pub returns: bool,
    pub verdict: Verdict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// A test failed.
    Noticed,
    /// Every test that ran passed: these, and this many were skipped. The
    /// first is the node of the first of them.
    Unnoticed {
        node: String,
        passed: Vec<String>,
        skipped: usize,
    },
    /// Why it cannot be told, about this node.
    Unknown { node: String, why: String },
}

pub fn is_rust(path: &str) -> bool {
    path.ends_with(".rs")
}

/// Whether a file is a test, by the names test runners look for: to corrupt
/// a test says nothing of the code.
pub fn is_test(path: &str) -> bool {
    let (dirs, file) = path.rsplit_once('/').unwrap_or(("", path));
    let stem = file.split('.').next().unwrap_or(file);
    let words: Vec<&str> = stem.split(['_', '-']).collect();
    dirs.split('/')
        .any(|d| matches!(d, "test" | "tests" | "__tests__"))
        || matches!(words.first(), Some(&"test" | &"tests" | &"conftest"))
        || words.last() == Some(&"test")
        || (Language::of(path) == Some(Language::Ruby)
            && (dirs.split('/').any(|d| d == "spec")
                || (words.len() > 1 && words.last() == Some(&"spec"))))
        || [".test.", ".spec.", ".e2e."]
            .iter()
            .any(|m| file.contains(m))
}

/// What one node's tests did in the copy.
enum Ran {
    Passed {
        passed: Vec<String>,
        skipped: Vec<String>,
        took: Duration,
    },
    Failed,
    /// They were stopped at their limit.
    Stopped,
    /// They were stopped because the time for checking was up.
    TimeUp,
    /// They could not tell.
    Broken(String),
}

const AGAIN: &str = "the code as it is does not build again in a copy of the repository";
const TIME_UP: &str = "the time for checking was up";

/// What builds and tests a copy.
pub struct Opened {
    /// See [`Driver::for_copy`].
    pub driver: Driver,
    /// What its tests need for as long as the copy is used, such as a
    /// daemon that serves it. Dropped before the copy is removed.
    pub beside: Option<Box<dyn Beside>>,
}

/// What runs beside a copy's tests.
pub trait Beside {
    /// Ends what the tests that just ran left there: one that was stopped
    /// at its limit could not.
    fn clear(&self);
}

impl From<Driver> for Opened {
    fn from(driver: Driver) -> Opened {
        Opened {
            driver,
            beside: None,
        }
    }
}

/// Corrupts each function `changed` touches and says whether the tests of
/// the nodes it reaches notice. `open` makes what builds and tests the copy.
/// Functions not reached before `budget` is spent are unknown.
pub fn check(
    root: &Path,
    changed: &[Changed],
    reached: &[Reached],
    budget: Duration,
    open: &dyn Fn(&Copy) -> Opened,
) -> Vec<Checked> {
    let mut out = Vec::new();
    // Made when first needed.
    let mut bench: Option<Result<Bench, String>> = None;
    let until = Instant::now() + budget;
    // All now: where they changed is told of the files as they are, and
    // someone may be editing them.
    let sources: Vec<_> = changed
        .iter()
        .map(|file| std::fs::read_to_string(root.join(&file.path)))
        .collect();
    for (file, source) in changed.iter().zip(&sources) {
        if !corrupt::can_read(&file.path) || is_test(&file.path) {
            continue;
        }
        // Cheapest first, as `reached` is.
        let nodes: Vec<&Reached> = reached
            .iter()
            .filter(|n| n.changes.contains(&file.path))
            .collect();
        // With none, no test reaches it.
        let Some(first) = nodes.first() else {
            continue;
        };
        let mut say = |name: &str, line: usize, returns: bool, verdict: Verdict| {
            out.push(Checked {
                path: file.path.clone(),
                name: name.to_owned(),
                line,
                returns,
                verdict,
            });
        };
        let unknown = |why: &str| Verdict::Unknown {
            node: first.node.clone(),
            why: why.to_owned(),
        };
        let source = match source {
            Ok(source) => source,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                say(
                    "the file",
                    1,
                    true,
                    unknown(&format!("a file cannot be read: {e}")),
                );
                continue;
            }
        };
        let Some(found) = corrupt::functions_of(&file.path, source, &file.lines) else {
            say("the file", 1, true, unknown("a file does not parse"));
            continue;
        };
        for function in found.functions {
            let mut returns = function.returns;
            let unfit = nodes.iter().find_map(|n| unfit(n));
            let verdict = unfit.unwrap_or_else(|| {
                if Instant::now() >= until {
                    return unknown(TIME_UP);
                }
                // What is known already, if it takes a fresh copy to go on.
                let mut known = Vec::new();
                loop {
                    let made = bench.get_or_insert_with(|| {
                        Bench::new(root, until, open).map_err(|e| e.to_string())
                    });
                    let made = match made {
                        Ok(made) => made,
                        Err(why) => {
                            return unknown(&format!("the repository cannot be copied: {why}"))
                        }
                    };
                    match made.verdict(&nodes, &file.path, source, &function, &mut known) {
                        Ok(Some((verdict, gives))) => {
                            returns = gives;
                            return verdict;
                        }
                        // Not for ever: what runs first in a fresh one can
                        // be told.
                        Ok(None) => bench = None,
                        Err(e) => {
                            let why = made.copy.unplaced(&e.to_string());
                            if made.spoilt {
                                bench = None;
                            }
                            return unknown(&why);
                        }
                    }
                }
            });
            let verdict = match verdict {
                Verdict::Unnoticed { .. } if function.only_shown => {
                    unknown("no test reads what the component shows, and its script does more")
                }
                verdict => verdict,
            };
            say(&function.name, function.line, returns, verdict);
        }
        if let Some(line) = found.outside {
            let why = "only functions are checked this way, and not constructors";
            say("the other code that changed", line, true, unknown(why));
        }
    }
    out
}

/// Why `node`'s tests cannot say whether a function matters.
fn unfit(node: &Reached) -> Option<Verdict> {
    let why = if node.members.iter().any(|m| m.starts_with("cargo:")) {
        "it is tested from Rust, which is not checked this way yet"
    } else if !node.passed {
        "its tests have not passed on this code"
    } else {
        return None;
    };
    Some(Verdict::Unknown {
        node: node.node.clone(),
        why: why.to_owned(),
    })
}

/// The copy, and what is known of the tests in it.
struct Bench {
    driver: Driver,
    /// Goes before the copy does.
    beside: Option<Box<dyn Beside>>,
    copy: Copy,
    until: Instant,
    /// What each node's tests did on the code as it is, or why they cannot
    /// be used.
    sound: BTreeMap<String, Result<Sound, String>>,
    /// The file last corrupted. It is as it was again, but what was built
    /// from it is not.
    stale: Option<String>,
    /// Whether tests of wrong code ran here: they may have left behind what
    /// makes others fail.
    littered: bool,
    /// Whether a file could not be put back as it was.
    spoilt: bool,
}

/// A node's tests on the code as it is.
struct Sound {
    took: Duration,
    passed: Vec<String>,
}

/// What the tests made of a corrupted function.
enum Said<'a> {
    That(Verdict),
    /// The tests of this node failed.
    Failed(&'a Reached),
}

impl Bench {
    fn new(root: &Path, until: Instant, open: &dyn Fn(&Copy) -> Opened) -> ToolResult<Bench> {
        let copy = Copy::of(root, until)?;
        let Opened { driver, beside } = open(&copy);
        Ok(Bench {
            driver,
            beside,
            copy,
            until,
            sound: BTreeMap::new(),
            stale: None,
            littered: false,
            spoilt: false,
        })
    }

    /// The verdict, and whether it is of a wrong value or of the function
    /// doing nothing. `None` when it takes a fresh copy to tell.
    fn verdict(
        &mut self,
        nodes: &[&Reached],
        path: &str,
        source: &str,
        function: &Function,
        known: &mut Vec<Verdict>,
    ) -> ToolResult<Option<(Verdict, bool)>> {
        let unknown = |node: &Reached, why: &str| {
            let node = node.node.clone();
            let why = why.into();
            Ok(Some((Verdict::Unknown { node, why }, function.returns)))
        };
        if self.copy.read(path)? != source {
            return unknown(nodes[0], "a file was edited meanwhile");
        }
        let another = |stale: &String| stale != path;
        if self.stale.as_ref().is_some_and(another) && !self.rebuild()? {
            return unknown(nodes[0], AGAIN);
        }
        // A test that fails in the copy anyway would seem to notice
        // everything.
        for node in nodes {
            if !self.sound.contains_key(&node.node) {
                // Built from the last corruption of this same file.
                if !self.rebuild()? {
                    return unknown(node, AGAIN);
                }
                let works = match self.run(node, None) {
                    Ran::Passed {
                        took,
                        mut passed,
                        skipped,
                    } => {
                        passed.retain(|name| !skipped.contains(name));
                        Ok(Sound { took, passed })
                    }
                    Ran::Failed if self.littered => return Ok(None),
                    Ran::Failed => Err("its tests fail in a copy of the repository".into()),
                    Ran::Stopped | Ran::TimeUp => Err(TIME_UP.into()),
                    Ran::Broken(why) => Err(format!("in a copy of the repository, {why}")),
                };
                self.sound.insert(node.node.clone(), works);
            }
            if let Err(why) = &self.sound[&node.node] {
                return unknown(node, why);
            }
        }
        let mut forms = vec![&function.corrupted];
        if let Some(silent) = &function.silent {
            forms.push(&silent.after_all);
            forms.extend(&silent.at_once);
        }
        for (i, form) in forms.into_iter().enumerate() {
            if i == known.len() {
                match self.attempt(nodes, path, source, form, &function.same) {
                    Ok(Some(verdict)) => known.push(verdict),
                    Ok(None) => return Ok(None),
                    Err(e) if i == 0 || self.spoilt => return Err(e),
                    // What is known by now still holds.
                    Err(_) => break,
                }
            }
            match (&known[i], i) {
                (Verdict::Unnoticed { .. }, 0) if function.silent.is_some() => {}
                (verdict, 0) => return Ok(Some((verdict.clone(), function.returns))),
                // Nothing reads what it gives. Whether a test sees what it
                // does?
                (Verdict::Unnoticed { .. }, 1) => {}
                // No, none sees anything of it.
                (Verdict::Unnoticed { .. }, _) => {
                    let whole = function.silent.as_ref().is_some_and(|s| s.whole);
                    return Ok(Some((known[i].clone(), !whole)));
                }
                // Yes, unless a caller only fails on what is no promise.
                (Verdict::Noticed, 2..) => {}
                // Something reads what it gives and no test checks it, or
                // it cannot be told.
                _ => break,
            }
        }
        let seen = known.len() > 2 && known[2..].iter().all(|v| *v == Verdict::Noticed);
        let verdict = if seen { &known[2] } else { &known[0] };
        Ok(Some((verdict.clone(), true)))
    }

    /// Runs `during` with `text` in the file at `path`, and puts `source`
    /// back.
    fn with<T>(
        &mut self,
        path: &str,
        source: &str,
        text: &str,
        during: impl FnOnce(&Bench) -> T,
    ) -> ToolResult<T> {
        self.stale = Some(path.to_owned());
        let said = self.copy.write(path, text).map(|()| during(self));
        self.spoilt = true;
        self.copy.write(path, source)?;
        self.spoilt = false;
        said
    }

    /// What `nodes` make of `path` holding `text`, which is wrong; `same` is
    /// as different and is not. `None` when it takes a fresh copy to tell.
    fn attempt(
        &mut self,
        nodes: &[&Reached],
        path: &str,
        source: &str,
        text: &str,
        same: &str,
    ) -> ToolResult<Option<Verdict>> {
        let said = self.with(path, source, text, |bench| bench.noticed(nodes, path))??;
        let littered = std::mem::replace(&mut self.littered, true);
        let node = match said {
            Said::That(verdict) => return Ok(Some(verdict)),
            Said::Failed(node) => node,
        };
        let unknown = |why: &str| {
            Ok(Some(Verdict::Unknown {
                node: node.node.clone(),
                why: why.into(),
            }))
        };
        let ran = self.with(path, source, same, |bench| {
            Ok(match bench.build(path)? {
                true => bench.run(node, None),
                false => Ran::Broken("it does not build".into()),
            })
        })?;
        let why = match ran {
            Ok(Ran::Passed { .. }) => return Ok(Some(Verdict::Noticed)),
            Ok(Ran::TimeUp | Ran::Stopped) => return unknown(TIME_UP),
            Err(_) if self.left().is_zero() => return unknown(TIME_UP),
            Err(e) => return Err(e),
            Ok(Ran::Failed) => {
                "its tests also check how the code is written, as a linter does".to_owned()
            }
            Ok(Ran::Broken(why)) => format!("written differently, {why}"),
        };
        // For how it is written, or for what an earlier test left behind:
        // then the code as it is fails as well.
        if !self.rebuild()? {
            return unknown(AGAIN);
        }
        match self.run(node, None) {
            Ran::Passed { .. } => unknown(&why),
            Ran::TimeUp => unknown(TIME_UP),
            _ if littered => Ok(None),
            // It passed before this one ran, which is what broke it.
            _ => Ok(Some(Verdict::Noticed)),
        }
    }

    /// What `nodes` make of the copy with `path` corrupted.
    fn noticed<'a>(&self, nodes: &[&'a Reached], path: &str) -> ToolResult<Said<'a>> {
        let unknown = |node: &Reached, why: String| {
            Ok(Said::That(Verdict::Unknown {
                node: node.node.clone(),
                why,
            }))
        };
        match self.build(path) {
            Ok(true) => {}
            Ok(false) => return unknown(nodes[0], "with it wrong, it does not build".into()),
            Err(_) if self.left().is_zero() => return unknown(nodes[0], TIME_UP.into()),
            Err(e) => return Err(e),
        }
        let mut all = (Vec::new(), 0);
        for node in nodes {
            // Wrong code can wait for ever; a test that does has noticed.
            let took = match &self.sound[&node.node] {
                Ok(sound) => sound.took,
                Err(why) => return unknown(node, why.clone()),
            };
            let limit = took * 3 + Duration::from_secs(10);
            match self.run(node, Some(limit)) {
                Ran::Passed {
                    passed, skipped, ..
                } => {
                    all.0.extend(passed);
                    all.1 += skipped.len();
                }
                Ran::Failed | Ran::Stopped => return Ok(Said::Failed(node)),
                Ran::TimeUp => return unknown(node, TIME_UP.into()),
                Ran::Broken(why) => return unknown(node, format!("with it wrong, {why}")),
            }
        }
        Ok(Said::That(Verdict::Unnoticed {
            node: nodes[0].node.clone(),
            passed: all.0,
            skipped: all.1,
        }))
    }

    /// Builds again what was built from corrupted code: whether it built.
    fn rebuild(&mut self) -> ToolResult<bool> {
        if let Some(stale) = &self.stale {
            if !self.build(stale)? {
                return Ok(false);
            }
        }
        self.stale = None;
        Ok(true)
    }

    /// Builds what the tests a change to `path` reaches read from other
    /// targets: whether it all built.
    fn build(&self, path: &str) -> ToolResult<bool> {
        for target in self.driver.built_between(&[path.into()])? {
            if !self.driver.build_alone(&target, self.left())? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn left(&self) -> Duration {
        self.until.saturating_duration_since(Instant::now())
    }

    /// Builds `node` and runs its tests in the copy, those within `limit`.
    fn run(&self, node: &Reached, limit: Option<Duration>) -> Ran {
        let broken = |e: ToolError| {
            let why = self.copy.unplaced(&e.to_string());
            Ran::Broken(format!("its tests did not run ({why})"))
        };
        // On its own first: that a build fails or is slow says nothing of
        // the tests, which build it again.
        for target in &node.members {
            match self.driver.build_alone(target, self.left()) {
                Ok(true) => {}
                Ok(false) => return Ran::Broken("it does not build".into()),
                Err(_) if self.left().is_zero() => return Ran::TimeUp,
                Err(e) => return broken(e),
            }
        }
        let left = self.left();
        let start = Instant::now();
        let ran = self
            .driver
            .test_alone(&node.node, limit.unwrap_or(left).min(left));
        if let Some(beside) = &self.beside {
            beside.clear();
        }
        let ran = match ran {
            Ok(ran) => ran,
            Err(e) => return broken(e),
        };
        let items = match ran.items {
            _ if ran.stopped && self.left().is_zero() => return Ran::TimeUp,
            _ if ran.stopped => return Ran::Stopped,
            Ok(items) => items,
            Err(e) => return broken(e),
        };
        // Named after the target when none of its tests started.
        if items
            .iter()
            .any(|i| i.outcome == ItemOutcome::ToolError && node.members.contains(&i.name))
        {
            return Ran::Broken("its tests did not run".into());
        }
        let unbuilt = |i: &RunItem| {
            i.outcome == ItemOutcome::Fail
                && i.reason
                    .as_deref()
                    .is_some_and(|r| r.starts_with("build failed"))
        };
        if items.iter().any(unbuilt) {
            return Ran::Broken("it does not build".into());
        }
        if items.iter().any(|i| i.outcome == ItemOutcome::Fail) {
            return Ran::Failed;
        }
        let skipped =
            |i: &&RunItem| matches!(i.outcome, ItemOutcome::Skipped | ItemOutcome::ToolError);
        // How a promoted test says that it found no daemon to run on.
        let alone = |i: &RunItem| i.reason.as_deref().is_some_and(|r| r.contains(NO_DAEMON));
        if items.iter().filter(skipped).any(alone) {
            return Ran::Broken("a test needs a Spul daemon, and there is none for a copy".into());
        }
        // Tests that could tell before, and now cannot: once the code is
        // wrong whatever they say, and in the copy at first if Spul is why.
        // One that shares its name with a test that never runs cannot be
        // told from it.
        let (could, wrong) = match self.sound.get(&node.node) {
            Some(Ok(sound)) => (&sound.passed, true),
            _ => (&node.passing, false),
        };
        let lost = items
            .iter()
            .filter(skipped)
            .find(|i| could.contains(&i.name) && (wrong || i.outcome == ItemOutcome::ToolError));
        if let Some(i) = lost {
            let why = i.reason.as_deref().unwrap_or("skipped");
            let why = self.copy.unplaced(why);
            return Ran::Broken(format!("{} could not tell ({why})", i.name));
        }
        let of = |outcome| {
            let such = items.iter().filter(move |i| i.outcome == outcome);
            such.map(|i| i.name.clone()).collect::<Vec<_>>()
        };
        let passed = of(ItemOutcome::Pass);
        if passed.is_empty() {
            return Ran::Broken("none of its tests ran".into());
        }
        Ran::Passed {
            passed,
            skipped: items
                .iter()
                .filter(skipped)
                .map(|i| i.name.clone())
                .collect(),
            took: start.elapsed(),
        }
    }
}
