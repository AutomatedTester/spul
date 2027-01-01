//! What services ask of hosts that are no service here (`spec/services.md`,
//! "Requests to the outside"). Each service of the slice has an HTTP proxy
//! of its own, which variables that most HTTP libraries read tell it of
//! ([`ServiceGate::outside`]). Behind the proxy the gate answers each
//! request by its own URL, as it does a call to a service.
//!
//! The proxy accepts every tunnel, answers in the host's name with a
//! certificate of Spul's own, and refuses once it has read the request. Of
//! a tunnel in an open world it reads nothing, as the client may trust only
//! the host's own certificate, or speak something else than HTTP. What
//! comes with a whole URL is then recorded, and passed on as it comes.

use std::{
    collections::BTreeMap,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use async_trait::async_trait;
use bytes::Bytes;
use http_body_util::Full;
use hyper::{
    body::{Body, Frame, Incoming, SizeHint},
    header::{HeaderMap, HeaderValue, CONNECTION, PROXY_AUTHORIZATION},
    Request, Response, StatusCode,
};
use hyper_util::{client::proxy::matcher::Matcher, rt::TokioIo};
use rustls::ServerConfig;
use spul_protocol::tool::ToolResult;

use super::{
    called_by, exchange, wants_websocket, Answer, Asked, Call, OpenCall, ServiceGate, Shared,
    Target, Trouble, HOP_HEADERS,
};
use crate::{
    authority::Authority,
    internet::{Host, Internet},
    proxy::{there, Answers, Closed, Tunnel},
};

/// What the gates of one daemon share to answer for other hosts, and to
/// reach them where the world lets a request pass.
#[derive(Debug)]
pub struct Outside {
    authority: Arc<Authority>,
    internet: Internet,
}

/// The hosts a service reaches without the proxy: its own machine.
const NOT_THROUGH_IT: &str = "localhost,127.0.0.1,::1,[::1]";

impl Outside {
    /// Makes a new certificate, and reaches other hosts as the machine's
    /// own settings say.
    pub fn new() -> ToolResult<Outside> {
        let authority = Arc::new(Authority::new()?);
        let internet = Internet::new(Matcher::from_system(), authority.trusted());
        Ok(Outside::with(authority, internet))
    }

    /// Answers with `authority`'s certificates, and reaches other hosts
    /// through `internet`.
    pub fn with(authority: Arc<Authority>, internet: Internet) -> Outside {
        Outside {
            authority,
            internet,
        }
    }

    /// Asks the real host.
    pub(super) async fn forward(&self, asked: &Asked, host: &Host) -> Result<Answer, Trouble> {
        let way = self.internet.reach(host).await.map_err(Trouble::Outside)?;
        let mut headers = HeaderMap::new();
        let own = || HeaderValue::from_str(&host.authority()).ok();
        if let Some(host) = asked.host.clone().or_else(own) {
            headers.insert("host", host);
        }
        let (uri, auth) = named_to(way.proxy, host, &asked.path);
        headers.extend(auth.map(|auth| (PROXY_AUTHORIZATION, auth)));
        let failed = |e: hyper::Error| Trouble::Outside(format!("{}: {e}", host.name));
        exchange(way.io, asked, &uri, headers, failed).await
    }

    /// Passes a request on to the real host, and its answer back, each as
    /// it comes. One that asks for another protocol goes on in it.
    async fn stream(
        &self,
        mut request: Request<Incoming>,
        host: &Host,
    ) -> Result<Response<Carried>, String> {
        let failed = |e: hyper::Error| format!("{}: {e}", host.name);
        let way = self.internet.reach(host).await?;
        let (uri, auth) = named_to(way.proxy, host, &path(&request));
        *request.uri_mut() = uri.parse().map_err(|e| format!("{uri}: {e}"))?;
        let upgrades = request.headers().contains_key("upgrade");
        let theirs = upgrades.then(|| hyper::upgrade::on(&mut request));
        for_next(request.headers_mut(), upgrades);
        let headers = request.headers_mut();
        headers.extend(auth.map(|auth| (PROXY_AUTHORIZATION, auth)));
        if !upgrades {
            headers.insert(CONNECTION, HeaderValue::from_static("close"));
        }
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(way.io))
            .await
            .map_err(failed)?;
        // Ends once either side is done with it.
        tokio::spawn(connection.with_upgrades());
        let mut response = sender.send_request(request).await.map_err(failed)?;
        let switched = response.status() == StatusCode::SWITCHING_PROTOCOLS;
        if let Some(theirs) = theirs.filter(|_| switched) {
            let host = hyper::upgrade::on(&mut response);
            tokio::spawn(async move {
                if let (Ok(client), Ok(host)) = (theirs.await, host.await) {
                    let (mut client, mut host) = (TokioIo::new(client), TokioIo::new(host));
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut host).await;
                }
            });
        }
        for_next(response.headers_mut(), switched);
        Ok(response.map(Carried::Streamed))
    }
}

/// What the way to a host is asked, whose end may be a `proxy` that wants
/// the whole URL, and what that must hear to let it pass.
fn named_to(
    proxy: Option<Option<HeaderValue>>,
    host: &Host,
    path: &str,
) -> (String, Option<HeaderValue>) {
    match proxy {
        Some(auth) => (format!("{}{path}", host.origin()), auth),
        None => (path.to_owned(), None),
    }
}

fn path<B>(request: &Request<B>) -> String {
    let path = request.uri().path_and_query();
    path.map_or("/", |p| p.as_str()).to_owned()
}

/// Takes out what a message said to this connection alone, but for a change
/// of protocol that `upgrades`.
fn for_next(headers: &mut HeaderMap, upgrades: bool) {
    for name in HOP_HEADERS {
        let kept = matches!(name, "host" | "content-length")
            || upgrades && matches!(name, "upgrade" | "connection");
        if !kept {
            headers.remove(name);
        }
    }
}

/// The body of an answer at the proxy.
pub(super) enum Carried {
    /// The gate's, which it has whole.
    Whole(Full<Bytes>),
    /// A real host's, as it comes.
    Streamed(Incoming),
}

impl From<Bytes> for Carried {
    fn from(body: Bytes) -> Carried {
        Carried::Whole(Full::new(body))
    }
}

impl Body for Carried {
    type Data = Bytes;
    type Error = hyper::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, hyper::Error>>> {
        match self.get_mut() {
            Carried::Whole(body) => {
                let frame = Pin::new(body).poll_frame(cx);
                frame.map_err(|never| match never {})
            }
            Carried::Streamed(body) => Pin::new(body).poll_frame(cx),
        }
    }

    fn is_end_stream(&self) -> bool {
        match self {
            Carried::Whole(body) => body.is_end_stream(),
            Carried::Streamed(body) => body.is_end_stream(),
        }
    }

    fn size_hint(&self) -> SizeHint {
        match self {
            Carried::Whole(body) => body.size_hint(),
            Carried::Streamed(body) => body.size_hint(),
        }
    }
}

impl ServiceGate {
    /// The variables that send `from`'s requests to other hosts through the
    /// world. `None` when `from` is not in the slice, or the gate has no
    /// [`Outside`].
    pub fn outside(&self, from: &str) -> ToolResult<Option<BTreeMap<String, String>>> {
        let outside = self.shared.options.outside.as_ref();
        let (Some(outside), Some(proxy)) = (outside, self.proxies.get(from)) else {
            return Ok(None);
        };
        let mut vars = BTreeMap::new();
        for (name, value) in [
            ("HTTP_PROXY", proxy.as_str()),
            ("HTTPS_PROXY", proxy),
            ("NO_PROXY", NOT_THROUGH_IT),
        ] {
            vars.insert(name.to_owned(), value.to_owned());
            vars.insert(name.to_ascii_lowercase(), value.to_owned());
        }
        vars.insert("NODE_USE_ENV_PROXY".into(), "1".into());
        if self.shared.lock().gate.is_open() {
            vars.insert("SPUL_OUTSIDE".into(), "open".into());
            return Ok(Some(vars));
        }
        let file = outside.authority.file()?.to_string_lossy().into_owned();
        for name in [
            "NODE_EXTRA_CA_CERTS",
            "SSL_CERT_FILE",
            "REQUESTS_CA_BUNDLE",
            "CURL_CA_BUNDLE",
        ] {
            vars.insert(name.into(), file.clone());
        }
        Ok(Some(vars))
    }
}

/// What a connection to another machine is called, of which Spul reads no
/// request.
pub fn connection_url(host: &str, port: u16) -> String {
    format!("tcp://{}", there(host, port).authority())
}

/// A tunnel a service asked for, until the first request in it is here.
/// Its service is at work for as long.
pub(super) struct Opening {
    shared: Arc<Shared>,
    id: u64,
}

impl Opening {
    fn new(shared: &Arc<Shared>, from: &str, host: &Host) -> Opening {
        let mut state = shared.lock();
        state.tunnelled += 1;
        let id = state.tunnelled;
        let open = OpenCall {
            request: format!("t{id}"),
            from: from.to_owned(),
            to: host.authority(),
            method: "CONNECT".into(),
            url: host.origin(),
            periodic: false,
            trace_id: None,
            held: None,
            queued: false,
            redirected: false,
            document: None,
            key: None,
            given_up: false,
        };
        state.tunnels.insert(id, open);
        drop(state);
        shared.notify();
        Opening {
            shared: shared.clone(),
            id,
        }
    }
}

impl Drop for Opening {
    fn drop(&mut self) {
        self.shared.lock().tunnels.remove(&self.id);
        self.shared.notify();
    }
}

/// The proxy of one service.
pub(super) struct Proxy {
    pub shared: Arc<Shared>,
    pub from: String,
}

#[async_trait]
impl Answers for Proxy {
    type Body = Carried;
    type Opening = Opening;

    async fn tunnel(&self, host: &Host) -> Tunnel<Opening> {
        let open = self.shared.lock().gate.is_open();
        if !open && !host.is_here() {
            return Tunnel::Read(Opening::new(&self.shared, &self.from, host));
        }
        let reached = self.shared.outside().internet.tunnel(host).await;
        if !host.is_here() {
            let failed = reached.as_ref().err();
            self.shared.passed(&self.from, host, failed);
        }
        match reached {
            Ok(there) => Tunnel::Unread(there),
            Err(why) => Tunnel::None(why),
        }
    }

    async fn answer(
        &self,
        request: Request<Incoming>,
        host: Host,
        opening: Option<Opening>,
    ) -> Result<Response<Carried>, Closed> {
        let from = self.from.clone();
        self.shared
            .asked_outside(request, from, host, opening)
            .await
    }

    fn answers_as(&self, host: &Host) -> Option<Arc<ServerConfig>> {
        match self.shared.outside().authority.answers_as(&host.name) {
            Ok(config) => Some(config),
            Err(e) => {
                self.shared.lock().report.tool_errors.push(e.to_string());
                None
            }
        }
    }

    fn unreadable(&self, host: &Host) {
        self.shared.unreadable(&self.from, host);
    }
}

impl Shared {
    pub(super) fn outside(&self) -> &Outside {
        let outside = self.options.outside.as_ref();
        outside.expect("only a gate with an outside has proxies")
    }

    /// Answers a request of `from` to `host`, whose tunnel, if it came in
    /// one, is no longer waited for once it is a call.
    async fn asked_outside(
        &self,
        request: Request<Incoming>,
        from: String,
        host: Host,
        opening: Option<Opening>,
    ) -> Result<Response<Carried>, Closed> {
        if host.is_here() {
            // Unrecorded, as it is where the client goes past the proxy.
            let answer = self.outside().stream(request, &host).await;
            return answer.map_err(|_| Closed);
        }
        let service = !host.https && host.port == 80 && host.name != from;
        let target = if service && self.options.services.contains_key(&host.name) {
            Target::service(&host.name)
        } else if self.passes_on() {
            return self.passed_on(request, &from, &host).await;
        } else {
            Target {
                to: host.authority(),
                base: host.origin(),
                outside: Some(host),
            }
        };
        let answer = self.serve(request, from, target, opening).await;
        answer.map(|answer| answer.map(Carried::Whole))
    }

    /// Whether nothing is to come between a service and other hosts.
    fn passes_on(&self) -> bool {
        let faults = self.options.world.faults.as_ref();
        self.lock().gate.is_open() && faults.map_or(true, Vec::is_empty)
    }

    async fn passed_on(
        &self,
        request: Request<Incoming>,
        from: &str,
        host: &Host,
    ) -> Result<Response<Carried>, Closed> {
        let mut url = format!("{}{}", host.origin(), path(&request));
        if wants_websocket(request.headers()) {
            url = url.replacen("http", "ws", 1);
        }
        let origin = called_by(from, request.headers());
        let method = request.method().as_str().to_owned();
        let mut call = Call::open(self, from, &host.authority(), &method, url, origin);
        call.told_request();
        match self.outside().stream(request, host).await {
            Ok(answer) => {
                call.opened(answer.status().as_u16());
                Ok(answer)
            }
            Err(why) => {
                call.failed(&why);
                Err(Closed)
            }
        }
    }

    /// Records a connection to `host` with nothing in it that Spul can
    /// read, as a refused request.
    fn unreadable(&self, from: &str, host: &Host) {
        let mut call = self.connection(from, host);
        call.told_request();
        call.refused();
    }

    /// Records a tunnel to `host` that is passed on unread, or why it could
    /// not be.
    fn passed(&self, from: &str, host: &Host, failed: Option<&String>) {
        let mut call = self.connection(from, host);
        call.told_request();
        match failed {
            Some(why) => call.failed(why),
            None => call.opened(200),
        }
    }

    fn connection(&self, from: &str, host: &Host) -> Call<'_> {
        let origin = called_by(from, &HeaderMap::new());
        let url = connection_url(&host.name, host.port);
        Call::open(self, from, &host.authority(), "CONNECT", url, origin)
    }
}
