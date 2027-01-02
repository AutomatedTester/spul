//! Who may connect to the daemon: programs on this machine, and no web page
//! from elsewhere that a browser on it has open.

use std::sync::Arc;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{
    client_async,
    tungstenite::{client::IntoClientRequest, Error, Message},
};

/// Connects with these headers, in place of those a program sends, and makes
/// one call. Gives the daemon's answer to it, or the status and text that it
/// refused the connection with.
async fn connect(headers: &[(&'static str, &str)]) -> Result<Value, (u16, String)> {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(spul_daemon::serve(
        listener,
        Arc::new(spul_daemon::mock::Mock),
    ));
    let mut request = format!("ws://{addr}").into_client_request().unwrap();
    for (name, value) in headers {
        request.headers_mut().insert(*name, value.parse().unwrap());
    }
    let stream = TcpStream::connect(addr).await.unwrap();
    let mut socket = match client_async(request, stream).await {
        Ok((socket, _)) => socket,
        Err(Error::Http(answer)) => {
            let text = answer.body().clone().unwrap_or_default();
            return Err((
                answer.status().as_u16(),
                String::from_utf8(text).expect("text"),
            ));
        }
        Err(e) => panic!("neither let in nor refused: {e}"),
    };
    let call = json!({"jsonrpc": "2.0", "id": 1, "method": "build.run", "params": {}});
    socket
        .send(Message::Text(call.to_string().into()))
        .await
        .unwrap();
    let reply = socket.next().await.expect("an answer").unwrap();
    Ok(serde_json::from_str(reply.to_text().unwrap()).unwrap())
}

#[tokio::test]
async fn a_page_from_elsewhere_is_refused() {
    for origin in [
        "http://shop.example",
        "https://shop.example:7777",
        "http://localhost.shop.example",
        "http://127.0.0.1.shop.example",
        "http://192.0.2.1",
        // A page from a file, or in a frame with a sandbox.
        "null",
    ] {
        let (status, why) = connect(&[("origin", origin)]).await.unwrap_err();
        assert_eq!(status, 403, "{origin}");
        assert!(why.contains(origin), "{why}");
    }
}

#[tokio::test]
async fn another_name_for_this_machine_is_refused() {
    for host in [
        "shop.example:7777",
        "shop.example",
        "localhost.shop.example",
    ] {
        let (status, why) = connect(&[("host", host)]).await.unwrap_err();
        assert_eq!(status, 403, "{host}");
        assert!(why.contains(host), "{why}");
        assert!(why.contains("IP address"), "{why}");
    }
}

#[tokio::test]
async fn programs_on_this_machine_are_let_in() {
    for headers in [
        &[][..],
        &[("host", "localhost:7777")],
        &[("host", "LOCALHOST")],
        &[("host", "[::1]:7777")],
        // `spul up --listen` can name an address that other machines reach.
        &[("host", "192.0.2.1:7777")],
        // Test runners that stand in for a browser say where they are.
        &[("origin", "http://localhost")],
        &[("origin", "http://localhost:3000")],
        &[("origin", "http://127.0.0.1:5173")],
        &[("origin", "http://[::1]:5173")],
    ] {
        let reply = connect(headers).await;
        let reply = reply.unwrap_or_else(|why| panic!("{headers:?}: {why:?}"));
        assert!(reply["result"].is_object(), "{headers:?}: {reply}");
    }
}
