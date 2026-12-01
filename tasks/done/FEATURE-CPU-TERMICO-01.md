---
id: FEATURE-CPU-TERMICO-01
kind: feature
domain: GPU
title: "Atribuir CPU en picos térmicos"
status: done
created: 2026-12-01
close_check: {"cmd": "python3 -m pytest -q -p no:cacheprovider tests/test_thermal_cpu_attribution.py", "expect": "exit_zero", "porque": "Regresión aislada de la decisión de Luis; la base falla y el candidato pasa."}
---

Decisión y alternativas descartadas: `DECISIONS.md`, 2026-12-01. Evidencia roja, verde y control negativo en `tasks/evidence/FEATURE-CPU-TERMICO-01/`.
