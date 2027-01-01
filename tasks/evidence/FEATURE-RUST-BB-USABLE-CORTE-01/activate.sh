#!/usr/bin/env bash
set -euo pipefail
# Run only after integration, with the exact commit to activate.
argument=${1:?expected integrated commit SHA or --rollback}
unit=/etc/systemd/system/bb-usable.service
dropin=/etc/systemd/system/bb-usable.service.d/00-activation.conf
bin=/usr/local/bin/bb-usable
backup= window=0 original_exec= sleep_pid= unit_tmp=
run() { local limit=$1; shift; command timeout -k 2 "$limit" "$@"; }
sudo() { case ${1:-} in -v) command timeout --foreground -k 2 45 sudo "$@" 9>&-;; cat|cmp) run 45 sudo "$@" 9>&-;; *) run 45 sudo "$@";; esac; }
prop() { run 45 systemctl show bb-usable.service -p "$1" --value 9>&-; }
exec_path() {
    local value
    value=$(exec 9>&-; prop ExecStart 9>&-) || return 1
    [[ $value == *path=* ]] || return 1
    value=${value#*path=}
    printf '%s\n' "${value%% *}"
}
install_file() {
    local src=$1 dst=$2 mode=${3:-} tmp=
    tmp=$(sudo mktemp "${dst}.tmp.XXXXXX") || return 1
    if sudo cp -a "$src" "$tmp" && { [[ -z $mode ]] || { sudo chown root:root "$tmp" && sudo chmod "$mode" "$tmp"; }; } \
        && sudo cmp -s "$src" "$tmp" && sudo mv -Tf "$tmp" "$dst" && sudo cmp -s "$src" "$dst"; then
        return 0
    fi
    sudo rm -f "$tmp" >/dev/null 2>&1 || true
    return 1
}
restore() {
    local active= action= actual_exec=
    sudo mkdir -p "${dropin%/*}" && printf '[Unit]\nFailureAction=none\n' | sudo tee "$dropin" >/dev/null || return 1
    sudo systemctl daemon-reload && [[ $(exec 9>&-; prop FailureAction 9>&-) == none ]] || return 1
    install_file "$backup/bb-usable.service" "$unit" || return 1
    install_file "$backup/bb-usable" "$bin" || return 1
    sudo systemctl daemon-reload || return 1
    if ! sudo systemctl restart bb-usable.service; then
        active=$(exec 9>&-; prop ActiveState 9>&-) || return 1
        [[ $active != activating ]] || sudo systemctl stop bb-usable.service || true
        return 1
    fi
    active=$(exec 9>&-; prop ActiveState 9>&-) || return 1; actual_exec=$(exec 9>&-; exec_path 9>&-) || return 1
    [[ $active == active && $actual_exec == "$original_exec" ]] || return 1
    sudo rm -f "$dropin" || return 1
    sudo systemctl daemon-reload || return 1
    active=$(exec 9>&-; prop ActiveState 9>&-) || return 1; action=$(exec 9>&-; prop FailureAction 9>&-) || return 1; actual_exec=$(exec 9>&-; exec_path 9>&-) || return 1
    [[ $active == active && $action == reboot-immediate && $actual_exec == "$original_exec" ]]
}
wait_for() { run "$(( $1 + 10 ))" sleep "$1" 9>&- & sleep_pid=$!; wait "$sleep_pid"; sleep_pid=; }
manual() {
    printf 'ROLLBACK FAILED: monitoring was not established; manual recovery commands:\nbackup=%q\n' "$backup" >&2
    printf '%s\n' 'unit=/etc/systemd/system/bb-usable.service; bin=/usr/local/bin/bb-usable; dropin=/etc/systemd/system/bb-usable.service.d/00-activation.conf' 'sudo mkdir -p "${dropin%/*}" && printf "[Unit]\nFailureAction=none\n" | sudo tee "$dropin" >/dev/null && sudo systemctl daemon-reload && test "$(systemctl show bb-usable.service -p FailureAction --value)" = none && sudo cp -a "$backup/bb-usable.service" "$unit.manual.$$" && sudo cmp -s "$backup/bb-usable.service" "$unit.manual.$$" && sudo mv -Tf "$unit.manual.$$" "$unit" && sudo cp -a "$backup/bb-usable" "$bin.manual.$$" && sudo cmp -s "$backup/bb-usable" "$bin.manual.$$" && sudo mv -Tf "$bin.manual.$$" "$bin" && sudo systemctl daemon-reload && sudo systemctl restart bb-usable.service && test "$(systemctl show bb-usable.service -p ActiveState --value)" = active && systemctl show bb-usable.service -p ExecStart --value | grep -F -- "path=$(sudo cat "$backup/execstart") " && sudo rm -f "$dropin" && sudo systemctl daemon-reload && test "$(systemctl show bb-usable.service -p FailureAction --value)" = reboot-immediate' >&2
}
finish() {
    local status=$?
    trap '' HUP INT TERM; trap - EXIT; set +e
    [[ -z $sleep_pid ]] || { kill "$sleep_pid" 2>/dev/null || true; wait "$sleep_pid" 2>/dev/null || true; }
    [[ -z $unit_tmp ]] || run 45 rm -f "$unit_tmp" 2>/dev/null || true
    if (( window )); then
        if restore; then printf '%s\n' 'Rollback completed and monitoring established' >&2
        else manual; status=1; fi
    fi
    (( status == 0 )) || printf 'Activation failed (exit %s); backup: %s\n' "$status" "${backup:-none}" >&2
    exit "$status"
}
trap finish EXIT
trap 'exit 129' HUP; trap 'exit 130' INT; trap 'exit 143' TERM
exec 9>>"${XDG_RUNTIME_DIR:?expected private runtime directory}/bb-usable-activation.lock"
if [[ $argument == --rollback ]]; then
    printf '%s\n' 'Waiting up to 50 seconds for pending effects to finish before rollback' >&2
    if ! run 52 flock -w 50 9; then
        printf '%s\n' 'Pending effects may still be running; wait and repeat --rollback' >&2; exit 75
    fi
elif ! run 5 flock -n 9; then
    printf '%s\n' 'Activation is already running or an effect is pending' >&2; exit 75
fi
sudo -v
if [[ $argument == --rollback ]]; then
    backup=${2:?expected backup directory}
    original_exec=$(exec 9>&-; sudo cat "$backup/execstart" 9>&-)
    [[ -n $original_exec ]]
    trap '' HUP INT TERM
    if restore; then printf '%s\n' 'Rollback completed and monitoring established'; exit 0; fi
    manual; exit 1
fi
sha=$argument
[[ $sha =~ ^[0-9a-f]{40}$ ]]
cd "$HOME/projects/blackbox"
head_sha=$(exec 9>&-; run 45 git rev-parse HEAD 9>&-); [[ $head_sha == "$sha" ]]
dirty=$(exec 9>&-; run 45 git status --porcelain --untracked-files=all 9>&-); [[ -z $dirty ]]
CARGO_BUILD_JOBS=4 run 1800 python3 "$HOME/projects/delfos/tools/heavy_job.py" cargo build --locked --release --bin bb-usable 9>&-
run 45 ./target/release/bb-usable --self-check 9>&-
run 45 python3 -I -B tools/origen_proceso.py capturar --sin-guardar --motivo prueba --top 1 9>&- >/dev/null
original_active=$(exec 9>&-; prop ActiveState 9>&-); original_action=$(exec 9>&-; prop FailureAction 9>&-); original_exec=$(exec 9>&-; exec_path 9>&-)
[[ $original_active == active && $original_action == reboot-immediate && -n $original_exec ]]
backup=$(sudo mktemp -d /var/backups/bb-usable.XXXXXX); [[ -n $backup ]]
sudo cp -a "$unit" "$bin" "$backup"/
sudo cmp -s "$unit" "$backup/bb-usable.service"
sudo cmp -s "$bin" "$backup/bb-usable"
printf '%s\n' "$original_exec" | sudo tee "$backup/execstart" >/dev/null
saved_exec=$(exec 9>&-; sudo cat "$backup/execstart" 9>&-); [[ $saved_exec == "$original_exec" ]]
printf 'Backup: %s\n' "$backup"
window=1
sudo mkdir -p "${dropin%/*}"
printf '[Unit]\nFailureAction=none\n' | sudo tee "$dropin" >/dev/null
sudo systemctl daemon-reload
action=$(exec 9>&-; prop FailureAction 9>&-); [[ $action == none ]]
install_file target/release/bb-usable "$bin" 0755
unit_tmp=$(exec 9>&-; run 45 mktemp "${XDG_RUNTIME_DIR}/bb-usable.service.XXXXXX" 9>&-)
run 45 sed -e "s|@BB_HOME@/projects/blackbox|$PWD|g" -e "s|@BB_HOME@|$HOME|g" systemd/bb-usable.service 9>&- > "$unit_tmp"
install_file "$unit_tmp" "$unit" 0644
run 45 rm -f "$unit_tmp"; unit_tmp=
sudo systemctl daemon-reload
action=$(exec 9>&-; prop FailureAction 9>&-); [[ $action == none ]]
sudo systemctl stop bb-usable.service
if sudo systemctl start bb-usable.service; then
    :
else
    start_status=$?
    if [[ $start_status == 124 ]]; then
        start_state=$(exec 9>&-; prop ActiveState 9>&-)
        [[ $start_state != activating ]] || sudo systemctl stop bb-usable.service
    fi
    false
fi
invocation=$(exec 9>&-; prop InvocationID 9>&-); [[ -n $invocation ]]
wait_for 420
active=$(exec 9>&-; prop ActiveState 9>&-); result=$(exec 9>&-; prop Result 9>&-); current=$(exec 9>&-; prop InvocationID 9>&-); exec_start=$(exec 9>&-; prop ExecStart 9>&-)
[[ $active == active && $result == success && $current == "$invocation" && $exec_start == *"path=$bin "* ]]
run 45 ./target/release/bb-usable --self-check 9>&-
before=$(exec 9>&-; prop WatchdogTimestampMonotonic 9>&-)
wait_for 45
after=$(exec 9>&-; prop WatchdogTimestampMonotonic 9>&-)
[[ $before =~ ^[0-9]+$ && $after =~ ^[0-9]+$ && $after -gt $before ]]
log=$(exec 9>&-; run 45 journalctl "_SYSTEMD_INVOCATION_ID=$invocation" -o cat --no-pager 9>&-)
uid=$(exec 9>&-; run 45 id -u 9>&-)
run 45 awk -v root="$PWD" -v uid="$uid" '
{ if (index($0,"sonda sana de referencia")) a=1;
  if (index($0,"de " root "/data/procesos_protegidos.json")) b=1;
  if (index($0,"auxiliary identity: uid=" uid " ")) c=1;
  if ($0 ~ /ORIGEN NO CARGADO|ESCALON FALLO|COPIA DE RESPALDO|did not start|stuck for|sin DISPLAY/) bad=1;
  if (match($0,/latencia del escritorio: [0-9]+ ms/)) { x=substr($0,RSTART,RLENGTH); sub(/.*: /,"",x); sub(/ ms/,"",x); ms=x+0; seen=1 } }
END { if (!a || !b || !c || bad || !seen || ms >= 5000) exit 1 }
' 9>&- <<<"$log"
pid=$(exec 9>&-; prop MainPID 9>&-); [[ $pid =~ ^[1-9][0-9]*$ ]]
threads=$(exec 9>&-; run 45 ps -T -p "$pid" -o tid= -o comm= 9>&-)
observer= recorder=
while read -r tid name; do
    [[ $name == observer ]] && observer=$tid
    [[ $name == recorder ]] && recorder=$tid
done <<<"$threads"
[[ $observer =~ ^[1-9][0-9]*$ && $recorder =~ ^[1-9][0-9]*$ ]]
for tid in "$observer" "$recorder"; do
    status=$(exec 9>&-; run 45 cat "/proc/$pid/task/$tid/status" 9>&-)
    fsuid=$(exec 9>&-; run 45 awk '/^Uid:/{print $5}' 9>&- <<<"$status")
    [[ $fsuid == "$uid" ]]
done
# Re-arm the same invocation, checking immediately on both sides of the reload.
sudo rm "$dropin"
current=$(exec 9>&-; prop InvocationID 9>&-); [[ $current == "$invocation" ]]
sudo systemctl daemon-reload
current=$(exec 9>&-; prop InvocationID 9>&-); action=$(exec 9>&-; prop FailureAction 9>&-); active=$(exec 9>&-; prop ActiveState 9>&-)
[[ $current == "$invocation" && $action == reboot-immediate && $active == active ]]
window=0
printf 'ACTIVATED. Backup: %s\n' "$backup"
