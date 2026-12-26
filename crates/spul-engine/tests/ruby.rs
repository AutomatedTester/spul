//! A slice with a Ruby service: Spul loads the probe into it, and it follows
//! the world's clock. Skips without Ruby 3.3 or later (`SPUL_RUBY`, or `ruby`
//! on the `PATH`), unless `SPUL_REQUIRE_RUBY` is `1`.

use std::{process::Command, time::Duration};

use serde_json::{json, Value};
use spul_build::driver::Driver;
use spul_daemon::{Daemon, Dispatch};
use spul_engine::Wired;
use spul_protocol::{protocol::Method, timeline::RunOutcome};
use spul_timeline::Store;

/// Ruby's own library only. It answers with the year, and with the second its
/// other thread woke in, five after it began.
const APP: &str = r#"
require "socket"
abort "no probe" unless SpulProbe.connected?
woke = "null"
Thread.new { sleep 5; woke = Time.now.utc.sec }
server = TCPServer.new("127.0.0.1", Integer(ENV.fetch("PORT")))
loop do
  client = server.accept
  client.gets("\r\n\r\n")
  body = %({"year":#{Time.now.utc.year},"woke":#{woke}})
  client.write("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: #{body.size}\r\nConnection: close\r\n\r\n#{body}")
  client.close
end
"#;

/// The Ruby to run, or `None` where there is none new enough.
fn ruby() -> Option<String> {
    let ruby = std::env::var("SPUL_RUBY").unwrap_or_else(|_| "ruby".into());
    let new_enough = "exit((RUBY_VERSION.split('.').first(2).map(&:to_i) <=> [3, 3]) >= 0)";
    let found = Command::new(&ruby).args(["-e", new_enough]).output();
    if found.is_ok_and(|o| o.status.success()) {
        return Some(ruby);
    }
    let required = std::env::var("SPUL_REQUIRE_RUBY").as_deref() == Ok("1");
    assert!(!required, "{ruby} is not Ruby 3.3 or later");
    eprintln!("skipped: {ruby} is not Ruby 3.3 or later");
    None
}

async fn call(daemon: &Daemon, method: Method, params: Value) -> Value {
    tokio::time::timeout(Duration::from_secs(60), daemon.call(method, params))
        .await
        .expect("timed out")
        .unwrap()
}

#[tokio::test]
async fn a_ruby_service_runs_on_the_world_s_clock() {
    let Some(ruby) = ruby() else { return };
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("app.rb"), APP).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .unwrap()
        .port();
    let config = format!(
        r#"
[services.shop]
start = ['{ruby}', "app.rb"]
runtime = "ruby"
port = {port}
ready = "/up"

[slices.shop]
services = ["shop"]

[world]
slice = "shop"
clock = {{ start = "2020-01-01T00:00:00Z" }}
"#
    );
    std::fs::write(dir.path().join("spul.toml"), config).unwrap();
    let timelines = dir.path().join(".spul/timelines");
    let daemon = Daemon::new(Wired::new(Driver::new(dir.path()), timelines.clone()).unwrap());

    let new = json!({"client": "none", "test": "@acme/shop::wakes"});
    let new = call(&daemon, Method::SessionNew, new).await;
    let session = &new["session"];
    let send = json!({"session": session, "service": "shop", "method": "GET", "path": "/"});
    let asleep = call(&daemon, Method::HttpSend, send.clone()).await;
    assert_eq!(asleep["body"], json!({"year": 2020, "woke": null}));

    let next = json!({"session": session, "to": "next_timer"});
    let moved = call(&daemon, Method::ClockAdvance, next).await;
    assert_eq!(moved["to"], json!(5_000_000_000_u64), "{moved:#}");
    let awake = call(&daemon, Method::HttpSend, send).await;
    assert_eq!(awake["body"], json!({"year": 2020, "woke": 5}));

    call(&daemon, Method::SessionEnd, json!({"session": session})).await;
    let run = new["run"].as_str().unwrap();
    let run = Store::open(timelines).unwrap().run_info(run).unwrap();
    assert_eq!(run.outcome, RunOutcome::Pass);
    assert_eq!(run.nondeterminism, Vec::<String>::new());
}
