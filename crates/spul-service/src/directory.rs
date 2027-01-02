//! What a database's server is given: a temporary directory of its own, a
//! copy of a directory another left, and a free port.

use std::path::Path;
use std::time::{Duration, Instant};

use spul_protocol::tool::{ToolError, ToolResult};
use tempfile::TempDir;

use crate::system::DELETE_GRACE;

/// How often it is tried to delete a stopped server's directory, until
/// [`DELETE_GRACE`] is up.
const DELETE_EVERY: Duration = Duration::from_millis(20);

fn internal(message: String) -> ToolError {
    ToolError::Internal(message)
}

/// A server's temporary directory, deleted when dropped.
#[derive(Debug)]
pub(crate) struct Directory(TempDir);

impl Directory {
    /// A new one, whose name starts with `prefix`.
    pub(crate) fn new(prefix: &str) -> ToolResult<Directory> {
        tempfile::Builder::new()
            .prefix(prefix)
            .tempdir()
            .map(Directory)
            .map_err(|e| internal(format!("no directory for a database's server: {e}")))
    }

    pub(crate) fn path(&self) -> &Path {
        self.0.path()
    }

    /// Deletes what `server` kept there, without blocking the thread.
    pub(crate) async fn remove(self, server: &str) -> ToolResult<()> {
        let deleted = tokio::task::spawn_blocking(move || {
            delete(self.path())
                .map_err(|e| internal(format!("cannot delete {}: {e}", self.path().display())))
        });
        deleted
            .await
            .unwrap_or_else(|e| Err(internal(format!("deleting {server}'s data: {e}"))))
    }
}

/// Deletes the directory `path`, if it is there, blocking the thread until
/// that works or its time is up.
pub(crate) fn delete(path: &Path) -> std::io::Result<()> {
    let deadline = Instant::now() + DELETE_GRACE;
    loop {
        match std::fs::remove_dir_all(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) if Instant::now() < deadline => std::thread::sleep(DELETE_EVERY),
            done => return done,
        }
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = delete(self.path());
    }
}

/// Copies the directory `from` to `to`, with their permissions, on
/// which Postgres insists, but the entries of `from` itself that `without`
/// names.
pub(crate) fn copy(from: &Path, to: &Path, without: &[&str]) -> std::io::Result<()> {
    std::fs::create_dir(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        if without.iter().any(|left_out| name == *left_out) {
            continue;
        }
        let to = to.join(name);
        if entry.file_type()?.is_dir() {
            copy(&entry.path(), &to, &[])?;
        } else {
            std::fs::copy(entry.path(), to)?;
        }
    }
    std::fs::set_permissions(to, std::fs::metadata(from)?.permissions())
}

/// A port of the loopback nothing listens on right now.
pub(crate) fn free_port(server: &str) -> ToolResult<u16> {
    std::net::TcpListener::bind(("127.0.0.1", 0))
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .map_err(|e| internal(format!("no free port for {server}: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_leaves_out_what_it_is_told_to_at_the_top_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("from"), dir.path().join("to"));
        for sub in ["journal", "kept/journal"] {
            std::fs::create_dir_all(from.join(sub)).unwrap();
            std::fs::write(from.join(sub).join("log"), "x").unwrap();
        }
        std::fs::write(from.join("lock"), "x").unwrap();
        std::fs::write(from.join("data"), "x").unwrap();
        copy(&from, &to, &["journal", "lock"]).unwrap();
        assert!(!to.join("journal").exists() && !to.join("lock").exists());
        assert!(to.join("data").exists() && to.join("kept/journal/log").exists());
    }
}
