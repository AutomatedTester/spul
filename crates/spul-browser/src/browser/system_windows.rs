//! What driving a browser takes on Windows, where a job object holds a
//! browser with everything it started, and no process is signalled.

use std::{path::Path, time::Duration};

use serde_json::{json, Value};
use tokio::process::Child;

use super::{remove_profile_dir, BrowserKind, Profile, BROWSER_EXIT};

/// More arguments for the Chrome of a session that Spul starts over BiDi.
///
/// Chromedriver talks to it over pipes, and not by connecting to a port that
/// Chrome opens: on Windows that connection sometimes fails right after
/// Chrome has started ("unable to connect to renderer"). With a port among
/// the arguments too, chromedriver uses that.
pub(super) const BIDI_ARGS: &[&str] = &["--remote-debugging-pipe"];

/// How long the files of a browser that has ended may stay in use. On a busy
/// machine that is for seconds after Windows has stopped listing it.
pub(super) const PROFILE_FREE: Duration = Duration::from_secs(30);

/// What uses a profile: the process Spul started, with the browser and all
/// its helpers.
#[derive(Debug, Default)]
pub(super) struct Users(Option<spul_process::Family>);

impl Users {
    /// Holds `process`, just started, and what it starts.
    pub(super) fn hold(&mut self, process: &mut Child) {
        let family = process.raw_handle().map(spul_process::Family::of);
        self.0 = match family {
            Some(Ok(family)) => Some(family),
            // One that has ended cannot be held any more.
            Some(Err(e)) if matches!(process.try_wait(), Ok(None)) => {
                eprintln!("spul: a browser may run on after its driver: {e}");
                None
            }
            _ => None,
        };
    }

    /// Ends them, and waits a while for them to go. Blocking.
    pub(super) fn end(&mut self) {
        if let Some(family) = self.0.take() {
            family.end(BROWSER_EXIT);
        }
    }
}

impl Drop for Profile {
    /// Windows removes no file that a process still has open, and those
    /// that are ended go a moment later, so a thread waits for them.
    fn drop(&mut self) {
        // [`remove_profile`] has taken it.
        let Some(family) = self.users.0.take() else {
            return;
        };
        self.dir.disable_cleanup(true);
        let path = self.path().to_owned();
        std::thread::spawn(move || {
            family.end(BROWSER_EXIT);
            remove_profile_dir(&path);
        });
    }
}

/// Windows has no signals: [`Users`] ends a browser.
pub(super) fn signal(_pid: u32, _name: &str) {}

/// Nothing: [`Users`] holds and ends them.
pub(super) fn end_started_by(_process: &Child, _but: Option<u32>) {}

/// Nothing is waited for by its pid: [`Users::end`] waits.
pub(super) fn is_alive(_pid: u32) -> bool {
    false
}

/// [`Users::end`] has ended them.
pub(super) fn end_processes_naming(_path: &Path) {}

pub(super) fn still_named(_path: &Path) -> bool {
    false
}

/// Has the driver of Chrome or Edge make its profile in `dir`, unless the
/// capabilities, with Spul's settings in them, say where it goes. Run by an
/// administrator, the driver would make it in the system's own temp
/// directory, whatever TMP says.
pub(crate) fn keep_profile_in(dir: &Path, capabilities: &mut Value) {
    let mut entries = Vec::new();
    for (name, part) in capabilities.as_object_mut().into_iter().flatten() {
        match name.as_str() {
            "alwaysMatch" => entries.push(part),
            "firstMatch" => entries.extend(part.as_array_mut().into_iter().flatten()),
            _ => {}
        }
    }
    for entry in entries {
        let args = [BrowserKind::Chrome, BrowserKind::Edge]
            .into_iter()
            .find(|kind| entry.get(kind.options_key()).is_some())
            .and_then(|kind| entry[kind.options_key()].get_mut("args"))
            .and_then(Value::as_array_mut);
        let Some(args) = args else {
            continue;
        };
        let given = |arg: &Value| {
            arg.as_str()
                .is_some_and(|arg| arg.trim_start_matches('-').starts_with("user-data-dir"))
        };
        if !args.iter().any(given) {
            let dir = dir.join("profile");
            args.push(json!(format!("--user-data-dir={}", dir.display())));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::process::Stdio;

    use tokio::process::Command;

    use super::{super::remove_profile, *};

    /// As when a browser starts and its session cannot: nothing else
    /// removes the profile then.
    #[tokio::test]
    async fn a_dropped_profile_is_removed_once_what_uses_it_has_ended() {
        let mut profile = Profile::new("spul-test-profile-").unwrap();
        let path = profile.path().to_owned();
        // Windows removes no directory that a process runs in.
        let mut user = Command::new("ping")
            .args(["-n", "60", "127.0.0.1"])
            .current_dir(&path)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        profile.used_by(&mut user);
        drop(profile);
        let started = std::time::Instant::now();
        while path.exists() {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "{} is still there",
                path.display()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// A browser that has ended, by all that Windows says, can hold its
    /// files for seconds more on a busy machine.
    #[test]
    fn a_profile_is_removed_once_its_files_are_let_go() {
        use std::os::windows::fs::OpenOptionsExt;

        let profile = Profile::new("spul-test-profile-").unwrap();
        let path = profile.path().to_owned();
        let held = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .share_mode(0)
            .open(path.join("History"))
            .unwrap();
        let holding = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(7));
            drop(held);
        });
        remove_profile(profile);
        assert!(!path.exists(), "{} is still there", path.display());
        holding.join().unwrap();
    }

    #[test]
    fn chromes_profile_is_made_where_spul_removes_it_unless_the_client_says_where() {
        let key = BrowserKind::Chrome.options_key();
        let mut caps = json!({"firstMatch": [
            {key: {"args": ["--headless"]}},
            {key: {"args": ["--user-data-dir=C:\\mine"]}},
        ]});
        keep_profile_in(Path::new(r"C:\scratch"), &mut caps);
        assert_eq!(
            caps,
            json!({"firstMatch": [
                {key: {"args": ["--headless", r"--user-data-dir=C:\scratch\profile"]}},
                {key: {"args": ["--user-data-dir=C:\\mine"]}},
            ]})
        );
    }
}
