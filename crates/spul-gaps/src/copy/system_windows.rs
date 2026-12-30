//! How a copy is made on Windows, where a link to a file needs a right that
//! few have, and a path can be spelled in many ways.

use std::{
    fs,
    os::windows::fs::FileTypeExt,
    path::{Path, PathBuf},
};

use spul_protocol::tool::ToolResult;

use super::{io, Copying};

/// A temporary directory is its owner's alone as it is.
pub(super) fn for_owner_alone(_builder: &mut tempfile::Builder) {}

/// There is nothing to set for the owner to remove what is in `dir`.
pub(super) fn unlock(_dir: &Path) {}

pub(super) fn symlink(to: &Path, at: &Path) -> std::io::Result<()> {
    std::os::windows::fs::symlink_file(to, at)
}

impl Copying {
    /// Makes the link at `at`, for the one at `path`, which leads to `there`.
    pub(super) fn make_link(
        &mut self,
        path: &Path,
        at: &Path,
        _: &Path,
        there: &Path,
    ) -> ToolResult<()> {
        let kind = fs::symlink_metadata(path).map_err(|e| io(path, &e))?;
        if kind.file_type().is_symlink_dir() {
            return junction::create(there, at).map_err(|e| io(at, &e));
        }
        // What it leads to may not be copied yet.
        self.links
            .push((path.to_path_buf(), at.to_path_buf(), there.to_path_buf()));
        Ok(())
    }
}

/// Whether what is no text may run the original's code, so tests that need it
/// are to fail instead. A script is a program that names its
/// interpreter, and a path file may be in an encoding of the machine's own.
pub(super) fn may_lead_back(path: &Path, bytes: &[u8], places: &[(PathBuf, PathBuf)]) -> bool {
    let names = |(from, _): &(PathBuf, PathBuf)| {
        let from = from.to_string_lossy();
        bytes.windows(from.len()).any(|w| w == from.as_bytes())
    };
    let of_paths = path
        .extension()
        .is_some_and(|e| e == "pth" || e == "egg-link");
    of_paths || places.iter().any(names)
}

/// The ways a file or a message may spell `path`: also
/// with `/`, as in an address, and as a string in code. A drive ends in `\`,
/// which is left out, as in any other directory.
pub(super) fn spellings(path: &Path) -> Vec<String> {
    let path = path.to_string_lossy().into_owned();
    let path = path.trim_end_matches('\\').to_owned();
    let (slashes, escaped) = (path.replace('\\', "/"), path.replace('\\', r"\\"));
    vec![path, slashes, escaped]
}

/// `path` as tools may write it: in lower case, as Python's do, or with only
/// its drive so.
pub(super) fn other_cases(path: &str) -> Vec<String> {
    vec![path[..1].to_lowercase() + &path[1..], path.to_lowercase()]
}

/// `real`, a path without links, as people and tools write it.
pub(super) fn as_written(real: PathBuf) -> PathBuf {
    // Windows gives `\\?\C:\app`, which `cmd` and others cannot work in.
    let text = real.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(share) if share.starts_with(r"UNC\") => format!(r"\\{}", &share[4..]).into(),
        Some(plain) if plain.as_bytes().get(1) == Some(&b':') => plain.into(),
        _ => real,
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;

    #[test]
    fn a_copy_needs_no_right_to_make_links() {
        use std::os::windows::fs::symlink_file;
        let dir = tempfile::tempdir().unwrap();
        let at = |p: &str| dir.path().join(p);
        for made in ["repo", "out/lib"] {
            fs::create_dir_all(at(made)).unwrap();
        }
        for file in ["repo/one.js", "out/two.js", "out/lib/three.js"] {
            fs::write(at(file), "old").unwrap();
        }
        // Each comes before what it leads to, and through another link.
        symlink_file("b.js", at("repo/a.js")).unwrap();
        symlink_file("one.js", at("repo/b.js")).unwrap();
        symlink_file("d.js", at("repo/c.js")).unwrap();
        symlink_file(at("out/two.js"), at("repo/d.js")).unwrap();
        symlink_file("gone.js", at("repo/lost.js")).unwrap();
        junction::create(at("out/lib"), at("repo/lib")).unwrap();

        let until = Instant::now() + Duration::from_secs(60);
        let refused: Symlink = |_, _| Err(ErrorKind::PermissionDenied.into());
        let copy = Copy::with(&at("repo"), until, refused).unwrap();
        for (written, seen) in [("one.js", "a.js"), ("c.js", "d.js")] {
            copy.write(written, "new").unwrap();
            assert_eq!(copy.read(seen).unwrap(), "new", "{seen}");
        }
        copy.write("lib/three.js", "new").unwrap();
        assert!(!copy.root().join("lost.js").exists());
        for file in ["repo/one.js", "out/two.js", "out/lib/three.js"] {
            assert_eq!(fs::read_to_string(at(file)).unwrap(), "old", "{file}");
        }
    }

    #[test]
    fn a_whole_drive_is_named_like_any_directory() {
        let places = as_spelled(&[(r"D:\".into(), r"C:\copy\D".into())]);
        for named in [r"D:\src", r"d:\src"] {
            assert_eq!(moved(named, &places), r"C:\copy\D\src");
        }
    }

    #[test]
    fn a_path_is_written_as_people_write_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = real(dir.path()).unwrap();
        assert!(!path.to_string_lossy().starts_with(r"\\"), "{path:?}");
        assert_eq!(
            fs::canonicalize(&path).unwrap(),
            fs::canonicalize(dir.path()).unwrap()
        );
    }
}
