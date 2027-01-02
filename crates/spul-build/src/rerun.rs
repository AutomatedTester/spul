//! Building and testing single nodes, with no memory of how their tests went
//! before and a limit on how long they may take: for a caller that breaks
//! code to see whether a test notices, and so may make a test hang.

use std::{collections::BTreeSet, path::PathBuf, time::Duration};

use spul_protocol::{
    protocol::{ItemOutcome, RunItem},
    tool::{ToolError, ToolResult},
};

use crate::{
    driver::Driver,
    impact::{changed_by_files, Edits},
};

/// What the tests of one node did.
#[derive(Debug)]
pub struct Alone {
    pub items: ToolResult<Vec<RunItem>>,
    /// Whether they, or the build before them, were stopped at the limit.
    pub stopped: bool,
}

impl Driver {
    /// The targets a change to `files` reaches that another such target
    /// depends on or can open, each after those it depends on itself. The tests of the
    /// others read what these build, and an adapter builds only the target
    /// it tests.
    pub fn built_between(&self, files: &[PathBuf]) -> ToolResult<Vec<String>> {
        let (targets, owner) = self.targets()?;
        let graph = crate::graph::Graph::new(self.root(), &targets)?;
        let edits = Edits {
            files: files.to_vec(),
            config: None,
        };
        let changed = changed_by_files(self.root(), &targets, &edits.files);
        let mut reached: BTreeSet<&str> = BTreeSet::new();
        let mut needed: BTreeSet<&str> = BTreeSet::new();
        for node in graph.nodes() {
            let below: Vec<&str> = node
                .deps
                .iter()
                .map(String::as_str)
                .filter(|d| reached.contains(d))
                .collect();
            if below.is_empty() && !node.members.iter().any(|m| changed.contains_key(m)) {
                continue;
            }
            needed.extend(below);
            // Targets that depend on each other need each other built.
            if node.members.len() > 1 {
                needed.insert(&node.id);
            }
            reached.insert(&node.id);
        }
        let opened = self.opened(&graph, &owner)?;
        let tests = opened
            .iter()
            .filter(|(id, _)| reached.contains(id.as_str()));
        let apps = tests.flat_map(|(_, apps)| apps).map(String::as_str);
        needed.extend(apps.filter(|app| reached.contains(app)));
        Ok(graph
            .nodes()
            .filter(|n| needed.contains(n.id.as_str()))
            .flat_map(|n| n.members.iter().filter(|m| owner.contains_key(*m)))
            .cloned()
            .collect())
    }

    /// Builds `target` alone, unless it is as its last build from the same
    /// inputs left it: whether it built.
    pub fn build_alone(&self, target: &str, limit: Duration) -> ToolResult<bool> {
        let (graph, owner) = self.plan()?;
        let adapter = &self.adapters[*owner.get(target).ok_or_else(|| unknown(target))?];
        let mut nodes = graph.nodes();
        let node = nodes.find(|n| n.members.iter().any(|m| m == target));
        let node = node.ok_or_else(|| unknown(target))?;
        let limited = self.commands.limit(limit);
        let items = adapter.build_hashed(&[target.to_owned()], &[&node.hash])?;
        if limited.stopped() {
            return Err(ToolError::Internal(format!(
                "building {target} took longer than it was given"
            )));
        }
        Ok(items
            .iter()
            .all(|i| matches!(i.outcome, ItemOutcome::Pass | ItemOutcome::Skipped)))
    }

    /// Runs the tests of the node `id` alone, and remembers no result. What
    /// [`build_alone`](Self::build_alone) built is not built again for them,
    /// but is after them.
    pub fn test_alone(&self, id: &str, limit: Duration) -> ToolResult<Alone> {
        let (graph, owner) = self.plan()?;
        let node = graph.node(id).ok_or_else(|| unknown(id))?;
        let index = node.members.iter().find_map(|m| owner.get(m)).copied();
        let index = index.ok_or_else(|| unknown(id))?;
        let members: Vec<String> = node
            .members
            .iter()
            .filter(|m| owner.get(*m) == Some(&index))
            .cloned()
            .collect();
        let limited = self.commands.limit(limit);
        let ran = self.adapters[index].test_hashed_nodes(&[&members], &[&node.hash]);
        // Tests can take away what a build wrote where no one looks for it.
        for (target, by) in &owner {
            self.adapters[*by].build_again(std::slice::from_ref(target));
        }
        Ok(Alone {
            items: ran.into_iter().next().unwrap_or_else(|| Err(unknown(id))),
            stopped: limited.stopped(),
        })
    }
}

fn unknown(id: &str) -> ToolError {
    ToolError::Internal(format!("no target named {id} to run"))
}
