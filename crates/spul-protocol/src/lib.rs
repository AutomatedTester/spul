//! Wire types for Spul, kept in step with the JSON Schemas in `spec/`.
//!
//! The schemas are the source of truth. The tests in `tests/spec_examples.rs`
//! check every example in `spec/examples` against both the schema and these
//! types, so a change to one without the other fails CI.

pub mod codes;
pub mod components;
pub mod performance;
pub mod protocol;
pub mod services;
pub mod skills;
pub mod timeline;
pub mod tool;
#[cfg(feature = "validate")]
pub mod validate;
pub mod world;
