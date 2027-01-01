//! Measuring a built `spul`, as CI and people do.

use std::path::{Path, PathBuf};

use spul_bench::{
    checkout, machine,
    measure::{Dirs, Kept, Measure, Samples},
    result,
    spul::Spul,
    turns::Turns,
    Run,
};
use spul_protocol::{
    performance::{Budget, BudgetResult, Unit},
    protocol::{Platform, PlatformName},
    validate::{errors, Schema},
};

fn repo() -> PathBuf {
    checkout::dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

/// The binary SPUL_BIN names; none, and the test is skipped, when nothing
/// does. CI always names one.
fn spul(browser: Option<String>) -> Option<Spul> {
    match std::env::var_os("SPUL_BIN") {
        Some(binary) => Some(Spul {
            binary: binary.into(),
            checkout: repo(),
            browser,
        }),
        None => {
            assert!(
                std::env::var_os("SPUL_REQUIRE_BROWSER").is_none(),
                "SPUL_BIN is not set"
            );
            eprintln!("skipped: SPUL_BIN names no spul to measure");
            None
        }
    }
}

fn browser() -> String {
    std::env::var("SPUL_BROWSER").unwrap_or_else(|_| "chrome".into())
}

/// Whether there is a browser to measure on. CI always has one.
fn has_browser() -> bool {
    let named = |variable| std::env::var_os(variable).is_some();
    let needs: &[&str] = match browser().as_str() {
        "firefox" => &["SPUL_FIREFOX"],
        _ => &["SPUL_CHROMEDRIVER", "SPUL_CHROME"],
    };
    let has = named("SPUL_REQUIRE_BROWSER") || needs.iter().all(|variable| named(variable));
    if !has {
        eprintln!("skipped: {} not set", needs.join(" and "));
    }
    has
}

fn budget(id: &str) -> Budget {
    let (config, _) = spul_bench::read(&repo()).unwrap();
    config.budgets[id].clone()
}

fn of(id: &str, samples: &Samples) -> Result<BudgetResult, String> {
    let run = Run {
        commit: "ab".repeat(20),
        measured_at: "2026-12-24T03:00:00Z".into(),
        machine: machine::here().unwrap(),
    };
    result(id, &budget(id), samples, &run)
}

/// Takes three samples of budget `id` and gives its result, which has to be
/// one the spec allows.
async fn measured(id: &str, spul: &Spul) -> BudgetResult {
    let (_, measures) = spul_bench::read(&repo()).unwrap();
    let repo = repo();
    let dirs = Dirs {
        ours: &repo,
        tested: &repo,
    };
    let samples = measures[id]
        .take(
            spul,
            dirs,
            &mut Kept::default(),
            budget(id).unit,
            3,
            &Turns::default(),
        )
        .await
        .unwrap();
    let result = of(id, &samples).unwrap();
    let problems = errors(
        Schema::Performance,
        "Result",
        &serde_json::to_value(&result).unwrap(),
    );
    assert!(problems.is_empty(), "{problems:?}");
    result
}

#[tokio::test]
async fn an_edit_in_a_sample_project_is_timed_to_its_result() {
    let Some(spul) = spul(None) else { return };
    let mut samples = vec!["edit-to-npm-result"];
    if has_bundler() {
        samples.push("edit-to-ruby-result");
    }
    for id in samples {
        let result = measured(id, &spul).await;
        assert_eq!((result.unit, result.samples), (Unit::Ms, 3), "{id}");
        assert!(result.value > 0.0, "{id}");
    }
}

/// Whether there is a Ruby that can install a project's gems. CI always has
/// one.
fn has_bundler() -> bool {
    let mut bundle = std::process::Command::new("ruby");
    let has = std::env::var_os("SPUL_REQUIRE_BROWSER").is_some()
        || bundle
            .args(["-S", "bundle", "--version"])
            .output()
            .is_ok_and(|ran| ran.status.success());
    if !has {
        eprintln!("skipped: the Ruby sample, as there is no Bundler");
    }
    has
}

/// A suite's count is the same each time, and is not lost when the suite
/// starts a daemon of its own.
#[tokio::test]
async fn a_suite_counts_the_browsers_its_own_daemons_start() {
    if !has_browser() {
        return;
    }
    let Some(spul) = spul(Some(browser())) else {
        return;
    };
    let result = measured("component-suite-browser-starts", &spul).await;
    assert!(result.value >= 1.0, "{result:?}");
}

#[tokio::test]
async fn a_tap_makes_the_same_round_trips_every_time() {
    if !has_browser() {
        return;
    }
    let Some(spul) = spul(Some(browser())) else {
        return;
    };
    let result = measured("tap-round-trips", &spul).await;
    assert!(result.value >= 1.0, "{result:?}");
    assert_eq!(result.on(), Some(browser().as_str()));
}

/// A tap or a session is timed both with nothing before it and straight after
/// another.
#[tokio::test]
async fn a_tap_and_a_session_are_timed_alone_and_in_a_row() {
    if !has_browser() {
        return;
    }
    let Some(spul) = spul(Some(browser())) else {
        return;
    };
    for id in [
        "tap-to-settled",
        "taps-in-a-row",
        "session-start",
        "session-start-after-pause",
    ] {
        let result = measured(id, &spul).await;
        assert_eq!((result.unit, result.samples), (Unit::Ms, 3), "{id}");
        assert!(result.value > 0.0, "{result:?}");
    }
}

/// An edit is found again in the file it changes, or a change to that file
/// would only show the next time someone measures.
#[test]
fn every_edit_still_fits_its_file() {
    let (_, measures) = spul_bench::read(&repo()).unwrap();
    for (id, measure) in measures {
        if let Measure::Edit {
            sample, file, find, ..
        } = measure
        {
            let project = match sample {
                Some(name) => repo().join("crates/spul-bench/samples").join(name),
                None => repo(),
            };
            let text = std::fs::read_to_string(project.join(&file)).unwrap();
            assert_eq!(text.matches(&find).count(), 1, "{id}: {find:?} in {file:?}");
        }
    }
}

#[test]
fn a_place_no_budget_is_measured_is_refused() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_spul-bench"))
        .args([
            "measure",
            "--on",
            "crome",
            "--spul",
            env!("CARGO_BIN_EXE_spul-bench"),
        ])
        .current_dir(repo())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("no budget"),
        "{out:?}"
    );
}

#[test]
fn an_exact_number_that_varies_is_an_error() {
    let samples = |values: &[f64]| Samples {
        values: values.to_vec(),
        platform: Some(Platform {
            name: PlatformName::Web,
            browser: Some("chrome".into()),
            version: None,
            form: None,
        }),
    };
    assert!(of("component-suite-round-trips", &samples(&[7.0, 7.0])).is_ok());
    let error = of("component-suite-round-trips", &samples(&[7.0, 8.0])).unwrap_err();
    assert!(error.contains("differed"), "{error}");
}

#[test]
fn a_budget_nothing_measures_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let measures = dir.path().join(spul_bench::measure::MEASURES);
    std::fs::create_dir_all(measures.parent().unwrap()).unwrap();
    std::fs::write(measures, "[other]\nkind = \"tap\"\n").unwrap();
    std::fs::write(
        dir.path().join("budgets.toml"),
        "[budgets.mine]\nmeasures = \"It\"\nunit = \"count\"\ngate = \"exact\"\n",
    )
    .unwrap();
    let error = spul_bench::read(dir.path()).unwrap_err();
    assert!(
        error.contains("budgets.mine") && error.contains("other has no budget"),
        "{error}"
    );
}
