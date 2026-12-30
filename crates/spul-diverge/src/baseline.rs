//! The accepted baseline: the last passing run of the same test at the
//! nearest ancestor commit of the run's commit, never chosen by branch name.
//! For want of one, the last pass on changed files.

use std::{cmp::Reverse, collections::HashMap, path::PathBuf, process::Command};

use spul_protocol::{
    protocol::PlatformName,
    timeline::{Run, RunOutcome},
    tool::{ToolError, ToolResult},
};

/// Commit ancestry, as the repository's history has it.
pub trait Ancestry {
    /// How many commits `commit` is ahead of `ancestor`: 0 when they are the
    /// same commit, `None` when `ancestor` is not an ancestor of `commit` or
    /// either is unknown.
    fn distance(&self, ancestor: &str, commit: &str) -> ToolResult<Option<u64>>;
}

/// What `run` is compared with when the caller names no baseline. For a run
/// on changed files that is the last pass before it on the same inputs, then
/// the [`accepted`] baseline, then the last pass before it on [`changed`]
/// files; a run of a commit's code has the last two. See `spec/diverge.md`.
pub fn of<'a>(run: &Run, runs: &'a [Run], ancestry: &dyn Ancestry) -> ToolResult<Option<&'a Run>> {
    if run.commit.is_none() && run.dep_hash.is_some() {
        let same = before(run, runs).find(|c| c.dep_hash == run.dep_hash);
        if same.is_some() {
            return Ok(same);
        }
    }
    match accepted(run, runs, ancestry)? {
        Some(found) => Ok(Some(found)),
        None => changed(run, runs, ancestry),
    }
}

/// The passes `run` can be compared with that started before it, the last
/// first. Of runs that started together, the earlier in `runs` is before.
fn before<'a>(run: &Run, runs: &'a [Run]) -> impl Iterator<Item = &'a Run> {
    let here = runs.iter().position(|r| r.id == run.id);
    let start = |r: &Run, at: usize| (instant(&r.started_at), at);
    let own = start(run, here.unwrap_or(0));
    let mut passes: Vec<_> = runs
        .iter()
        .enumerate()
        .filter(|(_, c)| run.test.is_some() && comparable(run, c))
        .map(|(at, c)| (start(c, at), c))
        .filter(|(at, _)| *at < own)
        .collect();
    passes.sort_by_key(|(at, _)| Reverse(*at));
    passes.into_iter().map(|(_, c)| c)
}

/// The commit `run`'s code is, or was changed from.
fn started_from(run: &Run) -> Option<&str> {
    run.commit.as_deref().or(run.changed_from.as_deref())
}

/// Whether `candidate` is a pass of `run`'s test where `run` ran: on its
/// platform and in its browser, as far as both say.
fn comparable(run: &Run, candidate: &Run) -> bool {
    candidate.id != run.id
        && candidate.outcome == RunOutcome::Pass
        && candidate.test == run.test
        && place(candidate).0 == place(run).0
        && match (place(candidate).1, place(run).1) {
            (Some(a), Some(b)) => a == b,
            _ => true,
        }
}

/// The platform `run`'s app ran on, and the browser where the run says it.
fn place(run: &Run) -> (PlatformName, Option<&str>) {
    let platform = run.platform.as_ref();
    (
        platform.map_or(PlatformName::Web, |p| p.name),
        platform.and_then(|p| p.browser.as_deref()),
    )
}

/// The last pass of `run`'s test that started before it on code that is no
/// commit's: changed from `run`'s own commit or an ancestor of it, or from
/// none, as outside a repository.
fn changed<'a>(run: &Run, runs: &'a [Run], ancestry: &dyn Ancestry) -> ToolResult<Option<&'a Run>> {
    for candidate in before(run, runs).filter(|c| c.commit.is_none()) {
        let near = match (candidate.changed_from.as_deref(), started_from(run)) {
            (None, _) => true,
            (Some(_), None) => false,
            (Some(at), Some(commit)) => ancestry.distance(at, commit)?.is_some(),
        };
        if near {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

/// The accepted baseline for `run` among `runs`, or `None` when the run has
/// no test, neither is of a commit's code nor was changed from one, or no
/// run qualifies.
pub fn accepted<'a>(
    run: &Run,
    runs: &'a [Run],
    ancestry: &dyn Ancestry,
) -> ToolResult<Option<&'a Run>> {
    let (Some(_), Some(commit)) = (&run.test, started_from(run)) else {
        return Ok(None);
    };
    // Many runs share a commit: ask the history about each commit once.
    let mut distances: HashMap<&str, Option<u64>> = HashMap::new();
    let mut best: Option<(u64, &Run)> = None;
    for candidate in runs {
        let Some(at) = candidate.commit.as_deref() else {
            continue;
        };
        if !comparable(run, candidate) {
            continue;
        }
        let distance = match distances.get(at) {
            Some(d) => *d,
            None => {
                let d = ancestry.distance(at, commit)?;
                distances.insert(at, d);
                d
            }
        };
        let Some(distance) = distance else { continue };
        // Nearest commit first; then the last run there by start time, and
        // among runs that started together, the later one in `runs`.
        let better = best.map_or(true, |(d, b)| {
            (distance, Reverse(instant(&candidate.started_at)))
                <= (d, Reverse(instant(&b.started_at)))
        });
        if better {
            best = Some((distance, candidate));
        }
    }
    Ok(best.map(|(_, r)| r))
}

/// How many passes of a test at a commit in a browser are kept: the last is the accepted
/// baseline there, and the one before it is the last pass's own baseline.
const KEPT_PASSES: usize = 2;

/// The passing runs that can never be an accepted baseline again, in the
/// order of `runs`: every pass of a test at a commit in a browser behind the last
/// [`KEPT_PASSES`], ordered as [`accepted`] orders them (by start time as an
/// instant, then by position in `runs`). Runs without a test or a commit,
/// and runs that did not pass, are never superseded.
pub fn superseded(runs: &[Run]) -> Vec<&Run> {
    // Each pass of a test at a commit in a browser, by (start instant,
    // position).
    type Ranked = Vec<(Option<i128>, usize)>;
    type Kept<'a> = (&'a str, &'a str, (PlatformName, Option<&'a str>));
    let mut passes: HashMap<Kept, Ranked> = HashMap::new();
    for (i, run) in runs.iter().enumerate() {
        if let (RunOutcome::Pass, Some(test), Some(commit)) = (run.outcome, &run.test, &run.commit)
        {
            passes
                .entry((test, commit, place(run)))
                .or_default()
                .push((instant(&run.started_at), i));
        }
    }
    let mut gone: Vec<usize> = passes
        .into_values()
        .flat_map(|mut ranked| {
            ranked.sort_by(|a, b| b.cmp(a));
            ranked.into_iter().skip(KEPT_PASSES).map(|(_, i)| i)
        })
        .collect();
    gone.sort_unstable();
    gone.into_iter().map(|i| &runs[i]).collect()
}

/// Whether `a` started before `b`, by the instants their start times name.
pub fn started_before(a: &Run, b: &Run) -> bool {
    instant(&a.started_at) < instant(&b.started_at)
}

/// An RFC 3339 time as nanoseconds since 1970 in UTC, so times with
/// fractions or offsets order correctly. `None`, for a time that does not
/// parse, orders before every time.
fn instant(s: &str) -> Option<i128> {
    let num = |r: std::ops::Range<usize>| -> Option<i128> {
        let part = s.get(r)?;
        part.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, mi, sec) = (num(11..13)?, num(14..16)?, num(17..19)?);
    let mut rest = s.get(19..)?;
    let mut nanos = 0i128;
    if let Some(frac) = rest.strip_prefix('.') {
        let digits = frac.bytes().take_while(u8::is_ascii_digit).count();
        let padded = format!("{:0<9}", &frac[..digits.min(9)]);
        nanos = padded.parse().ok()?;
        rest = &frac[digits..];
    }
    let offset = match rest {
        "Z" | "z" => 0,
        _ => {
            let sign = match rest.as_bytes().first()? {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let (oh, om) = rest.get(1..)?.split_once(':')?;
            sign * (oh.parse::<i128>().ok()? * 3600 + om.parse::<i128>().ok()? * 60)
        }
    };
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((mo + 9) % 12) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs = days * 86_400 + h * 3600 + mi * 60 + sec - offset;
    Some(secs * 1_000_000_000 + nanos)
}

/// [`Ancestry`] from a git repository, by running `git`.
#[derive(Debug, Clone)]
pub struct Git {
    root: PathBuf,
}

impl Git {
    /// The repository at (or above) `root`.
    pub fn new(root: impl Into<PathBuf>) -> Git {
        Git { root: root.into() }
    }
}

/// What code a run started on: a commit's, or files changed from one.
/// Neither outside a repository, or before its first commit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CheckedOut {
    pub commit: Option<String>,
    pub changed_from: Option<String>,
}

impl Git {
    /// The code checked out: [`Git::clean_head`], or where that is none, the
    /// commit that it was changed from.
    pub fn checked_out(&self) -> CheckedOut {
        let commit = self.clean_head();
        CheckedOut {
            changed_from: commit.is_none().then(|| self.head()).flatten(),
            commit,
        }
    }

    /// The commit checked out, in full, or `None` outside a repository or
    /// before its first commit.
    pub fn head(&self) -> Option<String> {
        let out = Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args(["rev-parse", "--verify", "-q", "HEAD^{commit}"])
            .output()
            .ok()?;
        let id = String::from_utf8(out.stdout).ok()?.trim().to_string();
        (out.status.success() && !id.is_empty()).then_some(id)
    }

    /// [`Git::head`] when no tracked file differs from it, so the run is of
    /// that commit's code; `None` otherwise. Untracked files do not count.
    pub fn clean_head(&self) -> Option<String> {
        let status = Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args(["status", "--porcelain", "--untracked-files=no"])
            .output()
            .ok()?;
        (status.status.success() && status.stdout.is_empty())
            .then(|| self.head())
            .flatten()
    }

    fn is_repo(&self) -> ToolResult<bool> {
        Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args(["rev-parse", "--git-dir"])
            .output()
            .map(|o| o.status.success())
            .map_err(|e| ToolError::Internal(format!("run git: {e}")))
    }
}

impl Ancestry for Git {
    fn distance(&self, ancestor: &str, commit: &str) -> ToolResult<Option<u64>> {
        // Only a full commit id: a short one or a name could resolve
        // through a branch, and baselines are never chosen by branch name.
        let plain = |c: &str| {
            matches!(c.len(), 40 | 64) && c.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        };
        if !plain(ancestor) || !plain(commit) {
            return Ok(None);
        }
        let git = |args: &[&str]| {
            Command::new("git")
                .arg("-C")
                .arg(&self.root)
                .args(args)
                .output()
                .map_err(|e| ToolError::Internal(format!("run git: {e}")))
        };
        let failed = |what: &str, out: &std::process::Output| {
            ToolError::Internal(format!(
                "git {what} in {}: {}",
                self.root.display(),
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        };
        let is_ancestor = git(&["merge-base", "--is-ancestor", ancestor, commit])?;
        match is_ancestor.status.code() {
            Some(0) => {}
            Some(1) => return Ok(None),
            _ => {
                // A commit this repository does not have is no ancestor;
                // anything else (no repository, a broken one) is the tool's.
                if self.is_repo()? {
                    for c in [ancestor, commit] {
                        let has = git(&["cat-file", "-e", &format!("{c}^{{commit}}")])?;
                        if !has.status.success() {
                            return Ok(None);
                        }
                    }
                }
                return Err(failed("merge-base", &is_ancestor));
            }
        }
        let count = git(&["rev-list", "--count", &format!("{ancestor}..{commit}")])?;
        if !count.status.success() {
            return Err(failed("rev-list", &count));
        }
        String::from_utf8_lossy(&count.stdout)
            .trim()
            .parse()
            .map(Some)
            .map_err(|e| ToolError::Internal(format!("git rev-list count: {e}")))
    }
}
