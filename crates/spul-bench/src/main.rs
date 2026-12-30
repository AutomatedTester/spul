//! `spul-bench`: measures Spul against its budgets.
//!
//! Exit codes: 0 every number was measured and no budget that blocks was
//! broken, 1 one was, 2 the request was wrong, 3 a number could not be
//! measured. `compare` and `nightly` give 3 only for a budget that blocks.

use std::{path::PathBuf, process::ExitCode};

use clap::{Parser, Subcommand};
use spul_bench::{
    checkout, ci_job, compare, machine,
    measure::{Dirs, Kept, Measure},
    nightly, report,
    spul::Spul,
    turns::Turns,
    Run,
};
use spul_protocol::performance::BudgetResult;

#[cfg_attr(windows, path = "signals_windows.rs")]
#[cfg_attr(not(windows), path = "signals_unix.rs")]
mod signals;

use signals::Signals;

const BAD_REQUEST: u8 = 2;

#[derive(Parser)]
#[command(
    name = "spul-bench",
    about = "Measures how fast Spul is, for the budgets it keeps to"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Measure budgets and print each number with its spread.
    Measure(MeasureArgs),
    /// Judge a pull request against its base, both measured here in turn.
    Compare(compare::Args),
    /// Judge what a night's measuring on trunk found against the limits.
    Nightly(nightly::Args),
    /// Read how long the slowest job of a CI run took.
    CiJob(ci_job::Args),
}

#[derive(clap::Args)]
struct MeasureArgs {
    /// Budget ids from budgets.toml. Empty means every one.
    budgets: Vec<String>,
    /// Only on these places, comma-separated, such as chrome. Budgets
    /// that open no app are then left out.
    #[arg(long, value_delimiter = ',')]
    on: Option<Vec<String>>,
    /// Only the budgets that open no app.
    #[arg(long, conflicts_with = "on")]
    no_app: bool,
    /// How many samples to take of each number, instead of its usual.
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
    samples: Option<u32>,
    /// Also add each result to this file, a line of JSON each.
    #[arg(long, value_name = "FILE")]
    out: Option<PathBuf>,
    /// When the run that measures started, such as 2026-12-24T03:00:00Z, for
    /// results taken in several jobs. Default: now.
    #[arg(long, value_name = "TIME")]
    at: Option<String>,
    /// The Spul checkout whose budgets, measurements and samples to use.
    #[arg(long, default_value = ".")]
    repo: PathBuf,
    /// The Spul checkout to measure, such as one of an earlier commit.
    /// Default: --repo's.
    #[arg(long, value_name = "DIR")]
    of: Option<PathBuf>,
    /// The spul to measure, a release build of that checkout. Default:
    /// its target/release/spul.
    #[arg(long, value_name = "FILE")]
    spul: Option<PathBuf>,
}

async fn run(command: Command) -> Result<u8, String> {
    match command {
        Command::Measure(args) => measure(args).await,
        Command::Compare(args) => compare::run(args).await,
        Command::Nightly(args) => nightly::run(args),
        Command::CiJob(args) => ci_job::run(args).await,
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let mut signals = Signals::new();
    // Dropping the work puts an edited file back and stops the daemon.
    let code = tokio::select! {
        done = run(Cli::parse().command) => done.unwrap_or_else(|e| {
            eprintln!("spul-bench: {e}");
            BAD_REQUEST
        }),
        code = signals.next() => code,
    };
    ExitCode::from(code)
}

async fn measure(args: MeasureArgs) -> Result<u8, String> {
    let ours = checkout::dir(&args.repo)?;
    let tested = args
        .of
        .as_deref()
        .map_or_else(|| Ok(ours.clone()), checkout::dir)?;
    let dirs = Dirs {
        ours: &ours,
        tested: &tested,
    };
    let binary = checkout::release_build(args.spul, &tested)?;
    let (config, measures) = spul_bench::read(&ours)?;
    let ids = args.budgets;
    spul_bench::known(&config, &ids)?;
    let run = Run {
        commit: checkout::commit(&tested).await?,
        measured_at: spul_bench::now(args.at)?,
        machine: machine::here()?,
    };
    let mut kept = Kept::default();
    let mut code = report::PASSED;
    let mut measured_any = false;
    for (id, budget) in &config.budgets {
        let how = &measures[id];
        let asked = match ids.is_empty() {
            true => !matches!(how, Measure::Ci {}),
            false => ids.contains(id),
        };
        if !asked {
            continue;
        }
        for place in spul_bench::places(budget, args.on.as_deref(), args.no_app) {
            measured_any = true;
            let label = report::label(id, place.as_deref());
            let spul = Spul {
                binary: binary.clone(),
                checkout: tested.clone(),
                browser: place,
            };
            let n = args.samples.unwrap_or_else(|| how.usual_samples());
            let measured = how
                .take(&spul, dirs, &mut kept, budget.unit, n, &Turns::default())
                .await
                .and_then(|samples| spul_bench::result(id, budget, &samples, &run));
            match measured {
                Ok(result) => {
                    let limit = budget.limit_on(spul.browser.as_deref());
                    println!("{label:<40} {}", line(&result, limit));
                    if let Some(out) = &args.out {
                        spul_bench::keep(out, &result)?;
                    }
                }
                Err(e) => {
                    println!("{label:<40} tool_error: {e}");
                    code = report::TOOL_ERROR;
                }
            }
        }
    }
    if !measured_any {
        return Err("no budget that was asked for is measured there".to_owned());
    }
    Ok(code)
}

/// A result for a person: its value, spread and samples, and its limit.
fn line(result: &BudgetResult, limit: Option<f64>) -> String {
    let show = |n: f64| report::show(n, result.unit);
    let limit = limit.map_or("no limit yet".to_owned(), |l| format!("limit {}", show(l)));
    format!(
        "{} ({} to {}, {} samples, {limit})",
        show(result.value),
        show(result.spread.p25),
        show(result.spread.p75),
        result.samples
    )
}
