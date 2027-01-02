//! A tiny builder so tests read like the trees they describe.

#![allow(dead_code)]

use spul_protocol::protocol::{Bounds, Locator, Node};

pub fn node(id: &str, role: &str, name: &str, children: Vec<Node>) -> Node {
    Node {
        id: id.into(),
        role: role.into(),
        name: name.into(),
        value: None,
        states: vec![],
        actions: vec![],
        bounds: Bounds {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        },
        owner: None,
        children,
    }
}

pub fn leaf(id: &str, role: &str, name: &str) -> Node {
    node(id, role, name, vec![])
}

pub fn by(role: &str, name: &str) -> Locator {
    Locator {
        role: Some(role.into()),
        name: Some(name.into()),
        ..Locator::default()
    }
}

/// By a part of its name.
pub fn part(role: &str, contains: &str) -> Locator {
    Locator {
        role: Some(role.into()),
        contains: Some(contains.into()),
        ..Locator::default()
    }
}

pub fn role(role: &str) -> Locator {
    Locator {
        role: Some(role.into()),
        ..Locator::default()
    }
}

pub fn inside(mut locator: Locator, within: Locator) -> Locator {
    locator.within = Some(Box::new(within));
    locator
}

pub fn handle(h: &str) -> Locator {
    Locator {
        handle: Some(h.into()),
        ..Locator::default()
    }
}
