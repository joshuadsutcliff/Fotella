#!/bin/sh
# Pointer acceptance checks for increment one items 7 to 12; see the
# docstring of pointer-proof.py. Needs a pointer-capable runner with
# permission to post events. `--self-test` checks the verdicts only.
set -e
exec python3 "$(dirname "$0")/pointer-proof.py" "$@"
