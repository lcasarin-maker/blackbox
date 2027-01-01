#!/usr/bin/env python3
"""Exercise activation only with disposable files, command substitutes, and strict isolation."""
from concurrent.futures import ThreadPoolExecutor
import fcntl
import os
import pathlib
import pty
import select
import shutil
import signal
import subprocess
import sys
import tempfile
import time

SCRIPT = pathlib.Path(os.environ.get("ACTIVATION_SCRIPT", str(pathlib.Path(__file__).with_name("activate.sh")))).resolve()
SHA = "a" * 40
UNIT_PATH = "/etc/systemd/system/bb-usable.service"
DROPIN_PATH = "/etc/systemd/system/bb-usable.service.d/00-activation.conf"
BIN_PATH = "/usr/local/bin/bb-usable"
REQUIRED_STUBS = ("systemctl", "systemd-run", "systemd-analyze", "journalctl", "notify-send", "sudo")
ALL_STUBS = REQUIRED_STUBS + (
    "git", "cargo", "python3", "cmp", "sed", "sleep", "id", "awk", "ps", "cat",
    "xset", "flock", "timeout", "mktemp", "rm",
)

STUB = r'''#!/usr/bin/python3
import fcntl, os, pathlib, secrets, shutil, sys, time

name = pathlib.Path(sys.argv[0]).name
args = sys.argv[1:]
if name == "timeout":
    if os.environ.get("SCENARIO") == "interactive-sudo" and args[-2:] == ["sudo", "-v"]:
        args[-3] = "2"
    os.execv("/usr/bin/timeout", ["timeout", *args])
state = pathlib.Path(os.environ["MOCK_STATE"])
fs = pathlib.Path(os.environ["MOCK_FS"])
home = pathlib.Path(os.environ["HOME"])

def map_path(p):
    if p.startswith(("/etc/", "/usr/local/bin/", "/var/backups/")):
        return fs / p.lstrip("/")
    return pathlib.Path(p)

def read_flag(key):
    return (state / key).read_text().strip()

def write_flag(key, val):
    (state / key).write_text(val + "\n")

def wait_for_release(marker_prefix, hold_s):
    ready = state / f"{marker_prefix}.ready"
    release = state / f"{marker_prefix}.go"
    ready.write_text(f"{os.getpid()}\n")
    deadline = time.monotonic() + hold_s
    while time.monotonic() < deadline and not release.exists():
        time.sleep(0.02)
    (state / f"{marker_prefix}.done").write_text("done\n")

with (state / "lock").open("w") as lock:
    fcntl.flock(lock, fcntl.LOCK_EX)
    n = int(read_flag("count")) + 1
    write_flag("count", str(n))
    entry = (name + " " + " ".join(args)).replace("\n", " ")
    with (state / "trace").open("a") as trace:
        trace.write(entry + "\n")
    fail_step = int(os.environ.get("FAIL_STEP", "0"))
    fail_match = os.environ.get("FAIL_MATCH", "")
    fail_once = os.environ.get("FAIL_ONCE", "0") == "1"
    match_hit = bool(fail_match and all(tok in entry for tok in fail_match.split("&")))
    if match_hit and fail_once:
        if (state / "fail_fired").exists():
            match_hit = False
        else:
            (state / "fail_fired").write_text(entry + "\n")
    fail_hit = n == fail_step or match_hit
    scenario = os.environ.get("SCENARIO", "")
    installed = read_flag("installed")
    rollback = read_flag("rollback")
    hold_match = os.environ.get("HOLD_MATCH", "")
    hold_s = float(os.environ.get("HOLD_SECONDS", "0"))
    hold_once = os.environ.get("HOLD_ONCE", "1") == "1"
    should_hold = bool(hold_match and hold_s > 0 and hold_match in entry)
    if should_hold and hold_once and (state / "held").exists():
        should_hold = False
    if should_hold:
        (state / "held").write_text(entry + "\n")
    restore_hold_match = os.environ.get("RESTORE_HOLD_MATCH", "")
    restore_hold_s = float(os.environ.get("RESTORE_HOLD_SECONDS", "0"))
    should_restore_hold = bool(
        restore_hold_match and restore_hold_s > 0
        and rollback == "yes" and restore_hold_match in entry
        and not (state / "restore_held").exists()
    )
    if should_restore_hold:
        (state / "restore_held").write_text(entry + "\n")
    dropin_file = map_path(os.environ["UNIT_DROPIN"])
    action = read_flag("loaded_action")

if should_hold:
    wait_for_release("hold", hold_s)
if should_restore_hold:
    wait_for_release("restore_hold", restore_hold_s)

if fail_hit:
    if os.environ.get("FAIL_MATCH_AFTER_CORRUPT") and name == "sudo":
        pass
    sys.exit(33)

if name == "mktemp":
    target = args[-1]
    base = map_path(target.replace("XXXXXX", secrets.token_hex(3)))
    base.parent.mkdir(parents=True, exist_ok=True)
    base.write_bytes(b"")
    print(str(base))
elif name == "rm":
    for a in args:
        if not a.startswith("-"):
            p = map_path(a)
            if p.exists() or p.is_symlink():
                p.unlink()
elif name == "cargo":
    if scenario == "stop-after-cargo":
        sys.exit(91)
elif name == "git":
    if args[0] == "rev-parse":
        print("b" * 40 if scenario == "wrong-sha" else os.environ["TEST_SHA"])
    elif args[0] == "status" and scenario == "dirty":
        print("?? Cargo.lock")
elif name == "sudo":
    if not args:
        sys.exit(1)
    cmd = args[0]
    rest = args[1:]
    if cmd == "-v":
        if scenario == "interactive-sudo":
            tty = os.open("/dev/tty", os.O_RDWR)
            os.write(tty, b"Password: ")
            if os.read(tty, 100).strip() != b"test-password":
                sys.exit(1)
            os.close(tty)
        sys.exit(0)
    elif cmd == "mktemp":
        if rest and rest[0] == "-d":
            tpl = rest[1]
            vpath = tpl.replace("XXXXXX", secrets.token_hex(3))
            map_path(vpath).mkdir(parents=True, exist_ok=True)
            print(vpath)
        else:
            tpl = rest[0]
            vpath = tpl.replace("XXXXXX", secrets.token_hex(3))
            dst = map_path(vpath)
            dst.parent.mkdir(parents=True, exist_ok=True)
            dst.write_bytes(b"")
            print(vpath)
    elif cmd == "mkdir":
        for a in rest:
            if not a.startswith("-"):
                map_path(a).mkdir(parents=True, exist_ok=True)
    elif cmd == "tee":
        data = sys.stdin.buffer.read()
        for a in rest:
            if not a.startswith("-"):
                if a == os.environ["UNIT_BIN"] and os.environ.get("ETXTBSY_BIN") == "1":
                    sys.stderr.write(f"tee: {a}: Text file busy\n")
                    sys.exit(1)
                dst = map_path(a)
                dst.parent.mkdir(parents=True, exist_ok=True)
                dst.write_bytes(data)
                if a == os.environ["UNIT_FILE"]:
                    write_flag("unit_installed", "yes" if b"ExecStart=/usr/local/bin/bb-usable" in data else "no")
    elif cmd == "cat":
        for a in rest:
            sys.stdout.buffer.write(map_path(a).read_bytes())
    elif cmd == "cp":
        operands = [a for a in rest if not a.startswith("-")]
        dst_arg = operands[-1]
        srcs = operands[:-1]
        in_restore = any("/var/backups/" in s for s in srcs)
        if in_restore:
            write_flag("rollback", "yes")
        dst = map_path(dst_arg)
        for s in srcs:
            target_v = str(pathlib.Path(dst_arg) / pathlib.Path(s).name) if dst.is_dir() else dst_arg
            target = map_path(target_v)
            if target_v == os.environ["UNIT_BIN"] and os.environ.get("ETXTBSY_BIN") == "1":
                sys.stderr.write(f"cp: cannot create regular file '{target_v}': Text file busy\n")
                sys.exit(1)
            corrupt = os.environ.get("CORRUPT_RESTORE", "")
            if in_restore and corrupt == "bin" and pathlib.Path(s).name == "bb-usable":
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(b"CORRUPTED-BIN")
            elif in_restore and corrupt == "unit" and pathlib.Path(s).name == "bb-usable.service":
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(b"CORRUPTED-UNIT")
            else:
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(map_path(s), target)
                if target_v == os.environ["UNIT_BIN"]:
                    write_flag("installed", "no" if in_restore else "yes")
    elif cmd == "install":
        operands = [a for a in rest if not a.startswith("-")]
        # Skip option values for -o, -g, -m
        clean = []
        skip = False
        for a in rest:
            if skip:
                skip = False
                continue
            if a in ("-o", "-g", "-m"):
                skip = True
                continue
            if not a.startswith("-"):
                clean.append(a)
        src_arg, dst_arg = clean[0], clean[1]
        if dst_arg == os.environ["UNIT_BIN"] and os.environ.get("ETXTBSY_BIN") == "1":
            sys.stderr.write(f"install: cannot create regular file '{dst_arg}': Text file busy\n")
            sys.exit(1)
        dst = map_path(dst_arg)
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(map_path(src_arg), dst)
        if dst_arg == os.environ["UNIT_BIN"]:
            write_flag("installed", "yes")
    elif cmd == "chown" or cmd == "chmod":
        sys.exit(0)
    elif cmd == "mv":
        operands = [a for a in rest if not a.startswith("-")]
        src_arg, dst_arg = operands[0], operands[1]
        in_restore = rollback == "yes"
        os.replace(map_path(src_arg), map_path(dst_arg))
        corrupt = os.environ.get("CORRUPT_POST_RENAME", "")
        if in_restore and corrupt == "bin" and dst_arg == os.environ["UNIT_BIN"]:
            map_path(dst_arg).write_bytes(b"CORRUPTED-POST-BIN")
        elif in_restore and corrupt == "unit" and dst_arg == os.environ["UNIT_FILE"]:
            map_path(dst_arg).write_bytes(b"CORRUPTED-POST-UNIT")
        elif dst_arg == os.environ["UNIT_BIN"]:
            write_flag("installed", "no" if in_restore else "yes")
    elif cmd == "cmp":
        operands = [a for a in rest if not a.startswith("-")]
        a, b = map_path(operands[0]), map_path(operands[1])
        if not a.exists() or not b.exists() or a.read_bytes() != b.read_bytes():
            if "-s" not in rest:
                sys.stderr.write(f"{operands[0]} {operands[1]} differ\n")
            sys.exit(1)
    elif cmd == "rm":
        force = any(a.startswith("-") and "f" in a for a in rest)
        for a in rest:
            if a.startswith("-"):
                continue
            p = map_path(a)
            if p.exists() or p.is_symlink():
                p.unlink()
            elif not force:
                sys.exit(1)
        if scenario == "hold-after-remove" and os.environ["UNIT_DROPIN"] in rest and not (state / "held").exists():
            (state / "held").write_text("after removal\n")
            wait_for_release("hold", hold_s)
    elif cmd == "systemctl":
        if rest and rest[0] == "daemon-reload":
            write_flag("loaded_action", "none" if dropin_file.exists() and "FailureAction=none" in dropin_file.read_text() else "reboot-immediate")
            if map_path(os.environ["UNIT_FILE"]).exists():
                content = map_path(os.environ["UNIT_FILE"]).read_text()
                for line in content.splitlines():
                    if line.startswith("ExecStart="):
                        write_flag("loaded_exec", line.split("=", 1)[1].strip())
                        break
        elif rest and rest[0] in ("stop", "start", "restart"):
            if action != "none":
                sys.stderr.write("unsafe service transition: FailureAction is armed\n")
                sys.exit(99)
            if rest[0] == "start" and scenario == "start-timeout" and installed == "yes":
                sys.exit(124)
            if rest[0] == "restart" and scenario == "rollback-unavailable":
                write_flag("active_state", "inactive")
        sys.exit(0)
    else:
        sys.stderr.write(f"unexpected sudo command: {rest!r}\n")
        sys.exit(2)
elif name == "cmp":
    operands = [a for a in args if not a.startswith("-")]
    a, b = map_path(operands[0]), map_path(operands[1])
    if not a.exists() or not b.exists() or a.read_bytes() != b.read_bytes():
        sys.exit(1)
elif name == "flock":
    deadline = time.monotonic() + (1.0 if "-w" in args else 0.0)
    while True:
        try:
            fcntl.flock(9, fcntl.LOCK_EX | fcntl.LOCK_NB)
            break
        except OSError:
            if time.monotonic() >= deadline:
                sys.exit(1)
            time.sleep(0.01)
elif name == "systemctl":
    prop = args[args.index("-p") + 1]
    loaded_exec = read_flag("loaded_exec")
    active_state = read_flag("active_state")
    values = {
        "ActiveState": active_state,
        "FailureAction": action,
        "Result": "success",
        "InvocationID": "invocation",
        "MainPID": "123",
        "WatchdogTimestampMonotonic": str(n),
        "ExecStart": f"path={loaded_exec} args",
    }
    if prop in ("FailureAction", "ActiveState", "ExecStart"):
        counter = {"FailureAction": "actions", "ActiveState": "actives", "ExecStart": "execs"}[prop]
        count = int(read_flag(counter)) + 1
        write_flag(counter, str(count))
        if scenario == f"{counter}-{count}":
            values[prop] = "bad"
    if prop == "InvocationID":
        count = int(read_flag("invocations")) + 1
        write_flag("invocations", str(count))
        if scenario in ("invocation-1", "invocation-2", "invocation-3", "invocation-4") and count == int(scenario[-1]):
            values[prop] = "different" if count > 1 else ""
    if prop == "ActiveState" and scenario == "start-timeout" and installed == "yes":
        values[prop] = "activating"
    if prop == "Result" and scenario == "bad-result":
        values[prop] = "failed"
    if prop == "MainPID" and scenario == "bad-pid":
        values[prop] = "0"
    if prop == "WatchdogTimestampMonotonic" and scenario == "no-heartbeat":
        values[prop] = "1"
    print(values[prop])
elif name == "journalctl":
    print("sonda sana de referencia\nde " + os.getcwd() + "/data/procesos_protegidos.json\nauxiliary identity: uid=1000 \nlatencia del escritorio: 1 ms")
elif name == "awk":
    if args and args[0] == "-v" and scenario == "bad-log":
        sys.exit(1)
    print("0" if scenario == "bad-fsuid" and args and args[0] != "-v" else "1000")
elif name == "id":
    print("1000")
elif name == "ps":
    print("123 observer" if scenario == "missing-thread" else "123 observer\n456 recorder")
elif name == "cat":
    print("Uid: 1000 1000 1000 1000")
elif name == "sed":
    exprs = []
    files = []
    i = 0
    while i < len(args):
        if args[i] == "-e":
            exprs.append(args[i + 1])
            i += 2
        else:
            files.append(args[i])
            i += 1
    data = "".join(map_path(f).read_text() for f in files) if files else sys.stdin.read()
    for expr in exprs:
        sep = expr[1]
        _, src, dst, _ = expr.split(sep, 3)
        data = data.replace(src, dst)
    sys.stdout.write(data)
'''

OLD_UNIT = b"[Unit]\nDescription=old\nFailureAction=reboot-immediate\n[Service]\nExecStart=/fake/old\n"
NEW_UNIT_TEMPLATE = b"[Unit]\nDescription=new\nFailureAction=reboot-immediate\n[Service]\nExecStart=/usr/local/bin/bb-usable\n"
OLD_BIN = b"OLD-BB-USABLE-BINARY"
NEW_BIN = b"NEW-BB-USABLE-BINARY"


def verify_isolation(bin_dir, env_base):
    """Abort before the first case if any command resolves outside bin_dir."""
    for name in ALL_STUBS:
        resolved = shutil.which(name, path=str(bin_dir))
        assert resolved and pathlib.Path(resolved).parent == bin_dir, (
            f"isolation breach for {name}: resolved to {resolved!r}"
        )
    check = "/usr/bin/env"
    probe = [check, "-i"] + [f"{k}={v}" for k, v in env_base.items()] + [
        "/bin/bash", "-c",
        "for c in " + " ".join(REQUIRED_STUBS) + "; do p=$(command -v \"$c\") || exit 1; "
        "case \"$p\" in \"$1\"/*) ;; *) echo \"REAL BINARY: $c -> $p\" >&2; exit 2;; esac; done",
        "--", str(bin_dir),
    ]
    res = subprocess.run(probe, env={}, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    assert res.returncode == 0, f"isolation probe failed: {res.stderr}"


def make_case_env(case_dir, bin_dir, *, fail=0, fail_match="", fail_once=False, scenario="", rollback=False,
                  etxtbsy=False, corrupt_restore="", corrupt_post="",
                  hold_match="", hold_seconds=0.0, restore_hold_match="", restore_hold_seconds=0.0,
                  script=SCRIPT):
    state = case_dir / "state"
    fs = case_dir / "fs"
    state.mkdir(parents=True, exist_ok=True)
    for d in ("runtime", "xdg-state", "data"):
        (case_dir / d).mkdir(exist_ok=True)
    repo = case_dir / "home/projects/blackbox"
    (repo / "target/release").mkdir(parents=True, exist_ok=True)
    (repo / "systemd").mkdir(parents=True, exist_ok=True)
    (repo / "systemd/bb-usable.service").write_bytes(NEW_UNIT_TEMPLATE)
    shutil.copy(bin_dir / "cargo", repo / "target/release/bb-usable")
    # Put distinct bytes in target binary after making it executable? No: --self-check invokes it as script!
    # Keep shebang + distinct marker so --self-check runs and cmp distinguishes old vs new.
    new_bin_bytes = (bin_dir / "cargo").read_bytes() + b"# NEW-BB-USABLE\n"
    (repo / "target/release/bb-usable").write_bytes(new_bin_bytes)
    (repo / "target/release/bb-usable").chmod(0o755)
    # Seed virtual /etc, /usr/local/bin, and /var/backups
    unit_file = fs / UNIT_PATH.lstrip("/")
    bin_file = fs / BIN_PATH.lstrip("/")
    unit_file.parent.mkdir(parents=True, exist_ok=True)
    bin_file.parent.mkdir(parents=True, exist_ok=True)
    unit_file.write_bytes(OLD_UNIT)
    bin_file.write_bytes(OLD_BIN)
    backup_arg = "/fake/backup"
    if rollback:
        bdir = fs / "fake/backup"
        bdir.mkdir(parents=True, exist_ok=True)
        (bdir / "bb-usable.service").write_bytes(OLD_UNIT)
        (bdir / "bb-usable").write_bytes(OLD_BIN)
        (bdir / "execstart").write_text("/fake/old\n")
        # Also simulate /var/backups/fake-backup so rollback uses real virtual mapping
        bdir2 = fs / "var/backups/bb-usable.manual"
        bdir2.mkdir(parents=True, exist_ok=True)
        (bdir2 / "bb-usable.service").write_bytes(OLD_UNIT)
        (bdir2 / "bb-usable").write_bytes(OLD_BIN)
        (bdir2 / "execstart").write_text("/fake/old\n")
        unit_file.write_bytes(NEW_UNIT_TEMPLATE)
        bin_file.write_bytes(new_bin_bytes)
        backup_arg = "/var/backups/bb-usable.manual"
    flags = {
        "count": "0",
        "installed": "yes" if rollback else "no",
        "unit_installed": "yes" if rollback else "no",
        "rollback": "no",
        "loaded_exec": "/usr/local/bin/bb-usable" if rollback else "/fake/old",
        "loaded_action": "reboot-immediate",
        "active_state": "active",
        "invocations": "0",
        "actions": "0",
        "actives": "0",
        "execs": "0",
        "trace": "",
    }
    for k, v in flags.items():
        (state / k).write_text(v + ("\n" if k != "trace" else ""))
    env = {
        "PATH": str(bin_dir),
        "HOME": str(case_dir / "home"),
        "MOCK_STATE": str(state),
        "MOCK_FS": str(fs),
        "UNIT_FILE": UNIT_PATH,
        "UNIT_DROPIN": DROPIN_PATH,
        "UNIT_BIN": BIN_PATH,
        "FAIL_STEP": str(fail),
        "FAIL_MATCH": fail_match,
        "FAIL_ONCE": "1" if fail_once else "0",
        "TEST_SHA": SHA,
        "SCENARIO": scenario,
        "ETXTBSY_BIN": "1" if etxtbsy else "0",
        "CORRUPT_RESTORE": corrupt_restore,
        "CORRUPT_POST_RENAME": corrupt_post,
        "HOLD_MATCH": hold_match,
        "HOLD_SECONDS": str(hold_seconds),
        "HOLD_ONCE": "1",
        "RESTORE_HOLD_MATCH": restore_hold_match,
        "RESTORE_HOLD_SECONDS": str(restore_hold_seconds),
        "XDG_RUNTIME_DIR": str(case_dir / "runtime"),
        "XDG_STATE_HOME": str(case_dir / "xdg-state"),
        "BLACKBOX_DATA": str(case_dir / "data"),
        "DBUS_SESSION_BUS_ADDRESS": "unix:path=/nonexistent",
    }
    cmd = ["/usr/bin/env", "-i"] + [f"{k}={v}" for k, v in env.items()]
    cmd += ["/bin/bash", str(script)] + (["--rollback", backup_arg] if rollback else [SHA])
    return cmd, state, fs, new_bin_bytes


def reset_signals():
    for sig in (signal.SIGHUP, signal.SIGINT, signal.SIGTERM):
        signal.signal(sig, signal.SIG_DFL)


def run_case(root, name, **kwargs):
    case_dir = root / name
    cmd, state, fs, new_bin_bytes = make_case_env(case_dir, root / "bin", **kwargs)
    res = subprocess.run(cmd, env={}, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=30,
                         preexec_fn=reset_signals)
    return res, state, fs, new_bin_bytes


def run_terminal_case(root, rollback):
    name = "terminal-rollback" if rollback else "terminal-activation"
    cmd, state, _, _ = make_case_env(root / name, root / "bin", scenario="interactive-sudo", rollback=rollback)
    pid, master = pty.fork()
    if pid == 0:
        os.execve(cmd[0], cmd, {})
    output = b""
    status = None
    reaped = False
    deadline = time.monotonic() + 8
    try:
        while time.monotonic() < deadline:
            ready, _, _ = select.select([master], [], [], 0.1)
            if ready:
                try:
                    output += os.read(master, 65536)
                except OSError:
                    break
                if b"Password: " in output:
                    os.write(master, b"test-password\n")
                    break
        else:
            raise AssertionError(f"{name}: password prompt unavailable: {output!r}")
        assert b"Password: " in output, f"{name}: password prompt unavailable: {output!r}"
        while time.monotonic() < deadline:
            done, status = os.waitpid(pid, os.WNOHANG)
            if done:
                reaped = True
                break
            time.sleep(0.05)
        else:
            raise AssertionError(f"{name}: did not finish after password")
        assert os.waitstatus_to_exitcode(status) == 0, f"{name}: exit status {status}, output={output!r}"
        trace = (state / "trace").read_text().splitlines()
        assert next(line for line in trace if line.startswith("sudo ")) == "sudo -v", trace
    finally:
        if not reaped:
            try:
                os.killpg(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            os.waitpid(pid, 0)
        os.close(master)


def wait_file(path, timeout_s=10.0):
    deadline = time.monotonic() + timeout_s
    while time.monotonic() < deadline:
        if path.exists():
            return True
        time.sleep(0.01)
    return False


def assert_restored_clean(state, fs, label):
    unit_file = fs / UNIT_PATH.lstrip("/")
    bin_file = fs / BIN_PATH.lstrip("/")
    dropin_file = fs / DROPIN_PATH.lstrip("/")
    assert unit_file.read_bytes() == OLD_UNIT, f"{label}: unit bytes not restored"
    assert bin_file.read_bytes() == OLD_BIN, f"{label}: binary bytes not restored"
    assert not dropin_file.exists(), f"{label}: drop-in still present"
    leftovers = list(unit_file.parent.glob("*.tmp.*")) + list(bin_file.parent.glob("*.tmp.*"))
    assert not leftovers, f"{label}: leftover temp files: {leftovers}"


def run_signal_case(root, name, hold_match, sig, repeat_signals=(), release_hold=True):
    case_dir = root / name
    cmd, state, fs, _ = make_case_env(
        case_dir, root / "bin",
        hold_match=hold_match, hold_seconds=20.0,
        restore_hold_match="systemctl daemon-reload" if repeat_signals else "",
        restore_hold_seconds=5.0 if repeat_signals else 0.0,
    )
    proc = subprocess.Popen(cmd, env={}, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                            preexec_fn=reset_signals)
    try:
        assert wait_file(state / "hold.ready", 10.0), f"{name}: did not reach {hold_match!r}"
        t0 = time.monotonic()
        proc.send_signal(sig)
        if release_hold:
            (state / "hold.go").write_text("go\n")
        if repeat_signals:
            assert wait_file(state / "restore_hold.ready", 10.0), f"{name}: did not enter restore"
            for rsig in repeat_signals:
                proc.send_signal(rsig)
                time.sleep(0.05)
            (state / "restore_hold.go").write_text("go\n")
        if not release_hold:
            proc.wait(timeout=10.0)
            (state / "hold.go").write_text("go\n")
        stdout, stderr = proc.communicate(timeout=10.0)
        elapsed = time.monotonic() - t0
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait()
    label = f"{name} ({sig.name} at {hold_match})"
    assert elapsed < 5.0, f"{label}: took {elapsed:.2f}s (signal did not interrupt wait?)"
    assert proc.returncode == 128 + sig.value, f"{label}: rc={proc.returncode} stderr={stderr!r}"
    assert "Rollback completed and monitoring established" in stderr, f"{label}: missing rollback message, stderr={stderr!r}"
    assert_restored_clean(state, fs, label)
    return elapsed


def run_recovery_case(root, name, script=SCRIPT):
    if name == "lock-timeout":
        case = root / name
        cmd, state, _, _ = make_case_env(case, root / "bin", script=script, rollback=True)
        with (case / "runtime/bb-usable-activation.lock").open("w") as held:
            fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
            result = subprocess.run(cmd, env={}, text=True, capture_output=True, timeout=10)
        assert result.returncode == 75, f"lock rc={result.returncode}: {result.stderr}"
        assert "Waiting up to 50 seconds" in result.stderr and "repeat --rollback" in result.stderr
        assert not any(line.startswith("sudo ") for line in (state / "trace").read_text().splitlines())
        return
    if name in ("guard-failure", "guard-reload", "guard-verify"):
        match = {"guard-failure": "sudo mkdir", "guard-reload": "sudo systemctl daemon-reload",
                 "guard-verify": "systemctl show&FailureAction"}[name]
        result, state, fs, new_bin = run_case(root, name, script=script, rollback=True, fail_match=match)
        assert (fs / UNIT_PATH.lstrip("/")).read_bytes() == NEW_UNIT_TEMPLATE, f"{name}: unit was modified"
        assert (fs / BIN_PATH.lstrip("/")).read_bytes() == new_bin, f"{name}: binary was modified"
        assert not any(line.startswith(("sudo systemctl stop", "sudo systemctl start", "sudo systemctl restart"))
                       for line in (state / "trace").read_text().splitlines())
        assert result.returncode != 0 and "manual recovery commands:" in result.stderr
        return
    points = {
        "kill-before-protection": ("sudo mkdir", "", True),
        "kill-long-wait": ("sleep 420", "", False),
        "kill-query": ("journalctl ", "", False),
        "kill-stop": ("sudo systemctl stop", "", True),
        "kill-after-removal": ("", "hold-after-remove", True),
        "rollback-rearmed": ("", "", False),
    }
    match, scenario, pending_effect = points[name]
    case = root / name
    cmd, state, fs, _ = make_case_env(case, root / "bin", script=script, scenario=scenario,
                                       hold_match=match, hold_seconds=20 if name != "rollback-rearmed" else 0)
    with (case / "out").open("w+") as out, (case / "err").open("w+") as err:
        proc = subprocess.Popen(cmd, env={}, stdout=out, stderr=err, preexec_fn=reset_signals)
        rollback = None
        try:
            if name == "rollback-rearmed":
                assert proc.wait(timeout=20) == 0, "activation failed before rearmed rollback"
            else:
                assert wait_file(state / "hold.ready"), f"did not reach {name}"
                proc.kill()
                assert proc.wait(timeout=5) == -signal.SIGKILL
            backups = list((fs / "var/backups").glob("bb-usable.*"))
            assert len(backups) == 1, f"missing backup for {name}"
            backup = "/var/backups/" + backups[0].name
            rollback = subprocess.Popen(cmd[:-1] + ["--rollback", backup], env={}, stdout=out, stderr=err,
                                        preexec_fn=reset_signals)
            if pending_effect:
                time.sleep(0.15)
                (state / "hold.go").write_text("go\n")
            rc = rollback.wait(timeout=10)
            err.flush(); err.seek(0)
            diagnostic = err.read()
            assert rc == 0, f"{name}: rollback rc={rc}: {diagnostic}"
            assert "Waiting up to 50 seconds" in diagnostic, f"{name}: no lock-wait warning"
            assert_restored_clean(state, fs, name)
            assert (state / "loaded_action").read_text().strip() == "reboot-immediate"
        finally:
            (state / "hold.go").write_text("go\n")
            if proc.poll() is None:
                proc.kill(); proc.wait()
            if rollback is not None and rollback.poll() is None:
                rollback.kill(); rollback.wait()
            if (state / "hold.ready").exists():
                assert wait_file(state / "hold.done", 5), f"{name}: held process did not exit"


def run_mutations(root):
    source = SCRIPT.read_text()
    before = '    sudo mkdir -p "${dropin%/*}" && printf \'[Unit]\\nFailureAction=none\\n\' | sudo tee "$dropin" >/dev/null || return 1\n    sudo systemctl daemon-reload && [[ $(exec 9>&-; prop FailureAction 9>&-) == none ]] || return 1\n'
    reload = 'current=$(exec 9>&-; prop InvocationID 9>&-); [[ $current == "$invocation" ]]\nsudo systemctl daemon-reload\n'
    pause = 'sleep "$1" 9>&- &'
    for label, needle, replacement, case in (
        ("rollback-protection", before, "", "rollback-rearmed"),
        ("final-reload", reload, reload.splitlines(keepends=True)[0], "rollback-rearmed"),
        ("pause-lock", pause, 'sleep "$1" &', "kill-long-wait"),
    ):
        assert source.count(needle) == 1, f"mutation {label} not applicable"
        mutant = root / f"mutant-{label}.sh"
        mutant.write_text(source.replace(needle, replacement))
        mutant_root = root / f"case-{label}"
        mutant_root.mkdir()
        (mutant_root / "bin").symlink_to(root / "bin", target_is_directory=True)
        try:
            run_recovery_case(mutant_root, case, mutant)
        except AssertionError as exc:
            print(f"PASS: mutation {label} rejected: {exc}")
            continue
        raise AssertionError(f"mutation survived: {label}")


def main():
    scratch = pathlib.Path.home() / "scratch/delfos"
    with tempfile.TemporaryDirectory(prefix="activation-test-", dir=scratch) as work:
        root = pathlib.Path(work)
        bin_dir = root / "bin"
        bin_dir.mkdir()
        for name in ALL_STUBS:
            p = bin_dir / name
            p.write_text(STUB)
            p.chmod(0o755)
        # Strict pre-flight isolation check before running any case.
        probe_env = {
            "PATH": str(bin_dir),
            "HOME": str(root / "probe-home"),
            "XDG_RUNTIME_DIR": str(root / "probe-runtime"),
            "XDG_STATE_HOME": str(root / "probe-xdg"),
            "BLACKBOX_DATA": str(root / "probe-data"),
            "DBUS_SESSION_BUS_ADDRESS": "unix:path=/nonexistent",
        }
        verify_isolation(bin_dir, probe_env)
        recovery_cases = ("kill-before-protection", "kill-long-wait", "kill-query", "kill-stop",
                          "kill-after-removal", "rollback-rearmed", "lock-timeout", "guard-failure",
                          "guard-reload", "guard-verify")
        if len(sys.argv) == 3 and sys.argv[1] == "--case":
            if sys.argv[2] in ("terminal-activation", "terminal-rollback"):
                run_terminal_case(root, sys.argv[2] == "terminal-rollback")
                print(f"PASS: {sys.argv[2]}")
                return
            assert sys.argv[2] in recovery_cases
            run_recovery_case(root, sys.argv[2])
            print(f"PASS: {sys.argv[2]}")
            return

        run_terminal_case(root, False)
        run_terminal_case(root, True)

        # Baseline happy path to discover exact steps.
        res, state, fs, new_bin_bytes = run_case(root, "happy")
        assert res.returncode == 0, res.stderr
        assert (fs / BIN_PATH.lstrip("/")).read_bytes() == new_bin_bytes
        assert not (fs / DROPIN_PATH.lstrip("/")).exists()
        assert (state / "loaded_action").read_text().strip() == "reboot-immediate"
        trace = (state / "trace").read_text().splitlines()
        activation_count = len(trace)
        first_window = next(i for i, line in enumerate(trace, 1) if line.startswith("sudo mkdir "))
        first_reload = next(i for i, line in enumerate(trace, 1) if line == "sudo systemctl daemon-reload")
        git_status_step = next(i for i, line in enumerate(trace, 1) if line.startswith("git status "))

        # Check git status failure aborts before cargo/python3.
        res, state, _, _ = run_case(root, "git-status-fail", fail=git_status_step, scenario="stop-after-cargo")
        st_trace = (state / "trace").read_text().splitlines()
        assert res.returncode != 0 and not any(line.startswith(("cargo ", "python3 ")) for line in st_trace), (
            "build reached after git status failed"
        )

        # Check flock contention for activation and manual rollback.
        flock_case = root / "flock"
        cmd_act, st_act, _, _ = make_case_env(flock_case, bin_dir)
        cmd_rb, st_rb, _, _ = make_case_env(flock_case, bin_dir, rollback=True)
        with (flock_case / "runtime/bb-usable-activation.lock").open("w") as held:
            fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
            r1 = subprocess.run(cmd_act, env={}, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            assert r1.returncode != 0 and not any(l.startswith("git ") for l in (st_act / "trace").read_text().splitlines())
            r2 = subprocess.run(cmd_rb, env={}, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            assert r2.returncode == 75 and "repeat --rollback" in r2.stderr
            assert not any(l.startswith("sudo ") for l in (st_rb / "trace").read_text().splitlines())

        # Parallelize independent failure, scenario, ETXTBSY, corruption, and signal cases.
        tasks = []
        errors = []
        def check(fn, label):
            try:
                fn()
            except Exception as exc:
                errors.append(f"{label}: {exc}")

        with ThreadPoolExecutor(max_workers=6) as pool:
            for name in recovery_cases:
                tasks.append(pool.submit(check, lambda n=name: run_recovery_case(root, n), name))
            tasks.append(pool.submit(check, lambda: run_mutations(root), "mutations"))
            # Every single command failure in activation.
            for step in range(1, activation_count + 1):
                def _step(s=step):
                    r, st, f, _ = run_case(root, f"fail-step-{s}", fail=s)
                    assert r.returncode != 0, (s, trace[s - 1], r.stdout, r.stderr)
                    if s >= first_window:
                        assert (st / "rollback").read_text().strip() == "yes", (s, trace[s - 1], r.stderr)
                        assert "monitoring established" in r.stderr, (s, trace[s - 1], r.stderr)
                        assert_restored_clean(st, f, f"fail-step-{s}")
                tasks.append(pool.submit(check, _step, f"fail-step-{step}"))

            # Identity and state scenarios.
            before_window = {"wrong-sha", "dirty", "actions-1", "actives-1", "execs-1"}
            scenarios = before_window | {
                "actions-2", "actions-3", "actions-4", "actives-2", "actives-3",
                "execs-2", "bad-result", "bad-pid", "no-heartbeat", "bad-log",
                "bad-fsuid", "missing-thread", "invocation-1", "invocation-2",
                "invocation-3", "invocation-4",
            }
            for sc in sorted(scenarios):
                def _sc(s=sc):
                    r, st, f, _ = run_case(root, f"scenario-{s}", scenario=s)
                    assert r.returncode != 0, (s, r.stdout, r.stderr)
                    if s not in before_window:
                        assert "monitoring established" in r.stderr, (s, r.stderr)
                        assert_restored_clean(st, f, f"scenario-{s}")
                tasks.append(pool.submit(check, _sc, f"scenario-{sc}"))

            # Start timeout.
            def _start_timeout():
                r, st, f, _ = run_case(root, "start-timeout", scenario="start-timeout")
                tr = (st / "trace").read_text().splitlines()
                assert r.returncode != 0 and sum(l == "sudo systemctl stop bb-usable.service" for l in tr) == 2
                assert "monitoring established" in r.stderr
                assert_restored_clean(st, f, "start-timeout")
            tasks.append(pool.submit(check, _start_timeout, "start-timeout"))

            # Rollback unavailable after drop-in is installed.
            def _rb_unavail():
                r, st, f, _ = run_case(root, "rollback-unavailable", fail=first_reload, scenario="rollback-unavailable")
                assert r.returncode != 0 and "ROLLBACK FAILED" in r.stderr
                assert (f / DROPIN_PATH.lstrip("/")).exists(), "drop-in must remain on ROLLBACK FAILED"
            tasks.append(pool.submit(check, _rb_unavail, "rollback-unavailable"))

            # ETXTBSY tests (Text file busy on direct write to /usr/local/bin/bb-usable).
            def _etxtbsy_install():
                r, st, f, nb = run_case(root, "etxtbsy-install", etxtbsy=True)
                assert r.returncode == 0, f"install failed with ETXTBSY: {r.stderr}"
                assert (f / BIN_PATH.lstrip("/")).read_bytes() == nb
                assert not (f / DROPIN_PATH.lstrip("/")).exists()
            tasks.append(pool.submit(check, _etxtbsy_install, "etxtbsy-install"))

            def _etxtbsy_restore():
                r, st, f, _ = run_case(root, "etxtbsy-restore", etxtbsy=True, scenario="bad-result")
                assert r.returncode != 0
                assert "Rollback completed and monitoring established" in r.stderr, r.stderr
                assert_restored_clean(st, f, "etxtbsy-restore")
            tasks.append(pool.submit(check, _etxtbsy_restore, "etxtbsy-restore"))

            # Write failure on install preserves installed file and cleans temp files.
            for label, match, once in (
                ("write-fail-bin-cp", "sudo cp -a&target/release/bb-usable&/usr/local/bin/bb-usable.tmp.", False),
                ("write-fail-bin-mv", "sudo mv -Tf&/usr/local/bin/bb-usable.tmp.", True),
                ("write-fail-unit-cp", "sudo cp -a&/etc/systemd/system/bb-usable.service.tmp.", True),
                ("write-fail-unit-mv", "sudo mv -Tf&/etc/systemd/system/bb-usable.service.tmp.", True),
            ):
                def _wf(lbl=label, m=match, fo=once):
                    r, st, f, _ = run_case(root, lbl, fail_match=m, fail_once=fo)
                    assert r.returncode != 0
                    assert "Rollback completed and monitoring established" in r.stderr, f"{lbl}: {r.stderr}"
                    assert_restored_clean(st, f, lbl)
                tasks.append(pool.submit(check, _wf, label))

            # Write failure during restore keeps drop-in armed as none and reports failure.
            for label, match in (
                ("rb-write-fail-bin-cp", "sudo cp -a&/var/backups/&/usr/local/bin/bb-usable.tmp."),
                ("rb-write-fail-unit-cp", "sudo cp -a&/var/backups/&/etc/systemd/system/bb-usable.service.tmp."),
            ):
                def _rwf(lbl=label, m=match):
                    r, st, f, _ = run_case(root, lbl, scenario="bad-result", fail_match=m)
                    assert r.returncode != 0
                    assert "ROLLBACK FAILED" in r.stderr, f"{lbl}: {r.stderr}"
                    assert (f / DROPIN_PATH.lstrip("/")).exists(), f"{lbl}: drop-in must remain!"
                tasks.append(pool.submit(check, _rwf, label))

            # Rollback content verification catches corruption before removing drop-in.
            for mode in ("bin", "unit"):
                def _corrupt(m=mode):
                    r, st, f, _ = run_case(root, f"corrupt-restore-{m}", scenario="bad-result", corrupt_restore=m)
                    assert r.returncode != 0
                    assert "ROLLBACK FAILED" in r.stderr, f"corrupt-restore-{m}: {r.stderr}"
                    assert (f / DROPIN_PATH.lstrip("/")).exists(), f"corrupt-restore-{m}: drop-in was removed!"
                tasks.append(pool.submit(check, _corrupt, f"corrupt-restore-{mode}"))

                def _corrupt_post(m=mode):
                    r, st, f, _ = run_case(root, f"corrupt-post-{m}", scenario="bad-result", corrupt_post=m)
                    assert r.returncode != 0
                    assert "ROLLBACK FAILED" in r.stderr, f"corrupt-post-{m}: {r.stderr}"
                    assert (f / DROPIN_PATH.lstrip("/")).exists(), f"corrupt-post-{m}: drop-in was removed!"
                tasks.append(pool.submit(check, _corrupt_post, f"corrupt-post-{mode}"))

            # Signal tests: HUP, INT, TERM across every segment of the window (6 x 3 = 18 cases).
            segments = (
                ("setup", "sudo systemctl daemon-reload", True),
                ("start", "systemctl start bb-usable.service", True),
                ("wait-420", "sleep 420", False),
                ("wait-45", "sleep 45", False),
                ("verify", "journalctl _SYSTEMD_INVOCATION_ID=", True),
                ("rearm", "sudo rm /etc/systemd/system/bb-usable.service.d/00-activation.conf", True),
            )
            signals = (signal.SIGHUP, signal.SIGINT, signal.SIGTERM)
            for seg_name, seg_match, rel in segments:
                for sig in signals:
                    def _sig(sn=seg_name, sm=seg_match, sg=sig, rh=rel):
                        run_signal_case(root, f"sig-{sn}-{sg.name}", sm, sg, release_hold=rh)
                    tasks.append(pool.submit(check, _sig, f"sig-{seg_name}-{sig.name}"))

            # Repeated signals during rollback must be ignored (do not release sleep hold).
            for sig in signals:
                def _rep(sg=sig):
                    run_signal_case(
                        root, f"sig-repeat-{sg.name}", "sleep 420", sg,
                        repeat_signals=(signal.SIGHUP, signal.SIGINT, signal.SIGTERM, sg),
                        release_hold=False,
                    )
                tasks.append(pool.submit(check, _rep, f"sig-repeat-{sig.name}"))

            for t in tasks:
                t.result()

        # Manual --rollback happy path and every single step failure.
        rb_res, rb_st, rb_fs, _ = run_case(root, "manual-rollback", rollback=True)
        assert rb_res.returncode == 0, rb_res.stderr
        assert_restored_clean(rb_st, rb_fs, "manual-rollback")
        rb_trace = (rb_st / "trace").read_text().splitlines()
        with ThreadPoolExecutor(max_workers=6) as pool:
            rb_tasks = []
            for step in range(1, len(rb_trace) + 1):
                def _rstep(s=step):
                    r, _, _, _ = run_case(root, f"rb-fail-{s}", fail=s, rollback=True)
                    assert r.returncode != 0, (s, rb_trace[s - 1], r.stdout, r.stderr)
                rb_tasks.append(pool.submit(check, _rstep, f"rb-fail-{step}"))
            for t in rb_tasks:
                t.result()

        if errors:
            for e in errors:
                print(f"FAIL: {e}")
            raise SystemExit(1)

        print(
            f"PASS: isolation verified, activation, {activation_count} command failures, "
            f"{len(scenarios)} scenarios, ETXTBSY install/restore, write failures, "
            f"4 restore corruption checks, {len(segments) * len(signals)} signal-in-window cases, "
            f"{len(signals)} repeated-signal rollback cases, {len(rb_trace)} rollback failures, "
            f"{len(recovery_cases)} recovery cases, 3 mutations"
        )


if __name__ == "__main__":
    main()
