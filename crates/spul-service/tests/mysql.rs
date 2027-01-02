//! A slice's MySQL or MariaDB: a throwaway server with each database built
//! from its migrations or by its project's own command. Each test runs on
//! both. One is skipped where it is missing, or will not run because the
//! tests run as root, unless `SPUL_REQUIRE_MYSQL` or `SPUL_REQUIRE_MARIADB`
//! is `1`.

use std::{collections::BTreeMap, future::Future, path::Path};

use serde_json::json;
use spul_protocol::{services::Database, tool::ToolResult};
use spul_service::{
    databases::create,
    engine::Server,
    mysql::{Engine, Flavour},
    Databases, Mysql, Recipe,
};

/// Runs `test` on each of the two that this machine has. It gives the error
/// of a server that does not start.
async fn on_both<F>(test: impl Fn(Flavour, &'static str) -> F)
where
    F: Future<Output = ToolResult<()>>,
{
    let both = [
        (Flavour::Mysql, "mysql", "SPUL_REQUIRE_MYSQL"),
        (Flavour::Mariadb, "mariadb", "SPUL_REQUIRE_MARIADB"),
    ];
    for (flavour, name, required) in both {
        let Err(e) = test(flavour, name).await else {
            continue;
        };
        let why = e.to_string();
        let skipped = why.contains("found for the slice") || why.contains("as root");
        let required = std::env::var(required).as_deref() == Ok("1");
        assert!(skipped && !required, "{why}");
        eprintln!("skipped: {why}");
    }
}

fn write(dir: &Path, name: &str, text: &str) {
    std::fs::write(dir.join(name), text).unwrap();
}

/// How the database `shop` of `engine` is built, by what else `table` says.
fn recipe(root: &Path, engine: &str, table: serde_json::Value) -> BTreeMap<String, Recipe> {
    let mut table = table;
    table["engine"] = json!(engine);
    let database: Database = serde_json::from_value(table).unwrap();
    let recipe = Recipe::new("shop", &database, root).unwrap();
    BTreeMap::from([("shop".to_owned(), recipe)])
}

async fn serve(
    flavour: Flavour,
    databases: &Databases,
    from: &BTreeMap<String, Recipe>,
) -> ToolResult<Mysql> {
    let server = databases.serve(&Engine(flavour), from).await?;
    Ok(*server.into_any().downcast::<Mysql>().expect("this engine"))
}

#[tokio::test]
async fn a_database_is_built_from_its_migrations_in_name_order() {
    on_both(|flavour, _| async move {
        let server = Mysql::start(flavour).await?;
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "001.sql",
            "CREATE TABLE tiers (percent int, was int);\n\
             DELIMITER //\n\
             CREATE TRIGGER twice BEFORE INSERT ON tiers FOR EACH ROW\n\
             BEGIN SET NEW.was = NEW.percent; SET NEW.percent = NEW.percent * 2; END//\n",
        );
        write(
            dir.path(),
            "002.sql",
            "INSERT INTO tiers (percent) VALUES (10), (20);",
        );
        write(dir.path(), "notes.md", "not SQL");
        create(&server, "a-shop", dir.path()).await.unwrap();
        let rows = "SELECT percent, was FROM tiers ORDER BY 1";
        assert_eq!(
            server.query("a-shop", rows).await.unwrap(),
            "20\t10\n40\t20"
        );
        let url = format!("mysql://spul@127.0.0.1:{}/a-shop", server.port());
        assert_eq!(server.url("a-shop"), url);

        // Created again, it is as its migrations leave it.
        server.query("a-shop", "DELETE FROM tiers").await.unwrap();
        create(&server, "a-shop", dir.path()).await.unwrap();
        assert_eq!(
            server.query("a-shop", rows).await.unwrap(),
            "20\t10\n40\t20"
        );
        server.stop().await.unwrap();
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn a_migration_that_fails_is_a_tool_error_naming_its_file() {
    on_both(|flavour, _| async move {
        let server = Mysql::start(flavour).await?;
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "001_bad.sql", "CREATE TABEL tiers (n int);");
        let error = create(&server, "shop", dir.path()).await.unwrap_err();
        let error = error.to_string();
        assert!(
            error.contains("001_bad.sql") && error.contains("TABEL"),
            "{error}"
        );
        server.stop().await.unwrap();
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn a_server_that_is_stopped_or_dropped_leaves_nothing_behind() {
    on_both(|flavour, _| async move {
        for stopped in [true, false] {
            let server = Mysql::start(flavour).await?;
            let (dir, port) = (server.dir().to_path_buf(), server.port());
            assert!(dir.exists());
            if stopped {
                server.stop().await.unwrap();
            } else {
                drop(server);
            }
            assert!(!dir.exists());
            assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err());
        }
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn servers_of_the_same_migrations_are_copies_that_share_nothing() {
    on_both(|flavour, engine| async move {
        let dir = tempfile::tempdir().unwrap();
        let sql =
            "CREATE TABLE t (n int, id char(36) DEFAULT (uuid())); INSERT INTO t (n) VALUES (1);";
        write(dir.path(), "001.sql", sql);
        let databases = Databases::default();
        let from = recipe(dir.path(), engine, json!({"migrations": "."}));
        let one = serve(flavour, &databases, &from).await?;
        let other = serve(flavour, &databases, &from).await.unwrap();
        // The same row, so the migrations were applied once.
        let id = "SELECT id FROM t WHERE n = 1";
        let ids = (one.query("shop", id).await, other.query("shop", id).await);
        assert_eq!(ids.0.unwrap(), ids.1.unwrap());
        let more = "INSERT INTO t (n) VALUES (2)";
        one.query("shop", more).await.unwrap();
        let count = "SELECT count(*) FROM t";
        assert_eq!(one.query("shop", count).await.unwrap(), "2");
        assert_eq!(other.query("shop", count).await.unwrap(), "1");
        one.stop().await.unwrap();
        other.stop().await.unwrap();
        databases.stop().await;
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn a_projects_command_finds_its_databases_in_the_form_it_reads() {
    on_both(|flavour, engine| async move {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "migrate.mjs",
            "import { writeFileSync } from 'node:fs';\n\
             writeFileSync('urls', `${process.env.DATABASE_URL} ${process.env.QUEUE_URL} ${process.env.DB_AT} ${process.env.DB_URL}`);\n",
        );
        let table = json!({
            "migrate": {"command": ["node", "migrate.mjs"], "inputs": ["migrate.mjs"],
                        "env": {"DB_AT": "${databases.shop.host}:${databases.shop.port}/${databases.shop.name}",
                                "DB_URL": "${databases.shop.url}"}},
            "url": "jdbc:mysql://{host}:{port}/{database}?user={user}",
            "also": {"QUEUE_URL": "queue"},
        });
        let databases = Databases::default();
        let from = recipe(dir.path(), engine, table);
        let server = serve(flavour, &databases, &from).await?;
        let urls = std::fs::read_to_string(dir.path().join("urls")).unwrap();
        let urls: Vec<&str> = urls.split(' ').collect();
        assert!(urls[0].starts_with("jdbc:mysql://127.0.0.1:"), "{urls:?}");
        assert!(urls[0].ends_with("/shop?user=spul"), "{urls:?}");
        assert!(urls[1].ends_with("/shop_queue?user=spul"), "{urls:?}");
        // What the command calls it and its parts, whatever the form.
        assert_eq!(urls[3], urls[0]);
        assert_eq!(urls[0], format!("jdbc:mysql://{}?user=spul", urls[2]));
        // A service has the same of a slice's own server.
        let servers = databases.servers(from, None).await.unwrap();
        let referred = &servers.referred()["shop"];
        assert_eq!(referred.given, servers.urls()["shop"]["DATABASE_URL"]);
        assert!(referred.usual.starts_with("mysql://spul@127.0.0.1:"));
        assert!(servers.stop().await.is_empty());
        for database in ["shop", "shop_queue"] {
            server.query(database, "SELECT 1").await.unwrap();
        }
        server.stop().await.unwrap();
        databases.stop().await;
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn a_server_that_starts_leaves_the_temporary_tables_of_others() {
    on_both(|flavour, _| async move {
        // A MariaDB that starts deletes what has such a name.
        let others = tempfile::Builder::new()
            .prefix("#sql-temptable-")
            .tempfile()
            .unwrap();
        let server = Mysql::start(flavour).await?;
        assert!(others.path().exists());
        server.stop().await.unwrap();
        Ok(())
    })
    .await;
}

/// All that a probe sets is the time of a connection (`spec/probe.md`), so
/// the server has to be one where that is the time SQL reads everywhere.
#[tokio::test]
async fn a_connection_told_the_time_reads_it_everywhere() {
    on_both(|flavour, _| async move {
        let server = Mysql::start(flavour).await?;
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "001.sql",
            "CREATE TABLE t (n int, at datetime(3) DEFAULT CURRENT_TIMESTAMP(3) \
             ON UPDATE CURRENT_TIMESTAMP(3));",
        );
        create(&server, "shop", dir.path()).await.unwrap();
        // 2020-01-02 03:04:05.5 UTC, whatever the machine's time zone is.
        let read = "SET timestamp = 1577934245.5; INSERT INTO t (n) VALUES (1); \
                    SELECT at, NOW(3), SYSDATE(3), CURRENT_TIMESTAMP(3), UTC_TIMESTAMP(3) FROM t";
        let read = server.query("shop", read).await.unwrap();
        assert_eq!(read, ["2020-01-02 03:04:05.500"; 5].join("\t"));
        server.stop().await.unwrap();
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn a_server_starts_from_what_another_was_left_with() {
    on_both(|flavour, name| async move {
        let dir = tempfile::tempdir().unwrap();
        let users = "CREATE TABLE sessions (id int AUTO_INCREMENT PRIMARY KEY, name text);";
        write(dir.path(), "001_users.sql", users);
        let from = recipe(dir.path(), name, json!({"migrations": "."}));
        let one = serve(flavour, &Databases::default(), &from).await?;
        let sign_in = "INSERT INTO sessions (name) VALUES ('ada')";
        one.query("shop", sign_in).await?;
        let saved = Box::new(one).keep().await?;
        for _ in 0..2 {
            let next = saved.clone().serve().await?;
            let next = *next.into_any().downcast::<Mysql>().expect("this engine");
            next.query("shop", sign_in).await?;
            let all = next.query("shop", "SELECT id, name FROM sessions").await?;
            assert_eq!(all, "1\tada\n2\tada");
            next.stop().await?;
        }
        Ok(())
    })
    .await;
}
