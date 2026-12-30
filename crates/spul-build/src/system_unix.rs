//! What builds and tests need to know of every system but Windows.

use std::{
    fs::{File, OpenOptions},
    io,
    path::Path,
};

/// Python's program.
pub(crate) const PYTHON: &str = "python3";

/// Where a virtual environment has its programs.
pub(crate) const VENV_BIN: &str = "bin";

/// What the name of a script that npm and others install to be run ends in.
pub(crate) const SCRIPT_SUFFIX: &str = "";

/// Whether Rails leaves a test database that is missing or out of date for
/// others to make: see `missing` in `ruby.rs`.
pub(crate) const RAILS_LEAVES_DATABASES: bool = false;

/// A line that names a file, as it is.
pub(crate) fn slashed(line: &str) -> String {
    line.to_string()
}

/// What tells one version of a file from another without reading it.
pub(crate) fn stamp(m: &std::fs::Metadata) -> String {
    use std::os::unix::fs::MetadataExt;
    // The time of the last change too, which a tool cannot set back.
    let (written, changed) = ((m.mtime(), m.mtime_nsec()), (m.ctime(), m.ctime_nsec()));
    format!("{} {written:?} {changed:?}", m.len())
}

/// Opens `path`, and waits until no other process holds its lock, to hold it.
pub(crate) fn open_alone(options: &mut OpenOptions, path: &Path) -> io::Result<File> {
    use rustix::fs::{flock, FlockOperation};
    let file = options.open(path)?;
    while let Err(e) = flock(&file, FlockOperation::LockExclusive) {
        if e != rustix::io::Errno::INTR {
            return Err(e.into());
        }
    }
    Ok(file)
}

/// Another path to the directory `dir`, through a link at `link`.
#[cfg(test)]
pub(crate) fn other_name_of(dir: &Path, link: &Path) -> std::path::PathBuf {
    std::os::unix::fs::symlink(dir, link).unwrap();
    link.to_path_buf()
}
