//! The events in which a page loads an app's own code: scripts, styles and
//! what else a build writes. See "An app's own code" in `spec/diverge.md`.

use std::collections::HashSet;

use serde_json::Value;
use spul_protocol::timeline::{Event, Stream};

use crate::{causes, web_origin};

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
        _ if path.ends_with(".map") => Some(Holds::Code),
        _ => None,
    }
}

impl Code {
    /// Finds the code of the app at `origin` in a run's events.
    pub(crate) fn of(events: &[&Event], origin: &str) -> Code {
        fn text<'a>(e: &'a Event, field: &str) -> Option<&'a str> {
            e.body.get(field)?.as_str()
        }
        let browser = |e: &&&Event| e.stream == Stream::Network && causes::service(e).is_none();
        let (mut code, mut requests, mut asked) = (Code::default(), HashSet::new(), HashSet::new());
        for e in events.iter().filter(browser) {
            let status = e.body.get("status").and_then(Value::as_u64);
            if !matches!(status, Some(200..=299 | 304)) {
                continue;
            }
            let from_app = text(e, "url").and_then(web_origin);
            let Some((_, path)) = from_app.filter(|(own, _)| own == origin) else {
                continue;
            };
            match holds(text(e, "mime_type").unwrap_or_default(), path) {
                Some(Holds::Page) => {
                    code.pages.insert(e.seq);
                }
                Some(Holds::Code) => {
                    requests.extend(text(e, "request"));
                    asked.extend(text(e, "method").map(|method| (method, path)));
                }
                None => {}
            }
        }
        let is_file = |e: &Event| match e.stream {
            Stream::Network => {
                causes::service(e).is_none()
                    && text(e, "request").is_some_and(|r| requests.contains(r))
            }
            // The service that hands the file out.
            Stream::Service => {
                text(e, "kind") == Some("request")
                    && text(e, "method")
                        .zip(text(e, "path"))
                        .is_some_and(|step| asked.contains(&step))
            }
            _ => false,
        };
        code.files = events
            .iter()
            .filter(|e| is_file(e))
            .map(|e| e.seq)
            .collect();
        code
    }
}
