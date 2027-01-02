//! What of MySQL and MariaDB is so on all systems but Windows.

use std::path::{Path, PathBuf};

use super::Flavour;

/// The options that only a server here has.
pub(super) fn options(_flavour: Flavour) -> &'static [&'static str] {
    &["--innodb-flush-method=nosync"]
}

/// Where servers are installed that are not on the `PATH`, as what only a
/// service manager starts often is not.
pub(super) fn installed() -> Vec<PathBuf> {
    [
        "/usr/sbin",
        "/usr/libexec",
        "/usr/local/sbin",
        "/usr/local/mysql/bin",
        "/usr/local/opt/mysql/bin",
        "/usr/local/opt/mariadb/bin",
        "/opt/homebrew/opt/mysql/bin",
        "/opt/homebrew/opt/mariadb/bin",
    ]
    .map(PathBuf::from)
    .into()
}

/// The path of a program with no link in it.
pub(super) fn real(program: &Path) -> std::io::Result<PathBuf> {
    program.canonicalize()
}

/// Tells MariaDB's script, which makes a server's data, where its files are
/// and to add nothing that needs the rights of an administrator.
pub(super) fn install(script: &mut tokio::process::Command, base: &Path, scratch: &Path) {
    script
        .arg("--no-defaults")
        .arg(super::option("basedir", base))
        .arg(super::option("tmpdir", scratch))
        .args(["--auth-root-authentication-method=normal", "--skip-test-db"]);
}
