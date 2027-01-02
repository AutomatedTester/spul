//! Whether an element is checked, and whether pressing it can change that.

use spul_protocol::protocol::{Intent, Node};

use crate::pipeline::{describe, has_state};

/// The roles whose elements a page says are checked or not.
const CHECKED: [&str; 7] = [
    "checkbox",
    "menuitemcheckbox",
    "menuitemradio",
    "option",
    "radio",
    "switch",
    "treeitem",
];
/// The same for selected.
const SELECTED: [&str; 7] = [
    "columnheader",
    "gridcell",
    "option",
    "row",
    "rowheader",
    "tab",
    "treeitem",
];

/// Whether it is checked, or why it is neither checked nor not.
pub(crate) fn checked(n: &Node) -> Result<bool, String> {
    if has_state(n, "mixed") {
        return Err("it is partly checked".into());
    }
    has_one_of(n, "checked", &CHECKED)
}

/// Whether it is selected, or why that makes no sense.
pub(crate) fn selected(n: &Node) -> Result<bool, String> {
    has_one_of(n, "selected", &SELECTED)
}

fn has_one_of(n: &Node, state: &str, roles: &[&str]) -> Result<bool, String> {
    if roles.contains(&n.role.as_str()) {
        return Ok(has_state(n, state));
    }
    let a = match n.role.starts_with(['a', 'e', 'i', 'o', 'u']) {
        true => "an",
        false => "a",
    };
    Err(format!("{a} {} is never {state}", n.role))
}

/// Whether there is something to press for `intent` to hold, or why no press
/// will do. An action that does not tick is always pressed.
pub(crate) fn to_press(n: &Node, intent: Intent) -> Result<bool, String> {
    let want = match intent {
        Intent::Check => true,
        Intent::Uncheck => false,
        _ => return Ok(true),
    };
    let mixed = has_state(n, "mixed");
    let is = match checked(n) {
        Err(why) if !mixed => return Err(format!("{}: {why}", describe(n))),
        is => is,
    };
    if is == Ok(want) {
        return Ok(false);
    }
    if !want && mixed {
        return Err(format!(
            "{} is partly checked, and a press checks it; check it first, then uncheck it",
            describe(n)
        ));
    }
    if !want && matches!(n.role.as_str(), "radio" | "menuitemradio") {
        return Err(format!(
            "pressing {} does not uncheck it; check another of its group",
            describe(n)
        ));
    }
    Ok(true)
}

/// Why `intent` does not hold after the press, if it does not.
pub(crate) fn still(n: &Node, intent: Intent) -> Option<String> {
    let want = intent == Intent::Check;
    let is = match checked(n) {
        Ok(is) if is == want => return None,
        Ok(true) => "it is still checked".to_owned(),
        Ok(false) => "it is still not checked".to_owned(),
        Err(why) => why,
    };
    Some(format!("{} was pressed, but {is}", describe(n)))
}
