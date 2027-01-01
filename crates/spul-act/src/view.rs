//! What of the tree a person can see without scrolling: a frame shows its page
//! in a viewport of its own, inside that of the page around it.

use spul_protocol::protocol::{Bounds, Node};
use spul_semantic::is_page;

/// What a page or a frame shows of itself, and what is still to be scrolled
/// into the middle of it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Cut<'t> {
    /// The document to scroll.
    pub page: &'t Node,
    /// What of its viewport can be seen.
    pub seen: Bounds,
    /// What is out of view: the target, or a frame around it.
    pub what: Bounds,
    /// The id of that.
    pub node: &'t str,
}

/// What `viewport` shows of a box; with no width or height, nothing.
pub(crate) fn clip(b: &Bounds, viewport: &Bounds) -> Bounds {
    let x = b.x.max(viewport.x);
    let y = b.y.max(viewport.y);
    Bounds {
        x,
        y,
        width: (b.x + b.width).min(viewport.x + viewport.width) - x,
        height: (b.y + b.height).min(viewport.y + viewport.height) - y,
    }
}

pub(crate) fn centre(b: &Bounds) -> (f64, f64) {
    (b.x + b.width / 2.0, b.y + b.height / 2.0)
}

pub(crate) fn inside(b: &Bounds, (x, y): (f64, f64)) -> bool {
    x >= b.x && y >= b.y && x < b.x + b.width && y < b.y + b.height
}

/// A document around a node.
pub(crate) struct Around<'t> {
    pub page: &'t Node,
    /// What can be seen of its viewport.
    seen: Bounds,
    /// The id of the frame that shows it, or its own.
    pub frame: &'t str,
}

/// The documents around a node, the page first.
pub(crate) fn pages<'t>(root: &'t Node, id: &str) -> Vec<Around<'t>> {
    let mut path = Vec::new();
    crate::pipeline::path_to(root, id, &mut path);
    let mut seen = root.bounds;
    let mut out = Vec::new();
    for (i, page) in path.iter().copied().enumerate() {
        if page.id != root.id && !is_page(page) {
            continue;
        }
        seen = clip(&page.bounds, &seen);
        let frame = &path[i.saturating_sub(1)].id;
        out.push(Around { page, seen, frame });
    }
    out
}

/// What can be seen where the node is, which the frames around it cut.
pub(crate) fn seen_around(root: &Node, id: &str) -> Bounds {
    pages(root, id).last().map_or(root.bounds, |p| p.seen)
}

/// The node as its own document shows it, with nothing to scroll to but what
/// a panel hides.
pub(crate) fn shown<'t>(root: &'t Node, target: &'t Node) -> Cut<'t> {
    let around = pages(root, &target.id).pop();
    Cut {
        page: around.as_ref().map_or(root, |p| p.page),
        seen: around.map_or(root.bounds, |p| p.seen),
        what: target.bounds,
        node: &target.id,
    }
}

/// Whether a frame in this document is at the point.
pub(crate) fn over_frame(page: &Node, at: (f64, f64)) -> bool {
    page.children.iter().any(|n| {
        if n.children.iter().any(is_page) || n.role == "iframe" {
            inside(&n.bounds, at)
        } else {
            over_frame(n, at)
        }
    })
}

/// What to scroll next to bring the node's centre into view, or `None` if it
/// is there. A frame is scrolled first, unless it is out of view itself.
pub(crate) fn cut<'t>(root: &'t Node, target: &'t Node) -> Option<Cut<'t>> {
    cut_part(root, &target.id, target.bounds)
}

/// What to scroll next to bring the centre of `what`, which is in the document
/// of this node, into view.
pub(crate) fn cut_part<'t>(root: &'t Node, mut node: &'t str, mut what: Bounds) -> Option<Cut<'t>> {
    for Around { page, seen, frame } in pages(root, node).into_iter().rev() {
        let is_top = page.id == root.id;
        if inside(&page.bounds, centre(&what)) {
            continue;
        }
        if is_top || (seen.width >= 1.0 && seen.height >= 1.0) {
            return Some(Cut {
                page,
                seen,
                what,
                node,
            });
        }
        what = page.bounds;
        node = frame;
    }
    None
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use spul_protocol::protocol::Owner;

    use super::*;

    fn node(id: &str, role: &str, bounds: [f64; 4], children: Vec<Node>) -> Node {
        let [x, y, width, height] = bounds;
        let mut node: Node = serde_json::from_value(json!({
            "id": id, "role": role, "name": "", "states": [], "actions": [],
            "bounds": {"x": x, "y": y, "width": width, "height": height},
            "children": [],
        }))
        .unwrap();
        if role == "document" {
            node.owner = Some(Owner::Page);
        }
        node.children = children;
        node
    }

    /// A page of 800 by 600 with a frame at `frame`, and a button in it.
    fn page(frame: [f64; 4], button: [f64; 4]) -> Node {
        let button = node("f/b", "button", button, vec![]);
        let shown = node("f/r", "document", frame, vec![button]);
        let frame = node("f", "iframe", frame, vec![shown]);
        node("r", "document", [0.0, 0.0, 800.0, 600.0], vec![frame])
    }

    /// The document to scroll for the button, and the box to bring into view.
    fn to_scroll(root: &Node) -> Option<(&str, f64)> {
        let button = &root.children[0].children[0].children[0];
        cut(root, button).map(|c| (c.page.id.as_str(), c.what.y))
    }

    #[test]
    fn what_a_frame_shows_in_view_needs_no_scrolling() {
        let root = page([0.0, 100.0, 300.0, 200.0], [10.0, 150.0, 50.0, 20.0]);
        assert_eq!(to_scroll(&root), None);
    }

    #[test]
    fn a_frame_that_shows_is_scrolled_itself() {
        let root = page([0.0, 100.0, 300.0, 200.0], [10.0, 550.0, 50.0, 20.0]);
        assert_eq!(to_scroll(&root), Some(("f/r", 550.0)));
    }

    #[test]
    fn a_frame_out_of_view_is_brought_into_view_first() {
        let root = page([0.0, 900.0, 300.0, 200.0], [10.0, 2000.0, 50.0, 20.0]);
        assert_eq!(to_scroll(&root), Some(("r", 900.0)));
        // One that already shows the button is scrolled past to the button.
        let root = page([0.0, 900.0, 300.0, 200.0], [10.0, 1050.0, 50.0, 20.0]);
        assert_eq!(to_scroll(&root), Some(("r", 1050.0)));
    }

    #[test]
    fn a_frame_shows_only_what_the_page_around_it_does() {
        let root = page([0.0, 500.0, 300.0, 200.0], [10.0, 550.0, 50.0, 100.0]);
        let seen = seen_around(&root, "f/b");
        assert_eq!((seen.y, seen.height), (500.0, 100.0));
        assert_eq!(seen_around(&root, "f").height, 600.0);
    }
}
