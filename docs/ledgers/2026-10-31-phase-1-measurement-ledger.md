# Phase 1 measurement ledger

Phase 1 opened 2026-10-31. Package: Three-OS verification spine. Audit estimate: 16.5 engineer-days. Re-derive from the prep index with `rg -n 'Three-OS verification spine|16\.5' /Users/josh/ObsidianVaults/JSutcliff/Areas/Work/Projects/Fotella/Prep/2026-10-31-Phase-Prep-Index.md`. The package estimate is sizing, not a commitment, as stated in that index.

> Reforecast at the earlier of Phase 1 close or seven active build days. An active build day is a day with a merged phase work-package commit.

## Opening position: 2026-10-31

The brief-mandated `git log --oneline --since=2026-10-31 origin/main` returned no lines because date-only parsing used the current time of day. The explicit-day re-read is `git log --oneline --since='2026-10-31T00:00:00-06:00' origin/main`. Do not treat all 19 commits in that range as Phase 1 work-package commits. The day counts because RAW corpus phase work-package commits landed.

| Date | Relevant main commits and scope | Active build days to date |
|---|---|---:|
| 2026-10-31 | `2956acb` Linux host leg record closing Phase 0; `b7f67fe` RAW manifest, provenance and verifier; `353cd3c` required per-OS RAW corpus jobs; `e74d721` row-run guards and inventory target; `6e02a2f` hosted corpus baseline record; `d5d35cf` capability spine, platform probes and acceptance harness. Re-derive scopes with `git -C /Users/josh/Github/fotella show --stat <short>` for each listed commit. | 1 |

`d5d35cf` landed after dispatch evidence was prepared, but its lane is still running and it is not measured as delivered in this opening position.

The RAW corpus increment is recorded in [the hosted RAW corpus baseline review](../reviews/2026-10-31-hosted-raw-corpus-baseline.md). Hosted run `41243991412` at `e74d721` and run `41246903324` at `6e02a2f` each concluded success with six jobs. Re-read either with `gh run view <id> --repo joshuadsutcliff/Fotella --json conclusion,headSha,jobs`. These runs were independently verified.

## Delivered and remaining

Delivered against the package at this opening position: the corpus baseline only. Phase 1 still owes accepted platform-capability seams for ICC, display bounds, Trash/open/reveal, GPU adapter class, print-spool reachability, worker RSS, cache, free disk, three-OS acceptance, licence policy and panic-log evidence. The capability spine lane is still running and is not counted as delivered.

## Reforecast trigger

The trigger to re-examine the estimate is 2026-11-09 if each following working day counts: Saturday 2026-10-31 is active day 1, followed by weekdays. Reproduce the date with `python3 -c "import datetime as d; x=d.date(2026,10,31); n=1; exec('while n < 7:\n x += d.timedelta(days=1)\n if x.weekday() < 5: n += 1'); print(x.isoformat())"`. This is a re-examination trigger, not a commitment.

## Evidence gaps and open checks

- Four RAW rows still do not run on Windows VM `sigmagamehostvm`, as recorded in the hosted baseline review. Verify with `rg -n 'four RAW rows|Windows VM' docs/reviews/2026-10-31-hosted-raw-corpus-baseline.md`.
- Loud missing-corpus failure was verified by reading jobs, not by a hosted red run. No hosted red-run evidence is claimed. Read the job definition with `sed -n '107,172p' .github/workflows/ci.yml`.
- The Windows runner's Python 3.12.10 warns that Python 3.14 changes the tar extraction filter. Re-read the warning with `gh run view 41243991412 --repo joshuadsutcliff/Fotella --job <Windows RAW corpus job id> --log | grep DeprecationWarning`.
- Real-hardware GPU checks and print-spool reachability remain open. Re-derive the remaining package scope with `rg -n 'Define a shared platform-capability|real-hardware GPU checks|print-spool reachability' /Users/josh/ObsidianVaults/JSutcliff/Areas/Work/Projects/Fotella/Prep/2026-10-31-Phase-1-Work-Package.md`.

[codex 2026-10-31]
