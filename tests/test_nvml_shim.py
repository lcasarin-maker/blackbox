"""Smoke tests for the opt-in NVML unified-memory shim (`libbb_nvml_shim.so`)."""

from __future__ import annotations

import os
import subprocess
from pathlib import Path

import pytest

REPO = Path(__file__).resolve().parent.parent
SHIM_SRC = REPO / "tools/nvml_shim/bb_nvml_shim.c"
WRAPPER = REPO / "bin/bb-shim-nvml"
BB = REPO / "bin/bb"


@pytest.fixture(scope="module")
def shim_so(tmp_path_factory: pytest.TempPathFactory) -> Path:
    out_so = tmp_path_factory.mktemp("nvml_shim") / "libbb_nvml_shim.so"
    subprocess.run(
        ["gcc", "-O2", "-Wall", "-Wextra", "-Werror", "-fPIC", "-shared", "-o", str(out_so), str(SHIM_SRC), "-ldl"],
        check=True,
    )
    return out_so


def _read_meminfo_bytes() -> tuple[int, int]:
    total = avail = 0
    for line in Path("/proc/meminfo").read_text(encoding="utf-8").splitlines():
        if line.startswith("MemTotal:"):
            total = int(line.split()[1]) * 1024
        elif line.startswith("MemAvailable:"):
            avail = int(line.split()[1]) * 1024
    return total, avail


def test_shim_is_not_globally_active() -> None:
    preload_file = Path("/etc/ld.so.preload")
    if preload_file.exists():
        text = preload_file.read_text(encoding="utf-8", errors="replace")
        assert "libbb_nvml_shim.so" not in text
    assert "libbb_nvml_shim.so" not in os.environ.get("LD_PRELOAD", "")


def test_shim_reports_memavailable_v1_and_v2_and_respects_limit(shim_so: Path) -> None:
    assert shim_so.is_file(), f"missing built shim at {shim_so}"
    script = """
import ctypes, json, os

class MemV1(ctypes.Structure):
    _fields_ = [("total", ctypes.c_ulonglong), ("free", ctypes.c_ulonglong), ("used", ctypes.c_ulonglong)]

class MemV2(ctypes.Structure):
    _fields_ = [("version", ctypes.c_uint), ("total", ctypes.c_ulonglong), ("reserved", ctypes.c_ulonglong),
                ("free", ctypes.c_ulonglong), ("used", ctypes.c_ulonglong)]

lib = ctypes.CDLL(os.environ["SHIM_SO"])
m1 = MemV1()
rc1 = lib.nvmlDeviceGetMemoryInfo(None, ctypes.byref(m1))
m2 = MemV2()
m2.version = 0x02000028
rc2 = lib.nvmlDeviceGetMemoryInfo_v2(None, ctypes.byref(m2))
print(json.dumps({
    "rc1": rc1, "v1": [m1.total, m1.free, m1.used],
    "rc2": rc2, "v2": [m2.version, m2.total, m2.reserved, m2.free, m2.used],
}))
"""
    env = dict(os.environ, SHIM_SO=str(shim_so), BB_NVML_SHIM_PATH=str(shim_so))
    env.pop("BB_NVML_SHIM_LIMIT_MIB", None)
    r = subprocess.run([str(BB), "shim-nvml", "--", "python3", "-c", script], env=env, capture_output=True, text=True)
    assert r.returncode == 0, r.stderr
    import json
    data = json.loads(r.stdout)
    mem_total, mem_avail = _read_meminfo_bytes()
    assert data["rc1"] == 0
    assert data["v1"][0] == mem_total
    # Allow small drift between reading /proc/meminfo twice.
    assert abs(data["v1"][1] - mem_avail) < 512 * 1024 * 1024
    assert data["v1"][0] == data["v1"][1] + data["v1"][2]
    assert data["rc2"] == 0
    assert data["v2"][0] == 0x02000028
    assert data["v2"][1] == mem_total
    assert data["v2"][2] == 0

    # With explicit 512 MiB cap via LD_PRELOAD directly.
    env_cap = dict(os.environ, SHIM_SO=str(shim_so), LD_PRELOAD=str(shim_so), BB_NVML_SHIM_LIMIT_MIB="512")
    r_cap = subprocess.run(["python3", "-c", script], env=env_cap, capture_output=True, text=True)
    assert r_cap.returncode == 0, r_cap.stderr
    cap_data = json.loads(r_cap.stdout)
    cap_bytes = 512 * 1024 * 1024
    assert cap_data["rc1"] == 0
    assert cap_data["v1"][0] == cap_bytes
    assert cap_data["v1"][1] <= cap_bytes
    assert cap_data["v1"][0] == cap_data["v1"][1] + cap_data["v1"][2]
    assert cap_data["rc2"] == 0
    assert cap_data["v2"][1] == cap_bytes


@pytest.mark.parametrize("bad", ["", "0", "-1", "abc", "512m", "99999999999999999999999999"])
def test_shim_fails_closed_on_invalid_limit(shim_so: Path, bad: str) -> None:
    assert shim_so.is_file(), f"missing built shim at {shim_so}"
    script = """
import ctypes, os
class MemV1(ctypes.Structure):
    _fields_ = [("total", ctypes.c_ulonglong), ("free", ctypes.c_ulonglong), ("used", ctypes.c_ulonglong)]
lib = ctypes.CDLL(os.environ["SHIM_SO"])
m1 = MemV1()
print(lib.nvmlDeviceGetMemoryInfo(None, ctypes.byref(m1)))
"""
    env = dict(os.environ, SHIM_SO=str(shim_so), BB_NVML_SHIM_PATH=str(shim_so), LD_PRELOAD=str(shim_so), BB_NVML_SHIM_LIMIT_MIB=bad)
    r = subprocess.run(["python3", "-c", script], env=env, capture_output=True, text=True)
    assert r.returncode == 0, r.stderr
    assert r.stdout.strip() == "2"  # NVML_ERROR_INVALID_ARGUMENT

    # Wrapper itself must also reject invalid limits before exec.
    r_wrap = subprocess.run([str(WRAPPER), "--", "true"], env=env, capture_output=True, text=True)
    assert r_wrap.returncode == 2
