#!/usr/bin/env bash
# Build Fotella-1.0.0-linux-x86_64.AppImage (Type 2 AppImage).
#
# Stages Fotella.AppDir with both ELF binaries under usr/bin, all nine committed
# hicolor icon sizes, the .desktop and AppStream metadata, and the eight canonical
# notice files under usr/share/doc/fotella. Verifies the glibc floor on BOTH ELF
# binaries and fails the build if either exceeds it. Runs appimagetool.
#
# Packaging tool: appimagetool (MIT, build-time only; rights record TOOLS table,
# decision J6). The runtime it embeds is NOT fetched: the pinned type2-runtime in
# packaging/linux/runtime/ is verified (sha256 + size) and passed with
# --runtime-file, and the first bytes of the built AppImage are re-verified
# against the pin. The runtime statically links libfuse (LGPL-2.1); that
# obligation is met by the notices plus the source assets and relink steps in
# RUNTIME-SOURCE-AND-RELINK.txt (shipped in usr/share/doc/fotella; source assets
# staged by packaging/linux/stage-runtime-source.sh).
#
# Delegates the cargo build to scripts/build-app.sh --release. Runs no git. Safe to
# read without running. The glibc floor is verified on the EXTRACTED ELF binaries,
# never on the .AppImage file (its runtime stub proves nothing; layout note AL-5).
#
# Usage:
#   bash packaging/linux/build-appimage.sh [--root <repo-root>] [--out <dir>]

set -u

repo_root="$(cd "$(dirname "$0")/../.." && pwd)"
out_dir=""
while [ "$#" -gt 0 ]; do
    case "$1" in
        --root) repo_root="${2:?}"; shift 2 ;;
        --out)  out_dir="${2:?}"; shift 2 ;;
        -h|--help) sed -n '2,32p' "$0"; exit 0 ;;
        *) echo "error: unknown option: $1" >&2; exit 2 ;;
    esac
done

id_env="$repo_root/packaging/bundle-identity.env"
[ -f "$id_env" ] || { echo "error: $id_env not found" >&2; exit 2; }
# shellcheck disable=SC1090
. "$id_env"

: "${out_dir:=$repo_root/target/release-artifacts/linux}"
app_id="$FOTELLA_APP_ID"
appdir="$out_dir/Fotella.AppDir"
runtime_dir="$repo_root/packaging/linux/runtime"
runtime="$runtime_dir/runtime-x86_64"
runtime_pin_file="$runtime_dir/runtime-x86_64.sha256"

sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | cut -d' ' -f1
    else shasum -a 256 "$1" | cut -d' ' -f1; fi
}

# --- Verify the vendored runtime pin before doing any work. -------------------
[ -f "$runtime" ] && [ -f "$runtime_pin_file" ] || {
    echo "error: vendored runtime or pin file missing under $runtime_dir" >&2; exit 2; }
pin_sha="$(sed -n '1s/ .*//p' "$runtime_pin_file")"
pin_size="$(sed -n 's/^size //p' "$runtime_pin_file")"
case "$pin_sha" in
    [0-9a-f]*) [ "${#pin_sha}" -eq 64 ] || { echo "error: bad pin sha in $runtime_pin_file" >&2; exit 2; } ;;
    *) echo "error: bad pin sha in $runtime_pin_file" >&2; exit 2 ;;
esac
case "$pin_size" in ''|*[!0-9]*) echo "error: bad pin size in $runtime_pin_file" >&2; exit 2 ;; esac
got_sha="$(sha256_of "$runtime")"
got_size="$(wc -c < "$runtime" | tr -d ' ')"
if [ "$got_sha" != "$pin_sha" ] || [ "$got_size" != "$pin_size" ]; then
    echo "error: vendored runtime mismatch: sha256 $got_sha size $got_size, pinned $pin_sha size $pin_size" >&2
    exit 2
fi
echo "==> runtime pin OK: sha256 $got_sha size $got_size"
icon_sizes="16x16 22x22 24x24 32x32 48x48 64x64 128x128 256x256 512x512"

# --- Build. -------------------------------------------------------------------
echo "==> building release binaries via scripts/build-app.sh --release"
bash "$repo_root/scripts/build-app.sh" --release
bin_src="$repo_root/target/release/$FOTELLA_BIN_NAME"
worker_src="$repo_root/target/release/$FOTELLA_WORKER_NAME"
for f in "$bin_src" "$worker_src"; do
    [ -f "$f" ] || { echo "error: built binary missing: $f" >&2; exit 2; }
done

# --- Stage the AppDir. --------------------------------------------------------
echo "==> staging $appdir"
rm -rf "$appdir"
mkdir -p "$appdir/usr/bin" \
         "$appdir/usr/share/applications" \
         "$appdir/usr/share/metainfo" \
         "$appdir/usr/share/doc/fotella"
cp "$bin_src"    "$appdir/usr/bin/fotella"
cp "$worker_src" "$appdir/usr/bin/fotella-raw-worker"
chmod +x "$appdir/usr/bin/fotella" "$appdir/usr/bin/fotella-raw-worker"

# Desktop and AppStream, with version/date substituted.
build_date="$(date -u +%Y-%m-%d)"
cp "$repo_root/packaging/linux/${app_id}.desktop" \
   "$appdir/usr/share/applications/${app_id}.desktop"
sed -e "s|@VERSION@|$FOTELLA_VERSION|g" \
    -e "s|@DATE@|$build_date|g" \
    "$repo_root/packaging/linux/${app_id}.metainfo.xml" \
    > "$appdir/usr/share/metainfo/${app_id}.metainfo.xml"

# All nine committed hicolor icon sizes.
for size in $icon_sizes; do
    dest="$appdir/usr/share/icons/hicolor/$size/apps"
    mkdir -p "$dest"
    cp "$repo_root/assets/icon/hicolor/$size/apps/fotella.png" "$dest/fotella.png"
done

# Eight canonical notice files.
doc="$appdir/usr/share/doc/fotella"
notice_src="$repo_root/packaging/licenses"
cp "$repo_root/LICENSE-MIT"            "$doc/LICENSE-MIT"
cp "$repo_root/LICENSE-APACHE"         "$doc/LICENSE-APACHE"
cp "$repo_root/THIRD-PARTY-NOTICES.md" "$doc/THIRD-PARTY-NOTICES.md"
cp "$notice_src/THIRD-PARTY-CRATE-NOTICES.txt"  "$doc/THIRD-PARTY-CRATE-NOTICES.txt"
cp "$notice_src/LICENSE-LGPL-2.1.txt"           "$doc/LICENSE-LGPL-2.1.txt"
cp "$notice_src/RAWLER-SOURCE-OFFER.txt"        "$doc/RAWLER-SOURCE-OFFER.txt"
cp "$notice_src/LICENSE-Liberation-OFL-1.1.txt" "$doc/LICENSE-Liberation-OFL-1.1.txt"
cp "$notice_src/RUNTIME-SOURCE-AND-RELINK.txt"  "$doc/RUNTIME-SOURCE-AND-RELINK.txt"
cp "$repo_root/packaging/FIRST-RUN-UNSIGNED.txt" "$doc/FIRST-RUN-UNSIGNED.txt"

# AppDir top-level entries.
cat > "$appdir/AppRun" <<'APPRUN'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/fotella" "$@"
APPRUN
chmod +x "$appdir/AppRun"
ln -sf "usr/share/applications/${app_id}.desktop" "$appdir/${app_id}.desktop"
ln -sf "usr/share/icons/hicolor/256x256/apps/fotella.png" "$appdir/fotella.png"
ln -sf "fotella.png" "$appdir/.DirIcon"

# --- glibc floor check on both ELF binaries. ----------------------------------
# REQUIRED versions are GLIBC_x.y Vernaux entries from `readelf -V` whose flags do
# not include WEAK. WEAK entries (symbols the binary resolves at run time and
# tolerates being absent, e.g. pidfd_spawnp) are reported as informational only.
# No tool, or no GLIBC versions at all, is a failure, never a pass.
floor="$FOTELLA_LINUX_GLIBC_FLOOR"
command -v readelf >/dev/null 2>&1 || { echo "error: readelf not found; cannot verify glibc floor" >&2; exit 2; }
fail=0
for elf in "$appdir/usr/bin/fotella" "$appdir/usr/bin/fotella-raw-worker"; do
    vers="$(LC_ALL=C readelf -V "$elf" 2>/dev/null | awk '
        /Name: GLIBC_[0-9]/ {
            v = $0; sub(/.*Name: GLIBC_/, "", v); sub(/[^0-9.].*/, "", v)
            if ($0 ~ /Flags:.*WEAK/) print "weak " v; else print "req " v
        }')"
    if [ -z "$vers" ]; then
        echo "error: no GLIBC version needs found in $elf; floor not verifiable" >&2
        fail=1; continue
    fi
    req="$(printf '%s\n' "$vers" | sed -n 's/^req //p' | sort -uV | tail -1)"
    weak="$(printf '%s\n' "$vers" | sed -n 's/^weak //p' | sort -uV | tr '\n' ' ')"
    echo "==> $elf max required GLIBC: ${req:-none}; weak (informational): ${weak:-none}"
    if [ -z "$req" ]; then
        echo "error: $elf has only WEAK GLIBC needs; floor not verifiable" >&2
        fail=1; continue
    fi
    highest="$(printf '%s\n%s\n' "$floor" "$req" | sort -V | tail -1)"
    if [ "$highest" != "$floor" ]; then
        echo "FAIL: $elf requires GLIBC_$req, above floor GLIBC_$floor" >&2
        fail=1
    fi
done
[ "$fail" -eq 0 ] || { echo "error: glibc floor check failed" >&2; exit 2; }

# --- Build the AppImage. ------------------------------------------------------
if ! command -v appimagetool >/dev/null 2>&1; then
    echo "error: appimagetool not found on PATH (J6 tool)" >&2
    exit 2
fi
appimage_path="$out_dir/${FOTELLA_DISPLAY_NAME}-Linux-${FOTELLA_VERSION}.AppImage"
echo "==> building $appimage_path"
rm -f "$appimage_path"
ARCH=x86_64 appimagetool --runtime-file "$runtime" "$appdir" "$appimage_path" || {
    echo "error: appimagetool failed" >&2; exit 2; }

# The built AppImage must begin with the pinned runtime bytes. appimagetool writes
# the 16-byte MD5 digest of the image into the runtime's .digest_md5 section
# (offset 932096, zero in the pinned runtime), so those 16 bytes are zeroed before
# hashing. Every other byte of the prefix must match the pin.
md5_off=932096
md5_len=16
pre_sha="$( { head -c "$md5_off" "$appimage_path"
              head -c "$md5_len" /dev/zero
              tail -c +"$((md5_off + md5_len + 1))" "$appimage_path" | head -c "$((pin_size - md5_off - md5_len))"
            } | { sha256sum 2>/dev/null || shasum -a 256; } | cut -d' ' -f1)"
if [ "$pre_sha" != "$pin_sha" ]; then
    echo "error: AppImage prefix ($pin_size bytes, .digest_md5 zeroed) sha256 $pre_sha != pinned $pin_sha" >&2
    exit 2
fi
echo "==> runtime prefix OK: first $pin_size bytes (.digest_md5 zeroed) hash to $pre_sha"
echo "==> built $appimage_path"
