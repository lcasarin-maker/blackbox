#!/bin/bash
set -eu

# ponytail: ceiling: 15 seconds of polling on the local seat; revisit if the journal shows repeated timeouts.
for ((remaining = 30; remaining >= 0; remaining--)); do
    for card in /sys/class/drm/card[0-9]*; do
        node="/dev/dri/${card##*/}"
        if [[ -c "$node" ]] && driver=$(readlink "$card/device/driver") && [[ "$driver" == */nvidia ]]; then
            printf 'DRM_WAIT_READY %s\n' "$node"
            exit 0
        fi
    done
    if (( remaining > 0 )); then
        sleep 0.5
    fi
done

printf 'DRM_WAIT_TIMEOUT NVIDIA DRM device did not appear within 15 seconds; continuing GDM startup.\n' >&2
