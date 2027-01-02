//! `session.promote`: a session's calls, written as a test against
//! client/ts the way the e2e suite writes them (spec/agents.md, "Forking
//! and promoting"): a `// @live` header, elements by role and name only,
//! no sleeps, and a comment that links the session's run.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use spul_protocol::protocol::{Error, ErrorKind, Locator, Method, SessionClient};

/// One call the session made that a fork or a promoted test repeats: a
/// call that changes the app or its world, or an assertion, that passed;
/// or a `component.mount`, an `app.lifecycle` or an action begun that failed as
/// the app's failure, which only a fork replays.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub method: Method,
    pub params: Value,
    /// The seq of the last event the call recorded in its run, where the
    /// engine could tell: `session.fork` replays steps that end at or
    /// before its point.
    pub end: Option<u64>,
    /// The call failed (`not_actionable`), and a fork replays it whichever
    /// way it goes now. A `component.mount` or an action still changed the
    /// page, so a session holding one cannot be promoted: its test could not repeat it.
    /// An `app.lifecycle` changed nothing, and its test leaves it out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub failed: bool,
}

impl Step {
    /// Whether `session.fork` replays this step: it acts, it does not
    /// check.
    pub fn replayed(&self) -> bool {
        matches!(
            self.method,
            Method::AppOpen
                | Method::ActPerform
                | Method::ClockAdvance
                | Method::SnapshotRestore
                | Method::AppLifecycle
                | Method::HttpSend
                | Method::ComponentMount
        )
    }
}

/// Whether a call of `method` that answered `result` belongs in a
/// promoted test: it acts on the app or its world, or checks it, and it
/// passed. Reads (`tree.get`, `clock.now`) and saves leave no step.
pub fn kept(method: Method, result: &Value) -> bool {
    match method {
        Method::ActPerform | Method::AssertState | Method::AssertHistory => {
            result.get("outcome").and_then(Value::as_str) == Some("pass")
        }
        Method::AppOpen
        | Method::ClockAdvance
        | Method::SnapshotRestore
        | Method::AppLifecycle
        | Method::ComponentMount => true,
        // One still pending passed: it waits for a later clock.advance.
        Method::HttpSend => result.get("outcome").and_then(Value::as_str) != Some("failed"),
        _ => false,
    }
}

/// A JavaScript string literal. JSON strings are.
fn lit(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

/// `value` as a JavaScript literal, written as a person would: keys that
/// are identifiers unquoted, a space after each comma and colon.
fn js(value: &Value) -> String {
    match value {
        Value::Object(map) if map.is_empty() => "{}".into(),
        Value::Object(map) => {
            let fields: Vec<String> = map
                .iter()
                .map(|(k, v)| {
                    let ident = k
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                        && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                    // `__proto__: ...` would set the prototype, not a key.
                    let key = if k == "__proto__" {
                        format!("[{}]", lit(k))
                    } else if ident {
                        k.clone()
                    } else {
                        lit(k)
                    };
                    format!("{key}: {}", js(v))
                })
                .collect();
            format!("{{ {} }}", fields.join(", "))
        }
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(js).collect();
            format!("[{}]", items.join(", "))
        }
        other => other.to_string(),
    }
}

/// `params` without its `session`.
fn rest(params: &Value) -> Map<String, Value> {
    let mut map = params.as_object().cloned().unwrap_or_default();
    map.remove("session");
    map
}

/// The roles that the client has a method of the same name for.
const METHODS: &[&str] = &[
    "alert",
    "button",
    "checkbox",
    "dialog",
    "heading",
    "img",
    "link",
    "list",
    "listitem",
    "navigation",
    "region",
    "row",
    "searchbox",
    "status",
    "table",
    "textbox",
    "tree",
    "treeitem",
];

/// How a person writes what finds `locator`, from the app on, as in
/// `listitem("Mug").button("Add")`. `None` for a test handle, which tests do
/// not use.
pub fn spoken(locator: &Locator) -> Option<String> {
    let role = locator.role.as_deref()?;
    let name = match (&locator.name, &locator.contains) {
        (Some(name), _) => lit(name),
        (None, Some(part)) => format!("{{ contains: {} }}", lit(part)),
        (None, None) => String::new(),
    };
    let own = match (METHODS.contains(&role), name.is_empty()) {
        (true, _) => format!("{role}({name})"),
        (false, true) => format!("role({})", lit(role)),
        (false, false) => format!("role({}, {name})", lit(role)),
    };
    Some(match &locator.within {
        Some(within) => format!("{}.{own}", spoken(within)?),
        None => own,
    })
}

/// The client expression that finds `locator`, or why a promoted test
/// cannot find it.
fn element(locator: &Locator) -> Result<String, Error> {
    if let Some(handle) = &locator.handle {
        return Err(Error::new(
            ErrorKind::InvalidParams,
            format!(
                "the session found an element by its test handle {handle:?}; a promoted test finds elements by role and name only"
            ),
        ));
    }
    let scope = match &locator.within {
        Some(within) => element(within)?,
        None => "session.app".to_string(),
    };
    let Some(role) = &locator.role else {
        return Err(Error::new(
            ErrorKind::InvalidParams,
            "the session found an element with no role; a promoted test finds elements by role and name only",
        ));
    };
    Ok(match (&locator.name, &locator.contains) {
        (Some(name), _) => format!("{scope}.role({}, {})", lit(role), lit(name)),
        (None, Some(part)) => {
            format!("{scope}.role({}, {{ contains: {} }})", lit(role), lit(part))
        }
        (None, None) => format!("{scope}.role({})", lit(role)),
    })
}

fn locator(params: &Value, key: &str) -> Result<Locator, Error> {
    serde_json::from_value(params.get(key).cloned().unwrap_or(Value::Null)).map_err(|e| {
        Error::new(
            ErrorKind::ToolError,
            format!("a recorded locator did not read back: {e}"),
        )
    })
}

/// An assert.history subject: an action on an element is the element.
fn subject(matcher: &Value) -> Result<String, Error> {
    let only_action_on_element = matcher.get("stream").and_then(Value::as_str) == Some("action")
        && matcher.get("locator").is_some()
        && matcher.as_object().is_some_and(|m| m.len() == 2);
    if only_action_on_element {
        return element(&locator(matcher, "locator")?);
    }
    if let Some(found) = matcher.get("locator") {
        element(&serde_json::from_value(found.clone()).map_err(|e| {
            Error::new(
                ErrorKind::ToolError,
                format!("a recorded locator did not read back: {e}"),
            )
        })?)?;
    }
    Ok(js(matcher))
}

/// `{ session: session.id, ...params }`.
fn with_session(params: &Value) -> String {
    let rest = rest(params);
    if rest.is_empty() {
        return "{ session: session.id }".into();
    }
    let inner = js(&Value::Object(rest));
    format!("{{ session: session.id, {}", &inner[2..])
}

fn line(step: &Step) -> Result<Vec<String>, Error> {
    let p = &step.params;
    let text = |key: &str| p.get(key).and_then(Value::as_str).unwrap_or_default();
    Ok(match step.method {
        Method::AppOpen => vec![format!("await session.open({});", lit(text("url")))],
        Method::ActPerform => {
            let el = match (text("intent"), p.get("locator")) {
                ("press", None) => "session".to_owned(),
                _ => element(&locator(p, "locator")?)?,
            };
            let call = match text("intent") {
                "type" => format!("type({})", lit(text("text"))),
                "choose" => format!("choose({})", lit(text("text"))),
                "press" => format!("press({})", lit(text("key"))),
                "drag" => format!("dragTo({})", element(&locator(p, "to")?)?),
                "upload" => {
                    let files = p.get("files").and_then(Value::as_array);
                    let files = files.into_iter().flatten().filter_map(Value::as_str);
                    format!("upload({})", files.map(lit).collect::<Vec<_>>().join(", "))
                }
                intent => format!("{intent}()"),
            };
            vec![format!("await {el}.{call};")]
        }
        Method::AssertState if p.get("locator").is_none() => {
            let url = p.pointer("/expect/url").and_then(Value::as_str);
            let url = url.unwrap_or_default();
            vec![format!("await expect(session).toHaveURL({});", lit(url))]
        }
        Method::AssertState => {
            let el = element(&locator(p, "locator")?)?;
            let expect = p.get("expect").cloned().unwrap_or_default();
            let mut lines = Vec::new();
            let check = |what: String| format!("await expect({el}).{what};");
            if let Some(visible) = expect.get("visible").and_then(Value::as_bool) {
                lines.push(check(
                    if visible {
                        "toBeVisible()"
                    } else {
                        "toBeHidden()"
                    }
                    .into(),
                ));
            }
            if let Some(enabled) = expect.get("enabled").and_then(Value::as_bool) {
                lines.push(check(
                    if enabled {
                        "toBeEnabled()"
                    } else {
                        "toBeDisabled()"
                    }
                    .into(),
                ));
            }
            if let Some(value) = expect.get("value").and_then(Value::as_str) {
                lines.push(check(format!("toHaveValue({})", lit(value))));
            }
            if let Some(name) = expect.get("name").and_then(Value::as_str) {
                lines.push(check(format!("toHaveName({})", lit(name))));
            }
            for (state, matcher) in [
                ("checked", "toBeChecked"),
                ("selected", "toBeSelected"),
                ("current", "toBeCurrent"),
            ] {
                match expect.get(state).and_then(Value::as_bool) {
                    Some(true) => lines.push(check(format!("{matcher}()"))),
                    Some(false) => lines.push(check(format!("{matcher}(false)"))),
                    None => {}
                }
            }
            if let Some(count) = expect.get("count").and_then(Value::as_u64) {
                lines.push(check(format!("toHaveCount({count})")));
            }
            lines
        }
        Method::AssertHistory => {
            let first = subject(p.get("subject").unwrap_or(&Value::Null))?;
            let args = match p.get("other") {
                Some(other) => format!("{first}, {}", subject(other)?),
                None => first,
            };
            vec![format!(
                "await session.history.{}({args});",
                text("predicate")
            )]
        }
        Method::ComponentMount => match p.get("props") {
            Some(props) => vec![format!(
                "await session.mount({}, {});",
                lit(text("component")),
                js(props)
            )],
            None => vec![format!("await session.mount({});", lit(text("component")))],
        },
        Method::AppLifecycle if text("event") == "reload" => {
            vec!["await session.reload();".to_owned()]
        }
        Method::AppLifecycle => {
            vec![format!(
                "await session.lifecycle({});",
                js(&Value::Object(rest(p)))
            )]
        }
        Method::HttpSend => {
            let mut request = rest(p);
            request.remove("service");
            vec![format!(
                "await session.send({}, {});",
                lit(text("service")),
                js(&Value::Object(request))
            )]
        }
        method => vec![format!(
            "await session.caller.call({}, {});",
            lit(method.as_str()),
            with_session(p)
        )],
    })
}

/// What a promoted test needs besides its steps.
pub struct Header<'a> {
    /// The test's name in its suite.
    pub name: &'a str,
    /// Its name as `RunItem::name` gives it.
    pub test: &'a str,
    /// The run it was promoted from.
    pub run: &'a str,
    /// How the test imports client/ts.
    pub client: &'a str,
    /// What drives the session's app, and so the test's.
    pub session: SessionClient,
}

/// The test code for `steps`.
pub fn typescript(header: &Header, steps: &[Step]) -> Result<String, Error> {
    let mut body = Vec::new();
    for step in steps {
        body.extend(line(step)?);
    }
    let uses_expect = steps.iter().any(|s| s.method == Method::AssertState);
    let mut code = String::new();
    code.push_str("// @live spul-daemon: the daemon that runs this test's app in its world.\n");
    code.push_str(&format!(
        "// Promoted by session.promote from run {run}: `spul query {run}`, or the live view at #run={run}.\n",
        run = header.run
    ));
    code.push_str(&format!(
        "import {{ {} }} from {};\n\n",
        if uses_expect {
            "expect, promoted"
        } else {
            "promoted"
        },
        lit(header.client)
    ));
    code.push_str(&format!(
        "promoted(\n  {},\n  async (session) => {{\n",
        lit(header.name)
    ));
    for l in &body {
        code.push_str("    ");
        code.push_str(l);
        code.push('\n');
    }
    let client = match header.session {
        SessionClient::Browser => "",
        SessionClient::None => ", client: \"none\"",
    };
    code.push_str(&format!(
        "  }},\n  {{ test: {}{client} }},\n);\n",
        lit(header.test)
    ));
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_locator_is_spoken_as_a_person_writes_it() {
        let read = |json: &str| spoken(&serde_json::from_str(json).unwrap());
        let said = |json: &str| read(json).unwrap();
        assert_eq!(
            said(
                r#"{"role":"button","name":"Add \"it\"","within":{"role":"listitem","name":"Mug"}}"#
            ),
            r#"listitem("Mug").button("Add \"it\"")"#
        );
        assert_eq!(said(r#"{"role":"cell"}"#), r#"role("cell")"#);
        assert_eq!(
            said(r#"{"role":"cell","contains":"3"}"#),
            r#"role("cell", { contains: "3" })"#
        );
        assert_eq!(said(r#"{"role":"list"}"#), "list()");
        assert_eq!(
            read(r#"{"role":"button","name":"a","within":{"handle":"n1"}}"#),
            None
        );
    }

    #[test]
    fn the_client_has_a_method_for_each_role_it_is_said_to() {
        let client = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../client/ts/src/session.ts"
        );
        let client = std::fs::read_to_string(client).unwrap();
        for role in METHODS {
            let method =
                format!("  {role}(name?: Name): Element {{ return this.role(\"{role}\", name); }}");
            assert!(client.contains(&method), "{role}");
        }
    }
}
