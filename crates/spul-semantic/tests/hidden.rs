//! Every common way a page hides something, in a real browser: whether a
//! locator finds what is hidden, and that a hidden copy never stands in the
//! way of the visible one. The answers are the same in every browser.
//!
//! These need the browser; see `web::Page::launch`. Without it a test says
//! so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as it is in CI.

mod common;
mod web;

use common::by;
use spul_protocol::protocol::Node;
use spul_semantic::{resolve, Resolution, TreeSource};
use web::{within, Page};

/// What the tree says about something a page hides.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Seen {
    /// It is not in the tree, so no locator finds it.
    Left,
    /// It is in the tree with the state `hidden`.
    Hidden,
    /// It is in the tree and counts as visible.
    Visible,
}
use Seen::{Hidden, Left, Visible};

/// How a page hides something, with `@` where the hidden thing goes.
const WAYS: &[(&str, &str, Seen)] = &[
    ("not hidden", r#"<div>@</div>"#, Visible),
    (
        "display: none",
        r#"<div style="display:none">@</div>"#,
        Left,
    ),
    (
        "visibility: hidden",
        r#"<div style="visibility:hidden">@</div>"#,
        Left,
    ),
    ("the hidden attribute", r#"<div hidden>@</div>"#, Left),
    ("aria-hidden", r#"<div aria-hidden="true">@</div>"#, Left),
    ("inert", r#"<div inert>@</div>"#, Left),
    (
        "content-visibility: hidden",
        r#"<div style="content-visibility:hidden">@</div>"#,
        Left,
    ),
    (
        "closed details",
        r#"<details><summary>More</summary>@</details>"#,
        Left,
    ),
    ("opacity: 0", r#"<div style="opacity:0">@</div>"#, Hidden),
    (
        "zero size",
        r#"<div style="width:0;height:0;overflow:hidden">@</div>"#,
        Hidden,
    ),
    (
        "clip-path",
        r#"<div style="clip-path:inset(50%)">@</div>"#,
        Hidden,
    ),
    (
        "screen-reader-only text",
        r#"<div style="position:absolute;width:1px;height:1px;padding:0;margin:-1px;overflow:hidden;clip:rect(0,0,0,0);white-space:nowrap;border:0">@</div>"#,
        Hidden,
    ),
    (
        "off the page",
        r#"<div style="position:absolute;left:-9999px">@</div>"#,
        Hidden,
    ),
    (
        "moved off the page by a transform",
        r#"<div style="position:fixed;top:0;left:0;width:200px;transform:translateX(-100%)">@</div>"#,
        Hidden,
    ),
    (
        "clipped by a container",
        r#"<div style="width:100px;height:20px;overflow:hidden"><div style="margin-left:300px">@</div></div>"#,
        Hidden,
    ),
    (
        "covered",
        r#"<div style="position:relative;width:200px;height:40px">@<div style="position:absolute;inset:0;background:white"></div></div>"#,
        Hidden,
    ),
    (
        "text moved away by an indent",
        r#"<div style="text-indent:-9999px">@</div>"#,
        Hidden,
    ),
    // Spul does not look at colours, so these count as visible.
    (
        "transparent text",
        r#"<div style="color:transparent">@</div>"#,
        Visible,
    ),
    (
        "text the colour of its background",
        r#"<div style="color:white;background:white">@</div>"#,
        Visible,
    ),
];

/// What may be hidden, and the role that finds it.
const THINGS: &[(&str, &str)] = &[
    ("link", r##"<a href="#basket">Basket</a>"##),
    ("text", "<span>Basket</span>"),
];

async fn tree_of(page: &Page, html: &str) -> Node {
    page.load(html).await;
    within(page.tree.snapshot()).await.unwrap().1
}

fn node<'a>(tree: &'a Node, id: &str) -> Option<&'a Node> {
    if tree.id == id {
        return Some(tree);
    }
    tree.children.iter().find_map(|c| node(c, id))
}

fn seen(tree: &Node, resolution: &Resolution) -> Option<Seen> {
    match resolution {
        Resolution::None => Some(Left),
        Resolution::One(id) if node(tree, id)?.states.iter().any(|s| s == "hidden") => Some(Hidden),
        Resolution::One(_) => Some(Visible),
        Resolution::Ambiguous(_) => None,
    }
}

#[tokio::test]
async fn each_way_of_hiding_is_left_out_or_marked_hidden() {
    let Some(page) = Page::launch().await else {
        return;
    };
    let mut wrong = Vec::new();
    for (how, html, want) in WAYS {
        for (role, thing) in THINGS {
            let tree = tree_of(&page, &html.replace('@', thing)).await;
            let got = resolve(&tree, &by(role, "Basket")).unwrap();
            if seen(&tree, &got) != Some(*want) {
                wrong.push(format!("{how}, {role}: wanted {want:?}, got {got:?}"));
            }
        }
    }
    page.close().await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test]
async fn a_hidden_copy_does_not_make_the_visible_one_ambiguous() {
    let Some(page) = Page::launch().await else {
        return;
    };
    let mut wrong = Vec::new();
    for (how, html, want) in WAYS {
        for (role, thing) in THINGS {
            let copy = html.replace('@', thing);
            let html = format!(r#"{copy}<div style="margin-top:100px">{thing}</div>"#);
            let tree = tree_of(&page, &html).await;
            let got = resolve(&tree, &by(role, "Basket")).unwrap();
            // Two that both count as visible are for the test to tell apart.
            let expected = (*want != Visible).then_some(Visible);
            if seen(&tree, &got) != expected {
                wrong.push(format!("{how}, {role}: got {got:?}"));
            }
        }
    }
    page.close().await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
