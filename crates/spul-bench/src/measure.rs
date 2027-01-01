//! Measuring: `measures.toml` says how, and each kind of measurement here
//! takes the samples.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use serde::Deserialize;
use serde_json::{json, Value};
use spul_protocol::{
    performance::Unit,
    protocol::{ItemOutcome, Method, Outcome, Platform, PlatformName, RunResult},
};

use tempfile::TempDir;

use crate::{
    samples::{self, Edit},
    spul::{Daemon, Spul},
    system,
    turns::Turns,
};

/// Where a repository keeps how its budgets are measured.
pub const MEASURES: &str = "crates/spul-bench/measures.toml";

/// How one budget is measured: an entry of `measures.toml`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Measure {
    Session {
        /// Leaves the browser idle for a second before each, as a person or an
        /// agent does; otherwise each starts straight after the last, as a
        /// suite's do.
        #[serde(default)]
        after_a_pause: bool,
    },
    Tap {
        /// Taps with nothing between them, as a test suite does; otherwise each
        /// is on its own, as an agent's is.
        #[serde(default)]
        in_a_row: bool,
    },
    Suite {
        /// The filter for the tests to run.
        tests: String,
        reads: Asked,
    },
    Reset {
        /// A test's name, whose world picks the slice.
        test: String,
        /// A request that leaves something for the reset to undo.
        service: String,
        /// Its method and path.
        request: [String; 2],
        #[serde(default)]
        needs: Vec<String>,
    },
    Memory {
        /// A test's name, whose world picks the slice.
        test: String,
        /// The page to open.
        url: String,
        #[serde(default)]
        needs: Vec<String>,
    },
    Edit {
        /// The sample project; this repository when absent.
        sample: Option<String>,
        file: PathBuf,
        find: String,
        replace: String,
        /// The filter for the tests the edit affects.
        tests: String,
        /// Targets of the checkout under test to build first.
        #[serde(default)]
        needs: Vec<String>,
    },
    Idle {
        packages: u32,
        /// Tests in each package.
        tests: u32,
        /// Source modules in each package.
        modules: u32,
    },
    Size {
        files: Vec<PathBuf>,
    },
    /// Read from a CI run by `spul-bench ci-job`, so nothing here takes it.
    Ci {},
}

/// What a suite can ask of the browser, as the timings file names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Asked {
    BrowserStarts,
    RoundTrips,
}

impl Asked {
    fn key(self) -> &'static str {
        match self {
            Asked::BrowserStarts => "browser_starts",
            Asked::RoundTrips => "round_trips",
        }
    }
}

/// What was made ready for a measurement and serves the next that needs it:
/// a comparison takes each several times. The projects it holds are removed with
/// it.
#[derive(Default)]
pub struct Kept {
    /// Targets built, by the binary that built them.
    built: BTreeSet<(PathBuf, String)>,
    /// Generated repositories whose tests have all passed, by the binary that
    /// ran them and their size.
    large: BTreeMap<(PathBuf, [u32; 3]), TempDir>,
    /// Copies of sample projects, built, by the binary that built them and the
    /// sample's name.
    samples: BTreeMap<(PathBuf, String), TempDir>,
}

/// The Spul checkouts a measurement reads, which are one unless a commit is
/// compared with another.
#[derive(Debug, Clone, Copy)]
pub struct Dirs<'a> {
    /// The one that says what to measure: the budgets, the measurements and the
    /// sample projects. Both commits do the same work.
    pub ours: &'a Path,
    /// The one being measured, that the binary was built from. Its tests run in
    /// it, so their runs are recorded in its timelines.
    pub tested: &'a Path,
}

/// The most one number may take to measure, so that one that hangs does not
/// keep the others from being measured.
const CEILING: Duration = Duration::from_secs(5 * 60);

/// Samples of one number, and where the app ran if one did.
#[derive(Debug)]
pub struct Samples {
    pub values: Vec<f64>,
    pub platform: Option<Platform>,
}

/// Reads `measures.toml`: each budget's measurement by its id.
pub fn read(repo: &Path) -> Result<BTreeMap<String, Measure>, String> {
    let text = std::fs::read_to_string(repo.join(MEASURES))
        .map_err(|e| format!("cannot read {MEASURES}: {e}"))?;
    toml::from_str(&text).map_err(|e| format!("{MEASURES}: {e}"))
}

impl Measure {
    /// How many samples to take when nobody says.
    pub fn usual_samples(&self) -> u32 {
        match self {
            Measure::Session { .. } | Measure::Tap { .. } => 20,
            Measure::Edit { .. } | Measure::Idle { .. } | Measure::Reset { .. } => 10,
            Measure::Memory { .. } => 5,
            Measure::Suite { .. } => 2,
            Measure::Size { .. } | Measure::Ci {} => 1,
        }
    }

    /// Takes `n` samples in `unit` with `spul`, setting up and taking each
    /// sample in a turn of its own.
    pub async fn take(
        &self,
        spul: &Spul,
        dirs: Dirs<'_>,
        kept: &mut Kept,
        unit: Unit,
        n: u32,
        turns: &Turns,
    ) -> Result<Samples, String> {
        let platform = {
            let _turn = turns.next().await;
            platform(spul).await?
        };
        // Cutting it off stops its daemon and puts an edited file back.
        let values = tokio::select! {
            values = self.values(spul, dirs, kept, unit, n, turns) => values?,
            () = turns.spent(CEILING) => {
                return Err(format!("it took over {} minutes", CEILING.as_secs() / 60));
            }
        };
        Ok(Samples { values, platform })
    }

    async fn values(
        &self,
        spul: &Spul,
        dirs: Dirs<'_>,
        kept: &mut Kept,
        unit: Unit,
        n: u32,
        turns: &Turns,
    ) -> Result<Vec<f64>, String> {
        let Dirs { ours, tested } = dirs;
        match (self, unit) {
            (Measure::Session { after_a_pause }, Unit::Ms) => {
                session(spul, ours, *after_a_pause, n, turns).await
            }
            (Measure::Tap { in_a_row }, Unit::Ms) => tap(spul, ours, *in_a_row, n, turns).await,
            (Measure::Tap { in_a_row: false }, Unit::Count) => {
                tap_trips(spul, ours, n, turns).await
            }
            (
                Measure::Edit {
                    sample,
                    file,
                    find,
                    replace,
                    tests,
                    needs,
                },
                Unit::Ms,
            ) => {
                let turn = turns.next().await;
                build(spul, tested, kept, needs).await?;
                let project = match sample {
                    Some(name) => {
                        let key = (spul.binary.clone(), name.clone());
                        if !kept.samples.contains_key(&key) {
                            let copy = samples::copy(ours, name)?;
                            built(spul, copy.path(), &[]).await?;
                            kept.samples.insert(key.clone(), copy);
                        }
                        kept.samples[&key].path()
                    }
                    None => tested,
                };
                drop(turn);
                let edit = Edit::new(project.join(file), find, replace)?;
                edit_to_result(spul, project, edit, tests, n, turns).await
            }
            (
                Measure::Idle {
                    packages,
                    tests,
                    modules,
                },
                Unit::Ms,
            ) => {
                let turn = turns.next().await;
                let key = (spul.binary.clone(), [*packages, *tests, *modules]);
                if !kept.large.contains_key(&key) {
                    let project = samples::large(*packages, *tests, *modules)?;
                    first_run(spul, project.path(), packages * tests).await?;
                    kept.large.insert(key.clone(), project);
                }
                drop(turn);
                idle(spul, kept.large[&key].path(), n, turns).await
            }
            (Measure::Suite { tests, reads }, Unit::Count) => {
                suite(spul, tested, tests, *reads, n, turns).await
            }
            (
                Measure::Reset {
                    test,
                    service,
                    request,
                    needs,
                },
                Unit::Ms,
            ) => {
                let turn = turns.next().await;
                build(spul, tested, kept, needs).await?;
                drop(turn);
                reset(spul, tested, test, service, request, n, turns).await
            }
            (Measure::Memory { test, url, needs }, Unit::Bytes) => {
                let turn = turns.next().await;
                build(spul, tested, kept, needs).await?;
                drop(turn);
                memory(spul, tested, test, url, n, turns).await
            }
            (Measure::Size { files }, Unit::Bytes) => size(tested, files, n),
            (Measure::Ci {}, _) => Err("spul-bench ci-job takes it, from a CI run".to_owned()),
            _ => Err(format!("this measurement does not give {unit:?}")),
        }
    }
}

/// How long the browser is idle before a session that follows a pause.
const PAUSE: Duration = Duration::from_secs(1);

/// Samples taken and not kept, while the daemon and the browser warm up.
const WARM_UP: u32 = 3;

/// The same for taps: a new Firefox takes about 15 to reach its speed.
const WARM_UP_TAPS: u32 = 20;

fn ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

/// Where a session of `spul` runs its app: its browser and that browser's
/// version, which `session.new` does not say yet.
async fn platform(spul: &Spul) -> Result<Option<Platform>, String> {
    let Some(browser) = &spul.browser else {
        return Ok(None);
    };
    let variable = match browser.as_str() {
        "chrome" => "SPUL_CHROME",
        "firefox" => "SPUL_FIREFOX",
        other => return Err(format!("this spul-bench cannot measure on {other}")),
    };
    // Without it, who picks the browser is chromedriver, and it does not say.
    let binary = std::env::var_os(variable)
        .ok_or_else(|| format!("set {variable} to the {browser} to measure on"))?;
    let said = system::version_of(&binary).await?;
    let version = said
        .split_whitespace()
        .find(|word| word.starts_with(|c: char| c.is_ascii_digit()))
        .ok_or_else(|| format!("{binary:?} gave no version: {said}"))?;
    Ok(Some(Platform {
        name: PlatformName::Web,
        browser: Some(browser.clone()),
        version: Some(version.to_owned()),
        form: None,
    }))
}

/// The time to start a session. Those straight after one another take one turn
/// together, or the browser would be idle while the other side has its turn.
async fn session(
    spul: &Spul,
    repo: &Path,
    after_a_pause: bool,
    n: u32,
    turns: &Turns,
) -> Result<Vec<f64>, String> {
    let mut turn = turns.next().await;
    let project = samples::copy(repo, "small-page")?;
    let mut daemon = spul.up(project.path()).await?;
    let mut values = Vec::new();
    for i in 0..WARM_UP + n {
        if after_a_pause {
            drop(turn);
            turn = turns.next().await;
            tokio::time::sleep(PAUSE).await;
        }
        let start = Instant::now();
        let session = daemon.call(Method::SessionNew, json!({})).await?;
        let took = ms(start);
        daemon
            .call(Method::SessionEnd, json!({"session": session["session"]}))
            .await?;
        if i >= WARM_UP {
            values.push(took);
        }
    }
    drop(daemon);
    drop(turn);
    Ok(values)
}

/// The time from asking for a tap to its answer, when the page has settled.
/// Taps in a row take one turn together, or what each leaves to do would be
/// done while the other side has its turn.
async fn tap(
    spul: &Spul,
    repo: &Path,
    in_a_row: bool,
    n: u32,
    turns: &Turns,
) -> Result<Vec<f64>, String> {
    let mut turn = turns.next().await;
    let mut page = Page::open(spul, repo).await?;
    let mut values = Vec::new();
    for i in 0..WARM_UP_TAPS + n {
        if !in_a_row {
            page.finish().await?;
            drop(turn);
            turn = turns.next().await;
        }
        let start = Instant::now();
        page.tap().await?;
        if i >= WARM_UP_TAPS {
            values.push(ms(start));
        }
    }
    page.counted(WARM_UP_TAPS + n).await?;
    drop(page);
    drop(turn);
    Ok(values)
}

/// The browser round trips of a tap, those made after its answer included.
async fn tap_trips(spul: &Spul, repo: &Path, n: u32, turns: &Turns) -> Result<Vec<f64>, String> {
    let _turn = turns.next().await;
    let mut page = Page::open(spul, repo).await?;
    let mut values = Vec::new();
    for i in 0..WARM_UP + n {
        page.finish().await?;
        page.tap().await?;
        let before = page.daemon.round_trips(Method::ActPerform)?[0];
        // The first of these also finishes the tap; the second is what one costs.
        page.finish().await?;
        let after = page.daemon.round_trips(Method::TreeGet)?[1];
        page.finish().await?;
        let [from, to] = page.daemon.round_trips(Method::TreeGet)?;
        if i >= WARM_UP {
            values.push((after - before) as f64 - (to - from) as f64);
        }
    }
    page.counted(WARM_UP + n).await?;
    drop(page);
    Ok(values)
}

/// The small page, open in a session.
struct Page {
    daemon: Daemon,
    session: Value,
    /// Holds the project the daemon serves.
    _project: TempDir,
}

impl Page {
    async fn open(spul: &Spul, repo: &Path) -> Result<Self, String> {
        let project = samples::copy(repo, "small-page")?;
        let mut daemon = spul.up(project.path()).await?;
        let session = daemon.call(Method::SessionNew, json!({})).await?["session"].take();
        daemon
            .call(
                Method::AppOpen,
                json!({"session": session, "url": "http://mugs.test/"}),
            )
            .await?;
        Ok(Self {
            daemon,
            session,
            _project: project,
        })
    }

    async fn tap(&mut self) -> Result<(), String> {
        let params = json!({
            "session": self.session,
            "intent": "tap",
            "locator": {"role": "button", "name": "Add to cart"},
        });
        let reply = self.daemon.call(Method::ActPerform, params).await?;
        match reply["outcome"].as_str() {
            Some("pass") => Ok(()),
            _ => Err(format!("a tap did not pass: {reply}")),
        }
    }

    /// Waits for what an action left to do after its answer, such as its
    /// screenshot: a session's next call starts after that.
    async fn finish(&mut self) -> Result<(), String> {
        let params = json!({"session": self.session});
        self.daemon.call(Method::TreeGet, params).await.map(drop)
    }

    /// Every one of the `taps` reached the page, or the numbers are of something
    /// else.
    async fn counted(&mut self, taps: u32) -> Result<(), String> {
        let state = json!({
            "session": self.session,
            "locator": {"role": "status", "name": format!("{taps} in cart")},
            "expect": {"visible": true},
        });
        let counted = self.daemon.call(Method::AssertState, state).await?;
        match counted["outcome"].as_str() {
            Some("pass") => Ok(()),
            _ => Err(format!("the page did not count every tap: {counted}")),
        }
    }
}

/// Runs `selection` of the tests `filter` keeps. At least one has to run and
/// all have to pass, or there was nothing to measure.
async fn passes(daemon: &mut Daemon, selection: &str, filter: &str) -> Result<(), String> {
    let params = json!({"selection": selection, "filter": filter});
    let reply = daemon.call(Method::TestRun, params).await?;
    let run: RunResult = serde_json::from_value(reply)
        .map_err(|e| format!("test.run gave an unreadable result: {e}"))?;
    let ran = run.items.iter().any(|i| i.outcome == ItemOutcome::Pass);
    match run.outcome {
        Outcome::Pass if ran => Ok(()),
        _ => {
            let said: Vec<String> = run
                .items
                .iter()
                .map(|i| {
                    format!(
                        "{} {:?}: {}",
                        i.name,
                        i.outcome,
                        i.reason.as_deref().unwrap_or("")
                    )
                })
                .collect();
            Err(format!(
                "its tests did not run and pass: {}",
                said.join("; ")
            ))
        }
    }
}

async fn edit_to_result(
    spul: &Spul,
    project: &Path,
    mut edit: Edit,
    filter: &str,
    n: u32,
    turns: &Turns,
) -> Result<Vec<f64>, String> {
    let turn = turns.next().await;
    let mut daemon = spul.up(project).await?;
    let mut values = Vec::new();
    drop(turn);
    for i in 0..WARM_UP + n {
        let _turn = turns.next().await;
        edit.save()?;
        let start = Instant::now();
        passes(&mut daemon, "affected", filter).await?;
        if i >= WARM_UP {
            values.push(ms(start));
        }
    }
    let _turn = turns.next().await;
    drop(daemon);
    Ok(values)
}

/// Builds `targets` of the checkout under test, once for each binary.
async fn build(
    spul: &Spul,
    tested: &Path,
    kept: &mut Kept,
    targets: &[String],
) -> Result<(), String> {
    let key = |target: &String| (spul.binary.clone(), target.clone());
    let missing: Vec<&str> = targets
        .iter()
        .filter(|target| !kept.built.contains(&key(target)))
        .map(String::as_str)
        .collect();
    if !missing.is_empty() {
        built(spul, tested, &missing).await?;
        kept.built.extend(targets.iter().map(key));
    }
    Ok(())
}

/// Runs `spul build` in `project` for `targets`, or for all of them.
async fn built(spul: &Spul, project: &Path, targets: &[&str]) -> Result<(), String> {
    let args: Vec<&str> = std::iter::once("build")
        .chain(targets.iter().copied())
        .collect();
    run(spul, project, &args).await.map(drop)
}

/// Runs `spul` in `project` and gives the last line it prints, its summary.
async fn run(spul: &Spul, project: &Path, args: &[&str]) -> Result<String, String> {
    let out = spul
        .command(project, args)
        .output()
        .await
        .map_err(|e| format!("cannot run spul {}: {e}", args[0]))?;
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    if out.status.success() {
        Ok(said.lines().last().unwrap_or_default().to_owned())
    } else {
        let problems: Vec<&str> = said.lines().filter(|l| !l.starts_with("pass ")).collect();
        Err(format!(
            "spul {} failed: {} {}",
            args.join(" "),
            problems.join("; "),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// Runs every test of `project`, `tests` in all, so that none is left to run.
async fn first_run(spul: &Spul, project: &Path, tests: u32) -> Result<(), String> {
    let last = run(spul, project, &["test", "--affected"]).await?;
    let all = format!("{tests} passed");
    if last.contains(&all) {
        Ok(())
    } else {
        Err(format!("the first run should say {all}, not: {last}"))
    }
}

async fn idle(spul: &Spul, project: &Path, n: u32, turns: &Turns) -> Result<Vec<f64>, String> {
    let mut values = Vec::new();
    for _ in 0..n {
        let _turn = turns.next().await;
        let start = Instant::now();
        let last = run(spul, project, &["test", "--affected"]).await?;
        values.push(ms(start));
        if last.contains("passed") || !last.contains("skipped") {
            return Err(format!(
                "a run with nothing to do should skip every test, not: {last}"
            ));
        }
    }
    Ok(values)
}

/// Each sample is a daemon of its own, so that the browsers it starts are all
/// counted, and those of the daemons its tests start.
async fn suite(
    spul: &Spul,
    project: &Path,
    tests: &str,
    reads: Asked,
    n: u32,
    turns: &Turns,
) -> Result<Vec<f64>, String> {
    let mut values = Vec::new();
    for _ in 0..n {
        let _turn = turns.next().await;
        let mut daemon = spul.up(project).await?;
        passes(&mut daemon, "all", tests).await?;
        values.push(daemon.asked_in_all(reads.key()).await? as f64);
    }
    Ok(values)
}

/// All of it is one turn: the slice's services listen on the ports spul.toml
/// gives them, so two slices cannot be up at once.
async fn reset(
    spul: &Spul,
    project: &Path,
    test: &str,
    service: &str,
    request: &[String; 2],
    n: u32,
    turns: &Turns,
) -> Result<Vec<f64>, String> {
    let _turn = turns.next().await;
    let new = json!({"client": "none", "test": test});
    let mut daemon = spul.up(project).await?;
    let mut session = daemon.call(Method::SessionNew, new.clone()).await?;
    let first = answer(&mut daemon, &session, service, request).await?;
    let mut values = Vec::new();
    for i in 0..WARM_UP + n {
        let start = Instant::now();
        daemon
            .call(Method::SessionEnd, json!({"session": session["session"]}))
            .await?;
        session = daemon.call(Method::SessionNew, new.clone()).await?;
        if i >= WARM_UP {
            values.push(ms(start));
        }
        // On databases as new, the same request always gets the same answer.
        let again = answer(&mut daemon, &session, service, request).await?;
        if again != first {
            return Err(format!(
                "a reset left something behind: {again} was {first} at first"
            ));
        }
    }
    drop(daemon);
    Ok(values)
}

/// What `service` answers to `request`, which it has to accept.
async fn answer(
    daemon: &mut Daemon,
    session: &Value,
    service: &str,
    request: &[String; 2],
) -> Result<Value, String> {
    let params = json!({
        "session": session["session"],
        "service": service,
        "method": request[0],
        "path": request[1],
    });
    let mut reply = daemon.call(Method::HttpSend, params).await?;
    if !(200..300).contains(&reply["status"].as_u64().unwrap_or(0)) {
        return Err(format!("{service} did not do what was asked: {reply}"));
    }
    Ok(reply["body"].take())
}

async fn memory(
    spul: &Spul,
    project: &Path,
    test: &str,
    url: &str,
    n: u32,
    turns: &Turns,
) -> Result<Vec<f64>, String> {
    let turn = turns.next().await;
    let mut daemon = spul.up(project).await?;
    let mut values = Vec::new();
    drop(turn);
    for i in 0..WARM_UP + n {
        let _turn = turns.next().await;
        let session = daemon
            .call(Method::SessionNew, json!({"test": test}))
            .await?;
        let id = &session["session"];
        daemon
            .call(Method::AppOpen, json!({"session": id, "url": url}))
            .await?;
        if i >= WARM_UP {
            values.push(daemon.memory()? as f64);
        }
        daemon
            .call(Method::SessionEnd, json!({"session": id}))
            .await?;
    }
    let _turn = turns.next().await;
    drop(daemon);
    Ok(values)
}

/// Each of the `n` samples is the same: to read the files again says no more.
fn size(repo: &Path, files: &[PathBuf], n: u32) -> Result<Vec<f64>, String> {
    let mut bytes = 0;
    for file in files {
        bytes += std::fs::metadata(repo.join(file))
            .map_err(|e| format!("cannot read {}: {e}", file.display()))?
            .len();
    }
    Ok(vec![bytes as f64; n as usize])
}
