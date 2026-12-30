//! Test doubles and helpers shared by the integration tests.
#![allow(dead_code)] // Each test crate uses a different subset.

use std::{future::Future, sync::Mutex, time::Duration};

use std::sync::Arc;

use spul_browser::{
    browser::{Browser, BrowserKind, LaunchOptions},
    endpoint::{Endpoint, EndpointConfig, Timelines},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};

use serde_json::Value;
use spul_protocol::{
    timeline::{Origin, RunOutcome, Stream},
    tool::{ToolError, ToolResult},
};
use spul_timeline::{Hash, TimelineWriter};

/// Launches the browser `SPUL_BROWSER` names (Chrome by default) for a
/// browser test.
///
/// Browser tests need that browser (see `LaunchOptions::try_from_env`):
/// chromedriver and a Chrome of the same major version, or Firefox. Without
/// it a test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as
/// it is in CI, where a missing browser fails the run.
pub async fn launch() -> Option<Browser> {
    let options = options()?;
    Some(within(Browser::launch(&options)).await.unwrap())
}

/// The browser the tests drive, or `None` when the test should skip.
pub fn options() -> Option<LaunchOptions> {
    match LaunchOptions::try_from_env() {
        Ok(options) => Some(options),
        Err(missing) => {
            assert!(
                std::env::var_os("SPUL_REQUIRE_BROWSER").is_none(),
                "SPUL_REQUIRE_BROWSER is set but {missing}"
            );
            eprintln!("skipped: {missing}");
            None
        }
    }
}

pub async fn within<T>(f: impl Future<Output = T>) -> T {
    timeout(Duration::from_secs(60), f)
        .await
        .expect("timed out")
}

/// Serves `html` for every request and returns the server's URL.
pub async fn serve(html: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = tcp.read(&mut buf).await;
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{html}",
                    html.len()
                );
                let _ = tcp.write_all(reply.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}/")
}

/// Starts a BiDi endpoint whose sessions all record into one fake timeline.
pub async fn endpoint() -> Option<(Endpoint, Arc<FakeTimeline>)> {
    endpoint_with(EndpointConfig::default()).await
}

/// Like [`endpoint`], with its configuration.
///
/// On Windows chromedriver sometimes fails to connect to the port of a Chrome
/// that has just started ("unable to connect to renderer"). Spul keeps that
/// port in the sessions of classic clients, as some of them use it. No test
/// here does, so they have chromedriver talk to Chrome over pipes instead.
pub async fn endpoint_with(config: EndpointConfig) -> Option<(Endpoint, Arc<FakeTimeline>)> {
    let mut options = options()?;
    if cfg!(windows) && options.browser == BrowserKind::Chrome {
        options.args.push("--remote-debugging-pipe".to_owned());
    }
    Some(endpoint_of(options, config).await)
}

/// Starts a BiDi endpoint for the browser of these options, and gives the fake
/// timeline its sessions record into.
pub async fn endpoint_of(
    options: LaunchOptions,
    config: EndpointConfig,
) -> (Endpoint, Arc<FakeTimeline>) {
    let timeline = Arc::new(FakeTimeline::default());
    let shared = timeline.clone();
    let timelines: Timelines = Arc::new(move || Ok(shared.clone() as Arc<dyn TimelineWriter>));
    let endpoint = Endpoint::bind_with("127.0.0.1:0", options, timelines, config)
        .await
        .unwrap();
    (endpoint, timeline)
}

/// One appended event, as the fake timeline saw it.
#[derive(Debug, Clone, PartialEq)]
pub struct Appended {
    pub stream: Stream,
    pub cause: Option<String>,
    pub body: Value,
}

/// An in-memory timeline writer. Blobs are named by their length and
/// position, which is enough to tell them apart in tests.
#[derive(Debug, Default)]
pub struct FakeTimeline {
    pub events: Mutex<Vec<Appended>>,
    pub blobs: Mutex<Vec<Vec<u8>>>,
    pub nondeterminism: Mutex<Vec<String>>,
    /// When set, every append fails with this message.
    pub fail_with: Mutex<Option<String>>,
    /// When set, the next append waits until this has a word or its sender
    /// goes. Only for tests with threads to spare.
    pub held: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl FakeTimeline {
    pub fn events(&self) -> Vec<Appended> {
        self.events.lock().unwrap().clone()
    }
}

impl TimelineWriter for FakeTimeline {
    fn run(&self) -> &str {
        "fake-run"
    }
    fn append_from(
        &self,
        stream: Stream,
        cause: Option<&str>,
        _origin: Option<&Origin>,
        body: Value,
    ) -> ToolResult<u64> {
        let held = self.held.lock().unwrap().take();
        if let Some(held) = held {
            let _ = tokio::task::block_in_place(|| held.recv());
        }
        if let Some(message) = self.fail_with.lock().unwrap().clone() {
            return Err(ToolError::Internal(message));
        }
        let mut events = self.events.lock().unwrap();
        events.push(Appended {
            stream,
            cause: cause.map(str::to_owned),
            body,
        });
        Ok(events.len() as u64 - 1)
    }
    fn put_blob(&self, bytes: &[u8]) -> ToolResult<Hash> {
        let mut blobs = self.blobs.lock().unwrap();
        blobs.push(bytes.to_vec());
        Ok(Hash(format!("sha256:{:064x}", blobs.len())))
    }
    fn declare_nondeterminism(&self, what: &str) -> ToolResult<()> {
        self.nondeterminism.lock().unwrap().push(what.to_owned());
        Ok(())
    }
    fn finish(&self, _: RunOutcome) -> ToolResult<()> {
        Ok(())
    }
}

/// One plain HTTP/1.1 request, as any WebDriver client would send it.
pub async fn http(
    addr: std::net::SocketAddr,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    http_with(addr, method, path, body, &[]).await
}

/// Like [`http`], with extra headers; a `host` header replaces the default.
pub async fn http_with(
    addr: std::net::SocketAddr,
    method: &str,
    path: &str,
    body: Option<Value>,
    headers: &[(&str, &str)],
) -> (u16, Value) {
    let mut tcp = TcpStream::connect(addr).await.unwrap();
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    let host = headers
        .iter()
        .find(|(name, _)| *name == "host")
        .map_or_else(|| addr.to_string(), |(_, value)| (*value).to_owned());
    let extra: String = headers
        .iter()
        .filter(|(name, _)| *name != "host")
        .map(|(name, value)| format!("{name}: {value}\r\n"))
        .collect();
    let request = format!(
        "{method} {path} HTTP/1.1\r\nhost: {host}\r\n{extra}content-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    tcp.write_all(request.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    tcp.read_to_end(&mut response).await.unwrap();
    let response = String::from_utf8(response).unwrap();
    let status = response[9..12].parse().unwrap();
    let body = response.split_once("\r\n\r\n").unwrap().1;
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}
