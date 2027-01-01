//! SQLite databases. No server runs for one: it is a file, which the services
//! of a session open themselves. So a server here is a temporary directory,
//! and a slice gets a copy of the files that were built.
//!
//! The time that a SQLite database reads is that of the process that opened
//! it, which the service's probe sets.

use std::any::Any;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use rusqlite::{Connection, OpenFlags};
use spul_protocol::tool::{ToolError, ToolResult};

use crate::directory::Directory;
use crate::engine::{self, Server, Template};
use crate::system;

/// The form of the variable where the database gives none: SQLAlchemy's, and
/// what most else reads.
const URL: &str = "sqlite:///{path}";

fn internal(message: String) -> ToolError {
    ToolError::Internal(message)
}

/// What makes a directory for the files of a slice's databases.
#[derive(Debug)]
pub struct Engine;

#[async_trait]
impl engine::Engine for Engine {
    fn name(&self) -> &'static str {
        "sqlite"
    }

    async fn start(&self) -> ToolResult<Box<dyn Server>> {
        Ok(Box::new(Files::new()?))
    }

    fn may_differ(&self, migration: &str) -> bool {
        reads_elsewhere(migration) || writes_what_changes(migration)
    }
}

/// A slice's databases, or those that slices are given a copy of.
#[derive(Debug)]
pub struct Files {
    dir: Directory,
    /// The same with its links followed, as a probe gives it.
    path: PathBuf,
}

impl Files {
    fn new() -> ToolResult<Files> {
        let dir = Directory::new("spul-sqlite-")?;
        let path = dir.path().canonicalize();
        let path = path.map_err(|e| internal(format!("no directory for SQLite's files: {e}")))?;
        Ok(Files { dir, path })
    }

    /// The file of `database`, which may not be there.
    pub fn file(&self, database: &str) -> PathBuf {
        self.path.join(format!("{database}.sqlite3"))
    }

    /// Its path, with `/` between its parts on every system.
    fn plain(&self, database: &str) -> String {
        system::plain(&self.file(database).to_string_lossy())
    }
}

#[async_trait]
impl Server for Files {
    fn url(&self, database: &str) -> String {
        self.url_in(URL, database)
    }

    fn url_in(&self, form: &str, database: &str) -> String {
        form.replace("{path}", &self.plain(database))
    }

    fn known_as(&self, database: &str) -> Option<String> {
        Some(self.plain(database))
    }

    /// There is no file until something is written to it.
    async fn create_empty(&self, _database: &str) -> ToolResult<()> {
        Ok(())
    }

    async fn apply(&self, database: &str, migration: &Path) -> ToolResult<()> {
        let (file, migration) = (self.file(database), migration.to_path_buf());
        blocking(move || apply(&file, &migration)).await
    }

    fn left(&self, database: &str) -> ToolResult<()> {
        if self.file(database).is_file() {
            return Ok(());
        }
        Err(internal(format!(
            "the command that builds database {database} left no file at the path it was given: \
             it wrote to another, or needs its variable or url to be otherwise"
        )))
    }

    /// Has what is still in its log written to the file itself.
    async fn built(&self, database: &str) -> ToolResult<()> {
        let (file, database) = (self.file(database), database.to_owned());
        blocking(move || {
            if !file.is_file() {
                return Ok(());
            }
            let settled = settle(&file);
            settled.map_err(|e| internal(format!("database {database} cannot be read: {e}")))
        })
        .await
    }

    async fn keep(self: Box<Self>) -> ToolResult<Arc<dyn Template>> {
        blocking(move || {
            let names = std::fs::read_dir(&self.path).and_then(|entries| {
                let names = entries.map(|entry| Ok(entry?.file_name()));
                names.collect::<std::io::Result<Vec<_>>>()
            });
            let mut names =
                names.map_err(|e| internal(format!("cannot read SQLite's files: {e}")))?;
            // What else a command left beside them is none of theirs.
            names.retain(|name| Path::new(name).extension().is_some_and(|e| e == "sqlite3"));
            Ok(Arc::new(Kept {
                files: *self,
                names,
            }) as Arc<dyn Template>)
        })
        .await
    }

    async fn stop(self: Box<Self>) -> ToolResult<()> {
        self.dir.remove("SQLite").await
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

/// The files that slices are given a copy of.
#[derive(Debug)]
struct Kept {
    files: Files,
    /// Those that were built.
    names: Vec<OsString>,
}

#[async_trait]
impl Template for Kept {
    async fn serve(self: Arc<Self>) -> ToolResult<Box<dyn Server>> {
        blocking(move || {
            let files = Files::new()?;
            let copied = self.names.iter().try_for_each(|name| {
                std::fs::copy(self.files.path.join(name), files.path.join(name)).map(|_| ())
            });
            copied.map_err(|e| internal(format!("cannot copy a SQLite database: {e}")))?;
            Ok(Box::new(files) as Box<dyn Server>)
        })
        .await
    }
}

async fn blocking<T: Send + 'static>(
    run: impl FnOnce() -> ToolResult<T> + Send + 'static,
) -> ToolResult<T> {
    let ran = tokio::task::spawn_blocking(run).await;
    ran.unwrap_or_else(|e| Err(internal(format!("a SQLite database: {e}"))))
}

fn apply(file: &Path, migration: &Path) -> ToolResult<()> {
    let failed = |e: String| internal(format!("migration {} failed: {e}", migration.display()));
    let sql = std::fs::read_to_string(migration).map_err(|e| failed(e.to_string()))?;
    let sql = sql.trim_start_matches('\u{feff}');
    let run = || -> rusqlite::Result<bool> {
        let db = Connection::open(file)?;
        // As every SQLite but this one has it: a migration that makes a table
        // again would otherwise delete the rows that refer to it.
        db.execute_batch("PRAGMA foreign_keys = OFF")?;
        if begins(sql) {
            db.execute_batch(sql)?;
            // Closing the file would undo what is in it.
            return Ok(db.is_autocommit());
        }
        db.execute_batch("BEGIN")?;
        db.execute_batch(sql)?;
        // Unless the file ended it.
        if !db.is_autocommit() {
            db.execute_batch("COMMIT")?;
        }
        Ok(true)
    };
    match run() {
        Ok(true) => Ok(()),
        Ok(false) => Err(failed("it begins a transaction and has no COMMIT".into())),
        Err(e) => Err(failed(e.to_string())),
    }
}

/// Whether a migration begins a transaction itself, or sets what cannot be
/// set in one.
fn begins(sql: &str) -> bool {
    let sql = sql.trim_start_matches('\u{feff}').to_lowercase();
    statements(&sql).any(|statement| {
        let mut words = statement.split_whitespace();
        match words.next() {
            // Not a trigger's, which is not at the start of a statement.
            Some("begin") => matches!(
                words.next(),
                None | Some("transaction" | "deferred" | "immediate" | "exclusive")
            ),
            Some("vacuum" | "attach" | "detach") => true,
            Some("pragma") => [
                "journal_mode",
                "synchronous",
                "temp_store",
                "wal_checkpoint",
            ]
            .iter()
            .any(|setting| statement.contains(setting)),
            _ => false,
        }
    })
}

/// The statements of `sql`, as far as `;` tells, without their comments.
fn statements(sql: &str) -> impl Iterator<Item = String> {
    let mut text = String::new();
    let mut rest = sql;
    while let Some(at) = rest.find(['-', '/', '\'', '"', '`', '[']) {
        let (before, from) = rest.split_at(at);
        text.push_str(before);
        let end = |close: &str, open: usize| {
            let after = from.get(open..).unwrap_or_default();
            after
                .find(close)
                .map_or(from.len(), |i| open + i + close.len())
        };
        let len = if from.starts_with("--") {
            text.push(' ');
            end("\n", 2)
        } else if from.starts_with("/*") {
            text.push(' ');
            end("*/", 2)
        } else if !from.starts_with(['-', '/']) {
            // A text or a name. A `;` in it ends nothing.
            let quote = if from.starts_with('[') {
                "]"
            } else {
                &from[..1]
            };
            let len = end(quote, 1);
            text.push_str(&from[..len].replace(';', " "));
            len
        } else {
            text.push_str(&from[..1]);
            1
        };
        rest = &from[len..];
    }
    text.push_str(rest);
    let statements: Vec<_> = text.split(';').map(|s| s.trim().to_owned()).collect();
    statements.into_iter().filter(|s| !s.is_empty())
}

fn settle(file: &Path) -> rusqlite::Result<()> {
    let db = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    // It reads the file, which SQLite does not by opening it. The log goes
    // as the last connection does.
    db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    db.close().map_err(|(_, e)| e)
}

/// Whether a migration, in lower case, may read more than itself.
fn reads_elsewhere(sql: &str) -> bool {
    statements(sql).any(|statement| statement.starts_with("attach"))
}

/// Whether a migration, in lower case, may write the time it runs at, or what
/// is drawn at random. A default, or a trigger or view it only defines, does
/// not.
fn writes_what_changes(sql: &str) -> bool {
    const CHANGES: [&str; 11] = [
        "'now'",
        "\"now\"",
        "'subsec",
        "current_timestamp",
        "current_date",
        "current_time",
        "random",
        "date()",
        "time()",
        "julianday()",
        "unixepoch()",
    ];
    let mut in_trigger = false;
    statements(sql).any(|statement| {
        let words: Vec<&str> = statement.split_whitespace().collect();
        if words.first() == Some(&"create") && words.iter().take(4).any(|w| *w == "trigger") {
            in_trigger = true;
        }
        if in_trigger {
            in_trigger = words != ["end"];
            return false;
        }
        let selects = || {
            let named = unquoted(&statement);
            let mut words = named.split(|c: char| !c.is_alphanumeric() && c != '_');
            words.any(|word| word == "select" || word == "values")
        };
        let defines = match words.first() {
            Some(&"create") => words.contains(&"view") || !selects(),
            Some(&"alter") => true,
            _ => false,
        };
        let packed = words.concat();
        !defines && (CHANGES.iter().any(|c| packed.contains(c)) || formats_now(&packed))
    })
}

/// A statement without its texts and its names in quotes.
fn unquoted(statement: &str) -> String {
    let mut inside = None;
    let bare = statement.chars().filter(|&c| match inside {
        Some(end) => {
            if c == end {
                inside = None;
            }
            false
        }
        None => {
            inside = match c {
                '\'' | '"' | '`' => Some(c),
                '[' => Some(']'),
                _ => None,
            };
            inside.is_none()
        }
    });
    bare.collect()
}

/// Whether a statement without its spaces has a `strftime` of no time.
fn formats_now(packed: &str) -> bool {
    let mut calls = packed.split("strftime('").skip(1);
    calls.any(|call| {
        call.split_once('\'')
            .is_some_and(|(_, rest)| rest.starts_with(')'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_migration_that_may_differ_the_next_time_is_told_apart() {
        for sql in [
            "INSERT INTO t VALUES (datetime('now'));",
            "CREATE TABLE t AS SELECT CURRENT_DATE AS day;",
            "UPDATE t SET at = unixepoch();",
            "INSERT INTO t VALUES (lower(hex(randomblob(16))));",
            "/* rows; */ ATTACH 'other.db' AS other;",
            "CREATE TRIGGER a AFTER INSERT ON t BEGIN SELECT 1; END;\nINSERT INTO t VALUES (random());",
            "CREATE TABLE t AS\nSELECT random();",
            "CREATE TABLE t AS WITH r AS(SELECT date ()) SELECT * FROM r;",
            "INSERT INTO t VALUES (unixepoch('subsec'));",
            "INSERT INTO t VALUES (strftime('%f'));",
            "INSERT INTO t VALUES (date(\"now\"));",
        ] {
            let sql = sql.to_lowercase();
            assert!(engine::Engine::may_differ(&Engine, &sql), "{sql}");
        }
        for sql in [
            "CREATE TABLE t (at TEXT DEFAULT CURRENT_TIMESTAMP, id TEXT DEFAULT (hex(randomblob(16))));",
            "ALTER TABLE t ADD at TEXT DEFAULT '';",
            "CREATE TRIGGER a AFTER INSERT ON t BEGIN\n UPDATE t SET at = datetime('now'); SELECT 1;\nEND;",
            "CREATE VIEW v AS SELECT * FROM t WHERE at > date('now');",
            "-- As of 'now'.\nINSERT INTO t VALUES ('2026-01-01');",
            "INSERT INTO t VALUES (strftime('%f', '2026-01-01'));",
            "INSERT INTO t (current_price) VALUES (1);",
            "CREATE TABLE \"values\" (kind CHECK (kind IN ('select')), at DEFAULT CURRENT_TIMESTAMP);",
        ] {
            let sql = sql.to_lowercase();
            assert!(!engine::Engine::may_differ(&Engine, &sql), "{sql}");
        }
    }

    #[test]
    fn a_migration_with_a_transaction_of_its_own_is_told_apart() {
        for sql in [
            "BEGIN;",
            "-- One.\nbegin immediate transaction; SELECT 1; COMMIT;",
            "PRAGMA journal_mode = WAL;",
            "PRAGMA synchronous = OFF; CREATE TABLE t (n);",
            "VACUUM",
            "ATTACH 'o.db' AS o; CREATE TABLE t AS SELECT * FROM o.t; DETACH o;",
            "CREATE TABLE t (n); PRAGMA wal_checkpoint;",
            "\u{feff}BEGIN; SELECT 1; COMMIT;",
            "CREATE TABLE t (\"it's\", `a--b`, [c/*d]); BEGIN; SELECT 1; COMMIT;",
        ] {
            assert!(begins(sql), "{sql}");
        }
        for sql in [
            "CREATE TRIGGER a AFTER INSERT ON t BEGIN SELECT 1; END;",
            "PRAGMA foreign_keys = OFF; CREATE TABLE begin_ (n);",
            "INSERT INTO t VALUES ('x; begin; y');",
            "SELECT 1 -- begin;",
            "CREATE TABLE t (\"a; begin; b\");",
        ] {
            assert!(!begins(sql), "{sql}");
        }
    }

    /// Something may clean up temporary files. Then they are built again.
    #[tokio::test]
    async fn a_built_file_that_is_gone_is_not_left_out_of_a_slice() {
        let files = Files::new().unwrap();
        let file = files.file("shop");
        std::fs::write(&file, "").unwrap();
        let kept = Box::new(files).keep().await.unwrap();
        assert!(kept.clone().serve().await.is_ok());
        std::fs::remove_file(file).unwrap();
        assert!(kept.serve().await.is_err());
    }
}
