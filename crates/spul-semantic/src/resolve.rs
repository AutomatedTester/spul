//! Locator resolution. Ambiguity is an error, never a coin toss. Hidden
//! elements do not make a match ambiguous when one visible element matches.

use spul_protocol::{
    protocol::{Candidate, Locator, Node},
    tool::{ToolError, ToolResult},
};

use crate::frames::UNREAD;

/// What resolving a locator against a tree produced.
#[derive(Debug, Clone, PartialEq)]
pub enum Resolution {
    /// Exactly one node matched, or exactly one of those that matched is not
    /// hidden.
    One(String),
    /// Nothing matched.
    None,
    /// More than one matched, and not exactly one of them is visible. Each
    /// candidate, hidden or not, carries the shortest locator that would
    /// pick it alone.
    Ambiguous(Vec<Candidate>),
}

/// Resolves a locator against a tree.
///
/// A node matches when its role is the locator's role and, if the locator
/// names one, its accessible name equals the locator's name once runs of
/// whitespace are collapsed and the ends trimmed. `within` matches any
/// ancestor, not only the parent. A handle matches the node with that id.
///
/// When several nodes match, and exactly one of them does not have the state
/// `hidden`, that one is chosen: it is the only one a person can see. A
/// hidden node is still found when it is the only match.
pub fn resolve(tree: &Node, locator: &Locator) -> ToolResult<Resolution> {
    let found = matching(tree, locator)?;
    let mut visible = found.iter().filter(|(node, _)| !hidden(node));
    let chosen = match (visible.next(), visible.next(), found.as_slice()) {
        (Some((node, _)), None, _) | (None, _, [(node, _)]) => Some(node),
        _ => None,
    };
    Ok(match chosen {
        Some(node) => Resolution::One(node.id.clone()),
        None if found.is_empty() => Resolution::None,
        None => Resolution::Ambiguous(
            found
                .iter()
                .map(|(node, ancestors)| Candidate {
                    node: node.id.clone(),
                    locator: separating(tree, node, ancestors),
                })
                .collect(),
        ),
    })
}

/// Every node a locator matches, hidden or not, with its ancestors, root
/// first, in document order. None is an error if the tree has a frame that
/// could not be read: what matches may be in it.
pub fn matching<'a>(
    tree: &'a Node,
    locator: &Locator,
) -> ToolResult<Vec<(&'a Node, Vec<&'a Node>)>> {
    check(locator)?;
    let mut found = Vec::new();
    collect(tree, &mut Vec::new(), locator, &mut found);
    if let (true, Some(frame)) = (found.is_empty(), unread(tree)) {
        return Err(ToolError::Internal(format!(
            "Spul could not read what iframe \"{}\" shows, so it cannot tell whether \
             anything there matches",
            frame.name
        )));
    }
    Ok(found)
}

/// A frame whose page did not give its tree.
fn unread(node: &Node) -> Option<&Node> {
    if node.states.iter().any(|s| s == UNREAD) {
        return Some(node);
    }
    node.children.iter().find_map(unread)
}

fn hidden(node: &Node) -> bool {
    node.states.iter().any(|s| s == "hidden")
}

/// Refuses a locator that makes no sense. It names a role or a handle, never
/// both, and a role may come with a name or a part of one.
pub fn check(locator: &Locator) -> ToolResult<()> {
    match (&locator.role, &locator.handle) {
        (Some(_), Some(_)) => return Err(invalid("a locator takes a role or a handle, not both")),
        (None, None) => return Err(invalid("a locator needs a role or a handle")),
        (None, Some(_)) if locator.name.is_some() || locator.contains.is_some() => {
            return Err(invalid("a name needs a role"))
        }
        _ => {}
    }
    if locator.role.as_deref() == Some("") {
        return Err(invalid("a role cannot be empty"));
    }
    if let Some(part) = &locator.contains {
        if locator.name.is_some() {
            return Err(invalid("a locator takes a name or a part of one, not both"));
        }
        if part.trim().is_empty() {
            // Every name would have it.
            return Err(invalid("a part of a name cannot be blank"));
        }
    }
    if let Some(w) = &locator.within {
        check(w)?;
    }
    Ok(())
}

fn invalid(why: &str) -> ToolError {
    ToolError::Internal(format!("invalid locator: {why}"))
}

/// Collects every match with its ancestors, root first, in document order.
fn collect<'a>(
    node: &'a Node,
    ancestors: &mut Vec<&'a Node>,
    locator: &Locator,
    out: &mut Vec<(&'a Node, Vec<&'a Node>)>,
) {
    if matches(node, ancestors, locator) {
        out.push((node, ancestors.clone()));
    }
    ancestors.push(node);
    for c in &node.children {
        collect(c, ancestors, locator, out);
    }
    ancestors.pop();
}

fn matches(node: &Node, ancestors: &[&Node], locator: &Locator) -> bool {
    if !matches_self(node, locator) {
        return false;
    }
    match &locator.within {
        None => true,
        Some(w) => (0..ancestors.len()).any(|i| matches(ancestors[i], &ancestors[..i], w)),
    }
}

fn matches_self(node: &Node, locator: &Locator) -> bool {
    if let Some(h) = &locator.handle {
        return node.id == *h;
    }
    locator.role.as_deref() == Some(node.role.as_str()) && name_matches(locator, &node.name)
}

/// Whether `name` is the one the locator asks for, or has the part of a name
/// that it asks for, whitespace collapsed. Upper and lower case differ.
pub fn name_matches(locator: &Locator, name: &str) -> bool {
    let is = |want: &String| normalize(want) == normalize(name);
    let has = |part: &String| normalize(name).contains(&normalize(part));
    locator.name.as_ref().map_or(true, is) && locator.contains.as_ref().map_or(true, has)
}

/// `s` with each run of white space as one space, and none at the ends.
pub fn normalize(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn describe(node: &Node) -> Locator {
    Locator {
        role: Some(node.role.clone()),
        name: Some(normalize(&node.name)),
        ..Locator::default()
    }
}

/// Whether `locator`, which matches `target`, resolves to it: no other match
/// is in its way. Any other match is in the way of a hidden node, and only a
/// visible one in the way of a visible node.
fn picks(tree: &Node, locator: &Locator, target: &Node) -> bool {
    /// Whether a match in the way is found, stopping at the first.
    fn rival<'a>(
        node: &'a Node,
        ancestors: &mut Vec<&'a Node>,
        locator: &Locator,
        target: &Node,
    ) -> bool {
        if node.id != target.id
            && (hidden(target) || !hidden(node))
            && matches(node, ancestors, locator)
        {
            return true;
        }
        ancestors.push(node);
        let found = node
            .children
            .iter()
            .any(|c| rival(c, ancestors, locator, target));
        ancestors.pop();
        found
    }
    !rival(tree, &mut Vec::new(), locator, target)
}

/// The shortest locator that picks `node` alone: its own role and name, then
/// with one ancestor (nearest first), then with two, then its handle.
fn separating(tree: &Node, node: &Node, ancestors: &[&Node]) -> Locator {
    let own = describe(node);
    if picks(tree, &own, node) {
        return own;
    }
    let nearest_first: Vec<&Node> = ancestors.iter().rev().copied().collect();
    for (i, inner) in nearest_first.iter().enumerate() {
        let mut loc = own.clone();
        loc.within = Some(Box::new(describe(inner)));
        if picks(tree, &loc, node) {
            return loc;
        }
        for outer in &nearest_first[i + 1..] {
            let mut within = describe(inner);
            within.within = Some(Box::new(describe(outer)));
            let mut loc = own.clone();
            loc.within = Some(Box::new(within));
            if picks(tree, &loc, node) {
                return loc;
            }
        }
    }
    Locator {
        handle: Some(node.id.clone()),
        ..Locator::default()
    }
}
