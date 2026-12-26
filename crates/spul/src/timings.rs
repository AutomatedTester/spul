//! `spul timings`: where a run's time went, from the file `SPUL_TIMINGS_FILE`
//! named while it ran ([`spul_build::timing`] says what is in it).

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    path::Path,
};

use serde::Deserialize;

/// Rows shown; the rest are added up in one line.
const ROWS: usize = 15;

/// A line of the file.
#[derive(Debug, Deserialize)]
struct Line {
    /// Milliseconds since 1970.
    at: f64,
    ms: f64,
    pid: u64,
    call: Option<String>,
    command: Option<String>,
    #[serde(default)]
    end: bool,
    #[serde(default)]
    round_trips: [u64; 2],
    #[serde(default)]
    browser_starts: [u64; 2],
}

/// What a moment was spent on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Run,
    Command,
    Call,
}

const KINDS: [Kind; 3] = [Kind::Call, Kind::Command, Kind::Run];

impl Kind {
    fn says(self) -> &'static str {
        match self {
            Kind::Call => "answering calls, such as sessions and actions",
            Kind::Command => "in cargo, npm, Python and Ruby commands, tests included",
            Kind::Run => "in Spul itself, around those commands",
        }
    }
}

impl Line {
    /// What it is and its name; none for the line that ends a process.
    fn what(&self) -> Option<(Kind, &str)> {
        match (&self.call, &self.command) {
            // graph.gaps can break code and run the tests, as a run does.
            (Some(call), _) if matches!(call.as_str(), "test.run" | "build.run" | "graph.gaps") => {
                Some((Kind::Run, call))
            }
            (Some(call), _) => Some((Kind::Call, call)),
            (None, Some(command)) => Some((Kind::Command, command)),
            (None, None) => None,
        }
    }
}

/// Reads `file` and says where its time went.
pub fn report(file: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(file)
        .map_err(|e| format!("cannot read {}: {e}", file.display()))?;
    said(&text).map_err(|e| format!("{}: {e}", file.display()))
}

fn said(text: &str) -> Result<String, String> {
    let lines = text
        .lines()
        .enumerate()
        .map(|(i, line)| {
            serde_json::from_str(line).map_err(|e| format!("line {} is not a time: {e}", i + 1))
        })
        .collect::<Result<Vec<Line>, String>>()?;
    let timed: Vec<(&Line, Kind, &str)> = lines
        .iter()
        .filter_map(|line| line.what().map(|(kind, name)| (line, kind, name)))
        .collect();
    let first = timed.iter().map(|(l, ..)| l.at).fold(f64::MAX, f64::min);
    let last = timed.iter().map(|(l, ..)| l.at + l.ms).fold(0.0, f64::max);
    if timed.is_empty() {
        return Err("no command or call is timed in it".into());
    }
    let whole = last - first;

    let mut out = String::new();
    let pids: BTreeSet<u64> = lines.iter().map(|l| l.pid).collect();
    let _ = writeln!(
        out,
        "{} from the first start to the last end, {} spul process{}",
        time(whole),
        pids.len(),
        if pids.len() == 1 { "" } else { "es" },
    );
    let ended: BTreeSet<u64> = lines.iter().filter(|l| l.end).map(|l| l.pid).collect();
    let open = pids.difference(&ended).count();
    if open > 0 {
        let _ = writeln!(
            out,
            "{open} of them did not end, or not yet: what it was still doing is missing"
        );
    }
    let spent = spent(&timed);
    let mut rest = whole;
    let mut share = |ms: f64, says: &str| {
        let percent = if whole > 0.0 { ms / whole * 100.0 } else { 0.0 };
        let _ = writeln!(out, "{:>9} {percent:>3.0}%  {says}", time(ms));
    };
    for kind in KINDS {
        let ms = spent.get(&kind).copied().unwrap_or(0.0);
        rest -= ms;
        share(ms, kind.says());
    }
    share(rest.max(0.0), "with nothing timed");

    // Each process counts from 0, so its highest count is its total.
    let total = |count: fn(&Line) -> u64| -> u64 {
        let mut most: BTreeMap<u64, u64> = BTreeMap::new();
        for line in &lines {
            let most = most.entry(line.pid).or_default();
            *most = count(line).max(*most);
        }
        most.values().sum()
    };
    let _ = writeln!(
        out,
        "browsers Spul drove: {} started, {} round trips",
        total(|l| l.browser_starts[1]),
        total(|l| l.round_trips[1]),
    );

    let mut named: BTreeMap<(Kind, &str), Vec<&Line>> = BTreeMap::new();
    for (line, kind, name) in &timed {
        named.entry((*kind, name)).or_default().push(line);
    }
    let sum = |lines: &[&Line]| lines.iter().map(|l| l.ms).sum::<f64>();
    let mut rows: Vec<_> = named.into_iter().collect();
    rows.sort_by(|a, b| sum(&b.1).total_cmp(&sum(&a.1)));
    let _ = writeln!(
        out,
        "\n{:>9} {:>6} {:>9} {:>9} {:>11}",
        "total", "times", "median", "longest", "round trips"
    );
    for ((kind, name), lines) in rows.iter().take(ROWS) {
        let trips = match kind {
            Kind::Command => String::new(),
            _ => median(lines.iter().map(|l| trips(l) as f64)).to_string(),
        };
        let _ = writeln!(
            out,
            "{:>9} {:>6} {:>9} {:>9} {trips:>11}  {name}",
            time(sum(lines)),
            lines.len(),
            time(median(lines.iter().map(|l| l.ms))),
            time(lines.iter().map(|l| l.ms).fold(0.0, f64::max)),
        );
    }
    if let Some(more) = rows.get(ROWS..).filter(|more| !more.is_empty()) {
        let ms = more.iter().map(|(_, lines)| sum(lines)).sum();
        let _ = writeln!(out, "{:>9}  in {} more", time(ms), more.len());
    }
    out.push_str(
        "\nThings run at once, and a run holds its commands and their calls, so totals\n\
         overlap. Round trips are the median for one call; calls one daemon answers at\n\
         the same time each count the others'.\n",
    );
    Ok(out)
}

fn trips(line: &Line) -> u64 {
    line.round_trips[1].saturating_sub(line.round_trips[0])
}

/// How long each kind had. Each moment goes to what started last of all that
/// was going on: a run's command, that command's call, or a call's command.
fn spent(timed: &[(&Line, Kind, &str)]) -> BTreeMap<Kind, f64> {
    let mut timed: Vec<(&Line, Kind)> =
        timed.iter().map(|(line, kind, _)| (*line, *kind)).collect();
    // Of two that started together, the shorter is inside the other.
    timed.sort_by(|(a, _), (b, _)| a.at.total_cmp(&b.at).then(b.ms.total_cmp(&a.ms)));
    let mut edges: Vec<(f64, bool, usize)> = timed
        .iter()
        .enumerate()
        .flat_map(|(i, (line, ..))| [(line.at, true, i), (line.at + line.ms, false, i)])
        .collect();
    edges.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut going: Vec<usize> = Vec::new();
    let mut spent = BTreeMap::new();
    let mut before = 0.0;
    for (at, starts, i) in edges {
        if let Some(last) = going.last() {
            *spent.entry(timed[*last].1).or_default() += at - before;
        }
        if starts {
            going.push(i);
        } else {
            going.retain(|other| *other != i);
        }
        before = at;
    }
    spent
}

fn median(values: impl Iterator<Item = f64>) -> f64 {
    let mut values: Vec<f64> = values.collect();
    values.sort_by(f64::total_cmp);
    let middle = values.len() / 2;
    match values.len() {
        0 => 0.0,
        n if n % 2 == 1 => values[middle],
        _ => (values[middle - 1] + values[middle]) / 2.0,
    }
}

fn time(ms: f64) -> String {
    if ms >= 1000.0 {
        format!("{:.1} s", ms / 1000.0)
    } else {
        format!("{ms:.0} ms")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A run whose suite, a command, makes two calls to a daemon of its own.
    const FILE: &str = r#"{"at":1000,"ms":200,"pid":1,"command":"npm run build"}
{"at":1500,"ms":100,"pid":2,"call":"session.new","round_trips":[0,30],"browser_starts":[0,1]}
{"at":1700,"ms":50,"pid":2,"call":"act.perform","round_trips":[30,41],"browser_starts":[1,1]}
{"at":1800,"ms":0,"pid":2,"end":true,"round_trips":[0,45],"browser_starts":[0,1]}
{"at":1300,"ms":600,"pid":1,"command":"npm run test"}
{"at":1000,"ms":1000,"pid":1,"call":"test.run","round_trips":[0,0],"browser_starts":[0,0]}
{"at":2200,"ms":50,"pid":1,"call":"timeline.query","round_trips":[0,0],"browser_starts":[0,0]}
"#;

    #[test]
    fn each_moment_is_counted_once_and_they_add_up() {
        let said = said(FILE).unwrap();
        for line in [
            "1.2 s from the first start to the last end, 2 spul processes",
            "200 ms  16%  answering calls",
            "650 ms  52%  in cargo, npm, Python and Ruby commands",
            "200 ms  16%  in Spul itself",
            "200 ms  16%  with nothing timed",
            "browsers Spul drove: 1 started, 45 round trips",
        ] {
            assert!(said.contains(line), "{line:?} is not in:\n{said}");
        }
    }

    /// Mounting a component builds its page inside the call, and gaps runs tests.
    #[test]
    fn a_command_inside_a_call_is_the_commands_time() {
        for (call, rest) in [
            ("component.mount", "100 ms  10%  answering calls"),
            ("graph.gaps", "100 ms  10%  in Spul itself"),
        ] {
            let said = said(&format!(
                "{{\"at\":50,\"ms\":900,\"pid\":1,\"command\":\"npm run test\"}}\n\
                 {{\"at\":0,\"ms\":1000,\"pid\":1,\"call\":\"{call}\"}}\n"
            ))
            .unwrap();
            assert!(said.contains("900 ms  90%  in cargo"), "{said}");
            assert!(said.contains(rest), "{said}");
        }
    }

    #[test]
    fn a_process_that_did_not_end_is_pointed_out() {
        assert!(said(FILE).unwrap().contains("1 of them did not end"));
        let ended = format!("{FILE}{{\"at\":2300,\"ms\":0,\"pid\":1,\"end\":true}}\n");
        assert!(!said(&ended).unwrap().contains("did not end"));
    }

    #[test]
    fn what_took_longest_comes_first() {
        let said = said(FILE).unwrap();
        let at = |name: &str| said.find(name).unwrap_or_else(|| panic!("{name}:\n{said}"));
        assert!(at("  test.run") < at("npm run test"));
        assert!(at("npm run test") < at("npm run build"));
        let tap = said.lines().find(|l| l.ends_with("act.perform")).unwrap();
        let columns: Vec<&str> = tap.split_whitespace().collect();
        assert_eq!(
            columns,
            ["50", "ms", "1", "50", "ms", "50", "ms", "11", "act.perform"]
        );
    }

    #[test]
    fn rows_past_the_first_are_added_up() {
        let text: String = (0..ROWS + 2)
            .map(|i| format!("{{\"at\":0,\"ms\":10,\"pid\":1,\"command\":\"npm {i}\"}}\n"))
            .collect();
        assert!(said(&text).unwrap().contains("20 ms  in 2 more"));
    }

    #[test]
    fn a_file_of_something_else_is_refused() {
        assert!(said("").unwrap_err().contains("no command or call"));
        let two = format!("{}\nok\n", FILE.lines().next().unwrap());
        assert!(said(&two).unwrap_err().contains("line 2"));
    }
}
