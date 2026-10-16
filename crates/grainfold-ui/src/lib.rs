//! `grainfold-ui`: the UI layer.
//!
//! This round holds the toolkit gate spike only. [`grid`] is the toolkit
//! independent layout maths for the virtualised thumbnail grid, [`bench`] is
//! the fixed workload and frame statistics shared by the iced spike
//! (`examples/iced_grid.rs`) and the egui fallback (`examples/egui_grid.rs`),
//! so neither toolkit can drift from the other's workload.
//!
//! See the ratified design in the vault at
//! `Areas/Work/Projects/Grainfold/Design/2026-10-15-Ratified-Design-and-Build-Plan.md`.

pub mod bench;
pub mod grid;
