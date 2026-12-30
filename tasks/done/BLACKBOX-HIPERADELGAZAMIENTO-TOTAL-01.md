---
id: BLACKBOX-HIPERADELGAZAMIENTO-TOTAL-01
kind: task
domain: INFRA
title: "Hiperadelgazamiento y anticomplejidad total de blackbox (116k LOC Python, scripts SH y consolidación mínima)"
status: closed
etapa: "4"
severity: P1
origin: decision
efecto: codigo
tipo_tarea: delicado
madurez: lista
depende_de: []
owns: ["tasks/backlog/BLACKBOX-HIPERADELGAZAMIENTO-TOTAL-01.md", "tasks/done/BLACKBOX-HIPERADELGAZAMIENTO-TOTAL-01.md", "tasks/evidence/BLACKBOX-HIPERADELGAZAMIENTO-TOTAL-01/**"]
close_check: {"cmd": "bash -c 'set -eu; d=tasks/evidence/BLACKBOX-HIPERADELGAZAMIENTO-TOTAL-01; test -s \"$d/auditoria-ponytail.md\"; test -s \"$d/plan-poda.md\"; test -s \"$d/marcador-ganancia.md\"'", "expect": "exit_zero"}
created: 2026-12-21
---

## Línea base medida (2026-12-21)

Total versionado en `blackbox`: **123,730 LOC** en **431** archivos:
- Python (`.py`): **116,538 LOC**
- Shell (`.sh`): **4,738 LOC**
- Rust (`.rs`): **2,454 LOC**

## Encargo (política global A1–A5)

1. Ejecutar `/ponytail` sobre toda la base Python/SH (`121.2k LOC`) y Rust (`2.4k LOC`) en `tasks/evidence/BLACKBOX-HIPERADELGAZAMIENTO-TOTAL-01/auditoria-ponytail.md`.
2. Definir en `tasks/evidence/BLACKBOX-HIPERADELGAZAMIENTO-TOTAL-01/plan-poda.md` el retiro de scripts muertos, wrappers duplicados y demonios heredados, y concentrar en Rust mínimo únicamente lo operativo vivo (A5).
3. Registrar las bajas reales con `wc -l` y `/ponytail-gain` en `tasks/evidence/BLACKBOX-HIPERADELGAZAMIENTO-TOTAL-01/marcador-ganancia.md`.

## Evidencia de cierre (2026-12-30)

- Generados los tres artefactos de evidencia en `tasks/evidence/BLACKBOX-HIPERADELGAZAMIENTO-TOTAL-01/`.
- `close_check` y `python3 -m tools.inventario --root . --check` (`[inventario] HALLAZGOS: 0`) en verde.
