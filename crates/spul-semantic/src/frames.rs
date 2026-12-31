//! One tree of a page and of what its frames show (`spec/probe.md`,
//! "Frames"). Each document's probe gives a tree of its own, with its own ids
//! and boxes. [`Frames`] puts them together, and knows whose node is whose.

use std::collections::HashMap;

use spul_protocol::protocol::{Bounds, Node, ProbeFrame, ProbeSnapshot, ProbeWheel};

use crate::{Look, Place, Shown};

/// A document with the documents in its frames.
pub(crate) struct Page {
    /// Named as [`Look::document`] is.
    pub document: Option<String>,
    pub snapshot: ProbeSnapshot,
    /// What the snapshot's `frames` show, in the same order.
    pub inside: Vec<Inside>,
}

/// What a frame shows.
pub(crate) enum Inside {
    /// A page, in this browsing context.
    Page(String, Box<Page>),
    /// No page with a probe.
    Nothing,
    /// A page that did not give its tree.
    Unread,
}

/// The state of a frame whose page did not give its tree.
pub(crate) const UNREAD: &str = "unread";

/// Where a document's viewport is in the top-level one.
#[derive(Debug, Clone, Copy)]
struct View {
    left: f64,
    top: f64,
    scale: f64,
}

impl View {
    const TOP: View = View {
        left: 0.0,
        top: 0.0,
        scale: 1.0,
    };

    fn of(&self, frame: &ProbeFrame) -> View {
        View {
            left: self.left + frame.left * self.scale,
            top: self.top + frame.top * self.scale,
            scale: self.scale * frame.scale,
        }
    }

    fn out(&self, b: Bounds) -> Bounds {
        Bounds {
            x: self.left + b.x * self.scale,
            y: self.top + b.y * self.scale,
            width: b.width * self.scale,
            height: b.height * self.scale,
        }
    }
}

/// A frame of the last tree.
#[derive(Debug, Clone)]
pub(crate) struct Frame {
    pub context: String,
    /// What its nodes' ids start with.
    prefix: String,
    view: View,
    /// The documents its nodes are in, the page first.
    around: Vec<Shown>,
}

impl Frame {
    /// A point of the top-level viewport, in the frame's own.
    pub(crate) fn point(&self, x: f64, y: f64) -> (f64, f64) {
        let View { left, top, scale } = self.view;
        ((x - left) / scale, (y - top) / scale)
    }

    /// A box of the top-level viewport, in the frame's own.
    pub(crate) fn own(&self, b: &Bounds) -> Bounds {
        let (x, y) = self.point(b.x, b.y);
        let scale = self.view.scale;
        Bounds {
            x,
            y,
            width: b.width / scale,
            height: b.height / scale,
        }
    }

    /// A turn of the wheel in the frame's viewport, in the top-level one.
    pub(crate) fn turn(&self, turn: ProbeWheel) -> ProbeWheel {
        let View { left, top, scale } = self.view;
        ProbeWheel {
            x: (left + turn.x * scale).round(),
            y: (top + turn.y * scale).round(),
            dx: turn.dx * scale,
            dy: turn.dy * scale,
        }
    }

    /// The id in the whole tree of a node of the frame's own.
    pub(crate) fn id(&self, node: &str) -> String {
        format!("{}{node}", self.prefix)
    }
}

/// What the trees so far had in their frames.
#[derive(Debug, Default)]
pub(crate) struct Frames {
    /// The page they are of.
    page: Option<String>,
    /// The version its own probe gave the last tree.
    version: Option<u64>,
    /// How often only a frame has changed.
    changes: u64,
    /// Each document in a frame of the last tree, with its version.
    parts: Vec<(String, Option<u64>)>,
    /// By the id of each frame's node, the document it showed last and how
    /// many it has shown.
    shown: HashMap<String, (Option<String>, u32)>,
    /// The frames of the last tree, by the ids of their nodes.
    frames: HashMap<String, Frame>,
}

impl Frames {
    /// The whole tree.
    pub(crate) fn join(&mut self, page: Page) -> Look {
        let document = page.document.clone();
        if self.page != document {
            *self = Frames {
                page: document.clone(),
                ..Frames::default()
            };
        }
        let own = page.snapshot.version;
        let before = std::mem::take(&mut self.parts);
        self.frames.clear();
        let root = self.put(page, "", View::TOP, &[], false, true);
        if self.version == Some(own) && self.parts != before {
            self.changes += 1;
        }
        self.version = Some(own);
        Look {
            document,
            version: own + self.changes,
            root,
        }
    }

    /// The tree of a page and its frames, as the whole tree has it.
    fn put(
        &mut self,
        page: Page,
        prefix: &str,
        view: View,
        around: &[Shown],
        hidden: bool,
        focused: bool,
    ) -> Node {
        let ProbeSnapshot {
            mut root,
            frames,
            version,
        } = page.snapshot;
        let mut around = around.to_vec();
        around.push(Shown {
            document: page.document,
            version,
        });
        if !prefix.is_empty() {
            adopt(&mut root, prefix, &view, hidden, focused);
        }
        for (frame, inside) in frames.iter().zip(page.inside) {
            let id = format!("{prefix}{}", frame.node);
            let Some(node) = find(&mut root, &id) else {
                continue;
            };
            let (context, page) = match inside {
                Inside::Page(context, page) => (context, *page),
                Inside::Nothing => continue,
                Inside::Unread => {
                    node.states.push(UNREAD.into());
                    self.parts.push((id, None));
                    continue;
                }
            };
            // Another document's probe numbers its nodes afresh.
            let shown = self.shown.entry(id.clone()).or_default();
            if shown.1 == 0 || shown.0 != page.document {
                *shown = (page.document.clone(), shown.1 + 1);
            }
            let prefix = match shown.1 {
                1 => format!("{id}/"),
                n => format!("{id}.{n}/"),
            };
            let view = view.of(frame);
            self.parts
                .push((prefix.clone(), Some(page.snapshot.version)));
            let known = Frame {
                context,
                prefix: prefix.clone(),
                view,
                around: [
                    &around[..],
                    &[Shown {
                        document: page.document.clone(),
                        version: page.snapshot.version,
                    }],
                ]
                .concat(),
            };
            self.frames.insert(id, known);
            let has = |state: &str| node.states.iter().any(|s| s == state);
            let (hidden, focused) = (has("hidden"), has("focused"));
            node.children = vec![self.put(page, &prefix, view, &around, hidden, focused)];
        }
        root
    }

    /// The frame that this node of the last tree is.
    pub(crate) fn frame(&self, node: &str) -> Option<&Frame> {
        self.frames.get(node)
    }

    /// The innermost frame that this node of the last tree is in.
    pub(crate) fn holding(&self, node: &str) -> Option<Frame> {
        self.frames
            .values()
            .filter(|frame| node.starts_with(&frame.prefix))
            .max_by_key(|frame| frame.prefix.len())
            .cloned()
    }

    /// Whose node of the last tree this is.
    pub(crate) fn place(&self, node: &str) -> Place {
        let inside = self
            .frames
            .values()
            .filter_map(|frame| Some((frame, node.strip_prefix(&frame.prefix)?)))
            .max_by_key(|(frame, _)| frame.prefix.len());
        Place {
            frame: inside.map(|(frame, _)| frame.context.clone()),
            node: inside.map_or(node, |(_, own)| own).to_owned(),
            around: match inside {
                Some((frame, _)) => frame.around.clone(),
                None => vec![Shown {
                    document: self.page.clone(),
                    version: self.version.unwrap_or_default(),
                }],
            },
        }
    }
}

/// Whether a node is a document shown in a page or a frame, and not an element
/// that an author gave this role.
pub fn is_page(node: &Node) -> bool {
    node.role == "document" && node.owner.is_some()
}

/// Makes a frame's nodes nodes of the whole tree.
fn adopt(node: &mut Node, prefix: &str, view: &View, hidden: bool, focused: bool) {
    node.id.insert_str(0, prefix);
    node.bounds = view.out(node.bounds);
    if hidden && !is_page(node) && !node.states.iter().any(|s| s == "hidden") {
        node.states.insert(0, "hidden".into());
    }
    if !focused {
        node.states.retain(|s| s != "focused");
    }
    for child in &mut node.children {
        adopt(child, prefix, view, hidden, focused);
    }
}

fn find<'a>(node: &'a mut Node, id: &str) -> Option<&'a mut Node> {
    if node.id == id {
        return Some(node);
    }
    node.children.iter_mut().find_map(|c| find(c, id))
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use spul_protocol::protocol::Locator;

    use super::*;

    /// A document with a frame and, under it, one node; `inside` is what the
    /// frame shows.
    fn page(document: &str, version: u64, states: &[&str], inside: Option<Page>) -> Page {
        let b = json!({"x": 10, "y": 20, "width": 100, "height": 50});
        let snapshot = json!({
            "version": version,
            "root": {
                "id": "n1", "role": "document", "name": document, "states": [], "actions": [],
                "bounds": b, "owner": "page",
                "children": [
                    {"id": "n2", "role": "iframe", "name": "", "states": states, "actions": [], "bounds": b, "children": []},
                    {"id": "n3", "role": "button", "name": "", "states": ["focused"], "actions": [], "bounds": b, "children": []},
                ],
            },
            "frames": [{"node": "n2", "left": 100, "top": 200, "scale": 0.5}],
        });
        Page {
            document: Some(document.into()),
            snapshot: serde_json::from_value(snapshot).unwrap(),
            inside: vec![inside.map_or(Inside::Nothing, |page| {
                let context = format!("context of {}", page.document.as_deref().unwrap());
                Inside::Page(context, page.into())
            })],
        }
    }

    fn ids(node: &Node) -> Vec<&str> {
        let mut out = vec![node.id.as_str()];
        out.extend(node.children.iter().flat_map(ids));
        out
    }

    fn get<'a>(node: &'a Node, id: &str) -> &'a Node {
        fn at<'a>(node: &'a Node, id: &str) -> Option<&'a Node> {
            if node.id == id {
                return Some(node);
            }
            node.children.iter().find_map(|c| at(c, id))
        }
        at(node, id).unwrap()
    }

    #[test]
    fn nodes_say_which_frame_they_are_in() {
        let mut frames = Frames::default();
        let deep = page("deep", 1, &[], None);
        let look = frames.join(page("top", 1, &[], Some(page("mid", 1, &[], Some(deep)))));
        assert_eq!(
            ids(&look.root),
            ["n1", "n2", "n2/n1", "n2/n2", "n2/n2/n1", "n2/n2/n2", "n2/n2/n3", "n2/n3", "n3"]
        );
        let place = |id| {
            let Place { frame, node, .. } = frames.place(id);
            (frame, node)
        };
        assert_eq!(place("n3"), (None, "n3".into()));
        assert_eq!(place("n2"), (None, "n2".into()));
        assert_eq!(place("n2/n3"), (Some("context of mid".into()), "n3".into()));
        assert_eq!(
            place("n2/n2/n3"),
            (Some("context of deep".into()), "n3".into())
        );
        // Boxes are where the page shows them.
        let deep = get(&look.root, "n2/n2/n3").bounds;
        assert_eq!((deep.x, deep.y), (152.5, 305.0));
        assert_eq!((deep.width, deep.height), (25.0, 12.5));
        assert_eq!(
            frames.frame("n2/n2").unwrap().point(152.5, 305.0),
            (10.0, 20.0)
        );
    }

    #[test]
    fn a_frame_passes_on_that_it_is_hidden_and_focused() {
        let mut frames = Frames::default();
        let mut look = |states| frames.join(page("top", 1, states, Some(page("in", 1, &[], None))));
        let plain = look(&[]).root;
        assert!(get(&plain, "n2/n3").states.is_empty());
        let hidden = look(&["hidden"]).root;
        assert_eq!(get(&hidden, "n2/n3").states, ["hidden"]);
        let focused = look(&["focused"]).root;
        assert_eq!(get(&focused, "n2/n3").states, ["focused"]);
    }

    #[test]
    fn another_document_in_a_frame_has_ids_of_its_own() {
        let mut frames = Frames::default();
        let mut last = |inside: &str| {
            let look = frames.join(page("top", 1, &[], Some(page(inside, 1, &[], None))));
            let id = look.root.children[0].children[0].id.clone();
            (id, look.version)
        };
        assert_eq!(last("first"), ("n2/n1".into(), 1));
        assert_eq!(last("first"), ("n2/n1".into(), 1));
        assert_eq!(last("second"), ("n2.2/n1".into(), 2));
        // Shown again, it may have been loaded again.
        assert_eq!(last("first"), ("n2.3/n1".into(), 3));
    }

    #[test]
    fn a_node_stands_still_while_the_documents_around_it_do() {
        let mut frames = Frames::default();
        let mut around = |top, inside, id: &str| {
            frames.join(page("top", top, &[], Some(page("in", inside, &[], None))));
            let around = frames.place(id).around;
            around.iter().map(|s| s.version).collect::<Vec<_>>()
        };
        assert_eq!(around(1, 1, "n3"), [1]);
        assert_eq!(around(1, 2, "n3"), [1]);
        assert_eq!(around(1, 2, "n2/n3"), [1, 2]);
        assert_eq!(around(4, 3, "n2/n3"), [4, 3]);
    }

    #[test]
    fn a_frame_that_did_not_answer_keeps_a_locator_from_finding_nothing() {
        let mut frames = Frames::default();
        let mut top = page("top", 1, &[], None);
        top.inside = vec![Inside::Unread];
        let look = frames.join(top);
        let role = |role: &str| Locator {
            role: Some(role.into()),
            ..Locator::default()
        };
        assert!(crate::resolve(&look.root, &role("link")).is_err());
        assert_eq!(
            crate::resolve(&look.root, &role("button")),
            Ok(crate::Resolution::One("n3".into()))
        );
        // It answers again.
        let look = frames.join(page("top", 1, &[], None));
        assert_eq!(look.version, 2);
        assert_eq!(
            crate::resolve(&look.root, &role("link")),
            Ok(crate::Resolution::None)
        );
    }

    #[test]
    fn a_change_in_a_frame_is_a_new_version() {
        let mut frames = Frames::default();
        let mut version = |top, inside| {
            let look = frames.join(page("top", top, &[], Some(page("in", inside, &[], None))));
            look.version
        };
        assert_eq!(version(1, 1), 1);
        assert_eq!(version(1, 2), 2);
        assert_eq!(version(1, 2), 2);
        assert_eq!(version(2, 2), 3);
        assert_eq!(version(2, 3), 4);
    }
}
