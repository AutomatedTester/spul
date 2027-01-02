//! The `spul` command. Every subcommand is a client of the daemon's
//! protocol; this binary also contains the daemon itself.
//!
//! Exit codes: 0 pass, 1 fail, 2 the request was wrong (bad arguments, an
//! unknown run), 3 Spul itself failed (a tool error, never a pass or fail;
//! a session denied a capability exits 3 too, spec/agents.md).

mod client;
mod explain;
mod first_test;
mod frameworks;
mod gaps;
mod init;
mod mcp;
mod methods;
mod record;
#[cfg(all(test, unix))]
mod skills_check;
#[cfg_attr(windows, path = "system_windows.rs")]
#[cfg_attr(not(windows), path = "system_unix.rs")]
mod system;
mod tapes;
mod timings;
mod watch;
mod window;

use std::{
    collections::BTreeSet, io::Write as _, net::SocketAddr, num::NonZeroU32, path::Path,
    process::ExitCode, sync::Arc,
};

use clap::{Args, CommandFactory, FromArgMatches, Parser, Subcommand};
use client::{Client, Failure};
use serde_json::{json, Value};
use spul_daemon::Daemon;
use spul_engine::Wired;
use spul_protocol::{
    codes::ErrorCode,
    protocol::{
        Capability, DivergeOutcome, DivergeParams, DivergeResult, Error, ErrorKind,
        GraphGapsParams, ItemOutcome, Method, Outcome, RunResult, Shard, TimelineQueryResult,
    },
    timeline::Stream,
};

const FAIL: u8 = 1;
const BAD_REQUEST: u8 = 2;
const TOOL_ERROR: u8 = 3;

#[derive(Parser)]
#[command(name = "spul", version, about = "Build and test web apps")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Start the daemon and serve the protocol until stopped.
    Up {
        /// Address to listen on. Port 0 picks a free port.
        #[arg(long, default_value = "127.0.0.1:7777")]
        listen: SocketAddr,
        /// Also serve the live view on this address, as `spul view` does.
        #[arg(long, value_name = "ADDR")]
        view: Option<SocketAddr>,
        /// Shut down once standard input closes. A program that starts Spul
        /// can stop it like this on Windows, which has no signal that asks.
        #[arg(long)]
        until_stdin_closes: bool,
        #[command(flatten)]
        limits: Limits,
        #[command(flatten)]
        window: window::Window,
    },
    /// Serve the live view of this repo's runs, including runs still going.
    View {
        /// Address to listen on. Port 0 picks a free port.
        #[arg(long, default_value = "127.0.0.1:7778")]
        listen: SocketAddr,
        /// The built live view. Default: SPUL_LIVEVIEW_DIR, else the one
        /// that came with spul, or for a spul built from source, liveview/dist
        /// in this repo, else in the checkout it was built from.
        #[arg(long, value_name = "DIR")]
        assets: Option<std::path::PathBuf>,
    },
    /// Run the browser tests you have, and record each browser session they
    /// open. The tests stay as they are. Their settings have to send
    /// WebDriver to the address in SPUL_WEBDRIVER_URL, which Spul sets for
    /// the command. Exits with the command's own code, or 3 when it passed
    /// but its recording is missing or not complete. How to set up WebdriverIO:
    /// https://github.com/AutomatedTester/spul/blob/trunk/docs/adopting.md
    Record {
        /// Open the browsers on this Selenium Grid instead of on this machine,
        /// such as http://grid.example:4444, or http://user:password@host if
        /// it has a login.
        #[arg(long, value_name = "ADDRESS")]
        grid: Option<String>,
        /// The command that runs the tests, such as `npx wdio run wdio.conf.js`.
        #[arg(required = true, last = true, value_name = "COMMAND")]
        command: Vec<String>,
    },
    /// Say what an error's code means and how to fix it. Lists the codes
    /// when none is given.
    Explain {
        /// The code, such as no-browser in error[no-browser].
        code: Option<String>,
    },
    /// Build targets with each project's own compiler.
    Build {
        /// Target ids, such as cargo:spul. Empty means every target.
        targets: Vec<String>,
        #[command(flatten)]
        daemon: DaemonArg,
    },
    /// Run tests: all of them, or the files, the names or the packages given.
    Test {
        /// Run only the tests in these test files, or in those below these
        /// directories.
        #[arg(value_name = "FILE")]
        files: Vec<std::path::PathBuf>,
        /// Run only the tests whose name contains this text. The names of
        /// its suites are part of a test's name, as in `cart > adds a mug`.
        /// A name as a run prints it picks that test, and any other with the
        /// same name.
        #[arg(long, value_name = "TEXT", value_parser = clap::builder::NonEmptyStringValueParser::new())]
        name: Option<String>,
        /// Run only the tests that failed, or that Spul could not run, when
        /// they last ran.
        #[arg(long, conflicts_with = "affected")]
        last_failed: bool,
        /// Run only tests whose dependency hash changed.
        #[arg(long)]
        affected: bool,
        /// Run only the tests of targets whose id contains this text. Commas
        /// separate several, and `!` before one leaves its targets out.
        #[arg(long)]
        filter: Option<String>,
        /// How many test files run at once, in place of the count in the
        /// project's own test script. Without either, half as many as the
        /// machine has cores. With --headed, 1.
        #[arg(long, value_name = "N")]
        workers: Option<NonZeroU32>,
        /// Run only one of several parts of the tests, so that as many
        /// machines can share them: 2/4 is the second of four.
        #[arg(long, value_name = "PART/PARTS", value_parser = parse_shard)]
        shard: Option<Shard>,
        #[command(flatten)]
        window: window::Window,
        #[command(flatten)]
        daemon: DaemonArg,
    },
    /// Build everything, then test everything. Stops if the build fails.
    Ci {
        /// Build and test only a part, so that several machines can share the work.
        /// Read as `spul test --filter`. A part that only leaves targets
        /// out, such as `!cargo:`, also runs the checks of no one target.
        #[arg(long)]
        filter: Option<String>,
        /// How many test files run at once. Read as `spul test --workers`.
        #[arg(long, value_name = "N")]
        workers: Option<NonZeroU32>,
        /// Build everything, and test only one of several parts. Read as
        /// `spul test --shard`. Each static check runs in one of them.
        #[arg(long, value_name = "PART/PARTS", value_parser = parse_shard)]
        shard: Option<Shard>,
        #[command(flatten)]
        daemon: DaemonArg,
    },
    /// Rebuild and retest what each edit affects, until stopped. Each
    /// build and test is a run the daemon records.
    Watch {
        /// How often to look for changes, in milliseconds.
        #[arg(long, value_name = "MS", default_value_t = 500, value_parser = clap::value_parser!(u64).range(1..))]
        interval: u64,
        #[command(flatten)]
        daemon: DaemonArg,
    },
    /// Print a run's timeline events, one JSON object per line.
    Query {
        /// The run id, as build, test or session.new reported it.
        run: String,
        /// Only these streams (action, tree, network, log, clock, frame).
        #[arg(long = "stream", value_parser = parse_stream)]
        streams: Vec<Stream>,
        /// First sequence number to print.
        #[arg(long)]
        from: Option<u64>,
        /// Last sequence number to print.
        #[arg(long)]
        to: Option<u64>,
        /// Byte budget for each page the daemon sends.
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
        max_bytes: Option<u64>,
        #[command(flatten)]
        daemon: DaemonArg,
    },
    /// Say where a run's time went: in commands, in calls such as sessions
    /// and actions, or in Spul itself, and what took longest. First run what
    /// is slow with SPUL_TIMINGS_FILE=<file> set, a new file each time.
    Timings {
        /// The file SPUL_TIMINGS_FILE named.
        file: std::path::PathBuf,
    },
    /// Work with the tapes that answer tests' requests in a gated world.
    Tapes {
        #[command(subcommand)]
        action: TapesCommand,
    },
    /// Compare a run with its baseline and print the first event that
    /// differs, in one line. Exits 0 when they match, 1 when they diverge.
    Diverge {
        /// The run id, as build, test or session.new reported it.
        run: String,
        /// The run to compare with. Default: the accepted baseline, the last
        /// passing run of the same test at the nearest ancestor commit, or an
        /// earlier one on changed files.
        #[arg(long)]
        baseline: Option<String>,
        /// Byte budget for the reply.
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
        max_bytes: Option<u64>,
        #[command(flatten)]
        daemon: DaemonArg,
    },
    /// Print what the change since a base commit leaves untested: the tests
    /// it reaches, new elements no test acts on, and tests a failure kept
    /// from running, each with the commands that act on it. With
    /// `--unverified`, then also changed code no test would notice breaking.
    /// Exits 0 whatever it finds.
    Gaps {
        /// The commit to compare with: a hash, branch or tag. Default: the
        /// nearest commit whose passing runs are the baseline.
        #[arg(long, value_name = "REVISION")]
        base: Option<String>,
        /// Also look for changed code no test would notice breaking: break
        /// each changed function in a copy of the repository and run its
        /// tests there. The broken code runs as you, with your environment,
        /// network and databases, so a check that keeps a test from doing
        /// harm may be what is broken. To use other services, set the
        /// variables that name them on this command or, with --daemon, on
        /// the `spul up` that started the daemon. More:
        /// https://github.com/AutomatedTester/spul/blob/trunk/docs/adopting.md
        #[arg(long)]
        unverified: bool,
        /// Byte budget for the reply.
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
        max_bytes: Option<u64>,
        #[command(flatten)]
        daemon: DaemonArg,
    },
    /// Set Spul up in this repository: how to run its web apps (spul.toml),
    /// a first test, and rules and skills for coding agents. Run it again to
    /// bring those up to date: it keeps what you changed (spec/skills.md).
    Init {
        /// Whose files to write, comma-separated. Default: agents, and
        /// claude where there is a .claude directory.
        #[arg(long, value_enum, value_name = "LIST", value_delimiter = ',')]
        agents: Option<Vec<init::Agents>>,
        /// Write nothing: say what would change, and exit 1 if anything
        /// would.
        #[arg(long)]
        check: bool,
        /// Add the tables that run the web apps found here to the spul.toml
        /// that is there. Without it they are printed. Where there is none,
        /// one is written either way.
        #[arg(long)]
        config: bool,
        /// In a project with no spul.toml yet, write no first test, and so
        /// build, open and download nothing.
        #[arg(long)]
        no_test: bool,
    },
    /// Serve MCP on stdin and stdout: one tool per protocol method, each
    /// call forwarded to the daemon (spec/agents.md). For agents. The
    /// other options are for the daemon it starts without `--daemon`.
    Mcp {
        #[command(flatten)]
        daemon: DaemonArg,
        #[command(flatten)]
        limits: Limits,
    },
    /// Serve canned, schema-valid protocol replies for building clients.
    MockServer {
        /// Address to listen on. Port 0 picks a free port.
        #[arg(long, default_value = "127.0.0.1:7777")]
        listen: SocketAddr,
    },
}

#[derive(Subcommand)]
enum TapesCommand {
    /// Send each tape's GET and HEAD requests to the real source again, in
    /// the browser SPUL_BROWSER names, and report responses whose shape
    /// drifted. The other requests are named and not sent.
    /// Exits 1 on drift.
    Check {
        /// Tape files, or directories to search for tapes/ directories.
        /// Default: the whole repository.
        paths: Vec<std::path::PathBuf>,
    },
}

/// What the daemon a command starts may do.
#[derive(Args, Default)]
struct Limits {
    /// Record each test's tape: requests no fixture or pass-through
    /// host answers go to the real network and are written to the
    /// test's tape when its session ends (spec/world.md, "Tapes").
    #[arg(long)]
    record_tapes: bool,
    /// The most any session may be granted, comma-separated
    /// (pass_through, record, real_clock, promote, fork), or `none`.
    /// Default: all. `session.new` and `session.fork` grant no more
    /// than this (spec/agents.md, "Capabilities").
    #[arg(long, value_name = "LIST", value_parser = parse_ceiling)]
    capabilities: Option<Ceiling>,
}

/// Where a daemon tells the commands it runs its ceiling, so a daemon that
/// a test script starts is held to it too.
const CAPABILITIES: &str = "SPUL_CAPABILITIES";
/// Where a recording daemon tells them it records, as `1`.
const RECORD_TAPES: &str = "SPUL_RECORD_TAPES";

impl Limits {
    /// These, held to what the daemon that ran this command allows.
    fn inherited(self) -> Result<Limits, String> {
        let above = match std::env::var_os(CAPABILITIES) {
            Some(list) => Some(
                parse_ceiling(&list.to_string_lossy())
                    .map_err(|e| format!("{CAPABILITIES}: {e}"))?,
            ),
            None => None,
        };
        Ok(Limits {
            record_tapes: self.record_tapes
                || std::env::var_os(RECORD_TAPES).is_some_and(|v| v == "1"),
            capabilities: match (self.capabilities, above) {
                (Some(Ceiling(own)), Some(Ceiling(above))) => Some(Ceiling(
                    own.into_iter().filter(|c| above.contains(c)).collect(),
                )),
                (own, above) => own.or(above),
            },
        })
    }

    /// Tells the commands this process will run. Call it before the daemon
    /// serves, so none is being started meanwhile.
    fn pass_on(&self) {
        if let Some(ceiling) = &self.capabilities {
            std::env::set_var(CAPABILITIES, ceiling.to_string());
        }
        if self.record_tapes {
            std::env::set_var(RECORD_TAPES, "1");
        }
    }
}

#[derive(Args)]
struct DaemonArg {
    /// The daemon to talk to, such as ws://127.0.0.1:7777. Without it, the
    /// command runs its own daemon for as long as it runs.
    #[arg(long, value_name = "URL", value_parser = parse_daemon_url)]
    daemon: Option<String>,
}

fn parse_daemon_url(s: &str) -> Result<String, String> {
    if s.starts_with("ws://") || s.starts_with("wss://") {
        Ok(s.to_string())
    } else {
        Err(format!(
            "expected a ws:// or wss:// URL, such as ws://127.0.0.1:7777, not {s:?}"
        ))
    }
}

/// A part of the tests, such as `2/4`.
fn parse_shard(text: &str) -> Result<Shard, String> {
    let shard = text.split_once('/').and_then(|(index, of)| {
        let (index, of) = (index.parse().ok()?, of.parse().ok()?);
        (index <= of).then_some(Shard { index, of })
    });
    shard.ok_or_else(|| "write which part, and of how many, such as 1/4 to 4/4".into())
}

fn parse_stream(s: &str) -> Result<Stream, String> {
    serde_json::from_value(Value::from(s)).map_err(|_| format!("no stream named {s:?}"))
}

/// The engine behind `spul up` and the built-in daemon, for the repository
/// the command runs in: the nearest directory up from here holding a
/// `spul.toml`, or else the current directory.
/// The engine for this repo. It keeps browsers warm between sessions, so
/// whoever starts it shuts it down before exiting (see [`stopped`]). It does
/// not when they have a window: a browser with nothing to show would stay on
/// the screen.
fn engine() -> Result<Wired, String> {
    let root = this_repo()?;
    Wired::for_repo(&root)
        .map(|engine| match window::shown() {
            true => engine,
            false => engine.keeping_browsers_warm(),
        })
        .map_err(|e| format!("cannot open {}: {e}", root.display()))
}

/// The daemon over [`engine`], held to `limits` and to those of the daemon
/// whose script runs this command, if one does; the commands it runs are
/// told both. Every daemon this binary starts is made here.
fn daemon(limits: Limits, window: window::Window) -> Result<Arc<Daemon>, Failure> {
    window.can_open().map_err(cannot_start)?;
    window.pass_on();
    let limits = limits
        .inherited()
        .map_err(|e| Failure::Rpc(Error::new(ErrorKind::InvalidParams, e)))?;
    let engine = engine().map_err(cannot_start)?;
    limits.pass_on();
    let daemon = Daemon::new(if limits.record_tapes {
        engine.recording_tapes()
    } else {
        engine
    });
    Ok(Arc::new(match limits.capabilities {
        Some(Ceiling(ceiling)) => daemon.with_ceiling(ceiling),
        None => daemon,
    }))
}

fn cannot_start(why: impl std::fmt::Display) -> Failure {
    Failure::Transport(format!("cannot start a daemon: {why}"))
}

/// Prints why no daemon started, and gives the exit code.
fn not_started(failure: Failure) -> u8 {
    eprintln!("{}", failure.report());
    failure.exit_code()
}

/// Tells the test scripts the daemon's `test.run` starts where it listens,
/// so a promoted test in them opens its session on this daemon, and what it
/// was built as, so a suite that tests Spul itself can tell whether this is
/// the one it is for. Call it before any call is served, so no command is
/// being spawned meanwhile.
fn tell_scripts(addr: SocketAddr) {
    std::env::set_var("SPUL_URL", format!("ws://{addr}"));
    match build() {
        Some(build) => std::env::set_var("SPUL_DAEMON_BUILD", build),
        // Not one it inherited: that is another daemon's.
        None => std::env::remove_var("SPUL_DAEMON_BUILD"),
    }
}

/// What this program was built as: the size of its file and when it was
/// written, in milliseconds since 1970. A copy that keeps the time (`cp -p`)
/// is the same build. `e2e/src/daemon.ts` reads another's the same way.
fn build() -> Option<String> {
    let file = std::env::current_exe().ok()?.metadata().ok()?;
    let written = file.modified().ok()?;
    let written = written.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(format!("{}-{}", file.len(), written.as_millis()))
}

/// Resolves when the process is asked to stop, by SIGTERM, SIGINT
/// (Ctrl-C) or SIGHUP (its terminal closed), with the exit code shells
/// give a process that signal ended (143, 130 or 129). On Windows those
/// are Ctrl-Break, Ctrl-C and the console window closing. The caller then
/// shuts its daemon down, closing the browsers it keeps warm, which a
/// process killed outright leaves behind. A second signal while that runs
/// exits at once. A hangup is listened for only where Spul can tell it
/// was not started ignoring hangups (as `nohup` does), so `nohup spul up`
/// keeps running when its terminal closes.
///
/// The handlers are in place when this returns, before the future is
/// first polled: a signal that comes as soon as the daemon says it is
/// listening still stops it cleanly.
fn stopped() -> impl std::future::Future<Output = u8> {
    let mut signals = system::Signals::new();
    async move {
        let code = signals.next().await;
        tokio::spawn(async move {
            let again = signals.next().await;
            std::process::exit(i32::from(again));
        });
        code
    }
}

/// Resolves once standard input has closed. What comes there is ignored.
async fn stdin_closed() {
    let (tell, closed) = tokio::sync::oneshot::channel();
    // On a thread of its own, which does not hold up an exit.
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
        let _ = tell.send(());
    });
    let _ = closed.await;
}

/// The repository the command runs in (see [`repo_root`]).
fn this_repo() -> Result<std::path::PathBuf, String> {
    let here =
        std::env::current_dir().map_err(|e| format!("cannot read the current directory: {e}"))?;
    Ok(repo_root(&here).to_path_buf())
}

/// The repository the command runs in, or the current directory.
fn here_root() -> std::path::PathBuf {
    let here = std::env::current_dir().unwrap_or_else(|_| ".".into());
    repo_root(&here).to_path_buf()
}

/// The path from the repository's root, as the protocol has it, of `file`,
/// which is from the current directory.
fn in_repository(file: &std::path::Path) -> Result<String, String> {
    let here =
        std::env::current_dir().map_err(|e| format!("cannot read the current directory: {e}"))?;
    let mut path = std::path::PathBuf::new();
    for part in here.join(file).components() {
        match part {
            std::path::Component::ParentDir => drop(path.pop()),
            std::path::Component::CurDir => {}
            part => path.push(part),
        }
    }
    if !path.exists() {
        return Err(format!("there is no {}", file.display()));
    }
    let root = repo_root(&here);
    let inside = path
        .strip_prefix(root)
        .map_err(|_| format!("{} is outside {}", file.display(), root.display()))?;
    let inside = inside.to_string_lossy().replace('\\', "/");
    Ok(if inside.is_empty() {
        ".".into()
    } else {
        inside
    })
}

/// Binds the live view for the repo at `root` and says where it is. The
/// returned future serves it.
async fn start_view(
    listen: SocketAddr,
    root: &std::path::Path,
    assets: Option<std::path::PathBuf>,
) -> Result<impl std::future::Future<Output = std::io::Result<()>>, u8> {
    let listener = tokio::net::TcpListener::bind(listen).await.map_err(|e| {
        eprintln!("spul: cannot listen on {listen}: {e}");
        TOOL_ERROR
    })?;
    let addr = listener
        .local_addr()
        .expect("bound listener has an address");
    println!("spul live view on {}", spul_engine::view::url(addr));
    let timelines = root.join("target").join("spul").join("timelines");
    let assets = assets.unwrap_or_else(|| liveview_assets(root));
    Ok(spul_engine::view::serve(listener, timelines, assets))
}

/// The built live view: `SPUL_LIVEVIEW_DIR`, or else where Spul's own files
/// are (see [`spul_engine::home`]).
fn liveview_assets(root: &std::path::Path) -> std::path::PathBuf {
    if let Some(dir) = std::env::var_os("SPUL_LIVEVIEW_DIR") {
        return dir.into();
    }
    let [first, second] = spul_engine::home::homes(root).map(|home| home.join("liveview/dist"));
    match first.is_dir() {
        true => first,
        false => second,
    }
}

/// The repository `here` belongs to: the nearest directory up with a
/// `spul.toml`, else the nearest Cargo or npm workspace root, else the
/// nearest `.git`, else `here`. Run from a subdirectory, Spul still works on
/// (and keeps its state in) the whole repository.
fn repo_root(here: &std::path::Path) -> &std::path::Path {
    let contains = |file: &std::path::Path, needle: &str| {
        std::fs::read_to_string(file).is_ok_and(|text| text.contains(needle))
    };
    let tests: [&dyn Fn(&std::path::Path) -> bool; 3] = [
        &|dir| dir.join("spul.toml").is_file(),
        &|dir| {
            contains(&dir.join("Cargo.toml"), "[workspace]")
                || contains(&dir.join("package.json"), "\"workspaces\"")
        },
        &|dir| dir.join(".git").exists(),
    ];
    tests
        .iter()
        .find_map(|found| here.ancestors().find(|dir| found(dir)))
        .unwrap_or(here)
}

/// `spul up --capabilities`: the most any session may be granted.
#[derive(Clone, Debug)]
struct Ceiling(Vec<Capability>);

impl std::fmt::Display for Ceiling {
    /// As [`parse_ceiling`] reads it.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.0.is_empty() {
            return f.write_str("none");
        }
        let names: Vec<Value> = self.0.iter().map(|c| json!(c)).collect();
        let names: Vec<&str> = names.iter().filter_map(Value::as_str).collect();
        f.write_str(&names.join(","))
    }
}

/// Capabilities by their protocol names, comma-separated, such as
/// `pass_through,record`; `none` or nothing grants none.
fn parse_ceiling(list: &str) -> Result<Ceiling, String> {
    if list.trim().is_empty() || list.trim() == "none" {
        return Ok(Ceiling(Vec::new()));
    }
    list.split(',')
        .map(|name| {
            let name = name.trim();
            serde_json::from_value(serde_json::Value::from(name)).map_err(|_| {
                format!(
                    "{name:?} is not a capability: pass_through, record, real_clock, promote, fork or none"
                )
            })
        })
        .collect::<Result<_, _>>()
        .map(Ceiling)
}

#[tokio::main]
async fn main() -> ExitCode {
    if let Some(endpoint) = record::stands_in() {
        return ExitCode::from(record::pass_on(endpoint).await);
    }
    // Browsers, services and builds must not outlive a Spul that is killed.
    system::end_all_with_this_process();
    // The commands this runs, in other directories, write to the same file.
    if let Some(file) = spul_build::timing::file() {
        if let Ok(file) = std::path::absolute(file) {
            std::env::set_var("SPUL_TIMINGS_FILE", file);
        }
    }
    // `spul <noun> <verb>` calls a protocol method (spec/agents.md); the
    // short commands (`spul test`, `spul build`) keep their meaning when
    // no verb follows.
    // Arguments that are not UTF-8 go to clap, which takes them as paths.
    let args: Option<Vec<String>> = std::env::args_os()
        .skip(1)
        .map(|a| a.into_string().ok())
        .collect();
    if let Some(args) = args {
        if let Some(method) = methods::method_of(&args) {
            return ExitCode::from(methods::command(method, &args[2..]).await);
        }
    }
    let help = format!(
        "{}\nExit codes: 0 pass, 1 fail, 2 bad request, 3 tool error (Spul itself failed).",
        methods::listing()
    );
    let matches = Cli::command().after_help(help).get_matches();
    let cli = match Cli::from_arg_matches(&matches) {
        Ok(cli) => cli,
        Err(e) => e.exit(),
    };
    let code = match cli.command {
        Command::Up {
            listen,
            view,
            until_stdin_closes,
            limits,
            window,
        } => match daemon(limits, window) {
            Ok(daemon) => {
                if let Some(addr) = view {
                    let root = here_root();
                    match start_view(addr, &root, None).await {
                        Ok(serving) => drop(tokio::spawn(async move {
                            if let Err(e) = serving.await {
                                eprintln!("spul: the live view stopped: {e}");
                            }
                        })),
                        Err(code) => return ExitCode::from(code),
                    }
                }
                // A signal is how a daemon is stopped: a clean stop, 0.
                let mut signal = Box::pin(stopped());
                let (code, signalled) = tokio::select! {
                    code = serve(listen, DAEMON, window.over(daemon.clone())) => (code, false),
                    _ = &mut signal => (0, true),
                    _ = stdin_closed(), if until_stdin_closes => (0, false),
                };
                if !signalled {
                    // Still listened for: one signal asks for the shutdown
                    // that is under way, and a second exits at once.
                    tokio::spawn(signal);
                }
                daemon.shutdown().await;
                code
            }
            Err(failure) => not_started(failure),
        },
        Command::View { listen, assets } => match start_view(listen, &here_root(), assets).await {
            Ok(serving) => match serving.await {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("spul: the live view stopped: {e}");
                    TOOL_ERROR
                }
            },
            Err(code) => code,
        },
        Command::Record { grid, command } => record::record(grid, &command).await,
        Command::Explain { code } => explain::explain(code.as_deref()),
        Command::Timings { file } => match timings::report(&file) {
            Ok(said) => {
                print!("{said}");
                0
            }
            Err(e) => {
                eprintln!("spul: {e}");
                BAD_REQUEST
            }
        },
        Command::Tapes {
            action: TapesCommand::Check { paths },
        } => tapes::check(&here_root(), paths).await,
        Command::Init {
            agents,
            check,
            config,
            no_test,
        } => {
            let root = here_root();
            let options = init::Options {
                agents,
                check,
                config,
                no_test,
            };
            match init::init(&root, options) {
                (code, None) => code,
                (_, Some(first)) => first_test(&root, first).await,
            }
        }
        Command::Mcp { daemon, limits } => {
            let (url, ours) = match daemon.daemon {
                Some(url) => {
                    // That daemon has its limits already, and would not
                    // hear of these.
                    let given = [
                        (limits.capabilities.is_some(), "--capabilities"),
                        (limits.record_tapes, "--record-tapes"),
                    ];
                    if let Some((_, option)) = given.iter().find(|(given, _)| *given) {
                        let why = format!(
                            "{option} is for the daemon spul mcp starts, and cannot be used with --daemon"
                        );
                        Cli::command()
                            .error(clap::error::ErrorKind::ArgumentConflict, why)
                            .exit();
                    }
                    (url, None)
                }
                None => match in_process(limits, window::Window::default()).await {
                    Ok((url, daemon)) => (url, Some(daemon)),
                    Err(failure) => return ExitCode::from(not_started(failure)),
                },
            };
            let code = tokio::select! {
                code = mcp::serve(url) => code,
                code = stopped() => code,
            };
            if let Some(daemon) = ours {
                daemon.shutdown().await;
            }
            code
        }
        Command::MockServer { listen } => {
            serve(
                listen,
                "spul mock server",
                Arc::new(spul_daemon::mock::Mock),
            )
            .await
        }
        Command::Build { targets, daemon } => {
            let params = if targets.is_empty() {
                json!({})
            } else {
                json!({ "targets": targets })
            };
            client_run(daemon, |mut c| async move {
                run(&mut c, "build", Method::BuildRun, params).await
            })
            .await
        }
        Command::Test {
            files,
            name,
            last_failed,
            affected,
            filter,
            workers,
            shard,
            window,
            daemon,
        } => {
            if window.headed && daemon.daemon.is_some() {
                // That daemon starts the browsers, and would not hear of it.
                Cli::command()
                    .error(
                        clap::error::ErrorKind::ArgumentConflict,
                        "--headed is for the daemon spul test starts, and cannot be used with \
                         --daemon. Start that one with spul up --headed instead",
                    )
                    .exit();
            }
            let selection = match (affected, last_failed) {
                (true, _) => "affected",
                (_, true) => "failed",
                _ => "all",
            };
            let mut params = json!({ "selection": selection });
            if !files.is_empty() {
                let files: Result<Vec<String>, String> =
                    files.iter().map(|f| in_repository(f)).collect();
                match files {
                    Ok(files) => params["files"] = json!(files),
                    Err(e) => {
                        eprintln!("spul: {e}");
                        return ExitCode::from(BAD_REQUEST);
                    }
                }
            }
            if let Some(name) = name {
                params["name"] = json!(name);
            }
            if let Some(f) = filter {
                params["filter"] = json!(f);
            }
            // A person watches one window at a time, and only that one has
            // the focus.
            let one = window.headed.then_some(NonZeroU32::MIN);
            if let Some(workers) = workers.or(one) {
                params["workers"] = json!(workers);
            }
            if let Some(shard) = shard {
                params["shard"] = json!(shard);
            }
            client_run_in(daemon, window, |mut c| async move {
                run(&mut c, "test", Method::TestRun, params).await
            })
            .await
        }
        Command::Ci {
            filter,
            workers,
            shard,
            daemon,
        } => {
            let mut build = json!({});
            let mut params = json!({"selection": "all"});
            if let Some(f) = filter {
                build["filter"] = json!(f);
                params["filter"] = json!(f);
            }
            if let Some(workers) = workers {
                params["workers"] = json!(workers);
            }
            if let Some(shard) = shard {
                params["shard"] = json!(shard);
            }
            client_run(daemon, |mut c| async move {
                let built = run(&mut c, "build", Method::BuildRun, build).await?;
                if built != 0 {
                    return Ok(built);
                }
                run(&mut c, "test", Method::TestRun, params).await
            })
            .await
        }
        Command::Watch { interval, daemon } => match this_repo() {
            Ok(root) => {
                let interval = std::time::Duration::from_millis(interval);
                client_run(daemon, |mut c| async move {
                    watch::watch(&mut c, root, interval).await
                })
                .await
            }
            Err(e) => {
                eprintln!("spul: {e}");
                TOOL_ERROR
            }
        },
        Command::Query {
            run,
            streams,
            from,
            to,
            max_bytes,
            daemon,
        } => {
            let mut params = json!({ "run": run });
            if !streams.is_empty() {
                params["streams"] = json!(streams);
            }
            if let Some(to) = to {
                params["to_seq"] = json!(to);
            }
            if let Some(m) = max_bytes {
                params["max_bytes"] = json!(m);
            }
            client_run(
                daemon,
                |mut c| async move { query(&mut c, params, from).await },
            )
            .await
        }
        Command::Diverge {
            run,
            baseline,
            max_bytes,
            daemon,
        } => {
            let params = DivergeParams {
                run,
                baseline,
                max_bytes,
            };
            client_run(daemon, |mut c| async move { diverge(&mut c, params).await }).await
        }
        Command::Gaps {
            base,
            unverified,
            max_bytes,
            daemon,
        } => {
            let params = GraphGapsParams {
                base,
                lists: None,
                max_bytes,
            };
            let url = daemon.daemon.clone();
            client_run(daemon, |mut c| async move {
                gaps::gaps(&mut c, params, unverified, url.as_deref()).await
            })
            .await
        }
    };
    ExitCode::from(code)
}

/// What `spul up` calls itself when it says where it listens.
const DAEMON: &str = "spul daemon";

async fn serve(listen: SocketAddr, what: &str, dispatch: Arc<dyn spul_daemon::Dispatch>) -> u8 {
    let listener = match tokio::net::TcpListener::bind(listen).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("spul: cannot listen on {listen}: {e}");
            return TOOL_ERROR;
        }
    };
    let addr = listener
        .local_addr()
        .expect("bound listener has an address");
    println!("{what} listening on ws://{addr}");
    if what == DAEMON {
        tell_scripts(addr);
    }
    match spul_daemon::serve(listener, spul_engine::timed::timed(dispatch)).await {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("spul: {what} stopped: {e}");
            TOOL_ERROR
        }
    }
}

/// Connects to `--daemon`, or to a daemon started in this process, and runs
/// `body` against it.
async fn client_run<F, Fut>(daemon: DaemonArg, body: F) -> u8
where
    F: FnOnce(Client) -> Fut,
    Fut: std::future::Future<Output = Result<u8, Failure>>,
{
    client_run_in(daemon, window::Window::default(), body).await
}

/// The same, where a daemon started in this process shows its browsers as
/// `window` says.
async fn client_run_in<F, Fut>(daemon: DaemonArg, window: window::Window, body: F) -> u8
where
    F: FnOnce(Client) -> Fut,
    Fut: std::future::Future<Output = Result<u8, Failure>>,
{
    let (url, ours) = match daemon.daemon {
        Some(url) => (url, None),
        None => match in_process(Limits::default(), window).await {
            Ok((url, daemon)) => (url, Some(daemon)),
            Err(failure) => return not_started(failure),
        },
    };
    let work = async {
        match Client::connect(&url).await {
            Ok(client) => body(client).await,
            Err(e) => Err(e),
        }
    };
    // A daemon of its own stops with the command, even one stopped by a
    // signal (spul watch runs until Ctrl-C).
    let result = match &ours {
        Some(_) => tokio::select! {
            result = work => result,
            code = stopped() => Ok(code),
        },
        None => work.await,
    };
    // Before the process exits: the engine closes the browsers it kept
    // warm, which a process exiting would leave behind.
    if let Some(daemon) = ours {
        daemon.shutdown().await;
    }
    result.unwrap_or_else(|failure| {
        eprintln!("{}", failure.report());
        failure.exit_code()
    })
}

/// Starts a daemon on a free local port for the life of this process.
/// Gives its URL, and the daemon to shut down before the process exits.
async fn in_process(
    limits: Limits,
    window: window::Window,
) -> Result<(String, Arc<Daemon>), Failure> {
    let daemon = daemon(limits, window)?;
    let bound = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .and_then(|listener| Ok((listener.local_addr()?, listener)));
    let (addr, listener) = bound.map_err(cannot_start)?;
    tell_scripts(addr);
    tokio::spawn(spul_daemon::serve(
        listener,
        spul_engine::timed::timed(window.over(daemon.clone())),
    ));
    Ok((format!("ws://{addr}"), daemon))
}

/// Writes the first test of a new project, from what a daemon of its own
/// sees on the app's front page. One that is stopped still leaves a test for
/// the script it wrote.
async fn first_test(root: &Path, first: first_test::FirstTest) -> u8 {
    eprintln!("spul: building the app and opening it, to write a first test");
    let limits = Limits {
        capabilities: None,
        record_tapes: false,
    };
    let mut code = 0;
    let seen = match in_process(limits, window::Window::default()).await {
        Ok((url, daemon)) => {
            let seen = tokio::select! {
                seen = first.look(&url) => seen,
                signal = stopped() => {
                    code = signal;
                    Err(Failure::Transport("it was stopped".into()))
                }
            };
            daemon.shutdown().await;
            seen
        }
        Err(failure) => Err(failure),
    };
    match first.write(root, seen.map_err(|failure| failure.report())) {
        Ok(said) => {
            // A closed pipe is not a failure.
            let _ = std::io::stdout().write_all(said.as_bytes());
            code
        }
        Err(e) => {
            eprintln!("spul: cannot write {}: {e}", first.path);
            TOOL_ERROR
        }
    }
}

/// Calls a run method, prints each item and a summary, and returns the exit
/// code for the run's outcome.
async fn run(
    client: &mut Client,
    label: &str,
    method: Method,
    params: Value,
) -> Result<u8, Failure> {
    Ok(print_run(label, &client.call_run(method, params).await?))
}

/// Prints each item of a run, a summary, and where the codes of its errors
/// are explained. Returns the exit code for the run's outcome.
fn print_run(label: &str, result: &RunResult) -> u8 {
    let mut counts = [0usize; 4];
    for item in &result.items {
        let (index, word) = match item.outcome {
            ItemOutcome::Pass => (0, "pass"),
            ItemOutcome::Fail => (1, "fail"),
            ItemOutcome::ToolError => (2, "tool_error"),
            ItemOutcome::Skipped => (3, "skipped"),
        };
        counts[index] += 1;
        match told(item.error_code.as_deref(), item.reason.as_deref()) {
            Some(told) => println!("{word:<10} {}: {told}", item.name),
            None => println!("{word:<10} {}", item.name),
        }
    }
    let parts: Vec<String> = ["passed", "failed", "could not run", "skipped"]
        .iter()
        .zip(counts)
        .filter(|(_, n)| *n > 0)
        .map(|(word, n)| format!("{n} {word}"))
        .collect();
    let detail = if parts.is_empty() {
        "no items".to_string()
    } else {
        parts.join(", ")
    };
    let (word, code) = match result.outcome {
        Outcome::Pass => ("pass", 0),
        Outcome::Fail => ("fail", FAIL),
        Outcome::ToolError => ("tool_error", TOOL_ERROR),
    };
    println!("{label} {}: {word} ({detail})", result.run);
    if let Some(told) = told(result.error_code.as_deref(), result.reason.as_deref()) {
        println!("{told}");
    }
    if result.handles.iter().flatten().next().is_some() {
        println!("  not all of it is listed: the daemon cut the rest");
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
        println!("  more: spul explain {code}");
    }
    code
}

/// Why an item or a run came out as it did, after its error's code.
fn told(code: Option<&str>, reason: Option<&str>) -> Option<String> {
    match (code, reason) {
        (Some(code), Some(reason)) => Some(format!("error[{code}]: {reason}")),
        (Some(code), None) => Some(format!("error[{code}]")),
        (None, reason) => reason.map(str::to_string),
    }
}

/// Prints the first divergence of a run from its baseline.
async fn diverge(client: &mut Client, params: DivergeParams) -> Result<u8, Failure> {
    let params = serde_json::to_value(&params).expect("params always serialize");
    let value = client.call(Method::TimelineDiverge, params).await?;
    let result: DivergeResult = serde_json::from_value(value)
        .map_err(|e| Failure::Transport(format!("daemon sent an unreadable divergence: {e}")))?;
    print_diverge(result)
}

/// Prints a divergence in one line; 0 when the runs match, 1 when not.
fn print_diverge(result: DivergeResult) -> Result<u8, Failure> {
    let first = match (result.outcome, result.first) {
        (DivergeOutcome::Same, _) => {
            println!(
                "{} matches {}: {} events, no divergence",
                result.run, result.baseline, result.aligned
            );
            return Ok(0);
        }
        (DivergeOutcome::Diverged, Some(first)) => first,
        (DivergeOutcome::Diverged, None) => {
            return Err(Failure::Transport(
                "daemon said the run diverged but not where".into(),
            ))
        }
    };
    println!(
        "{} diverged from {} after {} matching events",
        result.run, result.baseline, result.aligned
    );
    println!("{}", first.line);
    if let Some(n) = result.nondeterminism {
        let escaped = n
            .escaped
            .map_or("Spul cannot tell what escaped".to_string(), |e| {
                format!("escaped: {e}")
            });
        println!("undeclared nondeterminism: same inputs, another outcome; {escaped}");
    }
    Ok(FAIL)
}

/// Prints every event of a query, following `next_seq` page by page.
async fn query(client: &mut Client, mut params: Value, from: Option<u64>) -> Result<u8, Failure> {
    let mut from = from;
    loop {
        if let Some(f) = from {
            params["from_seq"] = json!(f);
        }
        let value = client.call(Method::TimelineQuery, params.clone()).await?;
        let page: TimelineQueryResult = serde_json::from_value(value)
            .map_err(|e| Failure::Transport(format!("daemon sent an unreadable page: {e}")))?;
        for event in &page.events {
            println!(
                "{}",
                serde_json::to_string(event).expect("events always serialize")
            );
        }
        match page.next_seq {
            Some(next) if from.map_or(true, |f| next > f) => from = Some(next),
            Some(next) => {
                return Err(Failure::Transport(format!(
                    "daemon paged backwards to seq {next}"
                )))
            }
            None => return Ok(0),
        }
    }
}
