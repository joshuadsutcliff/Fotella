AGENT: Kiro CLI
CRATES: fotella-catalog, fotella-edit
STATUS: done

# fotella build round 3: catalogue correctness

Two deliverables, both landed, compiling and tested. I touched only `fotella-catalog` and `fotella-edit`. I did not touch `fotella-agent`, `fotella-app`, `fotella-ui`, `fotella-image` or `fotella-thumb` source. I ran no git write commands; the tree is dirty and local.

## 1. Catalog prune/delete API

The round 2 handoff asked for a delete API so a rescan drops vanished files. Before this, `fotella-app` filtered stale rows with `Path::is_file()` at list time, which hid stale rows but never removed them, so the index grew monotonically and `count()` overstated the library. Added to `fotella-catalog/src/index.rs`:

- `delete_by_path(path) -> usize`: removes one row, returns 0 or 1, idempotent, never touches the file on disk.
- `prune_missing() -> Vec<String>`: drops every row whose file no longer exists (`Path::exists`, follows symlinks), returns dropped paths. A row is dropped only when the file is genuinely gone, never on a transient read error.
- `prune_to_paths(keep) -> Vec<String>`: reconciles the index to a scanned set in one transaction with no per-row `stat`, for a caller that already holds a snapshot. Both share one transactional `delete_paths` helper.

The index stays a rebuildable projection (design section 10): pruning forgets a cache row, it never modifies a photo or sidecar.

I also added `LosslessIni::remove(section, key) -> bool` to `ini.rs`, the surgical counterpart to `set`. It drops exactly one targeted `key=value` line and leaves every other line, comment, blank and section untouched. The edit layer needs it to clear a key it previously wrote without leaving a dangling `key=`.

## 2. fotella-edit: non-destructive operation model

Built from an empty stub into three modules, depending only on `fotella-catalog` for the durability path (no cycle: catalog does not depend on edit).

- `op.rs`: the seven operations the design names, as data with local bounds. Rotate (90-degree steps), Crop (normalised `[0,1]` rect, resolution independent so it survives into a thumbnail, matching the legacy photo manager's `rect64` fixed point), Straighten `[-45,45]`, Exposure `[-5,5]` stops, Contrast `[0,2]`, WhiteBalance `[-100,100]`, Saturation `[0,2]`, each with an identity value. `Bounds::check` rejects out-of-range and non-finite values naming the op and the bound; `Bounds::clamp` collapses NaN to identity. Nothing here touches a pixel: the stack is a description, so the same stack can drive a full render, a thumbnail, or an AI preview, and is bounds-checkable one field at a time (design section 9). Each op serialises to a compact value string and parses back with validation.
- `record.rs`: `EditStack` holds at most one op per kind in canonical pipeline order (geometry then tone/colour), so two stacks with the same ops compare equal regardless of set order. `set(op)` validates, replaces in place, and returns an `Applied { op, previous }` record carrying the original value it replaced. That is the "record of what was applied and what the original values were": `restore(&applied)` undoes losslessly by writing the stored prior value back, no inverse maths. Setting an op to its identity clears the slot, so reset leaves no residue.
- `sidecar.rs`: the durability path. `write_stack`/`read_stack` round-trip the stack through catalog's lossless `LosslessIni`, under a dedicated `[fotella.edit:<filename>]` section with fotella's own keys, kept out of the legacy photo manager's `[<filename>]` section so the legacy photo manager's `rotate`/`crop`/`filters` grammar is never overwritten. Clearing the stack removes only fotella keys and leaves the legacy photo manager keys and unknown keys exactly as found.

## Commands and results

```
rustc --version   -> rustc 1.99.1 (58cf8f9c3 2026-10-13)
cargo --version   -> cargo 1.99.1 (5f94df478 2026-08-27)

cargo test -p fotella-catalog   -> 11 passed; 0 failed
cargo test -p fotella-edit      -> 13 passed; 0 failed
cargo test -p fotella-image     -> 11 passed; 0 failed
cargo test -p fotella-thumb     -> 13 + 2 + 1 passed; 0 failed (lib, pipeline, example)

cargo clippy -p fotella-catalog -p fotella-edit -p fotella-image -p fotella-thumb \
  --all-targets -- -D warnings    -> Finished, 0 warnings

cargo build --workspace           -> Finished (clean)
```

Catalog gained 3 prune tests on top of the 8 from round 2. Edit has 13 covering bounds enforcement, NaN/clamp, crop validation, the applied-record/restore undo, identity-clears-slot, canonical order, value round-trip, and three sidecar tests: a byte-exact no-op on an empty stack, the legacy photo manager and unknown keys surviving a write, and clearing removing only fotella keys.

The `cargo build --workspace` prints one note that `block v0.1.6` (a transitive macOS dependency pulled in by another crate's tree, not mine) will be rejected by a future rustc. It is a note, not an error, and the workspace builds.

## What I could not determine

- No real legacy sidecar exists on disk to diff against (the round 2 finding stands: the Wine run was stopped before a sidecar was written). The round-trip property holds for arbitrary content regardless, but I have not validated against a sidecar the legacy photo manager itself wrote.
- The edit model is pure data. Applying it to float pixels is the RAW/float pipeline's job (design section 6), not started here. White balance is modelled as a single temperature shift, not tint; extend when the pipeline lands.

## For the next agent

- `fotella-app` can now call `index.prune_missing()` or `prune_to_paths(scanned)` after a scan and drop the `is_file()` filter, so the index converges to disk and `count()` is accurate.
- Edit public API: `EditStack::{new,set,get,restore,clear,reset,ops}`, `Op`/`OpKind`/`CropRect`/`Rotate`/`Bounds`, and `read_stack`/`write_stack`. The sidecar is the only persistence; there is no undo journal on disk by design.
- Dependencies added, pinned reasons in each Cargo.toml: `fotella-edit` depends on `fotella-catalog` (path) for the lossless writer. No new external crates.
