//! Notes how long each protocol call takes and what it asks of the browser,
//! when `SPUL_TIMINGS_FILE` names a file ([`spul_build::timing`]).
//! Every daemon Spul serves goes through [`timed`].

use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use async_trait::async_trait;
use serde_json::{json, Value};
use spul_browser::counts::{browser_starts, caught_redirects, round_trips};
use spul_build::timing;
use spul_daemon::Dispatch;
use spul_protocol::protocol::{Error, Method};

struct Timed(Arc<dyn Dispatch>);

/// `dispatch`, noting each call when a timings file is asked for.
pub fn timed(dispatch: Arc<dyn Dispatch>) -> Arc<dyn Dispatch> {
    if timing::file().is_some() {
        Arc::new(Timed(dispatch))
    } else {
        dispatch
    }
}

#[async_trait]
impl Dispatch for Timed {
    async fn call(&self, method: Method, params: Value) -> Result<Value, Error> {
        let mut running = Running {
            method,
            at: SystemTime::now(),
            start: Instant::now(),
            before: (round_trips(), browser_starts()),
            answered: false,
        };
        let reply = self.0.call(method, params).await;
        running.answered = true;
        reply
    }
}

/// A call being timed. It is noted when this is dropped, so one whose client
/// left before the answer is there too.
struct Running {
    method: Method,
    at: SystemTime,
    start: Instant,
    /// Round trips and browser starts when it began.
    before: (u64, u64),
    answered: bool,
}

impl Drop for Running {
    fn drop(&mut self) {
        let (trips, starts) = self.before;
        let mut what = json!({
            "call": self.method.as_str(),
            "round_trips": [trips, round_trips()],
            "browser_starts": [starts, browser_starts()],
        });
        if !self.answered {
            what["unanswered"] = json!(true);
        }
        timing::note(self.at, self.start.elapsed(), what);
    }
}

/// Notes what this process asked of browsers in all, once an engine has shut
/// down: ending sessions and closing browsers happens after the last call.
pub(crate) fn note_end() {
    timing::note(
        SystemTime::now(),
        Duration::ZERO,
        json!({
            "end": true,
            "round_trips": [0, round_trips()],
            "browser_starts": [0, browser_starts()],
            "caught_redirects": [0, caught_redirects()],
        }),
    );
}
