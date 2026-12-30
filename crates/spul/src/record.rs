//! `spul record`: runs another tool's browser tests, and records each browser
//! session they open.

use std::{collections::BTreeSet, process::Stdio};

use spul_browser::browser::LaunchOptions;
use spul_engine::record::Recorded;
use spul_protocol::timeline::RunOutcome;

use crate::{engine, system, BAD_REQUEST, FAIL, TOOL_ERROR};

/// Where the command finds the endpoint its sessions have to go to.
const URL: &str = "SPUL_WEBDRIVER_URL";

/// Runs `command` and gives its exit code, or Spul's own when Spul could not
/// record it.
pub(crate) async fn record(command: &[String]) -> u8 {
    let Some((program, args)) = command.split_first() else {
        return BAD_REQUEST;
    };
    let engine = match engine() {
        Ok(engine) => engine,
        Err(e) => return failed(&e),
    };
    let options = match LaunchOptions::find().await {
        Ok(options) => options,
        Err(e) => return failed(&e.to_string()),
    };
    let recording = match engine.record(options).await {
        Ok(recording) => recording,
        Err(e) => return failed(&e.to_string()),
    };
    // Listened for from before the command starts until all has ended.
    let mut signals = system::Signals::new();
    let mut command = tokio::process::Command::new(system::program(program));
    command
        .args(args)
        .env(URL, format!("http://{}", recording.local_addr()))
        .stdin(Stdio::null())
        .kill_on_drop(true);
    system::start_to_be_ended(&mut command);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            eprintln!("spul: cannot start {program}: {e}");
            return BAD_REQUEST;
        }
    };
    let mut stops = 0;
    let (mut code, outcome) = tokio::select! {
        ended = child.wait() => match ended {
            Ok(status) if status.success() => (0, RunOutcome::Pass),
            Ok(status) => (system::exit_code(status).unwrap_or(FAIL), RunOutcome::Fail),
            Err(e) => (failed(&e.to_string()), RunOutcome::ToolError),
        },
        code = signals.next() => {
            stops += 1;
            // A second time, it is not given the time to stop by itself.
            let again = async {
                signals.next().await;
                stops += 1;
            };
            system::end(&mut child, again).await;
            (code, RunOutcome::ToolError)
        }
    };
    let finishing = recording.finish(outcome);
    tokio::pin!(finishing);
    let recorded = loop {
        tokio::select! {
            recorded = &mut finishing => break recorded,
            stopped = signals.next() => {
                stops += 1;
                code = stopped;
                // Ending the browsers takes a moment. A third time, nobody
                // wants to wait for that either.
                if stops > 2 {
                    std::process::exit(i32::from(code));
                }
            }
        }
    };
    say(program, &recorded, outcome);
    if code == 0 && (recorded.runs.is_empty() || !recorded.errors.is_empty()) {
        return TOOL_ERROR;
    }
    code
}

/// Tells what was recorded, and what was not.
fn say(program: &str, recorded: &Recorded, outcome: RunOutcome) {
    for error in &recorded.errors {
        eprintln!("spul: the recording is not complete: {error}");
    }
    // A client asks again and again for what it is refused.
    let refused: BTreeSet<&String> = recorded.refused.iter().collect();
    for why in refused {
        eprintln!("spul: a browser session could not start: {why}");
    }
    for run in &recorded.runs {
        println!("recorded {run}");
    }
    match recorded.runs.len() {
        0 if outcome == RunOutcome::ToolError
            || !recorded.refused.is_empty()
            || !recorded.errors.is_empty() => {}
        0 => eprintln!(
            "spul: recorded nothing: {program} opened no browser session at the address in \
             {URL}. Have its settings use that address: \
             https://github.com/AutomatedTester/spul/blob/trunk/docs/adopting.md"
        ),
        n => {
            if n > 1 && outcome == RunOutcome::Fail {
                println!(
                    "{program} failed, so all {n} runs say so: Spul cannot tell which of them failed"
                );
            }
            println!("see them with: spul view");
        }
    }
}

fn failed(why: &str) -> u8 {
    eprintln!("spul: {why}");
    TOOL_ERROR
}
