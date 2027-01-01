#!/usr/bin/env bash
# Rehearse activation and rollback: disposable HOMEs, substitute commands and a cleared environment per case.
if [ "${REHEARSAL_CLEAN:-}" != 1 ]; then
  exec /usr/bin/env -i REHEARSAL_CLEAN=1 PATH=/usr/bin:/bin LANG=C.UTF-8 ACTIVATION_SCRIPT="${ACTIVATION_SCRIPT:-}" \
    /usr/bin/bash --noprofile --norc "$0" "$@"
fi
set -Eeuo pipefail
script=${ACTIVATION_SCRIPT:-$PWD/tasks/evidence/FEATURE-GUARDIAS-RUST-ACTIVACION-01/activate.sh}
[[ "$script" = /* ]] || script=$PWD/$script
/usr/bin/mkdir -p "$PWD/target"
work=$(/usr/bin/mktemp -d "$PWD/target/guard-test.XXXXXX")
trap '/usr/bin/chmod -R u+rwX "$work"; /usr/bin/rm -rf -- "$work"' EXIT
mock=$work/mock
/usr/bin/mkdir -p "$mock" "$work/log" "$work/hostile"

# Every program the script may name resolves to this directory and nowhere else.
/usr/bin/cat > "$mock/lines" <<'LINES'
LIST='protected processes: 12 exact comm and 15 prefixes, from data/procesos_protegidos.json'
MEM="bb-watch memavail: armed: mode=observar line=8GiB mem_avail_kib=Some(1) psi_full=Some(1.0) units=Some(4) eligible=Some(3) eligible_readable=Some(3) unread=Some(0); $LIST; ranks: the data file"
GPU='bb-watch guardia-gpu: armed: mode=observar line=20000MB mem_avail_kib=Some(1) gpu_chain: containers=1 labelled=1 missing=[]'
PROC="[bb-guardia-proceso] armado: tasa >= 4 GiB/muestra, techo >= 16 GiB, poll cada 15s; $LIST"
DRY="[bb-guardia-proceso] armado: tasa >= 4 GiB/muestra, poll cada 15s -- DRY-RUN, no mata nada de verdad; $LIST"
LINES
/usr/bin/cat > "$mock/stub" <<'MOCK'
#!/usr/bin/bash
name=${0##*/}
case "$name" in
  bash) exec /usr/bin/bash "$@" ;;
  systemd-run | systemd-analyze | notify-send | sudo) echo "forbidden command: $name" >&2; exit 99 ;;
  systemctl)
    case "$*" in
      *DropInPaths*) point=dropins ;;
      *'-p MainPID'*) point=mainpid ;;
      *'-p ActiveState'*) point=activestate ;;
      *'-p NRestarts'*) point=nrestarts ;;
      *'-p ExecMainStartTimestamp'*) point=startstamp ;;
      *' is-active '*) point=isactive ;;
      *daemon-reload*) point=reload ;;
      *' restart '*) point=restart ;;
      *) exit 9 ;;
    esac ;;
  install) case "$*" in *target/release*) point=binary ;; *) point=unit ;; esac ;;
  cp) case "$*" in *--remove-destination*|*.rollback.*) point=restore ;; *) point=backup ;; esac ;;
  python3) if [ "$#" -ge 5 ]; then point=switch; else point=read; fi ;;
  sleep) if [ "$1" = 5 ]; then point=settle; else point=observe; fi ;;
  journalctl) point=journal; . "${0%/*}/lines" ;;
  readlink) point=exe ;;
  sha256sum) if [[ "$*" = *"/proc/42/exe"* ]]; then exec /usr/bin/sha256sum "$HOME/executable"; else exec /usr/bin/sha256sum "$@"; fi ;;
  timeout) if [ "${2:-}" = 600s ]; then point=deadline; else exec /usr/bin/timeout "$@"; fi ;;
  *) point=$name ;;
esac
count=0
[ ! -f "$HOME/count/$point" ] || read -r count < "$HOME/count/$point"
count=$((count + 1))
echo "$count" > "$HOME/count/$point"
[ ! -f "$HOME/on/$point" ] || . "$HOME/on/$point"
case "$point" in
  mainpid) echo 42 ;;
  activestate) echo active ;;
  nrestarts) echo 0 ;;
  startstamp) echo '2000-01-01 00:00:00 UTC' ;;
  dropins | isactive | reload | observe | settle) ;;
  restart)
    for fd in /proc/$$/fd/*; do
      [ "$(/usr/bin/readlink "$fd")" != "$HOME/.local/share/blackbox" ] || : > "$HOME/lock-inherited"
    done
    /usr/bin/head -n 1 "$HOME/.config/systemd/user/$3" > "$HOME/running"
    [ ! -e "$HOME/live-is-bin" ] || /usr/bin/cp "$HOME/.local/bin/bb-watch" "$HOME/executable" ;;
  exe)
    if [ "$(< "$HOME/running")" = new-unit ] || [ -e "$HOME/live-is-bin" ]; then echo "$HOME/.local/bin/bb-watch"; else echo /usr/bin/python3.12; fi ;;
  journal)
    [ "$1 $2 $3 $5" = '--user -b -u _PID=42' ] || exit 9
    case "$GUARD" in
      memavail) echo "$MEM" ;;
      gpu) echo "$GPU" ;;
      process)
        if /usr/bin/grep -qs BB_GUARDIA_DRY_RUN "$HOME/.config/systemd/user/bb-guardia-proceso.service.d/observar.conf"
        then echo "$DRY"; else echo "$PROC"; fi ;;
    esac ;;
  deadline)
    echo "$PPID" > "$HOME/parent"
    [ ! -e "$HOME/deadline" ] || exec /usr/bin/timeout --kill-after=2s 1s "${@:3}"
    exec /usr/bin/timeout "$@" ;;
  backup)
    args=("$@")
    for i in "${!args[@]}"; do [ "${args[i]}" != /proc/42/exe ] || args[i]="$HOME/executable"; done
    exec /usr/bin/cp "${args[@]}" ;;
  switch)
    /usr/bin/python3 "$@" || exit
    /usr/bin/grep -qE '"(memavail|guardia_gpu)": "actuar"' "$HOME/.local/share/blackbox/interruptores.json" ||
      : > "$HOME/unsafe" ;;
  *) exec "/usr/bin/$name" "$@" ;;
esac
MOCK
/usr/bin/chmod +x "$mock/stub"
for name in bash python3 mkdir mktemp cp rm cat timeout systemctl install sleep readlink journalctl date stat sha256sum flock grep mv cut cmp systemd-run systemd-analyze notify-send sudo; do
  /usr/bin/ln -s stub "$mock/$name"
done
for name in systemctl systemd-run systemd-analyze journalctl notify-send sudo; do
  [ "$(PATH="$mock" /usr/bin/which "$name")" = "$mock/$name" ] && [ "$(/usr/bin/readlink "$mock/$name")" = stub ] || {
    echo "unsafe command resolution: $name" >&2; exit 1;
  }
done

# Witness: the launcher's environment is hostile from here on. A case that inherits any of it leaves a mark.
printf '#!/usr/bin/bash\n: > %q\n' "$work/escaped" > "$work/hostile/systemctl"
/usr/bin/chmod +x "$work/hostile/systemctl"
printf 'PATH=%q:$PATH\n: > %q\n' "$work/hostile" "$work/escaped" > "$work/hostile/env.sh"
escaped=$work/escaped
export escaped BASH_ENV=$work/hostile/env.sh
timeout() { : > "$escaped"; }
systemctl() { : > "$escaped"; }
python3() { : > "$escaped"; }
export -f timeout systemctl python3
/usr/bin/bash -c 'systemctl'
[ -e "$escaped" ] || { echo 'witness is not armed' >&2; exit 1; }
/usr/bin/rm -- "$escaped"

# A command named by absolute path would bypass every substitute.
if /usr/bin/sed 1d "$script" | /usr/bin/grep -nE '(^|[[:space:];&|(=])/(usr/)?s?bin/'; then
  echo 'absolute command path in the activation script' >&2
  exit 1
fi

existing=$'[Service]\nEnvironment=EXISTING=1'

setup() { # <label> <guard>
  label=$1 guard=$2 H=$work/$1-$2 dropin=$existing
  case "$guard" in
    memavail) unit=bb-vigilante-memavail.service ;;
    gpu) unit=bb-guardia-gpu.service ;;
    process) unit=bb-guardia-proceso.service ;;
  esac
  binfile=$H/.local/bin/bb-watch
  unitfile=$H/.config/systemd/user/$unit
  dropfile=$H/.config/systemd/user/bb-guardia-proceso.service.d/observar.conf
  switch=$H/.local/share/blackbox/interruptores.json
  /usr/bin/mkdir -p "$H/.local/bin" "$H/.local/share/blackbox" "${dropfile%/*}" "$H/repo/target/release" \
    "$H/repo/systemd" "$H/count" "$H/on" "$H/runtime" "$H/state" "$H/data"
  printf old > "$binfile"
  printf old > "$H/executable"
  printf old-unit > "$unitfile"
  printf old-unit > "$H/running"
  printf '%s\n' "$existing" > "$dropfile"
  modes actuar actuar
  printf '{}' > "$H/.local/share/blackbox/guardia_proceso_estado.json"
  printf new > "$H/repo/target/release/bb-watch"
  printf new-unit > "$H/repo/systemd/$unit"
  [ "$guard" != process ] || printf '\nExecStart=%%h/.local/bin/bb-watch guardia-proceso\n' >> "$H/repo/systemd/$unit"
}
modes() { # <memavail|-> <guardia_gpu|->
  local json= key value
  for key in memavail guardia_gpu; do
    value=$1
    shift
    [ "$value" = - ] || json+=${json:+,}"\"$key\":\"$value\""
  done
  printf '{"modos":{%s}}\n' "$json" > "$switch"
}
# at <point> <count|*> <shell run by that substitute>
at() {
  if [ "$2" = '*' ]; then printf '%s\n' "$3" >> "$H/on/$1"
  else printf 'if [ "$count" = %s ]; then %s\nfi\n' "$2" "$3" >> "$H/on/$1"; fi
}
die() {
  echo "$label $guard: $*"
  /usr/bin/head -c 3000 "$H/out" 2>/dev/null || true
  exit 1
}
clean_env() { # <command>...: a closed list of variables; no inherited functions, BASH_ENV, bus or runtime directory
  /usr/bin/env -i --default-signal=INT,QUIT,TERM,HUP,PIPE HOME="$H" PATH="$mock" LANG=C.UTF-8 \
    XDG_RUNTIME_DIR="$H/runtime" XDG_STATE_HOME="$H/state" BLACKBOX_DATA="$H/data" DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent GUARD="$guard" SCRIPT="$script" "$@"
}
run() { # [activation arguments]; sets rc
  rc=0
  (cd "$H/repo" && clean_env /usr/bin/timeout --kill-after=5s 40s /usr/bin/setsid -w "$mock/bash" "$script" "$@") \
    > "$H/out" 2>&1 < /dev/null || rc=$?
}
content() {
  if [ -f "$1" ] && [ ! -L "$1" ]; then /usr/bin/head -c 200 "$1"
  elif [ -e "$1" ] || [ -L "$1" ]; then echo irregular
  else echo absent; fi
}
current_modes() {
  /usr/bin/timeout 5s /usr/bin/python3 -I -c 'import json,sys
m = json.load(open(sys.argv[1]))["modos"]
print(m.get("memavail", "-") + "/" + m.get("guardia_gpu", "-"))' "$switch"
}
expect() { # <rc> <binary> <unit> <memavail/guardia_gpu>
  [ "$rc" = "$1" ] || die "rc=$rc, expected $1"
  [ "$(content "$binfile")" = "$2" ] || die "binary=$(content "$binfile"), expected $2"
  [ "$(/usr/bin/head -n 1 "$unitfile")" = "$3" ] || die "unit=$(content "$unitfile"), expected $3"
  [ "$(current_modes)" = "$4" ] || die "modes=$(current_modes), expected $4"
  [ "$(content "$dropfile")" = "$dropin" ] || die "drop-in=$(content "$dropfile")"
  [ ! -e "$H/unsafe" ] || die 'both guards disarmed by our own write'
  [ ! -e "$H/lock-inherited" ] || die 'a restarted service inherits the lock'
  ! /usr/bin/grep -q 'command not found' "$H/out" || die 'a command left the substitutes'
  if [ "$1" = 2 ]; then
    /usr/bin/grep -q 'ROLLBACK NOT VERIFIED' "$H/out" || die 'no failure notice'
    /usr/bin/grep -q "$H/scratch/delfos/rust-guardias-rollback" "$H/out" || die 'no backup path'
    /usr/bin/grep -qE 'retry: bash .* --rollback|by hand:' "$H/out" || die 'no manual orders'
  fi
}
untouched() { # refused before any change
  local point
  expect 3 "${1:-old}" old-unit "${2:-actuar/actuar}"
  for point in switch binary unit restart reload; do [ ! -e "$H/count/$point" ] || die "effect before refusal: $point"; done
}
restored() {
  expect 1 old old-unit "${1:-actuar/actuar}"
  [ "$(content "$H/running")" = old-unit ] || die 'old unit not running'
  [ -e "$H/count/settle" ] || die 'the restarted unit was not given time to settle'
}
said() { /usr/bin/grep -q -- "$1" "$H/out" || die "missing message: $1"; }

# --- refusals ---
refusal() { # <label> <guard> <preparation> [binary] [modes] [message]
  setup "$1" "$2"
  eval "$3"
  run "$guard"
  untouched "${4:-old}" "${5:-actuar/actuar}"
  [ -z "${6:-}" ] || said "$6"
}
locked() {
  setup locked "$1"
  exec 8<"$H/.local/share/blackbox"
  /usr/bin/flock -n 8
  run "$guard"
  untouched
  said 'another activation'
}
bad_backup() {
  setup bad_backup memavail
  at backup 1 'printf junk > "${@: -1}"; exit 0'
  run memavail
  untouched
  said 'backup failed'
}
unlocked_forward() {
  setup unlocked_forward memavail
  run memavail
  expect 0 new new-unit actuar/actuar
  /usr/bin/rm -- "$H"/count/*
  printf old > "$binfile"
  printf old-unit > "$unitfile"
  run --forward "$(echo "$H"/scratch/delfos/*)"
  untouched
}

# --- success ---
success() { # <guard>
  setup success "$1"
  case "$guard" in memavail) modes observar actuar ;; gpu) modes actuar off ;; esac
  run "$guard"
  expect 0 new new-unit actuar/actuar
  said 'activation verified'
  [ "$(content "$H/count/observe")" = 1 ] || die 'no observation'
  [ "$guard" != process ] || [ -e "$H/count/settle" ] || die 'the armed instance was not given time to log'
}
success_without_dropin() {
  setup success_without_dropin process
  /usr/bin/rm -- "$dropfile"
  dropin=absent
  run process
  expect 0 new new-unit actuar/actuar
}

# --- a failing forward step ends in a verified rollback ---
failing() { # <label> <guard> <point> <count> <shell> [extra preparation]
  setup "$1" "$2"
  at "$3" "$4" "$5"
  eval "${6:-}"
  run "$guard"
  restored
}
journal_case() { # <label> <guard> <count> <line>
  failing "$1" "$2" journal "$3" ". \"\${0%/*}/lines\"; echo \"$4\"; exit 0"
}
without_binary() {
  setup without_binary memavail
  /usr/bin/rm -- "$binfile"
  at observe 1 'exit 1'
  run memavail
  expect 1 absent old-unit actuar/actuar
}
without_dropin() {
  setup without_dropin process
  /usr/bin/rm -- "$dropfile"
  dropin=absent
  at observe 1 'exit 1'
  run process
  restored
}
previous_mode() { # <label> <guard> <memavail> <guardia_gpu>
  setup "$1" "$2"
  modes "$3" "$4"
  at observe 1 'exit 1'
  run "$guard"
  restored "$3/$4"
}
closed_output() {
  setup closed_output memavail
  at observe 1 '/usr/bin/sleep 0.3; exit 1'
  local codes
  set +e
  (cd "$H/repo" && clean_env "$mock/bash" "$script" memavail 2>&1) | :
  codes=("${PIPESTATUS[@]}")
  set -e
  rc=${codes[0]}
  : > "$H/out"
  restored
}

# --- signals ---
signalled() { # <label> <guard> <signal>
  setup "$1" "$2"
  at observe 1 "kill -$3 -- -\$(< \"\$HOME/parent\"); exec /usr/bin/sleep 30"
  run "$guard"
  restored
}
signals_during_rollback() { # <guard>
  setup signals_during_rollback "$1"
  local burst='for s in INT TERM HUP INT TERM HUP; do kill -$s -- -$(< "$HOME/parent"); /usr/bin/sleep 0.05; done'
  at observe 1 'exit 1'
  at restore '*' "$burst"
  at restart 2 "$burst"
  at settle '*' "$burst"
  [ "$guard" = process ] || at switch 2 "$burst"
  run "$guard"
  restored
}

# The new binary is armed when a late check fails: it must be disarmed before any file is swapped back.
disarmed_while_swapping() {
  setup disarmed_while_swapping memavail
  at isactive 3 'exit 3'
  at restore '*' '! /usr/bin/grep -q "\"memavail\": \"actuar\"" "$HOME/.local/share/blackbox/interruptores.json" ||
    [ "$(< "$HOME/.local/bin/bb-watch")" != new ] || : > "$HOME/armed-during-swap"'
  run memavail
  restored
  [ ! -e "$H/armed-during-swap" ] || die 'the new binary stayed armed while files were restored'
}

# --- the rollback cannot be verified ---
# The backup is damaged during the first restart, which then fails.
damaged() { # <label> <guard> <damage> <binary> <unit> <modes>
  setup "$1" "$2"
  at restart 1 "B=\$(echo \"\$HOME\"/scratch/delfos/*); $3; exit 1"
  run "$guard"
  expect 2 "$4" "$5" "$6"
}
damaged_dropin() {
  setup damaged_dropin process
  at observe 1 '/usr/bin/rm -r "$HOME"/scratch/delfos/*/before/.config/systemd/user/bb-guardia-proceso.service.d; exit 1'
  dropin=$'[Service]\nEnvironment=BB_GUARDIA_DRY_RUN=1'
  run process
  expect 2 old old-unit actuar/actuar
}
# The manifest is damaged after it was verified: the automatic rollback holds it in memory.
manifest_damaged_live() { # <label> <damage>
  failing "$1" memavail restart 1 "B=\$(echo \"\$HOME\"/scratch/delfos/*); $2; exit 1"
}
unverified() { # <label> <guard> <binary> <unit> <modes> <preparation>
  setup "$1" "$2"
  eval "$6"
  run "$guard"
  expect 2 "$3" "$4" "$5"
}

# --- another process changes a switch while we observe ---
set_switch() { # <key> <value>: shell for a hook
  echo "/usr/bin/python3 -I -c 'import json,pathlib; p=pathlib.Path.home()/\".local/share/blackbox/interruptores.json\"; d=json.loads(p.read_text()); d[\"modos\"][\"$1\"]=\"$2\"; p.write_text(json.dumps(d))'"
}
external() { # <label> <guard> <point> <key> <value> <rc> <modes> <message>
  setup "$1" "$2"
  at "$3" 1 "$(set_switch "$4" "$5")"
  run "$guard"
  expect "$6" old old-unit "$7"
  said "$8"
  ! /usr/bin/grep -q 'activation verified' "$H/out" || die 'declared success'
}

# --- the lock ---
second_attempts() { # <label> <point> <count>
  setup "$1" memavail
  local again='for a in memavail gpu process "--rollback $(echo "$HOME"/scratch/delfos/*)"; do
    "$PATH/bash" "$SCRIPT" $a >> "$HOME/second" 2>&1; echo $? >> "$HOME/second-rc"; done'
  [ "$1" = second_in_observation ] || at observe 1 'exit 1'
  at "$2" "$3" "$again"
  run memavail
  if [ "$1" = second_in_observation ]; then expect 0 new new-unit actuar/actuar; else restored; fi
  [ "$(/usr/bin/cat "$H/second-rc")" = $'3\n3\n3\n3' ] || die "second attempts: $(/usr/bin/cat "$H/second" "$H/second-rc")"
}

# --- recovery with --rollback ---
killed() { # <label> <guard>: SIGKILL of the whole run during the observation
  setup "$1" "$2"
  at observe 1 'kill -KILL "$(< "$HOME/parent")"; kill -KILL 0'
  run "$guard"
  [ "$rc" = 137 ] || die "rc=$rc, expected a SIGKILL"
  [ "$(content "$binfile")" = new ] || die 'killed too early'
  B=$(echo "$H"/scratch/delfos/*)
}
recovery() { # <guard>
  killed recovery "$1"
  run --rollback "$B"
  restored
  run --rollback "$B"
  restored
}
recovery_refused() { # <label> <damage> <binary> <unit> <modes>
  killed "$1" memavail
  eval "$2"
  run --rollback "$B"
  expect 2 "$3" "$4" "$5"
}
resum='s=$(/usr/bin/sha256sum "$B/manifest"); echo "${s%% *}" > "$B/manifest.sha256"'
undo_success() {
  setup undo_success memavail
  run memavail
  expect 0 new new-unit actuar/actuar
  run --rollback "$(echo "$H"/scratch/delfos/*)"
  restored
}
live_binary_recovery() {
  setup live_binary_recovery gpu
  printf staged-v2 > "$binfile"
  printf live-v1 > "$H/executable"
  : > "$H/live-is-bin"
  at exe 1 'echo "$HOME/.local/bin/bb-watch (deleted)"; exit 0'
  at observe 1 'exit 1'
  run gpu
  [ "$rc" = 1 ] || die "rc=$rc, expected 1"
  [ "$(content "$binfile")" = live-v1 ] && [ "$(content "$H/executable")" = live-v1 ] || die 'live executable was not restored'
}
last_guard_recovery() {
  setup last_guard_recovery memavail
  modes off actuar
  run memavail
  expect 0 new new-unit actuar/actuar
  modes actuar off
  run --rollback "$(echo "$H"/scratch/delfos/*)"
  [ "$rc" = 2 ] || die "rc=$rc, expected 2"
  [ "$(current_modes)" = actuar/off ] || die "last acting guard lost: $(current_modes)"
  said 'memavail=actuar'
  said 'guardia_gpu=off'
}
restore_write_failure() {
  setup restore_write_failure memavail
  at observe 1 'exit 1'
  at restore 1 'case "$*" in *--remove-destination*) /usr/bin/rm -f "${@: -1}";; esac; exit 1'
  run memavail
  [ "$rc" = 2 ] || die "rc=$rc, expected 2"
  [ "$(content "$binfile")" = new ] || die 'failed restore removed the installed binary'
}
signal_disposition() {
  setup signal_disposition memavail
  at observe 1 'exit 1'
  at restart 2 'v=$(/usr/bin/awk "/^SigIgn:/ {print \$2}" "/proc/$(< "$HOME/parent")/status"); (( (16#$v & 0x4007) == 0x4007 )) || : > "$HOME/signals-not-ignored"'
  run memavail
  restored
  [ ! -e "$H/signals-not-ignored" ] || die 'rollback did not ignore every repeated signal'
}
undo_nothing() {
  setup undo_nothing memavail
  run --rollback "$H/scratch/delfos/none"
  untouched
}

pids=() names=()
queue() {
  local running
  while mapfile -t running < <(jobs -rp) && ((${#running[@]} >= 8)); do wait -n || true; done
  ("$@") > "$work/log/${#pids[@]}" 2>&1 &
  pids+=("$!") names+=("$*")
}

for g in memavail gpu process; do
  queue refusal missing_binary "$g" '/usr/bin/rm -- "$H/repo/target/release/bb-watch"'
  queue refusal missing_unit "$g" '/usr/bin/rm -- "$H/repo/systemd/$unit"'
  queue refusal backup_fails "$g" 'at backup 1 "exit 1"' old actuar/actuar 'backup failed'
  queue success "$g"
  queue failing binary_fails "$g" binary 1 'exit 1'
  queue failing unit_fails "$g" unit 1 'exit 1'
  queue failing reload_fails "$g" reload 1 'exit 1'
  queue failing restart_fails "$g" restart 1 'exit 1'
  queue failing observation_fails "$g" observe 1 'exit 1'
  queue failing deadline "$g" observe 1 'exec /usr/bin/sleep 30' ': > "$H/deadline"'
  queue failing deadline_ignored "$g" observe 1 'trap "" TERM; exec /usr/bin/sleep 30' ': > "$H/deadline"'
  queue signals_during_rollback "$g"
  queue signalled int "$g" INT
  queue recovery "$g"
done
for g in memavail gpu; do
  case "$g" in
    memavail) key=memavail other=guardia_gpu off_other='modes actuar off' obs_other='modes actuar observar'
      no_other='modes actuar -' off_seen=actuar/off obs_seen=actuar/observar no_seen=actuar/- ;;
    gpu) key=guardia_gpu other=memavail off_other='modes off actuar' obs_other='modes observar actuar'
      no_other='modes - actuar' off_seen=off/actuar obs_seen=observar/actuar no_seen=-/actuar ;;
  esac
  queue refusal other_off "$g" "$off_other" old "$off_seen"
  queue refusal other_observar "$g" "$obs_other" old "$obs_seen"
  queue refusal other_missing "$g" "$no_other" old "$no_seen"
  queue refusal other_down "$g" 'at isactive 1 "exit 3"'
  queue refusal target_down "$g" 'at isactive 2 "exit 3"'
  queue locked "$g"
  queue failing disarm_fails "$g" switch 1 'exit 1'
  queue failing arm_fails "$g" switch 2 'exit 1'
  queue failing unit_down_after_arming "$g" isactive 3 'exit 3'
  queue external target_off "$g" observe "$key" off 2 "$([ "$g" = memavail ] && echo off/actuar || echo actuar/off)" 'changed by another'
  queue external target_rearmed "$g" observe "$key" actuar 2 actuar/actuar 'changed by another'
  queue external other_off_observing "$g" observe "$other" off 1 "$off_seen" 'other guard switch changed'
done
queue external target_off_before_disarm memavail backup memavail off 2 off/actuar 'changed by another'
queue refusal process_candidate_legacy process 'printf legacy > "$H/repo/systemd/$unit"' old actuar/actuar 'candidate process unit'
queue refusal target_down process 'at isactive 1 "exit 3"'
queue refusal no_main_process memavail 'at mainpid 1 "echo 0; exit 0"'
queue refusal bad_mode memavail 'modes bogus actuar' old bogus/actuar 'unsupported mode'
queue refusal unreadable_state memavail '/usr/bin/chmod 300 "$H/.local/share/blackbox"'
queue refusal switch_symlink memavail '/usr/bin/mv "$switch" "$H/real.json"; /usr/bin/ln -s "$H/real.json" "$switch"'
queue refusal binary_symlink memavail 'printf old > "$H/real"; /usr/bin/ln -sf "$H/real" "$binfile"' irregular
queue refusal unsafe_dropin memavail 'at dropins 1 "echo /etc/systemd/user/x.conf; exit 0"'
queue refusal usage memavail 'guard=nonsense'
queue bad_backup
queue unlocked_forward
queue success_without_dropin
queue failing hung_switch memavail switch 1 '/usr/bin/python3 "$@"; exec /usr/bin/sleep 30' ': > "$H/deadline"'
queue failing main_pid memavail mainpid 2 'echo 0; exit 0'
queue failing not_active memavail activestate 1 'echo failed; exit 0'
queue failing restarted memavail nrestarts 1 'echo 2; exit 0'
queue failing wrong_binary memavail exe 2 'echo /usr/bin/other; exit 0'
queue failing replaced_before memavail exe 1 'echo "/usr/bin/python3.12 (deleted)"; exit 0' 'at observe 1 "exit 1"'
queue journal_case invalid_switch memavail 1 '$MEM; invalid switch'
queue journal_case not_collected memavail 1 '$MEM; NOT_COLLECTED'
queue journal_case fallback memavail 1 '$MEM plus the embedded fallback'
queue journal_case no_list memavail 1 '${MEM/from data/from elsewhere}'
queue journal_case not_armed memavail 1 '${MEM/mode=observar/mode=off}'
queue journal_case no_memory memavail 1 '${MEM/mem_avail_kib=Some(1)/mem_avail_kib=None}'
queue journal_case no_psi memavail 1 '${MEM/psi_full=Some(1.0)/psi_full=None}'
queue journal_case unread memavail 1 '${MEM/unread=Some(0)/unread=Some(1)}'
queue journal_case rank_error memavail 1 '${MEM/the data file/missing}'
queue journal_case none_eligible memavail 1 '${MEM//Some(3)/Some(0)}'
queue journal_case partly_readable memavail 1 '${MEM/eligible_readable=Some(3)/eligible_readable=Some(2)}'
queue journal_case gpu_not_armed gpu 1 '${GPU/mode=observar/mode=off}'
queue journal_case gpu_no_memory gpu 1 '${GPU/Some(1)/None}'
queue journal_case no_containers gpu 1 '${GPU/containers=1/containers=0}'
queue journal_case missing_link gpu 1 '${GPU/missing=[]/missing=[docker]}'
queue journal_case still_live process 1 '$PROC'
queue journal_case stays_dry process 2 '$DRY'
queue journal_case telemetry_lost process 1 '$DRY; telemetry lost'
queue journal_case sample_discarded process 1 '$DRY; sample discarded'
queue journal_case process_list process 1 '${DRY/from data/from elsewhere}'
queue failing stale_state process startstamp 1 'echo "2999-01-01 00:00:00 UTC"; exit 0'
queue failing dropin_write process mkdir '*' \
  'if [ "$*" = "-p $HOME/.config/systemd/user/bb-guardia-proceso.service.d" ]; then /usr/bin/ln -sf /dev/full "$2/observar.conf"; exit 0; fi'
queue failing dropin_restore process restore 1 'exit 1'
queue failing arming_reload process reload 2 'exit 1'
queue failing arming_restart process restart 2 'exit 1'
queue without_binary
queue without_dropin
queue previous_mode previous_off memavail off actuar
queue previous_mode previous_observar gpu actuar observar
queue closed_output
queue signalled term memavail TERM
queue signalled hup memavail HUP

queue damaged copies_missing memavail '/usr/bin/rm -r "$B/before"' new new-unit observar/actuar
queue damaged copies_dir_unreadable memavail '/usr/bin/chmod 000 "$B/before"' new new-unit observar/actuar
queue damaged copy_unreadable memavail '/usr/bin/chmod 000 "$B/before/.local/bin/bb-watch"' new old-unit observar/actuar
queue damaged copy_altered gpu 'echo junk > "$B/before/.local/bin/bb-watch"' new old-unit actuar/observar
queue damaged unit_copy_missing memavail '/usr/bin/rm "$B/before/.config/systemd/user/$3"' old new-unit observar/actuar
queue damaged_dropin
queue manifest_damaged_live manifest_missing '/usr/bin/rm "$B/manifest"'
queue manifest_damaged_live manifest_empty ': > "$B/manifest"'
queue manifest_damaged_live manifest_unreadable '/usr/bin/chmod 000 "$B/manifest"'
queue manifest_damaged_live manifest_mode 'echo "mode " >> "$B/manifest"'
queue unverified restore_fails memavail new new-unit observar/actuar 'at observe 1 "exit 1"; at restore "*" "exit 1"'
queue unverified restore_fails_after_arming gpu new new-unit actuar/observar \
  'at isactive 3 "exit 3"; at restore "*" "exit 1"'
queue unverified restore_fails_previous_off memavail new new-unit off/actuar \
  'modes off actuar; at observe 1 "exit 1"; at restore "*" "exit 1"'
queue unverified rollback_reload_fails memavail old old-unit actuar/actuar 'at observe 1 "exit 1"; at reload 2 "exit 1"'
queue unverified rollback_restart_fails memavail old old-unit observar/actuar 'at observe 1 "exit 1"; at restart 2 "exit 1"'
queue unverified rollback_unit_down memavail old old-unit observar/actuar \
  'at observe 1 "exit 1"; at activestate 1 "echo failed; exit 0"'
queue unverified rollback_wrong_binary memavail old old-unit observar/actuar \
  'at observe 1 "exit 1"; at exe 2 "echo /usr/bin/other; exit 0"'
queue unverified rollback_rearm_fails memavail old old-unit observar/actuar 'at observe 1 "exit 1"; at switch 2 "exit 1"'
queue unverified rollback_disarm_retried memavail new new-unit observar/actuar \
  'at isactive 3 "exit 3"; at switch 3 "exit 1"; at restore "*" "exit 1"'
queue unverified rollback_disarm_fails memavail new new-unit actuar/actuar \
  'at isactive 3 "exit 3"; at switch 3 "exit 1"; at restore "*" "exit 1"; at switch 4 "exit 1"'
queue disarmed_while_swapping
queue unverified process_restore_fails process new new-unit actuar/actuar \
  'at observe 1 "exit 1"; at restore "*" "exit 1"; dropin=$'\''[Service]\nEnvironment=BB_GUARDIA_DRY_RUN=1'\'

queue second_attempts second_in_observation observe 1
queue second_attempts second_in_rollback restart 2
queue second_attempts second_while_rearming switch 2

queue recovery_refused recovery_no_manifest '/usr/bin/rm "$B/manifest"' new new-unit observar/actuar
queue recovery_refused recovery_no_checksum '/usr/bin/rm "$B/manifest.sha256"' new new-unit observar/actuar
queue recovery_refused recovery_altered_mode '/usr/bin/sed -i "s/^mode actuar/mode off/" "$B/manifest"' new new-unit observar/actuar
queue recovery_refused recovery_invalid_mode "/usr/bin/sed -i 's/^mode actuar/mode bogus/' \"\$B/manifest\"; $resum" \
  new new-unit observar/actuar
queue recovery_refused recovery_truncated "/usr/bin/sed -i '/^end/d' \"\$B/manifest\"; $resum" new new-unit observar/actuar
queue recovery_refused recovery_no_copies '/usr/bin/rm -r "$B/before"' new new-unit observar/actuar
queue undo_success
queue live_binary_recovery
queue last_guard_recovery
queue restore_write_failure
queue signal_disposition
queue undo_nothing

failures=0
for i in "${!pids[@]}"; do
  if ! wait "${pids[i]}"; then
    failures=$((failures + 1))
    printf 'FAIL %s\n' "${names[i]}"
    /usr/bin/cat "$work/log/$i"
  fi
done
[ ! -e "$escaped" ] || { echo 'a command escaped the substitutes through the inherited environment' >&2; exit 1; }
printf '%s cases, %s failed\n' "${#pids[@]}" "$failures"
[ "$failures" = 0 ]
printf '%s\n' 'activation and rollback cases passed'
