//! Measures how fast Spul is, for the budgets in `budgets.toml`
//! (spec/performance.md). It drives a built `spul` as any client does, so it
//! can measure one built from another commit.

pub mod checkout;
pub mod ci_job;
pub mod compare;
pub mod machine;
pub mod measure;
pub mod nightly;
pub mod report;
pub mod samples;
pub mod spul;
pub mod stats;
#[cfg_attr(windows, path = "system_windows.rs")]
#[cfg_attr(not(windows), path = "system_unix.rs")]
mod system;
pub mod turns;
pub mod verdict;

use std::{collections::BTreeMap, path::Path, time::SystemTime};

use measure::{Measure, Samples};
use spul_protocol::performance::{Budget, BudgetResult, BudgetsConfig, Gate, Machine};

/// Which commit was measured, when and on what: the same for every result of
/// a run.
#[derive(Debug, Clone)]
pub struct Run {
    pub commit: String,
    pub measured_at: String,
    pub machine: Machine,
}

/// Reads `budgets.toml` and `measures.toml`, refusing any that has a budget
/// nothing measures or a measurement for no budget.
pub fn read(repo: &Path) -> Result<(BudgetsConfig, BTreeMap<String, Measure>), String> {
    let text = std::fs::read_to_string(repo.join("budgets.toml"))
        .map_err(|e| format!("cannot read budgets.toml: {e}"))?;
    let config: BudgetsConfig = toml::from_str(&text).map_err(|e| format!("budgets.toml: {e}"))?;
    let measures = measure::read(repo)?;
    let mut problems = config.problems();
    for (id, budget) in &config.budgets {
        if budget.gate == Gate::Compared && budget.blocks() && budget.margin.is_none() {
            problems.push(format!(
                "budgets.{id}: one that is compared and blocks needs a margin"
            ));
        }
    }
    for id in config
        .budgets
        .keys()
        .filter(|id| !measures.contains_key(*id))
    {
        problems.push(format!(
            "budgets.{id}: {} does not say how to measure it",
            measure::MEASURES
        ));
    }
    for id in measures
        .keys()
        .filter(|id| !config.budgets.contains_key(*id))
    {
        problems.push(format!("{}: {id} has no budget", measure::MEASURES));
    }
    if problems.is_empty() {
        Ok((config, measures))
    } else {
        Err(problems.join("\n"))
    }
}

/// Refuses an id that is no budget's.
pub fn known(config: &BudgetsConfig, ids: &[String]) -> Result<(), String> {
    match ids.iter().find(|id| !config.budgets.contains_key(*id)) {
        Some(unknown) => {
            let known: Vec<&str> = config.budgets.keys().map(String::as_str).collect();
            Err(format!(
                "no budget is named {unknown}; there are {}",
                known.join(", ")
            ))
        }
        None => Ok(()),
    }
}

/// The places to measure `budget` in, `None` being no app's: all of them, or
/// only those in `on`, or none but the last with `no_app`.
pub fn places(budget: &Budget, on: Option<&[String]>, no_app: bool) -> Vec<Option<String>> {
    match (&budget.on, on) {
        (Some(_), _) if no_app => vec![],
        (Some(places), only) => places
            .iter()
            .filter(|place| only.map_or(true, |only| only.contains(place)))
            .cloned()
            .map(Some)
            .collect(),
        (None, None) => vec![None],
        (None, Some(_)) => vec![],
    }
}

/// The time a run started, as a result gives it: the one `given`, or now.
pub fn now(given: Option<String>) -> Result<String, String> {
    if let Some(time) = given {
        return match ci_job::seconds(&time) {
            Some(_) => Ok(time),
            None => Err(format!("{time} is not a time such as 2026-12-24T03:00:00Z")),
        };
    }
    let since = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(|e| format!("this machine's clock is wrong: {e}"))?;
    Ok(ci_job::written(since.as_secs() as i64))
}

/// Adds a result to the file at `out`, a line of JSON.
pub fn keep(out: &Path, result: &BudgetResult) -> Result<(), String> {
    let line = serde_json::to_string(result).expect("results always serialize");
    report::append(out, &format!("{line}\n"))
}

/// The result `samples` of `budget` come to. An exact number whose samples
/// differ is an error of the measurement.
pub fn result(
    id: &str,
    budget: &Budget,
    samples: &Samples,
    run: &Run,
) -> Result<BudgetResult, String> {
    let values = &samples.values;
    if values.is_empty() {
        return Err("no samples were taken".to_owned());
    }
    if budget.gate == Gate::Exact && values.iter().any(|v| *v != values[0]) {
        return Err(format!(
            "an exact number differed from sample to sample: {values:?}"
        ));
    }
    let result_on = samples.platform.is_some();
    if result_on != budget.on.is_some() {
        return Err("on in budgets.toml and where it was measured differ".to_owned());
    }
    let (value, spread) = stats::summary(values);
    Ok(BudgetResult {
        budget: id.to_owned(),
        value,
        unit: budget.unit,
        samples: values.len() as u32,
        spread,
        commit: run.commit.clone(),
        measured_at: run.measured_at.clone(),
        machine: run.machine.clone(),
        platform: samples.platform.clone(),
    })
}
