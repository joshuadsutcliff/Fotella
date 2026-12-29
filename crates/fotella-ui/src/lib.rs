//! `fotella-ui`: the UI layer.
//!
//! [`gallery`] is the library window, laid out as the legacy app's: menu bar,
//! toolbar, folder list beside a folder-grouped grid, photo tray and output
//! buttons, and a lightbox with an exposure edit, undo and export behind the
//! [`edit::EditStore`] seam. [`photo_grid`] is the grid as one custom iced widget, drawn from
//! the toolkit independent layout maths in [`grid`]. [`loader`] decodes off
//! the UI thread through a caller supplied [`loader::Loader`].
//!
//! [`bench`] is the iteration 1 toolkit gate workload, shared by the iced
//! spike (`examples/iced_grid.rs`) and the egui fallback
//! (`examples/egui_grid.rs`), so neither toolkit can drift from the other's.
//!
//! [`theme`] is the legacy app's palette, sampled from the captures; [`metrics`] is
//! every size, computed from the window; [`icons`] is the button icon set,
//! drawn in code; [`prefs`] holds the two presentation toggles. [`surface`]
//! reads what the live window's presentation surface declares to the
//! compositor, which decides whether the display path is managed; [`display`]
//! holds the managed display state and encodes the lightbox for the monitor.
//! [`metadata`] is the [`metadata::MetadataStore`] seam the library reads and
//! writes stars, captions, keywords and the hidden state through.
//!
//! ## Native accessibility (`accesskit`) status on `iced 0.14`
//!
//! `iced 0.14` (`iced_winit 0.14.1`) does not expose a native `accesskit` tree
//! bridge, and pulling `accesskit` manually would conflict with `fotella-ui`'s
//! `objc2 0.6` dependency graph. Until upstream `iced` ships AccessKit support,
//! `fotella-ui` maintains WCAG 2.2 AA (`>= 4.5:1`) text contrast across every
//! palette and appearance style, full `Tab` / `Shift+Tab` keyboard reachability
//! with `2px` focus rings across the shell and settings dialogs, explicit labels
//! on ambiguous controls, and OS reduced-motion / reduced-transparency probes
//! quarantined in `fotella-platform`.
//!
//! See the ratified design in the vault at
//! `Areas/Work/Projects/Fotella/Design/2026-10-15-Ratified-Design-and-Build-Plan.md`.

#![forbid(unsafe_code)]

pub mod bench;
pub mod caption;
pub mod collage_view;
pub mod collections;
pub mod display;
pub mod edit;
pub mod gallery;
pub mod grid;
pub mod icons;
pub mod loader;
pub mod metadata;
pub mod metrics;
pub mod photo_grid;
pub mod prefs;
pub mod print_view;
pub mod screenshot;
pub mod surface;
pub mod surrogate_input;
pub mod theme;
pub mod update;
