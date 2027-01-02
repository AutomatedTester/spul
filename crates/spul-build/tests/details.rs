//! What a failed test's item says beside its reason: the line that failed,
//! all that its error said, and what it printed.

use std::fs;
use std::path::Path;

use spul_build::{junit, npm::Npm, BuildAdapter};
use spul_protocol::protocol::{ItemDetails, ItemOutcome, Place, RunItem};
use tempfile::TempDir;

/// A repository with a package in `web`, whose `test` script is `script`.
fn repo(script: &str, files: &[(&str, &str)]) -> TempDir {
    let t = tempfile::tempdir().unwrap();
    let manifest =
        serde_json::json!({ "name": "app", "type": "module", "scripts": { "test": script } });
    let manifest = manifest.to_string();
    for (path, text) in files.iter().chain(&[
        ("package.json", r#"{"private":true,"workspaces":["web"]}"#),
        ("web/package.json", manifest.as_str()),
    ]) {
        let path = t.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    t
}

fn failed(root: &Path) -> Vec<RunItem> {
    let items = Npm::new(root).test(&["npm:app".into()]).unwrap();
    for item in &items {
        let passed = item.outcome != ItemOutcome::Fail;
        assert!(!passed || item.details.is_none(), "{item:?}");
    }
    let fail = |i: &RunItem| i.outcome == ItemOutcome::Fail;
    items.into_iter().filter(fail).collect()
}

fn details(item: &RunItem) -> ItemDetails {
    *item.details.clone().unwrap_or_else(|| panic!("{item:?}"))
}

fn at(file: &str, line: u64, source: &str) -> Option<Place> {
    Some(Place {
        file: file.into(),
        line,
        source: Some(source.into()),
    })
}

#[test]
fn a_failed_node_test_says_its_line_and_all_of_its_message() {
    let t = repo(
        "node --test",
        &[
            (
                "web/a.test.js",
                "import { test } from 'node:test';\n\
                 import assert from 'node:assert/strict';\n\
                 import { pay } from './help.js';\n\
                 import { lib } from 'lib';\n\
                 test('adds', () => {});\n\
                 test('equals', () => {\n\
                 \x20 assert.equal(1, 2);\n\
                 });\n\
                 test('pays', async () => { await pay(); });\n\
                 test('uses a library', () => { lib(); });\n\
                 test('throws a word', () => { throw 'no'; });\n",
            ),
            (
                "web/help.js",
                "export const pay = async () => {\n  throw new Error('no money\\nat all');\n};\n",
            ),
            (
                "web/node_modules/lib/package.json",
                r#"{"name":"lib","type":"module","exports":"./i.js"}"#,
            ),
            (
                "web/node_modules/lib/i.js",
                "export const lib = () => { throw new Error('deep'); };\n",
            ),
        ],
    );
    let items = failed(t.path());
    let names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "app::equals",
            "app::pays",
            "app::throws a word",
            "app::uses a library"
        ]
    );
    let equals = details(&items[0]);
    assert_eq!(equals.at, at("web/a.test.js", 7, "assert.equal(1, 2);"));
    let said = equals.message.unwrap();
    assert!(said.contains("\n\n1 !== 2"), "{said:?}");
    // The innermost line of the project's own, as a helper knows what broke.
    let pays = details(&items[1]);
    assert_eq!(
        pays.at,
        at("web/help.js", 2, "throw new Error('no money\\nat all');")
    );
    assert_eq!(pays.message.as_deref(), Some("no money\nat all"));
    let word = details(&items[2]);
    assert_eq!((word.at, word.message.as_deref()), (None, Some("no")));
    // Not a line of the library.
    assert_eq!(
        details(&items[3]).at,
        at(
            "web/a.test.js",
            10,
            "test('uses a library', () => { lib(); });"
        )
    );
}

#[test]
fn what_a_client_knows_a_test_printed_is_the_test_s_alone() {
    let t = repo(
        "node --test",
        &[(
            "web/a.test.js",
            "import { test } from 'node:test';\n\
             const fails = (said) => {\n\
             \x20 const error = new Error('no');\n\
             \x20 Object.defineProperty(error, 'spulOutput', { value: said });\n\
             \x20 throw error;\n\
             };\n\
             test('one', () => { console.log('from one'); fails('from one\\n\\u001b[31mred\\u001b[39m\\n'); });\n\
             test('two', () => { console.log('from two'); fails(''); });\n",
        )],
    );
    let items = failed(t.path());
    assert_eq!(
        details(&items[0]).output.as_deref(),
        Some("from one\nred\n")
    );
    assert_eq!(details(&items[1]).output, None);
}

/// What a test of the app looks for says nothing of the helper it asked with.
#[test]
fn a_test_with_spul_s_client_says_its_own_line_and_not_a_helper_s() {
    let t = repo(
        "node --test",
        &[
            (
                "web/help.js",
                "export const tap = async (spul) => {\n  const e = new Error('no button');\n  if (spul) Object.defineProperty(e, 'spulOutput', { value: '' });\n  throw e;\n};\n",
            ),
            (
                "web/shop.e2e.test.js",
                "import { test } from 'node:test';\n\
                 import { tap } from './help.js';\n\
                 test('a', async () => {\n\
                 \x20 await tap(true);\n\
                 });\n\
                 test('b', async () => { await tap(false); });\n",
            ),
        ],
    );
    let items = failed(t.path());
    assert_eq!(
        details(&items[0]).at,
        at("web/shop.e2e.test.js", 4, "await tap(true);")
    );
    assert_eq!(details(&items[1]).at.unwrap().file, "web/help.js");
}

#[test]
fn what_a_file_printed_is_with_the_first_of_its_tests_that_failed() {
    let print = "console.log('the cart', { things: 2 }); console.error('careful');";
    let t = repo(
        "node --test",
        &[
            (
                "web/many.test.js",
                &format!(
                    "import {{ test }} from 'node:test';\n{print}\n\
                     test('fine', () => {{}});\n\
                     test('m1', () => {{ throw new Error('a'); }});\n\
                     test('m2', () => {{ throw new Error('b'); }});\n"
                ),
            ),
            (
                "web/one.test.js",
                &format!(
                    "import {{ test }} from 'node:test';\n\
                     test('o', () => {{ {print} throw new Error('a'); }});\n"
                ),
            ),
        ],
    );
    let items = failed(t.path());
    let output = |n: usize| details(&items[n]).output;
    let many = output(0).unwrap();
    assert!(
        many.starts_with("(all that many.test.js printed)\n"),
        "{many:?}"
    );
    assert!(many.contains("the cart { things: 2 }\n"), "{many:?}");
    assert!(many.contains("careful\n"), "{many:?}");
    assert_eq!(output(1), None);
    let one = output(2).unwrap();
    assert!(
        one.starts_with("(all that one.test.js printed)\n"),
        "{one:?}"
    );
    assert!(one.contains("the cart"), "{one:?}");
}

#[test]
fn a_long_output_keeps_its_end() {
    let t = repo(
        "node --test",
        &[(
            "web/a.test.js",
            "import { test } from 'node:test';\n\
             test('a', () => { for (let i = 0; i < 9000; i++) console.log(`line ${i}`); throw new Error('a'); });\n",
        )],
    );
    let said = details(&failed(t.path())[0]).output.unwrap();
    assert!(said.len() < 20_000, "{}", said.len());
    let (head, said) = said.split_once('\n').unwrap();
    assert_eq!(head, "(all that a.test.js printed)");
    assert!(said.starts_with("…\nline "), "{:?}", &said[..40]);
    assert!(said.ends_with("line 8999\n"));
}

#[test]
fn a_file_that_does_not_load_says_what_it_wrote_and_where() {
    let t = repo(
        "node --test",
        &[(
            "web/a.test.js",
            "import { test } from 'node:test';\n\
             throw new Error('no cart');\n",
        )],
    );
    let item = &failed(t.path())[0];
    assert_eq!(item.reason.as_deref(), Some("Error: no cart (a.test.js:2)"));
    assert_eq!(
        details(item).at,
        at("web/a.test.js", 2, "throw new Error('no cart');")
    );
}

#[test]
fn a_failed_vitest_test_says_its_line_and_all_of_its_message() {
    let report = r#"{"testResults":[{"name":"{dir}/src/cart.test.ts","status":"failed","message":"",
      "assertionResults":[{"ancestorTitles":[],"title":"adds","status":"failed","failureMessages":[
      "AssertionError: expected 1 to be 2\n\n- 2\n+ 1\n    at {dir}/node_modules/chai/i.js:1:1\n    at {dir}/src/cart.test.ts:2:9"]}]}]}"#;
    let runner = format!(
        "import {{ writeFileSync }} from 'node:fs';\n\
         const to = process.argv.find((a) => a.startsWith('--outputFile.json='))?.slice(18);\n\
         writeFileSync(to, {report:?}.replaceAll('{{dir}}', JSON.stringify(process.cwd()).slice(1, -1)));\n\
         process.exit(1);\n"
    );
    let t = repo(
        "node node_modules/vitest/vitest.mjs",
        &[
            ("web/node_modules/vitest/vitest.mjs", &runner),
            (
                "web/src/cart.test.ts",
                "test('adds', () => {\n  expect(1).toBe(2);\n});\n",
            ),
        ],
    );
    let adds = details(&failed(t.path())[0]);
    assert_eq!(adds.at, at("web/src/cart.test.ts", 2, "expect(1).toBe(2);"));
    assert_eq!(
        adds.message.as_deref(),
        Some("AssertionError: expected 1 to be 2\n\n- 2\n+ 1")
    );
}

/// The details of the one test in `xml`, a report of the project in `app`.
fn reported(xml: &str, innermost: junit::Innermost) -> ItemDetails {
    let t = tempfile::tempdir().unwrap();
    for (path, text) in [
        (
            "app/tests/test_cart.py",
            "def test_a():\n    assert cart() == 2\n",
        ),
        (
            "app/src/cart.py",
            "def cart():\n\n    raise ValueError('x')\n",
        ),
        ("app/.venv/lib/x.py", "raise\n"),
        ("crates/a/src/lib.rs", "fn a() {\n    panic!();\n}\n"),
    ] {
        let path = t.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let xml = xml.replace("{root}", &t.path().to_string_lossy());
    let code = junit::Code {
        root: t.path(),
        dir: &t.path().join("app"),
        innermost,
    };
    let items = junit::parse_named(&xml, Some(&code), |case| case.name.to_string()).unwrap();
    details(&items[0])
}

#[test]
fn a_failed_pytest_test_says_its_line_its_message_and_what_it_printed() {
    let found = reported(
        r#"<testsuite><testcase name="test_a"><failure message="AssertionError: assert 1 == 2&#10;  where 1 = cart()">def test_a():
&gt;       assert cart() == 2

tests/test_cart.py:2:
_ _ _ _

src/cart.py:3: ValueError
.venv/lib/x.py:1: ValueError</failure><system-out>--------------------------------- Captured Out ---------------------------------
the cart
</system-out><system-err></system-err></testcase></testsuite>"#,
        junit::Innermost::Last,
    );
    assert_eq!(found.at, at("app/src/cart.py", 3, "raise ValueError('x')"));
    assert_eq!(
        found.message.as_deref(),
        Some("AssertionError: assert 1 == 2\n  where 1 = cart()")
    );
    assert_eq!(found.output.as_deref(), Some("the cart\n"));
}

#[test]
fn a_python_traceback_and_a_rust_panic_say_their_line() {
    let django = reported(
        r#"<testsuite><testcase name="a"><error message="ValueError: x">Traceback (most recent call last):
  File "{root}/app/tests/test_cart.py", line 2, in test_a
    assert cart() == 2
  File "{root}/app/.venv/lib/x.py", line 1, in x
ValueError: x</error></testcase></testsuite>"#,
        junit::Innermost::Last,
    );
    assert_eq!(
        django.at,
        at("app/tests/test_cart.py", 2, "assert cart() == 2")
    );
    let rust = reported(
        r#"<testsuite><testcase name="a"><failure message="thread 'a' (12) panicked at crates/a/src/lib.rs:2:5">thread 'a' (12) panicked at crates/a/src/lib.rs:2:5:
explicit
panic
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace</failure></testcase></testsuite>"#,
        junit::Innermost::First,
    );
    assert_eq!(rust.at, at("crates/a/src/lib.rs", 2, "panic!();"));
    assert_eq!(rust.message.as_deref(), Some("explicit\npanic"));
}

/// Pytest puts each part under a heading of its own in one element, and
/// writes what XML cannot hold as `#x1B`.
#[test]
fn pytest_s_headings_and_colours_are_not_what_a_test_printed() {
    let report = |out: &str| {
        reported(
            &format!(
                r#"<testsuite><testcase name="test_a"><failure message="no">tests/test_cart.py:2: no</failure><system-out>--------------------------------- Captured Log ---------------------------------

--------------------------------- Captured Out ---------------------------------
{out}</system-out></testcase></testsuite>"#
            ),
            junit::Innermost::Last,
        )
        .output
    };
    assert_eq!(report("\n"), None);
    let said = report("#x1B[31mthe cart#x1B[0m\n").unwrap();
    assert_eq!(said.trim(), "the cart");
}

#[test]
fn a_pytest_file_that_does_not_load_has_the_reason_as_its_message() {
    let found = reported(
        r#"<testsuite><testcase name="test_a"><error message="collection failure">tests/test_cart.py:1: in &lt;module&gt;
    import nope
E   ModuleNotFoundError: No module named 'nope'</error></testcase></testsuite>"#,
        junit::Innermost::Last,
    );
    let said = "ModuleNotFoundError: No module named 'nope' (tests/test_cart.py:1)";
    assert_eq!(found.message.as_deref(), Some(said));
}

#[test]
fn a_long_message_and_a_long_output_are_cut() {
    let found = reported(
        &format!(
            "<testsuite><testcase name=\"a\"><failure message=\"start {m}\">x</failure>\
             <system-out>--- Captured Out ---\n{m} end\n</system-out></testcase></testsuite>",
            m = "é ".repeat(100_000)
        ),
        junit::Innermost::Last,
    );
    let (message, output) = (found.message.unwrap(), found.output.unwrap());
    assert!(message.starts_with("start é") && message.ends_with('…'));
    assert!(output.starts_with('…') && output.ends_with(" end\n"));
    assert!(message.len() + output.len() < 40_000);
}

#[test]
fn what_xml_cannot_hold_is_no_reason_to_lose_the_report() {
    let t = repo(
        "node --test",
        &[(
            "web/a.test.js",
            "import { test } from 'node:test';\n\
             test('a', () => { console.log('odd \\uffff \\ud800 é'); throw new Error('\\u001b[31mred\\u001b[0m \\uffff\\u0001!'); });\n",
        )],
    );
    let item = &failed(t.path())[0];
    assert_eq!(item.name, "app::a");
    let found = details(item);
    assert_eq!(found.at.unwrap().line, 2);
    assert!(found.message.unwrap().starts_with("red "));
    assert!(found.output.unwrap().contains("odd "));
}

/// An error's message can name a file too, and that is not where it is from.
#[test]
fn a_file_that_the_message_names_is_not_the_place() {
    let t = repo(
        "node --test",
        &[(
            "web/a.test.js",
            "import { test } from 'node:test';\n\
             test('a', () => { throw new Error('bad at package.json:1:1\\npackage.json:1: no'); });\n",
        )],
    );
    assert_eq!(
        details(&failed(t.path())[0]).at.unwrap().file,
        "web/a.test.js"
    );
}
