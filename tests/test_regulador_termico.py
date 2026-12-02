"""Comportamiento del regulador contra telemetría y /proc simulados."""

from __future__ import annotations

from datetime import datetime, timezone
import json
from pathlib import Path
import signal
import pytest

from tools import regulador_termico as regulador


def _escribir_proceso(
    proc_dir: Path,
    pid: int,
    ppid: int,
    comm: str,
    argv: list[str],
    *,
    inicio: int,
    ticks: int = 0,
    tty: int = 0,
    pgrp: int = 0,
    tpgid: int = 0,
    estado: str = "S",
) -> None:
    directory = proc_dir / str(pid)
    directory.mkdir(exist_ok=True)
    fields = [estado, str(ppid), str(pgrp), "0", str(tty), str(tpgid)] + ["0"] * 5
    fields.extend([str(ticks), "0"])
    fields.extend(["0"] * 6)
    fields.extend([str(inicio)])
    (directory / "stat").write_text(
        f"{pid} ({comm}) " + " ".join(fields), encoding="utf-8"
    )
    (directory / "cmdline").write_bytes("\0".join(argv).encode())
    exe = directory / "exe"
    if exe.exists() or exe.is_symlink():
        exe.unlink()
    exe.symlink_to(argv[0] if argv else f"/usr/bin/{comm}")


def _cambiar_estado(proc_dir: Path, pid: int, state: str) -> None:
    path = proc_dir / str(pid) / "stat"
    raw = path.read_text(encoding="utf-8")
    close = raw.rfind(")")
    fields = raw[close + 2 :].split()
    fields[0] = state
    path.write_text(raw[: close + 2] + " ".join(fields), encoding="utf-8")


def _cambiar_parent(proc_dir: Path, pid: int, ppid: int) -> None:
    path = proc_dir / str(pid) / "stat"
    raw = path.read_text(encoding="utf-8")
    close = raw.rfind(")")
    fields = raw[close + 2 :].split()
    fields[1] = str(ppid)
    path.write_text(raw[: close + 2] + " ".join(fields), encoding="utf-8")


def _cambiar_inicio(proc_dir: Path, pid: int, inicio: int) -> None:
    path = proc_dir / str(pid) / "stat"
    raw = path.read_text(encoding="utf-8")
    close = raw.rfind(")")
    fields = raw[close + 2 :].split()
    fields[19] = str(inicio)
    path.write_text(raw[: close + 2] + " ".join(fields), encoding="utf-8")


def _escribir_estado(path: Path, temp_c: float, estado: str, now: float) -> None:
    actualizado = datetime.fromtimestamp(now, timezone.utc).isoformat()
    path.write_text(
        json.dumps({
            "esquema": "bb-estado-termico/2",
            "estado": estado,
            "temp_c": temp_c,
            "actualizado": actualizado,
            "zonas_en_sostenida": ["thermal_zone0"] if temp_c > 88 else [],
        }),
        encoding="utf-8",
    )


def _escribir_muestra(path: Path, pids: list[tuple[int, float]], now: float) -> None:
    row = {
        "ts": datetime.fromtimestamp(now, timezone.utc).isoformat(),
        "evento": "muestra",
        "zonas": [{"zona": "thermal_zone0", "temp_c": 90.0}],
        "cpu_processes": [
            {"pid": pid, "comm": "worker", "cpu_pct": cpu}
            for pid, cpu in pids
        ],
    }
    path.write_text(json.dumps(row) + "\n", encoding="utf-8")


def _escenario(tmp_path, pids=None, state="sostenida", temp=90.0, sender=None):
    now = [1_800_000_000.0]
    proc_dir = tmp_path / "proc"
    proc_dir.mkdir()
    thermal_state = tmp_path / "share" / "estado_termico.json"
    thermal_state.parent.mkdir()
    telemetry = tmp_path / "share" / "atom_gpu_telemetry.jsonl"
    state_path = tmp_path / "state" / "thermal-governor.state.json"
    log_path = tmp_path / "state" / "thermal-governor.jsonl"
    _escribir_estado(thermal_state, temp, state, now[0])
    _escribir_muestra(telemetry, pids or [(13, 90.0)], now[0])

    _escribir_proceso(
        proc_dir, 1, 0, "systemd", ["/usr/lib/systemd/systemd", "--user"], inicio=1
    )
    _escribir_proceso(
        proc_dir, 10, 1, "orca-agents", ["/opt/Orca/orca-ide", "daemon-entry"], inicio=10
    )
    _escribir_proceso(
        proc_dir, 11, 10, "orca-provider-exec",
        ["/opt/Orca/resources/bin/orca-provider-exec", "session", "stdin-end"],
        inicio=11,
    )
    _escribir_proceso(
        proc_dir, 12, 11, "codex", ["/home/user/.local/bin/codex"], inicio=12
    )
    _escribir_proceso(
        proc_dir, 13, 12, "cargo", ["/usr/bin/cargo", "build"], inicio=13, ticks=500
    )
    calls = []

    def send(pid, sig):
        calls.append((pid, sig))
        if sender:
            sender(pid, sig, proc_dir)
        _cambiar_estado(proc_dir, pid, "T" if sig == signal.SIGSTOP else "S")

    governor = regulador.ReguladorTermico(
        proc_dir=proc_dir,
        thermal_state_path=thermal_state,
        telemetry_path=telemetry,
        state_path=state_path,
        log_path=log_path,
        signal_sender=send,
        clock=lambda: now[0],
    )
    return governor, proc_dir, thermal_state, telemetry, state_path, calls, now


def test_pauses_agent_work_beneath_orca_agents_without_stopping_managers(tmp_path):
    governor, _, _, _, _, calls, _ = _escenario(tmp_path)

    governor.tick()

    assert {pid for pid, sig in calls if sig == signal.SIGSTOP} == {12, 13}
    assert not {1, 10, 11} & {pid for pid, _ in calls}
    state = json.loads(governor.state_path.read_text(encoding="utf-8"))
    assert state["pausados"][0]["procesos"]["13"]["start_time"] == 13


def test_dry_run_reports_allowed_tree_without_signalling_or_persisting(tmp_path):
    governor, _, _, _, state_path, calls, _ = _escenario(tmp_path)

    result = governor.tick(dry_run=True)

    assert result["modo"] == "dry-run"
    assert result["pausaria"]["root_pid"] == 12
    assert calls == []
    assert not state_path.exists()


def test_denies_protected_processes_and_their_descendants(tmp_path):
    governor, proc_dir, _, telemetry, _, calls, now = _escenario(
        tmp_path,
        pids=[(13, 100.0), (14, 99.0), (21, 80.0), (22, 98.0)],
    )
    _escribir_proceso(proc_dir, 14, 12, "sshd", ["/usr/sbin/sshd", "-D"], inicio=14)
    _escribir_proceso(proc_dir, 15, 14, "python3", ["/usr/bin/python3", "job.py"], inicio=15)
    _escribir_proceso(proc_dir, 20, 1, "python3", [
        "/usr/bin/python3", "/home/user/projects/delfos/tools/heavy_job.py"
    ], inicio=20)
    _escribir_proceso(proc_dir, 21, 20, "cargo", ["/usr/bin/cargo", "build"], inicio=21)
    _escribir_proceso(proc_dir, 22, 20, "docker", ["/usr/bin/docker", "run", "image"], inicio=22)
    _escribir_proceso(proc_dir, 23, 22, "vllm", ["/usr/bin/vllm", "--task", "embed"], inicio=23)
    _escribir_muestra(telemetry, [(13, 100.0), (14, 99.0), (15, 97.0), (21, 80.0), (22, 98.0), (23, 95.0)], now[0])

    governor.tick()

    stopped = {pid for pid, sig in calls if sig == signal.SIGSTOP}
    assert 13 in stopped
    assert not stopped & {1, 10, 11, 14, 15, 22, 23}


def test_docker_and_embedding_services_are_excluded_inside_heavy_job(tmp_path):
    governor, proc_dir, _, telemetry, _, calls, now = _escenario(
        tmp_path, pids=[(21, 300.0), (22, 500.0), (23, 490.0), (24, 480.0), (25, 470.0)]
    )
    _escribir_proceso(proc_dir, 20, 1, "python3", [
        "/usr/bin/python3", "/home/user/projects/delfos/tools/heavy_job.py"
    ], inicio=20)
    _escribir_proceso(proc_dir, 21, 20, "cargo", ["/usr/bin/cargo", "build"], inicio=21)
    _escribir_proceso(proc_dir, 22, 20, "docker", ["/usr/bin/docker", "run", "image"], inicio=22)
    _escribir_proceso(proc_dir, 23, 22, "vllm", ["/usr/bin/vllm", "--task", "embed"], inicio=23)
    _escribir_proceso(proc_dir, 24, 20, "python3", [
        "/usr/bin/python3", "/opt/miniforge3/bin/retrieval_server.py", "--port", "18091"
    ], inicio=24)
    _escribir_proceso(proc_dir, 25, 24, "python3", ["/usr/bin/python3", "worker.py"], inicio=25)
    _escribir_muestra(telemetry, [(21, 300.0), (22, 500.0), (23, 490.0), (24, 480.0), (25, 470.0)], now[0])

    governor.tick()

    stopped = {pid for pid, sig in calls if sig == signal.SIGSTOP}
    assert {20, 21} <= stopped
    assert not stopped & {22, 23, 24, 25}


def test_heavy_job_must_be_the_running_script_not_an_argument(tmp_path):
    governor, proc_dir, _, telemetry, _, calls, now = _escenario(
        tmp_path, pids=[(31, 100.0)]
    )
    _escribir_proceso(
        proc_dir, 30, 1, "grep", ["/usr/bin/grep", "tools/heavy_job.py"], inicio=30
    )
    _escribir_proceso(proc_dir, 31, 30, "sed", ["/usr/bin/sed", "-n", "1p"], inicio=31)
    _escribir_muestra(telemetry, [(31, 100.0)], now[0])

    governor.tick()

    assert calls == []


def test_agent_cli_without_orca_ancestry_is_not_eligible(tmp_path):
    governor, proc_dir, _, telemetry, _, calls, now = _escenario(
        tmp_path, pids=[(51, 300.0)]
    )
    _escribir_proceso(proc_dir, 40, 1, "bash", ["/usr/bin/bash"], inicio=40)
    _escribir_proceso(
        proc_dir, 51, 40, "claude", ["/home/user/.local/bin/claude"], inicio=51
    )
    _escribir_muestra(telemetry, [(51, 300.0)], now[0])

    governor.tick()

    assert calls == []


def test_interactive_shell_is_never_paused_inside_an_agent_tree(tmp_path):
    governor, proc_dir, _, telemetry, _, calls, now = _escenario(
        tmp_path, pids=[(13, 90.0), (14, 200.0)]
    )
    _escribir_proceso(proc_dir, 20, 1, "python3", [
        "/usr/bin/python3", "/home/user/projects/blackbox/tools/heavy_job.py"
    ], inicio=20)
    _escribir_proceso(
        proc_dir, 13, 20, "bash", ["/usr/bin/bash"], inicio=13,
        ticks=500, tty=42, pgrp=300, tpgid=301,
    )
    _escribir_proceso(
        proc_dir, 14, 13, "cargo", ["/usr/bin/cargo", "build"], inicio=14,
        tty=42, pgrp=302, tpgid=301,
    )
    _escribir_muestra(telemetry, [(13, 90.0), (14, 200.0)], now[0])

    governor.tick()

    stopped = {pid for pid, sig in calls if sig == signal.SIGSTOP}
    assert 13 not in stopped
    assert 14 in stopped


def test_foreground_terminal_process_group_is_not_paused(tmp_path):
    governor, proc_dir, _, telemetry, _, calls, now = _escenario(
        tmp_path, pids=[(14, 200.0)]
    )
    _escribir_proceso(
        proc_dir, 12, 11, "bash", ["/usr/bin/bash"], inicio=12,
        tty=42, pgrp=300, tpgid=301,
    )
    _escribir_proceso(
        proc_dir, 13, 12, "claude", ["/home/user/.local/bin/claude"], inicio=13,
        tty=42, pgrp=301, tpgid=301,
    )
    _escribir_proceso(
        proc_dir, 14, 13, "cat", ["/usr/bin/cat"], inicio=14,
        tty=42, pgrp=301, tpgid=301,
    )
    _escribir_muestra(telemetry, [(14, 200.0)], now[0])

    governor.tick()

    assert calls == []


@pytest.mark.parametrize("flags", [("-X", "utf8"), ("-W", "ignore"), ("-u",)])
def test_retrieval_server_is_protected_when_python_flags_precede_script(tmp_path, flags):
    governor, proc_dir, _, telemetry, _, calls, now = _escenario(
        tmp_path, pids=[(25, 250.0)]
    )
    _escribir_proceso(proc_dir, 20, 1, "python3", [
        "/usr/bin/python3", "/home/user/projects/blackbox/tools/heavy_job.py"
    ], inicio=20)
    _escribir_proceso(proc_dir, 24, 20, "python3", [
        "/usr/bin/python3", *flags, "/opt/miniforge3/bin/retrieval_server.py", "--port", "18091"
    ], inicio=24)
    _escribir_proceso(
        proc_dir, 25, 24, "python3", ["/usr/bin/python3", "worker.py"], inicio=25
    )
    _escribir_muestra(telemetry, [(25, 250.0)], now[0])

    governor.tick()

    assert calls == []


def test_rechecks_pid_start_time_immediately_before_signal(tmp_path, monkeypatch):
    governor, proc_dir, _, _, _, calls, _ = _escenario(tmp_path)
    original = regulador._leer_proceso
    reads_of_target = [0]

    def reuse_target_before_signal(root, pid):
        if pid == 13:
            reads_of_target[0] += 1
            if reads_of_target[0] == 4:
                _cambiar_inicio(proc_dir, 13, 99)
        return original(root, pid)

    monkeypatch.setattr(regulador, "_leer_proceso", reuse_target_before_signal)

    governor.tick()

    stopped = {pid for pid, sig in calls if sig == signal.SIGSTOP}
    assert 13 not in stopped
    assert 12 in stopped


def test_refreshes_ancestry_before_each_signal(tmp_path, monkeypatch):
    governor, proc_dir, _, _, _, calls, _ = _escenario(tmp_path)
    original = regulador._leer_procesos
    snapshots = [0]

    def add_denied_parent_after_snapshot(proc_root):
        snapshots[0] += 1
        result = original(proc_root)
        if snapshots[0] == 2:
            _escribir_proceso(
                proc_dir, 14, 12, "sshd", ["/usr/sbin/sshd", "-D"], inicio=14
            )
            _cambiar_parent(proc_dir, 13, 14)
        return result

    monkeypatch.setattr(regulador, "_leer_procesos", add_denied_parent_after_snapshot)

    governor.tick()

    stopped = {pid for pid, sig in calls if sig == signal.SIGSTOP}
    assert 12 in stopped
    assert not stopped & {13, 14}


def test_waits_for_blackbox_hysteresis_state_to_return_to_normal(tmp_path):
    governor, _, thermal_state, _, _, calls, now = _escenario(tmp_path)
    governor.tick()
    assert {pid for pid, sig in calls if sig == signal.SIGSTOP} == {12, 13}

    _escribir_estado(thermal_state, 80.0, "sostenida", now[0])
    now[0] += 30
    governor.tick()
    assert not any(sig == signal.SIGCONT for _, sig in calls)

    _escribir_estado(thermal_state, 79.9, "normal", now[0])
    now[0] += 30
    governor.tick()
    assert {pid for pid, sig in calls if sig == signal.SIGCONT} == {12, 13}


def test_recovers_persisted_processes_and_ignores_reused_pid(tmp_path):
    governor, proc_dir, _, _, state_path, calls, _ = _escenario(tmp_path)
    governor.tick()
    assert state_path.exists()

    _cambiar_inicio(proc_dir, 13, 99)
    _escribir_proceso(proc_dir, 14, 1, "sshd", ["/usr/sbin/sshd", "-D"], inicio=14)
    _cambiar_parent(proc_dir, 12, 14)
    _cambiar_parent(proc_dir, 13, 14)
    recovered = regulador.ReguladorTermico(
        proc_dir=proc_dir,
        thermal_state_path=governor.thermal_state_path,
        telemetry_path=governor.telemetry_path,
        state_path=state_path,
        log_path=governor.log_path,
        signal_sender=governor.signal_sender,
        clock=governor.clock,
    )
    recovered.recover()

    resumed = {pid for pid, sig in calls if sig == signal.SIGCONT}
    assert resumed == {12}
    assert json.loads(state_path.read_text(encoding="utf-8"))["pausados"] == []


def test_rolls_back_a_partial_pause_after_permission_error(tmp_path):
    def deny_root(pid, sig, _proc_dir):
        if pid == 12 and sig == signal.SIGSTOP:
            raise PermissionError("protected child")

    governor, _, _, _, state_path, calls, _ = _escenario(tmp_path, sender=deny_root)

    governor.tick()

    assert (13, signal.SIGSTOP) in calls
    assert (13, signal.SIGCONT) in calls
    assert json.loads(state_path.read_text(encoding="utf-8"))["pausados"] == []


def test_shutdown_continues_recovery_when_log_write_fails(tmp_path, monkeypatch):
    governor, _, _, _, _, calls, _ = _escenario(tmp_path)
    governor.tick()

    def fail_log(*_args, **_kwargs):
        raise OSError("read-only log")

    monkeypatch.setattr(governor, "_registrar", fail_log)
    governor.shutdown()

    assert {pid for pid, sig in calls if sig == signal.SIGCONT} == {12, 13}
    assert governor.paused == []


def test_sends_sigcont_for_pending_sigstop_even_when_process_is_not_stopped(tmp_path):
    governor, proc_dir, _, _, _, calls, _ = _escenario(tmp_path)
    governor.tick()
    _cambiar_estado(proc_dir, 13, "D")

    governor.shutdown()

    assert (13, signal.SIGCONT) in calls
    assert governor.paused == []


def test_resumes_younger_tree_when_oldest_waits_for_hard_cap(tmp_path):
    governor, proc_dir, thermal_state, telemetry, _, calls, now = _escenario(
        tmp_path, pids=[(21, 300.0), (31, 200.0)]
    )
    _escribir_proceso(proc_dir, 20, 1, "python3", [
        "/usr/bin/python3", "/home/user/projects/delfos/tools/heavy_job.py"
    ], inicio=20)
    _escribir_proceso(proc_dir, 21, 20, "cargo", ["/usr/bin/cargo", "build"], inicio=21)
    _escribir_proceso(proc_dir, 30, 1, "python3", [
        "/usr/bin/python3", "/home/user/projects/delfos/tools/heavy_job.py"
    ], inicio=30)
    _escribir_proceso(proc_dir, 31, 30, "cargo", ["/usr/bin/cargo", "build"], inicio=31)
    _escribir_muestra(telemetry, [(21, 300.0), (31, 200.0)], now[0])
    governor.tick()
    now[0] += 5
    _escribir_muestra(telemetry, [(21, 300.0), (31, 200.0)], now[0])
    governor.tick()
    assert len(governor.paused) == 2
    oldest = min(governor.paused, key=lambda tree: tree["paused_at"])
    youngest = max(governor.paused, key=lambda tree: tree["paused_at"])
    youngest_pids = {int(pid) for pid in youngest["procesos"]}
    oldest["paused_at"] = now[0] - regulador.TOPE_PAUSA_S - 1
    youngest["paused_at"] = now[0] - 1
    _escribir_estado(thermal_state, 78.0, "normal", now[0])
    now[0] += 30

    governor.tick()

    assert youngest not in governor.paused
    assert oldest in governor.paused
    assert {pid for pid, sig in calls if sig == signal.SIGCONT} == youngest_pids


@pytest.mark.parametrize("loss", ["missing", "stale"])
def test_missing_or_stale_thermal_state_recovers_after_two_minutes_and_blocks_pausing(tmp_path, loss):
    governor, _, thermal_state, telemetry, _, calls, now = _escenario(tmp_path)
    governor.tick()
    if loss == "missing":
        thermal_state.unlink()
    else:
        _escribir_estado(thermal_state, 90.0, "sostenida", now[0] - regulador.MISSING_TELEMETRY_LIMIT_SECONDS - 1)

    governor.tick()
    assert not any(sig == signal.SIGCONT for _, sig in calls)
    now[0] += regulador.MISSING_TELEMETRY_LIMIT_SECONDS - 1
    _escribir_muestra(telemetry, [(13, 90.0)], now[0])
    governor.tick()
    assert not any(sig == signal.SIGCONT for _, sig in calls)

    now[0] += 2
    _escribir_muestra(telemetry, [(13, 90.0)], now[0])
    result = governor.tick()
    assert {pid for pid, sig in calls if sig == signal.SIGCONT} == {12, 13}
    assert governor.paused == []

    stops_before = sum(sig == signal.SIGSTOP for _, sig in calls)
    now[0] += 5
    _escribir_muestra(telemetry, [(13, 90.0)], now[0])
    governor.tick()
    assert sum(sig == signal.SIGSTOP for _, sig in calls) == stops_before

    _escribir_estado(thermal_state, 90.0, "sostenida", now[0])
    now[0] += 5
    _escribir_estado(thermal_state, 90.0, "sostenida", now[0])
    _escribir_muestra(telemetry, [(13, 90.0)], now[0])
    governor.tick()

    assert sum(sig == signal.SIGSTOP for _, sig in calls) > stops_before
    assert result["estado"] == "sin_telemetria_fresca"
