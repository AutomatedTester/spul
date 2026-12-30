//! A lock that the processes using one repository share, such as a command
//! beside a daemon. The system lets go of it when its process ends, however
//! that ends.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

use crate::system;

/// Waits for the lock on `path`, a file made for it, and holds it until the
/// answer is dropped.
pub(crate) fn hold(path: &Path) -> io::Result<File> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(false);
    system::open_alone(&mut options, path)
}
