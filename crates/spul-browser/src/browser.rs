//! A daemon-owned headless browser, driven over WebDriver BiDi.
//!
//! Spul drives two browsers, chosen by [`BrowserKind`]:
//!
//! - **Chrome**: [`Browser::launch`] starts chromedriver and opens a
//!   BiDi-only session on its `ws://…/session` endpoint (no WebDriver
//!   classic HTTP).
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
    time::Duration,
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
    bidi::{Awaited, BidiClient, BidiEvent},
    history::{History, HistoryStep, Traversed},
    leaving::{self, Navigations},
    on_demand::{self, Imports, Lane, News, Round},
    BrowserSession,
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

/// The windows of a document's frame elements, in document order.
const FRAME_WINDOWS: &str =
    "() => Array.from(document.querySelectorAll('iframe, frame'), (f) => f.contentWindow)";

/// More arguments for the Chrome of a session that Spul starts over BiDi.
///
/// On Windows chromedriver talks to it over pipes, and not by connecting to
/// a port that Chrome opens: there that connection sometimes fails right
/// after Chrome has started ("unable to connect to renderer"). Elsewhere it
/// has not been seen to, and a port has chromedriver say at once that Chrome
/// could not start; over pipes it takes a minute to. With a port among the
/// arguments too, chromedriver uses that.
const BIDI_ARGS: &[&str] = if cfg!(windows) {
    &["--remote-debugging-pipe"]
} else {
    &[]
};

/// How long starting a session may take. chromedriver gives Chrome a minute
/// and then says why it did not start, so this is a little longer.
pub(crate) const SESSION_START: Duration = Duration::from_secs(70);

/// Which browser Spul drives.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum BrowserKind {
    /// Chrome or Chromium, through chromedriver.
    #[default]
    Chrome,
    /// Firefox, over its own BiDi server (geckodriver for classic clients).
    Firefox,
}

impl BrowserKind {
    /// Every browser Spul can drive.
    pub const ALL: [BrowserKind; 2] = [BrowserKind::Chrome, BrowserKind::Firefox];

    /// Reads a browser's name as `SPUL_BROWSER` spells it: `chrome` (or
    /// `chromium`) or `firefox`, in any case.
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "chrome" | "chromium" => Some(Self::Chrome),
            "firefox" => Some(Self::Firefox),
            _ => None,
        }
    }

    /// The browser's name, as [`BrowserKind::from_name`] reads it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Chrome => "chrome",
            Self::Firefox => "firefox",
        }
    }

    /// The capabilities key that holds this browser's own options.
    fn options_key(self) -> &'static str {
        match self {
            Self::Chrome => "goog:chromeOptions",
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
            Self::Chrome => &["--headless=new", "--disable-renderer-backgrounding"],
            Self::Firefox => &["-headless"],
        }
    }

    /// The WebDriver server for classic clients.
    pub(crate) fn driver_name(self) -> &'static str {
        match self {
            Self::Chrome => "chromedriver",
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
    /// Chrome's and which every Chrome session needs, or geckodriver, which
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
        }
    }

    /// Reads the environment, as [`LaunchOptions::try_from_env`] does.
    /// `None` when the browser it names cannot be found.
    pub fn from_env() -> Option<Self> {
        Self::try_from_env().ok()
    }

    /// Reads `SPUL_BROWSER` (`chrome`, the default, or `firefox`), then
    /// that browser's settings:
    ///
    /// - Chrome: `SPUL_CHROMEDRIVER` (default: `chromedriver` on `PATH`,
    ///   required), `SPUL_CHROME` and `SPUL_CHROME_ARGS`.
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
            format!("SPUL_BROWSER is {name:?}; Spul drives \"chrome\" or \"firefox\"")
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
            },
        })
    }

    /// The WebDriver server for classic clients, or why there is none.
    pub(crate) fn driver(&self) -> ToolResult<&Path> {
        self.driver.as_deref().ok_or_else(|| {
            internal(match self.browser {
                BrowserKind::Chrome => "no chromedriver: set SPUL_CHROMEDRIVER",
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
            BrowserKind::Chrome => self.add_settings(capabilities, BIDI_ARGS),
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
    pid: Option<u32>,
    bidi: BidiClient,
    context: String,
    probe: Mutex<mpsc::UnboundedReceiver<BidiEvent>>,
    navigations: Mutex<Navigations>,
    realms: Mutex<mpsc::UnboundedReceiver<BidiEvent>>,
    imports: Mutex<Imports>,
    opened: Opened,
    /// Which frame input goes to.
    input: crate::input::Router,
    history: History,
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

/// Sends a signal to a browser Spul drove, and to nothing else: a pid
/// that no longer names one (it exited and was reused) is left alone.
#[cfg_attr(not(unix), allow(unused_variables))]
fn signal(pid: u32, name: &str) {
    #[cfg(unix)]
    if looks_like_a_driven_browser(pid) {
        let _ = std::process::Command::new("kill")
            .args([format!("-{name}"), pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// Whether a process is still running (a zombie has exited).
#[cfg(target_os = "linux")]
fn is_alive(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .map(|stat| {
            let state = stat.rsplit(')').next().unwrap_or("").trim_start();
            !state.starts_with('Z')
        })
        .unwrap_or(false)
}

/// Whether a process is still running: `kill -0` succeeds. Orphans are
/// reaped by launchd, so a zombie does not linger.
#[cfg(all(unix, not(target_os = "linux")))]
fn is_alive(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

#[cfg(not(unix))]
fn is_alive(_pid: u32) -> bool {
    false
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

/// Guards against killing an unrelated process that reused the browser's
/// pid after the browser died.
#[cfg(target_os = "linux")]
fn looks_like_a_driven_browser(pid: u32) -> bool {
    std::fs::read(format!("/proc/{pid}/cmdline"))
        .map(|cmdline| is_driven_browser(&String::from_utf8_lossy(&cmdline)))
        .unwrap_or(false)
}

#[cfg(all(unix, not(target_os = "linux")))]
fn looks_like_a_driven_browser(_pid: u32) -> bool {
    true
}

/// Whether a command line is a Chrome started by chromedriver or a Firefox
/// started by geckodriver or by Spul.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn is_driven_browser(cmdline: &str) -> bool {
    (cmdline.contains("chrom") && cmdline.contains("--test-type=webdriver"))
        || (cmdline.contains("firefox")
            && (cmdline.contains("-marionette") || cmdline.contains("--remote-debugging-port")))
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
        let result = self
            .bidi
            .command("script.callFunction", probe_call_params(context, command))
            .await?;
        if result["type"] == "exception" {
            return Err(internal(format!(
                "the probe threw: {}",
                result["exceptionDetails"]["text"]
                    .as_str()
                    .unwrap_or("unknown exception")
            )));
        }
        let text = result["result"]["value"]
            .as_str()
            .ok_or_else(|| internal(format!("the probe's reply is not JSON text: {result}")))?;
        let reply =
            serde_json::from_str(text).map_err(|e| internal(format!("the probe's reply: {e}")))?;
        Ok((result["realm"].as_str().map(str::to_owned), reply))
    }
}

/// A browser's throwaway profile, or the temp directory a driver makes it
/// in, with the processes that write there. Dropping it removes the
/// directory, on Windows once those have ended; [`remove_profile`] does so
/// and waits for it.
#[derive(Debug)]
pub(crate) struct Profile {
    /// The process Spul started, with the browser and all its helpers. On
    /// other systems they are found by the profile they name.
    #[cfg(windows)]
    family: Option<spul_process::Family>,
    dir: tempfile::TempDir,
}

impl Profile {
    /// A new directory whose name starts with `prefix`.
    fn new(prefix: &str) -> std::io::Result<Self> {
        Ok(Self {
            #[cfg(windows)]
            family: None,
            dir: tempfile::Builder::new().prefix(prefix).tempdir()?,
        })
    }

    pub(crate) fn path(&self) -> &Path {
        self.dir.path()
    }

    /// Holds `process`, just started, to be what uses this directory.
    #[cfg_attr(not(windows), allow(unused_variables))]
    fn used_by(&mut self, process: &mut Child) {
        #[cfg(windows)]
        {
            let family = process.raw_handle().map(spul_process::Family::of);
            self.family = match family {
                Some(Ok(family)) => Some(family),
                // One that has ended cannot be held any more.
                Some(Err(e)) if matches!(process.try_wait(), Ok(None)) => {
                    eprintln!("spul: a browser may run on after its driver: {e}");
                    None
                }
                _ => None,
            };
        }
    }
}

#[cfg(windows)]
impl Drop for Profile {
    /// Windows removes no file that a process still has open, and those
    /// that are ended go a moment later, so a thread waits for them.
    fn drop(&mut self) {
        // [`remove_profile`] has taken it.
        let Some(family) = self.family.take() else {
            return;
        };
        self.dir.disable_cleanup(true);
        let path = self.path().to_owned();
        std::thread::spawn(move || {
            family.end(BROWSER_EXIT);
            remove_profile_dir(&path);
        });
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
        let input = crate::input::Router::of(&bidi, DEFAULT_USER_CONTEXT);

        let mut capabilities = json!({});
        options.apply(&mut capabilities);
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
            BrowserKind::Chrome => None,
        };
        Ok(Some(Self {
            kind: options.browser,
            pid,
            bidi,
            context,
            probe,
            navigations: Mutex::new(navigations),
            realms,
            imports,
            opened,
            input,
            history,
            lane,
            browser,
            server,
        }))
    }

    /// Which browser this is.
    pub fn kind(&self) -> BrowserKind {
        self.kind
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
            BrowserKind::Chrome => self.bidi.command("session.end", json!({})).await,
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
    context: String,
    probe: Mutex<mpsc::UnboundedReceiver<BidiEvent>>,
    navigations: Mutex<Navigations>,
    realms: Mutex<mpsc::UnboundedReceiver<BidiEvent>>,
    imports: Mutex<Imports>,
    opened: Opened,
    input: crate::input::Router,
    history: History,
    left: Leftovers,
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
        // From here on, dropping the tab removes the user context.
        let owned = user_context.clone();
        let mut tab = Tab {
            browser: Arc::clone(self),
            probe: Mutex::new(
                self.bidi
                    .events_where(move |e| is_probe_message_from(e, &owned)),
            ),
            navigations: Mutex::new(Navigations::of(&self.bidi, self.kind)),
            realms: realms(&self.bidi, &user_context),
            imports: Mutex::new(Imports::of(&self.bidi, self.kind, &user_context)),
            opened: Opened::of(&self.bidi, &user_context),
            input: crate::input::Router::of(&self.bidi, &user_context),
            history: History::of(self.kind),
            user_context,
            context: String::new(),
            left: Leftovers::default(),
            closed: false,
        };
        // Asked for together, as each takes the browser a while: a user
        // context can be listened to before it has a tab.
        let create = self.bidi.command(
            "browsingContext.create",
            json!({"type": "tab", "userContext": tab.user_context}),
        );
        // One command, not two: Firefox takes about 10 ms over each.
        let mut events = session_events(self.kind);
        events.push(CONTEXT_CREATED);
        let subscribe = self.bidi.command(
            "session.subscribe",
            json!({"events": events, "userContexts": [tab.user_context]}),
        );
        let (subscribed, opened) = tokio::join!(subscribe, create);
        tab.left.subscribed(&subscribed?);
        let opened = opened?;
        tab.context = opened["context"]
            .as_str()
            .ok_or_else(|| internal(format!("browsingContext.create named no context: {opened}")))?
            .to_owned();
        Ok(tab)
    }
}

impl Tab {
    /// The BiDi connection, shared with the browser.
    pub fn bidi(&self) -> &BidiClient {
        self.browser.bidi()
    }

    /// The browser this tab is in.
    pub fn browser(&self) -> &Arc<Browser> {
        &self.browser
    }

    /// The user context this tab owns.
    pub fn user_context(&self) -> &str {
        &self.user_context
    }

    /// The tab's top-level browsing context.
    pub fn context(&self) -> &str {
        &self.context
    }

    /// Asks for the events a [`Recorder`](crate::record::Recorder) needs of
    /// this tab, until it closes.
    pub async fn record(&self) -> ToolResult<()> {
        let subscribed = crate::record::subscribe(self.bidi(), &self.context).await?;
        self.left.subscribed(&subscribed);
        Ok(())
    }

    /// Whatever the tab has shown until now came before the app: no step
    /// back in its history leads there.
    pub async fn app_comes_next(&self) -> ToolResult<()> {
        let next = self.history.app_comes_next(self.bidi(), &self.context);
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
            context: &self.context,
            scope: json!({"userContexts": [self.user_context]}),
            probe: &self.probe,
            navigations: &self.navigations,
            realms: &self.realms,
            imports: &self.imports,
            opened: &self.opened,
            input: &self.input,
            history: &self.history,
            lane: self.browser.lane.as_ref(),
            kind: self.browser.kind,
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
        let Some(pid) = self.browser.pid.or_else(|| self.server.process.id()) else {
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
/// still write there, so a removal that fails is tried again, for at most
/// [`BROWSER_EXIT`].
pub(crate) fn remove_profile(mut profile: Profile) {
    #[cfg(windows)]
    if let Some(family) = profile.family.take() {
        family.end(BROWSER_EXIT);
    }
    profile.dir.disable_cleanup(true);
    remove_profile_dir(profile.path());
}

fn remove_profile_dir(path: &Path) {
    end_processes_naming(path);
    let deadline = std::time::Instant::now() + BROWSER_EXIT;
    loop {
        match std::fs::remove_dir_all(path) {
            // A process caught mid-exec (its command line briefly empty)
            // can be missed by the scan and write the profile back; look
            // again, and remove again if anything still names it.
            Ok(()) if still_named(path) && std::time::Instant::now() < deadline => {
                end_processes_naming(path);
            }
            Ok(()) => return,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) if std::time::Instant::now() >= deadline => {
                eprintln!("spul: could not remove {}: {e}", path.display());
                return;
            }
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// Stops every process whose command line names `path`, waiting for them
/// to exit and killing any still running after [`BROWSER_EXIT`]. Chrome's
/// helpers (zygotes, renderers, the GPU, network and storage services) all
/// name the profile, and they can outlive the browser process for a while
/// on a busy machine, writing the profile back after it is removed. The
/// path is a fresh temp directory, so nothing else names it. Blocking.
#[cfg(target_os = "linux")]
fn end_processes_naming(path: &Path) {
    let users = processes_naming(path);
    if users.is_empty() {
        return;
    }
    signal_all(path, &users, "TERM");
    if wait_for(|| processes_naming(path).is_empty(), BROWSER_EXIT) {
        return;
    }
    signal_all(path, &processes_naming(path), "KILL");
    // A killed process is gone in moments.
    wait_for(|| processes_naming(path).is_empty(), Duration::from_secs(1));
}

#[cfg(not(target_os = "linux"))]
fn end_processes_naming(_path: &Path) {}

/// Whether a running process still names `path`, or `path` is back.
#[cfg(target_os = "linux")]
fn still_named(path: &Path) -> bool {
    path.exists() || !processes_naming(path).is_empty()
}

#[cfg(not(target_os = "linux"))]
fn still_named(_path: &Path) -> bool {
    false
}

/// The running processes, other than this one, whose command line names
/// `path`.
#[cfg(target_os = "linux")]
fn processes_naming(path: &Path) -> Vec<u32> {
    let wanted = path.as_os_str().as_encoded_bytes();
    let me = std::process::id();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
        .filter(|&pid| pid != me && names(pid, wanted) && is_alive(pid))
        .collect()
}

/// Whether a process's command line holds `wanted`.
#[cfg(target_os = "linux")]
fn names(pid: u32, wanted: &[u8]) -> bool {
    std::fs::read(format!("/proc/{pid}/cmdline"))
        .is_ok_and(|cmdline| cmdline.windows(wanted.len()).any(|w| w == wanted))
}

/// Signals the processes in `pids` that still name `path`, checked just
/// before, so a pid that exited and was reused is left alone.
#[cfg(target_os = "linux")]
fn signal_all(path: &Path, pids: &[u32], name: &str) {
    let wanted = path.as_os_str().as_encoded_bytes();
    let pids: Vec<String> = pids
        .iter()
        .filter(|&&pid| names(pid, wanted))
        .map(u32::to_string)
        .collect();
    if pids.is_empty() {
        return;
    }
    let _ = std::process::Command::new("kill")
        .arg(format!("-{name}"))
        .args(pids)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Whether `done` held within `limit`. Blocking.
#[cfg(target_os = "linux")]
fn wait_for(done: impl Fn() -> bool, limit: Duration) -> bool {
    let deadline = std::time::Instant::now() + limit;
    while !done() {
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

/// The user context every browser starts with, which the browser's own
/// session drives.
const DEFAULT_USER_CONTEXT: &str = "default";

/// The events a session listens to: its probe's messages, what tells that a
/// page is staying or loads code, and [`REALM_CREATED`].
fn session_events(kind: BrowserKind) -> Vec<&'static str> {
    let mut events = [
        &["script.message", REALM_CREATED],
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
    fn since_last_asked(&self, context: &str) -> Tabs {
        let mut events = self.events.lock().expect("opened tabs lock");
        let mut new = false;
        while let Ok(event) = events.try_recv() {
            new |= event.params["context"] != context;
        }
        if new {
            self.any.store(true, Ordering::Relaxed);
            Tabs::New
        } else if self.any.load(Ordering::Relaxed) {
            Tabs::Known
        } else {
            Tabs::None
        }
    }
}

/// The tabs and windows beside the one a session drives.
enum Tabs {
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

/// A process that serves BiDi-only sessions at [`BidiServer::url`]:
/// chromedriver, or Firefox itself. Dropping it kills the process.
#[derive(Debug)]
pub(crate) struct BidiServer {
    /// Where to open a BiDi-only session: `ws://…/session`.
    pub(crate) url: String,
    kind: BrowserKind,
    process: Child,
    /// Firefox's throwaway profile, or the temp directory chromedriver
    /// makes Chrome's in, removed once the browser has stopped.
    profile: Option<Profile>,
}

impl BidiServer {
    /// See [`keep_profile_in`].
    pub(crate) fn keep_profile(&self, capabilities: &mut Value) {
        if let (BrowserKind::Chrome, Some(profile)) = (self.kind, &self.profile) {
            keep_profile_in(profile.path(), capabilities);
        }
    }

    /// Stops the process at once. An ended BiDi-only session leaves
    /// Firefox running, so this is what closes it.
    pub(crate) async fn stop(&mut self) {
        let _ = self.process.kill().await;
        if let Some(profile) = self.profile.take() {
            let _ = tokio::task::spawn_blocking(move || remove_profile(profile)).await;
        }
    }

    /// Like [`BidiServer::stop`], but first gives a Firefox that was told
    /// to close (`browser.close`) a moment to exit by itself.
    async fn stop_after_close(&mut self) {
        if self.kind == BrowserKind::Firefox {
            let _ = timeout(FIREFOX_EXIT, self.process.wait()).await;
        }
        self.stop().await;
    }
}

/// Starts what serves BiDi-only sessions for `options.browser`:
/// chromedriver for Chrome, Firefox itself for Firefox.
pub(crate) async fn start_bidi_server(options: &LaunchOptions) -> ToolResult<BidiServer> {
    match options.browser {
        BrowserKind::Chrome => {
            let driver = start_driver(options).await?;
            Ok(BidiServer {
                url: format!("ws://127.0.0.1:{}/session", driver.port),
                kind: BrowserKind::Chrome,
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
fn firefox_user_js() -> String {
    let mut prefs = FIREFOX_PREFS.to_owned();
    for name in FIREFOX_STARTS_NO_PROGRAMS {
        prefs += &format!("user_pref(\"{name}\", false);\n");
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
    std::fs::write(profile.path().join("user.js"), firefox_user_js())
        .map_err(|e| internal(format!("cannot write Firefox's settings: {e}")))?;
    let mut process = Command::new(binary)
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
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| internal(format!("cannot start {}: {e}", binary.display())))?;
    profile.used_by(&mut process);
    let stderr = process.stderr.take().expect("stderr is piped");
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

/// Has chromedriver make Chrome's profile in `dir` on Windows, unless the
/// capabilities, with Spul's settings in them, say where it goes. Run by an
/// administrator, chromedriver would make it in the system's own temp
/// directory, whatever TMP says.
pub(crate) fn keep_profile_in(dir: &Path, capabilities: &mut Value) {
    if !cfg!(windows) {
        return;
    }
    let key = BrowserKind::Chrome.options_key();
    let mut entries = Vec::new();
    for (name, part) in capabilities.as_object_mut().into_iter().flatten() {
        match name.as_str() {
            "alwaysMatch" => entries.push(part),
            "firstMatch" => entries.extend(part.as_array_mut().into_iter().flatten()),
            _ => {}
        }
    }
    for entry in entries {
        let Some(args) = entry
            .get_mut(key)
            .and_then(|options| options.get_mut("args"))
            .and_then(Value::as_array_mut)
        else {
            continue;
        };
        let given = |arg: &Value| {
            arg.as_str()
                .is_some_and(|arg| arg.trim_start_matches('-').starts_with("user-data-dir"))
        };
        if !args.iter().any(given) {
            let dir = dir.join("profile");
            args.push(json!(format!("--user-data-dir={}", dir.display())));
        }
    }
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
    pub(crate) process: Child,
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
) -> ToolResult<(Child, u16)> {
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
    let mut driver = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| internal(format!("cannot start {}: {e}", binary.display())))?;
    scratch.used_by(&mut driver);
    let stdout = driver.stdout.take().expect("stdout is piped");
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
    context: &'a str,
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
    history: &'a History,
    /// The browser's lane, unless this is the tab that uses it: that one
    /// asks the cookie store, as in Chrome.
    lane: Option<&'a Lane>,
    kind: BrowserKind,
}

impl Driving<'_> {
    /// Waits until the new document is interactive (DOMContentLoaded).
    /// Settling beyond that is the probe's job.
    async fn navigate(&self, url: &str) -> ToolResult<()> {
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
        self.probe_call_in(self.context, &command).await
    }

    async fn probe_call_from(&self, command: Value) -> ToolResult<(Option<String>, Value)> {
        self.probe_call_from_in(self.context, &command).await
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
        self.probe_call_some(command, 0).await
    }

    async fn probe_call_frames(&self, command: Value) -> ToolResult<Vec<ToolResult<Value>>> {
        self.probe_call_some(command, 1).await
    }

    /// Calls the probe in every document but the first `skip` (the
    /// top-level document is first).
    async fn probe_call_some(
        &self,
        command: Value,
        skip: usize,
    ) -> ToolResult<Vec<ToolResult<Value>>> {
        let tree = self
            .bidi
            .command("browsingContext.getTree", json!({"root": self.context}))
            .await?;
        let mut contexts = Vec::new();
        for root in tree["contexts"].as_array().into_iter().flatten() {
            self.documents(root, &mut contexts).await;
        }
        let mut replies = Vec::with_capacity(contexts.len());
        for context in contexts.into_iter().skip(skip) {
            replies.push(self.probe_call_in(&context, &command).await);
        }
        Ok(replies)
    }

    /// Cancel-safe: an unread message stays queued if the caller gives up.
    async fn next_probe_message(&self) -> ToolResult<ProbeMessage> {
        Ok(self.next_probe_message_from().await?.1)
    }

    /// Asks the page nothing, to hear what it said before its answer.
    fn ask_page(&self) -> Awaited {
        self.bidi.send("script.callFunction", self.noop())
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

    /// A call that only finds out that the page answers.
    fn noop(&self) -> Value {
        json!({
            "functionDeclaration": "() => null",
            "target": {"context": self.context},
            "awaitPromise": false,
        })
    }

    /// The realm of the document's window: BiDi gives each document its own.
    async fn document(&self) -> ToolResult<Option<String>> {
        let result = self
            .bidi
            .command("script.callFunction", self.noop())
            .await?;
        Ok(result["realm"].as_str().map(str::to_owned))
    }

    /// Cancel-safe, as [`next_probe_message`](Self::next_probe_message) is.
    async fn next_probe_message_from(&self) -> ToolResult<(Option<String>, ProbeMessage)> {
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
                stayed = navigations.stayed(self.context) => {
                    let ended = ProbeCommand::NavigationEnded { url: stayed.url };
                    // A page with no probe is not waiting for it either.
                    self.bidi.send_and_forget(
                        "script.callFunction",
                        probe_call_params(&stayed.context, &json!(ended)),
                    );
                }
                event = realms.recv() => match event {
                    Some(event) => self.reconnect(&event),
                    // The connection closed; the probe's queue says so.
                    None => std::future::pending().await,
                },
                () = self.history.arrived(self.context) => {
                    let mark = ProbeCommand::Mark { reason: Some(MarkReason::Lifecycle) };
                    self.bidi.send_and_forget(
                        "script.callFunction",
                        probe_call_params(self.context, &json!(mark)),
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
        Ok((realm.map(str::to_owned), message))
    }

    /// Tells a document of code it asked for.
    fn tell(&self, imports: &mut Imports, News { realm, command }: News) {
        let call = probe_call_params_to(json!({"realm": realm}), &command);
        imports.telling(self.bidi.send("script.callFunction", call));
    }

    /// Reconnects the page if an event says that the context shows another.
    fn reconnect(&self, event: &BidiEvent) {
        // A sandbox shares the page, not its globals.
        if event.params["context"] != self.context || !event.params["sandbox"].is_null() {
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
        let shown = match self.opened.since_last_asked(self.context) {
            Tabs::None => true,
            Tabs::New => false,
            Tabs::Known => !self.hidden().await,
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
            .traverse(self.bidi, self.kind, self.context, step)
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
                probe_call_params(self.context, &mark),
            );
        }
        Ok(traversed)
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
        let (context, actions) = self.input.route(self.bidi, self.context, actions).await?;
        self.bidi
            .command(
                "input.performActions",
                json!({"context": context, "actions": actions}),
            )
            .await?;
        Ok(())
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
                self.driving().next_probe_message().await
            }
            async fn document(&self) -> ToolResult<Option<String>> {
                self.driving().document().await
            }
            /// Cancel-safe, as `next_probe_message` is.
            async fn next_probe_message_from(&self) -> ToolResult<(Option<String>, ProbeMessage)> {
                self.driving().next_probe_message_from().await
            }
            async fn show(&self) -> ToolResult<bool> {
                self.driving().show().await
            }
            async fn traverse_history(&self, step: HistoryStep) -> ToolResult<Traversed> {
                self.driving().traverse_history(step).await
            }
            async fn perform_input(&self, actions: Value) -> ToolResult<()> {
                self.driving().perform_input(actions).await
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
    fn driving(&self) -> Driving<'_> {
        Driving {
            bidi: &self.bidi,
            left: None,
            context: &self.context,
            scope: json!({"contexts": [self.context]}),
            probe: &self.probe,
            navigations: &self.navigations,
            realms: &self.realms,
            imports: &self.imports,
            opened: &self.opened,
            input: &self.input,
            history: &self.history,
            lane: None,
            kind: self.kind,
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

    /// A browser's helper processes can outlive it and keep writing into
    /// its profile, putting back what a removal took away. Removing the
    /// profile must stop every process that still names it first.
    #[cfg(target_os = "linux")]
    #[test]
    fn removing_a_profile_stops_the_processes_still_writing_to_it() {
        let profile = Profile::new("spul-test-profile-").unwrap();
        let path = profile.path().to_owned();
        // Like Chrome's helpers, it names the profile on its command line.
        let mut writer = std::process::Command::new("sh")
            .args([
                "-c",
                "while :; do mkdir -p \"$0/Default\"; touch \"$0/Default/x\"; done",
            ])
            .arg(&path)
            .spawn()
            .unwrap();
        let started = std::time::Instant::now();
        while !path.join("Default/x").exists() {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "the writer never wrote"
            );
            std::thread::yield_now();
        }
        remove_profile(profile);
        let stopped = writer.try_wait().unwrap();
        if stopped.is_none() {
            let _ = writer.kill();
            let _ = writer.wait();
            let _ = std::fs::remove_dir_all(&path);
            panic!("the process writing to the profile still runs");
        }
        assert!(!path.exists(), "{}", path.display());
    }

    /// As when a browser starts and its session cannot: nothing else
    /// removes the profile then.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_dropped_profile_is_removed_once_what_uses_it_has_ended() {
        let mut profile = Profile::new("spul-test-profile-").unwrap();
        let path = profile.path().to_owned();
        // Windows removes no directory that a process runs in.
        let mut user = Command::new("ping")
            .args(["-n", "60", "127.0.0.1"])
            .current_dir(&path)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        profile.used_by(&mut user);
        drop(profile);
        let started = std::time::Instant::now();
        while path.exists() {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "{} is still there",
                path.display()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[cfg(windows)]
    #[test]
    fn chromes_profile_is_made_where_spul_removes_it_unless_the_client_says_where() {
        let key = BrowserKind::Chrome.options_key();
        let mut caps = json!({"firstMatch": [
            {key: {"args": ["--headless"]}},
            {key: {"args": ["--user-data-dir=C:\\mine"]}},
        ]});
        keep_profile_in(Path::new(r"C:\scratch"), &mut caps);
        assert_eq!(
            caps,
            json!({"firstMatch": [
                {key: {"args": ["--headless", r"--user-data-dir=C:\scratch\profile"]}},
                {key: {"args": ["--user-data-dir=C:\\mine"]}},
            ]})
        );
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

    #[test]
    fn only_driven_browsers_are_killed() {
        assert!(is_driven_browser("/opt/chrome\0--test-type=webdriver"));
        assert!(is_driven_browser("/opt/firefox/firefox\0-marionette"));
        assert!(is_driven_browser(
            "/opt/firefox/firefox\0--remote-debugging-port=0"
        ));
        assert!(!is_driven_browser("/usr/bin/firefox\0https://example.com"));
        assert!(!is_driven_browser("/bin/sleep\0forever"));
    }

    /// A client's arguments with those of a BiDi session of [`options`].
    fn with_spuls(args: &[&str]) -> Vec<String> {
        let mut all = args.to_vec();
        all.extend(["--headless=new", "--disable-renderer-backgrounding"]);
        if cfg!(windows) {
            all.push("--remote-debugging-pipe");
        }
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
