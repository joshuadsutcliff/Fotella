//! The non-destructive edit stack, the applied record, and original values.
//!
//! An [`EditStack`] is the full non-destructive state for one photo: at most
//! one [`Op`] per [`OpKind`], in canonical order. "Non-destructive" is the hard
//! requirement from the design (sections 6 and 10): the pixels are never
//! changed, so every operation must be reversible by discarding its record, and
//! the stack must remember the *original* value it replaced so an undo restores
//! the prior state exactly rather than assuming the identity.
//!
//! This is why [`set`](EditStack::set) returns an [`Applied`] record carrying
//! both the new operation and the value that was there before. A UI keeps those
//! records to drive undo/redo; the sidecar keeps only the current stack,
//! because the sidecar is durability (design: `.picasa.ini` is the durability
//! path), not an undo journal.

use crate::error::Result;
use crate::op::{Op, OpKind};

/// A record of one applied edit: the operation now in force and the value it
/// replaced. `previous` is `None` when the slot was empty (at identity) before.
///
/// This is the "record of what was applied and what the original values were"
/// the build brief asks for. Reversing an edit is `stack.restore(applied)`,
/// which needs no inverse maths because the prior value is stored verbatim.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Applied {
    /// The operation that is now in force after this edit.
    pub op: Op,
    /// The operation that occupied this slot before, or `None` if the slot was
    /// at its identity (no prior explicit op).
    pub previous: Option<Op>,
}

/// The non-destructive edit state for a single photo.
///
/// Invariant: at most one [`Op`] per [`OpKind`], and no identity ops are
/// stored. Setting an op to its identity removes it, so a reset stack is empty
/// and serialises to nothing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EditStack {
    ops: Vec<Op>,
}

impl EditStack {
    /// An empty stack: the photo is shown exactly as decoded.
    pub fn new() -> Self {
        EditStack { ops: Vec::new() }
    }

    /// Whether the stack has no operations (the photo is unedited).
    pub fn is_empty(&self) -> bool {
        self.ops.is_empty()
    }

    /// The operations in canonical [`OpKind::ALL`] order.
    pub fn ops(&self) -> Vec<Op> {
        let mut out = Vec::with_capacity(self.ops.len());
        for kind in OpKind::ALL {
            if let Some(op) = self.get(kind) {
                out.push(op);
            }
        }
        out
    }

    /// The current operation of a given kind, if any.
    pub fn get(&self, kind: OpKind) -> Option<Op> {
        self.ops.iter().copied().find(|o| o.kind() == kind)
    }

    /// Set an operation, validating it against its local bounds first.
    ///
    /// Returns an [`Applied`] record carrying the value that was replaced, so
    /// the caller can undo. If `op` is at its identity it is not stored and the
    /// slot is cleared, so a reset leaves no residue. Setting the same kind
    /// again replaces in place, keeping at most one op per kind. Ops are kept
    /// in canonical [`OpKind::ALL`] order internally, so two stacks with the
    /// same operations compare equal regardless of the order they were set in.
    pub fn set(&mut self, op: Op) -> Result<Applied> {
        let op = op.validate()?;
        let kind = op.kind();
        let previous = self.get(kind);
        // Remove any existing op of this kind.
        self.ops.retain(|o| o.kind() != kind);
        if !op.is_identity() {
            self.ops.push(op);
            self.canonicalize();
        }
        Ok(Applied { op, previous })
    }

    /// Reorder the internal op list into canonical [`OpKind::ALL`] order.
    fn canonicalize(&mut self) {
        let rank = |k: OpKind| OpKind::ALL.iter().position(|x| *x == k).unwrap();
        self.ops.sort_by_key(|o| rank(o.kind()));
    }

    /// Restore the slot to the `previous` value captured in an [`Applied`]
    /// record, undoing exactly that edit. Because the original value is stored,
    /// this is lossless and needs no inverse operation.
    pub fn restore(&mut self, applied: &Applied) -> Result<()> {
        let kind = applied.op.kind();
        self.ops.retain(|o| o.kind() != kind);
        if let Some(prev) = applied.previous {
            if !prev.is_identity() {
                self.ops.push(prev.validate()?);
                self.canonicalize();
            }
        }
        Ok(())
    }

    /// Clear an operation of the given kind, returning what was there.
    pub fn clear(&mut self, kind: OpKind) -> Option<Op> {
        let prev = self.get(kind);
        self.ops.retain(|o| o.kind() != kind);
        prev
    }

    /// Reset the whole stack to the original image.
    pub fn reset(&mut self) {
        self.ops.clear();
    }

    /// Build a stack from an iterator of operations, validating each and
    /// keeping the last one set for any repeated kind.
    pub fn from_ops<I: IntoIterator<Item = Op>>(ops: I) -> Result<Self> {
        let mut stack = EditStack::new();
        for op in ops {
            stack.set(op)?;
        }
        Ok(stack)
    }
}
