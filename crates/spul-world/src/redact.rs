//! Keeping secrets out of what Spul writes (spec/world.md, "Redaction").

use std::{borrow::Cow, ops::Range};

use base64::Engine as _;
use bytes::Bytes;
use serde_json::Value;
use spul_protocol::world::{BodyEncoding, HeaderValue, Tape, TapeHeaders, World, REDACTED};

use crate::{
    requests::{decoded, is_form},
    services::tape_body,
    tape,
};

/// Replaces the values that a world's `redact` names.
#[derive(Debug, Clone, Default)]
pub struct Redactor {
    headers: Vec<String>,
    query: Vec<String>,
    /// The names with no dot, which match a field anywhere.
    anywhere: Vec<String>,
    /// The dotted paths, which match from the root.
    paths: Vec<Vec<String>>,
    /// Whether fields that are passwords by their name are redacted too.
    passwords: bool,
}

/// What the name of a password has in it, in lower case.
const PASSWORDS: [&str; 5] = ["password", "passwd", "passphrase", "passcode", "pwd"];

fn is_password(name: &str) -> bool {
    let name: String = name.chars().filter(|c| !matches!(c, '-' | '_')).collect();
    let name = name.to_ascii_lowercase();
    PASSWORDS.iter().any(|p| name.contains(p))
}

impl Redactor {
    pub fn of(world: Option<&World>) -> Redactor {
        let Some(redact) = world.and_then(|w| w.redact.clone()) else {
            return Redactor::default();
        };
        let (paths, anywhere): (Vec<_>, Vec<_>) = redact
            .fields
            .unwrap_or_default()
            .into_iter()
            .partition(|name| name.contains('.'));
        let path = |name: String| name.split('.').map(str::to_owned).collect();
        Redactor {
            headers: redact.headers.unwrap_or_default(),
            query: redact.query.unwrap_or_default(),
            anywhere,
            paths: paths.into_iter().map(path).collect(),
            passwords: false,
        }
    }

    /// The same for what a run keeps of a request, where passwords need no
    /// setting. Nothing sends that again, as a tape or a fork does.
    pub fn of_sent(world: Option<&World>) -> Redactor {
        Redactor {
            passwords: true,
            ..Redactor::of(world)
        }
    }

    /// `text` with the value of each named query parameter replaced, in every
    /// URL it has.
    pub fn urls<'a>(&self, text: &'a str) -> Cow<'a, str> {
        if self.query.is_empty() {
            return Cow::Borrowed(text);
        }
        // Each of these ends a value; none is in a URL as it is. A `?` does
        // not: a value can have one.
        let ends = |c: char| matches!(c, '&' | '#' | '"' | '<' | '>') || c.is_whitespace();
        let mut secret = Vec::new();
        let mut at = 0;
        while let Some(start) = text[at..].find(['?', '&']).map(|found| at + found + 1) {
            let stops = |c: char| matches!(c, '=' | '?') || ends(c);
            let stop = text[start..].find(stops).map_or(text.len(), |n| start + n);
            at = stop;
            if text[stop..].starts_with('=')
                && self.query.contains(&decoded(&text.as_bytes()[start..stop]))
            {
                at = text[stop..].find(ends).map_or(text.len(), |n| stop + n);
                secret.push(stop + 1..at);
            }
        }
        match replaced(text.as_bytes(), secret, REDACTED) {
            Cow::Borrowed(_) => Cow::Borrowed(text),
            Cow::Owned(text) => {
                Cow::Owned(String::from_utf8(text).expect("cut between characters"))
            }
        }
    }

    /// The same for every text of `value`.
    pub fn urls_in(&self, value: &mut Value) {
        if self.query.is_empty() {
            return;
        }
        match value {
            Value::String(text) => {
                if let Cow::Owned(redacted) = self.urls(text) {
                    *text = redacted;
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|item| self.urls_in(item)),
            Value::Object(fields) => {
                for (name, field) in fields {
                    match field {
                        // As OpenTelemetry names the query of a request.
                        Value::String(query) if name == "url.query" => {
                            let url = format!("?{query}");
                            *query = self.urls(&url)[1..].to_owned();
                        }
                        _ => self.urls_in(field),
                    }
                }
            }
            _ => {}
        }
    }

    /// `body` with each named field replaced, when it is JSON, or a form by
    /// its `content_type`. The rest of it stays byte for byte.
    pub fn body<'a>(&self, body: &'a [u8], content_type: Option<&str>) -> Cow<'a, [u8]> {
        if self.anywhere.is_empty() && self.paths.is_empty() && !self.passwords {
            return Cow::Borrowed(body);
        }
        // JSON whatever it is called: some clients call every body a form.
        // A browser reads it past a byte order mark.
        let start = if body.starts_with(b"\xef\xbb\xbf") {
            3
        } else {
            0
        };
        if serde_json::from_slice::<serde::de::IgnoredAny>(&body[start..]).is_ok() {
            let paths = self.paths.iter().map(Vec::as_slice).collect();
            let secret = Json { body, at: start }.named(|name| self.anywhere(name), paths);
            return replaced(body, secret, &format!("\"{REDACTED}\""));
        }
        if !content_type.is_some_and(is_form) {
            return Cow::Borrowed(body);
        }
        let mut secret = Vec::new();
        let mut start = 0;
        for pair in body.split(|b| *b == b'&') {
            let end = start + pair.len();
            if let Some(equals) = pair.iter().position(|b| *b == b'=') {
                if self.names_field(&decoded(&pair[..equals])) {
                    secret.push(start + equals + 1..end);
                }
            }
            start = end + 1;
        }
        replaced(body, secret, REDACTED)
    }

    /// [`Redactor::body`] for a body that is kept.
    pub fn bytes(&self, body: &Bytes, content_type: Option<&str>) -> Bytes {
        match self.body(body, content_type) {
            Cow::Borrowed(_) => body.clone(),
            Cow::Owned(redacted) => redacted.into(),
        }
    }

    /// Whether a field of this name is redacted wherever it is.
    fn anywhere(&self, name: &str) -> bool {
        self.anywhere.iter().any(|n| n == name) || (self.passwords && is_password(name))
    }

    /// Whether a form's field is named. `user[password]` is the field
    /// `password` of `user`, as Rails, PHP and Express read it, and the
    /// numbers in `cards[0][number]` are places in a list.
    fn names_field(&self, name: &str) -> bool {
        let parts = name.split('[').map(|p| p.strip_suffix(']').unwrap_or(p));
        let item = |p: &&str| p.is_empty() || p.bytes().all(|b| b.is_ascii_digit());
        let parts: Vec<_> = parts.filter(|p| !item(p)).collect();
        self.anywhere(name)
            || parts.iter().any(|part| self.anywhere(part))
            || self.paths.iter().any(|path| {
                path.join(".") == name
                    || (path.len() <= parts.len() && path.iter().zip(&parts).all(|(a, b)| a == b))
            })
    }

    /// Redacts `http.send`'s own record of what it sends: its `headers`, and
    /// its `body` or `text`. Its path is a URL like any other.
    pub fn sent(&self, call: &mut Value) {
        let mut kind = None;
        let headers = call.get_mut("headers").and_then(Value::as_object_mut);
        for (name, value) in headers.into_iter().flatten() {
            if name.eq_ignore_ascii_case("content-type") {
                kind = value.as_str().map(str::to_owned);
            }
            if self.names_header(name) {
                *value = REDACTED.into();
            }
        }
        if let Some(body) = call.get_mut("body") {
            if let Cow::Owned(redacted) = self.body(body.to_string().as_bytes(), None) {
                *body = serde_json::from_slice(&redacted).expect("still JSON");
            }
        }
        if let Some(Value::String(text)) = call.get_mut("text") {
            if let Cow::Owned(redacted) = self.body(text.as_bytes(), kind.as_deref()) {
                *text = String::from_utf8_lossy(&redacted).into_owned();
            }
        }
    }

    /// Redacts a WebDriver command or its reply, where either has headers,
    /// cookies or a body.
    pub fn messages(&self, message: &mut Value) {
        let fields = match message {
            Value::Array(items) => return items.iter_mut().for_each(|item| self.messages(item)),
            Value::Object(fields) => fields,
            _ => return,
        };
        let mut kind = None;
        let mut header = |name: &str, value: &mut Value| {
            if name.eq_ignore_ascii_case("content-type") {
                kind = text_of(value).cloned();
            }
            if self.names_header(name) {
                hide(value);
            }
        };
        match fields.get_mut("headers") {
            Some(Value::Array(all)) => {
                for one in all.iter_mut().filter_map(Value::as_object_mut) {
                    let name = one.get("name").and_then(Value::as_str).map(str::to_owned);
                    if let Some((name, value)) = name.zip(one.get_mut("value")) {
                        header(&name, value);
                    }
                }
            }
            // As Chrome's own protocol has them.
            Some(Value::Object(all)) => all.iter_mut().for_each(|(name, v)| header(name, v)),
            _ => {}
        }
        if self.names_header("cookie") || self.names_header("set-cookie") {
            for key in ["cookie", "cookies"] {
                let cookies = match fields.get_mut(key) {
                    Some(Value::Array(all)) => all.as_mut_slice(),
                    Some(one) => std::slice::from_mut(one),
                    None => continue,
                };
                for cookie in cookies {
                    if let Some(value) = cookie.get_mut("value") {
                        hide(value);
                    }
                }
            }
        }
        for key in ["body", "bytes"] {
            let Some(value) = fields.get_mut(key) else {
                continue;
            };
            let encoding = (value["type"] == "base64").then_some(BodyEncoding::Base64);
            let Some(text) = text_of(value) else { continue };
            let Ok(body) = tape::body(Some(text), encoding) else {
                continue;
            };
            if let Cow::Owned(redacted) = self.body(&body, kind.as_deref()) {
                *text = match encoding {
                    Some(_) => base64::engine::general_purpose::STANDARD.encode(redacted),
                    None => String::from_utf8_lossy(&redacted).into_owned(),
                };
            }
        }
        fields.values_mut().for_each(|field| self.messages(field));
    }

    fn names_header(&self, name: &str) -> bool {
        self.headers.iter().any(|n| n.eq_ignore_ascii_case(name))
    }

    /// Redacts what `tape` holds.
    pub fn tape(&self, tape: &mut Tape) {
        for entry in &mut tape.entries {
            let (request, response) = (&mut entry.request, &mut entry.response);
            request.url = self.urls(&request.url).into_owned();
            self.taped_body(&request.headers, &mut request.body, &mut request.encoding);
            self.taped_body(
                &response.headers,
                &mut response.body,
                &mut response.encoding,
            );
            self.taped_headers(&mut request.headers);
            self.taped_headers(&mut response.headers);
        }
    }

    fn taped_body(
        &self,
        headers: &Option<TapeHeaders>,
        body: &mut Option<String>,
        encoding: &mut Option<BodyEncoding>,
    ) {
        let Ok(bytes) = tape::body(body.as_deref(), *encoding) else {
            return;
        };
        if let Cow::Owned(redacted) = self.body(&bytes, content_type(headers)) {
            (*body, *encoding) = tape_body(&redacted.into());
        }
    }

    /// A named header is redacted as a whole, and the URLs in the others,
    /// such as `location`, as any URL is.
    fn taped_headers(&self, headers: &mut Option<TapeHeaders>) {
        for (name, value) in headers.iter_mut().flatten() {
            if self.names_header(name) {
                *value = HeaderValue::One(REDACTED.into());
                continue;
            }
            let all = match value {
                HeaderValue::One(one) => std::slice::from_mut(one),
                HeaderValue::Many(many) => many,
            };
            for one in all {
                if let Cow::Owned(redacted) = self.urls(one) {
                    *one = redacted;
                }
            }
        }
    }
}

/// The text of a WebDriver value, which is itself or is in its `value`.
fn text_of(value: &mut Value) -> Option<&mut String> {
    let value = if value.is_object() {
        value.get_mut("value")?
    } else {
        value
    };
    match value {
        Value::String(text) => Some(text),
        _ => None,
    }
}

fn hide(value: &mut Value) {
    *value = match value {
        Value::Object(_) => serde_json::json!({"type": "string", "value": REDACTED}),
        Value::Null => return,
        _ => REDACTED.into(),
    };
}

/// The content type a tape's headers give.
pub fn content_type(headers: &Option<TapeHeaders>) -> Option<&str> {
    match headers.as_ref()?.get("content-type")? {
        HeaderValue::One(v) => Some(v),
        HeaderValue::Many(vs) => vs.first().map(String::as_str),
    }
}

/// `body` with `with` in each of the places in `secret`, which are in order.
fn replaced<'a>(body: &'a [u8], secret: Vec<Range<usize>>, with: &str) -> Cow<'a, [u8]> {
    if secret.is_empty() {
        return Cow::Borrowed(body);
    }
    let mut out = Vec::with_capacity(body.len());
    let mut from = 0;
    for place in secret {
        out.extend_from_slice(&body[from..place.start]);
        out.extend_from_slice(with.as_bytes());
        from = place.end;
    }
    out.extend_from_slice(&body[from..]);
    Cow::Owned(out)
}

/// Reads a body that is known to be JSON.
struct Json<'a> {
    body: &'a [u8],
    at: usize,
}

/// A list or an object that is being read.
struct Open<'p> {
    /// What ends it.
    end: u8,
    /// What is left, from it, of each path that could still match: `None` in
    /// a value that is redacted as a whole.
    paths: Option<Vec<&'p [String]>>,
    /// Where it starts, when it is such a value itself.
    secret: Option<usize>,
}

impl Json<'_> {
    /// Where the values of the named fields are, in order. It keeps what is
    /// open in a list of its own: a body can be nested deeper than the stack.
    fn named(
        mut self,
        anywhere: impl Fn(&str) -> bool,
        paths: Vec<&[String]>,
    ) -> Vec<Range<usize>> {
        let mut secrets = Vec::new();
        let mut open: Vec<Open> = Vec::new();
        let mut next = Some((Some(paths), false));
        loop {
            if let Some((paths, secret)) = next.take() {
                self.space();
                let secret = secret.then_some(self.at);
                let end = match self.body[self.at] {
                    b'{' => b'}',
                    b'[' => b']',
                    _ => {
                        self.scalar();
                        secrets.extend(secret.map(|start| start..self.at));
                        0
                    }
                };
                if end != 0 {
                    self.at += 1;
                    open.push(Open { end, paths, secret });
                }
            }
            let Some(within) = open.last() else {
                return secrets;
            };
            if !self.more(within.end) {
                let closed = open.pop().and_then(|o| o.secret);
                secrets.extend(closed.map(|start| start..self.at));
                continue;
            }
            if within.end == b']' {
                next = Some((within.paths.clone(), false));
                continue;
            }
            let key = self.string();
            self.space();
            self.at += 1; // The colon.
            next = Some(match &within.paths {
                None => (None, false),
                Some(paths) => {
                    let below = paths.iter().filter(|p| p[0] == key).map(|p| &p[1..]);
                    let below: Vec<_> = below.collect();
                    let named = anywhere(&key) || below.iter().any(|p| p.is_empty());
                    ((!named).then_some(below), named)
                }
            });
        }
    }

    fn scalar(&mut self) {
        if self.body[self.at] == b'"' {
            self.string();
            return;
        }
        let rest = &self.body[self.at..];
        let ends = |b: &u8| matches!(b, b',' | b']' | b'}') || b.is_ascii_whitespace();
        self.at += rest.iter().position(ends).unwrap_or(rest.len());
    }

    fn space(&mut self) {
        while self.body[self.at].is_ascii_whitespace() {
            self.at += 1;
        }
    }

    /// Whether another item comes before `end`, which is passed if not.
    fn more(&mut self, end: u8) -> bool {
        self.space();
        if self.body[self.at] == b',' {
            self.at += 1;
            self.space();
        }
        let more = self.body[self.at] != end;
        self.at += usize::from(!more);
        more
    }

    fn string(&mut self) -> String {
        let start = self.at;
        self.at += 1;
        while self.body[self.at] != b'"' {
            self.at += if self.body[self.at] == b'\\' { 2 } else { 1 };
        }
        self.at += 1;
        // An escape can stand for half a character, which no name has.
        serde_json::from_slice(&self.body[start..self.at]).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const FORM: &str = "application/x-www-form-urlencoded";

    fn redactor(redact: Value) -> Redactor {
        let world = serde_json::from_value(json!({ "redact": redact })).unwrap();
        Redactor::of(Some(&world))
    }

    fn body(fields: &[&str], kind: &str, body: &str) -> String {
        let redactor = redactor(json!({ "fields": fields }));
        String::from_utf8(redactor.body(body.as_bytes(), Some(kind)).into_owned()).unwrap()
    }

    #[test]
    fn a_json_field_is_replaced_and_the_rest_stays_byte_for_byte() {
        let json = |fields: &[&str], text: &str| body(fields, "application/json", text);
        let was = r#" { "z": 1.50, "password" : {"a":[1,"}"]} , "a":"\"password\":1"} "#;
        let now = r#" { "z": 1.50, "password" : "spul:redacted" , "a":"\"password\":1"} "#;
        assert_eq!(json(&["password"], was), now);
        // Anywhere, in lists too, and however its name is written.
        assert_eq!(
            json(
                &["pin"],
                r#"[{"pin":null},[{"a":{"\u0070in":-1e3}}],{},[]]"#
            ),
            r#"[{"pin":"spul:redacted"},[{"a":{"\u0070in":"spul:redacted"}}],{},[]]"#
        );
        // A path only from the root, through lists.
        assert_eq!(
            json(
                &["card.number"],
                r#"{"card":[{"number":1},{"n":2}],"number":3,"a":{"card":{"number":4}}}"#
            ),
            r#"{"card":[{"number":"spul:redacted"},{"n":2}],"number":3,"a":{"card":{"number":4}}}"#
        );
        // Both of two with one name.
        assert_eq!(
            json(&["a"], r#"{"a":1,"a":2}"#),
            r#"{"a":"spul:redacted","a":"spul:redacted"}"#
        );
        for same in ["", "1", r#""password""#, "{", r#"{"b":{"b.a":1}}"#] {
            assert_eq!(json(&["password", "b.a"], same), same);
        }
    }

    #[test]
    fn a_form_field_is_replaced_by_its_name_or_its_place() {
        let form = |fields: &[&str], text: &str| body(fields, FORM, text);
        assert_eq!(
            form(
                &["password"],
                "a=1&pass%77ord=x%26y&&password&b=2&password="
            ),
            "a=1&pass%77ord=spul:redacted&&password&b=2&password=spul:redacted"
        );
        assert_eq!(
            form(
                &["password"],
                "user[password]=x&user%5Bname%5D=y&password[]=z&passwords=1"
            ),
            "user[password]=spul:redacted&user%5Bname%5D=y&password[]=spul:redacted&passwords=1"
        );
        assert_eq!(
            form(
                &["cards.number"],
                "cards[0][number]=4&number=5&a[cards][number]=6"
            ),
            "cards[0][number]=spul:redacted&number=5&a[cards][number]=6"
        );
        // Nothing calls this one a form.
        assert_eq!(body(&["a"], "text/plain", "a=1"), "a=1");
        // Some clients call JSON one.
        assert_eq!(form(&["a"], r#"{"a":1}"#), r#"{"a":"spul:redacted"}"#);
    }

    #[test]
    fn a_password_that_is_sent_needs_no_setting() {
        let sent = |redactor: Redactor, kind: &str, body: &str| {
            String::from_utf8(redactor.body(body.as_bytes(), Some(kind)).into_owned()).unwrap()
        };
        let was = r#"{"newPassword":"a","user":[{"pass_word":"b","PWD":1}],"pass":2,"email":"e"}"#;
        let now = r#"{"newPassword":"spul:redacted","user":[{"pass_word":"spul:redacted","PWD":"spul:redacted"}],"pass":2,"email":"e"}"#;
        assert_eq!(sent(Redactor::of_sent(None), "application/json", was), now);
        assert_eq!(
            sent(
                Redactor::of_sent(None),
                FORM,
                "user[password_confirmation]=a&login-passwd=b&name=c"
            ),
            "user[password_confirmation]=spul:redacted&login-passwd=spul:redacted&name=c"
        );
        // What is sent again keeps them, unless the world says so.
        assert_eq!(sent(Redactor::of(None), "application/json", was), was);
    }

    #[test]
    fn a_query_parameter_is_replaced_in_every_url() {
        let redactor = redactor(json!({ "query": ["token"] }));
        for (was, now) in [
            (
                "http://a/b?token=x&c=token#token=y",
                "http://a/b?token=spul:redacted&c=token#token=y",
            ),
            ("/b?c=1&to%6ben=é?d", "/b?c=1&to%6ben=spul:redacted"),
            (
                "GET http://a/?token=x was refused (\"http://a/?token=y\")",
                "GET http://a/?token=spul:redacted was refused (\"http://a/?token=spul:redacted\")",
            ),
            ("http://a/?token&tokens=1", "http://a/?token&tokens=1"),
            // A value can have a `?`. What follows one is redacted to be sure.
            (
                "/a?token=x?token=y&b=1?token=z",
                "/a?token=spul:redacted&b=1?token=spul:redacted",
            ),
        ] {
            assert_eq!(redactor.urls(was), now);
        }
        let mut event = json!({"url": "/?token=x", "args": [{"to": "/?token=y"}], "n": 1});
        redactor.urls_in(&mut event);
        let want = json!({"url": "/?token=spul:redacted",
            "args": [{"to": "/?token=spul:redacted"}], "n": 1});
        assert_eq!(event, want);
    }

    #[test]
    fn a_body_is_redacted_however_deep_and_after_a_byte_order_mark() {
        let deep = |value: &str| {
            let (open, close) = (r#"{"a":["#.repeat(100_000), "]}".repeat(100_000));
            format!("{open}{{\"pin\":{value}}}{close}")
        };
        let json = |text: &str| body(&["pin"], "application/json", text);
        assert!(json(&deep("1")) == deep(r#""spul:redacted""#));
        assert_eq!(
            json("\u{feff}{\"pin\":1}"),
            "\u{feff}{\"pin\":\"spul:redacted\"}"
        );
    }

    #[test]
    fn a_query_on_its_own_is_redacted_where_it_is_one() {
        let redactor = redactor(json!({ "query": ["token"] }));
        let mut span = json!({"url.query": "token=x&a=1", "note": "token=x"});
        redactor.urls_in(&mut span);
        let want = json!({"url.query": "token=spul:redacted&a=1", "note": "token=x"});
        assert_eq!(span, want);
    }

    #[test]
    fn what_a_webdriver_client_sends_is_recorded_without_its_named_values() {
        let redactor = redactor(json!({"headers": ["Authorization", "cookie"], "fields": ["pin"]}));
        let text = |value: &str| json!({"type": "string", "value": value});
        let message = |key: &str, cookie: &str, pin: &str| {
            json!({"source": "bidi", "params": {
                "headers": [{"name": "authorization", "value": text(key)},
                            {"name": "accept", "value": text("a")}],
                "cookie": {"name": "sid", "value": text(cookie), "domain": "a"},
                "body": text(&format!("{{\"pin\":{pin}}}")),
            }})
        };
        let hidden = "spul:redacted";
        let mut sent = message("Bearer x", "y", "1");
        redactor.messages(&mut sent);
        assert_eq!(sent, message(hidden, hidden, &format!("\"{hidden}\"")));
        let mut reply = json!({"result": {"cookies": [{"name": "sid", "value": "x"}],
            "bytes": {"type": "base64", "value": "eyJwaW4iOjF9"}}});
        redactor.messages(&mut reply);
        let want = json!({"result": {"cookies": [{"name": "sid", "value": hidden}],
            "bytes": {"type": "base64", "value": "eyJwaW4iOiJzcHVsOnJlZGFjdGVkIn0="}}});
        assert_eq!(reply, want);
        // By Chrome's own protocol, and what is a script's.
        let cdp = |key: &str| {
            json!({"params": {"headers": {"Authorization": key, "a": "b"}},
                   "args": [{"cookies": ["sid=x", {"name": "sid"}], "headers": [1, "a"]}]})
        };
        let mut sent = cdp("Bearer x");
        redactor.messages(&mut sent);
        assert_eq!(sent, cdp(hidden));
    }

    #[test]
    fn a_call_is_recorded_without_its_named_values() {
        let redactor = redactor(json!({"headers": ["x-key"], "fields": ["pin"]}));
        let mut call =
            json!({"headers": {"X-Key": "k", "Content-Type": FORM}, "text": "pin=1&a=2"});
        redactor.sent(&mut call);
        let want = json!({"headers": {"X-Key": "spul:redacted", "Content-Type": FORM},
            "text": "pin=spul:redacted&a=2"});
        assert_eq!(call, want);
        let mut call = json!({"path": "/", "body": [{"pin": 1, "a": 2}]});
        redactor.sent(&mut call);
        assert_eq!(
            call,
            json!({"path": "/", "body": [{"pin": "spul:redacted", "a": 2}]})
        );
    }

    #[test]
    fn a_tape_keeps_no_named_value() {
        let redact = json!({"headers": ["Authorization", "set-cookie"], "query": ["token"],
            "fields": ["password"]});
        let mut tape: Tape = serde_json::from_value(json!({
            "version": 1, "test": "t", "recorded_at": "then",
            "entries": [{
                "request": {"method": "POST", "url": "{app}/?token=x",
                    "headers": {"authorization": "x", "content-type": format!("{FORM}; charset=UTF-8")},
                    "body": "password=x&a=1"},
                "response": {"status": 302,
                    "headers": {"set-cookie": ["a=x", "b=x"], "location": "/?token=x"},
                    "body": "eyJwYXNzd29yZCI6IngifQ==", "encoding": "base64"},
            }],
        }))
        .unwrap();
        redactor(redact).tape(&mut tape);
        let entry = json!(tape.entries[0]);
        let hidden = "spul:redacted";
        let want = json!({
            "request": {"method": "POST", "url": format!("{{app}}/?token={hidden}"),
                "headers": {"authorization": hidden, "content-type": format!("{FORM}; charset=UTF-8")},
                "body": format!("password={hidden}&a=1")},
            "response": {"status": 302,
                "headers": {"set-cookie": hidden, "location": format!("/?token={hidden}")},
                "body": format!("{{\"password\":\"{hidden}\"}}")},
        });
        assert_eq!(entry, want);
    }
}
