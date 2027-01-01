#!/usr/bin/env python3
"""Exercise activation and rollback with isolated command substitutes.

Every case runs under `env -i` with a closed variable list and a PATH that holds
only substitutes. The "service" is a real process of a tiny compiled fixture, so
that /proc/PID/exe and /proc/PID/environ behave as they do for the real one.
ACTIVATION_SCRIPT selects another script (mutants, or a base for the red run);
ACTIVATION_BASE=1 marks a base that never had time limits.
"""
import concurrent.futures
import datetime
import json
import fcntl
import hashlib
import os
import pathlib
import re
import shutil
import signal
import subprocess
import tempfile
import time
import unittest

SCRIPT = pathlib.Path(os.environ.get('ACTIVATION_SCRIPT') or
                      pathlib.Path(__file__).with_name('activation.sh')).resolve()
UNIT = 'bb-watch-thermal.service'
SUBSTITUTES = ('systemctl', 'journalctl', 'systemd-analyze', 'notify-send', 'timeout', 'sleep', 'flock',
               'python3', 'grep', 'mkdir', 'mktemp', 'cp', 'cmp', 'sha256sum', 'install',
               'systemd-run', 'sudo')
WORKERS = 16

FIXTURE = r'''
#include <stdio.h>
#include <string.h>
#include <unistd.h>
int main(int argc, char **argv) {
    if (argc > 1 && strcmp(argv[1], "--help") == 0) { puts("usage: bb-watch thermal"); return 0; }
    for (;;) pause();
}
'''

# One stand-in for every external command. It must never change PATH: anything it
# starts through PATH has to resolve to another stand-in.
FAKE = r'''#!/bin/sh
name=${0##*/}
op=$name
bin=$HOME/.local/bin/bb-watch
case $name in
  sudo|systemd-run) printf '%s\n' "$name" >> "$LAB/escaped"; exit 91;;
  systemctl)
    for arg; do case $arg in show|stop|start|daemon-reload|status) op=systemctl:$arg; break;; esac; done
    [ -n "${BOUNDED:-}" ] || echo "$op" >> "$LAB/unbounded";;
esac
number() { value=0; [ ! -f "$LAB/$1" ] || read -r value < "$LAB/$1"; }
number "n/$op"; value=$((value + 1)); printf '%s\n' "$value" > "$LAB/n/$op"
key=$op:$value
printf '%s\n' "$key" >> "$LAB/calls"
listed() { case " $1 " in *" $key "*|*" $op "*) return 0;; esac; return 1; }
is() { /usr/bin/cmp -s "$bin" "$LAB/$1-binary"; }

service() { number svc.pid; pid=$value; [ -e "/proc/$pid/exe" ] || pid=0; }
kill_service() {
  service; [ "$pid" != 0 ] || return 0
  case $(/usr/bin/readlink "/proc/$pid/exe") in "$LAB"/*) kill -KILL "$pid";; *) return 0;; esac
  while [ -e "/proc/$pid/exe" ]; do /usr/bin/sleep 0.01; done
}
spawn() {
  image=$bin
  [ -z "${STALE_EXE:-}" ] || ! is new || image=$LAB/stale-binary
  /usr/bin/env -i HOME="$HOME" BLACKBOX_DATA="$SERVICE_DATA" "$image" daemon </dev/null >/dev/null 2>&1 &
  child=$!
  tries=0
  while [ ! "/proc/$child/exe" -ef "$image" ] && [ -e "/proc/$child/exe" ] && [ $tries -lt 500 ]; do
    /usr/bin/sleep 0.01; tries=$((tries + 1))
  done
  echo "$child" > "$LAB/svc.pid"; echo "$child" >> "$LAB/spawned"
}

act() {
  case $op in
    systemctl:show)
      service
      props=; bare=
      for arg; do case $arg in --property=*) props=,${arg#--property=},;; --value) bare=1;; esac; done
      number restarts; restarts=$value
      number invocation; invocation=$value
      state=inactive; [ "$pid" = 0 ] || state=active
      for pair in "MainPID=$pid" "NRestarts=$restarts" "ActiveState=$state" "InvocationID=inv-$invocation"; do
        case $props in *,"${pair%%=*}",*)
          if [ -n "$bare" ]; then echo "${pair#*=}"; else echo "$pair"; fi;;
        esac
      done;;
    systemctl:stop)
      kill_service; echo 0 > "$LAB/svc.pid"
      if [ -n "${LEGACY_ON_STOP:-}" ]; then
        /usr/bin/mkdir -p "$SERVICE_DATA/acciones_termicas_intenciones"
        echo instance > "$SERVICE_DATA/acciones_termicas_intenciones/old.scope"
      fi;;
    systemctl:start)
      service
      if [ "$pid" = 0 ]; then
        spawn
        echo 0 > "$LAB/restarts"; echo 0 > "$LAB/ticks"
        number invocation; echo $((value + 1)) > "$LAB/invocation"
      fi
      if [ -n "${INTENT_ON_START:-}" ] && is new; then
        echo instance > "$SERVICE_DATA/accion_termica_intencion"
      fi;;
    systemctl:daemon-reload) ;;
    systemctl:status) ;;  # right after start it races with a process that is about to die
    journalctl)
      service; number invocation
      want_pid=; want_invocation=
      for arg; do case $arg in
        _PID=*) want_pid=${arg#*=};;
        _SYSTEMD_INVOCATION_ID=*) want_invocation=${arg#*=};;
      esac; done
      [ "$want_pid" = "$pid" ] && [ "$want_invocation" = "inv-$value" ] || return 0
      case ${NO_CYCLE:-} in all) return 0;; new) ! is new || return 0;; esac
      echo 'status=OK alert_state=normal cpu_quota=400%';;
    sleep)
      [ -n "${DIE:-}" ] && is "${DIE_BIN:-new}" || return 0
      number ticks; echo $((value + 1)) > "$LAB/ticks"
      [ $((value + 1)) = "${DIE_TICK:-1}" ] || return 0
      case $DIE in
        dead) kill_service;;
        restart) kill_service; spawn; echo 1 > "$LAB/restarts";;
        counter) echo 1 > "$LAB/restarts";;
      esac;;
    systemd-analyze)
      for arg; do file=$arg; done
      /usr/bin/grep -q '^ExecStart=' "$file";;
    notify-send) ;;
    *) "/usr/bin/$name" "$@";;
  esac
}

if [ -n "${PROBE_LOCK:-}" ] && [ "$name" != flock ]; then
  ! /usr/bin/flock -n "$HOME/.config/systemd/user" /usr/bin/true 9>&- || echo "$key" >> "$LAB/unlocked"
fi
if [ "$key" = "${DAMAGE_AT:-}" ]; then
  for file in "$XDG_STATE_HOME"/blackbox/backups/*/bb-watch; do
    /usr/bin/chmod 600 "$file"
    case $DAMAGE in
      empty) : > "$file";;
      missing) /usr/bin/rm "$file";;
      unreadable) /usr/bin/chmod 000 "$file";;
    esac
  done
fi

fire() {
  for spec in ${SIGNAL:-}; do
    [ "${spec%%=*}" = "$key" ] || continue
    read -r target < "$LAB/script.pid"
    [ -z "${GROUP:-}" ] || target=-$target
    old_ifs=$IFS; IFS=,
    for sig in ${spec#*=}; do kill -s "$sig" -- "$target"; done
    IFS=$old_ifs
  done
}
# SIGKILL is sent after the command took effect, the others while the script waits for it.
late=
case ${SIGNAL:-} in *KILL*) late=1;; esac
[ -n "$late" ] || fire

if listed "${FAIL:-}"; then [ "$name" != grep ] || exit 2; exit 1; fi
if listed "${HANG:-}"; then exec /usr/bin/sleep 8; fi

if [ "$name" = timeout ]; then
  shift; limit=$1; shift
  case $1 in */*) found=$1;; *) found=$(command -v "$1");; esac
  case $found in "$LAB"/*) ;; *) echo "outside $1" >> "$LAB/escaped"; exit 91;; esac
  BOUNDED=$limit; export BOUNDED
  echo "$limit $*" >> "$LAB/bounds"
  exec /usr/bin/timeout --kill-after=1 "${HANG_LIMIT:-20}" "$@"
fi

act "$@"
status=$?
[ -z "$late" ] || fire
exit $status
'''

# Sourced by the script's own shell: records its PID and any command with no stand-in.
WITNESS = '''echo $$ > "$LAB/script.pid"
command_not_found_handle() { echo "not substituted: $1" >> "$LAB/escaped"; return 127; }
'''

OLD_UNIT = '[Service]\nExecStart=/old\n'
NEW_UNIT = '[Service]\nExecStart=/new\n'
FIXTURES = None


def setUpModule():
    global FIXTURES
    FIXTURES = pathlib.Path(os.path.realpath(tempfile.mkdtemp(prefix='activation-fixtures-')))
    (FIXTURES / 'fixture.c').write_text(FIXTURE)
    subprocess.run(['/usr/bin/cc', '-o', str(FIXTURES / 'base'), str(FIXTURES / 'fixture.c')], check=True)
    base = (FIXTURES / 'base').read_bytes()
    # Everything executable is written here, before any thread forks, and hard linked later.
    for name, content in (('old', base + b'old'), ('new', base + b'new'), ('stale', base + b'stale'),
                          ('fake', FAKE.encode()), ('bad-help', b'#!/bin/sh\nexit 1\n'),
                          ('other-help', b'#!/bin/sh\necho usage: something else\n')):
        (FIXTURES / name).write_bytes(content)
        (FIXTURES / name).chmod(0o555)
    assert_isolated()


def tearDownModule():
    shutil.rmtree(FIXTURES)


def assert_isolated():
    """Abort before the first case if a dangerous command could resolve to a real one."""
    lab = Lab()
    try:
        names = 'systemctl systemd-run systemd-analyze notify-send sudo journalctl'
        shown = subprocess.run(['/usr/bin/env', '-i', *lab.assignments(), '/usr/bin/bash', '-c',
                                f'command -v {names}'], env={}, capture_output=True, text=True, check=True)
        found = shown.stdout.split()
        if found != [str(lab.bin / name) for name in names.split()]:
            raise RuntimeError(f'isolation failed: {found}')
    finally:
        lab.close()


class Lab:
    def __init__(self):
        self.root = pathlib.Path(os.path.realpath(tempfile.mkdtemp(prefix='activation-')))
        self.home = self.root / 'home'
        self.data = self.root / 'service-data'
        self.console = self.root / 'console-data'
        self.bin = self.root / 'bin'
        self.unit_dir = self.home / '.config/systemd/user'
        self.state_home = self.root / 'state'
        self.backups = self.state_home / 'blackbox/backups'
        for path in (self.home / '.local/bin', self.unit_dir, self.data, self.console, self.bin,
                     self.root / 'n', self.root / 'runtime'):
            path.mkdir(parents=True)
        for name in SUBSTITUTES:
            os.link(FIXTURES / 'fake', self.bin / name)
        for name in ('old', 'new', 'stale'):
            os.link(FIXTURES / name, self.root / f'{name}-binary')
        self.binary = self.home / '.local/bin/bb-watch'
        self.unit = self.unit_dir / UNIT
        os.link(FIXTURES / 'old', self.binary)
        self.unit.write_text(OLD_UNIT)
        self.new_binary = self.root / 'new-binary'
        self.new_unit = self.root / 'new.service'
        self.new_unit.write_text(NEW_UNIT)
        (self.root / 'witness.sh').write_text(WITNESS)
        self.process = None

    def start_old_service(self):
        self.process = subprocess.Popen([str(self.binary), 'daemon'],
                                        env={'HOME': str(self.home), 'BLACKBOX_DATA': str(self.data)})
        (self.root / 'svc.pid').write_text(f'{self.process.pid}\n')
        return self

    def assignments(self, **hooks):
        env = {'HOME': self.home, 'XDG_STATE_HOME': self.state_home, 'XDG_RUNTIME_DIR': self.root / 'runtime',
               'DBUS_SESSION_BUS_ADDRESS': 'unix:path=/nonexistent', 'BLACKBOX_DATA': self.console,
               'SERVICE_DATA': self.data, 'LAB': self.root, 'PATH': self.bin,
               'BASH_ENV': self.root / 'witness.sh', **hooks}
        return [f'{key}={value}' for key, value in env.items()]

    def launch(self, *args, **hooks):
        shutil.rmtree(self.root / 'n')
        (self.root / 'n').mkdir()
        (self.root / 'calls').write_text('')
        command = ['/usr/bin/env', '-i', *self.assignments(**hooks), '/usr/bin/bash', str(SCRIPT), *map(str, args)]
        with open(self.root / 'stdout', 'w') as out, open(self.root / 'stderr', 'w') as err:
            return subprocess.Popen(command, env={}, stdin=subprocess.DEVNULL, stdout=out, stderr=err,
                                    start_new_session=True)

    def finish(self, process):
        try:
            code = process.wait(timeout=90)
        except subprocess.TimeoutExpired:
            os.killpg(process.pid, signal.SIGKILL)
            raise AssertionError(f'script hung; calls: {self.calls()[-5:]}')
        escaped = self.root / 'escaped'
        if escaped.exists():
            raise AssertionError(f'left the substitutes: {escaped.read_text()}')
        self.code = code
        self.out = (self.root / 'stdout').read_text()
        self.err = (self.root / 'stderr').read_text()
        return code

    def run(self, *args, **hooks):
        return self.finish(self.launch(*args, **hooks))

    def activate(self, **hooks):
        return self.run('activate', self.new_binary, self.new_unit, **hooks)

    def backup(self):
        (path,) = self.backups.iterdir()
        return path

    def calls(self):
        return (self.root / 'calls').read_text().split()

    def label(self, path):
        try:
            content = pathlib.Path(path).read_bytes()
        except OSError:
            return 'missing'
        for name in ('old', 'new', 'stale'):
            if content == (FIXTURES / name).read_bytes():
                return name
        return {OLD_UNIT.encode(): 'old', NEW_UNIT.encode(): 'new', b'': 'empty'}.get(content, 'other')

    def running(self):
        pid = int((self.root / 'svc.pid').read_text())
        label = self.label(f'/proc/{pid}/exe') if pid else 'missing'
        return None if label == 'missing' else label

    def files(self):
        return self.label(self.binary), self.label(self.unit)

    def state(self):
        return (*self.files(), self.running())

    def lock_free(self):
        fd = os.open(self.unit_dir, os.O_RDONLY)
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            return True
        except BlockingIOError:
            return False
        finally:
            os.close(fd)

    def close(self):
        spawned = self.root / 'spawned'
        for pid in spawned.read_text().split() if spawned.exists() else ():
            try:
                if os.readlink(f'/proc/{pid}/exe').startswith(f'{self.root}/'):
                    os.kill(int(pid), signal.SIGKILL)
            except OSError:
                pass
        if self.process:
            self.process.kill()
            self.process.wait()
        if self.backups.exists():
            for path in (self.backups, *self.backups.rglob('*')):
                path.chmod(0o700)
        shutil.rmtree(self.root)


def check(lab, code, running=..., note=''):
    """Exit status, binary, unit and final service state must agree with each other."""
    context = f'{note} calls={lab.calls()[-6:]} stderr={lab.err[-600:]}'
    assert lab.code == code, f'exit {lab.code}, expected {code}; {context}'
    if code in (0, 1):
        expected = 'new' if code == 0 else 'old'
        assert lab.state() == (expected,) * 3, f'state {lab.state()}; {context}'
    elif code == 2:
        assert 'NOT ACCREDITED' in lab.err and 'systemctl --user start' in lab.err, context
        assert set(lab.files()) <= {'old', 'new'}, f'files {lab.files()}; {context}'
        assert any(call.startswith('systemctl:start') or call.startswith('timeout') for call in lab.calls()), context
    if running is not ...:
        assert lab.running() == running, f'service {lab.running()}, expected {running}; {context}'
    bounded(lab)


def bounded(lab):
    if os.environ.get('ACTIVATION_BASE'):
        return  # a base script has no limits at all; that must not hide the defect being recorded
    unbounded = lab.root / 'unbounded'
    assert not unbounded.exists(), f'systemctl without a time limit: {unbounded.read_text()}'


def rolled_back(lab):
    """An explicit rollback that is accredited."""
    assert (lab.code, lab.state()) == (0, ('old',) * 3), f'{lab.code} {lab.state()} {lab.calls()[-6:]} {lab.err[-600:]}'
    bounded(lab)


def unchanged(lab, before, note=''):
    check(lab, 3, note=note)
    assert lab.state() == before, f'{note} state {lab.state()} was {before}; stderr={lab.err}'
    assert not [c for c in lab.calls() if c.startswith(('systemctl:stop', 'systemctl:start'))], note


class Base(unittest.TestCase):
    def lab(self, service=True):
        lab = Lab()
        self.addCleanup(lab.close)
        return lab.start_old_service() if service else lab

    def activated(self):
        lab = self.lab()
        lab.activate()
        check(lab, 0)
        return lab

    def sweep(self, cases, body):
        """Run body(lab, case) for every case in parallel, each in its own lab."""
        def one(case):
            lab = Lab().start_old_service()
            try:
                body(lab, case)
            except Exception as error:  # reported per case below
                return case, error
            finally:
                lab.close()
        self.assertTrue(cases)
        with concurrent.futures.ThreadPoolExecutor(WORKERS) as pool:
            failures = [result for result in pool.map(one, cases) if result]
        if failures:
            self.fail(f'{len(failures)} of {len(cases)} cases:\n' +
                      '\n'.join(f'{case}: {error}' for case, error in failures[:12]))


class Defects(Base):
    """One test per reported defect; each one fails on the previous script."""

    def test_1_rollback_with_a_dead_service_uses_the_recorded_data_directory(self):
        lab = self.activated()
        backup = lab.backup()
        os.kill(int((lab.root / 'svc.pid').read_text()), signal.SIGKILL)
        while lab.running():
            time.sleep(0.01)
        (lab.root / 'svc.pid').write_text('0\n')
        lab.run('rollback', backup)
        rolled_back(lab)

    def test_2_term_or_hup_after_stop_restarts_the_governor(self):
        for name in ('TERM', 'HUP', 'INT'):
            with self.subTest(signal=name):
                lab = self.lab()
                lab.activate(SIGNAL=f'systemctl:stop:1={name}')
                check(lab, 1)

    def test_3_an_empty_new_binary_is_rejected_before_any_change(self):
        lab = self.lab()
        empty = lab.root / 'empty'
        empty.write_bytes(b'')
        empty.chmod(0o755)
        before = lab.state()
        lab.run('activate', empty, lab.new_unit)
        unchanged(lab, before)

    def test_4_a_process_that_dies_after_starting_is_not_accredited(self):
        lab = self.lab()
        lab.activate(DIE='dead')
        check(lab, 1)

    def test_5_an_unaccredited_restoration_has_its_own_status_and_manual_steps(self):
        lab = self.lab()
        lab.activate(FAIL='systemctl:start')
        check(lab, 2, running=None)
        self.assertNotIn('install -m 755', lab.err)
        self.assertIn('notify-send', ' '.join(lab.calls()))


class Phases(Base):
    FORCED = {'DIE': 'dead'}  # the new process dies at once, so activation restores

    def phases(self, mode='activate', **hooks):
        """Calls of one clean run, split where the service starts being changed."""
        lab = self.activated() if mode == 'rollback' else self.lab()
        if mode == 'rollback':
            lab.run('rollback', lab.backup(), **hooks)
        else:
            lab.activate(**hooks)
        calls = lab.calls()
        stop = calls.index('systemctl:stop:1') - 1  # its `timeout` wrapper
        restore = calls.index('systemctl:stop:2') - 1 if 'systemctl:stop:2' in calls else len(calls)
        return calls[:stop], calls[stop:restore], calls[restore:]

    def rollback_lab(self, lab):
        lab.activate()
        check(lab, 0)
        return lab.backup()


class Faults(Phases):
    def test_each_external_command_of_activation(self):
        pre, forward, _ = self.phases()
        # The cycle query is retried on the next second: invocation ID, then journal.
        retried = set(forward[-4:]) | {call for call in forward if call.startswith('sleep:')}
        self.assertTrue(forward[-1].startswith('journalctl:'), forward)

        def body(lab, call):
            before = lab.state()
            lab.activate(FAIL=call)
            if call in pre:
                unchanged(lab, before)
            else:
                check(lab, 0 if call in retried else 1)
        self.sweep(pre + forward, body)

    def test_each_external_command_of_the_restoration(self):
        _, _, restore = self.phases(**self.FORCED)

        def body(lab, call):
            lab.activate(FAIL=call, **self.FORCED)
            if call.startswith('sleep:'):
                check(lab, 1)
                return
            after_wrapper = restore[restore.index(call) + 1:][:1]
            start_lost = call.startswith('systemctl:start') or (
                call.startswith('timeout:') and after_wrapper[0].startswith('systemctl:start'))
            check(lab, 2)
            assert (lab.running() is None) == start_lost, f'service {lab.running()} stderr={lab.err}'
        self.sweep(restore, body)

    def test_each_external_command_of_rollback(self):
        pre, restore, _ = self.phases('rollback')

        def body(lab, call):
            backup = self.rollback_lab(lab)
            before = lab.state()
            lab.run('rollback', backup, FAIL=call)
            if call in pre:
                unchanged(lab, before)
            elif call.startswith('sleep:'):
                rolled_back(lab)
            else:
                check(lab, 2)
        self.sweep(pre + restore, body)

    def test_persistent_failures_and_a_failed_warning(self):
        cases = {'systemctl:stop': 2, 'systemctl:daemon-reload': 2, 'install': 2,
                 'systemctl:start notify-send': 2, 'journalctl': 1}

        def body(lab, failing):
            lab.activate(FAIL=failing)
            check(lab, cases[failing])
        self.sweep(list(cases), body)


class Signals(Phases):
    NAMES = ('TERM', 'HUP', 'INT')

    def test_single_and_double_signal_at_every_activation_step(self):
        pre, forward, _ = self.phases()
        cases = [(call, sigs, group) for index, call in enumerate(pre + forward)
                 for sigs, group in ((self.NAMES[index % 3], ''), (f'{self.NAMES[(index + 1) % 3]},TERM', ''),
                                     (self.NAMES[(index + 2) % 3], '1'))]

        def body(lab, case):
            call, sigs, group = case
            before = lab.state()
            lab.activate(SIGNAL=f'{call}={sigs}', GROUP=group)
            if call in pre:
                unchanged(lab, before, str(case))
            else:
                check(lab, 1)
        self.sweep(cases, body)

    def test_signals_while_restoring_are_ignored(self):
        # One restoration started by a failure, one started by a first signal.
        cases = []
        for hooks in (self.FORCED, {'SIGNAL': 'systemctl:stop:1=TERM'}):
            _, _, restore = self.phases(**hooks)
            cases += [(call, hooks, group) for call in restore for group in ('', '1')]

        def body(lab, case):
            call, hooks, group = case
            signals = f"{hooks.get('SIGNAL', '')} {call}=HUP,INT,TERM".strip()
            lab.activate(**{**hooks, 'SIGNAL': signals}, GROUP=group)
            check(lab, 1)
            # A repeated signal that started the restoration over would announce it twice.
            assert lab.err.count('Activation failed') == 1, lab.err
        self.sweep(cases, body)

    def test_single_and_double_signal_at_every_rollback_step(self):
        pre, restore, _ = self.phases('rollback')
        cases = [(call, sigs, group) for call in pre + restore
                 for sigs, group in (('TERM', ''), ('HUP,INT', ''), ('INT', '1'))]

        def body(lab, case):
            call, sigs, group = case
            backup = self.rollback_lab(lab)
            before = lab.state()
            lab.run('rollback', backup, SIGNAL=f'{call}={sigs}', GROUP=group)
            if call in pre:
                unchanged(lab, before, str(case))
            else:
                rolled_back(lab)
        self.sweep(cases, body)

    def test_sigkill_at_every_step_leaves_a_usable_backup(self):
        _, forward, _ = self.phases()
        _, _, restore = self.phases(**self.FORCED)
        cases = [(call, hooks, '') for calls, hooks in ((forward, {}), (restore, self.FORCED))
                 for call in calls if not call.startswith('timeout:')]
        cases += [(call, {}, damage) for call in forward if call.startswith('install:')
                  for damage in ('truncated binary', 'no unit', 'no binary')]

        def body(lab, case):
            call, hooks, damage = case
            lab.activate(SIGNAL=f'{call}=KILL', **hooks)
            assert lab.code == -signal.SIGKILL, f'{lab.code} {lab.err}'
            deadline = time.monotonic() + 10
            while not lab.lock_free():
                assert time.monotonic() < deadline, 'the lock outlived the script'
                time.sleep(0.01)
            if damage:
                target = lab.unit if damage == 'no unit' else lab.binary
                target.unlink()
                if damage == 'truncated binary':
                    target.write_bytes(b'')
            lab.run('rollback', lab.backup())
            rolled_back(lab)
        self.sweep(cases, body)


class Hangs(Phases):
    def test_a_hanging_systemctl_is_cut(self):
        pre, forward, _ = self.phases()
        _, _, restore = self.phases(**self.FORCED)
        retried = set(forward[-4:])
        cases = [(call, expected, hooks) for calls, expected, hooks in
                 ((pre, 3, {}), (forward, 1, {}), (restore, 2, self.FORCED))
                 for call in calls if call.startswith('systemctl:')]
        # Also a systemctl that never answers that verb again.
        cases += [('systemctl:stop', 2, {}), ('systemctl:show', 3, {}), ('systemctl:start', 2, {})]

        def body(lab, case):
            call, expected, hooks = case
            before = lab.state()
            lab.activate(HANG=call, HANG_LIMIT=2, **hooks)
            if expected == 3:
                unchanged(lab, before, call)
            else:
                check(lab, 0 if call in retried and expected == 1 else expected)
        self.sweep(cases, body)

    def test_the_bounds_allow_the_unit_to_stop(self):
        lab = self.activated()
        bounds = [line.split() for line in (lab.root / 'bounds').read_text().splitlines()]
        stops = [int(line[0]) for line in bounds if 'stop' in line]
        self.assertTrue(stops and all(limit > 60 for limit in stops), bounds)
        self.assertTrue(all(0 < int(line[0]) <= 90 for line in bounds), bounds)


class Acceptance(Base):
    def test_a_started_process_must_stay_and_complete_a_cycle(self):
        cases = [{'DIE': kind, 'DIE_TICK': tick} for kind in ('dead', 'restart', 'counter') for tick in (1, 5, 8)]
        cases += [{'NO_CYCLE': 'new'}, {'STALE_EXE': 1}]

        def body(lab, hooks):
            lab.activate(**hooks)
            check(lab, 1)
        self.sweep(cases, body)

    def test_the_restored_program_needs_no_cycle_but_must_stay(self):
        lab = self.lab()
        lab.activate(NO_CYCLE='all')
        check(lab, 1)
        lab = self.lab()
        lab.activate(NO_CYCLE='new', DIE='dead', DIE_BIN='old', DIE_TICK=3)
        check(lab, 2)


class Preconditions(Base):
    def test_bad_inputs_stop_before_any_change(self):
        def content(data, mode=0o755):
            def make(lab):
                path = lab.root / 'candidate'
                path.write_bytes(data)
                path.chmod(mode)
                return ['activate', path, lab.new_unit]
            return make

        def linked(name):
            def make(lab):
                os.link(FIXTURES / name, lab.root / 'candidate')
                return ['activate', lab.root / 'candidate', lab.new_unit]
            return make

        def unit(text):
            def make(lab):
                lab.new_unit.write_text(text)
                return ['activate', lab.new_binary, lab.new_unit]
            return make

        def prepared(action):
            def make(lab):
                action(lab)
                return ['activate', lab.new_binary, lab.new_unit]
            return make

        cases = {
            'empty binary': content(b''),
            'not a program': content(b'plain text\n'),
            'not executable': content((FIXTURES / 'new').read_bytes(), 0o644),
            'help fails': linked('bad-help'),
            'help of another program': linked('other-help'),
            'missing binary': lambda lab: ['activate', lab.root / 'absent', lab.new_unit],
            'empty unit': unit(''),
            'invalid unit': unit('[Service]\n'),
            'empty installed binary': prepared(lambda lab: (lab.binary.unlink(), lab.binary.write_bytes(b''))),
            'empty installed unit': prepared(lambda lab: lab.unit.write_text('')),
            'legacy list': prepared(lambda lab: (lab.data / 'acciones_termicas_congeladas.json').write_text('[1]')),
            'legacy reader': prepared(lambda lab: (lab.unit_dir / 'x.service').write_text('aviso_termico')),
            'usage': lambda lab: ['activate'],
            'unknown operation': lambda lab: ['remove', 'x'],
            'no arguments': lambda lab: [],
        }

        def body(lab, name):
            args = cases[name](lab)
            before = lab.state()
            lab.run(*args)
            unchanged(lab, before, name)
        self.sweep(list(cases), body)

    def test_an_unset_home_does_not_use_a_reserved_status(self):
        lab = self.lab()
        before = lab.state()
        lab.activate(HOME='')
        unchanged(lab, before)

    def test_an_intention_keeps_the_previous_program_out(self):
        lab = self.lab()
        (lab.data / 'accion_termica_intencion').write_text('instance')
        lab.activate()
        check(lab, 2, running='old')
        self.assertIn('thermal intention remains', lab.err)
        self.assertEqual(lab.files(), ('old', 'old'))

        lab = self.lab()
        lab.activate(INTENT_ON_START=1, DIE='dead')
        check(lab, 2, running='new')
        self.assertEqual(lab.files(), ('new', 'new'))
        backup = lab.backup()
        lab.run('rollback', backup)
        check(lab, 2, running='new')
        (lab.data / 'accion_termica_intencion').unlink()
        lab.run('rollback', backup)
        rolled_back(lab)

    def test_legacy_intention_created_during_stop_blocks_replacement(self):
        lab = self.lab()
        lab.activate(LEGACY_ON_STOP=1)
        check(lab, 2, running='old')
        self.assertEqual(lab.files(), ('old', 'old'))
        self.assertIn('legacy intentions remain after stop', lab.err)


class Backups(Base):
    def test_manifest_requires_each_expected_entry_exactly_once(self):
        def body(lab, damage):
            lab.activate()
            check(lab, 0)
            backup = lab.backup()
            manifest = backup / 'manifest'
            lines = manifest.read_text().splitlines(keepends=True)
            if damage == 'missing':
                lines = [line for line in lines if not line.endswith(UNIT + '\n')]
            else:
                lines.append(lines[0])
            manifest.write_text(''.join(lines))
            before = lab.state()
            lab.run('rollback', backup)
            unchanged(lab, before, damage)
        self.sweep(['missing', 'duplicate'], body)

    def test_a_missing_empty_unreadable_or_altered_backup_is_refused(self):
        cases = [(name, damage) for name in ('bb-watch', UNIT, 'data-dir', 'manifest')
                 for damage in ('missing', 'empty', 'unreadable', 'altered')]
        cases += [('.', 'missing'), ('.', 'unreadable')]

        def body(lab, case):
            name, damage = case
            lab.activate()
            check(lab, 0)
            backup = lab.backup()
            target = backup / name
            if damage == 'missing':
                shutil.rmtree(target) if name == '.' else target.unlink()
            elif damage == 'unreadable':
                target.chmod(0)
            else:
                target.chmod(0o600)
                target.write_bytes(b'' if damage == 'empty' else b'altered\n')
            before = lab.state()
            lab.run('rollback', backup)
            unchanged(lab, before, str(case))
        self.sweep(cases, body)

    def test_a_backup_damaged_during_activation_is_never_installed(self):
        def body(lab, damage):
            lab.activate(DIE='dead', DAMAGE_AT='systemctl:start:1', DAMAGE=damage)
            check(lab, 2, running='new')
            assert lab.files() == ('new', 'new'), lab.files()
        self.sweep(['empty', 'missing', 'unreadable'], body)


class Lock(Base):
    def test_a_second_run_is_refused_without_changes(self):
        lab = self.activated()
        backup = lab.backup()
        before = lab.state()
        fd = os.open(lab.unit_dir, os.O_RDONLY)
        self.addCleanup(os.close, fd)
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        for args in (('rollback', backup), ('activate', lab.new_binary, lab.new_unit)):
            lab.run(*args)
            unchanged(lab, before, args[0])
            self.assertEqual(lab.calls(), ['flock:1'])

    def test_two_runs_at_once(self):
        lab = self.lab()
        first = lab.launch('activate', lab.new_binary, lab.new_unit, HANG='systemctl:stop:1', HANG_LIMIT=3,
                           PROBE_LOCK=1)
        deadline = time.monotonic() + 10
        while 'systemctl:stop:1' not in lab.calls():
            self.assertLess(time.monotonic(), deadline)
            time.sleep(0.01)
        second = subprocess.run(['/usr/bin/env', '-i', *lab.assignments(), '/usr/bin/bash', str(SCRIPT),
                                 'activate', str(lab.new_binary), str(lab.new_unit)],
                                env={}, capture_output=True, text=True, timeout=30)
        self.assertEqual(second.returncode, 3, second.stderr)
        self.assertIn('another run', second.stderr)
        lab.finish(first)
        check(lab, 1)
        self.assertEqual(len(list(lab.backups.iterdir())), 1)

    def test_held_through_the_restoration_and_never_inherited_by_the_service(self):
        lab = self.lab()
        lab.activate(DIE='dead', PROBE_LOCK=1)
        check(lab, 1)
        self.assertFalse((lab.root / 'unlocked').exists())
        self.assertTrue(lab.lock_free(), 'the restored service holds the lock')
        lab = self.activated()
        self.assertTrue(lab.lock_free(), 'the new service holds the lock')


class RealDaemon(unittest.TestCase):
    def test_recovery_loop_shutdown_and_stop_post(self):
        root = pathlib.Path(tempfile.mkdtemp(prefix='thermal-daemon-'))
        self.addCleanup(shutil.rmtree, root)
        for name in ('bin', 'home', 'state', 'runtime', 'data', 'sys'):
            (root / name).mkdir()
        fake = r'''#!/bin/sh
[ "${0##*/}" = systemctl ] || exit 91
shift
case $1 in
 show)
   if [ -f "$BLACKBOX_DATA/fail-show" ]; then
     read -r n < "$BLACKBOX_DATA/fail-show"; n=$((n - 1))
     if [ "$n" -gt 0 ]; then printf "%s\n" "$n" > "$BLACKBOX_DATA/fail-show"; else /usr/bin/rm "$BLACKBOX_DATA/fail-show"; fi
     exit 1
   fi
   printf 'LoadState=loaded\nActiveState=active\nInvocationID=instance-1\nFreezerState=%s\n' "$(/usr/bin/cat "$BLACKBOX_DATA/freezer")";;
 is-active) :;;
 freeze) printf frozen > "$BLACKBOX_DATA/freezer";;
 thaw) printf running > "$BLACKBOX_DATA/freezer";;
 set-property) :;;
 *) exit 91;;
esac
'''
        names = ('systemctl', 'systemd-run', 'systemd-analyze', 'journalctl', 'notify-send', 'sudo')
        for name in names:
            path = root / 'bin' / name
            path.write_text(fake)
            path.chmod(0o700)
        env = {'PATH': f'{root}/bin:/usr/bin:/bin', 'HOME': root / 'home',
               'XDG_RUNTIME_DIR': root / 'runtime', 'XDG_STATE_HOME': root / 'state',
               'BLACKBOX_DATA': root / 'data', 'DBUS_SESSION_BUS_ADDRESS': 'unix:path=/nonexistent'}
        wrap = ['/usr/bin/env', '-i', *(f'{k}={v}' for k, v in env.items())]
        found = subprocess.check_output([*wrap, '/usr/bin/bash', '-c', 'command -v ' + ' '.join(names)], env={}, text=True).splitlines()
        self.assertEqual(found, [str(root / 'bin' / name) for name in names])
        repo = pathlib.Path(__file__).resolve().parents[3]
        binary = repo / 'target/debug/bb-watch'
        unit = (repo / 'systemd/bb-watch-thermal.service').read_text()
        self.assertIn('ExecStopPost=%h/.local/bin/bb-watch thermal --recover', unit.splitlines())
        data = root / 'data'
        (data / 'accion_termica_intencion').write_text('instance-1')
        (data / 'freezer').write_text('frozen')
        (data / 'fail-show').write_text('2\n')
        now = datetime.datetime.now(datetime.timezone.utc).isoformat()
        (data / 'carga_pausable.json').write_text(json.dumps({'esquema': 'carga-pausable/1', 'actualizado': now,
            'latido_s': 16200, 'unidades': [{'unidad': 'app-bb-trabajo.slice', 'pausable': True}]}))
        def wait_for(predicate):
            deadline = time.monotonic() + 16
            while time.monotonic() < deadline:
                if predicate(): return
                time.sleep(0.05)
            self.fail('daemon did not reach the expected state')
        with open(root / 'daemon.log', 'w') as log:
            proc = subprocess.Popen([*wrap, str(binary), 'thermal', '--daemon', '--thermal-root', str(root / 'sys')],
                                    env={}, stdout=log, stderr=log)
            try:
                wait_for(lambda: (data / 'freezer').read_text() == 'running' and not (data / 'accion_termica_intencion').exists())
                (data / 'estado_termico.json').write_text(json.dumps({'esquema': 'bb-estado-termico/2',
                    'estado': 'sostenida', 'temp_c': 95, 'zonas_en_sostenida': [], 'actualizado': now}))
                wait_for(lambda: (data / 'freezer').read_text() == 'frozen')
            finally:
                proc.send_signal(signal.SIGTERM)
                proc.wait(timeout=20)
            self.assertEqual(proc.returncode, 0)
            self.assertEqual((data / 'freezer').read_text(), 'running')
            self.assertFalse((data / 'accion_termica_intencion').exists())


class Service(Base):
    def test_activate_then_rollback(self):
        lab = self.activated()
        self.assertEqual(lab.state(), ('new',) * 3)
        self.assertEqual((lab.backup() / 'data-dir').read_text(), f'{lab.data}\n')
        lab.run('rollback', lab.backup())
        rolled_back(lab)

    def test_service_environment_wins_over_console_environment(self):
        lab = self.lab()
        (lab.console / 'accion_termica_intencion').write_text('instance')
        lab.activate()
        check(lab, 0)


class Witness(Base):
    def test_the_witness_reports_a_command_without_substitute(self):
        lab = self.lab(service=False)
        probe = lab.root / 'probe.sh'
        probe.write_text('uname\n')
        subprocess.run(['/usr/bin/env', '-i', *lab.assignments(), '/usr/bin/bash', str(probe)], env={})
        self.assertIn('not substituted: uname', (lab.root / 'escaped').read_text())

    def test_the_script_never_names_a_command_by_path_or_changes_path(self):
        body = SCRIPT.read_text().split('\n', 1)[1]
        self.assertIsNone(re.search(r'(^|[\s(;|&])/(usr/)?(local/)?s?bin/|\bPATH=|command -p', body, re.M))


if __name__ == '__main__':
    unittest.main()
