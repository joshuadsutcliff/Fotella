AGENT: Kiro CLI
CRATES: fotella-catalog
STATUS: done

# fotella-catalog build report

The library foundation. Three deliverables from the ratified design, all implemented, compiling, and tested: an in-place folder scanner with an exclusion list, a rebuildable SQLite index, and a lossless legacy sidecar reader and writer. I touched only `crates/fotella-catalog/`.

## What I built

- `src/ini.rs`: the hard requirement. A legacy sidecar is modelled as an ordered list of verbatim lines (section headers, `key=value` entries, blank lines, comments), not a map. Known keys get typed access layered on top; unknown keys, comments, blank lines, key order, exact spacing, and CRLF-vs-LF ride through untouched. `set()` is surgical: it rewrites exactly the one targeted line and appends new keys inside their section. Generic INI crates normalise and drop exactly this, which is why the design (sec 10) mandates a custom writer.
- `src/scan.rs`: `WalkDir`-based in-place scanner. `filter_entry` prunes excluded directories before descent. Defaults exclude the legacy photo manager scratch dirs (`#db3`, `#db3_d`, `#cache`, `#tmp`, `#tmp_d`) and the legacy backup folder, from dossier sec 5. Symlinks off by default (the Wine `Z:->/` host-walk lesson). Recognised photo extensions from the legacy photo manager's own media list.
- `src/index.rs`: `rusqlite` with bundled SQLite (no system dep). Upsert keyed on path, so re-scanning is idempotent, matching "SQLite is a rebuildable index only."
- `src/error.rs`, `src/lib.rs`: typed errors, public surface. No UI dependency (sec 2).

## Dependencies added (pinned, with reason)

In `crates/fotella-catalog/Cargo.toml` only:
- `rusqlite = "=0.40.2"` features `["bundled"]`. Bundled statically links SQLite so the offline-first promise holds with no libsqlite3 runtime dep.
- `walkdir = "=2.5.0"`. Deterministic traversal with a `filter_entry` prune hook for the exclusion list.
- `thiserror` via `workspace` (workspace pin is 1.x).

I did not edit the workspace `Cargo.toml`.

## Commands run and results

```
rustc --version         -> rustc 1.99.1 (58cf8f9c3 2026-10-13)
cargo build -p fotella-catalog   -> Finished dev [...] (clean)
cargo test  -p fotella-catalog   -> 8 passed; 0 failed
cargo clippy -p fotella-catalog -- -D warnings  -> Finished (clean, 0 warnings)
```

Test names and all green:
```
ini_round_trips_byte_for_byte_with_unknown_keys ... ok
unknown_keys_are_individually_preserved ... ok
surgical_edit_preserves_all_other_bytes ... ok
adding_a_new_key_appends_without_disturbing_unknowns ... ok
lf_only_file_round_trips_as_lf ... ok
empty_document_can_be_built_from_scratch ... ok
scanner_indexes_photos_in_place_and_honours_exclusions ... ok
index_is_rebuildable_and_upserts_not_duplicates ... ok
test result: ok. 8 passed; 0 failed
```

The round-trip test parses a sidecar carrying keys the parser does NOT model (`fotella_future_key`, `thirdparty.tool.marker={weird:value=with=equals}`, `backuphash`, `moddate`, `redo`, `IIDLIST_abc`), writes it back, and asserts the output equals the input byte for byte. The surgical-edit test changes one value and asserts exactly one line differs from the original. That is the proof that unknown keys are not lost.

## What compiles and what does not

- `cargo build -p fotella-catalog`: clean.
- `cargo build --workspace --exclude fotella-ui`: clean. serde and fotella-ai-core (Codex's crate) compiled against the tree fine.
- `cargo build --workspace`: FAILS, but not in my crate. The only error is:
  ```
  error[E0583]: file not found for module `bench`
    --> crates/fotella-ui/src/lib.rs:12:1
  ```
  That is Claude Code's UI spike crate mid-flight (`pub mod bench;` with no `bench.rs` yet). One-writer-per-file forbids me touching it, so I left it. My crate and every other crate build with it excluded.

## What I could not determine

- No real legacy sidecar exists on disk to diff against. The Wine the legacy photo manager run in the RE phase was stopped before its first-folder scan wrote any sidecar (dossier sec 3), and a confirming search found none:
  ```
  find /tmp/codex-legacy-run-20261015/wine11-prefix -iname '<legacy sidecar name>'  -> (no output)
  ```
  So my fixture is reconstructed from the exact format strings REA pulled from the legacy app's executable at offsets `0x8a77e8..0x8a78bc`, not from a captured file. The round-trip property (parse+write is byte-exact for arbitrary content) holds regardless of fixture, but I have not validated against a sidecar the legacy photo manager itself wrote. If Antigravity or Claude Code generate one by running the legacy photo manager against a disposable folder, re-run my round-trip test over it to close this.

## What the next agent needs to know

- Public API: `Scanner::scan(root) -> Vec<ScannedPhoto>`, `CatalogIndex::open/open_in_memory` + `upsert_all`, `LosslessIni::parse/to_string_lossless/section/set`. `fotella-app` wires scan -> index for the walking skeleton. The index is a projection; sidecars are truth.
- `fotella-image` owns RAW decode; I only recognise extensions. The RAW list in `PHOTO_EXTENSIONS` is a starter set, not authoritative; move the canonical list there and have catalog import it.
- Face-name migration (`contacts.xml` + `rect64` + `personalbumrecs`) is explicitly NOT started here. The design (sec 10, 13a) records it as unproven. The legacy sidecar `faces=rect64(...)` values round-trip losslessly, so the data survives for whoever proves the mapping; I do not interpret them.
- I ran no git write commands. Working tree is dirty and local. Note: `~/Github/fotella` reports "not a git repository" via `git status`, so there was nothing to accidentally commit anyway.
