#!/usr/bin/env bash
set -euo pipefail
LIMIT_S=10
UNIT=bb-ultimo-aliento.service
BIN=/usr/local/bin/captura-observacion
LIVE=/etc/systemd/system/$UNIT
STATE=/run/bb-ultimo-aliento/estado_maquina.json

field() { python3 -c 'import json, sys
value = json.load(open(sys.argv[1]))
for key in sys.argv[2].split("."):
    value = value[key]
print(value)' "$STATE" "$1"; }
main_pid() { systemctl show -p MainPID --value "$UNIT"; }

# $1 expected executable, $2 PID before, $3 sequence before. The relief holds only if the new writer is that
# executable, the stamp is its own and the sequence advances.
accept() {
  local end=$((SECONDS + LIMIT_S)) pid seq
  while [ "$SECONDS" -lt "$end" ]; do
    sleep 1
    pid=$(main_pid)
    [ "$pid" != 0 ] && [ "$pid" != "$2" ] || continue
    [ "$(sudo readlink "/proc/$pid/exe")" = "$1" ] || continue
    [ "$(field pid)" = "$pid" ] || continue
    seq=$(field ultima.seq)
    [ "$seq" -gt "$3" ] || continue
    sleep 2
    [ "$(field ultima.seq)" -gt "$seq" ] && [ "$(main_pid)" = "$pid" ] &&
      python3 tools/ultimo_aliento.py --estado >/dev/null && return 0
  done
  return 1
}

# Time between the last sample before the new daemon's start event and its first one, read from the ring.
gap() {
  python3 tools/ultimo_aliento.py --volcar 2>/dev/null | python3 -c 'import json, sys
rows = [json.loads(line) for line in sys.stdin]
start = max(i for i, r in enumerate(rows) if r.get("evento") == "arranque" and r["pid"] == int(sys.argv[1]))
before = [r for r in rows[:start] if r["tipo"] == "muestra"][-1]
after = [r for r in rows[start:] if r["tipo"] == "muestra"][0]
seconds = after["ts"] - before["ts"]
print(f"capture gap: {seconds:.2f} s")
sys.exit(seconds > float(sys.argv[2]))' "$1" "$LIMIT_S"
}

# 1. Check binary and unit before replacing anything.
CARGO_BUILD_JOBS=4 cargo build --release --locked --bin captura-observacion
target/release/captura-observacion --help >/dev/null
sudo -v
[ "$(systemctl is-active "$UNIT")" = active ]
python3 tools/ultimo_aliento.py --estado >/dev/null
sudo mkdir -p /var/lib/blackbox
BACKUP=$(sudo mktemp -d /var/lib/blackbox/ultimo-aliento.XXXXXX)     # a new directory per attempt
sudo cp -a "$LIVE" "$BACKUP/unit"
if sudo test -e "$BIN"; then sudo cp -a "$BIN" "$BACKUP/bin"; fi
echo "backup: $BACKUP"
sudo install -o root -g root -m 0755 target/release/captura-observacion "$BIN"   # the running unit does not use it yet
cmp target/release/captura-observacion "$BIN"
sudo systemd-analyze verify "systemd/$UNIT"

rollback() {
  sudo install -o root -g root -m 0644 "$BACKUP/unit" "$LIVE"
  if sudo test -e "$BACKUP/bin"; then sudo install -o root -g root -m 0755 "$BACKUP/bin" "$BIN"; fi
  sudo systemctl daemon-reload
  sudo systemctl restart "$UNIT"
}

# 2. Relief.
OLD_PID=$(main_pid)
OLD_EXE=$(sudo readlink "/proc/$OLD_PID/exe")
OLD_SEQ=$(field ultima.seq)
if sudo install -o root -g root -m 0644 "systemd/$UNIT" "$LIVE" && sudo systemctl daemon-reload &&
   sudo systemctl restart "$UNIT" && accept "$BIN" "$OLD_PID" "$OLD_SEQ" && gap "$(main_pid)"; then
  echo "relief accepted: PID $(main_pid), sequence $(field ultima.seq)"
else
  echo "relief REJECTED, rolling back" >&2
  BAD_PID=$(main_pid)
  BAD_SEQ=$(field ultima.seq)
  rollback
  accept "$OLD_EXE" "$BAD_PID" "$BAD_SEQ" || { echo "ROLLBACK NOT ACCEPTED: journalctl -u $UNIT" >&2; exit 2; }
  exit 1
fi
