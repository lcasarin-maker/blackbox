#!/usr/bin/env bash
# Usage: activation.sh activate NEW_BINARY NEW_UNIT | rollback BACKUP_DIRECTORY
# The caller supplies already-built files.
# Exit status: 0 the requested change is accredited; 1 activation failed and the previous
# installation is accredited again; 2 not accredited, manual steps are printed;
# 3 stopped before changing anything; any other status: check the service and use the backup.
# No `set -e`: it is ignored inside conditions, so every step is checked explicitly.
set -u
trap '' PIPE # a closed pipe must not kill a restoration
unset CDPATH # it would redirect the relative `cd` into a backup

abort() { printf 'Stopped without changes: %s\n' "$*" >&2; exit 3; }
trap 'abort interrupted' INT TERM HUP
test -n "${HOME:-}" || abort 'HOME is not set' # `set -u` would exit 1, a reserved status

service=bb-watch-thermal.service
binary=$HOME/.local/bin/bb-watch
unit_dir=$HOME/.config/systemd/user
unit=$unit_dir/$service
state=${XDG_STATE_HOME:-$HOME/.local/state}/blackbox/backups
settle=8    # seconds; longer than RestartSec, so a restart shows
deadline=30 # seconds to accredit a started service

# One run at a time, from the first check to the end of any restoration.
lock() { test -d "$unit_dir" && exec 9<"$unit_dir" && flock --nonblock 9; }

# Every systemctl call is bounded and never hands the lock (descriptor 9) down.
sc() {
    local limit=30
    test "$1" != stop || limit=90 # the unit allows 60 s to stop
    timeout --kill-after=5 "$limit" systemctl --user "$@" 9>&-
}

# Prints the data directory of the running service, or nothing if it is not running.
live_data() {
    local pid
    pid=$(sc show "$service" --property=MainPID --value) || return 1
    python3 -I - "$pid" <<'PY'
import os, sys
pid = int(sys.argv[1])
if pid <= 1:
    raise SystemExit(0)
raw = open(f'/proc/{pid}/environ', 'rb').read().split(b'\0')
env = dict(item.split(b'=', 1) for item in raw if b'=' in item)
home = env.get(b'HOME', b'/tmp')
if home != os.fsencode(os.environ['HOME']):
    raise SystemExit('service HOME differs from caller HOME')
root = env.get(b'BLACKBOX_DATA') or os.path.join(home, b'.local/share/blackbox')
if not os.path.isabs(root):
    root = os.path.join(os.fsencode(os.readlink(f'/proc/{pid}/cwd')), root)
if b'\n' in root:
    raise SystemExit('invalid service data directory')
print(os.fsdecode(root))
PY
}

# inspect_data DIRECTORY IDENTITY_OR_EMPTY before|stopped
# Rejects legacy entries and, once stopped, a pending intention. Prints the identity.
inspect_data() {
    python3 -I - "$@" <<'PY'
import os, stat, sys
path, expected, phase = sys.argv[1:4]
suffix = ' after stop' if phase == 'stopped' else ''
fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
info = os.fstat(fd)
identity = f'{info.st_dev}:{info.st_ino}'
if expected and identity != expected:
    raise SystemExit('service data directory changed')
if phase == 'stopped':
    try:
        os.stat('accion_termica_intencion', dir_fd=fd, follow_symlinks=False)
    except FileNotFoundError:
        pass
    else:
        raise SystemExit('thermal intention remains after stop')
try:
    oldlist = os.open('acciones_termicas_congeladas.json', os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=fd)
except FileNotFoundError:
    pass
else:
    with os.fdopen(oldlist, 'rb') as stream:
        if not stat.S_ISREG(os.fstat(oldlist).st_mode) or b''.join(stream.read(65537).split()) != b'[]':
            raise SystemExit('legacy list is not empty or not a regular file' + suffix)
try:
    oldfd = os.open('acciones_termicas_intenciones', os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=fd)
except FileNotFoundError:
    pass
else:
    with os.scandir(oldfd) as entries:
        if next(entries, None) is not None:
            raise SystemExit('legacy intentions remain' + suffix)
print(identity)
PY
}

no_legacy_readers() {
    grep -rlE 'aviso_termico|accion_termica' "$unit_dir"
    test $? -eq 1 # 0 means a reader was found, 2 that the search failed
}

# The new binary must run and describe itself, and systemd must accept the new unit.
check_new() {
    local run=$1 help
    test -f "$1" && test -s "$1" && test -f "$2" && test -s "$2" || return 1
    [[ $run == */* ]] || run=./$run
    help=$(timeout --kill-after=5 10 "$run" --help 2>&1 9>&-) && [[ $help == *'bb-watch thermal'* ]] || return 1
    timeout --kill-after=5 30 systemd-analyze --user verify "$2" 9>&-
}

# The manifest is written last, so an interrupted backup never passes check_backup.
make_backup() {
    mkdir -p "$state" && backup=$(mktemp -d "$state/thermal-XXXXXXXX") || return 1
    cp -pL "$binary" "$backup/bb-watch" && cp -pL "$unit" "$backup/$service" &&
        cmp -s "$binary" "$backup/bb-watch" && cmp -s "$unit" "$backup/$service" &&
        printf '%s\n' "$data" >"$backup/data-dir" &&
        (cd -- "$backup" && sha256sum bb-watch "$service" data-dir >manifest)
}

check_backup() {
    local name
    for name in bb-watch "$service" data-dir manifest; do
        test -f "$backup/$name" && test -s "$backup/$name" && test -r "$backup/$name" || return 1
    done
    python3 -I -c 'import re,sys; rows=open(sys.argv[1]).read().splitlines(); names=[m.group(1) for r in rows if (m:=re.fullmatch(r"[0-9a-f]{64}  (.+)", r))]; sys.exit(sorted(names) != sorted(sys.argv[2:]) or len(rows) != len(names))' "$backup/manifest" bb-watch "$service" data-dir &&
        (cd -- "$backup" && sha256sum --check --strict --quiet manifest)
}

# put BINARY UNIT: installs both and compares them by content.
put() {
    local ok=0
    install -m 755 "$1" "$binary" || ok=1
    install -m 644 "$2" "$unit" || ok=1
    cmp -s "$1" "$binary" || ok=1
    cmp -s "$2" "$unit" || ok=1
    return "$ok"
}

# A completed cycle of this very process: the daemon prints alert_state after acting.
cycle_logged() {
    local invocation lines
    invocation=$(sc show "$service" --property=InvocationID --value) && test -n "$invocation" || return 1
    lines=$(timeout --kill-after=5 10 journalctl --user --no-pager --output=cat \
        "_SYSTEMD_INVOCATION_ID=$invocation" "_PID=$1" 9>&-) && [[ $lines == *alert_state=* ]]
}

# accept active|cycle: the same process stays active for `settle` seconds, without
# restarts and running the installed binary; `cycle` also requires a completed cycle.
accept() {
    local first now pid second
    first=$(sc show "$service" --property=ActiveState,MainPID,NRestarts) || return 1
    [[ $first == *ActiveState=active* && $first =~ MainPID=([1-9][0-9]*) ]] || return 1
    pid=${BASH_REMATCH[1]}
    for ((second = 1; second <= deadline; second++)); do
        sleep 1 9>&-
        now=$(sc show "$service" --property=ActiveState,MainPID,NRestarts) && [[ $now == "$first" ]] || return 1
        ((second >= settle)) || continue
        test "/proc/$pid/exe" -ef "$binary" || return 1
        test "$1" = cycle || return 0
        cycle_logged "$pid" && return 0
    done
    return 1
}

# Reinstates the backup and accredits it. It never replaces the program while an
# intention remains, because nobody would thaw the slice, and it always tries to start.
restore() {
    local ok=1
    if sc stop "$service" && inspect_data "$data" "$identity" stopped >/dev/null && check_backup; then
        put "$backup/bb-watch" "$backup/$service" || ok=0
        sc daemon-reload || ok=0
    else
        ok=0
    fi
    sc start "$service" || ok=0
    test "$ok" = 1 && accept active
}

unaccredited() {
    printf '%s\n' \
        "NOT ACCREDITED: check the thermal governor now. Backup: $backup" \
        "1. If $data/accion_termica_intencion exists, run: systemctl --user start $service" \
        '   and wait until the file is gone, so that the slice is thawed.' \
        "2. Run: bash $(printf '%q rollback %q' "$0" "$backup")" >&2
    timeout --kill-after=5 10 notify-send --urgency=critical 'blackbox thermal governor' \
        'Change not accredited: manual recovery needed' 9>&-
    exit 2
}

# Only for an activation that failed or was interrupted once the service was being changed.
recover() {
    trap '' INT TERM HUP # repeated signals must not cut the restoration
    printf 'Activation failed (%s); restoring %s\n' "$1" "$backup" >&2
    restore || unaccredited
    printf 'Previous installation restored and active.\n' >&2
    exit 1
}

activate() {
    test -f "$binary" && test -s "$binary" && test -f "$unit" && test -s "$unit" ||
        abort 'installed binary or unit missing or empty'
    check_new "$1" "$2" || abort 'new binary or unit rejected'
    data=$(live_data) && test -n "$data" || abort 'cannot read the running service'
    identity=$(inspect_data "$data" '' before) || abort 'data directory rejected'
    no_legacy_readers || abort 'legacy reader found or user units unreadable'
    make_backup && check_backup || abort 'cannot create or verify the backup'
    printf 'Backup: %s\n' "$backup"
    trap 'recover signal' INT TERM HUP
    sc stop "$service" || recover 'stop failed'
    # A successful stop is insufficient if its recovery left an intention.
    inspect_data "$data" "$identity" stopped >/dev/null || recover 'data not clean after stop'
    put "$1" "$2" || recover 'install failed'
    sc daemon-reload || recover 'daemon-reload failed'
    sc start "$service" || recover 'start failed'
    accept cycle || recover 'new executor not accredited'
    trap '' INT TERM HUP
    printf 'Activation accredited.\n'
    exit 0
}

# Works with the service dead and with the installed files damaged or missing.
rollback() {
    backup=$1
    check_backup || abort 'backup missing, empty, unreadable or altered'
    data=$(live_data) || abort 'cannot query the service'
    test -n "$data" || data=$(<"$backup/data-dir")
    identity=$(inspect_data "$data" '' before) || abort 'data directory rejected'
    no_legacy_readers || abort 'legacy reader found or user units unreadable'
    trap '' INT TERM HUP
    restore || unaccredited
    printf 'Rollback accredited.\n'
    exit 0
}

case "${1-}:$#" in
    activate:3 | rollback:2) ;;
    *) abort 'usage: activation.sh activate NEW_BINARY NEW_UNIT | rollback BACKUP_DIRECTORY' ;;
esac
lock || abort 'another run is in progress or the user unit directory is missing'
"$@"
