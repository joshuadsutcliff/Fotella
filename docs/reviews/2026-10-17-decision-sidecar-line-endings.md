# Decision: Legacy sidecar line endings

Decided 2026-10-17 by council ballot. **Unanimous: option A** on all three votes (Fable, Sol, Argon).

## The decision

Always write CRLF for new content. Preserve an existing file's detected endings. The refinement Argon added,
which the vote adopted: treat zero-byte or zero-newline input as "no line ending detected" and default to
CRLF, and only preserve a detected ending when the input actually contains at least one newline. That keeps
the byte-exact round-trip invariant for every file already on disk while making a new file canonical.

## Why, and why cross-platform settled it

The legacy sidecar is a wire format owned by a Win32 binary. Its line ending is part of the format, not an OS
preference. Argon put the cross-platform argument directly: if a library travels between Linux, macOS and
Windows, including into the original the legacy photo manager, the output bytes must be deterministic and invariant to whichever
host first created the folder. Otherwise moving a drive, or syncing through Git or Syncthing, produces
mixed-ending churn, and a folder first initialised on Linux or macOS could hand the legacy photo manager a file it mishandles.

That rules out option B, host-native endings, despite it being the intuitive choice for a cross-platform
product.

## What was rejected

- **B, host-native endings.** Rejected because it makes the bytes depend on which machine created the folder,
  which is exactly the mobility case Josh has now made a product requirement.
- **C, always LF.** Rejected because it would make every file fotella creates diverge from the format's own
  canonical writer.
- **Preserving existing endings was kept, not changed.** It is what makes the lossless round-trip hold.

## The defect being fixed, precisely

Detection was "does the text contain CRLF". An empty or absent file therefore fell through to LF. So editing a
The legacy photo manager file was already correct, and only the create-from-nothing path was wrong. Narrower than it first
looked, and worth recording because the earlier report described it as if all output were LF.

## One test still worth running, not required for the decision

Nobody has verified whether the legacy photo manager 3.9 itself tolerates an LF sidecar, or rewrites or discards one. Argon judged
the decision can be made on the format's terms because emitting canonical CRLF costs nothing and removes the
risk entirely. The residual question is only about our PRESERVATION of a third-party LF file, when that folder
later meets the legacy photo manager. Testable on this machine, since the legacy photo manager runs under Wine and we already drive it.

## Raw ballots

### Fable

**VOTE: A, with one refinement to how "existing endings" is detected.**

**Reasoning for the item.** the legacy photo manager is the format's only external consumer, and every captured legacy-app-written file is CRLF. A file fotella creates should be indistinguishable from one the legacy photo manager created. That way the proven byte-identical roundtrip holds for created files as well as edited ones.

- **B:** The cross-platform constraint rules it out. The same folder travels between hosts, so a host-dependent rule gives files whose endings depend on where they were born, not what they are. Under Wine the "host" is macOS while the consumer is Windows, so B also fails the scenario you test with.
- **C:** It is host-independent, which is the right shape. But it picks the one constant that matches none of the observed fixtures. "Modern tooling prefers LF" doesn't apply to a hidden sidecar nobody opens in an editor.
- **Contrarian vote:** There isn't a good one. The obvious answer is obvious because the format has a single canonical writer.

**1. The legacy photo manager LF tolerance.** The decision does not depend on it.
- Writing CRLF carries zero interop risk whether or not the legacy photo manager tolerates LF, because CRLF is what the legacy photo manager itself writes.
- A tolerance test would only be needed to justify deviating to LF, and nothing argues for that. I would not gate the decision on it.
- The test I would require is a different one. Create a sidecar with fotella (CRLF, no leading blank line) and let the legacy photo manager rewrite the folder. Then confirm the fotella section survives and the file roundtrips byte-identically afterward. That is the acceptance test for this fix, and it closes the gap the same way criterion 1 was closed.
- Testing LF tolerance is optional curiosity. If you run it, record the result as a fact about the legacy photo manager, not as input to this decision.

**2. Cross-platform.** It argues for A, and it is the strongest argument against B.
- A file that crosses hosts must have host-independent bytes, which eliminates B outright.
- Between the two host-independent options, A matches the consumer and C does not.
- There is also one implementation hazard to deal with now. Git on a Windows checkout with autocrlf enabled will silently rewrite the CRLF fixtures and break the byte-identical tests on that machine. Mark the fixture files and any golden output as binary or `-text` in `.gitattributes` before anyone clones on Windows.

**3. Preservation.** It stays. It is what makes editing a the legacy photo manager file lossless, and dropping it would re-open criterion 1. Change only the detection rule, which is where the actual defect lives.
- Today the rule is "LF unless CRLF is present", so empty, absent, and single-line-no-newline inputs fall to LF.
- Flip it to "CRLF unless the file demonstrably contains a bare LF not preceded by CR". That makes CRLF the default and preserves LF only when a file is actually LF.
- Add three test cases:
  - Parsing an empty string and then writing yields CRLF.
  - Creating from an absent file yields CRLF with no leading blank line.
  - A synthetic LF-only fixture roundtrips as LF.
- The stray blank line at the top is a separate serialization bug. Fix it in the same change, but do not fold it into the endings logic.

VERDICT: A

### Sol

Code blocks (obviously)
- Sentence fragments in bullets (efficient, expected)
- Strong opinions stated flat ("This is wrong." is fine. "This is wrong!" is not.)

## Interaction with the mechanical hook

`prose-style-guard.sh` catches: em dashes, filler intensifiers, corporate verbs, hedging qualifiers, throat-clearing, performed enthusiasm, nominalization. Those are hard patterns with regex signatures.

This skill covers everything the hook cannot mechanically detect: structural rhetoric, paragraph-level patterns, rhythm problems, setup/payoff constructions, and the general "sounds like a language model" quality.

Together: the hook is the floor (mechanical, unforgeable), the skill is the ceiling (behavioral, aspirational). The hook fires on Write/Edit; this skill shapes the writing before the hook ever needs to catch something.

hook: PostToolUse
hook: PostToolUse Completed
codex
1. I infer CRLF is the format’s de facto canonical serialization from every observed legacy-app-written fixture. New sidecars should use CRLF; lines added to an existing sidecar should inherit that file’s detected ending.

2. The legacy photo manager’s LF tolerance test is useful compatibility evidence, but it is not required before deciding. A successful test would show tolerance, while the canonical-writer evidence would still favor CRLF.

3. Cross-platform use strengthens A because portable sidecars need one format convention independent of the current host. Host-native behavior would make identical operations produce different bytes.

4. Existing-ending preservation should stay. Rewriting an LF file to CRLF would weaken the proven lossless behavior and create unnecessary diffs.

VERDICT: A
hook: Stop
hook: Stop Completed
tokens used
18,343
1. I infer CRLF is the format’s de facto canonical serialization from every observed legacy-app-written fixture. New sidecars should use CRLF; lines added to an existing sidecar should inherit that file’s detected ending.

2. The legacy photo manager’s LF tolerance test is useful compatibility evidence, but it is not required before deciding. A successful test would show tolerance, while the canonical-writer evidence would still favor CRLF.

3. Cross-platform use strengthens A because portable sidecars need one format convention independent of the current host. Host-native behavior would make identical operations produce different bytes.

4. Existing-ending preservation should stay. Rewriting an LF file to CRLF would weaken the proven lossless behavior and create unnecessary diffs.

VERDICT: A
=== exit=0 ===
DONE

### Argon

---
type: ballot
date: 2026-10-17
---

# Council Ballot: Legacy Sidecar Line Ending Policy

## Vote and Reasoning

**VERDICT: A**

### Rationale for Option A (and Elimination of the Blank Line Defect)
The legacy sidecar is a wire format owned by a legacy Win32 binary, not a general-purpose user text configuration file, so its line ending is part of the format specification rather than an OS preference. Changing the empty-string fallback in line-ending detection from LF to CRLF (and stripping the stray leading blank line on creation) aligns parsed-empty documents with `LosslessIni::new()`, guarantees that every newly created sidecar is byte-compatible with the legacy photo manager 3.9, and keeps Existing-File Preservation intact.

---

## Specific Questions

### 1. Does the answer change if we cannot know whether the legacy photo manager tolerates LF?
No: the decision can be made on the format's own terms because emitting canonical CRLF costs zero engineering effort and eliminates all risk of Win32 INI parser quirks (`GetPrivateProfileString` or custom C++ line readers failing on bare LF), though running a 30-second Wine test with an LF sidecar is still worthwhile to verify whether `fotella`'s *preservation* of third-party LF files is safe when that folder later touches the legacy photo manager.

### 2. Does the answer change because the product is cross-platform?
Yes, cross-platform mobility specifically disqualifies Option B and argues directly for Option A: if a library travels between Linux, macOS, and Windows (including original the legacy photo manager), the output bytes must be deterministic and invariant to the host OS that first created the folder, otherwise moving a drive across machines or syncing via Git/Syncthing produces mixed-ending churn and risks breaking the legacy photo manager on folders first initialized on Linux or macOS.

### 3. Should existing-file line-ending preservation change or stay?
It should stay, with one sharp boundary: preserve detected LF or CRLF when at least one newline exists in the input so the byte-exact round-trip invariant holds for every existing file on disk, but treat a zero-newline or zero-byte input as "no line ending detected" and default to CRLF rather than falling through to LF.

