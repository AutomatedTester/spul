//! A run that machines share: each runs one part of the tests.

use std::collections::BTreeMap;
use std::fs;
use std::num::NonZeroU32;
use std::path::Path;

use spul_build::{driver::Driver, npm::Npm, BuildAdapter, Target, TargetKind};
use spul_protocol::{
    protocol::{
        ItemOutcome::{self, Pass, Skipped},
        RunItem, Selection, Shard, TestRunParams,
    },
    tool::ToolResult,
};
use tempfile::TempDir;

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// A package for each of `packages`, with as many test files as it says.
fn repository(packages: &[(&str, usize)]) -> TempDir {
    let t = tempfile::tempdir().unwrap();
    let names: Vec<&str> = packages.iter().map(|(name, _)| *name).collect();
    let root = serde_json::json!({ "private": true, "workspaces": names });
    write(t.path(), "package.json", &root.to_string());
    for name in names {
        fs::create_dir_all(t.path().join(name).join("node_modules")).unwrap();
    }
    for (name, files) in packages {
        let manifest = serde_json::json!({
            "name": name, "type": "module",
            "scripts": { "test": "node --test", "typecheck": "node -e 0" },
        });
        write(
            t.path(),
            &format!("{name}/package.json"),
            &manifest.to_string(),
        );
        for n in 0..*files {
            let test = format!("import test from \"node:test\";\ntest(\"{n}\", () => {{}});\n");
            write(t.path(), &format!("{name}/{n}.test.mjs"), &test);
        }
    }
    t
}

fn part(index: u32, of: u32) -> TestRunParams {
    let [index, of] = [index, of].map(|n| NonZeroU32::new(n).unwrap());
    TestRunParams {
        selection: Selection::All,
        shard: Some(Shard { index, of }),
        ..Default::default()
    }
}

/// What each of `of` parts ran.
fn parts(driver: &Driver, of: u32) -> Vec<Vec<(String, ItemOutcome)>> {
    let run = |index| {
        let items = driver.test(&part(index, of)).unwrap().items;
        items.into_iter().map(|i| (i.name, i.outcome)).collect()
    };
    (1..=of).map(run).collect()
}

/// Every test and check that the parts ran, each of them once.
fn assert_shared(parts: &[Vec<(String, ItemOutcome)>], whole: &[RunItem]) {
    let mut ran: Vec<&str> = parts
        .iter()
        .flatten()
        .filter(|(_, o)| *o != Skipped)
        .map(|(name, _)| &**name)
        .collect();
    ran.sort_unstable();
    let mut whole: Vec<&str> = whole.iter().map(|i| &*i.name).collect();
    whole.sort_unstable();
    assert_eq!(ran, whole, "{parts:?}");
}

#[test]
fn the_parts_share_the_files_of_a_package() {
    let t = repository(&[("shop", 7)]);
    let driver = Driver::new(t.path()).with_adapter(Npm::new(t.path()));
    let parts = parts(&driver, 3);
    let tests = |p: &Vec<(String, ItemOutcome)>| p.iter().filter(|i| i.0.contains("::")).count();
    assert_eq!(parts.iter().map(tests).collect::<Vec<_>>(), [3, 2, 2]);
    let whole = Driver::new(t.path())
        .with_adapter(Npm::new(t.path()))
        .test(&TestRunParams::default())
        .unwrap();
    assert_shared(&parts, &whole.items);
}

/// Else one machine would run all the packages with one file.
#[test]
fn small_packages_go_to_different_parts() {
    let t = repository(&[("cart", 1), ("pay", 1), ("shop", 1)]);
    let driver = Driver::new(t.path()).with_adapter(Npm::new(t.path()));
    for part in parts(&driver, 3) {
        let tests = part.iter().filter(|i| i.0.contains("::")).count();
        assert_eq!(tests, 1, "{part:?}");
    }
}

#[test]
fn a_part_with_no_tests_passes_and_says_so() {
    let t = repository(&[("shop", 1)]);
    let driver = Driver::new(t.path()).with_adapter(Npm::new(t.path()));
    let parts = parts(&driver, 2);
    assert_eq!(parts[1], [("shard 2/2".to_string(), Skipped)]);
}

/// A part that passed says nothing of the others, so the package has not.
#[test]
fn a_part_that_passes_is_no_pass_of_the_package() {
    let t = repository(&[("shop", 2)]);
    let driver = Driver::new(t.path()).with_adapter(Npm::new(t.path()));
    driver.test(&part(1, 2)).unwrap();
    let affected = TestRunParams {
        selection: Selection::Affected,
        ..Default::default()
    };
    let items = driver.test(&affected).unwrap().items;
    assert!(
        items.len() == 2 && items.iter().all(|i| i.outcome == Pass),
        "{items:?}"
    );
}

#[test]
fn a_part_past_the_last_is_refused() {
    let t = repository(&[("shop", 1)]);
    let driver = Driver::new(t.path()).with_adapter(Npm::new(t.path()));
    let refused = driver.test(&part(3, 2)).unwrap_err();
    assert!(refused.to_string().contains("3/2"), "{refused}");
}

/// Spul does not know how to share what such a script runs, so no part leaves
/// it to another.
#[test]
fn each_part_runs_a_script_that_starts_no_known_runner() {
    let t = repository(&[]);
    let manifest = r#"{"name":"shop","scripts":{"test":"node -e 0"}}"#;
    write(t.path(), "package.json", manifest);
    fs::create_dir_all(t.path().join("node_modules")).unwrap();
    let driver = Driver::new(t.path()).with_adapter(Npm::new(t.path()));
    for part in parts(&driver, 2) {
        assert_eq!(part, [("npm:shop".to_string(), Pass)]);
    }
}

/// A name and a part: the tests of that name that are in it.
#[test]
fn a_part_of_what_a_name_picks_is_run() {
    let t = repository(&[("shop", 4)]);
    let driver = Driver::new(t.path()).with_adapter(Npm::new(t.path()));
    let mut ran = BTreeMap::new();
    for index in [1, 2] {
        let params = TestRunParams {
            name: Some("shop::3".into()),
            ..part(index, 2)
        };
        for item in driver.test(&params).unwrap().items {
            ran.insert(item.name, item.outcome);
        }
    }
    assert_eq!(ran.get("shop::3"), Some(&Pass), "{ran:?}");
    assert_eq!(ran.len(), 2, "{ran:?}");
}

/// Three targets whose tests cannot be told apart by file.
struct Whole;

impl BuildAdapter for Whole {
    fn name(&self) -> &str {
        "whole"
    }
    fn targets(&self) -> ToolResult<Vec<Target>> {
        let target = |name: &str| Target {
            id: format!("whole:{name}"),
            kind: TargetKind::Library,
            inputs: Vec::new(),
            deps: Vec::new(),
            stamps: Vec::new(),
        };
        Ok(["a", "b", "c"].map(target).into())
    }
    fn build(&self, _: &[String]) -> ToolResult<Vec<RunItem>> {
        Ok(Vec::new())
    }
    fn test(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        Ok(targets
            .iter()
            .map(|t| passed(&format!("{t}::runs")))
            .collect())
    }
    fn check_targets(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        Ok(targets
            .iter()
            .map(|t| passed(&format!("check: {t}")))
            .collect())
    }
    fn check(&self) -> ToolResult<Vec<RunItem>> {
        Ok(vec![passed("check: all")])
    }
}

fn passed(name: &str) -> RunItem {
    RunItem {
        name: name.into(),
        outcome: Pass,
        reason: None,
        error_code: None,
    }
}

#[test]
fn what_cannot_be_split_goes_whole_to_one_part_with_its_checks() {
    let t = tempfile::tempdir().unwrap();
    let driver = Driver::new(t.path()).with_adapter(Whole);
    let parts = parts(&driver, 2);
    let names = |p: &Vec<(String, ItemOutcome)>| p.iter().map(|i| i.0.clone()).collect::<Vec<_>>();
    assert_eq!(
        names(&parts[0]),
        [
            "whole:a::runs",
            "whole:c::runs",
            "check: whole:a",
            "check: whole:c",
            "check: all"
        ]
    );
    assert_eq!(names(&parts[1]), ["whole:b::runs", "check: whole:b"]);
    // All of its tests ran, so it has passed.
    let affected = TestRunParams {
        selection: Selection::Affected,
        ..Default::default()
    };
    let items = driver.test(&affected).unwrap().items;
    assert!(items.iter().all(|i| i.outcome == Skipped), "{items:?}");
}

/// Each machine knows only what failed on it, so no other would run what it
/// left out.
#[test]
fn a_machine_runs_all_that_failed_on_it_whatever_its_part() {
    let t = repository(&[("cart", 2), ("pay", 2)]);
    let fails =
        "import test from \"node:test\";\ntest(\"breaks\", () => { throw new Error(); });\n";
    write(t.path(), "pay/1.test.mjs", fails);
    for index in [1, 2] {
        let own = tempfile::tempdir().unwrap();
        for entry in ["package.json", "cart", "pay"] {
            copy(&t.path().join(entry), &own.path().join(entry));
        }
        let driver = Driver::new(own.path()).with_adapter(Npm::new(own.path()));
        let first = failed(&driver.test(&part(index, 2)).unwrap().items);
        let again = TestRunParams {
            selection: Selection::Failed,
            ..part(index, 2)
        };
        let items = driver.test(&again).unwrap().items;
        assert_eq!(failed(&items), first, "{items:?}");
        if first.is_empty() {
            assert_eq!(items[0].outcome, Skipped, "{items:?}");
        }
    }
}

fn copy(from: &Path, to: &Path) {
    if from.is_file() {
        fs::copy(from, to).unwrap();
        return;
    }
    fs::create_dir(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        copy(&entry.path(), &to.join(entry.file_name()));
    }
}

fn failed(items: &[RunItem]) -> Vec<String> {
    let failed = items.iter().filter(|i| i.outcome == ItemOutcome::Fail);
    failed.map(|i| i.name.clone()).collect()
}

/// The test can be in another part, and then this one has nothing to say. But
/// it says which name, as no part has one that is mistyped.
#[test]
fn a_part_without_the_named_test_says_which_name() {
    let t = repository(&[("cart", 1)]);
    let manifest = r#"{"name":"old","scripts":{"test":"node -e 0"}}"#;
    write(t.path(), "old/package.json", manifest);
    write(
        t.path(),
        "package.json",
        r#"{"private":true,"workspaces":["cart","old"]}"#,
    );
    let driver = Driver::new(t.path()).with_adapter(Npm::new(t.path()));
    for index in [1, 2] {
        let params = TestRunParams {
            name: Some("no such test".into()),
            ..part(index, 2)
        };
        let items = driver.test(&params).unwrap().items;
        assert!(items.iter().all(|i| i.outcome == Skipped), "{items:?}");
        let why = items[0].reason.as_deref().unwrap_or_default();
        assert_eq!(items[0].name, "npm:old", "{items:?}");
        assert!(why.contains("none of Node.js's test runner"), "{items:?}");
    }
    fs::remove_dir_all(t.path().join("old")).unwrap();
    write(
        t.path(),
        "package.json",
        r#"{"private":true,"workspaces":["cart"]}"#,
    );
    let params = TestRunParams {
        name: Some("no such test".into()),
        ..part(2, 2)
    };
    let driver = Driver::new(t.path()).with_adapter(Npm::new(t.path()));
    let items = driver.test(&params).unwrap().items;
    let why = items[0].reason.as_deref().unwrap_or_default();
    assert!(why.contains("\"no such test\""), "{items:?}");
}

/// As without a part: else a script with a mistyped path would pass.
#[test]
fn a_script_whose_files_are_not_there_fails_in_each_part() {
    let t = repository(&[("shop", 1)]);
    let manifest = r#"{"name":"shop","type":"module","scripts":{"test":"node --test gone.mjs"}}"#;
    write(t.path(), "shop/package.json", manifest);
    let driver = Driver::new(t.path()).with_adapter(Npm::new(t.path()));
    for part in parts(&driver, 2) {
        let fails = part.iter().any(|(_, o)| *o == ItemOutcome::Fail);
        assert!(fails, "{part:?}");
    }
}
