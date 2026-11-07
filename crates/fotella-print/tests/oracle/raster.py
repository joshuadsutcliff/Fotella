#!/usr/bin/env python3
"""raster.py in.pdf out.ppm --dpi 100 [--page 0]: rasterise one page via pypdfium2.

Adapted from the p6a-i0a spike (branch p6a-i0a-spike, ci/spike/p6a-i0a/raster.py).
Refuses to run unless the pinned tool versions are installed, so a wrong tool
can never produce a passing result. Writes binary PPM P6 RGB and prints one
JSON line of provenance, versions included."""
import hashlib
import json
import sys

import pypdfium2 as pdfium
import pypdfium2.raw as raw

PYPDFIUM2 = "5.15.0"
PDFIUM = "159.0.8146.0"


def check_versions():
    got_py = str(pdfium.version.PYPDFIUM_INFO)
    got_pdfium = str(pdfium.version.PDFIUM_INFO)
    if got_py != PYPDFIUM2 or not got_pdfium.startswith(PDFIUM):
        sys.stderr.write(
            "oracle tool mismatch: want pypdfium2 %s on pdfium %s, found %s on %s\n"
            % (PYPDFIUM2, PDFIUM, got_py, got_pdfium)
        )
        raise SystemExit(3)
    return got_py, got_pdfium


def main(argv):
    if len(argv) < 3:
        sys.stderr.write(__doc__)
        return 2
    py_version, pdfium_version = check_versions()
    src, dst = argv[1], argv[2]
    dpi = float(argv[argv.index("--dpi") + 1]) if "--dpi" in argv else 100.0
    pno = int(argv[argv.index("--page") + 1]) if "--page" in argv else 0
    pdf = pdfium.PdfDocument(src)
    page = pdf[pno]
    pw, ph = page.get_size()
    # ceil(612 * 100/72) can land on 851 through float error; nudge down by 1e-9.
    scale = dpi / 72.0 * (1 - 1e-9)
    bmp = page.render(scale=scale, rotation=0, may_draw_forms=False,
                      draw_annots=False, no_smoothtext=False, no_smoothimage=False,
                      no_smoothpath=False)
    w, h, stride, fmt = bmp.width, bmp.height, bmp.stride, bmp.format
    nch = bmp.n_channels
    buf = bytes(bmp.buffer)
    bgr = fmt in (raw.FPDFBitmap_BGR, raw.FPDFBitmap_BGRx, raw.FPDFBitmap_BGRA)
    if fmt == raw.FPDFBitmap_Gray:
        conv = lambda row: bytes(v for p in row[:w] for v in (p, p, p))
    else:
        if nch not in (3, 4):
            raise SystemExit("unsupported bitmap format %r channels %r" % (fmt, nch))

        def conv(row):
            out = bytearray(w * 3)
            if bgr:
                out[0::3] = row[2:w * nch:nch]
                out[1::3] = row[1:w * nch:nch]
                out[2::3] = row[0:w * nch:nch]
            else:
                out[0::3] = row[0:w * nch:nch]
                out[1::3] = row[1:w * nch:nch]
                out[2::3] = row[2:w * nch:nch]
            return bytes(out)
    data = b"".join(conv(buf[y * stride:(y + 1) * stride]) for y in range(h))
    ppm = b"P6\n%d %d\n255\n" % (w, h) + data
    with open(dst, "wb") as f:
        f.write(ppm)
    print(json.dumps({
        "pypdfium2": py_version, "pdfium": pdfium_version,
        "page_pt": [pw, ph], "px": [w, h], "bitmap_format": int(fmt),
        "dpi": dpi, "pages": len(pdf), "sha256": hashlib.sha256(ppm).hexdigest()}))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
