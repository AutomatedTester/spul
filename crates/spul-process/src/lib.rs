//! Ends the processes Spul started, with everything they started, on
//! Windows. There is nothing here on other systems, where process groups
//! and signals do this.
//!
//! Windows has no process groups to signal, and a process that is killed
//! leaves behind what it started: a killed chromedriver leaves Chrome. A
//! job object holds a process and all it starts, and ends them together.

#![cfg(windows)]

use std::{
    io,
    os::windows::io::RawHandle,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use win32job::{ExtendedLimitInfo, Job, JobError};

/// How often a family that was ended is looked at until it has gone.
const LOOK_EVERY: Duration = Duration::from_millis(10);

/// A process and everything it starts. Dropping it ends them all.
#[derive(Debug)]
pub struct Family {
    /// Closing this job ends every process in it.
    ending: Mutex<Option<Job>>,
    /// Holds the same processes, and can still be asked about them once
    /// the other job is closed.
    all: Job,
}

impl Family {
    /// The family of a process that has just been started. What it started
    /// before this call is not in it, so call this at once. An error when
    /// the process has already ended.
    pub fn of(process: RawHandle) -> io::Result<Self> {
        let all = Job::create().map_err(error)?;
        let ending = ends_when_closed()?;
        // The job a process is put in second is nested in the first.
        for job in [&all, &ending] {
            job.assign_process(process as isize).map_err(error)?;
        }
        Ok(Self {
            ending: Mutex::new(Some(ending)),
            all,
        })
    }

    /// Lets what still runs go on when this is dropped.
    pub fn let_go(&self) {
        let mut ending = self.ending.lock().unwrap_or_else(PoisonError::into_inner);
        let kept = ending
            .as_ref()
            .map(|job| job.set_extended_limit_info(&ExtendedLimitInfo::new()));
        // Closing a job that could not be told would end them.
        match (kept, ending.take()) {
            (Some(Err(_)), Some(job)) => drop(job.into_handle()),
            (_, job) => drop(job),
        }
    }

    /// DIAG
    pub fn running(&self) -> Vec<usize> {
        self.all.query_process_id_list().unwrap_or_else(|_| vec![0])
    }

    /// Whether every process in it has ended.
    pub fn is_gone(&self) -> bool {
        self.all
            .query_process_id_list()
            .is_ok_and(|running| running.is_empty())
    }

    /// Ends every process in it at once, and waits up to `limit` for them to
    /// go. Whether they have. Blocking.
    pub fn end(&self, limit: Duration) -> bool {
        drop(
            self.ending
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take(),
        );
        let deadline = Instant::now() + limit;
        while !self.is_gone() {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(LOOK_EVERY);
        }
        true
    }
}

/// Has everything this process starts from now on end when it does, however
/// it does: killed too. That includes what a command left running on
/// purpose, such as a compiler cache.
pub fn end_all_with_this_process() -> io::Result<()> {
    let job = ends_when_closed()?;
    job.assign_current_process().map_err(error)?;
    // Windows closes it when this process ends. This process is in it, so
    // closing it sooner would end this process.
    let _ = job.into_handle();
    Ok(())
}

fn ends_when_closed() -> io::Result<Job> {
    let mut limits = ExtendedLimitInfo::new();
    limits.limit_kill_on_job_close();
    Job::create_with_limit_info(&limits).map_err(error)
}

fn error(e: JobError) -> io::Error {
    io::Error::other(e)
}
