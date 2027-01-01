//! Device emulation per user context, against a real browser (Chrome or
//! Firefox). See `support::launch`.

mod support;

use spul_protocol::world::{Device, Viewport};
use spul_world::device::emulate;
use support::{eval, fresh, launch, navigate, serve, within};

const PROBE: &str = "JSON.stringify([navigator.language, \
    Intl.DateTimeFormat().resolvedOptions().locale, \
    Intl.DateTimeFormat().resolvedOptions().timeZone, \
    new Date(Date.UTC(2026, 0, 1)).getTimezoneOffset(), \
    innerWidth, innerHeight, devicePixelRatio])";

#[tokio::test]
async fn a_user_context_gets_its_locale_time_zone_and_viewport() {
    let Some(browser) = launch().await else {
        return;
    };
    let bidi = browser.bidi();
    let port = serve(|_, _| "<title>device</title>".into()).await;
    let url = format!("http://127.0.0.1:{port}/");
    let (uc, ctx) = fresh(bidi).await;
    let (_, other) = fresh(bidi).await;
    let device = Device {
        locale: Some("de-DE".into()),
        timezone: Some("Asia/Tokyo".into()),
        viewport: Some(Viewport {
            width: 390,
            height: 844,
            device_pixel_ratio: Some(3.0),
        }),
        ..Default::default()
    };
    within(emulate(bidi, &uc, &device)).await.unwrap();
    navigate(bidi, &ctx, &url).await;
    assert_eq!(
        eval(bidi, &ctx, PROBE).await,
        r#"["de-DE","de-DE","Asia/Tokyo",-540,390,844,3]"#
    );
    // Another user context keeps the browser's own settings.
    navigate(bidi, &other, &url).await;
    let theirs = eval(bidi, &other, PROBE).await;
    assert!(!theirs.as_str().unwrap().contains("Asia/Tokyo"), "{theirs}");
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn a_viewport_without_a_ratio_keeps_the_browsers_ratio() {
    let Some(browser) = launch().await else {
        return;
    };
    let bidi = browser.bidi();
    let port = serve(|_, _| "<title>device</title>".into()).await;
    let url = format!("http://127.0.0.1:{port}/");
    let (uc, ctx) = fresh(bidi).await;
    navigate(bidi, &ctx, &url).await;
    let before = eval(bidi, &ctx, "devicePixelRatio").await;
    let device = Device {
        viewport: Some(Viewport {
            width: 1280,
            height: 720,
            device_pixel_ratio: None,
        }),
        ..Default::default()
    };
    within(emulate(bidi, &uc, &device)).await.unwrap();
    navigate(bidi, &ctx, &url).await;
    assert_eq!(eval(bidi, &ctx, "innerWidth").await, 1280);
    assert_eq!(eval(bidi, &ctx, "devicePixelRatio").await, before);
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn an_empty_device_changes_nothing() {
    let Some(browser) = launch().await else {
        return;
    };
    let bidi = browser.bidi();
    let (uc, _) = fresh(bidi).await;
    within(emulate(bidi, &uc, &Device::default()))
        .await
        .unwrap();
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn a_time_zone_the_browser_does_not_know_is_a_tool_error() {
    let Some(browser) = launch().await else {
        return;
    };
    let bidi = browser.bidi();
    let (uc, _) = fresh(bidi).await;
    let device = Device {
        timezone: Some("Mars/Olympus_Mons".into()),
        ..Default::default()
    };
    let err = within(emulate(bidi, &uc, &device)).await.unwrap_err();
    assert!(
        matches!(&err, spul_protocol::tool::ToolError::Internal(m) if m.contains("Mars/Olympus_Mons")),
        "{err:?}"
    );
    within(browser.close()).await.unwrap();
}
