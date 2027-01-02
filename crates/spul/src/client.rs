//! A minimal protocol client: one WebSocket, one call at a time.

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use spul_protocol::{
    codes::ErrorCode,
    protocol::{Error, ErrorKind, HandleReadResult, Method, Response, RunItem, RunResult, JSONRPC},
    tool::ToolError,
};
use tokio::net::TcpStream;
use tokio_tungstenite::{
    tungstenite::{Error as WsError, Message},
    MaybeTlsStream, WebSocketStream,
};

/// Why a call produced no result.
#[derive(Debug)]
pub enum Failure {
    /// The connection to the daemon broke, or it sent what cannot be read.
    Transport(String),
    /// The daemon answered with an error, or could not be reached.
    Rpc(Error),
}

impl Failure {
    /// The process exit code: 2 when the request itself was wrong, 3 when
    /// Spul failed (a tool error, never a pass or a fail).
    pub fn exit_code(&self) -> u8 {
        match self {
            Failure::Transport(_) => 3,
            Failure::Rpc(e) => match e.data.kind {
                // capability_denied is not the app's failure: the session
                // lacked what the call needs (spec/agents.md).
                ErrorKind::ToolError
                | ErrorKind::NotImplemented
                | ErrorKind::NotIdle
                | ErrorKind::CapabilityDenied => 3,
                ErrorKind::ParseError
                | ErrorKind::InvalidRequest
                | ErrorKind::MethodNotFound
                | ErrorKind::InvalidParams
                | ErrorKind::NotFound
                | ErrorKind::Ambiguous
                | ErrorKind::NotActionable => 2,
            },
        }
    }

    /// What to print on stderr: the message, with its code if it has one,
    /// each valid next call, and where the code is explained.
    pub fn report(&self) -> String {
        match self {
            Failure::Transport(e) => format!("spul: {e}"),
            Failure::Rpc(e) => {
                let code = e.data.error_code.as_deref();
                let mut text = match code {
                    Some(code) => format!("error[{code}]: {}", e.message),
                    None => format!("spul: {}", e.message),
                };
                if let Some(choices) = e.data.choices.as_ref().filter(|c| !c.is_empty()) {
                    let listed: Vec<String> = choices
                        .iter()
                        .map(|c| match &c.detail {
                            Some(detail) => format!("{} ({detail})", c.value),
                            None => c.value.clone(),
                        })
                        .collect();
                    text.push_str(&format!("\n  choices: {}", listed.join(", ")));
                }
                for c in &e.data.candidates {
                    let locator =
                        serde_json::to_string(&c.locator).expect("locators always serialize");
                    text.push_str(&format!("\n  candidate: {} {locator}", c.node));
                }
                for next in &e.data.next {
                    text.push_str(&format!(
                        "\n  next: {}",
                        command_line(next.method, next.params.as_ref())
                    ));
                    if let Some(why) = &next.why {
                        text.push_str(&format!("  # {why}"));
                    }
                }
                // A newer daemon's code may be one this spul cannot explain.
                if let Some(code) = code.and_then(ErrorCode::of) {
                    text.push_str(&format!("\n  more: spul explain {code}"));
                }
                text
            }
        }
    }
}

/// The CLI command that makes a call: `spul <noun> <verb>`, then each
/// param as an option, in name order, quoted for a POSIX shell.
pub fn command_line(method: Method, params: Option<&Value>) -> String {
    let [noun, verb] = method.cli_command();
    let mut line = format!("spul {noun} {verb}");
    if let Some(Value::Object(params)) = params {
        let mut names: Vec<&String> = params.keys().collect();
        names.sort();
        for name in names {
            let value = match &params[name] {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            line.push_str(&format!(" --{} {}", name.replace('_', "-"), quote(&value)));
        }
    }
    line
}

/// `text` as one shell word.
pub fn quote(text: &str) -> String {
    let plain = !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._:/@=+,-".contains(c));
    if plain {
        text.to_string()
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

pub struct Client {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next_id: u64,
}

impl Client {
    pub async fn connect(url: &str) -> Result<Client, Failure> {
        let (socket, _) = tokio_tungstenite::connect_async(url).await.map_err(|e| {
            let said = match &e {
                // A daemon says why it refuses.
                WsError::Http(answer) if answer.status() == 403 => answer
                    .body()
                    .as_deref()
                    .map(String::from_utf8_lossy)
                    .filter(|body| !body.trim().is_empty()),
                _ => None,
            };
            let said = said.unwrap_or_else(|| e.to_string().into());
            let why = format!("cannot reach the daemon at {url}: {}", said.trim());
            Failure::Rpc(ToolError::known(ErrorCode::NoDaemon, why).into())
        })?;
        Ok(Client { socket, next_id: 1 })
    }

    pub async fn call(&mut self, method: Method, params: Value) -> Result<Value, Failure> {
        let id = self.next_id;
        self.next_id += 1;
        let request =
            json!({"jsonrpc": JSONRPC, "id": id, "method": method.as_str(), "params": params});
        let lost = |e: &dyn std::fmt::Display| Failure::Transport(format!("lost the daemon: {e}"));
        self.socket
            .send(Message::Text(request.to_string().into()))
            .await
            .map_err(|e| lost(&e))?;
        loop {
            let message = match self.socket.next().await {
                Some(Ok(m)) => m,
                Some(Err(e)) => return Err(lost(&e)),
                None => return Err(lost(&"connection closed")),
            };
            let Message::Text(text) = message else {
                continue;
            };
            let reply: Response = serde_json::from_str(&text)
                .map_err(|e| Failure::Transport(format!("daemon sent an unreadable reply: {e}")))?;
            return match reply {
                Response::Ok(ok) if ok.id == id => Ok(ok.result),
                Response::Err(err) if err.id.is_none() || err.id == Some(id) => {
                    Err(Failure::Rpc(err.error))
                }
                // A reply to some other call: not ours, keep reading.
                _ => continue,
            };
        }
    }

    /// Calls a method whose reply is a [`RunResult`], and reads the items
    /// that the daemon cut from the reply to keep it short. A call that says
    /// how long a reply may be (`max_bytes`) gets that reply as it is.
    pub async fn call_run(&mut self, method: Method, params: Value) -> Result<RunResult, Failure> {
        let unreadable = |e: serde_json::Error| {
            let name = method.as_str();
            Failure::Transport(format!("daemon sent an unreadable {name} result: {e}"))
        };
        let bounded = params.get("max_bytes").is_some();
        let reply = self.call(method, params).await?;
        let mut run: RunResult = serde_json::from_value(reply).map_err(unreadable)?;
        while let Some(handle) = run.handles.iter().flatten().next().filter(|_| !bounded) {
            let params = json!({ "handle": handle });
            let reply = match self.call(Method::HandleRead, params).await {
                // A busy daemon may have let go of the rest. The outcome
                // stands, and the handle that is left says that items are missing.
                Err(Failure::Rpc(_)) => break,
                reply => reply?,
            };
            let part: HandleReadResult = serde_json::from_value(reply).map_err(unreadable)?;
            let items: Vec<RunItem> = serde_json::from_value(part.value).map_err(unreadable)?;
            run.items.extend(items);
            run.handles = Some(part.handles);
        }
        Ok(run)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spul_protocol::protocol::{Candidate, Choice, Locator, NextCall};

    #[test]
    fn a_report_says_why_each_next_call_helps_as_a_command_to_run() {
        let mut error =
            Error::new(ErrorKind::NotFound, "no test named \"chekout\"").with_next(vec![
                NextCall {
                    method: Method::TestRun,
                    params: Some(json!({"selection": "all", "filter": "checkout pays"})),
                    why: Some("runs the closest test".into()),
                },
                NextCall {
                    method: Method::SessionNew,
                    params: None,
                    why: None,
                },
            ]);
        error.data.choices = Some(vec![
            Choice {
                value: "checkout pays".into(),
                detail: Some("e2e".into()),
            },
            Choice {
                value: "checkout fails".into(),
                detail: None,
            },
        ]);
        assert_eq!(
            Failure::Rpc(error).report(),
            "spul: no test named \"chekout\"\n  \
             choices: checkout pays (e2e), checkout fails\n  \
             next: spul test run --filter 'checkout pays' --selection all  # runs the closest test\n  \
             next: spul session new"
        );
    }

    #[test]
    fn a_report_lists_the_candidates_of_an_ambiguous_locator() {
        let pay = Locator {
            role: Some("button".into()),
            name: Some("Pay".into()),
            ..Locator::default()
        };
        let error = Error::new(ErrorKind::Ambiguous, "2 elements match").with_candidates(vec![
            Candidate {
                node: "n2".into(),
                locator: pay.clone(),
            },
            Candidate {
                node: "n3".into(),
                locator: pay,
            },
        ]);
        assert_eq!(
            Failure::Rpc(error).report(),
            "spul: 2 elements match\n  \
             candidate: n2 {\"role\":\"button\",\"name\":\"Pay\"}\n  \
             candidate: n3 {\"role\":\"button\",\"name\":\"Pay\"}"
        );
    }

    #[test]
    fn capability_denied_exits_as_a_tool_error() {
        // spec/agents.md: not the app's failure; harnesses report it as a
        // tool error.
        let error = Error::new(ErrorKind::CapabilityDenied, "not granted fork");
        assert_eq!(Failure::Rpc(error).exit_code(), 3);
    }

    #[test]
    fn an_object_param_in_a_next_call_is_quoted_json() {
        let error =
            Error::new(ErrorKind::CapabilityDenied, "not granted fork").with_next(vec![NextCall {
                method: Method::SessionNew,
                params: Some(json!({"capabilities": ["fork"]})),
                why: None,
            }]);
        assert_eq!(
            Failure::Rpc(error).report(),
            "spul: not granted fork\n  next: spul session new --capabilities '[\"fork\"]'"
        );
    }

    /// What connecting says when what listens there gives this answer.
    async fn refused(answer: &'static str) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = stream.read(&mut [0; 4096]).await;
            stream.write_all(answer.as_bytes()).await.unwrap();
        });
        match Client::connect(&url).await {
            Err(Failure::Rpc(error)) => error.message,
            _ => panic!("it was let in"),
        }
    }

    #[tokio::test]
    async fn a_daemon_that_refuses_is_heard_out() {
        let why = "HTTP/1.1 403 Forbidden\r\ncontent-length: 8\r\n\r\nnot you\n";
        let said = refused(why).await;
        assert!(said.ends_with(": not you"), "{said}");
        let silent = "HTTP/1.1 403 Forbidden\r\ncontent-length: 0\r\n\r\n";
        let said = refused(silent).await;
        assert!(said.contains("403"), "{said}");
        let other = "HTTP/1.1 502 Bad Gateway\r\ncontent-length: 4\r\n\r\npage";
        let said = refused(other).await;
        assert!(said.contains("502") && !said.contains("page"), "{said}");
    }
}
