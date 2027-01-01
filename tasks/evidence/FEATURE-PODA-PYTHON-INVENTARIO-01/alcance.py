"""Recount the Python under tools/ that no production entry point reaches (comments are not consumers)."""

import ast
import pathlib
import re
import subprocess

root = pathlib.Path(subprocess.check_output(["git", "rev-parse", "--show-toplevel"], text=True).strip())
tracked = subprocess.check_output(["git", "-C", str(root), "ls-files"], text=True).split("\n")
modules = {f for f in tracked if f.startswith("tools/") and f.endswith(".py")}
by_stem = {pathlib.PurePosixPath(m).stem: m for m in modules}
invocation = re.compile(
    r"-m[ \"',]+tools\.(?:testigo\.)?(\w+)|tools/(?:testigo/)?(\w+)\.py|\.\./tools/(\w+)\.py|_cargar_origen\(\"(\w+)\.py\""
)
entry_points = [
    f
    for f in tracked
    if f.startswith(("bin/", "systemd/", "adopted/")) and not f.endswith((".md", ".txt"))
    or f.startswith("tools/") and f.endswith((".sh", ".service"))
    or f in ("enable-privileged.sh", "data/apt-paquetes-criticos.txt")
]
seen: dict[str, str] = {}
pending = []


def reach(module, why):
    if module and module not in seen:
        seen[module] = why
        pending.append(module)


for name in entry_points:
    text = (root / name).read_text("utf-8", errors="replace")
    usable_doc = name in ("bin/bb-usable", "bin/bb-guardia-proceso")
    if usable_doc:
        text = re.sub(r'""".*?"""', "", text, flags=re.S)
    for line in text.split("\n"):
        if line.lstrip().startswith(("#", ";")) and not line.startswith("#!"):
            continue
        for groups in invocation.findall(line):
            reach(by_stem.get(next(g for g in groups if g)), name)
reach("tools/inventario.py", "temis.json:inventario-spec")
reach("tools/verify_clock_cap_tradeoff.py", "temis.json:clock-gpu-ab-required")

while pending:
    current = pending.pop()
    tree = ast.parse((root / current).read_text("utf-8"))
    names = set()
    for node in ast.walk(tree):
        if isinstance(node, ast.ImportFrom) and node.module and node.module.split(".")[0] == "tools":
            names.update(node.module.split(".")[1:])
            names.update(a.name for a in node.names)
        elif isinstance(node, ast.Import):
            names.update(a.name.split(".")[-1] for a in node.names if a.name.startswith("tools."))
        elif isinstance(node, ast.Constant) and isinstance(node.value, str):
            match = re.fullmatch(r"(?:tools\.)?(\w+)(?:\.py)?", node.value)
            if match and node.value.startswith(("tools.", "origen_proceso", "mapa_memoria", "muestreo_1s", "gpumem.py")):
                names.add(match.group(1))
    for n in sorted(names):
        reach(by_stem.get(n), current)

orphans = sorted(modules - set(seen) - {"tools/__init__.py"})
total = 0
for m in orphans:
    count = (root / m).read_text("utf-8").count("\n")
    total += count
    print(f"{m}\t{count}")
print(f"unreached_files={len(orphans)} unreached_lines={total} tools_python_files={len(modules)}")
