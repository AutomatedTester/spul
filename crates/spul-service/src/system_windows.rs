//! What running services needs to know of Windows.

use std::time::Duration;

use crate::env::percent_encoded;

/// How long a connection to the loopback may take. Windows tries a port that
/// nothing listens on again and again, for two seconds.
pub(crate) const CONNECT: Duration = Duration::from_millis(100);

/// How long a stopped server's directory has to be deleted. Windows deletes
/// no file that a process of the server's still has open as it ends.
pub(crate) const DELETE_GRACE: Duration = Duration::from_secs(5);

/// What is between the directories a variable lists.
pub(crate) const PATH_SEPARATOR: char = ';';

/// What else to say where no Redis is found.
pub(crate) const NO_REDIS: &str =
    " Redis has no build of its own for Windows: a compatible server works.";

/// A path as every program may write it: with `/`, and not in the long form
/// (`\\?\`), which few libraries take.
pub(crate) fn plain(path: &str) -> String {
    let path = path.replace('\\', "/");
    match path.strip_prefix("//?/UNC/") {
        Some(share) => format!("//{share}"),
        None => path.strip_prefix("//?/").unwrap_or(&path).to_owned(),
    }
}

/// What else to start MongoDB with.
pub(crate) const MONGOD: &[&str] = &[];

/// The URL of a path as Windows spells it: from a drive or a server, in
/// either's long form (`\\?\`) too.
pub(crate) fn file_url(path: &str) -> String {
    let path = path.replace('\\', "/");
    let (server, path) = match path.strip_prefix("//?/") {
        Some(long) => match long.strip_prefix("UNC/") {
            Some(share) => (true, share),
            None => (false, long),
        },
        None => match path.strip_prefix("//") {
            Some(share) => (true, share),
            None => (false, path.trim_start_matches('/')),
        },
    };
    let start = if server { "file://" } else { "file:///" };
    format!("{start}{}", percent_encoded(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_plain_in_every_spelling() {
        for path in [r"\\?\C:\a\b.sqlite3", r"C:\a\b.sqlite3", "C:/a/b.sqlite3"] {
            assert_eq!(plain(path), "C:/a/b.sqlite3");
        }
        for path in [r"\\?\UNC\host\a.sqlite3", r"\\host\a.sqlite3"] {
            assert_eq!(plain(path), "//host/a.sqlite3");
        }
    }

    #[test]
    fn a_windows_path_has_a_url() {
        for (path, url) in [
            (r"C:\spul\probe.js", "file:///C:/spul/probe.js"),
            (r"\\?\D:\my spul\probe.js", "file:///D:/my%20spul/probe.js"),
            (r"\\host\share\probe.js", "file://host/share/probe.js"),
            (r"\\?\UNC\host\share\probe.js", "file://host/share/probe.js"),
            ("C:/é#/probe.js", "file:///C:/%C3%A9%23/probe.js"),
            ("/spul/probe.js", "file:///spul/probe.js"),
        ] {
            assert_eq!(file_url(path), url);
        }
    }
}
