#!/usr/bin/env python3
"""Measure RAW worker peak memory and print per-run rows for results.tsv.

results.tsv in this directory is the frozen evidence behind the measured
reservations in src/raw/memory.rs. A unit test recomputes the constants from it,
so a reservation cannot change without a matching row here.

The driver measures the worker it is pointed at, and refuses any other build,
because a peak only describes the binary that produced it. The historical rows
in results.tsv use the legacy worker recorded in its metadata. Newly appended
samples carry their exact worker digest on the #sample line, so rows from a later
measurement batch remain attributable without relabeling historical evidence.

Each row is one complete `decode-managed` run: dummy probe and full decode in one
process, started fresh, sequentially. Runs on a loaded machine are still valid,
since the high water is a per-process figure.

Usage, from the repository root, after
`cargo build --offline --locked --release -p fotella-image --features rawler --bin fotella-raw-worker`:

    python3 crates/fotella-image/measurements/raw-reservations/measure.py \
        --worker target/release/fotella-raw-worker FILE [FILE ...] > rows.tsv

Files are named <make>-<model>-<site id>.<ext>, matching ci/raw-corpus/manifest.json.
Rows go to stdout. The `#sample` lines give each file's digest, for the header.
"""

import argparse
import hashlib
import os
import pathlib
import subprocess
import sys
import tempfile
import time

PINNED_RAWLER_VERSION = "0.8.0"
PINNED_WORKER_SHA256 = "dbc38b5f51c207bde3e9786cf6a45149a587ebc9f1b2d1d67f23948f85946831"
RUNS_PER_FILE = 5
MAX_SAMPLES = "400000000"


def sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for chunk in iter(lambda: handle.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--worker", required=True, type=pathlib.Path)
    parser.add_argument("files", nargs="+", type=pathlib.Path)
    args = parser.parse_args()

    worker = args.worker.resolve()
    actual = sha256(worker)
    if actual != PINNED_WORKER_SHA256:
        sys.exit(f"worker digest {actual} is not the pinned {PINNED_WORKER_SHA256}")

    env = dict(os.environ, FOTELLA_RAW_WORKER_REPORT_RSS="1")
    with tempfile.TemporaryDirectory() as scratch:
        frame = pathlib.Path(scratch) / "frame.ftrw"
        for path in sorted(args.files, key=lambda item: item.name):
            print(
                f"#sample\t{path.name}\t{sha256(path)}\t{PINNED_WORKER_SHA256}",
                flush=True,
            )
            for run in range(1, RUNS_PER_FILE + 1):
                started = time.monotonic()
                proc = subprocess.run(
                    [str(worker), "decode-managed", str(path.resolve()), str(frame), MAX_SAMPLES],
                    input="AUTHORIZE\n",
                    text=True,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                    env=env,
                )
                seconds = time.monotonic() - started
                frame.unlink(missing_ok=True)
                peaks = dict(
                    line.split("=", 1)
                    for line in proc.stderr.splitlines()
                    if line.startswith("FOTELLA_PEAK_")
                )
                rss = int(peaks.get("FOTELLA_PEAK_RSS_BYTES", 0))
                footprint = int(peaks.get("FOTELLA_PEAK_FOOTPRINT_BYTES", 0))
                if proc.returncode or not rss or not footprint:
                    sys.exit(f"{path.name} run {run} exit {proc.returncode}: {proc.stderr}")
                # FTRP1 identity width height channels layout bits storage samples payload source
                probe = proc.stdout.strip().split("\t")
                print(
                    "\t".join(
                        [path.name, str(run), probe[2], probe[3], probe[10], str(rss), str(footprint)]
                    ),
                    flush=True,
                )
                print(f"{path.name} run {run}: {max(rss, footprint)} B, {seconds:.1f} s", file=sys.stderr)


if __name__ == "__main__":
    main()
