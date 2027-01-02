//! The Ruby adapter: every directory with a `Gemfile` and Ruby code, built
//! and tested the way a Ruby project is.
//!
//! - A project is named after its gemspec, or else its directory; the one at
//!   the root, whose directory anyone may name, after its Rails application.
//!   Edges come from the gems its `Gemfile.lock`, or without one its
//!   `Gemfile`, takes from directories of the repository (`gem "core", path:
//!   "../core"`).
//! - Building a project is `bundle install`, where and how the project's own
//!   Bundler settings say, and only when `bundle check` finds a gem missing.
//! - Its tests run with the project's own command: `bin/rails test:all` or
//!   `bin/rails spec` in a Rails application, `rake test` where the
//!   `Rakefile` has a test task, else `rspec`, or each test file with
//!   Minitest. A project can have both Minitest tests and RSpec examples.
//!   Each case is one item, which Spul reads from a reporter of its own that
//!   the project knows nothing of. Another framework's tests are one item
//!   together.
//! - A Rails application whose test database is not there yet has it made,
//!   with `bin/rails db:create`, and on Windows its tables too, with
//!   `bin/rails db:test:prepare`.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde::Deserialize;
use spul_protocol::{
    protocol::{ItemOutcome, RunItem},
    tool::{ToolError, ToolResult},
};

use crate::pick::{covers_too_little, Language, Pick};
use crate::world::normalize;
use crate::{files, one_by_one, system, BuildAdapter, Commands, Target, TargetKind, Timed};

const PREFIX: &str = "rb:";

/// What makes a directory a project.
pub const GEMFILE: &str = "Gemfile";

/// Directories skipped at the top of a project: what coverage tools and
/// others write there, and dependencies.
const SKIP_DIRS: &[&str] = &["coverage", "node_modules", "target", "tmp"];

/// What an application writes beside its `config.ru`, wherever that is: an
/// engine has one to test with in `test/dummy`.
const APPLICATION_WRITES: &[&str] = &[
    "app/assets/builds",
    "log",
    "public/assets",
    "storage",
    "tmp",
];

/// Files that running tests writes: which failed last, a debugger's history
/// and a gem's packages.
const SKIP_FILES: &[&str] = &[".rspec_status", "spec/examples.txt", ".byebug_history"];

/// What a Ruby process loads to tell Spul of each test, by file name.
const REPORTER: [(&str, &str); 2] = [
    ("spul_report.rb", include_str!("ruby/spul_report.rb")),
    ("spul_rspec.rb", include_str!("ruby/spul_rspec.rb")),
];

/// The most of a failure's message a reason keeps.
const MAX_REASON: usize = 2000;

#[derive(Debug, Clone)]
pub struct Ruby {
    root: PathBuf,
    ruby: OsString,
    commands: Commands,
}

impl Ruby {
    /// The adapter for the projects under `root`, run with `SPUL_RUBY`, or
    /// else the `ruby` on the path, which a version manager may pick for each
    /// project.
    pub fn new(root: impl Into<PathBuf>) -> Ruby {
        let ruby = std::env::var_os("SPUL_RUBY")
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| "ruby".into());
        Ruby {
            root: root.into(),
            ruby,
            commands: Commands::default(),
        }
    }

    /// Whether any project lives under the root. A directory that cannot be
    /// read counts, so that its error is reported, not ignored.
    pub fn has_projects(&self) -> bool {
        let mut dirs = Vec::new();
        discover(&self.root, &self.root, &mut dirs).is_err() || !dirs.is_empty()
    }
}

impl BuildAdapter for Ruby {
    fn name(&self) -> &str {
        "ruby"
    }

    fn run_among(&mut self, commands: Commands) {
        self.commands = commands;
    }

    fn targets(&self) -> ToolResult<Vec<Target>> {
        let projects = self.projects()?;
        projects
            .iter()
            .map(|p| {
                let mut found = p.files.clone();
                let mut deps = BTreeSet::new();
                for gem in p.local_gems() {
                    let mut known = false;
                    for q in projects.iter().filter(|q| gem.is(q)) {
                        known = true;
                        if q.dir != p.dir {
                            deps.insert(format!("{PREFIX}{}", q.name));
                        }
                    }
                    // One with no Gemfile of its own is no target, so its
                    // files feed this one's hash.
                    let inside = gem.dir.starts_with(&self.root) && gem.dir != self.root;
                    if !known && inside && !p.dir.starts_with(&gem.dir) && gem.dir.is_dir() {
                        found.extend(inputs(&gem.dir, &[])?);
                    }
                }
                found.sort();
                found.dedup();
                Ok(Target {
                    id: format!("{PREFIX}{}", p.name),
                    kind: if p.is_application() {
                        TargetKind::Binary
                    } else {
                        TargetKind::Library
                    },
                    inputs: found,
                    deps: deps.into_iter().collect(),
                    stamps: vec![self.version(p)],
                })
            })
            .collect()
    }

    fn build(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        let projects = self.projects()?;
        targets
            .iter()
            .map(|t| {
                // One project may ask for a Ruby this machine lacks.
                Ok(match self.install(find(&projects, t)?) {
                    Ok(None) => item(t, ItemOutcome::Pass, None),
                    Ok(Some(why)) => item(t, ItemOutcome::Fail, Some(why)),
                    Err(e) => item(t, ItemOutcome::ToolError, Some(e.to_string())),
                })
            })
            .collect()
    }

    fn test(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        self.test_at(targets, None, None)
    }

    fn places(&self) -> ToolResult<Vec<(String, PathBuf)>> {
        let projects = self.projects()?;
        let place = |p: &Project| (p.target(), normalize(&p.dir));
        Ok(projects.iter().map(place).collect())
    }

    fn language(&self) -> Language {
        Language::Ruby
    }

    fn test_picked(&self, targets: &[String], hash: &str, pick: &Pick) -> ToolResult<Vec<RunItem>> {
        self.test_at(targets, Some(hash), Some(pick))
    }

    /// Each node's tests, with `SPUL_DEP_HASH` set to its hash.
    fn test_hashed_nodes(
        &self,
        nodes: &[&[String]],
        hashes: &[&str],
    ) -> Vec<ToolResult<Vec<RunItem>>> {
        self.test_timed_nodes(nodes, hashes)
            .into_iter()
            .map(|(ran, _)| ran)
            .collect()
    }

    fn test_timed_nodes(&self, nodes: &[&[String]], hashes: &[&str]) -> Vec<Timed> {
        one_by_one(nodes, hashes, |targets, hash| {
            self.test_at(targets, Some(hash), None)
        })
    }

    /// Each project's Ruby files parse.
    fn check_targets(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        let projects = self.projects()?;
        let mut items = Vec::new();
        for target in targets {
            let p = find(&projects, target)?;
            let name = format!("check: ruby syntax {}", p.name);
            let sources: Vec<String> = p
                .files
                .iter()
                .filter(|f| is_source(f.strip_prefix(&p.dir).unwrap_or(f)))
                .map(|f| f.to_string_lossy().into_owned())
                .collect();
            if sources.is_empty() {
                items.push(item(&name, ItemOutcome::Pass, None));
                continue;
            }
            let mut cmd = self.ruby(p);
            cmd.args(["-W0", "-Eutf-8", "-e", PARSE]);
            let out = match self.run(&mut cmd, Some(sources.join("\n").as_bytes())) {
                Ok(out) => out,
                Err(e) => {
                    items.push(item(&name, ItemOutcome::ToolError, Some(e.to_string())));
                    continue;
                }
            };
            items.push(if out.status.success() {
                item(&name, ItemOutcome::Pass, None)
            } else {
                let stdout = String::from_utf8_lossy(&out.stdout);
                let why = stdout.lines().map(str::trim).find(|l| !l.is_empty());
                let why = why.map_or_else(|| failure(&out), str::to_owned);
                item(&name, ItemOutcome::Fail, Some(why))
            });
        }
        Ok(items)
    }
}

/// Parses each file named on stdin, and says what is wrong with the first
/// that does not.
const PARSE: &str = r##"
$stdin.each_line(chomp: true) do |path|
  RubyVM::InstructionSequence.compile_file(path)
rescue SyntaxError => e
  # Ruby 3.4 and later point at the place in the code, and say why after it.
  why = e.message[/\^+ (.+)/, 1]
  puts [e.message.lines.first.strip, why].compact.join(" ")
  exit 1
end
"##;

/// Requires each of the test files it is given, as `rake test` would.
const LOAD: &str = "ARGV.each { |f| require File.expand_path(f) }";

struct Project {
    /// The gemspec's name, or else the directory's, or else, where two
    /// projects would share it, the path from the root.
    name: String,
    dir: PathBuf,
    /// Whether it is a gem: it has a gemspec.
    gem: bool,
    /// Its sources, tests and manifests, without those of the projects
    /// inside it.
    files: Vec<PathBuf>,
}

/// A gem that a `Gemfile.lock` takes from a directory.
struct LocalGem {
    dir: PathBuf,
    names: Vec<String>,
}

impl LocalGem {
    /// Whether `p` is this gem. A `path:` can name a directory of several.
    fn is(&self, p: &Project) -> bool {
        self.dir == p.dir || (p.gem && p.dir.starts_with(&self.dir) && self.names.contains(&p.name))
    }
}

impl Project {
    fn is_rails(&self) -> bool {
        self.dir.join("bin/rails").is_file() && self.dir.join("config/application.rb").is_file()
    }

    fn is_application(&self) -> bool {
        is_application(&self.dir)
    }

    fn lockfile(&self) -> String {
        std::fs::read_to_string(self.dir.join("Gemfile.lock")).unwrap_or_default()
    }

    /// Whether the project's `Gemfile.lock` has the gem `name`.
    fn locks(&self, name: &str) -> bool {
        let gem = format!("    {name} (");
        self.lockfile().lines().any(|l| l.starts_with(&gem))
    }

    fn local_gems(&self) -> Vec<LocalGem> {
        let mut gems = local_gems(&self.lockfile());
        if !self.dir.join("Gemfile.lock").is_file() {
            // A gem's is often not committed.
            let gemfile = std::fs::read_to_string(self.dir.join(GEMFILE)).unwrap_or_default();
            gems = named_gems(&gemfile);
        }
        gems.into_iter()
            .map(|(remote, names)| LocalGem {
                dir: plain(&self.dir.join(remote)),
                names,
            })
            .collect()
    }

    /// The project's files under `dir` whose name `is` a test's.
    fn tests(&self, dir: &str, is: impl Fn(&str) -> bool) -> Vec<PathBuf> {
        let dir = self.dir.join(dir);
        let is_test = |f: &&PathBuf| {
            let name = f.file_name().map(|n| n.to_string_lossy());
            f.starts_with(&dir) && name.is_some_and(|n| is(&n))
        };
        self.files.iter().filter(is_test).cloned().collect()
    }

    /// Whether its `Rakefile` has a task called `test`. Without one, Rake
    /// takes the directory of that name for a task that is done.
    fn has_test_task(&self) -> bool {
        ["Rakefile", "rakefile", "Rakefile.rb"].iter().any(|name| {
            std::fs::read_to_string(self.dir.join(name))
                .is_ok_and(|text| text.lines().any(defines_test_task))
        })
    }
}

/// Whether a line of a `Rakefile` makes the task `test`: `task test: :unit`,
/// or a `TestTask` that has no other name.
fn defines_test_task(line: &str) -> bool {
    let line = line.trim();
    if line.starts_with('#') {
        return false;
    }
    let named = |rest: &str| {
        let name = rest.trim_start_matches([' ', '(', ':', '"', '\'']);
        let end = name.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'));
        name[..end.unwrap_or(name.len())].to_owned()
    };
    if let Some(rest) = line
        .strip_prefix("task")
        .filter(|r| r.starts_with([' ', '(']))
    {
        return named(rest) == "test";
    }
    let made = ["TestTask.new", "TestTask.create"];
    made.iter().any(|m| {
        line.split_once(m).is_some_and(|(_, rest)| {
            matches!(named(rest).as_str(), "" | "test" | "do" | "if" | "unless")
        })
    })
}

/// How a project's tests are run.
#[derive(Debug, PartialEq, Eq)]
enum Suite {
    RailsTest,
    RailsSpec,
    RakeTest,
    Rspec,
    /// With Minitest or whatever else its test files load.
    Files(Vec<PathBuf>),
}

impl Suite {
    /// The suites of `p`: its files and what is installed decide.
    fn of(p: &Project) -> Vec<Suite> {
        let mut suites = Vec::new();
        let tests = p.tests("test", |n| {
            n.ends_with("_test.rb") || (n.starts_with("test_") && n.ends_with(".rb"))
        });
        let specs = p.tests("spec", |n| n.ends_with("_spec.rb"));
        let rspec = !specs.is_empty() && p.locks("rspec-core");
        // A Minitest project can keep its tests in spec/.
        let others = if rspec { Vec::new() } else { specs };
        if p.is_rails() && !tests.is_empty() {
            suites.push(Suite::RailsTest);
        } else if p.has_test_task() && !p.is_rails() {
            // The task knows which files are tests, whatever their names.
            if !others.is_empty() || !p.tests("test", |n| n.ends_with(".rb")).is_empty() {
                suites.push(Suite::RakeTest);
            }
        } else {
            let mut files = [tests, others].concat();
            // The tests that need it load it.
            files.retain(|f| !f.ends_with("test_helper.rb"));
            if !files.is_empty() {
                suites.push(Suite::Files(files));
            }
        }
        if rspec {
            suites.push(if p.is_rails() && p.locks("rspec-rails") {
                Suite::RailsSpec
            } else {
                Suite::Rspec
            });
        }
        suites
    }
}

/// The names to ask a suite for, as a pattern, and its files that are picked.
type Picked = (Option<String>, Vec<PathBuf>);

impl Suite {
    /// Its test files that `pick` is for.
    fn files(&self, p: &Project, pick: &Pick) -> Vec<PathBuf> {
        let mut files = match self {
            Suite::RailsTest => p.tests("test", |n| n.ends_with("_test.rb")),
            Suite::RailsSpec | Suite::Rspec => p.tests("spec", |n| n.ends_with("_spec.rb")),
            Suite::RakeTest => {
                let is = |n: &str| n.ends_with(".rb") && !n.ends_with("_helper.rb");
                [p.tests("test", is), p.tests("spec", is)].concat()
            }
            Suite::Files(files) => files.clone(),
        };
        files.retain(|f| pick.keeps_file(&normalize(f)));
        files
    }

    /// Whether its tests are of a framework that Spul reads case by case.
    fn is_read_by_spul(&self, p: &Project) -> bool {
        !matches!(self, Suite::RakeTest | Suite::Files(_)) || p.locks("minitest")
    }
}

/// What a run of a suite reported.
#[derive(Default)]
struct Report {
    items: Vec<RunItem>,
    /// How many runs of a framework Spul reads began, and got to their end.
    ran: usize,
    finished: usize,
}

/// One line of what the reporter wrote.
#[derive(Deserialize)]
#[serde(untagged)]
enum Reported {
    Case {
        name: String,
        outcome: ItemOutcome,
        reason: Option<String>,
    },
    Ran {
        #[serde(rename = "ran")]
        _framework: String,
    },
    Finished {
        #[serde(rename = "finished")]
        _framework: String,
    },
}

impl Ruby {
    fn projects(&self) -> ToolResult<Vec<Project>> {
        let mut dirs = Vec::new();
        discover(&self.root, &self.root, &mut dirs)?;
        dirs.sort();
        let mut projects = Vec::new();
        for dir in &dirs {
            let nested: Vec<PathBuf> = dirs
                .iter()
                .filter(|d| *d != dir && d.starts_with(dir))
                .cloned()
                .collect();
            let files = inputs(dir, &nested)?;
            // Many projects in other languages have a Gemfile for one tool.
            if !files.iter().any(|f| is_ruby(f)) {
                continue;
            }
            let gemspec = gemspec(dir)?;
            let gem = gemspec.is_some();
            let named = || match *dir == self.root {
                true => rails_name(dir),
                false => dir.file_name()?.to_str().map(str::to_owned),
            };
            projects.push(Project {
                name: gemspec.or_else(named).unwrap_or_else(|| "app".into()),
                gem,
                dir: dir.clone(),
                files,
            });
        }
        // A path can be the name of another, so look again.
        loop {
            let mut times: BTreeMap<String, usize> = BTreeMap::new();
            for p in &projects {
                *times.entry(p.name.clone()).or_default() += 1;
            }
            let mut renamed = false;
            for p in projects.iter_mut().filter(|p| times[&p.name] > 1) {
                let path = p.dir.strip_prefix(&self.root).unwrap_or(&p.dir);
                let unique = if path.as_os_str().is_empty() {
                    format!("./{}", p.name.trim_start_matches("./"))
                } else {
                    path.to_string_lossy().replace('\\', "/")
                };
                renamed |= unique != p.name;
                p.name = unique;
            }
            if !renamed {
                return Ok(projects);
            }
        }
    }

    /// The version of the Ruby that runs the project, such as `ruby 3.3.6
    /// (2024-11-05 revision 75015d4c1f) [x86_64-linux]`. A `Gemfile` alone
    /// may be there for one tool of a project in another language, so a
    /// machine without Ruby still has a graph: only building the target fails.
    fn version(&self, p: &Project) -> String {
        let mut cmd = Command::new(&self.ruby);
        cmd.arg("--version").current_dir(&p.dir);
        crate::timing::noted(&self.commands, "ruby --version", &mut cmd, None)
            .ok()
            .filter(|out| out.status.success())
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
            .unwrap_or_else(|| "no ruby".into())
    }

    /// Installs the project's gems, unless they are. Answers with why its
    /// build failed, if it did.
    fn install(&self, p: &Project) -> ToolResult<Option<String>> {
        let out = self.run(self.bundle(p).arg("check"), None)?;
        if out.status.success() {
            return Ok(None);
        }
        if no_bundler(&out) {
            return Err(internal(format!(
                "{} has no Bundler, which installs a project's gems: `gem install bundler` adds it",
                self.ruby.to_string_lossy()
            )));
        }
        let mut cmd = self.bundle(p);
        // Bundler breaks its messages into lines of 80 characters, and
        // `failure` tells one line: the rest often names the file or gem.
        cmd.args(["install", "--quiet"]).env("THOR_COLUMNS", "1000");
        let out = self.run(&mut cmd, None)?;
        Ok((!out.status.success()).then(|| format!("bundle install failed: {}", failure(&out))))
    }

    /// Runs the named targets' tests, or those that `pick` is for; with
    /// `dep_hash`, they see it as `SPUL_DEP_HASH`.
    fn test_at(
        &self,
        targets: &[String],
        dep_hash: Option<&str>,
        pick: Option<&Pick>,
    ) -> ToolResult<Vec<RunItem>> {
        let projects = self.projects()?;
        let mut items = Vec::new();
        for t in targets {
            let p = find(&projects, t)?;
            // Nothing to run, so nothing to install for it.
            if Suite::of(p).is_empty() {
                continue;
            }
            if let Some(why) = self.install(p)? {
                let why = format!("build failed: {why}");
                items.push(item(t, ItemOutcome::Fail, Some(why)));
                continue;
            }
            let mut found = Vec::new();
            // Again: installing may have written the lockfile.
            for suite in Suite::of(p) {
                let files = pick.map(|pick| suite.files(p, pick));
                if files.as_ref().is_some_and(Vec::is_empty) {
                    continue;
                }
                if pick.is_some() && !suite.is_read_by_spul(p) {
                    return Err(ToolError::NotImplemented(
                        "running some of the tests of a Ruby project with neither Minitest nor RSpec",
                    ));
                }
                let picked = pick.map(|k| k.pattern(&p.name));
                let picked = picked.zip(files);
                found.extend(self.run_suite(p, &suite, dep_hash, picked.as_ref())?);
            }
            if let Some(pick) = pick {
                found.retain(|i| pick.keeps(i, &p.dir));
            }
            found.sort_by(|a, b| a.name.cmp(&b.name));
            items.extend(found);
        }
        Ok(items)
    }

    fn run_suite(
        &self,
        p: &Project,
        suite: &Suite,
        dep_hash: Option<&str>,
        picked: Option<&Picked>,
    ) -> ToolResult<Vec<RunItem>> {
        let (mut out, mut reported) = self.run_tests(p, suite, dep_hash, picked)?;
        // No test ran, so this is no second try at one.
        let mut done = Vec::new();
        while p.is_rails() && !out.status.success() && reported.items.is_empty() {
            let Some(task) =
                missing(&said(&out), system::RAILS_LEAVES_DATABASES).filter(|t| !done.contains(t))
            else {
                break;
            };
            done.push(task);
            let made = self.run(self.ruby(p).args(["bin/rails", task]), None)?;
            if !made.status.success() {
                let why = format!("bin/rails {task} failed: {}", failure(&made));
                return Ok(vec![item(&p.target(), ItemOutcome::Fail, Some(why))]);
            }
            (out, reported) = self.run_tests(p, suite, dep_hash, picked)?;
        }
        let failed = reported
            .items
            .iter()
            .any(|i| i.outcome == ItemOutcome::Fail);
        // What the command says of its tests as a whole, where their items
        // do not say it.
        let whole = if picked.is_some()
            && reported.ran > 0
            && (reported.items.is_empty()
                || reported.finished == reported.ran
                    && (out.status.success() || covers_too_little(&out)))
        {
            // That none has the name, or how much of the code they cover.
            None
        } else if !out.status.success() {
            (!failed).then(|| (ItemOutcome::Fail, Some(failure(&out))))
        } else if reported.finished < reported.ran {
            let why = "its tests ended before all of them had run, as `exit` in one does";
            Some((ItemOutcome::Fail, Some(why.to_owned())))
        } else if reported.ran > 0 {
            None
        } else if suite.is_read_by_spul(p) {
            let why = "its test command ran no tests that Spul could see";
            Some((ItemOutcome::ToolError, Some(why.to_owned())))
        } else {
            Some((ItemOutcome::Pass, None))
        };
        let mut items = reported.items;
        items.extend(whole.map(|(outcome, why)| item(&p.target(), outcome, why)));
        Ok(items)
    }

    /// Runs one of the project's suites, and reads what was reported.
    fn run_tests(
        &self,
        p: &Project,
        suite: &Suite,
        dep_hash: Option<&str>,
        picked: Option<&Picked>,
    ) -> ToolResult<(Output, Report)> {
        let scratch = Scratch::new()?;
        for (name, text) in REPORTER {
            let at = scratch.0.join(name);
            std::fs::write(&at, text)
                .map_err(|e| internal(format!("cannot write {}: {e}", at.display())))?;
        }
        let mut cmd = match suite {
            Suite::RailsTest | Suite::RailsSpec => self.ruby(p),
            _ => self.bundle(p),
        };
        let short = |f: &PathBuf| f.strip_prefix(&p.dir).unwrap_or(f).to_owned();
        let picked_files: Option<Vec<PathBuf>> =
            picked.map(|(_, files)| files.iter().map(short).collect());
        if let Some((Some(pattern), _)) = picked {
            cmd.env("SPUL_RUBY_PICK", pattern);
        }
        match (suite, &picked_files) {
            (Suite::RailsTest, Some(files)) => {
                cmd.args(["bin/rails", "test"]).args(files);
            }
            // Rake's task takes the files as one pattern.
            (Suite::RailsSpec, Some(files)) => {
                let files: Vec<_> = files.iter().map(|f| f.to_string_lossy()).collect();
                let one = format!("{{{}}}", files.join(",")).replace('\\', "/");
                cmd.env("SPEC", one);
            }
            // A task has its own say about which files it loads, and there
            // are two kinds: what it loads is picked from.
            (Suite::RakeTest, _) => {
                if let Some((_, files)) = picked {
                    let files: Vec<_> = files.iter().map(|f| f.to_string_lossy()).collect();
                    cmd.env("SPUL_RUBY_FILES", files.join("\n").replace('\\', "/"));
                }
            }
            _ => {}
        }
        match suite {
            Suite::RailsTest if picked.is_some() => &mut cmd,
            Suite::RailsTest => cmd.args(["bin/rails", "test:all"]),
            Suite::RailsSpec => cmd.args(["bin/rails", "spec"]),
            Suite::RakeTest => cmd.args(["exec", "rake", "test"]),
            Suite::Rspec => {
                cmd.args(["exec", "rspec"]);
                cmd.args(picked_files.iter().flatten())
            }
            Suite::Files(files) => {
                let files = picked.map_or(files, |(_, files)| files);
                cmd.args(["exec", "ruby", "-Ilib", "-Itest", "-Ispec", "-e", LOAD]);
                // Short, as a command line on Windows has to be.
                cmd.args(files.iter().map(|f| f.strip_prefix(&p.dir).unwrap_or(f)))
            }
        };
        if let Some(hash) = dep_hash {
            cmd.env("SPUL_DEP_HASH", hash);
        }
        let dir = scratch.0.to_string_lossy().replace('\\', "/");
        let opt = unbundled(&std::env::var("RUBYOPT").unwrap_or_default());
        // RUBYOPT cannot hold a path with a space in it. A path is better, as
        // a program can set RUBYLIB for another that it starts.
        let load = if dir.contains(char::is_whitespace) {
            cmd.env("RUBYLIB", first_on("RUBYLIB", &scratch.0));
            "-rspul_report".to_owned()
        } else {
            format!("-r{dir}/spul_report.rb")
        };
        // As Ruby spells it, so that it can tell it from the others.
        cmd.env("SPUL_RUBY_REPORT", &scratch.0)
            .env("RUBYOPT", format!("{opt} {load}").trim());
        if matches!(suite, Suite::Rspec | Suite::RailsSpec) {
            let opts = std::env::var("SPEC_OPTS").unwrap_or_default();
            let ours =
                format!("--require '{dir}/spul_rspec.rb' --format progress --format SpulRspec");
            cmd.env("SPEC_OPTS", format!("{opts} {ours}").trim())
                .env("SPUL_SPEC_OPTS", opts);
        }
        let out = self.run(&mut cmd, None)?;
        let mut report = Report::default();
        for file in files::walk(&scratch.0, &[])? {
            if !file.extension().is_some_and(|e| e == "jsonl") {
                continue;
            }
            let text = std::fs::read_to_string(&file).map_err(|e| files::io(&file, e))?;
            for line in text.lines() {
                let read = serde_json::from_str(line);
                match read.map_err(|e| {
                    internal(format!("cannot read what a test reported, {line:?}: {e}"))
                })? {
                    Reported::Case {
                        name,
                        outcome,
                        reason,
                    } => report.items.push(item(
                        &format!("{}::{name}", p.name),
                        outcome,
                        reason.map(|r| clip(&r)),
                    )),
                    Reported::Ran { .. } => report.ran += 1,
                    Reported::Finished { .. } => report.finished += 1,
                }
            }
        }
        Ok((out, report))
    }

    /// `ruby`, run in the project as nothing but Spul had started it.
    fn ruby(&self, p: &Project) -> Command {
        let mut cmd = Command::new(&self.ruby);
        cmd.current_dir(&p.dir)
            .stdin(Stdio::null())
            // Tests must not reach the database a shell is set up for.
            .env("RAILS_ENV", "test")
            .env("RACK_ENV", "test")
            // Spul may run under another project's Bundler.
            .env_remove("BUNDLE_GEMFILE")
            .env_remove("BUNDLE_BIN_PATH")
            .env_remove("BUNDLER_SETUP")
            .env_remove("BUNDLER_VERSION")
            // Only the node being tested names a hash; one Spul inherited
            // from a script that ran it would be another node's.
            .env_remove("SPUL_DEP_HASH");
        // `bundle`, and the `ruby` it runs, are the ones beside this one.
        let own = Path::new(&self.ruby).parent();
        if let Some(bin) = own.filter(|d| !d.as_os_str().is_empty()) {
            cmd.env("PATH", first_on("PATH", bin));
        }
        if let Ok(opt) = std::env::var("RUBYOPT") {
            cmd.env("RUBYOPT", unbundled(&opt));
        }
        cmd
    }

    /// `bundle`, found by the project's own `ruby`: on Windows it is a batch
    /// file, which cannot be started by its name.
    fn bundle(&self, p: &Project) -> Command {
        let mut cmd = self.ruby(p);
        cmd.args(["-S", "bundle"]);
        cmd
    }

    fn run(&self, cmd: &mut Command, input: Option<&[u8]>) -> ToolResult<Output> {
        let program = cmd.get_program().to_string_lossy().to_string();
        crate::timing::output(&self.commands, "ruby", cmd, input)
            .map_err(|e| internal(format!("cannot run {program}: {e}")))
    }
}

impl Project {
    fn target(&self) -> String {
        format!("{PREFIX}{}", self.name)
    }
}

/// `RUBYOPT` without what `bundle exec` puts there.
fn unbundled(opt: &str) -> String {
    let words = opt.split_whitespace();
    let kept: Vec<&str> = words
        .filter(|w| !(w.starts_with("-r") && w.ends_with("bundler/setup")))
        .collect();
    kept.join(" ")
}

/// The list of directories in the variable `name`, with `dir` first.
fn first_on(name: &str, dir: &Path) -> OsString {
    let rest = std::env::var_os(name).unwrap_or_default();
    let dirs = std::iter::once(dir.to_path_buf())
        .chain(std::env::split_paths(&rest).filter(|d| !d.as_os_str().is_empty()));
    std::env::join_paths(dirs).unwrap_or_else(|_| dir.into())
}

/// Whether Ruby found no `bundle` to run.
fn no_bundler(out: &Output) -> bool {
    String::from_utf8_lossy(&out.stderr).contains("-- bundle (LoadError)")
}

/// All that a command said.
fn said(out: &Output) -> String {
    [&out.stderr, &out.stdout]
        .map(|text| String::from_utf8_lossy(text))
        .join("\n")
}

/// The task that makes what a Rails application's tests, which `said` this,
/// miss of their database.
///
/// Where a migration is pending, Rails itself empties the test database and
/// makes its tables again, but not on Windows: it runs `bin/rails` as a
/// program, which a script is not there. Nor does it learn there that Postgres
/// has no such database, only that the connection was closed. It says that in
/// one of two ways, by whether the message names the application's host.
fn missing(said: &str, windows: bool) -> Option<&'static str> {
    let closed = [
        "ActiveRecord::ConnectionNotEstablished",
        "ActiveRecord::DatabaseConnectionError",
    ];
    let closed = windows && closed.iter().any(|error| said.contains(error));
    if closed || said.contains("ActiveRecord::NoDatabaseError") {
        Some("db:create")
    } else if windows && said.contains("Migrations are pending") {
        Some("db:test:prepare")
    } else {
        None
    }
}

/// A temporary directory, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> ToolResult<Scratch> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("spul-ruby-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)
            .map_err(|e| internal(format!("cannot create {}: {e}", dir.display())))?;
        Ok(Scratch(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The directories a `Gemfile.lock` takes gems from, as it spells them,
/// each with the names of its gems.
fn local_gems(lockfile: &str) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    let mut local = false;
    for line in lockfile.lines() {
        if !line.starts_with(' ') {
            local = line.trim_end() == "PATH";
        } else if let Some(remote) = line.strip_prefix("  remote: ").filter(|_| local) {
            out.push((remote.trim_end().to_owned(), Vec::new()));
        } else if let (true, Some(gem), Some(last)) =
            (local, line.strip_prefix("    "), out.last_mut())
        {
            // Six spaces are what a gem needs, not a gem.
            if let Some((name, _)) = gem.split_once(" (").filter(|_| !gem.starts_with(' ')) {
                last.1.push(name.to_owned());
            }
        }
    }
    out
}

/// The gems a `Gemfile` takes from directories, as far as its lines say it
/// outright: `gem "core", path: "../core"`.
fn named_gems(gemfile: &str) -> Vec<(String, Vec<String>)> {
    let quoted = |text: &str| {
        let quote = text.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        Some(text[1..].split_once(quote)?.0.to_owned())
    };
    let named = |line: &str| {
        let (gem, options) = line.trim().strip_prefix("gem ")?.split_once("path:")?;
        Some((quoted(options.trim())?, vec![quoted(gem.trim())?]))
    };
    gemfile.lines().filter_map(named).collect()
}

/// The name of the Rails application in `dir`, as its files would be called:
/// `coffee_shop` for `module CoffeeShop`.
fn rails_name(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join("config/application.rb")).ok()?;
    let module = text.lines().find_map(|l| l.strip_prefix("module "))?.trim();
    let mut name = String::new();
    for c in module.chars() {
        if c.is_ascii_uppercase() && !name.is_empty() {
            name.push('_');
        }
        name.push(c.to_ascii_lowercase());
    }
    Some(name)
}

/// Whether an application starts in `dir`, and so writes its logs there.
pub(crate) fn is_application(dir: &Path) -> bool {
    dir.join("config.ru").is_file() || dir.join("config/application.rb").is_file()
}

/// Whether the directory `path` is what an application or Bundler writes, and
/// not code.
pub(crate) fn is_written(path: &Path) -> bool {
    // Where `p` is, if `path` is it.
    let place = |p: &str| {
        let at = path.ancestors().nth(Path::new(p).components().count());
        at.filter(|at| path == at.join(p))
    };
    place("vendor/bundle").is_some_and(|at| at.join(GEMFILE).is_file())
        || APPLICATION_WRITES
            .iter()
            .any(|p| place(p).is_some_and(is_application))
}

/// The name of the one gemspec in `dir`.
fn gemspec(dir: &Path) -> ToolResult<Option<String>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|e| files::io(dir, e))? {
        let name = entry.map_err(|e| files::io(dir, e))?.file_name();
        let name = name.to_string_lossy();
        if let Some(stem) = name.strip_suffix(".gemspec").filter(|s| !s.is_empty()) {
            found.push(stem.to_owned());
        }
    }
    Ok((found.len() == 1).then(|| found.remove(0)))
}

/// The directories from `dir` down holding a `Gemfile`; `around` is the
/// nearest project it is in, or else the root.
fn discover(dir: &Path, around: &Path, out: &mut Vec<PathBuf>) -> ToolResult<()> {
    let mut around = around;
    if dir.join(GEMFILE).is_file() {
        around = dir;
        out.push(dir.to_path_buf());
    }
    for entry in std::fs::read_dir(dir).map_err(|e| files::io(dir, e))? {
        let entry = entry.map_err(|e| files::io(dir, e))?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| files::io(&path, e))?;
        if kind.is_dir() && !written(around, &path) {
            discover(&path, around, out)?;
        }
    }
    Ok(())
}

/// Whether tools write the directory `path` somewhere in `project`.
fn written(project: &Path, path: &Path) -> bool {
    let name = path.file_name().map(|n| n.to_string_lossy());
    let name = name.unwrap_or_default();
    let at_top = match project.join(GEMFILE).is_file() {
        true => SKIP_DIRS,
        false => files::SKIP_DIRS,
    };
    name.starts_with('.')
        || name == "node_modules"
        || files::SKIP_ALWAYS.contains(&name.as_ref())
        || path.join("pyvenv.cfg").is_file()
        || (path.parent() == Some(project) && at_top.contains(&name.as_ref()))
        || is_written(path)
}

/// Whether running the tests writes the file `path` of `project`.
fn is_left_over(project: &Path, path: &Path) -> bool {
    let end = |e: &str| path.to_string_lossy().ends_with(e);
    // A gem that `rake build` made, and a database of SQLite's.
    (end(".gem") && path.parent() == Some(&project.join("pkg")))
        || SKIP_FILES.iter().any(|f| path == project.join(f))
        || (path.parent().is_some_and(|d| d.ends_with("db"))
            && [
                ".sqlite3",
                ".sqlite3-shm",
                ".sqlite3-wal",
                ".sqlite3-journal",
            ]
            .iter()
            .any(|e| end(e)))
}

/// Every file of the project under `dir`, sorted: its sources, tests,
/// `Gemfile` and lockfile, without what its tools write and nested projects.
/// npm packages installed below it count as the record of what is installed.
fn inputs(dir: &Path, nested: &[PathBuf]) -> ToolResult<Vec<PathBuf>> {
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(at) = todo.pop() {
        for entry in std::fs::read_dir(&at).map_err(|e| files::io(&at, e))? {
            let entry = entry.map_err(|e| files::io(&at, e))?;
            let path = entry.path();
            let kind = entry.file_type().map_err(|e| files::io(&path, e))?;
            if kind.is_dir() {
                let records = files::installed(&path);
                if !records.is_empty() && at != dir {
                    out.extend(records);
                } else if !written(dir, &path) && !nested.contains(&path) {
                    todo.push(path);
                }
            } else if !is_left_over(dir, &path)
                && (kind.is_file() || std::fs::metadata(&path).is_ok_and(|m| m.is_file()))
            {
                out.push(path);
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Whether a file is Ruby, or needs it.
fn is_ruby(path: &Path) -> bool {
    let ruby = ["rb", "rake", "gemspec", "ru"];
    path.extension()
        .is_some_and(|e| ruby.iter().any(|r| e == *r))
}

/// Whether a file is Ruby as it stands: what generators fill in is not.
fn is_source(path: &Path) -> bool {
    let ruby = |e: &std::ffi::OsStr| e == "rb" || e == "rake" || e == "gemspec";
    path.extension().is_some_and(ruby) && !path.components().any(|c| c.as_os_str() == "templates")
}

/// `path` without its `.` and `..`, which a lockfile's directories have.
fn plain(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            part => out.push(part),
        }
    }
    out
}

fn find<'a>(projects: &'a [Project], target: &str) -> ToolResult<&'a Project> {
    let name = target
        .strip_prefix(PREFIX)
        .ok_or_else(|| internal(format!("{target} is not a Ruby target")))?;
    projects
        .iter()
        .find(|p| p.name == name)
        .ok_or_else(|| internal(format!("no Ruby project named {name}")))
}

fn item(name: &str, outcome: ItemOutcome, reason: Option<String>) -> RunItem {
    RunItem {
        name: name.to_string(),
        outcome,
        reason,
        error_code: None,
    }
}

/// `reason`, cut at [`MAX_REASON`] bytes on a character boundary.
fn clip(reason: &str) -> String {
    if reason.len() <= MAX_REASON {
        return reason.to_owned();
    }
    let end = (0..=MAX_REASON)
        .rev()
        .find(|i| reason.is_char_boundary(*i))
        .unwrap_or(0);
    format!("{}…", &reason[..end])
}

/// The error line of a failed run, else its first line of output.
fn failure(out: &Output) -> String {
    let code = out
        .status
        .code()
        .map_or("a signal".to_string(), |c| format!("code {c}"));
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = stderr
        .lines()
        .chain(stdout.lines())
        .map(str::trim)
        .filter(|l| !l.is_empty() && !is_banner(l))
        .collect();
    // RSpec shows the code that raised, and then the error's class on a line
    // of its own.
    let is_error = |l: &&str| {
        (l.contains("Error") && !l.starts_with("Failure/Error:")) || l.starts_with("Could not")
    };
    let at = lines.iter().position(is_error).unwrap_or(0);
    match lines.get(at) {
        Some(l) if l.ends_with(':') => {
            let rest = lines.get(at + 1).copied().unwrap_or_default();
            format!("exited with {code}: {}", clip(&format!("{l} {rest}")))
        }
        Some(l) => format!("exited with {code}: {}", clip(l)),
        None => format!("exited with {code}"),
    }
}

/// What a test framework says before anything has happened.
fn is_banner(line: &str) -> bool {
    ["Run options:", "# Running", "Loaded suite ", "Started"]
        .iter()
        .any(|b| line.starts_with(b))
}

fn internal(msg: impl Into<String>) -> ToolError {
    ToolError::Internal(msg.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(root: &Path, p: &str, c: &str) {
        let p = root.join(p);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, c).unwrap();
    }

    #[test]
    fn what_a_database_misses_is_read_from_what_rails_said() {
        let none = "shop_test (ActiveRecord::NoDatabaseError)";
        let closed = "server closed the connection (ActiveRecord::ConnectionNotEstablished)";
        let host =
            "connecting with your hostname: localhost. (ActiveRecord::DatabaseConnectionError)";
        let pending = "Migrations are pending. To resolve this issue, run:";
        for (said, elsewhere, on_windows) in [
            (none, Some("db:create"), Some("db:create")),
            (closed, None, Some("db:create")),
            (host, None, Some("db:create")),
            (pending, None, Some("db:test:prepare")),
            ("1 runs, 1 failures", None, None),
        ] {
            assert_eq!(missing(said, false), elsewhere, "{said}");
            assert_eq!(missing(said, true), on_windows, "{said}");
        }
    }

    fn rel(root: &Path, p: &Path) -> String {
        let p = p.strip_prefix(root).unwrap();
        p.to_string_lossy().replace('\\', "/")
    }

    fn suites(root: &Path) -> Vec<Suite> {
        let ruby = Ruby::new(root);
        Suite::of(&ruby.projects().unwrap()[0])
    }

    /// `core`, a gem; `shop`, a Rails application that takes it from its
    /// directory; and what tools write in both.
    fn repo() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        for file in [
            "libs/core-gem/Gemfile",
            "libs/core-gem/core.gemspec",
            "libs/core-gem/lib/core.rb",
            "libs/core-gem/lib/core/tmp/kept.rb",
            "libs/core-gem/pkg/core-0.1.0.gem",
            "libs/core-gem/.rspec_status",
            "libs/core-gem/test/dummy/config.ru",
            "libs/core-gem/test/dummy/log/test.log",
            "libs/core-gem/test/dummy/public/assets/x.css",
            "libs/core-gem/test/dummy/db/test.sqlite3",
            "libs/core-gem/.bundle/config",
            "libs/loose/lib/loose.rb",
            "shop/Gemfile",
            "shop/config.ru",
            "shop/app/models/cart.rb",
            "shop/app/assets/builds/tailwind.css",
            "shop/log/test.log",
            "shop/node_modules/x/Gemfile",
            "shop/public/404.html",
            "shop/public/assets/app-1.css",
            "shop/storage/x",
            "shop/tmp/cache/x",
            "shop/vendor/bundle/ruby/3.3.0/gems/x/Gemfile",
            "shop/vendor/javascript/x.js",
            "shop/engines/pay/Gemfile",
            "shop/engines/pay/lib/pay.rb",
            "node_modules/x/Gemfile",
        ] {
            write(r, file, "");
        }
        write(
            r,
            "shop/Gemfile.lock",
            "PATH\n  remote: ../libs/core-gem\n  specs:\n    core (0.1.0)\n      rake (>= 1)\n\n\
             PATH\n  remote: ../libs/loose\n  specs:\n    loose (0.1.0)\n\n\
             GEM\n  remote: https://rubygems.org/\n  specs:\n    rake (13.0.0)\n",
        );
        t
    }

    #[test]
    fn reads_projects_edges_and_inputs_from_every_gemfile() {
        let t = repo();
        let mut targets = Ruby::new(t.path()).targets().unwrap();
        targets.sort_by(|a, b| a.id.cmp(&b.id));
        let ids: Vec<_> = targets.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["rb:core", "rb:pay", "rb:shop"]);
        let (core, shop) = (&targets[0], &targets[2]);
        assert!(core.deps.is_empty());
        assert_eq!(shop.deps, ["rb:core"]);
        assert_eq!(core.kind, TargetKind::Library);
        assert_eq!(shop.kind, TargetKind::Binary);
        let of = |target: &Target| -> Vec<String> {
            target.inputs.iter().map(|p| rel(t.path(), p)).collect()
        };
        assert_eq!(
            of(core),
            [
                "libs/core-gem/Gemfile",
                "libs/core-gem/core.gemspec",
                "libs/core-gem/lib/core/tmp/kept.rb",
                "libs/core-gem/lib/core.rb",
                "libs/core-gem/test/dummy/config.ru",
            ]
        );
        // A gem with no Gemfile is no target: whoever uses it hashes it.
        assert_eq!(
            of(shop),
            [
                "libs/loose/lib/loose.rb",
                "shop/Gemfile",
                "shop/Gemfile.lock",
                "shop/app/models/cart.rb",
                "shop/config.ru",
                "shop/public/404.html",
                "shop/vendor/javascript/x.js",
            ]
        );
        assert!(core.stamps[0].starts_with("ruby "), "{:?}", core.stamps);
    }

    #[test]
    fn a_gem_that_loads_itself_has_no_edge_to_itself() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "core/Gemfile", "");
        write(t.path(), "core/core.gemspec", "");
        write(
            t.path(),
            "core/Gemfile.lock",
            "PATH\n  remote: .\n  specs:\n    core (0.1.0)\n",
        );
        let targets = Ruby::new(t.path()).targets().unwrap();
        assert_eq!(targets[0].id, "rb:core");
        assert!(targets[0].deps.is_empty());
    }

    #[test]
    fn one_path_can_hold_several_gems() {
        let t = tempfile::tempdir().unwrap();
        for gem in ["pay", "ship", "other"] {
            write(t.path(), &format!("engines/{gem}/Gemfile"), "");
            write(t.path(), &format!("engines/{gem}/{gem}.gemspec"), "");
        }
        write(t.path(), "app/Gemfile", "");
        write(t.path(), "app/config.ru", "");
        write(
            t.path(),
            "app/Gemfile.lock",
            "PATH\n  remote: ../engines\n  specs:\n    pay (1)\n      other\n    ship (1)\n",
        );
        let targets = Ruby::new(t.path()).targets().unwrap();
        let app = targets.iter().find(|t| t.id == "rb:app").unwrap();
        assert_eq!(app.deps, ["rb:pay", "rb:ship"]);
        assert!(!app.inputs.iter().any(|i| i.ends_with("pay.gemspec")));
    }

    #[test]
    fn projects_that_share_a_name_go_by_their_paths() {
        let t = tempfile::tempdir().unwrap();
        for dir in ["a/web", "b/web", "c/api"] {
            write(t.path(), &format!("{dir}/Gemfile"), "");
            write(t.path(), &format!("{dir}/x.rb"), "");
        }
        let ids = || {
            let targets = Ruby::new(t.path()).targets().unwrap();
            targets.into_iter().map(|t| t.id).collect::<Vec<_>>()
        };
        assert_eq!(ids(), ["rb:a/web", "rb:b/web", "rb:api"]);
        // The one at the root has no path, and a path can be another's name.
        write(t.path(), "Gemfile", "");
        write(t.path(), "x.rb", "");
        write(t.path(), "app/Gemfile", "");
        write(t.path(), "app/x.rb", "");
        assert_eq!(
            ids(),
            ["rb:./app", "rb:a/web", "rb:app", "rb:b/web", "rb:api"]
        );
    }

    #[test]
    fn a_rails_application_at_the_root_goes_by_its_own_name() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "Gemfile", "");
        let application = "require_relative \"boot\"\n\nmodule CoffeeShop\n  class Application\n";
        write(t.path(), "config/application.rb", application);
        let targets = Ruby::new(t.path()).targets().unwrap();
        assert_eq!(targets[0].id, "rb:coffee_shop");
    }

    #[test]
    fn a_gemfile_without_ruby_code_is_no_project() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "Gemfile", "gem \"fastlane\"\n");
        write(t.path(), "fastlane/Fastfile", "");
        write(t.path(), "storage/api/Gemfile", "");
        write(t.path(), "storage/api/api.rb", "");
        let targets = Ruby::new(t.path()).targets().unwrap();
        let ids: Vec<_> = targets.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["rb:api"], "and it hides no other project");
    }

    #[test]
    fn without_a_lockfile_the_gemfile_says_which_gems_are_local() {
        let t = tempfile::tempdir().unwrap();
        for dir in ["core", "app"] {
            write(t.path(), &format!("{dir}/Gemfile"), "");
            write(t.path(), &format!("{dir}/{dir}.gemspec"), "");
        }
        let gems = "gem \"rake\"\n  gem 'core', '~> 1', path: '../core', require: false\n";
        write(t.path(), "app/Gemfile", gems);
        let targets = Ruby::new(t.path()).targets().unwrap();
        assert_eq!(targets[0].deps, ["rb:core"]);
    }

    #[test]
    fn only_a_task_called_test_is_a_test_task() {
        for line in [
            "Minitest::TestTask.create",
            "Minitest::TestTask.create(:test) do |t|",
            "  Rake::TestTask.new do |t|",
            "Rake::TestTask.new(\"test\") { |t| t.warning = false }",
            "Rake::TestTask.new(test: :compile) do |t|",
            "task test: [:unit, :integration]",
            "task :test => :unit",
            "task(\"test\") { }",
        ] {
            assert!(defines_test_task(line), "{line}");
        }
        for line in [
            "Rake::TestTask.new(:unit) do |t|",
            "# Rake::TestTask.new",
            "task default: :test",
            "task :test_all",
            "tasks.test",
        ] {
            assert!(!defines_test_task(line), "{line}");
        }
    }

    #[test]
    fn a_repository_without_a_gemfile_has_no_projects() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "node_modules/x/Gemfile", "");
        write(t.path(), "Rakefile", "");
        assert!(!Ruby::new(t.path()).has_projects());
        write(t.path(), "ios/Gemfile", "");
        assert!(Ruby::new(t.path()).has_projects());
    }

    #[test]
    fn a_machine_without_ruby_still_has_a_graph() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "ios/Gemfile", "");
        write(t.path(), "ios/x.rb", "");
        let mut ruby = Ruby::new(t.path());
        ruby.ruby = "spul-no-such-ruby".into();
        assert_eq!(ruby.targets().unwrap()[0].stamps, ["no ruby"]);
        let built = ruby.build(&["rb:ios".into()]).unwrap();
        assert_eq!(built[0].outcome, ItemOutcome::ToolError);
        let why = built[0].reason.as_deref().unwrap();
        assert!(why.contains("spul-no-such-ruby"), "{why}");
        let checked = ruby.check_targets(&["rb:ios".into()]).unwrap();
        assert_eq!(checked[0].outcome, ItemOutcome::ToolError);
        // It has no tests, so it needs nothing installed to run them.
        assert_eq!(ruby.test(&["rb:ios".into()]).unwrap(), []);
    }

    /// Some systems package Ruby without it. That is the machine's fault, not
    /// the project's.
    #[cfg(unix)]
    #[test]
    fn a_ruby_without_bundler_is_a_tool_error() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "cart/Gemfile", "");
        write(t.path(), "cart/x.rb", "");
        let bare = "#!/bin/sh\n\
                    echo 'ruby: No such file or directory -- bundle (LoadError)' >&2\nexit 1\n";
        write(t.path(), "bare-ruby", bare);
        let bare = t.path().join("bare-ruby");
        std::fs::set_permissions(&bare, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut ruby = Ruby::new(t.path());
        ruby.ruby = bare.into();
        let built = ruby.build(&["rb:cart".into()]).unwrap();
        assert_eq!(built[0].outcome, ItemOutcome::ToolError);
        let why = built[0].reason.as_deref().unwrap();
        assert!(why.contains("gem install bundler"), "{why}");
    }

    #[test]
    fn each_projects_own_command_runs_its_tests() {
        let locked = |gems: &[&str]| {
            let gems = gems.iter().map(|g| format!("    {g} (1.0)\n"));
            format!("GEM\n  specs:\n{}", gems.collect::<String>())
        };
        /// What it is, its files, its gems and its suites.
        type Case<'a> = (&'a str, &'a [&'a str], &'a [&'a str], Vec<Suite>);
        let cases: [Case; 10] = [
            ("nothing", &[], &[], vec![]),
            (
                "rails",
                &[
                    "bin/rails",
                    "config/application.rb",
                    "test/models/x_test.rb",
                ],
                &["minitest"],
                vec![Suite::RailsTest],
            ),
            (
                "rails with both",
                &[
                    "bin/rails",
                    "config/application.rb",
                    "test/x_test.rb",
                    "spec/x_spec.rb",
                ],
                &["rspec-core", "rspec-rails"],
                vec![Suite::RailsTest, Suite::RailsSpec],
            ),
            (
                "a new rails application",
                &["bin/rails", "config/application.rb", "test/models/.keep"],
                &[],
                vec![],
            ),
            (
                "rake",
                &["Rakefile", "test/test_x.rb"],
                &[],
                vec![Suite::RakeTest],
            ),
            (
                "rspec, whatever the Rakefile",
                &["Rakefile", "spec/x_spec.rb"],
                &["rspec-core"],
                vec![Suite::Rspec],
            ),
            (
                "minitest's specs",
                &["Rakefile", "spec/x_spec.rb"],
                &["minitest"],
                vec![Suite::RakeTest],
            ),
            (
                "rake, which knows what a test is",
                &["Rakefile", "test/cart_spec.rb"],
                &["minitest"],
                vec![Suite::RakeTest],
            ),
            (
                "files",
                &["test/test_helper.rb", "test/x_test.rb"],
                &[],
                vec![Suite::Files(vec!["test/x_test.rb".into()])],
            ),
            ("only a helper", &["spec/spec_helper.rb"], &[], vec![]),
        ];
        for (what, files, gems, expected) in cases {
            let t = tempfile::tempdir().unwrap();
            write(t.path(), "Gemfile", "");
            write(t.path(), "x.rb", "");
            write(t.path(), "Gemfile.lock", &locked(gems));
            for file in files {
                write(t.path(), file, "Minitest::TestTask.create\n");
            }
            let mut found = suites(t.path());
            for suite in &mut found {
                if let Suite::Files(files) = suite {
                    let short = files.iter().map(|f| rel(t.path(), f).into());
                    *files = short.collect();
                }
            }
            assert_eq!(found, expected, "{what}");
        }
    }

    #[test]
    fn what_bundler_adds_to_rubyopt_is_left_out() {
        assert_eq!(unbundled("-W0 -rbundler/setup --yjit"), "-W0 --yjit");
        assert_eq!(unbundled("-r/x/lib/bundler/setup"), "");
        assert_eq!(unbundled("-rset"), "-rset");
    }

    #[test]
    fn a_long_message_is_cut_between_characters() {
        let cut = clip(&"é".repeat(MAX_REASON));
        assert!(cut.len() <= MAX_REASON + '…'.len_utf8());
        assert!(cut.ends_with("é…"));
        assert_eq!(clip("short"), "short");
    }
}
