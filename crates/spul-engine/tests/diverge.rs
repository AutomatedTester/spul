//! `timeline.diverge` through the wired engine: runs from the timeline
//! store, the accepted baseline from git history, and replies cut to fit.

use std::{path::Path, process::Command};

use serde_json::json;
use spul_daemon::engine::Engine;
use spul_engine::Wired;
use spul_protocol::{
    protocol::{DivergeOutcome, DivergeParams, DivergenceKind, ErrorKind},
    timeline::{Origin, RunOutcome, Stream},
};
use spul_timeline::{Hash, RunOptions, Store, TimelineWriter};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// A repository with two commits, and the engine for it.
struct Repo {
    dir: tempfile::TempDir,
    commits: Vec<String>,
    engine: Wired,
    store: Store,
}

fn repo() -> Repo {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    git(d, &["init", "-q"]);
    std::fs::write(d.join("a.txt"), "a").unwrap();
    git(d, &["add", "a.txt"]);
    let mut commits = vec![];
    for i in 0..2 {
        git(
            d,
            &["commit", "-q", "--allow-empty", "-m", &format!("c{i}")],
        );
        commits.push(git(d, &["rev-parse", "HEAD"]));
    }
    let timelines = d.join("timelines");
    let engine = Wired::new(spul_build::driver::Driver::new(d), &timelines).unwrap();
    let store = Store::open(&timelines).unwrap();
    Repo {
        dir,
        commits,
        engine,
        store,
    }
}

/// Records a run of `test` at `commit` whose tree ends with `status`.
fn record(
    store: &Store,
    id: &str,
    test: Option<&str>,
    commit: Option<&str>,
    status: &str,
    outcome: RunOutcome,
) {
    record_on('d', store, id, test, commit, status, outcome)
}

/// [`record`], on the inputs whose hash is `inputs` repeated.
fn record_on(
    inputs: char,
    store: &Store,
    id: &str,
    test: Option<&str>,
    commit: Option<&str>,
    status: &str,
    outcome: RunOutcome,
) {
    let w = store
        .create_run(
            id,
            RunOptions {
                started_at: "2026-12-20T10:00:00Z".into(),
                dep_hash: Some(Hash(format!("sha256:{}", inputs.to_string().repeat(64)))),
                test: test.map(str::to_string),
                commit: commit.map(str::to_string),
                ..RunOptions::default()
            },
        )
        .unwrap();
    w.append(
        Stream::Action,
        Some("a1"),
        json!({"intent": "tap", "role": "button", "name": "Run"}),
    )
    .unwrap();
    let png = w.put_blob(format!("frame of {id}").as_bytes()).unwrap();
    w.append(
        Stream::Frame,
        Some("a1"),
        json!({"blob": png.0, "media_type": "image/png"}),
    )
    .unwrap();
    w.append(
        Stream::Tree,
        Some("a1"),
        json!({"diff": {"from_version": 1, "to_version": 2,
            "ops": [{"op": "change", "id": "n12", "fields": {"name": status}}]}}),
    )
    .unwrap();
    w.finish(outcome).unwrap();
}

fn params(run: &str, baseline: Option<&str>) -> DivergeParams {
    DivergeParams {
        run: run.into(),
        baseline: baseline.map(str::to_string),
        max_bytes: None,
    }
}

#[tokio::test]
async fn a_run_is_compared_with_the_baseline_it_names() {
    let r = repo();
    record(&r.store, "r7", None, None, "failed", RunOutcome::Pass);
    record(&r.store, "r9", None, None, "passed", RunOutcome::Fail);
    let result = r.engine.diverge(&params("r9", Some("r7"))).await.unwrap();
    assert_eq!(result.baseline, "r7");
    assert_eq!(result.outcome, DivergeOutcome::Diverged);
    assert_eq!(result.aligned, 1);
    assert!(result.same_inputs);
    assert!(result.bytes > 0);
    let first = result.first.unwrap();
    assert_eq!(first.kind, DivergenceKind::Changed);
    assert_eq!(
        first.line,
        "event 2 (tree): diff.ops[0].fields.name is \"passed\"; \
         the baseline r7 had \"failed\" at event 2"
    );
    assert_eq!(first.frames.before.map(|f| f.seq), Some(1));
    // Same inputs, another outcome, and nothing Spul can point at.
    assert_eq!(result.nondeterminism.map(|n| n.escaped), Some(None));
}

#[tokio::test]
async fn without_a_baseline_it_is_the_last_passing_run_at_the_nearest_ancestor() {
    let r = repo();
    let (c0, c1) = (r.commits[0].as_str(), r.commits[1].as_str());
    record(&r.store, "r1", Some("t"), Some(c0), "x", RunOutcome::Pass);
    record(&r.store, "r2", Some("t"), Some(c1), "x", RunOutcome::Fail);
    record(&r.store, "r3", Some("u"), Some(c1), "x", RunOutcome::Pass);
    record(&r.store, "r4", Some("t"), Some(c1), "y", RunOutcome::Fail);
    let result = r.engine.diverge(&params("r4", None)).await.unwrap();
    assert_eq!(result.baseline, "r1");
    assert_eq!(result.outcome, DivergeOutcome::Diverged);
}

#[tokio::test]
async fn no_accepted_baseline_is_not_found() {
    let r = repo();
    let c1 = r.commits[1].as_str();
    record(&r.store, "r4", Some("t"), Some(c1), "y", RunOutcome::Fail);
    record(&r.store, "r5", None, None, "y", RunOutcome::Fail);
    for run in ["r4", "r5"] {
        let e = r.engine.diverge(&params(run, None)).await.unwrap_err();
        assert_eq!(e.data.kind, ErrorKind::NotFound, "{run}: {e:?}");
    }
}

/// Before a first commit, or while a new test is not in one yet.
#[tokio::test]
async fn a_failure_on_changed_files_is_compared_with_the_last_pass_on_them() {
    let r = repo();
    let c1 = r.commits[1].as_str();
    let changed = |id: &str, second: u8, status: &str, outcome| {
        let options = RunOptions {
            started_at: format!("2026-12-20T10:00:0{second}Z"),
            test: Some("t".into()),
            changed_from: Some(c1.into()),
            ..RunOptions::default()
        };
        let w = r.store.create_run(id, options).unwrap();
        let said = json!({"level": "info", "text": status});
        w.append(Stream::Log, None, said).unwrap();
        w.finish(outcome).unwrap();
    };
    changed("r1", 1, "Count is 1", RunOutcome::Pass);
    // Another session of the failing test is no baseline for it.
    changed("r2", 2, "Count is 1", RunOutcome::Pass);
    changed("r3", 3, "Count is 2", RunOutcome::Fail);
    let result = r.engine.diverge(&params("r3", None)).await.unwrap();
    assert_eq!(result.baseline, "r2");
    let failed = spul_protocol::protocol::RunItem {
        error_code: None,
        name: "t".into(),
        outcome: spul_protocol::protocol::ItemOutcome::Fail,
        reason: Some("no such text".into()),
    };
    let runs = ["r2", "r3"].map(String::from);
    let items = r.engine.first_divergences(vec![failed], &runs).await;
    let reason = items[0].reason.as_deref().unwrap();
    assert!(
        reason.contains("first divergence from r1 in run r3"),
        "{reason}"
    );
    assert!(reason.contains("Count is 2"), "{reason}");
}

#[tokio::test]
async fn an_unknown_run_or_baseline_is_not_found() {
    let r = repo();
    record(&r.store, "r7", None, None, "x", RunOutcome::Pass);
    let e = r
        .engine
        .diverge(&params("nope", Some("r7")))
        .await
        .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::NotFound);
    assert!(e.message.contains("nope"), "{}", e.message);
    let e = r
        .engine
        .diverge(&params("r7", Some("nope")))
        .await
        .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::NotFound);
}

#[tokio::test]
async fn bodies_over_the_budget_are_stored_as_blobs() {
    let r = repo();
    for (id, text) in [("r7", "a"), ("r9", "b")] {
        let w = r
            .store
            .create_run(
                id,
                RunOptions {
                    started_at: "2026-12-20T10:00:00Z".into(),
                    ..RunOptions::default()
                },
            )
            .unwrap();
        w.append(Stream::Log, None, json!({"text": text.repeat(20_000)}))
            .unwrap();
        w.finish(RunOutcome::Pass).unwrap();
    }
    let result = r
        .engine
        .diverge(&DivergeParams {
            max_bytes: Some(4096),
            ..params("r9", Some("r7"))
        })
        .await
        .unwrap();
    assert!(result.bytes <= 4096, "{}", result.bytes);
    let body = result.first.unwrap().event.unwrap().body;
    let hash = body["blob"].as_str().expect("a blob ref");
    let stored = r.store.blobs().get(&Hash(hash.into())).unwrap();
    let stored: serde_json::Value = serde_json::from_slice(&stored).unwrap();
    assert_eq!(stored["text"].as_str().map(str::len), Some(20_000));
}

/// Builds under `run`. The repository has nothing to build, so the run
/// checks nothing and closes as a tool error, but it is recorded.
async fn build(engine: &Wired, run: &str) {
    let items = engine
        .build(
            run,
            spul_protocol::protocol::BuildRunParams {
                targets: None,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(items.is_empty(), "{items:?}");
    assert_eq!(engine.run_info(run).unwrap().outcome, RunOutcome::ToolError);
}

#[tokio::test]
async fn a_recorded_run_keeps_the_commit_it_ran_at() {
    let r = repo();
    build(&r.engine, "b1").await;
    let run = r.engine.run_info("b1").unwrap();
    assert_eq!(run.commit.as_deref(), Some(r.commits[1].as_str()));
}

#[tokio::test]
async fn a_run_on_changed_files_records_no_commit() {
    let r = repo();
    std::fs::write(r.dir.path().join("a.txt"), "changed").unwrap();
    build(&r.engine, "b1").await;
    let run = r.engine.run_info("b1").unwrap();
    assert_eq!(run.commit, None);
    assert_eq!(run.changed_from.as_deref(), Some(r.commits[1].as_str()));
}

#[tokio::test]
async fn a_run_outside_git_records_no_commit() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Wired::new(
        spul_build::driver::Driver::new(dir.path()),
        dir.path().join("timelines"),
    )
    .unwrap();
    build(&engine, "b1").await;
    assert_eq!(engine.run_info("b1").unwrap().commit, None);
}

#[tokio::test]
async fn an_unreadable_run_record_is_the_tools_fault_not_the_callers() {
    let r = repo();
    record(&r.store, "r7", None, None, "x", RunOutcome::Pass);
    record(&r.store, "r9", None, None, "x", RunOutcome::Pass);
    let path = r.store.root().join("runs").join("r9").join("run.json");
    std::fs::write(path, "not json").unwrap();
    let e = r
        .engine
        .diverge(&params("r9", Some("r7")))
        .await
        .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::ToolError, "{e:?}");
}

/// Makes every file under `dir` look `age` old.
fn backdate(dir: &Path, age: std::time::Duration) {
    let then = std::time::SystemTime::now() - age;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            backdate(&path, age);
        } else {
            std::fs::File::options()
                .append(true)
                .open(&path)
                .unwrap()
                .set_modified(then)
                .unwrap();
        }
    }
}

#[tokio::test]
async fn opening_a_repo_prunes_passes_that_can_never_be_a_baseline_again() {
    let r = repo();
    let c1 = r.commits[1].as_str();
    let timelines = r.dir.path().join("target/spul/timelines");
    let store = Store::open(&timelines).unwrap();
    for id in ["r1", "r2", "r3"] {
        record(&store, id, Some("t"), Some(c1), id, RunOutcome::Pass);
    }
    backdate(&timelines, std::time::Duration::from_secs(2 * 24 * 3600));
    let engine = Wired::for_repo(r.dir.path()).unwrap();
    // r2 and r3 started in the same second; the later in the store counts
    // as later, as the baseline does. The last two passes stay.
    assert!(engine.run_info("r1").is_err());
    assert!(engine.run_info("r2").is_ok());
    assert!(engine.run_info("r3").is_ok());
    // r1's frame was its alone.
    let frame = spul_timeline::Hash::of(b"frame of r1");
    assert!(!store.blobs().contains(&frame).unwrap());
}

fn item(
    name: &str,
    outcome: spul_protocol::protocol::ItemOutcome,
) -> spul_protocol::protocol::RunItem {
    spul_protocol::protocol::RunItem {
        name: name.into(),
        outcome,
        reason: Some("it broke".into()),
        error_code: None,
    }
}

#[tokio::test]
async fn a_failing_test_names_its_first_divergence_from_its_baseline() {
    use spul_protocol::protocol::ItemOutcome;
    let r = repo();
    let (c0, c1) = (r.commits[0].as_str(), r.commits[1].as_str());
    record(
        &r.store,
        "r1",
        Some("t"),
        Some(c0),
        "passed",
        RunOutcome::Pass,
    );
    record(
        &r.store,
        "r2",
        Some("t"),
        Some(c1),
        "failed",
        RunOutcome::Fail,
    );
    record(
        &r.store,
        "r3",
        Some("u"),
        Some(c1),
        "failed",
        RunOutcome::Fail,
    );
    record(
        &r.store,
        "r4",
        Some("v"),
        Some(c1),
        "passed",
        RunOutcome::Fail,
    );
    let items = vec![
        item("t", ItemOutcome::Fail),
        item("u", ItemOutcome::Fail),
        item("v", ItemOutcome::Pass),
    ];
    // Only the runs this test run made count: r1 is an earlier run's.
    let runs = ["r2", "r3", "r4"].map(String::from);
    let items = r.engine.first_divergences(items, &runs).await;
    assert_eq!(
        items[0].reason.as_deref(),
        Some(
            "it broke; first divergence from r1 in run r2: event 2 (tree): \
             diff.ops[0].fields.name is \"failed\"; the baseline r1 had \"passed\" at event 2; \
             undeclared nondeterminism: same inputs, another outcome"
        )
    );
    // No passing run of u to compare with: it says why.
    assert_eq!(
        items[1].reason.as_deref(),
        Some("it broke; run r3 has no accepted baseline: no passing run of \"u\" at its commit or an ancestor, nor on files changed from one")
    );
    // A passing item is left as it was.
    assert_eq!(items[2].reason.as_deref(), Some("it broke"));
}

#[tokio::test]
async fn a_passing_test_whose_timeline_changed_on_the_same_inputs_says_so() {
    use spul_protocol::protocol::ItemOutcome;
    let r = repo();
    let (c0, c1) = (r.commits[0].as_str(), r.commits[1].as_str());
    let pass = RunOutcome::Pass;
    for t in ["t", "u", "v"] {
        record(&r.store, &format!("{t}0"), Some(t), Some(c0), "shown", pass);
    }
    // t ends elsewhere on the same inputs; u on other inputs; v as before.
    record(&r.store, "t1", Some("t"), Some(c1), "hidden", pass);
    record_on('e', &r.store, "u1", Some("u"), Some(c1), "hidden", pass);
    record(&r.store, "v1", Some("v"), Some(c1), "shown", pass);
    // w has no baseline: nothing to say.
    record(&r.store, "w1", Some("w"), Some(c1), "shown", pass);
    let passed = |name: &str| spul_protocol::protocol::RunItem {
        name: name.into(),
        outcome: ItemOutcome::Pass,
        reason: None,
        error_code: None,
    };
    let items = ["t", "u", "v", "w"].map(passed).to_vec();
    let runs = ["t1", "u1", "v1", "w1"].map(String::from);
    let items = r.engine.first_divergences(items, &runs).await;
    assert!(items.iter().all(|i| i.outcome == ItemOutcome::Pass));
    assert_eq!(
        items[0].reason.as_deref(),
        Some(
            "undeclared nondeterminism: same inputs, another timeline; \
             first divergence from t0 in run t1: event 2 (tree): \
             diff.ops[0].fields.name is \"hidden\"; the baseline t0 had \"shown\" at event 2"
        )
    );
    assert_eq!(
        items[1].reason, None,
        "other inputs may change the timeline"
    );
    assert_eq!(items[2].reason, None, "the same timeline");
    assert_eq!(items[3].reason, None, "no baseline");

    // A suite that runs its tests in several stages reports each name
    // once per stage: only the first says so.
    let items = ["t", "t"].map(passed).to_vec();
    let items = r.engine.first_divergences(items, &runs).await;
    assert!(items[0].reason.is_some());
    assert_eq!(items[1].reason, None, "said once");

    // A test that opens two sessions makes two runs that differ: neither
    // is the other's baseline, and both match the earlier one in turn.
    record(&r.store, "x0", Some("x"), Some(c0), "shown", pass);
    record(&r.store, "x1", Some("x"), Some(c1), "hidden", pass);
    record(&r.store, "x2", Some("x"), Some(c1), "shown", pass);
    let runs = ["x1", "x2"].map(String::from);
    let items = r.engine.first_divergences(vec![passed("x")], &runs).await;
    assert_eq!(items[0].reason, None, "compared with x0, not with x1");
}

/// Records a checkout applying a discount code on a virtual clock: the
/// pricing service's query, its answer to the cart, and the total shown.
fn record_checkout(store: &Store, id: &str, rows: u64, total: u64, outcome: RunOutcome) {
    struct Still;
    impl spul_timeline::Clock for Still {
        fn now(&self) -> u64 {
            0
        }
    }
    let w = store
        .create_run(
            id,
            RunOptions {
                started_at: "2026-12-21T10:00:00Z".into(),
                clock: Some(Box::new(Still)),
                ..RunOptions::default()
            },
        )
        .unwrap();
    let from = |process: &str| Origin {
        // Trace ids differ between runs whose causes do.
        trace_id: Some(spul_protocol::timeline::trace_context(0, id).trace_id),
        ..Origin::process(process)
    };
    let add = |process: &str, stream, body| {
        w.append_from(stream, Some("1"), Some(&from(process)), body)
            .unwrap();
    };
    w.append(
        Stream::Clock,
        None,
        json!({"kind": "start", "mode": "virtual", "wall": "2026-12-21T09:00:00Z", "seed": 0}),
    )
    .unwrap();
    add(
        "browser",
        Stream::Action,
        json!({"intent": "tap", "role": "button", "name": "Apply"}),
    );
    add(
        "service:pricing",
        Stream::Service,
        json!({"kind": "query", "database": "pricing", "statement": "SELECT percent FROM tiers", "rows": rows}),
    );
    let body = w
        .put_blob(json!({"total_cents": total}).to_string().as_bytes())
        .unwrap();
    add(
        "service:cart",
        Stream::Network,
        json!({"phase": "response", "request": id, "method": "POST",
            "url": "http://127.0.0.1:4002/quote", "status": 200, "response_body": body.0}),
    );
    if outcome == RunOutcome::Fail {
        // The queue's retry happened to run: it is declared periodic.
        add(
            "service:cart",
            Stream::Service,
            json!({"kind": "job", "phase": "started", "queue": "jobs", "job": "order-email-retry", "id": "3"}),
        );
    }
    add(
        "browser",
        Stream::Tree,
        json!({"diff": {"from_version": 1, "to_version": 2,
            "ops": [{"op": "change", "id": "n12", "fields": {"name": format!("Total {total}")}}]}}),
    );
    w.finish(outcome).unwrap();
}

#[tokio::test]
async fn a_changed_total_is_followed_to_the_query_behind_it() {
    let r = repo();
    std::fs::write(
        r.dir.path().join("spul.toml"),
        r#"
[services.cart]
start = ["node", "server.js"]
runtime = "node"
port = 4001
periodic = [{ name = "order-email-retry", every_ms = 600000 }]
"#,
    )
    .unwrap();
    record_checkout(&r.store, "r7", 1, 4000, RunOutcome::Pass);
    record_checkout(&r.store, "r9", 2, 4200, RunOutcome::Fail);
    let result = r.engine.diverge(&params("r9", Some("r7"))).await.unwrap();
    let first = result.first.unwrap();
    assert_eq!(first.process.as_deref(), Some("browser"));
    assert_eq!(
        first.line,
        "event 5 (tree): diff.ops[0].fields.name is \"Total 4200\"; \
         the baseline r7 had \"Total 4000\" at event 4, \
         because service:cart's POST http://127.0.0.1:4002/quote: \
         response_body.total_cents is 4200, was 4000, \
         because service:pricing's query SELECT percent FROM tiers: rows is 2, was 1"
    );
    assert_eq!(first.causes.unwrap().len(), 2);
}

/// What the live view of `r` answers for `path`: the status and the body.
async fn viewed(r: &Repo, path: &str) -> (u16, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let root = r.dir.path();
    tokio::spawn(spul_engine::view::serve(
        listener,
        root.to_path_buf(),
        root.join("timelines"),
        root.join("assets"),
    ));
    let mut tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
    let request = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    tcp.write_all(request.as_bytes()).await.unwrap();
    let mut reply = String::new();
    tcp.read_to_string(&mut reply).await.unwrap();
    let (head, body) = reply.split_once("\r\n\r\n").unwrap();
    (head[9..12].parse().unwrap(), body.to_string())
}

#[tokio::test]
async fn the_live_view_serves_a_runs_first_divergence_whole() {
    let r = repo();
    let commit = Some(r.commits[0].as_str());
    let long = "x".repeat(20_000);
    record(
        &r.store,
        "good",
        Some("t"),
        commit,
        "paid",
        RunOutcome::Pass,
    );
    record(&r.store, "bad", Some("t"), commit, &long, RunOutcome::Fail);
    let blobs = || {
        let dir = r.dir.path().join("timelines/blobs/sha256");
        std::fs::read_dir(dir).unwrap().count()
    };
    let before = blobs();
    let (status, body) = viewed(&r, "/timelines/bad/diverge.json").await;
    assert_eq!(status, 200, "{body}");
    let result: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(result["run"], "bad");
    assert_eq!(result["baseline"], "good");
    assert_eq!(result["outcome"], "diverged");
    assert!(body.contains(&long), "the difference was cut");
    // The view only reads.
    assert_eq!(blobs(), before);
}

#[tokio::test]
async fn the_live_view_has_no_divergence_for_a_run_with_no_baseline_or_still_going() {
    let r = repo();
    let commit = Some(r.commits[0].as_str());
    record(
        &r.store,
        "first",
        Some("t"),
        commit,
        "paid",
        RunOutcome::Pass,
    );
    let going = r.store.create_run(
        "going",
        RunOptions {
            started_at: "2026-12-20T11:00:00Z".into(),
            test: Some("t".into()),
            commit: commit.map(str::to_string),
            ..RunOptions::default()
        },
    );
    let _going = going.unwrap();
    for run in ["first", "going", "nothing"] {
        let (status, body) = viewed(&r, &format!("/timelines/{run}/diverge.json")).await;
        assert_eq!(status, 404, "{run}: {body}");
    }
}
