#!/usr/bin/env bash
# Activate one guard, or undo an attempt from its backup. Run from the integrated repository; see the task card.
#   activate.sh memavail|gpu|process
#   activate.sh --rollback <backup>
# Exit: 0 activation verified; 1 only the rollback verified; 2 rollback not verified; other: refused, nothing changed.
set -Eeuo pipefail
trap '' PIPE
STATE=$HOME/.local/share/blackbox
BIN=.local/bin/bb-watch
DROPIN=.config/systemd/user/bb-guardia-proceso.service.d/observar.conf
FG= # --foreground in the forward phase only, so that its outer deadline reaches every step
PATHS=() SUMS=() failed=0
refuse() { echo "$*" >&2; exit 3; }
# Every external step is bounded and does not inherit the lock. Outside the forward phase each one also gets its own
# process group, so terminal signals cannot cut a rollback step.
bounded() { local limit=$1; shift; timeout $FG --kill-after=5s "$limit" "$@" 9>&-; }
sc() { bounded 30s systemctl --user "$@"; }
unit_value() { bounded 15s systemctl --user show -p "$1" --value "$U"; }
# mode KEY: print it. mode KEY NEW ALLOWED...: write NEW only while the current value is one of ALLOWED.
mode() {
  bounded 10s python3 -I -c '
import json, os, pathlib, stat, sys, tempfile
p = pathlib.Path.home() / ".local/share/blackbox/interruptores.json"
fd = os.open(p, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW)
with os.fdopen(fd, "rb") as source:
    if not stat.S_ISREG(os.fstat(source.fileno()).st_mode): raise ValueError("switch is not a regular file")
    raw = source.read(1048577)
if len(raw) > 1048576: raise ValueError("switch exceeds size limit")
d = json.loads(raw)
key = sys.argv[1]
current = d["modos"].get(key, "off")
if len(sys.argv) == 2:
    print(current); raise SystemExit
if current not in sys.argv[3:]: sys.exit(f"switch {key} was changed by another process: {current}")
d["modos"][key] = sys.argv[2]
fd, tmp = tempfile.mkstemp(dir=p.parent, prefix=".interruptores.")
try:
    with os.fdopen(fd, "w") as f: f.write(json.dumps(d, indent=2) + "\n")
    os.chmod(tmp, p.stat().st_mode & 0o777)
    os.replace(tmp, p)
finally:
    if os.path.exists(tmp): os.unlink(tmp)
' "$@"
}
guard_vars() {
  case "$1" in
    memavail) K=memavail U=bb-vigilante-memavail.service OK=guardia_gpu OU=bb-guardia-gpu.service ;;
    gpu) K=guardia_gpu U=bb-guardia-gpu.service OK=memavail OU=bb-vigilante-memavail.service ;;
    process) K=process U=bb-guardia-proceso.service OK= OU= ;;
    *) return 1 ;;
  esac
  guard=$1
}
lock() {
  exec 9<"$STATE"
  flock -n 9 || refuse "another activation or rollback is running"
}
# Held, and by our descriptor: a fresh one cannot take it and ours still can.
lock_held() { ! (exec 9<"$STATE" && flock -n 9) && flock -n 9; }
sum_of() {
  [ -f "$1" ] && [ ! -L "$1" ] || return 1
  local out
  out=$(bounded 15s sha256sum -- "$1") || return 1
  echo "${out%% *}"
}
matches() { # <path> <sum|absent>
  if [ "$2" = absent ]; then [ ! -e "$1" ] && [ ! -L "$1" ]; return; fi
  local sum
  sum=$(sum_of "$1") && [ "$sum" = "$2" ]
}
backup() { # <path relative to HOME>...
  local path sum live
  bounded 10s mkdir -p "$HOME/scratch/delfos" || return 1
  B=$(bounded 10s mktemp -d "$HOME/scratch/delfos/rust-guardias-rollback.XXXXXX") || return 1
  live=$(bounded 15s sha256sum "/proc/$P/exe") || return 1
  live=${live%% *}
  bounded 15s cp -p "/proc/$P/exe" "$B/live" && matches "$B/live" "$live" || return 1
  [ "$(bounded 15s sha256sum "/proc/$P/exe" | cut -d" " -f1)" = "$live" ] || return 1
  printf 'guard %s\nmode %s\nexe %s\nexecsum %s\n' "$guard" "$previous" "$was_exe" "$live" > "$B/manifest" || return 1
  for path; do
    sum=absent
    if [ "$path" = "$BIN" ] && [ "$was_exe" = "$HOME/$BIN" ]; then
      bounded 10s mkdir -p "$B/before/${path%/*}" && bounded 15s cp -p "$B/live" "$B/before/$path" || return 1
      sum=$live
    elif [ -e "$HOME/$path" ] || [ -L "$HOME/$path" ]; then
      sum=$(sum_of "$HOME/$path") || { echo "not a regular file: $path" >&2; return 1; }
      bounded 10s mkdir -p "$B/before/${path%/*}" && bounded 15s cp -p "$HOME/$path" "$B/before/$path" || return 1
    fi
    printf 'file %s %s\n' "$sum" "$path" >> "$B/manifest" || return 1
  done
  echo end >> "$B/manifest" || return 1
  sum_of "$B/manifest" > "$B/manifest.sha256"
}
load() { # read and validate the manifest of backup $B
  local sum key value
  sum=$(sum_of "$B/manifest") && [ "$sum" = "$(bounded 5s cat "$B/manifest.sha256")" ] || return 1
  K= previous= was_exe= live= PATHS=() SUMS=()
  while read -r key value; do
    case "$key" in
      guard) guard_vars "$value" || return 1 ;;
      mode) previous=$value ;;
      exe) was_exe=$value ;;
      execsum) live=$value ;;
      file) SUMS+=("${value%% *}") PATHS+=("${value#* }") ;;
      end) [[ "$K/$previous" =~ ^(process/-|(memavail|guardia_gpu)/(actuar|observar|off))$ && "$live" =~ ^[[:xdigit:]]{64}$ ]]; return ;;
    esac
  done < "$B/manifest"
  return 1
}
verify_copies() {
  local i
  for i in "${!PATHS[@]}"; do
    [ "${SUMS[i]}" = absent ] || matches "$B/before/${PATHS[i]}" "${SUMS[i]}" || return 1
  done
}
# Only a file that the manifest declares absent is removed; an unusable copy leaves the destination alone.
restore_file() { # <sum|absent> <path relative to HOME>
  local tmp
  if [ "$1" = absent ]; then
    bounded 10s rm -f -- "$HOME/$2"
  elif matches "$B/before/$2" "$1"; then
    tmp=$(bounded 10s mktemp "$HOME/${2%/*}/.rollback.XXXXXX") || return 1
    bounded 15s cp -p -- "$B/before/$2" "$tmp" && matches "$tmp" "$1" &&
      bounded 10s mv -f -- "$tmp" "$HOME/$2" || { bounded 10s rm -f -- "$tmp"; return 1; }
  fi
  matches "$HOME/$2" "$1"
}
running() { # <executable>: the unit is active and its main process runs it; sets P
  local state exe
  state=$(unit_value ActiveState) && [ "$state" = active ] || return 1
  P=$(unit_value MainPID) && [[ "$P" =~ ^[1-9][0-9]*$ ]] || return 1
  exe=$(bounded 15s readlink "/proc/$P/exe") && [ "$exe" = "$1" ]
}
journal() { bounded 15s journalctl --user -b -u "$U" "_PID=$P" -o cat --no-pager; }
fail() { failed=1; echo "rollback: $*" >&2; }
manual() {
  local i
  echo "ROLLBACK NOT VERIFIED; backup: $B"
  echo "retry: bash $0 --rollback $B"
  echo "or by hand:"
  for i in "${!PATHS[@]}"; do
    if [ "${SUMS[i]}" = absent ]; then
      echo "  rm -f $HOME/${PATHS[i]}"
    else
      printf '  tmp=$(mktemp %q) && cp -p -- %q "$tmp" && cmp -s -- %q "$tmp" && mv -f -- "$tmp" %q\n' \
        "$HOME/${PATHS[i]%/*}/.rollback.XXXXXX" "$B/before/${PATHS[i]}" "$B/before/${PATHS[i]}" "$HOME/${PATHS[i]}"
    fi
  done
  echo "  systemctl --user daemon-reload && systemctl --user restart $U"
  [ "$K" = process ] ||
    echo "  in $STATE/interruptores.json keep at least one memory guard in actuar; restore $K to $previous only if the other guard remains active"
}
# Attempts every step, then reports whether all of them held. Runs from the manifest already in memory.
rollback() {
  set +e
  trap '' INT TERM HUP QUIT
  FG=
  local i current back=1 allowed other other_active
  if [ "$K" != process ]; then
    current=$(mode "$K") && other=$(mode "$OK") || { fail 'cannot read memory guard modes'; manual >&2; exit 2; }
    other_active=inactive; sc is-active --quiet "$OU" && other_active=active
    if [ "$current" = actuar ] && { [ "$other" != actuar ] || [ "$other_active" != active ]; }; then
      fail "last memory guard retained: $K=$current $OK=$other $OU=$other_active"; manual >&2; exit 2
    fi
  fi
  # Until the previous binary is back, the new one must not stay armed.
  if [ "$K" != process ] && ! matches "$HOME/$BIN" "${SUMS[0]}"; then
    current=$(mode "$K") || fail "cannot read switch $K"
    if [ "$current" = actuar ]; then
      [ -e "$B/armed" ] || fail "switch $K was changed by another process"
      mode "$K" observar actuar || fail "cannot disarm $K"
    fi
  fi
  for i in "${!PATHS[@]}"; do restore_file "${SUMS[i]}" "${PATHS[i]}" || fail "not restored: ${PATHS[i]}"; done
  sc daemon-reload || fail "daemon-reload failed"
  sc restart "$U" || fail "restart failed: $U"
  bounded 15s sleep 5
  matches "$HOME/$BIN" "${SUMS[0]}" && running "$was_exe" && [ "$(bounded 15s sha256sum "/proc/$P/exe" | cut -d" " -f1)" = "$live" ] || { back=0; fail "previous binary not verified in $U"; }
  if [ "$K" != process ]; then
    if [ "$back" = 1 ] || [ "$previous" != actuar ]; then
      allowed=(observar "$previous")
      [ ! -e "$B/armed" ] || allowed+=(actuar)
      mode "$K" "$previous" "${allowed[@]}" && [ "$(mode "$K")" = "$previous" ] || fail "switch $K not restored"
    else
      current=$(mode "$K")
      [ "$current" != actuar ] || mode "$K" observar actuar # second try if the first disarm failed
      fail "switch $K not re-armed; it reads $(mode "$K")"
    fi
  fi
  if [ "$failed" = 0 ]; then echo "rollback verified; backup: $B" >&2; exit 1; fi
  manual >&2
  exit 2
}
other_still_acts() {
  other=$(mode "$OK")
  [ "$other" = actuar ] || { echo "other guard switch changed during observation: $OK is $other" >&2; exit 1; }
}
# Runs as a child under the outer deadline. Any failure ends it; the parent, which holds the lock, rolls back.
forward() {
  load
  if [ "$K" = process ]; then
    bounded 10s mkdir -p "$HOME/${DROPIN%/*}"
    printf '[Service]\nEnvironment=BB_GUARDIA_DRY_RUN=1\n' > "$HOME/$DROPIN"
  else
    mode "$K" observar "$previous"
  fi
  bounded 15s install -m 0755 target/release/bb-watch "$HOME/$BIN"
  bounded 15s install -m 0644 "systemd/$U" "$HOME/.config/systemd/user/"
  sc daemon-reload
  sc restart "$U"
  if [ "$K" = process ]; then bounded 190s sleep 180; else bounded 70s sleep 60; fi
  running "$HOME/$BIN"
  restarts=$(unit_value NRestarts)
  [ "$restarts" = 0 ]
  log=$(journal)
  [[ "$log" != *'invalid switch'* && "$log" != *NOT_COLLECTED* && "$log" != *fallback* ]]
  [ "$K" = guardia_gpu ] || [[ "$log" == *'from data/procesos_protegidos.json'* ]]
  case "$K" in
    memavail)
      [[ "$log" == *'armed: mode=observar'* && "$log" == *'mem_avail_kib=Some('* && "$log" == *'psi_full=Some('* ]]
      [[ "$log" == *'unread=Some(0)'* && "$log" == *'ranks: the data file'* ]]
      [[ "$log" =~ ' eligible=Some('([1-9][0-9]*)')' ]]
      [[ "$log" == *" eligible_readable=Some(${BASH_REMATCH[1]})"* ]]
      ;;
    guardia_gpu)
      [[ "$log" == *'armed: mode=observar'* && "$log" == *'mem_avail_kib=Some('* && "$log" == *'missing=[]'* ]]
      [[ "$log" =~ containers=[1-9][0-9]* ]]
      ;;
    process)
      [[ "$log" == *'armado:'* && "$log" == *DRY-RUN* && "$log" != *'telemetry lost'* && "$log" != *'sample discarded'* ]]
      started=$(unit_value ExecMainStartTimestamp)
      start_epoch=$(bounded 5s date -d "$started" +%s)
      state_epoch=$(bounded 5s stat -c %Y "$STATE/guardia_proceso_estado.json")
      ((state_epoch >= start_epoch))
      ;;
  esac
  if [ "$K" = process ]; then
    restore_file "${SUMS[2]}" "$DROPIN"
    sc daemon-reload
    sc restart "$U"
    bounded 15s sleep 5
    running "$HOME/$BIN"
    log=$(journal)
    [[ "$log" == *'armado:'* && "$log" != *DRY-RUN* ]]
  else
    other_still_acts
    mode "$K" actuar observar # refuses if someone else changed this switch meanwhile
    : > "$B/armed"
    current=$(mode "$K")
    [ "$current" = actuar ]
    other_still_acts
    sc is-active --quiet "$OU"
    sc is-active --quiet "$U"
  fi
}
activate() {
  local other paths path files dropins
  guard_vars "$1" || refuse 'usage: activate.sh memavail|gpu|process | --rollback <backup>'
  lock
  [ -f target/release/bb-watch ] || refuse "candidate binary missing"
  [ -f "systemd/$U" ] || refuse "candidate unit missing: $U"
  [ "$K" != process ] || { [ "$(grep -c '^ExecStart=' "systemd/$U")" = 1 ] && grep -Fxq 'ExecStart=%h/.local/bin/bb-watch guardia-proceso' "systemd/$U"; } || refuse "candidate process unit does not run bb-watch"
  previous=-
  if [ "$K" != process ]; then
    other=$(mode "$OK") || refuse "cannot read other guard switch: $OK"
    [ "$other" = actuar ] || refuse "other guard is not acting: $OK"
    sc is-active --quiet "$OU" || refuse "other guard unit inactive: $OU"
    previous=$(mode "$K") || refuse "cannot read target guard switch: $K"
    [[ "$previous" =~ ^(actuar|observar|off)$ ]] || refuse "unsupported mode of $K: $previous"
  fi
  sc is-active --quiet "$U" || refuse "target guard unit inactive: $U"
  P=$(unit_value MainPID) && [[ "$P" =~ ^[1-9][0-9]*$ ]] || refuse "no main process: $U"
  was_exe=$(bounded 15s readlink "/proc/$P/exe") && [ -n "$was_exe" ] || refuse "cannot read the executable of $U"
  was_exe=${was_exe% (deleted)}
  paths=$(unit_value DropInPaths) || refuse "cannot read unit drop-ins: $U"
  files=("$BIN" ".config/systemd/user/$U")
  [ "$K" != process ] || files+=("$DROPIN")
  read -ra dropins <<< "$paths"
  for path in "${dropins[@]}"; do
    case "$path" in "$HOME"/*) files+=("${path#"$HOME"/}") ;; *) refuse "unsafe drop-in path" ;; esac
  done
  backup "${files[@]}" || refuse "backup failed"
  load && verify_copies || refuse "backup verification failed: $B"
}
# Runs the forward phase under its deadline. A signal to this script ends that child and then rolls back.
deploy() {
  local child= stopped=0 rc
  trap 'stopped=1; [ -z "$child" ] || kill -TERM "$child" 2>/dev/null || true' INT TERM HUP
  timeout --kill-after=10s 600s bash "$0" --forward "$B" &
  child=$!
  [ "$stopped" = 0 ] || kill -TERM "$child" 2>/dev/null || true
  while :; do
    rc=0
    wait "$child" || rc=$?
    kill -0 "$child" 2>/dev/null || break
  done
  if [ "$rc" = 0 ]; then echo "activation verified; backup: $B" || true; exit 0; fi
  echo "activation did not finish (status $rc); rolling back" >&2 || true
  rollback
}
if [ "${1:-}" = --forward ]; then
  B=$2 FG=--foreground
  lock_held || refuse "the activation lock is not held"
  trap 'echo "activation failed at line $LINENO: $BASH_COMMAND" >&2' ERR
  trap 'exit 124' TERM
  forward
  exit 0
fi

# Until the first change, every way out is a refusal.
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP
trap '[ $? = 0 ] || exit 3' EXIT
if [ "${1:-}" = --rollback ]; then
  B=${2:-}
  [ -n "$B" ] && [ -d "$B" ] || refuse "no such backup: $B"
  [[ "$B" = /* ]] || B=$PWD/$B
  lock
  if ! load; then
    trap - EXIT
    echo "ROLLBACK NOT VERIFIED; manifest missing or altered, nothing changed; backup: $B" >&2
    echo "by hand: prepare and verify each copy in its destination directory, rename it atomically, reload and restart the guard; keep its switch out of actuar until then" >&2
    exit 2
  fi
  trap - EXIT
  rollback
fi
activate "${1:-}"
trap - EXIT
deploy
