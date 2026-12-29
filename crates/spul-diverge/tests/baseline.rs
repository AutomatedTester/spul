mod common;

use std::{collections::HashMap, path::Path, process::Command};

use common::run;
use spul_diverge::baseline::{self, accepted, Ancestry, CheckedOut, Git};
use spul_protocol::{
    protocol::{Platform, PlatformName},
    timeline::{Run, RunOutcome},
    tool::ToolResult,
};

/// A linear history c0 <- c1 <- c2 <- c3, plus a side branch s1 off c1.
struct History(HashMap<&'static str, Vec<&'static str>>);

impl History {
    fn new() -> History {
        History(HashMap::from([
            ("c0", vec!["c0"]),
            ("c1", vec!["c1", "c0"]),
            ("c2", vec!["c2", "c1", "c0"]),
            ("c3", vec!["c3", "c2", "c1", "c0"]),
            ("s1", vec!["s1", "c1", "c0"]),
        ]))
    }
}

impl Ancestry for History {
    fn distance(&self, ancestor: &str, commit: &str) -> ToolResult<Option<u64>> {
        Ok(self
            .0
            .get(commit)
            .and_then(|line| line.iter().position(|c| *c == ancestor))
            .map(|d| d as u64))
    }
}

fn at(id: &str, test: &str, commit: &str, outcome: RunOutcome, started: &str) -> Run {
    Run {
        test: Some(test.into()),
        commit: Some(commit.into()),
        started_at: format!("2026-12-20T{started}Z"),
        ..run(id, outcome)
    }
}

#[test]
fn the_last_passing_run_of_the_test_at_the_nearest_ancestor_commit() {
    let me = at("r9", "t", "c3", RunOutcome::Fail, "12:00:00");
    let runs = vec![
        at("r1", "t", "c0", RunOutcome::Pass, "09:00:00"),
        at("r2", "t", "c1", RunOutcome::Pass, "10:00:00"),
        at("r3", "t", "c1", RunOutcome::Pass, "10:30:00"),
        at("r4", "t", "c2", RunOutcome::Fail, "11:00:00"),
        at("r5", "other", "c2", RunOutcome::Pass, "11:00:00"),
        at("r6", "t", "s1", RunOutcome::Pass, "11:30:00"),
        me.clone(),
    ];
    let found = accepted(&me, &runs, &History::new()).unwrap();
    assert_eq!(found.map(|r| r.id.as_str()), Some("r3"));
}

#[test]
fn a_passing_run_at_the_same_commit_is_the_nearest() {
    let me = at("r9", "t", "c2", RunOutcome::Fail, "12:00:00");
    let runs = vec![
        at("r1", "t", "c1", RunOutcome::Pass, "11:00:00"),
        at("r2", "t", "c2", RunOutcome::Pass, "10:00:00"),
        me.clone(),
    ];
    let found = accepted(&me, &runs, &History::new()).unwrap();
    assert_eq!(found.map(|r| r.id.as_str()), Some("r2"));
}

#[test]
fn the_run_is_never_its_own_baseline() {
    let me = at("r9", "t", "c2", RunOutcome::Pass, "12:00:00");
    let found = accepted(&me, std::slice::from_ref(&me), &History::new()).unwrap();
    assert_eq!(found, None);
}

#[test]
fn no_baseline_without_a_test_a_commit_or_a_passing_ancestor() {
    let runs = vec![at("r1", "t", "c3", RunOutcome::Pass, "09:00:00")];
    let me = at("r9", "t", "c1", RunOutcome::Fail, "12:00:00");
    assert_eq!(accepted(&me, &runs, &History::new()).unwrap(), None);
    let mut untested = at("r9", "t", "c3", RunOutcome::Fail, "12:00:00");
    untested.test = None;
    assert_eq!(accepted(&untested, &runs, &History::new()).unwrap(), None);
    let mut uncommitted = at("r9", "t", "c3", RunOutcome::Fail, "12:00:00");
    uncommitted.commit = None;
    assert_eq!(
        accepted(&uncommitted, &runs, &History::new()).unwrap(),
        None
    );
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

#[test]
fn git_counts_commits_back_to_an_ancestor() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    git(d, &["init", "-q"]);
    let mut commits = vec![];
    for i in 0..3 {
        git(
            d,
            &["commit", "-q", "--allow-empty", "-m", &format!("c{i}")],
        );
        commits.push(git(d, &["rev-parse", "HEAD"]));
    }
    git(d, &["checkout", "-q", "-b", "side", &commits[0]]);
    git(d, &["commit", "-q", "--allow-empty", "-m", "s1"]);
    let side = git(d, &["rev-parse", "HEAD"]);

    let g = Git::new(d);
    assert_eq!(g.distance(&commits[0], &commits[2]).unwrap(), Some(2));
    assert_eq!(g.distance(&commits[2], &commits[2]).unwrap(), Some(0));
    assert_eq!(g.distance(&commits[2], &commits[0]).unwrap(), None);
    assert_eq!(g.distance(&side, &commits[2]).unwrap(), None);
    let unknown = "0".repeat(40);
    assert_eq!(g.distance(&unknown, &commits[2]).unwrap(), None);
}

#[test]
fn runs_started_in_the_same_second_go_by_their_order_in_the_store() {
    let me = at("r10", "t", "c2", RunOutcome::Fail, "12:00:00");
    let runs = vec![
        at("r8", "t", "c2", RunOutcome::Pass, "11:00:00"),
        at("r9", "t", "c2", RunOutcome::Pass, "11:00:00"),
        at("r11", "t", "c2", RunOutcome::Pass, "11:00:00"),
        me.clone(),
    ];
    let found = accepted(&me, &runs, &History::new()).unwrap();
    assert_eq!(found.map(|r| r.id.as_str()), Some("r11"));
}

#[test]
fn git_takes_only_full_commit_ids_never_names() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    git(d, &["init", "-q"]);
    git(d, &["commit", "-q", "--allow-empty", "-m", "c0"]);
    let c0 = git(d, &["rev-parse", "HEAD"]);
    git(d, &["commit", "-q", "--allow-empty", "-m", "c1"]);
    let c1 = git(d, &["rev-parse", "HEAD"]);
    // A branch whose name is hex: never chosen by name.
    git(d, &["branch", "cafe", &c0]);
    let g = Git::new(d);
    for name in ["cafe", "HEAD", "--all", &c0[..12], &c0.to_uppercase()] {
        assert_eq!(g.distance(name, &c1).unwrap(), None, "{name}");
    }
    assert_eq!(g.distance(&c0, &c1).unwrap(), Some(1));
}

#[test]
fn git_failing_is_a_tool_error_not_no_baseline() {
    let dir = tempfile::tempdir().unwrap();
    let g = Git::new(dir.path().join("not-a-repo"));
    let (a, b) = ("1".repeat(40), "2".repeat(40));
    assert!(g.distance(&a, &b).is_err());
}

#[test]
fn git_names_the_commit_checked_out() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    assert_eq!(Git::new(d).head(), None);
    git(d, &["init", "-q"]);
    assert_eq!(Git::new(d).head(), None, "no commit yet");
    git(d, &["commit", "-q", "--allow-empty", "-m", "c0"]);
    let c0 = git(d, &["rev-parse", "HEAD"]);
    assert_eq!(Git::new(d).head(), Some(c0));
}

#[test]
fn git_names_no_commit_when_tracked_files_changed() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    git(d, &["init", "-q"]);
    std::fs::write(d.join("a.txt"), "a").unwrap();
    git(d, &["add", "a.txt"]);
    git(d, &["commit", "-q", "-m", "c0"]);
    let c0 = git(d, &["rev-parse", "HEAD"]);
    // An untracked file is not part of what was built from the commit.
    std::fs::write(d.join("scratch.txt"), "s").unwrap();
    assert_eq!(Git::new(d).clean_head(), Some(c0));
    std::fs::write(d.join("a.txt"), "changed").unwrap();
    assert_eq!(Git::new(d).clean_head(), None);
}

// ---------------------------------------------------------------- pruning

use spul_diverge::baseline::superseded;

fn ids<'a>(runs: impl IntoIterator<Item = &'a Run>) -> Vec<&'a str> {
    runs.into_iter().map(|r| r.id.as_str()).collect()
}

#[test]
fn only_passes_behind_the_last_two_of_a_test_at_a_commit_are_superseded() {
    let runs = vec![
        at("r1", "t", "c2", RunOutcome::Pass, "09:00:00"),
        at("r2", "t", "c2", RunOutcome::Pass, "10:00:00"),
        at("r3", "t", "c2", RunOutcome::Pass, "11:00:00"),
        at("r4", "t", "c2", RunOutcome::Pass, "12:00:00"),
        at("r5", "t", "c2", RunOutcome::Fail, "08:00:00"),
        at("r6", "u", "c2", RunOutcome::Pass, "08:00:00"),
        at("r7", "t", "c1", RunOutcome::Pass, "08:00:00"),
        at("r8", "t", "c2", RunOutcome::ToolError, "07:00:00"),
    ];
    assert_eq!(ids(superseded(&runs)), ["r1", "r2"]);
}

#[test]
fn superseded_orders_runs_as_the_baseline_does() {
    // Same second: the later run in the store is the later run. Fractions
    // and offsets compare as instants.
    let runs = vec![
        at("x", "t", "c2", RunOutcome::Pass, "10:00:00"),
        at("y", "t", "c2", RunOutcome::Pass, "10:00:00"),
        at("z", "t", "c2", RunOutcome::Pass, "10:00:00"),
        Run {
            started_at: "2026-12-20T11:00:00+02:00".into(),
            ..at("w", "t", "c2", RunOutcome::Pass, "00:00:00")
        },
        at("v", "t", "c2", RunOutcome::Pass, "10:00:00.5"),
    ];
    // By instant: w (09:00Z) < x = y = z (10:00Z) < v (10:00:00.5Z).
    assert_eq!(ids(superseded(&runs)), ["x", "y", "w"]);
}

#[test]
fn removing_superseded_runs_never_changes_an_accepted_baseline() {
    let commits = ["c0", "c1", "c2", "c3", "s1"];
    let outcomes = [RunOutcome::Pass, RunOutcome::Fail, RunOutcome::Pass];
    let times = ["09:00:00", "09:00:00", "10:00:00", "08:30:00"];
    let mut runs = vec![];
    for i in 0..60 {
        runs.push(at(
            &format!("r{i:02}"),
            ["t", "u"][i % 2],
            commits[i % 5],
            outcomes[i % 3],
            times[i % 4],
        ));
    }
    let gone: Vec<String> = superseded(&runs).iter().map(|r| r.id.clone()).collect();
    assert!(!gone.is_empty());
    let kept: Vec<Run> = runs
        .iter()
        .filter(|r| !gone.contains(&r.id))
        .cloned()
        .collect();
    let h = History::new();
    for run in &kept {
        let before = accepted(run, &runs, &h).unwrap().map(|r| r.id.clone());
        let after = accepted(run, &kept, &h).unwrap().map(|r| r.id.clone());
        assert_eq!(before, after, "{}", run.id);
    }
}

/// A run on files changed from `commit`, or on ones no commit is known of.
fn changed(id: &str, commit: Option<&str>, outcome: RunOutcome, started: &str) -> Run {
    Run {
        commit: None,
        changed_from: commit.map(str::to_owned),
        ..at(id, "t", "", outcome, started)
    }
}

fn within(browser: &str, run: Run) -> Run {
    Run {
        platform: Some(Platform {
            name: PlatformName::Web,
            browser: Some(browser.into()),
            version: None,
            form: None,
        }),
        ..run
    }
}

fn found<'a>(run: &Run, runs: &'a [Run]) -> Option<&'a str> {
    let found = baseline::of(run, runs, &History::new()).unwrap();
    found.map(|r| r.id.as_str())
}

#[test]
fn a_run_on_changed_files_has_the_baseline_of_the_commit_they_started_from() {
    let me = changed("r9", Some("c2"), RunOutcome::Fail, "12:00:00");
    let runs = vec![
        at("r1", "t", "c1", RunOutcome::Pass, "09:00:00"),
        at("r2", "t", "c2", RunOutcome::Pass, "10:00:00"),
        at("r3", "t", "c3", RunOutcome::Pass, "11:00:00"),
        changed("r4", Some("c2"), RunOutcome::Pass, "11:30:00"),
    ];
    assert_eq!(found(&me, &runs), Some("r2"));
}

#[test]
fn with_no_pass_at_a_commit_it_is_the_last_one_before_on_changed_files() {
    let runs = vec![
        changed("r1", Some("c1"), RunOutcome::Pass, "09:00:00"),
        changed("r2", Some("c1"), RunOutcome::Pass, "10:00:00"),
        changed("r3", Some("c1"), RunOutcome::Fail, "10:30:00"),
        changed("r4", Some("s1"), RunOutcome::Pass, "11:00:00"),
        changed("r5", Some("c2"), RunOutcome::Pass, "13:00:00"),
    ];
    let me = changed("r9", Some("c2"), RunOutcome::Fail, "12:00:00");
    assert_eq!(found(&me, &runs), Some("r2"), "s1 is no ancestor, r5 later");
    let me = at("r9", "t", "c2", RunOutcome::Fail, "12:00:00");
    assert_eq!(found(&me, &runs), Some("r2"), "committed since");
    let me = changed("r9", Some("c0"), RunOutcome::Fail, "12:00:00");
    assert_eq!(found(&me, &runs), None);
}

#[test]
fn before_a_first_commit_it_is_the_last_pass() {
    let runs = vec![
        changed("r1", None, RunOutcome::Pass, "09:00:00"),
        changed("r2", None, RunOutcome::Pass, "10:00:00"),
    ];
    let me = changed("r9", None, RunOutcome::Fail, "12:00:00");
    assert_eq!(found(&me, &runs), Some("r2"));
    let me = at("r9", "t", "c0", RunOutcome::Fail, "12:00:00");
    assert_eq!(found(&me, &runs), Some("r2"), "committed since");
}

#[test]
fn a_baseline_is_from_the_same_browser_and_platform() {
    let pass = |id, commit| at(id, "t", commit, RunOutcome::Pass, "09:00:00");
    let native = Run {
        platform: Some(Platform {
            name: PlatformName::Ios,
            browser: None,
            version: None,
            form: None,
        }),
        ..pass("r4", "c3")
    };
    let runs = vec![
        pass("r1", "c0"),
        within("firefox", pass("r2", "c1")),
        within("chrome", pass("r3", "c2")),
        native,
    ];
    let me = at("r9", "t", "c3", RunOutcome::Fail, "12:00:00");
    assert_eq!(found(&within("firefox", me.clone()), &runs), Some("r2"));
    assert_eq!(found(&within("chrome", me.clone()), &runs), Some("r3"));
    assert_eq!(found(&me, &runs), Some("r3"), "one that says no browser");
    let old = &runs[..1];
    assert_eq!(found(&within("chrome", me), old), Some("r1"));
}

#[test]
fn passes_in_one_browser_do_not_supersede_those_in_another() {
    let pass = |id, time| at(id, "t", "c2", RunOutcome::Pass, time);
    let runs = vec![
        within("firefox", pass("f", "08:00:00")),
        within("chrome", pass("a", "09:00:00")),
        within("chrome", pass("b", "10:00:00")),
        within("chrome", pass("c", "11:00:00")),
    ];
    assert_eq!(ids(superseded(&runs)), ["a"]);
}

#[test]
fn git_says_which_commit_changed_files_started_from() {
    let dir = tempfile::tempdir().unwrap();
    let git = Git::new(dir.path());
    assert_eq!(git.checked_out(), CheckedOut::default(), "no repository");
    let run = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir.path())
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
    };
    run(&["init", "-q"]);
    assert_eq!(git.checked_out(), CheckedOut::default(), "no commit yet");
    std::fs::write(dir.path().join("a"), "1").unwrap();
    run(&["add", "a"]);
    run(&["commit", "-q", "--no-gpg-sign", "-m", "a"]);
    let head = git.head();
    assert!(head.is_some());
    let clean = git.checked_out();
    assert_eq!((clean.commit, clean.changed_from), (head.clone(), None));
    std::fs::write(dir.path().join("a"), "2").unwrap();
    let edited = git.checked_out();
    assert_eq!((edited.commit, edited.changed_from), (None, head));
}

#[test]
fn an_earlier_pass_on_the_same_inputs_goes_before_a_commit_s() {
    let on = |hash: &str, run: Run| Run {
        dep_hash: Some(hash.into()),
        ..run
    };
    let runs = vec![
        on("old", at("r1", "t", "c2", RunOutcome::Pass, "09:00:00")),
        on(
            "new",
            changed("r2", Some("c2"), RunOutcome::Pass, "10:00:00"),
        ),
        on(
            "other",
            changed("r3", Some("c2"), RunOutcome::Pass, "10:30:00"),
        ),
    ];
    let me = on(
        "new",
        changed("r9", Some("c2"), RunOutcome::Fail, "12:00:00"),
    );
    assert_eq!(found(&me, &runs), Some("r2"), "no change did it");
    let me = on(
        "newer",
        changed("r9", Some("c2"), RunOutcome::Fail, "12:00:00"),
    );
    assert_eq!(found(&me, &runs), Some("r1"));
}

/// Start times are in whole seconds.
#[test]
fn of_runs_that_started_together_the_first_in_the_store_is_before() {
    let runs = vec![
        changed("r1", None, RunOutcome::Pass, "09:00:00"),
        changed("r2", None, RunOutcome::Pass, "12:00:00"),
        changed("r3", None, RunOutcome::Fail, "12:00:00"),
        changed("r4", None, RunOutcome::Pass, "12:00:00"),
    ];
    assert_eq!(found(&runs[2], &runs), Some("r2"));
}
