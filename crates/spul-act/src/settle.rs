//! Settling: waiting for the probe's idle signal, never for a timer.

use std::{sync::Mutex, time::Duration};

use spul_protocol::protocol::{
    Error, ErrorKind, LogLevel, Method, NextCall, ProbeMessage, BUSY_CLOCK, BUSY_LIFECYCLE,
};

use spul_timeline::TimelineWriter;
use tokio::time::Instant;

use crate::{ActResult, App};

/// Which idle signal ends the wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettleFrom {
    /// After `inputs` committing inputs (presses, key presses, wheel
    /// turns). The probe marks each one with a `busy` whose only reason is
    /// `input`, so an `idle` before the last mark was sent before the last
    /// input landed and is ignored.
    Input { inputs: usize },
    /// After a page load. A fresh probe starts busy with `load`; the first
    /// `idle` after that ends the wait, and signals from before it (the
    /// last page's) are ignored.
    Load,
    /// After `clock.advance`. The clock probe marks every advance with a
    /// `busy` whose only reason is `clock` before it runs anything, so the
    /// first `idle` after that mark ends the wait.
    Clock,
    /// After a lifecycle event. Its mark is a `busy` whose only reason is
    /// `lifecycle`, or the `load` of a page that is shown in place of the one
    /// there was.
    Lifecycle,
}

/// What the app reported while it settled.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Settled {
    /// The tree version the probe reported with its idle signal.
    pub version: u64,
    /// Log lines the probe sent on the way.
    pub logs: Vec<(LogLevel, String)>,
    /// Whether a new page loaded after the last mark: its probe started
    /// afresh, so its tree has nothing to do with the last one's ids.
    pub navigated: bool,
    /// The documents that sent the marks counted, in order: the page each
    /// input landed on. Empty if the app cannot tell.
    pub marked_by: Vec<String>,
    /// Time sources the clock probe reported it could not take over, as
    /// `(api, detail)`, for the caller to record (see
    /// [`record_escapes`](crate::record_escapes)).
    pub escaped: Vec<(String, Option<String>)>,
    /// When the page's next soon timer falls due, a `Date.now` value: see
    /// [`Soon`](crate::Soon).
    pub soon_due_ms: Option<f64>,
}

impl Settled {
    /// Takes in how the app settled again, after the clock moved. The marks
    /// counted stay those of the input.
    pub(crate) fn follow(&mut self, next: Settled) {
        self.version = next.version;
        self.logs.extend(next.logs);
        self.navigated |= next.navigated;
        self.escaped.extend(next.escaped);
        self.soon_due_ms = next.soon_due_ms;
    }
}

/// Reads probe messages until the app is idle. If it is still busy at the
/// ceiling, fails with `not_idle` naming what was pending.
///
/// The wait ends by dropping the `next_probe_message_from` future at the
/// ceiling, so the app must not lose a message when that
/// future is dropped (a `tokio::sync::mpsc` receiver is safe).
pub async fn settle(app: &dyn App, from: SettleFrom, ceiling: Duration) -> ActResult<Settled> {
    let mut escaped = Vec::new();
    let mut settled = settle_with(app, from, ceiling, None, None, &mut |unsure| {
        if let Unsure::Clock(api, detail) = unsure {
            escaped.push((api, detail));
        }
        Ok(())
    })
    .await?;
    settled.escaped = escaped;
    Ok(settled)
}

/// Like [`settle`], but records each time source the clock probe reports
/// escaping as it arrives, so none is lost when the app never settles
/// (the probe reports each kind only once). `Settled::escaped` is empty.
/// Declares a framework whose hydration the probe cannot follow as well.
pub async fn settle_recording(
    app: &dyn App,
    from: SettleFrom,
    ceiling: Duration,
    timeline: &dyn TimelineWriter,
) -> ActResult<Settled> {
    settle_or_soon(app, from, ceiling, timeline, None, None).await
}

/// Like [`settle_recording`], but also ends once the page waits for its
/// hydration alone and a soon timer that falls due `within` these times,
/// after the first and up to the second: that timer may be what the
/// hydration waits for. Each time the clock moves for a page on its way, by
/// `moves`, the ceiling counts from there.
pub(crate) async fn settle_or_soon(
    app: &dyn App,
    from: SettleFrom,
    ceiling: Duration,
    timeline: &dyn TimelineWriter,
    within: Option<(f64, f64)>,
    moves: Option<&Moves>,
) -> ActResult<Settled> {
    settle_with(
        app,
        from,
        ceiling,
        within,
        moves,
        &mut |unsure| match unsure {
            Unsure::Clock(api, detail) => crate::record_escapes(timeline, &[(api, detail)]),
            Unsure::Hydration(framework) => {
                Ok(timeline.declare_nondeterminism(&format!("hydration: {framework}"))?)
            }
        },
    )
    .await
}

/// How long the clock can go on moving for one page on its way, on real time.
/// A timer that is due again and again takes a while to get past.
const MOVES_CEILING: Duration = Duration::from_secs(60);

/// When the clock last moved for a page on its way, if it did.
#[derive(Debug, Default)]
pub(crate) struct Moves(Mutex<Option<Instant>>);

impl Moves {
    pub(crate) fn note(&self) {
        *self.0.lock().expect("moves lock") = Some(Instant::now());
    }

    fn last(&self) -> Option<Instant> {
        *self.0.lock().expect("moves lock")
    }
}

/// What the probe could not follow in the page, so that runs may differ.
enum Unsure {
    /// A time source it could not take over, and more on it.
    Clock(String, Option<String>),
    /// When this framework has hydrated the page.
    Hydration(String),
}

async fn settle_with(
    app: &dyn App,
    from: SettleFrom,
    ceiling: Duration,
    within: Option<(f64, f64)>,
    moves: Option<&Moves>,
    on_unsure: &mut (dyn FnMut(Unsure) -> ActResult<()> + Send),
) -> ActResult<Settled> {
    let began = Instant::now();
    let mut deadline = began + ceiling;
    // Marks still to see before an idle counts: the inputs sent, or the
    // new page's load.
    let mut marks_left = match from {
        SettleFrom::Input { inputs } => inputs,
        SettleFrom::Load | SettleFrom::Clock | SettleFrom::Lifecycle => 1,
    };
    let mut pending: Vec<String> = Vec::new();
    let mut logs = Vec::new();
    let mut navigated = false;
    let mut marked_by = Vec::new();
    let mut seen = 0;
    loop {
        let (document, message) =
            match tokio::time::timeout_at(deadline, app.next_probe_message_from()).await {
                Ok(message) => message?,
                Err(_) => {
                    // No earlier than it was, and never past the other ceiling.
                    let moved = moves.and_then(Moves::last).map(|at| at + ceiling);
                    let later = moved.map(|at| at.min(began + MOVES_CEILING));
                    match later.filter(|at| *at > deadline) {
                        Some(later) => deadline = later,
                        None => return Err(not_idle(deadline - began, &pending)),
                    }
                    continue;
                }
            };
        match message {
            ProbeMessage::Busy {
                reasons,
                soon_due_ms,
            } => {
                let marks = match from {
                    SettleFrom::Input { .. } => reasons.len() == 1 && reasons[0] == INPUT,
                    SettleFrom::Load => reasons.iter().any(|r| r == LOAD),
                    SettleFrom::Clock => reasons.len() == 1 && reasons[0] == BUSY_CLOCK,
                    SettleFrom::Lifecycle => {
                        reasons.iter().any(|r| r == LOAD)
                            || (reasons.len() == 1 && reasons[0] == BUSY_LIFECYCLE)
                    }
                };
                if marks {
                    if marks_left > 0 {
                        marked_by.extend(document);
                    }
                    marks_left = marks_left.saturating_sub(1);
                }
                if marks_left == 0 && reasons.iter().any(|r| r == LOAD) {
                    navigated = true;
                }
                let soon = soon_due_ms.zip(within);
                let soon = soon.is_some_and(|(due, (after, by))| due > after && due <= by);
                if marks_left == 0 && soon && reasons.iter().all(|r| is_hydration(r)) {
                    return Ok(Settled {
                        version: seen,
                        logs,
                        navigated,
                        marked_by,
                        escaped: Vec::new(),
                        soon_due_ms,
                    });
                }
                pending = reasons;
            }
            ProbeMessage::Idle {
                version,
                soon_due_ms,
            } if marks_left == 0 => {
                return Ok(Settled {
                    version,
                    logs,
                    navigated,
                    marked_by,
                    escaped: Vec::new(),
                    soon_due_ms,
                });
            }
            ProbeMessage::Idle { .. } => pending.clear(),
            ProbeMessage::Log { level, text } => logs.push((level, text)),
            ProbeMessage::ClockEscaped { api, detail } => on_unsure(Unsure::Clock(api, detail))?,
            ProbeMessage::HydrationUnknown { framework, detail } => {
                let why = detail.map(|d| format!(": {d}")).unwrap_or_default();
                logs.push((
                    LogLevel::Warn,
                    format!("cannot tell when {framework} has hydrated the page{why}"),
                ));
                on_unsure(Unsure::Hydration(framework))?;
            }
            ProbeMessage::TreeDiff { diff } => seen = diff.to_version,
            ProbeMessage::Version { version } => seen = version,
        }
    }
}

/// The probe's mark for an input it saw: a busy with this as its only
/// reason.
const INPUT: &str = "input";

/// The busy reason a fresh probe starts with, until the page's load event.
const LOAD: &str = "load";

/// Whether a busy reason is markup, the page's or a frame's, that its
/// framework has yet to make live.
fn is_hydration(reason: &str) -> bool {
    reason.trim_start_matches("frame ") == "hydration"
}

/// The error for an app that never went idle.
fn not_idle(ceiling: Duration, pending: &[String]) -> Error {
    let what = if pending.is_empty() {
        "no signal from the probe".to_string()
    } else {
        format!("still pending: {}", pending.join(", "))
    };
    Error::new(
        ErrorKind::NotIdle,
        format!("not idle after {}ms: {what}", ceiling.as_millis()),
    )
    .with_next(vec![NextCall {
        method: Method::TreeGet,
        params: None,
        why: None,
    }])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{page, FakePage};

    fn page_saying(messages: Vec<ProbeMessage>) -> FakePage {
        let p = FakePage::new(page(vec![]));
        p.state.lock().unwrap().messages.extend(messages);
        p
    }

    fn busy(reasons: &[&str]) -> ProbeMessage {
        ProbeMessage::Busy {
            reasons: reasons.iter().map(|r| r.to_string()).collect(),
            soon_due_ms: None,
        }
    }

    const SHORT: Duration = Duration::from_millis(50);

    #[tokio::test]
    async fn after_input_it_ends_on_idle_following_the_input_busy() {
        let p = page_saying(vec![
            busy(&["input"]),
            busy(&["fetch GET /api/orders"]),
            ProbeMessage::Idle {
                version: 7,
                soon_due_ms: None,
            },
        ]);
        let s = settle(&p, SettleFrom::Input { inputs: 1 }, SHORT)
            .await
            .unwrap();
        assert_eq!(s.version, 7);
    }

    #[tokio::test]
    async fn a_load_after_the_input_says_the_page_was_replaced() {
        let p = page_saying(vec![
            busy(&["load"]), // the last navigation's, before this input
            ProbeMessage::Idle {
                version: 3,
                soon_due_ms: None,
            },
            busy(&["input"]),
            ProbeMessage::Idle {
                version: 3,
                soon_due_ms: None,
            },
        ]);
        let s = settle(&p, SettleFrom::Input { inputs: 1 }, SHORT)
            .await
            .unwrap();
        assert!(!s.navigated);

        let p = page_saying(vec![
            busy(&["input"]),
            busy(&["navigation"]),
            busy(&["load"]),
            ProbeMessage::Idle {
                version: 1,
                soon_due_ms: None,
            },
        ]);
        let s = settle(&p, SettleFrom::Input { inputs: 1 }, SHORT)
            .await
            .unwrap();
        assert!(s.navigated);
    }

    #[tokio::test]
    async fn an_idle_from_before_the_input_is_ignored() {
        let p = page_saying(vec![
            ProbeMessage::Idle {
                version: 3,
                soon_due_ms: None,
            },
            busy(&["input"]),
            ProbeMessage::Idle {
                version: 4,
                soon_due_ms: None,
            },
        ]);
        let s = settle(&p, SettleFrom::Input { inputs: 1 }, SHORT)
            .await
            .unwrap();
        assert_eq!(s.version, 4);
    }

    #[tokio::test]
    async fn it_waits_for_the_idle_after_the_last_of_several_inputs() {
        // Typing "42": a frame passed between the two keys.
        let p = page_saying(vec![
            busy(&["input"]),
            ProbeMessage::Idle {
                version: 2,
                soon_due_ms: None,
            },
            busy(&["input"]),
            ProbeMessage::Idle {
                version: 3,
                soon_due_ms: None,
            },
        ]);
        let s = settle(&p, SettleFrom::Input { inputs: 2 }, SHORT)
            .await
            .unwrap();
        assert_eq!(s.version, 3);
        assert!(p.state.lock().unwrap().messages.is_empty());
    }

    #[tokio::test]
    async fn a_busy_that_merely_includes_input_is_not_an_input_mark() {
        let p = page_saying(vec![
            busy(&["key pressed", "input"]),
            ProbeMessage::Idle {
                version: 2,
                soon_due_ms: None,
            },
            busy(&["input"]),
            ProbeMessage::Idle {
                version: 3,
                soon_due_ms: None,
            },
        ]);
        let s = settle(&p, SettleFrom::Input { inputs: 1 }, SHORT)
            .await
            .unwrap();
        assert_eq!(s.version, 3);
    }

    #[tokio::test]
    async fn after_a_load_the_first_idle_ends_the_wait() {
        let p = page_saying(vec![
            busy(&["load"]),
            ProbeMessage::Idle {
                version: 1,
                soon_due_ms: None,
            },
        ]);
        let s = settle(&p, SettleFrom::Load, SHORT).await.unwrap();
        assert_eq!(s.version, 1);
    }

    #[tokio::test]
    async fn after_a_lifecycle_event_its_mark_or_a_new_page_ends_the_wait() {
        let idle = |version| ProbeMessage::Idle {
            version,
            soon_due_ms: None,
        };
        // The page that is there was told, after work of its own.
        let p = page_saying(vec![
            busy(&["timer"]),
            idle(3),
            busy(&["lifecycle"]),
            busy(&["fetch GET /api/basket"]),
            idle(4),
        ]);
        let s = settle(&p, SettleFrom::Lifecycle, SHORT).await.unwrap();
        assert_eq!((s.version, s.navigated), (4, false));

        // Another came in its place.
        let p = page_saying(vec![idle(3), busy(&["load"]), idle(1)]);
        let s = settle(&p, SettleFrom::Lifecycle, SHORT).await.unwrap();
        assert_eq!((s.version, s.navigated), (1, true));
    }

    #[tokio::test]
    async fn after_a_load_signals_left_over_from_the_last_page_are_ignored() {
        // The old page went busy and idle again after the last settle; the
        // new page's probe starts busy with "load".
        let p = page_saying(vec![
            busy(&["timer"]),
            ProbeMessage::Idle {
                version: 9,
                soon_due_ms: None,
            },
            busy(&["load", "fetch GET /app.js"]),
            ProbeMessage::Idle {
                version: 1,
                soon_due_ms: None,
            },
        ]);
        let s = settle(&p, SettleFrom::Load, SHORT).await.unwrap();
        assert_eq!(s.version, 1);
    }

    #[tokio::test]
    async fn after_a_load_an_idle_without_the_new_page_is_not_idle() {
        let p = page_saying(vec![ProbeMessage::Idle {
            version: 9,
            soon_due_ms: None,
        }]);
        let err = settle(&p, SettleFrom::Load, SHORT).await.unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotIdle);
    }

    #[tokio::test]
    async fn after_an_advance_it_ends_on_the_idle_following_the_clock_mark() {
        let p = page_saying(vec![
            ProbeMessage::Idle {
                version: 3,
                soon_due_ms: None,
            },
            busy(&["clock"]),
            busy(&["fetch GET /api/runs"]),
            ProbeMessage::Idle {
                version: 4,
                soon_due_ms: None,
            },
        ]);
        let s = settle(&p, SettleFrom::Clock, SHORT).await.unwrap();
        assert_eq!(s.version, 4);
    }

    #[tokio::test]
    async fn a_busy_that_merely_includes_clock_is_not_the_advance_mark() {
        let p = page_saying(vec![
            busy(&["fetch GET /a", "clock"]),
            ProbeMessage::Idle {
                version: 3,
                soon_due_ms: None,
            },
        ]);
        let err = settle(&p, SettleFrom::Clock, SHORT).await.unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotIdle);
    }

    #[tokio::test]
    async fn a_due_now_timer_still_in_flight_is_not_the_advance_mark() {
        // The page's own timer signalled just before the advance; its busy
        // ["timer"] and idle arrive first and must not end the settle.
        let p = page_saying(vec![
            busy(&["timer"]),
            ProbeMessage::Idle {
                version: 3,
                soon_due_ms: None,
            },
        ]);
        let err = settle(&p, SettleFrom::Clock, SHORT).await.unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotIdle);
    }

    #[tokio::test]
    async fn escaped_time_sources_on_the_way_are_kept() {
        let p = page_saying(vec![
            busy(&["input"]),
            ProbeMessage::ClockEscaped {
                api: "Worker".into(),
                detail: Some("/w.js".into()),
            },
            ProbeMessage::Idle {
                version: 2,
                soon_due_ms: None,
            },
        ]);
        let s = settle(&p, SettleFrom::Input { inputs: 1 }, SHORT)
            .await
            .unwrap();
        assert_eq!(
            s.escaped,
            vec![("Worker".to_string(), Some("/w.js".to_string()))]
        );
    }

    #[tokio::test]
    async fn hydration_it_cannot_follow_is_logged_and_declared() {
        let p = page_saying(vec![
            busy(&["load"]),
            ProbeMessage::HydrationUnknown {
                framework: "solid".into(),
                detail: None,
            },
            ProbeMessage::Idle {
                version: 2,
                soon_due_ms: None,
            },
        ]);
        let t = crate::fake::FakeTimeline::default();
        let s = settle_recording(&p, SettleFrom::Load, SHORT, &t).await;
        let logs = s.unwrap().logs;
        assert!(logs[0].1.contains("solid"), "{logs:?}");
        assert_eq!(t.declared(), ["hydration: solid"]);
    }

    #[tokio::test]
    async fn logs_on_the_way_are_kept() {
        let p = page_saying(vec![
            busy(&["input"]),
            ProbeMessage::Log {
                level: LogLevel::Warn,
                text: "slow".into(),
            },
            ProbeMessage::Idle {
                version: 2,
                soon_due_ms: None,
            },
        ]);
        let s = settle(&p, SettleFrom::Input { inputs: 1 }, SHORT)
            .await
            .unwrap();
        assert_eq!(s.logs, vec![(LogLevel::Warn, "slow".to_string())]);
    }

    #[tokio::test]
    async fn still_busy_at_the_ceiling_is_not_idle_naming_what_is_pending() {
        let p = page_saying(vec![
            busy(&["input"]),
            busy(&["fetch GET /api/orders", "timer 300ms"]),
        ]);
        let err = settle(&p, SettleFrom::Input { inputs: 1 }, SHORT)
            .await
            .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotIdle);
        assert!(
            err.message.contains("fetch GET /api/orders"),
            "{}",
            err.message
        );
        assert!(err.message.contains("timer 300ms"), "{}", err.message);
        assert!(err.message.contains("50ms"), "{}", err.message);
        assert_eq!(err.data.next[0].method, Method::TreeGet);
    }

    #[tokio::test]
    async fn a_silent_probe_is_not_idle_and_says_so() {
        let p = page_saying(vec![]);
        let err = settle(&p, SettleFrom::Input { inputs: 1 }, SHORT)
            .await
            .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotIdle);
        assert!(err.message.contains("no signal"), "{}", err.message);
    }

    #[tokio::test]
    async fn the_ceiling_counts_from_when_the_clock_last_moved_for_the_page() {
        let (p, t) = (page_saying(vec![]), crate::fake::FakeTimeline::default());
        let (moves, ceiling) = (Moves::default(), Duration::from_secs(1));
        let settled = || async {
            let began = Instant::now();
            let moves = Some(&moves);
            let settling = settle_or_soon(&p, SettleFrom::Load, ceiling, &t, None, moves);
            assert_eq!(settling.await.unwrap_err().data.kind, ErrorKind::NotIdle);
            began.elapsed()
        };
        let moving = async {
            tokio::time::sleep(ceiling / 2).await;
            moves.note();
        };
        let (took, ()) = tokio::join!(settled(), moving);
        assert!(took >= ceiling * 3 / 2, "{took:?}");
        // A move from before this wait changes nothing.
        let took = settled().await;
        assert!(took < ceiling * 3 / 2, "{took:?}");
    }
}
