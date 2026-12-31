//! The keys that `press` takes, by the names a page hears them under
//! (`KeyboardEvent.key`), and where they go.

use spul_protocol::protocol::{Error, ErrorKind, Modifier, Node};

use crate::{closest, pipeline::has_state, select_all::SELECT_ALL_MODIFIER, ActResult};

const SHIFT: &str = "\u{E008}";
const CONTROL: &str = "\u{E009}";
const ALT: &str = "\u{E00A}";
const META: &str = "\u{E03D}";

/// The modifiers, as WebDriver writes them.
const MODIFIERS: [(&str, &str); 5] = [
    ("Shift", SHIFT),
    ("Control", CONTROL),
    ("Alt", ALT),
    ("Meta", META),
    ("ControlOrMeta", SELECT_ALL_MODIFIER),
];

/// The other keys that are no character, as WebDriver writes them.
const KEYS: [(&str, &str); 27] = [
    ("Enter", "\u{E007}"),
    ("Escape", "\u{E00C}"),
    ("Tab", "\u{E004}"),
    ("Space", " "),
    ("Backspace", "\u{E003}"),
    ("Delete", "\u{E017}"),
    ("Insert", "\u{E016}"),
    ("ArrowLeft", "\u{E012}"),
    ("ArrowUp", "\u{E013}"),
    ("ArrowRight", "\u{E014}"),
    ("ArrowDown", "\u{E015}"),
    ("Home", "\u{E011}"),
    ("End", "\u{E010}"),
    ("PageUp", "\u{E00E}"),
    ("PageDown", "\u{E00F}"),
    ("F1", "\u{E031}"),
    ("F2", "\u{E032}"),
    ("F3", "\u{E033}"),
    ("F4", "\u{E034}"),
    ("F5", "\u{E035}"),
    ("F6", "\u{E036}"),
    ("F7", "\u{E037}"),
    ("F8", "\u{E038}"),
    ("F9", "\u{E039}"),
    ("F10", "\u{E03A}"),
    ("F11", "\u{E03B}"),
    ("F12", "\u{E03C}"),
];

/// A modifier, as WebDriver writes it.
pub(crate) fn modifier(which: Modifier) -> &'static str {
    match which {
        Modifier::Shift => SHIFT,
        Modifier::Control => CONTROL,
        Modifier::Alt => ALT,
        Modifier::Meta => META,
        Modifier::ControlOrMeta => SELECT_ALL_MODIFIER,
    }
}

/// The keys to hold for `Shift+Tab`, in order: the modifiers, then the key.
pub(crate) fn chord(key: Option<&str>) -> ActResult<Vec<String>> {
    let Some(whole) = key.filter(|key| !key.is_empty()) else {
        return Err(Error::new(
            ErrorKind::InvalidParams,
            "press needs the key to press, such as Escape",
        ));
    };
    let mut held = Vec::new();
    let mut rest = whole;
    // The key can be a + itself, as in Control++.
    while let Some((name, after)) = rest.split_once('+').filter(|(_, after)| !after.is_empty()) {
        let Some((_, modifier)) = MODIFIERS.iter().find(|(known, _)| *known == name) else {
            break;
        };
        held.push((*modifier).to_owned());
        rest = after;
    }
    let known = KEYS.iter().chain(&MODIFIERS);
    let named = known.clone().find(|(name, _)| *name == rest);
    let mut characters = rest.chars();
    let last = match (named, characters.next(), characters.next()) {
        (Some((_, key)), ..) => (*key).to_owned(),
        (None, Some('\n'), None) => "\u{E007}".to_owned(),
        (None, Some('\t'), None) => "\u{E004}".to_owned(),
        // WebDriver gives those in this range a meaning of their own.
        (None, Some(c), None) if !('\u{E000}'..='\u{F8FF}').contains(&c) => c.to_string(),
        _ => {
            let mut unknown = Error::new(
                ErrorKind::InvalidParams,
                format!(
                    "\"{whole}\" is no key: name one, such as Escape or a, after any modifiers, \
                     as in Shift+Tab"
                ),
            );
            let names = known.map(|(name, _)| (*name).to_owned());
            unknown.data.choices = Some(closest(rest, names.collect()));
            return Err(unknown);
        }
    };
    // As a keyboard has it. Chrome would type A, and call the key a.
    let shifted = held.iter().any(|key| key == SHIFT);
    held.push(match (shifted, named) {
        (true, None) => capital(last),
        _ => last,
    });
    Ok(held)
}

/// The capital of a letter, if that is one letter too.
fn capital(key: String) -> String {
    let upper = key.to_uppercase();
    match upper.chars().count() {
        1 => upper,
        _ => key,
    }
}

/// The node that has the focus, in `root` or below it: the innermost.
pub(crate) fn focused(root: &Node) -> Option<&Node> {
    let inside = root.children.iter().find_map(focused);
    inside.or_else(|| has_state(root, "focused").then_some(root))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_a_character_or_a_name_after_its_modifiers() {
        for (key, held) in [
            ("a", vec!["a"]),
            ("é", vec!["é"]),
            ("Escape", vec!["\u{E00C}"]),
            ("Space", vec![" "]),
            (" ", vec![" "]),
            ("+", vec!["+"]),
            ("Shift+Tab", vec!["\u{E008}", "\u{E004}"]),
            ("Control++", vec!["\u{E009}", "+"]),
            ("Control+Shift+k", vec!["\u{E009}", "\u{E008}", "K"]),
            ("Shift+ß", vec!["\u{E008}", "ß"]),
            ("ControlOrMeta+a", vec![SELECT_ALL_MODIFIER, "a"]),
            ("Shift", vec!["\u{E008}"]),
        ] {
            assert_eq!(chord(Some(key)).unwrap(), held, "{key}");
        }
    }

    #[test]
    fn a_name_that_is_no_key_lists_those_there_are() {
        for (key, closest) in [("Esc", "End"), ("escape", "Escape"), ("Ctrl+Entr", "Enter")] {
            let error = chord(Some(key)).unwrap_err();
            assert_eq!(error.data.kind, ErrorKind::InvalidParams, "{key}");
            let names = error.data.choices.unwrap();
            assert!(names.iter().any(|c| c.value == closest), "{key}: {names:?}");
        }
        for key in [None, Some(""), Some("ab"), Some("\u{E007}")] {
            let error = chord(key).unwrap_err();
            assert_eq!(error.data.kind, ErrorKind::InvalidParams, "{key:?}");
        }
    }
}
