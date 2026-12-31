//! Finding the browser on Linux.

use std::{os::unix::fs::MetadataExt, path::Path};

/// Where the package of Selenium Manager's binary is, below a `node_modules`
/// directory.
pub(in crate::finder) const MANAGER: &str = if cfg!(target_arch = "aarch64") {
    "@selenium/manager-linux-arm64/bin/selenium-manager"
} else {
    "@selenium/manager-linux-x64/bin/selenium-manager"
};

/// Whether this machine may block Chrome's sandbox: Chrome refuses to use it
/// as root, and it needs user namespaces, which these settings of the kernel
/// limit, as do the system call filters of containers.
pub(in crate::finder) fn sandbox_in_doubt() -> bool {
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
