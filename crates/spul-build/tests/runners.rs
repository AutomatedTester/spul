//! One result per test from Vitest and Jest, with nothing set up in the
//! project. The runners here are stand-ins at the paths the real ones have,
//! which write what they were asked to as those do.

use std::fs;
use std::num::NonZeroUsize;
use std::path::Path;

use spul_build::{
    npm::Npm,
    pick::{Names, Part, Pick},
    BuildAdapter,
};
use spul_protocol::protocol::ItemOutcome::{self, Fail, Pass, Skipped};
use tempfile::TempDir;

/// Writes `report`, with `{dir}` for the package, where its command line says
/// the JSON report goes, and its command line to `args`.
fn runner(flag: &str, report: &str) -> String {
    format!(
        r#"
import {{ appendFileSync, writeFileSync }} from "node:fs";
const args = process.argv.slice(2);
appendFileSync("args", JSON.stringify(args.map((a) => a.replace(/=.*[\\/][^\\/]*\.json$/, "=FILE"))) + "\n");
const to = args.find((a) => a.startsWith("{flag}="))?.slice("{flag}=".length);
const report = {report:?}.replaceAll("{{dir}}", JSON.stringify(process.cwd()).slice(1, -1));
if (to) writeFileSync(to, report);
process.exit(report.includes('"failed"') ? 1 : 0);
"#
    )
}

fn app(script: &str, files: &[(&str, &str)]) -> TempDir {
    let t = tempfile::tempdir().unwrap();
    let manifest =
        serde_json::json!({ "name": "app", "type": "module", "scripts": { "test": script } });
    let manifest = manifest.to_string();
    for (path, text) in files.iter().chain(&[("package.json", manifest.as_str())]) {
        let path = t.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    t
}

fn results(root: &Path) -> Vec<(String, ItemOutcome, Option<String>)> {
    let items = Npm::new(root).test(&["npm:app".into()]).unwrap();
    let items = items.into_iter();
    items.map(|i| (i.name, i.outcome, i.reason)).collect()
}

fn args(root: &Path) -> Vec<String> {
    let text = fs::read_to_string(root.join("args")).unwrap();
    text.lines().map(str::to_string).collect()
}

const VITEST: &str = "node_modules/vitest/vitest.mjs";
const JEST: &str = "node_modules/jest/bin/jest.js";
const NG: &str = "node_modules/@angular/cli/bin/ng.js";

const PASSES: &str = r#"{"testResults":[{"name":"{dir}/src/cart.test.ts","status":"passed","message":"",
  "assertionResults":[{"ancestorTitles":["cart","empty"],"title":"adds","status":"passed","failureMessages":[]}]}]}"#;

#[test]
fn vitest_reports_each_test_by_its_file_and_suites() {
    let report = r#"{"testResults":[
      {"name":"{dir}/src/cart.test.ts","status":"failed","message":"","assertionResults":[
        {"ancestorTitles":["cart"],"title":"adds","status":"passed","failureMessages":[]},
        {"ancestorTitles":[],"title":"totals","status":"failed","failureMessages":["AssertionError: expected 1 to be 2 // Object.is equality\n    at /x/cart.test.ts:3:4\n"]},
        {"ancestorTitles":["cart"],"title":"later","status":"skipped","failureMessages":[]},
        {"ancestorTitles":["cart"],"title":"one day","status":"todo"}]},
      {"name":"{dir}/src/pay.test.ts","status":"failed","message":"Failed to resolve import \"./card\"","assertionResults":[]}]}"#;
    let t = app(
        &format!("node {VITEST} run"),
        &[(VITEST, &runner("--outputFile.json", report))],
    );
    let said = |s: &str| Some(s.to_string());
    assert_eq!(
        results(t.path()),
        [
            ("app::src/cart.test.ts > cart > adds".into(), Pass, None),
            ("app::src/cart.test.ts > cart > later".into(), Skipped, None),
            (
                "app::src/cart.test.ts > cart > one day".into(),
                Skipped,
                said("todo")
            ),
            (
                "app::src/cart.test.ts > totals".into(),
                Fail,
                said("AssertionError: expected 1 to be 2 // Object.is equality")
            ),
            (
                "app::src/pay.test.ts".into(),
                Fail,
                said("Failed to resolve import \"./card\"")
            ),
        ]
    );
    assert_eq!(
        args(t.path()),
        [r#"["run","--reporter=default","--reporter=json","--outputFile.json=FILE"]"#]
    );
}

#[test]
fn jest_s_errors_read_in_one_line_without_colours() {
    let report = r#"{"testResults":[
      {"name":"{dir}/a.test.js","status":"failed","message":"","assertionResults":[
        {"ancestorTitles":[],"title":"adds","status":"failed","failureMessages":["Error: \u001b[2mexpect(\u001b[22mreceived\u001b[2m)\u001b[22m\n\nExpected: \u001b[32m3\u001b[39m\nReceived: \u001b[31m2\u001b[39m\n    at Object.<anonymous> (a.test.js:1:2)"]}]},
      {"name":"{dir}/b.test.js","status":"failed","message":"  ● Test suite failed to run\n\n    Cannot find module './nope'\n","assertionResults":[]}]}"#;
    let t = app(
        &format!("node {JEST} -- src"),
        &[(JEST, &runner("--outputFile", report))],
    );
    let found = results(t.path());
    assert_eq!(found[0].0, "app::a.test.js > adds");
    assert_eq!(
        found[0].2.as_deref(),
        Some("Error: expect(received) Expected: 3 Received: 2")
    );
    assert_eq!(found[1].0, "app::b.test.js");
    assert_eq!(found[1].2.as_deref(), Some("Cannot find module './nope'"));
    // Before the `--`, after which everything is a pattern.
    assert_eq!(
        args(t.path()),
        [r#"["--json","--outputFile=FILE","--","src"]"#]
    );
}

#[test]
fn each_runner_a_script_starts_reports_and_so_does_node_s_own() {
    let t = app(
        &format!("node {VITEST} run && node {JEST} && node --test"),
        &[
            (VITEST, &runner("--outputFile.json", PASSES)),
            (
                JEST,
                &runner("--outputFile", &PASSES.replace("cart.test", "jest")),
            ),
            (
                "n.test.js",
                "import test from 'node:test';\ntest('node', () => {});\n",
            ),
        ],
    );
    let names: Vec<_> = results(t.path()).into_iter().map(|r| r.0).collect();
    assert_eq!(
        names,
        [
            "app::node",
            "app::src/cart.test.ts > cart > empty > adds",
            "app::src/jest.ts > cart > empty > adds",
        ]
    );
}

#[test]
fn a_command_line_that_says_where_its_report_goes_is_left_alone() {
    let own = "--reporter=junit --outputFile=out.xml";
    let t = app(
        &format!("node {VITEST} run {own}"),
        &[(VITEST, &runner("--outputFile.json", PASSES))],
    );
    assert_eq!(results(t.path()), [("npm:app".into(), Pass, None)]);
    assert_eq!(
        args(t.path()),
        [r#"["run","--reporter=junit","--outputFile=out.xml"]"#]
    );
}

#[test]
fn a_reporter_the_command_line_names_stays_the_only_other() {
    let t = app(
        &format!("node {VITEST} --reporter=verbose"),
        &[(VITEST, &runner("--outputFile.json", PASSES))],
    );
    results(t.path());
    assert_eq!(
        args(t.path()),
        [r#"["--reporter=verbose","--reporter=json","--outputFile.json=FILE"]"#]
    );
}

#[test]
fn angular_s_tests_report_when_vitest_runs_them() {
    let since_21 = r#"{"properties":{"outputFile":{},"reporters":{}}}"#;
    let ng = |test: &str, schema: &str| {
        let workspace = format!(r#"{{"projects":{{"shop":{{"architect":{{"test":{test}}}}}}}}}"#);
        app(
            &format!("node {NG} test"),
            &[
                (NG, &runner("--output-file", PASSES)),
                ("node_modules/@angular/build/package.json", "{}"),
                (
                    "node_modules/@angular/build/src/builders/unit-test/schema.json",
                    schema,
                ),
                ("angular.json", &workspace),
            ],
        )
    };
    let t = ng(r#"{"builder":"@angular/build:unit-test"}"#, since_21);
    assert_eq!(
        results(t.path())[0].0,
        "app::src/cart.test.ts > cart > empty > adds"
    );
    assert_eq!(
        args(t.path()),
        [r#"["test","--reporters=default","--reporters=json","--output-file=FILE"]"#]
    );
    for (test, schema) in [
        (
            r#"{"builder":"@angular/build:unit-test","options":{"runner":"karma"}}"#,
            since_21,
        ),
        (r#"{"builder":"@angular/build:karma"}"#, since_21),
        // Its own reporters, which ours would replace.
        (
            r#"{"builder":"@angular/build:unit-test","options":{"reporters":["dots"]}}"#,
            since_21,
        ),
        // Angular 20, which has no such option.
        (
            r#"{"builder":"@angular/build:unit-test"}"#,
            r#"{"properties":{"reporters":{}}}"#,
        ),
    ] {
        let t = ng(test, schema);
        assert_eq!(results(t.path()), [("npm:app".into(), Pass, None)]);
        assert_eq!(args(t.path()), [r#"["test"]"#]);
    }
}

/// The part of Vitest that says what the project set up, which is `config`.
fn api(config: &str) -> String {
    format!(
        "export const parseCLI = () => ({{ options: {{}} }});\n\
         export const resolveConfig = async () => ({{ test: {config} }});\n"
    )
}

#[test]
fn the_reporters_a_configuration_names_stay() {
    let ours = r#""--reporter=json","--outputFile.json=FILE"]"#;
    for (config, asked) in [
        (
            "{ reporters: [['dot', {}], ['./mine.js', {}]] }",
            format!(r#"["run","--reporter=dot","--reporter=./mine.js",{ours}"#),
        ),
        // No flags say these, and taking their place could turn a failing run
        // into one that passes.
        (
            "{ reporters: [['default', {}], ['junit', { outputFile: 'x' }]] }",
            r#"["run"]"#.into(),
        ),
        ("{ reporters: [{ onInit() {} }] }", r#"["run"]"#.into()),
        (
            "{ reporters: [['json', {}]], outputFile: 'mine.json' }",
            r#"["run"]"#.into(),
        ),
    ] {
        let t = app(
            &format!("node {VITEST} run"),
            &[
                (VITEST, &runner("--outputFile.json", PASSES)),
                ("node_modules/vitest/dist/node.js", &api(config)),
                ("node_modules/vitest/package.json", r#"{"type":"module"}"#),
            ],
        );
        results(t.path());
        assert_eq!(args(t.path()), [asked], "{config}");
    }
}

/// Vite sets `NODE_ENV` as it reads a configuration, and Vitest then leaves it
/// as it finds it, where it would have been `test`. What a package that the
/// configuration loads sets is set only once, so it stays.
#[test]
fn a_run_has_the_node_env_it_would_have_without_spul() {
    for (had, want) in [
        ("delete env.NODE_ENV", "unset set"),
        ("env.NODE_ENV = 'staging'", "staging set"),
    ] {
        let start = format!(
            "import {{ spawnSync }} from 'node:child_process';\n\
             const env = {{ ...process.env }};\n{had};\n\
             spawnSync('node', process.argv.slice(2), {{ env, stdio: 'inherit' }});\n"
        );
        let run = "import { writeFileSync as write } from 'node:fs';\n\
                   const { NODE_ENV = 'unset', LOADED } = process.env;\n\
                   write('env', [NODE_ENV, LOADED].join(' '));\n";
        let run = run.to_string() + &runner("--outputFile.json", PASSES);
        let reads = "process.env.NODE_ENV = 'development'; process.env.LOADED = 'set';\n";
        let reads = reads.to_string() + &api("{ reporters: ['dot'] }");
        let t = app(
            &format!("node start.js {VITEST} run"),
            &[
                ("start.js", &start),
                (VITEST, &run),
                ("node_modules/vitest/dist/node.js", &reads),
                ("node_modules/vitest/package.json", r#"{"type":"module"}"#),
            ],
        );
        assert_eq!(results(t.path()).len(), 1);
        assert!(args(t.path())[0].contains("--reporter=dot"));
        assert_eq!(fs::read_to_string(t.path().join("env")).unwrap(), want);
    }
}

#[test]
fn a_vitest_that_does_not_say_is_left_alone_where_reporters_are_set_up() {
    for (config, asked) in [
        ("export default { test: { reporters: ['dot'] } }", 1),
        ("export default {}", 4),
    ] {
        let t = app(
            &format!("node {VITEST} run"),
            &[
                (VITEST, &runner("--outputFile.json", PASSES)),
                ("vitest.config.ts", config),
            ],
        );
        results(t.path());
        assert_eq!(args(t.path())[0].split(',').count(), asked, "{config}");
    }
}

#[test]
fn a_run_that_a_test_starts_is_not_the_package_s() {
    let inner = r#"{"testResults":[{"name":"/elsewhere/bad.test.js","status":"failed",
      "assertionResults":[{"ancestorTitles":[],"title":"bad","status":"failed","failureMessages":["no"]}]}]}"#;
    let start = format!(
        "import {{ spawnSync }} from 'node:child_process';\n\
         spawnSync('node', ['{JEST}'], {{ stdio: 'inherit' }});\n"
    );
    // From a Vitest test, and from one of node's.
    let outer = start.clone() + &runner("--outputFile.json", PASSES);
    let t = app(
        &format!("node {VITEST} run"),
        &[(VITEST, &outer), (JEST, &runner("--outputFile", inner))],
    );
    let found = results(t.path());
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].1, Pass);
    let test =
        "import { test } from 'node:test';\nimport { spawnSync } from 'node:child_process';\n\
         test('starts one', () => { spawnSync('node', ['JEST']); });\n";
    let t = app(
        "node --test a.test.js",
        &[
            ("a.test.js", &test.replace("JEST", JEST)),
            (JEST, &runner("--outputFile", inner)),
        ],
    );
    assert_eq!(results(t.path()), [("app::starts one".into(), Pass, None)]);
}

/// What the runner is asked for when a run picks tests, and the names of the
/// items that are left.
fn picked(root: &Path, files: &[&str], name: Option<&str>) -> (String, Vec<String>) {
    let pick = Pick {
        files: files.iter().map(|f| root.join(f)).collect(),
        names: name.map_or(Names::Any, |n| Names::Containing(n.into())),
        part: None,
    };
    let items = Npm::new(root).test_picked(&["npm:app".into()], "abc", &pick);
    let names = items.unwrap().into_iter().map(|i| i.name).collect();
    (args(root).pop().unwrap(), names)
}

const TWO: &str = r#"{"testResults":[
  {"name":"{dir}/src/cart.test.ts","status":"passed","message":"","assertionResults":[
    {"ancestorTitles":["cart"],"title":"adds","status":"passed","failureMessages":[]},
    {"ancestorTitles":["cart"],"title":"pays","status":"pending","failureMessages":[]}]},
  {"name":"{dir}/src/pay.test.ts","status":"passed","message":"",
   "assertionResults":[{"ancestorTitles":[],"title":"adds","status":"passed","failureMessages":[]}]}]}"#;

#[test]
fn vitest_is_asked_for_the_picked_files_in_place_of_the_script_s() {
    let api = "export const parseCLI = (args) => ({ filter: args.slice(2), options: {} });
               export const resolveConfig = async () => ({ vitestConfig: {} });";
    let t = app(
        &format!("node {VITEST} run src"),
        &[
            (VITEST, &runner("--outputFile.json", TWO)),
            ("node_modules/vitest/dist/node.js", api),
            ("node_modules/vitest/package.json", r#"{"type":"module"}"#),
            ("src/cart.test.ts", ""),
        ],
    );
    let (args, names) = picked(t.path(), &["src/cart.test.ts"], Some("adds"));
    let args: Vec<String> = serde_json::from_str(&args).unwrap();
    assert!(!args.contains(&"src".to_string()), "{args:?}");
    assert!(
        args.contains(&"--testNamePattern=adds".to_string()),
        "{args:?}"
    );
    assert!(args.last().unwrap().ends_with("cart.test.ts"), "{args:?}");
    assert_eq!(names, ["app::src/cart.test.ts > cart > adds"]);
}

#[test]
fn jest_is_given_a_filter_for_the_picked_files() {
    let t = app(
        &format!("node {JEST} src"),
        &[
            (JEST, &runner("--outputFile", TWO)),
            (
                "node_modules/jest/package.json",
                r#"{"type":"module","version":"29.7.0"}"#,
            ),
            ("src/cart.test.ts", ""),
        ],
    );
    let (args, names) = picked(t.path(), &["src/cart.test.ts"], None);
    assert!(
        args.contains("jest-filter.cjs") && args.contains("\"src\""),
        "{args}"
    );
    assert!(!args.contains("testNamePattern"), "{args}");
    let cart = "app::src/cart.test.ts > cart > ";
    assert_eq!(names, [format!("{cart}adds"), format!("{cart}pays")]);
}

/// The flags a runner is given when a run says how many files run at once.
fn with_workers(t: &TempDir, workers: usize) -> Vec<String> {
    let npm = Npm::new(t.path());
    npm.set_workers(NonZeroUsize::new(workers));
    npm.test(&["npm:app".into()]).unwrap();
    serde_json::from_str(&args(t.path()).pop().unwrap()).unwrap()
}

#[test]
fn vitest_and_jest_take_the_run_s_count_in_place_of_the_script_s() {
    let vitest = |version: &str, own: &str| {
        let t = app(
            &format!("node {VITEST} run {own} src"),
            &[
                (VITEST, &runner("--outputFile.json", PASSES)),
                ("node_modules/vitest/package.json", version),
            ],
        );
        with_workers(&t, 3)
    };
    let v5 = r#"{"type":"module","version":"5.1.2"}"#;
    for own in [
        "",
        "--maxWorkers 1",
        "--max-workers=1",
        "--no-file-parallelism",
        "--fileParallelism false",
    ] {
        let args = vitest(v5, own);
        let said: Vec<_> = args
            .iter()
            .filter(|a| a.contains("orkers") || a.contains("arallelism"))
            .collect();
        assert_eq!(
            said,
            ["--maxWorkers=3", "--fileParallelism"],
            "{own}: {args:?}"
        );
        assert_eq!(args[..2], ["run", "src"], "{own}: {args:?}");
    }
    // Before 4, a project's fewest could be more than that.
    let args = vitest(r#"{"type":"module","version":"3.2.4"}"#, "");
    assert!(args.contains(&"--minWorkers=1".to_string()), "{args:?}");
    // And what it says of one pool went before what is said of all.
    for (own, flag) in [
        (
            "--poolOptions.forks.singleFork",
            "--poolOptions.forks.single",
        ),
        (
            "--poolOptions.threads.maxThreads 1",
            "--poolOptions.threads.max",
        ),
    ] {
        let args = vitest(r#"{"type":"module","version":"3.2.4"}"#, own);
        let said = args.iter().filter(|a| a.starts_with(flag)).count();
        assert_eq!((said, &*args[1]), (1, "src"), "{own}: {args:?}");
    }
    // The first ones have no such flag, and stop at one that they don't know.
    let args = vitest(r#"{"type":"module","version":"1.0.4"}"#, "");
    assert!(!args.iter().any(|a| a.contains("orkers")), "{args:?}");

    for own in [
        "",
        "--maxWorkers 1",
        "--max-workers=1",
        "-w 1",
        "-w1",
        "-iw 1",
        "--runInBand",
        "--run-in-band true",
        "-i",
        "-i true",
    ] {
        let t = app(
            &format!("node {JEST} {own} src"),
            &[(JEST, &runner("--outputFile", PASSES))],
        );
        let args = with_workers(&t, 3);
        assert_eq!(args[0], "src", "{own}: {args:?}");
        assert!(
            args.contains(&"--maxWorkers=3".to_string()),
            "{own}: {args:?}"
        );
        assert_eq!(args.len(), 4, "{own}: {args:?}");
    }
    let t = app(
        &format!("node {JEST} -it adds -- -i"),
        &[(JEST, &runner("--outputFile", PASSES))],
    );
    let args = with_workers(&t, 3);
    assert_eq!(args[..2], ["-t", "adds"], "{args:?}");
    assert_eq!(args.last().unwrap(), "-i", "{args:?}");
}

#[test]
fn vitest_and_jest_are_told_which_part_is_theirs() {
    for (runner_at, flag, files) in [
        (
            VITEST,
            "--outputFile.json",
            "node_modules/vitest/package.json",
        ),
        (JEST, "--outputFile", "node_modules/jest/package.json"),
    ] {
        let t = app(
            &format!("node {runner_at} src"),
            &[
                (runner_at, &runner(flag, PASSES)),
                (files, r#"{"type":"module","version":"30.0.0"}"#),
            ],
        );
        let pick = Pick {
            part: Some(Part { index: 1, of: 4 }),
            ..Default::default()
        };
        let npm = Npm::new(t.path());
        npm.test_picked(&["npm:app".into()], "abc", &pick).unwrap();
        let args: Vec<String> = serde_json::from_str(&args(t.path()).pop().unwrap()).unwrap();
        assert!(args.contains(&"--shard=2/4".to_string()), "{args:?}");
        // A part can be empty: there can be more machines than files.
        assert!(args.contains(&"--passWithNoTests".to_string()), "{args:?}");
    }
}

/// Jest has `--shard` from 28 on, and stops at a flag that it does not know.
#[test]
fn an_older_jest_is_given_the_files_of_its_part() {
    let asks = "const at = process.argv.find((a) => a.startsWith('--filter=')).slice(9);\n\
                const all = ['d', 'b', 'a', 'c'].map((f) => `/app/${f}.test.js`);\n\
                const { filtered } = await (await import(at)).default(all);\n\
                const { writeFileSync: say } = await import('node:fs');\n\
                say('filtered', filtered.map((f) => f.test).join());\n";
    let t = app(
        &format!("node {JEST}"),
        &[
            (JEST, &(asks.to_string() + &runner("--outputFile", PASSES))),
            (
                "node_modules/jest/package.json",
                r#"{"type":"module","version":"27.5.1"}"#,
            ),
        ],
    );
    let pick = Pick {
        part: Some(Part { index: 1, of: 2 }),
        ..Default::default()
    };
    let npm = Npm::new(t.path());
    npm.test_picked(&["npm:app".into()], "abc", &pick).unwrap();
    let args = args(t.path()).pop().unwrap();
    assert!(!args.contains("--shard"), "{args}");
    let filtered = std::fs::read_to_string(t.path().join("filtered")).unwrap();
    assert_eq!(filtered, "/app/b.test.js,/app/d.test.js");
}
