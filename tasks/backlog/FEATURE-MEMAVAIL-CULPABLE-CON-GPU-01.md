---
id: FEATURE-MEMAVAIL-CULPABLE-CON-GPU-01
kind: task
domain: GPU
title: "El vigilante de memoria elige culpable sin contar la memoria GPU y con una sola lectura"
status: open
etapa: "4"
severity: P2
origin: measured
satd_family: BLIND_INSTRUMENT
created: 2026-12-25
efecto: codigo
close_check: {"cmd": "python3 -m pytest -q -p no:cacheprovider tests/test_vigilante_memavail.py::test_culpable_gpu_por_unidad tests/test_vigilante_memavail.py::test_exige_dos_lecturas", "expect": "exit_zero", "porque": "Falla hoy (rc 4): no existen las dos pruebas. Cierra cuando la elección suma la memoria GPU de cada unidad y exige dos lecturas seguidas."}
---

## Medido

- `elige_culpable` ordena por `memory.current`. La memoria de dispositivo de CUDA casi no aparece ahí:
  7 GiB retenidos sumaron 15 MiB (`tasks/evidence/nvidia-1358-comment.md`).
- `paso` decide con una lectura de `MemAvailable`; un pico breve basta para señalar una unidad.

## Riesgo

Con `actuar`, el vigilante puede detener una unidad inocente y dejar viva la que ocupa la memoria.

## Arreglo

Ideas de `gb10-guard` (MIT), con código propio:

- sumar a cada unidad la memoria GPU de sus procesos según `nvidia-smi`; preferir `dmem.current` si existe;
- si falta el dato de GPU, declararlo en el evento y no inventar cero;
- exigir dos lecturas seguidas bajo la línea antes de actuar.

La prueba `test_culpable_gpu_por_unidad` exige que gane una unidad chica en RAM y grande en GPU.
Empezar después de integrar el lote M, que modifica `tools/vigilante_memavail.py`.
