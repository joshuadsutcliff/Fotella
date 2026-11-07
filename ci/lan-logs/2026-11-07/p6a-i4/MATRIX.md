# P6A-I4 real-queue receipt matrix

Date 2026-11-07. All rows ran `crates/fotella-app/tests/output_media_e2e.rs` from a `git archive` of commit `9d954a1`.

| Host | OS | Account | Session type | Queue | Job | Outcome | Lookup | e2e target |
|---|---|---|---|---|---|---|---|---|
| `sigmamini` | macOS 27.0.1 | `josh` | console, `launchctl managername` prints `Aqua` | `fotella-hold` | `fotella-hold-11` | `spooled` | nonce `Found`, `ipp-state:3` | 31 passed, 0 failed |
| `plex` | Ubuntu 24.04.4 | `josh` | ssh | `fotella-hold` | `fotella-hold-5` | `spooled` | nonce `Found`, `ipp-state:3` | 31 passed, 0 failed |
| `sigmagamehostvm` | Windows Server 2022 | `sigmagamehostvm\josh` | ssh, session 0, `UserInteractive` False | `Microsoft Print to PDF` | `13` | `spooled` | `NotFound`, which proves nothing on this queue | 31 passed, 0 failed |
| `sigmagamehostvm` | Windows Server 2022 | `sigmagamehostvm\josh` | ssh, session 0, `UserInteractive` False | `Fotella Validation (Discard)` | `14` | `spooled` | nonce `Found`, `status:0x80` (Printed) | real-queue test only, 1 passed |

Status of all rows: acknowledged by a virtual queue. None is complete as a physical print.

Limits:
- Both CUPS queues are disabled. No device was reached, and no job was seen completing by printing. The jobs were cancelled after the read-back.
- Windows ran over SSH in session 0 only. A console session was not run.
- Each Windows job went through the production band route with an explicit output file (`FOTELLA_REAL_OUTPUT`). The `Microsoft Print to PDF` output began `%PDF-1.7` and ended `%%EOF`, 22,839 bytes. Its pixels were not compared with the oracle.
- The hosts ran different toolchains: `sigmamini` 1.99.1, `plex` 1.95.0, `sigmagamehostvm` `+1.95`.
- The earlier commit `3b1f169` failed three tests on `sigmagamehostvm` with `Access is denied` when a journal truncated through an append handle. `9d954a1` fixes it, and those tests pass there.
