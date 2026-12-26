---
id: DEBT-DMEM-PRUEBA-PUNTOS-CIEGOS-01
kind: debt
domain: GPU
title: "La prueba del cobro dmem no detecta tres regresiones posibles en los parches"
status: open
etapa: "4"
severity: P2
origin: measured
satd_family: UNCLASSIFIED_DEBT
created: 2026-12-26
efecto: codigo
close_check: {"cmd": "python3 -m pytest -q -p no:cacheprovider tests/test_dmem_charge_release.py -k 'new_early_return or missing_destructor_release or refcount_after_unlock'", "expect": "exit_zero", "porque": "Hoy falla porque ninguna prueba con esos nombres existe. Cierra cuando cada una muta el parche con su regresion y exige que la comprobacion la rechace."}
---

## Medido

La revisión del candidato `e9fc39cf` mutó los parches y `tests/test_dmem_charge_release.py` siguió pasando en tres casos:

1. una salida temprana nueva después de `memacctTryCharge` en `vidmemConstruct_IMPL`;
2. `vidmemDestruct_IMPL` sin `memacctReleaseCharge`;
3. en `memacct-595.patch`, `memacctIncrementChargeRefCount` después de soltar el candado de origen.

Los parches actuales no tienen ninguno de los tres defectos: la revisión los comprobó en las 53 versiones cubiertas. Falta que la prueba los rechace si alguien los introduce.

## Alcance

Sólo `tests/test_dmem_charge_release.py`. Va después de integrar `DEBT-DMEM-FUGA-DE-COBRO-01`, que crea ese archivo. La misma edición puede regenerar las líneas vacías de contexto de los cinco parches con su espacio inicial: hoy aplican sin error, pero inflan el diff.
