"""Tests for DEBT-CLIO-ANTIGRAVITY-COLAPSO-APP-SLICE-01.

Verifies that bin/bb-usable selects and kills runaway unprotected processes in
non-Claude scopes under app.slice (e.g. snap.antigravity.*, orca, git, clio-rs),
while strictly preserving all protected processes and non-app.slice cgroups.
"""

from __future__ import annotations

import importlib.machinery as machinery
import importlib.util as util
import os
from pathlib import Path

import pytest

RUTA = Path(__file__).resolve().parent.parent / "bin" / "bb-usable"


def _cargar():
    loader = machinery.SourceFileLoader("bb_usable_fuera_claude", str(RUTA))
    spec = util.spec_from_loader("bb_usable_fuera_claude", loader)
    assert spec is not None
    mod = util.module_from_spec(spec)
    loader.exec_module(mod)
    return mod


@pytest.fixture
def bbu(tmp_path, monkeypatch):
    mod = _cargar()
    monkeypatch.setenv("BLACKBOX_DATA", str(tmp_path / "datos"))
    monkeypatch.setattr(mod, "CGROUP_ROOT", tmp_path / "cg")
    monkeypatch.setattr(mod, "PROC_ROOT", tmp_path / "proc")
    return mod


def _crear_proc(proc_root: Path, pid: int, comm: str, rss_gib: int, uid: int = 1000,
                pgid: int | None = None, cgroup_rel: str = "") -> None:
    d = proc_root / str(pid)
    d.mkdir(parents=True, exist_ok=True)
    page_kb = os.sysconf("SC_PAGE_SIZE") // 1024
    rss_pages = (rss_gib * 1024 * 1024) // page_kb
    pg = pid if pgid is None else pgid
    campos = ["S", "1", str(pg), *(["0"] * 16), "4242", "0", str(rss_pages)]
    (d / "stat").write_text(f"{pid} ({comm}) {' '.join(campos)}\n", encoding="ascii")
    (d / "status").write_text(f"Name:\t{comm}\nUid:\t{uid}\t{uid}\t{uid}\t{uid}\n", encoding="ascii")
    if cgroup_rel:
        (d / "cgroup").write_text(f"0::{cgroup_rel}\n", encoding="ascii")


def _crear_app_slice(cg_root: Path, actual_gib: int = 40, techo_gib: int = 42) -> Path:
    app = cg_root / "user.slice" / "user-1000.slice" / "user@1000.service" / "app.slice"
    app.mkdir(parents=True, exist_ok=True)
    (app / "memory.current").write_text(f"{actual_gib * 1024 ** 3}\n", encoding="ascii")
    (app / "memory.max").write_text(f"{techo_gib * 1024 ** 3}\n", encoding="ascii")
    return app


def test_selecciona_y_mata_proceso_desbocado_en_snap_antigravity_scope(bbu, tmp_path, monkeypatch):
    """Positive control: a >16 GiB non-protected process (clio-rs) in snap.antigravity.*
    under app.slice must be selected and killed when PSI >= 50 sustained >= 60s and slice >= 90%."""
    cg = tmp_path / "cg"
    proc = tmp_path / "proc"
    app = _crear_app_slice(cg, actual_gib=40, techo_gib=42)

    antigravity_scope = app / "snap.antigravity.antigravity-1234.scope"
    antigravity_scope.mkdir()
    (antigravity_scope / "cgroup.procs").write_text("501\n502\n", encoding="ascii")

    _crear_proc(proc, 501, "electron", rss_gib=2, pgid=501,
                cgroup_rel="/user.slice/user-1000.slice/user@1000.service/app.slice/snap.antigravity.antigravity-1234.scope")
    _crear_proc(proc, 502, "clio-rs", rss_gib=24, pgid=501,
                cgroup_rel="/user.slice/user-1000.slice/user@1000.service/app.slice/snap.antigravity.antigravity-1234.scope")

    monkeypatch.setattr(bbu, "capturar_origen", lambda motivo, pids: {"procesos": []})
    muertes = []
    monkeypatch.setattr(bbu, "ejecutar_muerte", lambda obj, en_grupo: muertes.append((obj.pid, obj.comm, en_grupo)) or "SIGKILL")
    monkeypatch.setattr(bbu, "log", lambda m: None)

    nuevo = bbu.paso_escalon(55.0, bbu.EstadoEscalon(alto_desde=0.0), ahora=100.0)
    assert nuevo.ultima_muerte == 100.0
    assert muertes == [(502, "clio-rs", False)], (
        "must kill unprotected clio-rs (PID 502), solo PID because group includes protected electron (501)"
    )


def test_control_negativo_nunca_selecciona_protegidos_ni_fuera_de_app_slice(bbu, tmp_path):
    """Negative control: protected processes (gnome-shell, electron, sshd, uid=0) and
    processes outside app.slice (docker.slice) are never selected even at >20 GiB RSS."""
    cg = tmp_path / "cg"
    proc = tmp_path / "proc"
    app = _crear_app_slice(cg, actual_gib=40, techo_gib=42)

    ag = app / "snap.antigravity.antigravity-1234.scope"
    ag.mkdir()
    (ag / "cgroup.procs").write_text("601\n602\n603\n", encoding="ascii")

    gnome = app / "org.gnome.Shell@wayland.service"
    gnome.mkdir()
    (gnome / "cgroup.procs").write_text("604\n", encoding="ascii")

    docker = cg / "docker.slice"
    docker.mkdir()
    (docker / "cgroup.procs").write_text("605\n", encoding="ascii")

    _crear_proc(proc, 601, "electron", rss_gib=22)
    _crear_proc(proc, 602, "sshd", rss_gib=22)
    _crear_proc(proc, 603, "git", rss_gib=25, uid=0)  # root is always protected
    _crear_proc(proc, 604, "gnome-shell", rss_gib=28)
    _crear_proc(proc, 605, "python3", rss_gib=35)  # docker.slice, not app.slice

    slices = bbu.leer_slices_app()
    cands = bbu.leer_candidatos(slices)
    assert cands is not None
    assert 605 not in {p.pid for p in cands}, "docker.slice must never enter app.slice candidates"

    d = bbu.decidir_escalon(
        bbu.MuestraEscalon(1000.0, 60.0, slices, cands, 99999, 99999),
        bbu.EstadoEscalon(alto_desde=900.0),
    )
    assert d.accion == "nada"
    assert "solo procesos protegidos en app.slice" in d.motivo


def test_scope_de_reconoce_scopes_no_claude_y_rechaza_fuera_de_app_slice(bbu, tmp_path):
    """_scope_de must map any unit inside app.slice and return (None, None) for other slices."""
    proc = tmp_path / "proc"
    _crear_proc(proc, 701, "git", rss_gib=20,
                cgroup_rel="/user.slice/user-1000.slice/user@1000.service/app.slice/snap.antigravity.antigravity-99.scope")
    _crear_proc(proc, 702, "bash", rss_gib=1,
                cgroup_rel="/user.slice/user-1000.slice/user@1000.service/app.slice")
    _crear_proc(proc, 703, "vllm", rss_gib=30,
                cgroup_rel="/docker.slice/docker-abc.scope")

    assert bbu._scope_de(701) == (
        "snap.antigravity.antigravity-99.scope",
        str(tmp_path / "cg" / "user.slice" / "user-1000.slice" / "user@1000.service" / "app.slice"),
    )
    assert bbu._scope_de(702) == (
        "app.slice",
        str(tmp_path / "cg" / "user.slice" / "user-1000.slice" / "user@1000.service" / "app.slice"),
    )
    assert bbu._scope_de(703) == (None, None)
