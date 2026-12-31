//! A slice with a SQLite database: each session has a copy of the file as it
//! was built, the time that SQLite tells is the session's, and what the
//! service asks is in the timeline by the name that `spul.toml` gives.

use std::time::Duration;

use serde_json::{json, Value};
use spul_build::driver::Driver;
use spul_daemon::{Daemon, Dispatch};
use spul_engine::Wired;
use spul_protocol::{protocol::Method, timeline::RunOutcome};
use spul_timeline::Store;

mod common;

/// A POST writes a note, and both answer with all there are.
const APP: &str = r#"
import json, os, sqlite3
from http.server import BaseHTTPRequestHandler, HTTPServer

db = sqlite3.connect(os.environ["DATABASE_URL"].removeprefix("file:"), isolation_level=None)

class Notes(BaseHTTPRequestHandler):
    def do_POST(self):
        db.execute("INSERT INTO notes (text) VALUES ('milk')")
        self.do_GET()

    def do_GET(self):
        notes = db.execute("SELECT text, at FROM notes ORDER BY id").fetchall()
        body = json.dumps(notes).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass

HTTPServer(("127.0.0.1", int(os.environ["PORT"])), Notes).serve_forever()
"#;

async fn call(daemon: &Daemon, method: Method, params: Value) -> Value {
    tokio::time::timeout(Duration::from_secs(60), daemon.call(method, params))
        .await
        .expect("timed out")
        .unwrap()
}

#[tokio::test]
async fn each_session_has_a_copy_of_the_file_and_the_time_of_its_own() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("app.py"), APP).unwrap();
    std::fs::create_dir(dir.path().join("db")).unwrap();
    let schema =
        "CREATE TABLE notes (id INTEGER PRIMARY KEY, text TEXT, at TEXT DEFAULT CURRENT_TIMESTAMP);
        INSERT INTO notes (text, at) VALUES ('tea', '1999-01-01');";
    std::fs::write(dir.path().join("db/1.sql"), schema).unwrap();
    let python = if cfg!(windows) { "python" } else { "python3" };
    let port = common::free_port();
    let config = format!(
        r#"
[services.notes]
start = ["{python}", "app.py"]
runtime = "python"
port = {port}
ready = "/"
database = "notes"

[databases.notes]
engine = "sqlite"
migrations = "db"
url = "file:{{path}}"

[slices.notes]
services = ["notes"]

[world]
slice = "notes"
clock = {{ start = "2020-01-01T00:00:00Z" }}
"#
    );
    std::fs::write(dir.path().join("spul.toml"), config).unwrap();
    let timelines = dir.path().join(".spul/timelines");
    let daemon = Daemon::new(Wired::new(Driver::new(dir.path()), timelines.clone()).unwrap());

    for test in ["one", "two"] {
        let new = json!({"client": "none", "test": format!("@acme/notes::{test}")});
        let new = call(&daemon, Method::SessionNew, new).await;
        let session = &new["session"];
        let ask = |method: &str| json!({"session": session, "service": "notes", "method": method, "path": "/"});
        let wrote = call(&daemon, Method::HttpSend, ask("POST")).await;
        // The second session has none of what the first wrote.
        let notes = json!([["tea", "1999-01-01"], ["milk", "2020-01-01 00:00:00"]]);
        assert_eq!(wrote["body"], notes);
        let tomorrow = json!({"session": session, "ms": 86_400_000});
        call(&daemon, Method::ClockAdvance, tomorrow).await;
        let wrote = call(&daemon, Method::HttpSend, ask("POST")).await;
        assert_eq!(wrote["body"][2], json!(["milk", "2020-01-02 00:00:00"]));

        let asked = json!({"run": new["run"]});
        let asked = call(&daemon, Method::TimelineQuery, asked)
            .await
            .to_string();
        assert!(
            asked.contains("INSERT INTO notes (text) VALUES ('milk')"),
            "{asked}"
        );
        assert!(asked.contains(r#""database":"notes""#), "{asked}");
        assert!(!asked.contains(".sqlite3"), "{asked}");

        call(&daemon, Method::SessionEnd, json!({"session": session})).await;
        let run = new["run"].as_str().unwrap();
        let run = Store::open(&timelines).unwrap().run_info(run).unwrap();
        assert_eq!(run.outcome, RunOutcome::Pass);
        assert_eq!(run.nondeterminism, Vec::<String>::new());
    }
}
