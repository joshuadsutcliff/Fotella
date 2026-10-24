# Fotella crash triage: 2026-10-23 17:38 abort

Date: 2026-10-24. Base: `a1b8938`. Builder: Claude Code (Opus 5.5), working alone, no subagents.

## The crash as reported

`fotella` aborted at 2026-10-23 17:38:28, about 6.5 seconds after launch. The faulting thread is the main
thread, inside a block winit queued on the run loop:

```text
abort <- panic_nounwind <- panic_cannot_unwind <- block::IntoBlock::__get_invoke_stack_block::invoke
      <- winit RunLoop::queue_closure <- ApplicationDelegate::maybe_queue_event <- CFRunLoop block callout
```

A Rust panic started unwinding inside an event closure, hit the block trampoline's `extern "C"`
boundary, and the runtime aborted. The default panic hook did print the original message to stderr
before the abort. The crash report holds only `abort() called`; whether the launch captured that
stderr is not known here (see the first experiment below).

I did not read the `.ips` file itself: it is outside the directories this session may read. The frame
chain above is the one Josh supplied.

## Step 1: the panic hook (landed)

New module `crates/fotella-core/src/panic_log.rs`, installed as the first statement of both binaries.

- Each panic appends one record: program, pid, unix time, thread name, `panicked at <file:line:col>`,
  the message, and a forced backtrace (`Backtrace::force_capture`, independent of `RUST_BACKTRACE`).
- The record is written to the file with one `write_all`, then `sync_all`, then the same record goes
  to stderr followed by `panic log: <path>`. The file is written first because stderr may be nowhere.
- On a panic that cannot unwind, the hook runs twice: once for the original panic (the useful record,
  with the raising frame and its backtrace) and once for `panic in a function that cannot unwind`.
  Both records are appended, so the second never overwrites the first.
- The hook replaces the default hook's stderr output with its own fuller record. It does not catch,
  swallow or convert anything: an unwinding panic still unwinds, a non-unwinding one still aborts,
  and exit codes are unchanged (the worker's panic still exits 101, tested).
- `fotella` prints `panic log: <path>` at startup.

Log paths:

| Binary | Default path on macOS |
|---|---|
| `fotella` | `~/Library/Logs/Fotella/fotella-panic.log` |
| `fotella-raw-worker` | `~/Library/Logs/Fotella/fotella-raw-worker-panic.log` |

Windows uses `%LOCALAPPDATA%\Fotella\Logs`, other platforms `$XDG_STATE_HOME/fotella` or
`~/.local/state/fotella`. `FOTELLA_PANIC_LOG=<file>` overrides the path for one run.

The worker needs its own hook and has one. The hook is per process, and the worker is a separate
executable; the parent (`crates/fotella-image/src/raw/isolated.rs`) drains the worker's stderr but
discards it on most crash exits, so before this change a worker panic's message was lost there too.
The worker also logs rawler panics that `catch_unwind` contains, which today reduce to the bare line
`rawler panicked opening source`. The intentional `probe panic` used by the containment tests is
pointed at a temp file through `FOTELLA_PANIC_LOG`, so test runs do not write to the user's worker log.

What the hook does not cover: `std::process::abort()` is not a panic, so nothing is logged for it.
A signal (SIGSEGV, SIGKILL from the memory ceiling) is not a panic either.

Tests:

- `crates/fotella-core/tests/panic_log.rs::the_message_survives_a_panic_that_cannot_unwind` re-runs
  its own test binary as a child that installs the hook and panics inside an `extern "C"` function,
  the shape of the crash. It asserts the child died on signal 6, the log holds two records, the first
  carries the message, `tests/panic_log.rs:<line>` and the raising function's name in its backtrace,
  the second says `cannot unwind`, and stderr carries the message and the log path.
- `crates/fotella-image/tests/raw_worker.rs::worker_panic_message_reaches_the_panic_log` runs the real
  worker: `probe panic` exits 101 and leaves the message and its `fotella-raw-worker.rs:` location in
  the log; `probe abort` dies on a signal and leaves no log.

Note for whoever reads crash reports: both of these tests, and the existing
`worker_death_is_reported_as_decode_error`, abort a child process on purpose, and macOS writes an
`.ips` for each abort.

## Step 2: reproduction through the crash's launch path (not run)

Not attempted to completion: this session's permissions denied both launch routes.

- `osascript -e 'do shell script "... ./target/debug/fotella <folder> > ... 2> ... &"'` was refused
  with "This command requires approval".
- A direct background run of `./target/debug/fotella <folder>` was refused the same way.

I did not route around the refusal through `cargo run`. So there is no reproduction result: neither
"it crashed" nor "it ran clean for N minutes".

The folder chosen for the run is
`/Users/josh/ObsidianVaults/JSutcliff/Areas/Work/HKDA/Assets/2026-07-20-Internal-Photo-Walkthrough`:
32 camera JPEGs, 22 MB. Fotella keeps its index and thumbnails in `~/Library/Caches/fotella` and writes
into a photo folder only on an edit, so a view-only run leaves the folder unchanged.

The command for Josh, with the hook now in the build:

```sh
cd /Users/josh/Github/fotella && cargo build -p fotella-app && osascript -e 'do shell script "cd /Users/josh/Github/fotella && RUST_BACKTRACE=1 ./target/debug/fotella /Users/josh/ObsidianVaults/JSutcliff/Areas/Work/HKDA/Assets/2026-07-20-Internal-Photo-Walkthrough > /tmp/fotella-run.out 2> /tmp/fotella-run.err &"'
```

If it aborts, `~/Library/Logs/Fotella/fotella-panic.log` holds the original message and the frame.

## Step 3: root cause (not reached)

No reproduction, so no panic message and no raising frame.

## Step 4: most probable cause, the evidence, and what was ruled out

What the frames prove: the panic was raised on the main thread inside a closure winit had deferred
because its handler was busy, and running such a closure runs iced's handling of that event, which
includes `Gallery::update`, `view` and the draw. So the panicking code is anywhere in that path for
one event, not necessarily Fotella's own. Which event kinds winit 0.30.13 routes through
`maybe_queue_event` is unverified here: the winit source in the cargo registry is outside this
session's readable directories, and I did not reconstruct it from memory.

What differs between the crashing run and Hermes's clean smoke run, from the code:

- Smoke runs a fixed script against three generated PNGs with `--window 1024x700`; the crashing run
  had no `--window` (default size), no script, real photos, and whatever window events macOS sent.
- Real camera JPEGs go through EXIF orientation, a full-size decode and the thumbnail cache's
  downscale; three tiny PNGs do not.

Paths read and ruled out as the raising site:

- Monitor profile on a window move or surface change (`fotella-image/src/display.rs` `resolve`).
  `COMPOSITOR_OBSERVATIONS` is empty, so every surface verdict is `Unproven`, and `resolve` returns
  the sRGB fallback at the `if let Some(why) = unproven` branch before `profile_bytes` or
  `Profile::parse` run. The Dell S2716DG's ICC profile is never read or parsed in this build. The
  one `expect` on that path is on the built-in sRGB profile, which tests build every run.
- `DisplayTracker::window_moved`, `set_surface`, `set_display`: no indexing, unwrap or trapping
  arithmetic. `CGGetDisplaysWithPoint` failure becomes `NoDisplayAt`, and a move with no display
  returns early.
- UI display state (`fotella-ui/src/display.rs`): `verdict`, `arm` (returns the fallback reason under
  sRGB fallback, so no GPU table is built), `set_surface`, `window_moved`, `rows`: no panic sites.
- Surface probe (`fotella-ui/src/surface.rs`): every Objective-C return is null-checked before use;
  `[window screen]` being nil (window between screens) is handled. objc2 checks message encodings in
  debug builds and panics on a mismatch, but every send in the probe also runs in the smoke path,
  which passed on this machine, so a mismatch there would have shown in smoke. The one branch smoke
  may not take is the sublayer walk in `metal_layer`, used only when the view's root layer is not
  the `CAMetalLayer`; its sends (`sublayers`, `count`, `objectAtIndex:`) are standard `NSArray` and
  `CALayer` signatures.
- `Message::Resized`: `Metrics::new` sanitises a non-finite scale factor and floors the size at 1;
  `rail_max` is at least 360, above `rail_min` 180, so the panel clamp cannot get min above max.
- Other `clamp` calls in `gallery.rs` that could panic on min above max: `step` returns before the
  clamp when nothing is shown; `sample_under` floors width and height at 1; the crop body drag clamps
  to `1.0 - w` where `w` comes from a crop rectangle already held to at most 1.
- Thumbnail loader (`fotella-ui/src/loader.rs`): the UI side unwraps the queue mutex, which would
  panic on the main thread if a loader thread had poisoned it. Under that lock the loader thread only
  pops, compares and waits; the decode and the edit render run unlocked, so a decode panic kills
  that loader thread and prints to stderr without poisoning the lock or aborting the process.

Most probable cause: unproven. Nothing I read in Fotella's own event handlers can panic on the inputs
those events carry. The remaining candidates are in code this session could not read or run: iced's
and wgpu's handling of a window event (resize, scale factor, surface reconfigure) on that display,
and the update path for a real photo set, which smoke never exercises. I am not naming one of them as
probable; the evidence does not favour any.

The experiments that settle it, cheapest first:

1. Check Hermes's scratch logs under `~/.hermes/cache/scratch/` for the stderr of the 2026-10-23
   17:38 launch. Hermes redirects dispatched commands with `> log 2>&1`; if it launched this run the
   same way, the original `panicked at` line is already on disk.
2. Josh runs the `osascript` command above (or the original Hermes
launch) with this build. On an abort, the first record in `~/Library/Logs/Fotella/fotella-panic.log`
is the message and the raising frame. Moving the window between the built-in screen and the Dell,
resizing it, and opening a photo in the lightbox during the first 10 seconds exercises every event
path the brief lists.

Guard left in place: the hook. I found no panic I could prove reachable from an event, so I converted
nothing into a fallback; guarding `expect`s on built-in profiles would hide nothing real.

## The four `fotella-raw-worker` aborts (11:13, 14:23, 14:38, 18:20)

Most probable cause: test runs, not user decodes. `worker_death_is_reported_as_decode_error` runs the
real worker with `probe abort`, which calls `std::process::abort()` and produces exactly an
`abort() called` report with no message. The worker binary in `target/debug` was last built
2026-10-23 21:18, after all four reports, which is consistent with `cargo test` runs that day but does not exclude other causes. Hermes's
logs would show whether `cargo test` ran at 11:13, 14:23, 14:38 and 18:20. Unverified:
I could not list `~/Library/Logs/DiagnosticReports`. The check is whether `.ips` files for
`fotella-raw-worker` appeared at 2026-10-24 around 08:5x, when this session ran that test, and whether
the four reports' stacks show `fotella_raw_worker::probe` above `abort`.

## What changed

| File | Change |
|---|---|
| `crates/fotella-core/src/panic_log.rs` | new: the hook, its log path, `FOTELLA_PANIC_LOG` |
| `crates/fotella-core/src/lib.rs` | `pub mod panic_log;` |
| `crates/fotella-core/tests/panic_log.rs` | new: the non-unwinding panic test |
| `crates/fotella-app/src/main.rs` | install the hook first in `main`, print its path |
| `crates/fotella-image/src/bin/fotella-raw-worker.rs` | install the hook first in `main` |
| `crates/fotella-image/src/raw/isolated.rs` | the probe-only spawn sets `FOTELLA_PANIC_LOG` to a temp file |
| `crates/fotella-image/tests/raw_worker.rs` | new: `worker_panic_message_reaches_the_panic_log` |

No change to the render, edit or export paths. The v1 byte path is untouched and the goldens were not
regenerated.

## Gates observed

Measured on `a1b8938` plus the changes above, 2026-10-24.

- `cargo test --workspace --no-fail-fast`: 601 passed, 0 failed, 4 ignored, across 69 test binaries.
  The base recorded 599, 0, 4; the two added tests account for the difference.
- `cargo clippy --workspace --all-targets`: no warnings or errors from workspace code; the only line
  is the existing `block v0.1.6` future-incompatibility notice.
- `git diff --quiet HEAD -- crates/fotella-edit/tests/goldens crates/fotella-edit/tests/render_version.rs`
  exits 0.
- Codex ran an independent increment 9 and 10 verification in this tree at the same time; at the
  moment of measurement `git status` showed only this triage's files changed.

## What remains unproven

- The crash's panic message, raising frame and cause.
- Which event kinds winit 0.30.13 routes through `maybe_queue_event` on macOS.
- That the four worker aborts are test runs (circumstantial: consistent with test runs, no stack read).
- Behaviour under the exact `osascript` launch: not run.
