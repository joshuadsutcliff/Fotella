#!/usr/bin/env python3
"""compare.py expected.(png|ppm) actual.(ppm|png): print one JSON line of metrics.

best_shift = (dx, dy) in -3..3 minimising MAD of expected[x,y] vs actual[x+dx,y+dy],
on a row/column subsample. Size mismatch is reported; if both dims are within 2 cells
the common area is compared."""
import json
import sys
import zlib
from operator import sub

TILE = 32


def read_png(data):
    pos, idat, ihdr = 8, b"", None
    while pos < len(data):
        n = int.from_bytes(data[pos:pos + 4], "big")
        tag = data[pos + 4:pos + 8]
        body = data[pos + 8:pos + 8 + n]
        if tag == b"IHDR":
            ihdr = body
        elif tag == b"IDAT":
            idat += body
        pos += 12 + n
    w, h = int.from_bytes(ihdr[0:4], "big"), int.from_bytes(ihdr[4:8], "big")
    if ihdr[8] != 8 or ihdr[9] != 2 or ihdr[12] != 0:
        raise ValueError("only 8-bit RGB non-interlaced PNG supported")
    raw = zlib.decompress(idat)
    stride = w * 3
    rows, prev = [], bytearray(stride)
    for y in range(h):
        base = y * (stride + 1)
        ft = raw[base]
        cur = bytearray(raw[base + 1:base + 1 + stride])
        if ft == 1:
            for i in range(3, stride):
                cur[i] = (cur[i] + cur[i - 3]) & 255
        elif ft == 2:
            for i in range(stride):
                cur[i] = (cur[i] + prev[i]) & 255
        elif ft == 3:
            for i in range(stride):
                a = cur[i - 3] if i >= 3 else 0
                cur[i] = (cur[i] + ((a + prev[i]) >> 1)) & 255
        elif ft == 4:
            for i in range(stride):
                a = cur[i - 3] if i >= 3 else 0
                b = prev[i]
                c = prev[i - 3] if i >= 3 else 0
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                pr = a if pa <= pb and pa <= pc else (b if pb <= pc else c)
                cur[i] = (cur[i] + pr) & 255
        rows.append(bytes(cur))
        prev = cur
    return w, h, rows


def read_ppm(data):
    toks, pos = [], 0
    while len(toks) < 4:
        while data[pos:pos + 1].isspace():
            pos += 1
        s = pos
        while not data[pos:pos + 1].isspace():
            pos += 1
        toks.append(data[s:pos])
    pos += 1
    if toks[0] != b"P6" or toks[3] != b"255":
        raise ValueError("only P6 maxval 255 PPM supported")
    w, h = int(toks[1]), int(toks[2])
    return w, h, [data[pos + y * w * 3: pos + (y + 1) * w * 3] for y in range(h)]


def load(path):
    with open(path, "rb") as f:
        d = f.read()
    return read_png(d) if d[:4] == b"\x89PNG" else read_ppm(d)


def main(argv):
    spec_path = None
    if "--spec" in argv:
        i = argv.index("--spec")
        spec_path = argv[i + 1]
        argv = argv[:i] + argv[i + 2:]
    if len(argv) != 3:
        sys.stderr.write(__doc__)
        return 2
    ew, eh, er = load(argv[1])
    aw, ah, ar = load(argv[2])
    res = {"expected_size": [ew, eh], "actual_size": [aw, ah],
           "size_match": (ew, eh) == (aw, ah)}
    if not res["size_match"]:
        if abs(ew - aw) > 2 or abs(eh - ah) > 2:
            res["note"] = "size mismatch beyond 2 cells, no pixel comparison"
            print(json.dumps(res))
            return 0
        res["note"] = "size mismatch within 2 cells, compared on common area"
    w, h = min(ew, aw), min(eh, ah)
    er = [r[:w * 3] for r in er[:h]]
    ar = [r[:w * 3] for r in ar[:h]]
    total, over = 0, 0
    tiles = {}
    for y in range(h):
        d = [abs(v) for v in map(sub, er[y], ar[y])]
        total += sum(d)
        over += sum(1 for a, b, c in zip(d[0::3], d[1::3], d[2::3])
                    if a > 8 or b > 8 or c > 8)
        ty = y // TILE
        for tx in range((w + TILE - 1) // TILE):
            tiles[(tx, ty)] = tiles.get((tx, ty), 0) + sum(d[tx * TILE * 3:(tx + 1) * TILE * 3])
    best_t, best_v = None, -1.0
    for (tx, ty), s in tiles.items():
        n = (min(TILE, w - tx * TILE)) * (min(TILE, h - ty * TILE)) * 3
        v = s / n
        if v > best_v:
            best_t, best_v = (tx, ty), v
    res["compared_area"] = [w, h]
    res["mad"] = round(total / (w * h * 3), 4)
    res["max_tile_mad"] = round(best_v, 4)
    res["max_tile_xy_cells"] = [best_t[0] * TILE, best_t[1] * TILE]
    res["max_tile_at"] = res["max_tile_xy_cells"]
    if spec_path:
        with open(spec_path) as f:
            rects = json.load(f)["rects"]
        worst, widx = -1, None
        for idx, r in enumerate(rects):
            if r.get("kind") != "patch":
                continue
            x0, x1 = r["x"] + 3, r["x"] + r["w"] - 3
            y0, y1 = r["y"] + 3, r["y"] + r["h"] - 3
            x1, y1 = min(x1, w), min(y1, h)
            n = (x1 - x0) * (y1 - y0)
            if n <= 0:
                continue
            sums = [0, 0, 0]
            for y in range(y0, y1):
                row = ar[y]
                for c in range(3):
                    sums[c] += sum(row[x0 * 3 + c:x1 * 3:3])
            d = max(abs(sums[c] / n - r["rgb"][c]) for c in range(3))
            if d > worst:
                worst, widx = d, idx
        res["patch_max_delta"] = round(worst, 4)
        res["patch_worst"] = widx
    res["frac_over_8"] = round(over / (w * h), 6)
    # best_shift on a subsample: every 6th row plus rows touching a horizontal edge
    # of the expected image (so dy is determined), full width within a 3-cell margin.
    yset = set(range(3, h - 3, 6))
    for y in range(4, h - 3):
        if er[y] != er[y - 1]:
            yset.update((y - 1, y))
    ys = sorted(v for v in yset if 3 <= v < h - 3)
    m = 3
    sums = {}
    for y in ys:
        a = er[y][m * 3:(w - m) * 3]
        for dy in range(-3, 4):
            rb = ar[y + dy]
            for dx in range(-3, 4):
                b = rb[(m + dx) * 3:(w - m + dx) * 3]
                sums[(dx, dy)] = sums.get((dx, dy), 0) + sum(map(abs, map(sub, a, b)))
    bs = min(sums, key=lambda k: (sums[k], abs(k[0]) + abs(k[1])))
    res["best_shift"] = list(bs)
    res["best_shift_mad"] = round(sums[bs] / (len(ys) * (w - 2 * m) * 3), 4)
    res["zero_shift_mad_sub"] = round(sums[(0, 0)] / (len(ys) * (w - 2 * m) * 3), 4)
    print(json.dumps(res))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
