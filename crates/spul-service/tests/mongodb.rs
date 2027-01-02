//! The MongoDB servers of a slice. Skipped where the machine has no MongoDB,
//! unless `SPUL_REQUIRE_MONGODB` is `1`.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use bson::{doc, spec::BinarySubtype, Binary, Document};
use serde_json::json;
use spul_protocol::{services::Database, tool::ToolResult};
use spul_service::{databases::Databases, engine::Server, mongodb, Mongodb, Recipe};

fn recipe(root: &Path, table: serde_json::Value) -> BTreeMap<String, Recipe> {
    let database: Database = serde_json::from_value(table).unwrap();
    let recipe = Recipe::new("shop", &database, root).unwrap();
    BTreeMap::from([("shop".to_owned(), recipe)])
}

/// One that starts empty.
fn empty() -> BTreeMap<String, Recipe> {
    recipe(Path::new("."), json!({"engine": "mongodb"}))
}

async fn serve_on(databases: &Databases, from: &BTreeMap<String, Recipe>) -> ToolResult<Mongodb> {
    let server = databases.serve(&mongodb::Engine, from).await?;
    Ok(*server.into_any().downcast().expect("a MongoDB server"))
}

/// A server, or `None` where the machine has no MongoDB and need not.
async fn serve(databases: &Databases, from: &BTreeMap<String, Recipe>) -> Option<Mongodb> {
    let why = match serve_on(databases, from).await {
        Ok(server) => return Some(server),
        Err(e) => e.to_string(),
    };
    let required = std::env::var("SPUL_REQUIRE_MONGODB").as_deref() == Ok("1");
    assert!(why.contains("no MongoDB found") && !required, "{why}");
    eprintln!("skipped: {why}");
    None
}

async fn orders(server: &Mongodb) -> i32 {
    let count = doc! {"count": "orders"};
    let counted = server.ask("shop", count).await.unwrap();
    counted.get_i32("n").unwrap()
}

/// `command` as the first of a transaction, or one that goes on with it.
fn in_transaction(mut command: Document, first: bool) -> Document {
    let id = Binary {
        subtype: BinarySubtype::Uuid,
        bytes: vec![7; 16],
    };
    command.extend(doc! {"lsid": {"id": id}, "txnNumber": 1_i64, "autocommit": false});
    if first {
        command.insert("startTransaction", true);
    }
    command
}

#[test]
fn a_service_is_not_given_the_address_of_the_machines_own_mongodb() {
    assert!(spul_service::is_withheld("MONGODB_URI"));
}

#[tokio::test]
async fn each_server_starts_empty_shares_nothing_and_has_transactions() {
    let databases = Databases::default();
    let from = empty();
    let Some(one) = serve(&databases, &from).await else {
        return;
    };
    let two = serve_on(&databases, &from).await.unwrap();
    assert!(one.url("shop").starts_with("mongodb://127.0.0.1:"));
    assert!(one.url("shop").ends_with("/shop"));
    assert_ne!(one.url("shop"), two.url("shop"));

    let order = doc! {"insert": "orders", "documents": [{"n": 1}]};
    one.ask("shop", order.clone()).await.unwrap();
    let twice = doc! {"insert": "orders", "documents": [{"_id": 1}, {"_id": 1}]};
    let twice = two.ask("other", twice).await.unwrap_err().to_string();
    assert!(twice.contains("duplicate key"), "{twice}");
    assert_eq!((orders(&one).await, orders(&two).await), (1, 0));

    for (end, left) in [("abortTransaction", 0), ("commitTransaction", 1)] {
        let mut order = in_transaction(order.clone(), true);
        let mut end = in_transaction(doc! {end: 1}, false);
        if left == 1 {
            order.insert("txnNumber", 2_i64);
            end.insert("txnNumber", 2_i64);
        }
        two.ask("shop", order).await.unwrap();
        assert_eq!(orders(&two).await, 0);
        two.ask("admin", end).await.unwrap();
        assert_eq!(orders(&two).await, left);
    }
    one.stop().await.unwrap();
    two.stop().await.unwrap();
}

/// A project's own seed: an order, in a transaction, as an app may write one.
const SEED: &str = r#"
import os, socket, struct, urllib.parse

def bson(fields):
    out = b""
    for name, value in fields.items():
        name = name.encode() + b"\0"
        if value is True or value is False:
            out += b"\x08" + name + bytes([value])
        elif isinstance(value, int):
            out += b"\x12" + name + struct.pack("<q", value)
        elif isinstance(value, str):
            out += b"\x02" + name + struct.pack("<i", len(value) + 1) + value.encode() + b"\0"
        elif isinstance(value, bytes):
            out += b"\x05" + name + struct.pack("<i", len(value)) + b"\x04" + value
        elif isinstance(value, list):
            out += b"\x04" + name + bson({str(i): v for i, v in enumerate(value)})
        else:
            out += b"\x03" + name + bson(value)
    return struct.pack("<i", len(out) + 5) + out + b"\0"

to = urllib.parse.urlsplit(os.environ["MONGODB_URI"])
server = socket.create_connection((to.hostname, to.port))

def run(database, command):
    session = {"lsid": {"id": b"7" * 16}, "txnNumber": 1, "autocommit": False}
    body = b"\0" * 5 + bson({**command, **session, "$db": database})
    server.sendall(struct.pack("<iiii", len(body) + 16, 1, 0, 2013) + body)
    answer = server.recv(65536)
    assert b"errmsg" not in answer, answer

run(to.path[1:], {"insert": "orders", "documents": [{"n": 1}], "startTransaction": True})
run("admin", {"commitTransaction": 1})
open("ran", "a").write("x")
"#;

#[tokio::test]
async fn a_projects_command_fills_it_once_and_each_server_has_a_copy() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("seed.py"), SEED).unwrap();
    let migrate = json!({"command": ["python3", "seed.py"], "inputs": ["seed.py"]});
    let from = recipe(dir.path(), json!({"engine": "mongodb", "migrate": migrate}));
    let databases = Databases::default();
    for _ in 0..2 {
        let Some(server) = serve(&databases, &from).await else {
            return;
        };
        assert_eq!(orders(&server).await, 1);
        let order = doc! {"insert": "orders", "documents": [{"n": 2}]};
        server.ask("shop", order).await.unwrap();
        assert_eq!(orders(&server).await, 2);
        server.stop().await.unwrap();
    }
    let ran = std::fs::read_to_string(dir.path().join("ran")).unwrap();
    assert_eq!(ran, "x");
}

#[tokio::test]
async fn documents_expire_by_the_machines_clock_only_once_time_is_said_to_be_real() {
    let Some(server) = serve(&Databases::default(), &empty()).await else {
        return;
    };
    let expires = || async {
        let get = doc! {"getParameter": 1, "ttlMonitorEnabled": 1};
        let got = server.ask("admin", get).await.unwrap();
        got.get_bool("ttlMonitorEnabled").unwrap()
    };
    assert!(!expires().await);
    server.time_is_real().await.unwrap();
    assert!(expires().await);
    server.stop().await.unwrap();
}

#[tokio::test]
async fn a_server_that_stops_or_is_dropped_leaves_nothing_behind() {
    let databases = Databases::default();
    let from = empty();
    for stopped in [true, false] {
        let Some(server) = serve(&databases, &from).await else {
            return;
        };
        let (dir, port) = (server.dir().to_owned(), server.port());
        assert!(dir.is_dir());
        if stopped {
            server.stop().await.unwrap();
        } else {
            drop(server);
        }
        let until = Instant::now() + Duration::from_secs(5);
        while tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
        {
            assert!(Instant::now() < until, "it still answers");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(!dir.exists());
    }
}

#[tokio::test]
async fn a_server_starts_from_what_another_was_left_with() {
    let databases = Databases::default();
    let Some(one) = serve(&databases, &empty()).await else {
        return;
    };
    let order = doc! {"insert": "orders", "documents": [{"_id": 1}]};
    one.ask("shop", order).await.unwrap();
    let saved = Box::new(one).keep().await.unwrap();
    for _ in 0..2 {
        let next = saved.clone().serve().await.unwrap();
        let next = *next.into_any().downcast::<Mongodb>().unwrap();
        assert_eq!(orders(&next).await, 1);
        let order = doc! {"insert": "orders", "documents": [{"_id": 2}]};
        next.ask("shop", order).await.unwrap();
        next.stop().await.unwrap();
    }
}
