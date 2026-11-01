//! Round-trip the edit stack into a legacy sidecar.
//!
//! The ratified design names the legacy sidecar writer in `fotella-catalog` as
//! the durability path for non-destructive edits (sections 6 and 10). This
//! module is the bridge: it reads an [`EditStack`] out of a [`LosslessIni`] and
//! writes one back, using only [`LosslessIni::set`], which is surgical and
//! lossless. Keys this crate does not model, comments, blank lines, ordering
//! and the whole of the legacy app's own `[filename]` section ride through untouched,
//! because catalog's writer never rewrites a line it was not told to.
//!
//! # Where edits are stored
//!
//! fotella's edit stack is written under a dedicated section named
//! `fotella.edit:<filename>`, one key per operation, using fotella's own
//! [`OpKind::key`] names. It is kept out of the legacy app's own `[<filename>]` section
//! deliberately: the legacy app's `rotate`/`crop`/`filters` keys have their own exact
//! grammar and another tool (or a future the legacy app) may read them, so fotella
//! writes its edits beside them rather than over them. A fotella edit is
//! therefore additive and reversible at the sidecar level too: clearing the
//! stack removes fotella's keys and leaves any the legacy app keys exactly as found.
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
//! legacy sidecar stays the single durability path.

use fotella_catalog::LosslessIni;
use fotella_image::RawDevelopRecipe;

use crate::error::{EditError, Result};
use crate::op::{Op, OpKind, TextBox};
use crate::record::{Applied, EditStack, ExportMetadata};
use crate::version::{
    FinalCropStack, FloatStack, RenderVersion, StackRecord, RENDER_VERSION_KEY, SCHEMA_VERSION_KEY,
};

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
fn section_or_legacy<'a>(ini: &'a LosslessIni, name: &str) -> Option<fotella_catalog::Section<'a>> {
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

/// The key prefix, inside the `[fotella.edit:<file>]` section, under which the
/// RAW develop recipe fields are stored as `raw.<field>`. No [`OpKind::key`]
/// contains a dot, so these keys can never collide with an op key, and
/// `read_edit_stack` matches keys exactly so it ignores them.
pub const RAW_RECIPE_KEY_PREFIX: &str = "raw.";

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
///
/// This is the v1 byte path's loader. It checks the version keys first: a v2
/// record is refused with [`EditError::WrongRenderVersion`], and an unknown or
/// inconsistent version is refused too. A sidecar with no version keys is v1
/// and reads exactly as it always has. Use [`read_record`] to load either.
pub fn read_stack(ini: &LosslessIni, filename: &str) -> Result<EditStack> {
    match read_version(ini, filename)? {
        RenderVersion::V1 => read_edit_stack(ini, filename, true),
        RenderVersion::V2 => Err(EditError::WrongRenderVersion {
            expected: RenderVersion::V1.as_u32(),
            found: RenderVersion::V2.as_u32(),
        }),
        RenderVersion::V3 => Err(EditError::WrongRenderVersion {
            expected: RenderVersion::V1.as_u32(),
            found: RenderVersion::V3.as_u32(),
        }),
    }
}

/// Read the record for `filename` as whichever render version it was saved
/// under. The version comes only from the stored keys: both absent or `1`/`1`
/// is [`StackRecord::V1`], `2`/`2` is [`StackRecord::V2`], anything else is an
/// error. A v2 record is read from the same op keys, export metadata, undo
/// journal and redo section as v1, and never seeds the legacy the legacy app text
/// record.
pub fn read_record(ini: &LosslessIni, filename: &str) -> Result<StackRecord> {
    match read_version(ini, filename)? {
        RenderVersion::V1 => Ok(StackRecord::V1(read_edit_stack(ini, filename, true)?)),
        RenderVersion::V2 => {
            let mut stack = FloatStack::from_inner(read_edit_stack(ini, filename, false)?);
            stack.set_raw_develop(read_raw_recipe(ini, filename)?);
            Ok(StackRecord::V2(stack))
        }
        RenderVersion::V3 => {
            let mut stack = FloatStack::from_inner(read_edit_stack(ini, filename, false)?);
            stack.set_raw_develop(read_raw_recipe(ini, filename)?);
            Ok(StackRecord::V3(FinalCropStack::from_inner(stack)))
        }
    }
}

/// Read the RAW develop recipe from the `raw.*` keys of the edit section. No
/// such key is `None`; any such key means a recipe is expected, and a partial
/// or malformed one is a hard error.
fn read_raw_recipe(ini: &LosslessIni, filename: &str) -> Result<Option<RawDevelopRecipe>> {
    let Some(section) = section_or_legacy(ini, &edit_section(filename)) else {
        return Ok(None);
    };
    let key = |name: &str| format!("{RAW_RECIPE_KEY_PREFIX}{name}");
    if !RawDevelopRecipe::FIELD_NAMES
        .iter()
        .any(|name| section.get(&key(name)).is_some())
    {
        return Ok(None);
    }
    let recipe = RawDevelopRecipe::from_fields(|name| {
        section.get(&key(name)).map(|v| v.trim().to_string())
    })?;
    Ok(Some(recipe))
}

/// Decide the render version from the two keys in the edit section.
///
/// Both absent is v1 (every sidecar written before the gate). `1`/`1` is v1 and
/// `2`/`2` is v2. A value that is not exactly `1` or `2` once trimmed is
/// [`EditError::UnsupportedVersion`], so a future version is refused rather
/// than defaulted. Any other combination, including a lone key, is
/// [`EditError::VersionMismatch`].
fn read_version(ini: &LosslessIni, filename: &str) -> Result<RenderVersion> {
    let section = section_or_legacy(ini, &edit_section(filename));
    let get = |key: &str| {
        section
            .as_ref()
            .and_then(|s| s.get(key))
            .map(|v| v.trim().to_string())
    };
    let parse = |key: &'static str, value: &str| match value {
        "1" => Ok(1u32),
        "2" => Ok(2u32),
        "3" => Ok(3u32),
        _ => Err(EditError::UnsupportedVersion {
            key,
            value: value.to_string(),
        }),
    };
    let schema = get(SCHEMA_VERSION_KEY);
    let render = get(RENDER_VERSION_KEY);
    let schema_n = schema
        .as_deref()
        .map(|v| parse(SCHEMA_VERSION_KEY, v))
        .transpose()?;
    let render_n = render
        .as_deref()
        .map(|v| parse(RENDER_VERSION_KEY, v))
        .transpose()?;
    match (schema_n, render_n) {
        (None, None) | (Some(1), Some(1)) => Ok(RenderVersion::V1),
        (Some(2), Some(2)) => Ok(RenderVersion::V2),
        (Some(3), Some(3)) => Ok(RenderVersion::V3),
        _ => Err(EditError::VersionMismatch {
            schema: schema.unwrap_or_else(|| "absent".to_string()),
            render: render.unwrap_or_else(|| "absent".to_string()),
        }),
    }
}

/// The shared body of [`read_stack`] and [`read_record`]. `seed_legacy_text`
/// allows the one-way the legacy app text courtesy read.
fn read_edit_stack(ini: &LosslessIni, filename: &str, seed_legacy_text: bool) -> Result<EditStack> {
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
    if seed_legacy_text {
        if let Some(text) = legacy_text(ini, filename) {
            ops.push(Op::Text(text));
        }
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

/// The courtesy read of the legacy app's legacy text record, one way.
///
/// A photo the legacy app captioned with its Text tool carries `text=1;...` in the
/// photo's own `[<filename>]` section. When Fotella has never written any
/// state for this photo (no edit, undo or redo section under either prefix),
/// that record seeds a text op, decoded by [`TextBox::from_legacy_record`].
/// Once Fotella writes its own record the legacy one is never consulted again,
/// so deleting the box in Fotella cannot bring it back, and Fotella never
/// writes, updates or removes the the legacy app key. `textactive=0` means the legacy app had
/// the text switched off, so nothing is seeded.
fn legacy_text(ini: &LosslessIni, filename: &str) -> Option<TextBox> {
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
    let legacy_section = ini.section(filename)?;
    if legacy_section.get("textactive").map(str::trim) == Some("0") {
        return None;
    }
    TextBox::from_legacy_record(legacy_section.get("text")?)
}

/// Move a pre-rename section out of the sidecar once its contents have been
/// written under the current name. Without this a saved sidecar would carry the
/// edit history twice, and the stale copy would be invisible to the reader but
/// still rewritten forever.
fn retire_legacy_section(ini: &mut LosslessIni, legacy_name: &str) {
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
fn read_indexed_section(ini: &LosslessIni, section_name: &str) -> Result<Vec<Applied>> {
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
fn read_journal(ini: &LosslessIni, filename: &str) -> Result<Vec<Applied>> {
    read_indexed_section(ini, &undo_section(filename))
}

/// Write `stack` into `ini` for `filename`, replacing fotella's edit keys in
/// place and leaving every other byte of the sidecar untouched.
///
/// This both sets the keys the stack currently has and clears the keys for ops
/// the stack no longer has, so a reset or an undo converges the sidecar to the
/// current state. It also persists the stack's undo journal to the
/// `fotella.undo:<file>` section so undo survives a restart. Because it only
/// ever calls [`LosslessIni::set`] and removes fotella keys, a parse-then-write
/// with no change is byte-exact.
///
/// The version keys are neither added nor removed here: a v2 record's keys must
/// survive a v1 writer untouched, because stripping them would silently
/// downgrade the record. Use [`write_record`] to choose the version explicitly.
pub fn write_stack(ini: &mut LosslessIni, filename: &str, stack: &EditStack) {
    write_parts(
        ini,
        filename,
        &stack.ops(),
        stack.export_metadata(),
        stack.journal(),
        stack.redo_stack(),
    );
}

/// Write a record under its own render version.
///
/// V1 is written exactly as [`write_stack`] does and then both version keys are
/// removed: absence means v1, and like the export metadata mark only the
/// non-default is ever written. V2 writes the same op, metadata, journal and
/// redo keys, then sets `schema_version=2` and `render_version=2` in the edit
/// section. An empty v2 stack still writes the two keys, so the section
/// survives and the photo stays identifiable as v2. The empty-section cleanup
/// never removes a section that still holds the version keys, which is the
/// intended result; it only removes the v1 section once the keys are gone.
pub fn write_record(ini: &mut LosslessIni, filename: &str, record: &StackRecord) {
    let section_name = edit_section(filename);
    match record {
        StackRecord::V1(stack) => {
            write_stack(ini, filename, stack);
            // A v1 record has no recipe: clear any left by a v2 write.
            for name in RawDevelopRecipe::FIELD_NAMES {
                ini.remove(&section_name, &format!("{RAW_RECIPE_KEY_PREFIX}{name}"));
            }
            ini.remove(&section_name, SCHEMA_VERSION_KEY);
            ini.remove(&section_name, RENDER_VERSION_KEY);
            ini.remove_section_if_empty(&section_name);
        }
        StackRecord::V2(stack) => {
            // Version keys first so the section is never empty during the
            // write and a fresh section lists them at the top.
            ini.set(&section_name, SCHEMA_VERSION_KEY, "2");
            ini.set(&section_name, RENDER_VERSION_KEY, "2");
            write_parts(
                ini,
                filename,
                &stack.ops(),
                stack.export_metadata(),
                stack.journal(),
                stack.redo_stack(),
            );
            // Recipe keys after write_parts; the version keys above keep the
            // section alive through its empty-section cleanup.
            match stack.raw_develop() {
                Some(recipe) => {
                    for (name, value) in recipe.to_fields() {
                        ini.set(
                            &section_name,
                            &format!("{RAW_RECIPE_KEY_PREFIX}{name}"),
                            &value,
                        );
                    }
                }
                None => {
                    for name in RawDevelopRecipe::FIELD_NAMES {
                        ini.remove(&section_name, &format!("{RAW_RECIPE_KEY_PREFIX}{name}"));
                    }
                }
            }
        }
        StackRecord::V3(stack) => {
            ini.set(&section_name, SCHEMA_VERSION_KEY, "3");
            ini.set(&section_name, RENDER_VERSION_KEY, "3");
            write_parts(
                ini,
                filename,
                &stack.ops(),
                stack.export_metadata(),
                stack.journal(),
                stack.redo_stack(),
            );
            match stack.raw_develop() {
                Some(recipe) => {
                    for (name, value) in recipe.to_fields() {
                        ini.set(
                            &section_name,
                            &format!("{RAW_RECIPE_KEY_PREFIX}{name}"),
                            &value,
                        );
                    }
                }
                None => {
                    for name in RawDevelopRecipe::FIELD_NAMES {
                        ini.remove(&section_name, &format!("{RAW_RECIPE_KEY_PREFIX}{name}"));
                    }
                }
            }
        }
    }
}

/// The shared body of [`write_stack`] and [`write_record`], taking the parts of
/// a record so it never needs to know which record type they came from.
fn write_parts(
    ini: &mut LosslessIni,
    filename: &str,
    ops: &[Op],
    export_metadata: ExportMetadata,
    journal: &[Applied],
    redo: &[Applied],
) {
    let section_name = edit_section(filename);

    // Set every op currently in the stack.
    for op in ops {
        ini.set(&section_name, op.kind().key(), &op.serialize_value());
    }

    // Clear fotella keys for ops no longer present, using catalog's surgical
    // remove so nothing else in the sidecar is disturbed. A no-op when the key
    // was not there, so a parse-then-write with no change stays byte-exact.
    for kind in OpKind::ALL {
        if !ops.iter().any(|op| op.kind() == kind) {
            ini.remove(&section_name, kind.key());
        }
    }

    // Persist the per-photo strip mark (round-7 decision 2) in the same edit
    // section. Only the non-default `Strip` is written; `Carry` removes the
    // key so an unmarked photo adds nothing and a cleared mark leaves no
    // residue. We never write `keep`, which would churn every sidecar.
    match export_metadata {
        ExportMetadata::Strip => {
            ini.set(&section_name, EXPORT_METADATA_KEY, EXPORT_METADATA_STRIP);
        }
        ExportMetadata::Carry => {
            ini.remove(&section_name, EXPORT_METADATA_KEY);
        }
    }

    write_journal(ini, filename, journal);
    retire_legacy_section(ini, &format!("{LEGACY_EDIT_SECTION_PREFIX}{filename}"));
    write_redo(ini, filename, redo);

    // Do not leave an empty fotella header behind when its last key is gone
    // (for example an undo back to no edits, or an exhausted redo stack). This
    // removes only a fotella section whose body is now empty; a section that
    // still holds keys, and every the legacy app section, is left untouched.
    ini.remove_section_if_empty(&section_name);
    ini.remove_section_if_empty(&undo_section(filename));
    ini.remove_section_if_empty(&redo_section(filename));
}

/// Persist the stack's undo journal to the `fotella.undo:<file>` section.
fn write_journal(ini: &mut LosslessIni, filename: &str, journal: &[Applied]) {
    write_indexed_section(ini, &undo_section(filename), journal);
    retire_legacy_section(ini, &format!("{LEGACY_UNDO_SECTION_PREFIX}{filename}"));
}

/// Persist the stack's redo stack to the `fotella.redo:<file>` section, so
/// redo survives a restart exactly as the undo journal does.
fn write_redo(ini: &mut LosslessIni, filename: &str, redo: &[Applied]) {
    write_indexed_section(ini, &redo_section(filename), redo);
    retire_legacy_section(ini, &format!("{LEGACY_REDO_SECTION_PREFIX}{filename}"));
}

/// Persist a slice of [`Applied`] records to `section_name`, one numbered entry
/// per record. Any stale entries left over from a longer prior list (for
/// example after an undo or redo shortened it) are removed, so the section
/// reflects exactly the current state. When the list is empty the section is
/// emptied of its numbered keys entirely, so an exhausted history leaves no
/// residue behind. Shared by the undo journal and the redo stack.
fn write_indexed_section(ini: &mut LosslessIni, section_name: &str, entries: &[Applied]) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::version::{FloatStack, StackRecord};

    /// Reachable only from inside the crate: the strip mark on a v2 record.
    #[test]
    fn v2_record_round_trips_losslessly() {
        let file = "IMG_0001.JPG";
        let mut inner = EditStack::new();
        inner.set(Op::Exposure(0.5)).unwrap();
        inner.set(Op::Exposure(1.0)).unwrap();
        inner.undo().unwrap();
        inner.set_export_metadata(ExportMetadata::Strip);
        assert!(!inner.journal_is_empty() && !inner.redo_is_empty());
        let record = StackRecord::V2(FloatStack::from_inner(inner));

        let mut ini = LosslessIni::parse("; kept comment\n[IMG_0001.JPG]\nstar=yes\n");
        write_record(&mut ini, file, &record);
        let text = ini.to_string_lossless();
        assert!(text.contains("schema_version=2") && text.contains("render_version=2"));
        assert!(text.contains("; kept comment") && text.contains("star=yes"));
        assert!(text.contains("export_metadata=strip"));
        assert!(text.contains("[fotella.undo:IMG_0001.JPG]"));
        assert!(text.contains("[fotella.redo:IMG_0001.JPG]"));

        let mut reread = LosslessIni::parse(&text);
        let back = read_record(&reread, file).unwrap();
        assert_eq!(back, record);

        write_record(&mut reread, file, &back);
        assert_eq!(
            reread.to_string_lossless(),
            text,
            "second write is byte-stable"
        );
    }

    fn sample_recipe() -> RawDevelopRecipe {
        RawDevelopRecipe {
            recipe_version: fotella_image::RAW_RECIPE_VERSION,
            decoder: "test".into(),
            make: "Make".into(),
            model: "Model".into(),
            width: 16,
            height: 12,
            cfa: vec![0, 1, 1, 2],
            black_levels: vec![512.0],
            white_levels: vec![16383],
            wb_gains: [2.0, 1.0, 1.5],
            wb_source: fotella_image::WhiteBalanceSource::AsShot,
            illuminants: vec![17, 21],
            cct_kelvin: Some(5503.25),
            matrix_weight: 0.3,
            matrix_rule: fotella_image::MatrixRule::Interpolated,
            cam_to_rec709: [1.0, 0.1, -0.1, 0.2, 0.9, 0.3, 0.0, 0.1, 1.1],
            demosaic: fotella_image::Demosaic::Bilinear,
            orientation: 6,
        }
    }

    #[test]
    fn raw_recipe_round_trips_and_clears() {
        let file = "IMG_0002.DNG";
        let mut stack = FloatStack::new();
        stack.set_raw_develop(Some(sample_recipe()));
        let record = StackRecord::V2(stack);
        let mut ini = LosslessIni::parse("; c\n[IMG_0002.DNG]\nstar=yes\n");
        write_record(&mut ini, file, &record);
        let text = ini.to_string_lossless();
        assert!(text.contains("raw.end=1"));
        let mut reread = LosslessIni::parse(&text);
        let back = read_record(&reread, file).unwrap();
        assert_eq!(back, record);
        write_record(&mut reread, file, &back);
        assert_eq!(reread.to_string_lossless(), text);

        // Clearing removes every raw key; a v1 write does too.
        let mut cleared = StackRecord::V2(FloatStack::new());
        write_record(&mut reread, file, &cleared);
        assert!(!reread.to_string_lossless().contains("raw."));
        write_record(&mut reread, file, &record);
        cleared = StackRecord::V1(EditStack::new());
        write_record(&mut reread, file, &cleared);
        assert!(!reread.to_string_lossless().contains("raw."));

        // read_edit_stack ignores raw keys on a v1 loader path.
        write_record(&mut reread, file, &record);
        assert!(matches!(
            read_stack(&reread, file),
            Err(EditError::WrongRenderVersion { .. })
        ));
    }
}
