//! Finding the browser on every system but Windows.

#[cfg_attr(target_os = "macos", path = "system_macos.rs")]
#[cfg_attr(not(target_os = "macos"), path = "system_linux.rs")]
mod kind;

pub(super) use kind::{sandbox_in_doubt, MANAGER};
