# RAW Support

Fotella opens camera RAW files from Canon (CR2, CR3, CRW), Nikon (NEF), Sony (ARW), Fujifilm (RAF), Panasonic (RW2),
Olympus (ORF), Pentax (PEF), and Adobe (DNG), and more.

## The RAW worker

RAW files decode in a separate process, `fotella-raw-worker`. The app starts it with a version handshake, a 30-second
timeout, and a memory ceiling. A damaged or oversized RAW file can fail or time out in the worker. The app keeps running.

## Licence

The RAW engine is `rawler` 0.8.0, licensed LGPL-2.1. It is linked only into `fotella-raw-worker`, behind an
off-by-default feature. The `fotella` app executable does not link it. Notices are in `THIRD-PARTY-NOTICES.md`.

## Building with RAW

Use `scripts/build-app.sh`. It builds the app and the worker, and places the worker beside the app.

```sh
scripts/build-app.sh --release
```

A plain `cargo build -p fotella-app` builds the app alone. It starts with a "RAW support unavailable" notice.

## Memory

RAW decode reserves a fixed amount of memory for each format. On a machine with little free memory, Fotella can refuse a
RAW file that would fit. See [Known Limits](Known-Limits.md).

Related pages: [Importing Photos](Importing-Photos.md), [Architecture](Architecture.md).
