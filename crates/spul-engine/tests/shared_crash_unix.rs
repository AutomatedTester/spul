//! A browser that goes while two sessions share it: both say that Spul lost
//! it, and the next session has another.
//!
//! It stops every process this one started, so this file has one test.
//!
//! It needs a browser (see `LaunchOptions::try_from_env`). Without it the
//! test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as it is in
//! CI.
#![cfg(unix)]

use std::{process::Command, time::Duration};

use serde_json::{json, Value};
use spul_browser::browser::{BrowserKind, LaunchOptions};
use spul_build::driver::Driver;
use spul_daemon::{Daemon, Dispatch};
use spul_engine::Wired;
use spul_protocol::protocol::{ErrorKind, Method};

#[tokio::test]
async fn a_shared_browser_that_goes_is_a_tool_error_in_each_of_its_sessions() {
    let options = match LaunchOptions::try_from_env() {
        Ok(options) => options,
        Err(why) => {
            let required = std::env::var_os("SPUL_REQUIRE_BROWSER").is_some();
            assert!(!required, "SPUL_REQUIRE_BROWSER is set but {why}");
            eprintln!("skipped: {why}");
            return;
        }
    };
    if options.browser == BrowserKind::Firefox {
        eprintln!("skipped: sessions do not share a Firefox");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let engine = Wired::new(Driver::new(dir.path()), dir.path().join("timelines"))
        .unwrap()
        .with_browser(Some(options))
        .keeping_browsers_warm();
    let launches = engine.launches();
    let daemon = Daemon::new(engine);
    let call = |method: Method, params: Value| {
        tokio::time::timeout(Duration::from_secs(60), daemon.call(method, params))
    };
    let start = || async {
        let new = call(Method::SessionNew, json!({})).await.unwrap().unwrap();
        json!({"session": new["session"]})
    };
    let open = |session: &Value| {
        let url = "data:text/html,<h1>Shop</h1>";
        call(
            Method::AppOpen,
            json!({"session": session["session"], "url": url}),
        )
    };

    let both = [start().await, start().await];
    for session in &both {
        open(session).await.unwrap().unwrap();
    }
    assert_eq!(launches.count(), 1);

    let me = std::process::id().to_string();
    let children = Command::new("pgrep").args(["-P", &me]).output().unwrap();
    let children = String::from_utf8(children.stdout).unwrap();
    let killed = Command::new("kill")
        .arg("-KILL")
        .args(children.lines())
        .status();
    assert!(killed.unwrap().success());

    for session in &both {
        let lost = open(session).await.unwrap().unwrap_err();
        assert_eq!(lost.data.kind, ErrorKind::ToolError, "{lost:?}");
    }
    let next = start().await;
    open(&next).await.unwrap().unwrap();
    assert_eq!(launches.count(), 2);
    for session in both {
        let _ = call(Method::SessionEnd, session).await.unwrap();
    }
    call(Method::SessionEnd, next).await.unwrap().unwrap();
    daemon.shutdown().await;
}
