"""Fail unless every ABSORBER/CONSERVAR row cites a base-tree file:line that names the file.

SPEC.md, the file itself and RETIRAR files do not count. Units are listed apart: systemd consumes them, not a file.
"""

import pathlib
import re
import subprocess
import sys

BASE = "80c7c3fb"
here = pathlib.Path(__file__).resolve().parent


def show(path):
    return subprocess.check_output(["git", "-C", str(here), "show", f"{BASE}:{path}"], stderr=subprocess.DEVNULL)


def cites(name, path, number):
    if path in (name, "SPEC.md") or path in retired:
        return False
    try:
        body = show(path).decode("utf-8", "replace").split("\n")
    except subprocess.CalledProcessError:
        return False
    return 0 < number <= len(body) and pathlib.PurePosixPath(name).stem in body[number - 1]


rows = [line.split("\t") for line in (here / "veredictos.tsv").read_text("utf-8").splitlines()]
retired = {r[0] for r in rows if r[1] == "RETIRAR"}
units = [r[0] for r in rows if r[1] != "RETIRAR" and r[0].endswith(".service")]
kept = [r for r in rows if r[1] != "RETIRAR" and r[0] not in units]
bad = [r[0] for r in kept if not any(cites(r[0], p, int(n)) for p, n in re.findall(r"([\w./@-]+):(\d+)", r[3]))]
for name in bad:
    print(f"sin consumidor comprobable: {name}")
print(f"filas={len(kept)} sin_evidencia={len(bad)} unidades_aparte={units}")
sys.exit(1 if bad else 0)
