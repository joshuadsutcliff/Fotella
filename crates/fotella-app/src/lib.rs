//! Test seam for the integration tests under `tests/`.
//!
//! `fotella-app` ships one binary, `fotella`, whose modules are declared in
//! src/main.rs. An integration test links only a library, so without this file
//! it could not reach the sidecar store, the RAW route or the thumbnail loader
//! and would have to test stand-ins instead of the application's own code.
//! This library declares the same module files again so those tests can use
//! them. It is not an API: every module is hidden from documentation.
//!
//! The modules are left out of the library's own unit-test and doctest builds.
//! Their in-file tests already run in the binary's test target, and some of
//! them reach items only main.rs defines (raw.rs's tests call
//! `crate::scan_and_index`), so compiling them here would fail and would run
//! every unit test twice. `fixtures` is declared the same way so the
//! integration tests can write the same fixture photos the unit tests use.

#[cfg(not(any(test, doctest)))]
#[doc(hidden)]
pub mod albums;
#[cfg(not(any(test, doctest)))]
#[doc(hidden)]
pub mod capture;
#[cfg(not(any(test, doctest)))]
#[doc(hidden)]
pub mod edits;
#[cfg(not(any(test, doctest)))]
#[doc(hidden)]
pub mod fixtures;
#[cfg(not(any(test, doctest)))]
#[doc(hidden)]
pub mod import;
// Built in the library's unit-test build too: it reaches only the catalog and
// core crates, and its unit tests run under `cargo test --lib`.
#[doc(hidden)]
pub mod index_recovery;
#[cfg(not(any(test, doctest)))]
#[doc(hidden)]
pub mod library;
#[cfg(not(any(test, doctest)))]
#[doc(hidden)]
pub mod library_ui;
#[cfg(not(any(test, doctest)))]
#[doc(hidden)]
pub mod metadata;
#[cfg(not(any(test, doctest)))]
#[doc(hidden)]
pub mod moves;
#[cfg(not(any(test, doctest)))]
#[doc(hidden)]
pub mod output_worker;
#[cfg(not(any(test, doctest)))]
#[doc(hidden)]
pub mod picasa;
#[cfg(not(any(test, doctest)))]
#[doc(hidden)]
pub mod raw;
// The test-facing move recovery wrappers. The binary does not declare this
// module, so it carries no unused entry point (WI-09 change 6).
#[cfg(not(any(test, doctest)))]
#[doc(hidden)]
pub mod recovery_seam;
#[cfg(not(any(test, doctest)))]
#[doc(hidden)]
pub mod sidecar;
#[cfg(not(any(test, doctest)))]
#[doc(hidden)]
pub mod thumbs;
