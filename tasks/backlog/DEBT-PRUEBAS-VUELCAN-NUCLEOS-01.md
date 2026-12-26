---
id: DEBT-PRUEBAS-VUELCAN-NUCLEOS-01
kind: debt
domain: pruebas
title: "Las pruebas de blackbox dejan cientos de volcados de memoria en el registro del equipo"
status: open
etapa: "4"
severity: P3
origin: measured
satd_family: UNCLASSIFIED_DEBT
created: 2026-12-26
efecto: codigo
tipo_tarea: rutinario
madurez: lista
depende_de: ["BB-USABLE-DEMORA-REINICIO-01"]
owns: ["tests/conftest.py", "tests/test_core_dump_isolation.py", "tests/test_bb_usable_reboot_delay.py"]
close_check: {"cmd": "python3 -m pytest -q -p no:cacheprovider tests/test_core_dump_isolation.py", "expect": "exit_zero", "porque": "Hoy falla porque la prueba no existe. Debe exigir que bb, lanzado por la batería, reciba un directorio de volcados temporal y no el real, y que la unidad transitoria de la prueba del watchdog lleve LimitCORE=0; retirar cualquiera de los dos aislamientos debe ponerla en rojo."}
---

## Problema

`coredumpctl` lista 525 abortos de `python3.12` entre el 25 y el 26 de diciembre. Ocultan las caídas verdaderas y ocupan parte de los 3.5 GB de `/var/lib/systemd/coredump`.

## Medido 2026-12-26

- 471 son de `cuda-gdb` sobre los volcados reales del motor en `/srv/ai/models/_coredumps`. Su directorio de trabajo es siempre un worktree o una copia de auditoría de blackbox. Aborta en `cuda_state::initialize`. `bin/bb` toma el directorio de `BLACKBOX_MOTOR_VOLCADOS`, y las pruebas que corren `bb` completo no la fijan.
- 54 son de la prueba del reinicio automático y sus sondas: systemd envía SIGABRT al vencer el watchdog, que es el efecto buscado, y guarda el volcado.
- Con un informe previo sin leer en `/var/crash`, el gancho de apport omite el nuevo.

## Inferido, sin medir

- Que esa omisión explique las 59 unidades `apport-coredump-hook@` en fallo. Se comprobó el estado de una sola, y su diario no dice la causa.

## Propuesta

1. Fijar `BLACKBOX_MOTOR_VOLCADOS` a un temporal para toda la batería, sin tocar las pruebas que ya lo fijan.
2. Añadir `LimitCORE=0` a la unidad transitoria de la prueba del watchdog.

Fuera de alcance: borrar volcados o informes existentes y cambiar la unidad real `bb-usable`.
