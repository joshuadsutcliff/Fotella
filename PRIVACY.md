# Fotella Privacy Contract

Fotella is a local-first photo organizer and editor. It collects zero silent analytics, zero usage telemetry, zero automatic crash uploads, and never uploads photos or catalog metadata to external servers.

## Default Mode (Local-Only)
- Photo indexing, non-destructive edit stacks, RAW decoding, thumbnail caching, offline reverse geocoding (`fotella-geo`), and local cloud-drive placeholder classification (`fotella-cloud`) run 100% locally.
- `fotella-cloud` inspects local OS file attributes only so scans avoid triggering involuntary iCloud Drive, OneDrive, Dropbox, or Google Drive network hydration.
- `fotella-ai-cloud` is a reserved empty stub (`0.0.0`) with zero dependencies and zero network calls.
- Optional MCP access (`fotella-agent`) runs strictly over local stdio (`transport-io`) with read-only catalog queries and human-confirmed local proposals.

## Optional Network Features
- **Update checks (`fotella-update`):** Fetches signed release metadata from `https://github.com/joshuadsutcliff/fotella-releases/releases/latest/download/latest.json` and verifies downloads with the embedded Ed25519 public key before applying. Opt-out: disable update checks in Settings.

## Diagnostics
- Local logs and diagnostic reports stay on disk and never leave the machine unless shared manually by the user.
