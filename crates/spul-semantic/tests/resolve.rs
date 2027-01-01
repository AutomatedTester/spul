//! Locator resolution: by role, name and the element a node sits inside.
//! Ambiguity is an error that names every candidate, never a coin toss. The
//! one visible match among hidden ones is not ambiguous.

mod common;

use common::*;
use spul_protocol::protocol::{Candidate, Locator, Node};
use spul_semantic::{resolve, Resolution};

/// A checkout page with two "Pay" buttons: one in the payment dialog, one in
/// the order summary. Mirrors spec/examples/protocol/Response.ambiguous.json.
fn checkout() -> Node {
    node(
        "n0",
        "document",
        "Checkout",
        vec![
            node(
                "n1",
                "dialog",
                "Payment",
                vec![
                    leaf("n11", "textbox", "Card number"),
                    leaf("n12", "button", "Pay"),
                    leaf("n13", "button", "Cancel"),
                ],
            ),
            node(
                "n30",
                "region",
                "Summary",
                vec![
                    node("n31", "list", "", vec![leaf("n32", "listitem", "Socks")]),
                    leaf("n40", "button", "Pay"),
                ],
            ),
        ],
    )
}

fn one(id: &str) -> Resolution {
    Resolution::One(id.into())
}

#[test]
fn role_and_name_find_the_single_match() {
    assert_eq!(
        resolve(&checkout(), &by("button", "Cancel")),
        Ok(one("n13"))
    );
}

#[test]
fn role_alone_finds_a_unique_role() {
    assert_eq!(resolve(&checkout(), &role("dialog")), Ok(one("n1")));
}

#[test]
fn nothing_matching_is_none_not_an_error() {
    assert_eq!(
        resolve(&checkout(), &by("button", "Refund")),
        Ok(Resolution::None)
    );
}

#[test]
fn names_match_exactly_after_collapsing_whitespace() {
    let tree = node(
        "n0",
        "document",
        "",
        vec![leaf("n1", "button", "  Add\n to   cart ")],
    );
    assert_eq!(resolve(&tree, &by("button", "Add to cart")), Ok(one("n1")));
    assert_eq!(
        resolve(&tree, &by("button", "Add to")),
        Ok(Resolution::None),
        "a prefix is not a match"
    );
    assert_eq!(
        resolve(&tree, &by("button", "add to cart")),
        Ok(Resolution::None),
        "case matters"
    );
}

#[test]
fn a_part_of_a_name_finds_it_with_whitespace_collapsed() {
    let tree = node(
        "n0",
        "document",
        "",
        vec![
            leaf("n1", "row", "Ada\n  Lovelace ada@example.com Admin"),
            leaf("n2", "row", "Grace Hopper grace@example.com Admin"),
        ],
    );
    for contains in ["Ada", "ada@example.com", "Lovelace  ada@", " Ada Lovelace "] {
        assert_eq!(resolve(&tree, &part("row", contains)), Ok(one("n1")));
    }
    for contains in ["ADA", "Ada Hopper", "Ada Lovelace ada@example.com Admin 2"] {
        assert_eq!(
            resolve(&tree, &part("row", contains)),
            Ok(Resolution::None),
            "{contains}"
        );
    }
    assert_eq!(resolve(&tree, &part("cell", "Ada")), Ok(Resolution::None));
}

#[test]
fn a_part_that_several_names_have_is_ambiguous_even_if_it_is_all_of_one() {
    let tree = node(
        "n0",
        "document",
        "",
        vec![
            leaf("n1", "button", "Pay"),
            leaf("n2", "button", "Pay later"),
        ],
    );
    let candidate = |id: &str, name: &str| Candidate {
        node: id.into(),
        locator: by("button", name),
    };
    assert_eq!(
        resolve(&tree, &part("button", "Pay")),
        Ok(Resolution::Ambiguous(vec![
            candidate("n1", "Pay"),
            candidate("n2", "Pay later"),
        ]))
    );
}

#[test]
fn a_part_of_a_name_says_what_an_element_is_inside() {
    let row = |id: &str, name: &str| {
        let button = leaf(&format!("{id}b"), "button", "Delete");
        node(id, "row", name, vec![button])
    };
    let tree = node(
        "n0",
        "document",
        "",
        vec![row("n1", "Ada Admin"), row("n2", "Grace Admin")],
    );
    let locator = inside(by("button", "Delete"), part("row", "Grace"));
    assert_eq!(resolve(&tree, &locator), Ok(one("n2b")));
}

#[test]
fn a_part_of_a_name_that_makes_no_sense_is_refused() {
    let mut both = part("button", "Pay");
    both.name = Some("Pay".into());
    let mut with_handle = handle("n1");
    with_handle.contains = Some("Pay".into());
    let blank = part("button", " \n");
    for locator in [both, with_handle, blank] {
        assert!(resolve(&checkout(), &locator).is_err(), "{locator:?}");
    }
}

#[test]
fn an_empty_name_matches_only_unnamed_nodes() {
    assert_eq!(resolve(&checkout(), &by("list", "")), Ok(one("n31")));
}

#[test]
fn within_narrows_to_descendants_of_the_matching_ancestor() {
    let loc = inside(by("button", "Pay"), by("dialog", "Payment"));
    assert_eq!(resolve(&checkout(), &loc), Ok(one("n12")));
    let loc = inside(by("button", "Pay"), by("region", "Summary"));
    assert_eq!(resolve(&checkout(), &loc), Ok(one("n40")));
}

#[test]
fn within_looks_at_any_ancestor_not_just_the_parent() {
    let loc = inside(by("listitem", "Socks"), by("region", "Summary"));
    assert_eq!(resolve(&checkout(), &loc), Ok(one("n32")));
}

#[test]
fn within_nests() {
    let loc = inside(
        by("listitem", "Socks"),
        inside(role("list"), by("region", "Summary")),
    );
    assert_eq!(resolve(&checkout(), &loc), Ok(one("n32")));
    let loc = inside(
        by("listitem", "Socks"),
        inside(role("list"), by("dialog", "Payment")),
    );
    assert_eq!(resolve(&checkout(), &loc), Ok(Resolution::None));
}

#[test]
fn a_node_is_not_within_itself() {
    let loc = inside(by("dialog", "Payment"), by("dialog", "Payment"));
    assert_eq!(resolve(&checkout(), &loc), Ok(Resolution::None));
}

#[test]
fn a_handle_finds_the_node_with_that_id() {
    assert_eq!(resolve(&checkout(), &handle("n40")), Ok(one("n40")));
    assert_eq!(
        resolve(&checkout(), &handle("missing")),
        Ok(Resolution::None)
    );
}

#[test]
fn ambiguity_names_every_candidate_with_the_shortest_separating_locator() {
    let got = resolve(&checkout(), &by("button", "Pay"));
    assert_eq!(
        got,
        Ok(Resolution::Ambiguous(vec![
            Candidate {
                node: "n12".into(),
                locator: inside(by("button", "Pay"), by("dialog", "Payment")),
            },
            Candidate {
                node: "n40".into(),
                locator: inside(by("button", "Pay"), by("region", "Summary")),
            },
        ]))
    );
}

#[test]
fn a_name_alone_can_separate_candidates() {
    // role("button") matches three buttons; each has a distinct name, so the
    // shortest separating locator needs no `within`.
    let tree = node(
        "n0",
        "document",
        "",
        vec![leaf("n1", "button", "Save"), leaf("n2", "button", "Cancel")],
    );
    assert_eq!(
        resolve(&tree, &role("button")),
        Ok(Resolution::Ambiguous(vec![
            Candidate {
                node: "n1".into(),
                locator: by("button", "Save"),
            },
            Candidate {
                node: "n2".into(),
                locator: by("button", "Cancel"),
            },
        ]))
    );
}

#[test]
fn the_nearest_separating_ancestor_wins() {
    // Both "Delete" buttons sit in the same region, but in differently named
    // list items. The list item is nearer than the region, so it is used.
    let tree = node(
        "n0",
        "document",
        "",
        vec![node(
            "r",
            "region",
            "Cart",
            vec![node(
                "l",
                "list",
                "",
                vec![
                    node(
                        "a",
                        "listitem",
                        "Socks",
                        vec![leaf("a1", "button", "Delete")],
                    ),
                    node(
                        "b",
                        "listitem",
                        "Shoes",
                        vec![leaf("b1", "button", "Delete")],
                    ),
                ],
            )],
        )],
    );
    let Ok(Resolution::Ambiguous(c)) = resolve(&tree, &by("button", "Delete")) else {
        panic!("expected ambiguity");
    };
    assert_eq!(
        c[0].locator,
        inside(by("button", "Delete"), by("listitem", "Socks"))
    );
    assert_eq!(
        c[1].locator,
        inside(by("button", "Delete"), by("listitem", "Shoes"))
    );
}

#[test]
fn every_candidate_locator_resolves_to_its_node() {
    let tree = checkout();
    let Ok(Resolution::Ambiguous(cands)) = resolve(&tree, &by("button", "Pay")) else {
        panic!("expected ambiguity");
    };
    for c in cands {
        assert_eq!(resolve(&tree, &c.locator), Ok(one(&c.node)));
    }
}

#[test]
fn identical_twins_fall_back_to_a_handle() {
    // Nothing perceivable tells these apart, so the only separating locator
    // is the node's handle.
    let tree = node(
        "n0",
        "document",
        "",
        vec![leaf("n1", "button", "OK"), leaf("n2", "button", "OK")],
    );
    assert_eq!(
        resolve(&tree, &by("button", "OK")),
        Ok(Resolution::Ambiguous(vec![
            Candidate {
                node: "n1".into(),
                locator: handle("n1"),
            },
            Candidate {
                node: "n2".into(),
                locator: handle("n2"),
            },
        ]))
    );
}

/// A page with a basket link in its header, and the same link in an
/// off-page menu and in a closed drawer.
fn shop(visible: &[&str]) -> Node {
    let basket = |id: &str| {
        let mut link = leaf(id, "link", "Basket");
        if !visible.contains(&id) {
            link.states = vec!["hidden".into(), "focusable".into()];
        }
        link
    };
    node(
        "n0",
        "document",
        "",
        vec![
            node("n1", "navigation", "Menu", vec![basket("menu")]),
            node("n2", "banner", "", vec![basket("header")]),
            node("n3", "dialog", "Drawer", vec![basket("drawer")]),
        ],
    )
}

#[test]
fn the_only_visible_match_is_chosen_over_hidden_ones() {
    let basket = by("link", "Basket");
    assert_eq!(resolve(&shop(&["menu"]), &basket), Ok(one("menu")));
    assert_eq!(resolve(&shop(&["header"]), &basket), Ok(one("header")));
    assert_eq!(
        resolve(&shop(&["drawer"]), &role("link")),
        Ok(one("drawer"))
    );
}

#[test]
fn a_hidden_match_is_found_when_nothing_visible_matches() {
    let tree = shop(&["header"]);
    let in_menu = inside(by("link", "Basket"), by("navigation", "Menu"));
    assert_eq!(resolve(&tree, &in_menu), Ok(one("menu")));
    assert_eq!(resolve(&tree, &handle("menu")), Ok(one("menu")));
}

#[test]
fn several_hidden_matches_and_none_visible_are_ambiguous() {
    let Ok(Resolution::Ambiguous(c)) = resolve(&shop(&[]), &by("link", "Basket")) else {
        panic!("expected ambiguity");
    };
    assert_eq!(c.len(), 3);
}

#[test]
fn several_visible_matches_are_ambiguous_and_every_match_is_a_candidate() {
    let tree = shop(&["menu", "header"]);
    let Ok(Resolution::Ambiguous(c)) = resolve(&tree, &by("link", "Basket")) else {
        panic!("expected ambiguity");
    };
    let nodes: Vec<_> = c.iter().map(|c| c.node.as_str()).collect();
    assert_eq!(nodes, ["menu", "header", "drawer"]);
    for c in c {
        assert_eq!(resolve(&tree, &c.locator), Ok(one(&c.node)));
    }
}

#[test]
fn a_hidden_candidates_locator_does_not_pick_its_visible_twin() {
    // Role and name pick the visible "Save" alone, so they cannot stand for
    // the hidden one.
    let mut hidden = leaf("n1", "button", "Save");
    hidden.states = vec!["hidden".into()];
    let tree = node(
        "n0",
        "document",
        "",
        vec![
            hidden,
            leaf("n2", "button", "Save"),
            leaf("n3", "button", "Cancel"),
        ],
    );
    assert_eq!(
        resolve(&tree, &role("button")),
        Ok(Resolution::Ambiguous(vec![
            Candidate {
                node: "n1".into(),
                locator: handle("n1"),
            },
            Candidate {
                node: "n2".into(),
                locator: by("button", "Save"),
            },
            Candidate {
                node: "n3".into(),
                locator: by("button", "Cancel"),
            },
        ]))
    );
}

#[test]
fn a_locator_needs_a_role_or_a_handle() {
    assert!(resolve(&checkout(), &Locator::default()).is_err());
    let name_only = Locator {
        name: Some("Pay".into()),
        ..Locator::default()
    };
    assert!(resolve(&checkout(), &name_only).is_err());
}

#[test]
fn a_locator_with_both_role_and_handle_is_rejected() {
    let mut loc = by("button", "Pay");
    loc.handle = Some("n12".into());
    assert!(resolve(&checkout(), &loc).is_err());
}

#[test]
fn an_empty_role_is_rejected() {
    assert!(resolve(&checkout(), &by("", "Pay")).is_err());
    assert!(resolve(&checkout(), &inside(by("button", "Pay"), role(""))).is_err());
}
