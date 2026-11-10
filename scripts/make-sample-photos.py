#!/usr/bin/env python3
"""Generate a small, fully synthetic sample photo library for Fotella screenshots.

Every pixel is computed procedurally (Python 3 standard library only: zlib and
struct write the PNGs). Nothing is downloaded, photographed or traced, and the
images contain no faces and no text. Output is deterministic (fixed seeds).

Folders written: Landscapes/, Patterns/, Colour Studies/, plus PROVENANCE.txt.
Most files are converted to JPEG, and a few to TIFF, with macOS /usr/bin/sips;
where sips is absent the PNG is kept instead.

Usage: python3 scripts/make-sample-photos.py [out_dir]   (default /tmp/fotella-samples)

Large JPEG fixtures (WI-35): python3 scripts/make-sample-photos.py --megapixels N [--megapixels M ...] out_dir
writes large-<N>mp.jpg for each N (12, 24 and 48 are the recorded sizes) and nothing else. These are
baseline JPEGs encoded by this file alone, so the bytes are the same on every host and every Python 3;
their SHA-256 digests are recorded in ci/fixtures/large-jpeg.sha256. Check a run with:
    (cd out_dir && sha256sum -c --ignore-missing <repo>/ci/fixtures/large-jpeg.sha256)
"""
import colorsys, math, os, random, struct, subprocess, sys, time, zlib
from math import atan2, hypot, isqrt, pi, sin
from operator import add

SIPS = "/usr/bin/sips"


# ---------------------------------------------------------------- helpers
def clamp(v):
    return 0 if v < 0 else 255 if v > 255 else int(v + 0.5)


def lerp(a, b, t):
    return tuple(a[i] + (b[i] - a[i]) * t for i in range(3))


def rgb(c):
    return bytes(clamp(v) for v in c)


def hsv(h, s, v):
    return rgb([x * 255 for x in colorsys.hsv_to_rgb(h % 1.0, s, v)])


def ramp(stops, t):
    t = min(max(t, 0.0), 1.0)
    for (p0, c0), (p1, c1) in zip(stops, stops[1:]):
        if t <= p1:
            return lerp(c0, c1, (t - p0) / (p1 - p0) if p1 > p0 else 0)
    return stops[-1][1]


def affine(row, m, c):
    """Per-byte v*m+c on a packed RGB row; m and c are scalars or 3-tuples."""
    m = m if isinstance(m, tuple) else (m,) * 3
    c = c if isinstance(c, tuple) else (c,) * 3
    if m[0] == m[1] == m[2] and c[0] == c[1] == c[2]:
        return bytearray(row.translate(bytes(clamp(v * m[0] + c[0]) for v in range(256))))
    out = bytearray(len(row))
    for ch in range(3):
        out[ch::3] = bytes(row[ch::3]).translate(bytes(clamp(v * m[ch] + c[ch]) for v in range(256)))
    return out


def mix(row, col, a):
    return affine(row, 1 - a, tuple(v * a for v in col))


def add_noise(rows, rng, amp):
    n = 2 * amp + 1
    mod = bytes(v % n for v in range(256))
    tbl = bytes(clamp(i - amp) for i in range(256 + n))
    for i, row in enumerate(rows):
        nz = rng.getrandbits(8 * len(row)).to_bytes(len(row), "little").translate(mod)
        rows[i] = bytearray(map(tbl.__getitem__, map(add, row, nz)))


def write_png(path, w, h, rows):
    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)
    raw = b"".join(b"\x00" + bytes(r) for r in rows)
    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
                + chunk(b"IDAT", zlib.compress(raw, 6)) + chunk(b"IEND", b""))


def vgrad(w, h, stops, span=1.0):
    return [bytearray(rgb(ramp(stops, y / (h * span))) * w) for y in range(h)]


def disc(rows, w, h, cx, cy, r, col, glow, galpha):
    for y in range(max(0, cy - glow), min(h, cy + glow + 1)):
        row = rows[y]
        for x in range(max(0, cx - glow), min(w, cx + glow + 1)):
            d = hypot(x - cx, y - cy)
            i = 3 * x
            if d <= r:
                row[i:i + 3] = rgb(col)
            elif d < glow:
                a = galpha * (1 - (d - r) / (glow - r)) ** 2
                for k in range(3):
                    row[i + k] = int(row[i + k] + (col[k] - row[i + k]) * a)


def hills(rows, w, h, base, amp, rng, col, fr0=0.003, octs=3, limit=None):
    limit = h if limit is None else limit
    ph = [rng.uniform(0, 6.28) for _ in range(octs)]
    fr = [fr0 * rng.uniform(0.8, 1.2) * 2 ** i for i in range(octs)]
    c = rgb(col)
    for x in range(w):
        t = int(base + sum(amp / 2 ** i * sin(x * fr[i] + ph[i]) for i in range(octs)))
        i = 3 * x
        for y in range(max(t, 0), limit):
            rows[y][i:i + 3] = c


def ridge(w, hz, amp, rng, scale):
    ph = [rng.uniform(0, 6.28) for _ in range(5)]
    fr = [0.0045 * scale * 2 ** i for i in range(5)]
    norm = sum(0.55 ** i for i in range(5))
    sv = [sum(0.55 ** i * (1 - abs(sin(x * fr[i] + ph[i]))) for i in range(5)) / norm for x in range(w)]
    return [int(hz - amp * s) for s in sv], sv


def mountains(rows, w, hz, tops, rock, snow, snow_s, rng):
    nz = [rng.uniform(-0.04, 0.04) for _ in range(w)]
    for x in range(w):
        slope = tops[min(x + 8, w - 1)] - tops[max(x - 8, 0)]
        f = min(max(1 + 0.012 * slope, 0.7), 1.3)
        rc, sc = rgb([v * f for v in rock]), rgb([min(255, v * (0.8 + 0.2 * f)) for v in snow])
        i = 3 * x
        for y in range(max(tops[x], 0), hz):
            rows[y][i:i + 3] = sc if (snow_s and y < hz - snow_s + nz[x] * 200) else rc


def stars(rows, w, hz, rng, n):
    for _ in range(n):
        x, y, b = rng.randrange(1, w - 1), rng.randrange(1, hz), rng.randrange(120, 256)
        for dx, dy in ((0, 0),) if b < 200 else ((0, 0), (1, 0), (0, 1)):
            rows[y + dy][3 * (x + dx):3 * (x + dx) + 3] = bytes((b, b, min(255, b + 15)))


# ---------------------------------------------------------------- landscapes
def sky_hills(w, h, rng, stops, sun, cols, star_n=0, span=0.72):
    rows = vgrad(w, h, stops, span)
    disc(rows, w, h, int(sun[0] * w), int(sun[1] * h), sun[2], sun[3], sun[4], sun[5])
    if star_n:
        stars(rows, w, int(h * 0.55), rng, star_n)
    for base, amp, col in zip((0.62, 0.70, 0.79, 0.90), (40, 45, 50, 55), cols):
        hills(rows, w, h, base * h, amp, rng, col, fr0=0.003 * 1500 / w)
    return rows


def landscape_dawn(w, h, rng):
    return sky_hills(w, h, rng, [(0, (52, 70, 130)), (0.45, (170, 130, 170)), (0.75, (250, 170, 140)), (1, (255, 214, 160))],
                     (0.32, 0.60, 45, (255, 240, 200), 260, 0.6),
                     [(150, 120, 150), (110, 90, 125), (72, 62, 100), (40, 38, 70)])


def landscape_sunset(w, h, rng):
    return sky_hills(w, h, rng, [(0, (30, 40, 100)), (0.35, (120, 60, 120)), (0.65, (240, 100, 70)), (1, (255, 190, 90))],
                     (0.62, 0.58, 70, (255, 230, 150), 320, 0.65),
                     [(120, 60, 90), (85, 45, 75), (55, 32, 58), (28, 20, 38)])


def landscape_dusk(w, h, rng):
    return sky_hills(w, h, rng, [(0, (15, 20, 60)), (0.5, (70, 60, 130)), (0.8, (190, 110, 140)), (1, (240, 170, 150))],
                     (0.5, 0.68, 55, (255, 200, 170), 240, 0.5),
                     [(80, 70, 120), (55, 50, 95), (35, 34, 70), (18, 18, 40)])


def landscape_night(w, h, rng):
    return sky_hills(w, h, rng, [(0, (5, 8, 25)), (0.6, (15, 25, 60)), (1, (40, 50, 90))],
                     (0.72, 0.25, 40, (240, 240, 225), 160, 0.35),
                     [(30, 40, 70), (20, 28, 55), (12, 18, 38), (6, 9, 20)], star_n=450)


def lake_scene(w, h, rng, sky, sun, far_c, rock, snow, tree, haze):
    hz = int(h * 0.62)
    scale = 1500 / w
    rows = [bytearray(rgb(ramp(sky, min(y / hz, 1.0))) * w) for y in range(h)]
    disc(rows, w, h, int(sun[0] * w), int(sun[1] * h), sun[2], sun[3], sun[4], 0.5)
    far, _ = ridge(w, hz - 10, 0.22 * h, rng, scale * 1.3)
    mountains(rows, w, hz, far, far_c, snow, 0, rng)
    near, sv = ridge(w, hz, 0.4 * h, rng, scale)
    mountains(rows, w, hz, near, rock, snow, int(0.4 * h * 0.45), rng)
    hills(rows, w, h, hz - 28, 18, rng, tree, fr0=0.01 * scale, octs=4, limit=hz)
    for y in range(hz - 110, hz):
        rows[y] = mix(rows[y], haze, 0.6 * (y - hz + 110) / 110)
    ph = rng.uniform(0, 6)
    for k in range(h - hz):
        s = 3 * int(round(3 * sin(k * 0.35 + ph) * (0.3 + k / 250)))
        src = rows[max(0, hz - 1 - k)]
        row = affine(src[s:] + src[:s], (0.72, 0.78, 0.85), (6, 10, 18 + k * 0.05))
        rows[hz + k] = mix(row, tree, min(0.5, k / 500))
    hills(rows, w, h, h * 0.94, 22, rng, tree, fr0=0.004 * scale)
    return rows


def landscape_lake_day(w, h, rng):
    return lake_scene(w, h, rng, [(0, (60, 120, 200)), (0.6, (150, 195, 235)), (1, (225, 238, 245))],
                      (0.72, 0.2, 38, (255, 252, 235), 150), (150, 165, 190), (95, 100, 115), (245, 248, 252),
                      (28, 52, 44), (215, 228, 240))


def landscape_lake_sunset(w, h, rng):
    return lake_scene(w, h, rng, [(0, (40, 50, 110)), (0.55, (190, 90, 110)), (1, (250, 170, 100))],
                      (0.5, 0.5, 60, (255, 225, 160), 260), (140, 90, 120), (70, 50, 80), (250, 200, 190),
                      (22, 22, 36), (245, 160, 110))


# ---------------------------------------------------------------- patterns
def pattern_stripes(w, h, rng):
    pal = [(24, 110, 120), (240, 110, 90), (245, 232, 200), (22, 40, 80), (240, 180, 60), (120, 170, 150)]
    widths = [70, 130, 40, 100, 55, 150, 85]
    base, i, x = bytearray(), 0, 0
    while x < w:
        wd = widths[i % len(widths)]
        base += rgb(pal[i % len(pal)]) * min(wd, w - x)
        x += wd
        i += 1
    return [bytearray(base) for _ in range(h)]


def pattern_checks(w, h, rng):
    t = 100
    rows = []
    for tr in range((h + t - 1) // t):
        line = b"".join((rgb((244, 238, 224)) if (tr + tc) % 2 else hsv(tc * 0.07 + tr * 0.03, 0.7, 0.85)) * t
                        for tc in range(w // t + 1))[:3 * w]
        rows += [bytearray(line) for _ in range(t)]
    return rows[:h]


def pattern_rings(w, h, rng):
    n = isqrt((w // 2) ** 2 + (h // 2) ** 2) + 3
    tbl = [rgb([127 + 120 * sin(d / 14.0 + p) for p in (0, 2.1, 4.2)]) for d in range(n)]
    dx2 = [(x - w // 2) ** 2 for x in range(w)]
    return [bytearray(b"".join([tbl[isqrt(a + (y - h // 2) ** 2)] for a in dx2])) for y in range(h)]


def pattern_diagonal(w, h, rng):
    per = w // 5
    base = b"".join(hsv((x % per) / per, 0.55, 0.95) for x in range(w))
    rows = []
    for y in range(h):
        s = (y * 3) % len(base)
        rows.append(bytearray(base[s:] + base[:s]))
    return rows


def pattern_squares(w, h, rng):
    pal = [rgb(c) for c in ((20, 30, 70), (230, 90, 70), (245, 215, 120), (40, 140, 140), (240, 235, 220))]
    n = max(w, h) // 2 + 2
    tbl = [pal[(d // 40) % len(pal)] for d in range(n)]
    adx = [abs(x - w // 2) for x in range(w)]
    return [bytearray(b"".join([tbl[max(a, abs(y - h // 2))] for a in adx])) for y in range(h)]


def pattern_sunburst(w, h, rng):
    pal = [rgb(c) for c in ((250, 200, 70), (235, 110, 60), (250, 235, 200), (190, 60, 90))]
    k = 36 / (2 * pi)
    rays = [pal[(i // 1) % 4] if i % 2 == 0 else pal[2] for i in range(40)]
    cx, cy = w // 2, int(h * 0.55)
    rows = []
    for y in range(h):
        dy = y - cy
        row = bytearray(b"".join([rays[int((atan2(dy, x - cx) + pi) * k)] for x in range(w)]))
        rows.append(affine(row, 1 - 0.3 * y / h, 0))
    return rows


# ---------------------------------------------------------------- colour studies
def colour_wheel(w, h, rng):
    R = 460
    tab = [[hsv(a / 360.0, r / R, 1.0) for r in range(R)] for a in range(360)]
    bg, cx, cy, kk = rgb((28, 28, 32)), w // 2, h // 2, 180 / pi
    dx = [x - cx for x in range(w)]
    dx2 = [d * d for d in dx]
    rows = []
    for y in range(h):
        dy = y - cy
        dy2 = dy * dy
        rows.append(bytearray(b"".join([bg if (r := isqrt(a + dy2)) >= R else tab[int((atan2(dy, d) + pi) * kk) % 360][r]
                                        for a, d in zip(dx2, dx)])))
    return rows


def colour_chart(w, h, rng):
    earth = [(115, 82, 68), (194, 150, 130), (98, 122, 157), (87, 108, 67), (133, 128, 177), (103, 189, 170)]
    cols = [earth, [hsv(i / 6.0, 0.85, 0.9) for i in range(6)], [hsv(i / 6.0 + 0.05, 0.3, 0.95) for i in range(6)],
            [(v, v, v) for v in (245, 200, 160, 120, 80, 40)]]
    ps, gap = 210, 24
    mx, my = (w - 6 * ps - 5 * gap) // 2, (h - 4 * ps - 3 * gap) // 2
    bg = rgb((46, 46, 50))
    rows = [bytearray(bg * w) for _ in range(h)]
    for r in range(4):
        line = bytearray(bg * w)
        for c in range(6):
            x0 = mx + c * (ps + gap)
            line[3 * x0:3 * (x0 + ps)] = rgb(cols[r][c]) * ps
        for y in range(my + r * (ps + gap), my + r * (ps + gap) + ps):
            rows[y] = bytearray(line)
    return rows


def colour_greyramp(w, h, rng):
    def line(f):
        return bytearray(b"".join(bytes((f(x),) * 3) for x in range(w)))
    smooth = line(lambda x: x * 255 // (w - 1))
    steps = line(lambda x: min(255, (x * 21 // w) * 255 // 20))
    back = line(lambda x: 255 - min(255, (x * 11 // w) * 255 // 10))
    sep = bytearray(rgb((60, 60, 60)) * w)
    rows = []
    for y in range(h):
        f = y / h
        rows.append(bytearray(smooth if f < 0.38 else sep if f < 0.40 else steps if f < 0.68 else sep if f < 0.70 else back))
    return rows


def colour_hue_light(w, h, rng):
    base = bytearray(b"".join(hsv(x / w, 1.0, 1.0) for x in range(w)))
    rows = []
    for y in range(h):
        t = y / (h - 1)
        rows.append(mix(base, (255, 255, 255), 0.92 * (1 - t / 0.5)) if t < 0.5 else affine(base, 1 - 0.92 * (t - 0.5) / 0.5, 0))
    return rows


def colour_bands(w, h, rng):
    n, bw = 5, w // 5
    cols = [hsv(0.02 + i * 0.19, 0.6, 0.9) for i in range(n)]
    rows = []
    for y in range(h):
        t = y / (h - 1)
        row = bytearray()
        for i in range(n):
            seg = bytearray(cols[i] * (bw if i < n - 1 else w - bw * (n - 1)))
            u = t if i % 2 == 0 else 1 - t
            row += mix(seg, (255, 255, 255), 0.85 * (1 - 2 * u)) if u < 0.5 else affine(seg, 1 - 0.85 * (2 * u - 1), 0)
        rows.append(row)
    return rows


# ---------------------------------------------------------------- large JPEG fixtures (WI-35)
# A baseline JPEG written by hand, so the bytes depend on nothing but this
# file: no codec, no sips, no Python version. Each 8x8 block holds one colour,
# so every block is its DC coefficient alone and the encoder needs no DCT.
# The picture is a seeded diagonal gradient with per-block jitter, at full
# resolution: a decoder allocates and fills every pixel, which is what the
# memory tests need.

# Pixel sizes, divisible by 8, for the --megapixels values the tests use.
LARGE_SIZES = {12: (4240, 2832), 24: (6000, 4000), 48: (8000, 6000)}
LARGE_SEED = 20261110


def large_size(mp):
    """The pixel size for `mp` megapixels: a listed size, or 3:2 rounded to 8."""
    if mp in LARGE_SIZES:
        return LARGE_SIZES[mp]
    h = max(8, round(math.sqrt(mp * 1_000_000 * 2 / 3) / 8) * 8)
    w = max(8, round(h * 3 / 2 / 8) * 8)
    return w, h


class _Bits:
    def __init__(self):
        self.out = bytearray()
        self.acc = 0
        self.n = 0

    def put(self, code, length):
        self.acc = (self.acc << length) | code
        self.n += length
        while self.n >= 8:
            self.n -= 8
            byte = (self.acc >> self.n) & 0xFF
            self.out.append(byte)
            if byte == 0xFF:
                self.out.append(0x00)
        self.acc &= (1 << self.n) - 1

    def flush(self):
        if self.n:
            self.put((1 << (8 - self.n)) - 1, 8 - self.n)


def _segment(marker, payload):
    return bytes((0xFF, marker)) + struct.pack(">H", len(payload) + 2) + payload


# DC table: categories 0 to 11, every code 4 bits long (0000 to 1011, never
# all ones). AC table: EOB (0x00) as the 2 bit code 00, and ZRL (0xF0) as
# 01, which no block uses. Both are valid canonical Huffman tables.
_DC_BITS = bytes([0, 0, 0, 12] + [0] * 12)
_DC_VALS = bytes(range(12))
_AC_BITS = bytes([0, 2] + [0] * 14)
_AC_VALS = bytes([0x00, 0xF0])
_EOB = (0b00, 2)


def _splitmix(state):
    state = (state + 0x9E3779B97F4A7C15) & 0xFFFFFFFFFFFFFFFF
    z = state
    z = ((z ^ (z >> 30)) * 0xBF58476D1CE4E5B9) & 0xFFFFFFFFFFFFFFFF
    z = ((z ^ (z >> 27)) * 0x94D049BB133111EB) & 0xFFFFFFFFFFFFFFFF
    return state, z ^ (z >> 31)


def write_large_jpeg(path, w, h, seed=LARGE_SEED):
    """A w x h baseline JPEG, 4:4:4, quality table all ones. Deterministic."""
    if w % 8 or h % 8:
        raise ValueError("width and height must be multiples of 8")
    bw, bh = w // 8, h // 8
    head = bytearray(b"\xFF\xD8")
    head += _segment(0xE0, b"JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00")
    head += _segment(0xDB, b"\x00" + bytes([1] * 64))
    head += _segment(0xC0, struct.pack(">BHHB", 8, h, w, 3)
                     + bytes((1, 0x11, 0, 2, 0x11, 0, 3, 0x11, 0)))
    head += _segment(0xC4, b"\x00" + _DC_BITS + _DC_VALS + b"\x10" + _AC_BITS + _AC_VALS)
    head += _segment(0xDA, bytes((3, 1, 0x00, 2, 0x00, 3, 0x00, 0, 63, 0)))
    # DC code for each difference: (category, magnitude bits), precomputed.
    dc_code = {}
    for diff in range(-2040, 2041):
        mag = abs(diff)
        cat = mag.bit_length()
        bits = diff if diff >= 0 else diff + (1 << cat) - 1
        dc_code[diff] = ((cat << cat) | bits, 4 + cat)
    eob_code, eob_len = _EOB
    bits = _Bits()
    pred = [0, 0, 0]
    state = seed & 0xFFFFFFFFFFFFFFFF
    span = bw + bh - 2 or 1
    for by in range(bh):
        for bx in range(bw):
            state, r = _splitmix(state)
            t = (bx + by) * 255 // span
            jit = (r & 0x1F) - 16
            # Y from the diagonal, Cb and Cr slowly across and down.
            ycc = (
                min(255, max(0, t + jit)),
                min(255, max(0, 128 + (bx * 96 // max(bw - 1, 1)) - 48 + ((r >> 8) & 7) - 4)),
                min(255, max(0, 128 + (by * 96 // max(bh - 1, 1)) - 48 + ((r >> 16) & 7) - 4)),
            )
            for c in range(3):
                dc = 8 * (ycc[c] - 128)
                code, length = dc_code[dc - pred[c]]
                pred[c] = dc
                bits.put(code, length)
                bits.put(eob_code, eob_len)
    bits.flush()
    with open(path, "wb") as f:
        f.write(head)
        f.write(bits.out)
        f.write(b"\xFF\xD9")


# folder, stem, function, width, height, final format, noise amp
PLAN = [
    ("Landscapes", "01-dawn-hills", landscape_dawn, 1500, 1000, "jpeg", 2),
    ("Landscapes", "02-sunset-hills", landscape_sunset, 1500, 1000, "jpeg", 2),
    ("Landscapes", "03-dusk-hills", landscape_dusk, 1500, 1000, "jpeg", 2),
    ("Landscapes", "04-night-moon", landscape_night, 1500, 1000, "tiff", 2),
    ("Landscapes", "05-alpine-lake", landscape_lake_day, 1500, 1000, "jpeg", 2),
    ("Landscapes", "06-lake-sunset-portrait", landscape_lake_sunset, 1000, 1500, "jpeg", 2),
    ("Patterns", "01-stripes", pattern_stripes, 1500, 1000, "jpeg", 2),
    ("Patterns", "02-checks", pattern_checks, 1500, 1000, "png", 2),
    ("Patterns", "03-rings", pattern_rings, 1500, 1000, "jpeg", 2),
    ("Patterns", "04-diagonal-bands", pattern_diagonal, 1500, 1000, "tiff", 2),
    ("Patterns", "05-squares", pattern_squares, 1500, 1000, "jpeg", 2),
    ("Patterns", "06-sunburst-portrait", pattern_sunburst, 1000, 1500, "jpeg", 2),
    ("Colour Studies", "01-colour-wheel", colour_wheel, 1500, 1000, "jpeg", 2),
    ("Colour Studies", "02-swatch-chart", colour_chart, 1500, 1000, "jpeg", 2),
    ("Colour Studies", "03-grey-ramp", colour_greyramp, 1500, 1000, "png", 1),
    ("Colour Studies", "04-hue-lightness", colour_hue_light, 1500, 1000, "jpeg", 2),
    ("Colour Studies", "05-bands-portrait", colour_bands, 1000, 1500, "tiff", 2),
]


def large_main(args):
    """`--megapixels N` (repeatable) and one output directory."""
    sizes, out, it = [], None, iter(args)
    for a in it:
        if a == "--megapixels":
            v = next(it, None)
            if v is None or not v.isdigit() or int(v) < 1:
                sys.exit("--megapixels needs a whole number of megapixels")
            sizes.append(int(v))
        elif out is None and not a.startswith("--"):
            out = a
        else:
            sys.exit(f"unexpected argument {a}")
    if out is None:
        sys.exit("usage: make-sample-photos.py --megapixels N [--megapixels M ...] out_dir")
    os.makedirs(out, exist_ok=True)
    for mp in sizes:
        w, h = large_size(mp)
        name = os.path.join(out, f"large-{mp}mp.jpg")
        t0 = time.time()
        write_large_jpeg(name, w, h)
        print(f"{name} {w}x{h} JPEG ({time.time() - t0:.1f}s)", flush=True)


def main():
    if "--megapixels" in sys.argv[1:]:
        large_main(sys.argv[1:])
        return
    out = sys.argv[1] if len(sys.argv) > 1 else "/tmp/fotella-samples"
    have_sips = os.path.exists(SIPS)
    if not have_sips:
        print("sips not found (non-macOS): keeping PNG for every image")
    random.seed(20261102)
    log = []
    for idx, (folder, stem, fn, w, h, fmt, amp) in enumerate(PLAN):
        t0 = time.time()
        os.makedirs(os.path.join(out, folder), exist_ok=True)
        rng = random.Random(1000 + idx)
        rows = fn(w, h, rng)
        add_noise(rows, rng, amp)
        png = os.path.join(out, folder, stem + ".png")
        write_png(png, w, h, rows)
        final, ext = "PNG", ".png"
        if fmt != "png" and have_sips:
            ext = ".jpg" if fmt == "jpeg" else ".tif"
            dest = os.path.join(out, folder, stem + ext)
            cmd = [SIPS, "-s", "format", fmt] + (["-s", "formatOptions", "90"] if fmt == "jpeg" else []) + [png, "--out", dest]
            subprocess.run(cmd, check=True, capture_output=True)
            os.remove(png)
            final = "JPEG" if fmt == "jpeg" else "TIFF"
        log.append((f"{folder}/{stem}{ext}", w, h, final, fn.__name__))
        print(f"{log[-1][0]} {w}x{h} {final} ({time.time() - t0:.1f}s)", flush=True)
    with open(os.path.join(out, "PROVENANCE.txt"), "w") as f:
        f.write("Fotella sample photo library: provenance\n\n")
        for p, w, h, fm, fn in log:
            f.write(f"{p} | {w}x{h} | {fm} | {fn}\n")
        f.write("\nEvery pixel in these files is procedurally generated by scripts/make-sample-photos.py.\n"
                "They contain no third-party material (no photographs, downloads, faces or text) and are\n"
                "distributed under the repository licence (MIT OR Apache-2.0).\n")


if __name__ == "__main__":
    main()
