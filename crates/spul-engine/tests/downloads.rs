//! What an app lets a person download, through the wired engine and in a
//! real browser (Chrome, or Firefox with `SPUL_BROWSER=firefox`): the action
//! waits for the file, and its reply says what was saved.
//!
//! These need that browser (see `LaunchOptions::try_from_env`). Without it
//! a test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as in CI.

use std::time::Duration;

use base64::Engine as _;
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

const PAGE: &str = "<!doctype html><title>Stock</title>\
    <a href=/slow.csv>Page</a> <a href=/plain.txt download=mine.txt>Attribute</a>\
    <a href=/gone.txt download>Gone</a> <a href=/nothing>Nothing</a>\
    <button onclick=\"save('blob.txt', window.URL.createObjectURL(new Blob(['made here'])))\">Made</button>\
    <button onclick=\"save('data.txt', 'data:text/plain,given')\">Given</button>\
    <button onclick=\"save('1.txt', 'data:,one'); save('2.txt', '/plain.txt')\">Both</button>\
    <button onclick=\"fetch('/plain.txt').then((r) => r.blob()).then((b) => save('late.txt', window.URL.createObjectURL(b)))\">Late</button>\
    <a href=/moved.csv>Moved</a> <a href=/moved.csv download>Moved too</a>\
    <a href=/nothing download>Nothing too</a>\
    <a href=/slow.csv target=_blank rel=opener>New tab</a>\
    <button onclick=\"save('a.txt', '/plain.txt'); save('b.txt', '/plain.txt')\">Twice</button>\
    <button onclick=\"for (const text of 'xyz') save('same.txt', 'data:,' + text)\">Same</button>\
    <button onclick=\"for (let i = 0; i < 12; i++) save(i + '.txt', 'data:,' + i)\">Many</button>\
    <button onclick=\"document.title = 'Pressed'\">None</button>\
    <script>const save = (download, href) => Object.assign(document.createElement('a'), { download, href }).click();</script>";

/// Serves the page and its files, none of them at once.
async fn serve() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let other = origin.clone();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            let other = other.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = tcp.read(&mut buf).await.unwrap_or(0);
                let asked = String::from_utf8_lossy(&buf[..n]).into_owned();
                let path = asked.split(' ').nth(1).unwrap_or("/");
                let framed = format!(
                    "<!doctype html><h1>Around</h1><iframe title=Files src='{}/'></iframe>",
                    other.replace("127.0.0.1", "localhost")
                );
                let (status, head, body) = match path {
                    "/framed" => ("200 OK", "content-type: text/html\r\n", framed.as_str()),
                    "/slow.csv" => (
                        "200 OK",
                        "content-type: text/csv\r\ncontent-disposition: attachment; filename=stock.csv\r\n",
                        "oak,3\npine,4\n",
                    ),
                    "/plain.txt" => ("200 OK", "content-type: text/plain\r\n", "plain"),
                    "/moved.csv" => ("302 Found", "location: /slow.csv?signed\r\n", ""),
                    "/slow.csv?signed" => (
                        "200 OK",
                        "content-disposition: attachment; filename=moved.csv\r\n",
                        "elm,5\n",
                    ),
                    "/nothing" => ("204 No Content", "", ""),
                    "/gone.txt" => ("404 Not Found", "", ""),
                    _ => ("200 OK", "content-type: text/html\r\n", PAGE),
                };
                let length = body.len();
                let head = format!(
                    "HTTP/1.1 {status}\r\n{head}content-length: {length}\r\nconnection: close\r\n\r\n"
                );
                let pause = || tokio::time::sleep(Duration::from_millis(300));
                if path != "/" {
                    pause().await;
                }
                let (first, rest) = body.split_at(length / 2);
                let _ = tcp.write_all((head + first).as_bytes()).await;
                if path != "/" {
                    pause().await;
                }
                let _ = tcp.write_all(rest.as_bytes()).await;
            });
        }
    });
    origin
}

struct App {
    daemon: Daemon,
    session: String,
    run: String,
    _dir: tempfile::TempDir,
}

impl App {
    async fn open(world: &str, url: &str) -> Option<App> {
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
        std::fs::write(dir.path().join("spul.toml"), world).unwrap();
        let engine = Wired::new(Driver::new(dir.path()), dir.path().join("timelines"))
            .unwrap()
            .with_browser(Some(options));
        let mut app = App {
            daemon: Daemon::new(engine),
            session: String::new(),
            run: String::new(),
            _dir: dir,
        };
        let new = app.call(Method::SessionNew, json!({})).await.unwrap();
        app.session = new["session"].as_str().unwrap().to_owned();
        app.run = new["run"].as_str().unwrap().to_owned();
        let open = json!({"session": app.session, "url": url});
        app.call(Method::AppOpen, open).await.unwrap();
        Some(app)
    }

    async fn call(&self, method: Method, params: Value) -> Result<Value, Error> {
        tokio::time::timeout(Duration::from_secs(60), self.daemon.call(method, params))
            .await
            .expect("timed out")
    }

    /// Taps, and gives the name and the text of each file it saved.
    async fn saves(&self, role: &str, name: &str) -> Vec<(String, String)> {
        let locator = json!({"role": role, "name": name});
        let tap = json!({"session": self.session, "intent": "tap", "locator": locator});
        let done = self.call(Method::ActPerform, tap).await;
        let done = done.unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let mut saved = Vec::new();
        for file in done["downloads"].as_array().into_iter().flatten() {
            let read = json!({"handle": file["handle"]});
            let read = self.call(Method::HandleRead, read).await.unwrap();
            let content = base64::engine::general_purpose::STANDARD
                .decode(read["value"].as_str().unwrap())
                .unwrap();
            assert_eq!(file["bytes"], content.len());
            let name = file["name"].as_str().unwrap().to_owned();
            saved.push((name, String::from_utf8(content).unwrap()));
        }
        saved
    }
}

fn file(name: &str, content: &str) -> Vec<(String, String)> {
    vec![(name.into(), content.into())]
}

#[tokio::test]
async fn an_action_says_what_it_saved() {
    let origin = serve().await;
    let Some(app) = App::open("", &origin).await else {
        return;
    };
    // Twice: the first is not in the way of the second.
    for _ in 0..2 {
        assert_eq!(
            app.saves("link", "Page").await,
            file("stock.csv", "oak,3\npine,4\n")
        );
        assert_eq!(
            app.saves("link", "Attribute").await,
            file("mine.txt", "plain")
        );
        assert_eq!(
            app.saves("button", "Made").await,
            file("blob.txt", "made here")
        );
        assert_eq!(
            app.saves("button", "Given").await,
            file("data.txt", "given")
        );
        assert_eq!(app.saves("button", "Late").await, file("late.txt", "plain"));
        assert_eq!(app.saves("link", "Nothing").await, []);
        assert_eq!(app.saves("button", "None").await, []);
    }
    let mut both = app.saves("button", "Both").await;
    both.sort();
    assert_eq!(
        both,
        [file("1.txt", "one"), file("2.txt", "plain")].concat()
    );

    // The run has them too, each from its action.
    let query = json!({"run": app.run, "streams": ["log"]});
    let got = app.call(Method::TimelineQuery, query).await.unwrap();
    let events = got["events"].as_array().unwrap();
    let saved: Vec<_> = events
        .iter()
        .filter(|e| e["body"]["source"] == "download")
        .collect();
    assert_eq!(saved.len(), 12, "{saved:?}");
    assert_eq!(saved[0]["body"]["text"], "stock.csv");
    assert!(saved.iter().all(|e| e["cause"].is_string()), "{saved:?}");
}

/// The browser closes the tab before the file is all there.
#[tokio::test]
async fn a_link_to_a_new_tab_says_what_it_saved() {
    let origin = serve().await;
    let Some(app) = App::open("", &origin).await else {
        return;
    };
    for _ in 0..3 {
        assert_eq!(
            app.saves("link", "New tab").await,
            file("stock.csv", "oak,3\npine,4\n")
        );
    }
}

/// The frame is of another site, which has a process of its own in Chrome.
#[tokio::test]
async fn an_action_in_a_frame_says_what_it_saved() {
    let origin = serve().await;
    let Some(app) = App::open("", &format!("{origin}/framed")).await else {
        return;
    };
    for _ in 0..2 {
        assert_eq!(
            app.saves("link", "Page").await,
            file("stock.csv", "oak,3\npine,4\n")
        );
        assert_eq!(
            app.saves("link", "Attribute").await,
            file("mine.txt", "plain")
        );
        assert_eq!(
            app.saves("button", "Made").await,
            file("blob.txt", "made here")
        );
        assert_eq!(app.saves("button", "Late").await, file("late.txt", "plain"));
        assert_eq!(app.saves("link", "Nothing").await, []);
    }
}

fn in_firefox() -> bool {
    std::env::var("SPUL_BROWSER").as_deref() == Ok("firefox")
}

#[tokio::test]
async fn a_file_is_matched_to_the_link_that_asked_for_it() {
    let origin = serve().await;
    let Some(app) = App::open("", &origin).await else {
        return;
    };
    // Twice: nothing the first leaves pending holds up the second.
    for _ in 0..2 {
        for link in ["Moved", "Moved too"] {
            assert_eq!(app.saves("link", link).await, file("moved.csv", "elm,5\n"));
        }
        assert_eq!(app.saves("link", "Nothing").await, []);
        assert_eq!(app.saves("link", "Nothing too").await, []);
        let mut twice = app.saves("button", "Twice").await;
        twice.sort();
        let both = [file("a.txt", "plain"), file("b.txt", "plain")];
        assert_eq!(twice, both.concat());
    }
}

/// Chrome starts ten in a second, and says nothing of the rest.
#[tokio::test]
async fn an_action_waits_for_no_more_files_than_the_browser_saves() {
    let origin = serve().await;
    let Some(app) = App::open("", &origin).await else {
        return;
    };
    let saves = if in_firefox() { 12 } else { 10 };
    assert_eq!(app.saves("button", "Many").await.len(), saves);
    if in_firefox() {
        return;
    }
    let query = json!({"run": app.run, "streams": ["log"]});
    let log = app.call(Method::TimelineQuery, query).await.unwrap();
    let log = log.to_string();
    assert!(log.contains("It left out data:,10"), "{log}");
}

/// Chrome saves files of one name in one place, each over the last.
#[tokio::test]
async fn files_of_one_name_are_not_taken_for_each_other() {
    let origin = serve().await;
    let Some(app) = App::open("", &origin).await else {
        return;
    };
    if in_firefox() {
        let mut texts: Vec<_> = app.saves("button", "Same").await;
        texts.sort_by(|a, b| a.1.cmp(&b.1));
        let texts: Vec<_> = texts.into_iter().map(|(_, text)| text).collect();
        assert_eq!(texts, ["x", "y", "z"]);
        return;
    }
    let locator = json!({"role": "button", "name": "Same"});
    let tap = json!({"session": app.session, "intent": "tap", "locator": locator});
    let clash = app.call(Method::ActPerform, tap).await.unwrap_err();
    assert_eq!(clash.data.kind, ErrorKind::ToolError, "{clash:?}");
    assert!(clash.message.contains("same.txt"), "{}", clash.message);
    // The next has nothing of theirs, and the session ends as usual.
    let given = app.saves("button", "Given").await;
    assert_eq!(given, file("data.txt", "given"));
    let end = json!({"session": app.session});
    app.call(Method::SessionEnd, end).await.unwrap();
}

/// A world whose fixtures are the app at `origin`.
fn world(origin: &str) -> String {
    format!(
        "[world]\n\
         [world.fixtures.page]\nmatch = {{ url = \"{origin}/\" }}\n\
         response = {{ headers = {{ content-type = \"text/html\" }}, body = {PAGE:?} }}\n\
         [world.fixtures.stock]\nmatch = {{ url = \"{origin}/slow.csv\" }}\n\
         response = {{ headers = {{ content-disposition = \"attachment; filename=stock.csv\" }}, body = \"oak,3\" }}\n\
         [world.fixtures.plain]\nmatch = {{ url = \"{origin}/plain.txt\" }}\n\
         response = {{ body = \"plain\" }}\n"
    )
}

/// But for one of Chrome's, which asks for the file of a link that says it
/// downloads without telling anyone.
#[tokio::test]
async fn a_file_that_a_fixture_gives_is_saved_like_any_other() {
    for origin in ["https://shop.test", "http://shop.test"] {
        let Some(app) = App::open(&world(origin), &format!("{origin}/")).await else {
            return;
        };
        assert_eq!(app.saves("link", "Page").await, file("stock.csv", "oak,3"));
        assert_eq!(app.saves("button", "Late").await, file("late.txt", "plain"));
        if in_firefox() {
            assert_eq!(
                app.saves("link", "Attribute").await,
                file("mine.txt", "plain")
            );
            continue;
        }
        let locator = json!({"role": "link", "name": "Attribute"});
        let tap = json!({"session": app.session, "intent": "tap", "locator": locator});
        let past = app.call(Method::ActPerform, tap).await.unwrap_err();
        assert_eq!(past.data.kind, ErrorKind::ToolError, "{past:?}");
        assert!(
            past.message.contains("/plain.txt: Chrome"),
            "{}",
            past.message
        );
    }
}

#[tokio::test]
async fn a_file_that_is_not_there_is_not_waited_for() {
    let origin = serve().await;
    let Some(app) = App::open("", &origin).await else {
        return;
    };
    assert_eq!(app.saves("link", "Gone").await, []);
}
