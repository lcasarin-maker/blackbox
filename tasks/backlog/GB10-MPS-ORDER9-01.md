---
id: GB10-MPS-ORDER9-01
kind: task
domain: GPU
title: "Probar si CUDA MPS evita los fallos de 2 MiB contiguos al abrir contextos de GPU"
status: open
etapa: "4"
severity: P2
origin: measured
satd_family: UNCLASSIFIED_DEBT
created: 2026-12-25
efecto: real
close_check: {"cmd": "python3 -c \"import json; d=json.load(open('tasks/evidence/GB10-MPS-ORDER9-01/medicion.json')); assert d['sin_mps']['contextos']>0 and d['con_mps']['contextos']>0; assert 'fallos' in d['sin_mps'] and 'fallos' in d['con_mps']; assert d['veredicto'] in ('evita','reduce','no_evita','sin_reproduccion'); assert d['caida_de_un_cliente'] in ('aislada','compartida')\"", "expect": "exit_zero", "porque": "Falla hoy: no existe la medición. Cierra con la comparación con y sin MPS y con el efecto de la caída de un cliente, sea cual sea el resultado."}
---

Sigue el fallo público [NVIDIA #1561](https://github.com/NVIDIA/open-gpu-kernel-modules/issues/1561) (error interno 6848359).

## Medido el 2026-12-25

- Driver `580.196.07`, kernel `7.0.0-1025-nvidia`: 25 fallos de `kgrctxAllocMainCtxBuffer` con `NV_ERR_NO_MEMORY` en 10 días, en 14 ráfagas.
- En 11 ráfagas hay muestra de memoria a menos de 30 s: 22 a 42 GiB libres y 47 a 68 GiB disponibles. No faltaba memoria total.
- Toma posterior de `/proc/buddyinfo`, zona Normal: 504 bloques de orden 8, 2 de orden 9 y ninguno mayor.
- `vm.min_free_kbytes` ya vale 1048576 y no evita el fallo.
- `nvidia-cuda-mps-control` está instalado y no corre.

## Hipótesis

Cada proceso que abre un contexto pide un bloque contiguo de 2 MiB. Con MPS los procesos comparten el contexto del servidor y habría menos peticiones. Otra persona lo reporta como alivio en #1561; aquí no está probado.

Riesgo conocido: los clientes de un mismo servidor MPS pueden compartir las caídas de la GPU.

## Pasos

1. Guardar `/proc/buddyinfo` y los contadores `compact_*` cuando aparezca la firma en el registro del kernel. Hoy sólo hay tomas posteriores al fallo. Es reversible y no usa la GPU.
2. Con permiso de Luis, porque carga la GPU: abrir y cerrar contextos CUDA cortos sin MPS y contar los fallos.
3. Repetir la misma carga con MPS, desde un estado de fragmentación comparable, y anotar ambos `buddyinfo`.
4. Terminar a la fuerza un cliente MPS y comprobar si los demás siguen.
5. Escribir `tasks/evidence/GB10-MPS-ORDER9-01/medicion.json` y apagar el servidor MPS.

Si sin MPS no hay fallos, el veredicto es `sin_reproduccion`: no acredita que MPS sirva.

Dejar MPS activo de forma permanente es otra decisión de Luis.
