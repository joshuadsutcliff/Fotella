# p6a-i0a raster oracle spike
Stdlib Python 3.10+, except raster.py (needs pypdfium2). No third-party files live here.
Order:
1. `fixture.py write-spec spec.json` : rect spec (cells, sRGB) for other drawers.
2. `fixture.py paint base|neg_wrong_photo|neg_wrong_crop|neg_wrong_colour out.png`
   (`--shift N` default 1 for wrong_crop, `--red-delta N` default 12 for wrong_colour).
3. Produce a PDF from the spec: macOS `sips -s format pdf in.png --out out.pdf`, or on
   Windows `win_gdi_print.ps1 -SpecPath spec.json -OutPath C:\x\out.pdf -Nonce N`
   or raster sink: `fixture.py paint-raw base base.rgb` then `win_gdi_print.ps1 -RasterPath
   base.rgb -RasterWidth 850 -RasterHeight 1100 -BandRows 256 -OutPath ... -Nonce N`
   (StretchDIBits per band; spec rects ignored; JSON adds raster_mode, bands, band_failures)
   (90 s bound; `-AbortAfterStart` tests the abort path; exit 3 = outcome unknown).
4. `raster.py in.pdf out.ppm --dpi 100 [--page 0]` : pypdfium2 render, one JSON line.
5. `compare.py base.png out.ppm` : mad, max_tile_mad (32x32 tiles), frac_over_8, best_shift.
   best_shift (dx,dy): actual[x+dx,y+dy] matches expected[x,y].
6. Tolerance = control pair noise floor (independent producers); each negative must exceed it
   by the stated margin.
`font_coverage.py font.ttf caption_corpus.txt` : cmap (formats 4, 12) coverage per corpus
line. Corpus lines are `category<TAB>text`; categories ending `-oos` are out-of-scope candidates.
