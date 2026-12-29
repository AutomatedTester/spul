//! The events in which a page loads an app's own code: scripts, styles and
//! what else a build writes. See "An app's own code" in `spec/diverge.md`.

use std::collections::{HashMap, HashSet};

use serde_json::Value;
use spul_protocol::timeline::{Event, Stream};

use crate::web_origin;

/// Where a run's timeline holds the app's own code, by `seq`.
#[derive(Default)]
pub(crate) struct Code {
    /// The events that are nothing but a file of it handed over.
    pub files: HashSet<u64>,
    /// The answers that name such files in their body.
    pub pages: HashSet<u64>,
}

enum Holds {
    Code,
    Page,
}

/// What an answer from the app holds, where that follows from its code.
fn holds(mime: &str, path: &str) -> Option<Holds> {
    let mime = mime.split(';').next().unwrap_or_default().trim();
    let mime = mime.to_ascii_lowercase();
    let path = path.split(['?', '#']).next().unwrap_or_default();
    match mime.as_str() {
        "text/html" | "text/x-component" => Some(Holds::Page),
        "text/css" | "application/wasm" | "application/vnd.ms-fontobject" => Some(Holds::Code),
        m if m.ends_with("javascript") || m.ends_with("ecmascript") => Some(Holds::Code),
        m if ["font/", "application/font", "application/x-font"]
            .iter()
            .any(|f| m.starts_with(f)) =>
        {
            Some(Holds::Code)
        }
        _ if path.ends_with(".map") || path.starts_with("/_nuxt/builds/") => Some(Holds::Code),
        _ => None,
    }
}

/// A step of a request: its id, and how often it was redirected before.
type Step<'a> = (&'a str, u64);

/// What the pages of one run asked their app for with `GET`.
struct Asked<'a> {
    events: &'a [&'a Event],
    /// The answers that are a file of the app's own code, by path.
    files: Vec<(Step<'a>, &'a str)>,
    /// The paths that had any other answer, or none.
    others: HashSet<&'a str>,
    pages: HashSet<u64>,
}

fn text<'a>(e: &'a Event, field: &str) -> Option<&'a str> {
    e.body.get(field)?.as_str()
}

/// The step an event in the browser belongs to.
fn step(e: &Event) -> Option<Step<'_>> {
    let process = e.origin.as_ref().map(|o| o.process.as_str());
    let in_browser = matches!(process, None | Some("browser"));
    (e.stream == Stream::Network && in_browser).then_some(())?;
    let redirects = e.body.get("redirect_count").and_then(Value::as_u64);
    Some((text(e, "request")?, redirects.unwrap_or(0)))
}

impl<'a> Asked<'a> {
    fn of(events: &'a [&'a Event], origin: &str) -> Asked<'a> {
        let mut asked = Asked {
            events,
            files: vec![],
            others: HashSet::new(),
            pages: HashSet::new(),
        };
        let mut unanswered = HashMap::new();
        for e in events {
            let Some(step) = step(e).filter(|_| text(e, "method") == Some("GET")) else {
                continue;
            };
            let from_app = text(e, "url").and_then(web_origin);
            let Some((_, path)) = from_app.filter(|(own, _)| own == origin) else {
                continue;
            };
            if text(e, "phase") == Some("request") {
                unanswered.insert(step, path);
                continue;
            }
            unanswered.remove(&step);
            let status = e.body.get("status").and_then(Value::as_u64);
            let fine = matches!(status, Some(200..=299 | 304));
            let holds = holds(text(e, "mime_type").unwrap_or_default(), path);
            match holds.filter(|_| fine) {
                Some(Holds::Code) => asked.files.push((step, path)),
                Some(Holds::Page) => {
                    asked.pages.insert(e.seq);
                    asked.others.insert(path);
                }
                None => {
                    asked.others.insert(path);
                }
            }
        }
        asked.others.extend(unanswered.into_values());
        asked
    }

    /// The code among these events, less the paths that either run was
    /// answered in another way.
    fn code(&self, other: &Asked) -> Code {
        let files = self
            .files
            .iter()
            .filter(|(_, path)| !self.others.contains(path) && !other.others.contains(path));
        let (steps, paths): (HashSet<Step>, HashSet<&str>) = files.copied().unzip();
        let is_file = |e: &&&Event| match e.stream {
            Stream::Network => step(e).is_some_and(|s| steps.contains(&s)),
            // The service that hands the file out.
            Stream::Service => {
                text(e, "kind") == Some("request")
                    && text(e, "method") == Some("GET")
                    && text(e, "path").is_some_and(|p| paths.contains(p))
            }
            _ => false,
        };
        Code {
            files: self.events.iter().filter(is_file).map(|e| e.seq).collect(),
            pages: self.pages.clone(),
        }
    }
}

impl Code {
    /// Finds the app's code in two runs' events, each with its app's origin.
    pub(crate) fn of_both(run: (&[&Event], &str), baseline: (&[&Event], &str)) -> (Code, Code) {
        let (a, b) = (Asked::of(run.0, run.1), Asked::of(baseline.0, baseline.1));
        (a.code(&b), b.code(&a))
    }
}
