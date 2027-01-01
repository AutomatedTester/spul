//! The files that `upload` picks: what they are called and where they are.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use spul_protocol::protocol::{Error, ErrorKind};
use spul_timeline::Hash;

use crate::ActResult;

/// A file to pick.
#[derive(Debug, PartialEq)]
pub(crate) struct File {
    /// Where the browser finds it.
    pub at: PathBuf,
    /// What the timeline says of it: its path from the root of the repository
    /// and what is in it, so that runs compare on any machine.
    pub record: Value,
}

/// The files at `paths`, each from `root` unless it is absolute. All have to
/// be in `root`: a test, or an agent, gets to send an app what the repository
/// holds, and not what else is on the machine.
pub(crate) fn files(root: Option<&Path>, paths: Option<&[String]>) -> ActResult<Vec<File>> {
    let paths = paths.unwrap_or_default();
    if paths.is_empty() {
        return Err(invalid("upload needs the files to pick".into()));
    }
    let root = root.ok_or_else(|| {
        Error::new(
            ErrorKind::ToolError,
            "upload has no repository to take files from",
        )
    })?;
    let real_root = root.canonicalize().map_err(|e| {
        Error::new(
            ErrorKind::ToolError,
            format!("the repository {} cannot be read: {e}", root.display()),
        )
    })?;
    paths
        .iter()
        .map(|path| {
            let real = root.join(path).canonicalize().map_err(|e| {
                invalid(format!(
                    "no file {path} to upload: {e}. A path starts at the root of the \
                     repository, {}",
                    root.display()
                ))
            })?;
            let within = real.strip_prefix(&real_root).map_err(|_| {
                invalid(format!(
                    "{path} is outside the repository, {}, and upload takes files from there alone",
                    root.display()
                ))
            })?;
            if !real.is_file() {
                return Err(invalid(format!("{path} is no file")));
            }
            let bytes =
                std::fs::read(&real).map_err(|e| invalid(format!("{path} cannot be read: {e}")))?;
            let parts: Vec<_> = within.iter().map(|part| part.to_string_lossy()).collect();
            Ok(File {
                // Not the real path itself: Windows writes that one in a way
                // that browsers do not take.
                at: root.join(within),
                record: json!({
                    "path": parts.join("/"),
                    "bytes": bytes.len(),
                    "hash": Hash::of(&bytes).0,
                }),
            })
        })
        .collect()
}

fn invalid(message: String) -> Error {
    Error::new(ErrorKind::InvalidParams, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// This crate, as a repository.
    fn root() -> &'static Path {
        Path::new(env!("CARGO_MANIFEST_DIR"))
    }

    fn of(path: &str) -> ActResult<Vec<File>> {
        files(Some(root()), Some(&[path.to_owned()]))
    }

    #[test]
    fn a_file_is_known_by_its_path_from_the_root() {
        let absolute = root().join("src").join("upload.rs");
        for path in [
            "src/upload.rs",
            "src/../src/upload.rs",
            absolute.to_str().unwrap(),
        ] {
            let file = of(path).unwrap().remove(0);
            assert_eq!(file.record["path"], "src/upload.rs", "{path}");
            assert_eq!(file.at, absolute, "{path}");
            let bytes = std::fs::read(&absolute).unwrap();
            assert_eq!(file.record["hash"], json!(Hash::of(&bytes).0));
        }
    }

    #[test]
    fn what_is_no_file_of_the_repository_is_not_picked() {
        for (path, why) in [
            ("src/none.rs", "no file src/none.rs"),
            ("src", "src is no file"),
            ("../spul-browser/Cargo.toml", "outside the repository"),
        ] {
            let error = of(path).unwrap_err();
            assert_eq!(error.data.kind, ErrorKind::InvalidParams, "{path}");
            assert!(error.message.contains(why), "{}", error.message);
        }
        let none = files(Some(root()), Some(&[])).unwrap_err();
        assert_eq!(none.data.kind, ErrorKind::InvalidParams);
    }
}
