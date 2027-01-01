//! What a frame of another site shows, through the wired engine: the tree has
//! it, actions reach it, and the world's gate and clock hold it as they hold
//! the page. In a real browser (Chrome, or Firefox with
//! `SPUL_BROWSER=firefox`).
//!
//! These need that browser (see `LaunchOptions::from_env`). Without it a
//! test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as in CI.

use std::time::Duration;

use serde_json::{json, Value};
use spul_browser::browser::LaunchOptions;
use spul_build::driver::Driver;
use spul_daemon::{Daemon, Dispatch};
use spul_engine::Wired;
use spul_protocol::protocol::Method;

const SHOP: &str = "<h1>Shop</h1><iframe title=Payment src='http://bank.test/card'></iframe>";

const CARD: &str = "<label>Number <input id=number></label>\
    <label>Kind <select id=kind><option>Debit<option>Credit</select></label>\
    <button onclick='pay()'>Pay</button><p id=said></p>\
    <script>async function pay() {\
      const reply = await fetch('/pay');\
      said.textContent = `${await reply.text()} ${number.value} ${kind.value} ${new Date().getFullYear()}`;\
    }</script>";

#[tokio::test]
async fn a_card_form_of_another_site_is_paid_with() {
    let Some(options) = LaunchOptions::from_env() else {
        assert!(
            std::env::var_os("SPUL_REQUIRE_BROWSER").is_none(),
            "SPUL_REQUIRE_BROWSER is set but no driver was found"
        );
        eprintln!("skipped: no driver (set SPUL_CHROMEDRIVER)");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let mut toml = "[world]\nclock = { start = \"2031-01-01T00:00:00Z\" }\n".to_owned();
    for (name, url, body) in [
        ("shop", "http://shop.test/", SHOP),
        ("card", "http://bank.test/card", CARD),
        ("pay", "http://bank.test/pay", "Paid"),
    ] {
        toml.push_str(&format!(
            "[world.fixtures.{name}]\nmatch = {{ url = \"{url}\" }}\n\
             response = {{ headers = {{ content-type = \"text/html\" }}, body = {body:?} }}\n"
        ));
    }
    std::fs::write(dir.path().join("spul.toml"), toml).unwrap();
    let engine = Wired::new(Driver::new(dir.path()), dir.path().join("timelines"))
        .unwrap()
        .with_browser(Some(options));
    let daemon = Daemon::new(engine);
    let session = daemon.call(Method::SessionNew, json!({})).await.unwrap()["session"].clone();
    let call = |method: Method, mut params: Value| {
        params["session"] = session.clone();
        let call = tokio::time::timeout(Duration::from_secs(60), daemon.call(method, params));
        async { call.await.expect("timed out").unwrap() }
    };
    let act = |intent: &str, role: &str, name: &str, text: Option<&str>| {
        let mut params = json!({"intent": intent, "locator": {"role": role, "name": name}});
        if let Some(text) = text {
            params["text"] = json!(text);
        }
        call(Method::ActPerform, params)
    };
    call(Method::AppOpen, json!({"url": "http://shop.test/"})).await;
    act("type", "textbox", "Number", Some("4242")).await;
    act("choose", "combobox", "Kind", Some("Credit")).await;
    act("tap", "button", "Pay", None).await;
    let tree = call(Method::TreeGet, json!({})).await.to_string();
    assert!(tree.contains("Paid 4242 Credit 2031"), "{tree}");
    call(Method::SessionEnd, json!({})).await;
}
