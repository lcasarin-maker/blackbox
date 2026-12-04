#!/usr/bin/env python3
"""Adjust worker CPU quota from Blackbox thermal telemetry."""

from __future__ import annotations

import argparse
from dataclasses import dataclass
from datetime import datetime, timezone
import json
import math
import os
from pathlib import Path
import signal
import sys
import subprocess
import time

DATA_DIR = Path(os.environ.get("BLACKBOX_DATA", Path.home() / ".local/share/blackbox"))
THERMAL_STATE_PATH = DATA_DIR / "estado_termico.json"
TELEMETRY_PATH = DATA_DIR / "atom_gpu_telemetry.jsonl"
LOG_PATH = Path.home() / ".local/state/blackbox/thermal-governor.jsonl"
PROC_DIR = Path("/proc")
INTERVALO_S = 5.0
LATIDO_TERMICO_S = 60.0
LATIDO_CPU_S = 30.0
QUOTA_STEP_INTERVAL_SECONDS = 30.0
MISSING_TELEMETRY_LIMIT_SECONDS = 2 * 60
ANCHO_COLA_BYTES = 256 * 1024
CPU_SLICE = "app-bb-trabajo.slice"
CPU_QUOTA_STEPS = (400, 200, 100)
FULL_CPU_QUOTA = CPU_QUOTA_STEPS[0]

NOMBRES_PROTEGIDOS = {
    "systemd", "orca-ide", "orca-agents", "orca-provider-exec", "orca-sidecar",
    "gnome-shell", "xorg", "xwayland", "rustdesk", "sshd", "sudo",
    "tailscaled", "docker", "dockerd", "containerd", "containerd-shim",
    "containerd-shim-runc-v2", "rootlesskit", "postgres", "postmaster",
    "vllm",
}
NOMBRES_ANCESTRO_DENEGADO = {
    "sshd", "sudo", "tailscaled", "docker", "dockerd", "containerd",
    "containerd-shim", "containerd-shim-runc-v2", "rootlesskit", "postgres",
    "postmaster", "vllm",
}
CLI_AGENTES = {"codex", "claude", "agy", "antigravity", "gemini", "opencode"}
MARCAS_PTY_AGENTE = {
    "ORCA_AGENT_SESSION", "ORCA_AGENT_ID", "ORCA_AGENT_IDENTITY",
    "CODEX_THREAD_ID", "CLAUDE_SESSION_ID",
}
INTERACTIVE_SHELLS = {"bash", "zsh", "fish", "ksh", "csh", "tcsh", "sh", "dash"}


@dataclass(frozen=True)
class Proceso:
    pid: int
    ppid: int
    comm: str
    argv: tuple[str, ...]
    exe: str
    inicio: int
    tty: int
    process_group: int
    foreground_group: int
    cwd: str


def _nombre(path: str) -> str:
    return Path(path).name.lower()


def _script_python(proceso: Proceso) -> str | None:
    executable = os.path.realpath(proceso.exe.removesuffix(" (deleted)"))
    if not Path(executable).name.lower().startswith("python"):
        return None
    argv = proceso.argv
    index = 1
    while index < len(argv):
        token = argv[index]
        if token in {"-c", "-m", "--help", "--version", "-h", "-V"}:
            return None
        if token in {"-X", "-W", "--check-hash-based-pycs"}:
            index += 2
            continue
        if token == "--":
            index += 1
            break
        if token.startswith("-"):
            index += 1
            continue
        break
    if index >= len(argv):
        return None
    script = Path(argv[index])
    if not script.is_absolute():
        if not proceso.cwd:
            return None
        script = Path(proceso.cwd) / script
    return os.path.realpath(script)


def _script_invocado(proceso: Proceso, segmentos_objetivo: tuple[str, ...]) -> bool:
    script = _script_python(proceso)
    return script is not None and tuple(Path(script).parts[-len(segmentos_objetivo):]) == segmentos_objetivo


def _leer_cwd(directory: Path) -> str:
    try:
        return os.readlink(directory / "cwd")
    except OSError:
        return ""


def _leer_proceso(proc_dir: Path, pid: int) -> Proceso | None:
    directory = proc_dir / str(pid)
    try:
        stat = (directory / "stat").read_text(encoding="ascii")
        inicio_comm = stat.find("(")
        fin_comm = stat.rfind(")")
        if inicio_comm < 0 or fin_comm < inicio_comm:
            return None
        campos = stat[fin_comm + 2:].split()
        argv = tuple(
            token.decode("utf-8", errors="replace")
            for token in (directory / "cmdline").read_bytes().split(b"\0")
            if token
        )
        try:
            exe = os.readlink(directory / "exe")
        except OSError:
            exe = argv[0] if argv else stat[inicio_comm + 1:fin_comm]
        return Proceso(
            pid=int(stat[:inicio_comm].strip()),
            ppid=int(campos[1]),
            comm=stat[inicio_comm + 1:fin_comm],
            argv=argv,
            exe=exe,
            inicio=int(campos[19]),
            tty=int(campos[4]),
            process_group=int(campos[2]),
            foreground_group=int(campos[5]),
            cwd=_leer_cwd(directory),
        )
    except (OSError, ValueError, IndexError):
        return None


def _leer_procesos(proc_dir: Path) -> dict[int, Proceso]:
    procesos = {}
    try:
        entries = list(proc_dir.iterdir())
    except OSError:
        return procesos
    for entry in entries:
        if entry.name.isdigit():
            proceso = _leer_proceso(proc_dir, int(entry.name))
            if proceso is not None:
                procesos[proceso.pid] = proceso
    return procesos


def _ancestros(proceso: Proceso, procesos: dict[int, Proceso]) -> list[Proceso]:
    result = []
    vistos = set()
    pid = proceso.ppid
    while pid in procesos and pid not in vistos:
        vistos.add(pid)
        parent = procesos[pid]
        result.append(parent)
        pid = parent.ppid
    return result


def _is_interactive_shell(proceso: Proceso) -> bool:
    if (
        proceso.tty == 0
        or (
            _nombre(proceso.exe) not in INTERACTIVE_SHELLS
            and proceso.comm.lower() not in INTERACTIVE_SHELLS
        )
    ):
        return False
    args = proceso.argv[1:]
    return "-i" in args or not any(not arg.startswith("-") for arg in args)


def _is_terminal_protected(proceso: Proceso) -> bool:
    if _is_interactive_shell(proceso):
        return True
    return (
        proceso.tty != 0
        and proceso.process_group > 0
        and proceso.foreground_group > 0
        and proceso.process_group == proceso.foreground_group
    )


def _es_heavy_job(proceso: Proceso) -> bool:
    return _script_invocado(proceso, ("tools", "heavy_job.py"))


def _es_retrieval(proceso: Proceso) -> bool:
    return _script_invocado(proceso, ("retrieval_server.py",))


def _es_vllm_embed(proceso: Proceso) -> bool:
    argv = proceso.argv
    executable = _nombre(proceso.exe)
    if executable == "vllm" or proceso.comm.lower() == "vllm":
        return True
    is_python = Path(os.path.realpath(proceso.exe.removesuffix(" (deleted)"))).name.lower().startswith("python")
    is_vllm_module = any(token.startswith("vllm.") for token in argv)
    has_embedding_task = any(
        argv[index] == "--task" and argv[index + 1].lower() == "embed"
        for index in range(len(argv) - 1)
    )
    return is_python and is_vllm_module and has_embedding_task


def _es_protegido(proceso: Proceso, self_pid: int) -> bool:
    if proceso.pid == self_pid:
        return True
    nombres = {_nombre(proceso.exe), proceso.comm.lower()}
    return bool(nombres & NOMBRES_PROTEGIDOS) or _es_retrieval(proceso) or _es_vllm_embed(proceso)


def _bloqueado_por_ancestro(proceso: Proceso, procesos: dict[int, Proceso]) -> bool:
    for parent in _ancestros(proceso, procesos):
        nombres = {_nombre(parent.exe), parent.comm.lower()}
        if nombres & NOMBRES_ANCESTRO_DENEGADO or _es_retrieval(parent) or _es_vllm_embed(parent):
            return True
    return False


def _es_cli_agente(proceso: Proceso, procesos: dict[int, Proceso]) -> bool:
    if _is_terminal_protected(proceso):
        return False
    if _nombre(proceso.exe) not in CLI_AGENTES and proceso.comm.lower() not in CLI_AGENTES:
        return False
    if _bloqueado_por_ancestro(proceso, procesos):
        return False
    ancestors = _ancestros(proceso, procesos)
    return any(parent.comm.lower() == "orca-agents" for parent in ancestors)


def _tiene_marca_pty(proc_dir: Path, pid: int) -> bool:
    try:
        names = {
            row.split(b"=", 1)[0].decode("ascii", errors="ignore")
            for row in (proc_dir / str(pid) / "environ").read_bytes().split(b"\0")
            if row
        }
    except OSError:
        return False
    return bool(names & MARCAS_PTY_AGENTE)


def _es_raiz_pty(
    proceso: Proceso, procesos: dict[int, Proceso], proc_dir: Path
) -> bool:
    if (
        proceso.tty == 0
        or _is_terminal_protected(proceso)
        or _bloqueado_por_ancestro(proceso, procesos)
    ):
        return False
    if any(_es_cli_agente(parent, procesos) for parent in _ancestros(proceso, procesos)):
        return True
    return _tiene_marca_pty(proc_dir, proceso.pid) and any(
        parent.comm.lower() == "orca-agents" or _nombre(parent.exe) == "orca-ide"
        for parent in _ancestros(proceso, procesos)
    )


def _raiz_permitida(
    proceso: Proceso,
    procesos: dict[int, Proceso],
    proc_dir: Path,
) -> tuple[int, str, int] | None:
    if _is_terminal_protected(proceso):
        return None
    camino = [proceso, *_ancestros(proceso, procesos)]
    for candidato in camino:
        if _bloqueado_por_ancestro(candidato, procesos):
            continue
        if not _is_terminal_protected(candidato) and _es_heavy_job(candidato):
            return candidato.pid, "heavy_job", candidato.inicio
    for candidato in camino:
        if _es_raiz_pty(candidato, procesos, proc_dir):
            return candidato.pid, "orca-agent-pty", candidato.inicio
    for candidato in camino:
        if _es_cli_agente(candidato, procesos):
            return candidato.pid, "orca-agent-session", candidato.inicio
    return None


def _fecha_epoch(value: str) -> float | None:
    if not isinstance(value, str):
        return None
    try:
        parsed = datetime.fromisoformat(value.replace("Z", "+00:00"))
        return parsed.timestamp()
    except (ValueError, TypeError):
        return None


def _leer_estado_termico(path: Path, now: float) -> dict | None:
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
        if not isinstance(data, dict):
            return None
        updated = _fecha_epoch(data["actualizado"])
        temp = data.get("temp_c")
        if (
            data.get("esquema") != "bb-estado-termico/2"
            or updated is None
            or now - updated > LATIDO_TERMICO_S
            or now < updated - 5
            or data.get("estado") not in {"normal", "sostenida", "sobre_100"}
            or not isinstance(temp, (int, float))
            or not math.isfinite(temp)
        ):
            return None
        zones_hot = data.get("zonas_en_sostenida", [])
        if not isinstance(zones_hot, list):
            return None
        return {
            "estado": data["estado"],
            "temp_c": float(temp),
            "actualizado": updated,
            "zonas_en_sostenida": zones_hot,
        }
    except (OSError, ValueError, KeyError, TypeError):
        return None


def _ultima_actualizacion_termica(path: Path) -> float | None:
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
        if not isinstance(data, dict):
            return None
        return _fecha_epoch(data.get("actualizado"))
    except (OSError, ValueError):
        return None


def _leer_cpu_top(path: Path, now: float) -> list[dict] | None:
    try:
        with path.open("rb") as handle:
            handle.seek(0, os.SEEK_END)
            handle.seek(max(0, handle.tell() - ANCHO_COLA_BYTES))
            text = handle.read().decode("utf-8", errors="ignore")
    except OSError:
        return None
    for line in reversed(text.splitlines()):
        try:
            sample = json.loads(line)
        except ValueError:
            continue
        if not isinstance(sample, dict):
            continue
        if sample.get("evento") != "muestra" or not isinstance(sample.get("cpu_processes"), list):
            continue
        timestamp = _fecha_epoch(sample.get("ts"))
        rows = sample["cpu_processes"]
        if timestamp is None or now - timestamp > LATIDO_CPU_S or now < timestamp - 5:
            return None
        return [
            row for row in rows
            if isinstance(row, dict)
            and isinstance(row.get("pid"), int)
            and isinstance(row.get("cpu_pct"), (int, float))
            and math.isfinite(row["cpu_pct"])
            and row["cpu_pct"] > 0
        ]
    return None


class ReguladorTermico:
    """Adjust the worker slice quota from fresh thermal state and allowed workloads."""

    def __init__(
        self,
        proc_dir: Path = PROC_DIR,
        thermal_state_path: Path = THERMAL_STATE_PATH,
        telemetry_path: Path = TELEMETRY_PATH,
        log_path: Path = LOG_PATH,
        command_runner=None,
        clock=None,
    ):
        self.proc_dir = Path(proc_dir)
        self.thermal_state_path = Path(thermal_state_path)
        self.telemetry_path = Path(telemetry_path)
        self.log_path = Path(log_path)
        self.command_runner = command_runner or self._run_systemctl
        self.clock = clock or time.time
        self.current_quota = FULL_CPU_QUOTA
        self.last_adjustment_at = float("-inf")
        self.telemetry_missing_since: float | None = None

    @staticmethod
    def _run_systemctl(command: list[str]) -> None:
        subprocess.run(command, check=True, capture_output=True, text=True)

    def _raices_candidatas(
        self, processes: dict[int, Proceso], rows: list[dict]
    ) -> list[dict]:
        grouped = {}
        for row in rows:
            process = processes.get(row["pid"])
            if (
                process is None
                or _es_protegido(process, os.getpid())
                or _bloqueado_por_ancestro(process, processes)
            ):
                continue
            root = _raiz_permitida(process, processes, self.proc_dir)
            if root is None:
                continue
            root_pid, kind, root_start = root
            item = grouped.setdefault(root_pid, {
                "root_pid": root_pid,
                "root_start_time": root_start,
                "kind": kind,
                "command": processes[root_pid].comm,
                "cpu_pct": 0.0,
                "top_pids": [],
            })
            item["cpu_pct"] += float(row["cpu_pct"])
            item["top_pids"].append(row["pid"])
        return sorted(grouped.values(), key=lambda item: (-item["cpu_pct"], item["root_pid"]))

    def _log_quota(self, action: str, quota: int, temp: float | None, candidates: list[dict]) -> None:
        try:
            self.log_path.parent.mkdir(parents=True, exist_ok=True)
            record = {
                "ts": datetime.now(timezone.utc).isoformat(),
                "action": action,
                "slice": CPU_SLICE,
                "cpu_quota_percent": quota,
                "temp_c": temp,
                "candidate_roots": [candidate["root_pid"] for candidate in candidates],
            }
            with self.log_path.open("a", encoding="utf-8") as handle:
                handle.write(json.dumps(record, ensure_ascii=False) + "\n")
        except OSError as error:
            print(f"thermal_governor: could not write quota log: {error}", file=sys.stderr)

    def _set_quota(
        self,
        quota: int,
        action: str,
        temp: float | None,
        candidates: list[dict],
        *,
        force: bool = False,
    ) -> bool:
        if not force and quota == self.current_quota:
            return True
        command = [
            "systemctl", "--user", "set-property", "--runtime", CPU_SLICE,
            f"CPUQuota={quota}%",
        ]
        try:
            self.command_runner(command)
        except (OSError, subprocess.CalledProcessError) as error:
            print(f"thermal_governor: could not set {CPU_SLICE} CPUQuota: {error}", file=sys.stderr)
            return False
        self.current_quota = quota
        self.last_adjustment_at = self.clock()
        self._log_quota(action, quota, temp, candidates)
        return True

    def _next_quota(
        self,
        thermal: dict | None,
        candidates: list[dict],
        missing_since: float | None,
        now: float,
    ) -> tuple[int | None, str]:
        if thermal is None:
            if (
                missing_since is not None
                and now - missing_since > MISSING_TELEMETRY_LIMIT_SECONDS
                and self.current_quota != FULL_CPU_QUOTA
            ):
                return FULL_CPU_QUOTA, "telemetry_missing_restore"
            return None, "telemetry_missing"
        if now - self.last_adjustment_at < QUOTA_STEP_INTERVAL_SECONDS:
            return None, "step_interval"
        hot = (
            thermal["estado"] in {"sostenida", "sobre_100"}
            and bool(thermal["zonas_en_sostenida"])
        )
        if hot and self.current_quota > CPU_QUOTA_STEPS[-1]:
            index = CPU_QUOTA_STEPS.index(self.current_quota)
            return CPU_QUOTA_STEPS[index + 1], "thermal_step_down"
        if thermal["estado"] == "normal" and self.current_quota < FULL_CPU_QUOTA:
            index = CPU_QUOTA_STEPS.index(self.current_quota)
            return CPU_QUOTA_STEPS[index - 1], "thermal_step_up"
        return None, "hold"

    def tick(self, *, dry_run: bool = False) -> dict:
        now = self.clock()
        thermal = _leer_estado_termico(self.thermal_state_path, now)
        processes = _leer_procesos(self.proc_dir)
        rows = _leer_cpu_top(self.telemetry_path, now) or []
        candidates = self._raices_candidatas(processes, rows)
        missing_since = self.telemetry_missing_since
        if thermal is None and missing_since is None:
            last_update = _ultima_actualizacion_termica(self.thermal_state_path)
            missing_since = last_update if last_update is not None and last_update <= now else now
        target, reason = self._next_quota(thermal, candidates, missing_since, now)
        if dry_run:
            return {
                "mode": "dry-run",
                "thermal_state": thermal["estado"] if thermal else "unavailable",
                "temp_c": thermal["temp_c"] if thermal else None,
                "slice": CPU_SLICE,
                "would_set_cpu_quota_percent": target,
                "reason": reason,
                "candidates": candidates,
            }
        if thermal is None:
            if self.telemetry_missing_since is None:
                self.telemetry_missing_since = missing_since
            if target == FULL_CPU_QUOTA:
                self._set_quota(target, reason, None, candidates)
            return {
                "thermal_state": "unavailable",
                "missing_for_seconds": max(0, now - self.telemetry_missing_since),
                "cpu_quota_percent": self.current_quota,
            }
        self.telemetry_missing_since = None
        if target is not None:
            self._set_quota(target, reason, thermal["temp_c"], candidates)
        return {
            "thermal_state": thermal["estado"],
            "cpu_quota_percent": self.current_quota,
            "candidates": len(candidates),
        }

    def restore_full(self, action: str = "recovery") -> bool:
        return self._set_quota(FULL_CPU_QUOTA, action, None, [], force=True)

    def shutdown(self) -> bool:
        return self.restore_full("shutdown")


def main() -> int:
    parser = argparse.ArgumentParser(description="Thermal quota governor for worker workloads")
    parser.add_argument("--dry-run", action="store_true", help="show decisions without changing system properties")
    parser.add_argument("--recover", action="store_true", help="restore the full worker slice quota")
    args = parser.parse_args()
    governor = ReguladorTermico()
    if args.dry_run:
        if args.recover:
            print(json.dumps({
                "mode": "dry-run",
                "slice": CPU_SLICE,
                "would_set_cpu_quota_percent": FULL_CPU_QUOTA,
                "reason": "recovery",
            }, sort_keys=True))
            return 0
        print(json.dumps(governor.tick(dry_run=True), ensure_ascii=False, sort_keys=True))
        return 0
    if args.recover:
        return 0 if governor.restore_full("recovery") else 1

    stopping = False

    def stop(_signum, _frame):
        nonlocal stopping
        stopping = True

    signal.signal(signal.SIGTERM, stop)
    signal.signal(signal.SIGINT, stop)
    governor.restore_full("startup")
    try:
        while not stopping:
            governor.tick()
            time.sleep(INTERVALO_S)
    except BaseException:
        governor.shutdown()
        raise
    finally:
        if stopping:
            governor.shutdown()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
