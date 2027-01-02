//! What a locator that matches nothing may have meant: the elements on the
//! page closest to it, each with a locator that finds it.

mod common;

use common::*;
use spul_protocol::protocol::{Locator, Node};
use spul_semantic::{closest, resolve, Resolution};

/// A shop: three things to buy, each with the same button.
fn shop() -> Node {
    let thing = |n: usize, name: &str| {
        node(
            &format!("i{n}"),
            "listitem",
            name,
            vec![
                leaf(&format!("t{n}"), "text", name),
                leaf(&format!("b{n}"), "button", "Add to basket"),
            ],
        )
    };
    node(
        "n0",
        "document",
        "Shop",
        vec![
            leaf("h", "heading", "Things for the kitchen"),
            leaf("l", "link", "Help"),
            leaf("o", "button", "Sign out"),
            node(
                "ul",
                "list",
                "",
                vec![thing(1, "Oak board"), thing(2, "Mug"), thing(3, "Spoon")],
            ),
        ],
    )
}

/// The ids of what is closest, each checked to be what its locator finds.
fn ids(tree: &Node, locator: &Locator) -> Vec<String> {
    let found = closest(tree, locator);
    for c in &found {
        assert_eq!(
            resolve(tree, &c.locator),
            Ok(Resolution::One(c.node.clone()))
        );
    }
    found.into_iter().map(|c| c.node).collect()
}

#[test]
fn a_misspelt_name_has_each_that_is_nearly_called_it_and_no_others() {
    let found = ids(&shop(), &by("button", "Add to baskett"));
    assert_eq!(found, ["b1", "b2", "b3"]);
}

#[test]
fn a_name_like_none_on_the_page_has_what_else_there_is_of_its_role() {
    let found = ids(&shop(), &by("button", "Buy"));
    assert_eq!(found.len(), 4, "{found:?}");
}

#[test]
fn one_of_several_of_a_name_is_told_from_the_others_by_where_it_is() {
    let found = closest(&shop(), &by("button", "Add to baskett"));
    assert_eq!(
        found[1].locator,
        inside(by("button", "Add to basket"), by("listitem", "Mug"))
    );
}

#[test]
fn a_name_in_other_letter_case_or_only_a_part_of_one_comes_before_a_misspelt_one() {
    let tree = node(
        "n0",
        "document",
        "",
        vec![
            leaf("near", "button", "Pays"),
            leaf("part", "button", "Pay now"),
            leaf("case", "button", "PAY"),
        ],
    );
    assert_eq!(ids(&tree, &by("button", "Pay")), ["case", "part", "near"]);
    assert_eq!(ids(&tree, &part("button", "pay n"))[0], "part");
}

#[test]
fn the_same_name_under_another_role_comes_first_and_its_text_is_left_out() {
    let found = ids(&shop(), &by("button", "Help"));
    assert_eq!(found[0], "l");
    assert_eq!(ids(&shop(), &by("row", "Mug")), ["i2"]);
}

#[test]
fn what_is_elsewhere_than_within_says_comes_first() {
    let found = ids(
        &shop(),
        &inside(by("button", "Sign out"), by("listitem", "Mug")),
    );
    assert_eq!(found[0], "o");
}

#[test]
fn of_equals_the_one_inside_within_comes_first() {
    let found = ids(
        &shop(),
        &inside(by("button", "Add to baskett"), by("listitem", "Mug")),
    );
    assert_eq!(found[0], "b2");
}

#[test]
fn what_nobody_can_see_or_name_is_no_help() {
    let mut hidden = leaf("x", "button", "Pays");
    hidden.states = vec!["hidden".into()];
    let tree = node(
        "n0",
        "document",
        "",
        vec![hidden, leaf("y", "button", ""), leaf("z", "link", "Terms")],
    );
    assert!(closest(&tree, &by("button", "Pay")).is_empty());
}

#[test]
fn a_handle_has_no_closest_and_a_long_page_gives_only_a_few() {
    assert!(closest(&shop(), &handle("gone")).is_empty());
    let many = (0..50).map(|n| leaf(&format!("b{n}"), "button", &format!("Day {n}")));
    let tree = node("n0", "document", "", many.collect());
    assert_eq!(ids(&tree, &by("button", "Day")).len(), 5);
}
