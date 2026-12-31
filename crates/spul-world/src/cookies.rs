//! The cookies a world gives the browser as its app opens.

use std::collections::BTreeMap;

use serde_json::json;
use spul_browser::bidi::BidiClient;
use spul_protocol::tool::{ToolError, ToolResult};

/// Why a browser could not have this cookie as it is, if so. Browsers do not
/// agree on what to make of one.
pub fn unfit(name: &str, value: &str) -> Option<&'static str> {
    let in_name = |b: u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b);
    if name.is_empty() || !name.bytes().all(in_name) {
        return Some("its name is not one that a cookie can have");
    }
    if name.to_ascii_lowercase().starts_with("__http-") {
        return Some("only a server can set one of that name");
    }
    let in_value = |b: u8| (b' '..=b'~').contains(&b) && b != b';';
    if !value.bytes().all(in_value) {
        return Some("its value has a letter beyond ASCII, a semicolon or a line's end: encode it as the app does");
    }
    (value.trim() != value).then_some("its value begins or ends with a space")
}

/// Gives the host of `url` these cookies, in `user_context`, and says
/// whether it can have any: an address such as `about:blank` has none.
pub async fn give(
    bidi: &BidiClient,
    user_context: &str,
    cookies: &BTreeMap<String, String>,
    url: &str,
) -> ToolResult<bool> {
    let Some((host, secure)) = host(url) else {
        return Ok(false);
    };
    for (name, value) in cookies {
        let lower = name.to_ascii_lowercase();
        if !secure
            && ["__host-", "__secure-"]
                .iter()
                .any(|p| lower.starts_with(p))
        {
            return Err(ToolError::Internal(format!(
                "cannot give {host} the cookie {name}: one of that name needs an https address"
            )));
        }
        let params = json!({
            "cookie": {
                "name": name,
                "value": {"type": "string", "value": value},
                "domain": host,
                "path": "/",
                "httpOnly": false,
                "secure": secure,
                "sameSite": "lax",
            },
            "partition": {"type": "storageKey", "userContext": user_context},
        });
        let given = bidi.command("storage.setCookie", params).await;
        given.map_err(|e| {
            ToolError::Internal(format!("cannot give {host} the cookie {name}: {e}"))
        })?;
    }
    Ok(true)
}

/// The host of a network address, without its port, and whether it is `https`.
fn host(url: &str) -> Option<(String, bool)> {
    let origin = crate::device::origin(url)?;
    let (scheme, host) = origin.split_once("://")?;
    // An IPv6 address has colons of its own, within brackets.
    let port = host.rfind(':').filter(|at| !host[*at..].contains(']'));
    let host = &host[..port.unwrap_or(host.len())];
    Some((
        host.to_ascii_lowercase(),
        scheme.eq_ignore_ascii_case("https"),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_browser_would_change_or_refuse_is_said() {
        for (name, value) in [
            ("consent", ""),
            ("__Host-a", "{\"a\": 1, \"b\": 2}"),
            ("a", "b=c"),
        ] {
            assert_eq!(unfit(name, value), None, "{name}={value}");
        }
        for (name, value) in [
            ("", "1"),
            ("a b", "1"),
            ("a", "\u{e9}"),
            ("a", "1; b"),
            ("a", "1\n"),
            ("a", " 1"),
            ("__Http-a", "1"),
        ] {
            assert!(unfit(name, value).is_some(), "{name}={value}");
        }
    }

    #[test]
    fn a_cookie_is_for_a_host_whatever_its_port() {
        for (url, named) in [
            ("http://shop.test/a?b", Some(("shop.test", false))),
            ("HTTPS://Shop.test:8443", Some(("shop.test", true))),
            ("http://me:pw@127.0.0.1:80/", Some(("127.0.0.1", false))),
            ("http://[::1]:80/", Some(("[::1]", false))),
            ("http://[::1]", Some(("[::1]", false))),
            ("about:blank", None),
            ("data:text/html,x", None),
        ] {
            let named = named.map(|(host, secure)| (host.to_owned(), secure));
            assert_eq!(host(url), named, "{url}");
        }
    }
}
