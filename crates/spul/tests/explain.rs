//! Every error code has a page in `docs/errors`, and the example on each
//! page gives its code.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use spul_browser::browser::LaunchOptions;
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

/// The words of a command. Quotes, of either kind, keep what is in them.
fn words(line: &str) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut quote = None;
    for c in line.chars() {
        match quote {
            Some(q) if q == c => quote = None,
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == ' ' => words.push(String::new()),
            _ => words.last_mut().unwrap().push(c),
        }
    }
    words
}

/// The id that starts with `prefix` in what a command said, if it names one.
fn id_in(said: &str, prefix: &str) -> Option<String> {
    said.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .find(|w| w.starts_with(prefix) && w.len() > prefix.len())
        .map(str::to_string)
}

/// Runs the example of `code`'s page in an empty directory. `setup` gives
/// what the page says in words, such as a variable to set. Checks that the
/// last command's answer has the code.
fn example_gives(code: ErrorCode, setup: impl Fn(&mut Command, &Path)) {
    example_on(code, setup, false);
}

/// The daemon the pages' examples use.
const PAGES_DAEMON: &str = "ws://127.0.0.1:7777";

/// `spul up` in `dir`, stopped when dropped.
struct Up(std::process::Child);

impl Up {
    fn start(dir: &Path, setup: impl Fn(&mut Command, &Path)) -> (Up, String) {
        use std::io::{BufRead, BufReader};
        let args = ["up", "--listen", "127.0.0.1:0", "--until-stdin-closes"].map(str::to_string);
        let mut command = spul(&args, dir);
        setup(&mut command, dir);
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let url = line.trim().rsplit(' ').next().unwrap().to_string();
        assert!(url.starts_with("ws://"), "spul up said {line:?}");
        (Up(child), url)
    }
}

impl Drop for Up {
    /// Closing its input has it shut down, and close its browser.
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

/// As [`example_gives`], on a daemon of its own when `with_daemon`.
fn example_on(code: ErrorCode, setup: impl Fn(&mut Command, &Path), with_daemon: bool) {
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
    let (_up, daemon) = match with_daemon {
        true => {
            let (up, url) = Up::start(dir.path(), &setup);
            (Some(up), Some(url))
        }
        false => (None, None),
    };
    let mut said = String::new();
    let mut ids = [("r-", None), ("s-", None)];
    for line in &commands {
        let mut words = words(line);
        assert_eq!(words.remove(0), "spul", "{code}: {line}");
        // The id of a run or session is new each time: the page's stands for
        // the last one.
        for word in &mut words {
            for (prefix, id) in &ids {
                if word.starts_with(prefix) {
                    *word = id.clone().expect("an earlier command gave an id");
                }
            }
            if word == PAGES_DAEMON {
                *word = daemon.clone().expect("the example needs a daemon");
            }
        }
        let mut command = spul(&words, dir.path());
        setup(&mut command, dir.path());
        said = text(&command.output().unwrap());
        for (prefix, id) in &mut ids {
            *id = id_in(&said, prefix).or(id.take());
        }
    }
    let printed = format!("error[{code}]: ");
    let json = format!("\"error_code\":\"{code}\"");
    let said = said.replace("\": \"", "\":\"");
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

/// Runs an example that needs a browser, with the one these tests are given.
/// Without one it says so and passes, unless `SPUL_REQUIRE_BROWSER` is set,
/// as in CI.
fn example_in_a_browser_gives(code: ErrorCode) {
    if let Err(why) = LaunchOptions::try_from_env() {
        assert!(
            std::env::var_os("SPUL_REQUIRE_BROWSER").is_none(),
            "SPUL_REQUIRE_BROWSER is set, but {why}"
        );
        eprintln!("skipped: {why}");
        return;
    }
    let browser = [
        "SPUL_BROWSER",
        "SPUL_CHROMEDRIVER",
        "SPUL_CHROME",
        "SPUL_CHROME_ARGS",
        "SPUL_EDGE",
        "SPUL_EDGEDRIVER",
        "SPUL_EDGE_ARGS",
        "SPUL_FIREFOX",
        "SPUL_FIREFOX_ARGS",
        "SPUL_GECKODRIVER",
    ];
    let setup = |c: &mut Command, _: &Path| {
        for name in browser {
            if let Some(value) = std::env::var_os(name) {
                c.env(name, value);
            }
        }
    };
    example_on(code, setup, true);
}

#[test]
fn element_not_found() {
    example_in_a_browser_gives(ErrorCode::ElementNotFound);
}

#[test]
fn request_not_answered() {
    example_in_a_browser_gives(ErrorCode::RequestNotAnswered);
}
