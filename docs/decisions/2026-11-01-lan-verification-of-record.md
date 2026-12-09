# Cross-OS verification of record runs on the homelab hosts over the LAN

Date: 2026-11-01
Decided by: Josh

## Decision

The cross-OS (macOS, Linux, Windows) verification of record runs on Josh's homelab hosts over the LAN:

- Linux: `plex` (josh@192.0.2.10)
- Windows: `sigmagamehostvm` (josh@100.76.137.28, ESXi VM 11)
- macOS: macos-build-host

The windows-build-host bare-metal desktop is the escalation path, used only for real-hardware GPU and real display checks. The hosted GitHub Actions matrix is not the gate.

## Reasons

- Hosted minutes are a cost Josh is not spending.
- The hosts are his own hardware.
- The LAN legs produce logs the repository keeps (docs/reviews/*-lan-*-leg.md and the logs under ci/lan-logs/).

## Trigger

The last hosted attempt, run 41353375075 at e24b548, failed on billing, not on code. Every job died a few seconds in with no steps executed. The annotation read "recent account payments have failed or your spending limit needs to be increased".

## Consequence

.github/workflows/ci.yml now runs on workflow_dispatch only. The job bodies are kept intact so a manual run still works, and the raw-corpus job is kept as defined. The acceptance harness scripts/platform-ci-acceptance.sh is what each LAN leg runs.

## Ownership

ci.yml is a Codex-owned path. It was edited by Claude Code under override because the Codex seat is barred until 2026-11-04 00:19 MST.

[claude-code 2026-11-01]
