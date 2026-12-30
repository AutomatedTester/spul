//! Every error code has a page in `docs/errors`, and the example on each
//! page gives its code.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use spul_protocol::codes::ErrorCode;

fn docs() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/errors")
}

/// `spul`, with none of the settings of who runs these tests.
fn spul(args: &[String], dir: &Path) -> Command {
    let mut spul = Command::new(env!("CARGO_BIN_EXE_spul"));
    spul.args(args).current_dir(dir);
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("SPUL_") {
            spul.env_remove(name);
        }
    }
    spul.env_remove("SE_MANAGER_PATH");
    spul
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn explain(args: &[&str]) -> Output {
    let args: Vec<String> = [&["explain"], args]
        .concat()
        .iter()
        .map(|a| a.to_string())
        .collect();
    spul(&args, Path::new(".")).output().unwrap()
}

/// The fenced blocks under a page's `## Example`: what follows the fence,
/// and the text inside.
fn example(page: &str) -> Vec<(String, String)> {
    let section = page
        .split("\n## ")
        .find_map(|s| s.strip_prefix("Example\n"))
        .expect("the page has an Example");
    let mut blocks = Vec::new();
    let mut lines = section.lines();
    while let Some(line) = lines.next() {
        if let Some(info) = line.strip_prefix("```") {
            let body: Vec<&str> = lines.by_ref().take_while(|l| *l != "```").collect();
            blocks.push((info.to_string(), body.join("\n") + "\n"));
        }
    }
    blocks
}

/// The words of a command, where double quotes keep spaces.
fn words(line: &str) -> Vec<String> {
    line.split('"')
        .enumerate()
        .flat_map(|(i, part)| match i % 2 {
            1 => vec![part.to_string()],
            _ => part.split_whitespace().map(str::to_string).collect(),
        })
        .collect()
}

/// Runs the example of `code`'s page in an empty directory. `setup` gives
/// what the page says in words, such as a variable to set. Checks that the
/// last command's answer has the code.
fn example_gives(code: ErrorCode, setup: impl Fn(&mut Command, &Path)) {
    let page = std::fs::read_to_string(docs().join(format!("{code}.md")))
        .unwrap()
        .replace("\r\n", "\n");
    let dir = tempfile::tempdir().unwrap();
    let mut commands = Vec::new();
    for (info, body) in example(&page) {
        match info.split_once(' ') {
            Some((_, file)) => std::fs::write(dir.path().join(file), body).unwrap(),
            None if info == "sh" => commands.extend(body.lines().map(str::to_string)),
            None => {}
        }
    }
    let mut said = String::new();
    let mut run = None;
    for line in &commands {
        let mut words = words(line);
        assert_eq!(words.remove(0), "spul", "{code}: {line}");
        // A run's id is new each time: the page's stands for the last one.
        for word in &mut words {
            if word.starts_with("r-") {
                *word = run.clone().expect("an earlier command named a run");
            }
        }
        let mut command = spul(&words, dir.path());
        setup(&mut command, dir.path());
        said = text(&command.output().unwrap());
        run = said
            .split_whitespace()
            .map(|w| w.trim_end_matches(':'))
            .find(|w| w.starts_with("r-"))
            .map(str::to_string)
            .or(run);
    }
    let printed = format!("error[{code}]: ");
    let json = format!("\"error_code\":\"{code}\"");
    assert!(
        said.contains(&printed) || said.contains(&json),
        "{code}: its example gave\n{said}"
    );
    if said.contains(&printed) {
        assert!(said.contains(&format!("spul explain {code}")), "{said}");
    }
}

#[test]
fn every_page_is_of_a_code() {
    for entry in std::fs::read_dir(docs()).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_stem().unwrap().to_string_lossy().to_string();
        if name == "README" {
            continue;
        }
        assert!(
            ErrorCode::of(&name).is_some(),
            "docs/errors/{name}.md explains no code"
        );
    }
}

#[test]
fn every_page_has_the_same_parts() {
    for code in ErrorCode::ALL {
        let out = explain(&[code.as_str()]);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        let page = String::from_utf8(out.stdout).unwrap();
        assert!(page.starts_with(&format!("# {code}: ")), "{code}: {page}");
        let parts: Vec<&str> = page.lines().filter(|l| l.starts_with("## ")).collect();
        assert_eq!(parts, ["## Example", "## Why", "## Fix"], "{code}");
    }
}

#[test]
fn explain_alone_lists_the_codes() {
    let out = explain(&[]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let listed = String::from_utf8(out.stdout).unwrap();
    for code in ErrorCode::ALL {
        assert!(listed.contains(&format!("  {code} ")), "{code}: {listed}");
    }
}

#[test]
fn an_unknown_code_is_a_bad_request_that_lists_the_codes() {
    let out = explain(&["no-such-code"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let said = String::from_utf8(out.stderr).unwrap();
    assert!(said.contains("no-such-code"), "{said}");
    assert!(said.contains("no-browser"), "{said}");
}

#[test]
fn no_browser() {
    // Nothing on PATH.
    example_gives(ErrorCode::NoBrowser, |c, dir| {
        c.env("PATH", dir);
    });
}

#[test]
fn a_selenium_manager_that_does_not_run_leaves_no_browser() {
    let dir = tempfile::tempdir().unwrap();
    let args = ["session", "new"].map(str::to_string);
    let out = spul(&args, dir.path())
        .env("PATH", dir.path())
        .env("SE_MANAGER_PATH", dir.path().join("gone"))
        .output()
        .unwrap();
    let said = text(&out);
    assert!(said.contains("error[no-browser]: "), "{said}");
    assert!(said.contains("Selenium Manager"), "{said}");
}

#[test]
fn a_missing_firefox_is_not_reported_as_a_missing_chromedriver() {
    let dir = tempfile::tempdir().unwrap();
    let args = ["session", "new"].map(str::to_string);
    let out = spul(&args, dir.path())
        .env("PATH", dir.path())
        .env("SPUL_BROWSER", "firefox")
        .output()
        .unwrap();
    let said = text(&out);
    assert!(said.contains("error[no-browser]: "), "{said}");
    assert!(said.contains("SPUL_FIREFOX"), "{said}");
    assert!(!said.contains("SPUL_CHROMEDRIVER"), "{said}");
}

#[test]
fn no_probe() {
    example_gives(ErrorCode::NoProbe, |c, _| {
        c.env("SPUL_PROBE_NODE", "missing/probe.js");
    });
}

#[test]
fn no_tests() {
    example_gives(ErrorCode::NoTests, |_, _| {});
}

#[test]
fn missing_fixture() {
    example_gives(ErrorCode::MissingFixture, |_, _| {});
}

#[test]
fn no_daemon() {
    // Another daemon may listen on the page's port; none does on port 1.
    let page = std::fs::read_to_string(docs().join("no-daemon.md")).unwrap();
    assert!(page.contains("spul test --daemon ws://127.0.0.1:7777"));
    let args = ["test", "--daemon", "ws://127.0.0.1:1"].map(str::to_string);
    let out = spul(&args, Path::new(".")).output().unwrap();
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    let said = text(&out);
    assert!(said.contains("error[no-daemon]: "), "{said}");
    assert!(said.contains("spul explain no-daemon"), "{said}");
}

#[test]
fn no_baseline() {
    example_gives(ErrorCode::NoBaseline, |_, _| {});
}
