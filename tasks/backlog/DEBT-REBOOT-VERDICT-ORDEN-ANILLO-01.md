---
id: DEBT-REBOOT-VERDICT-ORDEN-ANILLO-01
kind: debt
domain: OPS
title: "Ordenar las muestras de último aliento por secuencia ante saltos de reloj"
status: open
severity: P2
origin: review
created: 2027-01-01
efecto: codigo
tipo_tarea: desarrollo
madurez: lista
depende_de: []
owns: ["tools/reboot_verdict.py", "tests/test_reboot_verdict.py", "tasks/backlog/DEBT-REBOOT-VERDICT-ORDEN-ANILLO-01.md"]
close_check: {"cmd": "python3 -m pytest -q tests/test_reboot_verdict.py", "expect": "exit_zero", "porque": "La suite debe incluir una regresión con secuencia creciente y reloj civil que retrocede."}
consulta_mapa: "corrige el consumidor existente del anillo"
---

`aliento_en` en `tools/reboot_verdict.py` ordena por `ts` y escoge el último elemento. Un retroceso del reloj civil puede presentar la penúltima muestra como última y distorsiona periodo y curva térmica. La revisión A, ronda 2, de `FEATURE-RUST-ULTIMO-ALIENTO-01` observó `--volcar seq=[1, 2]` y `reboot_verdict seq=1`.

Determinar la última muestra por secuencia de escritura para el mismo boot y tratar los saltos civiles al calcular periodos y curva. Añadir casos para retroceso, orden normal y registros con datos insuficientes; no inventar tiempos cuando no puedan determinarse.
