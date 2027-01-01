//! How a request a tape answers differs from the one it recorded
//! (spec/world.md, "Requests that differ from the tape"): its body, by
//! value, but for the fields the world says vary.

use std::borrow::Cow;

use serde_json::{Map, Value};
use spul_protocol::world::{TapeRequest, World};

use crate::{
    redact::{self, Redactor},
    tape,
};

/// The longest text of one value, and of a whole difference, in characters.
const MAX_VALUE: usize = 80;
const MAX_DIFFERENCE: usize = 1000;

const FORM: &str = "application/x-www-form-urlencoded";

/// How a world compares what is asked of its tapes.
#[derive(Debug, Clone, Default)]
pub struct Rules {
    varies: Vec<String>,
    redactor: Redactor,
    /// For the text of a difference, which a run keeps.
    shown: Redactor,
}

impl Rules {
    pub fn of(world: &World) -> Rules {
        let varies = world.tapes.as_ref().and_then(|t| t.varies.clone());
        Rules {
            varies: varies.unwrap_or_default(),
            redactor: Redactor::of(Some(world)),
            shown: Redactor::of_sent(Some(world)),
        }
    }

    /// The first way the body of `now` differs from that of `taped`, if it
    /// does: `$.quantity is 5, was 1`. `app` is the app's origin. Passwords
    /// are compared, and never in the text.
    pub fn differs(
        &self,
        taped: &TapeRequest,
        now: &TapeRequest,
        app: Option<&str>,
    ) -> Option<String> {
        self.compared(taped, now, app, &self.redactor)?;
        let shown = self.compared(taped, now, app, &self.shown);
        Some(shown.unwrap_or_else(|| "a password differs".into()))
    }

    fn compared(
        &self,
        taped: &TapeRequest,
        now: &TapeRequest,
        app: Option<&str>,
        redactor: &Redactor,
    ) -> Option<String> {
        let read = |r: &TapeRequest| {
            let body = tape::body(r.body.as_deref(), r.encoding)?;
            let redacted = redactor.body(&body, redact::content_type(&r.headers));
            Ok::<_, String>(redacted.into_owned())
        };
        let (was, is_now) = match (read(taped), read(now)) {
            (Ok(was), Ok(now)) => (was, now),
            // Nothing is the same as a body that cannot be read.
            (Err(why), _) | (_, Err(why)) => return Some(why),
        };
        if was == is_now {
            return None;
        }
        // Its boundary is random. One that is gone is a difference still.
        let multipart = |r: &TapeRequest| is(r, "multipart/form-data");
        if multipart(taped) || multipart(now) {
            let gone =
                (was.is_empty() && !multipart(taped)) || (is_now.is_empty() && !multipart(now));
            return gone.then(|| "body differs".into());
        }
        // JSON whatever it is called: some clients call every body a form.
        let sides = [(taped, &was), (now, &is_now)];
        let is_json = |body: &[u8]| body.is_empty() || json(body).is_some();
        let read = if sides.iter().all(|(_, body)| is_json(body)) {
            json
        } else if (sides.iter()).all(|(r, body)| body.is_empty() || is(r, FORM)) {
            form
        } else {
            |_: &[u8]| None
        };
        let fields = |body: &[u8]| {
            let mut fields = read(body)?;
            for name in &self.varies {
                each(&mut fields, name, &mut |object, key| {
                    object.remove(key);
                });
            }
            Some(fields)
        };
        let found = match (fields(&was), fields(&is_now)) {
            (Some(was), Some(now)) => first("$", Some(&was), Some(&now), app)?,
            (Some(was), None) if is_now.is_empty() => first("$", Some(&was), None, app)?,
            (None, Some(now)) if was.is_empty() => first("$", None, Some(&now), app)?,
            _ => {
                let text = |body: &[u8]| std::str::from_utf8(body).map(str::to_owned);
                match (text(&was), text(&is_now)) {
                    (Ok(was), Ok(now)) if same_text(&was, &now, app) => return None,
                    _ => "body differs".into(),
                }
            }
        };
        Some(cut(&found, MAX_DIFFERENCE).into_owned())
    }
}

/// Whether the body of `request` is of this media type.
fn is(request: &TapeRequest, media_type: &str) -> bool {
    redact::content_type(&request.headers).is_some_and(|named| names(named, media_type))
}

/// Whether a content type is of this media type.
fn names(content_type: &str, media_type: &str) -> bool {
    let named = content_type.split(';').next().unwrap_or_default();
    named.trim().eq_ignore_ascii_case(media_type)
}

/// Whether a content type is a form's, url-encoded.
pub(crate) fn is_form(content_type: &str) -> bool {
    names(content_type, FORM)
}

/// A body that is a JSON object or array.
fn json(body: &[u8]) -> Option<Value> {
    let value: Value = serde_json::from_slice(body).ok()?;
    (value.is_object() || value.is_array()).then_some(value)
}

/// The fields of a form-urlencoded body: one sent more than once is a list.
fn form(body: &[u8]) -> Option<Value> {
    if body.is_empty() {
        return None;
    }
    let mut fields = Map::new();
    for pair in body.split(|b| *b == b'&').filter(|pair| !pair.is_empty()) {
        let at = pair.iter().position(|b| *b == b'=').unwrap_or(pair.len());
        let (name, value) = (
            decoded(&pair[..at]),
            decoded(pair.get(at + 1..).unwrap_or_default()),
        );
        let value = Value::from(value);
        match fields.get_mut(&name) {
            None => {
                fields.insert(name, value);
            }
            Some(Value::Array(all)) => all.push(value),
            Some(one) => *one = Value::from(vec![one.take(), value]),
        }
    }
    Some(Value::Object(fields))
}

/// A form's text without its percent encoding.
pub(crate) fn decoded(text: &[u8]) -> String {
    let mut out = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        let hex = text.get(at + 1..at + 3).and_then(|hex| {
            let digit = |b: u8| char::from(b).to_digit(16);
            Some((digit(hex[0])? * 16 + digit(hex[1])?) as u8)
        });
        match (text[at], hex) {
            (b'%', Some(byte)) => {
                out.push(byte);
                at += 2;
            }
            (b'+', _) => out.push(b' '),
            (byte, _) => out.push(byte),
        }
        at += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Does something to each field `name` names, as `redact.fields` does: one
/// with no dot anywhere in the body, a dotted path from its root. Lists are
/// crossed item by item.
fn each(value: &mut Value, name: &str, then: &mut impl FnMut(&mut Map<String, Value>, &str)) {
    match value {
        Value::Array(items) => {
            for item in items {
                each(item, name, then);
            }
        }
        Value::Object(object) => match name.split_once('.') {
            Some((first, rest)) => {
                if let Some(inner) = object.get_mut(first) {
                    at(inner, rest, then);
                }
            }
            None => {
                if object.contains_key(name) {
                    then(object, name);
                }
                for inner in object.values_mut() {
                    each(inner, name, then);
                }
            }
        },
        _ => {}
    }
}

/// The same for a path from `value`, however few names are left of it.
fn at(value: &mut Value, path: &str, then: &mut impl FnMut(&mut Map<String, Value>, &str)) {
    match value {
        Value::Array(items) => {
            for item in items {
                at(item, path, then);
            }
        }
        Value::Object(object) => match path.split_once('.') {
            Some((first, rest)) => {
                if let Some(inner) = object.get_mut(first) {
                    at(inner, rest, then);
                }
            }
            None if object.contains_key(path) => then(object, path),
            None => {}
        },
        _ => {}
    }
}

/// The first difference at or below `path`: what the tape has first, then
/// what only the request does.
fn first(
    path: &str,
    was: Option<&Value>,
    now: Option<&Value>,
    app: Option<&str>,
) -> Option<String> {
    match (was, now) {
        (Some(Value::Object(was)), Some(Value::Object(now))) => {
            let added = now.keys().filter(|key| !was.contains_key(*key));
            let mut keys = was.keys().chain(added);
            return keys
                .find_map(|key| first(&format!("{path}.{key}"), was.get(key), now.get(key), app));
        }
        (Some(Value::Array(was)), Some(Value::Array(now))) => {
            let mut items = 0..was.len().max(now.len());
            return items.find_map(|i| first(&format!("{path}[{i}]"), was.get(i), now.get(i), app));
        }
        (Some(Value::String(was)), Some(Value::String(now))) if same_text(was, now, app) => {
            return None
        }
        (Some(Value::Number(was)), Some(Value::Number(now))) if same_number(was, now) => {
            return None
        }
        (was, now) if was == now => return None,
        _ => {}
    }
    Some(format!("{path} is {}, was {}", named(now), named(was)))
}

/// 1 and 1.0 are one number, which services write in either way.
fn same_number(was: &serde_json::Number, now: &serde_json::Number) -> bool {
    was == now || ((was.is_f64() || now.is_f64()) && was.as_f64() == now.as_f64())
}

/// A value as a difference names it.
fn named(value: Option<&Value>) -> String {
    match value {
        None => "missing".into(),
        Some(Value::Object(_)) => "object".into(),
        Some(Value::Array(_)) => "array".into(),
        Some(value) => cut(&value.to_string(), MAX_VALUE).into_owned(),
    }
}

fn cut(text: &str, most: usize) -> Cow<'_, str> {
    match text.char_indices().nth(most) {
        None => text.into(),
        Some(_) => {
            let kept = text.chars().take(most - 1);
            format!("{}…", kept.collect::<String>()).into()
        }
    }
}

/// Whether two texts are the same once the app's origin reads as `{app}` in
/// both. A body is taped as it was sent, so an origin on this machine where
/// `now` names the app is the one the tape was recorded at.
fn same_text(was: &str, now: &str, app: Option<&str>) -> bool {
    if was == now {
        return true;
    }
    let Some(app) = app else {
        return false;
    };
    let (mut was, mut now) = (was, now);
    while let Some(at) = origin_in(now, app) {
        if was.get(..at) != now.get(..at) {
            return false;
        }
        (was, now) = (&was[at..], &now[at + app.len()..]);
        let same = was.strip_prefix(app).filter(|rest| ends_origin(rest));
        let taped = was.strip_prefix(tape::APP).or(same);
        let Some(rest) = taped.or_else(|| after_local_origin(was)) else {
            return false;
        };
        was = rest;
    }
    was == now
}

/// Where `app` is first named as a whole origin: `http://a.test` is not in
/// `http://a.test.example` or `http://a.test:80`.
fn origin_in(text: &str, app: &str) -> Option<usize> {
    let mut named = text.match_indices(app).map(|(at, _)| at);
    named.find(|at| ends_origin(&text[at + app.len()..]))
}

fn ends_origin(rest: &str) -> bool {
    let goes_on = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '@' | '_');
    // A sentence can end with one.
    let mut rest = rest.chars();
    match rest.next() {
        Some('.' | ':') => !rest.next().is_some_and(goes_on),
        Some(c) => !goes_on(c),
        None => true,
    }
}

/// What follows the origin of a server on this machine that `text` starts
/// with.
fn after_local_origin(text: &str) -> Option<&str> {
    let rest = text
        .strip_prefix("http://")
        .or_else(|| text.strip_prefix("https://"))?;
    let hosts = ["localhost", "127.0.0.1", "[::1]"];
    let rest = hosts.iter().find_map(|host| rest.strip_prefix(host))?;
    let rest = match rest.strip_prefix(':') {
        Some(port) => port.trim_start_matches(|c: char| c.is_ascii_digit()),
        None => rest,
    };
    ends_origin(rest).then_some(rest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use spul_protocol::world::{HeaderValue, Redact, TapesDecl};
    use std::collections::BTreeMap;

    fn request(kind: &str, body: &str) -> TapeRequest {
        let kind = HeaderValue::One(kind.into());
        TapeRequest {
            method: "POST".into(),
            url: "http://a.test/".into(),
            headers: Some(BTreeMap::from([("content-type".into(), kind)])),
            body: (!body.is_empty()).then(|| body.into()),
            encoding: None,
        }
    }

    fn differs(rules: &Rules, kind: &str, was: &str, now: &str) -> Option<String> {
        let app = Some("http://app.test");
        rules.differs(&request(kind, was), &request(kind, now), app)
    }

    fn how(was: &str, now: &str) -> Option<String> {
        differs(&Rules::default(), "application/json", was, now)
    }

    fn rules(varies: &[&str], redacted: &[&str]) -> Rules {
        let all = |names: &[&str]| Some(names.iter().map(|n| (*n).to_owned()).collect());
        Rules::of(&World {
            tapes: Some(TapesDecl {
                varies: all(varies),
                ..Default::default()
            }),
            redact: Some(Redact {
                fields: all(redacted),
                ..Default::default()
            }),
            ..Default::default()
        })
    }

    #[test]
    fn json_is_compared_by_value() {
        for (was, now) in [
            (
                r#"{"a":1,"b":[true,null]}"#,
                r#"{ "b": [true, null], "a": 1.0 }"#,
            ),
            ("[]", " [ ]"),
        ] {
            assert_eq!(how(was, now), None, "{was} {now}");
        }
        for (was, now, difference) in [
            (
                r#"{"a":[{"b":1}]}"#,
                r#"{"a":[{"b":"1"}]}"#,
                r#"$.a[0].b is "1", was 1"#,
            ),
            (
                r#"{"a":1}"#,
                r#"{"a":1,"b":null}"#,
                "$.b is null, was missing",
            ),
            (r#"{"a":[1]}"#, r#"{"a":{}}"#, "$.a is object, was array"),
            ("[1,2]", "[1]", "$[1] is missing, was 2"),
            (r#"{"a":1}"#, "", "$ is missing, was object"),
            ("", "[]", "$ is array, was missing"),
            (r#"{"a":1}"#, "a", "body differs"),
            ("1", "2", "body differs"),
            // Beyond what a float tells apart.
            (
                r#"{"id":9007199254740993}"#,
                r#"{"id":9007199254740992}"#,
                "$.id is 9007199254740992, was 9007199254740993",
            ),
        ] {
            assert_eq!(how(was, now).as_deref(), Some(difference), "{was} {now}");
        }
    }

    #[test]
    fn a_form_is_compared_field_by_field() {
        let how = |was: &str, now: &str| differs(&Rules::default(), FORM, was, now);
        assert_eq!(how("a=x+y&b=%C3%A9", "b=é&a=x%20y"), None);
        assert_eq!(how("a=1&a=2", "a=1&a=2&"), None);
        let twice = how("a=1&a=2", "a=2&a=1");
        assert_eq!(twice.as_deref(), Some(r#"$.a[0] is "2", was "1""#));
        assert_eq!(how("a", "a=%2").as_deref(), Some(r#"$.a is "%2", was """#));
        let json = how(r#"{"a":1}"#, r#"{"a":2}"#);
        assert_eq!(json.as_deref(), Some("$.a is 2, was 1"));
        // The same text is not a form when nothing calls it one.
        let text = differs(&Rules::default(), "text/plain", "a=1&b=2", "b=2&a=1");
        assert_eq!(text.as_deref(), Some("body differs"));
    }

    #[test]
    fn fields_that_vary_are_not_compared() {
        let was = r#"{"id":1,"card":{"nonce":"a","at":1},"items":[{"at":1,"nonce":"x"}]}"#;
        let now = r#"{"card":{"nonce":"b","at":2},"items":[{"at":2,"nonce":"y"}]}"#;
        let how = |varies: &[&str]| differs(&rules(varies, &[]), "application/json", was, now);
        assert_eq!(how(&["id", "at", "nonce"]), None);
        assert_eq!(how(&["id", "at", "card.nonce", "items.nonce"]), None);
        let nonce = how(&["id", "at", "card.nonce"]);
        assert_eq!(
            nonce.as_deref(),
            Some(r#"$.items[0].nonce is "y", was "x""#)
        );
        // A path starts at the root.
        let deep = how(&["id", "card", "items.nonce.at", "at"]);
        assert_eq!(deep, nonce);
        let form = differs(&rules(&["at"], &[]), FORM, "at=1&b=2", "at=2&b=2");
        assert_eq!(form, None);
    }

    #[test]
    fn a_password_that_differs_is_told_and_not_shown() {
        let differs = |was: &str, now: &str| {
            let rules = Rules::of(&World::default());
            differs(&rules, "application/json", was, now)
        };
        let was = r#"{"password":"a","n":1}"#;
        assert_eq!(differs(was, was), None);
        assert_eq!(
            differs(was, r#"{"password":"b","n":1}"#).as_deref(),
            Some("a password differs")
        );
        assert_eq!(
            differs(was, r#"{"password":"b","n":2}"#).as_deref(),
            Some("$.n is 2, was 1")
        );
        assert_eq!(
            differs(was, r#"{"n":1}"#).as_deref(),
            Some(r#"$.password is missing, was "spul:redacted""#)
        );
    }

    #[test]
    fn a_redacted_value_is_never_named() {
        let rules = rules(&[], &["number"]);
        let how = |was: &str, now: &str| differs(&rules, "application/json", was, now);
        let taped = r#"{"card":{"number":"spul:redacted"}}"#;
        assert_eq!(how(taped, r#"{"card":{"number":"4242"}}"#), None);
        assert_eq!(
            how(taped, r#"{"card":{},"number":[4242]}"#).as_deref(),
            Some(r#"$.card.number is missing, was "spul:redacted""#)
        );
        assert_eq!(
            how("{}", r#"{"number":4242}"#).as_deref(),
            Some(r#"$.number is "spul:redacted", was missing"#)
        );
    }

    #[test]
    fn the_app_s_origin_is_the_same_wherever_it_was_served() {
        let how = |was: &str, now: &str| {
            let json = |url: &str| serde_json::json!({ "to": url }).to_string();
            how(&json(was), &json(now))
        };
        for was in [
            "http://127.0.0.1:41733/a http://localhost:3000.",
            "{app}/a {app}.",
            "http://app.test/a {app}.",
        ] {
            assert_eq!(
                how(was, "http://app.test/a http://app.test."),
                None,
                "{was}"
            );
        }
        for (was, now) in [
            ("http://127.0.0.1:1/a", "http://app.test/b"),
            ("http://127.0.0.1:1/a", "http://app.test.example/a"),
            ("http://pay.test/a", "http://app.test/a"),
            ("http://127.0.0.1:1.example/a", "http://app.test/a"),
            ("http://127.0.0.1:1", "http://localhost:2"),
            ("é", "http://app.test"),
        ] {
            assert!(how(was, now).is_some(), "{was} {now}");
        }
        // An app at the start of the taped one's origin.
        let app = Some("http://localhost");
        let (was, now) = ("http://localhost:3000/a", "http://localhost/a");
        let body = |text| request("text/plain", text);
        let how = Rules::default().differs(&body(was), &body(now), app);
        assert_eq!(how, None);
        let text = |was: &str, now: &str| differs(&Rules::default(), "text/plain", was, now);
        assert_eq!(text("at http://localhost:1/", "at http://app.test/"), None);
    }

    #[test]
    fn a_taped_body_that_cannot_be_read_is_no_body_s_equal() {
        let mut taped = request("text/plain", "?");
        taped.encoding = Some(spul_protocol::world::BodyEncoding::Base64);
        let how = Rules::default().differs(&taped, &request("text/plain", "?"), None);
        assert!(how.unwrap().contains("base64"));
    }

    #[test]
    fn a_multipart_body_is_not_compared_and_a_long_value_is_cut() {
        let kind = "multipart/form-data; boundary=x";
        assert_eq!(differs(&Rules::default(), kind, "--x", "--y"), None);
        let gone = Rules::default().differs(&request(kind, "--x"), &request("", ""), None);
        assert_eq!(gone.as_deref(), Some("body differs"));
        let long = "é".repeat(2000);
        let difference = how(r#"{"a":1}"#, &format!(r#"{{"a":"{long}"}}"#)).unwrap();
        assert!(difference.ends_with("é…, was 1"), "{difference}");
        assert_eq!(
            difference.chars().count(),
            "$.a is , was 1".len() + MAX_VALUE
        );
        let named = how("{}", &format!(r#"{{"{long}":1}}"#)).unwrap();
        assert_eq!(named.chars().count(), MAX_DIFFERENCE);
    }
}
