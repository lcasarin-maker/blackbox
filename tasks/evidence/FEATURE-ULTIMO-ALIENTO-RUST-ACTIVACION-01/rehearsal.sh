#!/usr/bin/env bash
# Rehearse activate.sh, unmodified, against substitute commands in a disposable directory.
# Nothing outside that directory is written, and no real privileged or service command is reachable.

# A caller's BASH_ENV or exported functions could reach the real commands: restart with an empty environment.
case $- in
  *p*) ;;
  *) exec /usr/bin/env -i PATH=/usr/bin:/bin LC_ALL=C /usr/bin/bash -p "${BASH_SOURCE[0]}" "$@" ;;
esac
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
repo=$(cd "$here/../../.." && pwd)
script=$here/activate.sh
unit=bb-ultimo-aliento.service
mkdir -p "$repo/target"
work=$(mktemp -d "$repo/target/aliento-rehearsal.XXXXXX")
trap 'rm -rf -- "$work"' EXIT
abort() { printf 'rehearsal aborted: %s\n' "$*" >&2; exit 2; }
[[ $work == "$repo"/target/aliento-rehearsal.* ]] || abort "unexpected work directory: $work"

# --- Static guard: no dangerous command may be named by path, which would bypass the substitutes. ---
if sed 1d "$script" | grep -nE \
  '/s?bin/(sudo|systemctl|systemd-[a-z]+|notify-send|journalctl|install|env|rm|cp|mv|timeout)([^a-z-]|$)|command -p|(^|[ ;])PATH='
then
  abort "activate.sh names a command by path or rewrites PATH"
fi

# bash 5.2 can spin forever when a trapped signal lands inside a command substitution, leaving the relief stranded.
# The hang is a race, so it is excluded by construction instead of waited for.
if grep -vE '^[[:space:]]*#' "$script" | grep -nE '\$\([^(]|`|[<>]\('; then
  abort "activate.sh uses a command or process substitution"
fi

# --- Substitutes: one dispatcher, and PATH holds nothing else. ---
mock=$work/stubs
mkdir "$mock"
cat > "$mock/.stub" <<'STUB'
#!/usr/bin/bash -p
set -u
name=${0##*/}
M=$MOCK
R=$M/root
U=bb-ultimo-aliento.service
BIN=$R/usr/local/bin/captura-observacion
STATE=$R/run/bb-ultimo-aliento/estado_maquina.json
RING=$R/var/lib/bb-ultimo-aliento/anillo.bin
has() { [[ " $(< "$M/scn") " == *" $1 "* ]]; }
violation() { printf '%s: %s\n' "$name" "$*" >> "$M/violation"; exit 99; }
inside() {
  local path
  path=$(/usr/bin/realpath -m -- "$1")
  [[ $path == "$M"/* ]] || violation "path outside the case: $1"
}
no_lock() {
  local fd
  for fd in /proc/$$/fd/*; do
    [[ $(/usr/bin/readlink "$fd") != *activate.lock ]] || violation "$1 inherited the lock"
  done
}
backup_dir() { local d; for d in "$R"/var/lib/blackbox/ultimo-aliento.*; do printf '%s' "$d"; done; }
# The running executable of the previous writer, which may differ from the file now at its path.
args=()
for arg; do
  [ "$arg" != /proc/11/exe ] || { case $name in cp | cmp) arg=$M/running-exe ;; esac; }
  args+=("$arg")
done
set -- "${args[@]}"
for arg; do
  case $arg in /run/bb-ultimo-aliento* | /var/lib/bb-ultimo-aliento* | /usr/local/* | /etc/systemd/*) violation "live path: $arg" ;; esac
done

case $name in
  sudo)
    case $1 in
      -v) exit 0 ;;
      -n) shift ;;
      -u) no_lock "a user command"; [ "$2" = rehearsal ] || violation "unexpected user"; shift 3; exec "$@" ;;
    esac
    export SUDO_USER=rehearsal
    exec "$@"
    ;;
  env) exec /usr/bin/env "$@" ;;
  timeout) # `unbounded` is a bound that fails to stop its command: only the check after it is left
    if has unbounded; then shift 3; exec "$@"; fi
    exec /usr/bin/timeout "$@"
    ;;
  systemd-run | notify-send | journalctl) violation "unexpected command" ;;
esac

if [ "$name" = install ]; then
  args=("$@")
  src=${args[-2]} dst=${args[-1]}
  inside "$src"
  inside "$dst"
  mode=644
  while [ $# -gt 2 ]; do
    case $1 in -m) mode=$2 ;; -o | -g) ;; *) violation "unexpected option $1" ;; esac
    shift 2
  done
  if [[ $src == target/release/* && $dst == "$BIN".activate-tmp ]]; then : > "$M/armed"; fi
fi

# Number every command after the relief starts, and fail the chosen one.
if [ -e "$M/armed" ]; then
  line="$*"
  [[ $line == *"$R/var/lib/blackbox/"* ]] && : > "$M/rolling"
  phase=relief
  [ -e "$M/rolling" ] && phase=rollback
  n=$(($(< "$M/n-$phase") + 1))
  echo "$n" > "$M/n-$phase"
  printf '%s %s %s %s\n' "$phase" "$n" "$name" "${line//$'\n'/ }" >> "$M/trace"
  if [ "$(< "$M/fail")" = "$phase $n" ]; then
    : > "$M/injected"
    exit 1
  fi
fi
rolling() { [ -e "$M/rolling" ]; }
# Stop one command before it acts, so the run can be killed while its write is pending.
if has "hold-$name" && [ ! -e "$M/held" ]; then
  echo $$ > "$M/held.tmp" && /usr/bin/mv "$M/held.tmp" "$M/held"
  until [ -e "$M/release" ]; do /usr/bin/sleep 0.02; done
fi

case $name in
  install)
    # A copy that reports success and comes out short.
    if has corrupt-restore && [[ $src == */unit ]]; then printf short > "$dst"; exit 0; fi
    exec /usr/bin/install -m "$mode" "$src" "$dst"
    ;;
  cp)
    src=${@: -2:1} dst=${@: -1}
    inside "$src"
    inside "$dst"
    which=unit
    [[ $dst == */bin ]] && which=bin
    has "copy-$which-fails" && exit 1
    has "copy-$which-absent" && exit 0
    /usr/bin/cp "$@" || exit 1
    has "copy-$which-empty" && : > "$dst"
    has "copy-$which-unreadable" && /usr/bin/chmod 000 "$dst"
    exit 0
    ;;
  rm | mv | mkdir | mktemp | chmod)
    [ "$name" = rm ] && has rm-fails && exit 1
    for arg; do [[ $arg == -* ]] || inside "$arg"; done
    exec "/usr/bin/$name" "$@"
    ;;
  cmp | sha256sum | sync | flock | sleep | true | test) exec "/usr/bin/$name" "$@" ;;
  cargo)
    no_lock "the build"
    [ "$1" = build ] || violation "unexpected cargo command"
    has build-fails && exit 101
    if has slow-build; then : > "$M/at-build"; /usr/bin/sleep 3; fi
    mode=--demonio
    has no-daemon && mode=--fixture
    inside target/release
    printf '#!/usr/bin/bash\necho "usage: captura-observacion %s"\n' "$mode" > target/release/captura-observacion
    /usr/bin/chmod 755 target/release/captura-observacion
    ;;
  systemd-analyze)
    [ "$1" = verify ] && [ -s "$2" ] || violation "unexpected systemd-analyze call"
    has unit-invalid && exit 1
    exit 0
    ;;
  readlink)
    case $1 in
      /proc/11/exe) exe=$R/usr/bin/python3.12; has old-rust && exe=$BIN; has old-deleted && exe="$exe (deleted)" ;;
      /proc/33/exe) exe=$R/usr/bin/python3.12; has old-rust && exe=$BIN ;;
      /proc/22/exe)
        exe=$BIN
        [ ! -e "$M/exec" ] || exe=/usr/bin/other
        if has recheck-slow && (($(< "$M/reads-new") >= 2)) && ! rolling; then /usr/bin/sleep 11; fi
        ;;
      /proc/44/exe) exe=$(< "$M/exe-44") ;;
      *) exit 1 ;;
    esac
    printf '%s\n' "$exe"
    has exe-rc && ! rolling && [ -e "$M/armed" ] && exit 71
    exit 0
    ;;
  systemctl)
    no_lock "the service manager"
    case $1 in
      is-active)
        if has inactive; then echo inactive; exit 3; fi
        if [ -e "$M/stopping" ] && [ "$(< "$M/stopping")" = "$(< "$M/mode")" ]; then
          has reloading-after-stamp && { echo reloading; exit 0; } # is-active succeeds for this state too
          echo deactivating
          exit 3
        fi
        echo active
        ;;
      daemon-reload) /usr/bin/cp "$R/etc/systemd/system/$U" "$M/loaded" ;;
      reset-failed) ;;
      show)
        case $(< "$M/mode") in old) echo 11 ;; new) echo 22 ;; restored) echo 33 ;; respawned) echo 44 ;; *) echo 0 ;; esac
        has pid-rc-pre && exit 71
        has pid-rc && [ -e "$M/armed" ] && exit 71
        has pid-rc-relief && [ -e "$M/armed" ] && ! rolling && exit 71
        if has pid-rc-late && [ -e "$M/armed" ] && ! rolling; then # one good answer, then the same text with rc 71
          shows=$(($(< "$M/shows") + 1))
          echo "$shows" > "$M/shows"
          ((shows == 1)) || exit 71
        fi
        exit 0
        ;;
      restart)
        if /usr/bin/cmp -s "$M/loaded" "$M/repo/systemd/$U"; then
          echo none > "$M/mode"
          echo "$EPOCHSECONDS" > "$M/restarted"
          dir=$(backup_dir)
          has lose-unit && /usr/bin/rm "$dir/unit"
          has empty-unit && : > "$dir/unit"
          has unreadable-unit && /usr/bin/chmod 000 "$dir/unit"
          has lose-bin && /usr/bin/rm "$dir/bin"
          has empty-bin && : > "$dir/bin"
          has unreadable-bin && /usr/bin/chmod 000 "$dir/bin"
          : > "$M/at-candidate"
          has window && /usr/bin/sleep 3
          has hang && exec /usr/bin/sleep 60
          has candidate-fails && exit 1
          /usr/bin/cmp -s "$BIN" "$M/repo/target/release/captura-observacion" || exit 1
          echo new > "$M/mode"
          delta=2
          has clock-back && delta=-7
          /usr/bin/python3 -I -B -c 'import sys, time
sys.path.insert(0, sys.argv[1])
from ultimo_aliento import Anillo
ring = Anillo(sys.argv[2], tamano=65536)
ring.abrir()
ts = time.time() + float(sys.argv[3])
ring.escribir({"tipo": "evento", "evento": "arranque", "pid": 22, "ts": ts})
ring.escribir({"tipo": "muestra", "ts": ts})' "$M/repo/tools" "$RING" "$delta"
          if has ring-broken; then echo garbage > "$RING"; fi
        else
          : > "$M/at-rollback"
          has rollback-window && /usr/bin/sleep 3
          if has hang-rollback; then echo none > "$M/mode"; exec /usr/bin/sleep 60; fi
          if /usr/bin/cmp -s "$M/loaded" "$M/old-unit"; then echo restored > "$M/mode"; else echo none > "$M/mode"; exit 1; fi
        fi
        ;;
      *) violation "unexpected systemctl call" ;;
    esac
    ;;
  python3)
    stamp_read=
    for arg; do
      [ "$arg" = "$STATE" ] && stamp_read=1
      case $arg in
        tools/ultimo_aliento.py) # only the previous block runs it; the real one would read the live paths
          [[ "$*" == *--volcar* ]] || { [ -e "$STATE" ]; exit; }
          exec /usr/bin/python3 -I -B -c 'import json, sys
sys.path.insert(0, sys.argv[1])
from ultimo_aliento import leer_anillo
for row in leer_anillo(sys.argv[2])["registros"]:
    print(json.dumps(row))' "$M/repo/tools" "$RING"
          ;;
      esac
    done
    [ -n "$stamp_read" ] || exec /usr/bin/python3 "$@"
    mode=$(< "$M/mode")
    case $mode in old) pid=11 ;; new) pid=22 ;; restored) pid=33 ;; *) pid= ;; esac
    write=$pid
    seq=$(($(< "$M/seq") + 1))
    echo "$seq" > "$M/seq"
    reads=0
    if [ "$mode" = new ] || [ "$mode" = restored ]; then
      reads=$(($(< "$M/reads-$mode") + 1))
      echo "$reads" > "$M/reads-$mode"
    fi
    if [ "$mode" = new ] && has read-slow && ((reads == 2)); then /usr/bin/sleep 11; fi
    ts=$EPOCHSECONDS # taken after any delay: a late read still shows a fresh stamp
    if [ "$mode" = old ]; then
      has old-stale && ts=$((ts - 100))
      has old-foreign && pid=999
      has old-absent && { /usr/bin/rm -f "$STATE"; write=; }
    elif [ "$mode" = new ]; then
      has stamp-absent && { /usr/bin/rm -f "$STATE"; write=; }
      has stamp-stale && ts=$((ts - 100))
      has stamp-foreign && pid=999
      has stamp-stalled && seq=1000
      has stamp-late && ((EPOCHSECONDS - $(< "$M/restarted") < 12)) && write=
    fi
    if [ -n "$write" ]; then
      printf '{"formato":"bb-estado-maquina/1","ts":%s,"pid":%s,"ultima":{"seq":%s}}' "$ts" "$pid" "$seq" > "$STATE"
    fi
    # What happens to a writer after it publishes its second stamp, before the reader returns. Only once per case:
    # in a relief case the writer restored afterwards stays healthy.
    if ((reads == 2)) && [ ! -e "$M/changed" ]; then
      : > "$M/changed"
      has exit-after-stamp && echo none > "$M/mode"
      { has stopping-after-stamp || has reloading-after-stamp; } && echo "$mode" > "$M/stopping"
      has exec-after-stamp && : > "$M/exec"
      if has respawn-after-stamp; then
        exe=$R/usr/bin/python3.12
        [ "$mode" != new ] || exe=$BIN
        echo "$exe" > "$M/exe-44"
        echo respawned > "$M/mode"
      fi
    fi
    /usr/bin/python3 "$@" || exit
    has stamp-rc && [ "$mode" = new ] && exit 71
    exit 0
    ;;
  *) violation "no substitute for this command" ;;
esac
STUB
chmod 755 "$mock/.stub"
names=(sudo env timeout systemd-run systemd-analyze notify-send journalctl install cargo python3 readlink
  systemctl mkdir mktemp chmod cp cmp mv rm sha256sum sync flock sleep true test)
for name in "${names[@]}"; do ln -s .stub "$mock/$name"; done
# Witness: a command with no substitute is recorded, never run.
cat > "$work/witness.sh" <<'WITNESS'
command_not_found_handle() { printf 'no substitute for: %s\n' "$1" >> "$MOCK/violation"; return 127; }
WITNESS

# in_case DIR ARGV...: run with a closed environment; PATH holds only the substitutes. stdin is /dev/null: with a
# socket there, `bash -c` takes itself for a remote shell and skips BASH_ENV, which carries the witness.
in_case() {
  local m=$1
  shift
  exec /usr/bin/setsid /usr/bin/env -i --default-signal=INT,QUIT,TERM,HUP,PIPE \
    PATH="$mock" LC_ALL=C HOME="$m/home" XDG_RUNTIME_DIR="$m/no-runtime" XDG_STATE_HOME="$m/xdg-state" \
    BLACKBOX_DATA="$m/data" DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent BB_ACTIVATE_ROOT="$m/root" \
    MOCK="$m" BASH_ENV="$work/witness.sh" /usr/bin/bash "$@" < /dev/null
}

# --- Isolation, proven before the first case. ---
for name in "${names[@]}"; do
  [ "$(/usr/bin/env -i PATH="$mock" /usr/bin/bash -c 'type -P "$1"' _ "$name")" = "$mock/$name" ] ||
    abort "unsafe command resolution: $name"
done
mkdir -p "$work/canary"
(cd "$work/canary" && in_case "$work/canary" -c 'hostname; true') > /dev/null 2>&1 || true
grep -q 'no substitute for: hostname' "$work/canary/violation" || abort "the witness does not see an unstubbed command"

# --- Case setup and checks. ---
# setup NAME BIN(had|none) FLAGS...: a host running the previous writer.
setup() {
  M=$work/cases/$1
  local bin=$2 root
  shift 2
  root=$M/root
  mkdir -p "$root/usr/local/bin" "$root/etc/systemd/system" "$root/run/bb-ultimo-aliento" \
    "$root/var/lib/bb-ultimo-aliento" "$M/repo/systemd" "$M/repo/tools" "$M/repo/target/release" "$M/home" \
    "$M/xdg-state" "$M/data"
  printf bb-activation-fixture > "$root/.bb-activation-fixture"
  cp "$repo/systemd/$unit" "$M/repo/systemd/$unit"
  cp "$repo/tools/ultimo_aliento.py" "$M/repo/tools/"
  printf '[Service]\nExecStart=/usr/bin/python3 -I /usr/local/lib/blackbox/ultimo_aliento.py\n' > "$M/old-unit"
  cp "$M/old-unit" "$root/etc/systemd/system/$unit"
  cp "$M/old-unit" "$M/loaded"
  [ "$bin" = none ] || printf old-binary > "$root/usr/local/bin/captura-observacion"
  # `replaced`: the writer still runs old-binary, and another file now sits at its path.
  printf old-binary > "$M/running-exe"
  [ "$bin" != replaced ] || printf other-binary > "$root/usr/local/bin/captura-observacion"
  printf '%s' "$*" > "$M/scn"
  echo old > "$M/mode"
  echo 100 > "$M/seq"
  echo 0 > "$M/n-relief"
  echo 0 > "$M/n-rollback"
  echo 0 > "$M/reads-new"
  echo 0 > "$M/reads-restored"
  echo 0 > "$M/shows"
  : > "$M/fail"
  : > "$M/trace"
  printf '{"formato":"bb-estado-maquina/1","ts":%s,"pid":11,"ultima":{"seq":100}}' "$EPOCHSECONDS" \
    > "$root/run/bb-ultimo-aliento/estado_maquina.json"
  /usr/bin/python3 -I -B -c 'import sys, time
sys.path.insert(0, sys.argv[1])
from ultimo_aliento import Anillo
ring = Anillo(sys.argv[2], tamano=65536)
ring.abrir()
ring.escribir({"tipo": "muestra", "ts": time.time()})' "$M/repo/tools" "$root/var/lib/bb-ultimo-aliento/anillo.bin"
}

# launch OUTPUT ARGS...: run the script under test for case $M.
launch() {
  local out=$1
  shift
  cd "$M/repo"
  in_case "$M" "$script" "$@" > "$M/$out" 2>&1
}
run() { rc=0; (launch out "$@") || rc=$?; }

fail() {
  printf 'FAIL %s: %s\n' "${M##*/}" "$*"
  sed 's/^/  | /' "$M/out" | tail -n 25
  exit 1
}

unit_is() {
  local live=$M/root/etc/systemd/system/$unit
  if cmp -s "$live" "$M/repo/systemd/$unit"; then echo new; elif cmp -s "$live" "$M/old-unit"; then echo old
  else echo damaged; fi
}
bin_is() {
  local bin=$M/root/usr/local/bin/captura-observacion
  if [ ! -e "$bin" ]; then echo absent; elif cmp -s "$bin" "$M/repo/target/release/captura-observacion"; then echo new
  elif [ "$(cat "$bin")" = old-binary ]; then echo old; else echo damaged; fi
}
writer_is() { case $(< "$M/mode") in old | restored) echo prev ;; new) echo new ;; *) echo none ;; esac; }

# What an operator needs to restore by hand and to accredit the recovered writer.
manual_orders() {
  local copy sha line
  copy=$(echo "$M"/root/var/lib/blackbox/ultimo-aliento.*)
  sha=$(sha256sum < "$M/old-unit")
  grep -qE "sha256sum $copy/unit +# ${sha%% *}\$" "$M/out" || fail "manual orders: no checksum of the unit copy"
  if grep -q '^bin_sha=absent$' "$copy/record"; then
    ! grep -qF "$copy/bin" "$M/out" || fail "manual orders: use a binary copy that does not exist"
  else
    sha=$(printf old-binary | sha256sum)
    grep -qE "sha256sum $copy/bin +# ${sha%% *}\$" "$M/out" || fail "manual orders: no checksum of the binary copy"
  fi
  grep -qE "sudo readlink /proc/PID/exe +# $M/root/" "$M/out" || fail "manual orders: no expected executable"
  for line in 'sudo systemctl restart' 'two readings' "systemctl is-active $unit" 'the same PID both times' \
    "systemctl show -p MainPID --value $unit" 'tools/ultimo_aliento.py --estado ' 'estado.pid = PID' \
    'seq higher the second time'; do
    grep -qF -- "$line" "$M/out" || fail "manual orders: missing '$line'"
  done
}

# check RC UNIT BIN WRITER [TEXT]: exit code, unit, binary, final writer, the matching message and no escape.
check() {
  local got message
  [ ! -e "$M/violation" ] || fail "escaped the substitutes: $(cat "$M/violation")"
  ! grep -qE 'failed to run command|command not found' "$M/out" || fail "a command had no substitute"
  [ "$rc" = "$1" ] || fail "exit $rc, expected $1"
  got="$(unit_is) $(bin_is) $(writer_is)"
  [ "$got" = "$2 $3 $4" ] || fail "unit, binary, writer are [$got], expected [$2 $3 $4]"
  case $1 in
    0) message='relief accepted' ;;
    1) message='ROLLBACK ACCREDITED: previous writer running' ;;
    2) message='ROLLBACK NOT ACCREDITED' ;;
    *) message='stopped, service untouched' ;;
  esac
  grep -qF -- "$message" "$M/out" || fail "missing message: $message"
  [ "$1" != 2 ] || manual_orders
  [ -z "${5-}" ] || grep -qF -- "$5" "$M/out" || fail "missing text: $5"
  # Untouched means untouched: nothing was installed or restarted.
  [ "$1" != 3 ] || [ ! -e "$M/armed" ] || fail "the relief had started"
  printf 'ok %s: rc=%s unit=%s binary=%s writer=%s\n' "${M##*/}" "$rc" "$2" "$3" "$4"
}

# case_of NAME BIN "FLAGS" RC UNIT BINARY WRITER [TEXT]
case_of() {
  setup "$1" "$2" $3
  run
  check "$4" "$5" "$6" "$7" "${8-}"
}

wait_for() {
  local i
  for ((i = 0; i < 400; i++)); do
    [ ! -e "$1" ] || return 0
    sleep 0.05
  done
  fail "never reached ${1##*/}"
}

# signal_case NAME SIG FLAGS FIRST_POINT [SECOND_POINT]: signal the whole process group, as a terminal does.
signal_case() {
  local pid
  setup "$1" had $3
  launch out &
  pid=$!
  wait_for "$M/$4"
  [[ $3 != *stalled* ]] || sleep 1 # by then the script is polling, not restarting
  kill "-$2" -- "-$pid"
  if [ -n "${5-}" ]; then
    wait_for "$M/$5"
    sleep 0.3
    kill "-$2" -- "-$pid"
  fi
  rc=0
  wait "$pid" || rc=$?
  if [ "$4" = at-build ]; then check 3 old old prev; else check 1 old old prev; fi
}

# SIGKILL in the middle of the relief leaves the record; --rollback uses it.
killed_case() {
  local pid dir
  setup "$1" had hang
  launch out &
  pid=$!
  wait_for "$M/at-candidate"
  kill -KILL -- "-$pid"
  wait "$pid" 2> /dev/null || true
  [ "$(unit_is) $(bin_is) $(writer_is)" = "new new none" ] || fail "the kill did not land mid-relief"
  dir=$(echo "$M"/root/var/lib/blackbox/ultimo-aliento.*)
  printf '%s' "${2-}" > "$M/scn"
  [ -z "${3-}" ] || "$3" "$dir"
  rm "$M/armed" # from here on, `check` sees only what --rollback does
  grep -qx "$dir" "$M/root/var/lib/blackbox/ultimo-aliento-last-backup" || fail "no pointer to the backup"
  run --rollback "$dir"
}
damage_unit() { : > "$1/unit"; }
lose_record() { rm "$1/record"; }
case_killed_then_rollback() { killed_case killed-rollback; check 1 old old prev; }
case_killed_damaged_backup() { killed_case killed-damaged "" damage_unit; check 2 new old none; }
case_killed_lost_record() { killed_case killed-no-record "" lose_record; check 3 new new none 'no usable rollback record'; }

no_commands_case() { # NAME RC ARGS...
  local name=$1 want=$2
  shift 2
  setup "$name" had
  : > "$M/armed" # makes every substitute call show up in the trace
  run "$@"
  [ "$rc" = "$want" ] || fail "exit $rc, expected $want"
  [ ! -s "$M/trace" ] || fail "ran commands: $(cat "$M/trace")"
  [ "$(unit_is) $(bin_is) $(writer_is)" = "old old prev" ] || fail "something changed"
  grep -q '^usage:' "$M/out" || fail "no usage text"
  printf 'ok %s: rc=%s, no command run\n' "$name" "$rc"
}

case_no_marker() {
  setup no-marker had
  rm "$M/root/.bb-activation-fixture"
  run
  check 3 old old prev
}

case_lock_held() {
  setup lock-held had
  mkdir -p "$M/root/run"
  /usr/bin/flock "$M/root/run/bb-ultimo-aliento.activate.lock" /usr/bin/sleep 5 &
  sleep 0.5
  run
  check 3 old old prev 'another activation or rollback is running'
  [ ! -e "$M/repo/target/release/captura-observacion" ] || fail "built while another run held the lock"
}

# A second run during the first one's relief or rollback is rejected and disturbs nothing.
second_run_case() { # NAME FLAGS POINT FIRST_RC UNIT BINARY WRITER SECOND_ARGS...
  local name=$1 pid second=0
  setup "$name" had $2
  launch out &
  pid=$!
  wait_for "$M/$3"
  local first=$4 u=$5 b=$6 w=$7
  shift 7
  (launch second "$@") || second=$?
  rc=0
  wait "$pid" || rc=$?
  [ "$second" = 3 ] || fail "second run exit $second, expected 3"
  grep -q 'another activation or rollback is running' "$M/second" || fail "second run was not rejected by the lock"
  check "$first" "$u" "$b" "$w"
}

# A write that outlives a killed run keeps the lock: no --rollback starts before that write ends.
held_write_case() { # COMMAND FLAGS RC_AFTER
  local pid held dir
  setup "held-$1" none "hold-$1" $2
  launch out &
  pid=$!
  wait_for "$M/held"
  held=$(< "$M/held")
  kill -KILL -- "-$pid"
  wait "$pid" 2> /dev/null || true
  dir=$(echo "$M"/root/var/lib/blackbox/ultimo-aliento.*) # no such directory yet while the backup is being made
  run --rollback "$dir"
  [ "$rc" = 3 ] && grep -q 'still pending: repeat' "$M/out" || fail "the pending $1 did not hold the lock: rc=$rc"
  : > "$M/release"
  while kill -0 "$held" 2> /dev/null; do sleep 0.05; done
  run --rollback "$dir"
  check "$3" old absent prev
}

# The previous block of the port card must fail where this script passes.
previous_block() {
  local root=$M/root
  sed -e "s|/usr/local/bin/captura-observacion|$root/usr/local/bin/captura-observacion|g" \
    -e "s|/etc/systemd/system/|$root/etc/systemd/system/|g" \
    -e "s|/run/bb-ultimo-aliento/|$root/run/bb-ultimo-aliento/|g" \
    -e "s|/var/lib/blackbox|$root/var/lib/blackbox|g" "$here/previous-block.sh" > "$M/previous.sh"
  if grep -nE "(^|[ =\"'])/(usr/local|etc/systemd|run/bb-|var/lib)" "$M/previous.sh"; then
    abort "the previous block still names a live path"
  fi
  rc=0
  (cd "$M/repo" && in_case "$M" "$M/previous.sh") > "$M/out" 2>&1 || rc=$?
  [ ! -e "$M/violation" ] || fail "escaped the substitutes: $(cat "$M/violation")"
}
control_stamp_absent() {
  setup control-stamp-absent had stamp-absent
  previous_block
  [ "$rc $(unit_is) $(writer_is)" = "1 new new" ] || fail "control: got rc=$rc unit=$(unit_is) writer=$(writer_is)"
  echo "ok control-stamp-absent: previous block exits $rc and leaves the candidate unit installed (fails)"
}
control_late_acceptance() {
  local start=$EPOCHSECONDS
  setup control-late had read-slow
  previous_block
  [ "$rc $(unit_is)" = "0 new" ] && ((EPOCHSECONDS - start > 10)) || fail "control: got rc=$rc"
  echo "ok control-late: previous block accepts after $((EPOCHSECONDS - start)) s (fails)"
}

# --- Fail each command after the relief starts, one at a time. The expectation follows from the command. ---
# relief_fault N NAME ARGS: a failed change rolls back; a failed read is retried and the relief still holds.
expect_relief() {
  case $2 in
    install\ * | cmp\ * | mv\ *) echo 1 old old prev ;;
    'systemctl daemon-reload' | 'systemctl restart '*) echo 1 old old prev ;;
    *) echo 0 new new new ;;
  esac
}
expect_rollback() {
  case $1 in
    sha256sum\ */unit:1) echo 2 new old none ;;
    install\ */unit\ * | cmp\ */unit\ *.activate-tmp | mv\ *.service.activate-tmp\ *) echo 2 new old none ;;
    sha256sum\ */bin:1) echo 2 old new prev ;;
    install\ */bin\ * | cmp\ */bin\ *.activate-tmp | mv\ *observacion.activate-tmp\ *) echo 2 old new prev ;;
    'systemctl daemon-reload:1') echo 2 old old none ;;
    'systemctl reset-failed '*) echo 1 old old prev ;;
    'systemctl restart '*) echo 2 old old none ;;
    sha256sum\ * | cmp\ *) echo 2 old old prev ;;
    *) echo 1 old old prev ;;
  esac
}
fault_case() { # PHASE N "RC UNIT BINARY WRITER" FLAGS LABEL
  setup "fault-$1-$2-$5" had $4
  echo "$1 $2" > "$M/fail"
  run
  [ -e "$M/injected" ] || fail "the fault was never injected"
  check $3
}

# --- Run everything in parallel, each case in its own directory. ---
mkdir -p "$work/cases" "$work/results"
jobs_started=0
spawn() {
  jobs_started=$((jobs_started + 1))
  local log=$work/results/$jobs_started
  while (($(jobs -rp | wc -l) >= 32)); do wait -n || true; done
  ("$@") > "$log" 2>&1 & # not inside a condition: errexit must stay active in the case
}

# The command lists come from two reference runs: a clean relief and a rollback after a failed restart.
setup reference-relief had
run
check 0 new new new 'capture gap'
reference_relief=$M/trace
setup reference-rollback had candidate-fails
run
check 1 old old prev 'total capture gap'
reference_rollback=$M/trace

count=0
while read -r phase n name args; do
  [ "$phase" = relief ] || continue
  count=$((count + 1))
  spawn fault_case relief "$n" "$(expect_relief "$n" "$name $args")" "" "$name"
done < "$reference_relief"
[ "$count" -ge 10 ] || abort "too few relief commands traced: $count"
count=0
unit_hashes=0 bin_hashes=0
while read -r phase n name args; do
  [ "$phase" = rollback ] || continue
  count=$((count + 1))
  key="$name $args"
  # The first hash of each backup guards the restore; later ones belong to the final check.
  case $key in
    sha256sum\ */unit) unit_hashes=$((unit_hashes + 1)) key="$key:$unit_hashes" ;;
    sha256sum\ */bin) bin_hashes=$((bin_hashes + 1)) key="$key:$bin_hashes" ;;
    'systemctl daemon-reload') key="$key:1" ;;
  esac
  spawn fault_case rollback "$n" "$(expect_rollback "$key")" candidate-fails "$name"
done < "$reference_rollback"
[ "$count" -ge 15 ] || abort "too few rollback commands traced: $count"

# Success and plain rollback, with and without a previous binary.
spawn case_of success-no-binary none "" 0 new new new 'binary existed before: no'
spawn case_of success-old-deleted had old-deleted 0 new new new 'binary existed before: yes'
spawn case_of rollback-no-binary none candidate-fails 1 old absent prev
spawn case_of rollback-old-deleted had "old-deleted candidate-fails" 1 old old prev
# A previous Rust writer: what is saved and restored is the running executable, not the file at its path.
spawn case_of success-rust-replaced replaced old-rust 0 new new new 'binary existed before: yes'
spawn case_of rollback-rust-replaced replaced "old-rust old-deleted candidate-fails" 1 old old prev
spawn case_of rollback-rust-path-removed none "old-rust old-deleted candidate-fails" 1 old old prev
# Stamps and the sequence.
for flag in stamp-absent stamp-stale stamp-foreign stamp-stalled stamp-rc exe-rc pid-rc-relief pid-rc-late stamp-late; do
  spawn case_of "$flag" had "$flag" 1 old old prev
done
spawn case_of pid-rc-everywhere had pid-rc 2 old old prev
# Deadline.
spawn case_of restart-hangs had hang 1 old old prev
spawn case_of restart-hangs-twice had "hang hang-rollback" 2 old old none
spawn case_of late-acceptance had read-slow 1 old old prev
spawn case_of late-verification had "recheck-slow unbounded" 1 old old prev
# The writer changes between its second stamp and the acceptance, in the relief and in the rollback.
for flag in exit respawn stopping reloading exec; do
  spawn case_of "$flag-after-stamp" had "$flag-after-stamp" 1 old old prev
done
spawn case_of rollback-exit-after-stamp had "candidate-fails exit-after-stamp" 2 old old none
spawn case_of rollback-respawn-after-stamp had "candidate-fails respawn-after-stamp" 2 old old none
spawn case_of rollback-stopping-after-stamp had "candidate-fails stopping-after-stamp" 2 old old prev
# The wall clock and the ring only inform.
spawn case_of clock-goes-back had clock-back 0 new new new 'negative: the clock moved back'
spawn case_of ring-unreadable had ring-broken 0 new new new 'ring wall-clock difference: unavailable'
# Backups: missing, empty or unreadable stops before the relief...
for which in unit bin; do
  for how in fails absent empty unreadable; do
    spawn case_of "copy-$which-$how" had "copy-$which-$how" 3 old old prev
  done
done
# A restore whose copy comes out wrong never replaces the live file.
spawn case_of rollback-corrupt-copy had "corrupt-restore candidate-fails" 2 new old none
# ...and damaged during it, the rollback neither installs an empty file nor deletes anything.
for flag in lose-unit empty-unit unreadable-unit; do
  spawn case_of "rollback-$flag" had "$flag candidate-fails" 2 new old none
done
for flag in lose-bin empty-bin unreadable-bin; do
  spawn case_of "rollback-$flag" had "$flag candidate-fails" 2 old new prev
done
# Without a previous binary the rollback removes the candidate instead of restoring a copy.
spawn case_of rollback-rm-fails none "rm-fails candidate-fails" 2 old new prev
# Stops before the relief.
for flag in build-fails no-daemon unit-invalid inactive pid-rc-pre old-stale old-absent old-foreign; do
  spawn case_of "before-$flag" had "$flag" 3 old old prev
done
spawn case_no_marker
# Signals.
for sig in INT TERM HUP; do spawn signal_case "signal-$sig" "$sig" "window" at-candidate; done
spawn signal_case signal-INT-while-polling INT stamp-stalled at-candidate
# The command in the foreground when the signal lands fails: its status must not leak into the rollback's checks.
spawn signal_case signal-INT-during-failing-restart INT "window candidate-fails" at-candidate
spawn signal_case signal-INT-before-relief INT slow-build at-build
spawn signal_case signal-INT-twice INT "window rollback-window" at-candidate at-rollback
spawn signal_case signal-TERM-twice TERM "window rollback-window" at-candidate at-rollback
spawn signal_case signal-HUP-then-HUP HUP "window rollback-window" at-candidate at-rollback
spawn case_killed_then_rollback
spawn case_killed_damaged_backup
spawn case_killed_lost_record
# The lock.
spawn case_lock_held
spawn second_run_case second-during-relief window at-candidate 0 new new new
spawn second_run_case second-during-rollback "candidate-fails rollback-window" at-rollback 1 old old prev
spawn second_run_case rollback-during-relief window at-candidate 0 new new new --rollback /nonexistent
for name in mkdir mktemp chmod cp; do spawn held_write_case "$name" "" 3; done
for name in install mv; do spawn held_write_case "$name" "" 1; done
spawn held_write_case rm candidate-fails 1
# Arguments.
spawn no_commands_case help 0 --help
spawn no_commands_case unknown-argument 64 --force
spawn no_commands_case extra-argument 64 activate now
spawn no_commands_case empty-argument 64 ""
spawn no_commands_case rollback-without-directory 64 --rollback
# Negative control.
spawn control_stamp_absent
spawn control_late_acceptance

failures=0
wait
passed=0
for ((i = 1; i <= jobs_started; i++)); do
  cat "$work/results/$i"
  if grep -q '^ok ' "$work/results/$i" && ! grep -q '^FAIL ' "$work/results/$i"; then
    passed=$((passed + 1))
  else
    failures=$((failures + 1))
  fi
done
printf 'cases: %s passed, %s failed, plus 2 reference runs; %s s\n' "$passed" "$failures" "$SECONDS"
[ "$failures" = 0 ] && [ "$passed" = "$jobs_started" ] || exit 1
echo 'activation rehearsal passed'
