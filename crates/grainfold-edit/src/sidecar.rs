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
//!
//! # The durable undo journal (round-4 decision 1)
//!
//! Alongside the edit section sits a second section, `grainfold.undo:<file>`,
//! holding the stack's undo journal so undo survives an app restart. Each
//! journal entry is one [`Applied`](crate::record::Applied) record serialised
//! as `<kind>:<new>:<prev>`, keyed by its chronological index (`0`, `1`, ...),
//! with a `prev` of `~` meaning the slot was at its identity before the edit.
//! On write the journal is rewritten in full and any stale higher-numbered
//! entries from a longer prior journal are removed, so the section always
//! reflects exactly the current history. On read the journal is parsed back
//! and reinstated with [`EditStack::set_journal`], so `undo` resumes exactly
//! where it left off. The journal lives in the same sidecar as everything else;
//! `.picasa.ini` stays the single durability path.

use grainfold_catalog::PicasaIni;

use crate::error::{EditError, Result};
use crate::op::{Op, OpKind};
use crate::record::{Applied, EditStack};

/// The section-name prefix grainfold writes its edit stack under. The photo's
/// file name is appended, e.g. `grainfold.edit:IMG_0001.JPG`, so each photo in
/// a folder sidecar has its own edit section.
pub const EDIT_SECTION_PREFIX: &str = "grainfold.edit:";

/// The section-name prefix grainfold writes its undo journal under, beside the
/// edit section, e.g. `grainfold.undo:IMG_0001.JPG`.
pub const UNDO_SECTION_PREFIX: &str = "grainfold.undo:";

/// The marker used in a serialised journal entry for a `previous` of `None`
/// (the slot was at its identity before the edit).
const NO_PREVIOUS: &str = "~";

/// The section name grainfold uses for `filename`'s edit stack.
pub fn edit_section(filename: &str) -> String {
    format!("{EDIT_SECTION_PREFIX}{filename}")
}

/// The section name grainfold uses for `filename`'s undo journal.
pub fn undo_section(filename: &str) -> String {
    format!("{UNDO_SECTION_PREFIX}{filename}")
}

/// Serialise one [`Applied`] record to the compact `<kind>:<new>:<prev>` form a
/// journal entry stores. `previous` of `None` is written as `~`. The op and its
/// previous always share a kind (a `set` replaces in the same slot), so the
/// kind is written once.
fn serialize_applied(applied: &Applied) -> String {
    let kind = applied.op.kind();
    let new = applied.op.serialize_value();
    let prev = match applied.previous {
        Some(p) => p.serialize_value(),
        None => NO_PREVIOUS.to_string(),
    };
    format!("{}:{}:{}", kind.key(), new, prev)
}

/// Parse one journal entry back into an [`Applied`] record. The reverse of
/// [`serialize_applied`]. A malformed entry is a hard error, so a corrupt undo
/// section is a finding rather than silent history loss.
fn parse_applied(value: &str) -> Result<Applied> {
    let mut parts = value.splitn(3, ':');
    let kind_key = parts.next().unwrap_or("");
    let new = parts
        .next()
        .ok_or_else(|| EditError::Parse(value.to_string()))?;
    let prev = parts
        .next()
        .ok_or_else(|| EditError::Parse(value.to_string()))?;
    let kind = OpKind::from_key(kind_key.trim())
        .ok_or_else(|| EditError::Parse(value.to_string()))?;
    let op = Op::parse(kind, new)?;
    let previous = if prev.trim() == NO_PREVIOUS {
        None
    } else {
        Some(Op::parse(kind, prev)?)
    };
    Ok(Applied { op, previous })
}

/// Read the edit stack for `filename` out of a parsed sidecar. An absent
/// section, or one with only unmodelled keys, yields an empty stack. A key
/// whose value does not parse is a hard error rather than a silent drop, so a
/// corrupt sidecar is a finding, not invisible data loss.
///
/// The returned stack also carries its restored undo journal, read back from
/// the `grainfold.undo:<file>` section, so [`EditStack::undo`] works right
/// after a reload with no in-memory state carried across the restart.
pub fn read_stack(ini: &PicasaIni, filename: &str) -> Result<EditStack> {
    let section_name = edit_section(filename);
    let mut ops: Vec<Op> = Vec::new();
    if let Some(section) = ini.section(&section_name) {
        for (key, value) in section.entries() {
            if let Some(kind) = OpKind::from_key(key.trim()) {
                ops.push(Op::parse(kind, value)?);
            }
            // A key we do not recognise inside our own section is left for a
            // future version; read_stack ignores it and the lossless writer
            // preserves it.
        }
    }
    let mut stack = EditStack::from_ops(ops)?;

    // Restore the undo journal, entries in index order so chronology is kept.
    let journal = read_journal(ini, filename)?;
    stack.set_journal(journal);
    Ok(stack)
}

/// Read and reconstruct the undo journal for `filename`, oldest entry first.
/// Entries are keyed by their chronological index; we sort numerically so the
/// journal order is stable regardless of the sidecar's physical key order.
fn read_journal(ini: &PicasaIni, filename: &str) -> Result<Vec<Applied>> {
    let section_name = undo_section(filename);
    let section = match ini.section(&section_name) {
        Some(s) => s,
        None => return Ok(Vec::new()),
    };
    // Collect (index, value) for keys that are a bare integer, then sort by
    // index so chronological order survives any reordering of the lines.
    let mut indexed: Vec<(usize, &str)> = Vec::new();
    for (key, value) in section.entries() {
        if let Ok(i) = key.trim().parse::<usize>() {
            indexed.push((i, value));
        }
    }
    indexed.sort_by_key(|(i, _)| *i);
    let mut journal = Vec::with_capacity(indexed.len());
    for (_, value) in indexed {
        journal.push(parse_applied(value)?);
    }
    Ok(journal)
}

/// Write `stack` into `ini` for `filename`, replacing grainfold's edit keys in
/// place and leaving every other byte of the sidecar untouched.
///
/// This both sets the keys the stack currently has and clears the keys for ops
/// the stack no longer has, so a reset or an undo converges the sidecar to the
/// current state. It also persists the stack's undo journal to the
/// `grainfold.undo:<file>` section so undo survives a restart. Because it only
/// ever calls [`PicasaIni::set`] and removes grainfold keys, a parse-then-write
/// with no change is byte-exact.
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

    write_journal(ini, filename, stack);
}

/// Persist the stack's undo journal to the `grainfold.undo:<file>` section,
/// one numbered entry per [`Applied`] record. Any stale entries left over from
/// a longer prior journal (for example after an `undo` shortened it) are
/// removed, so the section reflects exactly the current history.
fn write_journal(ini: &mut PicasaIni, filename: &str, stack: &EditStack) {
    let section_name = undo_section(filename);
    let journal = stack.journal();

    // Write the current journal entries under their chronological index.
    for (i, applied) in journal.iter().enumerate() {
        ini.set(&section_name, &i.to_string(), &serialize_applied(applied));
    }

    // Remove any higher-numbered entries a previous, longer journal left behind.
    // We keep probing upward until a key is absent; journals only grow by one
    // per edit, so a bounded sweep past the current length is enough. Scan the
    // existing section to find the real maximum rather than guessing.
    let mut stale: Vec<String> = Vec::new();
    if let Some(section) = ini.section(&section_name) {
        for (key, _) in section.entries() {
            if let Ok(i) = key.trim().parse::<usize>() {
                if i >= journal.len() {
                    stale.push(key.trim().to_string());
                }
            }
        }
    }
    for key in stale {
        ini.remove(&section_name, &key);
    }
}
