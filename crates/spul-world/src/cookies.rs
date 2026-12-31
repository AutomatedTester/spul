//! The cookies a world gives the browser as its app opens.

use std::collections::BTreeMap;

use serde_json::json;
use spul_browser::bidi::BidiClient;
use spul_protocol::tool::{ToolError, ToolResult};

/// Gives the origin of `url` these cookies, in `user_context`, and says
/// whether it has any: an address such as `about:blank` has none.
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
