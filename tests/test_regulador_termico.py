"""Thermal quota governor behavior with fake telemetry and procfs."""

from __future__ import annotations

from datetime import datetime, timezone
import json
from pathlib import Path
import subprocess

import pytest

from tools import regulador_termico as governor_module


def _write_process(
    proc_dir: Path,
    pid: int,
    ppid: int,
    comm: str,
    argv: list[str],
    *,
    start_time: int,
    ticks: int = 0,
    tty: int = 0,
    pgrp: int = 0,
    tpgid: int = 0,
) -> None:
    directory = proc_dir / str(pid)
    directory.mkdir(exist_ok=True)
    fields = ["S", str(ppid), str(pgrp), "0", str(tty), str(tpgid)] + ["0"] * 5
    fields.extend([str(ticks), "0"])
    fields.extend(["0"] * 6)
    fields.append(str(start_time))
    (directory / "stat").write_text(
        f"{pid} ({comm}) " + " ".join(fields), encoding="utf-8"
    )
    (directory / "cmdline").write_bytes("\0".join(argv).encode())
    exe = directory / "exe"
    if exe.exists() or exe.is_symlink():
        exe.unlink()
    exe.symlink_to(argv[0] if argv else f"/usr/bin/{comm}")


def _write_thermal_state(path: Path, now: float, temp: float, state: str) -> None:
    updated = datetime.fromtimestamp(now, timezone.utc).isoformat()
    path.write_text(json.dumps({
        "esquema": "bb-estado-termico/2",
        "estado": state,
        "temp_c": temp,
        "actualizado": updated,
        "zonas_en_sostenida": ["thermal_zone0"] if temp > 88 else [],
    }), encoding="utf-8")


def _write_cpu_sample(path: Path, pids: list[tuple[int, float]], now: float) -> None:
    path.write_text(json.dumps({
        "ts": datetime.fromtimestamp(now, timezone.utc).isoformat(),
        "evento": "muestra",
        "zonas": [{"zona": "thermal_zone0", "temp_c": 90.0}],
        "cpu_processes": [
            {"pid": pid, "comm": "worker", "cpu_pct": cpu}
            for pid, cpu in pids
        ],
    }) + "\n", encoding="utf-8")


def _scenario(tmp_path, pids=None, state="sostenida", temp=90.0, runner=None):
    now = [1_800_000_000.0]
    proc_dir = tmp_path / "proc"
    proc_dir.mkdir()
    thermal_state = tmp_path / "share" / "estado_termico.json"
    thermal_state.parent.mkdir()
    telemetry = tmp_path / "share" / "atom_gpu_telemetry.jsonl"
    log_path = tmp_path / "state" / "thermal-governor.jsonl"
    _write_thermal_state(thermal_state, now[0], temp, state)
    _write_cpu_sample(telemetry, pids or [(13, 90.0)], now[0])

    _write_process(proc_dir, 1, 0, "systemd", ["/usr/lib/systemd/systemd", "--user"], start_time=1)
    _write_process(proc_dir, 10, 1, "orca-agents", ["/opt/Orca/orca-ide", "daemon-entry"], start_time=10)
    _write_process(
        proc_dir, 11, 10, "orca-provider-exec",
        ["/opt/Orca/resources/bin/orca-provider-exec", "session"], start_time=11,
    )
    _write_process(proc_dir, 12, 11, "codex", ["/home/user/.local/bin/codex"], start_time=12)
    _write_process(
        proc_dir, 13, 12, "cargo", ["/usr/bin/cargo", "build"], start_time=13, ticks=500
    )

    calls = []

    def record_command(command):
        calls.append(tuple(command))
        if runner:
            return runner(command)
        return subprocess.CompletedProcess(command, 0)

    governor = governor_module.ReguladorTermico(
        proc_dir=proc_dir,
        thermal_state_path=thermal_state,
        telemetry_path=telemetry,
        log_path=log_path,
        command_runner=record_command,
        clock=lambda: now[0],
    )
    return governor, proc_dir, thermal_state, telemetry, calls, now


def test_throttles_only_the_slice_for_an_allowed_agent_workload(tmp_path):
    governor, _, _, _, calls, _ = _scenario(tmp_path)

    result = governor.tick()

    assert result["cpu_quota_percent"] == 200
    assert calls == [(
        "systemctl", "--user", "set-property", "--runtime",
        "bb-trabajo.slice", "CPUQuota=200%",
    )]


def test_steps_down_and_up_with_blackbox_hysteresis(tmp_path):
    governor, _, thermal_state, telemetry, calls, now = _scenario(tmp_path)

    governor.tick()
    assert governor.current_quota == 200
    now[0] += 29
    _write_thermal_state(thermal_state, now[0], 90.0, "sostenida")
    _write_cpu_sample(telemetry, [(13, 90.0)], now[0])
    governor.tick()
    assert governor.current_quota == 200

    now[0] += 1
    _write_thermal_state(thermal_state, now[0], 90.0, "sostenida")
    _write_cpu_sample(telemetry, [(13, 90.0)], now[0])
    governor.tick()
    assert governor.current_quota == 100

    now[0] += 30
    _write_thermal_state(thermal_state, now[0], 85.0, "sostenida")
    _write_cpu_sample(telemetry, [(13, 90.0)], now[0])
    governor.tick()
    assert governor.current_quota == 100

    now[0] += 5
    _write_thermal_state(thermal_state, now[0], 79.9, "normal")
    _write_cpu_sample(telemetry, [(13, 90.0)], now[0])
    governor.tick()
    assert governor.current_quota == 200

    now[0] += 30
    _write_thermal_state(thermal_state, now[0], 79.9, "normal")
    _write_cpu_sample(telemetry, [(13, 90.0)], now[0])
    governor.tick()

    assert governor.current_quota == 400
    assert [command[-1] for command in calls] == [
        "CPUQuota=200%", "CPUQuota=100%", "CPUQuota=200%", "CPUQuota=400%",
    ]


@pytest.mark.parametrize("loss", ["missing", "stale"])
def test_restores_full_quota_after_two_minutes_without_thermal_telemetry(tmp_path, loss):
    governor, _, thermal_state, telemetry, calls, now = _scenario(tmp_path)
    governor.tick()
    assert governor.current_quota == 200

    if loss == "missing":
        thermal_state.unlink()
        governor.tick()
        now[0] += 119
        _write_cpu_sample(telemetry, [(13, 90.0)], now[0])
        governor.tick()
        assert governor.current_quota == 200
        now[0] += 2
    else:
        _write_thermal_state(
            thermal_state,
            now[0] - governor_module.MISSING_TELEMETRY_LIMIT_SECONDS - 1,
            90.0,
            "sostenida",
        )
    _write_cpu_sample(telemetry, [(13, 90.0)], now[0])
    result = governor.tick()

    assert governor.current_quota == 400
    assert result["thermal_state"] == "unavailable"
    assert [command[-1] for command in calls] == ["CPUQuota=200%", "CPUQuota=400%"]

    now[0] += 5
    _write_cpu_sample(telemetry, [(13, 90.0)], now[0])
    governor.tick()
    assert len(calls) == 2


def test_shutdown_restores_full_quota(tmp_path):
    governor, _, _, _, calls, _ = _scenario(tmp_path)
    governor.tick()

    governor.shutdown()

    assert governor.current_quota == 400
    assert [command[-1] for command in calls] == ["CPUQuota=200%", "CPUQuota=400%"]


def test_sigterm_path_restores_full_quota(tmp_path, monkeypatch):
    governor, _, _, _, calls, _ = _scenario(tmp_path)
    handlers = {}

    monkeypatch.setattr(governor_module, "ReguladorTermico", lambda: governor)
    monkeypatch.setattr(
        governor_module.signal,
        "signal",
        lambda number, handler: handlers.__setitem__(number, handler),
    )
    monkeypatch.setattr(
        governor_module.time,
        "sleep",
        lambda _seconds: handlers[governor_module.signal.SIGTERM](governor_module.signal.SIGTERM, None),
    )
    monkeypatch.setattr(governor_module.sys, "argv", ["tools/regulador_termico.py"])

    assert governor_module.main() == 0
    assert [command[-1] for command in calls] == ["CPUQuota=400%", "CPUQuota=400%"]


def test_dry_run_reports_quota_without_systemctl_or_state_changes(tmp_path):
    governor, _, _, _, calls, _ = _scenario(tmp_path)

    result = governor.tick(dry_run=True)

    assert result["mode"] == "dry-run"
    assert result["would_set_cpu_quota_percent"] == 200
    assert calls == []
    assert governor.current_quota == 400
    assert governor.last_adjustment_at == float("-inf")
    assert governor.telemetry_missing_since is None


def test_cli_without_orca_ancestry_is_not_a_candidate(tmp_path):
    governor, proc_dir, _, telemetry, calls, now = _scenario(tmp_path)
    _write_process(proc_dir, 40, 1, "bash", ["/usr/bin/bash"], start_time=40)
    _write_process(
        proc_dir, 51, 40, "claude", ["/home/user/.local/bin/claude"], start_time=51
    )
    _write_cpu_sample(telemetry, [(51, 300.0)], now[0])

    result = governor.tick()

    assert result["candidates"] == 0
    assert calls == []


@pytest.mark.parametrize("flags", [("-X", "utf8"), ("-W", "ignore"), ("-u",)])
def test_retrieval_server_with_python_flags_is_denied_from_candidates(tmp_path, flags):
    governor, proc_dir, _, telemetry, calls, now = _scenario(tmp_path, pids=[(25, 250.0)])
    _write_process(proc_dir, 20, 1, "python3", [
        "/usr/bin/python3", "/home/user/projects/blackbox/tools/heavy_job.py",
    ], start_time=20)
    _write_process(proc_dir, 24, 20, "python3", [
        "/usr/bin/python3", *flags, "/opt/miniforge3/bin/retrieval_server.py", "--port", "18091",
    ], start_time=24)
    _write_process(
        proc_dir, 25, 24, "python3", ["/usr/bin/python3", "worker.py"], start_time=25
    )
    _write_cpu_sample(telemetry, [(25, 250.0)], now[0])

    result = governor.tick()

    assert result["candidates"] == 0
    assert calls == []


def test_heavy_job_must_be_the_running_script_not_an_argument(tmp_path):
    governor, proc_dir, _, telemetry, calls, now = _scenario(tmp_path, pids=[(31, 100.0)])
    _write_process(
        proc_dir, 30, 1, "grep", ["/usr/bin/grep", "tools/heavy_job.py"], start_time=30
    )
    _write_process(proc_dir, 31, 30, "sed", ["/usr/bin/sed", "-n", "1p"], start_time=31)
    _write_cpu_sample(telemetry, [(31, 100.0)], now[0])

    result = governor.tick()

    assert result["candidates"] == 0
    assert calls == []


def test_systemctl_failure_does_not_advance_the_quota_state(tmp_path):
    def fail_command(_command):
        raise subprocess.CalledProcessError(1, "systemctl")

    governor, _, _, _, calls, _ = _scenario(tmp_path, runner=fail_command)

    result = governor.tick()

    assert len(calls) == 1
    assert governor.current_quota == 400
    assert result["cpu_quota_percent"] == 400
