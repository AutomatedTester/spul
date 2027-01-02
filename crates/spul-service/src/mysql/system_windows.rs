//! What of MySQL and MariaDB is so on Windows alone.

use std::path::{Path, PathBuf};

use super::Flavour;

/// The options that only a server here has. MySQL's would otherwise be two
/// processes, of which the first watches the second and is the only one that
/// Spul can end. MySQL looks for this option before it reads any, so it does
/// not know it with `loose-` in front, and MariaDB has none such.
///
/// MySQL writes past Windows' cache unless told not to, and waits for the disk
/// each time. Through the cache, creating the data takes 5 s on one of
/// GitHub's machines, and not 12.
pub(super) fn options(flavour: Flavour) -> &'static [&'static str] {
    match flavour {
        Flavour::Mysql => &["--no-monitor", "--innodb-flush-method=normal"],
        Flavour::Mariadb => &[],
    }
}

/// Where servers are installed that are not on the `PATH`: a directory for
/// each version, such as `MySQL\MySQL Server 8.4` or `MariaDB 11.8`, the
/// newest first.
pub(super) fn installed() -> Vec<PathBuf> {
    let programs = PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_default());
    let mut found: Vec<(Vec<u32>, PathBuf)> = [programs.join("MySQL"), programs]
        .iter()
        .filter_map(|dir| std::fs::read_dir(dir).ok())
        .flatten()
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let name = entry.file_name().to_str()?.to_owned();
            let server = name.starts_with("MySQL Server ") || name.starts_with("MariaDB ");
            let version = name.rsplit(' ').next()?;
            let version = version.split('.').map_while(|n| n.parse().ok()).collect();
            server.then(|| (version, entry.path().join("bin")))
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().map(|(_, dir)| dir).collect()
}

/// The path of a program from the root. Servers do not take the long form that
/// Windows gives a path without its links.
pub(super) fn real(program: &Path) -> std::io::Result<PathBuf> {
    std::path::absolute(program)
}

/// MariaDB's program that makes a server's data finds the rest beside it, and
/// takes none of the options that it has elsewhere.
pub(super) fn install(_program: &mut tokio::process::Command, _base: &Path, _scratch: &Path) {}
