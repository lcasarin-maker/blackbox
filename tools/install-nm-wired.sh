#!/usr/bin/env bash
set -euo pipefail

revert=0
dry_run=0
for arg in "$@"; do
    case "$arg" in
        --revert) revert=1 ;;
        --dry-run) dry_run=1 ;;
        *) printf 'Unknown option: %s\n' "$arg" >&2; exit 2 ;;
    esac
done

if (( ! dry_run && EUID != 0 )); then
    printf 'Root is required: sudo %s %s\n' "$0" "$*" >&2
    exit 1
fi

run() {
    if (( dry_run )); then
        printf '  [dry-run] %s\n' "$*"
    else
        "$@"
    fi
}

cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
drop_in=/etc/NetworkManager/conf.d/90-enP7s7-no-assume.conf
if (( revert )); then
    run rm -f -- "$drop_in"
    echo 'NetworkManager wired configuration removed. The change takes effect at the next boot.'
else
    run install -D -m 0644 adopted/system-config/etc_NetworkManager_conf.d_90-enP7s7-no-assume.conf "$drop_in"
    echo 'NetworkManager wired configuration installed. The change takes effect at the next boot.'
fi
