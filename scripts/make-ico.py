#!/usr/bin/env python3
"""Pack PNG files into a Windows ICO container (stdlib only).

Usage: python3 -I scripts/make-ico.py OUT.ico PNG [PNG ...]

Each PNG must be square, at most 256 pixels, and is stored as-is (PNG
payload). A width/height byte of 0 means 256.
"""
import struct
import sys


def png_size(data):
    if data[:8] != b"\x89PNG\r\n\x1a\n" or data[12:16] != b"IHDR":
        raise SystemExit("not a PNG")
    return struct.unpack(">II", data[16:24])


def main(argv):
    if len(argv) < 3:
        raise SystemExit(__doc__)
    out, paths = argv[1], argv[2:]
    images = []
    for p in paths:
        with open(p, "rb") as f:
            data = f.read()
        w, h = png_size(data)
        if w != h or w > 256:
            raise SystemExit("%s: need square <= 256, got %dx%d" % (p, w, h))
        images.append((w, data))
    images.sort(key=lambda t: t[0])
    header = struct.pack("<HHH", 0, 1, len(images))
    offset = 6 + 16 * len(images)
    entries = b""
    payload = b""
    for w, data in images:
        b = 0 if w == 256 else w
        entries += struct.pack("<BBBBHHII", b, b, 0, 0, 1, 32, len(data), offset)
        payload += data
        offset += len(data)
    with open(out, "wb") as f:
        f.write(header + entries + payload)


main(sys.argv)
