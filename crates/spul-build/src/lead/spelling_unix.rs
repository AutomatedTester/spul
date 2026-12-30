//! How every system but Windows spells paths and the names of variables: in
//! one way.

use std::{
    borrow::Cow,
    ffi::OsStr,
    path::{Path, PathBuf},
};

/// What a whole path in a test starts with.
#[cfg(test)]
pub(super) const DRIVE: &str = "";

/// Whether two variables are one.
pub(super) fn same_name(a: &OsStr, b: &OsStr) -> bool {
    a == b
}

/// `path` as others spell it, which is as it is.
pub(super) fn plain(path: &Path) -> PathBuf {
    path.to_path_buf()
}

/// There are no drives.
pub(super) fn on_this_drive(_path: &str) -> bool {
    false
}

/// How long the drive that `text` starts with is: there are none.
pub(super) fn drive_at(_text: &str) -> usize {
    0
}

/// `path` with its names apart as they are.
pub(super) fn spelled<'a>(path: &'a str, _separator: &str) -> Cow<'a, str> {
    path.into()
}

pub(super) fn is_program(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// `c`, which starts a path, in either case.
pub(super) fn either_of(c: char) -> [char; 2] {
    [c.to_ascii_lowercase(), c.to_ascii_uppercase()]
}

/// What follows the path `place` in `text`, which starts with it, and what
/// is between its names there.
pub(super) fn after_place<'a>(text: &'a str, place: &str) -> Option<(&'a str, &'static str)> {
    Some((text.strip_prefix(place)?, "/"))
}

#[cfg(test)]
mod tests {
    use super::super::*;

    #[test]
    fn a_tool_that_was_not_copied_is_still_found() {
        let (root, copy) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let root = root.path().canonicalize().unwrap();
        for file in ["tool", "both"] {
            std::fs::write(root.join(file), "").unwrap();
        }
        std::fs::write(copy.path().join("both"), "").unwrap();
        let lead = Lead::new(&root, copy.path(), &[("/srv/www".into(), "/c/www".into())]);
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(root.join("tool"), mode).unwrap();
        std::fs::write(root.join("data"), "").unwrap();
        let led = |file: &str| lead.value(OsStr::new("APP"), root.join(file).as_os_str());
        assert_eq!(led("tool"), root.join("tool"));
        assert_eq!(led("both"), copy.path().join("both"));
        assert_eq!(led("data"), copy.path().join("data"));
        assert_eq!(led("/srv/www/out"), Path::new("/c/www/out"));
        // One that is yet to be written is written in the copy.
        assert_eq!(led("new"), copy.path().join("new"));
    }

    #[test]
    fn a_path_through_a_link_is_led_as_well() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path().canonicalize().unwrap();
        let (real, link) = (dir.join("data/app"), dir.join("app"));
        std::fs::create_dir_all(&real).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let lead = Lead::new(&real, Path::new("/c"), &[]);
        let led = |text: String| lead.value(OsStr::new("OUT"), OsStr::new(&text));
        let link = link.display();
        assert_eq!(led(format!("{link}")), "/c");
        assert_eq!(led(format!("{link}/new/out.txt")), "/c/new/out.txt");
        assert_eq!(led(format!("file:{link}/db?mode=rw")), "file:/c/db?mode=rw");
        assert_eq!(led(format!("file://{link}/a,{link}/b")), "file:///c/a,/c/b");
        assert_eq!(led(format!("http:/{link}")), *format!("http:/{link}"));
    }
}
