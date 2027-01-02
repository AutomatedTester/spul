//! `spul up` and the thin clients: build, test, ci, query and diverge. Each client
//! test points the binary at a daemon running a fake engine in this process,
//! so it checks what the CLI sends and how it reports what comes back.

use std::{
    io::{BufRead, BufReader},
    net::SocketAddr,
    process::{Command, Output, Stdio},
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use spul_daemon::{
    engine::{Engine, EngineResult},
    Daemon,
};
use spul_protocol::{
    protocol::{
        BuildRunParams, Capability, DivergeParams, DivergeResult, Error, ErrorKind, GapList,
        GraphGapsParams, GraphGapsResult, ItemOutcome, RunItem, TestRunParams, TimelineQueryParams,
    },
    timeline::{Event, Stream},
};
use tokio_tungstenite::tungstenite::Message;

/// `spul`, held to nothing by a daemon that runs these tests.
fn spul() -> Command {
    let mut spul = Command::new(env!("CARGO_BIN_EXE_spul"));
    spul.env_remove("SPUL_CAPABILITIES")
        .env_remove("SPUL_RECORD_TAPES");
    spul
}

fn item(name: &str, outcome: ItemOutcome, reason: Option<&str>) -> RunItem {
    RunItem {
        name: name.into(),
        outcome,
        reason: reason.map(Into::into),
        error_code: None,
        details: None,
    }
}

#[derive(Default)]
struct Fake {
    build_items: Vec<RunItem>,
    test_items: Vec<RunItem>,
    /// Every call the engine saw, in order, as `method params`.
    calls: Mutex<Vec<String>>,
}

/// Lets a test keep a handle on the fake after the daemon owns it.
struct Shared(Arc<Fake>);

impl std::ops::Deref for Shared {
    type Target = Fake;
    fn deref(&self) -> &Fake {
        &self.0
    }
}

#[async_trait]
impl Engine for Shared {
    async fn build(&self, _run: &str, p: BuildRunParams) -> EngineResult<Vec<RunItem>> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("build.run {}", serde_json::to_string(&p).unwrap()));
        Ok(self.build_items.clone())
    }
    async fn test(&self, _run: &str, p: TestRunParams) -> EngineResult<Vec<RunItem>> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("test.run {}", serde_json::to_string(&p).unwrap()));
        Ok(self.test_items.clone())
    }
    async fn events(&self, q: &TimelineQueryParams) -> EngineResult<Vec<Event>> {
        if q.run != "r1" {
            return Err(Error::new(
                ErrorKind::NotFound,
                format!("no run {:?}", q.run),
            ));
        }
        let from = q.from_seq.unwrap_or(0);
        let to = q.to_seq.unwrap_or(4).min(4);
        Ok((from..=to)
            .map(|seq| Event {
                seq,
                t: seq,
                stream: Stream::Log,
                run: "r1".into(),
                cause: None,
                origin: None,
                body: json!({"text": format!("event number {seq}")}),
            })
            .collect())
    }
    async fn diverge(&self, p: &DivergeParams) -> EngineResult<DivergeResult> {
        self.calls.lock().unwrap().push(format!(
            "timeline.diverge {}",
            serde_json::to_string(p).unwrap()
        ));
        let reply = match p.run.as_str() {
            "r9" => json!({
                "run": "r9", "baseline": "r7", "outcome": "diverged", "aligned": 41,
                "same_inputs": true,
                "first": {
                    "kind": "changed",
                    "line": "event 41 (tree): diff.ops[0].fields.name is \"passed\"; the baseline r7 had \"failed\" at event 41",
                    "frames": {}
                },
                "nondeterminism": {"escaped": "clock Worker setTimeout"},
                "bytes": 300
            }),
            "r10" => json!({
                "run": "r10", "baseline": "r7", "outcome": "same", "aligned": 52,
                "same_inputs": false, "bytes": 96
            }),
            "r11" => json!({
                "run": "r11", "baseline": "r7", "outcome": "diverged", "aligned": 3,
                "same_inputs": false, "bytes": 96
            }),
            "boom" => return Err(Error::new(ErrorKind::ToolError, "the store is unreadable")),
            other => {
                return Err(Error::new(
                    ErrorKind::NotFound,
                    format!("no baseline for run {other:?}"),
                ))
            }
        };
        // Built by hand, so a malformed reply can reach the CLI.
        Ok(DivergeResult {
            first: serde_json::from_value(reply["first"].clone()).ok(),
            ..serde_json::from_value(json!({
                "run": reply["run"], "baseline": reply["baseline"],
                "outcome": reply["outcome"], "aligned": reply["aligned"],
                "same_inputs": reply["same_inputs"], "bytes": reply["bytes"],
                "nondeterminism": reply.get("nondeterminism"),
            }))
            .unwrap()
        })
    }
    async fn graph_gaps(
        &self,
        p: GraphGapsParams,
        _: &[Capability],
    ) -> EngineResult<GraphGapsResult> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("graph.gaps {}", serde_json::to_string(&p).unwrap()));
        if p.base.as_deref() == Some("nope") {
            return Err(Error::new(ErrorKind::NotFound, "no revision \"nope\""));
        }
        if p.lists.as_deref() == Some(&[GapList::Unverified]) {
            if p.max_bytes.is_none() {
                return Err(Error::new(ErrorKind::NotImplemented, "not yet"));
            }
            return Ok(serde_json::from_value(json!({
                "base": p.base, "unverified": [{
                    "id": "g:3", "target": "py:pricing",
                    "line": "when tax returns the wrong thing, all 9 tests still pass",
                    "next": []
                }], "bytes": 0, "handles": []
            }))
            .unwrap());
        }
        let asked = |list| p.lists.as_ref().map_or(true, |l| l.contains(&list));
        let finding = |id: &str, target: &str, line: &str, next: Value| json!({"id": id, "target": target, "line": line, "next": [next]});
        let mut reply: GraphGapsResult = serde_json::from_value(json!({
            "base": "0123456789abcdef0123456789abcdef01234567",
            "run": [],
            "unexercised": [finding(
                "g:1",
                "button \"Empty cart\"",
                "the new button \"Empty cart\" is on screen in 8 tests and no test acts on it",
                json!({"method": "session.new", "params": {"test": "a b"}, "why": "it shows it"}),
            )],
            "blocked": [finding(
                "g:2",
                "py:pricing",
                "pricing::quote failed, so not run: 9 tests of npm:shop",
                json!({"method": "test.run", "params": {"selection": "affected"}}),
            )],
            "bytes": 0,
            "handles": []
        }))
        .unwrap();
        if !asked(GapList::Run) {
            reply.run = None;
        }
        if !asked(GapList::Unexercised) {
            reply.unexercised = None;
        }
        if !asked(GapList::Blocked) {
            reply.blocked = None;
        }
        Ok(reply)
    }
}

/// Starts a daemon with `fake` on its own runtime and returns its URL.
fn daemon(fake: Arc<Fake>) -> String {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async move {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            tx.send(listener.local_addr().unwrap()).unwrap();
            spul_daemon::serve(listener, Arc::new(Daemon::new(Shared(fake))))
                .await
                .unwrap();
        });
    });
    let addr: SocketAddr = rx.recv().unwrap();
    format!("ws://{addr}")
}

fn run(args: &[&str]) -> (i32, String, String) {
    let Output {
        status,
        stdout,
        stderr,
    } = spul().args(args).output().unwrap();
    (
        status.code().expect("exited normally"),
        String::from_utf8(stdout).unwrap(),
        String::from_utf8(stderr).unwrap(),
    )
}

// ---------------------------------------------------------------- spul up

#[tokio::test]
async fn up_reports_its_address_and_answers_the_protocol() {
    // In a repo of its own, so it records nothing in this one. A query
    // answers without starting a browser.
    let repo = tempfile::tempdir().unwrap();
    let mut child = KillOnDrop(
        spul()
            .current_dir(repo.path())
            .args(["up", "--listen", "127.0.0.1:0"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut line = String::new();
    BufReader::new(child.0.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let url = line
        .trim()
        .strip_prefix("spul daemon listening on ")
        .unwrap_or_else(|| panic!("got {line:?}"))
        .to_string();

    let (mut socket, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    let request =
        json!({"jsonrpc": "2.0", "id": 1, "method": "timeline.query", "params": {"run": "r-none"}});
    socket
        .send(Message::Text(request.to_string().into()))
        .await
        .unwrap();
    let reply = loop {
        if let Message::Text(t) = socket.next().await.unwrap().unwrap() {
            break serde_json::from_str::<Value>(&t).unwrap();
        }
    };
    drop(child);
    assert_eq!(reply["id"], 1, "{reply}");
    assert_eq!(reply["error"]["data"]["kind"], "not_found", "{reply}");
}

#[cfg(unix)]
#[tokio::test]
async fn up_stopped_by_a_signal_shuts_down_and_exits_cleanly() {
    // Shutting down closes the browsers the daemon keeps warm, which a
    // process killed outright leaves running, with their profiles. A
    // closed terminal (HUP) stops it the same way, where Spul can tell
    // hangups were not ignored when it started (Linux, and this test run
    // not under nohup).
    let mut signals = vec!["TERM", "INT"];
    if hangups_reach_children() {
        signals.push("HUP");
    }
    for signal in signals {
        let repo = tempfile::tempdir().unwrap();
        let mut child = spul()
            .current_dir(repo.path())
            .args(["up", "--listen", "127.0.0.1:0"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert!(line.starts_with("spul daemon listening on "), "{line:?}");
        let sent = std::process::Command::new("kill")
            .args([format!("-{signal}"), child.id().to_string()])
            .status()
            .unwrap();
        assert!(sent.success());
        let status = tokio::task::spawn_blocking(move || child.wait().unwrap())
            .await
            .unwrap();
        assert_eq!(status.code(), Some(0), "SIG{signal}: {status:?}");
    }
}

#[test]
fn up_until_stdin_closes_shuts_down_and_exits_cleanly_when_it_does() {
    // What starts a daemon can stop it like this on every system: Windows
    // has no signal that asks.
    let repo = tempfile::tempdir().unwrap();
    let mut child = KillOnDrop(
        spul()
            .current_dir(repo.path())
            .args(["up", "--listen", "127.0.0.1:0", "--until-stdin-closes"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut stdin = child.0.stdin.take().unwrap();
    let mut line = String::new();
    BufReader::new(child.0.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert!(line.starts_with("spul daemon listening on "), "{line:?}");
    // What is written there says nothing.
    std::io::Write::write_all(&mut stdin, b"hello\n").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(child.0.try_wait().unwrap().is_none(), "it still runs");
    drop(stdin);
    assert_eq!(child.0.wait().unwrap().code(), Some(0));
}

#[cfg(unix)]
#[tokio::test]
async fn a_shutdown_that_takes_long_can_still_be_cut_short_after_stdin_closed() {
    // The first signal asks for what is under way already, as when Ctrl-C
    // also ends the program that held stdin open. The second exits at once.
    let repo = tempfile::tempdir().unwrap();
    let d = repo.path();
    std::fs::create_dir(d.join("hangs")).unwrap();
    let write = |file: &str, text: &str| std::fs::write(d.join(file), text).unwrap();
    write(
        "package.json",
        r#"{"private": true, "workspaces": ["hangs"]}"#,
    );
    write(
        "hangs/package.json",
        r#"{"name": "hangs", "version": "0.0.0", "scripts": {"test": "node hang.js"}}"#,
    );
    // It does not stop when asked, so Spul gives it seconds to.
    write(
        "hangs/hang.js",
        "process.on('SIGTERM', () => {});\nsetTimeout(() => {}, 60000);\n\
         require('fs').writeFileSync('started.new', String(process.pid));\n\
         require('fs').renameSync('started.new', 'started');\n",
    );
    let mut child = KillOnDrop(
        spul()
            .current_dir(d)
            .args(["up", "--listen", "127.0.0.1:0", "--until-stdin-closes"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut line = String::new();
    BufReader::new(child.0.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let url = line
        .trim()
        .strip_prefix("spul daemon listening on ")
        .unwrap();
    let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let request =
        json!({"jsonrpc": "2.0", "id": 1, "method": "test.run", "params": {"selection": "all"}});
    socket
        .send(Message::Text(request.to_string().into()))
        .await
        .unwrap();
    let started = d.join("hangs/started");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while !started.exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "the test never started"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    drop(child.0.stdin.take());
    let interrupt = |child: &std::process::Child| {
        let sent = std::process::Command::new("kill")
            .args(["-INT", &child.id().to_string()])
            .status()
            .unwrap();
        assert!(sent.success());
    };
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    interrupt(&child.0);
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let early = child.0.try_wait().unwrap();
    interrupt(&child.0);
    let status = tokio::task::spawn_blocking(move || child.0.wait().unwrap())
        .await
        .unwrap();
    let pid = std::fs::read_to_string(&started).unwrap();
    let _ = std::process::Command::new("kill")
        .args(["-KILL", &pid])
        .status();
    assert_eq!(early, None, "the first signal cut the shutdown short");
    assert_eq!(status.code(), Some(130), "{status:?}");
}

#[cfg(windows)]
#[test]
fn a_killed_spul_takes_what_it_started_with_it() {
    let repo = tempfile::tempdir().unwrap();
    let d = repo.path();
    std::fs::write(
        d.join("package.json"),
        r#"{"private": true, "workspaces": ["hangs"]}"#,
    )
    .unwrap();
    std::fs::create_dir(d.join("hangs")).unwrap();
    std::fs::write(
        d.join("hangs/package.json"),
        r#"{"name": "hangs", "version": "0.0.0", "scripts": {"test": "node hang.js"}}"#,
    )
    .unwrap();
    // It answers on a port for as long as it runs.
    std::fs::write(
        d.join("hangs/hang.js"),
        "const server = require('net').createServer().listen(0, '127.0.0.1', () => {\n\
         require('fs').writeFileSync('port.new', String(server.address().port));\n\
         require('fs').renameSync('port.new', 'port');\n});\n",
    )
    .unwrap();
    let mut child = KillOnDrop(
        spul()
            .current_dir(d)
            .args(["test", "run", "--selection", "all"])
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let within = |seconds, what: &str, done: &dyn Fn() -> bool| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
        while !done() {
            assert!(std::time::Instant::now() < deadline, "{what}");
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    };
    let port = d.join("hangs/port");
    within(120, "the test never started", &|| port.exists());
    let port: u16 = std::fs::read_to_string(&port).unwrap().parse().unwrap();
    let answers = || std::net::TcpStream::connect(("127.0.0.1", port)).is_ok();
    assert!(answers());
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    within(10, "the test it ran still runs", &|| !answers());
}

#[cfg(unix)]
#[tokio::test]
async fn a_method_command_stopped_by_a_signal_exits_with_its_code() {
    // A one-shot command with no --daemon starts one of its own. Ctrl-C
    // stops the command the way it stops `spul up`: the daemon shuts
    // down, and the command exits with the signal's code (130), not killed
    // by the signal while its test still runs.
    let repo = tempfile::tempdir().unwrap();
    let d = repo.path();
    std::fs::write(
        d.join("package.json"),
        r#"{"private": true, "workspaces": ["hangs"]}"#,
    )
    .unwrap();
    std::fs::create_dir(d.join("hangs")).unwrap();
    std::fs::write(
        d.join("hangs/package.json"),
        r#"{"name": "hangs", "version": "0.0.0", "scripts": {"test": "node hang.js"}}"#,
    )
    .unwrap();
    std::fs::write(
        d.join("hangs/hang.js"),
        "require('fs').writeFileSync('started', String(process.pid));\nsetTimeout(() => {}, 60000);\n",
    )
    .unwrap();
    let mut child = KillOnDrop(
        spul()
            .current_dir(d)
            .args(["test", "run", "--selection", "all"])
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    // The test process is running once it has written its pid.
    let started = d.join("hangs/started");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    let pid = loop {
        if let Ok(pid) = std::fs::read_to_string(&started) {
            if !pid.is_empty() {
                break pid;
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the test never started"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    };
    let sent = std::process::Command::new("kill")
        .args(["-INT", &child.0.id().to_string()])
        .status()
        .unwrap();
    assert!(sent.success());
    let status = tokio::task::spawn_blocking(move || child.0.wait().unwrap())
        .await
        .unwrap();
    assert_eq!(status.code(), Some(130), "{status:?}");
    // The test command itself is the build driver's to stop; this test
    // only checks that the command and its daemon end.
    let _ = std::process::Command::new("kill").arg(&pid).status();
}

/// Whether a child of this test starts with hangups not ignored, and on a
/// system where Spul can tell (Linux's /proc).
#[cfg(unix)]
fn hangups_reach_children() -> bool {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            let mask = status.lines().find_map(|l| l.strip_prefix("SigIgn:"))?;
            u64::from_str_radix(mask.trim(), 16).ok()
        })
        .is_some_and(|mask| mask & 1 == 0)
}

#[cfg(unix)]
#[tokio::test]
async fn up_under_nohup_keeps_running_when_its_terminal_closes() {
    // nohup starts Spul with hangups ignored; Spul leaves them ignored.
    let repo = tempfile::tempdir().unwrap();
    let mut child = KillOnDrop(
        Command::new("nohup")
            .arg(env!("CARGO_BIN_EXE_spul"))
            .current_dir(repo.path())
            .args(["up", "--listen", "127.0.0.1:0"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let mut line = String::new();
    BufReader::new(child.0.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let url = line
        .trim()
        .strip_prefix("spul daemon listening on ")
        .unwrap_or_else(|| panic!("{line:?}"))
        .to_string();
    let kill = |signal: &str| {
        let sent = Command::new("kill")
            .args([format!("-{signal}"), child.0.id().to_string()])
            .status()
            .unwrap();
        assert!(sent.success());
    };
    kill("HUP");
    // Still answering after the hangup.
    let (mut socket, _) = tokio_tungstenite::connect_async(url.as_str())
        .await
        .expect("the daemon outlived the hangup");
    socket
        .send(Message::Text(
            json!({"jsonrpc": "2.0", "id": 1, "method": "clock.now", "params": {"session": "none"}})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let reply = loop {
        if let Message::Text(t) = socket.next().await.unwrap().unwrap() {
            break serde_json::from_str::<Value>(&t).unwrap();
        }
    };
    assert_eq!(reply["id"], 1, "{reply}");
    kill("TERM");
    let status = tokio::task::spawn_blocking(move || child.0.wait().unwrap())
        .await
        .unwrap();
    assert_eq!(status.code(), Some(0), "{status:?}");
}

/// Starts `spul up` with `args` in a repo of its own and returns it with
/// the URL it listens on.
fn up(args: &[&str]) -> (KillOnDrop, tempfile::TempDir, String) {
    up_in(tempfile::tempdir().unwrap(), args)
}

/// [`up`] in `repo`.
fn up_in(repo: tempfile::TempDir, args: &[&str]) -> (KillOnDrop, tempfile::TempDir, String) {
    let mut child = KillOnDrop(
        spul()
            .current_dir(repo.path())
            .args(["up", "--listen", "127.0.0.1:0"])
            .args(args)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut line = String::new();
    BufReader::new(child.0.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let url = line
        .trim()
        .strip_prefix("spul daemon listening on ")
        .unwrap_or_else(|| panic!("got {line:?}"))
        .to_string();
    (child, repo, url)
}

#[tokio::test]
async fn up_grants_no_session_more_than_its_capabilities() {
    // A run this daemon did not start is held to the ceiling, which here
    // has no fork, so forking it is denied without starting a browser.
    let (child, _repo, url) = up(&["--capabilities", "record,promote"]);
    let (mut socket, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    let request = json!({"jsonrpc": "2.0", "id": 1, "method": "session.fork", "params": {"run": "r-none", "seq": 0}});
    socket
        .send(Message::Text(request.to_string().into()))
        .await
        .unwrap();
    let reply = loop {
        if let Message::Text(t) = socket.next().await.unwrap().unwrap() {
            break serde_json::from_str::<Value>(&t).unwrap();
        }
    };
    drop(child);
    assert_eq!(
        reply["error"]["data"]["kind"], "capability_denied",
        "{reply}"
    );
    assert_eq!(
        reply["error"]["data"]["choices"],
        json!([{"value": "fork"}]),
        "{reply}"
    );
}

#[test]
fn up_refuses_a_capability_it_does_not_know() {
    let out = spul()
        .args([
            "up",
            "--listen",
            "127.0.0.1:0",
            "--capabilities",
            "record,teleport",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(
        stderr.contains("\"teleport\" is not a capability"),
        "{stderr}"
    );
}

#[tokio::test]
async fn up_can_grant_no_capabilities_at_all() {
    let (child, _repo, url) = up(&["--capabilities", "none"]);
    let (mut socket, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    let request = json!({"jsonrpc": "2.0", "id": 1, "method": "session.fork",
                         "params": {"run": "r-none", "seq": 0}});
    socket
        .send(Message::Text(request.to_string().into()))
        .await
        .unwrap();
    let reply = loop {
        if let Message::Text(t) = socket.next().await.unwrap().unwrap() {
            break serde_json::from_str::<Value>(&t).unwrap();
        }
    };
    drop(child);
    assert_eq!(
        reply["error"]["data"]["kind"], "capability_denied",
        "{reply}"
    );
}

/// Stops a child process even when the test fails first.
struct KillOnDrop(std::process::Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

// ---------------------------------------------------------------- test

#[test]
fn a_passing_test_run_exits_zero_and_lists_every_item() {
    let url = daemon(Arc::new(Fake {
        test_items: vec![
            item("unit::adds", ItemOutcome::Pass, None),
            item(
                "unit::slow",
                ItemOutcome::Skipped,
                Some("unchanged since r-0"),
            ),
        ],
        ..Fake::default()
    }));
    let (code, out, _) = run(&["test", "--daemon", &url]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("pass") && out.contains("unit::adds"), "{out}");
    assert!(
        out.contains("skipped") && out.contains("unchanged since r-0"),
        "{out}"
    );
    let last = out.lines().last().unwrap();
    assert!(
        last.contains("pass") && last.contains("1 passed") && last.contains("1 skipped"),
        "{last}"
    );
}

#[test]
fn a_failing_test_exits_one_and_says_why() {
    let url = daemon(Arc::new(Fake {
        test_items: vec![
            item("unit::adds", ItemOutcome::Pass, None),
            item("e2e::pay", ItemOutcome::Fail, Some("Pay stayed disabled")),
        ],
        ..Fake::default()
    }));
    let (code, out, _) = run(&["test", "--daemon", &url]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("e2e::pay") && out.contains("Pay stayed disabled"),
        "{out}"
    );
}

/// A test that failed, with what is known of it.
fn failed(name: &str, reason: &str, details: Value) -> RunItem {
    let mut failed = item(name, ItemOutcome::Fail, Some(reason));
    failed.details = Some(serde_json::from_value(details).unwrap());
    failed
}

/// A daemon whose tests are one that passed, and `items`.
fn with_failures(items: Vec<RunItem>) -> String {
    let mut test_items = items;
    test_items.push(item("shop::opens", ItemOutcome::Pass, None));
    daemon(Arc::new(Fake {
        test_items,
        ..Fake::default()
    }))
}

const NO_BASKETT: &str = r#"nothing matches {"role":"button","name":"Add to baskett"}"#;

fn no_baskett() -> RunItem {
    let in_item = |item: &str| {
        json!({
            "locator": {"role": "button", "name": "Add to basket", "within": {"role": "listitem", "name": item}},
            "code": format!("listitem({item:?}).button(\"Add to basket\")")
        })
    };
    let mut failed = failed(
        "shop::adds a mug to the basket",
        NO_BASKETT,
        json!({
            "message": NO_BASKETT,
            "at": {"file": "e2e/basket.test.ts", "line": 12, "source": "await session.app.button(\"Add to baskett\").tap();"},
            "looked_for": {"role": "button", "name": "Add to baskett"},
            "matched": 0,
            "candidates": [in_item("Oak board"), in_item("Mug"), in_item("Spoon")],
            "run": "r-3-1",
            "output": "the shop has 3 things\n\nall in stock\n"
        }),
    );
    failed.error_code = Some("element-not-found".into());
    failed
}

#[test]
fn a_failed_test_comes_last_with_its_line_and_what_the_page_has() {
    let url = with_failures(vec![no_baskett()]);
    let (code, out, _) = run(&["test", "--daemon", &url]);
    assert_eq!(code, 1, "{out}");
    let (text, end) = out.trim_end().rsplit_once('\n').unwrap();
    assert_eq!(
        text,
        r#"pass       shop::opens

✗ fail shop::adds a mug to the basket
  e2e/basket.test.ts:12

  > 12 | await session.app.button("Add to baskett").tap();

  No button is called "Add to baskett".
  Closest on the page: 3 buttons called "Add to basket"
    listitem("Oak board").button("Add to basket")
    listitem("Mug").button("Add to basket")
    listitem("Spoon").button("Add to basket")

  It printed:
    the shop has 3 things

    all in stock

  See it: npx spul view (the run is r-3-1)

more: spul explain element-not-found"#
    );
    assert!(
        end.starts_with("test fail: 1 failed, 1 passed in "),
        "{end}"
    );
}

#[test]
fn a_test_that_passed_before_shows_what_changed_in_place_of_near_names() {
    let line = r#"event 12 (tree): tree.children[3].name is "Count is 2"; the baseline r-2-2 had "Count is 1" at event 11; because of POST /count"#;
    let said = r#"nothing matches {"role":"button","name":"Count is 1"}"#;
    let changed = failed(
        "app::a tap adds one",
        &format!("{said}; first divergence from r-2-2 in run r-3-2: {line}; undeclared nondeterminism: same inputs, another outcome"),
        json!({
            "message": said,
            "looked_for": {"role": "button", "name": "Count is 1"},
            "matched": 0,
            "candidates": [{"locator": {"role": "button", "name": "Count is 2"}, "code": "button(\"Count is 2\")"}],
            "run": "r-3-2",
            "changed": {"baseline": "r-2-2", "line": line, "now": "\"Count is 2\"", "was": "\"Count is 1\""}
        }),
    );
    let url = with_failures(vec![changed]);
    let (_, out, _) = run(&["test", "--daemon", &url]);
    let block = r#"
✗ fail app::a tap adds one
  No button is called "Count is 1".

  First divergence from r-2-2 in run r-3-2:
    event 12 (tree): tree.children[3].name
    - was "Count is 1"
    + now "Count is 2"
    because of POST /count
  undeclared nondeterminism: same inputs, another outcome

  See it: npx spul view (the run is r-3-2)
"#;
    assert!(out.contains(block), "{out}");
}

#[test]
fn a_block_has_all_that_the_reason_says_and_the_message_does_not() {
    let note = "run r-3 matches its baseline r-2";
    let of = |reason: &str, message: &str| {
        let url = with_failures(vec![failed(
            "app::t",
            &format!("{reason}; {note}"),
            json!({"message": message}),
        )]);
        let out = run(&["test", "--daemon", &url]).1;
        let (_, block) = out.split_once("✗ fail app::t\n").unwrap();
        block.split("\n\ntest fail").next().unwrap().to_owned()
    };
    // Node joins the lines of a message with nothing between them.
    assert_eq!(
        of("must be equal:1 !== 2", "must be equal:\n\n1 !== 2"),
        format!("  must be equal:\n\n  1 !== 2\n  {note}")
    );
    // A long one is cut in the reason.
    assert_eq!(
        of("one tw…", "one two three"),
        format!("  one two three\n  {note}")
    );
    let panic = "thread 'a' panicked at src/lib.rs:3:5: left: 1 right: 2";
    assert_eq!(
        of(panic, "left: 1\nright: 2"),
        format!("  left: 1\n  right: 2\n  {note}")
    );
    // One that says less than the reason gives way to it.
    assert_eq!(
        of("no module named nope", "collection failure"),
        format!("  no module named nope; {note}")
    );
}

#[test]
fn what_a_test_prints_cannot_write_over_the_report() {
    let url = with_failures(vec![failed(
        "app::t",
        "no",
        json!({"message": "no", "output": "a\r\nb\rtest pass: 9 passed\u{1b}[2J\n"}),
    )]);
    let out = run(&["test", "--daemon", &url]).1;
    assert!(
        out.contains("    a\n    b\n    test pass: 9 passed\u{fffd}[2J\n"),
        "{out:?}"
    );
}

#[test]
fn a_locator_that_matches_several_lists_what_tells_them_apart() {
    let said = r#"3 elements match {"role":"textbox","contains":"Name","within":{"role":"form"}}"#;
    let several = failed(
        "app::signs up",
        said,
        json!({
            "message": said,
            "looked_for": {"role": "textbox", "contains": "Name", "within": {"role": "form"}},
            "matched": 2,
            "candidates": [
                {"locator": {"role": "textbox", "name": "First name"}, "code": "textbox(\"First name\")"},
                {"locator": {"handle": "n14"}}
            ]
        }),
    );
    let url = with_failures(vec![several]);
    let (_, out, _) = run(&["test", "--daemon", &url]);
    let block = r#"
  There are 2 textboxes whose name has "Name" in the form.
  Say which one:
    textbox("First name")
    {"handle":"n14"}
"#;
    assert!(out.contains(block), "{out}");
}

#[test]
fn colours_are_for_a_terminal_and_go_with_no_color() {
    let url = with_failures(vec![no_baskett()]);
    let said = |set: &[(&str, &str)]| {
        let mut test = spul();
        for name in ["NO_COLOR", "CLICOLOR", "CLICOLOR_FORCE"] {
            test.env_remove(name);
        }
        let out = test
            .args(["test", "--daemon", &url])
            .envs(set.iter().copied())
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    // A test has no terminal: this asks for what one would get.
    let forced = ("CLICOLOR_FORCE", "1");
    let coloured = said(&[forced]);
    for part in [
        "\x1b[32mpass      \x1b[0m shop::opens",
        "\x1b[31m✗ fail\x1b[0m ",
        "\x1b[31m1 failed\x1b[0m, \x1b[32m1 passed\x1b[0m",
    ] {
        assert!(coloured.contains(part), "no {part:?} in {coloured:?}");
    }
    assert!(!said(&[]).contains('\x1b'));
    assert!(!said(&[forced, ("NO_COLOR", "1")]).contains('\x1b'));
}

#[test]
fn a_tool_error_is_neither_pass_nor_fail() {
    let url = daemon(Arc::new(Fake {
        test_items: vec![item(
            "e2e::pay",
            ItemOutcome::ToolError,
            Some("browser crashed"),
        )],
        ..Fake::default()
    }));
    let (code, out, _) = run(&["test", "--daemon", &url]);
    assert_eq!(code, 3, "{out}");
    assert!(out.lines().last().unwrap().contains("tool_error"), "{out}");
}

#[test]
fn test_passes_selection_and_filter_through() {
    let fake = passing();
    let url = daemon(fake.clone());
    let (code, _, err) = run(&["test", "--affected", "--filter", "e2e::", "--daemon", &url]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        *fake.calls.lock().unwrap(),
        vec![r#"test.run {"selection":"affected","filter":"e2e::"}"#.to_string()]
    );
}

// ---------------------------------------------------------------- build and ci

#[test]
fn ci_builds_and_tests_the_part_its_filter_names() {
    let fake = passing();
    let url = daemon(fake.clone());
    let (code, _, err) = run(&["ci", "--filter", "!cargo:", "--daemon", &url]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        *fake.calls.lock().unwrap(),
        vec![
            r#"build.run {"filter":"!cargo:"}"#.to_string(),
            r#"test.run {"selection":"all","filter":"!cargo:"}"#.to_string()
        ]
    );
}

#[test]
fn build_passes_targets_through() {
    let fake = passing();
    let url = daemon(fake.clone());
    let (code, _, err) = run(&["build", "cargo:spul", "npm:@spul/client", "--daemon", &url]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        *fake.calls.lock().unwrap(),
        vec![r#"build.run {"targets":["cargo:spul","npm:@spul/client"]}"#.to_string()]
    );
}

#[test]
fn ci_builds_everything_then_tests_everything() {
    let fake = Arc::new(Fake {
        build_items: vec![item("cargo:spul", ItemOutcome::Pass, None)],
        test_items: vec![item("unit::adds", ItemOutcome::Pass, None)],
        ..Fake::default()
    });
    let url = daemon(fake.clone());
    let (code, out, err) = run(&["ci", "--daemon", &url]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(
        *fake.calls.lock().unwrap(),
        vec![
            "build.run {}".to_string(),
            r#"test.run {"selection":"all"}"#.to_string()
        ]
    );
    assert!(
        out.contains("cargo:spul") && out.contains("unit::adds"),
        "{out}"
    );
}

#[test]
fn ci_does_not_test_a_broken_build() {
    let fake = Arc::new(Fake {
        build_items: vec![item("cargo:spul", ItemOutcome::Fail, Some("error[E0308]"))],
        test_items: vec![item("unit::adds", ItemOutcome::Pass, None)],
        ..Fake::default()
    });
    let url = daemon(fake.clone());
    let (code, out, _) = run(&["ci", "--daemon", &url]);
    assert_eq!(code, 1, "{out}");
    assert_eq!(fake.calls.lock().unwrap().len(), 1);
}

#[test]
fn ci_does_not_test_when_the_build_could_not_tell() {
    let fake = Arc::new(Fake {
        build_items: vec![item(
            "cargo:spul",
            ItemOutcome::ToolError,
            Some("cargo crashed"),
        )],
        test_items: vec![item("unit::adds", ItemOutcome::Pass, None)],
        ..Fake::default()
    });
    let url = daemon(fake.clone());
    let (code, out, _) = run(&["ci", "--daemon", &url]);
    assert_eq!(code, 3, "{out}");
    assert_eq!(fake.calls.lock().unwrap().len(), 1);
}

// ---------------------------------------------------------------- query

#[test]
fn query_passes_the_sequence_range_through() {
    let url = daemon(Arc::new(Fake::default()));
    let (code, out, err) = run(&["query", "r1", "--from", "2", "--to", "3", "--daemon", &url]);
    assert_eq!(code, 0, "{err}");
    let seqs: Vec<u64> = out
        .lines()
        .map(|l| {
            serde_json::from_str::<Value>(l).unwrap()["seq"]
                .as_u64()
                .unwrap()
        })
        .collect();
    assert_eq!(seqs, vec![2, 3]);
}

#[test]
fn query_prints_every_event_as_a_json_line_across_pages() {
    let url = daemon(Arc::new(Fake::default()));
    let (code, out, err) = run(&["query", "r1", "--max-bytes", "120", "--daemon", &url]);
    assert_eq!(code, 0, "{err}");
    let seqs: Vec<u64> = out
        .lines()
        .map(|l| {
            serde_json::from_str::<Value>(l).unwrap()["seq"]
                .as_u64()
                .unwrap()
        })
        .collect();
    assert_eq!(seqs, vec![0, 1, 2, 3, 4]);
}

#[test]
fn query_for_an_unknown_run_is_a_usage_error() {
    let url = daemon(Arc::new(Fake::default()));
    let (code, _, err) = run(&["query", "nope", "--daemon", &url]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("no run \"nope\""), "{err}");
}

// ---------------------------------------------------------------- diverge

#[test]
fn diverge_prints_the_first_divergence_in_one_line_and_exits_one() {
    let fake = Arc::new(Fake::default());
    let url = daemon(fake.clone());
    let (code, out, err) = run(&["diverge", "r9", "--daemon", &url]);
    assert_eq!(code, 1, "{err}");
    assert_eq!(
        out,
        "r9 diverged from r7 after 41 matching events\n\
         event 41 (tree): diff.ops[0].fields.name is \"passed\"; the baseline r7 had \"failed\" at event 41\n\
         undeclared nondeterminism: same inputs, another outcome; escaped: clock Worker setTimeout\n"
    );
    assert_eq!(
        fake.calls.lock().unwrap().as_slice(),
        ["timeline.diverge {\"run\":\"r9\"}"]
    );
}

#[test]
fn diverge_passes_baseline_and_budget_through() {
    let fake = Arc::new(Fake::default());
    let url = daemon(fake.clone());
    let (code, _, err) = run(&[
        "diverge",
        "r10",
        "--baseline",
        "r7",
        "--max-bytes",
        "4096",
        "--daemon",
        &url,
    ]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        fake.calls.lock().unwrap().as_slice(),
        ["timeline.diverge {\"run\":\"r10\",\"baseline\":\"r7\",\"max_bytes\":4096}"]
    );
}

#[test]
fn diverge_says_when_a_run_matches_its_baseline() {
    let url = daemon(Arc::new(Fake::default()));
    let (code, out, err) = run(&["diverge", "r10", "--daemon", &url]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out, "r10 matches r7: 52 events, no divergence\n");
}

#[test]
fn diverge_never_reads_a_divergence_without_a_first_event_as_a_match() {
    let url = daemon(Arc::new(Fake::default()));
    let (code, out, err) = run(&["diverge", "r11", "--daemon", &url]);
    assert_eq!(code, 3, "{out}{err}");
    assert!(!out.contains("matches"), "{out}");
}

#[test]
fn diverge_reports_a_tool_error_as_one() {
    let url = daemon(Arc::new(Fake::default()));
    let (code, _, err) = run(&["diverge", "boom", "--daemon", &url]);
    assert_eq!(code, 3, "{err}");
    assert!(err.contains("the store is unreadable"), "{err}");
}

#[test]
fn diverge_without_a_baseline_is_a_usage_error() {
    let url = daemon(Arc::new(Fake::default()));
    let (code, _, err) = run(&["diverge", "r1", "--daemon", &url]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("no baseline for run \"r1\""), "{err}");
}

// ------------------------------------------------------------------- gaps

const GAPS: &str = r#"changes since 0123456789ab

run: none

unexercised: new elements no test acts on
  the new button "Empty cart" is on screen in 8 tests and no test acts on it
    spul session new --test 'a b' --daemon URL  # it shows it

blocked: tests an earlier failure kept from running
  pricing::quote failed, so not run: 9 tests of npm:shop
    spul test run --selection affected --daemon URL
"#;

const BASE: &str = "0123456789abcdef0123456789abcdef01234567";

#[test]
fn gaps_prints_each_list_with_the_commands_that_act_on_it() {
    let fake = Arc::new(Fake::default());
    let url = daemon(fake.clone());
    let ask = ["gaps", "--unverified", "--base", "trunk", "--daemon", &url];
    let (code, out, err) = run(&ask);
    assert_eq!(code, 0, "gaps are not a failure: {err}");
    let printed = GAPS.replace("URL", &url);
    assert_eq!(out, format!("{printed}\nunverified: not worked out\n"));
    // The list that runs tests is asked for last, on the same commit.
    assert_eq!(
        fake.calls.lock().unwrap().as_slice(),
        [
            r#"graph.gaps {"base":"trunk","lists":["run","unexercised","blocked"]}"#.to_owned(),
            format!(r#"graph.gaps {{"base":"{BASE}","lists":["unverified"]}}"#),
        ]
    );
}

#[test]
fn gaps_breaks_code_to_see_what_notices_only_when_asked_to() {
    let fake = Arc::new(Fake::default());
    let url = daemon(fake.clone());
    let ask = ["gaps", "--max-bytes", "9000", "--daemon", &url];
    let (code, out, err) = run(&ask);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("unverified: not looked for"), "{out}");
    assert!(!err.contains("services"), "{err}");
    assert_eq!(
        fake.calls.lock().unwrap().as_slice(),
        [r#"graph.gaps {"lists":["run","unexercised","blocked"],"max_bytes":9000}"#]
    );

    let (code, out, err) = run(&[&ask[..], &["--unverified"]].concat());
    assert_eq!(code, 0, "{err}");
    let last = "\nunverified: changed code no test would notice breaking\n  \
                when tax returns the wrong thing, all 9 tests still pass\n";
    assert!(out.ends_with(last), "{out}");
    // Which services it reaches, and how to change that: here not with a
    // variable on this command.
    assert!(err.contains("the daemon was started with"), "{err}");
    let at = err.split("docs/").nth(1).expect("it names the guide");
    let (file, section) = at.trim().split_once('#').unwrap();
    let guide = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/");
    let guide = std::fs::read_to_string(format!("{guide}{file}")).unwrap();
    let is_section = |l: &str| {
        l.strip_prefix("## ")
            .is_some_and(|l| l.to_lowercase().replace(' ', "-") == section)
    };
    assert!(guide.lines().any(is_section), "{at}");
    assert_eq!(fake.calls.lock().unwrap().len(), 3);
}

#[test]
fn gaps_never_reads_a_cut_reply_as_nothing_found() {
    let fake = Arc::new(Fake::default());
    let url = daemon(fake.clone());
    let (code, out, err) = run(&["gaps", "--max-bytes", "400", "--daemon", &url]);
    assert_eq!(code, 0, "{err}");
    // The reply does not fit, so the daemon sends the last list empty.
    assert!(!out.contains("blocked: none\n"), "{out}");
    assert!(
        out.contains("blocked: none shown, as the reply was cut"),
        "{out}"
    );
    assert!(out.contains("larger --max-bytes"), "{out}");
    assert_eq!(
        fake.calls.lock().unwrap().as_slice(),
        [r#"graph.gaps {"lists":["run","unexercised","blocked"],"max_bytes":400}"#]
    );
}

#[test]
fn graph_gaps_prints_only_the_lists_asked_for() {
    let url = daemon(Arc::new(Fake::default()));
    let ask = ["graph", "gaps", "--lists", r#"["run"]"#, "--daemon", &url];
    let (code, out, err) = run(&ask);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out, "changes since 0123456789ab\n\nrun: none\n");
}

#[test]
fn gaps_since_an_unknown_revision_is_a_usage_error() {
    let url = daemon(Arc::new(Fake::default()));
    let (code, _, err) = run(&["gaps", "--base", "nope", "--daemon", &url]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("no revision \"nope\""), "{err}");
}

// ---------------------------------------------------------------- the daemon itself

fn run_in(dir: &std::path::Path, args: &[&str]) -> (i32, String, String) {
    let Output {
        status,
        stdout,
        stderr,
    } = spul().args(args).current_dir(dir).output().unwrap();
    (
        status.code().expect("exited normally"),
        String::from_utf8(stdout).unwrap(),
        String::from_utf8(stderr).unwrap(),
    )
}

/// A one-crate Cargo repo with one passing test, clean for every check.
fn tiny_repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"tiny\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n",
    )
    .unwrap();
    std::fs::create_dir(dir.path().join("src")).unwrap();
    std::fs::write(
        dir.path().join("src/lib.rs"),
        "#[test]\nfn adds() {\n    assert_eq!(1 + 1, 2);\n}\n",
    )
    .unwrap();
    dir
}

#[test]
fn without_daemon_the_cli_tests_the_repo_it_is_run_in_and_records_the_run() {
    let repo = tiny_repo();
    let (code, out, err) = run_in(repo.path(), &["test"]);
    assert_eq!(code, 0, "{out}{err}");
    let run = out
        .lines()
        .last()
        .and_then(|l| {
            l.strip_prefix("test pass: ")?
                .split_once('(')?
                .1
                .strip_suffix(')')
        })
        .unwrap_or_else(|| panic!("no run id in {out}"))
        .to_string();

    // The run outlives the daemon that made it: a new one reads it back.
    let (code, events, err) = run_in(repo.path(), &["query", &run]);
    assert_eq!(code, 0, "{err}");
    assert!(events.contains("\"stream\":\"log\""), "{events}");
    assert!(events.contains("\"outcome\":\"pass\""), "{events}");
}

#[test]
fn a_repo_with_nothing_to_build_is_a_tool_error_not_a_pass() {
    let empty = tempfile::tempdir().unwrap();
    let (code, out, err) = run_in(empty.path(), &["build"]);
    assert_eq!(code, 3, "{out}{err}");
    let runs = empty.path().join("target/spul/timelines/runs");
    let run = std::fs::read_dir(&runs)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let record = std::fs::read_to_string(run.join("run.json")).unwrap();
    assert!(record.contains("\"outcome\":\"tool_error\""), "{record}");
}

#[test]
fn run_from_a_subdirectory_the_cli_works_on_the_whole_repo() {
    let repo = tiny_repo();
    std::fs::create_dir(repo.path().join(".git")).unwrap();
    let (code, out, err) = run_in(&repo.path().join("src"), &["test"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(repo.path().join("target/spul/timelines/runs").is_dir());
    assert!(
        !repo.path().join("src/target").exists(),
        "state leaked into src/"
    );
}

#[test]
fn a_daemon_that_is_not_a_websocket_url_is_a_usage_error() {
    let (code, _, err) = run(&["test", "--daemon", "localhost:7777"]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("ws://"), "{err}");
}

#[test]
fn an_unreachable_daemon_is_a_tool_error() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let (code, _, err) = run(&["test", "--daemon", &format!("ws://{addr}")]);
    assert_eq!(code, 3, "{err}");
    assert!(err.contains("cannot reach"), "{err}");
}

/// A fake whose build and test each report one passing item.
fn passing() -> Arc<Fake> {
    Arc::new(Fake {
        build_items: vec![item("cargo:spul", ItemOutcome::Pass, None)],
        test_items: vec![item("unit::adds", ItemOutcome::Pass, None)],
        ..Fake::default()
    })
}

// ---------------------------------------------------------------- watch

/// A running `spul watch`, killed when dropped.
struct Watch {
    child: std::process::Child,
    lines: std::io::Lines<BufReader<std::process::ChildStdout>>,
    seen: String,
}

impl Watch {
    fn start(dir: &std::path::Path, args: &[&str]) -> Watch {
        // The first build would write the lock file, which feeds every
        // crate's hash: write it now so that build is not seen as an edit.
        let locked = Command::new(env!("CARGO"))
            .arg("generate-lockfile")
            .current_dir(dir)
            .status()
            .unwrap();
        assert!(locked.success());
        let mut child = spul()
            .arg("watch")
            .args(["--interval", "20"])
            .args(args)
            .current_dir(dir)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        Watch {
            child,
            lines,
            seen: String::new(),
        }
    }

    /// Reads output up to the end of the next step: the line that says it
    /// is watching again. Returns the step's lines.
    fn step(&mut self) -> String {
        let mut step = String::new();
        for line in self.lines.by_ref() {
            let line = line.unwrap();
            self.seen.push_str(&line);
            self.seen.push('\n');
            if line.starts_with("watching ") {
                return step;
            }
            step.push_str(&line);
            step.push('\n');
        }
        panic!("watch ended early:\n{}", self.seen);
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn watch_sends_each_change_to_the_daemon_as_a_build_then_its_affected_tests() {
    let repo = tiny_repo();
    let fake = passing();
    let url = daemon(fake.clone());
    let mut watch = Watch::start(repo.path(), &["--daemon", &url]);

    let first = watch.step();
    assert!(first.contains("changed: cargo:tiny"), "{first}");
    assert!(first.contains("test pass: "), "{first}");
    assert_eq!(
        std::mem::take(&mut *fake.calls.lock().unwrap()),
        [
            r#"build.run {"targets":["cargo:tiny"]}"#,
            r#"test.run {"selection":"affected"}"#,
        ]
    );

    // Write then rename, so the watch never sees half a file.
    let next = repo.path().join("lib.rs.next");
    std::fs::write(&next, "#[test]\nfn adds() { assert_eq!(2 + 2, 4); }\n").unwrap();
    std::fs::rename(&next, repo.path().join("src/lib.rs")).unwrap();
    let second = watch.step();
    assert!(second.contains("changed: cargo:tiny"), "{second}");
    assert_eq!(
        std::mem::take(&mut *fake.calls.lock().unwrap()),
        [
            r#"build.run {"targets":["cargo:tiny"]}"#,
            r#"test.run {"selection":"affected"}"#,
        ]
    );
}

#[test]
fn watch_does_not_test_a_broken_build() {
    let repo = tiny_repo();
    let fake = Arc::new(Fake {
        build_items: vec![item("cargo:tiny", ItemOutcome::Fail, Some("E0308"))],
        test_items: vec![item("unit::adds", ItemOutcome::Pass, None)],
        ..Fake::default()
    });
    let url = daemon(fake.clone());
    let mut watch = Watch::start(repo.path(), &["--daemon", &url]);

    let step = watch.step();
    assert!(step.contains("✗ fail cargo:tiny\n  E0308\n"), "{step}");
    assert_eq!(
        *fake.calls.lock().unwrap(),
        [r#"build.run {"targets":["cargo:tiny"]}"#]
    );
}

#[test]
fn without_daemon_watch_records_each_run_in_the_repo() {
    let repo = tiny_repo();
    let mut watch = Watch::start(repo.path(), &[]);
    let step = watch.step();
    assert!(
        step.contains("build pass: ") && step.contains("(r-"),
        "{step}"
    );
    drop(watch);
    let runs = std::fs::read_dir(repo.path().join("target/spul/timelines/runs"))
        .unwrap()
        .count();
    assert_eq!(runs, 2, "a build run and a test run");
}

#[test]
fn watch_with_an_unreachable_daemon_is_a_tool_error() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let repo = tiny_repo();
    let (code, _, err) = run_in(repo.path(), &["watch", "--daemon", &format!("ws://{addr}")]);
    assert_eq!(code, 3, "{err}");
    assert!(err.contains("cannot reach"), "{err}");
}

#[tokio::test]
async fn up_tells_the_test_scripts_it_runs_where_it_listens() {
    // A promoted test in the script connects to SPUL_URL, so it must be
    // this daemon's. A suite of Spul's own does too, if SPUL_DAEMON_BUILD
    // says the daemon is the spul it is there to test.
    let repo = tempfile::tempdir().unwrap();
    std::fs::write(
        repo.path().join("package.json"),
        r#"{"name":"root","private":true,"workspaces":["app"]}"#,
    )
    .unwrap();
    std::fs::create_dir_all(repo.path().join("app")).unwrap();
    std::fs::write(
        repo.path().join("app/package.json"),
        r#"{"name":"@x/app","scripts":{"test":"node -e \"const e = process.env; require('fs').writeFileSync('told.txt', [e.SPUL_URL, e.SPUL_DAEMON_BUILD].join(' '))\""}}"#,
    )
    .unwrap();
    let (child, repo, url) = up_in(repo, &[]);
    let (mut socket, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    let request = json!({"jsonrpc": "2.0", "id": 1, "method": "test.run",
                         "params": {"selection": "all"}});
    socket
        .send(Message::Text(request.to_string().into()))
        .await
        .unwrap();
    let reply = loop {
        if let Message::Text(t) = socket.next().await.unwrap().unwrap() {
            break serde_json::from_str::<Value>(&t).unwrap();
        }
    };
    drop(child);
    assert!(reply.get("result").is_some(), "{reply}");
    let told = std::fs::read_to_string(repo.path().join("app/told.txt")).unwrap();
    let file = std::fs::metadata(env!("CARGO_BIN_EXE_spul")).unwrap();
    let written = file.modified().unwrap();
    let written = written.duration_since(std::time::UNIX_EPOCH).unwrap();
    let build = format!("{}-{}", file.len(), written.as_millis());
    assert_eq!(told, format!("{url} {build}"));
}
