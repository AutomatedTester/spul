//! How many test files run at once.

use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Mutex,
};

/// As many as leave half the cores for what the tests start: an app, its
/// services and a browser.
pub fn by_default() -> usize {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    (cores / 2).max(1)
}

/// What `work` gives for each of `0..count`, in that order, with `workers` at
/// it at once.
pub(crate) fn side_by_side<T: Send>(
    workers: usize,
    count: usize,
    work: impl Fn(usize) -> T + Sync,
) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let done = Mutex::new(Vec::with_capacity(count));
    std::thread::scope(|threads| {
        for _ in 0..workers.min(count) {
            threads.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= count {
                    return;
                }
                let made = work(i);
                done.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push((i, made));
            });
        }
    });
    let mut done = done.into_inner().unwrap_or_else(|e| e.into_inner());
    done.sort_by_key(|(i, _)| *i);
    done.into_iter().map(|(_, made)| made).collect()
}
