# Codex plan read, step 43

Date: 2026-11-10

Head: e9f6223

## Sources read

- `docs/reviews/2026-11-07-premortem-council-reconciliation.md`
- Section 0, step 43 in section 1A, and WI-39 in `docs/reviews/2026-11-07-fotella-1.0-remediation-plan.md`
- The plan lines that carry the Codex comments into version 4.2

## Dissent

Dissent count: 0

no dissent

The plan states the missing evidence, release claim, sequence, and owner boundaries clearly. The Codex seat accepts WI-39 and its position before the freeze.

## Findings

The read found no new plan finding.

The scheduled F11 finding was valid at this head. The release workflow treated `GITHUB_WORKFLOW_REF` as a path and discarded the read error. Its text pattern also matched its own contract output.

The repair lands at these locations:

- `.github/workflows/release.yml:38` runs the structural guard against the checked-out workflow file.
- `.github/scripts/release-workflow-guard.rb:45` permits one job and two prescribed steps.
- `.github/scripts/release-workflow-guard.rb:82` fails on a read error.
- `.github/scripts/release-workflow-guard.rb:88` fails on a YAML parse error.
- `scripts/tests/release-workflow-guard.sh:32` runs the passing fixture and the failure fixtures.
- `scripts/tests/fixtures/release-workflow/permitted.yml:1` is the permitted workflow fixture.
- `scripts/tests/fixtures/release-workflow/unauthorized-cargo-job.yml:24` adds an unauthorised Cargo build job.
- `scripts/tests/fixtures/release-workflow/unauthorized-build-script-job.yml:24` adds an unauthorised release-script job.
- `scripts/tests/fixtures/release-workflow/malformed.yml:1` proves that a parse error fails closed.

The runtime value of `GITHUB_WORKFLOW_REF` remains `unverified`. Run `42950379772` targeted branch `p1-seat-2026-11-10` at `b1fc53d`. GitHub failed the job before any step ran and returned no job log.
