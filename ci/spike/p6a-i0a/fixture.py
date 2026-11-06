#!/usr/bin/env python3
"""Fixture spec and painter for the p6a-i0a raster oracle. Stdlib only.

Page: US Letter 612x792 pt at 100 DPI = 850x1100 cells. All edges on whole cells.
Spec is a list of rects in cells plus sRGB colour, so other drawers can paint it.
CLI:
  fixture.py write-spec out.json [--variant V]
  fixture.py paint VARIANT out.png [--shift N] [--red-delta N]
  fixture.py paint-raw VARIANT out.rgb [--shift N] [--red-delta N]   (raw top-down RGB8)
"""
import colorsys
import json
import struct
import sys
import zlib

W, H = 850, 1100
PAGE_PT = (612, 792)
DPI = 100
VARIANTS = ("base", "neg_wrong_photo", "neg_wrong_crop", "neg_wrong_colour")

WHITE = (255, 255, 255)
BLACK = (0, 0, 0)


def _r(x, y, w, h, rgb, kind):
    return {"x": x, "y": y, "w": w, "h": h, "rgb": list(rgb), "kind": kind}


def _frame():
    # 2-cell black frame inset 50 cells.
    x0, y0, x1, y1, t = 50, 50, W - 50, H - 50, 2
    return [
        _r(x0, y0, x1 - x0, t, BLACK, "frame"),
        _r(x0, y1 - t, x1 - x0, t, BLACK, "frame"),
        _r(x0, y0 + t, t, y1 - y0 - 2 * t, BLACK, "frame"),
        _r(x1 - t, y0 + t, t, y1 - y0 - 2 * t, BLACK, "frame"),
    ]


def _patches(layout):
    cols = [(255, 0, 0), (0, 160, 0), (0, 0, 255),
            (200, 170, 40), (180, 60, 160), (30, 150, 170)]
    if layout == "a":
        rects = [(90, 90, 140, 100), (300, 120, 100, 150), (480, 90, 170, 80),
                 (120, 260, 90, 130), (560, 230, 120, 140), (330, 330, 150, 90)]
    else:
        rects = [(560, 100, 120, 130), (100, 330, 160, 70), (330, 90, 90, 160),
                 (450, 300, 140, 100), (100, 100, 150, 180), (650, 300, 100, 90)]
    return [_r(x, y, w, h, c, "patch") for (x, y, w, h), c in zip(rects, cols)]


def _grey_ramp(x, y):
    out = []
    for i in range(64):
        g = round(i * 255 / 63)
        out.append(_r(x + 8 * i, y, 8, 60, (g, g, g), "grey_ramp"))
    return out


def _colour_ramp(x, y):
    out = []
    for i in range(32):
        r, g, b = colorsys.hsv_to_rgb(i / 32.0, 0.9, 0.9)
        out.append(_r(x, y + 10 * i, 60, 10,
                      (round(r * 255), round(g * 255), round(b * 255)), "colour_ramp"))
    return out


def _bars(x, y, w, h):
    return [_r(x + 8 * i, y, 4, h, BLACK, "bars") for i in range(w // 8)]


def build_rects(variant, red_delta=12):
    rects = [_r(0, 0, W, H, WHITE, "background")]
    rects += _frame()
    if variant == "neg_wrong_photo":
        rects += _patches("b")
        rects += _grey_ramp(220, 800)
        rects += _colour_ramp(130, 450)
        rects += _bars(400, 430, 280, 200)
    else:
        rects += _patches("a")
        rects += _grey_ramp(100, 450)
        rects += _colour_ramp(720, 650)
        rects += _bars(100, 600, 400, 200)
    if variant == "neg_wrong_colour":
        for r in rects:
            if r["kind"] == "patch":
                r["rgb"][0] = max(0, min(255, r["rgb"][0] + red_delta))
    return rects


def spec(variant="base", red_delta=12):
    return {"version": 1, "page_pt": list(PAGE_PT), "dpi": DPI, "cells": [W, H],
            "variant": variant, "rects": build_rects(variant, red_delta)}


def paint_rects(rects):
    rows = [bytearray(WHITE * W) for _ in range(H)]
    for r in rects:
        px = bytes(r["rgb"]) * r["w"]
        for yy in range(r["y"], r["y"] + r["h"]):
            rows[yy][r["x"] * 3:(r["x"] + r["w"]) * 3] = px
    return rows


def translate(rows, n):
    out = []
    blank = bytearray(WHITE * W)
    for yy in range(H):
        if yy < n:
            out.append(bytearray(blank))
        else:
            src = rows[yy - n]
            out.append(bytearray(WHITE * n) + src[:(W - n) * 3])
    return out


def write_png(path, rows):
    def chunk(tag, data):
        c = struct.pack(">I", len(data)) + tag + data
        return c + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)
    raw = b"".join(b"\x00" + bytes(r) for r in rows)
    png = b"\x89PNG\r\n\x1a\n"
    png += chunk(b"IHDR", struct.pack(">IIBBBBB", W, H, 8, 2, 0, 0, 0))
    png += chunk(b"sRGB", b"\x00")
    png += chunk(b"pHYs", struct.pack(">IIB", 3937, 3937, 1))
    png += chunk(b"IDAT", zlib.compress(raw, 9))
    png += chunk(b"IEND", b"")
    with open(path, "wb") as f:
        f.write(png)


def paint(variant, shift=1, red_delta=12):
    if variant == "neg_wrong_crop":
        return translate(paint_rects(build_rects("base")), shift)
    return paint_rects(build_rects(variant, red_delta))


def _opt(argv, name, default):
    if name in argv:
        i = argv.index(name)
        return int(argv[i + 1])
    return default


def main(argv):
    if len(argv) >= 3 and argv[1] == "write-spec":
        variant = "base"
        if "--variant" in argv:
            variant = argv[argv.index("--variant") + 1]
        with open(argv[2], "w") as f:
            json.dump(spec(variant, _opt(argv, "--red-delta", 12)), f, indent=1)
        return 0
    if len(argv) >= 4 and argv[1] == "paint" and argv[2] in VARIANTS:
        write_png(argv[3], paint(argv[2], _opt(argv, "--shift", 1),
                                 _opt(argv, "--red-delta", 12)))
        return 0
    if len(argv) >= 4 and argv[1] == "paint-raw" and argv[2] in VARIANTS:
        rows = paint(argv[2], _opt(argv, "--shift", 1), _opt(argv, "--red-delta", 12))
        with open(argv[3], "wb") as f:
            for r in rows:
                f.write(bytes(r))
        return 0
    sys.stderr.write(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
