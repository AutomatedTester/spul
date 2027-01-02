//! What a migration for MySQL or MariaDB may do that makes its result differ
//! the next time. The text is in lower case, and text that only looks like it
//! costs speed.

use std::borrow::Cow;

/// Whether a migration may read more than itself: another file, or a
/// command's output.
pub(super) fn reads_elsewhere(sql: &str) -> bool {
    let read = ["load_file", "\\. ", "\\! "];
    let load = |words: &[&str]| matches!(words, ["load", "data" | "xml"]);
    let words: Vec<&str> = sql.split_whitespace().collect();
    let client = |line: &str| {
        let word = line.split_whitespace().next();
        matches!(word, Some("source" | "system"))
    };
    read.iter().any(|r| sql.contains(r)) || words.windows(2).any(load) || sql.lines().any(client)
}

/// Whether a migration may write the time it runs at. A column's default, or
/// a trigger or function it only defines, does not, but a procedure that it
/// calls may.
pub(super) fn writes_the_time(sql: &str) -> bool {
    let times = [
        "now(",
        "sysdate(",
        "curdate(",
        "curtime(",
        "current_date",
        "current_time",
        "localtime",
        "utc_date",
        "utc_time",
        "unix_timestamp()",
    ];
    statements(sql).iter().any(|statement| {
        let words: Vec<&str> = statement.split_whitespace().collect();
        let shapes = matches!(words[..], ["create" | "alter", ..]);
        let table = words.iter().take(5).any(|word| *word == "table");
        let defines = shapes && !(table && statement.contains("select"));
        let bare = words.concat();
        let calls = words.first() == Some(&"call");
        calls || (!defines && times.iter().any(|time| bare.contains(time)))
    })
}

/// `sql` without its comments. A dump has what only some servers know in
/// comments that they read, which stays.
fn without_comments(sql: &str) -> String {
    let lines = sql.lines().filter(|line| {
        let start = line.trim_start();
        !start.starts_with("--") && !start.starts_with('#')
    });
    let sql = lines.collect::<Vec<_>>().join("\n");
    let (mut kept, mut rest) = (String::new(), Cow::from(&sql));
    while let Some((before, after)) = rest.split_once("/*") {
        kept.push_str(before);
        kept.push(' ');
        let read = after.strip_prefix('m').unwrap_or(after).strip_prefix('!');
        rest = match (read, after.split_once("*/")) {
            (Some(read), _) => {
                let read = read.trim_start_matches(|c: char| c.is_ascii_digit());
                read.replacen("*/", " ", 1).into()
            }
            (None, Some((_, rest))) => rest.to_owned().into(),
            // Text that only looks like one.
            (None, None) => after.to_owned().into(),
        };
    }
    kept + &rest
}

/// The statements of `sql`, without its comments. A client
/// takes `delimiter` to say what ends one from there on, for a body that has
/// statements of its own.
fn statements(sql: &str) -> Vec<String> {
    let mut found = vec![String::new()];
    let mut ends = ";".to_owned();
    for line in without_comments(sql).lines() {
        if let Some(end) = line.trim_start().strip_prefix("delimiter ") {
            ends = end.trim().to_owned();
            found.push(String::new());
            continue;
        }
        let mut parts = line.split(ends.as_str());
        let last = found.last_mut().expect("never empty");
        last.push_str(parts.next().unwrap_or_default());
        last.push('\n');
        found.extend(parts.map(|part| format!("{part}\n")));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_migration_that_reads_more_than_itself_is_told_apart() {
        for sql in [
            "SOURCE seed.sql",
            "SELECT 1;\n  source ../seed.sql;",
            "\\. seed.sql",
            "LOAD DATA LOCAL INFILE 'rows.csv' INTO TABLE t;",
            "INSERT INTO t VALUES (LOAD_FILE('/etc/hostname'));",
            "system date",
            "LOAD  DATA\nINFILE 'rows.csv' INTO TABLE t;",
        ] {
            assert!(reads_elsewhere(&sql.to_lowercase()), "{sql}");
        }
        for sql in [
            "CREATE TABLE sources (source text);",
            "INSERT INTO t SELECT source FROM u;",
        ] {
            assert!(!reads_elsewhere(&sql.to_lowercase()), "{sql}");
        }
    }

    #[test]
    fn a_migration_that_writes_the_time_is_told_apart() {
        for sql in [
            "INSERT INTO t VALUES (NOW() + INTERVAL 1 HOUR);",
            "CREATE TABLE t AS SELECT CURRENT_DATE AS day;",
            "UPDATE t SET at = CURRENT_TIMESTAMP(3);",
            "/* Create default users */ INSERT INTO t VALUES (NOW());",
            "/*!50001 CREATE VIEW v AS SELECT 1 */; INSERT INTO t VALUES (NOW());",
            "CREATE OR REPLACE TABLE t AS SELECT NOW() AS at;",
            "INSERT INTO t VALUES (UNIX_TIMESTAMP( ));",
            "CREATE PROCEDURE seed() INSERT INTO t VALUES (NOW()); CALL seed();",
            "SET @now = UTC_TIMESTAMP(); INSERT INTO t VALUES (@now);",
            "DELIMITER //\nCREATE TRIGGER a BEFORE INSERT ON t FOR EACH ROW SET NEW.at = NOW()//\n\
             DELIMITER ;\nINSERT INTO t VALUES (NOW());",
        ] {
            assert!(writes_the_time(&sql.to_lowercase()), "{sql}");
        }
        for sql in [
            "-- Orders, as of now().\nCREATE TABLE t (at datetime DEFAULT CURRENT_TIMESTAMP);",
            "ALTER TABLE t ADD at datetime DEFAULT NOW() ON UPDATE NOW();",
            "CREATE TABLE t (at datetime(6) DEFAULT CURRENT_TIMESTAMP(6));\n\
             INSERT INTO t VALUES ('2026-01-01');",
            "DELIMITER $$\nCREATE PROCEDURE touch() BEGIN UPDATE t SET at = NOW(); \
             SELECT 1; END$$\nDELIMITER ;",
            "/*!50001 CREATE VIEW v AS SELECT NOW() AS at */;",
        ] {
            assert!(!writes_the_time(&sql.to_lowercase()), "{sql}");
        }
    }
}
