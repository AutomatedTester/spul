//! What a change reaches: the test nodes whose inputs, or whose
//! dependencies' inputs, differ from a base commit's, cheapest first.
//!
//! The caller says what differs ([`Edits`]): which files, and what
//! `spul.toml` was at the base. The graph says the rest. The base's own
//! graph is never built, so nothing is checked out or compiled to answer.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use spul_protocol::{
    protocol::{ItemOutcome, RunItem},
    tool::ToolResult,
};

use crate::driver::{Config, Driver, Results};
use crate::graph::{Graph, Node};
use crate::{cargo, components, npm, services, world, Target};

/// How the working tree differs from a base commit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Edits {
    /// Files added, changed or removed since the base, relative to the
    /// repository root.
    pub files: Vec<PathBuf>,
    /// `spul.toml` as the base had it; `None` when it had none. Read only
    /// when `files` names `spul.toml`.
    pub config: Option<String>,
}

/// A node with tests that a change reaches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reached {
    /// The graph node's id.
    pub node: String,
    /// The targets it stands for.
    pub members: Vec<String>,
    /// Its hash in the working tree.
    pub hash: String,
    /// What changed below it, sorted: files relative to the root, and
    /// tables of `spul.toml`.
    pub changes: Vec<String>,
    /// Its tests, as its last run named them; `None` when it has not been
    /// run here, so whether it has any is not known.
    pub tests: Option<Vec<String>>,
    /// Those that passed on the working tree as it is, and share no name
    /// with one that was skipped or could not run.
    pub passing: Vec<String>,
    /// How long those tests took, where the adapter could tell.
    pub took: Option<Duration>,
    /// Whether they have run on the working tree as it is.
    pub ran: bool,
    /// Whether none of them failed when they did. Some may have been skipped,
    /// or could not run.
    pub passed: bool,
    /// What kept them from running on the working tree as it is, while it
    /// still fails. Empty once they have run.
    pub blocked: Vec<Cause>,
}

/// A failure that kept tests above it from running.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Cause {
    pub node: String,
    /// The first of the node's tests that failed.
    pub test: String,
}

/// The failures that keep `node` from running, of those last recorded: the
/// ones that still stand on the code as it is.
fn causes(node: &Node, graph: &Graph, results: &Results) -> Vec<Cause> {
    let current = |id: &str, hash: &str| results.nodes.get(id).filter(|r| r.hash == hash);
    if current(&node.id, &node.hash).is_some() {
        return vec![];
    }
    let Some(blocked) = results.blocked.get(&node.id) else {
        return vec![];
    };
    if blocked.hash != node.hash {
        return vec![];
    }
    let still = |by: &String| {
        let last = current(by, &graph.node(by)?.hash)?;
        let failed = |i: &&RunItem| i.outcome == ItemOutcome::Fail;
        Some(Cause {
            node: by.clone(),
            test: last.items.iter().find(failed)?.name.clone(),
        })
    };
    blocked.by.iter().filter_map(still).collect()
}

impl Driver {
    /// The nodes with tests that `edits` reaches, cheapest first: by how
    /// long their last run took, then those of unknown cost, the ones that
    /// need no world before the ones that do.
    pub fn reached(&self, edits: &Edits) -> ToolResult<Vec<Reached>> {
        let (targets, owner) = self.targets()?;
        let graph = Graph::new(self.root(), &targets)?;
        let mut changed = changed_by_files(self.root(), &targets, &edits.files);
        if edits.files.iter().any(|f| f == Path::new("spul.toml")) {
            let now = self.config()?;
            for (target, table) in changed_by_config(self.root(), &targets, &now, edits, &owner) {
                changed.entry(target).or_default().insert(table);
            }
        }

        let results = self.load();
        // Every node's changes are its own and its dependencies'; nodes
        // come after their dependencies, so one pass gathers them.
        let mut below: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        let mut in_world: BTreeSet<&str> = BTreeSet::new();
        let mut out: Vec<(bool, Reached)> = Vec::new();
        for node in graph.nodes() {
            let mut changes: BTreeSet<&str> = node
                .members
                .iter()
                .filter_map(|m| changed.get(m))
                .flatten()
                .map(String::as_str)
                .collect();
            for dep in &node.deps {
                if let Some(theirs) = below.get(dep.as_str()) {
                    changes.extend(theirs);
                }
            }
            if node.deps.iter().any(|d| d == world::TABLE) {
                in_world.insert(&node.id);
            }
            if changes.is_empty() {
                continue;
            }
            let last = results.nodes.get(&node.id);
            let has_tests = node.members.iter().any(|m| owner.contains_key(m))
                // A run on other inputs says nothing of tests added since.
                && last.map_or(true, |r| r.hash != node.hash || !r.items.is_empty());
            if has_tests {
                out.push((
                    in_world.contains(node.id.as_str()),
                    Reached {
                        node: node.id.clone(),
                        members: node.members.clone(),
                        hash: node.hash.clone(),
                        changes: changes.iter().map(|c| c.to_string()).collect(),
                        tests: last.map(|r| r.items.iter().map(|i| i.name.clone()).collect()),
                        passing: last
                            .filter(|r| r.hash == node.hash)
                            .iter()
                            .flat_map(|r| r.passing())
                            .collect(),
                        took: last.and_then(|r| r.millis).map(Duration::from_millis),
                        ran: last.is_some_and(|r| r.hash == node.hash),
                        passed: last.is_some_and(|r| {
                            r.hash == node.hash
                                && r.items.iter().any(|i| i.outcome == ItemOutcome::Pass)
                                && !r.failed()
                        }),
                        blocked: causes(node, &graph, &results),
                    },
                ));
            }
            below.insert(&node.id, changes);
        }
        out.sort_by_key(|(world, r)| match r.took {
            Some(took) => (false, took, false, r.node.clone()),
            None => (true, Duration::ZERO, *world, r.node.clone()),
        });
        Ok(out.into_iter().map(|(_, r)| r).collect())
    }
}

/// The targets each changed file feeds, with the files.
///
/// A removed file feeds no target now. One the adapters read at the root,
/// such as a lockfile, counts against every target of its ecosystem; any
/// other against every target that still has inputs in the nearest
/// directory above it below the root. That can name a target too many, not
/// one too few, unless its whole target went with it.
///
/// A changed path that is a directory (git names a submodule, or a
/// repository inside this one, as a whole) feeds every target with inputs
/// in it. Inputs that are links count where they lead, too.
pub(crate) fn changed_by_files(
    root: &Path,
    targets: &[Target],
    files: &[PathBuf],
) -> BTreeMap<String, BTreeSet<String>> {
    let real_root = root.canonicalize().ok();
    let root = world::normalize(root);
    let inputs: Vec<(&Target, BTreeSet<PathBuf>)> = targets
        .iter()
        .map(|t| {
            let real = t.inputs.iter().filter_map(|p| p.canonicalize().ok());
            let named = t.inputs.iter().map(|p| world::normalize(p));
            (t, named.chain(real).collect())
        })
        .collect();
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for file in files {
        let name = file.to_string_lossy().replace('\\', "/");
        let path = world::normalize(&root.join(file));
        let real = real_root.as_ref().map(|r| world::normalize(&r.join(file)));
        let is = |p: &Path| p == path || Some(p) == real.as_deref();
        let within = |p: &Path, dir: &Path| {
            p.starts_with(root.join(dir))
                || real_root
                    .as_ref()
                    .is_some_and(|r| p.starts_with(r.join(dir)))
        };
        let mut fed = if path.is_dir() {
            having(&inputs, |p| within(p, file))
        } else {
            having(&inputs, is)
        };
        if fed.is_empty() && !path.exists() {
            fed = read_at_the_root(&root, targets, &name);
            let mut dir = file.parent();
            while let Some(d) = dir.filter(|d| fed.is_empty() && !d.as_os_str().is_empty()) {
                fed = having(&inputs, |p| within(p, d));
                dir = d.parent();
            }
        }
        for t in fed {
            out.entry(t.id.clone()).or_default().insert(name.clone());
        }
    }
    out
}

/// The targets whose adapter reads `name` at the repository root when it
/// is there, and the services it could be part of: any, for a manifest or a
/// lockfile, else those with code of their own at the root.
fn read_at_the_root<'a>(root: &Path, targets: &'a [Target], name: &str) -> Vec<&'a Target> {
    let readers = [
        (cargo::PREFIX, cargo::ROOT_INPUTS),
        (npm::PREFIX, npm::ROOT_INPUTS),
        (components::PREFIX, components::LOCKFILES),
    ];
    let at_the_root = |t: &Target| {
        let mut files = t.inputs.iter().filter(|p| p.parent() == Some(root));
        files.any(|p| {
            !services::is_package_file(&p.file_name().unwrap_or_default().to_string_lossy())
        })
    };
    let reads = |t: &Target| {
        readers
            .iter()
            .any(|(prefix, files)| t.id.starts_with(prefix) && files.contains(&name))
            || (t.id.starts_with(services::SERVICE)
                && (services::is_package_file(name) || (!name.contains('/') && at_the_root(t))))
    };
    targets.iter().filter(|t| reads(t)).collect()
}

fn having<'a>(
    inputs: &[(&'a Target, BTreeSet<PathBuf>)],
    fits: impl Fn(&Path) -> bool,
) -> Vec<&'a Target> {
    inputs
        .iter()
        .filter(|(_, i)| i.iter().any(|p| fits(p)))
        .map(|(t, _)| *t)
        .collect()
}

/// The targets whose part of `spul.toml` differs from the base's, with
/// the table that does. A base file that does not read as today's Spul
/// reads it counts as one with nothing in it.
fn changed_by_config(
    root: &Path,
    targets: &[Target],
    now: &Config,
    edits: &Edits,
    owner: &BTreeMap<String, usize>,
) -> Vec<(String, String)> {
    let text = edits.config.as_deref().unwrap_or_default();
    let then: Config = toml::from_str(text).unwrap_or_default();
    let mut out = Vec::new();
    for t in targets {
        if now.build.targets.get(&t.id) != then.build.targets.get(&t.id) {
            let table = format!("spul.toml [build.targets.{:?}]", t.id);
            out.push((t.id.clone(), table));
        }
    }

    out.extend(services::changed(&now.services(), &then.services()));

    let known = owner.keys().cloned().collect();
    let base = world::targets(root, &then.world.unwrap_or_default(), &known).unwrap_or_default();
    for t in targets.iter().filter(|t| world::is_world(&t.id)) {
        if !base.contains(t) {
            out.push((t.id.clone(), "spul.toml [world]".into()));
        }
    }

    let components = |text: &str| -> toml::Table {
        toml::from_str::<toml::Table>(text)
            .ok()
            .and_then(|mut t| t.remove("components"))
            .and_then(|c| c.try_into().ok())
            .unwrap_or_default()
    };
    let current = std::fs::read_to_string(root.join("spul.toml")).unwrap_or_default();
    let (now, then) = (components(&current), components(text));
    for (name, decl) in &now {
        if then.get(name) != Some(decl) {
            out.push((
                format!("{}{name}", components::PREFIX),
                format!("spul.toml [components.{name}]"),
            ));
        }
    }
    out
}
