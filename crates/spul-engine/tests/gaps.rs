//! `graph.gaps` through the wired engine: what a change to a real git
//! repository reaches, and which new elements its tests' recorded screens
//! show that none of them acts on.

use std::{path::Path, process::Command};

use serde_json::{json, Value};
use spul_build::{driver::Driver, files, BuildAdapter, Target, TargetKind};
use spul_daemon::{
    engine::{Engine, KeptRun},
    promote::Step,
};
use spul_engine::Wired;
use spul_protocol::{
    protocol::{
        Capability, ErrorKind, GapFinding, GapList, GraphGapsParams, GraphGapsResult, ItemOutcome,
        Method, NextCall, Platform, PlatformName, RunItem, Selection, TestRunParams,
    },
    timeline::{RunOutcome, Stream},
    tool::ToolResult,
};
use spul_timeline::{Hash, RunOptions, Store, TimelineWriter};

#[cfg(unix)]
mod common;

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

/// `npm:lib` over `lib/`, `npm:shop` over `shop/`, which depends on it,
/// and `npm:tool` over `tool/`, on its own.
struct Fake(std::path::PathBuf);

impl BuildAdapter for Fake {
    fn name(&self) -> &str {
        "fake"
    }
    fn targets(&self) -> ToolResult<Vec<Target>> {
        [("lib", vec![]), ("shop", vec!["npm:lib"]), ("tool", vec![])]
            .into_iter()
            .map(|(name, deps)| {
                Ok(Target {
                    id: format!("npm:{name}"),
                    kind: TargetKind::Library,
                    inputs: files::walk(&self.0.join(name), &[])?,
                    deps: deps.into_iter().map(str::to_string).collect(),
                    stamps: vec![],
                })
            })
            .collect()
    }
    fn build(&self, _: &[String]) -> ToolResult<Vec<RunItem>> {
        Ok(vec![])
    }
    /// One test each, which fails while the target's file says `broken`.
    fn test(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        Ok(targets
            .iter()
            .map(|t| {
                let name = t.trim_start_matches("npm:");
                let main = std::fs::read_to_string(self.0.join(name).join("main.ts")).unwrap();
                RunItem {
                    name: format!("{name}::pays"),
                    outcome: match main.as_str() {
                        "broken" => ItemOutcome::Fail,
                        _ => ItemOutcome::Pass,
                    },
                    reason: None,
                    error_code: None,
                    details: None,
                }
            })
            .collect())
    }
}

/// A repository of one commit, and the engine for it.
struct Repo {
    dir: tempfile::TempDir,
    base: String,
    engine: Wired,
    store: Store,
}

impl Repo {
    fn new() -> Repo {
        Repo::with_config("")
    }

    /// One whose `spul.toml` is `config`.
    fn with_config(config: &str) -> Repo {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        git(d, &["init", "-q", "-b", "trunk"]);
        for name in ["lib", "shop", "tool"] {
            std::fs::create_dir(d.join(name)).unwrap();
            std::fs::write(d.join(name).join("main.ts"), name).unwrap();
        }
        std::fs::write(d.join("spul.toml"), config).unwrap();
        std::fs::write(d.join(".gitignore"), "/target\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "base"]);
        let base = git(d, &["rev-parse", "HEAD"]);
        let timelines = d.join("target/timelines");
        let driver = Driver::new(d).with_adapter(Fake(d.to_path_buf()));
        let engine = Wired::new(driver, &timelines).unwrap();
        let store = Store::open(&timelines).unwrap();
        Repo {
            dir,
            base,
            engine,
            store,
        }
    }

    fn write(&self, path: &str, text: &str) {
        std::fs::write(self.dir.path().join(path), text).unwrap();
    }

    /// `node`'s hash in the working tree.
    fn hash(&self, node: &str) -> Hash {
        let d = self.dir.path();
        let driver = Driver::new(d).with_adapter(Fake(d.to_path_buf()));
        Hash(driver.graph().unwrap().node(node).unwrap().hash.clone())
    }

    /// Records a passing run of `test`: what was on screen after opening
    /// the app and after each action, with the name of the button pressed
    /// between them.
    fn record(&self, id: &str, test: &str, at: At, screens: &[&[Value]], pressed: &[&str]) {
        self.record_in(None, (id, test), at, screens, pressed);
    }

    /// [`Repo::record`], in a browser the run names.
    fn record_in(
        &self,
        browser: Option<&str>,
        (id, test): (&str, &str),
        at: At,
        screens: &[&[Value]],
        pressed: &[&str],
    ) {
        let (commit, dep_hash) = match at {
            At::Base => (Some(self.base.clone()), None),
            At::Now => (None, Some(self.hash("npm:shop"))),
            At::Stale => (None, Some(Hash(format!("sha256:{}", "0".repeat(64))))),
        };
        let w = self
            .store
            .create_run(
                id,
                RunOptions {
                    started_at: "2026-12-20T10:00:00Z".into(),
                    test: Some(test.into()),
                    commit,
                    dep_hash,
                    platform: browser.map(|browser| Platform {
                        name: PlatformName::Web,
                        browser: Some(browser.into()),
                        version: None,
                        form: None,
                    }),
                    ..RunOptions::default()
                },
            )
            .unwrap();
        for (i, screen) in screens.iter().enumerate() {
            if i > 0 {
                let act = json!({"intent": "tap", "role": "button", "name": pressed[i - 1]});
                w.append(Stream::Action, None, act).unwrap();
            }
            let root = json!({
                "id": "n0", "role": "document", "name": "Shop", "states": [], "actions": [],
                "bounds": bounds(), "children": [{
                    "id": "n1", "role": "region", "name": "Payment", "states": [], "actions": [],
                    "bounds": bounds(), "children": screen,
                }],
            });
            let tree = json!({"root": root, "version": i + 1});
            w.append(Stream::Tree, None, tree).unwrap();
        }
        w.finish(RunOutcome::Pass).unwrap();
    }

    async fn gaps(&self, params: GraphGapsParams) -> GraphGapsResult {
        self.engine
            .graph_gaps(params, &Capability::ALL)
            .await
            .unwrap()
    }

    /// Keeps what forking run `id` takes, as the daemon does once its
    /// session, granted `capabilities`, ends.
    async fn keep(&self, id: &str, capabilities: &[Capability]) {
        self.keep_from(id, capabilities, None, vec![]).await;
    }
    /// The same of a session that started from the snapshot `start` and
    /// took `steps`.
    async fn keep_from(
        &self,
        id: &str,
        capabilities: &[Capability],
        start: Option<&str>,
        steps: Vec<Step>,
    ) {
        let kept = KeptRun {
            test: None,
            start: start.map(str::to_owned),
            capabilities: capabilities.to_vec(),
            steps,
            browserless: false,
        };
        self.engine.keep_run(id, &kept).await.unwrap();
    }
    async fn unexercised(&self) -> Vec<GapFinding> {
        let params = against(&self.base, &[GapList::Unexercised]);
        self.gaps(params).await.unexercised.unwrap()
    }
}

/// Which code a run is of.
#[derive(Clone, Copy)]
enum At {
    /// The base commit's.
    Base,
    /// The working tree's.
    Now,
    /// An earlier edit's.
    Stale,
}

fn bounds() -> Value {
    json!({"x": 0.0, "y": 0.0, "width": 1.0, "height": 1.0})
}

fn button(id: u32, name: &str, actions: &[&str]) -> Value {
    json!({"id": format!("b{id}"), "role": "button", "name": name, "states": [],
        "actions": actions, "bounds": bounds(), "children": []})
}

fn against(base: &str, lists: &[GapList]) -> GraphGapsParams {
    GraphGapsParams {
        base: Some(base.into()),
        lists: (!lists.is_empty()).then(|| lists.to_vec()),
        max_bytes: None,
    }
}

fn lines(found: &[GapFinding]) -> Vec<&str> {
    found.iter().map(|f| f.line.as_str()).collect()
}

#[tokio::test]
async fn the_run_list_is_what_the_working_tree_s_changes_reach() {
    let r = Repo::new();
    let none = r.gaps(against("trunk", &[])).await;
    assert_eq!(none.base, r.base, "a branch resolves to its commit");
    assert_eq!(none.run.as_deref(), Some(&[][..]));
    assert_eq!(none.unexercised.as_deref(), Some(&[][..]));
    assert_eq!(none.blocked.as_deref(), Some(&[][..]));
    assert!(none.unverified.is_none(), "left out, not claimed empty");

    // One edit, one new file nobody has added to git.
    r.write("lib/main.ts", "edited");
    r.write("lib/new.ts", "new");
    let found = r.gaps(against(&r.base[..10], &[GapList::Run])).await;
    assert!(found.unexercised.is_none() && found.blocked.is_none());
    let run = found.run.unwrap();
    assert_eq!(
        lines(&run),
        [
            "npm:lib: not run here yet, so its tests are not known; lib/main.ts and 1 more changed",
            "npm:shop: not run here yet, so its tests are not known; lib/main.ts and 1 more changed",
        ]
    );
    let next = &run[1].next[0];
    assert_eq!(next.method, Method::TestRun);
    assert_eq!(
        next.params,
        Some(json!({"selection": "affected", "filter": "npm:shop"}))
    );
}

#[tokio::test]
async fn a_new_element_no_test_acts_on_is_unexercised_until_one_does() {
    let r = Repo::new();
    let (pay, press) = ("Pay", &["press"][..]);
    let old = [button(1, pay, press), button(2, "Help", press)];
    r.record("r1", "shop::pays", At::Base, &[&old, &old], &[pay]);
    r.write("shop/main.ts", "edited");

    // Coupon is there from the start; Print once the test has paid.
    let opened = [
        button(1, pay, press),
        button(2, "Help", press),
        button(3, "Coupon", press),
    ];
    let paid = [button(3, "Coupon", press), button(4, "Print", press)];
    r.record("r2", "shop::pays", At::Now, &[&opened, &paid], &[pay]);
    r.record("r0", "shop::waits", At::Base, &[&old], &[]);
    r.record("r3", "shop::waits", At::Now, &[&opened], &[]);
    let found = r.unexercised().await;
    assert_eq!(
        lines(&found),
        [
            "the new button \"Coupon\" in region \"Payment\" is on screen in 2 tests and no test acts on it",
            "the new button \"Print\" in region \"Payment\" is on screen in 1 test and no test acts on it",
        ],
        "Help was there before the change, though nothing presses it"
    );
    assert_eq!(found[0].target, "button \"Coupon\"");
    assert_eq!(
        found[0].tests.as_deref().unwrap(),
        ["shop::pays", "shop::waits"]
    );
    // No run kept what a fork of it takes.
    let calls = |f: &GapFinding| -> Vec<(Method, Value)> {
        let call = |c: &NextCall| (c.method, c.params.clone().unwrap());
        f.next.iter().map(call).collect()
    };
    let start = (Method::SessionNew, json!({"test": "shop::pays"}));
    let started = std::slice::from_ref(&start);
    assert_eq!(calls(&found[1]), started);
    // Its session could not fork, so nothing can fork its run; or what a
    // fork does there could not be made a test.
    for alone in [Capability::Promote, Capability::Fork] {
        r.keep("r2", &[alone]).await;
        assert_eq!(calls(&r.unexercised().await[1]), started);
    }
    // Another test's can, where that one shows the element.
    r.keep("r3", &Capability::ALL).await;
    let from = |run: &str, seq: u64| (Method::SessionFork, json!({"run": run, "seq": seq}));
    let found = r.unexercised().await;
    assert_eq!(calls(&found[0])[0], from("r3", 0));
    assert_eq!(calls(&found[1]), started);
    r.keep("r2", &Capability::ALL).await;
    let found = r.unexercised().await;
    // Before the first action, and at the end of the run.
    assert_eq!(calls(&found[0]), [from("r2", 0), start.clone()]);
    assert_eq!(calls(&found[1]), [from("r2", 2), start.clone()]);

    // A test that presses Coupon closes its finding; the other keeps its id.
    r.record("r4", "shop::uses", At::Now, &[&opened, &paid], &["Coupon"]);
    let after = r.unexercised().await;
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].id, found[1].id);
}

#[tokio::test]
async fn the_session_suggested_is_the_one_likeliest_to_show_the_element() {
    let r = Repo::with_config(
        r#"
[world.snapshots.full]
setup = "shop/main.ts"
[[world.overrides]]
tests = "shop::a*"
snapshot = "full"
"#,
    );
    let press = &["press"][..];
    let (old, new) = ([button(1, "Pay", press)], [button(2, "Coupon", press)]);
    r.record("r1", "shop::pays", At::Base, &[&old], &[]);
    r.write("shop/main.ts", "edited");
    let next = |found: Vec<GapFinding>| {
        let call = found[0].next[0].clone();
        assert_eq!(call.method, Method::SessionNew);
        let test = call.params.unwrap()["test"].as_str().unwrap().to_owned();
        (test, call.why.unwrap())
    };

    // From a snapshot, which no test can be made from, then after an
    // action, then as the app opens.
    r.record("r2", "shop::adds", At::Now, &[&new], &[]);
    let (test, why) = next(r.unexercised().await);
    assert_eq!(test, "shop::adds");
    assert!(why.contains("snapshot full"), "{why}");
    assert!(why.contains("cannot be promoted"), "{why}");
    r.record("r3", "shop::pays", At::Now, &[&old, &new], &["Pay"]);
    let (test, why) = next(r.unexercised().await);
    assert_eq!(test, "shop::pays");
    assert!(why.contains("after 1 action"), "{why}");
    r.record("r4", "shop::waits", At::Now, &[&new], &[]);
    let (test, why) = next(r.unexercised().await);
    assert_eq!(test, "shop::waits");
    assert!(!why.contains("snapshot"), "{why}");
}

#[tokio::test]
async fn a_run_from_a_snapshot_is_not_one_to_fork() {
    let r = Repo::new();
    let press = &["press"][..];
    let (old, new) = ([button(1, "Pay", press)], [button(2, "Coupon", press)]);
    r.record("r1", "shop::pays", At::Base, &[&old], &[]);
    r.write("shop/main.ts", "edited");
    r.record("r2", "shop::pays", At::Now, &[&new], &[]);
    let snapshot = format!("sha256:{}", "a".repeat(64));
    let blob = r.store.blobs().put(b"{}").unwrap();
    let info = json!({"id": snapshot, "name": "full", "blob": blob.0, "bytes": 2});
    let saved = format!("target/timelines/snapshots/{}.json", "a".repeat(64));
    std::fs::create_dir_all(r.dir.path().join("target/timelines/snapshots")).unwrap();
    r.write(&saved, &info.to_string());
    let first = |found: Vec<GapFinding>| found[0].next[0].method;
    // Even one saved here: what an agent does in the fork could not be
    // made a test.
    r.keep_from("r2", &Capability::ALL, Some(&snapshot), vec![])
        .await;
    let found = r.unexercised().await;
    assert_eq!(first(found), Method::SessionNew);
    // Nor one the session restored itself, unless it did after the point
    // the fork is taken at.
    for (end, method) in [(0, Method::SessionNew), (99, Method::SessionFork)] {
        let restore = Step {
            method: Method::SnapshotRestore,
            params: json!({"id": snapshot}),
            end: Some(end),
            failed: false,
        };
        r.keep_from("r2", &Capability::ALL, None, vec![restore])
            .await;
        assert_eq!(first(r.unexercised().await), method, "restored at {end}");
    }
    r.keep("r2", &Capability::ALL).await;
    assert_eq!(first(r.unexercised().await), Method::SessionFork);
}

#[tokio::test]
async fn an_element_that_starts_taking_an_action_is_new_too() {
    let r = Repo::new();
    let old = [button(1, "Save", &[])];
    r.record("r1", "shop::pays", At::Base, &[&old], &[]);
    r.write("shop/main.ts", "edited");
    r.record(
        "r2",
        "shop::pays",
        At::Now,
        &[&[button(1, "Save", &["press"])]],
        &[],
    );
    assert_eq!(
        lines(&r.unexercised().await),
        ["the button \"Save\" in region \"Payment\", which now takes press, is on screen in 1 test and no test acts on it"]
    );
}

#[tokio::test]
async fn a_control_whose_name_shows_another_amount_is_not_new() {
    let r = Repo::new();
    let press = &["press"][..];
    let pay = |amount: &str| [button(1, &format!("Pay £{amount}"), press)];
    r.record("r1", "shop::pays", At::Base, &[&pay("39.00")], &[]);
    r.write("shop/main.ts", "edited");
    r.record("r2", "shop::pays", At::Now, &[&pay("39.00")], &[]);
    r.record("r3", "shop::discounts", At::Now, &[&pay("1,076.74")], &[]);
    assert_eq!(
        lines(&r.unexercised().await),
        [""; 0],
        "Pay was there before the change, though nothing presses it"
    );
}

#[tokio::test]
async fn a_new_control_is_one_finding_whatever_amounts_its_name_shows() {
    let r = Repo::new();
    let press = &["press"][..];
    let refund = |amount: &str| [button(1, &format!("Refund £{amount}"), press)];
    r.record("r1", "shop::pays", At::Base, &[&[]], &[]);
    r.write("shop/main.ts", "edited");
    r.record("r2", "shop::adds", At::Now, &[&refund("5.00")], &[]);
    r.record("r3", "shop::pays", At::Now, &[&refund("1,076.74")], &[]);
    let found = r.unexercised().await;
    assert_eq!(
        lines(&found),
        ["the new button \"Refund £5.00\" in region \"Payment\" is on screen in 2 tests and no test acts on it"]
    );
    // It goes by the name it has where the first call leads.
    r.keep("r3", &Capability::ALL).await;
    let forked = r.unexercised().await;
    assert_eq!(forked[0].next[0].params.as_ref().unwrap()["run"], "r3");
    assert_eq!(forked[0].target, "button \"Refund £1,076.74\"");
    assert_eq!(forked[0].id, found[0].id);
    let why = forked[0].next[1].why.as_deref().unwrap();
    assert!(
        why.ends_with("; in that test it is button \"Refund £5.00\""),
        "{why}"
    );

    // One test that presses it, at any amount, is enough.
    let used = refund("12.50");
    r.record(
        "r4",
        "shop::uses",
        At::Now,
        &[&used, &used],
        &["Refund £12.50"],
    );
    assert_eq!(lines(&r.unexercised().await), [""; 0]);
}

#[tokio::test]
async fn amounts_on_one_screen_tell_controls_apart() {
    let press = &["press"][..];
    let five = button(1, "Donate £5", press);
    let ten = button(2, "Donate £10", press);
    let twenty = button(3, "Donate £20", press);
    // Two at once now, or two at once before.
    for (old, now, new) in [
        (vec![&five], vec![&five, &ten], "Donate £10"),
        (vec![&five, &ten], vec![&twenty], "Donate £20"),
    ] {
        let r = Repo::new();
        let [old, now] = [old, now].map(|s| s.into_iter().cloned().collect::<Vec<_>>());
        r.record("r1", "shop::pays", At::Base, &[&old], &[]);
        r.write("shop/main.ts", "edited");
        r.record("r2", "shop::pays", At::Now, &[&now, &now], &["Donate £5"]);
        let found = r.unexercised().await;
        let targets: Vec<&str> = found.iter().map(|f| f.target.as_str()).collect();
        assert_eq!(targets, [format!("button {new:?}")]);
    }
}

#[tokio::test]
async fn only_an_amount_of_money_is_left_out_of_a_name() {
    let press = &["press"][..];
    // The first at the base, the second now.
    for (old, now, same) in [
        ("Pay £39.00", "Pay £1,076.74", true),
        ("Pay 39,00 €", "Pay 1 076,74 €", true),
        ("Pay $ 5 now", "Pay $ 12 now", true),
        ("Continue to step 2", "Continue to step 3", false),
        ("Sign with SHA-256", "Sign with SHA-512", false),
        ("Add 2 for £5", "Add 3 for £5", false),
        ("Add 2 £5 vouchers", "Add 3 £5 vouchers", false),
        ("£5.00", "£7.00", false),
    ] {
        let r = Repo::new();
        r.record(
            "r1",
            "shop::pays",
            At::Base,
            &[&[button(1, old, press)]],
            &[],
        );
        r.write("shop/main.ts", "edited");
        r.record(
            "r2",
            "shop::pays",
            At::Now,
            &[&[button(1, now, press)]],
            &[],
        );
        let found = r.unexercised().await;
        assert_eq!(found.is_empty(), same, "{old} and {now}: {found:?}");
    }
}

#[tokio::test]
async fn a_control_that_takes_an_action_only_at_a_new_amount_is_listed() {
    let r = Repo::new();
    let old = [button(1, "Pay £0.00", &[])];
    r.record("r1", "shop::pays", At::Base, &[&old], &[]);
    r.write("shop/main.ts", "edited");
    let now = [button(1, "Pay £5.00", &["press"])];
    r.record("r2", "shop::pays", At::Now, &[&now], &[]);
    assert_eq!(
        lines(&r.unexercised().await),
        ["the button \"Pay £5.00\" in region \"Payment\", which now takes press, is on screen in 1 test and no test acts on it"]
    );
}

#[tokio::test]
async fn what_cannot_be_told_is_said_rather_than_left_out() {
    let r = Repo::new();
    let old = [button(1, "Pay", &["press"])];
    r.record("r1", "shop::pays", At::Base, &[&old], &[]);
    r.write("shop/main.ts", "edited");
    // Runs of other code say nothing about this one.
    r.record("r2", "shop::pays", At::Stale, &[&old], &[]);
    let found = r.unexercised().await;
    assert_eq!(
        lines(&found),
        ["npm:shop: its tests have not run on this code, so whether its screens show anything new is not known yet"]
    );
    assert_eq!(found[0].next[0].method, Method::TestRun);

    let r = Repo::new();
    r.write("shop/main.ts", "edited");
    r.record("r1", "shop::pays", At::Now, &[&old], &[]);
    let found = r.unexercised().await;
    assert_eq!(
        lines(&found),
        [format!(
            "npm:shop: its screens have no passing run recorded at {} or an ancestor, so what is new on them cannot be told",
            &r.base[..12]
        )]
    );
}

#[tokio::test]
async fn a_test_yet_to_run_on_this_code_may_act_on_the_element() {
    let r = Repo::new();
    let old = [button(1, "Pay", &["press"])];
    r.record("r1", "shop::pays", At::Base, &[&old], &[]);
    r.record("r2", "shop::waits", At::Base, &[&old], &[]);
    r.write("shop/main.ts", "edited");
    let new = [button(2, "Coupon", &["press"])];
    r.record("r3", "shop::waits", At::Now, &[&new], &[]);
    assert_eq!(
        lines(&r.unexercised().await),
        ["the new button \"Coupon\" in region \"Payment\" is on screen in 1 test and no test acts on it so far; shop::pays has not passed on this code"]
    );
}

#[tokio::test]
async fn a_screen_only_a_new_test_opens_may_not_be_new() {
    let r = Repo::new();
    let press = &["press"][..];
    let old = [button(1, "Pay", press)];
    r.record("r1", "shop::pays", At::Base, &[&old], &[]);
    r.write("shop/main.ts", "edited");
    r.record("r2", "shop::pays", At::Now, &[&old], &[]);
    r.record(
        "r3",
        "shop::settings",
        At::Now,
        &[&[button(2, "Theme", press)]],
        &[],
    );
    assert_eq!(
        lines(&r.unexercised().await),
        [format!(
            "the button \"Theme\" in region \"Payment\", new or on a screen no test opened at {}, is on screen in 1 test and no test acts on it",
            &r.base[..12]
        )]
    );

    // Against a later base, the baseline is still the older commit's.
    git(r.dir.path(), &["commit", "-qam", "edit"]);
    r.write("shop/main.ts", "edited again");
    r.record(
        "r4",
        "shop::pays",
        At::Now,
        &[&[button(3, "Gift", press)]],
        &[],
    );
    let found = r.gaps(against("HEAD", &[GapList::Unexercised])).await;
    let line = &found.unexercised.unwrap()[0].line;
    let since = format!("\"Payment\", new since {}, is on", &r.base[..12]);
    assert!(line.contains(&since), "{line}");
}

#[tokio::test]
async fn tests_that_ran_and_recorded_no_screens_say_so_only_if_they_used_to() {
    let r = Repo::new();
    r.write("shop/main.ts", "edited");
    // Never recorded and never run here: it might have screens.
    assert_eq!(r.unexercised().await.len(), 1);
    let run = |filter: &str| TestRunParams {
        selection: Selection::Affected,
        filter: Some(filter.into()),
        max_bytes: None,
    };
    r.engine.test("t1", run("npm:shop")).await.unwrap();
    assert_eq!(lines(&r.unexercised().await), [""; 0], "it has none");
    // A test the code no longer has once drove the app: nothing to say.
    r.record("r1", "shop::renamed", At::Base, &[&[]], &[]);
    assert_eq!(lines(&r.unexercised().await), [""; 0]);
    // Its screens still count as what was there before.
    let pay = [button(1, "Pay", &["press"])];
    r.record("r5", "shop::renamed", At::Base, &[&pay], &[]);
    r.record("r6", "shop::pays", At::Now, &[&pay], &[]);
    assert_eq!(lines(&r.unexercised().await), [""; 0]);
    let gone = r.dir.path().join("target/timelines/runs/r6");
    std::fs::remove_dir_all(gone).unwrap();
    // One it still has did too, and this time recorded nothing.
    r.record("r2", "shop::pays", At::Base, &[&[]], &[]);
    let found = r.unexercised().await;
    assert_eq!(
        lines(&found),
        ["npm:shop: its tests ran on this code but recorded no screens, as they have before, so what is new on them is not known"]
    );
    let next = found[0].next[0].params.clone();
    assert_eq!(
        next,
        Some(json!({"selection": "all", "filter": "npm:shop"}))
    );
}

#[tokio::test]
async fn the_nearest_baseline_is_found_across_a_merge() {
    // base - a - merge(b) - edit; b branches from base.
    let r = Repo::new();
    let d = r.dir.path();
    let commit = |name: &str| {
        git(d, &["commit", "-q", "--allow-empty", "-m", name]);
        git(d, &["rev-parse", "HEAD"])
    };
    git(d, &["checkout", "-q", "-b", "side"]);
    let side = commit("b");
    git(d, &["checkout", "-q", "trunk"]);
    let main = commit("a");
    let last = commit("a2");
    git(d, &["merge", "-q", "--no-ff", "-m", "merge", "side"]);
    let count = |c: &&String| {
        let n = git(d, &["rev-list", "--count", &format!("{c}..HEAD")]);
        n.parse::<u64>().unwrap()
    };
    let all = [&r.base, &side, &main, &last];
    for (n, at) in all.into_iter().enumerate() {
        let options = RunOptions {
            started_at: "2026-12-20T10:00:00Z".into(),
            test: Some("shop::pays".into()),
            commit: Some(at.clone()),
            ..RunOptions::default()
        };
        let w = r.store.create_run(&format!("r{n}"), options).unwrap();
        w.finish(RunOutcome::Pass).unwrap();
        let nearest = all[..=n].iter().copied().min_by_key(count).unwrap();
        let found = r.gaps(GraphGapsParams::default()).await;
        assert_eq!(&found.base, nearest, "after {} runs", n + 1);
    }
}

#[tokio::test]
async fn one_failure_is_one_blocked_finding_however_many_tests_it_kept() {
    let r = Repo::new();
    let affected = || TestRunParams {
        selection: Selection::Affected,
        filter: None,
        max_bytes: None,
    };
    let world = ["shop", "tool"]
        .map(|n| format!("[build.targets.\"npm:{n}\"]\nworld = true\ndeps = [\"npm:lib\"]\n"));
    r.write("spul.toml", &world.concat());
    r.engine.test("t1", affected()).await.unwrap();
    r.write("lib/main.ts", "broken");
    r.engine.test("t2", affected()).await.unwrap();
    let found = r
        .gaps(against("trunk", &[GapList::Run, GapList::Blocked]))
        .await;
    let run = lines(found.run.as_deref().unwrap());
    let kept = |line: &&&str| line.ends_with("not run, as npm:lib failed");
    assert_eq!(run.iter().filter(kept).count(), 2, "{run:?}");
    // Run alone, they would run over the failure.
    for finding in &found.run.as_deref().unwrap()[1..] {
        assert_eq!(
            finding.next[0].params,
            Some(json!({"selection": "affected"}))
        );
    }
    let blocked = found.blocked.unwrap();
    assert_eq!(
        lines(&blocked),
        ["lib::pays failed, so not run: 1 test of npm:shop, 1 test of npm:tool"]
    );
    assert_eq!(blocked[0].target, "npm:lib");
    assert_eq!(
        blocked[0].tests.as_deref().unwrap(),
        ["shop::pays", "tool::pays"]
    );

    r.write("lib/main.ts", "fixed");
    r.engine.test("t3", affected()).await.unwrap();
    let found = r.gaps(against("trunk", &[GapList::Blocked])).await;
    assert_eq!(found.blocked.as_deref(), Some(&[][..]));
}

#[tokio::test]
async fn without_a_base_it_is_the_nearest_commit_a_test_passed_at() {
    let r = Repo::new();
    let err = r
        .engine
        .graph_gaps(GraphGapsParams::default(), &Capability::ALL)
        .await
        .unwrap_err();
    assert_eq!(err.data.kind, ErrorKind::NotFound);
    assert_eq!(err.data.next[0].method, Method::GraphGaps);

    r.record("r1", "shop::pays", At::Base, &[&[]], &[]);
    r.write("shop/main.ts", "edited");
    git(r.dir.path(), &["commit", "-qam", "edit"]);
    let found = r.gaps(GraphGapsParams::default()).await;
    assert_eq!(found.base, r.base);
    assert_eq!(found.run.unwrap().len(), 1, "a committed change counts");
}

#[tokio::test]
async fn a_base_that_names_nothing_lists_the_ones_that_would() {
    let r = Repo::new();
    for name in ["trnk", "--output=x", "^trunk"] {
        let err = r
            .engine
            .graph_gaps(against(name, &[]), &Capability::ALL)
            .await
            .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotFound, "{name}");
        assert_eq!(err.data.choices.unwrap()[0].value, "trunk");
    }
}

#[tokio::test]
async fn a_changed_function_no_test_checks_is_unverified() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let write = |path: &str, text: &str| {
        std::fs::create_dir_all(d.join(path).parent().unwrap()).unwrap();
        std::fs::write(d.join(path), text).unwrap();
    };
    write("package.json", r#"{"workspaces": ["shop"]}"#);
    write(
        "shop/package.json",
        r#"{"name": "shop", "type": "module", "scripts": {"test": "node --test"}}"#,
    );
    write(".gitignore", "/target\nnode_modules\n");
    let app = "export function tax(n) {\n  return n / 5;\n}\n\nexport function old(n) {\n  return n;\n}\n";
    write("shop/main.js", app);
    let test = |checks: &str| {
        format!(
            "import {{ test }} from \"node:test\";\nimport assert from \"node:assert\";\n\
             import * as shop from \"./main.js\";\ntest(\"works\", () => {{ {checks} }});\n"
        )
    };
    write("shop/main.test.js", &test("shop.tax(5);"));
    git(d, &["init", "-q", "-b", "trunk"]);
    git(d, &["add", "."]);
    git(d, &["commit", "-q", "-m", "base"]);
    let engine = Wired::for_repo(d).unwrap();
    let affected = || TestRunParams {
        selection: Selection::Affected,
        filter: None,
        max_bytes: None,
    };
    let unverified = || async {
        let params = against("trunk", &[GapList::Unverified]);
        engine
            .graph_gaps(params, &Capability::ALL)
            .await
            .unwrap()
            .unverified
            .unwrap()
    };

    let edited = app.replace("n / 5", "n * 0.2");
    write("shop/main.js", &edited);
    let found = unverified().await;
    assert_eq!(
        lines(&found),
        [
            "npm:shop: its tests have not passed on this code, so whether a test checks \
          tax (shop/main.js:1) is not known"
        ]
    );
    assert_eq!(found[0].next[0].method, Method::TestRun);

    engine.test("t1", affected()).await.unwrap();
    let found = unverified().await;
    assert_eq!(
        lines(&found),
        ["when tax (shop/main.js:1) does nothing, the 1 test that runs still passes"],
        "old did not change"
    );
    assert_eq!(found[0].target, "npm:shop");
    assert_eq!(found[0].tests.as_deref().unwrap(), ["shop::works"]);
    assert_eq!(
        std::fs::read_to_string(d.join("shop/main.js")).unwrap(),
        edited
    );
    // Left out unless asked for: it runs tests, and the other lists do not.
    let all = GraphGapsParams {
        lists: None,
        ..against("trunk", &[])
    };
    assert_eq!(
        engine
            .graph_gaps(all, &Capability::ALL)
            .await
            .unwrap()
            .unverified,
        None
    );

    write("shop/main.test.js", &test("assert.equal(shop.tax(5), 1);"));
    engine.test("t2", affected()).await.unwrap();
    assert_eq!(unverified().await, []);
}

#[tokio::test]
async fn changed_code_that_no_test_reaches_is_unverified_and_lost_lines_are_a_change() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let write = |path: &str, text: &str| {
        std::fs::create_dir_all(d.join(path).parent().unwrap()).unwrap();
        std::fs::write(d.join(path), text).unwrap();
    };
    write("package.json", r#"{"workspaces": ["shop"]}"#);
    write(
        "shop/package.json",
        r#"{"name": "shop", "type": "module", "scripts": {"test": "node test.js"}}"#,
    );
    write(".gitignore", "/target\n");
    write("scripts/seed.py", "print(1)\n");
    write("parts/Line.vue", "<template><p>1</p></template>\n");
    write("shop/test.js", "import \"./main.js\";\n");
    let whole = "export function tax(n) {\n  // over 0\n  if (n < 0) throw n;\n\n  return n;\n}\n";
    write("shop/main.js", whole);
    git(d, &["init", "-q", "-b", "trunk"]);
    git(d, &["add", "."]);
    git(d, &["commit", "-q", "-m", "base"]);
    write(
        "shop/main.js",
        &whole.replace("  if (n < 0) throw n;\n", ""),
    );
    write("scripts/seed.py", "print(2)\n");
    write("parts/Line.vue", "<template><p>2</p></template>\n");
    let engine = Wired::for_repo(d).unwrap();
    let all = TestRunParams {
        selection: Selection::All,
        filter: None,
        max_bytes: None,
    };
    engine.test("t1", all).await.unwrap();
    let params = against("trunk", &[GapList::Unverified]);
    let found = engine
        .graph_gaps(params, &Capability::ALL)
        .await
        .unwrap()
        .unverified
        .unwrap();
    assert_eq!(
        lines(&found),
        [
            "when tax (shop/main.js:1) does nothing, the 1 test that runs still passes",
            "parts/Line.vue and 1 more changed, and no target with tests here reads them",
        ]
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_shutdown_stops_the_tests_that_look_for_unverified_functions() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().join("repo");
    let write = |path: &str, text: &str| {
        std::fs::create_dir_all(d.join(path).parent().unwrap()).unwrap();
        std::fs::write(d.join(path), text).unwrap();
    };
    write("package.json", r#"{"workspaces": ["shop"]}"#);
    write(
        "shop/package.json",
        r#"{"name": "shop", "type": "module", "scripts": {"test": "node test.js"}}"#,
    );
    write(".gitignore", "/target\n");
    write("shop/main.js", "export function tax() { return 1; }\n");
    // Its test passes in the repository and hangs in a copy, which has
    // no `target`.
    let pid = dir.path().join("pid");
    write(
        "shop/test.js",
        &format!(
            "import fs from \"node:fs\";\nimport \"./main.js\";\n\
             if (!fs.existsSync(\"../target/here\")) {{\n\
             \x20 fs.writeFileSync({pid:?} + \".new\", `${{process.pid}} ${{process.cwd()}}`);\n\
             \x20 fs.renameSync({pid:?} + \".new\", {pid:?});\n\
             \x20 setInterval(() => {{}}, 1000);\n}}\n"
        ),
    );
    write("target/here", "");
    git(&d, &["init", "-q", "-b", "trunk"]);
    git(&d, &["add", "."]);
    git(&d, &["commit", "-q", "-m", "base"]);
    write("shop/main.js", "export function tax() { return 2; }\n");
    let engine = std::sync::Arc::new(Wired::for_repo(&d).unwrap());
    let all = TestRunParams {
        selection: Selection::All,
        filter: None,
        max_bytes: None,
    };
    engine.test("t1", all).await.unwrap();
    let asked = engine.clone();
    let looking = tokio::spawn(async move {
        let params = against("trunk", &[GapList::Unverified]);
        asked.graph_gaps(params, &Capability::ALL).await
    });
    let started = tokio::time::timeout(std::time::Duration::from_secs(60), async {
        while !pid.exists() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    });
    started.await.expect("the test started in the copy");

    engine.shutdown().await;
    let text = std::fs::read_to_string(&pid).unwrap();
    let (pid, copy) = text.split_once(' ').unwrap();
    let ps = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", pid])
        .output()
        .unwrap();
    let stat = String::from_utf8_lossy(&ps.stdout).trim().to_owned();
    let runs = !stat.is_empty() && !stat.starts_with('Z');
    if runs {
        let _ = std::process::Command::new("kill")
            .args(["-KILL", pid])
            .status();
    }
    assert!(!runs, "the test in the copy still runs");
    // Whoever shut it down may exit now.
    assert!(!Path::new(copy).exists(), "the copy is left behind");
    let looking = tokio::time::timeout(std::time::Duration::from_secs(5), looking);
    let _ = looking.await.expect("the list ends");
}

/// What a promoted test does: a session of its own on the daemon at
/// `SPUL_URL`, and a TODO if there is none. `$CLIENT` is what drives its
/// app and `$BODY` is what it does there.
#[cfg(unix)]
const PROMOTED: &str = r#"import { test } from "node:test";
import assert from "node:assert";
test("promoted", async (t) => {
  const socket = new WebSocket(process.env.SPUL_URL ?? "ws://127.0.0.1:1");
  const open = await new Promise((done) => {
    socket.onopen = () => done(true);
    socket.onerror = () => done(false);
  });
  // Whatever happens: node waits for an open one.
  t.after(() => socket.close());
  if (!open) return t.todo(`tool_error: cannot connect to ${socket.url}`);
  const call = (method, params) => new Promise((done, failed) => {
    socket.onmessage = ({ data }) => {
      const reply = JSON.parse(data);
      reply.error ? failed(new Error(reply.error.message)) : done(reply.result);
    };
    socket.send(JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }));
  });
  const { session, capabilities } = await call("session.new", { test: "shop::promoted", client: "$CLIENT" });
  try {
    $BODY
  } finally {
    await call("session.end", { session });
  }
});
"#;

/// Leaves the daemon that runs these tests, as `spul ci` does, out of the
/// tests they run: it serves this repository, and not theirs.
#[cfg(unix)]
fn on_no_daemon() {
    std::env::remove_var("SPUL_URL");
}

#[cfg(unix)]
#[tokio::test]
async fn a_promoted_test_runs_on_a_daemon_that_serves_the_copy() {
    on_no_daemon();
    let options = spul_browser::browser::LaunchOptions::from_env();
    if options.is_none() {
        assert!(
            std::env::var_os("SPUL_REQUIRE_BROWSER").is_none(),
            "SPUL_REQUIRE_BROWSER is set but no chromedriver was found"
        );
        eprintln!("skipped: no chromedriver (set SPUL_CHROMEDRIVER)");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let write = |path: &str, text: &str| {
        std::fs::create_dir_all(d.join(path).parent().unwrap()).unwrap();
        std::fs::write(d.join(path), text).unwrap();
    };
    write("package.json", r#"{"workspaces": ["shop"]}"#);
    write(
        "shop/package.json",
        r#"{"name": "shop", "type": "module", "scripts": {"test": "node --test"}}"#,
    );
    write(".gitignore", "/target\n");
    write(
        "spul.toml",
        r#"
[world.fixtures.page]
match = { method = "GET", url = "http://*/" }
response = { file = "shop/index.html", headers = { content-type = "text/html; charset=utf-8" } }

[world.fixtures.script]
match = { method = "GET", url = "http://*/main.js" }
response = { file = "shop/main.js", headers = { content-type = "text/javascript; charset=utf-8" } }
"#,
    );
    write(
        "shop/index.html",
        "<!doctype html><title>Shop</title><button>Tax</button><script type=module src=/main.js></script>",
    );
    let app = "export function tax(n) {\n  return n / 5;\n}\n\n\
               export function log(n) {\n  return n;\n}\n\n\
               const button = globalThis.document?.querySelector(\"button\");\n\
               if (button) button.textContent = `Tax ${tax(5)}`;\nlog(5);\n";
    write("shop/main.js", app);
    write(
        "shop/plain.test.js",
        "import { test } from \"node:test\";\nimport \"./main.js\";\ntest(\"loads\", () => {});\n",
    );
    let grants = d.join("target/grants");
    let body = format!(
        r#"await call("app.open", {{ session, url: "http://shop.test/" }});
    const seen = JSON.stringify(await call("tree.get", {{ session }}));
    assert.match(seen, /Tax 1\b/);
    (await import("node:fs")).writeFileSync({grants:?}, JSON.stringify(capabilities));"#
    );
    let test = PROMOTED.replace("$CLIENT", "browser");
    write("shop/promoted.test.js", &test.replace("$BODY", &body));
    git(d, &["init", "-q", "-b", "trunk"]);
    git(d, &["add", "."]);
    git(d, &["commit", "-q", "-m", "base"]);
    let edited = app
        .replace("n / 5", "n * 0.2")
        .replace("return n;", "return n + 0;");
    write("shop/main.js", &edited);

    let engine = Wired::for_repo(d).unwrap().with_browser(options);
    let all = TestRunParams {
        selection: Selection::All,
        filter: None,
        max_bytes: None,
    };
    let ran = engine.test("t1", all).await.unwrap();
    assert!(
        ran.iter().all(|i| i.outcome != ItemOutcome::Fail),
        "{ran:?}"
    );
    let params = against("trunk", &[GapList::Unverified]);
    let found = engine
        .graph_gaps(params, &Capability::ALL)
        .await
        .unwrap()
        .unverified
        .unwrap();
    // It noticed that what the page shows was wrong, and no more.
    assert_eq!(
        lines(&found),
        ["when log (shop/main.js:5) does nothing, all 2 tests that run still pass"]
    );
    let granted = || std::fs::read_to_string(&grants).unwrap();
    assert!(granted().contains("pass_through"), "{}", granted());

    // Nor may its session do more there than on the daemon that was asked.
    let params = against("trunk", &[GapList::Unverified]);
    let ceiling = [Capability::Fork];
    let again = engine.graph_gaps(params, &ceiling).await.unwrap();
    assert_eq!(lines(&again.unverified.unwrap()), lines(&found));
    assert_eq!(granted(), "[\"fork\"]");
}

#[cfg(unix)]
#[tokio::test]
async fn services_behind_a_promoted_test_run_in_the_copy_and_go_with_a_test_that_hangs() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let write = |path: &str, text: &str| {
        std::fs::create_dir_all(d.join(path).parent().unwrap()).unwrap();
        std::fs::write(d.join(path), text).unwrap();
    };
    write("package.json", r#"{"workspaces": ["shop"]}"#);
    write(
        "shop/package.json",
        r#"{"name": "shop", "type": "module", "scripts": {"test": "node --test"}}"#,
    );
    write(".gitignore", "/target\n/calls\n");
    let port = common::free_port();
    write(
        "spul.toml",
        &format!(
            r#"
[services.shop]
start = ["node", "serve.js"]
dir = "shop"
runtime = "other"
port = {port}

[slices.shop]
services = ["shop"]

[world]
slice = "shop"
network = "open"
clock = {{ mode = "real" }}
"#
        ),
    );
    let app = "export function ready() {\n  return true;\n}\n\n\
               export function tax(n) {\n  return n / 5;\n}\n\n\
               export function log(n) {\n  return n;\n}\n";
    write("shop/main.js", app);
    // It finds its code and its data by variables that name the repository.
    write(
        "shop/serve.js",
        "import { createServer } from \"node:http\";\n\
         import { appendFileSync } from \"node:fs\";\n\
         const { tax, log } = await import(process.env.SPULTEST_SHOP + \"/main.js\");\n\
         createServer((request, response) => {\n\
         \x20 appendFileSync(process.env.SPULTEST_CALLS, request.url + \"\\n\");\n\
         \x20 log(5);\n\
         \x20 response.end(`tax ${tax(5)}`);\n\
         }).listen(process.env.PORT, \"127.0.0.1\");\n",
    );
    on_no_daemon();
    std::env::set_var("SPULTEST_SHOP", d.join("shop"));
    std::env::set_var("SPULTEST_CALLS", d.join("calls"));
    let body = r#"const { ready } = await import("./main.js");
    if (ready() !== true) await new Promise(() => setInterval(() => {}, 1000));
    const sent = await call("http.send", { session, service: "shop", method: "GET", path: "/tax" });
    assert.match(JSON.stringify(sent), /tax 1\b/);"#;
    let test = PROMOTED.replace("$CLIENT", "none");
    write("shop/promoted.test.js", &test.replace("$BODY", body));
    write(
        "shop/plain.test.js",
        "import { test } from \"node:test\";\nimport \"./main.js\";\ntest(\"loads\", () => {});\n",
    );
    git(d, &["init", "-q", "-b", "trunk"]);
    git(d, &["add", "."]);
    git(d, &["commit", "-q", "-m", "base"]);
    let edited = app
        .replace("return true;", "return !false;")
        .replace("n / 5", "n * 0.2")
        .replace("return n;", "return n + 0;");
    write("shop/main.js", &edited);

    let engine = Wired::for_repo(d).unwrap();
    let all = TestRunParams {
        selection: Selection::All,
        filter: None,
        max_bytes: None,
    };
    engine.test("t1", all).await.unwrap();
    let params = against("trunk", &[GapList::Unverified]);
    let found = engine.graph_gaps(params, &Capability::ALL).await.unwrap();
    assert_eq!(
        lines(&found.unverified.unwrap()),
        ["when log (shop/main.js:9) does nothing, all 2 tests that run still pass"]
    );
    assert!(!d.join("calls").exists(), "written in the copy only");
}

/// The controls are the same in each, so any browser's screens at the base do.
#[tokio::test]
async fn what_was_on_screen_at_the_base_in_another_browser_is_not_new() {
    let r = Repo::new();
    let screen = [button(1, "Help", &["press"])];
    r.record_in(
        Some("chrome"),
        ("r1", "shop::pays"),
        At::Base,
        &[&screen],
        &[],
    );
    r.record_in(
        Some("firefox"),
        ("r2", "shop::asks"),
        At::Base,
        &[&screen],
        &[],
    );
    r.write("shop/main.ts", "edited");
    r.record_in(
        Some("firefox"),
        ("r3", "shop::pays"),
        At::Now,
        &[&screen],
        &[],
    );
    r.record_in(
        Some("chrome"),
        ("r4", "shop::asks"),
        At::Now,
        &[&screen],
        &[],
    );
    assert_eq!(lines(&r.unexercised().await), Vec::<&str>::new());
}
