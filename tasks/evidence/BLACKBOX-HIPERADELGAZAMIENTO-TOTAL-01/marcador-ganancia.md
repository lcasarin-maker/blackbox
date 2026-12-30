# Marcador de ganancia (`/ponytail-gain`) — `BLACKBOX-HIPERADELGAZAMIENTO-TOTAL-01`

Política estricta: sólo cifras medidas literalmente por `wc -l` / `git diff` (sin estimaciones).

## Medición literal en `adbddac0` (2026-12-30)

- **Baseline de código versionado (`git ls-files` + `wc -l`):**
  - `.py`: `369` archivos, `116,195` LOC (`tests/*.py`: `68,205` LOC)
  - `.sh`: `57` archivos, `4,779` LOC
  - `.rs`: `8` archivos, `3,884` LOC
  - `bin/`: `6` archivos, `5,641` LOC
- **Eliminaciones de código en esta corrida (`git diff --stat adbddac0..HEAD`):** `0` líneas eliminadas en código (`Ola 1` es inventario y plan; la poda efectiva de ~8,899 LOC de `tools/` + sus tests queda programada en `Ola 2` para respetar los bloqueos de `temis.json` y `SPEC.md`).
- **Ahorros previos ya medidos en este mismo ciclo (`master`):**
  - Retiro de `adopted/systemd-user/ai-gpu-telemetry.service` y fila en `SPEC.md` (`0d412c02`): `-18` líneas netas de configuración retirada.
- **Ola 2 — Poda de los 7 módulos históricos y sus pruebas/gates muertos (`chore/poda-ola2-batch-controls`):**
  - `git diff --shortstat master`: `27 files changed, 12 insertions(+), 19545 deletions(-)` (cosechado `_parse_fuser` de 5 líneas en `tests/test_bb_root_manifest.py`).
  - Verificación: `python3 -m tools.inventario --root . --check` (`HALLAZGOS: 0`) y `pytest` (`324 passed, 1 deselected in 75.74s`).
