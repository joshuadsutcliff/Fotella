#!/usr/bin/env bash
# co-load-check.sh - repo-side drift detector for the vault co-load mechanism.
#
# Confirms that the vault governance layer is reachable and intact from this
# repo, and that the repo bootstrap files (AGENTS.md, CLAUDE.md) have NOT drifted
# into restating vault rules (copied-rule rot is the failure the mechanism
# forbids: the repo owns pointers and repo context, never a copy of vault rules).
#
# Exit 0 = clean. Exit 1 = drift or a missing/truncated vault governance file.
#
# Signed: [kiro 2026-10-21]
set -euo pipefail

VAULT="/Users/josh/ObsidianVaults/JSutcliff"
REPO="$(cd "$(dirname "$0")" && pwd)"
rc=0

say() { printf '%s\n' "$1"; }

# 1. Vault governance files reachable and non-empty.
for f in "CLAUDE.md" "AGENTS.md" ".claude/settings.local.json" "GEMINI.md"; do
  p="$VAULT/$f"
  if [ ! -s "$p" ]; then
    say "DRIFT: vault governance file missing or empty: $p"
    rc=1
  fi
done
if [ ! -d "$VAULT/.kiro/steering" ]; then
  say "DRIFT: vault .kiro/steering not found: $VAULT/.kiro/steering"
  rc=1
fi

# 2. Repo bootstraps must point at the vault, not copy it. A bootstrap that
#    restates the vault note-rules (frontmatter schema, tag vocabulary, orphan
#    policy as directives rather than as the DISCLAIMER) is drift. We detect the
#    tell-tale of a copied rule block: the bootstrap should DISCLAIM these, so
#    the words appear in a "do not apply" context. If a bootstrap grows an
#    imperative frontmatter template, flag it.
for bf in "$REPO/AGENTS.md" "$REPO/CLAUDE.md"; do
  [ -f "$bf" ] || { say "DRIFT: repo bootstrap missing: $bf"; rc=1; continue; }
  if grep -qE '^\s*type:\s*(note|session)' "$bf"; then
    say "DRIFT: $bf contains an imperative vault frontmatter block (copied vault rule)"
    rc=1
  fi
  if ! grep -q "ObsidianVaults/JSutcliff" "$bf"; then
    say "DRIFT: $bf no longer points at the vault (lost its pointer)"
    rc=1
  fi
done

if [ "$rc" -eq 0 ]; then
  say "co-load-check: clean. Vault governance reachable; repo bootstraps point, do not copy."
fi
exit "$rc"
