//! Handles that carry their own origin, so `handle.read` needs nothing
//! else (spec/agents.md, "Bounded replies"), and the stash that keeps the
//! parts of a cut list until they are read.
//!
//! Five kinds, each opaque to clients:
//!
//! - `h:t.<session>.<version>.<offset>.<node>`: a subtree of a session's
//!   tree at one version, its children from `offset` on. It names nothing
//!   once the tree moves to another version or the session ends.
//! - `h:e.<run>.<from>.<to>.<streams>`: a run's events from seq `from`, as
//!   `timeline.query` would select them. It lasts as long as the run.
//! - `h:f.<run>.<seq>`: the image of a run's frame event `seq`, read
//!   whole. It lasts as long as the run.
//! - `h:d.<run>.<seq>`: the file that a run's log event `seq` says was
//!   downloaded, read whole. It lasts as long as the run.
//! - `h:b.<run>.<seq>`: what the request that begins at a run's event `seq`
//!   sent, read whole. It lasts as long as the run.
//! - `h:s.<daemon>.<n>.<offset>`: a cut list from `offset` on, kept in
//!   this daemon's stash. It lasts while the daemon runs, unless the stash
//!   grows past [`STASH_BYTES`] and drops it as one of its oldest parts.
//!
//! Session and run ids are hex-encoded, so no id can break the pattern.

use std::{
    collections::{HashMap, VecDeque},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
};

use serde_json::Value;
use spul_protocol::timeline::Stream;

/// What a handle names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Handle {
    Tree {
        session: String,
        version: u64,
        node: String,
        offset: usize,
    },
    Events {
        run: String,
        from: u64,
        to: Option<u64>,
        streams: Option<Vec<Stream>>,
    },
    Frame {
        run: String,
        seq: u64,
    },
    Download {
        run: String,
        seq: u64,
    },
    Body {
        run: String,
        seq: u64,
    },
    Stash {
        daemon: String,
        n: u64,
        offset: usize,
    },
}

/// The streams, in the order of their bits in an events handle.
const STREAMS: [Stream; 7] = [
    Stream::Action,
    Stream::Tree,
    Stream::Network,
    Stream::Log,
    Stream::Clock,
    Stream::Frame,
    Stream::Service,
];

fn hex(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<String> {
    if s.is_empty() || s.len() % 2 != 0 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let bytes = (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect::<Option<Vec<u8>>>()?;
    String::from_utf8(bytes).ok()
}

fn number<T: std::str::FromStr>(s: &str) -> Option<T> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

impl Handle {
    pub fn render(&self) -> String {
        match self {
            Handle::Tree {
                session,
                version,
                node,
                offset,
            } => format!(
                "h:t.{}.{version}.{offset}.{}",
                hex(session),
                crate::bound::encode(node)
            ),
            Handle::Events {
                run,
                from,
                to,
                streams,
            } => {
                let to = to.map(|t| t.to_string()).unwrap_or_default();
                let mask = streams
                    .as_ref()
                    .map(|s| {
                        STREAMS
                            .iter()
                            .enumerate()
                            .filter(|(_, st)| s.contains(st))
                            .map(|(i, _)| 1u32 << i)
                            .sum::<u32>()
                            .to_string()
                    })
                    .unwrap_or_default();
                format!("h:e.{}.{from}.{to}.{mask}", hex(run))
            }
            Handle::Frame { run, seq } => format!("h:f.{}.{seq}", hex(run)),
            Handle::Download { run, seq } => format!("h:d.{}.{seq}", hex(run)),
            Handle::Body { run, seq } => format!("h:b.{}.{seq}", hex(run)),
            Handle::Stash { daemon, n, offset } => format!("h:s.{daemon}.{n}.{offset}"),
        }
    }

    /// The handle `text` renders, or `None` if it is not one of these.
    pub fn parse(text: &str) -> Option<Handle> {
        let rest = text.strip_prefix("h:")?;
        let (kind, rest) = rest.split_once('.')?;
        match kind {
            "t" => {
                let mut parts = rest.splitn(4, '.');
                let session = unhex(parts.next()?)?;
                let version = number(parts.next()?)?;
                let offset = number(parts.next()?)?;
                let node = crate::bound::decode(parts.next()?)?;
                Some(Handle::Tree {
                    session,
                    version,
                    node,
                    offset,
                })
            }
            "e" => {
                let parts: Vec<&str> = rest.split('.').collect();
                let [run, from, to, mask] = parts[..] else {
                    return None;
                };
                let to = if to.is_empty() {
                    None
                } else {
                    Some(number(to)?)
                };
                let streams = if mask.is_empty() {
                    None
                } else {
                    let mask: u32 = number(mask)?;
                    if mask >> STREAMS.len() != 0 {
                        return None;
                    }
                    Some(
                        STREAMS
                            .iter()
                            .enumerate()
                            .filter(|(i, _)| mask & (1 << i) != 0)
                            .map(|(_, s)| *s)
                            .collect(),
                    )
                };
                Some(Handle::Events {
                    run: unhex(run)?,
                    from: number(from)?,
                    to,
                    streams,
                })
            }
            "f" | "d" => {
                let (run, seq) = rest.split_once('.')?;
                let (run, seq) = (unhex(run)?, number(seq)?);
                Some(match kind {
                    "f" => Handle::Frame { run, seq },
                    _ => Handle::Download { run, seq },
                })
            }
            "b" => {
                let (run, seq) = rest.split_once('.')?;
                Some(Handle::Body {
                    run: unhex(run)?,
                    seq: number(seq)?,
                })
            }
            "s" => {
                let parts: Vec<&str> = rest.split('.').collect();
                let [daemon, n, offset] = parts[..] else {
                    return None;
                };
                if daemon.is_empty() || !daemon.bytes().all(|b| b.is_ascii_alphanumeric()) {
                    return None;
                }
                Some(Handle::Stash {
                    daemon: daemon.to_string(),
                    n: number(n)?,
                    offset: number(offset)?,
                })
            }
            _ => None,
        }
    }
}

/// The most bytes of cut lists the stash keeps. Past this, the oldest
/// parts are dropped and their handles name nothing.
pub const STASH_BYTES: usize = 64 * 1024 * 1024;

/// What a stash handle reads: the rest of a cut list, or of a cut text
/// (such as a response body), from the handle's offset on.
pub enum Part {
    List(Vec<Value>),
    Text(String),
}

#[derive(Default)]
struct Kept {
    parts: HashMap<u64, Arc<Part>>,
    order: VecDeque<(u64, usize)>,
    bytes: usize,
}

/// The rest of each cut list or text, until it is pushed out.
pub struct Stash {
    daemon: String,
    next: AtomicU64,
    kept: Mutex<Kept>,
}

impl Stash {
    /// A stash whose handles name `daemon`, an alphanumeric id that tells
    /// this daemon's handles from another's.
    pub fn new(daemon: &str) -> Self {
        Stash {
            daemon: daemon.chars().filter(char::is_ascii_alphanumeric).collect(),
            next: AtomicU64::new(0),
            kept: Mutex::new(Kept::default()),
        }
    }

    /// The longest handle this stash can give.
    pub fn longest_handle(&self) -> usize {
        self.handle(u64::MAX, usize::MAX).len()
    }

    /// The handle for part `n` from `offset` on.
    pub fn handle(&self, n: u64, offset: usize) -> String {
        Handle::Stash {
            daemon: self.daemon.clone(),
            n,
            offset,
        }
        .render()
    }

    /// Keeps `items` and returns the handle that reads them.
    pub fn keep(&self, items: Vec<Value>) -> String {
        let size: usize = items
            .iter()
            .map(|v| serde_json::to_string(v).map_or(0, |s| s.len()))
            .sum();
        let n = self.put(Part::List(items), size);
        self.handle(n, 0)
    }

    /// Keeps `text` and returns its number: `handle(n, offset)` reads it
    /// from the byte `offset` on.
    pub fn keep_text(&self, text: String) -> u64 {
        let size = text.len();
        self.put(Part::Text(text), size)
    }

    fn put(&self, part: Part, size: usize) -> u64 {
        let n = self.next.fetch_add(1, Ordering::Relaxed);
        let mut kept = self.kept.lock().expect("stash lock");
        kept.parts.insert(n, Arc::new(part));
        kept.order.push_back((n, size));
        kept.bytes += size;
        while kept.bytes > STASH_BYTES && kept.order.len() > 1 {
            let Some((old, size)) = kept.order.pop_front() else {
                break;
            };
            kept.parts.remove(&old);
            kept.bytes -= size;
        }
        n
    }

    /// The part a stash handle names, if this stash still has it.
    pub fn get(&self, daemon: &str, n: u64) -> Option<Arc<Part>> {
        if daemon != self.daemon {
            return None;
        }
        self.kept.lock().expect("stash lock").parts.get(&n).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_of_handle_reads_back_as_itself() {
        let handles = [
            Handle::Body {
                run: "r-1".into(),
                seq: 12,
            },
            Handle::Tree {
                session: "s-18f.p1-3".into(),
                version: 7,
                node: "row/7.x".into(),
                offset: 12,
            },
            Handle::Tree {
                session: "s".into(),
                version: 0,
                node: "".into(),
                offset: 0,
            },
            Handle::Events {
                run: "r-1".into(),
                from: 40,
                to: Some(90),
                streams: Some(vec![Stream::Action, Stream::Service]),
            },
            Handle::Events {
                run: "r 2".into(),
                from: 0,
                to: None,
                streams: None,
            },
            Handle::Download {
                run: "run-1".into(),
                seq: 3,
            },
            Handle::Frame {
                run: "r-18f.p1-3".into(),
                seq: 7,
            },
            Handle::Stash {
                daemon: "18fp1a".into(),
                n: 3,
                offset: 40,
            },
        ];
        for h in handles {
            let text = h.render();
            assert!(
                text.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':')),
                "{text}"
            );
            assert_eq!(Handle::parse(&text), Some(h), "{text}");
        }
    }

    #[test]
    fn text_that_is_not_a_handle_parses_as_nothing() {
        for text in [
            "h:nope",
            "h:t.zz.1.0.n1",
            "h:t.73.x.0.n1",
            "h:e.72",
            "h:e.72.1.2.999",
            "h:s.a-b.1.0",
            "h:s.a.1",
            "x:s.a.1",
        ] {
            assert_eq!(Handle::parse(text), None, "{text}");
        }
    }

    #[test]
    fn the_stash_drops_its_oldest_parts_past_its_limit() {
        let stash = Stash::new("d1");
        let big = Value::String("x".repeat(STASH_BYTES / 2));
        let first = stash.keep(vec![big.clone()]);
        stash.keep(vec![big.clone()]);
        let third = stash.keep(vec![big]);
        let n = |h: &str| match Handle::parse(h) {
            Some(Handle::Stash { n, .. }) => n,
            _ => panic!("{h}"),
        };
        assert!(stash.get("d1", n(&first)).is_none());
        assert!(stash.get("d1", n(&third)).is_some());
        assert!(stash.get("d2", n(&third)).is_none(), "another daemon's");
    }
}
