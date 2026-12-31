#![allow(dead_code)]

use serde_json::{json, Value};
use spul_protocol::timeline::{Event, Run, RunOutcome, Stream};

pub fn run(id: &str, outcome: RunOutcome) -> Run {
    Run {
        id: id.into(),
        started_at: "2026-12-20T10:00:00Z".into(),
        outcome,
        nondeterminism: vec![],
        dep_hash: None,
        test: None,
        commit: None,
        platform: None,
        changed_from: None,
        client: None,
    }
}

/// Builds a run's events, numbering them from 0 with distinct times, as a
/// real run's would differ from another's.
pub struct Log {
    pub run: String,
    pub events: Vec<Event>,
    /// Offsets every `t`, so two logs never share times.
    skew: u64,
}

impl Log {
    pub fn new(run: &str, skew: u64) -> Log {
        Log {
            run: run.into(),
            events: vec![],
            skew,
        }
    }

    pub fn push(&mut self, stream: Stream, body: Value) -> &mut Log {
        let seq = self.events.len() as u64;
        self.events.push(Event {
            seq,
            t: seq * 1_000 + self.skew,
            stream,
            run: self.run.clone(),
            cause: Some(format!("{}-a{seq}", self.run)),
            origin: None,
            body,
        });
        self
    }

    pub fn action(&mut self, name: &str) -> &mut Log {
        self.push(
            Stream::Action,
            json!({"intent": "tap", "role": "button", "name": name}),
        )
    }

    pub fn tree(&mut self, name: &str) -> &mut Log {
        self.push(
            Stream::Tree,
            json!({"diff": {"from_version": 1, "to_version": 2,
                "ops": [{"op": "change", "id": "n12", "fields": {"name": name}}]}}),
        )
    }

    pub fn frame(&mut self, blob: &str) -> &mut Log {
        self.push(
            Stream::Frame,
            json!({"blob": blob, "media_type": "image/png"}),
        )
    }

    pub fn response(&mut self, request: &str, url: &str, status: u16) -> &mut Log {
        self.push(
            Stream::Network,
            json!({"phase": "response", "request": request, "method": "GET", "url": url,
                "status": status, "duration_ms": 12.5 + status as f64, "from_cache": false}),
        )
    }
}

pub fn hash(c: char) -> String {
    format!("sha256:{}", c.to_string().repeat(64))
}
