//! An HTTP proxy that lets its owner answer for the hosts its clients ask.
//! It takes requests that name their whole URL, and tunnels (`CONNECT`),
//! whose requests it can read in the host's name, `https` ones too. Each
//! connection takes one request, so that a client sees at once when its
//! owner closes it without an answer.

use std::{
    future::poll_fn,
    io::Cursor,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use async_trait::async_trait;
use bytes::Bytes;
use hyper::{
    body::{Body, Incoming},
    service::service_fn,
    upgrade::OnUpgrade,
    Method, Request, Response, StatusCode, Uri,
};
use hyper_util::rt::TokioIo;
use rustls::ServerConfig;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};
use tokio_rustls::TlsAcceptor;

use crate::{
    internet::{Host, Io},
    quiet,
};

/// How a TLS connection starts.
const TLS_HANDSHAKE: u8 = 0x16;

/// How long a client says nothing in its tunnel before the proxy takes it
/// to wait for the host to speak first, as one for mail does. Only time in
/// which the machine runs counts.
const SILENCE: Duration = Duration::from_secs(5);

/// The same at a port of the web, where it is always the client that speaks
/// first: one that is silent is slow. It is less than a service gets to
/// settle, so that the test still hears which host it was.
const SLOW: Duration = Duration::from_secs(20);

fn patience(host: &Host) -> Duration {
    if matches!(host.port, 80 | 443) {
        SLOW
    } else {
        SILENCE
    }
}

/// How long a client that has its answer may take to leave.
const LEAVING: Duration = Duration::from_secs(1);

/// Closes a connection without an answer: to its client, a reset.
#[derive(Debug, thiserror::Error)]
#[error("the proxy closed the connection")]
pub(crate) struct Closed;

/// What becomes of a tunnel.
pub(crate) enum Tunnel<O> {
    /// The proxy reads what is asked in it. It holds the value until the
    /// first request is here, or none can come.
    Read(O),
    /// Passed on unread, over this way to its host.
    Unread(Box<dyn Io>),
    /// There is none, for this reason.
    None(String),
}

/// Whom a proxy asks. One serves the connections of one client.
#[async_trait]
pub(crate) trait Answers: Send + Sync + 'static {
    /// The body of each answer.
    type Body: Body<Data = Bytes, Error: Into<Box<dyn std::error::Error + Send + Sync>>>
        + From<Bytes>
        + Send
        + 'static;
    type Opening: Send;

    /// What to do with a tunnel to `host`.
    async fn tunnel(&self, host: &Host) -> Tunnel<Self::Opening>;

    /// Answers a request to `host`, or closes the connection. `opening` is
    /// that of its tunnel, if it came in one.
    async fn answer(
        &self,
        request: Request<Incoming>,
        host: Host,
        opening: Option<Self::Opening>,
    ) -> Result<Response<Self::Body>, Closed>;

    /// How to answer in the name of `host` in a tunnel with TLS in it.
    /// `None` closes it.
    fn answers_as(&self, host: &Host) -> Option<Arc<ServerConfig>>;

    /// A tunnel to `host` was used, and brought no request that can be
    /// read: its client does not take the certificate, does not speak
    /// HTTP/1.1, or waits for the host to speak first.
    fn unreadable(&self, host: &Host);
}

/// The host at `name` and `port`, before anything says what it speaks.
pub(crate) fn there(name: &str, port: u16) -> Host {
    let name = name.trim_start_matches('[').trim_end_matches(']');
    Host {
        https: port == 443,
        name: name.to_ascii_lowercase(),
        port,
    }
}

/// The host a request to the proxy names, or `None` when it names none.
fn named(uri: &Uri, https: bool) -> Option<Host> {
    let usual = if https { 443 } else { 80 };
    let name = uri.host().filter(|name| !name.is_empty())?;
    Some(Host {
        https,
        ..there(name, uri.port_u16().unwrap_or(usual))
    })
}

/// The tunnel a connection asked for, once it did.
type Wanted<A> = Mutex<Option<(OnUpgrade, Host, Tunnel<<A as Answers>::Opening>)>>;

/// Serves one connection of a client to its proxy, tunnel included.
pub(crate) async fn serve<A: Answers>(answers: Arc<A>, stream: TcpStream) {
    let wanted: Wanted<A> = Mutex::new(None);
    let service = service_fn(|request| proxy(&*answers, request, &wanted));
    let _ = hyper::server::conn::http1::Builder::new()
        .keep_alive(false)
        .serve_connection(TokioIo::new(stream), service)
        .with_upgrades()
        .await;
    let wanted = wanted.into_inner().unwrap_or_else(|e| e.into_inner());
    let Some((open, host, tunnel)) = wanted else {
        return;
    };
    let Ok(open) = open.await else {
        return;
    };
    let mut client = TokioIo::new(open);
    match tunnel {
        Tunnel::Read(opening) => read(&*answers, client, host, opening).await,
        Tunnel::Unread(mut there) => {
            let _ = tokio::io::copy_bidirectional(&mut client, &mut there).await;
        }
        Tunnel::None(_) => {}
    }
}

/// An answer of the proxy's own, which is no host's.
fn says<B: From<Bytes>>(status: StatusCode, text: &str) -> Response<B> {
    let mut answer = Response::new(B::from(Bytes::copy_from_slice(text.as_bytes())));
    *answer.status_mut() = status;
    answer
}

async fn proxy<A: Answers>(
    answers: &A,
    mut request: Request<Incoming>,
    wanted: &Wanted<A>,
) -> Result<Response<A::Body>, Closed> {
    if request.method() != Method::CONNECT {
        let https = request.uri().scheme_str() == Some("https");
        let Some(host) = named(request.uri(), https) else {
            let ask = "This is Spul's proxy: ask it for a whole URL.";
            return Ok(says(StatusCode::BAD_REQUEST, ask));
        };
        return answers.answer(request, host, None).await;
    }
    let Some(host) = named(request.uri(), true) else {
        let needs = "A tunnel needs a host and a port.";
        return Ok(says(StatusCode::BAD_REQUEST, needs));
    };
    let host = there(&host.name, host.port);
    let tunnel = answers.tunnel(&host).await;
    if let Tunnel::None(why) = &tunnel {
        return Ok(says(StatusCode::BAD_GATEWAY, why));
    }
    let open = hyper::upgrade::on(&mut request);
    *wanted.lock().unwrap_or_else(|e| e.into_inner()) = Some((open, host, tunnel));
    Ok(says(StatusCode::OK, ""))
}

/// Reads the request in a tunnel to `host`, and has it answered.
async fn read<A: Answers>(
    answers: &A,
    mut client: impl Io + 'static,
    mut host: Host,
    opening: A::Opening,
) {
    let mut first = [0];
    let read = tokio::select! {
        biased;
        read = client.read(&mut first) => read,
        () = quiet::passes(patience(&host)) => return answers.unreadable(&host),
    };
    // One the client closes unused asked nothing.
    if !matches!(read, Ok(1)) {
        return;
    }
    let (rest, write) = tokio::io::split(client);
    let client = tokio::io::join(Cursor::new(first).chain(rest), write);
    host.https = first[0] == TLS_HANDSHAKE;
    if !host.https {
        return converse(answers, client, host, opening).await;
    }
    let Some(config) = answers.answers_as(&host) else {
        return;
    };
    match TlsAcceptor::from(config).accept(client).await {
        Ok(client) => {
            // A client that looks up an address itself says here what it
            // looked up.
            if let Some(name) = client.get_ref().1.server_name() {
                if host.name.parse::<std::net::IpAddr>().is_ok() {
                    host.name = name.to_ascii_lowercase();
                }
            }
            converse(answers, client, host, opening).await;
        }
        Err(e) if in_tls(&e) => answers.unreadable(&host),
        // Its client went away.
        Err(_) => {}
    }
}

/// Whether TLS itself failed, and not the connection under it.
fn in_tls(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut next = Some(error);
    while let Some(error) = next {
        if error.is::<rustls::Error>() {
            return true;
        }
        // The source of an `io::Error` is that of the error it holds.
        let held = error.downcast_ref::<std::io::Error>();
        let held = held.and_then(std::io::Error::get_ref);
        if held.is_some_and(|held| held.is::<rustls::Error>()) {
            return true;
        }
        next = error.source();
    }
    false
}

/// Takes the one request a client sends in its tunnel. One that leaves
/// without it may have looked at the certificate only once TLS was done, as
/// Node.js does, and says nothing of why it left.
async fn converse<A: Answers>(
    answers: &A,
    client: impl Io + 'static,
    host: Host,
    opening: A::Opening,
) {
    let opening = Mutex::new(Some(opening));
    let heard = AtomicBool::new(false);
    let service = service_fn(|request| {
        heard.store(true, Ordering::SeqCst);
        let opening = opening.lock().unwrap_or_else(|e| e.into_inner()).take();
        answers.answer(request, host.clone(), opening)
    });
    let mut serving = hyper::server::conn::http1::Builder::new()
        .keep_alive(false)
        .serve_connection(TokioIo::new(client), service);
    let silent = async {
        quiet::passes(patience(&host)).await;
        if heard.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
    };
    let answered = tokio::select! {
        served = poll_fn(|cx| serving.poll_without_shutdown(cx)) => served.is_ok(),
        () = silent => false,
    };
    if !heard.load(Ordering::SeqCst) {
        answers.unreadable(&host);
    } else if answered {
        let _ = timeout(LEAVING, leave(serving.into_parts().io.into_inner())).await;
    }
}

/// Ends a connection, and hears its client out: a client of TLS says that it
/// leaves. A connection closed before that is reset, and on Windows what its
/// client has yet to read is then lost.
async fn leave(mut client: impl Io) {
    if client.shutdown().await.is_ok() {
        let mut rest = [0; 1024];
        while client.read(&mut rest).await.is_ok_and(|read| read > 0) {}
    }
}
