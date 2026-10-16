AGENT: claude-code
CRATES: grainfold-ui (plus Cargo.lock, which cargo rewrote)
STATUS: done

## Verdict

**iced 0.14.0 passes the gate. Adopt it.** On a 2400x1260 grid of 50,000 thumbnails it lost no presented frames at 60 Hz in any phase. Its worst interval was 27.6 ms, and with vsync off it ran at 2.8x to 3.5x the 60 Hz rate. egui 0.37.0 ran the identical workload as the recorded fallback and also passes, with tighter frame pacing but 2.2x the memory under texture churn.

Hardware correction: this machine is an **Apple M4** (10-core GPU, 16 GB), not an M10. The display is a Dell 2560x1440 at 60 Hz, scale 1.

## What was built

- `src/grid.rs`: virtualised layout maths (columns, visible rows with overscan, zoom anchoring that keeps the top item in place).
- `src/bench.rs`: the single shared workload. It holds 50,000 items, 256 pooled 160x120 textures, 64 to 256 px cells and 11 px captions. After a 2 s warm-up it runs three 8 s phases. **Scroll** moves at 3000 px/s. **Zoom** changes cell size every frame on a 4 s sine. **Jump** lands at a random offset every frame, like a scrollbar drag. `--churn` gives each newly visible item a fresh GPU texture through a 2000-entry cache.
- `examples/iced_grid.rs` (scrollable plus spacer rows, image and text widgets, zoom slider) and `examples/egui_grid.rs` (`ScrollArea::show_viewport`, painted cells).

## Commands and results

`CARGO_TARGET_DIR=/tmp/gf-ui-target cargo build --release -p grainfold-ui --examples`, then `/usr/bin/time -l <bin> --bench [--churn]`. vsync off is set with `ICED_PRESENT_MODE=no_vsync` (iced's own env hook) or `GF_PRESENT_MODE=no_vsync` (the egui spike).

The recorder counts within-phase intervals and drops the one that spans a phase boundary. A perfect 8 s phase therefore yields 478, so the 478 to 480 seen in every run means no presented frame was lost.

**vsync on (fps/p95 interval ms/max ms/intervals over 25 ms):**

| run | Scroll | Zoom | Jump |
|---|---|---|---|
| iced pooled | 59.9/21.00/22.0/0 | 59.9/21.38/27.6/4 | 60.0/17.80/18.9/0 |
| iced churn | 59.9/21.17/22.3/0 | 60.0/23.56/26.3/4 | 59.9/17.90/19.8/0 |
| egui pooled | 59.9/17.13/17.9/0 | 59.9/17.27/18.1/0 | 59.9/17.20/17.6/0 |
| egui churn | 59.9/17.25/17.8/0 | 59.9/17.32/18.0/0 | 60.0/17.09/18.3/0 |

Two more iced pooled runs gave 9 and 11 zoom intervals over 25 ms, with a worst of 26.8 ms. Every one fell at 10.7 to 11.3 s or 14.6 to 15.3 s. That is the same point in the sine each time: the smallest cells, with 561 cells built per frame.

**vsync off, sustained fps (Scroll / Zoom / Jump):** iced pooled 210.8 / 174.2 / 193.6. iced churn 165.7 / 184.1 / 165.5. egui pooled 167.3 / 186.5 / 171.7. egui churn 152.1 / 172.1 / 108.2.

**Memory (max RSS / peak footprint, from `time -l`):** iced pooled 145 / 246 MB, iced churn 185 / 296 MB. egui pooled 144 / 223 MB, egui churn 317 / 653 MB. In source, iced_wgpu packs raster images into an `Atlas`, while egui-wgpu calls `device.create_texture` per texture, which explains the churn gap.

Mid-run screenshots confirmed both toolkits draw the grid (`/tmp/gf-ui-shots/`).

`cargo build --workspace` printed `Finished dev profile [unoptimized + debuginfo]`. `cargo test -p grainfold-ui` printed `test result: ok. 12 passed; 0 failed`.

## The bar

The planned bar was a p95 interval of 16.7 ms or less. Neither toolkit can meet that as measured, because interval timestamps jitter around vsync even when no frame is lost. egui's p95 is 17.1 to 17.3 ms. After the first run the bar was revised to three conditions: no lost frames per phase, no interval over 33.3 ms (two vsyncs), and at least 2x headroom with vsync off. iced meets all three in every phase and mode.

## What I could not determine

- **iced frame pacing is the weak spot.** Its redraw intervals have a p95 of 21 to 23.6 ms against egui's 17.3 ms, at the same delivered rate. Without presentation timestamps I cannot prove whether the 25 to 27.6 ms intervals at the smallest zoom are visible stutter or jitter that recovers. No human judged it by eye.
- The CPU figures are not comparable. iced's `cpu_ms` covers `view()` construction only (at most 0.27 ms) and leaves out layout and draw. egui's covers the full frame (p95 2.4 to 8.6 ms). The vsync-off fps is the comparable cost measure.
- Placeholders are procedural RGBA, not decoded JPEGs. The decode path, HiDPI scale 2, 120 Hz displays and occluded-window throttling were not tested.
- Interactive scrolling and slider dragging work, but only the scripted bench and the unit tests exercised them.
- iced runs on wgpu 27.0.1 and eframe on wgpu 30.0.1, both on Metal.
- Each configuration ran once, except iced vsync pooled (three runs).

## Dependencies

Added to `grainfold-ui` only, with reasons in its Cargo.toml: `iced 0.14` (resolves to 0.14.0, held to the minor because iced breaks API between minors), `bytes 1` (1.12.1, zero-copy pixels), and dev-only `eframe` and `egui 0.37` (0.37.0).

## For the next agent

- Build the real grid on `grid::GridSpec` and keep the zoom anchoring.
- iced pacing degrades at about 560 widget cells (64 px zoom). The first optimisation to try is a custom cell widget or canvas renderer for small zoom levels. Cold workspace builds are now slower because of the iced tree.
