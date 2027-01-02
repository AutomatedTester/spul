//! `contract.check` (`spec/services.md`, "Contracts between services"):
//! whether a service still keeps what the tests' tapes hold it to, without
//! running any of those tests.
//!
//! Each tape that holds an answer of the service's is checked on its own:
//! the service starts alone, in the world of the tape's test and on fresh
//! databases, is sent each request it answered, in order, and has its own
//! calls answered from the same tape. That makes a run of its own, which
//! names no test; the check's run lists them. What is compared is what the
//! service answers (direction receiver) or what it calls to answer (sender).
//!
//! A tape holds only what one service answered another. So an answer that
//! came from state it does not show can differ although the contract is
//! kept: what the test sent the service itself, another service's writes to
//! a database they share, time the test let pass between two requests, or
//! requests that overlapped.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Component, Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Weak,
    },
};

use serde_json::json;
use spul_build::{components::is_root_tape, files};
use spul_daemon::engine::{EngineResult, Session};
use spul_protocol::{
    protocol::{
        Choice, ContractCheckParams, ContractCheckResult, ContractDirection, ContractFinding,
        Error, ErrorKind, ExchangeSide, HttpSendParams, Outcome, SessionClient,
    },
    timeline::{RunOutcome, Stream},
    tool::ToolError,
    world::{
        BodyEncoding, HeaderValue, Tape, TapeEntry, TapeHeaders, TapeRequest, TapesDecl, World,
        REDACTED,
    },
};
use spul_timeline::{Hash, RunOptions, Store, TimelineWriter};
use spul_world::{
    drift,
    redact::{content_type, Redactor},
    services::{check_request, SendError},
    tape,
};

use crate::{
    redact::Redacted,
    slice::{Slices, SPULS_HEADERS},
    world, Wired,
};

fn internal(message: impl Into<String>) -> ToolError {
    ToolError::Internal(message.into())
}

/// A tape that holds answers of the service's, by its path from the root.
struct Held {
    path: String,
    tape: Tape,
}

/// What a check needs of the engine.
struct Check {
    slices: Arc<Slices>,
    store: Store,
    world: Option<World>,
    service: String,
    direction: ContractDirection,
    /// The check's own run.
    run: String,
    options: RunOptions,
    /// Whoever asked, for as long as they wait.
    asked: Weak<()>,
}

pub(crate) async fn check(
    engine: &Wired,
    params: ContractCheckParams,
) -> EngineResult<ContractCheckResult> {
    let service = params.service;
    let declared = world::services(&engine.root)?.services.unwrap_or_default();
    if !declared.contains_key(&service) {
        let mut error = Error::new(
            ErrorKind::NotFound,
            format!("no service is named {service}"),
        );
        let choices = declared.into_keys().map(|value| Choice {
            value,
            detail: None,
        });
        error.data.choices = Some(choices.collect());
        return Err(error);
    }
    let (root, world) = (engine.root.clone(), engine.world.now()?);
    let named = params.tapes.is_some();
    let here = world.clone();
    let find = move || find(&root, here.as_ref(), params.tapes.as_deref());
    let found = tokio::task::spawn_blocking(find)
        .await
        .map_err(|e| internal(format!("looking for tapes: {e}")))??;
    let answered = |held: &Held| held.tape.entries.iter().any(|e| answers(e, &service));
    let (tapes, others): (Vec<Held>, Vec<Held>) = found.into_iter().partition(answered);
    if let (true, Some(held)) = (named, others.first()) {
        let why = format!("the tape {} holds no answer of {service}'s", held.path);
        return Err(Error::new(ErrorKind::InvalidParams, why));
    }
    if tapes.is_empty() {
        let why = format!(
            "no tape holds an answer of {service}'s, so there is no contract to check: record a \
             test whose slice runs {service} and a service that calls it, with \
             spul up --record-tapes"
        );
        return Err(internal(why).into());
    }
    let asked = Arc::new(());
    let check = Check {
        slices: engine.slices.clone(),
        store: engine.store.clone(),
        world,
        service,
        direction: params.direction,
        run: run_id(),
        options: engine.run_options().await,
        asked: Arc::downgrade(&asked),
    };
    // On a task of its own: a caller that goes away leaves no service
    // running with nobody to stop it.
    tokio::spawn(check.all(tapes))
        .await
        .map_err(|e| internal(format!("checking contracts: {e}")))?
}

/// A run id no other daemon on this repository gives.
fn run_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let at = at.map_or(0, |d| d.as_nanos() as u64);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("contract-{at:x}p{:x}-{n}", std::process::id())
}

fn answers(entry: &TapeEntry, service: &str) -> bool {
    let provenance = entry.provenance.as_ref();
    provenance.is_some_and(|p| p.service == service)
}

/// The tapes at `paths`, or else every tape: the files of each npm
/// package's tapes directory, and those of components at the root.
fn find(root: &Path, world: Option<&World>, paths: Option<&[String]>) -> EngineResult<Vec<Held>> {
    let mut found = BTreeSet::new();
    if let Some(paths) = paths {
        for path in paths {
            let within = Path::new(path).components();
            let mut within = within.filter(|c| *c != Component::CurDir).peekable();
            let inside = within.peek().is_some();
            if !inside || within.any(|c| !matches!(c, Component::Normal(_))) {
                return Err(Error::new(
                    ErrorKind::InvalidParams,
                    format!("a tape is named by its path from the repository root, not {path:?}"),
                ));
            }
            if !root.join(path).is_file() {
                let why = format!("no tape at {path}");
                return Err(Error::new(ErrorKind::NotFound, why));
            }
            found.insert(root.join(path));
        }
    } else {
        let dir = |tapes: Option<&TapesDecl>| tapes.and_then(|t| t.dir.clone());
        let overrides = world.iter().flat_map(|w| w.overrides.iter().flatten());
        let overridden = overrides.filter_map(|o| dir(o.tapes.as_ref()));
        let most = dir(world.and_then(|w| w.tapes.as_ref()));
        let most = most.unwrap_or_else(|| "tapes".into());
        let dirs: BTreeSet<String> = overridden.chain([most]).collect();
        let in_dir = |dir: PathBuf| {
            let files = std::fs::read_dir(dir).into_iter().flatten();
            files.flatten().map(|f| f.path())
        };
        for manifest in files::walk_code(root)? {
            let Some(package) = manifest
                .parent()
                .filter(|_| manifest.ends_with("package.json"))
            else {
                continue;
            };
            for dir in &dirs {
                let tapes = in_dir(package.join(dir));
                found.extend(tapes.filter(|f| f.extension().is_some_and(|e| e == "json")));
            }
        }
        for dir in &dirs {
            found.extend(in_dir(root.join(dir)).filter(|f| is_root_tape(f)));
        }
    }
    let read = |path: PathBuf| {
        let tape = tape::read(&path).map_err(ToolError::from)?;
        let name = path.strip_prefix(root).unwrap_or(&path);
        // `./` and `\` are ways of writing the same path.
        let name = name.components().map(|c| c.as_os_str().to_string_lossy());
        let path = name.collect::<Vec<_>>().join("/");
        Ok(tape.map(|tape| Held { path, tape }))
    };
    found
        .into_iter()
        .filter_map(|p| read(p).transpose())
        .collect()
}

/// How the check of one tape went: how many exchanges were compared, and
/// those that broke their contract.
#[derive(Default)]
struct Checked {
    exchanges: u64,
    findings: Vec<ContractFinding>,
}

impl Check {
    async fn all(self, tapes: Vec<Held>) -> EngineResult<ContractCheckResult> {
        // Services have fixed ports, so one check at a time; and the engine
        // waits for it as it shuts down.
        let _turn = self.slices.checking.lock().await;
        let writer = Redacted::new(
            self.store.create_run(&self.run, self.options())?,
            Redactor::of(self.world.as_ref()),
        );
        let mut all = Checked::default();
        let mut failed: Option<Error> = None;
        for (n, held) in tapes.iter().enumerate() {
            if self.asked.strong_count() == 0 {
                let why = "its caller went away before every tape was checked";
                failed.get_or_insert(internal(why).into());
                break;
            }
            let run = format!("{}-{}", self.run, n + 1);
            let checked = self.one(&run, held).await;
            let nothing = "it made no call that the tape answers";
            let (outcome, reason) = match &checked {
                Err(e) => (Outcome::ToolError, Some(e.message.clone())),
                Ok(checked) => match checked.findings.first() {
                    Some(first) => (Outcome::Fail, Some(first.line.clone())),
                    None => (
                        Outcome::Pass,
                        (checked.exchanges == 0).then(|| nothing.to_owned()),
                    ),
                },
            };
            let mut item = json!({"item": held.path, "outcome": outcome, "reason": reason});
            // One that could not even start has none.
            if self.store.run_info(&run).is_ok() {
                item["run"] = json!(run);
            }
            writer.append(Stream::Log, None, item)?;
            match checked {
                Ok(checked) => {
                    all.exchanges += checked.exchanges;
                    all.findings.extend(checked.findings);
                }
                // The other tapes can still say what broke.
                Err(mut e) => {
                    e.message = format!("{}: {}", held.path, e.message);
                    failed.get_or_insert(e);
                }
            }
        }
        if all.exchanges == 0 && all.findings.is_empty() {
            let why = format!(
                "{} made no call that a tape answers, so there is nothing to compare",
                self.service
            );
            failed.get_or_insert(internal(why).into());
        }
        let outcome = match (all.findings.is_empty(), &failed) {
            (false, _) => (Outcome::Fail, RunOutcome::Fail),
            (true, Some(_)) => (Outcome::ToolError, RunOutcome::ToolError),
            (true, None) => (Outcome::Pass, RunOutcome::Pass),
        };
        writer.finish(outcome.1)?;
        match failed {
            Some(e) if all.findings.is_empty() => Err(e),
            _ => Ok(ContractCheckResult {
                outcome: outcome.0,
                run: self.run,
                checked: all.exchanges,
                findings: all.findings,
                bytes: 0,
                handles: None,
            }),
        }
    }

    fn options(&self) -> RunOptions {
        RunOptions {
            started_at: self.options.started_at.clone(),
            commit: self.options.commit.clone(),
            changed_from: self.options.changed_from.clone(),
            ..RunOptions::default()
        }
    }

    async fn one(&self, run: &str, held: &Held) -> EngineResult<Checked> {
        let session = Session {
            id: run.to_owned(),
            run: run.to_owned(),
            test: None,
            client: SessionClient::None,
            capabilities: Vec::new(),
            fork: None,
            dep_hash: None,
        };
        let world = world::for_session(self.world.as_ref(), Some(&held.tape.test));
        let fill = world.as_ref().and_then(|w| w.redact.as_ref());
        let fill = fill.and_then(|r| r.fill.clone()).unwrap_or_default();
        let tape = (&held.tape, &*held.path);
        self.slices
            .start_alone(
                &self.store,
                &session,
                self.options(),
                &self.service,
                tape,
                world,
            )
            .await?;
        let checked = self.replay(&session, held, &fill).await;
        match &checked {
            Ok(checked) if checked.findings.is_empty() => {}
            Ok(_) => self.slices.failed(&session),
            Err(e) => self.slices.tool_error(&session, &e.message),
        }
        self.slices.end(&session).await?;
        let checked = checked?;
        let ended = self.store.run_info(run)?.outcome;
        if checked.findings.is_empty() && ended != RunOutcome::Pass {
            let why = format!(
                "{} kept its contract, but its run {run} did not pass: see its log",
                self.service
            );
            return Err(internal(why).into());
        }
        Ok(checked)
    }

    /// Sends the service each request it answered, and compares its answer
    /// or, for a sender, the calls it makes.
    async fn replay(
        &self,
        session: &Session,
        held: &Held,
        fill: &BTreeMap<String, String>,
    ) -> EngineResult<Checked> {
        let mut checked = Checked::default();
        let entries = || held.tape.entries.iter().enumerate();
        let asked = entries().filter(|(_, e)| answers(e, &self.service));
        if self.direction == ContractDirection::Sender {
            let first = asked.clone().next().map_or(0, |(at, _)| at);
            if !self.calls(session, held, first, "as it starts", &mut checked)? {
                return Ok(checked);
            }
        }
        for (at, entry) in asked {
            let request = &entry.request;
            let path = path_of(&request.url);
            let body = decoded(request.body.as_deref(), request.encoding)?;
            let sent = HttpSendParams {
                session: session.id.clone(),
                service: self.service.clone(),
                method: request.method.clone(),
                path: path.to_owned(),
                headers: recorded_headers(request),
                body: None,
                text: request.body.clone().filter(|_| request.encoding.is_none()),
                max_bytes: None,
            };
            let headers = headers(request, fill, |var| std::env::var(var).ok())?;
            let answer = self.slices.exchange(session, sent, headers, body).await?;
            if self.direction == ContractDirection::Sender {
                let asked = format!("{} {path}", request.method);
                if !self.calls(session, held, at, &asked, &mut checked)? {
                    break;
                }
                if matches!(answer, Some(Ok(_))) {
                    continue;
                }
                if checked.findings.is_empty() {
                    let why = format!(
                        "{} did not answer {asked}, so its calls from there on cannot be checked",
                        self.service
                    );
                    return Err(internal(why).into());
                }
                break;
            }
            if let Some(call) = self.slices.refused(session)? {
                let why = format!(
                    "the tape has no answer for the service's own call {call}: record the test \
                     again"
                );
                return Err(internal(why).into());
            }
            checked.exchanges += 1;
            let (broken, now) = match answer {
                Some(Ok(answer)) => {
                    let now = answer.taped();
                    let broken = drift::broken(&entry.response, &now);
                    (broken.map(|change| change.to_string()), Some(now))
                }
                Some(Err(SendError::Service(why))) => (Some(format!("no answer: {why}")), None),
                Some(Err(e)) => return Err(internal(e.to_string()).into()),
                None => (Some("no answer while Spul waited".into()), None),
            };
            let hangs = now.is_none();
            if let Some(broken) = broken {
                let answered = Redactor::of(self.world.as_ref());
                checked.findings.push(ContractFinding {
                    tape: held.path.clone(),
                    entry: at as u64,
                    side: ExchangeSide::Response,
                    line: format!("{} {path}: {broken}", request.method),
                    recorded: self.kept(
                        &answered,
                        &entry.response.body,
                        entry.response.encoding,
                        &entry.response.headers,
                    )?,
                    actual: match &now {
                        Some(now) => self.kept(&answered, &now.body, now.encoding, &now.headers)?,
                        None => None,
                    },
                });
            }
            if hangs {
                // What it goes on with, or whether it runs at all, is not
                // what the next request was answered by.
                break;
            }
        }
        Ok(checked)
    }

    /// Compares the calls the service made since the last time, the ones
    /// `checked` does not count yet, with the entries that answered them.
    /// `asked` is the request at `at` that it was sent, or says that it
    /// starts. `false` when it made one the tape does not answer: it goes on
    /// as no recording did.
    fn calls(
        &self,
        session: &Session,
        held: &Held,
        at: usize,
        asked: &str,
        checked: &mut Checked,
    ) -> EngineResult<bool> {
        let made = self
            .slices
            .asked_of_tape(session, checked.exchanges as usize)?;
        for (entry, now) in made {
            checked.exchanges += 1;
            let recorded = &held.tape.entries[entry].request;
            let Some(broken) = drift::broken_request(recorded, &now) else {
                continue;
            };
            // The tape does not say who called, and calls can come in another
            // order than they did, or without one that came before.
            let like = held.tape.entries.iter().map(|e| &e.request);
            let mut like = like.filter(|r| r.method == recorded.method && r.url == recorded.url);
            if !like.any(|r| drift::shows(r, &now)) {
                let sent = Redactor::of_sent(self.world.as_ref());
                checked.findings.push(ContractFinding {
                    tape: held.path.clone(),
                    entry: entry as u64,
                    side: ExchangeSide::Request,
                    line: format!("{} {}: {broken}", now.method, now.url),
                    recorded: self.kept(
                        &sent,
                        &recorded.body,
                        recorded.encoding,
                        &recorded.headers,
                    )?,
                    actual: self.kept(&sent, &now.body, now.encoding, &now.headers)?,
                });
            }
        }
        let refused = self.slices.refused(session)?;
        if let Some(call) = &refused {
            let world = world::for_session(self.world.as_ref(), Some(&held.tape.test));
            if world.is_some_and(|w| w.faults.is_some_and(|f| !f.is_empty())) {
                let why = format!(
                    "the tape has no answer for the service's own call {call}, which can be for \
                     the faults its test declares: a call with a fault is not recorded"
                );
                return Err(internal(why).into());
            }
            checked.findings.push(ContractFinding {
                tape: held.path.clone(),
                entry: at as u64,
                side: ExchangeSide::Request,
                line: format!("{asked}: it calls {call}, which the tape has no answer left for"),
                recorded: None,
                actual: None,
            });
        }
        Ok(refused.is_none())
    }

    /// Keeps a body as a blob, without what `redactor` hides, unless it is
    /// empty.
    fn kept(
        &self,
        redactor: &Redactor,
        body: &Option<String>,
        encoding: Option<BodyEncoding>,
        headers: &Option<TapeHeaders>,
    ) -> EngineResult<Option<String>> {
        let body = decoded(body.as_deref(), encoding)?;
        if body.is_empty() {
            return Ok(None);
        }
        let body = redactor.body(&body, content_type(headers));
        let Hash(hash) = self.store.blobs().put(&body)?;
        Ok(Some(hash))
    }
}

/// The path and query of a taped URL, `http://<service>/...`.
fn path_of(url: &str) -> &str {
    let after = url.split_once("://").map_or(url, |(_, rest)| rest);
    after.find('/').map_or("/", |at| &after[at..])
}

fn decoded(body: Option<&str>, encoding: Option<BodyEncoding>) -> EngineResult<Vec<u8>> {
    tape::body(body, encoding).map_err(|e| internal(e).into())
}

/// Every value of the taped request's headers but those Spul sets.
fn taped_headers(request: &TapeRequest) -> impl Iterator<Item = (&String, &String)> {
    let headers = request.headers.iter().flatten();
    headers
        .filter(|(name, _)| !SPULS_HEADERS.iter().any(|p| name.eq_ignore_ascii_case(p)))
        .flat_map(|(name, value)| {
            let values = match value {
                HeaderValue::One(value) => std::slice::from_ref(value),
                HeaderValue::Many(values) => values,
            };
            values.iter().map(move |value| (name, value))
        })
}

/// The headers as the run records them: a redacted one stays redacted.
fn recorded_headers(request: &TapeRequest) -> Option<BTreeMap<String, String>> {
    let mut all: BTreeMap<String, String> = BTreeMap::new();
    for (name, value) in taped_headers(request) {
        let joined = all.entry(name.clone());
        joined
            .and_modify(|all| *all = format!("{all}, {value}"))
            .or_insert_with(|| value.clone());
    }
    (!all.is_empty()).then_some(all)
}

/// The headers to send. One that is redacted has the value of the variable
/// `fill` names for it, which `var` reads, or is left out when it names none.
fn headers(
    request: &TapeRequest,
    fill: &BTreeMap<String, String>,
    var: impl Fn(&str) -> Option<String>,
) -> EngineResult<Vec<(String, String)>> {
    let mut out = Vec::new();
    for (name, value) in taped_headers(request) {
        if value != REDACTED {
            out.push((name.clone(), value.clone()));
            continue;
        }
        let named = fill.iter().find(|(n, _)| n.eq_ignore_ascii_case(name));
        let Some((_, variable)) = named else {
            continue;
        };
        let unfit = |why: &str| {
            internal(format!(
                "the header {name} is redacted on the tape, and {variable}, which [world].redact \
                 fills it from, {why}"
            ))
        };
        let value = var(variable).ok_or_else(|| unfit("is not set"))?;
        let filled = [(name.clone(), value)];
        // Said here, as what says it later would quote the value.
        check_request("GET", "/", &filled)
            .map_err(|_| unfit("holds a value no header can carry, such as a newline"))?;
        out.extend(filled);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_redacted_header_is_filled_or_left_out() {
        let one = |v: &str| HeaderValue::One(v.into());
        let request = TapeRequest {
            method: "GET".into(),
            url: "http://pricing/quote?n=1".into(),
            headers: Some(BTreeMap::from([
                (
                    "accept".into(),
                    HeaderValue::Many(vec!["a".into(), "b".into()]),
                ),
                ("authorization".into(), one(REDACTED)),
                ("cookie".into(), one(REDACTED)),
                ("traceparent".into(), one("00-1-2-01")),
            ])),
            body: None,
            encoding: None,
        };
        let fill = BTreeMap::from([("Authorization".to_owned(), "TOKEN".to_owned())]);
        let pair = |n: &str, v: &str| (n.to_owned(), v.to_owned());
        assert_eq!(
            headers(&request, &fill, |name| Some(format!("${name}"))).unwrap(),
            [
                pair("accept", "a"),
                pair("accept", "b"),
                pair("authorization", "$TOKEN"),
            ]
        );
        let unset = headers(&request, &fill, |_| None).unwrap_err();
        assert!(unset.message.contains("TOKEN"), "{unset:?}");
        let unfit = headers(&request, &fill, |_| Some("s3cret\n".into())).unwrap_err();
        assert!(unfit.message.contains("TOKEN"), "{unfit:?}");
        assert!(!format!("{unfit:?}").contains("s3cret"), "{unfit:?}");
        // The run never holds what filled it.
        let recorded = recorded_headers(&request).unwrap();
        assert_eq!(recorded["authorization"], REDACTED);
        assert_eq!(recorded["accept"], "a, b");
        assert_eq!(path_of(&request.url), "/quote?n=1");
        assert_eq!(path_of("http://pricing"), "/");
    }
}
