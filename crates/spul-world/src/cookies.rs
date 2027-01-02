//! The cookies a world gives the browser as its app opens, and how long those
//! that a service sets last.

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

/// A service's `Set-Cookie` as the browser is to have it, when the service's
/// clock stands at `now_ms`. The browser keeps real time, so an `Expires` in
/// the session's would be over already, or years away. `Max-Age` says how long
/// that is from now, and browsers go by it where both are there.
pub(crate) fn lasting(set_cookie: &str, now_ms: f64) -> String {
    let mut expires = None;
    for attribute in set_cookie.split(';').skip(1) {
        let (name, value) = attribute.split_once('=').unwrap_or((attribute, ""));
        match name.trim().to_ascii_lowercase().as_str() {
            "max-age" => return set_cookie.to_owned(),
            // The last one that can be read counts.
            "expires" => expires = date_ms(value).or(expires),
            _ => {}
        }
    }
    match expires {
        Some(at) => {
            let left = ((at - now_ms) / 1000.0).ceil().max(0.0);
            format!("{set_cookie}; Max-Age={left}")
        }
        None => set_cookie.to_owned(),
    }
}

/// A cookie's date in milliseconds since 1970, read as browsers do (RFC 6265,
/// section 5.1.1): in any order, whatever is between its parts.
fn date_ms(date: &str) -> Option<f64> {
    const MONTHS: &str = "janfebmaraprmayjunjulaugsepoctnovdec";
    let (mut time, mut day, mut month, mut year) = (None, None, None, None);
    let between = |c: char| !c.is_ascii_alphanumeric() && c != ':';
    for part in date.split(between).filter(|part| !part.is_empty()) {
        let number = || {
            let digits = part.len() - part.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            (1..=4)
                .contains(&digits)
                .then(|| part[..digits].parse::<i64>().ok())?
        };
        let named = part.get(..3).map(str::to_ascii_lowercase);
        let named = named
            .and_then(|name| MONTHS.find(&name))
            .filter(|at| at % 3 == 0);
        if part.contains(':') {
            let parts: Option<Vec<i64>> = part.split(':').map(|n| n.parse().ok()).collect();
            if let (None, Some([h @ 0..=23, m @ 0..=59, s @ 0..=59])) = (time, parts.as_deref()) {
                time = Some(h * 3600 + m * 60 + s);
            }
        } else if let (None, Some(at)) = (month, named) {
            month = Some(at as i64 / 3 + 1);
        } else if let Some(number) = number() {
            if day.is_none() && part.len() <= 2 {
                day = Some(number).filter(|day| (1..=31).contains(day));
            } else if year.is_none() {
                year = Some(match number {
                    0..=69 => number + 2000,
                    70..=99 => number + 1900,
                    _ => number,
                });
            }
        }
    }
    let (time, day, month, year) = (time?, day?, month?, year.filter(|year| *year >= 1601)?);
    // Days since 1970, counted in years that begin in March.
    let from_march = (month + 9) % 12;
    let year = year - i64::from(month <= 2);
    let days = 365 * year + year / 4 - year / 100 + year / 400 + (153 * from_march + 2) / 5 + day
        - 719_469;
    Some(((days * 86_400 + time) * 1000) as f64)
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

    /// 1 January 2000, where a virtual clock starts.
    const START: f64 = 946_684_800_000.0;

    #[test]
    fn a_date_is_read_as_browsers_read_it() {
        for (date, ms) in [
            ("Sat, 01 Jan 2000 00:00:00 GMT", Some(START)),
            ("Saturday, 01-Jan-00 00:00:00 GMT", Some(START)),
            ("Sat Jan  1 00:00:00 2000", Some(START)),
            ("Thu, 01 Jan 1970 00:00:00 GMT", Some(0.0)),
            ("Thu, 29 Feb 2024 23:59:59 GMT", Some(1_709_251_199_000.0)),
            ("Fri, 31 Dec 9999 23:59:59 GMT", Some(253_402_300_799_000.0)),
            ("Sat, 01 Jan 2000", None),
            ("Sat, 01 Jan 2000 24:00:00 GMT", None),
            ("tomorrow", None),
            ("\u{e9}\u{e9}", None),
            ("0", None),
        ] {
            assert_eq!(date_ms(date), ms, "{date}");
        }
    }

    #[test]
    fn a_cookie_lasts_as_long_as_its_service_meant() {
        let later = START + 1_500.0;
        for (set, now, more) in [
            (
                "a=1; Expires=Sat, 01 Jan 2000 01:00:00 GMT; Path=/",
                START,
                "; Max-Age=3600",
            ),
            (
                "a=1; expires=Sat, 01 Jan 2000 00:00:02 GMT",
                later,
                "; Max-Age=1",
            ),
            (
                "a=; Expires=Thu, 01 Jan 1970 00:00:00 GMT",
                START,
                "; Max-Age=0",
            ),
            (
                "a=1; Max-Age=5; Expires=Sat, 01 Jan 2000 01:00:00 GMT",
                START,
                "",
            ),
            ("a=1; Path=/", START, ""),
            ("a=1; Expires=never", START, ""),
            // Not an attribute, but the cookie itself.
            ("expires=Sat, 01 Jan 2000 01:00:00 GMT", START, ""),
        ] {
            assert_eq!(lasting(set, now), format!("{set}{more}"));
        }
    }
}
