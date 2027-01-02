//! Which changed functions a node's tests notice going wrong.

use std::{
    fs,
    path::Path,
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};

use spul_build::{
    driver::Driver,
    impact::{Edits, Reached},
    BuildAdapter, Target, TargetKind,
};
use spul_gaps::{check, copy::Copy, Changed, Checked, Verdict};
use spul_protocol::{
    protocol::{ItemOutcome, RunItem, Selection, TestRunParams},
    tool::ToolResult,
};

const APP: &str = "\
log = []
def checked(n):
    return n + 1
def unchecked(n):
    return n + 1
def logs():
    log.append(1)
";

/// `py:app` over `app.py`, whose one test runs `check.py`; and `py:slow`,
/// which depends on it, with `slow.py`. A missing script is a skipped test.
struct Scripts(PathBuf);

impl BuildAdapter for Scripts {
    fn name(&self) -> &str {
        "scripts"
    }
    fn targets(&self) -> ToolResult<Vec<Target>> {
        let target = |id: &str, file: &str, deps: Vec<String>| Target {
            id: id.into(),
            kind: TargetKind::Library,
            inputs: vec![self.0.join(file)],
            deps,
            stamps: vec![],
        };
        Ok(vec![
            target("py:app", "app.py", vec![]),
            target("py:slow", "slow.py", vec!["py:app".into()]),
        ])
    }
    fn build(&self, _: &[String]) -> ToolResult<Vec<RunItem>> {
        Ok(vec![])
    }
    fn test(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        let script = match targets[0].as_str() {
            "py:app" => "check.py",
            _ => "slow.py",
        };
        let out = Command::new("python3")
            .arg(script)
            .current_dir(&self.0)
            .output()
            .unwrap();
        let outcome = match out.status.success() {
            true => ItemOutcome::Pass,
            false => ItemOutcome::Fail,
        };
        Ok(vec![
            RunItem {
                name: format!("{}::works", targets[0]),
                outcome,
                reason: None,
                error_code: None,
                details: None,
            },
            RunItem {
                name: format!("{}::elsewhere", targets[0]),
                outcome: ItemOutcome::Skipped,
                reason: None,
                error_code: None,
                details: None,
            },
        ])
    }
}

struct Repo(tempfile::TempDir);

impl Repo {
    fn new(check: &str, slow: &str) -> Repo {
        let dir = tempfile::tempdir().unwrap();
        for (file, text) in [("app.py", APP), ("check.py", check), ("slow.py", slow)] {
            fs::write(dir.path().join(file), text).unwrap();
        }
        Repo(dir)
    }
    fn driver(root: &Path) -> Driver {
        Driver::new(root).with_adapter(Scripts(root.to_path_buf()))
    }
    fn reached(&self) -> Vec<Reached> {
        let edits = Edits {
            files: vec!["app.py".into()],
            config: None,
        };
        Repo::driver(self.0.path()).reached(&edits).unwrap()
    }
    fn test(&self) {
        let params = TestRunParams {
            selection: Selection::All,
            filter: None,
            max_bytes: None,
        };
        Repo::driver(self.0.path()).test(&params).unwrap();
    }
    fn check(&self, budget: Duration) -> Vec<Checked> {
        let changed = [Changed {
            path: "app.py".into(),
            lines: vec![(1, 7)],
        }];
        check(
            self.0.path(),
            &changed,
            &self.reached(),
            budget,
            &|copy: &Copy| Repo::driver(copy.root()).into(),
        )
    }
}

/// Real projects, checked by the adapters real projects use.
struct Project(tempfile::TempDir);

impl Project {
    fn new(files: &[(&str, &str)]) -> Project {
        let dir = tempfile::tempdir().unwrap();
        for (path, text) in files {
            let at = dir.path().join(path);
            fs::create_dir_all(at.parent().unwrap()).unwrap();
            fs::write(at, text).unwrap();
        }
        Project(dir)
    }
    /// Tests it, then says what its tests make of `path` going wrong.
    fn check(&self, path: &str) -> Vec<(String, Verdict)> {
        verdicts(self.found(path))
    }
    fn found(&self, path: &str) -> Vec<Checked> {
        let root = self.0.path();
        let driver = Driver::for_repo(root);
        let params = TestRunParams {
            selection: Selection::All,
            filter: None,
            max_bytes: None,
        };
        let report = driver.test(&params).unwrap();
        let passed = |i: &&RunItem| i.outcome == ItemOutcome::Pass;
        assert!(report.items.iter().any(|i| passed(&i)), "{report:?}");
        let edits = Edits {
            files: vec![path.into()],
            config: None,
        };
        let reached = driver.reached(&edits).unwrap();
        let changed = [Changed {
            path: path.into(),
            lines: vec![(1, usize::MAX)],
        }];
        let open = |copy: &Copy| driver.for_copy(copy.root(), copy.places(), None).into();
        check(root, &changed, &reached, LONG, &open)
    }
}

/// An npm package's test script over one test that runs `code`.
fn npm_test(import: &str, code: &str) -> String {
    format!(
        "import {{ test }} from \"node:test\";\nimport assert from \"node:assert\";\n\
         {import}\ntest(\"works\", () => {{ {code} }});\n"
    )
}

#[test]
fn a_dependents_tests_see_a_corrupted_build_and_never_an_old_one() {
    let build = "node -e \"fs.cpSync('main.js','dist/main.js')\"";
    let lib = format!(
        r#"{{"name": "lib", "type": "module", "main": "dist/main.js", "scripts": {{"build": {build:?}}}}}"#
    );
    let source = "export function f() { return 1; }\nexport function g() { return 1; }\n\
                  export function h() { return 1; }\n";
    let app = npm_test(
        "import { f, g, h } from \"lib\";",
        "assert.equal(f(), 1); g(); assert.equal(h(), 1);",
    );
    let project = Project::new(&[
        ("package.json", r#"{"workspaces": ["lib", "app", "app2"]}"#),
        ("lib/package.json", &lib),
        ("lib/main.js", source),
        ("lib/dist/main.js", source),
        (
            "app/package.json",
            r#"{"name": "app", "type": "module", "dependencies": {"lib": "*"}, "scripts": {"test": "node --test"}}"#,
        ),
        ("app/main.test.js", &app),
        // Another package whose name only starts the same.
        (
            "app2/package.json",
            r#"{"name": "app2", "type": "module", "scripts": {"test": "node --test"}}"#,
        ),
        ("node_modules/.cache/x", ""),
    ]);
    link("../lib", &project.0.path().join("node_modules/lib"));
    let found = project.check("lib/main.js");
    assert_eq!(found[0], ("f".into(), Verdict::Noticed));
    let Verdict::Unnoticed { passed, .. } = &found[1].1 else {
        panic!("{found:?}")
    };
    assert_eq!(passed, &["app::works"]);
    assert_eq!(found[2], ("h".into(), Verdict::Noticed));
    let built = fs::read_to_string(project.0.path().join("lib/dist/main.js")).unwrap();
    assert_eq!(built, source, "the original's build is not touched");
}

#[test]
fn a_function_that_never_ends_when_wrong_is_noticed() {
    let source = "export function next(i) { return i + 1; }\n";
    let test = npm_test(
        "import { next } from \"./main.js\";",
        "let i = 0; while (i !== 3) i = next(i);",
    );
    let project = Project::new(&[
        ("package.json", r#"{"workspaces": ["app"]}"#),
        (
            "app/package.json",
            r#"{"name": "app", "type": "module", "scripts": {"test": "node --test"}}"#,
        ),
        ("app/main.js", source),
        ("app/main.test.js", &test),
    ]);
    let found = project.check("app/main.js");
    assert_eq!(found, [("next".into(), Verdict::Noticed)]);
}

#[test]
fn a_build_that_goes_by_dates_builds_each_corruption() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.js"), "").unwrap();
    let copy = Copy::of(dir.path(), soon()).unwrap();
    let date = |copy: &Copy| {
        let file = fs::metadata(copy.root().join("a.js")).unwrap();
        file.modified().unwrap()
    };
    copy.write("a.js", "1").unwrap();
    let first = date(&copy);
    copy.write("a.js", "2").unwrap();
    assert!(date(&copy) >= first + Duration::from_secs(2));
    // However long the tests between two writes take, what was built
    // meanwhile is older than the next.
    std::thread::sleep(Duration::from_millis(6500));
    let built = std::time::SystemTime::now();
    copy.write("a.js", "3").unwrap();
    assert!(date(&copy) >= built);
}

/// A copied environment leads to the copy: what an editable install names
/// is the original's place.
#[test]
fn a_copied_python_environment_imports_the_copy() {
    let dir = tempfile::tempdir().unwrap();
    let root = whole(dir.path());
    let out = Command::new("python3")
        .args(["-m", "venv", "--without-pip", ".venv"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/app.py"), "HERE = 'original'\n").unwrap();
    let (scripts, python) = match cfg!(windows) {
        true => (".venv/Scripts", ".venv/Scripts/python.exe"),
        false => (".venv/bin", ".venv/bin/python"),
    };
    let mut packages = root.join(".venv/Lib/site-packages");
    if !cfg!(windows) {
        let mut lib = fs::read_dir(root.join(".venv/lib")).unwrap();
        packages = lib.next().unwrap().unwrap().path().join("site-packages");
    }
    // The second is another place, whose name only starts the same.
    let editable = format!(
        "{}\n{}-lib/src\n",
        root.join("src").display(),
        root.display()
    );
    fs::write(packages.join("__editable__.app-1.pth"), &editable).unwrap();
    // On Windows, tools may write it in lower case, or not in UTF-8.
    let old = root.join("src").to_string_lossy().to_lowercase();
    if cfg!(windows) {
        fs::write(packages.join("easy-install.pth"), &old).unwrap();
        fs::write(packages.join("other.pth"), b"C:\\Jos\xe9\n").unwrap();
    }
    let script = format!("#!{}\n", root.join(python).display());
    fs::write(root.join(scripts).join("app"), &script).unwrap();
    // On Windows a script is a program with that line in it.
    for (name, line) in [("app.exe", &*script), ("other.exe", "#!python\n")] {
        let program = [b"MZ\xff", line.as_bytes()].concat();
        fs::write(root.join(scripts).join(name), program).unwrap();
    }

    // An environment kept elsewhere is copied too, with the links in it.
    let elsewhere = tempfile::tempdir().unwrap();
    let kept = whole(elsewhere.path()).join("env");
    fs::rename(root.join(".venv"), &kept).unwrap();
    let packages = kept.join(packages.strip_prefix(root.join(".venv")).unwrap());
    if !kept.join("lib64").exists() {
        link("lib", &kept.join("lib64"));
    }
    link(&kept, &root.join(".venv"));

    // The `editables` package finds a project from a module of its own.
    let finder = format!("HERE = {:?}\n", root.join("src"));
    fs::write(packages.join("_editable_impl_app.py"), finder).unwrap();

    let copy = Copy::of(&root, soon()).unwrap();
    let lib64 = copy.root().join(".venv/lib64").canonicalize().unwrap();
    assert_eq!(lib64, copy.root().join(".venv/lib").canonicalize().unwrap());
    copy.write("src/app.py", "HERE = 'copy'\n").unwrap();
    let out = Command::new(copy.root().join(python))
        .args(["-c", "import app; print(app.HERE)"])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "copy",
        "{out:?}"
    );
    let in_scripts = |name: &str| copy.root().join(scripts).join(name);
    let script = fs::read_to_string(in_scripts("app")).unwrap();
    assert!(script.contains(&*copy.root().to_string_lossy()), "{script}");
    // It would run the original.
    assert_eq!(in_scripts("app.exe").exists(), !cfg!(windows));
    assert!(in_scripts("other.exe").exists());
    let in_lib = packages.strip_prefix(kept.join(match cfg!(windows) {
        true => "Lib",
        false => "lib",
    }));
    let in_copy = lib64.join(in_lib.unwrap());
    let finder = fs::read_to_string(in_copy.join("_editable_impl_app.py")).unwrap();
    let named = format!("{:?}", copy.root().join("src"));
    assert!(finder.contains(&named), "{finder}");
    if cfg!(windows) {
        let easy = fs::read_to_string(in_copy.join("easy-install.pth")).unwrap();
        assert_eq!(Path::new(&easy), copy.root().join("src"));
        assert!(!in_copy.join("other.pth").exists());
    }
    let path_file = |at: &Path| fs::read_to_string(at.join("__editable__.app-1.pth")).unwrap();
    let sibling = format!("\n{}-lib/src\n", root.display());
    assert!(path_file(&in_copy).ends_with(&sibling), "it is not copied");
    assert_eq!(path_file(&packages), editable);
}

fn soon() -> Instant {
    Instant::now() + LONG
}

const LONG: Duration = Duration::from_secs(600);

fn verdicts(found: Vec<Checked>) -> Vec<(String, Verdict)> {
    found.into_iter().map(|c| (c.name, c.verdict)).collect()
}

#[test]
fn a_function_no_test_checks_is_told_from_one_a_test_does() {
    let repo = Repo::new(
        "import app\nassert app.checked(1) == 2\napp.unchecked(1)\n",
        "",
    );
    repo.test();
    let before = fs::read_to_string(repo.0.path().join("app.py")).unwrap();
    let unnoticed = Verdict::Unnoticed {
        node: "py:app".into(),
        passed: vec!["py:app::works".into(), "py:slow::works".into()],
        skipped: 2,
    };
    assert_eq!(
        verdicts(repo.check(LONG)),
        [
            ("checked".into(), Verdict::Noticed),
            ("unchecked".into(), unnoticed.clone()),
            ("logs".into(), unnoticed),
            (
                "the other code that changed".into(),
                Verdict::Unknown {
                    node: "py:app".into(),
                    why: "only functions are checked this way, and not constructors".into(),
                }
            ),
        ]
    );
    let after = fs::read_to_string(repo.0.path().join("app.py")).unwrap();
    assert_eq!(before, after, "the working tree is never touched");
}

#[test]
fn functions_corrupted_within_one_second_are_not_mistaken_for_each_other() {
    // Python tells a changed file by its size and the second it changed.
    let mut app = String::new();
    let mut check = String::from("import app\n");
    for i in 0..8 {
        app += &format!("def f{i}():\n    return {i}\n");
        check += &match i % 2 {
            0 => format!("app.f{i}()\n"),
            _ => format!("assert app.f{i}() == {i}\n"),
        };
    }
    let repo = Repo::new(&check, "");
    fs::write(repo.0.path().join("app.py"), app).unwrap();
    repo.test();
    let changed = [Changed {
        path: "app.py".into(),
        lines: vec![(1, 16)],
    }];
    let root = repo.0.path();
    let found = verdicts(spul_gaps::check(
        root,
        &changed,
        &repo.reached(),
        LONG,
        &|copy: &Copy| Repo::driver(copy.root()).into(),
    ));
    let noticed: Vec<bool> = found.iter().map(|(_, v)| *v == Verdict::Noticed).collect();
    assert_eq!(
        noticed,
        [false, true, false, true, false, true, false, true]
    );
}

#[test]
fn a_test_of_what_depends_on_it_can_notice_too() {
    let slow = "import app\nassert app.unchecked(1) == 2\n";
    let repo = Repo::new("import app\n", slow);
    repo.test();
    let found = verdicts(repo.check(LONG));
    assert_eq!(found[1], ("unchecked".into(), Verdict::Noticed));
}

#[test]
fn what_cannot_be_told_is_unknown_and_never_unnoticed() {
    let why = |repo: &Repo, budget| match &repo.check(budget)[0].verdict {
        Verdict::Unknown { why, .. } => why.clone(),
        other => panic!("{other:?}"),
    };
    let repo = Repo::new("import app\n", "");
    assert!(why(&repo, LONG).contains("not passed on this code"));
    repo.test();
    assert!(why(&repo, Duration::ZERO).contains("was up"));

    // Passes here and fails in the copy: failing there says nothing.
    let here = repo.0.path().canonicalize().unwrap();
    let only_here = format!("import os\nassert os.path.samefile(os.getcwd(), {here:?})\n");
    fs::write(repo.0.path().join("check.py"), only_here).unwrap();
    repo.test();
    assert!(why(&repo, LONG).contains("fail in a copy"));
}

#[test]
fn a_copy_keeps_workspace_links_inside_it_and_leaves_out_the_cargo_target() {
    let dir = tempfile::tempdir().unwrap();
    let at = |p: &str| dir.path().join(p);
    for d in [
        "lib",
        "node_modules/@own",
        "node_modules/dep",
        "target/spul",
        ".git",
    ] {
        fs::create_dir_all(at(d)).unwrap();
    }
    fs::write(at("lib/main.js"), "here").unwrap();
    fs::write(at("node_modules/dep/index.js"), "dep").unwrap();
    link("../../lib", &at("node_modules/@own/lib"));
    link(at("lib"), &at("absolute"));
    let copy = Copy::of(dir.path(), soon()).unwrap();
    copy.write("lib/main.js", "wrong").unwrap();
    let read = |p: &str| fs::read_to_string(copy.root().join(p)).unwrap();
    assert_eq!(read("node_modules/@own/lib/main.js"), "wrong");
    assert_eq!(read("absolute/main.js"), "wrong");
    assert_eq!(read("node_modules/dep/index.js"), "dep");
    assert!(!copy.root().join("node_modules/.cache").exists());
    assert_eq!(fs::read_to_string(at("lib/main.js")).unwrap(), "here");
    assert!(!copy.root().join("target").exists() && !copy.root().join(".git").exists());
}

/// One npm package, `app`, with these scripts, `main.js` and test.
fn app(scripts: &str, main: &str, test: &str) -> Project {
    let manifest = format!(r#"{{"name": "app", "type": "module", "scripts": {{{scripts}}}}}"#);
    Project::new(&[
        ("package.json", r#"{"workspaces": ["app"]}"#),
        ("app/package.json", &manifest),
        ("app/main.js", main),
        ("app/main.test.js", test),
    ])
}

const NODE_TEST: &str = r#""test": "node --test""#;
const TAX: &str = "export function tax() { return 1; }\n";

fn why(verdict: &Verdict) -> &str {
    match verdict {
        Verdict::Unknown { why, .. } => why,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_test_that_runs_on_a_daemon_is_unknown_when_none_serves_the_copy() {
    let test = "import { test } from \"node:test\";\nimport { tax } from \"./main.js\";\n\
        test(\"plain\", () => { tax(); });\n\
        test(\"promoted\", (t) => { const url = process.env.SPUL_URL; if (url) t.todo(`tool_error: cannot connect to ${url}`); });\n";
    let found = app(NODE_TEST, TAX, test).check("app/main.js");
    assert!(why(&found[0].1).contains("daemon"), "{found:?}");

    // One that cannot run in the original either is only skipped.
    let test = test.replace(
        "if (url) t.todo(`tool_error: cannot connect to ${url}`)",
        "t.todo(`tool_error: ${url ? 1 : 2}`)",
    );
    let found = app(NODE_TEST, TAX, &test).check("app/main.js");
    assert!(
        matches!(found[0].1, Verdict::Unnoticed { skipped: 1, .. }),
        "{found:?}"
    );
}

#[test]
fn a_test_that_can_no_longer_tell_is_not_one_that_passes() {
    let test = |when: &str| {
        format!(
            "import {{ test }} from \"node:test\";\nimport fs from \"node:fs\";\n\
             import {{ tax }} from \"./main.js\";\n\
             test(\"plain\", () => {{ tax(); }});\n\
             test(\"shown\", (t) => {{ if ({when}) t.todo(\"tool_error: the app is busy\"); }});\n"
        )
    };
    // The app never settles once the function is wrong.
    let found = app(NODE_TEST, TAX, &test("tax() !== 1")).check("app/main.js");
    let said = "with it wrong, app::shown could not tell (the app is busy)";
    assert_eq!(why(&found[0].1), said);

    // Another test of that name that never runs is not it.
    let test_of_two = npm_test("import { tax } from \"./main.js\";", "tax();");
    let project = app(NODE_TEST, TAX, &test_of_two);
    let later =
        "import { test } from \"node:test\";\ntest(\"works\", { skip: \"later\" }, () => {});\n";
    fs::write(project.0.path().join("app/two.test.js"), later).unwrap();
    let found = project.check("app/main.js");
    assert!(
        matches!(found[0].1, Verdict::Unnoticed { skipped: 1, .. }),
        "{found:?}"
    );

    // Spul cannot do in a copy what it could in the original.
    let project = app(NODE_TEST, TAX, &test("!fs.existsSync(\"../target/here\")"));
    fs::create_dir_all(project.0.path().join("target")).unwrap();
    fs::write(project.0.path().join("target/here"), "").unwrap();
    let found = project.check("app/main.js");
    let said = "in a copy of the repository, app::shown could not tell (the app is busy)";
    assert_eq!(why(&found[0].1), said);
}

#[test]
fn code_broken_on_purpose_records_no_tapes() {
    // A suite that records asks the real services, not its tapes.
    let test = npm_test(
        "import { tax } from \"./main.js\";",
        "if (process.env.SPUL_URL === \"ws://127.0.0.1:1\") \
         assert.equal(process.env.SPUL_RECORD_TAPES, \"\"); tax();",
    );
    let found = app(NODE_TEST, TAX, &test).check("app/main.js");
    assert!(matches!(found[0].1, Verdict::Unnoticed { .. }), "{found:?}");
}

#[test]
fn a_file_that_is_a_link_out_of_the_repository_is_never_written() {
    let elsewhere = tempfile::tempdir().unwrap();
    let shared = elsewhere.path().join("shared.js");
    fs::write(&shared, TAX).unwrap();
    let test = npm_test(
        "import { tax } from \"./shared.js\";",
        "assert.equal(tax(), 1);",
    );
    let project = app(NODE_TEST, TAX, &test);
    link(&shared, &project.0.path().join("app/shared.js"));
    let date = || fs::metadata(&shared).unwrap().modified().unwrap();
    let before = date();
    let found = project.check("app/shared.js");
    // In the copy it is a file of its own.
    assert_eq!(found[0].1, Verdict::Noticed);
    assert_eq!(date(), before);
}

#[test]
fn a_build_that_is_slow_once_the_code_changed_is_not_a_test_that_notices() {
    // It builds only what is new, and then takes longer than tests may.
    let build = "const fs = require('fs'); const now = fs.readFileSync('main.js', 'utf8'); \
        fs.mkdirSync('dist', { recursive: true }); \
        if (!fs.existsSync('dist/main.js') || fs.readFileSync('dist/main.js', 'utf8') !== now) \
        setTimeout(() => fs.writeFileSync('dist/main.js', now), \
        now.includes('~') ? 14000 : 0)";
    let scripts = format!(
        r#""build": {:?}, {NODE_TEST}"#,
        format!("node -e \"{build}\"")
    );
    let test = npm_test("import { tax } from \"./dist/main.js\";", "tax();");
    let found = app(&scripts, TAX, &test).check("app/main.js");
    assert!(matches!(found[0].1, Verdict::Unnoticed { .. }), "{found:?}");
}

/// Most of the time a check takes can be its builds.
#[test]
fn a_package_is_built_once_for_each_run_of_its_tests() {
    let log = tempfile::tempdir().unwrap();
    let count = |what: &str| {
        let text = fs::read_to_string(log.path().join("log")).unwrap_or_default();
        text.lines().filter(|l| *l == what).count()
    };
    let at = format!("{:?}", log.path().join("log"));
    let project = app(
        &format!(r#""build": "node build.mjs", {NODE_TEST}"#),
        TAX,
        &npm_test(
            "import fs from \"node:fs\";\nimport { tax } from \"./dist/main.js\";",
            &format!("fs.appendFileSync({at}, \"test\\n\"); tax();"),
        ),
    );
    // Not `cpSync`: Windows copies the date too, and then a build of what is
    // there already changes nothing, which is one that Spul does not trust.
    let build = format!(
        "import fs from \"node:fs\";\nfs.appendFileSync({at}, \"build\\n\");\n\
         fs.mkdirSync(\"dist\", {{ recursive: true }});\n\
         fs.writeFileSync(\"dist/main.js\", fs.readFileSync(\"main.js\"));\n"
    );
    fs::write(project.0.path().join("app/build.mjs"), build).unwrap();
    let found = project.check("app/main.js");
    assert!(matches!(found[0].1, Verdict::Unnoticed { .. }), "{found:?}");
    assert!(count("test") > 2, "{}", count("test"));
    assert_eq!(count("build"), count("test"));
}

/// Its build also writes where Spul does not look, and another package's
/// tests clear that away.
#[test]
fn a_build_is_run_again_after_tests_that_can_have_undone_it() {
    let build =
        "node -e \"fs.cpSync('main.js','dist/main.js');fs.cpSync('main.js','../out/main.js')\"";
    let lib = format!(
        r#"{{"name": "lib", "type": "module", "main": "dist/main.js", "scripts": {{"build": {build:?}, {NODE_TEST}}}}}"#
    );
    let project = Project::new(&[
        ("package.json", r#"{"workspaces": ["lib", "app"], "type": "module"}"#),
        ("lib/package.json", &lib),
        ("lib/main.js", TAX),
        (
            "lib/main.test.js",
            &npm_test(
                "const at = [\"..\", \"out\", \"main.js\"].join(\"/\");\nconst { tax } = await import(at);",
                "tax();",
            ),
        ),
        (
            "app/package.json",
            &format!(
                r#"{{"name": "app", "type": "module", "dependencies": {{"lib": "*"}}, "scripts": {{{NODE_TEST}}}}}"#
            ),
        ),
        (
            "app/main.test.js",
            &npm_test(
                "import fs from \"node:fs\";\nimport { tax } from \"lib\";",
                "tax(); fs.rmSync(\"../out\", { recursive: true, force: true });",
            ),
        ),
    ]);
    let root = project.0.path();
    fs::create_dir_all(root.join("node_modules")).unwrap();
    link("../lib", &root.join("node_modules/lib"));
    let found = project.check("lib/main.js");
    assert!(matches!(found[0].1, Verdict::Unnoticed { .. }), "{found:?}");
}

#[test]
fn what_a_failed_test_leaves_behind_is_not_taken_for_noticing() {
    let main = "export function a() { return 1; }\nexport function b() { return 1; }\n\
        export function c() { return 1; }\n";
    // It cleans up only if it passes, and cannot run over what it left.
    let test = npm_test(
        "import { a, b, c } from \"./main.js\";\nimport fs from \"node:fs\";",
        "fs.mkdirSync(\"work\"); assert.equal(a(), 1); b(); assert.equal(c(), 1); fs.rmdirSync(\"work\");",
    );
    let found = app(NODE_TEST, main, &test).check("app/main.js");
    assert_eq!(found[0].1, Verdict::Noticed);
    assert!(matches!(found[1].1, Verdict::Unnoticed { .. }), "{found:?}");
    assert_eq!(found[2].1, Verdict::Noticed);
}

#[test]
fn an_edit_during_the_check_changes_nothing_it_says() {
    let test = npm_test(
        "import { tax } from \"./main.js\";\nimport { two } from \"./two.js\";",
        "tax(); two();",
    );
    let project = app(NODE_TEST, TAX, &test);
    let root = project.0.path();
    let two = "export function two() { return 2; }\n";
    fs::write(root.join("app/two.js"), two).unwrap();
    let driver = Driver::for_repo(root);
    let params = TestRunParams {
        selection: Selection::All,
        filter: None,
        max_bytes: None,
    };
    driver.test(&params).unwrap();
    let files = ["app/main.js", "app/two.js"];
    let edits = Edits {
        files: files.iter().map(PathBuf::from).collect(),
        config: None,
    };
    let reached = driver.reached(&edits).unwrap();
    let changed = files.map(|path| Changed {
        path: path.into(),
        lines: vec![(1, 1)],
    });
    // The copy has been made by now.
    let open = |copy: &Copy| {
        let edited = format!("import \"./new.js\";\n{two}");
        fs::write(root.join("app/two.js"), edited).unwrap();
        driver.for_copy(copy.root(), copy.places(), None).into()
    };
    let found = verdicts(check(root, &changed, &reached, LONG, &open));
    assert_eq!(found.len(), 2);
    for (name, verdict) in &found {
        assert!(
            matches!(verdict, Verdict::Unnoticed { .. }),
            "{name}: {verdict:?}"
        );
    }
}

#[test]
fn a_value_nothing_reads_is_no_finding_if_a_test_sees_what_is_done() {
    let main = "export const items = [];\n\
        export function add(x) { return items.push(x); }\n\
        export function log(x) { return items.concat(x); }\n\
        export const tax = (x) => x * 2;\n";
    let test = npm_test(
        "import { items, add, log, tax } from \"./main.js\";",
        "add(1); assert.equal(items.length, 1); log(1); assert.ok(tax(2) !== undefined);",
    );
    let project = app(NODE_TEST, main, &test);
    let found = project.found("app/main.js");
    let of = |name: &str| found.iter().find(|c| c.name == name).unwrap();
    assert_eq!(of("add").verdict, Verdict::Noticed);
    // Nothing at all is seen of this one.
    assert!(matches!(of("log").verdict, Verdict::Unnoticed { .. }));
    assert!(!of("log").returns);
    // This one is read, though never checked.
    assert!(matches!(of("tax").verdict, Verdict::Unnoticed { .. }));
    assert!(of("tax").returns);
}

#[test]
fn a_linter_among_the_tests_does_not_notice_for_them() {
    // The first is short however it is written.
    let main = "export const said = [];\nexport function v() { said.push(1); }\n\
        export function tax() { return 1; }\n";
    let lint = "node -e \"if (fs.readFileSync('main.js', 'utf8').split('\\n').some((l) => l.length > 120)) process.exit(1)\"";
    let scripts = format!(r#""test": {:?}"#, format!("node --test && {lint}"));
    let test = npm_test(
        "import { said, v, tax } from \"./main.js\";",
        "v(); tax(); assert.equal(said.length, 1);",
    );
    let found = app(&scripts, main, &test).check("app/main.js");
    assert_eq!(found[0], ("v".into(), Verdict::Noticed), "{found:?}");
    assert!(why(&found[1].1).contains("linter"), "{found:?}");
}

#[test]
fn a_caller_that_needs_a_promise_does_not_notice_for_a_test() {
    let main = "export function save(x) { return Promise.resolve(x).then(() => {}); }\n\
        const done = [];\n\
        export function mark(x) { return done.push(x); }\nexport const marks = () => done.length;\n";
    // Its failure leaves something behind as well.
    let test = npm_test(
        "import { save, mark, marks } from \"./main.js\";\nimport fs from \"node:fs\";",
        "save(1).catch(() => {}); fs.mkdirSync(\"work\"); mark(1); assert.equal(marks(), 1); fs.rmdirSync(\"work\");",
    );
    let found = app(NODE_TEST, main, &test).check("app/main.js");
    assert!(matches!(found[0].1, Verdict::Unnoticed { .. }), "{found:?}");
    assert_eq!(found[1], ("mark".into(), Verdict::Noticed));
}

#[test]
fn what_a_test_that_passed_leaves_behind_is_not_taken_for_noticing() {
    let main = "export function a() { return 1; }\nexport function b() { return 1; }\n";
    // It keeps the first value it sees that is not 1, and fails over it later.
    let test = npm_test(
        "import { a, b } from \"./main.js\";\nimport fs from \"node:fs\";",
        "b(); assert.ok(!fs.existsSync(\"kept\")); if (a() !== 1) fs.writeFileSync(\"kept\", \"\");",
    );
    let found = app(NODE_TEST, main, &test).check("app/main.js");
    assert!(matches!(found[1].1, Verdict::Unnoticed { .. }), "{found:?}");
}

/// Whatever a build in the copy writes, it writes there.
#[test]
fn a_build_never_writes_broken_code_where_the_original_leads() {
    let elsewhere = tempfile::tempdir().unwrap();
    let (www, one) = (
        elsewhere.path().join("www"),
        elsewhere.path().join("one.js"),
    );
    fs::create_dir(&www).unwrap();
    fs::write(&one, TAX).unwrap();
    let client = "generated/index.js";
    let build = format!(
        "node -e \"for (const to of ['dist/main.js', 'one.js', '../node_modules/{client}']) fs.writeFileSync(to, fs.readFileSync('main.js'))\""
    );
    let scripts = format!(r#""build": {build:?}, {NODE_TEST}"#);
    let test = npm_test(
        "import { tax } from \"./dist/main.js\";",
        "assert.equal(tax(), 1);",
    );
    let project = app(&scripts, TAX, &test);
    let root = project.0.path();
    fs::create_dir_all(root.join("node_modules/generated")).unwrap();
    fs::write(root.join("node_modules").join(client), TAX).unwrap();
    link(&www, &root.join("app/dist"));
    link(&one, &root.join("app/one.js"));
    assert_eq!(
        project.check("app/main.js"),
        [("tax".into(), Verdict::Noticed)]
    );
    for at in [
        www.join("main.js"),
        one,
        root.join("node_modules").join(client),
    ] {
        assert_eq!(fs::read_to_string(&at).unwrap(), TAX, "{at:?}");
    }
}

#[cfg(unix)]
#[test]
fn a_copy_is_private_bounded_and_ends_where_links_go_round() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let dir = tempfile::tempdir().unwrap();
    let at = |p: &str| dir.path().join(p);
    fs::create_dir_all(at("env/bin")).unwrap();
    fs::write(at("env/pyvenv.cfg"), "").unwrap();
    symlink(".", at("env/a")).unwrap();
    symlink("..", at("env/bin/b")).unwrap();
    symlink("/dev/null", at("null")).unwrap();
    symlink("nowhere", at("dangling")).unwrap();
    symlink(at("gone/file"), at("lost")).unwrap();
    let copy = Copy::of(dir.path(), soon()).unwrap();
    let place = copy.root().to_path_buf();
    let is_whole = |p: &&Path| p.join(".made-by-spul-gaps").is_file();
    let whole = place.ancestors().find(is_whole).unwrap().to_path_buf();
    let mode = fs::metadata(&whole).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    assert_eq!(
        place.join("env/a").canonicalize().unwrap(),
        place.join("env")
    );
    assert_eq!(
        fs::read_link(place.join("lost")).unwrap(),
        place.join("gone/file")
    );
    // Also where a test took the right to write away.
    fs::create_dir(place.join("closed")).unwrap();
    fs::write(place.join("closed/file"), "").unwrap();
    fs::set_permissions(place.join("closed"), fs::Permissions::from_mode(0o500)).unwrap();
    drop(copy);
    assert!(!whole.exists());

    let why = |until| Copy::of(dir.path(), until).err().unwrap().to_string();
    assert!(why(Instant::now()).contains("too long"));
    // A file of holes takes no room here, and would in a copy.
    let huge = fs::File::create(at("huge")).unwrap();
    huge.set_len(1 << 40).unwrap();
    let start = Instant::now();
    assert!(why(soon()).contains("too large"));
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_copy_left_behind_is_removed_once_no_check_can_be_using_it() {
    let left = |name: &str, age: u64, marked: bool| {
        let at = std::env::temp_dir().join(format!("{name}{}", std::process::id()));
        fs::create_dir(&at).unwrap();
        if marked {
            fs::write(at.join(".made-by-spul-gaps"), "").unwrap();
        }
        let made = std::time::SystemTime::now() - Duration::from_secs(age);
        let mut open = fs::File::options();
        open.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // A directory opens only with FILE_FLAG_BACKUP_SEMANTICS.
            open.write(true).custom_flags(0x0200_0000);
        }
        open.open(&at).unwrap().set_modified(made).unwrap();
        at
    };
    let old = left("spul-gaps-old-", 7200, true);
    let new = left("spul-gaps-new-", 60, true);
    let other = left("spul-gaps-of-mine-", 7200, false);
    let dir = tempfile::tempdir().unwrap();
    let _copy = Copy::of(dir.path(), soon()).unwrap();
    let still = [&old, &new, &other].map(|at| at.exists());
    for at in [old, new, other] {
        let _ = fs::remove_dir_all(at);
    }
    assert_eq!(still, [false, true, true]);
}

/// `dir` without links, as people write it: Windows puts `\\?\` before it.
fn whole(dir: &Path) -> PathBuf {
    let dir = dir.canonicalize().unwrap();
    let text = dir.to_string_lossy();
    text.strip_prefix(r"\\?\")
        .map_or(dir.clone(), PathBuf::from)
}

/// Makes the link `at` to `to`. On Windows, one to a file takes Developer
/// Mode or an administrator.
fn link(to: impl AsRef<Path>, at: &Path) {
    let to = to.as_ref();
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, at).unwrap();
    #[cfg(windows)]
    {
        let to = PathBuf::from(to.to_string_lossy().replace('/', "\\"));
        let there = at.parent().unwrap().join(&to);
        if there.is_dir() {
            junction::create(there, at).unwrap();
        } else {
            std::os::windows::fs::symlink_file(to, at).unwrap();
        }
    }
}

/// Files at these paths, and links, whose text follows an arrow.
fn lay_out(at: &Path, files: &[&str]) {
    let mut links = Vec::new();
    for file in files {
        let (path, to) = file.split_once(" -> ").unwrap_or((file, ""));
        let path = at.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        match to {
            "" => fs::write(&path, *file).unwrap(),
            to => links.push((to, path)),
        }
    }
    // Windows makes another kind of link to a directory, so it is to be
    // there by now.
    for (to, path) in links {
        link(to, &path);
    }
}

#[test]
fn what_links_lead_to_keeps_what_is_around_it() {
    let dir = tempfile::tempdir().unwrap();
    let all = whole(dir.path());
    lay_out(
        &all,
        &[
            // pnpm, in a workspace the repository is one member of.
            "node_modules/.pnpm/a@1/node_modules/a/index.js",
            "node_modules/.pnpm/a@1/node_modules/b -> ../../b@1/node_modules/b",
            "node_modules/.pnpm/b@1/node_modules/b/index.js",
            "repo/node_modules/a -> ../../node_modules/.pnpm/a@1/node_modules/a",
            "node_modules/t/lib.js",
            "node_modules/t/bin/t.js",
            "repo/node_modules/.bin/t.js -> ../../../node_modules/t/bin/t.js",
            // The package an example is of.
            "repo/node_modules/up -> ../..",
            "index.js",
            // Two names of one file, one of them through a directory.
            "out/main.js",
            "repo/one.js -> dist/main.js",
            "repo/dist -> ../out",
            "repo/two.js -> ../out/main.js",
            "repo/temp -> /",
            // A package of another workspace, with what is hoisted there.
            "ws/node_modules/hoisted/index.js",
            "ws/packages/lib/index.js",
            "repo/node_modules/lib -> ../../ws/packages/lib",
            // One file, which needs another.
            "shared/help.js",
            "shared/one.js",
            "repo/shared.js -> ../shared/one.js",
            "repo/yet.log -> ../out/yet.log",
        ],
    );
    let copy = Copy::of(&all.join("repo"), soon()).unwrap();
    let root = copy.root();
    let real = |p: &str| root.join(p).canonicalize().unwrap();
    let read = |p: PathBuf| fs::read_to_string(p).unwrap();
    assert!(read(real("node_modules/a").join("../b/index.js")).contains("b@1"));
    assert!(read(real("node_modules/.bin/t.js").with_file_name("../lib.js")).contains("lib"));
    let hoisted = real("node_modules/lib").join("../../node_modules/hoisted/index.js");
    assert!(read(hoisted).contains("hoisted"));
    assert!(read(real("shared.js").with_file_name("help.js")).contains("help"));
    assert_eq!(read(root.join("node_modules/up/index.js")), "index.js");
    assert_eq!(real("node_modules/up/repo"), real("."));
    fs::write(root.join("dist/main.js"), "new").unwrap();
    assert_eq!(read(root.join("one.js")), "new");
    assert_eq!(read(root.join("two.js")), "new");
    assert_eq!(read(all.join("out/main.js")), "out/main.js");
    fs::write(root.join("yet.log"), "new").unwrap();
    assert!(!all.join("out/yet.log").exists());
    // `/` holds the copy itself: nothing more of it is copied.
    assert!(!root.join("temp/etc").exists() && !root.join("temp/Windows").exists());
}

#[test]
fn a_python_environment_leads_out_only_to_its_interpreter() {
    let dir = tempfile::tempdir().unwrap();
    let all = whole(dir.path());
    lay_out(
        &all,
        &[
            "python/bin/python3",
            "repo/env/pyvenv.cfg",
            "repo/env/bin/python -> ../../../python/bin/python3",
            "cache/package/__init__.py",
            "repo/env/lib/python3/site-packages/package -> ../../../../../cache/package",
            "lib/main.py",
            "repo/lib -> ../lib",
        ],
    );
    let packages = "env/lib/python3/site-packages";
    let lib = all.join("lib").display().to_string();
    let pth = all.join("repo").join(packages).join("lib.pth");
    fs::write(&pth, &lib).unwrap();
    let mut mode = fs::metadata(&pth).unwrap().permissions();
    mode.set_readonly(true);
    fs::set_permissions(&pth, mode).unwrap();
    let copy = Copy::of(&all.join("repo"), soon()).unwrap();
    let real = |p: &str| copy.root().join(p).canonicalize().unwrap();
    assert_eq!(
        real("env/bin/python"),
        all.join("python/bin/python3").canonicalize().unwrap()
    );
    fs::write(real(packages).join("package/new"), "").unwrap();
    assert!(!all.join("cache/package/new").exists());
    let path = fs::read_to_string(real(packages).join("lib.pth")).unwrap();
    let path = Path::new(&path);
    assert!(path.starts_with(copy.root().parent().unwrap()), "{path:?}");
    assert_eq!(path.canonicalize().unwrap(), real("lib"));
}

#[test]
fn a_repository_named_through_a_link_is_copied_the_same() {
    let dir = tempfile::tempdir().unwrap();
    lay_out(
        dir.path(),
        &["real/a.js", "named -> real", "real/me -> ../named"],
    );
    let copy = Copy::of(&dir.path().join("named"), soon()).unwrap();
    let text = fs::read_to_string(copy.root().join("me/a.js"));
    assert_eq!(text.unwrap(), "real/a.js");
}

#[test]
fn a_changed_return_no_test_reaches_is_told_from_the_others() {
    let app = "def f(n):\n    if n > 9:\n        return 9\n    return n\n";
    let repo = Repo::new("import app\nassert app.f(1) == 1\n", "");
    fs::write(repo.0.path().join("app.py"), app).unwrap();
    repo.test();
    let of = |line| {
        let changed = [Changed {
            path: "app.py".into(),
            lines: vec![(line, line)],
        }];
        let open = |copy: &Copy| Repo::driver(copy.root()).into();
        let mut found = check(repo.0.path(), &changed, &repo.reached(), LONG, &open);
        found.remove(0)
    };
    let new = of(3);
    assert!(matches!(new.verdict, Verdict::Unnoticed { .. }), "{new:?}");
    assert_eq!((new.line, new.returns), (3, true));
    assert_eq!(of(4).verdict, Verdict::Noticed);
}
