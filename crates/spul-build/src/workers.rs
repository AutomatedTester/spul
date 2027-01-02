//! How many test files run at once.

use std::num::NonZeroUsize;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};

use crate::system;

/// As many as leave half the cores for what the tests start: an app, its
/// services and a browser. Fewer where there is no memory for so many.
pub fn by_default() -> usize {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    for_machine(cores, system::free_memory())
}

/// What one test file more takes where its app is large: a Next.js server
/// that answers, its database, and a page of it.
const EACH: u64 = 512 << 20;

fn for_machine(cores: usize, free: Option<u64>) -> usize {
    let room = free.map_or(usize::MAX, |free| {
        usize::try_from(free / EACH).unwrap_or(usize::MAX)
    });
    (cores / 2).min(room).max(1)
}

/// The count a run asked for, if it did.
#[derive(Debug, Clone, Default)]
pub(crate) struct Asked(Arc<AtomicUsize>);

impl Asked {
    pub(crate) fn set(&self, workers: Option<NonZeroUsize>) {
        let workers = workers.map_or(0, NonZeroUsize::get);
        self.0.store(workers, Ordering::Relaxed);
    }

    pub(crate) fn get(&self) -> Option<NonZeroUsize> {
        NonZeroUsize::new(self.0.load(Ordering::Relaxed))
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_the_cores_are_used_where_there_is_memory_for_it() {
        let gigabytes = |n: u64| Some(n << 30);
        assert_eq!(for_machine(8, gigabytes(16)), 4);
        assert_eq!(for_machine(8, None), 4);
        assert_eq!(for_machine(64, gigabytes(4)), 8);
        assert_eq!(for_machine(8, gigabytes(1)), 2);
        // Never none.
        assert_eq!(for_machine(8, Some(0)), 1);
        assert_eq!(for_machine(1, gigabytes(16)), 1);
    }
}
