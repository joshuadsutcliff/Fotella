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
    def u8(): return take(1)[0]
    def u16(): return struct.unpack("<H", take(2))[0]
    def u32(): return struct.unpack("<I", take(4))[0]
    def u64(): return struct.unpack("<Q", take(8))[0]
    def skip(n): take(n)
    def string(): skip(u32())
    def f32s(): skip(4 * u32())
    if take(4) != b"FTRW" or u32() != 1: sys.exit("not FTRW v1")
    w, h, bits, ch = u32(), u32(), u32(), u32()
    layout = u8()
    if layout == 0:
        string(); u32(); u32(); skip(u32())
    elif layout not in (1, 2):
        sys.exit("unknown layout tag %d" % layout)
    f32s()                 # black levels
    skip(4 * u32())        # white levels
    skip(16)               # wb_coeffs, fixed four f32
    for _ in range(u32()): # colour matrices
        u16(); f32s()
    u8()                   # orientation
    string(); string()     # make, model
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
