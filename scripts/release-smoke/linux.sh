#!/usr/bin/env bash
# Phase 7 release smoke: Linux leg (P7-I6). [claude-code 2026-11-08]
#
# Sourced by scripts/release-artifact-smoke.sh for --os linux-deb and
# --os linux-appimage. Runs the ordered checklist S01 to S12 (Argon layout note
# section 6.2). For linux-deb (linux-appimage is described below) it runs against fotella_1.0.0_amd64.deb: digest precheck, extraction and
# layout diff against packaging/expected-contents.toml [linux-deb] (plus the glibc
# floor from packaging/bundle-identity.env), unsigned (no GPG) posture, install,
# headless and windowed launches, bundled RAW worker decode, UTF-8 and workflow
# edit scripts, an automated keyboard-input check, in-place and failed
# replacement, removal with data retention, panic-log inspection, and the
# attestation bundle (section 7.3).
#
# Install (S04): the .deb is installed by a real dpkg unpack into a user-owned
# root under the out dir (fakeroot dpkg --root ... --admindir ...). This is NOT a
# system install: the smoke host has no non-interactive sudo, so the system
# install stays owed. The installed binary finds its worker beside itself
# (crates/fotella-app/src/raw.rs worker_path: current_exe() directory, then one
# directory up), so the user-owned root exercises the same resolution as /usr.
#
# Display: windowed runs use a private Xvfb server started by this leg (a free
# :90 to :99 display), with the Mesa lavapipe Vulkan ICD for software rendering.
# The virtual display is accepted for this leg (Josh). S07b without an operator
# attestation file is an automated xdotool keyboard-input check under Xvfb; it is
# not a live input-method test and its record says so.
#
# linux-appimage: runs the same S01 to S12 against
# Fotella-1.0.0-linux-x86_64.AppImage (appimagetool MIT read 2026-11-08, runtime
# ruling made; rights record rows 56 and 57). S02 extracts the AppImage with
# --appimage-extract into a scratch dir (the runtime stub is never tested as the
# app), diffs the AppDir against [linux-appimage], checks the glibc floor on the
# EXTRACTED ELFs, the eight notices plus RUNTIME-SOURCE-AND-RELINK.txt, and the
# runtime pin: the first SIZE bytes of the AppImage must hash to the pinned
# type2-runtime SHA-256 (SMOKE_APPIMAGE_RUNTIME_SHA256 / SMOKE_APPIMAGE_RUNTIME_SIZE,
# else packaging/linux/runtime/runtime-x86_64.sha256; absent pin is a FAIL).
# S04 places the AppImage in a user-owned dir under the install root (outside
# the user home) and marks it executable, no root. The app always runs through
# the AppImage itself: FUSE mount when /dev/fuse and fusermount work, else
# APPIMAGE_EXTRACT_AND_RUN=1; S04 records which mode ran. TMPDIR for app runs
# is a dir under the out dir. S06 runs the worker from the S02 extracted tree
# (same bytes as shipped). S09 is validate-then-swap (runtime pin plus --version
# on the staged candidate); a truncated candidate must fail validation and the
# installed file must stay byte-identical. S10 deletes the file.
#
# Isolation: every app and worker run gets HOME and XDG_* pointed at
# "$SMOKE_USER_HOME" (under the out dir) and a hard timeout. A check whose
# precondition does not exist at this head records FAIL and names the missing
# precondition and the increment that owns it; nothing is faked to PASS.
#
# Sourcing this file defines functions only. It never runs standalone; it relies
# on the dispatcher's record helper, the CHECKS array and the SMOKE_* variables.

if [ "${SMOKE_SHARED:-0}" != "1" ]; then
    echo "error: linux.sh must be sourced by scripts/release-artifact-smoke.sh" >&2
    exit 2
fi

# All leg state is prefixed l_ and assigned in run_leg, never at source time.

l_now() { /bin/date +%s; }

l_rec() { # RESULT ID START DETAIL
    local res="$1" id="$2" start="$3" detail="$4" name secs
    name="$(check_name "$id")"
    secs=$(( $(l_now) - start ))
    record "$res" "$id" "$name" "$secs" "$detail"
    printf '%s\t%s\t%s\n' "$id" "$res" "$detail" >> "$l_out/results.tsv"
}

l_ev() { # ID KEY VALUE
    printf '%s=%s\n' "$2" "$3" >> "$l_out/$1.log"
    printf '%s\t%s\t%s\n' "$1" "$2" "$3" >> "$l_out/evidence.tsv"
}

l_log() { # ID TEXT...
    local id="$1"; shift
    printf '%s\n' "$*" >> "$l_out/$id.log"
}

l_sha() { /usr/bin/sha256sum "$1" | /usr/bin/cut -d' ' -f1; }
l_size() { /usr/bin/stat -c %s "$1"; }

l_cleanup() {
    if [ -n "${l_kill_pat:-}" ]; then
        /usr/bin/pkill -9 -f "$l_kill_pat" >/dev/null 2>&1
    fi
    if [ -n "${l_xvfb_pid:-}" ]; then
        kill "$l_xvfb_pid" >/dev/null 2>&1
        wait "$l_xvfb_pid" 2>/dev/null
        l_xvfb_pid=""
    fi
}

# l_app_env CMD...: run CMD with the isolated home and the virtual display.
l_app_env() {
    local extra=()
    if [ "${SMOKE_OS:-}" = "linux-appimage" ]; then
        extra=(TMPDIR="$l_tmp")
        [ "${l_aimode:-}" = "extract-and-run" ] && extra+=(APPIMAGE_EXTRACT_AND_RUN=1)
    fi
    /usr/bin/env -u FOTELLA_RAW_WORKER -u FOTELLA_PANIC_LOG -u FOTELLA_RAW_WORKER_PROBES \
        -u WAYLAND_DISPLAY -u XDG_PICTURES_DIR -u XDG_RUNTIME_DIR -u APPIMAGE_EXTRACT_AND_RUN \
        ${extra[@]+"${extra[@]}"} \
        HOME="$l_home" \
        XDG_CACHE_HOME="$l_home/.cache" \
        XDG_CONFIG_HOME="$l_home/.config" \
        XDG_STATE_HOME="$l_home/.local/state" \
        XDG_DATA_HOME="$l_home/.local/share" \
        DISPLAY="$l_display" \
        VK_ICD_FILENAMES="$l_icd" \
        "$@"
}

# l_run TIMEOUT LOGFILE CMD...: run with the isolated env and a hard timeout.
# stdout and stderr go to LOGFILE. Returns the exit status (124 on timeout).
# A signal exit other than the timeout is recorded as an abort (the AD-7 shape).
l_run() {
    local t="$1" log="$2" rc; shift 2
    ( l_app_env /usr/bin/timeout -k 5 "$t" "$@" < "${l_stdin:-/dev/null}" > "$log" 2>&1
      exit $? ) 2>/dev/null
    rc=$?
    if [ "$rc" -eq 124 ] || [ "$rc" -eq 137 ]; then
        /usr/bin/pkill -9 -f "$l_kill_pat" >/dev/null 2>&1
    elif [ "$rc" -gt 128 ]; then
        l_abort_seen=1
    fi
    printf '%s rc=%s %s\n' "$(/bin/date -u +%H:%M:%SZ)" "$rc" "$*" >> "$l_runs_log"
    return "$rc"
}

# dpkg against the user-owned root (S04, S09, S10).
l_dpkg() { # LOGFILE ARGS...
    local log="$1"; shift
    /usr/bin/fakeroot /usr/bin/dpkg --force-not-root --force-bad-path \
        --force-script-chrootless --force-depends \
        --root="$l_root" --admindir="$l_root/var/lib/dpkg" \
        --log="$l_root/var/log/dpkg.log" "$@" >> "$log" 2>&1
}

l_status() { # -> "Status Version" of fotella in the user-owned root, or "absent"
    /usr/bin/dpkg-query --admindir="$l_root/var/lib/dpkg" -W -f '${Status} ${Version}' fotella 2>/dev/null \
        || echo absent
}

# Digest of every file under a tree, path<TAB>sha256, sorted.
l_digest() { # dir outfile
    ( cd "$1" && /usr/bin/find . -type f -print0 | /usr/bin/xargs -0 -r /usr/bin/sha256sum ) \
        | /usr/bin/awk '{h=$1; $1=""; sub(/^ +\*?/,""); print $0 "\t" h}' \
        | LC_ALL=C /usr/bin/sort > "$2"
}

l_make_pngs() { # dir
    /bin/mkdir -p "$1"
    /usr/bin/python3 -I - "$1" <<'PY'
import os, struct, sys, zlib
out = sys.argv[1]
def png(path, w, h, f):
    raw = b"".join(b"\x00" + bytes(c for x in range(w) for c in f(x, y)) for y in range(h))
    def chunk(t, d):
        c = struct.pack(">I", len(d)) + t + d
        return c + struct.pack(">I", zlib.crc32(t + d) & 0xffffffff)
    with open(path, "wb") as fh:
        fh.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
                 + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))
png(os.path.join(out, "sample-1.png"), 96, 64, lambda x, y: (x * 2 % 256, y * 3 % 256, 128))
png(os.path.join(out, "sample-2.png"), 96, 64, lambda x, y: (200, (x + y) % 256, x % 256))
png(os.path.join(out, "sample-3.png"), 64, 96, lambda x, y: ((x * y) % 256, 90, y * 2 % 256))
PY
}

# Start a private Xvfb on the first free display in :90-:99.
l_start_xvfb() {
    local n
    l_display=""
    [ -x /usr/bin/Xvfb ] || return 1
    for n in 90 91 92 93 94 95 96 97 98 99; do
        [ -e "/tmp/.X$n-lock" ] || [ -e "/tmp/.X11-unix/X$n" ] && continue
        /usr/bin/Xvfb ":$n" -screen 0 1600x1000x24 -nolisten tcp -noreset > "$l_out/xvfb.log" 2>&1 &
        l_xvfb_pid=$!
        local i=0
        while [ "$i" -lt 50 ]; do
            if [ -S "/tmp/.X11-unix/X$n" ]; then l_display=":$n"; return 0; fi
            kill -0 "$l_xvfb_pid" 2>/dev/null || break
            /bin/sleep 0.2; i=$((i + 1))
        done
        kill "$l_xvfb_pid" >/dev/null 2>&1; l_xvfb_pid=""
    done
    return 1
}

# ---------------------------------------------------------------------------
# S01 clean-host-and-digest-precheck
# ---------------------------------------------------------------------------
l_s01() {
    local t0 ok=1 got bytes man_sha cr2 cr2_sha cr2_bytes detail=""
    t0=$(l_now)
    l_ev S01 sanitised_path "$PATH"
    if command -v cargo rustc rustup >/dev/null 2>&1; then
        ok=0; detail="dev tool on PATH"
    fi
    l_ev S01 dev_tools_on_path "$([ "$ok" -eq 1 ] && echo none || echo present)"
    l_ev S01 account "$(/usr/bin/whoami)"
    l_ev S01 session_type "${XDG_SESSION_TYPE:-unset} (ssh_connection=${SSH_CONNECTION:+set})"
    l_ev S01 ssh_connection "${SSH_CONNECTION:-none}"
    l_ev S01 smoke_user_home "$l_home"
    l_ev S01 os_release "$(. /etc/os-release 2>/dev/null; echo "${PRETTY_NAME:-unknown}")"
    l_ev S01 glibc "$(/usr/bin/ldd --version 2>/dev/null | /usr/bin/head -1)"
    l_ev S01 artifact_type "$SMOKE_OS"
    if [ ! -f "$SMOKE_ARTIFACT" ]; then
        l_rec FAIL S01 "$t0" "artifact not found: $SMOKE_ARTIFACT"
        return
    fi
    if [ "$SMOKE_OS" = "linux-appimage" ]; then
        # Type 2 AppImage: ELF magic at 0, "AI" 0x02 at offset 8.
        got="$(/usr/bin/od -An -tx1 -N11 "$SMOKE_ARTIFACT" | /usr/bin/tr -d ' \n')"
        l_ev S01 header_bytes_0_10 "$got"
        case "$got" in
            7f454c46????????414902) l_ev S01 appimage_type2_magic true ;;
            *) l_ev S01 appimage_type2_magic false; ok=0; detail="${detail:+$detail; }not a type 2 AppImage (header $got)" ;;
        esac
    fi
    got="$(l_sha "$SMOKE_ARTIFACT")"
    bytes="$(l_size "$SMOKE_ARTIFACT")"
    l_ev S01 artifact_sha256 "$got"
    l_ev S01 artifact_bytes "$bytes"
    l_ev S01 expected_sha256 "$SMOKE_EXPECTED_SHA256"
    if [ "$got" != "$SMOKE_EXPECTED_SHA256" ]; then
        ok=0; detail="${detail:+$detail; }artifact sha256 $got != expected $SMOKE_EXPECTED_SHA256"
    fi
    cr2="$SMOKE_RAW_CORPUS/cc0/eos20d-raw.cr2"
    man_sha="$(/usr/bin/python3 -I -c '
import json, sys
def walk(o):
    if isinstance(o, dict):
        if o.get("path") == "cc0/eos20d-raw.cr2":
            print(o.get("sha256", ""), o.get("bytes", "")); sys.exit(0)
        for v in o.values(): walk(v)
    elif isinstance(o, list):
        for v in o: walk(v)
walk(json.load(open(sys.argv[1])))
' "$l_repo/ci/raw-corpus/manifest.json" 2>/dev/null)"
    if [ -f "$cr2" ] && [ -n "$man_sha" ]; then
        cr2_sha="$(l_sha "$cr2")"
        cr2_bytes="$(l_size "$cr2")"
        l_log S01 "corpus cr2 sha256=$cr2_sha bytes=$cr2_bytes manifest=$man_sha"
        if [ "$cr2_sha $cr2_bytes" = "$man_sha" ] && [ "$cr2_bytes" = "7489116" ]; then
            l_ev S01 corpus_fixture_verified true
        else
            l_ev S01 corpus_fixture_verified false
            ok=0; detail="${detail:+$detail; }corpus fixture mismatch"
        fi
    else
        l_ev S01 corpus_fixture_verified false
        ok=0; detail="${detail:+$detail; }corpus fixture or manifest entry missing"
    fi
    if [ "$ok" -eq 1 ]; then
        l_rec PASS S01 "$t0" "sha256 match, $bytes bytes, corpus fixture verified$([ "$SMOKE_OS" = "linux-appimage" ] && echo ", type 2 AppImage magic")"
    else
        l_rec FAIL S01 "$t0" "$detail"
    fi
}

# ---------------------------------------------------------------------------
# S02 artifact-layout-and-notices
# ---------------------------------------------------------------------------
l_s02() {
    local t0 ok=1 fails="" path kind target f extras toml floor maxv bad maint so notice size
    t0=$(l_now)
    toml="$l_repo/packaging/expected-contents.toml"
    l_tree="$l_out/s02-tree"
    /bin/rm -rf "$l_tree"; /bin/mkdir -p "$l_tree"
    if ! /usr/bin/dpkg-deb -x "$SMOKE_ARTIFACT" "$l_tree" >> "$l_out/S02.log" 2>&1 \
            || ! /usr/bin/dpkg-deb -e "$SMOKE_ARTIFACT" "$l_tree/DEBIAN" >> "$l_out/S02.log" 2>&1; then
        l_tree=""
        l_rec FAIL S02 "$t0" "dpkg-deb -x/-e failed"
        return
    fi
    /usr/bin/dpkg-deb -c "$SMOKE_ARTIFACT" > "$l_out/S02-contents.txt" 2>&1
    bad="$(/usr/bin/awk '$2 != "root/root"' "$l_out/S02-contents.txt" | /usr/bin/wc -l)"
    l_ev S02 entries_not_root_owned "$bad"
    [ "$bad" = "0" ] || { ok=0; fails="$fails non-root-owner($bad)"; }
    l_s02_manifest linux-deb
    # control fields.
    l_log S02 "DEBIAN/control:"
    /bin/cat "$l_tree/DEBIAN/control" >> "$l_out/S02.log" 2>&1
    for kv in "Package: fotella" "Version: 1.0.0" "Architecture: amd64"; do
        /usr/bin/grep -qx "$kv" "$l_tree/DEBIAN/control" || { ok=0; fails="$fails control:'$kv'"; }
    done
    maint="$(/usr/bin/sed -n 's/^Maintainer: //p' "$l_tree/DEBIAN/control")"
    l_ev S02 control_maintainer "$maint"
    case "$maint" in
        ""|OPEN-*|*"not for release"*|*@invalid*) ok=0; fails="$fails maintainer-placeholder('$maint')" ;;
    esac
    l_ev S02 control_depends "$(/usr/bin/sed -n 's/^Depends: //p' "$l_tree/DEBIAN/control")"
    l_s02_glibc usr/lib/fotella
    if [ "$ok" -eq 1 ]; then
        l_rec PASS S02 "$t0" "all manifest entries present, no extras, root-owned, system libs only, glibc ${l_glibc% } <= $floor"
    else
        l_rec FAIL S02 "$t0" "layout:${fails}"
    fi
}

# Shared S02 helpers. They read and set the caller's ok, fails and floor
# (bash dynamic scope); call them only from an S02 function.

# l_s02_manifest SECTION: expected rows from [[SECTION.entries]], icon_sizes and
# canonical_notices, plus the rows in l_s02_extra_rows (set by the caller
# before the call; newline-separated path<TAB>kind<TAB>target).
l_s02_manifest() {
    local sec="$1" path kind target f extras size notice so n
    /usr/bin/awk -F'"' -v sec="$sec" '
        $0 == "[[" sec ".entries]]" {if (p!="") print p "\t" k "\t" t; p=""; k=""; t=""; s=1; next}
        /^\[/ {if (s && p!="") print p "\t" k "\t" t; p=""; s=0; next}
        s && /^path/ {p=$2} s && /^kind/ {k=$2} s && /^target/ {t=$2}
        END {if (s && p!="") print p "\t" k "\t" t}
    ' "$toml" > "$l_out/S02-expected.tsv"
    for size in $(/usr/bin/awk -F'"' -v sec="$sec" '$0 == "[" sec "]" {s=1;next} /^\[/{s=0} s&&/^icon_sizes/{for(i=2;i<=NF;i+=2) print $i}' "$toml"); do
        printf 'usr/share/icons/hicolor/%s/apps/fotella.png\ticon\t\n' "$size" >> "$l_out/S02-expected.tsv"
    done
    for notice in $(/usr/bin/awk -F'"' '/^canonical_notices/{s=1;next} s&&/^\]/{s=0} s&&NF>1{print $2}' "$toml"); do
        printf 'usr/share/doc/fotella/%s\tnotice\t\n' "$notice" >> "$l_out/S02-expected.tsv"
    done
    if [ -n "${l_s02_extra_rows:-}" ]; then
        printf '%s\n' "$l_s02_extra_rows" >> "$l_out/S02-expected.tsv"
    fi
    # A parse that yields nothing must not pass as "no missing entries".
    n="$(/usr/bin/grep -c . "$l_out/S02-expected.tsv")"
    l_ev S02 expected_entries "$n"
    l_ev S02 expected_notice_rows "$(/usr/bin/grep -c "$(printf '\tnotice\t')" "$l_out/S02-expected.tsv")"
    [ "$n" -gt 0 ] || { ok=0; fails="$fails expected-manifest-empty($sec)"; }
    [ "$(/usr/bin/grep -c '^usr/share/doc/fotella/' "$l_out/S02-expected.tsv")" -ge 8 ] \
        || { ok=0; fails="$fails expected-notices<8"; }
    while IFS="$(printf '\t')" read -r path kind target; do
        [ -n "$path" ] || continue
        f="$l_tree/$path"
        case "$kind" in
            symlink)
                if [ ! -L "$f" ] || [ "$(/usr/bin/readlink "$f")" != "$target" ]; then
                    ok=0; fails="$fails missing-symlink:$path"
                fi ;;
            executable|helper)
                if [ ! -f "$f" ] || [ ! -x "$f" ]; then ok=0; fails="$fails missing-exec:$path"; fi ;;
            *)
                if [ ! -f "$f" ] || [ ! -s "$f" ]; then ok=0; fails="$fails missing:$path"; fi ;;
        esac
    done < "$l_out/S02-expected.tsv"
    ( cd "$l_tree" && /usr/bin/find . \( -type f -o -type l \) | /usr/bin/sed 's|^\./||' | LC_ALL=C /usr/bin/sort ) \
        > "$l_out/S02-tree.txt"
    extras="$(/usr/bin/cut -f1 "$l_out/S02-expected.tsv" | LC_ALL=C /usr/bin/sort \
        | LC_ALL=C /usr/bin/comm -13 - "$l_out/S02-tree.txt")"
    l_log S02 "bundled_files_manifest:"
    /bin/cat "$l_out/S02-tree.txt" >> "$l_out/S02.log"
    [ -z "$extras" ] || { ok=0; fails="$fails unexpected:$(printf '%s' "$extras" | /usr/bin/tr '\n' ',')"; }
    l_ev S02 bundled_files_count "$(/usr/bin/wc -l < "$l_out/S02-tree.txt")"
    f="$(/usr/bin/find "$l_tree" \( -iname '*.onnx' -o -iname '*.pt' -o -iname '*.safetensors' -o -iname '*.bin' \) | /usr/bin/head -5)"
    l_ev S02 model_weight_files "${f:-none}"
    [ -z "$f" ] || { ok=0; fails="$fails model-weights"; }
    f="$(/usr/bin/find "$l_tree" -iname '*wine*' | /usr/bin/head -5)"
    l_ev S02 wine_files "${f:-none}"
    [ -z "$f" ] || { ok=0; fails="$fails wine-files"; }
    so="$(/usr/bin/find "$l_tree" -name '*.so' -o -name '*.so.*' | /usr/bin/head -5)"
    l_ev S02 bundled_shared_objects "${so:-none}"
    [ -z "$so" ] || { ok=0; fails="$fails bundled-so"; }
}

# l_s02_glibc BINDIR: glibc floor and NEEDED/RUNPATH on BINDIR/fotella and
# BINDIR/fotella-raw-worker in the extracted tree. A missing ELF is a FAIL.
l_s02_glibc() {
    local f maxv weak
    floor="$(/usr/bin/sed -n 's/^FOTELLA_LINUX_GLIBC_FLOOR=//p' "$l_repo/packaging/bundle-identity.env")"
    l_ev S02 glibc_floor "${floor:-absent}"
    [ -n "$floor" ] || { ok=0; fails="$fails glibc-floor-absent"; }
    : > "$l_out/S02-needed.txt"
    l_glibc=""
    for f in "$l_tree/$1/fotella" "$l_tree/$1/fotella-raw-worker"; do
        if [ ! -f "$f" ]; then
            ok=0; fails="$fails glibc-floor-not-checked:${f#"$l_tree"/}(absent)"; continue
        fi
        printf '%s:\n' "${f#"$l_tree"/}" >> "$l_out/S02-needed.txt"
        /usr/bin/objdump -p "$f" 2>/dev/null | /usr/bin/awk '/NEEDED|RUNPATH|RPATH/' >> "$l_out/S02-needed.txt"
        # Required versions: readelf -V Vernaux entries named GLIBC_x.y under ANY
        # needed library (libc, libm, libpthread, ...; e.g. hypotf@GLIBC_2.35 is
        # versioned against libm.so.6) that are NOT flagged WEAK. WEAK ones (e.g.
        # GLIBC_2.39 for pidfd_spawnp) do not raise the floor; recorded only.
        # Same rule as packaging/linux/build-appimage.sh.
        if [ ! -x /usr/bin/readelf ]; then
            ok=0; fails="$fails glibc-floor-not-checked:readelf-missing"; continue
        fi
        /usr/bin/readelf -V "$f" > "$l_out/S02-readelf-$(basename "$f").txt" 2>&1
        maxv="$(/usr/bin/awk '/Name: GLIBC_/ && !/Flags: .*WEAK/ {for(i=1;i<=NF;i++) if($i ~ /^GLIBC_[0-9.]+$/) print $i}' \
            "$l_out/S02-readelf-$(basename "$f").txt" | /usr/bin/sort -V | /usr/bin/tail -1)"
        weak="$(/usr/bin/awk '/Name: GLIBC_/ && /Flags: .*WEAK/ {for(i=1;i<=NF;i++) if($i ~ /^GLIBC_[0-9.]+$/) print $i}' \
            "$l_out/S02-readelf-$(basename "$f").txt" | /usr/bin/sort -uV | /usr/bin/tr '\n' ' ')"
        l_ev S02 "glibc_weak_versions_$(basename "$f")" "${weak:-none} (informational, not required)"
        l_glibc="$l_glibc$(basename "$f"):${maxv:-none} "
        if [ -z "$maxv" ] || [ "$(printf '%s\n%s\n' "GLIBC_$floor" "$maxv" | /usr/bin/sort -V | /usr/bin/tail -1)" != "GLIBC_$floor" ]; then
            ok=0; fails="$fails glibc-floor:$(basename "$f")=${maxv:-none}>GLIBC_$floor"
        fi
    done
    l_log S02 "dynamic_libs_log (objdump -p NEEDED/RUNPATH):"
    /bin/cat "$l_out/S02-needed.txt" >> "$l_out/S02.log"
    # objdump errors are discarded above, so prove it produced output: a dynamic
    # ELF always has NEEDED rows, and an empty listing must not pass as "no RPATH".
    /usr/bin/grep -q 'NEEDED' "$l_out/S02-needed.txt" || { ok=0; fails="$fails objdump-needed-empty"; }
    /usr/bin/grep -q 'RUNPATH\|RPATH' "$l_out/S02-needed.txt" && { ok=0; fails="$fails rpath-set"; }
    l_ev S02 max_glibc_or_minos "${l_glibc% }"
}

# Runtime pin (AppImage). Sets l_pin_sha, l_pin_size, l_pin_src; an invalid or
# missing value leaves l_pin_sha empty, which every caller treats as FAIL.
l_load_pin() {
    local pf="$l_repo/packaging/linux/runtime/runtime-x86_64.sha256" fs="" fz=""
    l_pin_sha="${SMOKE_APPIMAGE_RUNTIME_SHA256:-}"
    l_pin_size="${SMOKE_APPIMAGE_RUNTIME_SIZE:-}"
    l_pin_src="env"
    if [ -z "$l_pin_sha" ] || [ -z "$l_pin_size" ]; then
        if [ -f "$pf" ]; then
            fs="$(/usr/bin/awk 'NR==1 && $2=="runtime-x86_64" {print $1}' "$pf")"
            fz="$(/usr/bin/awk '$1=="size" {print $2; exit}' "$pf")"
            l_pin_src="${pf#"$l_repo"/}"
            [ -n "${SMOKE_APPIMAGE_RUNTIME_SHA256:-}${SMOKE_APPIMAGE_RUNTIME_SIZE:-}" ] && l_pin_src="env+$l_pin_src"
        else
            l_pin_src="absent (no env, no $pf)"
        fi
        l_pin_sha="${l_pin_sha:-$fs}"
        l_pin_size="${l_pin_size:-$fz}"
    fi
    printf '%s' "$l_pin_sha" | /usr/bin/grep -Eqx '[0-9a-f]{64}' || l_pin_sha=""
    printf '%s' "$l_pin_size" | /usr/bin/grep -Eqx '[1-9][0-9]*' || l_pin_sha=""
}

# l_pin_digest_loc: sets l_md5_off and l_md5_len from the .digest_md5 section of
# the pinned runtime file (objdump -h: Size is col 3, File off is col 6, both hex).
# appimagetool writes the image MD5 there, so the pinned runtime has zeros and a
# built AppImage does not. Returns 1 (a FAIL for every caller) if not locatable.
l_pin_digest_loc() {
    local rt="$l_repo/packaging/linux/runtime/runtime-x86_64" row
    l_md5_off=""; l_md5_len=""
    [ -f "$rt" ] || return 1
    row="$(/usr/bin/objdump -h "$rt" 2>/dev/null | /usr/bin/awk '$2==".digest_md5" {print $3, $6; exit}')"
    [ -n "$row" ] || return 1
    l_md5_len=$((16#${row% *})); l_md5_off=$((16#${row#* }))
    [ "$l_md5_len" -gt 0 ] && [ "$l_md5_off" -gt 0 ] && [ $((l_md5_off + l_md5_len)) -le "$l_pin_size" ]
}

# l_pin_ok FILE: 0 when the first l_pin_size bytes of FILE, with the .digest_md5
# bytes zeroed, hash to l_pin_sha. Sets l_pin_got and l_pin_digest (the 16 digest
# bytes as hex, evidence). FAIL if the section cannot be located.
l_pin_ok() {
    l_pin_got=""; l_pin_digest=""
    [ -n "$l_pin_sha" ] || return 1
    [ "$(l_size "$1")" -gt "$l_pin_size" ] || { l_pin_got="file not larger than runtime"; return 1; }
    l_pin_digest_loc || { l_pin_got=".digest_md5 section not locatable in pinned runtime"; return 1; }
    l_pin_digest="$(/usr/bin/tail -c +"$((l_md5_off + 1))" "$1" | /usr/bin/head -c "$l_md5_len" | /usr/bin/od -An -tx1 | /usr/bin/tr -d ' \n')"
    l_pin_got="$( { /usr/bin/head -c "$l_md5_off" "$1"
                    /usr/bin/head -c "$l_md5_len" /dev/zero
                    /usr/bin/tail -c +"$((l_md5_off + l_md5_len + 1))" "$1" | /usr/bin/head -c "$((l_pin_size - l_md5_off - l_md5_len))"
                  } | /usr/bin/sha256sum | /usr/bin/cut -d' ' -f1)"
    [ "$l_pin_got" = "$l_pin_sha" ]
}

# S02 for linux-appimage: --appimage-extract into scratch (never the stub as the
# app), AppDir diff against [linux-appimage], glibc floor on the extracted ELFs,
# required LGPL and runtime notices, and the runtime pin.
l_s02_appimage() {
    local t0 ok=1 fails="" toml floor scratch rc f
    t0=$(l_now)
    toml="$l_repo/packaging/expected-contents.toml"
    scratch="$l_out/s02-scratch"
    l_tree=""
    /bin/rm -rf "$scratch"; /bin/mkdir -p "$scratch"
    /bin/cp "$SMOKE_ARTIFACT" "$scratch/extract.AppImage" && /bin/chmod u+x "$scratch/extract.AppImage"
    ( cd "$scratch" && /usr/bin/env TMPDIR="$l_tmp" /usr/bin/timeout -k 5 300 ./extract.AppImage --appimage-extract ) \
        > "$l_out/s02-extract.out" 2>&1
    rc=$?
    /bin/rm -f "$scratch/extract.AppImage"
    l_ev S02 extract_method "--appimage-extract (copy in $scratch)"
    l_ev S02 extract_exit "$rc"
    if [ "$rc" -ne 0 ] || [ ! -d "$scratch/squashfs-root" ]; then
        l_rec FAIL S02 "$t0" "--appimage-extract failed (rc=$rc, squashfs-root $([ -d "$scratch/squashfs-root" ] && echo present || echo absent))"
        return
    fi
    l_tree="$scratch/squashfs-root"
    l_s02_extra_rows="$(printf 'usr/share/doc/fotella/RUNTIME-SOURCE-AND-RELINK.txt\tnotice\t')"
    l_s02_manifest linux-appimage
    l_s02_extra_rows=""
    for f in LICENSE-LGPL-2.1.txt RUNTIME-SOURCE-AND-RELINK.txt; do
        if [ -s "$l_tree/usr/share/doc/fotella/$f" ]; then
            l_ev S02 "notice_$f" "present $(l_size "$l_tree/usr/share/doc/fotella/$f") B"
        else
            l_ev S02 "notice_$f" absent; ok=0; fails="$fails required-notice:$f"
        fi
    done
    l_s02_glibc usr/bin
    l_load_pin
    l_ev S02 runtime_pin_source "$l_pin_src"
    l_ev S02 runtime_pin_sha256 "${l_pin_sha:-absent}"
    l_ev S02 runtime_pin_size "${l_pin_size:-absent}"
    if [ -z "$l_pin_sha" ]; then
        l_ev S02 runtime_pin_match false; ok=0; fails="$fails runtime-pin-absent"
    elif l_pin_ok "$SMOKE_ARTIFACT"; then
        l_ev S02 runtime_prefix_sha256 "$l_pin_got"
        l_ev S02 digest_md5_section "offset=$l_md5_off len=$l_md5_len bytes=$l_pin_digest"
        l_ev S02 runtime_pin_match true
    else
        l_ev S02 runtime_prefix_sha256 "$l_pin_got"
        l_ev S02 runtime_pin_match false; ok=0; fails="$fails runtime-pin-mismatch(${l_pin_got})"
    fi
    if [ "$ok" -eq 1 ]; then
        l_rec PASS S02 "$t0" "extracted AppDir matches [linux-appimage], no extras, LGPL + runtime notices present, glibc ${l_glibc% } <= $floor, runtime prefix $l_pin_size B = pinned $l_pin_sha"
    elif [ -z "$l_pin_sha" ]; then
        l_rec FAIL S02 "$t0" "runtime pin absent; layout:${fails}"
    else
        l_rec FAIL S02 "$t0" "layout:${fails}"
    fi
}

# ---------------------------------------------------------------------------
# S03 unsigned-posture-record
# ---------------------------------------------------------------------------
l_s03() {
    local t0 members sig
    t0=$(l_now)
    if [ ! -f "$SMOKE_ARTIFACT" ]; then l_rec FAIL S03 "$t0" "precondition missing: artifact (S01)"; return; fi
    members="$(/usr/bin/ar t "$SMOKE_ARTIFACT" 2>&1)"
    l_log S03 "ar t (deb members):"
    l_log S03 "$members"
    l_ev S03 ar_members "$(printf '%s' "$members" | /usr/bin/tr '\n' ',')"
    sig="$(printf '%s\n' "$members" | /usr/bin/grep -c '^_gpg')"
    l_ev S03 embedded_gpg_members "$sig"
    l_ev S03 detached_signature_beside_artifact \
        "$(for e in .asc .sig .gpg; do [ -f "$SMOKE_ARTIFACT$e" ] && printf '%s ' "$e"; done; echo none)"
    if [ "$(printf '%s\n' "$members" | /usr/bin/head -1)" != "debian-binary" ]; then
        l_rec FAIL S03 "$t0" "not a deb ar archive: first member '$(printf '%s\n' "$members" | /usr/bin/head -1)'"
    elif [ "$sig" = "0" ]; then
        l_ev S03 signing_posture "unsigned (no GPG)"
        l_rec PASS S03 "$t0" "unsigned (no GPG): ar members $(printf '%s' "$members" | /usr/bin/tr '\n' ' '); no _gpg member"
    else
        l_ev S03 signing_posture unexpected
        l_rec FAIL S03 "$t0" "posture: $sig embedded _gpg member(s), ledger says unsigned"
    fi
}

# ---------------------------------------------------------------------------
# S04 clean-install
# ---------------------------------------------------------------------------
l_s04() {
    local t0 rc st dep missing="" p entry ok ndep=0 checked=""
    t0=$(l_now)
    if [ ! -f "$SMOKE_ARTIFACT" ]; then l_rec FAIL S04 "$t0" "precondition missing: artifact (S01)"; return; fi
    /bin/rm -rf "$l_root"
    /bin/mkdir -p "$l_root/var/lib/dpkg/info" "$l_root/var/lib/dpkg/updates" \
        "$l_root/var/lib/dpkg/triggers" "$l_root/var/lib/dpkg/alternatives" "$l_root/var/log"
    : > "$l_root/var/lib/dpkg/status"
    : > "$l_root/var/lib/dpkg/available"
    l_ev S04 install_method "fakeroot dpkg --force-not-root --force-bad-path --force-script-chrootless --force-depends --root=$l_root -i"
    l_ev S04 install_scope "user-owned root; no non-interactive sudo on plex; system install owed"
    l_dpkg "$l_out/S04.log" -i "$SMOKE_ARTIFACT"
    rc=$?
    st="$(l_status)"
    l_ev S04 install_exit_code "$rc"
    l_ev S04 dpkg_status "$st"
    l_ev S04 installed_bin_path "$l_bin"
    l_ev S04 installed_worker_path "$l_worker"
    l_ev S04 bin_symlink "$(/usr/bin/readlink "$l_root/usr/bin/fotella" 2>/dev/null || echo absent)"
    # --force-depends is needed only because the private admindir knows no
    # packages; check the host's own dpkg database satisfies each dependency.
    dep="$(/usr/bin/dpkg-query --admindir="$l_root/var/lib/dpkg" -W -f '${Depends}' fotella 2>/dev/null)"
    # Each comma entry may be an alternative group ("a | b"); it is satisfied
    # when ANY alternative is installed. Strip leading space BEFORE cutting at
    # the first space or version paren.
    while IFS= read -r entry; do
        entry="$(printf '%s' "$entry" | /usr/bin/sed 's/^ *//; s/ *$//')"
        [ -n "$entry" ] || continue
        ndep=$((ndep + 1))
        checked="$checked${checked:+; }$entry"
        ok=0
        for p in $(printf '%s' "$entry" | /usr/bin/tr '|' '\n' | /usr/bin/sed 's/^ *//; s/[ (].*//' | /usr/bin/awk 'NF'); do
            if /usr/bin/dpkg-query -W -f '${Status}' "$p" 2>/dev/null | /usr/bin/grep -q 'install ok installed'; then
                ok=1
                break
            fi
        done
        [ "$ok" -eq 1 ] || missing="$missing [$entry]"
    done <<EOF_DEPS
$(printf '%s' "$dep" | /usr/bin/tr ',' '\n')
EOF_DEPS
    l_ev S04 host_depends_checked "count=$ndep: ${checked:-none}"
    l_ev S04 host_depends "$dep"
    l_ev S04 host_depends_missing "${missing:-none}"
    if [ "$rc" -eq 0 ] && [ "$st" = "install ok installed 1.0.0" ] && [ -x "$l_bin" ] && [ -x "$l_worker" ] \
            && [ -L "$l_root/usr/bin/fotella" ] && [ "$ndep" -gt 0 ] && [ -z "$missing" ]; then
        l_rec PASS S04 "$t0" "dpkg install into user-owned root ($l_root), no non-interactive sudo on plex, system install owed; dpkg exit 0, status '$st', host satisfies Depends"
    else
        l_rec FAIL S04 "$t0" "dpkg install into user-owned root (not a system install): rc=$rc status='$st' bin=$([ -x "$l_bin" ] && echo ok || echo missing) worker=$([ -x "$l_worker" ] && echo ok || echo missing) missing-depends=${missing:-none}"
    fi
}

# S03 for linux-appimage: the AppImage signature lives in the runtime ELF
# sections .sha256_sig and .sig_key (zero-filled when unsigned). Unsigned is the
# ledger posture.
l_s03_appimage() {
    local t0 hdr sec nz=0 s tmp present=""
    t0=$(l_now)
    if [ ! -f "$SMOKE_ARTIFACT" ]; then l_rec FAIL S03 "$t0" "precondition missing: artifact (S01)"; return; fi
    hdr="$(/usr/bin/od -An -tx1 -N11 "$SMOKE_ARTIFACT" | /usr/bin/tr -d ' \n')"
    case "$hdr" in
        7f454c46????????414902) ;;
        *) l_rec FAIL S03 "$t0" "not a type 2 AppImage (header $hdr)"; return ;;
    esac
    /usr/bin/objdump -h "$SMOKE_ARTIFACT" > "$l_out/s03-sections.txt" 2>&1
    l_log S03 "objdump -h (runtime ELF sections):"
    /bin/cat "$l_out/s03-sections.txt" >> "$l_out/S03.log"
    tmp="$l_out/s03-sec.bin"
    for sec in .sha256_sig .sig_key; do
        if /usr/bin/grep -qF " $sec " "$l_out/s03-sections.txt"; then
            present="$present $sec"
            /bin/rm -f "$tmp"
            if ! /usr/bin/objcopy -O binary --only-section="$sec" "$SMOKE_ARTIFACT" "$tmp" 2>> "$l_out/S03.log"; then
                l_rec FAIL S03 "$t0" "objcopy could not read $sec"; return
            fi
            s="$(/usr/bin/tr -d '\000' < "$tmp" | /usr/bin/wc -c)"
            l_ev S03 "section_${sec#.}_nonzero_bytes" "$s"
            [ "$s" -eq 0 ] || nz=$((nz + s))
        else
            l_ev S03 "section_${sec#.}" absent
        fi
    done
    /bin/rm -f "$tmp"
    l_ev S03 signature_sections_present "${present:-none}"
    l_ev S03 detached_signature_beside_artifact \
        "$(for e in .asc .sig .gpg .zsync; do [ -f "$SMOKE_ARTIFACT$e" ] && printf '%s ' "$e"; done; echo none)"
    if [ -z "$present" ]; then
        l_rec FAIL S03 "$t0" "no .sha256_sig/.sig_key section found: cannot assert the signing posture (objdump -h)"
    elif [ "$nz" -eq 0 ]; then
        l_ev S03 signing_posture "unsigned (signature sections zero-filled)"
        l_rec PASS S03 "$t0" "unsigned: sections${present} present and zero-filled"
    else
        l_ev S03 signing_posture unexpected
        l_rec FAIL S03 "$t0" "posture: $nz non-zero signature byte(s), ledger says unsigned"
    fi
}

# S04 for linux-appimage: place in a user-owned dir under the install root (not
# under the user home, so S09/S10 home digests exclude it), chmod +x, no root.
# Then pick the run mode: FUSE when /dev/fuse and fusermount are usable and a
# --version run through FUSE succeeds; else APPIMAGE_EXTRACT_AND_RUN=1.
l_s04_appimage() {
    local t0 ok=1 fails="" owner me fm lf rc ver
    t0=$(l_now)
    if [ ! -f "$SMOKE_ARTIFACT" ]; then l_rec FAIL S04 "$t0" "precondition missing: artifact (S01)"; return; fi
    /bin/rm -rf "$l_root"; /bin/mkdir -p "$(dirname "$l_appimage")"
    l_ev S04 install_method "cp to $l_appimage; chmod u+x; no root"
    l_ev S04 install_scope "user-owned dir under the install root; AppImages need no system install"
    /bin/cp "$SMOKE_ARTIFACT" "$l_appimage" >> "$l_out/S04.log" 2>&1 && /bin/chmod u+x "$l_appimage"
    rc=$?
    l_ev S04 install_exit_code "$rc"
    owner="$( [ -f "$l_appimage" ] && /usr/bin/stat -c %U "$l_appimage" || echo absent)"
    me="$(/usr/bin/whoami)"
    l_ev S04 installed_path "$l_appimage"
    l_ev S04 installed_owner "$owner"
    l_ev S04 installed_sha256 "$( [ -f "$l_appimage" ] && l_sha "$l_appimage" || echo absent)"
    [ "$rc" -eq 0 ] && [ -x "$l_appimage" ] || { ok=0; fails="$fails place(rc=$rc)"; }
    [ "$owner" = "$me" ] || { ok=0; fails="$fails owner=$owner"; }
    [ "$me" != "root" ] || { ok=0; fails="$fails running-as-root"; }
    { [ -f "$l_appimage" ] && [ "$(l_sha "$l_appimage")" = "$(l_sha "$SMOKE_ARTIFACT")" ]; } || { ok=0; fails="$fails digest-differs"; }
    # Run mode.
    fm="$(command -v fusermount3 || command -v fusermount || echo none)"
    lf="$(/sbin/ldconfig -p 2>/dev/null | /usr/bin/grep -m1 'libfuse\.so\.2' | /usr/bin/sed 's/.*=> //')"
    l_ev S04 dev_fuse "$([ -r /dev/fuse ] && [ -w /dev/fuse ] && echo rw || echo unavailable)"
    l_ev S04 fusermount "$fm"
    l_ev S04 libfuse2 "${lf:-absent}"
    l_aimode="extract-and-run"
    if [ "$ok" -eq 1 ] && [ -r /dev/fuse ] && [ -w /dev/fuse ] && [ "$fm" != "none" ]; then
        l_aimode="fuse"
        l_run 60 "$l_out/s04-fuse-probe.out" "$l_appimage" --version
        rc=$?
        ver="$(/bin/cat "$l_out/s04-fuse-probe.out")"
        l_ev S04 fuse_probe "rc=$rc out='$ver'"
        [ "$rc" -eq 0 ] && [ "$ver" = "fotella 1.0.0" ] || l_aimode="extract-and-run"
    fi
    l_ev S04 run_mode "$l_aimode"
    if [ "$ok" -eq 1 ]; then
        l_rec PASS S04 "$t0" "placed at $l_appimage (owner $owner, +x, digest = artifact), no root; run mode $l_aimode"
    else
        l_rec FAIL S04 "$t0" "${fails# }"
    fi
}

# S09 for linux-appimage: validate-then-swap. A candidate is staged beside the
# install and must pass the runtime pin and a --version run before it replaces
# the installed file. The failed replacement is a truncated candidate, which must
# fail validation; the installed file must stay byte-identical and launch.
l_ai_validate() { # CANDIDATE LOGTAG -> 0 when valid; sets l_val_detail
    local c="$1" rc ver pin=no
    /bin/chmod u+x "$c" 2>/dev/null
    l_pin_ok "$c" && pin=yes
    l_run 60 "$l_out/s09-$2.out" "$c" --version
    rc=$?
    ver="$(/bin/cat "$l_out/s09-$2.out")"
    l_val_detail="pin=$pin version_rc=$rc version='$ver'"
    [ "$pin" = yes ] && [ "$rc" -eq 0 ] && case "$ver" in "fotella "[0-9]*) true ;; *) false ;; esac
}

l_s09_appimage() {
    local t0 ok=1 fails="" stage src rc ver pre post half n
    t0=$(l_now)
    if [ ! -x "$l_appimage" ]; then l_rec FAIL S09 "$t0" "precondition missing: installed AppImage (S04)"; return; fi
    [ -n "$l_pin_sha" ] || { ok=0; fails="$fails runtime-pin-absent(validation impossible)"; }
    stage="$(dirname "$l_appimage")/.Fotella.AppImage.new"
    l_digest "$l_home" "$l_out/s09-user-pre.tsv"
    src="${SMOKE_UPGRADE_ARTIFACT:-$SMOKE_ARTIFACT}"
    l_ev S09 replacement_source "$src$([ -z "${SMOKE_UPGRADE_ARTIFACT:-}" ] && echo ' (same AppImage; no newer one supplied)')"
    l_ev S09 major_upgrade_exercised "$([ -n "${SMOKE_UPGRADE_ARTIFACT:-}" ] && echo true || echo false)"
    /bin/rm -f "$stage"
    /bin/cp "$src" "$stage" >> "$l_out/S09.log" 2>&1
    if l_ai_validate "$stage" stage-good; then
        /bin/mv -f "$stage" "$l_appimage"; rc=$?
    else
        /bin/rm -f "$stage"; rc=1
    fi
    l_ev S09 good_candidate_validation "$l_val_detail"
    l_ev S09 replacement_exit_code "$rc"
    l_run 30 "$l_out/s09-version1.out" "$l_appimage" --version
    ver="$(/bin/cat "$l_out/s09-version1.out")"
    l_digest "$l_home" "$l_out/s09-user-mid.tsv"
    { [ "$rc" -eq 0 ] && [ "$(l_sha "$l_appimage")" = "$(l_sha "$src")" ] \
        && case "$ver" in "fotella "[0-9]*) true ;; *) false ;; esac; } \
        || { ok=0; fails="$fails in-place(rc=$rc,'$ver')"; }
    /usr/bin/cmp -s "$l_out/s09-user-pre.tsv" "$l_out/s09-user-mid.tsv" || { ok=0; fails="$fails user-data-changed-in-place"; }
    pre="$(l_sha "$l_appimage")"
    half=$(( $(l_size "$l_appimage") / 2 ))
    /usr/bin/head -c "$half" "$l_appimage" > "$stage"
    l_ev S09 truncated_copy_bytes "$half"
    if l_ai_validate "$stage" stage-trunc; then
        l_ev S09 truncated_candidate_validation "ACCEPTED ($l_val_detail)"
        ok=0; fails="$fails truncated-candidate-accepted"
    else
        l_ev S09 truncated_candidate_validation "rejected ($l_val_detail)"
    fi
    /bin/rm -f "$stage"
    [ ! -e "$stage" ] || { ok=0; fails="$fails staging-left"; }
    post="$( [ -f "$l_appimage" ] && l_sha "$l_appimage" || echo absent)"
    l_run 30 "$l_out/s09-version2.out" "$l_appimage" --version
    ver="$(/bin/cat "$l_out/s09-version2.out")"
    if [ "$post" = "$pre" ] && case "$ver" in "fotella "[0-9]*) true ;; *) false ;; esac; then
        l_ev S09 failed_replacement_rollback_ok true
    else
        l_ev S09 failed_replacement_rollback_ok false
        ok=0; fails="$fails rollback(same=$([ "$post" = "$pre" ] && echo y || echo n),'$ver')"
    fi
    l_digest "$l_home" "$l_out/s09-user-post.tsv"
    l_s09_user_data_check
    if [ "$ok" -eq 1 ]; then
        l_rec PASS S09 "$t0" "validated swap ok ($ver); truncated AppImage rejected by validation, installed file byte-identical and launches; $n user files identical"
    else
        l_rec FAIL S09 "$t0" "${fails# }"
    fi
}

# Shared S09 user-data assertion (both legs): pre and post digests identical, a
# non-zero digested count, and the named state files present. Sets the
# caller's ok, fails, n.
l_s09_user_data_check() {
    n="$(/usr/bin/grep -c . "$l_out/s09-user-pre.tsv")"
    l_ev S09 user_files_digested "$n"
    if /usr/bin/cmp -s "$l_out/s09-user-pre.tsv" "$l_out/s09-user-post.tsv"; then
        l_ev S09 pre_post_user_data_sha256_match true
    else
        l_ev S09 pre_post_user_data_sha256_match false; ok=0; fails="$fails user-data-changed"
    fi
    [ "$n" -gt 0 ] || { ok=0; fails="$fails no-user-files-digested"; }
    /usr/bin/grep -q "^\./\.cache/fotella/library\.sqlite	" "$l_out/s09-user-pre.tsv" \
        || { ok=0; fails="$fails absent:library.sqlite"; }
    /usr/bin/grep -q '/\.fotella\.ini	' "$l_out/s09-user-pre.tsv" || { ok=0; fails="$fails absent:.fotella.ini"; }
    # WI-41: the roots file and the album book live in the settings directory.
    /usr/bin/grep -q "^\./\.config/fotella/fotella-library\.roots	" "$l_out/s09-user-pre.tsv" \
        || { ok=0; fails="$fails absent:fotella-library.roots"; }
    /usr/bin/grep -q "^\./\.config/fotella/fotella-albums\.ini	" "$l_out/s09-user-pre.tsv" \
        || { ok=0; fails="$fails absent:fotella-albums.ini"; }
}

# S10 for linux-appimage: removal is deleting the file. It must have been present
# before and gone after; user data retained byte-identical.
l_s10_appimage() {
    local t0 ok=1 fails="" n before left
    t0=$(l_now)
    if [ ! -f "$l_appimage" ]; then l_rec FAIL S10 "$t0" "precondition missing: installed AppImage (S04)"; return; fi
    before="$(l_sha "$l_appimage")"
    l_ev S10 present_before "true sha256=$before"
    l_digest "$l_home" "$l_out/s10-user-pre.tsv"
    l_ev S10 removal_method "rm -f $l_appimage"
    /bin/rm -f "$l_appimage"
    if [ -e "$l_appimage" ]; then
        l_ev S10 binaries_removed false; ok=0; fails="$fails file-remains"
    else
        l_ev S10 binaries_removed true
    fi
    left="$(/usr/bin/pgrep -af "$l_kill_pat" 2>/dev/null | /usr/bin/grep -v pgrep | /usr/bin/head -3)"
    l_ev S10 processes_remaining "${left:-none}"
    [ -z "$left" ] || { ok=0; fails="$fails processes-remain"; }
    l_digest "$l_home" "$l_out/s10-user-post.tsv"
    l_s10_user_data_check
    if [ "$ok" -eq 1 ]; then
        l_rec PASS S10 "$t0" "AppImage present before (sha256 $before) and deleted, $n user files byte-identical"
    else
        l_rec FAIL S10 "$t0" "${fails# }"
    fi
}

# Shared S10 user-data assertion (both legs). Sets the caller's ok, fails, n.
l_s10_user_data_check() {
    n="$(/usr/bin/grep -c . "$l_out/s10-user-post.tsv")"
    l_ev S10 retained_user_files_count "$n"
    l_log S10 "$(/usr/bin/cut -f1 "$l_out/s10-user-post.tsv")"
    if /usr/bin/cmp -s "$l_out/s10-user-pre.tsv" "$l_out/s10-user-post.tsv"; then
        l_ev S10 user_data_digest_match true
    else
        l_ev S10 user_data_digest_match false; ok=0; fails="$fails user-data-changed"
    fi
    [ "$n" -gt 0 ] || { ok=0; fails="$fails no-user-files"; }
    /usr/bin/grep -q "^\./\.cache/fotella/library\.sqlite	" "$l_out/s10-user-post.tsv" \
        || { ok=0; fails="$fails absent:library.sqlite"; }
    /usr/bin/grep -q '/\.fotella\.ini	' "$l_out/s10-user-post.tsv" || { ok=0; fails="$fails absent:.fotella.ini"; }
    # WI-41: the roots file and the album book live in the settings directory.
    /usr/bin/grep -q "^\./\.config/fotella/fotella-library\.roots	" "$l_out/s10-user-post.tsv" \
        || { ok=0; fails="$fails absent:fotella-library.roots"; }
    /usr/bin/grep -q "^\./\.config/fotella/fotella-albums\.ini	" "$l_out/s10-user-post.tsv" \
        || { ok=0; fails="$fails absent:fotella-albums.ini"; }
}

# ---------------------------------------------------------------------------
# S05 zero-arg-and-capability-launch
# ---------------------------------------------------------------------------
l_s05() {
    local t0 ok=1 fails="" ver rc caps np line pics
    t0=$(l_now)
    if [ ! -x "$l_bin" ]; then l_rec FAIL S05 "$t0" "precondition missing: installed app (S04)"; return; fi
    l_run 30 "$l_out/s05-version.out" "$l_launch" --version
    rc=$?
    ver="$(/bin/cat "$l_out/s05-version.out")"
    l_ev S05 version_stdout "$ver"
    { [ "$rc" -eq 0 ] && [ "$ver" = "fotella 1.0.0" ]; } || { ok=0; fails="$fails version(rc=$rc,'$ver')"; }
    l_run 120 "$l_out/s05-caps.out" "$l_launch" --print-capabilities --log-file "$l_out/caps.log"
    rc=$?
    line="$(/usr/bin/grep '^RAW worker: ' "$l_out/caps.log" 2>/dev/null | /usr/bin/head -1)"
    l_ev S05 resolved_worker_path "${line#RAW worker: }"
    caps="$(/usr/bin/grep -c '^capability=' "$l_out/caps.log" 2>/dev/null)"
    np="$(/usr/bin/grep -c 'not_probed' "$l_out/caps.log" 2>/dev/null)"
    l_ev S05 capability_lines_count "${caps:-0}"
    l_ev S05 not_probed_count "${np:-0}"
    l_log S05 "$(/usr/bin/grep '^capability=' "$l_out/caps.log" 2>/dev/null)"
    [ "$rc" -eq 0 ] || { ok=0; fails="$fails caps-rc=$rc"; }
    if [ "$SMOKE_OS" = "linux-appimage" ]; then
        # Sibling worker inside the AppImage's own mount or extraction dir.
        case "${line#RAW worker: }" in
            "$l_tmp"/*/usr/bin/fotella-raw-worker|/tmp/.mount_*/usr/bin/fotella-raw-worker)
                l_ev S05 worker_inside_appimage true ;;
            *) l_ev S05 worker_inside_appimage false; ok=0; fails="$fails worker-path('${line#RAW worker: }')" ;;
        esac
        l_ev S05 run_mode "$l_aimode"
    else
        [ "$line" = "RAW worker: $l_worker" ] || { ok=0; fails="$fails worker-path('${line#RAW worker: }')"; }
    fi
    [ "${caps:-0}" = "10" ] || { ok=0; fails="$fails caps=${caps:-0}"; }
    [ "${np:-0}" = "0" ] || { ok=0; fails="$fails not_probed=$np"; }
    /usr/bin/grep -q 'RAW support unavailable' "$l_out/caps.log" 2>/dev/null && { ok=0; fails="$fails raw-unavailable"; }
    if [ -z "$l_display" ]; then
        l_rec FAIL S05 "$t0" "${fails# } no virtual display (Xvfb did not start)"; return
    fi
    pics="$(cd "$l_home/Pictures" && pwd -P)"
    l_run "$l_gui_timeout" "$l_out/s05-smoke.out" "$l_launch" --smoke --log-file "$l_out/smoke.log"
    rc=$?
    l_ev S05 smoke_exit "$rc"
    l_ev S05 iced_backend_env "${ICED_BACKEND:-unset}"
    l_ev S05 gpu_device_line "$(/usr/bin/grep -m1 '^GPU device:' "$l_out/smoke.log" 2>/dev/null)"
    l_log S05 "$(/usr/bin/grep -E '^(launch:|SMOKE |warning|error)' "$l_out/smoke.log" 2>/dev/null)"
    line="$(/usr/bin/grep '^SMOKE all_thumbs ' "$l_out/smoke.log" 2>/dev/null | /usr/bin/tail -1)"
    if [ "$rc" -eq 0 ] && /usr/bin/grep -q '^SMOKE first_screen ' "$l_out/smoke.log" \
            && [ -n "$line" ] && printf '%s' "$line" | /usr/bin/grep -q ' failed=0 ' \
            && /usr/bin/grep -qxF "launch: no persisted library roots, opening $pics" "$l_out/smoke.log"; then
        l_ev S05 smoke_all_thumbs_ok true
    else
        l_ev S05 smoke_all_thumbs_ok false
        ok=0; fails="$fails smoke(rc=$rc,'$line')"
    fi
    if [ "$ok" -eq 1 ]; then
        l_rec PASS S05 "$t0" "$ver; 10 caps, 0 not_probed, sibling worker${l_aimode:+ (AppImage $l_aimode)}; zero-arg smoke (Xvfb $l_display, ICED_BACKEND=${ICED_BACKEND:-unset}): $line"
    else
        l_rec FAIL S05 "$t0" "${fails# }"
    fi
}

# ---------------------------------------------------------------------------
# S06 bundled-raw-worker-decode
# ---------------------------------------------------------------------------
l_s06() {
    local t0 ok=1 fails="" rc line rss cr2 fb
    t0=$(l_now)
    if [ ! -x "$l_bin" ]; then l_rec FAIL S06 "$t0" "precondition missing: installed app (S04)"; return; fi
    if [ ! -x "$l_worker" ]; then l_rec FAIL S06 "$t0" "precondition missing: worker $l_worker (S02/S04)"; return; fi
    l_ev S06 worker_source "$([ "$SMOKE_OS" = "linux-appimage" ] && echo "extracted AppDir (S02, same bytes as shipped): $l_worker" || echo "installed: $l_worker")"
    cr2="$SMOKE_RAW_CORPUS/cc0/eos20d-raw.cr2"
    /bin/mkdir -p "$l_home/Pictures/raw"
    /bin/cp "$cr2" "$l_home/Pictures/raw/" 2>> "$l_out/S06.log" || { l_rec FAIL S06 "$t0" "cannot copy $cr2"; return; }
    if [ -n "$l_display" ]; then
        l_run "$l_gui_timeout" "$l_out/s06-smoke.out" "$l_launch" "$l_home/Pictures/raw" --smoke --log-file "$l_out/raw-smoke.log"
        rc=$?
        line="$(/usr/bin/grep '^SMOKE all_thumbs ' "$l_out/raw-smoke.log" 2>/dev/null | /usr/bin/tail -1)"
        l_log S06 "$(/usr/bin/grep -E '^(RAW worker|launch:|library:|SMOKE |warning)' "$l_out/raw-smoke.log" 2>/dev/null)"
        l_ev S06 smoke_exit "$rc"
        if [ "$rc" -eq 0 ] && [ -n "$line" ] && printf '%s' "$line" | /usr/bin/grep -q ' failed=0 ' \
                && ! /usr/bin/grep -q 'RAW support unavailable' "$l_out/raw-smoke.log"; then
            l_ev S06 raw_decode_status "ok ($line)"
        else
            l_ev S06 raw_decode_status "failed (rc=$rc, $line)"
            ok=0; fails="$fails smoke(rc=$rc,'$line')"
        fi
    else
        l_ev S06 raw_decode_status "not run: no virtual display"
        ok=0; fails="$fails raw-smoke-not-run(no display)"
    fi
    printf 'AUTHORIZE\n' > "$l_out/s06-authorize.txt"
    l_stdin="$l_out/s06-authorize.txt"
    l_run 120 "$l_out/s06-worker.out" /usr/bin/env FOTELLA_RAW_WORKER_REPORT_RSS=1 \
        "$l_worker" decode-managed "$l_home/Pictures/raw/eos20d-raw.cr2" "$l_out/s06-frame.bin" 400000000
    rc=$?
    l_stdin=""
    fb="$( [ -f "$l_out/s06-frame.bin" ] && l_size "$l_out/s06-frame.bin" || echo 0)"
    l_ev S06 worker_probe_record "$(/usr/bin/head -1 "$l_out/s06-worker.out")"
    l_ev S06 worker_frame_bytes "$fb"
    /bin/rm -f "$l_out/s06-frame.bin"
    rss="$(/usr/bin/sed -n 's/^FOTELLA_PEAK_RSS_BYTES=//p' "$l_out/s06-worker.out" | /usr/bin/tail -1)"
    l_ev S06 worker_exit "$rc"
    l_ev S06 worker_peak_rss_bytes "${rss:-absent}"
    { [ "$rc" = "0" ] && [ "$fb" -gt 0 ] && [ -n "$rss" ]; } || { ok=0; fails="$fails worker(rc=$rc,frame=$fb,rss=${rss:-absent})"; }
    if [ "$ok" -eq 1 ]; then
        l_rec PASS S06 "$t0" "RAW smoke failed=0, worker decode-managed ok ($fb B frame), peak RSS $rss B"
    else
        l_rec FAIL S06 "$t0" "${fails# }"
    fi
}

# ---------------------------------------------------------------------------
# S07a utf8-persistence-script
# ---------------------------------------------------------------------------
l_s07a() {
    local t0 rc fails="" s missing="" usage probe i idx script chk crc shown
    local s1='東京カメラ' s2='照片管理' s3='Café Münchën'
    t0=$(l_now)
    if [ ! -x "$l_bin" ]; then l_rec FAIL S07a "$t0" "precondition missing: installed app (S04)"; return; fi
    if [ -z "$l_display" ]; then l_rec FAIL S07a "$t0" "precondition missing: virtual display (Xvfb did not start)"; return; fi
    l_run "$l_gui_timeout" "$l_out/s07a.out" "$l_launch" "$l_home/Pictures" \
        --edit-script "search=$s1,search=$s2,search=$s3,search=" --log-file "$l_out/s07a.log"
    rc=$?
    l_log S07a "$(/usr/bin/grep -E '^EDIT ' "$l_out/s07a.log" 2>/dev/null)"
    for s in "$s1" "$s2" "$s3"; do
        /usr/bin/grep -qF "EDIT search query=\"$s\"" "$l_out/s07a.log" 2>/dev/null || fails="$fails search-echo:$s"
    done
    /usr/bin/grep -q '^EDIT done$' "$l_out/s07a.log" 2>/dev/null || fails="$fails no-EDIT-done(rc=$rc)"
    l_ev S07a search_utf8_echo "$([ -z "$fails" ] && echo exact || echo "mismatch:$fails")"
    # The verbs the persistence run needs, probed from the usage text.
    l_run 30 "$l_out/s07a-usage.out" "$l_launch" --help
    usage="$(/bin/cat "$l_out/s07a-usage.out")"
    for s in caption= keywords= album-title= album-description= text=; do
        case "$usage" in *"$s"*) ;; *) missing="$missing ${s%=}" ;; esac
    done
    if [ -n "$missing" ]; then
        l_ev S07a utf8_persistence_digest "not computed"
        l_ev S07a text_op_rendered false
        l_rec FAIL S07a "$t0" "precondition missing: edit-script verbs${missing} (P7-I7b); search UTF-8 echo ${fails:+NOT }exact"
        return
    fi
    # Session 1: write caption, keywords, an album (title and description) and a
    # text op through the real stores. Index 0 can be the RAW, which refuses a
    # text op, so map the indices with a probe run and use the last PNG (S08
    # edits the first one).
    probe="library"
    i=0
    while [ "$i" -lt 8 ]; do probe="$probe,open=$i,show,back"; i=$((i + 1)); done
    l_run "$l_gui_timeout" "$l_out/s07a-0.out" "$l_launch" --edit-script "$probe" --log-file "$l_out/s07a-0.log"
    idx="$(/usr/bin/grep '^EDIT show ' "$l_out/s07a-0.log" 2>/dev/null \
        | /usr/bin/awk '{for(f=1;f<=NF;f++) if($f ~ /^photo=/) {n++; if($f ~ /\.png$/) last=n-1}} END{if(last!="") print last}')"
    if [ -z "$idx" ]; then
        l_ev S07a utf8_persistence_digest "not computed"
        l_rec FAIL S07a "$t0" "no PNG found in the library index map (probe run)"; return
    fi
    l_ev S07a edited_index "$idx"
    script="open=$idx,caption=$s1,keywords=$s2;$s3,album-title=$s3,album-description=$s2,text=$s1,show"
    l_ev S07a script_session1 "$script"
    l_run "$l_gui_timeout" "$l_out/s07a-1.out" "$l_launch" "$l_home/Pictures" --edit-script "$script" --log-file "$l_out/s07a-1.log"
    rc=$?
    l_log S07a "session1 rc=$rc"
    l_log S07a "$(/usr/bin/grep -E '^EDIT (caption|keywords|album|text|show|error|done)' "$l_out/s07a-1.log" 2>/dev/null | /usr/bin/cut -c1-300)"
    [ "$rc" -eq 0 ] && /usr/bin/grep -q '^EDIT done$' "$l_out/s07a-1.log" || fails="$fails session1(rc=$rc)"
    /usr/bin/grep -qF "EDIT caption saved=true photo=" "$l_out/s07a-1.log" || fails="$fails caption-not-saved"
    /usr/bin/grep -qF "EDIT keywords saved=true photo=" "$l_out/s07a-1.log" || fails="$fails keywords-not-saved"
    /usr/bin/grep -qF "EDIT album-title created=true title=\"$s3\"" "$l_out/s07a-1.log" || fails="$fails album-not-created"
    /usr/bin/grep -qF "EDIT album-description saved=true" "$l_out/s07a-1.log" || fails="$fails album-description-not-saved"
    # The stored files, read back as UTF-8 and compared by digest.
    chk="$(/usr/bin/python3 -I "$l_repo/scripts/release-smoke/s07a-check.py" "$l_home" 2>&1)"
    crc=$?
    l_log S07a "$chk"
    l_ev S07a utf8_persistence_digest "$(printf '%s\n' "$chk" | /usr/bin/sed -n 's/^readback_digest=//p')"
    l_ev S07a utf8_persistence_expected "$(printf '%s\n' "$chk" | /usr/bin/sed -n 's/^expected_digest=//p')"
    [ "$crc" -eq 0 ] || fails="$fails on-disk($(printf '%s\n' "$chk" | /usr/bin/sed -n 's/^RESULT FAIL //p'))"
    # Relaunch: the index finds the photo by the stored caption and keyword, and
    # the edit stack reloads the text op.
    l_run "$l_gui_timeout" "$l_out/s07a-2.out" "$l_launch" --edit-script "search=$s1,search=$s2,search=,open=$idx,show" --log-file "$l_out/s07a-2.log"
    rc=$?
    l_log S07a "$(/usr/bin/grep -E '^EDIT (search|show|error|done)' "$l_out/s07a-2.log" 2>/dev/null | /usr/bin/cut -c1-300)"
    for s in "$s1" "$s2"; do
        shown="$(/usr/bin/sed -n "s/^EDIT search query=\"$s\" shown=\([0-9]*\)\$/\1/p" "$l_out/s07a-2.log" | /usr/bin/head -1)"
        case "${shown:-0}" in 0) fails="$fails relaunch-search-empty:$s" ;; esac
    done
    /usr/bin/grep '^EDIT show ' "$l_out/s07a-2.log" | /usr/bin/grep -qF "text: \"$s1\"" \
        || fails="$fails relaunch-text-op-missing"
    /usr/bin/grep -q '^EDIT done$' "$l_out/s07a-2.log" || fails="$fails relaunch-no-EDIT-done(rc=$rc)"
    l_ev S07a text_op_rendered "$(/usr/bin/grep '^EDIT show ' "$l_out/s07a-2.log" | /usr/bin/grep -qF "text: \"$s1\"" && echo true || echo false) (text op reloaded from the edit store after relaunch; pixels not compared)"
    if [ -z "$fails" ]; then
        l_rec PASS S07a "$t0" "caption, keywords, album title and description, text op stored as UTF-8 and read back (digest match); relaunch search and text op ok; search echo exact"
    else
        l_rec FAIL S07a "$t0" "${fails# }"
    fi
}

# ---------------------------------------------------------------------------
# S07b live-ime-and-keyboard-attestation
# ---------------------------------------------------------------------------
# l_type_chars TEXT: one xdotool call per character, with a pause. xdotool types
# a non-ASCII character by remapping a scratch keycode; consecutive remaps in one
# call can outrun the client's keymap refresh and deliver the wrong or no
# character (observed on plex 2026-11-08: "üé ü" read back as "éé ü"), which is
# a harness race, not app behaviour.
l_type_chars() {
    local LC_ALL=C.UTF-8 s="$1" i=0 c
    while [ "$i" -lt "${#s}" ]; do
        c="${s:$i:1}"
        l_app_env /usr/bin/xdotool type --delay 50 -- "$c" || return 1
        /bin/sleep 0.4
        i=$((i + 1))
    done
}

# With SMOKE_IME_ATTESTATION (or out/ime-attestation.json) present, validate the
# operator file as the macOS and Windows legs do. Without it, run the automated
# keyboard-input check (D24, Josh 2026-11-08 "Accept automated for now"):
# xdotool focuses the search field (Ctrl+F) and types non-ASCII text through
# synthetic X key events; the edit script's `library` verb prints the field's
# value back. This is keyboard input under Xvfb, not a live input method.
l_s07b() {
    local t0 f res text wid pid rc line xrc
    t0=$(l_now)
    f="${SMOKE_IME_ATTESTATION:-$l_out/ime-attestation.json}"
    l_ev S07b attestation_path "$f"
    if [ -f "$f" ]; then
        res="$(/usr/bin/python3 -I -c '
import json, sys
d = json.load(open(sys.argv[1]))
miss = [k for k in ("ime_operator", "ime_input_source", "preedit_commit_verified") if k not in d]
if miss: print("missing:" + ",".join(miss)); sys.exit(1)
if d["preedit_commit_verified"] is not True: print("preedit_commit_verified is not true"); sys.exit(1)
print("operator=%s source=%s" % (d["ime_operator"], d["ime_input_source"]))
' "$f" 2>&1)"
        if [ $? -eq 0 ]; then
            l_ev S07b ime_attestation "$res"; l_rec PASS S07b "$t0" "$res"
        else
            l_rec FAIL S07b "$t0" "attestation invalid: $res"
        fi
        return
    fi
    l_ev S07b method "automated; xdotool key events under Xvfb; no live IME attestation"
    if [ ! -x "$l_bin" ]; then l_rec FAIL S07b "$t0" "precondition missing: installed app (S04)"; return; fi
    if [ -z "$l_display" ] || [ ! -x /usr/bin/xdotool ]; then
        l_rec FAIL S07b "$t0" "precondition missing: virtual display or xdotool; no operator attestation"; return
    fi
    text='Café Münchën 東京カメラ 😀'
    l_ev S07b typed_text "$text"
    ( l_app_env /usr/bin/timeout -k 5 120 "$l_launch" "$l_home/Pictures" \
        --edit-script 'back,wait=45000,library' --log-file "$l_out/s07b.log" \
        < /dev/null > "$l_out/s07b.out" 2>&1 ) &
    pid=$!
    # Poll for the window while the app is alive; stop early if it dies.
    wid=""
    local i=0
    while [ "$i" -lt 45 ] && [ -z "$wid" ]; do
        if ! kill -0 "$pid" 2>/dev/null; then
            l_ev S07b app_died_before_window true; break
        fi
        wid="$(l_app_env /usr/bin/xdotool search --onlyvisible --name '^Fotella' 2>>"$l_out/S07b.log" | /usr/bin/head -1)"
        [ -n "$wid" ] || /bin/sleep 1
        i=$((i + 1))
    done
    l_ev S07b window_id "${wid:-none}"
    xrc=1
    if [ -n "$wid" ]; then
        /bin/sleep 4
        {
            l_app_env /usr/bin/xdotool windowfocus --sync "$wid" \
                && /bin/sleep 1 \
                && l_app_env /usr/bin/xdotool key --clearmodifiers ctrl+f \
                && /bin/sleep 1 \
                && l_type_chars "$text"
        } >> "$l_out/S07b.log" 2>&1
        xrc=$?
    fi
    l_ev S07b xdotool_exit "$xrc"
    wait "$pid"
    rc=$?
    printf '%s rc=%s %s\n' "$(/bin/date -u +%H:%M:%SZ)" "$rc" "s07b back,wait=45000,library" >> "$l_runs_log"
    [ "$rc" -gt 128 ] && [ "$rc" -ne 137 ] && l_abort_seen=1
    line="$(/usr/bin/grep '^EDIT library ' "$l_out/s07b.log" 2>/dev/null | /usr/bin/tail -1)"
    l_log S07b "$line"
    l_ev S07b app_exit "$rc"
    l_ev S07b readback "$(printf '%s' "$line" | /usr/bin/sed -n 's/.* search=\("[^"]*"\) shown=.*/\1/p')"
    if [ "$xrc" -eq 0 ] && [ "$rc" -eq 0 ] && printf '%s' "$line" | /usr/bin/grep -qF "search=\"$text\" "; then
        l_rec PASS S07b "$t0" "automated; no live IME attestation: xdotool typed '$text' into search under Xvfb, read back exact"
    else
        l_rec FAIL S07b "$t0" "automated keyboard check (no live IME attestation): xdotool=$xrc app=$rc readback='$(printf '%s' "$line" | /usr/bin/sed -n 's/.* search=\("[^"]*"\) shown=.*/\1/p')' want \"$text\""
    fi
}

# ---------------------------------------------------------------------------
# S08 import-edit-export-print-reopen
# ---------------------------------------------------------------------------
l_s08() {
    local t0 ok=1 fails="" rc script pdf print_ok=0 show1 show2 n p1 p2 o1 o2 pbytes probe i idx
    t0=$(l_now)
    if [ ! -x "$l_bin" ]; then l_rec FAIL S08 "$t0" "precondition missing: installed app (S04)"; return; fi
    if [ -z "$l_display" ]; then l_rec FAIL S08 "$t0" "precondition missing: virtual display (Xvfb did not start)"; return; fi
    pdf="$l_out/s08-print.pdf"
    l_run 30 "$l_out/s08-usage.out" "$l_launch" --help
    l_ev S08 usage_lists_print_pdf "$(/usr/bin/grep -q 'print-pdf' "$l_out/s08-usage.out" && echo yes || echo no)"
    l_run 30 "$l_out/s08-probe.out" "$l_launch" --edit-script "print-pdf=$pdf:single:letter:300" --version
    if [ $? -eq 0 ]; then print_ok=1; fi
    l_ev S08 print_pdf_verb_parses "$([ "$print_ok" -eq 1 ] && echo yes || echo no)"
    # Map library indices to photos and edit the first PNG (index 0 can be the RAW).
    probe="library"
    i=0
    while [ "$i" -lt 8 ]; do probe="$probe,open=$i,show,back"; i=$((i + 1)); done
    l_run "$l_gui_timeout" "$l_out/s08-0.out" "$l_launch" --edit-script "$probe" --log-file "$l_out/s08-0.log"
    idx="$(/usr/bin/grep '^EDIT show ' "$l_out/s08-0.log" 2>/dev/null \
        | /usr/bin/awk '{for(f=1;f<=NF;f++) if($f ~ /^photo=/) {n++; if($f ~ /\.png$/) {print n-1; exit}}}')"
    l_log S08 "index map: $(/usr/bin/grep '^EDIT show ' "$l_out/s08-0.log" 2>/dev/null | /usr/bin/sed -n 's/.* photo=\([^ ]*\) .*/\1/p' | /usr/bin/tr '\n' ' ')"
    if [ -z "$idx" ]; then
        l_rec FAIL S08 "$t0" "no PNG found in the library index map (probe run)"; return
    fi
    l_ev S08 edited_index "$idx"
    script="open=$idx,rotate=right,filllight=0.3,show,export"
    [ "$print_ok" -eq 1 ] && script="$script,print-pdf=$pdf:single:letter:300,output-wait"
    l_ev S08 script_session1 "$script (caption omitted: no caption verb at this head, P7-I7b)"
    l_run "$l_gui_timeout" "$l_out/s08-1.out" "$l_launch" "$l_home/Pictures" --edit-script "$script" --log-file "$l_out/s08-1.log"
    rc=$?
    l_log S08 "session1 rc=$rc"
    l_log S08 "$(/usr/bin/grep -E '^(EDIT|OUTPUT|library:)' "$l_out/s08-1.log" 2>/dev/null)"
    { [ "$rc" -eq 0 ] && /usr/bin/grep -q '^EDIT done$' "$l_out/s08-1.log"; } || { ok=0; fails="$fails session1(rc=$rc)"; }
    /usr/bin/grep -q '^EDIT export status="Exported to ' "$l_out/s08-1.log" || { ok=0; fails="$fails export"; }
    n="$(/usr/bin/find "$l_home/Pictures" -path '*fotella-exports/*' -type f ! -name '.fotella-exports' | /usr/bin/wc -l)"
    l_ev S08 export_files_count "$n"
    [ "$n" -ge 1 ] || { ok=0; fails="$fails no-export-file"; }
    if [ "$print_ok" -eq 1 ]; then
        pbytes="$( [ -f "$pdf" ] && l_size "$pdf" || echo 0)"
        l_ev S08 pdf_export_bytes "$pbytes"
        if [ "$pbytes" -gt 0 ] && [ "$(/usr/bin/head -c 5 "$pdf")" = "%PDF-" ]; then :; else
            ok=0; fails="$fails pdf(bytes=$pbytes)"
        fi
    else
        l_ev S08 pdf_export_bytes 0
    fi
    l_run "$l_gui_timeout" "$l_out/s08-2.out" "$l_launch" --edit-script "library,open=$idx,show" --log-file "$l_out/s08-2.log"
    rc=$?
    l_log S08 "session2 rc=$rc"
    l_log S08 "$(/usr/bin/grep -E '^(launch:|EDIT)' "$l_out/s08-2.log" 2>/dev/null)"
    { [ "$rc" -eq 0 ] && /usr/bin/grep -q '^EDIT done$' "$l_out/s08-2.log"; } || { ok=0; fails="$fails session2(rc=$rc)"; }
    /usr/bin/grep -q '^launch: [0-9]* persisted library roots' "$l_out/s08-2.log" || { ok=0; fails="$fails not-persisted-roots"; }
    show1="$(/usr/bin/grep '^EDIT show ' "$l_out/s08-1.log" 2>/dev/null | /usr/bin/tail -1)"
    show2="$(/usr/bin/grep '^EDIT show ' "$l_out/s08-2.log" 2>/dev/null | /usr/bin/tail -1)"
    p1="$(printf '%s' "$show1" | /usr/bin/sed -n 's/.* photo=\([^ ]*\) .*/\1/p')"
    p2="$(printf '%s' "$show2" | /usr/bin/sed -n 's/.* photo=\([^ ]*\) .*/\1/p')"
    o1="$(printf '%s' "$show1" | /usr/bin/sed -n 's/.* ops=\(.*\) journal=.*/\1/p')"
    o2="$(printf '%s' "$show2" | /usr/bin/sed -n 's/.* ops=\(.*\) journal=.*/\1/p')"
    l_log S08 "reopen photo1=$p1 photo2=$p2"
    l_log S08 "reopen ops1=$o1"
    l_log S08 "reopen ops2=$o2"
    if [ -n "$p1" ] && [ "$p1" = "$p2" ] && [ -n "$o1" ] && [ "$o1" = "$o2" ] && [ "$o1" != "[]" ]; then
        l_ev S08 reopen_state_match true
    else
        l_ev S08 reopen_state_match false
        ok=0; fails="$fails reopen-mismatch"
    fi
    if [ "$print_ok" -ne 1 ]; then
        l_rec FAIL S08 "$t0" "precondition missing: print-pdf verb (Phase 6A P6A-I3); rest:${fails:- ok (export $n, reopen match)}"
    elif [ "$ok" -eq 1 ]; then
        l_rec PASS S08 "$t0" "export $n file(s), pdf $pbytes B, reopen photo=$p1 ops match; caption step omitted (no verb, P7-I7b)"
    else
        l_rec FAIL S08 "$t0" "${fails# }"
    fi
}

# ---------------------------------------------------------------------------
# S09 upgrade-and-failed-replacement (section 4.2)
# ---------------------------------------------------------------------------
# In place: dpkg -i of the same .deb over the install. Failed replacement: a
# truncated copy of the .deb, which dpkg must reject with the prior install
# byte-identical and still registered.
l_s09() {
    local t0 ok=1 fails="" rc ver binpre wrkpre binpost wrkpost st trunc half f1 n
    t0=$(l_now)
    if [ ! -x "$l_bin" ]; then l_rec FAIL S09 "$t0" "precondition missing: installed app (S04)"; return; fi
    l_digest "$l_home" "$l_out/s09-user-pre.tsv"
    binpre="$(l_sha "$l_bin")"; wrkpre="$(l_sha "$l_worker")"
    l_dpkg "$l_out/S09.log" -i "$SMOKE_ARTIFACT"
    rc=$?
    l_ev S09 replacement_exit_code "$rc"
    l_run 30 "$l_out/s09-version1.out" "$l_launch" --version
    ver="$(/bin/cat "$l_out/s09-version1.out")"
    l_digest "$l_home" "$l_out/s09-user-mid.tsv"
    st="$(l_status)"
    l_ev S09 status_after_reinstall "$st"
    { [ "$rc" -eq 0 ] && [ "$ver" = "fotella 1.0.0" ] && [ "$st" = "install ok installed 1.0.0" ] \
        && [ "$(l_sha "$l_bin")" = "$binpre" ]; } || { ok=0; fails="$fails in-place(rc=$rc,'$ver','$st')"; }
    /usr/bin/cmp -s "$l_out/s09-user-pre.tsv" "$l_out/s09-user-mid.tsv" || { ok=0; fails="$fails user-data-changed-in-place"; }
    l_ev S09 major_upgrade_exercised "${SMOKE_UPGRADE_ARTIFACT:+set but not used: }false (no higher-version deb; same-version reinstall used)"
    trunc="$l_out/corrupt-fotella.deb"
    half=$(( $(l_size "$SMOKE_ARTIFACT") / 2 ))
    /usr/bin/head -c "$half" "$SMOKE_ARTIFACT" > "$trunc"
    l_ev S09 truncated_copy_bytes "$half"
    l_dpkg "$l_out/S09.log" -i "$trunc"
    f1=$?
    /bin/rm -f "$trunc"
    l_ev S09 failed_replacement_truncated_exit "$f1"
    binpost="$( [ -f "$l_bin" ] && l_sha "$l_bin" || echo absent)"
    wrkpost="$( [ -f "$l_worker" ] && l_sha "$l_worker" || echo absent)"
    st="$(l_status)"
    l_ev S09 status_after_failed "$st"
    l_run 30 "$l_out/s09-version2.out" "$l_launch" --version
    ver="$(/bin/cat "$l_out/s09-version2.out")"
    l_digest "$l_home" "$l_out/s09-user-post.tsv"
    if [ "$f1" -ne 0 ] && [ "$binpost" = "$binpre" ] && [ "$wrkpost" = "$wrkpre" ] \
            && [ "$st" = "install ok installed 1.0.0" ] && [ "$ver" = "fotella 1.0.0" ]; then
        l_ev S09 failed_replacement_rollback_ok true
    else
        l_ev S09 failed_replacement_rollback_ok false
        ok=0; fails="$fails rollback(trunc=$f1,bin-same=$([ "$binpost" = "$binpre" ] && echo y || echo n),'$st','$ver')"
    fi
    l_s09_user_data_check
    if [ "$ok" -eq 1 ]; then
        l_rec PASS S09 "$t0" "same-version dpkg -i over install ok (user-owned root); truncated deb rejected (exit $f1), prior install intact and registered; $n user files identical"
    else
        l_rec FAIL S09 "$t0" "${fails# }"
    fi
}

# ---------------------------------------------------------------------------
# S10 uninstall-data-retention
# ---------------------------------------------------------------------------
l_s10() {
    local t0 ok=1 fails="" n rc st left
    t0=$(l_now)
    if [ ! -x "$l_bin" ]; then l_rec FAIL S10 "$t0" "precondition missing: installed app (S04)"; return; fi
    l_digest "$l_home" "$l_out/s10-user-pre.tsv"
    l_ev S10 removal_method "fakeroot dpkg --root=<user-owned root> -P fotella"
    l_dpkg "$l_out/S10.log" -P fotella
    rc=$?
    st="$(l_status)"
    l_ev S10 uninstall_exit_code "$rc"
    l_ev S10 dpkg_status_after "$st"
    left="$( [ -d "$l_root/usr" ] && cd "$l_root/usr" && /usr/bin/find . \( -type f -o -type l \) | /usr/bin/head -5)"
    l_ev S10 package_files_remaining "${left:-none}"
    if [ "$rc" -ne 0 ] || [ -e "$l_bin" ] || [ -e "$l_worker" ] || [ -L "$l_root/usr/bin/fotella" ] || [ -n "$left" ]; then
        l_ev S10 binaries_removed false; ok=0; fails="$fails uninstall(rc=$rc,left='$left')"
    else
        l_ev S10 binaries_removed true
    fi
    case "$st" in absent|"not-installed"*|"unknown ok not-installed"*) ;; *) ok=0; fails="$fails status='$st'" ;; esac
    l_digest "$l_home" "$l_out/s10-user-post.tsv"
    l_s10_user_data_check
    if [ "$ok" -eq 1 ]; then
        l_rec PASS S10 "$t0" "dpkg -P exit 0 (user-owned root), package files removed, $n user files byte-identical"
    else
        l_rec FAIL S10 "$t0" "${fails# }"
    fi
}

# ---------------------------------------------------------------------------
# S11 panic-log-clean
# ---------------------------------------------------------------------------
l_s11() {
    local t0 dir a w abort launched
    t0=$(l_now)
    dir="$l_home/.local/state/fotella"
    a="$( [ -f "$dir/fotella-panic.log" ] && l_size "$dir/fotella-panic.log" || echo 0)"
    w="$( [ -f "$dir/fotella-raw-worker-panic.log" ] && l_size "$dir/fotella-raw-worker-panic.log" || echo 0)"
    abort="$([ "$l_abort_seen" -eq 1 ] && echo reproduced || echo did-not-reproduce)"
    l_ev S11 panic_log_dir "$dir"
    l_ev S11 fotella_panic_log_bytes "$a"
    l_ev S11 worker_panic_log_bytes "$w"
    l_ev S11 abort_status "$abort"
    l_log S11 "app runs:"
    /bin/cat "$l_runs_log" >> "$l_out/S11.log"
    # Empty panic logs prove nothing unless the app and worker really ran.
    launched="$(/usr/bin/awk -F'\t' '($1=="S05" || $1=="S06") && $2=="PASS" {print $1}' "$l_out/results.tsv" 2>/dev/null | /usr/bin/tr '\n' ' ')"
    l_ev S11 launch_evidence "${launched:-none (S05 and S06 not PASS)}"
    if [ -z "$launched" ]; then
        l_rec FAIL S11 "$t0" "precondition missing: no successful launch (S05/S06 not PASS); panic logs ${a}B/${w}B prove nothing"
    elif [ "$a" = "0" ] && [ "$w" = "0" ] && [ "$abort" = "did-not-reproduce" ]; then
        l_rec PASS S11 "$t0" "0B panics, 2026-10-23 abort: did-not-reproduce"
    else
        l_rec FAIL S11 "$t0" "app panic log ${a}B, worker panic log ${w}B, abort: $abort"
    fi
}

# ---------------------------------------------------------------------------
# S12 attestation-bundle
# ---------------------------------------------------------------------------
l_s12() {
    local t0 host bundle sha files="" i osk
    t0=$(l_now)
    host="$(/bin/hostname -s)"
    osk="$(. /etc/os-release 2>/dev/null; echo "${PRETTY_NAME:-unknown}") / $(/usr/bin/uname -srm)"
    /usr/bin/python3 -I - "$l_out" "$host" "$osk" "$SMOKE_OS" <<'PY'
import json, os, sys, datetime
out, host, osk, kind = sys.argv[1:5]
def tsv(name):
    p = os.path.join(out, name)
    return [l.rstrip("\n").split("\t") for l in open(p, encoding="utf-8")] if os.path.exists(p) else []
res = {r[0]: {"result": r[1], "detail": r[2]} for r in tsv("results.tsv") if len(r) >= 3}
ev = {}
for r in tsv("evidence.tsv"):
    if len(r) >= 3: ev.setdefault(r[0], {})[r[1]] = r[2]
def group(ids):
    rs = [res.get(i, {}).get("result", "absent") for i in ids]
    n = sum(1 for r in rs if r == "PASS")
    return "%s (%d/%d) %s" % ("PASS" if n == len(ids) else "FAIL", n, len(ids),
                              ", ".join("%s=%s" % (i, r) for i, r in zip(ids, rs)))
now = datetime.datetime.now(datetime.timezone.utc)
s01 = ev.get("S01", {})
doc = {
    "attestation_id": "%s-%s-%s" % (host, kind, now.strftime("%Y%m%d")),
    "artifact_sha256": s01.get("artifact_sha256", ""),
    "host_id": host,
    "os_and_kernel": osk,
    "smoke_utc": now.strftime("%Y-%m-%dT%H:%M:%SZ"),
    "install_scope": ev.get("S04", {}).get("install_scope", ""),
    "s01_to_s04_install": group(["S01", "S02", "S03", "S04"]),
    "s05_to_s08_runtime": group(["S05", "S06", "S07a", "S08"]),
    "s07b_ime_attestation": group(["S07b"]),
    "s09_to_s10_lifecycle": group(["S09", "S10"]),
    "s11_panic_and_abort": group(["S11"]),
    "smoke_log_bundle_sha256": "see the S12 record line; a bundle cannot contain its own digest",
    "account": s01.get("account", ""),
    "session_type": s01.get("session_type", ""),
    "ssh_connection": s01.get("ssh_connection", ""),
    "checks": res,
    "evidence": ev,
}
with open(os.path.join(out, "attestation.json"), "w", encoding="utf-8") as fh:
    json.dump(doc, fh, ensure_ascii=False, indent=2)
PY
    if [ ! -s "$l_out/attestation.json" ]; then
        l_rec FAIL S12 "$t0" "attestation.json not written"; return
    fi
    for i in S01 S02 S03 S04 S05 S06 S07a S07b S08 S09 S10 S11; do
        [ -f "$l_out/$i.log" ] && files="$files $i.log"
    done
    bundle="$(dirname "$l_out")/$SMOKE_OS-$host-smoke-logs.tar.gz"
    # shellcheck disable=SC2086
    if ( cd "$l_out" && /usr/bin/tar -czf "$bundle" $files attestation.json ); then
        sha="$(l_sha "$bundle")"
        echo "smoke_log_bundle_path=$bundle"
        echo "smoke_log_bundle_sha256=$sha"
        l_rec PASS S12 "$t0" "bundle $bundle sha256=$sha"
    else
        l_rec FAIL S12 "$t0" "tar failed for $bundle"
    fi
}

# leg_implemented: the check IDs this leg really runs, one per line, for both
# --os linux-deb and --os linux-appimage. Pure: no side effects, so the
# dispatcher may call it for --list.
leg_implemented() {
    printf '%s\n' S01 S02 S03 S04 S05 S06 S07a S07b S08 S09 S10 S11 S12
}

run_leg() {
    l_repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
    /bin/mkdir -p "$SMOKE_OUT_DIR"
    l_out="$(cd "$SMOKE_OUT_DIR" && pwd -P)"
    l_home="${SMOKE_USER_HOME:-$l_out/user-home}"
    l_root="${SMOKE_INSTALL_ROOT:-$l_out/root}"
    l_runs_log="$l_out/app-runs.txt"
    l_gui_timeout=180
    l_abort_seen=0
    l_stdin=""
    l_tree=""
    l_glibc=""
    l_xvfb_pid=""
    l_display=""
    l_icd=/usr/share/vulkan/icd.d/lvp_icd.json
    l_tmp="$l_out/apptmp"
    l_aimode=""
    l_pin_sha=""; l_pin_size=""; l_pin_src=""; l_pin_got=""
    l_s02_extra_rows=""
    l_val_detail=""
    # A fresh run: earlier results, logs, install and user state are cleared.
    /bin/rm -rf "$l_home" "$l_root" "$l_out/s02-tree" "$l_out/s02-scratch" "$l_tmp"
    /bin/rm -f "$l_out"/S*.log "$l_out"/s0*.* "$l_out"/s1*.* "$l_out"/S02-*.t* "$l_out/results.tsv" \
        "$l_out/evidence.tsv" "$l_out/attestation.json" "$l_runs_log" "$l_out"/*.log
    /bin/mkdir -p "$l_home/Pictures" "$l_tmp"
    : > "$l_runs_log"
    if [ "$SMOKE_OS" = "linux-appimage" ]; then
        # The app runs through the AppImage; the worker for direct S06 runs is
        # the one in the S02 extracted AppDir.
        l_appimage="$l_root/opt/fotella/Fotella-1.0.0-linux-x86_64.AppImage"
        l_bin="$l_appimage"
        l_launch="$l_appimage"
        l_worker="$l_out/s02-scratch/squashfs-root/usr/bin/fotella-raw-worker"
        l_kill_pat="$l_root/opt/fotella/|$l_tmp/|$l_out/s02-scratch/"
    else
        l_appimage=""
        l_bin="$l_root/usr/lib/fotella/fotella"
        l_worker="$l_root/usr/lib/fotella/fotella-raw-worker"
        l_launch="$l_root/usr/bin/fotella"
        l_kill_pat="$l_root/usr/lib/fotella/"
    fi
    trap l_cleanup EXIT
    l_s01
    l_make_pngs "$l_home/Pictures"
    if [ -f "$l_icd" ]; then l_ev S05 vulkan_icd "$l_icd"; else l_ev S05 vulkan_icd "absent: $l_icd"; l_icd=""; fi
    if l_start_xvfb; then l_ev S05 virtual_display "Xvfb $l_display 1600x1000x24"; else l_ev S05 virtual_display "Xvfb failed to start"; fi
    if [ "$SMOKE_OS" = "linux-appimage" ]; then
        l_load_pin
        l_s02_appimage
        l_s03_appimage
        l_s04_appimage
    else
        l_s02
        l_s03
        l_s04
    fi
    l_s05
    l_s06
    l_s07a
    l_s07b
    l_s08
    if [ "$SMOKE_OS" = "linux-appimage" ]; then
        l_s09_appimage
        l_s10_appimage
    else
        l_s09
        l_s10
    fi
    l_s11
    l_cleanup
    l_s12
}
