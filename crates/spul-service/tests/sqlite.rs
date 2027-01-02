//! SQLite databases, each a file that is built once and copied for a slice.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde_json::json;
use spul_protocol::services::Database;
use spul_service::{Databases, Recipe, Servers};

/// The servers of the database `shop`, declared so in the `spul.toml` of `root`.
async fn served(
    databases: &Databases,
    root: &Path,
    declared: serde_json::Value,
) -> Result<Servers, String> {
    let declared: Database = serde_json::from_value(declared).unwrap();
    let recipe = Recipe::new("shop", &declared, root).unwrap();
    let servers = databases.servers(BTreeMap::from([("shop".into(), recipe)]));
    servers.await.map_err(|e| e.to_string())
}

/// The path that a variable gives, in the form this has it in.
fn path(servers: &Servers, variable: &str, form: &str) -> PathBuf {
    let url = servers.urls()["shop"][variable].clone();
    url.strip_prefix(form).unwrap().into()
}

fn names(file: &Path) -> Vec<String> {
    let db = Connection::open(file).unwrap();
    let mut rows = db.prepare("SELECT name FROM items ORDER BY id").unwrap();
    let rows = rows.query_map([], |row| row.get(0)).unwrap();
    rows.map(Result::unwrap).collect()
}

fn migrations(files: &[(&str, &str)]) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("db")).unwrap();
    for (name, sql) in files {
        std::fs::write(root.path().join("db").join(name), sql).unwrap();
    }
    root
}

#[tokio::test]
async fn migrations_are_applied_once_and_each_slice_has_a_copy() {
    let root = migrations(&[
        (
            "1.sql",
            "PRAGMA journal_mode = WAL;\nCREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT);",
        ),
        (
            "2.sql",
            "BEGIN; INSERT INTO items (name) VALUES ('tea; green'); COMMIT;",
        ),
        ("3.sql", "INSERT INTO items (name) VALUES ('milk')"),
    ]);
    let declared = json!({"engine": "sqlite", "migrations": "db", "also": {"QUEUE_URL": "queue"}});
    let databases = Databases::default();
    let mut slices = Vec::new();
    for _ in 0..2 {
        let served = served(&databases, root.path(), declared.clone());
        slices.push(served.await.unwrap());
    }
    let form = if cfg!(windows) {
        "sqlite:///"
    } else {
        "sqlite://"
    };
    let files = [0, 1].map(|i: usize| path(&slices[i], "DATABASE_URL", form));
    assert_ne!(files[0], files[1]);
    assert_eq!(files[0].file_name().unwrap(), "shop.sqlite3");
    let db = Connection::open(&files[0]).unwrap();
    let mode: String = db
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
    db.execute("DELETE FROM items WHERE id = 1", []).unwrap();
    assert_eq!(names(&files[0]), ["milk"]);
    assert_eq!(names(&files[1]), ["tea; green", "milk"]);

    // The one beside it is there once a service writes to it.
    let queue = path(&slices[0], "QUEUE_URL", form);
    assert_eq!(queue.file_name().unwrap(), "shop_queue.sqlite3");
    assert_eq!(queue.parent(), files[0].parent());
    assert!(!queue.exists());

    // As a probe gives them, with links followed.
    let known = slices[0].known();
    let name = |file: &Path| {
        let file = file
            .parent()
            .unwrap()
            .canonicalize()
            .unwrap()
            .join(file.file_name().unwrap());
        let file = file.to_str().unwrap().replace('\\', "/");
        known[file.trim_start_matches("//?/")].clone()
    };
    assert_eq!([name(&files[0]), name(&queue)], ["shop", "shop_queue"]);

    drop(db);
    let dir = files[0].parent().unwrap().to_path_buf();
    assert!(slices.remove(0).stop().await.is_empty());
    assert!(!dir.exists());
}

#[tokio::test]
async fn a_migration_that_fails_says_which_and_keeps_nothing() {
    let root = migrations(&[
        (
            "1.sql",
            "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT);",
        ),
        (
            "2.sql",
            "INSERT INTO items (name) VALUES ('tea'); INSERT INTO nope VALUES (1);",
        ),
    ]);
    let declared = json!({"engine": "sqlite", "migrations": "db"});
    let failed = served(&Databases::default(), root.path(), declared).await;
    let why = failed.unwrap_err();
    assert!(
        why.contains("2.sql") && why.contains("no such table: nope"),
        "{why}"
    );
}

#[tokio::test]
async fn a_migration_that_leaves_its_transaction_open_fails() {
    let root = migrations(&[("1.sql", "BEGIN; CREATE TABLE items (id, name);")]);
    let declared = json!({"engine": "sqlite", "migrations": "db"});
    let failed = served(&Databases::default(), root.path(), declared).await;
    let why = failed.unwrap_err();
    assert!(why.contains("1.sql") && why.contains("COMMIT"), "{why}");
}

/// The rows that refer to a table stay when a migration makes it again, as in
/// SQLite's own program.
#[tokio::test]
async fn a_table_can_be_made_again() {
    let root = migrations(&[(
        "1.sql",
        "CREATE TABLE lists (id INTEGER PRIMARY KEY);
         CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT, list REFERENCES lists ON DELETE CASCADE);
         INSERT INTO lists VALUES (1); INSERT INTO items VALUES (1, 'tea', 1);
         CREATE TABLE new_lists (id INTEGER PRIMARY KEY, title TEXT);
         INSERT INTO new_lists (id) SELECT id FROM lists;
         DROP TABLE lists; ALTER TABLE new_lists RENAME TO lists;",
    )]);
    let declared = json!({"engine": "sqlite", "migrations": "db", "url": "{path}"});
    let served = served(&Databases::default(), root.path(), declared)
        .await
        .unwrap();
    assert_eq!(names(&path(&served, "DATABASE_URL", "")), ["tea"]);
}

#[tokio::test]
async fn one_that_nothing_builds_has_no_file_yet() {
    let root = tempfile::tempdir().unwrap();
    let declared = json!({"engine": "sqlite", "variable": "DB", "url": "file:{path}"});
    let served = served(&Databases::default(), root.path(), declared)
        .await
        .unwrap();
    let file = path(&served, "DB", "file:");
    assert!(file.is_absolute() && !file.exists());
}

/// Node.js has SQLite from 22.5 on.
fn migrate() -> serde_json::Value {
    json!({
        "engine": "sqlite", "url": "{path}",
        "migrate": {"command": ["node", "migrate.mjs"], "inputs": ["migrate.mjs"]},
    })
}

#[tokio::test]
async fn a_command_builds_one_and_what_is_in_its_log_is_kept() {
    let root = tempfile::tempdir().unwrap();
    let script = r#"
        import { DatabaseSync } from "node:sqlite";
        const db = new DatabaseSync(process.env.DATABASE_URL);
        db.exec("PRAGMA journal_mode = WAL; CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT)");
        db.exec("INSERT INTO items (name) VALUES ('tea')");
        // Ends as a program that crashes does, with the log as it is.
        process.kill(process.pid, "SIGKILL");
    "#;
    // The command itself is to succeed.
    let outer = r#"
        import { spawnSync } from "node:child_process";
        spawnSync(process.execPath, ["inner.mjs"]);
    "#;
    std::fs::write(root.path().join("inner.mjs"), script).unwrap();
    std::fs::write(root.path().join("migrate.mjs"), outer).unwrap();
    let served = served(&Databases::default(), root.path(), migrate())
        .await
        .unwrap();
    assert_eq!(names(&path(&served, "DATABASE_URL", "")), ["tea"]);
}

#[tokio::test]
async fn a_command_that_writes_elsewhere_is_told_of() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("migrate.mjs"), "").unwrap();
    let why = served(&Databases::default(), root.path(), migrate())
        .await
        .unwrap_err();
    assert!(
        why.contains("database shop") && why.contains("no file"),
        "{why}"
    );
}

#[tokio::test]
async fn a_reference_to_its_name_gives_the_path_of_its_file() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("migrate.py"),
        "import os, sqlite3\nassert os.environ['AT'] == os.environ['DATABASE_URL']\n\
         sqlite3.connect(os.environ['AT']).executescript('CREATE TABLE items (id, name)')\n",
    )
    .unwrap();
    let python = if cfg!(windows) { "python" } else { "python3" };
    let declared = json!({
        "engine": "sqlite",
        "url": "{path}",
        "migrate": {
            "command": [python, "migrate.py"],
            "inputs": ["migrate.py"],
            "env": {"AT": "${databases.shop.name}"},
        },
    });
    let databases = Databases::default();
    let slice = served(&databases, root.path(), declared).await.unwrap();
    assert!(names(&path(&slice, "DATABASE_URL", "")).is_empty());
    let referred = &slice.referred()["shop"];
    assert_eq!(referred.given, slice.urls()["shop"]["DATABASE_URL"]);
}
