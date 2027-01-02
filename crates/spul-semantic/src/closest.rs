//! What a locator that matches nothing may have meant.

use spul_protocol::protocol::{Candidate, Locator, Node};

use crate::resolve::{hidden, matches, name_matches, normalize, separating};

/// How many elements an error lists.
const MOST: usize = 5;

/// The longest name that is compared letter by letter.
const LONG: usize = 120;

/// How far an element's name is from the one asked for: what kind of
/// difference it is, then how large.
type Distance = (u8, usize);
const SAME: u8 = 0;
const OTHER_CASE: u8 = 1;
const PART: u8 = 2;
const MISSPELT: u8 = 3;
const OTHER: u8 = 4;

/// The elements of `tree` closest to `locator`, which matches none of them:
/// those with a name like the one it asks for, or if there are none, all of
/// its role. Each has the shortest locator that picks it alone. Hidden
/// elements and those without a name are left out.
pub fn closest(tree: &Node, locator: &Locator) -> Vec<Candidate> {
    let Some(role) = &locator.role else {
        return Vec::new();
    };
    let mut found = Vec::new();
    collect(tree, &mut Vec::new(), &mut |node, ancestors| {
        let same_role = node.role == *role;
        // Text has the name of the element it is in.
        let named = !normalize(&node.name).is_empty();
        if hidden(node) || !named || (node.role == "text" && !same_role) {
            return;
        }
        let distance = distance(locator, &node.name);
        let like = distance.0 < OTHER && (locator.name.is_some() || locator.contains.is_some());
        if !same_role && !like {
            return;
        }
        let elsewhere = locator.within.as_ref().is_some_and(|within| {
            !(0..ancestors.len()).any(|i| matches(ancestors[i], &ancestors[..i], within))
        });
        found.push((
            (distance.0, !same_role, distance.1, elsewhere),
            node,
            ancestors.to_vec(),
        ));
    });
    // Equals stay in the order of the page.
    found.sort_by_key(|(rank, ..)| *rank);
    if found.first().is_some_and(|(rank, ..)| rank.0 < OTHER) {
        found.retain(|(rank, ..)| rank.0 < OTHER);
    }
    found
        .into_iter()
        .take(MOST)
        .map(|(_, node, ancestors)| Candidate {
            node: node.id.clone(),
            locator: separating(tree, node, &ancestors),
        })
        .collect()
}

fn collect<'a>(
    node: &'a Node,
    ancestors: &mut Vec<&'a Node>,
    each: &mut impl FnMut(&'a Node, &[&'a Node]),
) {
    each(node, ancestors);
    ancestors.push(node);
    for child in &node.children {
        collect(child, ancestors, each);
    }
    ancestors.pop();
}

fn distance(locator: &Locator, name: &str) -> Distance {
    if name_matches(locator, name) {
        return (SAME, 0);
    }
    let asked = locator.name.as_ref().or(locator.contains.as_ref());
    let asked = normalize(asked.map_or("", String::as_str)).to_lowercase();
    let name = normalize(name).to_lowercase();
    if name == asked {
        return (OTHER_CASE, 0);
    }
    let lengths = (asked.chars().count(), name.chars().count());
    let apart = lengths.0.abs_diff(lengths.1);
    if name.contains(&asked) || asked.contains(&name) {
        return (PART, apart);
    }
    if lengths.0.max(lengths.1) > LONG {
        return (OTHER, LONG + apart);
    }
    let edits = edits(&asked, &name);
    // One letter in three, and at least one.
    let kind = if edits <= (lengths.0 / 3).max(1) {
        MISSPELT
    } else {
        OTHER
    };
    (kind, edits)
}

/// How many letters to add, drop or change to make `a` into `b`.
fn edits(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let next = (diagonal + usize::from(ca != *cb))
                .min(row[j] + 1)
                .min(row[j + 1] + 1);
            diagonal = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}
