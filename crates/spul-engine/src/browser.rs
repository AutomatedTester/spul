//! Browser sessions: each in a tab of its own user context, in a browser that
//! others can share while they run and that is kept warm for the next ones,
//! driven over WebDriver BiDi by `spul-browser`. A session's tab is on the
//! device its test's world declares, with the tree probe and the idle probe in
//! every page, actions through `spul-act`, and everything recorded in the
//! session's run. Under a virtual clock (`[world]` in `spul.toml`) the
//! clock probe is in every page too, and time there moves only on
//! `clock.advance`.
//!
//! A test whose world names a slice has its services running behind the
//! page: see [`crate::slice`] and [`Front`].
//!
//! An engine given native apps ([`crate::NativeApps`]) holds one of those for
//! each session in place of a page.

use std::{
    collections::{BTreeMap, HashMap},
    future::Future,
    pin::Pin,
    sync::{atomic::Ordering, Arc, Mutex},
    task::Poll,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde_json::{json, Value};
use spul_act::{
    settle_recording, ActResult, Actor, App, Beside, NewDocuments, SettleFrom, Settled, Soon,
    VirtualClock,
};
use spul_browser::{
    browser::Tab,
    browser::{Browser, BrowserKind, LaunchOptions},
    counts,
    finder::Finder,
    record::{Recorder, NAME_SHARED},
    BrowserSession, HistoryStep, Traversed,
};
use spul_build::components::page_url;
use spul_daemon::{
    engine::{EngineResult, Session},
    handle::Handle,
};
use spul_diverge::baseline::CheckedOut;
use spul_protocol::{
    protocol::{
        ActPerformParams, ActPerformResult, AppLifecycleParams, AppLifecycleResult, AppOpenParams,
        AppOpenResult, AssertHistoryParams, AssertResult, AssertStateParams, Choice,
        ClockAdvanceParams, ClockAdvanceResult, ClockState, ComponentMountParams,
        ComponentMountResult, Download, Error, ErrorKind, EventMatcher, HttpSendParams,
        HttpSendResult, Lifecycle, Node, Outcome, Platform, PlatformName, ProbeClockConfig,
        SnapshotInfo, SnapshotRestoreParams, SnapshotSaveParams, SnapshotState,
    },
    timeline::{
        ClockBody, ClockMode, ComponentMountedBody, ComponentMountedEvent, LifecycleBody,
        LifecycleEvent, Origin, RunOutcome, SnapshotRestoredBody, SpulSource, Stream,
    },
    tool::{ToolError, ToolResult},
    world::{Device, World},
};
use spul_semantic::{web::WebTree, TreeSource};
use spul_timeline::{Hash, RunOptions, Store, TimelineWriter};
use spul_world::{catcher::Catcher, redact::Redactor};

use crate::{
    components::Built,
    front::Front,
    gate::{self, SessionGate},
    native::{NativeApp, NativeApps},
    redact::Redacted,
    seats::{Company, Left, Seat, Seats},
    shared::Shared,
    slice::{self, Prepared},
    trace::Traces,
    verdict::{self, Verdict},
    world::{self, Admitted, SessionClock},
};

/// The idle probe, bundled from `probe/web/src/idle.ts`.
pub const IDLE_PROBE: &str = include_str!("../../../probe/web/generated/idle.js");

/// The preload function that starts the idle probe in every top-level page.
/// It reports the tree version the tree probe's preload keeps in
/// `__spulProbe.version` (the last diff sent; a diff still being batched
/// is not counted), or 1 before the tree probe has run.
pub fn idle_preload_script() -> String {
    format!(
        r#"(send) => {{
// In every document: in a frame the idle probe only forwards inputs to the
// top window and never sends on the channel itself.
{IDLE_PROBE}
const spul = (globalThis.__spulProbe ??= {{
  handlers: {{}},
  call(command) {{
    const handle = this.handlers[command.type];
    if (!handle) throw new Error(`the probe has no handler for ${{command.type}}`);
    return handle(command);
  }},
}});
__spulIdle.startIdle(window, send, () => spul.version ?? 1);
}}"#
    )
}

/// The clock probe, bundled from `probe/web/src/clock.ts`.
pub const CLOCK_PROBE: &str = include_str!("../../../probe/web/generated/clock.js");

/// The preload function that starts the clock probe in every document at
/// `config`: the clock's position now, the seed for random numbers, and how
/// soon a timer falls due to be soon.
/// It is replaced each time the clock moves, so a document loaded later
/// starts where the clock is.
pub fn clock_preload_script(config: &ProbeClockConfig) -> String {
    let config = serde_json::to_string(config).expect("a clock config is JSON");
    format!(
        r#"(send) => {{
{CLOCK_PROBE}
__spulClock.installClock(send, {config});
}}"#
    )
}

/// How long a page may take to load and settle before `app.open` fails.
const LOAD_CEILING: Duration = Duration::from_secs(30);

/// How long a native app may take to start: its phone may have to first.
const START_CEILING: Duration = Duration::from_secs(300);

/// How long a native app may take to close before its session ends without.
const CLOSE_CEILING: Duration = Duration::from_secs(10);

/// `work` on a native app, or a tool error once it has taken `ceiling`.
async fn within<T>(
    ceiling: Duration,
    what: &str,
    work: impl Future<Output = ToolResult<T>>,
) -> ToolResult<T> {
    let late = |_| ToolError::Internal(format!("{what} took more than {ceiling:?}"));
    tokio::time::timeout(ceiling, work).await.map_err(late)?
}

/// Why no session starts any more.
fn shutting_down() -> Error {
    Error::new(
        ErrorKind::ToolError,
        "the engine is shutting down: it starts no more sessions",
    )
}

/// How long a frame may take before the call goes on without it.
const FRAME_CEILING: Duration = Duration::from_secs(5);

/// The session's run, remembering the last action appended to it so the
/// frame taken once that action settles can name it as its cause.
struct Tracked {
    inner: Arc<dyn TimelineWriter>,
    last_action: Mutex<Option<u64>>,
    /// The files downloaded since they were last asked for.
    downloads: Mutex<Vec<Download>>,
    /// The name of one of them that another took the place of.
    replaced: Mutex<Option<String>>,
    /// The gate's decisions, once the session's network is gated: network
    /// events are written with them (see [`gate::Annotator`]).
    annotator: std::sync::OnceLock<gate::Annotator>,
    /// The network events that wait for the gate's decision, each with its
    /// cause.
    undecided: Mutex<Vec<(Option<String>, Value)>>,
    /// Set while a snapshot is restored: the restore's own pages are
    /// Spul's, not the app's, so their network and log events are not
    /// the run's.
    quiet: std::sync::atomic::AtomicBool,
    /// Which action events come from, and the number the next event gets.
    /// Locked for each append, so events are numbered as it says; nothing
    /// else writes to the run.
    traces: Mutex<(Traces, u64)>,
}

impl Tracked {
    fn new(run: impl TimelineWriter + 'static, seed: u32) -> Self {
        Tracked {
            inner: Arc::new(run),
            last_action: Mutex::new(None),
            downloads: Mutex::default(),
            replaced: Mutex::default(),
            annotator: std::sync::OnceLock::new(),
            undecided: Mutex::default(),
            quiet: std::sync::atomic::AtomicBool::new(false),
            traces: Mutex::new((Traces::new(seed), 0)),
        }
    }

    /// Writes the events that waited for a decision the gate has made since.
    fn decided(&self) {
        let waited = std::mem::take(&mut *self.undecided.lock().expect("undecided lock"));
        for (cause, body) in waited {
            // One the run cannot take fails its next event too, which the
            // recorder reports.
            let _ = self.append_from(Stream::Network, cause.as_deref(), None, body);
        }
    }

    fn take_downloads(&self) -> EngineResult<Vec<Download>> {
        let downloads = std::mem::take(&mut *self.downloads.lock().expect("downloads lock"));
        let replaced = self.replaced.lock().expect("replaced lock").take();
        match replaced {
            None => Ok(downloads),
            Some(name) => Err(Error::new(
                ErrorKind::ToolError,
                format!(
                    "the action downloaded more than one file named {name:?} at once, and the \
                     browser saved each over the last: Spul cannot tell what was in them"
                ),
            )),
        }
    }

    fn trace(&self, change: impl FnOnce(&mut Traces)) {
        change(&mut self.traces.lock().expect("traces lock").0);
    }
}

impl TimelineWriter for Tracked {
    fn run(&self) -> &str {
        self.inner.run()
    }
    fn append_from(
        &self,
        stream: Stream,
        cause: Option<&str>,
        origin: Option<&Origin>,
        body: Value,
    ) -> ToolResult<u64> {
        if matches!(stream, Stream::Network | Stream::Log) && self.quiet.load(Ordering::SeqCst) {
            // Not written, so no sequence number; the recorder ignores it.
            return Ok(0);
        }
        let mut body = body;
        if stream == Stream::Network {
            if let Some(annotator) = self.annotator.get() {
                // Locked while the gate is asked, so that `decided` finds it.
                let mut undecided = self.undecided.lock().expect("undecided lock");
                // One with an origin is a service's, which this gate never holds.
                if origin.is_none() && annotator.deciding(&body) {
                    undecided.push((cause.map(str::to_owned), body));
                    // Not written yet; the recorder ignores its number.
                    return Ok(0);
                }
                drop(undecided);
                annotator.annotate(&mut body);
            }
        }
        if stream == Stream::Log && body["error"] == NAME_SHARED {
            let name = body["text"].as_str().map(str::to_owned);
            *self.replaced.lock().expect("replaced lock") = name;
        }
        let saved = body["bytes"].as_u64().filter(|_| {
            stream == Stream::Log && body["source"] == "download" && body["file"].is_string()
        });
        let saved = saved.zip(body["text"].as_str().map(str::to_owned));
        let mut traces = self.traces.lock().expect("traces lock");
        let (traces, next) = &mut *traces;
        // A writer that knows its event's origin (a service's) says so.
        let seq = if origin.is_some() {
            self.inner.append_from(stream, cause, origin, body)?
        } else {
            let (cause, origin) = traces.of(*next, stream, cause, &body);
            self.inner
                .append_from(stream, cause.as_deref(), Some(&origin), body)?
        };
        *next = seq + 1;
        if let Some((bytes, name)) = saved {
            let (run, seq) = (self.run().to_owned(), seq);
            let handle = Handle::Download { run, seq }.render();
            let mut downloads = self.downloads.lock().expect("downloads lock");
            downloads.push(Download {
                name,
                bytes,
                handle,
            });
        }
        if stream == Stream::Action {
            *self.last_action.lock().expect("last action lock") = Some(seq);
        }
        Ok(seq)
    }
    fn put_blob(&self, bytes: &[u8]) -> ToolResult<Hash> {
        self.inner.put_blob(bytes)
    }
    fn declare_nondeterminism(&self, what: &str) -> ToolResult<()> {
        self.inner.declare_nondeterminism(what)
    }
    fn finish(&self, outcome: RunOutcome) -> ToolResult<()> {
        self.inner.finish(outcome)
    }
}

/// The task that takes a frame, while there is one.
type Framing = Arc<tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>>;

/// A session's page.
struct Page {
    /// The session's tab, in a user context of its own: cookies, storage
    /// and device settings no other session shares.
    tab: Arc<Tab>,
    tree: WebTree,
    recorder: Recorder,
    /// The idle preload's id: a restore takes it out while the restore's
    /// own pages load, so their loads cannot settle the app's.
    idle_preload: tokio::sync::Mutex<String>,
    /// The id of the preload that starts each new document at the position
    /// of the session's virtual clock; `None` when time is real. A wait for
    /// the page takes it after the clock's own lock.
    clock_preload: Option<tokio::sync::Mutex<String>>,
    /// Kept for as long as the page may ask it: see [`Blank::catcher`].
    _catcher: Option<Catcher>,
    /// Whether a gate answers its requests.
    gated: bool,
    /// Its place in the tab's browser.
    seat: Seat,
    /// What its world says of the device.
    device: Option<Device>,
    /// The cookies its world gives, until its first page opens.
    cookies: tokio::sync::Mutex<Option<BTreeMap<String, String>>>,
    /// See [`LaunchOptions::trusted`].
    trusted: Vec<String>,
}

impl Page {
    /// Gives a page at `url` what the world says of it before it opens: the
    /// person's answers to what it asks for, and the cookies it starts with.
    async fn expect(&self, url: &str) -> ToolResult<()> {
        let (bidi, context) = (self.tab.bidi(), self.tab.user_context());
        if let Some(device) = &self.device {
            spul_world::device::permit(bidi, context, device, url).await?;
        }
        let mut cookies = self.cookies.lock().await;
        if let Some(given) = &*cookies {
            if spul_world::cookies::give(bidi, context, given, url).await? {
                *cookies = None;
            }
        }
        Ok(())
    }
}

/// Where a session's app runs.
enum Place {
    Page(Box<Page>),
    Native(Arc<dyn NativeApp>),
}

/// A picture of the app that is being taken.
type Picture = Pin<Box<dyn Future<Output = ToolResult<Vec<u8>>> + Send>>;

impl Place {
    fn app(&self) -> &dyn App {
        match self {
            Place::Page(page) => page.tab.as_ref(),
            Place::Native(native) => native.app(),
        }
    }

    fn tree(&self) -> &dyn TreeSource {
        match self {
            Place::Page(page) => &page.tree,
            Place::Native(native) => native.tree(),
        }
    }

    async fn open(&self, url: &str) -> ToolResult<()> {
        match self {
            Place::Page(page) => {
                page.expect(url).await?;
                page.tab.navigate(url).await
            }
            Place::Native(native) => {
                within(LOAD_CEILING, "opening the native app", native.open(url)).await
            }
        }
    }

    /// The app as it looks now, as a PNG. Holds the app until it is taken.
    fn picture(&self) -> Picture {
        match self {
            Place::Page(page) => {
                let tab = page.tab.clone();
                Box::pin(async move { tab.capture_frame().await })
            }
            Place::Native(native) => {
                let native = native.clone();
                Box::pin(async move { native.capture_frame().await })
            }
        }
    }

    /// Ends what may still add to the run: the recorder of a page, whose tab
    /// is closed once the run is finished, or the native app itself.
    async fn stop(&self) -> ToolResult<()> {
        match self {
            Place::Page(page) => page.recorder.stop().await,
            Place::Native(native) => {
                within(CLOSE_CEILING, "closing the native app", native.close()).await
            }
        }
    }
}

/// One live session.
struct Live {
    place: Place,
    writer: Arc<Tracked>,
    verdict: Verdict,
    /// When the session started, for a real clock's `t`.
    started: Instant,
    /// Whether `app.open` has been called: a snapshot is restored only
    /// before it.
    opened: std::sync::atomic::AtomicBool,
    /// Whether the app has no network.
    offline: std::sync::atomic::AtomicBool,
    /// The session's virtual clock; `None` when time is real.
    clock: Option<Arc<VirtualClock>>,
    /// The session's gated network; `None` without a `[world]`.
    gate: tokio::sync::Mutex<Option<SessionGate>>,
    /// The services running behind the page, if its world names a slice.
    slice: Mutex<Option<Arc<slice::Live>>>,
    /// Which requests that fail the test a check has already named.
    told: verdict::Told,
    /// The URL the session last opened its app at, whose origin a
    /// component's harness page opens on.
    app_url: Mutex<Option<String>>,
    /// The component mounted in the page now; `None` once the page is
    /// anything else.
    mounted: tokio::sync::Mutex<Option<Mounted>>,
    /// Whether the session's world is open, so nothing gates its network.
    open_world: bool,
    /// The frame of the last settled action, while it is being taken: see
    /// [`Live::frame_later`].
    framing: Framing,
    /// Held by each call on the session, so the engine's own work on it
    /// waits for the call in flight.
    turn: Arc<tokio::sync::Mutex<()>>,
}

/// See [`Live::framed`].
async fn framed(framing: &Framing) {
    let mut framing = framing.lock().await;
    if let Some(taking) = framing.as_mut() {
        let _ = taking.await;
    }
    *framing = None;
}

/// Records `picture` as a PNG frame.
async fn take_frame(
    picture: Picture,
    writer: &dyn TimelineWriter,
    cause: Option<&str>,
) -> ToolResult<u64> {
    // A dialog can stall a screenshot; never let one hold up a call.
    let png = tokio::time::timeout(FRAME_CEILING, picture)
        .await
        .map_err(|_| ToolError::Internal("the screenshot did not finish".into()))??;
    let blob = writer.put_blob(&png)?;
    writer.append(
        Stream::Frame,
        cause,
        json!({"blob": blob.0, "media_type": "image/png"}),
    )
}

/// A live session, held for one call.
struct Held {
    live: Arc<Live>,
    _turn: tokio::sync::OwnedMutexGuard<()>,
}

impl Held {
    async fn take(live: Arc<Live>) -> Held {
        let turn = live.turn.clone().lock_owned().await;
        // The frame shows what the last call left, so this one, which may
        // change the page, waits for it.
        live.framed().await;
        Held { live, _turn: turn }
    }
}

impl std::ops::Deref for Held {
    type Target = Live;
    fn deref(&self) -> &Live {
        &self.live
    }
}

/// What a session's page shows when it holds a mounted component.
#[derive(Clone, PartialEq)]
struct Mounted {
    component: String,
    /// The hash of the harness page it was mounted from.
    hash: String,
    props: serde_json::Map<String, Value>,
}

/// The tab's new documents, which the clock's preload script starts.
struct Preload<'a> {
    tab: &'a Tab,
    id: &'a tokio::sync::Mutex<String>,
}

#[async_trait::async_trait]
impl NewDocuments for Preload<'_> {
    async fn start_with(&self, config: &ProbeClockConfig) -> ActResult<()> {
        let mut id = self.id.lock().await;
        Ok(replace_preload(self.tab, &mut id, &clock_preload_script(config)).await?)
    }
}

/// A native app, whose clock starts anew each time it does.
struct Restarts<'a>(&'a dyn NativeApp);

#[async_trait::async_trait]
impl NewDocuments for Restarts<'_> {
    async fn start_with(&self, config: &ProbeClockConfig) -> ActResult<()> {
        let set = self.0.start_clock(config);
        Ok(within(LOAD_CEILING, "setting the native app's clock", set).await?)
    }
}

impl Live {
    /// A session that has opened nothing yet, on real time and with nothing
    /// between its app and the network.
    fn new(place: Place, writer: Arc<Tracked>) -> Self {
        Live {
            place,
            writer,
            verdict: Verdict::default(),
            started: Instant::now(),
            opened: std::sync::atomic::AtomicBool::new(false),
            offline: std::sync::atomic::AtomicBool::new(false),
            clock: None,
            gate: tokio::sync::Mutex::new(None),
            slice: Mutex::new(None),
            told: verdict::Told::default(),
            app_url: Mutex::new(None),
            mounted: tokio::sync::Mutex::new(None),
            open_world: false,
            framing: Framing::default(),
            turn: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    /// The session's page, for `what` only a browser has. A native app's
    /// session has none, and its run says it was asked.
    fn page(&self, what: &'static str) -> EngineResult<&Page> {
        match &self.place {
            Place::Page(page) => Ok(page),
            Place::Native(_) => {
                let result = Err(ToolError::NotImplemented(what).into());
                self.note(&result, |_: &&Page| Outcome::Pass);
                result
            }
        }
    }

    /// Keeps the files that the page downloads from now on. An app's can as it
    /// opens. A mounted component's do once something is done to it, so a
    /// session that only looks at one never asks the browser for this.
    async fn save_downloads(&self) -> ToolResult<()> {
        match &self.place {
            Place::Page(page) => page.tab.save_downloads().await,
            Place::Native(_) => Ok(()),
        }
    }

    /// Ends the call that events come from now: every event the browser has
    /// sent already is written as its first.
    async fn end_trace(&self) {
        if let Place::Page(page) = &self.place {
            page.recorder.set_cause(None).await;
        }
        self.writer.trace(Traces::done);
    }

    fn slice(&self) -> Option<Arc<slice::Live>> {
        self.slice.lock().expect("slice lock").clone()
    }

    /// The page as calls drive it, in front of its slice, if any.
    async fn front(&self) -> Option<Front<'_>> {
        let Place::Page(page) = &self.place else {
            return None;
        };
        let slice = self.slice()?;
        let holder = self.gate.lock().await.as_ref().map(SessionGate::holder)?;
        Some(Front::new(page.tab.as_ref(), slice, holder, &page.recorder))
    }

    /// The app as settling and the clock take it: `front`, if there is one.
    fn app<'a>(&'a self, front: &'a Option<Front<'_>>) -> &'a dyn App {
        match front {
            Some(front) => front,
            None => self.place.app(),
        }
    }

    /// What starts on the session's clock from now on, if it is virtual: a
    /// page's new documents, or a native app opened again.
    fn documents(&self) -> Option<Box<dyn NewDocuments + '_>> {
        self.clock.as_ref()?;
        Some(match &self.place {
            Place::Page(page) => Box::new(Preload {
                tab: &page.tab,
                id: page.clock_preload.as_ref()?,
            }),
            Place::Native(native) => Box::new(Restarts(native.as_ref())),
        })
    }

    /// How a wait for the page runs its soon timers, on a virtual clock.
    fn soon<'a>(
        &'a self,
        front: &'a Option<Front<'_>>,
        documents: &'a Option<Box<dyn NewDocuments + '_>>,
    ) -> Option<Soon<'a>> {
        Some(Soon {
            clock: self.clock.as_ref()?,
            beside: front.as_ref().map(|f| f as &dyn Beside),
            documents: documents.as_deref()?,
        })
    }

    /// Settles the page, then the services behind it: what a request
    /// started may go on after its answer. `cause` led to it.
    async fn settle(&self, from: SettleFrom, cause: Option<&str>) -> EngineResult<Settled> {
        let front = self.front().await;
        let page = self.app(&front);
        let documents = self.documents();
        let writer = self.writer.as_ref();
        let settled = match self.soon(&front, &documents) {
            Some(soon) => soon.settle(page, writer, from, LOAD_CEILING, cause).await,
            None => settle_recording(page, from, LOAD_CEILING, writer).await,
        };
        let settled = settled.map_err(|e| explain(&front, e))?;
        self.settle_slice().await?;
        Ok(settled)
    }

    /// Settles the page, then the services behind it, when neither an
    /// action nor the clock set them going. On real time nothing marks when
    /// the page has heard, so it is not waited for.
    async fn settle_here(&self) -> EngineResult<()> {
        let front = self.front().await;
        let documents = self.documents();
        let (true, Some(soon)) = (
            self.opened.load(Ordering::SeqCst),
            self.soon(&front, &documents),
        ) else {
            return Ok(());
        };
        let page = self.app(&front);
        let settled = soon.settle_page(page, self.writer.as_ref(), LOAD_CEILING);
        settled.await.map_err(|e| explain(&front, e))?;
        self.settle_slice().await
    }

    async fn settle_slice(&self) -> EngineResult<()> {
        match self.slice() {
            Some(slice) => slice.settle().await,
            None => Ok(()),
        }
    }

    /// Records the page as it is now: a PNG frame, then a tree snapshot.
    /// Returns their sequence numbers.
    async fn evidence(&self, cause: Option<&str>) -> ToolResult<[u64; 2]> {
        let frame = self.frame(cause).await?;
        let (version, root) = self.place.tree().snapshot().await?;
        // A blob, not an inline body: history matching reads inline bodies,
        // and the page's nodes being on screen at a failure did not happen
        // again. Tree replay reads the blob like any snapshot.
        let snapshot = serde_json::to_vec(&json!({"root": root, "version": version}))
            .map_err(|e| ToolError::Internal(format!("cannot store the tree: {e}")))?;
        let blob = self.writer.put_blob(&snapshot)?;
        let tree = self.writer.append(
            Stream::Tree,
            cause,
            json!({"blob": blob.0, "media_type": "application/json"}),
        )?;
        Ok([frame, tree])
    }

    /// Records a PNG frame of the page.
    async fn frame(&self, cause: Option<&str>) -> ToolResult<u64> {
        take_frame(self.place.picture(), self.writer.as_ref(), cause).await
    }

    /// Records a PNG frame of the page once the call has replied. Chrome
    /// takes two of its own frames over a screenshot, which the caller of an
    /// action that passed has no need to wait for. The session's next call,
    /// its end, and whoever reads its run all do ([`Live::framed`]).
    /// Best effort: the call's own result stands either way.
    async fn frame_later(&self, cause: Option<String>) {
        let (picture, writer) = (self.place.picture(), self.writer.clone());
        let mut taking = Box::pin(async move {
            let _ = take_frame(picture, writer.as_ref(), cause.as_deref()).await;
        });
        // Asked for before the call replies: the frame is of the page as the
        // call left it, and its round trip is this call's, not the next one's.
        let asked = std::future::poll_fn(|cx| Poll::Ready(taking.as_mut().poll(cx))).await;
        if asked.is_pending() {
            *self.framing.lock().await = Some(tokio::spawn(taking));
        }
    }

    /// Waits until the frame that is being taken, if any, is on the
    /// timeline.
    async fn framed(&self) {
        framed(&self.framing).await;
    }

    /// Whether a call's result fails the app (rather than passing, or being
    /// the tool's or the caller's problem).
    fn fails<T>(result: &EngineResult<T>, outcome: impl Fn(&T) -> Outcome) -> bool {
        match result {
            Ok(value) => outcome(value) == Outcome::Fail,
            Err(e) => matches!(
                e.data.kind,
                ErrorKind::NotFound | ErrorKind::Ambiguous | ErrorKind::NotActionable
            ),
        }
    }

    /// Notes how a call went, so the run's outcome is the worst of them.
    fn note<T>(&self, result: &EngineResult<T>, outcome: impl Fn(&T) -> Outcome) {
        self.verdict.note(result, outcome);
    }
}

fn page_of<'a>(front: &'a Option<Front<'_>>, tab: &'a Tab) -> &'a dyn BrowserSession {
    match front {
        Some(front) => front,
        None => tab,
    }
}

/// `error`, with what the services behind the page were at when it did not
/// settle.
fn explain(front: &Option<Front<'_>>, error: Error) -> Error {
    match front {
        Some(front) => front.explain(error),
        None => error,
    }
}

/// The sessions an engine has open.
pub(crate) struct Browsers {
    finder: Finder,
    /// What gives each session its app, in place of a browser.
    native: Option<Arc<dyn NativeApps>>,
    /// The repository root: `spul.toml`'s `[world]`, which each session's
    /// test runs in, fixture files and tapes are found from it.
    root: std::path::PathBuf,
    /// See [`spul_build::driver::Driver::led`].
    led: BTreeMap<String, String>,
    shared: Shared,
    /// Replay, or record each test's tape.
    tapes: spul_world::gate::Mode,
    live: Mutex<HashMap<String, Arc<Live>>>,
    /// Browsers kept warm for the next session: each runs no session now,
    /// and its last session's user context is gone.
    idle: Mutex<Vec<Warm>>,
    /// The browsers that run sessions, and who can join them.
    seats: Seats,
    /// Held while a browser that others can join is got, so that sessions
    /// that start together get one. It has why the last one did not start,
    /// and when.
    getting: tokio::sync::Mutex<Option<(Instant, ToolError)>>,
    /// Whether an ended session's browser is kept warm at all: only for an
    /// owner that shuts the engine down (see [`Browsers::shutdown`]), since
    /// a browser still running when its process exits leaves its profile
    /// behind.
    keep_warm: bool,
    /// Set by [`Browsers::shutdown`], under the `idle` lock: no session
    /// starts after it, and no browser is kept warm.
    stopping: tokio::sync::watch::Sender<bool>,
    /// Read while a browser is looked for, and by the start and the end of a
    /// native app's session while they run. [`Browsers::shutdown`] writes it last, to wait for them: the
    /// session is not among the live ones then, so nothing else would end
    /// its app before the process exits.
    underway: tokio::sync::RwLock<()>,
    launches: Launches,
}

/// A browser kept warm, how many sessions it has served, and the blank tab
/// that is opened in it for the next one.
struct Warm {
    browser: Arc<Browser>,
    /// See [`LaunchOptions::trusted`]: only a session that asks for the same
    /// gets it.
    trusted: Vec<String>,
    served: usize,
    spare: Spare,
}

/// A blank tab in a user context of its own, with the probes that are the
/// same for every session.
struct Blank {
    tab: Arc<Tab>,
    tree: WebTree,
    /// The idle preload's id.
    idle: String,
    /// The proxy it asks, for the requests the browser does not hold for the
    /// gate. Without a gate the browser asks the network its own way.
    catcher: Option<Catcher>,
}

/// Whether the browser may ask for something without holding it for the gate.
fn slips(kind: BrowserKind) -> bool {
    match kind {
        BrowserKind::Chrome | BrowserKind::Edge => true,
        BrowserKind::Firefox => false,
    }
}

impl Blank {
    /// `gated` says whether a gate is to answer its session's requests.
    async fn open(browser: &Arc<Browser>, gated: bool) -> ToolResult<Self> {
        let catcher = match gated && slips(browser.kind()) {
            true => Some(Catcher::start().await?),
            false => None,
        };
        let proxy = catcher.as_ref().map(Catcher::address);
        let tab = Arc::new(browser.isolated_behind(proxy).await?);
        // Only once the tab is there, so that no probe runs in its blank
        // page. They run in the order they are asked for in.
        let idle = idle_preload_script();
        let (tree, idle) =
            tokio::join!(WebTree::install(tab.clone()), tab.add_preload_script(&idle));
        Ok(Blank {
            tree: tree?,
            idle: idle?,
            tab,
            catcher,
        })
    }
}

/// A tab opened ahead of the session that takes it: it is most of what a
/// session waits for. Only an idle browser opens one, never a running
/// session's: tabs in a window hide each other. Dropped, it stops opening
/// one.
struct Spare {
    /// The tab, and the round trips it took.
    opening: tokio::task::JoinSet<(ToolResult<Blank>, u64)>,
    wanted: Arc<tokio::sync::Notify>,
    /// Whether it is for a session with a gate: see [`Blank::open`].
    gated: bool,
}

/// How long a browser is idle before it opens a tab ahead. Sessions that
/// follow each other gain nothing from one, and a process that ends with its
/// last session, as a test suite's does, leaves none half open.
const IDLE_FOR: Duration = Duration::from_millis(500);

impl Spare {
    fn soon(browser: &Arc<Browser>, gated: bool) -> Self {
        let browser = browser.clone();
        let wanted = Arc::new(tokio::sync::Notify::new());
        let asked = wanted.clone();
        let mut opening = tokio::task::JoinSet::new();
        opening.spawn(async move {
            let _ = tokio::time::timeout(IDLE_FOR, asked.notified()).await;
            counts::ahead(Blank::open(&browser, gated)).await
        });
        Spare {
            opening,
            wanted,
            gated,
        }
    }

    /// The tab, opened now if it is not yet. There is one to take only once.
    /// One opened a while ago has to answer first: its browser may have hung
    /// since, or lost it.
    async fn take(&mut self) -> ToolResult<Blank> {
        let ahead = |why: &dyn std::fmt::Display| {
            ToolError::Internal(format!("opening a tab ahead failed: {why}"))
        };
        if let Some(opened) = self.opening.try_join_next() {
            let (blank, trips) = opened.map_err(|e| ahead(&e))?;
            let blank = blank?;
            let tab = json!({"root": blank.tab.context(), "maxDepth": 0});
            let bidi = blank.tab.bidi();
            // Not counted: whether it is asked depends on the time between
            // two sessions.
            let (there, _) = counts::ahead(bidi.command("browsingContext.getTree", tab)).await;
            there?;
            counts::used(trips);
            return Ok(blank);
        }
        self.wanted.notify_one();
        match self.opening.join_next().await {
            Some(opened) => {
                let (blank, trips) = opened.map_err(|e| ahead(&e))?;
                counts::used(trips);
                blank
            }
            None => Err(ahead(&"it was taken before")),
        }
    }
}

/// `blank`, or a tab opened now in the browser of `seat`.
async fn blank_in(seat: &Seat, blank: Option<Blank>, gated: bool) -> ToolResult<Blank> {
    match blank {
        Some(blank) => Ok(blank),
        None => Blank::open(seat.browser(), gated).await,
    }
}

/// Closes the browser of a session that did not start, once it is the last
/// there. It is not kept warm: it may hold what the start left half done.
async fn give_up(seat: Seat, tab: Arc<Tab>, tree: WebTree) {
    let browser = seat.browser().clone();
    drop((tab, tree));
    if seat.leave(false) != Left::Others {
        close(browser).await;
    }
}

impl Warm {
    async fn close(mut self) {
        // First, as the tab holds the browser too.
        self.spare.opening.shutdown().await;
        close(self.browser).await;
    }
}

/// How many sessions one browser serves before it is closed for a fresh
/// one. Chrome grows by about a megabyte with each session, and starts in
/// under half a second. Firefox stops growing, measured over 300, and takes
/// about two seconds to start.
fn retire_after(kind: BrowserKind) -> usize {
    match kind {
        BrowserKind::Chrome | BrowserKind::Edge => 50,
        BrowserKind::Firefox => 300,
    }
}

/// How many browsers are kept warm at most: enough for sessions run a few
/// at a time, without keeping a long-lived daemon's peak.
const MAX_IDLE: usize = 4;

/// How long a warm browser may take to open a tab before it is given up
/// for a fresh one: a browser that hangs must not hold up the session.
const REUSE_CEILING: Duration = Duration::from_secs(5);

/// The same for one that runs other sessions, and so can be busy.
const JOIN_CEILING: Duration = Duration::from_secs(20);

/// Whether the browser's connection has closed: it crashed, or was closed.
async fn gone(browser: &Browser) -> bool {
    // A timeout polls its future first: a closed connection is seen at
    // once, and an open one costs no wait.
    tokio::time::timeout(Duration::ZERO, browser.bidi().closed())
        .await
        .is_ok()
}

/// Closes `browser` cleanly if nothing else holds it; otherwise it is
/// stopped when the last holder lets go.
async fn close(browser: Arc<Browser>) {
    if let Ok(browser) = Arc::try_unwrap(browser) {
        let _ = browser.close().await;
    }
}

/// How many browsers an engine has launched.
#[derive(Debug, Clone, Default)]
pub struct Launches(Arc<std::sync::atomic::AtomicUsize>);

impl Launches {
    /// The browsers launched so far.
    pub fn count(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }

    fn add(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

impl Browsers {
    pub(crate) fn new(
        finder: Finder,
        root: std::path::PathBuf,
        led: BTreeMap<String, String>,
        shared: Shared,
    ) -> Self {
        Browsers {
            finder,
            native: None,
            root,
            led,
            shared,
            tapes: spul_world::gate::Mode::Replay,
            live: Mutex::new(HashMap::new()),
            idle: Mutex::new(Vec::new()),
            seats: Seats::default(),
            getting: tokio::sync::Mutex::new(None),
            keep_warm: false,
            stopping: tokio::sync::watch::Sender::new(false),
            underway: tokio::sync::RwLock::new(()),
            launches: Launches::default(),
        }
    }

    /// A tab in a user context of its own, and its seat in a browser: one
    /// that runs other sessions, if these can share one (see
    /// [`gate::shares`]), or else one that is idle, or one launched for it.
    async fn tab(
        &self,
        options: &LaunchOptions,
        gated: bool,
        shares: bool,
    ) -> ToolResult<(Blank, Seat)> {
        let company = shares.then(|| Company {
            trusted: options.trusted.clone(),
            gated,
        });
        let Some(company) = company else {
            let (browser, before, blank) = self.untaken(options, gated).await?;
            let seat = self.seats.first(browser, None, before);
            return Ok((blank_in(&seat, blank, gated).await?, seat));
        };
        loop {
            let asked = Instant::now();
            let mut getting = self.getting.lock().await;
            let most = retire_after(options.browser);
            let Some(seat) = self.seats.join(&company, most) else {
                // One that failed while this waited would fail again, and each
                // that waits would wait for all before it.
                if let Some((_, why)) = getting.as_ref().filter(|(at, _)| *at >= asked) {
                    return Err(why.clone());
                }
                let got = self.untaken(options, gated).await;
                *getting = got.as_ref().err().map(|e| (Instant::now(), e.clone()));
                let (browser, before, blank) = got?;
                let seat = self.seats.first(browser, Some(company), before);
                // The others can open their tabs beside this one's.
                drop(getting);
                return Ok((blank_in(&seat, blank, gated).await?, seat));
            };
            drop(getting);
            if gone(seat.browser()).await {
                continue;
            }
            // One that cannot open a tab takes no more sessions: its seat is
            // dropped.
            let opening = Blank::open(seat.browser(), gated);
            if let Ok(Ok(blank)) = tokio::time::timeout(JOIN_CEILING, opening).await {
                return Ok((blank, seat));
            }
        }
    }

    /// A browser that runs no session, and how many it has served: an idle
    /// one that still answers, with the tab it opened ahead, or else a new
    /// one.
    async fn untaken(
        &self,
        options: &LaunchOptions,
        gated: bool,
    ) -> ToolResult<(Arc<Browser>, usize, Option<Blank>)> {
        loop {
            let warm = {
                let mut idle = self.idle.lock().expect("idle browsers lock");
                let fits = idle.iter().rposition(|w| w.trusted == options.trusted);
                fits.map(|at| idle.remove(at))
            };
            let Some(mut warm) = warm else {
                break;
            };
            if gone(&warm.browser).await {
                continue;
            }
            // The tab opened ahead is of the kind the last session had.
            if slips(warm.browser.kind()) && warm.spare.gated != gated {
                warm.spare.opening.shutdown().await;
                warm.spare = Spare::soon(&warm.browser, gated);
            }
            match tokio::time::timeout(REUSE_CEILING, warm.spare.take()).await {
                Ok(Ok(blank)) => return Ok((warm.browser, warm.served, Some(blank))),
                // In the background: a browser that hangs must not hold up
                // the session waiting for it to close.
                _ => drop(tokio::spawn(warm.close())),
            }
        }
        let browser = Arc::new(Browser::launch(options).await?);
        self.launches.add();
        Ok((browser, 0, None))
    }

    /// Stops for good: starts no more sessions, ends each session still
    /// running as a tool error, and closes every browser, so none outlives
    /// the process with its profile. Gives up native apps that are starting,
    /// and waits for those that are closing already.
    pub(crate) async fn shutdown(&self) {
        let idle = {
            let mut idle = self.idle.lock().expect("idle browsers lock");
            self.stopping.send_replace(true);
            std::mem::take(&mut *idle)
        };
        let mut closing = tokio::task::JoinSet::new();
        for warm in idle {
            closing.spawn(warm.close());
        }
        let running: Vec<Arc<Live>> = self
            .live
            .lock()
            .expect("session map lock")
            .drain()
            .map(|(_, live)| live)
            .collect();
        for live in running {
            let _ = live.writer.append(
                Stream::Log,
                None,
                json!({"tool_error": "the engine shut down before the session ended"}),
            );
            live.verdict.tool_error();
            let _ = self.finish(live, false).await;
        }
        while closing.join_next().await.is_some() {}
        drop(self.underway.write().await);
    }

    /// How many browsers these sessions have launched.
    pub(crate) fn launches(&self) -> Launches {
        self.launches.clone()
    }

    /// Whether tapes are replayed or recorded.
    pub(crate) fn tapes(&self) -> spul_world::gate::Mode {
        self.tapes
    }

    pub(crate) fn recording_tapes(self) -> Self {
        Browsers {
            tapes: spul_world::gate::Mode::Record,
            ..self
        }
    }

    /// Keeps an ended session's browser warm for the next session. The
    /// owner must call [`Browsers::shutdown`] before its process exits.
    pub(crate) fn keeping_warm(self) -> Self {
        Browsers {
            keep_warm: true,
            ..self
        }
    }

    pub(crate) fn finder(&self) -> Finder {
        self.finder.clone()
    }

    pub(crate) fn with_finder(self, finder: Finder) -> Self {
        Browsers { finder, ..self }
    }

    pub(crate) fn native_apps(&self) -> Option<Arc<dyn NativeApps>> {
        self.native.clone()
    }

    pub(crate) fn with_native_apps(self, apps: Arc<dyn NativeApps>) -> Self {
        Browsers {
            native: Some(apps),
            ..self
        }
    }

    /// The session's browser, held for the call: the daemon already makes
    /// a session's calls take turns, and this makes the engine's own work
    /// on a session (a remount after a build) wait its turn too.
    async fn get(&self, session: &Session) -> EngineResult<Held> {
        let live = self.live_of(&session.id).ok_or_else(|| {
            Error::new(
                ErrorKind::ToolError,
                format!("the engine has no app for session {}", session.id),
            )
        })?;
        Ok(Held::take(live).await)
    }

    fn live_of(&self, id: &str) -> Option<Arc<Live>> {
        self.live.lock().expect("session map lock").get(id).cloned()
    }

    /// Waits until the frame of `run`'s last action, if a session is still
    /// taking it, is on the timeline.
    pub(crate) async fn framed(&self, run: &str) {
        // Not the sessions themselves: one that ends meanwhile closes its tab
        // only as the last to hold it.
        let taking: Vec<Framing> = {
            let live = self.live.lock().expect("session map lock");
            let of_run = live.values().filter(|l| l.writer.run() == run);
            of_run.map(|l| l.framing.clone()).collect()
        };
        for framing in taking {
            framed(&framing).await;
        }
    }

    /// Whether a pass-through host answered any of the session's requests
    /// so far; `false` for a session with no browser.
    pub(crate) fn passed_through(&self, session: &Session) -> bool {
        self.live_of(&session.id).is_some_and(|live| {
            let page = live.writer.annotator.get().map(|a| a.passed_through());
            page.unwrap_or(false) || live.slice().is_some_and(|s| s.passed_through())
        })
    }

    /// Whether the session's app is a native one.
    pub(crate) fn is_native(&self, session: &Session) -> bool {
        self.live_of(&session.id)
            .is_some_and(|live| matches!(live.place, Place::Native(_)))
    }

    /// The session's requests so far, and the calls of the services behind it,
    /// that its tape did not record: each named with how it differs.
    pub(crate) fn unrecorded(&self, session: &Session) -> Vec<String> {
        let Some(live) = self.live_of(&session.id) else {
            return Vec::new();
        };
        let page = live.writer.annotator.get().map(|a| a.unrecorded());
        let mut all = page.unwrap_or_default();
        all.extend(live.slice().iter().flat_map(|s| s.unrecorded()));
        all
    }

    /// The tape entries that answered the session's requests so far, and
    /// the calls of the services behind it: empty for a session with no
    /// browser or no gate, `None` when its gate records.
    pub(crate) fn tape_entries(&self, session: &Session) -> Option<Vec<(String, u64)>> {
        let Some(live) = self.live_of(&session.id) else {
            return Some(Vec::new());
        };
        let mut entries = match live.writer.annotator.get() {
            Some(annotator) => annotator.tape_entries()?,
            None => Vec::new(),
        };
        if let Some(slice) = live.slice() {
            entries.extend(slice.tape_entries()?);
        }
        Some(entries)
    }

    /// Starts the session's browser and run, in what `world` is for its
    /// test. The run is of `code`, once that is known. `tape` names the test whose
    /// tape the session's requests are answered from (or recorded to).
    pub(crate) async fn start(
        &self,
        store: &Store,
        session: &Session,
        run: RunOptions,
        code: tokio::task::JoinHandle<CheckedOut>,
        (table, redactor): (Option<World>, Redactor),
        tape: Option<&str>,
    ) -> EngineResult<()> {
        let world = world::for_session(table.as_ref(), session.test.as_deref());
        // A fork only replays its test's tape: it never writes it.
        let tapes = if session.fork.is_some() {
            spul_world::gate::Mode::Replay
        } else {
            self.tapes
        };
        if let (Some(_), Some(world)) = (&self.native, &world) {
            world::check_native(world)?;
        }
        let Admitted {
            world,
            clock: session_clock,
            closed,
            recording,
            open,
        } = world::admit(session, world, tapes)?;
        if let Some(world) = &world {
            world::check_recorded_from(&self.root, world)?;
        }
        if let Some(apps) = &self.native {
            let seed = world.as_ref().and_then(|w| w.seed).unwrap_or(0);
            return self
                .start_native(
                    apps.as_ref(),
                    store,
                    session,
                    run,
                    code,
                    (&session_clock, seed, redactor),
                )
                .await;
        }
        // It may download one, which a shutdown stops and waits for.
        let options = {
            let _underway = self.underway.read().await;
            self.unless_stopping(self.finder.find()).await?
        };
        let device = world.as_ref().and_then(|w| w.device.clone());
        let world_cookies = world.as_ref().and_then(|w| w.cookies.clone());
        let options = LaunchOptions {
            trusted: match &device {
                Some(device) if spul_world::device::needs_trust(device) => {
                    let mut hosts = world::declared(&self.root)?;
                    hosts.extend(COMPONENT_ORIGIN.strip_prefix("http://").map(Into::into));
                    hosts
                }
                _ => Vec::new(),
            },
            page: device
                .as_ref()
                .and_then(|d| d.viewport.as_ref())
                .map(|v| (v.width, v.height)),
            ..options
        };
        let open_world = open;
        // What an open world's services answer is never taped.
        let services = world.as_ref().is_some_and(|w| w.slice.is_some());
        let mode = match services && open {
            true => spul_world::gate::Mode::Replay,
            false => tapes,
        };
        let gated = world.is_some() && (services || !open);
        let headers = world.as_ref().and_then(|w| w.headers.as_ref());
        if !gated && headers.is_some_and(|h| !h.is_empty()) {
            let what = "headers in a world whose network is open, but in front of a slice,";
            return Err(ToolError::NotImplemented(what).into());
        }
        let slice = match world.as_ref().and_then(|w| Some((w, w.slice.as_deref()?))) {
            Some((w, _)) if w.snapshot.is_some() => return Err(slice::SNAPSHOTS.into()),
            Some((world, name)) => {
                let started_at =
                    (mode == spul_world::gate::Mode::Record).then_some(&*run.started_at);
                Some(
                    Prepared::new(
                        (&self.root, &self.shared),
                        name,
                        tape,
                        (world, &redactor),
                        started_at,
                    )
                    .await?,
                )
            }
            None => None,
        };
        // Chrome first: a session that cannot start leaves no run behind,
        // since its caller never learns the run's id.
        self.starting()?;
        let shares = gate::shares(options.browser, mode) && !gate::reads_clipboard(world.as_ref());
        let (blank, seat) = self.tab(&options, gated, shares).await?;
        let Blank {
            tab,
            tree,
            idle,
            catcher,
        } = blank;
        let browser = tab.browser().clone();
        let set = async {
            if let Some(device) = &device {
                spul_world::device::emulate(tab.bidi(), tab.user_context(), device).await?;
                if device.touch == Some(true) {
                    tab.use_fingers();
                }
            }
            ToolResult::Ok(())
        };
        if let Err(e) = set.await {
            drop(browser);
            give_up(seat, tab, tree).await;
            return Err(e.into());
        }
        // Under a virtual clock the run clock is virtual time too (an
        // event's t is where the clock stood), so the run is not
        // nondeterministic for its wall clock.
        let mut run = run;
        CheckedOut {
            commit: run.commit,
            changed_from: run.changed_from,
        } = code.await.unwrap_or_default();
        run.platform = Some(Platform {
            name: PlatformName::Web,
            browser: Some(browser.kind().name().into()),
            version: None,
            form: None,
        });
        let clock = run_on(&session_clock, &mut run);
        let seed = world.as_ref().and_then(|w| w.seed).unwrap_or(0);
        let started_at = run.started_at.clone();
        let started = Instant::now();
        let run = Redacted::new(store.create_run(&session.run, run)?, redactor.clone());
        let writer = Arc::new(Tracked::new(run, seed));
        let recorder = Recorder::of_tab(&tab, writer.clone());
        let running = Mutex::new(None);
        let probes = async {
            if !closed.is_empty() {
                writer.append(Stream::Log, None, world::closed_hosts(&closed, recording))?;
            }
            record_start(&session_clock, clock.as_deref(), &started_at, &writer)?;
            // Ready before the page can ask them anything.
            let services = match slice {
                Some(slice) => {
                    let traced = Arc::downgrade(&writer);
                    let start_ms = clock.as_ref().map(|c| c.now_ms());
                    let behind = slice::Behind {
                        session: &session.id,
                        writer: writer.clone(),
                        redactor,
                        causes: Some(Box::new(move |trace| {
                            let writer = traced.upgrade()?;
                            let traces = writer.traces.lock().expect("traces lock");
                            traces.0.cause(trace)
                        })),
                        clock: start_ms.map(|ms| Arc::new(slice::Position::new(ms))),
                        open: false,
                        led: &self.led,
                        started,
                        settle_within: slice::SETTLE_CEILING,
                    };
                    let live = slice.raise(behind).await?;
                    let gate = live.gate();
                    *running.lock().expect("slice lock") = Some(live);
                    Some(gate)
                }
                None => None,
            };
            // Before any page loads: every request of the test is gated.
            let gate = async {
                let Some(world) = &world else {
                    return ToolResult::Ok(None);
                };
                let mut world = world.clone();
                if tape != session.test.as_deref() {
                    // A snapshot's own tape follows the world of the test
                    // it is named after, whichever test has it built.
                    let named = world::for_session(table.as_ref(), tape);
                    world.tapes = named.and_then(|w| w.tapes);
                }
                let gate =
                    SessionGate::start(&tab, &world, &self.root, tape, mode, &started_at, services)
                        .await?;
                if let Some(catcher) = &catcher {
                    gate.catch(catcher);
                }
                let _ = writer.annotator.set(gate.annotator());
                // Weak: the writer holds the gate's annotator.
                let traced = Arc::downgrade(&writer);
                gate.trace_requests(move |id| {
                    let writer = traced.upgrade()?;
                    let mut traces = writer.traces.lock().expect("traces lock");
                    traces.0.traceparent(id)
                });
                let waiting = Arc::downgrade(&writer);
                gate.on_decided(move || {
                    if let Some(writer) = waiting.upgrade() {
                        writer.decided();
                    }
                });
                Ok(Some(gate))
            };
            let preload = async {
                let Some(clock) = &clock else {
                    return ToolResult::Ok(None);
                };
                let id = tab
                    .add_preload_script(&clock_preload_script(&clock.probe_config()))
                    .await?;
                Ok(Some(tokio::sync::Mutex::new(id)))
            };
            // None needs another's answer, so the browser is asked for all
            // of them together.
            let (recorded, gate, preload) = tokio::join!(tab.record(), gate, preload);
            let gate = gate?;
            match recorded.and(preload) {
                Ok(preload) => EngineResult::Ok((preload, gate)),
                Err(e) => {
                    if let Some(gate) = gate {
                        gate.abandon().await;
                    }
                    Err(e.into())
                }
            }
        };
        let (clock_preload, gate) = match probes.await {
            Ok(probes) => probes,
            Err(e) => {
                let running = running.into_inner().expect("slice lock");
                if let Some(slice) = running.and_then(Arc::into_inner) {
                    slice.stop().await;
                }
                let _ = recorder.stop().await;
                let _ = writer.append(Stream::Log, None, json!({"tool_error": e.message}));
                let _ = writer.finish(RunOutcome::ToolError);
                drop(browser);
                give_up(seat, tab, tree).await;
                return Err(e);
            }
        };
        drop(browser);
        let page = Page {
            tab,
            tree,
            recorder,
            idle_preload: tokio::sync::Mutex::new(idle),
            clock_preload,
            _catcher: catcher,
            gated,
            seat,
            device,
            cookies: tokio::sync::Mutex::new(world_cookies),
            trusted: options.trusted,
        };
        let live = Live {
            started,
            clock,
            gate: tokio::sync::Mutex::new(gate),
            slice: running,
            open_world,
            ..Live::new(Place::Page(Box::new(page)), writer)
        };
        self.started(session, live).await
    }

    /// Starts the session's native app on its world's clock and seed, then
    /// its run: an app that does not start leaves none behind.
    async fn start_native(
        &self,
        apps: &dyn NativeApps,
        store: &Store,
        session: &Session,
        mut run: RunOptions,
        code: tokio::task::JoinHandle<CheckedOut>,
        (session_clock, seed, redactor): (&SessionClock, u32, Redactor),
    ) -> EngineResult<()> {
        let _underway = self.underway.read().await;
        self.starting()?;
        let starting = within(START_CEILING, "starting the native app", apps.start());
        let app = self.unless_stopping(starting).await?;
        let place = Place::Native(app);
        let clock = run_on(session_clock, &mut run);
        let started_at = run.started_at.clone();
        let mut writer = None;
        let result = async {
            let code = async { EngineResult::Ok(code.await.unwrap_or_default()) };
            CheckedOut {
                commit: run.commit,
                changed_from: run.changed_from,
            } = self.unless_stopping(code).await?;
            if let (Some(clock), Place::Native(app)) = (&clock, &place) {
                let app = Restarts(app.as_ref());
                self.unless_stopping(app.start_with(&clock.probe_config()))
                    .await?;
            }
            let run = Redacted::new(store.create_run(&session.run, run)?, redactor);
            let writer = &*writer.insert(Arc::new(Tracked::new(run, seed)));
            writer.declare_nondeterminism("network: a native app's is not gated")?;
            record_start(session_clock, clock.as_deref(), &started_at, writer)?;
            EngineResult::Ok(())
        };
        let result = result.await;
        match (result, writer) {
            (Ok(()), Some(writer)) => {
                let live = Live {
                    clock,
                    ..Live::new(place, writer)
                };
                self.started(session, live).await
            }
            (result, writer) => {
                let _ = place.stop().await;
                if let (Err(e), Some(writer)) = (&result, writer) {
                    let _ = writer.append(Stream::Log, None, json!({"tool_error": e.message}));
                    let _ = writer.finish(RunOutcome::ToolError);
                }
                result
            }
        }
    }

    /// Refuses a session once the engine is shutting down.
    fn starting(&self) -> EngineResult<()> {
        match *self.stopping.borrow() {
            true => Err(shutting_down()),
            false => Ok(()),
        }
    }

    /// `work` on starting a session, dropped once the engine shuts down.
    async fn unless_stopping<T, E: Into<Error>>(
        &self,
        work: impl Future<Output = Result<T, E>>,
    ) -> EngineResult<T> {
        let mut stopping = self.stopping.subscribe();
        tokio::select! {
            biased;
            _ = stopping.wait_for(|stopping| *stopping) => Err(shutting_down()),
            done = work => done.map_err(Into::into),
        }
    }

    /// Takes in a session that has started.
    async fn started(&self, session: &Session, live: Live) -> EngineResult<()> {
        let live = Arc::new(live);
        let late = {
            let mut all = self.live.lock().expect("session map lock");
            // Looked at again under the lock shutdown takes its sessions
            // under: one it did not see is ended here.
            let late = *self.stopping.borrow();
            if !late {
                all.insert(session.id.clone(), live.clone());
            }
            late
        };
        if late {
            let why = "the engine shut down as the session started";
            live.verdict.tool_error();
            let _ = live
                .writer
                .append(Stream::Log, None, json!({"tool_error": why}));
            let _ = self.finish(live, false).await;
            return Err(Error::new(ErrorKind::ToolError, why));
        }
        Ok(())
    }

    pub(crate) async fn end(&self, session: &Session) -> EngineResult<()> {
        let _underway = match self.is_native(session) {
            true => Some(self.underway.read().await),
            false => None,
        };
        let Some(live) = self
            .live
            .lock()
            .expect("session map lock")
            .remove(&session.id)
        else {
            return Ok(());
        };
        self.finish(live, true).await
    }

    /// Finishes a session taken out of the live map: its gate, recorder and
    /// run, then its tab, keeping its browser warm when the session ended
    /// cleanly.
    ///
    /// `whole` says whether it ended as its caller meant it to: only then is
    /// the tape of a page in front of services written.
    async fn finish(&self, live: Arc<Live>, mut whole: bool) -> EngineResult<()> {
        let mut clean = true;
        live.framed().await;
        // A slice is no longer listened to: what its services do as they
        // lose their callers is no part of the test.
        let slice = live.slice.lock().expect("slice lock").take();
        if let Some(slice) = &slice {
            slice.close().await;
        }
        // The gate first: it answers what it still holds, and the recorder
        // then writes those answers. A refused request fails the test, as
        // one its tape did not record can,
        // whether or not a check saw it.
        let gate = live.gate.lock().await.take();
        if let Some(gate) = gate {
            let finished = gate.finish().await;
            if finished.failed {
                live.verdict.fail();
            }
            for what in &finished.relies_on {
                let _ = live.writer.declare_nondeterminism(what);
            }
            for e in &finished.tool_errors {
                let _ = live
                    .writer
                    .append(Stream::Log, None, json!({"tool_error": e}));
            }
            if !finished.tool_errors.is_empty() {
                whole = false;
                live.verdict.tool_error();
                // Its intercept or data collector may still be in the
                // browser, which would hold up the next session's requests.
                clean = false;
            }
        }
        if let Some(slice) = slice {
            // All the page asked is on it now. A session that lost some of
            // it leaves the tape there is as it was, however its test went.
            if whole {
                slice.keep_tape().await;
            }
            match slice::alone(slice).await {
                Ok(slice) => live.verdict.and(slice.stop().await),
                Err(e) => {
                    let log = json!({"tool_error": e.message});
                    let _ = live.writer.append(Stream::Log, None, log);
                    live.verdict.tool_error();
                }
            }
        }
        let stopped = live.place.stop().await;
        if stopped.is_err() {
            live.verdict.tool_error();
        }
        let outcome = live.verdict.outcome();
        clean &= stopped.is_ok() && outcome != RunOutcome::ToolError;
        let finished = live.writer.finish(outcome);
        // The tree source holds the tab too; once it is gone this is the
        // last handle, so the tab's user context can be removed, with its
        // cookies and storage, and the browser kept warm for the next
        // session. Otherwise the user context is removed, and the browser
        // stopped, when the last handle drops.
        if let Ok(Live {
            place: Place::Page(page),
            ..
        }) = Arc::try_unwrap(live)
        {
            let Page {
                tab,
                tree,
                seat,
                gated,
                trusted,
                ..
            } = *page;
            drop(tree);
            if let Ok(tab) = Arc::try_unwrap(tab) {
                let browser = tab.browser().clone();
                let closed = tab.close().await;
                // The browser goes on for the others in it, if there are any.
                let Left::Nobody { served, clean } = seat.leave(clean && closed.is_ok()) else {
                    finished?;
                    return stopped.map_err(Into::into);
                };
                let reusable = self.keep_warm
                    && clean
                    && served < retire_after(browser.kind())
                    && !gone(&browser).await;
                let mut instead = None;
                let kept = reusable && {
                    // Under the lock that shutdown takes the idle list with.
                    let mut idle = self.idle.lock().expect("idle browsers lock");
                    let stopping = *self.stopping.borrow();
                    if !stopping && idle.len() == MAX_IDLE {
                        // One of another kind, which these sessions cannot use.
                        let other = idle.iter().position(|w| w.trusted != trusted);
                        instead = other.map(|at| idle.remove(at));
                    }
                    let keep = !stopping && idle.len() < MAX_IDLE;
                    if keep {
                        idle.push(Warm {
                            spare: Spare::soon(&browser, gated),
                            browser: browser.clone(),
                            trusted,
                            served,
                        });
                    }
                    keep
                };
                if let Some(other) = instead {
                    other.close().await;
                }
                if !kept {
                    close(browser).await;
                }
            }
        }
        finished?;
        stopped.map_err(Into::into)
    }

    pub(crate) async fn open(
        &self,
        session: &Session,
        params: AppOpenParams,
    ) -> EngineResult<AppOpenResult> {
        let live = self.get(session).await?;
        live.save_downloads().await?;
        live.opened.store(true, Ordering::SeqCst);
        if let Some(gate) = live.gate.lock().await.as_ref() {
            gate.opening_app(&params.url);
        }
        *live.app_url.lock().expect("app url lock") = Some(params.url.clone());
        *live.mounted.lock().await = None;
        live.writer.trace(|t| t.calling("open"));
        let result = async {
            let open = live.place.open(&params.url).await;
            open.map_err(|e| live.did_not_load(&params.url, e))?;
            let settled = live.settle(SettleFrom::Load, None).await?;
            // A page's own are on the run already: its recorder hears them.
            if let Place::Native(_) = live.place {
                for (level, text) in settled.logs {
                    let log = json!({"level": level, "text": text});
                    live.writer.append(Stream::Log, None, log)?;
                }
            }
            let (version, root) = live.place.tree().snapshot().await?;
            live.writer.append(
                Stream::Tree,
                None,
                json!({"root": root, "version": version}),
            )?;
            Ok(AppOpenResult { version })
        }
        .await;
        let result = live.unless_misled(result).await;
        live.end_trace().await;
        live.note(&result, |_| Outcome::Pass);
        result
    }

    pub(crate) async fn act(
        &self,
        session: &Session,
        params: ActPerformParams,
    ) -> EngineResult<ActPerformResult> {
        let live = self.get(session).await?;
        live.writer.trace(Traces::acting);
        live.save_downloads().await?;
        // What came between two actions is no doing of this one's.
        let _ = live.writer.take_downloads();
        let result = {
            // Only borrowed while the holder is taken: the gate stays free
            // for the rest of the session while the action runs.
            let holder = live.gate.lock().await.as_ref().map(SessionGate::holder);
            let front = live.front().await;
            let held;
            let app: &dyn App = match &live.place {
                Place::Page(page) => {
                    held = gate::HeldInput {
                        browser: page_of(&front, &page.tab),
                        gate: holder.as_ref().map(|h| h as &dyn gate::Holds),
                    };
                    &held
                }
                Place::Native(native) => native.app(),
            };
            let documents = live.documents();
            let soon = live.soon(&front, &documents);
            let done = Actor::new(app, live.place.tree(), live.writer.as_ref())
                .on_clock(soon.as_ref())
                .with(front.as_ref().map(|f| f as &dyn Beside))
                .in_repository(&self.root)
                .perform(&params)
                .await;
            match done {
                Ok(done) => live.settle_slice().await.map(|()| done),
                Err(e) => Err(live.unless_silent(explain(&front, e)).await),
            }
        };
        let result = live.unless_misled(result).await;
        live.end_trace().await;
        let result = result.and_then(|done: ActPerformResult| {
            Ok(ActPerformResult {
                downloads: Some(live.writer.take_downloads()?).filter(|d| !d.is_empty()),
                ..done
            })
        });
        live.note(&result, |r| r.outcome);
        let cause = live
            .writer
            .last_action
            .lock()
            .expect("last action lock")
            .take()
            .map(|seq| seq.to_string());
        // Evidence is best effort: the action's own result stands either way.
        if Live::fails(&result, |r| r.outcome) {
            let _ = live.evidence(cause.as_deref()).await;
        } else if result.is_ok() {
            live.frame_later(cause).await;
        }
        result
    }

    /// `app.lifecycle`: what happens to the app from outside it. Only the
    /// browser's back and forward, and its network, so far.
    pub(crate) async fn lifecycle(
        &self,
        session: &Session,
        params: AppLifecycleParams,
    ) -> EngineResult<AppLifecycleResult> {
        let live = self.get(session).await?;
        live.page("app.lifecycle for a native app")?;
        let sent = match params.event {
            Lifecycle::Back => Sent::Step(HistoryStep::Back, "back"),
            Lifecycle::Forward => Sent::Step(HistoryStep::Forward, "forward"),
            Lifecycle::Offline => Sent::Offline(true),
            Lifecycle::Online => Sent::Offline(false),
            Lifecycle::Reload => Sent::Reload,
            Lifecycle::InstallOver => return Err(not_on_web()),
            Lifecycle::Background
            | Lifecycle::Foreground
            | Lifecycle::Terminate
            | Lifecycle::OpenLink
            | Lifecycle::CloseTab
            | Lifecycle::Push => {
                let missing = ToolError::NotImplemented(
                    "app.lifecycle, but for back, forward, reload, offline and online,",
                );
                let result = Err(missing.into());
                live.note(&result, |_: &AppLifecycleResult| Outcome::Pass);
                return result;
            }
        };
        let result = send(&live, params.event, sent).await;
        let result = live.unless_misled(result).await;
        live.end_trace().await;
        live.note(&result, |_| Outcome::Pass);
        let cause = live
            .writer
            .last_action
            .lock()
            .expect("last action lock")
            .take()
            .map(|seq| seq.to_string());
        // Evidence is best effort: the event's own result stands either way.
        if Live::fails(&result, |_| Outcome::Pass) {
            let _ = live.evidence(cause.as_deref()).await;
        } else if result.is_ok() {
            live.frame_later(cause).await;
        }
        result
    }

    pub(crate) async fn tree(&self, session: &Session) -> EngineResult<(u64, Node)> {
        let live = self.get(session).await?;
        let result = live.place.tree().snapshot().await.map_err(Error::from);
        live.note(&result, |_| Outcome::Pass);
        result
    }

    pub(crate) async fn assert_state(
        &self,
        session: &Session,
        params: AssertStateParams,
    ) -> EngineResult<AssertResult> {
        let live = self.get(session).await?;
        let result = match params.expect.url.is_some() {
            true => {
                let page = live.page("checking the address of a native app")?;
                if !live.opened.load(Ordering::SeqCst) {
                    // What a restored snapshot left there is not the app's.
                    let result = Err(Error::new(
                        ErrorKind::NotActionable,
                        "the app has opened no page, so there is no address to check",
                    ));
                    live.note(&result, |r: &AssertResult| r.outcome);
                    return result;
                }
                let address = page.tab.address().await;
                address
                    .map_err(Error::from)
                    .and_then(|url| spul_act::assert_url(&url, &params))
            }
            false => actor(&live).assert_state(&params).await,
        };
        let result = live.with_refusals(result).await;
        let result = live.unless_misled(result).await;
        live.note(&result, |r| r.outcome);
        with_evidence(&live, result).await
    }

    pub(crate) async fn assert_history(
        &self,
        store: &Store,
        session: &Session,
        params: AssertHistoryParams,
    ) -> EngineResult<AssertResult> {
        let live = self.get(session).await?;
        let mut matchers = std::iter::once(&params.subject).chain(&params.other);
        let native = matches!(live.place, Place::Native(_));
        let unheard =
            |m: &EventMatcher| !matches!(m.stream, Stream::Action | Stream::Tree | Stream::Frame);
        let result = if native && matchers.clone().any(unheard) {
            // The run has none of its requests, and only the logs it sent
            // while Spul waited for it: a `never` would pass whatever it did.
            let what = "checks on a stream other than action, tree and frame for a native app";
            Err(ToolError::NotImplemented(what).into())
        } else if let Some(slice) = live.slice() {
            slice
                .records(&params)
                .and_then(|()| spul_act::assert_history(store, &session.run, &params))
        } else if matchers.any(|m| m.stream == Stream::Service) {
            // Its `never` would pass whatever a service did.
            let what = "checks on the service stream in a session whose test's world names no \
                        slice, so that its run records no services";
            Err(ToolError::NotImplemented(what).into())
        } else {
            spul_act::assert_history(store, &session.run, &params)
        };
        let result = live.with_refusals(result).await;
        let result = live.unless_misled(result).await;
        live.note(&result, |r| r.outcome);
        with_evidence(&live, result).await
    }
}

impl Browsers {
    /// `http.send`, to a service behind the page.
    pub(crate) async fn http_send(
        &self,
        session: &Session,
        params: HttpSendParams,
    ) -> EngineResult<HttpSendResult> {
        let live = self.get(session).await?;
        live.page("http.send for a native app")?;
        let slice = live.slice().ok_or_else(|| {
            Error::new(
                ErrorKind::InvalidParams,
                "http.send sends to a service of the test's slice, and the test's world names \
                 none: set slice in [world] or in one of its overrides",
            )
        })?;
        live.writer.trace(|t| t.calling_as(slice.next_send()));
        let mut result = slice.http_send(params).await;
        if result.is_ok() {
            // A page that waits for news may have had it.
            let settled = live.settle_here().await;
            live.note(&settled, |_| Outcome::Pass);
            result = settled.and(result);
        }
        live.end_trace().await;
        // It is no action of the page's, for a frame to be the end of.
        live.writer
            .last_action
            .lock()
            .expect("last action lock")
            .take();
        result
    }

    /// `snapshot.save`: the browser state of the session's user context,
    /// kept under the key's id.
    pub(crate) async fn snapshot_save(
        &self,
        store: &Store,
        session: &Session,
        params: SnapshotSaveParams,
    ) -> EngineResult<SnapshotInfo> {
        let live = self.get(session).await?;
        let tab = &live.page("snapshot.save for a native app")?.tab;
        if live.slice().is_some() {
            return Err(slice::SNAPSHOTS.into());
        }
        let result = async {
            let state = spul_world::snapshot::capture(tab.bidi(), tab.user_context()).await?;
            let bytes = serde_json::to_vec(&state).map_err(|e| {
                ToolError::Internal(format!("cannot write snapshot {}: {e}", params.name))
            })?;
            let info = SnapshotInfo {
                id: params.key().id(),
                name: params.name.clone(),
                blob: store.blobs().put(&bytes)?.0,
                bytes: bytes.len() as u64,
                databases: None,
            };
            crate::snapshots::put(store, self.tapes, &info)?;
            Ok(info)
        }
        .await;
        live.note(&result, |_| Outcome::Pass);
        result
    }

    /// `snapshot.restore`: replaces the browser state of the session's
    /// user context with a saved snapshot, before the app opens, and
    /// records `snapshot.restored` on the run. An unsaved snapshot is
    /// `not_found`, which says nothing about the app.
    pub(crate) async fn snapshot_restore(
        &self,
        store: &Store,
        session: &Session,
        params: SnapshotRestoreParams,
    ) -> EngineResult<SnapshotInfo> {
        let live = self.get(session).await?;
        let page = live.page("snapshot.restore for a native app")?;
        if live.slice().is_some() {
            return Err(slice::SNAPSHOTS.into());
        }
        if live.opened.load(Ordering::SeqCst) {
            return Err(Error::new(
                ErrorKind::InvalidParams,
                "snapshot.restore comes before app.open: this session has opened the app",
            ));
        }
        let (info, bytes) = match crate::snapshots::get(store, self.tapes, &params.id) {
            Ok(found) => found,
            // An unsaved snapshot says nothing about the app; one Spul
            // cannot read is the tool's.
            Err(e) => {
                if e.data.kind != ErrorKind::NotFound {
                    live.note::<()>(&Err(e.clone()), |_| Outcome::Pass);
                }
                return Err(e);
            }
        };
        let result = async {
            let state: SnapshotState = serde_json::from_slice(&bytes).map_err(|e| {
                ToolError::Internal(format!("snapshot {} is not a snapshot state: {e}", info.id))
            })?;
            live.writer.quiet.store(true, Ordering::SeqCst);
            let restored = without_probes(&live, page, async {
                spul_world::snapshot::restore(
                    page.tab.bidi(),
                    page.tab.user_context(),
                    page.tab.context(),
                    &state,
                )
                .await
            })
            .await;
            let restored = match restored {
                Ok(()) => page.tab.app_comes_next().await,
                failed => failed,
            };
            // Every event the restore caused is in before the run hears
            // again: the recorder handles this after them.
            let body = SnapshotRestoredBody::new(&info.name, &info.id, &info.blob, info.bytes);
            let body = serde_json::to_value(&body)
                .map_err(|e| ToolError::Internal(format!("cannot write a restore record: {e}")));
            let recorded = match (restored, body) {
                (Ok(()), Ok(body)) => page.recorder.action(body).await.map(drop),
                (Err(e), _) | (_, Err(e)) => {
                    page.recorder.set_cause(None).await;
                    Err(e)
                }
            };
            live.writer.quiet.store(false, Ordering::SeqCst);
            recorded?;
            Ok(info.clone())
        }
        .await;
        live.note(&result, |_| Outcome::Pass);
        result
    }

    /// `clock.advance`: moves a virtual clock and settles, then has new
    /// documents start where the clock is. That is done whether or not the
    /// advance succeeded, since a page that did not settle has still moved.
    /// A real clock cannot be moved: that is the caller's mistake.
    pub(crate) async fn clock_advance(
        &self,
        session: &Session,
        params: ClockAdvanceParams,
    ) -> EngineResult<ClockAdvanceResult> {
        let live = self.get(session).await?;
        let (Some(clock), Some(documents)) = (&live.clock, live.documents()) else {
            return Err(real_clock(&live.place));
        };
        live.save_downloads().await?;
        // What the timers that fall due lead to.
        live.writer.trace(|t| t.calling("clock"));
        let front = live.front().await;
        let result = clock
            .advance_beside(
                live.app(&front),
                live.writer.as_ref(),
                &params,
                LOAD_CEILING,
                front.as_ref().map(|f| f as &dyn Beside),
                Some(documents.as_ref()),
            )
            .await
            .map_err(|e| explain(&front, e));
        drop(front);
        live.end_trace().await;
        let replaced = documents.start_with(&clock.probe_config()).await;
        let result = match (result, replaced) {
            (Ok(_), Err(e)) => Err(e),
            (Err(e), Err(lost)) => {
                // The advance's own error is the answer; keep this one too.
                let why = format!(
                    "the app may start at the wrong time when it next opens: {}",
                    lost.message
                );
                let _ = live
                    .writer
                    .append(Stream::Log, None, json!({"tool_error": why}));
                Err(e)
            }
            (result, Ok(())) => result,
        };
        live.note(&result, |_| Outcome::Pass);
        result
    }

    /// `clock.now`: a virtual clock as the page's probe reads it, or a
    /// real one from the system clock, with `t` since the session started.
    pub(crate) async fn clock_now(&self, session: &Session) -> EngineResult<ClockState> {
        let live = self.get(session).await?;
        let front = live.front().await;
        let result = match &live.clock {
            Some(clock) => {
                let beside = front.as_ref().map(|f| f as &dyn Beside);
                clock.now_beside(live.place.app(), beside).await
            }
            None => Ok(ClockState {
                mode: ClockMode::Real,
                t: u64::try_from(live.started.elapsed().as_nanos()).unwrap_or(u64::MAX),
                wall_ms: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0.0, |d| d.as_secs_f64() * 1000.0),
                pending: 0,
                next_due: None,
            }),
        };
        live.note(&result, |_| Outcome::Pass);
        result
    }
}

/// Where a component's harness page opens when the session has not opened
/// an app: an origin nothing serves but the world.
pub(crate) const COMPONENT_ORIGIN: &str = "http://components.test";

/// Mounts `props` with the harness page's `__spulMount`, after marking an
/// input so settling waits for what the mount starts. Answers JSON text:
/// `{}` once mounted, `{error}` when the harness threw, or `{missing}`
/// when the page has no probe or never loaded its modules.
const MOUNT: &str = "async (props) => {\
    if (typeof globalThis.__spulProbe?.call !== 'function') \
      return JSON.stringify({ missing: 'the harness page has no probe' });\
    if (typeof globalThis.__spulMount !== 'function') \
      return JSON.stringify({ missing: 'the harness page did not load its modules' });\
    await globalThis.__spulProbe.call({ type: 'mark' });\
    try {\
      await globalThis.__spulMount(JSON.parse(props));\
      return JSON.stringify({});\
    } catch (e) {\
      return JSON.stringify({ error: e instanceof Error ? e.message : String(e) });\
    }\
  }";

impl Browsers {
    /// `component.mount`: opens the component's harness page on the app's
    /// origin, served by the session's world, unless the same page is
    /// already open at the same build, then mounts `props` with the
    /// harness and answers once the page has settled. The mount is
    /// recorded on the action stream before the harness runs it.
    pub(crate) async fn component_mount(
        &self,
        session: &Session,
        params: ComponentMountParams,
        built: Built,
    ) -> EngineResult<ComponentMountResult> {
        let live = self.get(session).await?;
        mount(&live, params.props.unwrap_or_default(), &built).await
    }

    /// Whether the session can have a component mounted: its world must
    /// gate its network, since the world serves the harness page.
    pub(crate) async fn mountable(&self, session: &Session) -> EngineResult<()> {
        let live = self.get(session).await?;
        live.page("component.mount for a native app")?;
        let why = if live.open_world {
            "the session's world is open (network = \"open\"), so nothing serves the harness page: \
             component.mount needs the [world] to gate the network"
        } else if live.gate.lock().await.is_none() {
            "component.mount serves the harness page through the session's world, and this \
             session has none: give spul.toml a [world] table"
        } else {
            return Ok(());
        };
        Err(ToolError::Internal(why.into()).into())
    }

    /// The sessions whose page holds component `name` mounted from another
    /// build than `hash`, with the props it was mounted with.
    pub(crate) async fn stale_mounts(
        &self,
        name: &str,
        hash: &str,
    ) -> Vec<(String, serde_json::Map<String, Value>)> {
        let live: Vec<(String, Arc<Live>)> = self
            .live
            .lock()
            .expect("session map lock")
            .iter()
            .map(|(id, l)| (id.clone(), l.clone()))
            .collect();
        let mut out = Vec::new();
        for (id, l) in live {
            if let Some(m) = l.mounted.lock().await.as_ref() {
                if m.component == name && m.hash != hash {
                    out.push((id, m.props.clone()));
                }
            }
        }
        out
    }

    /// Mounts `built` again in session `id`'s page with `props`, as a
    /// `component.mount` the session made: after a rebuild, the page is
    /// opened afresh and shows the new code. A session that has ended
    /// since is left alone.
    pub(crate) async fn remount(
        &self,
        id: &str,
        props: serde_json::Map<String, Value>,
        built: &Built,
    ) -> EngineResult<()> {
        match self.live_of(id) {
            Some(live) => mount(&*Held::take(live).await, props, built)
                .await
                .map(drop),
            None => Ok(()),
        }
    }
}

/// See [`Browsers::component_mount`].
async fn mount(
    live: &Live,
    props: serde_json::Map<String, Value>,
    built: &Built,
) -> EngineResult<ComponentMountResult> {
    let page = live.page("component.mount for a native app")?;
    let tab = &page.tab;
    let origin = live
        .app_url
        .lock()
        .expect("app url lock")
        .as_deref()
        .and_then(origin_of)
        .unwrap_or_else(|| COMPONENT_ORIGIN.to_owned());
    let url = format!("{origin}{}", page_url(&built.name));
    let result = async {
        {
            let gate = live.gate.lock().await;
            let gate = gate.as_ref().ok_or_else(|| {
                ToolError::Internal(
                    "component.mount serves the harness page through the session's world, \
                     and this session has none: give spul.toml a [world] table"
                        .into(),
                )
            })?;
            // Not the app's origin: an app opened later keeps its own.
            gate.serve(built.fixtures(&origin));
        }
        page.expect(&url).await?;
        live.opened.store(true, Ordering::SeqCst);
        let mut mounted = live.mounted.lock().await;
        let body = ComponentMountedBody {
            source: SpulSource::Spul,
            event: ComponentMountedEvent::ComponentMounted,
            component: built.name.clone(),
            props: props.clone(),
        };
        live.writer.trace(Traces::acting);
        let seq = live.writer.append(Stream::Action, None, to_body(&body)?)?;
        let cause = seq.to_string();
        let here = Mounted {
            component: built.name.clone(),
            hash: built.hash.clone(),
            props: props.clone(),
        };
        let same_page = mounted
            .as_ref()
            .is_some_and(|m| m.component == here.component && m.hash == here.hash);
        if !same_page {
            *mounted = None;
            let there = tab.navigate(&url).await;
            there.map_err(|e| live.did_not_load(&url, e))?;
            live.settle(SettleFrom::Load, Some(&cause)).await?;
        }
        // The page holds it whether or not the harness takes the props,
        // so a later mount remounts in place.
        *mounted = Some(here);
        let reply = tab
            .bidi()
            .command(
                "script.callFunction",
                json!({
                    "functionDeclaration": MOUNT,
                    "arguments": [{"type": "string", "value": Value::Object(props.clone()).to_string()}],
                    "target": {"context": tab.context()},
                    "awaitPromise": true,
                }),
            )
            .await
            .map_err(ToolError::from)?;
        let text = reply["result"]["value"].as_str().ok_or_else(|| {
            ToolError::Internal(format!("mounting the component answered {reply}"))
        })?;
        let answer: Value = serde_json::from_str(text)
            .map_err(|e| ToolError::Internal(format!("mounting the component: {e}")))?;
        if let Some(missing) = answer["missing"].as_str() {
            *mounted = None;
            return Err(ToolError::Internal(format!("{missing} ({url})")).into());
        }
        if let Some(error) = answer["error"].as_str() {
            let text = format!("the harness could not mount component {}: {error}", built.name);
            live.writer.append(
                Stream::Log,
                Some(&cause),
                json!({"level": "error", "text": text, "source": "spul"}),
            )?;
            return Err(Error::new(ErrorKind::NotActionable, text));
        }
        live.settle(SettleFrom::Input { inputs: 1 }, Some(&cause)).await?;
        let (version, root) = live.place.tree().snapshot().await?;
        live.writer.append(
            Stream::Tree,
            Some(&cause),
            json!({"root": root, "version": version}),
        )?;
        Ok(ComponentMountResult {
            version,
            url: url.clone(),
            seq,
        })
    }
    .await;
    let result = live.unless_misled(result).await;
    live.end_trace().await;
    live.note(&result, |_| Outcome::Pass);
    let cause = live
        .writer
        .last_action
        .lock()
        .expect("last action lock")
        .take()
        .map(|seq| seq.to_string());
    // Evidence is best effort: the mount's own result stands either way.
    if Live::fails(&result, |_| Outcome::Pass) {
        let _ = live.evidence(cause.as_deref()).await;
    } else if result.is_ok() {
        live.frame_later(cause).await;
    }
    result
}

/// A lifecycle event that Spul can send a page.
enum Sent {
    /// One step in the browser's history, and what it is called.
    Step(HistoryStep, &'static str),
    /// The page is loaded again.
    Reload,
    /// Whether the app has no network from now on.
    Offline(bool),
}

/// Sends the page a lifecycle event, and settles.
async fn send(live: &Live, kind: Lifecycle, sent: Sent) -> EngineResult<AppLifecycleResult> {
    let tab = &live.page("app.lifecycle for a native app")?.tab;
    let body = LifecycleBody {
        source: SpulSource::Spul,
        event: LifecycleEvent::Lifecycle,
        kind,
        url: None,
        payload: None,
    };
    live.writer.trace(Traces::acting);
    let seq = live.writer.append(Stream::Action, None, to_body(&body)?)?;
    let cause = seq.to_string();
    let failed = |why: String| Error::new(ErrorKind::NotActionable, why);
    let nowhere = |name| {
        failed(format!(
            "there is no page to go {name} to in the app's history"
        ))
    };
    // What a restored snapshot left in the tab is not the app's.
    let opened = live.opened.load(Ordering::SeqCst);
    let mut before_the_app = None;
    let mut from = SettleFrom::Lifecycle;
    let mut reloaded = None;
    match sent {
        Sent::Step(_, name) if !opened => return Err(nowhere(name)),
        Sent::Reload if !opened => {
            return Err(failed("the app has opened no page to load again".into()));
        }
        Sent::Offline(_) if !opened => {
            let why = "there is no app yet to lose or get back its network: open it first";
            return Err(failed(why.into()));
        }
        Sent::Step(step, name) => match tab.traverse_history(step).await? {
            Traversed::NoStep => return Err(nowhere(name)),
            Traversed::BeforeTheApp => before_the_app = Some(name),
            _ => {}
        },
        Sent::Reload => {
            if live.offline.load(Ordering::SeqCst) && tab.reload_passes_a_worker().await? {
                let what = "loading an offline app with a service worker again, in Firefox,";
                return Err(ToolError::NotImplemented(what).into());
            }
            // For what to say if it does not come.
            let url = tab.address().await?;
            // No component is mounted afterwards, even if no page comes.
            *live.mounted.lock().await = None;
            let again = tab.reload().await;
            again.map_err(|e| live.did_not_load(&url, e))?;
            reloaded = Some(url);
            from = SettleFrom::Load;
        }
        Sent::Offline(offline) => {
            if let Some(gate) = live.gate.lock().await.as_ref() {
                gate.set_offline(offline);
            }
            tab.set_offline(offline).await?;
            live.offline.store(offline, Ordering::SeqCst);
        }
    }
    let mut settled = live.settle(from, Some(&cause)).await?;
    if before_the_app.is_some() {
        tab.traverse_history(HistoryStep::Forward).await?;
        settled = live.settle(SettleFrom::Lifecycle, Some(&cause)).await?;
    }
    if settled.navigated {
        // Of a harness page that comes back, Spul no longer knows what is
        // mounted in it.
        *live.mounted.lock().await = None;
    }
    for (level, text) in settled.logs {
        let log = json!({"level": level, "text": text});
        live.writer.append(Stream::Log, Some(&cause), log)?;
    }
    let (version, root) = live.place.tree().snapshot().await?;
    live.writer.append(
        Stream::Tree,
        Some(&cause),
        json!({"root": root, "version": version}),
    )?;
    if let Some(name) = before_the_app {
        return Err(nowhere(name));
    }
    if let Some(url) = reloaded {
        let came = tab.loaded().await;
        came.map_err(|e| live.did_not_load(&url, e))?;
    }
    Ok(AppLifecycleResult { version, seq })
}

/// The error for an event that the web has none of.
fn not_on_web() -> Error {
    let mut error = Error::new(
        ErrorKind::InvalidParams,
        "a page is not installed, so there is no install_over on the web",
    );
    let has = Lifecycle::ALL.into_iter();
    let has = has.filter(|event| *event != Lifecycle::InstallOver);
    let name = |event| json!(event).as_str().map(str::to_owned);
    let choices = has.filter_map(name).map(|value| Choice {
        value,
        detail: None,
    });
    error.data.choices = Some(choices.collect());
    error
}

/// The origin of `url` (`scheme://host[:port]`), when it has a network one.
fn origin_of(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    if !matches!(scheme, "http" | "https") {
        return None;
    }
    let host = rest.split(['/', '?', '#']).next()?;
    (!host.is_empty()).then(|| format!("{scheme}://{host}"))
}

/// Runs `work` with the idle and clock probes out of new documents, then
/// puts them back (the clock's at where the clock is), so the pages `work`
/// loads send nothing a later settle could take for the app's. The tree
/// probe stays: it only reports versions, which settling ignores.
async fn without_probes<T>(
    live: &Live,
    page: &Page,
    work: impl std::future::Future<Output = ToolResult<T>>,
) -> ToolResult<T> {
    let tab = page.tab.as_ref();
    let mut idle = page.idle_preload.lock().await;
    let mut clock = match (&live.clock, &page.clock_preload) {
        (Some(clock), Some(id)) => Some((clock, id.lock().await)),
        _ => None,
    };
    tab.remove_preload_script(&idle).await?;
    let clock_out = match &clock {
        Some((_, id)) => tab.remove_preload_script(id).await,
        None => Ok(()),
    };
    let result = match &clock_out {
        Ok(()) => work.await,
        Err(e) => Err(e.clone()),
    };
    // Put back whatever was taken out, whatever happened.
    let back = async {
        *idle = tab.add_preload_script(&idle_preload_script()).await?;
        if let (Some((clock, id)), Ok(())) = (&mut clock, &clock_out) {
            **id = tab
                .add_preload_script(&clock_preload_script(&clock.probe_config()))
                .await?;
        }
        ToolResult::Ok(())
    }
    .await;
    let value = result?;
    back?;
    Ok(value)
}

/// Registers `source` in place of the preload script `id` names, and
/// updates `id`. Exactly one of the two stays registered: the new one, or,
/// if the old one cannot be removed, the old one, so no document ever
/// installs the clock probe twice.
async fn replace_preload(
    browser: &dyn BrowserSession,
    id: &mut String,
    source: &str,
) -> ToolResult<()> {
    let new = browser.add_preload_script(source).await?;
    match browser.remove_preload_script(id).await {
        Ok(()) => {
            *id = new;
            Ok(())
        }
        Err(e) => match browser.remove_preload_script(&new).await {
            Ok(()) => Err(e),
            Err(again) => Err(ToolError::Internal(format!(
                "two clock preloads are registered: {e}; {again}"
            ))),
        },
    }
}

/// The run clock under a virtual clock: nanoseconds from the clock's start
/// to where it stands, the space `clock.advance` reports in.
struct RunClock {
    clock: Arc<VirtualClock>,
    start_ms: f64,
}

/// Puts `run` on the session's clock, if that is virtual, and gives it.
fn run_on(session: &SessionClock, run: &mut RunOptions) -> Option<Arc<VirtualClock>> {
    let SessionClock::Virtual(config) = session else {
        return None;
    };
    let clock = VirtualClock::new(config.start_ms, config.seed).with_soon_ms(config.soon_ms);
    let clock = Arc::new(clock);
    run.clock = Some(Box::new(RunClock {
        clock: clock.clone(),
        start_ms: config.start_ms,
    }));
    Some(clock)
}

/// Records the clock a run that began at `started_at` starts on, if its
/// world says.
fn record_start(
    session: &SessionClock,
    clock: Option<&VirtualClock>,
    started_at: &str,
    writer: &Tracked,
) -> ToolResult<()> {
    let start = match (clock, session) {
        (Some(clock), SessionClock::Virtual(config)) => clock.start_body(&config.wall),
        (_, SessionClock::Real) => ClockBody::Start {
            mode: ClockMode::Real,
            wall: started_at.to_owned(),
            seed: None,
        },
        _ => return Ok(()),
    };
    writer.append(Stream::Clock, None, to_body(&start)?)?;
    Ok(())
}

impl spul_timeline::Clock for RunClock {
    fn now(&self) -> u64 {
        ((self.clock.now_ms() - self.start_ms).max(0.0) * 1e6).round() as u64
    }
}

fn real_clock(place: &Place) -> Error {
    let world = match place {
        Place::Page(_) => "a [world] table in spul.toml",
        Place::Native(_) => "a [world] table with network = \"open\" in spul.toml",
    };
    let message = format!("this session's clock is real; {world} runs sessions on a virtual clock");
    Error::new(ErrorKind::InvalidParams, message)
}

fn to_body(value: &impl serde::Serialize) -> ToolResult<Value> {
    serde_json::to_value(value)
        .map_err(|e| ToolError::Internal(format!("cannot write a clock event: {e}")))
}

/// A failed check names the frame and tree it failed on, after any events
/// it already named; a failed lookup leaves them as the run's last events.
impl Live {
    /// Fails a passing check when the app made requests that fail the test,
    /// such as those nothing in `[world]` answers, since the last check that
    /// said so: the test fails with their names (`spec/world.md`).
    async fn with_refusals(
        &self,
        result: EngineResult<AssertResult>,
    ) -> EngineResult<AssertResult> {
        let Ok(mut assert) = result else {
            return result;
        };
        if let Some(slice) = self.slice() {
            slice.with_refusals(&mut assert);
        }
        if let Some(gate) = self.gate.lock().await.as_ref() {
            let (refused, unrecorded) = (gate.refused(), gate.unrecorded().await);
            self.told.fail(&mut assert, &refused, &unrecorded);
        }
        Ok(assert)
    }
}

impl Live {
    /// `error`, unless the page did not settle because its browser answers
    /// nothing any more. That browser is given up, so nothing else waits for it.
    async fn unless_silent(&self, error: Error) -> Error {
        let Place::Page(page) = &self.place else {
            return error;
        };
        if error.data.kind != ErrorKind::NotIdle {
            return error;
        }
        match page.tab.browser().silent().await {
            Some(silent) => silent.into(),
            None => error,
        }
    }

    /// Why the page at `url` did not load. For want of an answer, as each
    /// browser says it, that is the app's failure if it is offline.
    fn did_not_load(&self, url: &str, why: ToolError) -> Error {
        let said = why.to_string();
        let unanswered = said.contains("net::ERR_") || said.contains("NS_ERROR_");
        if !unanswered || !self.offline.load(Ordering::SeqCst) {
            return why.into();
        }
        let why = format!("the app is offline, and {url} did not load");
        Error::new(ErrorKind::NotActionable, why)
    }

    /// Spul's error in the place of any answer once a request got past the
    /// gate (`spec/world.md`), or Spul could not answer one, of the page or of
    /// its services: the page shows what the real network or that error made
    /// of it, so nothing seen there passes or fails the app.
    async fn unless_misled<T>(&self, result: EngineResult<T>) -> EngineResult<T> {
        if let Some(why) = self
            .gate
            .lock()
            .await
            .as_ref()
            .and_then(SessionGate::misled)
        {
            return Err(why.into());
        }
        match self.slice().and_then(|slice| slice.unanswered()) {
            Some(why) => Err(ToolError::Internal(why).into()),
            None => result,
        }
    }
}

async fn with_evidence(
    live: &Live,
    result: EngineResult<AssertResult>,
) -> EngineResult<AssertResult> {
    if !Live::fails(&result, |r| r.outcome) {
        return result;
    }
    let seen = live.evidence(None).await;
    let mut result = result;
    if let (Ok(assert), Ok(seqs)) = (&mut result, seen) {
        assert.events.get_or_insert_with(Vec::new).extend(seqs);
    }
    result
}

fn actor(live: &Live) -> Actor<'_> {
    Actor::new(live.place.app(), live.place.tree(), live.writer.as_ref())
}
