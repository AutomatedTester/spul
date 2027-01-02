//! Asking a MongoDB server something: one command at a time, in the form its
//! drivers send them (`OP_MSG`).

use std::io::{Error, ErrorKind, Result};

use bson::Document;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// The number that says a message is an `OP_MSG`.
const OP_MSG: i32 = 2013;
/// The bytes before its document: a header of four numbers, the flags, and
/// the kind of what follows.
const BEFORE: usize = 16 + 4 + 1;
/// The longest message a server sends.
const LONGEST: usize = 48_000_000;

/// What the server on `port` answers to `command` about `database`, whether
/// it did it or not.
pub(super) async fn ask(port: u16, database: &str, mut command: Document) -> Result<Document> {
    command.insert("$db", database);
    let command = command.to_vec().map_err(Error::other)?;
    let length = i32::try_from(BEFORE + command.len()).map_err(Error::other)?;
    let mut message = Vec::new();
    for number in [length, 1, 0, OP_MSG, 0] {
        message.extend(number.to_le_bytes());
    }
    message.push(0);
    message.extend(command);

    let mut server = TcpStream::connect(("127.0.0.1", port)).await?;
    server.write_all(&message).await?;
    let mut before = [0; BEFORE];
    server.read_exact(&mut before).await?;
    let number = |at: usize| i32::from_le_bytes(before[at..at + 4].try_into().expect("four"));
    let length = usize::try_from(number(0)).unwrap_or_default();
    if number(12) != OP_MSG || !(BEFORE..=LONGEST).contains(&length) || before[BEFORE - 1] != 0 {
        return Err(Error::new(
            ErrorKind::InvalidData,
            "what answers is not MongoDB",
        ));
    }
    let mut answer = vec![0; length - BEFORE];
    server.read_exact(&mut answer).await?;
    Document::from_reader(answer.as_slice()).map_err(Error::other)
}
