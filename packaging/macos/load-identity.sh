#!/usr/bin/env bash
# Sourced helper: load packaging/bundle-identity.env WITHOUT executing it.
# Each KEY=value line is split on the first '=' (the same rule the PowerShell
# consumers use) and one pair of surrounding double quotes is stripped, matching
# what `. file` yields for the quoted values.
# Usage: load_identity <path-to-bundle-identity.env>
load_identity() {
    local line key val
    while IFS= read -r line || [ -n "$line" ]; do
        case "$line" in ''|'#'*) continue ;; esac
        key="${line%%=*}"; val="${line#*=}"
        case "$val" in \"*\") val="${val#\"}"; val="${val%\"}" ;; esac
        case "$key" in
            FOTELLA_[A-Z0-9_]*) printf -v "$key" '%s' "$val" ;;
        esac
    done < "$1"
}
