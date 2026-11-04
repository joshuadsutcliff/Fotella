# Phase 4 contract: the edit journal and the V3 render rules

Status: frozen at Phase 4 increment 0 (P4-I0), 2026-11-04, read against main `a619b15`. Revised at P4-I0b the same day to close this document's row-by-row gate (section 17) and to record the planner's rulings. Doc only: no code changes at either step. Authority: Kiro's increment split and freeze list (`Areas/Work/Projects/Fotella/Prep/2026-11-04-Phase-4-Groundwork-Kiro.md`, sections 2, 3 and 5), the reconciliation (`Areas/Work/Projects/Fotella/Prep/2026-11-04-Phase-4-Reconciliation.md`) and the standing conditions (`Areas/Work/Projects/Fotella/Prep/2026-11-03-Phase-2-and-3-Increment-Plan.md:13-20`). P4-I1 to P4-I9 consume this document. A change to a row here and to the code it governs lands in the same commit or not at all.

Claim marks follow Kiro's groundwork. `verified` means the line was read or the command was run on this tree. `inferred` means neither, and the row says what would settle it. A row describing behaviour a later increment builds is `inferred` until that test exists, and its Check names the falsifying test. Every Check command is grep or read only, runs from the repository root, and ran on this tree at `a619b15`. No cargo command ran for this document, so anything that depends on a compile is `inferred`. P4-I0b reread the cited lines at `8dc4268`, whose only change since `a619b15` is this file. `review reading` marks a claim taken from Kiro's gate review (section 17) and not reread here.

Unknown numbers are ambiguous across the two notes. `K1` to `K6` are Kiro's section 5 list. `R1` to `R6` are the reconciliation's section 4 table.

Decision marks: `frozen by this document` means the code settles it. `ruled` means the planner has ruled and section 13 records it. `needs a council ruling` means section 13 holds the question and the row states the default that binds until a ruling lands. No row carries that last mark after P4-I0b.

## 1. Settled inputs

Recorded, not reopened. Source: the reconciliation note, the section named in each row.

| Input | Ruling | Source |
|---|---|---|
| Visual oracle | In-process differential oracle. Tier 1, same-host byte identity, and tier 2, cross-path pixel checks against an in-process reference with paired positive controls, are in force for Phase 4 at the thresholds below. Tier 3 is parked with DPI | Section 4 row R1, section 5 |
| Golden images | No checked-in golden images for Phase 4 | Section 4 row R2 |
| Non-flat fixtures | Binding. Every alignment-sensitive fixture carries a gradient or an edge in the region under test. Enforced by requirement Q13 | Decision recorded, section 3, section 5 |
| V3 editability | In Phase 4 scope | Section 4 row R3 |
| V2 and V3 thumbnails | Cache rendered thumbnails, keyed by render version and hash, and invalidate on save. The decision's phrase "keyed to the `ThumbLoader` cache" has no referent in the code, so section 12 states the key, the location and the invalidation | Decision recorded, section 4 row 4(b), section 6 item 1 |
| DPI | Deferred. The acceptance line narrows to crop, rotation and mixed render version. Tier 3 goes with it, because DPI was tier 3's only subject | Decision recorded, section 5, section 6 item 2 |
| Graphics preview path | Outside the Phase 4 gate, carried as a later-phase residual risk | Decision recorded, section 6 item 3 |
| Manual check list | Split: state and geometry go headless once `Harness::flush_render` exists, presentation stays manual | Section 2, section 4 row R6 |

Two of these meet the code in ways the note does not state. The thumbnail decision reverses the doc comment at `crates/fotella-ui/src/loader.rs:269-270` ("never cached"), so P4-I3 rewrites that comment. The tier 2 reference, `render_linear_diagnostic`, refuses V3 today (requirement Q4, section 12).

The oracle thresholds settled under K4 are carried here so a later increment can read them in one place. The reconciliation's section 5 is the authority, and if the two ever differ it wins. Transcription is `verified` against that note. No Phase 4 test applies these numbers yet, so their fitness is `inferred` until P4-I1's Q4 case runs.

| Tier | Case | Measure | Bound |
|---|---|---|---|
| 1 | Tiled against contiguous, banded preview against single buffer, save and reopen idempotence, atomic revert | Bytes | Identical |
| 2 | Cross-path, `LinearImage` | Per value | `1e-6 + 1e-5 * max(abs(actual), abs(expected))`, matching `crates/fotella-edit/tests/fixtures/float_acceptance.txt` |
| 2 | Cross-path, pre-display sRGB8, lossless | L-infinity and MAE | L-infinity at most 1 code value, MAE at most 0.02 |
| 2 | Cross-path, pre-display sRGB8, JPEG Q90 | MAE and P99.9 | MAE at most 1.50, P99.9 at most 6 |
| 2 | Paired positive control, against the unedited or wrong-order state | MAE | At least 8.0 globally, or at least 12.0 in a local region |
| 3 | Pixel invariance plus parsed `pHYs`, `JFIF` and EXIF density | Parked | No Phase 4 test: the density feature does not exist and is deferred. Tier 3 returns with that feature |

The reconciliation's acceptance language still lists tier 3 because it was written before the DPI decision was applied to it. Kiro's P4-I4 gate names DPI for the same reason, and section 16 amends that gate.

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
| Colon safety | No op value holds a bare colon. Text is percent-encoded, and `escape` names the journal's `:` as its reason. The Text and Retouch serialisers were opened at P4-I0b: Text escapes its strings and Retouch writes only numbers, `,` and `;` | `crates/fotella-edit/src/op.rs:1011,1059-1074,1304,1851-1927` | verified | `grep -n 'in the undo journal' crates/fotella-edit/src/op.rs` |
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

Reader rule, `frozen by this document`: **hard-refuse** an unknown entry. Tolerate-and-ignore is unsafe here. The writer overwrites index `i` (`crates/fotella-edit/src/sidecar.rs:610-612`) and deletes every numbered key at or past the current length (`crates/fotella-edit/src/sidecar.rs:616-628`), so an ignored numbered entry is overwritten or deleted by the next save with no message. Hard refusal codifies what the reader does today: `read_indexed_section` skips only non-numeric keys and fails on any numbered entry it cannot parse (`crates/fotella-edit/src/sidecar.rs:409-417`). The existing doc comment already names the reason: a corrupt undo section is "a finding rather than silent history loss" (`crates/fotella-edit/src/sidecar.rs:172-173`).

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
| Shared reader | V1, V2 and V3 all reach one `read_edit_stack` and one `read_indexed_section`. The undo path gets there through `read_journal` (`:343` into `:423-424`), the redo path directly (`:346`) | `crates/fotella-edit/src/sidecar.rs:209,229,231,236,343,346,403,423-424` | verified | `grep -n -e 'read_edit_stack(ini' -e 'read_indexed_section(ini' crates/fotella-edit/src/sidecar.rs` |
| Why V1 is included | Every non-RAW photo is V1: absent keys mean V1, and the store only promotes an empty RAW. Groups on V2 and V3 alone would leave Reset All, Lucky and paste as many undo steps on nearly every photo, which fails the P4-I6 gate | `crates/fotella-edit/src/sidecar.rs:298`, `crates/fotella-app/src/edits.rs:554-564` | verified | `grep -n '(None, None) ' crates/fotella-edit/src/sidecar.rs` |
| Marker | `journal_version` in `[fotella.undo:<file>]` and `[fotella.redo:<file>]`. Absent means 1. Written as `2` only when that section holds a group, and removed when it no longer does | new at P4-I1; older readers ignore it, `crates/fotella-edit/src/sidecar.rs:409-413` | inferred | P4-I1 test, section 14 |
| Group-free bytes | A record holding no group writes today's bytes, so every existing sidecar stays readable by every build and the parse-then-write byte identity holds | `crates/fotella-edit/src/sidecar.rs:434-435` | inferred | P4-I1 test, section 14 |
| Too-new refusal in a P4-I1 reader | `journal_version` above 2 or not an integer: `EditError::UnsupportedVersion { key: "journal_version", value }`, checked before any entry parses. Same refusal the Phase 3 journal set with `VersionTooNew`, file untouched | `crates/fotella-edit/src/error.rs:49-55`, `docs/2026-11-03-phase-3-import-journal-and-importstate-contract.md:101,122` | inferred | P4-I1 test, section 14 |
| Older reader refusal | A build from before P4-I1 returns `EditError::Parse` on the header. `read_record` takes `&LosslessIni` and writes nothing | `crates/fotella-edit/src/sidecar.rs:180-182,227` | verified | `grep -n 'pub fn read_record(ini: &LosslessIni' crates/fotella-edit/src/sidecar.rs` |
| Older build's UI | The refused photo opens with "Editing is off", holds no candidate, and the lightbox rotate and library undo paths take no action on it | `crates/fotella-ui/src/gallery.rs:970-975,4706,4802,5782,5796` | verified | `grep -n 'Editing is off for this photo: {e}' crates/fotella-ui/src/gallery.rs` |
| Older build's thumbnails | An older build's thumbnail of a refused photo silently shows the unedited image, because `render_edits` turns the error into the raw decode with `.ok()`. A shipped build cannot be changed, so this is carried as a known consequence of the refusal | `crates/fotella-ui/src/loader.rs:273-279` | verified | `grep -n 'e.load(path).ok()' crates/fotella-ui/src/loader.rs` |
| Older build's message | The status line names neither the journal nor its version. On a V1 record it reads "Editing is off for this photo", then the sidecar path and `cannot parse edit value "@group:2"`, which blames an op value. On V2 and V3 the failed `read_record` falls back to `load`, whose `read_stack` refuses on the version before any entry parses, so the same line blames the render version | `crates/fotella-ui/src/gallery.rs:5782,5796`, `crates/fotella-app/src/edits.rs:481-482`, `crates/fotella-edit/src/sidecar.rs:208-217`, `crates/fotella-edit/src/error.rs:43-44` | verified | `grep -n 'cannot parse edit value' crates/fotella-edit/src/error.rs` |
| Whole-file limit | "File unchanged" means the photo's edit, undo and redo sections. A metadata write or a move still rewrites the sidecar around them, losslessly and verbatim. No cross-process lock exists | Metadata: `crates/fotella-app/src/metadata.rs:266-271`, `crates/fotella-edit/src/sidecar.rs:785`. Move: `crates/fotella-edit/src/sidecar.rs:850-866,918`. Lock: `crates/fotella-app/src/edits.rs:16-17` | verified | `grep -n -e 'pub fn write_metadata' -e 'pub fn move_records' crates/fotella-edit/src/sidecar.rs` |
| Render version | The grammar changes no pixel, so it needs no render version under the bump rule at `:61-63` | `crates/fotella-edit/src/version.rs:61-63` | verified | `grep -n 'No bump is needed' crates/fotella-edit/src/version.rs` |
| Schema version | This document departs from the parenthetical at `crates/fotella-edit/src/version.rs:63-65`, which says a change to the record grammar may need a `schema_version` bump. Ruling: `schema_version` keeps the meaning at `:9-10` for the edit section's keys and spellings, and `journal_version` alone carries the grammar of the undo and redo sections. Q7 rewrites `:9-12` and `:63-65` in the P4-I1 commit that adds the marker, so the tree holds one rule | `crates/fotella-edit/src/version.rs:9-12,63-65`, requirement Q7 | verified, for the departure. The rewrite is `inferred` | `grep -n 'may still need a .schema_version. bump' crates/fotella-edit/src/version.rs` prints a line until P4-I1 |

`schema_version` was the obvious carrier and it does not work. The module doc promises two independent versions (`crates/fotella-edit/src/version.rs:9-12`), but `read_version` accepts only matched pairs (`crates/fotella-edit/src/sidecar.rs:297-305`) and `StackRecord::schema_version` returns the render number (`crates/fotella-edit/src/version.rs:285-291`). V1 writes neither key (`crates/fotella-edit/src/sidecar.rs:470-471`), so V1 has nothing to bump. A bump would also lock every older build out of records with no group in them. The Phase 3 journal set the independence precedent: its version and the SQLite schema version do not move each other (`docs/2026-11-03-phase-3-import-journal-and-importstate-contract.md:101`). Requirement Q7 corrects the module doc.

## 5. The undo and redo return type

Decision, `frozen by this document`: `undo` and `redo` on `EditStack`, `FloatStack` and `FinalCropStack` all return `Result<Option<JournalEntry>>`. `Candidate::undo` and `Candidate::redo` return `Result<Option<Vec<OpKind>>, String>`, with kinds in `OpKind::ALL` order.

The kind is smaller than the freeze list assumed. The UI does not choose controls by kind. `history_step` uses it only for the status string and then always calls `sync_controls`. What that call does depends on the version: V1 re-learns every control from the whole stack, while V2 and V3 return early and re-learn nothing. `library_history` also uses the kind only for status text. So a group needs a list of kinds for the status line and nothing more.

| Item | Rule | Rests on | Claim | Check |
|---|---|---|---|---|
| Status use | The kind reaches only a format string | `crates/fotella-ui/src/gallery.rs:4685-4697` | verified | `grep -n 'format!("{past} {}", kind.key())' crates/fotella-ui/src/gallery.rs` |
| Refresh on V1 | `sync_controls` takes no kind and re-learns effects, blurs, turns and the crop tool from the whole stack | `crates/fotella-ui/src/gallery.rs:4203-4223,4696` | verified | `grep -n 'fn sync_controls(&mut self)' crates/fotella-ui/src/gallery.rs` |
| Refresh on V2 and V3 | `shown_stack` yields only a V1 stack, so `sync_controls` returns at its second guard. On V2 this costs nothing today, because no tool holding learned state opens there. On V3 a crop tool would not follow undo, which is requirement Q9 | `crates/fotella-ui/src/gallery.rs:980-985,4207-4209` | verified | `grep -n 'let Some(stack) = lb.shown_stack().cloned() else' crates/fotella-ui/src/gallery.rs` |
| Second consumer | `library_history` calls `EditStack::undo` directly and reads `a.op.kind()` | `crates/fotella-ui/src/gallery.rs:4713-4715,4725,4732` | verified | `grep -n 'a.op.kind().key()' crates/fotella-ui/src/gallery.rs` |
| Library history is V1 only | `focus` reads through the V1 `load`, so `picked` holds an error on a V2 or V3 photo. Library undo and redo then return at `:4706`, and library rotate at `:4826`, with no action and no status text. Requirement Q15 | `crates/fotella-ui/src/gallery.rs:3575,3579,4706-4708,4826-4828` | verified | `grep -n -e 'let Some(Ok(live)) = self.picked.as_mut() else' -e 'let Some(Ok(stack)) = self.picked.as_mut() else' crates/fotella-ui/src/gallery.rs` |
| Candidate | `a.op.kind()` at four arms | `crates/fotella-ui/src/gallery.rs:792-793,800-801` | verified | `grep -n 'a.op.kind())' crates/fotella-ui/src/gallery.rs` |
| Status text | One kind keeps today's `{past} {key}`, so existing assertions hold. Several print `{past} {n} edits` | new at P4-I6 | inferred | P4-I6 Harness test |
| `journal()` | Returns `&[JournalEntry]`, so `.len()` counts undo steps. Every call outside `fotella-edit` only calls `.len()` | `crates/fotella-ui/src/gallery.rs:5053-5054`, `crates/fotella-app/src/edits.rs:938` | verified | `grep -n -e 's.journal().len()' -e 's.redo_stack().len()' crates/fotella-ui/src/gallery.rs` |

**Lane handoff.** The return type lives in the Claude lane and its consumers live in `gallery.rs` in the Codex lane. One writer per file and a green workspace on every commit cannot both hold if P4-I1 changes the type outright (`Areas/Work/Projects/Fotella/Prep/2026-11-03-Phase-2-and-3-Increment-Plan.md:15,20`). So `JournalEntry` carries a transitional `Deref<Target = Applied>` to its last member. `a.op.kind()` keeps compiling at all six sites with no edit to `gallery.rs`, and P4-I1 stays Claude-only. That compile claim is `inferred`, and P4-I1's workspace gate settles it. The deref tells the truth only while every entry has one member, so this order is binding:

1. P4-I1 lands the type, the deref with `debug_assert!(self.members.len() == 1)` in its body, the grammar and `set_group`. No application path calls `set_group` yet. P4-I1's own group tests read through `applied()`.
2. Codex moves the six consumers to `kinds()`, at P4-I2 at the latest, since that increment rewrites the `Candidate` arms anyway.
3. Claude deletes the deref at P4-I2b, a named increment (section 16). A deletion that lands before step 2 turns the workspace red, so P4-I2b starts only when `grep -n 'a.op.kind()' crates/fotella-ui/src/gallery.rs` prints nothing. The compiler then proves no consumer remains.
4. P4-I6 wires the first group. Its precondition is no `Deref for JournalEntry` in the tree: `grep -rn 'Deref for JournalEntry' crates` prints nothing. Requirement Q12.

The order guards a semantic break the compile check cannot see. With a group, `a.op.kind()` reports only the last member, so the status text at `crates/fotella-ui/src/gallery.rs:4691`, `:4725` and `:4732` would name one kind for a step that changed several. No data is lost, since `undo` restores every member. `set_group` is public from P4-I1 and nothing but this order stops an early caller, which is why the assertion exists: a debug build panics on the first deref of a group, and a release build still mislabels. A group arriving from a sidecar written by a newer build reaches the same deref.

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

Falsified by: a V3 record with a Crop and a Straighten, Straighten edited through the Harness and saved, the `crop=` line byte-compared before and after, and the new journal entry's kind confirmed as Straighten only. No such test exists today (`crates/fotella-app/tests/phase0_integrity_e2e.rs:857` proves migration idempotence only). It lands in P4-I2, on the Harness methods in Q14. Any pixel assertion the test adds uses a fixture that passes Q13.

## 7. The V3 creation rule

Decision, `ruled` (K1): **open-and-edit-only is the Phase 4 gate, and Phase 4 creates no V3 record through migration.** Migrate-on-save is deferred out of Phase 4 entirely, and `migrate_final_crop` runs in no save path. It is irreversible (`crates/fotella-edit/src/version.rs:299`), it changes pixels against the repository's own rule (`crates/fotella-edit/src/version.rs:67-69`), the save path has no photo dimensions (`crates/fotella-app/src/edits.rs:494-498`), and even with Q1 and Q2 fixed it would wipe a user's history and shift their framing without consent.

| Item | Fact | Rests on | Claim | Check |
|---|---|---|---|---|
| No application caller | `migrate_final_crop` is called from tests only | `crates/fotella-edit/tests/phase0_render_cluster.rs:80,116,119,170`, `crates/fotella-app/tests/phase0_integrity_e2e.rs:865,895,1041` | verified | `grep -rn 'migrate_final_crop' crates/fotella-app/src crates/fotella-ui/src` prints nothing |
| Save path cannot call it | It needs the photo's width and height, and `save_record` has neither | `crates/fotella-edit/src/version.rs:296`, `crates/fotella-app/src/edits.rs:494-498` | verified | `grep -n 'pub fn migrate_final_crop' crates/fotella-edit/src/version.rs` |
| It changes pixels | The crop rect is rewritten and the op order changes (both read). That the output pixels differ follows from those two and no test asserts it. The rule for a saved stack is an explicit migration, never silent new pixels | `crates/fotella-edit/src/version.rs:67-69`, `crates/fotella-app/tests/phase0_integrity_e2e.rs:885` | inferred | `grep -n 'never silent new pixels' crates/fotella-edit/src/version.rs` |
| No way back | Nothing demotes V3 to V2. A rollback could only restore a sidecar from backup | `crates/fotella-edit/src/version.rs:296-332` | verified | `grep -n -e 'V3(_) => Ok(record.clone())' crates/fotella-edit/src/version.rs` |
| Who starts where | Non-RAW photos are V1. An empty RAW opens as V2. V1 cannot migrate | `crates/fotella-app/src/edits.rs:556-562`, `crates/fotella-edit/src/version.rs:300-303` | verified | `grep -n 'StackRecord::V2(FloatStack::new())' crates/fotella-app/src/edits.rs` |
| Who has both tools | No crop tool or Straighten panel opens on V2, and V1 has no route to V3 | `crates/fotella-ui/src/gallery.rs:827-832,2890,4366` | verified | `grep -n 'lb.stack.is_ok()' crates/fotella-ui/src/gallery.rs` |

**Consequence, stated plainly.** Migrate-on-save has no beneficiaries in the shipped application. V2 exists only for RAW, and V2 has no crop or straighten tool (`crates/fotella-ui/src/gallery.rs:827-832,2890,4366`), so a V2 record holding both reaches a user only through a hand-made or test sidecar. Crop-and-straighten users are V1, and V1 cannot migrate (`crates/fotella-edit/src/version.rs:300-303`), so they keep crop before straighten and never get final-crop semantics in Phase 4. V3 editing ships with no real-world trigger: outside fixtures and hand-made sidecars there will be no V3 records for it to open. Acceptance is proved on fixtures built with `FinalCropStack::from_ops` (`crates/fotella-edit/src/version.rs:101`) and cannot assert that a real photo ever becomes V3.

**Option B, opening an empty RAW as an empty V3,** is acceptable but late and severable, and is dropped if it threatens the gate. It leaves `migrate_final_crop` out and touches the two sites that build an empty V2 today (`crates/fotella-app/src/edits.rs:559,601`). An empty record has no crop to rewrite and no pixels to change. Rollback is a code revert, with any V3 records already written staying V3. RAW photos already saved as V2 stay V2 even when emptied, because the version keys persist (`crates/fotella-edit/src/sidecar.rs:457-460`), so the route splits RAW photos into two cohorts. It forfeits Retouch on the V3 cohort (section 8), which V2 RAW does not offer in the UI today. Its one added check is that `load_record` on a RAW-named photo with no sidecar returns an empty V3 with no decode.

## 8. Retouch and V3

Decision, `frozen by this document`: the Retouch tool stays off for V3. The surface that keeps it off is `open_retouch`'s `lb.stack.is_ok()` filter, and `Candidate::V3` may not relax it. Two edit-crate refusals stand behind it.

| Item | Rule | Rests on | Claim | Check |
|---|---|---|---|---|
| UI surface | A V3 lightbox keeps `lb.stack` as an error, so the filter holds. P4-I2 widens the crop, slider, Reset, Text and Red-eye gates and leaves this one | `crates/fotella-ui/src/gallery.rs:4451-4455,5775-5781` | verified | `grep -n -A2 'fn open_retouch' crates/fotella-ui/src/gallery.rs` |
| Render backstop | `render_float_v3` and `planned_float_ops` both refuse `Op::Retouch` | `crates/fotella-edit/src/render.rs:915-927,1582-1589` | verified | `grep -n 'matches!(op, Op::Retouch(_))' crates/fotella-edit/src/render.rs` |
| Root cause | `FrameMap::from_ops` builds V2 order, crop bounds in the turned frame and then straighten of the cropped size, and looks ops up by kind so reordering them changes nothing. Retouch is the only float op that reads the frame | `crates/fotella-edit/src/render.rs:498-521,1053-1061` | verified | `grep -n 'frame.to_current(patch.target())' crates/fotella-edit/src/render.rs` |
| Original-frame pointer | `original_at` needs an `EditStack` and goes through that map, so it returns `None` on V3. Its only callers are Retouch hover and Retouch place | `crates/fotella-ui/src/gallery.rs:4482-4492,4503,4528` | verified | `grep -n 'original_at' crates/fotella-ui/src/gallery.rs` prints the definition and two callers |
| Text | On for V3. `Op::Text` has a float kernel and `render_float_v3` refuses only Retouch. `TextPlace` stores `lb.hover` directly and uses no frame map. Position is a fraction of width and height, and size scales with the image in hand. `final_crop_ops` runs Text after geometry, so those fractions are of the final frame, which is the frame the stage shows | `crates/fotella-edit/src/render.rs:915-927,976,1100,1561-1577`, `crates/fotella-ui/src/gallery.rs:2950-2959`, `crates/fotella-edit/src/op.rs:870-871`, `crates/fotella-edit/src/text.rs:400` | verified for the code basis. The tool on V3 is `inferred` | P4-I2 Harness test, Q16 |
| Text handles | Mandatory on V3 at P4-I6, because the work package's Reuse table ties them to V3 editability. A handle's hit test works on the stored final-frame fractions, so it needs no V3 frame map. The reconciliation's phrase "via `FrameMap::to_original`" does not fit this op, as that note's own section 2 observes of `TextPlace` | `2026-10-31-Phase-4-Work-Package.md:36`, reconciliation section 2 and section 5 | inferred | P4-I6 Harness test, Q16 |
| Red-eye | On for V3. `Op::RedEye` has a float kernel and is not refused. `add_red_eye_region` builds its region from `lb.hover` with no frame map. The kernel multiplies each region by the size of the image in hand, and it runs after geometry | `crates/fotella-edit/src/render.rs:955,1052,1561-1577`, `crates/fotella-ui/src/gallery.rs:4611-4633`, `crates/fotella-image/src/float/effects.rs:436-447` | verified for the code basis. The tool on V3 is `inferred` | P4-I2 Harness test, Q16 |
| What blocks Text and Red-eye today | Only the V1 gates, which P4-I2 widens: `lb.stack.is_ok()` or `lb.stack.is_err()` at the tool's opening and write, and `edit_now`, which is Q8's defect | `crates/fotella-ui/src/gallery.rs:2842,4247,4416,4576,4625` | verified | `grep -n 'fn open_text' crates/fotella-ui/src/gallery.rs` |
| Drift | Text and Red-eye hold fractions of the final frame, so a later crop or Straighten edit leaves them in place on the frame and moves them against the photo's content. A red-eye box can leave the eye. V1 runs these ops after its own geometry too, so the property is not new, and the V1 half is `inferred` because `pixel::red_eye` was not read | `crates/fotella-edit/src/op.rs:1544-1570`, `crates/fotella-edit/src/render.rs:294` | inferred | P4-I2 Harness test, Q16 |
| Neutral picker | Off for V3. `pick_neutral` requires a V1 stack and `sample_under` inverts crop and then rotate, which is V1 order and has no Straighten step on the part read. Settled by the code, and the work package asks nothing of it on V3 | `crates/fotella-ui/src/gallery.rs:4262-4269,6713-6722` | verified | `grep -n 'fn sample_under' crates/fotella-ui/src/gallery.rs` |
| Tools on at P4-I2 | Sliders, undo, redo, Reset, Reset All, crop, Straighten, Text and Red-eye. Rotate (section 6), neutral picker, retouch and the effect shape controls stay off | this section, `crates/fotella-ui/src/gallery.rs:827-832` | inferred | P4-I2 Harness test |

The first revision of this row switched Text and Red-eye off for V3 and flagged nothing, while the work package ties Text handles to V3 editability as mandatory scope. That was a silent descope, and it rested on the assumption that those tools need `original_at`. They do not. Red-eye has no such tie in the work package, but the code gives no reason to treat it differently from Text and both go through the same gates, so it comes on with Text. Neither tool needs a council ruling.

V2's tool set does not change. P4-I2 widens these gates for V3 only, as it does for crop and Straighten, so `V2_EDITING_NOTE` (`crates/fotella-ui/src/gallery.rs:827-832`) stays true. Nothing in Phase 4's scope asks for more on V2. Routing the tools through `live_candidate` without a V3 check would turn them on for V2 as well, so Q16's falsifier also asserts that both stay off there.

Two ways round the tool exist today and are closed at P4-I1: `FinalCropStack::set`, `FinalCropStack::from_ops` and the V3 arm of `read_record` all accept a Retouch (Q3), and `migrate_final_crop` carries one into a record that then cannot render (Q2). Paste is closed at section 10.

## 9. Reset All

Decision, `frozen by this document` (settles K3): Reset All is one group of identity sets over the ops the record holds, and it resets the ops only. The RAW develop recipe, the export strip mark and the sidecar's other sections stay as they are.

| Item | Rule | Rests on | Claim | Check |
|---|---|---|---|---|
| Why not `clear` or `reset` | Both touch `ops` only and leave no journal entry, so the journal then disagrees with the stack | `crates/fotella-edit/src/record.rs:319-328` | verified | `grep -n -e 'pub fn clear' -e 'pub fn reset' crates/fotella-edit/src/record.rs` |
| Second reason, V1 Reset All only | `reset` on a V1 stack with no history leaves no fotella section, so the legacy text record seeds again on the next open and a removed caption returns. A journaled identity set keeps the undo section, which blocks the seed. The seed runs only on the V1 read path (`:209` and `:229` pass `true`, `:231` and `:236` pass `false`), and V2 and V3 writes always keep their version keys (`:477-478`, `:507-508`), so this reason does not bear on K3, which asks about V2 RAW | `crates/fotella-edit/src/sidecar.rs:209,229,231,236,361-372,477-478,507-508,584-586` | verified | `grep -n 'read_edit_stack(ini, filename' crates/fotella-edit/src/sidecar.rs` |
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
| Paste text | The source's Text op, as a plain entry since one member needs no group. Allowed on V3, where Text renders and the tool is on | section 8 | inferred | P4-I6 Harness test |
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
| `InvalidGroup` | A new `EditError` variant. The app names `EditError` variants at these sites, and all four matches end in an `other` arm, read at P4-I0b, which closes the item this row left open | `crates/fotella-app/src/edits.rs:208-211,232-235,320-323,348-353` | inferred | P4-I1 workspace compile |

## 12. Requirements the later increments must meet

Defects found at this tree. Each has an owner increment and a falsifier.

| Id | Problem found at `a619b15` | Requirement | Owner | Falsified by |
|---|---|---|---|---|
| Q1 | `migrate_final_crop` clones the V2 journal and redo into the V3 record (`crates/fotella-edit/src/version.rs:307,329`). Those entries hold crops in the unstraightened frame, so undo after a migration installs a wrong-frame crop that looks plausible, and no test covers it. Dormant under K1, since no application path calls the migration | Migration clears both histories. V3 history starts at the migration | P4-I1 | migrate a V2 record with journaled crops, then `undo` returns `None` |
| Q2 | `migrate_final_crop` carries a Retouch into a V3 record that then cannot render (`crates/fotella-edit/src/version.rs:307-331`, `crates/fotella-edit/src/render.rs:922`) | Migration refuses a non-identity Retouch with `NotInRenderVersion`, nothing produced | P4-I1 | migrate a V2 record holding a patch |
| Q3 | Four paths build a V3 record holding Retouch that fails only at render: `FinalCropStack::set` (`crates/fotella-edit/src/version.rs:115-117`), `FinalCropStack::from_ops` (`crates/fotella-edit/src/version.rs:101-105`), and the V3 arm of `read_record` (`crates/fotella-edit/src/sidecar.rs:235-238`), through which a sidecar reaches the stack, plus `set_group` once it exists. A journal or redo entry is a further route: `restore` installs `previous` and `reapply` installs `op` with no version check (`crates/fotella-edit/src/record.rs:174-184,241-248`) | All refuse a non-identity Retouch with `NotInRenderVersion`, stack unchanged. `read_record`'s V3 arm checks the edit section and every journal and redo member, both `op` and `previous`. `from_ops` builds its stack directly and does not pass through `from_inner` (`crates/fotella-edit/src/version.rs:102-104,143`), so the check is one fallible helper called from each path. A refused read reaches the UI as "Editing is off" (`crates/fotella-ui/src/gallery.rs:5782,5796`) with nothing written. The render refusals stay as backstops. No test that builds a V3 record with Retouch was found by grep, so none is expected to break (inferred) | P4-I1 | set a patch on a V3 stack; `from_ops` with a patch; a V3 sidecar with a Retouch in its edit section, and another with one in an undo entry's `previous`, each refused with the sidecar bytes unchanged |
| Q4 | `render_linear_diagnostic` refuses V3 (`crates/fotella-edit/src/render.rs:1007-1012`), yet the settled tier 2 oracle names it as the reference. This blocks only the V3 part of tier 2, and V1 and V2 are unaffected. It blocks any V3 pixel assertion, including Q11's V3 thumbnail check | It accepts V3 through `final_crop_ops`, refusing Retouch as `render_float_v3` does. V2 behaviour stays byte-identical. About six lines (`review reading`, inferred). The fixed reference shares `final_crop_ops` and `render_float_ops` with production (`crates/fotella-edit/src/render.rs:933-934`), so it proves tiled-against-contiguous agreement and says nothing about op order. The V3 case therefore also carries an independent geometry assertion on frame size and opaque corners, as at `crates/fotella-app/tests/phase0_integrity_e2e.rs:1033-1038`, and a positive control against the V2-order render | P4-I1 | a V3 oracle case against `render` on a fixture that passes Q13, with the geometry assertion and the V2-order control at the section 1 bound |
| Q5 | The pop-before-validate order is real: `undo` and `redo` pop first, and `restore` and `reapply` remove the slot before they validate (`crates/fotella-edit/src/record.rs:176-179,197-199,226-245`), so a failure there loses the entry and the op. It is not reachable from a sidecar: `Op::parse` ends in `validate()` (`crates/fotella-edit/src/op.rs:2170`) and `set` validates (`crates/fotella-edit/src/record.rs:142`). It is reachable only from hand-built entries through the public `set_journal` and `set_redo` (`crates/fotella-edit/src/record.rs:266,314`) | Hardening, not a live data-loss path. `undo` and `redo` validate every member first. On error the stack and both lists are unchanged | P4-I1 | a hand-built journal holding an out-of-bounds `previous`, then `undo` errs and the stack equals its clone |
| Q6 | `FrameMap` is V2 order and order-insensitive (`crates/fotella-edit/src/render.rs:498-521`). Passing `final_crop_ops` output through it changes nothing. It lives in the Claude lane, its only public constructor takes an `EditStack` (`:493`) and `from_ops` is private (`:498`) | No Phase 4 V3 tool uses `FrameMap`: Text and Red-eye need none, Retouch stays refused and the neutral picker stays off (section 8). A V3 map is P4-I1b, Claude lane, conditional (section 16). Unless a tool needing original-frame coordinates is added to V3, it does not run | Claude, P4-I1b if triggered; P4-I2 for the falsifier | Harness: Retouch inert on V3, and `FrameMap` absent from the V3 branch of P4-I2's tools |
| Q7 | The module doc says schema and render versions are independent, and `read_version` couples them (section 4). The parenthetical at `crates/fotella-edit/src/version.rs:63-65` gives a second, contradicting rule for grammar changes. Two more V3 documents are stale: `crates/fotella-edit/src/error.rs:57-58` ("Valid pairs are... `1`/`1` and `2`/`2`") and `crates/fotella-edit/src/sidecar.rs:222-224` | In one commit: amend `crates/fotella-edit/src/version.rs:9-12` to state the coupling and name `journal_version` as the carrier for the undo and redo grammar. Rewrite `:63-65` to match: a change to the edit section's grammar may need `schema_version`, and a change to journal entries moves `journal_version` alone. Widen the key note at `crates/fotella-edit/src/error.rs:51`. Add `3`/`3` at `error.rs:57-58` and at `sidecar.rs:222-224` | P4-I1 | read the five comments; `grep -n 'may still need a .schema_version. bump' crates/fotella-edit/src/version.rs` prints nothing |
| Q8 | `edit_now` and so `Message::Reset` are V1 only (`crates/fotella-ui/src/gallery.rs:2738-2743,4245-4253`). Reset on a V2 slider is inert today, with no message | Reset routes through `live_candidate` for V2 and V3. The Text and Red-eye commits, which also call `edit_now` (`crates/fotella-ui/src/gallery.rs:4597,4633`), use the same route on V3 | P4-I2 | Harness: Reset on V2 and V3 |
| Q9 | The drag preview applies to V2 only (`crates/fotella-ui/src/gallery.rs:3902-3915`), and `sync_controls` returns early with no V1 stack (`crates/fotella-ui/src/gallery.rs:4207-4209`), so a V3 crop tool would not follow undo | Both handle V3. `resync_crop` takes a rect, not an `EditStack` | P4-I2 | Harness: V3 drag, undo with the crop tool open |
| Q10 | `journal()` is `pub(crate)` on `FloatStack` and `FinalCropStack`, so `history_state` guesses for V2 and offers an undo with nothing behind it (`crates/fotella-edit/src/version.rs:147-153,249-255`, `crates/fotella-ui/src/gallery.rs:4754-4760`) | P4-I1 adds public `journal_is_empty` and `redo_is_empty` on both. P4-I2 replaces the guess. A V3 record whose history Q1 cleared holds ops with no journal, and the replacement must report nothing to undo for it | P4-I1, P4-I2 | Harness: fresh V3, and a V3 with ops and no journal, each report nothing to undo |
| Q11 | `render_edits` can call only `EditStore::load`, which refuses V2 and V3, and `.ok()` turns that into the raw decode, so edits on those records never reach a thumbnail (`crates/fotella-ui/src/loader.rs:273-279`, `crates/fotella-edit/src/sidecar.rs:210-217`). The settled strategy names a cache and leaves this defect open under any cache design | `render_edits` loads through `load_record` and renders V2 and V3 through `fotella_edit::render`, under the cache contract below. The V3 pixel check waits on Q4 | P4-I3 | thumbnail pixels on V2 and V3 fixtures that pass Q13, plus an outside write and a save each producing a fresh render |
| Q12 | The `Deref` removal belonged to no increment, and nothing enforced the order in section 5 | `debug_assert!` in the deref at P4-I1. Consumers moved at P4-I2. Removal at P4-I2b. No `Deref for JournalEntry` in the tree as a P4-I6 precondition | Claude P4-I1 and P4-I2b; Codex P4-I2 | a debug-build test that derefs a two-member entry panics; `grep -rn 'Deref for JournalEntry' crates` prints nothing before P4-I6 opens |
| Q13 | The binding non-flat rule had no check, and no falsifier mentioned it. A flat fixture passes L-infinity and MAE under a one-pixel shift | A guard, `assert_non_flat`, runs on the fixture before any alignment-sensitive comparison. It measures gradient energy over the region under test: the mean absolute difference between neighbours, per axis, averaged over RGB the way the MAE is. It requires at least 1.0 for a lossless case and at least 2.0 for JPEG Q90, which clears the section 1 MAE bounds of 0.02 and 1.50, since a one-pixel shift along an axis produces an MAE equal to that axis's energy. These numbers are this document's derivation (inferred), and the review suggested the guard but no value. `write_png` scores 4/3 and 5/3 (`crates/fotella-app/tests/phase0_integrity_e2e.rs:71-73`), so it passes lossless and a JPEG case needs a steeper fixture | P4-I1 writes it for the Q4 case. Each later pixel test calls it. P4-I9 closes it | a flat fixture fails the guard; a one-pixel shift of a passing fixture fails the oracle; at P4-I9 every comparison in `editor_viewer_e2e.rs` is read for a guard call |
| Q14 | `Harness` carries open, `set_exposure`, key, menu exit, window close, trash, retry, discard and a few accessors (`crates/fotella-ui/src/gallery.rs:525-673`). The falsifiers in section 6, Q8, Q9 and Q10 need more, so P4-I2 could not start cleanly | Add methods to apply a Straighten, apply a crop, undo, Reset, read the saved record and reopen, plus a V3 accessor beside `record_is_v2_editable`, whose `float()` is V2 only (`crates/fotella-ui/src/gallery.rs:658-663,956-961`). Each sends the message a user's action sends. `flush_render` stays with P4-I9 as the reconciliation specifies | Codex, first commit of P4-I2 | the section 6 falsifier compiles and runs against them |
| Q15 | Library undo, redo and rotate are inert on V2 and V3, because `focus` uses the V1 load (`crates/fotella-ui/src/gallery.rs:3575,4706-4708,4826-4828`). Undo, redo and rotate return with no status text | They stay off in Phase 4 and say so: the status line names the render version. Lightbox undo is the route for V2 and V3. Library rotate on V3 would break section 6's rule in any case. A later increment may widen undo | Codex, P4-I2 | Harness: library undo on a V2 and a V3 photo reports the reason and writes nothing |
| Q16 | Text and Red-eye were switched off for V3 with no flag (section 8) | Both on for V3 at P4-I2, with stored values in the final frame. Text handles on V3 at P4-I6 | Codex, P4-I2 and P4-I6 | Harness: on a V3 fixture, place text and add a red-eye region, save, reopen, values byte-identical, a one-step undo each, and a pixel check against the tier 2 reference on a Q13 fixture. On a V2 fixture, both tools stay off |

**Thumbnail cache contract, P4-I3.** This restores the reconciliation's row 4(b) key, which the first revision had dropped. An outside write is possible because there is no cross-process lock (`crates/fotella-app/src/edits.rs:16-17`), and invalidate-on-save alone would leave its thumbnail stale. All of it is `inferred` until P4-I3's test exists. The cited facts are `verified`.

| Item | Rule | Rests on |
|---|---|---|
| Today | `ThumbLoader`'s pack holds unedited thumbnails, keyed by path, modified time and edge. Edits are applied afterwards in `render_edits`, outside any cache | `crates/fotella-app/src/thumbs.rs:1-23,189-199`, `crates/fotella-ui/src/loader.rs:325-329` |
| Scope | V2 and V3 records holding ops. V1 keeps its byte path and stays uncached. An empty record leaves the raw decode | `crates/fotella-ui/src/loader.rs:273-279` |
| Key | Photo path, photo modified time, edge, render version and the sidecar content hash | `crates/fotella-app/src/thumbs.rs:193`, `crates/fotella-app/src/edits.rs:11-13,466` |
| Hash cost | The sidecar is one file per folder and the store hashes all of it, so any write in a folder, including a metadata write, misses every rendered thumbnail in that folder. That is safe and never stale. Its cost is unmeasured. If P4-I3's budget check fails, the hash narrows to the bytes of the photo's own edit section, which still sees an outside write | `crates/fotella-app/src/edits.rs:452-468`, `crates/fotella-app/src/metadata.rs:266-271` |
| Reaching the hash | `EditStore` exposes no hash today. P4-I3 adds a defaulted method, and `Failing` forwards it in the same commit (section 11). A store with no hash returns none and is not cached | `crates/fotella-ui/src/edit.rs:50-71` |
| Location | In memory, least recently used, beside `render_edits` in `crates/fotella-ui/src/loader.rs`. The pack is excluded because it has no eviction, and every save would add an entry for good | `crates/fotella-app/src/thumbs.rs:6-7` |
| Invalidation | A save drops the photo's entries at the sites that already drop the grid thumbnail, and the hash catches everything else on the next request. An outside write is seen when the cell is next requested, and nothing watches the file | `crates/fotella-ui/src/gallery.rs:3654,3664-3671,4738,4842,5756` |
| Refused record | `load_record` failing still leaves the raw decode with no message, as section 4 records for an older build | `crates/fotella-ui/src/loader.rs:275` |

## 13. Open decisions

| Id | Question | Status | Recommendation |
|---|---|---|---|
| K1 | Do new edits produce V3, and when does `migrate_final_crop` run? | `ruled` | Open-and-edit-only is the Phase 4 gate. Migrate-on-save is deferred out of Phase 4 entirely, for the reasons in section 7. Option B, an empty RAW opening as an empty V3, is acceptable but late and severable, and is dropped if it threatens the gate |
| K2 | Does the grammar apply to V1, and is downgrade protection wanted? | `frozen by this document`, section 4 | Yes to V1. The refusal needs no new code in an older build: it comes from the header entry itself. Section 4 names what it leaves behind on thumbnails and in the message |
| K3 | Reset All on RAW V2: ops only, or the recipe too? | `frozen by this document`, section 9 | Ops only |
| K4 | Oracle metric and tolerance | settled, section 1, which now carries the thresholds with the reconciliation's section 5 as the authority | No further action. The reference gap is Q4 and the fixture guard is Q13 |
| K5 | Split `gallery.rs` first, or a serial UI lane? | `ruled` | Accept the serial lane and do not pre-split. The split removes conflicts only among the lane's own workers, and Kiro's own section 2 notes it does nothing between lanes. New features go in new submodules from P4-I4 as Kiro's table already plans. Correction: "12.7k lines" overstates the production risk. The file is 12,764 lines, with production at lines 1 to 7027, `#[cfg(test)]` at 7028 and `mod tests` from 7029, so 45 percent is tests (`wc -l`, `grep -n '^mod tests'`, verified). The colour-literal ban test uses `include_str!` on a named file list (`crates/fotella-ui/src/theme.rs:454-473`), so any future split must update that list in the same commit |
| K6 | Is TOML theme customisation in Phase 4? | `ruled`, and recorded as a schedule decision | Keep it in 1.0. "In 1.0, outside the Phase 4 gate" had no home: no work package mentions TOML customisation (a grep of the Phase 7 package for it and for themes prints nothing, and Phase 4's Reuse table omits it), and 1.0 is defined as Phases 1 to 4, 6A and 7 (`Prep/2026-10-31-Phase-Prep-Index.md:31`). The ratified vote adopts it (`docs/2026-10-15-Ratified-Design-and-Build-Plan.md:136`). The home is P4-I8b (section 16), Codex lane, after P4-I8, with its own gate outside `editor_viewer_e2e`. It needs its own price, since the package's 35.25 to 37.25 days was not shown to include it, and that price is still to be set. It needs a direct, pinned parser dependency: `toml` 0.8.23 is in `Cargo.lock:5501-5502` only as a transitive dependency, which can move under an unrelated update, and no direct entry exists in the root, UI or app manifests. P4-I8 builds tokens as plain runtime data so TOML loads into the same struct |

## 14. Typed form

P4-I1, P4-I2 and P4-I2b add these. Nothing below exists at this increment.

| Contract row | Rust item | Lane |
|---|---|---|
| section 3 | `record::JournalEntry`: private `members: Vec<Applied>`, `applied() -> &[Applied]`, `kinds() -> Vec<OpKind>`, transitional `Deref<Target = Applied>` asserting one member in debug builds, deleted at P4-I2b | Claude |
| section 3 | `EditStack::journal() -> &[JournalEntry]`, `redo_stack() -> &[JournalEntry]`, `set_journal(Vec<JournalEntry>)`, `set_redo(Vec<JournalEntry>)`. `set -> Result<Applied>` and `restore(&Applied)` are unchanged | Claude |
| section 3 | `sidecar::{GROUP_ENTRY_WORD, serialize_entry, parse_entries}`, replacing the per-line loop in `read_indexed_section` and `write_indexed_section` | Claude |
| section 4 | `sidecar::{JOURNAL_VERSION_KEY, JOURNAL_VERSION}` | Claude |
| section 5 | `undo` and `redo` returning `Result<Option<JournalEntry>>` on `EditStack`, `FloatStack` and `FinalCropStack` | Claude |
| section 10 | `set_group<I: IntoIterator<Item = Op>>(&mut self, ops: I) -> Result<Option<JournalEntry>>` on all three stacks; `EditError::InvalidGroup(&'static str)` | Claude |
| section 12 | Q1 to Q5, Q7 and Q10 in `version.rs`, `record.rs`, `render.rs`, `error.rs`, and `sidecar.rs` for Q3's read refusal and Q7's comment. `assert_non_flat` for Q13 in the edit crate's tests | Claude |
| section 12 | `Harness` methods for Q14. V3 branches for Q8, Q9, Q15 and Q16 | Codex |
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
| Kiro, P4-I0 brief | The UI uses the kind "to decide which controls to refresh" | Status text only. `history_step` always calls `sync_controls`, which re-learns on V1 and returns early on V2 and V3 | section 5 |
| Planner's K5 ruling, from Kiro's review | Colour-literal file list at `theme.rs:455-459` | The whole list, `crates/fotella-ui/src/theme.rs:454-473`, 12 files | section 13 |
| Kiro's review | `mod tests` from 7028 | `#[cfg(test)]` at 7028, `mod tests` at 7029 | section 13 |
| Work package | `auto_levels` at `op.rs:53` | `crates/fotella-edit/src/op.rs:52` | section 10 |

## 16. Amendments to the increment split

Kiro's table (groundwork section 2) stays the plan of record, with these changes. Increment ids P4-I1 to P4-I9 keep their meaning. Each row is `inferred` until its gate runs.

| Id | Deliverable | Lane | Position | Gate |
|---|---|---|---|---|
| P4-I1, added | Q3's extended refusal, Q4's geometry assertion and V2-order control, the deref assertion (Q12), `assert_non_flat` (Q13) | Claude | As Kiro's table | Kiro's gate, section 14's additions and the falsifiers of Q3, Q4, Q12 and Q13 |
| P4-I1b, conditional | V3 `FrameMap`: a public constructor from `StackRecord` with final-crop order, since today's struct holds crop before straighten | Claude | Between P4-I1 and P4-I2 if triggered | `to_original` round trips on a V3 record against the rendered frame, on a Q13 fixture, and V2 map output stays byte-identical |
| P4-I2, added | First commit: the Q14 Harness methods. Then Text and Red-eye on V3 (Q16), the library status text (Q15), and the six deref consumers moved to `kinds()` | Codex | As Kiro's table | Kiro's gate and the falsifiers of Q8, Q9, Q10, Q14, Q15 and Q16 |
| P4-I2b | Delete `Deref for JournalEntry` and its assertion | Claude | After the Codex commit that moves the consumers, before P4-I6 | `grep -n 'a.op.kind()' crates/fotella-ui/src/gallery.rs` prints nothing before it starts; `grep -rn 'Deref for JournalEntry' crates` prints nothing after; workspace compile |
| P4-I3, added | The thumbnail cache contract in section 12 | Codex | As Kiro's table | Kiro's gate and the falsifier of Q11 |
| P4-I4, amended | Kiro's gate drops its DPI case, per the deferral in section 1 | Codex | As Kiro's table | Zoom and pan state tests, rotation and crop cases |
| P4-I6, amended | Text handles on V3. Precondition: no `Deref for JournalEntry` in the tree | Codex | As Kiro's table, after P4-I2b | Kiro's gate and Q16's handle case |
| P4-I8b | TOML theme loader into P4-I8's token struct, with a direct pinned parser dependency. Price to be set | Codex | After P4-I8, inside 1.0, outside `editor_viewer_e2e` | Its own test: a valid file loads into the same struct as a preset, and a malformed or unknown file is refused with the active preset kept and the file untouched |
| Option B, severable | An empty RAW opens as an empty V3 at `crates/fotella-app/src/edits.rs:559,601` | Codex | Late. Dropped if it threatens the gate | `load_record` on a RAW-named photo with no sidecar returns an empty V3 with no decode |

**P4-I1b's trigger.** A V3 `FrameMap` is wanted only if a tool needing original-frame coordinates comes to V3. In the code today that is Retouch alone, and the render refusals in section 8 hold Retouch off with or without a map. So nothing in Phase 4 pulls the trigger, and P4-I2's tool list does not depend on it. The expected change to that list, Text and Red-eye turning on, comes from section 8's ruling. If the trigger is pulled, this row inserts a Claude increment between P4-I1 and P4-I2 and P4-I2's tool list is revised in the same commit as this document.

**Dependency edges that change.** Kiro's table says P4-I1 gates only the group parts of P4-I6, and that P4-I3 needs nothing from it. Two edges replace that. P4-I2 needs P4-I1, because `Candidate`'s return type uses `kinds()` and Q10 needs the new accessors. P4-I3's V3 pixel check needs P4-I1, because Q4 fixes its reference. P4-I3's V2 work can still start first. P4-I6 needs P4-I2b.

## 17. Gate result

P4-I0's gate is a row-by-row review against the code. It ran, and this revision closes what it found. Kiro reviewed `8dc4268` against `a619b15` with no cargo command. The record is `/Users/josh/.hermes/cache/scratch/fotella-p2p3/kiro-p4i0-review.log`, with a vault copy at `Areas/Work/Projects/Fotella/Prep/2026-11-04-P4-I0-Review-Kiro.md`. The copy's existence was checked, and its text was not compared to the log.

Kiro's tally of the first revision: 63 rows marked verified and 18 marked inferred. 58 of the 63 were sound as written, with 3 substantive misses and 2 citation nits, and 8 of the 11 section 12 rows were sound outright. All 9 distinct frozen decisions stood, 3 with caveats, and the compound entry form and grammar versioning were both found sound.

| Finding | Where closed |
|---|---|
| "Refresh is unconditional" true only for V1 | Sections 5, 15 |
| "Second reason" holds for V1 Reset All only | Section 9 |
| Undeclared departure from `version.rs:63-65` | Section 4, Q7 |
| Whole-file limit and shared reader citations | Section 4 |
| Q5 overstated; Q3 incomplete; Q6 without a lane; Q7 missing documents | Section 12 |
| Thumbnail row without a referent; key weakened against the reconciliation | Sections 1, 12 |
| Section 7 consequence misstated who is affected | Section 7 |
| Tier 3 kept while its only subject was deferred; oracle thresholds absent | Section 1 |
| Silent descope of Text and Red-eye on V3 | Sections 8, 10, Q16 |
| `Deref` removal unowned; its semantic break unrecorded | Sections 5, 16, Q12 |
| Non-flat rule without a check | Q13 |
| `Harness` methods unassigned, so P4-I2 could not start cleanly | Q14 |
| Library undo and rotate inert on V2 and V3 | Section 5, Q15 |
| "Deleted" imprecise in the compound-entry rule | Section 3 |
| Two grammar consequences unnamed | Section 4 |
| K1, K5 and K6 open, and K6 without a home | Sections 7, 13, 16 |

**Rulings recorded.** K1, K5 and K6 as the planner's, and Q4's scope as the review ruled it. Section 8's Text and Red-eye decision is settled from the code and was not left to the council.

**Where this revision departs from the review, on our own read.**

- The review says a V3 `FrameMap` would put red-eye and text handles on V3 and so changes the split. The code does not support that. Neither tool calls `original_at` or any frame map, and only Retouch does (section 8). The review's ranking of Q6 as the one defect that changes the split falls with it, and P4-I1b is conditional for that reason.
- The review says the older build's message blames an op value. That is true on V1. On V2 and V3 the fallback to `load` refuses first on the render version, so the line blames that (section 4). The review's point stands that the message never names a journal version.
- Q3 goes beyond the review: a journal or redo entry can reinstall a Retouch on undo, so the read refusal covers those entries as well.
- The sidecar hash the review offers as a key is folder-wide, which the review did not note. Section 12 keeps it as ruled and records the cost and the narrowing.
- Two line numbers corrected (section 15).

**Still not verified.** Any compile, thumbnail render cost, whether the Codex lane is one worker, and `increment7_budget.rs`, which Kiro did not read either. Q13's numeric thresholds are this document's derivation and no test has run them. P4-I1 should stop and report if the Q4 case shows they are wrong.
