//! How a copy is made on every system but Windows.

use std::{
    fs::{self, Permissions},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use spul_protocol::tool::ToolResult;

use super::{io, Copying};

/// Has the directory made be its owner's alone.
pub(super) fn for_owner_alone(builder: &mut tempfile::Builder) {
    builder.permissions(Permissions::from_mode(0o700));
}

/// Has the owner of `dir` able to remove what is in it.
pub(super) fn unlock(dir: &Path) {
    let _ = fs::set_permissions(dir, Permissions::from_mode(0o700));
}

pub(super) fn symlink(to: &Path, at: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(to, at)
}

impl Copying {
    /// Makes the link at `at`, for the one at `path`, with `text` in it,
    /// which leads to `there`.
    pub(super) fn make_link(
        &mut self,
        _: &Path,
        at: &Path,
        text: &Path,
        _: &Path,
    ) -> ToolResult<()> {
        (self.symlink)(text, at).map_err(|e| io(at, &e))
    }
}

/// What is no text leads nowhere: an interpreter names no project.
pub(super) fn may_lead_back(_: &Path, _: &[u8], _: &[(PathBuf, PathBuf)]) -> bool {
    false
}

/// The ways a file or a message may spell `path`: as it is.
pub(super) fn spellings(path: &Path) -> Vec<String> {
    vec![path.to_string_lossy().into_owned()]
}

/// A path in another case is another path.
pub(super) fn other_cases(_path: &str) -> Vec<String> {
    Vec::new()
}

/// `real`, a path without links, as people and tools write it.
pub(super) fn as_written(real: PathBuf) -> PathBuf {
    real
}
