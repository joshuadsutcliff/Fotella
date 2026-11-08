#!/usr/bin/env bash
# Build fotella_1.0.0_amd64.deb (Debian binary package).
#
# Places both executables under /usr/lib/fotella, with /usr/bin/fotella as a
# relative symlink into it (Debian policy for private helpers). Installs all nine
# hicolor icon sizes, the .desktop and AppStream metadata, and the eight canonical
# notice files plus Debian's mandatory copyright under /usr/share/doc/fotella.
# Resolves Depends via dpkg-shlibdeps rather than guessing. Builds with dpkg-deb.
#
# Assumed packaging tools: dpkg-deb and dpkg-shlibdeps (from dpkg-dev, standard on
# Debian/Ubuntu). Their licences are GPL; no separate J6 read is owed for the
# stock Debian toolchain. The build-time Maintainer value comes from
# bundle-identity.env; this script REFUSES to build while that value is still the
# OPEN marker, so no placeholder address can ever ship.
#
# Delegates the cargo build to scripts/build-app.sh --release. Runs no git. Safe to
# read without running.
#
# Usage:
#   bash packaging/linux/build-deb.sh [--root <repo-root>] [--out <dir>]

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

# Refuse to build while the Maintainer is still the OPEN marker (Josh supplies it).
case "$FOTELLA_DEB_MAINTAINER" in
    OPEN-*)
        echo "error: FOTELLA_DEB_MAINTAINER is still the OPEN marker in bundle-identity.env." >&2
        echo "       Josh supplies a real 'Name <email>' value before the .deb can build." >&2
        exit 2 ;;
esac

: "${out_dir:=$repo_root/target/release-artifacts/linux}"
app_id="$FOTELLA_APP_ID"
deb_root="$out_dir/deb-root"
icon_sizes="16x16 22x22 24x24 32x32 48x48 64x64 128x128 256x256 512x512"

# --- Build. -------------------------------------------------------------------
echo "==> building release binaries via scripts/build-app.sh --release"
bash "$repo_root/scripts/build-app.sh" --release
bin_src="$repo_root/target/release/$FOTELLA_BIN_NAME"
worker_src="$repo_root/target/release/$FOTELLA_WORKER_NAME"
for f in "$bin_src" "$worker_src"; do
    [ -f "$f" ] || { echo "error: built binary missing: $f" >&2; exit 2; }
done

# --- Stage the package tree. --------------------------------------------------
echo "==> staging $deb_root"
rm -rf "$deb_root"
mkdir -p "$deb_root/DEBIAN" \
         "$deb_root/usr/bin" \
         "$deb_root/usr/lib/fotella" \
         "$deb_root/usr/share/applications" \
         "$deb_root/usr/share/metainfo" \
         "$deb_root/usr/share/doc/fotella"
cp "$bin_src"    "$deb_root/usr/lib/fotella/fotella"
cp "$worker_src" "$deb_root/usr/lib/fotella/fotella-raw-worker"
chmod +x "$deb_root/usr/lib/fotella/fotella" "$deb_root/usr/lib/fotella/fotella-raw-worker"
ln -sf "../lib/fotella/fotella" "$deb_root/usr/bin/fotella"

build_date="$(date -u +%Y-%m-%d)"
cp "$repo_root/packaging/linux/${app_id}.desktop" \
   "$deb_root/usr/share/applications/${app_id}.desktop"
sed -e "s|@VERSION@|$FOTELLA_VERSION|g" \
    -e "s|@DATE@|$build_date|g" \
    "$repo_root/packaging/linux/${app_id}.metainfo.xml" \
    > "$deb_root/usr/share/metainfo/${app_id}.metainfo.xml"

for size in $icon_sizes; do
    dest="$deb_root/usr/share/icons/hicolor/$size/apps"
    mkdir -p "$dest"
    cp "$repo_root/assets/icon/hicolor/$size/apps/fotella.png" "$dest/fotella.png"
done

# Notices, including Debian's mandatory copyright file.
doc="$deb_root/usr/share/doc/fotella"
notice_src="$repo_root/packaging/licenses"
cp "$repo_root/LICENSE-MIT"            "$doc/LICENSE-MIT"
cp "$repo_root/LICENSE-APACHE"         "$doc/LICENSE-APACHE"
cp "$repo_root/THIRD-PARTY-NOTICES.md" "$doc/THIRD-PARTY-NOTICES.md"
cp "$notice_src/THIRD-PARTY-CRATE-NOTICES.txt"  "$doc/THIRD-PARTY-CRATE-NOTICES.txt"
cp "$notice_src/LICENSE-LGPL-2.1.txt"           "$doc/LICENSE-LGPL-2.1.txt"
cp "$notice_src/RAWLER-SOURCE-OFFER.txt"        "$doc/RAWLER-SOURCE-OFFER.txt"
cp "$notice_src/LICENSE-Liberation-OFL-1.1.txt" "$doc/LICENSE-Liberation-OFL-1.1.txt"
cp "$repo_root/packaging/FIRST-RUN-UNSIGNED.txt" "$doc/FIRST-RUN-UNSIGNED.txt"
# Debian copyright: the packaging/licenses copy is the machine-readable DEP-5 file
# authored in P7-I1. It must exist before the .deb can build.
cp "$notice_src/copyright" "$doc/copyright"

# --- control file: resolve Depends via dpkg-shlibdeps, substitute tokens. -----
# dpkg-shlibdeps needs debian/control to exist with a ${shlibs:Depends} placeholder
# while it runs; it writes debian/substvars. We resolve the variable, then render
# the final DEBIAN/control from deb-control.in.
work="$out_dir/deb-shlibdeps-work"
rm -rf "$work"
mkdir -p "$work/debian"
cat > "$work/debian/control" <<CTRL
Source: $FOTELLA_DEB_PKG_NAME
Package: $FOTELLA_DEB_PKG_NAME
Architecture: amd64
Depends: \${shlibs:Depends}
CTRL
: > "$work/debian/substvars"

shlibdeps=""
if command -v dpkg-shlibdeps >/dev/null 2>&1; then
    ( cd "$work" && dpkg-shlibdeps -O \
        "$deb_root/usr/lib/fotella/fotella" \
        "$deb_root/usr/lib/fotella/fotella-raw-worker" \
        > shlibdeps.out 2>shlibdeps.err ) || true
    # dpkg-shlibdeps -O prints "shlibs:Depends=pkg (>= ver), ..." to stdout.
    shlibdeps="$(sed -n 's/^shlibs:Depends=//p' "$work/shlibdeps.out" 2>/dev/null)"
fi
if [ -z "$shlibdeps" ]; then
    echo "error: dpkg-shlibdeps did not resolve Depends (is dpkg-dev installed?)" >&2
    exit 2
fi

# Clamp the libc6 term to the declared glibc floor. dpkg-shlibdeps (dpkg 1.22.6)
# has no weak-symbol option and counts WEAK undefined references (rustc std's
# pidfd_spawnp/pidfd_getpid, GLIBC_2.39) as hard needs, so it emits
# "libc6 (>= 2.39)" although the ELF loads on the floor glibc. The release rule
# (smoke S02, linux.sh; build-appimage.sh) counts only NON-WEAK GLIBC Vernaux
# versions. So: verify that rule against both ELFs here, fail the build if either
# needs a non-weak GLIBC above the floor, and only then lower libc6 to the floor.
glibc_floor="${FOTELLA_LINUX_GLIBC_FLOOR:-}"
[ -n "$glibc_floor" ] || { echo "error: FOTELLA_LINUX_GLIBC_FLOOR not set in bundle-identity.env" >&2; exit 2; }
command -v readelf >/dev/null 2>&1 || { echo "error: readelf not found (install binutils)" >&2; exit 2; }
for elf in "$deb_root/usr/lib/fotella/fotella" "$deb_root/usr/lib/fotella/fotella-raw-worker"; do
    maxv="$(readelf -V "$elf" 2>/dev/null \
        | awk '/Name: GLIBC_/ && !/Flags: .*WEAK/ {for(i=1;i<=NF;i++) if($i ~ /^GLIBC_[0-9.]+$/) print $i}' \
        | sort -V | tail -1)"
    if [ -n "$maxv" ] && [ "$(printf '%s\n%s\n' "GLIBC_$glibc_floor" "$maxv" | sort -V | tail -1)" != "GLIBC_$glibc_floor" ]; then
        echo "error: $(basename "$elf") needs non-weak $maxv, above floor GLIBC_$glibc_floor; refusing to clamp libc6" >&2
        exit 2
    fi
done
libc_ver="$(printf '%s' "$shlibdeps" | sed -n -E 's/(^|.*, )libc6 \(>= ([0-9.]+)\).*/\2/p')"
if [ -n "$libc_ver" ] && [ "$(printf '%s\n%s\n' "$glibc_floor" "$libc_ver" | sort -V | tail -1)" != "$glibc_floor" ]; then
    echo "==> clamping libc6 (>= $libc_ver) to floor (>= $glibc_floor): the excess is WEAK-only (S02 rule)"
    shlibdeps="$(printf '%s' "$shlibdeps" | sed -E "s/(^|, )libc6 \(>= $libc_ver\)/\1libc6 (>= $glibc_floor)/")"
fi

sed -e "s|@DEB_PKG_NAME@|$FOTELLA_DEB_PKG_NAME|g" \
    -e "s|@VERSION@|$FOTELLA_VERSION|g" \
    -e "s|@DEB_MAINTAINER@|$FOTELLA_DEB_MAINTAINER|g" \
    -e "s|@SHLIBDEPS@|$shlibdeps|g" \
    "$repo_root/packaging/linux/deb-control.in" \
    > "$deb_root/DEBIAN/control"

# md5sums for every regular file under the package tree.
( cd "$deb_root" && find usr -type f -exec md5sum {} + \
    | sed 's|  usr|  usr|' > DEBIAN/md5sums )

# --- Build the package. -------------------------------------------------------
if ! command -v dpkg-deb >/dev/null 2>&1; then
    echo "error: dpkg-deb not found on PATH (install dpkg-dev)" >&2
    exit 2
fi
deb_path="$out_dir/${FOTELLA_DEB_PKG_NAME}_${FOTELLA_VERSION}_amd64.deb"
echo "==> building $deb_path"
rm -f "$deb_path"
dpkg-deb --root-owner-group --build "$deb_root" "$deb_path"
echo "==> built $deb_path"
