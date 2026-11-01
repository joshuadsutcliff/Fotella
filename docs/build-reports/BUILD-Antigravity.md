AGENT: Antigravity
CRATES: fotella-legacy
STATUS: done

## 1. Settling the `.pmp` Count Ambiguity

**Finding:** The 4-byte `count` field at offset `0x10..0x14` in a `.pmp` file on disk is the **raw unshifted element count (`u32`)**, NOT the shifted `(count << 1) | flag` form.

### Static Proof (the legacy app's executable Disassembly)
Command:
```sh
objdump -d --start-address=0x6a2b60 --stop-address=0x6a2df0 ~/.hermes/cache/scratch/legacy/payload/legacy-app.exe
objdump -d --start-address=0x9975d0 --stop-address=0x997ad0 ~/.hermes/cache/scratch/legacy/payload/legacy-app.exe
objdump -d --start-address=0x99c420 --stop-address=0x99cc20 ~/.hermes/cache/scratch/legacy/payload/legacy-app.exe
```
- In memory, the column object stores `(raw_count << 1) | flag` at `this+0x4c` (where bit 0 indicates an external/borrowed backing buffer).
- The 16-byte header writer at `0x6a2b60` writes `[0x00] = 0x3fcccccd` (`1.6f32`), `[0x04] = field_10` (`type_tag`), `[0x08] = 0x00000002`, and `[0x0c] = type_tag`.
- Every codec writer (`0x997625` Tag 6, `0x9977f2` Tag 0, `0x99c436` Tags 1/7, `0x99c683` Tag 3, `0x99c8b6` Tags 2/4, `0x99cb03` Tag 5) right-shifts `this+0x4c` by 1 (`shrl $1`) before writing the 4-byte `count` at offset `0x10..0x14`, and passes that same unshifted `count` to `fwrite(buf, stride, count, fp)`.
- Every codec reader (`0x997970` Tag 0, `0x6d1a80` Tag 6, `0x99c480` Tags 1/7, `0x99c6d0` Tag 3, `0x99c900` Tags 2/4, `0x99cb50` Tag 5) reads the raw `count` from offset `0x10..0x14` via `fread` and left-shifts it (`leal (%edi,%edi), %ecx; orl %edx, %ecx`) when storing to `this+0x4c`.

### Dynamic Proof Against Real `.pmp` Files
Without modifying `/tmp/codex-legacy-run-20261015/wine11-prefix` (mtime `Oct 15 18:01:16 2026` before and after, verified via `stat -f '%Sm %N'`) or `~/.hermes/cache/scratch/legacy/payload` (mtime `Oct 15 17:44:07 2026`), we cloned the Wine prefix to a disposable scratch directory, removed all host folder symlinks, added 3 synthetic 64x64 24-bit BMP files (`photo_1.bmp`, `photo_2.bmp`, `photo_3.bmp`) plus a legacy sidecar (`star=yes`, `caption=First photo`, `backuphash=12345`, `backuphash=54321`), set `HotFolders` in `user.reg`, and ran the legacy app's executable under `sandbox-exec` (network blocked, target paths kernel write-protected) followed by `wine taskkill /IM the legacy app's executable`.

the legacy photo manager (version 3.9.141.259) wrote 25 real `.pmp` files in `db3/`. Measured sizes and header fields (`xxd -g 1`):
- `catdata_catpri.pmp` (Tag 3 = `0x13320003`, `u8`, stride 1): `size = 29` bytes (`20 + 9 * 1`). Header at `0x10..0x14` is `09 00 00 00` (`count = 9`, an odd integer impossible under `count << 1` with `flag = 0`).
- `imagedata_backuphash.pmp` (Tag 5 = `0x13320005`, `u16`, stride 2): `size = 36` bytes (`20 + 8 * 2`), `count = 8`, trailing values `12345` (`0x3039`) and `54321` (`0xd431`).
- `imagedata_width.pmp` (Tag 1 = `0x13320001`, `u32`, stride 4): `size = 56` bytes (`20 + 9 * 4`), `count = 9`, trailing values `64, 64, 64`.
- `imagedata_edit_width.pmp` (Tag 7 = `0x13320007`, `u32`, stride 4): `size = 56` bytes (`20 + 9 * 4`), `count = 9`.
- `albumdata_date.pmp` (Tag 2 = `0x13320002`, `f64`, stride 8): `size = 84` bytes (`20 + 8 * 8`), `count = 8`.
- `imagedata_originfast.pmp` (Tag 4 = `0x13320004`, `u64`, stride 8): `size = 92` bytes (`20 + 9 * 8`), `count = 9`.
- `imagedata_caption.pmp` (Tag 0 = `0x13320000`, C strings): `size = 38` bytes (`20 + 18`), `count = 7`, payload `00 00 00 00 00 00 "First photo\0"`.
- `albumdata_token.pmp` (Tag 6 = `0x13320006`, pooled C strings): `size = 114` bytes (`20 + 94`), `count = 8`, 8 NUL-terminated tokens.

## 2. Implementation in [`fotella-legacy`](file:///Users/josh/Github/fotella/crates/fotella-legacy/src/lib.rs)

Implemented a zero-unsafe, read-only `.pmp` column store reader in [`crates/fotella-legacy/src/lib.rs`](file:///Users/josh/Github/fotella/crates/fotella-legacy/src/lib.rs) using existing workspace dependencies (`serde`, `thiserror` in [`crates/fotella-legacy/Cargo.toml`](file:///Users/josh/Github/fotella/crates/fotella-legacy/Cargo.toml)):
- [`PmpTypeTag`](file:///Users/josh/Github/fotella/crates/fotella-legacy/src/lib.rs#L65-L94): All 8 proven tags (`0x13320000..=0x13320007`) with fixed strides (`1`, `2`, `4`, `8`) and variable NUL-terminated string handling.
- [`PmpHeader`](file:///Users/josh/Github/fotella/crates/fotella-legacy/src/lib.rs#L140-L202): Strict validation of the 20-byte header (`magic == 0x3fcccccd`, `field_08 == 2`, `field_10 == type_tag`, valid `PmpTypeTag`, and raw `element_count`).
- [`PmpColumn`](file:///Users/josh/Github/fotella/crates/fotella-legacy/src/lib.rs#L244-L287), [`PmpColumnValues`](file:///Users/josh/Github/fotella/crates/fotella-legacy/src/lib.rs#L204-L228), [`PmpValueRef`](file:///Users/josh/Github/fotella/crates/fotella-legacy/src/lib.rs#L230-L242): Typed column decoders (`read_pmp_bytes`, `read_pmp_reader`, `read_pmp_file`) checking exact payload byte lengths for fixed-width columns and exact NUL-terminated string counts (`UTF-8` with Windows-1252 fallback) for Tags 0 and 6.
- [`PmpTable`](file:///Users/josh/Github/fotella/crates/fotella-legacy/src/lib.rs#L304-L355) and [`PmpDatabase`](file:///Users/josh/Github/fotella/crates/fotella-legacy/src/lib.rs#L357-L427): Directory scanner (`PmpDatabase::open_dir`) that groups `<table_name>_<column_name>.pmp` files into logical tables (`imagedata`, `albumdata`, `catdata`, `thumb2`) and exposes row-level access across sparse columns.
- [`KNOWN_PMP_COLUMNS`](file:///Users/josh/Github/fotella/crates/fotella-legacy/src/lib.rs#L440-L511): Static table of 62 schema columns and type tags recovered from the legacy app's executable (`0x412780..0x412f25`, `0x415800..0x415d50`).

## 3. Build and Test Results

Commands run:
```sh
source ~/.cargo/env && cargo build --manifest-path ~/Github/fotella/Cargo.toml --workspace
source ~/.cargo/env && cargo test --manifest-path ~/Github/fotella/Cargo.toml -p fotella-legacy
```
Output:
- `cargo build --workspace`: `Finished dev profile [unoptimized + debuginfo] target(s) in 0.13s` (all 18 crates compile cleanly, 0 errors).
- `cargo test -p fotella-legacy`: `test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s`.

## 4. What Next Agents Need to Know

1. **Strings (Tags 0 and 6) are NUL-terminated on disk, not length-prefixed per item:** After the single 4-byte `element_count` at `0x10..0x14`, both Tag 0 (`ytString`) and Tag 6 (`CPooledStringColumn`) store `element_count` back-to-back NUL-terminated byte strings (an empty/unset entry is a single `0x00` byte).
2. **Columns within the same table omit trailing default rows:** In our real the legacy photo manager run with 9 `imagedata` records, `imagedata_width.pmp` had `count = 9`, `imagedata_backuphash.pmp` had `count = 8`, and `imagedata_caption.pmp` had `count = 7`. Callers must use [`PmpTable::row_count`](file:///Users/josh/Github/fotella/crates/fotella-legacy/src/lib.rs#L326-L333) (max column length) and treat out-of-range row indices in shorter columns as `None`/default via [`PmpTable::get`](file:///Users/josh/Github/fotella/crates/fotella-legacy/src/lib.rs#L343-L348).
3. **`imagedata` filenames and parent links live in `thumbindex.db`:** While `imagedata` registers `name` and `parent` in memory at `0x412780`, the legacy photo manager does not write `imagedata_name.pmp` or `imagedata_parent.pmp`. Instead, row `i` across `imagedata_*.pmp` maps 1-to-1 to entry `i` in `db3/thumbindex.db` (header magic `0x40466666` = `3.1f32`, `u32` count, followed by `count` records of `[NUL-terminated filename/folder path][22 metadata bytes][u32 parent_row_index]`).
