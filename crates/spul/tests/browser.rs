//! Where `spul` gets its browser from when no variable and nothing on
//! `PATH` says: Selenium Manager.
#![cfg(unix)]

use std::{os::unix::fs::PermissionsExt, path::Path, process::Command};

/// `spul session new` in `dir`, on a machine with no browser that Spul can
/// find for itself.
fn session_new(dir: &Path) -> Command {
    std::fs::write(dir.join("spul.toml"), "").unwrap();
    let mut spul = Command::new(env!("CARGO_BIN_EXE_spul"));
    spul.args(["session", "new"]).current_dir(dir);
    for name in [
        "SPUL_CAPABILITIES",
        "SPUL_RECORD_TAPES",
        "SPUL_BROWSER",
        "SPUL_CHROMEDRIVER",
        "SPUL_CHROME",
        "SE_MANAGER_PATH",
    ] {
        spul.env_remove(name);
    }
    spul.env("PATH", dir.join("nothing-here"));
    spul
}

#[test]
fn selenium_manager_is_asked_for_a_browser_and_what_it_says_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let manager = dir.path().join("selenium-manager");
    let answer = r#"{"result": {"code": 65, "message": "the network is down"}}"#;
    std::fs::write(&manager, format!("#!/bin/sh\necho '{answer}'\n")).unwrap();
    std::fs::set_permissions(&manager, std::fs::Permissions::from_mode(0o755)).unwrap();
    let out = session_new(dir.path())
        .env("SE_MANAGER_PATH", &manager)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("the network is down"), "{err}");
}

#[test]
fn without_selenium_manager_the_error_names_the_variables() {
    let dir = tempfile::tempdir().unwrap();
    let out = session_new(dir.path()).output().unwrap();
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("SPUL_CHROMEDRIVER"), "{err}");
}
