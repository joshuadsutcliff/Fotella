//! Render versions and the versioned stack record.
//!
//! A saved edit is only a description. The same description rendered by two
//! different pipelines gives two different photos, so every stack record carries
//! the render semantics it was made under, and the reader refuses to guess.
//!
//! # Two kinds of version
//!
//! * `schema_version` is the record grammar: which keys exist and how their
//!   values are spelled.
//! * `render_version` is the render semantics of the whole stack: which kernels
//!   and which pipeline turn the record into pixels.
//!
//! Op-level versions such as [`RETOUCH_RENDER_VERSION`](crate::op::RETOUCH_RENDER_VERSION)
//! cover only the record grammar of that one op. They do not replace the stack
//! render version.
//!
//! The two stored keys are [`SCHEMA_VERSION_KEY`] and [`RENDER_VERSION_KEY`],
//! both inside the `[fotella.edit:<file>]` section. Missing keys mean version 1,
//! so every sidecar written before the gate existed is a v1 record. Readers
//! never reinterpret a v1 record through the float kernels, and an unknown
//! version is a loud error, never a default.
//!
//! # The version lives in the type
//!
//! [`EditStack`] is the v1 byte-render record and is unchanged. [`FloatStack`]
//! is the v2 float record. [`StackRecord`] is the stored version field lifted
//! into the type system: the variant is the version. `FloatStack` deliberately
//! never exposes an `EditStack` (no deref, no accessor, no conversion), so a v2
//! record cannot be handed to the byte kernels by accident.
//!
//! # THE BUMP RULE
//!
//! This is for a future author who has not read the plan. A kernel or pipeline
//! change needs a new render version when all three of these hold:
//!
//! 1. The same source bytes and a valid saved Fotella stack can reach the
//!    changed code.
//! 2. The canonical CPU full-resolution output differs in any pixel, or in any
//!    covered output metadata.
//! 3. The difference comes from decode, camera data, input transform, op order,
//!    math, interpolation, alpha handling, output transform, rounding, or a
//!    changed default.
//!
//! The golden corpus decides. The v1 goldens under
//! `tests/goldens/render_v1/` are frozen. If any golden of a prior version
//! changes, either restore the old path, or add a new render version and keep
//! the old path alive. Never re-bless a frozen golden.
//!
//! No bump is needed for UI layout, caches, scheduling, faster code that is
//! byte-exact with the old code, a GPU preview while the canonical CPU output
//! stays fixed, or a new op that old stacks cannot contain. (A change to the
//! record grammar may still need a `schema_version` bump even when the render
//! version stays put.)
//!
//! Bug fixes follow the same rule. A fix that changes pixels of saved stacks is
//! a new render version. A security defect makes the old version a loud
//! unsupported error plus an explicit migration, never silent new pixels.

use crate::error::Result;
use crate::op::{Op, OpKind};
use crate::record::{Applied, EditStack, ExportMetadata};

/// The sidecar key holding the record grammar version.
pub const SCHEMA_VERSION_KEY: &str = "schema_version";

/// The sidecar key holding the render semantics version.
pub const RENDER_VERSION_KEY: &str = "render_version";

/// Which render semantics a stack record belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderVersion {
    /// The frozen gamma-byte kernels. What every sidecar without version keys
    /// means.
    V1 = 1,
    /// The linear float core. Only the ops ported to float can render.
    V2 = 2,
}

impl RenderVersion {
    /// The number stored in the sidecar for this version.
    pub fn as_u32(self) -> u32 {
        self as u32
    }
}

/// The v2 float stack record.
///
/// It forwards the editing API of [`EditStack`] (one op per kind, a journal,
/// redo) but never hands out the inner stack, so it cannot reach the byte
/// kernels. Whether an op can actually render in v2 is decided at render time
/// by [`render`](crate::render::render), which refuses ops not yet ported.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FloatStack {
    edits: EditStack,
}

impl FloatStack {
    /// An empty v2 record.
    pub fn new() -> Self {
        Self::default()
    }

    /// Build from ops, validating each against its bounds.
    pub fn from_ops<I: IntoIterator<Item = Op>>(ops: I) -> Result<Self> {
        Ok(Self {
            edits: EditStack::from_ops(ops)?,
        })
    }

    /// The ops currently set, in canonical kind order.
    pub fn ops(&self) -> Vec<Op> {
        self.edits.ops()
    }

    /// The op of `kind`, if set.
    pub fn get(&self, kind: OpKind) -> Option<Op> {
        self.edits.get(kind)
    }

    /// Set an op, recording the change for undo.
    pub fn set(&mut self, op: Op) -> Result<Applied> {
        self.edits.set(op)
    }

    /// Undo the most recent edit.
    pub fn undo(&mut self) -> Result<Option<Applied>> {
        self.edits.undo()
    }

    /// Redo the most recently undone edit.
    pub fn redo(&mut self) -> Result<Option<Applied>> {
        self.edits.redo()
    }

    /// Whether no op is set.
    pub fn is_empty(&self) -> bool {
        self.edits.is_empty()
    }

    /// Always [`RenderVersion::V2`].
    pub fn render_version(&self) -> RenderVersion {
        RenderVersion::V2
    }

    /// Wrap a stack the sidecar reader rebuilt. Crate-private so the inner
    /// stack can go in but never come back out.
    pub(crate) fn from_inner(edits: EditStack) -> Self {
        Self { edits }
    }

    pub(crate) fn journal(&self) -> &[Applied] {
        self.edits.journal()
    }

    pub(crate) fn redo_stack(&self) -> &[Applied] {
        self.edits.redo_stack()
    }

    pub(crate) fn export_metadata(&self) -> ExportMetadata {
        self.edits.export_metadata()
    }
}

/// A stack record tagged with its render version. The variant is the stored
/// version field.
#[derive(Debug, Clone, PartialEq)]
pub enum StackRecord {
    /// A v1 byte-render record.
    V1(EditStack),
    /// A v2 float record.
    V2(FloatStack),
}

impl StackRecord {
    /// The render version of this record.
    pub fn render_version(&self) -> RenderVersion {
        match self {
            StackRecord::V1(_) => RenderVersion::V1,
            StackRecord::V2(_) => RenderVersion::V2,
        }
    }

    /// The record grammar version: 1 for V1, 2 for V2.
    pub fn schema_version(&self) -> u32 {
        match self {
            StackRecord::V1(_) => 1,
            StackRecord::V2(_) => 2,
        }
    }
}
