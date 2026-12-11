---
id: DEBT-RACHA-CORPUS-PUSH-01
kind: debt
domain: guardas
title: "La guarda racha-corpus-local da COULD_NOT_RUN en el pre-push aunque el corpus existe"
status: closed
severity: P2
origin: detected
created: 2026-12-11
close_check: {"cmd": "bash -c 'set -e; BLACKBOX_RACHA_SAMPLES=$HOME/.local/share/blackbox/samples python3 -m pytest -q -p no:cacheprovider tests/test_control_racha.py::test_el_gate_sale_0_sobre_el_corpus_real tests/test_control_racha.py::test_control_negativo_el_gate_SI_sale_1_con_el_corte_bajado tests/test_control_racha.py::test_el_gate_imprime_el_falso_positivo_conocido_como_deuda'", "expect": "exit_zero", "porque": "El 2026-12-11 el pre-push de master (90327ee8) bloqueó el push con racha-corpus-local COULD_NOT_RUN: «corpus real ausente o inválido en el aislamiento de racha» (tests/test_control_racha.py:144). Sin embargo ~/.local/share/blackbox/samples tiene 17 archivos JSONL, del 2026-11-25 en adelante."}
---

## Origen

Voto de Luis (2026-12-11): arreglar la guarda antes de subir los 5 commits de `DEBT-ESTADO-EXTERNO-RUN-DIR-01`. Se descartó saltar la guarda y también esperar.

## Encargo

1. Reproduce el fallo con el argv de `racha-corpus-local` en `temis.json` y con el entorno que le da el hook. Determina la causa: el montaje `bwrap`, la ruta, el formato de las muestras recientes o el código de salida 2 de `tools/control_racha.py` (`EntradaInvalida`).
2. Corrige la causa en la guarda o en el lector. No relajes la regla de que una ausencia o una entrada inválida da `COULD_NOT_RUN`: la regla es correcta y el fallo es que no ve un corpus válido.
3. Controles negativos:
   - con un corpus vacío, la guarda debe seguir dando `COULD_NOT_RUN`;
   - con `--corte 100`, debe salir roja.
4. Mide el close_check en rojo antes del cambio y en verde después. Corre `git push --dry-run origin master` y registra que el pre-push pasa.

## OWNS

- `tests/test_control_racha.py`
- `tools/control_racha.py`
- `temis.json` (sólo la entrada `racha-corpus-local`)
- `tasks/backlog/DEBT-RACHA-CORPUS-PUSH-01.md`
- `tasks/evidence/DEBT-RACHA-CORPUS-PUSH-01/`

## Cierre (2026-12-11)

Integrada en `master` por fast-forward a `77f586ec`. La causa no estaba en la guarda: la línea 90 de `samples/2026-12-10.jsonl` quedó truncada a las 01:07, cuando el disco se llenó («No queda espacio en el dispositivo» en el journal). Se reparó sólo esa línea, con respaldo en `~/archive/blackbox-samples/`.

Evidencia:
- close_check: rc=2 en la base y rc=0 después;
- controles negativos: el corpus vacío da rc=2 y el corte de 100 s da rc=1;
- `git push --dry-run` pasa la guarda `racha-corpus-local`.

El escritor no atómico de `bin/bb` sigue como residual en `DEBT-SAMPLE-ESCRITURA-ATOMICA-01`.
