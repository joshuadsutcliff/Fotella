# Decoder RSS measurement: independent verification

Verified 2026-10-23 against `5c2069b` by Claude Code, dispatched as the independent verifier for the
measurement that gates increment 7. The builder was Codex. The verifier's own session was denied every
write to the repo, the vault and the temp directory, so Hermes placed this review verbatim from that
session's transcript and re-checked the claims marked below. Nothing here is Hermes's wording except this
header, section 0, and the note under D7.

## 0. What Hermes re-checked independently, 2026-10-23

- Ran the builder's harness in release against three corpus files. Confirmed every geometry, the frame
  byte counts and the parent readback peaks. CR2 worker peak came in at 152,584,192 bytes, above the
  builder's recorded high of 150,421,504. DNG came in at 572,489,728 against 570,146,816. RAF matched.
- Recomputed every multiplier, margin and table in the report from its own raw rows. All follow, except
  the CR2 factor once the higher peak is included, which is the defect the verifier found independently
  as D1.
- Created the verifier's script at `scripts/verify-decoder-rss.sh` and ran it. Its FTRW header parser did
  not consume the CFA pattern name or its colour bytes, so it aborted on every CFA frame with a
  truncated-header error. Hermes fixed the parser to walk the wire format in order (name string, pattern
  dimensions, colour bytes, black levels, white levels, four white-balance floats, matrices, orientation,
  make, model, pixel kind, sample count) and re-ran it. The corrected script reports both `maximum
  resident set size` and `peak memory footprint` from `wait4(2)`.
- Kernel-accounting run, five times over all seven of the original corpus files (25 CR2 trials):
  CR2 max 151,306,240 bytes, DNG max 572,866,560, RAF max 456,097,792. Union maxima across the
  builder's runs, Hermes's harness runs and this script are CR2 152,584,192, DNG 572,866,560,
  RAF 456,097,792, which is what the reservation must be computed against.
- Confirmed D5's premise on the corpus: rawler 0.8.0 exposes `active_area` and `crop_area` on
  `RawImage` (lines 232 and 234 of `rawimage.rs`), and `crates/fotella-image/src/raw/rawler_adapter.rs`
  copies neither into `RawFrame`.
- Confirmed the corpus hashes the builder could not be checked on: all seven files matched their
  `SHA256SUMS.txt` entries, and the CC0 file matched the publisher's published SHA-256
  (`0e7dad9819a748bb3d3be26bbf5770d4968e2d80b9cb41d97036bf7c27f7bfe7`).

## Verifier's findings, verbatim

**TL;DR:** The measurement **holds with corrections**. The CR2 reservation is **wrong**: it has to be `ceil(D*45/10)`, not `44`. The CR2 runs vary too much to trust one agent's runs, and the denominator needs one correction. **No files were written**: this session denied every write to the repo, the vault and /tmp. My independent script is below as a heredoc for Hermes to create, and I have not run it.

## 1. Verdict

**Holds with corrections.** The arithmetic is exact to the byte. The process isolation and temp-file handling are sound. One formula is wrong (CR2), one definition is imprecise (`S`), the harness records nothing about which binary it ran, and the plan's "several megapixel sizes" step was not done.

## 2. Defects, evidence and corrections

**D1. The CR2 factor is wrong under the plan's 20 percent rule.**
- Hermes's peak is 152,584,192 B and D = 41,292,288 B, so peak/D = 3.695223 and ×1.2 = 4.434267.
- Using 4.4 leaves a 19.07% margin, below the required 20%. `ceil(12 × 152,584,192 / 41,292,288) = 45`.
- The reservation (181.7 MB) is still above every observed peak, so this is a contract breach rather than an overrun today.
- The rule fails for any peak above 151,405,056 B, and Hermes's run is already above that.
- **Correction:** `reserve = ceil(D*45/10)`.

**D2. "Observed high-water" has to mean the maximum over every trial by every agent.**
- The CR2 spread across 15 runs is 23.5% and splits into two clusters: about 116.4 MiB (8 runs) and 141.9 to 143.5 MiB (5 runs).
- Hermes went above the builder's maximum in two of three formats. Three runs per file under-samples that spread.
- **Correction:** compute each factor over the union of all recorded trials. Give CR2 at least 10 runs per file before freezing it.

**D3. The sampler can miss the true peak.** I can't prove it did; the kernel measurement in section 5 decides that.
- Line 24: `SAMPLE_INTERVAL = 1ms`. Lines 279 to 284 take a point sample, then `try_wait`, then sleep. Any allocation that lives and dies between two samples is invisible. Nothing samples the last stretch before exit.
- Lines 467 to 509 read `PROC_PIDTASKINFO.resident_size`. That figure drops when macOS compresses pages under memory pressure, while phys_footprint does not. The governor cares about footprint.
- The CR2 split is consistent with missed samples, but it is also consistent with real run-to-run variation in the decoder. The harness data can't separate the two.
- Production supervision (isolated.rs:178 to 211) uses the same poll. The 1.9 MB enforcement overshoot quoted at report line 169 was measured on one page-touching probe. For a decoder it is unproven.

**D4. The denominator definition is imprecise** (report line 147: `S = ceil(bits_per_sample/8)`).
- The worker stores samples as either U16 or F32 (wire.rs:79 to 94; adapter :104 to 107). A float DNG declaring 24 bits would give S = 3 against 4-byte storage.
- **Correction:** S is the storage element size the frame was written with: 2 for U16, 4 for F32.

**D5. Each format was measured at one size only.**
- The plan asks for several sizes (plan line 271), and the report has one per format.
- The worker's fixed baseline is counted inside the multiplier. So the factor is only shown to hold at or above each measured size; on smaller frames of the same format it would rise.
- **Correction:** measure each format at two or more sizes, or confine the factor to frames at or above the measured D.

**D6. The harness records no provenance.**
- Line 154 lets `FOTELLA_RAW_WORKER` silently override the worker path.
- `cargo run --example` does not rebuild the worker binary.
- The JSON (lines 327 to 400) carries no worker path, hash or mtime.
- So "the release worker at HEAD" is unproven by the harness itself. I did confirm it by mtime: the worker was built 2026-10-23 08:41, after the HEAD commit at 07:46 −0600.
- **Correction:** record the worker path, SHA-256 and mtime in each JSON row.

**D7. Report line 16 contradicts itself.** It says "No corpus file was written or copied", then "Every copied file matched". I couldn't read the corpus, so the SHA-256 claim is **unproven by me**.

**What holds in the method:**
- **The parent baseline does not contaminate the worker figure.** The worker is sampled by its own pid (line 279). The parent peak includes about 5.5 MiB of baseline, and the report says so (line 12).
- **No temp-file leak into the next trial.** Each trial is a fresh process (lines 108 to 114), `TempFrame` is deleted on every return path (lines 44 to 48), and a file on disk does not count towards RSS anyway.
- **The worker path derivation is correct for the release layout** (lines 157 to 164).
- **The readback is separate from the worker multiplier.** The worker exits before the parent reads the frame (isolated.rs:178 vs 221). Readback costs D plus about 8 MB, measured in all three formats (8,089,088 / 8,234,104 / 8,240,000 B). It needs its own lease, which the report already says at line 256.

## 3. Re-derived numbers

Every multiplier, margin, MiB value, the 103 MP table, the tile and halo working sets, and the largest-contiguous-frame table follow from the raw data.

Small notes:
- The B/MP column is rounded upward, not to nearest (for example 5,911,245.02 is shown as 5,911,246). That is consistent and on the safe side.
- The halo MiB values 55.0625 and 131.5625 are rounded half up.
- The only figure that fails is the CR2 factor once Hermes's run is included (D1).

## 4. Formulas for the governor

These are provisional until the kernel run in section 5 comes back.

| Format | Formula | Margin over the highest peak so far | The rule fails if any peak exceeds |
|---|---|---|---|
| CR2 | `ceil(D*45/10)` | 21.8% | 154,846,080 B |
| DNG LinearRaw | `ceil(D*33/10)` | 20.44% | 574,573,494 B (only 0.36% above Hermes's peak) |
| RAF | `ceil(D*27/10)` | 22.4% | 465,152,544 B |

The final form for each format is `ceil(D × ceil(12 × P_max / D) / 10)`. P_max is the maximum over the builder's, Hermes's and the kernel runs, taking the larger of ru_maxrss and peak footprint. D = w × h × channels × storage size. The readback lease is a separate D + 8 MiB.

There is a gap the report doesn't address. Plan line 203 says unknown dimensions are rejected before allocation, but D needs w, h and channels, which the governor doesn't have before the worker runs. Increment 7 needs a header probe, run inside the worker, before it can lease.

## 5. Geometry and crop

**(a) The adapter claim holds for the Fotella side.**
- `to_frame` (rawler_adapter.rs:91 to 108) copies neither crop field.
- `RawFrame` (mod.rs:117 to 145) has no slot for them.
- FTRW is fixed at version 1 with no crop field (wire.rs:18, 41 to 96), and the reader rejects any other version (wire.rs:160 to 163).
- I couldn't read the rawler source, so the claim that rawler 0.8.0 has `active_area` and `crop_area` on `RawImage` is **unproven by me**. Hermes can check it with `grep -n "active_area\|crop_area" ~/.cargo/registry/src/*/rawler-0.8.0/src/rawimage.rs`.

**(b) 5568×3708 is the full sensor readout, not the usable image.**
- The 7D Mark II records 5472×3648 images, so the frame carries 96 extra columns and 60 extra rows of masked border.
- The GFX 100 frame (11808×8754) likewise carries 160×18 of border around its 11648×8736 image.

The fix is to carry `active_area` and `crop_area` through `to_frame`, `RawFrame` and a new FTRW version 2. Develop should then demosaic over the active area, crop to `crop_area`, and use that crop as the render extent. Plan line 116 already puts crop into `RawDevelopRecipe`.

**Increment 7 can proceed on the governor.** Leasing against the full readout over-reserves by about 3.4% for CR2 and 1.6% for RAF, which is the safe direction. **The tile store must not freeze its geometry** until the crop fields cross the wire.

## 6. Command for Hermes

Create the file first: the session denied my writes. Run this from the fotella repo root:

```bash
mkdir -p scripts && cat > scripts/verify-decoder-rss.sh <<'VERIFY_EOF'
#!/usr/bin/env bash
# Independent check of RAW-worker peak memory, 2026-10-23. Not the polling
# sampler: /usr/bin/time reports kernel accounting from wait4(2).
#   macOS: "maximum resident set size" (bytes) and "peak memory footprint"
#   Linux: "Maximum resident set size (kbytes)" (GNU time -v)
# Usage: bash scripts/verify-decoder-rss.sh [RUNS] [FILE...]
set -euo pipefail
repo="${FOTELLA_REPO:-$(cd "$(dirname "$0")/.." && pwd)}"
worker="${FOTELLA_RAW_WORKER:-$repo/target/release/fotella-raw-worker}"
max_samples=400000000
runs="${1:-5}"; if [ "$#" -gt 0 ]; then shift; fi
c=/Users/josh/Fotella-Corpus/raw
if [ "$#" -gt 0 ]; then files=("$@"); else files=(
  "$c/josh/GY7A7702.CR2" "$c/josh/GY7A7718.CR2" "$c/josh/GY7A7676.CR2"
  "$c/josh/GY7A7692.CR2" "$c/josh/GY7A7683.CR2" "$c/josh/GY7A7559-Pano.dng"
  "$c/cc0/_DSF3980.RAF"); fi
[ -x "$worker" ] || { echo "worker not found at $worker" >&2; exit 1; }
for f in "${files[@]}"; do [ -f "$f" ] || { echo "missing $f" >&2; exit 1; }; done
os="$(uname -s)"
case "$os" in Darwin) tf=-l ;; Linux) tf=-v ;; *) echo "unsupported $os" >&2; exit 1 ;; esac
tmp="$(mktemp -d "${TMPDIR:-/tmp}/fotella-verify-rss.XXXXXX")"; trap 'rm -rf "$tmp"' EXIT
echo "# head $(git -C "$repo" rev-parse HEAD)"
echo "# worker $worker sha256 $(shasum -a 256 "$worker" | cut -d' ' -f1)"
he="$(git -C "$repo" log -1 --format=%ct)"
if [ "$os" = Darwin ]; then we="$(stat -f %m "$worker")"
  echo "# pressure_start $(sysctl -n kern.memorystatus_vm_pressure_level 2>/dev/null || echo unknown)"
else we="$(stat -c %Y "$worker")"; fi
[ "$we" -ge "$he" ] || { echo "worker older than HEAD; rebuild" >&2; exit 1; }
cat > "$tmp/hdr.py" <<'PY'
import struct, sys
with open(sys.argv[1], "rb") as fh:
    def take(n):
        b = fh.read(n)
        if len(b) != n: sys.exit("truncated FTRW header")
        return b
    u8 = lambda: take(1)[0]
    u16 = lambda: struct.unpack("<H", take(2))[0]
    u32 = lambda: struct.unpack("<I", take(4))[0]
    u64 = lambda: struct.unpack("<Q", take(8))[0]
    if take(4) != b"FTRW" or u32() != 1: sys.exit("not FTRW v1")
    w, h, bits, ch = u32(), u32(), u32(), u32()
    if u8() == 0:
        take(u32()); u32(); u32(); take(u32())
    take(4 * u32()); take(4 * u32()); take(16)
    for _ in range(u32()):
        u16(); take(4 * u32())
    u8(); take(u32()); take(u32())
    kind = u8(); count = u64()
    print(w, h, bits, ch, kind, count)
PY
rows="$tmp/rows.tsv"
printf 'file\tformat\trun\twidth\theight\tchannels\tbits\tkind\tmaxrss\tfootprint\n' > "$rows"
for run in $(seq 1 "$runs"); do for f in "${files[@]}"; do
  out="$tmp/frame.ftrw"; t="$tmp/time.txt"; rm -f "$out"
  set +e; /usr/bin/time "$tf" "$worker" decode "$f" "$out" "$max_samples" 2> "$t"; st=$?; set -e
  [ "$st" -eq 0 ] || { echo "worker failed on $f run $run ($st)" >&2; cat "$t" >&2; exit 1; }
  if [ "$os" = Darwin ]; then
    rss="$(awk '/maximum resident set size/ {print $1}' "$t")"
    fp="$(awk '/peak memory footprint/ {print $1}' "$t")"
  else
    rss=$(( $(awk -F': ' '/Maximum resident set size/ {print $2}' "$t") * 1024 )); fp=NA
  fi
  [ -n "$rss" ] || { echo "cannot parse time output:" >&2; cat "$t" >&2; exit 1; }
  read -r w h bits ch kind _ < <(python3 -I "$tmp/hdr.py" "$out")
  fmt="$(printf '%s' "${f##*.}" | tr '[:lower:]' '[:upper:]')"
  printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$(basename "$f")" "$fmt" "$run" \
    "$w" "$h" "$ch" "$bits" "$kind" "$rss" "${fp:-NA}" >> "$rows"
  rm -f "$out"
done; done
[ "$os" = Darwin ] && echo "# pressure_end $(sysctl -n kern.memorystatus_vm_pressure_level 2>/dev/null || echo unknown)"
echo ROWS_BEGIN; cat "$rows"; echo ROWS_END
cat > "$tmp/sum.py" <<'PY'
import csv, sys
g = {}
for r in csv.DictReader(open(sys.argv[1]), delimiter="\t"):
    g.setdefault((r["format"], r["width"], r["height"], r["channels"], r["kind"]), []).append(r)
print("SUMMARY_BEGIN")
print("format\truns\tD\tmaxrss_min\tmaxrss_max\tfootprint_max\tpeak/D\tx1.2\treserve")
for (fmt, w, h, ch, kind), rs in sorted(g.items()):
    d = int(w) * int(h) * int(ch) * (2 if kind == "0" else 4)
    rss = [int(r["maxrss"]) for r in rs]
    fps = [int(r["footprint"]) for r in rs if r["footprint"] not in ("", "NA")]
    peak = max(rss + fps)
    tenths = -(-(peak * 12) // d)
    print("%s %sx%sx%s\t%d\t%d\t%d\t%d\t%s\t%.6f\t%.6f\tceil(D*%d/10)" % (fmt, w, h, ch, len(rs), d,
          min(rss), max(rss), max(fps) if fps else "NA", peak / d, peak / d * 1.2, tenths))
print("SUMMARY_END")
PY
python3 -I "$tmp/sum.py" "$rows"
VERIFY_EOF
```

**RUN THE INDEPENDENT MEASUREMENT**
```bash
cargo build --release -p fotella-image --features rawler --bin fotella-raw-worker && bash scripts/verify-decoder-rss.sh 5
```

The two `time -l` field names come from memory, because this session blocked me from running `/usr/bin/time`. If either name is wrong, the parse guard stops the script with the raw output.

## 7. What the builder got right that a careless reader would doubt

- Running each trial in a fresh `--single-run` process really does keep earlier trials out of the next baseline.
- Cleanup of the temp frame file is correct on every exit path.
- The derived worker path is the right binary.
- The CR2 split was recorded honestly instead of being averaged away.
- Every byte figure and both large tables are exact.
- The report already says that crop data is missing at the process boundary, and that readback needs its own lease.

I could not write the advisor-review flag file (`~/.claude/state/advisor-review-done`) or the continuity-check log entry; both writes were denied.

🟡 Hermes needs to create the script and run it; the frozen CR2/DNG/RAF factors wait on its results.

## Note under D7, from Hermes

The report's line 16 does contradict itself. The corpus hash claim is now checkable and checked: every
file matches `SHA256SUMS.txt`, and the CC0 file matches the published manifest hash shown in section 0.

## Corpus extended after this review

The verifier's D5 (one size per format) was addressed the same day. Nine more CC0 files were added to
`/Users/josh/Fotella-Corpus/raw/cc0`, each checked against the publisher's manifest, giving at least two
sizes for each decoder variant: CR2 CFA at 8.19 and 20.65 megapixels, RAF CFA at 26.70, 57.23 and 103.37,
single channel DNG at 12.19 and 23.38, three channel DNG at 10.45, 12.19 and 34.82. Round 2 of the
measurement carries those.

[hermes 2026-10-23]
