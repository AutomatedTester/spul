//! Canned, schema-valid answers for every method.
//!
//! The mock lets clients be built and tested before the real daemon exists.
//! Its replies describe a small checkout screen: a document with a Payment
//! dialog holding a Pay button.

use async_trait::async_trait;
use serde_json::{json, Value};
use spul_protocol::protocol::{Error, Method};

use crate::Dispatch;

#[derive(Debug, Default, Clone, Copy)]
pub struct Mock;

pub const SESSION: &str = "mock-session-1";
pub const RUN: &str = "mock-run-1";

fn node(id: &str, role: &str, name: &str, actions: &[&str], children: Vec<Value>) -> Value {
    json!({
        "id": id, "role": role, "name": name,
        "states": [], "actions": actions,
        "bounds": {"x": 0, "y": 0, "width": 100, "height": 32},
        "children": children
    })
}

/// The tree every mock session shows.
pub fn tree() -> Value {
    let pay = node("n2", "button", "Pay", &["press"], vec![]);
    let dialog = node("n1", "dialog", "Payment", &[], vec![pay]);
    node("n0", "document", "Checkout", &[], vec![dialog])
}

#[async_trait]
impl Dispatch for Mock {
    async fn call(&self, method: Method, _params: Value) -> Result<Value, Error> {
        Ok(match method {
            Method::SessionNew => json!({"session": SESSION, "run": RUN}),
            Method::SessionEnd | Method::SnapshotReport => json!({}),
            Method::AppOpen => json!({"version": 1}),
            Method::ActPerform => json!({
                "outcome": "pass",
                "received_by": "n2",
                "diff": {"from_version": 1, "to_version": 2, "ops": [{"op": "remove", "id": "n1"}]}
            }),
            Method::TreeGet => {
                let root = tree();
                let bytes = root.to_string().len();
                json!({"version": 1, "root": root, "bytes": bytes, "handles": []})
            }
            Method::AssertState | Method::AssertHistory => {
                json!({"outcome": "pass", "detail": "mock"})
            }
            Method::TimelineQuery => json!({
                "events": [{"seq": 0, "t": 0, "stream": "action", "run": RUN, "cause": "a1",
                            "body": {"intent": "tap", "locator": {"role": "button", "name": "Pay"}, "node": "n2"}}],
                "bytes": 0
            }),
            Method::BuildRun | Method::TestRun => {
                json!({"outcome": "pass", "run": RUN, "items": []})
            }
            Method::ClockAdvance => json!({
                "from": 0, "to": 1_000_000_000, "fired": 1,
                "wall_ms": 946_684_801_000_u64, "pending": 0
            }),
            Method::SnapshotSave | Method::SnapshotRestore => json!({
                "id": format!("sha256:{}", "cd".repeat(32)),
                "name": "empty",
                "blob": format!("sha256:{}", "ef".repeat(32)),
                "bytes": 2
            }),
            Method::TimelineDiverge => json!({
                "run": RUN, "baseline": "r0", "outcome": "same", "aligned": 1,
                "same_inputs": true, "bytes": 0
            }),
            Method::HandleRead => json!({"value": [], "bytes": 2, "handles": []}),
            Method::SessionFork => json!({
                "session": SESSION, "run": RUN, "from": {"run": "r0", "seq": 0},
                "replayed": 0, "capabilities": []
            }),
            Method::SessionPromote => json!({
                "path": "suite/mock.e2e.ts", "test": "mock", "run": RUN, "code": ""
            }),
            Method::GraphGaps => json!({"base": "0".repeat(40), "bytes": 0, "handles": []}),
            Method::AppLifecycle => json!({"version": 0, "seq": 0}),
            Method::HttpSend => json!({
                "outcome": "answered", "status": 200, "headers": {}, "seq": 0, "bytes": 0,
                "handles": []
            }),
            Method::ComponentMount => json!({
                "version": 0, "url": "http://spul.test/components/mock", "seq": 0
            }),
            Method::RequestList => json!({"requests": [], "bytes": 0, "handles": []}),
            Method::ContractCheck => json!({
                "outcome": "pass", "run": RUN, "checked": 0, "findings": [], "bytes": 0
            }),
            Method::ClockNow => json!({
                "mode": "virtual", "t": 0, "wall_ms": 946_684_800_000_u64, "pending": 0
            }),
        })
    }
}
