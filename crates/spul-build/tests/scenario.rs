//! The build driver's acceptance scenario on a generated repo with real
//! tools: a Cargo workspace (`app` depends on `core`) and an npm workspace
//! (`@x/web`).
//!
//! 1. The first `test affected` runs every test.
//! 2. A rerun with no changes skips 100% of tests, naming the hash.
//! 3. Editing `core` reruns `core` and its dependent `app` only.
//! 4. Editing `app` reruns `app` only.
//! 5. `ci` runs everything regardless, and every static check.

use std::fs;
use std::path::Path;

use spul_build::driver::Driver;
use spul_protocol::protocol::{
    BuildRunParams, ItemOutcome, Outcome, RunItem, Selection, TestRunParams,
};

fn write(root: &Path, p: &str, c: &str) {
    let p = root.join(p);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, c).unwrap();
}

fn repo() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    write(
        r,
        "Cargo.toml",
        "[workspace]\nresolver = \"2\"\nmembers = [\"core\", \"app\"]\n",
    );
    write(
        r,
        "core/Cargo.toml",
        "[package]\nname = \"core\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(
        r,
        "core/src/lib.rs",
        "pub fn two() -> u32 {\n    2\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn two() {\n        assert_eq!(super::two(), 2);\n    }\n}\n",
    );
    write(
        r,
        "app/Cargo.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\ncore = { path = \"../core\" }\n",
    );
    write(
        r,
        "app/src/main.rs",
        "fn main() {\n    println!(\"{}\", core::two());\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn uses_core() {\n        assert_eq!(core::two(), 2);\n    }\n}\n",
    );
    write(
        r,
        "package.json",
        r#"{"private":true,"workspaces":["web"]}"#,
    );
    write(
        r,
        "web/package.json",
        r#"{"name":"@x/web","type":"module","scripts":{"test":"node --test"}}"#,
    );
    write(
        r,
        "web/test/web.test.mjs",
        "import test from 'node:test';\ntest('renders', () => {});\n",
    );
    t
}

fn affected() -> TestRunParams {
    TestRunParams {
        selection: Selection::Affected,
        filter: None,
        ..Default::default()
    }
}

/// The packages whose tests ran (were not skipped).
fn ran(items: &[RunItem]) -> Vec<&str> {
    let mut v: Vec<&str> = items
        .iter()
        .filter(|i| i.outcome != ItemOutcome::Skipped)
        .map(|i| i.name.split("::").next().unwrap())
        .collect();
    v.dedup();
    v
}

#[test]
fn skips_unchanged_tests_and_reruns_dependents_of_an_edit() {
    let t = repo();
    let d = Driver::for_repo(t.path());
    assert_eq!(d.adapters(), ["cargo", "npm", "components"]);

    let build = d.build(&BuildRunParams::default()).unwrap();
    assert_eq!(build.outcome, Outcome::Pass, "{build:?}");

    let first = d.test(&affected()).unwrap();
    assert_eq!(first.outcome, Outcome::Pass, "{first:?}");
    assert_eq!(ran(&first.items), ["core", "app", "@x/web"]);

    let second = d.test(&affected()).unwrap();
    assert_eq!(second.outcome, Outcome::Pass);
    assert_eq!(second.items.len(), first.items.len());
    assert!(ran(&second.items).is_empty(), "{second:?}");
    assert!(second
        .items
        .iter()
        .all(|i| i.reason.as_deref().unwrap().contains("sha256:")));

    write(
        t.path(),
        "core/src/lib.rs",
        "pub fn two() -> u32 {\n    1 + 1\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn two() {\n        assert_eq!(super::two(), 2);\n    }\n}\n",
    );
    let third = d.test(&affected()).unwrap();
    assert_eq!(ran(&third.items), ["core", "app"]);

    write(
        t.path(),
        "app/src/main.rs",
        "fn main() {\n    println!(\"{}!\", core::two());\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn uses_core() {\n        assert_eq!(core::two(), 2);\n    }\n}\n",
    );
    let fourth = d.test(&affected()).unwrap();
    assert_eq!(ran(&fourth.items), ["app"]);

    let ci = d.ci().unwrap();
    assert_eq!(ci.outcome, Outcome::Pass);
    let tests: Vec<_> = ci.items.iter().filter(|i| i.name.contains("::")).collect();
    assert!(
        tests.iter().all(|i| i.outcome == ItemOutcome::Pass),
        "{ci:?}"
    );
    let checks: Vec<_> = ci
        .items
        .iter()
        .filter(|i| i.name.starts_with("check: "))
        .map(|i| (i.name.as_str(), i.outcome))
        .collect();
    assert_eq!(
        checks,
        [
            ("check: cargo fmt", ItemOutcome::Pass),
            ("check: cargo clippy", ItemOutcome::Pass),
            ("check: cargo doctest", ItemOutcome::Pass),
        ]
    );
}
