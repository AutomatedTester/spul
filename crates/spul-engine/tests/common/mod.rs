//! What several of these tests need.

use std::{
    net::TcpListener,
    sync::{
        atomic::{AtomicU16, Ordering},
        Mutex,
    },
};

/// A port nothing listens on, from below the range the system hands out,
/// so no other test's connection takes it before the service does. Nor does
/// another test, each of which may be a process of its own: this one holds
/// the port 20,000 above it for as long as it runs.
pub fn free_port() -> u16 {
    static NEXT: AtomicU16 = AtomicU16::new(0);
    static HELD: Mutex<Vec<TcpListener>> = Mutex::new(Vec::new());
    let base = (std::process::id() % 1000) as u16 * 20;
    loop {
        let port = 10_000 + (base + NEXT.fetch_add(1, Ordering::Relaxed)) % 20_000;
        let Ok(held) = TcpListener::bind(("127.0.0.1", port + 20_000)) else {
            continue;
        };
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            HELD.lock().unwrap().push(held);
            return port;
        }
    }
}
