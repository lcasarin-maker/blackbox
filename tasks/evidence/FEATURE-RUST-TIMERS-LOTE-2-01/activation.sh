#!/usr/bin/env bash
set -euo pipefail
units=(bb-huella bb-reloj-arranque bb-estado-externo bb-monitor-distros)
case "${1:-}" in
  activate)
    backup=$(mktemp -d "$HOME/.local/share/blackbox/respaldo-lote2-rust.XXXXXX")
    cp -p "$HOME/.local/bin/bb-ops" "$backup/bb-ops"
    cmp "$HOME/.local/bin/bb-ops" "$backup/bb-ops"
    for unit in "${units[@]}"; do
      cp -p "$HOME/.config/systemd/user/$unit.service" "$backup/$unit.service"
      cmp "$HOME/.config/systemd/user/$unit.service" "$backup/$unit.service"
    done
    printf 'respaldo: %s\n' "$backup"
    rm -f target/release/bb-ops
    CARGO_BUILD_JOBS=4 python3 "$HOME/projects/delfos/tools/heavy_job.py" cargo build --release --locked --bin bb-ops
    target/release/bb-ops --help
    install -m 755 target/release/bb-ops "$HOME/.local/bin/bb-ops"
    for unit in "${units[@]}"; do
      install -m 644 "systemd/$unit.service" "$HOME/.config/systemd/user/$unit.service"
    done
    systemctl --user daemon-reload
    echo activado
    ;;
  rollback)
    backup=${2:?backup path required}
    test -s "$backup/bb-ops"
    for unit in "${units[@]}"; do test -s "$backup/$unit.service"; done
    for unit in "${units[@]}"; do
      install -m 644 "$backup/$unit.service" "$HOME/.config/systemd/user/$unit.service"
      cmp "$backup/$unit.service" "$HOME/.config/systemd/user/$unit.service"
    done
    systemctl --user daemon-reload
    install -m 755 "$backup/bb-ops" "$HOME/.local/bin/bb-ops"
    cmp "$backup/bb-ops" "$HOME/.local/bin/bb-ops"
    echo restaurado
    ;;
  *) echo 'usage: activation.sh activate | rollback BACKUP' >&2; exit 2 ;;
esac
