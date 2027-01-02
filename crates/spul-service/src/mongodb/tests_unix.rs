//! What is said of a server that dies each time, for which a shell script
//! stands in.

use std::os::unix::fs::PermissionsExt;

use super::*;

/// Why there is no server where `script` is `mongod`.
async fn why(script: &str) -> String {
    let programs = tempfile::tempdir().unwrap();
    let program = programs.path().join("mongod");
    std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let dir = Directory::new("spul-mongodb-").unwrap();
    let server = Mongodb::on(program, dir, Data::Empty, true).await;
    server.unwrap_err().to_string()
}

#[tokio::test]
async fn the_first_of_the_tries_that_died_says_why() {
    let why =
        why(r#"echo start >> "$0.starts"; wc -l < "$0.starts" | sed 's/ *//; s/$/. try/'; exit 1"#)
            .await;
    assert!(why.contains("1. try") && !why.contains("3. try"), "{why}");
}

#[tokio::test]
async fn a_later_try_that_fails_in_another_way_does_not_hide_the_first() {
    let why = why(r#"rm "$0"; echo 'the first died'; exit 1"#).await;
    assert!(why.contains("no MongoDB found"), "{why}");
    assert!(why.contains("the first died"), "{why}");
}
