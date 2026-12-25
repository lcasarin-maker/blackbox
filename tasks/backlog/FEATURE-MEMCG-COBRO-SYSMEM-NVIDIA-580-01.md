---
id: FEATURE-MEMCG-COBRO-SYSMEM-NVIDIA-580-01
kind: task
domain: GPU
title: "Cobrar al cgroup la memoria de sistema que pide el driver NVIDIA 580"
status: open
etapa: "4"
severity: P3
origin: measured
satd_family: UNCLASSIFIED_DEBT
created: 2026-12-25
efecto: real
close_check: {"cmd": "grep -rq '__GFP_ACCOUNT' data/dmem/*.patch && grep -q 'memory.current' tasks/evidence/FEATURE-MEMCG-COBRO-SYSMEM-NVIDIA-580-01/medicion.txt", "expect": "exit_zero", "porque": "Falla hoy: ningún parche lleva __GFP_ACCOUNT y no hay medición. Cierra con el parche y su medición en ejecución."}
---

Depende de `DEBT-DMEM-KERNEL-EN-USO-01`, que resuelve compilar, firmar y cargar.

## Idea

Un presupuesto único por cgroup para CPU y GPU, como propone la serie TTM/memcg para AMD e Intel. En GB10 encaja
mejor que en una tarjeta con memoria propia, porque los dos consumos salen de la misma RAM.

## Ya medido

`pinned` y `managed` ya se cobran a `memory.current` y `memory.max` las frena; la memoria de dispositivo no
(`FEATURE-DMEM-CLASES-DE-MEMORIA-POR-CGROUP-01`). Esta ficha cubre sólo esa clase que falta.

## Leído el 2026-12-25

- El driver 620.85.02 ya añade `__GFP_ACCOUNT` en `nv_compute_gfp_mask` (`kernel-open/nvidia/nv-vm.c:200-206`).
- En 580.196.07 esa bandera sólo está en `nvidia-uvm/uvm_linux.h`; el módulo principal no la usa.

## Por comprobar (inferencias)

- Que la línea aplicada a la 580 haga subir `memory.current` al pedir memoria CUDA y vuelva a cero al liberar.
- Que `memory.max` produzca un fallo de asignación limpio y no un OOM kill del motor.
- Que los topes vigentes de `memory.max` y `MemoryHigh` no estrangulen al motor: al cobrar decenas de GiB que hoy
  no cuentan, hay que recalcularlos antes de cargar el módulo.

El mismo byte contaría en `memcg` y en `dmem`: son dos topes independientes, no doble gasto.
Probarlo exige `sudo` y reinicio con permiso de Luis.
