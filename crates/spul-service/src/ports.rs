//! Free ports for the services whose tables have none (`spec/services.md`,
//! "The port a service listens on").
//!
//! They come from below the ranges that systems hand out to connections, so
//! that none takes one before its service does. Two Spuls on a machine keep
//! apart by what each holds: for every port it gives, the one 5000 above it,
//! which the system frees however a process ends.

use std::{
    hash::{BuildHasher, RandomState},
    io::ErrorKind,
    net::TcpListener,
    ops::Range,
    sync::{
        atomic::{AtomicU16, Ordering},
        LazyLock,
    },
};

use spul_protocol::tool::{ToolError, ToolResult};

use crate::{plan::Planned, run::accepts};

/// The ports that services are given.
const GIVEN: Range<u16> = 20_000..25_000;

/// Where each one's other port is, which says that it is given.
const ABOVE: u16 = 5_000;

/// Where to look next. Ports are given in turn, as one just used can take a
/// while to be free, and from a place of each process's own.
static NEXT: LazyLock<AtomicU16> = LazyLock::new(|| {
    let anywhere = RandomState::new().hash_one(std::process::id());
    AtomicU16::new((anywhere % GIVEN.len() as u64) as u16)
});

/// A port for one service of one session, which no other is given until this
/// is dropped.
#[derive(Debug)]
pub struct Port {
    service: String,
    number: u16,
    _held: TcpListener,
}

impl Port {
    pub fn service(&self) -> &str {
        &self.service
    }

    pub fn number(&self) -> u16 {
        self.number
    }

    /// One that is none of `declared`, which services have of their own, and
    /// whose other port is none of them either.
    async fn free(service: &str, declared: &[u16]) -> Option<Port> {
        for _ in GIVEN {
            let turn = NEXT.fetch_add(1, Ordering::Relaxed);
            let number = GIVEN.start + turn % GIVEN.len() as u16;
            if declared.contains(&number) || declared.contains(&(number + ABOVE)) {
                continue;
            }
            let Ok(held) = TcpListener::bind(("127.0.0.1", number + ABOVE)) else {
                continue;
            };
            if is_free(number).await {
                return Some(Port {
                    service: service.to_owned(),
                    number,
                    _held: held,
                });
            }
        }
        None
    }
}

/// Whether a service can listen on `port`, by either address of the loopback.
async fn is_free(port: u16) -> bool {
    let taken = |host| match TcpListener::bind((host, port)) {
        Ok(_) => false,
        // A machine can be without IPv6, and say so in more than one way.
        // Windows keeps ranges of ports for itself, which it denies.
        Err(e) => {
            host == "127.0.0.1"
                || matches!(e.kind(), ErrorKind::AddrInUse | ErrorKind::PermissionDenied)
        }
    };
    // One that listens on every address leaves these two free on some systems.
    !taken("127.0.0.1") && !taken("::1") && accepts(port).await.is_none()
}

/// Gives a free port to each service whose table has none. They are the
/// services' until what this returns is dropped. `declared` are the ports in
/// any table, whose services can start later.
pub async fn give(planned: &mut [Planned], declared: &[u16]) -> ToolResult<Vec<Port>> {
    let mut given = Vec::new();
    for service in planned.iter_mut().filter(|p| p.port.is_none()) {
        let port = Port::free(&service.name, declared).await.ok_or_else(|| {
            ToolError::Internal(format!(
                "service {}: no port from {} to {} is free",
                service.name,
                GIVEN.start,
                GIVEN.end - 1
            ))
        })?;
        service.port = Some(port.number);
        given.push(port);
    }
    Ok(given)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_port_is_given_once_and_not_where_something_listens() {
        let first = Port::free("shop", &[]).await.unwrap();
        // Whatever comes before it has been passed by.
        let next = GIVEN.start + NEXT.load(Ordering::Relaxed) % GIVEN.len() as u16;
        let listens = TcpListener::bind(("127.0.0.1", next));
        let held = first.number;
        assert!(TcpListener::bind(("127.0.0.1", held + ABOVE)).is_err());
        let second = Port::free("shop", &[]).await.unwrap();
        assert_ne!(second.number, held);
        assert_ne!(second.number, next);
        drop((listens, first));
        assert!(TcpListener::bind(("127.0.0.1", held + ABOVE)).is_ok());
    }

    #[tokio::test]
    async fn a_port_that_a_table_has_is_not_given_nor_held() {
        // All but one, by the port itself or by the one above it.
        let last = GIVEN.end - 1;
        let declared: Vec<u16> = (GIVEN.start..last)
            .map(|p| if p % 2 == 0 { p } else { p + ABOVE })
            .collect();
        if let Some(port) = Port::free("shop", &declared).await {
            assert_eq!(port.number, last);
        }
    }

    #[tokio::test]
    async fn a_port_that_something_listens_on_is_not_free() {
        for host in ["127.0.0.1", "0.0.0.0", "::1"] {
            let Ok(listens) = TcpListener::bind((host, 0)) else {
                continue;
            };
            let port = listens.local_addr().unwrap().port();
            assert!(!is_free(port).await, "{host}");
        }
    }
}
