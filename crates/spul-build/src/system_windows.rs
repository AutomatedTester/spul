//! What builds and tests need to know of Windows.

use std::{
    fs::{File, OpenOptions},
    io,
    path::Path,
};

/// Python's program.
pub(crate) const PYTHON: &str = "python";

/// Where a virtual environment has its programs.
pub(crate) const VENV_BIN: &str = "Scripts";

/// What the name of a script that npm and others install to be run ends in.
pub(crate) const SCRIPT_SUFFIX: &str = ".cmd";

/// Whether Rails leaves a test database that is missing or out of date for
/// others to make: see `missing` in `ruby.rs`.
pub(crate) const RAILS_LEAVES_DATABASES: bool = true;

/// A line that names a file, with its path spelled as on other systems.
pub(crate) fn slashed(line: &str) -> String {
    line.replace('\\', "/")
}

/// What tells one version of a file from another without reading it.
pub(crate) fn stamp(m: &std::fs::Metadata) -> String {
    format!("{} {:?}", m.len(), m.modified().ok())
}

/// How many bytes of memory are free. Not known here: reading it takes a call
/// into the system.
pub(crate) fn free_memory() -> Option<u64> {
    None
}

/// Waits until no other process has `path` open so, and opens it. Windows opens
/// a file for one process alone, but does not wait for it.
pub(crate) fn open_alone(options: &mut OpenOptions, path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    options.share_mode(0);
    loop {
        match options.open(path) {
            Err(e) if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION) => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            opened => return opened,
        }
    }
}

/// Another path to the directory `dir`: a link needs a right that few have, so
/// it is `dir` itself.
#[cfg(test)]
pub(crate) fn other_name_of(dir: &Path, _link: &Path) -> std::path::PathBuf {
    dir.to_path_buf()
}
