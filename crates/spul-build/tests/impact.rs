//! What a change reaches in the build graph, and in what order.

use std::{fs, path::PathBuf, time::Duration};

use spul_build::{
    driver::Driver,
    files,
    impact::{Edits, Reached},
    BuildAdapter, Target, TargetKind, Timed,
};
use spul_protocol::{
    protocol::{ItemOutcome, RunItem, Selection, TestRunParams},
    tool::ToolResult,
};

/// Fixed targets, each with one passing test, except those named
/// `untested`.
struct Fake {
    targets: Vec<Target>,
}

impl BuildAdapter for Fake {
    fn name(&self) -> &str {
        "fake"
    }
    fn targets(&self) -> ToolResult<Vec<Target>> {
        Ok(self.targets.clone())
    }
    fn build(&self, _: &[String]) -> ToolResult<Vec<RunItem>> {
        Ok(vec![])
    }
    fn test(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        Ok(targets
            .iter()
            .filter(|t| !t.contains("untested"))
            .map(|t| RunItem {
                name: format!("{t}::works"),
                outcome: ItemOutcome::Pass,
                reason: None,
                error_code: None,
                details: None,
            })
            .collect())
    }
    fn test_timed_nodes(&self, nodes: &[&[String]], _: &[&str]) -> Vec<Timed> {
        nodes
            .iter()
            .map(|n| {
                // `slow` takes a minute, `mystery` cannot tell.
                let took = match n[0].as_str() {
                    "x:slow" => Some(Duration::from_secs(60)),
                    "x:mystery" => None,
                    _ => Some(Duration::from_millis(5)),
                };
                (self.test(n), took)
            })
            .collect()
    }
}

struct Repo(tempfile::TempDir);

impl Repo {
    fn new() -> Repo {
        Repo(tempfile::tempdir().unwrap())
    }
    fn write(&self, path: &str, text: &str) {
        let path = self.0.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    /// Targets given as `(name, deps)`, each over `<name>/a`.
    fn driver(&self, targets: &[(&str, &[&str])]) -> Driver {
        let targets = targets
            .iter()
            .map(|(name, deps)| {
                if !self.0.path().join(name).exists() {
                    self.write(&format!("{name}/a"), name);
                }
                Target {
                    id: format!("x:{name}"),
                    kind: TargetKind::Library,
                    inputs: files::walk(&self.0.path().join(name), &[]).unwrap(),
                    deps: deps.iter().map(|d| format!("x:{d}")).collect(),
                    stamps: vec![],
                }
            })
            .collect();
        Driver::new(self.0.path()).with_adapter(Fake { targets })
    }
}

fn edited(names: &[&str]) -> Edits {
    Edits {
        files: names.iter().map(PathBuf::from).collect(),
        config: None,
    }
}

fn ids(found: &[Reached]) -> Vec<&str> {
    found.iter().map(|r| r.node.as_str()).collect()
}

fn run_all(driver: &Driver) {
    driver
        .test(&TestRunParams {
            selection: Selection::Affected,
            filter: None,
            max_bytes: None,
        })
        .unwrap();
}

#[test]
fn a_change_reaches_its_target_and_every_dependent_and_no_other() {
    let repo = Repo::new();
    let driver = repo.driver(&[("lib", &[]), ("app", &["lib"]), ("other", &[])]);
    let found = driver.reached(&edited(&["lib/a"])).unwrap();
    assert_eq!(ids(&found), ["x:app", "x:lib"]);
    assert_eq!(found[0].changes, ["lib/a"], "named through the dependency");
    assert_eq!(found[0].tests, None, "never run here");
    assert!(!found[0].passed);
    assert!(driver.reached(&edited(&["README.md"])).unwrap().is_empty());
    assert!(driver.reached(&Edits::default()).unwrap().is_empty());
}

#[test]
fn the_cheapest_tests_come_first_and_unknown_costs_last() {
    let repo = Repo::new();
    let driver = repo.driver(&[
        ("lib", &[]),
        ("mystery", &["lib"]),
        ("slow", &["lib"]),
        ("untested", &["lib"]),
    ]);
    run_all(&driver);
    let found = driver.reached(&edited(&["lib/a"])).unwrap();
    assert_eq!(ids(&found), ["x:lib", "x:slow", "x:mystery"]);
    assert_eq!(found[1].took, Some(Duration::from_secs(60)));
    assert_eq!(found[1].tests.as_deref().unwrap(), ["x:slow::works"]);
    assert!(found.iter().all(|r| r.passed), "{found:#?}");
}

#[test]
fn a_result_on_other_inputs_is_not_a_pass_of_these() {
    let repo = Repo::new();
    let targets: &[(&str, &[&str])] = &[("lib", &[])];
    run_all(&repo.driver(targets));
    repo.write("lib/a", "edited");
    let found = repo.driver(targets).reached(&edited(&["lib/a"])).unwrap();
    assert!(!found[0].passed);
    assert_eq!(found[0].tests.as_deref().unwrap(), ["x:lib::works"]);
}

#[test]
fn a_target_that_had_no_tests_is_not_taken_to_have_none_now() {
    let repo = Repo::new();
    let targets: &[(&str, &[&str])] = &[("untested", &[])];
    let driver = repo.driver(targets);
    run_all(&driver);
    assert!(driver.reached(&edited(&["untested/a"])).unwrap().is_empty());
    repo.write("untested/a", "its first test");
    let found = repo
        .driver(targets)
        .reached(&edited(&["untested/a"]))
        .unwrap();
    assert_eq!(ids(&found), ["x:untested"]);
    assert!(!found[0].ran);
}

#[test]
fn a_removed_root_file_counts_against_the_ecosystem_that_reads_it() {
    let repo = Repo::new();
    repo.write("lib/a", "lib");
    let target = |id: &str| Target {
        id: id.into(),
        kind: TargetKind::Library,
        inputs: vec![repo.0.path().join("lib/a")],
        deps: vec![],
        stamps: vec![],
    };
    let driver = Driver::new(repo.0.path()).with_adapter(Fake {
        targets: vec![target("cargo:a"), target("npm:b")],
    });
    let removed = |file| {
        let found = driver.reached(&edited(&[file])).unwrap();
        ids(&found).join(" ")
    };
    assert_eq!(removed(".cargo/config.toml"), "cargo:a");
    assert_eq!(removed("Cargo.lock"), "cargo:a");
    assert_eq!(removed("package-lock.json"), "npm:b");
}

#[cfg(unix)]
#[test]
fn an_input_counts_by_any_path_git_names_it_by() {
    use std::os::unix::fs::symlink;
    let repo = Repo::new();
    repo.write("lib/a", "lib");
    repo.write("lib/sub/deep", "x");
    repo.write("spec/s.json", "{}");
    symlink("../spec/s.json", repo.0.path().join("lib/s.json")).unwrap();
    let driver = repo.driver(&[("lib", &[]), ("other", &[])]);
    // Where a linked input leads, and a submodule named as a whole.
    for file in ["spec/s.json", "lib/sub"] {
        let found = driver.reached(&edited(&[file])).unwrap();
        assert_eq!(ids(&found), ["x:lib"], "{file}");
    }
    // The root itself reached through a link: the inputs are real paths.
    let link = tempfile::tempdir().unwrap();
    let root = link.path().join("root");
    symlink(repo.0.path().canonicalize().unwrap(), &root).unwrap();
    let real = repo.0.path().canonicalize().unwrap().join("lib/a");
    let driver = Driver::new(&root).with_adapter(Fake {
        targets: vec![Target {
            id: "x:lib".into(),
            kind: TargetKind::Library,
            inputs: vec![real],
            deps: vec![],
            stamps: vec![],
        }],
    });
    assert_eq!(
        ids(&driver.reached(&edited(&["lib/a"])).unwrap()),
        ["x:lib"]
    );
}

#[test]
fn a_removed_file_counts_against_the_targets_around_it() {
    let repo = Repo::new();
    let driver = repo.driver(&[("lib", &[]), ("other", &[])]);
    let found = driver.reached(&edited(&["lib/deep/gone"])).unwrap();
    assert_eq!(ids(&found), ["x:lib"]);
    assert_eq!(found[0].changes, ["lib/deep/gone"]);
    // No adapter reads a file of this name at the root.
    assert!(driver.reached(&edited(&["gone"])).unwrap().is_empty());
}

#[test]
fn an_edit_to_spul_toml_reaches_only_the_targets_it_is_about() {
    let repo = Repo::new();
    let targets: &[(&str, &[&str])] = &[("lib", &[]), ("app", &[]), ("other", &[])];
    let base = "[build.targets.\"x:app\"]\nworld = true\n[world]\nseed = 1\n";
    let edits = |config: Option<&str>| Edits {
        files: vec!["spul.toml".into()],
        config: config.map(Into::into),
    };
    // A comment changes nothing.
    repo.write("spul.toml", &format!("# why\n{base}"));
    let same = repo.driver(targets).reached(&edits(Some(base))).unwrap();
    assert!(same.is_empty(), "{same:#?}");
    // The world: only the target whose tests run in it.
    repo.write("spul.toml", &base.replace("seed = 1", "seed = 2"));
    let world = repo.driver(targets).reached(&edits(Some(base))).unwrap();
    assert_eq!(ids(&world), ["x:app"]);
    assert_eq!(world[0].changes, ["spul.toml [world]"]);
    // A target's own entry.
    repo.write(
        "spul.toml",
        &format!("{base}[build.targets.\"x:lib\"]\ndeps = [\"x:other\"]\n"),
    );
    let entry = repo.driver(targets).reached(&edits(Some(base))).unwrap();
    assert_eq!(ids(&entry), ["x:lib"]);
    assert_eq!(entry[0].changes, ["spul.toml [build.targets.\"x:lib\"]"]);
    // A base with no spul.toml.
    let new = repo.driver(targets).reached(&edits(None)).unwrap();
    assert_eq!(ids(&new), ["x:lib", "x:app"], "no world before a world");
}

#[test]
fn an_edit_to_a_service_reaches_the_tests_of_the_slices_it_runs_in() {
    let repo = Repo::new();
    repo.write("pricing/main.py", "");
    repo.write("search/main.py", "");
    repo.write("db/001.sql", "create table quote (id int);");
    let targets: &[(&str, &[&str])] = &[("app", &[]), ("other", &[])];
    let base = r#"
[build.targets."x:app"]
world = true
[world]
slice = "checkout"
[services.pricing]
runtime = "python"
dir = "pricing"
start = ["python", "main.py"]
port = 4001
database = "pricing"
[services.search]
runtime = "python"
dir = "search"
start = ["python", "search.py"]
port = 4002
[services.mail]
runtime = "python"
dir = "search"
start = ["python", "mail.py"]
port = 4003
[databases.pricing]
engine = "postgres"
migrations = "db"
[slices.checkout]
services = ["pricing", "mail"]
[slices.wide]
services = ["pricing", "search"]
"#;
    let changes = |old: &str, new: &str| {
        assert!(base.contains(old), "{old}");
        repo.write("spul.toml", &base.replace(old, new));
        let edits = Edits {
            files: vec!["spul.toml".into()],
            config: Some(base.into()),
        };
        let found = repo.driver(targets).reached(&edits).unwrap();
        assert!(found.iter().all(|r| r.node == "x:app"), "{found:#?}");
        found
            .into_iter()
            .flat_map(|r| r.changes)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        changes("\"main.py\"", "\"-u\", \"main.py\""),
        ["spul.toml [services.pricing]"]
    );
    assert_eq!(
        changes(
            "migrations = \"db\"",
            "migrations = \"db\"\nseed = \"db/001.sql\""
        ),
        ["spul.toml [databases.pricing]"]
    );
    assert_eq!(
        changes("[\"pricing\", \"mail\"]", "[\"pricing\"]"),
        ["spul.toml [slices.checkout]"]
    );
    // One that no test's slice runs, and what changes no answer.
    let none: [&str; 0] = [];
    assert_eq!(
        changes("[\"pricing\", \"mail\"]", "[\"mail\", \"pricing\"]"),
        none
    );
    assert_eq!(changes("search.py", "find.py"), none);
    assert_eq!(changes("port = 4001", "port = 4003"), none);
}

#[test]
fn a_file_removed_at_the_root_counts_against_the_services_it_was_part_of() {
    let repo = Repo::new();
    repo.write("cart/main.js", "");
    let with = |dir: &str| {
        let text = format!(
            r#"
[build.targets."x:app"]
world = true
[world]
slice = "checkout"
[services.cart]
runtime = "node"
dir = "{dir}"
start = ["node", "main.js"]
port = 4001
[slices.checkout]
services = ["cart"]
"#
        );
        repo.write("spul.toml", &text);
        let driver = repo.driver(&[("app", &[]), ("other", &[])]);
        move |file: &str| {
            let found = driver.reached(&edited(&[file])).unwrap();
            ids(&found).join(" ")
        }
    };
    let removed = with("cart");
    assert_eq!(removed("package-lock.json"), "x:app");
    assert_eq!(removed("package.json"), "x:app");
    assert_eq!(removed("server.js"), "", "its code is elsewhere");
    repo.write("main.js", "");
    assert_eq!(with(".")("server.js"), "x:app");
}
