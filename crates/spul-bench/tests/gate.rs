//! What a pull request is told of its speed, from the outside: the exit code
//! CI goes by, and the report people read.

use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
};

use tempfile::TempDir;

/// A checkout with budgets of its own: `size` is exact, and `edit` is
/// compared and blocks.
fn checkout(limit: u32) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let write = |path: &str, text: &str| {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        "budgets.toml",
        &format!(
            "[budgets.size]\nmeasures = \"A\"\nunit = \"bytes\"\ngate = \"exact\"\nlimit = {limit}\n\n\
             [budgets.edit]\nmeasures = \"B\"\nsample = \"npm\"\nunit = \"ms\"\ngate = \"compared\"\nmargin = 0.5\n"
        ),
    );
    write(
        "crates/spul-bench/measures.toml",
        "[size]\nkind = \"size\"\nfiles = [\"probe.js\"]\n\n\
         [edit]\nkind = \"edit\"\nsample = \"npm\"\nfile = \"price/price.js\"\n\
         find = \"EDITION = 0\"\nreplace = \"EDITION = {n}\"\ntests = \"npm:@sample/price\"\n",
    );
    write("probe.js", "12345678");
    let sample = "crates/spul-bench/samples/npm";
    let ours = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/npm");
    for file in [
        "package.json",
        "spul.toml",
        "price/package.json",
        "price/price.js",
        "price/price.test.js",
    ] {
        let text = std::fs::read_to_string(ours.join(file)).unwrap();
        write(&format!("{sample}/{file}"), &text);
    }
    let git = |args: &[&str]| {
        let done = Command::new("git")
            .args(["-c", "user.name=a", "-c", "user.email=a@example.test"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(dir.path())
            .status();
        assert!(done.unwrap().success());
    };
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&["commit", "-qm", "a checkout"]);
    dir
}

/// Compares two checkouts, and gives what it said and the report it wrote.
fn compare(budget: &str, ours: (&Path, &Path), base: (&Path, &Path)) -> (Output, String) {
    let report = tempfile::NamedTempFile::new().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spul-bench"))
        .args(["compare", budget])
        .args([Path::new("--repo"), ours.0, Path::new("--spul"), ours.1])
        .args([
            Path::new("--base"),
            base.0,
            Path::new("--base-spul"),
            base.1,
        ])
        .arg("--report")
        .arg(report.path())
        .output()
        .unwrap();
    let said = std::fs::read_to_string(report.path()).unwrap();
    (out, said)
}

/// The size of the probe is read without running anything, so any file does
/// for a spul.
fn size_against(limit: u32) -> (Option<i32>, String) {
    let any = Path::new(env!("CARGO_BIN_EXE_spul-bench"));
    let (ours, base) = (checkout(limit), checkout(limit));
    let (out, report) = compare("size", (ours.path(), any), (base.path(), any));
    (out.status.code(), report)
}

#[test]
fn an_exact_number_over_its_limit_fails() {
    let (code, report) = size_against(7);
    assert_eq!(code, Some(1), "{report}");
    assert!(
        report.contains("| size | FAIL | 8 bytes | limit 7 bytes |"),
        "{report}"
    );
}

#[test]
fn an_exact_number_under_its_limit_passes_and_asks_for_a_lower_one() {
    let (code, report) = size_against(9);
    assert_eq!(code, Some(0), "{report}");
    assert!(report.contains("Lower its limit"), "{report}");
    let (code, report) = size_against(8);
    assert_eq!(code, Some(0), "{report}");
    assert!(!report.contains("Lower its limit"), "{report}");
}

/// Makes the exact `size` of a checkout a compared one.
fn hold_size_against_its_base(checkout: &Path) {
    let budgets = checkout.join("budgets.toml");
    let text = std::fs::read_to_string(&budgets).unwrap();
    let text = text.replace("\"exact\"\n", "\"compared\"\nmargin = 0.5\n");
    std::fs::write(&budgets, text).unwrap();
}

/// What grows with most changes can be held against its base. Its size is as
/// sure from one look as from many, so the answer is never unclear.
#[test]
fn a_compared_size_fails_past_its_margin_and_its_limit_is_for_the_night() {
    let any = Path::new(env!("CARGO_BIN_EXE_spul-bench"));
    for (probe, code, answer) in [
        ("12345678901", 0, "| size | pass | 11 bytes | margin 50% |"),
        (
            "1234567890123",
            1,
            "| size | FAIL | 13 bytes | margin 50% |",
        ),
        ("1234", 0, "| size | pass | 4 bytes | margin 50% |"),
    ] {
        let (ours, base) = (checkout(7), checkout(7));
        hold_size_against_its_base(ours.path());
        hold_size_against_its_base(base.path());
        std::fs::write(ours.path().join("probe.js"), probe).unwrap();
        let (out, report) = compare("size", (ours.path(), any), (base.path(), any));
        assert_eq!(out.status.code(), Some(code), "{report}{out:?}");
        assert!(report.contains(answer), "{report}");
    }
}

#[test]
fn a_size_is_compared_when_the_change_adds_a_file_to_it() {
    let any = Path::new(env!("CARGO_BIN_EXE_spul-bench"));
    let (ours, base) = (checkout(7), checkout(7));
    hold_size_against_its_base(ours.path());
    hold_size_against_its_base(base.path());
    let measures = ours.path().join("crates/spul-bench/measures.toml");
    let text = std::fs::read_to_string(&measures).unwrap();
    let text = text.replace("\"probe.js\"", "\"probe.js\", \"more.js\"");
    std::fs::write(&measures, text).unwrap();
    std::fs::write(ours.path().join("more.js"), "12").unwrap();
    let (out, report) = compare("size", (ours.path(), any), (base.path(), any));
    assert_eq!(out.status.code(), Some(0), "{report}{out:?}");
    assert!(report.contains("| size | pass | 10 bytes |"), "{report}");
    assert!(report.contains("from 8 bytes"), "{report}");
}

/// The binary SPUL_BIN names; none, and the test is skipped, when nothing
/// does. CI always names one.
fn spul() -> Option<PathBuf> {
    let binary = std::env::var_os("SPUL_BIN").map(PathBuf::from);
    if binary.is_none() {
        assert!(
            std::env::var_os("SPUL_REQUIRE_BROWSER").is_none(),
            "SPUL_BIN is not set"
        );
        eprintln!("skipped: SPUL_BIN names no spul to measure");
    }
    binary
}

/// A program at `name` in `bin`: a script for sh, or for cmd.exe on Windows.
fn program(bin: &Path, name: &str, sh: &str, cmd: &str) -> PathBuf {
    let (name, text) = match cfg!(windows) {
        true => (format!("{name}.cmd"), format!("@echo off\r\n{cmd}\r\n")),
        false => (name.to_owned(), format!("#!/bin/sh\n{sh}\n")),
    };
    let path = bin.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, text).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    path
}

/// `spul` by another name: a debug build would be refused, though nothing is
/// timed here for its own sake.
fn wrapped(bin: &Path, spul: &Path) -> PathBuf {
    let spul = spul.display();
    program(
        bin,
        "same",
        &format!("exec '{spul}' \"$@\""),
        &format!("\"{spul}\" %*"),
    )
}

#[test]
fn a_slower_edit_fails_and_the_same_one_does_not() {
    let Some(spul) = spul() else { return };
    let bin = tempfile::tempdir().unwrap();
    let same = wrapped(bin.path(), &spul);
    // A spul whose every npm command starts half a second late.
    let path = std::env::var("PATH").unwrap();
    program(
        bin.path(),
        "late/npm",
        &format!("sleep 0.5\nPATH='{path}' exec npm \"$@\""),
        // Without a console there is no `timeout`; a second ping is a second later.
        &format!("ping -n 2 127.0.0.1 >nul\r\nset \"PATH={path}\"\r\nnpm %*"),
    );
    let late = bin.path().join("late");
    let (late, spul) = (late.display(), spul.display());
    let slow = program(
        bin.path(),
        "slow",
        &format!("PATH='{late}':\"$PATH\" exec '{spul}' \"$@\""),
        &format!("set \"PATH={late};%PATH%\"\r\n\"{spul}\" %*"),
    );
    let (ours, base) = (checkout(8), checkout(8));
    let (out, report) = compare("edit", (ours.path(), &slow), (base.path(), &same));
    assert_eq!(out.status.code(), Some(1), "{report}{out:?}");
    assert!(report.contains("| edit | FAIL |"), "{report}");
    // Another test may slow the machine enough to be unclear, never to fail.
    let (out, report) = compare("edit", (ours.path(), &same), (base.path(), &same));
    assert_eq!(out.status.code(), Some(0), "{report}{out:?}");
    assert!(!report.contains("tool error"), "{report}");
}

/// A base that has the budget and cannot be measured has let the change
/// through unseen. One from before the budget has nothing to compare with.
#[test]
fn a_base_that_cannot_be_measured_is_an_error_unless_the_budget_is_new() {
    let Some(spul) = spul() else { return };
    let bin = tempfile::tempdir().unwrap();
    let same = wrapped(bin.path(), &spul);
    let broken = &program(bin.path(), "broken", "exit 1", "exit /b 1");
    let (ours, base) = (checkout(8), checkout(8));
    let (out, report) = compare("edit", (ours.path(), &same), (base.path(), broken));
    assert_eq!(out.status.code(), Some(3), "{report}{out:?}");
    assert!(report.contains("| edit | TOOL ERROR |"), "{report}");
    std::fs::remove_file(base.path().join("budgets.toml")).unwrap();
    let (out, report) = compare("edit", (ours.path(), &same), (base.path(), broken));
    assert_eq!(out.status.code(), Some(0), "{report}{out:?}");
    assert!(report.contains("| edit | not judged |"), "{report}");
}

#[test]
fn a_budget_that_blocks_without_a_margin_is_refused() {
    let any = Path::new(env!("CARGO_BIN_EXE_spul-bench"));
    let (ours, base) = (checkout(8), checkout(8));
    let budgets = ours.path().join("budgets.toml");
    let text = std::fs::read_to_string(&budgets).unwrap();
    std::fs::write(&budgets, text.replace("margin = 0.5\n", "")).unwrap();
    let (out, _) = compare("size", (ours.path(), any), (base.path(), any));
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        said.contains("budgets.edit") && said.contains("margin"),
        "{said}"
    );
}
