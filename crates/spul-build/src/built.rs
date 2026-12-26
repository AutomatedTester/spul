//! What was built, and from what, so that a target whose inputs and output
//! are as its last build left them is not built again.
//!
//! A build script can write anywhere, and Spul does not know where. So the
//! record of a build is every file of its package as the build left it, and
//! a build that changed none there is not recorded: whatever it is for is
//! somewhere Spul could not see it go missing.
//!
//! A build also reads what the packages it depends on built, which may have
//! been out of date. Their files are in the record too, so a dependency
//! built since has the package built again.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use serde::{Deserialize, Serialize};
use spul_protocol::tool::ToolResult;

use crate::{files, output::is_cache};

/// The builds of one adapter, kept in a file between runs.
#[derive(Debug, Clone)]
pub(crate) struct Built {
    file: PathBuf,
    /// Held while the file is read and written.
    lock: Arc<Mutex<()>>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Record {
    /// The dependency hash of the target's node.
    hash: String,
    files: Files,
}

/// Each file of some packages, and what tells one version of it from another
/// without reading it.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Files(BTreeMap<PathBuf, String>);

impl Files {
    /// Those of the packages at `dirs`, their output included, but not
    /// what is installed in them, their tools' caches, or the packages inside them that are at
    /// `packages`.
    pub(crate) fn of(dirs: &[&Path], packages: &BTreeSet<&Path>) -> ToolResult<Files> {
        let mut found = BTreeMap::new();
        let mut todo: Vec<(&Path, PathBuf)> = dirs.iter().map(|d| (*d, d.to_path_buf())).collect();
        while let Some((package, dir)) = todo.pop() {
            for entry in std::fs::read_dir(&dir).map_err(|e| files::io(&dir, e))? {
                let entry = entry.map_err(|e| files::io(&dir, e))?;
                let path = entry.path();
                let kind = entry.file_type().map_err(|e| files::io(&path, e))?;
                if !kind.is_dir() {
                    // Through a link: what it leads to is what a build reads.
                    let stamp = path.metadata().map(|m| stamp(&m)).unwrap_or_default();
                    found.insert(path, stamp);
                    continue;
                }
                let name = entry.file_name();
                let installed =
                    name == "node_modules" || files::SKIP_ALWAYS.iter().any(|skip| name == *skip);
                if !installed && !packages.contains(&*path) && !is_cache(package, &path) {
                    todo.push((package, path));
                }
            }
        }
        Ok(Files(found))
    }
}

#[cfg(unix)]
fn stamp(m: &std::fs::Metadata) -> String {
    use std::os::unix::fs::MetadataExt;
    // The time of the last change too, which a tool cannot set back.
    let (written, changed) = ((m.mtime(), m.mtime_nsec()), (m.ctime(), m.ctime_nsec()));
    format!("{} {written:?} {changed:?}", m.len())
}

#[cfg(not(unix))]
fn stamp(m: &std::fs::Metadata) -> String {
    format!("{} {:?}", m.len(), m.modified().ok())
}

impl Built {
    pub(crate) fn new(file: PathBuf) -> Built {
        Built {
            file,
            lock: Arc::default(),
        }
    }

    /// Whether `target` was built at `hash`, and its files are as that build
    /// left them.
    pub(crate) fn has(&self, target: &str, hash: &str, files: &Files) -> bool {
        let _held = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.read()
            .get(target)
            .is_some_and(|r| r.hash == hash && r.files == *files)
    }

    /// Records that a build at `hash` found the files `before` and left them
    /// `after`.
    pub(crate) fn add(&self, target: &str, hash: &str, before: &Files, after: Files) {
        self.change(|all| {
            if *before == after {
                all.remove(target);
            } else {
                let hash = hash.to_string();
                all.insert(target.to_string(), Record { hash, files: after });
            }
        });
    }

    /// Forgets the build of `target`: it failed, or is to run again.
    pub(crate) fn forget(&self, target: &str) {
        self.change(|all| {
            all.remove(target);
        });
    }

    fn change(&self, change: impl FnOnce(&mut BTreeMap<String, Record>)) {
        let _held = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut all = self.read();
        change(&mut all);
        if self.write(&all).is_err() {
            // An old record must not outlive a build it knows nothing of.
            let _ = std::fs::remove_file(&self.file);
        }
    }

    /// No file, or one that cannot be read, records nothing.
    fn read(&self) -> BTreeMap<String, Record> {
        std::fs::read(&self.file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn write(&self, all: &BTreeMap<String, Record>) -> std::io::Result<()> {
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // Write then rename, so an interrupted run never leaves half a file.
        let tmp = self
            .file
            .with_extension(format!("json.{}.tmp", std::process::id()));
        std::fs::write(&tmp, serde_json::to_vec(all)?)?;
        std::fs::rename(&tmp, &self.file)
    }
}
