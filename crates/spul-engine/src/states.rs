//! Which session builds each snapshot, which checks it, and which wait for
//! that (`spec/world.md`, "Starting a test from a snapshot"). Also what the
//! databases of a slice held when its snapshot was saved, which lasts as long
//! as the engine.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use spul_daemon::engine::EngineResult;
use spul_protocol::{
    protocol::{Error, ErrorKind, Method, NextCall, SnapshotInfo},
    tool::ToolError,
};
use spul_service::{databases, redis};
use tokio::{sync::watch, time::Instant};

/// How long a session has to build or check a snapshot that others wait for.
/// The next one then does it: a client that was killed never ends its session,
/// and would hold up the rest for good.
const WAIT: Duration = Duration::from_secs(300);
/// How many slices' databases are kept. An edit to a service or a setup
/// function gives a snapshot another id, so a watch would pile them up.
const KEPT: usize = 20;

/// What the databases of a slice held once its services had stopped.
#[derive(Debug)]
pub(crate) struct Left {
    pub servers: databases::Saved,
    pub redis: BTreeMap<String, redis::Saved>,
    /// Where the session's clock stood, unless time was real.
    pub clock_ms: Option<f64>,
    /// See [`Left::lost`].
    pub lost: AtomicBool,
}

impl Left {
    /// Notes that no server starts from it: something cleaned up temporary
    /// files, for example. The next session builds it again.
    pub(crate) fn lost(&self) {
        self.lost.store(true, Ordering::SeqCst);
    }
}

/// A saved snapshot of a slice.
#[derive(Debug)]
pub(crate) struct SavedState {
    pub info: SnapshotInfo,
    /// Its browser state, as JSON.
    pub state: Vec<u8>,
    pub left: Left,
}

/// What a session that starts from a snapshot is for.
#[derive(Debug)]
pub(crate) enum Start {
    /// Nothing has saved it: the session builds it.
    Build,
    /// It starts from it, to run its check.
    Check(Option<Arc<SavedState>>),
    /// It starts from it, for its test.
    From(Option<Arc<SavedState>>),
}

impl Start {
    /// What the databases of the session's slice start with.
    pub(crate) fn held(&self) -> Option<&Arc<SavedState>> {
        match self {
            Start::Build => None,
            Start::Check(held) | Start::From(held) => held.as_ref(),
        }
    }
}

/// How the work of a session on a snapshot went.
type Verdict = Result<(), String>;

/// Where a snapshot is.
#[derive(Debug, Default)]
enum Stage {
    #[default]
    Missing,
    /// The session that builds it, and the verdict it gave.
    Building(String, Option<Verdict>),
    /// Saved, and not checked by a session of this engine.
    Saved,
    /// The same for the session that checks it.
    Checking(String, Option<Verdict>),
    Ready,
}

#[derive(Debug, Default)]
struct State {
    stage: Stage,
    /// When the session at work on it began.
    since: Option<Instant>,
    held: Option<Arc<SavedState>>,
    /// How often building or checking it failed, and why the last time.
    failures: u64,
    why: String,
    /// When a session last asked for it, as a count of all that asked.
    used: u64,
}

/// Every snapshot sessions of this engine asked for, by id.
#[derive(Debug, Default)]
pub(crate) struct States {
    all: Mutex<HashMap<String, State>>,
    /// Ticks when a stage changes.
    changed: watch::Sender<u64>,
    stopping: watch::Sender<bool>,
}

/// What [`States::begin`] asks for.
pub(crate) struct Asked<'a> {
    pub session: &'a str,
    pub id: &'a str,
    /// The snapshot's name, for what a person reads.
    pub name: &'a str,
    /// Whether it has a check.
    pub check: bool,
    /// Whether it holds the databases of a slice.
    pub slice: bool,
}

impl States {
    /// What `asked.session` is for, once no other session builds or checks
    /// its snapshot. `on_disk` says whether one of a browser alone is saved.
    pub(crate) async fn begin(
        &self,
        asked: Asked<'_>,
        on_disk: impl Fn() -> EngineResult<bool>,
    ) -> EngineResult<Start> {
        let Asked { name, session, .. } = asked;
        let mut changed = self.changed.subscribe();
        let mut stopping = self.stopping.subscribe();
        let mut came = None;
        loop {
            changed.borrow_and_update();
            let until = {
                let mut all = self.all.lock().expect("states lock");
                let used = all.values().map(|s| s.used).max().unwrap_or(0) + 1;
                let state = all.entry(asked.id.to_owned()).or_default();
                state.used = used;
                if state.failures != *came.get_or_insert(state.failures) {
                    return Err(unsaved(format!(
                        "snapshot {name} was not saved: {}",
                        state.why
                    )));
                }
                let lost = |held: &Arc<SavedState>| held.left.lost.load(Ordering::SeqCst);
                if state.held.as_ref().is_some_and(lost) {
                    state.held = None;
                }
                let at_work = matches!(state.stage, Stage::Building(..) | Stage::Checking(..));
                let until = state.since.filter(|_| at_work).map(|since| since + WAIT);
                match until.filter(|until| *until > Instant::now()) {
                    Some(until) => until,
                    None => {
                        let saved = match asked.slice {
                            true => state.held.is_some(),
                            false => on_disk()?,
                        };
                        let ready = matches!(state.stage, Stage::Ready) || !asked.check;
                        let held = state.held.clone();
                        let session = session.to_owned();
                        let (stage, start) = match (saved, ready) {
                            (false, _) => (Stage::Building(session, None), Start::Build),
                            (true, false) => (Stage::Checking(session, None), Start::Check(held)),
                            (true, true) => (Stage::Ready, Start::From(held)),
                        };
                        state.stage = stage;
                        state.since = Some(Instant::now());
                        return Ok(start);
                    }
                }
            };
            tokio::select! {
                _ = changed.changed() => {}
                _ = stopping.wait_for(|stopping| *stopping) => {
                    let why = "the engine is shutting down: it starts no more sessions";
                    return Err(ToolError::Internal(why.into()).into());
                }
                () = tokio::time::sleep_until(until) => {}
            }
        }
    }

    /// Whether `session` builds the snapshot `id`.
    pub(crate) fn builds(&self, session: &str, id: &str) -> bool {
        let all = self.all.lock().expect("states lock");
        let stage = all.get(id).map(|state| &state.stage);
        matches!(stage, Some(Stage::Building(by, _)) if by == session)
    }

    /// Notes that `session` saved the snapshot `id`, with what its slice's
    /// databases held, if it has one.
    pub(crate) fn saved(&self, session: &str, id: &str, held: Option<SavedState>) {
        let mut all = self.all.lock().expect("states lock");
        let state = all.entry(id.to_owned()).or_default();
        match &state.stage {
            Stage::Building(by, _) | Stage::Checking(by, _) if by != session => {}
            _ => state.stage = Stage::Saved,
        }
        let mut old = vec![std::mem::replace(&mut state.held, held.map(Arc::new))];
        // The ones asked for longest ago go first.
        let mut kept: Vec<_> = all
            .values_mut()
            .filter(|s| s.held.is_some() && !matches!(s.stage, Stage::Checking(..)))
            .collect();
        kept.sort_by_key(|state| std::cmp::Reverse(state.used));
        for state in kept.into_iter().skip(KEPT) {
            old.push(state.held.take());
            state.stage = Stage::Missing;
        }
        drop(all);
        delete(old);
        self.tick();
    }

    /// Takes how the work of `session` on a snapshot went, which counts once
    /// the session has ended: until then its services may hold their ports.
    /// Gives the id of a snapshot that is not to be used after all.
    pub(crate) fn report(
        &self,
        session: &str,
        failed: Option<String>,
    ) -> EngineResult<Option<String>> {
        let mut all = self.all.lock().expect("states lock");
        for (id, state) in all.iter_mut() {
            let (verdict, checks) = match &mut state.stage {
                Stage::Building(by, verdict) if by == session => (verdict, false),
                Stage::Checking(by, verdict) if by == session => (verdict, true),
                _ => continue,
            };
            let Some(why) = failed else {
                if !checks {
                    break;
                }
                *verdict = Some(Ok(()));
                return Ok(None);
            };
            let what = if checks { "check" } else { "setup" };
            *verdict = Some(Err(format!("its {what} failed: {why}")));
            delete(vec![state.held.take()]);
            return Ok(checks.then(|| id.clone()));
        }
        let why = match failed {
            None => format!(
                "session {session:?} checks no snapshot, so it has nothing to report: only a \
                 session whose snapshot came with a check does"
            ),
            Some(_) => {
                format!(
                    "session {session:?} neither builds nor checks a snapshot that is not saved"
                )
            }
        };
        Err(Error::new(ErrorKind::InvalidParams, why))
    }

    /// Lets go of what `session` was building or checking: it has ended, or
    /// did not start.
    pub(crate) fn ended(&self, session: &str) {
        let mut all = self.all.lock().expect("states lock");
        for state in all.values_mut() {
            let (by, verdict, before) = match &mut state.stage {
                Stage::Building(by, verdict) => (by, verdict, Stage::Missing),
                Stage::Checking(by, verdict) => (by, verdict, Stage::Saved),
                _ => continue,
            };
            if by != session {
                continue;
            }
            state.stage = match verdict.take() {
                None => before,
                Some(Ok(())) => Stage::Ready,
                Some(Err(why)) => {
                    state.failures += 1;
                    state.why = why;
                    Stage::Missing
                }
            };
        }
        drop(all);
        self.tick();
    }

    /// What is kept of the slice's snapshot `id`, for a fork of a run that
    /// started from it.
    pub(crate) fn held(&self, id: &str) -> EngineResult<Arc<SavedState>> {
        let all = self.all.lock().expect("states lock");
        let held = all.get(id).and_then(|state| state.held.clone());
        held.ok_or_else(|| {
            unsaved(format!(
                "no snapshot {id:?}: one that holds databases is kept by the daemon that saved \
                 it, at most until it stops"
            ))
        })
    }

    /// Ends every wait, and deletes what is kept.
    pub(crate) fn stop(&self) {
        self.stopping.send_replace(true);
        let all = std::mem::take(&mut *self.all.lock().expect("states lock"));
        drop(all);
    }

    fn tick(&self) {
        self.changed.send_modify(|n| *n += 1);
    }
}

/// Deletes what was kept, on a thread that may block: it is a database
/// server's whole directory.
fn delete(old: Vec<Option<Arc<SavedState>>>) {
    if old.iter().any(Option::is_some) {
        tokio::task::spawn_blocking(move || drop(old));
    }
}

fn unsaved(why: String) -> Error {
    Error::new(ErrorKind::NotFound, why).with_next(vec![NextCall {
        method: Method::SessionNew,
        params: None,
        why: None,
    }])
}

/// Lets go of a snapshot if its session does not start.
pub(crate) struct Turn<'a> {
    states: &'a States,
    session: Option<&'a str>,
}

impl<'a> Turn<'a> {
    pub(crate) fn of(states: &'a States, session: &'a str) -> Turn<'a> {
        Turn {
            states,
            session: Some(session),
        }
    }

    /// The session has started, so its end lets go of it.
    pub(crate) fn started(mut self) {
        self.session = None;
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        if let Some(session) = self.session {
            self.states.ended(session);
        }
    }
}

#[cfg(test)]
mod tests {
    use tokio::task::JoinSet;

    use super::*;

    fn held() -> SavedState {
        SavedState {
            info: SnapshotInfo {
                id: "i".into(),
                name: "in".into(),
                blob: "b".into(),
                bytes: 0,
                databases: None,
            },
            state: Vec::new(),
            left: Left {
                servers: databases::Saved::default(),
                redis: BTreeMap::new(),
                clock_ms: None,
                lost: AtomicBool::new(false),
            },
        }
    }

    async fn begin(states: &States, session: &str, check: bool) -> EngineResult<Start> {
        let asked = Asked {
            session,
            id: "i",
            name: "in",
            check,
            slice: true,
        };
        states
            .begin(asked, || panic!("not of a browser alone"))
            .await
    }

    /// Starts one that is expected to wait.
    async fn waits(
        states: &Arc<States>,
        session: &'static str,
    ) -> tokio::task::JoinHandle<EngineResult<Start>> {
        let its = states.clone();
        let waiting = tokio::spawn(async move { begin(&its, session, true).await });
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!waiting.is_finished());
        waiting
    }

    #[tokio::test]
    async fn one_session_builds_one_checks_and_the_rest_start_from_it() {
        let states = Arc::new(States::default());
        assert!(matches!(begin(&states, "s1", true).await, Ok(Start::Build)));
        let (second, third) = (waits(&states, "s2").await, waits(&states, "s3").await);
        assert!(states.builds("s1", "i") && !states.builds("s2", "i"));
        states.saved("s1", "i", Some(held()));
        states.ended("s1");
        // One of the two, whichever came to it first.
        tokio::time::sleep(Duration::from_millis(20)).await;
        let (checks, by, waits) = match second.is_finished() {
            true => (second, "s2", third),
            false => (third, "s3", second),
        };
        assert!(matches!(checks.await.unwrap(), Ok(Start::Check(Some(_)))));
        states.report(by, None).unwrap();
        assert!(!waits.is_finished(), "its services may still run");
        states.ended(by);
        assert!(matches!(waits.await.unwrap(), Ok(Start::From(Some(_)))));
        assert!(matches!(
            begin(&states, "s4", true).await,
            Ok(Start::From(_))
        ));
        assert!(states.held("i").is_ok());
    }

    #[tokio::test]
    async fn a_failure_is_told_to_those_that_waited_and_the_next_builds_again() {
        let states = Arc::new(States::default());
        begin(&states, "s1", true).await.unwrap();
        let waiting = waits(&states, "s2").await;
        states.report("s1", Some("no such button".into())).unwrap();
        states.ended("s1");
        let error = waiting.await.unwrap().unwrap_err();
        assert_eq!(error.data.kind, ErrorKind::NotFound);
        assert_eq!(
            error.message,
            "snapshot in was not saved: its setup failed: no such button"
        );
        assert!(matches!(begin(&states, "s3", true).await, Ok(Start::Build)));
        states.saved("s3", "i", Some(held()));
        states.ended("s3");

        assert!(matches!(
            begin(&states, "s4", true).await,
            Ok(Start::Check(_))
        ));
        let waiting = waits(&states, "s5").await;
        let gone = states.report("s4", Some("signed out".into())).unwrap();
        assert_eq!(gone.as_deref(), Some("i"));
        states.ended("s4");
        let error = waiting.await.unwrap().unwrap_err();
        assert!(
            error.message.ends_with("its check failed: signed out"),
            "{error:?}"
        );
        assert_eq!(states.held("i").unwrap_err().data.kind, ErrorKind::NotFound);
        assert!(matches!(begin(&states, "s6", true).await, Ok(Start::Build)));
    }

    #[tokio::test]
    async fn a_session_that_ends_with_no_word_leaves_its_work_to_the_next() {
        let states = Arc::new(States::default());
        begin(&states, "s1", true).await.unwrap();
        let waiting = waits(&states, "s2").await;
        drop(Turn::of(&states, "s1"));
        assert!(matches!(waiting.await.unwrap(), Ok(Start::Build)));
        states.saved("s2", "i", Some(held()));
        begin(&states, "s3", true).await.unwrap();
        states.ended("s3");
        assert!(matches!(
            begin(&states, "s4", true).await,
            Ok(Start::Check(_))
        ));
    }

    /// A test process that was killed never ends its session.
    #[tokio::test(start_paused = true)]
    async fn the_work_of_a_session_that_never_ends_goes_to_one_that_waited() {
        let states = Arc::new(States::default());
        begin(&states, "s1", true).await.unwrap();
        tokio::time::sleep(WAIT / 2).await;
        let mut two = JoinSet::new();
        for session in ["s2", "s3"] {
            let its = states.clone();
            two.spawn(async move { (session, begin(&its, session, true).await) });
        }
        let (by, start) = two.join_next().await.unwrap().unwrap();
        assert!(matches!(start, Ok(Start::Build)));
        assert!(states.builds(by, "i") && !states.builds("s1", "i"));
        // The other waits for that one now, and not for the first.
        tokio::time::sleep(WAIT / 2).await;
        assert!(two.try_join_next().is_none());
        states.ended("s1");
        assert!(states.builds(by, "i"));
        states.saved(by, "i", Some(held()));
        states.ended(by);
        let (_, start) = two.join_next().await.unwrap().unwrap();
        assert!(matches!(start, Ok(Start::Check(_))));
    }

    #[tokio::test]
    async fn one_whose_files_are_gone_is_built_again() {
        let states = States::default();
        begin(&states, "s1", false).await.unwrap();
        states.saved("s1", "i", Some(held()));
        states.ended("s1");
        states.held("i").unwrap().left.lost();
        assert!(matches!(
            begin(&states, "s2", false).await,
            Ok(Start::Build)
        ));
        assert!(states.held("i").is_err());
    }

    #[tokio::test]
    async fn only_the_session_at_work_on_a_snapshot_reports_on_it() {
        let states = States::default();
        begin(&states, "s1", false).await.unwrap();
        for (session, failed) in [("s1", None), ("s2", None), ("s2", Some("no".to_owned()))] {
            let error = states.report(session, failed).unwrap_err();
            assert_eq!(error.data.kind, ErrorKind::InvalidParams);
        }
        states.saved("s1", "i", Some(held()));
        assert!(states.report("s1", Some("no".into())).is_err());
        // With no check, it is ready as it is.
        assert!(matches!(
            begin(&states, "s2", false).await,
            Ok(Start::From(_))
        ));
    }

    #[tokio::test]
    async fn those_asked_for_longest_ago_are_let_go_of() {
        let states = States::default();
        for i in 0..=KEPT {
            let id = i.to_string();
            let asked = Asked {
                session: "s",
                id: &id,
                name: "in",
                check: false,
                slice: true,
            };
            states.begin(asked, || Ok(false)).await.unwrap();
            states.saved("s", &id, Some(held()));
        }
        assert!(states.held("0").is_err());
        assert!(states.held("1").is_ok());
    }

    #[tokio::test]
    async fn a_shutdown_ends_a_wait() {
        let states = Arc::new(States::default());
        begin(&states, "s1", true).await.unwrap();
        let waiting = waits(&states, "s2").await;
        states.stop();
        let error = waiting.await.unwrap().unwrap_err();
        assert!(error.message.contains("shutting down"), "{error:?}");
    }
}
