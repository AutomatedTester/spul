//! Bounded replies (spec/agents.md, "Bounded replies"): every method whose
//! reply can grow stays within `max_bytes`, reports its size in `bytes`,
//! and lists a handle for each part it cut, which `handle.read` returns
//! with nothing else to go on.

use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

use async_trait::async_trait;
use serde_json::{json, Value};
use spul_daemon::{
    engine::{Engine, EngineResult, Sent, Session},
    Daemon, Dispatch,
};
use spul_protocol::{
    protocol::{
        ActPerformParams, ActPerformResult, Bounds, BuildRunParams, Capability, Cause,
        ContractCheckParams, ContractCheckResult, ContractFinding, DivergeOutcome, DivergeParams,
        DivergeResult, Divergence, DivergenceFrames, DivergenceKind, Error, ErrorKind,
        ExchangeSide, FrameRef, GapFinding, GraphGapsParams, GraphGapsResult, HttpOutcome,
        HttpSendParams, HttpSendResult, ItemOutcome, Method, NextCall, Node, Outcome,
        RequestListParams, Response, RunItem, TestRunParams, TimelineQueryParams, TreeDiff, TreeOp,
    },
    timeline::{Event, NetworkPhase, Stream},
};

// ---------------------------------------------------------------- a big engine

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

/// A document holding a list of 60 rows, each holding one cell.
fn page() -> Node {
    let rows = (0..60)
        .map(|i| {
            node(
                &format!("row/{i}"),
                "row",
                &format!("Order number {i} of the long list"),
                vec![node(&format!("cell/{i}"), "cell", "x", vec![])],
            )
        })
        .collect();
    node(
        "doc",
        "document",
        "Orders",
        vec![node("list", "list", "Orders", rows)],
    )
}

fn items(prefix: &str) -> Vec<RunItem> {
    (0..120)
        .map(|i| RunItem {
            name: format!("{prefix}::test number {i}"),
            outcome: if i % 7 == 0 {
                ItemOutcome::Fail
            } else {
                ItemOutcome::Pass
            },
            reason: Some(format!("reason {i}: ..............................")),
            error_code: None,
            details: None,
        })
        .collect()
}

fn finding(list: &str, i: usize) -> GapFinding {
    GapFinding {
        id: format!("g:{list}.{i}"),
        target: format!("checkout/{list}/{i}"),
        line: format!("{list} finding {i} .................................."),
        tests: None,
        next: vec![NextCall {
            method: Method::SessionFork,
            params: Some(json!({"run": "r-base", "seq": i})),
            why: Some("exercise it".into()),
        }],
    }
}

fn event(seq: u64) -> Event {
    Event {
        seq,
        t: seq,
        stream: if seq % 2 == 0 {
            Stream::Log
        } else {
            Stream::Action
        },
        run: "r-big".into(),
        cause: None,
        origin: None,
        body: json!({"text": format!("event {seq} ........................................")}),
    }
}

#[derive(Default)]
struct Big {
    /// The tree's version; a test bumps it to expire handles.
    version: AtomicU64,
    /// Answer timeline.diverge with a reply far over any budget.
    oversized_diverge: bool,
    /// Answer act.perform with 300 small added subtrees.
    many_ops: bool,
    /// Answer timeline.diverge with a divergence of 300 causes.
    many_causes: bool,
    /// Answer timeline.diverge with a divergence whose frame after it is
    /// run r-frames' frame event 7, holding [`png`].
    framed: bool,
}

/// The image in r-frames' frame event 7: about 3 KB, not UTF-8.
fn png() -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.extend((0..3000u32).map(|i| (i * 7 % 256) as u8));
    bytes
}

const PNG_BLOB: &str = "sha256:7777777777777777777777777777777777777777777777777777777777777777";

/// A JSON body of about 40 KB.
fn big_body() -> Value {
    json!({"rows": (0..800).map(|i| format!("row {i}: ünïcödé {}", "x".repeat(30))).collect::<Vec<_>>()})
}

/// About 30 KB of text, multibyte characters throughout.
fn big_text() -> String {
    (0..1000).map(|i| format!("línea {i} — €✓\n")).collect()
}

/// What the requests of run r-bodies sent, in order: an object, a list, a
/// number, text, bytes that are no text, and text of 3000 bytes.
fn bodies() -> Vec<Vec<u8>> {
    vec![
        br#"{"link": "http://shop/reset"}"#.to_vec(),
        b"[1, 2]".to_vec(),
        b"42".to_vec(),
        b"email=ada%40example.com".to_vec(),
        png(),
        "é".repeat(1500).into_bytes(),
    ]
}

#[async_trait]
impl Engine for Big {
    async fn http_send(&self, _: &Session, p: HttpSendParams) -> EngineResult<HttpSendResult> {
        let mut result = HttpSendResult {
            outcome: HttpOutcome::Answered,
            status: Some(200),
            headers: Some([("content-type".to_string(), "application/json".to_string())].into()),
            body: Some(big_body()),
            text: None,
            failure: None,
            seq: 3,
            bytes: 0,
            handles: vec![],
        };
        match p.path.as_str() {
            "/small" => result.body = Some(json!({"ok": true})),
            "/text" => {
                result.body = None;
                result.text = Some(big_text());
            }
            "/binary" => {
                result.body = None;
                result.handles = vec!["h:b.engine.1".into()];
            }
            "/headers" => {
                result.headers = Some([("x-big".to_string(), "y".repeat(5000))].into());
            }
            _ => {}
        }
        Ok(result)
    }

    async fn tree(&self, _: &Session) -> EngineResult<(u64, Node)> {
        Ok((self.version.load(Ordering::SeqCst), page()))
    }

    async fn act(&self, _: &Session, _: ActPerformParams) -> EngineResult<ActPerformResult> {
        let to = self.version.load(Ordering::SeqCst);
        if self.many_ops {
            return Ok(ActPerformResult {
                outcome: Outcome::Pass,
                received_by: "doc".into(),
                diff: TreeDiff {
                    from_version: to.saturating_sub(1),
                    to_version: to,
                    ops: (0..300)
                        .map(|i| TreeOp::Add {
                            parent: "doc".into(),
                            index: i,
                            node: node(
                                &format!("added/{i}"),
                                "row",
                                "Added",
                                vec![node(&format!("added/{i}/cell"), "cell", "x", vec![])],
                            ),
                        })
                        .collect(),
                },
                bytes: None,
                handles: None,
                downloads: None,
            });
        }
        let list = page().children.remove(0);
        Ok(ActPerformResult {
            outcome: Outcome::Pass,
            received_by: "doc".into(),
            diff: TreeDiff {
                from_version: to.saturating_sub(1),
                to_version: to,
                ops: vec![
                    TreeOp::Add {
                        parent: "doc".into(),
                        index: 0,
                        node: list,
                    },
                    TreeOp::Remove { id: "old".into() },
                ],
            },
            bytes: None,
            handles: None,
            downloads: None,
        })
    }

    async fn events(&self, q: &TimelineQueryParams) -> EngineResult<Vec<Event>> {
        if q.run == "r-frames" {
            let frame = Event {
                seq: 7,
                t: 7,
                stream: Stream::Frame,
                run: "r-frames".into(),
                cause: None,
                origin: None,
                body: json!({"blob": PNG_BLOB, "media_type": "image/png"}),
            };
            let from = q.from_seq.unwrap_or(0);
            let to = q.to_seq.unwrap_or(u64::MAX);
            let wanted = q
                .streams
                .as_ref()
                .map_or(true, |s| s.contains(&Stream::Frame));
            return Ok(((from..=to).contains(&7) && wanted)
                .then_some(frame)
                .into_iter()
                .collect());
        }
        if q.run != "r-big" {
            return Err(Error::new(ErrorKind::NotFound, "no such run"));
        }
        Ok((q.from_seq.unwrap_or(0)..=q.to_seq.unwrap_or(299).min(299))
            .map(event)
            .filter(|e| match &q.streams {
                Some(s) => s.contains(&e.stream),
                None => true,
            })
            .collect())
    }

    async fn build(&self, _: &str, _: BuildRunParams) -> EngineResult<Vec<RunItem>> {
        Ok(items("build"))
    }

    async fn test(&self, _: &str, _: TestRunParams) -> EngineResult<Vec<RunItem>> {
        Ok(items("test"))
    }

    async fn contract_check(&self, _: ContractCheckParams) -> EngineResult<ContractCheckResult> {
        Ok(ContractCheckResult {
            outcome: Outcome::Fail,
            run: "r-contract".into(),
            checked: 100,
            findings: (0..100)
                .map(|i| ContractFinding {
                    tape: "tapes/pricing.json".into(),
                    entry: i,
                    side: ExchangeSide::Response,
                    line: format!("$.total was a number, now a string ({i}) ......"),
                    recorded: None,
                    actual: None,
                })
                .collect(),
            bytes: 0,
            handles: None,
        })
    }

    async fn graph_gaps(
        &self,
        _: GraphGapsParams,
        _: &[Capability],
    ) -> EngineResult<GraphGapsResult> {
        let list = |name: &str| Some((0..40).map(|i| finding(name, i)).collect());
        Ok(GraphGapsResult {
            base: "a".repeat(40),
            run: list("run"),
            unexercised: list("unexercised"),
            unverified: list("unverified"),
            blocked: list("blocked"),
            bytes: 0,
            handles: vec![],
        })
    }

    async fn requests(&self, p: &RequestListParams) -> EngineResult<Vec<Sent>> {
        let sent = |seq: u64, body: Option<&[u8]>| Sent {
            seq,
            process: Some("service:shop".into()),
            method: "POST".into(),
            url: format!("https://mail.test/{seq}"),
            phase: NetworkPhase::Response,
            status: Some(200),
            answered_by: None,
            body: body.map(<[u8]>::to_vec),
            unread: false,
        };
        // Each a little under 2,000 bytes, and longer as a reply writes it.
        let longer = match p.run.as_str() {
            "r-escapes" => Some("\u{1}".repeat(1900)),
            "r-numbers" => Some(format!("[{}1e15]", "1e15,".repeat(380))),
            _ => None,
        };
        if let Some(body) = longer {
            return Ok(vec![sent(0, Some(body.as_bytes()))]);
        }
        if p.run == "r-bodies" {
            let all = bodies();
            let all = all.iter().enumerate();
            let mut all: Vec<Sent> = all.map(|(i, b)| sent(i as u64, Some(b))).collect();
            all.push(sent(all.len() as u64, None));
            let last = sent(all.len() as u64, None);
            all.push(Sent {
                unread: true,
                ..last
            });
            return Ok(all);
        }
        let text = |i: u64| format!("mail number {i} ..............................");
        Ok((0..200)
            .map(|i| sent(i, Some(text(i).as_bytes())))
            .collect())
    }

    async fn blob(&self, hash: &str) -> EngineResult<Vec<u8>> {
        if hash == PNG_BLOB {
            Ok(png())
        } else {
            Err(Error::new(ErrorKind::NotFound, "no such blob"))
        }
    }

    async fn diverge(&self, p: &DivergeParams) -> EngineResult<DivergeResult> {
        let filler = if self.oversized_diverge {
            "x".repeat(10_000)
        } else {
            String::new()
        };
        let frames = DivergenceFrames {
            after: self.framed.then(|| FrameRef {
                run: "r-frames".into(),
                seq: 7,
                blob: PNG_BLOB.into(),
                handle: None,
            }),
            ..DivergenceFrames::default()
        };
        let first = (self.many_causes || self.framed).then(|| Divergence {
            kind: DivergenceKind::Changed,
            now: None,
            was: None,
            line: "tree: the page says Declined where it said Paid".into(),
            // As the engine fits a reply: below 870 bytes, the event's
            // body is a blob reference.
            event: Some(if p.max_bytes.unwrap_or(u64::MAX) < 870 {
                Event {
                    body: json!({"blob": PNG_BLOB, "media_type": "application/json"}),
                    ..event(1)
                }
            } else {
                Event {
                    body: json!({"text": "a body of about 300 bytes ".repeat(12)}),
                    ..event(1)
                }
            }),
            counterpart: Some(event(1)),
            process: Some("browser".into()),
            causes: Some(
                (0..if self.many_causes { 300 } else { 0 })
                    .map(|i| Cause {
                        process: "service:cart".into(),
                        line: format!("network: cause {i} answered 500 where it answered 200"),
                        seq: Some(i),
                        baseline_seq: Some(i),
                    })
                    .collect(),
            ),
            frames,
        });
        let mut result = DivergeResult {
            run: format!("{}{filler}", p.run),
            baseline: "r-base".into(),
            outcome: if first.is_some() {
                DivergeOutcome::Diverged
            } else {
                DivergeOutcome::Same
            },
            aligned: 300,
            same_inputs: true,
            first,
            nondeterminism: None,
            bytes: 0,
            handles: None,
        };
        result.bytes = serde_json::to_string(&result).unwrap().len() as u64;
        Ok(result)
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

/// The reply is within budget, says exactly how long it is, matches its
/// schema, and every handle it lists is a valid handle.
#[track_caller]
fn bounded(def: &str, reply: &Value, budget: u64) {
    let len = reply.to_string().len() as u64;
    assert!(len <= budget, "{def} is {len} bytes, over {budget}");
    assert_eq!(reply["bytes"], len, "{def} reports its own size");
    schema_valid(def, reply);
    for h in reply["handles"].as_array().into_iter().flatten() {
        schema_valid("Handle", h);
    }
}

fn handles(reply: &Value) -> Vec<String> {
    reply["handles"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|h| h.as_str().unwrap().to_string())
        .collect()
}

/// Every item of a cut list: those in place, then those its handles read,
/// in order, with each `handle.read` reply bounded too.
async fn read_all(
    daemon: &Daemon,
    mut kept: Vec<Value>,
    first: Vec<String>,
    budget: u64,
) -> Vec<Value> {
    let mut pending = first;
    while let Some(handle) = pending.first().cloned() {
        pending.remove(0);
        let r = ok(rpc(
            daemon,
            "handle.read",
            json!({"handle": handle, "max_bytes": budget}),
        )
        .await);
        bounded("HandleReadResult", &r, budget);
        kept.extend(
            r["value"]
                .as_array()
                .expect("a cut list reads back as a list")
                .clone(),
        );
        let mut more = handles(&r);
        more.extend(pending);
        pending = more;
    }
    kept
}

fn daemon() -> (Arc<Big>, Daemon) {
    let engine = Arc::new(Big {
        version: AtomicU64::new(5),
        ..Big::default()
    });
    struct Shared(Arc<Big>);
    #[async_trait]
    impl Engine for Shared {
        async fn tree(&self, s: &Session) -> EngineResult<(u64, Node)> {
            self.0.tree(s).await
        }
        async fn act(&self, s: &Session, p: ActPerformParams) -> EngineResult<ActPerformResult> {
            self.0.act(s, p).await
        }
    }
    let shared = Shared(engine.clone());
    (engine, Daemon::new(shared))
}

async fn session(daemon: &Daemon) -> String {
    ok(rpc(daemon, "session.new", json!({})).await)["session"]
        .as_str()
        .unwrap()
        .to_string()
}

// ---------------------------------------------------------------- every method stays in budget

#[tokio::test]
async fn no_bounded_reply_exceeds_its_budget() {
    for budget in [700u64, 2_000, 9_000] {
        let daemon = Daemon::new(Big {
            version: AtomicU64::new(5),
            ..Big::default()
        });
        let s = session(&daemon).await;
        let b = json!(budget);
        let calls = [
            (
                "act.perform",
                json!({"session": s, "intent": "tap", "locator": {"role": "list"}, "max_bytes": b}),
                "ActPerformResult",
            ),
            (
                "tree.get",
                json!({"session": s, "max_bytes": b}),
                "TreeGetResult",
            ),
            (
                "timeline.query",
                json!({"run": "r-big", "max_bytes": b}),
                "TimelineQueryResult",
            ),
            (
                "timeline.diverge",
                json!({"run": "r-big", "max_bytes": b}),
                "DivergeResult",
            ),
            (
                "contract.check",
                json!({"service": "pricing", "direction": "receiver", "max_bytes": b}),
                "ContractCheckResult",
            ),
            ("build.run", json!({"max_bytes": b}), "RunResult"),
            (
                "test.run",
                json!({"selection": "all", "max_bytes": b}),
                "RunResult",
            ),
            ("graph.gaps", json!({"max_bytes": b}), "GraphGapsResult"),
            (
                "request.list",
                json!({"run": "r-big", "max_bytes": b}),
                "RequestListResult",
            ),
            (
                "http.send",
                json!({"session": s, "service": "cart", "method": "GET", "path": "/orders", "max_bytes": b}),
                "HttpSendResult",
            ),
        ];
        for (method, params, def) in calls {
            let r = ok(rpc(&daemon, method, params).await);
            bounded(def, &r, budget);
            if method != "timeline.diverge" {
                assert!(
                    !handles(&r).is_empty(),
                    "{method} at {budget} cut nothing: {r}"
                );
            }
            for h in handles(&r) {
                let read =
                    ok(rpc(&daemon, "handle.read", json!({"handle": h, "max_bytes": b})).await);
                bounded("HandleReadResult", &read, budget);
            }
        }
    }
}

#[tokio::test]
async fn without_max_bytes_replies_that_fit_the_default_are_whole() {
    let daemon = Daemon::new(Big::default());
    let r = ok(rpc(&daemon, "build.run", json!({})).await);
    bounded("RunResult", &r, spul_daemon::bound::DEFAULT_MAX_BYTES);
    assert_eq!(r["items"].as_array().unwrap().len(), 120);
    assert!(handles(&r).is_empty(), "{:?}", handles(&r));
}

#[tokio::test]
async fn a_divergence_s_causes_are_cut_to_fit_and_read_back_by_handle() {
    let daemon = Daemon::new(Big {
        many_causes: true,
        ..Big::default()
    });
    let budget = 3000;
    let r = ok(rpc(
        &daemon,
        "timeline.diverge",
        json!({"run": "r-1", "max_bytes": budget}),
    )
    .await);
    bounded("DivergeResult", &r, budget);
    let kept = r["first"]["causes"].as_array().unwrap().clone();
    assert!(!kept.is_empty() && kept.len() < 300, "{r}");
    let all = read_all(&daemon, kept, handles(&r), budget).await;
    let seqs: Vec<u64> = all.iter().map(|c| c["seq"].as_u64().unwrap()).collect();
    assert_eq!(seqs, (0..300).collect::<Vec<_>>());
}

#[tokio::test]
async fn a_budget_below_the_smallest_divergence_names_the_one_that_fits() {
    let daemon = Daemon::new(Big {
        oversized_diverge: true,
        ..Big::default()
    });
    let e = err(rpc(
        &daemon,
        "timeline.diverge",
        json!({"run": "r-big", "max_bytes": 2000}),
    )
    .await);
    // Never a tool error: the caller asked for less than any reply can be.
    assert_eq!(e.data.kind, ErrorKind::InvalidParams, "{e:?}");
    assert!(e.message.contains("2000"), "{}", e.message);
    let next = e.data.next[0].params.clone().unwrap();
    let fits = next["max_bytes"].as_u64().unwrap();
    assert!(fits > 2000, "{e:?}");
    let r = ok(rpc(&daemon, "timeline.diverge", next).await);
    bounded("DivergeResult", &r, fits);
}

// ---------------------------------------------------------------- handles reach everything

#[tokio::test]
async fn following_handles_reads_every_run_item_in_order() {
    let daemon = Daemon::new(Big::default());
    for (method, params, prefix) in [
        ("build.run", json!({"max_bytes": 1500}), "build"),
        (
            "test.run",
            json!({"selection": "all", "max_bytes": 1500}),
            "test",
        ),
    ] {
        let r = ok(rpc(&daemon, method, params).await);
        let kept = r["items"].as_array().unwrap().clone();
        assert!(kept.len() < 120);
        let all = read_all(&daemon, kept, handles(&r), 1500).await;
        let want: Vec<Value> = items(prefix)
            .iter()
            .map(|i| serde_json::to_value(i).unwrap())
            .collect();
        assert_eq!(all, want, "{method}");
    }
}

#[tokio::test]
async fn following_handles_reads_every_contract_finding_and_gap() {
    let daemon = Daemon::new(Big::default());
    let r = ok(rpc(
        &daemon,
        "contract.check",
        json!({"service": "pricing", "direction": "receiver", "max_bytes": 1500}),
    )
    .await);
    assert_eq!(
        r["checked"], 100,
        "fields that are not lists stay as they were"
    );
    let all = read_all(
        &daemon,
        r["findings"].as_array().unwrap().clone(),
        handles(&r),
        1500,
    )
    .await;
    let entries: Vec<u64> = all.iter().map(|f| f["entry"].as_u64().unwrap()).collect();
    assert_eq!(entries, (0..100).collect::<Vec<u64>>());

    let r = ok(rpc(&daemon, "graph.gaps", json!({"max_bytes": 3000})).await);
    assert!(!handles(&r).is_empty(), "the lists were cut");
    let mut ids = Vec::new();
    for list in ["run", "unexercised", "unverified", "blocked"] {
        for f in r[list].as_array().into_iter().flatten() {
            ids.push(f["id"].as_str().unwrap().to_string());
        }
    }
    for f in read_all(&daemon, vec![], handles(&r), 3000).await {
        ids.push(f["id"].as_str().unwrap().to_string());
    }
    let mut want = Vec::new();
    for list in ["run", "unexercised", "unverified", "blocked"] {
        for i in 0..40 {
            want.push(format!("g:{list}.{i}"));
        }
    }
    assert_eq!(ids, want);
}

#[tokio::test]
async fn timeline_query_lists_a_handle_that_reads_the_same_events_as_next_seq() {
    let daemon = Daemon::new(Big::default());
    let r = ok(rpc(
        &daemon,
        "timeline.query",
        json!({"run": "r-big", "streams": ["action"], "to_seq": 200, "max_bytes": 2000}),
    )
    .await);
    let next = r["next_seq"].as_u64().expect("the query was cut");
    let h = handles(&r);
    assert_eq!(h.len(), 1);
    let read = ok(rpc(
        &daemon,
        "handle.read",
        json!({"handle": h[0], "max_bytes": 2000}),
    )
    .await);
    assert_eq!(read["value"][0]["seq"], next);
    let all = read_all(&daemon, r["events"].as_array().unwrap().clone(), h, 2000).await;
    let seqs: Vec<u64> = all.iter().map(|e| e["seq"].as_u64().unwrap()).collect();
    let want: Vec<u64> = (0..=200).filter(|s| s % 2 == 1).collect();
    assert_eq!(seqs, want, "the handle keeps the query's streams and range");
}

#[tokio::test]
async fn tree_handles_read_their_subtree_with_no_session_given() {
    let (_, daemon) = daemon();
    let s = session(&daemon).await;
    let r = ok(rpc(&daemon, "tree.get", json!({"session": s, "depth": 1})).await);
    let h = handles(&r);
    assert_eq!(h.len(), 1);
    let read = ok(rpc(&daemon, "handle.read", json!({"handle": h[0]})).await);
    bounded(
        "HandleReadResult",
        &read,
        spul_daemon::bound::DEFAULT_MAX_BYTES,
    );
    assert_eq!(read["value"]["id"], "list");
    assert_eq!(read["value"]["children"].as_array().unwrap().len(), 60);
    // tree.get takes the same handle.
    let again = ok(rpc(&daemon, "tree.get", json!({"session": s, "handle": h[0]})).await);
    assert_eq!(again["root"], read["value"]);
}

#[tokio::test]
async fn every_row_is_reached_by_handle_read_alone() {
    let (_, daemon) = daemon();
    let s = session(&daemon).await;
    let budget = 1200;
    let r = ok(rpc(
        &daemon,
        "tree.get",
        json!({"session": s, "max_bytes": budget}),
    )
    .await);
    let mut rows = Vec::new();
    let mut pending = handles(&r);
    let mut seen = 0;
    while let Some(h) = pending.first().cloned() {
        pending.remove(0);
        seen += 1;
        assert!(seen < 300, "handles never ran out");
        let read = ok(rpc(
            &daemon,
            "handle.read",
            json!({"handle": h, "max_bytes": budget}),
        )
        .await);
        bounded("HandleReadResult", &read, budget);
        if read["value"]["id"] == "list" {
            for row in read["value"]["children"].as_array().unwrap() {
                rows.push(row["id"].as_str().unwrap().to_string());
            }
        }
        let mut more = handles(&read);
        more.extend(pending);
        pending = more;
    }
    let want: Vec<String> = (0..60).map(|i| format!("row/{i}")).collect();
    assert_eq!(rows, want);
}

#[tokio::test]
async fn act_perform_cuts_a_large_added_subtree_and_hands_back_its_handle() {
    let (_, daemon) = daemon();
    let s = session(&daemon).await;
    let r = ok(rpc(
        &daemon,
        "act.perform",
        json!({"session": s, "intent": "tap", "locator": {"role": "list"}, "max_bytes": 1500}),
    )
    .await);
    bounded("ActPerformResult", &r, 1500);
    let added = &r["diff"]["ops"][0];
    assert_eq!(added["op"], "add");
    assert_eq!(
        added["node"]["id"], "list",
        "the subtree keeps its smaller form"
    );
    let h = handles(&r);
    assert!(!h.is_empty());
    let read = ok(rpc(&daemon, "handle.read", json!({"handle": h[0]})).await);
    assert_eq!(read["value"]["id"], "list");
    assert_eq!(read["value"]["children"].as_array().unwrap().len(), 60);
}

// ---------------------------------------------------------------- handles that name nothing

#[tokio::test]
async fn a_tree_handle_expires_with_its_tree_version() {
    let (engine, daemon) = daemon();
    let s = session(&daemon).await;
    let r = ok(rpc(&daemon, "tree.get", json!({"session": s, "depth": 1})).await);
    let h = handles(&r).remove(0);
    engine.version.store(6, Ordering::SeqCst);
    let e = err(rpc(&daemon, "handle.read", json!({"handle": h})).await);
    assert_eq!(e.data.kind, ErrorKind::NotFound);
    assert!(e.data.next.is_empty(), "{:?}", e.data.next);
}

#[tokio::test]
async fn a_tree_handle_dies_with_its_session() {
    let (_, daemon) = daemon();
    let s = session(&daemon).await;
    let r = ok(rpc(&daemon, "tree.get", json!({"session": s, "depth": 1})).await);
    let h = handles(&r).remove(0);
    ok(rpc(&daemon, "session.end", json!({"session": s})).await);
    let e = err(rpc(&daemon, "handle.read", json!({"handle": h})).await);
    assert_eq!(e.data.kind, ErrorKind::NotFound);
    assert!(e.data.next.is_empty());
}

#[tokio::test]
async fn an_unknown_handle_is_not_found_with_no_next_call() {
    let daemon = Daemon::new(Big::default());
    for h in ["h:nope", "h:s.0.999999", "h:t.zz.1.0.n1", "h:e.zz"] {
        let e = err(rpc(&daemon, "handle.read", json!({"handle": h})).await);
        assert_eq!(e.data.kind, ErrorKind::NotFound, "{h}");
        assert!(e.data.next.is_empty(), "{h}: {:?}", e.data.next);
    }
}

#[tokio::test]
async fn a_tree_handle_from_one_session_names_nothing_in_another() {
    let (_, daemon) = daemon();
    let s1 = session(&daemon).await;
    let s2 = session(&daemon).await;
    let r = ok(rpc(&daemon, "tree.get", json!({"session": s1, "depth": 1})).await);
    let h = handles(&r).remove(0);
    let e = err(rpc(&daemon, "tree.get", json!({"session": s2, "handle": h})).await);
    assert_eq!(e.data.kind, ErrorKind::NotFound);
}

#[tokio::test]
async fn following_handles_reads_every_request() {
    let daemon = Daemon::new(Big::default());
    let params = json!({"run": "r-big", "max_bytes": 1500});
    let r = ok(rpc(&daemon, "request.list", params).await);
    let kept = r["requests"].as_array().unwrap().clone();
    assert!(!kept.is_empty() && kept.len() < 200);
    let all = read_all(&daemon, kept, handles(&r), 1500).await;
    let seqs: Vec<u64> = all.iter().map(|r| r["seq"].as_u64().unwrap()).collect();
    assert_eq!(seqs, (0..200).collect::<Vec<_>>());
}

#[tokio::test]
async fn a_body_is_given_as_json_or_text_or_behind_a_handle() {
    use base64::Engine as _;
    let daemon = Daemon::new(Big::default());
    let list = |budget: u64| json!({"run": "r-bodies", "max_bytes": budget});
    let r = ok(rpc(&daemon, "request.list", list(4000)).await);
    bounded("RequestListResult", &r, 4000);
    assert!(handles(&r).is_empty(), "{r}");
    let all = r["requests"].as_array().unwrap();
    let said = |i: usize, field: &str| all[i].get(field).cloned();
    assert_eq!(said(0, "json"), Some(json!({"link": "http://shop/reset"})));
    assert_eq!(said(1, "json"), Some(json!([1, 2])));
    assert_eq!(said(2, "text"), Some(json!("42")));
    assert_eq!(said(3, "text"), Some(json!("email=ada%40example.com")));
    // Bytes that are no text, and text longer than half of max_bytes.
    for i in [4, 5] {
        let handle = said(i, "handle").unwrap();
        let read = ok(rpc(&daemon, "handle.read", json!({"handle": handle})).await);
        bounded("HandleReadResult", &read, 1 << 20);
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(read["value"].as_str().unwrap())
            .unwrap();
        assert_eq!(bytes, bodies()[i]);
        let kinds = ["application/octet-stream", "text/plain;charset=utf-8"];
        assert_eq!(read["media_type"], kinds[i - 4]);
    }
    for field in ["json", "text", "handle", "unread"] {
        assert_eq!(said(6, field), None);
    }
    assert_eq!(said(7, "unread"), Some(json!(true)));
    assert_eq!(said(7, "text"), None);
    let r = ok(rpc(&daemon, "request.list", list(20_000)).await);
    assert_eq!(r["requests"][5]["text"], json!("é".repeat(1500)));
}

#[tokio::test]
async fn a_body_that_a_reply_writes_longer_than_it_was_stays_in_budget() {
    let daemon = Daemon::new(Big::default());
    for run in ["r-escapes", "r-numbers"] {
        let params = json!({"run": run, "max_bytes": 4000});
        let r = ok(rpc(&daemon, "request.list", params).await);
        bounded("RequestListResult", &r, 4000);
        assert!(r["requests"][0]["handle"].is_string(), "{r}");
    }
}

#[test]
fn methods_listed_as_bounded_are_the_ones_tested_here() {
    let mut bounded: Vec<&str> = Method::ALL
        .iter()
        .filter(|m| m.is_bounded())
        .map(|m| m.as_str())
        .collect();
    bounded.sort();
    assert_eq!(
        bounded,
        [
            "act.perform",
            "build.run",
            "contract.check",
            "graph.gaps",
            "handle.read",
            "http.send",
            "request.list",
            "test.run",
            "timeline.diverge",
            "timeline.query",
            "tree.get",
        ]
    );
}

#[tokio::test]
async fn an_action_that_added_many_subtrees_stays_in_budget() {
    let daemon = Daemon::new(Big {
        version: AtomicU64::new(5),
        many_ops: true,
        ..Big::default()
    });
    let s = session(&daemon).await;
    let r = ok(rpc(
        &daemon,
        "act.perform",
        json!({"session": s, "intent": "tap", "locator": {"role": "list"}, "max_bytes": 3000}),
    )
    .await);
    bounded("ActPerformResult", &r, 3000);
    let kept = r["diff"]["ops"].as_array().unwrap().clone();
    assert!(!kept.is_empty() && kept.len() < 300);
    // Every op is reached once: those kept, then those the last handle
    // reads, in order.
    let ops_handle = handles(&r).pop().unwrap();
    let all = read_all(&daemon, kept, vec![ops_handle], 3000).await;
    let ids: Vec<String> = all
        .iter()
        .map(|op| op["node"]["id"].as_str().unwrap().to_string())
        .collect();
    let want: Vec<String> = (0..300).map(|i| format!("added/{i}")).collect();
    assert_eq!(ids, want);
}

#[tokio::test]
async fn a_reply_that_fits_exactly_is_not_cut() {
    let daemon = Daemon::new(Big::default());
    let whole = ok(rpc(&daemon, "build.run", json!({})).await);
    let size = whole["bytes"].as_u64().unwrap();
    let r = ok(rpc(&daemon, "build.run", json!({"max_bytes": size})).await);
    assert_eq!(r["items"].as_array().unwrap().len(), 120);
    assert!(handles(&r).is_empty(), "{:?}", handles(&r));
    let r = ok(rpc(&daemon, "timeline.query", json!({"run": "r-big"})).await);
    let size = r["bytes"].as_u64().unwrap();
    let again = ok(rpc(
        &daemon,
        "timeline.query",
        json!({"run": "r-big", "max_bytes": size}),
    )
    .await);
    assert_eq!(again["events"].as_array().unwrap().len(), 300);
}

#[tokio::test]
async fn a_list_handle_reads_the_same_part_every_time() {
    let daemon = Daemon::new(Big::default());
    let r = ok(rpc(&daemon, "build.run", json!({"max_bytes": 1500})).await);
    let h = handles(&r).remove(0);
    let first = ok(rpc(
        &daemon,
        "handle.read",
        json!({"handle": h, "max_bytes": 1500}),
    )
    .await);
    let second = ok(rpc(
        &daemon,
        "handle.read",
        json!({"handle": h, "max_bytes": 1500}),
    )
    .await);
    assert_eq!(first, second);
}

#[tokio::test]
async fn an_events_handle_of_a_run_that_is_gone_is_not_found_with_no_next_call() {
    let daemon = Daemon::new(Big::default());
    let r = ok(rpc(
        &daemon,
        "timeline.query",
        json!({"run": "r-big", "max_bytes": 1500}),
    )
    .await);
    let h = handles(&r).remove(0).replace(&hex("r-big"), &hex("r-gone"));
    let e = err(rpc(&daemon, "handle.read", json!({"handle": h})).await);
    assert_eq!(e.data.kind, ErrorKind::NotFound);
    assert!(e.data.next.is_empty());
}

fn hex(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02x}")).collect()
}

#[tokio::test]
async fn tree_get_takes_only_handles_that_name_their_session_and_version() {
    let (_, daemon) = daemon();
    let s = session(&daemon).await;
    let e = err(rpc(
        &daemon,
        "tree.get",
        json!({"session": s, "handle": "h:list"}),
    )
    .await);
    assert_eq!(e.data.kind, ErrorKind::NotFound);
    assert_eq!(e.data.next[0].method, Method::TreeGet);
}

// ---------------------------------------------------------------- http.send

#[tokio::test]
async fn a_response_body_that_fits_stays_whole_as_json() {
    let daemon = Daemon::new(Big::default());
    let s = session(&daemon).await;
    let r = ok(rpc(
        &daemon,
        "http.send",
        json!({"session": s, "service": "cart", "method": "GET", "path": "/small"}),
    )
    .await);
    bounded("HttpSendResult", &r, spul_daemon::bound::DEFAULT_MAX_BYTES);
    assert_eq!(r["body"], json!({"ok": true}));
    assert!(handles(&r).is_empty());
}

#[tokio::test]
async fn a_cut_response_body_keeps_its_first_part_as_text_and_its_handles_read_the_rest() {
    let daemon = Daemon::new(Big::default());
    let s = session(&daemon).await;
    let budget = 4096;
    let r = ok(rpc(
        &daemon,
        "http.send",
        json!({"session": s, "service": "cart", "method": "GET", "path": "/orders", "max_bytes": budget}),
    )
    .await);
    bounded("HttpSendResult", &r, budget);
    assert!(
        r.get("body").is_none(),
        "a cut JSON body is given as text: {r}"
    );
    assert_eq!(r["status"], 200);
    let mut text = r["text"]
        .as_str()
        .expect("the first part, as text")
        .to_string();
    assert!(!text.is_empty());
    let mut pending = handles(&r);
    assert_eq!(pending.len(), 1, "{r}");
    while let Some(h) = pending.pop() {
        let read = ok(rpc(
            &daemon,
            "handle.read",
            json!({"handle": h, "max_bytes": budget}),
        )
        .await);
        bounded("HandleReadResult", &read, budget);
        text.push_str(
            read["value"]
                .as_str()
                .expect("the rest of a body reads back as text"),
        );
        pending = handles(&read);
    }
    assert_eq!(text, serde_json::to_string(&big_body()).unwrap());
}

async fn send(daemon: &Daemon, s: &str, path: &str, budget: u64) -> Response {
    rpc(
        daemon,
        "http.send",
        json!({"session": s, "service": "cart", "method": "GET", "path": path, "max_bytes": budget}),
    )
    .await
}

/// The text a cut reply keeps, then what its handles read, in order.
async fn whole_text(daemon: &Daemon, r: &Value, budget: u64) -> String {
    let mut text = r["text"].as_str().unwrap().to_string();
    let mut pending: Vec<String> = handles(r)
        .into_iter()
        .filter(|h| h.starts_with("h:s."))
        .collect();
    while let Some(h) = pending.pop() {
        let read = ok(rpc(
            daemon,
            "handle.read",
            json!({"handle": h, "max_bytes": budget}),
        )
        .await);
        bounded("HandleReadResult", &read, budget);
        text.push_str(read["value"].as_str().unwrap());
        pending = handles(&read);
    }
    text
}

#[tokio::test]
async fn a_cut_text_body_reads_back_whole_however_small_the_budget() {
    let daemon = Daemon::new(Big::default());
    let s = session(&daemon).await;
    for budget in [700u64, 1_001, 4_096, 20_000] {
        let r = ok(send(&daemon, &s, "/text", budget).await);
        bounded("HttpSendResult", &r, budget);
        assert_eq!(
            whole_text(&daemon, &r, budget).await,
            big_text(),
            "{budget}"
        );
    }
}

#[tokio::test]
async fn handles_the_engine_gave_are_kept_beside_the_daemon_s() {
    let daemon = Daemon::new(Big::default());
    let s = session(&daemon).await;
    let r = ok(send(&daemon, &s, "/binary", 4_096).await);
    assert_eq!(handles(&r), ["h:b.engine.1"], "{r}");
}

#[tokio::test]
async fn a_reply_whose_headers_alone_do_not_fit_is_a_tool_error() {
    let daemon = Daemon::new(Big::default());
    let s = session(&daemon).await;
    let e = err(send(&daemon, &s, "/headers", 2_000).await);
    assert_eq!(e.data.kind, ErrorKind::ToolError, "{e:?}");
    assert!(e.message.contains("2000"), "{}", e.message);
}

#[tokio::test]
async fn a_text_handle_at_no_character_boundary_or_past_the_end_is_not_found() {
    let daemon = Daemon::new(Big::default());
    let s = session(&daemon).await;
    let r = ok(send(&daemon, &s, "/text", 4_096).await);
    let h = handles(&r).pop().unwrap();
    let (stem, _) = h.rsplit_once('.').unwrap();
    // "línea": byte 2 is inside "í".
    for offset in ["2", "99999999"] {
        let e = err(rpc(
            &daemon,
            "handle.read",
            json!({"handle": format!("{stem}.{offset}")}),
        )
        .await);
        assert_eq!(e.data.kind, ErrorKind::NotFound, "{offset}: {e:?}");
        assert!(e.data.next.is_empty());
    }
}

// ---------------------------------------------------------------- stored bytes

#[tokio::test]
async fn a_divergence_s_frames_are_read_by_handle_as_images() {
    use base64::Engine as _;
    let daemon = Daemon::new(Big {
        framed: true,
        ..Big::default()
    });
    let r = ok(rpc(&daemon, "timeline.diverge", json!({"run": "r-1"})).await);
    let handle = r["first"]["frames"]["after"]["handle"]
        .as_str()
        .unwrap_or_else(|| panic!("no handle on the frame: {r}"))
        .to_string();
    let read = ok(rpc(&daemon, "handle.read", json!({"handle": handle})).await);
    bounded("HandleReadResult", &read, 262_144);
    assert_eq!(read["media_type"], "image/png", "{read}");
    assert_eq!(read["handles"], json!([]), "{read}");
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(read["value"].as_str().unwrap())
        .unwrap();
    assert_eq!(bytes, png());

    // An image is never cut: a budget it does not fit names one it does.
    let e = err(rpc(
        &daemon,
        "handle.read",
        json!({"handle": handle, "max_bytes": 1000}),
    )
    .await);
    assert_eq!(e.data.kind, ErrorKind::InvalidParams, "{e:?}");
    let next = e.data.next[0].params.clone().unwrap();
    let fits = next["max_bytes"].as_u64().unwrap();
    let read = ok(rpc(&daemon, "handle.read", next).await);
    bounded("HandleReadResult", &read, fits);
}

#[tokio::test]
async fn frame_handles_the_engine_did_not_count_still_fit_the_budget() {
    let daemon = Daemon::new(Big {
        framed: true,
        ..Big::default()
    });
    let whole = ok(rpc(&daemon, "timeline.diverge", json!({"run": "r-1"})).await);
    assert!(
        whole["first"]["event"]["body"]["text"].is_string(),
        "{whole}"
    );
    // The engine, asked for 880, would keep the body and miss by the
    // frame's handle: the daemon asks it for less, and the body goes.
    let r = ok(rpc(
        &daemon,
        "timeline.diverge",
        json!({"run": "r-1", "max_bytes": 880}),
    )
    .await);
    bounded("DivergeResult", &r, 880);
    assert!(r["first"]["event"]["body"]["blob"].is_string(), "{r}");
    assert!(r["first"]["frames"]["after"]["handle"].is_string(), "{r}");
}
