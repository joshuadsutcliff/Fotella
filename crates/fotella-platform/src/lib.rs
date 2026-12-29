//! Quarantined OS FFI shims for `fotella-core` and `fotella-ui`.
//!
//! Tier 2 pure-Rust desktop architecture isolates all `unsafe` platform calls
//! inside this crate so `fotella-core` and `fotella-ui` enforce
//! `#![forbid(unsafe_code)]`.

pub mod accessibility;
pub mod desk;
pub mod durable;
pub mod fs_ops;
pub mod macos_menu;
pub mod memory;
pub mod print;
pub mod screenshot;
pub mod surface;
pub mod surrogate_input;
