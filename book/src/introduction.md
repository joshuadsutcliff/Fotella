# fotella

fotella is a native, offline-first photo manager for the desktop, written in Rust.

It indexes the folders you already have, where they already are, instead of importing your photos into a
library of its own. It keeps edits in small sidecar files next to your pictures, so your originals are never
touched and your edit history survives losing the program. It puts a fast, dense grid of thumbnails in
front of the whole thing, the way the legacy photo manager did, and it treats an unreadable or missing value as something to
say plainly rather than something to render as a zero.

## What it is trying to be

Three things, in order of importance.

**A photo manager you can still use in ten years.** The library format is documented, the index is
rebuildable from the photos themselves, and nothing about your library depends on a service staying alive.

**Honest about what it does not know.** If a thumbnail cannot be decoded, or a face cannot be recognised, or
a sensor reading is unavailable, the program says so. It does not substitute a plausible number.

**Fast enough that the grid never feels like work.** A scroll through tens of thousands of images should
hold its frame rate on ordinary hardware.

## Where it came from

fotella exists because Google's legacy photo manager was good, and is gone. The legacy photo manager was discontinued in 2016, its
installer was removed from Google's site, and the last Mac build was a 32-bit application that modern macOS
cannot run at all. This project began by taking the legacy photo manager apart, on a machine where it can only be run at all
through a Windows compatibility layer, to recover the parts worth keeping.

That work is recorded in [Inspiration](inspiration.md), and it shapes the design directly. The in-place
folder model, the sidecar edit files and the dense thumbnail grid are all the legacy photo manager's ideas, deliberately
retained. The parts of the legacy photo manager that were tied to dead services, or that were 2006-era engineering, are
deliberately not retained.

## What state it is in

Early, and honest about it. See [Status](status.md) for exactly what works today. As of this writing the
program can scan a folder, index it, decode JPEG and PNG, generate and cache thumbnails, and display them
in a zoomable grid with a lightbox. Most of the feature set is not built yet.

Nothing in this book describes something that has not been built or decided. Where a thing is planned but
absent, it says so.
