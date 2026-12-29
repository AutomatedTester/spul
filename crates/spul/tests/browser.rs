//! Where `spul` gets its browser from when no variable and nothing on
//! `PATH` says: Selenium Manager.
#![cfg(unix)]

use std::{
    io::{BufRead, BufReader},
    path::Path,
    process::{Command, Stdio},
};

/// Makes a Selenium Manager that runs `script`. Another process writes it: a
/// program that this one has open to write cannot run in a child that
/// another test starts meanwhile.
fn fake(manager: &Path, script: &str) {
    let write = "printf '#!/bin/sh\n%s\n' \"$1\" > \"$0\" && chmod +x \"$0\"";
    let status = Command::new("sh")
        .args(["-c", write])
        .args([manager.as_os_str(), script.as_ref()])
        .status();
    assert!(status.unwrap().success());
}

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
    fake(&manager, &format!("echo '{answer}'"));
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

#[test]
fn stopping_spul_stops_a_download() {
    let dir = tempfile::tempdir().unwrap();
    let manager = dir.path().join("selenium-manager");
    let pid = dir.path().join("pid");
    let made = Command::new("mkfifo").arg(&pid).status().unwrap();
    assert!(made.success());
    fake(
        &manager,
        &format!("echo $$ > '{}'\nexec /bin/sleep 300", pid.display()),
    );
    let mut spul = session_new(dir.path())
        .env("SE_MANAGER_PATH", &manager)
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // Comes once Selenium Manager runs.
    let mut downloading = String::new();
    BufReader::new(std::fs::File::open(&pid).unwrap())
        .read_line(&mut downloading)
        .unwrap();
    let stop = Command::new("kill").arg(spul.id().to_string()).status();
    assert!(stop.unwrap().success());
    assert_eq!(spul.wait().unwrap().code(), Some(143));
    let left = Command::new("kill")
        .args(["-0", downloading.trim()])
        .stderr(Stdio::null())
        .status()
        .unwrap();
    // One that has ended may stay a moment, as nobody has asked how.
    let zombie = std::fs::read_to_string(format!("/proc/{}/stat", downloading.trim()))
        .is_ok_and(|stat| stat.contains(") Z "));
    assert!(!left.success() || zombie, "{downloading} still runs");
}
