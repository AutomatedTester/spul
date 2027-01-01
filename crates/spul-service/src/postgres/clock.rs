//! The time that SQL reads in a slice's databases (`spec/services.md`, "The
//! database's clock"): the session's, in place of the machine's.

use std::io;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use spul_protocol::tool::ToolResult;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::time::timeout;

use super::{internal, Postgres};
use crate::engine::{Clock, Server};

/// How long a database has to take a new time.
const SET_TIMEOUT: Duration = Duration::from_secs(10);

/// Puts functions that read `spul_clock` in the place of Postgres's own,
/// which give the time while it is empty. Postgres calls its own by number,
/// so new bodies for them would go unread: they are renamed instead, and
/// the new ones take their names.
///
/// The table is unlogged so that an app's `FOR ALL TABLES` publication leaves
/// it out, and its grant is written down as one Postgres came with, so that
/// `pg_dump` does too.
pub(super) const INSTALL: &str = "
BEGIN;
SET LOCAL allow_system_table_mods = on;
CREATE UNLOGGED TABLE pg_catalog.spul_clock (
  now timestamptz NOT NULL,
  one boolean PRIMARY KEY DEFAULT true CHECK (one)
);
GRANT SELECT ON pg_catalog.spul_clock TO PUBLIC;
INSERT INTO pg_catalog.pg_init_privs (objoid, classoid, objsubid, privtype, initprivs)
  SELECT oid, 'pg_catalog.pg_class'::regclass, 0, 'i', relacl FROM pg_catalog.pg_class
  WHERE oid = 'pg_catalog.spul_clock'::regclass;
ALTER FUNCTION pg_catalog.now() RENAME TO spul_real_now;
ALTER FUNCTION pg_catalog.transaction_timestamp() RENAME TO spul_real_transaction_timestamp;
ALTER FUNCTION pg_catalog.statement_timestamp() RENAME TO spul_real_statement_timestamp;
ALTER FUNCTION pg_catalog.clock_timestamp() RENAME TO spul_real_clock_timestamp;
CREATE FUNCTION pg_catalog.now() RETURNS timestamptz
  LANGUAGE sql STABLE PARALLEL SAFE COST 1 AS
  'SELECT coalesce((SELECT now FROM pg_catalog.spul_clock), pg_catalog.spul_real_now())';
CREATE FUNCTION pg_catalog.transaction_timestamp() RETURNS timestamptz
  LANGUAGE sql STABLE PARALLEL SAFE COST 1 AS
  'SELECT coalesce((SELECT now FROM pg_catalog.spul_clock), pg_catalog.spul_real_transaction_timestamp())';
CREATE FUNCTION pg_catalog.statement_timestamp() RETURNS timestamptz
  LANGUAGE sql STABLE PARALLEL SAFE COST 1 AS
  'SELECT coalesce((SELECT now FROM pg_catalog.spul_clock), pg_catalog.spul_real_statement_timestamp())';
CREATE FUNCTION pg_catalog.clock_timestamp() RETURNS timestamptz
  LANGUAGE sql VOLATILE PARALLEL SAFE COST 1 AS
  'SELECT coalesce((SELECT now FROM pg_catalog.spul_clock), pg_catalog.spul_real_clock_timestamp())';
COMMIT;";

/// The settings Spul's own connections have, whatever an app sets for its
/// database.
const OPTIONS: &str = "-c role=none -c default_transaction_read_only=off \
                       -c default_transaction_isolation=read\\ committed";

/// Rewrites each default, of a column or a domain, that is one of SQL's
/// keywords for the time to a call of `now()`: Postgres reads its own clock
/// for a keyword. The default's text is taken apart into quoted text, quoted
/// names, words with their precision, and the rest, so that only a keyword is
/// replaced. An app's own event triggers do not hear of it.
const REWRITE: &str = r#"
SET session_replication_role = replica;
CREATE FUNCTION pg_temp.follow(expr text) RETURNS text LANGUAGE sql AS $spul$
  SELECT string_agg(
    CASE keyword
      WHEN 'CURRENT_DATE' THEN '(pg_catalog.now())::date'
      WHEN 'CURRENT_TIMESTAMP'
        THEN '(pg_catalog.now())::timestamp' || digits || ' with time zone'
      WHEN 'CURRENT_TIME'
        THEN '(pg_catalog.now())::time' || digits || ' with time zone'
      WHEN 'LOCALTIMESTAMP' THEN '(pg_catalog.now())::timestamp' || digits
      WHEN 'LOCALTIME' THEN '((pg_catalog.now())::timestamp)::time' || digits
      ELSE part
    END, '' ORDER BY nth)
  FROM (
    SELECT nth, m[1] AS part,
      regexp_replace(m[1], '\(\d+\)$', '') AS keyword,
      coalesce(substring(m[1] FROM '\(\d+\)$'), '') AS digits
    FROM regexp_matches(expr,
      '(''(?:[^'']|'''')*''|"(?:[^"]|"")*"|\w+(?:\(\d+\))?|.)', 'g')
      WITH ORDINALITY AS t(m, nth)
  ) parts
$spul$;
DO $spul$
DECLARE
  change text;
BEGIN
  FOR change IN
    WITH defaults AS (
      SELECT format('TABLE ONLY %s ALTER COLUMN %I', d.adrelid::regclass, a.attname) AS its,
        pg_get_expr(d.adbin, d.adrelid) AS expr
      FROM pg_attrdef d
      JOIN pg_attribute a ON a.attrelid = d.adrelid AND a.attnum = d.adnum
      WHERE a.attgenerated = ''
      UNION ALL
      SELECT format('DOMAIN %s', oid::regtype), pg_get_expr(typdefaultbin, 0)
      FROM pg_type WHERE typtype = 'd' AND typdefaultbin IS NOT NULL
    )
    SELECT format('ALTER %s SET DEFAULT %s', its, pg_temp.follow(expr)) FROM defaults
    WHERE expr ~ '(CURRENT_|LOCAL)(DATE|TIME)' AND expr <> pg_temp.follow(expr)
  LOOP
    EXECUTE change;
  END LOOP;
END
$spul$"#;

impl Postgres {
    /// Has the defaults in `database` that read the time by a keyword read
    /// it by a function, once the database is built.
    pub(crate) async fn follow_the_clock(&self, database: &str) -> ToolResult<()> {
        let what = "having its defaults follow the session's clock";
        let mut psql = self.psql(database);
        psql.env("PGOPTIONS", OPTIONS);
        self.statement(psql, REWRITE, &format!("database {database}: {what}"))
            .await
            .map(drop)
    }
}

/// Sets the time that some databases of a server read. It keeps a connection
/// to each until it rests, since a clock may stop thousands of times on its
/// way.
#[derive(Debug)]
pub struct DatabaseClock(Vec<Hand>);

/// The clock of one database.
#[derive(Debug)]
struct Hand {
    database: String,
    psql: PathBuf,
    url: String,
    open: Option<Connection>,
}

/// A `psql` that waits for statements.
#[derive(Debug)]
struct Connection {
    psql: Child,
    asked: ChildStdin,
    answers: Lines<BufReader<ChildStdout>>,
}

impl DatabaseClock {
    pub(crate) fn new(
        postgres: &Postgres,
        databases: impl Iterator<Item = String>,
    ) -> DatabaseClock {
        let hand = |database: String| Hand {
            psql: postgres.bin.join("psql"),
            url: postgres.url(&database),
            database,
            open: None,
        };
        DatabaseClock(databases.map(hand).collect())
    }

    /// Sets the time every statement from now on reads, in milliseconds since
    /// 1970. A database that does not take it is a tool error.
    pub async fn set(&mut self, now_ms: f64) -> ToolResult<()> {
        let set = self.0.iter_mut().map(|hand| hand.set(now_ms));
        let set = futures_util::future::join_all(set).await;
        set.into_iter().collect()
    }

    /// Lets go of the databases: while something is connected to one, no app
    /// can drop, rename or copy it.
    pub fn rest(&mut self) {
        for hand in &mut self.0 {
            hand.open = None;
        }
    }
}

#[async_trait]
impl Clock for DatabaseClock {
    async fn set(&mut self, now_ms: f64) -> ToolResult<()> {
        DatabaseClock::set(self, now_ms).await
    }

    fn rest(&mut self) {
        DatabaseClock::rest(self);
    }
}

impl Hand {
    async fn set(&mut self, now_ms: f64) -> ToolResult<()> {
        let sql = format!(
            "INSERT INTO pg_catalog.spul_clock VALUES (pg_catalog.to_timestamp({now_ms} / 1000.0)) \
             ON CONFLICT (one) DO UPDATE SET now = excluded.now RETURNING 'set';\n"
        );
        if let Some(mut open) = self.open.take() {
            // An app may have cut the connection: then a new one is made.
            if open.ask(&sql).await.is_ok() {
                self.open = Some(open);
                return Ok(());
            }
        }
        let mut open = self.connect().map_err(|e| self.failed(&e.to_string()))?;
        match open.ask(&sql).await {
            Ok(()) => self.open = Some(open),
            // The app has dropped it. It has a time again once it is back.
            Err(why) if why.contains(&self.missing()) => {}
            Err(why) => return Err(self.failed(&why)),
        }
        Ok(())
    }

    /// What Postgres says when the database is not there.
    fn missing(&self) -> String {
        format!("database \"{}\" does not exist", self.database)
    }

    fn failed(&self, why: &str) -> spul_protocol::tool::ToolError {
        internal(format!(
            "cannot set the time in database {}: {why}",
            self.database
        ))
    }

    fn connect(&self) -> io::Result<Connection> {
        let mut psql = Command::new(&self.psql)
            .args(["--no-psqlrc", "--quiet", "--set=ON_ERROR_STOP=1"])
            .args(["--tuples-only", "--no-align", "--dbname", &self.url])
            .env("PGOPTIONS", OPTIONS)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let asked = psql.stdin.take().expect("piped");
        let answers = BufReader::new(psql.stdout.take().expect("piped")).lines();
        Ok(Connection {
            psql,
            asked,
            answers,
        })
    }
}

impl Connection {
    /// Runs `sql`, or says why it could not.
    async fn ask(&mut self, sql: &str) -> Result<(), String> {
        let asked = async {
            self.asked.write_all(sql.as_bytes()).await?;
            self.asked.flush().await?;
            self.answers.next_line().await
        };
        match timeout(SET_TIMEOUT, asked).await {
            Err(_) => Err(format!("no answer in {SET_TIMEOUT:?}")),
            Ok(Ok(Some(line))) if line.trim() == "set" => Ok(()),
            // It ends at an error, and says which.
            Ok(_) => {
                let mut said = String::new();
                if let Some(stderr) = self.psql.stderr.as_mut() {
                    let read = stderr.read_to_string(&mut said);
                    let _ = timeout(SET_TIMEOUT, read).await;
                }
                Err(said.trim_end().to_owned())
            }
        }
    }
}
