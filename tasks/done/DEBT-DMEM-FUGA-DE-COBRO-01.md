---
id: DEBT-DMEM-FUGA-DE-COBRO-01
kind: debt
domain: GPU
title: "El parche dmem publicado no devuelve el cobro en cuatro salidas tempranas de vidmemConstruct_IMPL"
status: closed
etapa: "4"
severity: P1
origin: measured
satd_family: UNCLASSIFIED_DEBT
created: 2026-12-26
efecto: codigo
close_check: {"cmd": "python3 -m pytest -q -p no:cacheprovider tests/test_dmem_charge_release.py", "expect": "exit_zero", "porque": "Hoy falla porque la prueba no existe. Cierra cuando recorre el parche aplicado y demuestra que ninguna salida posterior a memacctTryCharge deja el cobro sin devolver, con control negativo sobre el parche anterior."}
---

## Leído, sin reproducir

`data/dmem/memacct-580.patch` llama a `memacctTryCharge` al principio de `vidmemConstruct_IMPL` y sólo devuelve el cobro en `done:`. Entre ambos puntos hay cuatro salidas que no pasan por `done:` (líneas 633, 648, 654 y 680 de `video_mem.c` en 580.95.05 con el parche): montículo nulo, bandera de reserva sin privilegio, memoria protegida sin computación confidencial y la comprobación de borrado al liberar.

Consecuencia esperada: cada fallo por esas vías sube `dmem.current` y no lo baja; con repeticiones, el grupo agota su tope sin usar memoria. El ejecutor de `FEATURE-DMEM-PARCHE-RAMAS-01` lo encontró e informa que la vía de memoria protegida la alcanza un cliente y que NVIDIA la corrige en 615.71.09 con `goto done`.

## Alcance

El mismo defecto está en el PR 1621 de NVIDIA y pasaría a las adaptaciones de otras ramas. Corregir primero el de la 580; después, las adaptaciones. Actualizar el PR requiere revisión aprobada.

## Cierre

- Cambio: `data/dmem/memacct-580.patch` redirige las cuatro salidas tempranas posteriores a `memacctTryCharge` en `vidmemConstruct_IMPL` hacia `done:` (`NV_CHECK_OR_ELSE` / `NV_ASSERT_OR_ELSE` / `rmStatus = NV_ERR_INVALID_ARGUMENT; goto done;`), donde `memacctReleaseCharge(pMemory->pCharge)` devuelve el cobro cuando `rmStatus != NV_OK`.
- Verificación literal (`git apply --check` sobre 580.196.07 `HEAD`): `rc: 0`.
- `close_check` literal:
  `python3 -m pytest -q -p no:cacheprovider tests/test_dmem_charge_release.py` -> `6 passed in 0.08s` (rc 0).
