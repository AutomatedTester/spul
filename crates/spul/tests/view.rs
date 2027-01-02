//! `spul view` and `spul up --view`: the live view of the repo's runs,
//! served by Spul itself.

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::Path,
    process::{Child, Command, Stdio},
};

/// `spul`, held to nothing by a daemon that runs these tests.
fn spul() -> Command {
    let mut spul = Command::new(env!("CARGO_BIN_EXE_spul"));
    spul.env_remove("SPUL_CAPABILITIES")
        .env_remove("SPUL_RECORD_TAPES");
    spul
}

/// Stops a child process even when the test fails first. Keeps reading its
/// output, so it never writes to a closed pipe.
struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// An empty repo with one recorded run (a build with nothing to build).
fn repo_with_a_run() -> (tempfile::TempDir, String) {
    let repo = tempfile::tempdir().unwrap();
    std::fs::create_dir(repo.path().join(".git")).unwrap();
    let out = spul()
        .current_dir(repo.path())
        .arg("build")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let run = stdout
        .split_whitespace()
        .find(|w| w.starts_with("r-"))
        .unwrap_or_else(|| panic!("no run id in {stdout:?}"))
        .trim_end_matches(':')
        .to_string();
    (repo, run)
}

/// Starts `spul <args>` in `dir` and returns it with the URL printed on
/// the first stdout line that has `prefix`.
fn start(dir: &Path, args: &[&str], prefix: &str) -> (KillOnDrop, String) {
    let mut spul = spul();
    // No built live view, so the page says how to build one.
    spul.env("SPUL_LIVEVIEW_DIR", dir.join("no-liveview"));
    started(spul.current_dir(dir).args(args), prefix)
}

/// The same for a command that is ready to run.
fn started(spul: &mut Command, prefix: &str) -> (KillOnDrop, String) {
    let mut child = KillOnDrop(spul.stdout(Stdio::piped()).spawn().unwrap());
    let mut lines = BufReader::new(child.0.stdout.take().unwrap()).lines();
    let url = loop {
        let line = lines.next().expect("spul exited").unwrap();
        if let Some(url) = line.strip_prefix(prefix) {
            break url.trim().to_string();
        }
    };
    std::thread::spawn(move || lines.for_each(drop));
    (child, url)
}

fn get(url: &str, path: &str) -> (u16, String) {
    let host = url
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_string();
    let mut tcp = TcpStream::connect(&host).unwrap();
    write!(
        tcp,
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut reply = String::new();
    tcp.read_to_string(&mut reply).unwrap();
    let (head, body) = reply.split_once("\r\n\r\n").unwrap();
    (head[9..12].parse().unwrap(), body.to_string())
}

#[test]
fn view_serves_the_runs_of_the_repo_it_is_run_in() {
    let (repo, run) = repo_with_a_run();
    let (_view, url) = start(
        repo.path(),
        &["view", "--listen", "127.0.0.1:0"],
        "spul live view on ",
    );
    let (status, body) = get(&url, "/timelines/index.json");
    assert_eq!(status, 200);
    assert!(body.contains(&run), "{run} not in {body}");
    let (status, body) = get(&url, &format!("/timelines/{run}/run.json"));
    assert_eq!(status, 200);
    assert!(body.contains("tool_error"), "{body}");
    // There is no built live view: the page says how to get one.
    let (status, body) = get(&url, "/");
    assert_eq!(status, 503);
    assert!(body.contains("npm run build -w liveview"), "{body}");
}

#[test]
fn view_of_a_run_prints_an_address_that_opens_it() {
    let (repo, run) = repo_with_a_run();
    let (_view, url) = start(
        repo.path(),
        &["view", &run, "--listen", "127.0.0.1:0"],
        "spul live view on ",
    );
    let (page, fragment) = url.split_once('#').unwrap_or_else(|| panic!("{url}"));
    assert_eq!(fragment, format!("run={run}"));
    assert_eq!(get(page, &format!("/timelines/{run}/run.json")).0, 200);
}

#[test]
fn view_of_a_run_that_is_not_there_says_so() {
    let (repo, _) = repo_with_a_run();
    for run in ["r-none", "../runs"] {
        let out = spul()
            .current_dir(repo.path())
            .args(["view", run, "--listen", "127.0.0.1:0"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(3), "{out:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains(&format!("no run {run} in")), "{stderr}");
    }
}

/// A live view left open from before serves the run too.
#[test]
fn view_of_a_run_while_another_view_is_open_names_its_address() {
    let (repo, run) = repo_with_a_run();
    let (_view, url) = start(
        repo.path(),
        &["view", "--listen", "127.0.0.1:0"],
        "spul live view on ",
    );
    let addr = url.trim_start_matches("http://").trim_end_matches('/');
    let out = spul()
        .current_dir(repo.path())
        .args(["view", &run, "--listen", addr])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains(&format!("{url}#run={run}")), "{stderr}");
}

#[test]
fn up_can_serve_the_live_view_beside_the_protocol() {
    let repo = tempfile::tempdir().unwrap();
    std::fs::create_dir(repo.path().join(".git")).unwrap();
    let (_up, url) = start(
        repo.path(),
        &["up", "--listen", "127.0.0.1:0", "--view", "127.0.0.1:0"],
        "spul live view on ",
    );
    let (status, body) = get(&url, "/timelines/index.json");
    assert_eq!(status, 200, "{body}");
    assert_eq!(body, r#"{"runs":[]}"#);
}

#[test]
fn an_installed_spul_serves_the_live_view_that_came_with_it() {
    let installed = tempfile::tempdir().unwrap();
    let (bin, pages) = (
        installed.path().join("bin"),
        installed.path().join("lib/liveview/dist"),
    );
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&pages).unwrap();
    std::fs::write(pages.join("index.html"), "came with spul").unwrap();
    let built = Path::new(env!("CARGO_BIN_EXE_spul"));
    let program = bin.join(built.file_name().unwrap());
    // A link where it can be one, since the program is large.
    if std::fs::hard_link(built, &program).is_err() {
        std::fs::copy(built, &program).unwrap();
    }
    let repo = tempfile::tempdir().unwrap();
    std::fs::write(repo.path().join("spul.toml"), "").unwrap();
    let mut spul = Command::new(&program);
    spul.env_remove("SPUL_LIVEVIEW_DIR");
    let (_view, url) = started(
        spul.current_dir(repo.path())
            .args(["view", "--listen", "127.0.0.1:0"]),
        "spul live view on ",
    );
    let (_, body) = get(&url, "/");
    assert!(body.contains("came with spul"), "{body}");
}
