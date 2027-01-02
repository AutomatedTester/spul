//! Where a session's services are, for what Spul writes (`spec/services.md`,
//! "The port a service listens on"): a port the session chose is another in
//! the next, so a run and a tape have the service's name in place of it.

use std::{
    borrow::Cow,
    collections::BTreeMap,
    sync::{Arc, RwLock},
};

/// The ports a session chose, and the service each one is. Its clones share
/// them, as they are known only once the services start.
#[derive(Debug, Clone, Default)]
pub struct Addresses(Arc<RwLock<BTreeMap<u16, String>>>);

/// This machine, as a URL has it, and as the value of a query has that.
const HOSTS: [&[u8]; 5] = [
    b"localhost",
    b"127.0.0.1",
    b"[::1]",
    b"%5B%3A%3A1%5D",
    b"%5b%3a%3a1%5d",
];

/// What comes between a host and its port, in the same and in a query in a
/// query.
const COLONS: [&[u8]; 5] = [b":", b"%3A", b"%3a", b"%253A", b"%253a"];

impl Addresses {
    /// Notes that `service` is at `port` of this machine.
    pub fn insert(&self, port: u16, service: &str) {
        let mut all = self.0.write().unwrap_or_else(|e| e.into_inner());
        all.insert(port, service.to_owned());
    }

    /// `body` with names in place of addresses, where it is text. What is not
    /// can count its own bytes, as a PDF does, and stays as it is.
    pub fn named_body<'a>(&self, body: &'a [u8]) -> Cow<'a, [u8]> {
        match std::str::from_utf8(body) {
            Ok(_) => self.named(body),
            Err(_) => Cow::Borrowed(body),
        }
    }

    /// `text` with the name of its service in place of each address.
    pub fn named<'a>(&self, text: &'a [u8]) -> Cow<'a, [u8]> {
        let all = self.0.read().unwrap_or_else(|e| e.into_inner());
        if all.is_empty() {
            return Cow::Borrowed(text);
        }
        let mut out = Vec::new();
        let (mut from, mut at) = (0, 0);
        while let Some(found) = text[at..].iter().position(|b| matches!(b, b':' | b'%')) {
            let colon = at + found;
            at = colon + 1;
            let Some(length) = (COLONS.iter())
                .find(|colons| text[colon..].starts_with(colons))
                .map(|colons| colons.len())
            else {
                continue;
            };
            let digits = &text[colon + length..];
            let digits = &digits[..digits.iter().take_while(|b| b.is_ascii_digit()).count()];
            let port = std::str::from_utf8(digits)
                .ok()
                .and_then(|d| d.parse().ok());
            let Some(name) = port.and_then(|port: u16| all.get(&port)) else {
                continue;
            };
            let Some(host) = (HOSTS.iter())
                .find(|host| text[from..colon].ends_with(host))
                .map(|host| colon - host.len())
                .filter(|host| starts_a_host(&text[..*host]))
            else {
                continue;
            };
            out.extend_from_slice(&text[from..host]);
            out.extend_from_slice(name.as_bytes());
            from = colon + length + digits.len();
            at = from;
        }
        if from == 0 {
            return Cow::Borrowed(text);
        }
        out.extend_from_slice(&text[from..]);
        Cow::Owned(out)
    }

    /// The same for text.
    pub fn named_text<'a>(&self, text: &'a str) -> Cow<'a, str> {
        match self.named(text.as_bytes()) {
            Cow::Borrowed(_) => Cow::Borrowed(text),
            Cow::Owned(named) => {
                Cow::Owned(String::from_utf8(named).expect("cut between characters"))
            }
        }
    }
}

/// Whether what follows `before` is a host from its start, and not the end of
/// another such as `my-localhost`. An escape such as `%2F` ends in a letter
/// or a digit, and is none of the host's.
fn starts_a_host(before: &[u8]) -> bool {
    let of_a_name = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_');
    let escaped = |length: usize, opens: &[u8]| {
        let from = before.len().checked_sub(length);
        from.is_some_and(|from| {
            before[from..].starts_with(opens)
                && before[before.len() - 2..].iter().all(u8::is_ascii_hexdigit)
        })
    };
    !before.last().is_some_and(of_a_name) || escaped(3, b"%") || escaped(5, b"%25")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_body_that_is_not_text_stays_as_it_is() {
        let addresses = Addresses::default();
        addresses.insert(20_001, "shop");
        let text = b"<a href=\"http://localhost:20001/\">";
        assert_eq!(&*addresses.named_body(text), b"<a href=\"http://shop/\">");
        let pdf = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n/URI (http://localhost:20001/1)";
        assert_eq!(&*addresses.named_body(pdf), pdf);
    }

    #[test]
    fn an_address_of_a_service_has_its_name_however_it_is_written() {
        let addresses = Addresses::default();
        assert_eq!(
            addresses.named_text("http://localhost:20001/"),
            "http://localhost:20001/"
        );
        addresses.insert(20_001, "shop");
        addresses.insert(20_002, "pricing");
        for (was, named) in [
            ("http://localhost:20001", "http://shop"),
            (
                "at http://127.0.0.1:20001/a?b=1 and ws://[::1]:20002/c",
                "at http://shop/a?b=1 and ws://pricing/c",
            ),
            ("localhost:20001,localhost:20002", "shop,pricing"),
            (
                r#"{"a":"http:\/\/localhost:20001\/"}"#,
                r#"{"a":"http:\/\/shop\/"}"#,
            ),
            (
                "?to=http%3A%2F%2Flocalhost%3A20001%2Fa&or=http%3a%2f%2f%5b%3a%3a1%5d%3a20002",
                "?to=http%3A%2F%2Fshop%2Fa&or=http%3a%2f%2fpricing",
            ),
            (
                "?to=%2Fb%3Fto%3Dhttp%253A%252F%252Flocalhost%253A20001%252F",
                "?to=%2Fb%3Fto%3Dhttp%253A%252F%252Fshop%252F",
            ),
            ("é localhost:20001 é", "é shop é"),
        ] {
            assert_eq!(addresses.named_text(was), named);
        }
        for same in [
            "",
            "localhost:",
            "localhost:20003 localhost:200011 localhost:2000 localhost:99999999999",
            "my-localhost:20001 a.localhost:20001 10.127.0.0.1:20001",
            "port 20001, example.test:20001, :20001",
            "100%",
        ] {
            assert_eq!(addresses.named_text(same), same);
        }
    }
}
