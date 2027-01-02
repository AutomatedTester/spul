//! `session.promote` (spec/agents.md, "Forking and promoting"): a
//! session's actions and assertions, written as a test against client/ts
//! the way the e2e suite writes them.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{json, Value};
use spul_daemon::{
    engine::{Engine, EngineResult, PromoteTarget, Session, Written},
    Daemon, Dispatch,
};
use spul_protocol::{
    protocol::{
        ActPerformParams, ActPerformResult, AppLifecycleParams, AppLifecycleResult, AppOpenParams,
        AppOpenResult, AssertHistoryParams, AssertResult, AssertStateParams, ClockAdvanceParams,
        ClockAdvanceResult, ClockState, ComponentMountParams, ComponentMountResult, Error,
        ErrorKind, HttpOutcome, HttpSendParams, HttpSendResult, Method, Outcome,
        SessionPromoteParams, TreeDiff,
    },
    validate::{errors, Schema},
};

#[derive(Default, Clone)]
struct App {
    written: Arc<Mutex<Vec<(String, String)>>>,
}

#[async_trait]
impl Engine for App {
    async fn app_open(&self, _: &Session, _: AppOpenParams) -> EngineResult<AppOpenResult> {
        Ok(AppOpenResult { version: 1 })
    }

    async fn act(&self, _: &Session, p: ActPerformParams) -> EngineResult<ActPerformResult> {
        let outcome = if p.locator.as_ref().and_then(|l| l.name.as_deref()) == Some("Broken") {
            Outcome::Fail
        } else {
            Outcome::Pass
        };
        Ok(ActPerformResult {
            outcome,
            received_by: "n1".into(),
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

    async fn assert_state(&self, _: &Session, p: AssertStateParams) -> EngineResult<AssertResult> {
        if p.locator.as_ref().and_then(|l| l.name.as_deref()) == Some("Tool") {
            return Err(spul_protocol::tool::ToolError::Internal("probe gone".into()).into());
        }
        Ok(AssertResult {
            outcome: if p.locator.as_ref().and_then(|l| l.name.as_deref()) == Some("Broken") {
                Outcome::Fail
            } else {
                Outcome::Pass
            },
            detail: "ok".into(),
            events: None,
            error_code: None,
        })
    }

    async fn assert_history(
        &self,
        _: &Session,
        _: AssertHistoryParams,
    ) -> EngineResult<AssertResult> {
        Ok(AssertResult {
            outcome: Outcome::Pass,
            detail: "ok".into(),
            events: None,
            error_code: None,
        })
    }

    async fn clock_advance(
        &self,
        _: &Session,
        _: ClockAdvanceParams,
    ) -> EngineResult<ClockAdvanceResult> {
        Ok(ClockAdvanceResult {
            from: 0,
            to: 600_000_000_000,
            fired: 1,
            wall_ms: 600_000.0,
            pending: 0,
            next_due: None,
        })
    }

    async fn clock_now(&self, _: &Session) -> EngineResult<ClockState> {
        unreachable!()
    }

    async fn app_lifecycle(
        &self,
        _: &Session,
        _: AppLifecycleParams,
    ) -> EngineResult<AppLifecycleResult> {
        Ok(AppLifecycleResult { version: 4, seq: 9 })
    }

    async fn http_send(&self, _: &Session, _: HttpSendParams) -> EngineResult<HttpSendResult> {
        Ok(HttpSendResult {
            outcome: HttpOutcome::Answered,
            status: Some(201),
            headers: None,
            body: None,
            text: None,
            failure: None,
            seq: 11,
            bytes: 0,
            handles: vec![],
        })
    }

    async fn component_mount(
        &self,
        _: &Session,
        p: ComponentMountParams,
    ) -> EngineResult<ComponentMountResult> {
        Ok(ComponentMountResult {
            version: 5,
            url: format!("http://localhost:8080/__spul/components/{}", p.component),
            seq: 12,
        })
    }

    async fn promote_to(
        &self,
        _: &Session,
        params: &SessionPromoteParams,
    ) -> EngineResult<PromoteTarget> {
        Ok(PromoteTarget {
            path: params
                .path
                .clone()
                .unwrap_or_else(|| format!("suite/{}.test.ts", params.name)),
            test: format!("@app/suite::{}", params.name),
            client: "../src/index.ts".into(),
        })
    }

    async fn write_test(
        &self,
        _: &Session,
        target: &PromoteTarget,
        code: &str,
    ) -> EngineResult<Written> {
        self.written
            .lock()
            .unwrap()
            .push((target.path.clone(), code.to_string()));
        Ok(Written {
            tape: Some("suite/pays by card.tape.json".into()),
            snapshot: None,
        })
    }
}

async fn call(daemon: &Daemon, method: Method, params: Value) -> Result<Value, Error> {
    daemon.call(method, params).await
}

async fn start(daemon: &Daemon) -> (String, String) {
    let r = call(daemon, Method::SessionNew, json!({})).await.unwrap();
    (
        r["session"].as_str().unwrap().into(),
        r["run"].as_str().unwrap().into(),
    )
}

/// The checkout session the golden test was promoted from.
async fn checkout(daemon: &Daemon, s: &str) {
    let pay =
        json!({"role": "button", "name": "Pay", "within": {"role": "dialog", "name": "Payment"}});
    let calls = [
        (
            Method::ActPerform,
            json!({"session": s, "intent": "choose", "locator": {"role": "combobox", "name": "Saved card"}, "text": "Visa \\ 4242"}),
        ),
        (
            Method::ActPerform,
            json!({"session": s, "intent": "press", "locator": {"role": "textbox", "name": "CVC"}, "key": "Enter"}),
        ),
        (
            Method::ActPerform,
            json!({"session": s, "intent": "press", "key": "Shift+Tab"}),
        ),
        (
            Method::ActPerform,
            json!({"session": s, "intent": "press", "key": "Delete", "answers": [false]}),
        ),
        (
            Method::ActPerform,
            json!({"session": s, "intent": "tap", "locator": {"role": "listitem", "name": "Visa"}, "answers": ["My \"card\"", true]}),
        ),
        (
            Method::ActPerform,
            json!({"session": s, "intent": "tap", "locator": {"role": "listitem", "name": "Visa"}, "times": 2}),
        ),
        (
            Method::ActPerform,
            json!({"session": s, "intent": "tap", "locator": {"role": "listitem", "name": "Visa"}, "button": "right", "holding": ["Alt", "Shift"]}),
        ),
        (
            Method::ActPerform,
            json!({"session": s, "intent": "upload", "locator": {"role": "button", "name": "Scan card"}, "files": ["cards/front.png", "cards/back.png"]}),
        ),
        (
            Method::ActPerform,
            json!({"session": s, "intent": "drag", "locator": {"role": "listitem", "name": "Visa"}, "to": {"role": "list", "name": "Used first"}}),
        ),
        (
            Method::AppLifecycle,
            json!({"session": s, "event": "push", "payload": {"title": "Paid", "a-b": [1, null], "__proto__": {"x": true}}}),
        ),
        (
            Method::AppLifecycle,
            json!({"session": s, "event": "background"}),
        ),
        (
            Method::ClockAdvance,
            json!({"session": s, "to": "next_timer"}),
        ),
        (
            Method::AssertState,
            json!({"session": s, "locator": {"role": "status", "name": "Broken"}, "expect": {"visible": true}}),
        ),
        (
            Method::HttpSend,
            json!({"session": s, "service": "cart", "method": "POST", "path": "/items", "headers": {"x-shop": "tea"}, "body": {"sku": "tea", "qty": 3}, "max_bytes": 4096}),
        ),
        (
            Method::ComponentMount,
            json!({"session": s, "component": "CardForm", "props": {"saved": ["Visa"]}}),
        ),
        (
            Method::ComponentMount,
            json!({"session": s, "component": "Receipt"}),
        ),
        (
            Method::AppOpen,
            json!({"session": s, "url": "http://localhost:8080/checkout"}),
        ),
        (
            Method::ActPerform,
            json!({"session": s, "intent": "type", "locator": {"role": "textbox", "name": "Card \"number\""}, "text": "4242 4242"}),
        ),
        (
            Method::ActPerform,
            json!({"session": s, "intent": "tap", "locator": {"role": "button", "name": "Broken"}}),
        ),
        (
            Method::ActPerform,
            json!({"session": s, "intent": "tap", "locator": pay}),
        ),
        (Method::ClockAdvance, json!({"session": s, "ms": 600000})),
        (
            Method::AssertState,
            json!({"session": s, "locator": {"role": "status"}, "expect": {"visible": true, "name": "Paid"}}),
        ),
        (
            Method::AssertState,
            json!({"session": s, "locator": {"role": "listitem", "within": {"role": "list", "contains": "Paid \"today\""}}, "expect": {"count": 2}}),
        ),
        (
            Method::ActPerform,
            json!({"session": s, "intent": "check", "locator": {"role": "checkbox", "name": "Gift"}}),
        ),
        (
            Method::AssertState,
            json!({"session": s, "locator": {"role": "checkbox", "name": "Gift"}, "expect": {"checked": true}}),
        ),
        (
            Method::AssertState,
            json!({"session": s, "locator": {"role": "tab", "name": "Card"}, "expect": {"selected": false}}),
        ),
        (
            Method::AssertState,
            json!({"session": s, "locator": {"role": "link", "name": "Checkout"}, "expect": {"current": true}}),
        ),
        (
            Method::AppLifecycle,
            json!({"session": s, "event": "reload"}),
        ),
        (
            Method::AssertState,
            json!({"session": s, "expect": {"url": "/checkout?step=*"}}),
        ),
        (
            Method::AssertHistory,
            json!({"session": s, "predicate": "once", "subject": {"stream": "network", "method": "POST", "url": "/api/pay"}}),
        ),
        (
            Method::AssertHistory,
            json!({"session": s, "predicate": "before", "subject": {"stream": "action", "locator": pay}, "other": {"stream": "network", "url": "/api/pay"}}),
        ),
    ];
    for (method, params) in calls {
        call(daemon, method, params).await.unwrap();
    }
    // A tool error leaves no step either.
    call(daemon, Method::AssertState, json!({"session": s, "locator": {"role": "status", "name": "Tool"}, "expect": {"visible": true}}))
        .await
        .unwrap_err();
}

const GOLDEN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../client/ts/test/promoted.example.ts"
);

#[tokio::test]
async fn a_session_s_passing_calls_become_a_client_ts_test() {
    let engine = App::default();
    let daemon = Daemon::new(engine.clone());
    let (s, run) = start(&daemon).await;
    checkout(&daemon, &s).await;
    let r = call(
        &daemon,
        Method::SessionPromote,
        json!({"session": s, "name": "pays by card", "language": "typescript"}),
    )
    .await
    .unwrap();
    let problems = errors(Schema::Protocol, "SessionPromoteResult", &r);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(r["path"], "suite/pays by card.test.ts");
    assert_eq!(r["test"], "@app/suite::pays by card");
    assert_eq!(r["run"], run);
    assert_eq!(
        r["tape"], "suite/pays by card.tape.json",
        "the engine's tape is named"
    );
    let code = r["code"].as_str().unwrap();
    let written = engine.written.lock().unwrap().clone();
    assert_eq!(
        written,
        vec![(r["path"].as_str().unwrap().to_string(), code.to_string())]
    );

    // The golden file is typechecked with client/ts, so the code compiles.
    let stable = code.replace(&run, "r-example");
    if std::env::var_os("SPUL_UPDATE_GOLDEN").is_some() {
        std::fs::write(GOLDEN, &stable).unwrap();
    }
    assert_eq!(
        stable,
        std::fs::read_to_string(GOLDEN).unwrap(),
        "SPUL_UPDATE_GOLDEN=1 rewrites {GOLDEN}"
    );
}

#[tokio::test]
async fn promoted_code_follows_the_suite_s_rules() {
    let daemon = Daemon::new(App::default());
    let (s, run) = start(&daemon).await;
    checkout(&daemon, &s).await;
    let r = call(
        &daemon,
        Method::SessionPromote,
        json!({"session": s, "name": "pays", "language": "typescript"}),
    )
    .await
    .unwrap();
    let code = r["code"].as_str().unwrap();
    assert!(code.starts_with("// @live spul-daemon: "), "{code}");
    assert!(
        code.contains(&format!("#run={run}")),
        "links the run: {code}"
    );
    for banned in [
        "sleep",
        "setTimeout",
        "waitFor",
        "retry",
        "querySelector",
        "xpath",
        "handle(",
    ] {
        assert!(!code.contains(banned), "{banned} in {code}");
    }
    assert!(
        !code.contains("Broken"),
        "a failed action is left out: {code}"
    );
}

#[tokio::test]
async fn only_the_promoted_session_s_calls_are_written() {
    let daemon = Daemon::new(App::default());
    let (a, _) = start(&daemon).await;
    let (b, _) = start(&daemon).await;
    call(
        &daemon,
        Method::AppOpen,
        json!({"session": a, "url": "http://a.test/"}),
    )
    .await
    .unwrap();
    call(
        &daemon,
        Method::AppOpen,
        json!({"session": b, "url": "http://b.test/"}),
    )
    .await
    .unwrap();
    let r = call(
        &daemon,
        Method::SessionPromote,
        json!({"session": a, "name": "a", "language": "typescript", "path": "suite/a.test.ts"}),
    )
    .await
    .unwrap();
    let code = r["code"].as_str().unwrap();
    assert!(
        code.contains("http://a.test/") && !code.contains("http://b.test/"),
        "{code}"
    );
    assert_eq!(r["path"], "suite/a.test.ts");
}

#[tokio::test]
async fn a_session_that_used_a_test_handle_cannot_be_promoted() {
    let daemon = Daemon::new(App::default());
    let (s, _) = start(&daemon).await;
    call(
        &daemon,
        Method::ActPerform,
        json!({"session": s, "intent": "tap", "locator": {"handle": "pay-button"}}),
    )
    .await
    .unwrap();
    let e = call(
        &daemon,
        Method::SessionPromote,
        json!({"session": s, "name": "pays", "language": "typescript"}),
    )
    .await
    .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::InvalidParams);
    assert!(
        e.message.contains("pay-button") && e.message.contains("role and name"),
        "{}",
        e.message
    );
}

#[tokio::test]
async fn an_empty_session_promotes_to_a_test_with_no_steps() {
    let daemon = Daemon::new(App::default());
    let (s, _) = start(&daemon).await;
    let r = call(
        &daemon,
        Method::SessionPromote,
        json!({"session": s, "name": "nothing", "language": "typescript"}),
    )
    .await
    .unwrap();
    let code = r["code"].as_str().unwrap();
    assert!(code.contains("import { promoted } from"), "{code}");
    assert!(!code.contains("await "), "{code}");
}
