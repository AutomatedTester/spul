//! The build driver: adapters to each project's own compiler, joined into one
//! hashed, acyclic dependency graph.
//!
//! - [`cargo::Cargo`], [`npm::Npm`], [`python::Python`] and [`ruby::Ruby`]
//!   wrap each ecosystem's own tools; [`components::Components`] builds the harness
//!   pages of the components `spul.toml` declares and runs their tests.
//! - [`graph::Graph`] joins their targets into one acyclic graph, hashing
//!   each node over its inputs and its dependencies' hashes. [`world`] and
//!   [`services`] add what `spul.toml` declares, from snapshots to slices.
//! - [`driver::Driver`] builds and tests through the adapters, skipping a
//!   node whose hash and last (passing) result are unchanged, and
//!   [`driver::Watcher`] reruns what a change affects.
//! - [`pick`] is how a run is for some of a target's tests only.
//! - [`impact`] says which nodes' tests a change since a commit reaches.
//!
//! [`Unimplemented`] remains for callers that want an adapter that answers
//! every call with a tool error.

mod aliases;
mod angular;
mod built;
pub mod cargo;
mod commands;
pub mod components;
pub mod driver;
pub mod files;
pub mod graph;
pub mod impact;
pub mod junit;
mod lead;
mod lock;
pub mod npm;
mod output;
pub mod pick;
mod projects;
pub mod python;
pub mod rerun;
pub mod ruby;
mod runners;
pub mod services;
#[cfg_attr(windows, path = "system_windows.rs")]
#[cfg_attr(not(windows), path = "system_unix.rs")]
mod system;
pub mod timing;
mod vite;
pub mod workers;
pub mod world;

use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub use commands::Commands;
pub use lead::moved;
use spul_protocol::{
    protocol::RunItem,
    tool::{ToolError, ToolResult},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetKind {
    Library,
    Binary,
    Test,
}

/// One node of the static dependency layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// Stable id, such as `cargo:spul-protocol`, `npm:@spul/probe-web`,
    /// `py:spul-probe` or `rb:shop`.
    pub id: String,
    pub kind: TargetKind,
    /// Files whose content feeds this target's hash.
    pub inputs: Vec<PathBuf>,
    /// Ids of targets this one depends on.
    pub deps: Vec<String>,
    /// Facts outside the files that change what the target does, such as a
    /// compiler version or an environment variable, also fed to its hash.
    pub stamps: Vec<String>,
}

/// One node's test results, and how long they took where that is known.
pub type Timed = (ToolResult<Vec<RunItem>>, Option<Duration>);

/// Runs `test` for each node in turn, timing each.
pub(crate) fn one_by_one(
    nodes: &[&[String]],
    hashes: &[&str],
    test: impl Fn(&[String], &str) -> ToolResult<Vec<RunItem>>,
) -> Vec<Timed> {
    nodes
        .iter()
        .zip(hashes)
        .map(|(targets, hash)| {
            let start = Instant::now();
            let ran = test(targets, hash);
            (ran, Some(start.elapsed()))
        })
        .collect()
}

/// Wraps one ecosystem's existing build and test tools.
pub trait BuildAdapter: Send + Sync {
    /// Short name, such as `cargo` or `npm`.
    fn name(&self) -> &str;
    /// Has the next [`targets`](Self::targets) find everything out anew,
    /// for an adapter that uses again what a tool said a moment ago. Called
    /// before the graph that decides whether tests ran on what their
    /// results are kept for: a compiler updated meanwhile is not a file.
    fn look_again(&self) {}
    /// Every target and its static edges.
    fn targets(&self) -> ToolResult<Vec<Target>>;
    /// Builds the named targets with the project's own compiler.
    fn build(&self, targets: &[String]) -> ToolResult<Vec<RunItem>>;
    /// [`build`](Self::build), given the dependency hash of each target's
    /// node as well. An adapter that can tell that a target is as its last
    /// build from those inputs left it answers without building it. By
    /// default everything is built.
    fn build_hashed(&self, targets: &[String], hashes: &[&str]) -> ToolResult<Vec<RunItem>> {
        let _ = hashes;
        self.build(targets)
    }
    /// Has the next build of these targets run, whatever is known of their
    /// last one.
    fn build_again(&self, targets: &[String]) {
        let _ = targets;
    }
    /// Runs the named test targets.
    fn test(&self, targets: &[String]) -> ToolResult<Vec<RunItem>>;
    /// Runs the tests of several graph nodes, each given as its targets,
    /// and answers with each node's result in the same order. An adapter
    /// whose tool can run them all in one go, sharing its build and its
    /// parallelism, overrides this; by default each node runs on its own.
    fn test_nodes(&self, nodes: &[&[String]]) -> Vec<ToolResult<Vec<RunItem>>> {
        nodes.iter().map(|targets| self.test(targets)).collect()
    }
    /// [`test_nodes`](Self::test_nodes), given each node's dependency hash
    /// as well (`hashes[i]` is `nodes[i]`'s). An adapter whose tests start
    /// processes that record runs, such as a daemon, hands each node's hash
    /// on to them (npm's sets `SPUL_DEP_HASH`), so those runs say which
    /// inputs they ran on. By default the hashes go unused.
    fn test_hashed_nodes(
        &self,
        nodes: &[&[String]],
        hashes: &[&str],
    ) -> Vec<ToolResult<Vec<RunItem>>> {
        let _ = hashes;
        self.test_nodes(nodes)
    }
    /// Hands the adapter the commands to run its own among, so that
    /// [`Driver::stop`](driver::Driver::stop) stops them. By default they are not stopped.
    fn run_among(&mut self, commands: Commands) {
        let _ = commands;
    }
    /// Says how many test files to run at once from now on, where this
    /// adapter has a say in that. `None` leaves it to the project's own
    /// script, or to what the machine has room for.
    fn set_workers(&self, workers: Option<NonZeroUsize>) {
        let _ = workers;
    }
    /// [`test_hashed_nodes`](Self::test_hashed_nodes), with how long each
    /// node's tests took where the adapter can tell, so tests can be
    /// ordered by what they cost. By default only a node run by itself is
    /// timed.
    fn test_timed_nodes(&self, nodes: &[&[String]], hashes: &[&str]) -> Vec<Timed> {
        let start = Instant::now();
        let ran = self.test_hashed_nodes(nodes, hashes);
        let took = (nodes.len() == 1).then(|| start.elapsed());
        ran.into_iter().map(|r| (r, took)).collect()
    }
    /// Where each target's tests are: the directory of its project, or the
    /// test file itself. None by default, for an adapter that cannot run
    /// some of a target's tests.
    fn places(&self) -> ToolResult<Vec<(String, PathBuf)>> {
        Ok(Vec::new())
    }
    /// What those tests are written in.
    fn language(&self) -> pick::Language {
        pick::Language::JavaScript
    }
    /// Whether [`test_picked`](Self::test_picked) can run the part of a
    /// target's test files that falls to one of several machines. The tests
    /// of one that cannot go whole to one of them.
    fn splits(&self) -> bool {
        false
    }
    /// Runs the tests of one node, given as its targets, that `pick` is for,
    /// with its dependency hash as in
    /// [`test_hashed_nodes`](Self::test_hashed_nodes). What is not of them is
    /// left out of the items, but for what kept them from running.
    /// [`ToolError::NotImplemented`] says that it cannot pick.
    fn test_picked(
        &self,
        targets: &[String],
        hash: &str,
        pick: &pick::Pick,
    ) -> ToolResult<Vec<RunItem>> {
        let _ = (targets, hash, pick);
        Err(ToolError::NotImplemented(
            "running some of a target's tests",
        ))
    }
    /// Runs the static checks of the named targets, such as a package's type
    /// check, one item per check. None by default.
    fn check_targets(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        let _ = targets;
        Ok(Vec::new())
    }
    /// Runs the static checks that are of no one target, such as a
    /// workspace's formatting and lints, one item per check. None by default.
    fn check(&self) -> ToolResult<Vec<RunItem>> {
        Ok(Vec::new())
    }
}

/// The stub for callers with no build driver.
#[derive(Debug, Default)]
pub struct Unimplemented;

const NI: ToolError = ToolError::NotImplemented("build adapter");

impl BuildAdapter for Unimplemented {
    fn name(&self) -> &str {
        "unimplemented"
    }
    fn targets(&self) -> ToolResult<Vec<Target>> {
        Err(NI)
    }
    fn build(&self, _: &[String]) -> ToolResult<Vec<RunItem>> {
        Err(NI)
    }
    fn test(&self, _: &[String]) -> ToolResult<Vec<RunItem>> {
        Err(NI)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stub_reports_a_tool_error() {
        let a: &dyn BuildAdapter = &Unimplemented;
        assert_eq!(a.targets(), Err(NI));
    }
}
