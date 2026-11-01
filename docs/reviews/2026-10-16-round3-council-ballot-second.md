# fotella round 3 council ballot, second pass

Cast 2026-10-16. The first ballot split on round 4 scope. This pass put a revised proposition to the same
three voters: gate round 4 behind trust checks 1 through 3 as entry criteria, then build one editing-to-export
vertical slice, and fix the prune hazard as an entry item.

## Amendment applied after the vote

Fable voted DISAGREE on Item B as first written, on the ground that B listed the prune-on-unmounted-root guard
among checks 4 to 8 that "carry as work items, not as blockers," while Item C made that same fix an entry item.
The two items contradicted each other. Fable named the edit that would flip it: strike the prune guard from B's
non-blocking list and put it under C. That edit is applied to the ballot below. The contradiction was real and
is exactly the kind of ambiguity a ballot exists to catch, so it is recorded rather than quietly corrected.

## Tally on the amended ballot

| Voter | Reached by | Item A | Item B, amended | Item C |
|---|---|---|---|---|
| Fable | `/advisor-proxy` | AGREE | AGREE by its own stated condition | AGREE |
| Sol | `gpt-5.6-sol`, high effort | AGREE | AGREE | AGREE |
| Argon | Gemini web chat | AGREE | AGREE | AGREE |

**Unanimous on all three items.** Fable's AGREE on B is by the flip condition it stated in its own ballot,
not a fresh round trip. That is a commitment rather than a confirmation, and it is recorded as such.

## The agreed round 4 shape

Round 4 opens with entry criteria, and no build work starts until they pass:

1. A real legacy-app-written legacy sidecar fixture round-trips losslessly, including a `[fotella.edit:<file>]`
   section that survives the legacy photo manager touching the file.
2. EXIF orientation is handled in `fotella-image` and `fotella-thumb`, not in an app-level helper.
3. The round 3 performance numbers reproduce on the host, cold and warm, with a cache-staleness probe.
4. Item C: `prune_missing` and `prune_to_paths` refuse or skip when a catalog root is unavailable or the
   scanned set is empty.

Then one editing-to-export vertical slice. Checks 4, 5, 7 and 8 carry as round 4 work items, not blockers.

## Open risk on check 1, raised by Fable and not resolvable in the repo

Check 1 requires running the legacy photo manager to confirm the `[fotella.edit:<file>]` section survives the legacy photo manager touching the
file. The legacy photo manager is discontinued. If no working install is reachable, check 1 can never be satisfied and round 4
is permanently gated on it. A Windows host or VM with the legacy photo manager 3.9 would satisfy it. This is a question for
Josh, not for the council: either a the legacy photo manager install is made reachable, or check 1 is redefined to drop the
legacy-app-touches-the-file step and keep the byte-compare.

## Raw ballots

### Fable

**Ballot**

**ITEM A: AGREE.** The build is clean, 96 tests pass, lint is clean, and the round is committed at 86899b7. The one confirmed defect, prune having no root guard, is carved out explicitly as an entry item in C, so the round is accepted with that hazard named rather than buried.

**ITEM B: DISAGREE as written.** B contradicts Item C. B lists the "prune-on-unmounted-root guard" among checks 4–8 that "carry as round 4 work items, not as blockers." C makes that same fix an entry item. Two voters will read that two ways and the ballot reopens.
- **Flip:** strike the prune guard from B's non-blocking list and restate it as "checks 4, 5, 7, 8 carry as work items; the prune guard is governed by Item C." With that one edit I would AGREE. Gating on checks 1–3 and then building one vertical slice is the right shape.

**ITEM C: AGREE.** The coordinator verified against source that the guard is absent. Refusing or skipping when a root is unavailable or the scanned set is empty covers the catastrophic case, where an unmounted drive wipes every catalogue entry under that root.

**Feasibility check on check 1 (not a vote changer).** Check 1 says the fixture must survive "the legacy photo manager touching the file," which literally requires running the legacy photo manager. The legacy photo manager is discontinued. Confirm a working install exists before making this an entry criterion; a Windows host is fine. If no the legacy photo manager binary is reachable, check 1 can never be satisfied and B becomes a permanent block. If one exists, no change is needed.

### Sol

ITEM A: **AGREE.** Round 3 met its stated delivery scope and should stand.

ITEM B: **AGREE.** The revised entry criteria resolve the trust gaps before implementation, while one vertical slice keeps Round 4 bounded and testable.

ITEM C: **AGREE.** An unavailable root or empty scan is insufficient evidence for deletion, so both prune paths must fail safely.
hook: Stop
hook: Stop Completed
tokens used
10,151
ITEM A: **AGREE.** Round 3 met its stated delivery scope and should stand.

ITEM B: **AGREE.** The revised entry criteria resolve the trust gaps before implementation, while one vertical slice keeps Round 4 bounded and testable.

ITEM C: **AGREE.** An unavailable root or empty scan is insufficient evidence for deletion, so both prune paths must fail safely.

### Argon

---
type: ballot
date: 2026-10-16
---

# Second Ballot: Revised Round 3 and Round 4 Proposition

## ITEM A: Accept the Round 3 Outcome as Delivered
**VOTE: AGREE**
With the architectural fork (EXIF orientation bypass), real legacy sidecar fixture validation, and benchmark reproduction formally promoted to blocking entry gates before any Round 4 feature work begins, accepting the committed Round 3 baseline is safe and keeps the workspace moving forward.

## ITEM B: Revised Round 4 Entry Criteria and Single Vertical-Slice Scope
**VOTE: AGREE**
Gating Round 4 behind real legacy sidecar round-tripping (including the legacy photo manager preservation of `[fotella.edit:<file>]`), canonical EXIF orientation in `fotella-image` and `fotella-thumb`, and verified host benchmarks resolves every foundational risk while narrowing build scope to one end-to-end editing-to-export vertical slice.

## ITEM C: Prune Hazard Fix as a Round 4 Entry Item
**VOTE: AGREE**
Requiring `prune_missing` and `prune_to_paths` to abort or skip when a catalog root is unmounted or yields an empty scan set prevents catastrophic index wipeouts on disconnected drives and belongs in the entry gate before further catalog operations rely on pruning.

