# Images and thumbnails

`fotella-image`, `fotella-thumb`

## Decoding

Decoding turns a file on disk into pixels. Two rules govern it.

**The format comes from the content, not the filename.** A file named `.jpg` that is really a PNG decodes
correctly, because a camera, a phone or an old piece of software has written a mislabelled file at some
point in every large photo collection.

**A bad image is an error, not a crash.** A malformed or truncated file returns a typed error. It does not
panic, and it does not take down the process. This is why decoding happens off the main thread.

JPEG and PNG decode today, through the `image` crate with only those two features enabled. The wider set
that the design calls for, including HEIC, AVIF and JPEG XL, is not implemented, but the extensions are
recognised now so that a scan does not silently drop files it will be able to open later.

The extension list lives in `fotella-image` and is imported by everything else, with a test asserting the
tiers and the flat list cannot drift apart.

## Thumbnails

A thumbnail is a small copy of a picture, generated once and reused. Generating them eagerly for a large
library is the difference between a grid that appears instantly and one that fills in over minutes.

**The cache key is the answer to "has this changed?"** A key is a hash of the file path, the file's
modification time in nanoseconds, and the requested size. Change any one and the key misses; leave all three
alone and a rescan is free. This is what makes re-indexing a folder cheap.

**The store is packed, not one file per thumbnail.** A single file holds every thumbnail's bytes back to
back, and a single index maps each key to its offset, length and dimensions. One large file is dramatically
kinder to a filesystem than a hundred thousand small ones, and the index can be swapped atomically, so a
crash mid-write cannot leave a half-updated cache.

This is fotella's own replacement for the legacy photo manager's block-file thumbnail store, which the design deliberately
declines to read: thumbnails are rebuildable, so reading someone else's cache format buys nothing.

**Generation runs in a worker pool.** Workers decode and scale; the cache itself stays on one thread, so it
needs no lock and there is exactly one writer. A failure is reported per item and never kills a worker.

Measured on this machine, on a corpus of 1,127 real JPEGs: about **615 thumbnails per second**, all 1,127
in roughly 1.8 seconds of generation after the first screen, with no failures, using 9 decode workers on 10
cores. Max resident memory 498 MB.

## What is not done

- Only JPEG and PNG decode. RAW, HEIC, AVIF and JPEG XL are recognised but not decodable.
- Thumbnails are PNG. A cheaper format for a throwaway cache is likely worth doing.
- The corpus was derivative files from a Photos library, 768x1024 up to 2365x1330, not camera originals.
  Real 12 megapixel files will decode more slowly.
