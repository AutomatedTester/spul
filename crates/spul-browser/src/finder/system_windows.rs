//! Finding the browser on Windows.

/// Where the package of Selenium Manager's binary is, below a `node_modules`
/// directory. It runs on every Windows.
pub(super) const MANAGER: &str = "@selenium/manager-win32-ia32/bin/selenium-manager.exe";

/// Whether this machine may block Chrome's sandbox: only Linux does.
pub(super) fn sandbox_in_doubt() -> bool {
    false
}
