//! What a session asks of a warm browser (Chrome, or Firefox with
//! `SPUL_BROWSER=firefox`), and what the browser was asked for ahead of it.
//!
//! The count is of the whole process, so this file has one test.
//!
//! It needs that browser (see `LaunchOptions::try_from_env`). Without it the
//! test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as it is in
//! CI.

use std::time::Duration;

use serde_json::{json, Value};
use spul_browser::{
    browser::LaunchOptions,
    counts::{made_ahead, round_trips},
};
use spul_build::driver::Driver;
use spul_daemon::{Daemon, Dispatch};
use spul_engine::Wired;
use spul_protocol::protocol::Method;

/// A blank tab: its user context, the tab, what it listens to, where it saves
/// downloads, and the tree
/// and idle probes.
const TAB: u64 = 6;

/// What its record listens to. A world adds its gate and its clock.
const SESSION: u64 = 1;

async fn call(daemon: &Daemon, method: Method, params: Value) -> Value {
    daemon.call(method, params).await.unwrap()
}

/// Starts a session, and gives what the browser was asked for meanwhile.
async fn start(daemon: &Daemon) -> (Value, u64) {
    let before = round_trips();
    let new = call(daemon, Method::SessionNew, json!({})).await;
    (json!({"session": new["session"]}), round_trips() - before)
}

#[tokio::test]
async fn an_idle_browser_has_the_next_sessions_tab_ready() {
    let options = match LaunchOptions::try_from_env() {
        Ok(options) => options,
        Err(why) => {
            let required = std::env::var_os("SPUL_REQUIRE_BROWSER").is_some();
            assert!(!required, "SPUL_REQUIRE_BROWSER is set but {why}");
            eprintln!("skipped: {why}");
            return;
        }
    };
    let dir = tempfile::tempdir().unwrap();
    let engine = Wired::new(Driver::new(dir.path()), dir.path().join("timelines"))
        .unwrap()
        .with_browser(Some(options))
        .keeping_browsers_warm();
    let launches = engine.launches();
    let daemon = Daemon::new(engine);

    // Straight after another, a session has its tab opened for it.
    let (first, _) = start(&daemon).await;
    call(&daemon, Method::SessionEnd, first).await;
    let (second, asked) = start(&daemon).await;
    assert_eq!(asked, TAB + SESSION);

    // Left alone for a moment, the browser opens the next one's.
    // Counted from before the session ends: on a busy machine that takes
    // longer than the moment.
    let ahead = made_ahead();
    call(&daemon, Method::SessionEnd, second).await;
    let ended = round_trips();
    let ready = async {
        while made_ahead() < ahead + TAB {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), ready)
        .await
        .expect("no tab was opened ahead");
    // Nobody asked for it, so it is not counted until a session takes it: a
    // session asks for as much however long the browser was idle.
    assert_eq!(round_trips(), ended);
    let (third, asked) = start(&daemon).await;
    assert_eq!(asked, TAB + SESSION);
    // The tab, and at most the check that one opened a while ago answers.
    assert!(made_ahead() <= ahead + TAB + 1);

    // It works as any other.
    let mut open = third.clone();
    open["url"] = "data:text/html,<button>Pay</button>".into();
    call(&daemon, Method::AppOpen, open).await;
    let tree = call(&daemon, Method::TreeGet, third.clone()).await;
    assert!(tree.to_string().contains("Pay"), "{tree}");
    call(&daemon, Method::SessionEnd, third).await;
    assert_eq!(launches.count(), 1);
    daemon.shutdown().await;
}
