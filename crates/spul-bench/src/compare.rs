//! `spul-bench compare`: a pull request against its base, both measured on
//! this machine.

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use serde::Serialize;
use spul_protocol::performance::{Budget, BudgetsConfig, Gate, Machine};

use crate::{
    checkout, machine,
    measure::{self, Dirs, Kept, Measure},
    report::{self, Row},
    spul::Spul,
    turns::Turns,
    verdict::{self, Answer, Change},
    Run,
};

#[derive(clap::Args)]
pub struct Args {
    /// Budget ids from budgets.toml. Empty means every one that a pull
    /// request is judged by.
    budgets: Vec<String>,
    /// The checkout of the base, the commit the pull request left trunk at,
    /// with its npm packages installed.
    #[arg(long, value_name = "DIR")]
    base: PathBuf,
    /// Only on these places, comma-separated, such as chrome. Budgets that
    /// open no app are then left out.
    #[arg(long, value_delimiter = ',')]
    on: Option<Vec<String>>,
    /// Only the budgets that open no app.
    #[arg(long, conflicts_with = "on")]
    no_app: bool,
    /// Only one part of all this, such as 1/2 for the first of two, so that
    /// several machines can share it. Each number is in exactly one part.
    #[arg(long)]
    part: Option<Part>,
    /// The pull request's checkout. Its budgets, measurements and samples
    /// are used for both.
    #[arg(long, default_value = ".")]
    repo: PathBuf,
    /// The pull request's spul, a release build. Default: its
    /// target/release/spul.
    #[arg(long, value_name = "FILE")]
    spul: Option<PathBuf>,
    /// The base's spul, a release build. Default: its target/release/spul.
    #[arg(long, value_name = "FILE")]
    base_spul: Option<PathBuf>,
    /// Also add the report to this file, as a Markdown table.
    #[arg(long, value_name = "FILE")]
    report: Option<PathBuf>,
    /// Also add each comparison to this file with its samples, a line of
    /// JSON each.
    #[arg(long, value_name = "FILE")]
    out: Option<PathBuf>,
}

/// One of several parts of a comparison, which other machines have the rest of.
#[derive(Debug, Clone, Copy)]
struct Part {
    nth: usize,
    of: usize,
}

impl Part {
    /// Whether this part has the `nth` number, counted from 0.
    fn has(self, nth: usize) -> bool {
        nth % self.of == self.nth - 1
    }
}

impl std::str::FromStr for Part {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        text.split_once('/')
            .and_then(|(nth, of)| Some((nth.parse().ok()?, of.parse().ok()?)))
            .filter(|(nth, of)| (1..=*of).contains(nth))
            .map(|(nth, of)| Self { nth, of })
            .ok_or_else(|| "give a part as 1/2, the first of two".to_owned())
    }
}

/// One comparison, as `--out` keeps it.
#[derive(Serialize)]
struct Comparison<'a> {
    budget: &'a str,
    on: Option<&'a str>,
    answer: Answer,
    margin: Option<f64>,
    change: Option<Change>,
    /// Each pair's samples have the same place in both lists.
    ours: &'a [f64],
    base: &'a [f64],
    machine: &'a Machine,
}

struct Side {
    repo: PathBuf,
    binary: PathBuf,
    kept: Kept,
}

/// How many sets of samples an unclear answer may take in all. A machine that
/// others keep busy needs more samples to say the same, and most do not.
const SETS: u32 = 3;

/// How long a run may spend on sets after the first, all budgets together, so
/// that a busy machine does not make a pull request wait much longer. The last
/// may go over.
const EXTRA: Duration = Duration::from_secs(2 * 60);

/// Whether to take another set of samples after `sets` came to `answer`,
/// with `spent` on such sets so far. An answer that is clear is never asked
/// for again: a fail would get another chance to pass.
fn again(answer: Answer, sets: u32, spent: Duration) -> bool {
    answer == Answer::Unclear && sets < SETS && spent < EXTRA
}

/// How often to start afresh for a comparison, and how many samples to take
/// of each side each time. A slow set-up is worth fewer starts. With fewer
/// than 10 pairs, one that something interrupted can make the answer unclear.
fn plan(measure: &Measure) -> (u32, u32) {
    match measure {
        // Each start is one turn, so more of them bring the two sides closer.
        Measure::Session {
            after_a_pause: false,
        } => (6, 6),
        // A second of each sample is the pause.
        Measure::Session {
            after_a_pause: true,
        } => (2, 6),
        Measure::Tap { .. } => (3, 12),
        // An edit here runs a browser suite, seconds each time.
        Measure::Edit { sample: None, .. } => (1, 10),
        Measure::Edit { .. } => (2, 8),
        // Each start is one turn here too.
        Measure::Reset { .. } => (4, 4),
        Measure::Memory { .. } => (1, 10),
        Measure::Idle { .. } => (1, 30),
        Measure::Suite { .. } | Measure::Size { .. } | Measure::Ci {} => (1, 7),
    }
}

pub async fn run(args: Args) -> Result<u8, String> {
    let repo = checkout::dir(&args.repo)?;
    let base = checkout::dir(&args.base)?;
    if repo == base {
        return Err("the base is the pull request's own checkout: it needs one of its own".into());
    }
    let mut ours = Side {
        binary: checkout::release_build(args.spul, &repo)?,
        repo,
        kept: Kept::default(),
    };
    let mut base = Side {
        binary: checkout::release_build(args.base_spul, &base)?,
        repo: base,
        kept: Kept::default(),
    };
    let (config, measures) = crate::read(&ours.repo)?;
    let base_has = budgets_of(&base.repo);
    let base_measures = measure::read(&base.repo).unwrap_or_default();
    crate::known(&config, &args.budgets)?;
    let machine = machine::here()?;
    let run = Run {
        commit: checkout::commit(&ours.repo).await?,
        measured_at: crate::now(None)?,
        machine: machine.clone(),
    };
    let mut rows = Vec::new();
    let mut extra = Duration::ZERO;
    let mut nth = 0;
    for (id, budget) in &config.budgets {
        if !args.budgets.is_empty() && !args.budgets.contains(id) || budget.gate == Gate::Nightly {
            continue;
        }
        for place in crate::places(budget, args.on.as_deref(), args.no_app) {
            nth += 1;
            if args.part.is_some_and(|part| !part.has(nth - 1)) {
                continue;
            }
            eprintln!("measuring {}", report::label(id, place.as_deref()));
            let one = One {
                id,
                budget,
                how: &measures[id],
                // The files that make up a size may be others there.
                how_base: match base_measures.get(id) {
                    Some(theirs @ Measure::Size { .. }) => theirs,
                    _ => &measures[id],
                },
                place: place.as_deref(),
                new: new(&base_has, id, place.as_deref()),
            };
            rows.push(match budget.gate {
                Gate::Exact => one.exact(&mut ours, &run).await,
                _ => {
                    one.compared(
                        &mut ours,
                        &mut base,
                        &machine,
                        &mut extra,
                        args.out.as_deref(),
                    )
                    .await?
                }
            });
        }
    }
    if rows.is_empty() {
        return Err("no budget that was asked for is judged there on a pull request".into());
    }
    let title = format!(
        "Speed of {} against its base {}",
        short(&run.commit),
        short(&checkout::commit(&base.repo).await?)
    );
    report::give(&title, &rows, args.report.as_deref())
}

/// Whether a base has no such number: it is from before the budget, or does
/// not measure it in that place.
fn new(base: &BudgetsConfig, id: &str, place: Option<&str>) -> bool {
    match (base.budgets.get(id), place) {
        (None, _) => true,
        (Some(budget), Some(place)) => !crate::places(budget, None, false)
            .iter()
            .any(|p| p.as_deref() == Some(place)),
        (Some(_), None) => false,
    }
}

/// The budgets a base has: none when it is from before there were
/// any.
fn budgets_of(base: &Path) -> BudgetsConfig {
    std::fs::read_to_string(base.join("budgets.toml"))
        .ok()
        .and_then(|text| toml::from_str(&text).ok())
        .unwrap_or_default()
}

fn short(commit: &str) -> &str {
    commit.get(..9).unwrap_or(commit)
}

/// One budget in one place.
struct One<'a> {
    id: &'a str,
    budget: &'a Budget,
    how: &'a Measure,
    how_base: &'a Measure,
    place: Option<&'a str>,
    /// Whether the base has no such budget, and so may have no such number.
    new: bool,
}

impl One<'_> {
    async fn take(
        &self,
        how: &Measure,
        ours: &Path,
        side: &mut Side,
        n: u32,
        turns: &Turns,
    ) -> Taken {
        let spul = Spul {
            binary: side.binary.clone(),
            checkout: side.repo.clone(),
            browser: self.place.map(str::to_owned),
        };
        let dirs = Dirs {
            ours,
            tested: &side.repo,
        };
        how.take(&spul, dirs, &mut side.kept, self.budget.unit, n, turns)
            .await
    }

    /// An exact number is judged by its limit alone.
    async fn exact(&self, ours: &mut Side, run: &Run) -> Row {
        let n = self.how.usual_samples();
        let repo = ours.repo.clone();
        let judged = self
            .take(self.how, &repo, ours, n, &Turns::default())
            .await
            .and_then(|samples| crate::result(self.id, self.budget, &samples, run));
        match judged {
            Ok(result) => verdict::against_limit(self.budget, &result),
            Err(why) => Row::tool_error(self.id, self.place, self.budget, &why),
        }
    }

    async fn compared(
        &self,
        ours: &mut Side,
        base: &mut Side,
        machine: &Machine,
        extra: &mut Duration,
        out: Option<&Path>,
    ) -> Result<Row, String> {
        let (starts, n) = plan(self.how);
        let repo = ours.repo.clone();
        let (mut our_values, mut base_values) = (Vec::new(), Vec::new());
        let mut no_base = None;
        let mut sets = 0;
        // What the sets so far came to, once there is one.
        let mut before = None;
        let (change, answer) = 'sets: loop {
            let began = Instant::now();
            let so_far = our_values.len().min(base_values.len());
            for start in 0..starts {
                let (our_turns, base_turns) = Turns::shared();
                let our = self.take(self.how, &repo, ours, n, &our_turns);
                let their = self.take(self.how_base, &repo, base, n, &base_turns);
                // Each goes first in turn, in case that is worth something.
                let (our, their) = if (sets * starts + start) % 2 == 0 {
                    tokio::join!(our, their)
                } else {
                    let (their, our) = tokio::join!(their, our);
                    (our, their)
                };
                // More samples were only to make an answer clear, so the one
                // there was stands when they cannot be taken.
                if let (Some(before), Some(why)) =
                    (before, our.as_ref().err().or(their.as_ref().err()))
                {
                    eprintln!("still unclear, for more samples could not be taken: {why}");
                    our_values.truncate(so_far);
                    base_values.truncate(so_far);
                    *extra += began.elapsed();
                    break 'sets before;
                }
                let failed = match (our, their) {
                    (Ok(our), Ok(their)) => {
                        our_values.extend(our.values);
                        base_values.extend(their.values);
                        continue;
                    }
                    (Ok(our), Err(why)) if self.new => {
                        our_values.extend(our.values);
                        no_base = Some(why);
                        break;
                    }
                    (Err(why), _) => why,
                    (_, Err(why)) => format!("the base: {why}"),
                };
                if let Some(out) = out {
                    self.keep(out, Answer::ToolError, None, (&[], &[]), machine)?;
                }
                return Ok(Row::tool_error(self.id, self.place, self.budget, &failed));
            }
            if sets > 0 {
                *extra += began.elapsed();
            }
            sets += 1;
            let change = match no_base {
                Some(_) => None,
                None => verdict::change(&our_values, &base_values),
            };
            // All the samples so far are judged together, not the last set.
            let answer = match (change, self.budget.margin) {
                (Some(change), Some(margin)) => verdict::compared(change, margin),
                _ => Answer::NotJudged,
            };
            if !again(answer, sets, *extra) {
                break (change, answer);
            }
            eprintln!("unclear, so taking more samples");
            before = Some((change, answer));
        };
        let mut row = Row::new(self.id, self.place, self.budget, answer);
        row.number = row.show(crate::stats::summary(&our_values).0);
        row.against = match self.budget.margin {
            Some(margin) => format!("margin {}%", (margin * 1000.0).round() / 10.0),
            None => "no margin yet".to_owned(),
        };
        row.note = match (no_base, change) {
            (Some(why), _) => format!("New here, and the base has no such number: {why}"),
            (None, Some(change)) => {
                against(change, &row.show(crate::stats::summary(&base_values).0))
            }
            (None, None) => "The samples give no ratio.".to_owned(),
        };
        if let Some(out) = out {
            let samples = (&our_values[..], &base_values[..]);
            self.keep(out, answer, change, samples, machine)?;
        }
        Ok(row)
    }

    fn keep(
        &self,
        out: &Path,
        answer: Answer,
        change: Option<Change>,
        (ours, base): (&[f64], &[f64]),
        machine: &Machine,
    ) -> Result<(), String> {
        let kept = Comparison {
            budget: self.id,
            on: self.place,
            answer,
            margin: self.budget.margin,
            change,
            ours,
            base,
            machine,
        };
        let line = serde_json::to_string(&kept).expect("comparisons always serialize");
        report::append(out, &format!("{line}\n"))
    }
}

type Taken = Result<crate::measure::Samples, String>;

fn percent(share: f64) -> String {
    format!("{:+.1}%", share * 100.0)
}

/// A change for a person, such as `+2.1% (-0.8% to +4.9%) from 81 ms`.
fn against(change: Change, base: &str) -> String {
    let range = match change.range {
        Some((low, high)) => format!("{} to {}", percent(low - 1.0), percent(high - 1.0)),
        None => "too few samples for a range".to_owned(),
    };
    format!("{} ({range}) from {base}", percent(change.ratio - 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_is_told_with_its_range() {
        let change = Change {
            ratio: 1.021,
            range: Some((0.992, 1.049)),
        };
        assert_eq!(
            against(change, "81 ms"),
            "+2.1% (-0.8% to +4.9%) from 81 ms"
        );
    }

    #[test]
    fn only_an_unclear_answer_is_measured_again_and_only_so_often() {
        let soon = Duration::from_secs(1);
        assert!(again(Answer::Unclear, 1, soon));
        assert!(again(Answer::Unclear, SETS - 1, soon));
        assert!(!again(Answer::Unclear, SETS, soon));
        assert!(!again(Answer::Unclear, 1, EXTRA));
        for clear in [Answer::Pass, Answer::Fail, Answer::NotJudged] {
            assert!(!again(clear, 1, soon), "{clear:?}");
        }
    }

    #[test]
    fn a_place_the_base_does_not_measure_is_new_there() {
        let budgets = "[budgets.a]\nmeasures = \"A\"\non = [\"chrome\"]\nunit = \"ms\"\ngate = \"compared\"\n\n\
                       [budgets.b]\nmeasures = \"B\"\nunit = \"ms\"\ngate = \"compared\"\n";
        let base: BudgetsConfig = toml::from_str(budgets).unwrap();
        assert!(!new(&base, "a", Some("chrome")));
        assert!(new(&base, "a", Some("firefox")));
        assert!(!new(&base, "b", None));
        assert!(new(&base, "c", None));
    }

    #[test]
    fn the_parts_of_a_comparison_share_out_all_of_it() {
        let parts: Vec<Part> = ["1/2", "2/2"].iter().map(|p| p.parse().unwrap()).collect();
        for nth in 0..9 {
            let having = parts.iter().filter(|part| part.has(nth)).count();
            assert_eq!(having, 1, "{nth}");
        }
        assert!((0..9).filter(|nth| parts[0].has(*nth)).count() < 9);
        for wrong in ["0/2", "3/2", "1/0", "1", "a/b"] {
            assert!(wrong.parse::<Part>().is_err(), "{wrong}");
        }
    }
}
