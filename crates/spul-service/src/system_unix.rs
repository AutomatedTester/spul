//! What running services needs to know of every system but Windows.

use std::time::Duration;

use crate::env::percent_encoded;

/// How long a connection to the loopback may take. One to a port that nothing
/// listens on is refused at once.
pub(crate) const CONNECT: Duration = Duration::from_millis(1000);

/// How long a stopped server's directory has to be deleted. Once is enough,
/// but where one is given up as it starts, and may write a last file.
pub(crate) const DELETE_GRACE: Duration = Duration::from_secs(1);

/// What is between the directories a variable lists.
pub(crate) const PATH_SEPARATOR: char = ':';

/// What else to say where no Redis is found.
pub(crate) const NO_REDIS: &str = "";

/// A path as every program may write it: here there is one way.
pub(crate) fn plain(path: &str) -> String {
    path.to_owned()
}

/// What else to start MongoDB with: it would leave a socket in `/tmp`.
pub(crate) const MONGOD: &[&str] = &["--nounixsocket"];

/// The URL of a path.
pub(crate) fn file_url(path: &str) -> String {
    format!("file://{}", percent_encoded(path))
}
