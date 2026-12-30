---
id: DEBT-PRESION-SLICE-ORCA-INVISIBLE-01
kind: debt
domain: memoria
title: "bb no lee la presión de memoria del slice donde corren los agentes de Orca"
status: closed
etapa: "4"
severity: P1
origin: measured
satd_family: BLIND_INSTRUMENT
created: 2026-12-26
efecto: codigo
tipo_tarea: desarrollo_delicado
madurez: lista
depende_de: []
close_check: {"cmd": "python3 -m pytest -q -p no:cacheprovider tests/test_atasco_confinado.py::test_orca_slice_pressure_is_reported", "expect": "exit_zero", "porque": "Hoy falla porque la prueba no existe. Debe crear un árbol de cgroups sintético con presión sólo en orca_ptys_orca_daemon_<id>.slice y exigir que presiones_slices() la informe, que falte el dato cuando no se pueda leer y que un árbol sin ese slice conserve la clasificación actual."}
---

## Problema

Los agentes de Orca corren en `user@1000.service/orca_ptys_orca_daemon_<id>.slice`, hermano de `app.slice`. `presiones_slices()` de `bin/bb-usable` y las muestras de `bb` sólo leen `app.slice`, `docker.slice` y `system.slice`. Un atasco nacido en los agentes sube la presión del host sin que ningún registro diga de dónde viene, y `clasifica_atasco` puede llamarlo `confinado` o `general` según la presión que alcance a `app.slice`.

## Medido 2026-12-26

- De 08:33 a 08:38 la presión full del host fue de 13 a 51 mientras `app.slice` marcaba de 5 a 16 y los otros dos slices, 0.0.
- A las 08:36 tres procesos `ld` de 1.4 GiB cada uno, los mayores después del motor y de un servicio Java, estaban en un scope `orca_provider_orca_daemon_…`.
- El slice de Orca tiene `memory.max=max`. Lo limita `user-1000.slice`: `memory.high` 40 GiB y `memory.max` 48 GiB, compartidos con el escritorio.

## Inferido, sin medir

Que el atasco lo causaron enlaces de Rust en paralelo dentro de ese slice, con el swap agotado. No existe histórico de presión del slice de Orca que lo confirme.

## Alcance

1. Leer `memory.pressure` y `memory.current` del slice de Orca en `presiones_slices()` y en las muestras de `bb`.
2. Conservar cuándo se reinicia la máquina: esta ficha añade el dato y no cambia umbrales ni el modo `observar`.

## Decisión de Luis, fuera del cierre

Poner un tope propio de memoria al slice de Orca. Conviene decidirlo con el dato del punto 1.

## Evidencia de cierre (2026-12-30)

- Integrado en `master` (`435b7ce3` + `43b990cb`), con revisión ciega independiente (`Gemini Neon (Medium)`) en `APPROVE`.
- `python3 -m pytest -q -p no:cacheprovider tests/test_atasco_confinado.py`: `30 passed`.
- `python3 -m pytest -q -p no:cacheprovider tests/test_bb_bash.py -k "slice or orca"`: `9 passed`.
