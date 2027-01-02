//! A MongoDB server that dies as it starts, for which a shell script stands
//! in. Skipped where the machine has no MongoDB, unless
//! `SPUL_REQUIRE_MONGODB` is `1`.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::json;
use spul_protocol::services::Database;
use spul_service::{databases::Databases, mongodb, Recipe};

/// The machine's MongoDB, or `None` where it has none and need not.
fn mongod() -> Option<PathBuf> {
    let given = std::env::var_os("SPUL_MONGOD").filter(|v| !v.is_empty());
    let program = given.map_or_else(|| "mongod".into(), PathBuf::from);
    // The script runs it from another directory.
    let program = match program.components().count() {
        1 => program,
        _ => std::path::absolute(program).unwrap(),
    };
    if Command::new(&program).arg("--version").output().is_ok() {
        return Some(program);
    }
    let required = std::env::var("SPUL_REQUIRE_MONGODB").as_deref() == Ok("1");
    assert!(!required, "no MongoDB found");
    eprintln!("skipped: no MongoDB found");
    None
}

/// A program that is `mongod`, but for its start number `dies`: that one is
/// killed once it has opened its data, and never answers on its port.
fn dies_once(mongod: &Path, dir: &Path, dies: u32) -> PathBuf {
    let script = format!(
        r#"#!/bin/sh
cd '{dir}' || exit 1
if [ -e "$2/left" ]; then echo 'start on what one left' >> starts; else echo start >> starts; fi
if [ "$(wc -l < starts)" -ne {dies} ]; then exec '{mongod}' "$@"; fi
'{mongod}' --dbpath "$2" --port 0 --bind_ip 127.0.0.1 --nounixsocket \
  --replSet spul --pidfilepath '{dir}/pid' |
  {{ grep -m1 'Waiting for connections'; kill -9 "$(cat pid)"; }}
touch "$2/left"
exit 1
"#,
        dir = dir.display(),
        mongod = mongod.display(),
    );
    let program = dir.join("mongod");
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    program
}

/// What a server that died left is not for the next. MongoDB 8 and 9 crash on
/// what was a copy of the data that databases were built in.
#[tokio::test]
async fn a_server_that_dies_as_it_starts_is_started_again_on_data_of_its_own() {
    let Some(mongod) = mongod() else { return };
    let table = json!({"engine": "mongodb"});
    let database: Database = serde_json::from_value(table).unwrap();
    let recipe = Recipe::new("shop", &database, Path::new(".")).unwrap();
    let from = BTreeMap::from([("shop".to_owned(), recipe)]);
    // The one that databases are built on, and the one on a copy of them: the
    // second start takes the replica set out.
    for dies in [1, 3] {
        let dir = tempfile::tempdir().unwrap();
        std::env::set_var("SPUL_MONGOD", dies_once(&mongod, dir.path(), dies));
        let databases = Databases::default();
        let server = databases.serve(&mongodb::Engine, &from).await;
        let server = server.unwrap_or_else(|e| panic!("start {dies} died: {e}"));
        let starts = std::fs::read_to_string(dir.path().join("starts")).unwrap();
        assert_eq!(starts, "start\n".repeat(4));
        server.stop().await.unwrap();
    }
}
