---
id: DEBT-DISCO-RUTA-DE-ESTADO-PARA-DELFOS-01
kind: debt
domain: DISCO
title: "El lector de Delfos no encuentra el estado del vigilante de disco"
status: closed
created: 2026-12-25
efecto: real
depende_de: ["FEATURE-VIGILANTE-DISCO-RUST-01-ACTIVAR-01"]
owns: ["tasks/backlog/DEBT-DISCO-RUTA-DE-ESTADO-PARA-DELFOS-01.md", "delfos:tools/diag_generacion_datos.py"]
close_check: {"cmd": "cd \"$HOME/projects/delfos\" && env -u BLACKBOX_DISCO_ESTADO python3 -B -c 'import sys; from tools import diag_generacion_datos as d; d.medir_repos=d.medir_datos=d.medir_scratch=d.medir_archive=lambda *a,**k:{}; exec(\"def probe(**k):\\n r=d._leer_bb_disco(k[\\\"bb_disco_ruta\\\"])\\n print(r[\\\"estado\\\"])\\n sys.exit(0 if r[\\\"estado\\\"]==\\\"OK\\\" and r[\\\"datos\\\"].get(\\\"esquema\\\")==\\\"bb-estado-disco/2\\\" else 1)\"); d.medir_atom_general=probe; d.diagnosticar()'", "expect": "exit_zero", "ejercita": "real", "porque": "Resuelve la ruta por defecto dentro de diagnosticar() de Delfos, sin recorrer el disco, y exige que su lector devuelva OK con el estado del vigilante nuevo. Hoy devuelve COULD_NOT_RUN."}
---

`tools/diag_generacion_datos.py` de Delfos busca por defecto `/run/bb-estado-disco/estado_disco.json`. Esa ruta no existe; el estado real vive en `~/.local/share/blackbox/disco/estado_disco.json` (esquema `bb-estado-disco/2`). Por eso el lector devuelve `COULD_NOT_RUN` «serie de blackbox no publicada», igual que con el vigilante en Python.

`BLACKBOX_DISCO_ESTADO` y `--bb-disco-ruta` ya permiten apuntarlo. El `close_check` quita la variable para medir la ruta por defecto: el arreglo va en Delfos.

El lector acepta cualquier objeto JSON, así que el cambio de esquema no lo rompe.

## Evidencia de cierre (2026-12-30)

- Integrado en `delfos` `main` (`90d17a08b`), `tools/diag_generacion_datos.py` apunta por defecto a `~/.local/share/blackbox/disco/estado_disco.json`.
- `close_check` corrido en `~/projects/delfos` sin `BLACKBOX_DISCO_ESTADO`: `OK` (`esquema == "bb-estado-disco/2"`).
