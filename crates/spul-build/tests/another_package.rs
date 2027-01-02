//! Tests in another package than the app they open: what reaches them, and
//! that they run on the app as it is now.

use std::{fs, path::Path};

use spul_build::driver::{Driver, Report};
use spul_protocol::protocol::{ItemOutcome, Outcome, Selection, TestRunParams};
use tempfile::TempDir;

/// A build that copies `src` to `dist`, and fails on code that says so.
const BUILD: &str = r#"node -e \"const fs = require('fs'); if (fs.readFileSync('src/index.html', 'utf8').includes('no build')) throw 'no build'; fs.cpSync('src', 'dist', { recursive: true })\""#;

const PAGE: &str = r#"
[world.fixtures.web]
match = { url = "http://web/*" }
response = { dir = "web/dist" }
"#;

/// A test that passes while the built page says `ok`.
const TEST: &str = r#"
// As if: import "@spul/test";
import { test } from "node:test";
import { readFileSync } from "node:fs";
test("the page", () => {
  if (!readFileSync(new URL("../web/dist/index.html", import.meta.url), "utf8").includes("ok")) throw new Error("broken");
});
"#;

/// A package, with what else its manifest has.
fn manifest(name: &str, more: &str) -> String {
    format!(r#"{{ "name": "{name}", "scripts": {{ {more} }} }}"#)
}

/// A workspace with a page in `web`, tests of it in `e2e` that use Spul, and
/// `files`.
fn repo(files: &[(&str, &str)]) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in [
        (
            "package.json",
            r#"{ "private": true, "workspaces": ["web", "e2e", "packages/*"] }"#,
        ),
        ("package-lock.json", "{}"),
        // As if installed.
        ("node_modules/.package-lock.json", "{}"),
        ("spul.toml", PAGE),
        (
            "web/package.json",
            &manifest("web", &format!("\"build\": \"{BUILD}\"")),
        ),
        ("web/src/index.html", "ok"),
        (
            "e2e/package.json",
            &manifest("e2e", "\"test\": \"node --test\""),
        ),
        ("e2e/page.test.mjs", TEST),
    ]
    .iter()
    .chain(files)
    {
        write(dir.path(), path, text);
    }
    dir
}

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn test(root: &Path, selection: Selection) -> Report {
    let params = TestRunParams {
        selection,
        filter: Some("npm:e2e".into()),
        max_bytes: None,
    };
    Driver::for_repo(root).test(&params).unwrap()
}

/// Those of `ids` whose hash a change to `path` moves.
fn moved(root: &Path, path: &str, ids: &[&str]) -> Vec<String> {
    let hashes = || {
        let graph = Driver::for_repo(root).graph().unwrap();
        let hash = |id: &&str| {
            graph
                .node(id)
                .unwrap_or_else(|| panic!("{id}"))
                .hash
                .clone()
        };
        ids.iter().map(hash).collect::<Vec<_>>()
    };
    let before = hashes();
    write(root, path, "changed");
    let after = hashes();
    let changed = ids.iter().zip(before.iter().zip(&after));
    changed
        .filter(|(_, (before, after))| before != after)
        .map(|(id, _)| id.to_string())
        .collect()
}

#[test]
fn tests_run_on_the_app_as_it_is_now() {
    for selection in [Selection::Affected, Selection::All] {
        let dir = repo(&[]);
        let root = dir.path();
        // Not built yet.
        let report = test(root, selection);
        assert_eq!(report.outcome, Outcome::Pass, "{report:?}");
        write(root, "web/src/index.html", "wrong");
        let report = test(root, selection);
        assert_eq!(report.outcome, Outcome::Fail, "{report:?}");
        write(root, "web/src/index.html", "ok again");
        let report = test(root, selection);
        assert_eq!(report.outcome, Outcome::Pass, "{report:?}");
    }
}

#[test]
fn tests_of_an_app_that_does_not_build_fail_and_say_so() {
    let dir = repo(&[]);
    let root = dir.path();
    test(root, Selection::Affected);
    write(root, "web/src/index.html", "ok, no build");
    for _ in 0..2 {
        let report = test(root, Selection::Affected);
        assert_eq!(report.outcome, Outcome::Fail, "{report:?}");
        let [item] = &report.items[..] else {
            panic!("{report:?}");
        };
        assert_eq!(item.name, "npm:e2e");
        let why = item.reason.as_deref().unwrap();
        assert!(why.starts_with("npm:web did not build: "), "{why}");
        assert!(why.contains("exited with code 1"), "{why}");
    }
    write(root, "web/src/index.html", "ok");
    assert_eq!(test(root, Selection::Affected).outcome, Outcome::Pass);
}

#[test]
fn tests_run_on_the_server_that_its_package_builds_now() {
    let toml = "[services.web]\nstart = [\"node\", \"dist/main.js\"]\ndir = \"web\"\n\
                runtime = \"node\"\nport = 4001\n[slices.web]\nservices = [\"web\"]\n\
                [world]\nslice = \"web\"\n";
    let dir = repo(&[("spul.toml", toml)]);
    let root = dir.path();
    assert_eq!(test(root, Selection::Affected).outcome, Outcome::Pass);
    let report = test(root, Selection::Affected);
    let skipped = |i: &spul_protocol::protocol::RunItem| i.outcome == ItemOutcome::Skipped;
    assert!(report.items.iter().all(skipped), "{report:?}");
    write(root, "web/src/index.html", "wrong");
    assert_eq!(test(root, Selection::Affected).outcome, Outcome::Fail);
}

#[test]
fn only_tests_that_use_spul_run_in_the_world() {
    let unit = manifest("unit", "\"test\": \"node --test\"");
    let helped =
        r#"{ "name": "helped", "scripts": { "test": "x" }, "dependencies": { "helper": "*" } }"#;
    let declares = r#"{ "name": "declares", "scripts": { "test": "x" }, "devDependencies": { "@spul/test": "*" } }"#;
    let dir = repo(&[
        ("packages/unit/package.json", &unit),
        ("packages/unit/a.test.js", "import 'node:test';"),
        // On a package that only its own tests use Spul in.
        (
            "packages/leans/package.json",
            r#"{ "name": "leans", "scripts": { "test": "x" }, "dependencies": { "declares": "*", "e2e": "*" } }"#,
        ),
        ("packages/helper/package.json", r#"{ "name": "helper" }"#),
        ("packages/helper/index.js", "import '@spul/test';"),
        ("packages/helped/package.json", helped),
        ("packages/declares/package.json", declares),
        (
            "packages/beside/package.json",
            &manifest("beside", "\"test\": \"x\""),
        ),
        (
            "packages/beside/a.test.js",
            "import '../../shared/open.js';",
        ),
        ("shared/open.js", "import { test } from '@spul/test';"),
    ]);
    let all = [
        "npm:unit",
        "npm:helper",
        "npm:helped",
        "npm:declares",
        "npm:beside",
        "npm:e2e",
    ];
    assert_eq!(
        moved(dir.path(), "web/src/index.html", &all),
        ["npm:helped", "npm:declares", "npm:beside", "npm:e2e"]
    );
    let graph = Driver::for_repo(dir.path()).graph().unwrap();
    let leans = graph.node("npm:leans").unwrap();
    assert!(!leans.deps.contains(&"world:table".into()), "{leans:?}");
}

#[test]
fn spul_toml_can_say_that_tests_do_not_run_in_the_world() {
    let toml = format!("{PAGE}[build.targets.\"npm:e2e\"]\nworld = false\n");
    let dir = repo(&[("spul.toml", &toml)]);
    assert!(moved(dir.path(), "web/src/index.html", &["npm:e2e"]).is_empty());
    // And without a world there is none to run in.
    let dir = repo(&[("spul.toml", "")]);
    assert!(moved(dir.path(), "web/src/index.html", &["npm:e2e"]).is_empty());
}

/// Each app's own tests can open the other, and a library's the app that is
/// built with it. They stay nodes of their own, each built and tested by
/// itself, in an order that has what an app needs built before it.
#[test]
fn apps_and_libraries_with_tests_of_their_own_stay_apart() {
    let tests = |name: &str, more: &str| {
        format!(
            r#"{{ "name": "{name}", "scripts": {{ "build": "x", "test": "x" }}, "devDependencies": {{ "@spul/test": "*" }}, "dependencies": {{ {more} }} }}"#
        )
    };
    let toml = "[world.fixtures.admin]\nmatch = { url = \"http://admin/*\" }\n\
                response = { dir = \"packages/admin/dist\" }\n";
    let dir = repo(&[
        ("spul.toml", &format!("{PAGE}{toml}")),
        ("web/package.json", &tests("web", r#""ui": "*""#)),
        ("packages/admin/package.json", &tests("admin", "")),
        ("packages/admin/src/index.html", ""),
        ("packages/ui/package.json", &tests("ui", "")),
        ("packages/ui/src/index.js", ""),
    ]);
    let all = ["npm:web", "npm:admin", "npm:ui", "npm:e2e"];
    let root = dir.path();
    assert_eq!(moved(root, "web/src/index.html", &all), all);
    assert_eq!(moved(root, "packages/admin/src/index.html", &all), all);
    assert_eq!(moved(root, "packages/ui/src/index.js", &all), all);
    let graph = Driver::for_repo(root).graph().unwrap();
    let order: Vec<&str> = graph.nodes().map(|n| n.id.as_str()).collect();
    let at = |id: &str| order.iter().position(|o| *o == id).unwrap();
    assert!(at("npm:ui") < at("npm:web"), "{order:?}");
}

/// A package with a `build` like the page's, whose tests open the page at
/// `opens`, built in another package.
fn opener(name: &str, opens: &str, needs: &str) -> [(String, String); 3] {
    let manifest = format!(
        r#"{{ "name": "{name}", "scripts": {{ "build": "{BUILD}", "test": "node --test" }}, "dependencies": {{ {needs} }} }}"#
    );
    let dir = format!("packages/{name}");
    [
        (format!("{dir}/package.json"), manifest),
        (format!("{dir}/src/index.html"), "ok".into()),
        (
            format!("{dir}/page.test.mjs"),
            TEST.replace("../web/dist", opens),
        ),
    ]
}

fn with<'f>(more: &'f [(String, String)], files: &[(&'f str, &'f str)]) -> TempDir {
    let more = more.iter().map(|(path, text)| (&**path, &**text));
    repo(&files.iter().copied().chain(more).collect::<Vec<_>>())
}

fn run(root: &Path, filter: Option<&str>) -> Report {
    let params = TestRunParams {
        selection: Selection::Affected,
        filter: filter.map(Into::into),
        max_bytes: None,
    };
    Driver::for_repo(root).test(&params).unwrap()
}

/// Where an edge would make a cycle, what the tests open is still built.
#[test]
fn apps_that_open_each_other_are_both_built_first() {
    let fixtures = ["one", "two"].map(|name| {
        format!(
            "[world.fixtures.{name}]\nmatch = {{ url = \"http://{name}/*\" }}\n\
             response = {{ dir = \"packages/{name}/dist\" }}\n"
        )
    });
    let apps = [
        opener("one", "../two/dist", ""),
        opener("two", "../one/dist", ""),
    ]
    .concat();
    let dir = with(
        &apps,
        &[("spul.toml", &fixtures.concat()), ("e2e/page.test.mjs", "")],
    );
    let root = dir.path();
    let report = run(root, None);
    assert_eq!(report.outcome, Outcome::Pass, "{report:?}");
    for (broken, fails) in [("two", "one::the page"), ("one", "two::the page")] {
        let page = format!("packages/{broken}/src/index.html");
        write(root, &page, "wrong");
        let report = run(root, None);
        let failed = |i: &&spul_protocol::protocol::RunItem| i.outcome == ItemOutcome::Fail;
        let failed: Vec<&str> = report
            .items
            .iter()
            .filter(failed)
            .map(|i| &*i.name)
            .collect();
        assert_eq!(failed, [fails], "{report:?}");
        write(root, &page, "ok");
        assert_eq!(run(root, None).outcome, Outcome::Pass);
    }
}

fn service(start: &str, runtime: &str) -> String {
    format!(
        "[services.api]\nstart = {start}\ndir = \"packages/api\"\nruntime = \"{runtime}\"\n\
         port = 4001\n[slices.api]\nservices = [\"api\"]\n[world]\nslice = \"api\"\n"
    )
}

#[test]
fn a_server_runs_on_what_its_libraries_build_now() {
    let toml = service(r#"["node", "main.js"]"#, "node");
    let api = r#"{ "name": "api", "dependencies": { "web": "*" } }"#;
    let dir = repo(&[
        ("spul.toml", &toml),
        ("packages/api/package.json", api),
        ("packages/api/main.js", "import 'web';"),
    ]);
    let root = dir.path();
    assert_eq!(run(root, Some("npm:e2e")).outcome, Outcome::Pass);
    write(root, "web/src/index.html", "wrong");
    assert_eq!(run(root, Some("npm:e2e")).outcome, Outcome::Fail);
}

#[test]
fn a_server_that_depends_on_the_tests_is_built_first() {
    let web = format!(
        r#"{{ "name": "web", "scripts": {{ "build": "{BUILD}" }}, "devDependencies": {{ "e2e": "*" }} }}"#
    );
    let toml = service(r#"["node", "dist/main.js"]"#, "node").replace("packages/api", "web");
    let dir = repo(&[("spul.toml", &toml), ("web/package.json", &web)]);
    let root = dir.path();
    assert_eq!(run(root, None).outcome, Outcome::Pass);
    write(root, "web/src/index.html", "wrong");
    assert_eq!(run(root, None).outcome, Outcome::Fail);
    // So do the callers that build for themselves.
    let driver = Driver::for_repo(root);
    let between = driver.built_between(&["web/src/index.html".into()]);
    assert_eq!(between.unwrap(), ["npm:e2e", "npm:web"]);
    let params = spul_protocol::protocol::BuildRunParams {
        filter: Some("npm:e2e".into()),
        ..Default::default()
    };
    let built = driver.build(&params).unwrap();
    assert!(built.items.iter().any(|i| i.name == "npm:web"), "{built:?}");
}

/// Only what tests can open is built for them.
#[test]
fn a_build_that_no_test_opens_does_not_run() {
    // A development server takes its sources, and one in Python has nothing
    // to do with the package.json of a directory above.
    let ui = TEST.replace("../web/dist", "../web/src");
    let fails = r#"{ "name": "api", "scripts": { "build": "exit 1" } }"#;
    let root = r#"{ "private": true, "workspaces": ["e2e", "packages/*"], "scripts": { "build": "exit 1" } }"#;
    let next = service(r#"["node", "next", "dev"]"#, "node");
    let python = service(r#"["python", "app.py"]"#, "python");
    for files in [
        [
            ("spul.toml", &*next),
            ("packages/api/package.json", fails),
            ("e2e/page.test.mjs", &ui),
        ],
        [
            ("spul.toml", &*python),
            ("package.json", root),
            ("packages/api/app.py", ""),
        ]
        .map(|file| file),
    ] {
        let dir = repo(&files);
        write(dir.path(), "e2e/page.test.mjs", &ui);
        let report = run(dir.path(), Some("npm:e2e"));
        assert_eq!(report.outcome, Outcome::Pass, "{report:?}");
    }
}

/// A workspace where `app`'s unit tests need `lib` by way of `mid`, as built
/// in `packages/lib/dist`, and pass while it says `ok`.
fn library(files: &[(&str, &str)]) -> TempDir {
    let lib = manifest("lib", &format!("\"build\": \"{BUILD}\""));
    let app = r#"{ "name": "app", "scripts": { "test": "node --test" }, "dependencies": { "mid": "*" } }"#;
    let mid = r#"{ "name": "mid", "dependencies": { "lib": "*" } }"#;
    let unit = TEST
        .replace("../web/dist", "../lib/dist")
        .replace("@spul/test", "node:assert");
    let base = [
        ("spul.toml", ""),
        ("e2e/page.test.mjs", ""),
        ("packages/lib/package.json", &*lib),
        ("packages/lib/src/index.html", "ok"),
        ("packages/mid/package.json", mid),
        ("packages/app/package.json", app),
        ("packages/app/a.test.mjs", &*unit),
    ];
    repo(&[&base, files].concat())
}

fn outcomes(report: &Report) -> Vec<(&str, ItemOutcome)> {
    let items = report.items.iter();
    items.map(|i| (&*i.name, i.outcome)).collect()
}

const LIB: &str = "packages/lib/src/index.html";

#[test]
fn unit_tests_run_on_what_their_libraries_build_now() {
    for selection in [Selection::Affected, Selection::All] {
        let dir = library(&[]);
        let root = dir.path();
        let test = || {
            let params = TestRunParams {
                selection,
                filter: Some("npm:app".into()),
                max_bytes: None,
            };
            Driver::for_repo(root).test(&params).unwrap()
        };
        // Not built yet.
        assert_eq!(outcomes(&test()), [("app::the page", ItemOutcome::Pass)]);
        write(root, LIB, "wrong");
        assert_eq!(outcomes(&test()), [("app::the page", ItemOutcome::Fail)]);
        write(root, LIB, "ok");
        assert_eq!(outcomes(&test()), [("app::the page", ItemOutcome::Pass)]);
    }
}

/// They may read its sources, and then say something all the same. Their pass
/// may also be of its last build, so it is not one to remember.
#[test]
fn a_library_that_does_not_build_fails_beside_the_tests_that_use_it() {
    let dir = library(&[]);
    let root = dir.path();
    run(root, Some("npm:app"));
    write(root, LIB, "ok, no build");
    for _ in 0..2 {
        let report = run(root, Some("npm:app"));
        assert_eq!(report.outcome, Outcome::Fail);
        assert_eq!(
            outcomes(&report),
            [
                ("app::the page", ItemOutcome::Pass),
                ("npm:lib", ItemOutcome::Fail)
            ]
        );
        let why = report.items[1].reason.as_deref().unwrap();
        assert!(why.contains("exited with code 1"), "{why}");
    }
    write(root, LIB, "ok");
    let report = run(root, Some("npm:app"));
    assert_eq!(outcomes(&report), [("app::the page", ItemOutcome::Pass)]);
}

#[test]
fn a_library_that_does_not_build_is_said_once() {
    let tested = format!(
        r#"{{ "name": "lib", "scripts": {{ "build": "{BUILD}", "test": "node --test" }} }}"#
    );
    let dir = library(&[
        ("packages/lib/package.json", &tested),
        (LIB, "ok, no build"),
    ]);
    let report = run(dir.path(), None);
    let of_lib = outcomes(&report)
        .into_iter()
        .filter(|(name, _)| *name == "npm:lib");
    assert_eq!(of_lib.count(), 1, "{report:?}");
}

#[test]
fn a_library_is_not_built_for_a_package_without_tests() {
    let app = r#"{ "name": "app", "dependencies": { "lib": "*" } }"#;
    let dir = library(&[("packages/app/package.json", app), (LIB, "ok, no build")]);
    let report = run(dir.path(), None);
    assert_eq!(report.outcome, Outcome::Pass, "{report:?}");
    assert!(!dir.path().join("packages/lib/dist").exists());
}

/// One project that cannot be installed says nothing of the others.
#[test]
fn a_project_that_cannot_be_installed_leaves_the_others_to_build() {
    let web = manifest("apart", &format!("\"build\": \"{BUILD}\""));
    let dir = repo(&[
        (
            "apart/package.json",
            &web.replace(
                "\"scripts\"",
                "\"dependencies\": { \"x\": \"1\" }, \"scripts\"",
            ),
        ),
        ("apart/package-lock.json", "{broken"),
        ("apart/src/index.html", ""),
    ]);
    let report = Driver::for_repo(dir.path())
        .build(&Default::default())
        .unwrap();
    let of = |name: &str| report.items.iter().find(|i| i.name == name).unwrap();
    assert_eq!(
        of("npm:apart").outcome,
        ItemOutcome::ToolError,
        "{report:?}"
    );
    assert_eq!(of("npm:web").outcome, ItemOutcome::Pass, "{report:?}");
}

/// A library whose own tests use the package that depends on it.
#[test]
fn packages_that_need_each_other_are_built_before_their_tests() {
    for test in ["", r#", "test": "node --test""#] {
        let lib = format!(
            r#"{{ "name": "lib", "scripts": {{ "build": "{BUILD}"{test} }}, "devDependencies": {{ "app": "*" }} }}"#
        );
        let dir = library(&[("packages/lib/package.json", &lib)]);
        let root = dir.path();
        assert_eq!(run(root, None).outcome, Outcome::Pass);
        write(root, LIB, "wrong");
        let report = run(root, None);
        assert!(
            outcomes(&report).contains(&("app::the page", ItemOutcome::Fail)),
            "{report:?}"
        );
        write(root, LIB, "ok, no build");
        for _ in 0..2 {
            let report = run(root, None);
            assert!(
                outcomes(&report).contains(&("npm:lib", ItemOutcome::Fail)),
                "{report:?}"
            );
        }
    }
}

/// Its tests passed when it last built, and it is as it was then. What its
/// build needs is gone.
#[test]
fn a_library_that_builds_no_more_is_said_though_its_tests_passed() {
    let build = BUILD
        .replace("no build", "ok")
        .replace("if (", "if (!fs.existsSync('../../key') && ");
    let lib = manifest(
        "lib",
        &format!("\"build\": \"{build}\", \"test\": \"node -e 0\""),
    );
    let dir = library(&[("packages/lib/package.json", &lib), ("key", "")]);
    let root = dir.path();
    assert_eq!(run(root, None).outcome, Outcome::Pass);
    fs::remove_file(root.join("key")).unwrap();
    fs::remove_dir_all(root.join("packages/lib/dist")).unwrap();
    write(root, "packages/app/more.js", "");
    let report = run(root, None);
    assert!(
        outcomes(&report).contains(&("npm:lib", ItemOutcome::Fail)),
        "{report:?}"
    );
}

#[test]
fn a_mistake_in_the_world_does_not_stop_unit_tests() {
    let toml = "[world]\nslice = \"nope\"\n";
    let dir = library(&[("spul.toml", toml)]);
    assert_eq!(run(dir.path(), Some("npm:app")).outcome, Outcome::Pass);
}
