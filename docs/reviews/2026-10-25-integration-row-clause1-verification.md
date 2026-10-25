# Integration row clause 1 verification

CLAUSE 1 MET: YES. The shipped path carries one executor-created record and run identifier to the displayed preview report, and both planted substitutions were rejected by the named acceptance test.

## Trace

- A double-click on a photo, or Enter after selecting it, sends `Press::Open` to `Gallery::open` (`gallery.rs:1308`, `gallery.rs:3744`).
- `SidecarEdits::load` rejects render version 2 through `read_stack`; `open` then calls `load_record`, which reads the same sidecar as `StackRecord::V2` and stores it in `Lightbox.v2` (`edits.rs:267`, `edits.rs:342`, `gallery.rs:3755-3771`).
- After the full image loads, `render_job` selects the `Some(record)` branch and requires the display runtime's application governor. The application supplies that runtime in `main.rs:266-270`.
- `render_v2_preview` plans interactive float work, calls `execute_plan_with`, and returns the rendered sRGB bytes with `done.nodes` (`gallery.rs:4730-4754`).
- The job keeps that record, adds the loader's decode row, appends the display-transform row, and returns one `Render`. `Message::Rendered` stores its nodes as `render_nodes` and its frame as the lightbox image (`gallery.rs:2337-2341`, `gallery.rs:2414-2428`, `gallery.rs:1781-1795`).
- `backend_rows` prefixes those rows with `Preview run <id>` from `render_nodes.run`. The Settings panel renders the same rows (`gallery.rs:1184-1193`, `settings_panel.rs:247-256`). A user opens it with Cmd/Ctrl+, or clicks the toolbar gear and then `Performance...` (`shell.rs:377-390`, `shell.rs:433-443`).
- The path is true at runtime for the application because `SidecarEdits` overrides `load_record` and `main` always supplies `DisplayConfig`. A caller embedding `fotella-ui` without a display runtime gets a refusal instead.

## Defect plants and restoration

Common command:
`cargo test -p fotella-ui gallery::tests::v2_preview_report_shows_the_executor_run_id_of_the_displayed_pixels -- --exact --nocapture`

### A. Replace the executor record with a version 1 reconstruction

- File: `crates/fotella-ui/src/gallery.rs`.
- Before and restored: git blob `1f7e267a12db8c62cb39ed9c9088fb49977b9c16`; SHA-256 `a5f5c937e4dcb3333c44a5ceeca73d2eef1c94ea42f9efd44bb18f68b172a224`.
- Planted: git blob `ab6673eab5c9d3b571a44869840e62b1af60f8c3`; SHA-256 `fdcdd2f16c1a4ec27c45ff607e6626a0add68308eeb2c56245bf7a38fa589680`.
- Result: compiled, ran, and failed at the provenance assertion with `RebuiltFromV1Stack` versus `Executed`. The executor counter had already advanced, so this was the planted report substitution, not a compile failure.
- After revert: the same command passed and both hashes matched the before values.

### B. Drop `run` while `Message::Rendered` stores `render_nodes`

- File: `crates/fotella-ui/src/gallery.rs`.
- Before and restored: git blob `1f7e267a12db8c62cb39ed9c9088fb49977b9c16`; SHA-256 `a5f5c937e4dcb3333c44a5ceeca73d2eef1c94ea42f9efd44bb18f68b172a224`.
- Planted: git blob `947346d268f36e88d25a0450e87c93a2e3f531bc`; SHA-256 `3c89ad83812d60a7dbfa44b2acd991e91479008d422d4b5309988e1a440fcdd4`.
- Result: compiled, ran, and failed at `render_nodes.run`, with `None` versus `Some(1)`. The rows lost their run prefix while retaining the executor node rows.
- After revert: the same command passed and both hashes matched the before values.
- `rg -n "VERIFY_CLAUSE1_PLANT_[AB]" . --glob '!target/**'` found no leftover marker.

## Acceptance judgment

The version 1 reconstruction cannot pass the named test. Provenance, run presence, the exact user row, node names, and absence of the version 1 warning all reject it.

The run identifier shown is the identifier on the executor record returned beside the frame. The test brackets the job with the process counter, checks that record after the UI stores it, then reruns the same record over the same proxy and compares the stage's 64-bit FNV-1a hash. This is strong path evidence for deterministic code. Its weak points are the non-cryptographic hash, reuse of the same executor as the oracle, and hashing pre-display sRGB bytes instead of pixels read from a live window. Code structure provides the direct binding: one `Render` carries the frame and record from one call.

Three clean-state reruns passed, each in 0.05 seconds. The process-wide counter can cause a false failure if another unit test executes a plan inside the bracket. It can also satisfy the `before + 1` assertion spuriously if that unrelated execution is the only increment. The remaining provenance, record-run, node, and pixel assertions prevent that counter event alone from producing a pass. Today no other `fotella-ui` unit test calls the executor; integration tests run in separate processes.

## Outside clause 1

- Confirmed: version 2 editing controls remain disabled. “Interactive” describes the interactive preview path, not editable version 2 controls.
- Confirmed: no live application window was exercised.
- Confirmed: tiled preview output is refused; executor errors use the misleading `display frame refused:` stage prefix; effect tiles and the small preview use the byte renderer; version 2 export reporting drops its run identifier.
- Added: the acceptance test uses a mock `EditStore`; actual disk-sidecar loading is covered by a separate app test, so no single test spans sidecar bytes through the visible rows.
- Added: the test calls `backend_rows` directly. Static code connects those rows to the Settings panel, while panel opening and text rendering are unexercised.
- Added: the pixel proof stops before the display handoff and does not read back the window surface.
