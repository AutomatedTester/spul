//! Asking a Redis server something, one command at a time.

use std::future::Future;
use std::io::{Error, ErrorKind, Result};
use std::pin::Pin;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

/// What a server answers.
#[derive(Debug, PartialEq)]
pub(super) enum Answer {
    /// A status, such as `OK`.
    Status(String),
    Number(i64),
    /// Any bytes, or none where there is no such key.
    Bytes(Option<Vec<u8>>),
    List(Vec<Answer>),
}

/// A connection, which has one of the server's numbered databases at a time.
pub(super) struct Connection(BufReader<TcpStream>);

impl Connection {
    pub(super) async fn to(port: u16) -> Result<Connection> {
        let server = TcpStream::connect(("127.0.0.1", port)).await?;
        Ok(Connection(BufReader::new(server)))
    }

    /// Runs one command. What the server refuses is an error with its words.
    pub(super) async fn ask(&mut self, command: &[&[u8]]) -> Result<Answer> {
        let mut message = format!("*{}\r\n", command.len()).into_bytes();
        for part in command {
            message.extend(format!("${}\r\n", part.len()).into_bytes());
            message.extend(*part);
            message.extend(b"\r\n");
        }
        self.0.write_all(&message).await?;
        self.answer().await
    }

    fn answer(&mut self) -> Pin<Box<dyn Future<Output = Result<Answer>> + Send + '_>> {
        Box::pin(async move {
            let mut line = String::new();
            self.0.read_line(&mut line).await?;
            let Some(line) = line.strip_suffix("\r\n").filter(|line| !line.is_empty()) else {
                return Err(ErrorKind::UnexpectedEof.into());
            };
            let (kind, rest) = line.split_at(1);
            let number = || rest.parse::<i64>().map_err(Error::other);
            match kind {
                "+" => Ok(Answer::Status(rest.to_owned())),
                "-" => Err(Error::other(rest.to_owned())),
                ":" => Ok(Answer::Number(number()?)),
                "$" => {
                    let Ok(length) = usize::try_from(number()?) else {
                        return Ok(Answer::Bytes(None));
                    };
                    let mut bytes = vec![0; length + 2];
                    self.0.read_exact(&mut bytes).await?;
                    bytes.truncate(length);
                    Ok(Answer::Bytes(Some(bytes)))
                }
                "*" => {
                    let mut list = Vec::new();
                    for _ in 0..number()? {
                        list.push(self.answer().await?);
                    }
                    Ok(Answer::List(list))
                }
                _ => Err(Error::new(
                    ErrorKind::InvalidData,
                    "what answers is not Redis",
                )),
            }
        })
    }
}
