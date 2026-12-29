//! The first test `spul init` writes in a new project, and the script that
//! runs it. `spec/skills.md` ("A first test") says when.

use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
};

use serde_json::{json, Value};
use spul_protocol::protocol::{
    ItemOutcome, Method, Node, Outcome, RunResult, SessionNewResult, TreeGetResult,
};

use crate::client::{Client, Failure};

/// The package a test imports from.
const PACKAGE: &str = "spul";

/// The longest name a first test looks for.
const LONG: usize = 80;

/// A test to write once the project is set up.
#[derive(Debug)]
pub struct FirstTest {
    /// From the root, with `/` between its parts.
    pub path: String,
    /// Where it opens the app.
    url: String,
    /// What builds the app.
    target: String,
}

impl FirstTest {
    /// The test for the app in `dir` that opens at `url`, and its
    /// `package.json`, now `manifest`, with a script that runs it. An error
    /// is why there is to be none, and what to do.
    pub fn plan(
        root: &Path,
        dir: &str,
        url: &str,
        manifest: &str,
    ) -> Result<(FirstTest, String), String> {
        let place = |file: &str| match dir {
            "" => file.to_owned(),
            dir => format!("{dir}/{file}"),
        };
        let at = place("package.json");
        let package: Value =
            serde_json::from_str(manifest).map_err(|e| format!("{at} cannot be read: {e}"))?;
        let has = |name: &str| {
            let lists = ["dependencies", "devDependencies"];
            lists.iter().any(|list| package[list].get(name).is_some())
        };
        let extension = match (
            has("typescript") || root.join(place("tsconfig.json")).exists(),
            package["type"] == "module",
        ) {
            (true, true) => "ts",
            (true, false) => "mts",
            (false, true) => "js",
            (false, false) => "mjs",
        };
        let script = format!("node --test \"e2e/**/*.test.{extension}\"");
        let scripts = ["test", "test:unit"];
        if let Some(own) = scripts
            .iter()
            .find(|name| package["scripts"].get(name).is_some())
        {
            return Err(format!(
                "{at} has a {own} script, which spul test runs. To run tests in e2e as well, add \
                 this to it: && {script}"
            ));
        }
        let e2e = root.join(place("e2e"));
        if fs::read_dir(&e2e).is_ok_and(|mut files| files.next().is_some()) {
            return Err(format!(
                "{} has files already. To have spul test run tests in it, add a test script to \
                 {at}, such as {script}",
                place("e2e")
            ));
        }
        if !has(PACKAGE) {
            return Err(format!(
                "{at} does not depend on {PACKAGE}, which a test imports: npm install --save-dev \
                 {PACKAGE}"
            ));
        }
        let new = with_script(manifest, "test", &script).ok_or(format!(
            "Spul cannot tell where in {at} a test script goes. Add one: {script}"
        ))?;
        let directory = || {
            let real = root.join(dir).canonicalize().ok()?;
            Some(real.file_name()?.to_string_lossy().into_owned())
        };
        let name = package["name"].as_str().map(str::to_owned);
        let first = FirstTest {
            path: place(&format!("e2e/first.test.{extension}")),
            url: url.to_owned(),
            target: format!("npm:{}", name.or_else(directory).unwrap_or_default()),
        };
        Ok((first, new))
    }

    /// Builds the app and opens it on the daemon at `daemon`: what to check
    /// on its front page, if there is anything.
    pub async fn look(&self, daemon: &str) -> Result<Option<Shown>, Failure> {
        let unreadable = |e| Failure::Transport(format!("the daemon's answer cannot be read: {e}"));
        let mut client = Client::connect(daemon).await?;
        let built = json!({ "targets": [self.target] });
        let built = client.call(Method::BuildRun, built).await?;
        let built: RunResult = serde_json::from_value(built).map_err(unreadable)?;
        if built.outcome != Outcome::Pass {
            let failed = built.items.iter().find(|i| i.outcome != ItemOutcome::Pass);
            let why = failed.and_then(|i| i.reason.clone()).unwrap_or_default();
            return Err(Failure::Transport(format!("its build failed: {why}")));
        }
        let session = client.call(Method::SessionNew, json!({})).await?;
        let session: SessionNewResult = serde_json::from_value(session).map_err(unreadable)?;
        let of = json!({ "session": session.session });
        let seen = async {
            let open = json!({ "session": session.session, "url": self.url });
            client.call(Method::AppOpen, open).await?;
            let tree = client.call(Method::TreeGet, of.clone()).await?;
            let tree: TreeGetResult = serde_json::from_value(tree).map_err(unreadable)?;
            Ok(shown(&tree.root))
        };
        let seen = seen.await;
        let ended = client.call(Method::SessionEnd, of).await;
        let seen = seen?;
        ended.map(|_| seen)
    }

    /// Writes the test, from what was `seen` or why nothing was, and gives
    /// what to say of it. A file that is there by now stays.
    pub fn write(&self, root: &Path, seen: Result<Option<Shown>, String>) -> io::Result<String> {
        let path = root.join(&self.path);
        fs::create_dir_all(path.parent().unwrap_or(root))?;
        let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
        let shown = seen.as_ref().ok().and_then(Option::as_ref);
        file.write_all(self.code(shown).as_bytes())?;
        let mut said = format!("wrote {}\n", self.path);
        match &seen {
            Ok(Some(_)) => {}
            Ok(None) => said.push_str(
                "it only opens the app: its front page has no heading, button or link with a name \
                 of its own\n",
            ),
            Err(why) => said.push_str(&format!(
                "it only opens the app, as Spul could not look at its front page: {}\n",
                why.trim_start_matches("spul: ")
            )),
        }
        said.push_str("next: npx spul test\n");
        Ok(said)
    }

    fn code(&self, shown: Option<&Shown>) -> String {
        let text = |text: &str| Value::from(text).to_string();
        let open = format!("  await session.open({});\n", text(&self.url));
        let (imports, title, check) = match shown {
            None => ("test", "the front page opens".to_owned(), String::new()),
            Some(Shown { role, name }) => (
                "expect, test",
                format!("the front page shows a {role}"),
                format!(
                    "  await expect(session.app.{role}({})).toBeVisible();\n",
                    text(name)
                ),
            ),
        };
        format!(
            "import {{ {imports} }} from \"{PACKAGE}\";\n\n\
             test(\"{title}\", async (session) => {{\n{open}{check}}});\n"
        )
    }
}

/// Something on a page that a test can find by role and name.
#[derive(Debug, PartialEq)]
pub struct Shown {
    /// `heading`, `button` or `link`, which the client has a method for each
    /// of.
    role: &'static str,
    name: String,
}

/// What a first test checks of a page.
fn shown(root: &Node) -> Option<Shown> {
    fn named<'n>(node: &'n Node, role: &str, found: &mut Vec<&'n str>) {
        if node.role == role {
            found.push(&node.name);
        }
        for child in &node.children {
            named(child, role, found);
        }
    }
    ["heading", "button", "link"].into_iter().find_map(|role| {
        let mut names = Vec::new();
        named(root, role, &mut names);
        let alone = |name: &&&str| names.iter().filter(|other| other == name).count() == 1;
        let fits = |name: &&&str| !name.trim().is_empty() && name.chars().count() <= LONG;
        let name = names.iter().filter(fits).find(alone)?;
        Some(Shown {
            role,
            name: name.to_string(),
        })
    })
}

/// `manifest`, a `package.json`, with one more script. Everything else in it
/// stays as it is. `None` where that cannot be done.
fn with_script(manifest: &str, name: &str, command: &str) -> Option<String> {
    let script = format!("{}: {}", Value::from(name), Value::from(command));
    let top = Members::of(manifest, 0)?;
    let new = match top.value("scripts") {
        Some(at) => Members::of(manifest, at)?.add(manifest, &script),
        None => {
            let indent = top.indent(manifest).unwrap_or_default();
            let scripts = match indent.rsplit(['\n', '\r']).next() {
                Some(unit) if !unit.is_empty() => {
                    format!("\"scripts\": {{{indent}{unit}{script}{indent}}}")
                }
                _ => format!("\"scripts\": {{ {script} }}"),
            };
            top.add(manifest, &scripts)
        }
    };
    // Held to what a JSON parser makes of it.
    let mut wanted: Value = serde_json::from_str(manifest).ok()?;
    wanted
        .as_object_mut()?
        .entry("scripts")
        .or_insert(json!({}))[name] = command.into();
    (serde_json::from_str::<Value>(&new).ok()? == wanted).then_some(new)
}

/// Where the members of a JSON object are in its text.
struct Members {
    /// Each member's name, and where it and its value start.
    all: Vec<(String, usize, usize)>,
    /// Just after the opening brace, and after the last member, if any.
    start: usize,
    end: usize,
}

impl Members {
    /// Those of the first object at or after `from`.
    fn of(text: &str, from: usize) -> Option<Members> {
        let start = from + text[from..].find('{')? + 1;
        let mut found = Members {
            all: Vec::new(),
            start,
            end: start,
        };
        let bytes = text.as_bytes();
        let (mut at, mut depth) = (start, 0usize);
        // The name read last, while its value has not begun.
        let mut name: Option<(String, usize)> = None;
        while at < bytes.len() {
            let from = at;
            match bytes[at] {
                b'"' => {
                    at += 1;
                    while *bytes.get(at)? != b'"' {
                        at += if bytes[at] == b'\\' { 2 } else { 1 };
                    }
                    let next = text.get(at + 1..)?.trim_start();
                    if depth == 0 && name.is_none() && next.starts_with(':') {
                        let read = serde_json::from_str(text.get(from..=at)?).ok()?;
                        name = Some((read, from));
                        at = text.len() - next.len() + 1;
                        let value = text[at..].trim_start();
                        at = text.len() - value.len();
                        let (read, from) = name.take()?;
                        found.all.push((read, from, at));
                        continue;
                    }
                }
                b'{' | b'[' => depth += 1,
                b'}' if depth == 0 => return Some(found),
                b'}' | b']' => depth = depth.checked_sub(1)?,
                _ => {}
            }
            at += 1;
            if !bytes[from].is_ascii_whitespace() && !(depth == 0 && bytes[from] == b',') {
                found.end = at;
            }
        }
        None
    }

    fn value(&self, name: &str) -> Option<usize> {
        let found = self.all.iter().find(|(n, _, _)| n == name)?;
        Some(found.2)
    }

    /// What stands before the last member: a line's end and its indent.
    fn indent<'t>(&self, text: &'t str) -> Option<&'t str> {
        let (_, at, _) = self.all.last()?;
        let before = &text[..*at];
        Some(&before[before.trim_end().len()..])
    }

    /// `text` with `member` after the last one.
    fn add(&self, text: &str, member: &str) -> String {
        let (before, after) = match self.all.is_empty() {
            true => text.split_at(self.start),
            false => text.split_at(self.end),
        };
        match self.indent(text) {
            Some(indent) => format!("{before},{indent}{member}{after}"),
            None => format!("{before} {member} {}", after.trim_start()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(manifest: &str) -> String {
        with_script(manifest, "test", "node --test \"e2e/*\"").unwrap()
    }

    #[test]
    fn a_script_is_added_and_the_rest_of_the_file_stays() {
        let vite = "{\n  \"name\": \"a\",\n  \"scripts\": {\n    \"dev\": \"vite\",\n    \"build\": \"echo \\\"}\\\"\"\n  },\n  \"files\": [\"{\"]\n}\n";
        assert_eq!(
            with(vite),
            vite.replace(
                "\\\"}\\\"\"\n",
                "\\\"}\\\"\",\n    \"test\": \"node --test \\\"e2e/*\\\"\"\n"
            )
        );
        let windows = vite.replace('\n', "\r\n");
        assert_eq!(with(&windows), with(vite).replace('\n', "\r\n"));
        let tabs = vite.replace("  ", "\t");
        assert_eq!(with(&tabs), with(vite).replace("  ", "\t"));
    }

    #[test]
    fn scripts_are_made_where_there_are_none() {
        assert_eq!(
            with("{\n  \"name\": \"scripts\"\n}"),
            "{\n  \"name\": \"scripts\",\n  \"scripts\": {\n    \"test\": \"node --test \\\"e2e/*\\\"\"\n  }\n}"
        );
        for odd in [
            "{}",
            "{ \"scripts\": {} }",
            "{\"scripts\":{\"a\":\"b\"}}",
            "{\"a\":{\"scripts\":1},\"scripts\" : { }\n}",
            "{\n  \"scripts\": {\n  }\n}",
        ] {
            // with_script holds the result to what it should mean.
            with(odd);
        }
        assert_eq!(with_script("[]", "test", "x"), None);
        assert_eq!(with_script("{ \"scripts\": 3 }", "test", "x"), None);
    }

    fn node(role: &str, name: &str, children: Vec<Node>) -> Node {
        serde_json::from_value(json!({
            "id": "n1", "role": role, "name": name, "states": [], "actions": [],
            "bounds": {"x": 0, "y": 0, "width": 1, "height": 1}, "children": children,
        }))
        .unwrap()
    }

    #[test]
    fn a_page_is_known_by_its_first_name_that_is_its_own() {
        let page = |children| shown(&node("document", "Shop", children));
        let of = |role, name: &str| {
            Some(Shown {
                role,
                name: name.into(),
            })
        };
        let twice = || node("heading", "Mug", vec![]);
        let main = node("main", "", vec![node("heading", "Tea", vec![])]);
        let link = || node("link", "Help", vec![]);
        assert_eq!(
            page(vec![link(), twice(), twice(), main]),
            of("heading", "Tea")
        );
        assert_eq!(page(vec![link(), twice(), twice()]), of("link", "Help"));
        let long = node("heading", &"a".repeat(LONG + 1), vec![]);
        assert_eq!(page(vec![long, node("button", " ", vec![])]), None);
    }
}
