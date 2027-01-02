//! The order tests run in, and what a failure keeps from running.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use spul_build::{
    driver::{Driver, Report},
    impact::Edits,
    BuildAdapter, Target, TargetKind,
};
use spul_protocol::{
    protocol::{ItemOutcome, Outcome, RunItem, Selection, TestRunParams},
    tool::{ToolError, ToolResult},
};

/// `x:lib` <- `x:mid` <- `x:suite`, and `x:other` <- `x:lone`. The suite
/// and lone run in the world. A node's tests do what its file says.
#[derive(Clone)]
struct Fake {
    root: PathBuf,
    ran: Arc<Mutex<Vec<String>>>,
}

impl BuildAdapter for Fake {
    fn name(&self) -> &str {
        "fake"
    }
    fn targets(&self) -> ToolResult<Vec<Target>> {
        let target = |(name, deps): (&str, &[&str])| Target {
            id: format!("x:{name}"),
            kind: TargetKind::Library,
            inputs: vec![self.root.join(name)],
            deps: deps.iter().map(|d| format!("x:{d}")).collect(),
            stamps: vec![],
        };
        let all: [(&str, &[&str]); 5] = [
            ("lib", &[]),
            ("mid", &["lib"]),
            ("suite", &["mid"]),
            ("other", &[]),
            ("lone", &["other"]),
        ];
        Ok(all.into_iter().map(target).collect())
    }
    fn build(&self, _: &[String]) -> ToolResult<Vec<RunItem>> {
        Ok(vec![])
    }
    fn test(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        let id = &targets[0];
        self.ran.lock().unwrap().push(id.clone());
        let file = self.root.join(id.trim_start_matches("x:"));
        let item = |name: &str, outcome| RunItem {
            name: format!("{id}::{name}"),
            outcome,
            reason: None,
            error_code: None,
            details: None,
        };
        match fs::read_to_string(file).unwrap().as_str() {
            "fail unless again" if !self.root.join("again").exists() => {
                Ok(vec![item("one", ItemOutcome::Fail)])
            }
            "crash" => Err(ToolError::Internal("runner crashed".into())),
            "fail" => Ok(vec![
                item("one", ItemOutcome::Pass),
                item("two", ItemOutcome::Fail),
            ]),
            _ => Ok(vec![item("one", ItemOutcome::Pass)]),
        }
    }
}

struct Repo {
    dir: tempfile::TempDir,
    fake: Fake,
}

impl Repo {
    fn new() -> Repo {
        let dir = tempfile::tempdir().unwrap();
        let fake = Fake {
            root: dir.path().to_path_buf(),
            ran: Arc::default(),
        };
        let repo = Repo { dir, fake };
        for name in ["lib", "mid", "suite", "other", "lone"] {
            repo.write(name, "pass");
        }
        repo.write(
            "spul.toml",
            "[build.targets.\"x:suite\"]\nworld = true\n[build.targets.\"x:lone\"]\nworld = true\n",
        );
        repo
    }
    fn root(&self) -> &Path {
        self.dir.path()
    }
    fn write(&self, name: &str, text: &str) {
        fs::write(self.root().join(name), text).unwrap();
    }
    fn driver(&self) -> Driver {
        Driver::new(self.root()).with_adapter(self.fake.clone())
    }
    /// Runs the tests, and says which nodes ran, in order.
    fn test(&self, selection: Selection) -> (Report, Vec<String>) {
        self.test_only(selection, None)
    }
    fn test_only(&self, selection: Selection, filter: Option<&str>) -> (Report, Vec<String>) {
        let params = TestRunParams {
            selection,
            filter: filter.map(str::to_string),
            max_bytes: None,
        };
        let report = self.driver().test(&params).unwrap();
        (report, std::mem::take(&mut self.fake.ran.lock().unwrap()))
    }
    fn blocked(&self) -> Vec<(String, String, String)> {
        let edits = Edits {
            files: vec!["lib".into(), "other".into()],
            config: None,
        };
        let reached = self.driver().reached(&edits).unwrap();
        reached
            .into_iter()
            .flat_map(|r| {
                r.blocked
                    .into_iter()
                    .map(move |b| (r.node.clone(), b.node, b.test))
            })
            .collect()
    }
}

fn skipped(report: &Report) -> Vec<(&str, &str)> {
    let skipped = |i: &&RunItem| i.outcome == ItemOutcome::Skipped;
    report
        .items
        .iter()
        .filter(skipped)
        .map(|i| (i.name.as_str(), i.reason.as_deref().unwrap()))
        .collect()
}

#[test]
fn tests_that_drive_an_app_run_after_the_ones_that_need_no_world() {
    let repo = Repo::new();
    let (report, ran) = repo.test(Selection::All);
    assert_eq!(report.outcome, Outcome::Pass);
    let at = |id: &str| ran.iter().position(|r| r == id).unwrap();
    for early in ["x:lib", "x:mid", "x:other"] {
        for late in ["x:suite", "x:lone"] {
            assert!(at(early) < at(late), "{ran:?}");
        }
    }
}

#[test]
fn a_failure_blocks_the_app_tests_above_it_until_it_is_fixed() {
    let repo = Repo::new();
    repo.test(Selection::Affected);
    repo.write("lib", "fail");
    repo.write("other", "changed");
    let (report, ran) = repo.test(Selection::Affected);
    assert_eq!(report.outcome, Outcome::Fail);
    // Tests with no world run whatever fails; lone is above no failure.
    assert_eq!(ran.len(), 4, "{ran:?}");
    assert!(!ran.contains(&"x:suite".to_string()));
    assert_eq!(
        skipped(&report),
        [("x:suite::one", "blocked: x:lib failed first, at x:lib::two")]
    );
    let blocked = |node: &str| {
        let [a, b, c] = [node, "x:lib", "x:lib::two"].map(str::to_string);
        (a, b, c)
    };
    assert_eq!(repo.blocked(), [blocked("x:suite")]);

    // A skip is not a pass: once lib is fixed, the suite runs.
    repo.write("lib", "fixed");
    assert_eq!(repo.blocked(), [], "that was other code");
    let (report, ran) = repo.test(Selection::Affected);
    assert_eq!(report.outcome, Outcome::Pass);
    assert_eq!(ran, ["x:lib", "x:mid", "x:suite"]);
    assert_eq!(repo.blocked(), []);
}

#[test]
fn a_block_goes_once_what_failed_passes_on_the_same_code() {
    let repo = Repo::new();
    repo.write("lib", "fail unless again");
    repo.test(Selection::Affected);
    assert_eq!(repo.blocked().len(), 1);
    repo.write("again", "");
    let (_, ran) = repo.test_only(Selection::Affected, Some("x:lib"));
    assert_eq!(ran, ["x:lib"]);
    assert_eq!(repo.blocked(), []);
}

#[test]
fn a_suite_that_ran_on_this_code_is_not_said_to_be_kept_from_it() {
    let repo = Repo::new();
    repo.write("lib", "fail");
    repo.write("suite", "fail");
    repo.test(Selection::All);
    let (report, ran) = repo.test(Selection::Affected);
    assert!(!ran.contains(&"x:suite".to_string()), "{ran:?}");
    let why = "blocked: x:lib failed first, at x:lib::two; it failed when last run on this code";
    assert_eq!(
        skipped(&report)
            .into_iter()
            .filter(|(name, _)| name.starts_with("x:suite"))
            .collect::<Vec<_>>(),
        [("x:suite::one", why), ("x:suite::two", why)]
    );
    assert_eq!(repo.blocked(), []);
}

#[test]
fn each_failure_of_its_own_is_a_cause_and_one_below_another_is_not() {
    let repo = Repo::new();
    let toml = fs::read_to_string(repo.root().join("spul.toml")).unwrap();
    let both = toml.replacen("world = true", "world = true\ndeps = [\"x:other\"]", 1);
    repo.write("spul.toml", &both);
    for name in ["lib", "mid", "other"] {
        repo.write(name, "fail");
    }
    repo.test(Selection::Affected);
    let suite = repo.blocked().into_iter().filter(|(n, ..)| n == "x:suite");
    assert_eq!(
        suite.map(|(_, by, _)| by).collect::<Vec<_>>(),
        ["x:lib", "x:other"]
    );
}

#[test]
fn a_failure_put_back_as_it_was_leaves_nothing_blocked() {
    let repo = Repo::new();
    repo.test(Selection::Affected);
    repo.write("lib", "fail");
    repo.test(Selection::Affected);
    repo.write("lib", "pass");
    let (_, ran) = repo.test(Selection::Affected);
    // The suite last passed on this code, and was only blocked since.
    assert_eq!(ran, ["x:lib", "x:mid"]);
    assert_eq!(repo.blocked(), []);
}

#[test]
fn the_check_before_a_merge_runs_everything_whatever_fails() {
    let repo = Repo::new();
    repo.write("lib", "fail");
    let (report, ran) = repo.test(Selection::All);
    assert_eq!(report.outcome, Outcome::Fail);
    assert_eq!(ran.len(), 5, "{ran:?}");
    assert_eq!(repo.blocked(), []);
}

#[test]
fn a_tool_error_blocks_nothing() {
    let repo = Repo::new();
    repo.write("lib", "crash");
    let (_, ran) = repo.test(Selection::Affected);
    assert_eq!(ran.len(), 5, "{ran:?}");
}
