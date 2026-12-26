---
id: FEATURE-DMEM-PARCHE-RAMAS-01
kind: task
domain: GPU
title: "Llevar el parche de memoria GPU a los drivers 580 anteriores, 590 y 595"
status: open
etapa: "4"
severity: P3
origin: measured
satd_family: UNCLASSIFIED_DEBT
created: 2026-12-25
efecto: codigo
close_check: {"cmd": "python3 -m pytest -q -p no:cacheprovider tests/test_dmem_parche_contrato.py::test_cada_rama_cumple_el_contrato tests/test_dmem_parche_contrato.py::test_cada_driver_tiene_un_solo_parche", "expect": "exit_zero", "porque": "Falla hoy (rc 4): no existen esas pruebas ni los parches de esas ramas. Cierra con un parche por rama que cumpla el contrato y su compilación registrada."}
---

## Medido el 2026-12-25

`git apply --check` de `memacct-580.patch` contra las versiones públicas 575 a 621:

- Aplica: `580.142` a `580.196.11` (8 versiones).
- No aplica: 575, `580.65.06` a `580.126.20`, 590 y 595.
- 610 y posteriores ya traen el `memacct` de NVIDIA: no llevan este parche.

La fusión a tres bandas falla por líneas vecinas, no por la lógica. En 595 hay dos puntos que exigen criterio:

- `NV_ERR_DMA_XFER_FAILED` pasó a `0x8C`; `0x8D` sigue libre para el código del tope.
- `vidmemCopyConstruct` libera un candado antes de volver; la copia del cobro va antes de esa liberación.

## Arreglo

1. Un parche por rama en `data/dmem/`, sin cambiar la lógica del de 580.
2. `tools/dmem_reconstruye.sh` elige el parche según el driver y conserva sus códigos de salida.
3. Compilar la versión que Ubuntu empaqueta en cada rama y registrar el resultado en `data/dmem/parche.json`.

Compilar no acredita comportamiento: sin cargar el módulo, cada rama queda «compilada, sin ejecutar».
