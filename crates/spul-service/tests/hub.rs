//! The hub service probes connect to, driven by a stand-in probe speaking
//! the contract's messages over a real WebSocket.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use spul_protocol::protocol::WorkKind;
use spul_protocol::services::PeriodicWork;
use spul_protocol::timeline::ClockMode;
use spul_service::{Admits, Hub, HubEvent, Member, SessionClock, TokenKey};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type Probe = WebSocketStream<MaybeTlsStream<TcpStream>>;

const START: f64 = 946684800000.0;
/// The seed of the service `cart` in a world whose seed is 7.
const CART_SEED: u32 = 2_552_722_070;

async fn hub() -> (Hub, tokio::sync::mpsc::UnboundedReceiver<HubEvent>, String) {
    let (hub, events) = Hub::new(TokenKey::from_bytes([9; 32]));
    let (url, listener) = hub.listen("127.0.0.1:0".parse().unwrap()).await.unwrap();
    // The listener stops when its handle is dropped: keep it for the test.
    std::mem::forget(listener);
    let sweep = PeriodicWork {
        name: "sweep".into(),
        every_ms: 60000,
    };
    let cart = Admits {
        periodic: vec![sweep],
        workers: 2,
        dir: Some("/srv/cart".into()),
    };
    let services: BTreeMap<String, Admits> = [
        ("cart".to_string(), cart),
        ("pricing".to_string(), Admits::default()),
    ]
    .into();
    hub.open(
        "s1",
        SessionClock {
            clock: ClockMode::Virtual,
            now_ms: START,
            seed: 7,
        },
        services,
    );
    (hub, events, url)
}

/// The probe knows only which server a command went to.
#[tokio::test]
async fn a_query_to_a_redis_server_names_its_database() {
    let (hub, mut events, url) = hub().await;
    let names = [("127.0.0.1:7001".to_string(), "jobs".to_string())];
    hub.name_databases("s1", names.into());
    let (mut cart, _) = connect(&url, &hub, "cart", 41).await;
    for database in ["127.0.0.1:7001", "shop"] {
        let body = json!({ "kind": "query", "database": database, "statement": "GET a", "rows": 0, "duration_ms": 1.0 });
        let origin = json!({ "process": "service:cart" });
        send(
            &mut cart,
            json!({ "type": "record", "origin": origin, "body": body }),
        )
        .await;
    }
    let mut named = Vec::new();
    while named.len() < 2 {
        if let HubEvent::Record { body, .. } = events.recv().await.unwrap() {
            named.push(serde_json::to_value(&body).unwrap()["database"].clone());
        }
    }
    assert_eq!(named, ["jobs", "shop"]);
}

/// It gives the path of a SQLite database's file.
#[tokio::test]
async fn a_query_to_a_file_names_its_database_or_where_it_is_in_the_service() {
    let (hub, mut events, url) = hub().await;
    let names = [("/tmp/a/shop.sqlite3".to_string(), "shop".to_string())];
    hub.name_databases("s1", names.into());
    let (mut cart, _) = connect(&url, &hub, "cart", 41).await;
    let called = [
        ("/tmp/a/shop.sqlite3", "shop"),
        ("/tmp/a/shop.sqlite3.jobs", "shop.sqlite3.jobs"),
        ("/srv/cart/storage/queue.db", "storage/queue.db"),
        ("/srv/carts/queue.db", "/srv/carts/queue.db"),
        (":memory:", ":memory:"),
    ];
    for (database, _) in called {
        let body = json!({ "kind": "query", "database": database, "statement": "SELECT 1", "rows": 1, "duration_ms": 1.0 });
        let origin = json!({ "process": "service:cart" });
        send(
            &mut cart,
            json!({ "type": "record", "origin": origin, "body": body }),
        )
        .await;
    }
    for (_, name) in called {
        let database = loop {
            if let HubEvent::Record { body, .. } = events.recv().await.unwrap() {
                break serde_json::to_value(&body).unwrap()["database"].clone();
            }
        };
        assert_eq!(database, name);
    }
}

async fn send(probe: &mut Probe, message: Value) {
    probe
        .send(Message::Text(message.to_string().into()))
        .await
        .unwrap();
}

/// The next text message, or `None` once the hub closes the connection;
/// with the close reason, if any.
async fn next(probe: &mut Probe) -> Result<Value, String> {
    loop {
        match probe.next().await {
            Some(Ok(Message::Text(t))) => return Ok(serde_json::from_str(&t).unwrap()),
            Some(Ok(Message::Close(frame))) => {
                return Err(frame.map(|f| f.reason.to_string()).unwrap_or_default())
            }
            Some(Ok(_)) => continue,
            Some(Err(e)) => return Err(e.to_string()),
            None => return Err("closed".into()),
        }
    }
}

fn hello(service: &str, pid: u64, token: &str) -> Value {
    json!({ "type": "hello", "protocol": 1, "service": service, "runtime_version": "node 22.0.0",
            "pid": pid, "token": token, "probe": "test 1" })
}

async fn connect(url: &str, hub: &Hub, service: &str, pid: u64) -> (Probe, Value) {
    connect_as(url, hub, Member::start(service), pid).await
}

async fn connect_as(url: &str, hub: &Hub, member: Member, pid: u64) -> (Probe, Value) {
    let (mut probe, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let token = hub.key().sign("s1", &member);
    send(&mut probe, hello(&member.service, pid, &token)).await;
    let welcome = next(&mut probe).await.expect("welcome");
    (probe, welcome)
}

/// Waits until `check` holds, woken by the hub's changes.
async fn until(hub: &Hub, check: impl Fn() -> bool) {
    let mut changes = hub.changes();
    while !check() {
        changes.changed().await.unwrap();
    }
}

#[tokio::test]
async fn a_probe_with_its_token_is_welcomed_with_the_session_s_clock_and_its_periodic_work() {
    let (hub, mut events, url) = hub().await;
    let (_probe, welcome) = connect(&url, &hub, "cart", 41).await;
    assert_eq!(
        welcome,
        json!({ "type": "welcome", "session": "s1", "clock": "virtual", "now_ms": START, "seed": CART_SEED,
                "periodic": [{ "name": "sweep", "every_ms": 60000 }] })
    );
    assert_eq!(
        events.recv().await.unwrap(),
        HubEvent::Connected {
            session: "s1".into(),
            service: "cart".into(),
            pid: 41
        }
    );
    assert_eq!(
        hub.connected("s1").into_iter().collect::<Vec<_>>(),
        [Member::start("cart")]
    );
}

#[tokio::test]
async fn a_wrong_token_or_another_service_s_token_is_refused() {
    let (hub, _events, url) = hub().await;
    for (service, token) in [
        ("cart", "nope".to_string()),
        ("cart", hub.key().sign("s1", &Member::start("pricing"))),
        ("cart", hub.key().sign("s2", &Member::start("cart"))),
        ("billing", hub.key().sign("s1", &Member::start("billing"))),
    ] {
        let (mut probe, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
        send(&mut probe, hello(service, 1, &token)).await;
        let refused = next(&mut probe).await.unwrap_err();
        assert!(refused.contains("token"), "{service}/{token}: {refused}");
    }
    let (_first, _) = connect(&url, &hub, "cart", 7).await;
    let (_worker, welcome) = connect(&url, &hub, "cart", 8).await;
    assert_eq!(
        welcome["type"], "welcome",
        "another process of the same service is admitted"
    );
}

#[tokio::test]
async fn a_workers_probe_is_told_apart_by_its_token() {
    let (hub, _events, url) = hub().await;
    let (start, second) = (Member::start("cart"), Member::worker("cart", 1));
    let (mut worker, welcome) = connect_as(&url, &hub, second.clone(), 8).await;
    assert_eq!(welcome["periodic"][0]["name"], "sweep");
    assert_eq!(hub.connected("s1"), [second.clone()].into());
    let (_web, _) = connect(&url, &hub, "cart", 7).await;
    assert_eq!(hub.connected("s1"), [start, second].into());

    // Its work is its service's.
    let work = json!({ "type": "work", "items": [{ "kind": "job", "id": "mail 1" }], "next_due_ms": null });
    send(&mut worker, work).await;
    until(&hub, || {
        hub.busy("s1")
            .iter()
            .any(|(s, w)| s == "cart" && w.id == "mail 1")
    })
    .await;

    // A worker the service does not have, or that another service has.
    for (service, member) in [
        ("cart", Member::worker("cart", 2)),
        ("pricing", Member::worker("pricing", 0)),
        ("pricing", Member::worker("cart", 0)),
    ] {
        let (mut probe, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
        let token = hub.key().sign("s1", &member);
        send(&mut probe, hello(service, 9, &token)).await;
        let refused = next(&mut probe).await.unwrap_err();
        assert!(refused.contains("token"), "{member}: {refused}");
    }
}

#[tokio::test]
async fn a_protocol_the_hub_does_not_speak_is_refused() {
    let (hub, _events, url) = hub().await;
    let (mut probe, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    let mut h = hello("cart", 1, &hub.key().sign("s1", &Member::start("cart")));
    h["protocol"] = json!(2);
    send(&mut probe, h).await;
    assert!(next(&mut probe).await.unwrap_err().contains("protocol 2"));
}

#[tokio::test]
async fn a_second_hello_is_refused_with_a_reason() {
    let (hub, _events, url) = hub().await;
    let (mut probe, _) = connect(&url, &hub, "cart", 1).await;
    send(
        &mut probe,
        hello("cart", 1, &hub.key().sign("s1", &Member::start("cart"))),
    )
    .await;
    assert!(next(&mut probe).await.unwrap_err().contains("hello"));
}

#[tokio::test]
async fn a_process_is_busy_until_it_first_reports_its_work() {
    let (hub, _events, url) = hub().await;
    let (mut probe, _) = connect(&url, &hub, "cart", 1).await;
    assert!(!hub.idle("s1"));
    assert_eq!(hub.busy("s1").len(), 1);
    send(
        &mut probe,
        json!({ "type": "work", "items": [], "next_due_ms": null }),
    )
    .await;
    until(&hub, || hub.idle("s1")).await;
    assert!(hub.busy("s1").is_empty());
}

#[tokio::test]
async fn a_refused_advance_leaves_the_clock_where_it_was() {
    let (hub, _events, url) = hub().await;
    let (probe, _) = connect(&url, &hub, "cart", 1).await;
    answer_advances(
        probe,
        |c| json!({ "type": "reply", "id": c["id"], "error": "no" }),
    );
    assert!(hub.advance("s1", START + 5.0).await.is_err());
    let (_late, welcome) = connect(&url, &hub, "pricing", 2).await;
    assert_eq!(welcome["now_ms"], json!(START));
}

#[tokio::test]
async fn probes_that_do_not_answer_share_one_deadline() {
    let (hub, _events, url) = hub().await;
    hub.set_reply_timeout(std::time::Duration::from_millis(300));
    let mut silent = Vec::new();
    for pid in 1..=3 {
        silent.push(connect(&url, &hub, "cart", pid).await.0);
    }
    let started = std::time::Instant::now();
    let e = hub.advance("s1", START + 1.0).await.unwrap_err();
    assert!(format!("{e:?}").contains("did not move its clock"), "{e:?}");
    assert!(
        started.elapsed() < std::time::Duration::from_millis(800),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn the_listener_stops_when_its_handle_is_dropped() {
    let (hub, _events) = Hub::new(TokenKey::from_bytes([1; 32]));
    let (url, listener) = hub.listen("127.0.0.1:0".parse().unwrap()).await.unwrap();
    drop(listener);
    tokio::task::yield_now().await;
    assert!(tokio_tungstenite::connect_async(&url).await.is_err());
}

#[tokio::test]
async fn a_service_is_busy_while_any_process_has_work_that_is_not_periodic() {
    let (hub, _events, url) = hub().await;
    let (mut a, _) = connect(&url, &hub, "cart", 1).await;
    let (mut b, _) = connect(&url, &hub, "cart", 2).await;
    send(&mut a, json!({ "type": "work", "items": [{ "kind": "other", "id": "sweep", "periodic": true }], "next_due_ms": null })).await;
    send(&mut b, json!({ "type": "work", "items": [{ "kind": "request", "id": "GET /cart" }], "next_due_ms": START + 500.0 })).await;
    until(&hub, || hub.next_due("s1") == Some(START + 500.0)).await;
    let busy = hub.busy("s1");
    assert_eq!(busy.len(), 1);
    assert_eq!(busy[0].0, "cart");
    assert_eq!(busy[0].1.id, "GET /cart");
    send(
        &mut b,
        json!({ "type": "work", "items": [], "next_due_ms": null }),
    )
    .await;
    until(&hub, || hub.busy("s1").is_empty()).await;
    assert_eq!(hub.next_due("s1"), None);
}

#[tokio::test]
async fn a_process_that_goes_away_takes_its_work_with_it() {
    let (hub, mut events, url) = hub().await;
    let (mut a, _) = connect(&url, &hub, "pricing", 3).await;
    send(&mut a, json!({ "type": "work", "items": [{ "kind": "request", "id": "GET /price" }], "next_due_ms": null })).await;
    until(&hub, || !hub.busy("s1").is_empty()).await;
    a.close(None).await.unwrap();
    until(&hub, || hub.busy("s1").is_empty()).await;
    let gone = HubEvent::Disconnected {
        session: "s1".into(),
        service: "pricing".into(),
        pid: 3,
    };
    while events.recv().await.unwrap() != gone {}
}

#[tokio::test]
async fn records_escapes_and_logs_are_passed_on_and_records_for_another_process_dropped() {
    let (hub, mut events, url) = hub().await;
    let (mut probe, _) = connect(&url, &hub, "cart", 5).await;
    let _connected = events.recv().await.unwrap();
    send(
        &mut probe,
        json!({ "type": "record", "origin": { "process": "service:pricing" },
        "body": { "kind": "request", "phase": "received", "method": "GET", "path": "/" } }),
    )
    .await;
    send(&mut probe, json!({ "type": "record", "origin": { "process": "service:cart", "trace_id": "a21624277586e6a45bcb144877366f07" },
        "body": { "kind": "request", "phase": "received", "method": "GET", "path": "/cart" } })).await;
    send(
        &mut probe,
        json!({ "type": "escaped", "api": "worker_threads.Worker" }),
    )
    .await;
    send(
        &mut probe,
        json!({ "type": "blocked", "host": "smtp.mail.test", "port": 587 }),
    )
    .await;
    send(
        &mut probe,
        json!({ "type": "log", "level": "info", "text": "hi" }),
    )
    .await;
    let HubEvent::Record {
        service, origin, ..
    } = events.recv().await.unwrap()
    else {
        panic!("a record")
    };
    assert_eq!(
        (service.as_str(), origin.process.as_str()),
        ("cart", "service:cart")
    );
    assert!(
        matches!(events.recv().await.unwrap(), HubEvent::Escaped { api, .. } if api == "worker_threads.Worker")
    );
    assert!(matches!(
        events.recv().await.unwrap(),
        HubEvent::Blocked { service, host, port: 587, .. }
            if service == "cart" && host == "smtp.mail.test"
    ));
    assert!(matches!(events.recv().await.unwrap(), HubEvent::Log { text, .. } if text == "hi"));
}

/// A stand-in probe that answers each clock.advance with `answer`.
fn answer_advances(mut probe: Probe, answer: impl Fn(&Value) -> Value + Send + 'static) {
    tokio::spawn(async move {
        while let Ok(command) = next(&mut probe).await {
            if command["type"] == "clock.advance" {
                let reply = answer(&command);
                send(&mut probe, reply).await;
            }
        }
    });
}

#[tokio::test]
async fn advance_moves_every_process_s_clock_together() {
    let (hub, _events, url) = hub().await;
    for (service, pid) in [("cart", 1), ("cart", 2), ("pricing", 3)] {
        let (probe, _) = connect(&url, &hub, service, pid).await;
        answer_advances(probe, |c| {
            json!({ "type": "reply", "id": c["id"],
                    "result": { "now_ms": c["to_ms"], "fired": 1, "pending": 0, "next_due_ms": null } })
        });
    }
    let moved = hub.advance("s1", START + 1000.0).await.unwrap();
    assert_eq!(moved.len(), 3);
    assert!(moved
        .iter()
        .all(|(_, _, c)| c.now_ms == START + 1000.0 && c.fired == 1));
    let (_late, welcome) = connect(&url, &hub, "pricing", 4).await;
    assert_eq!(
        welcome["now_ms"],
        json!(START + 1000.0),
        "a process that joins later starts where the clock is"
    );
}

#[tokio::test]
async fn a_probe_that_refuses_to_advance_is_a_tool_error() {
    let (hub, _events, url) = hub().await;
    let (probe, _) = connect(&url, &hub, "cart", 1).await;
    answer_advances(
        probe,
        |c| json!({ "type": "reply", "id": c["id"], "error": "to_ms is before the clock" }),
    );
    let e = hub.advance("s1", START - 1.0).await.unwrap_err();
    assert!(format!("{e:?}").contains("before the clock"), "{e:?}");
}

#[tokio::test]
async fn closing_a_session_disconnects_its_probes() {
    let (hub, _events, url) = hub().await;
    let (mut probe, _) = connect(&url, &hub, "cart", 1).await;
    hub.close("s1");
    assert!(next(&mut probe)
        .await
        .unwrap_err()
        .contains("session ended"));
    assert!(hub.advance("s1", START).await.is_err());
}

#[tokio::test]
async fn a_later_hello_from_the_same_process_replaces_its_connection() {
    // A launcher loaded the probe, then exec'd the service, which keeps
    // its pid: the service's own probe says hello again.
    let (hub, mut events, url) = hub().await;
    let (mut launcher, _) = connect(&url, &hub, "cart", 7).await;
    assert!(matches!(
        events.recv().await.unwrap(),
        HubEvent::Connected { pid: 7, .. }
    ));
    send(&mut launcher, json!({ "type": "work", "items": [{ "kind": "other", "id": "launching" }], "next_due_ms": null })).await;
    until(&hub, || !hub.idle("s1")).await;
    let (mut service, welcome) = connect(&url, &hub, "cart", 7).await;
    assert_eq!(welcome["type"], "welcome");
    assert!(
        next(&mut launcher).await.is_err(),
        "the earlier connection is closed"
    );
    assert!(
        matches!(
            events.recv().await.unwrap(),
            HubEvent::Connected { pid: 7, .. }
        ),
        "the replaced connection's end is not a disconnect"
    );
    // Until the new connection reports its work, the process is busy; the
    // launcher's work is gone with it.
    send(
        &mut service,
        json!({ "type": "work", "items": [], "next_due_ms": null }),
    )
    .await;
    until(&hub, || hub.idle("s1")).await;
    assert_eq!(
        hub.connected("s1").into_iter().collect::<Vec<_>>(),
        [Member::start("cart")]
    );
    drop(service);
    assert!(matches!(
        events.recv().await.unwrap(),
        HubEvent::Disconnected { pid: 7, .. }
    ));
}

#[tokio::test]
async fn an_advance_waiting_on_a_connection_that_is_replaced_is_a_tool_error() {
    let (hub, _events, url) = hub().await;
    let (mut launcher, _) = connect(&url, &hub, "cart", 7).await;
    let advancing = {
        let hub = hub.clone();
        tokio::spawn(async move { hub.advance("s1", START + 1000.0).await })
    };
    // The launcher has the command but execs before it answers.
    let command = next(&mut launcher).await.unwrap();
    assert_eq!(command["type"], "clock.advance");
    let (_service, welcome) = connect(&url, &hub, "cart", 7).await;
    assert_eq!(
        welcome["now_ms"], START,
        "the session's clock has not moved"
    );
    let result = advancing.await.unwrap();
    assert!(
        result
            .as_ref()
            .is_err_and(|e| e.to_string().contains("replaced")),
        "{result:?}"
    );
}

#[tokio::test]
async fn now_answers_after_every_work_report_sent_before_it() {
    let (hub, _events, url) = hub().await;
    let (mut probe, _) = connect(&url, &hub, "cart", 1).await;
    tokio::spawn(async move {
        let ask = next(&mut probe).await.unwrap();
        assert_eq!(ask["type"], "clock.now");
        // The probe flushes its work before it replies.
        send(
            &mut probe,
            json!({"type": "work", "items": [{"kind": "job", "id": "7"}], "next_due_ms": null}),
        )
        .await;
        let state = json!({"now_ms": START, "fired": 0, "pending": 2, "next_due_ms": START + 5.0});
        send(
            &mut probe,
            json!({"type": "reply", "id": ask["id"], "result": state}),
        )
        .await;
        std::future::pending::<()>().await;
    });
    let states = hub.now("s1").await.unwrap();
    assert_eq!(states.len(), 1);
    assert_eq!((states[0].0.as_str(), states[0].1), ("cart", 1));
    assert_eq!(states[0].2.pending, 2);
    assert_eq!(hub.busy("s1")[0].1.id, "7");
}

#[tokio::test]
async fn caught_up_waits_for_the_processes_of_that_service_alone() {
    let (hub, _events, url) = hub().await;
    let (mut cart, _) = connect(&url, &hub, "cart", 1).await;
    // Never answers, so waiting for it would take the hub's whole deadline.
    let (_pricing, _) = connect(&url, &hub, "pricing", 2).await;
    tokio::spawn(async move {
        let ask = next(&mut cart).await.unwrap();
        assert_eq!(ask["type"], "clock.now");
        send(
            &mut cart,
            json!({"type": "work", "items": [{"kind": "job", "id": "7"}], "next_due_ms": null}),
        )
        .await;
        let state = json!({"now_ms": START, "fired": 0, "pending": 0, "next_due_ms": null});
        send(
            &mut cart,
            json!({"type": "reply", "id": ask["id"], "result": state}),
        )
        .await;
        std::future::pending::<()>().await;
    });
    hub.caught_up("s1", "cart").await.unwrap();
    let busy = hub.busy("s1");
    let cart: Vec<_> = busy.iter().filter(|(s, _)| s == "cart").collect();
    assert_eq!(cart.len(), 1);
    assert_eq!(cart[0].1.id, "7");
}

fn job_work(ids: &[&str], queued: bool) -> Value {
    let item = |id: &&str| match queued {
        true => {
            json!({"kind": "job", "id": format!("mail {id}"), "detail": "receipt", "queued": true})
        }
        false => json!({"kind": "job", "id": format!("mail {id}"), "detail": "receipt"}),
    };
    let items: Vec<_> = ids.iter().map(item).collect();
    json!({"type": "work", "items": items, "next_due_ms": null})
}

fn job_step(service: &str, phase: &str, id: &str) -> Value {
    let mut body =
        json!({"kind": "job", "phase": phase, "queue": "mail", "job": "receipt", "id": id});
    if phase == "failed" {
        body["error"] = json!("boom");
    }
    json!({"type": "record", "origin": {"process": format!("service:{service}")}, "body": body})
}

/// The jobs the hub counts as work, once it has all `probes` sent.
async fn jobs(
    hub: &Hub,
    events: &mut tokio::sync::mpsc::UnboundedReceiver<HubEvent>,
    probes: &mut [&mut Probe],
) -> Vec<String> {
    for probe in probes.iter_mut() {
        send(
            probe,
            json!({"type": "log", "level": "info", "text": "sent"}),
        )
        .await;
    }
    let mut left = probes.len();
    while left > 0 {
        if matches!(events.recv().await.unwrap(), HubEvent::Log { .. }) {
            left -= 1;
        }
    }
    let busy = hub.busy("s1").into_iter();
    busy.filter(|(_, w)| w.kind == WorkKind::Job)
        .map(|(_, w)| w.id)
        .collect()
}

#[tokio::test]
async fn a_job_queued_in_one_process_is_work_until_another_starts_it() {
    let (hub, mut events, url) = hub().await;
    let (mut web, _) = connect(&url, &hub, "cart", 1).await;
    let (mut worker, _) = connect_as(&url, &hub, Member::worker("cart", 0), 2).await;
    send(&mut worker, job_work(&[], true)).await;

    // Said to be work before it is recorded.
    send(&mut web, job_work(&["1"], true)).await;
    assert_eq!(
        jobs(&hub, &mut events, &mut [&mut web, &mut worker]).await,
        ["mail 1"]
    );
    send(&mut web, job_step("cart", "queued", "1")).await;
    assert_eq!(jobs(&hub, &mut events, &mut [&mut web]).await, ["mail 1"]);

    // It runs, which its worker's item says, and then it is done, though the
    // process that queued it does not know.
    send(&mut worker, job_work(&["1"], false)).await;
    send(&mut worker, job_step("cart", "started", "1")).await;
    assert_eq!(
        jobs(&hub, &mut events, &mut [&mut worker]).await,
        ["mail 1"]
    );
    send(&mut worker, job_work(&[], false)).await;
    assert!(jobs(&hub, &mut events, &mut [&mut worker]).await.is_empty());

    // Queued again to be tried again, it is work again.
    send(&mut web, job_step("cart", "queued", "1")).await;
    assert_eq!(jobs(&hub, &mut events, &mut [&mut web]).await, ["mail 1"]);
    // Another job, or another service's job of that name, is not it.
    let (mut pricing, _) = connect(&url, &hub, "pricing", 3).await;
    send(&mut pricing, job_work(&[], true)).await;
    send(&mut pricing, job_step("pricing", "started", "1")).await;
    send(&mut worker, job_step("cart", "started", "2")).await;
    assert_eq!(
        jobs(&hub, &mut events, &mut [&mut pricing, &mut worker]).await,
        ["mail 1"]
    );
}

#[tokio::test]
async fn a_job_started_before_its_queueing_is_heard_of_is_no_work() {
    let (hub, mut events, url) = hub().await;
    let (mut web, _) = connect(&url, &hub, "cart", 1).await;
    let (mut worker, _) = connect_as(&url, &hub, Member::worker("cart", 0), 2).await;
    send(&mut worker, job_step("cart", "started", "1")).await;
    send(&mut worker, job_work(&[], false)).await;
    assert!(jobs(&hub, &mut events, &mut [&mut worker]).await.is_empty());
    send(&mut web, job_work(&["1"], true)).await;
    send(&mut web, job_step("cart", "queued", "1")).await;
    assert!(jobs(&hub, &mut events, &mut [&mut web]).await.is_empty());
}

#[tokio::test]
async fn a_job_s_step_wakes_what_waits_for_the_services_to_settle() {
    let (hub, _events, url) = hub().await;
    let (mut web, _) = connect(&url, &hub, "cart", 1).await;
    send(&mut web, job_work(&["1"], true)).await;
    send(&mut web, job_step("cart", "queued", "1")).await;
    until(&hub, || !hub.busy("s1").is_empty()).await;
    let woken = until(&hub, || hub.idle("s1"));
    send(&mut web, job_step("cart", "started", "1")).await;
    tokio::time::timeout(std::time::Duration::from_secs(10), woken)
        .await
        .unwrap();
}

#[tokio::test]
async fn only_a_workers_own_timer_can_start_a_job_later() {
    let (hub, _events, url) = hub().await;
    let (mut web, _) = connect(&url, &hub, "cart", 1).await;
    let due = json!({"type": "work", "items": [], "next_due_ms": START + 5.0});
    send(&mut web, due.clone()).await;
    until(&hub, || hub.next_due("s1").is_some()).await;
    assert!(!hub.worker_has_timer("s1", "cart"));
    let (mut worker, _) = connect_as(&url, &hub, Member::worker("cart", 1), 2).await;
    send(&mut worker, due).await;
    until(&hub, || hub.worker_has_timer("s1", "cart")).await;
    assert!(!hub.worker_has_timer("s1", "pricing"));
}

#[tokio::test]
async fn each_service_and_each_worker_draws_random_numbers_of_its_own() {
    let (hub, _events, url) = hub().await;
    let (_web, web) = connect(&url, &hub, "cart", 1).await;
    let (_first, first) = connect_as(&url, &hub, Member::worker("cart", 0), 2).await;
    let (_second, second) = connect_as(&url, &hub, Member::worker("cart", 1), 3).await;
    let (_pricing, pricing) = connect(&url, &hub, "pricing", 5).await;
    // With one seed for two of them, both would make the same ids, and a row
    // of one refuse the other's.
    let seeds: BTreeSet<_> = [&web, &first, &second, &pricing]
        .map(|welcome| welcome["seed"].as_u64().unwrap())
        .into();
    assert_eq!(seeds.len(), 4, "{seeds:?}");
    // The same in each build of Spul and on each machine: a tape holds ids
    // made from it.
    assert_eq!(web["seed"], CART_SEED);
    // The same in each run.
    let (_again, again) = connect_as(&url, &hub, Member::worker("cart", 0), 4).await;
    assert_eq!(again["seed"], first["seed"]);
}

#[tokio::test]
async fn a_waiting_job_outlives_the_process_that_queued_it() {
    let (hub, mut events, url) = hub().await;
    let (mut worker, _) = connect_as(&url, &hub, Member::worker("cart", 0), 1).await;
    send(&mut worker, job_work(&[], true)).await;
    // A child of the web process, as gunicorn makes and replaces, queues one
    // job that starts before it goes and one that does not.
    let (mut child, _) = connect(&url, &hub, "cart", 2).await;
    send(&mut child, job_work(&["1", "2"], true)).await;
    send(&mut child, job_step("cart", "queued", "1")).await;
    send(&mut child, job_step("cart", "queued", "2")).await;
    send(&mut worker, job_step("cart", "started", "1")).await;
    jobs(&hub, &mut events, &mut [&mut child, &mut worker]).await;
    child.close(None).await.unwrap();
    while !matches!(
        events.recv().await.unwrap(),
        HubEvent::Disconnected { pid: 2, .. }
    ) {}
    assert_eq!(
        jobs(&hub, &mut events, &mut [&mut worker]).await,
        ["mail 2"]
    );
    send(&mut worker, job_step("cart", "started", "2")).await;
    assert!(jobs(&hub, &mut events, &mut [&mut worker]).await.is_empty());

    // Without workers, a queue may live in the process and go with it.
    let (mut pricing, _) = connect(&url, &hub, "pricing", 3).await;
    send(&mut pricing, job_work(&["1"], true)).await;
    jobs(&hub, &mut events, &mut [&mut pricing]).await;
    pricing.close(None).await.unwrap();
    until(&hub, || hub.idle("s1")).await;
}

#[tokio::test]
async fn a_job_run_again_unqueued_does_not_hide_that_it_is_queued_later() {
    let (hub, mut events, url) = hub().await;
    let (mut web, _) = connect(&url, &hub, "cart", 1).await;
    let (mut worker, _) = connect_as(&url, &hub, Member::worker("cart", 0), 2).await;
    send(&mut worker, job_work(&[], true)).await;
    // A nightly job the scheduler starts three times and nobody queues.
    for _ in 0..3 {
        send(&mut worker, job_step("cart", "started", "1")).await;
    }
    jobs(&hub, &mut events, &mut [&mut worker]).await;
    send(&mut web, job_work(&["1"], true)).await;
    // The first may be the queueing of the last start, heard of late.
    send(&mut web, job_step("cart", "queued", "1")).await;
    send(&mut web, job_step("cart", "queued", "1")).await;
    assert_eq!(jobs(&hub, &mut events, &mut [&mut web]).await, ["mail 1"]);
}

/// A job queued to run ten minutes after the start.
fn queued_for_later(id: &str) -> Value {
    let mut record = job_step("cart", "queued", id);
    record["body"]["due_ms"] = json!(START + 600_000.0);
    record
}

/// Moves the clock to `to_ms`, each of `probes` answering at once.
async fn advance(hub: &Hub, to_ms: f64, probes: &mut [&mut Probe]) {
    let answers = async {
        for probe in probes.iter_mut() {
            let asked = next(probe).await.unwrap();
            let state = json!({"now_ms": to_ms, "fired": 0, "pending": 0, "next_due_ms": null});
            let reply = json!({"type": "reply", "id": asked["id"], "result": state});
            send(probe, reply).await;
        }
    };
    let (moved, ()) = tokio::join!(hub.advance("s1", to_ms), answers);
    moved.unwrap();
}

#[tokio::test]
async fn a_job_to_be_tried_again_later_is_no_work_until_it_is_due() {
    let (hub, mut events, url) = hub().await;
    let (mut web, _) = connect(&url, &hub, "cart", 1).await;
    let (mut worker, _) = connect_as(&url, &hub, Member::worker("cart", 0), 2).await;
    send(&mut worker, job_work(&[], true)).await;
    send(&mut web, job_work(&["1"], true)).await;
    send(&mut web, job_step("cart", "queued", "1")).await;
    send(&mut worker, job_step("cart", "started", "1")).await;
    // It fails, and is queued again for later, while the web process still
    // lists it.
    send(&mut worker, job_step("cart", "failed", "1")).await;
    send(&mut worker, queued_for_later("1")).await;
    let all = &mut [&mut web, &mut worker];
    assert!(jobs(&hub, &mut events, all).await.is_empty());
    assert_eq!(hub.next_due("s1"), Some(START + 600_000.0));
    assert_eq!(hub.jobs_for_later("s1"), 1);
    advance(&hub, START + 599_999.0, &mut [&mut web, &mut worker]).await;
    assert!(hub.idle("s1"));

    // Due, it waits like any other, once, though the worker lists nothing.
    advance(&hub, START + 600_000.0, &mut [&mut web, &mut worker]).await;
    let all = &mut [&mut web, &mut worker];
    assert_eq!(jobs(&hub, &mut events, all).await, ["mail 1"]);
    assert_eq!(hub.next_due("s1"), None);
    send(&mut worker, job_step("cart", "started", "1")).await;
    assert!(jobs(&hub, &mut events, &mut [&mut worker]).await.is_empty());
}

#[tokio::test]
async fn a_job_for_later_may_start_as_the_clock_gets_there() {
    let (hub, mut events, url) = hub().await;
    let (mut worker, _) = connect_as(&url, &hub, Member::worker("cart", 0), 2).await;
    send(&mut worker, job_work(&[], true)).await;
    send(&mut worker, queued_for_later("1")).await;
    // Its database is at the new time before its clock is.
    send(&mut worker, job_step("cart", "started", "1")).await;
    jobs(&hub, &mut events, &mut [&mut worker]).await;
    assert_eq!(hub.next_due("s1"), None);
    advance(&hub, START + 600_000.0, &mut [&mut worker]).await;
    assert!(hub.idle("s1"));

    // A service with no workers says itself what it has to run.
    let (mut pricing, _) = connect(&url, &hub, "pricing", 3).await;
    send(&mut pricing, job_work(&[], true)).await;
    let mut record = queued_for_later("2");
    record["origin"]["process"] = json!("service:pricing");
    record["body"]["due_ms"] = json!(START + 600_001.0);
    send(&mut pricing, record).await;
    jobs(&hub, &mut events, &mut [&mut pricing]).await;
    assert_eq!(hub.next_due("s1"), Some(START + 600_001.0));
    advance(&hub, START + 700_000.0, &mut [&mut worker, &mut pricing]).await;
    assert!(hub.idle("s1"));
}

#[tokio::test]
async fn a_cancelled_job_is_waited_for_no_more() {
    let (hub, mut events, url) = hub().await;
    let (mut web, _) = connect(&url, &hub, "cart", 1).await;
    let (mut other, _) = connect(&url, &hub, "cart", 2).await;
    let (mut worker, _) = connect_as(&url, &hub, Member::worker("cart", 0), 3).await;
    send(&mut other, job_work(&[], true)).await;
    send(&mut worker, job_work(&[], true)).await;
    // One due, which its queuer goes on listing, and one for later.
    send(&mut web, job_work(&["1"], true)).await;
    send(&mut web, job_step("cart", "queued", "1")).await;
    send(&mut web, queued_for_later("2")).await;
    assert_eq!(jobs(&hub, &mut events, &mut [&mut web]).await, ["mail 1"]);
    send(&mut other, job_step("cart", "cancelled", "1")).await;
    send(&mut other, job_step("cart", "cancelled", "2")).await;
    assert!(jobs(&hub, &mut events, &mut [&mut other]).await.is_empty());
    assert_eq!(hub.next_due("s1"), None);

    // Queued twice and cancelled once, it still waits.
    send(&mut web, queued_for_later("3")).await;
    send(&mut web, queued_for_later("3")).await;
    send(&mut web, job_step("cart", "cancelled", "3")).await;
    jobs(&hub, &mut events, &mut [&mut web]).await;
    assert_eq!(hub.next_due("s1"), Some(START + 600_000.0));
}

#[tokio::test]
async fn a_job_is_recorded_queued_before_the_worker_that_was_quicker_started_it() {
    let (hub, mut events, url) = hub().await;
    let (mut web, _) = connect(&url, &hub, "cart", 1).await;
    let (mut worker, _) = connect_as(&url, &hub, Member::worker("cart", 0), 2).await;
    send(&mut worker, job_work(&[], true)).await;
    // The job is on its queue: a moment later the web process says so.
    send(&mut web, job_work(&["1"], true)).await;
    assert_eq!(jobs(&hub, &mut events, &mut [&mut web]).await, ["mail 1"]);
    send(&mut worker, job_step("cart", "started", "1")).await;
    send(&mut worker, job_step("cart", "finished", "1")).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    send(&mut web, job_step("cart", "queued", "1")).await;
    let mut phases = Vec::new();
    while phases.len() < 3 {
        if let HubEvent::Record { body, .. } = events.recv().await.unwrap() {
            phases.push(serde_json::to_value(body).unwrap()["phase"].clone());
        }
    }
    assert_eq!(phases, ["queued", "started", "finished"]);

    // A web process that goes on listing it holds up no later start, and one
    // that never says it queued a job holds its start up only for a while.
    let asked = std::time::Instant::now();
    send(&mut worker, job_step("cart", "started", "1")).await;
    let id = asked_now(&mut web).await;
    answer_now(&mut web, id).await;
    jobs(&hub, &mut events, &mut [&mut worker]).await;
    assert!(asked.elapsed() < Duration::from_millis(500));
    send(&mut web, job_work(&["1", "2"], true)).await;
    jobs(&hub, &mut events, &mut [&mut web]).await;
    send(&mut worker, job_step("cart", "started", "2")).await;
    jobs(&hub, &mut events, &mut [&mut worker]).await;
    assert!(hub.busy("s1").iter().all(|(_, w)| w.id != "mail 2"));
}

/// The id of the hub's next command, which has to be `clock.now`.
async fn asked_now(probe: &mut Probe) -> Value {
    let asked = tokio::time::timeout(Duration::from_secs(5), next(probe)).await;
    let asked = asked.expect("the hub asks").unwrap();
    assert_eq!(asked["type"], "clock.now");
    asked["id"].clone()
}

async fn answer_now(probe: &mut Probe, id: Value) {
    let state = json!({"now_ms": START, "fired": 0, "pending": 0, "next_due_ms": null});
    send(probe, json!({"type": "reply", "id": id, "result": state})).await;
}

/// The jobs' steps, as `<phase> <id>`, once `count` more were recorded.
async fn steps(
    events: &mut tokio::sync::mpsc::UnboundedReceiver<HubEvent>,
    count: usize,
) -> Vec<String> {
    let mut steps = Vec::new();
    while steps.len() < count {
        if let HubEvent::Record { body, .. } = events.recv().await.unwrap() {
            let body = serde_json::to_value(body).unwrap();
            let word = |key: &str| body[key].as_str().unwrap().to_owned();
            steps.push(format!("{} {}", word("phase"), word("id")));
        }
    }
    steps
}

/// Each process has a connection of its own, so what the worker says can be
/// read before what the web process had said earlier.
#[tokio::test]
async fn a_start_that_is_read_before_the_job_is_said_to_wait_is_recorded_after_its_queueing() {
    let (hub, mut events, url) = hub().await;
    let (mut web, _) = connect(&url, &hub, "cart", 1).await;
    let (mut worker, _) = connect_as(&url, &hub, Member::worker("cart", 0), 2).await;
    send(&mut worker, job_step("cart", "started", "1")).await;
    // The hub has read the start, and nothing of the job from this one: what
    // was on its way comes before the answer.
    let id = asked_now(&mut web).await;
    send(&mut web, job_work(&["1"], true)).await;
    answer_now(&mut web, id).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    send(&mut web, job_step("cart", "queued", "1")).await;
    assert_eq!(steps(&mut events, 2).await, ["queued 1", "started 1"]);
}

#[tokio::test]
async fn a_start_that_is_read_before_its_queue_is_said_to_be_given_jobs_waits_too() {
    let (hub, mut events, url) = hub().await;
    let (mut web, _) = connect(&url, &hub, "cart", 1).await;
    let (mut worker, _) = connect_as(&url, &hub, Member::worker("cart", 0), 2).await;
    send(&mut worker, job_step("cart", "started", "1")).await;
    let id = asked_now(&mut web).await;
    send(&mut web, queuing(&["mail"], &[])).await;
    answer_now(&mut web, id).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    send(&mut web, job_step("cart", "queued", "1")).await;
    assert_eq!(steps(&mut events, 2).await, ["queued 1", "started 1"]);
}

/// The answer of each comes behind a start that is itself held back, and so
/// does what the first says of a job that it queues.
#[tokio::test]
async fn two_workers_that_start_jobs_at_once_do_not_wait_for_each_other() {
    let (hub, mut events, url) = hub().await;
    let (mut one, _) = connect_as(&url, &hub, Member::worker("cart", 0), 1).await;
    let (mut two, _) = connect_as(&url, &hub, Member::worker("cart", 1), 2).await;
    let asked = std::time::Instant::now();
    send(&mut one, job_step("cart", "started", "1")).await;
    send(&mut two, job_step("cart", "started", "2")).await;
    // Both starts are held back now.
    let (ask_one, ask_two) = (asked_now(&mut one).await, asked_now(&mut two).await);
    send(&mut one, job_work(&["2"], true)).await;
    send(&mut one, job_step("cart", "queued", "2")).await;
    answer_now(&mut one, ask_one).await;
    answer_now(&mut two, ask_two).await;
    let steps = steps(&mut events, 3).await;
    assert_eq!(steps, ["started 1", "queued 2", "started 2"]);
    assert!(asked.elapsed() < Duration::from_millis(500));
}

/// A process may go on listing a job that it queued after another ran it.
#[tokio::test]
async fn workers_that_still_list_each_other_s_jobs_do_not_hold_up_their_starts() {
    let (hub, mut events, url) = hub().await;
    let (mut one, _) = connect_as(&url, &hub, Member::worker("cart", 0), 1).await;
    let (mut two, _) = connect_as(&url, &hub, Member::worker("cart", 1), 2).await;
    // Holds back both starts for a while, so that what follows them is read
    // before they are taken in.
    let (mut web, _) = connect(&url, &hub, "cart", 3).await;
    send(&mut web, job_work(&["3", "4"], true)).await;
    send(&mut one, job_work(&["2"], true)).await;
    send(&mut one, job_step("cart", "queued", "2")).await;
    send(&mut two, job_work(&["1"], true)).await;
    send(&mut two, job_step("cart", "queued", "1")).await;
    jobs(&hub, &mut events, &mut [&mut one, &mut two, &mut web]).await;
    let asked = std::time::Instant::now();
    for (worker, held, its, listed) in [(&mut one, "3", "1", "2"), (&mut two, "4", "2", "1")] {
        send(worker, job_step("cart", "started", held)).await;
        send(worker, job_step("cart", "started", its)).await;
        send(
            worker,
            json!({"type": "work", "next_due_ms": START + 9.0, "items": job_work(&[listed], true)["items"]}),
        )
        .await;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    send(&mut web, job_step("cart", "queued", "3")).await;
    send(&mut web, job_step("cart", "queued", "4")).await;
    steps(&mut events, 6).await;
    assert!(asked.elapsed() < Duration::from_millis(600));
}

/// What each says of its own queueing comes behind its start, which is held.
#[tokio::test]
async fn workers_that_queue_jobs_as_they_start_others_do_not_wait_for_each_other() {
    let (hub, mut events, url) = hub().await;
    let (mut one, _) = connect_as(&url, &hub, Member::worker("cart", 0), 1).await;
    let (mut two, _) = connect_as(&url, &hub, Member::worker("cart", 1), 2).await;
    let asked = std::time::Instant::now();
    send(&mut one, job_step("cart", "started", "1")).await;
    send(&mut two, job_step("cart", "started", "2")).await;
    let ids = [asked_now(&mut one).await, asked_now(&mut two).await];
    for ((worker, next), id) in [(&mut one, "3"), (&mut two, "4")].into_iter().zip(ids) {
        send(worker, queuing(&["mail"], &[])).await;
        send(worker, queuing(&["mail"], &[next])).await;
        send(worker, job_step("cart", "queued", next)).await;
        send(worker, job_work(&[], true)).await;
        answer_now(worker, id).await;
    }
    steps(&mut events, 4).await;
    assert!(asked.elapsed() < Duration::from_millis(500));
}

#[tokio::test]
async fn a_process_that_queues_again_while_a_start_is_held_is_waited_for_by_the_next() {
    let (hub, mut events, url) = hub().await;
    let (mut web, _) = connect(&url, &hub, "cart", 1).await;
    let (mut worker, _) = connect_as(&url, &hub, Member::worker("cart", 0), 2).await;
    // Too busy to answer.
    let (_other, _) = connect_as(&url, &hub, Member::worker("cart", 1), 3).await;
    send(&mut web, queuing(&["mail"], &[])).await;
    jobs(&hub, &mut events, &mut [&mut web]).await;
    send(&mut worker, job_step("cart", "started", "8")).await;
    let id = asked_now(&mut web).await;
    answer_now(&mut web, id).await;
    send(&mut web, queuing(&[], &[])).await;
    send(&mut web, queuing(&["mail"], &[])).await;
    assert_eq!(steps(&mut events, 1).await, ["started 8"]);
    send(&mut worker, job_step("cart", "started", "9")).await;
    let id = asked_now(&mut web).await;
    answer_now(&mut web, id).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    send(&mut web, job_step("cart", "queued", "9")).await;
    assert_eq!(steps(&mut events, 2).await, ["queued 9", "started 9"]);
}

#[tokio::test]
async fn a_start_does_not_wait_for_a_process_that_has_gone() {
    let (hub, mut events, url) = hub().await;
    let (mut web, _) = connect(&url, &hub, "cart", 1).await;
    let (mut one, _) = connect_as(&url, &hub, Member::worker("cart", 0), 2).await;
    let (mut two, _) = connect_as(&url, &hub, Member::worker("cart", 1), 3).await;
    send(&mut web, job_work(&["1"], true)).await;
    jobs(&hub, &mut events, &mut [&mut web]).await;
    let asked = std::time::Instant::now();
    // Held back, so that its connection has more to say after it ended.
    send(&mut one, job_step("cart", "started", "1")).await;
    drop(one);
    send(&mut two, job_step("cart", "started", "2")).await;
    let id = asked_now(&mut web).await;
    answer_now(&mut web, id).await;
    assert_eq!(steps(&mut events, 1).await, ["started 2"]);
    assert!(asked.elapsed() < Duration::from_millis(500));
}

#[tokio::test]
async fn a_queueing_that_was_read_behind_a_held_start_comes_before_its_own() {
    let (hub, mut events, url) = hub().await;
    let (mut web, _) = connect(&url, &hub, "cart", 1).await;
    let (mut one, _) = connect_as(&url, &hub, Member::worker("cart", 0), 2).await;
    let (mut two, _) = connect_as(&url, &hub, Member::worker("cart", 1), 3).await;
    send(&mut web, job_work(&["1"], true)).await;
    jobs(&hub, &mut events, &mut [&mut web]).await;
    send(&mut one, job_step("cart", "started", "1")).await;
    send(&mut two, job_step("cart", "started", "2")).await;
    let ids = [asked_now(&mut web).await, asked_now(&mut one).await];
    // Not listed as work first.
    send(&mut one, job_step("cart", "queued", "2")).await;
    for (probe, id) in [&mut web, &mut one].into_iter().zip(ids) {
        answer_now(probe, id).await;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    send(&mut web, job_step("cart", "queued", "1")).await;
    let steps = steps(&mut events, 4).await;
    assert_eq!(steps, ["queued 1", "started 1", "queued 2", "started 2"]);
}

#[tokio::test]
async fn a_start_waits_for_no_other_process_once_its_job_was_queued() {
    let (hub, mut events, url) = hub().await;
    let (mut web, _) = connect(&url, &hub, "cart", 1).await;
    let (mut worker, _) = connect_as(&url, &hub, Member::worker("cart", 0), 2).await;
    // Too busy to answer.
    let (_other, _) = connect_as(&url, &hub, Member::worker("cart", 1), 3).await;
    let asked = std::time::Instant::now();
    send(&mut worker, job_step("cart", "started", "1")).await;
    let id = asked_now(&mut web).await;
    send(&mut web, job_work(&["1"], true)).await;
    send(&mut web, job_step("cart", "queued", "1")).await;
    answer_now(&mut web, id).await;
    assert_eq!(steps(&mut events, 2).await, ["queued 1", "started 1"]);
    assert!(asked.elapsed() < Duration::from_millis(500));
}

#[tokio::test]
async fn a_job_for_later_that_is_queued_to_run_now_is_recorded_so_before_it_starts() {
    let (hub, mut events, url) = hub().await;
    let (mut web, _) = connect(&url, &hub, "cart", 1).await;
    let (mut worker, _) = connect_as(&url, &hub, Member::worker("cart", 0), 2).await;
    send(&mut web, queued_for_later("1")).await;
    jobs(&hub, &mut events, &mut [&mut web]).await;
    send(&mut worker, job_step("cart", "started", "1")).await;
    let id = asked_now(&mut web).await;
    send(&mut web, job_work(&["1"], true)).await;
    send(&mut web, job_step("cart", "cancelled", "1")).await;
    send(&mut web, job_step("cart", "queued", "1")).await;
    answer_now(&mut web, id).await;
    let steps = steps(&mut events, 3).await;
    assert_eq!(steps, ["cancelled 1", "queued 1", "started 1"]);
}

/// The other processes may still be on their way to that time themselves.
#[tokio::test]
async fn a_job_that_starts_as_the_clock_reaches_its_time_asks_nobody() {
    let (hub, mut events, url) = hub().await;
    let (mut web, _) = connect(&url, &hub, "cart", 1).await;
    let (mut worker, _) = connect_as(&url, &hub, Member::worker("cart", 0), 2).await;
    send(&mut web, queued_for_later("1")).await;
    jobs(&hub, &mut events, &mut [&mut web]).await;
    let moving = hub.clone();
    let moving = tokio::spawn(async move { moving.advance("s1", START + 600_000.0).await });
    assert_eq!(next(&mut worker).await.unwrap()["type"], "clock.advance");
    let asked = std::time::Instant::now();
    send(&mut worker, job_step("cart", "started", "1")).await;
    assert_eq!(steps(&mut events, 1).await, ["started 1"]);
    assert!(asked.elapsed() < Duration::from_millis(500));
    moving.abort();
}

#[tokio::test]
async fn a_process_that_does_not_answer_holds_up_one_start_and_no_more() {
    let (hub, mut events, url) = hub().await;
    let (_web, _) = connect(&url, &hub, "cart", 1).await;
    let (mut worker, _) = connect_as(&url, &hub, Member::worker("cart", 0), 2).await;
    let asked = std::time::Instant::now();
    for id in ["1", "2", "3", "4"] {
        send(&mut worker, job_step("cart", "started", id)).await;
    }
    steps(&mut events, 4).await;
    assert!(asked.elapsed() < Duration::from_millis(1900));
}

#[tokio::test]
async fn a_job_queued_again_is_recorded_so_before_a_quick_worker_started_it() {
    let (hub, mut events, url) = hub().await;
    let (mut web, _) = connect(&url, &hub, "cart", 1).await;
    let (mut worker, _) = connect_as(&url, &hub, Member::worker("cart", 0), 2).await;
    send(&mut worker, job_work(&[], true)).await;
    send(&mut web, job_work(&["1"], true)).await;
    send(&mut web, job_step("cart", "queued", "1")).await;
    jobs(&hub, &mut events, &mut [&mut web]).await;
    send(&mut worker, job_step("cart", "started", "1")).await;
    send(&mut worker, job_step("cart", "failed", "1")).await;
    jobs(&hub, &mut events, &mut [&mut worker]).await;
    // The web process, which was not told that it ran, queues it again: it
    // lists both, then the new one alone, and then says that it queued it.
    send(&mut web, job_work(&["1", "1"], true)).await;
    send(&mut web, job_work(&["1"], true)).await;
    jobs(&hub, &mut events, &mut [&mut web]).await;
    send(&mut worker, job_step("cart", "started", "1")).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    send(&mut web, job_step("cart", "queued", "1")).await;
    let mut phases = Vec::new();
    while phases.len() < 2 {
        if let HubEvent::Record { body, .. } = events.recv().await.unwrap() {
            phases.push(serde_json::to_value(body).unwrap()["phase"].clone());
        }
    }
    assert_eq!(phases, ["queued", "started"]);
}

/// The work of a process that is queuing jobs on `queues`, which are to give
/// them their ids, and lists the jobs `ids`.
fn queuing(queues: &[&str], ids: &[&str]) -> Value {
    let mut work = job_work(ids, true);
    for queue in queues {
        let item = json!({"kind": "message", "id": queue, "queued": true});
        work["items"].as_array_mut().unwrap().push(item);
    }
    work
}

#[tokio::test]
async fn a_job_that_its_queue_names_is_recorded_queued_before_a_quick_worker_started_it() {
    let (hub, mut events, url) = hub().await;
    let (mut web, _) = connect(&url, &hub, "cart", 1).await;
    let (mut worker, _) = connect_as(&url, &hub, Member::worker("cart", 0), 2).await;
    send(&mut worker, job_work(&[], true)).await;
    send(&mut web, queuing(&["mail"], &[])).await;
    jobs(&hub, &mut events, &mut [&mut web]).await;
    send(&mut worker, job_step("cart", "started", "1")).await;
    send(&mut worker, job_step("cart", "finished", "1")).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    // It queues another by now, for which this one does not wait.
    send(&mut web, queuing(&["mail"], &["1"])).await;
    send(&mut web, job_step("cart", "queued", "1")).await;
    let mut phases = Vec::new();
    while phases.len() < 3 {
        if let HubEvent::Record { body, .. } = events.recv().await.unwrap() {
            phases.push(serde_json::to_value(body).unwrap()["phase"].clone());
        }
    }
    assert_eq!(phases, ["queued", "started", "finished"]);

    // Nor does a job that has run before, or one on another queue.
    let id = asked_now(&mut web).await;
    answer_now(&mut web, id).await;
    let asked = std::time::Instant::now();
    send(&mut worker, job_step("cart", "started", "1")).await;
    let id = asked_now(&mut web).await;
    answer_now(&mut web, id).await;
    send(&mut web, queuing(&["parcels"], &[])).await;
    jobs(&hub, &mut events, &mut [&mut web]).await;
    send(&mut worker, job_step("cart", "started", "2")).await;
    let id = asked_now(&mut web).await;
    answer_now(&mut web, id).await;
    jobs(&hub, &mut events, &mut [&mut worker]).await;
    assert!(asked.elapsed() < Duration::from_millis(500));
}

#[tokio::test]
async fn a_process_that_never_ends_queuing_holds_up_one_start_and_not_the_next() {
    let (hub, mut events, url) = hub().await;
    let (mut web, _) = connect(&url, &hub, "cart", 1).await;
    let (mut worker, _) = connect_as(&url, &hub, Member::worker("cart", 0), 2).await;
    send(&mut worker, job_work(&[], true)).await;
    send(&mut web, queuing(&["mail"], &[])).await;
    jobs(&hub, &mut events, &mut [&mut web]).await;
    send(&mut worker, job_step("cart", "started", "1")).await;
    jobs(&hub, &mut events, &mut [&mut worker]).await;
    // Its work changes, and it is still at that.
    send(&mut web, queuing(&["mail"], &["9"])).await;
    jobs(&hub, &mut events, &mut [&mut web]).await;
    let asked = std::time::Instant::now();
    send(&mut worker, job_step("cart", "started", "2")).await;
    jobs(&hub, &mut events, &mut [&mut worker]).await;
    assert!(asked.elapsed() < Duration::from_millis(500));

    // Once it ended, the next time counts again.
    send(&mut web, queuing(&[], &[])).await;
    send(&mut web, queuing(&["mail"], &[])).await;
    jobs(&hub, &mut events, &mut [&mut web]).await;
    let asked = std::time::Instant::now();
    send(&mut worker, job_step("cart", "started", "3")).await;
    jobs(&hub, &mut events, &mut [&mut worker]).await;
    assert!(asked.elapsed() >= Duration::from_millis(500));
}

#[tokio::test]
async fn a_job_for_later_that_is_queued_for_now_waits_to_be_recorded_so() {
    let (hub, mut events, url) = hub().await;
    let (mut web, _) = connect(&url, &hub, "cart", 1).await;
    let (mut worker, _) = connect_as(&url, &hub, Member::worker("cart", 0), 2).await;
    send(&mut worker, job_work(&[], true)).await;
    let mut later = job_step("cart", "queued", "1");
    later["body"]["due_ms"] = json!(4_000_000_000_000_f64);
    send(&mut web, later).await;
    send(&mut web, job_work(&["1"], true)).await;
    jobs(&hub, &mut events, &mut [&mut web]).await;
    send(&mut worker, job_step("cart", "started", "1")).await;
    send(&mut worker, job_step("cart", "finished", "1")).await;
    send(&mut worker, job_work(&[], true)).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    send(&mut web, job_step("cart", "cancelled", "1")).await;
    send(&mut web, job_step("cart", "queued", "1")).await;
    let mut phases = Vec::new();
    while phases.len() < 4 {
        if let HubEvent::Record { body, .. } = events.recv().await.unwrap() {
            phases.push(serde_json::to_value(body).unwrap()["phase"].clone());
        }
    }
    assert_eq!(phases, ["cancelled", "queued", "started", "finished"]);
    jobs(&hub, &mut events, &mut [&mut web, &mut worker]).await;
    assert!(hub.idle("s1"));
}

#[tokio::test]
async fn jobs_that_fall_due_together_start_without_waiting_to_be_queued() {
    let (hub, mut events, url) = hub().await;
    let (mut web, _) = connect(&url, &hub, "cart", 1).await;
    let (mut worker, _) = connect_as(&url, &hub, Member::worker("cart", 0), 2).await;
    send(&mut worker, job_work(&[], true)).await;
    send(&mut web, job_work(&[], true)).await;
    for id in ["1", "2", "3"] {
        send(&mut web, queued_for_later(id)).await;
    }
    jobs(&hub, &mut events, &mut [&mut web, &mut worker]).await;
    advance(&hub, START + 600_000.0, &mut [&mut web, &mut worker]).await;
    // The web process lists them now that they are due.
    send(&mut web, job_work(&["1", "2", "3"], true)).await;
    jobs(&hub, &mut events, &mut [&mut web]).await;
    let asked = std::time::Instant::now();
    for id in ["1", "2", "3"] {
        send(&mut worker, job_step("cart", "started", id)).await;
    }
    let left = jobs(&hub, &mut events, &mut [&mut worker]).await;
    assert!(left.is_empty(), "{left:?}");
    assert!(asked.elapsed() < Duration::from_millis(500));
}

#[tokio::test]
async fn a_job_nobody_was_heard_to_queue_is_waited_for_once_it_is_queued_again() {
    let (hub, mut events, url) = hub().await;
    let (mut worker, _) = connect_as(&url, &hub, Member::worker("cart", 0), 1).await;
    // In the database from the start: it fails, and is tried again at once.
    send(&mut worker, job_step("cart", "started", "1")).await;
    send(&mut worker, job_step("cart", "failed", "1")).await;
    send(&mut worker, job_work(&["1"], true)).await;
    send(&mut worker, job_step("cart", "queued", "1")).await;
    assert_eq!(
        jobs(&hub, &mut events, &mut [&mut worker]).await,
        ["mail 1"]
    );
    // Another is moved, by a process that did not queue it.
    send(&mut worker, job_step("cart", "started", "1")).await;
    send(&mut worker, job_step("cart", "cancelled", "2")).await;
    send(&mut worker, job_work(&["2"], true)).await;
    send(&mut worker, job_step("cart", "queued", "2")).await;
    assert_eq!(
        jobs(&hub, &mut events, &mut [&mut worker]).await,
        ["mail 2"]
    );
}
