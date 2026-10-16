//! Provider-neutral building blocks for Grainfold's optional AI layer.
//!
//! This crate owns descriptions and accounting, not model runtimes. Provider
//! adapters live in sibling crates and implement [`CapabilityProvider`]. AI
//! output is represented as a [`DerivedRecord`], which is deliberately safe to
//! discard and rebuild when its provenance no longer matches current inputs.

mod budget;
mod capability;
mod index;
mod job;
mod manifest;
mod provenance;

pub use budget::*;
pub use capability::*;
pub use index::*;
pub use job::*;
pub use manifest::*;
pub use provenance::*;
