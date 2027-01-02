//! The live view over HTTP: the page and its scripts from the built live
//! view (`liveview/dist`), and the timelines in the read-only layout the live
//! view reads (see `testdata/timelines/README.md`):
//!
//! | Path | What |
//! | --- | --- |
//! | `/` | the page (`index.html` from the assets) |
//! | `/<name>.js` | a script from the assets |
//! | `/timelines/index.json` | `{"runs": [...]}`, newest first |
//! | `/timelines/<run>/run.json` | the run's record, read as it is written |
//! | `/timelines/<run>/events.jsonl` | the run's events, read as they are written |
//! | `/timelines/<run>/diverge.json` | a finished run's first divergence from its baseline, if it has one |
//! | `/timelines/blobs/<hex>` | a blob, served as inert content |
//!
//! Read-only, `GET` and `HEAD` only, and only for local host names, so a web
//! page cannot read recorded timelines through DNS rebinding.

use std::{net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};

use serde_json::json;
use spul_protocol::{
    protocol::{DivergeParams, ErrorKind},
    timeline::RunOutcome,
};
use spul_timeline::Store;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

const PAGE_CSP: &str = "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self'";
/// Blobs are recorded content: never let one run script.
const BLOB_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; sandbox";
/// The largest request head read before giving up on a client.
const MAX_HEAD: usize = 16 * 1024;

struct View {
    /// The repository the runs are of, whose history has their baselines.
    root: PathBuf,
    timelines: PathBuf,
    assets: PathBuf,
    port: u16,
    patience: Duration,
}

/// How long a client may take to send its request.
const PATIENCE: Duration = Duration::from_secs(10);

/// Serves the live view of the repository at `root` on `listener` until
/// accepting fails.
pub async fn serve(
    listener: TcpListener,
    root: PathBuf,
    timelines: PathBuf,
    assets: PathBuf,
) -> std::io::Result<()> {
    serve_with_patience(listener, root, timelines, assets, PATIENCE).await
}

/// Like [`serve`], but drops a client that has not sent its whole request
/// within `patience`.
pub async fn serve_with_patience(
    listener: TcpListener,
    root: PathBuf,
    timelines: PathBuf,
    assets: PathBuf,
    patience: Duration,
) -> std::io::Result<()> {
    let port = listener.local_addr()?.port();
    let view = Arc::new(View {
        root,
        timelines,
        assets,
        port,
        patience,
    });
    loop {
        let (tcp, _) = listener.accept().await?;
        let view = view.clone();
        tokio::spawn(async move {
            let _ = view.answer(tcp).await;
        });
    }
}

/// The URL a listener's live view is at.
pub fn url(addr: SocketAddr) -> String {
    format!("http://{addr}/")
}

struct Reply {
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
}

impl Reply {
    fn text(status: u16, body: &str) -> Reply {
        Reply {
            status,
            headers: vec![("content-type", "text/plain; charset=utf-8".into())],
            body: body.as_bytes().to_vec(),
        }
    }

    fn not_found() -> Reply {
        Reply::text(404, "not found\n")
    }

    fn ok(content_type: &str, body: Vec<u8>) -> Reply {
        Reply {
            status: 200,
            headers: vec![("content-type", content_type.into())],
            body,
        }
    }

    fn with(mut self, name: &'static str, value: &str) -> Reply {
        self.headers.push((name, value.into()));
        self
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        421 => "Misdirected Request",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

impl View {
    async fn answer(&self, mut tcp: TcpStream) -> std::io::Result<()> {
        let mut head = Vec::new();
        let read = async {
            let mut buf = [0u8; 4096];
            while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = tcp.read(&mut buf).await?;
                if n == 0 || head.len() + n > MAX_HEAD {
                    return Ok(false);
                }
                head.extend_from_slice(&buf[..n]);
            }
            std::io::Result::Ok(true)
        };
        match tokio::time::timeout(self.patience, read).await {
            Ok(Ok(true)) => {}
            // Too slow, too big, or gone: let it go.
            _ => return Ok(()),
        }
        let end = head
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .unwrap_or(head.len());
        let head = String::from_utf8_lossy(&head[..end]);
        let (method, reply) = self.reply(&head).await;
        let mut out = format!("HTTP/1.1 {} {}\r\n", reply.status, reason(reply.status));
        out.push_str("x-content-type-options: nosniff\r\nconnection: close\r\n");
        if !reply.headers.iter().any(|(n, _)| *n == "cache-control") {
            out.push_str("cache-control: no-store\r\n");
        }
        for (name, value) in &reply.headers {
            out.push_str(&format!("{name}: {value}\r\n"));
        }
        out.push_str(&format!("content-length: {}\r\n\r\n", reply.body.len()));
        tcp.write_all(out.as_bytes()).await?;
        if method != "HEAD" {
            tcp.write_all(&reply.body).await?;
        }
        tcp.shutdown().await
    }

    async fn reply(&self, head: &str) -> (String, Reply) {
        let mut lines = head.split("\r\n");
        let mut request = lines.next().unwrap_or_default().split(' ');
        let (method, target) = (
            request.next().unwrap_or_default().to_owned(),
            request.next().unwrap_or_default(),
        );
        let hosts: Vec<String> = lines
            .filter_map(|l| l.split_once(':'))
            .filter(|(name, _)| name.trim().eq_ignore_ascii_case("host"))
            .map(|(_, v)| v.trim().to_ascii_lowercase())
            .collect();
        let host = match &hosts[..] {
            [one] => one.clone(),
            _ => String::new(),
        };
        let allowed = ["127.0.0.1", "localhost", "[::1]"]
            .iter()
            .any(|name| host == format!("{name}:{}", self.port));
        if !allowed {
            return (method, Reply::text(421, "wrong host\n"));
        }
        if method != "GET" && method != "HEAD" {
            return (
                method,
                Reply::text(405, "read-only\n").with("allow", "GET, HEAD"),
            );
        }
        let path = target.split('?').next().unwrap_or_default();
        let Some(segments) = segments(path) else {
            return (method, Reply::text(400, "bad path\n"));
        };
        let reply = match segments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
            [""] => self.page().await,
            [name] if is_script(name) => match tokio::fs::read(self.assets.join(name)).await {
                Ok(bytes) => Reply::ok("text/javascript; charset=utf-8", bytes),
                Err(_) => Reply::not_found(),
            },
            ["timelines", "index.json"] => self.index().await,
            ["timelines", "blobs", hex] => self.blob(hex).await,
            ["timelines", run, file @ ("run.json" | "events.jsonl")] if is_run_id(run) => {
                let path = self.timelines.join("runs").join(run).join(file);
                match tokio::fs::read(path).await {
                    Ok(bytes) if file == "run.json" => {
                        Reply::ok("application/json; charset=utf-8", bytes)
                    }
                    Ok(mut bytes) => {
                        // A line still being written is left for the next read.
                        let whole = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
                        bytes.truncate(whole);
                        Reply::ok("application/jsonl; charset=utf-8", bytes)
                    }
                    Err(_) => Reply::not_found(),
                }
            }
            ["timelines", run, "diverge.json"] if is_run_id(run) => self.divergence(run).await,
            _ => Reply::not_found(),
        };
        (method, reply)
    }

    async fn page(&self) -> Reply {
        match tokio::fs::read(self.assets.join("index.html")).await {
            Ok(bytes) => Reply::ok("text/html; charset=utf-8", bytes)
                .with("content-security-policy", PAGE_CSP),
            Err(_) => Reply::text(
                503,
                &format!(
                    "The live view is not built: run `npm run build -w liveview` (looked in {}).\n",
                    self.assets.display()
                ),
            ),
        }
    }

    async fn index(&self) -> Reply {
        let timelines = self.timelines.clone();
        let runs = tokio::task::spawn_blocking(move || {
            // Opening a store creates it; a read-only view must not.
            if !timelines.join("runs").is_dir() {
                return Ok(Vec::new());
            }
            let mut runs = Store::open(timelines)?.runs()?;
            // RFC 3339 UTC times sort as text; ids break ties the same way.
            runs.sort_by(|a, b| (&b.started_at, &b.id).cmp(&(&a.started_at, &a.id)));
            Ok::<_, spul_protocol::tool::ToolError>(
                runs.into_iter().map(|r| r.id).collect::<Vec<_>>(),
            )
        })
        .await;
        match runs {
            Ok(Ok(ids)) => Reply::ok(
                "application/json; charset=utf-8",
                json!({ "runs": ids }).to_string().into_bytes(),
            ),
            Ok(Err(e)) => Reply::text(503, &format!("cannot list runs: {e}\n")),
            Err(e) => Reply::text(503, &format!("cannot list runs: {e}\n")),
        }
    }

    /// The run's first divergence, as `timeline.diverge` answers it but
    /// whole: cutting it would write what was cut to the store.
    async fn divergence(&self, run: &str) -> Reply {
        let (timelines, root, run) = (self.timelines.clone(), self.root.clone(), run.to_owned());
        let found = tokio::task::spawn_blocking(move || {
            // Opening a store creates it; a read-only view must not.
            if !timelines.join("runs").join(&run).is_dir() {
                return Ok(None);
            }
            let store = Store::open(timelines)?;
            if store.run_info(&run)?.outcome == RunOutcome::Running {
                return Ok(None);
            }
            let params = DivergeParams {
                run,
                baseline: None,
                max_bytes: Some(u64::MAX),
            };
            match crate::diverge(&store, &root, &params) {
                Ok(result) => Ok(Some(result)),
                Err(e) if e.data.kind == ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e),
            }
        })
        .await;
        match found {
            Ok(Ok(Some(result))) => Reply::ok(
                "application/json; charset=utf-8",
                json!(result).to_string().into_bytes(),
            ),
            Ok(Ok(None)) => Reply::not_found(),
            Ok(Err(e)) => Reply::text(503, &format!("cannot compare the run: {}\n", e.message)),
            Err(e) => Reply::text(503, &format!("cannot compare the run: {e}\n")),
        }
    }

    async fn blob(&self, hex: &str) -> Reply {
        let is_hex = hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        if !is_hex {
            return Reply::not_found();
        }
        match tokio::fs::read(self.timelines.join("blobs").join("sha256").join(hex)).await {
            Ok(bytes) => Reply::ok(blob_type(&bytes), bytes)
                .with("content-security-policy", BLOB_CSP)
                // Blobs are content-addressed, so they never change.
                .with("cache-control", "public, max-age=31536000, immutable"),
            Err(_) => Reply::not_found(),
        }
    }
}

/// Splits a URL path into decoded segments, or `None` if it is malformed.
fn segments(path: &str) -> Option<Vec<String>> {
    let rest = path.strip_prefix('/')?;
    rest.split('/').map(percent_decode).collect()
}

fn percent_decode(segment: &str) -> Option<String> {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = bytes.get(i + 1..i + 3)?;
            if !hex.iter().all(u8::is_ascii_hexdigit) {
                return None;
            }
            out.push(u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// A script name in the assets directory: no path, ending in `.js`.
fn is_script(name: &str) -> bool {
    name.ends_with(".js")
        && name.len() > 3
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        && !name.starts_with('.')
}

/// A run id names one directory under `runs/` and nothing else.
fn is_run_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('.')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn blob_type(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        return "image/png";
    }
    if bytes.starts_with(&[0xff, 0xd8]) {
        return "image/jpeg";
    }
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(256)]);
    let head = head.trim_start();
    let head = match head.strip_prefix("<?xml") {
        Some(rest) => rest.split_once('>').map_or("", |(_, r)| r).trim_start(),
        None => head,
    };
    if head.starts_with("<svg") {
        return "image/svg+xml";
    }
    "application/octet-stream"
}
