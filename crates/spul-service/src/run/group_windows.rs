//! A service and what it started, on Windows: a job object holds them.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use tokio::net::TcpSocket;
use tokio::process::{Child, Command};
use tokio::time::{sleep, Instant};

use super::STOP_GRACE;

/// How long the port of a service that has gone may take to close: 8 ms was
/// the longest seen on a busy machine. One that is taken for longer is
/// another program's.
const PORT_CLOSES: Duration = Duration::from_secs(1);

/// [`Group::of`] does this, once it has started.
pub(super) fn start_in_one(_command: &mut Command) {}

#[derive(Debug)]
pub(super) struct Group {
    /// `None` if it ended at once, or if Windows would not hold them
    /// together. Dropping it ends what still runs of them.
    family: Option<spul_process::Family>,
    /// The port it listens on, if it is a service.
    port: Option<u16>,
}

impl Group {
    /// Holds `child`, just started, which errors call `what`.
    pub(super) fn of(child: &mut Child, what: &str) -> Group {
        let family =
            child
                .raw_handle()
                .and_then(|process| match spul_process::Family::of(process) {
                    Ok(family) => Some(family),
                    Err(e) => {
                        if matches!(child.try_wait(), Ok(None)) {
                            eprintln!(
                                "spul: cannot hold {what} and what it starts together, \
                         so stopping it may leave some of that running: {e}"
                            );
                        }
                        None
                    }
                });
        Group { family, port: None }
    }

    pub(super) fn listens_on(&mut self, port: u16) {
        self.port = Some(port);
    }

    /// Ends them at once: Windows has no signal that asks.
    pub(super) async fn end(&mut self, _child: &mut Child, _grace: Duration) {
        if let Some(family) = self.family.take() {
            let _ = tokio::task::spawn_blocking(move || family.end(STOP_GRACE)).await;
        }
    }

    /// Waits, once they have ended, until what they had open is closed.
    /// Windows counts a process as gone a moment before. Started again within
    /// it, the service would find its own port taken.
    pub(super) async fn closed(&self) {
        if let Some(port) = self.port {
            until_free(port, PORT_CLOSES).await;
        }
    }

    /// Whether that is so by now.
    pub(super) fn is_closed(&self) -> bool {
        self.port.map_or(true, is_free)
    }
}

/// Waits until nothing listens on `port`, for up to `limit`.
async fn until_free(port: u16, limit: Duration) {
    let deadline = Instant::now() + limit;
    while !is_free(port) && Instant::now() < deadline {
        sleep(Duration::from_millis(2)).await;
    }
}

/// Whether nothing listens on `port`, found by taking it for a moment:
/// Windows takes long to say that a connection is refused. It lets a port be
/// taken on one address while something listens on another, so each is tried.
/// Nothing listens on what is taken here: a client could connect to it, and
/// the Windows firewall would ask the user about it.
fn is_free(port: u16) -> bool {
    use std::io::ErrorKind::{AddrInUse, PermissionDenied};
    let hosts: [IpAddr; 4] = [
        Ipv4Addr::LOCALHOST.into(),
        Ipv4Addr::UNSPECIFIED.into(),
        Ipv6Addr::LOCALHOST.into(),
        Ipv6Addr::UNSPECIFIED.into(),
    ];
    hosts.into_iter().all(|host| {
        let socket = if host.is_ipv4() {
            TcpSocket::new_v4()
        } else {
            TcpSocket::new_v6()
        };
        socket
            .and_then(|socket| socket.bind((host, port).into()))
            .map_or_else(
                |e| !matches!(e.kind(), AddrInUse | PermissionDenied),
                |()| true,
            )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_port_is_waited_for_until_it_closes() {
        for host in ["127.0.0.1", "0.0.0.0"] {
            let open = std::net::TcpListener::bind((host, 0)).unwrap();
            let port = open.local_addr().unwrap().port();
            assert!(!is_free(port), "{host}");
            let started = Instant::now();
            let closes = tokio::spawn(async move {
                sleep(Duration::from_millis(100)).await;
                drop(open);
            });
            until_free(port, Duration::from_secs(30)).await;
            let waited = started.elapsed();
            assert!(waited >= Duration::from_millis(100), "{host}");
            assert!(waited < Duration::from_secs(30), "{host}");
            closes.await.unwrap();
        }
    }

    #[tokio::test]
    async fn a_port_that_stays_open_is_not_waited_for_longer_than_the_limit() {
        let open = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = open.local_addr().unwrap().port();
        until_free(port, Duration::from_millis(50)).await;
        assert!(!is_free(port));
    }
}
