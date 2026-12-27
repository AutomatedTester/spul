//! What this process has asked of browsers since it started. Whoever wants
//! to know what one piece of work asked reads them before and after it.

use std::{
    cell::Cell,
    future::Future,
    sync::atomic::{AtomicU64, Ordering},
};

static ROUND_TRIPS: AtomicU64 = AtomicU64::new(0);
static AHEAD: AtomicU64 = AtomicU64::new(0);
static STARTS: AtomicU64 = AtomicU64::new(0);
static CAUGHT: AtomicU64 = AtomicU64::new(0);

/// Commands sent to a browser over BiDi whose answer Spul asked for. Those of
/// a client that speaks classic WebDriver through Spul are not among them.
pub fn round_trips() -> u64 {
    ROUND_TRIPS.load(Ordering::Relaxed)
}

/// Browsers started, each with its driver where it has one.
pub fn browser_starts() -> u64 {
    STARTS.load(Ordering::Relaxed)
}

/// Redirects that a browser followed without holding the next request for
/// Spul, and that Spul answered all the same.
pub fn caught_redirects() -> u64 {
    CAUGHT.load(Ordering::Relaxed)
}

/// Counts one of those.
pub fn caught_redirect() {
    CAUGHT.fetch_add(1, Ordering::Relaxed);
}

tokio::task_local! {
    /// The commands sent so far by the work [`ahead`] runs.
    static APART: Cell<u64>;
}

/// Runs `work` that nobody has asked for yet, and gives how many round trips
/// it took with what it gives. They are left out of [`round_trips`] until
/// something uses the work and says so with [`used`]: whether work is done
/// ahead at all depends on how long a browser was idle, so counted at once it
/// would make the same tests ask for more in one run than in another. Tasks
/// that `work` spawns are counted as usual.
pub async fn ahead<F: Future>(work: F) -> (F::Output, u64) {
    let work = async {
        let gave = work.await;
        (gave, APART.with(Cell::get))
    };
    APART.scope(Cell::new(0), work).await
}

/// Counts `trips` made [`ahead`], now that something uses what they did.
pub fn used(trips: u64) {
    ROUND_TRIPS.fetch_add(trips, Ordering::Relaxed);
}

/// Round trips made [`ahead`] so far, used or not.
pub fn made_ahead() -> u64 {
    AHEAD.load(Ordering::Relaxed)
}

pub(crate) fn sent() {
    let apart = APART.try_with(|n| n.set(n.get() + 1)).is_ok();
    let count = if apart { &AHEAD } else { &ROUND_TRIPS };
    count.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn started() {
    STARTS.fetch_add(1, Ordering::Relaxed);
}
