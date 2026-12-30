//! The modifier that selects all with A. The daemon launches Chrome on its own
//! machine, so its system is the browser's.

/// Command, on a Mac. CI runs tests/type_text.rs there too.
pub(crate) const SELECT_ALL_MODIFIER: &str = "\u{E03D}";
