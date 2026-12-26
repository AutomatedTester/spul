//! The environment Spul gives each service it starts (`spec/services.md`,
//! "What Spul sets in a service"): the service's own `env`, then `PORT`,
//! `DATABASE_URL` and the other variables of its database, a `SPUL_SERVICE_<NAME>_URL` for each other service,
//! and, for a service with a probe, the probe's variables and the
//! `NODE_OPTIONS` or `PYTHONPATH` that load it. Its workers get the same,
//! less `PORT`, each with a token of its own.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use spul_protocol::services::Runtime;
use spul_protocol::tool::{ToolError, ToolResult};

use crate::plan::{Member, Planned};
use crate::token::TokenKey;

/// A name as it appears in an environment variable: upper-cased, with `-`
/// read as `_`.
pub fn env_name(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c == '-' {
                '_'
            } else {
                c.to_ascii_uppercase()
            }
        })
        .collect()
}

/// How probes are loaded and admitted in one session.
#[derive(Debug, Clone)]
pub struct Probes {
    pub load: ProbeLoad,
    /// Signs the token of each service and worker.
    pub key: TokenKey,
    /// The session the tokens are for.
    pub session: String,
}

/// Where the probes are, and where they connect.
#[derive(Debug, Clone)]
pub struct ProbeLoad {
    /// The daemon's WebSocket URL for service probes (`SPUL_PROBE_URL`).
    pub url: String,
    /// The Node.js probe's entry, `probe/node/dist/probe.js`.
    pub node: PathBuf,
    /// The Python probe's directory, `probe/python/src`.
    pub python: PathBuf,
}

/// What the variables are made from.
#[derive(Debug, Clone, Default)]
pub struct Environment {
    /// For each service, the URL that reaches it through the world.
    pub service_urls: BTreeMap<String, String>,
    /// For each database, the variables that carry its URL and those of the
    /// databases beside it.
    pub databases: BTreeMap<String, BTreeMap<String, String>>,
    /// The variables that send the service's requests to other hosts
    /// through the world.
    pub outside: BTreeMap<String, String>,
    /// How probes load; `None` loads none.
    pub probe: Option<Probes>,
    /// The values Spul's own process has for `NODE_OPTIONS` and
    /// `PYTHONPATH`, which a probe's are added to.
    pub inherited: BTreeMap<String, String>,
}

impl Environment {
    /// Loads probes from `load`, admitting each with a token `key` signs
    /// for `session`.
    pub fn with_probe(
        mut self,
        load: ProbeLoad,
        key: TokenKey,
        session: impl Into<String>,
    ) -> Self {
        self.probe = Some(Probes {
            load,
            key,
            session: session.into(),
        });
        self
    }

    /// The variables to set in `planned`, on top of Spul's own
    /// environment (less what [`crate::run::start`] removes from it). A
    /// database with no URL here is a tool error.
    pub fn for_service(&self, planned: &Planned) -> ToolResult<BTreeMap<String, String>> {
        let mut vars = self.shared(planned, &Member::start(&planned.name))?;
        vars.insert("PORT".into(), planned.service.port.to_string());
        Ok(vars)
    }

    /// The variables to set in `planned`'s worker of this place, which
    /// listens on nothing.
    pub fn for_worker(
        &self,
        planned: &Planned,
        worker: usize,
    ) -> ToolResult<BTreeMap<String, String>> {
        self.shared(planned, &Member::worker(&planned.name, worker))
    }

    /// What everything `planned` runs is given, with `member`'s token.
    fn shared(&self, planned: &Planned, member: &Member) -> ToolResult<BTreeMap<String, String>> {
        let service = &planned.service;
        let mut vars: BTreeMap<String, String> = service.env.clone().unwrap_or_default();
        if let Some(db) = &service.database {
            let urls = self.databases.get(db).ok_or_else(|| {
                ToolError::Internal(format!(
                    "service {} needs database {db}, which has no URL",
                    planned.name
                ))
            })?;
            vars.extend(urls.clone());
        }
        for (name, url) in &self.service_urls {
            if name != &planned.name {
                vars.insert(format!("SPUL_SERVICE_{}_URL", env_name(name)), url.clone());
            }
        }
        vars.extend(self.outside.clone());
        if let (true, Some(Probes { load, key, session })) = (service.has_probe(), &self.probe) {
            vars.insert("SPUL_PROBE_URL".into(), load.url.clone());
            vars.insert("SPUL_PROBE_TOKEN".into(), key.sign(session, member));
            vars.insert("SPUL_SERVICE".into(), planned.name.clone());
            match service.runtime {
                Runtime::Node => {
                    let import = format!("--import={}", file_url(&load.node));
                    let options = match self
                        .inherited
                        .get("NODE_OPTIONS")
                        .filter(|v| !v.trim().is_empty())
                    {
                        Some(existing) => format!("{existing} {import}"),
                        None => import,
                    };
                    vars.insert("NODE_OPTIONS".into(), options);
                }
                Runtime::Python => {
                    let dir = load.python.to_string_lossy().into_owned();
                    let path = match self.inherited.get("PYTHONPATH").filter(|v| !v.is_empty()) {
                        Some(existing) => format!("{dir}{}{existing}", path_separator()),
                        None => dir,
                    };
                    vars.insert("PYTHONPATH".into(), path);
                }
                Runtime::Ruby => {
                    return Err(ToolError::NotImplemented("the Ruby probe"));
                }
                Runtime::Other => {}
            }
        }
        Ok(vars)
    }
}

/// The `file:` URL of a file, relative to Spul's own directory if it is
/// relative. Node.js imports a path that holds a `#`, or any on Windows,
/// only so. It has no space or quote, which `NODE_OPTIONS` would split at.
fn file_url(path: &Path) -> String {
    let path = match std::path::absolute(path) {
        Ok(whole) if !path.has_root() => whole,
        _ => path.to_path_buf(),
    };
    let path = path.to_string_lossy();
    if cfg!(windows) {
        windows_url(&path)
    } else {
        format!("file://{}", percent_encoded(&path))
    }
}

/// The URL of a path as Windows spells it: from a drive or a server, in
/// either's long form (`\\?\`) too.
fn windows_url(path: &str) -> String {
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

/// A path with every byte that could mean something else in a URL escaped.
fn percent_encoded(path: &str) -> String {
    let mut encoded = String::new();
    for byte in path.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' => encoded.push(byte.into()),
            b'/' | b':' | b'-' | b'.' | b'_' | b'~' => encoded.push(byte.into()),
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

fn path_separator() -> char {
    if cfg!(windows) {
        ';'
    } else {
        ':'
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            assert_eq!(windows_url(path), url);
        }
    }

    #[test]
    fn a_relative_path_is_from_spuls_own_directory() {
        let here = std::env::current_dir().unwrap();
        let url = file_url(Path::new("dist/probe.js"));
        assert_eq!(url, file_url(&here.join("dist/probe.js")));
        assert!(url.starts_with("file:///") && url.ends_with("/dist/probe.js"));
    }
}
