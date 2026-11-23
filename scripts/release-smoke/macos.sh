#!/usr/bin/env bash
# Phase 7 release smoke: macOS leg (P7-I4). [claude-code 2026-11-07]
#
# Sourced by scripts/release-artifact-smoke.sh. Runs the ordered checklist S01 to
# S12 (Argon layout note section 6.2) against Fotella-1.0.0-macos-arm64.dmg:
# digest precheck, read-only mount and layout diff against
# packaging/expected-contents.toml [macos], ad-hoc signing posture, clean install
# by cp -R into "$SMOKE_INSTALL_ROOT/Applications", headless and windowed launches,
# bundled RAW worker decode, UTF-8 and workflow edit scripts, in-place and failed
# replacement (section 4.2), removal with data retention, panic-log inspection,
# and the attestation bundle (section 7.3).
#
# Isolation: the dmg is mounted read-only with -nobrowse and always detached on
# exit. Nothing is installed under /Applications. Every app and worker run gets
# HOME and XDG_* pointed at "$SMOKE_USER_HOME" (under the out dir) and a hard
# timeout, so no run reads the real user library and no hung window hangs the
# smoke. A check whose precondition does not exist at this head records FAIL and
# names the missing precondition and the increment that owns it; nothing is
# faked to PASS.
#
# This leg never runs standalone; it relies on the dispatcher's record helper,
# the CHECKS array and the SMOKE_* environment variables.

# Guard: refuse to run without the dispatcher's shared helpers.
if [ "${SMOKE_SHARED:-0}" != "1" ]; then
    echo "error: macos.sh must be sourced by scripts/release-artifact-smoke.sh" >&2
    exit 2
fi

# ---------------------------------------------------------------------------
# Leg state. Prefixed m_ so nothing collides with the dispatcher's globals.
# ---------------------------------------------------------------------------
m_repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
m_out=""
m_home=""
m_install=""
m_mnt=""
m_app=""        # installed Fotella.app
m_bin=""        # installed fotella
m_worker=""     # installed fotella-raw-worker
m_src_app=""    # Fotella.app inside the mounted dmg
m_gui_timeout=180
m_abort_seen=0  # set when any app run ends on a signal (the AD-7 abort shape)
m_runs_log=""
m_stdin=""      # stdin file for the next m_run (the worker's AUTHORIZE line)

m_now() { /bin/date +%s; }

# rec RESULT ID START DETAIL: record one check and keep it for attestation.json.
m_rec() {
    local res="$1" id="$2" start="$3" detail="$4" name secs
    name="$(check_name "$id")"
    secs=$(( $(m_now) - start ))
    record "$res" "$id" "$name" "$secs" "$detail"
    printf '%s\t%s\t%s\n' "$id" "$res" "$detail" >> "$m_out/results.tsv"
}

# ev ID KEY VALUE: one evidence field, into the check log and the evidence store.
m_ev() {
    printf '%s=%s\n' "$2" "$3" >> "$m_out/$1.log"
    printf '%s\t%s\t%s\n' "$1" "$2" "$3" >> "$m_out/evidence.tsv"
}

m_log() { # id text...
    local id="$1"; shift
    printf '%s\n' "$*" >> "$m_out/$id.log"
}

m_cleanup() {
    if [ -n "$m_bin" ]; then
        /usr/bin/pkill -9 -f "$m_install/Applications/Fotella.app/Contents/MacOS/fotella" >/dev/null 2>&1
    fi
    if [ -n "$m_mnt" ] && [ -d "$m_mnt" ]; then
        /usr/bin/hdiutil detach "$m_mnt" -force >/dev/null 2>&1
    fi
}

# m_run TIMEOUT LOGFILE CMD...: run with the isolated home and a hard timeout.
# stdout and stderr go to LOGFILE. Returns the command's exit status (142 on
# timeout). Records a signal exit (other than the timeout alarm) as an abort.
m_run() {
    local t="$1" log="$2" rc; shift 2
    # The subshell keeps bash's "Alarm clock" job notice out of the record.
    ( /usr/bin/env -u FOTELLA_RAW_WORKER -u FOTELLA_PANIC_LOG -u FOTELLA_RAW_WORKER_PROBES \
        HOME="$m_home" \
        XDG_CACHE_HOME="$m_home/Library/Caches" \
        XDG_CONFIG_HOME="$m_home/.config" \
        XDG_STATE_HOME="$m_home/.local/state" \
        XDG_DATA_HOME="$m_home/.local/share" \
        CFFIXED_USER_HOME="$m_home" \
        /usr/bin/perl -e 'alarm shift; exec @ARGV or die "exec: $!"' "$t" "$@" < "${m_stdin:-/dev/null}" > "$log" 2>&1
      exit $? ) 2>/dev/null
    rc=$?
    # A relayed --log-file child can outlive its parent on a timeout.
    if [ "$rc" -eq 142 ]; then
        /usr/bin/pkill -9 -f "$m_install/Applications/Fotella.app/Contents/MacOS/fotella" >/dev/null 2>&1
    elif [ "$rc" -gt 128 ]; then
        m_abort_seen=1
    fi
    printf '%s rc=%s %s\n' "$(/bin/date -u +%H:%M:%SZ)" "$rc" "$*" >> "$m_runs_log"
    return "$rc"
}

# Digest of every file under a tree. Paths are lower-cased (APFS is case
# insensitive, section 4.1 note) and sorted, so two digests compare by diff.
m_digest() { # dir outfile
    ( cd "$1" && /usr/bin/find . -type f -print0 | /usr/bin/xargs -0 /usr/bin/shasum -a 256 ) \
        | /usr/bin/awk '{h=$1; $1=""; sub(/^ /,""); print tolower($0) "\t" h}' \
        | LC_ALL=C /usr/bin/sort > "$2"
}

m_sha() { /usr/bin/shasum -a 256 "$1" | /usr/bin/cut -d' ' -f1; }

# Small stdlib-only PNGs, so the windowed runs have photos to show.
m_make_pngs() { # dir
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

# ---------------------------------------------------------------------------
# S01 clean-host-and-digest-precheck
# ---------------------------------------------------------------------------
m_s01() {
    local t0 ok=1 got bytes man_sha cr2 cr2_sha cr2_bytes detail ssh
    t0=$(m_now)
    m_ev S01 sanitised_path "$PATH"
    if command -v cargo rustc rustup >/dev/null 2>&1; then
        ok=0; m_log S01 "dev tool on PATH"
    fi
    m_ev S01 dev_tools_on_path "$([ "$ok" -eq 1 ] && echo none || echo present)"
    ssh="${SSH_CONNECTION:-none}"
    m_ev S01 account "$(/usr/bin/whoami)"
    m_ev S01 session_type "$(/bin/launchctl managername 2>&1)"
    m_ev S01 ssh_connection "$ssh"
    m_ev S01 smoke_user_home "$m_home"
    if [ ! -f "$SMOKE_ARTIFACT" ]; then
        m_rec FAIL S01 "$t0" "artifact not found: $SMOKE_ARTIFACT"
        return
    fi
    got="$(m_sha "$SMOKE_ARTIFACT")"
    bytes="$(/usr/bin/stat -f %z "$SMOKE_ARTIFACT")"
    m_ev S01 artifact_sha256 "$got"
    m_ev S01 artifact_bytes "$bytes"
    m_ev S01 expected_sha256 "$SMOKE_EXPECTED_SHA256"
    if [ "$got" != "$SMOKE_EXPECTED_SHA256" ]; then
        ok=0; detail="artifact sha256 $got != expected $SMOKE_EXPECTED_SHA256"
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
' "$m_repo/ci/raw-corpus/manifest.json" 2>/dev/null)"
    if [ -f "$cr2" ] && [ -n "$man_sha" ]; then
        cr2_sha="$(m_sha "$cr2")"
        cr2_bytes="$(/usr/bin/stat -f %z "$cr2")"
        m_log S01 "corpus cr2 sha256=$cr2_sha bytes=$cr2_bytes manifest=$man_sha"
        if [ "$cr2_sha $cr2_bytes" = "$man_sha" ] && [ "$cr2_bytes" = "7489116" ]; then
            m_ev S01 corpus_fixture_verified true
        else
            m_ev S01 corpus_fixture_verified false
            ok=0; detail="${detail:+$detail; }corpus fixture mismatch"
        fi
    else
        m_ev S01 corpus_fixture_verified false
        ok=0; detail="${detail:+$detail; }corpus fixture or manifest entry missing"
    fi
    if [ "$ok" -eq 1 ]; then
        m_rec PASS S01 "$t0" "sha256 match, $bytes bytes, corpus fixture verified"
    else
        m_rec FAIL S01 "$t0" "${detail:-dev tool on PATH}"
    fi
}

# ---------------------------------------------------------------------------
# S02 artifact-layout-and-notices
# ---------------------------------------------------------------------------
m_s02() {
    local t0 ok=1 fails="" path kind target vol f lib minos extras expected
    t0=$(m_now)
    m_mnt="$m_out/mnt"
    /bin/mkdir -p "$m_mnt"
    if ! /usr/bin/hdiutil attach -readonly -nobrowse -noautoopen -mountpoint "$m_mnt" \
            "$SMOKE_ARTIFACT" >> "$m_out/S02.log" 2>&1; then
        m_mnt=""
        m_rec FAIL S02 "$t0" "hdiutil attach -readonly failed"
        return
    fi
    m_src_app="$m_mnt/Fotella.app"
    vol="$(/usr/sbin/diskutil info "$m_mnt" 2>/dev/null | /usr/bin/awk -F': *' '/Volume Name/{print $2; exit}')"
    m_ev S02 volume_name "$vol"
    expected="$(/usr/bin/awk -F'"' '/^\[macos\]/{s=1;next} /^\[[a-z]/&&!/^\[\[macos/{s=0} s&&/^volume_name/{print $2}' \
        "$m_repo/packaging/expected-contents.toml")"
    if [ -z "$expected" ] || [ "$vol" != "$expected" ]; then ok=0; fails="$fails volume=$vol(expected='$expected')"; fi
    # The build variant comes from the caller (--variant, SMOKE_VARIANT), never
    # from the artifact under test. Rows with no variant apply to both builds.
    case "$SMOKE_VARIANT" in
        unsigned|signed) ;;
        *) m_rec FAIL S02 "$t0" "unknown variant '$SMOKE_VARIANT' (expected unsigned or signed)"; return ;;
    esac
    m_ev S02 variant "$SMOKE_VARIANT"
    # Cross-check the stated variant against the app's signature: a signed run
    # needs a Developer ID authority, an unsigned run an ad-hoc signature.
    f="$(/usr/bin/codesign -dv --verbose=4 "$m_src_app" 2>&1)"
    if printf '%s\n' "$f" | /usr/bin/grep -q '^Authority=Developer ID Application:'; then
        m_ev S02 signature "developer-id"
        [ "$SMOKE_VARIANT" = signed ] || { ok=0; fails="$fails variant-mismatch:developer-id-signed"; }
    elif printf '%s\n' "$f" | /usr/bin/grep -q '^Signature=adhoc$'; then
        m_ev S02 signature "adhoc"
        [ "$SMOKE_VARIANT" = unsigned ] || { ok=0; fails="$fails variant-mismatch:adhoc-signed"; }
    else
        m_ev S02 signature "unknown"
        ok=0; fails="$fails signature-unreadable"
    fi
    # Each [[macos.entries]] row for this variant: path<TAB>kind<TAB>target.
    /usr/bin/awk -F'"' -v want="$SMOKE_VARIANT" '
        function emit() {if (p!="" && (v=="" || v==want)) print p "\t" k "\t" t}
        /^\[\[macos\.entries\]\]/ {if (s) emit(); p=""; k=""; t=""; v=""; s=1; next}
        /^\[/ {if (s) emit(); p=""; v=""; s=0; next}
        s && /^path/ {p=$2} s && /^kind/ {k=$2} s && /^target/ {t=$2} s && /^variant/ {v=$2}
        END {if (s) emit()}
    ' "$m_repo/packaging/expected-contents.toml" > "$m_out/S02-expected.tsv"
    : > "$m_out/S02-manifest.txt"
    while IFS="$(printf '\t')" read -r path kind target; do
        [ -n "$path" ] || continue
        f="$m_mnt/$path"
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
        printf '%s\t%s\n' "$kind" "$path" >> "$m_out/S02-manifest.txt"
    done < "$m_out/S02-expected.tsv"
    m_ev S02 expected_entries "$(/usr/bin/wc -l < "$m_out/S02-expected.tsv" | /usr/bin/tr -d ' ')"
    # Diff the tree: anything not in the manifest, apart from the signature seal
    # and the bundle's PkgInfo, is an unexpected file. A signed build also carries
    # Contents/CodeResources: `xcrun stapler staple` writes the notarization ticket
    # there (file magic "s8ch"). It appears only after stapling and cannot be
    # removed without unstapling the app, so it is allowed for the signed variant only.
    ( cd "$m_mnt" && /usr/bin/find . \( -type f -o -type l \) | /usr/bin/sed 's|^\./||' | LC_ALL=C /usr/bin/sort ) \
        > "$m_out/S02-tree.txt"
    allowed='^Fotella\.app/Contents/(_CodeSignature/CodeResources|PkgInfo)$|^\.(fseventsd|Trashes|DS_Store)'
    if [ "$SMOKE_VARIANT" = signed ]; then
        allowed="$allowed|^Fotella\\.app/Contents/CodeResources\$"
    fi
    extras="$( /usr/bin/cut -f1 "$m_out/S02-expected.tsv" | LC_ALL=C /usr/bin/sort \
        | LC_ALL=C /usr/bin/comm -13 - "$m_out/S02-tree.txt" \
        | /usr/bin/grep -v -E "$allowed" )"
    m_log S02 "bundled_files_manifest:"
    /bin/cat "$m_out/S02-tree.txt" >> "$m_out/S02.log"
    if [ -n "$extras" ]; then
        ok=0; fails="$fails unexpected:$(printf '%s' "$extras" | /usr/bin/tr '\n' ',')"
    fi
    m_ev S02 bundled_files_count "$(/usr/bin/wc -l < "$m_out/S02-tree.txt" | /usr/bin/tr -d ' ')"
    f="$(/usr/bin/find "$m_mnt" \( -iname '*.onnx' -o -iname '*.pt' -o -iname '*.safetensors' -o -iname '*.bin' \) | /usr/bin/head -5)"
    m_ev S02 model_weight_files "${f:-none}"
    [ -z "$f" ] || { ok=0; fails="$fails model-weights"; }
    f="$(/usr/bin/find "$m_mnt" -iname '*wine*' | /usr/bin/head -5)"
    m_ev S02 wine_files "${f:-none}"
    [ -z "$f" ] || { ok=0; fails="$fails wine-files"; }
    # Dynamic libraries: only system paths may be linked.
    : > "$m_out/S02-dylibs.txt"
    minos=""
    for f in "$m_src_app/Contents/MacOS/fotella" "$m_src_app/Contents/MacOS/fotella-raw-worker"; do
        [ -f "$f" ] || continue
        /usr/bin/otool -L "$f" >> "$m_out/S02-dylibs.txt" 2>&1
        # otool errors are discarded below: an empty listing must not read as "only system dylibs".
        [ -n "$(/usr/bin/otool -L "$f" 2>/dev/null | /usr/bin/tail -n +2)" ] || { ok=0; fails="$fails otool-empty:$(basename "$f")"; }
        lib="$(/usr/bin/otool -L "$f" 2>/dev/null | /usr/bin/tail -n +2 | /usr/bin/awk '{print $1}' \
            | /usr/bin/grep -v -E '^(/usr/lib/|/System/Library/)')"
        [ -z "$lib" ] || { ok=0; fails="$fails non-system-dylib:$(printf '%s' "$lib" | /usr/bin/tr '\n' ',')"; }
        minos="$minos$(basename "$f"):$(/usr/bin/otool -l "$f" 2>/dev/null | /usr/bin/awk '/LC_BUILD_VERSION/{b=1} b&&/minos/{print $2; exit}') "
    done
    m_log S02 "dynamic_libs_log:"
    /bin/cat "$m_out/S02-dylibs.txt" >> "$m_out/S02.log"
    m_ev S02 max_glibc_or_minos "${minos% }"
    if [ "$ok" -eq 1 ]; then
        m_rec PASS S02 "$t0" "volume '$vol', all manifest entries present, no extras, system dylibs only, minos ${minos% }"
    else
        m_rec FAIL S02 "$t0" "layout:${fails}"
    fi
}

# ---------------------------------------------------------------------------
# S03 unsigned-posture-record (variant-aware: adhoc for unsigned, Developer ID + runtime + stapled for signed)
# ---------------------------------------------------------------------------
m_s03() {
    local t0 ok=1 fails="" dv flags rc sv posture
    t0=$(m_now)
    if [ -z "$m_src_app" ] || [ ! -d "$m_src_app" ]; then
        m_rec FAIL S03 "$t0" "precondition missing: mounted Fotella.app (S02)"; return
    fi
    case "$SMOKE_VARIANT" in
        unsigned|signed) ;;
        *) m_rec FAIL S03 "$t0" "unknown variant '$SMOKE_VARIANT' (expected unsigned or signed)"; return ;;
    esac
    m_ev S03 variant "$SMOKE_VARIANT"
    dv="$(/usr/bin/codesign -dv --verbose=4 "$m_src_app" 2>&1)"
    m_log S03 "signature_probe_output (codesign -dv --verbose=4):"
    m_log S03 "$dv"
    flags="$(printf '%s\n' "$dv" | /usr/bin/awk '/^CodeDirectory/{for(i=1;i<=NF;i++) if($i ~ /^flags=/) print $i}')"
    m_ev S03 codedirectory_flags "$flags"
    if [ "$SMOKE_VARIANT" = signed ]; then
        # Signed: Developer ID Application authority, a team identifier, the
        # hardened runtime flag, and a valid stapled notarization ticket.
        printf '%s\n' "$dv" | /usr/bin/grep -q '^Authority=Developer ID Application:' || { ok=0; fails="$fails no-developer-id-authority"; }
        printf '%s\n' "$dv" | /usr/bin/grep -q '^Signature=adhoc$' && { ok=0; fails="$fails signature-adhoc"; }
        printf '%s\n' "$dv" | /usr/bin/grep -q '^TeamIdentifier=.\{1,\}$' || { ok=0; fails="$fails no-team-identifier"; }
        printf '%s\n' "$dv" | /usr/bin/grep -q '^TeamIdentifier=not set$' && { ok=0; fails="$fails team-identifier-not-set"; }
        case "$flags" in *runtime*) ;; *) ok=0; fails="$fails runtime-flag-missing" ;; esac
        m_log S03 "xcrun stapler validate:"
        /usr/bin/xcrun stapler validate "$m_src_app" >> "$m_out/S03.log" 2>&1
        rc=$?
        m_ev S03 stapler_validate_exit "$rc"
        [ "$rc" -eq 0 ] || { ok=0; fails="$fails stapled-ticket-invalid"; }
    else
        printf '%s\n' "$dv" | /usr/bin/grep -q '^Signature=adhoc$' || { ok=0; fails="$fails signature-not-adhoc"; }
        printf '%s\n' "$dv" | /usr/bin/grep -q '^TeamIdentifier=not set$' || { ok=0; fails="$fails team-identifier-set"; }
        printf '%s\n' "$dv" | /usr/bin/grep -q '^Authority=Developer ID Application:' && { ok=0; fails="$fails developer-id-authority"; }
        case "$flags" in *runtime*) ok=0; fails="$fails runtime-flag-set" ;; esac
    fi
    m_log S03 "spctl --assess --type execute -vv:"
    /usr/sbin/spctl --assess --type execute -vv "$m_src_app" >> "$m_out/S03.log" 2>&1
    rc=$?
    m_ev S03 spctl_exit "$rc"
    if [ "$SMOKE_VARIANT" = signed ] && [ "$rc" -ne 0 ]; then ok=0; fails="$fails spctl-rejected"; fi
    m_log S03 "codesign --verify --strict --verbose=2 (dmg copy):"
    /usr/bin/codesign --verify --strict --verbose=2 "$m_src_app" >> "$m_out/S03.log" 2>&1
    rc=$?
    m_ev S03 codesign_verify_dmg_exit "$rc"
    [ "$rc" -eq 0 ] || { ok=0; fails="$fails verify-failed"; }
    if [ "$SMOKE_VARIANT" = signed ]; then posture=developer-id-notarised; else posture=adhoc-unnotarised; fi
    m_ev S03 signing_posture "$([ "$ok" -eq 1 ] && echo "$posture" || echo unexpected)"
    if [ "$ok" -eq 1 ]; then
        if [ "$SMOKE_VARIANT" = signed ]; then
            m_rec PASS S03 "$t0" "Authority=Developer ID Application, TeamIdentifier set, $flags, stapled ticket valid, verify ok, spctl accepted"
        else
            m_rec PASS S03 "$t0" "Signature=adhoc, TeamIdentifier=not set, $flags, verify ok, spctl recorded"
        fi
    else
        m_rec FAIL S03 "$t0" "posture($SMOKE_VARIANT):${fails}"
    fi
}

# ---------------------------------------------------------------------------
# S04 clean-install
# ---------------------------------------------------------------------------
m_s04() {
    local t0 rc
    t0=$(m_now)
    if [ -z "$m_src_app" ] || [ ! -d "$m_src_app" ]; then
        m_rec FAIL S04 "$t0" "precondition missing: mounted Fotella.app (S02)"; return
    fi
    /bin/mkdir -p "$m_install/Applications"
    /bin/cp -R "$m_src_app" "$m_install/Applications/" >> "$m_out/S04.log" 2>&1
    rc=$?
    m_ev S04 install_exit_code "$rc"
    m_ev S04 installed_bin_path "$m_bin"
    m_ev S04 installed_worker_path "$m_worker"
    /usr/bin/codesign --verify --strict --verbose=2 "$m_app" >> "$m_out/S04.log" 2>&1
    local vrc=$?
    m_ev S04 codesign_verify_installed_exit "$vrc"
    if [ "$rc" -eq 0 ] && [ -x "$m_bin" ] && [ -x "$m_worker" ] && [ "$vrc" -eq 0 ]; then
        m_rec PASS S04 "$t0" "cp -R into $m_install/Applications, bin+worker executable, codesign --verify --strict ok"
    else
        m_rec FAIL S04 "$t0" "install rc=$rc verify rc=$vrc bin=$([ -x "$m_bin" ] && echo ok || echo missing) worker=$([ -x "$m_worker" ] && echo ok || echo missing)"
    fi
}

# ---------------------------------------------------------------------------
# S05 zero-arg-and-capability-launch
# ---------------------------------------------------------------------------
m_s05() {
    local t0 ok=1 fails="" ver rc caps np line
    t0=$(m_now)
    if [ ! -x "$m_bin" ]; then m_rec FAIL S05 "$t0" "precondition missing: installed app (S04)"; return; fi
    m_run 30 "$m_out/s05-version.out" "$m_bin" --version
    rc=$?
    ver="$(/bin/cat "$m_out/s05-version.out")"
    m_ev S05 version_stdout "$ver"
    [ "$rc" -eq 0 ] && [ "$ver" = "fotella 1.0.2" ] || { ok=0; fails="$fails version(rc=$rc,'$ver')"; }
    m_run 120 "$m_out/s05-caps.out" "$m_bin" --print-capabilities --log-file "$m_out/caps.log"
    rc=$?
    line="$(/usr/bin/grep '^RAW worker: ' "$m_out/caps.log" 2>/dev/null | /usr/bin/head -1)"
    m_ev S05 resolved_worker_path "${line#RAW worker: }"
    caps="$(/usr/bin/grep -c '^capability=' "$m_out/caps.log" 2>/dev/null)"
    np="$(/usr/bin/grep -c 'not_probed' "$m_out/caps.log" 2>/dev/null)"
    m_ev S05 capability_lines_count "${caps:-0}"
    m_ev S05 not_probed_count "${np:-0}"
    [ "$rc" -eq 0 ] || { ok=0; fails="$fails caps-rc=$rc"; }
    [ "$line" = "RAW worker: $m_worker" ] || { ok=0; fails="$fails worker-path"; }
    [ "${caps:-0}" = "10" ] || { ok=0; fails="$fails caps=${caps:-0}"; }
    [ "${np:-0}" = "0" ] || { ok=0; fails="$fails not_probed=$np"; }
    /usr/bin/grep -q 'RAW support unavailable' "$m_out/caps.log" 2>/dev/null && { ok=0; fails="$fails raw-unavailable"; }
    # Windowed zero-argument launch on the populated Pictures folder.
    m_run "$m_gui_timeout" "$m_out/s05-smoke.out" "$m_bin" --smoke --log-file "$m_out/smoke.log"
    rc=$?
    m_ev S05 smoke_exit "$rc"
    m_log S05 "$(/usr/bin/grep -E '^(launch:|SMOKE )' "$m_out/smoke.log" 2>/dev/null)"
    line="$(/usr/bin/grep '^SMOKE all_thumbs ' "$m_out/smoke.log" 2>/dev/null | /usr/bin/tail -1)"
    if [ "$rc" -eq 0 ] && /usr/bin/grep -q '^SMOKE first_screen ' "$m_out/smoke.log" \
            && [ -n "$line" ] && printf '%s' "$line" | /usr/bin/grep -q ' failed=0 ' \
            && /usr/bin/grep -q "^launch: no persisted library roots, opening $m_home/Pictures\$" "$m_out/smoke.log"; then
        m_ev S05 smoke_all_thumbs_ok true
    else
        m_ev S05 smoke_all_thumbs_ok false
        ok=0; fails="$fails smoke(rc=$rc,'$line')"
    fi
    if [ "$ok" -eq 1 ]; then
        m_rec PASS S05 "$t0" "$ver; 10 caps, 0 not_probed, sibling worker; zero-arg smoke: $line"
    else
        m_rec FAIL S05 "$t0" "${fails# }"
    fi
}

# ---------------------------------------------------------------------------
# S06 bundled-raw-worker-decode (plus the non-gating R4 hardened-runtime probe)
# ---------------------------------------------------------------------------
m_s06() {
    local t0 ok=1 fails="" rc line rss cr2 probe prc prss
    t0=$(m_now)
    if [ ! -x "$m_bin" ]; then m_rec FAIL S06 "$t0" "precondition missing: installed app (S04)"; return; fi
    cr2="$SMOKE_RAW_CORPUS/cc0/eos20d-raw.cr2"
    /bin/mkdir -p "$m_home/Pictures/raw"
    /bin/cp "$cr2" "$m_home/Pictures/raw/" 2>> "$m_out/S06.log" || { m_rec FAIL S06 "$t0" "cannot copy $cr2"; return; }
    m_run "$m_gui_timeout" "$m_out/s06-smoke.out" "$m_bin" "$m_home/Pictures/raw" --smoke --log-file "$m_out/raw-smoke.log"
    rc=$?
    line="$(/usr/bin/grep '^SMOKE all_thumbs ' "$m_out/raw-smoke.log" 2>/dev/null | /usr/bin/tail -1)"
    m_log S06 "$(/usr/bin/grep -E '^(RAW worker|launch:|library:|SMOKE |warning)' "$m_out/raw-smoke.log" 2>/dev/null)"
    m_ev S06 smoke_exit "$rc"
    if [ "$rc" -eq 0 ] && [ -n "$line" ] && printf '%s' "$line" | /usr/bin/grep -q ' failed=0 ' \
            && ! /usr/bin/grep -q 'RAW support unavailable' "$m_out/raw-smoke.log"; then
        m_ev S06 raw_decode_status "ok ($line)"
    else
        m_ev S06 raw_decode_status "failed (rc=$rc, $line)"
        ok=0; fails="$fails smoke(rc=$rc,'$line')"
    fi
    # decode-managed prints its probe record, then waits for AUTHORIZE on stdin.
    printf 'AUTHORIZE\n' > "$m_out/s06-authorize.txt"
    m_stdin="$m_out/s06-authorize.txt"
    m_run 120 "$m_out/s06-worker.out" /usr/bin/env FOTELLA_RAW_WORKER_REPORT_RSS=1 \
        "$m_worker" decode-managed "$m_home/Pictures/raw/eos20d-raw.cr2" "$m_out/s06-frame.bin" 400000000
    rc=$?
    m_ev S06 worker_probe_record "$(/usr/bin/head -1 "$m_out/s06-worker.out")"
    m_ev S06 worker_frame_bytes "$( [ -f "$m_out/s06-frame.bin" ] && /usr/bin/stat -f %z "$m_out/s06-frame.bin" || echo 0)"
    [ -s "$m_out/s06-frame.bin" ] || rc="${rc}+no-frame"
    /bin/rm -f "$m_out/s06-frame.bin"
    rss="$(/usr/bin/sed -n 's/^FOTELLA_PEAK_RSS_BYTES=//p' "$m_out/s06-worker.out" | /usr/bin/tail -1)"
    m_ev S06 worker_exit "$rc"
    m_ev S06 worker_peak_rss_bytes "${rss:-absent}"
    [ "$rc" = "0" ] && [ -n "$rss" ] || { ok=0; fails="$fails worker(rc=$rc,rss=${rss:-absent})"; }
    # R4 probe (not a gate): re-sign a copy with --options runtime and decode.
    probe="$m_out/r4-probe/Fotella.app"
    /bin/rm -rf "$m_out/r4-probe"; /bin/mkdir -p "$m_out/r4-probe"
    /bin/cp -R "$m_app" "$m_out/r4-probe/"
    {
        /usr/bin/codesign --force --options runtime --sign - "$probe/Contents/MacOS/fotella-raw-worker"
        /usr/bin/codesign --force --options runtime --sign - "$probe/Contents/MacOS/fotella"
        /usr/bin/codesign --force --options runtime --sign - "$probe"
    } >> "$m_out/S06.log" 2>&1
    m_run 120 "$m_out/s06-r4.out" /usr/bin/env FOTELLA_RAW_WORKER_REPORT_RSS=1 \
        "$probe/Contents/MacOS/fotella-raw-worker" decode-managed "$m_home/Pictures/raw/eos20d-raw.cr2" \
        "$m_out/s06-r4-frame.bin" 400000000
    prc=$?
    m_stdin=""
    prss="$(/usr/bin/sed -n 's/^FOTELLA_PEAK_RSS_BYTES=//p' "$m_out/s06-r4.out" | /usr/bin/tail -1)"
    /bin/rm -rf "$m_out/r4-probe" "$m_out/s06-r4-frame.bin"
    m_ev S06 r4_hardened_runtime_probe "worker decode-managed exit=$prc rss=${prss:-absent} (not a gate)"
    if [ "$ok" -eq 1 ]; then
        m_rec PASS S06 "$t0" "RAW smoke failed=0, worker decode-managed ok, peak RSS $rss B; R4 probe exit=$prc"
    else
        m_rec FAIL S06 "$t0" "${fails# }"
    fi
}

# ---------------------------------------------------------------------------
# S07a utf8-persistence-script
# ---------------------------------------------------------------------------
m_s07a() {
    local t0 rc fails="" s missing="" usage probe i idx script chk crc shown
    local s1='東京カメラ' s2='照片管理' s3='Café Münchën'
    t0=$(m_now)
    if [ ! -x "$m_bin" ]; then m_rec FAIL S07a "$t0" "precondition missing: installed app (S04)"; return; fi
    m_run "$m_gui_timeout" "$m_out/s07a.out" "$m_bin" "$m_home/Pictures" \
        --edit-script "search=$s1,search=$s2,search=$s3,search=" --log-file "$m_out/s07a.log"
    rc=$?
    m_log S07a "$(/usr/bin/grep -E '^EDIT ' "$m_out/s07a.log" 2>/dev/null)"
    for s in "$s1" "$s2" "$s3"; do
        /usr/bin/grep -qF "EDIT search query=\"$s\"" "$m_out/s07a.log" 2>/dev/null || fails="$fails search-echo:$s"
    done
    /usr/bin/grep -q '^EDIT done$' "$m_out/s07a.log" 2>/dev/null || fails="$fails no-EDIT-done(rc=$rc)"
    m_ev S07a search_utf8_echo "$([ -z "$fails" ] && echo exact || echo "mismatch:$fails")"
    # The verbs the persistence run needs, probed from the usage text.
    m_run 30 "$m_out/s07a-usage.out" "$m_bin" --help
    usage="$(/bin/cat "$m_out/s07a-usage.out")"
    for s in caption= keywords= album-title= album-description= text=; do
        case "$usage" in *"$s"*) ;; *) missing="$missing ${s%=}" ;; esac
    done
    if [ -n "$missing" ]; then
        m_ev S07a utf8_persistence_digest "not computed"
        m_ev S07a text_op_rendered false
        m_rec FAIL S07a "$t0" "precondition missing: edit-script verbs${missing} (P7-I7b); search UTF-8 echo ${fails:+NOT }exact"
        return
    fi
    # Session 1: write caption, keywords, an album (title and description) and a
    # text op through the real stores. Index 0 can be the RAW, which refuses a
    # text op, so map the indices with a probe run and use the last PNG (S08
    # edits the first one).
    probe="library"
    i=0
    while [ "$i" -lt 8 ]; do probe="$probe,open=$i,show,back"; i=$((i + 1)); done
    m_run "$m_gui_timeout" "$m_out/s07a-0.out" "$m_bin" --edit-script "$probe" --log-file "$m_out/s07a-0.log"
    idx="$(/usr/bin/grep '^EDIT show ' "$m_out/s07a-0.log" 2>/dev/null \
        | /usr/bin/awk '{for(f=1;f<=NF;f++) if($f ~ /^photo=/) {n++; if($f ~ /\.png$/) last=n-1}} END{if(last!="") print last}')"
    if [ -z "$idx" ]; then
        m_ev S07a utf8_persistence_digest "not computed"
        m_rec FAIL S07a "$t0" "no PNG found in the library index map (probe run)"; return
    fi
    m_ev S07a edited_index "$idx"
    script="open=$idx,caption=$s1,keywords=$s2;$s3,album-title=$s3,album-description=$s2,text=$s1,show"
    m_ev S07a script_session1 "$script"
    m_run "$m_gui_timeout" "$m_out/s07a-1.out" "$m_bin" "$m_home/Pictures" --edit-script "$script" --log-file "$m_out/s07a-1.log"
    rc=$?
    m_log S07a "session1 rc=$rc"
    m_log S07a "$(/usr/bin/grep -E '^EDIT (caption|keywords|album|text|show|error|done)' "$m_out/s07a-1.log" 2>/dev/null | /usr/bin/cut -c1-300)"
    [ "$rc" -eq 0 ] && /usr/bin/grep -q '^EDIT done$' "$m_out/s07a-1.log" || fails="$fails session1(rc=$rc)"
    /usr/bin/grep -qF "EDIT caption saved=true photo=" "$m_out/s07a-1.log" || fails="$fails caption-not-saved"
    /usr/bin/grep -qF "EDIT keywords saved=true photo=" "$m_out/s07a-1.log" || fails="$fails keywords-not-saved"
    /usr/bin/grep -qF "EDIT album-title created=true title=\"$s3\"" "$m_out/s07a-1.log" || fails="$fails album-not-created"
    /usr/bin/grep -qF "EDIT album-description saved=true" "$m_out/s07a-1.log" || fails="$fails album-description-not-saved"
    # The stored files, read back as UTF-8 and compared by digest.
    chk="$(/usr/bin/python3 -I "$m_repo/scripts/release-smoke/s07a-check.py" "$m_home" 2>&1)"
    crc=$?
    m_log S07a "$chk"
    m_ev S07a utf8_persistence_digest "$(printf '%s\n' "$chk" | /usr/bin/sed -n 's/^readback_digest=//p')"
    m_ev S07a utf8_persistence_expected "$(printf '%s\n' "$chk" | /usr/bin/sed -n 's/^expected_digest=//p')"
    [ "$crc" -eq 0 ] || fails="$fails on-disk($(printf '%s\n' "$chk" | /usr/bin/sed -n 's/^RESULT FAIL //p'))"
    # Relaunch: the index finds the photo by the stored caption and keyword, and
    # the edit stack reloads the text op.
    m_run "$m_gui_timeout" "$m_out/s07a-2.out" "$m_bin" --edit-script "search=$s1,search=$s2,search=,open=$idx,show" --log-file "$m_out/s07a-2.log"
    rc=$?
    m_log S07a "$(/usr/bin/grep -E '^EDIT (search|show|error|done)' "$m_out/s07a-2.log" 2>/dev/null | /usr/bin/cut -c1-300)"
    for s in "$s1" "$s2"; do
        shown="$(/usr/bin/sed -n "s/^EDIT search query=\"$s\" shown=\([0-9]*\)\$/\1/p" "$m_out/s07a-2.log" | /usr/bin/head -1)"
        case "${shown:-0}" in 0) fails="$fails relaunch-search-empty:$s" ;; esac
    done
    /usr/bin/grep '^EDIT show ' "$m_out/s07a-2.log" | /usr/bin/grep -qF "text: \"$s1\"" \
        || fails="$fails relaunch-text-op-missing"
    /usr/bin/grep -q '^EDIT done$' "$m_out/s07a-2.log" || fails="$fails relaunch-no-EDIT-done(rc=$rc)"
    m_ev S07a text_op_rendered "$(/usr/bin/grep '^EDIT show ' "$m_out/s07a-2.log" | /usr/bin/grep -qF "text: \"$s1\"" && echo true || echo false) (text op reloaded from the edit store after relaunch; pixels not compared)"
    if [ -z "$fails" ]; then
        m_rec PASS S07a "$t0" "caption, keywords, album title and description, text op stored as UTF-8 and read back (digest match); relaunch search and text op ok; search echo exact"
    else
        m_rec FAIL S07a "$t0" "${fails# }"
    fi
}

# ---------------------------------------------------------------------------
# S07b live-ime-and-keyboard-attestation
# ---------------------------------------------------------------------------
# With no operator attestation file, the automated input-method check runs
# (owner ruling D24, Josh 2026-11-08: "Accept automated for now."). The
# edit-script verbs write accented Latin, CJK and a surrogate-pair emoji through
# caption, keywords and album title; the app is relaunched; the stored files are
# read back as UTF-8 and compared byte for byte. No live IME is involved.
m_s07b_auto() {
    local t0="$1" rc fails="" text probe i idx script chk crc shown
    text='Café Münchën 東京カメラ 😀'
    m_ev S07b method "automated; edit-script verbs caption=, keywords=, album-title=; relaunch and compare; no live IME attestation"
    m_ev S07b typed_text "$text"
    if [ ! -x "$m_bin" ]; then m_rec FAIL S07b "$t0" "precondition missing: installed app (S04)"; return; fi
    # Map the library indices with a probe run and use the last PNG, as S07a does.
    probe="library"
    i=0
    while [ "$i" -lt 8 ]; do probe="$probe,open=$i,show,back"; i=$((i + 1)); done
    m_run "$m_gui_timeout" "$m_out/s07b-0.out" "$m_bin" --edit-script "$probe" --log-file "$m_out/s07b-0.log"
    idx="$(/usr/bin/grep '^EDIT show ' "$m_out/s07b-0.log" 2>/dev/null \
        | /usr/bin/awk '{for(f=1;f<=NF;f++) if($f ~ /^photo=/) {n++; if($f ~ /\.png$/) last=n-1}} END{if(last!="") print last}')"
    if [ -z "$idx" ]; then
        m_rec FAIL S07b "$t0" "automated check (no live IME attestation): no PNG found in the library index map (probe run)"; return
    fi
    m_ev S07b edited_index "$idx"
    # Session 1: write the text through the real stores.
    script="open=$idx,caption=$text,keywords=$text,album-title=$text,show"
    m_ev S07b script_session1 "$script"
    m_run "$m_gui_timeout" "$m_out/s07b-1.out" "$m_bin" "$m_home/Pictures" --edit-script "$script" --log-file "$m_out/s07b-1.log"
    rc=$?
    m_log S07b "session1 rc=$rc"
    m_log S07b "$(/usr/bin/grep -E '^EDIT (caption|keywords|album|show|error|done)' "$m_out/s07b-1.log" 2>/dev/null | /usr/bin/cut -c1-300)"
    [ "$rc" -eq 0 ] && /usr/bin/grep -q '^EDIT done$' "$m_out/s07b-1.log" || fails="$fails session1(rc=$rc)"
    /usr/bin/grep -qF "EDIT caption saved=true photo=" "$m_out/s07b-1.log" || fails="$fails caption-not-saved"
    /usr/bin/grep -qF "EDIT keywords saved=true photo=" "$m_out/s07b-1.log" || fails="$fails keywords-not-saved"
    /usr/bin/grep -qF "EDIT album-title created=true title=\"$text\"" "$m_out/s07b-1.log" || fails="$fails album-not-created"
    # Relaunch: the index finds the photo by the stored caption.
    m_run "$m_gui_timeout" "$m_out/s07b-2.out" "$m_bin" --edit-script "search=$text,search=,open=$idx,show" --log-file "$m_out/s07b-2.log"
    rc=$?
    m_log S07b "$(/usr/bin/grep -E '^EDIT (search|show|error|done)' "$m_out/s07b-2.log" 2>/dev/null | /usr/bin/cut -c1-300)"
    shown="$(/usr/bin/sed -n "s/^EDIT search query=\"$text\" shown=\([0-9]*\)\$/\1/p" "$m_out/s07b-2.log" | /usr/bin/head -1)"
    case "${shown:-0}" in 0) fails="$fails relaunch-search-empty" ;; esac
    /usr/bin/grep -q '^EDIT done$' "$m_out/s07b-2.log" || fails="$fails relaunch-no-EDIT-done(rc=$rc)"
    # The stored files after the relaunch, read back as UTF-8 and compared by bytes.
    chk="$(/usr/bin/python3 -I -c '
import os, sys
EXPECT = "Café Münchën 東京カメラ \U0001F600"
def parse_ini(path):
    out, cur = {}, None
    for line in open(path, "rb").read().decode("utf-8").splitlines():
        line = line.rstrip("\r")
        if line.startswith("[") and line.endswith("]"):
            cur = out.setdefault(line[1:-1], {})
        elif "=" in line and cur is not None:
            k, v = line.split("=", 1)
            cur[k] = v
    return out
home, arg = sys.argv[1], os.fsencode(sys.argv[2])
fails = []
if arg != EXPECT.encode("utf-8"): fails.append("shell-text-not-expected-utf8")
title = caption = keywords = ""
token = None
for root, _d, files in os.walk(home):
    for n in files:
        if n == "fotella-albums.ini":
            for sec, kv in parse_ini(os.path.join(root, n)).items():
                if sec.startswith("fotella.album:") and kv.get("title") == EXPECT:
                    token, title = sec.split(":", 1)[1], kv["title"]
for root, _d, files in os.walk(home):
    for n in files:
        if n == ".fotella.ini":
            for sec, kv in parse_ini(os.path.join(root, n)).items():
                if sec.startswith("fotella.meta:") and kv.get("caption") == EXPECT:
                    caption, keywords = kv["caption"], kv.get("keywords", "")
                    if not (token and token in kv.get("albums", "").split(",")): fails.append("album-membership-absent")
want = EXPECT.encode("utf-8")
for name, got in (("caption", caption), ("keywords", keywords), ("album-title", title)):
    print("%s_observed=%s bytes=%s" % (name, got, got.encode("utf-8").hex()))
    if got.encode("utf-8") != want: fails.append(name + "-mismatch")
print("expected=%s bytes=%s" % (EXPECT, want.hex()))
print("RESULT " + ("FAIL " + " ".join(fails) if fails else "PASS"))
sys.exit(1 if fails else 0)
' "$m_home" "$text" 2>&1)"
    crc=$?
    m_log S07b "$chk"
    m_ev S07b utf8_readback "$(printf '%s\n' "$chk" | /usr/bin/grep -E '_observed=|^expected=' | /usr/bin/tr '\n' ' ')"
    [ "$crc" -eq 0 ] || fails="$fails on-disk($(printf '%s\n' "$chk" | /usr/bin/sed -n 's/^RESULT FAIL //p')) $(printf '%s' "$chk" | /usr/bin/grep -E '_observed=|^expected=' | /usr/bin/tr '\n' ' ')"
    if [ -z "$fails" ]; then
        m_rec PASS S07b "$t0" "automated; no live IME attestation: edit-script wrote '$text' into caption, keywords and album title, relaunched, read back exact (UTF-8 bytes)"
    else
        m_rec FAIL S07b "$t0" "automated check (no live IME attestation): ${fails# }"
    fi
}

m_s07b() {
    local t0 f res
    t0=$(m_now)
    f="${SMOKE_IME_ATTESTATION:-$m_out/ime-attestation.json}"
    m_ev S07b attestation_path "$f"
    if [ ! -f "$f" ]; then
        m_s07b_auto "$t0"; return
    fi
    res="$(/usr/bin/python3 -I -c '
import json, sys
d = json.load(open(sys.argv[1]))
miss = [k for k in ("ime_operator", "ime_input_source", "preedit_commit_verified") if k not in d]
if miss: print("missing:" + ",".join(miss)); sys.exit(1)
if d["preedit_commit_verified"] is not True: print("preedit_commit_verified is not true"); sys.exit(1)
print("operator=%s source=%s" % (d["ime_operator"], d["ime_input_source"]))
' "$f" 2>&1)"
    if [ $? -eq 0 ]; then
        m_ev S07b ime_attestation "$res"
        m_rec PASS S07b "$t0" "$res"
    else
        m_rec FAIL S07b "$t0" "attestation invalid: $res"
    fi
}

# ---------------------------------------------------------------------------
# S08 import-edit-export-print-reopen
# ---------------------------------------------------------------------------
m_s08() {
    local t0 ok=1 fails="" rc script pdf print_ok=0 show1 show2 n p1 p2 o1 o2 pbytes probe i idx
    t0=$(m_now)
    if [ ! -x "$m_bin" ]; then m_rec FAIL S08 "$t0" "precondition missing: installed app (S04)"; return; fi
    pdf="$m_out/s08-print.pdf"
    # print-pdf probe: --edit-script parses before --version exits, so exit 0
    # means the installed binary accepts the verb. The usage text is logged too.
    m_run 30 "$m_out/s08-usage.out" "$m_bin" --help
    m_ev S08 usage_lists_print_pdf "$(/usr/bin/grep -q 'print-pdf' "$m_out/s08-usage.out" && echo yes || echo no)"
    m_run 30 "$m_out/s08-probe.out" "$m_bin" --edit-script "print-pdf=$pdf:single:letter:300" --version
    if [ $? -eq 0 ]; then print_ok=1; fi
    m_ev S08 print_pdf_verb_parses "$([ "$print_ok" -eq 1 ] && echo yes || echo no)"
    # rotate goes before filllight: at this head a scripted rotate after a
    # non-v1 op returns without advancing the script (gallery.rs rotate,
    # v1_editable guard) and the run stalls until the timeout.
    # open=<n> counts the whole library in folder order (newest folder first),
    # so after S06 index 0 can be the RAW, whose version 3 record refuses
    # rotate. Map the indices with a probe run and edit the first PNG.
    probe="library"
    i=0
    while [ "$i" -lt 8 ]; do probe="$probe,open=$i,show,back"; i=$((i + 1)); done
    m_run "$m_gui_timeout" "$m_out/s08-0.out" "$m_bin" --edit-script "$probe" --log-file "$m_out/s08-0.log"
    idx="$(/usr/bin/grep '^EDIT show ' "$m_out/s08-0.log" 2>/dev/null \
        | /usr/bin/awk '{for(f=1;f<=NF;f++) if($f ~ /^photo=/) {n++; if($f ~ /\.png$/) {print n-1; exit}}}')"
    m_log S08 "index map: $(/usr/bin/grep '^EDIT show ' "$m_out/s08-0.log" 2>/dev/null | /usr/bin/sed -n 's/.* photo=\([^ ]*\) .*/\1/p' | /usr/bin/tr '\n' ' ')"
    if [ -z "$idx" ]; then
        m_rec FAIL S08 "$t0" "no PNG found in the library index map (probe run)"; return
    fi
    m_ev S08 edited_index "$idx"
    script="open=$idx,rotate=right,filllight=0.3,show,export"
    [ "$print_ok" -eq 1 ] && script="$script,print-pdf=$pdf:single:letter:300,output-wait"
    m_ev S08 script_session1 "$script (caption omitted: no caption verb at this head, P7-I7b)"
    m_run "$m_gui_timeout" "$m_out/s08-1.out" "$m_bin" "$m_home/Pictures" --edit-script "$script" --log-file "$m_out/s08-1.log"
    rc=$?
    m_log S08 "session1 rc=$rc"
    m_log S08 "$(/usr/bin/grep -E '^(EDIT|OUTPUT|library:)' "$m_out/s08-1.log" 2>/dev/null)"
    [ "$rc" -eq 0 ] && /usr/bin/grep -q '^EDIT done$' "$m_out/s08-1.log" || { ok=0; fails="$fails session1(rc=$rc)"; }
    /usr/bin/grep -q '^EDIT export status="Exported to ' "$m_out/s08-1.log" || { ok=0; fails="$fails export"; }
    n="$(/usr/bin/find "$m_home/Pictures" -path '*fotella-exports/*' -type f ! -name '.fotella-exports' | /usr/bin/wc -l | /usr/bin/tr -d ' ')"
    m_ev S08 export_files_count "$n"
    [ "$n" -ge 1 ] || { ok=0; fails="$fails no-export-file"; }
    if [ "$print_ok" -eq 1 ]; then
        pbytes="$( [ -f "$pdf" ] && /usr/bin/stat -f %z "$pdf" || echo 0)"
        m_ev S08 pdf_export_bytes "$pbytes"
        if [ "$pbytes" -gt 0 ] && [ "$(/usr/bin/head -c 5 "$pdf")" = "%PDF-" ]; then :; else
            ok=0; fails="$fails pdf(bytes=$pbytes)"
        fi
    else
        m_ev S08 pdf_export_bytes 0
    fi
    # Relaunch with zero positional arguments: reopen from persisted roots.
    m_run "$m_gui_timeout" "$m_out/s08-2.out" "$m_bin" --edit-script "library,open=$idx,show" --log-file "$m_out/s08-2.log"
    rc=$?
    m_log S08 "session2 rc=$rc"
    m_log S08 "$(/usr/bin/grep -E '^(launch:|EDIT)' "$m_out/s08-2.log" 2>/dev/null)"
    [ "$rc" -eq 0 ] && /usr/bin/grep -q '^EDIT done$' "$m_out/s08-2.log" || { ok=0; fails="$fails session2(rc=$rc)"; }
    /usr/bin/grep -q '^launch: [0-9]* persisted library roots' "$m_out/s08-2.log" || { ok=0; fails="$fails not-persisted-roots"; }
    show1="$(/usr/bin/grep '^EDIT show ' "$m_out/s08-1.log" 2>/dev/null | /usr/bin/tail -1)"
    show2="$(/usr/bin/grep '^EDIT show ' "$m_out/s08-2.log" 2>/dev/null | /usr/bin/tail -1)"
    p1="$(printf '%s' "$show1" | /usr/bin/sed -n 's/.* photo=\([^ ]*\) .*/\1/p')"
    p2="$(printf '%s' "$show2" | /usr/bin/sed -n 's/.* photo=\([^ ]*\) .*/\1/p')"
    o1="$(printf '%s' "$show1" | /usr/bin/sed -n 's/.* ops=\(.*\) journal=.*/\1/p')"
    o2="$(printf '%s' "$show2" | /usr/bin/sed -n 's/.* ops=\(.*\) journal=.*/\1/p')"
    m_log S08 "reopen photo1=$p1 photo2=$p2"
    m_log S08 "reopen ops1=$o1"
    m_log S08 "reopen ops2=$o2"
    if [ -n "$p1" ] && [ "$p1" = "$p2" ] && [ -n "$o1" ] && [ "$o1" = "$o2" ] && [ "$o1" != "[]" ]; then
        m_ev S08 reopen_state_match true
    else
        m_ev S08 reopen_state_match false
        ok=0; fails="$fails reopen-mismatch"
    fi
    if [ "$print_ok" -ne 1 ]; then
        m_rec FAIL S08 "$t0" "precondition missing: print-pdf verb (Phase 6A P6A-I3); rest:${fails:- ok (export $n, reopen match)}"
    elif [ "$ok" -eq 1 ]; then
        m_rec PASS S08 "$t0" "export $n file(s), pdf $pbytes B, reopen photo=$p1 ops match; caption step omitted (no verb, P7-I7b)"
    else
        m_rec FAIL S08 "$t0" "${fails# }"
    fi
}

# ---------------------------------------------------------------------------
# S09 upgrade-and-failed-replacement (section 4.2)
# ---------------------------------------------------------------------------
m_s09() {
    local t0 ok=1 fails="" stage rc vrc ver lic before_app
    t0=$(m_now)
    if [ ! -x "$m_bin" ] || [ -z "$m_src_app" ]; then
        m_rec FAIL S09 "$t0" "precondition missing: installed app (S04) and mounted dmg (S02)"; return
    fi
    stage="$m_install/Applications/.Fotella.app.new"
    m_digest "$m_home" "$m_out/s09-user-pre.tsv"
    # In-place replacement: stage, verify, swap.
    /bin/rm -rf "$stage"
    /bin/cp -R "$m_src_app" "$stage" >> "$m_out/S09.log" 2>&1
    /usr/bin/codesign --verify --deep --strict --verbose=2 "$stage" >> "$m_out/S09.log" 2>&1
    vrc=$?
    if [ "$vrc" -eq 0 ]; then
        /bin/rm -rf "$m_app" && /bin/mv "$stage" "$m_app"
        rc=$?
    else
        /bin/rm -rf "$stage"; rc=1
    fi
    m_ev S09 replacement_exit_code "$rc"
    m_run 30 "$m_out/s09-version1.out" "$m_bin" --version
    ver="$(/bin/cat "$m_out/s09-version1.out")"
    m_digest "$m_home" "$m_out/s09-user-mid.tsv"
    [ "$rc" -eq 0 ] && [ "$ver" = "fotella 1.0.2" ] || { ok=0; fails="$fails in-place(rc=$rc,'$ver')"; }
    /usr/bin/cmp -s "$m_out/s09-user-pre.tsv" "$m_out/s09-user-mid.tsv" || { ok=0; fails="$fails user-data-changed-in-place"; }
    # Failed replacement: a staged copy with one tampered signed resource.
    m_digest "$m_app" "$m_out/s09-app-pre.tsv"
    /bin/cp -R "$m_src_app" "$stage" >> "$m_out/S09.log" 2>&1
    lic="$stage/Contents/Resources/Licenses/LICENSE-MIT"
    /bin/chmod u+w "$lic"
    if [ "$(/usr/bin/head -c 1 "$lic")" = "X" ]; then printf 'Y'; else printf 'X'; fi \
        | /bin/dd of="$lic" bs=1 count=1 conv=notrunc 2>/dev/null
    /usr/bin/codesign --verify --deep --strict --verbose=2 "$stage" >> "$m_out/S09.log" 2>&1
    vrc=$?
    m_ev S09 failed_replacement_verify_exit "$vrc"
    if [ "$vrc" -ne 0 ]; then
        /bin/rm -rf "$stage"   # refuse the swap
    else
        ok=0; fails="$fails tampered-copy-verified"
        /bin/rm -rf "$stage"
    fi
    [ ! -e "$stage" ] || { ok=0; fails="$fails staging-left"; }
    m_digest "$m_app" "$m_out/s09-app-post.tsv"
    m_run 30 "$m_out/s09-version2.out" "$m_bin" --version
    ver="$(/bin/cat "$m_out/s09-version2.out")"
    m_digest "$m_home" "$m_out/s09-user-post.tsv"
    if [ "$vrc" -ne 0 ] && [ "$ver" = "fotella 1.0.2" ] \
            && /usr/bin/cmp -s "$m_out/s09-app-pre.tsv" "$m_out/s09-app-post.tsv"; then
        m_ev S09 failed_replacement_rollback_ok true
    else
        m_ev S09 failed_replacement_rollback_ok false
        ok=0; fails="$fails rollback(verify=$vrc,'$ver')"
    fi
    if /usr/bin/cmp -s "$m_out/s09-user-pre.tsv" "$m_out/s09-user-post.tsv"; then
        m_ev S09 pre_post_user_data_sha256_match true
    else
        m_ev S09 pre_post_user_data_sha256_match false
        ok=0; fails="$fails user-data-changed"
    fi
    m_ev S09 user_files_digested "$(/usr/bin/wc -l < "$m_out/s09-user-pre.tsv" | /usr/bin/tr -d ' ')"
    if [ "$ok" -eq 1 ]; then
        m_rec PASS S09 "$t0" "in-place swap ok; tampered stage rejected (verify exit $vrc), prior app intact; user data identical"
    else
        m_rec FAIL S09 "$t0" "${fails# }"
    fi
}

# ---------------------------------------------------------------------------
# S10 uninstall-data-retention
# ---------------------------------------------------------------------------
m_s10() {
    local t0 ok=1 fails="" n
    t0=$(m_now)
    if [ ! -d "$m_app" ]; then m_rec FAIL S10 "$t0" "precondition missing: installed app (S04)"; return; fi
    m_digest "$m_home" "$m_out/s10-user-pre.tsv"
    m_ev S10 removal_method "rm -rf \$SMOKE_INSTALL_ROOT/Applications/Fotella.app"
    /bin/rm -rf "$m_app"
    if [ -e "$m_bin" ] || [ -e "$m_worker" ] || [ -e "$m_app" ]; then
        m_ev S10 binaries_removed false; ok=0; fails="$fails binaries-remain"
    else
        m_ev S10 binaries_removed true
    fi
    m_digest "$m_home" "$m_out/s10-user-post.tsv"
    n="$(/usr/bin/wc -l < "$m_out/s10-user-post.tsv" | /usr/bin/tr -d ' ')"
    m_ev S10 retained_user_files_count "$n"
    m_log S10 "$(/usr/bin/cut -f1 "$m_out/s10-user-post.tsv")"
    if /usr/bin/cmp -s "$m_out/s10-user-pre.tsv" "$m_out/s10-user-post.tsv"; then
        m_ev S10 user_data_digest_match true
    else
        m_ev S10 user_data_digest_match false; ok=0; fails="$fails user-data-changed"
    fi
    # The state the contract names must exist to have been retained.
    # settings.json is written only when a preference is saved, so it is
    # digested when present but not required.
    /usr/bin/grep -q "^\./library/caches/fotella/library.sqlite	" "$m_out/s10-user-post.tsv" \
        || { ok=0; fails="$fails absent:library.sqlite"; }
    /usr/bin/grep -q '/\.fotella\.ini	' "$m_out/s10-user-post.tsv" || { ok=0; fails="$fails absent:.fotella.ini"; }
    # WI-41: the roots file and the album book live in the settings directory.
    /usr/bin/grep -q "^\./library/application support/fotella/fotella-library\.roots	" "$m_out/s10-user-post.tsv" \
        || { ok=0; fails="$fails absent:fotella-library.roots"; }
    /usr/bin/grep -q "^\./library/application support/fotella/fotella-albums\.ini	" "$m_out/s10-user-post.tsv" \
        || { ok=0; fails="$fails absent:fotella-albums.ini"; }
    if [ "$ok" -eq 1 ]; then
        m_rec PASS S10 "$t0" "bundle removed, $n user files byte-identical"
    else
        m_rec FAIL S10 "$t0" "${fails# }"
    fi
}

# ---------------------------------------------------------------------------
# S11 panic-log-clean
# ---------------------------------------------------------------------------
m_s11() {
    local t0 dir a w abort launched
    t0=$(m_now)
    dir="$m_home/Library/Logs/Fotella"
    a="$( [ -f "$dir/fotella-panic.log" ] && /usr/bin/stat -f %z "$dir/fotella-panic.log" || echo 0)"
    w="$( [ -f "$dir/fotella-raw-worker-panic.log" ] && /usr/bin/stat -f %z "$dir/fotella-raw-worker-panic.log" || echo 0)"
    abort="$([ "$m_abort_seen" -eq 1 ] && echo reproduced || echo did-not-reproduce)"
    m_ev S11 panic_log_dir "$dir"
    m_ev S11 fotella_panic_log_bytes "$a"
    m_ev S11 worker_panic_log_bytes "$w"
    m_ev S11 abort_status "$abort"
    m_log S11 "app runs:"
    /bin/cat "$m_runs_log" >> "$m_out/S11.log"
    # Empty panic logs prove nothing unless the app and worker really ran.
    launched="$(/usr/bin/awk -F'\t' '($1=="S05" || $1=="S06") && $2=="PASS" {print $1}' "$m_out/results.tsv" 2>/dev/null | /usr/bin/tr '\n' ' ')"
    m_ev S11 launch_evidence "${launched:-none (S05 and S06 not PASS)}"
    if [ -z "$launched" ]; then
        m_rec FAIL S11 "$t0" "precondition missing: no successful launch (S05/S06 not PASS); panic logs ${a}B/${w}B prove nothing"
    elif [ "$a" = "0" ] && [ "$w" = "0" ] && [ "$abort" = "did-not-reproduce" ]; then
        m_rec PASS S11 "$t0" "0B panics, 2026-10-23 abort: did-not-reproduce"
    else
        m_rec FAIL S11 "$t0" "app panic log ${a}B, worker panic log ${w}B, abort: $abort"
    fi
}

# ---------------------------------------------------------------------------
# S12 attestation-bundle
# ---------------------------------------------------------------------------
m_s12() {
    local t0 host bundle sha files="" i
    t0=$(m_now)
    host="$(/bin/hostname -s)"
    /usr/bin/python3 -I - "$m_out" "$host" "$(/usr/bin/sw_vers -productVersion) / $(/usr/bin/uname -srm)" <<'PY'
import json, os, sys, datetime
out, host, osk = sys.argv[1:4]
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
    "attestation_id": "%s-macos-dmg-%s" % (host, now.strftime("%Y%m%d")),
    "artifact_sha256": s01.get("artifact_sha256", ""),
    "host_id": host,
    "os_and_kernel": osk,
    "smoke_utc": now.strftime("%Y-%m-%dT%H:%M:%SZ"),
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
    if [ ! -s "$m_out/attestation.json" ]; then
        m_rec FAIL S12 "$t0" "attestation.json not written"; return
    fi
    for i in S01 S02 S03 S04 S05 S06 S07a S07b S08 S09 S10 S11; do
        [ -f "$m_out/$i.log" ] && files="$files $i.log"
    done
    bundle="$(dirname "$m_out")/macos-$host-smoke-logs.tar.gz"
    # shellcheck disable=SC2086
    if ( cd "$m_out" && /usr/bin/tar -czf "$bundle" $files attestation.json ); then
        sha="$(m_sha "$bundle")"
        echo "smoke_log_bundle_path=$bundle"
        echo "smoke_log_bundle_sha256=$sha"
        m_rec PASS S12 "$t0" "bundle $bundle sha256=$sha"
    else
        m_rec FAIL S12 "$t0" "tar failed for $bundle"
    fi
}

# leg_implemented: the check IDs this leg really runs, one per line. Pure: no side
# effects, so the dispatcher may call it for --list. Keep in step with run_leg.
leg_implemented() {
    printf '%s\n' S01 S02 S03 S04 S05 S06 S07a S07b S08 S09 S10 S11 S12
}

run_leg() {
    # macOS covers the full S01-S12 checklist against the .dmg artifact.
    # S03 is variant-aware: unsigned records signing_posture=adhoc-unnotarised (no --options runtime;
    # the hardened-runtime run is the R4 probe inside S06, not a ship gate:
    # AL-2, Fable 22).
    /bin/mkdir -p "$SMOKE_OUT_DIR"
    m_out="$(cd "$SMOKE_OUT_DIR" && pwd)"
    m_home="${SMOKE_USER_HOME:-$m_out/user-home}"
    m_install="${SMOKE_INSTALL_ROOT:-$m_out/install-root}"
    m_runs_log="$m_out/app-runs.txt"
    # A fresh run: earlier results, logs, install and user state are cleared.
    if [ -d "$m_out/mnt" ]; then /usr/bin/hdiutil detach "$m_out/mnt" -force >/dev/null 2>&1; fi
    /bin/rm -rf "$m_home" "$m_install" "$m_out/mnt" "$m_out/r4-probe"
    /bin/rm -f "$m_out"/S*.log "$m_out"/s0*.* "$m_out"/S02-*.t* "$m_out/results.tsv" \
        "$m_out/evidence.tsv" "$m_out/attestation.json" "$m_runs_log" "$m_out"/*.log
    /bin/mkdir -p "$m_home/Pictures" "$m_install/Applications"
    : > "$m_runs_log"
    m_app="$m_install/Applications/Fotella.app"
    m_bin="$m_app/Contents/MacOS/fotella"
    m_worker="$m_app/Contents/MacOS/fotella-raw-worker"
    m_make_pngs "$m_home/Pictures"
    trap m_cleanup EXIT
    m_s01
    m_s02
    m_s03
    m_s04
    m_s05
    m_s06
    m_s07a
    m_s07b
    m_s08
    m_s09
    m_s10
    m_s11
    # Detach before bundling so the mount is not left behind on any path.
    m_cleanup; m_mnt=""
    m_s12
}
