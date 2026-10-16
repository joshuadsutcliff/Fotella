//! `grainfold-edit`: the non-destructive edit model.
//!
//! This is iteration 3's second deliverable from the ratified design
//! (`docs/2026-10-15-Ratified-Design-and-Build-Plan.md`, sections 6 and 10):
//! the non-destructive operation list that `.picasa.ini` edits round-trip into.
//!
//! The three pieces:
//!
//! 1. [`op`]: the seven operations the design names (rotate, crop, straighten,
//!    exposure, contrast, white balance, saturation) modelled as *data* with
//!    *local bounds*. Nothing here touches a pixel; the stack is a description
//!    of an edit, so it can drive a full render, a thumbnail or a preview, and
//!    is undone by discarding a record rather than by inverse maths.
//! 2. [`record`]: the [`EditStack`](record::EditStack) holding at most one op
//!    per kind, and the [`Applied`](record::Applied) record that captures what
//!    was applied and the original value it replaced, so undo is lossless.
//! 3. [`sidecar`]: the durability path. It round-trips the stack through the
//!    lossless `.picasa.ini` writer in `grainfold-catalog`, writing grainfold's
//!    edits beside Picasa's own keys without disturbing them.
//!
//! Core crates carry no UI dependency (design section 2); this crate holds none.
//! It depends only on `grainfold-catalog` for the sidecar durability path.

pub mod error;
pub mod op;
pub mod record;
pub mod sidecar;

pub use error::{EditError, Result};
pub use op::{Bounds, CropRect, Op, OpKind, Rotate};
pub use record::{Applied, EditStack};
pub use sidecar::{edit_section, read_stack, write_stack, EDIT_SECTION_PREFIX};
