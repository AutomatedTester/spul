//! `spul record`: another tool's browser tests, recorded as they are.
//!
//! The command under test here is a small WebDriver client, so these need
//! Node.js, and the browser that Spul's other browser tests need. Without the
//! browser they say so and pass, unless `SPUL_REQUIRE_BROWSER` is set.

use std::process::{Command, Output};

use serde_json::Value;
use spul_browser::browser::{BrowserKind, LaunchOptions};

/// Opens a page in a session of its own, then does what `then` says.
fn suite(then: &str) -> String {
    format!(
        r#"
const at = process.env.SPUL_WEBDRIVER_URL;
const send = async (method, path, body) => {{
  const reply = await fetch(new URL(path, at), {{ method, body: body && JSON.stringify(body) }});
  const {{ value }} = await reply.json();
  if (!reply.ok) throw new Error(JSON.stringify(value));
  return value;
}};
const open = async () => {{
  const {{ sessionId }} = await send("POST", "/session", {{ capabilities: {{}} }});
  await send("POST", `/session/${{sessionId}}/url`, {{ url: "data:text/html,<title>Shop</title>" }});
  return sessionId;
}};
const close = (id) => send("DELETE", `/session/${{id}}`);
(async () => {{ {then} }})().catch((e) => {{ console.error(e); process.exit(70); }});
"#
    )
}

/// What `spul record` made of a suite, and the directory it ran in. `None`
/// where there is no browser.
fn record(then: &str) -> Option<(Output, tempfile::TempDir)> {
    record_script(&suite(then))
}

/// Like [`record`], of any script.
fn record_script(script: &str) -> Option<(Output, tempfile::TempDir)> {
    if LaunchOptions::from_env().is_none() {
        assert!(
            std::env::var_os("SPUL_REQUIRE_BROWSER").is_none(),
            "SPUL_REQUIRE_BROWSER is set but no browser driver was found"
        );
        eprintln!("skipped: no browser driver");
        return None;
    }
    let repo = tempfile::tempdir().unwrap();
    std::fs::write(repo.path().join("spul.toml"), "").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spul"))
        .current_dir(repo.path())
        .args(["record", "--", "node", "-e", script])
        .output()
        .unwrap();
    Some((out, repo))
}

/// The runs recorded in `repo`, by their records.
fn runs(repo: &tempfile::TempDir) -> Vec<Value> {
    let runs = repo.path().join("target/spul/timelines/runs");
    let Ok(runs) = std::fs::read_dir(runs) else {
        return Vec::new();
    };
    runs.map(|run| {
        let text = std::fs::read_to_string(run.unwrap().path().join("run.json")).unwrap();
        serde_json::from_str(&text).unwrap()
    })
    .collect()
}

/// The events of each run recorded in `repo`.
fn events(repo: &tempfile::TempDir) -> Vec<String> {
    let all = repo.path().join("target/spul/timelines/runs");
    let of = |run: Value| {
        let run = all.join(run["id"].as_str().unwrap());
        std::fs::read_to_string(run.join("events.jsonl")).unwrap()
    };
    runs(repo).into_iter().map(of).collect()
}

#[test]
fn each_session_of_the_command_is_a_run() {
    let Some((out, repo)) = record("await close(await open()); await close(await open());") else {
        return;
    };
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let runs = runs(&repo);
    assert_eq!(runs.len(), 2, "{runs:?}");
    let said = String::from_utf8(out.stdout).unwrap();
    for run in runs {
        assert_eq!(run["outcome"], "pass");
        let id = run["id"].as_str().unwrap();
        assert!(said.contains(id), "{said}");
        let events = repo.path().join("target/spul/timelines/runs").join(id);
        let events = std::fs::read_to_string(events.join("events.jsonl")).unwrap();
        assert!(events.contains("<title>Shop</title>"), "{events}");
    }
}

#[test]
fn a_command_that_fails_keeps_its_exit_code_and_its_runs_fail() {
    let Some((out, repo)) = record("await close(await open()); process.exit(5);") else {
        return;
    };
    assert_eq!(out.status.code(), Some(5), "{out:?}");
    let outcomes: Vec<Value> = runs(&repo).iter().map(|r| r["outcome"].clone()).collect();
    assert_eq!(outcomes, ["fail"]);
}

#[test]
fn a_session_the_command_leaves_open_ends_with_it() {
    let Some((out, repo)) = record("await open(); process.exit(0);") else {
        return;
    };
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let outcomes: Vec<Value> = runs(&repo).iter().map(|r| r["outcome"].clone()).collect();
    assert_eq!(outcomes, ["pass"]);
}

/// Records `then` in the browsers of a Grid, for which another recording of
/// Spul stands in: gives what came of both, the Grid's first. No browser can
/// be started for the one that has the Grid.
fn record_on_a_grid(then: &str) -> Option<[(Output, tempfile::TempDir); 2]> {
    let repo = tempfile::tempdir().unwrap();
    std::fs::write(repo.path().join("spul.toml"), "").unwrap();
    let spawn = format!(
        r#"
const none = {{ SPUL_CHROMEDRIVER: "/none", SPUL_CHROME: "/none", SPUL_FIREFOX: "/none", SPUL_GECKODRIVER: "/none" }};
const args = ["record", "--grid", process.env.SPUL_WEBDRIVER_URL, "--", "node", "-e", {suite}];
const {{ status, stdout, stderr }} = require("node:child_process").spawnSync({spul}, args, {{
  cwd: {cwd}, env: {{ ...process.env, ...none }},
}});
process.stdout.write(stdout);
process.stderr.write(stderr);
process.exit(status);
"#,
        suite = Value::from(suite(then)),
        spul = Value::from(env!("CARGO_BIN_EXE_spul")),
        cwd = Value::from(repo.path().to_str().unwrap()),
    );
    let (out, grid) = record_script(&spawn)?;
    Some([(out.clone(), grid), (out, repo)])
}

#[test]
fn a_session_runs_in_a_browser_of_the_grid() {
    let Some([(out, grid), (_, repo)]) = record_on_a_grid("await close(await open());") else {
        return;
    };
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(runs(&grid).len(), 1, "{out:?}");
    let events = events(&repo);
    assert_eq!(events.len(), 1, "{out:?}");
    assert!(events[0].contains("<title>Shop</title>"), "{}", events[0]);
    assert!(events[0].contains(r#""stream":"frame""#), "{}", events[0]);
}

/// Nobody else would: Spul has no process there to stop.
#[test]
fn a_session_left_open_on_the_grid_is_deleted_there() {
    let Some([(out, grid), (_, repo)]) = record_on_a_grid("await open(); process.exit(5);") else {
        return;
    };
    assert_eq!(out.status.code(), Some(5), "{out:?}");
    assert_eq!(events(&repo).len(), 1, "{out:?}");
    let events = events(&grid);
    assert!(events[0].contains(r#""method":"DELETE""#), "{}", events[0]);
}

#[test]
fn a_grid_that_is_not_there_is_named() {
    let repo = tempfile::tempdir().unwrap();
    std::fs::write(repo.path().join("spul.toml"), "").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spul"))
        .current_dir(repo.path())
        .args(["record", "--grid", "http://ada:secret@127.0.0.1:1", "--"])
        .args(["node", "-e", &suite("await open();")])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(70), "{out:?}");
    let said = String::from_utf8(out.stderr).unwrap();
    assert!(said.contains("cannot reach 127.0.0.1:1"), "{said}");
    assert!(!said.contains("secret"), "{said}");
}

/// The address may hold a password, and a CI log keeps what is printed.
#[test]
fn a_grid_address_that_is_refused_is_not_printed() {
    for address in ["https://ada:secret@grid", "http://ada:sec#ret@grid"] {
        let out = Command::new(env!("CARGO_BIN_EXE_spul"))
            .args(["record", "--grid", address, "--", "node"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        let said = String::from_utf8(out.stderr).unwrap();
        assert!(said.contains("--grid") && !said.contains("sec"), "{said}");
    }
}

/// Its tests may have passed, but in a browser that Spul never saw.
#[test]
fn a_command_that_opens_no_session_here_is_a_tool_error() {
    let Some((out, repo)) = record("") else {
        return;
    };
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    let said = String::from_utf8(out.stderr).unwrap();
    assert!(said.contains("SPUL_WEBDRIVER_URL"), "{said}");
    assert_eq!(runs(&repo), Vec::<Value>::new());
}

#[test]
fn a_command_that_is_not_there_is_named() {
    let Some((_, repo)) = record("") else {
        return;
    };
    let out = Command::new(env!("CARGO_BIN_EXE_spul"))
        .current_dir(repo.path())
        .args(["record", "--", "no-such-suite"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let said = String::from_utf8(out.stderr).unwrap();
    assert!(said.contains("no-such-suite"), "{said}");
}

/// It asked Spul, so its settings are right: what is wrong is said instead.
#[test]
fn a_session_that_could_not_start_says_why() {
    let then = r#"
      const other = { alwaysMatch: { browserName: "netscape" } };
      for (const _ of [1, 2]) await send("POST", "/session", { capabilities: other }).catch(() => {});
    "#;
    let Some((out, _)) = record(then) else {
        return;
    };
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    let said = String::from_utf8(out.stderr).unwrap();
    assert_eq!(said.matches("could not start").count(), 1, "{said}");
    assert!(!said.contains("opened no browser session"), "{said}");
}

#[cfg(unix)]
#[test]
fn a_command_that_a_signal_ends_has_the_code_a_shell_gives_it() {
    let Some((out, _)) = record("await open(); process.kill(process.pid, 'SIGKILL');") else {
        return;
    };
    assert_eq!(out.status.code(), Some(128 + 9), "{out:?}");
}

/// `npx` starts the suite's runner, and that its workers.
#[cfg(unix)]
#[test]
fn stopping_spul_stops_what_the_command_started() {
    let then = r#"
      await open();
      const { spawn } = require("node:child_process");
      spawn("sh", ["-c", "echo started; sleep 20; echo survived"], { stdio: "inherit" });
      await new Promise((done) => setTimeout(done, 60_000));
    "#;
    stop(then, &["started\n"]);
}

/// The second time is for a command that does not stop when it is asked.
#[cfg(unix)]
#[test]
fn stopping_spul_twice_stops_at_once() {
    let then = r#"
      await open();
      process.on("SIGTERM", () => console.log("asked"));
      setTimeout(() => console.log("survived"), 9_000);
      console.log("started");
    "#;
    stop(then, &["started\n", "asked\n"]);
}

/// Records a suite, and stops Spul each time that the suite says one of
/// `says`. All has to have ended before the suite can say "survived".
#[cfg(unix)]
fn stop(then: &str, says: &[&str]) {
    use std::io::{BufRead, BufReader, Read};
    if record("").is_none() {
        return;
    }
    let repo = tempfile::tempdir().unwrap();
    std::fs::write(repo.path().join("spul.toml"), "").unwrap();
    let mut spul = Command::new(env!("CARGO_BIN_EXE_spul"))
        .current_dir(repo.path())
        .args(["record", "--", "node", "-e", &suite(then)])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = BufReader::new(spul.stdout.take().unwrap());
    for say in says {
        let mut line = String::new();
        out.read_line(&mut line).unwrap();
        assert_eq!(line, *say);
        let killed = Command::new("kill")
            .args(["-TERM", &spul.id().to_string()])
            .status();
        assert!(killed.unwrap().success());
    }
    // Everything that could write to it has ended by then.
    let mut rest = String::new();
    out.read_to_string(&mut rest).unwrap();
    assert!(!rest.contains("survived"), "{rest}");
    assert_eq!(spul.wait().unwrap().code(), Some(128 + 15));
    let outcomes: Vec<Value> = runs(&repo).iter().map(|r| r["outcome"].clone()).collect();
    assert_eq!(outcomes, ["tool_error"]);
}

#[test]
fn a_suite_for_another_browser_is_told_how_to_record_it() {
    let then = r#"
      const caps = { alwaysMatch: { browserName: "firefox" }, firstMatch: [] };
      await send("POST", "/session", { capabilities: caps }).catch(() => {});
    "#;
    let Some((out, _)) = record(then) else {
        return;
    };
    if LaunchOptions::from_env().unwrap().browser == BrowserKind::Firefox {
        return;
    }
    let said = String::from_utf8(out.stderr).unwrap();
    assert!(said.contains("SPUL_BROWSER=firefox"), "{said}");
}

/// Cypress starts the driver that `GECKODRIVER_PATH` names, on a port it
/// picks, and has no setting for one that runs already.
#[test]
fn a_command_that_starts_geckodriver_starts_one_that_leads_to_spul() {
    let then = r#"
      const { spawn } = require("node:child_process");
      const { createServer } = require("node:net");
      const port = await new Promise((done) => {
        const free = createServer().listen(0, "127.0.0.1", () => {
          const { port } = free.address();
          free.close(() => done(port));
        });
      });
      const args = ["--host=127.0.0.1", "--websocket-port=0", `--port=${port}`];
      const driver = spawn(process.env.GECKODRIVER_PATH, args, { stdio: ["ignore", "pipe", "inherit"] });
      await new Promise((listening) => driver.stdout.once("data", listening));
      const there = `http://127.0.0.1:${port}/session`;
      const body = JSON.stringify({ capabilities: {} });
      const { value } = await (await fetch(there, { method: "POST", body })).json();
      await fetch(`${there}/${value.sessionId}`, { method: "DELETE" });
      process.exit();
    "#;
    let Some((out, repo)) = record(then) else {
        return;
    };
    if LaunchOptions::from_env().unwrap().browser != BrowserKind::Firefox {
        // A suite that starts a Firefox of its own still can.
        assert_eq!(out.status.code(), Some(70), "{out:?}");
        return;
    }
    // Reading its output waited for the driver, which nothing stopped.
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(runs(&repo).len(), 1);
}
