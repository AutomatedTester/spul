//! The commands a driver's adapters run: each in a process group of its
//! own, so that stopping the driver stops everything they started too.
//!
//! A command in a group of its own is in the background of the terminal
//! Spul runs in: it cannot ask anything there, and Ctrl-C reaches only
//! Spul. A caller can limit how long they may take.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    io::{self, Read, Write},
    process::{Child, Command, ExitStatus, Output, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex, MutexGuard, PoisonError,
    },
    time::{Duration, Instant},
};

use crate::{lead::Lead, timing::Log};

#[cfg_attr(windows, path = "commands/started_windows.rs")]
#[cfg_attr(not(windows), path = "commands/started_unix.rs")]
mod started;

use started::{look_for_started, with_all_it_starts, Held};

/// How long a stopped command has to end by itself: it may be a Spul with
/// services and browsers of its own to stop.
const STOP_GRACE: Duration = Duration::from_secs(5);
/// How long to wait for what was killed to be gone.
const KILL_GRACE: Duration = Duration::from_secs(1);
/// How often to look whether something has ended.
const LOOK_EVERY: Duration = Duration::from_millis(50);

/// What is kept of each output of a command with a limit, half of it from
/// the start and half from the end: broken code can print without end.
const MOST_KEPT: usize = 16 << 20;

/// How long after a command with a limit ends what it wrote is waited for.
const DRAIN: Duration = Duration::from_secs(2);
/// The commands running now. Clones are handles to the same ones.
#[derive(Debug, Clone, Default)]
pub struct Commands {
    running: Arc<Mutex<Running>>,
    limit: Arc<Mutex<Option<Limit>>>,
    /// Where each one is led, if they run in a copy.
    lead: Option<Arc<Lead>>,
}

#[derive(Debug, Default)]
struct Running {
    /// Each one's process group.
    groups: BTreeSet<u32>,
    /// Set once they were told to stop: no more start.
    stopped: bool,
    /// What holds each one with all it started, where process groups do not.
    held: Held,
}

/// When commands have to be done.
#[derive(Debug, Clone)]
struct Limit {
    until: Instant,
    /// Whether a command was stopped for it.
    stopped: Arc<AtomicBool>,
}

/// The commands have a limit for as long as this is kept.
pub(crate) struct Limited {
    commands: Commands,
    stopped: Arc<AtomicBool>,
}

impl Limited {
    /// Whether a command was stopped because the limit was up.
    pub(crate) fn stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }
}

impl Drop for Limited {
    fn drop(&mut self) {
        *self.commands.limited() = None;
    }
}

impl Commands {
    fn lock(&self) -> MutexGuard<'_, Running> {
        self.running.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn limited(&self) -> MutexGuard<'_, Option<Limit>> {
        self.limit.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The same commands to stop, with a limit of their own, and led
    /// to a copy.
    pub(crate) fn apart(&self, lead: Lead) -> Commands {
        Commands {
            running: self.running.clone(),
            limit: Arc::default(),
            lead: Some(Arc::new(lead)),
        }
    }

    /// See [`Lead::led`]; none if they are not led.
    pub(crate) fn led(&self) -> BTreeMap<String, String> {
        self.lead.as_ref().map(|l| l.led()).unwrap_or_default()
    }

    /// Commands started from now on are stopped once `limit` is up, for as
    /// long as the result is kept; there is one limit at a time. What one
    /// of them started does not outlive it either: a server a test leaves
    /// running would answer the next one. Only what leaves both its group
    /// and its parent within a tenth of a second gets away.
    pub(crate) fn limit(&self, limit: Duration) -> Limited {
        let stopped = Arc::<AtomicBool>::default();
        *self.limited() = Some(Limit {
            until: Instant::now() + limit,
            stopped: stopped.clone(),
        });
        Limited {
            commands: self.clone(),
            stopped,
        }
    }

    #[cfg(test)]
    pub(crate) fn output(&self, cmd: &mut Command, input: Option<&[u8]>) -> io::Result<Output> {
        self.output_to(cmd, input, None)
    }

    /// Runs `cmd` like [`Command::output`], with `input` on its stdin. An
    /// error once [`Commands::stop`] was called, however far it got: what a
    /// command that was cut off says is no result. The same once the limit
    /// is up. What it says goes to `log` too, as it says it.
    pub(crate) fn output_to(
        &self,
        cmd: &mut Command,
        input: Option<&[u8]>,
        log: Option<Arc<Log>>,
    ) -> io::Result<Output> {
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        if let Some(lead) = &self.lead {
            lead.apply(cmd);
        }
        cmd.stdin(match input {
            Some(_) => Stdio::piped(),
            None => Stdio::null(),
        });
        with_all_it_starts(cmd);
        let mut child = {
            // Started under the lock, so that a stop sees it or it sees the
            // stop.
            let mut running = self.lock();
            if running.stopped {
                return Err(stopped());
            }
            let mut child = cmd.spawn()?;
            running.groups.insert(child.id());
            running.held.hold(&mut child);
            child
        };
        let group = child.id();
        let limit = self.limited().clone();
        let out = self.finish(&mut child, input, limit.as_ref(), log);
        let mut running = self.lock();
        running.groups.remove(&group);
        // What a command with no limit leaves running goes on.
        let goes_on = limit.is_none() && !running.stopped;
        running.held.release(group, goes_on);
        if running.stopped {
            return Err(stopped());
        }
        out
    }

    /// Reads all `child` says until it has ended and nothing else can write
    /// there. After a stop its end is enough: something it started that got
    /// away may hold its output open for ever.
    fn finish(
        &self,
        child: &mut Child,
        input: Option<&[u8]>,
        limit: Option<&Limit>,
        log: Option<Arc<Log>>,
    ) -> io::Result<Output> {
        let most = limit.map(|_| MOST_KEPT);
        let stdout = read(child.stdout.take(), most, log.clone());
        let stderr = read(child.stderr.take(), most, log);
        // On a thread of its own, as one that never reads would hold it up.
        let written = child.stdin.take().zip(input).map(|(mut stdin, input)| {
            let input = input.to_vec();
            let (tell, done) = mpsc::channel();
            std::thread::spawn(move || tell.send(stdin.write_all(&input)));
            done
        });
        let status = match limit {
            Some(limit) => self.wait_until(child, limit)?,
            None => child.wait()?,
        };
        let ended = Instant::now();
        let all = |done: &mpsc::Receiver<io::Result<()>>| loop {
            match done.recv_timeout(LOOK_EVERY) {
                Ok(done) => return done,
                Err(mpsc::RecvTimeoutError::Timeout) if !self.lock().stopped => {
                    // What left the group can still hold the pipes open.
                    if limit.is_some() && ended.elapsed() >= DRAIN {
                        return Ok(());
                    }
                }
                Err(_) => return Err(stopped()),
            }
        };
        all(&stdout.done)?;
        all(&stderr.done)?;
        if let Some(written) = written {
            all(&written)?;
        }
        Ok(Output {
            status,
            stdout: stdout.so_far(),
            stderr: stderr.so_far(),
        })
    }

    /// Waits for `child` to end, and stops it when `limit` is up, which is an
    /// error. Either way what it started is stopped too.
    fn wait_until(&self, child: &mut Child, limit: &Limit) -> io::Result<ExitStatus> {
        let mut groups = BTreeSet::from([child.id()]);
        let mut looked = Instant::now();
        loop {
            look_for_started(child, &mut groups, &mut looked);
            if let Some(status) = child.try_wait()? {
                self.end(child, &mut groups);
                return Ok(status);
            }
            if Instant::now() >= limit.until {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        limit.stopped.store(true, Ordering::SeqCst);
        self.end(child, &mut groups);
        let _ = child.kill();
        child.wait()?;
        let why = "it took longer than it was given";
        Err(io::Error::new(io::ErrorKind::TimedOut, why))
    }

    /// Stops the commands that run, with all they started, and lets no more
    /// start. Returns once they have gone, or have been killed, which on
    /// Windows is at once.
    pub fn stop(&self) {
        self.stop_within(STOP_GRACE);
    }
}

fn stopped() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "Spul is shutting down")
}

/// What a command says on one of its outputs.
struct Said {
    text: Arc<Mutex<Kept>>,
    /// Told once nothing can write there any more.
    done: mpsc::Receiver<io::Result<()>>,
}

impl Said {
    fn so_far(&self) -> Vec<u8> {
        let mut text = self.text.lock().unwrap_or_else(PoisonError::into_inner);
        let taken = Kept {
            taken: true,
            ..Kept::default()
        };
        std::mem::replace(&mut *text, taken).all()
    }
}

/// The start of a text and its end, with what is between left out if it is
/// longer than `most`.
#[derive(Debug, Default)]
struct Kept {
    most: Option<usize>,
    start: Vec<u8>,
    end: VecDeque<u8>,
    left_out: usize,
    /// Nobody asks for more.
    taken: bool,
}

impl Kept {
    fn add(&mut self, part: &[u8]) {
        let Some(most) = self.most else {
            self.start.extend_from_slice(part);
            return;
        };
        let fits = part.len().min((most / 2).saturating_sub(self.start.len()));
        self.start.extend_from_slice(&part[..fits]);
        self.end.extend(&part[fits..]);
        let over = self.end.len().saturating_sub(most / 2);
        self.end.drain(..over);
        self.left_out += over;
    }

    fn all(self) -> Vec<u8> {
        let mut all = self.start;
        if self.left_out > 0 {
            let note = format!("\n[Spul left out {} bytes here]\n", self.left_out);
            all.extend(note.into_bytes());
        }
        all.extend(self.end);
        all
    }
}

/// Reads `from` to its end on a thread of its own, and keeps `most` of it.
/// All of it goes to `log`, too.
fn read(
    from: Option<impl Read + Send + 'static>,
    most: Option<usize>,
    log: Option<Arc<Log>>,
) -> Said {
    let (tell, done) = mpsc::channel();
    let text = Arc::new(Mutex::new(Kept {
        most,
        ..Kept::default()
    }));
    let to = text.clone();
    std::thread::spawn(move || {
        let mut part = [0; 8192];
        let mut from = from;
        let read = loop {
            let Some(from) = from.as_mut() else {
                break Ok(());
            };
            match from.read(&mut part) {
                Ok(0) => break Ok(()),
                Ok(n) => {
                    let mut to = to.lock().unwrap_or_else(PoisonError::into_inner);
                    // What got away and still prints finds its pipe closed.
                    if to.taken {
                        break Ok(());
                    }
                    to.add(&part[..n]);
                    if let Some(log) = &log {
                        log.add(&part[..n]);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => break Err(e),
            }
        };
        let _ = tell.send(read);
    });
    Said { text, done }
}
