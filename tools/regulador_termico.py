#!/usr/bin/env python3
"""Regula árboles de agentes según la telemetría térmica de Blackbox."""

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
import time

DATA_DIR = Path(os.environ.get("BLACKBOX_DATA", Path.home() / ".local/share/blackbox"))
THERMAL_STATE_PATH = DATA_DIR / "estado_termico.json"
TELEMETRY_PATH = DATA_DIR / "atom_gpu_telemetry.jsonl"
STATE_PATH = Path.home() / ".local/state/blackbox/thermal-governor.state.json"
LOG_PATH = Path.home() / ".local/state/blackbox/thermal-governor.jsonl"
PROC_DIR = Path("/proc")
INTERVALO_S = 5.0
LATIDO_TERMICO_S = 60.0
LATIDO_CPU_S = 30.0
ESPERA_REANUDAR_S = 30.0
TOPE_PAUSA_S = 2 * 60 * 60
TOPE_REANUDAR_C = 75.0
MISSING_TELEMETRY_LIMIT_SECONDS = 2 * 60
ANCHO_COLA_BYTES = 256 * 1024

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
NOMBRES_TRANSPARENTES = {"orca-provider-exec", "orca-sidecar"}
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
    estado: str
    comm: str
    argv: tuple[str, ...]
    exe: str
    inicio: int
    ticks: int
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
            estado=campos[0],
            comm=stat[inicio_comm + 1:fin_comm],
            argv=argv,
            exe=exe,
            inicio=int(campos[19]),
            ticks=int(campos[11]) + int(campos[12]),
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


def _raiz_vigente(
    pid: int,
    kind: str,
    inicio: int,
    procesos: dict[int, Proceso],
    proc_dir: Path,
) -> bool:
    root = procesos.get(pid)
    if root is None or root.inicio != inicio or _es_protegido(root, os.getpid()):
        return False
    if kind == "heavy_job":
        return _es_heavy_job(root) and not _bloqueado_por_ancestro(root, procesos)
    if kind == "orca-agent-pty":
        return _es_raiz_pty(root, procesos, proc_dir)
    return kind == "orca-agent-session" and _es_cli_agente(root, procesos)


def _arbol_seguro(
    root_pid: int,
    procesos: dict[int, Proceso],
    proc_dir: Path,
    self_pid: int,
    pid_reusados: set[int] | None = None,
) -> dict[int, Proceso]:
    children: dict[int, list[int]] = {}
    for proceso in procesos.values():
        children.setdefault(proceso.ppid, []).append(proceso.pid)
    result = {}
    pending = [root_pid]
    pid_reusados = pid_reusados or set()
    vistos = set()
    while pending:
        pid = pending.pop()
        if pid in pid_reusados or pid in vistos:
            continue
        vistos.add(pid)
        proceso = procesos.get(pid)
        if proceso is None:
            continue
        if _es_protegido(proceso, self_pid):
            if _nombre(proceso.exe) in NOMBRES_TRANSPARENTES or proceso.comm.lower() in NOMBRES_TRANSPARENTES:
                pending.extend(children.get(pid, []))
            continue
        if _is_terminal_protected(proceso):
            pending.extend(children.get(pid, []))
            continue
        if pid != root_pid and _bloqueado_por_ancestro(proceso, procesos):
            continue
        result[pid] = proceso
        pending.extend(children.get(pid, []))
    return result


def _profundidad(pid: int, root_pid: int, procesos: dict[int, Proceso]) -> int:
    depth = 0
    current = procesos.get(pid)
    vistos = set()
    while current and current.pid != root_pid and current.ppid not in vistos:
        vistos.add(current.ppid)
        current = procesos.get(current.ppid)
        depth += 1
    return depth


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
    """Pausa sólo trabajos cuyo árbol conserva una raíz de agente permitida."""

    def __init__(
        self,
        proc_dir: Path = PROC_DIR,
        thermal_state_path: Path = THERMAL_STATE_PATH,
        telemetry_path: Path = TELEMETRY_PATH,
        state_path: Path = STATE_PATH,
        log_path: Path = LOG_PATH,
        signal_sender=None,
        clock=None,
    ):
        self.proc_dir = Path(proc_dir)
        self.thermal_state_path = Path(thermal_state_path)
        self.telemetry_path = Path(telemetry_path)
        self.state_path = Path(state_path)
        self.log_path = Path(log_path)
        self.signal_sender = signal_sender or os.kill
        self.clock = clock or time.time
        self.paused: list[dict] = []
        self.last_resume_at = float("-inf")
        self.telemetry_missing_since: float | None = None
        self._cargar_estado()

    def _cargar_estado(self) -> None:
        try:
            data = json.loads(self.state_path.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            return
        if not isinstance(data, dict) or data.get("version") != 1 or data.get("boot_id") != self._boot_id():
            return
        paused = data.get("pausados", [])
        if isinstance(paused, list):
            self.paused = [
                row for row in paused
                if isinstance(row, dict)
                and isinstance(row.get("procesos"), dict)
                and isinstance(row.get("root_pid"), int)
                and isinstance(row.get("root_start_time"), int)
            ]
        try:
            value = data.get("ultimo_resume_at")
            self.last_resume_at = float("-inf") if value is None else float(value)
        except (TypeError, ValueError):
            self.last_resume_at = float("-inf")
        try:
            value = data.get("thermal_telemetry_missing_since")
            self.telemetry_missing_since = None if value is None else float(value)
            if self.telemetry_missing_since is not None and not math.isfinite(self.telemetry_missing_since):
                self.telemetry_missing_since = None
        except (TypeError, ValueError):
            self.telemetry_missing_since = None

    def _boot_id(self) -> str | None:
        try:
            return (self.proc_dir / "sys/kernel/random/boot_id").read_text(encoding="ascii").strip()
        except OSError:
            return None

    def _guardar_estado(self) -> None:
        self.state_path.parent.mkdir(parents=True, exist_ok=True)
        data = {
            "version": 1,
            "boot_id": self._boot_id(),
            "ultimo_resume_at": self.last_resume_at if math.isfinite(self.last_resume_at) else None,
            "thermal_telemetry_missing_since": self.telemetry_missing_since,
            "pausados": self.paused,
        }
        temporary = self.state_path.with_suffix(self.state_path.suffix + ".tmp")
        with temporary.open("w", encoding="utf-8") as handle:
            json.dump(data, handle, ensure_ascii=False, sort_keys=True)
            handle.flush()
            os.fsync(handle.fileno())
        temporary.chmod(0o600)
        temporary.replace(self.state_path)

    def _registrar(self, action: str, tree: dict, temp: float | None) -> None:
        self.log_path.parent.mkdir(parents=True, exist_ok=True)
        record = {
            "ts": datetime.now(timezone.utc).isoformat(),
            "accion": action,
            "pid": tree["root_pid"],
            "comando": tree.get("command", ""),
            "temp_c": temp,
            "pids": sorted(int(pid) for pid in tree.get("procesos", {})),
        }
        with self.log_path.open("a", encoding="utf-8") as handle:
            handle.write(json.dumps(record, ensure_ascii=False) + "\n")

    def _raices_candidatas(
        self, procesos: dict[int, Proceso], rows: list[dict]
    ) -> list[dict]:
        agrupadas = {}
        for row in rows:
            proceso = procesos.get(row["pid"])
            if proceso is None or _es_protegido(proceso, os.getpid()) or _bloqueado_por_ancestro(proceso, procesos):
                continue
            root = _raiz_permitida(proceso, procesos, self.proc_dir)
            if root is None:
                continue
            root_pid, kind, root_start = root
            tree = next((item for item in self.paused if str(root_pid) in item.get("procesos", {})), None)
            if tree is not None:
                continue
            item = agrupadas.setdefault(root_pid, {
                "root_pid": root_pid,
                "root_start_time": root_start,
                "kind": kind,
                "command": procesos[root_pid].comm,
                "cpu_pct": 0.0,
                "top_pids": [],
            })
            item["cpu_pct"] += float(row["cpu_pct"])
            item["top_pids"].append(row["pid"])
        return sorted(agrupadas.values(), key=lambda item: (-item["cpu_pct"], item["root_pid"]))

    def _nueva_arbol(self, candidate: dict, members: dict[int, Proceso]) -> dict:
        return {
            "root_pid": candidate["root_pid"],
            "root_start_time": candidate["root_start_time"],
            "kind": candidate["kind"],
            "command": candidate["command"],
            "cpu_pct": candidate["cpu_pct"],
            "paused_at": self.clock(),
            "pid_reusados": [],
            "procesos": {
                str(pid): {
                    "start_time": process.inicio,
                    "command": process.comm,
                    "depth": _profundidad(pid, candidate["root_pid"], members),
                    "estado": "pendiente",
                }
                for pid, process in members.items()
            },
        }

    def _refrescar_arbol(self, tree: dict) -> tuple[dict[int, Proceso], dict[int, Proceso]]:
        processes = _leer_procesos(self.proc_dir)
        if not _raiz_vigente(
            tree["root_pid"], tree["kind"], tree["root_start_time"], processes, self.proc_dir
        ):
            return processes, {}
        members = _arbol_seguro(
            tree["root_pid"], processes, self.proc_dir, os.getpid(),
            set(tree.get("pid_reusados", [])),
        )
        return processes, members

    def _enviar_pausa(self, tree: dict, temp: float) -> bool:
        try:
            self.paused.append(tree)
            self._guardar_estado()
        except OSError:
            self.paused = [item for item in self.paused if item is not tree]
            return False

        try:
            while True:
                processes, members = self._refrescar_arbol(tree)
                if not members:
                    raise ProcessLookupError("workload root disappeared or lost its allow-listed ancestry")
                for pid, process in members.items():
                    key = str(pid)
                    current = tree["procesos"].get(key)
                    if current is None:
                        tree["procesos"][key] = {
                            "start_time": process.inicio,
                            "command": process.comm,
                            "depth": _profundidad(pid, tree["root_pid"], members),
                            "estado": "pendiente",
                        }
                        self._guardar_estado()
                    elif current["start_time"] != process.inicio:
                        del tree["procesos"][key]
                        tree.setdefault("pid_reusados", []).append(pid)
                        self._guardar_estado()

                pending = [
                    int(pid) for pid, record in tree["procesos"].items()
                    if record["estado"] == "pendiente"
                ]
                if not pending:
                    latest, refreshed = self._refrescar_arbol(tree)
                    reused = set(tree.get("pid_reusados", []))
                    new_members = [
                        pid for pid in refreshed
                        if str(pid) not in tree["procesos"] and pid not in reused
                    ]
                    if new_members:
                        continue
                    self._guardar_estado()
                    try:
                        self._registrar("pausa", tree, temp)
                    except OSError as error:
                        print(f"regulador_termico: no se pudo registrar la pausa: {error}", file=sys.stderr)
                    return True

                snapshot = _leer_procesos(self.proc_dir)
                if not _raiz_vigente(
                    tree["root_pid"], tree["kind"], tree["root_start_time"], snapshot, self.proc_dir
                ):
                    raise ProcessLookupError("workload root identity changed before signal")
                current_members = _arbol_seguro(
                    tree["root_pid"], snapshot, self.proc_dir, os.getpid(),
                    set(tree.get("pid_reusados", [])),
                )
                for member_pid, member in current_members.items():
                    key = str(member_pid)
                    saved = tree["procesos"].get(key)
                    if saved is None:
                        tree["procesos"][key] = {
                            "start_time": member.inicio,
                            "command": member.comm,
                            "depth": _profundidad(member_pid, tree["root_pid"], current_members),
                            "estado": "pendiente",
                        }
                        self._guardar_estado()
                    elif saved["start_time"] != member.inicio:
                        del tree["procesos"][key]
                        tree.setdefault("pid_reusados", []).append(member_pid)
                        self._guardar_estado()
                pending = [
                    int(pid) for pid, record in tree["procesos"].items()
                    if record["estado"] == "pendiente"
                ]
                eligible = [pid for pid in pending if pid in current_members]
                if not eligible:
                    for pid in pending:
                        tree["procesos"].pop(str(pid), None)
                    self._guardar_estado()
                    continue
                pid = max(eligible, key=lambda item: _profundidad(item, tree["root_pid"], current_members))
                record = tree["procesos"][str(pid)]
                process = _leer_proceso(self.proc_dir, pid)
                if (
                    process is None
                    or process.inicio != record["start_time"]
                    or pid not in current_members
                    or _es_protegido(process, os.getpid())
                    or _bloqueado_por_ancestro(process, snapshot)
                ):
                    tree["procesos"].pop(str(pid), None)
                    if process is not None and process.inicio != record["start_time"]:
                        tree.setdefault("pid_reusados", []).append(pid)
                    self._guardar_estado()
                    continue
                record["estado"] = "intento"
                self._guardar_estado()
                try:
                    self.signal_sender(pid, signal.SIGSTOP)
                except OSError:
                    record["estado"] = "pendiente"
                    self._guardar_estado()
                    raise
                record["estado"] = "pausado"
                self._guardar_estado()
        except (OSError, ProcessLookupError) as error:
            print(f"regulador_termico: pausa parcial revertida: {error}", file=sys.stderr)
            self._reanudar_arbol(tree, temp, registrar=False)
            return False

    def _reanudar_arbol(self, tree: dict, temp: float | None, *, registrar: bool = True) -> bool:
        completos = True
        for pid_text, record in sorted(
            tree.get("procesos", {}).items(),
            key=lambda item: item[1].get("depth", 0),
        ):
            pid = int(pid_text)
            process = _leer_proceso(self.proc_dir, pid)
            if process is None or process.inicio != record.get("start_time"):
                tree["procesos"].pop(pid_text, None)
                try:
                    self._guardar_estado()
                except OSError:
                    completos = False
                continue
            if record.get("estado") not in {"pausado", "intento"}:
                tree["procesos"].pop(pid_text, None)
                try:
                    self._guardar_estado()
                except OSError:
                    completos = False
                continue
            try:
                self.signal_sender(pid, signal.SIGCONT)
            except ProcessLookupError:
                tree["procesos"].pop(pid_text, None)
            except OSError as error:
                print(f"regulador_termico: no se pudo reanudar PID {pid}: {error}", file=sys.stderr)
                completos = False
                continue
            else:
                tree["procesos"].pop(pid_text, None)
            try:
                self._guardar_estado()
            except OSError as error:
                print(f"regulador_termico: no se pudo guardar recuperación: {error}", file=sys.stderr)
                completos = False

        if not tree.get("procesos"):
            self.paused = [item for item in self.paused if item is not tree]
            try:
                self._guardar_estado()
            except OSError as error:
                print(f"regulador_termico: estado vacío pendiente de guardar: {error}", file=sys.stderr)
        if registrar:
            try:
                self._registrar("reanuda", tree, temp)
            except OSError as error:
                print(f"regulador_termico: no se pudo registrar la reanudación: {error}", file=sys.stderr)
        return completos and not tree.get("procesos")

    def recover(self) -> None:
        self._cargar_estado()
        for tree in sorted(self.paused, key=lambda item: item.get("paused_at", 0)):
            self._reanudar_arbol(tree, None)
        try:
            self._guardar_estado()
        except OSError as error:
            print(f"regulador_termico: estado de recuperación pendiente: {error}", file=sys.stderr)

    def _reanudar_uno(self, thermal: dict) -> None:
        now = self.clock()
        if now - self.last_resume_at < ESPERA_REANUDAR_S:
            return
        temp = thermal["temp_c"]
        eligible = [
            tree for tree in self.paused
            if now - tree.get("paused_at", now) <= TOPE_PAUSA_S or temp < TOPE_REANUDAR_C
        ]
        if not eligible:
            return
        tree = min(eligible, key=lambda item: item.get("paused_at", 0))
        self.last_resume_at = now
        try:
            self._guardar_estado()
        except OSError as error:
            self.last_resume_at = float("-inf")
            print(f"regulador_termico: no se pudo guardar el intervalo de reanudación: {error}", file=sys.stderr)
            return
        if self._reanudar_arbol(tree, temp):
            try:
                self._guardar_estado()
            except OSError as error:
                print(f"regulador_termico: no se pudo guardar el intervalo de reanudación: {error}", file=sys.stderr)

    def tick(self, *, dry_run: bool = False) -> dict:
        now = self.clock()
        thermal = _leer_estado_termico(self.thermal_state_path, now)
        if thermal is None:
            if self.telemetry_missing_since is None:
                self.telemetry_missing_since = now
                try:
                    self._guardar_estado()
                except OSError as error:
                    print(f"thermal_governor: could not save missing telemetry state: {error}", file=sys.stderr)
            elif now - self.telemetry_missing_since > MISSING_TELEMETRY_LIMIT_SECONDS and self.paused:
                self.recover()
        elif self.telemetry_missing_since is not None:
            self.telemetry_missing_since = None
            try:
                self._guardar_estado()
            except OSError as error:
                print(f"thermal_governor: could not save telemetry recovery state: {error}", file=sys.stderr)
        processes = _leer_procesos(self.proc_dir)
        rows = _leer_cpu_top(self.telemetry_path, now) or []
        candidates = self._raices_candidatas(processes, rows)
        hot = (
            thermal is not None
            and thermal["estado"] in {"sostenida", "sobre_100"}
            and bool(thermal["zonas_en_sostenida"])
        )
        if dry_run:
            would_pause = candidates[0] if hot and candidates else None
            return {
                "modo": "dry-run",
                "estado_termico": thermal["estado"] if thermal else "desconocido",
                "temp_c": thermal["temp_c"] if thermal else None,
                "candidatos": candidates,
                "pausaria": would_pause,
            }
        if thermal is None:
            return {
                "estado": "sin_telemetria_fresca",
                "pausados": len(self.paused),
                "missing_for_seconds": None if self.telemetry_missing_since is None else max(0, now - self.telemetry_missing_since),
            }
        if hot:
            if candidates:
                candidate = candidates[0]
                members = _arbol_seguro(candidate["root_pid"], processes, self.proc_dir, os.getpid())
                tree = self._nueva_arbol(candidate, members)
                self._enviar_pausa(tree, thermal["temp_c"])
        elif thermal["estado"] == "normal":
            self._reanudar_uno(thermal)
        return {"estado_termico": thermal["estado"], "pausados": len(self.paused)}

    def shutdown(self) -> None:
        for tree in sorted(self.paused, key=lambda item: item.get("paused_at", 0)):
            self._reanudar_arbol(tree, None)
        try:
            self._guardar_estado()
        except OSError as error:
            print(f"regulador_termico: recuperación seguirá pendiente: {error}", file=sys.stderr)


def main() -> int:
    parser = argparse.ArgumentParser(description="Gobernador térmico de procesos de agentes")
    parser.add_argument("--dry-run", action="store_true", help="muestra los árboles elegibles sin señalarlos")
    parser.add_argument("--recover", action="store_true", help="reanuda las pausas persistidas")
    args = parser.parse_args()
    governor = ReguladorTermico()
    if args.recover:
        governor.recover()
        return 0
    if args.dry_run:
        print(json.dumps(governor.tick(dry_run=True), ensure_ascii=False, sort_keys=True))
        return 0

    stopping = False

    def stop(_signum, _frame):
        nonlocal stopping
        stopping = True

    signal.signal(signal.SIGTERM, stop)
    signal.signal(signal.SIGINT, stop)
    governor.recover()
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
