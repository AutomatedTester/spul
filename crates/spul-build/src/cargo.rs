//! The Cargo adapter: crates and their edges from `cargo metadata`, builds
//! with `cargo build`, and tests with `cargo nextest` (JUnit) when it is
//! installed, or `cargo test` otherwise.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;
use spul_protocol::{
    protocol::{ItemDetails, ItemOutcome, RunItem},
    tool::{ToolError, ToolResult},
};

use crate::junit::{Code, Innermost};
use crate::{files, junit, one_by_one, system, BuildAdapter, Commands, Target, TargetKind, Timed};

/// Files at the workspace root that feed every crate's hash.
pub const ROOT_INPUTS: &[&str] = &[
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain.toml",
    "rust-toolchain",
    ".cargo/config.toml",
];

/// How long what cargo and rustc said is used again while no file they
/// read in the repository changes. A new compiler, or a crate in a
/// directory [`files::walk_code`] skips, is seen after that at the latest,
/// and always before a result is kept: see [`BuildAdapter::look_again`].
const KEEP: Duration = Duration::from_secs(10);

/// How tests are run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestRunner {
    /// `cargo nextest run`, read back from its JUnit report.
    Nextest,
    /// `cargo test`, read back from libtest's human output.
    Libtest,
}

/// What cargo and rustc said of the workspace.
#[derive(Debug, Clone)]
struct Facts {
    /// `cargo metadata --no-deps`.
    metadata: String,
    /// `rustc -vV`.
    rustc: String,
}

/// [`Facts`], when they were asked for, and of what.
#[derive(Debug)]
struct Said {
    facts: Facts,
    at: Instant,
    read: Read,
}

/// What `cargo metadata` reads of a repository: the content of its
/// manifests, configs and toolchain files, and where its Rust sources are,
/// as a crate's targets can come from their places alone.
#[derive(Debug, PartialEq, Eq)]
struct Read {
    contents: BTreeMap<PathBuf, Vec<u8>>,
    sources: BTreeSet<PathBuf>,
}

impl Read {
    /// `None` when something could not be read: cargo says what is wrong.
    fn of(root: &Path) -> Option<Read> {
        let mut contents = BTreeMap::new();
        let mut sources = BTreeSet::new();
        for file in files::walk_code(root).ok()? {
            if file.file_name().is_some_and(|n| n == "Cargo.toml") {
                contents.insert(file.clone(), std::fs::read(&file).ok()?);
            } else if file.extension().is_some_and(|e| e == "rs") {
                sources.insert(file);
            }
        }
        // Cargo and rustup take these from every directory above, too.
        let above = root.ancestors();
        let mut settings: Vec<PathBuf> = above
            .flat_map(|dir| SETTINGS.iter().map(move |name| dir.join(name)))
            .collect();
        if let Some(home) = std::env::var_os("CARGO_HOME") {
            settings.push(Path::new(&home).join("config.toml"));
        }
        for file in settings {
            if let Ok(bytes) = std::fs::read(&file) {
                contents.insert(file, bytes);
            }
        }
        Some(Read { contents, sources })
    }

    /// Whether these hold the manifests of the workspace `metadata` is of
    /// and of every crate in it.
    fn covers(&self, metadata: &str) -> bool {
        let Ok(meta) = serde_json::from_str::<Metadata>(metadata) else {
            return false;
        };
        let known = |manifest: &Path| self.contents.contains_key(manifest);
        known(&meta.workspace_root.join("Cargo.toml"))
            && meta.packages.iter().all(|p| known(&p.manifest_path))
    }
}

/// Files that settle which toolchain runs, and how.
const SETTINGS: &[&str] = &[
    "rust-toolchain.toml",
    "rust-toolchain",
    ".cargo/config.toml",
    ".cargo/config",
];

#[derive(Debug, Clone)]
pub struct Cargo {
    root: PathBuf,
    cargo: OsString,
    commands: Commands,
    runner: TestRunner,
    /// How long what cargo and rustc said is used again.
    keep: Duration,
    said: Arc<Mutex<Option<Said>>>,
    #[cfg(test)]
    env_for_test: Option<(&'static str, &'static str)>,
}

impl Cargo {
    /// An adapter for the workspace at `root`, using nextest when
    /// `cargo nextest` runs.
    pub fn new(root: impl Into<PathBuf>) -> Cargo {
        let mut cargo = Cargo::with_runner(root, TestRunner::Libtest);
        let nextest = Command::new(&cargo.cargo)
            .args(["nextest", "--version"])
            .current_dir(&cargo.root)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if nextest.is_ok_and(|s| s.success()) {
            cargo.runner = TestRunner::Nextest;
        }
        cargo
    }

    pub fn with_runner(root: impl Into<PathBuf>, runner: TestRunner) -> Cargo {
        Cargo {
            root: root.into(),
            cargo: std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()),
            commands: Commands::default(),
            runner,
            keep: KEEP,
            said: Arc::default(),
            #[cfg(test)]
            env_for_test: None,
        }
    }

    pub fn runner(&self) -> TestRunner {
        self.runner
    }
}

impl BuildAdapter for Cargo {
    fn name(&self) -> &str {
        "cargo"
    }

    fn run_among(&mut self, commands: Commands) {
        self.commands = commands;
    }

    fn look_again(&self) {
        *self.said.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    fn targets(&self) -> ToolResult<Vec<Target>> {
        let Facts { metadata, rustc } = self.facts()?;
        let mut targets = targets_from_metadata(&metadata)?;
        let stamps = [
            rustc,
            format!(
                "RUSTFLAGS={}",
                std::env::var("RUSTFLAGS").unwrap_or_default()
            ),
        ];
        for t in &mut targets {
            t.stamps.extend(stamps.iter().cloned());
        }
        Ok(targets)
    }

    fn build(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        let packages = packages(targets)?;
        if packages.is_empty() {
            return Ok(Vec::new());
        }
        let mut args: Vec<OsString> = vec!["build".into()];
        for p in &packages {
            args.extend(["-p".into(), (*p).into()]);
        }
        let out = self.run(&args)?;
        let reason = (!out.status.success()).then(|| first_error(&out.stderr));
        Ok(targets
            .iter()
            .map(|t| match &reason {
                None => item(t, ItemOutcome::Pass, None),
                Some(r) => item(t, ItemOutcome::Fail, Some(r.clone())),
            })
            .collect())
    }

    fn test(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        let packages = packages(targets)?;
        if packages.is_empty() {
            return Ok(Vec::new());
        }
        match self.runner {
            TestRunner::Nextest => self.nextest(targets, &packages),
            TestRunner::Libtest => {
                let mut items = Vec::new();
                for (target, package) in targets.iter().zip(&packages) {
                    items.extend(self.libtest(target, package)?);
                }
                Ok(items)
            }
        }
    }

    /// With nextest, every node's crates build and run in one `cargo
    /// nextest run`, so the build is shared and slow tests in one crate
    /// overlap with the rest. When that run builds nothing to report on,
    /// some crate did not compile: each node then runs on its own so the
    /// failure lands on the crate that has it.
    ///
    /// One run resolves features across every crate in it, as `cargo test
    /// --workspace` does, so a crate that leans on a feature only a sibling
    /// turns on passes here but would fail tested alone.
    fn test_nodes(&self, nodes: &[&[String]]) -> Vec<ToolResult<Vec<RunItem>>> {
        if self.runner != TestRunner::Nextest || nodes.len() < 2 {
            return nodes.iter().map(|targets| self.test(targets)).collect();
        }
        let targets: Vec<String> = nodes.iter().flat_map(|n| n.iter().cloned()).collect();
        let packages = match packages(&targets) {
            Ok(p) => p,
            Err(e) => return nodes.iter().map(|_| Err(e.clone())).collect(),
        };
        match self.nextest_report(&packages) {
            Ok(Some(items)) => split_by_node(items, nodes).into_iter().map(Ok).collect(),
            Ok(None) => nodes.iter().map(|targets| self.test(targets)).collect(),
            Err(e) => nodes.iter().map(|_| Err(e.clone())).collect(),
        }
    }

    /// Nextest's report says what each test took; a node's time is their
    /// sum, so it does not shrink when nodes run side by side.
    fn test_timed_nodes(&self, nodes: &[&[String]], hashes: &[&str]) -> Vec<Timed> {
        if self.runner != TestRunner::Nextest {
            return one_by_one(nodes, hashes, |targets, _| self.test(targets));
        }
        let ran = self.test_nodes(nodes);
        let times = self
            .report_path()
            .ok()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|xml| junit::times(&xml).ok())
            .unwrap_or_default();
        let took = sum_by_node(&times, nodes);
        ran.into_iter().zip(took).collect()
    }

    /// `cargo fmt --check`, clippy with warnings denied, and doctests,
    /// which nextest does not run, over the whole workspace.
    fn check(&self) -> ToolResult<Vec<RunItem>> {
        let checks: [(&str, &[&str]); 3] = [
            ("check: cargo fmt", &["fmt", "--all", "--check"]),
            (
                "check: cargo clippy",
                &[
                    "clippy",
                    "--workspace",
                    "--all-targets",
                    "--all-features",
                    "--",
                    "-D",
                    "warnings",
                ],
            ),
            (
                "check: cargo doctest",
                &["test", "--workspace", "--all-features", "--doc"],
            ),
        ];
        checks
            .into_iter()
            .map(|(name, args)| {
                let out = self.run(&args.iter().map(OsString::from).collect::<Vec<_>>())?;
                if out.status.success() {
                    return Ok(item(name, ItemOutcome::Pass, None));
                }
                let stderr = strip_ansi(&String::from_utf8_lossy(&out.stderr));
                Ok(if stderr.contains("no library targets found") {
                    // A workspace of binaries has no doctests to run.
                    item(name, ItemOutcome::Skipped, Some("no library".into()))
                } else if stderr.contains("no such command")
                    || stderr.contains("is not installed for the toolchain")
                {
                    // The tool is missing, not the code wrong.
                    item(name, ItemOutcome::ToolError, Some(first_error(&out.stderr)))
                } else {
                    item(name, ItemOutcome::Fail, Some(check_failure(&out)))
                })
            })
            .collect()
    }
}

/// Targets from `cargo metadata --format-version 1 --no-deps` output. An
/// edge is a dependency of any kind on another workspace member.
pub fn targets_from_metadata(json: &str) -> ToolResult<Vec<Target>> {
    let meta: Metadata = serde_json::from_str(json)
        .map_err(|e| internal(format!("unreadable cargo metadata: {e}")))?;
    let members: BTreeSet<&str> = meta.packages.iter().map(|p| p.name.as_str()).collect();
    let root_inputs: Vec<PathBuf> = ROOT_INPUTS
        .iter()
        .map(|f| meta.workspace_root.join(f))
        .filter(|p| p.is_file())
        .collect();
    meta.packages
        .iter()
        .map(|p| {
            let dir = p
                .manifest_path
                .parent()
                .ok_or_else(|| internal(format!("bad manifest path for {}", p.name)))?;
            let mut inputs = files::walk(dir, &["Cargo.toml"])?;
            inputs.extend(root_inputs.iter().cloned());
            inputs.sort();
            inputs.dedup();
            let deps: BTreeSet<String> = p
                .dependencies
                .iter()
                .filter(|d| d.path.is_some() && members.contains(d.name.as_str()))
                .filter(|d| d.name != p.name)
                .map(|d| format!("{PREFIX}{}", d.name))
                .collect();
            let binary = p.targets.iter().any(|t| t.kind.iter().any(|k| k == "bin"));
            Ok(Target {
                id: format!("{PREFIX}{}", p.name),
                kind: if binary {
                    TargetKind::Binary
                } else {
                    TargetKind::Library
                },
                inputs,
                deps: deps.into_iter().collect(),
                stamps: Vec::new(),
            })
        })
        .collect()
}

/// Run items from `cargo test` output for one package. Items are named
/// `<package>::<test>`.
pub fn parse_libtest(package: &str, stdout: &str) -> Vec<RunItem> {
    let mut items: Vec<RunItem> = Vec::new();
    let mut lines = stdout.lines().peekable();
    while let Some(line) = lines.next() {
        if let Some(rest) = line.strip_prefix("test ") {
            let Some((name, result)) = rest.rsplit_once(" ... ") else {
                continue;
            };
            let name = name.strip_suffix(" - should panic").unwrap_or(name);
            let outcome = match result.trim() {
                "ok" => ItemOutcome::Pass,
                "FAILED" => ItemOutcome::Fail,
                r if r.starts_with("ignored") => ItemOutcome::Skipped,
                _ => continue,
            };
            items.push(item(&format!("{package}::{name}"), outcome, None));
        } else if let Some(name) = line
            .strip_prefix("---- ")
            .and_then(|l| l.strip_suffix(" stdout ----"))
        {
            // The first panic in the failure's captured output.
            let mut reason = None;
            while let Some(l) = lines.peek() {
                if l.starts_with("---- ") || *l == "failures:" {
                    break;
                }
                let l = lines.next().unwrap_or_default();
                if let Some(at) = l.find("panicked at ").filter(|_| reason.is_none()) {
                    let place = l[at..].trim_end().trim_end_matches(':');
                    let msg = lines.peek().map(|m| m.trim()).unwrap_or_default();
                    reason = Some(if msg.is_empty() {
                        place.to_string()
                    } else {
                        format!("{place}: {msg}")
                    });
                }
            }
            let full = format!("{package}::{name}");
            if let Some(i) = items.iter_mut().rev().find(|i| i.name == full) {
                i.reason = reason.or_else(|| Some("failed".into()));
            }
        }
    }
    items
}

/// The arguments for one `cargo nextest run` over the given crates.
pub fn nextest_args(packages: &[&str], config: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "nextest",
        "run",
        "--no-fail-fast",
        "--no-tests=pass",
        "--all-features",
    ]
    .map(OsString::from)
    .into();
    // Layered over the repo's own nextest config rather than replacing it.
    let mut tool = OsString::from("spul:");
    tool.push(config);
    args.extend(["--tool-config-file".into(), tool]);
    args.extend(["--profile".into(), NEXTEST_PROFILE.into()]);
    for p in packages {
        args.extend(["-p".into(), (*p).into()]);
    }
    args
}

pub(crate) const PREFIX: &str = "cargo:";
const NEXTEST_PROFILE: &str = "spul";
const NEXTEST_CONFIG: &str =
    "[profile.spul]\nfail-fast = false\n\n[profile.spul.junit]\npath = \"junit.xml\"\n";

impl Cargo {
    fn run(&self, args: &[OsString]) -> ToolResult<Output> {
        let mut cmd = Command::new(&self.cargo);
        #[cfg(test)]
        if let Some((k, v)) = self.env_for_test {
            cmd.env(k, v);
        }
        // Colour codes would hide `error` at the start of a line.
        cmd.env("CARGO_TERM_COLOR", "never")
            .args(args)
            .current_dir(&self.root)
            .stdin(Stdio::null());
        crate::timing::output(&self.commands, "cargo", &mut cmd, None)
            .map_err(|e| internal(format!("cannot run cargo: {e}")))
    }

    /// What cargo and rustc say, asked again only once a file they read has
    /// changed or [`KEEP`] is up. A daemon works the graph out several
    /// times for each edit, and asking took most of that time.
    fn facts(&self) -> ToolResult<Facts> {
        // Read before asking, so that a change made meanwhile is seen next
        // time.
        let read = Read::of(&self.root);
        let lock = || self.said.lock().unwrap_or_else(|e| e.into_inner());
        if let (Some(read), Some(said)) = (&read, &*lock()) {
            if said.at.elapsed() < self.keep && said.read == *read {
                return Ok(said.facts.clone());
            }
        }
        let at = Instant::now();
        let (metadata, rustc) = std::thread::scope(|scope| {
            let rustc = scope.spawn(|| self.rustc());
            let metadata = self.metadata();
            let rustc = rustc.join();
            let rustc = rustc.unwrap_or_else(|_| Err(internal("asking rustc panicked")));
            (metadata, rustc)
        });
        let facts = Facts {
            metadata: metadata?,
            rustc: rustc?,
        };
        *lock() = read
            .filter(|read| read.covers(&facts.metadata))
            .map(|read| Said {
                facts: facts.clone(),
                at,
                read,
            });
        Ok(facts)
    }

    fn rustc(&self) -> ToolResult<String> {
        let mut rustc = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()));
        rustc.arg("-vV").current_dir(&self.root);
        let out = crate::timing::noted(&self.commands, "rustc -vV", &mut rustc, None);
        let out = out.map_err(|e| internal(format!("cannot run rustc: {e}")))?;
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    fn metadata(&self) -> ToolResult<String> {
        let out =
            self.run(&["metadata", "--format-version", "1", "--no-deps"].map(OsString::from))?;
        if !out.status.success() {
            return Err(internal(format!(
                "cargo metadata failed: {}",
                first_error(&out.stderr)
            )));
        }
        String::from_utf8(out.stdout).map_err(|e| internal(format!("cargo metadata: {e}")))
    }

    fn libtest(&self, target: &str, package: &str) -> ToolResult<Vec<RunItem>> {
        let out = self.run(
            &["test", "--no-fail-fast", "--all-features", "-p", package].map(OsString::from),
        )?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        if !out.status.success() && !stdout.contains("test result:") {
            return Ok(vec![item(
                target,
                ItemOutcome::Fail,
                Some(first_error(&out.stderr)),
            )]);
        }
        let mut items = parse_libtest(package, &stdout);
        let code = self.code();
        for item in &mut items {
            let panic = item.reason.as_deref();
            item.details = junit::some(ItemDetails {
                at: panic.and_then(|reason| code.place(reason)),
                ..ItemDetails::default()
            });
        }
        items.sort_by(|a, b| a.name.cmp(&b.name));
        // A test binary that crashed reports no FAILED line for its tests.
        if !out.status.success() && items.iter().all(|i| i.outcome != ItemOutcome::Fail) {
            items.push(item(
                target,
                ItemOutcome::Fail,
                Some(first_error(&out.stderr)),
            ));
        }
        Ok(items)
    }

    fn nextest(&self, targets: &[String], packages: &[&str]) -> ToolResult<Vec<RunItem>> {
        let (report, out) = self.nextest_run(packages)?;
        match report {
            Some(items) => Ok(items),
            None if !out.status.success() => {
                let reason = first_error(&out.stderr);
                Ok(targets
                    .iter()
                    .map(|t| item(t, ItemOutcome::Fail, Some(reason.clone())))
                    .collect())
            }
            None => Err(internal("nextest passed but wrote no report")),
        }
    }

    /// One nextest run's items, or `None` when it failed without a report
    /// (a crate did not compile).
    fn nextest_report(&self, packages: &[&str]) -> ToolResult<Option<Vec<RunItem>>> {
        let (report, out) = self.nextest_run(packages)?;
        match report {
            None if out.status.success() => Err(internal("nextest passed but wrote no report")),
            report => Ok(report),
        }
    }

    fn code(&self) -> Code<'_> {
        Code {
            root: &self.root,
            dir: &self.root,
            innermost: Innermost::First,
        }
    }

    fn target_directory(&self) -> ToolResult<PathBuf> {
        #[derive(Deserialize)]
        struct Dirs {
            target_directory: PathBuf,
        }
        let dirs: Dirs = serde_json::from_str(&self.facts()?.metadata)
            .map_err(|e| internal(format!("unreadable cargo metadata: {e}")))?;
        Ok(dirs.target_directory)
    }

    /// Where nextest writes its report.
    fn report_path(&self) -> ToolResult<PathBuf> {
        Ok(report_in(&self.target_directory()?))
    }

    /// Runs nextest over `packages`, with its JUnit report read back if
    /// it wrote one.
    fn nextest_run(&self, packages: &[&str]) -> ToolResult<(Option<Vec<RunItem>>, Output)> {
        let target = self.target_directory()?;
        let spul_dir = target.join("spul");
        std::fs::create_dir_all(&spul_dir).map_err(|e| internal(e.to_string()))?;
        let config = spul_dir.join("nextest.toml");
        std::fs::write(&config, NEXTEST_CONFIG).map_err(|e| internal(e.to_string()))?;
        let report = report_in(&target);
        let _ = std::fs::remove_file(&report);

        let out = self.run(&nextest_args(packages, &config))?;
        match std::fs::read_to_string(&report) {
            Ok(xml) => {
                let mut items = junit::parse_of(&xml, Some(&self.code()))?;
                items.sort_by(|a, b| a.name.cmp(&b.name));
                Ok((Some(items), out))
            }
            Err(_) if !out.status.success() => Ok((None, out)),
            Err(e) => Err(internal(format!(
                "nextest wrote no report at {}: {e}",
                report.display()
            ))),
        }
    }
}

/// Where nextest writes its report in a cargo target directory.
fn report_in(target: &Path) -> PathBuf {
    target
        .join("nextest")
        .join(NEXTEST_PROFILE)
        .join("junit.xml")
}

/// How long each node's tests took together: `None` for a node with no
/// time in the report.
fn sum_by_node(times: &[(String, Duration)], nodes: &[&[String]]) -> Vec<Option<Duration>> {
    let mut sums = vec![None; nodes.len()];
    for (name, took) in times {
        if let Some(at) = node_of(name, nodes) {
            *sums[at].get_or_insert(Duration::ZERO) += *took;
        }
    }
    sums
}

/// The node of the crate a nextest item belongs to.
fn node_of(item: &str, nodes: &[&[String]]) -> Option<usize> {
    let package = item.split([':', ' ']).next().unwrap_or_default();
    nodes.iter().position(|n| {
        n.iter()
            .any(|t| t.strip_prefix(PREFIX) == Some(package) || *t == item)
    })
}

/// Hands each item of a run over several nodes back to the node of its
/// crate: nextest names every test `<package>` or `<package>::<binary>`
/// before its own name.
/// An item no node claims stays with the first, so it is still reported.
fn split_by_node(items: Vec<RunItem>, nodes: &[&[String]]) -> Vec<Vec<RunItem>> {
    let mut split: Vec<Vec<RunItem>> = nodes.iter().map(|_| Vec::new()).collect();
    for i in items {
        let at = node_of(&i.name, nodes).unwrap_or(0);
        split[at].push(i);
    }
    split
}

fn packages(targets: &[String]) -> ToolResult<Vec<&str>> {
    targets
        .iter()
        .map(|t| {
            t.strip_prefix(PREFIX)
                .ok_or_else(|| internal(format!("{t} is not a cargo target")))
        })
        .collect()
}

fn item(name: &str, outcome: ItemOutcome, reason: Option<String>) -> RunItem {
    RunItem {
        name: name.to_string(),
        outcome,
        reason,
        error_code: None,
        details: None,
    }
}

/// The first `error` line of cargo's stderr, or its last line.
fn first_error(stderr: &[u8]) -> String {
    let text = strip_ansi(&String::from_utf8_lossy(stderr));
    text.lines()
        .find(|l| l.starts_with("error"))
        .or_else(|| text.lines().rev().find(|l| !l.trim().is_empty()))
        .unwrap_or("cargo failed")
        .trim()
        .to_string()
}

/// Why a check failed: the first line naming a file or an error in its
/// output (rustfmt's `Diff in <file>`, a failed doctest's `<file> - <item>`),
/// else the first error on stderr.
fn check_failure(out: &Output) -> String {
    let stdout = strip_ansi(&String::from_utf8_lossy(&out.stdout));
    let line = stdout
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("Diff in ") || l.starts_with("error") || l.ends_with("FAILED"));
    if let Some(l) = line {
        return if l.starts_with("error") {
            l.to_string()
        } else {
            system::slashed(l)
        };
    }
    // A compiler or clippy error, with the `--> file:line` under it.
    let stderr = strip_ansi(&String::from_utf8_lossy(&out.stderr));
    let mut lines = stderr.lines().map(str::trim);
    match lines.find(|l| l.starts_with("error")) {
        Some(e) => match lines.next().and_then(|l| l.strip_prefix("--> ")) {
            Some(at) => format!("{e} at {}", system::slashed(at)),
            None => e.to_string(),
        },
        None => first_error(&out.stderr),
    }
}

/// Removes ANSI escape sequences (`ESC [ ... letter`).
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.next() == Some('[') {
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn internal(msg: impl Into<String>) -> ToolError {
    ToolError::Internal(msg.into())
}

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<Package>,
    workspace_root: PathBuf,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    manifest_path: PathBuf,
    #[serde(default)]
    targets: Vec<CrateTarget>,
    #[serde(default)]
    dependencies: Vec<Dependency>,
}

#[derive(Deserialize)]
struct CrateTarget {
    kind: Vec<String>,
}

#[derive(Deserialize)]
struct Dependency {
    name: String,
    #[serde(default)]
    path: Option<PathBuf>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A two-crate workspace: `app` (a binary) depends on `core` (a library).
    pub(crate) fn workspace(core_test: &str) -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let w = |p: &str, c: &str| {
            let p = t.path().join(p);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, c).unwrap();
        };
        w(
            "Cargo.toml",
            "[workspace]\nresolver = \"2\"\nmembers = [\"core\", \"app\"]\n",
        );
        w(
            "core/Cargo.toml",
            "[package]\nname = \"core\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        );
        w(
            "core/src/lib.rs",
            &format!(
                "pub fn two() -> u32 {{ 2 }}\n\
                 #[cfg(test)]\nmod tests {{\n\
                 #[test]\nfn adds() {{ assert_eq!(super::two(), 2); }}\n\
                 #[test]\nfn other() {{ {core_test} }}\n\
                 #[test]\n#[ignore]\nfn slow() {{}}\n}}\n"
            ),
        );
        w(
            "app/Cargo.toml",
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
             [dependencies]\ncore = { path = \"../core\" }\n",
        );
        w(
            "app/src/main.rs",
            "fn main() { println!(\"{}\", core::two()); }\n",
        );
        w("app/target/stale", "build output");
        t
    }

    fn rel(root: &Path, p: &Path) -> String {
        p.strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/")
    }

    #[test]
    fn reads_crates_kinds_edges_and_inputs_from_cargo_metadata() {
        let t = workspace("");
        let mut targets = Cargo::with_runner(t.path(), TestRunner::Libtest)
            .targets()
            .unwrap();
        targets.sort_by(|a, b| a.id.cmp(&b.id));
        let ids: Vec<_> = targets.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["cargo:app", "cargo:core"]);

        let app = &targets[0];
        assert_eq!(app.kind, TargetKind::Binary);
        assert_eq!(app.deps, ["cargo:core"]);
        let inputs: Vec<_> = app.inputs.iter().map(|p| rel(t.path(), p)).collect();
        assert_eq!(inputs, ["Cargo.toml", "app/Cargo.toml", "app/src/main.rs"]);

        let core = &targets[1];
        assert_eq!(core.kind, TargetKind::Library);
        assert!(core.deps.is_empty());
    }

    #[test]
    fn edges_are_workspace_members_of_any_dependency_kind() {
        let t = tempfile::tempdir().unwrap();
        // As JSON, which writes a `\\` as two.
        let root = t.path().to_str().unwrap().replace('\\', "\\\\");
        for p in ["a/src/lib.rs", "b/src/lib.rs"] {
            let p = t.path().join(p);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "").unwrap();
        }
        let json = format!(
            r#"{{"workspace_root":"{root}","packages":[
            {{"name":"a","manifest_path":"{root}/a/Cargo.toml","targets":[{{"kind":["lib"]}}],
              "dependencies":[{{"name":"serde","kind":null}},
                              {{"name":"b","kind":"dev","path":"{root}/b"}}]}},
            {{"name":"b","manifest_path":"{root}/b/Cargo.toml","targets":[{{"kind":["lib"]}}],
              "dependencies":[]}}]}}"#
        );
        let targets = targets_from_metadata(&json).unwrap();
        assert_eq!(targets[0].id, "cargo:a");
        assert_eq!(targets[0].deps, ["cargo:b"]);
    }

    #[test]
    fn junk_metadata_is_a_tool_error() {
        assert!(matches!(
            targets_from_metadata("{"),
            Err(ToolError::Internal(_))
        ));
    }

    #[test]
    fn reads_the_spul_repo_itself() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let root = root.ancestors().nth(2).unwrap();
        let targets = Cargo::with_runner(root, TestRunner::Libtest)
            .targets()
            .unwrap();
        let find = |id: &str| targets.iter().find(|t| t.id == id).unwrap();
        let cli = find("cargo:spul");
        assert_eq!(cli.kind, TargetKind::Binary);
        assert!(cli.deps.contains(&"cargo:spul-daemon".to_string()));
        let build = find("cargo:spul-build");
        assert!(build.deps.contains(&"cargo:spul-protocol".to_string()));
        let inputs: Vec<_> = build.inputs.iter().map(|p| rel(root, p)).collect();
        assert!(inputs.contains(&"crates/spul-build/src/lib.rs".to_string()));
        assert!(inputs.contains(&"Cargo.lock".to_string()));
        assert!(inputs.iter().all(|p| !p.starts_with("target/")));
    }

    #[test]
    fn reads_libtest_output() {
        let out = "\
running 4 tests
test tests::adds ... ok
test tests::slow ... ignored
test tests::panics - should panic ... ok
test tests::other ... FAILED

failures:

---- tests::other stdout ----

thread 'tests::other' (123) panicked at src/lib.rs:5:20:
assertion `left == right` failed
  left: 1
 right: 2
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace


failures:
    tests::other

test result: FAILED. 2 passed; 1 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s

running 1 test
test src/lib.rs - two (line 3) ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
";
        let items = parse_libtest("core", out);
        let got: Vec<_> = items
            .iter()
            .map(|i| (i.name.as_str(), i.outcome, i.reason.as_deref()))
            .collect();
        assert_eq!(
            got,
            [
                ("core::tests::adds", ItemOutcome::Pass, None),
                ("core::tests::slow", ItemOutcome::Skipped, None),
                ("core::tests::panics", ItemOutcome::Pass, None),
                (
                    "core::tests::other",
                    ItemOutcome::Fail,
                    Some("panicked at src/lib.rs:5:20: assertion `left == right` failed")
                ),
                ("core::src/lib.rs - two (line 3)", ItemOutcome::Pass, None),
            ]
        );
    }

    #[test]
    fn nextest_runs_every_test_and_writes_junit() {
        let args: Vec<String> = nextest_args(&["core", "app"], Path::new("/t/nextest.toml"))
            .into_iter()
            .map(|a| a.into_string().unwrap())
            .collect();
        assert_eq!(
            args,
            [
                "nextest",
                "run",
                "--no-fail-fast",
                "--no-tests=pass",
                "--all-features",
                "--tool-config-file",
                "spul:/t/nextest.toml",
                "--profile",
                "spul",
                "-p",
                "core",
                "-p",
                "app",
            ]
        );
    }

    #[test]
    fn libtest_runs_report_each_test() {
        let t = workspace("assert_eq!(1, 2);");
        let cargo = Cargo::with_runner(t.path(), TestRunner::Libtest);
        let items = cargo.test(&["cargo:core".into()]).unwrap();
        let got: Vec<_> = items.iter().map(|i| (i.name.as_str(), i.outcome)).collect();
        assert_eq!(
            got,
            [
                ("core::tests::adds", ItemOutcome::Pass),
                ("core::tests::other", ItemOutcome::Fail),
                ("core::tests::slow", ItemOutcome::Skipped),
            ]
        );
    }

    #[test]
    fn items_from_one_run_go_back_to_the_node_of_their_crate() {
        let run = |name: &str| item(name, ItemOutcome::Pass, None);
        let items = vec![
            run("spul-build::cargo::tests::a"),
            run("spul::clients b"),
            run("spul-build c"),
            run("spul"),
            run("elsewhere::d"),
        ];
        let nodes: [&[String]; 2] = [
            &["cargo:spul".into()],
            &["cargo:spul-build".into(), "cargo:other".into()],
        ];
        let names =
            |items: &[RunItem]| -> Vec<String> { items.iter().map(|i| i.name.clone()).collect() };
        let split = split_by_node(items, &nodes);
        assert_eq!(
            names(&split[0]),
            ["spul::clients b", "spul", "elsewhere::d"],
            "an item no crate claims stays with the first node"
        );
        assert_eq!(
            names(&split[1]),
            ["spul-build::cargo::tests::a", "spul-build c"]
        );
    }

    #[test]
    fn a_node_s_time_is_the_sum_of_its_own_tests_times() {
        let [a, b, c] = ["cargo:spul", "cargo:spul-build", "cargo:quiet"].map(|t| [t.into()]);
        let nodes: Vec<&[String]> = vec![&a, &b, &c];
        let ms = Duration::from_millis;
        let times = [
            ("spul::clients::b".to_string(), ms(30)),
            ("spul-build::cargo::tests::a".to_string(), ms(5)),
            ("spul::a".to_string(), ms(12)),
            ("elsewhere::d".to_string(), ms(900)),
        ];
        assert_eq!(
            sum_by_node(&times, &nodes),
            [Some(ms(42)), Some(ms(5)), None]
        );
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "needs cargo-nextest; run with --ignored where it is installed"]
    fn nextest_runs_every_node_in_one_go_and_splits_the_items() {
        let t = workspace("assert_eq!(1, 2);");
        let mut cargo = Cargo::new(t.path());
        // Count the nextest runs by putting a logging cargo in front.
        let log = t.path().join("runs.log");
        let shim = t.path().join("cargo-shim.sh");
        fs::write(
            &shim,
            format!(
                "#!/bin/sh\n[ \"$1 $2\" = \"nextest run\" ] && echo run >> '{}'\nexec '{}' \"$@\"\n",
                log.display(),
                cargo.cargo.to_string_lossy()
            ),
        )
        .unwrap();
        let mut perms = fs::metadata(&shim).unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
        fs::set_permissions(&shim, perms).unwrap();
        cargo.cargo = shim.into();
        let core = ["cargo:core".to_string()];
        let app = ["cargo:app".to_string()];
        let split = cargo.test_nodes(&[&core, &app]);
        let runs = fs::read_to_string(&log).unwrap();
        assert_eq!(runs.lines().count(), 1, "both nodes in one nextest run");
        let core_items = split[0].as_ref().unwrap();
        assert!(
            core_items.iter().all(|i| i.name.starts_with("core::")),
            "{core_items:?}"
        );
        assert_eq!(core_items.len(), 2);
        assert!(split[1]
            .as_ref()
            .unwrap()
            .iter()
            .all(|i| !i.name.starts_with("core::")));

        // A crate that does not build fails only its own node.
        fs::write(t.path().join("app/src/main.rs"), "fn main() { nope }").unwrap();
        let split = cargo.test_nodes(&[&core, &app]);
        assert!(split[0]
            .as_ref()
            .unwrap()
            .iter()
            .any(|i| i.outcome == ItemOutcome::Pass));
        let app_items = split[1].as_ref().unwrap();
        assert_eq!(app_items[0].name, "cargo:app");
        assert_eq!(app_items[0].outcome, ItemOutcome::Fail);
    }

    #[test]
    #[ignore = "needs cargo-nextest; run with --ignored where it is installed"]
    fn nextest_runs_report_each_test() {
        let t = workspace("assert_eq!(1, 2);");
        let cargo = Cargo::new(t.path());
        assert_eq!(cargo.runner(), TestRunner::Nextest);
        let items = cargo.test(&["cargo:core".into()]).unwrap();
        let got: Vec<_> = items.iter().map(|i| (i.name.as_str(), i.outcome)).collect();
        assert_eq!(
            got,
            [
                ("core::tests::adds", ItemOutcome::Pass),
                ("core::tests::other", ItemOutcome::Fail),
            ]
        );
        assert!(items[1].reason.is_some());
    }

    #[test]
    fn a_crashed_test_binary_fails_the_crate() {
        let t = workspace("");
        fs::create_dir_all(t.path().join("core/tests")).unwrap();
        fs::write(
            t.path().join("core/tests/crash.rs"),
            "#[test]\nfn aborts() { std::process::abort(); }\n",
        )
        .unwrap();
        let cargo = Cargo::with_runner(t.path(), TestRunner::Libtest);
        let items = cargo.test(&["cargo:core".into()]).unwrap();
        let failed: Vec<_> = items
            .iter()
            .filter(|i| i.outcome == ItemOutcome::Fail)
            .collect();
        assert_eq!(failed.len(), 1, "{items:?}");
        assert_eq!(failed[0].name, "cargo:core");
    }

    #[test]
    fn tests_run_with_every_feature() {
        let t = workspace("");
        let manifest = t.path().join("core/Cargo.toml");
        let mut m = fs::read_to_string(&manifest).unwrap();
        m.push_str("\n[features]\nextra = []\n");
        fs::write(&manifest, m).unwrap();
        let lib = t.path().join("core/src/lib.rs");
        let mut src = fs::read_to_string(&lib).unwrap();
        src.push_str("#[cfg(all(test, feature = \"extra\"))]\n#[test]\nfn featured() {}\n");
        fs::write(&lib, src).unwrap();
        let cargo = Cargo::with_runner(t.path(), TestRunner::Libtest);
        let items = cargo.test(&["cargo:core".into()]).unwrap();
        assert!(
            items.iter().any(|i| i.name == "core::featured"),
            "{items:?}"
        );
    }

    /// An adapter for `workspace("")` whose cargo is a script that counts
    /// the times it is asked for metadata, and that count.
    #[cfg(unix)]
    fn counted() -> (tempfile::TempDir, Cargo, impl Fn() -> usize) {
        use std::os::unix::fs::PermissionsExt;
        let t = workspace("");
        // Cargo names files by their real path.
        let root = t.path().canonicalize().unwrap();
        let tools = root.join(".tools");
        fs::create_dir(&tools).unwrap();
        let (script, log) = (tools.join("cargo"), tools.join("asked"));
        let mut cargo = Cargo::with_runner(root, TestRunner::Libtest);
        cargo.keep = Duration::from_secs(600);
        let real = cargo.cargo.to_string_lossy().into_owned();
        let text = format!(
            "#!/bin/sh\necho \"$1\" >> '{}'\nexec '{real}' \"$@\"\n",
            log.display()
        );
        fs::write(&script, text).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        cargo.cargo = script.into();
        let asked = move || fs::read_to_string(&log).unwrap_or_default().lines().count();
        (t, cargo, asked)
    }

    #[cfg(unix)]
    fn ids(cargo: &Cargo) -> Vec<String> {
        let mut ids: Vec<_> = (cargo.targets().unwrap().into_iter())
            .map(|t| t.id)
            .collect();
        ids.sort();
        ids
    }

    #[cfg(unix)]
    fn target(cargo: &Cargo, id: &str) -> Target {
        let targets = cargo.targets().unwrap();
        targets.into_iter().find(|t| t.id == id).unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn cargo_is_asked_once_while_no_manifest_changes() {
        let (t, cargo, asked) = counted();
        let before = cargo.targets().unwrap();
        fs::write(t.path().join("core/src/lib.rs"), "// edited\n").unwrap();
        assert_eq!(cargo.targets().unwrap(), before);
        assert_eq!(cargo.clone().targets().unwrap(), before);
        assert_eq!(asked(), 1, "an edit to a source file changes no edge");
        // A file added since is still an input.
        fs::write(t.path().join("core/src/more.rs"), "").unwrap();
        let more = cargo.targets().unwrap();
        assert!(more
            .iter()
            .any(|t| t.inputs.iter().any(|i| i.ends_with("core/src/more.rs"))));
    }

    #[cfg(unix)]
    #[test]
    fn cargo_is_asked_again_when_what_it_reads_changes() {
        let (t, cargo, asked) = counted();
        let write = |p: &str, c: &str| {
            let p = t.path().join(p);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, c).unwrap();
        };
        write(
            "Cargo.toml",
            "[workspace]\nresolver = \"2\"\nmembers = [\"c*\", \"app\"]\n",
        );
        assert_eq!(ids(&cargo), ["cargo:app", "cargo:core"]);
        // A crate that only a glob in the root manifest names.
        write(
            "crab/Cargo.toml",
            "[package]\nname = \"crab\"\nversion = \"0.1.0\"\n",
        );
        write("crab/src/lib.rs", "");
        assert_eq!(ids(&cargo), ["cargo:app", "cargo:core", "cargo:crab"]);
        // A library that gets a binary, from its place alone.
        write("crab/src/main.rs", "fn main() {}\n");
        assert_eq!(target(&cargo, "cargo:crab").kind, TargetKind::Binary);
        // An edge.
        write(
            "app/Cargo.toml",
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n",
        );
        let app = target(&cargo, "cargo:app");
        assert!(app.deps.is_empty(), "{:?}", app.deps);
        let settled = asked();
        write(".cargo/config.toml", "[build]\nincremental = false\n");
        cargo.targets().unwrap();
        write("rust-toolchain", "");
        // Whether cargo likes that toolchain is its own affair.
        let _ = cargo.targets();
        assert_eq!(asked(), settled + 2);
    }

    #[cfg(unix)]
    #[test]
    fn cargo_is_asked_each_time_when_the_workspace_starts_above() {
        // Its root manifest names the crates, and is not among what is read.
        let (t, mut cargo, asked) = counted();
        let root = t.path().canonicalize().unwrap();
        fs::create_dir(root.join("sub")).unwrap();
        fs::rename(root.join("core"), root.join("sub/core")).unwrap();
        fs::remove_dir_all(root.join("app")).unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"sub/core\"]\n",
        )
        .unwrap();
        cargo.root = root.join("sub/core");
        assert_eq!(ids(&cargo), ["cargo:core"]);
        ids(&cargo);
        assert_eq!(asked(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn cargo_and_rustc_are_asked_afresh_when_told_to_look_again() {
        let (_t, cargo, asked) = counted();
        cargo.targets().unwrap();
        cargo.look_again();
        cargo.targets().unwrap();
        assert_eq!(asked(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn what_cargo_said_is_not_kept_for_long() {
        // The compiler can change with no file of the repository.
        let (_t, mut cargo, asked) = counted();
        cargo.keep = Duration::ZERO;
        cargo.targets().unwrap();
        cargo.targets().unwrap();
        assert_eq!(asked(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn cargo_is_asked_each_time_when_a_crate_is_where_nothing_is_watched() {
        // As in a hidden directory, or outside the repository.
        let (t, cargo, asked) = counted();
        let tools = t.path().canonicalize().unwrap().join(".tools");
        let elsewhere = tempfile::tempdir_in(tools).unwrap();
        let at = elsewhere.path().join("Cargo.toml");
        let manifest = "[package]\nname = \"apart\"\nversion = \"0.1.0\"\n";
        fs::write(at, manifest).unwrap();
        fs::create_dir(elsewhere.path().join("src")).unwrap();
        fs::write(elsewhere.path().join("src/lib.rs"), "").unwrap();
        let root = format!(
            "[workspace]\nresolver = \"2\"\nmembers = [\"core\", \"app\", {:?}]\n",
            elsewhere.path()
        );
        fs::write(t.path().join("Cargo.toml"), root).unwrap();
        assert!(ids(&cargo).contains(&"cargo:apart".to_string()));
        ids(&cargo);
        assert_eq!(asked(), 2);
    }

    #[test]
    fn every_crate_is_stamped_with_the_compiler_and_its_flags() {
        let t = workspace("");
        let targets = Cargo::with_runner(t.path(), TestRunner::Libtest)
            .targets()
            .unwrap();
        for target in targets {
            assert!(
                target.stamps.iter().any(|s| s.starts_with("rustc ")),
                "{:?}",
                target.stamps
            );
            assert!(target.stamps.iter().any(|s| s.starts_with("RUSTFLAGS")));
        }
    }

    #[test]
    fn a_crate_that_does_not_compile_fails_as_one_item() {
        let t = workspace("let x: u32 = \"no\";");
        let cargo = Cargo::with_runner(t.path(), TestRunner::Libtest);
        let items = cargo.test(&["cargo:core".into()]).unwrap();
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].name, "cargo:core");
        assert_eq!(items[0].outcome, ItemOutcome::Fail);
        assert!(items[0].reason.as_deref().unwrap().contains("error"));
    }

    #[test]
    fn builds_report_one_item_per_crate() {
        let t = workspace("");
        let cargo = Cargo::with_runner(t.path(), TestRunner::Libtest);
        let items = cargo
            .build(&["cargo:core".into(), "cargo:app".into()])
            .unwrap();
        assert!(
            items.iter().all(|i| i.outcome == ItemOutcome::Pass),
            "{items:?}"
        );
        let names: Vec<_> = items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["cargo:core", "cargo:app"]);

        fs::write(t.path().join("app/src/main.rs"), "fn main() { nope }").unwrap();
        let items = cargo.build(&["cargo:app".into()]).unwrap();
        assert_eq!(items[0].outcome, ItemOutcome::Fail);
        assert!(items[0].reason.as_deref().unwrap().contains("error"));
    }

    #[test]
    fn the_first_error_ignores_terminal_colours() {
        let stderr = "\x1b[1m\x1b[92m   Compiling\x1b[0m ct v0.1.0\n\
            \x1b[1m\x1b[91merror[E0425]\x1b[0m\x1b[1m: cannot find value `nope`\x1b[0m\n\
            \x1b[1m\x1b[91merror\x1b[0m: could not compile `ct`\n\
            \x1b[1m\x1b[33mwarning\x1b[0m: build failed, waiting for other jobs\n";
        assert_eq!(
            first_error(stderr.as_bytes()),
            "error[E0425]: cannot find value `nope`"
        );
    }

    #[test]
    fn nested_cargo_runs_without_colour() {
        let t = workspace("");
        fs::write(t.path().join("app/src/main.rs"), "fn main() { nope }").unwrap();
        let mut cargo = Cargo::with_runner(t.path(), TestRunner::Libtest);
        cargo.env_for_test = Some(("CARGO_TERM_COLOR", "always"));
        let items = cargo.build(&["cargo:app".into()]).unwrap();
        let reason = items[0].reason.as_deref().unwrap();
        assert!(reason.starts_with("error"), "{reason:?}");
    }

    #[test]
    fn a_target_from_another_adapter_is_a_tool_error() {
        let t = workspace("");
        let cargo = Cargo::with_runner(t.path(), TestRunner::Libtest);
        assert!(cargo.build(&["npm:x".into()]).is_err());
    }

    /// A one-crate workspace named `lint` whose library is `lib`.
    fn lint_crate(lib: &str) -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        fs::write(
            t.path().join("Cargo.toml"),
            "[package]\nname = \"lint\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n",
        )
        .unwrap();
        fs::create_dir_all(t.path().join("src")).unwrap();
        fs::write(t.path().join("src/lib.rs"), lib).unwrap();
        t
    }

    fn names_and_outcomes(items: &[RunItem]) -> Vec<(&str, ItemOutcome)> {
        items.iter().map(|i| (i.name.as_str(), i.outcome)).collect()
    }

    #[test]
    fn checks_pass_on_a_clean_crate() {
        let t = lint_crate(
            "//! A crate for the checks.\n\n\
             /// Two.\n///\n/// ```\n/// assert_eq!(lint::two(), 2);\n/// ```\n\
             pub fn two() -> u32 {\n    2\n}\n",
        );
        let items = Cargo::with_runner(t.path(), TestRunner::Libtest)
            .check()
            .unwrap();
        assert_eq!(
            names_and_outcomes(&items),
            [
                ("check: cargo fmt", ItemOutcome::Pass),
                ("check: cargo clippy", ItemOutcome::Pass),
                ("check: cargo doctest", ItemOutcome::Pass),
            ]
        );
    }

    #[test]
    fn checks_fail_on_formatting_lints_and_doctests() {
        let t = lint_crate(
            "/// ```\n/// assert_eq!(lint::two(), 3);\n/// ```\n\
             pub fn two() -> u32 { 2 }\n\n\
             pub fn len(x: &Vec<u32>) -> usize {\n    x.len()\n}\n",
        );
        let items = Cargo::with_runner(t.path(), TestRunner::Libtest)
            .check()
            .unwrap();
        assert_eq!(
            names_and_outcomes(&items),
            [
                ("check: cargo fmt", ItemOutcome::Fail),
                ("check: cargo clippy", ItemOutcome::Fail),
                ("check: cargo doctest", ItemOutcome::Fail),
            ]
        );
        let reason = |i: usize| items[i].reason.clone().unwrap_or_default();
        assert!(reason(0).contains("lib.rs"), "{:?}", reason(0));
        assert!(reason(1).contains("error"), "{:?}", reason(1));
        assert!(reason(2).contains("src/lib.rs"), "{:?}", reason(2));
    }

    #[test]
    fn a_crate_without_a_library_skips_the_doctests() {
        let t = tempfile::tempdir().unwrap();
        fs::write(
            t.path().join("Cargo.toml"),
            "[package]\nname = \"tool\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n",
        )
        .unwrap();
        fs::create_dir_all(t.path().join("src")).unwrap();
        fs::write(t.path().join("src/main.rs"), "fn main() {}\n").unwrap();
        let items = Cargo::with_runner(t.path(), TestRunner::Libtest)
            .check()
            .unwrap();
        assert_eq!(
            names_and_outcomes(&items),
            [
                ("check: cargo fmt", ItemOutcome::Pass),
                ("check: cargo clippy", ItemOutcome::Pass),
                ("check: cargo doctest", ItemOutcome::Skipped),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_missing_cargo_tool_is_a_tool_error_not_a_failure() {
        use std::os::unix::fs::PermissionsExt;
        let t = lint_crate("pub fn two() -> u32 {\n    2\n}\n");
        let fake = t.path().join("fake-cargo");
        fs::write(
            &fake,
            "#!/bin/sh\ncase \"$1\" in\n\
             fmt) echo 'error: no such command: `fmt`' >&2; exit 101;;\n\
             clippy) echo \"error: 'cargo-clippy' is not installed for the toolchain 'stable'\" >&2; exit 1;;\n\
             *) exit 0;;\nesac\n",
        )
        .unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
        let mut cargo = Cargo::with_runner(t.path(), TestRunner::Libtest);
        cargo.cargo = fake.into();
        let items = cargo.check().unwrap();
        assert_eq!(
            names_and_outcomes(&items),
            [
                ("check: cargo fmt", ItemOutcome::ToolError),
                ("check: cargo clippy", ItemOutcome::ToolError),
                ("check: cargo doctest", ItemOutcome::Pass),
            ]
        );
        assert!(items[0]
            .reason
            .as_deref()
            .unwrap()
            .contains("no such command"));
    }

    #[test]
    fn a_clippy_failure_says_where() {
        let t = lint_crate("pub fn len(x: &Vec<u32>) -> usize {\n    x.len()\n}\n");
        let items = Cargo::with_runner(t.path(), TestRunner::Libtest)
            .check()
            .unwrap();
        let reason = items[1].reason.as_deref().unwrap();
        assert!(reason.contains("src/lib.rs:1"), "{reason:?}");
    }
}
