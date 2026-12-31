//! `spul record`: runs another tool's browser tests, and records each browser
//! session they open.

use std::{collections::BTreeSet, path::PathBuf, process::Stdio};

use tokio::{
    io::AsyncReadExt,
    net::{TcpListener, TcpStream},
};

use spul_browser::{
    browser::{BrowserKind, LaunchOptions},
    server::{Browsers, Grid},
};
use spul_engine::record::Recorded;
use spul_protocol::timeline::RunOutcome;

use crate::{engine, system, BAD_REQUEST, FAIL, TOOL_ERROR};

/// Where the command finds the endpoint its sessions have to go to.
const URL: &str = "SPUL_WEBDRIVER_URL";

/// Names the driver that a command starts by itself, as Cypress does.
const DRIVER: &str = "GECKODRIVER_PATH";
/// The name Spul goes by where it stands in for that driver.
const STAND_IN: &str = "geckodriver";

/// Runs `command`, whose browsers are on `grid` if there is one, and gives its
/// exit code, or Spul's own when Spul could not record it.
pub(crate) async fn record(grid: Option<String>, command: &[String]) -> u8 {
    let Some((program, args)) = command.split_first() else {
        return BAD_REQUEST;
    };
    let engine = match engine() {
        Ok(engine) => engine,
        Err(e) => return failed(&e),
    };
    let browsers = match grid.map(|grid| grid.parse::<Grid>()) {
        Some(Ok(grid)) => Browsers::On(grid),
        // Said here, as the address may hold a password, and the parser of the
        // command line repeats what it refuses.
        Some(Err(why)) => {
            eprintln!("spul: --grid: {why}");
            return BAD_REQUEST;
        }
        None => match LaunchOptions::find().await {
            Ok(options) => Browsers::Here(options),
            Err(e) => return failed(&e.to_string()),
        },
    };
    let firefox =
        matches!(&browsers, Browsers::Here(options) if options.browser == BrowserKind::Firefox);
    let on_a_grid = matches!(&browsers, Browsers::On(_));
    let recording = match engine.record(browsers).await {
        Ok(recording) => recording,
        Err(e) => return failed(&e.to_string()),
    };
    let stand_in = match stand_in() {
        Ok(stand_in) => stand_in,
        Err(e) => return failed(&format!("cannot stand in for geckodriver: {e}")),
    };
    // Listened for from before the command starts until all has ended.
    let mut signals = system::Signals::new();
    let mut command = tokio::process::Command::new(system::program(program));
    command
        .args(args)
        .env(URL, format!("http://{}", recording.local_addr()))
        .stdin(Stdio::null())
        .kill_on_drop(true);
    if firefox {
        let stand_in = stand_in.path().join(system::file(STAND_IN));
        command.env(DRIVER, stand_in);
    }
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
    say(program, &recorded, outcome, on_a_grid);
    if code == 0 && (recorded.runs.is_empty() || !recorded.errors.is_empty()) {
        return TOOL_ERROR;
    }
    code
}

/// A directory in which Spul is there again, by the driver's name.
fn stand_in() -> std::io::Result<tempfile::TempDir> {
    let dir = tempfile::Builder::new().prefix("spul-driver-").tempdir()?;
    system::also_at(
        &std::env::current_exe()?,
        &dir.path().join(system::file(STAND_IN)),
    )?;
    Ok(dir)
}

/// Where to pass on what a client sends to the driver that Spul stands in
/// for, if it was started as one.
pub(crate) fn stands_in() -> Option<String> {
    let name = PathBuf::from(std::env::args_os().next()?);
    if name.file_stem()? != STAND_IN {
        return None;
    }
    let url = std::env::var(URL).ok()?;
    Some(url.strip_prefix("http://")?.to_owned())
}

/// Is a geckodriver whose sessions are those of the endpoint at `endpoint`:
/// passes on all that comes to the port in its arguments, for as long as Spul
/// is there.
pub(crate) async fn pass_on(endpoint: String) -> u8 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--version" || arg == "-V") {
        println!("geckodriver {} (spul record)", env!("CARGO_PKG_VERSION"));
        return 0;
    }
    let host = value(&args, &["--host"]).unwrap_or("127.0.0.1");
    let port = value(&args, &["--port", "-p"]).unwrap_or("4444");
    let Ok(at) = port.parse::<u16>() else {
        return failed(&format!("{port} is no port"));
    };
    let listener = match TcpListener::bind((host, at)).await {
        Ok(listener) => listener,
        Err(e) => return failed(&format!("cannot listen on {host}:{port}: {e}")),
    };
    // Whoever started this may forget to stop it. Spul closes this one when
    // it ends, and sends nothing over it before.
    let Ok(mut spul) = TcpStream::connect(&endpoint).await else {
        return failed("spul record has ended");
    };
    // As geckodriver says it, for whoever waits to read it.
    println!("1\tgeckodriver\tINFO\tListening on {host}:{port}");
    let mut nothing = [0; 1];
    loop {
        let client = tokio::select! {
            _ = spul.read(&mut nothing) => return 0,
            client = listener.accept() => client,
        };
        let Ok((mut client, _)) = client else {
            continue;
        };
        let endpoint = endpoint.clone();
        tokio::spawn(async move {
            if let Ok(mut spul) = TcpStream::connect(endpoint).await {
                let _ = tokio::io::copy_bidirectional(&mut client, &mut spul).await;
            }
        });
    }
}

/// The value in `args` of an option that goes by `names`.
fn value<'a>(args: &'a [String], names: &[&str]) -> Option<&'a str> {
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let (name, value) = match arg.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (arg.as_str(), None),
        };
        if names.contains(&name) {
            return value.or_else(|| rest.next().map(String::as_str));
        }
    }
    None
}

/// Tells what was recorded, and what was not.
fn say(program: &str, recorded: &Recorded, outcome: RunOutcome, on_a_grid: bool) {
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
    let cypress = if on_a_grid {
        "without --grid"
    } else {
        "in Firefox, with SPUL_BROWSER=firefox"
    };
    match recorded.runs.len() {
        0 if outcome == RunOutcome::ToolError
            || !recorded.refused.is_empty()
            || !recorded.errors.is_empty() => {}
        0 => eprintln!(
            "spul: recorded nothing: {program} opened no browser session at the address in \
             {URL}. Have its settings use that address, or run Cypress {cypress}: \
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
