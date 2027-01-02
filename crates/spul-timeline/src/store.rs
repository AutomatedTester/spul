//! The on-disk timeline store.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};

use serde_json::Value;
use spul_protocol::{
    protocol::{HistoryPredicate, Platform, SessionClient, TimelineQueryResult, TreeDiff},
    timeline::{Event, Origin, Run, RunOutcome, Stream},
    tool::{ToolError, ToolResult},
};

use crate::{
    blob::write_atomic, tree::Replay, BlobStore, Hash, Query, TimelineReader, TimelineWriter, Tree,
    TreeChanges,
};

/// The run clock: nanoseconds since the run started.
pub trait Clock: Send + Sync {
    fn now(&self) -> u64;
}

/// The wall-clock run clock. Runs that use it declare `wall-clock`.
#[derive(Debug)]
pub struct WallClock(std::time::Instant);

impl Default for WallClock {
    fn default() -> Self {
        Self(std::time::Instant::now())
    }
}

impl Clock for WallClock {
    fn now(&self) -> u64 {
        u64::try_from(self.0.elapsed().as_nanos()).unwrap_or(u64::MAX)
    }
}

/// How to start a run.
#[derive(Default)]
pub struct RunOptions {
    /// RFC 3339 timestamp of when the run started.
    pub started_at: String,
    /// The dependency hash the run ran under (from the build graph).
    pub dep_hash: Option<Hash>,
    /// The run clock. `None` means [`WallClock`], which declares
    /// `wall-clock` nondeterminism.
    pub clock: Option<Box<dyn Clock>>,
    /// The test the run checks, as `RunItem::name` gives it.
    pub test: Option<String>,
    /// The git commit the run was built from: a full 40 or 64 digit
    /// lowercase id.
    pub commit: Option<String>,
    /// The commit the run's code was changed from, when it is no commit's: a
    /// full id too.
    pub changed_from: Option<String>,
    /// Where the run's app runs; `None` means web, in a browser not said.
    pub platform: Option<Platform>,
    /// What drives the run's app; `None` means a browser.
    pub client: Option<SessionClient>,
}

/// A directory of runs plus the blob store they share:
/// `<root>/runs/<id>/{run.json,events.jsonl}` and `<root>/blobs/`.
///
/// Any number of `Store`s may read the same directory, including while a
/// run is being written; each run has one [`RunWriter`].
#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
    blobs: BlobStore,
}

/// Maps an I/O or JSON failure to a tool error that says what was being done.
pub(crate) fn internal<E: std::fmt::Display>(doing: &'static str) -> impl Fn(E) -> ToolError {
    move |e| ToolError::Internal(format!("{doing}: {e}"))
}

pub(crate) fn check_run_id(id: &str) -> ToolResult<()> {
    let ok = !id.is_empty()
        && !id.starts_with('.')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    if ok {
        Ok(())
    } else {
        Err(ToolError::Internal(format!(
            "run id {id:?} must be letters, digits, '-', '_' or '.', and not start with '.'"
        )))
    }
}

fn check_commit(commit: &str) -> ToolResult<()> {
    let ok = matches!(commit.len(), 40 | 64)
        && commit
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if ok {
        Ok(())
    } else {
        Err(ToolError::Internal(format!(
            "commit {commit:?} must be a full 40 or 64 digit lowercase id"
        )))
    }
}

impl Store {
    /// Opens a store, creating the directory if it is missing.
    pub fn open(root: impl Into<PathBuf>) -> ToolResult<Self> {
        let root = root.into();
        fs::create_dir_all(root.join("runs")).map_err(internal("create timeline store"))?;
        let blobs = BlobStore::open(root.join("blobs"))?;
        Ok(Self { root, blobs })
    }

    /// The directory this store lives in.
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn blobs(&self) -> &BlobStore {
        &self.blobs
    }

    fn run_dir(&self, id: &str) -> ToolResult<PathBuf> {
        check_run_id(id)?;
        Ok(self.root.join("runs").join(id))
    }

    /// Starts a new run. Fails if a run with this id exists.
    pub fn create_run(&self, id: &str, options: RunOptions) -> ToolResult<RunWriter> {
        let dir = self.run_dir(id)?;
        if let Some(dep) = &options.dep_hash {
            dep.hex()?;
        }
        for commit in [&options.commit, &options.changed_from]
            .into_iter()
            .flatten()
        {
            check_commit(commit)?;
        }
        fs::create_dir(&dir).map_err(|e| match e.kind() {
            io::ErrorKind::AlreadyExists => ToolError::Internal(format!("run {id} already exists")),
            _ => ToolError::Internal(format!("create run {id}: {e}")),
        })?;
        let (clock, nondeterminism): (Box<dyn Clock>, _) = match options.clock {
            Some(clock) => (clock, vec![]),
            None => (Box::<WallClock>::default(), vec!["wall-clock".to_string()]),
        };
        let run = Run {
            id: id.to_string(),
            started_at: options.started_at,
            outcome: RunOutcome::Running,
            nondeterminism,
            dep_hash: options.dep_hash.map(|h| h.0),
            test: options.test,
            commit: options.commit,
            platform: options.platform,
            changed_from: options.changed_from,
            client: options.client,
        };
        // The log first: once run.json exists, readers list the run.
        let log = OpenOptions::new()
            .create_new(true)
            .append(true)
            .open(dir.join(EVENTS))
            .map_err(internal("create event log"))?;
        write_run(&dir, &run)?;
        Ok(RunWriter {
            run: id.to_string(),
            dir,
            blobs: self.blobs.clone(),
            clock,
            state: Mutex::new(WriterState {
                log,
                next_seq: 0,
                last_t: 0,
                broken: false,
                run,
            }),
        })
    }

    /// The run's record: outcome, nondeterminism and dependency hash.
    pub fn run_info(&self, id: &str) -> ToolResult<Run> {
        let path = self.run_dir(id)?.join(RUN);
        let bytes = fs::read(&path).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => ToolError::Internal(format!("no run {id}")),
            _ => ToolError::Internal(format!("read run {id}: {e}")),
        })?;
        serde_json::from_slice(&bytes).map_err(internal("parse run record"))
    }

    /// Makes a run that ended as a pass a fail, when what drove it says that
    /// it failed after all. Leaves every other run as it is.
    pub fn fail_passed(&self, id: &str) -> ToolResult<()> {
        let mut run = self.run_info(id)?;
        if run.outcome != RunOutcome::Pass {
            return Ok(());
        }
        run.outcome = RunOutcome::Fail;
        write_run(&self.run_dir(id)?, &run)
    }

    /// Every readable run in the store, ordered by id. A run whose record
    /// cannot be read is left out; [`Store::run_info`] reports why.
    pub fn runs(&self) -> ToolResult<Vec<Run>> {
        let mut ids = Vec::new();
        for entry in fs::read_dir(self.root.join("runs")).map_err(internal("list runs"))? {
            let entry = entry.map_err(internal("list runs"))?;
            if let Some(id) = entry.file_name().to_str() {
                if check_run_id(id).is_ok() && entry.path().join(RUN).is_file() {
                    ids.push(id.to_string());
                }
            }
        }
        ids.sort();
        Ok(ids.iter().filter_map(|id| self.run_info(id).ok()).collect())
    }

    /// Reads a run's whole log. A trailing line without its newline is a
    /// write in progress and is left out.
    pub(crate) fn read_log(&self, id: &str) -> ToolResult<Vec<Event>> {
        let path = self.run_dir(id)?.join(EVENTS);
        let bytes = fs::read(&path).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => ToolError::Internal(format!("no run {id}")),
            _ => ToolError::Internal(format!("read run {id}: {e}")),
        })?;
        let complete = match bytes.iter().rposition(|&b| b == b'\n') {
            Some(end) => &bytes[..end],
            None => return Ok(vec![]),
        };
        complete
            .split(|&b| b == b'\n')
            .map(|line| serde_json::from_slice(line).map_err(internal("parse event")))
            .collect()
    }

    /// Reads events back with the byte accounting `timeline.query` replies
    /// with. `next_seq` is set when `max_bytes` cut the page short.
    pub fn query(&self, run: &str, query: &Query) -> ToolResult<TimelineQueryResult> {
        let mut out = TimelineQueryResult {
            events: vec![],
            bytes: 0,
            next_seq: None,
            handles: None,
        };
        for event in self.read_log(run)? {
            if query.to_seq.is_some_and(|to| event.seq > to) {
                break;
            }
            if !matches(query, &event) {
                continue;
            }
            let size = serde_json::to_vec(&event)
                .map_err(internal("measure event"))?
                .len() as u64;
            if let Some(max) = query.max_bytes {
                if !out.events.is_empty() && out.bytes + size > max {
                    out.next_seq = Some(event.seq);
                    break;
                }
            }
            out.bytes += size;
            out.events.push(event);
        }
        Ok(out)
    }
}

impl Store {
    /// The tree as it stood once event `seq` had happened: every tree
    /// event up to and including it, replayed. `None` before the first
    /// snapshot.
    pub fn tree_at(&self, run: &str, seq: u64) -> ToolResult<Option<Tree>> {
        let events = self.read_log(run)?;
        let mut replay = Replay::default();
        for e in upto(&events, run, seq)? {
            replay.feed(e, &|h| self.blobs.get(h))?;
        }
        Ok(replay.tree)
    }

    /// [`Store::tree_at`] for several events, given in order, reading the
    /// run once.
    pub fn trees_at(&self, run: &str, seqs: &[u64]) -> ToolResult<Vec<Option<Tree>>> {
        let events = self.read_log(run)?;
        let mut replay = Replay::default();
        let mut fed = 0;
        let mut out = Vec::with_capacity(seqs.len());
        for &seq in seqs {
            let until = upto(&events, run, seq)?;
            let more = until.get(fed..).ok_or_else(|| {
                ToolError::Internal(format!("trees are read forwards: {seqs:?} is not in order"))
            })?;
            for e in more {
                replay.feed(e, &|h| self.blobs.get(h))?;
            }
            fed = until.len();
            out.push(replay.tree.clone());
        }
        Ok(out)
    }

    /// What changed in the tree from event `from_seq` to event `to_seq`.
    pub fn tree_changes(&self, run: &str, from_seq: u64, to_seq: u64) -> ToolResult<TreeChanges> {
        if from_seq > to_seq {
            return Err(ToolError::Internal(format!(
                "changes run forwards: {from_seq} is after {to_seq}"
            )));
        }
        let events = self.read_log(run)?;
        let all = upto(&events, run, to_seq)?;
        let resolve = |h: &Hash| self.blobs.get(h);
        let mut replay = Replay::default();
        let split = all.len() - (to_seq - from_seq) as usize;
        for e in &all[..split] {
            replay.feed(e, &resolve)?;
        }
        let before = replay.tree.clone();
        for e in &all[split..] {
            replay.feed(e, &resolve)?;
        }
        Ok(match (before, replay.tree) {
            (Some(from), Some(to)) => match crate::tree::diff(&from, &to) {
                Some(d) => TreeChanges::Diff(d),
                None => TreeChanges::Replaced(to),
            },
            (None, Some(to)) => TreeChanges::Replaced(to),
            (_, None) => TreeChanges::Diff(TreeDiff {
                from_version: 0,
                to_version: 0,
                ops: vec![],
            }),
        })
    }
}

/// The events up to and including `seq`, which must exist.
fn upto<'a>(events: &'a [Event], run: &str, seq: u64) -> ToolResult<&'a [Event]> {
    usize::try_from(seq)
        .ok()
        .filter(|&i| i < events.len())
        .map(|i| &events[..=i])
        .ok_or_else(|| ToolError::Internal(format!("run {run} has no event {seq}")))
}

fn matches(q: &Query, e: &Event) -> bool {
    q.streams.as_ref().map_or(true, |s| s.contains(&e.stream))
        && q.from_seq.map_or(true, |from| e.seq >= from)
        && q.from_t.map_or(true, |from| e.t >= from)
        && q.to_t.map_or(true, |to| e.t <= to)
}

const RUN: &str = "run.json";
const EVENTS: &str = "events.jsonl";

/// Replaces the run record atomically, so readers see the old or the new.
fn write_run(dir: &Path, run: &Run) -> ToolResult<()> {
    let bytes = serde_json::to_vec(run).map_err(internal("encode run record"))?;
    write_atomic(dir, &dir.join(RUN), &bytes, "write run record")
}

/// Appends to one run.
pub struct RunWriter {
    run: String,
    dir: PathBuf,
    blobs: BlobStore,
    clock: Box<dyn Clock>,
    state: Mutex<WriterState>,
}

struct WriterState {
    log: File,
    next_seq: u64,
    last_t: u64,
    /// A failed append could not be rolled back; the log is not safe to
    /// extend.
    broken: bool,
    run: Run,
}

impl std::fmt::Debug for RunWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunWriter").field("run", &self.run).finish()
    }
}

impl RunWriter {
    fn open_state(&self) -> ToolResult<MutexGuard<'_, WriterState>> {
        let state = self
            .state
            .lock()
            .map_err(|_| ToolError::Internal("timeline writer poisoned".into()))?;
        if state.broken {
            return Err(ToolError::Internal(format!(
                "run {} lost an append it could not roll back",
                self.run
            )));
        }
        if state.run.outcome != RunOutcome::Running {
            return Err(ToolError::Internal(format!("run {} is finished", self.run)));
        }
        Ok(state)
    }

    /// A body is a JSON object; a blob reference names a stored blob and
    /// carries nothing but its media type.
    fn check_body(&self, body: &Value) -> ToolResult<()> {
        let Some(obj) = body.as_object() else {
            return Err(ToolError::Internal(
                "event body must be a JSON object".into(),
            ));
        };
        let Some(blob) = obj.get("blob") else {
            return Ok(());
        };
        let bad = |why: &str| Err(ToolError::Internal(format!("blob reference {why}")));
        if obj.keys().any(|k| k != "blob" && k != "media_type") {
            return bad("may only carry blob and media_type");
        }
        if obj.get("media_type").is_some_and(|m| !m.is_string()) {
            return bad("media_type must be a string");
        }
        let Some(hash) = blob.as_str() else {
            return bad("must be a string");
        };
        let hash = Hash(hash.to_string());
        if !self.blobs.contains(&hash)? {
            return Err(ToolError::Internal(format!("no blob {}", hash.0)));
        }
        Ok(())
    }
}

/// A run whose writer goes away unfinished did not reach a verdict: it
/// closes as a tool error rather than staying `running` forever.
impl Drop for RunWriter {
    fn drop(&mut self) {
        let running = self
            .state
            .get_mut()
            .is_ok_and(|s| s.run.outcome == RunOutcome::Running && !s.broken);
        if running {
            let _ = self.finish(RunOutcome::ToolError);
        }
    }
}

impl TimelineWriter for RunWriter {
    fn run(&self) -> &str {
        &self.run
    }

    fn append_from(
        &self,
        stream: Stream,
        cause: Option<&str>,
        origin: Option<&Origin>,
        body: Value,
    ) -> ToolResult<u64> {
        self.check_body(&body)?;
        let mut state = self.open_state()?;
        let t = self.clock.now().max(state.last_t);
        let event = Event {
            seq: state.next_seq,
            t,
            stream,
            run: self.run.clone(),
            cause: cause.map(str::to_string),
            origin: origin.cloned(),
            body,
        };
        let mut line = serde_json::to_vec(&event).map_err(internal("encode event"))?;
        line.push(b'\n');
        // One write per event, so a concurrent reader sees whole lines.
        state
            .log
            .write_all(&line)
            .map_err(internal("append event"))?;
        state.next_seq += 1;
        state.last_t = t;
        Ok(event.seq)
    }

    fn put_blob(&self, bytes: &[u8]) -> ToolResult<Hash> {
        self.blobs.put(bytes)
    }

    fn declare_nondeterminism(&self, what: &str) -> ToolResult<()> {
        let mut state = self.open_state()?;
        if !state.run.nondeterminism.iter().any(|w| w == what) {
            let mut run = state.run.clone();
            run.nondeterminism.push(what.to_string());
            write_run(&self.dir, &run)?;
            state.run = run;
        }
        Ok(())
    }

    fn finish(&self, outcome: RunOutcome) -> ToolResult<()> {
        if outcome == RunOutcome::Running {
            return Err(ToolError::Internal(
                "a run finishes with pass, fail or tool_error".into(),
            ));
        }
        let mut state = self.open_state()?;
        state.log.sync_data().map_err(internal("sync event log"))?;
        let mut run = state.run.clone();
        run.outcome = outcome;
        write_run(&self.dir, &run)?;
        state.run = run;
        Ok(())
    }
}

impl TimelineReader for Store {
    fn events(&self, run: &str, query: &Query) -> ToolResult<Vec<Event>> {
        Ok(self.query(run, query)?.events)
    }
    fn blob(&self, hash: &Hash) -> ToolResult<Vec<u8>> {
        self.blobs.get(hash)
    }
    fn history(
        &self,
        run: &str,
        predicate: HistoryPredicate,
        subject: &dyn Fn(&Event) -> bool,
        other: Option<&dyn Fn(&Event) -> bool>,
    ) -> ToolResult<(bool, Vec<u64>)> {
        crate::history::evaluate(&self.read_log(run)?, predicate, subject, other)
    }
}
