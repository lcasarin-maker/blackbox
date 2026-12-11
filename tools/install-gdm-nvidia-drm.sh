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
drop_in=/etc/systemd/system/gdm.service.d/90-blackbox-nvidia-drm.conf
wait_script=/usr/local/bin/bb-wait-nvidia-drm.sh

if (( revert )); then
    run rm -f -- "$drop_in"
    run systemctl daemon-reload
    run rm -f -- "$wait_script"
    echo "GDM NVIDIA DRM wait removed."
else
    run install -D -m 0755 adopted/system-config/usr_local_bin_bb-wait-nvidia-drm.sh "$wait_script"
    run install -D -m 0644 adopted/system-config/etc_systemd_system_gdm.service.d_90-blackbox-nvidia-drm.conf "$drop_in"
    run systemctl daemon-reload
    echo "GDM NVIDIA DRM wait installed. It takes effect on the next GDM start."
fi
