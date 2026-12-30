# Plan de poda y consolidación mínima — `blackbox`

Principio: **podar primero, portar a Rust sólo lo residente/caliente dentro del crate único existente (`Cargo.toml`)**, sin crear crates separados ni portar diagnósticos ocasionales.

## Ola 1 (cerrada en esta ficha)
- Auditoría completa de LOC, clasificación de `tools/` (`19,636` LOC en ruta operativa vs `26,397` LOC fuera de `systemd/`/`adopted/`/`bin/`) y cosecha de los 13 comentarios `ponytail:`.
- Inventario de deuda real sin romper `temis.json` ni `inventario-spec`.

## Ola 2 (poda de controles históricos — ~8,899 LOC en `tools/` + sus `tests/`)
Retirar en un único lote atómico (actualizando `temis.json` y `SPEC.md` para mantener `inventario-spec` y `pre-push` en verde):
1. `tools/hardware_batch02_controls.py` (1,802 LOC) + `tests/test_hardware_batch02_controls.py`
2. `tools/forum_hardware_subjects.py` (1,500 LOC)
3. `tools/runtime_batch03_controls.py` (1,398 LOC) + `tests/test_runtime_batch03_controls.py`
4. `tools/runtime_batch01_controls.py` (1,345 LOC) + `tests/test_runtime_batch01_controls.py`
5. `tools/hardware_batch03_controls.py` (1,300 LOC) + `tests/test_hardware_batch03_controls.py`
6. `tools/runtime_batch04_controls.py` (972 LOC)
7. `tools/runtime_batch02_controls.py` (582 LOC) + `tests/test_runtime_batch02_controls.py`

## Ola 3 (rustificación mínima en el crate único `Cargo.toml`)
1. **Pieza 1 (`bb-usable`):** completar `rust/usable/main.rs` (hoy 192 LOC) hasta alcanzar paridad total con `bin/bb-usable` (1,196 LOC), incluyendo el escalón generalizado a `app.slice`, la presión del slice de Orca y `llmlocal`, y sustituir el `ExecStart` de `bb-usable.service`.
2. **Pieza 2 (`bb sample` + muestreo de alta frecuencia):** consolidar la lectura periódica de `/proc` y `/sys/fs/cgroup` en un binario Rust mínimo dentro del mismo `Cargo.toml`, eliminando decenas de `fork/exec` por muestra.
3. **No portar:** `bb drift`, `incident_report.py`, `reboot_verdict.py`, `host_diagnostics.py` ni utilidades bajo demanda se quedan en Python/Bash.
