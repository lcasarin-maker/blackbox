import fcntl
import json
from pathlib import Path

from tools import ventana_gpu


def test_evaluar_y_publicar_ventana_libre(tmp_path: Path) -> None:
    lock = tmp_path / "gpu.lock"
    lock.write_text("", encoding="utf-8")
    psi = tmp_path / "memory"
    psi.write_text("some avg10=0.00 avg60=0.00 avg300=0.00 total=0\n", encoding="utf-8")
    out = tmp_path / "ventana_gpu.json"

    ventana_gpu.publicar_ventana(out, lock_path=lock, psi_path=psi, cgroup_text="0::/user.slice\n", disk_paths=(tmp_path,))
    doc = json.loads(out.read_text(encoding="utf-8"))
    assert doc["esquema"] == "bb-ventana-gpu/1"
    assert doc["libre"] is True
    assert doc["motivo"] == "ok"
    assert doc["gpu_lock_libre"] is True
    assert doc["cgroups_activos"] == []
    assert str(tmp_path) in doc["disco"]["mounts"]


def test_ventana_bloqueada_por_flock(tmp_path: Path) -> None:
    lock = tmp_path / "gpu.lock"
    lock.write_text("", encoding="utf-8")
    psi = tmp_path / "memory"
    psi.write_text("some avg10=0.00 avg60=0.00 avg300=0.00 total=0\n", encoding="utf-8")

    with lock.open("r+") as fh:
        fcntl.flock(fh.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
        doc = ventana_gpu.evaluar_ventana(lock_path=lock, psi_path=psi, cgroup_text="", disk_paths=(tmp_path,))
        assert doc["libre"] is False
        assert doc["motivo"] == "gpu_lock_ocupado"
        assert doc["gpu_lock_libre"] is False


def test_ventana_fail_closed_por_psi_y_cgroup(tmp_path: Path) -> None:
    lock = tmp_path / "missing.lock"
    psi_high = tmp_path / "psi_high"
    psi_high.write_text("some avg10=1.25 avg60=0.40\n", encoding="utf-8")
    doc_high = ventana_gpu.evaluar_ventana(lock_path=lock, psi_path=psi_high, cgroup_text="", disk_paths=(tmp_path,))
    assert doc_high["libre"] is False
    assert doc_high["motivo"].startswith("psi_memoria_alta:")

    doc_missing_psi = ventana_gpu.evaluar_ventana(lock_path=lock, psi_path=tmp_path / "nope", cgroup_text="", disk_paths=(tmp_path,))
    assert doc_missing_psi["libre"] is False
    assert doc_missing_psi["motivo"] == "psi_ilegible"

    psi_zero = tmp_path / "psi_zero"
    psi_zero.write_text("some avg10=0.00\n", encoding="utf-8")
    doc_cg = ventana_gpu.evaluar_ventana(
        lock_path=lock,
        psi_path=psi_zero,
        cgroup_text="0::/user.slice/app-bb-trabajo.slice\n",
        disk_paths=(tmp_path,),
    )
    assert doc_cg["libre"] is False
    assert "app-bb-trabajo.slice" in doc_cg["motivo"]
