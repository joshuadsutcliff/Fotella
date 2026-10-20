//! Round-trip the edit stack into a `.picasa.ini` sidecar.
//!
//! The ratified design names the `.picasa.ini` writer in `fotella-catalog` as
//! the durability path for non-destructive edits (sections 6 and 10). This
//! module is the bridge: it reads an [`EditStack`] out of a [`PicasaIni`] and
//! writes one back, using only [`PicasaIni::set`], which is surgical and
//! lossless. Keys this crate does not model, comments, blank lines, ordering
//! and the whole of Picasa's own `[filename]` section ride through untouched,
//! because catalog's writer never rewrites a line it was not told to.
//!
//! # Where edits are stored
//!
//! fotella's edit stack is written under a dedicated section named
//! `fotella.edit:<filename>`, one key per operation, using fotella's own
//! [`OpKind::key`] names. It is kept out of Picasa's own `[<filename>]` section
//! deliberately: Picasa's `rotate`/`crop`/`filters` keys have their own exact
//! grammar and another tool (or a future Picasa) may read them, so fotella
//! writes its edits beside them rather than over them. A fotella edit is
//! therefore additive and reversible at the sidecar level too: clearing the
//! stack removes fotella's keys and leaves any Picasa keys exactly as found.
//!
//! # The durable undo journal (round-4 decision 1)
//!
//! Alongside the edit section sits a second section, `fotella.undo:<file>`,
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

use fotella_catalog::PicasaIni;

use crate::error::{EditError, Result};
use crate::op::{Op, OpKind, TextBox};
use crate::record::{Applied, EditStack, ExportMetadata};

/// The section-name prefix fotella writes its edit stack under. The photo's
/// file name is appended, e.g. `fotella.edit:IMG_0001.JPG`, so each photo in
/// a folder sidecar has its own edit section.
pub const EDIT_SECTION_PREFIX: &str = "fotella.edit:";

/// The section-name prefix fotella writes its undo journal under, beside the
/// edit section, e.g. `fotella.undo:IMG_0001.JPG`.
pub const UNDO_SECTION_PREFIX: &str = "fotella.undo:";

/// The section-name prefix fotella writes its redo stack under, beside the
/// edit and undo sections, e.g. `fotella.redo:IMG_0001.JPG`. Redo is the
/// counterpart of undo and persists the same way, so a user who undoes, closes
/// the app and reopens can still redo (round-5 decision).
pub const REDO_SECTION_PREFIX: &str = "fotella.redo:";

/// The section prefixes this product wrote before it was renamed from Grainfold.
///
/// Sidecars already on disk carry these, so every read falls back to them and
/// every write removes them once the data has moved under the current prefix. A
/// reader that knew only the new names would report every pre-rename photo as
/// unedited, which loses the user's work.
const LEGACY_EDIT_SECTION_PREFIX: &str = "grainfold.edit:";
const LEGACY_UNDO_SECTION_PREFIX: &str = "grainfold.undo:";
const LEGACY_REDO_SECTION_PREFIX: &str = "grainfold.redo:";

/// Look up `name` in the sidecar, falling back to the pre-rename spelling of the
/// same section. `name` always carries the current prefix, so the fallback is a
/// single prefix substitution rather than a second lookup table.
fn section_or_legacy<'a>(ini: &'a PicasaIni, name: &str) -> Option<fotella_catalog::Section<'a>> {
    if let Some(section) = ini.section(name) {
        return Some(section);
    }
    let legacy = name.replacen(CURRENT_PREFIX, LEGACY_PREFIX, 1);
    if legacy == name {
        return None;
    }
    ini.section(&legacy)
}

/// The current section-name prefix, used by the legacy fallback above.
const CURRENT_PREFIX: &str = "fotella.";
/// The prefix this product used before the rename.
const LEGACY_PREFIX: &str = "grainfold.";

/// The marker used in a serialised journal entry for a `previous` of `None`
/// (the slot was at its identity before the edit).
const NO_PREVIOUS: &str = "~";

/// The key, inside the `[fotella.edit:<file>]` section, under which the
/// per-photo export metadata choice is persisted (round-7 decision 2). Only the
/// non-default [`ExportMetadata::Strip`] is ever written, as `export_metadata=strip`;
/// absence of the key means [`ExportMetadata::Carry`], so an unmarked photo
/// adds nothing to its sidecar. The key lives in the existing edit section
/// rather than a section of its own, per the coordinator's settled naming.
pub const EXPORT_METADATA_KEY: &str = "export_metadata";

/// The value written under [`EXPORT_METADATA_KEY`] when a photo is marked to
/// strip its descriptive metadata on export.
const EXPORT_METADATA_STRIP: &str = "strip";

/// The section name fotella uses for `filename`'s edit stack.
pub fn edit_section(filename: &str) -> String {
    format!("{EDIT_SECTION_PREFIX}{filename}")
}

/// The section name fotella uses for `filename`'s undo journal.
pub fn undo_section(filename: &str) -> String {
    format!("{UNDO_SECTION_PREFIX}{filename}")
}

/// The section name fotella uses for `filename`'s redo stack.
pub fn redo_section(filename: &str) -> String {
    format!("{REDO_SECTION_PREFIX}{filename}")
}

/// Serialise one [`Applied`] record to the compact `<kind>:<new>:<prev>` form a
/// journal entry stores. `previous` of `None` is written as `~`. The op and its
/// previous always share a kind (a `set` replaces in the same slot), so the
/// kind is written once.
fn serialize_applied(applied: &Applied) -> String {
    let kind = applied.op.kind();
    let new = applied.op.serialize_value();
    let prev = match &applied.previous {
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
    let kind =
        OpKind::from_key(kind_key.trim()).ok_or_else(|| EditError::Parse(value.to_string()))?;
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
/// the `fotella.undo:<file>` section, so [`EditStack::undo`] works right
/// after a reload with no in-memory state carried across the restart.
pub fn read_stack(ini: &PicasaIni, filename: &str) -> Result<EditStack> {
    let section_name = edit_section(filename);
    let mut ops: Vec<Op> = Vec::new();
    let mut export_metadata = ExportMetadata::Carry;
    if let Some(section) = section_or_legacy(ini, &section_name) {
        for (key, value) in section.entries() {
            let key = key.trim();
            if let Some(kind) = OpKind::from_key(key) {
                ops.push(Op::parse(kind, value)?);
            } else if key == EXPORT_METADATA_KEY {
                // The per-photo strip mark (round-7 decision 2). Only `strip`
                // is ever written; absence means carry. Inference: any value
                // other than exactly `strip` is read as carry rather than
                // treated as an error, so a hand-edited or future value can
                // never silently strip metadata the user did not ask to drop.
                if value.trim() == EXPORT_METADATA_STRIP {
                    export_metadata = ExportMetadata::Strip;
                }
            }
            // A key we do not recognise inside our own section is left for a
            // future version; read_stack ignores it and the lossless writer
            // preserves it.
        }
    }
    if let Some(text) = legacy_text(ini, filename) {
        ops.push(Op::Text(text));
    }
    let mut stack = EditStack::from_ops(ops)?;
    stack.set_export_metadata(export_metadata);

    // Restore the undo journal, entries in index order so chronology is kept.
    let journal = read_journal(ini, filename)?;
    stack.set_journal(journal);
    // Restore the redo stack the same way, so redo survives a restart.
    let redo = read_indexed_section(ini, &redo_section(filename))?;
    stack.set_redo(redo);
    Ok(stack)
}

/// The courtesy read of Picasa's legacy text record, one way.
///
/// A photo Picasa captioned with its Text tool carries `text=1;...` in the
/// photo's own `[<filename>]` section. When Fotella has never written any
/// state for this photo (no edit, undo or redo section under either prefix),
/// that record seeds a text op, decoded by [`TextBox::from_picasa_record`].
/// Once Fotella writes its own record the legacy one is never consulted again,
/// so deleting the box in Fotella cannot bring it back, and Fotella never
/// writes, updates or removes the Picasa key. `textactive=0` means Picasa had
/// the text switched off, so nothing is seeded.
fn legacy_text(ini: &PicasaIni, filename: &str) -> Option<TextBox> {
    let ours = [
        edit_section(filename),
        undo_section(filename),
        redo_section(filename),
    ];
    if ours
        .iter()
        .any(|name| section_or_legacy(ini, name).is_some())
    {
        return None;
    }
    let picasa = ini.section(filename)?;
    if picasa.get("textactive").map(str::trim) == Some("0") {
        return None;
    }
    TextBox::from_picasa_record(picasa.get("text")?)
}

/// Move a pre-rename section out of the sidecar once its contents have been
/// written under the current name. Without this a saved sidecar would carry the
/// edit history twice, and the stale copy would be invisible to the reader but
/// still rewritten forever.
fn retire_legacy_section(ini: &mut PicasaIni, legacy_name: &str) {
    let keys: Vec<String> = match ini.section(legacy_name) {
        Some(section) => section
            .entries()
            .iter()
            .map(|(k, _)| k.trim().to_string())
            .collect(),
        None => return,
    };
    for key in keys {
        ini.remove(legacy_name, key.as_str());
    }
    ini.remove_section_if_empty(legacy_name);
}

/// Read and reconstruct an index-keyed section of [`Applied`] records, oldest
/// entry first. Entries are keyed by their position; we sort numerically so the
/// order is stable regardless of the sidecar's physical key order. Shared by
/// the undo journal and the redo stack, which serialise identically.
fn read_indexed_section(ini: &PicasaIni, section_name: &str) -> Result<Vec<Applied>> {
    let section = match section_or_legacy(ini, section_name) {
        Some(s) => s,
        None => return Ok(Vec::new()),
    };
    let mut indexed: Vec<(usize, &str)> = Vec::new();
    for (key, value) in section.entries() {
        if let Ok(i) = key.trim().parse::<usize>() {
            indexed.push((i, value));
        }
    }
    indexed.sort_by_key(|(i, _)| *i);
    let mut out = Vec::with_capacity(indexed.len());
    for (_, value) in indexed {
        out.push(parse_applied(value)?);
    }
    Ok(out)
}

/// Read and reconstruct the undo journal for `filename`, oldest entry first.
fn read_journal(ini: &PicasaIni, filename: &str) -> Result<Vec<Applied>> {
    read_indexed_section(ini, &undo_section(filename))
}

/// Write `stack` into `ini` for `filename`, replacing fotella's edit keys in
/// place and leaving every other byte of the sidecar untouched.
///
/// This both sets the keys the stack currently has and clears the keys for ops
/// the stack no longer has, so a reset or an undo converges the sidecar to the
/// current state. It also persists the stack's undo journal to the
/// `fotella.undo:<file>` section so undo survives a restart. Because it only
/// ever calls [`PicasaIni::set`] and removes fotella keys, a parse-then-write
/// with no change is byte-exact.
pub fn write_stack(ini: &mut PicasaIni, filename: &str, stack: &EditStack) {
    let section_name = edit_section(filename);

    // Set every op currently in the stack.
    for op in stack.ops() {
        ini.set(&section_name, op.kind().key(), &op.serialize_value());
    }

    // Clear fotella keys for ops no longer present, using catalog's surgical
    // remove so nothing else in the sidecar is disturbed. A no-op when the key
    // was not there, so a parse-then-write with no change stays byte-exact.
    for kind in OpKind::ALL {
        if stack.get(kind).is_none() {
            ini.remove(&section_name, kind.key());
        }
    }

    // Persist the per-photo strip mark (round-7 decision 2) in the same edit
    // section. Only the non-default `Strip` is written; `Carry` removes the
    // key so an unmarked photo adds nothing and a cleared mark leaves no
    // residue. We never write `keep`, which would churn every sidecar.
    match stack.export_metadata() {
        ExportMetadata::Strip => {
            ini.set(&section_name, EXPORT_METADATA_KEY, EXPORT_METADATA_STRIP);
        }
        ExportMetadata::Carry => {
            ini.remove(&section_name, EXPORT_METADATA_KEY);
        }
    }

    write_journal(ini, filename, stack);
    retire_legacy_section(ini, &format!("{LEGACY_EDIT_SECTION_PREFIX}{filename}"));
    write_redo(ini, filename, stack);

    // Do not leave an empty fotella header behind when its last key is gone
    // (for example an undo back to no edits, or an exhausted redo stack). This
    // removes only a fotella section whose body is now empty; a section that
    // still holds keys, and every Picasa section, is left untouched.
    ini.remove_section_if_empty(&section_name);
    ini.remove_section_if_empty(&undo_section(filename));
    ini.remove_section_if_empty(&redo_section(filename));
}

/// Persist the stack's undo journal to the `fotella.undo:<file>` section.
fn write_journal(ini: &mut PicasaIni, filename: &str, stack: &EditStack) {
    write_indexed_section(ini, &undo_section(filename), stack.journal());
    retire_legacy_section(ini, &format!("{LEGACY_UNDO_SECTION_PREFIX}{filename}"));
}

/// Persist the stack's redo stack to the `fotella.redo:<file>` section, so
/// redo survives a restart exactly as the undo journal does.
fn write_redo(ini: &mut PicasaIni, filename: &str, stack: &EditStack) {
    write_indexed_section(ini, &redo_section(filename), stack.redo_stack());
    retire_legacy_section(ini, &format!("{LEGACY_REDO_SECTION_PREFIX}{filename}"));
}

/// Persist a slice of [`Applied`] records to `section_name`, one numbered entry
/// per record. Any stale entries left over from a longer prior list (for
/// example after an undo or redo shortened it) are removed, so the section
/// reflects exactly the current state. When the list is empty the section is
/// emptied of its numbered keys entirely, so an exhausted history leaves no
/// residue behind. Shared by the undo journal and the redo stack.
fn write_indexed_section(ini: &mut PicasaIni, section_name: &str, entries: &[Applied]) {
    // Write the current entries under their chronological index.
    for (i, applied) in entries.iter().enumerate() {
        ini.set(section_name, &i.to_string(), &serialize_applied(applied));
    }

    // Remove any higher-numbered entries a previous, longer list left behind.
    // Scan the existing section for numbered keys past the current length.
    let mut stale: Vec<String> = Vec::new();
    if let Some(section) = ini.section(section_name) {
        for (key, _) in section.entries() {
            if let Ok(i) = key.trim().parse::<usize>() {
                if i >= entries.len() {
                    stale.push(key.trim().to_string());
                }
            }
        }
    }
    for key in stale {
        ini.remove(section_name, &key);
    }
}
