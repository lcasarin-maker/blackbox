---
id: FEATURE-HISTERESIS-TERMICA-01
kind: feature
domain: GPU
title: "Alinear histéresis de carga térmica"
status: done
created: 2026-12-01
close_check: {"cmd": "python3 -m pytest -q -p no:cacheprovider tests/test_thermal_load_hysteresis.py", "expect": "exit_zero", "porque": "Regresión aislada de la decisión de Luis; la base falla y el candidato pasa."}
---

Decisión y alternativas descartadas: `DECISIONS.md`, 2026-12-01. Evidencia roja, verde y control negativo en `tasks/evidence/FEATURE-HISTERESIS-TERMICA-01/`.
