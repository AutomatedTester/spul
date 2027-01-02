//! The real dispatcher: sessions, run ids, byte budgets and routing to an
//! [`Engine`].

use std::{
    collections::{HashMap, HashSet},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};
use spul_protocol::{
    codes::ErrorCode,
    protocol::{
        ActPerformParams, ActPerformResult, Capability, DivergeParams, Error, ErrorKind,
        HandleReadParams, HttpSendParams, ItemOutcome, Method, NextCall, Node, Outcome,
        RequestListParams, RequestListResult, RunItem, RunPoint, RunResult, SentRequest,
        SessionClient, SessionForkParams, SessionForkResult, SessionNewParams, SessionNewResult,
        SessionPromoteParams, SessionPromoteResult, SessionRef, SessionSnapshot, Shard,
        TimelineQueryParams, TreeGetParams, TreeOp,
    },
    timeline::{Event, Stream},
};

use crate::{
    bound::{self, DEFAULT_MAX_BYTES},
    capability_denied,
    engine::{Engine, EngineResult, ForkPoint, KeptRun, Sent, Session},
    handle::{Handle, Part, Stash},
    promote::{self, Header, Step},
    Dispatch,
};

struct Entry {
    session: Session,
    /// Held for the length of each call on this session, so calls on one
    /// session never interleave. Calls on different sessions run side by side.
    turn: Arc<tokio::sync::Mutex<()>>,
    /// Set, while holding `turn`, once the session has ended. A call that
    /// found this entry before `session.end` removed it sees this after
    /// taking its turn, and stops.
    ended: AtomicBool,
    /// The calls a promoted test repeats, in order ([`promote::kept`]).
    steps: Mutex<Vec<Step>>,
    /// The snapshot the engine restored as the session started.
    start: Option<String>,
    /// The seq after the last event a step was seen to end on.
    next_seq: Mutex<u64>,
}

type Sessions = Arc<Mutex<HashMap<String, Arc<Entry>>>>;

/// Owns sessions and run ids, and hands the work to an [`Engine`].
pub struct Daemon {
    engine: Arc<dyn Engine>,
    sessions: Sessions,
    /// Distinguishes this daemon's ids from an earlier daemon's, and from
    /// another daemon's started in the same millisecond (several can share
    /// one timeline store, as the e2e suite's do).
    epoch: String,
    counter: AtomicU64,
    /// The rest of every list a reply cut, for `handle.read`.
    stash: Stash,
    /// The most any session may be granted (`spul up --capabilities`).
    ceiling: Vec<Capability>,
    /// What the session that made each run was granted, kept after the
    /// session ends so its run can still be forked.
    runs: Arc<Mutex<Runs>>,
}

/// The most runs whose grant the daemon remembers. Past this the oldest
/// is forgotten, and forking it goes by what the engine kept beside it,
/// like any run this daemon did not start.
pub const REMEMBERED_RUNS: usize = 4096;

/// What each run's session was granted, oldest first.
#[derive(Default)]
struct Runs {
    grants: HashMap<String, Vec<Capability>>,
    /// The runs of browserless sessions: their forks are browserless too.
    browserless: HashSet<String>,
    /// Each finished run's test and steps, set when its session ends.
    steps: HashMap<String, Arc<Finished>>,
    order: std::collections::VecDeque<String>,
}

/// What forking a finished run needs: the test it ran, whose world and
/// tape a fork starts in, and the steps a fork replays.
struct Finished {
    test: Option<String>,
    /// The snapshot the engine restored when the session started, which
    /// no step records.
    start: Option<String>,
    steps: Vec<Step>,
}

impl Runs {
    fn insert(&mut self, run: String, grant: Vec<Capability>, client: SessionClient) {
        if client == SessionClient::None {
            self.browserless.insert(run.clone());
        }
        if self.grants.insert(run.clone(), grant).is_none() {
            self.order.push_back(run);
        }
        while self.order.len() > REMEMBERED_RUNS {
            if let Some(old) = self.order.pop_front() {
                self.grants.remove(&old);
                self.steps.remove(&old);
                self.browserless.remove(&old);
            }
        }
    }
}

/// `wanted` (all when absent) under `ceiling`, in [`Capability::ALL`]'s order.
fn grant(wanted: Option<&[Capability]>, ceiling: &[Capability]) -> Vec<Capability> {
    Capability::ALL
        .into_iter()
        .filter(|c| ceiling.contains(c))
        .filter(|c| match wanted {
            Some(w) => w.contains(c),
            None => true,
        })
        .collect()
}

impl Daemon {
    pub fn new(engine: impl Engine) -> Self {
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        // Daemons in one process (an in-process daemon beside spul up's,
        // or tests) can start in the same millisecond: the second and later
        // say which they are, so their ids never collide in a shared store.
        static STARTED: AtomicU64 = AtomicU64::new(0);
        let nth = STARTED.fetch_add(1, Ordering::Relaxed);
        let epoch = match nth {
            0 => format!("{millis:x}p{:x}", std::process::id()),
            n => format!("{millis:x}n{n:x}p{:x}", std::process::id()),
        };
        Daemon {
            engine: Arc::new(engine),
            sessions: Arc::new(Mutex::new(HashMap::new())),
            stash: Stash::new(&epoch),
            epoch,
            counter: AtomicU64::new(0),
            ceiling: Capability::ALL.to_vec(),
            runs: Arc::new(Mutex::new(Runs::default())),
        }
    }

    /// Stops the engine: call it before the process exits, so that what
    /// the engine keeps warm is closed cleanly.
    pub async fn shutdown(&self) {
        self.engine.shutdown().await;
    }

    /// Grants no session more than `ceiling`, whatever it asks for.
    pub fn with_ceiling(mut self, ceiling: Vec<Capability>) -> Self {
        self.ceiling = ceiling;
        self
    }

    fn next_id(&self, kind: &str) -> String {
        let n = self.counter.fetch_add(1, Ordering::Relaxed) + 1;
        format!("{kind}-{}-{n}", self.epoch)
    }

    fn entry(&self, id: &str) -> EngineResult<Arc<Entry>> {
        self.sessions
            .lock()
            .expect("session map lock")
            .get(id)
            .cloned()
            .ok_or_else(|| unknown_session(id))
    }

    /// Session set-up and tear-down run on their own task, so a caller that
    /// disconnects halfway cannot leave the engine holding a session the
    /// daemon has forgotten.
    async fn session_new(&self, params: SessionNewParams) -> EngineResult<Value> {
        let capabilities = grant(params.capabilities.as_deref(), &self.ceiling);
        let client = params.client.unwrap_or(SessionClient::Browser);
        if client == SessionClient::None && params.test.is_none() {
            return Err(Error::new(
                ErrorKind::InvalidParams,
                "a browserless session needs test: the test's world names the slice it runs",
            ));
        }
        let (session, snapshot) = self
            .open(params.test, client, capabilities, None, params.dep_hash)
            .await?;
        let probe = self.engine.probe(&session);
        to_value(SessionNewResult {
            session: session.id.clone(),
            run: Some(session.run.clone()),
            snapshot,
            capabilities: Some(session.capabilities),
            platform: None,
            client: (client != SessionClient::Browser).then_some(client),
            probe,
        })
    }

    /// Starts a session granted `capabilities`, on its own task so a caller
    /// that disconnects halfway cannot leave the engine holding a session
    /// the daemon has forgotten.
    async fn open(
        &self,
        test: Option<String>,
        client: SessionClient,
        capabilities: Vec<Capability>,
        fork: Option<ForkPoint>,
        dep_hash: Option<String>,
    ) -> EngineResult<(Session, Option<SessionSnapshot>)> {
        let session = Session {
            id: self.next_id("s"),
            run: self.next_id("r"),
            test,
            client,
            capabilities,
            fork,
            dep_hash,
        };
        let engine = self.engine.clone();
        let sessions = self.sessions.clone();
        let started = session.clone();
        // A session can wait long for its turn on a port. If nobody waits for
        // it any more, nobody would end it either.
        let mut caller = Caller {
            gone: Arc::default(),
            session: session.id.clone(),
            sessions: self.sessions.clone(),
            engine: self.engine.clone(),
            runs: self.runs.clone(),
        };
        let gone = caller.gone.clone();
        let runs = self.runs.clone();
        let snapshot = detached(async move {
            let snapshot = engine.session_started(&started).await?;
            let entry = Arc::new(Entry {
                session: started,
                turn: Arc::default(),
                ended: AtomicBool::new(false),
                steps: Mutex::new(Vec::new()),
                start: snapshot
                    .as_ref()
                    .filter(|s| s.restored)
                    .map(|s| s.id.clone()),
                next_seq: Mutex::new(0),
            });
            let id = entry.session.id.clone();
            let unwanted = {
                let mut sessions = sessions.lock().expect("session map lock");
                sessions.insert(id.clone(), entry);
                gone.load(Ordering::SeqCst)
                    .then(|| sessions.remove(&id))
                    .flatten()
            };
            if let Some(entry) = unwanted {
                end(engine, runs, entry).await?;
            }
            Ok(snapshot)
        })
        .await;
        caller.session.clear();
        let snapshot = snapshot?;
        self.runs.lock().expect("run map lock").insert(
            session.run.clone(),
            session.capabilities.clone(),
            session.client,
        );
        Ok((session, snapshot))
    }

    /// How many runs' grants the daemon remembers.
    pub fn known_runs(&self) -> usize {
        self.runs.lock().expect("run map lock").grants.len()
    }

    /// A `capability_denied` error, from the daemon or its engine, whose
    /// next call asks for more than the ceiling would grant suggests
    /// nothing, and says why instead.
    fn held_to_ceiling(&self, mut error: Error) -> Error {
        if error.data.kind != ErrorKind::CapabilityDenied {
            return error;
        }
        let ceiling: Vec<Value> = self.ceiling.iter().map(|c| json!(c)).collect();
        let before = error.data.next.len();
        error.data.next.retain(|next| {
            let asked = next
                .params
                .as_ref()
                .and_then(|p| p.get("capabilities"))
                .and_then(Value::as_array);
            match (next.method, asked) {
                (Method::SessionNew | Method::SessionFork, Some(asked)) => {
                    asked.iter().all(|c| ceiling.contains(c))
                }
                _ => true,
            }
        });
        if error.data.next.len() < before {
            let names: Vec<&str> = ceiling.iter().filter_map(Value::as_str).collect();
            error.message = format!(
                "{}; this daemon grants at most [{}] (spul up --capabilities)",
                error.message,
                names.join(", ")
            );
        }
        error
    }

    async fn session_end(&self, params: SessionRef) -> EngineResult<Value> {
        let entry = self
            .sessions
            .lock()
            .expect("session map lock")
            .remove(&params.session)
            .ok_or_else(|| unknown_session(&params.session))?;
        detached(end(self.engine.clone(), self.runs.clone(), entry)).await?;
        Ok(json!({}))
    }

    /// Ends every session, as its client would: for clients that are gone.
    pub async fn end_sessions(&self) {
        let left: Vec<_> = {
            let mut sessions = self.sessions.lock().expect("session map lock");
            sessions.drain().map(|(_, entry)| entry).collect()
        };
        for entry in left {
            let _ = detached(end(self.engine.clone(), self.runs.clone(), entry)).await;
        }
    }

    async fn tree_get(&self, session: &Session, params: TreeGetParams) -> EngineResult<Value> {
        let (version, whole) = self.engine.tree(session).await?;
        let (start, offset) = match &params.handle {
            None => (&whole, 0),
            Some(handle) => {
                let stale = || {
                    Error::new(
                        ErrorKind::NotFound,
                        format!(
                            "handle {handle:?} is not in this session's tree version {version}"
                        ),
                    )
                    .with_next(vec![NextCall {
                        method: Method::TreeGet,
                        params: Some(json!({"session": session.id})),
                        why: Some("read the tree as it is now".into()),
                    }])
                };
                let (node, offset) = match Handle::parse(handle) {
                    Some(Handle::Tree {
                        session: of,
                        version: at,
                        node,
                        offset,
                    }) if of == session.id && at == version => (node, offset),
                    _ => return Err(stale()),
                };
                (subtree(&whole, &node, offset).ok_or_else(stale)?, offset)
            }
        };
        let mk = tree_handles(&session.id, version);
        to_value(bound::tree_with(
            version,
            start,
            offset,
            params.depth,
            params.max_bytes,
            &mk,
        ))
    }

    /// A fork may do no more than the session that made its run, which
    /// must have been granted `fork`. A run this daemon did not record is
    /// forked from what the engine kept beside it (held to that session's
    /// grants and this daemon's ceiling); with nothing kept it is checked
    /// against the ceiling, then not found.
    async fn session_fork(&self, params: SessionForkParams) -> EngineResult<Value> {
        let here = self
            .runs
            .lock()
            .expect("run map lock")
            .grants
            .get(&params.run)
            .cloned();
        // A run another daemon made, kept beside it: no fork of it gets
        // more than its session had, nor more than this daemon's ceiling.
        let kept = match here {
            Some(_) => None,
            None => self.engine.kept_run(&params.run).await?,
        };
        let parent = match (here, &kept) {
            (Some(grants), _) => grants,
            (None, Some(kept)) => grant(Some(&kept.capabilities), &self.ceiling),
            (None, None) => self.ceiling.clone(),
        };
        if !parent.contains(&Capability::Fork) {
            return Err(capability_denied(
                &[Capability::Fork],
                &parent,
                &format!("session.fork branches from run {:?}", params.run),
            ));
        }
        let wanted = params.capabilities.as_deref().unwrap_or(&parent);
        let beyond: Vec<Capability> = Capability::ALL
            .into_iter()
            .filter(|c| wanted.contains(c) && !parent.contains(c))
            .collect();
        if !beyond.is_empty() {
            return Err(capability_denied(
                &beyond,
                &parent,
                &format!(
                    "a fork of run {:?} is granted no more than the session that made it",
                    params.run
                ),
            ));
        }
        let granted = grant(Some(wanted), &parent);
        let kept_browserless = kept.as_ref().is_some_and(|k| k.browserless);
        let finished = self.finished_steps(&params.run, kept)?;
        let point = ForkPoint {
            run: params.run.clone(),
            seq: params.seq,
        };
        let mut replay = Vec::new();
        for step in finished.steps.iter().filter(|s| s.replayed()) {
            match step.end {
                Some(end) if end <= params.seq => replay.push(step.clone()),
                Some(_) => break,
                None => {
                    return Err(Error::new(
                        ErrorKind::ToolError,
                        format!(
                            "cannot fork run {:?}: the engine did not say where its {} call ended",
                            params.run,
                            step.method.as_str()
                        ),
                    ))
                }
            }
        }
        // A run that started from its test's snapshot replays from it.
        if let Some(id) = &finished.start {
            replay.insert(
                0,
                Step {
                    method: Method::SnapshotRestore,
                    params: json!({ "id": id }),
                    end: Some(0),
                    failed: false,
                },
            );
        }
        // Start from the nearest snapshot at or before the point: what came
        // before it does not reach the restored state.
        if let Some(at) = replay
            .iter()
            .rposition(|s| s.method == Method::SnapshotRestore)
        {
            replay.drain(..at);
        }
        let snapshot = replay
            .first()
            .filter(|s| s.method == Method::SnapshotRestore)
            .and_then(|s| s.params.get("id"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let browserless = {
            let runs = self.runs.lock().expect("run map lock");
            runs.browserless.contains(&params.run)
        } || kept_browserless;
        let client = if browserless {
            SessionClient::None
        } else {
            SessionClient::Browser
        };
        let (session, _) = self
            .open(
                finished.test.clone(),
                client,
                granted.clone(),
                Some(point),
                None,
            )
            .await?;
        let mut guard = EndUnlessKept {
            engine: self.engine.clone(),
            runs: self.runs.clone(),
            sessions: self.sessions.clone(),
            id: Some(session.id.clone()),
        };
        let entry = self.entry(&session.id)?;
        for (i, step) in replay.iter().enumerate() {
            let mut call = step.params.clone();
            call["session"] = Value::from(session.id.clone());
            // How much of an answer the run read is nothing a replay needs.
            if let Some(call) = call.as_object_mut() {
                call.remove("max_bytes");
            }
            let what = || {
                let on = step
                    .params
                    .get("locator")
                    .map(|l| format!(" on {l}"))
                    .unwrap_or_default();
                format!(
                    "replaying run {:?} into {:?}, step {} ({}{on})",
                    params.run,
                    session.run,
                    i + 1,
                    step.method.as_str()
                )
            };
            let failed = match self.call_on(entry.clone(), step.method, call).await {
                // It failed in the run too; working now, the code is fixed.
                Ok(_) if step.failed => None,
                Err(e) if step.failed && e.data.kind == ErrorKind::NotActionable => None,
                Ok(result) if promote::kept(step.method, &result) => None,
                Ok(result) => Some(Error::new(
                    ErrorKind::NotActionable,
                    format!("{}: {}", what(), result),
                )),
                Err(mut e) => {
                    e.message = format!("{}: {}", what(), e.message);
                    Some(e)
                }
            };
            if let Some(mut e) = failed {
                // Leave no half-replayed session behind.
                guard.id = None;
                let _ = self
                    .session_end(SessionRef {
                        session: session.id.clone(),
                    })
                    .await;
                if matches!(
                    e.data.kind,
                    ErrorKind::NotFound | ErrorKind::Ambiguous | ErrorKind::NotActionable
                ) {
                    e.data.next = vec![NextCall {
                        method: Method::TimelineDiverge,
                        params: Some(json!({"run": session.run, "baseline": params.run})),
                        why: Some("see where the replay first differed from the run".into()),
                    }];
                }
                return Err(e);
            }
        }
        guard.id = None;
        to_value(SessionForkResult {
            session: session.id,
            run: session.run,
            from: RunPoint {
                run: params.run,
                seq: params.seq,
            },
            snapshot,
            replayed: replay.len() as u64,
            capabilities: granted,
        })
    }

    /// The steps of a finished run, this daemon's or `kept` beside it:
    /// `not_found` for a run neither knows, `invalid_params` for one whose
    /// session is still open.
    fn finished_steps(&self, run: &str, kept: Option<KeptRun>) -> EngineResult<Arc<Finished>> {
        if let Some(steps) = self.runs.lock().expect("run map lock").steps.get(run) {
            return Ok(steps.clone());
        }
        if let Some(kept) = kept {
            return Ok(Arc::new(Finished {
                test: kept.test,
                start: kept.start,
                steps: kept.steps,
            }));
        }
        let live = self
            .sessions
            .lock()
            .expect("session map lock")
            .values()
            .find(|e| e.session.run == run)
            .map(|e| e.session.id.clone());
        let known = self
            .runs
            .lock()
            .expect("run map lock")
            .grants
            .contains_key(run);
        Err(match live {
            None if known => Error::new(
                ErrorKind::InvalidParams,
                format!("run {run:?} is still finishing: fork it once its session.end returns"),
            ),
            Some(session) => Error::new(
                ErrorKind::InvalidParams,
                format!("run {run:?} is still going: only a finished run can be forked"),
            )
            .with_next(vec![NextCall {
                method: Method::SessionEnd,
                params: Some(json!({ "session": session })),
                why: Some("finish the run, then fork it".into()),
            }]),
            None => Error::new(
                ErrorKind::NotFound,
                format!("no finished run {run:?} to fork, here or kept beside the runs"),
            ),
        })
    }

    async fn timeline_query(&self, params: TimelineQueryParams) -> EngineResult<Value> {
        let all = self.engine.events(&params).await?;
        Ok(events_reply(
            all,
            &params,
            params.max_bytes.unwrap_or(DEFAULT_MAX_BYTES),
            false,
        ))
    }

    /// Cuts the lists at `lists` (JSON pointers into `reply`) so the whole
    /// reply fits `budget`, keeps the rest in the stash, and lists a handle
    /// for each after `handles`.
    fn cut_lists(&self, reply: &mut Value, lists: &[&str], mut handles: Vec<String>, budget: u64) {
        reply["handles"] = json!(handles);
        bound::sized(reply);
        if reply["bytes"].as_u64().unwrap_or(u64::MAX) <= budget {
            return;
        }
        let mut taken: Vec<(&str, Vec<Value>)> = Vec::new();
        for &at in lists {
            if let Some(Value::Array(items)) = reply.pointer_mut(at) {
                taken.push((at, std::mem::take(items)));
            }
        }
        let mut frame = reply.clone();
        frame["bytes"] = Value::from(u64::MAX);
        frame["handles"] = json!(handles);
        let slices: Vec<&[Value]> = taken.iter().map(|(_, l)| l.as_slice()).collect();
        let kept = bound::plan(
            bound::len(&frame),
            &slices,
            self.stash.longest_handle() as u64,
            budget,
        );
        for ((at, mut items), k) in taken.into_iter().zip(kept) {
            let rest = items.split_off(k);
            if let Some(list) = reply.pointer_mut(at) {
                *list = Value::Array(items);
            }
            if !rest.is_empty() {
                handles.push(self.stash.keep(rest));
            }
        }
        reply["handles"] = json!(handles);
        bound::sized(reply);
    }

    /// A `timeline.diverge` reply within budget. The engine replaces large
    /// bodies with blob references to fit the budget it is given; then
    /// each frame gets its handle and the chain of causes is cut. As the
    /// handles add bytes the engine did not count, a reply still over
    /// budget asks the engine again for that much less.
    async fn diverge_reply(&self, params: DivergeParams) -> EngineResult<Value> {
        let budget = params.max_bytes.unwrap_or(DEFAULT_MAX_BYTES);
        let mut asked = budget;
        let mut attempts = 0;
        loop {
            attempts += 1;
            // The caller's params first; less only once that missed.
            let ask = DivergeParams {
                max_bytes: if attempts == 1 {
                    params.max_bytes
                } else {
                    Some(asked)
                },
                ..params.clone()
            };
            let mut result = self.engine.diverge(&ask).await?;
            if let Some(first) = result.first.as_mut() {
                let f = &mut first.frames;
                for frame in [
                    &mut f.before,
                    &mut f.after,
                    &mut f.baseline_before,
                    &mut f.baseline_after,
                ]
                .into_iter()
                .flatten()
                {
                    let handle = Handle::Frame {
                        run: frame.run.clone(),
                        seq: frame.seq,
                    };
                    frame.handle = Some(handle.render());
                }
            }
            let mut reply = to_value(result)?;
            bound::sized(&mut reply);
            if reply["bytes"].as_u64().unwrap_or(0) > budget {
                let engines = serde_json::from_value(reply["handles"].take()).unwrap_or_default();
                self.cut_lists(&mut reply, &["/first/causes"], engines, budget);
            }
            let n = reply["bytes"].as_u64().unwrap_or(0);
            if n <= budget {
                return Ok(reply);
            }
            let less = asked.saturating_sub(n - budget).max(1);
            if attempts < 4 && less < asked {
                asked = less;
                continue;
            }
            // Cut as far as it goes, the reply is still n bytes: the call
            // asked for less than any reply can be. Room for a stash handle
            // a few digits longer than this one, as other cuts may come
            // between the calls.
            let mut retry = to_value(&params)?;
            retry["max_bytes"] = Value::from(n + 8);
            return Err(Error::new(
                ErrorKind::InvalidParams,
                format!(
                    "max_bytes {budget} is too small: the smallest timeline.diverge reply for this run is {n} bytes"
                ),
            )
            .with_next(vec![NextCall {
                method: Method::TimelineDiverge,
                params: Some(retry),
                why: Some("the same call with room for the smallest reply".into()),
            }]));
        }
    }

    /// A reply whose lists are cut to fit `budget`.
    fn bounded(
        &self,
        result: impl Serialize,
        lists: &[&str],
        budget: Option<u64>,
    ) -> EngineResult<Value> {
        let mut reply = to_value(result)?;
        self.cut_lists(
            &mut reply,
            lists,
            Vec::new(),
            budget.unwrap_or(DEFAULT_MAX_BYTES),
        );
        Ok(reply)
    }

    /// An `act.perform` reply within budget: subtrees the diff added are
    /// cut, shallowest form last, with handles into the tree at the diff's
    /// new version; if even that is too long, the ops are cut too.
    fn act_reply(
        &self,
        session: &Session,
        result: ActPerformResult,
        budget: Option<u64>,
    ) -> EngineResult<Value> {
        let budget = budget.unwrap_or(DEFAULT_MAX_BYTES);
        let whole = |result: &ActPerformResult, handles: Option<Vec<String>>| {
            let mut reply = to_value(ActPerformResult {
                bytes: Some(0),
                handles,
                ..result.clone()
            })?;
            bound::sized(&mut reply);
            EngineResult::Ok(reply)
        };
        let reply = whole(&result, None)?;
        if reply["bytes"].as_u64().unwrap_or(0) <= budget {
            return Ok(reply);
        }
        let mk = tree_handles(&session.id, result.diff.to_version);
        let deepest = result
            .diff
            .ops
            .iter()
            .filter_map(op_node)
            .map(bound::height)
            .max()
            .unwrap_or(0);
        let mut depth = deepest.saturating_sub(1);
        loop {
            let mut cut = result.clone();
            // Each op's own handles, so a cut of the ops keeps only those
            // of the ops it kept.
            let mut per_op = Vec::new();
            for op in cut.diff.ops.iter_mut() {
                let mut handles = Vec::new();
                if let TreeOp::Add { node, .. } | TreeOp::Root { node } = op {
                    *node = bound::cut(node, depth, &mut handles, &mk);
                }
                per_op.push(handles);
            }
            let handles: Vec<String> = per_op.iter().flatten().cloned().collect();
            let reply = whole(&cut, Some(handles))?;
            if reply["bytes"].as_u64().unwrap_or(0) <= budget {
                return Ok(reply);
            }
            if depth == 0 {
                return self.act_ops_cut(result, cut, per_op, budget);
            }
            depth -= 1;
        }
    }

    /// An `act.perform` reply whose ops, each already cut to its root,
    /// still do not fit: as many leading ops as fit, with their handles,
    /// and a handle for the rest, kept whole.
    fn act_ops_cut(
        &self,
        result: ActPerformResult,
        cut: ActPerformResult,
        per_op: Vec<Vec<String>>,
        budget: u64,
    ) -> EngineResult<Value> {
        let mut empty = cut.clone();
        empty.diff.ops.clear();
        let mut frame = to_value(ActPerformResult {
            bytes: Some(u64::MAX),
            handles: Some(vec![]),
            ..empty.clone()
        })?;
        frame["handles"] = json!([]);
        let mut used = bound::len(&frame) + self.stash.longest_handle() as u64 + 3;
        let mut kept = 0;
        for (op, handles) in cut.diff.ops.iter().zip(&per_op) {
            let add = bound::len(op)
                + u64::from(kept > 0)
                + handles.iter().map(|h| h.len() as u64 + 3).sum::<u64>();
            if kept > 0 && used + add > budget {
                break;
            }
            used += add;
            kept += 1;
        }
        let mut handles: Vec<String> = per_op[..kept].iter().flatten().cloned().collect();
        let rest: Vec<Value> = result.diff.ops[kept..]
            .iter()
            .map(|op| serde_json::to_value(op).unwrap_or(Value::Null))
            .collect();
        if !rest.is_empty() {
            handles.push(self.stash.keep(rest));
        }
        let mut out = empty;
        out.diff.ops = cut.diff.ops[..kept].to_vec();
        let mut reply = to_value(ActPerformResult {
            bytes: Some(0),
            handles: Some(handles),
            ..out
        })?;
        bound::sized(&mut reply);
        Ok(reply)
    }

    /// The body of a run's event, and the bytes of the blob that `field` of it
    /// names. `None` if there is no such thing.
    async fn stored(
        &self,
        run: String,
        seq: u64,
        stream: Stream,
        field: &str,
    ) -> EngineResult<Option<(Value, Vec<u8>)>> {
        let query = TimelineQueryParams {
            run,
            streams: Some(vec![stream]),
            from_seq: Some(seq),
            to_seq: Some(seq),
            max_bytes: None,
        };
        let read = async {
            let events = self.engine.events(&query).await?;
            let Some(event) = events.into_iter().find(|e| e.seq == seq) else {
                return Ok(None);
            };
            let Some(blob) = event.body[field].as_str() else {
                return Ok(None);
            };
            let bytes = self.engine.blob(blob).await?;
            Ok(Some((event.body, bytes)))
        };
        match read.await {
            Err(Error { data, .. }) if data.kind == ErrorKind::NotFound => Ok(None),
            read => read,
        }
    }

    /// `request.list`: the requests of a run, as many as fit. A body goes
    /// behind a handle when it is not text or would take more than half of
    /// the reply, so that one upload does not push out all the rest.
    async fn request_list(&self, params: RequestListParams) -> EngineResult<Value> {
        let budget = params.max_bytes.unwrap_or(DEFAULT_MAX_BYTES);
        let sent = self.engine.requests(&params).await?;
        let requests = sent.into_iter().map(|s| listed(s, &params.run, budget / 2));
        let result = RequestListResult {
            requests: requests.collect(),
            bytes: 0,
            handles: Vec::new(),
        };
        self.bounded(result, &["/requests"], Some(budget))
    }

    /// `handle.read`: the part a handle names, cut to fit like any reply.
    async fn handle_read(&self, params: HandleReadParams) -> EngineResult<Value> {
        let budget = params.max_bytes.unwrap_or(DEFAULT_MAX_BYTES);
        let gone = || {
            Error::new(
                ErrorKind::NotFound,
                format!(
                    "handle {:?} names nothing: it is not one of this daemon's, or what it named has gone",
                    params.handle
                ),
            )
        };
        match Handle::parse(&params.handle).ok_or_else(gone)? {
            Handle::Tree {
                session,
                version,
                node,
                offset,
            } => {
                let entry = self.entry(&session).map_err(|_| gone())?;
                let _turn = entry.turn.lock().await;
                if entry.ended.load(Ordering::SeqCst) {
                    return Err(gone());
                }
                let (now, whole) = self.engine.tree(&entry.session).await.map_err(|e| {
                    if e.data.kind == ErrorKind::NotFound {
                        gone()
                    } else {
                        e
                    }
                })?;
                if now != version {
                    return Err(gone());
                }
                let start = subtree(&whole, &node, offset).ok_or_else(gone)?;
                let mk = tree_handles(&session, version);
                // Cut as tree.get would, then shrink its budget by however
                // much this reply's frame differs from tree.get's.
                let mut fit = budget;
                loop {
                    let t = bound::tree_with(version, start, offset, None, Some(fit), &mk);
                    let mut reply = json!({"value": t.root, "bytes": 0, "handles": t.handles});
                    bound::sized(&mut reply);
                    let n = reply["bytes"].as_u64().unwrap_or(0);
                    if n <= budget || fit <= 1 {
                        return Ok(reply);
                    }
                    fit = fit.saturating_sub(n - budget).max(1);
                }
            }
            Handle::Events {
                run,
                from,
                to,
                streams,
            } => {
                let query = TimelineQueryParams {
                    run,
                    streams,
                    from_seq: Some(from),
                    to_seq: to,
                    max_bytes: None,
                };
                let all = self.engine.events(&query).await.map_err(|e| {
                    if e.data.kind == ErrorKind::NotFound {
                        gone()
                    } else {
                        e
                    }
                })?;
                Ok(events_reply(all, &query, budget, true))
            }
            Handle::Frame { run, seq } => {
                let frame = self.stored(run, seq, Stream::Frame, "blob").await;
                let (body, bytes) = frame?.ok_or_else(gone)?;
                // Every frame recorder writes PNG.
                let media_type = body["media_type"].as_str().unwrap_or("image/png");
                stored_bytes(&params.handle, &bytes, media_type.into(), budget)
            }
            Handle::Download { run, seq } => {
                let file = self.stored(run, seq, Stream::Log, "file").await;
                let (_, bytes) = file?.ok_or_else(gone)?;
                let media_type = "application/octet-stream".into();
                stored_bytes(&params.handle, &bytes, media_type, budget)
            }
            Handle::Body { run, seq } => {
                let whole = RequestListParams {
                    run,
                    url: None,
                    method: None,
                    max_bytes: None,
                };
                let sent = self.engine.requests(&whole).await.map_err(|e| {
                    if e.data.kind == ErrorKind::NotFound {
                        gone()
                    } else {
                        e
                    }
                })?;
                let sent = sent.into_iter().find(|s| s.seq == seq);
                let body = sent.and_then(|s| s.body).ok_or_else(gone)?;
                let kind = match std::str::from_utf8(&body) {
                    Ok(_) => "text/plain;charset=utf-8",
                    Err(_) => "application/octet-stream",
                };
                stored_bytes(&params.handle, &body, kind.into(), budget)
            }
            Handle::Stash { daemon, n, offset } => {
                let part = self.stash.get(&daemon, n).ok_or_else(gone)?;
                let items = match &*part {
                    Part::List(items) => items,
                    Part::Text(text) => {
                        if text.get(offset..).filter(|r| !r.is_empty()).is_none() {
                            return Err(gone());
                        }
                        return self.text_read(n, offset, text, budget);
                    }
                };
                let rest = items
                    .get(offset..)
                    .filter(|r| !r.is_empty())
                    .ok_or_else(gone)?;
                let mut reply = json!({"value": rest, "bytes": 0, "handles": []});
                bound::sized(&mut reply);
                if reply["bytes"].as_u64().unwrap_or(u64::MAX) <= budget {
                    return Ok(reply);
                }
                let frame = json!({"value": [], "bytes": u64::MAX, "handles": []});
                let kept = bound::plan(
                    bound::len(&frame),
                    &[rest],
                    self.stash.longest_handle() as u64,
                    budget,
                )[0];
                let mut reply = json!({
                    "value": &rest[..kept],
                    "bytes": 0,
                    "handles": [self.stash.handle(n, offset + kept)],
                });
                bound::sized(&mut reply);
                Ok(reply)
            }
        }
    }

    /// An `http.send` reply within `budget`. A response body that does not
    /// fit keeps its first part in `text`, JSON given as text, and a handle
    /// reads the rest (spec/protocol.schema.json, `HttpSendResult`).
    fn http_reply(&self, mut reply: Value, budget: u64) -> EngineResult<Value> {
        reply["bytes"] = json!(0);
        bound::sized(&mut reply);
        if fits(&reply, budget) {
            return Ok(reply);
        }
        let body = reply.as_object_mut().and_then(|r| r.remove("body"));
        let text = match body {
            Some(body) => body.to_string(),
            None => reply["text"].as_str().unwrap_or_default().to_owned(),
        };
        // The engine's own handles (such as a binary body's) stay first.
        let engine_handles = reply["handles"].as_array().cloned().unwrap_or_default();
        let longest = self.stash.longest_handle();
        let end = longest_prefix(
            &reply,
            "text",
            &text,
            &engine_handles,
            |_| "x".repeat(longest),
            budget,
        )
        .ok_or_else(|| {
            Error::new(
                ErrorKind::ToolError,
                format!(
                    "the http.send reply does not fit max_bytes {budget} even without its body"
                ),
            )
        })?;
        if end == text.len() {
            return Ok(with_text(&reply, "text", &text, &engine_handles, None));
        }
        let n = self.stash.keep_text(text[end..].to_owned());
        Ok(with_text(
            &reply,
            "text",
            &text[..end],
            &engine_handles,
            Some(self.stash.handle(n, 0)),
        ))
    }

    /// What a stash text handle reads: the rest of text `n` from `offset`
    /// on, whole when it fits, else its longest leading part that fits
    /// beside a handle for what follows.
    fn text_read(&self, n: u64, offset: usize, text: &str, budget: u64) -> EngineResult<Value> {
        let frame = json!({"value": "", "bytes": 0, "handles": []});
        let rest = &text[offset..];
        if rest.len() as u64 <= budget {
            let whole = with_text(&frame, "value", rest, &[], None);
            if fits(&whole, budget) {
                return Ok(whole);
            }
        }
        let end = longest_prefix(
            &frame,
            "value",
            rest,
            &[],
            |end| self.stash.handle(n, offset + end),
            budget,
        )
        // As with a cut list, one character goes even past the budget,
        // so following handles always makes progress.
        .unwrap_or_else(|| rest.chars().next().map_or(rest.len(), char::len_utf8));
        Ok(with_text(
            &frame,
            "value",
            &rest[..end],
            &[],
            Some(self.stash.handle(n, offset + end)),
        ))
    }

    /// Calls that name a session wait their turn on it.
    async fn in_session(&self, method: Method, params: Value) -> EngineResult<Value> {
        let id = params
            .get("session")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let entry = self.entry(id)?;
        self.call_on(entry, method, params).await
    }

    async fn call_on(
        &self,
        entry: Arc<Entry>,
        method: Method,
        params: Value,
    ) -> EngineResult<Value> {
        let turn = entry.turn.clone().lock_owned().await;
        if entry.ended.load(Ordering::SeqCst) {
            return Err(unknown_session(&entry.session.id));
        }
        let mut step = Step {
            method,
            params: params.clone(),
            end: None,
            failed: false,
        };
        // How much of a reply this caller reads is no part of the step.
        let budget = match step.params.as_object_mut() {
            Some(p) if method == Method::HttpSend => p.remove("max_bytes"),
            _ => None,
        };
        let result = match self.dispatch_on(&entry, method, params).await {
            Ok(result) => result,
            // The harness page opened before the component's mount threw:
            // what the session does next acts on that page. A step back that
            // was not there may be there in the code as it is now. An action
            // that failed after its press has changed the page.
            Err(e)
                if e.data.kind == ErrorKind::NotActionable
                    && (matches!(method, Method::ComponentMount | Method::AppLifecycle)
                        || method == Method::ActPerform
                            && acted(&*self.engine, &entry, &step.params).await) =>
            {
                step.end = last_seq(&*self.engine, &entry, method).await;
                step.failed = true;
                entry.steps.lock().expect("steps lock").push(step);
                return Err(e);
            }
            Err(e) => return Err(e),
        };
        if promote::kept(method, &result) {
            if step.replayed() {
                // The engine may still be recording the call, such as the
                // frame of an action, which the reply does not wait for.
                // The session's next call does: it gets its turn after this.
                let engine = self.engine.clone();
                tokio::spawn(async move {
                    step.end = last_seq(&*engine, &entry, method).await;
                    entry.steps.lock().expect("steps lock").push(step);
                    drop(turn);
                });
            } else {
                entry.steps.lock().expect("steps lock").push(step);
            }
        }
        if method == Method::HttpSend {
            // Only now: a request that was sent is a step of the session,
            // even when its reply does not fit.
            let budget = budget.as_ref().and_then(Value::as_u64);
            return self.http_reply(result, budget.unwrap_or(DEFAULT_MAX_BYTES));
        }
        Ok(result)
    }

    async fn dispatch_on(
        &self,
        entry: &Entry,
        method: Method,
        params: Value,
    ) -> EngineResult<Value> {
        let session = &entry.session;
        let engine = &self.engine;
        if session.client == SessionClient::None && needs_page(method) {
            return Err(Error::new(
                ErrorKind::InvalidParams,
                format!(
                    "session {} is browserless, so it has no page for {}: http.send drives it",
                    session.id,
                    method.as_str()
                ),
            ));
        }
        match method {
            Method::AppOpen => to_value(engine.app_open(session, decode(method, params)?).await?),
            Method::ActPerform => {
                let params: ActPerformParams = decode(method, params)?;
                let budget = params.max_bytes;
                let result = engine.act(session, params).await?;
                self.act_reply(session, result, budget)
            }
            Method::TreeGet => self.tree_get(session, decode(method, params)?).await,
            Method::AssertState => to_value(
                engine
                    .assert_state(session, decode(method, params)?)
                    .await?,
            ),
            Method::AssertHistory => to_value(
                engine
                    .assert_history(session, decode(method, params)?)
                    .await?,
            ),
            Method::ClockAdvance => to_value(
                engine
                    .clock_advance(session, decode(method, params)?)
                    .await?,
            ),
            Method::ClockNow => to_value(engine.clock_now(session).await?),
            Method::SnapshotSave => to_value(
                engine
                    .snapshot_save(session, decode(method, params)?)
                    .await?,
            ),
            Method::SnapshotRestore => to_value(
                engine
                    .snapshot_restore(session, decode(method, params)?)
                    .await?,
            ),
            Method::SessionPromote => {
                if !session.capabilities.contains(&Capability::Promote) {
                    return Err(capability_denied(
                        &[Capability::Promote],
                        &session.capabilities,
                        "session.promote writes test code",
                    ));
                }
                let params: SessionPromoteParams = decode(method, params)?;
                let mut steps = entry.steps.lock().expect("steps lock").clone();
                // It changed nothing, so what came after acts the same
                // without it.
                steps.retain(|s| !(s.failed && s.method == Method::AppLifecycle));
                // Before a failed step, whose fork would be restored as well.
                let restored = steps
                    .iter()
                    .find(|s| s.method == Method::SnapshotRestore)
                    .and_then(|s| s.params.get("id")?.as_str())
                    .or(entry.start.as_deref());
                if let Some(id) = restored {
                    return Err(from_snapshot(&**engine, session, id)?);
                }
                if let Some(step) = steps.iter().find(|s| s.failed) {
                    // Written, the call would fail the test; left out, what
                    // came after it would act on a page the test never had.
                    let of = |key: &str| step.params.get(key).cloned().unwrap_or_default();
                    let what = match step.method {
                        Method::ActPerform => {
                            format!("{} on {}", of("intent"), of("locator"))
                        }
                        _ => of("component").to_string(),
                    };
                    return Err(Error::new(
                        ErrorKind::InvalidParams,
                        format!(
                            "session {} cannot be promoted: its {} of {what} failed, and a test cannot repeat a call that failed; fix it, fork the run and promote the fork",
                            session.id,
                            step.method.as_str()
                        ),
                    )
                    .with_next(vec![NextCall {
                        method: Method::SessionFork,
                        params: Some(json!({"run": session.run, "seq": step.end.unwrap_or(0)})),
                        why: Some("replay the session against the fixed code, then promote that".into()),
                    }]));
                }
                let target = engine.promote_to(session, &params).await?;
                if session.client == SessionClient::Browser
                    && !engine.starts_empty(Some(&target.test))?
                {
                    return Err(Error::new(
                        ErrorKind::InvalidParams,
                        format!(
                            "spul.toml's [world] starts {:?} from a snapshot, and this session did not start from it, so the test would repeat its steps on top of it: promote it under a name whose world names no snapshot",
                            target.test
                        ),
                    ));
                }
                engine.redact(session, &mut steps)?;
                let code = promote::typescript(
                    &Header {
                        name: &params.name,
                        test: &target.test,
                        run: &session.run,
                        client: &target.client,
                        session: session.client,
                    },
                    &steps,
                )?;
                let written = engine.write_test(session, &target, &code).await?;
                to_value(SessionPromoteResult {
                    path: target.path,
                    test: target.test,
                    run: session.run.clone(),
                    code,
                    tape: written.tape,
                    snapshot: written.snapshot,
                })
            }
            Method::AppLifecycle => to_value(
                engine
                    .app_lifecycle(session, decode(method, params)?)
                    .await?,
            ),
            Method::HttpSend => {
                let params: HttpSendParams = decode(method, params)?;
                to_value(engine.http_send(session, params).await?)
            }
            Method::ComponentMount => to_value(
                engine
                    .component_mount(session, decode(method, params)?)
                    .await?,
            ),
            _ => unreachable!("{} is not a session call", method.as_str()),
        }
    }
}

/// Why a session restored from snapshot `id` is not promoted: only this
/// machine has the snapshot, and only the project's own harness can build
/// it again. The next call starts a session that is not restored again.
fn from_snapshot<E: Engine + ?Sized>(
    engine: &E,
    session: &Session,
    id: &str,
) -> EngineResult<Error> {
    let refused = format!(
        "session {} cannot be promoted: it was restored from snapshot {id}, which is saved on this machine only, so its test would fail on any other",
        session.id
    );
    let test = match session.test.as_deref() {
        Some(test) if engine.starts_empty(Some(test))? => Some(test),
        _ => None,
    };
    if test.is_none() && !engine.starts_empty(None)? {
        return Ok(Error::new(
            ErrorKind::InvalidParams,
            format!("{refused}; spul.toml's [world] starts every session from a snapshot, so write the test by hand"),
        ));
    }
    let mut params = json!({"capabilities": session.capabilities});
    let why = match test {
        Some(test) => {
            params["test"] = json!(test);
            "start empty, in the same test's world"
        }
        None => "start empty; to have a test's fixtures and tape, name one whose world names no snapshot",
    };
    Ok(Error::new(
        ErrorKind::InvalidParams,
        format!("{refused}; repeat its steps in a session that starts empty"),
    )
    .with_next(vec![NextCall {
        method: Method::SessionNew,
        params: Some(params),
        why: Some(why.into()),
    }]))
}

/// Whether a call works on the session's page, which a browserless session
/// does not have.
fn needs_page(method: Method) -> bool {
    matches!(
        method,
        Method::AppOpen
            | Method::ActPerform
            | Method::TreeGet
            | Method::AssertState
            | Method::AppLifecycle
            | Method::ComponentMount
    )
}

fn fits(reply: &Value, budget: u64) -> bool {
    reply["bytes"].as_u64().unwrap_or(u64::MAX) <= budget
}

/// `frame` with `key` set to `text` and `handles` set to `first`, then
/// `more` when given, sized.
fn with_text(frame: &Value, key: &str, text: &str, first: &[Value], more: Option<String>) -> Value {
    let mut reply = frame.clone();
    reply[key] = json!(text);
    let mut handles = first.to_vec();
    handles.extend(more.map(Value::from));
    reply["handles"] = json!(handles);
    bound::sized(&mut reply);
    reply
}

/// The longest leading part of `text`, ending on a character boundary,
/// that fits `budget` at `key` in `frame` beside the handles `first` and
/// then `handle(end)`; `None` when not even one character does. Escaping
/// never shrinks text, so only the first `budget` bytes are tried.
fn longest_prefix(
    frame: &Value,
    key: &str,
    text: &str,
    first: &[Value],
    handle: impl Fn(usize) -> String,
    budget: u64,
) -> Option<usize> {
    let window = usize::try_from(budget)
        .unwrap_or(usize::MAX)
        .min(text.len());
    let ends: Vec<usize> = text
        .char_indices()
        .map(|(i, c)| i + c.len_utf8())
        .take_while(|&end| end <= window)
        .collect();
    let ok = |end: usize| {
        fits(
            &with_text(frame, key, &text[..end], first, Some(handle(end))),
            budget,
        )
    };
    if !ends.first().is_some_and(|&end| ok(end)) {
        return None;
    }
    let (mut lo, mut hi) = (0usize, ends.len() - 1);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if ok(ends[mid]) {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    Some(ends[lo])
}

#[async_trait]
impl Dispatch for Daemon {
    async fn call(&self, method: Method, params: Value) -> Result<Value, Error> {
        self.route(method, params)
            .await
            .map_err(|e| self.held_to_ceiling(e))
    }
}

impl Daemon {
    async fn route(&self, method: Method, params: Value) -> Result<Value, Error> {
        match method {
            Method::SessionNew => self.session_new(decode(method, params)?).await,
            Method::SessionEnd => self.session_end(decode(method, params)?).await,
            Method::AppOpen
            | Method::ActPerform
            | Method::TreeGet
            | Method::AssertState
            | Method::AssertHistory
            | Method::ClockAdvance
            | Method::ClockNow
            | Method::SnapshotSave
            | Method::SnapshotRestore
            | Method::SessionPromote
            | Method::AppLifecycle
            | Method::HttpSend
            | Method::ComponentMount => self.in_session(method, params).await,
            Method::TimelineQuery => self.timeline_query(decode(method, params)?).await,
            Method::TimelineDiverge => self.diverge_reply(decode(method, params)?).await,
            Method::BuildRun => {
                let params: spul_protocol::protocol::BuildRunParams = decode(method, params)?;
                let budget = params.max_bytes;
                let run = self.next_id("r");
                let items = self.engine.build(&run, params).await?;
                self.bounded(run_result(run, items), &["/items"], budget)
            }
            Method::TestRun => {
                let params: spul_protocol::protocol::TestRunParams = decode(method, params)?;
                if let Some(Shard { index, of }) = params.shard.filter(|s| s.index > s.of) {
                    return Err(Error::new(
                        ErrorKind::InvalidParams,
                        format!("there is no shard {index}/{of}: the last is {of}/{of}"),
                    ));
                }
                let budget = params.max_bytes;
                let run = self.next_id("r");
                let items = self.engine.test(&run, params).await?;
                let mut result = run_result(run, items);
                if result.items.is_empty() {
                    result.reason = Some(NO_TESTS.into());
                    result.error_code = Some(ErrorCode::NoTests.to_string());
                }
                self.bounded(result, &["/items"], budget)
            }
            Method::ContractCheck => {
                let params: spul_protocol::protocol::ContractCheckParams = decode(method, params)?;
                let budget = params.max_bytes;
                let result = self.engine.contract_check(params).await?;
                self.bounded(result, &["/findings"], budget)
            }
            Method::RequestList => self.request_list(decode(method, params)?).await,
            Method::HandleRead => self.handle_read(decode(method, params)?).await,
            Method::SessionFork => self.session_fork(decode(method, params)?).await,
            Method::GraphGaps => {
                let params: spul_protocol::protocol::GraphGapsParams = decode(method, params)?;
                let budget = params.max_bytes;
                let mut result = self.engine.graph_gaps(params, &self.ceiling).await?;
                // The engine does not know what this daemon grants.
                if !self.ceiling.contains(&Capability::Fork) {
                    for finding in result.unexercised.iter_mut().flatten() {
                        finding.next.retain(|c| c.method != Method::SessionFork);
                    }
                }
                self.bounded(
                    result,
                    &["/run", "/unexercised", "/unverified", "/blocked"],
                    budget,
                )
            }
        }
    }
}

/// A request as `request.list` gives it, with a body that takes up to
/// `longest` bytes of the reply in it.
fn listed(sent: Sent, run: &str, longest: u64) -> SentRequest {
    let (mut json, mut text, mut handle) = (None, None, None);
    if let Some(body) = sent.body {
        // No body is shorter as text in a reply than it was.
        let short = Some(body).filter(|body| body.len() as u64 <= longest);
        let body = short.and_then(|body| String::from_utf8(body).ok());
        let value = body.map(|body| match serde_json::from_str(&body) {
            Ok(value @ (Value::Object(_) | Value::Array(_))) => value,
            _ => Value::String(body),
        });
        // It can be longer: a control character takes six bytes.
        match value.filter(|value| value.to_string().len() as u64 <= longest) {
            Some(Value::String(body)) => text = Some(body),
            Some(value) => json = Some(value),
            None => {
                let run = run.to_owned();
                handle = Some(Handle::Body { run, seq: sent.seq }.render());
            }
        }
    }
    SentRequest {
        seq: sent.seq,
        process: sent.process,
        method: sent.method,
        url: sent.url,
        phase: sent.phase,
        status: sent.status,
        answered_by: sent.answered_by,
        json,
        text,
        handle,
        unread: sent.unread.then_some(true),
    }
}

/// Stored bytes, whole, as `handle.read` gives them: in base64 with their
/// media type. They are never cut, so a budget they do not fit is the
/// caller's, named with the size that would.
fn stored_bytes(
    handle: &str,
    bytes: &[u8],
    media_type: String,
    budget: u64,
) -> EngineResult<Value> {
    use base64::Engine as _;
    let value = base64::engine::general_purpose::STANDARD.encode(bytes);
    let mut reply = json!({"value": value, "media_type": media_type, "bytes": 0, "handles": []});
    bound::sized(&mut reply);
    let n = reply["bytes"].as_u64().unwrap_or(0);
    if n <= budget {
        return Ok(reply);
    }
    Err(Error::new(
        ErrorKind::InvalidParams,
        format!("max_bytes {budget} is too small: the {media_type} this handle reads is {n} bytes as a reply, and is never cut"),
    )
    .with_next(vec![NextCall {
        method: Method::HandleRead,
        params: Some(json!({"handle": handle, "max_bytes": n})),
        why: Some("the same read with room for the whole of it".into()),
    }]))
}

/// Why a test run with no items checked nothing.
const NO_TESTS: &str = "found no tests to run; a JavaScript package needs a \"test\" script \
                        in its package.json, such as \"node --test\"";

/// A run fails if any item failed. Otherwise a tool error in any item makes
/// the run a tool error: Spul could not tell. A run with no items at all is
/// a tool error too, because nothing was checked. Otherwise it passes, even
/// if every item was skipped: each skip says why it was safe.
fn run_result(run: String, items: Vec<RunItem>) -> RunResult {
    let any = |o: ItemOutcome| items.iter().any(|i| i.outcome == o);
    let outcome = if any(ItemOutcome::Fail) {
        Outcome::Fail
    } else if items.is_empty() || any(ItemOutcome::ToolError) {
        Outcome::ToolError
    } else {
        Outcome::Pass
    };
    RunResult {
        outcome,
        run,
        items,
        bytes: None,
        handles: None,
        error_code: None,
        reason: None,
    }
}

/// The node `id` in `whole`, if its children reach `offset`.
fn subtree<'a>(whole: &'a Node, id: &str, offset: usize) -> Option<&'a Node> {
    bound::find(whole, id).filter(|node| offset < node.children.len().max(1))
}

/// Makes handles into `session`'s tree at `version`.
fn tree_handles(session: &str, version: u64) -> impl Fn(&str, usize) -> String + '_ {
    move |node, offset| {
        Handle::Tree {
            session: session.to_string(),
            version,
            node: node.to_string(),
            offset,
        }
        .render()
    }
}

fn op_node(op: &TreeOp) -> Option<&Node> {
    match op {
        TreeOp::Add { node, .. } | TreeOp::Root { node } => Some(node),
        _ => None,
    }
}

/// Events within `budget`, with a handle for the rest that keeps the
/// query's streams and range. `timeline.query` (`read` false) also gives
/// `next_seq` and lists handles only when it cut; `handle.read` (`read`
/// true) holds them in `value`.
fn events_reply(all: Vec<Event>, query: &TimelineQueryParams, budget: u64, read: bool) -> Value {
    let field = if read { "value" } else { "events" };
    let items: Vec<Value> = all
        .iter()
        .map(|e| serde_json::to_value(e).unwrap_or(Value::Null))
        .collect();
    let rest_from = |from: u64| {
        Handle::Events {
            run: query.run.clone(),
            from,
            to: query.to_seq,
            streams: query.streams.clone(),
        }
        .render()
    };
    let mut whole = json!({field: items, "bytes": 0});
    if read {
        whole["handles"] = json!([]);
    }
    bound::sized(&mut whole);
    if whole["bytes"].as_u64().unwrap_or(u64::MAX) <= budget {
        return whole;
    }
    let mut frame = json!({field: [], "bytes": u64::MAX, "handles": []});
    if !read {
        frame["next_seq"] = Value::from(u64::MAX);
    }
    let kept = bound::plan(
        bound::len(&frame),
        &[&items],
        rest_from(u64::MAX).len() as u64,
        budget,
    )[0];
    let next = all.get(kept).map(|e| e.seq);
    let mut items = items;
    items.truncate(kept);
    let mut reply = json!({field: items, "bytes": 0});
    match next {
        Some(seq) => {
            reply["handles"] = json!([rest_from(seq)]);
            if !read {
                reply["next_seq"] = Value::from(seq);
            }
        }
        None if read => reply["handles"] = json!([]),
        None => {}
    }
    bound::sized(&mut reply);
    reply
}

/// The seq of the last event the session's run has recorded, reading
/// only what is new since the last step. `None` where the engine
/// cannot say.
async fn last_seq(engine: &dyn Engine, entry: &Entry, method: Method) -> Option<u64> {
    let from = *entry.next_seq.lock().expect("seq lock");
    let query = TimelineQueryParams {
        run: entry.session.run.clone(),
        streams: None,
        from_seq: Some(from),
        to_seq: None,
        max_bytes: None,
    };
    let events = engine.events(&query).await.ok()?;
    match ended_on(method, &events) {
        Some(seq) => {
            *entry.next_seq.lock().expect("seq lock") = seq + 1;
            Some(seq)
        }
        // Nothing new: it ends where the step before it did, or, as
        // the first, before any event.
        None => Some(from.saturating_sub(1)),
    }
}

/// Whether the action `params` asks for was begun, of those since the last
/// step: its record comes right before its input.
async fn acted(engine: &dyn Engine, entry: &Entry, params: &Value) -> bool {
    let query = TimelineQueryParams {
        run: entry.session.run.clone(),
        streams: Some(vec![Stream::Action]),
        from_seq: Some(*entry.next_seq.lock().expect("seq lock")),
        to_seq: None,
        max_bytes: None,
    };
    let intent = params.get("intent");
    let events = engine.events(&query).await.unwrap_or_default();
    let mut begun = events.iter().map(|e| e.body.get("intent"));
    begun.any(|begun| begun.is_some() && begun == intent)
}

/// The seq of the event a call of `method` ended on, of those recorded since
/// the call before it. An action ends on its frame: what comes after that is
/// not its own, such as a component that a build mounts again.
fn ended_on(method: Method, events: &[Event]) -> Option<u64> {
    let action = events
        .iter()
        .find(|e| e.stream == Stream::Action && e.body.get("intent").is_some());
    if let (Method::ActPerform, Some(action)) = (method, action) {
        let cause = action.seq.to_string();
        let frame = events
            .iter()
            .find(|e| e.stream == Stream::Frame && e.cause.as_ref() == Some(&cause));
        if let Some(frame) = frame {
            return Some(frame.seq);
        }
    }
    events.last().map(|e| e.seq)
}

/// Ends a session the session map no longer holds: once its last call
/// finishes, keeps its run's steps for `session.fork`, then lets the
/// engine release it.
async fn end(
    engine: Arc<dyn Engine>,
    runs: Arc<Mutex<Runs>>,
    entry: Arc<Entry>,
) -> EngineResult<()> {
    let _turn = entry.turn.lock().await;
    entry.ended.store(true, Ordering::SeqCst);
    let steps = entry.steps.lock().expect("steps lock").clone();
    let kept = {
        let mut runs = runs.lock().expect("run map lock");
        let grants = runs.grants.get(&entry.session.run).cloned();
        grants.map(|capabilities| {
            let finished = Finished {
                test: entry.session.test.clone(),
                start: entry.start.clone(),
                steps,
            };
            let kept = KeptRun {
                test: finished.test.clone(),
                start: finished.start.clone(),
                capabilities,
                steps: finished.steps.clone(),
                browserless: runs.browserless.contains(&entry.session.run),
            };
            runs.steps
                .insert(entry.session.run.clone(), Arc::new(finished));
            kept
        })
    };
    let ended = engine.session_ended(&entry.session).await;
    // Beside the run, once the store has it finished, for a daemon that
    // did not run it. Failing to keep it costs only forks from elsewhere,
    // so the session still ends.
    if let Some(kept) = kept {
        if let Err(e) = engine.keep_run(&entry.session.run, &kept).await {
            eprintln!(
                "spul: run {} can be forked only by this daemon: {}",
                entry.session.run, e.message
            );
        }
    }
    ended
}

/// Ends a forked session whose replay did not finish, unless disarmed,
/// even when the caller went away halfway.
struct EndUnlessKept {
    engine: Arc<dyn Engine>,
    runs: Arc<Mutex<Runs>>,
    sessions: Sessions,
    id: Option<String>,
}

impl Drop for EndUnlessKept {
    fn drop(&mut self) {
        let Some(id) = self.id.take() else {
            return;
        };
        let entry = self.sessions.lock().expect("session map lock").remove(&id);
        if let Some(entry) = entry {
            let (engine, runs) = (self.engine.clone(), self.runs.clone());
            tokio::spawn(async move {
                let _ = end(engine, runs, entry).await;
            });
        }
    }
}

fn unknown_session(id: &str) -> Error {
    Error::new(ErrorKind::NotFound, format!("no session {id:?}")).with_next(vec![NextCall {
        method: Method::SessionNew,
        params: Some(json!({})),
        why: None,
    }])
}

/// Params from the wire were already checked against the schema, but an
/// in-process caller (an engine test driving the daemon through
/// `spul_mcp::serve`) skips that check. So a decode failure is checked
/// against the schema then: params it refuses are the caller's,
/// `invalid_params`; params it accepts mean the Rust types and the schema
/// disagree, a fault in Spul.
fn decode<T: DeserializeOwned>(method: Method, params: Value) -> EngineResult<T> {
    match T::deserialize(&params) {
        Ok(decoded) => Ok(decoded),
        Err(e) => {
            crate::check_params(method, &params)?;
            Err(Error::new(
                ErrorKind::ToolError,
                format!("params passed the schema but not the types: {e}"),
            ))
        }
    }
}

/// Who asked for a session, until it has one. Dropped before that, as when
/// its connection closes, the session ends once it has started.
struct Caller {
    gone: Arc<AtomicBool>,
    /// Empty once it has its session.
    session: String,
    sessions: Arc<Mutex<HashMap<String, Arc<Entry>>>>,
    engine: Arc<dyn Engine>,
    runs: Arc<Mutex<Runs>>,
}

impl Drop for Caller {
    fn drop(&mut self) {
        if self.session.is_empty() {
            return;
        }
        self.gone.store(true, Ordering::SeqCst);
        let started = self
            .sessions
            .lock()
            .map(|mut all| all.remove(&self.session));
        if let Ok(Some(entry)) = started {
            tokio::spawn(end(self.engine.clone(), self.runs.clone(), entry));
        }
    }
}

/// Runs `work` on its own task, so it finishes even if the caller is
/// cancelled. A panic in it is a tool error.
async fn detached<F, T>(work: F) -> EngineResult<T>
where
    F: std::future::Future<Output = EngineResult<T>> + Send + 'static,
    T: Send + 'static,
{
    tokio::spawn(work).await.unwrap_or_else(|e| {
        Err(Error::new(
            ErrorKind::ToolError,
            format!("session set-up or tear-down failed: {e}"),
        ))
    })
}

fn to_value<T: Serialize>(result: T) -> EngineResult<Value> {
    serde_json::to_value(result)
        .map_err(|e| Error::new(ErrorKind::ToolError, format!("cannot encode result: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Unwired;

    #[test]
    fn ids_name_the_daemon_process_so_daemons_started_together_differ() {
        // Daemons sharing one timeline store can start in the same
        // millisecond; their process ids still differ.
        let daemon = Daemon::new(Unwired);
        let id = daemon.next_id("r");
        let pid = format!("{:x}", std::process::id());
        let epoch = id.strip_prefix("r-").unwrap().rsplit_once('-').unwrap().0;
        assert!(epoch.ends_with(&format!("p{pid}")), "{id}");
    }

    #[tokio::test]
    async fn a_call_that_looked_up_its_session_before_it_ended_is_not_found() {
        let daemon = Daemon::new(Unwired);
        let created = daemon.session_new(Default::default()).await.unwrap();
        let id = created["session"].as_str().unwrap().to_string();
        // The call found its entry, then lost the race to session.end.
        let stale = daemon.entry(&id).unwrap();
        daemon
            .session_end(SessionRef {
                session: id.clone(),
            })
            .await
            .unwrap();
        let e = daemon
            .call_on(stale, Method::TreeGet, json!({"session": id}))
            .await
            .unwrap_err();
        assert_eq!(e.data.kind, ErrorKind::NotFound);
    }

    #[test]
    fn params_the_types_cannot_read_are_a_tool_error() {
        // The schema already accepted them, so the types and schema disagree.
        let e = decode::<SessionRef>(Method::SessionNew, json!({})).unwrap_err();
        assert_eq!(e.data.kind, ErrorKind::ToolError);
    }

    #[test]
    fn an_action_ends_on_its_frame_whatever_a_build_mounted_around_it() {
        let events: Vec<Event> = [
            (4, "action", None, json!({"event": "component.mounted"})),
            (5, "frame", Some("4"), json!({})),
            (6, "action", None, json!({"intent": "tap"})),
            (7, "tree", Some("6"), json!({})),
            (8, "frame", Some("6"), json!({})),
            (9, "action", None, json!({"event": "component.mounted"})),
            (10, "frame", Some("9"), json!({})),
        ]
        .into_iter()
        .map(|(seq, stream, cause, body)| {
            let mut event = json!({"seq": seq, "t": 0, "stream": stream, "run": "r", "body": body});
            if let Some(cause) = cause {
                event["cause"] = json!(cause);
            }
            serde_json::from_value(event).unwrap()
        })
        .collect();
        assert_eq!(ended_on(Method::ActPerform, &events), Some(8));
        // One whose frame could not be taken, and any other call.
        assert_eq!(ended_on(Method::ActPerform, &events[2..4]), Some(7));
        assert_eq!(ended_on(Method::ComponentMount, &events[..2]), Some(5));
        assert_eq!(ended_on(Method::ActPerform, &[]), None);
    }

    #[tokio::test]
    async fn shutting_the_daemon_down_shuts_its_engine_down() {
        #[derive(Default)]
        struct Closes(Arc<std::sync::atomic::AtomicBool>);
        #[async_trait::async_trait]
        impl Engine for Closes {
            async fn shutdown(&self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let engine = Closes::default();
        let closed = engine.0.clone();
        let daemon = Daemon::new(engine);
        daemon.shutdown().await;
        assert!(closed.load(Ordering::SeqCst));
    }
}
