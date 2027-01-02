//! The build driver: joins every adapter's targets into one hashed graph,
//! builds, and runs tests, skipping a node whose hash and last result are
//! unchanged.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use spul_protocol::{
    codes::ErrorCode,
    protocol::{
        BuildRunParams, ItemOutcome, Outcome, RunItem, RunResult, Selection, SnapshotKey,
        TestRunParams,
    },
    services::{Database, Service, ServicesConfig, Slice},
    tool::{ToolError, ToolResult},
    world::{snapshot_inputs, ClockDecl, Device, World},
};

use crate::cargo::Cargo;
use crate::components::Components;
use crate::graph::Graph;
use crate::lead::Lead;
use crate::npm::Npm;
use crate::pick::{self, Language, Names, Pick};
use crate::python::Python;
use crate::ruby::Ruby;
use crate::{files, services, world, BuildAdapter, Commands, Target};

/// What one build or test call did.
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub outcome: Outcome,
    pub items: Vec<RunItem>,
}

impl Report {
    /// Fail if anything failed, else tool error if Spul itself failed
    /// anywhere, else pass.
    pub fn from_items(items: Vec<RunItem>) -> Report {
        let any = |o| items.iter().any(|i| i.outcome == o);
        let outcome = if any(ItemOutcome::Fail) {
            Outcome::Fail
        } else if any(ItemOutcome::ToolError) {
            Outcome::ToolError
        } else {
            Outcome::Pass
        };
        Report { outcome, items }
    }

    pub fn into_result(self, run: impl Into<String>) -> RunResult {
        RunResult {
            outcome: self.outcome,
            run: run.into(),
            items: self.items,
            bytes: None,
            handles: None,
            error_code: None,
            reason: None,
        }
    }
}

pub struct Driver {
    root: PathBuf,
    state_dir: PathBuf,
    pub(crate) adapters: Vec<Box<dyn BuildAdapter>>,
    /// The commands the adapters run.
    pub(crate) commands: Commands,
}

/// The `SPUL_URL` tests in a copy without a daemon get: nothing listens
/// there.
pub const NO_DAEMON: &str = "ws://127.0.0.1:1";

/// `1` where a daemon records tapes, and for all it runs (`spec/agents.md`,
/// "Capabilities").
const RECORD_TAPES: &str = "SPUL_RECORD_TAPES";

/// Which targets a test run is for: terms with commas between them. A target
/// is kept when its id contains any of them, and none that starts with `!`.
/// With only terms that start with `!`, everything else is kept, so parts
/// such as `cargo:` and `!cargo:` leave nothing out between them.
struct Filter<'a> {
    keep: Vec<&'a str>,
    drop: Vec<&'a str>,
}

impl<'a> Filter<'a> {
    fn new(filter: &'a str) -> Self {
        let terms = filter.split(',').map(str::trim);
        let (drop, keep): (Vec<_>, Vec<_>) = terms
            .filter(|t| !t.is_empty())
            .partition(|t| t.starts_with('!'));
        let drop = drop.into_iter().map(|t| t[1..].trim());
        Filter {
            keep,
            drop: drop.filter(|t| !t.is_empty()).collect(),
        }
    }

    /// Whether it keeps a node of the build graph, whose targets are tested
    /// together.
    fn keeps<'m>(&self, members: impl Iterator<Item = &'m str> + Clone) -> bool {
        let any = |terms: &[&str]| members.clone().any(|m| terms.iter().any(|t| m.contains(t)));
        (self.keep.is_empty() || any(&self.keep)) && !any(&self.drop)
    }

    /// Whether the static checks of the targets it keeps run: they do unless
    /// it leaves out `check:`, which their names start with.
    fn keeps_checks(&self) -> bool {
        !self.drop.iter().any(|t| "check:".contains(t))
    }

    /// Whether the static checks that are of no one target run: they do
    /// unless it names what to keep, so that the parts a run is split into
    /// leave them to the one that is the rest.
    fn keeps_shared_checks(&self) -> bool {
        self.keep.is_empty() && self.keeps_checks()
    }
}

impl Driver {
    /// A driver with no adapters, keeping its state in `target/spul`.
    pub fn new(root: impl Into<PathBuf>) -> Driver {
        let root = root.into();
        Driver {
            state_dir: root.join("target").join("spul"),
            root,
            adapters: Vec::new(),
            commands: Commands::default(),
        }
    }

    /// A driver with an adapter for each ecosystem found at the root: Cargo
    /// for a `Cargo.toml`, npm for any JavaScript project at or below the
    /// root, Python for any `pyproject.toml` project there and Ruby for any
    /// `Gemfile`. The components
    /// adapter is always there, as `spul.toml` may declare one later.
    pub fn for_repo(root: impl Into<PathBuf>) -> Driver {
        Driver::new(root).with_adapters_found()
    }

    /// A driver for a copy of this one's repository at `root`. Stopping
    /// this one stops what that one runs too. What that one runs is led to
    /// the copy where the environment names this repository, or one of the
    /// other `places` that were copied, and to `daemon`, by its URL, or to
    /// none: one that serves this repository would not show it the copy.
    /// It records no tapes: what runs in a copy may be broken on purpose, and
    /// recording asks the real services.
    pub fn for_copy(
        &self,
        root: &Path,
        places: &[(PathBuf, PathBuf)],
        daemon: Option<&str>,
    ) -> Driver {
        let lead = self.lead_to(root, places, daemon);
        let mut driver = Driver::new(root);
        driver.commands = self.commands.apart(lead);
        driver.with_adapters_found()
    }

    fn lead_to(&self, root: &Path, places: &[(PathBuf, PathBuf)], daemon: Option<&str>) -> Lead {
        Lead::new(&self.root, root, places)
            .set("SPUL_URL", daemon.unwrap_or(NO_DAEMON))
            .set(RECORD_TAPES, "")
    }

    /// The driver of a daemon that serves the copy at `root`. It is led as
    /// [`Driver::for_copy`]'s is, and stopping it stops nothing else: the
    /// daemon does when it goes, and this one may go on.
    pub fn for_daemon_of_copy(&self, root: &Path, places: &[(PathBuf, PathBuf)]) -> Driver {
        let lead = self.lead_to(root, places, None);
        let mut driver = Driver::new(root);
        driver.commands = Commands::default().apart(lead);
        driver.with_adapters_found()
    }

    /// The variables of this process that name another repository this
    /// driver's is a copy of, naming the copy: for what is started without
    /// this driver. None for one that is no copy.
    pub fn led(&self) -> BTreeMap<String, String> {
        self.commands.led()
    }

    fn with_adapters_found(self) -> Driver {
        let mut driver = self;
        let root = driver.root.clone();
        if root.join("Cargo.toml").is_file() {
            driver = driver.with_adapter(Cargo::new(&root));
        }
        let npm = Npm::new(&root);
        if npm.has_projects() {
            driver = driver.with_adapter(npm);
        }
        let python = Python::new(&root);
        if python.has_projects() {
            driver = driver.with_adapter(python);
        }
        let ruby = Ruby::new(&root);
        if ruby.has_projects() {
            driver = driver.with_adapter(ruby);
        }
        // It reads its table each time, and a daemon's driver outlives the
        // edit that adds the first component.
        driver.with_adapter(Components::new(&root))
    }

    pub fn with_adapter(mut self, mut adapter: impl BuildAdapter + 'static) -> Driver {
        adapter.run_among(self.commands.clone());
        self.adapters.push(Box::new(adapter));
        self
    }

    pub fn with_state_dir(mut self, dir: impl Into<PathBuf>) -> Driver {
        self.state_dir = dir.into();
        self
    }

    /// Stops the commands its adapters run, with all they started, and runs
    /// no more. A build or test they were part of ends as a tool error.
    /// Returns once they have gone, or have been killed: after six seconds
    /// or so at most.
    pub fn stop(&self) {
        self.commands.stop();
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The key of snapshot `name` for a test with this device, clock,
    /// seed, headers and cookies: the setup hash is the hash of the snapshot's node.
    pub fn snapshot_key(
        &self,
        name: &str,
        device: Option<&Device>,
        clock: Option<&ClockDecl>,
        seed: Option<u32>,
        headers: Option<&BTreeMap<String, String>>,
        cookies: Option<&BTreeMap<String, String>>,
    ) -> ToolResult<SnapshotKey> {
        let world = self.config()?.world.unwrap_or_default();
        let decl = world
            .snapshots
            .as_ref()
            .and_then(|s| s.get(name))
            .ok_or_else(|| {
                ToolError::Internal(format!(
                    "spul.toml: [world.snapshots] declares no snapshot {name}"
                ))
            })?;
        let graph = self.graph()?;
        let node = graph
            .node_of(&format!("{}{name}", world::SNAPSHOT))
            .ok_or_else(|| ToolError::Internal(format!("no graph node for snapshot {name}")))?;
        Ok(SnapshotKey {
            name: name.to_string(),
            setup: decl.setup.clone(),
            inputs: snapshot_inputs(&node.hash, device, clock, seed, headers, cookies),
        })
    }

    /// The dependency hash of the code of slice `name`, which a tape's
    /// provenance names as what answered.
    pub fn slice_code(&self, name: &str) -> ToolResult<String> {
        let graph = self.graph()?;
        let node = graph.node_of(&format!("{}{name}", services::SLICE));
        let node = node.ok_or_else(|| {
            ToolError::Internal(format!("spul.toml: [slices] declares no slice {name}"))
        })?;
        Ok(node.hash.clone())
    }

    /// The names of the adapters in use.
    pub fn adapters(&self) -> Vec<&str> {
        self.adapters.iter().map(|a| a.name()).collect()
    }

    /// Every adapter's targets, hashed into one graph.
    pub fn graph(&self) -> ToolResult<Graph> {
        Ok(self.plan()?.0)
    }

    /// Builds the named targets, or every target; with a `filter`, those of
    /// them it keeps, as [`Filter`] reads it, and all they depend on. One that is as its last
    /// build from the same inputs left it is skipped, where its adapter can
    /// tell.
    pub fn build(&self, params: &BuildRunParams) -> ToolResult<Report> {
        let (graph, owner) = self.plan()?;
        let targets: Vec<String> = match &params.targets {
            Some(named) => {
                // World nodes are known but have nothing to build.
                let known = |t: &str| owner.contains_key(t) || graph.node_of(t).is_some();
                if let Some(t) = named.iter().find(|t| !known(t)) {
                    return Err(ToolError::Internal(format!("no target named {t}")));
                }
                named.clone()
            }
            None => graph.nodes().flat_map(|n| n.members.clone()).collect(),
        };
        let targets: Vec<String> = targets
            .into_iter()
            .filter(|t| owner.contains_key(t))
            .collect();
        let targets = match &params.filter {
            Some(filter) => {
                kept_with_deps(&graph, &self.opened(&graph, &owner)?, &targets, filter)?
                    .into_iter()
                    .filter(|t| owner.contains_key(t))
                    .collect()
            }
            None => targets,
        };
        let mut items = Vec::new();
        for ((_, i), mine) in in_turns(&graph, &owner, &targets) {
            let adapter = &self.adapters[i];
            let hashes: Vec<&str> = mine
                .iter()
                .map(|t| graph.node_of(t).map_or("", |n| n.hash.as_str()))
                .collect();
            match adapter.build_hashed(&mine, &hashes) {
                Ok(found) => items.extend(found),
                Err(e) => items.extend(mine.iter().map(|t| tool_error(t, &e))),
            }
        }
        Ok(Report::from_items(items))
    }

    /// Runs tests. `all` runs every test; `affected` skips each node whose
    /// hash is unchanged since a run where all its tests passed and none was
    /// a tool error. `filter` picks the targets, as [`Filter`] reads it. `all` also
    /// builds what it tests anew.
    ///
    /// Tests run in two waves, cheapest evidence first: those that need no
    /// world, then those that run in the `[world]`, which drive an app end
    /// to end. Under `affected`, a node of the second wave is not run when
    /// it depends on a node whose tests failed in the first: its items are
    /// skipped with the failure as the reason, so one cause reads as one
    /// failure. A tool error blocks nothing, as it says nothing of the code.
    /// `all`, the check before a merge, runs everything whatever fails.
    ///
    /// `files`, `name` and the selection `failed` pick some of the targets'
    /// tests. Such a run builds only what has changed, runs no static check,
    /// and reports nothing of the other tests. A target whose picked tests
    /// pass has not passed by that; one that fails has failed.
    ///
    /// Tests in the world can open what another package builds, so that is
    /// built first, unless it is as its last build left it. Tests of an app
    /// that does not build fail, with that as the reason.
    pub fn test(&self, params: &TestRunParams) -> ToolResult<Report> {
        let filter = Filter::new(params.filter.as_deref().unwrap_or_default());
        let (graph, owner) = self.plan()?;
        let mut results = self.load();
        let picking = self.picking(params, &results, &owner)?;
        // What the filter keeps, by adapter.
        let mut kept: BTreeMap<usize, Vec<String>> = BTreeMap::new();
        // What each node reports, in dependency order: its remembered
        // items when it is skipped, else the slot its run fills in.
        let mut slots: Vec<Option<Vec<RunItem>>> = Vec::new();
        // The nodes to run, by wave and adapter, each with the slot it
        // fills.
        let mut waves: [Wave; 2] = Default::default();
        for node in graph.nodes() {
            // A world node has no tests; it reruns its dependents' instead.
            let Some(adapter) = node.members.iter().find_map(|m| owner.get(m)).copied() else {
                continue;
            };
            if !filter.keeps(node.members.iter().map(String::as_str)) {
                continue;
            }
            if picking.as_ref().is_some_and(|p| p.of(node).is_none()) {
                continue;
            }
            for member in &node.members {
                if let Some(owner) = owner.get(member) {
                    kept.entry(*owner).or_default().push(member.clone());
                }
            }
            if params.selection == Selection::Affected {
                if let Some(last) = results
                    .nodes
                    .get(&node.id)
                    .filter(|r| r.hash == node.hash && r.passed())
                {
                    let reason = format!("unchanged at {}; passed last run", node.hash);
                    slots.push(Some(
                        last.items
                            .iter()
                            .filter(|i| picking.as_ref().map_or(true, |p| p.names.fit(&i.name)))
                            .map(|i| RunItem {
                                name: i.name.clone(),
                                outcome: ItemOutcome::Skipped,
                                reason: Some(reason.clone()),
                                error_code: None,
                            })
                            .collect(),
                    ));
                    continue;
                }
            }
            let wave = usize::from(node.deps.iter().any(|d| d == world::TABLE));
            waves[wave]
                .entry(adapter)
                .or_default()
                .push((slots.len(), node));
            slots.push(None);
        }
        if kept.is_empty() {
            if let Some(picking) = &picking {
                return Err(picking.found_nothing(&results));
            }
            if let Some(named) = &params.filter {
                return Err(keeps_nothing(named));
            }
        }
        let mut tested = Vec::new();
        // Whose tests could not be picked from, with the slot that says so.
        let mut unpicked: Vec<usize> = Vec::new();
        // The nodes whose tests failed in this run, with the first that did.
        let mut failed: BTreeMap<String, String> = BTreeMap::new();
        for mut runs in waves {
            if params.selection == Selection::Affected {
                let blocked = below(&graph, &failed);
                for nodes in runs.values_mut() {
                    nodes.retain(|(slot, node)| {
                        let Some(by) = blocked.get(node.id.as_str()) else {
                            return true;
                        };
                        let mut items = results.block(node, by, &failed);
                        if let Some(picking) = &picking {
                            items.retain(|i| picking.names.fit(&i.name));
                        }
                        slots[*slot] = Some(items);
                        false
                    });
                }
                runs.retain(|_, nodes| !nodes.is_empty());
            }
            let nodes = runs.values().flatten().map(|(_, node)| *node);
            let unbuilt = self.build_opened(&graph, &owner, nodes)?;
            for nodes in runs.values_mut() {
                nodes.retain(|(slot, node)| {
                    let Some(item) = unbuilt.get(&node.id) else {
                        return true;
                    };
                    results.nodes.remove(&node.id);
                    results.blocked.remove(&node.id);
                    // All of its tests are then what failed last.
                    let whole = vec![node.id.clone()];
                    results.failing.insert(node.id.clone(), whole);
                    slots[*slot] = Some(vec![item.clone()]);
                    false
                });
            }
            runs.retain(|_, nodes| !nodes.is_empty());
            // Each adapter gets all its nodes at once, so a tool that can
            // share one build and one pool of workers across them does, and
            // the adapters run side by side: Rust tests and npm tests do not
            // wait on each other.
            let ran: Vec<_> = std::thread::scope(|scope| {
                let running: Vec<_> = runs
                    .into_iter()
                    .map(|(index, nodes)| {
                        let adapter = &*self.adapters[index];
                        // A world node can share a cycle with a target; only
                        // the adapter's own targets go to it.
                        let owned: Vec<Vec<String>> = nodes
                            .iter()
                            .map(|(_, n)| {
                                n.members
                                    .iter()
                                    .filter(|m| owner.get(m.as_str()) == Some(&index))
                                    .cloned()
                                    .collect()
                            })
                            .collect();
                        if params.selection == Selection::All && picking.is_none() {
                            owned.iter().for_each(|n| adapter.build_again(n));
                        }
                        let hashes: Vec<String> =
                            nodes.iter().map(|(_, n)| n.hash.clone()).collect();
                        let picks: Option<Vec<Pick>> = picking
                            .as_ref()
                            .map(|p| nodes.iter().filter_map(|(_, n)| p.of(n)).collect());
                        let handle = scope.spawn(move || {
                            let members: Vec<&[String]> = owned.iter().map(Vec::as_slice).collect();
                            let hashes: Vec<&str> = hashes.iter().map(String::as_str).collect();
                            if let Some(picks) = picks {
                                let nodes = members.iter().zip(&hashes).zip(&picks);
                                return nodes
                                    .map(|((m, hash), pick)| {
                                        // All of them is as without a pick.
                                        if *pick == Pick::default() {
                                            let mut ran = adapter.test_timed_nodes(&[*m], &[*hash]);
                                            return ran.remove(0);
                                        }
                                        (adapter.test_picked(m, hash, pick), None)
                                    })
                                    .collect();
                            }
                            adapter.test_timed_nodes(&members, &hashes)
                        });
                        (adapter, nodes, handle)
                    })
                    .collect();
                running
                    .into_iter()
                    .map(|(adapter, nodes, handle)| {
                        let found = handle.join().unwrap_or_else(|_| {
                            nodes
                                .iter()
                                .map(|_| {
                                    let why = format!("the {} adapter panicked", adapter.name());
                                    (Err(ToolError::Internal(why)), None)
                                })
                                .collect()
                        });
                        (adapter, nodes, found)
                    })
                    .collect()
            });
            for (adapter, nodes, found) in ran {
                let mut found = found.into_iter();
                for (slot, node) in nodes {
                    let (mut found, took) = found.next().unwrap_or_else(|| {
                        let why = format!("{} gave no result for {}", adapter.name(), node.id);
                        (Err(ToolError::Internal(why)), None)
                    });
                    if let Ok(found) = &mut found {
                        found.iter_mut().for_each(take_code);
                        if let Some(i) = found.iter().find(|i| i.outcome == ItemOutcome::Fail) {
                            failed.insert(node.id.clone(), i.name.clone());
                        }
                    }
                    if let Some(picking) = &picking {
                        if matches!(found, Err(ToolError::NotImplemented(_))) {
                            unpicked.push(slot);
                        } else {
                            tested.push((node.id.clone(), node.hash.clone()));
                        }
                        let found = found.unwrap_or_else(|e| vec![tool_error(&node.id, &e)]);
                        if !unpicked.contains(&slot) {
                            results.picked(node, &found, picking.of(node).as_ref());
                        }
                        slots[slot] = Some(found);
                        continue;
                    }
                    results.blocked.remove(&node.id);
                    let failing = results.failing.entry(node.id.clone()).or_default();
                    *failing = match &found {
                        Ok(found) => failures(found),
                        Err(_) => vec![node.id.clone()],
                    };
                    slots[slot] = Some(match found {
                        Ok(found) => {
                            results.nodes.insert(
                                node.id.clone(),
                                NodeResult {
                                    hash: node.hash.clone(),
                                    items: found.clone(),
                                    millis: took.map(|t| t.as_millis() as u64),
                                },
                            );
                            found
                        }
                        Err(e) => {
                            results.nodes.remove(&node.id);
                            vec![tool_error(&node.id, &e)]
                        }
                    });
                    tested.push((node.id.clone(), node.hash.clone()));
                }
            }
        }
        // That a target's tests cannot be picked from matters only where the
        // picked ones may be there: nothing else has them, or its files or
        // what failed in it were asked for.
        if picking.as_ref().is_some_and(Picking::names_targets) {
            unpicked.clear();
        }
        let others = slots.iter().enumerate();
        let mut others = others.filter(|(slot, _)| !unpicked.contains(slot));
        if others.any(|(_, items)| items.as_ref().is_some_and(|i| !i.is_empty())) {
            unpicked.iter().for_each(|slot| slots[*slot] = None);
        }
        let mut items: Vec<RunItem> = slots.into_iter().flatten().flatten().collect();
        // A result only counts for the content it ran against: forget any
        // node whose inputs moved while the tests ran.
        if !tested.is_empty() {
            self.adapters.iter().for_each(|a| a.look_again());
            let after = self.graph().ok();
            for (id, hash) in tested {
                let same = after
                    .as_ref()
                    .and_then(|g| g.node(&id))
                    .is_some_and(|n| n.hash == hash);
                if !same {
                    results.nodes.remove(&id);
                }
            }
        }
        self.save(&results)?;
        if let Some(picking) = &picking {
            picking.narrow(&mut items);
            if items.is_empty() {
                return Err(picking.found_nothing(&results));
            }
            return Ok(Report::from_items(items));
        }
        // Testing all of a target checks it too.
        if params.selection == Selection::All && filter.keeps_checks() {
            for (index, adapter) in self.adapters.iter().enumerate() {
                let mut found = Vec::new();
                if let Some(targets) = kept.get(&index) {
                    found.push(adapter.check_targets(targets));
                }
                if filter.keeps_shared_checks() {
                    found.push(adapter.check());
                }
                for found in found {
                    match found {
                        Ok(found) => items.extend(found),
                        Err(e) => items.push(tool_error(&format!("check: {}", adapter.name()), &e)),
                    }
                }
            }
        }
        Ok(Report::from_items(items))
    }

    /// What CI runs: build everything not built yet, then test everything,
    /// ignoring the graph's skips and building anew what is tested.
    pub fn ci(&self) -> ToolResult<Report> {
        let mut items = self.build(&BuildRunParams::default())?.items;
        items.extend(
            self.test(&TestRunParams {
                selection: Selection::All,
                ..Default::default()
            })?
            .items,
        );
        Ok(Report::from_items(items))
    }

    /// What `params` picks of the targets' tests, if it picks any.
    fn picking(
        &self,
        params: &TestRunParams,
        results: &Results,
        owner: &BTreeMap<String, usize>,
    ) -> ToolResult<Option<Picking>> {
        let failed = params.selection == Selection::Failed;
        if params.files.is_none() && params.name.is_none() && !failed {
            return Ok(None);
        }
        let mut picking = Picking {
            targets: None,
            files: None,
            names: params.name.clone().map_or(Names::Any, Names::Containing),
            failing: failed.then(|| results.failing.clone()),
        };
        // A whole name says whose test it is.
        let package = params.name.as_deref().and_then(|n| n.split_once("::"));
        let of_package = package.map(|(package, _)| -> BTreeSet<String> {
            let ids = owner.keys().filter(|id| {
                *id == package || id.split_once(':').is_some_and(|(_, name)| name == package)
            });
            ids.cloned().collect()
        });
        picking.targets = of_package.filter(|ids| !ids.is_empty());
        if let Some(files) = &params.files {
            // A directory can be in a project of each language.
            let mut places: BTreeMap<Language, Vec<(String, PathBuf)>> = BTreeMap::new();
            for adapter in &self.adapters {
                let of = places.entry(adapter.language()).or_default();
                of.extend(adapter.places()?);
            }
            let root = world::normalize(&self.root);
            let mut by_target: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
            for file in files {
                let path = world::normalize(&root.join(file));
                let no_tests = |why: &str| {
                    Err(ToolError::known(
                        ErrorCode::NoTests,
                        format!("{file} {why}"),
                    ))
                };
                if !path.starts_with(&root) {
                    return no_tests("is outside the repository");
                }
                if !path.exists() {
                    return no_tests("is not in the repository");
                }
                let of_path = places.iter().filter(|(l, _)| l.can_be(&path));
                let targets: BTreeSet<&str> = of_path
                    .flat_map(|(_, places)| pick::at(places, &path))
                    .collect();
                if targets.is_empty() {
                    return no_tests("is in no project whose tests Spul can pick from");
                }
                for target in targets {
                    let files = by_target.entry(target.to_owned()).or_default();
                    files.push(path.clone());
                }
            }
            picking.files = Some(by_target);
        }
        Ok(Some(picking))
    }

    /// What the tests of each node in the world can open that a package
    /// builds: what a fixture serves, and the services. Not all of these are
    /// edges of the graph. A service's node goes by its sources, and an edge to
    /// a package that depends on the tests' own would make one node of both.
    pub(crate) fn opened(
        &self,
        graph: &Graph,
        owner: &BTreeMap<String, usize>,
    ) -> ToolResult<Opened> {
        let in_world = |n: &&crate::graph::Node| n.deps.iter().any(|d| d == world::TABLE);
        let nodes: Vec<_> = graph.nodes().filter(in_world).collect();
        let mut opened = Opened::new();
        if nodes.is_empty() {
            return Ok(opened);
        }
        let config = self.config()?;
        let table = config.world.clone().unwrap_or_default();
        let known: BTreeSet<String> = owner.keys().cloned().collect();
        let served = world::targets(&self.root, &table, &known)?;
        for node in nodes {
            let mut targets = BTreeSet::new();
            for member in node.members.iter().filter(|m| owner.contains_key(*m)) {
                let used = world::used_by(&table, member);
                let used = served.iter().filter(|t| used.contains(&t.id));
                targets.extend(used.flat_map(|t| t.deps.iter().cloned()));
                let slices = services::used_by(&table, &config.services(), member)?;
                for package in services::packages(&self.root, &config.services(), &slices, &known) {
                    match package {
                        services::Package::Built(id) => {
                            targets.insert(id);
                        }
                        services::Package::Source(id) => {
                            let its = graph.node_of(&id);
                            let deps = its.iter().flat_map(|n| &n.deps).cloned();
                            targets.extend(deps.filter(|d| graph.node(d).is_some()));
                        }
                    }
                }
            }
            let of = targets
                .iter()
                .filter_map(|t| graph.node(t).or(graph.node_of(t)));
            let of = of.map(|n| n.id.clone()).filter(|id| *id != node.id);
            opened.insert(node.id.clone(), of.collect());
        }
        Ok(opened)
    }

    /// Builds what the tests of those of `nodes` in the world run on that
    /// testing them does not build: what they can open and what they depend
    /// on, where the adapter [leaves output](BuildAdapter::leaves_output).
    /// Gives what to report of each node that cannot be tested, as one of
    /// those did not build.
    fn build_opened<'n>(
        &self,
        graph: &Graph,
        owner: &BTreeMap<String, usize>,
        nodes: impl Iterator<Item = &'n crate::graph::Node>,
    ) -> ToolResult<BTreeMap<String, RunItem>> {
        let in_world = |n: &&crate::graph::Node| n.deps.iter().any(|d| d == world::TABLE);
        let nodes: Vec<_> = nodes.filter(in_world).collect();
        if nodes.is_empty() {
            return Ok(BTreeMap::new());
        }
        let opened = self.opened(graph, owner)?;
        // Each node, and all that its tests run on.
        let needs: Vec<(&crate::graph::Node, BTreeSet<&str>)> = nodes
            .into_iter()
            .map(|node| {
                let mut needs: BTreeSet<&str> = node.deps.iter().map(String::as_str).collect();
                needs.extend(
                    opened
                        .get(&node.id)
                        .into_iter()
                        .flatten()
                        .map(String::as_str),
                );
                let order: Vec<_> = graph.nodes().collect();
                for below in order.into_iter().rev() {
                    if needs.contains(below.id.as_str()) {
                        needs.extend(below.deps.iter().map(String::as_str));
                    }
                }
                // What builds last is the node's own package, by testing it.
                needs.remove(node.id.as_str());
                (node, needs)
            })
            .collect();
        let wanted: BTreeSet<&str> = needs.iter().flat_map(|(_, needs)| needs).copied().collect();
        let members = wanted.iter().filter_map(|id| graph.node(id));
        let members = members.flat_map(|node| &node.members);
        let leaves = |t: &&String| {
            let index = owner.get(*t);
            index.is_some_and(|i| self.adapters[*i].leaves_output())
        };
        let targets: Vec<String> = members.filter(leaves).cloned().collect();
        // What each node that did not build said.
        let mut unbuilt: BTreeMap<&str, RunItem> = BTreeMap::new();
        for ((_, index), mine) in in_turns(graph, owner, &targets) {
            let hash = |t: &String| graph.node_of(t).map_or("", |n| n.hash.as_str());
            let hashes: Vec<&str> = mine.iter().map(hash).collect();
            let items = match self.adapters[index].build_hashed(&mine, &hashes) {
                Ok(items) => items,
                Err(e) => mine.iter().map(|t| tool_error(t, &e)).collect(),
            };
            for item in items {
                let failed = matches!(item.outcome, ItemOutcome::Fail | ItemOutcome::ToolError);
                if let Some(node) = graph.node_of(&item.name).filter(|_| failed) {
                    unbuilt.entry(&node.id).or_insert(item);
                }
            }
        }
        let report = |(node, needs): &(&crate::graph::Node, BTreeSet<&str>)| {
            // In dependency order: what failed first is the cause.
            let mut failed = graph.nodes().filter(|n| needs.contains(n.id.as_str()));
            let item = failed.find_map(|n| unbuilt.get(n.id.as_str()))?;
            let why = item.reason.as_deref().unwrap_or("its build failed");
            let item = RunItem {
                name: node.id.clone(),
                reason: Some(format!("{} did not build: {why}", item.name)),
                ..item.clone()
            };
            Some((node.id.clone(), item))
        };
        Ok(needs.iter().filter_map(report).collect())
    }

    /// The graph, and which adapter owns each target.
    pub(crate) fn plan(&self) -> ToolResult<(Graph, BTreeMap<String, usize>)> {
        let (targets, owner) = self.targets()?;
        Ok((Graph::new(&self.root, &targets)?, owner))
    }

    /// Every target as `spul.toml` configures it, the world's included,
    /// and which adapter owns each of the adapters' own.
    pub(crate) fn targets(&self) -> ToolResult<(Vec<Target>, BTreeMap<String, usize>)> {
        let mut targets = Vec::new();
        let mut owner = BTreeMap::new();
        // Side by side: each asks its own tools what they are, and they do not
        // wait on each other.
        let found: Vec<_> = std::thread::scope(|scope| {
            let looking: Vec<_> = self
                .adapters
                .iter()
                .map(|adapter| (adapter, scope.spawn(|| adapter.targets())))
                .collect();
            looking
                .into_iter()
                .map(|(adapter, looking)| {
                    looking.join().unwrap_or_else(|_| {
                        let why = format!("the {} adapter panicked", adapter.name());
                        Err(ToolError::Internal(why))
                    })
                })
                .collect()
        });
        for (i, found) in found.into_iter().enumerate() {
            for t in found? {
                owner.insert(t.id.clone(), i);
                targets.push(t);
            }
        }
        let config = self.config()?;
        let world = config.world.as_ref();
        let services = services::targets(&self.root, &config.services(), world, &targets)?;
        targets.extend(services);
        if config.uses_world() {
            let known: BTreeSet<String> = owner.keys().cloned().collect();
            let world = config.world.clone().unwrap_or_default();
            targets.extend(world::targets(&self.root, &world, &known)?);
        }
        let recording = std::env::var_os(RECORD_TAPES).is_some_and(|v| v == "1");
        config.apply(&self.root, &mut targets, recording)?;
        Ok((targets, owner))
    }

    pub(crate) fn config(&self) -> ToolResult<Config> {
        Config::read(&self.root)
    }

    fn results_path(&self) -> PathBuf {
        self.state_dir.join("test-results.json")
    }

    /// Unreadable or missing results mean nothing is known: run everything.
    pub(crate) fn load(&self) -> Results {
        let mut results: Results = std::fs::read_to_string(self.results_path())
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        // Results saved before such a test had an outcome of its own.
        let items = results.nodes.values_mut().flat_map(|n| &mut n.items);
        for item in items.filter(|i| i.outcome == ItemOutcome::Skipped) {
            if let Some(why) = item.reason.as_deref().and_then(crate::junit::could_not_run) {
                item.reason = (!why.is_empty()).then(|| why.to_owned());
                item.outcome = ItemOutcome::ToolError;
            }
        }
        // Results saved before these were kept apart.
        for (id, node) in &results.nodes {
            if !results.failing.contains_key(id) {
                results.failing.insert(id.clone(), failures(&node.items));
            }
        }
        results
    }

    fn save(&self, results: &Results) -> ToolResult<()> {
        let io = |e: std::io::Error| ToolError::Internal(format!("cannot save test results: {e}"));
        std::fs::create_dir_all(&self.state_dir).map_err(io)?;
        let json =
            serde_json::to_vec_pretty(results).map_err(|e| ToolError::Internal(e.to_string()))?;
        // Write then rename, so an interrupted run never leaves half a file.
        let tmp = self
            .results_path()
            .with_extension(format!("json.{}.tmp", std::process::id()));
        std::fs::write(&tmp, json).map_err(io)?;
        std::fs::rename(&tmp, self.results_path()).map_err(io)
    }
}

/// What a run picks of the targets' tests.
struct Picking {
    /// The targets a whole name is of.
    targets: Option<BTreeSet<String>>,
    /// The files it names, by the targets whose tests they can have.
    files: Option<BTreeMap<String, Vec<PathBuf>>>,
    names: Names,
    /// What failed when it last ran, by node, where that is what to run.
    failing: Option<BTreeMap<String, Vec<String>>>,
}

impl Picking {
    /// Those of `node`, if it can have any.
    fn of(&self, node: &crate::graph::Node) -> Option<Pick> {
        if let Some(targets) = &self.targets {
            node.members.iter().find(|m| targets.contains(*m))?;
        }
        let files = match &self.files {
            None => Vec::new(),
            Some(files) => {
                let of = node.members.iter().filter_map(|m| files.get(m));
                let of: Vec<PathBuf> = of.flatten().cloned().collect();
                (!of.is_empty()).then_some(of)?
            }
        };
        let names = match &self.failing {
            None => self.names.clone(),
            Some(failing) => {
                let failing = failing.get(&node.id).filter(|f| !f.is_empty())?;
                if failing.iter().any(|name| pick::is_whole(name)) {
                    // Which of its tests would have failed is not known.
                    self.names.clone()
                } else {
                    let failing = failing.iter().filter(|name| self.names.fit(name));
                    let failing: Vec<String> = failing.cloned().collect();
                    (!failing.is_empty()).then_some(Names::Exactly(failing))?
                }
            }
        };
        Some(Pick { files, names })
    }

    /// Whether the targets it is for were asked for, and not looked through
    /// for a name.
    fn names_targets(&self) -> bool {
        self.targets.is_some() || self.files.is_some() || self.failing.is_some()
    }

    /// Leaves only the test whose whole name was given, if there is one:
    /// another's can start with it.
    fn narrow(&self, items: &mut Vec<RunItem>) {
        if let Names::Containing(name) = &self.names {
            if items.iter().any(|i| i.name == *name) {
                items.retain(|i| {
                    i.name == *name
                        || matches!(i.outcome, ItemOutcome::Fail | ItemOutcome::ToolError)
                            && pick::is_whole(&i.name)
                });
            }
        }
    }

    /// Why no test was picked.
    fn found_nothing(&self, results: &Results) -> ToolError {
        let files = self.files.iter().flat_map(|f| f.values().flatten());
        let mut why = match (&self.names, &self.failing) {
            (Names::Containing(name), None) => format!("no test's name contains {name:?}"),
            (Names::Containing(name), Some(_)) => {
                format!("no test whose name contains {name:?} failed when it last ran")
            }
            (_, Some(_)) => "no test failed when it last ran".into(),
            (_, None) => "there are no tests".into(),
        };
        if files.count() > 0 {
            why += " in the files named";
        }
        if let (Names::Containing(name), None) = (&self.names, &self.failing) {
            let known = results.nodes.values().flat_map(|n| &n.items);
            let near = pick::near(name, known.map(|i| i.name.as_str()));
            if !near.is_empty() {
                why += &format!(". The closest are {}", near.join(", "));
            }
        }
        ToolError::known(ErrorCode::NoTests, why)
    }
}

/// The names of the items that are no pass and no skip.
fn failures(items: &[RunItem]) -> Vec<String> {
    let failed = |i: &&RunItem| matches!(i.outcome, ItemOutcome::Fail | ItemOutcome::ToolError);
    items
        .iter()
        .filter(failed)
        .map(|i| i.name.clone())
        .collect()
}

/// By node in the world, the nodes of the packages whose build its tests can
/// open.
pub(crate) type Opened = BTreeMap<String, BTreeSet<String>>;

/// The nodes of one wave to run, by adapter, each with its slot in the
/// report.
type Wave<'a> = BTreeMap<usize, Vec<(usize, &'a crate::graph::Node)>>;

/// The targets a filter keeps, with everything they depend on, in the
/// graph's order.
fn kept_with_deps(
    graph: &Graph,
    opened: &Opened,
    targets: &[String],
    filter: &str,
) -> ToolResult<Vec<String>> {
    let terms = Filter::new(filter);
    let nodes: Vec<_> = graph.nodes().collect();
    let mut wanted: BTreeSet<&str> = nodes
        .iter()
        .filter(|n| n.members.iter().any(|m| targets.contains(m)))
        .filter(|n| terms.keeps(n.members.iter().map(String::as_str)))
        .map(|n| n.id.as_str())
        .collect();
    if wanted.is_empty() {
        return Err(keeps_nothing(filter));
    }
    let apps: Vec<&String> = wanted
        .iter()
        .filter_map(|id| opened.get(*id))
        .flatten()
        .collect();
    wanted.extend(apps.into_iter().map(String::as_str));
    // A node comes after all it depends on.
    for node in nodes.iter().rev() {
        if wanted.contains(node.id.as_str()) {
            wanted.extend(node.deps.iter().map(String::as_str));
        }
    }
    let wanted = nodes.iter().filter(|n| wanted.contains(n.id.as_str()));
    Ok(wanted.flat_map(|n| n.members.clone()).collect())
}

/// Nothing built or tested is not a pass.
fn keeps_nothing(filter: &str) -> ToolError {
    ToolError::Internal(format!("no target's name fits the filter {filter}"))
}

/// The nodes that depend on some of `failed`, each with those of them that
/// nothing else in `failed` explains: what failed below a failure is not a
/// cause of its own.
fn below<'a>(
    graph: &'a Graph,
    failed: &'a BTreeMap<String, String>,
) -> BTreeMap<&'a str, BTreeSet<&'a str>> {
    let mut out: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for node in graph.nodes() {
        let mut by = BTreeSet::new();
        for dep in &node.deps {
            match (out.get(dep.as_str()), failed.get_key_value(dep)) {
                (Some(further), _) => by.extend(further),
                (None, Some((id, _))) => {
                    by.insert(id.as_str());
                }
                (None, None) => {}
            }
        }
        if !by.is_empty() {
            out.insert(&node.id, by);
        }
    }
    out
}

/// What one watch step saw and did.
#[derive(Debug, Clone, PartialEq)]
pub struct WatchReport {
    /// Nodes whose hash changed since the last step, in dependency order.
    pub changed: Vec<String>,
    /// The rebuild of the changed nodes and their dependents.
    pub build: Report,
    /// The affected tests.
    pub test: Report,
}

/// What changed since the last accepted step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// Nodes whose hash changed, in dependency order.
    pub changed: Vec<String>,
    /// Every target of those nodes: what to rebuild. A node's hash covers
    /// its dependencies', so every dependent of a change is here too.
    pub targets: Vec<String>,
    /// Every node's hash when the change was seen.
    hashes: BTreeMap<String, String>,
}

/// `spul watch`: polls the graph, and when a hash moves, rebuilds the
/// changed targets and their dependents and reruns the affected tests.
///
/// [`Watcher::poll`] does the work with the driver. A caller that does it
/// elsewhere, such as through a daemon, asks [`Watcher::changes`] and calls
/// [`Watcher::accept`] once it has acted.
pub struct Watcher<'a> {
    driver: &'a Driver,
    seen: Option<BTreeMap<String, String>>,
}

impl<'a> Watcher<'a> {
    pub fn new(driver: &'a Driver) -> Watcher<'a> {
        Watcher { driver, seen: None }
    }

    /// What changed since the last accepted change, without acting on it.
    /// Before the first accept every node counts as changed. `None` when
    /// nothing changed.
    pub fn changes(&self) -> ToolResult<Option<Change>> {
        let graph = self.driver.graph()?;
        let changed: Vec<&crate::graph::Node> = graph
            .nodes()
            .filter(|n| self.seen.as_ref().and_then(|s| s.get(&n.id)) != Some(&n.hash))
            .collect();
        if changed.is_empty() && self.seen.is_some() {
            return Ok(None);
        }
        Ok(Some(Change {
            changed: changed.iter().map(|n| n.id.clone()).collect(),
            targets: changed.iter().flat_map(|n| n.members.clone()).collect(),
            hashes: graph
                .nodes()
                .map(|n| (n.id.clone(), n.hash.clone()))
                .collect(),
        }))
    }

    /// Marks `change` as handled: later steps compare against its hashes.
    /// An edit made after [`Watcher::changes`] saw `change` is not lost: the
    /// next call reports it.
    pub fn accept(&mut self, change: Change) {
        self.seen = Some(change.hashes);
    }

    /// One step. The first step treats every node as changed. Returns
    /// `None` when nothing changed.
    pub fn poll(&mut self) -> ToolResult<Option<WatchReport>> {
        let Some(change) = self.changes()? else {
            return Ok(None);
        };
        let build = self.driver.build(&BuildRunParams {
            targets: Some(change.targets.clone()),
            ..Default::default()
        })?;
        let test = self.driver.test(&TestRunParams {
            selection: Selection::Affected,
            filter: None,
            ..Default::default()
        })?;
        // Only now, so a step that fails is retried on the next poll.
        let changed = change.changed.clone();
        self.accept(change);
        Ok(Some(WatchReport {
            changed,
            build,
            test,
        }))
    }

    /// Polls every `interval` until `on_step` returns false. Steps where
    /// nothing changed are not reported.
    pub fn run(
        &mut self,
        interval: std::time::Duration,
        mut on_step: impl FnMut(ToolResult<WatchReport>) -> bool,
    ) {
        loop {
            let keep_going = match self.poll() {
                Ok(None) => true,
                Ok(Some(report)) => on_step(Ok(report)),
                Err(e) => on_step(Err(e)),
            };
            if !keep_going {
                return;
            }
            std::thread::sleep(interval);
        }
    }
}

/// The `[build]` table of `spul.toml`. Other tables belong to other parts
/// of Spul and are ignored here.
///
/// ```toml
/// [build.targets."cargo:spul-protocol"]
/// inputs = ["spec"]          # files or directories, from the repo root
/// deps = ["npm:@spul/x"]    # extra edges, such as across ecosystems
/// env = ["SPUL_BIN"]        # variables whose values feed the hash
/// world = true               # its tests run in the [world], which Spul tells
///                            # by itself of those that import its client:
///                            # see crate::world
/// ```
///
/// The `[world]` table (`spec/world.md`) adds the world's nodes; see
/// [`crate::world`]. `[services]`, `[databases]` and `[slices]`
/// (`spec/services.md`) add theirs; see [`crate::services`]. A
/// `[build.targets]` entry can name any of these nodes too.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct Config {
    #[serde(default)]
    pub(crate) build: BuildConfig,
    #[serde(default)]
    pub(crate) world: Option<World>,
    #[serde(default)]
    services: Option<BTreeMap<String, Service>>,
    #[serde(default)]
    slices: Option<BTreeMap<String, Slice>>,
    #[serde(default)]
    databases: Option<BTreeMap<String, Database>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BuildConfig {
    #[serde(default)]
    pub(crate) targets: BTreeMap<String, TargetConfig>,
}

#[derive(Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TargetConfig {
    #[serde(default)]
    inputs: Vec<PathBuf>,
    #[serde(default)]
    deps: Vec<String>,
    #[serde(default)]
    env: Vec<String>,
    /// Whether the target's tests run in the `[world]`. When absent, its
    /// adapter says.
    #[serde(default)]
    world: Option<bool>,
}

impl Config {
    /// The `spul.toml` at `root`, empty when there is none.
    pub(crate) fn read(root: &Path) -> ToolResult<Config> {
        let path = root.join("spul.toml");
        match std::fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text)
                .map_err(|e| ToolError::Internal(format!("bad spul.toml: {e}"))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(ToolError::Internal(format!("cannot read spul.toml: {e}"))),
        }
    }

    /// The edges `[build.targets]` adds to a target.
    pub(crate) fn deps_of(&self, target: &str) -> &[String] {
        self.build.targets.get(target).map_or(&[], |t| &t.deps)
    }

    /// Whether the graph has world nodes: there is a `[world]` table, or a
    /// target runs its tests in the world.
    fn uses_world(&self) -> bool {
        self.world.is_some() || self.build.targets.values().any(|t| t.world == Some(true))
    }

    pub(crate) fn services(&self) -> ServicesConfig {
        ServicesConfig {
            services: self.services.clone(),
            slices: self.slices.clone(),
            databases: self.databases.clone(),
        }
    }

    /// `recording`: the daemon the tests run on, or start, records tapes.
    fn apply(&self, root: &Path, targets: &mut [Target], recording: bool) -> ToolResult<()> {
        let mut in_world: BTreeSet<String> = BTreeSet::new();
        for t in targets.iter_mut() {
            let uses_spul = t.deps.iter().any(|d| d == world::TABLE);
            t.deps.retain(|d| d != world::TABLE);
            let said = self.build.targets.get(&t.id).and_then(|c| c.world);
            if said.unwrap_or(uses_spul && self.world.is_some()) {
                in_world.insert(t.id.clone());
            }
        }
        for (id, extra) in &self.build.targets {
            let t = targets.iter_mut().find(|t| &t.id == id).ok_or_else(|| {
                ToolError::Internal(format!("spul.toml names unknown target {id}"))
            })?;
            for input in &extra.inputs {
                let path = root.join(input);
                if path.is_dir() {
                    t.inputs.extend(files::walk(&path, &[])?);
                } else if path.is_file() {
                    t.inputs.push(path);
                } else {
                    return Err(ToolError::Internal(format!(
                        "spul.toml: input {} of {id} does not exist",
                        input.display()
                    )));
                }
            }
            t.deps.extend(extra.deps.iter().cloned());
            for var in &extra.env {
                t.stamps.push(match std::env::var(var) {
                    Ok(v) => format!("env {var}={v}"),
                    Err(_) => format!("env {var} unset"),
                });
            }
        }
        if in_world.is_empty() {
            return Ok(());
        }
        let world = self.world.clone().unwrap_or_default();
        let config = self.services();
        let mut all: BTreeMap<String, Target> =
            targets.iter().map(|t| (t.id.clone(), t.clone())).collect();
        for id in &in_world {
            let slices = services::used_by(&world, &config, id)?;
            for used in world::used_by(&world, id).iter().chain(&slices) {
                depend(&mut all, id, used);
            }
            // Real services answer its tests, or they skip, so what
            // they find says nothing of a run from tapes.
            if recording {
                let t = all.get_mut(id).expect("a target");
                t.stamps.push("records tapes".into());
            }
        }
        for t in targets.iter_mut() {
            *t = all.remove(&t.id).unwrap_or_else(|| t.clone());
        }
        Ok(())
    }
}

/// `id` and all it depends on, directly or not.
fn reaching(targets: &BTreeMap<String, Target>, id: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::from([id.to_owned()]);
    let mut todo = vec![id.to_owned()];
    while let Some(id) = todo.pop() {
        for dep in targets.get(&id).iter().flat_map(|t| &t.deps) {
            if found.insert(dep.clone()) {
                todo.push(dep.clone());
            }
        }
    }
    found
}

/// Has the target `id` depend on `used`. Where that needs the target in turn,
/// as the fixture that serves what a package builds needs the package, an edge
/// would make one node of them all. The target then takes as its own the files
/// of what is between them, and depends on the rest.
fn depend(targets: &mut BTreeMap<String, Target>, id: &str, used: &str) {
    let below = reaching(targets, used);
    if !below.contains(id) {
        targets
            .get_mut(id)
            .expect("a target")
            .deps
            .push(used.into());
        return;
    }
    let (between, beside): (BTreeSet<String>, BTreeSet<String>) = below
        .into_iter()
        .filter(|other| other != id)
        .partition(|other| reaching(targets, other).contains(id));
    let taken: Vec<Target> = between.iter().map(|other| targets[other].clone()).collect();
    let target = targets.get_mut(id).expect("a target");
    for other in taken {
        target.inputs.extend(other.inputs);
        target.stamps.extend(other.stamps);
        let deps = other.deps.into_iter().filter(|d| beside.contains(d));
        target.deps.extend(deps);
    }
}

/// The last test result of each node, kept between runs.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct Results {
    pub(crate) nodes: BTreeMap<String, NodeResult>,
    /// The nodes not run because a node they depend on failed first.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) blocked: BTreeMap<String, Blocked>,
    /// The items of each node that were no pass when they last ran, which can
    /// be since the node's tests ran as a whole.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) failing: BTreeMap<String, Vec<String>>,
}

/// Which failures kept a node's tests from running.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Blocked {
    /// The node's hash when they did.
    pub(crate) hash: String,
    /// The nodes it depends on whose tests had failed.
    pub(crate) by: Vec<String>,
}

impl Results {
    /// Remembers what those of `node`'s tests that `pick` is for did. That
    /// they passed is no pass of the node's, but a failure is one: its tests
    /// run again on the same inputs.
    fn picked(&mut self, node: &crate::graph::Node, items: &[RunItem], pick: Option<&Pick>) {
        let failed = failures(items);
        let failing = self.failing.entry(node.id.clone()).or_default();
        // What failed as a whole before has now run, where all of it has.
        let all = pick.is_some_and(|p| *p == Pick::default());
        // One that was looked for everywhere and not found is gone.
        let sought = |name: &String| match pick {
            Some(Pick { files, names }) if files.is_empty() => {
                matches!(names, Names::Exactly(names) if names.contains(name))
            }
            _ => false,
        };
        failing.retain(|n| !all && !sought(n) && !items.iter().any(|i| i.name == *n));
        failing.extend(failed.iter().cloned());
        let last = self.nodes.get_mut(&node.id);
        if let Some(last) = last.filter(|l| l.hash == node.hash) {
            // Two tests can have one name, and one of them can have passed.
            let of_failed = |i: &RunItem| failed.contains(&i.name);
            last.items.retain(|i| !of_failed(i));
            last.items
                .extend(items.iter().filter(|i| of_failed(i)).cloned());
        }
    }

    /// Remembers that `node` was not run because tests of the nodes `by`
    /// failed, and gives its items: each test it is known to have, else the
    /// node, skipped. `failed` has the first test that failed in each.
    fn block(
        &mut self,
        node: &crate::graph::Node,
        by: &BTreeSet<&str>,
        failed: &BTreeMap<String, String>,
    ) -> Vec<RunItem> {
        let causes: Vec<String> = by
            .iter()
            .map(|b| format!("{b} failed first, at {}", failed[*b]))
            .collect();
        let mut reason = format!("blocked: {}", causes.join("; "));
        let last = self.nodes.get(&node.id);
        if last.is_some_and(|l| l.hash == node.hash && l.failed()) {
            reason += "; it failed when last run on this code";
        }
        let mut names: Vec<String> = last
            .iter()
            .flat_map(|l| &l.items)
            .map(|i| i.name.clone())
            .collect();
        if names.is_empty() {
            names.push(node.id.clone());
        }
        self.blocked.insert(
            node.id.clone(),
            Blocked {
                hash: node.hash.clone(),
                by: by.iter().map(|b| b.to_string()).collect(),
            },
        );
        names
            .into_iter()
            .map(|name| RunItem {
                name,
                outcome: ItemOutcome::Skipped,
                reason: Some(reason.clone()),
                error_code: None,
            })
            .collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct NodeResult {
    pub(crate) hash: String,
    pub(crate) items: Vec<RunItem>,
    /// How long the tests took, where the adapter could tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) millis: Option<u64>,
}

impl NodeResult {
    /// The tests that passed, less those that share a name with one that
    /// was skipped or could not run.
    pub(crate) fn passing(&self) -> Vec<String> {
        let of = |outcome| self.items.iter().filter(move |i| i.outcome == outcome);
        let unsure = |name: &str| {
            of(ItemOutcome::Skipped)
                .chain(of(ItemOutcome::ToolError))
                .any(|i| i.name == name)
        };
        of(ItemOutcome::Pass)
            .filter(|p| !unsure(&p.name))
            .map(|i| i.name.clone())
            .collect()
    }

    /// Whether every test passed, or was skipped. One that Spul could not run
    /// did neither, so it runs again on the same inputs.
    pub(crate) fn passed(&self) -> bool {
        self.items
            .iter()
            .all(|i| matches!(i.outcome, ItemOutcome::Pass | ItemOutcome::Skipped))
    }

    pub(crate) fn failed(&self) -> bool {
        self.items.iter().any(|i| i.outcome == ItemOutcome::Fail)
    }
}

/// The targets in the order their adapters are to build them: each adapter's
/// all at once, in the adapters' order, but for those that need what an
/// adapter after it builds, which wait for its next turn. What a target needs
/// comes before it within a turn too. Keyed by the round
/// and the adapter whose turn it is.
fn in_turns(
    graph: &Graph,
    owner: &BTreeMap<String, usize>,
    targets: &[String],
) -> BTreeMap<(usize, usize), Vec<String>> {
    // The first turn at which all a node needs is built.
    let mut ready: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    let mut turns: BTreeMap<(usize, usize), Vec<String>> = BTreeMap::new();
    for node in graph.nodes() {
        let needs = node.deps.iter().filter_map(|d| ready.get(d.as_str()));
        let after = needs.max().copied().unwrap_or_default();
        let mut built = after;
        for member in node.members.iter().filter(|m| targets.contains(m)) {
            let adapter = owner[member];
            let round = after.0 + usize::from(adapter < after.1);
            let turn = turns.entry((round, adapter)).or_default();
            turn.push(member.clone());
            built = built.max((round, adapter));
        }
        ready.insert(&node.id, built);
    }
    turns
}

pub(crate) fn tool_error(name: &str, e: &ToolError) -> RunItem {
    RunItem {
        name: name.to_string(),
        outcome: ItemOutcome::ToolError,
        reason: Some(e.to_string()),
        error_code: e.code().map(|c| c.to_string()),
    }
}

/// Moves the code that a test's message starts with, as in
/// `error[no-browser]: ...`, to the item's `error_code`. A client can report
/// it only in its test runner's words, which may put the kind of the error
/// before it, as in `SpulError: `, or the hook or fixture that failed.
fn take_code(item: &mut RunItem) {
    if item.outcome == ItemOutcome::Pass || item.error_code.is_some() {
        return;
    }
    let Some(reason) = &item.reason else { return };
    let Some((before, rest)) = reason.split_once("error[") else {
        return;
    };
    let Some((code, message)) = rest.split_once("]: ") else {
        return;
    };
    // node:test's hooks, as the reporter in npm.rs names them, and pytest's
    // fixtures.
    let hook = before
        .strip_prefix("failed running ")
        .and_then(|b| b.split_once(" hook: "))
        .filter(|(hook, _)| !hook.contains(':'))
        .map(|(_, labels)| labels);
    let fixture = ["setup", "teardown"]
        .iter()
        .find_map(|when| before.strip_prefix(&format!("failed on {when} with \"")));
    let labels = hook.or(fixture).unwrap_or(before);
    let starts = labels.is_empty() || labels.ends_with(": ");
    let one_word = |label: &str| !label.contains(char::is_whitespace);
    let is_code = !code.is_empty()
        && code
            .split('-')
            .all(|w| !w.is_empty() && w.bytes().all(|b| b.is_ascii_lowercase()));
    if starts && labels.trim_end().split(": ").all(one_word) && is_code {
        item.error_code = Some(code.to_string());
        item.reason = Some(format!("{before}{message}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TargetKind;
    use spul_protocol::codes::ErrorCode;
    use std::fs;
    use std::sync::{Arc, Mutex};

    /// An adapter over fixed targets whose tests pass unless the target's
    /// first input contains `FAIL`, and which records every call.
    #[derive(Clone)]
    struct Fake {
        name: &'static str,
        targets: Vec<Target>,
        calls: Arc<Mutex<Vec<String>>>,
        broken: Option<&'static str>,
        /// What the second test of each target says instead of its outcome.
        second: Option<(ItemOutcome, &'static str)>,
        /// A file to write while tests run, as an editor saving mid-run.
        edit_during_test: Option<(PathBuf, &'static str)>,
        /// Counts down on each `targets` call; the call that reaches zero
        /// fails.
        fail_targets_in: Arc<Mutex<Option<usize>>>,
        /// Whether `check` fails as a tool error.
        broken_check: bool,
        /// Whether `test_nodes` runs every node in one recorded call.
        together: bool,
        /// Where `test_nodes` waits to meet another adapter's tests.
        meet: Option<Arc<Meet>>,
    }

    /// Two adapters' tests meeting: each arrives and waits, up to a few
    /// seconds, for the other. They meet only if they run at once.
    #[derive(Default)]
    struct Meet {
        arrived: Mutex<usize>,
        cv: std::sync::Condvar,
    }

    impl Meet {
        /// Whether the other side arrived while this one waited.
        fn arrive(&self) -> bool {
            let mut n = self.arrived.lock().unwrap();
            *n += 1;
            self.cv.notify_all();
            let (n, _) = self
                .cv
                .wait_timeout_while(n, std::time::Duration::from_secs(5), |n| *n < 2)
                .unwrap();
            *n >= 2
        }
    }

    impl Fake {
        fn calls(&self) -> Vec<String> {
            std::mem::take(&mut self.calls.lock().unwrap())
        }
        fn outcome(&self, target: &str) -> ItemOutcome {
            let t = self.targets.iter().find(|t| t.id == target).unwrap();
            if fs::read_to_string(&t.inputs[0]).unwrap().contains("FAIL") {
                ItemOutcome::Fail
            } else {
                ItemOutcome::Pass
            }
        }
    }

    impl BuildAdapter for Fake {
        fn name(&self) -> &str {
            self.name
        }
        fn targets(&self) -> ToolResult<Vec<Target>> {
            let mut left = self.fail_targets_in.lock().unwrap();
            if let Some(n) = left.as_mut() {
                *n -= 1;
                if *n == 0 {
                    *left = None;
                    return Err(ToolError::Internal("half-saved manifest".into()));
                }
            }
            Ok(self.targets.clone())
        }
        fn build(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("build {}", targets.join(",")));
            Ok(targets
                .iter()
                .map(|t| RunItem {
                    name: t.clone(),
                    outcome: self.outcome(t),
                    reason: None,
                    error_code: None,
                })
                .collect())
        }
        fn test(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("test {}", targets.join(",")));
            self.run_tests(targets)
        }
        fn test_nodes(&self, nodes: &[&[String]]) -> Vec<ToolResult<Vec<RunItem>>> {
            if let Some(meet) = &self.meet {
                let met = meet.arrive();
                self.calls.lock().unwrap().push(format!("met {met}"));
            }
            if !self.together {
                return nodes.iter().map(|targets| self.test(targets)).collect();
            }
            let ids: Vec<String> = nodes.iter().map(|n| n.join(",")).collect();
            self.calls
                .lock()
                .unwrap()
                .push(format!("test together {}", ids.join("|")));
            nodes
                .iter()
                .map(|targets| self.run_tests(targets))
                .collect()
        }
        fn check_targets(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
            let mut calls = self.calls.lock().unwrap();
            calls.push(format!("check {}", targets.join(",")));
            Ok(Vec::new())
        }
        fn check(&self) -> ToolResult<Vec<RunItem>> {
            self.calls.lock().unwrap().push("check".into());
            if self.broken_check {
                return Err(ToolError::Internal("linter crashed".into()));
            }
            Ok(vec![RunItem {
                name: "check: fake lint".into(),
                outcome: ItemOutcome::Pass,
                reason: None,
                error_code: None,
            }])
        }
    }

    impl Fake {
        fn run_tests(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
            if let Some((path, content)) = &self.edit_during_test {
                fs::write(path, content).unwrap();
            }
            if self.broken.is_some_and(|b| targets.iter().any(|t| t == b)) {
                return Err(ToolError::Internal("runner crashed".into()));
            }
            Ok(targets
                .iter()
                .flat_map(|t| {
                    ["one", "two"].map(|n| match self.second {
                        Some((outcome, why)) if n == "two" => RunItem {
                            name: format!("{t}::{n}"),
                            outcome,
                            reason: Some(why.to_string()),
                            error_code: None,
                        },
                        _ => RunItem {
                            name: format!("{t}::{n}"),
                            outcome: self.outcome(t),
                            reason: None,
                            error_code: None,
                        },
                    })
                })
                .collect())
        }
    }

    struct Repo {
        dir: tempfile::TempDir,
        fake: Fake,
    }

    impl Repo {
        /// lib <- app, and tool on its own.
        fn new() -> Repo {
            let dir = tempfile::tempdir().unwrap();
            let mk = |id: &str, deps: &[&str]| {
                let file = dir.path().join(format!("{id}.src"));
                fs::write(&file, id).unwrap();
                Target {
                    id: format!("fake:{id}"),
                    kind: TargetKind::Library,
                    inputs: vec![file],
                    deps: deps.iter().map(|d| format!("fake:{d}")).collect(),
                    stamps: Vec::new(),
                }
            };
            let targets = vec![mk("lib", &[]), mk("app", &["lib"]), mk("tool", &[])];
            let fake = Fake {
                name: "fake",
                targets,
                calls: Arc::default(),
                broken: None,
                second: None,
                edit_during_test: None,
                fail_targets_in: Arc::default(),
                broken_check: false,
                together: false,
                meet: None,
            };
            Repo { dir, fake }
        }
        fn driver(&self) -> Driver {
            Driver::new(self.dir.path()).with_adapter(self.fake.clone())
        }
        fn edit(&self, id: &str, content: &str) {
            fs::write(self.dir.path().join(format!("{id}.src")), content).unwrap();
        }
    }

    fn affected() -> TestRunParams {
        TestRunParams {
            selection: Selection::Affected,
            filter: None,
            ..Default::default()
        }
    }

    fn all() -> TestRunParams {
        TestRunParams {
            selection: Selection::All,
            filter: None,
            ..Default::default()
        }
    }

    fn outcomes(r: &Report) -> Vec<(&str, ItemOutcome)> {
        r.items
            .iter()
            .map(|i| (i.name.as_str(), i.outcome))
            .collect()
    }

    #[test]
    fn the_first_run_tests_every_node_in_dependency_order() {
        let repo = Repo::new();
        let r = repo.driver().test(&affected()).unwrap();
        assert_eq!(r.outcome, Outcome::Pass);
        assert_eq!(r.items.len(), 6);
        let calls = repo.fake.calls();
        let pos = |c: &str| calls.iter().position(|x| x == c).unwrap();
        assert!(pos("test fake:lib") < pos("test fake:app"), "{calls:?}");
        assert_eq!(calls.len(), 3);
    }

    #[test]
    fn an_adapter_that_tests_nodes_together_gets_them_in_one_call() {
        let repo = Repo::new();
        let alone = repo.driver().test(&all()).unwrap();
        repo.fake.calls();
        let mut together = repo.fake.clone();
        together.together = true;
        let driver = Driver::new(repo.dir.path()).with_adapter(together);
        let r = driver.test(&all()).unwrap();
        assert_eq!(outcomes(&r), outcomes(&alone));
        let calls = repo.fake.calls();
        assert_eq!(calls.len(), 3, "{calls:?}");
        let order = |c: &str| ["lib", "app", "tool"].map(|t| c.find(&format!("fake:{t}")));
        let [lib, app, tool] = order(&calls[0]);
        assert!(calls[0].starts_with("test together "), "{calls:?}");
        assert!(lib < app && tool.is_some(), "{calls:?}");
        assert_eq!(calls[2], "check");
    }

    #[test]
    fn nodes_tested_together_are_each_remembered() {
        let mut repo = Repo::new();
        repo.fake.together = true;
        let driver = repo.driver();
        driver.test(&affected()).unwrap();
        repo.edit("app", "FAIL");
        repo.fake.calls();
        let r = driver.test(&affected()).unwrap();
        assert_eq!(
            repo.fake.calls(),
            ["test together fake:app"],
            "only the edited node reruns"
        );
        assert_eq!(r.outcome, Outcome::Fail);
        repo.edit("app", "app");
        driver.test(&affected()).unwrap();
        repo.fake.calls();
        driver.test(&affected()).unwrap();
        assert!(repo.fake.calls().is_empty(), "every node was remembered");
    }

    #[test]
    fn a_rerun_with_no_changes_skips_every_test_and_names_the_hash() {
        let repo = Repo::new();
        let d = repo.driver();
        d.test(&affected()).unwrap();
        repo.fake.calls();

        let r = d.test(&affected()).unwrap();
        assert!(repo.fake.calls().is_empty());
        assert_eq!(r.outcome, Outcome::Pass);
        assert_eq!(r.items.len(), 6);
        let graph = d.graph().unwrap();
        for i in &r.items {
            assert_eq!(i.outcome, ItemOutcome::Skipped, "{i:?}");
            let target = i.name.split("::").next().unwrap();
            let hash = &graph.node_of(target).unwrap().hash;
            assert!(
                i.reason.as_deref().unwrap().contains(hash.as_str()),
                "{i:?}"
            );
        }
    }

    #[test]
    fn editing_one_target_reruns_it_and_its_dependents_only() {
        let repo = Repo::new();
        let d = repo.driver();
        d.test(&affected()).unwrap();
        repo.fake.calls();

        repo.edit("lib", "lib v2");
        d.test(&affected()).unwrap();
        assert_eq!(repo.fake.calls(), ["test fake:lib", "test fake:app"]);

        repo.edit("app", "app v2");
        let r = d.test(&affected()).unwrap();
        assert_eq!(repo.fake.calls(), ["test fake:app"]);
        let skipped = r.items.iter().filter(|i| i.outcome == ItemOutcome::Skipped);
        assert_eq!(skipped.count(), 4);
    }

    #[test]
    fn a_failing_node_reruns_even_when_unchanged() {
        let repo = Repo::new();
        repo.edit("tool", "FAIL");
        let d = repo.driver();
        let r = d.test(&affected()).unwrap();
        assert_eq!(r.outcome, Outcome::Fail);
        repo.fake.calls();

        let r = d.test(&affected()).unwrap();
        assert_eq!(repo.fake.calls(), ["test fake:tool"]);
        assert_eq!(r.outcome, Outcome::Fail);
    }

    #[test]
    fn results_survive_a_new_driver() {
        let repo = Repo::new();
        repo.driver().test(&affected()).unwrap();
        repo.fake.calls();
        repo.driver().test(&affected()).unwrap();
        assert!(repo.fake.calls().is_empty());
    }

    #[test]
    fn selection_all_ignores_the_graph() {
        let repo = Repo::new();
        let d = repo.driver();
        d.test(&affected()).unwrap();
        repo.fake.calls();
        let r = d.test(&all()).unwrap();
        assert_eq!(repo.fake.calls().len(), 3 + 2);
        assert!(r.items.iter().all(|i| i.outcome == ItemOutcome::Pass));
    }

    #[test]
    fn testing_everything_also_runs_the_checks() {
        let repo = Repo::new();
        let r = repo.driver().test(&all()).unwrap();
        assert_eq!(repo.fake.calls().last().unwrap(), "check");
        assert_eq!(
            outcomes(&r).last().unwrap(),
            &("check: fake lint", ItemOutcome::Pass)
        );
    }

    #[test]
    fn affected_tests_run_no_checks_and_filtered_ones_only_their_targets() {
        let repo = Repo::new();
        let d = repo.driver();
        d.test(&affected()).unwrap();
        let calls = repo.fake.calls();
        assert!(calls.iter().all(|c| c.starts_with("test ")), "{calls:?}");
        d.test(&TestRunParams {
            selection: Selection::All,
            filter: Some("lib".into()),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(repo.fake.calls(), ["test fake:lib", "check fake:lib"]);
    }

    #[test]
    fn a_check_that_cannot_run_is_a_tool_error_item() {
        let mut repo = Repo::new();
        repo.fake.broken_check = true;
        let r = repo.driver().test(&all()).unwrap();
        let last = r.items.last().unwrap();
        assert_eq!(
            (last.name.as_str(), last.outcome),
            ("check: fake", ItemOutcome::ToolError)
        );
        assert_eq!(r.outcome, Outcome::ToolError);
    }

    #[test]
    fn a_filter_keeps_matching_targets() {
        let repo = Repo::new();
        let r = repo
            .driver()
            .test(&TestRunParams {
                selection: Selection::All,
                filter: Some("app".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(repo.fake.calls(), ["test fake:app", "check fake:app"]);
        assert_eq!(
            outcomes(&r),
            [
                ("fake:app::one", ItemOutcome::Pass),
                ("fake:app::two", ItemOutcome::Pass)
            ]
        );
    }

    /// What a run of every test with `filter` calls the adapter for.
    fn filtered(filter: &str) -> Vec<String> {
        let repo = Repo::new();
        let params = TestRunParams {
            selection: Selection::All,
            filter: Some(filter.into()),
            ..Default::default()
        };
        repo.driver().test(&params).unwrap();
        repo.fake.calls()
    }

    #[test]
    fn a_filter_can_name_several_targets_and_leave_some_out() {
        for filter in ["app,tool", "app, tool", "fake:,!lib"] {
            assert_eq!(
                filtered(filter),
                [
                    "test fake:app",
                    "test fake:tool",
                    "check fake:app,fake:tool"
                ],
                "{filter}"
            );
        }
    }

    /// Nothing tested is not a pass: the name may be misspelt.
    #[test]
    fn a_filter_that_keeps_nothing_is_a_tool_error() {
        let repo = Repo::new();
        let d = repo.driver();
        for filter in ["ghost", "!app,app", "!fake:"] {
            let filter = Some(filter.to_string());
            let test = d.test(&TestRunParams {
                selection: Selection::Affected,
                filter: filter.clone(),
                ..Default::default()
            });
            for r in [d.build(&only(filter.clone())), test] {
                let said = r.unwrap_err().to_string();
                assert!(said.contains(filter.as_deref().unwrap()), "{said}");
            }
        }
    }

    fn only(filter: Option<String>) -> BuildRunParams {
        BuildRunParams {
            filter,
            ..Default::default()
        }
    }

    #[test]
    fn a_filtered_build_takes_in_what_it_needs() {
        let repo = Repo::new();
        let d = repo.driver();
        let built = |params: BuildRunParams| {
            d.build(&params).unwrap();
            repo.fake.calls()
        };
        assert_eq!(built(only(Some("tool".into()))), ["build fake:tool"]);
        assert_eq!(built(only(Some("app".into()))), ["build fake:lib,fake:app"]);
        assert_eq!(
            built(only(Some("!tool,!lib".into()))),
            ["build fake:lib,fake:app"],
            "what one kept target needs is built even if it is left out itself"
        );
        let named = BuildRunParams {
            targets: Some(vec!["fake:lib".into(), "fake:tool".into()]),
            ..only(Some("!lib".into()))
        };
        assert_eq!(built(named), ["build fake:tool"]);
    }

    /// So that the parts a run is split into leave nothing out between them.
    #[test]
    fn a_filter_that_only_leaves_out_keeps_the_checks() {
        assert_eq!(
            filtered("!lib,!tool"),
            ["test fake:app", "check fake:app", "check"],
            "the checks of what it keeps, and those of no one target"
        );
        assert_eq!(filtered("!lib,!tool,!check:"), ["test fake:app"]);
    }

    #[test]
    fn an_adapter_failure_is_a_tool_error_item_and_is_not_remembered() {
        let mut repo = Repo::new();
        repo.fake.broken = Some("fake:tool");
        let d = repo.driver();
        let r = d.test(&affected()).unwrap();
        assert_eq!(r.outcome, Outcome::ToolError);
        let tool: Vec<_> = r.items.iter().filter(|i| i.name == "fake:tool").collect();
        assert_eq!(tool.len(), 1);
        assert_eq!(tool[0].outcome, ItemOutcome::ToolError);
        assert_eq!(tool[0].reason.as_deref(), Some("runner crashed"));
        repo.fake.calls();

        d.test(&affected()).unwrap();
        assert_eq!(repo.fake.calls(), ["test fake:tool"]);
    }

    /// What it needed may be there now, though no input changed.
    #[test]
    fn a_test_that_spul_could_not_run_is_no_pass_and_runs_again() {
        let mut repo = Repo::new();
        repo.fake.second = Some((ItemOutcome::ToolError, "cannot start chromedriver"));
        let d = repo.driver();
        let r = d.test(&affected()).unwrap();
        assert_eq!(r.outcome, Outcome::ToolError);
        repo.fake.calls();
        d.test(&affected()).unwrap();
        assert_eq!(repo.fake.calls().len(), 3);

        // One that skips itself is a decision of the test's.
        repo.fake.second = Some((ItemOutcome::Skipped, "not on this platform"));
        let d = repo.driver();
        d.test(&affected()).unwrap();
        repo.fake.calls();
        d.test(&affected()).unwrap();
        assert!(repo.fake.calls().is_empty());
    }

    /// Before there was an outcome for it, such a test was saved as skipped.
    #[test]
    fn a_saved_result_of_a_test_that_could_not_run_is_no_pass() {
        let mut repo = Repo::new();
        repo.fake.second = Some((ItemOutcome::Skipped, "tool_error: no browser"));
        let d = repo.driver();
        d.test(&affected()).unwrap();
        repo.fake.calls();
        d.test(&affected()).unwrap();
        assert_eq!(repo.fake.calls().len(), 3);
    }

    #[test]
    fn a_name_that_also_could_not_run_is_not_among_the_passing() {
        let item = |name: &str, outcome| RunItem {
            error_code: None,
            name: name.into(),
            outcome,
            reason: None,
        };
        let result = NodeResult {
            hash: String::new(),
            items: vec![
                item("a", ItemOutcome::Pass),
                item("b", ItemOutcome::Pass),
                item("b", ItemOutcome::ToolError),
            ],
            millis: None,
        };
        assert_eq!(result.passing(), ["a"]);
    }

    #[test]
    fn a_code_at_the_start_of_a_message_becomes_the_items() {
        let taken = |outcome, reason: &str| {
            let mut item = RunItem {
                name: "a".into(),
                outcome,
                reason: Some(reason.into()),
                error_code: None,
            };
            take_code(&mut item);
            (item.error_code, item.reason.unwrap())
        };
        let coded = |code: &str, reason: &str| (Some(code.to_string()), reason.to_string());
        let plain = |reason: &str| (None, reason.to_string());
        use ItemOutcome::{Fail, Pass, Skipped};
        assert_eq!(
            taken(Fail, "error[element-not-found]: nothing matches"),
            coded("element-not-found", "nothing matches")
        );
        assert_eq!(
            taken(Skipped, "tool_error: error[no-browser]: none here"),
            coded("no-browser", "tool_error: none here")
        );
        assert_eq!(
            taken(Fail, "SpulError: error[from-a-newer-spul]: what"),
            coded("from-a-newer-spul", "SpulError: what")
        );
        assert_eq!(
            taken(Fail, "failed running before hook: error[no-daemon]: gone"),
            coded("no-daemon", "failed running before hook: gone")
        );
        assert_eq!(
            taken(
                Fail,
                "failed on setup with \"RuntimeError: error[no-daemon]: gone\""
            ),
            coded("no-daemon", "failed on setup with \"RuntimeError: gone\"")
        );
        for other in [
            // The compiler's, and a message that only quotes one of Spul's.
            "error[E0382]: use of moved value",
            "expected no error, got error[no-daemon]: cannot reach it",
            "said: got error[no-daemon]: cannot reach it",
            "error[]: empty",
        ] {
            assert_eq!(taken(Fail, other), plain(other));
        }
        let passed = "error[no-daemon]: was expected";
        assert_eq!(taken(Pass, passed), plain(passed));
    }

    #[test]
    fn a_known_problem_of_a_target_is_on_its_item() {
        let known = ToolError::known(ErrorCode::NoBrowser, "none here");
        let item = tool_error("a", &known);
        assert_eq!(item.error_code.as_deref(), Some("no-browser"));
        let other = tool_error("a", &ToolError::Internal("lost".into()));
        assert_eq!(other.error_code, None);
    }

    #[test]
    fn a_tests_code_is_on_its_item_in_the_run() {
        let mut repo = Repo::new();
        repo.fake.second = Some((ItemOutcome::ToolError, "error[no-browser]: none here"));
        let r = repo.driver().test(&affected()).unwrap();
        let second = r.items.iter().find(|i| i.name.ends_with("::two")).unwrap();
        assert_eq!(second.error_code.as_deref(), Some("no-browser"));
    }

    #[test]
    fn builds_every_target_or_the_named_ones() {
        let repo = Repo::new();
        let d = repo.driver();
        let r = d.build(&BuildRunParams::default()).unwrap();
        assert_eq!(r.outcome, Outcome::Pass);
        assert_eq!(repo.fake.calls(), ["build fake:lib,fake:app,fake:tool"]);

        repo.edit("tool", "FAIL");
        let r = d
            .build(&BuildRunParams {
                targets: Some(vec!["fake:tool".into()]),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(r.outcome, Outcome::Fail);
        assert_eq!(outcomes(&r), [("fake:tool", ItemOutcome::Fail)]);
    }

    /// `fake`'s app needs `second`'s lib, which needs `fake`'s lib.
    #[test]
    fn a_target_is_built_after_those_of_other_adapters_it_needs() {
        let repo = Repo::new();
        let file = repo.dir.path().join("second.src");
        fs::write(&file, "second").unwrap();
        let second = Fake {
            name: "second",
            targets: vec![Target {
                id: "second:lib".into(),
                kind: TargetKind::Library,
                inputs: vec![file],
                deps: vec!["fake:lib".into()],
                stamps: Vec::new(),
            }],
            ..repo.fake.clone()
        };
        fs::write(
            repo.dir.path().join("spul.toml"),
            "[build.targets.\"fake:app\"]\ndeps = [\"second:lib\"]\n",
        )
        .unwrap();
        let d = repo.driver().with_adapter(second);
        let build = |targets: Option<&[&str]>| {
            d.build(&BuildRunParams {
                targets: targets.map(|t| t.iter().map(|t| t.to_string()).collect()),
                ..Default::default()
            })
            .unwrap();
            repo.fake.calls()
        };
        assert_eq!(
            build(None),
            [
                "build fake:lib,fake:tool",
                "build second:lib",
                "build fake:app"
            ]
        );
        // Nothing that was not asked for is built or waited for, and what a
        // target needs still comes first.
        assert_eq!(
            build(Some(&["fake:app", "fake:lib"])),
            ["build fake:lib,fake:app"]
        );
    }

    #[test]
    fn building_an_unknown_target_is_a_tool_error() {
        let repo = Repo::new();
        let err = repo
            .driver()
            .build(&BuildRunParams {
                targets: Some(vec!["fake:ghost".into()]),
                ..Default::default()
            })
            .unwrap_err();
        assert!(matches!(err, ToolError::Internal(m) if m.contains("fake:ghost")));
    }

    #[test]
    fn ci_builds_then_tests_everything() {
        let repo = Repo::new();
        let d = repo.driver();
        d.test(&affected()).unwrap();
        repo.fake.calls();
        let r = d.ci().unwrap();
        let calls = repo.fake.calls();
        assert_eq!(calls[0], "build fake:lib,fake:app,fake:tool");
        assert_eq!(calls.len(), 1 + 3 + 2, "{calls:?}");
        assert_eq!(r.outcome, Outcome::Pass);
        assert_eq!(r.items.len(), 3 + 6 + 1);
    }

    #[test]
    fn targets_from_every_adapter_join_one_graph() {
        let repo = Repo::new();
        let other_file = repo.dir.path().join("web.src");
        fs::write(&other_file, "web").unwrap();
        let other = Fake {
            name: "other",
            targets: vec![Target {
                id: "other:web".into(),
                kind: TargetKind::Library,
                inputs: vec![other_file],
                deps: vec!["fake:lib".into()],
                stamps: Vec::new(),
            }],
            calls: Arc::default(),
            broken: None,
            second: None,
            edit_during_test: None,
            fail_targets_in: Arc::default(),
            broken_check: false,
            together: false,
            meet: None,
        };
        let d = repo.driver().with_adapter(other.clone());
        assert_eq!(d.adapters(), ["fake", "other"]);
        let g = d.graph().unwrap();
        assert_eq!(g.node("other:web").unwrap().deps, ["fake:lib"]);
        d.test(&affected()).unwrap();
        assert_eq!(other.calls(), ["test other:web"]);
    }

    /// An adapter that says whether another looked for its targets while it did.
    struct Looks(&'static str, Arc<Meet>);

    impl BuildAdapter for Looks {
        fn name(&self) -> &str {
            self.0
        }
        fn targets(&self) -> ToolResult<Vec<Target>> {
            let met = self.1.arrive();
            Ok(vec![Target {
                id: format!("{}:lib", self.0),
                kind: TargetKind::Library,
                inputs: Vec::new(),
                deps: Vec::new(),
                stamps: vec![format!("met {met}")],
            }])
        }
        fn build(&self, _: &[String]) -> ToolResult<Vec<RunItem>> {
            Ok(Vec::new())
        }
        fn test(&self, _: &[String]) -> ToolResult<Vec<RunItem>> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn each_adapter_looks_for_its_targets_alongside_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let meet = Arc::new(Meet::default());
        let d = Driver::new(dir.path())
            .with_adapter(Looks("one", meet.clone()))
            .with_adapter(Looks("two", meet));
        let (targets, owner) = d.targets().unwrap();
        let found: Vec<_> = targets
            .iter()
            .map(|t| (t.id.as_str(), t.stamps[0].as_str()))
            .collect();
        assert_eq!(found, [("one:lib", "met true"), ("two:lib", "met true")]);
        assert_eq!((owner["one:lib"], owner["two:lib"]), (0, 1));
    }

    #[test]
    fn each_adapter_tests_alongside_the_others() {
        let mut repo = Repo::new();
        let meet = Arc::new(Meet::default());
        repo.fake.meet = Some(meet.clone());
        let other_file = repo.dir.path().join("web.src");
        fs::write(&other_file, "web").unwrap();
        let other = Fake {
            name: "other",
            targets: vec![Target {
                id: "other:web".into(),
                kind: TargetKind::Library,
                inputs: vec![other_file],
                deps: vec!["fake:lib".into()],
                stamps: Vec::new(),
            }],
            meet: Some(meet),
            ..repo.fake.clone()
        };
        let other = Fake {
            calls: Arc::default(),
            ..other
        };
        let d = repo.driver().with_adapter(other.clone());
        let r = d.test(&all()).unwrap();
        assert!(repo.fake.calls().contains(&"met true".to_string()));
        assert!(other.calls().contains(&"met true".to_string()));
        // Still reported in dependency order: lib before web.
        let names: Vec<_> = r.items.iter().map(|i| i.name.as_str()).collect();
        let pos = |n: &str| names.iter().position(|x| *x == n).unwrap();
        assert!(pos("fake:lib::one") < pos("other:web::one"), "{names:?}");
    }

    #[test]
    fn watch_runs_affected_tests_first_then_only_on_change() {
        let repo = Repo::new();
        let d = repo.driver();
        let mut w = Watcher::new(&d);

        let first = w.poll().unwrap().expect("first step runs");
        assert_eq!(first.changed, ["fake:lib", "fake:app", "fake:tool"]);
        assert_eq!(first.test.items.len(), 6);
        repo.fake.calls();

        assert_eq!(w.poll().unwrap(), None);
        assert!(repo.fake.calls().is_empty());

        repo.edit("lib", "lib v2");
        let step = w.poll().unwrap().expect("a change");
        assert_eq!(step.changed, ["fake:lib", "fake:app"]);
        assert_eq!(
            repo.fake.calls(),
            ["build fake:lib,fake:app", "test fake:lib", "test fake:app"]
        );
        assert_eq!(step.build.outcome, Outcome::Pass);
        let skipped = step
            .test
            .items
            .iter()
            .filter(|i| i.outcome == ItemOutcome::Skipped);
        assert_eq!(skipped.count(), 2, "tool is unchanged");

        assert_eq!(w.poll().unwrap(), None);
    }

    #[test]
    fn a_caller_can_act_on_a_change_itself_and_accept_it_when_done() {
        let repo = Repo::new();
        let d = repo.driver();
        let mut w = Watcher::new(&d);

        let first = w.changes().unwrap().expect("everything is new");
        assert_eq!(first.changed, ["fake:lib", "fake:app", "fake:tool"]);
        assert_eq!(first.targets, ["fake:lib", "fake:app", "fake:tool"]);
        assert!(repo.fake.calls().is_empty(), "looking builds nothing");
        // Not accepted, so still pending.
        assert_eq!(w.changes().unwrap(), Some(first.clone()));

        w.accept(first);
        assert_eq!(w.changes().unwrap(), None);

        repo.edit("lib", "lib v2");
        let step = w.changes().unwrap().expect("a change");
        assert_eq!(step.changed, ["fake:lib", "fake:app"]);
        assert_eq!(step.targets, ["fake:lib", "fake:app"]);
        w.accept(step);
        assert_eq!(w.changes().unwrap(), None);
        assert!(repo.fake.calls().is_empty());
    }

    #[test]
    fn an_edit_made_while_acting_on_a_change_is_reported_next() {
        let repo = Repo::new();
        let d = repo.driver();
        let mut w = Watcher::new(&d);
        w.accept(w.changes().unwrap().unwrap());

        repo.edit("lib", "lib v2");
        let step = w.changes().unwrap().unwrap();
        repo.edit("tool", "tool v2");
        w.accept(step);

        let next = w.changes().unwrap().expect("the later edit");
        assert_eq!(next.changed, ["fake:tool"]);
    }

    #[test]
    fn a_watch_step_that_fails_keeps_its_changes_for_the_next_step() {
        let repo = Repo::new();
        let d = repo.driver();
        let mut w = Watcher::new(&d);
        w.poll().unwrap();
        repo.fake.calls();

        repo.edit("lib", "lib v2");
        // The step's own graph() succeeds; the build's fails.
        *repo.fake.fail_targets_in.lock().unwrap() = Some(2);
        assert!(w.poll().is_err());
        repo.fake.calls();

        let step = w.poll().unwrap().expect("the change is still pending");
        assert_eq!(step.changed, ["fake:lib", "fake:app"]);
    }

    #[test]
    fn a_result_is_not_remembered_if_the_inputs_moved_during_the_run() {
        let mut repo = Repo::new();
        let lib = repo.dir.path().join("lib.src");
        repo.fake.edit_during_test = Some((lib, "lib v2"));
        repo.driver().test(&affected()).unwrap();
        repo.fake.edit_during_test = None;
        // Back to the content that was hashed, which the tests never saw.
        repo.edit("lib", "lib");
        let d = repo.driver();
        repo.fake.calls();

        d.test(&affected()).unwrap();
        assert_eq!(repo.fake.calls(), ["test fake:lib", "test fake:app"]);
        d.test(&affected()).unwrap();
        assert!(repo.fake.calls().is_empty());
    }

    /// An adapter that uses again what its compiler said it was, until told
    /// to look again. The compiler is updated while its tests run.
    struct Updated {
        compiler: Mutex<&'static str>,
        said: Mutex<Option<&'static str>>,
    }

    impl BuildAdapter for Updated {
        fn name(&self) -> &str {
            "updated"
        }
        fn look_again(&self) {
            *self.said.lock().unwrap() = None;
        }
        fn targets(&self) -> ToolResult<Vec<Target>> {
            let now = *self.compiler.lock().unwrap();
            let stamp = *self.said.lock().unwrap().get_or_insert(now);
            Ok(vec![Target {
                id: "updated:lib".into(),
                kind: TargetKind::Library,
                inputs: Vec::new(),
                deps: Vec::new(),
                stamps: vec![stamp.into()],
            }])
        }
        fn build(&self, _: &[String]) -> ToolResult<Vec<RunItem>> {
            Ok(Vec::new())
        }
        fn test(&self, _: &[String]) -> ToolResult<Vec<RunItem>> {
            *self.compiler.lock().unwrap() = "new";
            Ok(vec![RunItem {
                name: "updated:lib::one".into(),
                outcome: ItemOutcome::Pass,
                reason: None,
                error_code: None,
            }])
        }
    }

    #[test]
    fn a_result_is_not_remembered_if_the_compiler_changed_during_the_run() {
        let dir = tempfile::tempdir().unwrap();
        let d = Driver::new(dir.path()).with_adapter(Updated {
            compiler: Mutex::new("old"),
            said: Mutex::default(),
        });
        let ran = |r: Report| r.items[0].outcome;
        assert_eq!(ran(d.test(&affected()).unwrap()), ItemOutcome::Pass);
        assert_eq!(ran(d.test(&affected()).unwrap()), ItemOutcome::Pass);
        assert_eq!(ran(d.test(&affected()).unwrap()), ItemOutcome::Skipped);
    }

    #[test]
    fn spul_toml_adds_inputs_edges_and_env_to_targets() {
        let repo = Repo::new();
        let root = repo.dir.path();
        fs::create_dir_all(root.join("spec/examples")).unwrap();
        fs::write(root.join("spec/schema.json"), "{}").unwrap();
        fs::write(root.join("spec/examples/one.json"), "{}").unwrap();
        fs::write(
            root.join("spul.toml"),
            r#"
            [daemon]
            port = 1

            [build.targets."fake:tool"]
            inputs = ["spec", "spec/schema.json"]
            deps = ["fake:lib"]
            env = ["SPUL_BUILD_TEST_STAMP"]
            "#,
        )
        .unwrap();
        let d = repo.driver();
        let g = d.graph().unwrap();
        assert_eq!(g.node("fake:tool").unwrap().deps, ["fake:lib"]);
        d.test(&affected()).unwrap();
        repo.fake.calls();

        fs::write(root.join("spec/examples/one.json"), "{\"changed\":1}").unwrap();
        d.test(&affected()).unwrap();
        assert_eq!(repo.fake.calls(), ["test fake:tool"]);

        std::env::set_var("SPUL_BUILD_TEST_STAMP", "on");
        d.test(&affected()).unwrap();
        std::env::remove_var("SPUL_BUILD_TEST_STAMP");
        assert_eq!(repo.fake.calls(), ["test fake:tool"]);

        repo.edit("lib", "lib v2");
        d.test(&affected()).unwrap();
        assert_eq!(
            repo.fake.calls(),
            ["test fake:lib", "test fake:app", "test fake:tool"]
        );
    }

    /// A repo whose `fake:app` and `fake:tool` run in the world: both
    /// start from snapshot `base` (whose setup imports a helper), and
    /// `fake:tool`'s tests from `mobile`.
    fn world_repo() -> Repo {
        let repo = Repo::new();
        let root = repo.dir.path();
        fs::create_dir_all(root.join("snap")).unwrap();
        fs::write(
            root.join("snap/base.ts"),
            "import { h } from './helper.js';\nexport function make() {}\n",
        )
        .unwrap();
        fs::write(root.join("snap/helper.ts"), "export const h = 1;\n").unwrap();
        fs::write(root.join("snap/mobile.ts"), "export default 1;\n").unwrap();
        write_world_toml(root, 0);
        repo
    }

    fn write_world_toml(root: &Path, seed: u32) {
        fs::write(
            root.join("spul.toml"),
            format!(
                r#"
                [world]
                snapshot = "base"
                seed = {seed}

                [world.snapshots.base]
                setup = "snap/base.ts#make"

                [world.snapshots.mobile]
                setup = "snap/mobile.ts"

                [[world.overrides]]
                tests = "fake:tool::*"
                snapshot = "mobile"

                [build.targets."fake:app"]
                world = true

                [build.targets."fake:tool"]
                world = true
                "#
            ),
        )
        .unwrap();
    }

    #[test]
    fn a_target_in_the_world_that_records_is_not_the_one_that_replays() {
        let repo = world_repo();
        let config = repo.driver().config().unwrap();
        let hash = |recording: bool| {
            let mut targets = repo.fake.targets.clone();
            config
                .apply(repo.dir.path(), &mut targets, recording)
                .unwrap();
            let of = |id: &str| targets.iter().find(|t| t.id == id).unwrap().stamps.clone();
            (of("fake:app"), of("fake:lib"))
        };
        let (app, lib) = hash(false);
        let (recording_app, recording_lib) = hash(true);
        assert_ne!(app, recording_app);
        // Its tests open no session.
        assert_eq!(lib, recording_lib);
    }

    #[test]
    fn a_setup_change_reruns_exactly_the_targets_that_can_use_its_snapshot() {
        let repo = world_repo();
        let root = repo.dir.path();
        let d = repo.driver();
        let g = d.graph().unwrap();
        assert_eq!(
            g.node("fake:tool").unwrap().deps,
            [
                "world:snapshot:base",
                "world:snapshot:mobile",
                "world:table"
            ]
        );
        assert_eq!(
            g.node("fake:app").unwrap().deps,
            ["fake:lib", "world:snapshot:base", "world:table"]
        );
        d.test(&affected()).unwrap();
        repo.fake.calls();

        fs::write(root.join("snap/helper.ts"), "export const h = 2;\n").unwrap();
        d.test(&affected()).unwrap();
        assert_eq!(repo.fake.calls(), ["test fake:app", "test fake:tool"]);

        fs::write(root.join("snap/mobile.ts"), "export default 2;\n").unwrap();
        d.test(&affected()).unwrap();
        assert_eq!(repo.fake.calls(), ["test fake:tool"]);

        write_world_toml(root, 7);
        d.test(&affected()).unwrap();
        assert_eq!(repo.fake.calls(), ["test fake:app", "test fake:tool"]);
    }

    #[test]
    fn a_world_node_in_a_cycle_does_not_reach_the_adapter() {
        // A setup module that imports the package whose tests use it puts
        // the snapshot and the package in one cycle.
        let repo = world_repo();
        let root = repo.dir.path();
        let mut fake = repo.fake.clone();
        for t in &mut fake.targets {
            if t.id == "fake:app" {
                t.id = "npm:app".into();
            }
        }
        fs::write(root.join("snap/base.ts"), "import 'app';\n").unwrap();
        let toml = fs::read_to_string(root.join("spul.toml")).unwrap();
        fs::write(root.join("spul.toml"), toml.replace("fake:app", "npm:app")).unwrap();
        let d = Driver::new(root).with_adapter(fake.clone());
        let r = d.test(&all()).unwrap();
        assert!(
            r.items.iter().all(|i| i.outcome != ItemOutcome::ToolError),
            "{r:?}"
        );
        assert!(fake.calls().iter().all(|c| !c.contains("world:")));
    }

    #[test]
    fn world_nodes_are_never_built_or_tested() {
        let repo = world_repo();
        let d = repo.driver();
        let r = d.test(&all()).unwrap();
        assert!(
            r.items.iter().all(|i| !i.name.starts_with("world:")),
            "{r:?}"
        );
        let r = d.build(&BuildRunParams::default()).unwrap();
        assert!(r.items.iter().all(|i| !i.name.starts_with("world:")));
        // Watch names changed world nodes along with their dependents.
        let r = d
            .build(&BuildRunParams {
                targets: Some(vec!["world:snapshot:base".into(), "fake:app".into()]),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(outcomes(&r), [("fake:app", ItemOutcome::Pass)]);
        assert!(repo.fake.calls().iter().all(|c| !c.contains("world:")));
    }

    #[test]
    fn a_snapshot_key_folds_the_setup_hash_with_the_tests_world() {
        let repo = world_repo();
        let root = repo.dir.path();
        let d = repo.driver();
        let device = spul_protocol::world::Device {
            locale: Some("en-GB".into()),
            ..Default::default()
        };
        let key = d
            .snapshot_key("base", Some(&device), None, Some(3), None, None)
            .unwrap();
        let setup_hash = d
            .graph()
            .unwrap()
            .node("world:snapshot:base")
            .unwrap()
            .hash
            .clone();
        assert_eq!(key.name, "base");
        assert_eq!(key.setup, "snap/base.ts#make");
        assert_eq!(
            key.inputs,
            spul_protocol::world::snapshot_inputs(
                &setup_hash,
                Some(&device),
                None,
                Some(3),
                None,
                None
            )
        );

        fs::write(root.join("snap/helper.ts"), "export const h = 2;\n").unwrap();
        let changed = d
            .snapshot_key("base", Some(&device), None, Some(3), None, None)
            .unwrap();
        assert_ne!(changed.id(), key.id());
        let other_seed = d
            .snapshot_key("base", Some(&device), None, Some(4), None, None)
            .unwrap();
        assert_ne!(other_seed.id(), changed.id());

        let err = d
            .snapshot_key("ghost", None, None, None, None, None)
            .unwrap_err();
        assert!(matches!(err, ToolError::Internal(m) if m.contains("ghost")));
    }

    #[test]
    fn spul_toml_naming_an_unknown_target_is_a_tool_error() {
        let repo = Repo::new();
        fs::write(
            repo.dir.path().join("spul.toml"),
            "[build.targets.\"fake:ghost\"]\ninputs = [\"x\"]\n",
        )
        .unwrap();
        let err = repo.driver().graph().unwrap_err();
        assert!(matches!(err, ToolError::Internal(m) if m.contains("fake:ghost")));
    }

    #[test]
    fn the_spul_repo_declares_what_its_tests_read_beyond_their_package() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let d = Driver::new(root.canonicalize().unwrap())
            .with_adapter(crate::cargo::Cargo::with_runner(
                root.canonicalize().unwrap(),
                crate::cargo::TestRunner::Libtest,
            ))
            .with_adapter(Npm::new(root.canonicalize().unwrap()))
            .with_adapter(Python::new(root.canonicalize().unwrap()))
            .with_adapter(Ruby::new(root.canonicalize().unwrap()))
            .with_adapter(Components::new(root.canonicalize().unwrap()));
        let g = d.graph().unwrap();
        let client = g.node("npm:@spul/client").unwrap();
        assert!(
            client.deps.contains(&"cargo:spul".to_string()),
            "{client:?}"
        );
        let config = d.config().unwrap();
        for id in ["cargo:spul-protocol", "npm:@spul/client"] {
            let t = &config.build.targets[id];
            assert!(t.inputs.contains(&PathBuf::from("spec")), "{id}");
        }
    }

    #[test]
    fn watch_run_stops_when_told() {
        let repo = Repo::new();
        let d = repo.driver();
        let mut steps = 0;
        Watcher::new(&d).run(std::time::Duration::ZERO, |r| {
            assert!(r.is_ok());
            steps += 1;
            false
        });
        assert_eq!(steps, 1);
    }

    #[test]
    fn the_outcome_prefers_fail_then_tool_error() {
        let item = |o| RunItem {
            name: "x".into(),
            outcome: o,
            reason: None,
            error_code: None,
        };
        use ItemOutcome::*;
        let o = |v: Vec<ItemOutcome>| Report::from_items(v.into_iter().map(item).collect()).outcome;
        assert_eq!(o(vec![]), Outcome::Pass);
        assert_eq!(o(vec![Pass, Skipped]), Outcome::Pass);
        assert_eq!(o(vec![Pass, ToolError]), Outcome::ToolError);
        assert_eq!(o(vec![ToolError, Fail]), Outcome::Fail);
    }

    #[test]
    fn for_repo_picks_adapters_by_what_the_root_holds() {
        let t = tempfile::tempdir().unwrap();
        assert_eq!(Driver::for_repo(t.path()).adapters(), ["components"]);
        fs::write(t.path().join("Cargo.toml"), "").unwrap();
        fs::write(t.path().join("package.json"), r#"{"name":"x"}"#).unwrap();
        assert_eq!(
            Driver::for_repo(t.path()).adapters(),
            ["cargo", "npm", "components"]
        );
        // One with a lockfile is a project wherever it is.
        fs::remove_file(t.path().join("package.json")).unwrap();
        fs::create_dir_all(t.path().join("web")).unwrap();
        fs::write(t.path().join("web/package.json"), r#"{"name":"x"}"#).unwrap();
        assert_eq!(
            Driver::for_repo(t.path()).adapters(),
            ["cargo", "components"]
        );
        fs::write(t.path().join("web/yarn.lock"), "").unwrap();
        assert_eq!(
            Driver::for_repo(t.path()).adapters(),
            ["cargo", "npm", "components"]
        );
        // A pyproject.toml that only configures tools is no project.
        fs::create_dir_all(t.path().join("svc")).unwrap();
        fs::write(t.path().join("svc/pyproject.toml"), "[tool.x]\n").unwrap();
        assert_eq!(
            Driver::for_repo(t.path()).adapters(),
            ["cargo", "npm", "components"]
        );
        fs::write(
            t.path().join("svc/pyproject.toml"),
            "[project]\nname = \"svc\"\n",
        )
        .unwrap();
        assert_eq!(
            Driver::for_repo(t.path()).adapters(),
            ["cargo", "npm", "python", "components"]
        );
        fs::create_dir_all(t.path().join("shop")).unwrap();
        fs::write(t.path().join("shop/Gemfile"), "").unwrap();
        assert_eq!(
            Driver::for_repo(t.path()).adapters(),
            ["cargo", "npm", "python", "ruby", "components"]
        );
    }
}
