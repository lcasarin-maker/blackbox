# Auditoría `/ponytail` — `blackbox` (`adbddac0`, 2026-12-30)

## 1. Línea base medida (`git ls-files` + `wc -l`)

| Grupo | Archivos | LOC medidos | Observación |
|---|---:|---:|---|
| Python (`.py`) | 369 | 116,195 | `tests/*.py`: 68,205 LOC; `tools/*.py` + otros: 47,990 LOC |
| Shell (`.sh`) | 57 | 4,779 | Scripts de soporte y verificación puntual |
| Rust (`.rs`) | 8 | 3,884 | `bb-disco` (787 LOC activo), `captura-observacion`, `rust/usable/main.rs` (192 LOC) |
| `bin/` (sin extensión) | 6 | 5,641 | `bin/bb` (3,727 LOC), `bin/bb-usable` (1,196 LOC), `bb-guardia-proceso` (521), `bb-vigilante-motor` (152) |

Clasificación de `tools/` (136 archivos, 46,033 LOC):
- **En `systemd/` / `adopted/` / `bin/` (activos o invocados en ruta operativa):** 19,636 LOC.
- **Fuera de `systemd/` / `adopted/` / `bin/`:** 26,397 LOC (incluye controles históricos de batches cerrados, verificadores puntuales y utilidades bajo demanda).

---

## 2. Lista rankeada (`/ponytail`: `archive` / `delete` / `simplify` / `rust-port`)

| Rango | Acción | Objetivo | LOC medidos | Motivo y condición |
|---:|---|---|---:|---|
| 1 | `archive/delete` | 7 módulos de controles históricos (`tools/hardware_batch02_controls.py`, `tools/hardware_batch03_controls.py`, `tools/forum_hardware_subjects.py`, `tools/runtime_batch01_controls.py`, `tools/runtime_batch02_controls.py`, `tools/runtime_batch03_controls.py`, `tools/runtime_batch04_controls.py`) + sus tests | 8,899 LOC (`tools/`) | Controles de batches ya cerrados; sin referencia en `systemd/`, `adopted/` ni `bin/`. Requiere limpiar sus rutas en `temis.json` y `SPEC.md` en el mismo lote (Ola 2). |
| 2 | `archive/delete` | Verificadores puntuales de cierre sin llamador en `systemd/`/`bin/` (`tools/verify_*.py`, `tools/verifica_*.sh`, `tools/opt_in_captura.sh`, `tools/portero_docker_lab.sh`, `tools/limitador_cuda_lab.sh`) | >4,200 LOC | Scripts de laboratorio o `close_check` históricos; retirar sólo junto con su fila en `SPEC.md` o migrando el `close_check` a `pytest` directo. |
| 3 | `rust-port` | `bin/bb-usable` → `rust/usable/main.rs` | 1,196 LOC Python → Rust | Demonio residente con `OOMScoreAdjust=-900` conectado al watchdog de reinicio; hoy `rust/usable/main.rs` sólo tiene 192 LOC de simulación de confinamiento. |
| 4 | `rust-port` | `bb sample` (ruta caliente de `bin/bb`) + muestreadores frecuentes de 15–60 s | Subconjunto de `bin/bb` (3,727 LOC) | Evita decenas de `fork/exec` (`awk`, `sed`, `flock`, `python3`) bajo presión de memoria/CPU. |
| 5 | `keep-python` | Diagnósticos y reportes bajo demanda (`incident_report.py`, `reboot_verdict.py`, `host_diagnostics.py`, `bb drift`, `punto_restauracion.py`) | ~5,500+ LOC | No corren en ruta crítica de OOM ni cada pocos segundos; portarlos a Rust añade mantenimiento sin ganancia operativa. |

---

## 3. Cosecha de comentarios `ponytail:` (13 encontrados)

| Ubicación | Techo declarado | Disparador declarado | Estado |
|---|---|---|---|
| `bin/bb-usable:883` | implícito (`CONFINADO_MAX_S = 1200.0`) | Sí (`primer atasco confinado visto en actuar`) | Revisar al probar `actuar` |
| `bin/bb:2527` | No explícito | No explícito | **Falta techo y disparador** |
| `bin/bb:3409` | Sí (`10 min` salto atrás) | Sí (`salto de NTP en el journal`) | Completo |
| `tools/hid_inventario.py:120` | Sí (`un solo operador`) | Sí (`fallo de kernel`) | Completo |
| `tools/muestreo_1s.py:5` | Sí (`una linea por segundo sin tope`) | Sí (`muestreo-*.jsonl`) | Completo |
| `tools/huella_host.py:413` | Implícito (ignora `.conf` ilegible) | Sí (`si importa cual, registrarlo`) | Completo |
| `tools/reloj_atascado.py:55` | Sí (`GX10 gb10_clockcheck.py`) | No explícito | **Falta disparador** |
| `tools/vigilante_memavail.py:231` | No explícito | Sí (`si el registro muestra vueltas lentas`) | **Falta techo** |
| `tests/test_portero.py:678` | Sí (`carril serial`) | Sí (`mientras recargue daemon-reload`) | Completo |
| `tests/test_forum_finding.py:298` | No explícito | Sí (`hasta que cambie provider_trace`) | **Falta techo** |
| `tests/test_muestreo_1s.py:10` | Sí (`esta prueba`) | Sí (`otro`) | Completo |
| `tests/test_escalon_app_slice.py:406` | Sí (`carril serial`) | Sí (`cuando se identifique el emisor del SIGKILL`) | Completo |
| `adopted/system-config/usr_local_bin_bb-wait-nvidia-drm.sh:4` | Sí (`15 seconds of polling`) | Sí (`if the journal shows repeated timeouts`) | Completo |
