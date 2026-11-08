#!/usr/bin/env bash
# Sourced helper: load packaging/bundle-identity.env WITHOUT executing it.
# The file has unquoted values containing spaces (FOTELLA_VENDOR=Joshua Sutcliff),
# so `. file` would try to run "Sutcliff" as a command. Each KEY=value line is
# split on the first '=' (the same rule the PowerShell consumers use).
# Usage: load_identity <path-to-bundle-identity.env>
load_identity() {
    local line key val
    while IFS= read -r line || [ -n "$line" ]; do
        case "$line" in ''|'#'*) continue ;; esac
        key="${line%%=*}"; val="${line#*=}"
        case "$key" in
            FOTELLA_[A-Z0-9_]*) printf -v "$key" '%s' "$val" ;;
        esac
    done < "$1"
}
