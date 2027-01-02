//! The real daemon: sessions, routing to an [`Engine`], bounded replies and
//! the third outcome. The engine here is a fake, so these tests pin down what
//! the daemon itself guarantees whatever sits behind it.

use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use spul_daemon::{
    engine::{Engine, EngineResult, Session, Unwired},
    Daemon, Dispatch,
};
use spul_protocol::{
    protocol::{
        ActPerformParams, ActPerformResult, AppOpenParams, AppOpenResult, AssertHistoryParams,
        AssertResult, AssertStateParams, Bounds, BuildRunParams, Error, ErrorKind, ItemOutcome,
        Method, Node, Outcome, Response, RunItem, TestRunParams, TimelineQueryParams, TreeDiff,
    },
    timeline::{Event, Stream},
    tool::ToolError,
};
use tokio::{net::TcpListener, sync::oneshot};
use tokio_tungstenite::{connect_async, tungstenite::Message};

// ---------------------------------------------------------------- fakes

fn node(id: &str, role: &str, name: &str, children: Vec<Node>) -> Node {
    Node {
        id: id.into(),
        role: role.into(),
        name: name.into(),
        value: None,
        states: vec![],
        actions: vec![],
        bounds: Bounds {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        },
        owner: None,
        children,
    }
}

/// document > dialog "Payment" > (button "Pay", button "Cancel")
fn checkout() -> Node {
    node(
        "n0",
        "document",
        "Checkout",
        vec![node(
            "n1",
            "dialog",
            "Payment",
            vec![
                node("n2", "button", "Pay", vec![]),
                node("n3", "button", "Cancel", vec![]),
            ],
        )],
    )
}

/// A list of 50 rows, each holding one cell. The row ids need encoding to
/// fit the handle pattern.
fn wide() -> Node {
    let rows = (0..50)
        .map(|i| {
            node(
                &format!("row/{i}"),
                "row",
                &format!("Row number {i}"),
                vec![node(&format!("cell/{i}"), "cell", "x", vec![])],
            )
        })
        .collect();
    node("list", "list", "Orders", rows)
}

fn event(seq: u64) -> Event {
    Event {
        seq,
        t: seq * 1000,
        stream: Stream::Log,
        run: "r-fake".into(),
        cause: None,
        origin: None,
        body: json!({"level": "info", "text": format!("line {seq} ................................")}),
    }
}

#[derive(Default)]
struct Fake {
    items: Vec<RunItem>,
    /// Concurrent `act.perform` calls right now, and the most seen at once.
    acting: AtomicUsize,
    most_acting: AtomicUsize,
    /// When set, each `act.perform` waits (up to five seconds) until this
    /// many are in flight at once, so overlap does not depend on timing.
    meet: Option<usize>,
    acted: tokio::sync::Notify,
    /// When set, `build.run` reports that it started, then hangs until its
    /// future is dropped, which fires the second sender.
    hang_build: std::sync::Mutex<Option<(oneshot::Sender<()>, oneshot::Sender<()>)>>,
    /// When set, `act.perform` reports that it started, then hangs.
    hang_act: std::sync::Mutex<Option<oneshot::Sender<()>>>,
    /// Serve a wide list instead of the checkout tree.
    wide: bool,
    /// How many times `session_ended` ran.
    ended: AtomicUsize,
}

/// Sends on drop, so a test can see a call's future was dropped.
struct DropSignal(Option<oneshot::Sender<()>>);
impl Drop for DropSignal {
    fn drop(&mut self) {
        if let Some(tx) = self.0.take() {
            let _ = tx.send(());
        }
    }
}

#[async_trait]
impl Engine for Fake {
    async fn session_ended(&self, _: &Session) -> EngineResult<()> {
        self.ended.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    async fn app_open(&self, _: &Session, p: AppOpenParams) -> EngineResult<AppOpenResult> {
        if p.url.contains("panic") {
            panic!("engine bug");
        }
        Ok(AppOpenResult { version: 1 })
    }
    async fn act(&self, _: &Session, _: ActPerformParams) -> EngineResult<ActPerformResult> {
        let hang = self.hang_act.lock().unwrap().take();
        if let Some(started) = hang {
            let _ = started.send(());
            std::future::pending::<()>().await;
        }
        let now = self.acting.fetch_add(1, Ordering::SeqCst) + 1;
        self.most_acting.fetch_max(now, Ordering::SeqCst);
        self.acted.notify_waiters();
        match self.meet {
            Some(n) => {
                let _ = tokio::time::timeout(std::time::Duration::from_secs(5), async {
                    while self.most_acting.load(Ordering::SeqCst) < n {
                        let notified = self.acted.notified();
                        if self.most_acting.load(Ordering::SeqCst) >= n {
                            break;
                        }
                        notified.await;
                    }
                })
                .await;
            }
            None => tokio::time::sleep(std::time::Duration::from_millis(30)).await,
        }
        self.acting.fetch_sub(1, Ordering::SeqCst);
        Ok(ActPerformResult {
            outcome: Outcome::Pass,
            received_by: "n2".into(),
            diff: TreeDiff {
                from_version: 1,
                to_version: 2,
                ops: vec![],
            },
            bytes: None,
            handles: None,
            downloads: None,
        })
    }
    async fn tree(&self, _: &Session) -> EngineResult<(u64, Node)> {
        Ok((7, if self.wide { wide() } else { checkout() }))
    }
    async fn assert_state(&self, _: &Session, _: AssertStateParams) -> EngineResult<AssertResult> {
        Ok(AssertResult {
            outcome: Outcome::Fail,
            detail: "Pay is disabled".into(),
            events: None,
            error_code: None,
            candidates: None,
        })
    }
    async fn assert_history(
        &self,
        _: &Session,
        _: AssertHistoryParams,
    ) -> EngineResult<AssertResult> {
        Err(ToolError::Internal("timeline store unreadable".into()).into())
    }
    async fn events(&self, q: &TimelineQueryParams) -> EngineResult<Vec<Event>> {
        if q.run != "r-fake" {
            return Err(Error::new(
                ErrorKind::NotFound,
                format!("no run {:?}", q.run),
            ));
        }
        let from = q.from_seq.unwrap_or(0);
        Ok((from..10).map(event).collect())
    }
    async fn build(&self, _run: &str, _: BuildRunParams) -> EngineResult<Vec<RunItem>> {
        let hang = self.hang_build.lock().unwrap().take();
        if let Some((started, dropped)) = hang {
            let _guard = DropSignal(Some(dropped));
            let _ = started.send(());
            std::future::pending::<()>().await;
        }
        Ok(self.items.clone())
    }
    async fn test(&self, _run: &str, _: TestRunParams) -> EngineResult<Vec<RunItem>> {
        Ok(self.items.clone())
    }
}

fn item(name: &str, outcome: ItemOutcome) -> RunItem {
    RunItem {
        name: name.into(),
        outcome,
        reason: None,
        error_code: None,
        details: None,
    }
}

// ---------------------------------------------------------------- helpers

async fn rpc(daemon: &dyn Dispatch, method: &str, params: Value) -> Response {
    let text = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string();
    spul_daemon::handle(&text, daemon).await
}

#[track_caller]
fn ok(reply: Response) -> Value {
    match reply {
        Response::Ok(ok) => ok.result,
        Response::Err(e) => panic!("expected a result, got {e:?}"),
    }
}

#[track_caller]
fn err(reply: Response) -> Error {
    match reply {
        Response::Err(e) => e.error,
        Response::Ok(ok) => panic!("expected an error, got {ok:?}"),
    }
}

#[track_caller]
fn schema_valid(def: &str, value: &Value) {
    let errs =
        spul_protocol::validate::errors(spul_protocol::validate::Schema::Protocol, def, value);
    assert!(errs.is_empty(), "{value} is not a valid {def}: {errs:#?}");
}

async fn new_session(daemon: &dyn Dispatch) -> (String, String) {
    let r = ok(rpc(daemon, "session.new", json!({})).await);
    schema_valid("SessionNewResult", &r);
    (
        r["session"].as_str().unwrap().to_string(),
        r["run"].as_str().unwrap().to_string(),
    )
}

// ---------------------------------------------------------------- sessions

#[tokio::test]
async fn each_session_gets_its_own_id_and_run() {
    let daemon = Daemon::new(Fake::default());
    let (s1, r1) = new_session(&daemon).await;
    let (s2, r2) = new_session(&daemon).await;
    assert_ne!(s1, s2);
    assert_ne!(r1, r2);
}

#[tokio::test]
async fn a_call_on_an_unknown_session_is_not_found_and_points_to_session_new() {
    let daemon = Daemon::new(Fake::default());
    let e = err(rpc(&daemon, "tree.get", json!({"session": "nope"})).await);
    assert_eq!(e.data.kind, ErrorKind::NotFound);
    assert!(e.message.contains("nope"), "{}", e.message);
    assert_eq!(e.data.next.len(), 1);
    assert_eq!(e.data.next[0].method, Method::SessionNew);
}

#[tokio::test]
async fn an_ended_session_is_gone() {
    let daemon = Daemon::new(Fake::default());
    let (s, _) = new_session(&daemon).await;
    assert_eq!(
        ok(rpc(&daemon, "session.end", json!({"session": s})).await),
        json!({})
    );
    let e = err(rpc(&daemon, "tree.get", json!({"session": s})).await);
    assert_eq!(e.data.kind, ErrorKind::NotFound);
    let e = err(rpc(&daemon, "session.end", json!({"session": s})).await);
    assert_eq!(e.data.kind, ErrorKind::NotFound);
}

// ---------------------------------------------------------------- the third outcome

#[tokio::test]
async fn an_unwired_daemon_answers_every_method_with_not_implemented() {
    let daemon = Daemon::new(Unwired);
    let (s, run) = new_session(&daemon).await;
    let locator = json!({"role": "button", "name": "Pay"});
    let calls = [
        (
            "app.open",
            json!({"session": s, "url": "http://localhost/"}),
        ),
        (
            "act.perform",
            json!({"session": s, "intent": "tap", "locator": locator}),
        ),
        ("tree.get", json!({"session": s})),
        (
            "assert.state",
            json!({"session": s, "locator": locator, "expect": {"visible": true}}),
        ),
        (
            "assert.history",
            json!({"session": s, "predicate": "never", "subject": {"stream": "log"}}),
        ),
        ("timeline.query", json!({"run": run})),
        ("build.run", json!({})),
        ("test.run", json!({"selection": "all"})),
        ("clock.advance", json!({"session": s, "ms": 1000})),
        ("clock.now", json!({"session": s})),
        ("timeline.diverge", json!({"run": run})),
        (
            "snapshot.save",
            json!({"session": s, "name": "empty", "setup": "e2e/snapshots/empty.ts",
                   "inputs": format!("sha256:{}", "ab".repeat(32))}),
        ),
        (
            "snapshot.restore",
            json!({"session": s, "id": format!("sha256:{}", "cd".repeat(32))}),
        ),
        ("snapshot.report", json!({"session": s})),
    ];
    for (method, params) in calls {
        let e = err(rpc(&daemon, method, params).await);
        assert_eq!(e.data.kind, ErrorKind::NotImplemented, "{method}: {e:?}");
    }
}

#[tokio::test]
async fn an_engine_failure_is_a_tool_error_not_a_verdict() {
    let daemon = Daemon::new(Fake::default());
    let (s, _) = new_session(&daemon).await;
    let e = err(rpc(
        &daemon,
        "assert.history",
        json!({"session": s, "predicate": "never", "subject": {"stream": "log"}}),
    )
    .await);
    assert_eq!(e.data.kind, ErrorKind::ToolError);
    assert!(e.message.contains("timeline store unreadable"));
}

#[tokio::test]
async fn engine_errors_keep_their_kind() {
    let daemon = Daemon::new(Fake::default());
    let e = err(rpc(&daemon, "timeline.query", json!({"run": "r-missing"})).await);
    assert_eq!(e.data.kind, ErrorKind::NotFound);
}

#[tokio::test]
async fn every_result_is_schema_valid() {
    let daemon = Daemon::new(Fake {
        items: vec![item("a", ItemOutcome::Pass)],
        ..Fake::default()
    });
    let (s, _) = new_session(&daemon).await;
    let locator = json!({"role": "button", "name": "Pay"});
    let calls = [
        (
            Method::AppOpen,
            json!({"session": s, "url": "http://localhost/"}),
        ),
        (
            Method::ActPerform,
            json!({"session": s, "intent": "tap", "locator": locator}),
        ),
        (Method::TreeGet, json!({"session": s})),
        (
            Method::AssertState,
            json!({"session": s, "locator": locator, "expect": {"visible": true}}),
        ),
        (Method::TimelineQuery, json!({"run": "r-fake"})),
        (Method::BuildRun, json!({})),
        (Method::TestRun, json!({"selection": "all"})),
    ];
    for (method, params) in calls {
        let result = ok(rpc(&daemon, method.as_str(), params).await);
        schema_valid(method.result_def().unwrap(), &result);
    }
}

// ---------------------------------------------------------------- runs

async fn run_outcome(items: Vec<RunItem>) -> Value {
    let daemon = Daemon::new(Fake {
        items,
        ..Fake::default()
    });
    ok(rpc(&daemon, "test.run", json!({"selection": "all"})).await)
}

#[tokio::test]
async fn a_run_passes_only_when_every_item_passes_or_is_skipped() {
    let r = run_outcome(vec![
        item("a", ItemOutcome::Pass),
        item("b", ItemOutcome::Skipped),
    ])
    .await;
    assert_eq!(r["outcome"], "pass");
    assert!(r["run"].as_str().unwrap().starts_with("r-"));
    assert_eq!(r["items"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn a_failing_item_fails_the_run() {
    let r = run_outcome(vec![
        item("a", ItemOutcome::ToolError),
        item("b", ItemOutcome::Fail),
    ])
    .await;
    assert_eq!(r["outcome"], "fail");
}

#[tokio::test]
async fn a_tool_error_item_without_failures_is_a_tool_error_run() {
    let r = run_outcome(vec![
        item("a", ItemOutcome::Pass),
        item("b", ItemOutcome::ToolError),
    ])
    .await;
    assert_eq!(r["outcome"], "tool_error");
}

#[tokio::test]
async fn an_empty_run_is_a_tool_error_because_nothing_was_checked() {
    let r = run_outcome(vec![]).await;
    assert_eq!(r["outcome"], "tool_error");
}

#[tokio::test]
async fn a_run_where_everything_was_skipped_passes() {
    let r = run_outcome(vec![item("a", ItemOutcome::Skipped)]).await;
    assert_eq!(r["outcome"], "pass");
}

// ---------------------------------------------------------------- bounded replies

#[tokio::test]
async fn tree_get_reports_its_size_and_cuts_nothing_by_default() {
    let daemon = Daemon::new(Fake::default());
    let (s, _) = new_session(&daemon).await;
    let r = ok(rpc(&daemon, "tree.get", json!({"session": s})).await);
    assert_eq!(r["version"], 7);
    assert_eq!(r["root"], serde_json::to_value(checkout()).unwrap());
    assert_eq!(r["bytes"], r.to_string().len());
    assert_eq!(r["handles"], json!([]));
}

#[tokio::test]
async fn tree_get_depth_cuts_deeper_nodes_and_hands_back_a_handle() {
    let daemon = Daemon::new(Fake::default());
    let (s, _) = new_session(&daemon).await;
    let r = ok(rpc(&daemon, "tree.get", json!({"session": s, "depth": 1})).await);
    schema_valid("TreeGetResult", &r);
    let dialog = &r["root"]["children"][0];
    assert_eq!(dialog["id"], "n1");
    assert_eq!(dialog["children"], json!([]));
    let h = r["handles"].as_array().unwrap();
    assert_eq!(h.len(), 1);
    let drilled = ok(rpc(&daemon, "tree.get", json!({"session": s, "handle": h[0]})).await);
    assert_eq!(drilled["root"]["id"], "n1");
    assert_eq!(r["bytes"], r.to_string().len());
}

#[tokio::test]
async fn tree_get_depth_zero_is_the_root_alone() {
    let daemon = Daemon::new(Fake::default());
    let (s, _) = new_session(&daemon).await;
    let r = ok(rpc(&daemon, "tree.get", json!({"session": s, "depth": 0})).await);
    assert_eq!(r["root"]["children"], json!([]));
    let h = r["handles"].as_array().unwrap();
    assert_eq!(h.len(), 1);
    let drilled = ok(rpc(&daemon, "tree.get", json!({"session": s, "handle": h[0]})).await);
    assert_eq!(drilled["root"]["id"], "n0");
    assert_eq!(drilled["root"]["children"][0]["id"], "n1");
}

#[tokio::test]
async fn tree_get_max_bytes_keeps_the_reply_within_budget() {
    let daemon = Daemon::new(Fake::default());
    let (s, _) = new_session(&daemon).await;
    let full = checkout();
    let full_len = serde_json::to_string(&full).unwrap().len() as u64;
    let budget = full_len - 1;
    let r = ok(rpc(
        &daemon,
        "tree.get",
        json!({"session": s, "max_bytes": budget}),
    )
    .await);
    schema_valid("TreeGetResult", &r);
    assert!(r["bytes"].as_u64().unwrap() <= budget, "{r}");
    assert!(
        r.to_string().len() as u64 <= budget,
        "the whole reply counts: {r}"
    );
    assert!(!r["handles"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn tree_get_with_a_handle_drills_into_that_subtree() {
    let daemon = Daemon::new(Fake::default());
    let (s, _) = new_session(&daemon).await;
    let top = ok(rpc(&daemon, "tree.get", json!({"session": s, "depth": 1})).await);
    let h = &top["handles"][0];
    let r = ok(rpc(&daemon, "tree.get", json!({"session": s, "handle": h})).await);
    assert_eq!(r["root"]["id"], "n1");
    assert_eq!(r["root"]["children"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn a_stale_handle_is_not_found_and_points_to_a_fresh_tree_get() {
    let daemon = Daemon::new(Fake::default());
    let (s, _) = new_session(&daemon).await;
    let e = err(rpc(
        &daemon,
        "tree.get",
        json!({"session": s, "handle": "h:gone"}),
    )
    .await);
    assert_eq!(e.data.kind, ErrorKind::NotFound);
    assert_eq!(e.data.next[0].method, Method::TreeGet);
    assert_eq!(e.data.next[0].params, Some(json!({"session": s})));
}

#[tokio::test]
async fn timeline_query_pages_by_bytes_with_next_seq() {
    let daemon = Daemon::new(Fake::default());
    let one = serde_json::to_string(&event(0)).unwrap().len() as u64;
    let budget = one * 3 + 10;
    let r = ok(rpc(
        &daemon,
        "timeline.query",
        json!({"run": "r-fake", "max_bytes": budget}),
    )
    .await);
    schema_valid("TimelineQueryResult", &r);
    let events = r["events"].as_array().unwrap();
    assert!(!events.is_empty() && events.len() < 10, "{}", events.len());
    assert!(r["bytes"].as_u64().unwrap() <= budget);
    assert_eq!(r["bytes"], r.to_string().len());
    let next = r["next_seq"].as_u64().unwrap();
    assert_eq!(next, events.len() as u64);

    let r2 = ok(rpc(
        &daemon,
        "timeline.query",
        json!({"run": "r-fake", "from_seq": next, "max_bytes": budget}),
    )
    .await);
    assert_eq!(r2["events"][0]["seq"], next);
}

#[tokio::test]
async fn timeline_query_within_budget_has_no_next_seq() {
    let daemon = Daemon::new(Fake::default());
    let r = ok(rpc(&daemon, "timeline.query", json!({"run": "r-fake"})).await);
    assert_eq!(r["events"].as_array().unwrap().len(), 10);
    assert!(r.get("next_seq").is_none());
}

#[tokio::test]
async fn timeline_query_always_makes_progress() {
    let daemon = Daemon::new(Fake::default());
    let r = ok(rpc(
        &daemon,
        "timeline.query",
        json!({"run": "r-fake", "max_bytes": 1}),
    )
    .await);
    assert_eq!(r["events"].as_array().unwrap().len(), 1);
    assert_eq!(r["next_seq"], 1);
}

#[tokio::test]
async fn every_row_of_a_wide_list_can_be_reached_by_following_handles() {
    let daemon = Daemon::new(Fake {
        wide: true,
        ..Fake::default()
    });
    let (s, _) = new_session(&daemon).await;
    let budget = 1500;
    let mut rows = Vec::new();
    let mut pending = vec![None::<String>];
    let mut calls = 0;
    while let Some(handle) = pending.pop() {
        calls += 1;
        assert!(calls < 200, "handles never ran out");
        let mut params = json!({"session": s, "max_bytes": budget});
        if let Some(h) = &handle {
            params["handle"] = json!(h);
        }
        let r = ok(rpc(&daemon, "tree.get", params).await);
        schema_valid("TreeGetResult", &r);
        assert!(r.to_string().len() <= budget, "over budget: {r}");
        for h in r["handles"].as_array().unwrap() {
            let h = h.as_str().unwrap().to_string();
            assert_ne!(
                Some(&h),
                handle.as_ref(),
                "a handle must not point back at itself"
            );
            pending.insert(0, Some(h));
        }
        if r["root"]["id"] == "list" {
            for row in r["root"]["children"].as_array().unwrap() {
                rows.push(row["id"].as_str().unwrap().to_string());
            }
        }
    }
    let expected: Vec<String> = (0..50).map(|i| format!("row/{i}")).collect();
    assert_eq!(rows, expected);
}

#[tokio::test]
async fn an_encoded_handle_drills_into_its_node() {
    let daemon = Daemon::new(Fake {
        wide: true,
        ..Fake::default()
    });
    let (s, _) = new_session(&daemon).await;
    let list = ok(rpc(&daemon, "tree.get", json!({"session": s, "depth": 1})).await);
    // Row ids hold a slash, which the handle pattern does not allow.
    let h = list["handles"][7].as_str().unwrap();
    schema_valid("Handle", &json!(h));
    let r = ok(rpc(&daemon, "tree.get", json!({"session": s, "handle": h})).await);
    assert_eq!(r["root"]["id"], "row/7");
    assert_eq!(r["root"]["children"][0]["id"], "cell/7");
}

// ---------------------------------------------------------------- over the wire

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn start(daemon: Daemon) -> Socket {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(spul_daemon::serve(listener, Arc::new(daemon)));
    connect_async(format!("ws://{addr}")).await.unwrap().0
}

async fn send(socket: &mut Socket, id: u64, method: &str, params: Value) {
    let text = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string();
    socket.send(Message::Text(text.into())).await.unwrap();
}

async fn recv(socket: &mut Socket) -> Response {
    loop {
        match socket.next().await.expect("server closed").unwrap() {
            Message::Text(t) => return serde_json::from_str(&t).unwrap(),
            Message::Ping(_) | Message::Pong(_) => continue,
            other => panic!("unexpected frame {other:?}"),
        }
    }
}

fn reply_id(r: &Response) -> Option<u64> {
    match r {
        Response::Ok(ok) => Some(ok.id),
        Response::Err(e) => e.id,
    }
}

/// A fake whose `build.run` hangs. Returns the started and dropped signals.
fn hanging() -> (Fake, oneshot::Receiver<()>, oneshot::Receiver<()>) {
    let (started_tx, started_rx) = oneshot::channel();
    let (dropped_tx, dropped_rx) = oneshot::channel();
    let fake = Fake::default();
    *fake.hang_build.lock().unwrap() = Some((started_tx, dropped_tx));
    (fake, started_rx, dropped_rx)
}

#[tokio::test]
async fn a_slow_call_does_not_hold_up_the_next_one() {
    let (fake, started, _dropped) = hanging();
    let mut socket = start(Daemon::new(fake)).await;

    send(&mut socket, 1, "build.run", json!({})).await;
    started.await.unwrap();
    send(&mut socket, 2, "session.new", json!({})).await;
    let reply = recv(&mut socket).await;
    assert_eq!(reply_id(&reply), Some(2));
}

#[tokio::test]
async fn closing_the_connection_cancels_its_calls() {
    let (fake, started, dropped) = hanging();
    let mut socket = start(Daemon::new(fake)).await;

    send(&mut socket, 1, "build.run", json!({})).await;
    started.await.unwrap();
    socket.close(None).await.unwrap();
    drop(socket);
    tokio::time::timeout(std::time::Duration::from_secs(5), dropped)
        .await
        .expect("the hanging call was not cancelled")
        .unwrap();
}

#[tokio::test]
async fn an_engine_panic_is_a_tool_error_reply() {
    let mut socket = start(Daemon::new(Fake::default())).await;
    send(&mut socket, 1, "session.new", json!({})).await;
    let Response::Ok(created) = recv(&mut socket).await else {
        panic!()
    };
    let s = created.result["session"].as_str().unwrap().to_string();
    send(
        &mut socket,
        2,
        "app.open",
        json!({"session": s, "url": "http://panic/"}),
    )
    .await;
    let reply = tokio::time::timeout(std::time::Duration::from_secs(5), recv(&mut socket))
        .await
        .expect("no reply to a call whose engine panicked");
    let Response::Err(e) = reply else {
        panic!("expected an error, got {reply:?}")
    };
    assert_eq!(e.id, Some(2));
    assert_eq!(e.error.data.kind, ErrorKind::ToolError);
}

#[tokio::test]
async fn a_binary_frame_gets_an_invalid_request_reply() {
    let mut socket = start(Daemon::new(Fake::default())).await;
    socket
        .send(Message::Binary(b"{}".to_vec().into()))
        .await
        .unwrap();
    let reply = tokio::time::timeout(std::time::Duration::from_secs(5), recv(&mut socket))
        .await
        .expect("no reply to a binary frame");
    let Response::Err(e) = reply else {
        panic!("expected an error, got {reply:?}")
    };
    assert_eq!(e.id, None);
    assert_eq!(e.error.data.kind, ErrorKind::InvalidRequest);
}

#[tokio::test]
async fn ending_a_session_finishes_even_if_its_caller_goes_away() {
    let (started_tx, started_rx) = oneshot::channel();
    let fake = Arc::new(Fake::default());
    *fake.hang_act.lock().unwrap() = Some(started_tx);
    let mut socket = start(Daemon::new(SharedFake(fake.clone()))).await;
    send(&mut socket, 1, "session.new", json!({})).await;
    let Response::Ok(created) = recv(&mut socket).await else {
        panic!()
    };
    let s = created.result["session"].as_str().unwrap().to_string();
    let locator = json!({"role": "button", "name": "Pay"});
    send(
        &mut socket,
        2,
        "act.perform",
        json!({"session": s, "intent": "tap", "locator": locator}),
    )
    .await;
    started_rx.await.unwrap();
    // session.end now waits behind the hanging act. A later call's reply
    // tells us the daemon has picked the end up.
    send(&mut socket, 3, "session.end", json!({"session": s})).await;
    send(&mut socket, 4, "session.new", json!({})).await;
    assert_eq!(reply_id(&recv(&mut socket).await), Some(4));
    socket.close(None).await.unwrap();
    drop(socket);
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while fake.ended.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the session was never torn down");
}

#[tokio::test]
async fn calls_on_one_session_run_one_at_a_time() {
    let fake = Arc::new(Fake::default());
    let daemon = Daemon::new(SharedFake(fake.clone()));
    let mut socket = start(daemon).await;
    send(&mut socket, 1, "session.new", json!({})).await;
    let Response::Ok(created) = recv(&mut socket).await else {
        panic!()
    };
    let s = created.result["session"].as_str().unwrap().to_string();
    let locator = json!({"role": "button", "name": "Pay"});
    for id in 2..5 {
        send(
            &mut socket,
            id,
            "act.perform",
            json!({"session": s, "intent": "tap", "locator": locator}),
        )
        .await;
    }
    for _ in 2..5 {
        assert!(matches!(recv(&mut socket).await, Response::Ok(_)));
    }
    assert_eq!(fake.most_acting.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn calls_on_different_sessions_run_side_by_side() {
    let fake = Arc::new(Fake {
        meet: Some(2),
        ..Fake::default()
    });
    let daemon = Daemon::new(SharedFake(fake.clone()));
    let mut socket = start(daemon).await;
    let mut sessions = vec![];
    for id in 0..2 {
        send(&mut socket, id, "session.new", json!({})).await;
        let Response::Ok(created) = recv(&mut socket).await else {
            panic!()
        };
        sessions.push(created.result["session"].as_str().unwrap().to_string());
    }
    let locator = json!({"role": "button", "name": "Pay"});
    for (i, s) in sessions.iter().enumerate() {
        send(
            &mut socket,
            10 + i as u64,
            "act.perform",
            json!({"session": s, "intent": "tap", "locator": locator}),
        )
        .await;
    }
    for _ in 0..2 {
        assert!(matches!(recv(&mut socket).await, Response::Ok(_)));
    }
    assert_eq!(fake.most_acting.load(Ordering::SeqCst), 2);
}

/// Lets a test keep a handle on the fake after the daemon owns it.
struct SharedFake(Arc<Fake>);

#[async_trait]
impl Engine for SharedFake {
    async fn session_ended(&self, s: &Session) -> EngineResult<()> {
        self.0.session_ended(s).await
    }
    async fn act(&self, s: &Session, p: ActPerformParams) -> EngineResult<ActPerformResult> {
        self.0.act(s, p).await
    }
}

/// An engine whose sessions start when the test says.
#[derive(Default)]
struct Queue {
    turn: tokio::sync::Notify,
    asked: tokio::sync::Notify,
    ended: tokio::sync::Notify,
}

struct SharedQueue(Arc<Queue>);

#[async_trait]
impl Engine for SharedQueue {
    async fn session_started(
        &self,
        _: &Session,
    ) -> EngineResult<Option<spul_protocol::protocol::SessionSnapshot>> {
        self.0.asked.notify_one();
        self.0.turn.notified().await;
        Ok(None)
    }
    async fn session_ended(&self, _: &Session) -> EngineResult<()> {
        self.0.ended.notify_one();
        Ok(())
    }
}

/// It would keep its port, and nobody knows its id to end it.
#[tokio::test]
async fn a_session_whose_client_left_before_it_started_ends() {
    let queue = Arc::new(Queue::default());
    let daemon = Arc::new(Daemon::new(SharedQueue(queue.clone())));
    let asks = {
        let daemon = daemon.clone();
        tokio::spawn(async move { daemon.call(Method::SessionNew, json!({})).await })
    };
    queue.asked.notified().await;
    asks.abort();
    assert!(asks.await.unwrap_err().is_cancelled());
    queue.turn.notify_one();
    let ended = queue.ended.notified();
    tokio::time::timeout(std::time::Duration::from_secs(10), ended)
        .await
        .expect("the session has not ended");
}

// ---------------------------------------------------------------- in process

#[tokio::test]
async fn params_the_schema_refuses_are_invalid_params_in_process_too() {
    // An in-process caller (spul mcp, spul test) skips the WebSocket, so
    // the daemon itself must check params against the schema: a missing
    // field is the caller's mistake, never a tool error.
    let daemon = Daemon::new(Fake::default());
    let e = daemon.call(Method::TestRun, json!({})).await.unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::InvalidParams, "{e:?}");
    assert!(e.message.contains("selection"), "{}", e.message);
    let e = daemon
        .call(Method::TestRun, json!({"selection": "some"}))
        .await
        .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::InvalidParams, "{e:?}");
}
