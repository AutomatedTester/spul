use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

/// `spul`, held to nothing by a daemon that runs these tests.
fn spul() -> Command {
    let mut spul = Command::new(env!("CARGO_BIN_EXE_spul"));
    spul.env_remove("SPUL_CAPABILITIES")
        .env_remove("SPUL_RECORD_TAPES");
    spul
}

#[test]
fn version_prints_the_crate_version() {
    let out = spul().arg("--version").output().unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().trim(),
        format!("spul {}", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn mock_server_reports_the_address_it_listens_on() {
    let mut child = spul()
        .args(["mock-server", "--listen", "127.0.0.1:0"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(
        line.starts_with("spul mock server listening on ws://127.0.0.1:"),
        "got {line:?}"
    );
}

#[test]
fn tapes_check_with_no_tapes_says_so_and_passes() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("spul.toml"), "").unwrap();
    let out = spul()
        .args(["tapes", "check"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "no tapes to check\n"
    );
}

#[test]
fn tapes_check_reports_a_file_that_is_not_a_tape_as_a_tool_error() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("spul.toml"), "").unwrap();
    let tapes = dir.path().join("e2e/tapes");
    std::fs::create_dir_all(&tapes).unwrap();
    std::fs::write(tapes.join("t.json"), "{\"version\": 1}").unwrap();
    let out = spul()
        .args(["tapes", "check"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.replace('\\', "/").contains("e2e/tapes/t.json"), "{err}");
}

#[test]
fn tapes_check_of_a_path_that_is_not_there_is_a_bad_request() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("spul.toml"), "").unwrap();
    let out = spul()
        .args(["tapes", "check", "e2e/tapes/nope.json"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
}

#[test]
fn tapes_check_reports_every_bad_tape_not_just_the_first() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("spul.toml"), "").unwrap();
    let tapes = dir.path().join("e2e/tapes");
    std::fs::create_dir_all(&tapes).unwrap();
    std::fs::write(tapes.join("a.json"), "{\"version\": 1}").unwrap();
    std::fs::write(tapes.join("b.json"), "not json").unwrap();
    let out = spul()
        .args(["tapes", "check"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("a.json") && err.contains("b.json"), "{err}");
}

#[test]
fn tapes_check_names_the_requests_it_does_not_send_again() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("spul.toml"), "").unwrap();
    let tapes = dir.path().join("e2e/tapes");
    std::fs::create_dir_all(&tapes).unwrap();
    let entry = |method: &str, url: &str| serde_json::json!({"request": {"method": method, "url": url}, "response": {"status": 200}});
    let mail = "https://api.mail.test/email";
    let tape = serde_json::json!({
        "version": 1, "test": "t", "recorded_at": "2026-12-20T15:00:00Z",
        "entries": [entry("GET", mail), entry("POST", "{app}/cart"), entry("POST", mail)],
    });
    std::fs::write(tapes.join("t.json"), tape.to_string()).unwrap();
    // With no browser it sends nothing, and still says which it would not.
    let out = spul()
        .args(["tapes", "check"])
        .env("SPUL_BROWSER", "chrome")
        .env("SPUL_CHROMEDRIVER", dir.path().join("none"))
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        format!("e2e/tapes/t.json #2 POST {mail}: not sent again, as its source may act on it\n")
    );
}

/// Stops a child process even when the test panics.
struct Stop(std::process::Child);

impl Drop for Stop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The mock server on a free port, and its URL.
fn mock_daemon() -> (Stop, String) {
    let mut server = Stop(
        spul()
            .args(["mock-server", "--listen", "127.0.0.1:0"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut line = String::new();
    BufReader::new(server.0.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let url = line.trim().rsplit(' ').next().unwrap().to_string();
    (server, url)
}

fn json_of(bytes: &[u8]) -> serde_json::Value {
    serde_json::from_slice(bytes)
        .unwrap_or_else(|e| panic!("{e}: {:?}", String::from_utf8_lossy(bytes)))
}

#[test]
fn a_method_command_prints_its_result_as_json() {
    let (_server, url) = mock_daemon();
    let out = spul()
        .args(["session", "new", "--json", "--daemon", &url])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        json_of(&out.stdout),
        serde_json::json!({"session": "mock-session-1", "run": "mock-run-1"})
    );
}

#[test]
fn options_are_params_with_dashes_and_numbers_and_json_are_parsed() {
    // The daemon checks params against the schema, so a number sent as a
    // string or an array sent as text would come back invalid_params.
    let (_server, url) = mock_daemon();
    let out = spul()
        .args([
            "tree",
            "get",
            "--session",
            "s1",
            "--max-bytes",
            "4096",
            "--depth",
            "2",
        ])
        .args(["--json", "--daemon", &url])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(json_of(&out.stdout)["version"], 1);

    let out = spul()
        .args(["session", "new", "--capabilities", r#"["fork","promote"]"#])
        .args(["--test=checkout pays", "--json", "--daemon", &url])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
}

#[test]
fn a_protocol_error_prints_as_the_protocols_error_with_json() {
    let (_server, url) = mock_daemon();
    let out = spul()
        .args(["session", "new", "--capabilities", r#"["nope"]"#])
        .args(["--json", "--daemon", &url])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let error = json_of(&out.stdout);
    assert_eq!(error["data"]["kind"], "invalid_params", "{error}");
    assert_eq!(error["code"], -32602);
}

#[test]
fn an_unknown_option_is_a_bad_request_that_lists_the_options() {
    let out = spul()
        .args([
            "session",
            "new",
            "--bogus",
            "1",
            "--daemon",
            "ws://127.0.0.1:9",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let said = String::from_utf8(out.stderr).unwrap();
    assert!(said.contains("--bogus"), "{said}");
    assert!(
        said.contains("--capabilities") && said.contains("--test"),
        "{said}"
    );
}

#[test]
fn a_method_command_has_help_from_the_schema() {
    let out = spul()
        .args(["clock", "advance", "--help"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let said = String::from_utf8(out.stdout).unwrap();
    assert!(said.contains("spul clock advance"), "{said}");
    assert!(
        said.contains("--session") && said.contains("--ms") && said.contains("--to"),
        "{said}"
    );
    assert!(said.contains("--json"), "{said}");
}

#[test]
fn the_top_level_help_lists_every_method_command() {
    let out = spul().arg("--help").output().unwrap();
    let said = String::from_utf8(out.stdout).unwrap();
    // Apps on a phone cannot be tested yet.
    assert!(said.starts_with("Build and test web apps\n"), "{said}");
    for command in [
        "session new",
        "timeline diverge",
        "app lifecycle",
        "graph gaps",
    ] {
        assert!(said.contains(command), "{command}: {said}");
    }
}

#[test]
fn test_run_without_json_prints_the_run_summary() {
    let (_server, url) = mock_daemon();
    let out = spul()
        .args(["test", "run", "--selection", "all", "--daemon", &url])
        .output()
        .unwrap();
    // The mock's run has no items, so it passes with nothing to list.
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "test mock-run-1: pass (no items)\n"
    );
}

#[test]
fn the_short_commands_keep_their_meaning() {
    let (_server, url) = mock_daemon();
    let out = spul()
        .args(["diverge", "mock-run-1", "--daemon", &url])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(String::from_utf8(out.stdout)
        .unwrap()
        .contains("matches r0"));
}

#[test]
fn a_text_param_defined_in_another_schema_file_is_taken_as_text() {
    // snapshot.restore's id is timeline.schema.json's Hash, a string.
    let (_server, url) = mock_daemon();
    let id = format!("sha256:{}", "ab".repeat(32));
    let out = spul()
        .args(["snapshot", "restore", "--session", "s1", "--id", &id])
        .args(["--json", "--daemon", &url])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
}

#[cfg(unix)]
#[test]
fn an_argument_that_is_not_utf8_is_not_a_crash() {
    use std::os::unix::ffi::OsStrExt;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("spul.toml"), "").unwrap();
    let out = spul()
        .args(["tapes", "check"])
        .arg(std::ffi::OsStr::from_bytes(b"\xff"))
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
}

/// `spul mcp` speaks MCP on stdin and stdout and forwards each tool call
/// to the daemon `--daemon` names, here the mock server.
#[test]
fn mcp_forwards_tool_calls_to_the_daemon() {
    use std::io::Write;

    let (_server, url) = mock_daemon();

    let mut mcp = spul()
        .args(["mcp", "--daemon", &url])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = mcp.stdin.take().unwrap();
    let mut stdout = BufReader::new(mcp.stdout.take().unwrap());
    let mut ask = |request: serde_json::Value| {
        writeln!(stdin, "{request}").unwrap();
        let mut reply = String::new();
        stdout.read_line(&mut reply).unwrap();
        serde_json::from_str::<serde_json::Value>(&reply).unwrap()
    };

    let init = ask(
        serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-06-18", "capabilities": {}}}),
    );
    assert_eq!(init["result"]["serverInfo"]["name"], "spul", "{init}");

    let created = ask(
        serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "session_new", "arguments": {}}}),
    );
    assert_eq!(created["result"]["isError"], false, "{created}");
    assert_eq!(
        created["result"]["structuredContent"]["session"],
        "mock-session-1"
    );

    // The daemon checks params; its error comes back whole.
    let refused = ask(
        serde_json::json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": {"name": "session_new", "arguments": {"bogus": 1}}}),
    );
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    let error: serde_json::Value =
        serde_json::from_str(refused["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(error["data"]["kind"], "invalid_params");

    drop(stdin);
    assert!(mcp.wait().unwrap().success());
}

/// A run's timings say what each call and each tool command took, also
/// those of a daemon that a test starts itself.
#[test]
fn a_timings_file_holds_a_line_for_each_call_and_command() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("timings.jsonl");
    std::fs::write(dir.path().join("spul.toml"), "").unwrap();
    std::fs::write(
        dir.path().join("package.json"),
        r#"{"name":"root","private":true,"workspaces":["app"]}"#,
    )
    .unwrap();
    std::fs::create_dir(dir.path().join("app")).unwrap();
    std::fs::write(
        dir.path().join("app/package.json"),
        r#"{"name":"@x/a","scripts":{"test":"node --test"}}"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("app/a.test.js"),
        "const { test } = require('node:test');\n\
         const { spawnSync } = require('node:child_process');\n\
         test('asks a daemon of its own', () => {\n\
           spawnSync(process.env.SPUL_BIN, ['timeline', 'query', '--run', 'none'], { stdio: 'ignore' });\n\
         });\n",
    )
    .unwrap();
    let out = spul()
        .args(["test"])
        .current_dir(dir.path())
        // The test runs in the package, and writes to the same file.
        .env("SPUL_TIMINGS_FILE", "timings.jsonl")
        .env("SPUL_BIN", env!("CARGO_BIN_EXE_spul"))
        .output()
        .unwrap();
    let lines: Vec<serde_json::Value> = std::fs::read_to_string(&file)
        .unwrap_or_else(|e| panic!("{e}: {out:?}"))
        .lines()
        .map(|line| json_of(line.as_bytes()))
        .collect();
    let call = |name: &str| {
        lines
            .iter()
            .find(|line| line["call"] == name)
            .unwrap_or_else(|| panic!("no {name} in {lines:?}"))
    };
    let run = call("test.run");
    let command = lines
        .iter()
        .find(|line| {
            line["command"]
                .as_str()
                .is_some_and(|c| c.starts_with("npm "))
        })
        .unwrap_or_else(|| panic!("no npm command in {lines:?}"));
    assert!(run["ms"].as_f64() >= command["ms"].as_f64(), "{lines:?}");
    assert!(run["at"].as_f64() <= command["at"].as_f64(), "{lines:?}");
    assert_eq!(run["pid"], command["pid"], "the daemon ran it");
    assert_eq!(run["round_trips"], serde_json::json!([0, 0]));
    assert_eq!(run["browser_starts"], serde_json::json!([0, 0]));
    assert_ne!(call("timeline.query")["pid"], run["pid"]);
    let last = lines.last().unwrap();
    assert_eq!(last["end"], true, "{last}");
    assert_eq!(last["pid"], run["pid"]);

    let out = spul().arg("timings").arg(&file).output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(said.contains("test.run"), "{said}");
    assert!(
        said.contains(command["command"].as_str().unwrap()),
        "{said}"
    );
}

#[test]
fn timings_of_a_file_that_is_not_there_is_a_bad_request() {
    let out = spul().args(["timings", "absent.jsonl"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("absent.jsonl"));
}

/// A package whose one test does `body`, in a repository of its own.
fn package(scripts: &str, body: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
    write(
        "package.json",
        &format!(r#"{{"name":"app","type":"module","scripts":{{{scripts}}}}}"#),
    );
    write(
        "app.test.js",
        &format!("import {{ test }} from \"node:test\";\ntest(\"opens\", (t) => {{ {body} }});\n"),
    );
    dir
}

#[test]
fn a_test_that_could_not_run_is_never_a_pass() {
    let dir = package(
        r#""test":"node --test""#,
        r#"t.todo("tool_error: no browser");"#,
    );
    let out = spul().arg("test").current_dir(dir.path()).output().unwrap();
    let said = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(3), "{said}");
    assert!(said.contains("tool_error app::opens: no browser"), "{said}");
    assert!(said.contains(": tool_error (1 could not run)"), "{said}");
}

#[test]
fn a_test_run_with_no_tests_says_what_to_add() {
    let dir = package("", "");
    let out = spul().arg("test").current_dir(dir.path()).output().unwrap();
    let said = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(3), "{said}");
    assert!(said.contains("\"test\" script"), "{said}");
    assert!(said.contains("\nerror[no-tests]: found no tests"), "{said}");
    assert!(
        said.ends_with("\n  more: spul explain no-tests\n"),
        "{said}"
    );
}

#[test]
fn a_test_run_prints_each_items_code_and_where_it_is_explained_once() {
    let dir = package(
        r#""test":"node --test""#,
        r#"t.todo("tool_error: error[no-browser]: found none"); });
test("pays", () => { throw new Error("error[element-not-found]: no button"); });
test("ships", () => { throw new Error("error[element-not-found]: no link"); });
test("later", () => { throw new Error("error[from-a-newer-spul]: what is new");"#,
    );
    let out = spul().arg("test").current_dir(dir.path()).output().unwrap();
    let said = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{said}");
    for line in [
        "tool_error app::opens: error[no-browser]: found none",
        "fail       app::pays: error[element-not-found]: no button",
        "fail       app::ships: error[element-not-found]: no link",
        "fail       app::later: error[from-a-newer-spul]: what is new",
    ] {
        assert!(said.contains(line), "no {line:?} in {said}");
    }
    let end = "(3 failed, 1 could not run)\n  more: spul explain element-not-found\n  \
               more: spul explain no-browser\n";
    assert!(said.ends_with(end), "{said}");
}

/// A package with more tests than fit in one of the daemon's replies, the
/// last of which fails.
fn many_tests() -> tempfile::TempDir {
    package(
        r#""test":"node --test""#,
        r#"});
for (let n = 1; n <= 400; n++) test(`${n} ${"long ".repeat(200)}`, () => {});
test("the last", () => { throw new Error("no button");"#,
    )
}

#[test]
fn a_run_too_long_for_one_reply_is_printed_whole() {
    for command in [
        &["test"][..],
        &["ci"],
        &["test", "run", "--selection", "all"],
    ] {
        let dir = many_tests();
        let out = spul()
            .args(command)
            .current_dir(dir.path())
            .output()
            .unwrap();
        let said = String::from_utf8(out.stdout).unwrap();
        let end = said.lines().last().unwrap_or_default();
        assert_eq!(out.status.code(), Some(1), "{command:?}: {end}");
        assert!(
            end.contains("fail (401 passed, 1 failed)"),
            "{command:?}: {end}"
        );
        assert!(
            said.contains("fail       app::the last: "),
            "{command:?}: {end}"
        );
    }
}

#[test]
fn a_run_cut_to_the_bytes_asked_for_says_that_there_is_more() {
    let dir = many_tests();
    let out = spul()
        .args(["test", "run", "--selection", "all", "--max-bytes", "4000"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    let said = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(
        said.ends_with("\n  not all of it is listed: the daemon cut the rest\n"),
        "{said}"
    );
}

/// Runs `spul test` with `args` in `dir`, for its exit code and all it says.
fn test_in(dir: &std::path::Path, args: &[&str]) -> (Option<i32>, String) {
    let mut command = spul();
    let out = command.arg("test").args(args).current_dir(dir).output();
    let out = out.unwrap();
    let said = [out.stdout, out.stderr].concat();
    (out.status.code(), String::from_utf8(said).unwrap())
}

#[test]
fn one_file_one_test_or_what_failed_can_be_run() {
    let dir = package(r#""test":"node --test""#, "throw new Error(\"torn\");");
    std::fs::create_dir(dir.path().join("more")).unwrap();
    let more = "import { test } from \"node:test\";\ntest(\"closes\", () => {});\n\
                test(\"closes again\", () => {});\n";
    std::fs::write(dir.path().join("more/more.test.js"), more).unwrap();
    // The root is found from a directory below it too.
    std::fs::write(dir.path().join("spul.toml"), "").unwrap();
    let below = dir.path().join("more");

    let (code, said) = test_in(&below, &["more.test.js"]);
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains("2 passed"), "{said}");
    let (code, said) = test_in(dir.path(), &["--name", "app::closes"]);
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains("1 passed"), "{said}");
    let (code, said) = test_in(&below, &["../app.test.js", "."]);
    assert_eq!(code, Some(1), "{said}");
    assert!(said.contains("2 passed, 1 failed"), "{said}");
    let (code, said) = test_in(dir.path(), &["--last-failed"]);
    assert_eq!(code, Some(1), "{said}");
    assert!(
        said.contains("1 failed") && !said.contains("passed"),
        "{said}"
    );
}

/// Each of two test files waits until the other runs, which the script's own
/// count does not let it.
#[test]
fn the_count_of_workers_takes_the_place_of_the_script_s() {
    let meets = |own: &str, other: &str| {
        format!(
            r#"
import {{ test }} from "node:test";
import {{ existsSync, writeFileSync }} from "node:fs";
import {{ setTimeout as later }} from "node:timers/promises";
test("meets {other}", async () => {{
  writeFileSync("node_modules/{own}", "");
  for (let i = 0; i < 200; i++) {{
    if (existsSync("node_modules/{other}")) return;
    await later(25);
  }}
  throw new Error("{own} ran alone");
}});
"#
        )
    };
    for (command, count, code) in [("test", "2", 0), ("ci", "2", 0), ("test", "1", 1)] {
        let dir = package(r#""test":"node --test --test-concurrency=1""#, "");
        std::fs::create_dir_all(dir.path().join("node_modules")).unwrap();
        for (own, other) in [("one", "two"), ("two", "one")] {
            let file = dir.path().join(format!("{own}.test.js"));
            std::fs::write(file, meets(own, other)).unwrap();
        }
        let out = spul()
            .args([command, "--workers", count])
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{command} {count}: {out:?}");
    }
    let dir = package(r#""test":"node --test""#, "");
    let (code, said) = test_in(dir.path(), &["--workers", "0"]);
    assert_eq!(code, Some(2), "{said}");
}

#[test]
fn machines_share_the_tests_by_the_shard_each_is_given() {
    let dir = package(r#""test":"node --test""#, "");
    for name in ["cart", "pay"] {
        let test =
            format!("import {{ test }} from \"node:test\";\ntest(\"{name}\", () => {{}});\n");
        std::fs::write(dir.path().join(format!("{name}.test.js")), test).unwrap();
    }
    let (code, said) = test_in(dir.path(), &["--shard", "1/2"]);
    assert_eq!(code, Some(0), "{said}");
    assert!(
        said.contains("app::opens") && said.contains("app::pay"),
        "{said}"
    );
    assert!(!said.contains("app::cart"), "{said}");
    let out = spul()
        .args(["ci", "--shard", "2/2"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    let said = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(0), "{said}");
    assert!(
        said.contains("app::cart") && !said.contains("app::pay"),
        "{said}"
    );
    // More machines than files is no failure of the last.
    let (code, said) = test_in(dir.path(), &["--shard", "4/4"]);
    assert_eq!(code, Some(0), "{said}");
    assert!(
        said.contains("none of the tests to run are in this part"),
        "{said}"
    );
    for wrong in ["0/2", "3/2", "2"] {
        let (code, said) = test_in(dir.path(), &["--shard", wrong]);
        assert_eq!(code, Some(2), "{said}");
        assert!(said.contains("such as 1/4"), "{said}");
    }
}

#[test]
fn a_choice_of_no_tests_says_why() {
    let dir = package(r#""test":"node --test""#, "");
    let (code, said) = test_in(dir.path(), &["--name", "shuts"]);
    assert_eq!(code, Some(3), "{said}");
    let why = "error[no-tests]: no test's name contains \"shuts\"";
    assert!(said.contains(why), "{said}");
    let (code, said) = test_in(dir.path(), &["--last-failed"]);
    assert_eq!(code, Some(3), "{said}");
    assert!(said.contains("no test failed when it last ran"), "{said}");
    let (code, said) = test_in(dir.path(), &["gone.test.js"]);
    assert_eq!(code, Some(2), "{said}");
    assert!(said.contains("there is no gone.test.js"), "{said}");
    let (code, said) = test_in(dir.path(), &["--last-failed", "--affected"]);
    assert_eq!(code, Some(2), "{said}");
}

#[test]
fn a_browser_with_a_window_is_for_a_daemon_of_the_commands_own() {
    let dir = package(r#""test":"node --test""#, "");
    let (code, said) = test_in(dir.path(), &["--headed", "--daemon", "ws://127.0.0.1:7777"]);
    assert_eq!(code, Some(2), "{said}");
    assert!(said.contains("spul up --headed"), "{said}");
    // There is nothing to slow down for when nobody can see it.
    let (code, said) = test_in(dir.path(), &["--slow", "100"]);
    assert_eq!(code, Some(2), "{said}");
    assert!(said.contains("--headed"), "{said}");
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn a_window_on_a_machine_with_no_screen_is_refused_before_any_test_runs() {
    let dir = package(r#""test":"node --test""#, "");
    let out = spul()
        .args(["test", "--headed"])
        .current_dir(dir.path())
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("no screen"), "{said}");
    assert!(said.contains("xvfb-run"), "{said}");
    assert!(out.stdout.is_empty(), "{out:?}");
}
