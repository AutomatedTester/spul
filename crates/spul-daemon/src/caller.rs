//! Who may connect. The daemon runs a project's builds and tests and reads
//! its recordings, for programs. A browser lets any page it has open connect
//! to a port of this machine as well, and says which page it is in `Origin`,
//! so one from elsewhere is refused. So is a connection to any name for this
//! machine but `localhost`: whoever owns a name can have it lead here, and
//! a page cannot do that with an address.
//!
//! The WebDriver endpoint has a check like it (`from_this_machine` in
//! `crates/spul-browser/src/endpoint.rs`).

use std::net::IpAddr;

use tokio_tungstenite::tungstenite::{
    handshake::server::{ErrorResponse, Request, Response},
    http::{header, HeaderName, StatusCode},
};

/// Lets a WebSocket handshake go on, or refuses it and says why.
// The handshake's own type for a refusal.
#[allow(clippy::result_large_err)]
pub(crate) fn check(request: &Request, answer: Response) -> Result<Response, ErrorResponse> {
    match refusal(request) {
        None => Ok(answer),
        Some(why) => {
            let mut refused = ErrorResponse::new(Some(why));
            *refused.status_mut() = StatusCode::FORBIDDEN;
            Err(refused)
        }
    }
}

fn refusal(request: &Request) -> Option<String> {
    let all = |name: HeaderName| {
        let values = request.headers().get_all(name).iter();
        values.map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
    };
    let from = all(header::ORIGIN).find(|origin| {
        let host = origin.split_once("://").map(|(_, host)| host);
        !host.is_some_and(|host| match named(host) {
            Name::Localhost => true,
            Name::Address(ip) => ip.is_loopback(),
            Name::Other => false,
        })
    });
    if let Some(from) = from {
        return Some(format!("Spul takes no connections from pages of {from}\n"));
    }
    let to = all(header::HOST).find(|host| matches!(named(host), Name::Other))?;
    Some(format!(
        "Spul takes no connections to {to}: use localhost or an IP address\n"
    ))
}

enum Name {
    Localhost,
    Address(IpAddr),
    Other,
}

/// What `host`, which may end in a port, names.
fn named(host: &str) -> Name {
    let name = match host.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => host.split(':').next().unwrap_or_default(),
    };
    if name.eq_ignore_ascii_case("localhost") {
        return Name::Localhost;
    }
    name.parse().map_or(Name::Other, Name::Address)
}
