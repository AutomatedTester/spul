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
        ("e2e/spul.mjs", "export { expect } from '@spul/test';"),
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
