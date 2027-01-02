//! The device a test runs on: locale, time zone and viewport, set for its
//! user context through BiDi emulation (`spec/world.md`, `device`).

use serde_json::{json, Value};
use spul_browser::bidi::BidiClient;
use spul_protocol::{
    tool::{ToolError, ToolResult},
    world::Device,
};

/// Sets `device` for every page in `user_context`, those open now and
/// those opened later; a page already loaded sees it from its next load.
/// A field left out keeps the browser's own setting. A value the browser
/// rejects, such as an unknown time zone, is a tool error naming it.
pub async fn emulate(bidi: &BidiClient, user_context: &str, device: &Device) -> ToolResult<()> {
    let unmade = device.color_scheme.is_some()
        || device.reduced_motion.is_some()
        || device.user_agent.is_some()
        || device.touch.is_some()
        || device.location.is_some()
        || device.permissions.is_some();
    if unmade {
        return Err(ToolError::NotImplemented(
            "a [world] device's color_scheme, reduced_motion, user_agent, touch, location or permissions",
        ));
    }
    let scope = json!([user_context]);
    if let Some(locale) = &device.locale {
        command(
            bidi,
            "emulation.setLocaleOverride",
            json!({"locale": locale, "userContexts": scope}),
            locale,
        )
        .await?;
    }
    if let Some(timezone) = &device.timezone {
        command(
            bidi,
            "emulation.setTimezoneOverride",
            json!({"timezone": timezone, "userContexts": scope}),
            timezone,
        )
        .await?;
    }
    if let Some(v) = &device.viewport {
        let mut params = json!({
            "viewport": {"width": v.width, "height": v.height},
            "userContexts": scope,
        });
        if let Some(ratio) = v.device_pixel_ratio {
            params["devicePixelRatio"] = json!(ratio);
        }
        let what = format!("viewport {}x{}", v.width, v.height);
        command(bidi, "browsingContext.setViewport", params, &what).await?;
    }
    Ok(())
}

async fn command(bidi: &BidiClient, method: &str, params: Value, what: &str) -> ToolResult<()> {
    bidi.command(method, params)
        .await
        .map(drop)
        .map_err(|e| ToolError::Internal(format!("cannot emulate {what}: {e}")))
}
