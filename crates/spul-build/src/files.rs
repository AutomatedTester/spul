//! Finding the files that feed a target's hash.

use std::path::{Path, PathBuf};

use crate::{output, ruby};
use spul_protocol::tool::{ToolError, ToolResult};

/// Directories skipped at the top of a package: build output and
/// dependencies.
pub const SKIP_DIRS: &[&str] = &["target", "node_modules", "dist"];

/// Directories skipped at any depth: version control data, and the
/// environments and caches Python writes.
pub const SKIP_ALWAYS: &[&str] = &[
    ".git",
    ".hg",
    ".jj",
    ".svn",
    ".venv",
    "__pycache__",
    ".pytest_cache",
];

/// Where npm, pnpm and Yarn write down which packages they installed, inside
/// the `node_modules` they made.
const INSTALLED: &[&str] = &[
    ".package-lock.json",
    ".pnpm/lock.yaml",
    ".yarn-integrity",
    ".yarn-state.yml",
];

/// How those records name a package that comes from a directory on this
/// machine. They do not say what is in it.
const LOCAL: &[&str] = &[
    "file:",
    "link:",
    "portal:",
    "type: directory",
    "\"link\": true",
];

/// The records of what is installed in `dir`, when `dir` is a `node_modules`
/// that a package manager made. They stand for the packages, which can be
/// thousands of files, so a package edited by hand after it was installed
/// is not noticed. There can be two: pnpm leaves npm's behind.
///
/// Empty when the files have to be read: no record, as in a test's fixture,
/// or one that names a package from a local directory.
pub(crate) fn installed(dir: &Path) -> Vec<PathBuf> {
    if dir.file_name() != Some("node_modules".as_ref()) {
        return Vec::new();
    }
    let records = INSTALLED.iter().map(|record| dir.join(record));
    let records: Vec<_> = records.filter(|record| record.is_file()).collect();
    let complete = |record: &PathBuf| {
        std::fs::read_to_string(record).is_ok_and(|text| !names_local_package(&text))
    };
    if records.iter().all(complete) {
        records
    } else {
        Vec::new()
    }
}

/// Whether an install in `dir`, a `node_modules`, came to its end, which is
/// when package managers write their record.
pub(crate) fn recorded(dir: &Path) -> bool {
    INSTALLED.iter().any(|record| dir.join(record).is_file())
}

/// Whether an install record names a package from a local directory. A word
/// that only ends like one does not count: every pnpm record has
/// `excludeLinksFromLockfile:`.
fn names_local_package(record: &str) -> bool {
    LOCAL.iter().any(|local| {
        record
            .match_indices(local)
            .any(|(at, _)| !record[..at].ends_with(|c: char| c.is_alphanumeric()))
    })
}

/// Every file under `dir`, sorted, following symlinked files. Skips
/// [`SKIP_DIRS`] directly under `dir`, [`SKIP_ALWAYS`] anywhere, and
/// subdirectories holding any of the `markers` files (another package's
/// root). No markers skip no subdirectory. Packages installed further down
/// count as the record of what is installed.
pub fn walk(dir: &Path, markers: &[&str]) -> ToolResult<Vec<PathBuf>> {
    walk_but(dir, markers, &|_, _| false)
}

/// [`walk`], but for the paths that `skip` names, told whether each is a
/// directory.
pub(crate) fn walk_but(
    dir: &Path,
    markers: &[&str],
    skip: &dyn Fn(&Path, bool) -> bool,
) -> ToolResult<Vec<PathBuf>> {
    let mut out = Vec::new();
    visit(dir, markers, skip, true, &mut out)?;
    out.sort();
    Ok(out)
}

/// Every file under `dir`, sorted, with nothing skipped: a directory that is
/// served whole. Follows links, but none back to a directory it is in.
pub(crate) fn walk_all(dir: &Path) -> ToolResult<Vec<PathBuf>> {
    fn visit(dir: &Path, inside: &mut Vec<PathBuf>, out: &mut Vec<PathBuf>) -> ToolResult<()> {
        let real = dir.canonicalize().map_err(|e| io(dir, e))?;
        if inside.contains(&real) {
            return Ok(());
        }
        inside.push(real);
        for entry in std::fs::read_dir(dir).map_err(|e| io(dir, e))? {
            let path = entry.map_err(|e| io(dir, e))?.path();
            if path.is_dir() {
                visit(&path, inside, out)?;
            } else if path.is_file() {
                out.push(path);
            }
        }
        inside.pop();
        Ok(())
    }
    let mut out = Vec::new();
    visit(dir, &mut Vec::new(), &mut out)?;
    out.sort();
    Ok(out)
}

/// The manifests of the packages Spul builds: what a package is and needs.
pub const MANIFESTS: &[&str] = &[
    "package.json",
    "pyproject.toml",
    "Cargo.toml",
    ruby::GEMFILE,
];

/// Every file under `dir`, nested packages included, sorted: code as
/// someone wrote it. Skips what tools write at any depth: hidden
/// directories, dependencies and environments, Python's caches and package
/// metadata, what Rails and Bundler write, the files that TypeScript, ESLint
/// and Next.js write among the sources, and the build output beside a
/// manifest or directly under `dir`.
pub fn walk_code(dir: &Path) -> ToolResult<Vec<PathBuf>> {
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(at) = todo.pop() {
        let package = at == dir || MANIFESTS.iter().any(|m| at.join(m).is_file());
        let python = at.join("pyproject.toml").is_file();
        for entry in std::fs::read_dir(&at).map_err(|e| io(&at, e))? {
            let entry = entry.map_err(|e| io(&at, e))?;
            let path = entry.path();
            let kind = entry.file_type().map_err(|e| io(&path, e))?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if kind.is_dir() {
                let is_written = name.starts_with('.')
                    || matches!(name.as_ref(), "node_modules" | "__pycache__")
                    || name.ends_with(".egg-info")
                    || (package && SKIP_DIRS.contains(&name.as_ref()))
                    || (python && name == "build")
                    || ruby::is_written(&path)
                    || path.join("pyvenv.cfg").is_file();
                if !is_written {
                    todo.push(path);
                }
            } else if output::is_by_tools(&name) {
                continue;
            } else if kind.is_file()
                // Follow links to files; links to directories could loop.
                || (kind.is_symlink() && std::fs::metadata(&path).is_ok_and(|m| m.is_file()))
            {
                out.push(path);
            }
        }
    }
    out.sort();
    Ok(out)
}

fn visit(
    dir: &Path,
    markers: &[&str],
    skip: &dyn Fn(&Path, bool) -> bool,
    top: bool,
    out: &mut Vec<PathBuf>,
) -> ToolResult<()> {
    let entries = std::fs::read_dir(dir).map_err(|e| io(dir, e))?;
    for entry in entries {
        let entry = entry.map_err(|e| io(dir, e))?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| io(&path, e))?;
        if skip(&path, kind.is_dir()) {
            continue;
        }
        if kind.is_dir() {
            let skipped = SKIP_ALWAYS.contains(&name.as_ref())
                || (top && SKIP_DIRS.contains(&name.as_ref()))
                || markers.iter().any(|m| path.join(m).is_file());
            if skipped {
                continue;
            }
            let records = installed(&path);
            if records.is_empty() {
                visit(&path, markers, skip, false, out)?;
            } else {
                out.extend(records);
            }
        } else if kind.is_file() {
            out.push(path);
        } else if kind.is_symlink() {
            // Follow links to files; links to directories could loop.
            if std::fs::metadata(&path).is_ok_and(|m| m.is_file()) {
                out.push(path);
            }
        }
    }
    Ok(())
}

pub(crate) fn io(path: &Path, e: std::io::Error) -> ToolError {
    ToolError::Internal(format!("cannot read {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn walks_sources_and_skips_build_output_hidden_and_nested_packages() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        for f in [
            "Cargo.toml",
            "src/lib.rs",
            "src/deep/mod.rs",
            "tests/it.rs",
            "target/debug/junk",
            "node_modules/x/index.js",
            ".git/config",
            "nested/Cargo.toml",
            "nested/src/lib.rs",
        ] {
            let p = root.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "x").unwrap();
        }
        let got: Vec<_> = walk(root, &["Cargo.toml"])
            .unwrap()
            .into_iter()
            .map(|p| {
                p.strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        assert_eq!(
            got,
            ["Cargo.toml", "src/deep/mod.rs", "src/lib.rs", "tests/it.rs"]
        );
    }

    #[test]
    fn build_output_is_skipped_only_at_the_package_root() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        for f in [
            "src/target/mod.rs",
            "tests/fixtures/dist/x.json",
            "dist/out.js",
            ".cargo/config.toml",
            ".git/HEAD",
        ] {
            let p = root.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "x").unwrap();
        }
        let got: Vec<_> = walk(root, &["Cargo.toml"])
            .unwrap()
            .into_iter()
            .map(|p| {
                p.strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        assert_eq!(
            got,
            [
                ".cargo/config.toml",
                "src/target/mod.rs",
                "tests/fixtures/dist/x.json"
            ]
        );
    }

    #[test]
    fn code_leaves_out_what_rails_and_bundler_write() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        for f in [
            "Gemfile",
            "storage/kept.rs",
            "shop/config.ru",
            "shop/Gemfile",
            "shop/app/models/log/entry.rb",
            "shop/log/production.log",
            "shop/public/assets/app-1.css",
            "shop/public/robots.txt",
            "shop/storage/upload",
            "shop/tmp/pids/server.pid",
            "shop/vendor/bundle/ruby/3.3.0/gems/x/x.rb",
            "other/log/kept.txt",
        ] {
            let p = root.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "x").unwrap();
        }
        let got = walk_code(root).unwrap();
        let expected = [
            "Gemfile",
            "other/log/kept.txt",
            "shop/Gemfile",
            "shop/app/models/log/entry.rb",
            "shop/config.ru",
            "shop/public/robots.txt",
            "storage/kept.rs",
        ];
        assert_eq!(got, expected.map(|f| root.join(f)));
    }

    #[test]
    fn installed_packages_count_as_what_their_installer_wrote_down() {
        for record in [
            ".package-lock.json",
            ".pnpm/lock.yaml",
            ".yarn-integrity",
            ".yarn-state.yml",
        ] {
            let t = tempfile::tempdir().unwrap();
            let packages = t.path().join("tests/wdio/node_modules");
            for f in ["dep/index.js", "dep/lib/deep.js", record] {
                let p = packages.join(f);
                fs::create_dir_all(p.parent().unwrap()).unwrap();
                fs::write(p, "x").unwrap();
            }
            fs::write(t.path().join("tests/wdio/session.mjs"), "x").unwrap();
            let got = walk(t.path(), &["Cargo.toml"]).unwrap();
            assert_eq!(
                got,
                [
                    packages.join(record),
                    t.path().join("tests/wdio/session.mjs")
                ]
            );
        }
    }

    #[test]
    fn every_record_of_what_is_installed_counts() {
        let t = tempfile::tempdir().unwrap();
        let packages = t.path().join("tests/node_modules");
        for f in [".package-lock.json", ".pnpm/lock.yaml", "dep/index.js"] {
            let p = packages.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "x").unwrap();
        }
        assert_eq!(
            walk(t.path(), &["Cargo.toml"]).unwrap(),
            [
                packages.join(".package-lock.json"),
                packages.join(".pnpm/lock.yaml")
            ],
            "pnpm leaves npm's record behind"
        );
    }

    #[test]
    fn packages_from_a_local_directory_are_read_whole() {
        for (record, text, whole) in [
            (".package-lock.json", r#"{"resolved": "file:../lib"}"#, true),
            (
                ".package-lock.json",
                r#"{"resolved": "../lib", "link": true}"#,
                true,
            ),
            (
                ".package-lock.json",
                r#"{"resolved": "https://registry.npmjs.org/a/-/a-1.0.0.tgz"}"#,
                false,
            ),
            (
                ".pnpm/lock.yaml",
                "resolution: {directory: ../lib, type: directory}",
                true,
            ),
            (
                ".pnpm/lock.yaml",
                "settings:\n  excludeLinksFromLockfile: false",
                false,
            ),
            (".yarn-integrity", r#"["lib@file:../lib"]"#, true),
            (".yarn-state.yml", r#""lib@portal:../lib":"#, true),
        ] {
            let t = tempfile::tempdir().unwrap();
            let packages = t.path().join("tests/node_modules");
            for (f, text) in [(record, text), ("lib/index.js", "x")] {
                let p = packages.join(f);
                fs::create_dir_all(p.parent().unwrap()).unwrap();
                fs::write(p, text).unwrap();
            }
            let got = walk(t.path(), &["Cargo.toml"]).unwrap();
            assert_eq!(
                got.contains(&packages.join("lib/index.js")),
                whole,
                "{record}: {text}"
            );
        }
    }

    #[test]
    fn a_node_modules_someone_wrote_is_read_whole() {
        let t = tempfile::tempdir().unwrap();
        let fixture = t.path().join("tests/fixture/node_modules/dep/index.js");
        fs::create_dir_all(fixture.parent().unwrap()).unwrap();
        fs::write(&fixture, "x").unwrap();
        assert_eq!(walk(t.path(), &["Cargo.toml"]).unwrap(), [fixture]);
    }

    #[cfg(unix)]
    #[test]
    fn follows_symlinked_files() {
        let t = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("real.rs"), "x").unwrap();
        fs::create_dir(t.path().join("src")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("real.rs"), t.path().join("src/link.rs"))
            .unwrap();
        let got = walk(t.path(), &["Cargo.toml"]).unwrap();
        assert_eq!(got, [t.path().join("src/link.rs")]);
    }

    #[test]
    fn a_missing_directory_is_a_tool_error() {
        let t = tempfile::tempdir().unwrap();
        assert!(walk(&t.path().join("nope"), &["Cargo.toml"]).is_err());
    }
}
