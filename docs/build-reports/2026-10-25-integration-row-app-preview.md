# Integration row, clause 1: application version 2 preview through the instrumented executor

Date 2026-10-25. Base HEAD e989a1e. Builder: Claude Code (Opus). Not committed: the conductor commits after review.

## User-reachable path now
Before this pass a photo whose sidecar holds a version 2 record opened in the lightbox with `load` refusing it, and `render()` drew an empty version 1 stack through `render_banded`, with rows from `record_v1`. There was no version 2 preview at all.
Now: `open()` (crates/fotella-ui/src/gallery.rs:3765) reads the refused record again through the new `EditStore::load_record` (crates/fotella-ui/src/edit.rs:57; `SidecarEdits` override at crates/fotella-app/src/edits.rs:342) and keeps it when it is version 2. `render_job()` (gallery.rs:2254, branch at :2327) sends it to `render_v2_preview` (gallery.rs:4730), which plans with `plan_float_work` and runs `execute_plan_with` under the application's one governor, taken from the display path's `DisplayConfig` (main.rs:267) through the new `DisplayRuntime::governor()`. With no display path the preview is refused, never given a governor of its own.
Version 1 stacks take the untouched `render_banded` + `record_v1` branch; only the job was lifted out of `render()` so a test can run it.

## Run identifier route, executor to screen
1. `execute_plan_with` stamps `BackendRecord.run = Some(n)` from a process counter (crates/fotella-edit/src/execute.rs:160; peek `last_run_id()` at :90; field at crates/fotella-core/src/backend.rs:253). `rows()` is unchanged.
2. `render_v2_preview` returns `done.nodes` itself; the job inserts the decode row at the front, so `run` survives (gallery.rs:2327 onward).
3. `Message::Rendered` stores it as `render_nodes` (gallery.rs:1788).
4. `backend_rows()` leads with `Preview run <n>: rows below as the version 2 executor recorded them` (gallery.rs:1190), shown in the settings panel (gallery/settings_panel.rs:250) and the `EDIT ... node` perf lines.

## The test that fails on a version 1 reconstruction
`gallery::tests::v2_preview_report_shows_the_executor_run_id_of_the_displayed_pixels` (gallery.rs:7119). It runs the lightbox's real render job over a real version 2 stack (Exposure, Contrast, Sharpen) on the CPU, headless, no Metal. It brackets the job with the executor's counter (must advance by exactly one), asserts the record is `Executed` with that run, asserts the user's first row names it, and checks the stage hash equals an independent `execute_plan` of the same record over the same proxy. Planting a `record_v1` reconstruction in the report path failed it: `left: RebuiltFromV1Stack, right: Executed`. Restored, it passes.
Also added: `load_record_returns_a_saved_version_2_record_for_the_v2_preview` (crates/fotella-app/src/edits.rs:1055).

## Measured
- `cargo test --workspace --no-fail-fast`: 610 passed, 0 failed, 4 ignored, summed over every `test result:` line (baseline 608, plus the 2 new tests). Every suite reported `ok`. The run's output went through a grep pipe, so cargo's own exit code was not captured separately.
- `cargo clippy --workspace --all-targets`: finished with no warning or error from any Fotella crate. The only note is the third-party `block v0.1.6` future-incompatibility notice, which was already there.
- `git diff --quiet HEAD -- crates/fotella-edit/tests/goldens crates/fotella-edit/tests/render_version.rs`: exit 0. No golden edits and no render version bump.

## Open in clause 1
- Version 2 editing in the lightbox stays off; the preview shows the saved record only (no drag, crop or retouch overlay).
- A plan that ends on tiles is refused with a reason instead of being assembled; an executor failure shows on the stage under the existing `display frame refused:` prefix, which misnames it.
- Effect tiles and the small preview still come from the byte renderer over the executor's frame.
- The version 2 export record does not yet carry its run to the report (`export_v2` copies nodes into a fresh record).
- The test checks that the run counter moved by exactly one. That holds only while no other test in the fotella-ui lib binary runs the executor at the same time. Today none does, because `backend_report.rs` builds as a separate binary.
- Not checked in the live app window; the test drives the gallery state headless.

## Judgment calls
- The app's GPU device is consulted for the reason only and is not handed to the executor: the brief forbids enabling an application GPU preview, and a `Gpu` request would otherwise run Metal kernels. Every node runs on the CPU and says why.
- The run id is a process-wide counter, not a UUID: unique per process, which is the scope of a session's report.
- The brief's commit step was not done: the conductor's hard rule bans git writes in this pass.
