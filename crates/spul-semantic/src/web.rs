//! The semantic tree of a web page, built in the page by the probe in
//! `probe/web/src/tree.ts` and read over WebDriver BiDi through
//! [`BrowserSession`].
//!
//! The probe ships as `probe/web/generated/tree.js` (see `npm run bundle -w
//! probe/web`). [`preload_script`] wraps it in the preload function the
//! browser runs before any page script: it starts the tree probe on the
//! channel the browser hands it and registers `snapshot`, `hitTest`, `attributes`, `texts`,
//! `choose`, `chosen`, `fill` and `filled` handlers on `globalThis.__spulProbe`, which
//! [`BrowserSession::probe_call`] calls.

use std::{
    collections::HashSet,
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use async_trait::async_trait;
use serde_json::Value;
use spul_browser::{browser::BrowserKind, BrowserSession, Snapshot};
use spul_protocol::{
    protocol::{
        Bounds, Node, ProbeAttributes, ProbeCommand, ProbeSnapshot, ProbeTexts, ProbeWheel,
    },
    tool::{ToolError, ToolResult},
};

use crate::{
    frames::{is_page, Frames, Inside, Page},
    Look, Place, TreeSource,
};

/// How many frames deep a tree goes.
const MAX_DEPTH: usize = 16;

/// The tree probe as a plain script that defines `var __spulTree`, whose
/// `createTreeProbe` starts it.
pub const TREE_PROBE: &str = include_str!("../../../probe/web/generated/tree.js");

/// The preload function that installs the tree probe in every document. Only
/// the top-level one tells of its tree's changes: frames share the probe
/// channel, and theirs could not be told apart from the page's.
///
/// `globalThis.__spulProbe` is shared by every probe: an object with a
/// `handlers` map from command type to function and a `call(command)` that
/// dispatches on `command.type`. A probe creates it if it is missing and
/// adds its own handlers; it never replaces the object.
pub fn preload_script() -> String {
    format!(
        r#"(send) => {{
{TREE_PROBE}
const spul = (globalThis.__spulProbe ??= {{
  handlers: {{}},
  call(command) {{
    const handle = this.handlers[command.type];
    if (!handle) throw new Error(`the probe has no handler for ${{command.type}}`);
    return handle(command);
  }},
}});
const isTop = window === window.top;
// The idle probe reports the tree version with each idle; keep the latest.
const tell = (message) => {{
  if (message.type === "tree.diff") spul.version = message.diff.to_version;
  send(message);
}};
// A window that a script opened shows its first page in place of the empty
// one it had, and does not run this again.
const tree = () => {{
  const last = spul.tree;
  if (last?.doc !== document) {{
    last?.stop();
    spul.tree = __spulTree.createTreeProbe(document, isTop ? tell : undefined, last?.reached());
    if (isTop) spul.version = spul.tree.reached().version;
  }}
  return spul.tree;
}};
if (isTop) tree();
spul.handlers.snapshot = () => {{
  const snapshot = tree().snapshot();
  spul.frames = tree().windows();
  return snapshot;
}};
spul.handlers.hitTest = (command) => tree().hitTest(command.x, command.y, command.node);
spul.handlers.wheel = (command) => tree().wheel(command.node, command.bounds);
spul.handlers.attributes = (command) => tree().attributes(command.node, command.names);
spul.handlers.texts = (command) => tree().texts(command.nodes);
// The idle probe marks the choice before the page hears of it.
const mark = () => spul.handlers.mark?.({{type: "mark"}});
spul.handlers.choose = (command) => tree().choose(command.node, mark);
spul.handlers.chosen = () => tree().chosen();
spul.handlers.fill = (command) => tree().fill(command.node, command.text, command.locale);
spul.handlers.filled = () => tree().filled();
}}"#
    )
}

/// A [`TreeSource`] backed by the tree probe in a browser page.
pub struct WebTree {
    browser: Arc<dyn BrowserSession>,
    frames: Mutex<Frames>,
    /// The frames that did not answer the last time, by their browsing
    /// contexts.
    silent: Mutex<HashSet<String>>,
}

/// How long a frame has to give its tree. The page waits for no longer: a
/// person can use it while an advert in it is busy.
const FRAME_ANSWERS: Duration = Duration::from_secs(5);

/// How long one has that did not answer the last time.
const STILL_SILENT: Duration = Duration::from_millis(250);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl WebTree {
    /// Installs the tree probe so it runs in every page the browser loads
    /// from now on.
    pub async fn install(browser: Arc<dyn BrowserSession>) -> ToolResult<Self> {
        browser.add_preload_script(&preload_script()).await?;
        Ok(WebTree {
            browser,
            frames: Mutex::default(),
            silent: Mutex::default(),
        })
    }

    fn frames(&self) -> MutexGuard<'_, Frames> {
        lock(&self.frames)
    }

    fn silent(&self) -> MutexGuard<'_, HashSet<String>> {
        lock(&self.silent)
    }

    /// The tree of a frame's document, or of the page's, and those in it.
    /// `None` if no probe is there.
    fn page<'a>(
        &'a self,
        frame: Option<&'a str>,
        depth: usize,
    ) -> Pin<Box<dyn Future<Output = ToolResult<Option<Page>>> + Send + 'a>> {
        Box::pin(async move {
            let said = match frame {
                None => self.browser.probe_snapshot(None).await?,
                Some(frame) => self.frame_snapshot(frame).await?,
            };
            let Some(said) = said else {
                return Ok(None);
            };
            let snapshot: ProbeSnapshot = serde_json::from_value(said.reply)
                .map_err(|e| internal(format!("the probe's snapshot: {e}")))?;
            let inside = said.frames.into_iter().map(|context| async move {
                let Some(context) = context else {
                    return Inside::Nothing;
                };
                if depth == MAX_DEPTH {
                    return Inside::Unread;
                }
                match self.page(Some(&context), depth + 1).await {
                    Ok(Some(page)) => Inside::Page(context, page.into()),
                    Ok(None) => Inside::Nothing,
                    Err(_) => Inside::Unread,
                }
            });
            Ok(Some(Page {
                document: said.document,
                inside: futures_util::future::join_all(inside).await,
                snapshot,
            }))
        })
    }

    /// Asks a frame's document for its tree. One that was too busy to answer
    /// has less time the next time, so that it holds up one look and no more.
    async fn frame_snapshot(&self, frame: &str) -> ToolResult<Option<Snapshot>> {
        let limit = match self.silent().contains(frame) {
            true => STILL_SILENT,
            false => FRAME_ANSWERS,
        };
        let asked = tokio::time::timeout(limit, self.browser.probe_snapshot(Some(frame))).await;
        let Ok(answer) = asked else {
            self.silent().insert(frame.to_owned());
            return Err(internal("the frame does not answer"));
        };
        self.silent().remove(frame);
        answer
    }

    /// The id that a document's own probe gives for the deepest node at a
    /// point of its viewport, or that of `aim` if a click there is meant for
    /// it and reaches it.
    async fn hit(
        &self,
        frame: Option<&str>,
        x: f64,
        y: f64,
        aim: Option<&Place>,
    ) -> ToolResult<Option<String>> {
        let aim = aim.filter(|aim| aim.frame.as_deref() == frame);
        let node = aim.map(|aim| aim.node.clone());
        let command = ProbeCommand::HitTest { x, y, node };
        let command = serde_json::to_value(command).map_err(internal)?;
        let reply = match frame {
            None => self.browser.probe_call(command).await?,
            Some(frame) => {
                let reply = self.browser.probe_call_frame(frame, command).await?;
                reply.unwrap_or(Value::Null)
            }
        };
        match reply {
            Value::Null => Ok(None),
            Value::String(id) => Ok(Some(id)),
            other => Err(internal(format!(
                "the probe's hit-test answer {other} is not an id"
            ))),
        }
    }

    /// The deepest node at a point of the viewport, in whichever frame, or
    /// the one that `aim` is, as in `hit`.
    async fn reached(&self, x: f64, y: f64, aim: Option<&Place>) -> ToolResult<Option<String>> {
        let Some(mut hit) = self.hit(None, x, y, aim).await? else {
            return Ok(None);
        };
        loop {
            let Some(frame) = self.frames().frame(&hit).cloned() else {
                return Ok(Some(hit));
            };
            // What is there is in a frame that nothing has been found in.
            if self.silent().contains(&frame.context) {
                return Ok(Some(hit));
            }
            let (x, y) = frame.point(x, y);
            // On the frame's border, or in one that has just gone.
            let Some(inside) = self.hit(Some(&frame.context), x, y, aim).await? else {
                return Ok(Some(hit));
            };
            hit = frame.id(&inside);
        }
    }
}

fn internal(e: impl std::fmt::Display) -> ToolError {
    ToolError::Internal(e.to_string())
}

#[async_trait]
impl TreeSource for WebTree {
    async fn look(&self) -> ToolResult<Look> {
        let page = self.page(None, 0).await?;
        let page = page.ok_or_else(|| internal("there is no probe in this document"))?;
        Ok(self.frames().join(page))
    }

    fn place(&self, node: &str) -> Place {
        self.frames().place(node)
    }

    async fn hit_test(&self, x: f64, y: f64) -> ToolResult<Option<String>> {
        self.reached(x, y, None).await
    }

    async fn hit_test_for(&self, x: f64, y: f64, node: &str) -> ToolResult<Option<String>> {
        let aim = self.frames().place(node);
        self.reached(x, y, Some(&aim)).await
    }

    async fn wheel(&self, node: &str, part: Option<&Bounds>) -> ToolResult<Option<ProbeWheel>> {
        let place = self.frames().place(node);
        let inside = self.frames().holding(node);
        let own = |b: &Bounds| inside.as_ref().map_or(*b, |frame| frame.own(b));
        let command = ProbeCommand::Wheel {
            node: place.node,
            bounds: part.map(own),
        };
        let command = serde_json::to_value(command).map_err(internal)?;
        let reply = match &place.frame {
            None => self.browser.probe_call(command).await?,
            Some(frame) => {
                let reply = self.browser.probe_call_frame(frame, command).await?;
                reply.unwrap_or(Value::Null)
            }
        };
        let turn: Option<ProbeWheel> = serde_json::from_value(reply.clone())
            .map_err(|e| internal(format!("the probe's turn of the wheel {reply}: {e}")))?;
        Ok(match inside {
            Some(frame) => turn.map(|turn| frame.turn(turn)),
            None => turn,
        })
    }

    async fn attributes(
        &self,
        node: &str,
        names: Vec<String>,
    ) -> ToolResult<Option<ProbeAttributes>> {
        let Place { frame, node, .. } = self.frames().place(node);
        let command = ProbeCommand::Attributes { node, names };
        let command = serde_json::to_value(command).map_err(internal)?;
        let reply = match &frame {
            None => self.browser.probe_call(command).await?,
            Some(frame) => {
                let reply = self.browser.probe_call_frame(frame, command).await?;
                reply.unwrap_or(Value::Null)
            }
        };
        serde_json::from_value(reply.clone())
            .map_err(|e| internal(format!("the probe's attributes {reply}: {e}")))
    }

    /// Each document's probe is asked once, for all its nodes.
    async fn texts(&self, nodes: Vec<String>) -> ToolResult<ProbeTexts> {
        let mut asked: Vec<(Option<String>, Vec<usize>, Vec<String>)> = Vec::new();
        for (at, node) in nodes.iter().enumerate() {
            let Place { frame, node, .. } = self.frames().place(node);
            match asked.iter_mut().find(|(of, ..)| *of == frame) {
                Some((_, places, nodes)) => {
                    places.push(at);
                    nodes.push(node);
                }
                None => asked.push((frame, vec![at], vec![node])),
            }
        }
        let mut out = vec![None; nodes.len()];
        for (frame, places, nodes) in asked {
            let command = ProbeCommand::Texts { nodes };
            let command = serde_json::to_value(command).map_err(internal)?;
            let reply = match &frame {
                None => Some(self.browser.probe_call(command).await?),
                Some(frame) => self.browser.probe_call_frame(frame, command).await?,
            };
            // A frame that is gone says nothing.
            let Some(reply) = reply else { continue };
            let texts: ProbeTexts = serde_json::from_value(reply.clone())
                .map_err(|e| internal(format!("the probe's texts {reply}: {e}")))?;
            for (at, text) in places.into_iter().zip(texts) {
                out[at] = text;
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preload_script_carries_the_generated_probe() {
        let script = preload_script();
        assert!(script.starts_with("(send) => {"));
        assert!(script.contains("var __spulTree"));
        assert!(script.trim_end().ends_with('}'));
    }
}

/// How the probe's tree and the browser's own accessibility tree differ on
/// one node.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Difference {
    /// The probe has the node with this role; the browser does not.
    OnlyInProbe,
    /// The browser has a node with this role that the probe does not.
    OnlyInBrowser,
    /// Both have the node, but the browser does not find it by this name.
    Name,
}

/// One place where the probe's tree and the browser's disagree, as recorded
/// on the timeline.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Disagreement {
    pub difference: Difference,
    /// The probe's role for the node, or the browser's when only the
    /// browser has it.
    pub role: String,
    /// The probe's name for the node. When only the browser has it, a short
    /// label from the page instead (its aria-label or text), since the
    /// browser's accessibility locator does not say what name it computed.
    pub name: String,
    /// The probe's node id, when the probe has the node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    /// Why the two trees are known to differ here; `None` is unexplained.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explained: Option<String>,
}

/// Roles the cross-check always asks the browser about, so that a node the
/// probe misses or mis-roles shows up even when the probe has no node of
/// that role at all.
const CHECKED_ROLES: &[&str] = &[
    "alert",
    "alertdialog",
    "article",
    "banner",
    "blockquote",
    "caption",
    "cell",
    "checkbox",
    "code",
    "columnheader",
    "combobox",
    "complementary",
    "contentinfo",
    "definition",
    "deletion",
    "dialog",
    "emphasis",
    "feed",
    "figure",
    "form",
    "grid",
    "gridcell",
    "group",
    "heading",
    "img",
    "insertion",
    "link",
    "list",
    "listbox",
    "listitem",
    "log",
    "main",
    "mark",
    "marquee",
    "math",
    "menu",
    "menubar",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "meter",
    "navigation",
    "note",
    "option",
    "paragraph",
    "progressbar",
    "radio",
    "radiogroup",
    "region",
    "row",
    "rowgroup",
    "rowheader",
    "scrollbar",
    "search",
    "searchbox",
    "separator",
    "slider",
    "spinbutton",
    "status",
    "strong",
    "subscript",
    "superscript",
    "switch",
    "tab",
    "table",
    "tablist",
    "tabpanel",
    "term",
    "textbox",
    "time",
    "timer",
    "toolbar",
    "tooltip",
    "tree",
    "treegrid",
    "treeitem",
    "button",
];

/// The role name a browser's accessibility locator uses for a WAI-ARIA
/// role. Both call `img` "image"; Chrome also calls an unroled inline svg
/// "image", where Firefox keeps "graphics-document".
fn browser_role(browser: BrowserKind, role: &str) -> &str {
    match (browser, role) {
        (_, "img" | "image") => "image",
        (BrowserKind::Chrome | BrowserKind::Edge, "graphics-document") => "image",
        (_, other) => other,
    }
}

/// The browser by which the probe knows how this one's tree differs. Edge
/// makes its tree as Chrome does.
fn known_as(browser: BrowserKind) -> &'static str {
    match browser {
        BrowserKind::Chrome | BrowserKind::Edge => BrowserKind::Chrome.name(),
        BrowserKind::Firefox => browser.name(),
    }
}

/// Roles with no meaning of their own, which the browser gives to nearly
/// every element: asking for them would list the whole page.
const PLAIN: &[&str] = &["generic", "none", "presentation"];

#[derive(serde::Deserialize)]
struct Identified {
    id: Option<String>,
    label: String,
    explained: Option<String>,
}

/// Compares the probe's tree with the browser's own accessibility tree
/// through WebDriver BiDi's accessibility locator alone.
///
/// For every role in the tree, and every role in a fixed list, it asks the
/// browser for its nodes of that role and maps them to the probe's ids in
/// the page. A node only one side has under that role is a disagreement,
/// and so is a named node the browser does not find by that name. The probe
/// explains each disagreement it knows the reason for, for `browser`: the
/// browser `bidi` drives, whose tree differs from the probe's in its own
/// ways. `root` must be the tree the probe holds now (its latest snapshot).
pub async fn cross_check(
    bidi: &spul_browser::bidi::BidiClient,
    context: &str,
    browser: BrowserKind,
    root: &Node,
) -> ToolResult<Vec<Disagreement>> {
    use std::collections::{BTreeMap, BTreeSet};

    let mut all = Vec::new();
    own_nodes(root, &mut all);
    let by_id: BTreeMap<&str, &Node> = all.iter().map(|n| (n.id.as_str(), *n)).collect();
    // The probe's nodes, keyed by the role the browser's locator knows them by.
    let mut ours: BTreeMap<&str, Vec<&Node>> = BTreeMap::new();
    for n in all.into_iter().skip(1) {
        if n.role != "text" && !PLAIN.contains(&n.role.as_str()) {
            ours.entry(browser_role(browser, &n.role))
                .or_default()
                .push(n);
        }
    }
    let roles: BTreeSet<&str> = ours
        .keys()
        .copied()
        .chain(CHECKED_ROLES.iter().map(|r| browser_role(browser, r)))
        .collect();
    let probe = Probe {
        bidi,
        context,
        browser,
        starts: start_nodes(bidi, context, browser).await?,
    };

    // Ask about every role at once: each question is a round trip to the
    // browser, and they do not depend on each other.
    let all_theirs =
        futures_util::future::try_join_all(roles.iter().map(|role| probe.locate(role, None)))
            .await?;
    let mut out = Vec::new();
    for (role, theirs) in roles.into_iter().zip(all_theirs) {
        let mine = ours.get(role).map(Vec::as_slice).unwrap_or_default();
        let labels: BTreeMap<&str, &str> = theirs
            .iter()
            .filter_map(|t| Some((t.id.as_deref()?, t.label.as_str())))
            .collect();
        for t in theirs.iter().filter(|t| {
            t.id.as_ref()
                .map_or(true, |id| !mine.iter().any(|n| n.id == *id))
        }) {
            // A node the probe has under another role of its own is
            // explained, if at all, by why the probe gives it that role. One
            // the probe calls generic (or text) has lost its role: that is
            // never explained here.
            let explained = match t.id.as_deref().and_then(|id| by_id.get(id)) {
                Some(n) if n.role != "text" && !PLAIN.contains(&n.role.as_str()) => {
                    probe.explain(n, "role").await?
                }
                Some(_) => None,
                None => t.explained.clone(),
            };
            out.push(Disagreement {
                difference: Difference::OnlyInBrowser,
                role: role.to_owned(),
                name: t.label.clone(),
                node: t.id.clone(),
                explained,
            });
        }
        // Each name to ask the browser about, with the nodes that should
        // answer to it. A node the probe left unnamed is asked about by its
        // label: if the browser finds it by that, the probe lost its name.
        let mut by_name: BTreeMap<&str, Vec<&Node>> = BTreeMap::new();
        let mut unnamed: BTreeMap<&str, Vec<&Node>> = BTreeMap::new();
        for n in mine {
            match labels.get(n.id.as_str()) {
                None => out.push(Disagreement {
                    difference: Difference::OnlyInProbe,
                    role: n.role.clone(),
                    name: n.name.clone(),
                    node: Some(n.id.clone()),
                    explained: probe.explain(n, "role").await?,
                }),
                Some(_) if !n.name.is_empty() => {
                    by_name.entry(n.name.as_str()).or_default().push(n)
                }
                Some(label) if !label.is_empty() => unnamed.entry(label).or_default().push(n),
                Some(_) => {}
            }
        }
        for (name, nodes) in by_name {
            let named = ids(&probe.locate(role, Some(name)).await?);
            for n in nodes.into_iter().filter(|n| !named.contains(n.id.as_str())) {
                out.push(probe.name_difference(n).await?);
            }
        }
        for (label, nodes) in unnamed {
            let named = ids(&probe.locate(role, Some(label)).await?);
            for n in nodes.into_iter().filter(|n| named.contains(n.id.as_str())) {
                out.push(probe.name_difference(n).await?);
            }
        }
    }
    Ok(out)
}

/// The nodes of a document, without those of the documents in its frames:
/// the browser's locator does not look there either.
fn own_nodes<'a>(node: &'a Node, out: &mut Vec<&'a Node>) {
    out.push(node);
    for child in node.children.iter().filter(|child| !is_page(child)) {
        own_nodes(child, out);
    }
}

fn ids(found: &[Identified]) -> std::collections::BTreeSet<String> {
    found.iter().filter_map(|t| t.id.clone()).collect()
}

/// The probe in the page the cross-check is comparing, for one browser.
struct Probe<'a> {
    bidi: &'a spul_browser::bidi::BidiClient,
    context: &'a str,
    browser: BrowserKind,
    /// Where the locator starts, when the whole document is not enough.
    starts: Option<Vec<Value>>,
}

/// Firefox's accessibility locator does not search inside shadow roots,
/// so for Firefox it starts from the document and from every open shadow
/// root in it. Chrome's searches them from the document. `None` means the
/// whole document.
async fn start_nodes(
    bidi: &spul_browser::bidi::BidiClient,
    context: &str,
    browser: BrowserKind,
) -> ToolResult<Option<Vec<Value>>> {
    if browser != BrowserKind::Firefox {
        return Ok(None);
    }
    const ROOTS: &str = "() => {
        const roots = [document];
        for (let i = 0; i < roots.length; i++) {
            const walker = document.createTreeWalker(roots[i], NodeFilter.SHOW_ELEMENT);
            for (let el = walker.nextNode(); el; el = walker.nextNode()) {
                if (el.shadowRoot) roots.push(el.shadowRoot);
            }
        }
        return roots;
    }";
    let result = bidi
        .command(
            "script.callFunction",
            serde_json::json!({
                "functionDeclaration": ROOTS,
                "target": {"context": context},
                "awaitPromise": false,
                "resultOwnership": "none",
            }),
        )
        .await?;
    let roots: Vec<Value> = result["result"]["value"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|node| node["sharedId"].as_str())
        .map(|id| serde_json::json!({"sharedId": id}))
        .collect();
    if roots.is_empty() {
        return Err(internal(format!("the page's shadow roots: {result}")));
    }
    Ok(Some(roots))
}

impl Probe<'_> {
    async fn name_difference(&self, n: &Node) -> ToolResult<Disagreement> {
        Ok(Disagreement {
            difference: Difference::Name,
            role: n.role.clone(),
            name: n.name.clone(),
            node: Some(n.id.clone()),
            explained: self.explain(n, "name").await?,
        })
    }

    /// The browser's nodes with this role (and name), identified by the
    /// probe.
    async fn locate(&self, role: &str, name: Option<&str>) -> ToolResult<Vec<Identified>> {
        let mut value = serde_json::json!({ "role": browser_role(self.browser, role) });
        if let Some(name) = name {
            value["name"] = serde_json::json!(name);
        }
        let mut params = serde_json::json!({
            "context": self.context,
            "locator": {"type": "accessibility", "value": value},
        });
        if let Some(starts) = &self.starts {
            params["startNodes"] = Value::Array(starts.clone());
        }
        let found = self
            .bidi
            .command("browsingContext.locateNodes", params)
            .await?;
        let mut arguments: Vec<Value> = vec![serde_json::json!({
            "type": "string", "value": known_as(self.browser),
        })];
        arguments.extend(
            found["nodes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|n| n["sharedId"].as_str())
                .map(|id| serde_json::json!({"sharedId": id})),
        );
        if arguments.len() == 1 {
            return Ok(Vec::new());
        }
        let reply = call(
            self.bidi,
            self.context,
            "(browser, ...elements) => JSON.stringify(globalThis.__spulProbe.tree.identify(elements, browser))",
            arguments,
        )
        .await?;
        serde_json::from_value(reply)
            .map_err(|e| internal(format!("the probe's identify answer: {e}")))
    }

    /// Why the probe's node `n` is known to differ from the browser's by
    /// `kind` ("role" or "name"), if it knows.
    async fn explain(&self, n: &Node, kind: &str) -> ToolResult<Option<String>> {
        let hidden = n.states.iter().any(|s| s == "hidden");
        let mut args: Vec<Value> = [n.id.as_str(), n.role.as_str(), kind]
            .iter()
            .map(|v| serde_json::json!({"type": "string", "value": v}))
            .collect();
        args.push(serde_json::json!({"type": "boolean", "value": hidden}));
        args.push(serde_json::json!({"type": "string", "value": known_as(self.browser)}));
        args.push(serde_json::json!({"type": "string", "value": n.name}));
        let reply = call(
            self.bidi,
            self.context,
            "(id, role, kind, hidden, browser, name) => JSON.stringify(\
             globalThis.__spulProbe.tree.explain(id, role, kind, hidden, browser, name))",
            args,
        )
        .await?;
        Ok(reply.as_str().map(str::to_owned))
    }
}

/// Calls a function in the page whose answer is JSON text, and parses it.
async fn call(
    bidi: &spul_browser::bidi::BidiClient,
    context: &str,
    function: &str,
    arguments: Vec<Value>,
) -> ToolResult<Value> {
    let result = bidi
        .command(
            "script.callFunction",
            serde_json::json!({
                "functionDeclaration": function,
                "arguments": arguments,
                "target": {"context": context},
                "awaitPromise": false,
            }),
        )
        .await?;
    if result["type"] == "exception" {
        return Err(internal(format!(
            "the probe threw: {}",
            result["exceptionDetails"]["text"]
        )));
    }
    let text = result["result"]["value"]
        .as_str()
        .ok_or_else(|| internal(format!("the probe's answer is not JSON text: {result}")))?;
    serde_json::from_str(text).map_err(|e| internal(format!("the probe's answer: {e}")))
}
