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
//! grammar and another tool (or a future legacy app) may read them, so fotella
//! writes its edits beside them rather than over them. A fotella edit is
//! therefore additive and reversible at the sidecar level too: clearing the
//! stack removes fotella's keys and leaves any legacy app keys exactly as found.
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
//!
//! # Groups and `journal_version`
//!
//! One undo step can span several lines. A counted header opens it, and the
//! numbered keys stay contiguous, so a key counts lines and not steps:
//!
//! ```text
//! [fotella.undo:IMG_0001.JPG]
//! journal_version=2
//! 0=straighten:2.5:~
//! 1=@group:2
//! 2=rotate:rotate(0):rotate(1)
//! 3=straighten:0:2.5
//! ```
//!
//! `journal_version` carries the grammar of these two sections, on its own: it
//! does not move `schema_version` or `render_version`. Absent means 1. It is
//! written as `2` only while the section holds a group, so a record with no group
//! writes the bytes it always did.
//!
//! The reader refuses what it does not understand, because the writer overwrites
//! and deletes numbered keys it did not parse, so an ignored entry would be lost
//! on the next save. A refusal in either section refuses the history and not the
//! record: the valid ops are returned with both lists empty and
//! [`EditStack::history_refusal`] set, and a write of that stack leaves both
//! sections as they are on disk (Phase 4 contract section 3).
//!
//! # Durable metadata and the authority split
//!
//! A third family of keys lives in `[fotella.meta:<file>]`: star, caption,
//! keywords, hidden, albums, plus the capture-date and GPS overrides. Which of
//! these the sidecar owns, and which the index merely projects, is decided by
//! the table in [`fotella_catalog::authority`]; the sidecar is authoritative
//! and the index is rebuilt from it. The writer here touches only
//! `OWNED_META_KEYS` and their `.seed` siblings, so every other key in that
//! section and every other section rides through byte for byte. The legacy
//! app's own INI is only ever passed as `&LosslessIni`, so the type system
//! proves Fotella never writes it; a one-way seed copies legacy values once
//! and records them under `<key>.seed`.
//!
//! Identity across moves: the (folder, file name) pair names a photo's
//! sections in its folder's `.fotella.ini`, so moving or renaming a file must
//! carry its `edit`, `undo`, `redo` and `meta` sections with it
//! ([`move_records`], [`move_records_within`]); contract section 2.

use fotella_catalog::authority::{
    classify, decode_bool, decode_gps, decode_list, decode_text, encode_bool, encode_gps,
    encode_list, encode_text, meta_section, seed_as_fotella, DurableMetadata, Provenance,
    KEY_ALBUMS, KEY_CAPTION, KEY_CAPTURE_DATE, KEY_GPS, KEY_HIDDEN, KEY_KEYWORDS, KEY_STAR,
    LEGACY_KEY_ALBUMS, LEGACY_KEY_CAPTION, LEGACY_KEY_HIDDEN, LEGACY_KEY_KEYWORDS, LEGACY_KEY_STAR,
    META_SECTION_PREFIX, OWNED_META_KEYS, SEEDABLE_KEYS, SEED_SUFFIX,
};
use fotella_catalog::{normalise_capture_date, LosslessIni};
use fotella_image::RawDevelopRecipe;

use crate::error::{EditError, Result};
use crate::op::{Op, OpKind, TextBox};
use crate::record::{Applied, EditStack, ExportMetadata, JournalEntry};
use crate::version::{
    refuse_retouch_in_v3, FinalCropStack, FloatStack, RenderVersion, StackRecord,
    RENDER_VERSION_KEY, SCHEMA_VERSION_KEY,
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

/// The section prefixes this product wrote before it was renamed to Fotella.
///
/// Sidecars already on disk carry these, so every read falls back to them and
/// every write removes them once the data has moved under the current prefix. A
/// reader that knew only the new names would report every pre-rename photo as
/// unedited, which loses the user's work.
///
/// Retention and sunset (ruled 2026-11-03): read-only, migrated forward on
/// write, and deleted at the 1.0 cut, because the repository is private and
/// no build a user could hold predates the rename. Falsifier: a pre-rename
/// section in a folder restored from a backup.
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

/// The word opening a group header, the value `@group:<n>` of a numbered key. No
/// [`OpKind::key`] starts with `@`, so a header can never read as a plain entry.
pub const GROUP_ENTRY_WORD: &str = "@group";

/// The key, inside an undo or redo section, naming that section's grammar.
/// Absent means 1, and a section holding no group never writes it.
pub const JOURNAL_VERSION_KEY: &str = "journal_version";

/// The grammar this build writes for a section holding a group, and the newest
/// it reads.
pub const JOURNAL_VERSION: u32 = 2;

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

/// Serialise one undo step to its lines: one plain entry for one member, or a
/// `@group:<n>` header and `n` plain entries for several.
pub fn serialize_entry(entry: &JournalEntry) -> Vec<String> {
    let members = entry.applied();
    let mut lines = Vec::with_capacity(members.len() + 1);
    if members.len() > 1 {
        lines.push(format!("{GROUP_ENTRY_WORD}:{}", members.len()));
    }
    lines.extend(members.iter().map(serialize_applied));
    lines
}

/// Read a section's `journal_version`. Absent is 1. Anything but exactly `1` or
/// `2` is [`EditError::UnsupportedVersion`], `0` and a future version alike, so
/// no entry of an unknown grammar is ever parsed.
fn read_journal_version(entries: &[(&str, &str)]) -> Result<u32> {
    let mut found = None;
    for (key, value) in entries {
        if key.trim() != JOURNAL_VERSION_KEY {
            continue;
        }
        let version = match value.trim() {
            "1" => 1,
            "2" => JOURNAL_VERSION,
            other => {
                return Err(EditError::UnsupportedVersion {
                    key: JOURNAL_VERSION_KEY,
                    value: other.to_string(),
                })
            }
        };
        if found.replace(version).is_some() {
            return Err(EditError::Parse(format!(
                "{JOURNAL_VERSION_KEY} appears more than once"
            )));
        }
    }
    Ok(found.unwrap_or(1))
}

/// The member count of a `@group:<n>` header. Any other `@` word, or a count that
/// is not a plainly written integer of at least 2, is [`EditError::Parse`].
fn parse_group_count(line: &str) -> Result<usize> {
    let count = line
        .strip_prefix(GROUP_ENTRY_WORD)
        .and_then(|rest| rest.strip_prefix(':'))
        .and_then(|text| text.parse::<usize>().ok().filter(|n| n.to_string() == text))
        .filter(|n| *n >= 2);
    count.ok_or_else(|| EditError::Parse(line.to_string()))
}

/// Parse the entries of an undo or redo section into steps, oldest first.
///
/// Numeric keys must be exactly `0..k` as this writer spells them, in any physical
/// order: a gap, a duplicate or a missing `0` is [`EditError::Parse`]. Without
/// that, sorting would hand a later unrelated entry to a group whose member was
/// lost. A group header needs `journal_version=2`, at least two members, enough
/// following lines, no nested header and no repeated kind. Non-numeric keys are
/// not this parser's business and are ignored, as the writer preserves them.
pub fn parse_entries(entries: &[(&str, &str)]) -> Result<Vec<JournalEntry>> {
    let version = read_journal_version(entries)?;

    let mut indexed: Vec<(usize, &str, &str)> = Vec::new();
    for (key, value) in entries {
        let key = key.trim();
        // A run of digits too long for `usize` is still a numeric key, and the
        // sequence check below refuses it.
        let all_digits = !key.is_empty() && key.bytes().all(|b| b.is_ascii_digit());
        let index = key
            .parse::<usize>()
            .ok()
            .or(all_digits.then_some(usize::MAX));
        if let Some(i) = index {
            indexed.push((i, key, value));
        }
    }
    indexed.sort_by_key(|(i, _, _)| *i);
    for (at, (_, key, _)) in indexed.iter().enumerate() {
        if *key != at.to_string() {
            return Err(EditError::Parse(format!(
                "journal keys are not contiguous from 0: expected {at}, found {key}"
            )));
        }
    }

    let mut steps = Vec::new();
    let mut at = 0;
    while at < indexed.len() {
        let value = indexed[at].2;
        let line = value.trim();
        if !line.starts_with('@') {
            steps.push(JournalEntry::single(parse_applied(value)?));
            at += 1;
            continue;
        }
        let count = parse_group_count(line)?;
        if version != JOURNAL_VERSION {
            return Err(EditError::Parse(format!(
                "{line} needs {JOURNAL_VERSION_KEY}={JOURNAL_VERSION}"
            )));
        }
        let lines = &indexed[at + 1..];
        if lines.len() < count {
            return Err(EditError::Parse(format!(
                "{line} has only {} following entries",
                lines.len()
            )));
        }
        let mut members: Vec<Applied> = Vec::with_capacity(count);
        for (_, _, member) in &lines[..count] {
            // A nested header fails here too: it is no plain entry.
            let applied = parse_applied(member)?;
            if members.iter().any(|m| m.op.kind() == applied.op.kind()) {
                return Err(EditError::Parse(format!(
                    "{line} repeats the kind {}",
                    applied.op.kind().key()
                )));
            }
            members.push(applied);
        }
        steps.push(JournalEntry::from_members(members));
        at += 1 + count;
    }
    Ok(steps)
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
/// An undo or redo section that cannot be read refuses the history and not the
/// record: the ops are returned, both lists are empty and
/// [`EditStack::history_refusal`] names the section and the error.
///
/// This is the v1 byte path's loader. It checks the version keys first: a v2
/// record is refused with [`EditError::WrongRenderVersion`], and an unknown or
/// inconsistent version is refused too. A sidecar with no version keys is v1
/// and reads exactly as it always has. Use [`read_record`] to load either.
pub fn read_stack(ini: &LosslessIni, filename: &str) -> Result<EditStack> {
    match read_version(ini, filename)? {
        RenderVersion::V1 => read_edit_stack(ini, filename, LegacyText::Native),
        RenderVersion::V2 => Err(EditError::WrongRenderVersion {
            expected: RenderVersion::V1.as_u32(),
            found: RenderVersion::V2.as_u32(),
        }),
        RenderVersion::V3 => Err(EditError::WrongRenderVersion {
            expected: RenderVersion::V1.as_u32(),
            found: RenderVersion::V3.as_u32(),
        }),
        RenderVersion::V4 => {
            Ok(read_edit_stack(ini, filename, LegacyText::Picasa)?.with_parity(true))
        }
        RenderVersion::V5 => Err(EditError::WrongRenderVersion {
            expected: RenderVersion::V1.as_u32(),
            found: RenderVersion::V5.as_u32(),
        }),
    }
}

/// Read the record for `filename` as whichever render version it was saved
/// under. The version comes only from the stored keys: both absent or `1`/`1`
/// is [`StackRecord::V1`], `2`/`2` is [`StackRecord::V2`], `3`/`3` is
/// [`StackRecord::V3`], anything else is an error. A v2 or v3 record is read from
/// the same op keys, export metadata, undo journal and redo section as v1, and
/// never seeds the legacy app's text record.
///
/// A v3 record cannot render a non-identity Retouch. In the edit section that
/// refuses the record with [`EditError::NotInRenderVersion`]. In an undo or redo
/// entry it refuses the history only, as any unreadable entry does: see
/// [`read_stack`].
pub fn read_record(ini: &LosslessIni, filename: &str) -> Result<StackRecord> {
    match read_version(ini, filename)? {
        RenderVersion::V1 => Ok(StackRecord::V1(read_edit_stack(
            ini,
            filename,
            LegacyText::Native,
        )?)),
        RenderVersion::V2 => {
            let mut stack =
                FloatStack::from_inner(read_edit_stack(ini, filename, LegacyText::None)?);
            stack.set_raw_develop(read_raw_recipe(ini, filename)?);
            Ok(StackRecord::V2(stack))
        }
        RenderVersion::V4 => Ok(StackRecord::V1(
            read_edit_stack(ini, filename, LegacyText::Picasa)?.with_parity(true),
        )),
        version @ (RenderVersion::V3 | RenderVersion::V5) => {
            let mut edits = read_edit_stack(ini, filename, LegacyText::None)?;
            edits.ops().iter().try_for_each(refuse_retouch_in_v3)?;
            refuse_retouch_in_v3_history(ini, filename, &mut edits);
            let mut stack = FloatStack::from_inner(edits);
            stack.set_raw_develop(read_raw_recipe(ini, filename)?);
            Ok(StackRecord::V3(
                FinalCropStack::from_inner(stack).with_version(version),
            ))
        }
    }
}

/// [`read_record`] over the bytes of a whole `.fotella.ini` sidecar, for
/// callers that hold a captured copy and cannot name `LosslessIni`. Empty
/// bytes are an empty sidecar, which reads as the identity record of the
/// current version.
pub fn read_record_bytes(sidecar: &[u8], filename: &str) -> Result<StackRecord> {
    let ini = LosslessIni::parse_bytes(Some(sidecar))
        .map_err(|e| EditError::Parse(format!("sidecar: {e}")))?;
    read_record(&ini, filename)
}

/// The bytes of a sidecar holding only `record` for `filename`, written by
/// [`write_record`]. The inverse of [`read_record_bytes`].
pub fn record_sidecar_bytes(filename: &str, record: &StackRecord) -> Vec<u8> {
    let mut ini = LosslessIni::parse("");
    write_record(&mut ini, filename, record);
    ini.to_string_lossless().into_bytes()
}

/// Refuse the history of a v3 record when any member of any step, `op` or
/// `previous`, is a non-identity Retouch: undo or redo would install it in a
/// record that cannot render it.
fn refuse_retouch_in_v3_history(ini: &LosslessIni, filename: &str, edits: &mut EditStack) {
    let check = |steps: &[JournalEntry]| -> Result<()> {
        for member in steps.iter().flat_map(JournalEntry::applied) {
            refuse_retouch_in_v3(&member.op)?;
            if let Some(previous) = &member.previous {
                refuse_retouch_in_v3(previous)?;
            }
        }
        Ok(())
    };
    let refusal = check(edits.journal())
        .map_err(|e| history_refusal_text(ini, &undo_section(filename), &e))
        .and_then(|()| {
            check(edits.redo_stack())
                .map_err(|e| history_refusal_text(ini, &redo_section(filename), &e))
        });
    if let Err(reason) = refusal {
        edits.refuse_history(reason);
    }
}

/// The text of a history refusal: the section actually read, either spelling, and
/// the error.
fn history_refusal_text(ini: &LosslessIni, name: &str, error: &EditError) -> String {
    match section_or_legacy(ini, name) {
        Some(section) => format!("[{}]: {error}", section.name()),
        None => format!("[{name}]: {error}"),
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
/// Both absent is v1 (every sidecar written before the gate). `1`/`1` is v1,
/// `2`/`2` is v2, `3`/`3` is v3 and `4`/`4` is v4. A value that is not exactly `1` to `5`
/// once trimmed is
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
        "4" => Ok(4u32),
        "5" => Ok(5u32),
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
        (Some(4), Some(4)) => Ok(RenderVersion::V4),
        (Some(5), Some(5)) => Ok(RenderVersion::V5),
        _ => Err(EditError::VersionMismatch {
            schema: schema.unwrap_or_else(|| "absent".to_string()),
            render: render.unwrap_or_else(|| "absent".to_string()),
        }),
    }
}

/// Whether and how the one-way legacy `text=` courtesy read runs. `Native` is
/// the v1 reading (Fotella's own geometry, as it always was); `Picasa` is the
/// v4 reading, which keeps Picasa's geometry (see [`TextBox::is_picasa_basis`]).
#[derive(Clone, Copy, PartialEq, Eq)]
enum LegacyText {
    None,
    Native,
    Picasa,
}

/// The shared body of [`read_stack`] and [`read_record`]. `seed_legacy_text`
/// allows the one-way the legacy app text courtesy read.
fn read_edit_stack(
    ini: &LosslessIni,
    filename: &str,
    seed_legacy_text: LegacyText,
) -> Result<EditStack> {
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
    if seed_legacy_text != LegacyText::None {
        if let Some(text) = legacy_text(ini, filename, seed_legacy_text) {
            ops.push(Op::Text(text));
        }
    }
    let mut stack = EditStack::from_ops(ops)?;
    stack.set_export_metadata(export_metadata);

    // Restore the undo journal and the redo stack, so both survive a restart.
    // One refusal refuses both, so neither ever runs on half a history.
    let undo = undo_section(filename);
    let redo = redo_section(filename);
    let history = read_indexed_section(ini, &undo)
        .map_err(|e| history_refusal_text(ini, &undo, &e))
        .and_then(|journal| {
            read_indexed_section(ini, &redo)
                .map(|redo_steps| (journal, redo_steps))
                .map_err(|e| history_refusal_text(ini, &redo, &e))
        });
    match history {
        Ok((journal, redo_steps)) => {
            stack.set_journal(journal);
            stack.set_redo(redo_steps);
        }
        Err(reason) => stack.refuse_history(reason),
    }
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
/// writes, updates or removes the legacy app key. `textactive=0` means the legacy app had
/// the text switched off, so nothing is seeded.
fn legacy_text(ini: &LosslessIni, filename: &str, mode: LegacyText) -> Option<TextBox> {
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
    let record = legacy_section.get("text")?;
    if mode == LegacyText::Picasa {
        TextBox::from_legacy_record(record)
    } else {
        TextBox::from_legacy_record_native(record)
    }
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

/// Read and reconstruct an index-keyed section into steps, oldest first. Shared
/// by the undo journal and the redo stack, which serialise identically.
fn read_indexed_section(ini: &LosslessIni, section_name: &str) -> Result<Vec<JournalEntry>> {
    match section_or_legacy(ini, section_name) {
        Some(section) => parse_entries(section.entries()),
        None => Ok(Vec::new()),
    }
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
///
/// A stack whose history was refused writes its edit section and leaves the undo
/// and redo sections byte-untouched, a pre-rename spelling included. Written the
/// ordinary way its empty lists would erase the history it could not read.
pub fn write_stack(ini: &mut LosslessIni, filename: &str, stack: &EditStack) {
    write_parts(
        ini,
        filename,
        &stack.ops(),
        stack.export_metadata(),
        history_of(stack.history_refusal(), stack.journal(), stack.redo_stack()),
    );
}

/// The history a write should store, or `None` when the stored one was refused
/// and must stay as it is.
fn history_of<'a>(
    refusal: Option<&str>,
    journal: &'a [JournalEntry],
    redo: &'a [JournalEntry],
) -> Option<(&'a [JournalEntry], &'a [JournalEntry])> {
    match refusal {
        Some(_) => None,
        None => Some((journal, redo)),
    }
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
        StackRecord::V1(stack) if stack.parity() => {
            // Version keys first, as for v2, so the section survives an empty
            // stack and the photo stays identifiable as v4.
            ini.set(&section_name, SCHEMA_VERSION_KEY, "4");
            ini.set(&section_name, RENDER_VERSION_KEY, "4");
            write_stack(ini, filename, stack);
            for name in RawDevelopRecipe::FIELD_NAMES {
                ini.remove(&section_name, &format!("{RAW_RECIPE_KEY_PREFIX}{name}"));
            }
        }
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
                history_of(stack.history_refusal(), stack.journal(), stack.redo_stack()),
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
            let number = stack.render_version().as_u32().to_string();
            ini.set(&section_name, SCHEMA_VERSION_KEY, &number);
            ini.set(&section_name, RENDER_VERSION_KEY, &number);
            write_parts(
                ini,
                filename,
                &stack.ops(),
                stack.export_metadata(),
                history_of(stack.history_refusal(), stack.journal(), stack.redo_stack()),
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
    history: Option<(&[JournalEntry], &[JournalEntry])>,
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

    retire_legacy_section(ini, &format!("{LEGACY_EDIT_SECTION_PREFIX}{filename}"));
    if let Some((journal, redo)) = history {
        write_journal(ini, filename, journal);
        write_redo(ini, filename, redo);
    }

    // Do not leave an empty fotella header behind when its last key is gone
    // (for example an undo back to no edits, or an exhausted redo stack). This
    // removes only a fotella section whose body is now empty; a section that
    // still holds keys, and every legacy app section, is left untouched.
    ini.remove_section_if_empty(&section_name);
    if history.is_some() {
        ini.remove_section_if_empty(&undo_section(filename));
        ini.remove_section_if_empty(&redo_section(filename));
    }
}

/// Persist the stack's undo journal to the `fotella.undo:<file>` section.
fn write_journal(ini: &mut LosslessIni, filename: &str, journal: &[JournalEntry]) {
    write_indexed_section(ini, &undo_section(filename), journal);
    retire_legacy_section(ini, &format!("{LEGACY_UNDO_SECTION_PREFIX}{filename}"));
}

/// Persist the stack's redo stack to the `fotella.redo:<file>` section, so
/// redo survives a restart exactly as the undo journal does.
fn write_redo(ini: &mut LosslessIni, filename: &str, redo: &[JournalEntry]) {
    write_indexed_section(ini, &redo_section(filename), redo);
    retire_legacy_section(ini, &format!("{LEGACY_REDO_SECTION_PREFIX}{filename}"));
}

/// Persist a list of steps to `section_name`, one numbered key per line, with the
/// `journal_version` marker exactly while a group is present. Any stale entries
/// left over from a longer prior list (for example after an undo or redo shortened
/// it) are removed, so the section reflects exactly the current state. When the
/// list is empty the section is emptied of its numbered keys entirely, so an
/// exhausted history leaves no residue behind. Shared by the undo journal and the
/// redo stack.
fn write_indexed_section(ini: &mut LosslessIni, section_name: &str, entries: &[JournalEntry]) {
    // The marker first, so a fresh section lists it at the top. For a record with
    // no group this removes nothing, so its bytes do not change.
    if entries.iter().any(|entry| entry.applied().len() > 1) {
        ini.set(
            section_name,
            JOURNAL_VERSION_KEY,
            &JOURNAL_VERSION.to_string(),
        );
    } else {
        ini.remove(section_name, JOURNAL_VERSION_KEY);
    }

    // Write the current lines under their chronological index.
    let lines: Vec<String> = entries.iter().flat_map(serialize_entry).collect();
    for (i, line) in lines.iter().enumerate() {
        ini.set(section_name, &i.to_string(), line);
    }

    // Remove any higher-numbered entries a previous, longer list left behind.
    // Scan the existing section for numbered keys past the current length.
    let mut stale: Vec<String> = Vec::new();
    if let Some(section) = ini.section(section_name) {
        for (key, _) in section.entries() {
            if let Ok(i) = key.trim().parse::<usize>() {
                if i >= lines.len() {
                    stale.push(key.trim().to_string());
                }
            }
        }
    }
    for key in stale {
        ini.remove(section_name, &key);
    }
}

/// What [`read_metadata`] reports for one photo: the Fotella-authored values and,
/// per seedable key, where each value came from.
#[derive(Clone, Debug, PartialEq)]
pub struct MetadataRead {
    /// Every Fotella-authored field; `None` means Fotella never authored it.
    pub metadata: DurableMetadata,
    /// One entry per `SEEDABLE_KEYS` key, in that order.
    pub provenance: Vec<(&'static str, Provenance)>,
}

/// Map a seedable key to the legacy app's key for the same field.
fn legacy_key(key: &str) -> Option<&'static str> {
    match key {
        KEY_STAR => Some(LEGACY_KEY_STAR),
        KEY_CAPTION => Some(LEGACY_KEY_CAPTION),
        KEY_KEYWORDS => Some(LEGACY_KEY_KEYWORDS),
        KEY_HIDDEN => Some(LEGACY_KEY_HIDDEN),
        KEY_ALBUMS => Some(LEGACY_KEY_ALBUMS),
        _ => None,
    }
}

fn raw_of<'a>(section: &'a Option<fotella_catalog::Section<'_>>, key: &str) -> Option<&'a str> {
    section.as_ref().and_then(|s| s.get(key))
}

/// Read the durable metadata for `filename`, plus the provenance of each
/// seedable field.
///
/// Values decode through the `fotella_catalog::authority` codec. A present key
/// whose value does not decode (a bool that is neither `yes` nor `no`, a bad
/// GPS pair) is [`EditError::Parse`], not a silent drop. Provenance comes from
/// [`classify`] over the Fotella value, the `<key>.seed` record and the value
/// now in `legacy`'s `[<filename>]` section, which is only read.
///
/// Unparseable means refuse (inventory row B2, vault
/// `Areas/Work/Projects/Fotella/Prep/2026-11-01-Source-Readings-Artcraft-and-Face-Models.md:83`,
/// ruled at `:102`): callers obtain the document through
/// `LosslessIni::parse_bytes`, which errors on non-UTF-8, and nothing here
/// writes a `.bak`.
pub fn read_metadata(
    ini: &LosslessIni,
    legacy: Option<&LosslessIni>,
    filename: &str,
) -> Result<MetadataRead> {
    let section = ini.section(&meta_section(filename));
    let bad = |v: &str| EditError::Parse(v.to_string());
    let mut metadata = DurableMetadata::default();
    if let Some(v) = raw_of(&section, KEY_STAR) {
        metadata.star = Some(decode_bool(v).ok_or_else(|| bad(v))?);
    }
    if let Some(v) = raw_of(&section, KEY_CAPTION) {
        metadata.caption = Some(decode_text(v));
    }
    if let Some(v) = raw_of(&section, KEY_KEYWORDS) {
        metadata.keywords = Some(decode_list(v));
    }
    if let Some(v) = raw_of(&section, KEY_HIDDEN) {
        metadata.hidden = Some(decode_bool(v).ok_or_else(|| bad(v))?);
    }
    if let Some(v) = raw_of(&section, KEY_ALBUMS) {
        metadata.albums = Some(decode_list(v));
    }
    if let Some(v) = raw_of(&section, KEY_CAPTURE_DATE) {
        // Contract section 2: empty reads absent, a non-empty value is
        // repaired to canonical in memory, a rejected value is a parse error.
        if !v.trim().is_empty() {
            metadata.capture_date = Some(normalise_capture_date(v).ok_or_else(|| bad(v))?);
        }
    }
    if let Some(v) = raw_of(&section, KEY_GPS) {
        metadata.gps = Some(decode_gps(v).ok_or_else(|| bad(v))?);
    }

    let legacy_section = legacy.and_then(|l| l.section(filename));
    let mut provenance = Vec::with_capacity(SEEDABLE_KEYS.len());
    for key in SEEDABLE_KEYS {
        let seed_key = format!("{key}{SEED_SUFFIX}");
        let legacy_raw = legacy_key(key).and_then(|lk| raw_of(&legacy_section, lk));
        provenance.push((
            key,
            classify(
                key,
                raw_of(&section, key),
                raw_of(&section, &seed_key),
                legacy_raw,
            ),
        ));
    }
    Ok(MetadataRead {
        metadata,
        provenance,
    })
}

/// Seed empty Fotella fields from the legacy app's values, once (package
/// `Areas/Work/Projects/Fotella/Prep/2026-10-31-Phase-2-Work-Package.md:45`).
///
/// For each seedable key: if the Fotella key is absent, no `<key>.seed` exists
/// and the legacy `[<filename>]` section has the key, write the Fotella key
/// (via `seed_as_fotella`) and `<key>.seed=<raw legacy value>`. A present
/// `.seed` means "seeded once, never again", so deleting a seeded value in
/// Fotella does not bring it back. Capture date and GPS are never seeded.
/// `legacy` is `&LosslessIni`, never `&mut`, so the type system proves Fotella
/// never writes it. Returns the keys seeded.
pub fn seed_metadata_from_legacy(
    ini: &mut LosslessIni,
    legacy: &LosslessIni,
    filename: &str,
) -> Vec<&'static str> {
    let meta_name = meta_section(filename);
    let Some(legacy_section) = legacy.section(filename) else {
        return Vec::new();
    };
    let mut plan: Vec<(&'static str, String)> = Vec::new();
    {
        let ours = ini.section(&meta_name);
        for key in SEEDABLE_KEYS {
            let seed_key = format!("{key}{SEED_SUFFIX}");
            if raw_of(&ours, key).is_some() || raw_of(&ours, &seed_key).is_some() {
                continue;
            }
            let Some(raw) = legacy_key(key).and_then(|lk| legacy_section.get(lk)) else {
                continue;
            };
            plan.push((key, raw.to_string()));
        }
    }
    let mut seeded = Vec::with_capacity(plan.len());
    for (key, raw) in plan {
        ini.set(&meta_name, key, &seed_as_fotella(key, &raw));
        ini.set(&meta_name, &format!("{key}{SEED_SUFFIX}"), &raw);
        seeded.push(key);
    }
    seeded
}

/// Write every `Some` field of `meta` into `[fotella.meta:<filename>]`.
///
/// A `None` field leaves its key as found, and `.seed` keys are never written
/// here. Every write is a [`LosslessIni::set`], so an unchanged
/// parse-then-write is byte-exact and every key outside `OWNED_META_KEYS`
/// (and their `.seed` siblings), and every other section, rides through. This
/// follows the merge principle of inventory row B1 (vault
/// `Areas/Work/Projects/Fotella/Prep/2026-11-01-Source-Readings-Artcraft-and-Face-Models.md:82`;
/// lightcraft `crates/meta/src/xmp_merge.rs:1-19`, `merge_xmp` at `:209`) and
/// the explicit owned-key table of row B3 (`:84`; lightcraft
/// `crates/engine/src/sidecar.rs:424`, `:448`); both are behaviour references
/// only, no code is taken from either.
///
/// The capture date is validated first, before any key is set: a value that
/// does not normalise is [`EditError::Parse`] and the document is untouched.
/// A valid one is stored in the canonical `YYYY-MM-DDTHH:MM:SS` form (contract
/// `docs/2026-11-03-phase-2-seam-and-timestamp-contract.md` section 2).
pub fn write_metadata(ini: &mut LosslessIni, filename: &str, meta: &DurableMetadata) -> Result<()> {
    let date = match &meta.capture_date {
        Some(raw) => {
            Some(normalise_capture_date(raw).ok_or_else(|| EditError::Parse(raw.to_string()))?)
        }
        None => None,
    };
    let name = meta_section(filename);
    if let Some(star) = meta.star {
        ini.set(&name, KEY_STAR, encode_bool(star));
    }
    if let Some(caption) = &meta.caption {
        ini.set(&name, KEY_CAPTION, &encode_text(caption));
    }
    if let Some(keywords) = &meta.keywords {
        ini.set(&name, KEY_KEYWORDS, &encode_list(keywords));
    }
    if let Some(hidden) = meta.hidden {
        ini.set(&name, KEY_HIDDEN, encode_bool(hidden));
    }
    if let Some(albums) = &meta.albums {
        ini.set(&name, KEY_ALBUMS, &encode_list(albums));
    }
    if let Some(date) = &date {
        ini.set(&name, KEY_CAPTURE_DATE, date);
    }
    if let Some(gps) = meta.gps {
        ini.set(&name, KEY_GPS, &encode_gps(gps));
    }
    Ok(())
}

/// Remove the named owned keys from `[fotella.meta:<filename>]`.
///
/// Only keys in `OWNED_META_KEYS` are touched; a key outside that set, and any
/// `.seed` key, is ignored. Every `<key>.seed` sibling stays, so a seeded value
/// never comes back. Returns the keys actually removed; when none were present
/// the document is unchanged. Contract section 3: clear removes the key, it
/// does not write an empty value.
pub fn clear_metadata(ini: &mut LosslessIni, filename: &str, keys: &[&str]) -> Vec<&'static str> {
    let name = meta_section(filename);
    let mut removed = Vec::new();
    for key in keys {
        let Some(owned) = OWNED_META_KEYS.iter().find(|k| **k == *key) else {
            continue;
        };
        if !removed.contains(owned) && ini.remove(&name, owned) {
            removed.push(*owned);
        }
    }
    removed
}

/// Section kinds a move carries: the current prefix and, where one exists, the
/// pre-rename spelling.
const MOVED_KINDS: [(&str, Option<&str>); 4] = [
    (EDIT_SECTION_PREFIX, Some(LEGACY_EDIT_SECTION_PREFIX)),
    (UNDO_SECTION_PREFIX, Some(LEGACY_UNDO_SECTION_PREFIX)),
    (REDO_SECTION_PREFIX, Some(LEGACY_REDO_SECTION_PREFIX)),
    (META_SECTION_PREFIX, None),
];

type Carried = Vec<(&'static str, Vec<(String, String)>)>;

/// Copy out every record section for `from`, current spelling preferred.
fn collect_records(ini: &LosslessIni, from: &str) -> Carried {
    let mut out: Carried = Vec::new();
    for (current, legacy) in MOVED_KINDS {
        let section = ini
            .section(&format!("{current}{from}"))
            .or_else(|| legacy.and_then(|l| ini.section(&format!("{l}{from}"))));
        if let Some(section) = section {
            let entries = section
                .entries()
                .iter()
                .map(|(k, v)| (k.trim().to_string(), (*v).to_string()))
                .collect();
            out.push((current, entries));
        }
    }
    out
}

/// Refuse if any record section for `to` (either spelling) already exists.
fn ensure_destination_free(ini: &LosslessIni, to: &str) -> Result<()> {
    for (current, legacy) in MOVED_KINDS {
        for prefix in std::iter::once(current).chain(legacy) {
            let name = format!("{prefix}{to}");
            if ini.section(&name).is_some() {
                return Err(EditError::RecordsExist { section: name });
            }
        }
    }
    Ok(())
}

fn write_carried(ini: &mut LosslessIni, to: &str, carried: Carried) {
    for (prefix, entries) in carried {
        let name = format!("{prefix}{to}");
        for (key, value) in entries {
            ini.set(&name, &key, &value);
        }
    }
}

/// Remove every record section for `from`, both spellings.
fn remove_records(ini: &mut LosslessIni, from: &str) {
    for (current, legacy) in MOVED_KINDS {
        for prefix in std::iter::once(current).chain(legacy) {
            let name = format!("{prefix}{from}");
            let keys: Vec<String> = match ini.section(&name) {
                Some(s) => s
                    .entries()
                    .iter()
                    .map(|(k, _)| k.trim().to_string())
                    .collect(),
                None => continue,
            };
            for key in keys {
                while ini.remove(&name, &key) {}
            }
            ini.remove_section_if_empty(&name);
        }
    }
}

/// Carry every `fotella.{edit,undo,redo,meta}:<from>` section of `src` (and the
/// `grainfold.{edit,undo,redo}:<from>` spellings, written under the current
/// prefix) into `dst` as `<to>`, keys and values in original order, then remove
/// them from `src`.
///
/// If any record section for `to` already exists in `dst`, nothing is changed
/// and [`EditError::RecordsExist`] is returned: records are never merged.
pub fn move_records(
    src: &mut LosslessIni,
    dst: &mut LosslessIni,
    from: &str,
    to: &str,
) -> Result<()> {
    ensure_destination_free(dst, to)?;
    let carried = collect_records(src, from);
    write_carried(dst, to, carried);
    remove_records(src, from);
    Ok(())
}

/// Carry the `fotella.edit:<from>` and `fotella.meta:<from>` sections of `src`
/// (and the `grainfold.edit:<from>` spelling, written under the current prefix)
/// into `dst` as `<to>`, keys and values in original order. `src` is left
/// unchanged. Undo and redo history is not copied: a copy starts a new history.
///
/// If any record section for `to` (any kind `move_records` carries, either
/// spelling) already exists in `dst`, nothing is changed and
/// [`EditError::RecordsExist`] is returned.
pub fn copy_records(src: &LosslessIni, dst: &mut LosslessIni, from: &str, to: &str) -> Result<()> {
    ensure_destination_free(dst, to)?;
    let mut carried = collect_records(src, from);
    carried.retain(|(prefix, _)| *prefix == EDIT_SECTION_PREFIX || *prefix == META_SECTION_PREFIX);
    write_carried(dst, to, carried);
    Ok(())
}

/// [`move_records`] within one document (a rename inside a folder). A move onto
/// the same name is a no-op.
pub fn move_records_within(ini: &mut LosslessIni, from: &str, to: &str) -> Result<()> {
    if from == to {
        return Ok(());
    }
    ensure_destination_free(ini, to)?;
    let carried = collect_records(ini, from);
    write_carried(ini, to, carried);
    remove_records(ini, from);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::version::{FloatStack, StackRecord};

    /// A build from before the group grammar fails on the header exactly as
    /// this plain-line parser does, naming the raw value.
    #[test]
    fn the_plain_line_parser_refuses_a_group_header() {
        assert_eq!(
            parse_applied("@group:2").unwrap_err(),
            EditError::Parse("@group:2".to_string())
        );
    }

    // ---- durable metadata ----

    const F: &str = "a.jpg";

    fn full_meta() -> DurableMetadata {
        DurableMetadata {
            star: Some(false),
            caption: Some("line1\nline2 \\ back, comma".to_string()),
            keywords: Some(vec![
                "a,b".to_string(),
                "c\\d".to_string(),
                "plain".to_string(),
            ]),
            hidden: Some(true),
            albums: Some(vec!["Trip, 2020".to_string(), "x".to_string()]),
            capture_date: Some("2020-01-02T03:04:05".to_string()),
            gps: Some((51.5, -0.25)),
        }
    }

    #[test]
    fn metadata_round_trips_every_field() {
        let mut ini = LosslessIni::parse("");
        write_metadata(&mut ini, F, &full_meta()).unwrap();
        let text = ini.to_string_lossless();
        let back = read_metadata(&LosslessIni::parse(&text), None, F).unwrap();
        assert_eq!(back.metadata, full_meta());
    }

    #[test]
    fn writing_only_star_adds_only_that_line() {
        let input = "; c\n[fotella.meta:a.jpg]\ncaption=Hi\nmystery=1\n\n[other]\nx=1\n";
        let mut ini = LosslessIni::parse(input);
        let meta = DurableMetadata {
            star: Some(true),
            ..DurableMetadata::default()
        };
        write_metadata(&mut ini, F, &meta).unwrap();
        let expected =
            "; c\n[fotella.meta:a.jpg]\ncaption=Hi\nmystery=1\nstar=yes\n\n[other]\nx=1\n";
        assert_eq!(ini.to_string_lossless(), expected);
    }

    #[test]
    fn parse_then_write_with_unknown_meta_keys_is_byte_exact() {
        let input = "; hi\n[fotella.meta:a.jpg]\nstar=yes\nmystery=1\ncaption=Hi\nstar.seed=yes\n\n[other]\nx=1\n";
        let mut ini = LosslessIni::parse(input);
        let read = read_metadata(&ini, None, F).unwrap();
        write_metadata(&mut ini, F, &read.metadata).unwrap();
        assert_eq!(ini.to_string_lossless(), input);
    }

    #[test]
    fn read_repairs_an_exif_form_capture_date() {
        let ini = LosslessIni::parse("[fotella.meta:a.jpg]\ncapture_date=2019:05:05 10:00:00\n");
        let read = read_metadata(&ini, None, F).unwrap();
        assert_eq!(
            read.metadata.capture_date.as_deref(),
            Some("2019-05-05T10:00:00")
        );
        // Repaired in memory only: the bytes are not rewritten.
        assert!(ini.to_string_lossless().contains("2019:05:05 10:00:00"));
    }

    #[test]
    fn read_refuses_an_unparseable_capture_date() {
        let ini = LosslessIni::parse("[fotella.meta:a.jpg]\ncapture_date=not a date\n");
        assert!(matches!(
            read_metadata(&ini, None, F),
            Err(EditError::Parse(v)) if v == "not a date"
        ));
    }

    #[test]
    fn read_treats_an_empty_capture_date_as_absent() {
        for text in [
            "[fotella.meta:a.jpg]\ncapture_date=\n",
            "[fotella.meta:a.jpg]\ncapture_date=   \n",
        ] {
            let read = read_metadata(&LosslessIni::parse(text), None, F).unwrap();
            assert_eq!(read.metadata.capture_date, None);
        }
    }

    #[test]
    fn write_refuses_a_bad_capture_date_with_no_change() {
        let input = "[fotella.meta:a.jpg]\ncaption=Hi\n\n[other]\nx=1\n";
        let mut ini = LosslessIni::parse(input);
        let before = ini.to_string_lossless();
        let meta = DurableMetadata {
            star: Some(true),
            capture_date: Some("2023-02-29".to_string()),
            ..DurableMetadata::default()
        };
        assert!(matches!(
            write_metadata(&mut ini, F, &meta),
            Err(EditError::Parse(v)) if v == "2023-02-29"
        ));
        assert_eq!(ini.to_string_lossless(), before);
        assert_eq!(before, input);
    }

    #[test]
    fn write_stores_the_canonical_capture_date() {
        let mut ini = LosslessIni::parse("[fotella.meta:a.jpg]\nstar=yes\n");
        let meta = DurableMetadata {
            capture_date: Some("2019:05:05 10:00:00".to_string()),
            ..DurableMetadata::default()
        };
        write_metadata(&mut ini, F, &meta).unwrap();
        assert_eq!(
            ini.to_string_lossless(),
            "[fotella.meta:a.jpg]\nstar=yes\ncapture_date=2019-05-05T10:00:00\n"
        );
    }

    #[test]
    fn clear_removes_only_the_named_key_and_keeps_the_seed_sibling() {
        let input = "; hi\n[fotella.meta:a.jpg]\nstar=yes\ncapture_date=2019-05-05T10:00:00\nmystery=1\nstar.seed=yes\n\n[other]\nx=1\n";
        let mut ini = LosslessIni::parse(input);
        let removed = clear_metadata(&mut ini, F, &[KEY_CAPTURE_DATE]);
        assert_eq!(removed, vec![KEY_CAPTURE_DATE]);
        assert_eq!(
            ini.to_string_lossless(),
            "; hi\n[fotella.meta:a.jpg]\nstar=yes\nmystery=1\nstar.seed=yes\n\n[other]\nx=1\n"
        );
        // Clearing a seeded key leaves its .seed sibling in place.
        let removed = clear_metadata(&mut ini, F, &[KEY_STAR]);
        assert_eq!(removed, vec![KEY_STAR]);
        assert_eq!(
            ini.to_string_lossless(),
            "; hi\n[fotella.meta:a.jpg]\nmystery=1\nstar.seed=yes\n\n[other]\nx=1\n"
        );
    }

    #[test]
    fn clearing_an_absent_key_changes_nothing() {
        let input = "[fotella.meta:a.jpg]\nstar=yes\n\n[other]\nx=1\n";
        let mut ini = LosslessIni::parse(input);
        assert!(clear_metadata(&mut ini, F, &[KEY_CAPTION, KEY_CAPTURE_DATE]).is_empty());
        assert_eq!(ini.to_string_lossless(), input);
        let mut empty = LosslessIni::parse("");
        assert!(clear_metadata(&mut empty, F, &[KEY_STAR]).is_empty());
        assert_eq!(empty.to_string_lossless(), "");
    }

    #[test]
    fn clearing_a_non_owned_or_seed_key_is_ignored() {
        let input = "[fotella.meta:a.jpg]\nstar=yes\nmystery=1\nstar.seed=yes\n";
        let mut ini = LosslessIni::parse(input);
        assert!(clear_metadata(&mut ini, F, &["mystery", "star.seed"]).is_empty());
        assert_eq!(ini.to_string_lossless(), input);
    }

    const LEGACY: &str = "[a.jpg]\nstar=yes\ncaption=Hi\nkeywords=x, y\nhidden=yes\nalbums=A,B\n";

    #[test]
    fn seed_fills_empty_fields_once_and_never_touches_legacy() {
        let legacy = LosslessIni::parse(LEGACY);
        let before = legacy.to_string_lossless();
        let mut ini = LosslessIni::parse("");
        let seeded = seed_metadata_from_legacy(&mut ini, &legacy, F);
        assert_eq!(seeded, SEEDABLE_KEYS.to_vec());
        assert_eq!(legacy.to_string_lossless(), before);

        let read = read_metadata(&ini, Some(&legacy), F).unwrap();
        assert_eq!(read.metadata.star, Some(true));
        assert_eq!(read.metadata.caption.as_deref(), Some("Hi"));
        assert_eq!(
            read.metadata.keywords,
            Some(vec!["x".to_string(), "y".to_string()])
        );
        assert_eq!(read.metadata.hidden, Some(true));
        assert_eq!(
            read.metadata.albums,
            Some(vec!["A".to_string(), "B".to_string()])
        );
        let text = ini.to_string_lossless();
        assert!(text.contains("star.seed=yes"));

        assert!(seed_metadata_from_legacy(&mut ini, &legacy, F).is_empty());
        assert_eq!(ini.to_string_lossless(), text);

        // A seeded value deleted in Fotella is not seeded back.
        ini.remove(&meta_section(F), KEY_STAR);
        assert!(!seed_metadata_from_legacy(&mut ini, &legacy, F).contains(&KEY_STAR));
        assert_eq!(legacy.to_string_lossless(), before);
    }

    #[test]
    fn seed_never_overwrites_a_fotella_value() {
        let legacy = LosslessIni::parse(LEGACY);
        let mut ini = LosslessIni::parse("[fotella.meta:a.jpg]\nstar=no\n");
        let seeded = seed_metadata_from_legacy(&mut ini, &legacy, F);
        assert!(!seeded.contains(&KEY_STAR));
        let text = ini.to_string_lossless();
        assert!(text.contains("star=no") && !text.contains("star=yes"));
        assert!(!text.contains("star.seed"));
    }

    fn star_provenance(fotella: &str, legacy: &str) -> Provenance {
        let ini = LosslessIni::parse(fotella);
        let legacy = LosslessIni::parse(legacy);
        let read = read_metadata(&ini, Some(&legacy), F).unwrap();
        assert_eq!(read.provenance.len(), SEEDABLE_KEYS.len());
        assert_eq!(read.provenance[0].0, KEY_STAR);
        read.provenance[0].1
    }

    #[test]
    fn every_provenance_outcome_is_reachable() {
        let l_yes = "[a.jpg]\nstar=yes\n";
        let l_none = "[a.jpg]\ncaption=x\n";
        assert_eq!(star_provenance("", l_yes), Provenance::Unset);
        assert_eq!(
            star_provenance("[fotella.meta:a.jpg]\nstar=yes\n", l_yes),
            Provenance::Fotella
        );
        assert_eq!(
            star_provenance("[fotella.meta:a.jpg]\nstar=yes\nstar.seed=yes\n", l_yes),
            Provenance::Seeded
        );
        assert_eq!(
            star_provenance("[fotella.meta:a.jpg]\nstar=no\nstar.seed=yes\n", l_yes),
            Provenance::FotellaSinceSeed
        );
        assert_eq!(
            star_provenance("[fotella.meta:a.jpg]\nstar=yes\nstar.seed=yes\n", l_none),
            Provenance::LegacyChangedSinceSeed
        );
        assert_eq!(
            star_provenance("[fotella.meta:a.jpg]\nstar=no\nstar.seed=yes\n", l_none),
            Provenance::Conflict
        );
    }

    #[test]
    fn legacy_document_is_identical_before_and_after_every_call() {
        let legacy = LosslessIni::parse(LEGACY);
        let before = legacy.to_string_lossless();
        let mut ini = LosslessIni::parse("");
        let _ = read_metadata(&ini, Some(&legacy), F).unwrap();
        assert_eq!(legacy.to_string_lossless(), before);
        seed_metadata_from_legacy(&mut ini, &legacy, F);
        assert_eq!(legacy.to_string_lossless(), before);
        write_metadata(&mut ini, F, &full_meta()).unwrap();
        let _ = read_metadata(&ini, Some(&legacy), F).unwrap();
        assert_eq!(legacy.to_string_lossless(), before);
    }

    const RECORDS: &str = "[a.jpg]\nstar=yes\n[fotella.edit:a.jpg]\nexposure=0.5\nzed=1\n[fotella.undo:a.jpg]\n0=exposure:0.5:~\n[fotella.redo:a.jpg]\n0=exposure:1:~\n[fotella.meta:a.jpg]\nstar=yes\nmystery=1\nstar.seed=yes\n";

    fn entries(ini: &LosslessIni, name: &str) -> Vec<(String, String)> {
        ini.section(name)
            .map(|s| {
                s.entries()
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn no_records_for(ini: &LosslessIni, file: &str) -> bool {
        let suffix = format!(":{file}");
        !ini.section_names().iter().any(|n| n.ends_with(&suffix))
    }

    #[test]
    fn move_within_a_document_carries_all_four_kinds() {
        let mut ini = LosslessIni::parse(&format!("{RECORDS}[grainfold.edit:c.jpg]\nzoom=2\n"));
        move_records_within(&mut ini, "a.jpg", "b.jpg").unwrap();
        assert!(no_records_for(&ini, "a.jpg"));
        assert_eq!(
            entries(&ini, "fotella.edit:b.jpg"),
            vec![
                ("exposure".to_string(), "0.5".to_string()),
                ("zed".to_string(), "1".to_string())
            ]
        );
        assert_eq!(entries(&ini, "fotella.undo:b.jpg").len(), 1);
        assert_eq!(entries(&ini, "fotella.redo:b.jpg").len(), 1);
        assert_eq!(
            entries(&ini, "fotella.meta:b.jpg"),
            vec![
                ("star".to_string(), "yes".to_string()),
                ("mystery".to_string(), "1".to_string()),
                ("star.seed".to_string(), "yes".to_string())
            ]
        );
        assert_eq!(
            entries(&ini, "a.jpg"),
            vec![("star".to_string(), "yes".to_string())]
        );

        // The legacy spelling is written under the current prefix.
        move_records_within(&mut ini, "c.jpg", "d.jpg").unwrap();
        assert!(ini.section("grainfold.edit:c.jpg").is_none());
        assert_eq!(
            entries(&ini, "fotella.edit:d.jpg"),
            vec![("zoom".to_string(), "2".to_string())]
        );
    }

    #[test]
    fn move_across_documents_carries_all_four_kinds() {
        let mut src = LosslessIni::parse(RECORDS);
        let mut dst = LosslessIni::parse("[c.jpg]\nx=1\n");
        move_records(&mut src, &mut dst, "a.jpg", "b.jpg").unwrap();
        assert!(no_records_for(&src, "a.jpg"));
        assert!(src.section("a.jpg").is_some());
        for prefix in [
            "fotella.edit:",
            "fotella.undo:",
            "fotella.redo:",
            "fotella.meta:",
        ] {
            assert!(dst.section(&format!("{prefix}b.jpg")).is_some(), "{prefix}");
        }
        assert_eq!(entries(&dst, "fotella.meta:b.jpg").len(), 3);
        assert_eq!(
            entries(&dst, "c.jpg"),
            vec![("x".to_string(), "1".to_string())]
        );
    }

    #[test]
    fn move_refuses_when_a_destination_section_exists() {
        let dst_text = "[fotella.meta:b.jpg]\nstar=no\n";
        let mut src = LosslessIni::parse(RECORDS);
        let mut dst = LosslessIni::parse(dst_text);
        let err = move_records(&mut src, &mut dst, "a.jpg", "b.jpg").unwrap_err();
        assert!(matches!(err, EditError::RecordsExist { .. }));
        assert_eq!(src.to_string_lossless(), RECORDS);
        assert_eq!(dst.to_string_lossless(), dst_text);

        let both = format!("{RECORDS}[fotella.meta:b.jpg]\nstar=no\n");
        let mut ini = LosslessIni::parse(&both);
        assert!(matches!(
            move_records_within(&mut ini, "a.jpg", "b.jpg"),
            Err(EditError::RecordsExist { .. })
        ));
        assert_eq!(ini.to_string_lossless(), both);
    }

    #[test]
    fn copy_carries_edit_and_meta_in_order_and_leaves_src_alone() {
        let src_text = format!("{RECORDS}[grainfold.edit:c.jpg]\nzoom=2\n");
        let src = LosslessIni::parse(&src_text);
        let mut dst = LosslessIni::parse("[c.jpg]\nx=1\n");
        let before = src.to_string_lossless();
        copy_records(&src, &mut dst, "a.jpg", "b.jpg").unwrap();
        assert_eq!(src.to_string_lossless(), before);
        assert_eq!(
            entries(&dst, "fotella.edit:b.jpg"),
            vec![
                ("exposure".to_string(), "0.5".to_string()),
                ("zed".to_string(), "1".to_string())
            ]
        );
        assert_eq!(
            entries(&dst, "fotella.meta:b.jpg"),
            vec![
                ("star".to_string(), "yes".to_string()),
                ("mystery".to_string(), "1".to_string()),
                ("star.seed".to_string(), "yes".to_string())
            ]
        );
        assert!(dst.section("fotella.undo:b.jpg").is_none());
        assert!(dst.section("fotella.redo:b.jpg").is_none());
        assert_eq!(
            entries(&dst, "c.jpg"),
            vec![("x".to_string(), "1".to_string())]
        );

        // The legacy spelling is written under the current prefix.
        copy_records(&src, &mut dst, "c.jpg", "d.jpg").unwrap();
        assert_eq!(
            entries(&dst, "fotella.edit:d.jpg"),
            vec![("zoom".to_string(), "2".to_string())]
        );
        assert!(dst.section("grainfold.edit:d.jpg").is_none());
        assert_eq!(src.to_string_lossless(), before);
    }

    #[test]
    fn copy_refuses_when_any_destination_record_exists() {
        for dst_text in [
            "[fotella.meta:b.jpg]\nstar=no\n",
            "[fotella.undo:b.jpg]\nk=1\n",
            "[grainfold.edit:b.jpg]\nzoom=1\n",
        ] {
            let src = LosslessIni::parse(RECORDS);
            let mut dst = LosslessIni::parse(dst_text);
            let err = copy_records(&src, &mut dst, "a.jpg", "b.jpg").unwrap_err();
            assert!(matches!(err, EditError::RecordsExist { .. }), "{dst_text}");
            assert_eq!(dst.to_string_lossless(), dst_text);
            assert_eq!(src.to_string_lossless(), RECORDS);
        }
    }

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
