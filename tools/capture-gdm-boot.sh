#!/bin/bash
set -euo pipefail
umask 077

monitor=${1:-}
outcome=${2:-}
if (( $# != 2 || EUID == 0 )) ||
    [[ "$monitor" != apagado_al_encender && "$monitor" != encendido_al_encender ]] ||
    [[ "$outcome" != PANTALLA_NEGRA && "$outcome" != ESCRITORIO_OK ]]; then
    printf 'Usage as the desktop user: %s {apagado_al_encender|encendido_al_encender} {PANTALLA_NEGRA|ESCRITORIO_OK}\n' "$0" >&2
    exit 2
fi

sudo -v
boot_id=$(cat /proc/sys/kernel/random/boot_id)
boot_epoch=$(awk '$1 == "btime" { print $2 }' /proc/stat)
kernel=$(uname -r)
store="$HOME/data/blackbox/pantalla-negra"
mkdir -p -- "$store"
exec 9>"$store/.capture.lock"
flock 9
capture=$(mktemp -d "$store/$boot_id.XXXXXX")
printf 'Capture directory: %s\n' "$capture"

xorg=ausente
copy_xorg_logs() {
    local source=$1 directory=$2 name
    shift 2
    if ! "$@" test -d "$directory"; then
        return 0
    fi
    "$@" find "$directory" -maxdepth 1 -type f \
        \( -name 'Xorg.*.log' -o -name 'Xorg.*.log.old' \) \
        -newermt "@$boot_epoch" -size +0c -printf '%f\0' > "$capture/.xorg-files"
    while IFS= read -r -d '' name; do
        "$@" cat -- "$directory/$name" > "$capture/$source-$name"
        if [[ -s "$capture/$source-$name" ]]; then
            xorg=presente
        fi
    done < "$capture/.xorg-files"
    rm -- "$capture/.xorg-files"
}

copy_xorg_logs user "$HOME/.local/share/xorg"
gdm_home=$(getent passwd gdm | cut -d: -f6)
copy_xorg_logs gdm "$gdm_home/.local/share/xorg" sudo -n
copy_xorg_logs system /var/log sudo -n

read_journal() {
    # journalctl needs the ID attached with "=" and without hyphens.
    sudo -n journalctl --boot="${boot_id//-/}" --output short-monotonic --no-pager "$@"
}
read_journal --dmesg > "$capture/kernel.journal"
read_journal --unit gdm.service > "$capture/gdm.journal"
read_journal _COMM=Xorg > "$capture/xorg.journal"

simpledrm=indeterminado
if grep -q 'Initialized simpledrm ' "$capture/kernel.journal"; then
    simpledrm=si
elif grep -q 'kernel: Linux version ' "$capture/kernel.journal"; then
    simpledrm=no
fi
wait_status=$(awk '
    /: DRM_WAIT_READY \/dev\/dri\/card[0-9]+$/ { status = "lista" }
    /: DRM_WAIT_TIMEOUT / { status = "agotada" }
    END { print (status == "" ? "sin_marca" : status) }
' "$capture/gdm.journal")

record=$(mktemp "$store/.arranques.XXXXXX")
trap 'rm -f -- "$record"' EXIT
if [[ -f "$store/arranques.txt" ]]; then
    awk -v boot="boot_id=$boot_id" '$1 != boot' "$store/arranques.txt" > "$record"
fi
printf 'boot_id=%s kernel=%s monitor=%s simpledrm=%s resultado=%s espera=%s xorg=%s captura=%s\n' \
    "$boot_id" "$kernel" "$monitor" "$simpledrm" "$outcome" "$wait_status" "$xorg" "${capture##*/}" | tee -a "$record"
mv -T -- "$record" "$store/arranques.txt"
if [[ "$xorg" == ausente ]]; then
    printf 'No Xorg log file from this boot was found; the journals were retained.\n' >&2
    exit 1
fi
