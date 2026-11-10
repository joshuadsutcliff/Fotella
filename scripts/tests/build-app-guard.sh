#!/usr/bin/env bash
# Test for the WI-42 route C guard in scripts/build-app.sh.
# Uses a fake uname and a fake cargo on PATH, so it builds nothing and runs on any host.
# Usage: bash scripts/tests/build-app-guard.sh
set -uo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir "$work/bin"
cat > "$work/bin/cargo" <<'STUB'
#!/usr/bin/env bash
echo called >> "$CARGO_STUB_LOG"
exit 0
STUB
cat > "$work/bin/uname" <<'STUB'
#!/usr/bin/env bash
echo "$UNAME_STUB"
STUB
chmod +x "$work/bin/cargo" "$work/bin/uname"

fails=0
# run_case NAME EXPECT(block|pass) UNAME [VAR=VALUE ...]
run_case() {
    local name="$1" expect="$2" un="$3"
    shift 3
    : > "$work/cargo.log"
    local out rc
    out="$(env -u RUSTFLAGS -u CARGO_ENCODED_RUSTFLAGS -u CARGO_BUILD_TARGET \
        PATH="$work/bin:$PATH" UNAME_STUB="$un" CARGO_STUB_LOG="$work/cargo.log" \
        CARGO_TARGET_DIR="$work/target" "$@" \
        bash "$root/scripts/build-app.sh" --release 2>&1)"
    rc=$?
    local calls
    calls="$(wc -l < "$work/cargo.log" | tr -d ' ')"
    local ok=1
    if [[ "$expect" == block ]]
    then
        [[ $rc -ne 0 && "$calls" == 0 ]] || ok=0
        if [[ -n "${NAMES:-}" ]]
        then
            grep -q "$NAMES" <<<"$out" || ok=0
        fi
    else
        [[ "$calls" -gt 0 ]] || ok=0
        ! grep -q 'is set. Cargo reads it' <<<"$out" || ok=0
    fi
    if [[ $ok -eq 1 ]]
    then
        echo "PASS $name"
    else
        echo "FAIL $name (rc=$rc cargo_calls=$calls)"
        echo "$out" | sed 's/^/    /'
        fails=$((fails+1))
    fi
}

NAMES=RUSTFLAGS      run_case windows-RUSTFLAGS-blocked        block MINGW64_NT-10.0 RUSTFLAGS='-C debuginfo=0'
NAMES=CARGO_ENCODED_RUSTFLAGS run_case windows-ENCODED-blocked block MSYS_NT-10.0 CARGO_ENCODED_RUSTFLAGS='-Cdebuginfo=0'
NAMES=RUSTFLAGS      run_case windows-empty-RUSTFLAGS-blocked  block MINGW64_NT-10.0 RUSTFLAGS=
NAMES=RUSTFLAGS      run_case cross-msvc-target-blocked        block Darwin RUSTFLAGS='-C debuginfo=0' CARGO_BUILD_TARGET=x86_64-pc-windows-msvc
run_case windows-clean-passes        pass MINGW64_NT-10.0
run_case macos-RUSTFLAGS-unaffected  pass Darwin RUSTFLAGS='-C debuginfo=0'
run_case linux-ENCODED-unaffected    pass Linux CARGO_ENCODED_RUSTFLAGS='-Cdebuginfo=0'

if [[ $fails -ne 0 ]]
then
    echo "build-app-guard: $fails failed"
    exit 1
fi
echo "build-app-guard: all passed"
