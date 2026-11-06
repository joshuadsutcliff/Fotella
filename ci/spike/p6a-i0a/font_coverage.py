#!/usr/bin/env python3
"""font_coverage.py font.ttf corpus.txt: report code points missing from a TTF cmap.

Corpus lines are 'category<TAB>text' (UTF-8). Parses cmap formats 4 and 12, unions
all such subtables. Prints one JSON object: font sha256, per-category summary, and
the missing code points for each line that has any."""
import hashlib
import json
import struct
import sys


def cmap_coverage(data):
    nt = struct.unpack(">H", data[4:6])[0]
    cmap_off = None
    for i in range(nt):
        tag, _cs, off, _ln = struct.unpack(">4sIII", data[12 + 16 * i:28 + 16 * i])
        if tag == b"cmap":
            cmap_off = off
    if cmap_off is None:
        raise ValueError("no cmap table")
    n = struct.unpack(">H", data[cmap_off + 2:cmap_off + 4])[0]
    covered, formats = set(), []
    for i in range(n):
        _pid, _eid, so = struct.unpack(">HHI", data[cmap_off + 4 + 8 * i:cmap_off + 12 + 8 * i])
        t = cmap_off + so
        fmt = struct.unpack(">H", data[t:t + 2])[0]
        if fmt == 4:
            segx2 = struct.unpack(">H", data[t + 6:t + 8])[0]
            seg = segx2 // 2
            ends = struct.unpack(">%dH" % seg, data[t + 14:t + 14 + segx2])
            starts = struct.unpack(">%dH" % seg, data[t + 16 + segx2:t + 16 + 2 * segx2])
            deltas = struct.unpack(">%dh" % seg, data[t + 16 + 2 * segx2:t + 16 + 3 * segx2])
            ro_base = t + 16 + 3 * segx2
            ros = struct.unpack(">%dH" % seg, data[ro_base:ro_base + segx2])
            for k in range(seg):
                for c in range(starts[k], ends[k] + 1):
                    if c == 0xFFFF:
                        continue
                    if ros[k] == 0:
                        gid = (c + deltas[k]) & 0xFFFF
                    else:
                        p = ro_base + 2 * k + ros[k] + 2 * (c - starts[k])
                        gid = struct.unpack(">H", data[p:p + 2])[0]
                        if gid:
                            gid = (gid + deltas[k]) & 0xFFFF
                    if gid:
                        covered.add(c)
            formats.append(4)
        elif fmt == 12:
            ng = struct.unpack(">I", data[t + 12:t + 16])[0]
            for k in range(ng):
                s, e, g = struct.unpack(">III", data[t + 16 + 12 * k:t + 28 + 12 * k])
                if g:
                    covered.update(range(s, e + 1))
            formats.append(12)
    return covered, formats


def main(argv):
    if len(argv) != 3:
        sys.stderr.write(__doc__)
        return 2
    with open(argv[1], "rb") as f:
        data = f.read()
    covered, formats = cmap_coverage(data)
    cats, lines = {}, []
    with open(argv[2], encoding="utf-8") as f:
        for ln, line in enumerate(f, 1):
            line = line.rstrip("\n")
            if not line:
                continue
            cat, _, text = line.partition("\t")
            cps = sorted(set(ord(ch) for ch in text))
            miss = [c for c in cps if c not in covered]
            c = cats.setdefault(cat, {"lines": 0, "lines_fully_covered": 0, "missing": set()})
            c["lines"] += 1
            c["lines_fully_covered"] += 0 if miss else 1
            c["missing"].update(miss)
            if miss:
                lines.append({"line": ln, "cat": cat,
                              "missing": ["U+%04X" % m for m in miss]})
    for c in cats.values():
        c["missing"] = ["U+%04X" % m for m in sorted(c["missing"])]
    print(json.dumps({"font": argv[1].split("/")[-1],
                      "sha256": hashlib.sha256(data).hexdigest(),
                      "cmap_formats": formats, "glyph_codepoints": len(covered),
                      "categories": cats, "lines_with_missing": lines}))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
