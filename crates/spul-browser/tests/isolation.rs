//! Tabs in user contexts of their own, against a real headless browser
//! (Chrome or Firefox): each test gets its own cookies and storage, and
//! its probe's messages.
//!
//! These need a browser; see `support::launch`.

mod support;

use std::sync::Arc;

use serde_json::json;
use spul_browser::BrowserSession;
use spul_protocol::protocol::{LogLevel, ProbeMessage};
use support::{launch, serve, within};

fn log(text: &str) -> ProbeMessage {
    ProbeMessage::Log {
        level: LogLevel::Info,
        text: text.into(),
    }
}

async fn eval(tab: &spul_browser::browser::Tab, expression: &str) -> serde_json::Value {
    let r = within(tab.bidi().command(
        "script.evaluate",
        json!({"expression": expression, "target": {"context": tab.context()}, "awaitPromise": true}),
    ))
    .await
    .unwrap();
    assert_eq!(r["type"], "success", "{r}");
    r["result"]["value"].clone()
}

#[tokio::test]
async fn tabs_in_their_own_user_contexts_share_no_cookies_or_storage() {
    let Some(browser) = launch().await else {
        return;
    };
    let browser = Arc::new(browser);
    let url = serve("<title>store</title>").await;
    let a = within(browser.isolated()).await.unwrap();
    let b = within(browser.isolated()).await.unwrap();
    assert_ne!(a.user_context(), b.user_context());
    assert_ne!(a.context(), b.context());

    within(a.navigate(&url)).await.unwrap();
    eval(
        &a,
        "localStorage.setItem('k', 'a'); document.cookie = 'c=a; path=/'; 1",
    )
    .await;
    within(b.navigate(&url)).await.unwrap();
    assert_eq!(
        eval(
            &b,
            "JSON.stringify([localStorage.getItem('k'), document.cookie])"
        )
        .await,
        r#"[null,""]"#
    );
    assert_eq!(
        eval(
            &a,
            "JSON.stringify([localStorage.getItem('k'), document.cookie])"
        )
        .await,
        r#"["a","c=a"]"#
    );

    within(a.close()).await.unwrap();
    within(b.close()).await.unwrap();
    Arc::into_inner(browser).unwrap().close().await.unwrap();
}

#[tokio::test]
async fn each_tab_reads_only_its_own_probe_messages() {
    let Some(browser) = launch().await else {
        return;
    };
    let browser = Arc::new(browser);
    let url = serve("<title>probe</title>").await;
    let a = within(browser.isolated()).await.unwrap();
    let b = within(browser.isolated()).await.unwrap();
    for (session, name) in [
        (&*browser as &dyn BrowserSession, "main"),
        (&a, "a"),
        (&b, "b"),
    ] {
        within(session.add_preload_script(&format!(
            "(send) => send({{type: 'log', level: 'info', text: '{name}'}})"
        )))
        .await
        .unwrap();
    }
    // The tabs load first, so a session that took any message would read
    // another's before its own.
    within(b.navigate(&url)).await.unwrap();
    within(a.navigate(&url)).await.unwrap();
    within(browser.navigate(&url)).await.unwrap();
    assert_eq!(
        within(browser.next_probe_message()).await.unwrap(),
        log("main")
    );
    assert_eq!(within(a.next_probe_message()).await.unwrap(), log("a"));
    assert_eq!(within(b.next_probe_message()).await.unwrap(), log("b"));

    within(a.close()).await.unwrap();
    within(b.close()).await.unwrap();
    Arc::into_inner(browser).unwrap().close().await.unwrap();
}

#[tokio::test]
async fn a_tab_drives_input_frames_and_the_probe_in_its_own_context() {
    let Some(browser) = launch().await else {
        return;
    };
    let browser = Arc::new(browser);
    let tab = within(browser.isolated()).await.unwrap();
    within(tab.add_preload_script(
        "(send) => { globalThis.__spulProbe = { call: (c) => ({ echo: c.type, href: location.pathname }) }; }",
    ))
    .await
    .unwrap();
    let url = serve("<button onclick=\"document.title='clicked'\" style=\"position:fixed;left:0;top:0;width:100px;height:100px\">b</button>").await;
    within(tab.navigate(&url)).await.unwrap();
    let reply = within(tab.probe_call(json!({"type": "snapshot"})))
        .await
        .unwrap();
    assert_eq!(reply, json!({"echo": "snapshot", "href": "/"}));
    within(tab.perform_input(json!([{
        "type": "pointer", "id": "mouse",
        "actions": [
            {"type": "pointerMove", "x": 50, "y": 50},
            {"type": "pointerDown", "button": 0},
            {"type": "pointerUp", "button": 0},
        ],
    }])))
    .await
    .unwrap();
    assert_eq!(eval(&tab, "document.title").await, "clicked");
    let png = within(tab.capture_frame()).await.unwrap();
    assert_eq!(&png[..4], b"\x89PNG");

    within(tab.close()).await.unwrap();
    Arc::into_inner(browser).unwrap().close().await.unwrap();
}

#[tokio::test]
async fn closing_a_tab_removes_its_user_context() {
    let Some(browser) = launch().await else {
        return;
    };
    let browser = Arc::new(browser);
    let tab = within(browser.isolated()).await.unwrap();
    let user_context = tab.user_context().to_owned();
    let listed = |r: &serde_json::Value| {
        r["userContexts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|u| u["userContext"] == user_context.as_str())
    };
    let before = within(browser.bidi().command("browser.getUserContexts", json!({})))
        .await
        .unwrap();
    assert!(listed(&before), "{before}");
    within(tab.close()).await.unwrap();
    let after = within(browser.bidi().command("browser.getUserContexts", json!({})))
        .await
        .unwrap();
    assert!(!listed(&after), "{after}");
    Arc::into_inner(browser).unwrap().close().await.unwrap();
}

#[tokio::test]
async fn dropping_a_tab_removes_its_user_context_and_lets_the_browser_close() {
    let Some(browser) = launch().await else {
        return;
    };
    let browser = Arc::new(browser);
    let tab = within(browser.isolated()).await.unwrap();
    let user_context = tab.user_context().to_owned();
    drop(tab);
    // Commands on one connection are answered in order of arrival here,
    // and the drop sent its command first.
    let after = within(browser.bidi().command("browser.getUserContexts", json!({})))
        .await
        .unwrap();
    assert!(
        !after["userContexts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|u| u["userContext"] == user_context.as_str()),
        "{after}"
    );
    // The drop keeps no hold on the browser.
    Arc::into_inner(browser).unwrap().close().await.unwrap();
}

#[tokio::test]
async fn a_popup_in_the_tabs_user_context_runs_its_probe_too() {
    let Some(browser) = launch().await else {
        return;
    };
    let browser = Arc::new(browser);
    let tab = within(browser.isolated()).await.unwrap();
    within(tab.add_preload_script(
        "(send) => location.protocol !== 'http:' || send({type: 'log', level: 'info', text: location.search || 'opener'})",
    ))
    .await
    .unwrap();
    // A popup needs a user gesture: a click on a link that opens one.
    // Firefox also runs preload scripts in a popup's first, blank document.
    let url = serve(
        "<a href=\"?popup\" target=\"_blank\" style=\"position:fixed;left:0;top:0;width:100px;height:100px\">open</a>",
    )
    .await;
    within(tab.navigate(&url)).await.unwrap();
    within(tab.perform_input(json!([{
        "type": "pointer", "id": "mouse",
        "actions": [
            {"type": "pointerMove", "x": 50, "y": 50},
            {"type": "pointerDown", "button": 0},
            {"type": "pointerUp", "button": 0},
        ],
    }])))
    .await
    .unwrap();
    assert_eq!(
        within(tab.next_probe_message()).await.unwrap(),
        log("opener")
    );
    assert_eq!(
        within(tab.next_probe_message()).await.unwrap(),
        log("?popup")
    );
    within(tab.close()).await.unwrap();
    Arc::into_inner(browser).unwrap().close().await.unwrap();
}

#[tokio::test]
async fn a_page_that_another_tab_hid_is_shown_again() {
    let Some(browser) = launch().await else {
        return;
    };
    let browser = Arc::new(browser);
    let url = serve("<title>shop</title>").await;
    let tab = within(browser.isolated()).await.unwrap();
    let tab_context = tab.context();
    let sessions: [(&dyn BrowserSession, &str); 2] =
        [(&*browser, browser.context()), (&tab, &tab_context)];
    for (session, context) in sessions {
        within(session.navigate(&url)).await.unwrap();
        let run = |script: &'static str| {
            let params = json!({
                "expression": script,
                "target": {"context": context},
                "awaitPromise": false,
                "userActivation": true,
            });
            async {
                let r = within(browser.bidi().command("script.evaluate", params));
                r.await.unwrap()["result"]["value"].clone()
            }
        };
        // Whichever page the browser showed first, this one is in front.
        let front = json!({"context": context});
        within(browser.bidi().command("browsingContext.activate", front))
            .await
            .unwrap();
        let hidden = || within(async { while run("document.hidden").await != json!(true) {} });
        assert!(
            !within(session.show()).await.unwrap(),
            "{context}: in front"
        );
        run("globalThis.other = open('about:blank'); 1").await;
        hidden().await;
        assert!(within(session.show()).await.unwrap(), "{context}: hidden");
        assert_eq!(run("document.hidden").await, json!(false), "{context}");
        assert!(!within(session.show()).await.unwrap(), "{context}: shown");

        // The other tab hides it again without a new one opening.
        let tree = within(browser.bidi().command("browsingContext.getTree", json!({})));
        let tree = tree.await.unwrap();
        let other = tree["contexts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["originalOpener"] == context);
        let front = json!({"context": other.expect("the other tab")["context"]});
        within(browser.bidi().command("browsingContext.activate", front))
            .await
            .unwrap();
        hidden().await;
        assert!(
            within(session.show()).await.unwrap(),
            "{context}: hidden again"
        );
    }

    within(tab.close()).await.unwrap();
    Arc::into_inner(browser).unwrap().close().await.unwrap();
}

/// Firefox makes the tab a link opens before it brings it to the front.
#[tokio::test]
async fn a_page_that_a_new_tab_is_about_to_hide_is_shown() {
    let Some(browser) = launch().await else {
        return;
    };
    let browser = Arc::new(browser);
    let url = serve("<title>shop</title><a href='about:blank' target='_blank'>Help</a>").await;
    let tab = within(browser.isolated()).await.unwrap();
    within(tab.navigate(&url)).await.unwrap();
    let mut opened = browser.bidi().events_where(|e| {
        e.method == "browsingContext.contextCreated" && e.params["parent"].is_null()
    });
    for round in 0..5 {
        eval(&tab, "document.querySelector('a').click()").await;
        let other = within(opened.recv()).await.unwrap().params["context"].clone();
        assert!(within(tab.show()).await.unwrap(), "round {round}");

        // One of the two pages ends up hidden, and it is the other one.
        let is_hidden = |context: serde_json::Value| {
            let params = json!({
                "expression": "document.hidden",
                "target": {"context": context},
                "awaitPromise": false,
            });
            let asked = browser.bidi().command("script.evaluate", params);
            async { asked.await.is_ok_and(|r| r["result"]["value"] == true) }
        };
        within(async {
            while !is_hidden(other.clone()).await && !is_hidden(json!(tab.context())).await {}
        })
        .await;
        assert_eq!(eval(&tab, "document.hidden").await, json!(false), "{round}");
    }

    within(tab.close()).await.unwrap();
    Arc::into_inner(browser).unwrap().close().await.unwrap();
}

/// Firefox goes through every subscription and preload script it has for each
/// new one, those of tabs long closed included.
#[tokio::test]
async fn a_closed_tab_leaves_no_subscription_or_preload_script_behind() {
    let Some(browser) = launch().await else {
        return;
    };
    let browser = Arc::new(browser);
    for closed in [true, false] {
        let tab = within(browser.isolated()).await.unwrap();
        within(tab.record()).await.unwrap();
        let script = within(tab.add_preload_script("() => {}")).await.unwrap();
        let subscriptions = tab.subscriptions();
        assert_eq!(subscriptions.len(), 2);
        if closed {
            within(tab.close()).await.unwrap();
        } else {
            drop(tab);
        }
        // Each can be removed only while it is there.
        let bidi = browser.bidi();
        let again = json!({"script": script});
        within(bidi.command("script.removePreloadScript", again))
            .await
            .unwrap_err();
        for id in subscriptions {
            let again = json!({"subscriptions": [id]});
            within(bidi.command("session.unsubscribe", again))
                .await
                .unwrap_err();
        }
    }
    Arc::into_inner(browser).unwrap().close().await.unwrap();
}
