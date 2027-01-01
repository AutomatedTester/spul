//! Catches the requests that a browser's interception misses.
//!
//! Chrome (seen on 159) follows a redirect now and then without holding the
//! next request for the gate, or saying that it sent it. So a tab's browser
//! context asks everything of a proxy, [`Catcher`]. What the gate let go on to
//! the network passes through it. What the gate never held stops there, and
//! the gate answers it as it answers any other: see [`Interceptor::catch`].
//!
//! Of such a request Chrome tells little: the response of the redirect comes
//! with the next request's URL, and that request's own is never heard of. So
//! what Chrome tells is put right on its way in (`Told`), and whoever
//! listens hears what they would have heard without the slip.
//!
//! The slip is not Chrome's own but its WebDriver BiDi layer's, chromium-bidi,
//! which runs inside chromedriver. Chrome holds each request that a redirect
//! leads to and says so (`Fetch.requestPaused`). Now and then it says so before
//! it announces that request (`Network.requestWillBeSent`), and chromium-bidi
//! (seen up to 162) then lets the request go on by itself:
//! <https://issues.chromium.org/issues/600788949>. Once it keeps such a
//! request for the client, nothing reaches this proxy that the gate did not let
//! go on, `caught_redirects` in the timings file stays 0, and `Told` and
//! [`Interceptor::catch`] can go.
//!
//! The proxy itself has one more use. Chrome does not tell the body of a form
//! with a file while it holds the request that loads the next page
//! (<https://issues.chromium.org/issues/600808126>). So the gate has Chrome
//! send it, and it stops here, where all of it is there to pass on to the
//! service that it names. Once Chrome tells it, the proxy can go too.
//!
//! [`Interceptor::catch`]: crate::network::Interceptor::catch
//!
//! Requests to this machine take no proxy, and of an `https` request the
//! proxy sees no more than its host. Those are passed on: when one that the
//! gate should have held was missed, that is a tool error, as it is without
//! a catcher.

use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use bytes::Bytes;
use http_body_util::{combinators::BoxBody, BodyExt, Full};
use hyper::{
    body::Incoming,
    header::{HeaderName, HeaderValue, CONNECTION, PROXY_AUTHORIZATION},
    HeaderMap, Request, Response,
};
use hyper_util::{client::proxy::matcher::Matcher, rt::TokioIo};
use rustls::ServerConfig;
use serde_json::{json, Value};
use spul_browser::bidi::{BidiClient, BidiEvent, Correct};
use spul_protocol::tool::{ToolError, ToolResult};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{mpsc, oneshot, OnceCell},
    task::JoinSet,
};
use url::Url;

use crate::{
    authority::trusted_here,
    internet::{Host, Internet},
    proxy::{serve, there, Answers, Closed, Tunnel},
};

/// Headers that are between a client and its proxy.
const HOP: [&str; 7] = [
    "connection",
    "keep-alive",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "transfer-encoding",
    "upgrade",
];

/// A request that reached the proxy.
#[derive(Debug)]
pub(crate) struct Missed {
    pub method: String,
    pub url: String,
    pub headers: HeaderMap,
    pub body: Bytes,
    pub reply: oneshot::Sender<Reply>,
}

#[derive(Debug)]
pub(crate) enum Reply {
    /// The gate's answer. Dropped once the browser has it.
    Answer(Response<Bytes>, Delivered),
    /// The gate would have let it go on to the network, or did.
    Forward,
    /// The browser is to see it fail.
    Drop,
}

/// Tells the gate that an answer has gone out, when dropped.
#[derive(Debug)]
pub(crate) struct Delivered {
    pub hop: Hop,
    pub tell: mpsc::UnboundedSender<Caught>,
}

impl Drop for Delivered {
    fn drop(&mut self) {
        let _ = self.tell.send(Caught::Delivered(self.hop.clone()));
    }
}

/// What the catcher tells the gate.
#[derive(Debug)]
pub(crate) enum Caught {
    Request(Missed),
    /// The browser has the whole answer to this one.
    Delivered(Hop),
    /// The browser has had the time to say that the page may not read it.
    Settled(Hop),
}

type Gate = Arc<Mutex<Option<mpsc::UnboundedSender<Caught>>>>;

/// The proxy of one browser context, until dropped. With no gate to ask, it
/// passes everything on.
#[derive(Debug)]
pub struct Catcher {
    address: SocketAddr,
    gate: Gate,
    listening: tokio::task::JoinHandle<()>,
}

impl Drop for Catcher {
    fn drop(&mut self) {
        self.listening.abort();
    }
}

impl Catcher {
    /// Listens on this machine, and reaches other hosts as the machine's own
    /// settings say.
    pub async fn start() -> ToolResult<Catcher> {
        let failed = |e: std::io::Error| ToolError::Internal(format!("the browser's proxy: {e}"));
        let listener = TcpListener::bind("127.0.0.1:0").await.map_err(failed)?;
        let address = listener.local_addr().map_err(failed)?;
        let gate = Gate::default();
        let asked = gate.clone();
        let listening = tokio::spawn(async move {
            let mut open = JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        match accepted {
                            Ok((stream, _)) => {
                                open.spawn(serve_one(asked.clone(), stream));
                            }
                            // Such as no file handles left: some come free.
                            Err(_) => tokio::time::sleep(Duration::from_millis(10)).await,
                        }
                    }
                    Some(_) = open.join_next() => {}
                }
            }
        });
        Ok(Catcher {
            address,
            gate,
            listening,
        })
    }

    /// Where the browser is to find it.
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// Asks `gate` from now on.
    pub(crate) fn ask(&self, gate: mpsc::UnboundedSender<Caught>) {
        *self.gate.lock().unwrap_or_else(|e| e.into_inner()) = Some(gate);
    }
}

/// How this process's browsers reach the network. Most tests never do.
async fn internet() -> &'static Internet {
    static INTERNET: OnceCell<Internet> = OnceCell::const_new();
    let open = || async {
        // Only the machine's own proxy may be spoken to in TLS: a tunnel's
        // is the browser's.
        let trusted = tokio::task::spawn_blocking(trusted_here).await;
        Internet::new(Matcher::from_system(), &trusted.unwrap_or_default())
    };
    INTERNET.get_or_init(open).await
}

/// One connection's: the proxy takes one request on each.
struct Asker {
    gate: Gate,
    /// Held until the connection has closed: the browser has the answer by
    /// then.
    delivered: Mutex<Option<Delivered>>,
}

async fn serve_one(gate: Gate, stream: TcpStream) {
    let asker = Arc::new(Asker {
        gate,
        delivered: Mutex::new(None),
    });
    serve(asker, stream).await;
}

/// An answer's body: the gate's, or the real host's as it comes.
struct Stream(BoxBody<Bytes, hyper::Error>);

impl From<Bytes> for Stream {
    fn from(all: Bytes) -> Stream {
        Stream(Full::new(all).map_err(|never| match never {}).boxed())
    }
}

impl hyper::body::Body for Stream {
    type Data = Bytes;
    type Error = hyper::Error;

    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<hyper::body::Frame<Bytes>, hyper::Error>>> {
        std::pin::Pin::new(&mut self.0).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.0.is_end_stream()
    }

    fn size_hint(&self) -> hyper::body::SizeHint {
        self.0.size_hint()
    }
}

#[async_trait]
impl Answers for Asker {
    type Body = Stream;
    type Opening = ();

    async fn tunnel(&self, host: &Host) -> Tunnel<()> {
        match internet().await.tunnel(host).await {
            Ok(way) => Tunnel::Unread(way),
            Err(why) => Tunnel::None(why),
        }
    }

    async fn answer(
        &self,
        request: Request<Incoming>,
        host: Host,
        _: Option<()>,
    ) -> Result<Response<Stream>, Closed> {
        let (mut parts, body) = request.into_parts();
        let body = body.collect().await.map_err(|_| Closed)?.to_bytes();
        for name in HOP {
            parts.headers.remove(name);
        }
        let path = parts.uri.path_and_query().map_or("/", |p| p.as_str());
        let (reply, replied) = oneshot::channel();
        let missed = Missed {
            method: parts.method.to_string(),
            url: format!("{}{path}", host.origin()),
            headers: parts.headers.clone(),
            body: body.clone(),
            reply,
        };
        let gate = self.gate.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let reply = match gate {
            Some(gate) => match gate.send(Caught::Request(missed)) {
                Ok(()) => replied.await.unwrap_or(Reply::Drop),
                // The gate has ended, and nothing decides any more.
                Err(_) => Reply::Drop,
            },
            // The tab's session has not begun.
            None => Reply::Forward,
        };
        match reply {
            Reply::Answer(answer, delivered) => {
                *self.delivered.lock().unwrap_or_else(|e| e.into_inner()) = Some(delivered);
                Ok(answer.map(Stream::from))
            }
            Reply::Forward => {
                let path = path.to_owned();
                forward(parts, &path, body, &host).await
            }
            Reply::Drop => Err(Closed),
        }
    }

    fn answers_as(&self, _: &Host) -> Option<Arc<ServerConfig>> {
        None
    }

    fn unreadable(&self, _: &Host) {}
}

/// Asks the real host. When it cannot be asked, the browser is told no
/// more than that: the connection closes.
async fn forward(
    parts: hyper::http::request::Parts,
    path: &str,
    body: Bytes,
    host: &Host,
) -> Result<Response<Stream>, Closed> {
    let way = internet().await.reach(host).await.map_err(|_| Closed)?;
    let connected = hyper::client::conn::http1::handshake(TokioIo::new(way.io)).await;
    let (mut sender, connection) = connected.map_err(|_| Closed)?;
    // Ends once the answer's body has been read, or is dropped.
    tokio::spawn(connection);
    let whole = format!("{}{path}", host.origin());
    let uri = if way.proxy.is_some() { &whole } else { path };
    let mut request = Request::builder().method(parts.method).uri(uri);
    if let Some(headers) = request.headers_mut() {
        *headers = parts.headers;
        headers.insert(CONNECTION, HeaderValue::from_static("close"));
        if let Some(auth) = way.proxy.flatten() {
            headers.insert(PROXY_AUTHORIZATION, auth);
        }
    }
    let request = request.body(Full::new(body)).map_err(|_| Closed)?;
    let mut answer = sender.send_request(request).await.map_err(|_| Closed)?;
    for name in HOP {
        answer.headers_mut().remove(HeaderName::from_static(name));
    }
    Ok(answer.map(|body| Stream(body.boxed())))
}

/// A request and which of its redirects, as BiDi counts them.
pub(crate) type Hop = (String, u64);

pub(crate) fn hop(params: &Value) -> Hop {
    let id = params["request"]["request"].as_str().unwrap_or_default();
    let count = params["redirectCount"].as_u64().unwrap_or(0);
    (id.to_owned(), count)
}

/// Whether a browser follows a response of this status to its `Location`.
pub(crate) fn redirects(status: u64) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

/// The Fetch standard's method for the request a redirect leads to.
pub(crate) fn next_method(status: u64, method: &str) -> &str {
    match (status, method) {
        (301 | 302, "POST") => "GET",
        (303, m) if m != "GET" && m != "HEAD" => "GET",
        (_, m) => m,
    }
}

/// What the browser has told of its requests, put right.
#[derive(Debug, Default)]
pub(crate) struct Told(Mutex<Hops>);

#[derive(Debug, Default)]
struct Hops {
    urls: HashMap<Hop, String>,
    /// Those whose end the browser has told.
    ended: HashSet<Hop>,
    /// Those whose end was announced for it: it may still tell of it.
    announced: HashSet<Hop>,
    /// Those the browser did not tell of.
    caught: HashSet<Hop>,
    /// Those it told of with the count of a caught one.
    mixed_up: HashSet<Hop>,
    /// Those of them that the gate had fail.
    refused: HashSet<Hop>,
}

impl Told {
    fn hops(&self) -> std::sync::MutexGuard<'_, Hops> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Puts right what `browser` tells, until the result is dropped.
    pub fn correct(self: &Arc<Self>, browser: &BidiClient) -> Arc<Correct> {
        let told = self.clone();
        let correct: Arc<Correct> = Arc::new(move |event| told.hops().correct(event));
        browser.correct(&correct);
        correct
    }

    /// Tells everyone that the browser sent the request `params` is about.
    pub fn sent(&self, browser: &BidiClient, params: Value) {
        browser.announce(|| {
            let url = params["request"]["url"].as_str().unwrap_or_default();
            let (mut hops, hop) = (self.hops(), hop(&params));
            hops.urls.insert(hop.clone(), url.to_owned());
            hops.caught.insert(hop);
            vec![event("network.beforeRequestSent", params)]
        });
    }

    /// Tells everyone how the request in `asked` was answered, unless the
    /// browser has.
    pub fn completed(&self, browser: &BidiClient, asked: &Value, status: u16, headers: &Value) {
        browser.announce(|| {
            let (mut hops, hop) = (self.hops(), hop(asked));
            if hops.ended.contains(&hop) || !hops.announced.insert(hop) {
                return Vec::new();
            }
            let mut params = asked.clone();
            params["isBlocked"] = json!(false);
            if let Some(params) = params.as_object_mut() {
                params.remove("intercepts");
                params.remove("initiator");
            }
            params["response"] = json!({
                "url": asked["request"]["url"],
                "protocol": "http/1.1",
                "status": status,
                "statusText": "",
                "fromCache": false,
                "headers": headers,
                "mimeType": mime_type(headers),
                "bytesReceived": 0,
                "headersSize": null,
                "bodySize": null,
                "content": {"size": 0},
            });
            vec![event("network.responseCompleted", params)]
        });
    }

    /// Whether the browser told of this one with the count of a caught one.
    pub fn is_mixed_up(&self, hop: &Hop) -> bool {
        self.hops().mixed_up.contains(hop)
    }

    /// The gate has this one fail, and the browser is to say so as it does
    /// of any other.
    pub fn refused(&self, hop: Hop) {
        self.hops().refused.insert(hop);
    }
}

fn event(method: &str, params: Value) -> BidiEvent {
    BidiEvent {
        method: method.to_owned(),
        params,
    }
}

/// As Chrome gives it for an answer of the gate's: nothing when the answer
/// does not say.
fn mime_type(headers: &Value) -> String {
    let mut headers = headers.as_array().into_iter().flatten();
    let kind = headers.find(|h| {
        let name = h["name"].as_str().unwrap_or_default();
        name.eq_ignore_ascii_case("content-type")
    });
    let kind = kind.and_then(|h| h["value"]["value"].as_str());
    let kind = kind.and_then(|k| k.split(';').next()).unwrap_or_default();
    kind.trim().to_ascii_lowercase()
}

impl Hops {
    /// Gives whether anyone is to hear `event`.
    fn correct(&mut self, event: &mut BidiEvent) -> bool {
        let mut hop = hop(&event.params);
        let request = &mut event.params["request"];
        match event.method.as_str() {
            "network.beforeRequestSent" => {
                let url = request["url"].as_str().unwrap_or_default();
                // Chrome's count can leave out the one it did not tell of.
                while self.caught.contains(&hop) {
                    hop.1 += 1;
                    self.mixed_up.insert(hop.clone());
                }
                self.urls.insert(hop.clone(), url.to_owned());
                event.params["redirectCount"] = json!(hop.1);
            }
            "network.responseCompleted" => {
                if self.announced.contains(&hop) {
                    return false;
                }
                let url = self.urls.get(&hop);
                self.ended.insert(hop.clone());
                let status = event.params["response"]["status"].as_u64();
                if let Some(url) = url.filter(|_| status.is_some_and(redirects)) {
                    event.params["request"]["url"] = json!(url);
                }
            }
            "network.fetchError" => {
                if self.announced.contains(&hop) {
                    return false;
                }
                if self.refused.contains(&hop) {
                    event.params["errorText"] = json!("net::ERR_FAILED");
                }
                self.ended.insert(hop);
            }
            _ => {}
        }
        true
    }
}

/// Where a redirect from `base` leads, as the browser asks for it, without
/// its fragment. Only what a browser asks its proxy for in the open: no other
/// request can be caught.
pub(crate) fn leads_to(base: &str, location: &str) -> Option<String> {
    let mut url = Url::parse(base).ok()?.join(location).ok()?;
    url.set_fragment(None);
    // A browser sends these in a header.
    let _ = url.set_username("");
    let _ = url.set_password(None);
    catchable(&url).then(|| url.into())
}

fn catchable(url: &Url) -> bool {
    let name = url.host_str().unwrap_or_default();
    let name = name.trim_start_matches('[').trim_end_matches(']');
    let host = there(name, url.port_or_known_default().unwrap_or_default());
    url.scheme() == "http" && !host.is_here()
}

/// Whether a request for `url`, when the browser does not hold it, reaches
/// its proxy, which can tell what it is for.
pub(crate) fn is_catchable(url: &str) -> bool {
    Url::parse(url).is_ok_and(|url| catchable(&url))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_redirect_leads_where_a_browser_goes() {
        let from = |location: &str| leads_to("http://app.test/shop/cart?a=1#top", location);
        for (location, target) in [
            ("/done", "http://app.test/done"),
            ("done?b=2#end", "http://app.test/shop/done?b=2"),
            ("../done/./x/..", "http://app.test/done/"),
            ("?b=2", "http://app.test/shop/cart?b=2"),
            ("", "http://app.test/shop/cart?a=1"),
            ("//Other.test", "http://other.test/"),
            ("HTTP://other.test:80/a", "http://other.test/a"),
            ("http://other.test:8080?q", "http://other.test:8080/?q"),
            ("/caf\u{e9} x", "http://app.test/caf%C3%A9%20x"),
            (
                "/to?next=http://a.test/",
                "http://app.test/to?next=http://a.test/",
            ),
        ] {
            assert_eq!(from(location).as_deref(), Some(target), "{location}");
        }
        assert_eq!(from("https://app.test/"), None);
        assert_eq!(from("mailto:someone"), None);
        assert_eq!(from("http://localhost:8080/"), None);
    }
}
