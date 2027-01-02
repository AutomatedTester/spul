//! How many of a package's test files run at once.

use std::fs;
use std::num::NonZeroU32;
use std::path::Path;

use spul_build::{driver::Driver, npm::Npm, workers};
use spul_protocol::protocol::{ItemOutcome, RunItem, Selection, TestRunParams};
use tempfile::TempDir;

/// Passes once as many test files run at the same time as `together` says,
/// and fails if they never do, or if more of them do.
const MEETS: &str = r#"
import test from "node:test";
import { setTimeout as later } from "node:timers/promises";
import { strictEqual } from "node:assert";
import { readdirSync, rmSync, writeFileSync } from "node:fs";
const here = new URL("node_modules/here/", import.meta.url);
const mine = new URL(String(process.pid), here);
test("meets the others", async () => {
  writeFileSync(mine, "");
  let most = 0;
  for (let i = 0; i < 400 && most < TOGETHER; i++) {
    most = Math.max(most, readdirSync(here).length);
    await later(25);
  }
  // Long enough for the others to see this one.
  await later(200);
  most = Math.max(most, readdirSync(here).length);
  rmSync(mine);
  strictEqual(most, TOGETHER);
});
"#;

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// A package with two test files for each of those that are to meet.
fn meeting(script: &str, together: usize) -> TempDir {
    let t = tempfile::tempdir().unwrap();
    let manifest =
        serde_json::json!({ "name": "app", "type": "module", "scripts": { "test": script } });
    write(t.path(), "package.json", &manifest.to_string());
    fs::create_dir_all(t.path().join("node_modules/here")).unwrap();
    for n in 0..together * 2 {
        let test = MEETS.replace("TOGETHER", &together.to_string());
        write(t.path(), &format!("{n}.test.mjs"), &test);
    }
    t
}

fn run(root: &Path, workers: Option<u32>) -> Vec<RunItem> {
    let params = TestRunParams {
        selection: Selection::Affected,
        workers: workers.and_then(NonZeroU32::new),
        ..Default::default()
    };
    let driver = Driver::new(root).with_adapter(Npm::new(root));
    driver.test(&params).unwrap().items
}

fn assert_met(script: &str, workers: Option<u32>, together: usize) {
    let t = meeting(script, together);
    let items = run(t.path(), workers);
    assert_eq!(
        items.len(),
        together * 2,
        "{script}, {workers:?}: {items:?}"
    );
    let passed = items.iter().all(|i| i.outcome == ItemOutcome::Pass);
    assert!(passed, "{script}, {workers:?}: {items:?}");
}

#[test]
fn as_many_files_run_at_once_as_the_run_says() {
    assert_met("node --test", Some(3), 3);
    assert_met("node --test", Some(1), 1);
}

#[test]
fn a_count_in_the_script_holds_until_the_run_says_another() {
    assert_met("node --test --test-concurrency=3", None, 3);
    assert_met("node --test --test-concurrency=1", Some(2), 2);
    assert_met("node --test-concurrency 1 --test", Some(2), 2);
}

#[test]
fn a_script_with_no_count_leaves_room_for_what_its_tests_start() {
    assert_met("node --test", None, workers::by_default());
}

/// The script's own exit status and what its tests say reach Spul as without
/// a count.
#[test]
fn a_test_that_fails_with_a_count_is_a_failure() {
    let t = meeting(
        "node --test && node -e \"fs.writeFileSync('after', '')\"",
        1,
    );
    let fails = "import test from \"node:test\";\ntest(\"breaks\", () => { throw new Error(\"broken\"); });\n";
    write(t.path(), "0.test.mjs", fails);
    let items = run(t.path(), Some(1));
    let failed: Vec<_> = items
        .iter()
        .filter(|i| i.outcome == ItemOutcome::Fail)
        .map(|i| (&*i.name, i.reason.as_deref().unwrap_or_default()))
        .collect();
    assert_eq!(failed.len(), 1, "{items:?}");
    assert_eq!(failed[0].0, "app::breaks");
    assert!(failed[0].1.contains("broken"), "{items:?}");
    assert!(!t.path().join("after").exists(), "the script went on");
}

/// What stops the runner by a signal, as a script of a project's own may, has
/// only the process it started to send it to.
#[test]
#[cfg(unix)]
fn the_runner_is_the_process_that_the_script_started() {
    let t = tempfile::tempdir().unwrap();
    write(
        t.path(),
        "package.json",
        r#"{"name":"app","type":"module","scripts":{"test":"node start.js"}}"#,
    );
    write(
        t.path(),
        "start.js",
        "import { spawn } from \"node:child_process\";\n\
         import { writeFileSync } from \"node:fs\";\n\
         const runner = spawn(\"node\", [\"--test\"], { stdio: \"inherit\" });\n\
         writeFileSync(\"started\", String(runner.pid));\n\
         runner.on(\"exit\", (code) => process.exit(code ?? 1));\n",
    );
    write(
        t.path(),
        "a.test.js",
        "import test from \"node:test\";\n\
         import { writeFileSync } from \"node:fs\";\n\
         test(\"runs\", () => writeFileSync(\"runner\", String(process.ppid)));\n",
    );
    run(t.path(), Some(2));
    let read = |name| fs::read_to_string(t.path().join(name)).unwrap();
    assert_eq!(read("runner"), read("started"));
}
