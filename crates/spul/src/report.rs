//! What a build or test run prints for people: a line for each item that is
//! well, then a block for each that is not, and last how many of each.
//!
//! The text always has its colours: [`print()`] leaves them out where nobody
//! would see them. A word says all that a colour does.

use std::{collections::BTreeSet, fmt::Write as _, io::Write as _, time::Duration};

use serde_json::Value;
use spul_protocol::{
    codes::ErrorCode,
    protocol::{
        FirstChange, ItemDetails, ItemOutcome, Locator, Outcome, RunItem, RunResult, Suggestion,
    },
};

use crate::{FAIL, TOOL_ERROR};

const RED: &str = "\x1b[31m";
const GREEN: &str = "\x1b[32m";
const YELLOW: &str = "\x1b[33m";
const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";
const PLAIN: &str = "\x1b[0m";

/// The most candidates a daemon sends, so that as many may not be all.
const MOST_CANDIDATES: usize = 5;

/// Prints a run that took `took`, in colour on a terminal unless `NO_COLOR`
/// is set. Returns the exit code for the run's outcome.
pub(crate) fn print(label: &str, result: &RunResult, took: Duration) -> u8 {
    // A closed pipe is not a failure.
    let _ = anstream::stdout().write_all(text(label, &printable(result), took).as_bytes());
    match result.outcome {
        Outcome::Pass => 0,
        Outcome::Fail => FAIL,
        Outcome::ToolError => TOOL_ERROR,
    }
}

/// `result` with nothing in it that moves a terminal's cursor, or colours
/// what comes after it: a test can print anything.
fn printable(result: &RunResult) -> RunResult {
    fn clean(value: &mut Value) {
        match value {
            Value::String(text) => {
                let odd = |c: char| c.is_control() && !matches!(c, '\n' | '\t');
                if text.contains(odd) {
                    *text = text.replace("\r\n", "\n").replace('\r', "\n");
                    *text = text.replace(odd, "\u{fffd}");
                }
            }
            Value::Array(all) => all.iter_mut().for_each(clean),
            Value::Object(all) => all.values_mut().for_each(clean),
            _ => {}
        }
    }
    let mut value = serde_json::to_value(result).expect("results always serialize");
    clean(&mut value);
    serde_json::from_value(value).expect("a result with other texts is one")
}

fn text(label: &str, result: &RunResult, took: Duration) -> String {
    let mut out = String::new();
    let of = |outcome| result.items.iter().filter(move |i| i.outcome == outcome);
    for item in &result.items {
        let (colour, rest, word) = match item.outcome {
            ItemOutcome::Pass => (GREEN, PLAIN, "pass"),
            ItemOutcome::Skipped => (DIM, "", "skipped"),
            ItemOutcome::Fail | ItemOutcome::ToolError => continue,
        };
        let why = told(item.error_code.as_deref(), item.reason.as_deref());
        let why = why.map(|why| format!(": {why}")).unwrap_or_default();
        line(
            &mut out,
            &format!("{colour}{word:<10}{rest} {}{why}", item.name),
        );
    }
    let well = out.len();
    for item in of(ItemOutcome::ToolError) {
        block(&mut out, &format!("{YELLOW}? tool_error{PLAIN}"), item);
    }
    for item in of(ItemOutcome::Fail) {
        block(&mut out, &format!("{RED}✗ fail{PLAIN}"), item);
    }
    if out.len() > well {
        out.push('\n');
    }

    if let Some(told) = told(result.error_code.as_deref(), result.reason.as_deref()) {
        line(&mut out, &told);
    }
    if result.handles.iter().flatten().next().is_some() {
        line(&mut out, "not all of it is listed: the daemon cut the rest");
    }
    let codes = result.items.iter().map(|item| &item.error_code);
    // A newer daemon's code may be one this spul cannot explain.
    let explained: BTreeSet<&str> = codes
        .chain([&result.error_code])
        .flatten()
        .filter_map(|code| ErrorCode::of(code))
        .map(|code| code.as_str())
        .collect();
    for code in explained {
        line(&mut out, &format!("more: spul explain {code}"));
    }
    summary(&mut out, label, result, took);
    out
}

/// `test fail: 1 failed, 12 passed in 13.7 s (r-3)`
fn summary(out: &mut String, label: &str, result: &RunResult, took: Duration) {
    let counts: Vec<String> = [
        (ItemOutcome::Fail, RED, "failed"),
        (ItemOutcome::ToolError, YELLOW, "could not run"),
        (ItemOutcome::Pass, GREEN, "passed"),
        (ItemOutcome::Skipped, DIM, "skipped"),
    ]
    .into_iter()
    .filter_map(|(outcome, colour, word)| {
        let n = result.items.iter().filter(|i| i.outcome == outcome).count();
        (n > 0).then(|| format!("{colour}{n} {word}{PLAIN}"))
    })
    .collect();
    let counts = match counts.is_empty() {
        true => "no items".to_owned(),
        false => counts.join(", "),
    };
    let (colour, word) = match result.outcome {
        Outcome::Pass => (GREEN, "pass"),
        Outcome::Fail => (RED, "fail"),
        Outcome::ToolError => (YELLOW, "tool_error"),
    };
    line(
        out,
        &format!(
            "{label} {colour}{word}{PLAIN}: {counts} in {} {DIM}({})",
            time(took),
            result.run
        ),
    );
}

/// `13.7 s`, or `2 min 5 s`.
fn time(took: Duration) -> String {
    let tenths = (took.as_millis() + 50) / 100;
    if tenths < 600 {
        return format!("{}.{} s", tenths / 10, tenths % 10);
    }
    let seconds = (took.as_millis() + 500) / 1000;
    format!("{} min {} s", seconds / 60, seconds % 60)
}

/// All there is to say of an item that failed or could not run.
fn block(out: &mut String, mark: &str, item: &RunItem) {
    let none = ItemDetails::default();
    let details = item.details.as_deref().unwrap_or(&none);
    if !out.is_empty() {
        out.push('\n');
    }
    line(out, &format!("{mark} {BOLD}{}", item.name));
    if let Some(at) = &details.at {
        line(out, &format!("  {}:{}", at.file, at.line));
        if let Some(source) = &at.source {
            let mark = format!("{RED}>{PLAIN} {DIM}{} |{PLAIN}", at.line);
            line(out, &format!("\n  {mark} {source}"));
        }
        out.push('\n');
    }

    let (message, note) = said(item, details);
    let missed = details.looked_for.as_ref().zip(details.matched);
    match missed.and_then(|(looked_for, matched)| miss(looked_for, matched)) {
        Some(miss) => line(out, &format!("  {miss}")),
        None => {
            if let Some(told) = told(item.error_code.as_deref(), message.as_deref()) {
                indented(out, "  ", &told);
            }
        }
    }
    match (&details.changed, &details.candidates) {
        (Some(changed), _) => first_change(out, changed, details.run.as_deref()),
        (None, Some(candidates)) => closest(out, candidates, details.matched),
        (None, None) => {}
    }
    if let Some(note) = note {
        indented(out, "  ", &note);
    }
    if let Some(output) = details.output.as_deref().map(str::trim_end) {
        line(out, "\n  It printed:");
        indented(out, "    ", output);
    }
    if let Some(run) = &details.run {
        line(
            out,
            &format!("\n  See it: npx spul view {DIM}(the run is {run})"),
        );
    }
}

/// What the test said of its failure, and what Spul added to that. The first
/// difference is left out of both when it has a place of its own.
fn said(item: &RunItem, details: &ItemDetails) -> (Option<String>, Option<String>) {
    let Some(reason) = item.reason.as_deref() else {
        return (details.message.clone(), None);
    };
    // The reason says the message first, on one line, which can be cut.
    let message = details.message.as_deref();
    let (own, added) = match message.and_then(|m| Some((m, after(reason, m)?))) {
        Some(found) => found,
        None => match reason.find("first divergence from ") {
            Some(at) if details.changed.is_some() => reason.split_at(at),
            _ => (reason, ""),
        },
    };
    let added = match &details.changed {
        Some(changed) => after(added, &changed.line).unwrap_or_default(),
        None => added,
    };
    let text = |s: &str| {
        let s = s.trim().trim_matches(';').trim();
        (!s.is_empty()).then(|| s.to_owned())
    };
    (text(own), text(added))
}

/// What `reason` says after `text`, whatever space either has between words.
/// `None` when it does not say that.
fn after<'a>(reason: &'a str, text: &str) -> Option<&'a str> {
    let solid: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    // A panic's message comes after where it was.
    let starts = reason.match_indices("; ").map(|(at, _)| at + 2);
    let places = reason.match_indices(": ").map(|(at, _)| at + 2);
    [0].into_iter()
        .chain(starts)
        .chain(places)
        .find_map(|start| {
            let mut left = solid.iter().copied();
            let mut rest = reason[start..].char_indices();
            loop {
                let Some(want) = left.next() else {
                    return Some(rest.as_str());
                };
                let (_, got) = rest.find(|(_, c)| !c.is_whitespace())?;
                if got == '…' && want != '…' {
                    return Some(rest.as_str());
                }
                if got != want {
                    return None;
                }
            }
        })
}

/// `No button is called "Pay".`, or `None` for a test handle.
fn miss(looked_for: &Locator, matched: u64) -> Option<String> {
    let role = looked_for.role.as_deref();
    let (named, have) = match (&looked_for.name, &looked_for.contains) {
        (Some(name), _) => (format!(" called {name:?}"), format!(" is called {name:?}")),
        (None, Some(part)) => (
            format!(" whose name has {part:?}"),
            format!(" has {part:?} in its name"),
        ),
        (None, None) => (String::new(), String::new()),
    };
    if looked_for.handle.is_some() || (role.is_none() && named.is_empty()) {
        return None;
    }
    let within = match &looked_for.within {
        Some(within) => format!(" in {}", place(within)?),
        None => String::new(),
    };
    Some(match matched {
        0 if have.is_empty() => format!("There is no {}{within}.", role?),
        0 => match role {
            Some(role) => format!("No {role}{within}{have}."),
            None => format!("Nothing{within}{have}."),
        },
        n => format!(
            "There are {n} {}{named}{within}.",
            plural(role.unwrap_or("element"))
        ),
    })
}

/// `the listitem "Mug"`
fn place(locator: &Locator) -> Option<String> {
    if locator.handle.is_some() {
        return None;
    }
    let role = locator.role.as_deref().unwrap_or("element");
    let named = match (&locator.name, &locator.contains) {
        (Some(name), _) => format!("the {role} {name:?}"),
        (None, Some(part)) => format!("the {role} whose name has {part:?}"),
        (None, None) => format!("the {role}"),
    };
    Some(match &locator.within {
        Some(within) => format!("{named} in {}", place(within)?),
        None => named,
    })
}

fn plural(role: &str) -> String {
    let es = ["x", "s", "ch"].iter().any(|end| role.ends_with(end));
    format!("{role}{}", if es { "es" } else { "s" })
}

/// What the test can look for instead.
fn closest(out: &mut String, candidates: &[Suggestion], matched: Option<u64>) {
    let Some(first) = candidates.first() else {
        return;
    };
    let same = |c: &Suggestion| {
        c.locator.role == first.locator.role && c.locator.name == first.locator.name
    };
    let lead = match (matched, &first.locator.role, &first.locator.name) {
        (Some(2..), ..) => "Say which one:".to_owned(),
        (_, Some(role), Some(name))
            if (2..MOST_CANDIDATES).contains(&candidates.len()) && candidates.iter().all(same) =>
        {
            let (n, role) = (candidates.len(), plural(role));
            format!("Closest on the page: {n} {role} called {name:?}")
        }
        _ => "Closest on the page:".to_owned(),
    };
    line(out, &format!("  {lead}"));
    for candidate in candidates {
        let code = match &candidate.code {
            Some(code) => code.clone(),
            None => serde_json::to_string(&candidate.locator).expect("locators always serialize"),
        };
        line(out, &format!("    {code}"));
    }
}

/// The first thing that is not as it was when the test last passed.
fn first_change(out: &mut String, changed: &FirstChange, run: Option<&str>) {
    let (from, line_) = (&changed.baseline, &changed.line);
    let run = run.map(|run| format!(" in run {DIM}{run}{PLAIN}"));
    let run = run.unwrap_or_default();
    line(
        out,
        &format!("\n  First divergence from {DIM}{from}{PLAIN}{run}:"),
    );
    // The line says both values in words, and a cause may come after them.
    let values = changed.now.as_ref().zip(changed.was.as_ref());
    let parts = values.and_then(|(now, was)| {
        let (place, after) =
            line_.split_once(&format!(" is {now}; the baseline {from} had {was}"))?;
        Some((place, after, now, was))
    });
    let Some((place, after, now, was)) = parts else {
        return indented(out, "    ", line_);
    };
    line(out, &format!("    {place}"));
    line(out, &format!("    {GREEN}- was {was}"));
    line(out, &format!("    {RED}+ now {now}"));
    // Where the baseline had it says little beside where this run does.
    let cause = after.split_once("; ").map_or("", |(_, cause)| cause);
    if !cause.is_empty() {
        line(out, &format!("    {cause}"));
    }
}

/// Why an item or a run came out as it did, after its error's code.
fn told(code: Option<&str>, reason: Option<&str>) -> Option<String> {
    match (code, reason) {
        (Some(code), Some(reason)) => Some(format!("error[{code}]: {reason}")),
        (Some(code), None) => Some(format!("error[{code}]")),
        (None, reason) => reason.map(str::to_string),
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Adds `text` with no colour left on after it.
fn line(out: &mut String, text: &str) {
    let end = if text.contains('\x1b') { PLAIN } else { "" };
    writeln!(out, "{text}{end}").expect("a string takes all");
}

fn indented(out: &mut String, by: &str, text: &str) {
    for l in text.lines() {
        match l.trim_end() {
            "" => out.push('\n'),
            l => line(out, &format!("{by}{l}")),
        }
    }
}
