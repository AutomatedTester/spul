//! Finding the browser when nobody says where it is.
//!
//! [`LaunchOptions::try_from_env`] reads the `SPUL_*` variables and `PATH`.
//! Where they name no browser, [`LaunchOptions::find`] asks Selenium
//! Manager, which finds the browser that is installed and downloads the
//! driver that matches, or downloads both. It keeps them in its own cache,
//! so only the first time takes long.
//!
//! Some Linux machines block the sandbox Chrome keeps pages in: for root, in
//! many containers, and on newer Ubuntu for a Chrome that is not installed as
//! a package.
//! Chrome then does not start. There, and only there, Spul starts it with
//! `--no-sandbox`, and says so on standard error.
//!
//! Spul finds Selenium Manager in the npm package `@selenium/manager`,
//! which Spul's npm package depends on, or where `SE_MANAGER_PATH` says, as
//! Selenium does. It never sends usage statistics for Spul.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};

use serde_json::Value;
use spul_protocol::{
    codes::ErrorCode,
    tool::{ToolError, ToolResult},
};
use tokio::{process::Command, sync::Mutex, time::timeout};

use crate::browser::{on_path, BrowserKind, LaunchOptions};

/// There is no browser to run in, and why.
fn no_browser(why: impl std::fmt::Display) -> ToolError {
    ToolError::known(ErrorCode::NoBrowser, format!("no browser to run in: {why}"))
}

/// How long to look before saying so: longer than finding what is there
/// takes, so it is said when something is being downloaded.
const QUIET: Duration = Duration::from_secs(2);

/// How long finding a browser may take, its download included.
const CEILING: Duration = Duration::from_secs(600);

/// How long Chrome may take to show whether its sandbox works.
const SANDBOX_CEILING: Duration = Duration::from_secs(20);

/// Where the package of Selenium Manager's binary for this system is, below
/// a `node_modules` directory. The macOS one is for every Mac, and the
/// Windows one runs on every Windows.
const MANAGER: &str = if cfg!(windows) {
    "@selenium/manager-win32-ia32/bin/selenium-manager.exe"
} else if cfg!(target_os = "macos") {
    "@selenium/manager-darwin/bin/selenium-manager"
} else if cfg!(target_arch = "aarch64") {
    "@selenium/manager-linux-arm64/bin/selenium-manager"
} else {
    "@selenium/manager-linux-x64/bin/selenium-manager"
};

/// Which browser an engine's sessions run in: one that is given, or the one
/// this machine has, looked for when a session first needs it. Its clones
/// share what was found.
#[derive(Debug, Clone)]
pub struct Finder(From);

#[derive(Debug, Clone)]
enum From {
    Given(Option<LaunchOptions>),
    Machine(Arc<Mutex<Looked>>),
}

/// What looking for this machine's browser came to.
#[derive(Debug, Default)]
enum Looked {
    #[default]
    NotYet,
    Found(LaunchOptions),
    Failed {
        why: ToolError,
        /// Until when it is not looked for again.
        until: Instant,
    },
}

impl Looked {
    /// The answer there is, or else the one `look` gives. A failure stands
    /// for four times as long as it took. So one that hangs, as where a
    /// firewall drops what is sent, holds up a run of many tests once and
    /// not for each, and one that is over at once is as good as not kept.
    async fn or_look(
        &mut self,
        look: impl std::future::Future<Output = ToolResult<LaunchOptions>>,
    ) -> ToolResult<LaunchOptions> {
        match self {
            Self::Found(options) => return Ok(options.clone()),
            Self::Failed { why, until } if Instant::now() < *until => return Err(why.clone()),
            _ => {}
        }
        let began = Instant::now();
        let answer = look.await;
        *self = match answer.clone() {
            Ok(options) => Self::Found(options),
            Err(why) => Self::Failed {
                why,
                until: Instant::now() + began.elapsed() * 4,
            },
        };
        answer
    }
}

impl Finder {
    /// The browser [`LaunchOptions::find`] finds.
    pub fn of_this_machine() -> Self {
        Self(From::Machine(Arc::default()))
    }

    /// The browser. One that was not found is looked for again later on.
    pub async fn find(&self) -> ToolResult<LaunchOptions> {
        match &self.0 {
            From::Given(options) => options.clone().ok_or_else(|| {
                no_browser(
                    "set SPUL_CHROMEDRIVER to a chromedriver matching your Chrome \
                     (and SPUL_CHROME to that Chrome)",
                )
            }),
            From::Machine(looked) => looked.lock().await.or_look(LaunchOptions::find()).await,
        }
    }
}

impl std::convert::From<Option<LaunchOptions>> for Finder {
    /// These options and no others; `None` is no browser at all.
    fn from(options: Option<LaunchOptions>) -> Self {
        Self(From::Given(options))
    }
}

impl LaunchOptions {
    /// The browser `SPUL_BROWSER` names (Chrome by default): where
    /// [`LaunchOptions::try_from_env`] finds it, or else where Selenium
    /// Manager does, which may download it and says so on standard error.
    pub async fn find() -> ToolResult<Self> {
        let var = |name: &str| std::env::var_os(name);
        let missing = match Self::try_from_env() {
            Ok(options) => return Ok(options.for_sandbox(sandbox_in_doubt(), on_path).await),
            Err(missing) => missing,
        };
        // Not when SPUL_BROWSER names no browser that Spul drives.
        let Some(kind) = Self::kind_from(var) else {
            return Err(no_browser(missing));
        };
        let Some(manager) = manager() else {
            return Err(no_browser(missing));
        };
        let options = Self::ask(&manager, kind, var).await?;
        Ok(options.for_sandbox(sandbox_in_doubt(), on_path).await)
    }

    /// These options, with `--no-sandbox` added where Chrome says that this
    /// machine blocks its sandbox. Chrome is only started to find out when
    /// that is `in_doubt`. A Chrome that fails in another way keeps its
    /// sandbox, so that the session's own error says what is wrong.
    async fn for_sandbox(
        mut self,
        in_doubt: bool,
        on_path: impl Fn(&str) -> Option<PathBuf>,
    ) -> Self {
        let asked = self.args.iter().any(|arg| arg == NO_SANDBOX);
        if !in_doubt || asked || self.browser != BrowserKind::Chrome {
            return self;
        }
        // With none named, chromedriver starts the one that is installed.
        let installed = ["google-chrome", "chrome", "chromium", "chromium-browser"];
        let named = self.binary.clone();
        let Some(chrome) = named.or_else(|| installed.into_iter().find_map(on_path)) else {
            return self;
        };
        if sandbox_is_blocked(&chrome).await {
            eprintln!(
                "spul: this machine blocks Chrome's sandbox, so Chrome runs without it \
                 ({NO_SANDBOX}). Open only pages you trust."
            );
            self.args.push(NO_SANDBOX.into());
        }
        self
    }

    /// What the variables say, and what `manager` finds for the rest.
    async fn ask(
        manager: &Path,
        kind: BrowserKind,
        var: impl Fn(&str) -> Option<OsString>,
    ) -> ToolResult<Self> {
        let (browser_var, driver_var) = match kind {
            BrowserKind::Chrome => ("SPUL_CHROME", "SPUL_CHROMEDRIVER"),
            BrowserKind::Firefox => ("SPUL_FIREFOX", "SPUL_GECKODRIVER"),
        };
        let found = run(manager, kind, var(browser_var)).await?;
        let filled = |name: &str| {
            var(name).or_else(|| {
                let path = match name {
                    _ if name == browser_var => &found.browser,
                    _ if name == driver_var => &found.driver,
                    _ => return None,
                };
                path.clone().map(OsString::from)
            })
        };
        Self::from_vars(filled, |_| None).map_err(|_| {
            no_browser(format!(
                "Selenium Manager named no {kind} that Spul can start: set {browser_var} and \
                 {driver_var}"
            ))
        })
    }
}

const NO_SANDBOX: &str = "--no-sandbox";

/// Whether this machine may block Chrome's sandbox: Chrome refuses to use it
/// as root, and it needs user namespaces, which these settings of the kernel
/// limit, as do the system call filters of containers.
#[cfg(target_os = "linux")]
fn sandbox_in_doubt() -> bool {
    use std::os::unix::fs::MetadataExt;
    let root = std::fs::metadata("/proc/self").is_ok_and(|me| me.uid() == 0);
    let is = |setting: &str, value: &str| {
        std::fs::read_to_string(Path::new("/proc/sys").join(setting))
            .is_ok_and(|now| now.trim() == value)
    };
    let filtered = std::fs::read_to_string("/proc/self/status")
        .is_ok_and(|status| status.lines().any(|line| line == "Seccomp:\t2"));
    root || filtered
        || is("kernel/apparmor_restrict_unprivileged_userns", "1")
        || is("kernel/unprivileged_userns_clone", "0")
        || is("user/max_user_namespaces", "0")
}

#[cfg(not(target_os = "linux"))]
fn sandbox_in_doubt() -> bool {
    false
}

/// Starts `chrome` on an empty page, and reads whether it gave up for want
/// of a sandbox.
async fn sandbox_is_blocked(chrome: &Path) -> bool {
    let Ok(profile) = tempfile::tempdir() else {
        return false;
    };
    let mut data = OsString::from("--user-data-dir=");
    data.push(profile.path());
    let running = Command::new(chrome)
        .args(["--headless=new", "--no-first-run", "--dump-dom"])
        .arg(data)
        .arg("about:blank")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output();
    let Ok(Ok(output)) = timeout(SANDBOX_CEILING, running).await else {
        return false;
    };
    let said = String::from_utf8_lossy(&output.stderr);
    !output.status.success()
        && (said.contains("No usable sandbox")
            || said.contains("Running as root without --no-sandbox"))
}

/// What Selenium Manager answered.
#[derive(Debug, Default, PartialEq)]
struct Found {
    browser: Option<PathBuf>,
    driver: Option<PathBuf>,
}

/// Asks the Selenium Manager at `manager` for `kind`, or for the driver of
/// the one at `browser`.
async fn run(manager: &Path, kind: BrowserKind, browser: Option<OsString>) -> ToolResult<Found> {
    let mut command = Command::new(manager);
    command
        .args(["--browser", kind.name(), "--output", "json"])
        .arg("--avoid-stats")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(browser) = browser {
        command.arg("--browser-path").arg(browser);
    }
    let failed = |why: String| no_browser(format!("Selenium Manager could not find {kind}: {why}"));
    let running = command
        .spawn()
        .map_err(|e| failed(format!("cannot run {}: {e}", manager.display())))?
        .wait_with_output();
    tokio::pin!(running);
    let output = match timeout(QUIET, &mut running).await {
        Ok(output) => output,
        Err(_) => {
            eprintln!(
                "spul: getting {kind} and its driver with Selenium Manager. It keeps them for \
                 the next time."
            );
            timeout(CEILING, &mut running)
                .await
                .map_err(|_| failed(format!("it took over {} s", CEILING.as_secs())))?
        }
    }
    .map_err(|e| failed(e.to_string()))?;
    answer(&output.stdout).map_err(|why| {
        let said = String::from_utf8_lossy(&output.stderr);
        failed(match said.trim() {
            "" => why,
            said => format!("{why}\n{said}"),
        })
    })
}

/// Reads its JSON answer, or why it has none.
fn answer(stdout: &[u8]) -> Result<Found, String> {
    let answer: Value =
        serde_json::from_slice(stdout).map_err(|e| format!("its answer is not JSON: {e}"))?;
    let result = &answer["result"];
    if result["code"] != 0 {
        let why = result["message"].as_str().filter(|m| !m.is_empty());
        return Err(why.unwrap_or("it does not say why").to_owned());
    }
    let path = |name: &str| {
        let path = result[name].as_str().filter(|p| !p.is_empty());
        path.map(PathBuf::from)
    };
    Ok(Found {
        browser: path("browser_path"),
        driver: path("driver_path"),
    })
}

/// The Selenium Manager to use, if there is one.
fn manager() -> Option<PathBuf> {
    if let Some(given) = std::env::var_os("SE_MANAGER_PATH").filter(|v| !v.is_empty()) {
        return Some(given.into());
    }
    let program = std::env::current_exe().ok()?;
    manager_near(&program.canonicalize().unwrap_or(program))
}

/// The one npm installed for the program at `program`: its package depends
/// on `@selenium/manager`, which depends on the binary's. Each is looked for
/// as Node.js does, in the `node_modules` of every directory up. pnpm keeps
/// a package's dependencies beside its real place, so links are followed
/// between the two.
fn manager_near(program: &Path) -> Option<PathBuf> {
    let above = |from: &Path, what: &str| {
        from.ancestors()
            .map(|dir| dir.join("node_modules").join(what))
            .find(|path| path.exists())
    };
    let package = above(program, "@selenium/manager/package.json")?;
    above(&package.canonicalize().ok()?, MANAGER)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::internal;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn selenium_manager_is_found_where_npm_puts_it() {
        let dir = tempfile::tempdir().unwrap();
        let modules = dir.path().canonicalize().unwrap().join("node_modules");
        let program = modules.join("@spul/here/bin/spul");
        write(&program, "");
        assert_eq!(manager_near(&program), None);
        write(&modules.join("@selenium/manager/package.json"), "{}");
        assert_eq!(manager_near(&program), None);
        write(&modules.join(MANAGER), "");
        assert_eq!(manager_near(&program), Some(modules.join(MANAGER)));
    }

    #[cfg(unix)]
    #[test]
    fn selenium_manager_is_found_where_pnpm_puts_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir
            .path()
            .canonicalize()
            .unwrap()
            .join("node_modules/.pnpm");
        let spul = store.join("@spul+here@1.0.0/node_modules");
        let selenium = store.join("@selenium+manager@4.0.0/node_modules");
        let program = spul.join("@spul/here/bin/spul");
        write(&program, "");
        write(&selenium.join("@selenium/manager/package.json"), "{}");
        write(&selenium.join(MANAGER), "");
        std::fs::create_dir_all(spul.join("@selenium")).unwrap();
        std::os::unix::fs::symlink(
            selenium.join("@selenium/manager"),
            spul.join("@selenium/manager"),
        )
        .unwrap();
        assert_eq!(manager_near(&program), Some(selenium.join(MANAGER)));
    }

    #[test]
    fn an_answer_is_two_paths_or_a_reason() {
        let found = answer(
            br#"{"logs": [], "result": {"code": 0, "message": "",
                "driver_path": "/d", "browser_path": "/b"}}"#,
        );
        let both = Found {
            browser: Some("/b".into()),
            driver: Some("/d".into()),
        };
        assert_eq!(found, Ok(both));
        let refused = br#"{"result": {"code": 65, "message": "no network"}}"#;
        assert_eq!(answer(refused), Err("no network".into()));
        assert!(answer(b"oh").unwrap_err().contains("not JSON"));
    }

    #[tokio::test]
    async fn given_options_are_used_as_they_are() {
        let given = LaunchOptions::chrome("/cd");
        let found = Finder::from(Some(given.clone())).find().await.unwrap();
        assert_eq!(found, given);
        let none = Finder::from(None).find().await.unwrap_err();
        assert_eq!(none.code(), Some(ErrorCode::NoBrowser));
        let none = none.to_string();
        assert!(none.contains("SPUL_CHROMEDRIVER"), "{none}");
    }

    #[tokio::test]
    async fn a_slow_failure_stands_for_a_while_and_what_is_found_for_good() {
        let options = LaunchOptions::chrome("/cd");
        let mut looked = Looked::default();
        let slow = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            Err(internal("no network"))
        };
        assert!(looked.or_look(slow).await.is_err());
        let not_asked = async { panic!("it was looked for again") };
        let mut kept = Looked::Failed {
            why: internal("no network"),
            until: Instant::now() + Duration::from_secs(60),
        };
        assert!(kept.or_look(not_asked).await.is_err());
        let Looked::Failed { until, .. } = &mut looked else {
            panic!("{looked:?}");
        };
        assert!(*until > Instant::now());
        *until = Instant::now();
        let found = looked.or_look(async { Ok(options.clone()) }).await;
        assert_eq!(found, Ok(options.clone()));
        let not_asked = async { panic!("it was looked for again") };
        assert_eq!(looked.or_look(not_asked).await, Ok(options));
    }

    #[cfg(unix)]
    mod asked {
        use super::*;
        use std::io::Write;

        /// A Selenium Manager that keeps its arguments in `args` and prints
        /// `answer`.
        fn fake(dir: &Path, answer: &str) -> PathBuf {
            let script = format!(
                "#!/bin/sh\necho \"$@\" > '{}'\ncat <<'END'\n{answer}\nEND\n",
                dir.join("args").display()
            );
            program(&dir.join("selenium-manager"), &script)
        }

        /// Writes `script` as the program at `path`.
        fn program(path: &Path, script: &str) -> PathBuf {
            // Written by another process: a program that this one has open to
            // write cannot run in a child that another thread starts meanwhile.
            let mut shell = std::process::Command::new("sh")
                .args(["-c", "cat > \"$0\" && chmod +x \"$0\""])
                .arg(path)
                .stdin(Stdio::piped())
                .spawn()
                .unwrap();
            let mut stdin = shell.stdin.take().unwrap();
            stdin.write_all(script.as_bytes()).unwrap();
            drop(stdin);
            assert!(shell.wait().unwrap().success());
            path.into()
        }

        /// The arguments Chrome is left with when it ends as `script` does.
        async fn args_for(script: &str, in_doubt: bool, args: &[&str]) -> Vec<String> {
            let dir = tempfile::tempdir().unwrap();
            let chrome = program(&dir.path().join("chrome"), script);
            let options = LaunchOptions {
                binary: Some(chrome),
                args: args.iter().map(|arg| (*arg).to_owned()).collect(),
                ..LaunchOptions::chrome("/d")
            };
            options.for_sandbox(in_doubt, |_| None).await.args
        }

        #[tokio::test]
        async fn chrome_loses_its_sandbox_only_where_it_says_it_has_none() {
            let blocked = "#!/bin/sh\necho 'FATAL: No usable sandbox! If' >&2\nkill -ABRT $$\n";
            let root = "#!/bin/sh\necho 'Running as root without --no-sandbox is not \
                        supported.' >&2\nexit 1\n";
            assert_eq!(args_for(blocked, true, &["--a"]).await, ["--a", NO_SANDBOX]);
            assert_eq!(args_for(root, true, &[]).await, [NO_SANDBOX]);
            let broken = "#!/bin/sh\necho 'no libnss3.so' >&2\nexit 127\n";
            let started = "#!/bin/sh\necho 'No usable sandbox' >&2\nexit 0\n";
            for fine in [broken, started] {
                assert!(args_for(fine, true, &[]).await.is_empty(), "{fine}");
            }
            // Not started at all when nothing is in doubt, nor when asked for.
            assert!(args_for(blocked, false, &[]).await.is_empty());
            assert_eq!(args_for(blocked, true, &[NO_SANDBOX]).await, [NO_SANDBOX]);
        }

        #[tokio::test]
        async fn the_chrome_that_chromedriver_finds_is_tried_too() {
            let dir = tempfile::tempdir().unwrap();
            let script = "#!/bin/sh\necho 'No usable sandbox' >&2\nexit 1\n";
            let chrome = program(&dir.path().join("chromium"), script);
            let on_path = |name: &str| (name == "chromium").then(|| chrome.clone());
            let options = LaunchOptions::chrome("/d").for_sandbox(true, on_path).await;
            assert_eq!(options.args, [NO_SANDBOX]);
            assert_eq!(options.binary, None);
        }

        const BOTH: &str =
            r#"{"result": {"code": 0, "message": "", "driver_path": "/d", "browser_path": "/b"}}"#;

        #[tokio::test]
        async fn it_gives_what_no_variable_does_and_sends_no_statistics() {
            let dir = tempfile::tempdir().unwrap();
            let manager = fake(dir.path(), BOTH);
            let var = |name: &str| (name == "SPUL_CHROME_ARGS").then(|| "--a".into());
            let options = LaunchOptions::ask(&manager, BrowserKind::Chrome, var).await;
            let expected = LaunchOptions {
                binary: Some("/b".into()),
                args: vec!["--a".into()],
                ..LaunchOptions::chrome("/d")
            };
            assert_eq!(options.unwrap(), expected);
            let args = std::fs::read_to_string(dir.path().join("args")).unwrap();
            assert_eq!(args.trim(), "--browser chrome --output json --avoid-stats");
        }

        #[tokio::test]
        async fn a_browser_that_is_named_only_gets_a_driver() {
            let dir = tempfile::tempdir().unwrap();
            let manager = fake(dir.path(), BOTH);
            let var = |name: &str| (name == "SPUL_CHROME").then(|| "/mine".into());
            let options = LaunchOptions::ask(&manager, BrowserKind::Chrome, var).await;
            let options = options.unwrap();
            assert_eq!(options.binary, Some("/mine".into()));
            assert_eq!(options.driver, Some("/d".into()));
            let args = std::fs::read_to_string(dir.path().join("args")).unwrap();
            assert!(args.contains("--browser-path /mine"), "{args}");
        }

        #[tokio::test]
        async fn firefox_comes_with_geckodriver() {
            let dir = tempfile::tempdir().unwrap();
            let manager = fake(dir.path(), BOTH);
            let var = |name: &str| (name == "SPUL_BROWSER").then(|| "firefox".into());
            let options = LaunchOptions::ask(&manager, BrowserKind::Firefox, var).await;
            let expected = LaunchOptions {
                driver: Some("/d".into()),
                ..LaunchOptions::firefox("/b")
            };
            assert_eq!(options.unwrap(), expected);
        }

        #[tokio::test]
        async fn a_browser_it_cannot_get_is_an_error_that_says_why() {
            let dir = tempfile::tempdir().unwrap();
            let no = r#"{"result": {"code": 65, "message": "no network"}}"#;
            let manager = fake(dir.path(), no);
            let err = LaunchOptions::ask(&manager, BrowserKind::Chrome, |_| None).await;
            let err = err.unwrap_err();
            assert_eq!(err.code(), Some(ErrorCode::NoBrowser));
            let err = err.to_string();
            assert!(err.contains("could not find chrome: no network"), "{err}");
        }
    }
}
