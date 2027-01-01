---
id: FEATURE-PODA-PYTHON-INVENTARIO-01
kind: task
domain: RUST
title: "Dictaminar archivo por archivo qué Python se retira, absorbe o conserva, sin borrar nada"
status: open
severity: P2
origin: decision
created: 2027-01-01
efecto: documental
tipo_tarea: rutinario
madurez: lista
depende_de: []
owns: ["tasks/backlog/FEATURE-PODA-PYTHON-INVENTARIO-01.md", "tasks/evidence/FEATURE-PODA-PYTHON-INVENTARIO-01/**"]
close_check: {"cmd": "cd tasks/evidence/FEATURE-PODA-PYTHON-INVENTARIO-01 && test -s lista.txt && cmp <(sort lista.txt) <(cut -f1 veredictos.tsv | sort) && ! cut -f2 veredictos.tsv | grep -vxE 'RETIRAR|ABSORBER|CONSERVAR' && (set -o pipefail; bash genera_lista.sh | cmp - lista.txt)", "expect": "exit_zero", "porque": "Falla hoy: no existe el dictamen. Exige un veredicto por cada archivo de la lista fuente."}
consulta_mapa: "no crea pieza nueva: amplía un binario existente de rust/ o sólo dictamina"
---

Luis pidió el 2027-01-01 atender las cuatro olas de paso a Rust. Esta ficha no activa nada en el host: instalar binarios,
cambiar unidades vivas y retirar Python requieren su propio paso con permiso y vuelta atrás.

## Dictamen

En `tasks/evidence/FEATURE-PODA-PYTHON-INVENTARIO-01/LEEME.md`: 10 RETIRAR, 58 ABSORBER, 58 CONSERVAR, con lotes de
retiro. Nada se borró.
