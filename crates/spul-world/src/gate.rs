//! Which part of a gated world answers a request (spec/world.md,
//! "Answering a request"): a fixture, then a pass-through host, then the
//! test's tape, and otherwise nothing, so the request is refused.

use std::{
    borrow::Cow,
    path::{Path, PathBuf},
};

use spul_protocol::world::{
    Fixture, FixtureResponse, NetworkMode, RequestMatch, Tape, TapeRequest, World,
};

use crate::{
    addresses::Addresses, built, glob, host::HostPattern, redact::Redactor, requests::Rules,
    WorldError,
};

/// Whether the test replays its tape or records a new one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Answer from fixtures, pass-through hosts and the tape; refuse the rest.
    Replay,
    /// Answer from fixtures and pass-through hosts; send the rest to the
    /// real network and write it to the tape.
    Record,
}

/// What answers one request.
#[derive(Debug, Clone, PartialEq)]
pub enum Decision {
    /// The fixture of this name. One that serves a directory is given as a
    /// fixture that answers with the file, and the content type, it has for
    /// this request.
    Fixture { name: String, fixture: Box<Fixture> },
    /// The real network, because the pattern `host` names its host. Never
    /// taped.
    PassThrough { host: String },
    /// The tape's entry at this index. `differs` says how the request is not
    /// the taped one, when the two were compared.
    Tape {
        entry: usize,
        differs: Option<String>,
    },
    /// The real network, and the exchange goes on the tape (record mode).
    Record,
    /// Nothing declared answers it: the test fails with its name.
    Refused,
    /// The world is open (`network = "open"`): the real network answers,
    /// as with no `[world]` table, and nothing is taped.
    Open,
}

/// One test's gate: its world's fixtures, pass-through hosts and polls,
/// and in replay its tape, with the entries already used.
#[derive(Debug, Clone)]
pub struct Gate {
    mode: Mode,
    open: bool,
    fixtures: Vec<(String, Fixture)>,
    pass_through: Vec<HostPattern>,
    polls: Vec<RequestMatch>,
    tape: Vec<TapeRequest>,
    used: Vec<bool>,
    rules: Rules,
    /// What the tape has without its secrets.
    redactor: Redactor,
    /// The app's origin, once the session has opened it.
    app: Option<String>,
    /// The directory of `spul.toml`, which a fixture's `dir` is relative to.
    root: PathBuf,
}

/// Whether what a fixture answers with is a file of the directory it serves.
type FromDirectory = bool;

impl Gate {
    /// The gate for a test whose world (after overrides) is `world`. In
    /// replay, `tape` is the test's tape, or `None` when it has none.
    pub fn new(world: &World, mode: Mode, tape: Option<&Tape>) -> Result<Self, WorldError> {
        let pass_through = world
            .pass_through
            .iter()
            .flatten()
            .map(|h| HostPattern::parse(h))
            .collect::<Result<_, _>>()?;
        let redactor = Redactor::of(Some(world));
        let mut tape: Vec<_> = match (mode, tape) {
            (Mode::Replay, Some(t)) => t.entries.iter().map(|e| e.request.clone()).collect(),
            _ => Vec::new(),
        };
        // One taped before the world redacted anything still answers.
        for request in &mut tape {
            request.url = redactor.urls(&request.url).into_owned();
        }
        Ok(Self {
            mode,
            open: world.network == Some(NetworkMode::Open),
            fixtures: world
                .fixtures
                .iter()
                .flatten()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            pass_through,
            polls: world.polls.clone().unwrap_or_default(),
            used: vec![false; tape.len()],
            tape,
            rules: Rules::of(world),
            redactor,
            app: None,
            root: PathBuf::new(),
        })
    }

    /// The same gate, for the world of the `spul.toml` in `root`.
    pub fn in_repository(mut self, root: &Path) -> Self {
        self.root = root.to_owned();
        self
    }

    /// The same gate, for a session whose services are at `addresses`, which a
    /// tape has names for.
    pub fn naming(mut self, addresses: &Addresses) -> Self {
        self.redactor = self.redactor.naming(addresses);
        self.rules = self.rules.naming(addresses);
        self
    }

    /// The app's origin, as the tape is asked for it.
    fn app(&self) -> Option<Cow<'_, str>> {
        self.app.as_deref().map(|app| self.redactor.urls(app))
    }

    /// Sets the app's origin, from the URL the session opens the app at:
    /// tape entries under `{app}` answer requests to it.
    pub fn set_app_origin(&mut self, origin: &str) {
        self.app = Some(origin.to_owned());
    }

    /// Adds a fixture, or replaces the one of the same name: it answers
    /// the requests decided after this, as any of the world's fixtures
    /// does.
    pub fn add_fixture(&mut self, name: String, fixture: Fixture) {
        match self.fixtures.iter_mut().find(|(n, _)| *n == name) {
            Some(slot) => slot.1 = fixture,
            None => self.fixtures.push((name, fixture)),
        }
    }

    /// The app's origin, once set.
    pub fn app_origin(&self) -> Option<&str> {
        self.app.as_deref()
    }

    /// Whether the world is open (`network = "open"`): nothing is taped.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Decides what answers a request, and in replay marks the tape entry
    /// it uses as used. The request loads no page, and is not compared with
    /// the taped one.
    pub fn decide(&mut self, method: &str, url: &str) -> Result<Decision, WorldError> {
        self.decide_sent(method, url, false, None)
    }

    /// The same for a request of which more is known. `loads_page` says
    /// whether it is a navigation, of the tab or of a frame. `sent` is what
    /// a tape would keep of it: the first unused entry with the same body
    /// answers it, before one that only has its method and URL.
    pub fn decide_sent(
        &mut self,
        method: &str,
        url: &str,
        loads_page: bool,
        sent: Option<&TapeRequest>,
    ) -> Result<Decision, WorldError> {
        if let Some(decision) = self.before_tape(method, url, loads_page)? {
            return Ok(decision);
        }
        // 3. The tape.
        let mut like = self.like(method, url);
        let Some(first) = like.next() else {
            // 4. Nothing declared answers it.
            return Ok(Decision::Refused);
        };
        let app = self.app();
        let differs = |at: usize| self.rules.differs(&self.tape[at], sent?, app.as_deref());
        let (entry, differs) = match differs(first) {
            None => (first, None),
            how => match like.find(|at| differs(*at).is_none()) {
                Some(same) => (same, None),
                None => (first, how),
            },
        };
        drop((like, app));
        self.used[entry] = true;
        Ok(Decision::Tape { entry, differs })
    }

    /// The same for the browser's own request for a page's icon. The tape
    /// does not answer that: it would use up an entry of the page's.
    pub fn decide_icon(&self, method: &str, url: &str) -> Result<Decision, WorldError> {
        let decision = self.before_tape(method, url, false)?;
        Ok(decision.unwrap_or(Decision::Refused))
    }

    /// Whether the tape answers a request, so that its body matters.
    pub fn asks_tape(&self, method: &str, url: &str, loads_page: bool) -> bool {
        matches!(self.before_tape(method, url, loads_page), Ok(None))
            && self.like(method, url).next().is_some()
    }

    /// The same gate for the calls services make to one another, which a
    /// directory never answers.
    pub fn between_services(mut self) -> Self {
        self.fixtures.retain(|(_, f)| f.response.dir.is_none());
        self
    }

    /// Whether a request is for a fixture that serves a directory, which
    /// stands in front of everything else on its origin, the services of a
    /// slice included. It is too when the fixture cannot answer it, its
    /// directory being gone or another fixture fitting as well.
    pub fn serves_file(&self, method: &str, url: &str, loads_page: bool) -> bool {
        !self.open
            && match self.fixture(method, url, loads_page) {
                Ok(found) => found.is_some_and(|(_, _, from_directory)| from_directory),
                Err(WorldError::FixtureTie { fixtures, .. }) => {
                    let mut all = self.fixtures.iter();
                    all.any(|(n, f)| f.response.dir.is_some() && fixtures.contains(n))
                }
                Err(e) => matches!(e, WorldError::NoDirectory { .. }),
            }
    }

    /// The unused tape entries with this method and URL, in order. An entry
    /// names the app as `{app}`; one taped before the app was opened, or
    /// before tapes wrote `{app}`, names it as it was.
    fn like<'a>(&'a self, method: &'a str, url: &'a str) -> impl Iterator<Item = usize> + 'a {
        let url = self.redactor.urls(url);
        let taped = crate::tape::to_taped(&url, self.app().as_deref());
        let entries = self.tape.iter().enumerate();
        entries
            .filter(move |(i, r)| {
                !self.used[*i]
                    && r.method.eq_ignore_ascii_case(method)
                    && (r.url == taped || r.url == url)
            })
            .map(|(i, _)| i)
    }

    /// What answers a request before the tape is asked, if anything does.
    fn before_tape(
        &self,
        method: &str,
        url: &str,
        loads_page: bool,
    ) -> Result<Option<Decision>, WorldError> {
        if self.open {
            return Ok(Some(Decision::Open));
        }
        // 1. A fixture.
        if let Some((name, fixture, _)) = self.fixture(method, url, loads_page)? {
            let fixture = Box::new(fixture);
            return Ok(Some(Decision::Fixture { name, fixture }));
        }
        // 2. A pass-through host.
        if let Some(h) = self.pass_through.iter().find(|h| h.matches(url)) {
            return Ok(Some(Decision::PassThrough {
                host: h.text.clone(),
            }));
        }
        Ok((self.mode == Mode::Record).then_some(Decision::Record))
    }

    /// The most specific fixture that fits and can answer; a tie is the
    /// author's to fix.
    fn fixture(
        &self,
        method: &str,
        url: &str,
        loads_page: bool,
    ) -> Result<Option<(String, Fixture, FromDirectory)>, WorldError> {
        let fitting = self.fixtures.iter();
        let mut fitting: Vec<_> = fitting
            .filter(|(_, f)| fits(&f.matches, method, url))
            .map(|(name, f)| (glob::specificity(&f.matches.url), name, f))
            .collect();
        fitting.sort_by_key(|(score, ..)| std::cmp::Reverse(*score));
        for equals in fitting.chunk_by(|a, b| a.0 == b.0) {
            let mut answers = Vec::new();
            for (_, name, fixture) in equals {
                answers.extend(self.answer(name, fixture, (method, url), loads_page)?);
            }
            if answers.len() > 1 {
                return Err(WorldError::FixtureTie {
                    fixtures: answers.into_iter().map(|(name, ..)| name).collect(),
                    method: method.to_owned(),
                    url: url.to_owned(),
                });
            }
            if let Some(answer) = answers.pop() {
                return Ok(Some(answer));
            }
        }
        Ok(None)
    }

    /// What a fixture whose `match` fits answers with. `None` when it serves
    /// a directory that has nothing for the request.
    fn answer(
        &self,
        name: &str,
        fixture: &Fixture,
        asked: (&str, &str),
        loads_page: bool,
    ) -> Result<Option<(String, Fixture, FromDirectory)>, WorldError> {
        let mut fixture = fixture.clone();
        let response = &mut fixture.response;
        // One whose fields do not go together says so when it answers.
        let dir = response
            .dir
            .clone()
            .filter(|_| response.problem().is_none());
        let Some(dir) = dir else {
            return Ok(Some((name.to_owned(), fixture, false)));
        };
        let file = built::file(&self.root, &dir, response, asked, loads_page);
        let missing = |_| WorldError::NoDirectory {
            fixture: name.to_owned(),
            dir: dir.clone(),
        };
        let Some(file) = file.map_err(missing)? else {
            return Ok(None);
        };
        let headers = response.headers.get_or_insert_with(Default::default);
        if !headers
            .keys()
            .any(|k| k.eq_ignore_ascii_case("content-type"))
        {
            let kind = built::content_type(&file).to_owned();
            headers.insert("content-type".into(), kind);
        }
        fixture.response = FixtureResponse {
            headers: response.headers.take(),
            file: Some(file),
            ..Default::default()
        };
        Ok(Some((name.to_owned(), fixture, true)))
    }

    /// Whether a request is a declared poll: periodic work that settling
    /// does not wait for.
    pub fn is_poll(&self, method: &str, url: &str) -> bool {
        self.polls.iter().any(|m| fits(m, method, url))
    }
}

/// Whether a request fits a `match`: the method without regard to case,
/// when given, and the URL glob over the whole URL.
pub fn fits(m: &RequestMatch, method: &str, url: &str) -> bool {
    m.method
        .as_deref()
        .map_or(true, |want| want.eq_ignore_ascii_case(method))
        && glob::matches(&m.url, url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use spul_protocol::world::{TapeEntry, TapeRequest, TapeResponse};
    use std::collections::BTreeMap;

    fn fixture(method: Option<&str>, url: &str) -> Fixture {
        Fixture {
            matches: RequestMatch {
                method: method.map(Into::into),
                url: url.into(),
            },
            response: FixtureResponse::default(),
        }
    }

    fn world() -> World {
        World {
            fixtures: Some(BTreeMap::from([
                (
                    "index".into(),
                    fixture(Some("get"), "http://127.0.0.1:*/timelines/index.json"),
                ),
                ("any-local".into(), fixture(None, "http://127.0.0.1:*")),
                ("blobs".into(), fixture(None, "http://127.0.0.1:*/blobs/*")),
            ])),
            pass_through: Some(vec!["fonts.test".into(), "*.cdn.test".into()]),
            polls: Some(vec![RequestMatch {
                method: Some("GET".into()),
                url: "http://127.0.0.1:*/timelines/*/events.json?from=*".into(),
            }]),
            ..Default::default()
        }
    }

    fn entry(method: &str, url: &str) -> TapeEntry {
        TapeEntry {
            request: TapeRequest {
                method: method.into(),
                url: url.into(),
                headers: None,
                body: None,
                encoding: None,
            },
            response: TapeResponse {
                status: 200,
                headers: None,
                body: None,
                encoding: None,
            },
            provenance: None,
        }
    }

    fn tape(entries: Vec<TapeEntry>) -> Tape {
        Tape {
            version: 1,
            test: "t".into(),
            recorded_at: "2026-12-20T15:00:00Z".into(),
            entries,
        }
    }

    fn taped(entry: usize) -> Decision {
        Decision::Tape {
            entry,
            differs: None,
        }
    }

    fn fixture_name(d: Decision) -> String {
        match d {
            Decision::Fixture { name, .. } => name,
            other => panic!("expected a fixture, got {other:?}"),
        }
    }

    #[test]
    fn the_most_specific_fixture_wins() {
        let mut gate = Gate::new(&world(), Mode::Replay, None).unwrap();
        let d = gate.decide("GET", "http://127.0.0.1:7778/timelines/index.json");
        assert_eq!(fixture_name(d.unwrap()), "index");
        let d = gate.decide("GET", "http://127.0.0.1:7778/blobs/sha256:ab");
        assert_eq!(fixture_name(d.unwrap()), "blobs");
        let d = gate.decide("POST", "http://127.0.0.1:7778/timelines/index.json");
        assert_eq!(fixture_name(d.unwrap()), "any-local");
    }

    #[test]
    fn methods_compare_without_regard_to_case() {
        let mut gate = Gate::new(&world(), Mode::Replay, None).unwrap();
        let d = gate.decide("Get", "http://127.0.0.1:1/timelines/index.json");
        assert_eq!(fixture_name(d.unwrap()), "index");
    }

    #[test]
    fn the_entry_with_the_same_body_answers_before_an_earlier_one() {
        let sent = |body: &str| TapeRequest {
            body: Some(body.into()),
            ..entry("PUT", "https://a.test/item").request
        };
        let taped = ["{\"n\":1}", "{\"n\":2}", "{\"n\":2}"].map(|body| TapeEntry {
            request: sent(body),
            ..entry("PUT", "https://a.test/item")
        });
        let tape = tape(taped.into());
        let mut gate = Gate::new(&World::default(), Mode::Replay, Some(&tape)).unwrap();
        let url = "https://a.test/item";
        assert!(!gate.asks_tape("GET", url, false));
        let mut next = |body: &str| {
            assert!(gate.asks_tape("PUT", url, false));
            gate.decide_sent("PUT", url, false, Some(&sent(body)))
                .unwrap()
        };
        let differs = Some("$.n is 3, was 1".to_owned());
        assert_eq!(next("{\"n\":2}"), self::taped(1));
        assert_eq!(next("{\"n\":3}"), Decision::Tape { entry: 0, differs });
        assert_eq!(next("{\"n\":2}"), self::taped(2));
        assert!(!gate.asks_tape("PUT", url, false));
    }

    #[test]
    fn an_equal_tie_is_a_tool_error() {
        let mut w = world();
        let fixtures = w.fixtures.as_mut().unwrap();
        fixtures.insert("x".into(), fixture(None, "https://a.test/*/b"));
        fixtures.insert("y".into(), fixture(None, "https://a.test/a/*"));
        let mut gate = Gate::new(&w, Mode::Replay, None).unwrap();
        assert_eq!(
            gate.decide("GET", "https://a.test/a/b"),
            Err(WorldError::FixtureTie {
                fixtures: vec!["x".into(), "y".into()],
                method: "GET".into(),
                url: "https://a.test/a/b".into(),
            })
        );
    }

    #[test]
    fn a_fixture_beats_a_pass_through_host_which_beats_the_tape() {
        let mut w = world();
        w.fixtures
            .as_mut()
            .unwrap()
            .insert("font".into(), fixture(None, "https://fonts.test/a.woff2"));
        let t = tape(vec![entry("GET", "https://fonts.test/b.woff2")]);
        let mut gate = Gate::new(&w, Mode::Replay, Some(&t)).unwrap();
        assert_eq!(
            fixture_name(gate.decide("GET", "https://fonts.test/a.woff2").unwrap()),
            "font"
        );
        assert_eq!(
            gate.decide("GET", "https://fonts.test/b.woff2"),
            Ok(Decision::PassThrough {
                host: "fonts.test".into()
            })
        );
        assert_eq!(
            gate.decide("GET", "https://img.cdn.test/x.png"),
            Ok(Decision::PassThrough {
                host: "*.cdn.test".into()
            })
        );
    }

    #[test]
    fn the_tape_answers_in_order_and_each_entry_once() {
        let t = tape(vec![
            entry("GET", "https://api.test/runs"),
            entry("POST", "https://api.test/runs"),
            entry("GET", "https://api.test/runs"),
        ]);
        let mut gate = Gate::new(&world(), Mode::Replay, Some(&t)).unwrap();
        let mut next = |m: &str| gate.decide(m, "https://api.test/runs").unwrap();
        assert_eq!(next("GET"), taped(0));
        assert_eq!(next("GET"), taped(2));
        assert_eq!(next("GET"), Decision::Refused);
        assert_eq!(next("post"), taped(1));
        assert_eq!(next("POST"), Decision::Refused);
    }

    #[test]
    fn the_tape_answers_the_apps_origin_whatever_its_port() {
        let t = tape(vec![
            entry("GET", "{app}/api"),
            entry("GET", "https://api.test/runs"),
        ]);
        let mut gate = Gate::new(&world(), Mode::Replay, Some(&t)).unwrap();
        // Before the app is opened, `{app}` stands for nothing.
        assert_eq!(
            gate.decide("GET", "http://app.test:5/api"),
            Ok(Decision::Refused)
        );
        gate.set_app_origin("http://app.test:5");
        assert_eq!(gate.decide("GET", "http://app.test:5/api"), Ok(taped(0)));
        assert_eq!(gate.decide("GET", "https://api.test/runs"), Ok(taped(1)));
        // An entry taped with the app's URL as it was still answers it.
        let t = tape(vec![entry("GET", "http://app.test:5/old")]);
        let mut gate = Gate::new(&world(), Mode::Replay, Some(&t)).unwrap();
        gate.set_app_origin("http://app.test:5");
        assert_eq!(gate.decide("GET", "http://app.test:5/old"), Ok(taped(0)));
    }

    #[test]
    fn without_a_tape_an_undeclared_request_is_refused() {
        let mut gate = Gate::new(&world(), Mode::Replay, None).unwrap();
        assert_eq!(
            gate.decide("GET", "https://api.test/runs"),
            Ok(Decision::Refused)
        );
        assert_eq!(
            gate.decide("GET", "data:text/plain,hi"),
            Ok(Decision::Refused)
        );
    }

    #[test]
    fn record_mode_sends_what_no_fixture_or_host_answers_to_the_tape() {
        let t = tape(vec![entry("GET", "https://api.test/runs")]);
        let mut gate = Gate::new(&world(), Mode::Record, Some(&t)).unwrap();
        assert_eq!(
            gate.decide("GET", "https://api.test/runs"),
            Ok(Decision::Record)
        );
        assert_eq!(
            gate.decide("GET", "https://fonts.test/a"),
            Ok(Decision::PassThrough {
                host: "fonts.test".into()
            })
        );
        assert_eq!(
            fixture_name(gate.decide("GET", "http://127.0.0.1:1/x").unwrap()),
            "any-local"
        );
    }

    #[test]
    fn a_bad_pass_through_host_is_a_tool_error() {
        let mut w = world();
        w.pass_through = Some(vec!["https://x.test/".into()]);
        assert_eq!(
            Gate::new(&w, Mode::Replay, None).err(),
            Some(WorldError::BadHost("https://x.test/".into()))
        );
    }

    #[test]
    fn an_open_world_sends_everything_to_the_network() {
        let mut w = world();
        w.network = Some(spul_protocol::world::NetworkMode::Open);
        let mut gate = Gate::new(&w, Mode::Replay, None).unwrap();
        assert_eq!(
            gate.decide("GET", "https://api.test/runs"),
            Ok(Decision::Open)
        );
        assert_eq!(
            gate.decide("GET", "http://127.0.0.1:1/timelines/index.json"),
            Ok(Decision::Open)
        );
    }

    #[test]
    fn polls_are_recognised() {
        let gate = Gate::new(&world(), Mode::Replay, None).unwrap();
        assert!(gate.is_poll("get", "http://127.0.0.1:9/timelines/r1/events.json?from=3"));
        assert!(!gate.is_poll("POST", "http://127.0.0.1:9/timelines/r1/events.json?from=3"));
        assert!(!gate.is_poll("GET", "http://127.0.0.1:9/timelines/index.json"));
    }

    #[test]
    fn an_added_fixture_answers_and_replaces_one_of_its_name() {
        let mut gate = Gate::new(&world(), Mode::Replay, None).unwrap();
        let url = "http://127.0.0.1:1/__spul/components/badge";
        assert!(matches!(
            gate.decide("GET", url).unwrap(),
            Decision::Fixture { name, .. } if name == "any-local"
        ));
        gate.add_fixture("badge".into(), fixture(None, "*/__spul/components/badge"));
        let Decision::Fixture { name, fixture: f } = gate.decide("GET", url).unwrap() else {
            panic!("no fixture answered");
        };
        assert_eq!(name, "badge");
        assert_eq!(f.matches.method, None);
        gate.add_fixture(
            "badge".into(),
            fixture(Some("GET"), "*/__spul/components/badge"),
        );
        let Decision::Fixture { name, fixture: f } = gate.decide("GET", url).unwrap() else {
            panic!("no fixture answered");
        };
        assert_eq!(name, "badge");
        assert_eq!(f.matches.method.as_deref(), Some("GET"), "replaced");
    }
    #[test]
    fn a_directory_leaves_what_it_cannot_answer_to_the_next_that_fits() {
        let root = tempfile::tempdir().unwrap();
        for file in ["app/index.html", "docs/index.html", "docs/a.css"] {
            let at = root.path().join(file);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, "x").unwrap();
        }
        let serving = |response: serde_json::Value, url: &str| Fixture {
            response: serde_json::from_value(response).unwrap(),
            ..fixture(None, url)
        };
        use serde_json::json;
        let app = json!({"dir": "app", "fallback": "index.html"});
        let docs = json!({"dir": "docs", "base": "/docs/"});
        let w = World {
            fixtures: Some(BTreeMap::from([
                ("app".into(), serving(app, "http://a.test/*")),
                ("docs".into(), serving(docs, "http://a.test/docs/*")),
                (
                    "gone".into(),
                    serving(json!({"dir": "gone"}), "http://b.test/*"),
                ),
                ("rest".into(), fixture(None, "http://*")),
            ])),
            ..Default::default()
        };
        let mut gate = Gate::new(&w, Mode::Replay, None)
            .unwrap()
            .in_repository(root.path());
        let mut answer = |url: &str, loads_page: bool| match gate
            .decide_sent("GET", url, loads_page, None)
            .unwrap()
        {
            Decision::Fixture { name, fixture } => (name, fixture.response.file),
            other => panic!("{other:?}"),
        };
        let file = |name: &str, file: &str| (name.to_owned(), Some(file.to_owned()));
        assert_eq!(
            answer("http://a.test/docs/a.css", false),
            file("docs", "docs/a.css")
        );
        assert_eq!(
            answer("http://a.test/docs/b", true),
            file("app", "app/index.html")
        );
        assert_eq!(answer("http://a.test/docs/b", false), ("rest".into(), None));
        assert!(gate.serves_file("GET", "http://a.test/", false));
        assert!(!gate.serves_file("GET", "http://a.test/api", false));
        let missing = WorldError::NoDirectory {
            fixture: "gone".into(),
            dir: "gone".into(),
        };
        assert_eq!(gate.decide("GET", "http://b.test/x"), Err(missing));
        // Two that both have the file are the author's to tell apart, and no
        // service answers in their place.
        let twin = json!({"dir": "app"});
        gate.add_fixture("twin".into(), serving(twin, "http://a.test/*"));
        assert!(gate.decide("GET", "http://a.test/").is_err());
        assert!(gate.serves_file("GET", "http://a.test/", false));
        assert!(gate.serves_file("GET", "http://b.test/x", false));
    }
}
