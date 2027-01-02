//! Records the browser sessions that another test tool opens, as they are:
//! each becomes a run in this repository's timelines.

use std::{
    net::SocketAddr,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, PoisonError,
    },
    time::Duration,
};

use spul_browser::{
    endpoint::{Endpoint, EndpointConfig, Timelines},
    server::Browsers,
};
use spul_protocol::{
    timeline::RunOutcome,
    tool::{ToolError, ToolResult},
};
use spul_timeline::{RunOptions, TimelineWriter};
use spul_world::redact::Redactor;

use crate::{now_rfc3339, redact::Redacted, Wired};

/// How long ending the sessions that are still open may take: one that is just
/// starting is waited for, as its browser cannot be stopped before.
const STOPPING: Duration = Duration::from_secs(90);

/// A WebDriver endpoint whose sessions are recorded. Finish it: a run that is
/// not finished has no verdict.
pub struct Recording {
    endpoint: Endpoint,
    runs: Arc<Mutex<Vec<Arc<dyn TimelineWriter>>>>,
}

/// What was recorded.
#[derive(Debug, Default)]
pub struct Recorded {
    /// The runs, in the order their sessions began.
    pub runs: Vec<String>,
    /// Why some of it is missing or cut short.
    pub errors: Vec<ToolError>,
    /// Why each session that could not start did not.
    pub refused: Vec<String>,
}

impl Wired {
    /// Listens on a free port of this machine for the sessions of a WebDriver
    /// client, and opens each in a browser of `browsers`.
    pub async fn record(&self, browsers: impl Into<Browsers>) -> ToolResult<Recording> {
        let runs = Arc::new(Mutex::new(Vec::new()));
        let commit = self.run_options().await.commit;
        let redactor = Redactor::of(self.world.now()?.as_ref());
        let (store, made) = (self.store.clone(), runs.clone());
        let timelines: Timelines = Arc::new(move || {
            let run = store.create_run(
                &run_id(),
                RunOptions {
                    started_at: now_rfc3339(),
                    commit: commit.clone(),
                    ..RunOptions::default()
                },
            )?;
            let run: Arc<dyn TimelineWriter> = Arc::new(Redacted::new(run, redactor.clone()));
            lock(&made).push(run.clone());
            Ok(run)
        });
        // The one who asked for the recording says when it is over.
        let config = EndpointConfig { idle_timeout: None };
        let endpoint = Endpoint::bind_with("127.0.0.1:0", browsers, timelines, config).await?;
        Ok(Recording { endpoint, runs })
    }
}

impl Recording {
    /// Where a WebDriver client opens its sessions.
    pub fn local_addr(&self) -> SocketAddr {
        self.endpoint.local_addr()
    }

    /// Ends the sessions that are still open, and gives every run `outcome`.
    pub async fn finish(self, outcome: RunOutcome) -> Recorded {
        let mut errors = Vec::new();
        let mut refused = Vec::new();
        match tokio::time::timeout(STOPPING, self.endpoint.close()).await {
            Ok(closed) => {
                errors.extend(closed.ended.into_iter().filter_map(Result::err));
                refused = closed.refused;
            }
            Err(_) => errors.push(ToolError::Internal("a session did not end".into())),
        }
        let runs = std::mem::take(&mut *lock(&self.runs));
        errors.extend(runs.iter().filter_map(|run| run.finish(outcome).err()));
        Recorded {
            runs: runs.iter().map(|run| run.run().to_owned()).collect(),
            errors,
            refused,
        }
    }
}

fn lock<T>(what: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A run id no other process on this repository gives.
fn run_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let at = at.map_or(0, |d| d.as_nanos() as u64);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("webdriver-{at:x}p{:x}-{n}", std::process::id())
}
