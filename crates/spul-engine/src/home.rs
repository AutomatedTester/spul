//! Where Spul's own files are that are not in the program: the service
//! probes and the built live view.
//!
//! An installed Spul has them in the `lib` directory beside its `bin`, each
//! at its place in the Spul repository, such as `lib/liveview/dist`. One
//! built from a checkout takes them from there.

use std::path::{Path, PathBuf};

/// The directories to look for Spul's own files in, best first. An
/// installed Spul uses its own, which are of its version. Any other uses
/// those of the repository at `root` if that is Spul's, or else those of the
/// checkout it was built from.
pub fn homes(root: &Path) -> [PathBuf; 2] {
    let program = std::env::current_exe().ok();
    let program = program.map(|p| p.canonicalize().unwrap_or(p));
    let installed = program.as_deref().and_then(installed);
    match installed {
        Some(lib) => [lib, root.to_owned()],
        None => [
            root.to_owned(),
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
        ],
    }
}

/// The `lib` directory of the installation `program` is in, if it is in one.
fn installed(program: &Path) -> Option<PathBuf> {
    let bin = program.parent()?;
    let lib = bin.parent()?.join("lib");
    (bin.file_name()? == "bin" && lib.join("liveview/dist").is_dir()).then_some(lib)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_installed_spul_has_its_files_beside_it() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("bin/spul");
        // Not every program in a `bin` came with them: /usr/bin has a /usr/lib.
        std::fs::create_dir_all(dir.path().join("lib")).unwrap();
        assert_eq!(installed(&program), None);
        std::fs::create_dir_all(dir.path().join("lib/liveview/dist")).unwrap();
        assert_eq!(installed(&program), Some(dir.path().join("lib")));
        let built = dir.path().join("target/debug/spul");
        assert_eq!(installed(&built), None);
    }

    #[test]
    fn a_built_spul_looks_in_the_repository_then_where_it_was_built() {
        let [first, second] = homes(Path::new("/app"));
        assert_eq!(first, Path::new("/app"));
        assert!(second.join("probe/node").is_dir());
    }
}
