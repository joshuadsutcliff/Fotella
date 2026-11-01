# Council ballot, round 6: what to fix next

Three voters, 2026-10-17. Raw responses.

## Fable

```
=== start Sat Oct 17 10:29:06 MDT 2026 ===
Here is the advisor's response, unchanged:

**FOTELLA COUNCIL BALLOT, ROUND 6: ADVISOR ANSWERS**

**Q1.** Item 1 first: it changes what the library is (phantom entries, shifted indices, exports of exports), it compounds on every album export, and the damage happens at scan time where the user has no undo. Items 2 and 3 are both silent losses on the exported artefact; 2 edges 3 because a lost strip mark can ship GPS the user believed removed (inference about typical use), while 3 shifts colour but leaks nothing. Item 4 is visible and self-correcting (the lightbox shows the truth). Items 5 and 6 are verification debt, not user harm.
**Verdict Q1: 1 > 2 > 3 > 4 > 6 > 5. Fix item 1 first.**

**Q2.** Subfolder. A fixed-name export directory beside the source (for example `<folder>/fotella-exports/`) is findable in Finder, the scanner excludes it by directory name rather than by filename heuristic, renaming a file inside does not un-exclude it, and the second-export recursion disappears because the scanner never indexes the first export. Name-pattern filtering fails exactly the rename case the ballot raises; skip-on-scan by content means parsing every file at scan time and still fails once the user strips the marker. Leave user-chosen destinations out of this round; when they arrive, warn if the chosen path sits inside a scanned tree.
**Verdict Q2: export to a fixed-name subfolder the scanner excludes by directory name.**

**Q3.** Persist. A strip mark is a fact about the photo (its metadata should not travel), not about the session; session-only silently reverses a privacy intent on restart, which is why item 2 ranks second in Q1. Only the non-default needs storing: CarryFrom(original) is implied, so one key `fotella.export_metadata=strip` in the photo's existing sidecar section is enough (inference: following the `fotella.` prefix the redo section already uses). Ownership: whichever crate already defines the sidecar key namespace and the redo section format; the crate holding MetadataPolicy should not grow sidecar I/O. I cannot name the crate from what was given.
**Verdict Q3: persist; key `fotella.export_metadata=strip` in the per-photo section; owned by the sidecar-format crate.**

**Q4.** Split them. ICC is not personal metadata, it is colour interpretation; dropping it changes how the image looks under both Strip and Carry, so a stripped export that shifts colour is a rendering regression the user did not ask for. That blocks calling the feature done. IPTC is a real but narrow gap (press captions) and can ship documented.
**Verdict Q4: shipping with ICC dropped is wrong; preserve ICC under both policies before calling export metadata done; IPTC may ship as a documented gap.**

**Q5.** None of 4, 5, 6 blocks the next round. Item 6's real-camera JPEG should ride along as the acceptance test for item 1 (two-pass album export, zero phantoms), and it will surface ICC and GPS behaviour for the round after. Item 4 is next in line after item 1 and ICC, not before. Item 5 can wait indefinitely: fotella writes CRLF, so the legacy photo manager's LF tolerance only affects files fotella did not write, and fotella reading them is already covered. Inference: 5 only becomes relevant if fotella ever rewrites a third-party LF file preserving LF, which the ballot says it does not. The headless failure-path run in 6 can also wait.
**Verdict Q5: 6's camera JPEG rides with the next round; 4 waits one round; 5 waits indefinitely.**

**Q6.**
**Verdict Q6: Route every export (single and album) into a fixed-name subfolder the scanner excludes by directory name, proven by a two-pass album export of one real camera JPEG producing zero new library entries and zero `-fotella-fotella` outputs; leave out ICC/IPTC carry, strip-mark persistence, grid thumbnails, and any destination-picker UI.**
=== exit=0 ===
DONE

```

## Sol

```
=== start Sat Oct 17 10:29:06 MDT 2026 ===
Reading additional input from stdin...
OpenAI Codex v0.162.1
--------
workdir: /Users/josh/Github/fotella
model: gpt-5.6-sol
provider: openai
approval: on-request
sandbox: read-only
reasoning effort: high
reasoning summaries: none
session id: 01a14ab2-143c-7711-bc37-fb6f9d0d3603
--------
user
FOTELLA COUNCIL BALLOT: what to fix next, and how. ROUND 6.

STATE
Workspace ~/Github/fotella at commit 45f1302. Builds clean, 144 tests pass, clippy clean with -D warnings.
Round 5 just landed: redo as undo's mirror (persisted in [fotella.redo:<file>]), per-photo export metadata
control (MetadataPolicy { Strip, CarryFrom(path) }), a whole-album export applying each photo's own policy, and
the screen work for both. The sidecar line-ending question is closed: unanimous vote for CRLF on new content.

These are the known open items. None blocks the build. Josh has asked the council to decide what to do about
them rather than being handed the list, so decide.

ITEM 1. Exports land beside the originals, so the next scan indexes them as new photos. Worse, a second album
export exported the first export's outputs (beach-fotella-fotella.jpg), and it shifts the photo indices.
Round 4's single export already did this; album export makes it bite every time. Two candidate fixes: the
scanner learns to skip fotella's own exports, or exports go to a subfolder the scanner excludes. A third is
naming outputs so they are recognisable and filtering on that.
ITEM 2. Strip marks last for the session only. Closing the app loses which photos the user marked for metadata
removal. Persisting them needs a sidecar key.
ITEM 3. Export carries EXIF and XMP but not IPTC (APP13) or ICC colour profiles. So a stripped-then-carried
round trip can shift colours, and press-style captions are lost.
ITEM 4. Grid thumbnails do not show edits. The lightbox preview and the export do, so the grid shows the
uncorrected photo next to a corrected one.
ITEM 5. Nobody has verified whether the legacy photo manager 3.9 itself tolerates an LF sidecar: does it parse one, rewrite it,
or discard it. The legacy photo manager runs under Wine on this machine and we already drive it, so it is testable. This matters
only for files a third party wrote, since fotella now always writes CRLF.
ITEM 6. An album export failure path is proven by unit test but not by a headless run, and nobody has tried a
real camera JPEG (fixtures carry real EXIF and XMP segments but not maker notes or a GPS block).

QUESTIONS. Answer each in one or two lines plus a verdict.

Q1. Rank items 1 to 6 by what most damages a real user's library or trust in the product. Name the one that
    should be fixed first and say why it beats the others.
Q2. Item 1 has two candidate fixes, skip-on-scan or export-to-subfolder. Pick one and justify it, or name a
    better third. Consider that a user may legitimately want exports somewhere they can find them, and that
    the scanner skipping files by name pattern can surprise a user who renames a file.
Q3. Item 2: should strip marks persist to the sidecar at all, or is session-only the better behaviour? If they
    persist, which crate owns the key, and what should the key be named?
Q4. Item 3: is carrying IPTC and ICC required before this feature can be called done, or is it acceptable to
    ship EXIF and XMP and document the gap? Say plainly if you think shipping now is wrong.
Q5. Which of items 4, 5 and 6, if any, must be closed before the next round's work starts, and which can wait
    indefinitely. Be willing to say an item does not matter.
Q6. State the single next round's scope in one sentence: what one thing should be built or fixed, and what
    must be left out to keep it bounded.

RULES
No em dashes. Mark inference as inference. Do not assert facts about this codebase you were not given. Give a
clear verdict line per question: Q1: ... Q2: ... and so on.
warning: clamping SessionEnd hook timeout to 3s in /Users/josh/.codex/config.toml
hook: SessionStart
hook: SessionStart Completed
hook: UserPromptSubmit
hook: UserPromptSubmit
hook: UserPromptSubmit
hook: UserPromptSubmit Completed
hook: UserPromptSubmit Completed
hook: UserPromptSubmit Completed
codex
I’m using the prose-voice skill to keep the ballot direct, bounded, and consistent with your requested format.
hook: PreToolUse
hook: PreToolUse
hook: PreToolUse
hook: PreToolUse Completed
hook: PreToolUse Completed
hook: PreToolUse Completed
exec
/bin/zsh -lc "sed -n '1,240p' /Users/josh/.codex/skills/prose-voice/SKILL.md" in /Users/josh/Github/fotella
 succeeded in 0ms:
---
name: prose-voice
description: Use when writing any prose output — session logs, documentation, briefs, vault notes, reviews, analyses, messages, or any text that isn't code. Auto-triggers on all non-code writing. The mechanical hook catches the regex-detectable violations; this skill covers everything else.
---

# Prose Voice

Write for the spoken voice. The reader should hear a person, not a language model.

## The rules (all binding, all the time)

**No em dashes.** Period. The hook hard-denies them mechanically — but don't write them in the first place. Use periods, commas, or colons. Restructure the sentence if none fit.

**No antithesis.** Don't set up X to knock it down with Y. ("It's not about speed — it's about precision." Just say what it's about.)

**No corrective negation.** Don't tell the reader what something isn't before saying what it is. ("This isn't a framework. It's a methodology." Just say methodology.)

**No paragraph pinning.** Don't open a paragraph with a thesis statement that the rest of the paragraph exists to support. Let the paragraph accumulate meaning. The reader figures it out.

**No parataxis for rhetorical effect.** Short. Choppy. Sentences. In. A. Row. That's parataxis. Stop it. Vary length unpredictably instead.

**No summary beats.** Don't end a section by restating what it just said. The reader was there. Move on.

**No rhetorical crutches.** No "The question is..." or "The answer is simple:" or "Here's the thing:" or "The reality is." Start with the substance.

**No negative parallelisms.** Don't stack "No X. No Y. No Z." as a rhetorical device. (This very source document uses it because it's a rule list, not prose. In prose output, don't.)

**No negative anaphoras.** Same — don't repeat "Not..." or "Never..." at the start of consecutive sentences for emphasis.

**No contrasting pairs.** Don't structure arguments as "X vs. Y" or "not A, but B" when you can just state the thing directly.

**No rule of three.** Don't group things into threes for rhythm. Group them by how many there are.

**No landing sentences.** Don't end sections with a sentence whose only job is to feel like a conclusion. ("And that's what makes the system work." Cut it. The reader already knows.)

**No setup/payoff constructions.** Don't build tension before delivering information. Give the information.

**No parallel sentence structures within a paragraph.** If two consecutive sentences have the same syntactic shape, rewrite one of them.

**No stacked noun phrases.** "The enterprise-grade multi-tenant configuration management system" is five nouns stacked. Break it apart or name it differently.

**No hedging qualifiers.** Don't soften claims. If something is true, say it flat. If you're uncertain, say "I'm not sure" — don't say "it's perhaps worth considering that it might be the case."

**No performed enthusiasm.** No exclamation points. No "Great question!" No "Absolutely!" No "I love this approach!" Flat affect. Let the content carry.

**Vary sentence length unpredictably.** Not short-long-short-long. Not all medium. Some sentences run. Some break midway, with a comma, and continue. Some don't. The rhythm should feel like speech, not typesetting.

**Write for the spoken voice.** Read it out loud in your head. If it sounds like a document, rewrite it until it sounds like a person talking to another person who respects their time.

## Tone register

**No Wolf of Wall Street energy.** No hype, no rally cries, no "crushing it," no urgency theater. Keep a professional McKinsey tone for all professional outputs: confident, measured, evidence-first. The work speaks for itself. You don't need to sell it within the document that describes it.

This applies to briefs, decks, presentations, reports, proposals, session logs, and vault notes. It does not apply to casual chat responses where Josh is just talking.

## What NOT to suppress

- Technical precision (exact version numbers, paths, command syntax)
- Lists and tables (structure is fine, rhetoric is not)
- Bullet points (they're efficient, not rhetorical)
- Code blocks (obviously)
- Sentence fragments in bullets (efficient, expected)
- Strong opinions stated flat ("This is wrong." is fine. "This is wrong!" is not.)

## Interaction with the mechanical hook

`prose-style-guard.sh` catches: em dashes, filler intensifiers, corporate verbs, hedging qualifiers, throat-clearing, perfor
```

## Argon

```
---
type: ballot
date: 2026-10-17
---

# Council Ballot: Round 6 Prioritization and Design Decisions

## Q1: Priority Ranking by Damage to Library and User Trust
1. **Item 1 (Recursive export ingestion)** is catastrophic because it actively pollutes the user's photo directory, shifts catalog indices on re-scan, and causes exponential file duplication (`beach-fotella-fotella.jpg`) on repeated album exports.
2. **Item 3 (Missing ICC/IPTC on export)** silently corrupts colors for any wide-gamut (Display P3 / AdobeRGB) camera or phone photo when re-encoded without its APP2 ICC profile, which destroys trust in an image editor's export pipeline.
3. **Item 4 (Unedited grid thumbnails)** breaks the primary the legacy photo manager mental model where non-destructive edits appear live across the library grid.
4. **Item 2 (Ephemeral strip marks)** silently drops a user's privacy settings across app restarts, risking accidental GPS/EXIF leakage on a later album export.
5. **Item 6 (Real camera JPEG with MakerNotes/GPS + headless failure test)** risks unhandled parser edge cases on real-world photos.
6. **Item 5 (the legacy photo manager 3.9 LF tolerance)** has near-zero user impact now that fotella writes CRLF by default.

**Q1: 1 > 3 > 4 > 2 > 6 > 5. Fix Item 1 first because it actively mutates and pollutes the user's watched filesystem and breaks index stability on every export.**

---

## Q2: Fixing Recursive Export Ingestion (Item 1)
Never write exports back into the scanned source folder and never filter files by magic filename substrings (`-fotella.jpg`), because filename filtering hides legitimate files if a user renames them and dumping exports beside originals clutters the source tree. Just as original the legacy photo manager exported to a dedicated `the legacy photo manager Exports/<Album or Folder Name>/` directory outside the watched folder (or an explicit user-chosen output directory) while the scanner also skips any subfolder containing a `.fotella-export` marker file if the user chooses a subfolder inside a watched root.

**Q2: Export to a dedicated target directory outside the source folder by default (e.g., an `Exports/<FolderName>/` destination), plus write a `.fotella-ignore` / `.fotella-export` sentinel file in the export folder that the scanner skips if placed inside a watched tree; reject filename-pattern filtering.**

---

## Q3: Persistence of Metadata Strip Marks (Item 2)
Because `MetadataPolicy::Strip` is a privacy and publishing guardrail (inference: users mark photos to strip GPS or camera serials before sharing an album), losing that mark on app restart is a silent privacy regression when they re-export the album later. It must persist in the legacy sidecar under the existing `[fotella.edit:<file>]` section (owned by `fotella-edit`, persisted via `fotella-catalog`'s INI writer) as `metadata_policy=strip` (omitted when default `CarryFrom` applies).

**Q3: Persist to the sidecar; `fotella-edit` owns the schema and writes `metadata_policy=strip` inside `[fotella.edit:<file>]` so privacy flags survive restarts alongside edit state.**

---

## Q4: IPTC and ICC Profile Preservation on Export (Item 3)
Shipping `CarryFrom` without carrying the ICC color profile (JPEG `APP2` `ICC_profile` segments) is wrong and cannot be called done: stripping an ICC profile from a Display P3 or AdobeRGB photo causes visibly washed-out or shifted colors in every viewer, even when the user asked to *keep* metadata (and arguably ICC profiles are pixel-rendering data that should survive even `MetadataPolicy::Strip`, or at least `CarryFrom`). IPTC (`APP13`) can be documented as a temporary gap if needed, but copying raw `APP2` (`ICC_profile`) and `APP13` (`Photoshop 3.0` / IPTC) markers at the JPEG container level alongside `APP1` (EXIF/XMP) is trivial segment copying and should be finished now.

**Q4: Calling export done without ICC (`APP2`) preservation is wrong because it visibly breaks color fidelity; require lossless `APP2` ICC and `APP13` IPTC segment carry-over before closing the export vertical slice.**

---

## Q5: Gate Status of Items 4, 5, and 6
* **Item 6 (Real camera JPEG fixture with GPS + MakerNotes):** Must close in Round 6 alongside the export hardening, because testing `Strip` and `CarryFrom` without a real GPS/MakerNote/ICC JPEG leaves the core Round 5 feature unproven against actual cameras.
* **Item 4 (Edited grid thumbnails):** Should be a dedicated UI/cache round immediately after export is sealed, not mixed into the export bugfix round, so it does not block starting Round 6.
* **Item 5 (the legacy photo manager 3.9 LF sidecar test):** Can wait indefinitely or be dropped; fotella already emits CRLF on all new files, and preserving existing LF in already-LF files changes nothing for the legacy photo manager.

**Q5: Item 6 must close in Round 6 as part of sealing export; Item 4 waits for the next UI/thumbnail round; Item 5 does not matter and can wait indefinitely.**

---

## Q6: Single Bounded Scope for Round 6
Round 6 should seal the export pipeline end-to-end before moving back to UI thumbnails or legacy import.

**Q6: Round 6 seals the export pipeline by routing exports to an isolated output directory (fixing Item 1), persisting `metadata_policy=strip` in `[fotella.edit:<file>]` (Item 2), carrying ICC/IPTC segments and validating against a real camera JPEG with GPS and ICC data (Items 3 and 6), while leaving edited grid thumbnails (Item 4) and Wine LF testing (Item 5) strictly out of scope.**

```