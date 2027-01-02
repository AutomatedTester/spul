//! Which running sessions have which browser: several can have one together,
//! each in a user context of its own, as a browser for each takes far more
//! memory.

use std::sync::{Arc, Mutex, MutexGuard};

use spul_browser::browser::Browser;

/// How many sessions have a browser at once. One browser does some of its work
/// for all of them in turn, so that more would wait for each other.
const TOGETHER: usize = 8;

/// What sessions have to have in common to share a browser.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Company {
    /// See [`spul_browser::browser::LaunchOptions::trusted`].
    pub trusted: Vec<String>,
    /// Whether they have gates. One holds the requests of every session in
    /// the browser, each for its own gate to answer.
    pub gated: bool,
}

/// A browser that runs sessions.
struct Taken {
    browser: Arc<Browser>,
    /// Who can join; `None` if it is one session's alone.
    company: Option<Company>,
    /// How many sessions it has served, these included.
    served: usize,
    /// How many have it now.
    now: usize,
    /// Whether each that left did so without a trace.
    clean: bool,
}

/// The browsers that run sessions now.
#[derive(Clone, Default)]
pub(crate) struct Seats(Arc<Mutex<Vec<Taken>>>);

/// A session's place in a browser. Dropped without [`Seat::leave`], the
/// session did not end as it should, and no other joins those still there.
pub(crate) struct Seat {
    seats: Seats,
    browser: Option<Arc<Browser>>,
}

/// What a session leaves behind in its browser.
#[derive(Debug, PartialEq)]
pub(crate) enum Left {
    /// Others, which have it still.
    Others,
    /// Nobody. It has served this many sessions, and is as good as new if all
    /// ended cleanly.
    Nobody { served: usize, clean: bool },
}

impl Seats {
    fn lock(&self) -> MutexGuard<'_, Vec<Taken>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A seat in a browser that runs sessions of this company already, has
    /// room and has served fewer than `most`.
    pub fn join(&self, company: &Company, most: usize) -> Option<Seat> {
        let mut all = self.lock();
        let taken = all.iter_mut().find(|t| {
            let room = t.now < TOGETHER && t.served < most;
            t.company.as_ref() == Some(company) && t.clean && room
        })?;
        taken.now += 1;
        taken.served += 1;
        Some(Seat {
            seats: self.clone(),
            browser: Some(taken.browser.clone()),
        })
    }

    /// The first seat in `browser`, which runs no session and has served
    /// `before`. Others can join if they are of its `company`.
    pub fn first(&self, browser: Arc<Browser>, company: Option<Company>, before: usize) -> Seat {
        self.lock().push(Taken {
            browser: browser.clone(),
            company,
            served: before + 1,
            now: 1,
            clean: true,
        });
        Seat {
            seats: self.clone(),
            browser: Some(browser),
        }
    }
}

impl Seat {
    /// The session has ended; `clean` says whether all of it is out of the
    /// browser.
    pub fn leave(mut self, clean: bool) -> Left {
        self.get_up(clean)
    }

    pub fn browser(&self) -> &Arc<Browser> {
        self.browser.as_ref().expect("a seat is left only once")
    }

    fn get_up(&mut self, clean: bool) -> Left {
        let Some(browser) = self.browser.take() else {
            return Left::Others;
        };
        let mut all = self.seats.lock();
        let at = all.iter().position(|t| Arc::ptr_eq(&t.browser, &browser));
        let Some(at) = at else { return Left::Others };
        let taken = &mut all[at];
        taken.clean &= clean;
        taken.now -= 1;
        if taken.now > 0 {
            return Left::Others;
        }
        let Taken { served, clean, .. } = all.swap_remove(at);
        Left::Nobody { served, clean }
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        self.get_up(false);
    }
}
