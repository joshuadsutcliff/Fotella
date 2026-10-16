//! Round-trip the edit stack into a `.picasa.ini` sidecar.
//!
//! The ratified design names the `.picasa.ini` writer in `grainfold-catalog` as
//! the durability path for non-destructive edits (sections 6 and 10). This
//! module is the bridge: it reads an [`EditStack`] out of a [`PicasaIni`] and
//! writes one back, using only [`PicasaIni::set`], which is surgical and
//! lossless. Keys this crate does not model, comments, blank lines, ordering
//! and the whole of Picasa's own `[filename]` section ride through untouched,
//! because catalog's writer never rewrites a line it was not told to.
//!
//! # Where edits are stored
//!
//! grainfold's edit stack is written under a dedicated section named
//! `grainfold.edit:<filename>`, one key per operation, using grainfold's own
//! [`OpKind::key`] names. It is kept out of Picasa's own `[<filename>]` section
//! deliberately: Picasa's `rotate`/`crop`/`filters` keys have their own exact
//! grammar and another tool (or a future Picasa) may read them, so grainfold
//! writes its edits beside them rather than over them. A grainfold edit is
//! therefore additive and reversible at the sidecar level too: clearing the
//! stack removes grainfold's keys and leaves any Picasa keys exactly as found.

use grainfold_catalog::PicasaIni;

use crate::error::Result;
use crate::op::{Op, OpKind};
use crate::record::EditStack;

/// The section-name prefix grainfold writes its edit stack under. The photo's
/// file name is appended, e.g. `grainfold.edit:IMG_0001.JPG`, so each photo in
/// a folder sidecar has its own edit section.
pub const EDIT_SECTION_PREFIX: &str = "grainfold.edit:";

/// The section name grainfold uses for `filename`'s edit stack.
pub fn edit_section(filename: &str) -> String {
    format!("{EDIT_SECTION_PREFIX}{filename}")
}

/// Read the edit stack for `filename` out of a parsed sidecar. An absent
/// section, or one with only unmodelled keys, yields an empty stack. A key
/// whose value does not parse is a hard error rather than a silent drop, so a
/// corrupt sidecar is a finding, not invisible data loss.
pub fn read_stack(ini: &PicasaIni, filename: &str) -> Result<EditStack> {
    let section_name = edit_section(filename);
    let section = match ini.section(&section_name) {
        Some(s) => s,
        None => return Ok(EditStack::new()),
    };
    let mut ops: Vec<Op> = Vec::new();
    for (key, value) in section.entries() {
        if let Some(kind) = OpKind::from_key(key.trim()) {
            ops.push(Op::parse(kind, value)?);
        }
        // A key we do not recognise inside our own section is left for a future
        // version; read_stack ignores it and the lossless writer preserves it.
    }
    EditStack::from_ops(ops)
}

/// Write `stack` into `ini` for `filename`, replacing grainfold's edit keys in
/// place and leaving every other byte of the sidecar untouched.
///
/// This both sets the keys the stack currently has and clears the keys for ops
/// the stack no longer has, so a reset or an undo converges the sidecar to the
/// current state. Because it only ever calls [`PicasaIni::set`] and removes
/// grainfold keys, a parse-then-write with no change is byte-exact.
pub fn write_stack(ini: &mut PicasaIni, filename: &str, stack: &EditStack) {
    let section_name = edit_section(filename);

    // Set every op currently in the stack.
    for op in stack.ops() {
        ini.set(&section_name, op.kind().key(), &op.serialize_value());
    }

    // Clear grainfold keys for ops no longer present, using catalog's surgical
    // remove so nothing else in the sidecar is disturbed. A no-op when the key
    // was not there, so a parse-then-write with no change stays byte-exact.
    for kind in OpKind::ALL {
        if stack.get(kind).is_none() {
            ini.remove(&section_name, kind.key());
        }
    }
}
