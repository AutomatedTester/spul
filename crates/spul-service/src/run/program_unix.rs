//! Finding the program a service starts, which every system but Windows does
//! by itself.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// `program`, for the system to find.
pub(super) fn found(program: &str, _dir: &Path, _vars: &BTreeMap<String, String>) -> PathBuf {
    program.into()
}
