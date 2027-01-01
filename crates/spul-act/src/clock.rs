//! The virtual clock: the daemon's side of the clock probe
//! (`probe/web/src/clock.ts`, contract in `spec/probe.md`).
//!
//! Under `clock.mode = "virtual"` time in the page moves only when
//! [`VirtualClock::advance`] moves it. The probe runs what fell due and
//! marks the page busy with `clock` first; the advance then settles on the
//! idle after that mark, as an action does after its input, and records a
//! `clock` event. Positions are `Date.now` values (`wall_ms`) in the probe,
//! and nanoseconds since the clock's start on the run clock (`t`, the space
//! of `Event::t`).
//!
//! Every document has a clock probe of its own. An advance moves the
//! frames' clocks first, in document order, then the top-level
//! document's, whose `clock` mark the settle waits on; `fired` and
//! `pending` count every document's timers, and the next timer may be a
//! frame's.
//!
//! Whatever else waits for the page to settle goes through [`Soon`], which
//! also runs the page's timers that fall due soon and moves the clock there.

use std::{
    future::Future,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    time::Duration,
};

use serde_json::{json, Value};
use spul_protocol::{
    protocol::{
        ClockAdvanceParams, ClockAdvanceResult, ClockState, ClockTarget, Error, ErrorKind,
        LogLevel, ProbeClockConfig, ProbeClockState, ProbeMessage,
    },
    timeline::{AdvanceReason, ClockBody, ClockMode, Stream},
    tool::{ToolError, ToolResult},
};
use spul_timeline::TimelineWriter;

use crate::{
    settle::{settle_or_soon, Moves},
    ActResult, App, SettleFrom, Settled,
};

/// One session's virtual clock: where it started, where it is, and the
/// seed for random numbers.
#[derive(Debug)]
pub struct VirtualClock {
    start_ms: f64,
    seed: u32,
    /// The world's `clock.soon_ms`.
    soon_ms: u32,
    now_ms: Mutex<f64>,
    /// Held for a whole advance, so two never overlap.
    moving: tokio::sync::Mutex<()>,
    /// Whether a new document would start at an earlier time than this: the
    /// clock moved while the browser could not be told.
    behind: AtomicBool,
    /// When it last moved for a page on its way.
    moves: Moves,
}

/// Something else that runs on the page's clock, such as the services
/// behind it: an advance moves them together.
#[async_trait::async_trait]
pub trait Beside: Send + Sync {
    /// Waits until it has settled where the clock stands.
    async fn settle(&self) -> ActResult<()>;
    /// How many timers it has pending, and when the next is due (a
    /// `Date.now` value).
    async fn timers(&self) -> ActResult<(u64, Option<f64>)>;
    /// Moves to `to_ms`, runs what is due there and settles. Gives how many
    /// timers ran. The clock already reads `to_ms`; the page has yet to
    /// hear it.
    async fn step_to(&self, to_ms: f64) -> ActResult<u64>;
    /// Ends once the page is on its way to another that waits for a timer of
    /// this, due by `by_ms`, and gives when that is due. Nothing can be asked
    /// of the page then: Chrome runs no script in a tab until its next page
    /// is there. Dropped, it changes nothing.
    async fn next_page_due(&self, _by_ms: f64) -> ActResult<f64> {
        std::future::pending().await
    }
    /// Like [`step_to`](Self::step_to), while the page cannot hear of it:
    /// what this answers reaches the browser at once.
    async fn step_ahead(&self, to_ms: f64) -> ActResult<u64> {
        self.step_to(to_ms).await
    }
}

/// Where new documents get their clock from.
#[async_trait::async_trait]
pub trait NewDocuments: Send + Sync {
    /// Starts each document that loads from now on with `config`.
    async fn start_with(&self, config: &ProbeClockConfig) -> ActResult<()>;
}

/// How whatever waits for a page to settle runs the page's soon timers
/// ("Due soon" in `spec/probe.md`): once the page is idle it moves the
/// clock to the next one, waits on, and has settled when none is left that
/// falls due by [`SOON_LIMIT_MS`] after the wait began.
pub struct Soon<'a> {
    pub clock: &'a VirtualClock,
    pub beside: Option<&'a dyn Beside>,
    pub documents: &'a dyn NewDocuments,
}

/// How far past where it began a wait moves the clock, at most, in ms. A
/// page whose answers set new timers cannot keep it going.
const SOON_LIMIT_MS: f64 = 1000.0;

/// How far a wait moves the clock, at most, for the page's next page to come,
/// in ms. Most services have given up on what they try again by then.
const NEXT_PAGE_LIMIT_MS: f64 = 60_000.0;

/// How long an advance beside something else may take, on real time, and
/// how many timers it stops at, at most. A stop costs a few of the page's
/// real frames, about 50 ms, so an animation at 60 frames a second advances
/// some 40 s of its clock in this time.
const BESIDE_CEILING: Duration = Duration::from_secs(300);
const MAX_STEPS: usize = 100_000;

/// The latest time `Date` can hold, in ms.
const MAX_WALL_MS: f64 = 8.64e15;

impl VirtualClock {
    /// A clock at `start_ms` (a `Date.now` value; see [`wall_ms`]).
    pub fn new(start_ms: f64, seed: u32) -> Self {
        VirtualClock {
            start_ms,
            seed,
            soon_ms: 0,
            now_ms: Mutex::new(start_ms),
            moving: tokio::sync::Mutex::new(()),
            behind: AtomicBool::new(false),
            moves: Moves::default(),
        }
    }

    /// The same clock, on which a timer is soon that falls due at most
    /// `soon_ms` after it was set. Without this none is.
    pub fn with_soon_ms(self, soon_ms: u32) -> Self {
        VirtualClock { soon_ms, ..self }
    }

    /// The clock's position, a `Date.now` value.
    pub fn now_ms(&self) -> f64 {
        *self.now_ms.lock().expect("clock lock")
    }

    /// Whether the clock moved for a page on its way since new documents were
    /// last told where to start. The next page that opens is put right then.
    pub fn is_ahead(&self) -> bool {
        self.behind.load(Ordering::SeqCst)
    }

    /// What the clock probe's preload starts each new document from. The
    /// daemon writes it into the preload function and replaces that
    /// script whenever the clock moves.
    pub fn probe_config(&self) -> ProbeClockConfig {
        self.probe_config_at(self.now_ms())
    }

    fn probe_config_at(&self, now_ms: f64) -> ProbeClockConfig {
        ProbeClockConfig {
            now_ms,
            seed: self.seed,
            soon_ms: Some(self.soon_ms),
        }
    }

    /// The run's first clock event, for a clock that starts at `wall`.
    pub fn start_body(&self, wall: &str) -> ClockBody {
        ClockBody::Start {
            mode: ClockMode::Virtual,
            wall: wall.to_owned(),
            seed: Some(self.seed),
        }
    }

    /// Reads the page's clock: `clock.now`.
    pub async fn now(&self, app: &dyn App) -> ActResult<ClockState> {
        self.now_beside(app, None).await
    }

    /// Like [`now`](Self::now), with the timers of what runs beside the
    /// page.
    pub async fn now_beside(
        &self,
        app: &dyn App,
        beside: Option<&dyn Beside>,
    ) -> ActResult<ClockState> {
        let mut state = clock_now(app).await?;
        if let Some(beside) = beside {
            let (pending, due) = beside.timers().await?;
            state.pending += pending;
            state.next_due_ms = earliest(state.next_due_ms, due);
        }
        Ok(ClockState {
            mode: ClockMode::Virtual,
            t: self.run_ns(state.now_ms)?,
            wall_ms: state.now_ms,
            pending: state.pending,
            next_due: state.next_due_ms.map(|d| self.run_ns(d)).transpose()?,
        })
    }

    /// Moves the clock by `ms`, or to the next due timer (staying put when
    /// none is pending): the probe runs everything due on the way, then
    /// this settles on the idle after the probe's mark and records the
    /// move. An app still busy at `ceiling` fails with `not_idle`, but the
    /// clock has moved all the same: callers replace the clock probe's
    /// preload from [`probe_config`](Self::probe_config) after every
    /// advance, whatever it returned.
    ///
    /// The probe marks an advance with a busy whose only reason is
    /// `clock`, which nothing else sends, so a due-now timer's signals
    /// cannot end the settle early. Signals already queued are read and
    /// set aside first, recording any escaped time sources among them.
    ///
    /// A document that loads during the advance starts from the preload
    /// registered before it, at the old position: see
    /// [`advance_beside`](Self::advance_beside) for one that does not.
    pub async fn advance(
        &self,
        app: &dyn App,
        timeline: &dyn TimelineWriter,
        params: &ClockAdvanceParams,
        ceiling: Duration,
    ) -> ActResult<ClockAdvanceResult> {
        self.advance_beside(app, timeline, params, ceiling, None, None)
            .await
    }

    /// Like [`advance`](Self::advance), moving `beside` with the page. The
    /// two stop at every timer either has due on the way and settle there,
    /// so what one's timer starts in the other happens when it was due.
    /// A new document starts from what `documents` was given last: where the
    /// clock stops next, which is the end of the advance with nothing beside.
    pub async fn advance_beside(
        &self,
        app: &dyn App,
        timeline: &dyn TimelineWriter,
        params: &ClockAdvanceParams,
        ceiling: Duration,
        beside: Option<&dyn Beside>,
        documents: Option<&dyn NewDocuments>,
    ) -> ActResult<ClockAdvanceResult> {
        let _moving = self.moving.lock().await;
        if let Some(beside) = beside {
            // The next timer is the one that is next once it settled.
            beside.settle().await?;
        }
        let from_ms = self.now_ms();
        let (to_ms, reason) = match (params.ms, params.to) {
            (Some(ms), None) if ms.is_finite() && ms >= 0.0 => {
                (from_ms + ms, AdvanceReason::Duration)
            }
            (None, Some(ClockTarget::NextTimer)) => {
                let state = clock_now(app).await?;
                let mut due = state.next_due_ms;
                if let Some(beside) = beside {
                    due = earliest(due, beside.timers().await?.1);
                }
                (
                    due.map_or(from_ms, |d| d.max(from_ms)),
                    AdvanceReason::NextTimer,
                )
            }
            _ => {
                return Err(Error::new(
                    ErrorKind::InvalidParams,
                    "clock.advance takes exactly one of ms (a duration of 0 or more) and to",
                ))
            }
        };
        if to_ms > MAX_WALL_MS {
            return Err(Error::new(
                ErrorKind::InvalidParams,
                format!("cannot move the clock to {to_ms}: past the latest time Date can hold"),
            ));
        }
        let from = self.run_ns(from_ms)?;
        self.run_ns(to_ms)?;
        drain(app, timeline).await?;
        let mut moved = Moved::default();
        let along = Along {
            beside,
            documents,
            limit: None,
        };
        let ran = self.move_to(app, timeline, to_ms, ceiling, along, &mut moved);
        let state = match ran.await {
            Err(e) if !moved.at_all => return Err(e),
            state => state,
        };
        let Moved {
            lost,
            settled,
            fired,
            ..
        } = moved;
        let to = self.run_ns(self.now_ms())?;
        // The clock moved whether or not the app then settled.
        let cause = record_move(timeline, None, (from, to), reason, fired, lost)?;
        for (level, text) in settled.logs {
            timeline.append(
                Stream::Log,
                Some(&cause),
                json!({"level": level, "text": text}),
            )?;
        }
        let state = state?;
        Ok(ClockAdvanceResult {
            from,
            to,
            fired,
            wall_ms: state.now_ms,
            pending: state.pending,
            next_due: state.next_due_ms.map(|d| self.run_ns(d)).transpose()?,
        })
    }

    /// Moves to `to_ms`, stopping at each timer on the way when something
    /// runs beside the page. `moved` says how far it got, whatever it
    /// returns.
    async fn move_to(
        &self,
        app: &dyn App,
        timeline: &dyn TimelineWriter,
        to_ms: f64,
        ceiling: Duration,
        along: Along<'_>,
        moved: &mut Moved,
    ) -> ActResult<ProbeClockState> {
        let Along {
            beside,
            documents,
            limit,
        } = along;
        let begun = std::time::Instant::now();
        let mut steps = 0;
        loop {
            // A page on its way may have taken the clock further.
            let to_ms = to_ms.max(self.now_ms());
            let mut stop = to_ms;
            if let Some(beside) = beside {
                let page = clock_now(app).await?.next_due_ms;
                if let Some(due) = earliest(page, beside.timers().await?.1) {
                    stop = due.clamp(self.now_ms(), to_ms);
                }
            }
            if let Some(documents) = documents {
                // Before anything runs at `stop`: it may open another page.
                documents.start_with(&self.probe_config_at(stop)).await?;
                self.behind.store(false, Ordering::SeqCst);
            }
            if let Some(beside) = beside {
                // What it does happens at `stop`.
                *self.now_ms.lock().expect("clock lock") = stop;
                moved.at_all = true;
                moved.fired += beside.step_to(stop).await?;
            }
            let command = json!({"type": "clock.advance", "to_ms": stop});
            let (frames, gone) = frame_clocks(app, &command).await?;
            let mut state = combine(probe_clock(app, command).await?, &frames);
            *self.now_ms.lock().expect("clock lock") = stop;
            moved.at_all = true;
            moved.lost.extend(gone);
            moved.fired += state.fired;
            let within = limit.map(|limit| (stop, limit));
            let from = SettleFrom::Clock;
            let settling = settle_or_soon(app, from, ceiling, timeline, within, Some(&self.moves));
            let settled = self.following(beside, moved, settling).await?;
            let came = settled.navigated;
            moved.settled.follow(settled);
            if self.now_ms() > stop {
                self.catch_up(app, timeline, ceiling, along, came, moved)
                    .await?;
                stop = self.now_ms();
                state.now_ms = stop;
            }
            let Some(beside) = beside else {
                return Ok(state);
            };
            beside.settle().await?;
            let page = clock_now(app).await?;
            let (pending, due) = beside.timers().await?;
            state.pending = page.pending + pending;
            state.next_due_ms = earliest(page.next_due_ms, due);
            if stop >= to_ms && state.next_due_ms.map_or(true, |d| d > to_ms) {
                return Ok(state);
            }
            steps += 1;
            if steps >= MAX_STEPS || begun.elapsed() > BESIDE_CEILING {
                return Err(Error::new(
                    ErrorKind::NotIdle,
                    format!(
                        "clock.advance took {steps} of the timers on its way in {:?} and is not \
                         there: advance less at a time",
                        begun.elapsed()
                    ),
                ));
            }
        }
    }

    /// Waits for `work`, which waits for the page, and moves the clock while
    /// that is on its way to another that waits for what runs beside it. The
    /// next page may have loaded at the time before: see
    /// [`catch_up`](Self::catch_up). The caller holds `moving`, or moves
    /// nothing else meanwhile.
    async fn following<T>(
        &self,
        beside: Option<&dyn Beside>,
        moved: &mut Moved,
        work: impl Future<Output = ActResult<T>>,
    ) -> ActResult<T> {
        let Some(beside) = beside else {
            return work.await;
        };
        let limit = self.now_ms() + NEXT_PAGE_LIMIT_MS;
        tokio::pin!(work);
        loop {
            let due = tokio::select! {
                biased;
                done = &mut work => return done,
                due = beside.next_page_due(limit) => due?.max(self.now_ms()),
            };
            self.behind.store(true, Ordering::SeqCst);
            *self.now_ms.lock().expect("clock lock") = due;
            moved.at_all = true;
            moved.fired += beside.step_ahead(due).await?;
            self.moves.note();
        }
    }

    /// Puts a page that loaded at an earlier time where the clock is, and
    /// settles it there. `came` says that it loaded in the wait that moved the
    /// clock. One that stayed, as no page came after all, has its clock moved
    /// instead.
    async fn catch_up(
        &self,
        app: &dyn App,
        timeline: &dyn TimelineWriter,
        ceiling: Duration,
        along: Along<'_>,
        came: bool,
        moved: &mut Moved,
    ) -> ActResult<()> {
        let now = self.now_ms();
        if let Some(documents) = along.documents {
            documents.start_with(&self.probe_config()).await?;
            self.behind.store(false, Ordering::SeqCst);
        }
        if came {
            let command = json!({"type": "clock.set", "to_ms": now});
            let (_, gone) = frame_clocks(app, &command).await?;
            moved.lost.extend(gone);
            probe_clock(app, command).await?;
        }
        drain(app, timeline).await?;
        let command = json!({"type": "clock.advance", "to_ms": now});
        let (frames, gone) = frame_clocks(app, &command).await?;
        let state = combine(probe_clock(app, command).await?, &frames);
        moved.lost.extend(gone);
        moved.fired += state.fired;
        let within = along.limit.map(|limit| (now, limit));
        let settling = settle_or_soon(
            app,
            SettleFrom::Clock,
            ceiling,
            timeline,
            within,
            Some(&self.moves),
        );
        moved.settled.follow(settling.await?);
        Ok(())
    }

    /// Settles the page where its clock stands, when something other than
    /// an input or an advance may have set it going. The probe marks a move
    /// to where it is already as it does any other, so the idle after it is
    /// one that heard of whatever reached the page before.
    async fn settle_page(
        &self,
        app: &dyn App,
        timeline: &dyn TimelineWriter,
        ceiling: Duration,
        limit: f64,
    ) -> ActResult<Settled> {
        let _moving = self.moving.lock().await;
        drain(app, timeline).await?;
        let command = json!({"type": "clock.advance", "to_ms": self.now_ms()});
        probe_clock(app, command).await?;
        let within = Some((self.now_ms(), limit));
        settle_or_soon(
            app,
            SettleFrom::Clock,
            ceiling,
            timeline,
            within,
            Some(&self.moves),
        )
        .await
    }

    /// When the next soon timer of a page that has `settled` falls due, if
    /// that is by `limit`. One the clock has passed already is not waited
    /// for: moving to where the clock stands would run nothing.
    fn due_by(&self, settled: &Settled, limit: f64) -> Option<f64> {
        let now = self.now_ms();
        settled
            .soon_due_ms
            .filter(|due| *due > now && *due <= limit)
    }

    /// A `Date.now` value as nanoseconds since the clock's start. A time
    /// before the start means the probe is out of step with the daemon.
    fn run_ns(&self, ms: f64) -> ActResult<u64> {
        if !(ms >= self.start_ms && ms <= MAX_WALL_MS) {
            return Err(ToolError::Internal(format!(
                "the page's clock reads {ms}, outside the clock's range from {}",
                self.start_ms
            ))
            .into());
        }
        Ok(((ms - self.start_ms) * 1e6).round() as u64)
    }
}

impl Soon<'_> {
    /// Like [`settle_recording`](crate::settle_recording), and runs the soon timers. A wait that
    /// moved the clock records that as one move, which `cause` led to,
    /// also when the page then does not settle.
    pub async fn settle(
        &self,
        app: &dyn App,
        timeline: &dyn TimelineWriter,
        from: SettleFrom,
        ceiling: Duration,
        cause: Option<&str>,
    ) -> ActResult<Settled> {
        let limit = self.limit();
        let began = self.clock.now_ms();
        let within = Some((began, limit));
        let settling = settle_or_soon(
            app,
            from,
            ceiling,
            timeline,
            within,
            Some(&self.clock.moves),
        );
        let mut moved = Moved::default();
        let following = self.clock.following(self.beside, &mut moved, settling);
        match following.await {
            Ok(settled) => moved.settled = settled,
            Err(e) => {
                self.record(timeline, began, &mut moved, cause)?;
                return Err(e);
            }
        }
        self.settle_on(app, timeline, (began, moved), limit, ceiling, cause)
            .await
    }

    /// Waits for a page that is `opening`, and moves the clock on while that
    /// waits for the timers of what runs beside it. Says whether the page
    /// may have begun at an earlier time than the clock's: then it has to
    /// [catch up](Self::catch_up) once it has settled.
    pub async fn open(
        &self,
        timeline: &dyn TimelineWriter,
        opening: impl Future<Output = ToolResult<()>>,
    ) -> ActResult<bool> {
        let began = self.clock.now_ms();
        let mut moved = Moved::default();
        let opening = async { Ok(opening.await?) };
        let opened = self.clock.following(self.beside, &mut moved, opening);
        let opened = opened.await;
        self.record(timeline, began, &mut moved, None)?;
        opened.map(|()| self.clock.behind.load(Ordering::SeqCst))
    }

    /// Puts a page that has settled, but began at an earlier time, where the
    /// clock is, and settles it there.
    pub async fn catch_up(
        &self,
        app: &dyn App,
        timeline: &dyn TimelineWriter,
        ceiling: Duration,
    ) -> ActResult<()> {
        let moved = Moved {
            at_all: true,
            settled: Settled {
                navigated: true,
                ..Settled::default()
            },
            ..Moved::default()
        };
        let (began, limit) = (self.clock.now_ms(), self.limit());
        self.settle_on(app, timeline, (began, moved), limit, ceiling, None)
            .await
            .map(drop)
    }

    /// Records a wait's move of the clock from `began_ms`, if it moved.
    fn record(
        &self,
        timeline: &dyn TimelineWriter,
        began_ms: f64,
        moved: &mut Moved,
        cause: Option<&str>,
    ) -> ActResult<()> {
        let at = self.clock.now_ms();
        if !moved.at_all || (at == began_ms && moved.fired == 0) {
            return Ok(());
        }
        let way = (self.clock.run_ns(began_ms)?, self.clock.run_ns(at)?);
        let lost = std::mem::take(&mut moved.lost);
        let why = AdvanceReason::Settle;
        record_move(timeline, cause, way, why, moved.fired, lost).map(drop)
    }

    /// Settles the page where its clock stands, and runs the soon timers:
    /// for when something other than an input or an advance may have set it
    /// going.
    pub async fn settle_page(
        &self,
        app: &dyn App,
        timeline: &dyn TimelineWriter,
        ceiling: Duration,
    ) -> ActResult<()> {
        let limit = self.limit();
        let settled = self
            .clock
            .settle_page(app, timeline, ceiling, limit)
            .await?;
        let moved = Moved {
            settled,
            ..Moved::default()
        };
        let began = self.clock.now_ms();
        let settled = self.settle_on(app, timeline, (began, moved), limit, ceiling, None);
        for (level, text) in settled.await?.logs {
            let log = json!({"level": level, "text": text});
            timeline.append(Stream::Log, None, log)?;
        }
        Ok(())
    }

    /// The last time whose timers a wait that begins now runs.
    fn limit(&self) -> f64 {
        self.clock.now_ms() + SOON_LIMIT_MS
    }

    /// Runs the soon timers of a page that has settled, up to `limit`, in a
    /// wait that began at `began` and has `moved` the clock since, if it did.
    async fn settle_on(
        &self,
        app: &dyn App,
        timeline: &dyn TimelineWriter,
        (began, mut moved): (f64, Moved),
        mut limit: f64,
        ceiling: Duration,
        cause: Option<&str>,
    ) -> ActResult<Settled> {
        let clock = self.clock;
        if clock.due_by(&moved.settled, limit).is_none() && !moved.at_all {
            return Ok(moved.settled);
        }
        let _moving = clock.moving.lock().await;
        let mut result = Ok(());
        if moved.at_all {
            // What the page that came puts off for a moment counts from here.
            limit = self.limit();
            let came = moved.settled.navigated;
            let along = Along {
                beside: self.beside,
                documents: Some(self.documents),
                limit: Some(limit),
            };
            result = clock
                .catch_up(app, timeline, ceiling, along, came, &mut moved)
                .await;
        }
        while let (Ok(()), Some(to_ms)) = (&result, clock.due_by(&moved.settled, limit)) {
            result = self
                .step(app, timeline, (to_ms, limit), ceiling, &mut moved)
                .await;
        }
        self.record(timeline, began, &mut moved, cause)?;
        if result.is_err() {
            // The wait's own error is the answer; keep what else there is.
            let mut logs = std::mem::take(&mut moved.settled.logs);
            // Chrome does not answer that while the tab waits for a page.
            let told = match clock.is_ahead() {
                true => Ok(()),
                false => self.documents.start_with(&clock.probe_config()).await,
            };
            if let Err(lost) = told {
                let text = format!(
                    "new documents may start at the wrong time: {}",
                    lost.message
                );
                logs.push((LogLevel::Error, text));
            }
            for (level, text) in logs {
                let log = json!({"level": level, "text": text});
                timeline.append(Stream::Log, cause, log)?;
            }
        }
        result.map(|()| moved.settled)
    }

    /// Moves everything to `to_ms` and settles there, in a wait that ends
    /// by `limit`.
    async fn step(
        &self,
        app: &dyn App,
        timeline: &dyn TimelineWriter,
        (to_ms, limit): (f64, f64),
        ceiling: Duration,
        moved: &mut Moved,
    ) -> ActResult<()> {
        if let Some(beside) = self.beside {
            beside.settle().await?;
        }
        let along = Along {
            beside: self.beside,
            documents: Some(self.documents),
            limit: Some(limit),
        };
        self.clock
            .move_to(app, timeline, to_ms, ceiling, along, moved)
            .await
            .map(drop)
    }
}

/// Records one move of the clock, `from` and `to` on the run clock, then
/// the frames whose clocks were `lost` on the way. Gives the move's own
/// number, for what else it led to.
fn record_move(
    timeline: &dyn TimelineWriter,
    cause: Option<&str>,
    (from, to): (u64, u64),
    reason: AdvanceReason,
    fired: u64,
    lost: Vec<String>,
) -> ActResult<String> {
    let advance = body(&ClockBody::Advance {
        from,
        to,
        reason,
        fired,
    })?;
    let seq = timeline.append(Stream::Clock, cause, advance)?.to_string();
    for text in lost {
        let log = json!({"level": "warn", "text": text});
        timeline.append(Stream::Log, Some(&seq), log)?;
    }
    Ok(seq)
}

/// What a move takes along with the page.
#[derive(Clone, Copy)]
struct Along<'a> {
    beside: Option<&'a dyn Beside>,
    /// Told of every stop, unless the caller does that after the move.
    documents: Option<&'a dyn NewDocuments>,
    /// When the wait that moves it stops looking for soon timers, if one
    /// does.
    limit: Option<f64>,
}

/// What an advance did on its way.
#[derive(Default)]
struct Moved {
    /// Whether the clock moved, if only to where it was.
    at_all: bool,
    /// Timers that ran.
    fired: u64,
    /// Frames whose clocks did not answer.
    lost: Vec<String>,
    /// How the page settled, in all.
    settled: Settled,
}

fn earliest(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// Reads and sets aside the probe messages already queued, recording any
/// escaped time sources among them.
async fn drain(app: &dyn App, timeline: &dyn TimelineWriter) -> ActResult<()> {
    // next_probe_message is cancel-safe: one not ready now stays queued.
    while let Ok(message) = tokio::time::timeout(Duration::ZERO, app.next_probe_message()).await {
        if let ProbeMessage::ClockEscaped { api, detail } = message? {
            record_escapes(timeline, &[(api, detail)])?;
        }
    }
    Ok(())
}

/// Records each time source the probe could not take over as a `clock`
/// escaped event, and declares it as nondeterminism (`clock: <api>`).
pub fn record_escapes(
    timeline: &dyn TimelineWriter,
    escaped: &[(String, Option<String>)],
) -> ActResult<()> {
    for (api, detail) in escaped {
        timeline.append(
            Stream::Clock,
            None,
            body(&ClockBody::Escaped {
                api: api.clone(),
                detail: detail.clone(),
            })?,
        )?;
        timeline.declare_nondeterminism(&format!("clock: {api}"))?;
    }
    Ok(())
}

fn body(clock: &ClockBody) -> ActResult<Value> {
    serde_json::to_value(clock)
        .map_err(|e| ToolError::Internal(format!("cannot write a clock event: {e}")).into())
}

/// Every document's clock, read: the top-level document's position, with
/// every document's pending timers.
async fn clock_now(app: &dyn App) -> ActResult<ProbeClockState> {
    let command = json!({"type": "clock.now"});
    let (frames, _) = frame_clocks(app, &command).await?;
    Ok(combine(probe_clock(app, command).await?, &frames))
}

/// Sends a clock command to every frame's probe, in document order. A
/// frame with no probe (one that runs no scripts, say) is left out; any
/// other frame that did not answer with a clock state is left out too,
/// and named in the texts returned beside the states.
async fn frame_clocks(
    app: &dyn App,
    command: &Value,
) -> ActResult<(Vec<ProbeClockState>, Vec<String>)> {
    let mut states = Vec::new();
    let mut lost = Vec::new();
    for (i, reply) in app
        .probe_call_frames(command.clone())
        .await?
        .into_iter()
        .enumerate()
    {
        let parsed = reply.and_then(|v| {
            serde_json::from_value::<ProbeClockState>(v.clone()).map_err(|e| {
                ToolError::Internal(format!("its reply {v} is not a clock state: {e}"))
            })
        });
        match parsed {
            Ok(state) => states.push(state),
            Err(e) if e.to_string().contains(NO_PROBE) => {}
            Err(e) => lost.push(format!("frame {i}'s clock: {e}")),
        }
    }
    Ok((states, lost))
}

/// What spul-browser says of a document whose probe hook is missing.
const NO_PROBE: &str = "there is no probe in this document";

/// The top-level document's clock state with the frames' timers added:
/// fired and pending summed, the earliest next due.
fn combine(top: ProbeClockState, frames: &[ProbeClockState]) -> ProbeClockState {
    frames.iter().fold(top, |mut all, f| {
        all.fired += f.fired;
        all.pending += f.pending;
        all.next_due_ms = earliest(all.next_due_ms, f.next_due_ms);
        all
    })
}

/// Sends a clock command to the page's probe and reads its reply. A probe
/// with no clock, or one that throws, is a tool error.
async fn probe_clock(app: &dyn App, command: Value) -> ActResult<ProbeClockState> {
    let reply = app.probe_call(command).await?;
    serde_json::from_value(reply.clone()).map_err(|e| {
        ToolError::Internal(format!(
            "the clock probe's reply {reply} is not a clock state: {e}"
        ))
        .into()
    })
}

/// An RFC 3339 time (`2000-01-01T00:00:00Z`, with optional fraction and
/// offset) as a `Date.now` value, or `None` if it is not one.
pub fn wall_ms(text: &str) -> Option<f64> {
    let b = text.as_bytes();
    let digits = |from: usize, len: usize| -> Option<i64> {
        let s = text.get(from..from + len)?;
        s.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| s.parse().ok())
            .flatten()
    };
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't') {
        return None;
    }
    if b[13] != b':' || b[16] != b':' {
        return None;
    }
    let (y, mo, d) = (digits(0, 4)?, digits(5, 2)?, digits(8, 2)?);
    let (h, mi, s) = (digits(11, 2)?, digits(14, 2)?, digits(17, 2)?);
    if !(1..=12).contains(&mo) || !(1..=days_in_month(y, mo)).contains(&d) {
        return None;
    }
    // No leap seconds: Date cannot hold them.
    if h > 23 || mi > 59 || s > 59 {
        return None;
    }
    let mut i = 19;
    let mut fraction = 0.0;
    if b.get(i) == Some(&b'.') {
        let start = i + 1;
        i = start;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == start {
            return None;
        }
        fraction = text[start - 1..i].parse::<f64>().ok()?;
    }
    let offset_min = match b.get(i)? {
        b'Z' | b'z' if i + 1 == b.len() => 0,
        sign @ (b'+' | b'-') if i + 6 == b.len() && b[i + 3] == b':' => {
            let (oh, om) = (digits(i + 1, 2)?, digits(i + 4, 2)?);
            if oh > 23 || om > 59 {
                return None;
            }
            let m = oh * 60 + om;
            if *sign == b'+' {
                m
            } else {
                -m
            }
        }
        _ => return None,
    };
    let days = days_from_civil(y, mo, d);
    let secs = days * 86_400 + h * 3600 + mi * 60 + s - offset_min * 60;
    // Truncated to the millisecond, as Date.parse does.
    Some(secs as f64 * 1000.0 + (fraction * 1000.0).floor())
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant's
/// algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{page, FakeClock, FakePage, FakeTimeline};
    use serde_json::json;
    use spul_protocol::protocol::ProbeMessage;
    use spul_protocol::{
        protocol::{ClockTarget, ErrorKind},
        timeline::{AdvanceReason, ClockBody, ClockMode, Stream},
    };

    const START: f64 = 946_684_800_000.0;
    const SHORT: Duration = Duration::from_millis(50);

    fn page_with_timers(due: &[f64]) -> FakePage {
        let p = FakePage::new(page(vec![]));
        p.state.lock().unwrap().clock = Some(FakeClock {
            now_ms: START,
            due: due.iter().map(|d| START + d).collect(),
            ..FakeClock::default()
        });
        p
    }

    fn by_ms(ms: f64) -> ClockAdvanceParams {
        ClockAdvanceParams {
            session: "s1".into(),
            ms: Some(ms),
            to: None,
        }
    }

    fn clock_events(t: &FakeTimeline) -> Vec<ClockBody> {
        t.events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.stream == Stream::Clock)
            .map(|e| serde_json::from_value(e.body.clone()).unwrap())
            .collect()
    }

    #[tokio::test]
    async fn advancing_by_a_duration_runs_what_fell_due_settles_and_records_it() {
        let p = page_with_timers(&[100.0, 30_000.0, 60_000.0]);
        let t = FakeTimeline::default();
        let clock = VirtualClock::new(START, 0);
        let r = clock
            .advance(&p, &t, &by_ms(30_000.0), SHORT)
            .await
            .unwrap();
        assert_eq!(
            p.probe_calls(),
            vec![json!({"type": "clock.advance", "to_ms": START + 30_000.0})]
        );
        assert_eq!(
            r,
            ClockAdvanceResult {
                from: 0,
                to: 30_000_000_000,
                fired: 2,
                wall_ms: START + 30_000.0,
                pending: 1,
                next_due: Some(60_000_000_000),
            }
        );
        assert_eq!(clock.now_ms(), START + 30_000.0);
        assert_eq!(
            clock_events(&t),
            vec![ClockBody::Advance {
                from: 0,
                to: 30_000_000_000,
                reason: AdvanceReason::Duration,
                fired: 2,
            }]
        );
        // The probe's messages were all read: the advance settled.
        assert!(p.state.lock().unwrap().messages.is_empty());
    }

    #[tokio::test]
    async fn advancing_to_the_next_timer_reads_when_it_is_due() {
        let p = page_with_timers(&[250.0, 900.0]);
        let t = FakeTimeline::default();
        let clock = VirtualClock::new(START, 0);
        let params = ClockAdvanceParams {
            session: "s1".into(),
            ms: None,
            to: Some(ClockTarget::NextTimer),
        };
        let r = clock.advance(&p, &t, &params, SHORT).await.unwrap();
        assert_eq!(p.probe_calls()[0], json!({"type": "clock.now"}));
        assert_eq!(
            p.probe_calls()[1],
            json!({"type": "clock.advance", "to_ms": START + 250.0})
        );
        assert_eq!((r.to, r.fired), (250_000_000, 1));
        assert!(matches!(
            clock_events(&t)[0],
            ClockBody::Advance {
                reason: AdvanceReason::NextTimer,
                ..
            }
        ));
    }

    #[tokio::test]
    async fn advancing_to_the_next_timer_with_none_pending_leaves_the_clock_where_it_is() {
        let p = page_with_timers(&[]);
        let t = FakeTimeline::default();
        let clock = VirtualClock::new(START, 0);
        let params = ClockAdvanceParams {
            session: "s1".into(),
            ms: None,
            to: Some(ClockTarget::NextTimer),
        };
        let r = clock.advance(&p, &t, &params, SHORT).await.unwrap();
        assert_eq!((r.from, r.to, r.fired, r.next_due), (0, 0, 0, None));
    }

    /// Services with timers of their own, that write down each step.
    struct FakeServices {
        due: Mutex<Vec<f64>>,
        steps: Mutex<Vec<f64>>,
        /// Fails to settle once it stands here.
        stuck_at: Option<f64>,
        /// Its timers cannot be read once it stands here.
        lost_at: Option<f64>,
    }

    fn services(due: &[f64]) -> FakeServices {
        FakeServices {
            due: Mutex::new(due.iter().map(|d| START + d).collect()),
            steps: Mutex::default(),
            stuck_at: None,
            lost_at: None,
        }
    }

    #[async_trait::async_trait]
    impl Beside for FakeServices {
        async fn settle(&self) -> ActResult<()> {
            Ok(())
        }
        async fn timers(&self) -> ActResult<(u64, Option<f64>)> {
            let at = self.steps.lock().unwrap().last().copied();
            if at.is_some() && at == self.lost_at {
                return Err(ToolError::Internal("gone".into()).into());
            }
            let due = self.due.lock().unwrap();
            Ok((due.len() as u64, due.iter().copied().reduce(f64::min)))
        }
        async fn step_to(&self, to_ms: f64) -> ActResult<u64> {
            self.steps.lock().unwrap().push(to_ms - START);
            if self.stuck_at == Some(to_ms - START) {
                return Err(Error::new(ErrorKind::NotIdle, "still at it"));
            }
            let mut due = self.due.lock().unwrap();
            let before = due.len();
            due.retain(|d| *d > to_ms);
            Ok((before - due.len()) as u64)
        }
    }

    #[tokio::test]
    async fn an_advance_stops_at_every_timer_of_the_page_and_of_what_is_beside_it() {
        let p = page_with_timers(&[100.0, 400.0, 900.0]);
        let t = FakeTimeline::default();
        let clock = VirtualClock::new(START, 0);
        let s = services(&[250.0, 400.0, 700.0]);
        let r = clock
            .advance_beside(&p, &t, &by_ms(500.0), SHORT, Some(&s), None)
            .await
            .unwrap();
        assert_eq!(*s.steps.lock().unwrap(), [100.0, 250.0, 400.0, 500.0]);
        let moves: Vec<_> = p.probe_calls().into_iter().collect();
        let moves = moves.iter().filter(|c| c["type"] == "clock.advance");
        let moves: Vec<_> = moves
            .map(|c| c["to_ms"].as_f64().unwrap() - START)
            .collect();
        assert_eq!(moves, [100.0, 250.0, 400.0, 500.0]);
        assert_eq!((r.to, r.fired, r.pending), (500_000_000, 4, 2));
        assert_eq!(r.next_due, Some(700_000_000));
        // It is one move all the same.
        assert_eq!(clock_events(&t).len(), 1);

        let params = ClockAdvanceParams {
            session: "s1".into(),
            ms: None,
            to: Some(ClockTarget::NextTimer),
        };
        let r = clock.advance_beside(&p, &t, &params, SHORT, Some(&s), None);
        assert_eq!(r.await.unwrap().to, 700_000_000);
    }

    #[tokio::test]
    async fn an_advance_that_does_not_settle_on_its_way_records_how_far_it_got() {
        let p = page_with_timers(&[]);
        let t = FakeTimeline::default();
        let clock = VirtualClock::new(START, 0);
        let s = FakeServices {
            stuck_at: Some(250.0),
            ..services(&[250.0])
        };
        let e = clock
            .advance_beside(&p, &t, &by_ms(500.0), SHORT, Some(&s), None)
            .await
            .unwrap_err();
        assert_eq!(e.data.kind, ErrorKind::NotIdle);
        let [ClockBody::Advance { to, .. }] = clock_events(&t)[..] else {
            panic!("{:?}", clock_events(&t));
        };
        assert_eq!(to, 250_000_000);
    }

    #[tokio::test]
    async fn an_advance_that_breaks_on_its_way_records_how_far_it_got() {
        let p = page_with_timers(&[]);
        let t = FakeTimeline::default();
        let clock = VirtualClock::new(START, 0);
        let s = FakeServices {
            lost_at: Some(250.0),
            ..services(&[250.0])
        };
        let by = by_ms(500.0);
        let moved = clock.advance_beside(&p, &t, &by, SHORT, Some(&s), None);
        assert_eq!(moved.await.unwrap_err().data.kind, ErrorKind::ToolError);
        let [ClockBody::Advance { to, fired, .. }] = clock_events(&t)[..] else {
            panic!("{:?}", clock_events(&t));
        };
        assert_eq!((to, fired), (250_000_000, 1));
    }

    #[tokio::test]
    async fn exactly_one_non_negative_target_is_accepted() {
        let p = page_with_timers(&[]);
        let t = FakeTimeline::default();
        let clock = VirtualClock::new(START, 0);
        for params in [
            ClockAdvanceParams {
                session: "s1".into(),
                ms: Some(1.0),
                to: Some(ClockTarget::NextTimer),
            },
            ClockAdvanceParams {
                session: "s1".into(),
                ms: None,
                to: None,
            },
            by_ms(-1.0),
            by_ms(f64::INFINITY),
        ] {
            let err = clock.advance(&p, &t, &params, SHORT).await.unwrap_err();
            assert_eq!(err.data.kind, ErrorKind::InvalidParams, "{params:?}");
        }
        assert!(p.probe_calls().is_empty());
    }

    #[tokio::test]
    async fn work_the_timers_start_is_waited_for() {
        let p = page_with_timers(&[10.0]);
        p.state
            .lock()
            .unwrap()
            .clock
            .as_mut()
            .unwrap()
            .after_advance = Some(vec!["fetch GET /api/runs".into()]);
        p.state.lock().unwrap().stuck = Some(vec!["fetch GET /api/runs".into()]);
        let t = FakeTimeline::default();
        let clock = VirtualClock::new(START, 0);
        let err = clock
            .advance(&p, &t, &by_ms(10.0), SHORT)
            .await
            .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotIdle);
        assert!(
            err.message.contains("fetch GET /api/runs"),
            "{}",
            err.message
        );
    }

    #[tokio::test]
    async fn a_probe_without_a_clock_is_a_tool_error() {
        let p = FakePage::new(page(vec![]));
        let t = FakeTimeline::default();
        let clock = VirtualClock::new(START, 0);
        let err = clock
            .advance(&p, &t, &by_ms(10.0), SHORT)
            .await
            .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::ToolError);
        let err = clock.now(&p).await.unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::ToolError);
    }

    #[tokio::test]
    async fn escaped_time_sources_are_recorded_and_declared() {
        let p = page_with_timers(&[10.0]);
        p.state.lock().unwrap().clock.as_mut().unwrap().escaped =
            vec![("Worker".into(), Some("/worker.js".into()))];
        let t = FakeTimeline::default();
        let clock = VirtualClock::new(START, 0);
        clock.advance(&p, &t, &by_ms(10.0), SHORT).await.unwrap();
        assert!(clock_events(&t).contains(&ClockBody::Escaped {
            api: "Worker".into(),
            detail: Some("/worker.js".into()),
        }));
        assert_eq!(t.declared(), vec!["clock: Worker".to_string()]);
    }

    #[tokio::test]
    async fn now_reads_the_page_clock_on_the_run_clock() {
        let p = page_with_timers(&[1500.0]);
        let clock = VirtualClock::new(START, 0);
        assert_eq!(
            clock.now(&p).await.unwrap(),
            ClockState {
                mode: ClockMode::Virtual,
                t: 0,
                wall_ms: START,
                pending: 1,
                next_due: Some(1_500_000_000),
            }
        );
    }

    #[test]
    fn the_probe_starts_where_the_clock_is_with_the_seed() {
        let clock = VirtualClock::new(START, 1234);
        assert_eq!(
            clock.probe_config(),
            ProbeClockConfig {
                now_ms: START,
                seed: 1234,
                soon_ms: Some(0),
            }
        );
        assert_eq!(
            clock.start_body("2000-01-01T00:00:00Z"),
            ClockBody::Start {
                mode: ClockMode::Virtual,
                wall: "2000-01-01T00:00:00Z".into(),
                seed: Some(1234),
            }
        );
    }

    #[tokio::test]
    async fn the_advance_settles_on_its_own_mark_not_on_signals_left_from_before() {
        // A due-now timer ran after the last settle: its busy ["timer"]
        // and idle are still queued when the advance starts.
        let p = page_with_timers(&[10.0]);
        p.state.lock().unwrap().messages.extend([
            ProbeMessage::Busy {
                reasons: vec!["timer".into()],
                soon_due_ms: None,
            },
            ProbeMessage::Idle {
                version: 1,
                soon_due_ms: None,
            },
        ]);
        let t = FakeTimeline::default();
        let clock = VirtualClock::new(START, 0);
        clock.advance(&p, &t, &by_ms(10.0), SHORT).await.unwrap();
        assert!(
            p.state.lock().unwrap().messages.is_empty(),
            "the advance's own busy and idle were left for the next call"
        );
    }

    #[tokio::test]
    async fn an_advance_that_does_not_settle_still_moves_the_clock_and_records_escapes() {
        let p = page_with_timers(&[10.0]);
        {
            let mut s = p.state.lock().unwrap();
            s.stuck = Some(vec!["fetch GET /api/runs".into()]);
            s.clock.as_mut().unwrap().escaped = vec![("Worker".into(), None)];
        }
        let t = FakeTimeline::default();
        let clock = VirtualClock::new(START, 0);
        let err = clock
            .advance(&p, &t, &by_ms(10.0), SHORT)
            .await
            .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotIdle);
        assert_eq!(clock.now_ms(), START + 10.0);
        assert!(clock_events(&t)
            .iter()
            .any(|e| matches!(e, ClockBody::Advance { fired: 1, .. })));
        assert_eq!(t.declared(), vec!["clock: Worker".to_string()]);
    }

    #[tokio::test]
    async fn a_probe_error_leaves_the_clock_where_it_was() {
        let p = page_with_timers(&[]);
        p.state.lock().unwrap().clock.as_mut().unwrap().now_ms = START + 50.0;
        let t = FakeTimeline::default();
        let clock = VirtualClock::new(START, 0);
        // The probe is ahead of the daemon: moving it to START + 10 throws.
        let err = clock
            .advance(&p, &t, &by_ms(10.0), SHORT)
            .await
            .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::ToolError);
        assert_eq!(clock.now_ms(), START);
        assert!(clock_events(&t).is_empty());
    }

    #[tokio::test]
    async fn a_target_past_what_date_can_hold_is_invalid() {
        let p = page_with_timers(&[]);
        let t = FakeTimeline::default();
        let clock = VirtualClock::new(START, 0);
        let err = clock
            .advance(&p, &t, &by_ms(1e300), SHORT)
            .await
            .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::InvalidParams);
    }

    #[tokio::test]
    async fn a_probe_behind_the_clock_start_is_a_tool_error() {
        let p = page_with_timers(&[]);
        p.state.lock().unwrap().clock.as_mut().unwrap().now_ms = START - 1000.0;
        let clock = VirtualClock::new(START, 0);
        let err = clock.now(&p).await.unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::ToolError);
    }

    #[test]
    fn rfc3339_calendar_edge_cases() {
        assert_eq!(wall_ms("2024-02-29T00:00:00Z"), Some(1_709_164_800_000.0));
        assert_eq!(wall_ms("2023-02-29T00:00:00Z"), None);
        assert_eq!(wall_ms("1900-02-29T00:00:00Z"), None);
        assert_eq!(wall_ms("2000-02-29T00:00:00Z"), Some(951_782_400_000.0));
        assert_eq!(
            wall_ms("2000-01-01T00:00:00-05:30"),
            Some(START + 19_800_000.0)
        );
        assert_eq!(wall_ms("2000-01-01T00:00:00.5Z"), Some(START + 500.0));
        // Fractions are truncated to the millisecond, as Date.parse does.
        assert_eq!(wall_ms("2000-01-01T00:00:00.9999Z"), Some(START + 999.0));
        // Leap seconds: Date cannot hold them.
        assert_eq!(wall_ms("2016-12-31T23:59:60Z"), None);
    }

    #[test]
    fn rfc3339_wall_times_are_read_as_date_now_values() {
        assert_eq!(wall_ms("2000-01-01T00:00:00Z"), Some(START));
        assert_eq!(wall_ms("2026-01-01T09:00:00Z"), Some(1_767_258_000_000.0));
        assert_eq!(
            wall_ms("2026-01-01T10:00:00+01:00"),
            Some(1_767_258_000_000.0)
        );
        assert_eq!(
            wall_ms("2026-01-01t09:00:00.250z"),
            Some(1_767_258_000_250.0)
        );
        assert_eq!(wall_ms("1969-12-31T23:59:59Z"), Some(-1000.0));
        for bad in [
            "2026-01-01",
            "2026-13-01T00:00:00Z",
            "2026-01-01T09:00:00",
            "x",
        ] {
            assert_eq!(wall_ms(bad), None, "{bad}");
        }
    }

    fn to_next() -> ClockAdvanceParams {
        ClockAdvanceParams {
            session: "s1".into(),
            ms: None,
            to: Some(ClockTarget::NextTimer),
        }
    }

    /// A page whose top document has timers due at `top`, with one frame
    /// per entry of `frames`: its timers, or `None` for a frame with no
    /// probe.
    fn page_with_frames(top: &[f64], frames: &[Option<&[f64]>]) -> FakePage {
        let p = page_with_timers(top);
        p.state.lock().unwrap().frames = frames
            .iter()
            .map(|f| {
                f.map(|due| FakeClock {
                    now_ms: START,
                    due: due.iter().map(|d| START + d).collect(),
                    ..FakeClock::default()
                })
            })
            .collect();
        p
    }

    /// Writes down where new documents would start, with the page's clock
    /// as it stood then.
    struct Documents<'a>(&'a FakePage, Mutex<Vec<(f64, f64)>>);

    #[async_trait::async_trait]
    impl NewDocuments for Documents<'_> {
        async fn start_with(&self, config: &ProbeClockConfig) -> ActResult<()> {
            assert_eq!(config.soon_ms, Some(50));
            let page = self.0.state.lock().unwrap().clock.as_ref().unwrap().now_ms;
            let at = (config.now_ms - START, page - START);
            self.1.lock().unwrap().push(at);
            Ok(())
        }
    }

    /// A page with timers due at `due`, those of `soon` among them soon, that
    /// has just had an input.
    fn page_with_soon(due: &[f64], soon: &[f64]) -> FakePage {
        let p = page_with_timers(due);
        let mut s = p.state.lock().unwrap();
        s.clock.as_mut().unwrap().soon = soon.iter().map(|d| START + d).collect();
        s.messages.extend([
            ProbeMessage::Busy {
                reasons: vec!["input".into()],
                soon_due_ms: None,
            },
            ProbeMessage::Idle {
                version: 1,
                soon_due_ms: soon.first().map(|d| START + d),
            },
        ]);
        drop(s);
        p
    }

    const TAP: SettleFrom = SettleFrom::Input { inputs: 1 };

    #[tokio::test]
    async fn a_wait_moves_everything_to_each_soon_timer_and_records_one_move() {
        let p = page_with_soon(&[5.0, 20.0, 30.0, 40.0, 1030.0], &[5.0, 40.0, 1030.0]);
        let t = FakeTimeline::default();
        let clock = VirtualClock::new(START, 0).with_soon_ms(50);
        let services = services(&[25.0, 45.0]);
        let documents = Documents(&p, Mutex::default());
        let soon = Soon {
            clock: &clock,
            beside: Some(&services),
            documents: &documents,
        };
        let settled = soon.settle(&p, &t, TAP, SHORT, Some("7")).await.unwrap();
        // The one due at 1030 is past where this wait ends.
        assert_eq!(settled.soon_due_ms, Some(START + 1030.0));
        assert_eq!(clock.now_ms(), START + 40.0);
        // What else falls due by then runs when it is due, whoever set it.
        let steps = services.steps.lock().unwrap().clone();
        assert_eq!(steps, [5.0, 20.0, 25.0, 30.0, 40.0]);
        // A page opened on the way starts where the clock then is.
        assert_eq!(
            *documents.1.lock().unwrap(),
            [
                (5.0, 0.0),
                (20.0, 5.0),
                (25.0, 20.0),
                (30.0, 25.0),
                (40.0, 30.0)
            ]
        );
        assert_eq!(
            clock_events(&t),
            vec![ClockBody::Advance {
                from: 0,
                to: 40_000_000,
                reason: AdvanceReason::Settle,
                fired: 5,
            }]
        );
        assert_eq!(t.events.lock().unwrap()[0].cause.as_deref(), Some("7"));

        // The next wait has a limit of its own.
        soon.settle_page(&p, &t, SHORT).await.unwrap();
        assert_eq!(clock.now_ms(), START + 1030.0);
    }

    #[tokio::test]
    async fn a_wait_that_meets_no_soon_timer_leaves_the_clock_and_the_preload_alone() {
        for soon_due in [None, Some(0.0), Some(1000.5)] {
            let p = page_with_soon(&[10.0], soon_due.as_slice());
            let t = FakeTimeline::default();
            let clock = VirtualClock::new(START, 0).with_soon_ms(50);
            let documents = Documents(&p, Mutex::default());
            let soon = Soon {
                clock: &clock,
                beside: None,
                documents: &documents,
            };
            soon.settle(&p, &t, TAP, SHORT, None).await.unwrap();
            assert_eq!(clock.now_ms(), START, "{soon_due:?}");
            assert!(clock_events(&t).is_empty());
            assert!(p.probe_calls().is_empty() && documents.1.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn a_page_that_does_not_settle_after_a_soon_timer_has_moved_all_the_same() {
        let p = page_with_soon(&[5.0], &[5.0]);
        p.state.lock().unwrap().stuck = Some(vec!["fetch GET /never".into()]);
        let t = FakeTimeline::default();
        let clock = VirtualClock::new(START, 0).with_soon_ms(50);
        let documents = Documents(&p, Mutex::default());
        let soon = Soon {
            clock: &clock,
            beside: None,
            documents: &documents,
        };
        let error = soon.settle(&p, &t, TAP, SHORT, None).await.unwrap_err();
        assert_eq!(error.data.kind, ErrorKind::NotIdle);
        assert!(error.message.contains("GET /never"), "{}", error.message);
        assert!(
            matches!(
                clock_events(&t)[..],
                [ClockBody::Advance {
                    to: 5_000_000,
                    reason: AdvanceReason::Settle,
                    ..
                }]
            ),
            "{:?}",
            clock_events(&t)
        );
    }

    #[tokio::test]
    async fn a_page_that_waits_for_its_hydration_runs_its_soon_timers_too() {
        let p = page_with_soon(&[5.0], &[5.0]);
        let busy = |reason: &str, due: f64| ProbeMessage::Busy {
            reasons: vec![reason.into()],
            soon_due_ms: Some(START + due),
        };
        {
            let mut s = p.state.lock().unwrap();
            s.messages.pop_back();
            // Not for anything else, nor one past where the wait ends.
            s.messages.push_back(busy("fetch GET /a", 5.0));
            s.messages.push_back(busy("hydration", 1001.0));
            s.messages.push_back(busy("frame hydration", 5.0));
        }
        let t = FakeTimeline::default();
        let clock = VirtualClock::new(START, 0).with_soon_ms(50);
        let documents = Documents(&p, Mutex::default());
        let soon = Soon {
            clock: &clock,
            beside: None,
            documents: &documents,
        };
        let settled = soon.settle(&p, &t, TAP, SHORT, None).await.unwrap();
        assert_eq!(settled.soon_due_ms, None);
        assert_eq!(clock.now_ms(), START + 5.0);
        assert!(p.state.lock().unwrap().messages.is_empty());
    }

    #[tokio::test]
    async fn new_documents_start_where_the_clock_stayed_when_the_page_did_not_move() {
        let p = page_with_soon(&[5.0], &[5.0]);
        let t = FakeTimeline::default();
        let clock = VirtualClock::new(START, 0).with_soon_ms(50);
        let documents = Documents(&p, Mutex::default());
        let soon = Soon {
            clock: &clock,
            beside: None,
            documents: &documents,
        };
        // The probe is ahead of the daemon: moving it to START + 5 throws.
        p.state.lock().unwrap().clock.as_mut().unwrap().now_ms = START + 6.0;
        soon.settle(&p, &t, TAP, SHORT, None).await.unwrap_err();
        assert_eq!(clock.now_ms(), START);
        assert_eq!(*documents.1.lock().unwrap(), [(5.0, 6.0), (0.0, 6.0)]);
        assert!(clock_events(&t).is_empty());
    }

    #[tokio::test]
    async fn an_advance_moves_every_frame_before_the_top_document() {
        let p = page_with_frames(&[10.0], &[Some(&[5.0, 50.0]), Some(&[20.0])]);
        let t = FakeTimeline::default();
        let clock = VirtualClock::new(START, 0);
        let moved = clock.advance(&p, &t, &by_ms(30.0), SHORT).await.unwrap();
        // One timer at the top and two in frames fell due; one is left.
        assert_eq!(moved.fired, 3);
        assert_eq!(moved.pending, 1);
        assert_eq!(moved.next_due, Some(50_000_000));
        let order: Vec<String> = p
            .state
            .lock()
            .unwrap()
            .probe_calls
            .iter()
            .filter(|c| c["type"] == "clock.advance")
            .map(|c| c["frame"].as_u64().map_or("top".into(), |f| f.to_string()))
            .collect();
        assert_eq!(order, ["0", "1", "top"]);
        for frame in &p.state.lock().unwrap().frames {
            assert_eq!(frame.as_ref().unwrap().now_ms, START + 30.0);
        }
    }

    #[tokio::test]
    async fn the_next_timer_may_be_a_frames() {
        let p = page_with_frames(&[], &[Some(&[500.0])]);
        let t = FakeTimeline::default();
        let clock = VirtualClock::new(START, 0);
        let now = clock.now(&p).await.unwrap();
        assert_eq!((now.pending, now.next_due), (1, Some(500_000_000)));
        let moved = clock.advance(&p, &t, &to_next(), SHORT).await.unwrap();
        assert_eq!(moved.to, 500_000_000);
        assert_eq!(moved.fired, 1);
    }

    #[tokio::test]
    async fn a_frame_with_no_probe_does_not_stop_the_clock() {
        let p = page_with_frames(&[10.0], &[None, Some(&[5.0, 20.0])]);
        let t = FakeTimeline::default();
        let clock = VirtualClock::new(START, 0);
        let moved = clock.advance(&p, &t, &by_ms(10.0), SHORT).await.unwrap();
        // The top's timer and the second frame's first.
        assert_eq!(moved.fired, 2);
        assert_eq!(clock.now(&p).await.unwrap().pending, 1);
    }
}
