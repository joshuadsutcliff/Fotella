#!/usr/bin/env bash
# Build Fotella-1.0.0-linux-x86_64.AppImage (Type 2 AppImage).
#
# Stages Fotella.AppDir with both ELF binaries under usr/bin, all nine committed
# hicolor icon sizes, the .desktop and AppStream metadata, and the eight canonical
# notice files under usr/share/doc/fotella. Verifies the glibc floor on BOTH ELF
# binaries and fails the build if either exceeds it. Runs appimagetool.
#
# Assumed packaging tool: appimagetool (the standard Type 2 AppImage builder).
# Its licence read is still OWED before use (layout note requires the read before
# use; Astra ruling 1 applies the same per-tool licence rule to AppImage runtime).
# Josh / the licence-policy owner approves appimagetool under decision J6.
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
        -h|--help) sed -n '2,30p' "$0"; exit 0 ;;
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
floor="$FOTELLA_LINUX_GLIBC_FLOOR"
fail=0
for elf in "$appdir/usr/bin/fotella" "$appdir/usr/bin/fotella-raw-worker"; do
    maxv="$(objdump -T "$elf" 2>/dev/null \
        | grep -o 'GLIBC_[0-9.]*' | sed 's/GLIBC_//' | sort -uV | tail -1)"
    echo "==> $elf max GLIBC: ${maxv:-none}"
    if [ -n "$maxv" ]; then
        highest="$(printf '%s\n%s\n' "$floor" "$maxv" | sort -V | tail -1)"
        if [ "$highest" != "$floor" ]; then
            echo "FAIL: $elf requires GLIBC_$maxv, above floor GLIBC_$floor" >&2
            fail=1
        fi
    fi
done
[ "$fail" -eq 0 ] || { echo "error: glibc floor exceeded" >&2; exit 2; }

# --- Build the AppImage. ------------------------------------------------------
if ! command -v appimagetool >/dev/null 2>&1; then
    echo "error: appimagetool not found on PATH (J6 tool; licence read still owed)" >&2
    exit 2
fi
appimage_path="$out_dir/${FOTELLA_ARTIFACT_BASE}-linux-x86_64.AppImage"
echo "==> building $appimage_path"
rm -f "$appimage_path"
ARCH=x86_64 appimagetool "$appdir" "$appimage_path"
echo "==> built $appimage_path"
