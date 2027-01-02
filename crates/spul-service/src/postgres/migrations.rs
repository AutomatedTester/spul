//! What a migration for Postgres may do that makes its result differ the next
//! time.

/// Whether a migration may read more than itself: another file, a command's
/// output, another server or the environment. `sql` is in lower case. Text
/// that only looks like it costs speed.
pub(super) fn reads_elsewhere(sql: &str) -> bool {
    // psql's own commands: \i and \ir, \copy, \!, \set and \getenv.
    let commands = ["\\i", "\\copy", "\\!", "\\set", "\\getenv"];
    // The server's: functions such as pg_read_file, and foreign tables.
    let server = [
        "pg_read_",
        "pg_ls_",
        "pg_stat_file",
        "lo_import",
        "foreign table",
        "foreign schema",
        "dblink",
    ];
    if commands.iter().chain(&server).any(|c| sql.contains(c)) {
        return true;
    }
    // COPY from a file or a program, not the rows that follow it.
    sql.split(';').any(|statement| {
        let words: Vec<&str> = statement.split_whitespace().collect();
        let from = |w: &[&str]| w[0] == "from" && (w[1].contains('\'') || w[1] == "program");
        words.contains(&"copy")
            && (words.windows(2).any(from) || words.iter().any(|w| w.starts_with("from'")))
    })
}

/// Whether a migration, in lower case, may write the time it runs at. A
/// column's default, or a function it only defines, does not.
pub(super) fn writes_the_time(sql: &str) -> bool {
    let times = [
        "now()",
        "current_date",
        "current_time",
        "localtime",
        "_timestamp()",
        "timeofday",
        "'now'",
        "'today'",
        "'tomorrow'",
        "'yesterday'",
    ];
    let mut run = String::new();
    for line in sql.lines().filter(|l| !l.trim_start().starts_with("--")) {
        run.push_str(line);
        run.push('\n');
    }
    // The body of a function is between a pair of $$, as a DO block's is.
    let mut kept = String::new();
    for (i, part) in run.split("$$").enumerate() {
        let before = kept.rsplit(';').next().unwrap_or_default();
        let defined = before.contains("function") || before.contains("procedure");
        if i % 2 == 0 || !defined {
            kept.push_str(part);
        }
    }
    kept.split(';').any(|statement| {
        let start = statement.trim_start();
        let shapes = start.starts_with("create table") || start.starts_with("alter table");
        let defines = shapes && !statement.contains("select");
        !defines && times.iter().any(|time| statement.contains(time))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_migration_that_reads_more_than_itself_is_told_apart() {
        for sql in [
            "\\i seed.sql",
            "SELECT 1; \\ir ../seed.sql",
            "\\copy t from 'rows.csv'",
            "\\set today `date`",
            "COPY t (a, b)\n  FROM '/srv/rows.csv' WITH (FORMAT csv);",
            "copy t from program 'curl x';",
            "INSERT INTO t VALUES (pg_read_file('/etc/hostname'));",
            "COPY t FROM'/srv/rows.csv'",
            "CREATE FOREIGN TABLE f (n int) SERVER files;",
        ] {
            assert!(reads_elsewhere(&sql.to_lowercase()), "{sql}");
        }
        for sql in [
            "CREATE TABLE copies (n int);",
            "COPY t (a) FROM stdin;\n1\n\\.\n",
            "\\restrict abc\nSELECT 1;",
            "INSERT INTO t SELECT a FROM u;",
        ] {
            assert!(!reads_elsewhere(&sql.to_lowercase()), "{sql}");
        }
    }

    #[test]
    fn a_migration_that_writes_the_time_is_told_apart() {
        for sql in [
            "INSERT INTO t VALUES (now() + interval '1 hour');",
            "CREATE TABLE t AS SELECT CURRENT_DATE AS day;",
            "DO $$ BEGIN UPDATE t SET at = now(); END $$;",
            "INSERT INTO t VALUES ('today');",
        ] {
            assert!(writes_the_time(&sql.to_lowercase()), "{sql}");
        }
        for sql in [
            "-- Orders.\nCREATE TABLE t (at timestamptz DEFAULT now());",
            "ALTER TABLE t ADD at timestamptz DEFAULT CURRENT_TIMESTAMP;",
            "CREATE FUNCTION touch() RETURNS trigger AS $$ BEGIN NEW.at = now(); \
             RETURN NEW; END $$ LANGUAGE plpgsql;",
            "INSERT INTO t VALUES ('2026-01-01');",
        ] {
            assert!(!writes_the_time(&sql.to_lowercase()), "{sql}");
        }
    }
}
