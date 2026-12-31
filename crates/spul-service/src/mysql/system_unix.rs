//! What of MySQL and MariaDB is so on all systems but Windows.

use std::path::PathBuf;

/// The options that only a server here has.
pub(super) const OPTIONS: &[&str] = &["--innodb-flush-method=nosync"];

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

/// Tells MariaDB's script, which makes a server's data, where its files are
/// and to add nothing that needs the rights of an administrator.
pub(super) fn install(script: &mut tokio::process::Command, base: &std::path::Path) {
    script
        .arg("--no-defaults")
        .arg(super::option("basedir", base))
        .args(["--auth-root-authentication-method=normal", "--skip-test-db"]);
}
