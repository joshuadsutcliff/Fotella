#!/usr/bin/env bash
# Regenerate the README screenshots in assets/screenshots/ from the running
# Fotella app, on the synthetic sample library only.
#
# Usage: bash scripts/capture-screenshots.sh
#   FOTELLA_SKIP_BUILD=1   reuse the existing target/debug build instead of
#                          running scripts/build-app.sh first.
#
# Method: the app's own scripted screenshot. Each view is one launch of
# target/debug/fotella with --edit-script; the script drives the UI with the
# app's step vocabulary (back, open=<n>, tab=effects, effect=bw, sepia=<n>,
# menu=file, wait=<ms>) and its screenshot=<file.png> step writes the frame
# the app's window just rendered (iced window screenshot, RGBA, window
# content only). The script then runs out of steps, prints "EDIT done" and
# the app exits by itself. Consequences:
#   - No desktop, wallpaper, other windows, notifications or menu-bar items can
#     appear: only the app's own rendered surface is written.
#   - The native macOS title bar is not in the image (it is drawn by the
#     window server, not by the app).
#   - No Screen Recording or Accessibility permission is needed.
#
# State: index, thumbnail cache, settings and prefs live under /tmp, never in
# the user's cache or preferences. The only library ever opened is
# /tmp/fotella-samples (scripts/make-sample-photos.py: procedurally generated
# images, no third-party or personal material). The B&W edit writes a
# .fotella.ini sidecar beside the photo in /tmp/fotella-samples/Landscapes;
# the script removes the sidecars before and after the run.
#
# Status: this script ran end to end on 2026-11-07 on macOS (Apple M4, display
# at scale 1, so 1440x900 frames) and exited 0, after a fix: the resize step
# now downscales only when the width exceeds 2000, because `sips -Z` also
# enlarges and had turned 1x 1440x900 frames into 2000x1250. The launches
# differ from the 2026-11-02 ones only in where the index lives (state dir
# instead of a top-level /tmp file) and in removing the edit sidecar with
# `find -delete` instead of an in-app `undo` run.
#
# Not producible this way: a small-thumbnail grid. Scripted runs ignore the
# saved session (gallery.rs session_of: "none for a scripted or smoke run"),
# so a pre-seeded thumbnail_size is not restored, and the script vocabulary
# has no zoom step. Capturing View > Small Thumbnails needs a real click
# (cliclick or System Events) plus an OS window capture
# (screencapture -x -o -l <window id>), which is a manual step today.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
target="${CARGO_TARGET_DIR:-$root/target}"
BIN="$target/debug/fotella"
SAMPLES=/tmp/fotella-samples
WORK=/tmp/fotella-capture
OUT="$root/assets/screenshots"
WINDOW=1440x900

mkdir -p "$WORK" "$OUT"

# Sample library: generate it if missing.
if [[ ! -d "$SAMPLES" ]]; then
    python3 "$root/scripts/make-sample-photos.py" "$SAMPLES"
fi

# Build (debug) unless asked to reuse the existing build.
if [[ "${FOTELLA_SKIP_BUILD:-0}" != "1" ]]; then
    "$root/scripts/build-app.sh"
fi
[[ -x "$BIN" ]] || { echo "error: missing $BIN" >&2; exit 1; }

# shoot <view> <edit-script steps before the screenshot>
# Writes $OUT/<view>.png at the window's pixel size (1440x900 on a 1x
# display; on a 2x display it is 2880x1800 and is downscaled to 2000 px).
shoot() {
    local view="$1" steps="$2"
    local state="$WORK/state-$view"
    local log="$WORK/$view.log"
    rm -rf "$state"
    mkdir -p "$state"
    find "$SAMPLES" -name .fotella.ini -delete

    "$BIN" "$SAMPLES" \
        --index "$state/idx.sqlite" --thumbs "$state/thumbs" \
        --settings "$state/settings.json" --prefs "$state/prefs.json" \
        --window "$WINDOW" \
        --edit-script "$steps,screenshot=$OUT/$view.png,wait=1000" \
        >"$log" 2>&1 </dev/null

    grep -q '^EDIT done' "$log" || { echo "error: $view script did not finish; log: $log" >&2; exit 1; }
    grep '^EDIT screenshot' "$log"
    # Downscale only: sips -Z also upscales, which would blow a 1x 1440x900
    # frame up to 2000x1250.
    local w
    w=$(sips -g pixelWidth "$OUT/$view.png" | awk '/pixelWidth/{print $2}')
    if (( w > 2000 )); then
        sips -Z 2000 "$OUT/$view.png" >/dev/null
    fi
}

# Library: the app opens on the first photo in script mode, so go back first.
# Folder list (Colour Studies, Patterns, Landscapes) and the default grid.
shoot library "back,library,wait=4000"

# Edit screen: entry 15 is Landscapes/05-alpine-lake.jpg (sections are
# Colour Studies 0-4, Patterns 5-10, Landscapes 11-16); the `edit` steps
# print photo=<file> to the log so the index can be checked. B&W is applied
# from the Effects tab.
shoot edit "open=15,edit,tab=effects,effect=bw,edit,wait=3000"
grep -q 'photo=05-alpine-lake.jpg' "$WORK/edit.log" ||
    { echo "error: open=15 is not 05-alpine-lake.jpg; check the folder order in $WORK/edit.log" >&2; exit 1; }

# Edit screen: entry 12 is Landscapes/02-sunset-hills.jpg. effect=sepia only
# opens the Sepia slider at 0.00; sepia=1 sets the amount, which applies it.
shoot edit-sepia "open=12,edit,tab=effects,effect=sepia,sepia=1,edit,wait=3000"
grep -q 'photo=02-sunset-hills.jpg' "$WORK/edit-sepia.log" ||
    { echo "error: open=12 is not 02-sunset-hills.jpg; check the folder order in $WORK/edit-sepia.log" >&2; exit 1; }

# File menu open over the library, showing Keep Metadata on Export.
shoot file-menu "back,library,wait=4000,menu=file,wait=500"

# Leave the sample folders as generated.
find "$SAMPLES" -name .fotella.ini -delete
echo "done: $OUT"
