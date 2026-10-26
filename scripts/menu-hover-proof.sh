#!/bin/bash
# A1 hover proof: launches the app, moves the real pointer from the open File
# title onto the Edit title, and asserts the app reports Edit open. The work is
# in menu-hover-proof.py (CoreGraphics through ctypes, no extra packages); see
# its header. Build first: cargo build -p fotella-app.
exec python3 "$(dirname "$0")/menu-hover-proof.py" "$@"
