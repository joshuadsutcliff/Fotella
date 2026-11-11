#!/usr/bin/env bash
# The crate status gate (plan WI-21).
#
# Reads docs/crate-status.toml and the normal dependency closure of the
# fotella-app binary:
#   cargo tree -p fotella-app -e normal --prefix none --target all
# Fails (exit 1) when:
#   - a "shipped" crate is absent from the closure,
#   - a "reserved" crate is present in the closure,
#   - a workspace crate under crates/ is not listed in the status file,
#   - the status file lists a crate that is not in the workspace, or
#   - a status value is neither "shipped" nor "reserved".
# Exit 2 when the status file or cargo tree cannot be read.
#
# --target all makes a crate behind a platform cfg count on every host.

set -u

root="$(cd "$(dirname "$0")/.." && pwd)"
status_file="$root/docs/crate-status.toml"

if [ ! -r "$status_file" ]; then
    echo "FAIL cannot read $status_file"
    exit 2
fi

if ! tree="$(cd "$root" && cargo tree -p fotella-app -e normal --prefix none --target all 2>&1)"; then
    echo "FAIL cargo tree -p fotella-app failed:"
    echo "$tree" | tail -n 20
    exit 2
fi
closure="$(printf '%s\n' "$tree" | grep -oE '^fotella-[a-z0-9-]+' | sort -u)"

# Workspace crates: the package name of every crates/*/Cargo.toml.
workspace="$(for manifest in "$root"/crates/*/Cargo.toml; do
    tr -d '\r' < "$manifest" | sed -nE 's/^name[[:space:]]*=[[:space:]]*"([^"]+)".*/\1/p' | head -n 1
done | sort -u)"

# Status entries: `name = "value"` lines inside [crates].
entries="$(awk '
    { sub(/\r$/, "") }
    /^\[/ { in_crates = ($0 == "[crates]"); next }
    in_crates && /^[[:space:]]*fotella-[a-z0-9-]+[[:space:]]*=/ {
        line = $0
        sub(/[[:space:]]*#.*/, "", line)
        split(line, kv, "=")
        name = kv[1]; value = kv[2]
        gsub(/[[:space:]"]/, "", name); gsub(/[[:space:]"]/, "", value)
        print name, value
    }
' "$status_file")"

fail=0
listed=""
while read -r name value; do
    [ -n "$name" ] || continue
    listed="$listed $name"
    in_closure=0
    if printf '%s\n' "$closure" | grep -qx "$name"; then in_closure=1; fi
    in_workspace=0
    if printf '%s\n' "$workspace" | grep -qx "$name"; then in_workspace=1; fi
    if [ "$in_workspace" -eq 0 ]; then
        echo "FAIL $name is listed but is not a workspace crate"
        fail=1
        continue
    fi
    case "$value" in
        shipped)
            if [ "$in_closure" -eq 1 ]; then
                echo "ok   $name shipped, in the fotella-app closure"
            else
                echo "FAIL $name is shipped but absent from the fotella-app closure"
                fail=1
            fi
            ;;
        reserved)
            if [ "$in_closure" -eq 0 ]; then
                echo "ok   $name reserved, absent from the fotella-app closure"
            else
                echo "FAIL $name is reserved but present in the fotella-app closure"
                fail=1
            fi
            ;;
        *)
            echo "FAIL $name has status \"$value\", not shipped or reserved"
            fail=1
            ;;
    esac
done <<EOF
$entries
EOF

for name in $workspace; do
    case " $listed " in
        *" $name "*) ;;
        *)
            echo "FAIL $name is a workspace crate with no entry in docs/crate-status.toml"
            fail=1
            ;;
    esac
done

count="$(printf '%s\n' "$workspace" | grep -c .)"
if [ "$fail" -ne 0 ]; then
    echo "crate reachability: FAIL ($count workspace crates)"
    exit 1
fi
echo "crate reachability: PASS ($count workspace crates)"
exit 0
