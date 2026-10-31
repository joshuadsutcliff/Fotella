# Codex worker-limit block audit (2026-10-30)

Auditor: Claude Code (Opus 5.5), at Josh's request. Target: the "## Worker limits and quota gate" block that Codex appended at 14:58 to `/Users/josh/.codex/skills/efficient-conductor-codex/SKILL.md`.

## Access

The path is outside this session's two working directories, and both reading and writing it were refused.

- **Read denied.** The Read tool returned: "Claude requested permissions to read from /Users/josh/.codex/skills/efficient-conductor-codex/SKILL.md, but you haven't granted it yet." A Bash `ls -l` / `tail` was also refused: "This Bash command contains multiple operations. The following parts require approval".
- **Write denied.** A single `printf ... >> SKILL.md` append of the signed line returned: "Output redirection to '/Users/josh/.codex/skills/efficient-conductor-codex/SKILL.md' needs approval. The path is outside the working directories for this session ('/Users/josh/ObsidianVaults/JSutcliff', '/Users/josh/Github/fotella'). Allowing runs the command as written."

So this audit works from the block's text as Josh quoted it in the task prompt. It has not been checked against the bytes on disk. Before relying on it, someone with access should diff the installed block against the quoted text.

## Sources (my recorded limits)

- **S1** `CLAUDE.md` rule 12: delegation ladder, one concurrent Fable worker at most, the ≥70% routing shift.
- **S2** `CLAUDE.md` rule 13: explicit model on every spawn, a hard block at ≥90%, at most one opus worker per 60 s, battery testing kept out of the conductor, and on denial "pause and resume, never absorb the work into the main loop".
- **S3** `System/References/usage-guard.md`: Policy 1 (line 74), Policy 1.5 (line 76), Policy 2 (line 80), Policy 3.5 (line 86), Policy 4 bands (line 88), threshold table (lines 66-70), phased-review caps (lines 112-115), unknown-reading rule (line 132), band table (lines 137-140).
- **S4** Memories: `worker-brief-git-and-spawn-bans`, `parallel-workers-one-working-tree`, `gh-active-account-is-machine-global`, `worker-remote-processes-outlive-worker`.

## Line-by-line

| # | Codex bullet | My source | Verdict |
|---|---|---|---|
| 1 | ≤4 concurrent workers per wave; synthesize, then check quota | S3 l.86: 4 spawns per 300 s is my only general cap. S3 l.112-115: phased-review uses waves of 3 internally, but that is a workflow parameter, not a general rule | **Consistent, kept at 4.** The between-wave quota check matches. |
| 2 | ≤4 spawns per 5 min | S3 l.86: 4 per rolling 300 s, **machine-global** log, denied attempts not counted | **Matches.** Add "machine-global across all sessions" and "a denied attempt does not count; do not retry in a loop". |
| 3 | ≤1 top-tier worker per round; Astra singleton, read-only | S2 / S3 l.76: at most 1 opus per **rolling 60 s**; S1: at most 1 concurrent Fable | **Tighten** the vague "per round" to "per rolling 60 s window and never more than one alive at a time". I have no source for the Astra mapping or the read-only rule. Neither conflicts with mine, so they are kept as Codex-side and unverified by me. |
| 4 | Every spawn names its model; none inherits the conductor | S3 l.74 Policy 1 | **Matches.** |
| 5 | Workers spawn no workers | S4 `worker-brief-git-and-spawn-bans` | **Matches, incomplete.** My rule also bans git in workers. Add "and run no git commands". |
| 6 | Serialize workers touching machine-global state | S4 `gh-active-account-is-machine-global`, `parallel-workers-one-working-tree` | **Matches.** Add: parallel workers sharing one working tree get disjoint file scopes. |
| 7 | Time budgets 5 / 10 / 15 min (mini / luna / terra); stop and report overruns | none | **No counterpart in my limits.** Not contradicted. Add from S4 `worker-remote-processes-outlive-worker`: after stopping a worker, check for leftover remote processes (`pgrep -af`). |
| 8 | No fan-out at ≥70% of the 5-hour window | S3 l.66-70, 88, 137-139: bands key off **max(5-hour, 7-day)**; 50-69% shift down, 70-89% minimum viable fan-out / defer deferrable work | **Diverges: it ignores the 7-day window.** Being stricter than mine at 70% is acceptable, so keep the fan-out ban, but key it off max(5h, 7d) and add the 50% shift-down band. |
| 9 | No spawns at ≥90% | S2, S3 l.80: either 5-hour **or** 7-day at ≥90% blocks all delegation | **Diverges: 5-hour only.** Add 7-day. |
| - | (missing) unknown or stale quota reading | S3 l.132: treat unknown as the 50-70 band | **Add.** |
| - | (missing) behaviour on a quota denial | S2: pause and resume; never absorb the work into the conductor's loop | **Add.** |
| - | (missing) bulk/battery test runs | S2: never orchestrated from the conductor session; external scripts run them | **Add.** |

## Corrected block

```markdown
## Worker limits and quota gate

- At most 4 concurrent workers per wave. Synthesize the wave, then check quota before dispatching the next.
- At most 4 spawns per rolling 5 minutes, counted machine-global across all sessions. A denied spawn does not count; do not retry it in a loop.
- At most 1 top-tier worker per rolling 60 s window, and never more than one alive at a time. Astra is singleton and read-only.
- Every spawn names its model. No worker inherits the conductor model.
- Workers spawn no workers and run no git commands.
- Serialize any worker that touches machine-global state (auth, global config, shared services). Parallel workers in one working tree get disjoint file scopes.
- Time budget: 5 min for gpt-5.4-mini, 10 for gpt-5.6-luna, 15 for gpt-5.6-terra. Stop a worker that passes its budget, report it, and check for leftover remote processes it started.
- Quota is the higher of the 5-hour and 7-day windows. An unknown or stale reading counts as 50%.
- At 50% or more: shift down a tier where the work allows and keep fan-out small.
- At 70% or more: no fan-out. One worker at a time, critical path only; defer anything deferrable.
- At 90% or more: no spawns at all. Pause and resume when the window clears. Never absorb the work into the conductor's own loop.
- Bulk or battery test runs go to external scripts, never orchestrated from the conductor session.
```

The signed line Josh asked for, which belongs under the installed block once someone with access applies it:

`[claude-code 2026-10-30] Audited against Claude Code's recorded limits (CLAUDE.md rules 12-13, usage-guard.md, worker memories); corrected text in fotella/docs/reviews/2026-10-30-codex-cap-block-audit.md.`
