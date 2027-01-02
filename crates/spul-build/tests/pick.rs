//! Running some of a repository's tests: by file, by name, and those that
//! failed.

use std::fs;
use std::path::Path;

use spul_build::driver::Driver;
use spul_build::npm::Npm;
use spul_protocol::{
    protocol::{
        ItemOutcome::{self, Fail, Pass},
        Selection, TestRunParams,
    },
    tool::ToolError,
};
use tempfile::TempDir;

fn write(root: &Path, files: &[(&str, &str)]) {
    // What its tests write goes where no input is.
    for (path, _) in files.iter().filter(|(p, _)| p.ends_with("package.json")) {
        fs::create_dir_all(root.join(path).with_file_name("node_modules")).unwrap();
    }
    for (path, text) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

/// A test file that writes down each of its tests as it runs.
fn cart(mug: &str) -> String {
    format!(
        r#"
import {{ appendFileSync }} from "node:fs";
import {{ describe, it, test }} from "node:test";
import {{ execFileSync }} from "node:child_process";
const ran = (name) => appendFileSync("node_modules/ran", `${{name}};`);
ran("cart.test.mjs");
describe("cart", () => {{
  it("adds a mug", () => {{ ran("mug"); {mug} }});
  it("adds a mug twice", () => ran("twice"));
  it("costs $1 (or \"2\")", () => ran("costs"));
}});
test("pays", async (t) => {{
  await t.test("by card", () => ran("card"));
  await t.test("in cash", () => ran("cash"));
}});
"#
    )
}

const PAY: &str = r#"
import { appendFileSync } from "node:fs";
import { test } from "node:test";
appendFileSync("node_modules/ran", "pay.test.mjs;");
test("adds a tip", () => appendFileSync("node_modules/ran", "tip;"));
"#;

fn shop() -> TempDir {
    let t = tempfile::tempdir().unwrap();
    write(
        t.path(),
        &[
            (
                "package.json",
                r#"{"name":"shop","scripts":{"test":"node --test"}}"#,
            ),
            ("test/cart.test.mjs", &cart("")),
            ("test/[id]/pay.test.mjs", PAY),
        ],
    );
    t
}

fn driver(root: &Path) -> Driver {
    Driver::new(root).with_adapter(Npm::new(root))
}

fn named(name: &str) -> TestRunParams {
    TestRunParams {
        name: Some(name.into()),
        ..Default::default()
    }
}

fn in_files(files: &[&str]) -> TestRunParams {
    TestRunParams {
        files: Some(files.iter().map(|f| f.to_string()).collect()),
        ..Default::default()
    }
}

fn failed() -> TestRunParams {
    TestRunParams {
        selection: Selection::Failed,
        ..Default::default()
    }
}

fn affected() -> TestRunParams {
    TestRunParams {
        selection: Selection::Affected,
        ..Default::default()
    }
}

fn run(root: &Path, params: &TestRunParams) -> Vec<(String, ItemOutcome)> {
    let _ = fs::remove_file(root.join("node_modules/ran"));
    let report = driver(root).test(params).unwrap();
    let items = report.items.into_iter();
    items.map(|i| (i.name, i.outcome)).collect()
}

fn refused(root: &Path, params: &TestRunParams) -> String {
    match driver(root).test(params).unwrap_err() {
        e @ ToolError::Known { .. } => {
            assert_eq!(e.code().unwrap().as_str(), "no-tests");
            e.to_string()
        }
        other => panic!("{other:?}"),
    }
}

fn ran(root: &Path) -> String {
    fs::read_to_string(root.join("node_modules/ran")).unwrap_or_default()
}

fn items<const N: usize>(items: [(&str, ItemOutcome); N]) -> Vec<(String, ItemOutcome)> {
    items.map(|(n, o)| (n.to_string(), o)).to_vec()
}

#[test]
fn a_file_s_tests_run_and_no_other_file_loads() {
    let t = shop();
    let got = run(t.path(), &in_files(&["test/[id]/pay.test.mjs"]));
    assert_eq!(got, items([("shop::adds a tip", Pass)]));
    assert_eq!(ran(t.path()), "pay.test.mjs;tip;");
    // A directory is for all the files below it.
    assert_eq!(run(t.path(), &in_files(&["test"])).len(), 6);
}

#[test]
fn a_part_of_a_name_picks_each_test_that_has_it() {
    let t = shop();
    let got = run(t.path(), &named("adds a"));
    let all = [
        ("shop::adds a tip", Pass),
        ("shop::cart > adds a mug", Pass),
        ("shop::cart > adds a mug twice", Pass),
    ];
    assert_eq!(got, items(all));
    for no in ["costs", "card", "cash"] {
        assert!(!ran(t.path()).contains(no), "{}", ran(t.path()));
    }
}

#[test]
fn a_name_as_an_item_has_it_picks_that_test() {
    let t = shop();
    for (name, said) in [
        ("shop::cart > adds a mug", "mug"),
        ("shop::cart > costs $1 (or \"2\")", "costs"),
        ("shop::pays > by card", "card"),
    ] {
        assert_eq!(run(t.path(), &named(name)), items([(name, Pass)]));
        assert!(ran(t.path()).contains(said), "{}", ran(t.path()));
    }
}

#[test]
fn a_file_and_a_name_pick_what_has_both() {
    let t = shop();
    let params = TestRunParams {
        name: Some("adds a".into()),
        ..in_files(&["test/cart.test.mjs"])
    };
    let got = run(t.path(), &params);
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(!ran(t.path()).contains("pay"));
}

#[test]
fn what_picks_nothing_says_so_and_what_is_close() {
    let t = shop();
    run(t.path(), &TestRunParams::default());
    let why = refused(t.path(), &named("adds a mugg"));
    assert!(
        why.starts_with("no test's name contains \"adds a mugg\""),
        "{why}"
    );
    assert!(why.contains("\"shop::cart > adds a mug\""), "{why}");
    let why = refused(t.path(), &in_files(&["test/gone.test.mjs"]));
    assert_eq!(why, "test/gone.test.mjs is not in the repository");
    let why = refused(t.path(), &in_files(&["../other.test.mjs"]));
    assert_eq!(why, "../other.test.mjs is outside the repository");
    assert_eq!(
        refused(t.path(), &failed()),
        "no test failed when it last ran"
    );
}

#[test]
fn what_failed_runs_again_until_it_passes() {
    let t = shop();
    let broken = cart("throw new Error(\"no mug\");");
    write(t.path(), &[("test/cart.test.mjs", &broken)]);
    let mug = "shop::cart > adds a mug";
    // Also where only it has ever run.
    assert_eq!(run(t.path(), &named(mug)), items([(mug, Fail)]));
    assert_eq!(run(t.path(), &failed()), items([(mug, Fail)]));
    assert!(!ran(t.path()).contains("twice"), "{}", ran(t.path()));
    write(t.path(), &[("test/cart.test.mjs", &cart(""))]);
    assert_eq!(run(t.path(), &failed()), items([(mug, Pass)]));
    refused(t.path(), &failed());
}

#[test]
fn a_picked_pass_is_no_pass_of_the_package_and_a_picked_failure_is_one() {
    let t = shop();
    let mug = "shop::cart > adds a mug";
    run(t.path(), &named(mug));
    run(t.path(), &affected());
    assert!(ran(t.path()).contains("tip"), "the package had not passed");
    run(t.path(), &affected());
    assert_eq!(ran(t.path()), "", "it had");
    // It fails on the same inputs, as one that depends on the time can.
    let flaky = cart("if (existsSync(\"node_modules/flag\")) throw new Error(\"no mug\");")
        .replace("{ appendFileSync }", "{ appendFileSync, existsSync }");
    write(t.path(), &[("test/cart.test.mjs", &flaky)]);
    run(t.path(), &affected());
    write(t.path(), &[("node_modules/flag", "")]);
    assert_eq!(run(t.path(), &named(mug)), items([(mug, Fail)]));
    run(t.path(), &affected());
    assert!(ran(t.path()).contains("tip"));
}

#[test]
fn a_file_that_does_not_load_runs_again_as_a_whole() {
    let t = shop();
    write(t.path(), &[("test/cart.test.mjs", "import './gone.mjs';")]);
    let got = run(t.path(), &TestRunParams::default());
    assert!(
        got.contains(&("shop::test/cart.test.mjs".into(), Fail)),
        "{got:?}"
    );
    write(t.path(), &[("test/cart.test.mjs", &cart(""))]);
    assert_eq!(run(t.path(), &failed()).len(), 6);
    refused(t.path(), &failed());
}

#[test]
fn only_the_project_of_a_file_runs_and_a_whole_name_s() {
    let t = shop();
    write(
        t.path(),
        &[
            (
                "package.json",
                r#"{"name":"root","workspaces":["a","b"],"scripts":{"test":"echo root >> ../ran-root"}}"#,
            ),
            (
                "a/package.json",
                r#"{"name":"a","scripts":{"test":"node --test"}}"#,
            ),
            ("a/x.test.mjs", PAY),
            (
                "b/package.json",
                r#"{"name":"b","scripts":{"test":"node --test"}}"#,
            ),
            ("b/x.test.mjs", PAY),
        ],
    );
    let tip = items([("a::adds a tip", Pass)]);
    assert_eq!(run(t.path(), &in_files(&["a/x.test.mjs"])), tip);
    assert_eq!(run(t.path(), &named("a::adds a tip")), tip);
    assert!(!t.path().join("b/node_modules/ran").exists());
    // A package Spul cannot pick from is no matter where another has the test.
    assert_eq!(run(t.path(), &named("adds a tip")).len(), 2);
}

#[test]
fn a_package_that_no_known_runner_tests_is_not_taken_to_have_passed() {
    let t = tempfile::tempdir().unwrap();
    let manifest = r#"{"name":"shop","scripts":{"test":"echo fine"}}"#;
    write(t.path(), &[("package.json", manifest)]);
    let report = driver(t.path()).test(&named("adds")).unwrap();
    assert_eq!(report.items.len(), 1);
    assert_eq!(report.items[0].outcome, ItemOutcome::ToolError);
    let why = report.items[0].reason.as_deref().unwrap();
    assert!(why.contains("none of Node.js's test runner"), "{why}");
}

#[test]
fn what_a_test_starts_runs_all_its_tests() {
    let t = shop();
    let outer = r#"
import { execFileSync } from "node:child_process";
import { test } from "node:test";
test("starts one", () => {
  const env = { ...process.env };
  delete env.NODE_TEST_CONTEXT;
  execFileSync(process.execPath, ["--test", "inner/all.test.mjs"], { env });
});
"#;
    write(
        t.path(),
        &[("test/outer.test.mjs", outer), ("inner/all.test.mjs", PAY)],
    );
    let params = TestRunParams {
        name: Some("starts one".into()),
        ..in_files(&["test/outer.test.mjs"])
    };
    let got = run(t.path(), &params);
    assert!(got.contains(&("shop::starts one".into(), Pass)), "{got:?}");
    assert!(ran(t.path()).contains("tip"), "{}", ran(t.path()));
}

#[test]
fn a_failure_counts_though_another_test_of_its_name_passes() {
    let t = shop();
    let works = |body: &str| {
        format!("import {{ test }} from 'node:test';\ntest('works', () => {{ {body} }});\n")
    };
    write(
        t.path(),
        &[
            ("test/[id]/pay.test.mjs", &works("throw new Error('no')")),
            ("test/cart.test.mjs", &works("")),
        ],
    );
    let both = items([("shop::works", Fail), ("shop::works", Pass)]);
    let sorted = |params| {
        let mut got = run(t.path(), &params);
        got.sort_by_key(|(_, outcome)| *outcome != Fail);
        got
    };
    assert_eq!(sorted(TestRunParams::default()), both);
    assert_eq!(sorted(failed()), both);
    assert_eq!(sorted(affected()), both);
}

#[test]
fn a_test_made_in_another_runs_again_beside_one_that_is_not() {
    let t = shop();
    let tests = |a: &str| {
        format!(
            "import {{ test }} from 'node:test';\ntest('a', () => {{ {a} }});\n\
             test('b', async (t) => {{ await t.test('c', () => {{ throw new Error('c'); }}); }});\n"
        )
    };
    write(
        t.path(),
        &[("test/cart.test.mjs", &tests("throw new Error('a')"))],
    );
    run(t.path(), &TestRunParams::default());
    let of = |a| items([("shop::a", a), ("shop::b > c", Fail)]);
    assert_eq!(run(t.path(), &failed()), of(Fail));
    write(t.path(), &[("test/cart.test.mjs", &tests(""))]);
    assert_eq!(run(t.path(), &failed()), of(Pass));
    assert_eq!(run(t.path(), &failed()), items([("shop::b > c", Fail)]));
}

/// Two packages with the same test, of which `a` runs `check.mjs` first.
fn checked() -> TempDir {
    let t = tempfile::tempdir().unwrap();
    let root = r#"{"name":"root","private":true,"workspaces":["p/a","p/b"]}"#;
    let a = r#"{"name":"a","scripts":{"test":"node check.mjs && node --test"}}"#;
    let b = r#"{"name":"b","scripts":{"test":"node --test"}}"#;
    write(
        t.path(),
        &[
            ("package.json", root),
            ("p/a/package.json", a),
            (
                "p/a/check.mjs",
                "console.error('a type is wrong'); process.exit(1);",
            ),
            ("p/a/x.test.mjs", PAY),
            ("p/b/package.json", b),
            ("p/b/x.test.mjs", PAY),
        ],
    );
    t
}

#[test]
fn a_script_that_fails_before_its_tests_is_a_failure_of_a_picked_run() {
    let t = checked();
    let got = items([("npm:a", Fail), ("b::adds a tip", Pass)]);
    assert_eq!(run(t.path(), &named("adds a tip")), got);
    assert_eq!(run(t.path(), &in_files(&["p"])), got);
    assert_eq!(run(t.path(), &failed()), items([("npm:a", Fail)]));
}

#[test]
fn a_package_that_cannot_be_picked_from_is_told_of_where_it_was_asked_for() {
    let t = checked();
    let a = r#"{"name":"a","scripts":{"test":"echo fine"}}"#;
    write(t.path(), &[("p/a/package.json", a)]);
    let got = run(t.path(), &in_files(&["p"]));
    assert_eq!(
        got,
        items([("npm:a", ItemOutcome::ToolError), ("b::adds a tip", Pass)])
    );
    // All of its tests can run again.
    let a = r#"{"name":"a","scripts":{"test":"exit 1"}}"#;
    write(t.path(), &[("p/a/package.json", a)]);
    run(t.path(), &TestRunParams::default());
    assert_eq!(run(t.path(), &failed()), items([("npm:a", Fail)]));
}

#[test]
fn a_script_that_fails_with_no_failed_test_fails_a_picked_run() {
    let t = shop();
    let script = |after: &str| {
        let manifest =
            format!(r#"{{"name":"shop","scripts":{{"test":"node --test && node {after}.mjs"}}}}"#);
        write(t.path(), &[("package.json", manifest.as_str())]);
    };
    let say = |what: &str| format!("console.error('{what}'); process.exit(1);");
    write(
        t.path(),
        &[
            ("leaks.mjs", &say("something was left open")),
            (
                "covers.mjs",
                &say("Coverage for lines (9%) does not meet global threshold (90%)"),
            ),
        ],
    );
    let tip = "shop::adds a tip";
    script("leaks");
    let got = items([("npm:shop", Fail), (tip, Pass)]);
    assert_eq!(run(t.path(), &named(tip)), got);
    assert!(run(t.path(), &failed()).contains(&("npm:shop".into(), Fail)));
    // How much of the code they cover is of all the tests.
    script("covers");
    assert_eq!(run(t.path(), &named(tip)), items([(tip, Pass)]));
}

#[test]
fn a_package_without_tests_has_no_say_in_whose_a_file_is() {
    let t = shop();
    write(
        t.path(),
        &[
            (
                "package.json",
                r#"{"name":"root","private":true,"workspaces":["web","web/api"]}"#,
            ),
            (
                "web/package.json",
                r#"{"name":"web","scripts":{"test":"node --test"}}"#,
            ),
            ("web/api/package.json", r#"{"name":"api"}"#),
            ("web/api/z.test.mjs", PAY),
        ],
    );
    let got = run(t.path(), &in_files(&["web/api/z.test.mjs"]));
    assert_eq!(got, items([("web::adds a tip", Pass)]));
}
