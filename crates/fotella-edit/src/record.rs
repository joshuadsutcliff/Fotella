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
//! records to drive undo/redo.
//!
//! # Durable undo (round-4 decision 1)
//!
//! The undo history used to live only in memory, held by the UI, so closing
//! the app lost it: a reopened photo kept its *current* edit but could no
//! longer be undone. Josh's round-4 decision makes undo survive a restart. The
//! stack therefore keeps its own [`Applied`] journal in a `journal` field, and
//! the sidecar persists it under a `[fotella.undo:<file>]` section beside the
//! `[fotella.edit:<file>]` state section. A reload reconstructs both: the
//! current stack from the edit section and the journal from the undo section,
//! so [`undo`](EditStack::undo) works immediately after the app is reopened.
//! legacy sidecar stays the single durability path (design sections 6 and 10);
//! the journal is simply a second section in the same sidecar, not a new file.

use crate::error::Result;
use crate::op::{Op, OpKind};

/// Whether an export of this photo should carry the original's descriptive
/// metadata through, or strip it.
///
/// This is a per-photo privacy choice, not a per-session one (round-7 decision
/// 2): a user who marks a photo to strip location and caption data before
/// sharing it expects that choice to outlive the app being closed, because a
/// silently lost mark can ship the very data the user believed removed. The
/// mark therefore persists in the photo's sidecar alongside its edit stack.
///
/// [`Carry`](Self::Carry) is the default and means "export with the original's
/// EXIF, XMP and IPTC intact"; it is never written to the sidecar, since
/// absence already means carry and writing a `keep` would churn every sidecar
/// for nothing. [`Strip`](Self::Strip) means "remove the descriptive and
/// locating metadata on export" and is the only value ever persisted.
///
/// Note (inference): ICC colour profiles are deliberately *not* governed by
/// this choice. ICC is colour interpretation, not personal metadata, so it
/// survives under both policies; stripping it would shift how the export
/// renders, a regression the user never asked for. That survival is enforced
/// in the exporter, not here; this enum only records the user's descriptive
/// metadata choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExportMetadata {
    /// Carry the original's descriptive metadata (EXIF, XMP, IPTC) through on
    /// export. The default, and never persisted to the sidecar.
    #[default]
    Carry,
    /// Strip the original's descriptive and locating metadata on export. The
    /// only value persisted; its presence in the sidecar is the strip mark.
    Strip,
}

/// A record of one applied edit: the operation now in force and the value it
/// replaced. `previous` is `None` when the slot was empty (at identity) before.
///
/// This is the "record of what was applied and what the original values were"
/// the build brief asks for. Reversing an edit is `stack.restore(applied)`,
/// which needs no inverse maths because the prior value is stored verbatim.
#[derive(Debug, Clone, PartialEq)]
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
///
/// The stack also carries a durable undo `journal`: every [`set`](Self::set)
/// pushes the [`Applied`] record it produced, and [`undo`](Self::undo) pops the
/// last one and reverses it. The journal is persisted to and restored from the
/// sidecar (see the module docs), so undo survives an app restart. Two stacks
/// compare equal when both their ops and their journals match, so a reload
/// round-trip can be asserted exactly.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EditStack {
    ops: Vec<Op>,
    journal: Vec<Applied>,
    redo: Vec<Applied>,
    export_metadata: ExportMetadata,
}

impl EditStack {
    /// An empty stack: the photo is shown exactly as decoded.
    pub fn new() -> Self {
        EditStack {
            ops: Vec::new(),
            journal: Vec::new(),
            redo: Vec::new(),
            export_metadata: ExportMetadata::Carry,
        }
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
        self.ops.iter().find(|o| o.kind() == kind).cloned()
    }

    /// Set an operation, validating it against its local bounds first.
    ///
    /// Returns an [`Applied`] record carrying the value that was replaced, so
    /// the caller can undo. The same record is also pushed onto the stack's
    /// durable undo [`journal`](Self::journal), so [`undo`](Self::undo) can
    /// reverse it later even after the stack has been persisted and reloaded.
    /// If `op` is at its identity it is not stored and the slot is cleared, so
    /// a reset leaves no residue, but the journal still records the transition
    /// so the identity set can itself be undone. Setting the same kind again
    /// replaces in place, keeping at most one op per kind. Ops are kept in
    /// canonical [`OpKind::ALL`] order internally, so two stacks with the same
    /// operations compare equal regardless of the order they were set in.
    pub fn set(&mut self, op: Op) -> Result<Applied> {
        let op = op.validate()?;
        let kind = op.kind();
        let previous = self.get(kind);
        // Remove any existing op of this kind.
        self.ops.retain(|o| o.kind() != kind);
        if !op.is_identity() {
            self.ops.push(op.clone());
            self.canonicalize();
        }
        let applied = Applied { op, previous };
        self.journal.push(applied.clone());
        // A new edit invalidates any undone history: a subsequent redo must not
        // land on top of an unrelated change. This is standard editor
        // behaviour and keeps the redo stack meaningful.
        self.redo.clear();
        Ok(applied)
    }

    /// Reorder the internal op list into canonical [`OpKind::ALL`] order.
    fn canonicalize(&mut self) {
        let rank = |k: OpKind| OpKind::ALL.iter().position(|x| *x == k).unwrap();
        self.ops.sort_by_key(|o| rank(o.kind()));
    }

    /// Restore the slot to the `previous` value captured in an [`Applied`]
    /// record, undoing exactly that edit. Because the original value is stored,
    /// this is lossless and needs no inverse operation.
    ///
    /// This operates on the stack's *ops* only; it does not touch the journal,
    /// so a caller holding an [`Applied`] in memory can replay history exactly
    /// as before. To undo the most recent edit using the stack's own durable
    /// journal (the path that survives a restart), use [`undo`](Self::undo).
    pub fn restore(&mut self, applied: &Applied) -> Result<()> {
        let kind = applied.op.kind();
        self.ops.retain(|o| o.kind() != kind);
        if let Some(prev) = &applied.previous {
            if !prev.is_identity() {
                self.ops.push(prev.validate()?);
                self.canonicalize();
            }
        }
        Ok(())
    }

    /// Undo the most recent edit using the stack's own durable journal, popping
    /// its last [`Applied`] record and restoring the prior value. Returns the
    /// record that was undone, or `None` if the journal is empty (nothing to
    /// undo).
    ///
    /// This is the durable-undo entry point: because the journal is persisted
    /// to the sidecar and rebuilt on load, `undo` works immediately after the
    /// app is closed and reopened, with no in-memory state carried across the
    /// restart. It is implemented on top of [`restore`](Self::restore) so the
    /// reversal maths is shared and stays lossless.
    pub fn undo(&mut self) -> Result<Option<Applied>> {
        match self.journal.pop() {
            Some(applied) => {
                self.restore(&applied)?;
                // Remember the undone edit so it can be re-applied by redo.
                self.redo.push(applied.clone());
                Ok(Some(applied))
            }
            None => Ok(None),
        }
    }

    /// Redo the most recently undone edit, re-applying it and moving it back
    /// onto the undo journal. Returns the record that was redone, or `None` if
    /// the redo stack is empty (nothing to redo). Calling [`redo`](Self::redo)
    /// repeatedly walks back up the undone history in reverse order, so a
    /// three-step undo followed by three redos restores the original sequence
    /// exactly.
    ///
    /// Applying the redone edit means re-installing `applied.op` into its slot.
    /// It is the counterpart of [`undo`](Self::undo): where undo restores the
    /// `previous` value and parks the record on the redo stack, redo restores
    /// the `op` value and parks the record back on the journal. A new
    /// [`set`](Self::set) clears the redo stack, so redo can never re-apply an
    /// edit that a later change has invalidated.
    ///
    /// Redo is durable in the same way undo is: the redo stack is persisted to
    /// the sidecar and rebuilt on load (see the module docs), so a user who
    /// undoes, closes the app and reopens can still redo.
    pub fn redo(&mut self) -> Result<Option<Applied>> {
        match self.redo.pop() {
            Some(applied) => {
                self.reapply(&applied)?;
                self.journal.push(applied.clone());
                Ok(Some(applied))
            }
            None => Ok(None),
        }
    }

    /// Re-install the `op` captured in an [`Applied`] record into its slot,
    /// re-applying exactly that edit. The counterpart of
    /// [`restore`](Self::restore): restore installs `previous`, reapply
    /// installs `op`. It touches ops only, not the journal or redo stack, so
    /// [`redo`](Self::redo) composes it with the stack bookkeeping.
    fn reapply(&mut self, applied: &Applied) -> Result<()> {
        let kind = applied.op.kind();
        self.ops.retain(|o| o.kind() != kind);
        if !applied.op.is_identity() {
            self.ops.push(applied.op.validate()?);
            self.canonicalize();
        }
        Ok(())
    }

    /// The redo stack in application order (oldest-undone first, so the last
    /// element is the next edit a [`redo`](Self::redo) will re-apply). This is
    /// what the sidecar persists for redo and what a reload restores.
    pub fn redo_stack(&self) -> &[Applied] {
        &self.redo
    }

    /// Whether the redo stack is empty (nothing to redo).
    pub fn redo_is_empty(&self) -> bool {
        self.redo.is_empty()
    }

    /// Replace the redo stack wholesale, used by the sidecar reader to
    /// reinstate a persisted redo history on load, so [`redo`](Self::redo)
    /// resumes exactly where it left off before the restart.
    pub fn set_redo(&mut self, redo: Vec<Applied>) {
        self.redo = redo;
    }

    /// The photo's export metadata choice: whether an export carries the
    /// original's descriptive metadata or strips it. Defaults to
    /// [`ExportMetadata::Carry`].
    ///
    /// This is a per-photo privacy fact, persisted to the sidecar beside the
    /// edit stack (round-7 decision 2), so the UI can read it back after a
    /// restart with no new plumbing: it rides the same
    /// [`read_stack`](crate::read_stack)/[`write_stack`](crate::write_stack)
    /// path as the ops, journal and redo stack.
    pub fn export_metadata(&self) -> ExportMetadata {
        self.export_metadata
    }

    /// Whether this photo is marked to strip its descriptive metadata on
    /// export. Convenience for `self.export_metadata() == ExportMetadata::Strip`.
    pub fn is_strip_marked(&self) -> bool {
        self.export_metadata == ExportMetadata::Strip
    }

    /// Set the photo's export metadata choice. Setting
    /// [`ExportMetadata::Strip`] marks the photo; setting
    /// [`ExportMetadata::Carry`] (the default) clears the mark. Only the
    /// non-default `Strip` is ever persisted, so clearing the mark removes the
    /// key from the sidecar rather than writing a `keep`.
    pub fn set_export_metadata(&mut self, value: ExportMetadata) {
        self.export_metadata = value;
    }

    /// The durable undo journal in chronological order (oldest first). Each
    /// entry is an [`Applied`] record produced by a [`set`](Self::set). This is
    /// what the sidecar persists and what a reload restores.
    pub fn journal(&self) -> &[Applied] {
        &self.journal
    }

    /// Whether the undo journal is empty (nothing to undo).
    pub fn journal_is_empty(&self) -> bool {
        self.journal.is_empty()
    }

    /// Replace the undo journal wholesale, used by the sidecar reader to
    /// reinstate a persisted journal on load. The ops themselves come from the
    /// edit section; this reinstates the history so [`undo`](Self::undo) picks
    /// up exactly where it left off before the restart.
    pub fn set_journal(&mut self, journal: Vec<Applied>) {
        self.journal = journal;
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
    ///
    /// Reconstruction is not a user edit, so it does not populate the undo
    /// journal: the sidecar reader rebuilds the ops with this and then restores
    /// the persisted journal separately via [`set_journal`](Self::set_journal).
    pub fn from_ops<I: IntoIterator<Item = Op>>(ops: I) -> Result<Self> {
        let mut stack = EditStack::new();
        for op in ops {
            stack.set(op)?;
        }
        stack.journal.clear();
        Ok(stack)
    }
}
