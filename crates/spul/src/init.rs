//! `spul init`: writes Spul's skills, subagents and AGENTS.md block into
//! a repository, and the tables that run its web apps where it is asked to. `spec/skills.md` says what it may touch.
//!
//! Everything is worked out before anything is written, so an error leaves
//! the repository as it was.

use std::{
    fs,
    io::{self, Write},
    path::{Component, Path, PathBuf},
};

use clap::ValueEnum;
use spul_protocol::skills::BLOCK_MARKERS;
use spul_skills::{is_ours, Library, MARK};

use crate::{
    first_test::{FirstTest, No},
    frameworks, BAD_REQUEST, FAIL, TOOL_ERROR,
};

/// Whose files `spul init` writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Agents {
    /// Skills in .agents/skills, which most agents read.
    Agents,
    /// Skills and subagents in .claude, and a pointer in CLAUDE.md.
    Claude,
}

#[derive(Debug, PartialEq)]
enum Change {
    /// A new file.
    Write(Vec<u8>),
    /// New contents for a file that is there.
    Update(Vec<u8>),
    Remove,
}

/// What a run would do, each path from the root with `/` between its parts.
#[derive(Default)]
struct Plan {
    changes: Vec<(String, Change)>,
    /// Files a person wrote or changed where Spul has or had one, and what
    /// to say of each.
    kept: Vec<(String, &'static str)>,
    errors: Vec<String>,
    /// The test to write once the rest is there.
    first: Option<FirstTest>,
    /// Where each path planned so far really is: two names may be links to
    /// one file.
    seen: Vec<PathBuf>,
}

/// What `spul init` was asked for.
pub struct Options {
    pub agents: Option<Vec<Agents>>,
    pub check: bool,
    pub config: bool,
    /// Leave out the first test and its script.
    pub no_test: bool,
}

/// Writes what changed and gives the exit code and the first test left to
/// write. The code is 0, or with `check`, which
/// only says what would change, 1 if anything would. 2 when a file cannot
/// be changed without losing something of a person's, 3 when one cannot be
/// read or written.
pub fn init(root: &Path, options: Options) -> (u8, Option<FirstTest>) {
    let Options {
        agents,
        check,
        config,
        no_test,
    } = options;
    let library = Library::shipped();
    let agents = agents.unwrap_or_else(|| {
        let mut found = vec![Agents::Agents];
        if root.join(".claude").is_dir() {
            found.push(Agents::Claude);
        }
        found
    });
    let planned = plan(root, &agents, library).and_then(|mut plan| {
        let apps = plan.apps(root, config, !no_test)?;
        Ok((plan, apps))
    });
    let (mut plan, apps) = match planned {
        Ok(planned) => planned,
        Err((path, e)) => {
            eprintln!("spul: cannot read {path}: {e}");
            return (TOOL_ERROR, None);
        }
    };
    if !plan.errors.is_empty() {
        for error in &plan.errors {
            eprintln!("spul: {error}");
        }
        eprintln!("spul: nothing was written");
        return (BAD_REQUEST, None);
    }
    // Told once it is all done: a pipe that closes must not stop it halfway.
    let mut said = format!("in {}\n", root.display());
    let mut failed = false;
    for (path, change) in &plan.changes {
        let (did, would) = match change {
            Change::Write(_) => ("wrote", "write"),
            Change::Update(_) => ("changed", "change"),
            Change::Remove => ("removed", "remove"),
        };
        if check {
            said.push_str(&format!("would {would} {path}\n"));
        } else if let Err(e) = apply(root, path, change) {
            eprintln!("spul: cannot {would} {path}: {e}");
            failed = true;
            break;
        } else {
            said.push_str(&format!("{did} {path}\n"));
        }
    }
    if let (true, Some(first)) = (check, &plan.first) {
        said.push_str(&format!("would write {}\n", first.path));
    }
    for (path, why) in &plan.kept {
        said.push_str(&format!("kept {path}: {why}\n"));
    }
    if plan.changes.is_empty() {
        said.push_str("nothing to change\n");
    }
    if !agents.contains(&Agents::Claude) && !library.subagents.is_empty() {
        said.push_str(
            "left out the subagents: only Claude Code can hold them to their capabilities. Add \
             them with --agents agents,claude\n",
        );
    }
    if !failed {
        said.push_str(&apps);
    }
    let _ = io::stdout().write_all(said.as_bytes());
    if failed {
        return (TOOL_ERROR, None);
    }
    let first = plan.first.take();
    if check {
        let code = if plan.changes.is_empty() { 0 } else { FAIL };
        return (code, None);
    }
    (0, first)
}

fn plan(root: &Path, agents: &[Agents], library: &Library) -> Result<Plan, (String, io::Error)> {
    let mut plan = Plan::default();
    if let Some(at) = plan.place(root, "AGENTS.md") {
        plan.block("AGENTS.md", &at, &library.block, None)?;
    }
    if agents.contains(&Agents::Agents) {
        plan.skills(root, ".agents/skills", library)?;
    }
    if agents.contains(&Agents::Claude) {
        plan.skills(root, ".claude/skills", library)?;
        let files: Vec<(String, &str)> = library
            .subagents
            .iter()
            .map(|s| (format!(".claude/agents/{}.md", s.name), s.claude.as_str()))
            .collect();
        for (path, text) in &files {
            plan.file(root, path, text)?;
        }
        for name in names(root, ".claude/agents")? {
            let path = format!(".claude/agents/{name}");
            if name.ends_with(".md") && !files.iter().any(|(p, _)| *p == path) {
                plan.gone(root, ".claude/agents", &name);
            }
        }
        // A file that is not there or is AGENTS.md itself needs no pointer.
        if fs::symlink_metadata(root.join("CLAUDE.md")).is_ok() {
            if let Some(at) = plan.place(root, "CLAUDE.md") {
                let [begin, end] = BLOCK_MARKERS;
                let pointer = format!("{begin}\n{POINTER}\n{end}\n");
                plan.block("CLAUDE.md", &at, &pointer, Some(POINTER))?;
            }
        }
    }
    Ok(plan)
}

/// What has Claude Code read AGENTS.md.
const POINTER: &str = "@AGENTS.md";

impl Plan {
    /// Where `path` really is, or `None` if it is not to be written: it is
    /// outside the repository, which is an error, or already planned.
    fn place(&mut self, root: &Path, path: &str) -> Option<PathBuf> {
        let Some(real) = real(root, path) else {
            self.errors
                .push(format!("{path} leads out of the repository through a link"));
            return None;
        };
        if self.seen.contains(&real) {
            return None;
        }
        self.seen.push(real.clone());
        Some(real)
    }

    /// Adds `block` to the file at `at`, or puts it in place of the one
    /// there. A file with no block that has the line `unless` needs none.
    fn block(
        &mut self,
        path: &str,
        at: &Path,
        block: &str,
        unless: Option<&str>,
    ) -> Result<(), (String, io::Error)> {
        let Some(old) = contents(at).map_err(|e| (path.to_string(), e))? else {
            self.changes
                .push((path.into(), Change::Write(block.into())));
            return Ok(());
        };
        match with_block(&old, block, unless) {
            Ok(new) if new == old => {}
            Ok(new) => self.changes.push((path.into(), Change::Update(new))),
            Err(why) => self.errors.push(format!("{path} {why}")),
        }
        Ok(())
    }

    /// Finds the web apps that `spul.toml` does not name, plans the tables
    /// that run them with `write` or where there is no such file, and gives
    /// what to say of them. Where there is none, a first test is planned
    /// too, with `test`.
    fn apps(
        &mut self,
        root: &Path,
        write: bool,
        test: bool,
    ) -> Result<String, (String, io::Error)> {
        const PATH: &str = "spul.toml";
        let old = contents(&root.join(PATH)).map_err(|e| (PATH.to_string(), e))?;
        let text = String::from_utf8(old.clone().unwrap_or_default());
        let parsed = text.map_err(|e| e.to_string()).and_then(|text| {
            let table = toml::from_str::<toml::Table>(&text).map_err(|e| e.to_string())?;
            Ok((text, table))
        });
        let (old_text, table) = match parsed {
            Ok(parsed) => parsed,
            Err(why) => {
                let why = format!("{PATH} cannot be read: {why}");
                if write {
                    self.errors.push(why);
                    return Ok(String::new());
                }
                return Ok(format!("did not look for web apps: {why}\n"));
            }
        };
        let apps = frameworks::find(root, &table);
        let mut said = String::new();
        for app in &apps {
            said.push_str(&format!("found {} in {}", app.framework, app.place()));
            if let Some(why) = app.unknown() {
                said.push_str(&format!(
                    ", but {why}. The skill spul-probe-service says how to declare it"
                ));
            }
            said.push('\n');
        }
        let (tables, opens) = frameworks::tables(&apps, &table);
        if tables.is_empty() {
            return Ok(said);
        }
        let new_here = old.is_none();
        if !write && !new_here {
            said.push_str(&format!(
                "{PATH} does not name what is found. spul init --config adds this to it:\n\n{tables}"
            ));
            return Ok(said);
        }
        // Once the file is there, no later run writes a test.
        let first = match new_here && test {
            true => self.first_test(root, &opens)?,
            false => None,
        };
        match first {
            Some(Err(No::Package(install))) if !write => {
                said.push_str(&format!(
                    "wrote no {PATH} yet, as a test for this app needs a package it does not \
                     have:\n  {install}\nThen run npx spul init again. To set up without a test, run \
                     it with --no-test\n"
                ));
                return Ok(said);
            }
            Some(Err(No::Package(install))) => {
                said.push_str(&format!("wrote no first test: it needs {install}\n"));
            }
            Some(Err(No::Other(why))) => {
                said.push_str(&format!("wrote no first test: {why}\n"));
            }
            Some(Ok((at, manifest, first)))
                if self.place(root, &at).is_some() && self.place(root, &first.path).is_some() =>
            {
                self.changes.push((at, Change::Update(manifest.into())));
                self.first = Some(first);
            }
            // A place it may not write to is an error by now.
            Some(Ok(_)) | None => {}
        }
        let eol = if old_text.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let mut new = old_text;
        if !new.is_empty() {
            if !new.ends_with('\n') {
                new.push_str(eol);
            }
            new.push_str(eol);
        }
        new.push_str(&tables.replace('\n', eol));
        if let Err(e) = toml::from_str::<toml::Table>(&new) {
            self.errors.push(format!(
                "{PATH} would not be valid with these tables at its end: {}. Run spul init to see \
                 them, and add them by hand",
                e.message()
            ));
        } else if self.place(root, PATH).is_some() {
            let new = new.into_bytes();
            let change = match old {
                None => Change::Write(new),
                Some(_) => Change::Update(new),
            };
            self.changes.push((PATH.into(), change));
            if new_here {
                self.ignore(root)?;
            }
        }
        Ok(said)
    }

    /// Has git ignore what Spul records.
    fn ignore(&mut self, root: &Path) -> Result<(), (String, io::Error)> {
        const PATH: &str = ".gitignore";
        let old = contents(&root.join(PATH)).map_err(|e| (PATH.to_string(), e))?;
        if old.is_none() && fs::symlink_metadata(root.join(".git")).is_err() {
            return Ok(());
        }
        let was = old.clone().unwrap_or_default();
        let covered = String::from_utf8_lossy(&was).lines().any(|line| {
            let line = line
                .trim_end()
                .trim_start_matches('/')
                .trim_end_matches('/');
            let line = line.trim_start_matches("**/");
            matches!(line, "target" | "target/*" | "target/**" | "target/spul")
        });
        // UTF-16, say: what is added would be read as something else.
        if covered || was.contains(&0) || self.place(root, PATH).is_none() {
            return Ok(());
        }
        let eol: &[u8] = match was.windows(2).any(|w| w == b"\r\n") {
            true => b"\r\n",
            false => b"\n",
        };
        let mut new = was;
        if !new.is_empty() && !new.ends_with(b"\n") {
            new.extend(eol);
        }
        new.extend(b"target/spul/");
        new.extend(eol);
        let change = match old {
            None => Change::Write(new),
            Some(_) => Change::Update(new),
        };
        self.changes.push((PATH.into(), change));
        Ok(())
    }

    /// A test for one app of `opens`, each with the address a test opens it
    /// at: the path of its `package.json`, what that is to hold, and the
    /// test. Or why there is none, and nothing where no app is one for it.
    #[allow(clippy::type_complexity)]
    fn first_test(
        &self,
        root: &Path,
        opens: &[(&frameworks::App, String)],
    ) -> Result<Option<Result<(String, String, FirstTest), No>>, (String, io::Error)> {
        let mut apps: Vec<_> = opens.iter().filter(|(app, _)| app.on_node()).collect();
        apps.sort_by_key(|(app, _)| app.may_have_no_page());
        let mut refused = None;
        for (app, url) in apps {
            let at = match app.dir.as_str() {
                "" => "package.json".to_string(),
                dir => format!("{dir}/package.json"),
            };
            let manifest = contents(&root.join(&at)).map_err(|e| (at.clone(), e))?;
            let manifest = String::from_utf8(manifest.unwrap_or_default()).unwrap_or_default();
            match FirstTest::plan(root, &app.dir, url, &manifest) {
                Ok((first, manifest)) => return Ok(Some(Ok((at, manifest, first)))),
                Err(why) => refused = refused.or(Some(Err(why))),
            }
        }
        Ok(refused)
    }

    /// The skills in `dir`, and those Spul no longer ships.
    fn skills(
        &mut self,
        root: &Path,
        dir: &str,
        library: &Library,
    ) -> Result<(), (String, io::Error)> {
        for skill in &library.skills {
            self.file(root, &format!("{dir}/{}/SKILL.md", skill.name), &skill.file)?;
        }
        for name in names(root, dir)? {
            if !library.skills.iter().any(|s| s.name == name) {
                self.gone(root, dir, &format!("{name}/SKILL.md"));
            }
        }
        Ok(())
    }

    /// A file that is all Spul's, unless a person made it theirs.
    fn file(&mut self, root: &Path, path: &str, text: &str) -> Result<(), (String, io::Error)> {
        let Some(at) = self.place(root, path) else {
            return Ok(());
        };
        let change = match contents(&at).map_err(|e| (path.to_string(), e))? {
            None => Change::Write(text.into()),
            Some(old) => match String::from_utf8(old) {
                Ok(old) if is_ours(&old) => {
                    // Git may have changed only its line endings.
                    if old.replace("\r\n", "\n") == text {
                        return Ok(());
                    }
                    Change::Update(text.into())
                }
                _ => {
                    self.kept.push((
                        path.into(),
                        "it is not as Spul wrote it. Delete it to get Spul's",
                    ));
                    return Ok(());
                }
            },
        };
        self.changes.push((path.into(), change));
        Ok(())
    }

    /// `rest` in `dir`, which is named as Spul's are but is not shipped:
    /// removed if it is as Spul wrote it. What cannot be read as a file of
    /// Spul's is not one.
    fn gone(&mut self, root: &Path, dir: &str, rest: &str) {
        // A link below `dir` is a person's, wherever it leads.
        let own = real(root, dir).map(|dir| dir.join(rest));
        let path = format!("{dir}/{rest}");
        let Some(at) = real(root, &path).filter(|at| Some(at) == own.as_ref()) else {
            return;
        };
        if self.seen.contains(&at) {
            return;
        }
        let Ok(old) = fs::read_to_string(&at) else {
            return;
        };
        if is_ours(&old) {
            self.changes.push((path, Change::Remove));
        } else if old.lines().nth(1).is_some_and(|l| l.starts_with(MARK)) {
            self.kept.push((
                path,
                "Spul no longer ships it, and it is not as Spul wrote it",
            ));
        }
        self.seen.push(at);
    }
}

/// `old` with `block` as its one block. Everything outside it is kept as
/// it is.
fn with_block(old: &[u8], block: &str, unless: Option<&str>) -> Result<Vec<u8>, String> {
    // UTF-16, say: what is added would be read as something else.
    if old.contains(&0) || old.starts_with(&[0xff, 0xfe]) || old.starts_with(&[0xfe, 0xff]) {
        return Err("is not UTF-8 text: save it as UTF-8, then run spul init again".into());
    }
    let [begin, end] = BLOCK_MARKERS;
    // Each marker's line: which one, and where it starts and ends.
    let mut found: Vec<(&str, usize, usize)> = Vec::new();
    let mut told = false;
    let mut at = 0;
    for line in old.split_inclusive(|b| *b == b'\n') {
        let start = at;
        at += line.len();
        let text = line.trim_ascii_end();
        for marker in [begin, end] {
            if text == marker.as_bytes() {
                found.push((marker, start, at));
            }
        }
        told |= unless.is_some_and(|line| text.trim_ascii_start() == line.as_bytes());
    }
    let first = old.iter().position(|b| *b == b'\n');
    let crlf = first.is_some_and(|i| i > 0 && old[i - 1] == b'\r');
    let eol = if crlf { "\r\n" } else { "\n" };
    let block = block.replace('\n', eol);
    match found[..] {
        [] if told => Ok(old.to_vec()),
        [] => {
            let mut new = old.to_vec();
            if !old.is_empty() && !old.ends_with(b"\n") {
                new.extend(eol.bytes());
            }
            let blank = format!("{eol}{eol}");
            if !new.is_empty() && !new.ends_with(blank.as_bytes()) {
                new.extend(eol.bytes());
            }
            new.extend(block.bytes());
            Ok(new)
        }
        [(a, start, _), (b, _, stop)] if a == begin && b == end => {
            // Its last line ends the file as the old one did.
            let block = if old[..stop].ends_with(b"\n") {
                block.as_str()
            } else {
                block.trim_end()
            };
            Ok([&old[..start], block.as_bytes(), &old[stop..]].concat())
        }
        _ => Err(format!(
            "needs one {begin} line and one {end} line after it, or neither: fix them, then run \
             spul init again"
        )),
    }
}

/// Where `path` really is, following links, if that is in the repository.
/// What is not there yet is where it would be made.
fn real(root: &Path, path: &str) -> Option<PathBuf> {
    let root = root.canonicalize().ok()?;
    let mut at = root.clone();
    for part in Path::new(path).components() {
        let Component::Normal(part) = part else {
            return None;
        };
        at.push(part);
        if fs::symlink_metadata(&at).is_ok() {
            at = match at.canonicalize() {
                Ok(there) => there,
                // A link to what is not there yet: it would be made there.
                Err(_) => {
                    let to = at.parent()?.join(fs::read_link(&at).ok()?);
                    to.parent()?.canonicalize().ok()?.join(to.file_name()?)
                }
            };
        }
    }
    at.starts_with(&root).then_some(at)
}

/// What the file holds; `None` if it is not there.
fn contents(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// What in `dir` is named as Spul's are, in order.
fn names(root: &Path, dir: &str) -> Result<Vec<String>, (String, io::Error)> {
    let entries = match fs::read_dir(root.join(dir)) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            // Windows says so too when a file is where a directory above it
            // would be made.
            let at = root.join(dir);
            if at
                .ancestors()
                .find(|a| a.exists())
                .is_some_and(Path::is_file)
            {
                return Err((dir.into(), io::Error::other("a file is in its place")));
            }
            return Ok(Vec::new());
        }
        Err(e) => return Err((dir.into(), e)),
    };
    let mut found: Vec<String> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.starts_with("spul-"))
        .collect();
    found.sort();
    Ok(found)
}

fn apply(root: &Path, path: &str, change: &Change) -> io::Result<()> {
    // Links on the way stay links: the file they lead to is replaced.
    let at = real(root, path)
        .ok_or_else(|| io::Error::other("it leads out of the repository through a link"))?;
    match change {
        Change::Write(bytes) | Change::Update(bytes) => {
            if let Some(dir) = at.parent() {
                fs::create_dir_all(dir)?;
            }
            replace(&at, bytes)
        }
        Change::Remove => {
            fs::remove_file(&at)?;
            // A skill's folder goes with it, unless it holds more: removing
            // a folder that is not empty fails.
            if path.ends_with("/SKILL.md") {
                if let Some(dir) = at.parent() {
                    let _ = fs::remove_dir(dir);
                }
            }
            Ok(())
        }
    }
}

/// Puts `bytes` in place of the file at `at` in one step, so that a stop on
/// the way leaves the old file whole.
fn replace(at: &Path, bytes: &[u8]) -> io::Result<()> {
    let name = at.file_name().unwrap_or_default().to_string_lossy();
    let new = at.with_file_name(format!(".{name}.spul-{}", std::process::id()));
    let written = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&new)?;
        file.write_all(bytes)?;
        if let Ok(old) = fs::metadata(at) {
            fs::set_permissions(&new, old.permissions())?;
        }
        file.sync_all()?;
        fs::rename(&new, at)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&new);
    }
    written
}
