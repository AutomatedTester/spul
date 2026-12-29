//! What running services needs to know of every system but Windows.

use std::time::Duration;

use crate::env::percent_encoded;

/// How long a connection to the loopback may take. One to a port that nothing
/// listens on is refused at once.
pub(crate) const CONNECT: Duration = Duration::from_millis(1000);

/// What is between the directories a variable lists.
pub(crate) const PATH_SEPARATOR: char = ':';

/// What else to say where no Redis is found.
pub(crate) const NO_REDIS: &str = "";

/// The URL of a path.
pub(crate) fn file_url(path: &str) -> String {
    format!("file://{}", percent_encoded(path))
}
