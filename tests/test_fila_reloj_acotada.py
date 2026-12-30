"""Tests for scoped clock-gpu-ab-required gate in temis.json."""

from __future__ import annotations

import json
import os
import subprocess
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[1]
TEMIS_JSON = REPO_ROOT / "temis.json"
ENABLE_PRIV = REPO_ROOT / "enable-privileged.sh"


def _load_clock_row() -> dict:
    data = json.loads(TEMIS_JSON.read_text(encoding="utf-8"))
    for row in data["checks"]:
        if row.get("id") == "clock-gpu-ab-required":
            return row
    raise AssertionError("clock-gpu-ab-required row not found in temis.json")


def _git(repo: Path, *args: str) -> str:
    res = subprocess.run(
        ["git", *args],
        cwd=repo,
        check=True,
        capture_output=True,
        text=True,
    )
    return res.stdout.strip()


def _init_repo(tmp_path: Path) -> tuple[Path, str, list[str]]:
    row = _load_clock_row()
    repo = tmp_path / "repo"
    repo.mkdir()
    _git(repo, "init")
    _git(repo, "config", "user.email", "test@example.com")
    _git(repo, "config", "user.name", "Test")

    (repo / "enable-privileged.sh").write_text(
        ENABLE_PRIV.read_text(encoding="utf-8"),
        encoding="utf-8",
    )
    (repo / "tools").mkdir()
    (repo / "tools" / "__init__.py").write_text("", encoding="utf-8")
    (repo / "tools" / "verify_clock_cap_tradeoff.py").write_text(
        'def verify():\n    return {"status": "unknown", "could_not_run": 1, "fail": 0}\n',
        encoding="utf-8",
    )
    (repo / "tools" / "verify_gpu_clock_cap_ab.py").write_text(
        "# stub\n", encoding="utf-8"
    )
    (repo / "adopted" / "system-config").mkdir(parents=True)
    (
        repo
        / "adopted"
        / "system-config"
        / "etc_systemd_system_atom-clock-lock.service"
    ).write_text("[Service]\nExecStart=/usr/bin/nvidia-smi -lgc 300,2100\n", encoding="utf-8")
    (repo / "README.md").write_text("base\n", encoding="utf-8")

    _git(repo, "add", ".")
    _git(repo, "commit", "-m", "base")
    base_sha = _git(repo, "rev-parse", "HEAD")
    return repo, base_sha, row["argv"]


def _run_row(repo: Path, base_sha: str, argv: list[str]) -> subprocess.CompletedProcess[str]:
    env = os.environ.copy()
    env["TEMIS_BASE"] = base_sha
    env["PYTHONPATH"] = str(repo)
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    return subprocess.run(
        argv,
        cwd=repo,
        env=env,
        capture_output=True,
        text=True,
    )


def test_enable_privileged_in_applies_to() -> None:
    row = _load_clock_row()
    assert "enable-privileged.sh" in row["applies_to"]


def test_unrelated_change_in_enable_privileged_does_not_require_ab(tmp_path: Path) -> None:
    repo, base_sha, argv = _init_repo(tmp_path)
    priv = repo / "enable-privileged.sh"
    text = priv.read_text(encoding="utf-8")
    updated = text.replace(
        "# --- 5. vigilante de usabilidad (bb-usable) ------------------------------",
        "# --- 5. vigilante de usabilidad (bb-usable) ------------------------------\n# unrelated help text update",
        1,
    )
    assert updated != text
    priv.write_text(updated, encoding="utf-8")
    _git(repo, "add", "enable-privileged.sh")
    _git(repo, "commit", "-m", "unrelated help text")

    res = _run_row(repo, base_sha, argv)
    assert res.returncode == 0, res.stdout + res.stderr
    assert "NOT_APPLICABLE" in res.stdout


def test_atom_clock_lock_change_requires_ab(tmp_path: Path) -> None:
    repo, base_sha, argv = _init_repo(tmp_path)
    priv = repo / "enable-privileged.sh"
    text = priv.read_text(encoding="utf-8")
    updated = text.replace(
        "run systemctl disable atom-clock-lock.service",
        "run systemctl disable --now atom-clock-lock.service",
        1,
    )
    assert updated != text
    priv.write_text(updated, encoding="utf-8")
    _git(repo, "add", "enable-privileged.sh")
    _git(repo, "commit", "-m", "touch atom-clock-lock")

    res = _run_row(repo, base_sha, argv)
    assert res.returncode == 2, res.stdout + res.stderr
    assert '"could_not_run": 1' in res.stdout


def test_lgc_change_requires_ab(tmp_path: Path) -> None:
    repo, base_sha, argv = _init_repo(tmp_path)
    priv = repo / "enable-privileged.sh"
    text = priv.read_text(encoding="utf-8")
    priv.write_text(text + "\n# nvidia-smi -lgc 300,2100\n", encoding="utf-8")
    _git(repo, "add", "enable-privileged.sh")
    _git(repo, "commit", "-m", "touch -lgc")

    res = _run_row(repo, base_sha, argv)
    assert res.returncode == 2, res.stdout + res.stderr
    assert '"could_not_run": 1' in res.stdout


def test_section_4b_change_without_keywords_requires_ab(tmp_path: Path) -> None:
    repo, base_sha, argv = _init_repo(tmp_path)
    priv = repo / "enable-privileged.sh"
    text = priv.read_text(encoding="utf-8")
    target = "echo \"  atom-clock-lock armado (oneshot tras nvidia-persistenced)\"\n"
    replacement = target + "echo \"  verificado dentro de seccion\"\n"
    assert target in text
    priv.write_text(text.replace(target, replacement, 1), encoding="utf-8")
    _git(repo, "add", "enable-privileged.sh")
    _git(repo, "commit", "-m", "touch section 4b")

    res = _run_row(repo, base_sha, argv)
    assert res.returncode == 2, res.stdout + res.stderr
    assert '"could_not_run": 1' in res.stdout


def test_other_applies_to_path_still_requires_ab(tmp_path: Path) -> None:
    repo, base_sha, argv = _init_repo(tmp_path)
    (repo / "tools" / "verify_gpu_clock_cap_ab.py").write_text("# changed\n", encoding="utf-8")
    _git(repo, "add", "tools/verify_gpu_clock_cap_ab.py")
    _git(repo, "commit", "-m", "touch other policy path")

    res = _run_row(repo, base_sha, argv)
    assert res.returncode == 2, res.stdout + res.stderr
    assert '"could_not_run": 1' in res.stdout


def test_unrelated_repo_file_is_not_applicable(tmp_path: Path) -> None:
    repo, base_sha, argv = _init_repo(tmp_path)
    (repo / "README.md").write_text("changed\n", encoding="utf-8")
    _git(repo, "add", "README.md")
    _git(repo, "commit", "-m", "touch readme")

    res = _run_row(repo, base_sha, argv)
    assert res.returncode == 0, res.stdout + res.stderr
    assert "NOT_APPLICABLE" in res.stdout
