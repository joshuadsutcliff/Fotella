# Phase 4 contract: the edit journal and the V3 render rules

Status: frozen at Phase 4 increment 0 (P4-I0), 2026-11-04, read against main `a619b15`. Doc only: no code changes at this increment. Authority: Kiro's increment split and freeze list (`Areas/Work/Projects/Fotella/Prep/2026-11-04-Phase-4-Groundwork-Kiro.md`, sections 2, 3 and 5), the reconciliation (`Areas/Work/Projects/Fotella/Prep/2026-11-04-Phase-4-Reconciliation.md`) and the standing conditions (`Areas/Work/Projects/Fotella/Prep/2026-11-03-Phase-2-and-3-Increment-Plan.md:13-20`). P4-I1 to P4-I9 consume this document. A change to a row here and to the code it governs lands in the same commit or not at all.

Claim marks follow Kiro's groundwork. `verified` means the line was read or the command was run on this tree. `inferred` means neither, and the row says what would settle it. A row describing behaviour a later increment builds is `inferred` until that test exists, and its Check names the falsifying test. Every Check command is grep or read only, runs from the repository root, and ran on this tree at `a619b15`. No cargo command ran for this document, so anything that depends on a compile is `inferred`.

Unknown numbers are ambiguous across the two notes. `K1` to `K6` are Kiro's section 5 list. `R1` to `R6` are the reconciliation's section 4 table.

Decision marks: `frozen by this document` means the code settles it. `needs a council ruling` means section 13 holds the question and the row states the default that binds until a ruling lands.

## 1. Settled inputs

Recorded, not reopened. Source: the reconciliation note, the section named in each row.

| Input | Ruling | Source |
|---|---|---|
| Visual oracle | Three-tier in-process differential oracle: same-host byte identity; cross-path pixel checks against an in-process reference with paired positive controls; container metadata checks kept apart from pixels | Section 4 row R1, section 5 |
| Golden images | No checked-in golden images for Phase 4 | Section 4 row R2 |
| Non-flat fixtures | Binding. Every alignment-sensitive fixture carries a gradient or an edge in the region under test | Decision recorded, section 3, section 5 |
| V3 editability | In Phase 4 scope | Section 4 row R3 |
| V2 and V3 thumbnails | Cache rendered thumbnails and invalidate on save, keyed to the `ThumbLoader` cache and `EditStore::save_record` | Decision recorded, section 6 item 1 |
| DPI | Deferred. The acceptance line narrows to crop, rotation and mixed render version | Decision recorded, section 6 item 2 |
| Graphics preview path | Outside the Phase 4 gate, carried as a later-phase residual risk | Decision recorded, section 6 item 3 |
| Manual check list | Split: state and geometry go headless once `Harness::flush_render` exists, presentation stays manual | Section 2, section 4 row R6 |

Two of these meet the code in ways the note does not state. The thumbnail decision reverses the doc comment at `crates/fotella-ui/src/loader.rs:269-270` ("never cached"), so P4-I3 rewrites that comment. The tier 2 reference, `render_linear_diagnostic`, refuses V3 today (requirement Q4, section 12).

## 2. `Applied` and the journal entry as written today

Frozen as description. P4-I1 keeps every byte of this form readable, and a record holding no group writes exactly these bytes.

| Item | Rule | Rests on | Claim | Check |
|---|---|---|---|---|
| Shape | One op per entry: `Applied { pub op: Op, pub previous: Option<Op> }` | `crates/fotella-edit/src/record.rs:68-75` | verified | `grep -n -A6 'pub struct Applied' crates/fotella-edit/src/record.rs` |
| Stack | `journal: Vec<Applied>`, `redo: Vec<Applied>` | `crates/fotella-edit/src/record.rs:92-93` | verified | `grep -n -e 'journal: Vec<Applied>' -e 'redo: Vec<Applied>' crates/fotella-edit/src/record.rs` |
| Key | Numbered key `N`, value `<kind>:<new>:<prev>`, `~` for no previous | `crates/fotella-edit/src/sidecar.rs:122,161-169,610-612` | verified | `grep -n -e 'NO_PREVIOUS: &str' -e 'format!("{}:{}:{}"' crates/fotella-edit/src/sidecar.rs` |
| Sections | `fotella.undo:<file>` and `fotella.redo:<file>` | `crates/fotella-edit/src/sidecar.rs:78,84` | verified | `grep -n -e 'UNDO_SECTION_PREFIX: &str' -e 'REDO_SECTION_PREFIX: &str' crates/fotella-edit/src/sidecar.rs` |
| Legacy fallback | `grainfold.*` read through `section_or_legacy`, retired on write, deleted at the 1.0 cut | `crates/fotella-edit/src/sidecar.rs:93-113,592,599` | verified | `grep -n -e 'LEGACY_UNDO_SECTION_PREFIX' -e 'LEGACY_REDO_SECTION_PREFIX' -e 'fn section_or_legacy' crates/fotella-edit/src/sidecar.rs` |
| Parse | `splitn(3, ':')`, so `prev` takes the remainder | `crates/fotella-edit/src/sidecar.rs:175-182` | verified | `grep -n "splitn(3, ':')" crates/fotella-edit/src/sidecar.rs` |
| Failure | An unknown kind, a missing part or a bad value is a hard `EditError::Parse` | `crates/fotella-edit/src/sidecar.rs:172-173,177-190`, `crates/fotella-edit/src/op.rs:1934-1958` | verified | `grep -n 'EditError::Parse(value.to_string())' crates/fotella-edit/src/sidecar.rs` |
| Colon safety | No op value holds a bare colon. Text is percent-encoded, and `escape` names the journal's `:` as its reason | `crates/fotella-edit/src/op.rs:1059-1074,1851-1927` | verified | `grep -n 'in the undo journal' crates/fotella-edit/src/op.rs` |
| Key tolerance | A non-numeric key in these sections is ignored on read and left alone on write | `crates/fotella-edit/src/sidecar.rs:409-413,616-628` | verified | `grep -n 'parse::<usize>()' crates/fotella-edit/src/sidecar.rs` |

## 3. The compound entry

Decision, `frozen by this document`: the serialised form is the bracketing candidate, opened by a counted header entry inside the numbered sequence with no closing entry.

```
[fotella.undo:IMG_0001.JPG]
journal_version=2
0=straighten:2.5:~
1=@group:2
2=rotate:rotate(0):rotate(1)
3=straighten:0:2.5
```

The example holds two undo steps: one plain entry at key 0, one group of two members at keys 1 to 3. Members are plain entries in the existing grammar. Keys stay contiguous lines, so `N` counts lines and a step can span several.

| Candidate | Result on this code | Verdict | Rests on | Claim | Check |
|---|---|---|---|---|---|
| Trailing group field | `prev` absorbs it under `splitn(3, ':')`, so an older reader reports a malformed op value and blames the wrong thing. Every member repeats a group id, and a dropped member is undetectable | rejected | `crates/fotella-edit/src/sidecar.rs:175-190`, `crates/fotella-edit/src/op.rs:1936-1956` | verified | `grep -n "splitn(3, ':')" crates/fotella-edit/src/sidecar.rs` |
| Separate group section | An older reader never looks at it, reads the journal flat and undoes one member at a time. Its next save rewrites the numbered keys and leaves the group table stale, so the failure is silent. It also needs a fifth `MOVED_KINDS` row, its own stale sweep and an entry in the `legacy_text` check | rejected | `crates/fotella-edit/src/sidecar.rs:362-372,608-629,840-845` | verified | `grep -n 'const MOVED_KINDS' crates/fotella-edit/src/sidecar.rs` |
| Bracketing entry | An older reader hits `@group:2`, finds no third part and returns `EditError::Parse`. The header travels with the section through move and through the stale sweep, with no new section name. The count makes a missing member detectable | chosen | `crates/fotella-edit/src/sidecar.rs:180-182,608-629,850-866` | verified | `grep -n 'fn write_indexed_section' crates/fotella-edit/src/sidecar.rs` |

Reader rule, `frozen by this document`: **hard-refuse** an unknown entry. Tolerate-and-ignore is unsafe here. The writer rewrites every numbered key and removes each one past the current length (`crates/fotella-edit/src/sidecar.rs:610-628`), so an ignored numbered entry is deleted by the next save with no message. The existing doc comment already names the reason: a corrupt undo section is "a finding rather than silent history loss" (`crates/fotella-edit/src/sidecar.rs:172-173`).

| Entry or key read by a P4-I1 reader | Result | Claim | Check |
|---|---|---|---|
| Plain `<kind>:<new>:<prev>` | One step of one member | verified | `grep -n 'fn parse_applied' crates/fotella-edit/src/sidecar.rs` |
| `@group:<n>`, `n` at least 2, then `n` plain entries with distinct kinds | One step of `n` members | inferred | P4-I1 test, section 14 |
| A value starting `@` with any other word | `EditError::Parse`, nothing written | inferred | P4-I1 test, section 14 |
| `@group` with `n` below 2, too few following entries, a nested header or a repeated kind | `EditError::Parse`, nothing written | inferred | P4-I1 test, section 14 |
| A non-numeric key other than `journal_version` | Ignored on read, preserved on write, as today | verified | `grep -n 'parse::<usize>()' crates/fotella-edit/src/sidecar.rs` |

Token safety: no `OpKind` key starts with `@` or equals `group` (verified, `grep -n -e '"group"' -e '"@group"' crates/fotella-edit/src/op.rs` prints nothing). A one-member group is never written; it serialises as a plain entry.

In memory, `Applied` keeps its shape and its public fields. A step is a new type, `JournalEntry`, holding at least one `Applied` with at most one per kind, which matches the stack's own one-op-per-kind invariant (`crates/fotella-edit/src/record.rs:79`). Because the kinds are distinct, the members restore in any order with the same result. `journal` and `redo` become `Vec<JournalEntry>`. `EditStack::set` still returns `Applied` and pushes a one-member entry, so every existing single-op caller is untouched. Section 14 lists the signatures.

## 4. Grammar versioning

Decision, `frozen by this document` (settles K2): the new grammar applies to V1, V2 and V3, carried by a journal-level marker. `schema_version` does not move.

| Item | Rule | Rests on | Claim | Check |
|---|---|---|---|---|
| Today | No journal version exists. Only `schema_version` and `render_version`, in the edit section | `crates/fotella-edit/src/version.rs:18-20,77,80` | verified | `grep -n -e 'SCHEMA_VERSION_KEY: &str' -e 'RENDER_VERSION_KEY: &str' crates/fotella-edit/src/version.rs` |
| Shared reader | V1, V2 and V3 all reach one `read_edit_stack` and one `read_indexed_section` | `crates/fotella-edit/src/sidecar.rs:209,229,231,236,343,346,403` | verified | `grep -n -e 'read_edit_stack(ini' -e 'read_indexed_section(ini' crates/fotella-edit/src/sidecar.rs` |
| Why V1 is included | Every non-RAW photo is V1: absent keys mean V1, and the store only promotes an empty RAW. Groups on V2 and V3 alone would leave Reset All, Lucky and paste as many undo steps on nearly every photo, which fails the P4-I6 gate | `crates/fotella-edit/src/sidecar.rs:298`, `crates/fotella-app/src/edits.rs:554-564` | verified | `grep -n '(None, None) ' crates/fotella-edit/src/sidecar.rs` |
| Marker | `journal_version` in `[fotella.undo:<file>]` and `[fotella.redo:<file>]`. Absent means 1. Written as `2` only when that section holds a group, and removed when it no longer does | new at P4-I1; older readers ignore it, `crates/fotella-edit/src/sidecar.rs:409-413` | inferred | P4-I1 test, section 14 |
| Group-free bytes | A record holding no group writes today's bytes, so every existing sidecar stays readable by every build and the parse-then-write byte identity holds | `crates/fotella-edit/src/sidecar.rs:434-435` | inferred | P4-I1 test, section 14 |
| Too-new refusal in a P4-I1 reader | `journal_version` above 2 or not an integer: `EditError::UnsupportedVersion { key: "journal_version", value }`, checked before any entry parses. Same refusal the Phase 3 journal set with `VersionTooNew`, file untouched | `crates/fotella-edit/src/error.rs:49-55`, `docs/2026-11-03-phase-3-import-journal-and-importstate-contract.md:101,122` | inferred | P4-I1 test, section 14 |
| Older reader refusal | A build from before P4-I1 returns `EditError::Parse` on the header. `read_record` takes `&LosslessIni` and writes nothing | `crates/fotella-edit/src/sidecar.rs:180-182,227` | verified | `grep -n 'pub fn read_record(ini: &LosslessIni' crates/fotella-edit/src/sidecar.rs` |
| Older build's UI | The refused photo opens with "Editing is off", holds no candidate, and the lightbox rotate and library undo paths take no action on it | `crates/fotella-ui/src/gallery.rs:970-975,4706,4802,5782,5796` | verified | `grep -n 'Editing is off for this photo: {e}' crates/fotella-ui/src/gallery.rs` |
| Whole-file limit | "File unchanged" means the photo's edit, undo and redo sections. A metadata write or a move still rewrites the sidecar around them, losslessly and verbatim. No cross-process lock exists | `crates/fotella-edit/src/sidecar.rs:850-866`, `crates/fotella-app/src/edits.rs:16-17` | verified | `grep -n 'no cross-process lock' crates/fotella-app/src/edits.rs` |
| Render version | The grammar changes no pixel, so it needs no render version under the bump rule | `crates/fotella-edit/src/version.rs:61-65` | verified | `grep -n 'may still need a .schema_version. bump' crates/fotella-edit/src/version.rs` |

`schema_version` was the obvious carrier and it does not work. The module doc promises two independent versions (`crates/fotella-edit/src/version.rs:9-12`), but `read_version` accepts only matched pairs (`crates/fotella-edit/src/sidecar.rs:297-305`) and `StackRecord::schema_version` returns the render number (`crates/fotella-edit/src/version.rs:285-291`). V1 writes neither key (`crates/fotella-edit/src/sidecar.rs:470-471`), so V1 has nothing to bump. A bump would also lock every older build out of records with no group in them. The Phase 3 journal set the independence precedent: its version and the SQLite schema version do not move each other (`docs/2026-11-03-phase-3-import-journal-and-importstate-contract.md:101`). Requirement Q7 corrects the module doc.

## 5. The undo and redo return type

Decision, `frozen by this document`: `undo` and `redo` on `EditStack`, `FloatStack` and `FinalCropStack` all return `Result<Option<JournalEntry>>`. `Candidate::undo` and `Candidate::redo` return `Result<Option<Vec<OpKind>>, String>`, with kinds in `OpKind::ALL` order.

The kind is smaller than the freeze list assumed. The UI does not choose controls by kind. `history_step` uses it only for the status string and then calls `sync_controls` unconditionally, which re-learns every control from the whole stack. `library_history` also uses it only for status text. So a group needs a list of kinds for the status line and nothing more.

| Item | Rule | Rests on | Claim | Check |
|---|---|---|---|---|
| Status use | The kind reaches only a format string | `crates/fotella-ui/src/gallery.rs:4685-4697` | verified | `grep -n 'format!("{past} {}", kind.key())' crates/fotella-ui/src/gallery.rs` |
| Refresh | `sync_controls` takes no kind | `crates/fotella-ui/src/gallery.rs:4203-4223` | verified | `grep -n 'fn sync_controls(&mut self)' crates/fotella-ui/src/gallery.rs` |
| Second consumer | `library_history` calls `EditStack::undo` directly and reads `a.op.kind()` | `crates/fotella-ui/src/gallery.rs:4713-4715,4725,4732` | verified | `grep -n 'a.op.kind().key()' crates/fotella-ui/src/gallery.rs` |
| Candidate | `a.op.kind()` at four arms | `crates/fotella-ui/src/gallery.rs:792-793,800-801` | verified | `grep -n 'a.op.kind())' crates/fotella-ui/src/gallery.rs` |
| Status text | One kind keeps today's `{past} {key}`, so existing assertions hold. Several print `{past} {n} edits` | new at P4-I6 | inferred | P4-I6 Harness test |
| `journal()` | Returns `&[JournalEntry]`, so `.len()` counts undo steps. Every call outside `fotella-edit` only calls `.len()` | `crates/fotella-ui/src/gallery.rs:5053-5054`, `crates/fotella-app/src/edits.rs:938` | verified | `grep -n -e 's.journal().len()' -e 's.redo_stack().len()' crates/fotella-ui/src/gallery.rs` |

**Lane handoff.** The return type lives in the Claude lane and its consumers live in `gallery.rs` in the Codex lane. One writer per file and a green workspace on every commit cannot both hold if P4-I1 changes the type outright (`Areas/Work/Projects/Fotella/Prep/2026-11-03-Phase-2-and-3-Increment-Plan.md:15,20`). So `JournalEntry` carries a transitional `Deref<Target = Applied>` to its last member. `a.op.kind()` keeps compiling at all six sites with no edit to `gallery.rs`, and P4-I1 stays Claude-only. That compile claim is `inferred`, and P4-I1's workspace gate settles it. The deref tells the truth only while every entry has one member, so this order is binding:

1. P4-I1 lands the type, the deref, the grammar and `set_group`. No application path calls `set_group` yet.
2. Codex moves the six consumers to `kinds()`, at P4-I2 at the latest, since that increment rewrites the `Candidate` arms anyway.
3. Claude deletes the deref. The compiler proves no consumer remains.
4. P4-I6 wires the first group. It may not start before step 3.

## 6. The V3 crop-frame rule

Decision, `frozen by this document`: **a Straighten change never rewrites a stored V3 crop.** The four numbers of the `Op::Crop` stay byte-identical in the edit section. The crop tool for V3 shows the rotated and straightened frame with no crop applied, and its pointer fractions are the stored crop's coordinates.

| Item | Rule | Rests on | Claim | Check |
|---|---|---|---|---|
| V3 render order | Rotate, Straighten, Crop, then the rest | `crates/fotella-edit/src/render.rs:1561-1577` | verified | `grep -n 'for kind in \[OpKind::Rotate, OpKind::Straighten, OpKind::Crop\]' crates/fotella-edit/src/render.rs` |
| Stored frame | A V3 rect is a fraction of the straightened frame | `crates/fotella-edit/src/version.rs:334-358` | verified | `grep -n -e 'fn crop_after_straighten' -e 'bounds.0 / nw' crates/fotella-edit/src/version.rs` |
| Crop arm | Bounds come from the image in hand, so V3 order needs no change in the kernel | `crates/fotella-edit/src/render.rs:1047-1050` | verified | `grep -n 'crop_bounds(image.width(), image.height(), \*rect)' crates/fotella-edit/src/render.rs` |
| Tool today | Clears Crop and Straighten and seeds from the stored rect, which is the wrong frame for V3 | `crates/fotella-ui/src/gallery.rs:905-908,3869-3873,4372-4376` | verified | `grep -n 'no crop, no straighten' crates/fotella-ui/src/gallery.rs` |
| Tool for V3 | Clears Crop only. Straighten stays applied. P4-I2 branches at `render_job` | new at P4-I2 | inferred | P4-I2 Harness test |
| Consequence | Same fractions of a resized, re-angled frame, so the framing moves when Straighten moves. A wedge of the straightened frame can enter the crop. The opaque-corner assertion in `crop_straighten_reopens_with_final_crop` covers a migrated fixture, and this rule does not extend it | `crates/fotella-app/tests/phase0_integrity_e2e.rs:1033-1038` | verified | `grep -n 'four corners are opaque' crates/fotella-app/tests/phase0_integrity_e2e.rs` |
| Telling the user | A Straighten commit on a V3 record with a stored crop says so on the status line, so the shift is announced and the user can reopen the crop tool | new at P4-I2 | inferred | P4-I2 Harness test |
| Undo | Undoing Straighten restores Straighten only. The crop never moved, so history stays lossless | `crates/fotella-edit/src/record.rs:174-184` | verified | `grep -n 'pub fn restore' crates/fotella-edit/src/record.rs` |
| Rotate | The buttons stay off for V3 in Phase 4, since a quarter turn swaps the frame's sides under the same fractions. A stored Rotate still renders. The acceptance line's rotation case uses a V3 fixture that holds one | `crates/fotella-ui/src/gallery.rs:4802` | verified | `grep -n 'let Ok(stack) = lb.stack.as_mut() else' crates/fotella-ui/src/gallery.rs` |

A rewrite that preserves the framing was the alternative, and the code rules it out. `crop_after_straighten` maps a rect to the axis-aligned **bounding box** of its rotated corners (`crates/fotella-edit/src/version.rs:344-351`), so it has no inverse. Each remap grows the rect, and a slider moved back and forth would ratchet it outward with no message. Holding the same source pixels is not possible in general either: an axis-aligned rect at one angle maps to a rotated quadrilateral at another. This is the silent failure the freeze list names, a rewritten crop that looks plausible. It is also the promise `V3_READ_ONLY_NOTE` makes today (`crates/fotella-ui/src/gallery.rs:834`), which this rule keeps after the note goes.

Falsified by: a V3 record with a Crop and a Straighten, Straighten edited through the Harness and saved, the `crop=` line byte-compared before and after, and the new journal entry's kind confirmed as Straighten only. No such test exists today (`crates/fotella-app/tests/phase0_integrity_e2e.rs:857` proves migration idempotence only). It lands in P4-I2.

## 7. The V3 creation rule

Decision, `needs a council ruling` (K1): **Phase 4 opens and edits existing V3 records and creates none.** `migrate_final_crop` runs in no save path. This binds P4-I2 unless the council rules otherwise.

| Item | Fact | Rests on | Claim | Check |
|---|---|---|---|---|
| No application caller | `migrate_final_crop` is called from tests only | `crates/fotella-edit/tests/phase0_render_cluster.rs:80,116,119,170`, `crates/fotella-app/tests/phase0_integrity_e2e.rs:865,895,1041` | verified | `grep -rn 'migrate_final_crop' crates/fotella-app/src crates/fotella-ui/src` prints nothing |
| Save path cannot call it | It needs the photo's width and height, and `save_record` has neither | `crates/fotella-edit/src/version.rs:296`, `crates/fotella-app/src/edits.rs:494-498` | verified | `grep -n 'pub fn migrate_final_crop' crates/fotella-edit/src/version.rs` |
| It changes pixels | The crop rect is rewritten and the op order changes (both read). That the output pixels differ follows from those two and no test asserts it. The rule for a saved stack is an explicit migration, never silent new pixels | `crates/fotella-edit/src/version.rs:67-69`, `crates/fotella-app/tests/phase0_integrity_e2e.rs:885` | inferred | `grep -n 'never silent new pixels' crates/fotella-edit/src/version.rs` |
| No way back | Nothing demotes V3 to V2. A rollback could only restore a sidecar from backup | `crates/fotella-edit/src/version.rs:296-332` | verified | `grep -n -e 'V3(_) => Ok(record.clone())' crates/fotella-edit/src/version.rs` |
| Who starts where | Non-RAW photos are V1. An empty RAW opens as V2. V1 cannot migrate | `crates/fotella-app/src/edits.rs:556-562`, `crates/fotella-edit/src/version.rs:300-303` | verified | `grep -n 'StackRecord::V2(FloatStack::new())' crates/fotella-app/src/edits.rs` |
| Who has both tools | No crop tool or Straighten panel opens on V2, and V1 has no route to V3 | `crates/fotella-ui/src/gallery.rs:827-832,2890,4366` | verified | `grep -n 'lb.stack.is_ok()' crates/fotella-ui/src/gallery.rs` |

**Consequence, stated plainly.** New edits stay V1 or V2, so crop-and-straighten users never get final-crop semantics in Phase 4. V1 users keep crop before straighten. RAW users have neither tool on V2. V3 editing ships with no real-world trigger: outside fixtures and hand-made sidecars there will be no V3 records for it to open. Acceptance is proved on fixtures built with `FinalCropStack::from_ops` (`crates/fotella-edit/src/version.rs:101`).

**If the council wants V3 produced,** the cheapest route leaves `migrate_final_crop` out entirely: open an empty RAW as an empty V3 at the two sites that build an empty V2 today (`crates/fotella-app/src/edits.rs:559,601`). An empty record has no crop to rewrite and no pixels to change. Rollback is then a code revert, with any V3 records already written staying V3. Promoting stored V2 records stays an explicit user action, never part of a save. That route forfeits Retouch on those photos (section 8), which V2 RAW does not offer in the UI today.

## 8. Retouch and V3

Decision, `frozen by this document`: the Retouch tool stays off for V3. The surface that keeps it off is `open_retouch`'s `lb.stack.is_ok()` filter, and `Candidate::V3` may not relax it. Two edit-crate refusals stand behind it.

| Item | Rule | Rests on | Claim | Check |
|---|---|---|---|---|
| UI surface | A V3 lightbox keeps `lb.stack` as an error, so the filter holds. P4-I2 widens the crop, slider and Reset gates and leaves this one | `crates/fotella-ui/src/gallery.rs:4451-4455,5775-5781` | verified | `grep -n -A2 'fn open_retouch' crates/fotella-ui/src/gallery.rs` |
| Render backstop | `render_float_v3` and `planned_float_ops` both refuse `Op::Retouch` | `crates/fotella-edit/src/render.rs:915-927,1582-1589` | verified | `grep -n 'matches!(op, Op::Retouch(_))' crates/fotella-edit/src/render.rs` |
| Root cause | `FrameMap::from_ops` builds V2 order, crop bounds in the turned frame and then straighten of the cropped size, and looks ops up by kind so reordering them changes nothing. Retouch is the only float op that reads the frame | `crates/fotella-edit/src/render.rs:498-521,1053-1061` | verified | `grep -n 'frame.to_current(patch.target())' crates/fotella-edit/src/render.rs` |
| Pointer tools | `original_at` needs an `EditStack` and goes through that map, so it returns `None` on V3. Tools that need it stay off | `crates/fotella-ui/src/gallery.rs:4482-4492` | verified | `grep -n 'let mut stack = lb.stack.clone().ok()?' crates/fotella-ui/src/gallery.rs` |
| Tools on at P4-I2 | Sliders, undo, redo, Reset, Reset All, crop and Straighten. Rotate, neutral picker, red-eye, text, retouch and the effect shape controls stay off, as on V2 | `crates/fotella-ui/src/gallery.rs:827-832` | inferred | P4-I2 Harness test |

Two ways round the tool exist today and are closed at P4-I1: `FinalCropStack::set` accepts a Retouch (Q3), and `migrate_final_crop` carries one into a record that then cannot render (Q2). Paste is closed at section 10.

## 9. Reset All

Decision, `frozen by this document` (settles K3): Reset All is one group of identity sets over the ops the record holds, and it resets the ops only. The RAW develop recipe, the export strip mark and the sidecar's other sections stay as they are.

| Item | Rule | Rests on | Claim | Check |
|---|---|---|---|---|
| Why not `clear` or `reset` | Both touch `ops` only and leave no journal entry, so the journal then disagrees with the stack | `crates/fotella-edit/src/record.rs:319-328` | verified | `grep -n -e 'pub fn clear' -e 'pub fn reset' crates/fotella-edit/src/record.rs` |
| Second reason | `reset` on a stack with no history leaves no fotella section, so the legacy text record seeds again on the next open and a removed caption returns. A journaled identity set keeps the undo section, which blocks the seed | `crates/fotella-edit/src/sidecar.rs:361-372,584-586` | verified | `grep -n 'fn legacy_text' crates/fotella-edit/src/sidecar.rs` |
| Identity set journals | Already the behaviour | `crates/fotella-edit/src/record.rs:135-137,147-152`, `crates/fotella-edit/tests/edit.rs:144` | verified | `grep -n 'setting_identity_clears_the_slot' crates/fotella-edit/tests/edit.rs` |
| RAW recipe | Not an op and not journaled, so a reset of it could not be undone, and the recipe is what makes a reopened RAW develop bit-identically | `crates/fotella-edit/src/version.rs:34-36,229-233` | verified | `grep -n 'not journalled for undo' crates/fotella-edit/src/version.rs` |
| Empty record | Reset All on a record with no ops writes nothing and adds no undo step, matching `commit`'s no-op filter | `crates/fotella-ui/src/gallery.rs:4098-4101` | verified | `grep -n 'now.is_none() && op.is_identity()' crates/fotella-ui/src/gallery.rs` |
| Who builds the ops | The UI lane. Identity values carry UI state such as the tint colour and the font family. The edit crate supplies only the group boundary | `crates/fotella-ui/src/gallery.rs:6558-6579` | verified | `grep -n 'fn neutral_op' crates/fotella-ui/src/gallery.rs` |
| `neutral_op` gap | It returns `None` for Rotate, Crop and Contrast, because `op_for` has no arm for them. Reset All builds those three itself: `Rotate::None`, `CropRect::FULL`, `Contrast(1.0)` | `crates/fotella-ui/src/gallery.rs:6414-6442`, `crates/fotella-edit/src/op.rs:1803-1810` | verified | `grep -c 'OpKind::Contrast =>' crates/fotella-ui/src/gallery.rs` prints 0 |
| Route on V2 and V3 | Through `live_candidate`, because `edit_now` is V1 only (requirement Q8) | `crates/fotella-ui/src/gallery.rs:970-976,4247` | verified | `grep -n 'fn edit_now' crates/fotella-ui/src/gallery.rs` |
| V3 | Reset All sets Crop to full and Straighten to 0 in one group, so section 6's rule has no stored crop left to protect | section 6 | inferred | P4-I6 Harness test |

## 10. Group semantics for the features that need one

Decision, `frozen by this document`: I'm Feeling Lucky, Auto Tuning, paste adjustments, paste text and Reset All each land as ordinary ops through `set_group`, one undo step. No `Op` or `OpKind` variant is added: `Op` stays closed at 25 variants.

| Item | Rule | Rests on | Claim | Check |
|---|---|---|---|---|
| 25 variants | `OpKind::ALL` has 25 members | `crates/fotella-edit/src/op.rs:1544-1570` | verified | `grep -n 'pub const ALL: \[OpKind; 25\]' crates/fotella-edit/src/op.rs` |
| Composite op refused | The work package refuses it because it widens the render vocabulary | `2026-10-31-Phase-4-Work-Package.md`, Reuse table | verified | `grep -n 'Composite .Op. refused' /Users/josh/ObsidianVaults/JSutcliff/Areas/Work/Projects/Fotella/Prep/2026-10-31-Phase-4-Work-Package.md` |
| Stubs today | Lucky and Auto Tuning are disabled | `crates/fotella-ui/src/gallery/edit_screen.rs:47,65` | verified | `grep -n -e 'No automatic fix engine yet' crates/fotella-ui/src/gallery/edit_screen.rs` |
| Resolved values | Lucky and Auto Tuning store resolved ops, and a reopen never reruns analysis. The primitives exist | `crates/fotella-edit/src/op.rs:45,52`, work package Reuse table | verified | `grep -n -e 'pub fn auto_color' -e 'pub fn auto_levels' crates/fotella-edit/src/op.rs` |
| `set_group` | Validates every op first, refuses a repeated kind, drops members equal to the current value, returns `Ok(None)` and writes nothing when none remain, clears redo once, and leaves the stack unchanged on error | `crates/fotella-edit/src/record.rs:141-158` as the single-op model | inferred | P4-I1 test, section 14 |
| Paste adjustments | Sets the kinds the source holds and leaves the rest. Carries no Rotate, Crop, Straighten, RedEye, Retouch or Text, each of which is tied to one photo's geometry or content | product reading of the work package; no serialised effect, so changing it later costs one UI edit | inferred | P4-I6 Harness test |
| Paste text | The source's Text op, as a plain entry since one member needs no group. Refused on V3 while the Text tool is off there | section 8 | inferred | P4-I6 Harness test |
| Unsaved edit | A group lands through `land`, so Retry and Discard hold the whole candidate and a failed save keeps no part of a group | `crates/fotella-ui/src/gallery.rs:1008-1012` | verified | `grep -n 'fn land' crates/fotella-ui/src/gallery.rs` |

## 11. `EditStore`, `EditStep` and exhaustive matches

Decision, `frozen by this document`: `EditStore` and `EditStep` are UI-owned and leave the shared-contract list.

| Item | Rule | Rests on | Claim | Check |
|---|---|---|---|---|
| Location | Both defined in the Codex-owned crate | `crates/fotella-ui/src/edit.rs:30,107` | verified | `grep -n -e 'pub trait EditStore' -e 'pub enum EditStep' crates/fotella-ui/src/edit.rs` |
| Direction | The edit crate does not depend on the UI crate | `crates/fotella-edit/Cargo.toml:15-24` | verified | `grep -c 'fotella-ui' crates/fotella-edit/Cargo.toml` prints 0 |
| New method | Any new `EditStore` method carries a default | `crates/fotella-ui/src/edit.rs:50-71` | inferred | P4-I2 workspace compile |
| Forwarding wrapper | `Failing` forwards every method to its inner store, so a defaulted method compiles and then silently bypasses the wrapped store. Any new method adds a forward there in the same commit | `crates/fotella-app/tests/phase0_integrity_e2e.rs:247-279` | verified | `grep -n 'impl EditStore for Failing' crates/fotella-app/tests/phase0_integrity_e2e.rs` |
| Implementors | Ten, not three: `SidecarEdits` and nine test stores (`Fake`, `Stored`, `NoEdits`, `Memory`, `Flaky`, `SavedVersion2`, `StoredVersion2`, `StoredVersion3`, `Failing`) | `crates/fotella-app/src/edits.rs:473`, `crates/fotella-ui/src/edit.rs:790`, `crates/fotella-ui/src/loader.rs:510`, `crates/fotella-ui/src/gallery.rs:7056,7584,8930,9233,9712,9739`, `crates/fotella-app/tests/phase0_integrity_e2e.rs:247` | verified | `grep -rn 'impl EditStore for' crates` prints 10 lines |
| Fake that refuses V3 | `Flaky` errors on a V3 save, and `a_version_3_record_opens_read_only_and_is_never_saved` asserts the old rule. Both change at P4-I2 | `crates/fotella-ui/src/gallery.rs:8961,9773` | verified | `grep -n -e 'return Err("a version 3 record".into())' crates/fotella-ui/src/gallery.rs` |

The shared list in the work package is `Op`, `OpKind`, `StackRecord`, `EditStack`, `RenderVersion`, `EditStore`, `EditStep` and serialised journal entries. The list for Phase 4 is `Op`, `OpKind`, `StackRecord`, `RenderVersion`, `EditStack`, `FloatStack`, `FinalCropStack`, `Applied`, `JournalEntry` and serialised journal entries. Claude owns them. `Candidate`, `Lightbox`, `Message`, `EditStore`, `EditStep` and `Harness` are Codex's.

**The rule for exhaustive matches.** A new serialised variant is agreed in writing in this document before any consumer is edited. Phase 4 adds no `Op`, `OpKind`, `StackRecord` or `RenderVersion` variant. The only new serialised vocabulary is `@group:<n>` and `journal_version`, both frozen above. The only new enum variants are `Candidate::V3`, which is private to the UI lane, and `EditError::InvalidGroup`.

| Item | Fact | Rests on | Claim | Check |
|---|---|---|---|---|
| No guard | `Op`, `OpKind` and `StackRecord` carry no `#[non_exhaustive]`; nothing in `fotella-edit/src` does | `crates/fotella-edit/src/op.rs:1395,1457`, `crates/fotella-edit/src/version.rs:265` | verified | `grep -n 'non_exhaustive' crates/fotella-edit/src/op.rs crates/fotella-edit/src/version.rs crates/fotella-edit/src/record.rs` prints nothing |
| Wildcard-free in the edit lane | `float_kernel_available`, `Op::kind`, `Op::is_identity`, `serialize_body` | `crates/fotella-edit/src/render.rs:950-978`, `crates/fotella-edit/src/op.rs:1651,1801,1851` | verified | `grep -n -e 'fn float_kernel_available' crates/fotella-edit/src/render.rs` |
| Wildcard-free in the UI lane | `scalar_of` | `crates/fotella-ui/src/gallery.rs:6357-6385` | verified | `grep -n 'fn scalar_of' crates/fotella-ui/src/gallery.rs` |
| Cross-crate total | Which other matches are exhaustive | Kiro counted 365 mentions in `gallery.rs` and did not classify them | inferred | a throwaway variant and a workspace compile, not run here; not needed while no variant is added |
| `InvalidGroup` | A new `EditError` variant. The app names `EditError` variants at these sites. Lines 208-211 end in an `other` arm, and the remaining sites were not all read to their last arm | `crates/fotella-app/src/edits.rs:209,232,321,349` | inferred | P4-I1 workspace compile |

## 12. Requirements the later increments must meet

Defects found at this tree. Each has an owner increment and a falsifier.

| Id | Problem found at `a619b15` | Requirement | Owner | Falsified by |
|---|---|---|---|---|
| Q1 | `migrate_final_crop` clones the V2 journal and redo into the V3 record (`crates/fotella-edit/src/version.rs:307,329`). Those entries hold crops in the unstraightened frame, so undo after a migration installs a wrong-frame crop that looks plausible, and no test covers it | Migration clears both histories. V3 history starts at the migration | P4-I1 | migrate a V2 record with journaled crops, then `undo` returns `None` |
| Q2 | `migrate_final_crop` carries a Retouch into a V3 record that then cannot render (`crates/fotella-edit/src/version.rs:307-331`, `crates/fotella-edit/src/render.rs:922`) | Migration refuses a non-identity Retouch with `NotInRenderVersion`, nothing produced | P4-I1 | migrate a V2 record holding a patch |
| Q3 | `FinalCropStack::set` accepts any op (`crates/fotella-edit/src/version.rs:115-117`), so a V3 record can be built that fails only at render | `set` and `set_group` on `FinalCropStack` refuse a non-identity Retouch with `NotInRenderVersion`, stack unchanged | P4-I1 | set a patch on a V3 stack |
| Q4 | `render_linear_diagnostic` refuses V3 (`crates/fotella-edit/src/render.rs:1007-1012`), yet the settled tier 2 oracle names it as the reference | It accepts V3 through `final_crop_ops`, refusing Retouch as `render_float_v3` does. V2 behaviour stays byte-identical | P4-I1 | a V3 oracle case against `render` |
| Q5 | `undo` pops before it restores, and `restore` removes the slot before it validates (`crates/fotella-edit/src/record.rs:176-179,197-199`), so a failure loses the entry and the op | `undo` and `redo` validate every member first. On error the stack and both lists are unchanged | P4-I1 | a journal holding an out-of-bounds `previous`, then `undo` errs and the stack equals its clone |
| Q6 | `FrameMap` is V2 order and order-insensitive (`crates/fotella-edit/src/render.rs:498-521`). Passing `final_crop_ops` output through it changes nothing | No V3 tool uses `FrameMap` in Phase 4. A tool that needs V3 pointer mapping brings a V3 map and its own test | P4-I2 onward | Harness: V3 pointer tools inert |
| Q7 | The module doc says schema and render versions are independent, and `read_version` couples them (section 4) | Amend the doc comment at `crates/fotella-edit/src/version.rs:9-12` to state the coupling and name `journal_version` as the grammar carrier. Widen the key note at `crates/fotella-edit/src/error.rs:51` | P4-I1 | read the comment |
| Q8 | `edit_now` and so `Message::Reset` are V1 only (`crates/fotella-ui/src/gallery.rs:2738-2743,4245-4253`). Reset on a V2 slider is inert today, with no message | Reset routes through `live_candidate` for V2 and V3 | P4-I2 | Harness: Reset on V2 and V3 |
| Q9 | The drag preview applies to V2 only (`crates/fotella-ui/src/gallery.rs:3902-3915`), and `sync_controls` returns early with no V1 stack (`crates/fotella-ui/src/gallery.rs:4207-4209`), so a V3 crop tool would not follow undo | Both handle V3. `resync_crop` takes a rect, not an `EditStack` | P4-I2 | Harness: V3 drag, undo with the crop tool open |
| Q10 | `journal()` is `pub(crate)` on `FloatStack` and `FinalCropStack`, so `history_state` guesses for V2 and offers an undo with nothing behind it (`crates/fotella-edit/src/version.rs:147-153,249-255`, `crates/fotella-ui/src/gallery.rs:4754-4760`) | P4-I1 adds public `journal_is_empty` and `redo_is_empty` on both. P4-I2 replaces the guess | P4-I1, P4-I2 | Harness: fresh V3 reports nothing to undo |
| Q11 | `render_edits` loads through `EditStore::load`, which refuses V2 and V3, and `.ok()` turns that into the raw decode, so edits on those records never reach a thumbnail (`crates/fotella-ui/src/loader.rs:273-279`, `crates/fotella-edit/src/sidecar.rs:210-217`) | The settled cache-and-invalidate fix, through `load_record` and `fotella_edit::render` | P4-I3 | thumbnail pixels on non-flat V2 and V3 fixtures |

## 13. Open decisions

| Id | Question | Status | Recommendation |
|---|---|---|---|
| K1 | Do new edits produce V3, and when does `migrate_final_crop` run? | `needs a council ruling` | Open and edit only, no creation, for the reasons in section 7. It is a product question: the code shows the cost of each path and cannot say whether final-crop semantics for RAW users are worth forfeiting Retouch. If the council wants V3 produced, take the empty-RAW route, not a migration in the save path |
| K2 | Does the grammar apply to V1, and is downgrade protection wanted? | `frozen by this document`, section 4 | Yes to V1. The refusal costs nothing: it comes from the header entry itself |
| K3 | Reset All on RAW V2: ops only, or the recipe too? | `frozen by this document`, section 9 | Ops only |
| K4 | Oracle metric and tolerance | settled, section 1 | No further action. The reference gap is Q4 |
| K5 | Split `gallery.rs` first, or a serial UI lane? | `needs a council ruling` | Accept the serial lane. The split removes conflicts only among the lane's own workers, and Kiro's own section 2 notes it does nothing between lanes. It would also rewrite the file while Phase 3 hands off. New features go in new submodules from P4-I4 as Kiro's table already plans |
| K6 | Is TOML theme customisation in Phase 4? | `needs a council ruling` | Keep it in 1.0 and out of the Phase 4 gate. The ratified vote adopts it (`docs/2026-10-15-Ratified-Design-and-Build-Plan.md:136`), the package omits it, and its price never included it. Have P4-I8 build tokens as plain runtime data so TOML loads into the same struct later, and schedule the loader as its own increment. Overruling a ratified vote is the council's call, so this row cannot be frozen from code |

## 14. Typed form

P4-I1 and P4-I2 add these. Nothing below exists at this increment.

| Contract row | Rust item | Lane |
|---|---|---|
| section 3 | `record::JournalEntry`: private `members: Vec<Applied>`, `applied() -> &[Applied]`, `kinds() -> Vec<OpKind>`, transitional `Deref<Target = Applied>` | Claude |
| section 3 | `EditStack::journal() -> &[JournalEntry]`, `redo_stack() -> &[JournalEntry]`, `set_journal(Vec<JournalEntry>)`, `set_redo(Vec<JournalEntry>)`. `set -> Result<Applied>` and `restore(&Applied)` are unchanged | Claude |
| section 3 | `sidecar::{GROUP_ENTRY_WORD, serialize_entry, parse_entries}`, replacing the per-line loop in `read_indexed_section` and `write_indexed_section` | Claude |
| section 4 | `sidecar::{JOURNAL_VERSION_KEY, JOURNAL_VERSION}` | Claude |
| section 5 | `undo` and `redo` returning `Result<Option<JournalEntry>>` on `EditStack`, `FloatStack` and `FinalCropStack` | Claude |
| section 10 | `set_group<I: IntoIterator<Item = Op>>(&mut self, ops: I) -> Result<Option<JournalEntry>>` on all three stacks; `EditError::InvalidGroup(&'static str)` | Claude |
| section 12 | Q1 to Q5, Q7 and Q10 in `version.rs`, `record.rs`, `render.rs`, `error.rs` | Claude |
| sections 5, 6, 8, 9 | `Candidate::V3(FinalCropStack)`, `Candidate::{undo, redo} -> Result<Option<Vec<OpKind>>, String>`, `Candidate::{ops, set_group}`, every `Candidate` match site (`crates/fotella-ui/src/gallery.rs:775-813,999-1003,3902-3911`), `Lightbox` V3 accessor | Codex |

P4-I1's gate adds to Kiro's list. Group round-trip on V1, V2 and V3. Restart undo and redo of a group. Identity round-trip through the sidecar for all 25 kinds, which is `inferred` today for Text and Retouch because the existing UI tests use an in-memory store (`crates/fotella-ui/src/gallery.rs:7584`). A group-free file byte-identical after parse and write. A sidecar moved with `move_records` keeps its groups and `journal_version`. A copy drops them with the rest of its history (`crates/fotella-edit/src/sidecar.rs:939-945`). `journal_version=3`, `@future:a:b`, a short group and a repeated kind each refused with the sidecar bytes unchanged. `parse_applied` stays the plain-line parser and still returns `EditError::Parse` on `@group:2`, which is what a pre-P4-I1 build does with that line.

## 15. Citation corrections

These earlier citations are wrong at `a619b15`, though the behaviour each describes is real. Later documents use the right column.

| Source | Cited | Actual | Check |
|---|---|---|---|
| Reconciliation, P4-I0 brief | `render_edits` at `loader.rs:266-283` | `crates/fotella-ui/src/loader.rs:268-293`, fn at 273 | `grep -n 'fn render_edits' crates/fotella-ui/src/loader.rs` |
| Reconciliation, P4-I0 brief | `preview_headless` at `gallery.rs:452-483` | `crates/fotella-ui/src/gallery.rs:448-487`, fn at 454 | `grep -n 'pub fn preview_headless' crates/fotella-ui/src/gallery.rs` |
| Kiro, P4-I0 brief | `Harness` at `gallery.rs:489-690` | `crates/fotella-ui/src/gallery.rs:489-673`, struct at 493 | `grep -n 'pub struct Harness' crates/fotella-ui/src/gallery.rs` |
| Kiro, P4-I0 brief | `EditStore` fakes "three", at `phase0_integrity_e2e.rs:248-280` | nine test stores; `Failing` at `crates/fotella-app/tests/phase0_integrity_e2e.rs:247-279` | section 11 |
| Kiro, P4-I0 brief | The UI uses the kind "to decide which controls to refresh" | Status text only; refresh is unconditional | section 5 |
| Work package | `auto_levels` at `op.rs:53` | `crates/fotella-edit/src/op.rs:52` | section 10 |
