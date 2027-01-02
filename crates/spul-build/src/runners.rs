//! One result per test from Vitest and Jest, whatever script starts them and
//! with nothing to set up in the project.
//!
//! Both write a report in the same form, Jest's `--json`, when asked to on
//! their command line. Spul does not see that command line: it is inside a
//! `test` script, which can run several tools or another script. So a module
//! that every node process in the script loads first adds the flags when the
//! process is one of them. `ng test`, Angular's way to run Vitest, takes them
//! by other names.

use std::path::Path;

use serde::Deserialize;
use spul_protocol::{
    protocol::{ItemOutcome, RunItem},
    tool::{ToolError, ToolResult},
};

/// Adds the flags, each run's report being a file of its own in `DIR`.
///
/// What the project set up is not to be lost for it. Vitest's flags take the
/// place of the reporters its configuration names, so those are found out,
/// as Vitest itself does, and given too. A reporter with options, or one that
/// is code, cannot be given on a command line, and where a report goes can be
/// said only once: such a run is left alone, and its package then passes or
/// fails as a whole.
///
/// Where the run picked some of the tests, in `PICK`, flags that say which are
/// added too. A name is a regular expression for all the names of a test's
/// suites and its own.
///
/// Where it says how many files run at once, in `WORKERS`, that takes the
/// place of what the script says of it.
///
/// A run started by another's tests is one of their fixtures, whose failures
/// can be what they want.
pub(crate) const ASK: &str = r#"import { randomUUID } from "node:crypto";
import { readdirSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { pathToFileURL } from "node:url";
import { isMainThread } from "node:worker_threads";
const DIR = __DIR__;
const PICK = __PICK__;
const WORKERS = __WORKERS__;

const file = () => join(DIR, `${process.pid}-${randomUUID()}.json`);
const has = (args, ...flags) => args.some((a) => flags.some((f) => a === f || a.startsWith(`${f}=`) || a.startsWith(`${f}.`)));

// Commands of Vitest's that run no tests.
const NO_TESTS = ["bench", "init", "list"];

const end = (args) => (args.includes("--") ? args.indexOf("--") : args.length);

// How many arguments the flag at `i`, which is on or off, takes up.
const onOrOff = (args, i) => (/^(true|false)$/.test(args[i + 1]) ? 2 : 1);

// Takes the flags out that are in `valued`, each with its value, or `bare`.
const drop = (args, valued, bare) => {
  for (let i = end(args) - 1; i >= 0; i--) {
    const [flag, value] = args[i].split(/=(.*)/s);
    if (valued.includes(flag)) args.splice(i, value === undefined ? 2 : 1);
    else if (bare.includes(flag)) args.splice(i, value === undefined ? onOrOff(args, i) : 1);
  }
};

const vitestWorkers = (args, program) => {
  if (NO_TESTS.includes(args.find((a) => !a.startsWith("-")))) return [];
  const { version } = JSON.parse(readFileSync(join(dirname(program), "package.json"), "utf8"));
  const [major, minor] = version.split(".").map(Number);
  // It has no flag for it.
  if (major < 1 || (major === 1 && minor < 1)) return [];
  drop(args, ["--maxWorkers", "--max-workers", "--minWorkers", "--min-workers"], ["--fileParallelism", "--file-parallelism", "--no-fileParallelism", "--no-file-parallelism"]);
  const flags = [`--maxWorkers=${WORKERS}`, "--fileParallelism"];
  if (major > 3) return flags;
  // The fewest the project has can be more, and what it says of one pool goes
  // before what is said of all.
  flags.push("--minWorkers=1");
  for (const [pool, one] of [["forks", "Fork"], ["threads", "Thread"], ["vmForks", "Fork"], ["vmThreads", "Thread"]]) {
    const name = `--poolOptions.${pool}`;
    drop(args, [`${name}.max${one}s`, `${name}.min${one}s`], [`${name}.single${one}`]);
    flags.push(`${name}.max${one}s=${WORKERS}`, `${name}.min${one}s=1`);
    if (!pool.startsWith("vm")) flags.push(`${name}.single${one}=false`);
  }
  return flags;
};

const jestWorkers = (args) => {
  drop(args, ["--maxWorkers", "--max-workers"], ["--runInBand", "--run-in-band"]);
  // Short flags can be joined, as in `-it <name>` and `-w4`.
  for (let i = end(args) - 1; i >= 0; i--) {
    let [, letters, rest] = /^-([a-zA-Z]+)(.*)$/s.exec(args[i]) ?? [];
    if (!letters) continue;
    if (letters.endsWith("w")) {
      if (!rest) args.splice(i + 1, 1);
      [letters, rest] = [letters.slice(0, -1), ""];
    } else if (letters.endsWith("i")) {
      if (!rest) args.splice(i + 1, onOrOff(args, i) - 1);
      rest = "";
    }
    letters = letters.replaceAll("i", "");
    if (letters) args[i] = `-${letters}${rest}`;
    else args.splice(i, 1);
  }
  return [`--maxWorkers=${WORKERS}`];
};

// The names of the reporters the project has, or null when they cannot be
// given as flags.
const reporters = async (args, program) => {
  let config;
  // Vite sets NODE_ENV to "development" as it reads the configuration, and
  // Vitest sets it to "test" only where it is not set. What the configuration
  // itself sets stays: a package it loads does not run a second time.
  const { NODE_ENV } = process.env;
  try {
    const { parseCLI, resolveConfig } = await import(pathToFileURL(join(dirname(program), "dist", "node.js")).href);
    const resolved = await resolveConfig(parseCLI(["vitest", ...args]).options);
    config = resolved.vitestConfig ?? resolved.test;
  } catch {}
  if (NODE_ENV === undefined) delete process.env.NODE_ENV;
  else process.env.NODE_ENV = NODE_ENV;
  if (!config) {
    // An older Vitest does not say, so any word of one is too much.
    const files = readdirSync(".").filter((f) => /^vite(st)?\.config\./.test(f));
    return files.some((f) => /reporter|outputFile/i.test(readFileSync(f, "utf8"))) ? null : ["default"];
  }
  if (config.outputFile && Object.keys(config.outputFile).length > 0) return null;
  const names = [];
  for (const reporter of config.reporters ?? []) {
    const [name, options] = Array.isArray(reporter) ? reporter : [reporter];
    if (typeof name !== "string" || name === "json" || Object.keys(options ?? {}).length > 0) return null;
    names.push(name);
  }
  return names;
};

const vitest = async (args, program) => {
  const command = args.find((a) => !a.startsWith("-"));
  if (NO_TESTS.includes(command) || has(args, "--outputFile", "--output-file")) return [];
  const own = await reporters(args, program);
  if (!own) return [];
  const flags = has(args, "--reporter") ? [] : own.map((name) => `--reporter=${name}`);
  return [...flags, "--reporter=json", `--outputFile.json=${file()}`, ...(await vitestPick(args, program))];
};

// Both split their files the same way, once they know which they are.
const part = () => (PICK.part ? [`--shard=${PICK.part.index + 1}/${PICK.part.of}`] : []);

const vitestPick = async (args, program) => {
  if (!PICK) return [];
  const flags = ["--passWithNoTests", ...part()];
  if (PICK.pattern && !has(args, "-t", "--testNamePattern")) flags.push(`--testNamePattern=${PICK.pattern}`);
  if (PICK.files.length === 0) return flags;
  // The files the script names would run as well.
  try {
    const { parseCLI } = await import(pathToFileURL(join(dirname(program), "dist", "node.js")).href);
    for (const own of parseCLI(["vitest", ...args]).filter) {
      const at = process.argv.lastIndexOf(own);
      if (at > 1) process.argv.splice(at, 1);
    }
  } catch {}
  return [...flags, ...PICK.files];
};

// `--json` takes no other reporter's place.
const jest = (args, program) => {
  if (has(args, "--json", "--outputFile", "--listTests", "--showConfig", "--init")) return [];
  return ["--json", `--outputFile=${file()}`, ...jestPick(args, program)];
};

const jestPick = (args, program) => {
  if (!PICK) return [];
  const { version } = JSON.parse(readFileSync(join(dirname(dirname(program)), "package.json"), "utf8"));
  // Older ones have no such flag, so the filter below splits for them.
  const shards = parseInt(version) >= 28;
  const flags = ["--passWithNoTests", ...(shards ? part() : [])];
  if (PICK.pattern && !has(args, "-t", "--testNamePattern")) flags.push(`--testNamePattern=${PICK.pattern}`);
  const split = shards ? null : PICK.part;
  if ((PICK.files.length === 0 && !split) || has(args, "--filter")) return flags;
  // Paths on the command line are patterns to Jest, and the script can have
  // some. A filter is asked about each file that those leave.
  const entry = parseInt(version) < 30 ? "{ test: path }" : "path";
  const filter = join(DIR, "jest-filter.cjs");
  writeFileSync(filter, `const { realpathSync } = require("node:fs");
const { sep } = require("node:path");
const files = ${JSON.stringify(PICK.files)}.map((f) => realpathSync(f));
const split = ${JSON.stringify(split)};
const picked = (path) => files.length === 0 || files.some((f) => realpathSync(path) === f || realpathSync(path).startsWith(f + sep));
const ours = (_, i) => !split || i % split.of === split.index;
module.exports = async (paths) => ({ filtered: paths.filter(picked).sort().filter(ours).map((path) => (${entry})) });
`);
  return [...flags, `--filter=${filter}`];
};

const angular = (args) => {
  if (!["test", "t"].includes(args[0]) || has(args, "--reporters", "--output-file", "--outputFile", "--runner-config")) return [];
  const { projects } = JSON.parse(readFileSync("angular.json", "utf8"));
  const tests = Object.values(projects).map((p) => (p.architect ?? p.targets)?.test).filter(Boolean);
  // Several projects would write to one file, and Karma has no such reporter.
  const [test] = tests;
  if (tests.length !== 1 || !test.builder.endsWith(":unit-test")) return [];
  const options = [test.options, ...Object.values(test.configurations ?? {})];
  if (options.some((o) => o?.runner === "karma" || o?.outputFile || o?.reporters || o?.runnerConfig)) return [];
  // Angular 20 has no such option.
  const build = dirname(createRequire(join(process.cwd(), "x.js")).resolve("@angular/build/package.json"));
  const schema = JSON.parse(readFileSync(join(build, "src/builders/unit-test/schema.json"), "utf8"));
  if (!schema.properties.outputFile || !schema.properties.reporters) return [];
  const pick = [];
  if (PICK?.pattern && schema.properties.filter && !has(args, "--filter")) pick.push(`--filter=${PICK.pattern}`);
  return ["--reporters=default", "--reporters=json", `--output-file=${file()}`, ...pick];
};

const RUNNERS = [
  [/[\\/]vitest[\\/]vitest\.mjs$/, vitest, vitestWorkers],
  [/[\\/]jest(-cli)?[\\/]bin[\\/]jest\.js$/, jest, jestWorkers],
  [/[\\/]@angular[\\/]cli[\\/]bin[\\/]ng\.js$/, angular],
];

const inATest = process.env.SPUL_IN_A_RUNNER || process.env.NODE_TEST_CONTEXT;
if (isMainThread && process.argv[1] && !inATest) {
  try {
    const program = realpathSync(process.argv[1]);
    const runner = RUNNERS.find(([is]) => is.test(program));
    if (runner) {
      const args = process.argv.slice(2);
      const count = WORKERS ? (runner[2]?.(args, program) ?? []) : [];
      process.argv.splice(2, process.argv.length, ...args);
      const flags = [...count, ...(await runner[1](args, program))];
      const at = args.indexOf("--");
      process.argv.splice(at < 0 ? process.argv.length : at + 2, 0, ...flags);
      process.env.SPUL_IN_A_RUNNER = "1";
    }
  } catch {
    // Not one of them, or not set up as they are: it runs as it would.
  }
}
"#;

/// The report both write.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    #[serde(default)]
    test_results: Vec<TestFile>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TestFile {
    /// Its path.
    name: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    assertion_results: Vec<Test>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Test {
    #[serde(default)]
    ancestor_titles: Vec<String>,
    title: String,
    status: String,
    #[serde(default)]
    failure_messages: Option<Vec<String>>,
}

/// The tests of `package`, at `dir`, in a report. Each is named
/// `<package>::<file> > <suite> > <test>`: unlike `node:test`'s, tests here
/// are told apart by their file, and two files often have a test of one name.
pub(crate) fn parse(report: &str, package: &str, dir: &Path) -> ToolResult<Vec<RunItem>> {
    let report: Report = serde_json::from_str(report)
        .map_err(|e| ToolError::Internal(format!("unreadable test report: {e}")))?;
    let real = dir.canonicalize().ok();
    let mut items = Vec::new();
    for file in report.test_results {
        let path = Path::new(&file.name);
        // The runner may spell the directory another way, so both are also
        // compared by their real paths. The file's own name stays, as it may
        // be a link to a file elsewhere.
        let real_path = path
            .parent()
            .and_then(|parent| Some(parent.canonicalize().ok()?.join(path.file_name()?)));
        let within = path.strip_prefix(dir).ok().or_else(|| {
            let real = real.as_deref()?;
            let by_real = real_path.as_deref().and_then(|p| p.strip_prefix(real).ok());
            by_real.or_else(|| path.strip_prefix(real).ok())
        });
        let path = within.unwrap_or(path).to_string_lossy();
        let path = path.replace('\\', "/");
        let before = items.len();
        for test in file.assertion_results {
            let outcome = match test.status.as_str() {
                "passed" => ItemOutcome::Pass,
                "failed" => ItemOutcome::Fail,
                _ => ItemOutcome::Skipped,
            };
            let mut name = vec![path.clone()];
            name.extend(test.ancestor_titles.into_iter().filter(|t| !t.is_empty()));
            name.push(test.title);
            let why = test.failure_messages.unwrap_or_default();
            items.push(RunItem {
                name: format!("{package}::{}", name.join(" > ")),
                outcome,
                reason: match outcome {
                    ItemOutcome::Fail => Some(reason(why.first().map_or("", String::as_str))),
                    ItemOutcome::Skipped if test.status == "todo" => Some("todo".into()),
                    _ => None,
                },
                error_code: None,
            });
        }
        // One that did not load has no tests to fail, or an error outside them.
        let failed = items[before..]
            .iter()
            .any(|i| i.outcome == ItemOutcome::Fail);
        if file.status == "failed" && !failed {
            items.push(RunItem {
                name: format!("{package}::{path}"),
                outcome: ItemOutcome::Fail,
                reason: Some(reason(file.message.as_deref().unwrap_or_default())),
                error_code: None,
            });
        }
    }
    Ok(items)
}

/// What an error says, up to its stack, on one line and without its colours.
fn reason(message: &str) -> String {
    let plain = uncoloured(message);
    let lines = plain.lines().map(str::trim);
    let said: Vec<&str> = lines
        .filter(|l| !l.is_empty() && !l.starts_with('●'))
        .take_while(|l| !l.starts_with("at "))
        .collect();
    let said = said.join(" ");
    match said.char_indices().nth(400) {
        _ if said.is_empty() => "failed".into(),
        Some((end, _)) => format!("{}…", &said[..end]),
        None => said,
    }
}

pub(crate) fn uncoloured(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("\u{1b}[") {
        out.push_str(&rest[..at]);
        let code = &rest[at + 2..];
        let end = code.find(|c: char| c.is_ascii_alphabetic());
        rest = end.map_or("", |end| &code[end + 1..]);
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A runner may name a file by another spelling of its directory than the
    /// one Spul has: through a link, or on Windows without `\\?\` or with a
    /// short name such as `RUNNER~1`.
    #[test]
    fn a_test_is_named_by_its_file_in_the_package_however_its_directory_is_spelled() {
        let temp = tempfile::tempdir().unwrap();
        let package = temp.path().join("app");
        std::fs::create_dir_all(package.join("src")).unwrap();
        std::fs::write(package.join("src/app.test.ts"), "").unwrap();
        let other = crate::system::other_name_of(&package, &temp.path().join("link"));
        let report = serde_json::json!({ "testResults": [{
            "name": other.join("src/app.test.ts").to_string_lossy().replace('\\', "/"),
            "status": "passed",
            "assertionResults": [{ "ancestorTitles": [], "title": "adds", "status": "passed" }],
        }] });
        let dir = package.canonicalize().unwrap();
        let items = parse(&report.to_string(), "app", &dir).unwrap();
        assert_eq!(items[0].name, "app::src/app.test.ts > adds");
    }

    /// A test file that is itself a link keeps its own name.
    #[cfg(unix)]
    #[test]
    fn a_test_file_that_is_a_link_is_named_by_the_link() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let temp = temp.path().canonicalize().unwrap();
        std::fs::create_dir_all(temp.join("app/src")).unwrap();
        std::fs::write(temp.join("shared.test.ts"), "").unwrap();
        symlink(temp.join("shared.test.ts"), temp.join("app/src/a.test.ts")).unwrap();
        symlink(temp.join("app"), temp.join("link")).unwrap();
        for (runner, spul) in [("app", "link"), ("link", "app")] {
            let report = serde_json::json!({ "testResults": [{
                "name": temp.join(runner).join("src/a.test.ts"),
                "status": "passed",
                "assertionResults": [{ "ancestorTitles": [], "title": "adds", "status": "passed" }],
            }] });
            let items = parse(&report.to_string(), "app", &temp.join(spul)).unwrap();
            assert_eq!(items[0].name, "app::src/a.test.ts > adds");
        }
    }
}
