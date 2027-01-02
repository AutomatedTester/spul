//! A session's gated network (`spec/world.md`, "Network"): the
//! `spul-world` interceptor run with the session's world, its test's
//! tape, and in record mode the tape written when the session ends.
//!
//! A test's tape is found by its name, `<package>::<title>`: the npm
//! package of that name owns it, at `<package>/<tapes.dir>/<title>.json`.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use serde_json::{json, Value};
use spul_browser::browser::{BrowserKind, Tab};
use spul_build::{
    components::{self, Components},
    npm::Npm,
};
use spul_daemon::engine::EngineResult;
use spul_protocol::{
    timeline::{AnsweredBy, NetworkPhase},
    tool::{ToolError, ToolResult},
    world::{PermissionAnswer, RequestMatch, Tape, TapeEntry, TapedRequests, World},
};
use spul_world::{
    catcher::Catcher,
    gate::{fits, Mode},
    host::HostPattern,
    network::{Holder, Interceptor, Options, Verdict, Verdicts},
    redact::Redactor,
    services::{Recorded, ServiceGate},
    tape,
};

use crate::{slice, world};

/// Where a session's test keeps its tape.
struct TapeFile {
    path: PathBuf,
    /// From the repository root, as events name it.
    name: String,
    test: String,
}

/// The tape a recording session writes, if its test says where.
pub(crate) struct Recording {
    tape: Option<TapeFile>,
    recorded_at: String,
    test: Option<String>,
    redactor: Redactor,
}

impl Recording {
    /// The recording of `test`'s tape, by a session that started at
    /// `started_at`.
    pub(crate) fn new(
        root: &Path,
        world: &World,
        test: Option<&str>,
        started_at: &str,
        redactor: Redactor,
    ) -> ToolResult<Recording> {
        let tape = match test {
            Some(test) => tape_file(root, world, test, Mode::Record)?,
            None => None,
        };
        Ok(Recording {
            tape,
            recorded_at: started_at.to_owned(),
            test: test.map(str::to_owned),
            redactor,
        })
    }

    /// Writes the tape. Gives Spul's failures.
    pub(crate) fn write(
        &self,
        entries: Vec<TapeEntry>,
        incomplete: &[(String, String)],
    ) -> Vec<String> {
        let mut tool_errors = unanswered(incomplete);
        let Some(file) = &self.tape else {
            tool_errors.push(match &self.test {
                Some(test) => format!(
                    "record mode puts a test's tape in its npm package, but the test {test:?} \
                     names none: name it `<package>::<title>`"
                ),
                None => "record mode needs the session's test (session.new's test) to know \
                         where its tape goes"
                    .to_owned(),
            });
            return tool_errors;
        };
        let mut tape = Tape {
            version: 1,
            test: file.test.clone(),
            recorded_at: self.recorded_at.clone(),
            entries,
        };
        self.redactor.tape(&mut tape);
        // One that cannot be read is written over, as it always was.
        if let Ok(Some(mut before)) = tape::read(&file.path) {
            // As it would be written now, so that what is accepted stays so.
            self.redactor.tape(&mut before);
            tape::keep_accepted(&before, &mut tape.entries);
        }
        if let Err(e) = tape::write(&file.path, &tape) {
            tool_errors.push(e.to_string());
        }
        tool_errors
    }

    /// Writes the tape of a slice, unless it lacks an answer: then the one
    /// there is stays as it was. Gives Spul's failures.
    pub(crate) fn write_whole(&self, recorded: Recorded) -> Vec<String> {
        if recorded.incomplete.is_empty() {
            return self.write(recorded.entries, &[]);
        }
        unanswered(&recorded.incomplete)
    }

    /// Whether there is a tape there already.
    pub(crate) fn exists(&self) -> bool {
        self.tape.as_ref().is_some_and(|file| file.path.exists())
    }
}

/// Why requests, by method and URL, are not on the tape.
fn unanswered(incomplete: &[(String, String)]) -> Vec<String> {
    let requests = incomplete.iter();
    requests
        .map(|(method, url)| {
            format!(
                "{method} {url} had no response when its caller gave up or the session ended, so \
                 it is not on the tape"
            )
        })
        .collect()
}

/// What a run that replays a tape depends on, for the answers services gave
/// (`spec/world.md`, "Tape provenance").
#[derive(Default)]
pub(crate) struct Reliance {
    path: String,
    provisional: Vec<usize>,
    /// Each answer with the hash of the code that gave it.
    code: Vec<(usize, String)>,
    /// What that code hashes to now.
    now: Now,
    /// What a request that is not the one it recorded does; `None` when that
    /// is not in question either.
    requests: Option<TapedRequests>,
}

/// The hash now of the code a tape is recorded from.
#[derive(Default)]
enum Now {
    /// The test names no slice to record from.
    #[default]
    Unnamed,
    /// Hashed while the session runs, since it reads every source file.
    Hashing(tokio::task::JoinHandle<EngineResult<String>>),
    /// Not in question.
    Unasked,
}

impl Reliance {
    /// The tape's path from the repository root.
    pub(crate) fn path(&self) -> &str {
        &self.path
    }

    /// On the tape at `path`, which the world's slice was to record.
    pub(crate) fn on(root: &Path, world: &World, tape: Option<&Tape>, path: &str) -> Reliance {
        let mut on = Reliance::on_checked(tape, path);
        let slice = world::recorded_from(world).filter(|_| !on.code.is_empty());
        on.now = match slice {
            Some(slice) => {
                let (root, slice) = (root.to_path_buf(), slice.to_owned());
                let hashing = async move { slice::code_of(&root, &slice).await };
                Now::Hashing(tokio::spawn(hashing))
            }
            None => Now::Unnamed,
        };
        let requests = world.tapes.as_ref().and_then(|t| t.requests);
        on.requests = Some(requests.unwrap_or(TapedRequests::Report));
        on
    }

    /// On a tape whose own answers are what is checked, so that they may be
    /// stale is no news.
    pub(crate) fn on_checked(tape: Option<&Tape>, path: &str) -> Reliance {
        let entries = tape.iter().flat_map(|t| t.entries.iter().enumerate());
        let code = entries.filter_map(|(at, e)| Some((at, e.provenance.as_ref()?.code.clone())));
        Reliance {
            path: path.to_owned(),
            provisional: tape.iter().flat_map(|t| tape::provisional(t)).collect(),
            code: code.collect(),
            now: Now::Unasked,
            requests: None,
        }
    }

    /// Whether a request that is not the one the tape recorded fails the
    /// test.
    pub(crate) fn fails(&self) -> bool {
        self.requests == Some(TapedRequests::Fail)
    }

    /// What a run that used the tape's entries `used` depends on, a line for
    /// each. Its requests could be `unrecorded`, which is a line unless it
    /// fails the test, or `unread`, and so not compared. That the code cannot be hashed changes nothing the test saw, so
    /// it is one of them and not a tool error.
    pub(crate) async fn among(self, used: &[usize], unrecorded: bool, unread: bool) -> Vec<String> {
        let mut on = Vec::new();
        if unrecorded && self.requests == Some(TapedRequests::Report) {
            let path = &self.path;
            on.push(format!("tape {path} answered a request it did not record"));
        }
        if unread {
            on.push(format!(
                "tape {} answered a request whose body could not be read",
                self.path
            ));
        }
        if self.provisional.iter().any(|at| used.contains(at)) {
            on.push(format!("tape {} is provisional", self.path));
        }
        let mut code = self.code.iter().filter(|(at, _)| used.contains(at));
        let stale = match self.now {
            Now::Unnamed => code.next().is_some(),
            Now::Hashing(hashing) => {
                let code: Vec<_> = code.collect();
                if code.is_empty() {
                    return on;
                }
                let checked = match hashing.await {
                    Ok(Ok(now)) => Ok(code.iter().any(|(_, then)| *then != now)),
                    Ok(Err(e)) => Err(e.message),
                    Err(e) => Err(e.to_string()),
                };
                checked.unwrap_or_else(|why| {
                    on.push(format!("tape {} could be stale: {why}", self.path));
                    false
                })
            }
            Now::Unasked => false,
        };
        if stale {
            on.push(format!("tape {} is stale", self.path));
        }
        on
    }
}

/// One session's gate.
pub(crate) struct SessionGate {
    interceptor: Interceptor,
    /// In record mode, the tape to write.
    recording: Option<Recording>,
    reliance: Reliance,
    /// The world's declared polls.
    polls: Vec<RequestMatch>,
    /// The world's pass-through hosts.
    pass_through: Vec<HostPattern>,
}

/// What a session's gate left when it stopped.
pub(crate) struct Finished {
    /// Spul's failures: each makes the run a tool error.
    pub tool_errors: Vec<String>,
    /// Whether it saw a request that fails the test.
    pub failed: bool,
    /// What the run depends on that a person has yet to accept, or that may
    /// no longer be so.
    pub relies_on: Vec<String>,
}

/// Whether a session with a gate can have a browser of this kind together with
/// others. Firefox stops the pages of every tab but one, and a gate that
/// records holds the responses of every session.
pub(crate) fn shares(kind: BrowserKind, mode: Mode) -> bool {
    match kind {
        BrowserKind::Chrome | BrowserKind::Edge => mode == Mode::Replay,
        BrowserKind::Firefox => false,
    }
}

/// Whether the app may read the clipboard, by what its world answers. A
/// browser has one for all its tabs, so such a session has its own browser.
pub(crate) fn reads_clipboard(world: Option<&World>) -> bool {
    let device = world.and_then(|w| w.device.as_ref());
    let answers = device.and_then(|d| d.permissions.as_ref());
    answers
        .into_iter()
        .flatten()
        .any(|(name, answer)| *answer == PermissionAnswer::Granted && name.starts_with("clipboard"))
}

impl SessionGate {
    /// Starts gating what `tab` and its popups ask for with `world`, the session's world after its
    /// test's overrides. `test` is the session's test, which finds its
    /// tape; `started_at` is when the session started, for a recorded
    /// tape's `recorded_at`. `services` is the slice it runs in front of,
    /// which records the tape in its place.
    pub(crate) async fn start(
        tab: &Tab,
        world: &World,
        root: &Path,
        test: Option<&str>,
        mode: Mode,
        started_at: &str,
        services: Option<Arc<ServiceGate>>,
    ) -> ToolResult<SessionGate> {
        let (recording, (tape, tape_path)) = match (mode, test) {
            (Mode::Record, _) if services.is_some() => (None, (None, None)),
            (Mode::Record, _) => {
                let redactor = Redactor::of(Some(world));
                let recording = Recording::new(root, world, test, started_at, redactor)?;
                let path = recording.tape.as_ref().map(|t| t.name.clone());
                (Some(recording), (None, path))
            }
            (Mode::Replay, Some(test)) => (None, replayed(root, world, test)?),
            (Mode::Replay, None) => (None, (None, None)),
        };
        let path = tape_path.as_deref().unwrap_or_default();
        let reliance = Reliance::on(root, world, tape.as_ref(), path);
        let options = Options {
            world: world.clone(),
            mode,
            tape,
            tape_path,
            root: root.to_path_buf(),
            contexts: None,
            user_context: shares(tab.browser().kind(), mode).then(|| tab.user_context().to_owned()),
        };
        let browser = tab.browser().clone();
        let interceptor = match services {
            Some(services) => Interceptor::before(browser, options, services).await?,
            None => Interceptor::start(browser, options).await?,
        };
        Ok(SessionGate {
            interceptor,
            recording,
            reliance,
            polls: world.polls.clone().unwrap_or_default(),
            pass_through: world
                .pass_through
                .iter()
                .flatten()
                .filter_map(|h| HostPattern::parse(h).ok())
                .collect(),
        })
    }

    /// Answers the requests the browser does not hold, too: see
    /// [`Interceptor::catch`].
    pub(crate) fn catch(&self, catcher: &Catcher) {
        self.interceptor.catch(catcher);
    }

    /// What annotates the run's network events with the gate's decisions.
    pub(crate) fn annotator(&self) -> Annotator {
        Annotator {
            verdicts: self.interceptor.verdicts(),
            polls: self.polls.clone(),
            pass_through: self.pass_through.clone(),
            to_pass_through: Default::default(),
            announced: Default::default(),
            recording: self.recording.is_some(),
            from_tape: Default::default(),
        }
    }

    /// Puts on each of the browser's requests the `traceparent` that `of`
    /// answers for its id.
    pub(crate) fn trace_requests(
        &self,
        of: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) {
        self.interceptor.trace_requests(of);
    }

    /// Calls `then` once the gate has decided, or never will, a request that
    /// [`Annotator::deciding`] was asked about too early.
    pub(crate) fn on_decided(&self, then: impl Fn() + Send + Sync + 'static) {
        self.interceptor.on_decided(then);
    }

    /// The session is opening its app at `url`: the first such origin is
    /// the app's, which tapes write as `{app}` (`spec/world.md`, "Tapes").
    pub(crate) fn opening_app(&self, url: &str) {
        self.interceptor.set_app_origin(url);
    }

    /// Whether the app has no network, and so no answer.
    pub(crate) fn set_offline(&self, offline: bool) {
        self.interceptor.set_offline(offline);
    }

    /// Serves `fixtures` from now on, each replacing the fixture of its
    /// name: Spul's own pages, such as a component's harness page.
    pub(crate) fn serve(&self, fixtures: Vec<(String, spul_protocol::world::Fixture)>) {
        self.interceptor.add_fixtures(fixtures);
    }

    /// The requests refused so far, each named `METHOD url`.
    pub(crate) fn refused(&self) -> Vec<String> {
        self.interceptor
            .refused()
            .into_iter()
            .map(|(method, url)| format!("{method} {url}"))
            .collect()
    }

    /// The first request that reached the network without passing the gate, or
    /// that Spul could not answer, as the tool error it is.
    pub(crate) fn misled(&self) -> Option<ToolError> {
        let escaped = self.interceptor.escaped();
        let mut all = escaped.into_iter().chain(self.interceptor.unanswered());
        all.next().map(ToolError::Internal)
    }

    /// The requests so far that fail the test because its tape did not
    /// record them, each named with how it differs.
    pub(crate) async fn unrecorded(&self) -> Vec<String> {
        if !self.reliance.fails() {
            return Vec::new();
        }
        self.interceptor.decided().await;
        self.interceptor.verdicts().unrecorded()
    }

    /// Stops gating a session that never started, so that nothing of it holds
    /// the browser. No tape is written.
    pub(crate) async fn abandon(self) {
        let _ = self.interceptor.stop().await;
    }

    /// Stops gating, and in record mode writes the test's tape.
    pub(crate) async fn finish(self) -> Finished {
        let verdicts = self.interceptor.verdicts();
        let report = self.interceptor.stop().await;
        let unrecorded = !verdicts.unrecorded().is_empty();
        let mut handled = report.handled.iter();
        let failed =
            handled.any(|h| h.verdict == Verdict::Refused) || (unrecorded && self.reliance.fails());
        let mut tool_errors = report.tool_errors;
        let used = report.handled.iter().filter_map(|h| match &h.verdict {
            Verdict::Answered(Some(AnsweredBy::Tape { entry, .. })) => Some(*entry as usize),
            _ => None,
        });
        let used: Vec<_> = used.collect();
        let relies_on = self.reliance;
        let relies_on = relies_on.among(&used, unrecorded, verdicts.unread());
        let relies_on = relies_on.await;
        if let Some(recording) = &self.recording {
            tool_errors.extend(recording.write(report.recorded, &report.incomplete));
        }
        Finished {
            tool_errors,
            failed,
            relies_on,
        }
    }
}

/// The tape that answers `test`'s requests in replay, and its path as
/// events name it. A test with no tape yet still has the path.
pub(crate) fn replayed(
    root: &Path,
    world: &World,
    test: &str,
) -> ToolResult<(Option<Tape>, Option<String>)> {
    Ok(match tape_file(root, world, test, Mode::Replay)? {
        Some(file) => (tape::read(&file.path)?, Some(file.name)),
        None => (None, None),
    })
}

/// The tape of `test`, a `<package>::<title>` name; `None` when the name
/// names no package. A component's test, `component:<name>::<title>`, has
/// its tape in the package of the component's module. When replaying in a
/// repository with no npm package of that name, the test has no tape, so its
/// requests go unanswered; when recording, the tape has nowhere to go, which is
/// Spul's failure.
fn tape_file(root: &Path, world: &World, test: &str, mode: Mode) -> ToolResult<Option<TapeFile>> {
    let Some((package, _)) = test.split_once("::") else {
        return Ok(None);
    };
    let component = package.strip_prefix(components::PREFIX);
    let found = match component {
        Some(name) => Components::new(root).package_dir(name)?,
        None => Npm::new(root).package_dir(package)?,
    };
    let found = match found {
        None if mode == Mode::Replay => return Ok(None),
        found => found,
    };
    let Some(dir) = found else {
        return Err(ToolError::Internal(format!(
            "the test {test:?} names {package:?}, which is no npm package or \
             component here, so its tape cannot be found"
        )));
    };
    let tapes_dir = world.tapes.as_ref().and_then(|t| t.dir.as_deref());
    let path = tape::tape_path_by_name(&dir, tapes_dir, test)?;
    let name = path
        .strip_prefix(root)
        .unwrap_or(&path)
        .to_string_lossy()
        .replace('\\', "/");
    Ok(Some(TapeFile {
        path,
        name,
        test: test.to_owned(),
    }))
}

/// Adds the gate's decisions to the run's network events.
pub(crate) struct Annotator {
    verdicts: Verdicts,
    polls: Vec<RequestMatch>,
    /// The world's pass-through hosts.
    pass_through: Vec<HostPattern>,
    /// The requests seen to a pass-through host, by request id and
    /// redirect count: what a fixture did not answer reached the real
    /// network.
    to_pass_through: std::sync::Mutex<Vec<(String, u64)>>,
    /// The requests the browser announced, by request id and redirect count.
    /// Only these can be held: Chrome sends nothing but the error of a request
    /// the page gives up on at once.
    announced: std::sync::Mutex<HashSet<(String, u64)>>,
    /// Whether the gate records the session's tape, from the real network.
    recording: bool,
    /// The tape entries that answered requests, by tape and index, as the
    /// gate's decisions for responses and errors reach the run.
    from_tape: std::sync::Mutex<Vec<(String, u64)>>,
}

impl Annotator {
    /// Whether one of the browser's network events is the error of a request
    /// the gate may still decide: the page gave up on it before the gate had.
    pub(crate) fn deciding(&self, body: &Value) -> bool {
        let redirect_count = body["redirect_count"].as_u64().unwrap_or(0);
        let request = body["request"].as_str().unwrap_or_default();
        let key = (request.to_owned(), redirect_count);
        body["phase"] == json!(NetworkPhase::Error)
            && self
                .announced
                .lock()
                .expect("announced lock")
                .contains(&key)
            && self.verdicts.deciding(request, redirect_count)
    }

    /// The session's requests so far that its tape did not record, each named
    /// with how it differs from the one whose answer it was given.
    pub(crate) fn unrecorded(&self) -> Vec<String> {
        self.verdicts.unrecorded()
    }

    /// Whether any of the session's requests went to a pass-through host
    /// so far: its run used the real network, so no tape replays it. A
    /// request the gate has not decided yet counts.
    pub(crate) fn passed_through(&self) -> bool {
        let seen = self.to_pass_through.lock().expect("pass-through lock");
        seen.iter().any(|(request, redirects)| {
            match self.verdicts.of(request, *redirects).map(|h| h.verdict) {
                None => true,
                Some(Verdict::Answered(Some(AnsweredBy::PassThrough { .. }))) => true,
                Some(_) => false,
            }
        })
    }

    /// Adds the gate's decision to a network event's body. Every step of
    /// a request that fits a declared poll is periodic; that is known from
    /// its method and URL, since the gate may not have decided yet when the
    /// request's own step is written. A response says what answered it; a refused request's fetch
    /// error becomes its one `refused` step (`spec/world.md`). The gate
    /// decides before it tells the browser, so both are known by then.
    /// The tape entries that answered the session's requests so far, each
    /// once: `None` when the gate records, since then the real network
    /// answered and the tape is written only when the session ends.
    pub(crate) fn tape_entries(&self) -> Option<Vec<(String, u64)>> {
        (!self.recording).then(|| self.from_tape.lock().expect("tape entries lock").clone())
    }

    pub(crate) fn annotate(&self, body: &mut Value) {
        let Ok(phase) = serde_json::from_value::<NetworkPhase>(body["phase"].clone()) else {
            return;
        };
        if let (Some(method), Some(url)) = (body["method"].as_str(), body["url"].as_str()) {
            if self.polls.iter().any(|m| fits(m, method, url)) {
                body["periodic"] = json!(true);
            }
        }
        let Some(request) = body["request"].as_str().map(str::to_owned) else {
            return;
        };
        let redirect_count = body["redirect_count"].as_u64().unwrap_or(0);
        if phase == NetworkPhase::Request {
            self.announced
                .lock()
                .expect("announced lock")
                .insert((request.clone(), redirect_count));
            let url = body["url"].as_str().unwrap_or_default();
            if self.pass_through.iter().any(|h| h.matches(url)) {
                self.to_pass_through
                    .lock()
                    .expect("pass-through lock")
                    .push((request.clone(), redirect_count));
            }
        }
        let Some(handled) = self.verdicts.of(&request, redirect_count) else {
            return;
        };
        if let (
            NetworkPhase::Response | NetworkPhase::Error,
            Verdict::Answered(Some(AnsweredBy::Tape { tape, entry })),
        ) = (phase, &handled.verdict)
        {
            let mut used = self.from_tape.lock().expect("tape entries lock");
            if !used.contains(&(tape.clone(), *entry)) {
                used.push((tape.clone(), *entry));
            }
        }
        // Not on the request's own step: the gate may not have decided when
        // that is written, and the same run would then read differently.
        if phase != NetworkPhase::Request && !handled.faults.is_empty() {
            if let Ok(faults) = serde_json::to_value(&handled.faults) {
                body["faults"] = faults;
            }
        }
        match (phase, &handled.verdict) {
            // A page that did not wait for the answer still asked something
            // that the tape did not record.
            (NetworkPhase::Response, Verdict::Answered(Some(by)))
            | (NetworkPhase::Error, Verdict::Answered(Some(by)))
                if phase == NetworkPhase::Response || handled.differs.is_some() =>
            {
                if let Ok(by) = serde_json::to_value(by) {
                    body["answered_by"] = by;
                }
                if let Some(how) = &handled.differs {
                    body["differs"] = json!(how);
                }
            }
            (NetworkPhase::Error, Verdict::Refused) => {
                body["phase"] = json!(NetworkPhase::Refused);
                if let Some(map) = body.as_object_mut() {
                    map.remove("error");
                }
            }
            _ => {}
        }
    }
}

/// Holds the gate's responses while input is dispatched (spec/world.md,
/// "Holding responses").
#[async_trait::async_trait]
pub(crate) trait Holds: Send + Sync {
    async fn hold_responses(&self, hold: bool);
    /// `hold_responses(false)` without awaiting, for a drop guard.
    fn resume_responses(&self);
}

#[async_trait::async_trait]
impl Holds for Holder {
    async fn hold_responses(&self, hold: bool) {
        Holder::hold_responses(self, hold).await;
    }
    fn resume_responses(&self) {
        Holder::resume_responses(self);
    }
}

impl SessionGate {
    /// Holds and resumes this gate's responses without borrowing it.
    pub(crate) fn holder(&self) -> Holder {
        self.interceptor.holder()
    }
}

/// How long an input may run with responses held. A page that waits for a
/// response while it handles input (a synchronous request, say) would
/// otherwise wait for ever: after this the gate releases again while the
/// input goes on.
pub(crate) const INPUT_HOLD: Duration = Duration::from_secs(1);

/// Resumes the gate's responses when dropped: an input that fails or is
/// cancelled does not leave them held.
struct Resume<'a>(&'a dyn Holds);

impl Drop for Resume<'_> {
    fn drop(&mut self) {
        self.0.resume_responses();
    }
}

/// A session's browser whose input is dispatched with the gate's
/// responses held: none lands between an input's events.
pub(crate) struct HeldInput<'a> {
    pub(crate) browser: &'a dyn spul_browser::BrowserSession,
    pub(crate) gate: Option<&'a dyn Holds>,
}

impl HeldInput<'_> {
    /// Runs an input with the gate's responses held.
    async fn held(
        &self,
        input: impl std::future::Future<Output = ToolResult<()>>,
    ) -> ToolResult<()> {
        let Some(gate) = self.gate else {
            return input.await;
        };
        // Before holding: a cancel while holding waits must resume too.
        let _resume = Resume(gate);
        gate.hold_responses(true).await;
        tokio::pin!(input);
        tokio::select! {
            result = &mut input => result,
            () = tokio::time::sleep(INPUT_HOLD) => {
                gate.resume_responses();
                input.await
            }
        }
    }
}

#[async_trait::async_trait]
impl spul_browser::BrowserSession for HeldInput<'_> {
    fn touch(&self) -> bool {
        self.browser.touch()
    }
    async fn navigate(&self, url: &str) -> ToolResult<()> {
        self.browser.navigate(url).await
    }
    async fn add_preload_script(&self, source: &str) -> ToolResult<String> {
        self.browser.add_preload_script(source).await
    }
    async fn probe_call(&self, command: Value) -> ToolResult<Value> {
        self.browser.probe_call(command).await
    }
    async fn probe_call_from(&self, command: Value) -> ToolResult<(Option<String>, Value)> {
        self.browser.probe_call_from(command).await
    }
    async fn probe_snapshot(
        &self,
        frame: Option<&str>,
    ) -> ToolResult<Option<spul_browser::Snapshot>> {
        self.browser.probe_snapshot(frame).await
    }
    async fn probe_call_frame(&self, frame: &str, command: Value) -> ToolResult<Option<Value>> {
        self.browser.probe_call_frame(frame, command).await
    }
    async fn frame_document(&self, frame: &str) -> ToolResult<Option<String>> {
        self.browser.frame_document(frame).await
    }
    async fn remove_preload_script(&self, id: &str) -> ToolResult<()> {
        self.browser.remove_preload_script(id).await
    }
    async fn probe_call_documents(&self, command: Value) -> ToolResult<Vec<ToolResult<Value>>> {
        self.browser.probe_call_documents(command).await
    }
    async fn probe_call_frames(&self, command: Value) -> ToolResult<Vec<ToolResult<Value>>> {
        self.browser.probe_call_frames(command).await
    }
    async fn next_probe_message(&self) -> ToolResult<spul_protocol::protocol::ProbeMessage> {
        self.browser.next_probe_message().await
    }
    async fn document(&self) -> ToolResult<Option<String>> {
        self.browser.document().await
    }
    async fn next_probe_message_from(
        &self,
    ) -> ToolResult<(Option<String>, spul_protocol::protocol::ProbeMessage)> {
        self.browser.next_probe_message_from().await
    }
    async fn show(&self) -> ToolResult<bool> {
        self.browser.show().await
    }
    fn button_down(&self) -> bool {
        self.browser.button_down()
    }
    fn drags_out_to(&self, to: (f64, f64)) -> bool {
        self.browser.drags_out_to(to)
    }
    async fn language(&self) -> ToolResult<Option<String>> {
        self.browser.language().await
    }
    async fn traverse_history(
        &self,
        step: spul_browser::HistoryStep,
    ) -> ToolResult<spul_browser::Traversed> {
        self.browser.traverse_history(step).await
    }
    async fn perform_input(&self, actions: Value) -> ToolResult<()> {
        self.held(self.browser.perform_input(actions)).await
    }
    async fn file_dialog(&self, within: Duration) -> ToolResult<Option<spul_browser::FileDialog>> {
        self.browser.file_dialog(within).await
    }
    async fn pick_files(
        &self,
        dialog: &spul_browser::FileDialog,
        files: &[std::path::PathBuf],
    ) -> ToolResult<()> {
        self.held(self.browser.pick_files(dialog, files)).await
    }
    async fn capture_frame(&self) -> ToolResult<Vec<u8>> {
        self.browser.capture_frame().await
    }
}

#[cfg(test)]
mod held_input_tests {
    use std::sync::Mutex;

    use spul_browser::BrowserSession;
    use spul_protocol::protocol::ProbeMessage;

    use super::*;

    /// Records the order of holds and inputs.
    #[derive(Default)]
    struct Calls {
        log: Mutex<Vec<String>>,
        /// The input fails.
        fail: bool,
        /// The input waits for a held response: it ends once released.
        waits: bool,
        /// Holding waits for ever (a response still on its way).
        slow_hold: bool,
        resumed: tokio::sync::Notify,
    }

    impl Calls {
        fn push(&self, what: &str) {
            self.log.lock().unwrap().push(what.into());
        }
        fn log(&self) -> Vec<String> {
            self.log.lock().unwrap().clone()
        }
    }

    #[async_trait::async_trait]
    impl Holds for Calls {
        async fn hold_responses(&self, hold: bool) {
            if hold {
                self.push("hold true");
                if self.slow_hold {
                    std::future::pending::<()>().await;
                }
            } else {
                self.resume_responses();
            }
        }
        fn resume_responses(&self) {
            self.push("hold false");
            self.resumed.notify_one();
        }
    }

    #[async_trait::async_trait]
    impl BrowserSession for Calls {
        async fn navigate(&self, _: &str) -> ToolResult<()> {
            self.push("navigate");
            Ok(())
        }
        async fn add_preload_script(&self, _: &str) -> ToolResult<String> {
            Ok(String::new())
        }
        async fn probe_call(&self, _: Value) -> ToolResult<Value> {
            Ok(Value::Null)
        }
        async fn next_probe_message(&self) -> ToolResult<ProbeMessage> {
            std::future::pending().await
        }
        async fn show(&self) -> ToolResult<bool> {
            Ok(false)
        }
        async fn perform_input(&self, _: Value) -> ToolResult<()> {
            self.push("input");
            if self.waits {
                self.resumed.notified().await;
                self.push("input done");
            }
            if self.fail {
                return Err(ToolError::Internal("input failed".into()));
            }
            Ok(())
        }
        async fn capture_frame(&self) -> ToolResult<Vec<u8>> {
            Ok(Vec::new())
        }
    }

    #[tokio::test]
    async fn input_is_dispatched_with_responses_held_and_navigation_is_not() {
        let calls = Calls::default();
        let held = HeldInput {
            browser: &calls,
            gate: Some(&calls),
        };
        held.perform_input(json!([])).await.unwrap();
        held.navigate("http://app.test/").await.unwrap();
        assert_eq!(
            calls.log(),
            ["hold true", "input", "hold false", "navigate"]
        );
    }

    #[tokio::test]
    async fn a_failed_input_still_resumes_responses() {
        let calls = Calls {
            fail: true,
            ..Calls::default()
        };
        let held = HeldInput {
            browser: &calls,
            gate: Some(&calls),
        };
        held.perform_input(json!([])).await.unwrap_err();
        assert_eq!(calls.log(), ["hold true", "input", "hold false"]);
    }

    /// A page that waits for a response in its input handler (a
    /// synchronous request, say) gets it after a while: the hold is bounded.
    #[tokio::test]
    async fn an_input_that_waits_for_a_held_response_gets_it() {
        let calls = Calls {
            waits: true,
            ..Calls::default()
        };
        let held = HeldInput {
            browser: &calls,
            gate: Some(&calls),
        };
        let started = tokio::time::Instant::now();
        held.perform_input(json!([])).await.unwrap();
        assert!(started.elapsed() >= INPUT_HOLD);
        assert_eq!(calls.log()[..3], ["hold true", "input", "hold false"]);
        assert_eq!(calls.log()[3], "input done");
    }

    #[tokio::test]
    async fn a_cancelled_input_resumes_responses() {
        let calls = Calls {
            waits: true,
            ..Calls::default()
        };
        let held = HeldInput {
            browser: &calls,
            gate: Some(&calls),
        };
        let input = held.perform_input(json!([]));
        tokio::select! {
            _ = input => unreachable!("the input waits"),
            _ = tokio::task::yield_now() => {}
        }
        assert_eq!(calls.log(), ["hold true", "input", "hold false"]);
    }

    /// Cancelled while it waits to hold: release is not left paused.
    #[tokio::test]
    async fn an_input_cancelled_before_dispatch_resumes_responses() {
        let calls = Calls {
            slow_hold: true,
            ..Calls::default()
        };
        let held = HeldInput {
            browser: &calls,
            gate: Some(&calls),
        };
        let input = held.perform_input(json!([]));
        tokio::select! {
            _ = input => unreachable!("holding waits"),
            _ = tokio::task::yield_now() => {}
        }
        assert_eq!(calls.log(), ["hold true", "hold false"]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_below_the_root_keeps_its_own_tapes() {
        let t = tempfile::tempdir().unwrap();
        let world = World::default();
        let tape = |mode| tape_file(t.path(), &world, "shop::pays", mode);
        // With no package, and no manifest at the root either.
        assert!(tape(Mode::Replay).unwrap().is_none());
        assert!(tape(Mode::Record).is_err());
        let shop = t.path().join("examples/shop");
        std::fs::create_dir_all(&shop).unwrap();
        std::fs::write(shop.join("package.json"), r#"{"name":"shop"}"#).unwrap();
        std::fs::write(shop.join("pnpm-lock.yaml"), "").unwrap();
        for mode in [Mode::Replay, Mode::Record] {
            let file = tape(mode).unwrap().unwrap();
            assert_eq!(file.name, "examples/shop/tapes/pays.json");
        }
    }
}
