//! JUnit XML, the machine format both `cargo nextest` and `node --test`
//! report in, read into run items.

use std::time::Duration;

use serde::Deserialize;
use spul_protocol::{
    protocol::{ItemDetails, ItemOutcome, RunItem},
    tool::{ToolError, ToolResult},
};

pub use crate::place::{Code, Innermost};

/// Reads every `<testcase>` in the document, however deeply its suites
/// nest. Items are named `classname::name`, or just `name` when the case
/// has no class name.
pub fn parse(xml: &str) -> ToolResult<Vec<RunItem>> {
    parse_of(xml, None)
}

/// Like [`parse`], of a report of the tests of `code`.
pub(crate) fn parse_of(xml: &str, code: Option<&Code>) -> ToolResult<Vec<RunItem>> {
    parse_named(xml, code, |case| match case.class {
        Some(class) if !class.is_empty() => format!("{class}::{}", case.name),
        _ => case.name.to_string(),
    })
}

/// How long each `<testcase>` took, by the name [`parse`] gives it. A case
/// that does not say is left out.
pub fn times(xml: &str) -> ToolResult<Vec<(String, Duration)>> {
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| ToolError::Internal(format!("unreadable JUnit report: {e}")))?;
    let cases = doc.descendants().filter(|n| n.has_tag_name("testcase"));
    Ok(cases
        .filter_map(|case| {
            let secs: f64 = case.attribute("time")?.parse().ok()?;
            let took = Duration::try_from_secs_f64(secs).ok()?;
            let name = case.attribute("name").unwrap_or_default();
            Some(match case.attribute("classname") {
                Some(class) if !class.is_empty() => (format!("{class}::{name}"), took),
                _ => (name.to_string(), took),
            })
        })
        .collect())
}

/// What a test case is called in the report.
#[derive(Debug, Clone, Copy)]
pub struct Case<'a> {
    pub class: Option<&'a str>,
    /// Names of the `<testsuite>`s nested below the root `<testsuites>`,
    /// outermost first.
    pub suites: &'a [&'a str],
    pub name: &'a str,
}

/// Like [`parse`], naming each item with `item_name`. Given whose tests they
/// are, one that failed has details too.
pub fn parse_named(
    xml: &str,
    code: Option<&Code>,
    item_name: impl Fn(Case) -> String,
) -> ToolResult<Vec<RunItem>> {
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| ToolError::Internal(format!("unreadable JUnit report: {e}")))?;
    let items = doc
        .descendants()
        .filter(|n| n.has_tag_name("testcase"))
        .map(|case| {
            let mut suites: Vec<&str> = case
                .ancestors()
                .filter(|a| a.has_tag_name("testsuite"))
                .filter_map(|a| a.attribute("name"))
                .collect();
            suites.reverse();
            let name = item_name(Case {
                class: case.attribute("classname"),
                suites: &suites,
                name: case.attribute("name").unwrap_or_default(),
            });
            let child = |tag: &str| case.children().find(|c| c.has_tag_name(tag));
            let mut details = None;
            let (outcome, reason) = if let Some(f) = child("failure").or_else(|| child("error")) {
                details = code.and_then(|code| self::details(f, case, code));
                let output = [Some(f), child("system-err"), child("system-out")];
                (
                    ItemOutcome::Fail,
                    Some(reason(f, output.into_iter().flatten())),
                )
            } else if let Some(s) = child("skipped") {
                // Node writes `true` for a test skipped without a reason.
                let why = s.attribute("message").map(str::trim);
                let why = why.filter(|m| !m.is_empty() && *m != "true");
                match why.and_then(could_not_run) {
                    Some(why) => (
                        ItemOutcome::ToolError,
                        (!why.is_empty()).then(|| why.to_owned()),
                    ),
                    None => (ItemOutcome::Skipped, why.map(str::to_owned)),
                }
            } else {
                (ItemOutcome::Pass, None)
            };
            RunItem {
                name,
                outcome,
                reason,
                error_code: None,
                details,
            }
        })
        .collect();
    Ok(items)
}

/// What the text of a failure starts with when it is not for people: the
/// reporter that `npm.rs` gives Node.js writes what it knows in JSON there,
/// as an attribute of the report would lose the line breaks.
pub(crate) const KNOWN: &str = "spul-knows:";

/// What the reporter writes after [`KNOWN`].
#[derive(Deserialize)]
struct Known {
    message: Option<String>,
    stack: Option<String>,
    output: Option<String>,
    /// Whether the test is one of Spul's client.
    #[serde(default)]
    spul: bool,
}

/// What the report says of a failure, `f` of `case`, beside its reason.
fn details(
    f: roxmltree::Node<'_, '_>,
    case: roxmltree::Node<'_, '_>,
    code: &Code,
) -> Option<Box<ItemDetails>> {
    let text = f.text().unwrap_or_default();
    let known = text.trim_start().strip_prefix(KNOWN);
    let known = known.and_then(|json| serde_json::from_str(json).ok());
    let known = known.unwrap_or_else(|| Known {
        message: f.attribute("message").map(|m| message(m.trim(), f, case)),
        stack: Some(text.to_owned()),
        output: printed(case),
        spul: false,
    });
    some(ItemDetails {
        message: known.message.filter(|m| !m.trim().is_empty()),
        at: known.stack.and_then(|stack| {
            let in_test = known.spul.then(|| code.place_in_test(&stack)).flatten();
            in_test.or_else(|| code.place(&stack))
        }),
        output: known.output.filter(|o| !o.trim().is_empty()),
        ..ItemDetails::default()
    })
}

/// All that a failure says, where its message `m` is not that.
fn message<'a, 'i: 'a>(
    m: &str,
    f: roxmltree::Node<'a, 'i>,
    case: roxmltree::Node<'a, 'i>,
) -> String {
    if m == "collection failure" {
        return not_collected(m, f.text().unwrap_or_default());
    }
    let others = ["system-err", "system-out"]
        .into_iter()
        .filter_map(|tag| case.children().find(|c| c.has_tag_name(tag)));
    match panicked(m, std::iter::once(f).chain(others)) {
        Some(why) => why.join("\n"),
        None => m.to_owned(),
    }
}

/// The most that is kept of a message, from its start, and of what a test
/// printed, from its end. Runners have no limit of their own.
const MOST: usize = 16 * 1024;

/// `details`, unless there are none.
pub(crate) fn some(mut details: ItemDetails) -> Option<Box<ItemDetails>> {
    details.message = details.message.map(|m| clip_at(&m, MOST));
    details.output = details.output.map(|o| {
        if o.len() <= MOST + 8 {
            return o;
        }
        let mut start = o.len() - MOST;
        while !o.is_char_boundary(start) {
            start += 1;
        }
        let kept = &o[start..];
        let line = kept.find('\n').filter(|at| at + 1 < kept.len());
        format!("…\n{}", &kept[line.map_or(0, |at| at + 1)..])
    });
    (details != ItemDetails::default()).then(|| Box::new(details))
}

/// What pytest kept of what a test wrote, without the line above each part.
/// Of other reports nothing is taken: nextest's has the whole of a run.
fn printed(case: roxmltree::Node<'_, '_>) -> Option<String> {
    let outputs = case
        .children()
        .filter(|c| c.has_tag_name("system-out") || c.has_tag_name("system-err"));
    let heading = |line: &str| {
        line.starts_with("---")
            && line.ends_with("---")
            && line
                .trim_matches(['-', ' '])
                .strip_prefix("Captured ")
                .is_some_and(|of| matches!(of, "Out" | "Err" | "Log"))
    };
    let mut said = String::new();
    for text in outputs.filter_map(|c| c.text()) {
        if !text.trim_start().lines().next().is_some_and(heading) {
            continue;
        }
        for line in text.lines().filter(|l| !heading(l)) {
            said += line;
            said.push('\n');
        }
    }
    // pytest writes what XML cannot hold in this form.
    let said = crate::runners::uncoloured(&said.replace("#x1B[", "\u{1b}["));
    Some(said).filter(|s| !s.trim().is_empty())
}

/// Why Spul could not run a test, when that is why it was skipped. A test
/// runner has no such outcome, so a harness reports it as a TODO that starts
/// with `tool_error: ` (`promoted` in `client/ts`), once more when the
/// daemon's own message does too. Empty when nothing says why.
pub(crate) fn could_not_run(why: &str) -> Option<&str> {
    let mut rest = why.strip_prefix("tool_error:")?.trim_start();
    while let Some(inner) = rest.strip_prefix("tool_error:") {
        rest = inner.trim_start();
    }
    Some(rest)
}

/// The failure's message, or the first non-blank line of its text. A
/// message that only says where a test panicked (nextest's) gets the
/// panic's message from `output`, the failure's text and the test's
/// captured output (up to its backtrace or backtrace note, on one line), so a reason
/// says why as well as where.
fn reason<'a, 'i: 'a>(
    n: roxmltree::Node<'a, 'i>,
    output: impl Iterator<Item = roxmltree::Node<'a, 'i>>,
) -> String {
    let Some(m) = n
        .attribute("message")
        .map(str::trim)
        .filter(|m| !m.is_empty())
    else {
        return n
            .text()
            .unwrap_or_default()
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("failed")
            .to_string();
    };
    if m == "collection failure" {
        return not_collected(m, n.text().unwrap_or_default());
    }
    match panicked(m, output) {
        Some(why) => clip(&format!("{m}: {}", why.join(" "))),
        None => m.to_string(),
    }
}

/// The lines of the panic that `m` says the place of, from `output`.
fn panicked<'a, 'i: 'a>(
    m: &str,
    output: impl Iterator<Item = roxmltree::Node<'a, 'i>>,
) -> Option<Vec<&'a str>> {
    if !m.contains(" panicked at ") {
        return None;
    }
    let header = format!("{m}:");
    for node in output {
        let text = node.text().unwrap_or_default();
        let mut lines = text.lines().map(str::trim);
        if lines.any(|l| l == header) {
            let why: Vec<&str> = lines
                .take_while(|l| {
                    *l != "stack backtrace:"
                        && !(l.starts_with("note: ") && l.contains("RUST_BACKTRACE"))
                })
                .filter(|l| !l.is_empty())
                .collect();
            if !why.is_empty() {
                return Some(why);
            }
        }
    }
    None
}

/// Why pytest could not collect the tests of a file, and where. Its message,
/// `m`, says only that it could not. The lines of `text` that start with `E`
/// say what was raised, below the place that raised it.
fn not_collected(m: &str, text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let raised = |l: &str| l == "E" || l.starts_with("E  ");
    let Some(end) = lines.iter().rposition(|l| raised(l)) else {
        let said: Vec<&str> = lines.iter().map(|l| l.trim()).collect();
        let said = said.join(" ");
        return match said.trim() {
            "" => m.to_string(),
            said => clip(&format!("{m}: {said}")),
        };
    };
    let start = lines[..end].iter().rposition(|l| !raised(l));
    let start = start.map_or(0, |i| i + 1);
    let said: Vec<&str> = lines[start..=end]
        .iter()
        .map(|l| l.get(4..).unwrap_or_default())
        .collect();
    // Of a syntax error, the place and the code come first, indented.
    let message = said
        .iter()
        .position(|l| !l.starts_with(' ') && !l.is_empty());
    let (code, message) = said.split_at(message.unwrap_or(0));
    let in_code = code.iter().find_map(|l| {
        let (file, line) = l.trim().strip_prefix("File \"")?.split_once("\", line ")?;
        Some(format!("{file}:{}", line.split(',').next()?))
    });
    let place = in_code.or_else(|| {
        lines[..start].iter().rev().find_map(|l| {
            let (place, _) = l.split_once(": ")?;
            let (file, line) = place.rsplit_once(':')?;
            // pytest names the project's own files from its directory.
            let own = !file.starts_with([' ', '<', '/'])
                && !std::path::Path::new(file).is_absolute()
                && !file.contains("site-packages");
            let is_place = own && line.parse::<u32>().is_ok();
            is_place.then(|| place.to_string())
        })
    });
    let message: Vec<&str> = message.iter().map(|l| l.trim()).collect();
    let message = message.join(" ");
    clip(&match place {
        Some(place) => format!("{} ({place})", message.trim()),
        None => message.trim().to_string(),
    })
}

/// The most of a panic message a reason keeps.
const MAX_REASON: usize = 2000;

/// `reason`, cut at [`MAX_REASON`] bytes on a character boundary.
fn clip(reason: &str) -> String {
    clip_at(reason, MAX_REASON)
}

fn clip_at(text: &str, most: usize) -> String {
    if text.len() <= most {
        return text.to_string();
    }
    let mut end = most;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, outcome: ItemOutcome, reason: Option<&str>) -> RunItem {
        RunItem {
            name: name.into(),
            outcome,
            reason: reason.map(Into::into),
            error_code: None,
            details: None,
        }
    }

    #[test]
    fn a_tool_error_that_says_nothing_more_is_still_one() {
        let xml = r#"<testsuite><testcase name="a"><skipped message="tool_error: "/></testcase></testsuite>"#;
        let items = parse(xml).unwrap();
        assert_eq!(items[0].outcome, ItemOutcome::ToolError);
        assert_eq!(items[0].reason, None);
    }

    #[test]
    fn reads_a_nextest_report() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<testsuites name="nextest-run" tests="3" failures="1" errors="0">
  <testsuite name="spul-build" tests="3" disabled="0" errors="0" failures="1">
    <testcase name="graph::tests::ok" classname="spul-build" timestamp="x" time="0.001"/>
    <testcase name="graph::tests::bad" classname="spul-build" time="0.002">
      <failure message="thread panicked at src/graph.rs:1:1" type="test failure">long output</failure>
      <system-out>out</system-out>
    </testcase>
    <testcase name="graph::tests::later" classname="spul-build" time="0">
      <skipped/>
    </testcase>
  </testsuite>
</testsuites>"#;
        assert_eq!(
            parse(xml).unwrap(),
            vec![
                item("spul-build::graph::tests::ok", ItemOutcome::Pass, None),
                item(
                    "spul-build::graph::tests::bad",
                    ItemOutcome::Fail,
                    Some("thread panicked at src/graph.rs:1:1")
                ),
                item(
                    "spul-build::graph::tests::later",
                    ItemOutcome::Skipped,
                    None
                ),
            ]
        );
    }

    /// What pytest 9 writes of a test file that it could not import.
    #[test]
    fn a_pytest_file_that_does_not_load_says_why_and_where() {
        let why = |text: &str| {
            let xml = format!(
                r#"<testsuite><testcase classname="" name="test_a"><error message="collection failure">{text}</error></testcase></testsuite>"#
            );
            parse(&xml).unwrap().remove(0).reason.unwrap()
        };
        assert_eq!(
            why("ImportError while importing test module '/w/test_a.py'.\n\
                 Hint: make sure your test modules/packages have valid Python names.\n\
                 Traceback:\n\
                 /usr/lib/python3.13/importlib/__init__.py:88: in import_module\n\
                 \x20   return _bootstrap._gcd_import(name[level:], package, level)\n\
                 test_a.py:1: in &lt;module&gt;\n\
                 \x20   import nope\n\
                 E   ModuleNotFoundError: No module named 'nope'"),
            "ModuleNotFoundError: No module named 'nope' (test_a.py:1)"
        );
        assert_eq!(
            why("/usr/lib/python3.13/ast.py:50: in parse\n\
                 \x20   return compile(source, filename, mode, flags,\n\
                 E     File \"/w/test_a.py\", line 3\n\
                 E       def test_b(:\n\
                 E                  ^\n\
                 E   SyntaxError: invalid syntax"),
            "SyntaxError: invalid syntax (/w/test_a.py:3)"
        );
        // An error raised from another: the last is the one that stopped it.
        assert_eq!(
            why("test_a.py:3: in &lt;module&gt;\n\
                 \x20   int('x')\n\
                 E   ValueError: invalid literal\n\n\
                 The above exception was the direct cause of the following exception:\n\
                 test_a.py:5: in &lt;module&gt;\n\
                 \x20   raise RuntimeError('no\\nshop')\n\
                 E   RuntimeError: no\n\
                 E   shop"),
            "RuntimeError: no shop (test_a.py:5)"
        );
        // Raised by a library, for what the project gave it.
        assert_eq!(
            why("test_a.py:4: in &lt;module&gt;\n\
                 \x20   json.loads('{')\n\
                 /usr/lib/python3.13/json/decoder.py:361: in raw_decode\n\
                 \x20   obj, end = self.scan_once(s, idx)\n\
                 E   json.decoder.JSONDecodeError: Expecting property name"),
            "json.decoder.JSONDecodeError: Expecting property name (test_a.py:4)"
        );
        assert_eq!(
            why("in \"parametrize\" the number of names (2):\n  ['a', 'b']"),
            "collection failure: in \"parametrize\" the number of names (2): ['a', 'b']"
        );
        assert_eq!(why("something else"), "collection failure: something else");
        assert_eq!(why(""), "collection failure");
    }

    #[test]
    fn reads_how_long_each_case_took() {
        let xml = r#"<testsuites><testsuite name="a">
    <testcase name="x::ok" classname="a" time="1.5"/>
    <testcase name="bare" time="0.002"/>
    <testcase name="silent" classname="a"/>
    <testcase name="odd" classname="a" time="-1"/>
</testsuite></testsuites>"#;
        assert_eq!(
            times(xml).unwrap(),
            [
                ("a::x::ok".to_string(), Duration::from_millis(1500)),
                ("bare".to_string(), Duration::from_millis(2)),
            ]
        );
    }

    #[test]
    fn a_panic_names_its_message_not_only_where_it_happened() {
        // nextest's message is only the panic's location; the panic's own
        // message follows it in the captured output, up to the note.
        let xml = r#"<testsuites><testsuite name="spul-browser">
    <testcase name="browser::profile_goes" classname="spul-browser">
      <failure message="thread 'profile_goes' (12) panicked at tests/browser.rs:394:5" type="test failure">
running 1 test
thread 'profile_goes' (12) panicked at tests/browser.rs:394:5:
the profile is still there after 30s: /tmp/x
left: []
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
</failure>
    </testcase>
    <testcase name="browser::silent" classname="spul-browser">
      <failure message="thread 'silent' (13) panicked at tests/browser.rs:9:1" type="test failure">no panic text here</failure>
    </testcase>
  </testsuite></testsuites>"#;
        assert_eq!(
            parse(xml).unwrap(),
            vec![
                item(
                    "spul-browser::browser::profile_goes",
                    ItemOutcome::Fail,
                    Some(
                        "thread 'profile_goes' (12) panicked at tests/browser.rs:394:5: \
                         the profile is still there after 30s: /tmp/x left: []"
                    )
                ),
                item(
                    "spul-browser::browser::silent",
                    ItemOutcome::Fail,
                    Some("thread 'silent' (13) panicked at tests/browser.rs:9:1")
                ),
            ]
        );
    }

    #[test]
    fn a_panic_message_stops_before_its_backtrace() {
        let xml = r#"<testsuites><testsuite name="x">
    <testcase name="t" classname="x">
      <failure message="thread 't' (1) panicked at src/lib.rs:2:13">thread 't' (1) panicked at src/lib.rs:2:13:
boom
stack backtrace:
   0: __rustc::rust_begin_unwind
note: Some details are omitted, run with `RUST_BACKTRACE=full` for a verbose backtrace.</failure>
    </testcase>
  </testsuite></testsuites>"#;
        assert_eq!(
            parse(xml).unwrap(),
            vec![item(
                "x::t",
                ItemOutcome::Fail,
                Some("thread 't' (1) panicked at src/lib.rs:2:13: boom")
            )]
        );
    }

    #[test]
    fn reads_a_node_test_report_with_nested_suites() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<testsuites>
  <testsuite name="client" time="0.1" tests="2" failures="1" skipped="0" hostname="h">
    <testcase name="sends a request" time="0.01" classname="test"/>
    <testsuite name="errors" tests="1">
      <testcase name="rejects junk" time="0.01" classname="test">
        <failure type="testCodeFailure" message="Expected values to be equal">
[Error [ERR_TEST_FAILURE]: Expected values to be equal]
        </failure>
      </testcase>
    </testsuite>
  </testsuite>
  <testcase name="top level" time="0.01" classname="test"/>
</testsuites>"#;
        let items = parse(xml).unwrap();
        assert_eq!(
            items,
            vec![
                item("test::sends a request", ItemOutcome::Pass, None),
                item(
                    "test::rejects junk",
                    ItemOutcome::Fail,
                    Some("Expected values to be equal")
                ),
                item("test::top level", ItemOutcome::Pass, None),
            ]
        );
    }

    /// How a harness says that Spul could not run a test: a TODO, which
    /// node's report calls skipped.
    #[test]
    fn a_test_that_spul_could_not_run_is_a_tool_error_and_not_skipped() {
        let xml = r#"<testsuites>
  <testcase name="no browser"><skipped type="todo" message="tool_error: tool_error: no browser"/></testcase>
  <testcase name="busy"><skipped type="todo" message="tool_error: not_idle: the page is busy"/></testcase>
  <testcase name="later"><skipped type="todo" message="tool_errors are not shown yet"/></testcase>
</testsuites>"#;
        assert_eq!(
            parse(xml).unwrap(),
            vec![
                item("no browser", ItemOutcome::ToolError, Some("no browser")),
                item(
                    "busy",
                    ItemOutcome::ToolError,
                    Some("not_idle: the page is busy")
                ),
                item(
                    "later",
                    ItemOutcome::Skipped,
                    Some("tool_errors are not shown yet")
                ),
            ]
        );
    }

    #[test]
    fn names_can_include_the_enclosing_suites() {
        let xml = r#"<testsuites>
          <testsuite name="X"><testcase name="same" classname="test"/></testsuite>
          <testsuite name="Y"><testsuite name="inner"><testcase name="same" classname="test"/></testsuite></testsuite>
          <testcase name="top" classname="test"/>
        </testsuites>"#;
        let items = parse_named(xml, None, |case| {
            let mut parts: Vec<&str> = case.suites.to_vec();
            parts.push(case.name);
            parts.join(" > ")
        })
        .unwrap();
        let names: Vec<_> = items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["X > same", "Y > inner > same", "top"]);
    }

    #[test]
    fn an_error_element_fails_and_falls_back_to_its_text() {
        let xml = r#"<testsuites><testsuite name="s">
            <testcase name="t"><error>
              boom
              more
            </error></testcase>
        </testsuite></testsuites>"#;
        assert_eq!(
            parse(xml).unwrap(),
            vec![item("t", ItemOutcome::Fail, Some("boom"))]
        );
    }

    #[test]
    fn junk_is_a_tool_error() {
        assert!(matches!(parse("<testsuites"), Err(ToolError::Internal(_))));
    }
}
