//! The references a value of `env` can hold: `${port}`,
//! `${services.<name>.<part>}` and `${databases.<name>.<part>}`
//! (`spec/services.md`, "The port a service listens on" and "The names an app
//! has for an address").

use std::collections::BTreeMap;

use percent_encoding::percent_decode_str;
use spul_protocol::tool::{ToolError, ToolResult};
use url::Url;

/// What a reference names.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Kind {
    /// The port of the service whose `env` it is: it has no name or part.
    Port,
    Service,
    Database,
}

/// The port a service listens on.
pub(crate) const PORT: &str = "${port}";

const KINDS: [(&str, Kind); 3] = [
    (PORT, Kind::Port),
    ("${services.", Kind::Service),
    ("${databases.", Kind::Database),
];

/// The value of the variable `var`, with each reference in it replaced by what
/// `give` has for its kind, name and part. An error names `of`, whose `env`
/// it is, and the variable.
pub(crate) fn expand(
    of: &str,
    var: &str,
    value: &str,
    give: impl Fn(Kind, &str, &str) -> Result<String, String>,
) -> ToolResult<String> {
    let (mut given, mut rest) = (String::new(), value);
    let refused = |what: &str, why: &str| {
        ToolError::Internal(format!("{of}: {var} in its env has {what}: {why}"))
    };
    loop {
        let next = KINDS.iter();
        let next = next.filter_map(|(opens, kind)| Some((rest.find(opens)?, *opens, *kind)));
        let Some((at, opens, kind)) = next.min_by_key(|(at, ..)| *at) else {
            given.push_str(rest);
            return Ok(given);
        };
        given.push_str(&rest[..at]);
        let found = &rest[at..];
        let Some(end) = found.find('}') else {
            return Err(refused(found, "it has no closing }"));
        };
        let inner = found.get(opens.len()..end).unwrap_or_default();
        let (name, part) = inner.split_once('.').unwrap_or((inner, ""));
        let what = &found[..=end];
        given.push_str(&give(kind, name, part).map_err(|why| refused(what, &why))?);
        rest = &found[end + 1..];
    }
}

/// Expands each value of `env`, as [`expand`] does.
pub(crate) fn expand_all(
    of: &str,
    env: &BTreeMap<String, String>,
    give: impl Fn(Kind, &str, &str) -> Result<String, String>,
) -> ToolResult<BTreeMap<String, String>> {
    env.iter()
        .map(|(var, value)| Ok((var.clone(), expand(of, var, value, &give)?)))
        .collect()
}

/// Whether what `kind` names has such a part, or why not.
pub(crate) fn check_part(kind: Kind, part: &str) -> Result<(), String> {
    let (parts, all): (&[&str], _) = match kind {
        Kind::Port => return Ok(()),
        Kind::Service => (&["url", "host", "port"], "url, host or port"),
        Kind::Database => (
            &["url", "host", "port", "user", "password", "name"],
            "url, host, port, user, password or name",
        ),
    };
    if parts.contains(&part) {
        return Ok(());
    }
    Err(format!("after the name comes {all}"))
}

/// The URL of a database, for what refers to it.
#[derive(Debug, Clone, PartialEq)]
pub struct DatabaseUrl {
    /// What the database's variable carries, in the form its table gives.
    pub given: String,
    /// The same in the usual form, which its parts are read from.
    pub usual: String,
}

impl DatabaseUrl {
    /// That of a database whose table gives no form.
    pub fn usual(url: String) -> DatabaseUrl {
        DatabaseUrl {
            given: url.clone(),
            usual: url,
        }
    }

    /// What a reference to `part` gives, or why it gives nothing.
    pub(crate) fn part(&self, name: &str) -> Result<String, String> {
        match name {
            "url" => Ok(self.given.clone()),
            _ => part(&self.usual, name),
        }
    }
}

/// One part of a URL, or why it cannot be given.
pub(crate) fn part(url: &str, part: &str) -> Result<String, String> {
    if part == "url" {
        return Ok(url.to_owned());
    }
    let parsed = Url::parse(url).map_err(|e| format!("its URL cannot be read: {e}"))?;
    let found = match part {
        "host" => parsed.host_str(),
        "port" => {
            return parsed
                .port_or_known_default()
                .map(|p| p.to_string())
                .ok_or_else(|| lacks(part))
        }
        "user" => Some(parsed.username()),
        "password" => parsed.password(),
        "name" => parsed.path().strip_prefix('/'),
        _ => None,
    };
    let found = found.filter(|found| !found.is_empty());
    let decoded = percent_decode_str(found.ok_or_else(|| lacks(part))?).decode_utf8();
    decoded
        .map(Into::into)
        .map_err(|_| format!("the {part} in its URL is no text"))
}

fn lacks(part: &str) -> String {
    format!("its URL has no {part}")
}
