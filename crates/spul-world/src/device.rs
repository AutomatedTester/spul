//! The device a test runs on, and what the person at it answers, set for its
//! user context through BiDi (`spec/world.md`, "The device").

use std::collections::BTreeMap;

use serde_json::{json, Value};
use spul_browser::bidi::{BidiClient, BidiError};
use spul_protocol::{
    tool::{ToolError, ToolResult},
    world::{Device, PermissionAnswer},
};

/// The permission that a location needs.
const GEOLOCATION: &str = "geolocation";

/// Sets `device` for every page in `user_context`, those open now and
/// those opened later; a page already loaded sees it from its next load.
/// A field left out keeps the browser's own setting. A value the browser
/// rejects, such as an unknown time zone, is a tool error naming it, and so
/// is a setting it has no command for. [`permit`] gives the permissions.
pub async fn emulate(bidi: &BidiClient, user_context: &str, device: &Device) -> ToolResult<()> {
    let set = |method: &'static str, mut params: Value, what: String| {
        params["userContexts"] = json!([user_context]);
        async move {
            bidi.command(method, params).await.map_err(|e| match e {
                BidiError::Command { error, .. } if lacks(&error) => {
                    ToolError::NotImplemented(unsupported(&what))
                }
                e => ToolError::Internal(format!("cannot emulate {what}: {e}")),
            })
        }
    };
    if let Some(locale) = &device.locale {
        let params = json!({ "locale": locale });
        set("emulation.setLocaleOverride", params, locale.clone()).await?;
    }
    if let Some(timezone) = &device.timezone {
        let params = json!({ "timezone": timezone });
        set("emulation.setTimezoneOverride", params, timezone.clone()).await?;
    }
    if let Some(v) = &device.viewport {
        let mut params = json!({"viewport": {"width": v.width, "height": v.height}});
        if let Some(ratio) = v.device_pixel_ratio {
            params["devicePixelRatio"] = json!(ratio);
        }
        let what = format!("viewport {}x{}", v.width, v.height);
        set("browsingContext.setViewport", params, what).await?;
    }
    let mut media = serde_json::Map::new();
    if let Some(scheme) = device.color_scheme {
        media.insert("prefers-color-scheme".into(), json!(scheme.name()));
    }
    if let Some(reduced) = device.reduced_motion {
        let motion = if reduced { "reduce" } else { "no-preference" };
        media.insert("prefers-reduced-motion".into(), json!(motion));
    }
    if !media.is_empty() {
        let what = match device.reduced_motion {
            Some(_) => "reduced_motion",
            None => "color_scheme",
        };
        // One command for all: a second takes the place of the first.
        let params = json!({ "features": media });
        set("emulation.setMediaFeaturesOverride", params, what.into()).await?;
    }
    if let Some(agent) = &device.user_agent {
        let params = json!({ "userAgent": agent });
        set(
            "emulation.setUserAgentOverride",
            params,
            "user_agent".into(),
        )
        .await?;
    }
    if device.touch == Some(true) {
        let params = json!({ "maxTouchPoints": 5 });
        set("emulation.setTouchOverride", params, "touch".into()).await?;
    }
    if let Some(at) = &device.location {
        let params = json!({"coordinates": {
            "latitude": at.latitude,
            "longitude": at.longitude,
            "accuracy": at.accuracy.unwrap_or(1.0),
        }});
        set(
            "emulation.setGeolocationOverride",
            params,
            "location".into(),
        )
        .await?;
    }
    Ok(())
}

/// Whether a command's error says that the browser cannot do it at all.
fn lacks(error: &str) -> bool {
    matches!(error, "unknown command" | "unsupported operation")
}

/// What to say of a setting that the browser has no command for.
fn unsupported(what: &str) -> &'static str {
    match what {
        "reduced_motion" => "a device's reduced_motion in this browser",
        "color_scheme" => "a device's color_scheme in this browser",
        "user_agent" => "a device's user_agent in this browser",
        "touch" => "a device's touch in this browser",
        "location" => "a device's location in this browser",
        _ => "a device's locale, timezone or viewport in this browser",
    }
}

/// What the person answers when a page of `device` asks.
fn answers(device: &Device) -> BTreeMap<&str, PermissionAnswer> {
    let mut all = BTreeMap::new();
    if device.location.is_some() {
        all.insert(GEOLOCATION, PermissionAnswer::Granted);
    }
    let named = device.permissions.iter().flatten();
    all.extend(named.map(|(name, answer)| (name.as_str(), *answer)));
    all
}

/// Whether `device` has something that a page may ask for only on an origin
/// that the browser trusts.
pub fn needs_trust(device: &Device) -> bool {
    !answers(device).is_empty()
}

/// Answers for the person whatever a page of the origin of `url` asks for.
/// An address with no origin that can ask, such as `about:blank`, is left
/// alone.
pub async fn permit(
    bidi: &BidiClient,
    user_context: &str,
    device: &Device,
    url: &str,
) -> ToolResult<()> {
    let Some(origin) = origin(url) else {
        return Ok(());
    };
    for (name, answer) in answers(device) {
        let params = json!({
            "descriptor": {"name": name},
            "state": answer.name(),
            "origin": origin,
            "userContext": user_context,
        });
        let done = bidi.command("permissions.setPermission", params).await;
        done.map_err(|e| {
            let answer = answer.name();
            ToolError::Internal(format!("cannot have the permission {name} {answer}: {e}"))
        })?;
    }
    Ok(())
}

/// The scheme, host and port of a network address.
fn origin(url: &str) -> Option<&str> {
    let (scheme, rest) = url.split_once("://")?;
    if !["http", "https"].contains(&scheme.to_ascii_lowercase().as_str()) {
        return None;
    }
    let host = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    Some(&url[..scheme.len() + 3 + host])
}

/// Has every request of `user_context` carry `headers`.
pub async fn send_headers(
    bidi: &BidiClient,
    user_context: &str,
    headers: &BTreeMap<String, String>,
) -> ToolResult<()> {
    let headers: Vec<_> = headers
        .iter()
        .map(|(name, value)| json!({"name": name, "value": {"type": "string", "value": value}}))
        .collect();
    let params = json!({"headers": headers, "userContexts": [user_context]});
    let done = bidi.command("network.setExtraHeaders", params).await;
    done.map(drop)
        .map_err(|e| ToolError::Internal(format!("cannot send the world's headers: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_origin_is_what_comes_before_the_path() {
        for (url, is) in [
            ("http://shop/", Some("http://shop")),
            (
                "https://a.test:8443/x?y=http://b/",
                Some("https://a.test:8443"),
            ),
            ("http://localhost:80", Some("http://localhost:80")),
            ("http://a?b", Some("http://a")),
            ("about:blank", None),
            ("data:text/html,http://a/", None),
        ] {
            assert_eq!(origin(url), is, "{url}");
        }
    }

    #[test]
    fn a_location_may_be_asked_for_unless_the_person_says_no() {
        let mut device: Device =
            serde_json::from_value(json!({"location": {"latitude": 1, "longitude": 2}})).unwrap();
        assert_eq!(answers(&device)[GEOLOCATION], PermissionAnswer::Granted);
        let no = BTreeMap::from([(GEOLOCATION.to_owned(), PermissionAnswer::Denied)]);
        device.permissions = Some(no);
        assert_eq!(answers(&device)[GEOLOCATION], PermissionAnswer::Denied);
        assert!(!needs_trust(&Device::default()));
    }
}
