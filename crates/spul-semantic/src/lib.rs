//! The semantic app model: one tree of what a user can perceive and do.
//!
//! - [`resolve`] finds a node by role, name and the element it sits inside.
//! - [`TreeStore`] holds the latest tree for a page and applies the probe's
//!   versioned diffs.
//! - [`diff_trees`] turns one tree into another as ops the store can apply.
//!
//! The vocabulary the probe reports and the rest of Spul reads:
//!
//! - states: `hidden` (not visible, including a zero-size box), `disabled`,
//!   `focusable`, `focused`, `checked`, `selected`, `expanded`, `modal`,
//!   `readonly`, `required`, `invalid`;
//! - actions: `press` (tap or choose) and `type` (accepts text).

mod diff;
mod frames;
mod resolve;
mod store;
pub mod web;

pub use diff::diff_trees;
pub use frames::is_page;
pub use resolve::{check, matching, name_matches, normalize, resolve, Resolution};
pub use store::TreeStore;

use async_trait::async_trait;
use spul_protocol::{
    protocol::{Bounds, Node, ProbeAttributes, ProbeTexts, ProbeWheel},
    tool::{ToolError, ToolResult},
};

/// A page's tree at one moment.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    /// The document the tree is of, named as
    /// [`BrowserSession::document`](spul_browser::BrowserSession::document)
    /// does. Every page's tree starts at version 1, so the version alone
    /// cannot tell a page from the one that took its place. `None` if the
    /// source cannot tell.
    pub document: Option<String>,
    pub version: u64,
    pub root: Node,
}

/// Whose probe knows a node of the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// The frame it is in, by its browsing context; `None` for the app itself.
    pub frame: Option<String>,
    /// The id that the frame's own probe gave it.
    pub node: String,
    /// The documents it is in, the app's own first: all that has to stand
    /// still for the node to. Empty from a source with only one document.
    pub around: Vec<Shown>,
}

/// A document that a tree has a part of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    /// Named as [`Look::document`] is.
    pub document: Option<String>,
    /// The version its own probe gave that part.
    pub version: u64,
}

/// Where the tree comes from: in-page script, or the engine itself.
#[async_trait]
pub trait TreeSource: Send + Sync {
    /// The whole current tree, its version and its page.
    async fn look(&self) -> ToolResult<Look>;
    /// The whole current tree and its version.
    async fn snapshot(&self) -> ToolResult<(u64, Node)> {
        let look = self.look().await?;
        Ok((look.version, look.root))
    }
    /// Whose probe knows this node of the last tree, for a command about it.
    fn place(&self, node: &str) -> Place {
        Place {
            frame: None,
            node: node.to_owned(),
            around: Vec::new(),
        }
    }
    /// The id of the deepest node a hit-test at this point returns, if any.
    async fn hit_test(&self, x: f64, y: f64) -> ToolResult<Option<String>>;
    /// The same for a click that is meant for `node`: its id if the click
    /// reaches it through its label, as that of a checkbox hands it on.
    async fn hit_test_for(&self, x: f64, y: f64, _node: &str) -> ToolResult<Option<String>> {
        self.hit_test(x, y).await
    }
    /// The next turn of the wheel towards a node that a panel, not the page,
    /// cuts off, or towards `part` of it, a box of the viewport. Only panels in
    /// the node's own document count. `None` if none does, or the source
    /// cannot tell.
    async fn wheel(&self, _node: &str, _part: Option<&Bounds>) -> ToolResult<Option<ProbeWheel>> {
        Ok(None)
    }
    /// Attributes of `node` as the page wrote them. Empty if it is not an
    /// element, `None` if it is not there any more.
    async fn attributes(
        &self,
        _node: &str,
        _names: Vec<String>,
    ) -> ToolResult<Option<ProbeAttributes>> {
        Err(ToolError::NotImplemented(
            "checking an attribute of this app",
        ))
    }
    /// Everything that each of `nodes` says, or `None` for one that is not
    /// there any more.
    async fn texts(&self, _nodes: Vec<String>) -> ToolResult<ProbeTexts> {
        Err(ToolError::NotImplemented("checking the text of this app"))
    }
}

/// The stub callers use until the web tree source is wired to a browser.
#[derive(Debug, Default)]
pub struct Unimplemented;

const NI: ToolError = ToolError::NotImplemented("tree source");

#[async_trait]
impl TreeSource for Unimplemented {
    async fn look(&self) -> ToolResult<Look> {
        Err(NI)
    }
    async fn hit_test(&self, _: f64, _: f64) -> ToolResult<Option<String>> {
        Err(NI)
    }
}

/// Every node of a tree, parents before children.
pub(crate) fn walk<'a>(root: &'a Node, out: &mut Vec<&'a Node>) {
    out.push(root);
    for c in &root.children {
        walk(c, out);
    }
}

/// Every id in the tree, or an error naming the first repeated one.
pub(crate) fn unique_ids(root: &Node) -> ToolResult<std::collections::HashSet<String>> {
    let mut all = Vec::new();
    walk(root, &mut all);
    let mut ids = std::collections::HashSet::with_capacity(all.len());
    for n in all {
        if !ids.insert(n.id.clone()) {
            return Err(ToolError::Internal(format!(
                "node id {} appears more than once in the tree",
                n.id
            )));
        }
    }
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_stub_tree_source_reports_tool_errors() {
        assert_eq!(Unimplemented.snapshot().await, Err(NI));
        assert_eq!(Unimplemented.hit_test(1.0, 1.0).await, Err(NI));
    }
}
