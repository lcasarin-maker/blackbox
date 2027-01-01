#!/usr/bin/env bash
# Move bb-ultimo-aliento.service to the Rust capture daemon, or restore the previous writer.
# The task card FEATURE-ULTIMO-ALIENTO-RUST-ACTIVACION-01 documents limits and manual steps.
set -euo pipefail

usage() {
  printf '%s\n' \
    'usage: activate.sh                       activate, from the root of the integrated checkout' \
    '       activate.sh --rollback BACKUP_DIR restore the writer saved in BACKUP_DIR' \
    '       activate.sh --help' \
    'exit:  0 relief accredited; 1 only the rollback accredited; 2 rollback NOT accredited (act now);' \
    '       any other code: stopped before the relief, service untouched'
}

# Rehearsal seam: a path prefix, honoured only with the fixture marker. It changes no behaviour.
ROOT=${BB_ACTIVATE_ROOT:-}
UNIT=bb-ultimo-aliento.service
BIN=$ROOT/usr/local/bin/captura-observacion
LIVE=$ROOT/etc/systemd/system/$UNIT
STATE=$ROOT/run/bb-ultimo-aliento/estado_maquina.json
RING=$ROOT/var/lib/bb-ultimo-aliento/anillo.bin
BACKUPS=$ROOT/var/lib/blackbox
LOCK=$ROOT/run/bb-ultimo-aliento.activate.lock
ASK=$ROOT/run/bb-ultimo-aliento.activate.out
CAND=target/release/captura-observacion
NEW_UNIT=systemd/$UNIT
SELF=${BASH_SOURCE[0]}
PHASE=before GAP_FROM= SEEN= BACKUP= PID= SEQ= FAILED=

say() { printf '%s\n' "$*" >&2 || true; }
die() { say "stopped, service untouched: $*"; exit 3; }
secs() { printf -v "$1" '%d.%02d' $(($2 / 100)) $(($2 % 100)); } # secs VAR CENTISECONDS

# Monotonic clock in centiseconds. Wall-clock jumps cannot move a deadline.
now() { local up; read -r up _ < /proc/uptime; NOW=$((10#${up/./})); }

# window SECONDS STEP FLOOR: one deadline; each command gets at most STEP and, after the deadline, still FLOOR.
window() { now; DEADLINE=$((NOW + $1 * 100)) STEP_CS=$(($2 * 100)) FLOOR_CS=$(($3 * 100)); }

bounded() {
  local left t
  now
  left=$((DEADLINE - NOW))
  ((left <= STEP_CS)) || left=$STEP_CS
  ((left >= FLOOR_CS)) || left=$FLOOR_CS
  ((left > 0)) || return 124
  secs t "$left"
  # Background process group: without a terminal on stdin nothing there can stop to ask.
  # Only commands that change files inherit the lock (fd 9): one that outlives a killed run still holds it,
  # so no --rollback starts before that write ends. Everything else, services included, never gets it.
  case $1 in
    install | mv | rm | cp | mkdir | mktemp | chmod) timeout -s KILL "$t" "$@" < /dev/null ;;
    *) timeout -s KILL "$t" "$@" < /dev/null 9>&- ;;
  esac
}

# ask VAR COMMAND...: run it bounded; VAR gets the first line of its output.
# This script uses no command substitution: bash 5.2 can spin forever when a trapped signal lands inside one.
ask() {
  local into=$1
  shift
  bounded "$@" > "$ASK" || return 1
  read -r "$into" < "$ASK"
}

main_pid() { ask PID systemctl show -p MainPID --value "$UNIT"; }
exe_of() { ask "$1" readlink "/proc/$2/exe"; }

# VAR gets "PID SEQ" of a fresh stamp.
stamp() {
  ask "$1" python3 -I -c 'import json, sys, time
with open(sys.argv[1]) as source:
    state = json.load(source)
if state["formato"] != "bb-estado-maquina/1" or abs(time.time() - state["ts"]) > 5:
    sys.exit("stale or foreign stamp")
print(int(state["pid"]), int(state["ultima"]["seq"]))' "$STATE"
}

# observe EXE: sets PID and SEQ when the service runs EXE and the fresh stamp is its own.
observe() {
  local exe out
  main_pid || return 1
  [[ $PID =~ ^[1-9][0-9]*$ ]] || return 1
  exe_of exe "$PID" || return 1
  [ "$exe" = "$1" ] || return 1
  stamp out || return 1
  [ "${out% *}" = "$PID" ] || return 1
  SEQ=${out#* }
}

# still EXE: the unit is active and its main process and executable are still the sampled ones.
still() {
  local sample=$PID state exe
  ask state systemctl is-active "$UNIT" && [ "$state" = active ] && main_pid && [ "$PID" = "$sample" ] &&
    exe_of exe "$PID" && [ "$exe" = "$1" ]
}

# accept EXE MIN_SEQ: true when EXE shows an advancing sequence above MIN_SEQ, all checks done before the deadline.
# A writer may publish a stamp and exit, so it is checked again after the second one. SEEN is when its first
# sample was observed.
accept() {
  local who= first=
  while now && ((NOW < DEADLINE)); do
    if observe "$1" && ((SEQ > $2)); then
      if [ "$PID" != "$who" ]; then
        who=$PID first=$SEQ
        now
        SEEN=$NOW
      elif ((SEQ > first)) && still "$1"; then
        now
        # Explicit codes: inside a signal trap, a bare `return` yields the status from before the trap.
        ((NOW < DEADLINE)) && return 0
        return 1
      fi
    fi
    bounded sleep 0.2
  done
  return 1
}

# digest VAR FILE
digest() {
  local line
  ask line sha256sum -- "$2" || return 1
  printf -v "$1" '%s' "${line%% *}"
}

# intact FILE SHA: the backup is still the one that was recorded.
intact() {
  local sha
  [ -s "$1" ] || return 1
  digest sha "$1" || return 1
  [ "$sha" = "$2" ]
}

# put SRC DST MODE: copy beside DST, check the copy by content, rename it over DST.
put() {
  bounded install -o root -g root -m "$3" "$1" "$2.activate-tmp" && bounded cmp -s "$1" "$2.activate-tmp" &&
    bounded mv -f "$2.activate-tmp" "$2"
}

load_record() {
  local key value
  BACKUP=$1 UNIT_SHA= BIN_SHA= OLD_EXE=
  while IFS='=' read -r key value; do
    case $key in
      unit_sha) UNIT_SHA=$value ;;
      bin_sha) BIN_SHA=$value ;;
      old_exe) OLD_EXE=$value ;;
    esac
  done < "$BACKUP/record" || return 1
  [[ $UNIT_SHA =~ ^[0-9a-f]{64}$ && $BIN_SHA =~ ^([0-9a-f]{64}|absent)$ && $OLD_EXE == /* ]]
}

# Complete copies of what the relief replaces, checked by content, plus the record that --rollback reads.
backup() {
  local files running=$BIN
  bounded mkdir -p "$BACKUPS" || die "cannot create $BACKUPS"
  ask BACKUP mktemp -d "$BACKUPS/ultimo-aliento.XXXXXX" || die "cannot create the backup directory"
  bounded chmod 0755 "$BACKUP" || die "cannot open the backup directory for reading"
  bounded cp -pL -- "$LIVE" "$BACKUP/unit" || die "cannot copy the live unit"
  [ -s "$BACKUP/unit" ] && bounded cmp -s "$LIVE" "$BACKUP/unit" || die "the unit copy differs or is empty"
  digest UNIT_SHA "$BACKUP/unit" || die "cannot read the unit copy"
  BIN_SHA=absent
  files=("$BACKUP/unit")
  # When the writer runs BIN, save what is running: the file at that path may already be another one.
  [ "$OLD_EXE" != "$BIN" ] || running=/proc/$PID/exe
  if [ "$OLD_EXE" = "$BIN" ] || [ -e "$BIN" ]; then
    bounded cp -pL -- "$running" "$BACKUP/bin" || die "cannot copy the installed binary"
    [ -s "$BACKUP/bin" ] && bounded cmp -s "$running" "$BACKUP/bin" || die "the binary copy differs or is empty"
    digest BIN_SHA "$BACKUP/bin" || die "cannot read the binary copy"
    files+=("$BACKUP/bin")
  fi
  printf 'unit_sha=%s\nbin_sha=%s\nold_exe=%s\n' "$UNIT_SHA" "$BIN_SHA" "$OLD_EXE" > "$BACKUP/record" ||
    die "cannot write the rollback record"
  load_record "$BACKUP" || die "the rollback record does not read back"
  # A fixed place to find the backup after a kill or a power cut.
  printf '%s\n' "$BACKUP" > "$BACKUPS/ultimo-aliento-last-backup" || die "cannot record where the backup is"
  files+=("$BACKUP/record" "$BACKUPS/ultimo-aliento-last-backup" "$BACKUP" "$BACKUPS")
  bounded sync "${files[@]}" || die "cannot flush the backup to disk"
}

restore_unit() {
  intact "$BACKUP/unit" "$UNIT_SHA" && put "$BACKUP/unit" "$LIVE" 0644
}

restore_binary() {
  if [ "$BIN_SHA" = absent ]; then
    bounded rm -f -- "$BIN"
  else
    intact "$BACKUP/bin" "$BIN_SHA" && put "$BACKUP/bin" "$BIN" 0755
  fi
}

restored_files() {
  intact "$BACKUP/unit" "$UNIT_SHA" && bounded cmp -s "$BACKUP/unit" "$LIVE" || return 1
  if [ "$BIN_SHA" = absent ]; then
    [ ! -e "$BIN" ] && [ ! -L "$BIN" ]
  else
    intact "$BACKUP/bin" "$BIN_SHA" && bounded cmp -s "$BACKUP/bin" "$BIN"
  fi
}

note() {
  say "rollback: could not $1"
  FAILED="$FAILED [$1]"
}

# The outcome also goes next to the backup: a hung-up terminal shows nothing.
report() {
  say "$1"
  printf '%s\n' "$1" > "$BACKUP/outcome" || say "cannot write $BACKUP/outcome"
}

manual_steps() {
  say '################################################################'
  report "ROLLBACK NOT ACCREDITED: capture may be stopped. Failed steps:${FAILED:- none, verification failed}"
  say "Check the copies first and stop if a sha256 differs:"
  say "  sha256sum $BACKUP/unit   # $UNIT_SHA"
  [ "$BIN_SHA" = absent ] || say "  sha256sum $BACKUP/bin    # $BIN_SHA"
  say "Then run:"
  say "  sudo install -o root -g root -m 0644 $BACKUP/unit $LIVE"
  if [ "$BIN_SHA" = absent ]; then
    say "  sudo rm -f $BIN"
  else
    say "  sudo install -o root -g root -m 0755 $BACKUP/bin $BIN"
  fi
  say "  sudo systemctl daemon-reload"
  say "  sudo systemctl reset-failed $UNIT"
  say "  sudo systemctl restart $UNIT"
  say "Recovered only if two readings, a few seconds apart, both show all of this:"
  say "  systemctl is-active $UNIT                   # active"
  say "  systemctl show -p MainPID --value $UNIT     # PID: the same PID both times"
  say "  sudo readlink /proc/PID/exe                 # $OLD_EXE"
  say "  python3 tools/ultimo_aliento.py --estado    # rc 0, estado.pid = PID, estado.ultima.seq higher the second time"
  say "or retry: bash $SELF --rollback $BACKUP"
  say '################################################################'
}

# Every step is attempted, whatever failed before; only the final check decides. It never reads candidate state.
# Exits 1 (accredited) or 2.
finish_rollback() {
  local reloaded=1 gap
  trap '' INT TERM HUP PIPE
  PHASE=rollback
  set +e
  say "rolling back to the previous writer"
  window 20 8 2
  [ -n "$GAP_FROM" ] || GAP_FROM=$NOW
  restore_unit || note "restore the unit"
  restore_binary || note "restore the binary"
  bounded systemctl daemon-reload || { reloaded=0; note "reload systemd"; }
  bounded systemctl reset-failed "$UNIT" || note "clear the start limit"
  bounded systemctl restart "$UNIT" || note "restart the service"
  if [ "$reloaded" = 1 ] && restored_files && accept "$OLD_EXE" -1; then
    PHASE=done
    secs gap $((SEEN - GAP_FROM))
    report "ROLLBACK ACCREDITED: previous writer running, PID $PID; total capture gap $gap s\
 (monotonic, upper bound)${FAILED:+; steps that failed:$FAILED}"
    exit 1
  fi
  PHASE=done
  now
  manual_steps
  secs gap $((NOW - GAP_FROM))
  say "capture gap not closed after $gap s"
  exit 2
}

# Informative only: wall-clock timestamps can jump, so this neither accepts nor rejects.
civil_gap() {
  window 5 5 0
  bounded python3 -I -B -c 'import sys
sys.path.insert(0, "tools")
from ultimo_aliento import leer_anillo
rows = leer_anillo(sys.argv[1])["registros"]
start = max(i for i, r in enumerate(rows) if r.get("evento") == "arranque" and r.get("pid") == int(sys.argv[2]))
before = [r for r in rows[:start] if r.get("tipo") == "muestra"][-1]
after = [r for r in rows[start:] if r.get("tipo") == "muestra"][0]
seconds = after["ts"] - before["ts"]
print(f"ring wall-clock difference: {seconds:.2f} s" + (" (negative: the clock moved back)" if seconds < 0 else ""))
' "$RING" "$1" || say "ring wall-clock difference: unavailable"
}

# Nothing changes until the backup is complete.
relief() {
  local exe state old_pid old_seq gap existed=yes
  window 60 10 0
  [ -f "$LIVE" ] && [ ! -L "$LIVE" ] || die "the live unit is not a regular file"
  [ ! -L "$BIN" ] && { [ ! -e "$BIN" ] || [ -f "$BIN" ]; } || die "$BIN is not a regular file"
  ask state systemctl is-active "$UNIT" || die "cannot confirm that the service is active"
  [ "$state" = active ] || die "the service is not active"
  main_pid || die "cannot read the main PID"
  exe_of exe "$PID" || die "cannot read the running executable"
  OLD_EXE=${exe% (deleted)}
  observe "$exe" || die "the running writer's stamp is missing, stale or not its own"
  old_pid=$PID old_seq=$SEQ
  backup
  [ "$BIN_SHA" != absent ] || existed=no
  say "backup: $BACKUP (binary existed before: $existed)"
  say "if this run is killed: bash $SELF --rollback $BACKUP"

  PHASE=relief
  set +e
  trap finish_rollback INT TERM HUP
  trap '' PIPE
  window 30 10 0
  put "$CAND" "$BIN" 0755 && put "$NEW_UNIT" "$LIVE" 0644 &&
    bounded systemctl daemon-reload || { say "could not stage the candidate"; finish_rollback; }

  window 10 10 0 # the single relief deadline, taken just before the previous writer is stopped
  GAP_FROM=$NOW
  bounded systemctl restart "$UNIT" && accept "$BIN" "$old_seq" && [ "$PID" != "$old_pid" ] ||
    { say "candidate REJECTED"; finish_rollback; }
  trap '' INT TERM HUP
  PHASE=done
  secs gap $((SEEN - GAP_FROM))
  report "relief accepted: PID $PID, sequence $SEQ; capture gap $gap s (monotonic, upper bound)"
  civil_gap "$PID"
  exit 0
}

as_user() { sudo -u "$SUDO_USER" -H "$@"; }

# Everything that can fail without touching the service. The build and the candidate run as the invoking user.
prepare() {
  local help unit
  [ -n "${SUDO_USER-}" ] && [ -n "${BUILD_PATH-}" ] || die "start it as your own user; it elevates by itself"
  [ -f "$NEW_UNIT" ] || die "run this from the root of the integrated checkout"
  as_user env "PATH=$BUILD_PATH" CARGO_BUILD_JOBS=4 cargo build --release --locked --target-dir target \
    --bin captura-observacion 9>&- || die "the build failed"
  window 60 30 0
  ask help sudo -u "$SUDO_USER" -H "$CAND" --help || die "the candidate binary does not run"
  [[ $help == *--demonio* ]] || die "the candidate binary has no daemon mode"
  [ -r "$NEW_UNIT" ] || die "cannot read the candidate unit"
  IFS= read -r -d '' unit < "$NEW_UNIT" || true # reads to the end of file, which is not a NUL
  [[ $unit == *$'\nExecStart=/usr/local/bin/captura-observacion --demonio\n'* ]] ||
    die "the candidate unit does not run the daemon"
  # The installed path may not exist yet, so a copy that points at the built binary is what gets verified.
  printf '%s\n' "${unit//\/usr\/local\/bin\/captura-observacion/$PWD/$CAND}" > "target/$UNIT" ||
    die "cannot write the unit copy"
  bounded systemd-analyze verify "target/$UNIT" || die "the candidate unit does not verify"
}

# One privileged process does everything, so a lost terminal or an expired sudo ticket cannot strand the relief.
elevate() {
  [ "$EUID" != 0 ] || die "start it as your own user, not as root"
  sudo -v || die "sudo authentication failed"
  sudo -n true || die "sudo needs a password again"
  exec sudo -n env "BB_ACTIVATE_ROOT=$ROOT" "BUILD_PATH=$PATH" "$BASH" "$SELF" --as-root "$@"
}

# Taken before the first check and held until the process ends, rollback included.
lock() {
  [ -w "${LIVE%/*}" ] && [ -w "${BIN%/*}" ] || die "this phase needs root"
  exec 9> "$LOCK" || die "cannot open the lock $LOCK"
  flock -n 9 || die "another activation or rollback is running, or a write of a killed run is still pending:\
 repeat in a few seconds"
}

on_exit() {
  local rc=$?
  trap - EXIT
  case $PHASE in
    before) exit 3 ;;
    relief) finish_rollback ;;
    rollback) manual_steps; exit 2 ;;
    *) exit "$rc" ;;
  esac
}

case "$#:${1-}" in
  1:-h | 1:--help) usage; exit 0 ;;
  0: | 2:--rollback | 2:--as-root | 3:--as-root) ;;
  *) usage >&2; exit 64 ;;
esac
trap on_exit EXIT
trap 'die interrupted' INT TERM HUP
marker=$ROOT/.bb-activation-fixture mark=
if [ -n "$ROOT" ]; then
  [ ! -f "$marker" ] || read -r mark < "$marker" || true
  [ "$mark" = bb-activation-fixture ] || die "BB_ACTIVATE_ROOT is only for marked rehearsal fixtures"
fi

case "$#:${1-}:${2-}" in
  0::) elevate relief ;;
  2:--rollback:*) elevate rollback "$2" ;;
  2:--as-root:relief)
    lock
    prepare
    relief
    ;;
  3:--as-root:rollback)
    lock
    window 10 10 0
    load_record "$3" || die "no usable rollback record in $3"
    finish_rollback
    ;;
  *) die "unknown phase" ;;
esac
