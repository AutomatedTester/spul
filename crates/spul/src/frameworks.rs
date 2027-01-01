//! The web apps `spul init` finds in a repository, and the tables of
//! `spul.toml` that run them. `spec/skills.md` ("Web frameworks") says what
//! it does with them.
//!
//! Everything here is read from the project's own files. What they do not
//! say becomes a comment in the tables, never a guess written as a fact.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use serde_json::Value;

/// Directories where no app is looked for: what tests read, what is
/// installed and what a build writes. Hidden ones are left out too.
const NO_APPS: &[&str] = &[
    "fixtures",
    "__fixtures__",
    "testdata",
    "test",
    "tests",
    "__tests__",
    "spec",
    "node_modules",
    "vendor",
    "venv",
    "__pycache__",
    "target",
    "dist",
    "build",
    "out",
    "tmp",
];

const LOCKFILES: &[&str] = &[
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "yarn.lock",
];

/// What the Python adapter puts a project's packages in.
const PYTHON: &str = ".venv/bin/python";

/// The first port given out, as development servers sit on 3000 and 8000.
const FIRST_PORT: i64 = 4001;

/// One app, found by its framework.
#[derive(Debug)]
pub struct App {
    pub framework: &'static str,
    /// From the root, with `/` between its parts; empty for the root.
    pub dir: String,
    name: String,
    runs: Runs,
    /// What it needs that its files do not settle.
    notes: Vec<String>,
}

#[derive(Debug)]
enum Runs {
    Service(Service),
    /// A build that a static host serves.
    Files(Files),
    /// It is an app that has no tables, and why.
    Unknown(&'static str),
}

#[derive(Debug, Default)]
struct Service {
    runtime: &'static str,
    start: Vec<String>,
    ready: Option<&'static str>,
    env: Vec<(&'static str, &'static str)>,
    workers: Vec<Vec<String>>,
    database: Option<Database>,
    /// The path its pages are under, when that is not `/`.
    base: Option<String>,
}

#[derive(Debug, Default)]
struct Database {
    /// Whether it is SQLite, and not Postgres.
    sqlite: bool,
    /// The variable, when that is not `DATABASE_URL`.
    variable: Option<String>,
    /// The form of its variable, when that is not the engine's usual one.
    url: Option<&'static str>,
    /// Its further databases: variable and name.
    also: Vec<(String, String)>,
    migrate: Vec<String>,
    env: Vec<(&'static str, &'static str)>,
    /// From the root.
    inputs: BTreeSet<String>,
}

#[derive(Debug)]
struct Files {
    /// From the root.
    dir: String,
    base: Option<String>,
    /// The file that answers for a path the app routes itself.
    fallback: Option<&'static str>,
    /// The paths its development server sends to a back end.
    back_end: Vec<String>,
}

impl App {
    /// Why there are no tables for it, if there are none.
    pub fn unknown(&self) -> Option<&'static str> {
        match self.runs {
            Runs::Unknown(why) => Some(why),
            _ => None,
        }
    }

    /// Whether Node.js runs it, or what builds it.
    pub fn on_node(&self) -> bool {
        match &self.runs {
            Runs::Service(service) => service.runtime == "node",
            Runs::Files(_) => true,
            Runs::Unknown(_) => false,
        }
    }

    /// Whether it may answer with no page at all.
    pub fn may_have_no_page(&self) -> bool {
        matches!(self.framework, "Express" | "NestJS")
    }

    /// Where it is, to say to a person.
    pub fn place(&self) -> &str {
        if self.dir.is_empty() {
            "the root"
        } else {
            &self.dir
        }
    }
}

const NO_START: &str = "Spul cannot tell from its files how to start it";
const NO_PROJECT: &str =
    "Spul builds Python from the [project] table of a pyproject.toml, which it does not have";

/// The apps in the repository at `root` that `config`, its `spul.toml`,
/// does not name, in the order of their directories.
pub fn find(root: &Path, config: &toml::Table) -> Vec<App> {
    let mut dirs = BTreeSet::new();
    projects(root, "", &mut dirs);
    let named = Named::of(config);
    let mut apps = Vec::new();
    for dir in &dirs {
        // A fixture that serves a directory of an app in this one is not
        // this one's.
        let nested = |other: &String| other != dir && within(other, dir);
        let served = |files: &String| {
            within(files, dir) && !dirs.iter().any(|d| nested(d) && within(files, d))
        };
        if named.services.iter().any(|service| service == dir) || named.files.iter().any(served) {
            continue;
        }
        let project = Project {
            root: root.into(),
            dir: dir.clone(),
        };
        apps.extend(javascript(&project));
        apps.extend(python(&project));
        apps.extend(rails(&project));
    }
    apps
}

/// Adds the directories in `dir` that have a manifest. One that cannot be
/// read, such as a database's, holds no app.
fn projects(root: &Path, dir: &str, found: &mut BTreeSet<String>) {
    for (name, is_dir) in names(&root.join(dir)) {
        let manifest = ["package.json", "pyproject.toml", "Gemfile", "manage.py"];
        if !is_dir && manifest.contains(&name.as_str()) {
            // Django's own script is in the project's directory or just
            // below it.
            let above = dir.rsplit_once('/').map_or("", |(above, _)| above);
            if name != "manage.py" || dir.is_empty() || !found.contains(above) {
                found.insert(dir.into());
            }
        }
    }
    for (name, is_dir) in names(&root.join(dir)) {
        if is_dir && !name.starts_with('.') && !NO_APPS.contains(&name.as_str()) {
            projects(root, &join(dir, &name), found);
        }
    }
}

/// What is in `dir`, in order, and whether each is a directory. A link to a
/// directory is not one, as it may lead back up.
fn names(dir: &Path) -> Vec<(String, bool)> {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    let mut names: Vec<(String, bool)> = entries
        .filter_map(|entry| {
            let is_dir = entry.file_type().ok()?.is_dir();
            Some((entry.file_name().into_string().ok()?, is_dir))
        })
        .collect();
    names.sort();
    names
}

/// `path` in `dir`, which may be empty.
fn join(dir: &str, path: &str) -> String {
    match dir {
        "" => path.into(),
        dir => format!("{dir}/{path}"),
    }
}

/// Whether the directory `inner` is `outer` or in it, both from the root.
fn within(inner: &str, outer: &str) -> bool {
    let rest = inner.strip_prefix(outer);
    outer.is_empty() || rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The tables that run `apps`, to go at the end of `config`, empty when
/// there are none, and the address a test opens each app of them at.
pub fn tables<'a>(apps: &'a [App], config: &toml::Table) -> (String, Vec<(&'a App, String)>) {
    let mut opens = Vec::new();
    let mut taken = Taken::of(config);
    let mut out = String::new();
    let mut services = Vec::new();
    for app in apps {
        if let Runs::Service(service) = &app.runs {
            let name = taken.name(&app.name);
            let port = taken.port();
            opens.push((app, app.heading(&mut out, &name)));
            write_service(&mut out, &name, &app.dir, port, service);
            services.push(name);
        }
    }
    let world = config.get("world");
    let running = world.and_then(|world| world.get("slice")?.as_str());
    let slice = match (&services[..], running) {
        ([], _) => None,
        (_, Some(running)) => {
            out.push_str(&format!(
                "# [world] runs the slice {}. To have what is above in every test, add {} to it.\n\n",
                quoted(running),
                services.join(" and ")
            ));
            None
        }
        ([only], None) => Some(taken.slice(only)),
        _ => Some(taken.slice("app")),
    };
    if let Some(slice) = &slice {
        out.push_str(&format!(
            "[slices.{slice}]\nservices = {}\n\n",
            list(services.iter())
        ));
        match world {
            None => out.push_str(&format!(
                "# Every test runs with these services started. A request to any other address\n\
                 # fails the test, until this file says what answers it.\n[world]\nslice = {}\n\n",
                quoted(slice)
            )),
            Some(_) => out.push_str(&format!(
                "# To run every test against them, add this to [world]: slice = {}\n\n",
                quoted(slice)
            )),
        }
    }
    let calls = |app: &&App| matches!(&app.runs, Runs::Files(files) if !files.back_end.is_empty());
    let callers = apps.iter().filter(calls).count();
    let mut gated = world.is_some() || slice.is_some();
    for app in apps {
        let Runs::Files(files) = &app.runs else {
            continue;
        };
        let name = taken.fixture(&app.name);
        // A build and the back end it calls are one site, so where there is
        // one of each, the build is served on the service's address.
        let host = match &services[..] {
            [only] if !files.back_end.is_empty() && callers == 1 => only,
            _ => &name,
        };
        if !gated {
            out.push_str(
                "# A test reaches only what is named here. A request to any other address fails\n\
                 # it, until this file says what answers it.\n",
            );
            gated = true;
        }
        opens.push((app, app.heading(&mut out, host)));
        if host == &name && !files.back_end.is_empty() {
            out.push_str(&format!(
                "# It sends {} to a back end. Put the back end's service in the url below, or\n\
                 # say here what answers those requests.\n",
                files.back_end.join(" and ")
            ));
        }
        write_files(&mut out, &name, host, files);
    }
    while out.ends_with("\n\n") {
        out.pop();
    }
    (out, opens)
}

impl App {
    /// Gives the address it says tests open.
    fn heading(&self, out: &mut String, host: &str) -> String {
        let place = match self.dir.as_str() {
            "" => String::new(),
            dir => format!(", in {dir}"),
        };
        let base = match &self.runs {
            Runs::Files(files) => files.base.as_deref().unwrap_or("/"),
            Runs::Service(service) => service.base.as_deref().unwrap_or("/"),
            Runs::Unknown(_) => "/",
        };
        let address = format!("http://{host}{base}");
        out.push_str(&format!(
            "# {}{place}. Tests open {address}.\n",
            self.framework
        ));
        for note in &self.notes {
            out.push_str(&format!("# {}\n", note.replace("{name}", host)));
        }
        address
    }
}

fn write_service(out: &mut String, name: &str, dir: &str, port: i64, service: &Service) {
    out.push_str(&format!("[services.{name}]\n"));
    let port_said = port.to_string();
    let start = service
        .start
        .iter()
        .map(|word| word.replace(PORT, &port_said));
    out.push_str(&format!("start = {}\n", list(start)));
    if !dir.is_empty() {
        out.push_str(&format!("dir = {}\n", quoted(dir)));
    }
    out.push_str(&format!("runtime = {}\n", quoted(service.runtime)));
    out.push_str(&format!("port = {port}\n"));
    if let Some(ready) = service.ready {
        out.push_str(&format!("ready = {}\n", quoted(ready)));
    }
    if !service.env.is_empty() {
        out.push_str(&format!("env = {}\n", table(&service.env)));
    }
    if !service.workers.is_empty() {
        let workers: Vec<String> = service.workers.iter().map(|w| list(w.iter())).collect();
        out.push_str(&format!("workers = [{}]\n", workers.join(", ")));
    }
    let Some(database) = &service.database else {
        out.push('\n');
        return;
    };
    out.push_str(&format!("database = {}\n\n", quoted(name)));
    let engine = if database.sqlite {
        "sqlite"
    } else {
        "postgres"
    };
    out.push_str(&format!("[databases.{name}]\nengine = \"{engine}\"\n"));
    if let Some(variable) = &database.variable {
        out.push_str(&format!("variable = {}\n", quoted(variable)));
    }
    if let Some(url) = database.url {
        out.push_str(&format!("url = {}\n", quoted(url)));
    }
    if !database.also.is_empty() {
        out.push_str(&format!("also = {}\n", table(&database.also)));
    }
    out.push_str(&format!("\n[databases.{name}.migrate]\n"));
    out.push_str(&format!("command = {}\n", list(database.migrate.iter())));
    if !dir.is_empty() {
        out.push_str(&format!("dir = {}\n", quoted(dir)));
    }
    if !database.env.is_empty() {
        out.push_str(&format!("env = {}\n", table(&database.env)));
    }
    out.push_str(&format!("inputs = {}\n\n", list(database.inputs.iter())));
}

fn write_files(out: &mut String, name: &str, host: &str, files: &Files) {
    out.push_str(&format!("[world.fixtures.{name}]\n"));
    out.push_str(&format!(
        "match = {{ url = {} }}\n",
        quoted(&format!("http://{host}/*"))
    ));
    let mut response = format!("dir = {}", quoted(&files.dir));
    if let Some(base) = &files.base {
        response.push_str(&format!(", base = {}", quoted(base)));
    }
    if let Some(fallback) = files.fallback {
        response.push_str(&format!(", fallback = {}", quoted(fallback)));
        if !files.back_end.is_empty() {
            let except = files.back_end.iter().map(|path| format!("{path}/*"));
            response.push_str(&format!(", except = {}", list(except)));
        }
    }
    out.push_str(&format!("response = {{ {response} }}\n\n"));
}

fn quoted(text: &str) -> String {
    toml::Value::String(text.into()).to_string()
}

fn list<S: AsRef<str>>(items: impl Iterator<Item = S>) -> String {
    let items: Vec<String> = items.map(|item| quoted(item.as_ref())).collect();
    format!("[{}]", items.join(", "))
}

fn table<K: AsRef<str>, V: AsRef<str>>(pairs: &[(K, V)]) -> String {
    let pairs: Vec<String> = pairs
        .iter()
        .map(|(key, value)| format!("{} = {}", key.as_ref(), quoted(value.as_ref())))
        .collect();
    format!("{{ {} }}", pairs.join(", "))
}

/// The directories `spul.toml` names.
struct Named {
    services: BTreeSet<String>,
    files: BTreeSet<String>,
}

impl Named {
    fn of(config: &toml::Table) -> Named {
        let mut named = Named {
            services: BTreeSet::new(),
            files: BTreeSet::new(),
        };
        let dir = |table: &toml::Value| {
            let dir = table.get("dir").and_then(toml::Value::as_str);
            normal("", dir.unwrap_or(""))
        };
        named
            .services
            .extend(entries(config, "services").filter_map(|(_, service)| dir(service)));
        let migrates = entries(config, "databases").filter_map(|(_, base)| base.get("migrate"));
        named.services.extend(migrates.filter_map(dir));
        let worlds = config.get("world").into_iter().flat_map(|world| {
            let overrides = world.get("overrides").and_then(toml::Value::as_array);
            std::iter::once(world).chain(overrides.into_iter().flatten())
        });
        for world in worlds {
            let fixtures = world.get("fixtures").and_then(toml::Value::as_table);
            for (_, fixture) in fixtures.into_iter().flatten() {
                let response = fixture.get("response");
                if let Some(dir) = response.and_then(|r| r.get("dir")?.as_str()) {
                    named.files.extend(normal("", dir));
                }
            }
        }
        named
    }
}

fn entries<'t>(
    config: &'t toml::Table,
    key: &str,
) -> impl Iterator<Item = (&'t String, &'t toml::Value)> {
    let table = config.get(key).and_then(toml::Value::as_table);
    table.into_iter().flatten()
}

/// The names and ports in use.
struct Taken {
    /// Of services and databases, which share theirs here.
    names: BTreeSet<String>,
    slices: BTreeSet<String>,
    fixtures: BTreeSet<String>,
    ports: BTreeSet<i64>,
}

impl Taken {
    fn of(config: &toml::Table) -> Taken {
        let keys = |key| entries(config, key).map(|(name, _)| name.clone());
        let fixtures = config.get("world").and_then(|w| w.get("fixtures"));
        let fixtures = fixtures.and_then(toml::Value::as_table);
        Taken {
            // These name processes of Spul's own.
            names: ["browser", "spul", "test"]
                .map(String::from)
                .into_iter()
                .chain(keys("services"))
                .chain(keys("databases"))
                .collect(),
            slices: keys("slices").collect(),
            fixtures: fixtures
                .into_iter()
                .flatten()
                .map(|f| f.0.clone())
                .collect(),
            ports: entries(config, "services")
                .filter_map(|(_, service)| service.get("port")?.as_integer())
                .collect(),
        }
    }

    fn name(&mut self, name: &str) -> String {
        free(&mut self.names, name)
    }

    fn slice(&mut self, name: &str) -> String {
        self.slices.insert("test".into());
        free(&mut self.slices, name)
    }

    fn fixture(&mut self, name: &str) -> String {
        // It is a host too, which must not be a service's.
        let mut taken = &self.names | &self.fixtures;
        let name = free(&mut taken, name);
        self.fixtures.insert(name.clone());
        name
    }

    fn port(&mut self) -> i64 {
        let port = (FIRST_PORT..).find(|port| !self.ports.contains(port));
        let port = port.unwrap_or(FIRST_PORT);
        self.ports.insert(port);
        port
    }
}

/// `name`, with a number if it is taken. In a variable's name `-` and `_`
/// read the same, so two names that differ only there are one.
fn free(taken: &mut BTreeSet<String>, name: &str) -> String {
    let same = |a: &str, b: &str| a.replace('-', "_") == b.replace('-', "_");
    let mut chosen = name.to_string();
    let mut n = 2;
    while taken.iter().any(|t| same(t, &chosen)) {
        chosen = format!("{name}-{n}");
        n += 1;
    }
    taken.insert(chosen.clone());
    chosen
}

/// `text` as a name `spul.toml` takes: `@acme/Web_shop` is `web_shop`.
fn name(text: &str) -> String {
    let last = text.rsplit('/').next().unwrap_or(text);
    let mut name = String::new();
    for c in last.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() || c == '_' {
            name.push(c);
        } else if !name.ends_with('-') {
            name.push('-');
        }
    }
    let name = name.trim_matches(['-', '_']);
    match name.starts_with(|c: char| c.is_ascii_lowercase()) {
        true => name.into(),
        false => format!("app-{name}").trim_end_matches('-').into(),
    }
}

/// `path` as seen from `dir`, both from the root: without `.` and `..`.
/// `None` when it leads out of the repository.
fn normal(dir: &str, path: &str) -> Option<String> {
    if path.starts_with('/') || path.contains(':') {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in dir.split('/').chain(path.split(['/', '\\'])) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// A directory with a manifest.
struct Project {
    root: PathBuf,
    dir: String,
}

impl Project {
    fn at(&self, path: &str) -> PathBuf {
        self.root.join(&self.dir).join(path)
    }

    /// What a file holds; empty when it is not there or is no text.
    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.at(path)).unwrap_or_default()
    }

    fn has(&self, path: &str) -> bool {
        self.at(path).exists()
    }

    /// The first of `names` that is there.
    fn first(&self, names: &[&str]) -> Option<String> {
        let found = names.iter().find(|name| self.at(name).is_file());
        found.map(|name| name.to_string())
    }

    /// `path` in it, from the root.
    fn path(&self, path: &str) -> Option<String> {
        normal(&self.dir, path)
    }

    /// The directory of the nearest lockfile of a JavaScript package manager,
    /// from the root, and whether it is pnpm's.
    fn workspace(&self) -> Option<(String, bool)> {
        let lock = self.nearest(LOCKFILES)?;
        let (dir, file) = lock.rsplit_once('/').unwrap_or(("", &lock));
        Some((dir.into(), file == "pnpm-lock.yaml"))
    }

    /// Its last name, or the repository's.
    fn named(&self) -> String {
        let last = self.dir.rsplit('/').next().filter(|d| !d.is_empty());
        let root = self.root.file_name().and_then(|name| name.to_str());
        name(last.or(root).unwrap_or("app"))
    }

    /// The nearest of `names` in it or above it, from the root.
    fn nearest(&self, names: &[&str]) -> Option<String> {
        let mut dir = Some(self.dir.as_str());
        while let Some(at) = dir {
            for name in names {
                let path = normal(at, name)?;
                if self.root.join(&path).is_file() {
                    return Some(path);
                }
            }
            dir = match at.rsplit_once('/') {
                Some((above, _)) => Some(above),
                None if at.is_empty() => None,
                None => Some(""),
            };
        }
        None
    }

    /// The variables an example of its environment asks for, less those Spul
    /// sets, as a note.
    fn asks_for(&self) -> Option<String> {
        const SET: &[&str] = &["DATABASE_URL", "REDIS_URL", "PORT", "NODE_ENV", "RAILS_ENV"];
        let examples = [".env.example", ".env.sample", ".env.template"];
        let example = self.nearest(&examples)?;
        let text = fs::read_to_string(self.root.join(&example)).unwrap_or_default();
        let names: BTreeSet<&str> = text
            .lines()
            .filter_map(|line| {
                let line = line.trim();
                let (name, _) = line
                    .strip_prefix("export ")
                    .unwrap_or(line)
                    .split_once('=')?;
                let name = name.trim();
                let good = |c: char| c.is_ascii_alphanumeric() || c == '_';
                (!name.is_empty() && name.chars().all(good)).then_some(name)
            })
            .filter(|name| !SET.contains(name))
            .collect();
        if names.is_empty() {
            return None;
        }
        let names: Vec<&str> = names.into_iter().collect();
        Some(format!("{example} asks for {}.", names.join(", ")))
    }

    fn service_asks_for(&self) -> Option<String> {
        Some(format!(
            "{} Give those it cannot start or migrate without in env, there and in migrate, with values for tests alone.",
            self.asks_for()?
        ))
    }

    fn build_asks_for(&self) -> Option<String> {
        Some(format!(
            "{} What its build reads is written into its files, so set those for spul build.",
            self.asks_for()?
        ))
    }
}

/// The note for an app with a Postgres driver and no command found that
/// builds its tables.
const NO_MIGRATE: &str = "It uses Postgres, and nothing found says how its tables are made. Declare it in [databases] with the command that makes them.";

/// Whether the code in `dir` has `text`, in a file whose name ends in one of
/// `kinds`. Its tests, and what is deep in it, are not looked in.
fn code_has(dir: &Path, kinds: &[&str], text: &str, depth: usize) -> bool {
    names(dir).into_iter().any(|(name, is_dir)| {
        let path = dir.join(&name);
        if is_dir {
            let app = !name.starts_with('.') && !NO_APPS.contains(&name.as_str());
            return app && depth > 0 && code_has(&path, kinds, text, depth - 1);
        }
        let code = kinds.iter().any(|kind| name.ends_with(kind));
        code && fs::read_to_string(path).is_ok_and(|code| code.contains(text))
    })
}

/// The note for an app that has SQLite, and reads its file's path in a form
/// that nothing found says.
const OWN_FILE: &str = "It uses SQLite. For a file of its own in each test, have it read the file's path from a variable, and declare it in [databases] with engine = \"sqlite\" and the url in the form that it reads, such as \"{path}\", \"file:{path}\" or \"sqlite+aiosqlite:///{path}\".";

// JavaScript.

/// What is read of a `package.json`.
struct Package {
    json: Value,
}

impl Package {
    /// Whether it needs `name` to run.
    fn needs(&self, name: &str) -> bool {
        self.json["dependencies"].get(name).is_some()
    }

    fn has(&self, name: &str) -> bool {
        self.needs(name) || self.json["devDependencies"].get(name).is_some()
    }

    /// The first of these scripts that starts one Node.js program and does
    /// nothing else, as a command that needs no shell. A `.env` file it
    /// reads is left out: it holds what a person's own machine uses.
    fn node(&self, scripts: &[&str]) -> Option<Vec<String>> {
        scripts.iter().find_map(|name| {
            let script = self.json["scripts"][name].as_str()?;
            if script.contains(['&', '|', ';', '<', '>', '$', '"', '\'', '`', '*', '%', '\\']) {
                return None;
            }
            // That one Spul sets.
            let mut words = script
                .split_whitespace()
                .skip_while(|word| *word == "cross-env" || word.starts_with("NODE_ENV="));
            if words.next() != Some("node") {
                return None;
            }
            let mut command = vec!["node".to_string()];
            while let Some(word) = words.next() {
                match word {
                    // It would start again on each change.
                    "--watch" => return None,
                    "--env-file" | "--env-file-if-exists" => {
                        words.next();
                    }
                    word if word.starts_with("--env-file") => {}
                    word => command.push(word.into()),
                }
            }
            (command.len() > 1).then_some(command)
        })
    }
}

fn javascript(project: &Project) -> Vec<App> {
    let Ok(json) = serde_json::from_str(&project.read("package.json")) else {
        return Vec::new();
    };
    let package = Package { json };
    if package.needs("@angular/core") {
        return angular(project);
    }
    let named = package.json["name"].as_str().map_or(project.named(), name);
    let mut notes = Vec::new();
    let found = if package.needs("next") {
        next(project, &package, &mut notes).map(|runs| ("Next.js", runs))
    } else if package.has("nuxt") {
        nuxt(project, &package, &mut notes).map(|runs| ("Nuxt", runs))
    } else if package.needs("@nestjs/core") {
        let start = package.node(&["start:prod", "start"]);
        let start = start.unwrap_or_else(|| vec!["node".into(), "dist/main.js".into()]);
        Some(("NestJS", node_service(project, &package, start, &mut notes)))
    } else {
        let start = package.node(&["start:prod", "start"]);
        let page = vite(project, &package, &mut notes);
        match (package.needs("express"), start, page) {
            // Such a server serves the page's build itself.
            (true, Some(start), _) => {
                notes.clear();
                Some((
                    "Express",
                    node_service(project, &package, start, &mut notes),
                ))
            }
            (_, _, Some(page)) => Some(page),
            (true, None, None) => Some(("Express", Runs::Unknown(NO_START))),
            (false, _, None) => None,
        }
    };
    let app = found.map(|(framework, runs)| App {
        framework,
        dir: project.dir.clone(),
        name: named,
        runs,
        notes,
    });
    app.into_iter().collect()
}

fn next(project: &Project, package: &Package, notes: &mut Vec<String>) -> Option<Runs> {
    let config = project.config("next.config");
    let pages = ["app", "pages", "src/app", "src/pages"];
    if config.is_none() && !pages.iter().any(|dir| project.has(dir)) {
        // A library for Next.js.
        return None;
    }
    let config = Config::new(
        &config.unwrap_or_default(),
        &["output", "distDir", "basePath"],
    );
    let output = config.string("output", notes);
    let base = config
        .string("basePath", notes)
        .filter(|base| !base.is_empty());
    if output.as_deref() == Some("export") {
        if !config.text.contains("trailingSlash: true") {
            notes.push(
                "Its pages are files such as about.html. For /about to find one, set trailingSlash: true in its configuration.".into(),
            );
        }
        notes.extend(project.build_asks_for());
        let dir = config.string("distDir", notes).unwrap_or("out".into());
        return Some(match project.path(&dir) {
            Some(dir) => Runs::Files(Files {
                dir,
                base: base.map(|base| format!("{base}/")),
                fallback: None,
                back_end: Vec::new(),
            }),
            None => Runs::Unknown(OUTSIDE),
        });
    }
    let own = package.json["scripts"]["start"].as_str();
    let start = if let Some(own) = package.node(&["start:prod", "start"]) {
        own
    } else if output.as_deref() == Some("standalone") {
        notes.push(
            "Its standalone server has no static files until the build copies public and .next/static beside it.".into(),
        );
        // Where a workspace is, Next.js keeps the way there.
        let above = project.workspace().map_or(String::new(), |(dir, _)| dir);
        let below = project.dir[above.len()..].trim_start_matches('/');
        let below = match below {
            "" => String::new(),
            below => format!("{below}/"),
        };
        vec!["node".into(), format!(".next/standalone/{below}server.js")]
    } else {
        if own.is_some_and(|own| !own.contains("next start")) {
            notes.push(
                "Its start script does something else. If it has a server of its own, start that."
                    .into(),
            );
        }
        let next = project.installed("next/dist/bin/next");
        vec!["node".into(), next, "start".into()]
    };
    Some(match node_service(project, package, start, notes) {
        Runs::Service(service) => Runs::Service(Service { base, ..service }),
        runs => runs,
    })
}

fn nuxt(project: &Project, package: &Package, notes: &mut Vec<String>) -> Option<Runs> {
    // A module for Nuxt has it to develop with, and no configuration.
    project.config("nuxt.config")?;
    let build = package.json["scripts"]["build"]
        .as_str()
        .unwrap_or_default();
    if build.contains("nuxt generate") || build.contains("nuxi generate") {
        notes.extend(project.build_asks_for());
        return Some(Runs::Files(Files {
            dir: project.path(".output/public")?,
            base: None,
            fallback: Some("200.html"),
            back_end: Vec::new(),
        }));
    }
    let start = vec!["node".into(), ".output/server/index.mjs".into()];
    Some(node_service(project, package, start, notes))
}

const OUTSIDE: &str = "its build goes outside the repository";

/// The page Vite builds. One of its own tells an app from a library.
fn vite(
    project: &Project,
    package: &Package,
    notes: &mut Vec<String>,
) -> Option<(&'static str, Runs)> {
    // These have servers of their own.
    let served = [
        "@sveltejs/kit",
        "@react-router/dev",
        "astro",
        "@remix-run/dev",
    ];
    if !package.has("vite") || served.iter().any(|name| package.has(name)) {
        return None;
    }
    let (_, framework) = [
        ("react", "React with Vite"),
        ("vue", "Vue with Vite"),
        ("svelte", "Svelte with Vite"),
    ]
    .into_iter()
    .find(|(name, _)| package.has(name))?;
    let text = project.config("vite.config").unwrap_or_default();
    let keys = [
        "root", "base", "plugins", "build", "server", "resolve", "preview", "test", "css",
    ];
    let config = Config::new(&text, &keys);
    let root = config.string("root", notes).unwrap_or_default();
    let build = config.block("build");
    if !project.has(format!("{root}/index.html").trim_start_matches('/')) || build.has("lib") {
        return None;
    }
    let base = config.string("base", notes).filter(|base| {
        let served = base.starts_with('/') && base.len() > 1;
        if !served && !["", ".", "./", "/"].contains(&base.as_str()) {
            notes.push(format!(
                "Its build asks for its files at {base}, which needs a fixture of its own."
            ));
        }
        served
    });
    let out = build.string("outDir", notes).unwrap_or("dist".into());
    let back_end = ["server", "preview"]
        .iter()
        .map(|side| config.block(side))
        .find(|side| side.has("proxy"))
        .map_or(Vec::new(), |side| {
            back_end(&side.block("proxy").text, notes)
        });
    notes.extend(project.build_asks_for());
    let Some(dir) = project.path(&join(&root, &out)) else {
        return Some((framework, Runs::Unknown(OUTSIDE)));
    };
    let files = Files {
        dir,
        base: base.map(|base| format!("{}/", base.trim_end_matches('/'))),
        fallback: Some("index.html"),
        back_end,
    };
    Some((framework, Runs::Files(files)))
}

/// The paths that `proxy`, a development server's setting, sends to a back
/// end.
fn back_end(proxy: &str, notes: &mut Vec<String>) -> Vec<String> {
    let found = paths(proxy);
    if found.is_empty() {
        notes.push(
            "Its development server sends requests to a back end, by a setting Spul cannot read. Name their paths in except.".into(),
        );
    } else if proxy.to_lowercase().contains("rewrite") {
        notes.push(
            "Its development server changes the paths it sends to the back end. Here the back end gets them as they are.".into(),
        );
    }
    found
}

impl Project {
    /// What the configuration file `stem.*` holds, without its comments.
    fn config(&self, stem: &str) -> Option<String> {
        let names = ["ts", "js", "mjs", "mts", "cjs", "cts"].map(|e| format!("{stem}.{e}"));
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        Some(uncommented(&self.read(&self.first(&names)?), "//"))
    }

    /// `path` in the `node_modules` it is installed in, from its directory.
    /// Before it is installed, that is where the package manager would: npm
    /// and Yarn at the root of a workspace, pnpm in each package.
    fn installed(&self, path: &str) -> String {
        let depth = |dir: &str| dir.split('/').filter(|part| !part.is_empty()).count();
        let own = depth(&self.dir);
        let at = |up: usize| format!("{}node_modules/{path}", "../".repeat(up));
        let there = (0..=own).map(at).find(|path| self.has(path));
        there.unwrap_or_else(|| match self.workspace() {
            Some((dir, false)) => at(own - depth(&dir)),
            _ => at(0),
        })
    }
}

fn node_service(
    project: &Project,
    package: &Package,
    start: Vec<String>,
    notes: &mut Vec<String>,
) -> Runs {
    let drivers = ["pg", "postgres", "@neondatabase/serverless"];
    let mut postgres = drivers.iter().any(|name| package.needs(name));
    let drivers = ["better-sqlite3", "@libsql/client", "sqlite3"];
    let mut sqlite = drivers.iter().any(|name| package.needs(name));
    if package.needs("@prisma/client") {
        // Prisma speaks to other databases too, and its schema says to which.
        let schema: String = ["prisma", "prisma/schema"]
            .iter()
            .flat_map(|dir| {
                names(&project.at(dir))
                    .into_iter()
                    .map(move |(n, _)| format!("{dir}/{n}"))
            })
            .filter(|path| path.ends_with(".prisma"))
            .map(|path| project.read(&path))
            .collect();
        postgres |= schema.contains("\"postgresql\"");
        sqlite |= schema.contains("\"sqlite\"");
        if schema.is_empty() && !postgres {
            notes.push("It uses Prisma, whose schema is not in its directory. If its database is Postgres, declare it in [databases] with the command that migrates it.".into());
        }
    }
    let mut database = None;
    if postgres {
        database = node_migrate(project, package, notes);
        if database.is_none() {
            notes.push(NO_MIGRATE.into());
        }
    } else if sqlite
        || code_has(
            &project.at(""),
            &[".js", ".mjs", ".cjs", ".ts"],
            "node:sqlite",
            3,
        )
    {
        notes.push(OWN_FILE.into());
    }
    notes.extend(project.service_asks_for());
    Runs::Service(Service {
        runtime: "node",
        start,
        ready: None,
        env: vec![("NODE_ENV", "production")],
        workers: package
            .node(&["worker", "start:worker"])
            .into_iter()
            .collect(),
        database,
        base: None,
    })
}

/// The command that builds its database: the project's own script, or its
/// ORM's.
fn node_migrate(project: &Project, package: &Package, notes: &mut Vec<String>) -> Option<Database> {
    let mut inputs = BTreeSet::new();
    let own = package.node(&["db:migrate", "migrate", "migrate:deploy"]);
    // A script of the project's own, and not a tool's.
    let own = own.and_then(|own| {
        let script = own
            .iter()
            .skip(1)
            .find(|word| project.at(word).is_file())?
            .clone();
        Some((own, script))
    });
    let drizzle = ["ts", "js", "mjs"]
        .iter()
        .map(|ext| format!("drizzle.config.{ext}"))
        .find(|file| project.has(file));
    // Where drizzle-kit writes its migrations.
    let written = project.config("drizzle.config").and_then(|config| {
        let out = Config::new(&config, &["out"]).string("out", &mut Vec::new());
        let out = project.path(&out.unwrap_or("drizzle".into()))?;
        project.root.join(&out).is_dir().then_some(out)
    });
    let migrate = if let Some((own, script)) = own {
        let dir = script.rsplit_once('/').map(|(dir, _)| dir);
        inputs.extend(
            project
                .path(dir.unwrap_or(&script))
                .filter(|dir| !dir.is_empty()),
        );
        let usual = [
            "migrations",
            "db/migrations",
            "prisma/migrations",
            "src/migrations",
        ];
        for dir in usual.iter().filter(|dir| project.has(dir)) {
            inputs.extend(project.path(dir));
        }
        notes.push("The inputs of its migrate must name every file that decides what the database holds, or an old one stays in use.".into());
        own
    } else if package.has("prisma") && project.has("prisma/migrations") {
        inputs.insert(project.path("prisma")?);
        let prisma = project.installed("prisma/build/index.js");
        vec!["node".into(), prisma, "migrate".into(), "deploy".into()]
    } else if let (true, Some(config), Some(_)) = (package.has("drizzle-kit"), &drizzle, &written) {
        inputs.insert(project.path(config)?);
        let kit = project.installed("drizzle-kit/bin.cjs");
        vec!["node".into(), kit, "migrate".into()]
    } else {
        return None;
    };
    inputs.extend(written);
    inputs.extend(project.nearest(LOCKFILES));
    // What is in another is there already.
    let all = inputs.clone();
    inputs.retain(|one| !all.iter().any(|other| other != one && within(one, other)));
    Some(Database {
        migrate,
        inputs,
        ..Database::default()
    })
}

/// The applications of an Angular workspace.
fn angular(project: &Project) -> Vec<App> {
    let app = |name: String, runs, notes| App {
        framework: "Angular",
        dir: project.dir.clone(),
        name,
        runs,
        notes,
    };
    let workspace: Value = serde_json::from_str(&project.read("angular.json")).unwrap_or_default();
    let Some(projects) = workspace["projects"].as_object() else {
        // One of Nx, whose projects say elsewhere how they are built.
        let nx = project.has("nx.json").then(|| {
            let why = "Spul reads angular.json, which this workspace does not have";
            app(project.named(), Runs::Unknown(why), Vec::new())
        });
        return nx.into_iter().collect();
    };
    let apps = projects
        .iter()
        .filter(|(_, about)| about["projectType"] == "application");
    apps.map(|(title, about)| {
        let targets = match &about["architect"] {
            Value::Null => &about["targets"],
            targets => targets,
        };
        let options = &targets["build"]["options"];
        let mut notes = Vec::new();
        if !options["ssr"].is_null() && options["ssr"] != false {
            notes.push(
                "Its server renders pages too. Here its build is served as files alone.".into(),
            );
        }
        let output = &options["outputPath"];
        let base = output.as_str().or(output["base"].as_str());
        let base = base.map_or_else(|| format!("dist/{title}"), String::from);
        // The application builder puts the browser's files in a directory of
        // their own, unless it is told otherwise. Those before it do not.
        let builder = targets["build"]["builder"].as_str().unwrap_or_default();
        let browser = match builder.rsplit(':').next() {
            Some("browser" | "browser-esbuild") => "",
            _ => output["browser"].as_str().unwrap_or("browser"),
        };
        let serve = &targets["serve"];
        let configured = serve["configurations"].as_object();
        let proxy = std::iter::once(&serve["options"])
            .chain(configured.into_iter().flat_map(|c| c.values()))
            .find_map(|options| options["proxyConfig"].as_str());
        let back_end = proxy.map_or(Vec::new(), |file| {
            back_end(&uncommented(&project.read(file), "//"), &mut notes)
        });
        notes.extend(project.build_asks_for());
        let runs = match project.path(&format!("{base}/{browser}")) {
            Some(dir) => Runs::Files(Files {
                dir,
                base: None,
                fallback: Some("index.html"),
                back_end,
            }),
            None => Runs::Unknown(OUTSIDE),
        };
        app(name(title), runs, notes)
    })
    .collect()
}

/// `text` without its comments that have lines of their own, and those
/// between `/*` and `*/` that start one.
pub fn uncommented(text: &str, mark: &str) -> String {
    let mut inside = false;
    let lines = text.lines().filter(|line| {
        let line = line.trim();
        let starts = mark == "//" && line.starts_with("/*");
        let comment = inside || starts || line.starts_with(mark);
        inside = (inside || starts) && !line.ends_with("*/");
        !comment
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// An object in a configuration written as JavaScript, read without running
/// it: only what is written out as a string is known.
struct Config {
    text: String,
    /// How many braces its own keys are in.
    depth: usize,
}

impl Config {
    /// One that has some of `keys` at its top: whatever wraps it, they are
    /// in the fewest braces.
    fn new(text: &str, keys: &[&str]) -> Config {
        let depths = keys.iter().filter_map(|key| {
            let found = places(text, key).into_iter().map(|(depth, _)| depth);
            found.min()
        });
        Config {
            depth: depths.min().unwrap_or(0),
            text: text.into(),
        }
    }

    /// What follows `key` in it: what it is set to, with its `:`, or the
    /// `,` or `}` after a key that is a variable's name too.
    fn after(&self, key: &str) -> Option<&str> {
        let mut found = places(&self.text, key).into_iter();
        let (_, at) = found.find(|(depth, _)| *depth == self.depth)?;
        Some(&self.text[at..])
    }

    fn has(&self, key: &str) -> bool {
        self.after(key).is_some()
    }

    /// The string `key` is set to. One that is set to anything else is a
    /// note.
    fn string(&self, key: &str, notes: &mut Vec<String>) -> Option<String> {
        let rest = self.after(key)?;
        let value = rest
            .strip_prefix(':')
            .map(str::trim_start)
            .and_then(|rest| {
                let quote = rest
                    .chars()
                    .next()
                    .filter(|c| ['"', '\'', '`'].contains(c))?;
                let (value, then) = rest[1..].split_once(quote)?;
                let whole = then.trim_start().starts_with([',', '}']);
                (whole && !value.contains("${")).then(|| value.to_string())
            });
        if value.is_none() {
            notes.push(format!("Its configuration works out {key}, which Spul does not. Check what is below against it."));
        }
        value
    }

    /// The object `key` is set to; empty where it is not written out.
    fn block(&self, key: &str) -> Config {
        let rest = self.after(key).and_then(|rest| rest.strip_prefix(':'));
        let text = rest.map_or("", |rest| block(rest.trim_start()));
        Config {
            text: text.into(),
            depth: 1,
        }
    }
}

/// Where `key` is a key in `text`: how many braces it is in, and where what
/// follows it starts.
fn places(text: &str, key: &str) -> Vec<(usize, usize)> {
    let word = |c: char| c.is_alphanumeric() || ['_', '$', '.', '-', '/'].contains(&c);
    let mut found = Vec::new();
    let mut depth = 0;
    for (at, c) in text.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => depth = usize::max(depth, 1) - 1,
            _ => {}
        }
        if !text[at..].starts_with(key) || text[..at].ends_with(word) {
            continue;
        }
        let rest = &text[at + key.len()..];
        let rest = rest.strip_prefix(['"', '\'']).unwrap_or(rest).trim_start();
        let before = text[..at].trim_end_matches(['"', '\'']).trim_end();
        let shorthand = rest.starts_with([',', '}']) && before.ends_with(['{', ',']);
        if depth > 0 && (rest.starts_with(':') || shorthand) {
            found.push((depth, text.len() - rest.len()));
        }
    }
    found
}

/// The braces `text` starts with and what is in them; nothing if it starts
/// with anything else.
fn block(text: &str) -> &str {
    let mut depth = 0;
    for (at, c) in text.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return if at == 0 { "" } else { &text[..=at] };
        }
    }
    text
}

/// The paths a proxy's setting is for: its keys (`'/api': ...`) and what is
/// listed as a `context`.
fn paths(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for quote in ['"', '\''] {
        let parts: Vec<&str> = text.split(quote).collect();
        let mut listed = false;
        for pair in parts.windows(2) {
            let [path, then] = pair else { continue };
            // `context` is quoted in JSON, and before the quote elsewhere.
            listed = (listed && !path.contains(']'))
                || *path == "context"
                || path.trim_end().ends_with("context: [");
            let path = path.trim_end_matches(['*', '/']);
            let good = |c: char| c.is_ascii_alphanumeric() || "/-_.".contains(c);
            let is_path = path.starts_with('/') && path.len() > 1 && path.chars().all(good);
            let is_key = then.trim_start().starts_with(':');
            if is_path && (is_key || listed) && !found.iter().any(|f| f == path) {
                found.push(path.into());
            }
        }
    }
    found
}

// Python.

fn python(project: &Project) -> Vec<App> {
    let table: toml::Table = toml::from_str(&project.read("pyproject.toml")).unwrap_or_default();
    let listed = requirements(&table, &project.read("requirements.txt"));
    let needs = |name: &str| listed.iter().any(|(n, _)| n == name);
    let of = |table: Option<&toml::Value>| Some(name(table?.get("name")?.as_str()?));
    let own = table.get("project");
    let poetry = table.get("tool").and_then(|tool| tool.get("poetry"));
    let named = of(own).or(of(poetry)).unwrap_or_else(|| project.named());
    let mut notes = Vec::new();
    let found = if let (true, Some(manage)) = (needs("django"), project.manage()) {
        Some(("Django", django(project, &manage, &needs, &mut notes)))
    } else if needs("fastapi") {
        Some(("FastAPI", fastapi(project, &table, &listed, &mut notes)))
    } else if needs("flask") {
        Some(("Flask", None))
    } else {
        None
    };
    let Some((framework, service)) = found else {
        return Vec::new();
    };
    let jobs = ["celery", "procrastinate", "dramatiq", "rq", "huey", "arq"];
    if let Some(jobs) = jobs.iter().find(|name| needs(name)) {
        notes.push(format!(
            "Its {jobs} jobs run in a process of their own. Give the command that starts it in workers."
        ));
    }
    notes.extend(project.service_asks_for());
    vec![App {
        framework,
        dir: project.dir.clone(),
        name: named,
        runs: match service {
            // Nothing would make its .venv.
            _ if own.is_none() => Runs::Unknown(NO_PROJECT),
            None => Runs::Unknown(NO_START),
            Some(service) => Runs::Service(service),
        },
        notes,
    }]
}

impl Project {
    /// The directory of Django's `manage.py`: the project's own, or one just
    /// below that is no project itself.
    fn manage(&self) -> Option<String> {
        if self.has("manage.py") {
            return Some(String::new());
        }
        let below = names(&self.at(""))
            .into_iter()
            .filter(|(_, is_dir)| *is_dir);
        let mut below = below.map(|(name, _)| name).filter(|dir| {
            !dir.starts_with('.')
                && self.has(&format!("{dir}/manage.py"))
                && !self.has(&format!("{dir}/pyproject.toml"))
        });
        below.next()
    }

    /// The files its Python is installed by.
    fn python_inputs(&self) -> BTreeSet<String> {
        let lock = self.nearest(&["uv.lock", "poetry.lock"]);
        lock.or(self.path("pyproject.toml")).into_iter().collect()
    }
}

fn run(words: &[&str]) -> Vec<String> {
    let words = std::iter::once(&PYTHON).chain(words);
    words.map(|word| word.to_string()).collect()
}

fn postgres(needs: &dyn Fn(&str) -> bool) -> bool {
    ["psycopg", "psycopg2", "psycopg2-binary", "asyncpg"]
        .iter()
        .any(|name| needs(name))
}

fn mysql(needs: &dyn Fn(&str) -> bool) -> bool {
    [
        "mysqlclient",
        "pymysql",
        "aiomysql",
        "asyncmy",
        "mysql-connector-python",
    ]
    .iter()
    .any(|name| needs(name))
}

/// The variable that Django's settings read their database's URL from, by
/// django-environ, dj-database-url or themselves.
fn url_variable(settings: &str) -> Option<String> {
    // The first text in quotes, if nothing but spaces is before it.
    let text = |after: &str| {
        let after = after.trim_start();
        let quote = after.chars().next().filter(|c| "\"'".contains(*c))?;
        Some(after[1..].split_once(quote)?.0.to_string())
    };
    let usual = || "DATABASE_URL".to_string();
    for call in ["env.db(", "env.db_url("] {
        if let Some((_, after)) = settings.split_once(call) {
            return Some(text(after).unwrap_or_else(usual));
        }
    }
    if let Some((_, after)) = settings.split_once("dj_database_url.config(") {
        let named = after.split(')').next()?.split_once("env=");
        return Some(
            named
                .and_then(|(_, after)| text(after))
                .unwrap_or_else(usual),
        );
    }
    settings.contains("DATABASE_URL").then(usual)
}

fn django(
    project: &Project,
    dir: &str,
    needs: &dyn Fn(&str) -> bool,
    notes: &mut Vec<String>,
) -> Option<Service> {
    let inside = |path: &str| join(dir, path);
    let script = inside("manage.py");
    // `config.settings` in manage.py: the package that also has wsgi.py.
    let text = project.read(&script);
    let settings = text
        .split(['"', '\''])
        .skip_while(|part| *part != "DJANGO_SETTINGS_MODULE")
        .nth(2)?;
    let package = settings.split('.').next()?;
    let at = |option: &str| match dir {
        "" => Vec::new(),
        dir => vec![option.to_string(), dir.to_string()],
    };
    let start = if needs("gunicorn") {
        notes.push("gunicorn does not run on Windows.".into());
        [
            run(&["-m", "gunicorn"]),
            at("--chdir"),
            vec![format!("{package}.wsgi")],
        ]
        .concat()
    } else if needs("uvicorn") {
        let app = format!("{package}.asgi:application");
        [
            run(&["-m", "uvicorn", &app, "--port", PORT]),
            at("--app-dir"),
        ]
        .concat()
    } else {
        run(&[&script, "runserver", "--noreload", PORT])
    };
    notes.push(
        "With DEBUG off, its ALLOWED_HOSTS must hold {name} and localhost, and it must not send http to https.".into(),
    );
    let mut service = Service {
        runtime: "python",
        start,
        ..Service::default()
    };
    if needs("django-tasks-db") {
        service.workers.push(run(&[&script, "db_worker"]));
    }
    // The settings are a module or a package of them.
    let path = inside(&settings.replace('.', "/"));
    let module = [format!("{path}.py"), path];
    // Settings for each place are in a package, and have most from another
    // module in it.
    let split = (settings.split('.').count() > 2)
        .then(|| module[1].rsplit_once('/'))
        .flatten()
        .map(|(package, _)| package.to_string());
    let package = split.clone().unwrap_or(module[1].clone());
    let mut read = vec![module[0].clone()];
    let beside = names(&project.at(&package)).into_iter();
    read.extend(beside.filter_map(|(name, _)| {
        let path = join(&package, &name);
        (name.ends_with(".py") && path != module[0]).then_some(path)
    }));
    let text: String = read.iter().map(|path| project.read(path) + "\n").collect();
    let text = uncommented(&text, "#");
    let lines = text
        .lines()
        .map(|line| line.split(" #").next().unwrap_or(line));
    let text = lines.collect::<Vec<_>>().join("\n");
    let sqlite = !postgres(needs) && !mysql(needs) && text.contains("sqlite");
    let variable = url_variable(&text).filter(|_| sqlite);
    let module = split.map_or(module, |split| [split, String::new()]);
    if postgres(needs) || variable.is_some() {
        let mut inputs = project.python_inputs();
        inputs.extend(
            module
                .iter()
                .find(|path| !path.is_empty() && project.has(path))
                .and_then(|path| project.path(path)),
        );
        let mut found = Vec::new();
        migrations(&project.at(dir), dir, &mut found);
        inputs.extend(found.iter().filter_map(|path| project.path(path)));
        service.database = Some(Database {
            sqlite,
            variable: variable.filter(|name| name != "DATABASE_URL"),
            migrate: run(&[&script, "migrate"]),
            inputs,
            ..Database::default()
        });
    } else if sqlite {
        notes.push(
            "It keeps its data in one SQLite file for all tests. For one in each, have its settings read the path from a variable, such as \"NAME\": os.environ.get(\"DATABASE_FILE\", BASE_DIR / \"db.sqlite3\"), and declare it in [databases] as the Django guide of Spul says.".into(),
        );
    }
    Some(service)
}

/// Adds the directories named `migrations` in `at`, which is `dir`.
fn migrations(at: &Path, dir: &str, found: &mut Vec<String>) {
    for (name, is_dir) in names(at) {
        if !is_dir || name.starts_with('.') || NO_APPS.contains(&name.as_str()) {
            continue;
        }
        let path = join(dir, &name);
        if name == "migrations" {
            found.push(path);
        } else {
            migrations(&at.join(&name), &path, found);
        }
    }
}

fn fastapi(
    project: &Project,
    table: &toml::Table,
    listed: &[(String, String)],
    notes: &mut Vec<String>,
) -> Option<Service> {
    let needs = |name: &str| listed.iter().any(|(n, _)| n == name);
    // `fastapi[standard]` brings the command, which looks for the first
    // ones itself.
    let standard =
        |(name, asked): &(String, String)| name == "fastapi" && asked.contains("standard");
    let cli = needs("fastapi-cli") || listed.iter().any(standard);
    let looked_for = [
        "main.py",
        "app.py",
        "api.py",
        "app/main.py",
        "app/app.py",
        "app/api.py",
    ];
    let tool = |name: &str| table.get("tool").and_then(|tool| tool.get(name));
    let main = project
        .first(&looked_for)
        .or(project.first(&["src/main.py"]));
    let start = if cli && (tool("fastapi").is_some() || project.first(&looked_for).is_some()) {
        run(&["-m", "fastapi", "run"])
    } else if cli {
        run(&["-m", "fastapi", "run", &main?])
    } else if needs("uvicorn") {
        let module = main?.trim_end_matches(".py").replace('/', ".");
        run(&["-m", "uvicorn", &format!("{module}:app"), "--port", PORT])
    } else {
        return None;
    };
    let mut service = Service {
        runtime: "python",
        start,
        ..Service::default()
    };
    if !postgres(&needs) {
        if needs("aiosqlite")
            || !mysql(&needs) && code_has(&project.at(""), &[".py"], "sqlite://", 3)
        {
            notes.push(OWN_FILE.into());
        }
        return Some(service);
    }
    let text = project.read("alembic.ini");
    let ini = text.lines().find_map(|line| {
        let value = line
            .strip_prefix("script_location")?
            .trim_start()
            .strip_prefix('=')?;
        Some(value.trim())
    });
    let own = tool("alembic").and_then(|alembic| alembic.get("script_location")?.as_str());
    let scripts = ini.or(own);
    if let (true, Some(scripts)) = (needs("alembic"), scripts) {
        let mut inputs = project.python_inputs();
        inputs.extend(project.path("alembic.ini").filter(|_| ini.is_some()));
        let scripts = scripts
            .trim_start_matches("%(here)s")
            .trim_start_matches('/');
        if project.has(scripts) {
            inputs.extend(project.path(scripts));
        } else {
            notes.push(format!("Its migrations are said to be in {scripts}, which is not here. Add where they are to inputs."));
        }
        service.database = Some(Database {
            migrate: run(&["-m", "alembic", "upgrade", "heads"]),
            inputs,
            ..Database::default()
        });
    } else {
        notes.push(NO_MIGRATE.into());
    }
    Some(service)
}

/// Stands for the service's port in a command that has to name it.
const PORT: &str = "{port}";

/// The packages a project needs to run, by their normal names, and what is
/// asked of each.
fn requirements(table: &toml::Table, file: &str) -> Vec<(String, String)> {
    let normal = |name: &str| name.trim().to_ascii_lowercase().replace(['_', '.'], "-");
    let mut found = Vec::new();
    let listed = table
        .get("project")
        .and_then(|p| p.get("dependencies")?.as_array());
    let listed = listed.into_iter().flatten().filter_map(toml::Value::as_str);
    for line in listed.chain(file.lines()) {
        let good = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
        let end = line.find(|c| !good(c)).unwrap_or(line.len());
        found.push((normal(&line[..end]), line[end..].to_string()));
    }
    let poetry = table.get("tool").and_then(|t| t.get("poetry"));
    let poetry = poetry.and_then(|p| p.get("dependencies")?.as_table());
    for (name, asked) in poetry.into_iter().flatten() {
        found.push((normal(name), asked.to_string()));
    }
    found
}

// Ruby.

fn rails(project: &Project) -> Option<App> {
    let gemfile = uncommented(&project.read("Gemfile"), "#");
    let gem = |name: &str| {
        ['"', '\''].iter().any(|q| {
            let named = format!("gem {q}{name}{q}");
            gemfile
                .lines()
                .any(|line| line.trim_start().starts_with(&named))
        })
    };
    // An engine has the gem and no server of its own.
    if !gem("rails") || !project.has("bin/rails") || !project.has("config") {
        return None;
    }
    let run = |words: [&str; 3]| words.map(String::from).to_vec();
    let env = vec![("RAILS_ENV", "production"), ("SECRET_KEY_BASE_DUMMY", "1")];
    let mut notes = Vec::new();
    let production = uncommented(&project.read("config/environments/production.rb"), "#");
    if production.contains("config.force_ssl = true") {
        notes.push(
            "config.force_ssl sends every page to https, which nothing serves here. Read it from a variable, and turn that off in env.".into(),
        );
    }
    let mut service = Service {
        runtime: "ruby",
        start: run(["ruby", "bin/rails", "server"]),
        env: env.clone(),
        ..Service::default()
    };
    if project
        .read("config/routes.rb")
        .contains("rails/health#show")
    {
        service.ready = Some("/up");
    }
    if project.has("bin/jobs") {
        service.workers.push(vec!["ruby".into(), "bin/jobs".into()]);
        // Its jobs in threads: a process that forks is no use on Windows.
        service.env.push(("SOLID_QUEUE_SUPERVISOR_MODE", "async"));
    }
    if gem("sidekiq") {
        notes.push(
            "Its Sidekiq jobs need a Redis database in [databases], and Sidekiq in workers.".into(),
        );
    }
    // Some apps have SQLite only where they are developed.
    let servers = ["pg", "mysql2", "trilogy", "activerecord-sqlserver-adapter"];
    let sqlite = gem("sqlite3") && !servers.iter().any(|name| gem(name));
    if gem("pg") || sqlite {
        let mut inputs: BTreeSet<String> = ["config", "db"]
            .iter()
            .filter(|path| project.has(path))
            .filter_map(|path| project.path(path))
            .collect();
        inputs.extend(project.nearest(&["Gemfile.lock"]));
        service.database = Some(Database {
            sqlite,
            variable: None,
            // Rails takes the engine from the URL's scheme.
            url: sqlite.then_some("sqlite3:{path}"),
            also: databases(&project.read("config/database.yml")),
            migrate: run(["ruby", "bin/rails", "db:prepare"]),
            env,
            inputs,
        });
    }
    notes.extend(project.service_asks_for());
    Some(App {
        framework: "Rails",
        dir: project.dir.clone(),
        name: project.named(),
        runs: Runs::Service(service),
        notes,
    })
}

/// The databases beside the primary one that `config/database.yml` gives
/// production, each with the variable Rails reads its URL from.
fn databases(text: &str) -> Vec<(String, String)> {
    let production = text
        .lines()
        .skip_while(|line| !line.starts_with("production:"))
        .skip(1)
        .take_while(|line| line.is_empty() || line.starts_with([' ', '#']));
    // Each key of production, what it is set to, and the lines in it.
    let mut keys: Vec<(&str, &str, String)> = Vec::new();
    let mut depth = None;
    for line in production {
        let text = line.trim_start();
        let indent = line.len() - text.len();
        if text.is_empty() || text.starts_with('#') {
            continue;
        }
        if *depth.get_or_insert(indent) != indent {
            if let Some((_, _, inside)) = keys.last_mut() {
                inside.push_str(text);
                inside.push('\n');
            }
        } else if let Some((key, value)) = text.split_once(':') {
            keys.push((key, value.trim(), String::new()));
        }
    }
    // With settings of its own, production is one database.
    let one = ["database", "url", "adapter", "<<"];
    if keys
        .iter()
        .any(|(key, value, _)| one.contains(key) && !value.is_empty())
    {
        return Vec::new();
    }
    keys.iter()
        .filter(|(key, _, inside)| *key != "primary" && !inside.contains("replica: true"))
        .map(|(key, _, _)| (format!("{}_DATABASE_URL", key.to_uppercase()), name(key)))
        .collect()
}
