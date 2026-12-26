#!/usr/bin/env python3
"""Physical GPU/PSI/cgroup/disk idle-window arbiter for Blackbox (`bb-ventana-gpu/1`)."""
from __future__ import annotations

import argparse
import contextlib
import fcntl
import json
import os
import re
import shutil
import sys
from datetime import datetime, timezone
from pathlib import Path
from typing import Iterator

ESQUEMA = "bb-ventana-gpu/1"
DATA_DIR = Path(os.environ.get("BLACKBOX_DATA", str(Path.home() / ".local/share/blackbox")))
VENTANA_RUTA = DATA_DIR / "ventana_gpu.json"
GPU_LOCK = Path("/srv/ai/gpu_governance/gpu.lock")
BLOCKING_CGROUPS = ("app-bb-trabajo.slice", "liberation_job.scope")
MIN_DISK_FREE_PCT = 15.0
MIN_DISK_FREE_GB = 20.0


def gpu_lock_libre(lock_path: Path = GPU_LOCK) -> tuple[bool, str]:
    """Return (True, 'ok') if the GPU governance lock is absent or uncontended."""
    if not lock_path.exists():
        return True, "ok"
    fd = os.open(lock_path, os.O_RDONLY | os.O_NOFOLLOW)
    try:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            fcntl.flock(fd, fcntl.LOCK_UN)
            return True, "ok"
        except BlockingIOError:
            return False, "gpu_lock_ocupado"
    finally:
        os.close(fd)


def psi_memoria_avg10(psi_path: Path = Path("/proc/pressure/memory")) -> float | None:
    """Read memory PSI avg10 values; return max avg10 or None if unreadable."""
    try:
        text = psi_path.read_text(encoding="ascii", errors="replace")
    except OSError:
        return None
    vals = [float(v) for v in re.findall(r"avg10=([\d.]+)", text)]
    return max(vals) if vals else None


def cgroups_bloqueantes(
    cgroup_text: str | None = None,
    *,
    blocking: tuple[str, ...] = BLOCKING_CGROUPS,
) -> list[str]:
    """Return blocking cgroup unit names found in /proc/self/cgroup or provided text."""
    if cgroup_text is None:
        try:
            cgroup_text = Path("/proc/self/cgroup").read_text(encoding="ascii", errors="replace")
        except OSError:
            return []
    found: list[str] = []
    for unit in blocking:
        if any(unit in line.strip().split("/") for line in cgroup_text.splitlines()):
            found.append(unit)
    return found


def chequear_disco(paths: tuple[Path, ...] | None = None) -> dict:
    """Check free space on root and data mounts; alert below 15% or 20 GiB free."""
    targets = paths or (Path("/"), Path.home() / "data")
    mounts: dict[str, dict] = {}
    alerta = False
    for target in targets:
        if not target.exists():
            continue
        usage = shutil.disk_usage(target)
        free_gb = round(usage.free / (1024**3), 2)
        free_pct = round((usage.free / usage.total) * 100.0, 2) if usage.total else 0.0
        low = free_pct < MIN_DISK_FREE_PCT or free_gb < MIN_DISK_FREE_GB
        if low:
            alerta = True
        mounts[str(target)] = {"free_gb": free_gb, "free_pct": free_pct, "alerta": low}
    return {"alerta": alerta, "mounts": mounts}


def evaluar_ventana(
    *,
    lock_path: Path = GPU_LOCK,
    psi_path: Path = Path("/proc/pressure/memory"),
    cgroup_text: str | None = None,
    disk_paths: tuple[Path, ...] | None = None,
) -> dict:
    """Evaluate physical GPU/memory/cgroup/disk state fail-closed under bb-ventana-gpu/1."""
    lock_ok, lock_reason = gpu_lock_libre(lock_path)
    psi_avg10 = psi_memoria_avg10(psi_path)
    cgroups = cgroups_bloqueantes(cgroup_text)
    disco = chequear_disco(disk_paths)

    libre = True
    motivo = "ok"
    if not lock_ok:
        libre = False
        motivo = lock_reason
    elif psi_avg10 is None:
        libre = False
        motivo = "psi_ilegible"
    elif psi_avg10 > 0.0:
        libre = False
        motivo = f"psi_memoria_alta:{psi_avg10:.2f}"
    elif cgroups:
        libre = False
        motivo = f"cgroup_bloqueante:{','.join(cgroups)}"

    return {
        "esquema": ESQUEMA,
        "actualizado": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "libre": libre,
        "motivo": motivo,
        "gpu_lock_libre": lock_ok,
        "psi_mem_avg10": psi_avg10,
        "cgroups_activos": cgroups,
        "disco": disco,
    }


def publicar_ventana(ruta: Path = VENTANA_RUTA, **kwargs) -> Path:
    """Atomically publish the evaluated bb-ventana-gpu/1 JSON contract."""
    payload = evaluar_ventana(**kwargs)
    ruta.parent.mkdir(parents=True, exist_ok=True)
    tmp = ruta.with_suffix(".json.tmp")
    tmp.write_text(json.dumps(payload, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    os.chmod(tmp, 0o644)
    os.replace(tmp, ruta)
    return ruta


@contextlib.contextmanager
def lease_gpu(lock_path: Path = GPU_LOCK) -> Iterator[None]:
    """Single physical flock owner in Blackbox for non-blocking GPU governance."""
    if not lock_path.exists():
        yield
        return
    fd = os.open(lock_path, os.O_RDONLY | os.O_NOFOLLOW)
    try:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise RuntimeError("gpu_lock_ocupado") from None
        yield
    finally:
        os.close(fd)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Arbitro fisico de ventana GPU y disco (bb-ventana-gpu/1)")
    parser.add_argument("--publicar", action="store_true", help="Evalua y publica ventana_gpu.json")
    parser.add_argument("--verificar", action="store_true", help="Evalua e imprime estado JSON sin publicar")
    parser.add_argument("--ruta", type=Path, default=VENTANA_RUTA)
    args = parser.parse_args(argv)
    if args.publicar:
        out = publicar_ventana(args.ruta)
        print(out.read_text(encoding="utf-8"), end="")
        return 0
    doc = evaluar_ventana()
    print(json.dumps(doc, indent=2, ensure_ascii=False))
    return 0 if doc["libre"] else 1


if __name__ == "__main__":
    sys.exit(main())
