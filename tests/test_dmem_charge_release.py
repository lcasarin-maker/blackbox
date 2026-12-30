"""Regression and mutation tests for dmem charge release across NVIDIA patches."""

from __future__ import annotations

import re
import subprocess
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[1]
DMEM_DIR = REPO_ROOT / "data" / "dmem"

EARLY_RETURN_RE = re.compile(
    r"\breturn\b|\bNV_CHECK_(?:OK_)?OR_RETURN\b|\bNV_ASSERT_(?:OK_|TRUE_)?OR_RETURN(?:_VOID)?\b"
)
LOCK_RELEASE_RE = re.compile(
    r"\b(?:rmDeviceGpuLocksRelease|rmGpuLocksRelease|portSyncSpinlockRelease)\s*\("
)


def _strip_c_comments_and_strings(line: str) -> str:
    """Strip single-line C comments and string literals for control-flow scanning."""
    line = re.sub(r'"(?:\\.|[^"\\])*"', '""', line)
    line = re.sub(r"/\*.*?\*/", "", line)
    line = re.sub(r"//.*$", "", line)
    return line


def _iter_file_diffs(patch_text: str) -> dict[str, list[tuple[str, list[str]]]]:
    """Parse unified diff into {path: [(func_context, post_patch_lines)]}."""
    files: dict[str, list[tuple[str, list[str]]]] = {}
    current_file: str | None = None
    current_func = ""
    current_lines: list[str] = []

    def _flush_hunk() -> None:
        if current_file is not None and current_lines:
            files.setdefault(current_file, []).append((current_func, current_lines.copy()))
        current_lines.clear()

    for raw_line in patch_text.splitlines():
        if raw_line.startswith("diff --git "):
            _flush_hunk()
            parts = raw_line.split()
            b_part = parts[3] if len(parts) >= 4 else ""
            current_file = b_part[2:] if b_part.startswith("b/") else b_part
            current_func = ""
        elif raw_line.startswith("@@ ") and current_file is not None:
            _flush_hunk()
            idx = raw_line.find("@@", 3)
            current_func = raw_line[idx + 2 :].strip() if idx != -1 else ""
        elif current_file is not None and (
            raw_line.startswith("+++ ") or raw_line.startswith("--- ") or raw_line.startswith("index ")
        ):
            continue
        elif current_file is not None:
            if raw_line.startswith("-"):
                continue
            if raw_line.startswith("+") or raw_line.startswith(" "):
                current_lines.append(raw_line[1:])
            elif raw_line == "":
                current_lines.append("")
    _flush_hunk()
    return files


def check_vidmem_construct_lines(lines: list[str], source_label: str) -> list[str]:
    """Verify no early exit after memacctTryCharge skips done:/release in vidmemConstruct_IMPL."""
    errors: list[str] = []
    seen_try_charge = False
    try_charge_stmt_done = False
    seen_done_label = False
    seen_done_release = False
    in_block_comment = False

    for lineno, raw in enumerate(lines, start=1):
        line = raw
        if in_block_comment:
            if "*/" in line:
                line = line.split("*/", 1)[1]
                in_block_comment = False
            else:
                continue
        while "/*" in line:
            before, after = line.split("/*", 1)
            if "*/" in after:
                line = before + " " + after.split("*/", 1)[1]
            else:
                line = before
                in_block_comment = True
                break

        code = _strip_c_comments_and_strings(line).strip()
        if not code:
            continue

        if not seen_try_charge:
            if "memacctTryCharge(" in code:
                seen_try_charge = True
                if ";" in code:
                    try_charge_stmt_done = True
            continue

        if not try_charge_stmt_done:
            if ";" in code:
                try_charge_stmt_done = True
            continue

        if re.match(r"^done\s*:", code):
            seen_done_label = True
            continue

        if seen_done_label:
            if "memacctReleaseCharge(" in code:
                seen_done_release = True
            continue

        if EARLY_RETURN_RE.search(code):
            errors.append(
                f"{source_label}:{lineno}: early return after memacctTryCharge before done: {code}"
            )

    if seen_try_charge and seen_done_label and not seen_done_release:
        errors.append(f"{source_label}: done: label missing memacctReleaseCharge")

    return errors


def check_patch_charge_release(patch_text: str, patch_name: str = "patch") -> list[str]:
    """Check dmem patch invariants: no early-return leak, destructor release, no refcount after unlock."""
    errors: list[str] = []
    files = _iter_file_diffs(patch_text)

    video_hunks = files.get("src/nvidia/src/kernel/mem_mgr/video_mem.c", [])
    if not video_hunks:
        return [f"{patch_name}: missing video_mem.c hunks"]

    construct_lines: list[str] = []
    destruct_lines: list[str] = []
    for func_ctx, lines in video_hunks:
        if "vidmemConstruct_IMPL" in func_ctx:
            construct_lines.extend(lines)
        elif "vidmemDestruct_IMPL" in func_ctx:
            destruct_lines.extend(lines)

    if not any("memacctTryCharge(" in line for line in construct_lines):
        errors.append(f"{patch_name}: vidmemConstruct_IMPL missing memacctTryCharge")
    else:
        errors.extend(check_vidmem_construct_lines(construct_lines, f"{patch_name}:vidmemConstruct_IMPL"))

    if not any("memacctReleaseCharge(" in _strip_c_comments_and_strings(line) for line in destruct_lines):
        errors.append(f"{patch_name}: vidmemDestruct_IMPL missing memacctReleaseCharge")

    for file_path, hunks in files.items():
        by_func: dict[str, list[str]] = {}
        for func_ctx, lines in hunks:
            by_func.setdefault(func_ctx or "<top>", []).extend(lines)
        for func_ctx, lines in by_func.items():
            seen_unlock = False
            for lineno, raw in enumerate(lines, start=1):
                code = _strip_c_comments_and_strings(raw).strip()
                if not code:
                    continue
                if LOCK_RELEASE_RE.search(code):
                    seen_unlock = True
                elif seen_unlock and "memacctIncrementChargeRefCount(" in code:
                    errors.append(
                        f"{patch_name}:{file_path}({func_ctx}):{lineno}: "
                        "memacctIncrementChargeRefCount called after lock release"
                    )

    return errors


def _extract_vidmem_construct_impl(video_mem_text: str) -> list[str]:
    """Extract lines of vidmemConstruct_IMPL from full video_mem.c source."""
    lines = video_mem_text.splitlines()
    start = next(i for i, line in enumerate(lines) if line.startswith("vidmemConstruct_IMPL"))
    end = next(i for i in range(start + 1, len(lines)) if lines[i].startswith("vidmemDestruct_IMPL"))
    return lines[start:end]


def test_all_dmem_patches_release_charge() -> None:
    patches = sorted(DMEM_DIR.glob("memacct-*.patch"))
    assert patches, f"No memacct-*.patch files found in {DMEM_DIR}"
    for patch_path in patches:
        errors = check_patch_charge_release(patch_path.read_text(encoding="utf-8"), patch_path.name)
        assert errors == [], f"{patch_path.name} failed charge-release invariants: {errors}"


def test_applied_580_full_vidmem_construct_if_cached_source_available() -> None:
    cached_repos = sorted(Path.home().glob(".cache/bb-dmem/nv-580.*"))
    if not cached_repos:
        return
    repo = cached_repos[-1]
    res = subprocess.run(
        ["git", "-C", str(repo), "show", "HEAD:src/nvidia/src/kernel/mem_mgr/video_mem.c"],
        capture_output=True,
        text=True,
    )
    if res.returncode != 0:
        return

    patch_text = (DMEM_DIR / "memacct-580.patch").read_text(encoding="utf-8")
    start = patch_text.index("diff --git a/src/nvidia/src/kernel/mem_mgr/video_mem.c")
    end = patch_text.index("diff --git a/src/nvidia/srcs.mk")
    video_patch = patch_text[start:end]

    # Apply the video_mem.c patch in a temporary git work-area via python/git apply
    import tempfile

    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        target = tmp / "src/nvidia/src/kernel/mem_mgr/video_mem.c"
        target.parent.mkdir(parents=True)
        target.write_text(res.stdout, encoding="utf-8")
        subprocess.run(["git", "init", "-q"], cwd=td, check=True)
        vp = tmp / "v.patch"
        vp.write_text(video_patch, encoding="utf-8")
        apply_res = subprocess.run(["git", "apply", str(vp)], cwd=td, capture_output=True, text=True)
        assert apply_res.returncode == 0, apply_res.stderr
        fn_lines = _extract_vidmem_construct_impl(target.read_text(encoding="utf-8"))
        errors = check_vidmem_construct_lines(fn_lines, "applied-580:vidmemConstruct_IMPL")
        assert errors == [], errors


def test_negative_control_unpatched_4_exits_fails() -> None:
    unpatched_4_exits = [
        "    if (!IS_MIG_ENABLED(pGpu))",
        "    {",
        "        NV_CHECK_OK_OR_RETURN(LEVEL_ERROR,",
        "            memacctTryCharge(pRmClient, pGpu->gpuId, pAllocData->size, &pMemory->pCharge));",
        "    }",
        "    NV_CHECK_OR_RETURN(LEVEL_INFO, pHeap != NULL, NV_ERR_INVALID_STATE);",
        "    NV_ASSERT_OR_RETURN(0, NV_ERR_INVALID_ARGUMENT);",
        "    return NV_ERR_INVALID_ARGUMENT;",
        "    NV_CHECK_OR_RETURN(LEVEL_WARNING,",
        "        !memmgrIsScrubOnFreeEnabled(pMemoryManager) || bIsPmaAlloc || bSubheap || bRsvdHeap,",
        "        NV_ERR_INVALID_STATE);",
        "done:",
        "    if (pMemory->pCharge != NULL && rmStatus != NV_OK)",
        "        memacctReleaseCharge(pMemory->pCharge);",
    ]
    errors = check_vidmem_construct_lines(unpatched_4_exits, "unpatched-4-exits")
    assert len(errors) == 4, f"Expected 4 early-return leaks, got {len(errors)}: {errors}"


def test_mutation_new_early_return_rejected() -> None:
    patch_text = (DMEM_DIR / "memacct-580.patch").read_text(encoding="utf-8")
    anchor = "    NV_CHECK_OR_ELSE(LEVEL_INFO, pHeap != NULL, rmStatus = NV_ERR_INVALID_STATE; goto done);"
    mutated = patch_text.replace(
        f"+{anchor}",
        f"+{anchor}\n+    NV_CHECK_OR_RETURN(LEVEL_ERROR, pAllocData->size > 0, NV_ERR_INVALID_ARGUMENT);",
        1,
    )
    assert mutated != patch_text
    errors = check_patch_charge_release(mutated, "mutated-new-early-return")
    assert any("early return after memacctTryCharge" in e for e in errors), errors


def test_mutation_missing_destructor_release_rejected() -> None:
    patch_text = (DMEM_DIR / "memacct-580.patch").read_text(encoding="utf-8")
    target = "+    memacctReleaseCharge(pMemory->pCharge); /* bb-patch: 615 video_mem.c:1157 */"
    assert target in patch_text
    mutated = patch_text.replace(target, "+    /* memacctReleaseCharge removed */", 1)
    errors = check_patch_charge_release(mutated, "mutated-missing-destructor-release")
    assert any("vidmemDestruct_IMPL missing memacctReleaseCharge" in e for e in errors), errors


def test_mutation_refcount_after_unlock_rejected() -> None:
    patch_text = (DMEM_DIR / "memacct-580.patch").read_text(encoding="utf-8")
    target = "+        memacctIncrementChargeRefCount(pMemory->pCharge);"
    assert target in patch_text
    mutated = patch_text.replace(
        target,
        "+        rmDeviceGpuLocksRelease(pGpu, GPUS_LOCK_FLAGS_NONE, NULL);\n" + target,
        1,
    )
    errors = check_patch_charge_release(mutated, "mutated-refcount-after-unlock")
    assert any("memacctIncrementChargeRefCount called after lock release" in e for e in errors), errors
