//! A lock that the processes using one repository share, such as a command
//! beside a daemon. The system lets go of it when its process ends, however
//! that ends.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

/// Waits for the lock on `path`, a file made for it, and holds it until the
/// answer is dropped.
pub(crate) fn hold(path: &Path) -> io::Result<File> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(false);
    wait(&mut options, path)
}

#[cfg(unix)]
fn wait(options: &mut OpenOptions, path: &Path) -> io::Result<File> {
    use rustix::fs::{flock, FlockOperation};
    let file = options.open(path)?;
    while let Err(e) = flock(&file, FlockOperation::LockExclusive) {
        if e != rustix::io::Errno::INTR {
            return Err(e.into());
        }
    }
    Ok(file)
}

/// Windows opens a file for one process alone, but does not wait for it.
#[cfg(windows)]
fn wait(options: &mut OpenOptions, path: &Path) -> io::Result<File> {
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
