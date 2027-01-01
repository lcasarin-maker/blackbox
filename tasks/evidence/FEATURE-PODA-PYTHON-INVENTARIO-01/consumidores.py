"""Print every textual reference to each file of lista.txt, grouped by consumer class."""

import os
import pathlib
import re
import subprocess
import sys

BASE = "80c7c3fb"
here = pathlib.Path(__file__).resolve().parent
home = str(pathlib.Path.home())


def run(path, *command):
    """Output of a read-only command; a failure ends the script naming `path`."""
    try:
        return subprocess.check_output(command, stderr=subprocess.PIPE).decode("utf-8", errors="replace")
    except (OSError, subprocess.CalledProcessError) as error:
        sys.exit(f"consumidores: cannot read {path}: {error}")


def git(path, *args):
    return run(path, "git", "-C", str(here), *args)


def lines(path):
    return git(path, "cat-file", "blob", f"{BASE}:{path}").split("\n")


def host_files():
    """Installed units. What the host denies is printed as not checked (system ExecStart via `systemctl show`)."""
    for scope, directory in (
        ((), pathlib.Path("/etc/systemd/system")),
        (("--user",), pathlib.Path.home() / ".config/systemd/user"),
    ):
        def denied(error):
            if not isinstance(error, PermissionError):
                sys.exit(f"consumidores: cannot read {error.filename}: {error}")
            print(f"NO COMPROBADO: {error.filename} (directorio sin permiso)".replace(home, "~"))

        for folder, dirs, files in os.walk(directory, onerror=denied):
            dirs.sort()
            for file in sorted(files):
                path = pathlib.Path(folder, file)
                if path.suffix not in (".service", ".timer", ".conf") or str(path.resolve()) == "/dev/null":
                    continue
                name = "HOST:" + str(path).replace(home, "~")
                try:
                    yield name, path.read_text("utf-8", errors="replace").split("\n")
                except PermissionError:
                    shown = ""
                    if path.suffix == ".service":
                        shown = run(path, "systemctl", *scope, "show", path.name, "-p", "ExecStart", "--no-pager")
                    shown = shown.strip().split(" ; ignore_errors")[0].replace(home, "~")
                    print(f"NO COMPROBADO: {name} (sin permiso de lectura) {shown}".rstrip())
                    yield name, [shown]
                except OSError as error:
                    if isinstance(error, FileNotFoundError) and path.is_symlink():
                        print(f"NO COMPROBADO: {name} (enlace roto)")
                        continue
                    sys.exit(f"consumidores: cannot read {path}: {error}")


tracked = git(f"tree of {BASE}", "-c", "core.quotePath=false", "ls-tree", "-r", "--full-tree", "--name-only", BASE).splitlines()
if "bin/bb" not in tracked:
    sys.exit(f"consumidores: cannot read tree of {BASE}: incomplete listing")
corpus = [(f, lines(f)) for f in tracked]
corpus += list(host_files())


def kind(name):
    if name.startswith("HOST:"):
        return "host"
    if name.startswith("tests/") or "/test_" in name or name.startswith("test_"):
        return "test"
    if name.startswith("tasks/backlog/"):
        return "backlog"
    if name.startswith(("tasks/", "docs/evidence/", "docs/history")):
        return "hist"
    if name.endswith(".md"):
        return "doc"
    return "prod"


for target in (here / "lista.txt").read_text().split():
    stem = pathlib.PurePosixPath(target).stem
    base = pathlib.PurePosixPath(target).name
    if target.endswith(".service"):
        pattern = re.escape(stem)
    else:
        mod = re.escape(stem)
        pattern = (
            rf"(?<![\w-]){re.escape(base)}(?![\w-])"
            rf"|\btools(\.testigo)?\.{mod}\b"
            rf"|\bfrom tools(\.testigo)? import [^#]*\b{mod}\b"
            rf"|^\s*(import|from) {mod}\b"
            rf"|[\"']{mod}[\"']"
        )
    rx = re.compile(pattern)
    found = {}
    for name, body in corpus:
        if name == target:
            continue
        hits = [i for i, text in enumerate(body, 1) if rx.search(text)]
        if hits:
            found.setdefault(kind(name), []).append(f"{name}:{','.join(map(str, hits[:4]))}")
    size = len(lines(target)) - 1
    print(f"## {target} {size}")
    for k in sys.argv[1:] or ("prod", "host", "backlog", "doc", "test", "hist"):
        if k in found:
            print(f"  {k}: " + " ".join(found[k]))
