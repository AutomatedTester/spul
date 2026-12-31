//! The hub service probes connect to (`spec/probe.md`, "Service probes"):
//! a WebSocket endpoint that admits each probe by its token, answers
//! `hello` with `welcome`, keeps every process's pending work, passes on
//! what the probes record, and moves every process's clock together.
//!
//! A session opens with the services it runs. A token admits one
//! connection at a time per process (`hello`'s `pid`): a later one from the
//! same process, which ran `exec` after a launcher loaded the probe, takes
//! the place of the earlier. Anyone holding a service's token can so take
//! the place of one of its processes' probes; the token is in the
//! service's environment only. Each of a service's workers has a token of its
//! own, and its processes are the service's. A service is idle when every
//! one of its connected processes is idle, leaving out periodic work; its
//! clock has moved when every process's has. A job that waits to run is work
//! until some process of its service has started it.

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use spul_protocol::protocol::{
    LogLevel, ProbeClockState, ServiceProbeCommand, ServiceProbeMessage, ServiceWork, WorkKind,
};
use spul_protocol::services::PeriodicWork;
use spul_protocol::timeline::{ClockMode, JobPhase, Origin, ServiceBody};
use spul_protocol::tool::{ToolError, ToolResult};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::AbortHandle;
use tokio::time::{sleep, timeout, timeout_at, Instant};
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tokio_tungstenite::tungstenite::Message;

use crate::plan::Member;
use crate::system;
use crate::token::TokenKey;

/// How long a probe has to say `hello` once connected.
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the probes have to answer a command, together.
pub const REPLY_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a job's start waits for the record that it was queued.
const QUEUED_FIRST: Duration = Duration::from_secs(1);
/// The largest message a probe may send.
pub const MAX_MESSAGE: usize = 1 << 20;

/// What a session tells its probes in `welcome`.
#[derive(Debug, Clone)]
pub struct SessionClock {
    pub clock: ClockMode,
    /// The clock's position, a `Date.now` value.
    pub now_ms: f64,
    pub seed: u32,
}

impl SessionClock {
    /// What `Date.now` gives in the session.
    fn position(&self) -> f64 {
        match self.clock {
            ClockMode::Virtual => self.now_ms,
            ClockMode::Real => {
                let since = SystemTime::now().duration_since(UNIX_EPOCH);
                since.unwrap_or_default().as_secs_f64() * 1000.0
            }
        }
    }
}

/// The name of a database that a probe calls `called`, where it has another:
/// the one in `names`, or for a file beside one of those or inside `dir` its
/// path from there.
fn name_of(called: &str, names: &BTreeMap<String, String>, dir: Option<&Path>) -> Option<String> {
    let called = system::plain(called);
    if let Some(name) = names.get(&called) {
        return Some(name.clone());
    }
    let within = |dir: &str| called.strip_prefix(dir)?.strip_prefix('/');
    // The session's own directory, whose name is another each time.
    let mut beside = names.keys().filter_map(|file| file.rsplit_once('/'));
    if let Some(within) = beside.find_map(|(own, _)| within(own)) {
        return Some(within.to_owned());
    }
    within(&system::plain(&dir?.to_string_lossy())).map(str::to_owned)
}

/// What a session admits the probes of one service with.
#[derive(Debug, Clone, Default)]
pub struct Admits {
    /// Its declared periodic work.
    pub periodic: Vec<PeriodicWork>,
    /// How many workers it runs, each with a token of its own.
    pub workers: usize,
    /// The directory it runs in, with its links followed. A SQLite database there that `spul.toml`
    /// does not declare is called by its path from it.
    pub dir: Option<PathBuf>,
}

/// What the hub passes on from the probes.
#[derive(Debug, Clone, PartialEq)]
pub enum HubEvent {
    /// A process's probe was welcomed. It can come again for the same
    /// process without a `Disconnected` between: a later connection from
    /// the process (after an `exec`) took the place of the earlier.
    Connected {
        session: String,
        service: String,
        pid: u64,
    },
    /// A process's probe went away.
    Disconnected {
        session: String,
        service: String,
        pid: u64,
    },
    /// Something the service did, for the service stream. Its origin's
    /// process is `service:<service>`; records claiming any other are
    /// dropped.
    Record {
        session: String,
        service: String,
        origin: Origin,
        body: ServiceBody,
    },
    /// A time source the probe could not take over.
    Escaped {
        session: String,
        service: String,
        api: String,
        detail: Option<String>,
    },
    /// A connection to another machine that the probe refused.
    Blocked {
        session: String,
        service: String,
        host: String,
        port: u16,
    },
    Log {
        session: String,
        service: String,
        level: LogLevel,
        text: String,
    },
}

/// A probe's answer to a command: its result, or why it could not.
type Reply = oneshot::Receiver<Result<Value, String>>;

/// What each process answered a clock command with, or why one could not.
type States = ToolResult<Vec<(String, u64, ProbeClockState)>>;

/// One connected process.
struct Process {
    /// The worker that is this process, or started it, by its token.
    worker: Option<usize>,
    /// Tells this connection from a later one with the same service and
    /// pid, in a session closed and opened again.
    conn: u64,
    /// `None` until the probe first reports its work: until then the
    /// process counts as busy.
    work: Option<Vec<ServiceWork>>,
    /// The queues that it puts jobs on, by its last work report read.
    queuing: BTreeMap<String, Queuing>,
    next_due_ms: Option<f64>,
    commands: mpsc::UnboundedSender<Message>,
    replies: BTreeMap<u64, oneshot::Sender<Result<Value, String>>>,
    /// The jobs that wait by its last work report read, and how often each is
    /// listed there.
    listed: BTreeMap<String, usize>,
    /// The jobs that messages read, but not taken in yet, newly say wait or
    /// were queued, and how many of those messages say it of each.
    unread: BTreeMap<String, usize>,
    /// Who waits to hear that all it had sent by then has been read.
    heard: BTreeMap<u64, oneshot::Sender<()>>,
    /// Whether it let such a wait run out, and has answered nothing since, or
    /// its connection has ended.
    silent: bool,
}

/// A process putting jobs on a queue that names them itself.
struct Queuing {
    since: Instant,
    /// Whether it has been at it for so long that no start waits for that
    /// any more.
    stuck: bool,
}

struct Session {
    clock: SessionClock,
    /// Where its processes are moving their clocks to.
    moving_to_ms: Option<f64>,
    /// Each service the session runs.
    services: BTreeMap<String, Admits>,
    processes: BTreeMap<(String, u64), Process>,
    /// The steps recorded of each job, by its service and the id it has as
    /// work.
    jobs: BTreeMap<(String, String), Steps>,
    /// The waiting jobs of processes that have gone, by service: a worker
    /// still has them to run.
    left: Vec<(String, u64, ServiceWork)>,
    /// The names of its databases, by what a probe calls each.
    databases: BTreeMap<String, String>,
}

/// What the records so far say of a job, in any process.
#[derive(Default)]
struct Steps {
    /// Each queueing that no start has followed yet, the oldest first.
    waits: Vec<Wait>,
    /// Whether a start, or a cancelling, was heard of before its queueing.
    /// One at most, as a job that also runs unqueued (a nightly one) would
    /// then hide each later queueing.
    ahead: Option<Ahead>,
    /// Whether it has ever started or been cancelled.
    taken: bool,
    /// The processes that said it waits, and have yet to say it was queued.
    announced: BTreeSet<u64>,
}

/// A step of a job that came before the record that it was queued.
struct Ahead {
    /// The process that started the job, or cancelled it.
    pid: u64,
    /// Whether the job still runs there.
    runs: bool,
}

/// A job queued.
struct Wait {
    /// The process that queued it. One that queued it earlier may still list
    /// it, but a later queueing (to try it again) is not its own.
    pid: u64,
    /// When it falls due, if it was queued for later: until then it is a
    /// timer of the service's, not work.
    due_ms: Option<f64>,
    /// What the job is called.
    job: String,
}

impl Wait {
    fn is_due(&self, now_ms: f64) -> bool {
        self.due_ms.map_or(true, |due| due <= now_ms)
    }
}

impl Steps {
    fn queue(&mut self, wait: Wait) {
        // What was done with it already was done to this queueing, unless the
        // process that did it queues the job again since.
        let ahead = self.ahead.take();
        let its = ahead.is_some_and(|ahead| ahead.runs || ahead.pid != wait.pid);
        if !its || wait.due_ms.is_some() {
            self.waits.push(wait);
        }
    }

    /// Ends the queueing that a start most likely follows: the oldest that is
    /// due, or the first to fall due, as the clock may be on its way there.
    fn start(&mut self, pid: u64, now_ms: f64) {
        let due = self.waits.iter().position(|wait| wait.is_due(now_ms));
        let next = || {
            let later = self.waits.iter().enumerate();
            let later = later.min_by(|(_, a), (_, b)| {
                let due = |wait: &Wait| wait.due_ms.unwrap_or_default();
                due(a).total_cmp(&due(b))
            });
            later.map(|(at, _)| at)
        };
        let at = due.or_else(next);
        self.take(at, Ahead { pid, runs: true });
    }

    /// Ends the oldest queueing, due or not: the job was taken off the queue.
    fn cancel(&mut self, pid: u64) {
        let at = (!self.waits.is_empty()).then_some(0);
        self.take(at, Ahead { pid, runs: false });
    }

    fn take(&mut self, at: Option<usize>, ahead: Ahead) {
        self.taken = true;
        match at {
            Some(at) => drop(self.waits.remove(at)),
            None => self.ahead = Some(ahead),
        }
    }
}

/// The jobs among `items` that wait to run, and how often each is listed: a
/// process that queues one again may still list it from before.
fn waiting_jobs(items: &[ServiceWork]) -> BTreeMap<String, usize> {
    let jobs = items.iter();
    let jobs = jobs.filter(|w| w.kind == WorkKind::Job && w.queued == Some(true));
    let mut times = BTreeMap::new();
    jobs.for_each(|w| *times.entry(w.id.clone()).or_default() += 1);
    times
}

/// What `now` lists more often than `before`.
fn newly_listed<'a>(
    before: &'a BTreeMap<String, usize>,
    now: &'a BTreeMap<String, usize>,
) -> impl Iterator<Item = &'a String> {
    let listed_before = |id: &String| before.get(id).copied().unwrap_or_default();
    let more = now.iter();
    let more = more.filter(move |(id, times)| **times > listed_before(id));
    more.map(|(id, _)| id)
}

/// The queues that are being given jobs, among `items`, whose ids are not
/// known yet.
fn queuing_on(items: &[ServiceWork]) -> impl Iterator<Item = &str> {
    let messages = items.iter();
    let messages = messages.filter(|w| w.kind == WorkKind::Message && w.queued == Some(true));
    messages.map(|w| w.id.as_str())
}

impl Session {
    /// Whether another process than `pid` has the job `its` as work that it
    /// has yet to say it queued, or has said so in a message to be taken in.
    fn is_announced(&self, its: &(String, String), pid: u64) -> bool {
        let steps = self.jobs.get(its);
        let mut others = self.processes.iter();
        steps.is_some_and(|s| s.announced.iter().any(|by| *by != pid))
            || others.any(|((service, by), p)| {
                *service == its.0 && *by != pid && p.unread.contains_key(&its.1)
            })
    }

    /// Whether a process other than `pid` may be queuing the job `its`: one
    /// that puts jobs on `queue`, which names them itself and may just have
    /// named this one. Not if it was heard of.
    fn may_be_queuing(&self, its: &(String, String), queue: &str, pid: u64) -> bool {
        let heard = |s: &Steps| s.taken || s.ahead.is_some() || !s.waits.is_empty();
        if self.jobs.get(its).is_some_and(heard) {
            return false;
        }
        let others = self.processes.iter();
        let mut others = others.filter(|((service, by), _)| *service == its.0 && *by != pid);
        others.any(|(_, p)| p.queuing.get(queue).is_some_and(|q| !q.stuck))
    }

    /// Has no later start wait for what this one waited for from `began` on:
    /// the job itself, and what processes have put on `queue` all along.
    fn give_up_on(&mut self, its: &(String, String), queue: &str, began: Instant) {
        if let Some(steps) = self.jobs.get_mut(its) {
            steps.announced.clear();
        }
        let processes = self.processes.iter_mut();
        for (_, p) in processes.filter(|((service, _), _)| *service == its.0) {
            if let Some(queuing) = p.queuing.get_mut(queue) {
                queuing.stuck |= queuing.since <= began;
            }
        }
    }

    /// Whether `work`, of the process `pid`, is a job said to wait that has
    /// started or been cancelled since, as far as the records so far
    /// tell. The process that queued it may not know.
    fn has_started(&self, service: &str, pid: u64, work: &ServiceWork) -> bool {
        if work.kind != WorkKind::Job || work.queued != Some(true) {
            return false;
        }
        let steps = self.jobs.get(&(service.to_owned(), work.id.clone()));
        steps.is_some_and(|s| {
            let now = self.clock.position();
            let mut waits = s.waits.iter();
            s.taken && !waits.any(|wait| wait.pid == pid && wait.is_due(now))
        })
    }

    /// The jobs queued for later that have fallen due, for a service with
    /// workers to run them, whether or not a process lists them.
    fn fallen_due(&self) -> impl Iterator<Item = (&String, ServiceWork)> {
        let now = self.clock.position();
        let has_workers =
            |service: &String| self.services.get(service).is_some_and(|s| s.workers > 0);
        let jobs = self.jobs.iter();
        let jobs = jobs.filter(move |((service, _), _)| has_workers(service));
        jobs.filter_map(move |((service, id), steps)| {
            let mut later = steps.waits.iter().filter(|wait| wait.due_ms.is_some());
            let wait = later.find(|wait| wait.is_due(now))?;
            let work = ServiceWork {
                kind: WorkKind::Job,
                id: id.clone(),
                detail: Some(wait.job.clone()),
                periodic: None,
                queued: Some(true),
                trace_id: None,
            };
            Some((service, work))
        })
    }

    /// When each job queued for later falls due, of those that have not.
    fn falling_due(&self) -> impl Iterator<Item = f64> + '_ {
        let now = self.clock.position();
        let waits = self.jobs.values().flat_map(|steps| &steps.waits);
        waits
            .filter_map(|wait| wait.due_ms)
            .filter(move |due| *due > now)
    }

    /// Notes which jobs a process newly says wait, and which it no longer
    /// does.
    fn announce(
        &mut self,
        service: &str,
        pid: u64,
        before: &BTreeMap<String, usize>,
        now: &BTreeMap<String, usize>,
    ) {
        let clock = self.clock.position();
        for id in newly_listed(before, now) {
            let its = (service.to_owned(), id.clone());
            let steps = self.jobs.entry(its).or_default();
            // One queued for later is listed once it is due, long after it
            // was said to be queued. Listed before that, it is queued anew.
            let its = |wait: &Wait| wait.pid == pid && wait.is_due(clock);
            if !steps.waits.iter().any(its) {
                steps.announced.insert(pid);
            }
        }
        for id in before.keys().filter(|id| !now.contains_key(*id)) {
            if let Some(steps) = self.jobs.get_mut(&(service.to_owned(), id.clone())) {
                steps.announced.remove(&pid);
            }
        }
    }

    /// Keeps the jobs that wait after the process that queued them went, when
    /// `service` has workers to run them. Another queue may live in the
    /// process and go with it.
    fn keep_waiting(&mut self, service: &str, pid: u64, work: Option<Vec<ServiceWork>>) {
        if self.services.get(service).map_or(true, |s| s.workers == 0) {
            return;
        }
        for work in work.into_iter().flatten() {
            let waits = work.kind == WorkKind::Job && work.queued == Some(true);
            let known = |(of, by, w): &(String, u64, ServiceWork)| {
                of == service && *by == pid && w.id == work.id
            };
            if waits && !self.has_started(service, pid, &work) && !self.left.iter().any(known) {
                self.left.push((service.to_owned(), pid, work));
            }
        }
    }
}

struct State {
    sessions: BTreeMap<String, Session>,
    next_id: u64,
    next_conn: u64,
}

/// Accepts probes, or reads what one sends, while it is kept; dropping it
/// stops that.
#[derive(Debug)]
pub struct Listener(AbortHandle);

impl Drop for Listener {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The hub. Cloning it shares it.
#[derive(Clone)]
pub struct Hub {
    key: TokenKey,
    state: Arc<Mutex<State>>,
    events: mpsc::UnboundedSender<HubEvent>,
    changed: Arc<watch::Sender<u64>>,
    reply_timeout_ms: Arc<AtomicU64>,
}

/// Why a probe was refused: the close reason it is sent.
fn refuse(reason: impl Into<String>) -> Message {
    Message::Close(Some(CloseFrame {
        code: CloseCode::Policy,
        reason: reason.into().into(),
    }))
}

impl Hub {
    /// A hub whose tokens `key` signs. Its events arrive on the receiver.
    pub fn new(key: TokenKey) -> (Hub, mpsc::UnboundedReceiver<HubEvent>) {
        let (events, rx) = mpsc::unbounded_channel();
        let (changed, _) = watch::channel(0);
        let hub = Hub {
            key,
            state: Arc::new(Mutex::new(State {
                sessions: BTreeMap::new(),
                next_id: 0,
                next_conn: 0,
            })),
            events,
            changed: Arc::new(changed),
            reply_timeout_ms: Arc::new(AtomicU64::new(REPLY_TIMEOUT.as_millis() as u64)),
        };
        (hub, rx)
    }

    /// The key the hub admits probes with, for [`crate::Environment::with_probe`].
    pub fn key(&self) -> &TokenKey {
        &self.key
    }

    /// How long the probes have to answer a command; [`REPLY_TIMEOUT`]
    /// unless set.
    pub fn set_reply_timeout(&self, limit: Duration) {
        self.reply_timeout_ms
            .store(limit.as_millis() as u64, Ordering::Relaxed);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().expect("hub state")
    }

    /// Opens `session`, running `services`.
    pub fn open(&self, session: &str, clock: SessionClock, services: BTreeMap<String, Admits>) {
        self.lock().sessions.insert(
            session.to_string(),
            Session {
                clock,
                moving_to_ms: None,
                services,
                processes: BTreeMap::new(),
                jobs: BTreeMap::new(),
                left: Vec::new(),
                databases: BTreeMap::new(),
            },
        );
        self.notify();
    }

    /// Gives the databases of `session` that a probe knows only by their
    /// server's address, `host:port`, or by their file's path, the names they
    /// have in `spul.toml`.
    pub fn name_databases(&self, session: &str, names: BTreeMap<String, String>) {
        if let Some(session) = self.lock().sessions.get_mut(session) {
            session.databases = names;
        }
    }

    /// Closes `session`: its probes are disconnected.
    pub fn close(&self, session: &str) {
        let gone = self.lock().sessions.remove(session);
        if let Some(gone) = gone {
            for process in gone.processes.values() {
                let _ = process.commands.send(refuse("the session ended"));
            }
        }
        self.notify();
    }

    /// Ticks whenever any process's work changes or a process comes or goes.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    fn notify(&self) {
        self.changed.send_modify(|n| *n += 1);
    }

    /// The services and workers with a probe connected in `session`.
    pub fn connected(&self, session: &str) -> BTreeSet<Member> {
        let state = self.lock();
        state
            .sessions
            .get(session)
            .map(|s| {
                let processes = s.processes.iter();
                let member = |((service, _), p): (&(String, u64), &Process)| Member {
                    service: service.clone(),
                    worker: p.worker,
                };
                processes.map(member).collect()
            })
            .unwrap_or_default()
    }

    /// The pending work, leaving out periodic work and jobs that wait no
    /// more, of every process in `session`, by service. A process that has not yet reported its work
    /// shows as one item, `other` `first work report`.
    pub fn busy(&self, session: &str) -> Vec<(String, ServiceWork)> {
        let state = self.lock();
        let Some(s) = state.sessions.get(session) else {
            return Vec::new();
        };
        let mut busy = Vec::new();
        for ((service, pid), p) in &s.processes {
            match &p.work {
                None => busy.push((
                    service.clone(),
                    ServiceWork {
                        kind: WorkKind::Other,
                        id: "first work report".into(),
                        detail: Some(format!("process {pid} has not reported its work yet")),
                        periodic: None,
                        queued: None,
                        trace_id: None,
                    },
                )),
                Some(work) => busy.extend(
                    work.iter()
                        .filter(|w| w.periodic != Some(true) && !s.has_started(service, *pid, w))
                        .map(|w| (service.clone(), w.clone())),
                ),
            }
        }
        let left = s.left.iter();
        let left = left.filter(|(service, pid, w)| !s.has_started(service, *pid, w));
        busy.extend(left.map(|(service, _, w)| (service.clone(), w.clone())));
        for (service, job) in s.fallen_due() {
            let listed = |(of, w): &(String, ServiceWork)| {
                of == service && w.kind == WorkKind::Job && w.id == job.id
            };
            if !busy.iter().any(listed) {
                busy.push((service.clone(), job));
            }
        }
        busy
    }

    /// How many jobs run in each process of `session` that has any.
    pub fn running_jobs(&self, session: &str) -> BTreeMap<(String, u64), usize> {
        let state = self.lock();
        let processes = state.sessions.get(session).into_iter();
        let counts = processes.flat_map(|s| &s.processes).map(|(process, p)| {
            let work = p.work.iter().flatten();
            let running = work.filter(|w| w.kind == WorkKind::Job && w.queued != Some(true));
            (process.clone(), running.count())
        });
        counts.filter(|(_, count)| *count > 0).collect()
    }

    /// Whether every process in `session` is idle.
    pub fn idle(&self, session: &str) -> bool {
        self.busy(session).is_empty()
    }

    /// How many jobs of `session` are queued for later, and not yet due.
    pub fn jobs_for_later(&self, session: &str) -> usize {
        let state = self.lock();
        let s = state.sessions.get(session);
        s.map_or(0, |s| s.falling_due().count())
    }

    /// When the earliest timer of any process in `session`, or job queued for
    /// later, falls due.
    pub fn next_due(&self, session: &str) -> Option<f64> {
        let state = self.lock();
        let s = state.sessions.get(session)?;
        s.processes
            .values()
            .filter_map(|p| p.next_due_ms)
            .chain(s.falling_due())
            .reduce(f64::min)
    }

    /// Whether a worker of `service` has set a timer, which may be what
    /// starts the jobs that wait, or a heartbeat that has nothing to do with
    /// them.
    pub fn worker_has_timer(&self, session: &str, service: &str) -> bool {
        let state = self.lock();
        let Some(s) = state.sessions.get(session) else {
            return false;
        };
        let mut its = s.processes.iter().filter(|((of, _), _)| of == service);
        its.any(|(_, p)| p.worker.is_some() && p.next_due_ms.is_some())
    }

    /// Moves the clock of every process in `session` to `to_ms`, together,
    /// and waits for each to answer, all within one deadline. A refusal or
    /// a probe that does not answer in time is a tool error, and leaves the
    /// session's clock (which later processes start from) where it was.
    pub async fn advance(&self, session: &str, to_ms: f64) -> States {
        let moving = |to_ms| {
            if let Some(s) = self.lock().sessions.get_mut(session) {
                s.moving_to_ms = to_ms;
            }
        };
        moving(Some(to_ms));
        let states = self
            .ask(session, None, "move", |id| {
                ServiceProbeCommand::ClockAdvance { id, to_ms }
            })
            .await;
        moving(None);
        let states = states?;
        let mut waits = false;
        if let Some(s) = self.lock().sessions.get_mut(session) {
            waits = s.falling_due().any(|due| due <= to_ms);
            s.clock.now_ms = to_ms;
        }
        if waits {
            self.notify();
        }
        Ok(states)
    }

    /// Reads the clock of every process in `session`. A probe sends the
    /// work it has to report before it replies, so once this returns no
    /// work report sent before it is still on its way: settling asks this
    /// before it believes [`Hub::idle`].
    pub async fn now(&self, session: &str) -> States {
        self.ask(session, None, "read", |id| ServiceProbeCommand::ClockNow {
            id,
        })
        .await
    }

    /// Waits until every report the processes of one service had on their
    /// way has arrived, as [`Hub::now`] does for all of them.
    pub async fn caught_up(&self, session: &str, service: &str) -> ToolResult<()> {
        self.ask(session, Some(service), "read", |id| {
            ServiceProbeCommand::ClockNow { id }
        })
        .await
        .map(drop)
    }

    /// Sends every process in `session`, or only those of `service`, one
    /// command and collects their
    /// answers, all within one deadline. `verb` says in an error what a
    /// probe could not do to its clock.
    async fn ask(
        &self,
        session: &str,
        service: Option<&str>,
        verb: &str,
        command: impl FnOnce(u64) -> ServiceProbeCommand,
    ) -> States {
        let (id, waiting) = {
            let mut state = self.lock();
            let id = state.next_id;
            state.next_id += 1;
            let s = state.sessions.get_mut(session).ok_or_else(|| {
                ToolError::Internal(format!("no session {session} in the service hub"))
            })?;
            let command = serde_json::to_string(&command(id)).expect("a command");
            let mut waiting = Vec::new();
            let asked = |name: &str| service.map_or(true, |only| only == name);
            for ((service, pid), process) in s.processes.iter_mut() {
                if !asked(service) {
                    continue;
                }
                let (tx, rx) = oneshot::channel();
                process.replies.insert(id, tx);
                let _ = process.commands.send(Message::Text(command.clone().into()));
                waiting.push((service.clone(), *pid, rx));
            }
            (id, waiting)
        };
        let deadline =
            Instant::now() + Duration::from_millis(self.reply_timeout_ms.load(Ordering::Relaxed));
        let states = self.collect(waiting, verb, deadline).await;
        // Whatever happened, no process keeps waiting to answer this id.
        if let Some(s) = self.lock().sessions.get_mut(session) {
            for process in s.processes.values_mut() {
                process.replies.remove(&id);
            }
        }
        states
    }

    async fn collect(
        &self,
        waiting: Vec<(String, u64, Reply)>,
        verb: &str,
        deadline: Instant,
    ) -> States {
        let mut states = Vec::new();
        for (service, pid, rx) in waiting {
            let result = match timeout_at(deadline, rx).await {
                Ok(Ok(Ok(value))) => value,
                Ok(Ok(Err(e))) => {
                    return Err(ToolError::Internal(format!(
                        "service {service} (pid {pid}) could not {verb} its clock: {e}"
                    )))
                }
                Ok(Err(_)) => continue, // It went away: nothing left to move.
                Err(_) => {
                    return Err(ToolError::Internal(format!(
                        "service {service} (pid {pid}) did not {verb} its clock in time"
                    )))
                }
            };
            let clock: ProbeClockState = serde_json::from_value(result).map_err(|e| {
                ToolError::Internal(format!(
                    "service {service} (pid {pid}) answered a clock command with {e}"
                ))
            })?;
            states.push((service, pid, clock));
        }
        Ok(states)
    }

    /// Accepts probes on `addr` for as long as the returned [`Listener`] is
    /// kept; returns the URL they connect to (`SPUL_PROBE_URL`).
    pub async fn listen(&self, addr: SocketAddr) -> std::io::Result<(String, Listener)> {
        let listener = TcpListener::bind(addr).await?;
        let url = format!("ws://{}/probe", listener.local_addr()?);
        let hub = self.clone();
        let task = tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, _)) => {
                        let hub = hub.clone();
                        tokio::spawn(async move { hub.serve(stream).await });
                    }
                    // Out of file descriptors, say: try again shortly.
                    Err(_) => sleep(Duration::from_millis(50)).await,
                }
            }
        });
        Ok((url, Listener(task.abort_handle())))
    }

    /// Serves one probe's connection until it closes.
    pub async fn serve(&self, stream: TcpStream) {
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_MESSAGE))
            .max_frame_size(Some(MAX_MESSAGE));
        let accepted = timeout(
            HELLO_TIMEOUT,
            tokio_tungstenite::accept_async_with_config(stream, Some(config)),
        )
        .await;
        let Ok(Ok(socket)) = accepted else {
            return;
        };
        let (mut sink, mut source) = socket.split();
        let hello = match timeout(HELLO_TIMEOUT, next_text(&mut source)).await {
            Ok(Some(text)) => text,
            _ => {
                let _ = sink.send(refuse("no hello")).await;
                return;
            }
        };
        let (session, member, pid, welcome) = match self.admit(&hello) {
            Ok(admitted) => admitted,
            Err(reason) => {
                let _ = sink.send(refuse(reason)).await;
                let _ = sink.close().await;
                return;
            }
        };
        let Member { service, worker } = member;
        let (tx, mut rx) = mpsc::unbounded_channel::<Message>();
        let conn = {
            let mut state = self.lock();
            let conn = state.next_conn;
            state.next_conn += 1;
            let Some(s) = state.sessions.get_mut(&session) else {
                return;
            };
            // A later hello from the same process (one that ran exec, which
            // keeps its pid) takes the place of its earlier connection. The
            // earlier one is closed, and its pending replies end with it.
            let earlier = s.processes.insert(
                (service.clone(), pid),
                Process {
                    worker,
                    conn,
                    work: None,
                    queuing: BTreeMap::new(),
                    next_due_ms: None,
                    commands: tx.clone(),
                    replies: BTreeMap::new(),
                    listed: BTreeMap::new(),
                    unread: BTreeMap::new(),
                    heard: BTreeMap::new(),
                    silent: false,
                },
            );
            if let Some(earlier) = earlier {
                // A command it has not answered fails: the process did not
                // carry it out, and the later connection was welcomed with
                // the clock as it was before.
                const REPLACED: &str = "replaced by a later connection from the same process";
                for (_, reply) in earlier.replies {
                    let _ = reply.send(Err(REPLACED.into()));
                }
                let _ = earlier.commands.send(refuse(REPLACED));
                s.keep_waiting(&service, pid, earlier.work);
            }
            conn
        };
        let _ = tx.send(Message::Text(welcome.into()));
        let _ = self.events.send(HubEvent::Connected {
            session: session.clone(),
            service: service.clone(),
            pid,
        });
        self.notify();
        let writer = tokio::spawn(async move {
            while let Some(message) = rx.recv().await {
                let close = matches!(message, Message::Close(_));
                if sink.send(message).await.is_err() || close {
                    break;
                }
            }
            let _ = sink.close().await;
        });
        // Read on while a job's start is held back: it may be what another
        // process's held start waits to hear.
        let (read, mut texts) = mpsc::unbounded_channel();
        let reader = {
            let (hub, session, service) = (self.clone(), session.clone(), service.clone());
            tokio::spawn(async move {
                while let Some(text) = next_text(&mut source).await {
                    let new = hub.read(&session, &service, pid, conn, &text);
                    if read.send((text, new)).is_err() {
                        break;
                    }
                }
                hub.with_process(&session, &service, pid, conn, |process| {
                    process.heard.clear();
                    process.silent = true;
                    process.queuing.clear();
                });
                hub.notify();
            })
        };
        let _reader = Listener(reader.abort_handle());
        while let Some((text, new)) = texts.recv().await {
            self.queued_first(&session, &service, pid, &text).await;
            let received = self.receive(&session, &service, pid, conn, &text);
            self.taken_in(&session, &service, pid, conn, &new);
            if let Err(reason) = received {
                if let Some(reason) = reason {
                    let _ = tx.send(refuse(reason));
                    let _ = timeout(Duration::from_secs(1), writer).await;
                } else {
                    writer.abort();
                }
                return self.gone(session, service, pid, conn);
            }
        }
        writer.abort();
        self.gone(session, service, pid, conn);
    }

    /// Forgets a connection that has ended; its pending replies end with it.
    /// One a later connection from the same process replaced is already
    /// forgotten, and its end is not the process's.
    fn gone(&self, session: String, service: String, pid: u64, conn: u64) {
        let current = {
            let mut state = self.lock();
            let key = (service.clone(), pid);
            match state.sessions.get_mut(&session) {
                Some(s) if s.processes.get(&key).is_some_and(|p| p.conn == conn) => {
                    let gone = s.processes.remove(&key).expect("found above");
                    s.jobs.values_mut().for_each(|steps| {
                        steps.announced.remove(&pid);
                    });
                    s.keep_waiting(&service, pid, gone.work);
                    true
                }
                _ => false,
            }
        };
        if !current {
            return;
        }
        let _ = self.events.send(HubEvent::Disconnected {
            session,
            service,
            pid,
        });
        self.notify();
    }

    /// Checks `hello`; returns the session, what of the service it is in, the
    /// pid and the `welcome` to send, or why the probe is refused.
    fn admit(&self, hello: &str) -> Result<(String, Member, u64, String), String> {
        let Ok(ServiceProbeMessage::Hello {
            protocol,
            service,
            pid,
            token,
            ..
        }) = serde_json::from_str(hello)
        else {
            return Err("the first message must be hello".into());
        };
        if protocol != 1 {
            return Err(format!(
                "protocol {protocol} is not one this daemon speaks (1)"
            ));
        }
        let mut state = self.lock();
        let found = state.sessions.iter().find_map(|(id, s)| {
            let workers = 0..s.services.get(&service)?.workers;
            let workers = workers.map(|worker| Member::worker(&service, worker));
            let mut members = std::iter::once(Member::start(&service)).chain(workers);
            let member = members.find(|member| self.key.verify(&token, id, member))?;
            Some((id.clone(), member))
        });
        let Some((session, member)) = found else {
            return Err(format!("the token is not one for service {service}"));
        };
        let s = state.sessions.get_mut(&session).expect("found above");
        let welcome = ServiceProbeCommand::Welcome {
            session: session.clone(),
            clock: s.clock.clock,
            now_ms: s.clock.now_ms,
            seed: seed_for(s.clock.seed, &member),
            periodic: s.services[&service].periodic.clone(),
        };
        Ok((
            session,
            member,
            pid,
            serde_json::to_string(&welcome).expect("welcome"),
        ))
    }

    /// Counts a job's step, if it is one that decides whether it waits.
    fn count(&self, session: &str, service: &str, pid: u64, body: &ServiceBody) {
        let ServiceBody::Job {
            phase,
            queue,
            job,
            id,
            due_ms,
            ..
        } = body
        else {
            return;
        };
        {
            let mut state = self.lock();
            let Some(s) = state.sessions.get_mut(session) else {
                return;
            };
            let now = s.clock.position();
            let its = (service.to_owned(), format!("{queue} {id}"));
            let steps = s.jobs.entry(its).or_default();
            match phase {
                JobPhase::Queued => {
                    steps.announced.remove(&pid);
                    steps.queue(Wait {
                        pid,
                        due_ms: *due_ms,
                        job: job.clone(),
                    });
                }
                JobPhase::Started => steps.start(pid, now),
                JobPhase::Cancelled => steps.cancel(pid),
                JobPhase::Finished | JobPhase::Failed => {
                    if let Some(ahead) = steps.ahead.as_mut().filter(|ahead| ahead.pid == pid) {
                        ahead.runs = false;
                    }
                    return;
                }
            }
            let mut left = std::mem::take(&mut s.left);
            left.retain(|(service, pid, work)| !s.has_started(service, *pid, work));
            s.left = left;
        }
        self.notify();
    }

    /// Notes what other processes may wait to hear of a message as soon as it
    /// is read, which can be before it is taken in: the queues it says are
    /// being given jobs, that it answers [`Hub::all_heard`], and the jobs it
    /// newly says wait or were queued, which it returns.
    fn read(&self, session: &str, service: &str, pid: u64, conn: u64, text: &str) -> Vec<String> {
        let tells = ["\"work\"", "\"queued\"", "\"reply\""];
        if !tells.iter().any(|word| text.contains(word)) {
            return Vec::new();
        }
        let message = serde_json::from_str(text);
        let mut was_queuing = false;
        let new = self.with_process(session, service, pid, conn, |process| {
            let new: Vec<_> = match message {
                Ok(ServiceProbeMessage::Work { items, .. }) => {
                    was_queuing = !process.queuing.is_empty();
                    let queues: BTreeSet<_> = queuing_on(&items).collect();
                    process.queuing.retain(|q, _| queues.contains(q.as_str()));
                    for queue in queues {
                        let queuing = process.queuing.entry(queue.to_owned());
                        queuing.or_insert_with(|| Queuing {
                            since: Instant::now(),
                            stuck: false,
                        });
                    }
                    let listed = waiting_jobs(&items);
                    let new = newly_listed(&process.listed, &listed).cloned().collect();
                    process.listed = listed;
                    new
                }
                Ok(ServiceProbeMessage::Record {
                    body:
                        ServiceBody::Job {
                            phase: JobPhase::Queued,
                            queue,
                            id,
                            ..
                        },
                    ..
                }) => vec![format!("{queue} {id}")],
                Ok(ServiceProbeMessage::Reply { id, .. }) => {
                    process.silent = false;
                    if let Some(heard) = process.heard.remove(&id) {
                        let _ = heard.send(());
                    }
                    Vec::new()
                }
                _ => Vec::new(),
            };
            for id in &new {
                *process.unread.entry(id.clone()).or_default() += 1;
            }
            new
        });
        // A start may have waited for the end of that.
        if was_queuing {
            self.notify();
        }
        new.unwrap_or_default()
    }

    /// The message that newly said of the jobs `new` that they wait, or were
    /// queued, has been taken in.
    fn taken_in(&self, session: &str, service: &str, pid: u64, conn: u64, new: &[String]) {
        if new.is_empty() {
            return;
        }
        self.with_process(session, service, pid, conn, |process| {
            for id in new {
                if let Some(times) = process.unread.get_mut(id) {
                    *times -= 1;
                    if *times == 0 {
                        process.unread.remove(id);
                    }
                }
            }
        });
        self.notify();
    }

    /// Does `with` to a process, if `conn` is still its connection.
    fn with_process<T>(
        &self,
        session: &str,
        service: &str,
        pid: u64,
        conn: u64,
        with: impl FnOnce(&mut Process) -> T,
    ) -> Option<T> {
        let mut state = self.lock();
        let processes = &mut state.sessions.get_mut(session)?.processes;
        let process = processes.get_mut(&(service.to_owned(), pid))?;
        (process.conn == conn).then(|| with(process))
    }

    /// Waits until all that the other processes of `service` have sent so far
    /// has been read, or until `until`. One that let this run out before is
    /// not waited for again until it answers something.
    async fn all_heard(&self, session: &str, service: &str, pid: u64, until: Instant) {
        let (id, asked) = {
            let mut state = self.lock();
            let id = state.next_id;
            state.next_id += 1;
            let Some(s) = state.sessions.get_mut(session) else {
                return;
            };
            let command = serde_json::to_string(&ServiceProbeCommand::ClockNow { id });
            let command = command.expect("a command");
            let mut asked = Vec::new();
            for ((of, other), process) in s.processes.iter_mut() {
                if of != service || *other == pid || process.silent {
                    continue;
                }
                let (tx, rx) = oneshot::channel();
                process.heard.retain(|_, heard| !heard.is_closed());
                process.heard.insert(id, tx);
                let _ = process.commands.send(Message::Text(command.clone().into()));
                asked.push((*other, process.conn, rx));
            }
            (id, asked)
        };
        for (other, conn, heard) in asked {
            // One that went away has nothing more to say.
            if timeout_at(until, heard).await.is_err() {
                self.with_process(session, service, other, conn, |process| {
                    process.silent = process.heard.remove(&id).is_some();
                });
            }
        }
    }

    /// Holds back a message that says a job started until another process has
    /// said that it queued it, if that one has the job as work already, or is
    /// queuing one that this may be: a worker can be quicker than the process
    /// that queued the job, and the timeline would then have them in an order
    /// that differs between runs.
    ///
    /// Each process has a connection of its own, so that one may have said so
    /// before the start and still be read after it. If nobody is known to
    /// have queued the job, the others are first asked for all they have sent.
    async fn queued_first(&self, session: &str, service: &str, pid: u64, text: &str) {
        if !text.contains("\"started\"") {
            return;
        }
        let Ok(ServiceProbeMessage::Record {
            body:
                ServiceBody::Job {
                    phase: JobPhase::Started,
                    queue,
                    id,
                    ..
                },
            ..
        }) = serde_json::from_str(text)
        else {
            return;
        };
        let its = (service.to_owned(), format!("{queue} {id}"));
        let being_queued = || {
            let state = self.lock();
            let s = state.sessions.get(session);
            s.is_some_and(|s| s.is_announced(&its, pid) || s.may_be_queuing(&its, &queue, pid))
        };
        let known = || {
            let state = self.lock();
            state.sessions.get(session).is_some_and(|s| {
                // The clock may be on its way to the time the job is due.
                let now = s.clock.position().max(s.moving_to_ms.unwrap_or(f64::MIN));
                let steps = s.jobs.get(&its);
                let queued =
                    steps.is_some_and(|steps| steps.waits.iter().any(|wait| wait.is_due(now)));
                queued || s.is_announced(&its, pid)
            })
        };
        let mut changes = self.changes();
        let began = Instant::now();
        let until = began + QUEUED_FIRST;
        if !known() {
            let mut changes = self.changes();
            let is_known = async { while !known() && changes.changed().await.is_ok() {} };
            tokio::select! {
                () = self.all_heard(session, service, pid, until) => {}
                () = is_known => {}
            }
        }
        while being_queued() {
            if !matches!(timeout_at(until, changes.changed()).await, Ok(Ok(()))) {
                // It never will, and holds up no later start.
                let mut state = self.lock();
                if let Some(session) = state.sessions.get_mut(session) {
                    session.give_up_on(&its, &queue, began);
                }
                return;
            }
        }
    }

    /// Takes one message from a probe. `Err` ends the connection, with a
    /// reason to send when there is one.
    fn receive(
        &self,
        session: &str,
        service: &str,
        pid: u64,
        conn: u64,
        text: &str,
    ) -> Result<(), Option<String>> {
        {
            // A connection whose session closed (or was opened again since)
            // speaks for nothing any more.
            let state = self.lock();
            let current = state
                .sessions
                .get(session)
                .and_then(|s| s.processes.get(&(service.to_string(), pid)));
            if current.map_or(true, |p| p.conn != conn) {
                return Err(None);
            }
        }
        let Ok(message) = serde_json::from_str::<ServiceProbeMessage>(text) else {
            let _ = self.events.send(HubEvent::Log {
                session: session.into(),
                service: service.into(),
                level: LogLevel::Warn,
                text: format!(
                    "the probe sent a message the contract does not have: {}",
                    truncate(text)
                ),
            });
            return Ok(());
        };
        let event = |e: HubEvent| {
            let _ = self.events.send(e);
        };
        match message {
            ServiceProbeMessage::Hello { .. } => return Err(Some("hello was already sent".into())),
            ServiceProbeMessage::Work { items, next_due_ms } => {
                let mut state = self.lock();
                if let Some(s) = state.sessions.get_mut(session) {
                    if let Some(p) = s.processes.get_mut(&(service.to_string(), pid)) {
                        let waiting = waiting_jobs(&items);
                        let before = p.work.replace(items).unwrap_or_default();
                        p.next_due_ms = next_due_ms;
                        s.announce(service, pid, &waiting_jobs(&before), &waiting);
                    }
                }
                drop(state);
                self.notify();
            }
            ServiceProbeMessage::Record { origin, mut body } => {
                if let ServiceBody::Query { database, .. } = &mut body {
                    let state = self.lock();
                    if let Some(s) = state.sessions.get(session) {
                        let dir = s.services.get(service).and_then(|s| s.dir.as_deref());
                        if let Some(name) = name_of(database, &s.databases, dir) {
                            *database = name;
                        }
                    }
                }
                if origin.process == format!("service:{service}") {
                    self.count(session, service, pid, &body);
                    event(HubEvent::Record {
                        session: session.into(),
                        service: service.into(),
                        origin,
                        body,
                    });
                }
            }
            ServiceProbeMessage::Escaped { api, detail } => event(HubEvent::Escaped {
                session: session.into(),
                service: service.into(),
                api,
                detail,
            }),
            ServiceProbeMessage::Blocked { host, port } => event(HubEvent::Blocked {
                session: session.into(),
                service: service.into(),
                host,
                port,
            }),
            ServiceProbeMessage::Log { level, text } => event(HubEvent::Log {
                session: session.into(),
                service: service.into(),
                level,
                text,
            }),
            ServiceProbeMessage::Reply { id, result, error } => {
                let reply = {
                    let mut state = self.lock();
                    state
                        .sessions
                        .get_mut(session)
                        .and_then(|s| s.processes.get_mut(&(service.to_string(), pid)))
                        .and_then(|p| p.replies.remove(&id))
                };
                if let Some(reply) = reply {
                    let _ = reply.send(match (result, error) {
                        (_, Some(e)) => Err(e),
                        (Some(v), None) => Ok(v),
                        (None, None) => Err("a reply with neither result nor error".into()),
                    });
                }
            }
        }
        Ok(())
    }
}

/// The seed `member` draws its random numbers from. Each service and each of
/// its workers has its own: with the same one, two of them would make the
/// same ids. Tapes hold ids made from it, so it has to be the same in every
/// build of Spul and on every machine.
fn seed_for(world: u32, member: &Member) -> u32 {
    // The 32-bit FNV-1a hash.
    let service = member.service.bytes().fold(0x811C_9DC5_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    // An odd number, so that no two workers of a service share a seed.
    const APART: u32 = 0x9E37_79B9;
    let nth = member.worker.map_or(0, |worker| worker as u32 + 1);
    world
        .wrapping_add(service)
        .wrapping_add(nth.wrapping_mul(APART))
}

async fn next_text<S>(source: &mut S) -> Option<String>
where
    S: futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    while let Some(message) = source.next().await {
        match message {
            Ok(Message::Text(text)) => return Some(text.to_string()),
            Ok(Message::Close(_)) | Err(_) => return None,
            Ok(_) => continue,
        }
    }
    None
}

fn truncate(text: &str) -> String {
    text.chars().take(200).collect()
}
