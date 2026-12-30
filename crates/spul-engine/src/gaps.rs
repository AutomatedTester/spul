//! `graph.gaps`: what a change leaves untested, against a base commit
//! (`spec/agents.md`, "Gaps").
//!
//! - `run` comes from the build graph: the nodes with tests that the
//!   difference between the base and the working tree reaches.
//! - `unexercised` comes from recordings. Each of those nodes' tests that
//!   drives an app left a run; the elements on screen in the runs of the
//!   code as it is now, less the ones in the accepted baselines at the
//!   base, are what the change added, and the ones no test acts on are the
//!   findings. Nothing is run to answer, so a node whose tests have not
//!   run on this code yet is itself a finding that says so, never a
//!   silently shorter list. An element is told by its role and name, as
//!   tests find it, so two of one name on different screens count as one,
//!   and so do two whose names differ only in an amount of money, such as
//!   the total to pay, unless one screen shows both (see `Controls`). A
//!   transition is recorded only when a test drives it, so an undriven one
//!   shows as the element nothing acts on.
//! - `blocked` has one finding for each failure that kept tests from
//!   running, while it stands: `test.run` of the affected tests does not
//!   run those that drive an app over code whose own tests just failed.
//! - `unverified` is worked out only when asked for by name, as it alone
//!   runs tests: those the change reaches, again for each changed function
//!   (see `spul_gaps`). Otherwise the reply leaves the list out, which is
//!   not the same as finding nothing.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::Path,
    time::Duration,
};

use serde_json::{json, Value};
use spul_build::{
    driver::Driver,
    impact::{Cause, Edits, Reached},
};
use spul_daemon::engine::EngineResult;
use spul_diverge::baseline::{self, Git};
use spul_gaps::{corrupt::can_read, Verdict};
use spul_protocol::{
    protocol::{
        Capability, Error, ErrorKind, GapFinding, GapList, GraphGapsParams, GraphGapsResult,
        Method, NextCall, Node, Platform,
    },
    timeline::{Run, RunOutcome, Stream},
    tool::ToolResult,
    world::World,
};
use spul_timeline::{Hash, Query, Store};

use crate::{
    beside::Beside,
    components::closest,
    git::{self, History},
    kept, world,
};

/// How long the unverified list may take before the functions left are only
/// named: the caller waits for the whole reply.
const BUDGET: Duration = Duration::from_secs(300);

/// What runs left behind, as this engine can use it.
#[derive(Clone, Copy)]
pub(crate) struct Recorded<'a> {
    pub store: &'a Store,
}

impl Recorded<'_> {
    /// Whether a fork of the run from there could be made a test: what a
    /// fork takes was kept, the session that made the run could fork and
    /// promote, which no fork can unless it could, and it would start from
    /// no snapshot, as a test cannot. The daemon may still grant less.
    fn can_fork(&self, shown: &Shown) -> bool {
        let Some(kept) = kept::kept(self.store, &shown.run.id).ok().flatten() else {
            return false;
        };
        let granted = |c: Capability| kept.capabilities.contains(&c);
        let restored = kept.start.is_some()
            || kept.steps.iter().any(|s| {
                s.method == Method::SnapshotRestore && s.end.is_some_and(|end| end <= shown.seq)
            });
        granted(Capability::Fork) && granted(Capability::Promote) && !restored
    }
}

/// `graph.gaps`. Blocks: call it off the async threads.
pub(crate) fn gaps(
    driver: &Driver,
    recorded: Recorded,
    beside: &Beside,
    root: &Path,
    world: Option<&World>,
    params: &GraphGapsParams,
) -> EngineResult<GraphGapsResult> {
    let asked = |list| params.lists.as_ref().map_or(true, |l| l.contains(&list));
    let runs = recorded.store.runs()?;
    let base = match &params.base {
        Some(name) => git::resolve(root, name)?.ok_or_else(|| no_revision(root, name))?,
        None => nearest_baseline(root, &runs)?,
    };
    let history = History::behind(root, &base)?;
    let edits = git::edits(root, &base)?;
    let reached = driver.reached(&edits)?;
    let mut unexercised = Vec::new();
    if asked(GapList::Unexercised) {
        for node in &reached {
            unexercised.extend(unexercised_in(
                node, recorded, world, &runs, &history, &base,
            )?);
        }
        // What cannot be told yet goes after what can.
        unexercised.sort_by_key(|(told, _)| !told);
    }
    Ok(GraphGapsResult {
        run: asked(GapList::Run).then(|| reached.iter().map(|r| to_run(r, &base)).collect()),
        unexercised: asked(GapList::Unexercised)
            .then(|| unexercised.into_iter().map(|(_, f)| f).collect()),
        unverified: match params.lists.is_some() && asked(GapList::Unverified) {
            true => Some(unverified(driver, beside, root, &edits, &reached, &base)?),
            false => None,
        },
        blocked: asked(GapList::Blocked).then(|| blocked(&reached, &base)),
        base,
        // The daemon measures and cuts the reply.
        bytes: 0,
        handles: vec![],
    })
}

/// The commit nearest the one checked out, itself included, at which a
/// test has a passing run.
fn nearest_baseline(root: &Path, runs: &[Run]) -> EngineResult<String> {
    let mut best: Option<(u64, &str)> = None;
    let head = Git::new(root).head();
    if let Some(head) = &head {
        let history = History::behind(root, head)?;
        let passed = |r: &&Run| r.test.is_some() && r.outcome == RunOutcome::Pass;
        for commit in runs.iter().filter(passed).filter_map(|r| r.commit.as_ref()) {
            if let Some(distance) = history.back_to(commit) {
                if best.map_or(true, |(d, _)| distance < d) {
                    best = Some((distance, commit));
                }
            }
        }
    }
    best.map(|(_, commit)| commit.to_owned()).ok_or_else(|| {
        let e = Error::new(
            ErrorKind::NotFound,
            "no test has a passing run recorded at the commit checked out or an ancestor, \
             so there is no baseline to compare with: name a base",
        );
        match head {
            None => e,
            Some(_) => e.with_next(vec![NextCall {
                method: Method::GraphGaps,
                params: Some(json!({"base": "HEAD"})),
                why: Some("compare the working tree with the commit checked out".into()),
            }]),
        }
    })
}

/// `base` names no commit: the branches and tags that do.
fn no_revision(root: &Path, name: &str) -> Error {
    let mut e = Error::new(
        ErrorKind::NotFound,
        format!("no revision {name:?} in this repository"),
    );
    e.data.choices = Some(closest(name, git::names(root)));
    e
}

/// A finding's id: the same whenever `about` is, for one base.
fn id(base: &str, about: &[&str]) -> String {
    let named = serde_json::to_vec(&(base, about)).expect("strings are JSON");
    let hash = Hash::of(&named);
    let hex = hash.0.trim_start_matches("sha256:");
    format!("g:{}", &hex[..16])
}

/// The changed functions that can go wrong without a test the change
/// reaches failing, then those that cannot be told.
fn unverified(
    driver: &Driver,
    beside: &Beside,
    root: &Path,
    edits: &Edits,
    reached: &[Reached],
    base: &str,
) -> EngineResult<Vec<GapFinding>> {
    let reaches = |path: &str| reached.iter().find(|n| n.changes.iter().any(|c| c == path));
    let mut changed = Vec::new();
    let mut rust = Vec::new();
    let mut unreached = Vec::new();
    for file in &edits.files {
        let path = file.to_string_lossy().into_owned();
        let is_code = spul_gaps::is_rust(&path) || can_read(&path);
        if reaches(&path).is_none() {
            if is_code && !spul_gaps::is_test(&path) && root.join(file).is_file() {
                unreached.push(path);
            }
            continue;
        }
        if spul_gaps::is_rust(&path) {
            rust.push(path);
        } else if can_read(&path) {
            let lines = git::changed_lines(root, base, &path)?;
            changed.push(spul_gaps::Changed { path, lines });
        }
    }
    let open = |copy: &spul_gaps::copy::Copy| beside.open(driver, copy);
    let checked = spul_gaps::check(root, &changed, reached, BUDGET, &open);
    let mut found = Vec::new();
    // Functions with one thing in the way of telling share a finding.
    let mut untold: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    // A getter and its setter share a name: the second's id says so.
    let mut seen: BTreeMap<(String, String), usize> = BTreeMap::new();
    for c in checked {
        let nth = seen.entry((c.path.clone(), c.name.clone())).or_default();
        *nth += 1;
        let nth = nth.to_string();
        let at = format!("{} ({}:{})", c.name, c.path, c.line);
        let (node, passed, skipped) = match c.verdict {
            Verdict::Noticed => continue,
            Verdict::Unknown { node, why } => {
                untold.entry((node, why)).or_default().push(at);
                continue;
            }
            Verdict::Unnoticed {
                node,
                passed,
                skipped,
            } => (node, passed, skipped),
        };
        let wrong = match c.returns {
            true => "returns the wrong thing",
            false => "does nothing",
        };
        let skipped = match skipped {
            0 => String::new(),
            n => format!(" ({n} more were skipped)"),
        };
        let line = match passed.len() {
            1 => format!("when {at} {wrong}, the 1 test that runs still passes{skipped}"),
            n => format!("when {at} {wrong}, all {n} tests that run still pass{skipped}"),
        };
        found.push(GapFinding {
            id: id(base, &["unverified", &c.path, &c.name, &nth]),
            target: node,
            line,
            tests: Some(passed),
            next: vec![NextCall {
                method: Method::TestRun,
                params: Some(json!({"selection": "affected"})),
                why: Some(format!("once a test checks what {} does", c.name)),
            }],
        });
    }
    for ((node, why), functions) in untold {
        let named = match functions.as_slice() {
            [one] => one.clone(),
            [one, rest @ ..] => format!("{one} and {} more", rest.len()),
            [] => continue,
        };
        let at = reached.iter().find(|n| n.node == node);
        found.push(GapFinding {
            id: id(base, &["unverified", &node, &why]),
            line: format!("{node}: {why}, so whether a test checks {named} is not known"),
            tests: None,
            next: at
                .filter(|n| !n.passed)
                .map(|n| run_node(n, "see them pass first"))
                .into_iter()
                .collect(),
            target: node,
        });
    }
    if let [first, rest @ ..] = unreached.as_slice() {
        let (named, them) = match rest.len() {
            0 => (first.clone(), "it"),
            n => (format!("{first} and {n} more"), "them"),
        };
        found.push(GapFinding {
            id: id(base, &["unverified", "unreached"]),
            target: first.clone(),
            line: format!("{named} changed, and no target with tests here reads {them}"),
            tests: None,
            next: vec![],
        });
    }
    if let Some(node) = rust.first().and_then(|path| reaches(path)) {
        found.push(GapFinding {
            id: id(base, &["unverified", "rust"]),
            target: node.node.clone(),
            line: format!(
                "{} of Rust changed, which is not checked this way yet, so whether a test \
                 checks what changed is not known",
                count(rust.len(), "file")
            ),
            tests: None,
            next: vec![],
        });
    }
    Ok(found)
}

/// One finding for each failure that kept some of `reached` from running,
/// about the node that failed, with every test it kept.
fn blocked(reached: &[Reached], base: &str) -> Vec<GapFinding> {
    let mut by_cause: BTreeMap<&Cause, Vec<&Reached>> = BTreeMap::new();
    for node in reached {
        for cause in &node.blocked {
            by_cause.entry(cause).or_default().push(node);
        }
    }
    let finding = |(cause, kept): (&Cause, Vec<&Reached>)| {
        let tests: Vec<String> = kept
            .iter()
            .filter_map(|n| n.tests.as_ref())
            .flatten()
            .cloned()
            .collect();
        let what: Vec<String> = kept
            .iter()
            .map(|n| match n.tests.as_deref() {
                None | Some([]) => format!("the tests of {}", n.node),
                Some(tests) => format!("{} of {}", count(tests.len(), "test"), n.node),
            })
            .collect();
        GapFinding {
            id: id(base, &["blocked", &cause.node]),
            target: cause.node.clone(),
            line: format!("{} failed, so not run: {}", cause.test, what.join(", ")),
            tests: (!tests.is_empty()).then_some(tests),
            next: vec![run_once_fixed(&[cause])],
        }
    };
    by_cause.into_iter().map(finding).collect()
}

/// `test.run` of what `causes` failed at and all they kept from running.
fn run_once_fixed(causes: &[&Cause]) -> NextCall {
    let nodes: Vec<&str> = causes.iter().map(|c| c.node.as_str()).collect();
    let is = if nodes.len() == 1 { "is" } else { "are" };
    NextCall {
        method: Method::TestRun,
        params: Some(json!({"selection": "affected"})),
        why: Some(format!(
            "once {} {is} fixed, run the tests that failed and those kept from running",
            nodes.join(" and ")
        )),
    }
}

/// `test.run` of `node`'s tests that have not passed as things are. Alone,
/// they would run over a failure that keeps them from running, so then it
/// waits for the fix.
fn run_node(node: &Reached, why: &str) -> NextCall {
    if !node.blocked.is_empty() {
        return run_once_fixed(&node.blocked.iter().collect::<Vec<_>>());
    }
    NextCall {
        method: Method::TestRun,
        params: Some(json!({"selection": "affected", "filter": node.members[0]})),
        why: Some(why.to_owned()),
    }
}

fn to_run(node: &Reached, base: &str) -> GapFinding {
    let tests = match &node.tests {
        None => "not run here yet, so its tests are not known".to_owned(),
        Some(tests) => {
            let mut said = count(tests.len(), "test");
            if let Some(took) = node.took {
                said += &format!(", {:.1} s last time", took.as_secs_f64());
            }
            if node.passed {
                said += ", no failures on this code";
            }
            said
        }
    };
    let kept = match node.blocked.as_slice() {
        [] => String::new(),
        causes => {
            let nodes: Vec<&str> = causes.iter().map(|c| c.node.as_str()).collect();
            format!("; not run, as {} failed", nodes.join(" and "))
        }
    };
    let changed = match node.changes.as_slice() {
        [one] => format!("{one} changed"),
        [first, rest @ ..] => format!("{first} and {} more changed", rest.len()),
        [] => "it changed".to_owned(),
    };
    GapFinding {
        id: id(base, &["run", &node.node]),
        target: node.node.clone(),
        line: format!("{}: {tests}; {changed}{kept}", node.node),
        tests: node.tests.clone().filter(|t| !t.is_empty()),
        next: vec![run_node(node, "run them, skipping what already passed")],
    }
}

fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// An element as tests find it: its role and name.
type Element = (String, String);

/// Which elements are one control. A name can show data, as `Pay £39.00`
/// does, and the control is the same whatever the amount. Two such names on
/// one screen are two controls, though, as `Donate £5` and `Donate £10` are.
/// Once any run shows that, at the base or now, names like them are told
/// apart whole on every screen.
#[derive(Default)]
struct Controls {
    /// The names one screen showed together that differ only in amounts, by
    /// what they share.
    apart: BTreeSet<Element>,
}

impl Controls {
    /// Takes in what one screen shows.
    fn see(&mut self, root: &Node) {
        let mut names: HashMap<Element, &str> = HashMap::new();
        visit(root, None, &mut |n, _| {
            let shared = (n.role.clone(), without_amounts(&n.name));
            match names.get(&shared) {
                Some(name) if *name != n.name => {
                    self.apart.insert(shared);
                }
                Some(_) => {}
                None => {
                    names.insert(shared, &n.name);
                }
            }
        });
    }

    /// What stands for the control `role` and `name` find: the same for
    /// each name it has.
    fn of(&self, role: &str, name: &str) -> Element {
        let shared = (role.to_owned(), without_amounts(name));
        if self.apart.contains(&shared) {
            return (shared.0, name.to_owned());
        }
        shared
    }
}

/// `name` with each amount of money in it, such as the `1,076.74` of
/// `£1,076.74`, as one NUL, which no name has. Only a number beside a
/// currency sign is one: any other may be what tells a control from another
/// on a later screen, as in `Continue to step 3`, and to miss a new control
/// is worse than to list an old one. So is a name that is all amount.
fn without_amounts(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let digit = |i: usize| chars.get(i).is_some_and(char::is_ascii_digit);
    let space = |i: usize| chars.get(i).is_some_and(|c| c.is_whitespace());
    let sign = |i: usize| chars.get(i).copied().is_some_and(is_currency);
    // What may stand between the digits of one number. A space does only
    // before three of them.
    let within = |i: usize| match chars.get(i) {
        Some(',' | '.' | '\'' | '’') => digit(i + 1),
        Some(_) if space(i) => (1..4).all(|n| digit(i + n)) && !digit(i + 4),
        _ => false,
    };
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if !digit(i) {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let start = i;
        while digit(i) || within(i) {
            i += 1;
        }
        let before =
            start > 0 && sign(start - 1) || start > 1 && space(start - 1) && sign(start - 2);
        // A sign with a number after it is that one's, as in `2 £5 vouchers`.
        let after = [i, i + usize::from(space(i))]
            .iter()
            .any(|&at| sign(at) && !digit(at + 1));
        if before || after {
            out.push('\0');
        } else {
            out.extend(&chars[start..i]);
        }
    }
    if out.chars().any(char::is_alphabetic) {
        out
    } else {
        name.to_owned()
    }
}

fn is_currency(c: char) -> bool {
    matches!(
        c,
        '$' | '¢' | '£' | '¤' | '¥' | '฿' | '\u{20a0}'..='\u{20cf}'
    )
}

/// Where a new element was first on screen in one run.
struct Shown<'a> {
    run: &'a Run,
    /// Its name there.
    name: String,
    /// The last event before the test's next action: a fork from here has
    /// the element on screen.
    seq: u64,
    /// How many actions the test had taken, and the element's place in the
    /// tree then: findings read in the order a person meets them.
    order: (usize, usize),
    /// The nearest named element around it, as `region "Payment"`.
    inside: Option<String>,
    actions: Vec<String>,
}

/// The findings about `node`'s screens, each with whether it says what is
/// unexercised (or that this cannot be told yet).
fn unexercised_in(
    node: &Reached,
    recordings: Recorded,
    world: Option<&World>,
    runs: &[Run],
    history: &History,
    base: &str,
) -> EngineResult<Vec<(bool, GapFinding)>> {
    let mine = |test: &str| {
        node.members.iter().any(|m| {
            // An npm or Python test is named after its package, a
            // component's after its whole target.
            let package = m.split_once(':').map_or(m.as_str(), |(_, name)| name);
            [m.as_str(), package].iter().any(|p| {
                test.strip_prefix(p)
                    .is_some_and(|rest| rest.starts_with("::"))
            })
        })
    };
    let mut recorded: BTreeSet<&str> = runs
        .iter()
        .filter_map(|r| r.test.as_deref())
        .filter(|t| mine(t))
        .collect();
    // What a test this code no longer has showed was there before, too.
    let before = recorded.clone();
    if let (true, Some(tests)) = (node.ran, &node.tests) {
        recorded.retain(|r| tests.iter().any(|t| t == r));
        if recorded.is_empty() {
            // They all ran, and none has ever driven an app.
            return Ok(vec![]);
        }
    }

    // Each test's last run on the code as it is. Only a run the build
    // driver started says what inputs it ran on.
    let mut current: BTreeMap<&str, &Run> = BTreeMap::new();
    for run in runs {
        let finished = matches!(run.outcome, RunOutcome::Pass | RunOutcome::Fail);
        let Some(test) = run.test.as_deref().filter(|t| recorded.contains(t)) else {
            continue;
        };
        if finished && run.dep_hash.as_deref() == Some(&node.hash) {
            let last = current.entry(test).or_insert(run);
            if baseline::started_before(last, run) {
                *last = run;
            }
        }
    }
    let unknown = |line: String, next: Vec<NextCall>| {
        let finding = GapFinding {
            id: id(base, &["unexercised", &node.node]),
            target: node.node.clone(),
            line,
            tests: None,
            next,
        };
        Ok(vec![(false, finding)])
    };
    if current.is_empty() && !node.ran {
        return unknown(
            format!(
                "{}: its tests have not run on this code, so whether its screens show \
                 anything new is not known yet",
                node.node
            ),
            vec![run_node(node, "record its screens as they are now")],
        );
    }
    if current.is_empty() {
        return unknown(
            format!(
                "{}: its tests ran on this code but recorded no screens, as they have \
                 before, so what is new on them is not known",
                node.node
            ),
            // `affected` would skip them: they passed, or were skipped.
            vec![NextCall {
                method: Method::TestRun,
                params: Some(json!({"selection": "all", "filter": node.members[0]})),
                why: Some("run them again where a browser is set up".into()),
            }],
        );
    }
    // A test that has not run on this code, or stopped at a failure, may
    // act on more than was seen.
    let missing: Vec<&str> = recorded
        .iter()
        .copied()
        .filter(|t| {
            !current
                .get(t)
                .is_some_and(|r| r.outcome == RunOutcome::Pass)
        })
        .collect();

    let mut controls = Controls::default();
    let mut old: Vec<Screen> = Vec::new();
    // The commit each test's baseline ran at.
    let mut baselines: HashMap<&str, &str> = HashMap::new();
    for test in &before {
        // Asked as if the test ran at the base, in any browser: they show
        // the same controls.
        let one = *current.values().next().expect("not empty");
        let at_base = Run {
            platform: one
                .platform
                .clone()
                .map(|p| Platform { browser: None, ..p }),
            test: Some((*test).to_owned()),
            commit: Some(base.to_owned()),
            changed_from: None,
            id: String::new(),
            ..one.clone()
        };
        let Some(run) = baseline::accepted(&at_base, runs, history)? else {
            continue;
        };
        baselines.insert(test, run.commit.as_deref().unwrap_or(base));
        let (screens, _) = read(recordings.store, run)?;
        old.extend(screens);
    }
    if baselines.is_empty() {
        return unknown(
            format!(
                "{}: its screens have no passing run recorded at {} or an ancestor, so what \
                 is new on them cannot be told",
                node.node,
                &base[..12]
            ),
            vec![],
        );
    }

    let mut now = Vec::new();
    for run in current.values() {
        let (screens, acts) = read(recordings.store, run)?;
        now.push((run, screens, acts));
    }
    // Every screen first: any of them can tell two controls apart.
    let screens = now.iter().flat_map(|(_, screens, _)| screens);
    for screen in old.iter().chain(screens) {
        controls.see(&screen.root);
    }
    let mut known: HashMap<Element, BTreeSet<String>> = HashMap::new();
    for screen in &old {
        visit(&screen.root, None, &mut |n, _| {
            known
                .entry(controls.of(&n.role, &n.name))
                .or_default()
                .extend(n.actions.iter().cloned());
        });
    }

    let mut acted: BTreeSet<Element> = BTreeSet::new();
    let mut shown: BTreeMap<Element, Vec<Shown>> = BTreeMap::new();
    for (run, screens, acts) in &now {
        acted.extend(acts.iter().map(|(role, name)| controls.of(role, name)));
        let mut seen: BTreeSet<Element> = BTreeSet::new();
        for (steps, screen) in screens.iter().enumerate() {
            let mut place = 0;
            visit(&screen.root, None, &mut |n, inside| {
                place += 1;
                let element = controls.of(&n.role, &n.name);
                let had = known.get(&element);
                let new = n
                    .actions
                    .iter()
                    .any(|a| had.map_or(true, |had| !had.contains(a)));
                if new && seen.insert(element.clone()) {
                    shown.entry(element).or_default().push(Shown {
                        run,
                        name: n.name.clone(),
                        seq: screen.seq,
                        order: (steps, place),
                        inside: inside.map(called),
                        actions: n.actions.clone(),
                    });
                }
            });
        }
    }
    let mut found: Vec<(Element, Vec<Shown>)> = shown
        .into_iter()
        .filter(|(element, _)| !acted.contains(element))
        .collect();
    for (_, shows) in &mut found {
        // Stable, so equals stay in the order of their tests' names.
        shows.sort_by_key(|s| s.order);
    }
    found.sort_by_key(|(_, shows)| shows[0].order);
    // The first test to show the element that can tell whether it is new.
    let baseline_of = |shows: &[Shown]| {
        shows
            .iter()
            .find_map(|s| baselines.get(s.run.test.as_deref()?).copied())
    };
    Ok(found
        .into_iter()
        .map(|(element, shows)| {
            let new = match (known.contains_key(&element), baseline_of(&shows)) {
                (true, _) => New::Action,
                (false, Some(at)) if at == base => New::Element,
                (false, Some(at)) => New::Since(at),
                (false, None) => New::Unsure,
            };
            (
                true,
                unexercised(
                    recordings, node, world, base, &element, new, &shows, &missing,
                ),
            )
        })
        .collect())
}

/// How an element compares with the baselines.
enum New<'a> {
    /// It was there, without an action it takes now.
    Action,
    /// The base did not have it.
    Element,
    /// The last baseline, at this commit before the base, did not have it.
    Since(&'a str),
    /// Only tests with no baseline show it: it is new, or on a screen no
    /// test opened before.
    Unsure,
}

#[allow(clippy::too_many_arguments)]
fn unexercised(
    recordings: Recorded,
    node: &Reached,
    world: Option<&World>,
    base: &str,
    element: &Element,
    new: New,
    shows: &[Shown],
    missing: &[&str],
) -> GapFinding {
    // The fork first: it takes the test's actions itself.
    let forked = shows.iter().find(|s| recordings.can_fork(s));
    let first = forked.unwrap_or(&shows[0]);
    let role = &element.0;
    let named = |shown: &Shown| match shown.name.as_str() {
        "" => format!("{role} with no name"),
        name => format!("{role} {name:?}"),
    };
    let what = named(first);
    let inside = match &first.inside {
        Some(outer) => format!(" in {outer}"),
        None => String::new(),
    };
    let tests: Vec<String> = shows.iter().filter_map(|s| s.run.test.clone()).collect();
    let news = match new {
        New::Element => format!("the new {what}{inside}"),
        New::Since(at) => format!("the {what}{inside}, new since {},", &at[..12]),
        New::Unsure => format!(
            "the {what}{inside}, new or on a screen no test opened at {},",
            &base[..12]
        ),
        New::Action => format!(
            "the {what}{inside}, which now takes {},",
            first.actions.join(" and ")
        ),
    };
    let unseen = match missing {
        [] => String::new(),
        [one] => format!(" so far; {one} has not passed on this code"),
        [one, rest @ ..] => format!(
            " so far; {one} and {} more have not passed on this code",
            rest.len()
        ),
    };
    let mut next: Vec<NextCall> = forked.map(fork).into_iter().collect();
    if let Some((mut call, there)) = start(world, shows) {
        if there.name != first.name {
            // It is looked for by name.
            let why = call.why.get_or_insert_with(String::new);
            *why += &format!("; in that test it is {}", named(there));
        }
        next.push(call);
    }
    GapFinding {
        id: id(base, &["unexercised", &node.node, role, &element.1]),
        target: what,
        line: format!(
            "{news} is on screen in {} and no test acts on it{unseen}",
            count(tests.len(), "test")
        ),
        tests: Some(tests),
        next,
    }
}

fn fork(shown: &Shown) -> NextCall {
    NextCall {
        method: Method::SessionFork,
        params: Some(json!({"run": shown.run.id, "seq": shown.seq})),
        why: Some("start where a test has it on screen".into()),
    }
}

/// `session.new` in the world of the test of `shows` that best brings the
/// element back: one that does not start from a snapshot, as such a session
/// cannot be promoted, and shows it after the fewest actions. With it, where
/// that test shows the element.
fn start<'a, 'r>(
    world: Option<&World>,
    shows: &'a [Shown<'r>],
) -> Option<(NextCall, &'a Shown<'r>)> {
    let starts = shows.iter().filter_map(|s| {
        let test = s.run.test.as_deref()?;
        let snapshot = world::for_session(world, Some(test)).and_then(|w| w.snapshot);
        Some((test, s, snapshot))
    });
    // The first of equals, as `shows` has them.
    let (test, shown, snapshot) =
        starts.min_by_key(|(_, s, snapshot)| (snapshot.is_some(), s.order.0))?;
    let mut why = match shown.order.0 {
        0 => "start in the world of a test that shows it as the app opens".to_owned(),
        n => format!(
            "start in the world of a test that shows it after {}, and take them first",
            count(n, "action")
        ),
    };
    if let Some(name) = snapshot {
        why += &format!(
            "; that test starts from snapshot {name}: a session restored from it cannot be \
             promoted, so write its test by hand, and one that was not has to be set up first"
        );
    }
    let call = NextCall {
        method: Method::SessionNew,
        params: Some(json!({ "test": test })),
        why: Some(why),
    };
    Some((call, shown))
}

/// `button "Pay"`.
fn called(node: &Node) -> String {
    format!("{} {:?}", node.role, node.name)
}

/// What was on screen once the app settled after one step of a test.
struct Screen {
    seq: u64,
    root: Node,
}

/// `run`'s screens, one before each action and one at its end, and the
/// elements it acted on.
fn read(store: &Store, run: &Run) -> ToolResult<(Vec<Screen>, Vec<Element>)> {
    let events = store.query(&run.id, &Query::default())?.events;
    let mut acted = Vec::new();
    let mut ends = Vec::new();
    for e in events.iter().filter(|e| e.stream == Stream::Action) {
        ends.extend(e.seq.checked_sub(1));
        let text = |key: &str| e.body.get(key).and_then(Value::as_str);
        if let (Some(role), Some(name)) = (text("role"), text("name")) {
            acted.push((role.to_owned(), name.to_owned()));
        }
    }
    ends.extend(events.last().map(|e| e.seq));
    let trees = store.trees_at(&run.id, &ends)?;
    let screens = ends
        .into_iter()
        .zip(trees)
        .filter_map(|(seq, tree)| {
            Some(Screen {
                seq,
                root: tree?.root,
            })
        })
        .collect();
    Ok((screens, acted))
}

/// Calls `f` on every node, in tree order, with the nearest named one
/// around it other than the document.
fn visit<'a>(
    node: &'a Node,
    inside: Option<&'a Node>,
    f: &mut impl FnMut(&'a Node, Option<&'a Node>),
) {
    f(node, inside);
    let named = !node.name.is_empty() && node.role != "document";
    let inside = if named { Some(node) } else { inside };
    for child in &node.children {
        visit(child, inside, f);
    }
}
