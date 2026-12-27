//! The way to the real network for what a service asks of other machines:
//! through the proxy the machine's own settings name, if they do, and with
//! the certificate of an `https` host checked against what the machine
//! trusts.

use std::sync::Arc;

use bytes::Bytes;
use http_body_util::Empty;
use hyper::{header::HeaderValue, Request, Uri};
use hyper_util::{
    client::proxy::matcher::{Intercept, Matcher},
    rt::TokioIo,
};
use rustls::{
    pki_types::{CertificateDer, ServerName},
    ClientConfig, RootCertStore,
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
};
use tokio_rustls::TlsConnector;

use crate::authority::provider;

/// Any connection's two ways.
pub(crate) trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

/// An open way to a host.
pub(crate) struct Way {
    pub io: Box<dyn Io>,
    /// Set when it ends at a proxy that takes requests naming their whole
    /// URL, with what that proxy must hear to let one pass.
    pub proxy: Option<Option<HeaderValue>>,
}

/// A host on another machine, as a request names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Host {
    pub https: bool,
    /// Lower case, an IPv6 address without its brackets.
    pub name: String,
    pub port: u16,
}

impl Host {
    /// `host:port`, an IPv6 address in brackets.
    pub fn authority(&self) -> String {
        format!("{}:{}", self.bracketed(), self.port)
    }

    fn bracketed(&self) -> String {
        if self.name.contains(':') {
            format!("[{}]", self.name)
        } else {
            self.name.clone()
        }
    }

    /// The start of its URLs, as a browser writes them: with no port that
    /// goes without saying.
    pub fn origin(&self) -> String {
        let (scheme, usual) = if self.https {
            ("https", 443)
        } else {
            ("http", 80)
        };
        if self.port == usual {
            format!("{scheme}://{}", self.bracketed())
        } else {
            format!("{scheme}://{}", self.authority())
        }
    }

    /// Whether it is this machine.
    pub fn is_here(&self) -> bool {
        if self.name == "localhost" || self.name.ends_with(".localhost") {
            return true;
        }
        let address = self.name.parse::<std::net::IpAddr>();
        address.is_ok_and(|a| a.to_canonical().is_loopback() || a.is_unspecified())
    }
}

/// How the machine reaches other hosts.
pub struct Internet {
    proxies: Matcher,
    tls: Arc<ClientConfig>,
}

impl std::fmt::Debug for Internet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Internet").finish_non_exhaustive()
    }
}

impl Internet {
    /// Through `proxies`, trusting `trusted`.
    pub fn new<'c>(
        proxies: Matcher,
        trusted: impl IntoIterator<Item = &'c CertificateDer<'static>>,
    ) -> Internet {
        let mut roots = RootCertStore::empty();
        roots.add_parsable_certificates(trusted.into_iter().cloned());
        let mut tls = ClientConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .expect("ring has the default versions")
            .with_root_certificates(roots)
            .with_no_client_auth();
        tls.alpn_protocols = vec![b"http/1.1".to_vec()];
        Internet {
            proxies,
            tls: Arc::new(tls),
        }
    }

    /// Opens a way to `host`. The error says why there is none.
    pub(crate) async fn reach(&self, host: &Host) -> Result<Way, String> {
        let uri = host.origin().parse::<Uri>();
        let uri = uri.map_err(|e| format!("{}: {e}", host.origin()))?;
        let proxy = self.proxies.intercept(&uri).filter(|_| !host.is_here());
        let io = match &proxy {
            None => connect(&host.name, host.port).await?,
            Some(proxy) => {
                let to_proxy = self.to_proxy(proxy).await?;
                if !host.https {
                    return Ok(Way {
                        io: to_proxy,
                        proxy: Some(proxy.basic_auth().cloned()),
                    });
                }
                tunnel(to_proxy, proxy, host).await?
            }
        };
        let io = if host.https {
            self.secured(io, &host.name).await?
        } else {
            io
        };
        Ok(Way { io, proxy: None })
    }

    /// Opens a way to `host` for whatever its client speaks.
    pub(crate) async fn tunnel(&self, host: &Host) -> Result<Box<dyn Io>, String> {
        let https = Host {
            https: true,
            ..host.clone()
        };
        let uri = https.origin().parse::<Uri>();
        let uri = uri.map_err(|e| format!("{}: {e}", host.authority()))?;
        match self.proxies.intercept(&uri).filter(|_| !host.is_here()) {
            Some(proxy) => tunnel(self.to_proxy(&proxy).await?, &proxy, host).await,
            None => connect(&host.name, host.port).await,
        }
    }

    async fn to_proxy(&self, proxy: &Intercept) -> Result<Box<dyn Io>, String> {
        let uri = proxy.uri();
        let secure = uri.scheme_str() == Some("https");
        if !secure && uri.scheme_str() != Some("http") {
            let scheme = uri.scheme_str().unwrap_or_default();
            return Err(format!(
                "the machine's proxy speaks {scheme}, which Spul does not"
            ));
        }
        let name = uri.host().unwrap_or_default();
        let name = name.trim_start_matches('[').trim_end_matches(']');
        let port = uri.port_u16().unwrap_or(if secure { 443 } else { 80 });
        let io = connect(name, port).await;
        let io = io.map_err(|e| format!("the machine's proxy: {e}"))?;
        if secure {
            self.secured(io, name).await
        } else {
            Ok(io)
        }
    }

    async fn secured(&self, io: Box<dyn Io>, name: &str) -> Result<Box<dyn Io>, String> {
        let server = ServerName::try_from(name.to_owned()).map_err(|e| format!("{name}: {e}"))?;
        let connector = TlsConnector::from(self.tls.clone());
        let secured = connector.connect(server, io).await;
        Ok(Box::new(secured.map_err(|e| format!("{name}: {e}"))?))
    }
}

async fn connect(name: &str, port: u16) -> Result<Box<dyn Io>, String> {
    match TcpStream::connect((name, port)).await {
        Ok(stream) => Ok(Box::new(stream)),
        Err(e) => Err(format!("cannot connect to {name}:{port}: {e}")),
    }
}

/// Asks the proxy at the other end of `io` for a tunnel to `host`.
async fn tunnel(io: Box<dyn Io>, proxy: &Intercept, host: &Host) -> Result<Box<dyn Io>, String> {
    let failed = |e: hyper::Error| format!("the machine's proxy: {e}");
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(io))
        .await
        .map_err(failed)?;
    let mut request = Request::builder()
        .method("CONNECT")
        .uri(host.authority())
        .header("host", host.authority());
    if let Some(auth) = proxy.basic_auth() {
        request = request.header("proxy-authorization", auth);
    }
    let request = request.body(Empty::<Bytes>::new());
    let request = request.map_err(|e| format!("{}: {e}", host.authority()))?;
    let talking = tokio::spawn(connection.with_upgrades());
    let answer = sender.send_request(request).await.map_err(failed)?;
    if !answer.status().is_success() {
        talking.abort();
        return Err(format!(
            "the machine's proxy answered {} for {}",
            answer.status(),
            host.authority()
        ));
    }
    let open = hyper::upgrade::on(answer).await.map_err(failed)?;
    Ok(Box::new(TokioIo::new(open)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(https: bool, name: &str, port: u16) -> Host {
        Host {
            https,
            name: name.into(),
            port,
        }
    }

    #[test]
    fn a_host_is_written_as_a_browser_writes_it() {
        assert_eq!(host(true, "a.test", 443).origin(), "https://a.test");
        assert_eq!(host(false, "a.test", 80).origin(), "http://a.test");
        assert_eq!(host(false, "a.test", 443).origin(), "http://a.test:443");
        assert_eq!(host(true, "::2", 8443).origin(), "https://[::2]:8443");
        assert_eq!(host(true, "::2", 443).authority(), "[::2]:443");
    }

    #[test]
    fn this_machine_is_told_apart() {
        for name in [
            "localhost",
            "app.localhost",
            "127.0.0.1",
            "127.1.2.3",
            "::1",
            "0.0.0.0",
            "::ffff:127.0.0.1",
        ] {
            assert!(host(false, name, 80).is_here(), "{name}");
        }
        for name in ["a.test", "localhost.test", "10.0.0.1", "::2", "169.254.1.1"] {
            assert!(!host(false, name, 80).is_here(), "{name}");
        }
    }
}
