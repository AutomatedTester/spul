//! A daemon-owned headless browser, driven over WebDriver BiDi.
//!
//! Spul drives three browsers, chosen by [`BrowserKind`]:
//!
//! - **Chrome**: [`Browser::launch`] starts chromedriver and opens a
//!   BiDi-only session on its `ws://…/session` endpoint (no WebDriver
//!   classic HTTP).
//! - **Edge**: the same with msedgedriver, which is Microsoft's build of
//!   chromedriver.
//! - **Firefox**: Firefox speaks BiDi itself, so [`Browser::launch`] starts
//!   it with its own BiDi server (`--remote-debugging-port`) and opens a
//!   BiDi-only session there. geckodriver offers no BiDi-only session, so
//!   it is needed only for clients that start their session over classic
//!   WebDriver HTTP (see `classic.rs`).
//!
//! Either way the session drives the first top-level browsing context.
//!
//! # The probe contract, as the browser side sees it
//!
//! - [`BrowserSession::add_preload_script`] takes a JavaScript function
//!   declaration. It runs before any page script on every load and is
//!   called with one argument: a function that sends a message to the
//!   daemon on the `spul.probe` BiDi channel ([`PROBE_CHANNEL`]). Each
//!   message is a plain object matching `ProbeMessage` in the protocol
//!   schema.
//! - [`BrowserSession::probe_call`] calls
//!   `globalThis.__spulProbe.call(command)` in the page and returns what it
//!   returns (or resolves to), which must be JSON-serialisable.

use std::{
    fmt,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use async_trait::async_trait;
use base64::Engine as _;
use serde_json::{json, Map, Value};
use spul_protocol::{
    protocol::{MarkReason, ProbeCommand, ProbeMessage},
    tool::{ToolError, ToolResult},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, BufReader},
    process::{Child, Command},
    sync::{mpsc, Mutex},
    time::timeout,
};

use crate::{
    bidi::{Awaited, BidiClient, BidiError, BidiEvent},
    files::{self, FileDialog, FileDialogs, FILE_DIALOG_OPENED},
    history::{History, HistoryStep, Traversed},
    leaving::{self, Navigations},
    offline,
    on_demand::{self, Imports, Lane, News, Round},
    stand_in,
    tabs::{self, Tabs, CONTEXT_DESTROYED},
    BrowserSession, Snapshot,
};

#[cfg_attr(windows, path = "browser/system_windows.rs")]
#[cfg_attr(not(windows), path = "browser/system_unix.rs")]
mod system;

pub(crate) use system::keep_profile_in;
use system::{
    end_processes_naming, end_started_by, is_alive, signal, still_named, Users, PROFILE_FREE,
};

/// The BiDi channel the in-page probe sends on. Matches `CHANNEL` in
/// `probe/web`.
pub const PROBE_CHANNEL: &str = "spul.probe";

/// Calls the probe's hook with a command passed as JSON text and returns
/// its reply as JSON text, so no value is cut short by BiDi's
/// serialisation depth. The promise is an async function's, and so the
/// browser's own even where a page has replaced `Promise`, as zone.js does:
/// Firefox does not wait for any other.
const PROBE_CALL: &str = "async (json) => {\
    if (typeof globalThis.__spulProbe?.call !== 'function') \
      throw new Error('there is no probe in this document');\
    const reply = await globalThis.__spulProbe.call(JSON.parse(json));\
    return JSON.stringify(reply === undefined ? null : reply);\
    }";

/// The same for a frame, with null from one that has no probe.
const PROBE_CALL_FRAME: &str = "async (json) => {\
    if (typeof globalThis.__spulProbe?.call !== 'function') return null;\
    const reply = await globalThis.__spulProbe.call(JSON.parse(json));\
    return JSON.stringify(reply === undefined ? null : reply);\
    }";

/// Asks the probe for its tree, and gives with it the windows of the frames
/// that are in it: BiDi writes a window as its browsing context. Null without
/// a probe.
const PROBE_SNAPSHOT: &str = "async (json) => {\
    const probe = globalThis.__spulProbe;\
    if (typeof probe?.call !== 'function') return null;\
    const reply = await probe.call(JSON.parse(json));\
    return [JSON.stringify(reply), ...(reply.frames ? probe.frames : [])];\
    }";

/// How long Chrome may take over an input before Spul asks whether it answers
/// at all. A page that is busy can take as long.
const INPUT_SLOW: Duration = Duration::from_secs(5);

/// How long it then has. A page that is busy does not hold up the answer, but
/// all that the page has already logged comes before it.
const ANSWERS_WITHIN: Duration = Duration::from_secs(10);

/// Said when Chrome answers nothing any more.
const CHROME_IS_SILENT: &str = "the browser stopped answering during this action. Before \
     version 160 Chrome and Edge do so when a page whose requests Spul answers opens a new tab, \
     as a link with target=\"_blank\" does: if that is what the action did, use version 160 \
     or later of the browser and its driver";

/// Whether the browser that a `session.new` result names is one that stops
/// answering when a page opens a tab. It is a fault of chromium-bidi, which
/// runs inside chromedriver, seen from 159.0.8154 and fixed in 160.0.8186:
/// <https://chromium-review.googlesource.com/c/chromium/src/+/8851481>.
fn falls_silent(kind: BrowserKind, session: &Value) -> bool {
    let version = session["capabilities"]["browserVersion"].as_str();
    let mut parts = version
        .unwrap_or_default()
        .split('.')
        .map(str::parse::<u32>);
    let mut next = || parts.next().and_then(Result::ok);
    match (kind, next(), next(), next()) {
        (BrowserKind::Chrome, Some(major), _, Some(build)) => (major, build) < (160, 8186),
        // Its builds are counted in another way.
        (BrowserKind::Edge, Some(major), ..) => major < 160,
        _ => false,
    }
}

/// See [`Browser::silent`].
async fn silent(bidi: &BidiClient, falls_silent: bool) -> Option<ToolError> {
    if !falls_silent || bidi.still_there(ANSWERS_WITHIN).await {
        return None;
    }
    Some(internal(CHROME_IS_SILENT))
}

/// Wraps a preload script so that every probe of a page sends over one link,
/// which [`RECONNECT`] can renew: a page that the back-forward cache puts
/// aside loses its BiDi channels for good. What the page says from then on is
/// kept for its new channel.
fn over_the_link(source: &str) -> String {
    format!(
        "(send) => {{\
           if (!globalThis.__spulLink) {{\
             const link = {{ send, kept: undefined }};\
             Object.defineProperty(globalThis, '__spulLink', {{ value: link }});\
             addEventListener('pagehide', (e) => {{\
               if (e.persisted) link.kept ??= [];\
             }}, {{ capture: true, passive: true }});\
           }}\
           const link = globalThis.__spulLink;\
           return ({source}\n)((message) => {{\
             link.kept?.push(message);\
             link.send(message);\
           }});\
         }}"
    )
}

/// Gives a page that was shown again a new channel, and sends what it kept.
/// Any other page keeps the channel it has.
const RECONNECT: &str = "(send) => {\
    const link = globalThis.__spulLink;\
    if (!link?.kept) return;\
    const kept = link.kept;\
    Object.assign(link, { send, kept: undefined });\
    kept.forEach((message) => send(message));\
    }";

/// The channel a probe's `send` posts to.
fn probe_channel() -> Value {
    json!({"type": "channel", "value": {
        "channel": PROBE_CHANNEL,
        "serializationOptions": {"maxObjectDepth": null},
    }})
}

/// Calls the probe hook in one browsing context with a command.
fn probe_call_params(context: &str, command: &Value) -> Value {
    probe_call_params_to(json!({"context": context}), command)
}

/// The same in a document, or in a context, as BiDi names a script's target.
fn probe_call_params_to(target: Value, command: &Value) -> Value {
    json!({
        "functionDeclaration": PROBE_CALL,
        "arguments": [{"type": "string", "value": command.to_string()}],
        "target": target,
        "awaitPromise": true,
    })
}

/// Reads a probe's reply, which is JSON text, from how BiDi writes it.
fn probe_reply(value: &Value) -> ToolResult<Value> {
    let text = value["value"]
        .as_str()
        .ok_or_else(|| internal(format!("the probe's reply is not JSON text: {value}")))?;
    serde_json::from_str(text).map_err(|e| internal(format!("the probe's reply: {e}")))
}

/// The windows of a document's frame elements, in document order.
const FRAME_WINDOWS: &str =
    "() => Array.from(document.querySelectorAll('iframe, frame'), (f) => f.contentWindow)";

/// How long starting a session may take. chromedriver gives Chrome a minute
/// and then says why it did not start, so this is a little longer.
pub(crate) const SESSION_START: Duration = Duration::from_secs(70);

/// Which browser Spul drives.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum BrowserKind {
    /// Chrome or Chromium, through chromedriver.
    #[default]
    Chrome,
    /// Microsoft Edge, through msedgedriver. It is Chrome in all that Spul
    /// does, but for the names of its driver and its options.
    Edge,
    /// Firefox, over its own BiDi server (geckodriver for classic clients).
    Firefox,
}

impl BrowserKind {
    /// Every browser Spul can drive.
    pub const ALL: [BrowserKind; 3] =
        [BrowserKind::Chrome, BrowserKind::Edge, BrowserKind::Firefox];

    /// Reads a browser's name as `SPUL_BROWSER` spells it: `chrome` (or
    /// `chromium`), `edge` (or `MicrosoftEdge` and `msedge`, as WebDriver has it) or
    /// `firefox`, in any case.
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "chrome" | "chromium" => Some(Self::Chrome),
            "edge" | "msedge" | "microsoftedge" => Some(Self::Edge),
            "firefox" => Some(Self::Firefox),
            _ => None,
        }
    }

    /// The browser's name, as [`BrowserKind::from_name`] reads it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Chrome => "chrome",
            Self::Edge => "edge",
            Self::Firefox => "firefox",
        }
    }

    /// The capabilities key that holds this browser's own options.
    fn options_key(self) -> &'static str {
        match self {
            Self::Chrome => "goog:chromeOptions",
            Self::Edge => "ms:edgeOptions",
            Self::Firefox => "moz:firefoxOptions",
        }
    }

    /// The arguments Spul always starts this browser with.
    ///
    /// Chrome lowers the priority of a process whose pages are all hidden.
    /// On a busy Mac a page that a tap's new tab hides can then stop for
    /// seconds, too long to say that it has settled.
    fn own_args(self) -> &'static [&'static str] {
        match self {
            Self::Chrome | Self::Edge => &["--headless=new", "--disable-renderer-backgrounding"],
            Self::Firefox => &["-headless"],
        }
    }

    /// The WebDriver server for classic clients.
    pub(crate) fn driver_name(self) -> &'static str {
        match self {
            Self::Chrome => "chromedriver",
            Self::Edge => "msedgedriver",
            Self::Firefox => "geckodriver",
        }
    }
}

impl fmt::Display for BrowserKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Which browser to start, where to find it, and how to start it.
#[derive(Debug, Clone, PartialEq)]
pub struct LaunchOptions {
    /// Which browser.
    pub browser: BrowserKind,
    /// The WebDriver server: chromedriver, whose major version must match
    /// Chrome's and which every Chrome session needs, msedgedriver, which is
    /// the same for Edge, or geckodriver, which
    /// only classic WebDriver clients of Firefox need.
    pub driver: Option<PathBuf>,
    /// The browser binary. For Chrome, `None` lets chromedriver find it;
    /// Firefox has to be named.
    pub binary: Option<PathBuf>,
    /// Extra browser arguments, after the ones Spul always passes.
    pub args: Vec<String>,
    /// The proxy that the browser of its own session goes through, if not
    /// the machine's: a proxy configuration as WebDriver has it.
    pub proxy: Option<Value>,
    /// Hosts whose pages the browser trusts over plain `http`, as it does
    /// `localhost`: they may ask for the location, say.
    pub trusted: Vec<String>,
}

impl LaunchOptions {
    /// Options for Chrome through `chromedriver`.
    pub fn chrome(chromedriver: impl Into<PathBuf>) -> Self {
        Self {
            browser: BrowserKind::Chrome,
            driver: Some(chromedriver.into()),
            binary: None,
            args: Vec::new(),
            proxy: None,
            trusted: Vec::new(),
        }
    }

    /// Options for the Firefox at `binary`.
    pub fn firefox(binary: impl Into<PathBuf>) -> Self {
        Self {
            browser: BrowserKind::Firefox,
            driver: None,
            binary: Some(binary.into()),
            args: Vec::new(),
            proxy: None,
            trusted: Vec::new(),
        }
    }

    /// Reads the environment, as [`LaunchOptions::try_from_env`] does.
    /// `None` when the browser it names cannot be found.
    pub fn from_env() -> Option<Self> {
        Self::try_from_env().ok()
    }

    /// Reads `SPUL_BROWSER` (`chrome`, the default, `edge` or `firefox`), then
    /// that browser's settings:
    ///
    /// - Chrome: `SPUL_CHROMEDRIVER` (default: `chromedriver` on `PATH`,
    ///   required), `SPUL_CHROME` and `SPUL_CHROME_ARGS`.
    /// - Edge: `SPUL_EDGEDRIVER` (default: `msedgedriver` on `PATH`,
    ///   required), `SPUL_EDGE` and `SPUL_EDGE_ARGS`.
    /// - Firefox: `SPUL_FIREFOX` (default: `firefox` on `PATH`, required),
    ///   `SPUL_GECKODRIVER` (default: `geckodriver` on `PATH`, if there is
    ///   one) and `SPUL_FIREFOX_ARGS`.
    ///
    /// Arguments are space separated. The error says what is missing.
    /// [`LaunchOptions::find`] then asks Selenium Manager for it.
    pub fn try_from_env() -> Result<Self, String> {
        Self::from_vars(|name| std::env::var_os(name), on_path)
    }

    /// The browser `SPUL_BROWSER` names, if Spul drives it.
    pub(crate) fn kind_from(
        var: impl Fn(&str) -> Option<std::ffi::OsString>,
    ) -> Option<BrowserKind> {
        var("SPUL_BROWSER").map_or(Some(BrowserKind::Chrome), |name| {
            BrowserKind::from_name(&name.to_string_lossy())
        })
    }

    pub(crate) fn from_vars(
        var: impl Fn(&str) -> Option<std::ffi::OsString>,
        on_path: impl Fn(&str) -> Option<PathBuf>,
    ) -> Result<Self, String> {
        let browser = Self::kind_from(&var).ok_or_else(|| {
            let name = var("SPUL_BROWSER").unwrap_or_default();
            let name = name.to_string_lossy();
            format!("SPUL_BROWSER is {name:?}; Spul drives \"chrome\", \"edge\" or \"firefox\"")
        })?;
        let path = |var_name: &str, program: &str| {
            var(var_name)
                .map(PathBuf::from)
                .or_else(|| on_path(program))
        };
        let args = |var_name: &str| -> Vec<String> {
            var(var_name)
                .map(|args| {
                    args.to_string_lossy()
                        .split_whitespace()
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default()
        };
        Ok(match browser {
            BrowserKind::Chrome => Self {
                browser,
                driver: Some(path("SPUL_CHROMEDRIVER", "chromedriver").ok_or(
                    "no chromedriver: set SPUL_CHROMEDRIVER to a chromedriver matching your \
                     Chrome (and SPUL_CHROME to that Chrome)",
                )?),
                binary: var("SPUL_CHROME").map(PathBuf::from),
                args: args("SPUL_CHROME_ARGS"),
                proxy: None,
                trusted: Vec::new(),
            },
            BrowserKind::Edge => Self {
                browser,
                driver: Some(path("SPUL_EDGEDRIVER", "msedgedriver").ok_or(
                    "no msedgedriver: set SPUL_EDGEDRIVER to an msedgedriver matching your \
                     Edge (and SPUL_EDGE to that Edge)",
                )?),
                binary: var("SPUL_EDGE").map(PathBuf::from),
                args: args("SPUL_EDGE_ARGS"),
                proxy: None,
                trusted: Vec::new(),
            },
            BrowserKind::Firefox => Self {
                browser,
                driver: path("SPUL_GECKODRIVER", "geckodriver"),
                binary: Some(
                    path("SPUL_FIREFOX", "firefox")
                        .ok_or("no Firefox: set SPUL_FIREFOX to a Firefox binary")?,
                ),
                args: args("SPUL_FIREFOX_ARGS"),
                proxy: None,
                trusted: Vec::new(),
            },
        })
    }

    /// The WebDriver server for classic clients, or why there is none.
    pub(crate) fn driver(&self) -> ToolResult<&Path> {
        self.driver.as_deref().ok_or_else(|| {
            internal(match self.browser {
                BrowserKind::Chrome => "no chromedriver: set SPUL_CHROMEDRIVER",
                BrowserKind::Edge => "no msedgedriver: set SPUL_EDGEDRIVER",
                BrowserKind::Firefox => {
                    "classic WebDriver sessions of Firefox need geckodriver: set SPUL_GECKODRIVER"
                }
            })
        })
    }

    /// Adds Spul's browser settings to the capabilities of a `session.new`
    /// sent over BiDi to the browser [`start_bidi_server`] started.
    ///
    /// Chrome is started by chromedriver, so its settings go in the
    /// capabilities. Firefox is already running with Spul's settings, and
    /// ignores `moz:firefoxOptions` here, so the capabilities pass as they
    /// are.
    pub(crate) fn apply(&self, capabilities: &mut Value) {
        match self.browser {
            BrowserKind::Chrome | BrowserKind::Edge => {
                self.add_settings(capabilities, system::BIDI_ARGS)
            }
            BrowserKind::Firefox => {
                if !capabilities.is_object() {
                    *capabilities = json!({});
                }
            }
        }
        if let Some(proxy) = &self.proxy {
            capabilities["alwaysMatch"]["proxy"] = proxy.clone();
        }
    }

    /// Adds Spul's browser settings to the capabilities of a classic new
    /// session sent to chromedriver or geckodriver: headless, the extra
    /// arguments, Spul's binary, and for Firefox the settings that keep it
    /// from starting other programs.
    pub(crate) fn apply_for_driver(&self, capabilities: &mut Value) {
        self.add_settings(capabilities, &[]);
    }

    /// Adds Spul's browser settings, with `more` arguments, where the
    /// capabilities have the browser's options.
    fn add_settings(&self, capabilities: &mut Value, more: &[&str]) {
        if !capabilities.is_object() {
            *capabilities = json!({});
        }
        let key = self.browser.options_key();
        let in_first_match = capabilities["firstMatch"]
            .as_array()
            .is_some_and(|all| all.iter().any(|c| c.get(key).is_some()));
        if in_first_match {
            // A driver refuses a key in both alwaysMatch and firstMatch,
            // so extend each firstMatch entry instead.
            for entry in capabilities["firstMatch"]
                .as_array_mut()
                .into_iter()
                .flatten()
            {
                self.extend(entry, more);
            }
        } else {
            if !capabilities["alwaysMatch"].is_object() {
                capabilities["alwaysMatch"] = json!({});
            }
            self.extend(&mut capabilities["alwaysMatch"], more);
        }
    }

    /// Adds Spul's settings to one capabilities object's browser options.
    /// The browser is always headless: it belongs to the daemon, not to a
    /// desktop.
    fn extend(&self, capabilities: &mut Value, more: &[&str]) {
        if !capabilities.is_object() {
            *capabilities = json!({});
        }
        let options = &mut capabilities[self.browser.options_key()];
        if !options.is_object() {
            *options = json!({});
        }
        if !options["args"].is_array() {
            options["args"] = json!([]);
        }
        if let Some(args) = options["args"].as_array_mut() {
            args.extend(self.browser.own_args().iter().map(|a| json!(a)));
            args.extend(more.iter().map(|a| json!(a)));
            args.extend(self.args.iter().map(|a| json!(a)));
            if !self.trusted.is_empty() && self.browser != BrowserKind::Firefox {
                let origins: Vec<_> = self.trusted.iter().map(|h| format!("http://{h}")).collect();
                let origins = origins.join(",");
                args.push(json!(format!(
                    "--unsafely-treat-insecure-origin-as-secure={origins}"
                )));
            }
        }
        if self.browser == BrowserKind::Firefox {
            if !options["prefs"].is_object() {
                options["prefs"] = json!({});
            }
            for name in FIREFOX_STARTS_NO_PROGRAMS {
                // A client that sets one itself means it.
                if options["prefs"].get(name).is_none() {
                    options["prefs"][name] = json!(false);
                }
            }
        }
        // Spul's configured browser wins: the browser belongs to the
        // daemon, and a client should not choose what program it runs.
        if let Some(binary) = &self.binary {
            options["binary"] = json!(binary);
        }
    }
}

pub(crate) fn on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX)))
        .find(|path| path.is_file())
}

/// A daemon-owned headless browser with one top-level browsing context.
/// Dropping it without [`Browser::close`] kills the browser and its driver.
///
/// Probe messages are buffered from launch, across navigations, until
/// [`BrowserSession::next_probe_message`] reads them. They are sorted from
/// the connection's other events as they arrive, so no amount of other
/// traffic (network, console) crowds them out.
#[derive(Debug)]
pub struct Browser {
    kind: BrowserKind,
    /// See [`falls_silent`].
    falls_silent: bool,
    pid: Option<u32>,
    bidi: BidiClient,
    context: String,
    probe: Mutex<mpsc::UnboundedReceiver<BidiEvent>>,
    navigations: Mutex<Navigations>,
    realms: Mutex<mpsc::UnboundedReceiver<BidiEvent>>,
    imports: Mutex<Imports>,
    opened: Opened,
    tabs: Tabs,
    /// Which frame input goes to.
    input: crate::input::Router,
    dialogs: FileDialogs,
    history: History,
    /// Its own language, once asked for.
    language: std::sync::OnceLock<String>,
    /// Tells when the requests that its tabs have made are known. Firefox's
    /// alone.
    lane: Option<Lane>,
    // Field order matters: the browser is stopped before its driver.
    browser: BrowserGuard,
    server: BidiServer,
}

/// Stops the browser when dropped, unless the session ended cleanly. Chrome
/// outlives a killed chromedriver, and Firefox a killed geckodriver, so it
/// has to be stopped directly.
#[derive(Debug)]
pub(crate) struct BrowserGuard {
    pid: Option<u32>,
}

impl BrowserGuard {
    /// Guards the browser that a `session.new` result names.
    pub(crate) fn from_session(session: &Value) -> Self {
        Self {
            pid: session_pid(session),
        }
    }

    /// Guards the browser a `session.new` result names, unless `server`
    /// is that browser: then the server owns its process, and a second
    /// kill by pid could reach a process that reused it.
    pub(crate) fn for_session_on(server: &BidiServer, session: &Value) -> Self {
        let mut guard = Self::from_session(session);
        if server.kind == BrowserKind::Firefox {
            guard.disarm();
        }
        guard
    }

    /// A guard that stops nothing.
    pub(crate) fn none() -> Self {
        Self { pid: None }
    }

    /// The browser it would stop.
    pub(crate) fn pid(&self) -> Option<u32> {
        self.pid
    }

    pub(crate) fn disarm(&mut self) {
        self.pid = None;
    }

    /// Stops the browser now, if this guard would, and waits a while for
    /// it to exit, so that its profile can be removed.
    pub(crate) async fn stop(self) {
        let pid = self.pid;
        drop(self);
        if let Some(pid) = pid {
            let _ = tokio::task::spawn_blocking(move || wait_until_gone(pid)).await;
        }
    }
}

/// How long a browser asked to stop may take to exit before it is killed,
/// and then how long it may take to die.
const BROWSER_EXIT: Duration = Duration::from_secs(5);

/// Waits for a browser that was asked to stop to exit. One that is still
/// running after [`BROWSER_EXIT`] (Chrome can take its time over a
/// graceful exit on a busy machine) is killed outright, and waited for as
/// long again. Blocking.
fn wait_until_gone(pid: u32) {
    if wait_for_exit(pid, BROWSER_EXIT) {
        return;
    }
    signal(pid, "KILL");
    wait_for_exit(pid, BROWSER_EXIT);
}

/// Whether the process exited within `limit`. Blocking.
fn wait_for_exit(pid: u32, limit: Duration) -> bool {
    let deadline = std::time::Instant::now() + limit;
    while is_alive(pid) {
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

impl Drop for BrowserGuard {
    fn drop(&mut self) {
        if let Some(pid) = self.pid {
            signal(pid, "TERM");
        }
    }
}

/// The browser's process id, as a `session.new` result reports it.
fn session_pid(session: &Value) -> Option<u32> {
    let capabilities = &session["capabilities"];
    capabilities["goog:processID"]
        .as_u64()
        .or_else(|| capabilities["moz:processID"].as_u64())
        .and_then(|pid| u32::try_from(pid).ok())
}

pub(crate) fn internal(what: impl std::fmt::Display) -> ToolError {
    ToolError::Internal(what.to_string())
}

impl Driving<'_> {
    /// A browsing context's id, then its frames', depth first. getTree
    /// lists frames in the order they were created; they are put in
    /// document order by their frame elements in the parent. Frames the
    /// parent's document does not hold as elements (in a shadow root, say)
    /// follow, in getTree's order.
    fn documents<'a>(
        &'a self,
        info: &'a Value,
        out: &'a mut Vec<String>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let Some(id) = info["context"].as_str() else {
                return;
            };
            out.push(id.to_owned());
            let mut children: Vec<&Value> =
                info["children"].as_array().into_iter().flatten().collect();
            if children.len() > 1 {
                let order = self.frame_order(id).await;
                let rank = |c: &&Value| {
                    let ctx = c["context"].as_str().unwrap_or_default();
                    order.iter().position(|o| o == ctx).unwrap_or(usize::MAX)
                };
                children.sort_by_key(rank);
            }
            for child in children {
                self.documents(child, out).await;
            }
        })
    }

    /// The contexts of a document's frame elements, in document order, or
    /// nothing if the document cannot say.
    async fn frame_order(&self, context: &str) -> Vec<String> {
        let Ok(result) = self
            .bidi
            .command(
                "script.callFunction",
                json!({
                    "functionDeclaration": FRAME_WINDOWS,
                    "target": {"context": context},
                    "awaitPromise": false,
                    "resultOwnership": "none",
                }),
            )
            .await
        else {
            return Vec::new();
        };
        result["result"]["value"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|w| w["value"]["context"].as_str().map(str::to_owned))
            .collect()
    }

    /// Calls the probe hook in one browsing context.
    async fn probe_call_in(&self, context: &str, command: &Value) -> ToolResult<Value> {
        Ok(self.probe_call_from_in(context, command).await?.1)
    }

    /// Calls the probe hook in one browsing context, and says which document
    /// replied: the realm the call ran in.
    async fn probe_call_from_in(
        &self,
        context: &str,
        command: &Value,
    ) -> ToolResult<(Option<String>, Value)> {
        let (document, reply) = self.ask_probe(probe_call_params(context, command)).await?;
        Ok((document, probe_reply(&reply)?))
    }

    async fn probe_snapshot(&self, frame: Option<&str>) -> ToolResult<Option<Snapshot>> {
        let context = frame.unwrap_or(&self.context);
        let mut call = probe_call_params(context, &json!(ProbeCommand::Snapshot));
        call["functionDeclaration"] = json!(PROBE_SNAPSHOT);
        let asked = match frame {
            None => Some(self.ask_probe(call).await?),
            Some(_) => self.ask_frame(call).await?,
        };
        let Some((document, reply)) = asked.filter(|(_, reply)| reply["type"] != "null") else {
            return Ok(None);
        };
        let parts = reply["value"].as_array().map(Vec::as_slice);
        let Some([reply, windows @ ..]) = parts else {
            return Err(internal(format!(
                "the probe's snapshot is no list: {reply}"
            )));
        };
        let context = |window: &Value| window["value"]["context"].as_str().map(str::to_owned);
        Ok(Some(Snapshot {
            document,
            reply: probe_reply(reply)?,
            frames: windows.iter().map(context).collect(),
        }))
    }

    async fn probe_call_frame(&self, frame: &str, command: &Value) -> ToolResult<Option<Value>> {
        let mut call = probe_call_params(frame, command);
        call["functionDeclaration"] = json!(PROBE_CALL_FRAME);
        match self.ask_frame(call).await? {
            Some((_, reply)) if reply["type"] != "null" => Ok(Some(probe_reply(&reply)?)),
            _ => Ok(None),
        }
    }

    async fn frame_document(&self, frame: &str) -> ToolResult<Option<String>> {
        let asked = self.ask_frame(noop(frame)).await?;
        Ok(asked.and_then(|(document, _)| document))
    }

    /// Makes a call in a frame, as [`ask_probe`](Self::ask_probe) does.
    /// `None` if the frame is gone. One on its way to another page has no
    /// document for a moment, so it is asked again.
    async fn ask_frame(&self, call: Value) -> ToolResult<Option<(Option<String>, Value)>> {
        let mut asked = 1;
        loop {
            match self.bidi.command("script.callFunction", call.clone()).await {
                Ok(result) => return returned(result).map(Some),
                Err(BidiError::Command { error, .. }) if error == "no such frame" => {
                    return Ok(None)
                }
                Err(BidiError::Command { .. }) if asked < FRAME_ASKED => {
                    asked += 1;
                    tokio::time::sleep(FRAME_ASKED_AFTER).await;
                }
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// Makes a call to a probe, and gives what it returned as BiDi writes it,
    /// with the realm it ran in.
    async fn ask_probe(&self, call: Value) -> ToolResult<(Option<String>, Value)> {
        returned(self.bidi.command("script.callFunction", call).await?)
    }
}

/// What a call to a probe returned, and the realm it ran in.
fn returned(mut result: Value) -> ToolResult<(Option<String>, Value)> {
    if result["type"] == "exception" {
        return Err(internal(format!(
            "the probe threw: {}",
            result["exceptionDetails"]["text"]
                .as_str()
                .unwrap_or("unknown exception")
        )));
    }
    let realm = result["realm"].as_str().map(str::to_owned);
    Ok((realm, result["result"].take()))
}

/// How long a tab that the app opened may take to load its page, before Spul
/// goes on and says what the page is still at.
const TAB_LOADS: Duration = Duration::from_secs(30);

/// How `page_in` ends for a page that the probe came late to.
const LATE: &str = " late";

/// Why a page in a tab that the app opened cannot be settled. Chrome gives a
/// tab without an opener its preload scripts without holding its page, so
/// either can be first: see `stand_in` for the bug, and for what is done where
/// there is a gate.
const RAN_UNWATCHED: &str = "the browser may have run scripts of the page in the new tab \
    before Spul's, so Spul cannot tell what they set off, or when the page has settled. \
    Chrome does this at times in a tab that is opened without an opener. Spul can test the \
    link in Firefox, or in Chrome if it has rel=opener";

/// How long one that is empty has to set off for a page.
const TAB_SETS_OFF: Duration = Duration::from_secs(1);

/// How long after it answered it is asked again.
const TAB_ASKED_AFTER: Duration = Duration::from_millis(20);

/// How often a frame is asked something, at most, and how long after the last
/// time.
const FRAME_ASKED: u32 = 4;
const FRAME_ASKED_AFTER: Duration = Duration::from_millis(25);

/// A call that only finds out that a document answers.
fn noop(context: &str) -> Value {
    json!({
        "functionDeclaration": "() => null",
        "target": {"context": context},
        "awaitPromise": false,
    })
}

/// A browser's throwaway profile, or the temp directory a driver makes it
/// in, with the processes that write there. Dropping it removes the
/// directory, on Windows once those have ended; [`remove_profile`] does so
/// and waits for it.
#[derive(Debug)]
pub(crate) struct Profile {
    /// The process Spul started, with the browser and all its helpers. On
    /// other systems they are found by the profile they name.
    users: Users,
    dir: tempfile::TempDir,
}

impl Profile {
    /// A new directory whose name starts with `prefix`.
    fn new(prefix: &str) -> std::io::Result<Self> {
        Ok(Self {
            users: Users::default(),
            dir: tempfile::Builder::new().prefix(prefix).tempdir()?,
        })
    }

    pub(crate) fn path(&self) -> &Path {
        self.dir.path()
    }

    /// Holds `process`, just started, to be what uses this directory.
    fn used_by(&mut self, process: &mut Child) {
        self.users.hold(process);
    }
}

/// How many times a browser is started before one whose tab has no id is an
/// error.
const STARTS: usize = 3;

/// The id of the tab a browser that just started has open, or `None` if it
/// has a tab but no id for it.
///
/// Now and then Firefox on Windows starts in a state where no tab gets an id
/// (<https://bugzilla.mozilla.org/show_bug.cgi?id=2110966>): it lists each with
/// a `context` of null, which the standard does not allow. It stays that way,
/// and a tab opened later has none either, so only another browser helps.
pub(crate) async fn first_tab(
    bidi: &BidiClient,
    browser: BrowserKind,
) -> ToolResult<Option<String>> {
    let tree = bidi
        .command("browsingContext.getTree", json!({"maxDepth": 0}))
        .await?;
    let tab = &tree["contexts"][0];
    match tab["context"].as_str() {
        Some(id) => Ok(Some(id.to_owned())),
        None if tab.is_object() && tab["context"].is_null() => Ok(None),
        None => Err(internal(format!(
            "{browser} reported no browsing context: {tree}"
        ))),
    }
}

/// Starts a browser with `start`, and another in its place while it gives
/// one whose tab has no id, which is `None`: see [`first_tab`].
pub(crate) async fn with_a_named_tab<T, E, F>(
    browser: BrowserKind,
    mut start: impl FnMut() -> F,
) -> Result<T, E>
where
    E: From<ToolError>,
    F: std::future::Future<Output = Result<Option<T>, E>>,
{
    for _ in 0..STARTS {
        if let Some(started) = start().await? {
            return Ok(started);
        }
    }
    Err(internal(format!(
        "{browser} gave its first tab no id, in {STARTS} starts one after the other"
    ))
    .into())
}

impl Browser {
    /// Starts the browser (and, for Chrome, chromedriver) and opens a BiDi
    /// session.
    ///
    /// Each step has a limit of its own, and its error names the step. A test
    /// that limits the whole start only learns that it was slow.
    pub async fn launch(options: &LaunchOptions) -> ToolResult<Self> {
        with_a_named_tab(options.browser, || Self::start(options)).await
    }

    /// Starts it once. `None`, with the browser stopped again, if its tab has
    /// no id.
    async fn start(options: &LaunchOptions) -> ToolResult<Option<Self>> {
        let mut server = start_bidi_server(options).await?;
        let bidi = BidiClient::connect(&server.url).await?;
        let probe =
            Mutex::new(bidi.events_where(|e| is_probe_message_from(e, DEFAULT_USER_CONTEXT)));
        let realms = realms(&bidi, DEFAULT_USER_CONTEXT);
        let imports = Mutex::new(Imports::of(&bidi, options.browser, DEFAULT_USER_CONTEXT));
        let opened = Opened::of(&bidi, DEFAULT_USER_CONTEXT);
        let tabs = Tabs::of(&bidi, DEFAULT_USER_CONTEXT);
        let input = crate::input::Router::of(&bidi, DEFAULT_USER_CONTEXT);
        let dialogs = FileDialogs::of(&bidi, DEFAULT_USER_CONTEXT);

        let mut capabilities = json!({});
        options.apply(&mut capabilities);
        // Chrome never shows the dialog for picking files. Firefox would.
        if options.browser == BrowserKind::Firefox {
            capabilities["alwaysMatch"]["unhandledPromptBehavior"] = json!({"file": "dismiss"});
        }
        server.keep_profile(&mut capabilities);
        let session = bidi
            .command_within(
                SESSION_START,
                "session.new",
                json!({"capabilities": capabilities}),
            )
            .await?;
        // From here on, a failure or a cancelled launch stops the browser.
        let pid = session_pid(&session);
        let browser = BrowserGuard::for_session_on(&server, &session);
        let Some(context) = first_tab(&bidi, options.browser).await? else {
            browser.stop().await;
            server.stop().await;
            return Ok(None);
        };
        tabs.starts_at(&context);
        let navigations = Navigations::of_context(&bidi, options.browser, &context);
        bidi.command(
            "session.subscribe",
            json!({"events": session_events(options.browser), "contexts": [context]}),
        )
        .await?;
        watch_for_tabs(&bidi, DEFAULT_USER_CONTEXT).await?;
        let history = History::of(options.browser);
        let lane = match options.browser {
            BrowserKind::Firefox => {
                let lane = Lane::open(&bidi, &context).await?;
                history.app_comes_next(&bidi, &context).await?;
                Some(lane)
            }
            BrowserKind::Chrome | BrowserKind::Edge => None,
        };
        Ok(Some(Self {
            kind: options.browser,
            falls_silent: falls_silent(options.browser, &session),
            pid,
            bidi,
            context,
            probe,
            navigations: Mutex::new(navigations),
            realms,
            imports,
            opened,
            tabs,
            input,
            dialogs,
            history,
            language: std::sync::OnceLock::new(),
            lane,
            browser,
            server,
        }))
    }

    /// Which browser this is.
    pub fn kind(&self) -> BrowserKind {
        self.kind
    }

    /// What is wrong, for the action that did not end, if the browser answers
    /// nothing any more. It is given up then, so that nothing else waits for it.
    pub async fn silent(&self) -> Option<ToolError> {
        silent(&self.bidi, self.falls_silent).await
    }

    /// The BiDi connection, for callers that need more than the trait.
    pub fn bidi(&self) -> &BidiClient {
        &self.bidi
    }

    /// The browser's process id, as the browser or its driver reported it.
    pub fn browser_pid(&self) -> Option<u32> {
        self.pid
    }

    /// The top-level browsing context this session drives.
    pub fn context(&self) -> &str {
        &self.context
    }

    /// The directory holding the browser's profile, removed once the
    /// browser has stopped.
    pub fn profile_dir(&self) -> Option<&Path> {
        self.server.profile.as_ref().map(Profile::path)
    }

    /// Ends the BiDi session and closes the browser, then stops its driver.
    pub async fn close(mut self) -> ToolResult<()> {
        let ended = match self.kind {
            BrowserKind::Chrome | BrowserKind::Edge => {
                self.bidi.command("session.end", json!({})).await
            }
            // Ending a BiDi-only session leaves Firefox running;
            // `browser.close` ends the session and closes Firefox.
            BrowserKind::Firefox => self.bidi.command("browser.close", json!({})).await,
        };
        if ended.is_ok() {
            self.browser.disarm();
            self.server.stop_after_close().await;
        } else {
            // Stop the browser and let it exit before its profile goes.
            std::mem::replace(&mut self.browser, BrowserGuard::none())
                .stop()
                .await;
            self.server.stop().await;
        }
        ended.map(drop).map_err(Into::into)
    }
}

/// A tab in a BiDi user context of its own: cookies, storage and cache
/// that no other tab sees. One per test isolates tests that share a
/// browser, so they can run side by side. [`Tab::close`] removes the user
/// context, which closes the tab; dropping the tab without closing it
/// removes it too, in the background.
#[derive(Debug)]
pub struct Tab {
    browser: Arc<Browser>,
    user_context: String,
    /// Where the browser saves what the tab's pages download, until the
    /// recorder has read it.
    downloads: tempfile::TempDir,
    /// Whether the browser has been told of that.
    saving: tokio::sync::OnceCell<()>,
    probe: Mutex<mpsc::UnboundedReceiver<BidiEvent>>,
    navigations: Mutex<Navigations>,
    realms: Mutex<mpsc::UnboundedReceiver<BidiEvent>>,
    imports: Mutex<Imports>,
    opened: Opened,
    tabs: Tabs,
    input: crate::input::Router,
    dialogs: FileDialogs,
    history: History,
    left: Leftovers,
    touch: std::sync::atomic::AtomicBool,
    closed: bool,
}

/// What a tab asked of the browser that outlives its user context. Firefox
/// goes through all of it for each new subscription and preload script, so a
/// browser that keeps it gets slower with every tab it has had.
#[derive(Debug, Default)]
struct Leftovers(std::sync::Mutex<Left>);

#[derive(Debug, Default)]
struct Left {
    subscriptions: Vec<String>,
    preloads: Vec<String>,
}

impl Leftovers {
    fn lock(&self) -> std::sync::MutexGuard<'_, Left> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Notes the subscription that `session.subscribe` answered with.
    fn subscribed(&self, answer: &Value) {
        let id = answer["subscription"].as_str().map(str::to_owned);
        self.lock().subscriptions.extend(id);
    }

    /// Takes it all out of the browser, without waiting for that.
    fn clear(&self, bidi: &BidiClient) {
        let left = std::mem::take(&mut *self.lock());
        if !left.subscriptions.is_empty() {
            let ids = json!({"subscriptions": left.subscriptions});
            bidi.send_and_forget("session.unsubscribe", ids);
        }
        for id in left.preloads {
            bidi.send_and_forget("script.removePreloadScript", json!({"script": id}));
        }
    }
}

impl Browser {
    /// Opens a tab in a new user context, listening to its probe.
    pub async fn isolated(self: &Arc<Self>) -> ToolResult<Tab> {
        self.isolated_behind(None).await
    }

    /// The same, asking for everything that is not on this machine through
    /// the HTTP proxy at `proxy`, if any.
    pub async fn isolated_behind(self: &Arc<Self>, proxy: Option<SocketAddr>) -> ToolResult<Tab> {
        let proxy = proxy.map_or(json!({}), |at| {
            let at = at.to_string();
            json!({"proxy": {"proxyType": "manual", "httpProxy": at, "sslProxy": at}})
        });
        let created = self
            .bidi
            .command("browser.createUserContext", proxy)
            .await?;
        let user_context = created["userContext"]
            .as_str()
            .ok_or_else(|| {
                internal(format!(
                    "createUserContext named no user context: {created}"
                ))
            })?
            .to_owned();
        let downloads = tempfile::Builder::new()
            .prefix("spul-downloads-")
            .tempdir()
            .map_err(|e| internal(format!("cannot make a directory for downloads: {e}")))?;
        // From here on, dropping the tab removes the user context.
        let owned = user_context.clone();
        let mut tabs = Tabs::of(&self.bidi, &user_context);
        let mut events = session_events(self.kind);
        events.extend([CONTEXT_CREATED, CONTEXT_DESTROYED]);
        // One that falls silent then has no tab to put right.
        if self.kind != BrowserKind::Firefox && !self.falls_silent {
            tabs = tabs.with_stand_ins(&self.bidi, &user_context);
            events.extend(stand_in::EVENTS);
        }
        let tab = Tab {
            browser: Arc::clone(self),
            downloads,
            saving: tokio::sync::OnceCell::new(),
            probe: Mutex::new(
                self.bidi
                    .events_where(move |e| is_probe_message_from(e, &owned)),
            ),
            navigations: Mutex::new(Navigations::of(&self.bidi, self.kind)),
            realms: realms(&self.bidi, &user_context),
            imports: Mutex::new(Imports::of(&self.bidi, self.kind, &user_context)),
            opened: Opened::of(&self.bidi, &user_context),
            tabs,
            input: crate::input::Router::of(&self.bidi, &user_context),
            dialogs: FileDialogs::of(&self.bidi, &user_context),
            history: History::of(self.kind),
            user_context,
            left: Leftovers::default(),
            touch: false.into(),
            closed: false,
        };
        // Asked for together, as each takes the browser a while: a user
        // context can be listened to before it has a tab.
        let create = self.bidi.command(
            "browsingContext.create",
            json!({"type": "tab", "userContext": tab.user_context}),
        );
        // One command, not two: Firefox takes about 10 ms over each.
        let subscribe = self.bidi.command(
            "session.subscribe",
            json!({"events": events, "userContexts": [tab.user_context]}),
        );
        let (subscribed, opened) = tokio::join!(subscribe, create);
        tab.left.subscribed(&subscribed?);
        let opened = opened?;
        let context = opened["context"].as_str().ok_or_else(|| {
            internal(format!("browsingContext.create named no context: {opened}"))
        })?;
        tab.tabs.starts_at(context);
        Ok(tab)
    }
}

impl Tab {
    fn whole(&self) -> &Browser {
        &self.browser
    }

    /// The BiDi connection, shared with the browser.
    pub fn bidi(&self) -> &BidiClient {
        self.browser.bidi()
    }

    /// Has presses in this tab be a finger's: its device has a touch screen.
    pub fn use_fingers(&self) {
        self.touch.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// The browser this tab is in.
    pub fn browser(&self) -> &Arc<Browser> {
        &self.browser
    }

    /// Takes the network away from the tab's session, or gives it back, and
    /// marks the page with a `lifecycle` busy once it has heard of it. A page
    /// that leaves for another at that has the other's `load` instead. So
    /// settle from either.
    pub async fn set_offline(&self, offline: bool) -> ToolResult<()> {
        let tab = self.driving();
        // As before a step in the history: what the page has said so far is
        // not about this.
        let _ = tab.document().await;
        self.history
            .a_step_comes_next(&mut *self.probe.lock().await);
        offline::set_offline(self.bidi(), &self.user_context, &tab.context, offline).await?;
        let mark = json!(ProbeCommand::Mark {
            reason: Some(MarkReason::Lifecycle),
        });
        let _ = tab.probe_call(mark).await;
        Ok(())
    }

    /// The user context this tab owns.
    pub fn user_context(&self) -> &str {
        &self.user_context
    }

    /// The top-level browsing context in front: the tab's own, or one that
    /// the app opened since.
    pub fn context(&self) -> String {
        self.tabs.front()
    }

    /// Loads the page again, as the browser's own button does. A page that is
    /// there afterwards marks itself with `load`, so settle from that.
    pub async fn reload(&self) -> ToolResult<()> {
        self.driving().reload().await
    }

    /// Fails if what the last load brought is the browser's own page that says
    /// why none came. Ask once it settled: of a [`reload`](Self::reload),
    /// Firefox says it in no other way.
    pub async fn loaded(&self) -> ToolResult<()> {
        self.driving().loaded().await
    }

    /// Whether a [`reload`](Self::reload) goes past a service worker that
    /// would answer for the page, which could show it without a network.
    pub async fn reload_passes_a_worker(&self) -> ToolResult<bool> {
        self.driving().reload_passes_a_worker().await
    }

    /// The page's address now, with its query and fragment.
    pub async fn address(&self) -> ToolResult<String> {
        self.driving().address().await
    }

    /// Where the browser saves what the tab's pages download. It goes with the
    /// tab.
    pub fn downloads(&self) -> &Path {
        self.downloads.path()
    }

    /// Has the browser save in [`Tab::downloads`] what the pages download from
    /// now on. It is told once, and only where a download can follow, as each
    /// command takes the browser a while. Not together with the command that
    /// makes the tab: Firefox then answers neither.
    pub async fn save_downloads(&self) -> ToolResult<()> {
        let tell = || async {
            let params = json!({
                "downloadBehavior": {
                    "type": "allowed",
                    "destinationFolder": self.downloads.path(),
                },
                "userContexts": [self.user_context],
            });
            self.bidi()
                .command("browser.setDownloadBehavior", params)
                .await
                .map(drop)
        };
        Ok(self.saving.get_or_try_init(tell).await.copied()?)
    }

    /// Asks for the events a [`Recorder`](crate::record::Recorder) needs of
    /// this tab, until it closes.
    pub async fn record(&self) -> ToolResult<()> {
        let subscribed = crate::record::subscribe(self.bidi(), &self.user_context).await?;
        self.left.subscribed(&subscribed);
        Ok(())
    }

    /// Whatever the tab has shown until now came before the app: no step
    /// back in its history leads there.
    pub async fn app_comes_next(&self) -> ToolResult<()> {
        let context = self.context();
        let next = self.history.app_comes_next(self.bidi(), &context);
        Ok(next.await?)
    }

    /// The ids of the subscriptions the tab made, which go when it closes.
    pub fn subscriptions(&self) -> Vec<String> {
        self.left.lock().subscriptions.clone()
    }

    /// Removes the tab's user context, which closes the tab and discards
    /// its cookies and storage. Its subscriptions and preload scripts go too.
    pub async fn close(mut self) -> ToolResult<()> {
        self.bidi()
            .command(
                "browser.removeUserContext",
                json!({"userContext": self.user_context}),
            )
            .await?;
        self.closed = true;
        self.left.clear(self.bidi());
        Ok(())
    }

    fn driving(&self) -> Driving<'_> {
        Driving {
            bidi: self.browser.bidi(),
            left: Some(&self.left),
            context: self.context(),
            follows: true,
            tabs: &self.tabs,
            scope: json!({"userContexts": [self.user_context]}),
            probe: &self.probe,
            navigations: &self.navigations,
            realms: &self.realms,
            imports: &self.imports,
            opened: &self.opened,
            input: &self.input,
            dialogs: &self.dialogs,
            history: &self.history,
            lane: self.browser.lane.as_ref(),
            kind: self.browser.kind,
            falls_silent: self.browser.falls_silent,
            touch: self.touch.load(std::sync::atomic::Ordering::Relaxed),
        }
    }
}

impl Drop for Tab {
    fn drop(&mut self) {
        if !self.closed {
            self.browser.bidi.send_and_forget(
                "browser.removeUserContext",
                json!({"userContext": self.user_context}),
            );
            self.left.clear(&self.browser.bidi);
        }
    }
}

impl Drop for Browser {
    /// A browser dropped without [`Browser::close`] is stopped by its guard
    /// and server as they drop, but it exits a moment later, and its
    /// profile can only be removed once it has. A thread waits for that
    /// (killing a browser that is slow to go, see [`wait_until_gone`]);
    /// if this process exits first, the profile stays behind.
    fn drop(&mut self) {
        let Some(profile) = self.server.profile.take() else {
            return;
        };
        let Some(pid) = self.browser.pid.or_else(|| self.server.process.0.id()) else {
            return;
        };
        std::thread::spawn(move || {
            wait_until_gone(pid);
            remove_profile(profile);
        });
    }
}

/// Removes a browser's profile directory. Blocking. The browser's helper
/// processes (renderers, the GPU process) can outlive it for a moment and
/// still write there, so a removal that fails is tried again, for about
/// [`PROFILE_FREE`].
pub(crate) fn remove_profile(mut profile: Profile) {
    profile.users.end();
    profile.dir.disable_cleanup(true);
    remove_profile_dir(profile.path());
}

fn remove_profile_dir(path: &Path) {
    end_processes_naming(path);
    let deadline = std::time::Instant::now() + PROFILE_FREE;
    loop {
        // Read before the try: one can take seconds, and what blocked it may
        // be gone by its end.
        let last = std::time::Instant::now() >= deadline;
        match std::fs::remove_dir_all(path) {
            // A process caught mid-exec (its command line briefly empty)
            // can be missed by the scan and write the profile back; look
            // again, and remove again if anything still names it.
            Ok(()) if !last && still_named(path) => {
                end_processes_naming(path);
            }
            Ok(()) => return,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) if last => {
                eprintln!("spul: could not remove {}: {e}", path.display());
                return;
            }
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// The user context every browser starts with, which the browser's own
/// session drives.
const DEFAULT_USER_CONTEXT: &str = "default";

/// The events a session listens to: its probe's messages, what tells that a
/// page is staying or loads code, [`REALM_CREATED`] and [`FILE_DIALOG_OPENED`].
fn session_events(kind: BrowserKind) -> Vec<&'static str> {
    let mut events = [
        &["script.message", REALM_CREATED, FILE_DIALOG_OPENED],
        &on_demand::events(kind)[..],
        leaving::events(kind),
    ]
    .concat();
    events.sort_unstable();
    events.dedup();
    events
}

/// The event that says a context shows another page. It is all both browsers
/// say of one shown again.
pub(crate) const REALM_CREATED: &str = "script.realmCreated";

/// The realms created in a user context.
fn realms(bidi: &BidiClient, user_context: &str) -> Mutex<mpsc::UnboundedReceiver<BidiEvent>> {
    let user_context = user_context.to_owned();
    Mutex::new(bidi.events_where(move |e| {
        e.method == REALM_CREATED && user_context_of(&e.params) == user_context
    }))
}

/// The event that says a tab, a window or a frame was made.
pub(crate) const CONTEXT_CREATED: &str = "browsingContext.contextCreated";

/// Whether tabs or windows have opened in a user context beside the one its
/// session drives.
#[derive(Debug)]
struct Opened {
    events: std::sync::Mutex<mpsc::UnboundedReceiver<BidiEvent>>,
    any: AtomicBool,
}

impl Opened {
    fn of(bidi: &BidiClient, user_context: &str) -> Self {
        let user_context = user_context.to_owned();
        let events = bidi.events_where(move |e| {
            e.method == CONTEXT_CREATED
                && e.params["parent"].is_null()
                && user_context_of(&e.params) == user_context
        });
        Opened {
            events: std::sync::Mutex::new(events),
            any: AtomicBool::new(false),
        }
    }

    /// Which have, other than `context`.
    fn since_last_asked(&self, context: &str) -> Others {
        let mut events = self.events.lock().expect("opened tabs lock");
        let mut new = false;
        while let Ok(event) = events.try_recv() {
            new |= event.params["context"] != context;
        }
        if new {
            self.any.store(true, Ordering::Relaxed);
            Others::New
        } else if self.any.load(Ordering::Relaxed) {
            Others::Known
        } else {
            Others::None
        }
    }
}

/// The tabs and windows beside the one a session drives.
enum Others {
    /// None has opened.
    None,
    /// One has opened since the last time this was asked.
    New,
    /// Some have, all before that.
    Known,
}

/// Asks for the events [`Opened`] and the input's router read. They are about contexts other than
/// the one a session drives, so it takes the whole user context.
async fn watch_for_tabs(bidi: &BidiClient, user_context: &str) -> ToolResult<()> {
    bidi.command(
        "session.subscribe",
        json!({"events": [CONTEXT_CREATED], "userContexts": [user_context]}),
    )
    .await?;
    Ok(())
}

/// The user context an event's `params` or `source` names. A browser that
/// names none is taken to mean the default one.
pub(crate) fn user_context_of(from: &Value) -> &str {
    from["userContext"].as_str().unwrap_or(DEFAULT_USER_CONTEXT)
}

/// Whether an event is a message from the probe in a page of
/// `user_context`.
fn is_probe_message_from(event: &BidiEvent, user_context: &str) -> bool {
    event.method == "script.message"
        && event.params["channel"] == PROBE_CHANNEL
        && user_context_of(&event.params["source"]) == user_context
}

/// How long a driver or browser may take to say it is listening. One that
/// exits before that is reported at once, so only one that hangs takes this
/// long. A busy machine can stand still for more than 30 seconds. The tests
/// wait for 60, and get to see this error rather than their own.
const SERVER_STARTUP: Duration = Duration::from_secs(50);

/// How long Firefox may take to exit once closed, before it is killed.
const FIREFOX_EXIT: Duration = Duration::from_secs(10);

/// A driver, or a Firefox, that Spul started. It ends with all that it
/// started itself, also when it is dropped.
#[derive(Debug)]
pub(crate) struct Served(Child);

impl Served {
    /// Starts `command`.
    fn start(command: &mut Command) -> std::io::Result<Self> {
        command.kill_on_drop(true).spawn().map(Self)
    }

    /// Stops it at once.
    pub(crate) async fn kill(&mut self) {
        self.kill_but(None).await;
    }

    /// Stops it at once, but not the `browser` it started: that one is still
    /// to be asked, so that it can write what it has to its profile.
    pub(crate) async fn kill_but(&mut self, browser: Option<u32>) {
        end_started_by(&self.0, browser);
        let _ = self.0.kill().await;
    }
}

impl Drop for Served {
    /// The process itself is killed as the [`Child`] drops, next.
    fn drop(&mut self) {
        end_started_by(&self.0, None);
    }
}

/// A process that serves BiDi-only sessions at [`BidiServer::url`]:
/// chromedriver, or Firefox itself. Dropping it kills the process.
#[derive(Debug)]
pub(crate) struct BidiServer {
    /// Where to open a BiDi-only session: `ws://…/session`.
    pub(crate) url: String,
    kind: BrowserKind,
    process: Served,
    /// Firefox's throwaway profile, or the temp directory chromedriver
    /// makes Chrome's in, removed once the browser has stopped.
    profile: Option<Profile>,
}

impl BidiServer {
    /// See [`keep_profile_in`].
    pub(crate) fn keep_profile(&self, capabilities: &mut Value) {
        if let (BrowserKind::Chrome | BrowserKind::Edge, Some(profile)) = (self.kind, &self.profile)
        {
            keep_profile_in(profile.path(), capabilities);
        }
    }

    /// Stops the process at once. An ended BiDi-only session leaves
    /// Firefox running, so this is what closes it.
    pub(crate) async fn stop(&mut self) {
        self.process.kill().await;
        if let Some(profile) = self.profile.take() {
            let _ = tokio::task::spawn_blocking(move || remove_profile(profile)).await;
        }
    }

    /// Like [`BidiServer::stop`], but first gives a Firefox that was told
    /// to close (`browser.close`) a moment to exit by itself.
    async fn stop_after_close(&mut self) {
        if self.kind == BrowserKind::Firefox {
            let _ = timeout(FIREFOX_EXIT, self.process.0.wait()).await;
        }
        self.stop().await;
    }
}

/// Starts what serves BiDi-only sessions for `options.browser`:
/// the driver for Chrome and Edge, Firefox itself for Firefox.
pub(crate) async fn start_bidi_server(options: &LaunchOptions) -> ToolResult<BidiServer> {
    match options.browser {
        kind @ (BrowserKind::Chrome | BrowserKind::Edge) => {
            let driver = start_driver(options).await?;
            Ok(BidiServer {
                url: format!("ws://127.0.0.1:{}/session", driver.port),
                kind,
                process: driver.process,
                profile: Some(driver.scratch),
            })
        }
        BrowserKind::Firefox => start_firefox(options).await,
    }
}

/// What Spul sets in Firefox's profile for a session of its own, with
/// [`FIREFOX_STARTS_NO_PROGRAMS`]. One that a WebDriver client starts by
/// geckodriver has only those, and the client's own.
///
/// Firefox asks for a page's icon to show it on the tab, at a time of its own
/// after the page has loaded, so one run would have the request and the next
/// not. BiDi tells it apart from the page's requests only by its path, and
/// only when that is `/favicon.ico`. No one sees the tab, so there is no icon.
const FIREFOX_PREFS: &str = "user_pref(\"browser.chrome.site_icons\", false);\n";

/// The settings that keep Firefox from handing a link to another program, as
/// it does with `mailto:`, which opens the mail program of whoever runs the
/// tests. The page stays as it was, as it does when a program opens. `mailto:`
/// is named because Firefox has a setting for it that wins over the default.
const FIREFOX_STARTS_NO_PROGRAMS: [&str; 2] = [
    "network.protocol-handler.external-default",
    "network.protocol-handler.external.mailto",
];

/// The `user.js` of the profile that [`start_firefox`] makes.
fn firefox_user_js(trusted: &[String]) -> String {
    let mut prefs = FIREFOX_PREFS.to_owned();
    for name in FIREFOX_STARTS_NO_PROGRAMS {
        prefs += &format!("user_pref(\"{name}\", false);\n");
    }
    if !trusted.is_empty() {
        let hosts = json!(trusted.join(","));
        prefs += &format!("user_pref(\"dom.securecontext.allowlist\", {hosts});\n");
    }
    prefs
}

/// Starts headless Firefox in a fresh profile with its BiDi server on a
/// port it picks, and waits until it says where it is listening.
async fn start_firefox(options: &LaunchOptions) -> ToolResult<BidiServer> {
    let binary = options
        .binary
        .as_deref()
        .ok_or_else(|| internal("no Firefox: set SPUL_FIREFOX to a Firefox binary"))?;
    let mut profile = Profile::new("spul-firefox-")
        .map_err(|e| internal(format!("cannot make a Firefox profile: {e}")))?;
    std::fs::write(
        profile.path().join("user.js"),
        firefox_user_js(&options.trusted),
    )
    .map_err(|e| internal(format!("cannot write Firefox's settings: {e}")))?;
    let mut process = Served::start(
        Command::new(binary)
            .arg("-headless")
            .arg("--no-remote")
            .arg("--profile")
            .arg(profile.path())
            // Port 0: Firefox picks a free port and says which.
            .arg("--remote-debugging-port=0")
            .args(&options.args)
            .arg("about:blank")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped()),
    )
    .map_err(|e| internal(format!("cannot start {}: {e}", binary.display())))?;
    profile.used_by(&mut process.0);
    let stderr = process.0.stderr.take().expect("stderr is piped");
    let listening = timeout(
        SERVER_STARTUP,
        wait_for_line(stderr, |line| {
            line.split_once("WebDriver BiDi listening on ")
                .map(|(_, url)| url.trim().to_owned())
        }),
    )
    .await
    .map_err(|_| {
        internal(format!(
            "Firefox did not start its BiDi server within {SERVER_STARTUP:?}"
        ))
    })?
    .map_err(|said| {
        internal(format!(
            "Firefox exited before starting its BiDi server:\n{said}"
        ))
    })?;
    crate::counts::started();
    Ok(BidiServer {
        url: format!("{}/session", listening.trim_end_matches('/')),
        kind: BrowserKind::Firefox,
        process,
        profile: Some(profile),
    })
}

/// Reads lines until `found` picks something out of one, then keeps
/// draining the stream in the background so the process never blocks on a
/// full pipe. Fails with everything read when the stream ends first.
async fn wait_for_line<T>(
    stream: impl AsyncRead + Unpin + Send + 'static,
    found: impl Fn(&str) -> Option<T>,
) -> Result<T, String> {
    let mut lines = BufReader::new(stream).lines();
    let mut said = String::new();
    loop {
        match lines.next_line().await {
            Ok(Some(line)) => {
                if let Some(value) = found(&line) {
                    tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
                    return Ok(value);
                }
                said.push_str(&line);
                said.push('\n');
            }
            _ => return Err(said),
        }
    }
}

/// A running WebDriver server.
pub(crate) struct Driver {
    pub(crate) process: Served,
    pub(crate) port: u16,
    /// The driver's temp directory, where it makes the browser's profile.
    /// A driver that is killed cannot remove the profile, so whoever stops
    /// the driver removes this, once the browser has stopped too.
    pub(crate) scratch: Profile,
}

/// Starts the WebDriver server (chromedriver or geckodriver) on a free
/// local port and waits until it says it is listening. The port is picked
/// by binding and releasing it, so another process can take it first; the
/// driver then exits and we try again.
pub(crate) async fn start_driver(options: &LaunchOptions) -> ToolResult<Driver> {
    let binary = options.driver()?;
    let name = options.browser.driver_name();
    let mut scratch = Profile::new("spul-driver-")
        .map_err(|e| internal(format!("cannot make a temp directory for {name}: {e}")))?;
    let mut failures = Vec::new();
    for _ in 0..3 {
        let started = try_start_driver(options.browser, binary, &mut scratch);
        match timeout(SERVER_STARTUP, started).await {
            Ok(Ok((process, port))) => {
                crate::counts::started();
                return Ok(Driver {
                    process,
                    port,
                    scratch,
                });
            }
            Ok(Err(e)) => failures.push(e.to_string()),
            Err(_) => {
                return Err(internal(format!(
                    "{name} did not start listening within {SERVER_STARTUP:?}"
                )))
            }
        }
    }
    Err(internal(failures.join("\n")))
}

async fn try_start_driver(
    browser: BrowserKind,
    binary: &Path,
    scratch: &mut Profile,
) -> ToolResult<(Served, u16)> {
    let port = {
        let probe = std::net::TcpListener::bind("127.0.0.1:0").map_err(internal)?;
        probe.local_addr().map_err(internal)?.port()
    };
    let mut command = Command::new(binary);
    command.arg(format!("--port={port}"));
    // Both drivers make the browser's profile in the temp directory. On
    // Linux, TMPDIR is where that is, and on Windows TMP and TEMP. Chrome on
    // macOS may not read TMPDIR, so there a killed driver can still leave a
    // profile behind.
    for name in ["TMPDIR", "TMP", "TEMP"] {
        command.env(name, scratch.path());
    }
    if browser == BrowserKind::Firefox {
        // Firefox's BiDi server on a port it picks, so sessions can run
        // side by side (geckodriver's default is always 9222).
        command.arg("--websocket-port=0");
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut driver = Served::start(&mut command)
        .map_err(|e| internal(format!("cannot start {}: {e}", binary.display())))?;
    scratch.used_by(&mut driver.0);
    let stdout = driver.0.stdout.take().expect("stdout is piped");
    // chromedriver: "... started successfully on port N"; geckodriver:
    // "... Listening on 127.0.0.1:N".
    wait_for_line(stdout, |line| {
        (line.contains("started successfully") || line.contains("Listening on")).then_some(())
    })
    .await
    .map_err(|said| {
        internal(format!(
            "{} exited before listening on port {port}:\n{said}",
            browser.driver_name()
        ))
    })?;
    Ok((driver, port))
}

/// What a session drives: a top-level browsing context over a connection,
/// and the queue of its probe's messages.
struct Driving<'a> {
    bidi: &'a BidiClient,
    /// Where to note what outlives the tab, if its browser does.
    left: Option<&'a Leftovers>,
    /// The tab in front.
    context: String,
    /// Whether it goes where the app opens a tab. The browser's own session,
    /// whose probes are in one tab alone, does not.
    follows: bool,
    tabs: &'a Tabs,
    /// Where preload scripts run: the context and its frames, or a whole
    /// user context (popups included).
    scope: Value,
    probe: &'a Mutex<mpsc::UnboundedReceiver<BidiEvent>>,
    navigations: &'a Mutex<Navigations>,
    realms: &'a Mutex<mpsc::UnboundedReceiver<BidiEvent>>,
    imports: &'a Mutex<Imports>,
    opened: &'a Opened,
    /// Which frame input goes to.
    input: &'a crate::input::Router,
    dialogs: &'a FileDialogs,
    history: &'a History,
    /// The browser's lane, unless this is the tab that uses it: that one
    /// asks the cookie store, as in Chrome.
    lane: Option<&'a Lane>,
    kind: BrowserKind,
    falls_silent: bool,
    /// Whether a press is a finger's.
    touch: bool,
}

/// Releases the mouse's button, where it is.
fn button_up() -> Value {
    json!([{
        "type": "pointer",
        "id": "spul-mouse",
        "parameters": {"pointerType": "mouse"},
        "actions": [{"type": "pointerUp", "button": 0}],
    }])
}

impl Driving<'_> {
    /// Waits until the new document is interactive (DOMContentLoaded).
    /// Settling beyond that is the probe's job.
    async fn navigate(&self, url: &str) -> ToolResult<()> {
        // The next page is not to hear of a button that this one saw pressed.
        if self.input.button_down() {
            let _ = self.perform_input(button_up()).await;
        }
        self.input.reset();
        self.history.forget();
        self.bidi
            .command(
                "browsingContext.navigate",
                json!({"context": self.context, "url": url, "wait": "interactive"}),
            )
            .await?;
        Ok(())
    }

    async fn add_preload_script(&self, source: &str) -> ToolResult<String> {
        let result = self
            .bidi
            .command("script.addPreloadScript", {
                let mut params = json!({
                    "functionDeclaration": over_the_link(source),
                    "arguments": [probe_channel()],
                });
                if let (Value::Object(p), Value::Object(scope)) = (&mut params, &self.scope) {
                    p.extend(scope.clone());
                }
                params
            })
            .await?;
        let id = result["script"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| internal(format!("addPreloadScript returned no script id: {result}")))?;
        if let Some(left) = self.left {
            left.lock().preloads.push(id.clone());
        }
        Ok(id)
    }

    async fn probe_call(&self, command: Value) -> ToolResult<Value> {
        self.probe_call_in(&self.context, &command).await
    }

    async fn probe_call_from(&self, command: Value) -> ToolResult<(Option<String>, Value)> {
        self.probe_call_from_in(&self.context, &command).await
    }

    async fn remove_preload_script(&self, id: &str) -> ToolResult<()> {
        self.bidi
            .command("script.removePreloadScript", json!({"script": id}))
            .await?;
        if let Some(left) = self.left {
            left.lock().preloads.retain(|known| known != id);
        }
        Ok(())
    }

    async fn probe_call_documents(&self, command: Value) -> ToolResult<Vec<ToolResult<Value>>> {
        self.probe_call_some(&self.context, &command, 0).await
    }

    /// The documents of the session's other tabs come last.
    async fn probe_call_frames(&self, command: Value) -> ToolResult<Vec<ToolResult<Value>>> {
        let mut replies = self.probe_call_some(&self.context, &command, 1).await?;
        for tab in self.tabs.others() {
            // One that has just closed has nothing to say.
            let said = self.probe_call_some(&tab, &command, 0).await;
            replies.extend(said.unwrap_or_default());
        }
        Ok(replies)
    }

    /// Calls the probe in every document but the first `skip` (the
    /// top-level document is first).
    async fn probe_call_some(
        &self,
        tab: &str,
        command: &Value,
        skip: usize,
    ) -> ToolResult<Vec<ToolResult<Value>>> {
        let tree = self
            .bidi
            .command("browsingContext.getTree", json!({"root": tab}))
            .await?;
        let mut contexts = Vec::new();
        for root in tree["contexts"].as_array().into_iter().flatten() {
            self.documents(root, &mut contexts).await;
        }
        let mut replies = Vec::with_capacity(contexts.len());
        for context in contexts.into_iter().skip(skip) {
            replies.push(self.probe_call_in(&context, command).await);
        }
        Ok(replies)
    }

    /// Asks the page nothing, to hear what it said before its answer.
    fn ask_page(&self) -> Awaited {
        self.bidi.send("script.callFunction", noop(&self.context))
    }

    /// Asks the browser something that it answers once it has told of the
    /// requests that the page made before.
    fn ask_browser(&self) -> Awaited {
        match self.lane {
            Some(lane) => lane.ask(self.bidi),
            None => self.bidi.send(
                "storage.getCookies",
                json!({
                    "filter": {"name": "spul"},
                    "partition": {"type": "context", "context": self.context},
                }),
            ),
        }
    }

    /// The realm of the document's window: BiDi gives each document its own.
    async fn document(&self) -> ToolResult<Option<String>> {
        let result = self
            .bidi
            .command("script.callFunction", noop(&self.context))
            .await?;
        Ok(result["realm"].as_str().map(str::to_owned))
    }

    /// Cancel-safe: an unread message stays queued if the caller gives up.
    /// `None` if another tab is in front now, which is to be asked.
    async fn next_probe_message_from(&self) -> ToolResult<Option<(Option<String>, ProbeMessage)>> {
        let mut probe = self.probe.lock().await;
        let mut navigations = self.navigations.lock().await;
        let mut realms = self.realms.lock().await;
        let mut imports = self.imports.lock().await;
        let event = loop {
            while let Some(news) = imports.news() {
                self.tell(&mut imports, news);
            }
            if let Some(event) = self.history.said_before() {
                break Some(event);
            }
            tokio::select! {
                biased;
                event = probe.recv() => {
                    // A page behind this one goes on.
                    if event.as_ref().is_some_and(|e| {
                        !self.tabs.hears(&e.params["source"], &remote_value_to_json(&e.params["data"]))
                    }) {
                        continue;
                    }
                    let kind = event.as_ref().map(|e| message_type(&e.params["data"]));
                    match kind {
                        // Something it asked for before may be told of later.
                        Some(Some("idle")) if imports.load_code() => {
                            imports.hold(event);
                            imports.asking(self.ask_page());
                        }
                        Some(Some("idle" | "busy")) => {
                            imports.hold(None);
                            break event;
                        }
                        _ => break event,
                    }
                }
                // Its page had nothing to add, or it would be in its queue.
                () = std::future::ready(()), if imports.holds() && imports.told() => {
                    let asked = match imports.next_round() {
                        None => break imports.take_held(),
                        Some(Round::Page) => self.ask_page(),
                        Some(Round::Browser) => self.ask_browser(),
                    };
                    imports.asking(asked);
                }
                news = imports.progress() => if let Some(news) = news {
                    self.tell(&mut imports, news);
                },
                stayed = navigations.stayed(&self.context) => {
                    let ended = ProbeCommand::NavigationEnded {
                        url: stayed.url,
                        download: stayed.download.then_some(true),
                    };
                    // A page with no probe is not waiting for it either.
                    for context in &stayed.contexts {
                        self.bidi.send_and_forget(
                            "script.callFunction",
                            probe_call_params(context, &json!(ended)),
                        );
                    }
                }
                event = realms.recv() => match event {
                    Some(event) => self.reconnect(&event),
                    // The connection closed; the probe's queue says so.
                    None => std::future::pending().await,
                },
                news = self.tabs.news() => if self.hear_of_tabs(news) {
                    // What the tab that is gone said last does not count.
                    imports.hold(None);
                    return Ok(None);
                },
                () = self.history.arrived(&self.context) => {
                    let mark = ProbeCommand::Mark { reason: Some(MarkReason::Lifecycle) };
                    self.bidi.send_and_forget(
                        "script.callFunction",
                        probe_call_params(&self.context, &json!(mark)),
                    );
                }
            }
        };
        let Some(event) = event else {
            return Err(internal("the browser connection closed"));
        };
        let data = remote_value_to_json(&event.params["data"]);
        let message = serde_json::from_value(data.clone())
            .map_err(|e| internal(format!("bad probe message {data}: {e}")))?;
        if matches!(&message, ProbeMessage::Busy { reasons, .. } if reasons.iter().any(|r| r == "load"))
        {
            // The page that was coming is here.
            self.history.forget();
        }
        let realm = event.params["source"]["realm"].as_str();
        Ok(Some((realm.map(str::to_owned), message)))
    }

    /// Acts on what happened to the tabs, and says whether another is in front
    /// for it.
    fn hear_of_tabs(&self, news: tabs::News) -> bool {
        match news {
            tabs::News::Opened { by } => {
                // The page waits for this.
                let known = json!(ProbeCommand::TabOpened);
                self.bidi.send_and_forget(
                    "script.callFunction",
                    probe_call_params(by.as_deref().unwrap_or(&self.context), &known),
                );
                false
            }
            tabs::News::FrontGone => self.go_back(),
        }
    }

    /// Brings the tab that the one in front was opened from to the front
    /// again, and marks it. Says whether there is one.
    fn go_back(&self) -> bool {
        let Some(behind) = self.tabs.go_back() else {
            return false;
        };
        self.input.reset();
        self.history.goes_on_in_a_tab_with(behind.history_before);
        let mark = ProbeCommand::Mark {
            reason: Some(MarkReason::Lifecycle),
        };
        self.bidi.send_and_forget(
            "browsingContext.activate",
            json!({"context": behind.context}),
        );
        self.bidi.send_and_forget(
            "script.callFunction",
            probe_call_params(&behind.context, &json!(mark)),
        );
        true
    }

    async fn follow(&self) -> ToolResult<bool> {
        if !self.follows {
            return Ok(false);
        }
        let mut moved = self.hear_of_all_tabs().await;
        if self.tabs.bring_opened(self.history.before()) {
            moved = true;
            self.input.reset();
            // A tab that a page opens has no entry before that page.
            self.history.goes_on_in_a_tab_with(0);
            self.arrived_in(&self.tabs.front()).await;
        }
        self.files_come().await?;
        if moved {
            self.imports.lock().await.hold(None);
        }
        Ok(moved)
    }

    async fn watched(&self) -> ToolResult<()> {
        let front = self.tabs.front();
        if !self.tabs.came_unwatched(&front) {
            return Ok(());
        }
        // It may have gone on to a page that was watched.
        let page = self.page_in(&front).await;
        if page.ends_with(LATE) {
            return Err(internal(RAN_UNWATCHED));
        }
        Ok(())
    }

    /// The state of a tab's page, its address, and `LATE` if the probe came
    /// after its scripts. Between two pages a tab can have none. Firefox's own
    /// page for an address that did not load is never complete.
    async fn page_in(&self, tab: &str) -> String {
        let ask = json!({
            "functionDeclaration": "() => [document.documentURI.startsWith('about:neterror')\
                ? 'complete' : document.readyState, location.href]\
                .concat(globalThis.__spulProbe?.late ?? document.scripts.length > 0 ? 'late' : [])\
                .join(' ')",
            "target": {"context": tab},
            "awaitPromise": false,
        });
        let answer = self.bidi.command("script.callFunction", ask).await;
        let answer = answer.unwrap_or_default();
        let page = answer["result"]["value"].as_str().unwrap_or_default();
        page.to_owned()
    }

    async fn hear_of_all_tabs(&self) -> bool {
        let mut moved = false;
        for news in self.tabs.news_so_far().await {
            moved |= self.hear_of_tabs(news);
        }
        moved
    }

    /// Waits until a tab just opened shows its page. It starts out empty, as
    /// one that never gets a page stays, and the browser says that a page is
    /// coming a moment after it tells of the tab. A tab that closes, as one
    /// for a download does, is not waited for. Remembers one that
    /// may have run scripts before the probe came.
    async fn arrived_in(&self, tab: &str) {
        let start = Instant::now();
        while start.elapsed() < TAB_LOADS {
            self.hear_of_all_tabs().await;
            if self.tabs.front() != tab {
                return;
            }
            if self.tabs.awaits_page(tab) {
                tokio::time::sleep(TAB_ASKED_AFTER).await;
                continue;
            }
            let page = self.page_in(tab).await;
            if page.ends_with(LATE) {
                self.tabs.arrived_unwatched(tab);
                return;
            }
            match page.strip_prefix("complete ") {
                Some("about:blank" | "") => {
                    let mut navigations = self.navigations.lock().await;
                    let comes = navigations.sets_off(tab) || navigations.file_comes(tab, false);
                    drop(navigations);
                    if !comes && start.elapsed() >= TAB_SETS_OFF {
                        return;
                    }
                }
                Some(_) => return,
                None => {}
            }
            tokio::time::sleep(TAB_ASKED_AFTER).await;
        }
    }

    /// Waits until the browser has the files that came in new tabs in place of
    /// a page. No page waits for those.
    async fn files_come(&self) -> ToolResult<()> {
        let start = Instant::now();
        let gone = self.tabs.take_gone();
        while start.elapsed() < TAB_LOADS {
            let mut navigations = self.navigations.lock().await;
            if !gone.iter().any(|tab| navigations.file_comes(tab, true)) {
                return Ok(());
            }
            drop(navigations);
            tokio::time::sleep(TAB_ASKED_AFTER).await;
        }
        Err(internal(format!(
            "a file that the app asked for in a new tab is not all there after {} s",
            TAB_LOADS.as_secs()
        )))
    }

    async fn close_tab(&self) -> ToolResult<bool> {
        if !self.follows {
            return Ok(false);
        }
        // One that has just closed itself is the one that was to close.
        let mut gone = self.hear_of_all_tabs().await;
        if !gone {
            // One that has yet to come to the front is what a person sees.
            self.tabs.bring_opened(self.history.before());
            if !self.tabs.any_behind() {
                return Ok(false);
            }
            self.history
                .a_step_comes_next(&mut *self.probe.lock().await);
            let front = json!({"context": self.tabs.front()});
            self.bidi.command("browsingContext.close", front).await?;
            gone = self.go_back();
        }
        self.imports.lock().await.hold(None);
        Ok(gone)
    }

    /// Tells a document of code it asked for.
    fn tell(&self, imports: &mut Imports, News { realm, command }: News) {
        let call = probe_call_params_to(json!({"realm": realm}), &command);
        imports.telling(self.bidi.send("script.callFunction", call));
    }

    /// Reconnects the page if an event says that the context shows another.
    fn reconnect(&self, event: &BidiEvent) {
        // A sandbox shares the page, not its globals.
        let context = event.params["context"].as_str().unwrap_or_default();
        if !(context == self.context || self.tabs.others().iter().any(|tab| tab == context))
            || !event.params["sandbox"].is_null()
        {
            return;
        }
        self.bidi.send_and_forget(
            "script.callFunction",
            json!({
                "functionDeclaration": RECONNECT,
                "arguments": [probe_channel()],
                "target": {"realm": event.params["realm"]},
                "awaitPromise": false,
            }),
        );
    }

    /// Whether the page says it is hidden. Between two pages there may be
    /// none to ask, and none to show.
    async fn hidden(&self) -> bool {
        let hidden = json!({
            "expression": "document.hidden",
            "target": {"context": self.context},
            "awaitPromise": false,
        });
        let hidden = self.bidi.command("script.evaluate", hidden).await;
        hidden.is_ok_and(|r| r["result"]["value"] == true)
    }

    async fn show(&self) -> ToolResult<bool> {
        // Only another tab hides a page, so a session that has opened none
        // is not asked. Firefox makes a tab before it brings it to the
        // front, so a page still visible may be hidden the next moment.
        let shown = match self.opened.since_last_asked(&self.context) {
            Others::None => true,
            Others::New => false,
            Others::Known => !self.hidden().await,
        };
        if shown {
            return Ok(false);
        }
        self.bidi
            .command("browsingContext.activate", json!({"context": self.context}))
            .await?;
        Ok(true)
    }

    async fn traverse_history(&self, step: HistoryStep) -> ToolResult<Traversed> {
        self.input.reset();
        // All the page has said so far comes before its answer to this. One
        // that is just going has no answer, and what it said is here too.
        let _ = self.document().await;
        self.history
            .a_step_comes_next(&mut *self.probe.lock().await);
        let (traversed, mark) = self
            .history
            .traverse(self.bidi, self.kind, &self.context, step)
            .await?;
        if mark {
            let mark = json!(ProbeCommand::Mark {
                reason: Some(MarkReason::Lifecycle),
            });
            // A frame that is gone, or has no probe, has nothing to say.
            let _ = self.probe_call_frames(mark.clone()).await;
            // The app may answer the step by leaving the page, which takes
            // the mark away. The page it goes to has its own.
            self.bidi.send_and_forget(
                "script.callFunction",
                probe_call_params(&self.context, &mark),
            );
        }
        Ok(traversed)
    }

    /// See [`Tab::reload`].
    async fn reload(&self) -> ToolResult<()> {
        self.input.reset();
        self.history.forget();
        // The page may have loaded again by itself just before, which must
        // not pass for this load: all it has said comes before its answer.
        let _ = self.document().await;
        self.history
            .a_step_comes_next(&mut *self.probe.lock().await);
        if self.kind == BrowserKind::Firefox {
            // Firefox puts back what was typed and checked, unless it bypasses
            // its cache: a test would pass on an app that saved nothing. BiDi's
            // `ignoreCache` asks for that, and Firefox does not have it yet
            // (<https://bugzilla.mozilla.org/show_bug.cgi?id=1851561>), but its
            // own `reload(true)` does the same. Like a reload with Shift held,
            // it bypasses a service worker too.
            let reload = json!({
                "expression": "location.reload(true)",
                "target": {"context": self.context, "sandbox": "spul-reload"},
                "awaitPromise": false,
            });
            self.bidi.command("script.evaluate", reload).await?;
            return Ok(());
        }
        self.bidi
            .command(
                "browsingContext.reload",
                json!({"context": self.context, "wait": "interactive"}),
            )
            .await?;
        Ok(())
    }

    /// See [`Tab::reload_passes_a_worker`].
    async fn reload_passes_a_worker(&self) -> ToolResult<bool> {
        if self.kind != BrowserKind::Firefox {
            return Ok(false);
        }
        // One that has not taken this page would still answer for the next.
        let worker = json!({
            "expression": "(async () => {
                const worker = await navigator.serviceWorker?.getRegistration();
                return !!worker?.active;
            })()",
            "target": {"context": self.context, "sandbox": "spul-reload"},
            "awaitPromise": true,
        });
        let answer = self.bidi.command("script.evaluate", worker).await?;
        Ok(answer["result"]["value"] == true)
    }

    /// See [`Tab::loaded`].
    async fn loaded(&self) -> ToolResult<()> {
        if self.kind != BrowserKind::Firefox {
            return Ok(());
        }
        // Its address is still that of the page that did not come.
        let from = json!({
            "expression": "document.documentURI",
            "target": {"context": self.context, "sandbox": "spul-reload"},
            "awaitPromise": false,
        });
        let answer = self.bidi.command("script.evaluate", from).await?;
        let from = answer["result"]["value"].as_str().unwrap_or_default();
        let why = ["about:neterror?e=", "about:certerror?e="];
        let Some(why) = why.iter().find_map(|page| from.strip_prefix(page)) else {
            return Ok(());
        };
        let why = why.split('&').next().unwrap_or_default();
        Err(internal(format!("the page did not load: NS_ERROR_ {why}")))
    }

    /// See [`Tab::address`].
    async fn address(&self) -> ToolResult<String> {
        let href = json!({
            "expression": "location.href",
            "target": {"context": self.context},
            "awaitPromise": false,
        });
        let answer = self.bidi.command("script.evaluate", href).await?;
        let href = answer["result"]["value"].as_str().map(str::to_owned);
        href.ok_or_else(|| internal(format!("location.href answered {answer}")))
    }

    async fn perform_input(&self, actions: Value) -> ToolResult<()> {
        self.history.forget();
        // The input can send away a page shown again since the last one
        // settled, which would take its mark with it. Whoever holds the
        // queue is settling, and reconnects it.
        if let Ok(mut realms) = self.realms.try_lock() {
            while let Ok(event) = realms.try_recv() {
                self.reconnect(&event);
            }
        }
        // Firefox delivers input only to the frame it is sent to, and
        // Chrome on macOS only sometimes reaches a cross-origin frame.
        let (context, actions) = self.input.route(self.bidi, &self.context, actions).await?;
        self.input.sending(&actions);
        let performed = self.bidi.command(
            "input.performActions",
            json!({"context": context, "actions": actions}),
        );
        tokio::pin!(performed);
        let performed = match tokio::time::timeout(INPUT_SLOW, &mut performed).await {
            Ok(performed) => performed,
            Err(_) => match silent(self.bidi, self.falls_silent).await {
                Some(silent) => return Err(silent),
                None => performed.await,
            },
        };
        if performed.is_err() && self.input.left_held(&actions) {
            // The frame it was pressed in is gone, and the page around it is
            // not: there the button is still down.
            let up = json!({"context": self.context, "actions": button_up()});
            let _ = self.bidi.command("input.performActions", up).await;
        }
        self.input.sent(&actions);
        Ok(performed.map(drop)?)
    }

    async fn capture_frame(&self) -> ToolResult<Vec<u8>> {
        let result = self
            .bidi
            .command(
                "browsingContext.captureScreenshot",
                json!({"context": self.context}),
            )
            .await?;
        let data = result["data"]
            .as_str()
            .ok_or_else(|| internal("captureScreenshot returned no data"))?;
        base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|e| internal(format!("screenshot is not base64: {e}")))
    }
}

/// Implements [`BrowserSession`] by handing each call to [`Driving`].
macro_rules! drive_session {
    ($t:ty) => {
        #[async_trait]
        impl BrowserSession for $t {
            fn touch(&self) -> bool {
                self.driving().touch
            }
            /// Waits until the new document is interactive
            /// (DOMContentLoaded). Settling beyond that is the probe's job.
            async fn navigate(&self, url: &str) -> ToolResult<()> {
                self.driving().navigate(url).await
            }
            async fn add_preload_script(&self, source: &str) -> ToolResult<String> {
                self.driving().add_preload_script(source).await
            }
            async fn probe_call(&self, command: Value) -> ToolResult<Value> {
                self.driving().probe_call(command).await
            }
            async fn probe_call_from(&self, command: Value) -> ToolResult<(Option<String>, Value)> {
                self.driving().probe_call_from(command).await
            }
            async fn probe_snapshot(&self, frame: Option<&str>) -> ToolResult<Option<Snapshot>> {
                self.driving().probe_snapshot(frame).await
            }
            async fn probe_call_frame(
                &self,
                frame: &str,
                command: Value,
            ) -> ToolResult<Option<Value>> {
                self.driving().probe_call_frame(frame, &command).await
            }
            async fn frame_document(&self, frame: &str) -> ToolResult<Option<String>> {
                self.driving().frame_document(frame).await
            }
            async fn remove_preload_script(&self, id: &str) -> ToolResult<()> {
                self.driving().remove_preload_script(id).await
            }
            async fn probe_call_documents(
                &self,
                command: Value,
            ) -> ToolResult<Vec<ToolResult<Value>>> {
                self.driving().probe_call_documents(command).await
            }
            async fn probe_call_frames(
                &self,
                command: Value,
            ) -> ToolResult<Vec<ToolResult<Value>>> {
                self.driving().probe_call_frames(command).await
            }
            /// Cancel-safe: an unread message stays queued if the caller
            /// gives up.
            async fn next_probe_message(&self) -> ToolResult<ProbeMessage> {
                Ok(BrowserSession::next_probe_message_from(self).await?.1)
            }
            async fn document(&self) -> ToolResult<Option<String>> {
                self.driving().document().await
            }
            /// Cancel-safe, as `next_probe_message` is.
            async fn next_probe_message_from(&self) -> ToolResult<(Option<String>, ProbeMessage)> {
                loop {
                    if let Some(said) = self.driving().next_probe_message_from().await? {
                        return Ok(said);
                    }
                }
            }
            async fn follow(&self) -> ToolResult<bool> {
                self.driving().follow().await
            }
            async fn watched(&self) -> ToolResult<()> {
                self.driving().watched().await
            }
            async fn close_tab(&self) -> ToolResult<bool> {
                self.driving().close_tab().await
            }
            fn in_front(&self) -> Option<String> {
                Some(self.driving().context)
            }
            async fn show(&self) -> ToolResult<bool> {
                self.driving().show().await
            }
            async fn language(&self) -> ToolResult<Option<String>> {
                Ok(Some(self.whole().own_language().await))
            }
            async fn traverse_history(&self, step: HistoryStep) -> ToolResult<Traversed> {
                self.driving().traverse_history(step).await
            }
            async fn perform_input(&self, actions: Value) -> ToolResult<()> {
                self.driving().perform_input(actions).await
            }
            fn button_down(&self) -> bool {
                self.driving().input.button_down()
            }
            /// Firefox takes no point outside the frame that input is sent to, and
            /// Chrome none above or left of it.
            fn drags_out_to(&self, to: (f64, f64)) -> bool {
                let driving = self.driving();
                driving.kind != BrowserKind::Firefox && driving.input.below_start(to)
            }
            async fn file_dialog(&self, within: Duration) -> ToolResult<Option<FileDialog>> {
                self.driving().dialogs.next(within).await
            }
            async fn pick_files(&self, dialog: &FileDialog, files: &[PathBuf]) -> ToolResult<()> {
                files::pick(self.driving().bidi, dialog, files).await
            }
            async fn capture_frame(&self) -> ToolResult<Vec<u8>> {
                self.driving().capture_frame().await
            }
        }
    };
}

drive_session!(Browser);
drive_session!(Tab);

impl Browser {
    fn whole(&self) -> &Browser {
        self
    }

    /// The language of the browser itself, as its first tab has it: no session
    /// sets another there. Empty if the tab does not say.
    async fn own_language(&self) -> String {
        if let Some(known) = self.language.get() {
            return known.clone();
        }
        let asked = json!({
            "expression": "Intl.DateTimeFormat().resolvedOptions().locale",
            "target": {"context": self.context, "sandbox": "spul-language"},
            "awaitPromise": false,
        });
        let said = self.bidi.command("script.evaluate", asked).await;
        let said = said
            .ok()
            .and_then(|s| Some(s["result"]["value"].as_str()?.to_owned()));
        match said {
            Some(language) => self.language.get_or_init(|| language).clone(),
            None => String::new(),
        }
    }

    fn driving(&self) -> Driving<'_> {
        Driving {
            bidi: &self.bidi,
            left: None,
            context: self.context.clone(),
            follows: false,
            tabs: &self.tabs,
            scope: json!({"contexts": [self.context]}),
            probe: &self.probe,
            navigations: &self.navigations,
            realms: &self.realms,
            imports: &self.imports,
            opened: &self.opened,
            input: &self.input,
            dialogs: &self.dialogs,
            history: &self.history,
            lane: None,
            kind: self.kind,
            falls_silent: self.falls_silent,
            touch: false,
        }
    }
}

/// The `type` of a probe message, as a BiDi `RemoteValue`.
pub(crate) fn message_type(data: &Value) -> Option<&str> {
    let mut entries = data["value"].as_array()?.iter();
    entries.find(|e| e[0] == "type")?[1]["value"].as_str()
}

/// Turns a BiDi `RemoteValue` back into plain JSON. Values JSON cannot hold
/// (`undefined`, `NaN`, functions, nodes and so on) become `null`, except
/// that an object field holding `undefined` is left out, as in
/// `JSON.stringify`.
pub fn remote_value_to_json(value: &Value) -> Value {
    let inner = &value["value"];
    match value["type"].as_str().unwrap_or_default() {
        "string" | "boolean" | "date" => inner.clone(),
        "number" => match inner {
            Value::Number(_) => inner.clone(),
            Value::String(s) if s == "-0" => json!(0),
            _ => Value::Null,
        },
        "bigint" => inner
            .as_str()
            .and_then(|s| s.parse::<i64>().ok())
            .map_or_else(|| inner.clone(), Value::from),
        "array" | "set" => Value::Array(
            inner
                .as_array()
                .map(|items| items.iter().map(remote_value_to_json).collect())
                .unwrap_or_default(),
        ),
        "object" | "map" => {
            let mut object = Map::new();
            for pair in inner.as_array().into_iter().flatten() {
                let key = match &pair[0] {
                    Value::String(key) => key.clone(),
                    remote => match remote_value_to_json(remote) {
                        Value::String(key) => key,
                        other => other.to_string(),
                    },
                };
                if pair[1]["type"] != "undefined" {
                    object.insert(key, remote_value_to_json(&pair[1]));
                }
            }
            Value::Object(object)
        }
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_chrome_with_the_fault_is_taken_to_fall_silent() {
        let of = |kind, version: &str| {
            falls_silent(kind, &json!({"capabilities": {"browserVersion": version}}))
        };
        assert!(of(BrowserKind::Chrome, "159.0.8154.112"));
        assert!(of(BrowserKind::Chrome, "160.0.8185.0"));
        assert!(!of(BrowserKind::Chrome, "160.0.8186.0"));
        assert!(!of(BrowserKind::Chrome, "161.0.8219.4"));
        assert!(!of(BrowserKind::Chrome, "unknown"));
        // Edge has build numbers of its own.
        assert!(of(BrowserKind::Edge, "159.0.4402.72"));
        assert!(!of(BrowserKind::Edge, "160.0.4440.10"));
        assert!(!of(BrowserKind::Firefox, "140.0.1"));
        assert!(!falls_silent(BrowserKind::Chrome, &json!({})));
    }

    /// What [`first_tab`] makes of a browser that answers with these tabs.
    async fn first_of(tabs: Value) -> ToolResult<Option<String>> {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/session", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut client = tokio_tungstenite::accept_async(stream).await.unwrap();
            let asked = client.next().await.unwrap().unwrap().into_text().unwrap();
            let asked: Value = serde_json::from_str(&asked).unwrap();
            assert_eq!(asked["method"], "browsingContext.getTree");
            let tree = json!({"contexts": tabs});
            let reply = json!({"type": "success", "id": asked["id"], "result": tree});
            let reply = Message::Text(reply.to_string().into());
            client.send(reply).await.unwrap();
            client.next().await;
        });
        let bidi = BidiClient::connect(&url).await.unwrap();
        first_tab(&bidi, BrowserKind::Firefox).await
    }

    #[tokio::test]
    async fn a_first_tab_without_an_id_is_told_from_no_tab() {
        let tab = |id: Value| json!([{"context": id, "url": "about:blank"}]);
        let named = first_of(tab(json!("tab"))).await.unwrap();
        assert_eq!(named.as_deref(), Some("tab"));
        assert_eq!(first_of(tab(Value::Null)).await.unwrap(), None);
        let error = first_of(json!([])).await.unwrap_err().to_string();
        assert!(error.contains("no browsing context"), "{error}");
    }

    #[tokio::test]
    async fn a_browser_whose_tab_has_no_id_is_started_again() {
        let starts = std::cell::Cell::new(0);
        let start = |good: usize| {
            starts.set(starts.get() + 1);
            let started = (starts.get() == good).then_some("browser");
            async move { ToolResult::Ok(started) }
        };
        let firefox = BrowserKind::Firefox;
        let second = with_a_named_tab(firefox, || start(2)).await;
        assert_eq!((second.unwrap(), starts.get()), ("browser", 2));

        starts.set(0);
        let never = with_a_named_tab(firefox, || start(0)).await;
        let error = never.unwrap_err().to_string();
        assert!(
            error.contains("firefox gave its first tab no id"),
            "{error}"
        );
        assert_eq!(starts.get(), STARTS);
    }

    fn options() -> LaunchOptions {
        LaunchOptions {
            binary: Some("/opt/chrome".into()),
            args: vec!["--no-sandbox".into()],
            ..LaunchOptions::chrome("chromedriver")
        }
    }

    fn firefox() -> LaunchOptions {
        LaunchOptions {
            args: vec!["-safe-mode".into()],
            ..LaunchOptions::firefox("/opt/firefox")
        }
    }

    #[test]
    fn spul_settings_join_the_callers_firefox_options_for_geckodriver() {
        let mut caps = json!({"alwaysMatch": {"moz:firefoxOptions": {"args": ["-private"], "binary": "/mine"}}});
        firefox().apply_for_driver(&mut caps);
        assert_eq!(
            caps,
            json!({"alwaysMatch": {"moz:firefoxOptions": {
                "args": ["-private", "-headless", "-safe-mode"],
                "binary": "/opt/firefox",
                "prefs": {
                    "network.protocol-handler.external-default": false,
                    "network.protocol-handler.external.mailto": false
                }
            }}})
        );
    }

    #[test]
    fn a_clients_own_firefox_settings_stay() {
        let mail = "network.protocol-handler.external.mailto";
        let mut caps = json!({"alwaysMatch": {"moz:firefoxOptions": {
            "prefs": {"intl.accept_languages": "fr", mail: true}
        }}});
        firefox().apply_for_driver(&mut caps);
        assert_eq!(
            caps["alwaysMatch"]["moz:firefoxOptions"]["prefs"],
            json!({
                "intl.accept_languages": "fr",
                "network.protocol-handler.external-default": false,
                mail: true
            })
        );
    }

    #[test]
    fn firefox_bidi_capabilities_pass_as_they_are() {
        // Spul starts Firefox itself; it ignores moz:firefoxOptions here.
        let mut caps = json!({"alwaysMatch": {"acceptInsecureCerts": true}});
        firefox().apply(&mut caps);
        assert_eq!(caps, json!({"alwaysMatch": {"acceptInsecureCerts": true}}));
        let mut caps = json!(null);
        firefox().apply(&mut caps);
        assert_eq!(caps, json!({}));
    }

    fn vars(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<std::ffi::OsString> {
        let pairs: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |name| pairs.iter().find(|(k, _)| k == name).map(|(_, v)| v.into())
    }

    fn nothing_on_path(_: &str) -> Option<PathBuf> {
        None
    }

    #[test]
    fn the_environment_chooses_chrome_by_default() {
        let options = LaunchOptions::from_vars(
            vars(&[
                ("SPUL_CHROMEDRIVER", "/cd"),
                ("SPUL_CHROME_ARGS", "--a  --b"),
            ]),
            nothing_on_path,
        )
        .unwrap();
        assert_eq!(
            options,
            LaunchOptions {
                args: vec!["--a".into(), "--b".into()],
                ..LaunchOptions::chrome("/cd")
            }
        );
    }

    #[test]
    fn the_environment_can_choose_firefox() {
        let options = LaunchOptions::from_vars(
            vars(&[
                ("SPUL_BROWSER", "Firefox"),
                ("SPUL_FIREFOX_ARGS", "-safe-mode"),
                ("SPUL_CHROMEDRIVER", "/cd"),
            ]),
            |program| (program == "firefox").then(|| PathBuf::from("/usr/bin/firefox")),
        )
        .unwrap();
        assert_eq!(
            options,
            LaunchOptions {
                args: vec!["-safe-mode".into()],
                ..LaunchOptions::firefox("/usr/bin/firefox")
            }
        );
        let with_driver = LaunchOptions::from_vars(
            vars(&[
                ("SPUL_BROWSER", "firefox"),
                ("SPUL_FIREFOX", "/ff"),
                ("SPUL_GECKODRIVER", "/gd"),
            ]),
            nothing_on_path,
        )
        .unwrap();
        assert_eq!(with_driver.driver, Some("/gd".into()));
    }

    #[test]
    fn the_environment_says_what_is_missing() {
        let no_firefox =
            LaunchOptions::from_vars(vars(&[("SPUL_BROWSER", "firefox")]), nothing_on_path);
        assert!(no_firefox.unwrap_err().contains("SPUL_FIREFOX"));
        let no_driver = LaunchOptions::from_vars(vars(&[]), nothing_on_path);
        assert!(no_driver.unwrap_err().contains("SPUL_CHROMEDRIVER"));
        let unknown =
            LaunchOptions::from_vars(vars(&[("SPUL_BROWSER", "netscape")]), nothing_on_path);
        assert!(unknown.unwrap_err().contains("netscape"));
    }

    #[test]
    fn a_firefox_without_geckodriver_cannot_serve_classic_clients() {
        let err = LaunchOptions::firefox("/ff").driver().unwrap_err();
        assert!(err.to_string().contains("SPUL_GECKODRIVER"), "{err}");
    }

    #[test]
    fn browser_names_read_back() {
        for kind in BrowserKind::ALL {
            assert_eq!(BrowserKind::from_name(kind.name()), Some(kind));
        }
        assert_eq!(
            BrowserKind::from_name("chromium"),
            Some(BrowserKind::Chrome)
        );
        // As a WebDriver client asks for it.
        for name in ["MicrosoftEdge", "msedge"] {
            assert_eq!(BrowserKind::from_name(name), Some(BrowserKind::Edge));
        }
        assert_eq!(BrowserKind::from_name("safari"), None);
    }

    #[test]
    fn either_browsers_pid_is_guarded() {
        let mut chrome =
            BrowserGuard::from_session(&json!({"capabilities": {"goog:processID": 7}}));
        let mut firefox =
            BrowserGuard::from_session(&json!({"capabilities": {"moz:processID": 8}}));
        assert_eq!((chrome.pid, firefox.pid), (Some(7), Some(8)));
        chrome.disarm();
        firefox.disarm();
    }

    /// A client's arguments with those of a BiDi session of [`options`].
    fn with_spuls(args: &[&str]) -> Vec<String> {
        let mut all = args.to_vec();
        all.extend(["--headless=new", "--disable-renderer-backgrounding"]);
        all.extend(system::BIDI_ARGS);
        all.push("--no-sandbox");
        all.into_iter().map(str::to_owned).collect()
    }

    #[test]
    fn spul_settings_join_the_callers_chrome_options() {
        let mut caps = json!({"alwaysMatch": {"goog:chromeOptions": {"args": ["--lang=fr"]}}});
        options().apply(&mut caps);
        assert_eq!(
            caps,
            json!({"alwaysMatch": {"goog:chromeOptions": {
                "args": with_spuls(&["--lang=fr"]),
                "binary": "/opt/chrome"
            }}})
        );
    }

    #[test]
    fn chrome_options_in_first_match_are_extended_there_not_duplicated() {
        let mut caps = json!({"firstMatch": [
            {"goog:chromeOptions": {"binary": "/mine"}},
            {"browserName": "chrome"}
        ]});
        options().apply(&mut caps);
        assert_eq!(
            caps["alwaysMatch"].get("goog:chromeOptions"),
            None,
            "{caps}"
        );
        assert_eq!(
            caps["firstMatch"][0]["goog:chromeOptions"],
            json!({"binary": "/opt/chrome", "args": with_spuls(&[])}),
            "Spul's configured Chrome wins over a client's binary"
        );
        assert_eq!(
            caps["firstMatch"][1]["goog:chromeOptions"],
            json!({"binary": "/opt/chrome", "args": with_spuls(&[])})
        );
    }

    #[test]
    fn edge_is_started_by_its_own_driver_with_its_own_options() {
        let edge = |more: &[(&str, &str)]| {
            let mut all = vec![("SPUL_BROWSER", "edge")];
            all.extend(more);
            LaunchOptions::from_vars(vars(&all), nothing_on_path)
        };
        let missing = edge(&[("SPUL_CHROMEDRIVER", "/chromedriver")]).unwrap_err();
        assert!(missing.contains("SPUL_EDGEDRIVER"), "{missing}");
        let edge = edge(&[
            ("SPUL_EDGEDRIVER", "/msedgedriver"),
            ("SPUL_EDGE", "/msedge"),
            ("SPUL_EDGE_ARGS", "--no-sandbox"),
        ])
        .unwrap();
        assert_eq!(edge.driver().unwrap(), Path::new("/msedgedriver"));
        let mut caps = json!({"alwaysMatch": {"ms:edgeOptions": {"args": ["--lang=fr"]}}});
        edge.apply(&mut caps);
        assert_eq!(
            caps,
            json!({"alwaysMatch": {"ms:edgeOptions": {
                "args": with_spuls(&["--lang=fr"]),
                "binary": "/msedge"
            }}})
        );
    }

    /// Its answer tells the client where Chrome's port is, which tools use.
    #[test]
    fn a_classic_session_keeps_chromes_port() {
        let mut caps = json!({});
        options().apply_for_driver(&mut caps);
        assert_eq!(
            caps["alwaysMatch"]["goog:chromeOptions"]["args"],
            json!([
                "--headless=new",
                "--disable-renderer-backgrounding",
                "--no-sandbox"
            ])
        );
    }

    #[test]
    fn capabilities_that_are_not_an_object_are_replaced() {
        let mut caps = json!("nonsense");
        options().apply(&mut caps);
        assert!(caps["alwaysMatch"]["goog:chromeOptions"]["args"].is_array());
    }

    #[test]
    fn remote_values_become_plain_json() {
        let remote = json!({
            "type": "object",
            "value": [
                ["type", {"type": "string", "value": "busy"}],
                ["reasons", {"type": "array", "value": [
                    {"type": "string", "value": "fetch"},
                    {"type": "number", "value": 2},
                    {"type": "boolean", "value": true},
                    {"type": "null"},
                    {"type": "undefined"},
                ]}],
            ]
        });
        assert_eq!(
            remote_value_to_json(&remote),
            json!({"type": "busy", "reasons": ["fetch", 2, true, null, null]})
        );
    }

    #[test]
    fn special_numbers_and_unserialisable_values_become_null() {
        for remote in [
            json!({"type": "number", "value": "NaN"}),
            json!({"type": "number", "value": "-0"}),
            json!({"type": "function"}),
            json!({"type": "node", "sharedId": "x"}),
        ] {
            let plain = remote_value_to_json(&remote);
            assert!(
                plain.is_null() || plain == json!(0),
                "{remote} gave {plain}"
            );
        }
    }

    #[test]
    fn undefined_object_fields_are_left_out() {
        let remote = json!({"type": "object", "value": [
            ["kept", {"type": "number", "value": 1}],
            ["gone", {"type": "undefined"}],
        ]});
        assert_eq!(remote_value_to_json(&remote), json!({"kept": 1}));
    }

    #[test]
    fn a_map_with_string_keys_becomes_an_object() {
        let remote = json!({"type": "map", "value": [["a", {"type": "number", "value": 1}]]});
        assert_eq!(remote_value_to_json(&remote), json!({"a": 1}));
    }
}
