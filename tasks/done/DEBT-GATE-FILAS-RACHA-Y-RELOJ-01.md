---
id: DEBT-GATE-FILAS-RACHA-Y-RELOJ-01
kind: debt
domain: gate
title: "Dos filas de pre-push bloqueaban todo push: racha-corpus-local y clock-gpu-ab-required"
status: done
created: 2026-12-01
close_check: {"cmd": "BLACKBOX_RACHA_SAMPLES=$HOME/.local/share/blackbox/samples python3 -m pytest -q -p no:cacheprovider tests/test_control_racha.py tests/test_debt_registration_controls.py -k racha", "expect": "exit_zero"}
---

## Hueco
`racha-corpus-local` salía 2 en el aislamiento (corpus "inválido") y `clock-gpu-ab-required` exigía la evidencia A/B ante cualquier cambio de telemetría.

## Causa y arreglo
Ver DECISIONS.md 2026-12-01. Evidencia en `tasks/evidence/DEBT-GATE-FILAS-RACHA-Y-RELOJ-01/`.
