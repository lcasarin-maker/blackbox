---
id: DEBT-SAMPLE-ESCRITURA-ATOMICA-01
kind: debt
domain: muestreo
title: "bin/bb anexa muestras con printf no atómico; un disco lleno deja líneas truncadas en el corpus"
status: closed
etapa: "4"
severity: P2
origin: detected
created: 2026-12-11
close_check: {"cmd": "bash -c 'set -e; python3 -m pytest -q tests/test_bb_bash.py -k escritura_atomica'", "expect": "exit_zero", "porque": "El 2026-12-10 a las 01:07 el journal de blackbox-sample.service registró «printf: error de escritura: No queda espacio en el dispositivo» (bin/bb línea 950). La muestra quedó truncada y concatenada con la siguiente en samples/2026-12-10.jsonl:90, lo que bloqueó la guarda racha-corpus-local (DEBT-RACHA-CORPUS-PUSH-01). No existe prueba de escritura atómica."}
---

## Origen

Residual de `DEBT-RACHA-CORPUS-PUSH-01`. La evidencia está en `tasks/evidence/DEBT-RACHA-CORPUS-PUSH-01/README.md`.

## Encargo

Haz que la escritura de cada muestra sea todo o nada. Si la escritura falla, por ejemplo con el disco lleno, el JSONL no debe quedar con una línea parcial.

Prueba roja→verde con un destino que falle a mitad de la escritura. Control negativo: con el `printf` directo actual, la prueba falla.

## OWNS

- `bin/bb`
- `tests/test_bb_bash.py`
- `tasks/evidence/DEBT-SAMPLE-ESCRITURA-ATOMICA-01/`

## Cierre

`bin/bb` ya implementa `atomic_sample_append` / `_atomic_sample_append_locked` (staging temporal + `flock` + `mv -f`). Se añadió el control negativo `test_escritura_atomica_negative_control_direct_printf_truncates` en `tests/test_bb_bash.py`.

Verificación literal:
```
$ bash -n bin/bb && python3 -m pytest -q tests/test_bb_bash.py -k escritura_atomica
........                                                                 [100%]
8 passed, 142 deselected in 1.06s
```
