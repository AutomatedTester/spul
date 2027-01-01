//! What a run's app sent, from the run's network events
//! (spec/agents.md, "What the app sent").

use std::collections::HashMap;

use bytes::Bytes;
use spul_daemon::engine::Sent;
use spul_protocol::{
    protocol::RequestListParams,
    timeline::{Event, NetworkBody},
    tool::{ToolError, ToolResult},
};
use spul_world::{glob, network::has_request_body};

/// A request by its process, its number there and its redirect count.
type Hop = (String, String, u64);

/// What requests sent.
pub(crate) type Bodies = HashMap<Hop, Bytes>;

/// The process of a page's requests.
pub(crate) const PAGE: &str = "browser";

/// The requests of `events`, a run's network events in `seq` order, that
/// `params` asks for. `live` is what a session that still lasts knows better
/// than its run: what a page sent that the run may not have yet, and what was
/// sent before its secrets were taken out. `read` reads a stored body.
pub(crate) fn list(
    events: Vec<Event>,
    params: &RequestListParams,
    mut live: Bodies,
    read: impl Fn(&str) -> ToolResult<Vec<u8>>,
) -> ToolResult<Vec<Sent>> {
    let fits = |body: &NetworkBody| {
        let method = params.method.as_ref();
        let url = params.url.as_ref();
        method.map_or(true, |m| m.eq_ignore_ascii_case(&body.method))
            && url.map_or(true, |glob| glob::matches(glob, &body.url))
    };
    let mut all: Vec<(Sent, Option<String>, Hop)> = Vec::new();
    // A process numbers its own requests, and each hop of a redirect has the
    // number of the first.
    let mut places = HashMap::new();
    for event in events {
        let body: NetworkBody = serde_json::from_value(event.body)
            .map_err(|e| ToolError::Internal(format!("the run's event {}: {e}", event.seq)))?;
        if !fits(&body) {
            continue;
        }
        let process = event.origin.map(|o| o.process);
        let hop = body.redirect_count.unwrap_or(0);
        let key = (process.clone(), body.request.clone(), hop);
        let named = process.clone().unwrap_or_else(|| PAGE.to_owned());
        let place = *places.entry(key).or_insert_with(|| {
            let sent = Sent {
                seq: event.seq,
                process,
                method: body.method.clone(),
                url: body.url.clone(),
                phase: body.phase,
                status: None,
                answered_by: None,
                body: None,
                unread: false,
            };
            all.push((sent, None, (named, body.request.clone(), hop)));
            all.len() - 1
        });
        let (sent, stored, _) = &mut all[place];
        sent.phase = body.phase;
        sent.status = body.status;
        sent.answered_by = body.answered_by;
        if body.request_body.is_some() {
            *stored = body.request_body;
        }
    }
    let sent = all.into_iter().map(|(mut sent, stored, hop)| {
        let from_page = hop.0 == PAGE;
        let known = match (live.remove(&hop), stored) {
            (Some(body), _) => Some(Vec::from(body)),
            (None, Some(hash)) => Some(read(&hash)?),
            (None, None) => None,
        };
        match known {
            Some(body) => sent.body = Some(body).filter(|b| !b.is_empty()),
            // The world has every body that goes between services. Of a page's,
            // the run says when it has one, if only an empty one.
            None => sent.unread = from_page && has_request_body(&sent.method),
        }
        Ok(sent)
    });
    sent.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use spul_protocol::timeline::{NetworkPhase, Origin, Stream};

    fn event(seq: u64, process: &str, body: Value) -> Event {
        Event {
            seq,
            t: 0,
            stream: Stream::Network,
            run: "r".into(),
            cause: None,
            origin: Some(Origin::process(process)),
            body,
        }
    }

    fn step(phase: &str, request: &str, hop: u64, method: &str, path: &str) -> Value {
        json!({"phase": phase, "request": request, "redirect_count": hop, "method": method,
               "url": format!("http://shop{path}"), "status": 200})
    }

    fn of(events: Vec<Event>) -> Vec<Sent> {
        let params = serde_json::from_value(json!({"run": "r"})).unwrap();
        list(events, &params, HashMap::new(), |hash| {
            Ok(hash.as_bytes().to_vec())
        })
        .unwrap()
    }

    #[test]
    fn each_hop_and_each_process_has_requests_of_its_own() {
        let listed = of(vec![
            event(1, "browser", step("request", "1", 0, "GET", "/a")),
            event(2, "service:shop", step("request", "1", 0, "GET", "/b")),
            event(3, "browser", step("response", "1", 0, "GET", "/a")),
            event(4, "browser", step("request", "1", 1, "GET", "/c")),
        ]);
        let listed: Vec<_> = listed
            .iter()
            .map(|s| (s.seq, s.url.as_str(), s.phase))
            .collect();
        let want = [
            (1, "http://shop/a", NetworkPhase::Response),
            (2, "http://shop/b", NetworkPhase::Request),
            (4, "http://shop/c", NetworkPhase::Request),
        ];
        assert_eq!(listed, want);
    }

    #[test]
    fn what_the_session_knows_comes_before_what_the_run_has() {
        let mut stored = step("request", "1", 0, "POST", "/");
        stored["request_body"] = json!("sha256:x");
        let events = vec![
            event(1, "service:shop", stored),
            event(2, "browser", step("request", "1", 0, "POST", "/")),
            event(3, "browser", step("request", "1", 1, "POST", "/")),
        ];
        let live = [
            ("service:shop", 0, "word"),
            (PAGE, 0, "sent"),
            (PAGE, 1, ""),
        ];
        let live = live
            .map(|(from, hop, body)| ((from.to_owned(), "1".to_owned(), hop), Bytes::from(body)));
        let params = serde_json::from_value(json!({"run": "r"})).unwrap();
        let listed = list(events, &params, live.into(), |_| unreachable!()).unwrap();
        let listed: Vec<_> = listed.into_iter().map(|s| (s.unread, s.body)).collect();
        let body = |text: &str| (false, Some(text.as_bytes().to_vec()));
        assert_eq!(listed, [body("word"), body("sent"), (false, None)]);
    }

    #[test]
    fn a_page_s_body_that_the_run_does_not_have_is_unread() {
        let mut with_body = step("response", "4", 0, "POST", "/");
        with_body["request_body"] = json!("sha256:x");
        let listed = of(vec![
            event(1, "browser", step("request", "1", 0, "POST", "/")),
            event(2, "browser", step("request", "2", 0, "GET", "/")),
            event(3, "service:shop", step("request", "3", 0, "POST", "/")),
            event(4, "browser", step("request", "4", 0, "POST", "/")),
            event(5, "browser", with_body),
        ]);
        let listed: Vec<_> = listed
            .iter()
            .map(|s| (s.unread, s.body.is_some()))
            .collect();
        let want = [(true, false), (false, false), (false, false), (false, true)];
        assert_eq!(listed, want);
    }
}
