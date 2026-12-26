//! A slice's Postgres: a throwaway server with each database built from its
//! migrations. Skipped where Postgres is missing, or will not run because
//! the tests run as root, unless `SPUL_REQUIRE_POSTGRES` is `1`.

use std::{collections::BTreeMap, path::Path};

use serde_json::json;
use spul_protocol::{services::Database, tool::ToolError};
use spul_service::{Databases, Postgres, Recipe};

async fn server() -> Option<Postgres> {
    match Postgres::start().await {
        Ok(pg) => Some(pg),
        Err(e) => cannot_run(e),
    }
}

/// Nothing, once it is clear that this machine cannot run Postgres.
fn cannot_run(e: ToolError) -> Option<Postgres> {
    let why = e.to_string();
    if std::env::var("SPUL_REQUIRE_POSTGRES").as_deref() == Ok("1") {
        panic!("{why}");
    }
    let skipped = why.contains("no Postgres found") || why.contains("run as root");
    assert!(skipped, "{why}");
    eprintln!("skipped: {why}");
    None
}

fn write(dir: &Path, name: &str, sql: &str) {
    std::fs::write(dir.join(name), sql).unwrap();
}

#[tokio::test]
async fn a_database_is_built_from_its_migrations_in_name_order() {
    let Some(pg) = server().await else { return };
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "002_fill.sql",
        "INSERT INTO tiers VALUES (10), (20);",
    );
    write(
        dir.path(),
        "001_tiers.sql",
        "CREATE TABLE tiers (percent int);",
    );
    write(dir.path(), "notes.md", "not SQL");
    pg.create("pricing", dir.path()).await.unwrap();
    assert_eq!(
        pg.query("pricing", "SELECT sum(percent) FROM tiers")
            .await
            .unwrap(),
        "30"
    );
    assert!(
        pg.url("pricing").starts_with("postgres://"),
        "{}",
        pg.url("pricing")
    );
    assert!(
        pg.url("pricing").ends_with("/pricing"),
        "{}",
        pg.url("pricing")
    );

    // One row to a line, which psql ends its own way on Windows.
    assert_eq!(
        pg.query("pricing", "SELECT percent FROM tiers ORDER BY 1")
            .await
            .unwrap(),
        "10\n20"
    );

    // Created again, it is as its migrations leave it.
    pg.query("pricing", "INSERT INTO tiers VALUES (5)")
        .await
        .unwrap();
    pg.create("pricing", dir.path()).await.unwrap();
    assert_eq!(
        pg.query("pricing", "SELECT count(*) FROM tiers")
            .await
            .unwrap(),
        "2"
    );
    pg.stop().await.unwrap();
}

#[tokio::test]
async fn a_migration_that_fails_is_a_tool_error_naming_its_file() {
    let Some(pg) = server().await else { return };
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "001_bad.sql", "CREATE TABEL tiers ();");
    let error = pg
        .create("pricing", dir.path())
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("001_bad.sql") && error.contains("TABEL"),
        "{error}"
    );
    let missing = pg.create("cart", &dir.path().join("none")).await;
    let error = missing.unwrap_err().to_string();
    assert!(error.contains("cart") && error.contains("none"), "{error}");
    pg.stop().await.unwrap();
}

#[tokio::test]
async fn a_stopped_server_leaves_nothing_behind() {
    let Some(pg) = server().await else { return };
    let (dir, port) = (pg.dir().to_path_buf(), pg.port());
    assert!(dir.exists());
    pg.stop().await.unwrap();
    assert!(!dir.exists());
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err());
}

#[tokio::test]
async fn a_dropped_server_stops_cleanly() {
    let Some(pg) = server().await else { return };
    let (dir, port) = (pg.dir().to_path_buf(), pg.port());
    // The key of its shared memory, which a killed server leaves behind.
    let lock = std::fs::read_to_string(dir.join("data/postmaster.pid")).unwrap();
    let key = lock.lines().nth(6).unwrap_or_default();
    let key = key.split_whitespace().nth(1).map(str::to_owned);
    drop(pg);
    assert!(!dir.exists());
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err());
    let left = std::fs::read_to_string("/proc/sysvipc/shm").unwrap_or_default();
    let ids = |l: &str| l.split_whitespace().nth(1).map(str::to_owned);
    assert!(
        key.is_none() || !left.lines().skip(1).any(|l| ids(l) == key),
        "{left}"
    );
}

/// How one database is built, as `spul.toml` in `root` says.
fn recipe(root: &Path, name: &str, table: serde_json::Value) -> BTreeMap<String, Recipe> {
    let database: Database = serde_json::from_value(table).unwrap();
    let recipe = Recipe::new(name, &database, root).unwrap();
    BTreeMap::from([(name.to_owned(), recipe)])
}

/// One built from the migrations in `dir`.
fn migrations(name: &str, dir: &Path) -> BTreeMap<String, Recipe> {
    recipe(dir, name, json!({"engine": "postgres", "migrations": "."}))
}

/// A server with the databases of `from`, or `None` where it cannot run.
async fn serve(databases: &Databases, from: &BTreeMap<String, Recipe>) -> Option<Postgres> {
    match databases.serve(from).await {
        Ok(pg) => Some(pg),
        Err(e) => cannot_run(e),
    }
}

#[tokio::test]
async fn servers_of_the_same_migrations_are_copies_that_share_nothing() {
    let databases = Databases::default();
    let dir = tempfile::tempdir().unwrap();
    // Applied twice, it would give two ids.
    write(
        dir.path(),
        "001_carts.sql",
        "CREATE TABLE carts (id uuid DEFAULT gen_random_uuid()); INSERT INTO carts DEFAULT VALUES;",
    );
    let from = migrations("cart", dir.path());
    let Some(one) = serve(&databases, &from).await else {
        return;
    };
    let ids = "SELECT string_agg(id::text, ' ') FROM carts";
    let built = one.query("cart", ids).await.unwrap();
    one.query("cart", "INSERT INTO carts DEFAULT VALUES; CREATE ROLE one")
        .await
        .unwrap();

    // While the first still runs.
    let two = databases.serve(&from).await.unwrap();
    assert_eq!(two.query("cart", ids).await.unwrap(), built);
    let roles = "SELECT count(*) FROM pg_roles WHERE rolname = 'one'";
    assert_eq!(two.query("cart", roles).await.unwrap(), "0");

    // A server outlives what it was copied from.
    drop(databases);
    one.stop().await.unwrap();
    assert_eq!(two.query("cart", ids).await.unwrap(), built);
    two.stop().await.unwrap();
}

#[tokio::test]
async fn an_edited_migration_is_applied_to_the_next_server() {
    let databases = Databases::default();
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "001_t.sql", "CREATE TABLE t AS SELECT 1 AS n;");
    let from = migrations("cart", dir.path());
    let Some(pg) = serve(&databases, &from).await else {
        return;
    };
    assert_eq!(pg.query("cart", "SELECT n FROM t").await.unwrap(), "1");
    pg.stop().await.unwrap();

    write(dir.path(), "001_t.sql", "CREATE TABLE t AS SELECT 2 AS n;");
    let pg = databases.serve(&from).await.unwrap();
    assert_eq!(pg.query("cart", "SELECT n FROM t").await.unwrap(), "2");
    pg.stop().await.unwrap();

    write(dir.path(), "002_t.sql", "UPDATE t SET n = 3;");
    let pg = databases.serve(&from).await.unwrap();
    assert_eq!(pg.query("cart", "SELECT n FROM t").await.unwrap(), "3");
    pg.stop().await.unwrap();
}

#[tokio::test]
async fn a_migration_that_reads_another_file_is_applied_each_time() {
    let databases = Databases::default();
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    write(other.path(), "seed.sql", "INSERT INTO t VALUES (1);");
    let seed = other.path().join("seed.sql");
    // psql reads a backslash in a file's name as an escape.
    let seed = seed.display().to_string().replace('\\', "/");
    let sql = format!("CREATE TABLE t (n int);\n\\i {seed}\n");
    write(dir.path(), "001_t.sql", &sql);
    let from = migrations("cart", dir.path());
    let Some(pg) = serve(&databases, &from).await else {
        return;
    };
    pg.stop().await.unwrap();

    write(other.path(), "seed.sql", "INSERT INTO t VALUES (2);");
    let pg = databases.serve(&from).await.unwrap();
    assert_eq!(pg.query("cart", "SELECT n FROM t").await.unwrap(), "2");
    pg.stop().await.unwrap();
}

#[tokio::test]
async fn a_time_a_migration_writes_is_when_its_own_server_was_built() {
    let databases = Databases::default();
    let dir = tempfile::tempdir().unwrap();
    let sql = "CREATE TABLE t (at timestamptz DEFAULT now()); INSERT INTO t VALUES (now());";
    write(dir.path(), "001_t.sql", sql);
    let from = migrations("cart", dir.path());
    let mut times = Vec::new();
    for _ in 0..2 {
        let Some(pg) = serve(&databases, &from).await else {
            return;
        };
        times.push(pg.query("cart", "SELECT at FROM t").await.unwrap());
        pg.stop().await.unwrap();
    }
    assert_ne!(times[0], times[1]);
}

/// A project's own migration tool: it runs each file of `db` against the
/// database a variable names, and counts how often it ran.
const MIGRATE: &str = r#"
import os, pathlib, socket, struct, sys, urllib.parse

def run(url, sql):
    to = urllib.parse.urlsplit(url)
    server = socket.create_connection((to.hostname, to.port))
    words = ["user", to.username, "database", to.path[1:], ""]
    start = struct.pack("!i", 196608) + b"".join(w.encode() + b"\0" for w in words)
    server.sendall(struct.pack("!i", len(start) + 4) + start)
    query = sql.encode() + b"\0"
    server.sendall(b"Q" + struct.pack("!i", len(query) + 4) + query)
    # Until it is ready once more: Windows resets the connection as it ends.
    ready, answer = b"Z" + struct.pack("!i", 5), b""
    while answer.count(ready) < 2 and (more := server.recv(65536)):
        answer += more
    server.sendall(b"X" + struct.pack("!i", 4))
    if b"ERROR" in answer:
        sys.exit("migration failed: " + answer.decode(errors="replace"))

print("migrating", os.environ["STAGE"], os.environ.get("SPUL_LEAK"), flush=True)
for file in sorted(pathlib.Path("db").glob("*.sql")):
    run(os.environ["DATABASE_URL"], file.read_text())
if "QUEUE_DATABASE_URL" in os.environ:
    run(os.environ["QUEUE_DATABASE_URL"], "CREATE TABLE jobs (id int)")
with open("ran", "a") as ran:
    ran.write("x")
"#;

/// A project with that tool, and its databases.
fn project(also: serde_json::Value) -> (tempfile::TempDir, BTreeMap<String, Recipe>) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("app/db/__pycache__")).unwrap();
    write(dir.path(), "app/migrate.py", MIGRATE);
    write(
        dir.path(),
        "app/db/1.sql",
        "CREATE TABLE t AS SELECT 1 AS n",
    );
    let table = json!({
        "engine": "postgres",
        "also": also,
        "migrate": {
            "command": ["python3", "migrate.py"],
            "dir": "app",
            "env": { "STAGE": "production" },
            "inputs": ["app/db", "app/migrate.py"],
        },
    });
    let from = recipe(dir.path(), "shop", table);
    (dir, from)
}

fn times_run(dir: &Path) -> usize {
    std::fs::read_to_string(dir.join("app/ran")).map_or(0, |ran| ran.len())
}

#[tokio::test]
async fn a_projects_command_builds_its_databases_once_until_an_input_changes() {
    let databases = Databases::default();
    let (dir, from) = project(json!({ "QUEUE_DATABASE_URL": "queue", "CACHE_URL": "cache" }));
    let Some(pg) = serve(&databases, &from).await else {
        return;
    };
    let urls = from["shop"].urls("shop", &pg);
    assert_eq!(urls["DATABASE_URL"], pg.url("shop"));
    assert_eq!(urls["QUEUE_DATABASE_URL"], pg.url("shop_queue"));
    assert_eq!(urls["CACHE_URL"], pg.url("shop_cache"));
    assert_eq!(pg.query("shop", "SELECT n FROM t").await.unwrap(), "1");
    let empty = "SELECT count(*) FROM pg_tables WHERE schemaname = 'public'";
    assert_eq!(pg.query("shop_cache", empty).await.unwrap(), "0");
    pg.query("shop_queue", "INSERT INTO jobs VALUES (1)")
        .await
        .unwrap();
    pg.stop().await.unwrap();

    // What Python writes as it runs is no input, and each has its own copy.
    write(dir.path(), "app/db/__pycache__/m.pyc", "");
    let pg = databases.serve(&from).await.unwrap();
    let jobs = "SELECT count(*) FROM jobs";
    assert_eq!(pg.query("shop_queue", jobs).await.unwrap(), "0");
    pg.stop().await.unwrap();
    assert_eq!(times_run(dir.path()), 1);

    write(dir.path(), "app/db/2.sql", "UPDATE t SET n = 2");
    let pg = databases.serve(&from).await.unwrap();
    assert_eq!(pg.query("shop", "SELECT n FROM t").await.unwrap(), "2");
    pg.stop().await.unwrap();
    assert_eq!(times_run(dir.path()), 2);
}

#[tokio::test]
async fn a_command_that_fails_is_a_tool_error_with_its_output() {
    let databases = Databases::default();
    let (dir, from) = project(json!({}));
    std::env::set_var("SPUL_LEAK", "yes");
    write(dir.path(), "app/db/2.sql", "UPDATE missing SET n = 2");
    let error = match databases.serve(&from).await {
        Ok(_) => panic!("the migration fails"),
        Err(e) => e.to_string(),
    };
    if !error.contains("database shop") {
        cannot_run(ToolError::Internal(error));
        return;
    }
    for part in ["production None", "migration failed", "missing", "exited"] {
        assert!(error.contains(part), "{error}");
    }
    // Put right, it is built.
    write(dir.path(), "app/db/2.sql", "UPDATE t SET n = 2");
    databases.serve(&from).await.unwrap().stop().await.unwrap();
}

#[tokio::test]
async fn a_command_or_an_input_that_is_not_there_is_a_tool_error() {
    let dir = tempfile::tempdir().unwrap();
    for (command, input, wanted) in [("./none", ".", "none"), ("python3", "gone", "gone")] {
        let migrate = json!({"command": [command], "inputs": [input]});
        let table = json!({"engine": "postgres", "migrate": migrate});
        let from = recipe(dir.path(), "shop", table);
        let Err(error) = Databases::default().serve(&from).await else {
            panic!("{command} {input}");
        };
        let why = error.to_string();
        if !why.contains("database shop") {
            cannot_run(error);
            return;
        }
        assert!(why.contains(wanted), "{why}");
    }
}

/// Whether anything still says that it runs, by adding to `beats`.
async fn beats(dir: &Path) -> bool {
    let read = || std::fs::read(dir.join("beats")).unwrap_or_default().len();
    let before = read();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    read() != before
}

/// A command that starts a process which adds to `beats` until it is ended,
/// and that itself runs on for `seconds` after the first.
fn beating(dir: &Path, seconds: u32) -> BTreeMap<String, Recipe> {
    let beat =
        "import time\nwhile True:\n    open('beats', 'a').write('x')\n    time.sleep(0.02)\n";
    write(dir, "beat.py", beat);
    let start = "import os, subprocess, sys, time\n\
        subprocess.Popen([sys.executable, 'beat.py'])\n\
        while not os.path.exists('beats'): time.sleep(0.02)\n\
        time.sleep(int(sys.argv[1]))\n";
    write(dir, "start.py", start);
    let command = json!(["python3", "start.py", seconds.to_string()]);
    let migrate = json!({"command": command, "inputs": ["start.py", "beat.py"]});
    let table = json!({"engine": "postgres", "migrate": migrate});
    recipe(dir, "shop", table)
}

#[tokio::test]
async fn what_a_command_leaves_running_is_ended() {
    let dir = tempfile::tempdir().unwrap();
    let from = beating(dir.path(), 0);
    let Some(pg) = serve(&Databases::default(), &from).await else {
        return;
    };
    assert!(dir.path().join("beats").exists());
    assert!(!beats(dir.path()).await);
    pg.stop().await.unwrap();
}

#[tokio::test]
async fn stopping_ends_a_build_and_what_its_command_started() {
    let Some(pg) = server().await else { return };
    pg.stop().await.unwrap();
    let databases = Databases::default();
    let dir = tempfile::tempdir().unwrap();
    let from = beating(dir.path(), 60);
    let building = tokio::spawn({
        let databases = databases.clone();
        async move { databases.serve(&from).await.map(drop) }
    });
    while !dir.path().join("beats").exists() {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    databases.stop().await;
    assert!(!beats(dir.path()).await);
    let why = building.await.unwrap().unwrap_err().to_string();
    assert!(why.contains("shutting down"), "{why}");
}

#[tokio::test]
async fn calls_that_wait_for_a_build_that_fails_fail_with_it() {
    let databases = Databases::default();
    let (dir, from) = project(json!({}));
    let tool = "import time\nopen('ran', 'a').write('x')\ntime.sleep(1)\nexit('no')\n";
    write(dir.path(), "app/migrate.py", tool);
    let three = tokio::join!(
        databases.serve(&from),
        databases.serve(&from),
        databases.serve(&from)
    );
    for result in [three.0, three.1, three.2] {
        let Err(why) = result else {
            panic!("the command fails");
        };
        if !why.to_string().contains("database shop") {
            cannot_run(why);
            return;
        }
    }
    assert_eq!(times_run(dir.path()), 1);
    // A later call tries again.
    assert!(databases.serve(&from).await.is_err());
    assert_eq!(times_run(dir.path()), 2);
}

/// A link to a directory that is not there. On Windows a junction, which,
/// unlike a symbolic link, anyone may make.
fn dead_link(dir: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink("nowhere", dir.join("link")).unwrap();
    #[cfg(windows)]
    {
        // By name, from there: mklink takes the `/` in a path for an option.
        let mut make = std::process::Command::new("cmd");
        make.args(["/c", "mklink", "/J", "link", "nowhere"]);
        let made = make.current_dir(dir).output();
        assert!(made.as_ref().unwrap().status.success(), "{made:?}");
    }
    assert!(std::fs::symlink_metadata(dir.join("link")).is_ok());
}

#[tokio::test]
async fn a_socket_or_a_dead_link_among_the_inputs_is_passed_over() {
    let (dir, from) = project(json!({}));
    dead_link(&dir.path().join("app/db"));
    // Rust has no such sockets on Windows.
    #[cfg(unix)]
    let _socket = std::os::unix::net::UnixListener::bind(dir.path().join("app/db/s")).unwrap();
    let Some(pg) = serve(&Databases::default(), &from).await else {
        return;
    };
    pg.stop().await.unwrap();
}
