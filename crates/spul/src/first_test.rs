//! The first test `spul init` writes in a new project, and the script that
//! runs it. `spec/skills.md` ("A first test") says when.

use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
};

use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use spul_build::npm::Npm;
use spul_protocol::{
    protocol::{
        AssertResult, ItemOutcome, Method, Node, Outcome, RunResult, SessionNewResult,
        TimelineQueryResult, TreeGetResult,
    },
    timeline::Event,
};

use crate::{
    client::{Client, Failure},
    frameworks::uncommented,
};

/// The package a test imports from.
const PACKAGE: &str = "@spul/test";

/// The longest name a first test looks for.
const LONG: usize = 80;

/// How many things on a page are tried.
const TRIES: usize = 20;

/// Runs every test in `e2e/`, whichever way it is spelt. One file at a time,
/// as each starts the app's services on the ports `spul.toml` gives them.
const SCRIPT: &str = "node --test --test-concurrency=1 \"e2e/**/*.test.{ts,mts,js,mjs}\"";

/// The script `npm init` writes, which is no test.
const NPM_TEST: &str = "echo \"Error: no test specified\" && exit 1";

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

/// Why there is to be no first test, and what to do.
#[derive(Debug)]
pub enum No {
    /// The app's package does not have the one a test imports. The command
    /// that gets it.
    Package(String),
    Other(String),
}

impl FirstTest {
    /// The test for the app in `dir` that opens at `url`, and its
    /// `package.json`, now `manifest`, with a script that runs it.
    pub fn plan(
        root: &Path,
        dir: &str,
        url: &str,
        manifest: &str,
    ) -> Result<(FirstTest, String), No> {
        let place = |file: &str| match dir {
            "" => file.to_owned(),
            dir => format!("{dir}/{file}"),
        };
        let at = place("package.json");
        let package: Value = serde_json::from_str(manifest)
            .map_err(|e| No::Other(format!("{at} cannot be read: {e}")))?;
        let has = |package: &Value, name: &str| {
            let lists = ["dependencies", "devDependencies"];
            lists.iter().any(|list| package[list].get(name).is_some())
        };
        let tsconfig = fs::read_to_string(root.join(place("tsconfig.json"))).ok();
        let built = tsconfig.as_deref().map_or(Built::Neither, built);
        let typed = tsconfig.is_some() || has(&package, "typescript");
        let extension = match (
            typed && built == Built::Neither,
            package["type"] == "module",
        ) {
            (true, true) => "ts",
            (true, false) => "mts",
            (false, true) => "js",
            (false, false) => "mjs",
        };
        let own = ["test", "test:unit"].into_iter().find(|name| {
            let own = &package["scripts"][name];
            !own.is_null() && !(*name == "test" && own == NPM_TEST)
        });
        if let Some(own) = own {
            return Err(No::Other(format!(
                "{at} has a {own} script, which spul test runs. To run tests in e2e as well, add \
                 this to it: && {SCRIPT}"
            )));
        }
        let e2e = fs::read_dir(root.join(place("e2e")));
        let free = match e2e {
            Ok(mut files) => files.next().is_none(),
            Err(e) => e.kind() == io::ErrorKind::NotFound,
        };
        if !free {
            return Err(No::Other(format!(
                "{} is there already. To have spul test run tests in it, add a test script to \
                 {at}, such as {SCRIPT}",
                place("e2e")
            )));
        }
        if built == Built::Both {
            return Err(No::Other(format!(
                "{} would build the tests in e2e into the app. Add \"exclude\": [\"e2e\"] to it, \
                 and this test script to {at}: {SCRIPT}",
                place("tsconfig.json")
            )));
        }
        let name = Npm::new(root)
            .package_in(dir)
            .map_err(|e| No::Other(format!("Spul cannot tell which packages are here: {e}")))?;
        let Some(name) = name else {
            return Err(No::Other(format!(
                "Spul runs no scripts of {at}. It needs a lockfile beside it, or a place in the \
                 workspaces of the package.json above it"
            )));
        };
        // Node.js looks in the directories above as well.
        let above = fs::read_to_string(root.join("package.json")).ok();
        let above = above.and_then(|text| serde_json::from_str::<Value>(&text).ok());
        if !has(&package, PACKAGE) && !above.as_ref().is_some_and(|above| has(above, PACKAGE)) {
            let place = match above {
                None => format!(" in {dir}"),
                Some(_) => String::new(),
            };
            return Err(No::Package(format!(
                "npm install --save-dev {PACKAGE}{place}"
            )));
        }
        let new = with_script(manifest, "test", SCRIPT).ok_or_else(|| {
            No::Other(format!(
                "Spul cannot tell where in {at} a test script goes. Add one: {SCRIPT}"
            ))
        })?;
        let first = FirstTest {
            path: place(&format!("e2e/first.test.{extension}")),
            url: url.to_owned(),
            target: format!("npm:{name}"),
        };
        Ok((first, new))
    }

    /// Builds what is here and opens the app on the daemon at `daemon`: what
    /// to check on its front page, if there is anything.
    pub async fn look(&self, daemon: &str) -> Result<Option<Shown>, Failure> {
        let mut client = Client::connect(daemon).await?;
        // All of it, as the app may need a service of another package.
        let built: RunResult = read(client.call(Method::BuildRun, json!({})).await?)?;
        // Left out where the package has no build script.
        let settled = |outcome| matches!(outcome, ItemOutcome::Pass | ItemOutcome::Skipped);
        let own = built.items.iter().find(|item| item.name == self.target);
        if let Some(own) = own.filter(|own| !settled(own.outcome)) {
            let why = own.reason.as_deref().unwrap_or_default();
            return Err(Failure::Transport(format!("its build failed: {why}")));
        }
        let session = client.call(Method::SessionNew, json!({})).await?;
        let session: SessionNewResult = read(session)?;
        let seen = self.front(&mut client, &session).await;
        let of = json!({ "session": session.session });
        let ended = client.call(Method::SessionEnd, of).await;
        let seen = seen?;
        ended.map(|_| seen)
    }

    async fn front(
        &self,
        client: &mut Client,
        session: &SessionNewResult,
    ) -> Result<Option<Shown>, Failure> {
        let id = &session.session;
        let open = json!({ "session": id, "url": self.url });
        client.call(Method::AppOpen, open).await?;
        if let Some(run) = &session.run {
            let query = json!({ "run": run, "streams": ["network"], "max_bytes": 1 << 20 });
            let query: TimelineQueryResult =
                read(client.call(Method::TimelineQuery, query).await?)?;
            if let Some(status) = status(&query.events).filter(|status| *status >= 400) {
                let why = format!("{} answers with status {status}", self.url);
                return Err(Failure::Transport(why));
            }
        }
        let tree = client.call(Method::TreeGet, json!({ "session": id }));
        let tree: TreeGetResult = read(tree.await?)?;
        for shown in named(&tree.root).into_iter().take(TRIES) {
            let assert = json!({
                "session": id,
                "locator": { "role": shown.role, "name": shown.name },
                "expect": { "visible": true },
            });
            // One it cannot find is not one to look for either.
            let Ok(held) = client.call(Method::AssertState, assert).await else {
                continue;
            };
            if read::<AssertResult>(held)?.outcome == Outcome::Pass {
                return Ok(Some(shown));
            }
        }
        Ok(None)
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
                first_line(why.trim_start_matches("spul: "))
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

/// The first line of `why`, which may hold all that a build said.
fn first_line(why: &str) -> &str {
    why.lines().next().unwrap_or_default().trim_end()
}

/// Something on a page that a test can find by role and name.
#[derive(Debug, PartialEq)]
pub struct Shown {
    /// `heading`, `button` or `link`, which the client has a method for each
    /// of.
    role: &'static str,
    name: String,
}

/// What a first test can check of a page, best first: each is the only one
/// of its role with its name.
fn named(root: &Node) -> Vec<Shown> {
    fn names<'n>(node: &'n Node, role: &str, found: &mut Vec<&'n str>) {
        if node.role == role {
            found.push(&node.name);
        }
        for child in &node.children {
            names(child, role, found);
        }
    }
    let roles = ["heading", "button", "link"].into_iter();
    let all = roles.flat_map(|role| {
        let mut found = Vec::new();
        names(root, role, &mut found);
        let alone = |name: &&str| found.iter().filter(|other| *other == name).count() == 1;
        let fits = |name: &&str| !name.trim().is_empty() && name.chars().count() <= LONG;
        let good = found
            .iter()
            .copied()
            .filter(|name| fits(name) && alone(name));
        let shown = |name: &str| Shown {
            role,
            name: name.into(),
        };
        good.map(shown).collect::<Vec<_>>()
    });
    all.collect()
}

/// The status the first document of these network events was answered with,
/// past any redirects.
fn status(events: &[Event]) -> Option<u64> {
    let request = &events.first()?.body["request"];
    let mut answers = events
        .iter()
        .rev()
        .filter(|e| &e.body["request"] == request);
    answers.find_map(|e| e.body["status"].as_u64())
}

fn read<T: DeserializeOwned>(answer: Value) -> Result<T, Failure> {
    serde_json::from_value(answer)
        .map_err(|e| Failure::Transport(format!("the daemon's answer cannot be read: {e}")))
}

/// Which files in `e2e/` a `tsconfig.json` would build into the app.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Built {
    Neither,
    /// Those in TypeScript, or it cannot be told.
    Typed,
    Both,
}

/// What the `tsconfig.json` that says `text` does to files in `e2e/`.
fn built(text: &str) -> Built {
    let Ok(config) = serde_json::from_str::<Value>(&uncommented(text, "//")) else {
        return Built::Typed;
    };
    let paths = |key: &str| config[key].as_array().map(Vec::as_slice);
    let first = |path: &Value| {
        let path = path.as_str().unwrap_or("*");
        let path = path.trim_start_matches("./");
        path.split('/').next().unwrap_or_default().to_owned()
    };
    let options = &config["compilerOptions"];
    let is = |key: &str, any: &[&str]| {
        let set = options[key].as_str().unwrap_or_default();
        any.iter().any(|one| set.eq_ignore_ascii_case(one))
    };
    // Checked and not built, and by rules that find the package.
    let modern = ["bundler", "node16", "nodenext"];
    let checked = options["noEmit"] == true
        && (is("moduleResolution", &modern)
            || options["moduleResolution"].is_null()
                && is(
                    "module",
                    &["node16", "node18", "node20", "nodenext", "preserve"],
                ));
    let elsewhere = match paths("include") {
        Some(include) => include.iter().all(|path| {
            let first = first(path);
            !first.contains('*') && !["", ".", "..", "e2e"].contains(&&*first)
        }),
        None => paths("files").is_some(),
    };
    let left_out = paths("exclude").is_some_and(|all| all.iter().any(|path| first(path) == "e2e"));
    if checked || elsewhere || left_out {
        Built::Neither
    } else if options["allowJs"] == true && options["noEmit"] != true {
        Built::Both
    } else {
        Built::Typed
    }
}

/// `manifest`, a `package.json`, with the script `name`, new or in place of
/// its own. Everything else in it stays as it is. `None` where that cannot be done.
fn with_script(manifest: &str, name: &str, command: &str) -> Option<String> {
    let script = format!("{}: {}", Value::from(name), Value::from(command));
    let top = Members::of(manifest, 0)?;
    let new = match top.value("scripts") {
        Some(at) => {
            let scripts = Members::of(manifest, at)?;
            match scripts.value(name) {
                Some(at) => {
                    let mut old = serde_json::Deserializer::from_str(&manifest[at..]).into_iter();
                    old.next()?.map(|_: Value| ()).ok()?;
                    let (before, rest) = (&manifest[..at], &manifest[at + old.byte_offset()..]);
                    format!("{before}{}{rest}", Value::from(command))
                }
                None => scripts.add(manifest, &script),
            }
        }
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

    #[test]
    fn the_script_npm_writes_is_replaced() {
        let old = format!(
            "{{\r\n\t\"scripts\": {{ \"test\" : {}, \"a\": \"b\" }} }}",
            Value::from(NPM_TEST)
        );
        let new = old.replace(
            &Value::from(NPM_TEST).to_string(),
            "\"node --test \\\"e2e/*\\\"\"",
        );
        assert_eq!(with(&old), new);
    }

    #[test]
    fn tests_stay_out_of_what_typescript_builds() {
        for (config, expected) in [
            (r#"{ "files": [], "references": [{ "path": "./a" }] }"#, Built::Neither),
            (r#"{ "include": ["src", "./env.d.ts"] }"#, Built::Neither),
            (r#"{ "exclude": ["dist", "e2e/**"] }"#, Built::Neither),
            (
                "{\n// Next.js\n\"compilerOptions\": { \"noEmit\": true, \"allowJs\": true, \"moduleResolution\": \"Bundler\" },\n\"include\": [\"**/*.mts\"] }",
                Built::Neither,
            ),
            (r#"{ "compilerOptions": { "noEmit": true, "moduleResolution": "node" } }"#, Built::Typed),
            (r#"{ "compilerOptions": { "outDir": "dist" } }"#, Built::Typed),
            (r#"{ "include": ["**/*.ts"] }"#, Built::Typed),
            (r#"{ "extends": "./base.json" }"#, Built::Typed),
            (r#"{ "compilerOptions": { "allowJs": true } }"#, Built::Both),
            ("{,", Built::Typed),
        ] {
            assert_eq!(built(config), expected, "{config}");
        }
    }

    #[test]
    fn the_answer_to_the_page_is_past_its_redirects() {
        let event = |body: Value| -> Event {
            serde_json::from_value(
                json!({ "seq": 1, "t": 0, "stream": "network", "run": "r", "body": body }),
            )
            .unwrap()
        };
        let events = [
            event(json!({ "request": "a", "phase": "request" })),
            event(json!({ "request": "a", "status": 302 })),
            event(json!({ "request": "a", "status": 404 })),
            event(json!({ "request": "b", "status": 200 })),
        ];
        assert_eq!(status(&events), Some(404));
        assert_eq!(status(&events[..1]), None);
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
        let page = |children| {
            named(&node("document", "Shop", children))
                .into_iter()
                .next()
        };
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
