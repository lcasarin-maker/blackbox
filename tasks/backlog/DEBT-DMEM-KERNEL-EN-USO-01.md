---
id: DEBT-DMEM-KERNEL-EN-USO-01
kind: task
domain: GPU
title: "El tope de memoria GPU por cgroup no está activo en el kernel y driver en uso"
status: open
etapa: "4"
severity: P2
origin: measured
satd_family: UNCLASSIFIED_DEBT
created: 2026-12-25
efecto: real
close_check: {"cmd": "grep -q vidmem /sys/fs/cgroup/dmem.capacity && grep -q 580.196.07 data/dmem/parche.json", "expect": "exit_zero", "porque": "Falla hoy: dmem.capacity está vacío porque el módulo cargado es el de Canonical, sin parche. Cierra con el módulo parcheado cargado y su medición registrada."}
---

## Medido el 2026-12-25

- Kernel `7.0.0-1025-nvidia`, driver `580.196.07` de Canonical; `/sys/fs/cgroup/dmem.capacity` vacío.
- El parche funcionó cargado en `6.17.0-1032` con `580.178.04` (2026-10-12): cobró e hizo cumplir el tope.
- `bash tools/dmem_reconstruye.sh 7.0.0-1025-nvidia 580.196.07 --seco`: el parche aplica, rc 0.
- `tools/dmem_modulo.sh:29` fija `VER_ESPERADA=580.178.04`, así que rechaza el módulo nuevo.
- `bb-dmem-guardia.service` ejecuta como root el script del checkout, que el usuario puede escribir.

## Arreglo

1. Compilar para el kernel en uso sin instalar y registrar el resultado en `data/dmem/parche.json`.
2. Derivar la versión esperada del módulo de Canonical instalado para ese kernel, no de una constante.
3. Hacer que la guardia ejecute una copia propiedad de root, como las demás órdenes de `/usr/local/sbin`.
4. Con permiso de Luis: firmar, instalar, reiniciar y repetir `tools/dmem_prueba_completa.sh`.

Los pasos 1 a 3 son reversibles. El 4 exige `sudo` y reinicio, y no está autorizado.
