//! Finding the browser on macOS.

/// Where the package of Selenium Manager's binary is, below a `node_modules`
/// directory. It is for every Mac.
pub(in crate::finder) const MANAGER: &str = "@selenium/manager-darwin/bin/selenium-manager";

/// Whether this machine may block Chrome's sandbox: only Linux does.
pub(in crate::finder) fn sandbox_in_doubt() -> bool {
    false
}
