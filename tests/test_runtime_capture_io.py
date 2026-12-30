"""Shared file-input regressions for capture_io."""
from __future__ import annotations

from pathlib import Path

import pytest

from tools.capture_io import read_regular_bytes


def test_shared_reader_rejects_invalid_bound_and_parent_traversal(tmp_path: Path) -> None:
    with pytest.raises(ValueError, match="non-negative"):
        read_regular_bytes(tmp_path / "capture.json", -1)
    with pytest.raises(OSError, match="parent traversal"):
        read_regular_bytes(tmp_path / ".." / "capture.json", 10)
