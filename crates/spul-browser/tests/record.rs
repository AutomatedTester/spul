//! Recording browser events into a timeline.

mod support;

use std::sync::Arc;

use serde_json::{json, Value};
use spul_browser::{
    bidi::BidiEvent,
    record::{self, Recorder, EVENTS},
    BrowserSession,
};
use spul_protocol::{timeline::Stream, tool::ToolError};
use support::{launch, serve, within, Appended, FakeTimeline};
use tokio::sync::broadcast;

fn event(method: &str, params: Value) -> BidiEvent {
    BidiEvent {
        method: method.into(),
        params,
    }
}

fn request(id: &str, url: &str) -> Value {
    json!({"request": id, "method": "GET", "url": url, "headers": [], "cookies": []})
}

#[tokio::test]
async fn network_and_log_events_become_timeline_events_with_the_current_cause() {
    let (tx, rx) = broadcast::channel(16);
    let timeline = Arc::new(FakeTimeline::default());
    let recorder = Recorder::start(rx, timeline.clone());

    recorder.set_cause(Some("a1".into())).await;
    tx.send(event(
        "network.beforeRequestSent",
        json!({"context": "c", "request": request("r1", "http://x/"), "redirectCount": 1, "timestamp": 1}),
    ))
    .unwrap();
    tx.send(event(
        "network.responseCompleted",
        json!({"context": "c", "request": request("r1", "http://x/"), "redirectCount": 1,
               "response": {"url": "http://x/", "status": 200, "mimeType": "text/html", "fromCache": true}}),
    ))
    .unwrap();
    tx.send(event(
        "network.fetchError",
        json!({"context": "c", "request": request("r2", "http://y/"), "redirectCount": 0,
               "errorText": "net::ERR_CONNECTION_REFUSED"}),
    ))
    .unwrap();
    tx.send(event(
        "log.entryAdded",
        json!({"type": "console", "method": "warn", "level": "warn", "text": "careful",
               "source": {"realm": "r"}, "args": [], "timestamp": 2}),
    ))
    .unwrap();
    tx.send(event("script.message", json!({"channel": "spul.probe"})))
        .unwrap();
    within(recorder.stop()).await.unwrap();

    let a1 = Some("a1".to_owned());
    assert_eq!(
        timeline.events(),
        vec![
            Appended {
                stream: Stream::Network,
                cause: a1.clone(),
                body: json!({"phase": "request", "request": "r1", "redirect_count": 1,
                             "method": "GET", "url": "http://x/"}),
            },
            Appended {
                stream: Stream::Network,
                cause: a1.clone(),
                body: json!({"phase": "response", "request": "r1", "redirect_count": 1,
                             "method": "GET", "url": "http://x/",
                             "status": 200, "mime_type": "text/html", "from_cache": true}),
            },
            Appended {
                stream: Stream::Network,
                cause: a1.clone(),
                body: json!({"phase": "error", "request": "r2", "redirect_count": 0,
                             "method": "GET", "url": "http://y/",
                             "error": "net::ERR_CONNECTION_REFUSED"}),
            },
            Appended {
                stream: Stream::Log,
                cause: a1,
                body: json!({"level": "warn", "text": "careful", "source": "console", "method": "warn"}),
            },
        ]
    );
}

#[tokio::test]
async fn a_favicon_only_the_browser_asked_for_is_not_recorded() {
    let (tx, rx) = broadcast::channel(16);
    let timeline = Arc::new(FakeTimeline::default());
    let recorder = Recorder::start(rx, timeline.clone());

    // Firefox asks for it in its own time: in one run and not in the next.
    let ask = |id: &str, initiator: Value| {
        let mut request = request(id, "http://x/favicon.ico");
        request["destination"] = json!("image");
        request["initiatorType"] = initiator;
        for method in EVENTS.iter().filter(|m| m.starts_with("network.")) {
            let params = json!({"context": "c", "request": request, "navigation": null,
                                "redirectCount": 0, "response": {"status": 404}});
            tx.send(event(method, params)).unwrap();
        }
    };
    ask("browser", Value::Null);
    ask("page", json!("img"));
    within(recorder.stop()).await.unwrap();

    let events = timeline.events();
    let of: Vec<_> = events.iter().map(|e| &e.body["request"]).collect();
    assert_eq!(of, ["page"; 3]);
}

#[tokio::test]
async fn javascript_errors_are_logged_as_errors_without_a_cause() {
    let (tx, rx) = broadcast::channel(16);
    let timeline = Arc::new(FakeTimeline::default());
    let recorder = Recorder::start(rx, timeline.clone());
    tx.send(event(
        "log.entryAdded",
        json!({"type": "javascript", "level": "error", "text": "Uncaught boom",
               "source": {"realm": "r"}, "timestamp": 2}),
    ))
    .unwrap();
    within(recorder.stop()).await.unwrap();
    assert_eq!(
        timeline.events(),
        vec![Appended {
            stream: Stream::Log,
            cause: None,
            body: json!({"level": "error", "text": "Uncaught boom", "source": "javascript"}),
        }]
    );
}

#[tokio::test]
async fn frames_are_stored_as_blobs_and_referenced_by_hash() {
    let (_tx, rx) = broadcast::channel(16);
    let timeline = Arc::new(FakeTimeline::default());
    let recorder = Recorder::start(rx, timeline.clone());
    recorder.set_cause(Some("a2".into())).await;
    let seq = recorder.frame(b"\x89PNG fake").await.unwrap();
    within(recorder.stop()).await.unwrap();
    assert_eq!(seq, 0);
    assert_eq!(
        timeline.blobs.lock().unwrap().clone(),
        vec![b"\x89PNG fake".to_vec()]
    );
    assert_eq!(
        timeline.events(),
        vec![Appended {
            stream: Stream::Frame,
            cause: Some("a2".into()),
            body: json!({"blob": format!("sha256:{:064x}", 1), "media_type": "image/png"}),
        }]
    );
}

#[tokio::test]
async fn stop_reports_the_first_failure_to_write() {
    let (tx, rx) = broadcast::channel(16);
    let timeline = Arc::new(FakeTimeline::default());
    *timeline.fail_with.lock().unwrap() = Some("disk full".into());
    let recorder = Recorder::start(rx, timeline.clone());
    tx.send(event(
        "log.entryAdded",
        json!({"type": "console", "level": "info", "text": "x", "source": {"realm": "r"}}),
    ))
    .unwrap();
    assert_eq!(
        within(recorder.stop()).await,
        Err(ToolError::Internal("disk full".into()))
    );
}

#[tokio::test]
async fn a_real_page_load_records_its_network_and_console_output() {
    let Some(browser) = launch().await else {
        return;
    };
    let timeline = Arc::new(FakeTimeline::default());
    let recorder = Recorder::start(browser.bidi().events(), timeline.clone());
    let (bidi, context) = (browser.bidi(), browser.context());
    let tree = bidi.command("browsingContext.getTree", json!({"root": context}));
    let tree = within(tree).await.unwrap();
    let user_context = tree["contexts"][0]["userContext"].as_str().unwrap();
    within(record::subscribe(bidi, user_context)).await.unwrap();
    let url = serve("<script>console.info('hello from the page')</script>").await;
    within(browser.navigate(&url)).await.unwrap();
    // The navigation's own reply can arrive before its events, so capture
    // a frame through the same connection to put a marker after them.
    let png = within(browser.capture_frame()).await.unwrap();
    within(recorder.frame(&png)).await.unwrap();
    // Network events and command replies travel separately inside the
    // browser, so wait (bounded) for the page's events rather than assume
    // they came before the screenshot's reply.
    within(async {
        while !timeline.events().iter().any(|e| {
            e.stream == Stream::Network && e.body["phase"] == "response" && e.body["status"] == 200
        }) || !timeline.events().iter().any(|e| e.stream == Stream::Log)
        {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await;
    within(recorder.stop()).await.unwrap();

    let events = timeline.events();
    let bodies = |stream| {
        events
            .iter()
            .filter(|e| e.stream == stream)
            .map(|e| e.body.clone())
            .collect::<Vec<_>>()
    };
    let network = bodies(Stream::Network);
    assert!(
        network
            .iter()
            .any(|b| b["phase"] == "request" && b["url"] == url.as_str()),
        "{network:?}"
    );
    assert!(
        network
            .iter()
            .any(|b| b["phase"] == "response" && b["status"] == 200),
        "{network:?}"
    );
    assert_eq!(
        bodies(Stream::Log),
        vec![
            json!({"level": "info", "text": "hello from the page", "source": "console", "method": "info"})
        ]
    );
    assert_eq!(bodies(Stream::Frame).len(), 1);
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn a_new_cause_applies_only_to_events_received_after_it() {
    let (tx, rx) = broadcast::channel(16);
    let timeline = Arc::new(FakeTimeline::default());
    let recorder = Recorder::start(rx, timeline.clone());
    let log = |text: &str| {
        event(
            "log.entryAdded",
            json!({"type": "javascript", "level": "error", "text": text, "source": {"realm": "r"}}),
        )
    };
    tx.send(log("before")).unwrap();
    recorder.set_cause(Some("a2".into())).await;
    tx.send(log("after")).unwrap();
    within(recorder.stop()).await.unwrap();
    let causes: Vec<_> = timeline
        .events()
        .into_iter()
        .map(|e| (e.body["text"].clone(), e.cause))
        .collect();
    assert_eq!(
        causes,
        vec![(json!("before"), None), (json!("after"), Some("a2".into()))]
    );
}

#[tokio::test]
async fn a_frame_comes_after_the_events_received_before_it() {
    let (tx, rx) = broadcast::channel(16);
    let timeline = Arc::new(FakeTimeline::default());
    let recorder = Recorder::start(rx, timeline.clone());
    for i in 0..10 {
        tx.send(event(
            "log.entryAdded",
            json!({"type": "javascript", "level": "error", "text": i.to_string(), "source": {"realm": "r"}}),
        ))
        .unwrap();
    }
    let seq = within(recorder.frame(b"png")).await.unwrap();
    within(recorder.stop()).await.unwrap();
    assert_eq!(seq, 10);
    assert_eq!(timeline.events().last().unwrap().stream, Stream::Frame);
}
