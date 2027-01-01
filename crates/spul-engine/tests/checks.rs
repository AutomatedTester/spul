//! What a test asks of a page (`assert.state`), through the wired engine and
//! in a real browser (Chrome, or Firefox with `SPUL_BROWSER=firefox`).
//!
//! These need that browser (see `LaunchOptions::try_from_env`). Without it
//! a test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as in CI.

use std::time::Duration;

use serde_json::{json, Value};
use spul_browser::browser::LaunchOptions;
use spul_build::driver::Driver;
use spul_daemon::{Daemon, Dispatch};
use spul_engine::Wired;
use spul_protocol::protocol::{Error, ErrorKind, Method};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

/// People in a table, whose rows the page does not name. One is hidden.
const PEOPLE: &str = "<!doctype html><title>People</title>\
    <table><thead><tr><th>Name</th><th>Email</th><th></th></tr></thead><tbody>\
    <tr><td>Ada Lovelace</td><td>ada@example.com</td><td><button>Delete</button></td></tr>\
    <tr><td>Grace Hopper</td><td>grace@example.com</td><td><button>Delete</button></td></tr>\
    <tr hidden><td>Alan Turing</td><td>alan@example.com</td><td><button>Delete</button></td></tr>\
    </tbody></table>\
    <script>\
    for (const button of document.querySelectorAll('button')) {\
      button.onclick = () => button.closest('tr').remove();\
    }\
    </script>";

/// A box in a frame.
const FRAMED: &str = "<!doctype html><title>Pay</title><h1>Pay</h1>\
    <iframe title=Card srcdoc='<label><input type=checkbox>Save card</label>\
    <label><input type=checkbox style=\"opacity: 0; width: 0; height: 0\">Keep me signed in</label>'></iframe>";

/// Settings. The log says each click and change, and whether a script sent it.
const SETTINGS: &str = "<!doctype html><title>Settings</title>\
    <nav><a href='#a' aria-current=page>Home</a> <a href='#b'>Help</a></nav>\
    <label><input type=checkbox>News</label>\
    <label><input type=checkbox checked disabled>Terms</label>\
    <label><input type=checkbox id=all>All</label>\
    <label><input type=checkbox onclick='event.preventDefault()'>Stuck</label>\
    <label><input type=checkbox onclick='this.parentNode.remove()'>Gone</label>\
    <label><input type=radio name=size>Small</label>\
    <label><input type=radio name=size checked>Large</label>\
    <button role=switch aria-checked=false>Dark</button>\
    <div id=item></div>\
    <div role=tablist><button role=tab aria-selected=true>One</button>\
    <button role=tab aria-selected=false>Two</button></div>\
    <p role=status></p>\
    <script>\
    all.indeterminate = true;\
    const flip = (el) => { el.ariaChecked = String(el.ariaChecked !== 'true'); };\
    document.querySelector('[role=switch]').onclick = (e) => flip(e.target);\
    let done = false;\
    const draw = () => {\
      item.innerHTML = `<button role=checkbox aria-checked=${done}>Finish</button>\
      <button role=checkbox aria-checked=${done}>${done ? 'Reopen' : 'Close'}</button>`;\
      for (const box of item.children) box.onclick = () => { done = !done; draw(); };\
    };\
    draw();\
    for (const type of ['click', 'change']) addEventListener(type, (e) => {\
      if (e.target.closest('input')) {\
        const by = e.isTrusted ? '' : 'script ';\
        document.querySelector('[role=status]').textContent += `${by}${type} `;\
      }\
    });\
    </script>";

/// Saves nothing, and starts from other values the second time. The status
/// says what the page before had in the field as it went.
const FORM: &str = "<!doctype html><title>Form</title><script>\
    const again = 'gone' in sessionStorage;\
    document.write(`<label>Name <input value='${again ? 'Bea' : ''}'></label>\
      <label>Note <textarea>${again ? 'Hi' : ''}</textarea></label>\
      <label><input type=checkbox>News</label>\
      <label><input type=checkbox ${again && 'checked'}>Terms</label>\
      <label>Kind <select><option>Coffee<option>Tea<option ${again && 'selected'}>Milk</select></label>\
      <p role=status>${sessionStorage.gone}</p>`);\
    addEventListener('pagehide', () => {\
      sessionStorage.gone = document.querySelector('input').value;\
    });\
    </script>";

/// Leads on without another page.
const STEPS: &str = "<!doctype html><title>Steps</title>\
    <button onclick=\"history.pushState(null, '', '/steps/2?from=basket&n=1#pay')\">Next</button>";

/// Links and a field, with attributes that only the page's code can see. A
/// press changes one, which changes nothing in the tree.
const LINKS: &str = "<!doctype html><title>Links</title>\
    <a href='/invoices/7.pdf?copy=1' download data-kind=''>Invoice</a>\
    <a href='https://docs.test/' target=_blank rel=noopener>Docs</a>\
    <label>Email <input type=email placeholder='you@shop.test' required></label>\
    <button data-state=closed onclick=\"this.dataset.state = 'open'\">Menu</button>\
    <p>Loose words</p>";

/// Text the way pages put it together: with markup in it, on lines and in cells
/// of their own, partly hidden, and in web components.
const WORDS: &str = "<!doctype html><meta charset=utf-8><title>Words</title>\
    <p>Total: <b>£30</b>\n   <i>today</i></p>\
    <div role=alert>Card <strong>declined</strong><p>Try another</p><ul><li>Visa</li><li>Amex</li></ul></div>\
    <main><h1>Basket</h1><p>Two<span hidden> hundred</span> items\
    <span style='visibility: hidden'>or none</span></p>\
    <button style='text-transform: uppercase'>Pay now</button>\
    <details><summary>Terms</summary>Small print</details>\
    <script>'code'</script><style>.none {}</style></main>\
    <table><tr><td>Oak board</td><td>£30</td></tr></table>\
    <label>Note <input value=Fragile></label>\
    <section aria-label=Card><x-card>Oak <b>board</b><em slot=price>£30</em><i slot=none>Lost</i></x-card> only</section>\
    <dl><div><dt>Total</dt><dd>£30 <small>with tax</small></dd></div><div><dt>Tax</dt><dd>No</dd></div>\
    <div><dt>Gift</dt><dd>No</dd><dd><button>Change</button></dd></div></dl>\
    <div role=status></div>\
    <script>\
    customElements.define('x-card', class extends HTMLElement {\
      connectedCallback() {\
        this.attachShadow({ mode: 'open' }).innerHTML = `<style>p { color: red }</style>\
          <p>Product</p><slot></slot><p style='text-transform: uppercase'>price <slot name=price></slot></p>\
          <p hidden>Sold out</p>`;\
      }\
    });\
    </script>";

/// A page with items of its own and some in a frame.
const PARTED: &str = "<!doctype html><meta charset=utf-8><title>Framed</title>\
    <main><h1>Pay here</h1><iframe title=Card srcdoc='<p role=alert>Card <b>declined</b> today</p>\
    <ul><li>Two</li></ul>'></iframe><ul><li>One</li></ul></main>";

/// Elements with parts that nobody reads as text of theirs, each with the same
/// again around a web component.
const UNSAID: &str = "<!doctype html><meta charset=utf-8><title>Unsaid</title>\
    <main></main>\
    <div style='height: 3000px'></div>\
    <section aria-label=Far style='content-visibility: auto'><p>far <b>away</b></p></section>\
    <div style='opacity: 0'><div role=alert>Card declined</div></div>\
    <script>\
    customElements.define('x-icon', class extends HTMLElement {\
      connectedCallback() {\
        this.attachShadow({ mode: 'open' }).innerHTML = `<svg width=9 height=9><style>.a { fill: red }</style>\
          <title>Icon</title><text y=9>i</text></svg>`;\
      }\
    });\
    const parts = {\
      Folded: '<details><summary>More</summary><p>Secret ICON</p></details>',\
      Unseen: '<div style=\"content-visibility: hidden\">Secret ICON</div>on',\
      Clear: '<p style=\"opacity: 0\">Secret ICON</p>on',\
      Field: 'Pick <select><option>One<option selected>Two</select> <textarea>Hi</textarea> end ICON',\
      Styled: '<p style=\"text-transform: capitalize\">pay o\\'neil <i>now</i> ICON</p>',\
      Fallback: '<video>No video</video><canvas>No canvas</canvas>on ICON',\
    };\
    for (const [name, html] of Object.entries(parts)) {\
      const main = document.querySelector('main');\
      main.innerHTML += `<section aria-label=${name}>${html.replace('ICON', '')}</section>\
        <section aria-label='${name} with an icon'>${html.replace('ICON', '<x-icon></x-icon>')}</section>`;\
    }\
    </script>";

/// Lists whose rows are drawn again in place, each row with what comes at its
/// place now: what is done sinks to the end, or leaves. And ways to say that
/// something is checked.
const LISTS: &str = "<!doctype html><title>Lists</title>\
    <div role=group aria-label=Sinks></div>\
    <div role=group aria-label=Leaves></div>\
    <div role=tree><div role=treeitem aria-checked=true tabindex=0>Docs</div>\
    <div role=treeitem aria-checked=mixed tabindex=0>Code</div>\
    <div role=treeitem tabindex=0>Site</div></div>\
    <script>\
    const list = (group, leaves) => {\
      const items = [['Milk', false], ['Bread', true], ['Eggs', false]];\
      const draw = () => {\
        items.sort((a, b) => a[1] - b[1]);\
        const shown = leaves ? items.filter((item) => item[0] === 'Bread' || !item[1]) : items;\
        while (group.children.length > shown.length) group.lastChild.remove();\
        while (group.children.length < shown.length) {\
          const box = group.appendChild(document.createElement('button'));\
          box.role = 'checkbox';\
          box.onclick = () => { box.item[1] = !box.item[1]; draw(); };\
        }\
        shown.forEach((item, at) => {\
          const box = group.children[at];\
          box.item = item;\
          box.textContent = item[0];\
          box.ariaChecked = String(item[1]);\
        });\
      };\
      draw();\
    };\
    const [sinks, gone] = document.querySelectorAll('[role=group]');\
    list(sinks, false);\
    list(gone, true);\
    </script>";

/// Boxes that are hidden in the ways pages do it, each with what a person
/// presses for it. The log names each that changed, and `!` if by a script.
const DRAWN: &str = "<!doctype html><title>Drawn</title><style>\
    label { position: relative; display: inline-block; margin: 4px }\
    i { display: inline-block; width: 16px; height: 16px; border: 1px solid }\
    .sr { position: absolute; width: 1px; height: 1px; margin: -1px; padding: 0; overflow: hidden; clip-path: inset(50%); border: 0 }\
    .switch { width: 60px; height: 34px }\
    .switch input { opacity: 0; width: 0; height: 0 }\
    .switch span { position: absolute; inset: 0; background: #2196f3; border-radius: 34px }\
    .btn-check { position: absolute; clip: rect(0, 0, 0, 0); pointer-events: none }\
    .btn { padding: 2px; border: 1px solid }\
    .far { position: absolute; left: -9999px }\
    .custom { position: relative; padding-left: 24px }\
    .custom input { position: absolute; left: 0; z-index: -1; width: 16px; height: 16px; margin: 0; opacity: 0 }\
    .custom label { position: static; margin: 0 }\
    .custom label::before { content: ''; position: absolute; left: 0; width: 16px; height: 16px; background: silver }\
    </style>\
    <label class=switch><input type=checkbox role=switch aria-label=Dark><span></span></label>\
    <input type=radio class=btn-check name=view id=list checked><label class=btn for=list>List</label>\
    <input type=radio class=btn-check name=view id=grid><label class=btn for=grid>Grid</label>\
    <label><input type=checkbox class=sr><i></i> <a href='#terms'>Terms of service</a></label>\
    <label><input type=checkbox class=sr>News</label>\
    <input type=checkbox class=far id=offers><label for=offers><i></i>Offers</label>\
    <div class=custom><input type=checkbox id=beta><label for=beta>Beta</label></div>\
    <input type=checkbox class=sr aria-label=Unseen>\
    <label><input type=checkbox class=sr aria-label=Empty></label>\
    <div style='position: relative'><label><input type=checkbox class=sr>Under</label>\
    <b style='position: absolute; inset: 0; background: red'></b></div>\
    <label><input type=checkbox class=sr><a href='#rules'>Rules</a></label>\
    <label><input type=checkbox class=sr aria-label=Map>\
    <svg width=20 height=20><a xlink:href='#map'><rect width=20 height=20 /></a></svg></label>\
    <label><input type=checkbox class=sr aria-label=Gift>Gift\
    <span role=button tabindex=0 aria-label=Help onclick='this.remove()'><i></i></span></label>\
    <label style='margin-left: 60px'><input type=checkbox class=sr>\
    <i style='position: absolute; left: -40px; pointer-events: none'></i>Aside</label>\
    <input type=checkbox class=sr id=wide style='top: 0'>\
    <label><input type=checkbox class=sr disabled>Off</label>\
    <label onclick='event.preventDefault()'><input type=checkbox class=sr>Stuck</label>\
    <div id=rows role=group aria-label=Rows style='height: 60px; overflow: auto; position: relative'></div>\
    <p role=status></p>\
    <div style='height: 3000px'></div>\
    <label><input type=checkbox class=sr><i></i>Below</label>\
    <label for=wide>Wide</label>\
    <script>\
    for (let n = 0; n < 10; n++) {\
      rows.innerHTML += `<div><label><input type=checkbox class=sr><i></i>Row ${n}</label></div>`;\
    }\
    addEventListener('change', ({ target, isTrusted }) => {\
      const name = target.ariaLabel ?? target.labels[0].textContent.trim();\
      const status = document.querySelector('[role=status]');\
      status.textContent = `${status.textContent} ${name}${isTrusted ? '.' : '!'}`.trim();\
    });\
    </script>";

async fn serve(page: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            tokio::spawn(async move {
                let _ = tcp.read(&mut [0u8; 4096]).await;
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{page}",
                    page.len()
                );
                let _ = tcp.write_all(reply.as_bytes()).await;
            });
        }
    });
    format!("http://127.0.0.1:{port}")
}

/// A session on a page, in an engine of its own.
struct App {
    daemon: Daemon,
    session: String,
    url: String,
    _dir: tempfile::TempDir,
}

impl App {
    async fn start(page: &'static str) -> Option<App> {
        let options = match LaunchOptions::try_from_env() {
            Ok(options) => options,
            Err(missing) => {
                assert!(
                    std::env::var_os("SPUL_REQUIRE_BROWSER").is_none(),
                    "SPUL_REQUIRE_BROWSER is set but {missing}"
                );
                eprintln!("skipped: {missing}");
                return None;
            }
        };
        let dir = tempfile::tempdir().unwrap();
        let engine = Wired::new(Driver::new(dir.path()), dir.path().join("timelines"))
            .unwrap()
            .with_browser(Some(options));
        let mut app = App {
            daemon: Daemon::new(engine),
            session: String::new(),
            url: serve(page).await,
            _dir: dir,
        };
        let new = app.call(Method::SessionNew, json!({})).await.unwrap();
        app.session = new["session"].as_str().unwrap().to_owned();
        app.call(Method::AppOpen, json!({"url": app.url}))
            .await
            .unwrap();
        Some(app)
    }

    async fn call(&self, method: Method, mut params: Value) -> Result<Value, Error> {
        if !self.session.is_empty() {
            params["session"] = json!(self.session);
        }
        tokio::time::timeout(Duration::from_secs(60), self.daemon.call(method, params))
            .await
            .expect("timed out")
    }

    async fn act(&self, intent: &str, locator: Value) -> Result<Value, Error> {
        let params = json!({"intent": intent, "locator": locator});
        self.call(Method::ActPerform, params).await
    }

    /// Does it, and gives what the page's status says it heard since the start.
    async fn does(&self, intent: &str, role: &str, name: &str) -> String {
        let locator = json!({"role": role, "name": name});
        let done = self.act(intent, locator).await;
        let done = done.unwrap_or_else(|e| panic!("{intent} {role} {name}: {e:?}"));
        assert_eq!(done["outcome"], "pass", "{done}");
        let tree = self.call(Method::TreeGet, json!({})).await.unwrap();
        fn heard(node: &Value) -> Option<String> {
            let children = node["children"].as_array().unwrap();
            if node["role"] == "status" {
                let text = |n: &Value| n["name"].as_str().unwrap().to_owned();
                return Some(children.iter().map(text).collect());
            }
            children.iter().find_map(heard)
        }
        heard(&tree["root"]).unwrap_or_default()
    }

    /// Cannot do it, and says why.
    async fn cannot(&self, intent: &str, role: &str, name: &str, says: &str) {
        let locator = json!({"role": role, "name": name});
        let e = self.act(intent, locator).await.expect_err(says);
        assert_eq!(e.data.kind, ErrorKind::NotActionable, "{e:?}");
        assert!(e.message.contains(says), "{says} in {}", e.message);
    }

    /// Checks that the check passes.
    async fn holds(&self, locator: &Value, expect: Value) {
        let params = json!({"locator": locator, "expect": expect});
        let got = self.call(Method::AssertState, params.clone()).await;
        let got = got.unwrap_or_else(|e| panic!("{params}: {e:?}"));
        assert_eq!(got["outcome"], "pass", "{params}: {got}");
    }

    /// Checks that the check fails, and what it says.
    async fn fails(&self, locator: &Value, expect: Value, says: &str) {
        let params = json!({"locator": locator, "expect": expect});
        let got = self.call(Method::AssertState, params.clone()).await;
        let got = got.unwrap_or_else(|e| panic!("{params}: {e:?}"));
        assert_eq!(got["outcome"], "fail", "{params}: {got}");
        let detail = got["detail"].as_str().unwrap();
        assert!(detail.contains(says), "{says} in {detail}");
    }

    async fn end(&self) {
        self.call(Method::SessionEnd, json!({})).await.unwrap();
    }
}

#[tokio::test]
async fn a_row_is_found_by_a_part_of_its_text_and_the_rows_are_counted() {
    let Some(app) = App::start(PEOPLE).await else {
        return;
    };
    let person = json!({"role": "row", "contains": "@example.com"});
    app.holds(&person, json!({"count": 2})).await;
    app.fails(&person, json!({"count": 3}), "found 2: row \"Ada")
        .await;

    // Both have the text, so neither is the one.
    let e = app.act("tap", person.clone()).await.unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::Ambiguous, "{e:?}");

    let ada = json!({"role": "row", "contains": "ada@example.com"});
    let delete = json!({"role": "button", "name": "Delete", "within": ada});
    let done = app.act("tap", delete).await.unwrap();
    assert_eq!(done["outcome"], "pass", "{done}");
    app.holds(&ada, json!({"count": 0})).await;
    app.holds(&person, json!({"count": 1})).await;
    app.end().await;
}

#[tokio::test]
async fn a_box_is_ticked_with_one_real_press_and_only_if_it_is_not_yet() {
    let Some(app) = App::start(SETTINGS).await else {
        return;
    };
    let news = json!({"role": "checkbox", "name": "News"});
    app.holds(&news, json!({"checked": false})).await;
    assert_eq!(app.does("uncheck", "checkbox", "News").await, "");
    assert_eq!(app.does("check", "checkbox", "News").await, "click change");
    app.holds(&news, json!({"checked": true})).await;
    // It is ticked already, so nothing is pressed.
    assert_eq!(app.does("check", "checkbox", "News").await, "click change");
    let twice = "click change click change";
    assert_eq!(app.does("uncheck", "checkbox", "News").await, twice);
    app.holds(&news, json!({"checked": false})).await;

    // A press would check all of it.
    app.cannot("uncheck", "checkbox", "All", "partly").await;
    assert_eq!(
        app.does("check", "checkbox", "News").await,
        format!("{twice} click change")
    );
    assert_eq!(
        app.does("uncheck", "checkbox", "News").await,
        format!("{twice} {twice}")
    );
    let twice = format!("{twice} {twice}");

    // Disabled, but as asked.
    assert_eq!(app.does("check", "checkbox", "Terms").await, twice);
    app.cannot("uncheck", "checkbox", "Terms", "disabled").await;

    let small = json!({"role": "radio", "name": "Small"});
    app.does("check", "radio", "Small").await;
    app.holds(&small, json!({"checked": true})).await;
    app.does("uncheck", "radio", "Large").await;
    app.cannot("uncheck", "radio", "Small", "another").await;

    app.does("check", "switch", "Dark").await;
    let dark = json!({"role": "switch", "name": "Dark"});
    app.holds(&dark, json!({"checked": true})).await;
    app.end().await;
}

#[tokio::test]
async fn a_box_in_a_frame_is_ticked_and_checked() {
    let Some(app) = App::start(FRAMED).await else {
        return;
    };
    let save = json!({"role": "checkbox", "name": "Save card"});
    app.holds(&save, json!({"checked": false})).await;
    app.does("check", "checkbox", "Save card").await;
    app.does("check", "checkbox", "Save card").await;
    app.holds(&save, json!({"checked": true})).await;
    app.does("uncheck", "checkbox", "Save card").await;
    app.holds(&save, json!({"checked": false})).await;
    let hidden = json!({"role": "checkbox", "name": "Keep me signed in"});
    app.does("check", "checkbox", "Keep me signed in").await;
    app.holds(&hidden, json!({"checked": true})).await;
    app.end().await;
}

#[tokio::test]
async fn ticking_what_does_not_get_ticked_fails() {
    let Some(app) = App::start(SETTINGS).await else {
        return;
    };
    app.cannot("check", "checkbox", "Stuck", "still not checked")
        .await;
    app.cannot("check", "checkbox", "Gone", "no longer there")
        .await;
    app.cannot("check", "tab", "Two", "a tab is never checked")
        .await;
    // The page draws another in its place. With another name, nothing says
    // that it is the same one.
    app.does("check", "checkbox", "Finish").await;
    app.does("uncheck", "checkbox", "Finish").await;
    app.cannot("check", "checkbox", "Close", "no longer there")
        .await;
    app.end().await;
}

#[tokio::test]
async fn a_partly_ticked_box_is_neither_and_the_page_says_what_is_selected() {
    let Some(app) = App::start(SETTINGS).await else {
        return;
    };
    let all = json!({"role": "checkbox", "name": "All"});
    app.fails(&all, json!({"checked": true}), "partly").await;
    app.fails(&all, json!({"checked": false}), "partly").await;
    app.does("check", "checkbox", "All").await;
    app.holds(&all, json!({"checked": true})).await;

    let named = |role: &str, name: &str| json!({"role": role, "name": name});
    app.holds(&named("tab", "One"), json!({"selected": true}))
        .await;
    app.holds(&named("tab", "Two"), json!({"selected": false}))
        .await;
    app.holds(&named("link", "Home"), json!({"current": true}))
        .await;
    app.holds(&named("link", "Help"), json!({"current": false}))
        .await;
    app.end().await;
}

#[tokio::test]
async fn the_pages_address_is_checked_whole_or_from_its_path() {
    let Some(app) = App::start(STEPS).await else {
        return;
    };
    let at = |url: &str| json!({"expect": {"url": url}});
    let check = |params: Value| app.call(Method::AssertState, params);
    assert_eq!(check(at("/")).await.unwrap()["outcome"], "pass");
    let next = json!({"role": "button", "name": "Next"});
    app.act("tap", next.clone()).await.unwrap();
    let whole = format!("{}/steps/2?from=basket&n=1#pay", app.url);
    for url in [
        "/steps/2?from=basket&n=1#pay",
        "/steps/2*",
        "*?from=basket*",
        "http://127.0.0.1:*/steps/*",
        whole.as_str(),
    ] {
        let got = check(at(url)).await.unwrap();
        assert_eq!(got["outcome"], "pass", "{url}: {got}");
    }
    for url in ["/steps/2", "/steps/3*", "/", "steps/2*", "https://*"] {
        let got = check(at(url)).await.unwrap();
        assert_eq!(got["outcome"], "fail", "{url}: {got}");
        // It says where the page is.
        let detail = got["detail"].as_str().unwrap();
        assert!(detail.contains("/steps/2?from=basket&n=1#pay"), "{detail}");
    }

    // It is of the page, not of an element.
    for params in [
        json!({"expect": {"url": "/"}, "locator": next}),
        json!({"expect": {"url": "/", "visible": true}}),
        json!({"expect": {"visible": true}}),
    ] {
        let e = check(params.clone()).await.expect_err("refused");
        assert_eq!(e.data.kind, ErrorKind::InvalidParams, "{params}: {e:?}");
    }
    app.end().await;
}

#[tokio::test]
async fn an_elements_attributes_are_checked_as_the_page_wrote_them() {
    let Some(app) = App::start(LINKS).await else {
        return;
    };
    let has = |attributes: Value| json!({ "attributes": attributes });
    let invoice = json!({"role": "link", "name": "Invoice"});
    app.holds(&invoice, has(json!({"href": "/invoices/7.pdf?copy=1"})))
        .await;
    let several = json!({"href": {"contains": "/invoices/"}, "download": true, "target": false, "data-kind": ""});
    app.holds(&invoice, json!({"visible": true, "attributes": several}))
        .await;
    app.fails(
        &invoice,
        has(json!({"href": "/invoices/7.pdf"})),
        "expected href \"/invoices/7.pdf\", found \"/invoices/7.pdf?copy=1\"",
    )
    .await;
    app.fails(
        &invoice,
        has(json!({"href": {"contains": "/Invoices/*"}})),
        "expected href with \"/Invoices/*\" in it, found \"/invoices/7.pdf?copy=1\"",
    )
    .await;
    app.fails(
        &invoice,
        has(json!({"target": "_blank"})),
        "expected target \"_blank\", but it has none",
    )
    .await;
    app.fails(
        &invoice,
        has(json!({"target": true})),
        "expected target, but it has none",
    )
    .await;
    app.fails(
        &invoice,
        has(json!({"download": false})),
        "expected no download, found \"\"",
    )
    .await;
    // Any case will do for a name, as in HTML.
    let email = json!({"role": "textbox", "name": "Email"});
    app.holds(
        &email,
        has(json!({"placeholder": {"contains": "you@"}, "Type": "email"})),
    )
    .await;

    let menu = json!({"role": "button", "name": "Menu"});
    app.holds(&menu, has(json!({"data-state": "closed"}))).await;
    app.act("tap", menu.clone()).await.unwrap();
    app.holds(&menu, has(json!({"data-state": "open"}))).await;
    app.end().await;
}

#[tokio::test]
async fn what_has_no_attributes_fails_a_check_that_one_is_not_there() {
    let Some(app) = App::start(LINKS).await else {
        return;
    };
    let words = json!({"role": "text", "name": "Loose words"});
    app.holds(&words, json!({"visible": true})).await;
    let none = json!({"attributes": {"hidden": false}});
    app.fails(&words, none.clone(), "text has no attributes")
        .await;
    let nobody = json!({"role": "link", "name": "Nobody"});
    app.fails(&nobody, none, "nothing matches").await;
    let with_count = json!({"count": 2, "attributes": {"href": true}});
    let params = json!({"locator": {"role": "link"}, "expect": with_count});
    let e = app.call(Method::AssertState, params).await.unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::InvalidParams, "{e:?}");
    app.end().await;
}

#[tokio::test]
async fn everything_an_element_says_is_checked_whole_or_in_part() {
    let Some(app) = App::start(WORDS).await else {
        return;
    };
    let says = |text: &str| json!({ "text": text });
    let has = |part: &str| json!({"text": {"contains": part}});
    let alert = json!({"role": "alert"});
    let main = json!({"role": "main"});
    let within = |role: &str, name: &str, inside: Value| json!({"role": role, "within": inside, "name": name});
    app.holds(&alert, says("Card declined Try another Visa Amex"))
        .await;
    app.holds(&alert, says(" Card declined\n Try another Visa  Amex "))
        .await;
    app.holds(
        &alert,
        json!({"visible": true, "text": {"contains": "declined Try"}}),
    )
    .await;
    // What is hidden, folded away or not text is not said.
    app.holds(&main, says("Basket Two items PAY NOW Terms"))
        .await;
    let row = json!({"role": "row"});
    app.holds(&row, says("Oak board £30")).await;
    let words = within("text", "Card", alert.clone());
    app.holds(&words, says("Card")).await;
    let component = json!({"role": "region", "name": "Card"});
    app.holds(&component, says("Product Oak board PRICE £30 only"))
        .await;
    app.holds(&json!({"role": "status"}), says("")).await;
    let value = |term: &str| json!({"role": "definition", "name": term});
    app.holds(&value("Total"), says("£30 with tax")).await;
    app.holds(&value("Gift"), says("No")).await;
    app.holds(&json!({"role": "document"}), has("Total: £30 today Card"))
        .await;

    app.fails(
        &alert,
        says("Card declined"),
        "expected text \"Card declined\", found \"Card declined Try another Visa Amex\"",
    )
    .await;
    app.fails(
        &alert,
        has("card"),
        "expected text with \"card\" in it, found \"Card declined",
    )
    .await;
    app.fails(
        &json!({"role": "textbox", "name": "Note"}),
        says("Fragile"),
        "found \"\" (its value is \"Fragile\")",
    )
    .await;
    app.fails(&json!({"role": "alertdialog"}), says(""), "nothing matches")
        .await;
    app.end().await;
}

#[tokio::test]
async fn what_each_match_says_is_checked_in_order() {
    let Some(app) = App::start(WORDS).await else {
        return;
    };
    let items = json!({"role": "listitem"});
    let texts = |texts: Value| json!({ "texts": texts });
    app.holds(&items, texts(json!(["Visa", "Amex"]))).await;
    app.holds(&items, texts(json!([{"contains": "is"}, " Amex "])))
        .await;
    app.fails(
        &items,
        texts(json!(["Amex", "Visa"])),
        "to say \"Amex\", found \"Visa\". They say: \"Visa\", \"Amex\"",
    )
    .await;
    app.fails(
        &items,
        texts(json!(["Visa"])),
        "found 2. They say: \"Visa\", \"Amex\"",
    )
    .await;
    let values = json!({"role": "definition", "contains": "a"});
    app.holds(&values, texts(json!(["£30 with tax", "No"])))
        .await;
    app.fails(
        &json!({"role": "listbox"}),
        texts(json!(["Visa"])),
        "found none",
    )
    .await;
    app.end().await;

    let Some(app) = App::start(PEOPLE).await else {
        return;
    };
    let people = json!({"role": "row", "contains": "@"});
    let seen = json!([{"contains": "Ada"}, {"contains": "Grace"}]);
    app.holds(&people, texts(seen)).await;
    app.end().await;
}

#[tokio::test]
async fn one_element_comes_before_another() {
    let Some(app) = App::start(WORDS).await else {
        return;
    };
    let before = |other: &Value| json!({ "before": other });
    let alert = json!({"role": "alert"});
    let heading = json!({"role": "heading", "name": "Basket"});
    let main = json!({"role": "main"});
    app.holds(&alert, before(&heading)).await;
    app.holds(&alert, before(&main)).await;
    app.fails(&heading, before(&alert), "but it comes after it")
        .await;
    app.fails(&main, before(&heading), "but that is in it")
        .await;
    app.fails(&heading, before(&main), "but it is in that")
        .await;
    app.fails(&heading, before(&heading), "but it is the same element")
        .await;
    let nobody = json!({"role": "button", "name": "Nobody"});
    app.fails(&alert, before(&nobody), "but nothing matches that")
        .await;
    let params = json!({"locator": alert, "expect": {"before": {"role": "listitem"}}});
    let e = app.call(Method::AssertState, params).await.unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::Ambiguous, "{e:?}");
    app.end().await;
}

#[tokio::test]
async fn what_nobody_reads_as_text_of_an_element_is_not_said() {
    let Some(app) = App::start(UNSAID).await else {
        return;
    };
    for (name, says, with_icon) in [
        ("Folded", "More", "More"),
        ("Unseen", "on", "on"),
        ("Clear", "on", "on"),
        ("Field", "Pick end", "Pick end i"),
        ("Styled", "Pay O'neil Now", "Pay O'neil Now I"),
        ("Fallback", "on", "on i"),
    ] {
        let region = |name: &str| json!({"role": "region", "name": name});
        app.holds(&region(name), json!({ "text": says })).await;
        let with_an_icon = region(&format!("{name} with an icon"));
        app.holds(&with_an_icon, json!({ "text": with_icon })).await;
    }
    // Whether the browser has drawn it yet depends on how far the page is scrolled.
    let far = json!({"role": "region", "name": "Far"});
    app.holds(&far, json!({"text": "far away"})).await;
    let alert = json!({"role": "alert"});
    app.fails(&alert, json!({"text": "Card declined"}), "found \"\"")
        .await;
    app.end().await;
}

#[tokio::test]
async fn what_a_frame_shows_is_read_in_the_frame() {
    let Some(app) = App::start(PARTED).await else {
        return;
    };
    let alert = json!({"role": "alert"});
    app.holds(&alert, json!({"text": "Card declined today"}))
        .await;
    // Frames have documents of their own, which the text around them leaves out.
    app.holds(&json!({"role": "main"}), json!({"text": "Pay here One"}))
        .await;
    let items = json!({"role": "listitem"});
    app.holds(&items, json!({"texts": ["Two", "One"]})).await;
    let heading = json!({"role": "heading"});
    app.holds(&heading, json!({"before": alert})).await;
    app.end().await;
}

#[tokio::test]
async fn a_blank_part_of_a_text_is_refused() {
    let Some(app) = App::start(WORDS).await else {
        return;
    };
    let blank = json!({"text": {"contains": " "}});
    let params = json!({"locator": {"role": "alert"}, "expect": blank});
    let e = app.call(Method::AssertState, params).await.unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::InvalidParams, "{e:?}");
    app.end().await;
}

#[tokio::test]
async fn a_row_drawn_in_another_ones_place_is_not_taken_for_it() {
    let Some(app) = App::start(LISTS).await else {
        return;
    };
    let within = |list: &str, name: &str| {
        let list = json!({"role": "group", "name": list});
        json!({"role": "checkbox", "name": name, "within": list})
    };
    let milk = within("Sinks", "Milk");
    let done = app.act("check", milk.clone()).await.unwrap();
    assert_eq!(done["outcome"], "pass", "{done}");
    app.holds(&milk, json!({"checked": true})).await;

    // Eggs goes, and Bread, which is checked, comes in its place.
    app.act("check", within("Leaves", "Milk"))
        .await
        .unwrap_err();
    let e = app.act("check", within("Leaves", "Eggs")).await;
    let e = e.unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::NotActionable, "{e:?}");
    assert!(e.message.contains("\"Eggs\" was pressed"), "{}", e.message);
    app.end().await;
}

#[tokio::test]
async fn an_item_of_a_tree_can_be_checked_too() {
    let Some(app) = App::start(LISTS).await else {
        return;
    };
    let item = |name: &str| json!({"role": "treeitem", "name": name});
    app.holds(&item("Docs"), json!({"checked": true})).await;
    app.fails(&item("Code"), json!({"checked": true}), "partly")
        .await;
    app.holds(&item("Site"), json!({"checked": false})).await;
    app.end().await;
}

#[tokio::test]
async fn a_box_hidden_behind_one_the_page_draws_is_pressed_where_a_person_would() {
    let Some(app) = App::start(DRAWN).await else {
        return;
    };
    let mut heard = vec![];
    for (role, name) in [
        ("switch", "Dark"),
        ("radio", "Grid"),
        ("checkbox", "Terms of service"),
        ("checkbox", "News"),
        ("checkbox", "Offers"),
        ("checkbox", "Beta"),
        ("checkbox", "Row 9"),
        ("checkbox", "Below"),
        ("checkbox", "Wide"),
        ("checkbox", "Gift"),
        ("checkbox", "Aside"),
    ] {
        let locator = json!({"role": role, "name": name});
        app.holds(&locator, json!({"checked": false, "visible": true}))
            .await;
        heard.push(format!("{name}."));
        assert_eq!(app.does("check", role, name).await, heard.join(" "));
        app.holds(&locator, json!({"checked": true})).await;
    }
    heard.push("Dark.".into());
    assert_eq!(app.does("tap", "switch", "Dark").await, heard.join(" "));
    heard.push("List.".into());
    assert_eq!(app.does("tap", "radio", "List").await, heard.join(" "));

    // Nothing to see, nothing but a link to press, or something over it.
    app.cannot("check", "checkbox", "Unseen", "is not visible")
        .await;
    app.cannot("check", "checkbox", "Empty", "is not visible")
        .await;
    app.cannot("check", "checkbox", "Under", "is not visible")
        .await;
    app.cannot("check", "checkbox", "Rules", "link \"Rules\"")
        .await;
    app.cannot("check", "checkbox", "Map", "is covered by")
        .await;
    app.cannot("check", "checkbox", "Off", "disabled").await;
    app.cannot("check", "checkbox", "Stuck", "still not checked")
        .await;
    assert_eq!(app.does("check", "radio", "List").await, heard.join(" "));
    // The help beside it has not been opened.
    app.holds(
        &json!({"role": "button", "name": "Help"}),
        json!({"visible": true}),
    )
    .await;
    app.end().await;
}

#[tokio::test]
async fn before_the_app_is_open_its_address_cannot_be_checked() {
    let Some(app) = App::start(STEPS).await else {
        return;
    };
    let new = app.daemon.call(Method::SessionNew, json!({})).await;
    let session = new.unwrap()["session"].clone();
    let params = json!({"session": session, "expect": {"url": "*"}});
    let e = app.daemon.call(Method::AssertState, params).await;
    let e = e.unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::NotActionable, "{e:?}");
    assert!(e.message.contains("no page"), "{}", e.message);
    app.end().await;
}

/// Else a test would pass on an app that saved nothing.
#[tokio::test]
async fn a_reload_forgets_what_was_typed_and_checked() {
    let Some(app) = App::start(FORM).await else {
        return;
    };
    let name = json!({"role": "textbox", "name": "Name"});
    let news = json!({"role": "checkbox", "name": "News"});
    let kind = json!({"role": "combobox", "name": "Kind"});
    let note = json!({"role": "textbox", "name": "Note"});
    let terms = json!({"role": "checkbox", "name": "Terms"});
    for (intent, locator, text) in [
        ("type", &name, Some("Ada")),
        ("type", &note, Some("Bye")),
        ("check", &news, None),
        ("choose", &kind, Some("Tea")),
    ] {
        let mut params = json!({"intent": intent, "locator": locator});
        if let Some(text) = text {
            params["text"] = json!(text);
        }
        app.call(Method::ActPerform, params).await.unwrap();
    }
    app.holds(&name, json!({"value": "Ada"})).await;
    let reload = json!({"event": "reload"});
    app.call(Method::AppLifecycle, reload).await.unwrap();
    app.holds(&name, json!({"value": "Bea"})).await;
    app.holds(&note, json!({"value": "Hi"})).await;
    app.holds(&news, json!({"checked": false})).await;
    app.holds(&terms, json!({"checked": true})).await;
    app.holds(&kind, json!({"value": "Milk"})).await;
    // The page still had it all when it went.
    let gone = json!({"role": "text", "name": "Ada"});
    app.holds(&gone, json!({"visible": true})).await;
    app.end().await;
}
